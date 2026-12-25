//! 拆分自 lifecycle.rs：Orchestrator 生命周期方法组。
use super::*;

/// `finish_start` 的参数对象（军规十一 C12：函数入参 ≤ 5）。
///
/// 字段与部署计划一一对应：改这里比追加位置参数更安全，也不会
/// 在调用点出现「两个 u16 谁在本地端口」这类易错顺序。
struct FinishStartParams<'a> {
    id: &'a str,
    local_port: u16,
    node_host: &'a str,
    node_ssh_port: u16,
    sink: crate::progress::ProgressSink<'a>,
    api_key: Option<&'a str>,
    engine: mangosteen_core::config::InferenceEngine,
    tls_cert_path: Option<&'a str>,
}

impl Orchestrator {
    /// **启动服务**（开机 + 起推理进程 + 重建隧道 + 探活）。
    ///
    /// 与重新部署的区别：不重新建实例、不重新装依赖、不重新下权重，
    /// 只把停掉的东西拉起来。云端权重与二进制都还在盘上，所以通常十几秒就能用。
    ///
    /// 支持两类节点：
    ///
    /// | 节点来源 | 启动动作 |
    /// |---|---|
    /// | 云厂商实例 | 开机 → 起 `llama-server` → 重建隧道 → 等 `/health` |
    /// | 自定义节点 | 起 `llama-server` → 重建隧道 → 等 `/health`（机器本就开着） |
    pub fn start_service(&self, id: &str) -> MnResult<()> {
        self.start_service_with_progress(id, &crate::progress::noop_sink)
    }

    /// 带进度上报的启动服务（部署页点「部署」复用实例时走这里）。
    pub fn start_service_with_progress(
        &self,
        id: &str,
        sink: crate::progress::ProgressSink<'_>,
    ) -> MnResult<()> {
        use crate::progress::{DeployStage, StageOutcome};

        let record = self
            .state
            .get(id)?
            .ok_or_else(|| MnError::bad_request(format!("部署 `{id}` 不存在")))?;
        let plan = record.plan;
        let cloud_plan = plan
            .cloud
            .clone()
            .ok_or_else(|| MnError::bad_request("台账缺少云端方案，无法启动".to_string()))?;

        // ---- 端口对一致性检查（多模型同节点）----
        //
        // 端口对 (local_port, engine_port) 已在 prepare_inner 统一分配并绑定。
        // 复用路径直接使用台账中的端口对，不再重新分配。
        // 仅做防御性检查：若台账中的端口对与其它活跃部署冲突，记录警告但不改端口
        // （端口对分配时已保证全局唯一，冲突只可能来自历史数据异常）。
        let port_conflict = self.state.list().unwrap_or_default().into_iter().find(|r| {
            if r.plan.id == id || !r.status.is_active() {
                return false;
            }
            let c = match r.plan.cloud.as_ref() {
                Some(c) => c,
                None => return false,
            };
            // 检查 local_port 或 engine_port 是否冲突
            c.local_port == cloud_plan.local_port || c.engine_port == cloud_plan.engine_port
        });
        if let Some(other) = port_conflict {
            eprintln!(
                "[start] 警告：部署 {} 的端口对 ({},{}) 与部署 {} 冲突，可能导致端口占用",
                id, cloud_plan.local_port, cloud_plan.engine_port, other.plan.id
            );
            // 不改端口：端口对已绑定，改端口会破坏 local↔remote 映射关系。
            // 真正的冲突应在分配阶段避免，此处仅记录供排查。
        }

        sink(
            DeployStage::Selecting,
            StageOutcome::Done,
            format!(
                "复用已有实例：{}（不重新创建、不重新下载）",
                cloud_plan
                    .node_ip
                    .clone()
                    .unwrap_or_else(|| "已登记节点".to_string())
            ),
        );
        // 依赖与引擎已在节点上（上次部署装过），这里直接跳过配置阶段，
        // 只在下方校验二进制存在性。
        sink(
            DeployStage::Configuring,
            StageOutcome::Skipped,
            "节点环境沿用上次部署：依赖与 llama-server 已就绪，跳过重复安装".to_string(),
        );
        sink(
            DeployStage::Downloading,
            StageOutcome::Skipped,
            "模型文件沿用上次部署：跳过重新下载".to_string(),
        );

        self.state
            .set_status(id, DeploymentStatus::Provisioning, None)?;

        let mark_failed = |st: &mangosteen_core::state::StateStore, e: &MnError| {
            let _ = st.set_status(id, DeploymentStatus::Failed, Some(e.to_string()));
        };

        match &plan.origin {
            ComputeOrigin::Cloud {
                provider,
                instance_id,
            } => {
                let launch_config = self.cloud_launch_config(&cloud_plan)?;
                // ---- 自定义节点：机器本就开着，只需起进程 + 建隧道 ----
                if let Some(target) = self.device_target_for(&cloud_plan) {
                    // 即使是复用节点，也必须重新验证连接：节点可能换过密码、
                    // 重启过 sshd、清理过 authorized_keys，不能因为台账存在就跳过。
                    let target =
                        match mangosteen_provider::orchestrator::configure_existing_ssh_access(
                            &target,
                        ) {
                            Ok(verified) => verified,
                            Err(e) => {
                                mark_failed(&self.state, &e);
                                return Err(e);
                            }
                        };
                    sink(
                        DeployStage::Configuring,
                        StageOutcome::Running,
                        format!("正在重新测试复用节点连接：{}:{}", target.host, target.port),
                    );
                    if let Err(e) = mangosteen_engine::remote::ssh_exec(&target, "true", 30) {
                        mark_failed(&self.state, &e);
                        return Err(e);
                    }
                    sink(
                        DeployStage::Configuring,
                        StageOutcome::Done,
                        "复用节点 SSH 连通性与免密登录确认成功".to_string(),
                    );
                    sink(
                        DeployStage::Launching,
                        StageOutcome::Running,
                        format!("正在启动推理引擎：{}:{}", target.host, target.port),
                    );
                    let workdir = self.config().cloud.remote_workdir.clone();
                    if let Err(e) = mangosteen_engine::node::start_node_engine(
                        &target,
                        &workdir,
                        &launch_config,
                        cloud_plan.engine.engine,
                    ) {
                        mark_failed(&self.state, &e);
                        return Err(e);
                    }
                    let spec = mangosteen_provider::orchestrator::tunnel_spec_for(
                        &target,
                        cloud_plan.engine_port,
                        false,
                        if cloud_plan.local_port != 0 {
                            Some(cloud_plan.local_port)
                        } else {
                            return Err(MnError::bad_request(format!(
                                "部署 {id} 台账缺少 local_port（prepare 阶段未分配），无法重建隧道"
                            )));
                        },
                    );
                    let _ = self.tunnels().close(&spec);
                    let local_port = match self.tunnels().establish(&spec, Duration::from_secs(30))
                    {
                        Ok(t) => t.local_port,
                        Err(e) => {
                            mark_failed(&self.state, &e);
                            return Err(e);
                        }
                    };
                    if let Err(e) = self.finish_start(FinishStartParams {
                        id,
                        local_port,
                        node_host: &target.host,
                        node_ssh_port: target.port,
                        sink,
                        api_key: cloud_plan.api_key.as_deref(),
                        engine: cloud_plan.engine.engine,
                        tls_cert_path: cloud_plan.tls_cert_path.as_deref(),
                    }) {
                        mark_failed(&self.state, &e);
                        return Err(e);
                    }
                    return Ok(());
                }

                // ---- 云厂商实例：开机 → 起进程 → 建隧道 ----
                let mut cloud = self.cloud();
                let o = cloud.as_mut().ok_or_else(|| {
                    MnError::bad_request("未配置云端能力，无法操作云端部署".to_string())
                })?;
                sink(
                    DeployStage::Selecting,
                    StageOutcome::Running,
                    format!("正在开机实例 {instance_id} 并等待进入运行状态"),
                );
                if let Err(e) = o.power_on(provider, instance_id, &cloud_plan) {
                    mark_failed(&self.state, &e);
                    return Err(e);
                }
                // 重复节点/停止后重启也必须重新验证 SSH：不能因为实例 ID
                // 存在就跳过连通性测试。确认密码登录、公钥安装和免密登录
                // 都成功后，才允许进入启动模型阶段。
                let verified_ssh =
                    match o.service_target(provider, instance_id).and_then(|target| {
                        mangosteen_provider::orchestrator::configure_existing_ssh_access(&target)
                    }) {
                        Ok(target) => target,
                        Err(e) => {
                            mark_failed(&self.state, &e);
                            return Err(e);
                        }
                    };
                if let Err(e) = mangosteen_engine::remote::ssh_exec(&verified_ssh, "true", 30) {
                    mark_failed(&self.state, &e);
                    return Err(e);
                }
                sink(
                    DeployStage::Configuring,
                    StageOutcome::Done,
                    "复用节点 SSH 连通性与免密登录确认成功".to_string(),
                );
                sink(
                    DeployStage::Launching,
                    StageOutcome::Running,
                    format!("实例已运行，正在启动推理引擎：{instance_id}"),
                );
                if let Err(e) =
                    crate::engine_ops::start_service(o, provider, instance_id, &launch_config)
                {
                    mark_failed(&self.state, &e);
                    return Err(e);
                }
                let base = match o.establish_tunnel(provider, instance_id, &cloud_plan) {
                    Ok(b) => b,
                    Err(e) => {
                        mark_failed(&self.state, &e);
                        return Err(e);
                    }
                };
                let local_port = base
                    .rsplit(':')
                    .next()
                    .and_then(|p| p.trim_end_matches("/v1").parse::<u16>().ok())
                    .ok_or_else(|| {
                        MnError::bad_request(format!("隧道返回了无法解析的地址：{base}"))
                    })?;
                let host = verified_ssh.host.clone();
                let ssh_port = verified_ssh.port;
                if let Err(e) = self.finish_start(FinishStartParams {
                    id,
                    local_port,
                    node_host: &host,
                    node_ssh_port: ssh_port,
                    sink,
                    api_key: cloud_plan.api_key.as_deref(),
                    engine: cloud_plan.engine.engine,
                    tls_cert_path: cloud_plan.tls_cert_path.as_deref(),
                }) {
                    mark_failed(&self.state, &e);
                    return Err(e);
                }
                Ok(())
            }
        }
    }

    /// 启动成功后的公共收尾：等引擎就绪、写台账、上报阶段。
    ///
    /// ## 就绪判定（2026-12-03 修复）
    ///
    /// 此前这里自拼 `http://127.0.0.1:{port}/health`：
    /// - scheme 恒 http——llama.cpp 实际以 `--ssl-*` 起 HTTPS，引擎
    ///   已监听 https 时明文探测必然失败；
    /// - 路径硬编码 `/health`——能力表里 llama.cpp 的健康检查是
    ///   `/v1/models`，`/health` 根本不是该引擎的探测端点；
    /// - 证书钉扎/hostname 校验完全没做——就算侥幸走 https，
    ///   `127.0.0.1` 与自签证书 CN `llama-server` 不匹配照样 curl(60)。
    ///
    /// 现统一走 `EnginePlugin::probe_ready`：与 provision.rs 部署链路
    /// 同一判定入口，scheme/路径/预算全部由引擎插件给出，TLS 协商结果
    /// 从台账 `cloud_plan.tls` 读（prepare/commit 阶段已回写）。
    fn finish_start(&self, p: FinishStartParams<'_>) -> MnResult<()> {
        let FinishStartParams {
            id,
            local_port,
            node_host,
            node_ssh_port,
            sink,
            api_key,
            engine,
            tls_cert_path,
        } = p;
        use crate::progress::{DeployStage, StageOutcome};

        // 从台账读最新记录：prepare/commit 阶段已把 TLS 协商结果
        // （tls 标记）、证书钉扎路径与 model.file_size_bytes 一并
        // 落账，直接信台账而不是参数；一次读取同时取 cloud_plan 与
        // 模型规模，避免重复查盘。
        let record = self
            .state
            .get(id)?
            .ok_or_else(|| MnError::bad_request(format!("部署 {id} 台账记录已丢失")))?;
        let cloud_plan = record
            .plan
            .cloud
            .clone()
            .ok_or_else(|| MnError::bad_request(format!("部署 {id} 台账缺少云端方案")))?;

        let plugin = mangosteen_engine::builtin_plugin(engine);
        // 模型规模决定就绪预算（小模型 60s / 大模型 300s），与 provision
        // 的健康检查同一口径。直接用台账 plan.model.file_size_bytes——
        // 部署方案里就有，不必再查模型台账；为 0（元数据未填）时按
        // 大模型保守估计，避免预算过短误判超时。
        let model_size = if record.plan.model.file_size_bytes > 0 {
            record.plan.model.file_size_bytes
        } else {
            24 * 1024 * 1024 * 1024
        };
        let probe = plugin
            .as_ref()
            .map(|p| {
                p.probe_ready(
                    "127.0.0.1",
                    local_port,
                    cloud_plan.tls,
                    model_size,
                    api_key.or(cloud_plan.engine.api_key.as_deref()),
                )
            })
            .unwrap_or_else(|| mangosteen_engine::plugin::ReadyProbe {
                command_template: String::new(),
                url: format!(
                    "http://127.0.0.1:{local_port}{}",
                    mangosteen_engine::engine_capabilities(engine).health_path
                ),
                ready_budget_secs: self.config().scheduler.launch_timeout_secs,
                needs_api_key: api_key.is_some(),
            });
        // probe_ready 给出的 url 已是「隧道回环 + 正确 scheme + 正确路径」；
        // TLS + 钉扎证书时 http_with_key_full 内部会把 host 改写为证书 CN
        // `llama-server` 并 --resolve 回环（2026-12-03 修复）。
        let cacert = tls_cert_path.map(std::path::Path::new).or_else(|| {
            cloud_plan
                .tls_cert_path
                .as_deref()
                .map(std::path::Path::new)
        });
        mangosteen_engine::remote::wait_http_ready_full(
            &probe.url,
            Duration::from_secs(probe.ready_budget_secs.max(1)),
            Duration::from_secs(2),
            api_key.or(cloud_plan.engine.api_key.as_deref()),
            cacert,
        )?;
        sink(
            DeployStage::Launching,
            StageOutcome::Done,
            format!(
                "推理进程已就绪（{} 通过）· 本地端口 {local_port}",
                mangosteen_engine::engine_capabilities(engine).health_path
            ),
        );

        // 回写实际端口与节点信息：UI 展示的必须是「现在真能连的地址」
        if let Some(mut rec) = self.state.get(id)? {
            let mut plan = rec.plan.clone();
            if let Some(c) = plan.cloud.as_mut() {
                c.local_port = local_port;
                if !node_host.trim().is_empty() {
                    c.node_ip = Some(node_host.to_string());
                    c.node_ssh_port = Some(node_ssh_port);
                }
            }
            rec.plan = plan;
            // 只更新方案（保留状态），状态由状态机推进到 Ready
            self.state.update_plan(id, rec.plan)?;
        }
        // Provisioning → Ready 是合法迁移，走状态机而不是直接写字段，
        // 否则非法状态组合会悄悄落盘。
        self.state.set_status(id, DeploymentStatus::Ready, None)?;
        // 请求驱动刷新 ssh_info 缓存（2026-11-17 删除 sshmon 后台轮询后
        // 的两个填充点之一）：部署刚完成，实例 describe 数据是新鲜的，
        // 顺手填缓存让部署页「登陆方式」立即可用，用户无需再等一轮刷新。
        // 失败不致命——ssh_info HTTP 处理器未命中时会就地刷新兜底。
        let _ = self.refresh_ssh_info(id);
        sink(
            DeployStage::Tunneling,
            StageOutcome::Done,
            format!("本地网关已接通远端模型：127.0.0.1:{local_port}"),
        );
        Ok(())
    }

    /// 中止部署并**回滚**它产生的痕迹（实例只停不删）。
    ///
    /// ## 与 [`Orchestrator::stop`] 的区别
    ///
    /// | | `stop` | `abort_deployment` |
    /// |---|---|---|
    /// | 语义 | 系统侧彻底回收 | 用户取消一次**进行中/刚完成**的部署 |
    /// | 台账 | 保留记录，状态改 `destroyed` | 实例已创建→标 `stopped` 保留；未创建→**删除记录** |
    /// | 端口 | 释放 | 显式从预留表移除 |
    /// | 文件 | 不动 | 按 `delete_model_file` 决定 |
    ///
    /// ## 为什么实例只停不删
    ///
    /// 产品要求「取消/卸载都只停实例」。停机能立刻止住 GPU 计费，同时
    /// 保留已装好的依赖、引擎与已下载的权重——用户重试时不必再等几 GB。
    /// 真正销毁由系统按策略回收，或在用户删除自定义节点时处理。
    ///
    /// 台账在实例已存在时会保留为 `stopped`：`instance_id` 是「下次部署
    /// 复用同一台机器」的唯一依据，删掉记录等于丢失这条线索。
    ///
    /// ## 为什么要显式释放端口
    ///
    /// `prepare` 阶段调 `scheduler.decide` 时就把端口记进了 `reserved`
    /// 列表。若回滚不还回去，反复「部署→停止」会一点点吃光端口区间，
    /// 最终表现是「端口耗尽，部署失败」——而用户根本没跑过几个模型。
    ///
    /// ## `delete_file` 的边界
    ///
    /// 传 `Some(path)` 才删，且**以传入路径为准**而不是台账里的
    /// `model_path`：远端部署的 prepare 发生在下载之前，台账里那条
    /// 记录写的是空路径（文件当时还不存在），照它删等于什么也没删。
    /// 调用方（[`the pull job manager`] 的 abort 钩子）知道文件真正落在哪。
    ///
    /// 只有**本次部署下载的**文件才该删。若模型原本就在本地
    /// （用户点的是「启动」而非「下载并启动」），删掉它等于卸载用户
    /// 已有的资产——那不是「停止部署」，是「删除模型」。
    pub fn abort_deployment(
        &self,
        id: &str,
        delete_file: Option<&std::path::Path>,
    ) -> MnResult<()> {
        let record = self.state.get(id)?;

        // 1) 停止云端实例（**不销毁**）
        //
        // 产品要求：部署中途取消只停实例，不删机器。停机能立刻止住 GPU 计费，
        // 又保留已装好的依赖、引擎与已下载的权重，用户再次部署时能直接复用。
        // 销毁由系统按策略回收，避免「取消一次就白下几个 GB」。
        if let Some(rec) = &record {
            match &rec.plan.origin {
                ComputeOrigin::Cloud {
                    provider,
                    instance_id,
                } => {
                    let vendor_managed = !provider.trim().is_empty()
                        && !instance_id.trim().is_empty()
                        && rec
                            .plan
                            .cloud
                            .as_ref()
                            .and_then(|c| c.device_id.as_ref())
                            .is_none();
                    if vendor_managed {
                        if let Some(o) = self.cloud().as_mut() {
                            // 先停推理进程（可能已经起来了），再关机。
                            let _ = crate::engine_ops::stop_service_on_port(
                                o,
                                provider,
                                instance_id,
                                rec.plan
                                    .cloud
                                    .as_ref()
                                    .map(|c| c.engine_port)
                                    .unwrap_or(8080),
                                None,
                            );
                            // 关机失败意味着仍在计费：这是唯一必须让用户知道的事。
                            if let Err(e) = o.power_off(provider, instance_id) {
                                return Err(MnError::Network {
                                    stage: "回滚（停止实例）".to_string(),
                                    reason: format!(
                                        "实例 {instance_id} 关机失败，可能仍在计费：{e}"
                                    ),
                                });
                            }
                        }
                    }
                }
            }

            // 2) 释放端口预留
            if let Some(port) = rec.plan.local_access_port() {
                self.scheduler().release_port(port);
            }
            // 关隧道：机器已关，留着只会反复重连
            let _ = self.tunnels().close_all();
            if let Some(o) = self.cloud().as_mut() {
                let _ = o.tunnels_mut().close_all();
            }
        }

        // 3) 按需删文件（以调用方给的路径为准，见方法文档）
        if let Some(p) = delete_file {
            if p.is_file() {
                let _ = std::fs::remove_file(p);
            }
            // 顺手清掉续传残留（`<name>.gguf.part`）
            let part = p.with_extension("gguf.part");
            if part.is_file() {
                let _ = std::fs::remove_file(&part);
            }
            // 还有 `<name>.gguf.sha256` 之类的旁注文件
            let mut side = p.as_os_str().to_owned();
            side.push(".sha256");
            let side = PathBuf::from(side);
            if side.is_file() {
                let _ = std::fs::remove_file(&side);
            }
        }

        // 4) 台账：实例已创建 → 标 `stopped` 保留（实例 ID 是复用依据）；
        //    还没创建 → 删除记录（这次尝试确实什么都没留下）。
        let has_instance = record
            .as_ref()
            .map(|r| {
                let cloud_id = match &r.plan.origin {
                    ComputeOrigin::Cloud { instance_id, .. } => !instance_id.trim().is_empty(),
                };
                // 自定义节点没有容器 ID，但绑定设备存在；机器本身就是「实例」。
                let has_device = r
                    .plan
                    .cloud
                    .as_ref()
                    .and_then(|c| c.device_id.as_ref())
                    .map(|d| !d.trim().is_empty())
                    .unwrap_or(false);
                cloud_id || has_device
            })
            .unwrap_or(false);
        if has_instance {
            // 状态迁移：Planned/Provisioning/Ready/Failed 都必须能落到 Stopped
            // （见 `DeploymentRecord::transition` 的允许集合）。
            self.state.set_status(
                id,
                DeploymentStatus::Stopped,
                Some("部署已取消；实例已停止保存，可再次部署复用".to_string()),
            )?;
        } else {
            self.state.remove(id)?;
        }
        Ok(())
    }
    /// 部署前清理该模型的**历史残留部署记录**，让每次部署都从头开始。
    ///
    /// ## 为什么必须在部署前清
    ///
    /// 用户重复部署同一模型时，台账里可能留着上一次的记录（`ready` /
    /// `provisioning` / `stopped` / `failed`）。这些记录会带来两类错误：
    ///
    /// 1. **唯一性检查误判**：同模型存在「活跃」记录时直接拒绝部署，
    ///    但那个实例往往早就没了；
    /// 2. **UI 直接显示上次结果**：进度轮询读到残留的 `ready` 记录，
    ///    表现为「点部署瞬间提示部署完成」——实际一个资源都没创建。
    ///
    /// 所以每次部署前先把这个模型的历史记录清干净。
    ///
    /// ## 只清状态，不删资源
    ///
    /// - **不删远端文件**：模型权重、mmproj、MTP 是下次部署最贵的部分，
    ///   下载阶段会重新校验并复用；
    /// - **不关机、不销毁实例**：节点复用由部署流程自己按 GPU 型号匹配；
    ///   这里只停掉该模型自己的推理进程（按它自己的端口），
    ///   避免新进程起来时端口/显存被旧进程占住。
    ///
    /// 返回被清理的记录条数。
    pub fn purge_model_deployments(&self, model_id: &str) -> MnResult<usize> {
        let records = self.state.list()?;
        let mut removed = 0usize;
        for rec in records {
            let id = mangosteen_core::model::ModelEntry::derive_id(
                &rec.plan.model.name,
                rec.plan.model.quant,
                rec.plan.model.alias.as_deref(),
            );
            if id != model_id {
                continue;
            }
            // 只停本模型自己的推理进程（按端口定位——端口与模型强绑定且全局唯一），
            // 绝不 pkill 全节点，避免误杀同节点其它模型。
            let mut remote_targets: Vec<mangosteen_engine::remote::SshTarget> = Vec::new();
            if let Some(cloud) = rec.plan.cloud.as_ref() {
                let port = cloud.engine_port;
                if let Some(target) = self.device_target_for(cloud) {
                    // 自定义节点：直接 SSH 停进程（端口与模型强绑定，按端口精确停止）
                    // 引擎感知（2026-11-25）：多态分发到引擎插件
                    let workdir = self.config().cloud.remote_workdir.clone();
                    let engine = rec
                        .plan
                        .cloud
                        .as_ref()
                        .map(|c| c.engine.engine)
                        .unwrap_or_default();
                    match mangosteen_engine::plugin_for(engine) {
                        Some(p) => {
                            let _ = p.stop_on_port(&target, &workdir, port);
                        }
                        None => {
                            // 未注册引擎：保守判断，不执行停止
                        }
                    }
                    remote_targets.push(target);
                } else {
                    let ComputeOrigin::Cloud {
                        provider,
                        instance_id,
                    } = &rec.plan.origin;
                    // 云厂商实例：走驱动停进程（端口与模型强绑定，按端口精确停止），
                    // **不关机**
                    if !provider.trim().is_empty() && !instance_id.trim().is_empty() {
                        if let Some(o) = self.cloud().as_mut() {
                            // 端口全局唯一绑定模型，直接按端口停
                            let _ = crate::engine_ops::stop_service_on_port(
                                o,
                                provider,
                                instance_id,
                                port,
                                rec.plan.cloud.as_ref().map(|c| c.engine.engine),
                            );
                            // 厂商实例：取 SSH 目标用于清理下载残留（失败不阻断）
                            if let Ok(t) = o.service_target(provider, instance_id) {
                                remote_targets.push(t);
                            }
                        }
                    }
                }
            }
            // 清理该模型在远端的下载残留（断点文件/脚本/pid/日志）：
            // 上次中断的 aria2c/curl 残留会让新下载「0 字节停滞」误判。
            // 残留文件按部署方案里的 model_path 派生；辅助文件（mmproj/MTP）
            // 同样清理。失败只留日志，不阻断清理流程。
            for t in &remote_targets {
                if let Some(cloud) = rec.plan.cloud.as_ref() {
                    for p in std::iter::once(cloud.model_path.clone())
                        .chain(cloud.auxiliary_downloads.iter().map(|a| a.path.clone()))
                    {
                        match mangosteen_engine::remote::clean_model_download_artifacts(t, &p) {
                            Ok(n) if n > 0 => {
                                eprintln!("[purge] 已清理 {} 的 {} 个下载残留", p, n);
                            }
                            Ok(_) => {}
                            Err(e) => {
                                eprintln!("[purge] 清理 {} 下载残留失败（不阻断）：{e}", p)
                            }
                        }
                    }
                }
            }
            // 释放该记录占用的本地端口预留，否则反复部署会吃光端口区间。
            if let Some(port) = rec.plan.local_access_port() {
                self.scheduler().release_port(port);
            }
            self.state.remove(&rec.plan.id)?;
            removed += 1;
        }
        Ok(removed)
    }

    /// 根据本地映射端口与远端引擎端口的实时探测结果刷新台账。
    ///
    /// `mapped=true` 表示本地端口能访问对应远端 `/health`，且方案中记录了
    /// 远端引擎端口；这时记录可视为 Ready（**含 Failed 的探测自愈**：
    /// 瞬时探测失败翻成的 Failed 在端口恢复服务后必须能翻回 Ready，
    /// 否则记录永久卡死，对话页签看不到该模型）。
    /// `mapped=false` 时，旧的 Ready 记录标为 Failed，避免历史台账
    /// 继续冒充可用实例。
    ///
    /// 正在部署的 Planned/Provisioning 不在这里处理，避免后台 5 秒探测在
    /// 节点创建、下载或启动期间把正常进行中的任务提前判成失败。
    ///
    /// Stopped 同样跳过：它是用户的显式动作态（停止服务后隧道必然不通），
    /// 不能因为「探测不到」降级成 Failed——否则破坏「停止保留实例、
    /// 可再启动」的生命周期。
    pub fn refresh_deployment_mapping(&self, id: &str, mapped: bool) -> MnResult<()> {
        let Some(record) = self.state.get(id)? else {
            return Ok(());
        };
        if record.status == DeploymentStatus::Destroyed
            || matches!(
                record.status,
                DeploymentStatus::Planned
                    | DeploymentStatus::Provisioning
                    | DeploymentStatus::Stopped
            )
        {
            return Ok(());
        }
        let next = if mapped {
            DeploymentStatus::Ready
        } else {
            DeploymentStatus::Failed
        };
        if record.status != next {
            let detail = if mapped {
                "本地端口与远端引擎端口映射存在，健康检查通过".to_string()
            } else {
                "本地端口与远端引擎端口映射不存在或健康检查失败".to_string()
            };
            self.state.set_status(id, next, Some(detail))?;
        }
        Ok(())
    }

    /// 标记云端实例已失效：保留历史记录但不再参与复用，
    /// 让下一次部署可以按用户当前 GPU 选择创建新实例。
    pub fn invalidate_deployment(&self, id: &str, reason: &str) -> MnResult<()> {
        let Some(record) = self.state.get(id)? else {
            return Ok(());
        };
        if record.status != DeploymentStatus::Destroyed {
            self.state
                .set_status(id, DeploymentStatus::Destroyed, Some(reason.to_string()))?;
        }
        Ok(())
    }

    /// 停止全部部署。
    pub fn stop_all(&self) -> Vec<(String, String)> {
        let ids: Vec<String> = self
            .state
            .list_active()
            .unwrap_or_default()
            .into_iter()
            .map(|r| r.plan.id)
            .collect();
        let mut errors = Vec::new();
        for id in ids {
            if let Err(e) = self.stop(&id) {
                errors.push((id, e.to_string()));
            }
        }
        errors
    }
    /// 关闭网关：停止全部部署，释放资源。
    pub fn shutdown(&self) -> Vec<(String, String)> {
        self.stop_all()
    }

    /// 部署超时看门狗：把累计超过 [`PROVISIONING_TIMEOUT_SECS`] 仍未就绪的
    /// `provisioning` 记录判为失败并回收节点。
    ///
    /// ## 为什么必须有这条
    ///
    /// `provisioning` 覆盖「建实例 → 配置环境 → 远端下载权重 → 拉起引擎 →
    /// 探活」全程。大模型（几十 GB 权重）在慢链路下很容易超过 10 分钟，
    /// 此时部署线程还在跑，但用户侧看到的只是「一直 provisioning」。
    /// 如果不设上限，这条记录会永久占着 GPU 实例计费，且因为状态是
    /// active，后续同模型部署还会被唯一性检查挡住。
    ///
    /// ## 判定口径
    ///
    /// - 只处理 `Provisioning`：`Ready`/`Stopped`/`Failed` 都不是「还在部署」。
    /// - 只处理**累计**超时：`updated_at` 每次状态写入都会刷新，因此
    ///   「阶段推进中」的部署不会被误杀——真正卡住的部署其 `updated_at`
    ///   会停在最后一次进展上。
    /// - 回收动作复用 [`Self::rollback_failed_cloud`] 的同一套语义：
    ///   按模型名停进程 → 关隧道 → 厂商实例关机（共享节点除外）→ 标 `failed`。
    ///   机器保留（停机不销毁），用户修好配置可直接重新部署复用。
    ///
    /// 返回被处理的部署 ID 列表（供调用方打日志/上报）。
    pub fn reap_timed_out_provisioning(&self) -> Vec<String> {
        let now = mangosteen_core::time::now_unix();
        let records = match self.state.list() {
            Ok(r) => r,
            Err(e) => {
                eprintln!("[deploy-watchdog] 读取台账失败，跳过本轮：{e}");
                return Vec::new();
            }
        };
        let mut reaped = Vec::new();
        for rec in records {
            if rec.status != DeploymentStatus::Provisioning {
                continue;
            }
            let timeout = crate::provisioning_timeout_for(&rec) as i64;
            let age = now.saturating_sub(rec.updated_at);
            if age < timeout {
                continue;
            }
            let id = rec.plan.id.clone();
            // 复用启动失败的回滚路径：停进程、关隧道、关机（共享节点跳过）、
            // 台账标 Failed。它内部已处理「厂商实例 vs 自建设备」的差异。
            // SSH 目标优先用台账可推导的（自定义节点 / 厂商 service_target），
            // 推导不出时退回 host/port/user 占位（密钥走默认 ~/.ssh）。
            let ssh = self
                .tunnel_target_for(&rec)
                .unwrap_or_else(|| fallback_ssh_for(&rec));
            let workdir = self.config().cloud.remote_workdir.clone();
            let note = MnError::Network {
                stage: "部署超时".to_string(),
                reason: format!(
                    "部署累计 {} 分钟未就绪，已自动取消并回收节点。\
                     常见原因：模型过大下载缓慢、节点 SSH/网络中断、\
                     引擎启动后健康检查始终未通过。机器已停机保存，\
                     修复后可重新部署复用。",
                    timeout / 60
                ),
            };
            self.rollback_failed_cloud(&id, &ssh, &workdir, &rec.plan.origin, &note);
            // rollback_failed_cloud 内部已标 failed；这里再兜底一次，
            // 覆盖「台账缺 cloud 字段」等它无法处理的边角。
            if let Ok(Some(after)) = self.state.get(&id) {
                if after.status == DeploymentStatus::Provisioning {
                    let _ = self.state.set_status(
                        &id,
                        DeploymentStatus::Failed,
                        Some(note.to_string()),
                    );
                }
            }
            eprintln!(
                "[deploy-watchdog] 部署 {id} 超过 {}s 未就绪，已标记 failed 并回收节点",
                timeout
            );
            reaped.push(id);
        }
        reaped
    }
}
