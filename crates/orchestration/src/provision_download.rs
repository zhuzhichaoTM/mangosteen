//! 拆分自 provision.rs：Orchestrator 部署方法组。
use super::*;

/// 引擎安装阶段台账心跳守卫：uv 首次安装 nightly vLLM（~15GB 依赖）在慢盘
/// 节点上可能超过 10 分钟不产生状态迁移，看门狗按 `updated_at` 判超时会误杀；
/// 用独立线程每 30s 刷新心跳，作用域结束自动停止。设 90 分钟硬上限，
/// 避免真正卡死时无限保活。
struct InstallHeartbeat {
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl Drop for InstallHeartbeat {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

/// 就地替换 `extra_args` 中某个 flag 的值（flag 不存在则不动）。
fn set_flag_value(args: &mut Vec<String>, flag: &str, value: &str) {
    if let Some(pos) = args.iter().position(|a| a == flag) {
        if pos + 1 < args.len() && !args[pos + 1].starts_with("--") {
            args[pos + 1] = value.to_string();
        } else {
            args.insert(pos + 1, value.to_string());
        }
    }
}

fn start_install_heartbeat(
    state: &mangosteen_core::state::StateStore,
    id: &str,
) -> InstallHeartbeat {
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stop_inner = std::sync::Arc::clone(&stop);
    let state = state.clone();
    let id = id.to_string();
    let handle = std::thread::spawn(move || {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5400);
        while !stop_inner.load(std::sync::atomic::Ordering::Relaxed)
            && std::time::Instant::now() < deadline
        {
            if let Err(e) = state.touch(&id) {
                eprintln!("[cloud] ⚠ {id} 引擎安装心跳刷新台账失败：{e}");
            }
            // 200ms 可中断分片：Drop 设置 stop 后 join 最多等 200ms，
            // 不再因为一次 `sleep(30)` 给每次部署凭空加 30s 尾延迟。
            for _ in 0..150 {
                if stop_inner.load(std::sync::atomic::Ordering::Relaxed)
                    || std::time::Instant::now() >= deadline
                {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(200));
            }
        }
    });
    InstallHeartbeat {
        stop,
        handle: Some(handle),
    }
}

impl Orchestrator {
    /// **模型下载阶段**（两条节点路径共用）：主模型 + 全部辅助模型逐个下载并校验。
    ///
    /// ## 为什么必须共用一个实现
    ///
    /// 曾经只有云厂商实例路径遍历 `auxiliary_downloads`，自定义/已保存节点
    /// 路径只下主模型就回报「下载完成」——于是同一节点部署多模态模型时，
    /// mmproj 和 MTP 从来没被下过，UI 上表现为「模型下载」一闪而过。
    /// 阶段是否执行不能取决于节点类型，所以下载清单只允许在这里定义一次。
    ///
    /// ## 每个文件的判定
    ///
    /// 交给 [`mangosteen_core::remote_model_download::download_model_node_inner`]：
    /// `.download.ok` 标记 + 文件非空 + GGUF 魔数（按 `ModelFileKind` 判定）。
    /// 只有它返回成功，才认为该文件可用于加载。
    ///
    /// ## 插件多态分发（2026-12-07）
    ///
    /// 覆写了 `EnginePlugin::download_model` 的插件（vLLM：整仓库
    /// hf download 预取）返回 `Ok(Some(path))` 表示模型已就位，短路
    /// 默认 manifest 流程；默认实现 `Ok(None)` 的引擎（llama.cpp /
    /// Strata）走下方原流程。这是**插件接口调用**，不是引擎 if 分支
    /// ——符合军规一（引擎差异收敛插件）。
    fn download_all_node_models(&self, p: DownloadAllNodeModelsParams<'_>) -> MnResult<()> {
        let DownloadAllNodeModelsParams {
            id,
            ssh,
            workdir,
            cloud_plan,
            progress,
            sink,
        } = p;
        use crate::progress::{DeployStage, StageOutcome};

        // 平台共享模型卷 /model 优先（参考 qwen4-35b-a3b-fp8 零下载机制）：
        // 命中即回写全部模型路径并短路下载阶段，llama.cpp / Strata / vLLM
        // 统一受益，避免重复下载几十 GB 权重；未命中则原样走下方下载链路。
        if super::provision_shared_model::try_reuse_shared_model_volume(
            ssh, workdir, cloud_plan, sink,
        )? {
            return Ok(());
        }

        // 插件多态分发：插件返回 Some(path) 表示模型已就位（如 vLLM 整仓库
        // 预取），短路默认 manifest 流程。默认 Ok(None) 走原流程。
        //
        // 插件下载可能长达数小时（vLLM FP8 整仓库 60GB+）且**不经过**
        // 下方 manifest 的进度回调——看门狗会误杀。起独立心跳线程按 30s
        // 周期 touch 台账，插件返回后停掉（与健康检查阶段心跳同模式）。
        // 引擎自管权重（如 Strata qwen4 家族）：引擎内置下载器走 modelscope
        // 单连接分块（实测 ~7 MB/s、37GB 需 ~40min，且无 aria2c 进程）。
        // 由框架先用 aria2c -x16 -s16 多连接预取到引擎落盘目录并写引擎完成
        // 标记（`.done`），引擎启动后跳过下载、直接进入 T2 预处理与加载。
        let mut engine_managed_prefetch = false;
        if let Some(plugin) = mangosteen_engine::plugin::plugin_for(cloud_plan.engine.engine) {
            stage_enter(
                sink,
                DeployStage::Downloading,
                "准备模型仓库（插件多态分发）".to_string(),
            );
            // 下载所有权由插件声明（通用能力，非引擎分支）：EngineManaged
            // 表示引擎按名管理权重 + 预处理；框架仍负责高速预取与完成标记，
            // 清理历史遗留布局属于引擎自己的存储知识，交给插件执行。
            if plugin.model_provisioning(&cloud_plan.engine.extra_args)
                == mangosteen_engine::plugin::ModelProvisioning::EngineManaged
            {
                plugin.prepare_engine_managed_model(ssh, workdir, &cloud_plan.engine.extra_args)?;
                engine_managed_prefetch = true;
                stage_enter(
                    sink,
                    DeployStage::Downloading,
                    "引擎自管模型：框架 aria2c 多连接预取权重（跳过引擎单连接下载）".to_string(),
                );
            }
            let beat_id = id.to_string();
            let beat_state = self.state.clone();
            let beat_stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let beat_handle = {
                let stop = beat_stop.clone();
                std::thread::spawn(move || {
                    while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                        std::thread::sleep(Duration::from_secs(30));
                        if stop.load(std::sync::atomic::Ordering::Relaxed) {
                            break;
                        }
                        if let Err(e) = beat_state.touch(&beat_id) {
                            eprintln!("[cloud] ⚠ {beat_id} 插件下载心跳刷新台账失败：{e}");
                        }
                    }
                })
            };
            let fetched = plugin.download_model(ssh, workdir, cloud_plan);
            beat_stop.store(true, std::sync::atomic::Ordering::Relaxed);
            let _ = beat_handle.join();
            let fetched = fetched?;
            if let Some(path) = fetched {
                cloud_plan.model_path = path.clone();
                cloud_plan.engine.model_path = path;
                stage_done(
                    sink,
                    DeployStage::Downloading,
                    "模型仓库已就位（插件预取完成）".to_string(),
                );
                return Ok(());
            }
        }

        let hf_token = self
            .config()
            .cloud
            .hf_token
            .as_ref()
            .and_then(|token| token.resolve(mangosteen_platform::paths::real_env).ok());

        // 清单：主模型在前，辅助模型按模板顺序。索引从 1 开始，供 UI 显示
        // 「第 n/N 个文件」，让多文件模型不再表现为"只下一个就结束"。
        // 五元组：(path, url, bytes, sha256, kind)。
        // 主模型 sha 来自 cloud_plan.download_sha256；aux 文件 sha 来自
        // aux.sha256（2026-11-23 修复：aux 文件之前 sha256=None 导致
        // mmproj/MTP draft 等辅助文件跳过校验）。
        // 六元组：(path, url, bytes, sha256, required, kind)。
        // required=true 的分片（如 flash-next 的 00002）下载失败必须阻断部署，
        // required=false 的可选辅助（mmproj/MTP）失败跳过不阻断。
        type ManifestEntry = (
            String,
            Option<String>,
            Option<u64>,
            Option<String>,
            bool,
            String,
        );
        let mut manifest: Vec<ManifestEntry> = vec![(
            cloud_plan.model_path.clone(),
            cloud_plan.download_url.clone(),
            cloud_plan.download_bytes,
            cloud_plan.download_sha256.clone(),
            // 主模型分片视为 required
            true,
            "主模型".to_string(),
        )];
        for aux in &cloud_plan.auxiliary_downloads {
            manifest.push((
                aux.path.clone(),
                Some(aux.url.clone()),
                aux.bytes,
                aux.sha256.clone(),
                aux.required,
                "辅助模型".to_string(),
            ));
        }
        let total = manifest.len();
        stage_enter(
            sink,
            DeployStage::Downloading,
            format!(
                "准备下载 {} 个文件（主模型 + {} 个辅助模型）",
                total,
                cloud_plan.auxiliary_downloads.len()
            ),
        );
        // 主模型路径（P2 加密后回写用）：加密后主模型路径变为 .enc，
        // 回写 cloud_plan.model_path，供启动前检查与 launch_config 使用。
        let main_model_path = cloud_plan.model_path.clone();
        for (i, (path, url, bytes, sha256, required, kind)) in manifest.into_iter().enumerate() {
            let name = path.rsplit('/').next().unwrap_or(&path).to_string();
            sink(
                DeployStage::Downloading,
                StageOutcome::Running,
                format!(
                    "[{}/{total}] {kind} {name}：校验远端文件（不存在则下载）",
                    i + 1
                ),
            );
            sink(
                DeployStage::Downloading,
                StageOutcome::Running,
                format!(
                    "[{}/{total}] {kind} {name}：准备下载 {}",
                    i + 1,
                    url.as_deref().unwrap_or("（无地址）")
                ),
            );
            // sha256 来自 manifest 五元组：主模型用 cloud_plan.download_sha256，
            // aux 文件用 aux.sha256（2026-11-23 修复：aux 之前 None 跳过校验）。
            // aux 仍跳过 GGUF 魔数校验（is_aux=true，mmproj 非 GGUF）。
            let _is_aux = path != main_model_path;
            let file_plan = mangosteen_core::plan::CloudPlan {
                model_path: path.clone(),
                download_url: url,
                download_bytes: bytes,
                download_sha256: sha256,
                ..cloud_plan.clone()
            };
            // 字节进度要**同时**写进阶段输出。
            //
            // `progress` 只更新 pull job 的进度数字，不进 `deploy_trail`；
            // 而前端「阶段处理输出」面板读的是 trail。结果是一个 16 GB 的
            // 辅助模型下载几十分钟期间，面板永远停在上一条「校验远端文件」
            // 上不动——用户看到的就是「卡在等待阶段输出」。
            //
            // 这里按 5% 粒度节流上报：既能让用户看到「在下、下了多少」，
            // 又不会因为每秒几十次回调把 trail 撑爆（trail 是全量保留的）。
            let seen_pct = std::sync::atomic::AtomicU64::new(0);
            // 注意命名：外层 `total` 是**文件总数**（用于 [i/N]），
            // 闭包参数是**当前文件的字节总量**。两者不能同名，否则
            // 格式化里 {total} 会取到字节数。
            let staged = |done: u64, grand: Option<u64>| {
                progress(done, grand);
                // 没有总大小（源站不返回 Content-Length，辅助文件常见）时
                // 也必须上报，否则整个下载期间 trail 一条新事件都没有，
                // 前端就停在「等待阶段输出」。按 64 MiB 粒度报增量。
                let Some(grand) = grand.filter(|t| *t > 0) else {
                    let step = done / (64 << 20);
                    let prev = seen_pct.load(std::sync::atomic::Ordering::Relaxed);
                    if step > prev
                        && seen_pct
                            .compare_exchange(
                                prev,
                                step,
                                std::sync::atomic::Ordering::Relaxed,
                                std::sync::atomic::Ordering::Relaxed,
                            )
                            .is_ok()
                    {
                        sink(
                            DeployStage::Downloading,
                            StageOutcome::Running,
                            format!(
                                "[{}/{total}] {kind} {name}：已下载 {}",
                                i + 1,
                                mangosteen_platform::fs::human_bytes(done)
                            ),
                        );
                    }
                    return;
                };
                let pct = done.saturating_mul(100) / grand;
                let bucket = pct / 5 * 5;
                let prev = seen_pct.load(std::sync::atomic::Ordering::Relaxed);
                if bucket > prev
                    && bucket <= 100
                    && seen_pct
                        .compare_exchange(
                            prev,
                            bucket,
                            std::sync::atomic::Ordering::Relaxed,
                            std::sync::atomic::Ordering::Relaxed,
                        )
                        .is_ok()
                {
                    sink(
                        DeployStage::Downloading,
                        StageOutcome::Running,
                        format!(
                            "[{}/{total}] {kind} {name}：{}%（{} / {}）",
                            i + 1,
                            bucket,
                            mangosteen_platform::fs::human_bytes(done),
                            mangosteen_platform::fs::human_bytes(grand)
                        ),
                    );
                }
            };
            // 下载/加密的真实结果路径（P2：加密成功时为 .enc）。
            // 辅助模型（mmproj/MTP 等）下载失败不阻断部署：多模态投影与
            // 投机解码对纯文本推理不是必须的，失败时只记警告并跳过，
            // 主模型就绪后即可正常对话（2026-11-20 实测：mmproj-BF16.gguf
            // 不存在于 unsloth/Qwen3.8-27B-GGUF 仓库，导致 default 模板
            // 部署失败；修复后辅助文件缺失不再卡死部署）。
            let is_aux = path != main_model_path;
            let downloaded = match mangosteen_core::remote_model_download::download_model_node_inner(
                mangosteen_core::remote_model_download::DownloadModelNodeParams {
                    target: ssh,
                    plan: &file_plan,
                    hf_token: hf_token.as_deref(),
                    on_progress: Some(&staged),
                    should_cancel: None,
                    skip_gguf_check: is_aux, // 辅助文件跳过 GGUF 魔数校验（可能非 GGUF）
                },
            ) {
                Ok(d) => d,
                Err(e) if is_aux && !required => {
                    sink(
                        DeployStage::Downloading,
                        StageOutcome::Skipped,
                        format!(
                            "[{}/{total}] 辅助模型 {name} 下载失败，已跳过（纯文本推理不受影响）：{e}",
                            i + 1,
                            name = name,
                            e = e
                        ),
                    );
                    continue;
                }
                Err(e) => return Err(e),
            };
            // 主模型路径回写：加密后（.enc）必须替换 cloud_plan.model_path
            // 与 engine.model_path——启动前检查（commit_cloud_inner）与
            // launch_config 读的是 engine.model_path，只回写顶层字段会
            // 报「远端模型文件不存在：...gguf」（明文已删）。
            if path == main_model_path {
                cloud_plan.model_path = downloaded.clone();
                cloud_plan.engine.model_path = downloaded;
            } else {
                // 辅助文件（mmproj/MTP）路径回写：加密后（.enc）必须替换
                // cloud_plan.mmproj_path / draft_model_path 与 engine 对应字段——
                // 启动命令读的是这些字段，若仍是明文路径（明文已删），
                // llama-server 报 failed to open GGUF file 而退出
                //（2026-11-20 实测：Qwen3.8-27B default 的 MTP 启动失败根因）。
                if let Some(mmproj) = cloud_plan.mmproj_path.as_mut() {
                    if path == *mmproj {
                        *mmproj = downloaded.clone();
                    }
                }
                if let Some(draft) = cloud_plan.draft_model_path.as_mut() {
                    if path == *draft {
                        *draft = downloaded.clone();
                    }
                }
                if let Some(mmproj) = cloud_plan.engine.mmproj_path.as_mut() {
                    if path == *mmproj {
                        *mmproj = downloaded.clone();
                    }
                }
                if let Some(draft) = cloud_plan.engine.draft_model_path.as_mut() {
                    if path == *draft {
                        *draft = downloaded;
                    }
                }
            }
            let size = mangosteen_engine::remote::remote_file_size(ssh, &path)?;
            sink(
                DeployStage::Downloading,
                StageOutcome::Running,
                format!(
                    "[{}/{total}] {kind} {name}：已就绪（{}）",
                    i + 1,
                    mangosteen_platform::fs::human_bytes(size)
                ),
            );
        }

        // 终检：只检查主模型文件。辅助文件（mmproj/MTP）下载失败已
        // 在上方跳过并记警告，不应再阻断部署（纯文本推理不依赖它们）。
        let size = mangosteen_engine::remote::remote_file_size(ssh, &cloud_plan.model_path)?;
        if size == 0 {
            return Err(MnError::Network {
                stage: "模型下载".to_string(),
                reason: format!("主模型文件不存在或为空：{}", cloud_plan.model_path),
            });
        }
        // 引擎自管模型：框架预取已完成，通知插件写引擎完成标记（Strata `.done`），
        // 让引擎启动后直接复用本地权重，跳过其内置的单连接下载。
        if engine_managed_prefetch {
            if let Some(plugin) = mangosteen_engine::plugin::plugin_for(cloud_plan.engine.engine) {
                plugin.prepare_engine_managed_model(ssh, workdir, &cloud_plan.engine.extra_args)?;
            }
        }
        sink(
            DeployStage::Downloading,
            StageOutcome::Done,
            format!(
                "模型下载完成：共 {total} 个文件（主模型 + {} 个辅助模型）均已校验",
                cloud_plan.auxiliary_downloads.len()
            ),
        );
        Ok(())
    }

    /// 自建设备：连 SSH → 准备远端资源 → 建隧道。**不创建任何云资源**。
    pub(crate) fn prepare_device_node(
        &self,
        p: PrepareDeviceNodeParams<'_>,
    ) -> MnResult<PreparedCloud> {
        let PrepareDeviceNodeParams {
            id,
            mut plan,
            device,
            progress,
            config_template_text: _config_template_text,
            sink,
        } = p;
        // 自定义节点不重置远端密码，但节点配置阶段仍必须完成 SSH 免密：
        // 先用用户保存的原始密码安装公钥，确认密钥登录成功后，后续
        // 依赖安装、引擎准备、模型下载和隧道全部改用密钥认证。
        // Starting：SSH 免密 + 访问可达确认
        stage_enter(
            sink,
            DeployStage::Starting,
            format!(
                "正在连接自建节点 {}",
                redact_node(&device.ssh.host, device.ssh.port)
            ),
        );
        let ssh = mangosteen_provider::orchestrator::configure_existing_ssh_access(&device.ssh)?;
        stage_done(
            sink,
            DeployStage::Starting,
            format!(
                "节点 SSH 已就绪：{}",
                redact_node(&device.ssh.host, device.ssh.port)
            ),
        );

        let mut cloud_plan = plan
            .cloud
            .clone()
            .ok_or_else(|| MnError::bad_request("部署方案缺少云端参数".to_string()))?;

        // 端口对已在 prepare_inner 统一分配（local_port + engine_port 绑定），
        // 此处不再重新分配，直接使用 cloud_plan 中的值。
        stage_done(
            sink,
            DeployStage::Selecting,
            format!(
                "节点已连接：{}",
                redact_node(&device.ssh.host, device.ssh.port)
            ),
        );
        stage_enter(sink, DeployStage::Configuring, "正在配置目标节点的运行环境");
        let cfg = self.config();
        // GPU 型号感知由引擎插件内部处理（2026-11-27 下沉）：编排层不再做
        // is_legacy_gpu 判断，只传递 gpu_model 给插件，由插件决定 URL/SHA256。
        let gpu_model = cloud_plan
            .requested_gpu_model
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string)
            .or_else(|| cloud_plan.gpu_model_for_install());
        let engine_url_binding = cfg
            .cloud
            .engine_install_url_for_gpu(cloud_plan.engine.engine, gpu_model.as_deref());
        // 模板级引擎安装要求优先（如 Qwen4 MoE 需 vLLM nightly）；
        // 仅接受 pip/uv 要求串，避免把 tar.gz 之类的下载地址误传给 vLLM。
        let template_engine_req = cloud_plan
            .engine_download_url
            .as_deref()
            .filter(|s| s.starts_with("vllm"));
        let engine_url = template_engine_req.or(engine_url_binding.as_deref());
        // 节点环境准备（provider 职责，2026-12-07 职责归位）：SSH 探活 →
        // 下载依赖安装 → 建模型目录。原 configure_node 前半段的节点配置
        // 动作已剥离到 provider，engine::node::install_engine 只剩引擎
        // 下载与可执行校验。
        if let Err(e) =
            mangosteen_provider::orchestrator::prepare_node_environment(&ssh, &device.workdir)
        {
            return Err(stage_fail(sink, DeployStage::Configuring, e.to_string()));
        }
        let _install_hb = start_install_heartbeat(&self.state, id);
        if let Err(e) =
            mangosteen_engine::node::install_engine(mangosteen_engine::EngineInstallParams {
                target: &ssh,
                workdir: &device.workdir,
                engine: Some(cloud_plan.engine.engine),
                engine_url,
                github_proxy: &cfg.cloud.github_proxy,
                sha256: Some(&cfg.cloud.llama_server_sha256),
                gpu_model: gpu_model.as_deref(),
                venv_snapshot_url: cfg.cloud.vllm_venv_snapshot_base_url.as_deref(),
                extra_args: Some(&cloud_plan.engine.extra_args),
            })
        {
            return Err(stage_fail(sink, DeployStage::Configuring, e.to_string()));
        }
        // 严格按 STEPS：Configuring 先 Done，再上报 Installing（引擎安装）。
        stage_done(
            sink,
            DeployStage::Configuring,
            format!(
                "节点配置完成：{}",
                redact_node(&device.ssh.host, device.ssh.port)
            ),
        );
        // sshd 加固不在此处执行（2026-11-18 用户裁决）：调整到「模型部署
        // 成功后」统一加固——下载/启动/健康检查期间 root 通道保持可用
        // （失败修复、依赖补装可能需要），部署成功才是真正的加固时机。
        // Installing：引擎二进制已就绪（install_engine 内已完成下载 + test -x）
        stage_enter(
            sink,
            DeployStage::Installing,
            format!(
                "引擎 {} 已就绪，确认可执行",
                cloud_plan.engine.engine.display_name()
            ),
        );
        stage_done(
            sink,
            DeployStage::Installing,
            format!(
                "引擎 {} 安装确认完成",
                cloud_plan.engine.engine.display_name()
            ),
        );
        // 节点配置完成后才开始模型下载。
        // Downloading 的 enter 由 download_all_node_models 统一发出（此处不再重复 Running）。
        // 预下载模式（全引擎统一）：mangosteen 负责下载 GGUF 到 models/，
        // Strata 启动时复用已下载的文件（文件已存在则秒过）。
        // 引擎自管存储（Strata/Ollama）的文件检查与显存预检在启动阶段跳过
        // （supports_model_path=false），但下载阶段仍走预下载链路，
        // 保证下载进度可见、断点续传可控（2026-11-22 用户裁决）。
        // vLLM 插件覆写 download_model（整仓库预取），多态短路默认流程。
        if let Err(e) = self.download_all_node_models(DownloadAllNodeModelsParams {
            id,
            ssh: &ssh,
            workdir: &device.workdir,
            cloud_plan: &mut cloud_plan,
            progress,
            sink,
        }) {
            return Err(stage_fail(sink, DeployStage::Downloading, e.to_string()));
        }

        // 端口对已在 prepare_inner 统一分配（local_port + engine_port 绑定），
        // 此处不再重新分配，直接使用 cloud_plan 中的值。
        let local_port = cloud_plan.local_port;
        // 只回写端口到台账，不建隧道。隧道由 commit_cloud 在引擎启动后统一建立。
        if let Some(c) = plan.cloud.as_mut() {
            c.local_port = local_port;
            c.model_path = cloud_plan.model_path;
        }
        self.state.update_plan(id, plan.clone())?;

        Ok(PreparedCloud {
            id: id.to_string(),
            plan,
            ssh,
            workdir: device.workdir,
        })
    }

    /// 云厂商：按候选创建实例 → 准备远端资源 → 建隧道。
    pub(crate) fn prepare_vendor_node(
        &self,
        p: PrepareVendorNodeParams<'_>,
    ) -> MnResult<PreparedCloud> {
        let PrepareVendorNodeParams {
            id,
            mut plan,
            progress,
            why_cloud,
            config_template_text,
            sink,
        } = p;
        if self.cloud().is_none() {
            return Err(MnError::NoViableCandidate {
                reason: format!(
                    "{why_cloud}；但既没有已保存的设备，也没有可用的云服务商。\
                     请在设置页「设备列表」添加一台机器，或检查 config.providers 的启用状态与凭证"
                ),
            });
        }

        let mut cloud_plan = plan
            .cloud
            .clone()
            .ok_or_else(|| MnError::bad_request("部署方案缺少云端参数".to_string()))?;
        let constraints = SelectionConstraints {
            min_vram_bytes: cloud_plan.vram_bytes_per_gpu,
            min_memory_bytes: cloud_plan.memory_bytes.max(8 << 30),
            min_disk_bytes: cloud_plan.disk_bytes.max(50 << 30),
            max_price_per_hour: cloud_plan.max_price_per_hour,
            allowed_providers: Vec::new(),
            allowed_regions: Vec::new(),
            excluded_gpu_models: mangosteen_engine::unsupported_gpu_models(
                cloud_plan.engine.engine,
            )
            .iter()
            .map(|s| (*s).to_string())
            .collect(),
            require_stock: self.config().scheduler.require_stock,
        };

        // provision_resources 内部会等待实例 Running，并确认正式 SSH 地址、
        // 密码认证和 ssh-copy-id 密钥登录。此期间仍属于“GPU 节点选择”，
        // 不能提前进入节点配置；只有 provision_resources 成功返回后，才有
        // 可靠 SSH 登录方式可以开始配置环境。
        sink(
            crate::progress::DeployStage::Selecting,
            crate::progress::StageOutcome::Running,
            "GPU 节点创建中：等待实例 Running、SSH 地址和登录方式确认".to_string(),
        );
        let mut perf = DeployPerfTrace::new(id);
        perf.enter("实例创建(等待Running+SSH确认)");
        perf.note(&format!(
            "约束: 显存≥{:.1}GiB 内存≥{:.1}GiB 磁盘≥{:.1}GiB",
            constraints.min_vram_bytes as f64 / (1 << 30) as f64,
            constraints.min_memory_bytes as f64 / (1 << 30) as f64,
            constraints.min_disk_bytes as f64 / (1 << 30) as f64
        ));
        let mut cloud = self.cloud();
        let orchestrator = cloud.as_mut().expect("checked above");
        // 端口对已在 prepare_inner 统一分配（local_port + engine_port 绑定），
        // 此处直接使用 cloud_plan 中的值，不再重新分配。
        let local_port = cloud_plan.local_port;
        // 严格按 STEPS：Selecting 必须在 Starting / Configuring 之前 Done。
        stage_done(
            sink,
            DeployStage::Selecting,
            "节点选择完成：已确定候选规格与云侧部署目标".to_string(),
        );
        // Starting：创建/启动云侧节点，确保节点可用、访问可达
        stage_enter(
            sink,
            DeployStage::Starting,
            format!(
                "正在创建云侧节点，规格约束：显存≥{} GiB",
                constraints.min_vram_bytes as f64 / (1 << 30) as f64
            ),
        );
        let p = orchestrator.provision_resources(
            &constraints,
            &cloud_plan,
            Some(progress),
            local_port,
        )?;
        let instance = p
            .instance
            .clone()
            .ok_or_else(|| MnError::bad_request("云端编排未返回实例信息".to_string()))?;
        let node_ip = instance
            .network
            .ssh_host
            .clone()
            .unwrap_or_else(|| "未知 IP".to_string());
        let node_ssh_port = instance.network.ssh_port.unwrap_or(22);
        perf.note(&format!(
            "实例已 Running: {} · {}",
            redact_node(&node_ip, node_ssh_port),
            instance.id
        ));
        perf.leave("实例创建完成");
        stage_done(
            sink,
            DeployStage::Starting,
            format!(
                "节点已就绪：{} · 实例 {}",
                redact_node(&node_ip, node_ssh_port),
                instance.id
            ),
        );
        perf.enter("节点配置(依赖安装+引擎准备)");
        let instance = p
            .instance
            .clone()
            .ok_or_else(|| MnError::bad_request("云端编排未返回实例信息".to_string()))?;
        let node_ip = instance
            .network
            .ssh_host
            .clone()
            .unwrap_or_else(|| "未知 IP".to_string());
        let node_ssh_port = instance.network.ssh_port.unwrap_or(22);
        // provider 已等待实例进入 Running；Selecting 已在 Starting 之前 Done，
        // 此处只进入 Configuring（先选节点、后配置节点）。
        stage_enter(
            sink,
            DeployStage::Configuring,
            format!(
                "正在配置节点 {}：准备推理框架与运行环境",
                redact_node(&node_ip, node_ssh_port)
            ),
        );

        if let Some(c) = plan.cloud.as_mut() {
            Scheduler::apply_selection(
                c,
                &instance.provider,
                &instance.id,
                &instance.spec.gpu.model,
                instance.spec.gpu.vram_bytes,
            );
            c.local_port = p.local_port;
            c.node_ip = instance.network.ssh_host.clone();
            c.node_ssh_port = instance.network.ssh_port;
            c.node_ssh_user = Some("root".to_string());
            // 端口对已在 prepare_inner 统一分配（local_port + engine_port 绑定），
            // 此处不再重新分配，直接使用 cloud_plan 中的值。
            c.engine_port = cloud_plan.engine_port;
            c.engine.port = cloud_plan.engine_port;
            // TLS 证书钉扎路径回填（Bug 3 修复）：orchestrator 引导链已把
            // 远端 {workdir}/tls/server.crt 拉回本地 {config_dir}/tls/<instance>.crt，
            // 此处记录路径供 commit_cloud 的健康检查用 --cacert 强校验。
            // 文件可能尚未写入（引擎 TLS 就绪判定在 commit_cloud），路径先落账，
            // 实际存在性由 http_with_key_full 的 is_file() 检查兜底。
            let tls_dir =
                mangosteen_platform::paths::config_dir(&mangosteen_platform::paths::real_env)
                    .join("tls");
            c.tls_cert_path = Some(
                tls_dir
                    .join(format!("{}.crt", instance.id))
                    .to_string_lossy()
                    .to_string(),
            );
            // 远端 GPU 型号与显存已由 apply_selection（上方）回填进 plan.cloud，
            // 供节点选择与 UI 读取，此处不再单独上报重复 Done。
        }
        // 引擎包选择依赖真实 GPU 型号（P40/V100S 等老卡回落旧版 CUDA 包）。
        // `cloud_plan` 是选点前的深拷贝，上面只回填了 `plan.cloud`，
        // 必须同步回填，否则老卡会误下 CUDA 13.2 包导致 libcudart.so.13 缺失。
        Scheduler::apply_selection(
            &mut cloud_plan,
            &instance.provider,
            &instance.id,
            &instance.spec.gpu.model,
            instance.spec.gpu.vram_bytes,
        );
        plan.origin = ComputeOrigin::Cloud {
            provider: instance.provider.clone(),
            instance_id: instance.id,
        };
        self.state.update_plan(id, plan.clone())?;
        // SSH 登录已在 provision_resources 中验证并上报（Selecting Done，上方），
        // 此处不再重复上报同阶段 Done，避免前端步骤条重复闪烁。
        // 直接复用 `provision_resources` 已经建立并验证过的 SSH 通道：
        // `ProvisionedResources.ssh` 正是 `ensure_key_target` 的产物
        // （已验证 `identity_file` 可登录），这里用它就是「一次验证、处处复用」。
        // 不要重新调用 `configure_ssh_access`——那会再次重置 root 密码，
        // 作废刚建立的密钥信任关系，导致后续依赖安装/下载全部连接失败。
        let ssh = p.ssh.clone();
        // 节点配置内部严格执行：依赖安装与验证 → 引擎二进制准备与可执行性验证。
        // 只有整个函数成功返回，才允许推进到模型下载。
        // 引擎准备走 EnginePlugin 多态（llama.cpp 下载发行包，Strata 官方
        // 安装脚本，Ollama 返回 None），与具体引擎解耦（2026-11-25 优化1）。
        let cfg = self.config();
        let engine_name = cloud_plan.engine.engine.display_name();
        // GPU 型号感知的引擎包选择（2026-11-25）：P40/V100S 回落旧版包
        // gpu_model 来源优先级：requested_gpu_model（用户指定）> cloud_plan.gpu_model
        let gpu_model = cloud_plan
            .requested_gpu_model
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string)
            .or_else(|| cloud_plan.gpu_model_for_install());
        // GPU 型号感知由引擎插件内部处理（2026-11-27 下沉）：编排层不再做
        // is_legacy_gpu 判断，只传递 gpu_model 给插件，由插件决定 URL/SHA256。
        let engine_url_binding = cfg
            .cloud
            .engine_install_url_for_gpu(cloud_plan.engine.engine, gpu_model.as_deref());
        // 模板级引擎安装要求优先（如 Qwen4 MoE 需 vLLM nightly）；
        // 仅接受 pip/uv 要求串，避免把 tar.gz 之类的下载地址误传给 vLLM。
        let template_engine_req = cloud_plan
            .engine_download_url
            .as_deref()
            .filter(|s| s.starts_with("vllm"));
        let engine_url = template_engine_req.or(engine_url_binding.as_deref());
        // 节点环境准备（provider 职责，2026-12-07 职责归位）：SSH 探活 →
        // 下载依赖安装 → 建模型目录；随后 engine::node::install_engine
        // 只负责引擎下载与可执行校验。
        if let Err(e) =
            mangosteen_provider::orchestrator::prepare_node_environment(&ssh, &p.workdir)
        {
            return Err(stage_fail(sink, DeployStage::Configuring, e.to_string()));
        }
        let _install_hb = start_install_heartbeat(&self.state, id);
        if let Err(e) =
            mangosteen_engine::node::install_engine(mangosteen_engine::EngineInstallParams {
                target: &ssh,
                workdir: &p.workdir,
                engine: Some(cloud_plan.engine.engine),
                engine_url,
                github_proxy: &cfg.cloud.github_proxy,
                sha256: Some(&cfg.cloud.llama_server_sha256),
                gpu_model: gpu_model.as_deref(),
                venv_snapshot_url: cfg.cloud.vllm_venv_snapshot_base_url.as_deref(),
                extra_args: Some(&cloud_plan.engine.extra_args),
            })
        {
            return Err(stage_fail(sink, DeployStage::Configuring, e.to_string()));
        }
        // 严格按 STEPS：Configuring 先 Done，再上报 Installing（引擎安装）。
        perf.leave("节点配置完成");
        stage_done(
            sink,
            DeployStage::Configuring,
            format!(
                "节点配置完成：依赖已验证，{} 引擎可执行程序已确认：{}",
                engine_name,
                redact_node(&node_ip, node_ssh_port)
            ),
        );
        // sshd 加固不在此处执行（2026-11-18 用户裁决）：调整到「模型部署
        // 成功后」统一加固——与 deploy_instance 路径一致，下载/启动/健康
        // 检查期间 root 通道保持可用。
        // Installing：引擎二进制已就绪（install_engine 内已完成下载 + test -x）
        stage_enter(
            sink,
            DeployStage::Installing,
            format!("引擎 {} 已就绪，确认可执行", engine_name),
        );
        stage_done(
            sink,
            DeployStage::Installing,
            format!(
                "引擎 {} 安装确认完成：{}",
                engine_name,
                redact_node(&node_ip, node_ssh_port)
            ),
        );
        // Downloading 的 enter 由 download_all_node_models 统一发出（此处不再重复 Running）。
        perf.enter("模型下载");
        // 引擎自管模型存储（Strata/Ollama，supports_model_path=false）：
        // 预下载模式（全引擎统一）：mangosteen 负责下载 GGUF 到 models/，
        // Strata 启动时复用已下载的文件（文件已存在则秒过）。
        // 引擎自管存储的文件检查与显存预检在启动阶段跳过
        // （supports_model_path=false），但下载阶段仍走预下载链路，
        // 保证下载进度可见、断点续传可控（2026-11-22 用户裁决）。
        // vLLM 插件覆写 download_model（整仓库预取），多态短路默认流程。
        if let Err(e) = self.download_all_node_models(DownloadAllNodeModelsParams {
            id,
            ssh: &ssh,
            workdir: &p.workdir,
            cloud_plan: &mut cloud_plan,
            progress,
            sink,
        }) {
            return Err(stage_fail(sink, DeployStage::Downloading, e.to_string()));
        }
        perf.leave("模型下载完成");
        perf.finish_segment(true);
        crate::perf::wall_marker("下载阶段结束，进入 gpu-profile / commit");

        // .enc 路径回写（2026-11-19 V100S 部署失败根因）：加密后主模型
        // 路径变为 .enc，必须写回 plan.cloud 供 commit_cloud_inner 的
        // 启动前检查与 launch_config 使用——否则仍指向已删除的明文文件。
        //
        // 注意：cloud_plan 是 plan.cloud 的深拷贝，prepare 阶段对
        // plan.cloud 的修改（local_port、engine_port、node_ip 等）
        // 需要同步到 cloud_plan，否则会被下面的赋值覆盖回旧值。
        //
        // ---- GPU 自适应启动参数（gpu_profiles 生产接线，第三轮：默认优先）----
        // 实例选定后 plan.cloud 已含真实 gpu_model/vram（apply_selection
        // 回填）。模板正文优先级：用户传入（req.config_template_text）→
        // 服务端白名单 default → 内置默认模板。
        //
        // 「默认优先」语义（2026-12-04 用户裁决）：先解析原始默认配置，计算
        // 其显存需求（权重 + KV）；若默认配置能在该 GPU 驻显（需求 ≤ 可用
        // 显存），保留默认配置（不应用档位覆盖）；否则应用 GPU 自适应档位。
        // context_size 始终不覆盖（用户 --context 优先，2026-12-04）。
        {
            let (gpu_model, vram_bytes) = plan
                .cloud
                .as_ref()
                .map(|c| (c.gpu_model.clone(), c.vram_bytes_per_gpu))
                .unwrap_or_default();
            let model_name = cloud_plan
                .engine
                .model_alias
                .clone()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| plan.model.name.clone());
            let template_text = config_template_text
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .or_else(|| {
                    self.config()
                        .model_whitelist
                        .get(&model_name)
                        .and_then(|m| m.templates.get("default"))
                        .cloned()
                })
                .or_else(|| {
                    mangosteen_models::builtin_default_template(&model_name).map(str::to_string)
                });
            if let Some(text) = template_text {
                match mangosteen_models::resolve(&model_name, &text) {
                    Ok(default_spec) => {
                        // 默认配置显存需求（显存口径：权重 + KV）。
                        // context 必须用最终生效的 cloud_plan.engine.context_size
                        // （模板默认 ≥65536 或用户 --context 优先），不能用
                        // plan.assessment.context_len（CLI 评估横幅默认 8192，
                        // 仅用于本地可行性展示）——否则 8K 判定通过、64K 实际 OOM。
                        let effective_ctx = if cloud_plan.engine.context_size > 0 {
                            cloud_plan.engine.context_size
                        } else {
                            plan.assessment.context_len
                        };
                        let kv_factor = mangosteen_models::kv_cache_factor(&text);
                        let default_vram = self.assessor.gpu_vram_requirement_with_kv_factor(
                            &plan.model,
                            effective_ctx,
                            crate::template_plan::parse_kv_cache(&default_spec.cache_k),
                            default_spec.batch,
                            kv_factor,
                        );
                        let calibrate_note = if kv_factor < 1.0 {
                            format!("（KV 实测校准 ×{kv_factor:.2}）")
                        } else {
                            String::new()
                        };
                        let fits =
                            mangosteen_models::default_config_fits_vram(default_vram, vram_bytes);
                        if fits {
                            // 档位能支撑默认配置 → 保留默认（不应用档位覆盖）。
                            eprintln!(
                                "[gpu-profile] 模型 {model_name} 保留默认配置：显存需求 {} ≤ 可用 {}（{}）{calibrate_note}",
                                mangosteen_platform::fs::human_bytes(default_vram),
                                mangosteen_platform::fs::human_bytes(vram_bytes),
                                gpu_model,
                            );
                        } else {
                            // 默认配置放不下 → 应用 GPU 自适应档位。
                            let profile = mangosteen_models::select_gpu_profile(
                                &gpu_model,
                                Some(vram_bytes),
                                &default_spec.gpu_profiles,
                            );
                            let spec =
                                mangosteen_models::apply_gpu_profile(&default_spec, &profile);
                            eprintln!(
                                "[gpu-profile] 模型 {model_name} 应用 GPU 档位：{}（{}，{}，默认需求 {} > 可用）",
                                gpu_model,
                                if gpu_model.trim().is_empty() { "未知型号" } else { "已选实例" },
                                mangosteen_platform::fs::human_bytes(vram_bytes),
                                mangosteen_platform::fs::human_bytes(default_vram),
                            );
                            // 字段级切换日志（默认 → 档位）
                            eprintln!(
                                "[gpu-profile]   batch: 默认 {} → 档位 {}",
                                cloud_plan.engine.batch_size, spec.batch
                            );
                            eprintln!(
                                "[gpu-profile]   gpu_layers: 默认 {} → 档位 {}",
                                cloud_plan.engine.gpu_layers, spec.gpu_layers
                            );
                            eprintln!(
                                "[gpu-profile]   cache_k: 默认 {} → 档位 {}",
                                cloud_plan.engine.kv_cache_type_k.as_cli_value(),
                                spec.cache_k
                            );
                            eprintln!(
                                "[gpu-profile]   cache_v: 默认 {} → 档位 {}",
                                cloud_plan.engine.kv_cache_type_v.as_cli_value(),
                                spec.cache_v
                            );
                            eprintln!(
                                "[gpu-profile]   flash_attn: 默认 {} → 档位 {}",
                                cloud_plan.engine.flash_attention, spec.flash_attn
                            );
                            eprintln!(
                                "[gpu-profile]   extra_args: 已按档位替换（{} 项）",
                                spec.extra_args.len()
                            );
                            apply_gpu_profile_to_plan(&mut cloud_plan, &spec);
                        }
                    }
                    Err(e) => {
                        eprintln!("[gpu-profile] 档位表解析失败（沿用模板顶层参数）：{e}");
                    }
                }
            }
        }
        // ---- 显存感知的上下文自动扩展（64K 保底 → 128K / 256K）----
        // 实例选定后按真实显存重新评估上下文：模板声明值（≥65536）为下限，
        // 显存足够时在 128K / 256K 中自动取最大可承载档；用户显式 --context
        // 时完全尊重，不覆盖。ComfyUI 非对话模型跳过。
        {
            let (gpu_model, vram_bytes, explicit_ctx) = plan
                .cloud
                .as_ref()
                .map(|c| {
                    (
                        c.gpu_model.clone(),
                        c.vram_bytes_per_gpu,
                        c.context_explicit,
                    )
                })
                .unwrap_or_default();
            let engine = cloud_plan.engine.engine;
            // 通过引擎能力表判断（固定端口引擎如 ComfyUI 为非对话工作流，不参与上下文扩展），
            // 避免主链路出现引擎字面量（C3 分层门禁）。
            let supports_context = mangosteen_engine::engine_capabilities(engine)
                .fixed_port
                .is_none();
            if !explicit_ctx && supports_context && vram_bytes > 0 {
                // 0.85 安全系数：为权重加载、CUDA 图与运行时开销留余量
                // （与 vLLM gpu_memory_utilization 默认 0.85 一致）。
                let available = (vram_bytes as f64 * 0.85) as u64;
                let base_ctx = cloud_plan.engine.context_size.max(65_536);
                let base_vram = cloud_plan.vram_bytes_per_gpu;
                let weight_vram = plan.model.file_size_bytes;
                let native = (plan.model.native_context > 0).then_some(plan.model.native_context);
                let chosen = mangosteen_models::auto_context_tier(
                    base_ctx,
                    base_vram,
                    weight_vram,
                    native,
                    available,
                );
                if chosen > cloud_plan.engine.context_size {
                    eprintln!(
                        "[auto-context] {gpu_model} 可用 {} → 上下文自动扩展 {} → {}（64K 保底，128K/256K 按需升档）",
                        mangosteen_platform::fs::human_bytes(vram_bytes),
                        cloud_plan.engine.context_size,
                        chosen,
                    );
                    cloud_plan.engine.context_size = chosen;
                    plan.assessment.context_len = chosen;
                    // 同步模板/档位注入的上下文 flag，避免日志与实际启动参数不一致。
                    for flag in ["--max-model-len", "--context"] {
                        if cloud_plan.engine.extra_args.iter().any(|a| a == flag) {
                            set_flag_value(
                                &mut cloud_plan.engine.extra_args,
                                flag,
                                &chosen.to_string(),
                            );
                        }
                    }
                    // YaRN 外推参数随上下文同步提升（Qwen3-0.6B 32K→64K/128K/256K）：
                    // vLLM 0.31.0 通过 `--hf-overrides` 下发，需同步更新 JSON 中的
                    // max_position_embeddings 与 rope_scaling.factor。
                    if let Some(pos) = cloud_plan
                        .engine
                        .extra_args
                        .iter()
                        .position(|a| a == "--hf-overrides")
                    {
                        if pos + 1 < cloud_plan.engine.extra_args.len() {
                            if let Ok(mut override_val) = serde_json::from_str::<serde_json::Value>(
                                &cloud_plan.engine.extra_args[pos + 1],
                            ) {
                                if let Some(obj) = override_val.as_object_mut() {
                                    obj.insert(
                                        "max_position_embeddings".into(),
                                        serde_json::json!(chosen),
                                    );
                                    if let Some(native_ctx) = native {
                                        let factor = chosen.div_ceil(native_ctx).max(1);
                                        if let Some(rope) = obj
                                            .get_mut("rope_scaling")
                                            .and_then(|r| r.as_object_mut())
                                        {
                                            rope.insert("factor".into(), serde_json::json!(factor));
                                        }
                                    }
                                    cloud_plan.engine.extra_args[pos + 1] =
                                        override_val.to_string();
                                }
                            }
                        }
                    }
                }
            }
        }
        cloud_plan.local_port = p.local_port;
        cloud_plan.engine_port = plan
            .cloud
            .as_ref()
            .map(|c| c.engine_port)
            .unwrap_or(cloud_plan.engine_port);
        // 复用历史台账端口对时，模板声明的独占端口（或引擎能力表固定端口）必须
        // 生效，否则健康探测与隧道会指向旧通用端口（8080+N）而永远 not_ready。
        let fixed = mangosteen_engine::plugin_for(cloud_plan.engine.engine)
            .and_then(|p| p.declared_port(&cloud_plan.engine.extra_args))
            .or_else(|| {
                mangosteen_engine::engine_capabilities(cloud_plan.engine.engine).fixed_port
            });
        if let Some(fixed) = fixed {
            cloud_plan.engine_port = fixed;
        }
        cloud_plan.engine.port = cloud_plan.engine_port;
        cloud_plan.node_ip = plan.cloud.as_ref().and_then(|c| c.node_ip.clone());
        cloud_plan.node_ssh_port = plan.cloud.as_ref().and_then(|c| c.node_ssh_port);
        cloud_plan.node_ssh_user = plan.cloud.as_ref().and_then(|c| c.node_ssh_user.clone());
        // TLS 证书钉扎路径同步到 cloud_plan（Bug 3 修复）：上面写入的是
        // plan.cloud 的副本，这里显式同步，保证 commit_cloud_inner 读到。
        cloud_plan.tls_cert_path = plan.cloud.as_ref().and_then(|c| c.tls_cert_path.clone());
        // Scheduler::apply_selection 回填的厂商 / GPU 型号 / 显存也必须同步，
        // 否则下方 plan.cloud = Some(cloud_plan) 会用旧副本覆盖它们：
        // 台账表现为 provider/gpu_model 为空、fallback_trail = [""]，
        // CLI 摘要随之误报「发生算力降级：」且落位形态丢失 GPU 型号。
        if let Some(applied) = plan.cloud.as_ref() {
            if !applied.provider.trim().is_empty() {
                cloud_plan.provider = applied.provider.clone();
                cloud_plan.gpu_model = applied.gpu_model.clone();
                cloud_plan.vram_bytes_per_gpu = applied.vram_bytes_per_gpu;
            }
        }
        plan.cloud = Some(cloud_plan);

        // 模型量化当前暂不激活：不执行任何量化处理，也不把阶段标记为
        // Skipped/Done；启动链路直接使用模板声明的 GGUF 文件。
        Ok(PreparedCloud {
            id: id.to_string(),
            plan,
            ssh,
            workdir: p.workdir,
        })
    }

    /// **启动模型阶段**：拉起引擎并等待 `/health`。
    ///
    /// perf trace 由 `commit_cloud_inner` 统一管理，避免嵌套实例导致
    /// 输出两次 `[perf] ═══ 部署耗时汇总`（2026-12-03 修复）。
    pub fn commit_cloud(
        &self,
        prepared: PreparedCloud,
        sink: crate::progress::ProgressSink<'_>,
    ) -> MnResult<DeploymentPlan> {
        // 失败兜底收敛（2026-12-03）：具体阶段的失败由 stage_fail 上报，
        // 终态 Failed 由 deploy_with_progress 统一兜底，这里不再重复补 Failed。
        self.commit_cloud_inner(prepared, sink)
    }
}
