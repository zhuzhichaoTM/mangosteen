//! 拆分自 provision.rs：Orchestrator 部署方法组。
use super::*;

impl Orchestrator {
    /// 生成任务级 API Key（safety 分支，改动点 2）。
    ///
    /// 首选 `openssl rand -hex 32`（与执行脚本包的 SOP 一致）；openssl
    /// 不可用时退化 `/dev/urandom`（二者都是 CSPRNG，uit 均可接受）。
    /// 64 位 hex 串：128 bit 熵，无分隔符，可安全进 `--api-key-file`。
    /// 每次部署计划生成时调用一次，随台账持久化（`CloudPlan::api_key`）。
    pub(crate) fn generate_api_key() -> String {
        generate_api_key_pub()
    }

    /// 为云端节点按部署时记录的引擎生成启动配置。
    ///
    /// 编排层作为第三层入口负责调用引擎 SPI；CloudOrchestrator 只执行
    /// 收到的标准配置，不依赖 `mangosteen-engine`，也不解释引擎 flags。
    ///
    /// ## 安全（safety 分支）
    ///
    /// bind_host 从硬编码 `"0.0.0.0"` 改为读取 `[cloud] bind_host` 配置，
    /// **默认 `127.0.0.1`**：llama-server 只监听回环，公网完全不可达，
    /// 访问一律走 SSH 隧道。历史上写死 0.0.0.0 意味着只要安全组放行了
    /// llama 端口，明文推理接口就直接暴露公网（prompt 裸奔 + 白嫖）。
    ///
    /// 需要直接对外暴露（如内网可信环境）时显式配置
    /// `bind_host = "0.0.0.0"`，并自行确保鉴权与防火墙就位。
    pub(crate) fn cloud_launch_config(
        &self,
        plan: &mangosteen_core::plan::CloudPlan,
    ) -> MnResult<mangosteen_core::plan::EngineLaunchConfig> {
        // 部署按推理名称选引擎插件（框架静态注册 -> 注册表查询）。
        let Some(plugin) = self.engines_registry.by_name(plan.engine.engine.id()) else {
            return Err(MnError::bad_request(format!(
                "云端部署记录中的推理引擎 {} 尚未适配",
                plan.engine.engine.display_name()
            )));
        };
        let config = self
            .config
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let bind_host = config.cloud.bind_host.as_str();
        if bind_host != "127.0.0.1" && bind_host != "localhost" {
            eprintln!(
                "[safety-warn] cloud.bind_host = \"{bind_host}\"：llama-server 将对非回环地址监听，\
                 请确认鉴权（--api-key-file）与安全组限制已就位"
            );
        }
        let mut launch = plugin.launch_config(&plan.engine, bind_host, plan.engine_port);
        // 任务级 API Key（safety 分支，改动点 2）解析优先级：
        //
        // 1. **config 固定 key**（`[cloud] api_key`，支持 file/env 引用）——
        //    用户显式配置时所有部署共用一把，网关与上游天然一致；
        // 2. **台账已定钥**（`plan.api_key`）——同一部署的重启/恢复路径
        //    复用计划阶段的 key，绝不换钥（历史上这里每次启动重新生成，
        //    台账存 A、实例用 B，网关持 A 调只认 B 的上游 → 400）；
        // 3. **随机生成**——全新部署且用户未配置时的兜底。
        //
        // 密钥由 start_llama_server_with_key 写入远端 600 文件并追加
        // --api-key-file，不进 argv、不进日志。
        if launch.api_key.is_none() {
            let env = &mangosteen_platform::paths::real_env as &dyn Fn(&str) -> Option<String>;
            let configured = config
                .cloud
                .api_key
                .as_ref()
                .and_then(|r| r.resolve(env).ok())
                .filter(|k| !k.trim().is_empty());
            launch.api_key = Some(
                configured
                    .or_else(|| plan.api_key.clone())
                    .unwrap_or_else(Self::generate_api_key),
            );
        }
        Ok(launch)
    }

    /// 解析部署目标节点：已保存设备优先，其次云厂商创建。
    ///
    /// 规则（与 UI 的确认弹窗一致）：
    ///
    /// 1. `req.device_id` 有值 → 用这台设备，**绝不创建实例**；
    /// 2. 用户显式选了云规格（`cloud_spec`）→ 走云厂商；
    /// 3. 设备列表非空 → 默认第一台（用户「添加了机器就希望用它」）；
    /// 4. 否则走云厂商。
    pub(crate) fn resolve_device(&self, req: &DeploymentRequest) -> Option<DeviceTarget> {
        // ## 选择优先级（用户明确要求的原则，三者严格互斥）
        //
        // 1. `cloud_spec` 有值 → 用户选了 GPU 规格，**按规格创建新实例**
        //    （停机同型号实例由后端按型号自动开机复用）。此时绝不能落回
        //    自定义节点或运行中实例——历史上正是 device_id 检查在前、
        //    cloud_spec 在后，导致「选了 P40 规格却连到自定义节点」。
        // 2. `reuse_instance_id` 有值 → 复用指定的运行中实例。
        // 3. `device_id` 有值 → 用这台自定义节点，绝不创建实例。
        // 4. 都没有 → 按 target 决定是否兜底到第一台已登记设备。
        let find = |id: &str| -> Option<DeviceTarget> {
            let cfg = self.config();
            cfg.remote_devices
                .iter()
                .find(|d| d.id == id)
                .map(|d| DeviceTarget::from_config(d, &cfg.cloud.remote_workdir))
        };
        // 1. GPU 规格优先：走云厂商创建（复用由 provision_resources 内部处理）
        //
        // `cloud_spec`（完整规格 ID）与 `gpu_model`（仅 GPU 型号）都表示
        // 「用户明确要按 GPU 选点创建」——CLI 的 `--gpu-model 3080Ti` 只设置
        // gpu_model 而不设置 cloud_spec，历史上漏查 gpu_model 导致
        // `deploy --gpu-model X` 被兜底到第一台自定义节点（实测报
        // `Could not resolve hostname 1.1.1.1.1`）。
        if req.cloud_spec.is_some()
            || req
                .gpu_model
                .as_deref()
                .map(str::trim)
                .is_some_and(|s| !s.is_empty())
        {
            return None;
        }
        // 2. 复用指定实例：与设备列表无关（详见下方历史注释）
        //
        // 复用语义已经指明「挂到哪台厂商实例」，与设备列表无关。
        if req
            .reuse_instance_id
            .as_deref()
            .map(str::trim)
            .is_some_and(|s| !s.is_empty())
        {
            return None;
        }
        // 3. 显式指定自定义节点
        if let Some(id) = req
            .device_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return find(id);
        }
        // ## 明确要云厂商时同样不能兜底到「第一个已保存设备」
        //
        // `target=Cloud` 表示调用方已经决定创建/复用厂商实例（部署页
        // 「部署」按钮的默认路径）。此时若配置里恰好登记过任意一台
        // 自定义节点，旧兜底会把请求劫持成「部署到那台机器」——实测
        // 表现为：新实例已创建成功，部署却去连一台密码为空的旧设备，
        // 报「自定义节点未提供登录密码」，而新实例成为无人认领的
        // 计费孤儿。设备兜底只对「本地优先、跑不动才找已登记机器」
        // 的 Auto/Local 请求生效。
        if req.target == crate::ComputeTarget::Cloud {
            return None;
        }
        let cfg = self.config();
        cfg.remote_devices
            .first()
            .map(|d| DeviceTarget::from_config(d, &cfg.cloud.remote_workdir))
    }

    /// 执行云端/远端部署的**设备配置阶段**。
    ///
    /// `why_cloud` 说明「为什么走云端」，用于无可用服务商时给出准确原因。
    pub(crate) fn prepare_cloud(&self, p: PrepareCloudParams<'_>) -> MnResult<PreparedDeployment> {
        let PrepareCloudParams {
            evaluated,
            cloud_plan,
            trail,
            why_cloud,
            device,
            config_template_text,
            sink,
        } = p;
        use crate::progress::{DeployStage, StageOutcome};

        // 云端必须在远端把权重拿到，否则会建出一台「实例就绪但没有推理服务」
        // 的机器——用户看到部署成功、对话却 502，而且还在按小时计费。
        if cloud_plan.download_url.is_none() && cloud_plan.remote_model.is_none() {
            return Err(MnError::bad_request(format!(
                "无法在远端获取模型 {}：没有可用的下载地址。\
                 云端部署要求模型来自可下载的源（ModelScope / HuggingFace）；\
                 若是本地自有文件，请把它打进镜像。",
                evaluated.spec.name
            )));
        }

        let required = self.assessor.cloud_vram_requirement(
            &evaluated.spec,
            evaluated.assessment.context_len,
            evaluated.assessment.kv_cache,
            evaluated.assessment.batch_size,
        );

        let id = self.new_deployment_id(evaluated);
        let mut plan = self.scheduler().assemble_plan(
            id.clone(),
            evaluated,
            &Decision::Cloud {
                plan: Box::new(cloud_plan.clone()),
                reason: trail.last().cloned().unwrap_or_default(),
            },
            trail,
        )?;

        // 目标节点信息先落台账（此时还没连上，先记账再动手）
        if let (Some(c), Some(d)) = (plan.cloud.as_mut(), device.as_ref()) {
            c.device_id = Some(d.device.id.clone());
            c.node_ip = Some(d.device.host.clone());
            c.node_ssh_port = Some(d.device.port);
            c.node_ssh_user = Some(d.device.user.clone());
            c.provider = "ssh".to_string();
        }
        self.state
            .upsert(DeploymentRecord::from_plan(plan.clone()))?;
        self.state
            .set_status(&id, DeploymentStatus::Provisioning, None)?;

        sink(
            DeployStage::Selecting,
            StageOutcome::Running,
            match &device {
                Some(d) => format!(
                    "进入节点选择：评估资源需求已确定，等待节点连接：{}:{}",
                    d.device.host, d.device.port
                ),
                None => format!(
                    "进入节点选择：评估资源需求已确定，等待创建满足显存 ≥ {} 的 GPU 节点",
                    mangosteen_platform::fs::human_bytes(required)
                ),
            },
        );
        // 远端节点配置和模型下载必须在对应的节点创建阶段完成后才开始。
        // 不在这里提前写 Downloading，避免 UI 在实例创建期间跳过配置阶段。

        // 远端下载进度 → 阶段说明（回调来自轮询线程，只做内存写入）
        let total = cloud_plan.download_bytes;
        // 下载全程台账心跳：看门狗以 updated_at 判 provisioning 超时
        // （PROVISIONING_TIMEOUT_SECS=600s），而大模型下载（vLLM FP8
        // 整仓库 60GB+）30+ 分钟不写台账会被误杀。这里按 ≥30s 节流
        // touch，让看门狗感知仍在推进。用 AtomicU64 存「上次心跳的
        // unix 秒」，0 表示从未心跳。
        let last_beat = std::sync::atomic::AtomicU64::new(0);
        let progress = |done: u64, expected: Option<u64>| {
            let now = mangosteen_core::time::now_unix() as u64;
            let prev = last_beat.load(std::sync::atomic::Ordering::Relaxed);
            if now.saturating_sub(prev) >= 30
                && last_beat
                    .compare_exchange(
                        prev,
                        now,
                        std::sync::atomic::Ordering::Relaxed,
                        std::sync::atomic::Ordering::Relaxed,
                    )
                    .is_ok()
            {
                if let Err(e) = self.state.touch(&id) {
                    eprintln!("[cloud] ⚠ {id} 下载心跳刷新台账失败：{e}");
                }
            }
            let total_text = expected
                .or(total)
                .map(mangosteen_platform::fs::human_bytes)
                .unwrap_or_else(|| "未知".to_string());
            sink(
                DeployStage::Downloading,
                StageOutcome::Running,
                format!(
                    "云端下载模型中：{} / {}",
                    mangosteen_platform::fs::human_bytes(done),
                    total_text
                ),
            );
        };

        let prepared = match device {
            Some(d) => self.prepare_device_node(PrepareDeviceNodeParams {
                id: &id,
                plan,
                device: d,
                progress: &progress,
                config_template_text,
                sink,
            }),
            None => self.prepare_vendor_node(PrepareVendorNodeParams {
                id: &id,
                plan,
                progress: &progress,
                why_cloud,
                config_template_text,
                sink,
            }),
        };

        match prepared {
            Ok(mut p) => {
                // 回填 fallback_trail 为实际选中的云厂商，替代之前的 "cloud:unspecified" 兜底。
                // 自定义节点 provider="ssh"；云厂商节点 provider 由 apply_selection 在
                // prepare_vendor_node 内回填（如 "compshare"）。
                let provider = p
                    .plan
                    .cloud
                    .as_ref()
                    .map(|c| c.provider.clone())
                    .unwrap_or_else(|| "ssh".to_string());
                if p.plan.fallback_trail != vec![provider.clone()] {
                    p.plan.fallback_trail = vec![provider];
                    if let Err(e) = self.state.update_plan(&id, p.plan.clone()) {
                        eprintln!("[cloud] ⚠ 实例 {id} fallback_trail 回填台账失败：{e}");
                    }
                }
                sink(
                    DeployStage::Selecting,
                    StageOutcome::Done,
                    format!("节点创建完成：{}", redact_node(&p.ssh.host, p.ssh.port)),
                );
                sink(
                    DeployStage::Configuring,
                    StageOutcome::Done,
                    format!(
                        "节点配置完成：{}",
                        redact_ssh(&format!("{}@{}:{}", p.ssh.user, p.ssh.host, p.ssh.port))
                    ),
                );
                Ok(PreparedDeployment::Cloud(Box::new(p)))
            }
            Err(e) => {
                // 失败也**不销毁**实例：节点配置/下载失败往往只是网络或
                // 一次性错误，机器上已装好的环境仍然值钱。停机能立即止住
                // GPU 计费，同时保留现场供用户重试。
                self.park_failed_instance(&id, &e);
                Err(e)
            }
        }
    }

    /// 部署失败时的「停放」：停推理进程 + 关隧道 + 实例关机（不销毁）。
    ///
    /// ## 为什么统一用它取代销毁
    ///
    /// 1. 失败原因多为可恢复（网络抖动、镜像内依赖缺失、参数不兼容），
    ///    把机器留着，用户修完配置点「部署」就能复用同一实例；
    /// 2. 关机已能停止 GPU 计费，不销毁不会造成持续费用；
    /// 3. 真正销毁交给系统按策略回收，或在删除自定义节点时处理。
    ///
    /// 自定义节点是用户自己的机器，**只停进程，不关机**。
    ///
    /// ## 连接类失败直接删台账（用户要求）
    ///
    /// 「远端无法建立连接（非认证）」——实例被手动关闭、被回收、网络
    /// 不可达——时，远端已经没有可复用的现场，残留的台账只会让下次
    /// 部署继续连一个死节点。此时删除台账记录，用户重新执行 deploy
    /// 即从零开始。认证失败（Permission denied）保留台账：机器活着，
    /// 修好密钥即可重试。
    fn park_failed_instance(&self, id: &str, err: &MnError) {
        // 连接类失败（非认证）→ 删除台账，重新开始
        let err_text = err.to_string();
        let auth_failure = err_text.contains("Permission denied")
            || err_text.contains("Too many authentication failures");
        let connect_failure = !auth_failure
            && matches!(err, MnError::Network { .. })
            && (err_text.contains("连接")
                || err_text.contains("隧道")
                || err_text.contains("失联")
                || err_text.contains("不可达")
                || err_text.contains("timed out")
                || err_text.contains("refused")
                || err_text.contains("unreachable")
                || err_text.contains("closed by")
                || err_text.contains("No route"));
        if connect_failure {
            // 清理本部署的隧道（尽力而为），再删台账
            if let Some(rec) = self.state.get(id).ok().flatten() {
                if let Some(cloud) = rec.plan.cloud.as_ref() {
                    if let Some(host) = cloud.node_ip.clone() {
                        let ssh = SshTarget {
                            host,
                            port: cloud.node_ssh_port.unwrap_or(22),
                            user: cloud.node_ssh_user.clone().unwrap_or_else(|| "root".into()),
                            password: None,
                            privilege_password: None,
                            identity_file: None,
                        };
                        let spec = mangosteen_provider::orchestrator::tunnel_spec_for(
                            &ssh,
                            cloud.engine_port,
                            false,
                            Some(cloud.engine_port),
                        );
                        let _ = self.cloud().as_ref().map(|o| o.tunnels().close(&spec));
                    }
                }
            }
            let _ = self.state.remove(id);
            eprintln!(
                "[state] 远端无法建立连接（非认证失败），已清理台账 {id}，可直接重新执行 deploy"
            );
            return;
        }

        let Some(rec) = self.state.get(id).ok().flatten() else {
            return;
        };
        let Some(cloud) = rec.plan.cloud.clone() else {
            return;
        };
        let ComputeOrigin::Cloud {
            provider,
            instance_id,
        } = &rec.plan.origin;
        // 「是不是厂商实例」只看 provider + instance_id 是否都有值：
        // `device_id` 只表示用户给这台机器起过名字，与托管归属无关。
        // 详见 `rollback_failed_cloud` 里的同一判据说明。
        let vendor_managed = !provider.trim().is_empty() && !instance_id.trim().is_empty();
        // 共享节点保护：用户复用的实例、或同机多模型的自建设备上，
        // 其它模型的推理可能正在运行。此时绝不能 stop_service（会停掉
        // 整机全部 llama-server 并关机），只能保留实例运行状态。
        let shared_node = self.has_other_active_on_node(id, &rec);
        let mut note = err.to_string();
        if vendor_managed && !shared_node {
            if let Some(o) = self.cloud().as_mut() {
                // 先按端口停本部署的进程（可能已起来），再关机。
                // 端口与大模型强绑定且全局唯一（2026-12-02 用户裁决）：
                // 直接按 engine_port 精确停止，不再按模型名模糊匹配。
                let _ = crate::engine_ops::stop_service_on_port(
                    o,
                    provider,
                    instance_id,
                    cloud.engine_port,
                    None,
                );
                if let Err(e) = o.power_off(provider, instance_id) {
                    note = format!("{err}；且实例 {instance_id} 关机失败，可能仍在计费：{e}");
                } else {
                    note = format!("{err}；实例 {instance_id} 已停止保存，可再次部署复用");
                }
            }
        } else if vendor_managed && shared_node {
            note = format!("{err}；节点上仍有其它模型的部署在运行，实例保持开机不受影响");
        }
        // 隧道只关本次部署自己的（按 node_ip + engine_port 定位）；
        // 拿不到节点信息时保留隧道不动，绝不 close_all 误伤其它模型。
        if let Some(host) = cloud.node_ip.clone() {
            let ssh = SshTarget {
                host,
                port: cloud.node_ssh_port.unwrap_or(22),
                user: cloud.node_ssh_user.clone().unwrap_or_else(|| "root".into()),
                password: None,
                privilege_password: None,
                identity_file: None,
            };
            let spec = mangosteen_provider::orchestrator::tunnel_spec_for(
                &ssh,
                cloud.engine_port,
                false,
                Some(cloud.engine_port),
            );
            if cloud.device_id.is_some() {
                let _ = self.tunnels().close(&spec);
            } else if let Some(o) = self.cloud().as_mut() {
                let _ = o.tunnels_mut().close(&spec);
            }
        }
        let _ = self
            .state
            .set_status(id, DeploymentStatus::Failed, Some(note));
    }
}
