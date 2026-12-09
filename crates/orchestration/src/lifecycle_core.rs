//! 拆分自 lifecycle.rs：Orchestrator 生命周期方法组。
use super::*;

impl Orchestrator {
    /// API 网关启动后的业务自恢复：根据持久化台账恢复已部署模型的完整状态。
    ///
    /// 恢复步骤：
    /// 1. 查询云端实例实际状态（running/stopped）
    /// 2. 同步台账状态与实际状态
    /// 3. 对于应该运行的实例（厂商侧 running + 台账 ready/failed）：
    ///    - 重建 SSH 隧道
    ///    - 启动推理进程（如果进程未运行）
    ///    - 更新台账为 ready
    /// 4. 对于不应该运行的实例（厂商侧 stopped + 台账 ready）：
    ///    - 删除台账记录（停止后已删除，不应存在）
    ///
    /// 注意：由于采用方案A（停止后删除台账记录），stopped状态的记录不存在，
    /// 因此恢复机制无法恢复stopped状态的部署。只有ready/failed状态的记录会被恢复。
    ///
    /// GPU 节点和远端模型进程可能在 API 网关重启期间继续运行；本地
    /// `TunnelManager` 是进程内状态，重启后必须重新建立映射，否则台账虽是
    /// `ready`，对话仍找不到本地端口。
    pub fn restore_deployment_tunnels(&self) -> Vec<String> {
        let records = match self.state.list() {
            Ok(records) => records,
            Err(e) => return vec![format!("读取部署台账失败：{e}")],
        };
        let mut errors = Vec::new();

        for record in records {
            // 只处理云端部署（有 cloud plan）
            let Some(cloud_plan) = record.plan.cloud.clone() else {
                continue;
            };

            // 获取云端实例实际状态
            let instance_state = self.query_instance_state(&record);

            let id = record.plan.id.clone();
            let ComputeOrigin::Cloud {
                provider,
                instance_id,
            } = &record.plan.origin;

            // 情况1：云端实例已停止，但台账显示 ready/failed → 删除台账记录
            if matches!(
                instance_state,
                Some(mangosteen_core::cloud::InstanceState::Stopped)
            ) && matches!(
                record.status,
                DeploymentStatus::Ready | DeploymentStatus::Failed
            ) {
                eprintln!("[restore] {id}：云端实例已停止，删除台账记录");
                if let Err(e) = self.state.remove(&id) {
                    errors.push(format!("{id}：删除台账记录失败：{e}"));
                }
                continue;
            }

            // 情况2：云端实例正在运行，台账为 ready/failed → 恢复隧道和进程
            if matches!(
                instance_state,
                Some(mangosteen_core::cloud::InstanceState::Running)
            ) && matches!(
                record.status,
                DeploymentStatus::Ready | DeploymentStatus::Failed
            ) {
                eprintln!("[restore] {id}：云端实例正在运行，恢复隧道和推理进程");

                // 恢复隧道
                // UI 重启或网关重启时，只建立 SSH 隧道映射，**不修改台账中的 local_port**。
                // local_port 是 CLI 部署时分配的固定端口，由配置文件的固定范围分配，
                // 不应随 UI 重启而改变。CLI 和 UI 共用同一套底层实现，端口分配必须一致。
                // 例外：若 establish 因端口占用/残留隧道被迫换端口，必须回写台账，
                // 否则 runprobe 探测旧端口、业务路由也指向旧端口。
                let local_port =
                    match self.establish_tunnel_for(&id, &cloud_plan, provider, instance_id) {
                        Ok(port) => port,
                        Err(e) => {
                            errors.push(format!("{id}：恢复隧道失败：{e}"));
                            continue;
                        }
                    };
                // 回写台账：若 establish 换了端口，台账必须同步
                if local_port != cloud_plan.local_port {
                    if let Ok(Some(mut rec)) = self.state.get(&id) {
                        if let Some(c) = rec.plan.cloud.as_mut() {
                            c.local_port = local_port;
                        }
                        let _ = self.state.update_plan(&id, rec.plan);
                    }
                }

                // 检查并启动推理进程（如果进程未运行）
                if let Some(target) = self.device_target_for(&cloud_plan) {
                    // 自定义节点路径
                    // 引擎感知探活（2026-11-25 P0 修复）：多态分发到引擎插件
                    let workdir = self.config().cloud.remote_workdir.clone();
                    let port = cloud_plan.engine_port;
                    let engine = cloud_plan.engine.engine;
                    // 引擎感知：统一走 EnginePlugin 插件方法，不再直接调用 llama_cpp 模块
                    let plugin = mangosteen_engine::builtin_plugin(engine);
                    let running = match plugin {
                        Some(p) => p.is_running(&target, &workdir, port).unwrap_or(false),
                        None => {
                            // 未注册引擎：保守判断为未运行，尝试启动
                            false
                        }
                    };

                    if !running {
                        eprintln!("[restore] {id}：推理进程未运行，尝试启动");
                        let launch_config = match self.cloud_launch_config(&cloud_plan) {
                            Ok(cfg) => cfg,
                            Err(e) => {
                                errors.push(format!("{id}：获取启动配置失败：{e}"));
                                continue;
                            }
                        };
                        if let Err(e) = mangosteen_engine::node::start_node_engine(
                            &target,
                            &workdir,
                            &launch_config,
                            cloud_plan.engine.engine,
                        ) {
                            errors.push(format!("{id}：启动推理进程失败：{e}"));
                            continue;
                        }
                    }
                } else {
                    // 云厂商实例路径
                    let mut cloud = self.cloud();
                    if let Some(o) = cloud.as_mut() {
                        let running = crate::engine_ops::is_service_running(
                            o,
                            provider,
                            instance_id,
                            cloud_plan.engine_port,
                            None,
                        )
                        .unwrap_or(false);

                        if !running {
                            eprintln!("[restore] {id}：推理进程未运行，尝试启动");
                            let launch_config = match self.cloud_launch_config(&cloud_plan) {
                                Ok(cfg) => cfg,
                                Err(e) => {
                                    errors.push(format!("{id}：获取启动配置失败：{e}"));
                                    continue;
                                }
                            };
                            if let Err(e) = crate::engine_ops::start_service(
                                o,
                                provider,
                                instance_id,
                                &launch_config,
                            ) {
                                errors.push(format!("{id}：启动推理进程失败：{e}"));
                                continue;
                            }
                        }
                    }
                }

                // 等待健康检查通过（引擎插件决定健康检查路径）
                let engine = cloud_plan.engine.engine;
                let plugin = mangosteen_engine::builtin_plugin(engine);
                // 健康检查方案由引擎插件统一决定（scheme / insecure / 预算），
                // 与 provision.rs 保持一致，避免 TLS 判定分歧。
                // 获取 SSH target 用于 TLS 证书探测和远端模型大小查询：
                // 自定义节点用 device_target_for，云厂商实例用 service_target。
                let ssh_target = self.device_target_for(&cloud_plan).or_else(|| {
                    let mut cloud = self.cloud();
                    cloud
                        .as_mut()
                        .and_then(|o| o.service_target(provider, instance_id).ok())
                });
                let workdir = self.config().cloud.remote_workdir.clone();
                let model_size = ssh_target
                    .as_ref()
                    .and_then(|t| {
                        mangosteen_engine::remote::remote_file_size(t, &cloud_plan.model_path).ok()
                    })
                    .unwrap_or(24 * 1024 * 1024 * 1024);
                // 实际是否启用 HTTPS：云端计划标记 tls 且引擎插件判定证书就绪。
                let tls_on = ssh_target
                    .as_ref()
                    .and_then(|t| plugin.as_ref().map(|p| (p, t)))
                    .map(|(p, t)| {
                        let ready = p.tls_ready(t, &workdir);
                        p.tls_enabled(cloud_plan.tls && ready)
                    })
                    .unwrap_or(false);
                // 健康检查 URL/预算由引擎插件统一给出（probe_ready 的本地
                // 隧道 URL），与 provision.rs 保持一致，避免 TLS/路径判定分歧。
                // url 的 host 固定 127.0.0.1（隧道回环）。
                let health_probe_res = plugin
                    .as_ref()
                    .map(|p| {
                        p.probe_ready(
                            "127.0.0.1",
                            local_port,
                            tls_on,
                            model_size,
                            cloud_plan.engine.api_key.as_deref(),
                        )
                    })
                    .unwrap_or_else(|| mangosteen_engine::plugin::ReadyProbe {
                        command_template: String::new(),
                        url: format!(
                            "http://127.0.0.1:{local_port}{}",
                            mangosteen_engine::engine_capabilities(engine).health_path
                        ),
                        ready_budget_secs: 300,
                        needs_api_key: false,
                    });
                let health = health_probe_res.url;
                // 健康检查超时由引擎插件按模型规模给出。
                let timeout = Duration::from_secs(health_probe_res.ready_budget_secs);
                // safety 分支（改动点 2）：探活携带 API Key——启用
                // --api-key-file 的 llama-server 对 /health 同样鉴权
                let probe_key = cloud_plan.api_key.as_deref();
                // Bug 3 修复：证书钉扎路径传入 wait_http_ready_full。
                let cacert = cloud_plan
                    .tls_cert_path
                    .as_deref()
                    .map(std::path::Path::new);
                match mangosteen_engine::remote::wait_http_ready_full(
                    &health,
                    timeout,
                    Duration::from_secs(2),
                    probe_key,
                    cacert,
                ) {
                    Ok(_) => {
                        // 健康检查通过，更新台账为 ready
                        if let Err(e) = self.state.set_status(&id, DeploymentStatus::Ready, None) {
                            errors.push(format!("{id}：更新台账状态失败：{e}"));
                        } else {
                            eprintln!("[restore] {id}：恢复成功，状态已更新为 ready");
                        }
                    }
                    Err(e) => {
                        errors.push(format!("{id}：健康检查失败：{e}"));
                        // 健康检查失败，标记为 failed
                        let _ = self.state.set_status(
                            &id,
                            DeploymentStatus::Failed,
                            Some(format!("恢复后健康检查失败：{e}")),
                        );
                    }
                }
            }
        }
        errors
    }

    /// 为单个部署建立 SSH 隧道并回写台账端口。
    ///
    /// 供 `restore_deployment_tunnels`（批量恢复）与
    /// `restore_deployment_tunnel`（单个恢复）共用：
    /// - 自定义节点走 `tunnels().establish`；
    /// - 云厂商实例走 `orchestrator.establish_tunnel`；
    /// - 若 establish 因端口占用/残留隧道被迫换端口，回写台账 `local_port`。
    ///
    /// 返回实际监听的本地端口；失败返回 `Err(String)`（调用方自行决定
    /// 是 push 到 errors 还是直接返回）。
    fn establish_tunnel_for(
        &self,
        id: &str,
        cloud_plan: &mangosteen_core::plan::CloudPlan,
        provider: &str,
        instance_id: &str,
    ) -> Result<u16, String> {
        let actual_local_port;
        if let Some(target) = self.device_target_for(cloud_plan) {
            let spec = mangosteen_provider::orchestrator::tunnel_spec_for(
                &target,
                cloud_plan.engine_port,
                false,
                Some(cloud_plan.local_port),
            );
            let port = {
                let mut tunnels = self.tunnels();
                match tunnels.establish(&spec, Duration::from_secs(30)) {
                    Ok(t) => t.local_port,
                    Err(e) => return Err(format!("建立 SSH 隧道失败：{e}")),
                }
            };
            actual_local_port = port;
        } else {
            let mut cloud = self.cloud();
            let Some(orchestrator) = cloud.as_mut() else {
                return Err("未配置云端能力，无法建立隧道".to_string());
            };
            let base = orchestrator
                .establish_tunnel(provider, instance_id, cloud_plan)
                .map_err(|e| format!("建立 SSH 隧道失败：{e}"))?;
            actual_local_port = base
                .rsplit(':')
                .next()
                .and_then(|p| p.trim_end_matches("/v1").parse::<u16>().ok())
                .unwrap_or(cloud_plan.local_port);
        }
        // 回写台账：local_port 必须与隧道实际监听端口一致
        if actual_local_port != cloud_plan.local_port {
            if let Ok(Some(mut rec)) = self.state.get(id) {
                if let Some(c) = rec.plan.cloud.as_mut() {
                    c.local_port = actual_local_port;
                }
                let _ = self.state.update_plan(id, rec.plan);
            }
        }
        Ok(actual_local_port)
    }

    /// 恢复**单个部署**的 SSH 隧道（CLI 部署完成后通知网关调用）。
    ///
    /// ## 与 `restore_deployment_tunnels` 的差异
    ///
    /// - 不查询云厂商实例状态（不发起厂商 API 调用，避免限流 [226619]）；
    /// - 不删除台账记录（即使实例已关机也保留，由后续操作处理）；
    /// - 只建立隧道，不启动推理进程（远端引擎已在运行）；
    /// - 适用于「CLI 部署成功 → 通知已运行的网关节扭建立并持有隧道」
    ///   场景——隧道由网关进程持有，CLI 退出后依然有效。
    pub fn restore_deployment_tunnel(&self, id: &str) -> Result<(), String> {
        let record = match self.state.get(id) {
            Ok(Some(r)) => r,
            Ok(None) => return Err(format!("部署 `{id}` 不存在")),
            Err(e) => return Err(format!("读取台账失败：{e}")),
        };
        let Some(cloud_plan) = record.plan.cloud.clone() else {
            return Err(format!("部署 `{id}` 不是云端部署，无需恢复隧道"));
        };
        let ComputeOrigin::Cloud {
            provider: origin_provider,
            instance_id,
        } = &record.plan.origin;
        // provider 回退规则与 stop_service 相同：实例创建阶段失败的记录
        // origin.provider 可能为空，回退到 cloud.provider
        let provider = if !origin_provider.trim().is_empty() {
            origin_provider.clone()
        } else {
            cloud_plan.provider.clone()
        };
        if provider.trim().is_empty() {
            return Err(format!(
                "部署 `{id}` 缺少服务商信息（实例创建阶段失败），无法建立隧道"
            ));
        }

        // 只建隧道，**回写**台账中的 local_port（2026-11-30 修复）：
        // establish 若因端口占用/残留隧道被迫换端口，台账必须同步，
        // 否则 runprobe 探测的是旧端口、业务路由也指向旧端口，
        // 表现为「隧道建好了但模型 unactive / 连接被拒」。
        // establish_tunnel_for 内部已回写台账 local_port；此处只需确认成功。
        // 后续探活用 cloud_plan.local_port（已是回写后的值）。
        self.establish_tunnel_for(id, &cloud_plan, &provider, instance_id)?;

        // 主动触发一次运行状态检测（2026-11-25 用户裁决）：
        // 部署完成后 restore-tunnel 只建隧道不探活，runprobe 周期探测
        // （5s）还没跑到时 UI 显示 unactive，用户误以为部署失败。
        // 隧道刚建好立即探一次 /v1/models，结果写台账，
        // UI 立刻显示 active——不再需要手动 restart。
        if let Ok(Some(record)) = self.state.get(id) {
            if record.status == DeploymentStatus::Ready {
                if let Some(cloud_plan) = record.plan.cloud.as_ref() {
                    // 用回写后的 local_port 探活（若 establish 换了端口，
                    // 这里必须探新端口，否则永远探不到）。
                    //
                    // 探活口径与 runprobe 完全一致：统一走 EnginePlugin::probe_local
                    // （scheme 由插件 capabilities 决定——llama.cpp → https 钉扎，
                    // Strata → http；API Key 两种 scheme 都带）。此前这里用的是
                    // probe_http_ok_with_auth 裸 HTTP，与 runprobe 的插件探测
                    // 口径分叉：TLS 引擎被误判 unactive、Strata 的鉴权路径
                    // 也可能不一致。同一件事只保留一份实现。
                    let port = cloud_plan.local_port;
                    let engine = cloud_plan.engine.engine;
                    let plugin = mangosteen_engine::builtin_plugin(engine);
                    let active = match plugin {
                        Some(p) => p.probe_local(
                            "127.0.0.1",
                            port,
                            cloud_plan.api_key.as_deref(),
                            cloud_plan.tls,
                            None, // 证书钉扎路径与 runprobe 一致：暂不传，由插件降级
                        ),
                        // 未注册引擎回落到通用 HTTP 探测（与 runprobe 的 None 分支同口径）
                        None => mangosteen_platform::process::probe_http_ok_with_auth(
                            "127.0.0.1",
                            port,
                            "/v1/models",
                            cloud_plan.api_key.as_deref().unwrap_or(""),
                            std::time::Duration::from_secs(3),
                        ),
                    };
                    let _ = self.update_run_status(id, active);
                }
            }
        }
        Ok(())
    }

    /// P1 实例回收漂移（2026-11-19）：runprobe 探测到实例被回收时，
    /// 经此委托到 [`Self::mark_instance_lost`]（状态机口径统一）。
    pub fn mark_deployment_lost(&self, id: &str, reason: &str) -> Result<(), String> {
        self.mark_instance_lost(id, reason)
            .map_err(|e| e.to_string())
    }

    /// 查询云端实例的实际状态。
    fn query_instance_state(
        &self,
        record: &mangosteen_core::state::DeploymentRecord,
    ) -> Option<mangosteen_core::cloud::InstanceState> {
        let ComputeOrigin::Cloud {
            provider,
            instance_id,
        } = &record.plan.origin;

        if provider.trim().is_empty() || instance_id.trim().is_empty() {
            return None;
        }

        let mut cloud = self.cloud();
        let o = cloud.as_mut()?;
        let driver = o.registry().get(provider).ok()?;
        let inst = driver.describe(instance_id).ok()?;
        Some(inst.state)
    }

    /// 卸载前预判远端节点是否仍在运行（2026-12-05 用户裁决）。
    ///
    /// 通过云 API（`describe`，非 SSH）查询实例状态：仅当明确返回
    /// [`InstanceState::Running`] 时返回 `true`。`Stopped`/`Stopping`/
    /// `Created`/`Destroyed` 等非运行态返回 `false`，调用方据此短路
    /// 全部远端 SSH 操作（停进程、端口确认、GPU 进程检查、关机），
    /// 只做本地清理——避免节点已关机时 SSH 烧满 ConnectTimeout 把
    /// 卸载拖成数十秒假死。
    ///
    /// 保守策略：以下情况一律返回 `true`（视为可能仍在运行，走原有
    /// SSH 流程，不引入新的误判）：
    /// - 自定义节点（device_id 非空）——云 API 查不到用户自己的机器；
    /// - `origin` 的 provider/instance_id 为空；
    /// - 云编排器不可用、driver 未注册、`describe` 查询失败。
    pub(crate) fn node_is_running(
        &self,
        record: &mangosteen_core::state::DeploymentRecord,
    ) -> bool {
        // 自定义节点：云 API 无法判断，保守走 SSH。
        if record
            .plan
            .cloud
            .as_ref()
            .and_then(|c| c.device_id.as_deref())
            .map(|d| !d.trim().is_empty())
            .unwrap_or(false)
        {
            return true;
        }
        let ComputeOrigin::Cloud {
            provider,
            instance_id,
        } = &record.plan.origin;
        if provider.trim().is_empty() || instance_id.trim().is_empty() {
            return true;
        }
        let state = self.query_instance_state(record);
        match state {
            Some(s) => Self::state_means_running(s),
            None => true, // 查询失败/无 driver：保守视为运行中，走原有 SSH 流程
        }
    }

    /// 云 API 明确返回的实例状态 → 节点是否仍在运行（纯判定，可测）。
    ///
    /// 仅 [`InstanceState::Running`] 为 true；`Stopped`/`Stopping`/`Created`/
    /// `Destroyed`/`Pending`/`Creating`/`Starting` 均为 false（已关闭或未启动，
    /// 卸载时短路远端 SSH，只做本地清理）。查询失败（`None`）不在此处
    /// 判定，由调用方按保守策略返回 `true`。
    pub(crate) fn state_means_running(state: mangosteen_core::cloud::InstanceState) -> bool {
        matches!(state, mangosteen_core::cloud::InstanceState::Running)
    }
}
