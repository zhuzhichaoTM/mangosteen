//! 部署生命周期：停止服务（保留节点）、恢复服务、中止回滚与整体关停。
//!
//! 归属：第三层 · 编排调度核心。
//! `Orchestrator` 的字段在 `super` 中定义，子模块可直接访问。

use std::time::{Duration, Instant};

use super::*;
use crate::deployment::{DeviceTarget, UnloadOutcome};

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
                            engine.capabilities().health_path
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
    fn node_is_running(&self, record: &mangosteen_core::state::DeploymentRecord) -> bool {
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
    fn state_means_running(state: mangosteen_core::cloud::InstanceState) -> bool {
        matches!(state, mangosteen_core::cloud::InstanceState::Running)
    }

    /// 卸载一个部署：停止推理服务、关隧道、**停止实例**（不销毁）。
    ///
    /// ## 为什么不再销毁实例
    ///
    /// 产品要求「卸载只停不删」：机器上的权重、引擎和运行环境是重新部署时
    /// 最贵的部分（几 GB 下载 + 依赖安装）。直接销毁等于把下次部署的成本
    /// 全部重付一遍。停止实例既释放了 GPU 计费，又保留了可复用的现场。
    /// 实例的最终清理由系统按策略回收，或在用户删除自定义节点时处理。
    ///
    /// ## 与自定义节点的边界
    ///
    /// 自定义节点是用户自己的机器，**任何情况下都不替用户关机**——
    /// 那会影响用户的其它用途。只停我们拉起的推理进程。
    ///
    /// | 节点来源 | 卸载时的行为 |
    /// |---|---|
    /// | 云厂商创建的实例 | 停进程 → 关隧道 → **关机**（停 GPU 计费，实例与磁盘保留） |
    /// | 自定义节点（设置页登记） | 停进程 → 关隧道 → 机器不动 |
    ///
    /// 台账保留为 `stopped`：再次点「部署」会复用同一实例开机重启。
    pub fn unload(&self, id: &str) -> MnResult<UnloadOutcome> {
        let record = self
            .state
            .get(id)?
            .ok_or_else(|| MnError::bad_request(format!("部署 `{id}` 不存在")))?;
        let cloud = record.plan.cloud.clone();
        let state = record.status;
        let shared_node = self.has_other_active_on_node(id, &record);

        // 0) 先把台账置为 `stopped`（带「正在停止」说明），再做停止动作。
        //
        // 为什么必须在停进程**之前**：停止远端进程到关隧道、写终态之间
        // 有一个秒级窗口——进程已死但本地隧道还在，后台探测（runprobe）
        // 在这个窗口里会把 `ready` 记录连续两轮探测失败后降级成
        // `failed`（「本地端口与远端引擎端口映射不存在或健康检查失败」），
        // UI 轮询拿到失败状态弹出错误提示，随后卸载收尾又把它改回
        // `stopped`——表现为「卸载成功却闪过一个报错」。
        //
        // `stopped` 是探测豁免态（用户的显式动作态），提前置位即可让
        // 探测线程跳过，消除这条竞态。若后续停止动作失败，仍会按各自
        // 的错误路径显式改回 `failed`，不影响真实故障的上报。
        if matches!(state, DeploymentStatus::Ready | DeploymentStatus::Failed) {
            let _ = self.state.set_status(
                id,
                DeploymentStatus::Stopped,
                Some("正在停止推理服务…".to_string()),
            );
        }

        // 0.5) 节点状态预判（2026-12-05 用户裁决）：卸载前先用云 API
        // （describe，非 SSH）判断远端实例是否仍在运行。
        //
        // 为什么必须在任何 SSH 之前：节点已关机时，后续每一步 SSH（停进程、
        // 端口空闲确认、Zhipu AI-smi 查 GPU 进程）都会烧满 ConnectTimeout
        // （5s × ConnectionAttempts 2，外层 ssh_exec 还有 2 次重试），把
        // 「卸载一个已关机的部署」拖成数十秒假死（用户实测 stop 卡在
        // SSH 连接上）。云 API 查询是毫秒级，先判后用即可短路全部远端动作。
        //
        // 判定保守：只有云 API 明确返回非 Running（Stopped/Stopping/
        // Created/Destroyed 等）才短路；查询失败、无 driver、自定义节点
        // （device_id 非空，云 API 查不到）一律视为「可能仍在运行」，
        // 走原有 SSH 流程，不引入新的误判。
        let node_running = self.node_is_running(&record);

        // 1) 先停远端推理进程：无论哪种来源，GPU 显存都该释放。
        //    端口与大模型强绑定且全局唯一（2026-12-02 用户裁决）：
        //    统一按 engine_port 精确停止，不再按模型名模糊匹配。
        //    节点已关机（node_running=false）时跳过：远端无进程可停，
        //    SSH 必然超时，直接短路。
        if node_running {
            if let Some(c) = cloud.as_ref() {
                match self.device_target_for(c) {
                    Some(target) => {
                        let workdir = self.config().cloud.remote_workdir.clone();
                        let port = c.engine_port;
                        let model_name = {
                            let p = c.model_path.rsplit('/').next().unwrap_or(&c.model_path);
                            if p.is_empty() {
                                None
                            } else {
                                Some(p.to_string())
                            }
                        };
                        // 引擎感知（2026-11-27 下沉）：统一走 EnginePlugin 插件方法
                        let engine = record
                            .plan
                            .cloud
                            .as_ref()
                            .map(|c| c.engine.engine)
                            .unwrap_or_default();
                        let plugin = mangosteen_engine::builtin_plugin(engine);
                        let stop_res = plugin
                            .as_ref()
                            .map(|p| p.stop_on_port(&target, &workdir, port))
                            .unwrap_or(Ok(()));
                        if let Err(e) = stop_res {
                            // 停止脚本失败不等于进程还在：SSH 抖动（连接层中断、
                            // 厂商网关限流）可能发生在「已发出 kill、确认命令
                            // 未返回」的半程。此时按实际状态判定——进程确实
                            // 不在了就视为停止成功，继续卸载；仍在运行才报错。
                            // 否则一次网络抖动会把已经成功的卸载误报成失败，
                            // 而 UI 也随之弹出多余的错误窗口。
                            let still_running = plugin.as_ref().is_some_and(|p| {
                                p.is_running(&target, &workdir, port).unwrap_or(false)
                            });
                            if still_running {
                                let engine_name = record
                                    .plan
                                    .cloud
                                    .as_ref()
                                    .map(|c| c.engine.engine.display_name())
                                    .or_else(|| Some(engine.display_name()))
                                    .unwrap_or("未知引擎");
                                return Err(MnError::Network {
                                    stage: "卸载（停止模型进程）".to_string(),
                                    reason: format!(
                                        "模型 {} 的 {engine_name} 停止失败：{e}",
                                        model_name.as_deref().unwrap_or("远端端口模型")
                                    ),
                                });
                            }
                        }
                        // 二次校验同样只作辅助证据：它的 SSH 错误不能推翻
                        // 主操作的成功结论（详见 stop_service_on_self_hosted）。
                        let still_running2 = plugin.as_ref().is_some_and(|p| {
                            p.is_running(&target, &workdir, port).unwrap_or(false)
                        });
                        if still_running2 {
                            let engine_name = record
                                .plan
                                .cloud
                                .as_ref()
                                .map(|c| c.engine.engine.display_name())
                                .or_else(|| Some(engine.display_name()))
                                .unwrap_or("未知引擎");
                            return Err(MnError::bad_request(format!(
                                "模型远端端口 {port} 的 {engine_name} 仍在运行，已阻止后续关机"
                            )));
                        }
                        // 已停止 / 校验没跑完（网络抖动）：都继续后续流程
                    }
                    None => {
                        // 云厂商实例：直接由驱动停止服务（内部走 ssh）。
                        //
                        // 方案3：停止后**等待端口确认空闲**，最多 10 秒。停止命令
                        // 返回成功不代表端口已释放（TIME_WAIT / 进程收尾），直接
                        // 关机或复用会撞 address in use。查询失败只记录不阻断：
                        // 它是辅助证据，不是主判据（见 stop_service_on_self_hosted）。
                        let ComputeOrigin::Cloud {
                            provider,
                            instance_id,
                        } = &record.plan.origin;
                        if let Some(o) = self.cloud().as_mut() {
                            if !provider.trim().is_empty() && !instance_id.trim().is_empty() {
                                let port = record
                                    .plan
                                    .cloud
                                    .as_ref()
                                    .map(|c| c.engine_port)
                                    .unwrap_or(8080);
                                let engine = record.plan.cloud.as_ref().map(|c| c.engine.engine);
                                if let Err(e) = crate::engine_ops::stop_service_on_port(
                                    o,
                                    provider,
                                    instance_id,
                                    port,
                                    engine,
                                ) {
                                    // 停止命令失败不等于进程还在：SSH 抖动可能发生在
                                    // 「已发出 kill、确认命令未返回」的半程（与上方
                                    // 自建设备路径同一判据）。进程确实不在了就继续
                                    // 卸载，否则一次网络抖动会把成功的卸载误报成失败。
                                    // 2026-11-18 死锁修复：用 o（外层已持锁），
                                    // 不能再调 self.vendor_wait_target（重入死锁）。
                                    let still_running = o
                                        .service_target(provider, instance_id)
                                        .ok()
                                        .map(|wt| {
                                            let engine_plugin = mangosteen_engine::builtin_plugin(
                                                engine.unwrap_or_default(),
                                            );
                                            engine_plugin.map_or(true, |p| {
                                                p.is_running(
                                                    &wt,
                                                    &self.config().cloud.remote_workdir,
                                                    port,
                                                )
                                                .unwrap_or(true)
                                            })
                                        })
                                        .unwrap_or(true);
                                    if still_running {
                                        return Err(MnError::Network {
                                            stage: "卸载（停止模型进程）".to_string(),
                                            reason: format!("模型远端进程停止失败：{e}"),
                                        });
                                    }
                                    eprintln!(
                                        "[unload] 停止命令报错但进程已不在，视为停止成功：{e}"
                                    );
                                }
                                // 端口空闲确认轮询（方案3）
                                // 2026-11-18 死锁修复：直接用 o（外层已持有
                                // cloud 写锁），不能再调 self.vendor_wait_target
                                // ——它内部重新 self.cloud() 重入同一把锁 → 死锁。
                                let wait_target = o.service_target(provider, instance_id).ok();
                                let deadline = Instant::now() + Duration::from_secs(10);
                                loop {
                                    let Some(wt) = wait_target.clone() else {
                                        eprintln!("[unload] 端口空闲确认跳过（无法获取 SSH 目标）");
                                        break;
                                    };
                                    let engine_plugin = mangosteen_engine::builtin_plugin(
                                        engine.unwrap_or_default(),
                                    );
                                    match engine_plugin.map(|p| {
                                        p.is_running(&wt, &self.config().cloud.remote_workdir, port)
                                    }) {
                                        Some(Ok(false)) => break,
                                        Some(Ok(true)) if Instant::now() >= deadline => {
                                            let engine_name = engine
                                                .unwrap_or_default()
                                                .display_name()
                                                .to_string();
                                            return Err(MnError::Network {
                                            stage: "卸载（停止模型进程）".to_string(),
                                            reason: format!(
                                                "停止命令已返回，但端口 {port} 10 秒后仍有 {engine_name} 监听"
                                            ),
                                        });
                                        }
                                        Some(Ok(true)) => {
                                            std::thread::sleep(Duration::from_millis(500))
                                        }
                                        Some(Err(e)) => {
                                            // 查询失败不推翻停止成功：网络抖动下的辅助证据
                                            eprintln!(
                                            "[unload] 端口空闲确认跳过（查询失败，不阻断）：{e}"
                                        );
                                            break;
                                        }
                                        None => {
                                            // 查询失败不推翻停止成功：网络抖动下的辅助证据
                                            eprintln!(
                                                "[unload] 端口空闲确认跳过（插件未注册，不阻断）"
                                            );
                                            break;
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        } // end if node_running（第 1 步：停远端推理进程）

        // 2) 关隧道并释放端口预留。
        //
        // 节点共享时不能 close_all：那会切断其它模型的业务转发。
        // 但**必须**关掉当前模型自己那条隧道——否则每卸载一个模型就
        // 泄漏一个 ssh 进程和一个本地端口，反复部署后端口区间被吃光，
        // 表现为「分配本地端口失败」。
        //
        // 不同节点可复用同一 engine_port（如 8080），必须用完整 spec
        // （含 ssh_host）精确匹配，不能只按 remote_port 关闭——否则会
        // 误删其它节点的隧道。
        if shared_node {
            self.close_tunnel_for(&record);
        } else {
            let _ = self.tunnels().close_all();
            if let Some(o) = self.cloud().as_mut() {
                let _ = o.tunnels_mut().close_all();
            }
        }
        if let Some(port) = record.plan.local_access_port() {
            self.scheduler().release_port(port);
        }

        // 3) 云厂商实例：通过 nvidia-smi 检查是否有其他大模型进程占用GPU。
        //    - 无其他进程：直接关闭实例（不删除实例）
        //    - 有其他进程：不关闭实例，避免影响其他模型
        //    实例由云平台系统自动老化删除，或用户通过其他手段删除。
        //    节点共享时只停止当前模型进程，GPU 节点和其它模型保持运行。
        //    自建设备（device_id 非空）也是厂商托管的实例，同样允许关机——
        //    旧实现把「用户给机器起过名字」误判成「用户自己的物理机」，导致
        //    复用节点的实例永远不关机、持续计费。
        let is_custom_device = cloud
            .as_ref()
            .and_then(|c| c.device_id.as_deref())
            .map(|d| !d.trim().is_empty())
            .unwrap_or(false);
        let keep_node = is_custom_device && shared_node;
        let mut stopped_instance = None;
        // 节点已关机（node_running=false）时跳过：GPU 进程检查与关机都走
        // SSH，节点已关时必然超时；且已关机的实例无需再关机。
        if !keep_node && node_running {
            let ComputeOrigin::Cloud {
                provider,
                instance_id,
            } = &record.plan.origin;
            let vendor_managed = !provider.trim().is_empty() && !instance_id.trim().is_empty();
            if vendor_managed {
                if let Some(o) = self.cloud().as_mut() {
                    // 检查是否有其他 GPU 进程占用
                    let has_other_processes = if let Some(c) = cloud.as_ref() {
                        if let Some(target) = self.device_target_for(c) {
                            match mangosteen_engine::remote::has_gpu_processes(&target) {
                                Ok(true) => {
                                    eprintln!(
                                        "[unload] GPU 上仍有其他进程运行，不关闭实例 {instance_id}"
                                    );
                                    true
                                }
                                Ok(false) => {
                                    eprintln!(
                                        "[unload] GPU 上无其他进程，将关闭实例 {instance_id}"
                                    );
                                    false
                                }
                                Err(e) => {
                                    eprintln!(
                                        "[unload] nvidia-smi 查询失败，保守处理不关闭实例：{e}"
                                    );
                                    true // 查询失败时保守处理，不关闭实例
                                }
                            }
                        } else {
                            // 云厂商实例路径：通过 SSH 目标检查
                            // 2026-11-18 死锁修复：用 o（外层已持锁），
                            // 不能再调 self.vendor_wait_target（重入死锁）。
                            match o.service_target(provider, instance_id).ok() {
                                Some(target) => {
                                    match mangosteen_engine::remote::has_gpu_processes(&target) {
                                        Ok(true) => {
                                            eprintln!("[unload] GPU 上仍有其他进程运行，不关闭实例 {instance_id}");
                                            true
                                        }
                                        Ok(false) => {
                                            eprintln!("[unload] GPU 上无其他进程，将关闭实例 {instance_id}");
                                            false
                                        }
                                        Err(e) => {
                                            eprintln!("[unload] nvidia-smi 查询失败，保守处理不关闭实例：{e}");
                                            true
                                        }
                                    }
                                }
                                None => {
                                    eprintln!("[unload] 无法获取 SSH 目标，保守处理不关闭实例");
                                    true
                                }
                            }
                        }
                    } else {
                        eprintln!("[unload] 无 cloud plan，保守处理不关闭实例");
                        true
                    };

                    if !has_other_processes {
                        // 无其他进程，关闭实例（不删除）
                        eprintln!("[unload] 正在关闭实例 {instance_id}");
                        if let Err(e) = o.power_off(provider, instance_id) {
                            let _ = self.state.set_status(
                                id,
                                DeploymentStatus::Failed,
                                Some(format!("实例 {instance_id} 关机失败，可能仍在计费：{e}")),
                            );
                            return Err(MnError::Network {
                                stage: "卸载（停止实例）".to_string(),
                                reason: format!("实例 {instance_id} 关机失败，可能仍在计费：{e}"),
                            });
                        }
                        stopped_instance = Some(instance_id.clone());
                    } else {
                        // 有其他进程，不关闭实例
                        eprintln!("[unload] 实例 {instance_id} 上有其他进程，保持运行状态");
                    }
                }
            }
        }

        // 4) 删除台账记录（方案A：停止后删除记录）
        if let Err(e) = self.state.remove(id) {
            eprintln!("[unload] 删除台账记录失败：{e}");
            // 不阻断流程，台账删除失败不是致命错误
        }
        Ok(UnloadOutcome {
            stopped_instance,
            node_kept: keep_node,
        })
    }

    /// 判断该部署所在节点是否仍有其它活跃模型。
    ///
    /// 节点匹配优先使用云厂商 `(provider, instance_id)`；自定义节点使用
    /// `device_id`。`Ready` 和 `Provisioning` 都视为仍可能占用节点资源，
    /// 这样卸载一个模型时不会误关掉其它正在启动的模型。
    pub(crate) fn has_other_active_on_node(
        &self,
        current_id: &str,
        current: &mangosteen_core::state::DeploymentRecord,
    ) -> bool {
        let Ok(records) = self.state.list() else {
            // 读取失败时采取保守策略：不关机，避免误伤其它模型。
            return true;
        };
        let current_key = Self::node_key(current);
        records.into_iter().any(|other| {
            if other.plan.id == current_id || !other.status.is_active() {
                return false;
            }
            Self::node_key(&other) == current_key
        })
    }

    fn node_key(record: &mangosteen_core::state::DeploymentRecord) -> String {
        let cloud = record.plan.cloud.as_ref();
        if let Some(device_id) = cloud.and_then(|c| c.device_id.as_deref()) {
            if !device_id.trim().is_empty() {
                return format!("device:{device_id}");
            }
        }
        match &record.plan.origin {
            ComputeOrigin::Cloud {
                provider,
                instance_id,
            } => format!("cloud:{provider}:{instance_id}"),
        }
    }

    /// 由云端方案反查自定义节点的 SSH 目标（云厂商实例返回 `None`）。
    fn device_target_for(
        &self,
        cloud: &mangosteen_core::plan::CloudPlan,
    ) -> Option<mangosteen_engine::remote::SshTarget> {
        let device_id = cloud.device_id.as_deref()?;
        let cfg = self.config();
        cfg.remote_devices
            .iter()
            .find(|d| d.id == device_id)
            .map(|d| DeviceTarget::from_config(d, &cfg.cloud.remote_workdir).ssh)
    }

    /// 为隧道关闭/反查构造 SSH 目标：优先自定义节点，其次云端实例。
    ///
    /// 关隧道必须按**节点 + 端口**精确定位（`close_by_spec`），而 spec 的
    /// 节点标识来自 `SshTarget`（host/port/user）。两种形态的取数路径不同：
    /// - 自定义节点：`device_target_for`（设置页登记的 SSH 目标）
    /// - 云端实例：从 `record.plan.origin` 拿 provider/instance_id 调
    ///   `service_target`（与建立隧道时 `establish_tunnel` 同源，保证
    ///   host/port/user 一致，key 才能对上）
    ///
    /// 两者都取不到时返回 `None`，调用方据此跳过隧道关闭（隧道可能本来
    /// 就不存在，且**不能**退化成按端口盲关——那会误删其它节点同端口隧道）。
    fn tunnel_target_for(
        &self,
        record: &mangosteen_core::state::DeploymentRecord,
    ) -> Option<mangosteen_engine::remote::SshTarget> {
        let cloud = record.plan.cloud.as_ref()?;
        // 自定义节点优先（device_id 非空）
        if let Some(target) = self.device_target_for(cloud) {
            return Some(target);
        }
        // 云端实例：从 origin 拿 provider/instance_id（与 unload/stop 其它路径同源）
        let ComputeOrigin::Cloud {
            provider,
            instance_id,
        } = &record.plan.origin;
        if !provider.trim().is_empty() && !instance_id.trim().is_empty() {
            let mut cloud = self.cloud();
            if let Some(o) = cloud.as_mut() {
                return o.service_target(provider, instance_id).ok();
            }
        }
        None
    }

    /// 按「节点 + engine_port」精确关闭该部署自己的隧道（不碰其它节点/其它模型）。
    ///
    /// 本工具 `tunnels()` 与编排器 `cloud().tunnels_mut()` 各持一张隧道表，
    /// 两张都要清，否则残留 ssh 进程 + 本地端口泄漏。目标取不到时直接跳过，
    /// **绝不**退化为按 remote_port 关闭。
    fn close_tunnel_for(&self, record: &mangosteen_core::state::DeploymentRecord) {
        let Some(c) = record.plan.cloud.as_ref() else {
            return;
        };
        let Some(target) = self.tunnel_target_for(record) else {
            return;
        };
        let spec = mangosteen_provider::orchestrator::tunnel_spec_for(
            &target,
            c.engine_port,
            false,
            Some(c.local_port),
        );
        let _ = self.tunnels().close_by_spec(&spec);
        let mut cloud = self.cloud();
        if let Some(o) = cloud.as_mut() {
            let _ = o.tunnels_mut().close_by_spec(&spec);
        }
    }

    /// 为「停止后的端口空闲确认」重建 SSH 目标（云厂商路径专用）。
    ///
    /// 复用 `CloudOrchestrator::service_target` 的取数路径：host/port 来自
    /// 厂商 `describe()`，密码按「实例自带 > 配置统一」解析。查不到 SSH
    /// 信息时返回 `None`，调用方据此跳过确认轮询——它是辅助证据，
    /// 不得因为重建失败而推翻停止动作本身的结论。
    fn vendor_wait_target(
        &self,
        provider: &str,
        instance_id: &str,
    ) -> Option<mangosteen_engine::remote::SshTarget> {
        let mut cloud = self.cloud();
        let o = cloud.as_mut()?;
        o.service_target(provider, instance_id).ok()
    }

    /// 删除自定义节点前，销毁该节点上由本工具创建的云实例。
    ///
    /// 自定义节点本身是用户的机器，删除节点**不代表**要销毁实例；
    /// 但如果这台机器上跑着我们用云 API 创建过的实例（例如用户先由
    /// 本工具开机器、再把它的 IP 登记成自定义节点），删除节点时就必须
    /// 调云端接口把实例释放掉，否则会一直计费。
    pub fn destroy_instances_bound_to_device(
        &self,
        device_id: &str,
        host: &str,
    ) -> MnResult<Vec<String>> {
        let records = self.state.list()?;
        let mut stopped = Vec::new();
        for rec in records {
            let Some(c) = rec.plan.cloud.as_ref() else {
                continue;
            };
            let bound =
                c.device_id.as_deref() == Some(device_id) || c.node_ip.as_deref() == Some(host);
            if !bound {
                continue;
            }
            let ComputeOrigin::Cloud {
                provider,
                instance_id,
            } = &rec.plan.origin;
            if !provider.trim().is_empty() && !instance_id.trim().is_empty() {
                let mut cloud = self.cloud();
                let Some(o) = cloud.as_mut() else {
                    continue;
                };
                let engine_port = rec
                    .plan
                    .cloud
                    .as_ref()
                    .map(|c| c.engine_port)
                    .unwrap_or(8080);
                let engine = rec.plan.cloud.as_ref().map(|c| c.engine.engine);
                if let Err(e) = crate::engine_ops::stop_service_on_port(
                    o,
                    provider,
                    instance_id,
                    engine_port,
                    engine,
                ) {
                    return Err(MnError::Network {
                        stage: "删除节点并停止实例".to_string(),
                        reason: format!("实例 {instance_id} 可能仍在计费：{e}"),
                    });
                }
                stopped.push(instance_id.clone());
            }
            let _ = self.tunnels().close_all();
            if let Some(port) = rec.plan.local_access_port() {
                self.scheduler().release_port(port);
            }
            self.state.remove(&rec.plan.id)?;
        }
        Ok(stopped)
    }

    /// 查询共享同一 `provider/instance_id` 的其他部署（排除自身与终态）。
    ///
    /// ## 为什么需要
    ///
    /// 实例按 GPU 型号复用（`provision_resources` 的复用分支），同一实例
    /// 上可以并存多个部署的模型文件与推理进程（实测：qwen2.5-0.5b 与
    /// qwen3.8-27b 复用同一台 V100S）。`stop`/`stop_service` 若无检查地
    /// `teardown`/`power_off` 整个实例，会把共享它的其他部署一起关掉
    /// ——台账里那些部署仍是 ready，实际节点已经没了。
    ///
    /// 返回非空即表示「实例是共享的，不能关机，只能停本部署的进程」。
    /// 终态（Stopped/Destroyed）不占实例，不算在内；
    /// Failed/Provisioning/Ready/Planned 都算。
    fn other_deployments_on_instance(
        &self,
        provider: &str,
        instance_id: &str,
        exclude_id: &str,
    ) -> Vec<(String, String)> {
        let state = match self.state.load() {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };
        // 台账记录 → 实例占用视图（回退规则与 stop 一致）
        let refs: Vec<InstanceRef> = state
            .deployments
            .iter()
            .map(|r| {
                let (p, i) = match &r.plan.origin {
                    ComputeOrigin::Cloud {
                        provider,
                        instance_id,
                    } => (provider.clone(), instance_id.clone()),
                };
                let p = if p.trim().is_empty() {
                    r.plan
                        .cloud
                        .as_ref()
                        .map(|c| c.provider.clone())
                        .unwrap_or_default()
                } else {
                    p
                };
                InstanceRef {
                    id: r.plan.id.clone(),
                    provider: p,
                    instance_id: i,
                    status: r.status.as_str().to_string(),
                }
            })
            .collect();
        filter_other_deployments_on_instance(&refs, provider, instance_id, exclude_id)
    }

    /// 共享实例时的统一停止路径：**只按端口停本部署的推理进程，绝不关机**。
    ///
    /// 供 `stop`/`stop_service` 在「实例上还有其他部署或未知进程」时调用。
    /// 失败不致命（实例可能本来就是关机状态，SSH 不可达），记入 warnings
    /// 由调用方决定如何提示。
    ///
    /// 端口与大模型强绑定且全局唯一（2026-12-02 用户裁决）：
    /// 直接按 `engine_port` 精确停止，不再按模型名匹配。
    fn stop_shared_instance_service(
        &self,
        provider: &str,
        instance_id: &str,
        engine_port: u16,
        engine: Option<mangosteen_core::config::InferenceEngine>,
        warnings: &mut Vec<String>,
    ) {
        if let Some(o) = self.cloud().as_ref() {
            if let Err(e) = crate::engine_ops::stop_service_on_port(
                o,
                provider,
                instance_id,
                engine_port,
                engine,
            ) {
                warnings.push(format!("停止推理进程：{e}"));
            }
        }
    }

    /// 停止部署（释放本地进程 / 销毁云端实例）。
    ///
    /// 这是「实例删除由系统自行处理」的最终落点：删除节点、重复收敛与
    /// 网关关闭等系统侧清理走这里；面向用户的「卸载/取消」只停不删。
    ///
    /// 只能关闭状态为 `Ready` 的部署，切换为 `Stopped`。其他状态不变。
    ///
    /// ## 关实例判据：引擎端口占用制（用户策略）
    ///
    /// stop 一个部署后，实例能否关机只看引擎端口（8080/8081）是否还有
    /// 进程占用：**全部空闲 → 关实例（teardown）；任一被占 → 实例保留**
    /// （可能有其他模型在推理），只按模型名停本部署的推理进程。
    /// 台账里的其他部署记录仅作提示，不再阻止关机——端口空闲即无人推理
    /// （进程没跑的其他部署，其模型文件随实例磁盘保留，下次 deploy
    /// 会自动开机复用）。
    pub fn stop(&self, id: &str) -> MnResult<()> {
        let record = self
            .state
            .get(id)?
            .ok_or_else(|| MnError::bad_request(format!("部署 `{id}` 不存在")))?;

        // 关闭范围（2026-12-05 用户裁决）：Ready / Failed / Provisioning 都可 stop。
        // - Ready：正常部署成功，关闭后标记 `Stopped`。
        // - Failed：部署失败（实例可能还在运行计费中），必须能关闭避免幽灵计费，
        //   关闭后仍标记 `Failed`（保持失败语义）。
        // - Provisioning：正在创建/下载/启动中，允许中途取消——关闭后标记 `Failed`
        //   （中途停止不是正常关闭，语义上是失败/取消）。
        // 最终落盘状态（2026-12-05 用户裁决）：只有 Ready（正常部署成功）关闭
        // 才标记 Stopped；Provisioning 中途停止与 Failed 都标记 Failed。
        let final_status = if record.status == DeploymentStatus::Ready {
            DeploymentStatus::Stopped
        } else {
            DeploymentStatus::Failed
        };
        if !matches!(
            record.status,
            DeploymentStatus::Ready | DeploymentStatus::Failed | DeploymentStatus::Provisioning
        ) {
            return Err(MnError::bad_request(format!(
                "部署 `{id}` 当前状态为 {}，不能 stop。只有 ready / failed / provisioning 状态的部署可停止",
                record.status.as_str()
            )));
        }

        match &record.plan.origin {
            ComputeOrigin::Cloud {
                provider: origin_provider,
                instance_id,
            } => {
                // ## provider 必须能回退到 cloud.provider（与 stop_service 同一规则）
                //
                // 部署在「实例创建」阶段失败时，台账已落（provisioning），
                // 但 `origin.provider` 还没被编排层回填——仍是空串。
                // 直接拿空串去查驱动会报「云端驱动 `` 未注册或未启用」，
                // 用户卡在一条永远停不掉的失败部署上。回退顺序：
                // origin.provider → cloud.provider（self-consistent 部署
                // 方案里两个字段都会写）。
                let provider = if !origin_provider.trim().is_empty() {
                    origin_provider.clone()
                } else {
                    record
                        .plan
                        .cloud
                        .as_ref()
                        .map(|c| c.provider.clone())
                        .unwrap_or_default()
                };
                // 仍然为空（自建设备/无远端）：没有厂商资源可销毁，
                // 直接销毁台账即可。
                if !provider.trim().is_empty() {
                    let cloud_ref = record.plan.cloud.as_ref();
                    let engine_port = cloud_ref.map(|c| c.engine_port).unwrap_or(8080);
                    let mut warnings = Vec::new();

                    // 0) 节点状态预判（2026-12-05 用户裁决）：节点已关机时
                    //    跳过所有远端 SSH（端口占用检查、密文 shred），直接
                    //    走云 API teardown（关机幂等）+ 本地台账更新。
                    let node_running = self.node_is_running(&record);

                    // 1) 台账检查：同实例是否还有其他部署（提示用）
                    let others = self.other_deployments_on_instance(&provider, instance_id, id);
                    // 2) 端口占用检查（关实例的唯一判据，用户策略）：
                    //    引擎端口 8080/8081 都空闲 → 关实例；
                    //    任一被占 → 实例保留（可能有其他模型在推理）。
                    const ENGINE_PORTS: [u16; 2] = [8080, 8081];
                    let busy_ports = if node_running {
                        match self.cloud().as_ref() {
                            Some(o) => {
                                match crate::engine_ops::engine_ports_busy(
                                    o,
                                    &provider,
                                    instance_id,
                                    &ENGINE_PORTS,
                                ) {
                                    Ok(v) => v,
                                    // SSH 不可达（实例已关机等）：无法探测，
                                    // 视为无占用（已关机的实例上没有监听）。
                                    Err(e) => {
                                        warnings.push(format!("端口占用检查跳过：{e}"));
                                        Vec::new()
                                    }
                                }
                            }
                            None => Vec::new(),
                        }
                    } else {
                        // 节点已关机：不再 SSH 探测端口，视为无占用。
                        Vec::new()
                    };

                    if !busy_ports.is_empty() {
                        // 端口被占：只停本部署进程的模型，实例保留。
                        // eprintln 直达终端：CLI 随后会打印「已停止」，
                        // 必须让用户看到「实例仍在运行/计费」的事实
                        // （用户实测：stop 显示成功但实例 running 计费，
                        // 只能手动 cloud instances stop）。
                        let port_list = busy_ports
                            .iter()
                            .map(|p| p.to_string())
                            .collect::<Vec<_>>()
                            .join("、");
                        eprintln!(
                            "[cloud] ⚠ 实例 {}/{} 保留（未关机）：引擎端口 {} 仍被占用（可能有其他模型在推理）",
                            provider, instance_id, port_list
                        );
                        eprintln!(
                            "[cloud]   本部署模型的推理进程已按模型名停止；实例仍在计费，如需彻底释放：先停掉占用端口的推理服务，或执行 `mangosteen cloud instances stop {}`（会中断实例上所有推理）",
                            instance_id
                        );
                        // 端口被占：只停本部署进程的模型，实例保留
                        let engine = record.plan.cloud.as_ref().map(|c| c.engine.engine);
                        self.stop_shared_instance_service(
                            &provider,
                            instance_id,
                            engine_port,
                            engine,
                            &mut warnings,
                        );
                        let mut note = format!(
                            "实例保留（未关机）：引擎端口 {} 仍被占用；如需彻底释放，先停掉占用端口的推理服务",
                            busy_ports
                                .iter()
                                .map(|p| p.to_string())
                                .collect::<Vec<_>>()
                                .join("、")
                        );
                        if !others.is_empty() {
                            note.push_str(&format!(
                                "；同实例另有部署记录 {}",
                                others
                                    .iter()
                                    .map(|(did, st)| format!("{did}({st})"))
                                    .collect::<Vec<_>>()
                                    .join("、")
                            ));
                        }
                        let note = if warnings.is_empty() {
                            Some(note)
                        } else {
                            Some(format!("{note}（但：{}）", warnings.join("；")))
                        };
                        self.state.set_status(id, final_status, note)?;
                        return Ok(());
                    }

                    // 独占实例：原逻辑（关隧道 + 关机保留）
                    // P0 优化（2026-11-21 实测）：stop 保留密文与密钥，
                    // 不再 shred——二次部署时 download_model_node 检测到
                    // 已存在的 .enc（且 sha256 匹配）会跳过下载，从 ~900s
                    // 下载降到 ~0s，二次部署总耗时从 18min 缩短到 2min 以内。
                    // 安全：.enc 为 AES-256 密文，密钥文件权限 600；仅在
                    // 显式 destroy 实例时才随磁盘一并清除。
                    // stop_keep_ciphertext=false 时 shred（高安全/合规场景）。
                    let keep_ciphertext = self.config().cloud.stop_keep_ciphertext;
                    // 节点已关机时跳过 shred：密文与密钥都在远端磁盘，SSH
                    // 不可达无法销毁；密文随实例磁盘保留（AES-256 加密，
                    // 密钥文件权限 600），销毁实例时一并清除。
                    let shred_target = if node_running {
                        self.vendor_wait_target(&provider, instance_id)
                    } else {
                        eprintln!(
                            "[cloud] ⚠ 部署 {} 节点已关机，密文随实例磁盘保留（销毁实例可彻底清除）",
                            id
                        );
                        None
                    };
                    if let Some(target) = shred_target {
                        if keep_ciphertext {
                            eprintln!(
                                "[cloud] ✓ 部署 {} 密文已保留（stop 后二次部署可跳过下载）",
                                id
                            );
                        } else {
                            let wd = self.config().cloud.remote_workdir.clone();
                            // 销毁加密模型文件（base 层基础文件操作，不依赖具体引擎）
                            let shred_script = format!(
                                "rm -f {wd}/models/*.enc {wd}/models/*.enc.download.* 2>/dev/null || true; \
                                 rm -f {wd}/tls/.model_key 2>/dev/null || true; \
                                 echo shred-done"
                            );
                            let out =
                                mangosteen_engine::remote::ssh_exec(&target, &shred_script, 60);
                            if let Err(e) = out {
                                eprintln!("[cloud] ⚠ 部署 {} 静态数据销毁失败（{e}）", id);
                            } else if out.as_deref().is_ok_and(|o| o.contains("shred-done")) {
                                eprintln!(
                                    "[cloud] ✓ 部署 {} 密文已销毁（stop_keep_ciphertext=false）",
                                    id
                                );
                                mangosteen_platform::fs::audit_critical(&format!(
                                    "model-shredded {}",
                                    id
                                ));
                            }
                        }
                    } else {
                        eprintln!("[cloud] ⚠ 部署 {} 无法获取 SSH 目标，保留密文", id);
                    }
                    if let Some(o) = self.cloud().as_mut() {
                        let errors = o.teardown(&provider, instance_id);
                        if !errors.is_empty() {
                            return Err(MnError::Network {
                                stage: "销毁云端资源".to_string(),
                                reason: errors.join("；"),
                            });
                        }
                    }
                }
            }
        }
        self.state.set_status(id, final_status, None)?;
        Ok(())
    }

    /// 更新部署的运行状态（active/unactive）。
    ///
    /// 仅由后台探测线程调用，不修改 DeploymentStatus，只更新 run_status。
    /// 避免后台线程在 CLI 退出、SSH 隧道关闭后误把部署记录降级为 failed。
    pub fn update_run_status(&self, id: &str, active: bool) -> MnResult<()> {
        self.update_run_status_inner(id, active)
    }

    /// P1 实例回收台账漂移（2026-11-19）：厂商返回 instance_not_found
    /// （实例被回收/删除）时调用——自动将部署标记 Failed，防止台账
    /// 长期停留在 ready（「幽灵部署」）。只处理 Ready/Provisioning 态。
    pub fn mark_instance_lost(&self, id: &str, reason: &str) -> MnResult<()> {
        let mut state = self.state.load()?;
        let rec = state
            .deployments
            .iter_mut()
            .find(|r| r.plan.id == id)
            .ok_or_else(|| MnError::bad_request(format!("部署 `{id}` 不存在")))?;
        if !matches!(
            rec.status,
            DeploymentStatus::Ready | DeploymentStatus::Provisioning
        ) {
            return Ok(());
        }
        rec.status = DeploymentStatus::Failed;
        rec.updated_at = mangosteen_core::time::now_unix();
        let msg = format!("实例已被厂商回收/删除（{reason}）——部署自动标记失败，请重新部署");
        // 幽灵计费防护（2026-11-20 实测）：实例还在 running 时标记部署
        // failed 后必须停实例，否则用户看到「部署 failed 但实例在计费」。
        // 实例已被厂商回收时 stop 会失败——容忍（实例不存在=无计费）。
        let provider = match &rec.plan.origin {
            ComputeOrigin::Cloud {
                provider,
                instance_id,
            } if !provider.trim().is_empty() && !instance_id.trim().is_empty() => {
                Some((provider.clone(), instance_id.clone()))
            }
            _ => None,
        };
        self.state.save(&state, false)?;
        if let Some((provider, instance_id)) = provider {
            let mut cloud = self.cloud();
            if let Some(o) = cloud.as_mut() {
                if let Ok(d) = o.registry().get(&provider) {
                    match d.stop(&instance_id) {
                        Ok(_) => eprintln!("[cloud] 部署 {id} 已标记失败，实例 {instance_id} 已同步停机关闭计费"),
                        Err(e) => eprintln!("[cloud] 部署 {id} 已标记失败；实例 {instance_id} 停机失败（可能已被回收）：{e}"),
                    }
                }
            }
        }
        eprintln!("[cloud] ⚠ 部署 {id}：{msg}");
        Ok(())
    }

    fn update_run_status_inner(&self, id: &str, active: bool) -> MnResult<()> {
        let mut state = self.state.load()?;
        let rec = state
            .deployments
            .iter_mut()
            .find(|r| r.plan.id == id)
            .ok_or_else(|| MnError::bad_request(format!("部署 `{id}` 不存在")))?;
        let next = if active {
            RunStatus::Active
        } else {
            RunStatus::Unactive
        };
        if rec.run_status != next {
            rec.run_status = next;
            rec.updated_at = mangosteen_core::time::now_unix();
            self.state.save(&state, false)?;
        }
        Ok(())
    }
    /// **停止服务**（云端：停推理进程 + 关机实例）。
    ///
    /// ## 与 [`Orchestrator::stop`] 的区别
    ///
    /// | | `stop_service` | `stop` |
    /// |---|---|---|
    /// | 云端实例 | **保留**（关机，停止 GPU 计费） | 销毁 |
    /// | 磁盘/权重 | 保留，再启动只需几秒 | 全部丢失，要重新上传 |
    /// | 台账状态 | `stopped` | `destroyed` |
    ///
    /// 这才是「停止」应有的语义：用户想暂停一下，不是想删机器。
    /// 真正释放资源（停止一切计费）请用 `DELETE /api/deployments/{id}`。
    pub fn stop_service(&self, id: &str) -> MnResult<()> {
        let record = self
            .state
            .get(id)?
            .ok_or_else(|| MnError::bad_request(format!("部署 `{id}` 不存在")))?;

        match &record.plan.origin {
            ComputeOrigin::Cloud {
                provider: origin_provider,
                instance_id,
            } => {
                // ## provider 必须能回退到 cloud.provider
                //
                // `origin.provider` 由编排阶段回填，自建设备（`device_id`）
                // 路径下可能留空——实测台账里就是 `origin.provider=""` 而
                // `cloud.provider="ssh"`。直接拿空串去查驱动会报
                // 「云端驱动 `` 未注册或未启用」，用户看到的是**停止失败、
                // 但机器仍在计费**。
                //
                // 判据顺序：origin.provider（厂商托管）→ cloud.provider
                //（自建设备/SSH 直连）→ 空则说明这条记录根本没有可操作的
                // 远端，交给下面的「只停进程」分支处理，不要抛配置错误。
                let provider = if !origin_provider.trim().is_empty() {
                    origin_provider.clone()
                } else {
                    record
                        .plan
                        .cloud
                        .as_ref()
                        .map(|c| c.provider.clone())
                        .unwrap_or_default()
                };

                // 自建设备（或 provider 为空）没有厂商 API 可调：
                // 只能用 SSH 停掉该端口的推理进程，机器绝不关机。
                // 这是「自定义节点是用户自己的机器」这条边界的落点。
                if provider.trim().is_empty() || provider == "ssh" {
                    return self.stop_service_on_self_hosted(id, &record);
                }

                let mut cloud = self.cloud();
                let o = cloud.as_mut().ok_or_else(|| {
                    MnError::bad_request("未配置云端能力，无法操作云端部署".to_string())
                })?;

                // ## 共享实例保护（与 stop 同一规则）
                //
                // power_off 关掉的是整个实例。能否关机只看**引擎端口占用**
                //（用户策略）：8080/8081 都空闲 → 关机；任一被占 → 只按
                // 端口停本部署进程，实例保留（可能有其他模型在推理）。
                //
                // 端口与大模型强绑定且全局唯一（2026-12-02 用户裁决）：
                // 不再按模型名匹配，直接用 engine_port 精确停止。
                let cloud_ref = record.plan.cloud.as_ref();
                let engine_port = cloud_ref.map(|c| c.engine_port).unwrap_or(8080);
                let others = self.other_deployments_on_instance(&provider, instance_id, id);
                let mut warnings = Vec::new();
                const ENGINE_PORTS: [u16; 2] = [8080, 8081];
                let busy_ports = match crate::engine_ops::engine_ports_busy(
                    o,
                    &provider,
                    instance_id,
                    &ENGINE_PORTS,
                ) {
                    Ok(v) => v,
                    // SSH 不可达（实例已关机等）：无法探测，视为无占用。
                    Err(e) => {
                        warnings.push(format!("端口占用检查跳过：{e}"));
                        Vec::new()
                    }
                };
                if !busy_ports.is_empty() {
                    let mut ws = warnings;
                    // 只按端口停本部署进程；端口与模型强绑定全局唯一，
                    // 不会误伤同节点其它模型的进程
                    let engine = record.plan.cloud.as_ref().map(|c| c.engine.engine);
                    if let Err(e) = crate::engine_ops::stop_service_on_port(
                        o,
                        &provider,
                        instance_id,
                        engine_port,
                        engine,
                    ) {
                        ws.push(format!("停止推理进程：{e}"));
                    }
                    let mut note = format!(
                        "实例保留（未关机）：引擎端口 {} 仍被占用；如需彻底释放，先停掉占用端口的推理服务",
                        busy_ports
                            .iter()
                            .map(|p| p.to_string())
                            .collect::<Vec<_>>()
                            .join("、")
                    );
                    if !others.is_empty() {
                        note.push_str(&format!(
                            "；同实例另有部署记录 {}",
                            others
                                .iter()
                                .map(|(did, st)| format!("{did}({st})"))
                                .collect::<Vec<_>>()
                                .join("、")
                        ));
                    }
                    let note = if ws.is_empty() {
                        Some(note)
                    } else {
                        Some(format!("{note}（但：{}）", ws.join("；")))
                    };
                    self.state.set_status(id, DeploymentStatus::Stopped, note)?;
                    return Ok(());
                }

                // 1) 先停推理进程（按端口精确停，失败不致命——它可能
                //    本来就没跑）。端口与模型强绑定全局唯一。
                let engine = record.plan.cloud.as_ref().map(|c| c.engine.engine);
                if let Err(e) = crate::engine_ops::stop_service_on_port(
                    o,
                    &provider,
                    instance_id,
                    engine_port,
                    engine,
                ) {
                    warnings.push(format!("停止推理进程：{e}"));
                }
                // P0 优化（2026-11-21）：stop_service 保留密文与密钥，
                // 二次部署跳过下载（.enc 已存在且 sha256 匹配）。安全同上：
                // 密文 AES-256、密钥 600；destroy 时随磁盘清除。
                // stop_keep_ciphertext=false 时 shred（高安全/合规场景）。
                let keep_ciphertext = self.config().cloud.stop_keep_ciphertext;
                if let Some(cloud) = record.plan.cloud.as_ref() {
                    if let Some(target) = self.device_target_for(cloud) {
                        if keep_ciphertext {
                            eprintln!(
                                "[cloud] ✓ 部署 {} 密文已保留（stop 后二次部署可跳过下载）",
                                id
                            );
                        } else {
                            let wd = self.config().cloud.remote_workdir.clone();
                            // 销毁加密模型文件（base 层基础文件操作，不依赖具体引擎）
                            let shred_script = format!(
                                "rm -f {wd}/models/*.enc {wd}/models/*.enc.download.* 2>/dev/null || true; \
                                 rm -f {wd}/tls/.model_key 2>/dev/null || true; \
                                 echo shred-done"
                            );
                            let out =
                                mangosteen_engine::remote::ssh_exec(&target, &shred_script, 60);
                            if let Err(e) = out {
                                warnings.push(format!("静态数据销毁（密文/密钥）：{e}"));
                            } else if out.as_deref().is_ok_and(|o| o.contains("shred-done")) {
                                eprintln!(
                                    "[cloud] ✓ 部署 {} 密文已销毁（stop_keep_ciphertext=false）",
                                    id
                                );
                                mangosteen_platform::fs::audit_critical(&format!(
                                    "model-shredded {}",
                                    id
                                ));
                            }
                        }
                    }
                }
                // 2) 再关机。这一步失败必须报错——机器还在跑就意味着继续计费。
                o.power_off(&provider, instance_id)?;
                // 3) 关掉隧道：机器都关了，隧道只会反复重连
                if let Err(e) = o.tunnels_mut().close_all() {
                    warnings.push(format!("关闭隧道：{e}"));
                }
                // 4) 清理台账里的节点连接信息：实例已经关机，公网 IP/SSH 端口
                //    可能随下次开机漂移。留着旧值会让 UI 与后续复用误以为
                //    节点仍可连，产生「停止后仍显示旧 IP」的历史残留。
                //    下次启动由 service_target 实时查询，不依赖这里。
                if let Some(rec) = self.state.get(id)? {
                    let mut plan = rec.plan;
                    if let Some(c) = plan.cloud.as_mut() {
                        c.node_ip = None;
                        c.node_ssh_port = None;
                    }
                    self.state.update_plan(id, plan)?;
                }
                let note = if warnings.is_empty() {
                    None
                } else {
                    Some(format!("实例已关机，但：{}", warnings.join("；")))
                };
                self.state.set_status(id, DeploymentStatus::Stopped, note)?;
                Ok(())
            }
        }
    }

    /// 自建设备的「停止服务」：只停远端推理进程，**绝不关机**。
    ///
    /// ## 边界
    ///
    /// 自定义节点是用户自己的机器（可能就是用户的工作站），关机是破坏性
    /// 操作，不属于本工具的权限。所以这里只按端口停掉 `llama-server`，
    /// 释放显存、让出端口，机器保持运行。
    ///
    /// ## 为什么必须有这条路径
    ///
    /// `stop_service` 曾经无条件下调厂商 `power_off`，而自建设备的
    /// `origin.provider` 是空串（或 `ssh`）——于是报
    /// 「云端驱动 `` 未注册或未启用」，用户看到停止失败、进程却仍在跑、
    /// 显存仍被占用。这条分支把「自建设备」这一合法形态接住。
    fn stop_service_on_self_hosted(
        &self,
        id: &str,
        record: &mangosteen_core::state::DeploymentRecord,
    ) -> MnResult<()> {
        let mut warnings = Vec::new();
        if let Some(cloud) = record.plan.cloud.as_ref() {
            let port = cloud.engine_port;
            // 按模型名停止（用户要求）：模型文件名是进程命令行最稳定的
            // 锚点；端口是分配资源、可能漂移。台账缺模型路径时退回
            // 端口判据（兼容旧记录）。
            let model_name = {
                let p = cloud
                    .model_path
                    .rsplit('/')
                    .next()
                    .unwrap_or(&cloud.model_path);
                if p.is_empty() {
                    None
                } else {
                    Some(p.to_string())
                }
            };
            match self.device_target_for(cloud) {
                // 走自建设备（设置页登记的 SSH 目标）
                Some(target) => {
                    let workdir = self.config().cloud.remote_workdir.clone();
                    // 引擎感知（2026-11-27 下沉）：统一走 EnginePlugin 插件方法，不再直接调用 llama_cpp 模块
                    let engine = record
                        .plan
                        .cloud
                        .as_ref()
                        .map(|c| c.engine.engine)
                        .unwrap_or_default();
                    let plugin = mangosteen_engine::builtin_plugin(engine);
                    // 端口与大模型强绑定且全局唯一：统一按端口停止
                    let stop_res = plugin
                        .as_ref()
                        .map(|p| p.stop_on_port(&target, &workdir, port))
                        .unwrap_or(Ok(()));
                    stop_res.map_err(|e| MnError::Network {
                        stage: "停止推理进程".to_string(),
                        reason: format!(
                            "{} 的引擎进程停止失败：{e}",
                            model_name.as_deref().unwrap_or("远端端口模型")
                        ),
                    })?;
                    // 二次确认：按端口判据必须真的没了，不能只信脚本退出码。
                    //
                    // ## 校验失败 ≠ 停止失败
                    //
                    // 实测：停止脚本已经把进程杀干净（远端 GPU 归零、进程数 0），
                    // 紧接着的这次校验却因为 SSH 传输层抖动返回 255，旧实现用
                    // `?` 直接往外抛——于是「明明停成功了却报失败」，用户重试
                    // 也无法消除。校验是**辅助证据**，它的网络错误不能推翻
                    // 主操作的成功结论，只能降级成一条警告。
                    let still_running = plugin
                        .as_ref()
                        .is_some_and(|p| p.is_running(&target, &workdir, port).unwrap_or(false));
                    if still_running {
                        let engine_name = record
                            .plan
                            .cloud
                            .as_ref()
                            .map(|c| c.engine.engine.display_name())
                            .or_else(|| Some(engine.display_name()))
                            .unwrap_or("未知引擎");
                        return Err(MnError::Network {
                            stage: "停止推理进程".to_string(),
                            reason: format!(
                                "远端端口 {port} 的 {engine_name} 仍在运行，已阻止标记为「已停止」"
                            ),
                        });
                    }
                    // 已停止 / 校验没跑完（网络抖动）：都继续后续流程
                }
                // 既没有 device 也没有可用的节点信息：进程可能根本没起过，
                // 或者台账已与远端脱节。不谎报成功，如实说明。
                None => {
                    warnings.push("台账缺少可连接的节点信息，未执行远端停止".to_string());
                }
            }
        }

        // P0 优化（2026-11-21）：自建设备 stop 也保留密文与密钥，
        // 二次部署跳过下载。安全：密文 AES-256、密钥 600；destroy 时
        // 随磁盘清除。失败仅记 warning（不影响后续关机/隧道清理）。
        // stop_keep_ciphertext=false 时 shred（高安全/合规场景）。
        let keep_ciphertext = self.config().cloud.stop_keep_ciphertext;
        if let Some(cloud) = record.plan.cloud.as_ref() {
            if let Some(target) = self.device_target_for(cloud) {
                if keep_ciphertext {
                    eprintln!(
                        "[cloud] ✓ 部署 {} 密文已保留（stop 后二次部署可跳过下载）",
                        id
                    );
                } else {
                    let wd = self.config().cloud.remote_workdir.clone();
                    // 销毁加密模型文件（base 层基础文件操作，不依赖具体引擎）
                    let shred_script = format!(
                        "rm -f {wd}/models/*.enc {wd}/models/*.enc.download.* 2>/dev/null || true; \
                         rm -f {wd}/tls/.model_key 2>/dev/null || true; \
                         echo shred-done"
                    );
                    let out = mangosteen_engine::remote::ssh_exec(&target, &shred_script, 60);
                    if let Err(e) = out {
                        warnings.push(format!("静态数据销毁（密文/密钥）：{e}"));
                    } else if out.as_deref().is_ok_and(|o| o.contains("shred-done")) {
                        eprintln!(
                            "[cloud] ✓ 部署 {} 密文已销毁（stop_keep_ciphertext=false）",
                            id
                        );
                        mangosteen_platform::fs::audit_critical(&format!("model-shredded {}", id));
                    }
                }
            }
        }

        // 关隧道（保留实例）：自建设备机器不动，但本地转发必须收掉，
        // 否则每停一次就泄漏一条 ssh 与一个本地端口。
        // 不同节点可复用同一 engine_port（如 8080），必须用完整 spec
        // （含 ssh_host）精确匹配，不能只按 remote_port 关闭。
        self.close_tunnel_for(record);
        if let Some(port) = record.plan.local_access_port() {
            self.scheduler().release_port(port);
        }
        // 清掉节点连接信息（IP/端口可能漂移，下次启动实时查询）
        if let Some(rec) = self.state.get(id)? {
            let mut plan = rec.plan;
            if let Some(c) = plan.cloud.as_mut() {
                c.node_ip = None;
                c.node_ssh_port = None;
            }
            self.state.update_plan(id, plan)?;
        }

        let note = if warnings.is_empty() {
            Some("已停止推理服务；自定义节点的机器保留".to_string())
        } else {
            Some(format!("已停止推理服务，但：{}", warnings.join("；")))
        };
        self.state.set_status(id, DeploymentStatus::Stopped, note)?;
        Ok(())
    }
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
                    if let Err(e) = self.finish_start(
                        id,
                        local_port,
                        &target.host,
                        target.port,
                        sink,
                        cloud_plan.api_key.as_deref(),
                        cloud_plan.engine.engine,
                        cloud_plan.tls_cert_path.as_deref(),
                    ) {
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
                if let Err(e) = self.finish_start(
                    id,
                    local_port,
                    &host,
                    ssh_port,
                    sink,
                    cloud_plan.api_key.as_deref(),
                    cloud_plan.engine.engine,
                    cloud_plan.tls_cert_path.as_deref(),
                ) {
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
    #[allow(clippy::too_many_arguments)] // 参数与部署计划字段一一对应，便于审计
    fn finish_start(
        &self,
        id: &str,
        local_port: u16,
        node_host: &str,
        node_ssh_port: u16,
        sink: crate::progress::ProgressSink<'_>,
        api_key: Option<&str>,
        engine: mangosteen_core::config::InferenceEngine,
        tls_cert_path: Option<&str>,
    ) -> MnResult<()> {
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
                    engine.capabilities().health_path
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
                engine.capabilities().health_path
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
        let timeout = crate::PROVISIONING_TIMEOUT_SECS as i64;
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

/// 超时回滚用的 SSH 目标兜底：台账里没有 SSH 信息时返回占位目标，
/// 让 `rollback_failed_cloud` 的「按模型名停进程」尽力而为（失败只记日志）。
///
/// 真实 SSH 目标在正常部署路径上由 `PreparedCloud` 内存持有；看门狗只能
/// 从台账恢复，故此处构造「仅 host/port/user」的目标——密钥认证走默认
/// `~/.ssh` 查找，与部署期 `ssh-copy-id` 写入的位置一致。
///
/// 注意：这个函数只在 `tunnel_target_for` 推导不出来时才用到（比如
/// 厂商实例的 SSH 信息还没回写台账）。host 为空时 SSH 必然失败，
/// 但 `rollback_failed_cloud` 对进程停止失败是容忍的，不会中断关机流程。
fn fallback_ssh_for(rec: &DeploymentRecord) -> mangosteen_engine::remote::SshTarget {
    let cloud = rec.plan.cloud.as_ref();
    mangosteen_engine::remote::SshTarget {
        host: cloud.and_then(|c| c.node_ip.clone()).unwrap_or_default(),
        port: cloud.and_then(|c| c.node_ssh_port).unwrap_or(22),
        user: cloud
            .and_then(|c| c.node_ssh_user.clone())
            .unwrap_or_else(|| "root".to_string()),
        password: None,
        privilege_password: None,
        identity_file: None,
    }
}

/// 台账记录的「实例占用视图」：过滤共享部署所需的最小投影。
struct InstanceRef {
    id: String,
    provider: String,
    instance_id: String,
    status: String,
}

/// 从实例占用视图中筛出共享同一 `provider/instance_id` 的其他部署（纯函数）。
///
/// 判据与 [`Orchestrator::stop`] 一致；终态（stopped/destroyed）不占实例。
fn filter_other_deployments_on_instance(
    records: &[InstanceRef],
    provider: &str,
    instance_id: &str,
    exclude_id: &str,
) -> Vec<(String, String)> {
    records
        .iter()
        .filter(|r| r.id != exclude_id)
        .filter(|r| r.provider == provider && r.instance_id == instance_id)
        .filter(|r| !matches!(r.status.as_str(), "stopped" | "destroyed"))
        .map(|r| (r.id.clone(), r.status.clone()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 实例占用视图构造（字段与台账投影一致）。
    fn iref(id: &str, provider: &str, instance_id: &str, status: &str) -> InstanceRef {
        InstanceRef {
            id: id.into(),
            provider: provider.into(),
            instance_id: instance_id.into(),
            status: status.into(),
        }
    }

    /// 实测踩坑场景：qwen2.5-0.5b 与 qwen3.8-27b 共享同一台 V100S。
    /// stop 其中一个时，另一个必须被识别为「共享部署」。
    #[test]
    fn shared_instance_detected() {
        let records = vec![
            iref("dep-a", "compshare", "uhost-1", "stopped"),
            iref("dep-b", "compshare", "uhost-1", "ready"),
            iref("dep-c", "compshare", "uhost-2", "ready"),
        ];
        let others =
            filter_other_deployments_on_instance(&records, "compshare", "uhost-1", "dep-a");
        assert_eq!(others.len(), 1, "同实例其他部署应被识别：{others:?}");
        assert_eq!(others[0].0, "dep-b");
        assert_eq!(others[0].1, "ready");
    }

    /// 终态（Stopped/Destroyed）不占实例，不算共享。
    #[test]
    fn terminal_status_not_counted() {
        let records = vec![
            iref("dep-a", "compshare", "uhost-1", "ready"),
            iref("dep-b", "compshare", "uhost-1", "stopped"),
            iref("dep-c", "compshare", "uhost-1", "destroyed"),
        ];
        let others =
            filter_other_deployments_on_instance(&records, "compshare", "uhost-1", "dep-a");
        assert!(others.is_empty(), "终态不应算共享：{others:?}");
    }

    /// Failed/Provisioning 等非终态仍占实例（可能重试/恢复），必须算共享。
    #[test]
    fn failed_and_provisioning_count_as_shared() {
        let records = vec![
            iref("dep-a", "compshare", "uhost-1", "ready"),
            iref("dep-b", "compshare", "uhost-1", "failed"),
            iref("dep-c", "compshare", "uhost-1", "provisioning"),
        ];
        let others =
            filter_other_deployments_on_instance(&records, "compshare", "uhost-1", "dep-a");
        assert_eq!(others.len(), 2, "非终态应算共享：{others:?}");
    }

    /// 空 instance_id（origin 非云端且 cloud 也为空）不会误匹配真实实例。
    #[test]
    fn empty_instance_id_not_matched() {
        let records = vec![iref("dep-b", "compshare", "", "ready")];
        let others =
            filter_other_deployments_on_instance(&records, "compshare", "uhost-1", "dep-a");
        assert!(others.is_empty(), "空实例号不应命中：{others:?}");
    }

    // ===== 卸载节点状态预判（2026-12-05）：node_is_running 看护测试 =====

    use mangosteen_core::cloud::{
        AvailableSpec, DriverCapabilities, DriverRegistry, GpuSpec, Instance, InstanceSpec,
        InstanceState, NetworkEndpoint, ProviderDriver,
    };
    use mangosteen_core::estimate::{Assessment, KvCacheType, Placement, ResourceRequirement};
    use mangosteen_core::hardware::{HardwareProfile, HostProfile};
    use mangosteen_core::model::{ModelSpec, Quantization};
    use mangosteen_core::models::ModelStore;
    use mangosteen_core::plan::ComputeOrigin;
    use mangosteen_core::plan::{CloudPlan, DeploymentPlan, LocalPlan};
    use mangosteen_core::policy::{NodeSelector, ScoreWeights};
    use mangosteen_core::state::StateStore;
    use mangosteen_core::MnResult;
    use mangosteen_engine::EngineBuildContext;
    use mangosteen_platform::guard::AccessGuard;
    use mangosteen_provider::net::TunnelManager;
    use mangosteen_provider::orchestrator::{CloudOrchestrator, OrchestratorConfig};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Arc, Mutex};

    /// 云 API 明确状态 → 节点是否仍在运行的纯判定（表驱动）。
    ///
    /// 仅 `Running` 为 true（走 SSH 停进程）；其余状态均为 false（已关闭/
    /// 未启动，卸载时短路远端 SSH，只做本地清理）。
    #[test]
    fn state_means_running_only_for_running() {
        use mangosteen_core::cloud::InstanceState::*;
        assert!(
            Orchestrator::state_means_running(Running),
            "Running 应走 SSH"
        );
        for s in [
            Pending, Creating, Created, Starting, Stopping, Stopped, Destroyed,
        ] {
            assert!(
                !Orchestrator::state_means_running(s),
                "{s:?} 已关闭/未启动，应短路 SSH"
            );
        }
    }

    /// 可编排的 mock 驱动：describe 返回可配置状态或错误，并记录调用次数。
    struct MockDriver {
        name: String,
        describe_result: Mutex<Option<Result<InstanceState, mangosteen_core::MnError>>>,
        describe_calls: Arc<AtomicU64>,
    }

    impl MockDriver {
        fn new(name: &str, result: Result<InstanceState, mangosteen_core::MnError>) -> Self {
            Self {
                name: name.into(),
                describe_result: Mutex::new(Some(result)),
                describe_calls: Arc::new(AtomicU64::new(0)),
            }
        }
    }

    fn make_instance(id: &str, state: InstanceState) -> Instance {
        Instance {
            id: id.into(),
            provider: "mock".into(),
            state,
            spec: InstanceSpec {
                gpu: GpuSpec {
                    model: "RTX 4090".into(),
                    count: 1,
                    vram_bytes: 24 << 30,
                },
                cpu_cores: 8,
                memory_bytes: 32 << 30,
                disk_bytes: 50 << 30,
                image: "cuda".into(),
            },
            network: NetworkEndpoint {
                ssh_host: Some("1.2.3.4".into()),
                ssh_port: Some(23),
                inference_host: None,
                inference_port: None,
                public_url: None,
                ssh_password: None,
                ssh_login_command: None,
            },
            created_at: 0,
            price: None,
            display_name: None,
        }
    }

    impl ProviderDriver for MockDriver {
        fn name(&self) -> &str {
            &self.name
        }
        fn display_name(&self) -> &str {
            &self.name
        }
        fn capabilities(&self) -> DriverCapabilities {
            DriverCapabilities::default()
        }
        fn list_available_specs(&self) -> MnResult<Vec<AvailableSpec>> {
            Ok(vec![])
        }
        fn create(&self, _spec_id: &str, _name: Option<&str>) -> MnResult<Instance> {
            unreachable!("create 不应被调用")
        }
        fn start(&self, _id: &str) -> MnResult<Instance> {
            unreachable!("start 不应被调用")
        }
        fn stop(&self, _id: &str) -> MnResult<Instance> {
            unreachable!("stop 不应被调用")
        }
        fn destroy(&self, _id: &str) -> MnResult<()> {
            unreachable!("destroy 不应被调用")
        }
        fn describe(&self, id: &str) -> MnResult<Instance> {
            self.describe_calls.fetch_add(1, Ordering::Relaxed);
            match self.describe_result.lock().unwrap().take() {
                Some(Ok(s)) => Ok(make_instance(id, s)),
                Some(Err(e)) => Err(e),
                None => Ok(make_instance(id, InstanceState::Running)),
            }
        }
        fn list(&self) -> MnResult<Vec<Instance>> {
            Ok(vec![])
        }
    }

    /// 构造仅关心 node_is_running 的云端部署记录。
    fn cloud_record(
        provider: &str,
        instance_id: &str,
        device_id: Option<&str>,
    ) -> mangosteen_core::state::DeploymentRecord {
        let spec = ModelSpec {
            name: "qwen".into(),
            alias: None,
            params_b: 0.5,
            quant: Quantization::Q4KM,
            n_layers: 24,
            n_heads: 14,
            n_kv_heads: 2,
            embedding_dim: 896,
            vocab_size: 151_936,
            native_context: 32_768,
            file_size_bytes: 491_400_032,
        };
        let assessment = Assessment {
            placement: Placement::FullGpu,
            requirement: ResourceRequirement {
                weights_bytes: 400 << 20,
                kv_cache_bytes: 100 << 20,
                compute_buffer_bytes: 64 << 20,
                runtime_overhead_bytes: 200 << 20,
            },
            context_len: 8192,
            kv_cache: KvCacheType::F16,
            quant: Quantization::Q4KM,
            threads: 4,
            batch_size: 512,
            accelerator_budget_bytes: 24 << 30,
            host_budget_bytes: 48 << 30,
            warnings: vec![],
        };
        let engine = LocalPlan::from_assessment(
            &spec,
            "/root/mangosteen/models/qwen.gguf".to_string(),
            &assessment,
            8080,
        );
        let plan = DeploymentPlan {
            id: "dep-test".into(),
            model: spec,
            origin: ComputeOrigin::Cloud {
                provider: provider.to_string(),
                instance_id: instance_id.to_string(),
            },
            cloud: Some(CloudPlan {
                provider: provider.to_string(),
                gpu_model: "RTX 4090".to_string(),
                gpu_count: 1,
                vram_bytes_per_gpu: 24 << 30,
                cpu_cores: 8,
                memory_bytes: 32 << 30,
                disk_bytes: 50 << 30,
                image: "cuda128".to_string(),
                model_path: "/root/mangosteen/models/qwen.gguf".to_string(),
                engine_port: 8080,
                mmproj_path: None,
                draft_model_path: None,
                api_key: None,
                auxiliary_downloads: Vec::new(),
                local_port: 0,
                engine,
                max_price_per_hour: None,
                download_url: Some("https://example.com/qwen.gguf".to_string()),
                download_bytes: Some(491_400_032),
                download_sha256: None,
                tls: false,
                tls_cert_path: None,
                remote_model: None,
                node_ip: None,
                requested_spec_id: None,
                requested_image_id: None,
                requested_gpu_model: None,
                node_ssh_port: None,
                node_ssh_user: None,
                device_id: device_id.map(|d| d.to_string()),
                reuse_instance_id: None,
                reuse_provider: None,
                search_candidates: None,
                engine_name: None,
                engine_download_url: None,
            }),
            assessment,
            created_at: 1_700_000_000,
            fallback_trail: vec![],
        };
        let mut r = mangosteen_core::state::DeploymentRecord::from_plan(plan);
        r.status = DeploymentStatus::Ready;
        r.updated_at = 1_700_000_000;
        r
    }

    /// 构造带 mock 驱动的编排器（临时台账，不触真实文件系统业务路径）。
    ///
    /// 返回 `(编排器, describe 调用计数)`：driver 已 move 进 registry，
    /// 用 Arc 共享计数句柄供断言。
    fn test_orchestrator(driver: MockDriver) -> (Orchestrator, Arc<AtomicU64>) {
        let calls = driver.calls_handle();
        let config: mangosteen_core::config::Config = serde_json::from_str("{}").unwrap();
        let assessor = crate::assess::Assessor::new(HardwareProfile {
            os: "linux".into(),
            arch: "x86_64".into(),
            host: HostProfile {
                total_memory_bytes: 48 << 30,
                available_memory_bytes: 32 << 30,
                physical_cores: 8,
                logical_cores: 16,
                cpu_model: "test".into(),
            },
            accelerators: vec![],
        });
        let engine = EngineBuildContext::default();
        let mut reg = DriverRegistry::new();
        reg.register(Box::new(driver));
        let selector = NodeSelector::with_weights(ScoreWeights::default()).unwrap();
        let tunnels = TunnelManager::new(30500, 30510, "/nonexistent/ssh", None).unwrap();
        let orch_cfg = OrchestratorConfig {
            engine_pre_download: Some(crate::engine_ops::engine_pre_download_hook(
                String::new(),
                String::new(),
                String::new(),
            )),
            ..OrchestratorConfig::default()
        };
        let cloud = CloudOrchestrator::new(reg, selector, tunnels, orch_cfg);
        let tmp = std::env::temp_dir().join(format!(
            "mangosteen-node-test-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let state = StateStore::new(tmp.join("state.json"));
        let models = ModelStore::new(
            tmp.join("models.json"),
            AccessGuard::new(vec![], u64::MAX),
            false,
        );
        let orch = Orchestrator::new(config, assessor, engine, Some(cloud), state, models).unwrap();
        (orch, calls)
    }

    impl MockDriver {
        /// describe 调用计数的共享句柄（driver move 后仍可读）。
        fn calls_handle(&self) -> Arc<AtomicU64> {
            self.describe_calls.clone()
        }
    }

    /// 实例 Running：node_is_running=true（走 SSH 停进程），describe 被调用。
    #[test]
    fn node_running_true_for_running_instance() {
        let driver = MockDriver::new("mock", Ok(InstanceState::Running));
        let (orch, calls) = test_orchestrator(driver);
        let rec = cloud_record("mock", "i-1", None);
        assert!(orch.node_is_running(&rec), "Running 应走 SSH");
        assert_eq!(calls.load(Ordering::Relaxed), 1, "describe 应被调用一次");
    }

    /// 实例 Stopped：node_is_running=false（短路 SSH），describe 被调用。
    #[test]
    fn node_not_running_for_stopped_instance() {
        let driver = MockDriver::new("mock", Ok(InstanceState::Stopped));
        let (orch, calls) = test_orchestrator(driver);
        let rec = cloud_record("mock", "i-1", None);
        assert!(!orch.node_is_running(&rec), "Stopped 应短路 SSH");
        assert_eq!(calls.load(Ordering::Relaxed), 1, "describe 应被调用一次");
    }

    /// describe 查询失败：保守 true（走 SSH，由原有错误处理兜底）。
    #[test]
    fn node_running_true_when_describe_fails() {
        let driver = MockDriver::new(
            "mock",
            Err(mangosteen_core::MnError::Provider {
                provider: "mock".into(),
                code: "boom".into(),
                message: "查询失败".into(),
            }),
        );
        let (orch, _drv) = test_orchestrator(driver);
        let rec = cloud_record("mock", "i-1", None);
        assert!(orch.node_is_running(&rec), "查询失败应保守视为运行中");
    }

    /// driver 未注册：保守 true（走 SSH）。
    #[test]
    fn node_running_true_when_driver_missing() {
        let driver = MockDriver::new("other", Ok(InstanceState::Stopped));
        let (orch, _drv) = test_orchestrator(driver);
        let rec = cloud_record("mock", "i-1", None);
        assert!(orch.node_is_running(&rec), "无 driver 应保守视为运行中");
    }

    /// 自定义节点（device_id 非空）：保守 true，且不调用 describe。
    #[test]
    fn node_running_true_for_custom_device_without_describe() {
        let driver = MockDriver::new("mock", Ok(InstanceState::Stopped));
        let (orch, calls) = test_orchestrator(driver);
        let rec = cloud_record("mock", "i-1", Some("dev-1"));
        assert!(orch.node_is_running(&rec), "自定义节点应保守视为运行中");
        assert_eq!(
            calls.load(Ordering::Relaxed),
            0,
            "自定义节点不应调用 describe"
        );
    }

    /// provider 为空：保守 true，且不调用 describe。
    #[test]
    fn node_running_true_when_provider_empty() {
        let driver = MockDriver::new("mock", Ok(InstanceState::Stopped));
        let (orch, calls) = test_orchestrator(driver);
        let rec = cloud_record("", "i-1", None);
        assert!(orch.node_is_running(&rec), "provider 空应保守视为运行中");
        assert_eq!(
            calls.load(Ordering::Relaxed),
            0,
            "provider 空不应调用 describe"
        );
    }

    /// instance_id 为空：保守 true，且不调用 describe。
    #[test]
    fn node_running_true_when_instance_id_empty() {
        let driver = MockDriver::new("mock", Ok(InstanceState::Stopped));
        let (orch, calls) = test_orchestrator(driver);
        let rec = cloud_record("mock", "", None);
        assert!(orch.node_is_running(&rec), "instance_id 空应保守视为运行中");
        assert_eq!(
            calls.load(Ordering::Relaxed),
            0,
            "instance_id 空不应调用 describe"
        );
    }
}
