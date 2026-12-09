//! 拆分自 lifecycle.rs：Orchestrator 生命周期方法组。
use super::*;

impl Orchestrator {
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

    pub(crate) fn node_key(record: &mangosteen_core::state::DeploymentRecord) -> String {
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
    pub(crate) fn device_target_for(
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
    pub(crate) fn tunnel_target_for(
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
    pub(crate) fn close_tunnel_for(&self, record: &mangosteen_core::state::DeploymentRecord) {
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
    pub(crate) fn vendor_wait_target(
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
    pub(crate) fn other_deployments_on_instance(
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
    pub(crate) fn stop_shared_instance_service(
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
}
