//! 拆分自 provision.rs：Orchestrator 部署方法组。
use super::*;

impl Orchestrator {
    /// 就绪预算用的模型权重大小：远端实际文件大小优先，缺失/0 时回落到
    /// 模板声明的 `file_size_bytes`，再兜底 24 GiB。
    ///
    /// `remote_file_size` 对不存在的路径返回 `Ok(0)`，所以不能只靠
    /// `unwrap_or` 兜底——Strata 首启权重落在自己的 data-dir，
    /// 0 字节会让引擎预算落到 60s 而误杀首次下载。
    fn effective_model_size(remote: MnResult<u64>, declared: u64) -> u64 {
        remote.ok().filter(|&size| size > 0).unwrap_or({
            if declared > 0 {
                declared
            } else {
                24 * 1024 * 1024 * 1024
            }
        })
    }

    pub(crate) fn commit_cloud_inner(
        &self,
        prepared: PreparedCloud,
        sink: crate::progress::ProgressSink<'_>,
    ) -> MnResult<DeploymentPlan> {
        use crate::progress::DeployStage;

        crate::perf::wall_marker("commit_cloud_inner 入口");
        let PreparedCloud {
            id,
            plan,
            ssh,
            workdir,
        } = prepared;
        // mut：TLS 探测（P1）按实际证书状态回填 tls 标记，随台账持久化
        let mut cloud_plan = plan
            .cloud
            .clone()
            .ok_or_else(|| MnError::bad_request("部署方案缺少云端参数".to_string()))?;
        stage_enter(
            sink,
            DeployStage::Launching,
            "正在启动推理引擎并等待健康检查",
        );
        // Strata 启动前：如果预下载的模型文件已存在，用 --model-path 替代
        // --family/--model，让 Strata 直接复用已下载文件，避免重新下载
        //（2026-11-22 用户裁决：预下载 + Strata 复用，不重复下载）。
        // 2026-11-23 用户裁决：通过 EnginePlugin 多态方法 adapt_launch_args
        // 统一处理，引擎自管存储（Strata）覆写；llama.cpp 默认不动。
        let engine_plugin = mangosteen_engine::plugin::plugin_for(cloud_plan.engine.engine);
        if !mangosteen_engine::engine_capabilities(cloud_plan.engine.engine).supports_model_path {
            let model_size =
                mangosteen_engine::remote::remote_file_size(&ssh, &cloud_plan.engine.model_path)
                    .unwrap_or(0);
            if model_size > 0 {
                if let Some(p) = engine_plugin {
                    p.adapt_launch_args(
                        &mut cloud_plan.engine.extra_args,
                        &cloud_plan.engine.model_path,
                        cloud_plan.engine.model_alias.as_deref(),
                    );
                }
                sink(
                    crate::progress::DeployStage::Launching,
                    crate::progress::StageOutcome::Running,
                    format!(
                        "预下载文件已存在（{} 字节），使用 --model-path 复用，跳过 Strata 重新下载",
                        model_size
                    ),
                );
            }
        }

        let launch_config = self.cloud_launch_config(&cloud_plan)?;
        // 性能统计：续接同一部署的计时（准备阶段已有前置 trace，最终汇总合并两段）
        let mut perf = DeployPerfTrace::resume(&id);
        perf.enter("启动模型(拉引擎+健康检查)");
        //
        // 云厂商实例在创建时已由 `SelectionConstraints.min_vram_bytes` 按规格
        // 保证显存，不需要也不应该再走一次 SSH 查询——SSH 一时不可用
        // （实例刚开机、网络抖动、端口转发未就绪）会让整个启动被误判为失败。
        //
        // 自定义节点没有经过规格选择，8GB 卡也可能被拿来跑 27B 全量 GPU 模型，
        // 最终只在 llama-server 内部 CUDA OOM，表现成 120 秒 connection reset。
        // 因此这里保留预检，但**查询失败只记录并跳过**，绝不阻断启动：
        // 真正的连接问题会在后续起引擎时以准确错误暴露。
        if cloud_plan.device_id.is_some() {
            // 显存预检仅对「预下载模式」引擎（llama.cpp，supports_model_path=true）生效。
            // 引擎自管存储（Strata/Ollama，supports_model_path=false）走三级存储/
            // 按需加载，不需要把整个模型塞进显存——跳过该检查，避免误判
            // 「远端 GPU 显存不足」（2026-11-22 实测：Strata 在 12GB 卡上
            // 通过专家热缓存仍可跑 125B MoE）。
            if mangosteen_engine::engine_capabilities(cloud_plan.engine.engine).supports_model_path
            {
                match mangosteen_engine::remote::remote_gpu_memory(&ssh) {
                    Ok(Some((total_vram, free_vram))) => {
                        let required = cloud_plan.vram_bytes_per_gpu;
                        let safety = 512u64 * 1024 * 1024;
                        if free_vram < required.saturating_add(safety) {
                            let gib = |bytes: u64| bytes as f64 / (1024.0 * 1024.0 * 1024.0);
                            let e = MnError::bad_request(format!(
                                "远端 GPU 显存不足，禁止启动推理引擎：总显存 {:.2} GiB，当前空闲 {:.2} GiB，预计至少需要 {:.2} GiB（含 512 MiB 运行余量）。请更换显存更大的节点，或降低量化/上下文长度；本次未启动 {}。",
                                gib(total_vram),
                                gib(free_vram),
                                gib(required.saturating_add(safety)),
                                cloud_plan.engine.engine.display_name()
                            ));
                            self.rollback_failed_cloud(&id, &ssh, &workdir, &plan.origin, &e);
                            return Err(e);
                        }
                    }
                    Ok(None) => {}
                    Err(e) => {
                        eprintln!("[deploy] 显存预检跳过（查询失败，不阻断启动）：{e}");
                    }
                }
            }
        }
        // 启动前先确认远端确实有模型文件（仅预下载模式，supports_model_path=true）。
        // 下载阶段若因残留标记或命名不一致被跳过，这里要给出指向「模型下载」的
        // 明确结论，而不是让 llama-server 抛出难以定位的 GGUF 打不开错误。
        //
        // 引擎自管模型存储（Strata/Ollama，supports_model_path=false）：模型由
        // 引擎启动时自行下载（strata launch 从 HF 拉取），启动前文件本就不存在，
        // 跳过该检查——否则会误报「远端模型文件不存在」（2026-11-22 实测）。
        if mangosteen_engine::engine_capabilities(cloud_plan.engine.engine).supports_model_path {
            let model_size =
                mangosteen_engine::remote::remote_file_size(&ssh, &cloud_plan.engine.model_path)?;
            if model_size == 0 {
                let e = MnError::Network {
                    stage: "启动云端推理服务".to_string(),
                    reason: format!(
                        "远端模型文件不存在：{}。请在「模型下载」阶段确认文件已完整落盘",
                        cloud_plan.engine.model_path
                    ),
                };
                self.rollback_failed_cloud(&id, &ssh, &workdir, &plan.origin, &e);
                return Err(e);
            }
        }
        perf.enter(format!(
            "拉起{}进程",
            cloud_plan.engine.engine.display_name()
        ));
        // TLS 探测（P1）：引导链已生成证书则启动参数含 --ssl-*（start_node_
        // engine 内部自动追加），这里探测证书存在性写台账——后续探活/relay
        // 按此走 https。探测失败按 false（明文）处理，不阻断部署。
        let tls_ready = engine_plugin
            .map(|p| p.tls_ready(&ssh, &workdir))
            .unwrap_or(false);
        {
            if tls_ready {
                cloud_plan.tls = true;
                // 立即写回台账：runprobe 探活、网关 relay、恢复路径都从
                // 台账读 tls 标记决定 http/https——不写回则下游全按明文
                // 探活，https 引擎被判定未运行（run_status=Unactive）。
                let mut updated = plan.clone();
                updated.cloud = Some(cloud_plan.clone());
                if let Err(e) = self.state.update_plan(&id, updated) {
                    eprintln!("[cloud] ⚠ 实例 {id} tls 标记写回台账失败（{e}），下游按明文探活");
                }
            }
        }
        let started = mangosteen_engine::node::start_node_engine(
            &ssh,
            &workdir,
            &launch_config,
            cloud_plan.engine.engine,
        );
        // 日志语义修正（2026-11-23 用户裁决）：start_node_engine 只代表
        // 「启动命令已下发」，不代表引擎就绪。真正的「引擎启动完成」在
        // 下方远端就绪轮询通过后才输出。
        perf.leave(&format!(
            "{}启动命令已下发",
            cloud_plan.engine.engine.display_name()
        ));
        if let Err(e) = started {
            self.rollback_failed_cloud(&id, &ssh, &workdir, &plan.origin, &e);
            return Err(e);
        }

        // 远端就绪轮询（2026-11-23 修复）：ssh -L 惰性转发在远端端口未监听
        // 时会被中间设备/网关回收（实测 Strata 22GB 加载 195s 期间隧道空闲
        // 被 reset，之后健康检查永远 curl (56)）。必须先在远端确认引擎已
        // 监听端口，再建立隧道——隧道建立即通，无空闲窗口。
        {
            let caps = mangosteen_engine::engine_capabilities(cloud_plan.engine.engine);
            let health_path = caps.health_path;
            let engine_port = cloud_plan.engine_port;
            // 实际是否启用 HTTPS：云端计划标记 tls 且引擎插件判定证书就绪。
            // 与 llama_cpp_args 的 --ssl-* 追加走同一判定（tls_ready），消除分歧。
            let tls_on = engine_plugin
                .as_ref()
                .map(|p| {
                    let ready = p.tls_ready(&ssh, &workdir);
                    p.tls_enabled(cloud_plan.tls && ready)
                })
                .unwrap_or(false);
            // 远端就绪预算由引擎插件按模型规模差异化（小 1min / 中 3min / 大 30min）。
            // 关键：Strata 首启把权重下载到自己的 data-dir，`cloud_plan.model_path`
            // 在下载完成前并不存在，`remote_file_size` 返回 `Ok(0)`（而非 Err）；
            // 若直接拿 0 算预算会落到 60s，37GB 权重还在下载就被误判超时。
            // 因此远端大小缺失/为 0 时，以模板声明的 `file_size_bytes` 为准。
            let model_size = Self::effective_model_size(
                mangosteen_engine::remote::remote_file_size(&ssh, &cloud_plan.model_path),
                plan.model.file_size_bytes,
            );
            // 就绪探测方案由引擎插件统一决定（命令模板 / 预算 / 是否需要 API Key），
            // provision 层只负责循环执行命令模板，直到 ready 或超时。
            // llama.cpp：HTTPS + API Key（自签证书 --insecure + --resolve）；
            // Strata：HTTP + API Key（不支持 TLS）。
            let api_key = cloud_plan.engine.api_key.as_deref();
            let probe = engine_plugin
                .as_ref()
                .map(|p| p.probe_ready("127.0.0.1", engine_port, tls_on, model_size, api_key))
                .unwrap_or_else(|| mangosteen_engine::plugin::ReadyProbe {
                    command_template: format!(
                        "{} http://127.0.0.1:{engine_port}{health_path} >/dev/null 2>&1 && echo ready || echo not_ready",
                        mangosteen_platform::curl::shell_prefix(&[], 3)
                    ),
                    url: format!("http://127.0.0.1:{engine_port}{health_path}"),
                    ready_budget_secs: 300,
                    needs_api_key: false,
                });
            let ready_cmd = probe.command_template.clone();
            // 部署去重（2026-11-25 用户要求）：启动前检查端口是否已监听，
            // 已监听则跳过启动（模型可能已部署）。
            // scheme 必须与就绪探测一致（tls_on 决定 http/https）——
            // 硬编码 http 对 TLS 引擎（llama.cpp --ssl-*）永远探测失败，
            // 会把「已在跑的实例」误判成未运行而重复拉起第二个进程。
            let model_name = cloud_plan
                .model_path
                .rsplit('/')
                .next()
                .unwrap_or(&cloud_plan.model_path);
            // TLS 引擎自签证书 CN=llama-server，hostname 校验需 --resolve
            // 映射回环（与 probe_ready 的 command_template 同款）。
            let dedup_curl_opts = if tls_on {
                format!("--insecure --resolve llama-server:{engine_port}:127.0.0.1")
            } else {
                String::new()
            };
            let dedup_url = if tls_on {
                format!("https://llama-server:{engine_port}{health_path}")
            } else {
                format!("http://127.0.0.1:{engine_port}{health_path}")
            };
            let dedup_probe = format!(
                "{} '{dedup_url}' 2>/dev/null | grep -q '{model_name}' && echo already_running || echo not_running",
                mangosteen_platform::curl::shell_prefix(&[dedup_curl_opts.as_str()], 3)
            );
            let mut already_running = false;
            if let Ok(out) = mangosteen_engine::remote::ssh_exec(&ssh, &dedup_probe, 15) {
                if out.trim() == "already_running" {
                    eprintln!("[ready-poll] 端口 {engine_port} 已监听，跳过启动（模型可能已部署）");
                    already_running = true;
                }
            }
            // 远端就绪预算由引擎插件按模型规模给出（替代固定 300s）。
            let ready_budget = Duration::from_secs(probe.ready_budget_secs);
            let probe_start = std::time::Instant::now();
            let mut attempt_num = 0u32;
            if already_running {
                perf.leave("远端引擎就绪（已运行）");
            }
            if !already_running {
                loop {
                    attempt_num += 1;
                    // 探测摘要默认不含命令原文（curl 命令带 Bearer API Key，
                    // 违反「密钥绝不回显原文」红线）；仅 MANGOSTEEN_DEBUG 开启时
                    // 打印脱敏后的完整命令供排障。
                    if attempt_num == 1 {
                        if std::env::var_os("MANGOSTEEN_DEBUG").is_some() {
                            eprintln!(
                                "[ready-poll] DEBUG: executing remote probe: {}",
                                mangosteen_platform::privacy::redact_bearer(&ready_cmd)
                            );
                        } else {
                            eprintln!(
                                "[ready-poll] probing remote engine (port={engine_port}, tls={tls_on}, auth={})",
                                if probe.needs_api_key { "bearer" } else { "none" }
                            );
                        }
                    }
                    if let Ok(out) = mangosteen_engine::remote::ssh_exec(&ssh, &ready_cmd, 30) {
                        eprintln!(
                            "[ready-poll] attempt={} elapsed={}s output={:?}",
                            attempt_num,
                            probe_start.elapsed().as_secs(),
                            out
                        );
                        if out.trim() == "ready" {
                            perf.leave(&format!(
                                "远端引擎就绪（{}s）",
                                probe_start.elapsed().as_secs()
                            ));
                            break;
                        }
                    } else {
                        eprintln!(
                            "[ready-poll] attempt={} elapsed={}s ssh_exec FAILED",
                            attempt_num,
                            probe_start.elapsed().as_secs()
                        );
                    }
                    if probe_start.elapsed() >= ready_budget {
                        // ready-poll 超时不作为硬失败：远端直接 curl 可能因模型仍在加载、
                        // 隧道尚未建立或网络瞬时抖动而失败。真正的就绪判断交由下方
                        // 健康检查阶段（通过 SSH 隧道，完整预算）。此处只记录并继续。
                        // 提示：大模型（如 22GB）加载可能需要 195s+，ready-poll 超时
                        // 不代表失败，只是远端直连探测预算不足，隧道健康检查会兜底。
                        eprintln!(
                            "[ready-poll] 预算 {}s 已耗尽，远端尚未直接就绪。\
                             可能原因：大模型仍在加载（22GB 需 ~195s）、隧道尚未建立、\
                             或网络瞬时抖动。继续进入本地隧道健康检查（完整预算）。",
                            ready_budget.as_secs()
                        );
                        break;
                    }
                    // 2s 短轮询：远端就绪后立刻推进，省去 5s 粒度量化延迟。
                    std::thread::sleep(Duration::from_secs(2));
                }
            }
        }

        // 经隧道确认端到端可用。少了这一步，台账会标 Ready 而对话直接 502。
        //
        // prepare 阶段建立的是「远端端口尚未监听也允许存在」的引导隧道。
        // 启动模型后必须关闭并严格重建一次，否则 SSH 进程可能看似存在，
        // 但本地端口实际已经断开，最终只得到 curl (7) connection refused。
        perf.enter("重建隧道");
        // 本地端口严格以台账为准（prepare 阶段已分配并落账）：不允许在这里
        // 重新分配，否则部署期间端口会漂移（历史上 provisioning 显示 11438，
        // ready 后变成 11435）。若台账里没有 local_port，说明 prepare 阶段
        // 异常，直接报错而非偷偷分配新端口。
        let ledger_local_port = if cloud_plan.local_port != 0 {
            cloud_plan.local_port
        } else {
            return Err(MnError::bad_request(format!(
                "部署 {id} 台账缺少 local_port（prepare 阶段未分配），无法重建隧道"
            )));
        };
        let local_port = if cloud_plan.device_id.is_some() {
            let spec = mangosteen_provider::orchestrator::tunnel_spec_for(
                &ssh,
                cloud_plan.engine_port,
                false,
                Some(ledger_local_port),
            );
            let _ = self.tunnels().close(&spec);
            self.tunnels()
                .establish(&spec, Duration::from_secs(30))?
                .local_port
        } else {
            let mut cloud = self.cloud();
            let o = cloud.as_mut().ok_or_else(|| {
                MnError::bad_request("未配置云端能力，无法重建模型隧道".to_string())
            })?;
            o.ensure_tunnel_to(&ssh, cloud_plan.engine_port, ledger_local_port)?
        };
        perf.leave("隧道重建完成");
        if let Some(c) = self
            .state
            .get(&id)?
            .and_then(|r| r.plan.cloud)
            .map(|mut c| {
                c.local_port = local_port;
                c
            })
        {
            let mut updated = self
                .state
                .get(&id)?
                .ok_or_else(|| MnError::bad_request("启动模型前台账记录已丢失".to_string()))?;
            updated.plan.cloud = Some(c);
            self.state.upsert(updated)?;
        }
        // TLS 协商走 EnginePlugin 多态方法（2026-11-23 用户裁决：
        // 「tls 认证调用推理引擎提供的方法，支持就激活，不支持就忽略」）。
        // 台账标记 tls=true 的引擎，插件判断自身能力决定是否启用。
        //
        // 注意：health_url 的 host 参数固定传 "127.0.0.1"（隧道回环地址）。
        // llama.cpp 的插件默认实现在 TLS 时会返回 "llama-server"（自签证书
        // CN，供 upstream/relay 的 --resolve 映射），但**健康检查走的是
        // SSH 隧道的本地回环**——127.0.0.1 才能连通，llama-server 这个
        // 主机名在本地解析不了（curl: (6) Could not resolve host）。
        // 2026-11-23 实测：health_url(host=llama-server) 导致健康检查
        // 必然失败。网关转发层有自己的 host 逻辑（inference.rs 独立处理
        // llama-server 映射），此处只拼本地隧道 URL。
        let engine_plugin = mangosteen_engine::plugin::plugin_for(cloud_plan.engine.engine);
        let tls_on = engine_plugin
            .map(|p| {
                let ready = p.tls_ready(&ssh, &workdir);
                p.tls_enabled(cloud_plan.tls && ready)
            })
            .unwrap_or(false);
        let tls_cert_path = if tls_on {
            cloud_plan.tls_cert_path.clone()
        } else {
            None
        };
        cloud_plan.tls = tls_on;
        cloud_plan.tls_cert_path = tls_cert_path.clone();
        // 健康检查 URL：由引擎插件统一给出（scheme / 按 TLS 协商结果），
        // 固定 127.0.0.1（隧道回环），路径按引擎能力表。
        // Strata 不支持 TLS → http；llama.cpp 支持 TLS 且证书就绪 → https。
        let health_path =
            mangosteen_engine::engine_capabilities(cloud_plan.engine.engine).health_path;
        // health check 阶段：与远端就绪轮询同一口径，远端文件尚未下载时
        // 以模板声明的权重大小为准，避免 60s 预算误杀 Strata 首启下载。
        let model_size = Self::effective_model_size(
            mangosteen_engine::remote::remote_file_size(&ssh, &cloud_plan.model_path),
            plan.model.file_size_bytes,
        );
        // 健康检查：Strata 用 /v1/models（HTTP，无 TLS），llama.cpp 用 /health（可能 HTTPS）
        // 通过 capabilities.api_key_mode 判断是否需要 Bearer Token
        let api_key = cloud_plan.engine.api_key.as_deref();
        // 健康检查方案由引擎插件统一给出（ready_probe 的本地隧道 URL +
        // 预算），与远端就绪轮询共用同一多态入口，避免 TLS/路径判定分歧。
        // 注意：url 的 host 固定 127.0.0.1（隧道回环），不能用证书 CN
        // `llama-server`——本地无该主机名解析（2026-11-23 实测 curl (6)）。
        let probe = engine_plugin
            .as_ref()
            .map(|p| p.probe_ready("127.0.0.1", local_port, tls_on, model_size, api_key))
            .unwrap_or_else(|| mangosteen_engine::plugin::ReadyProbe {
                command_template: String::new(),
                url: format!("http://127.0.0.1:{local_port}{health_path}"),
                ready_budget_secs: 300,
                needs_api_key: false,
            });
        let health = probe.url;
        let _ = engine_plugin; // 插件已用于 TLS 协商与健康检查方案
                               // 健康检查超时由引擎插件按模型规模给出（替代固定 180s）。
        let timeout = Duration::from_secs(probe.ready_budget_secs);
        perf.enter("健康检查就绪");
        // Bug 3 修复：证书钉扎路径传入 wait_http_ready_full，
        // https 探测用 --cacert 强校验替代 --insecure。
        let cacert = tls_cert_path.as_deref().map(std::path::Path::new);
        // 启动/健康检查阶段台账心跳：大模型加载（vLLM FP8 60GB 权重
        // 进显存可达数分钟）期间原有逻辑不写台账，看门狗同样可能误杀。
        // wait_http_ready_full 是阻塞调用，先起一个心跳线程按 30s 周期
        // touch，调用返回后停掉。心跳失败只打日志（台账短暂不可写不应
        // 阻断部署本身）。StateStore 内部是 PathBuf，Clone 后 move 进
        // 线程满足 'static。
        let beat_id = id.clone();
        let beat_state = self.state.clone();
        let beat_stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let beat_handle = {
            let stop = beat_stop.clone();
            std::thread::spawn(move || {
                while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                    // 可中断分片等待：health 快速返回后主流程 `beat_handle.join()`
                    // 只需 ≤200ms，而不是等满 30s sleep（实测五轮恒定 30.0s 根因）。
                    for _ in 0..150 {
                        if stop.load(std::sync::atomic::Ordering::Relaxed) {
                            return;
                        }
                        std::thread::sleep(Duration::from_millis(200));
                    }
                    if stop.load(std::sync::atomic::Ordering::Relaxed) {
                        break;
                    }
                    if let Err(e) = beat_state.touch(&beat_id) {
                        eprintln!("[cloud] ⚠ {beat_id} 启动阶段心跳刷新台账失败：{e}");
                    }
                }
            })
        };
        // 就绪轮询切片由插件声明（通用调度能力，非引擎分支）：
        // 切片 >0 时按片轮询 wait_http_ready_full，每片向进度通道报一次
        // 插件给出的提示；累计不超过插件给出的预算。切片=0（默认）时
        // 保持原单次调用，所有现有引擎行为不变。
        let poll_slice = engine_plugin
            .as_ref()
            .map(|p| p.health_poll_slice_secs(model_size))
            .unwrap_or(0);
        let poll_hint = engine_plugin
            .as_ref()
            .map(|p| p.health_poll_hint(model_size))
            .unwrap_or_else(|| "引擎启动 / 模型加载中".to_string());
        let health_result = if poll_slice > 0 {
            let slice = Duration::from_secs(poll_slice);
            let started = std::time::Instant::now();
            let mut last = mangosteen_engine::remote::wait_http_ready_full(
                &health,
                slice,
                Duration::from_secs(1),
                api_key,
                cacert,
            );
            while last.is_err() && started.elapsed() < timeout {
                sink(
                    DeployStage::Launching,
                    crate::progress::StageOutcome::Running,
                    format!(
                        "正在轮询 {health}：已等待 {}s / 预算 {}s（{poll_hint}）",
                        started.elapsed().as_secs(),
                        timeout.as_secs(),
                    ),
                );
                last = mangosteen_engine::remote::wait_http_ready_full(
                    &health,
                    slice,
                    Duration::from_secs(1),
                    api_key,
                    cacert,
                );
            }
            last
        } else {
            mangosteen_engine::remote::wait_http_ready_full(
                &health,
                timeout,
                Duration::from_secs(1),
                api_key,
                cacert,
            )
        };
        beat_stop.store(true, std::sync::atomic::Ordering::Relaxed);
        let _ = beat_handle.join();
        if let Err(e) = health_result {
            perf.leave("健康检查失败");
            // 诊断信息（P1 修复，2026-11-25）：多态分发到引擎插件的
            // start_diagnostics——llama.cpp 走 pid/日志/端口专属诊断，
            // 其它引擎走默认实现（tail 引擎日志）。
            let diagnostic = match mangosteen_engine::plugin_for(cloud_plan.engine.engine) {
                Some(p) => p
                    .start_diagnostics(&ssh, &workdir, cloud_plan.engine_port)
                    .unwrap_or_else(|diag_err| format!("远端诊断获取失败：{diag_err}")),
                None => format!(
                    "引擎 {} 未就绪（端口 {}）",
                    cloud_plan.engine.engine.display_name(),
                    cloud_plan.engine_port
                ),
            };
            let e = MnError::Network {
                stage: "等待云端推理服务".to_string(),
                reason: format!("{e}\n远端启动诊断：\n{diagnostic}"),
            };
            self.rollback_failed_cloud(&id, &ssh, &workdir, &plan.origin, &e);
            return Err(stage_fail(sink, DeployStage::Launching, e.to_string()));
        }
        perf.leave("健康检查通过");
        // 严格按 STEPS：Launching 先 Done，再 Tunneling，最后 Validating。
        stage_done(
            sink,
            DeployStage::Launching,
            format!(
                "推理进程已就绪（{} 通过）· 节点 {}",
                mangosteen_engine::engine_capabilities(cloud_plan.engine.engine).health_path,
                redact_ssh(&format!("{}@{}", ssh.user, ssh.host))
            ),
        );
        // sshd 加固（2026-11-18 用户裁决：root 密码与密钥的禁止时机调整到
        // 「模型部署成功后」）：部署完全成功（健康检查通过）才禁用 root——
        // 下载/启动/健康检查期间 root 通道保持可用（失败修复、依赖补装、
        // 证书/密钥重生成都可能用到），避免加固过早把运维窗口关掉。
        // 失败不致命（仅安全降级）：deploy 密钥通道不受影响。
        // 2026-12-02 改造：签名从 (host, port) 改为 &SshTarget——内部改用
        // deploy 密钥 + ssh_exec_with_sudo（su 提权），不再依赖 root 密钥通道。
        // `ssh` 即 ProvisionedResources.ssh（deploy 密钥 target，带 privilege_password）。
        if let Err(e) = mangosteen_provider::orchestrator::harden_sshd_after_node_config(&ssh) {
            eprintln!(
                "[cloud] ⚠ 实例 {} sshd 加固失败（安全降级，不影响部署）：{}",
                redact_ip(&ssh.host),
                redact_error(&e.to_string())
            );
        }

        // 隧道复核健康检查（2026-12-03 修复）：启动阶段通过引导隧道完成
        // 健康检查；此处确认同一条本地网关到远端模型通道仍然可用。
        // 移到 perf.finish 之前并纳入「隧道复核」子阶段计时，
        // 避免汇总表遗漏这 ~10s 的防御性检查。
        stage_enter(
            sink,
            DeployStage::Tunneling,
            format!("正在建立本地网关到远端模型的隧道：127.0.0.1:{local_port}"),
        );
        // 隧道健康检查：llama.cpp /health 也需要 Bearer（与启动检查一致），
        // 否则 401 误判为未就绪。Bug 3 修复：同样传入 cacert。
        let cacert = cloud_plan
            .tls_cert_path
            .as_deref()
            .map(std::path::Path::new);
        perf.enter("隧道复核");
        if let Err(e) = mangosteen_engine::remote::wait_http_ready_full(
            &health,
            Duration::from_secs(10),
            Duration::from_secs(1),
            cloud_plan.engine.api_key.as_deref(),
            cacert,
        ) {
            perf.leave("隧道复核失败");
            self.rollback_failed_cloud(&id, &ssh, &workdir, &plan.origin, &e);
            perf.finish(false);
            return Err(e);
        }
        perf.leave("隧道复核通过");
        stage_done(
            sink,
            DeployStage::Tunneling,
            format!("本地网关已接通远端模型：127.0.0.1:{local_port}"),
        );

        // ---- Validating：模型会话测试（隧道复核通过后、set Ready 前）----
        stage_enter(sink, DeployStage::Validating, "正在进行模型会话质量评估...");
        let validation = crate::validate::validate_model_session(
            local_port,
            &crate::validate::validating_model_name(&cloud_plan),
            cloud_plan.engine.api_key.as_deref(),
            cloud_plan.tls,
            cloud_plan
                .tls_cert_path
                .as_deref()
                .map(std::path::Path::new),
        );
        match validation {
            Ok(v) if v.usable => {
                stage_done(sink, DeployStage::Validating, v.detail);
            }
            Ok(v) => {
                // 会话测试未通过：不回滚，标记 warning，继续流向 Ready
                stage_done_warn(sink, DeployStage::Validating, v.detail.clone());
                // 将 warning 写入台账，供 deployments() 接口透出
                if let Some(mut rec) = self.state.get(&id)? {
                    rec.validation_warning = Some(v.detail);
                    let _ = self.state.upsert(rec);
                }
            }
            Err(e) => {
                stage_done_warn(sink, DeployStage::Validating, format!("会话测试异常：{e}"));
            }
        }

        // 性能统计：启动阶段完成（含隧道复核）
        perf.finish(true);

        self.state.set_status(&id, DeploymentStatus::Ready, None)?;
        // 隧道建立完成后再落一次节点信息：此后 UI 展示的 IP／端口
        // 就是「当前真正可连的地址」，而不是 prepare 阶段的占位值。
        // 同时把 TLS 协商结果（cloud_plan.tls / tls_cert_path）一并
        // 写回台账——下游 runprobe 探活、网关 rebuild_snapshot 路由
        // 都读台账的 tls 标记决定 http/https，协商值不落账则下游
        // 会按 prepare 阶段旧值走错 scheme（2026-12-03 修复）。
        if let Some(mut rec) = self.state.get(&id)? {
            if let Some(c) = rec.plan.cloud.as_mut() {
                c.node_ip = Some(ssh.host.clone());
                c.node_ssh_port = Some(ssh.port);
                c.node_ssh_user = Some(ssh.user);
                c.local_port = local_port;
                c.tls = cloud_plan.tls;
                c.tls_cert_path = cloud_plan.tls_cert_path.clone();
            }
            self.state.upsert(rec)?;
        }
        self.state
            .get(&id)?
            .map(|r| r.plan)
            .ok_or_else(|| MnError::bad_request("台账记录丢失"))
    }

    /// 启动失败的回滚：**停实例不销毁**，保留现场供重试。
    ///
    /// 启动失败（模型文件缺失、参数不兼容、动态库缺失）通常是配置问题，
    /// 机器上的引擎与权重都还有用。关机停止 GPU 计费即可，销毁等于把
    /// 下次重试的成本全部重置。自定义节点只停进程，机器不动。
    ///
    /// `pub(crate)`：部署超时看门狗（`lifecycle.rs`）复用同一套回滚语义，
    /// 避免两份「停进程/关隧道/关机/标 failed」逻辑漂移。
    pub(crate) fn rollback_failed_cloud(
        &self,
        id: &str,
        ssh: &SshTarget,
        workdir: &str,
        origin: &ComputeOrigin,
        err: &MnError,
    ) {
        // 本次部署自己的云端参数：engine_port 是「按端口停进程 / 关隧道」的依据。
        let own = self.state.get(id).ok().flatten().and_then(|r| r.plan.cloud);

        // 1. 只停**本次部署自己的**引擎进程。共享节点（用户复用的已有实例、
        //    或同机多模型的自建设备）上其它模型可能正在推理。
        //    端口与大模型强绑定且全局唯一（2026-12-02 用户裁决）：
        //    直接按 engine_port 精确停止，不再按模型名模糊匹配。
        //    引擎感知（P0 修复，2026-11-25）：多态分发到引擎插件。
        let engine = own.as_ref().map(|c| c.engine.engine).unwrap_or_default();
        let plugin = mangosteen_engine::builtin_plugin(engine);
        match own.as_ref().map(|c| c.engine_port) {
            Some(port) => {
                let _ = plugin.map(|p| p.stop_on_port(ssh, workdir, port));
            }
            None => {
                let _ = plugin.map(|p| p.stop(ssh, workdir));
            }
        }

        // 2. 只关本次部署自己的隧道，绝不能 close_all——那会把共享节点上
        //    其它模型的本地转发一起断掉。
        if let Some(c) = own.as_ref() {
            let spec = mangosteen_provider::orchestrator::tunnel_spec_for(
                ssh,
                c.engine_port,
                false,
                Some(c.engine_port),
            );
            if c.device_id.is_some() {
                let _ = self.tunnels().close(&spec);
            } else if let Some(o) = self.cloud().as_mut() {
                let _ = o.tunnels_mut().close(&spec);
            }
        }

        let ComputeOrigin::Cloud {
            provider,
            instance_id,
        } = origin;
        // 只有「云厂商实例」才允许关机；用户自己的机器不能动。
        //
        // ## 判据为什么不能用 `device_id.is_none()`
        //
        // 曾经这么写，实测踩到：用户把厂商实例的 IP 也登记成了自定义设备
        // （用于「登陆方式」展示），于是 `device_id` 有值 → 被判成「用户
        // 自己的机器」→ **永不关机**。表现是停止服务后 GPU 仍占用 19 GB、
        // 节点持续计费，而界面显示已停。
        //
        // 「是不是厂商实例」只取决于**它是否由厂商 API 托管**，而这正是
        // `provider` 与 `instance_id` 的组合语义：两者都非空 = 台账里记着
        // 厂商与实例号，可以调 API 关机。`device_id` 只是「用户给这台机器
        // 起了个名字」，与托管归属无关。
        let vendor_managed = !provider.trim().is_empty() && !instance_id.trim().is_empty();
        let shared_node = self
            .state
            .get(id)
            .ok()
            .flatten()
            .map(|r| self.has_other_active_on_node(id, &r))
            .unwrap_or(true);
        let mut note = err.to_string();
        if vendor_managed && !shared_node {
            if let Some(o) = self.cloud().as_mut() {
                if let Err(e) = o.power_off(provider, instance_id) {
                    note = format!("{err}；且实例 {instance_id} 关机失败，可能仍在计费：{e}");
                } else {
                    note = format!("{err}；实例 {instance_id} 已停止保存，可再次部署复用");
                }
            }
        } else if vendor_managed && shared_node {
            note = format!("{err}；节点上仍有其它模型的部署在运行，实例保持开机不受影响");
        }
        let _ = self
            .state
            .set_status(id, DeploymentStatus::Failed, Some(note));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn effective_model_size_falls_back_when_remote_file_not_downloaded() {
        let declared = 36_239_364_384_u64;
        // Strata 首启权重在自身 data-dir，cloud_plan.model_path 还不存在 → Ok(0)
        assert_eq!(
            Orchestrator::effective_model_size(Ok(0), declared),
            declared,
            "远端大小为 0 时必须用模板声明权重，否则 Strata 预算落到 60s"
        );
        assert_eq!(
            Orchestrator::effective_model_size(Err(MnError::bad_request("ssh")), declared),
            declared
        );
        let smaller = 1_500_000_000_u64;
        assert_eq!(
            Orchestrator::effective_model_size(Ok(smaller), declared),
            smaller,
            "远端已有真实文件时应优先用实测大小"
        );
        assert_eq!(
            Orchestrator::effective_model_size(Ok(0), 0),
            24 * 1024 * 1024 * 1024
        );
    }
}
