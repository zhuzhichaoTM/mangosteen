// 拆分自 orchestrator.rs（include! 嵌入，同一模块作用域）。

impl CloudOrchestrator {
    /// **设备配置阶段**：建实例（若需要）→ 准备远端资源 → 建隧道。
    ///
    /// 只做到「机器可用、权重就位、隧道通了」，**不启动引擎**。
    /// 启动留给 [`Self::start_engine`]，对应产品要求的两段式：
    /// 设备配置完成后再启动模型。
    ///
    /// ## 参数 `local_port`
    ///
    /// 若非 0，则使用指定的本地端口建立隧道（由编排层从调度器分配，
    /// 避免网关重启后端口从错误起始值如 8080 开始分配）；
    /// 若为 0，则由隧道管理器自动分配。
    pub fn provision_resources(
        &self,
        constraints: &SelectionConstraints,
        plan: &CloudPlan,
        _on_progress: Option<&(dyn Fn(u64, Option<u64>) + Send + Sync)>,
        local_port: u16,
    ) -> MnResult<ProvisionedResources> {
        // 先查询云端现有实例。这里是当前部署编排实际使用的入口（区别于
        // 旧的 provision_with_progress），因此复用逻辑必须在这里执行；否则
        // UI 选择 P40 后仍会直接走 pick/create，重复创建 uhost 实例。
        //
        // 用户显式指定了复用实例（节点选择弹窗里挑的「已有节点」）时，
        // 严格按 (provider, id) 复用，优先级高于 GPU 型号自动匹配：
        // 用户明确挑了机器，就不该再开一台新的计费实例。停机实例先开机，
        // 运行中实例直接挂载——同机多模型由编排层分配互不冲突的引擎端口。
        if let Some(want_id) = plan
            .reuse_instance_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let (provider, mut instance) =
                self.find_instance_by_id(plan.reuse_provider.as_deref(), want_id)?;
            eprintln!(
                "[cloud] ✓ 复用用户指定实例 {provider} · {}（状态 {}）",
                instance.id, instance.state
            );
            let driver = self.registry.get(&provider)?;
            // ## 状态滞后防御：find_instance_by_id 的状态可能是厂商缓存
            // （详见下方 GPU 型号匹配分支的注释）。
            if let Ok(fresh) = driver.describe(&instance.id) {
                if fresh.state != instance.state {
                    eprintln!(
                        "[cloud] ⚠ 实例 {} 状态已刷新：{} → {}（厂商状态滞后）",
                        instance.id, instance.state, fresh.state
                    );
                    instance = fresh;
                }
            }
            // ## 直接开机 + 秒级探活兜底（伪 Running 防线）
            //
            // 匹配到可复用实例 → 立即发开机指令（Stopped/Created 真开机）→
            // 等待 Running → 恢复凭证 → 装公钥免密。
            //
            // 但「厂商标 Running」≠「机器真活着」：上轮回滚关机后厂商状态
            // 同步滞后时，start 对 Running **幂等跳过**——什么都不做，机器
            // 依然是关机的，SSH 每条命令 5 轮×15s 超时，表现为永久卡死
            // （实测 dep 卡「设备选择」10 分钟）。因此开机后必须做一次
            // **秒级探活**（ssh_probe：单次连接、无重试、判定与凭据无关）：
            // 不可达 → stop → 等真实 Stopped → start 强制重启，这是伪
            // Running 唯一有效的处置。
            // start 结果处理同 GPU 匹配分支：状态赋回 instance，避免
            // wait_until_running 重复 start 撞 226619 限频。
            //
            // 账户类错误（欠费/未支付订单/库存不足）：重试 600s 必然
            // 再失败——立即失败并提示用户处理，不空等（2026-11-21 实测：
            // 226604 无库存时每 30s 重试一轮、连撞 226619 限频，600s 后
            // 报 start_timeout 掩盖真实原因）。
            match driver.start(&instance.id) {
                Ok(fresh) => {
                    instance = fresh;
                }
                Err(e) => {
                    if let MnError::Provider { code, .. } = &e {
                        let non_retryable = vendor_code_is(
                            code,
                            &[
                                vendor_codes::ARREARS,
                                vendor_codes::EXPIRED,
                                vendor_codes::RESOURCE_NOT_ENOUGH,
                                vendor_codes::NOT_VERIFIED,
                                vendor_codes::UNPAID_ORDER,
                            ],
                        );
                        if non_retryable {
                            return Err(MnError::Provider {
                                provider: provider.clone(),
                                code: code.clone(),
                                message: format!(
                                    "实例 {} 启动失败（{}，重试无效）：{}。请处理账户/库存问题后重试。",
                                    instance.id, code, e
                                ),
                            });
                        }
                    }
                    eprintln!("[cloud] ⚠ 实例 {} 启动指令失败：{e}", instance.id);
                }
            }
            self.wait_until_running(driver, &mut instance, Some(plan.engine_port), 8)?;
            force_reboot_if_unreachable(driver, &mut instance, &self.config)?;
            // 开机后恢复登录凭证：统一重置为固定密码 "1qaz@WSX"
            restore_login_credential(driver, &mut instance, &self.config);
            // 先把本机公钥装进节点，隧道才走密钥认证（密码 askpass 极易失手）
            // 引擎感知（2026-11-25）：TLS 生成按 supports_tls 能力决定
            let ssh =
                ensure_key_target_with_engine(&instance, &self.config, Some(plan.engine.engine))?;
            mangosteen_platform::remote::confirm_remote_reachable(&ssh)?;
            // 隧道不在此建立：此时引擎尚未启动（远端端口无人监听），
            // 且隧道统一由 commit_cloud 的 ensure_tunnel_to 在启动后建立。
            // 这里只回传调用方从调度器分配的本地端口——端口全程只分配
            // 一次、以台账为准，避免 prepare/commit 两阶段端口漂移。
            return Ok(ProvisionedResources {
                instance: Some(instance),
                ssh,
                workdir: self.config.remote_workdir.trim_end_matches('/').to_string(),
                local_port,
            });
        }
        let requested_gpu_owned = plan
            .requested_gpu_model
            .as_deref()
            .or_else(|| (!plan.gpu_model.trim().is_empty()).then_some(plan.gpu_model.as_str()))
            .map(|s| s.trim().to_string());
        // ## 自动优先复用已有停机实例（默认开启，可用 [cloud]
        // auto_reuse_stopped_instance = false 关闭）
        //
        // 用户按「部署成功后只关机不销毁」长期保留实例，盘上已有引擎包、
        // apt 依赖、JIT 缓存与权重。普通 deploy 未显式指定 GPU/实例时，
        // 若账户下已有满足本次部署硬约束（64K 推导显存下限、GPU 黑名单、
        // 模板磁盘档位、价格上限、镜像）的停机/运行实例，优先开机复用：
        // 实测全新节点 311s → 同实例热复用 111s，且省一台新机计费。
        // 查询失败时降级回落新建，不引入新的失败模式。
        // 只有 plan.requested_gpu_model 才代表用户显式指定；plan.gpu_model
        // 是自动选点结果，不能拿它当「用户指定了型号」而绕过自动复用。
        let explicit_gpu = plan
            .requested_gpu_model
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        // 规格报价表：停机实例 price=None，用当前同型号最低价排序，
        // 保证「最便宜」按开机后计费而非停机时的 ¥0.000/h 判定。
        // 同时缓存 pick 结果，回落新建时直接复用，不重复查云 API。
        let pick_result = self.pick(constraints).ok();
        let price_by_gpu = pick_result
            .as_ref()
            .map(|(best, ranked, all)| {
                let mut m = std::collections::BTreeMap::new();
                for (_, spec) in all.iter() {
                    let key = mangosteen_core::policy::normalize_gpu_model(&spec.spec.gpu.model);
                    let entry = m.entry(key).or_insert(f64::MAX);
                    if spec.price.per_hour_cny > 0.0 && spec.price.per_hour_cny < *entry {
                        *entry = spec.price.per_hour_cny;
                    }
                }
                for sc in ranked.iter().chain(std::iter::once(best)) {
                    let key = mangosteen_core::policy::normalize_gpu_model(&sc.gpu_model);
                    let entry = m.entry(key).or_insert(f64::MAX);
                    if sc.price_per_hour > 0.0 && sc.price_per_hour < *entry {
                        *entry = sc.price_per_hour;
                    }
                }
                m
            })
            .unwrap_or_default();
        let auto_reuse = if self.config.auto_reuse_stopped_instance && explicit_gpu.is_none() {
            match self.find_reusable_instances_by_price(
                constraints,
                plan.requested_image_id.as_deref(),
                &price_by_gpu,
            ) {
                Ok(found) => found,
                Err(e) => {
                    eprintln!("[cloud] ⚠ 自动复用实例查询失败，回落新建：{e}");
                    Vec::new()
                }
            }
        } else {
            Vec::new()
        };
        for (provider, instance) in &auto_reuse {
            eprintln!(
                "[cloud] ✓ provision_resources 自动复用兼容实例 {} · {}（状态 {}，{} · ¥{:.3}/h）",
                provider,
                instance.id,
                instance.state,
                instance.spec.gpu.model,
                instance
                    .price
                    .as_ref()
                    .map(|p| p.per_hour_cny)
                    .or_else(|| {
                        let key = mangosteen_core::policy::normalize_gpu_model(&instance.spec.gpu.model);
                        price_by_gpu
                            .iter()
                            .find(|(gpu, _)| {
                                let g = mangosteen_core::policy::normalize_gpu_model(gpu);
                                g.contains(&key) || key.contains(&g)
                            })
                            .map(|(_, p)| *p)
                    })
                    .unwrap_or(0.0)
            );
        }
        let auto_reused = !auto_reuse.is_empty();
        let reusable_candidates: Vec<(String, Instance)> = if !auto_reuse.is_empty() {
            auto_reuse
        } else if let Some(requested_gpu) = requested_gpu_owned.as_deref().filter(|s| !s.is_empty())
        {
            self.find_reusable_instance(requested_gpu, plan.requested_image_id.as_deref())?
                .into_iter()
                .collect()
        } else {
            Vec::new()
        };
        'reuse: for (provider, mut instance) in reusable_candidates {
            if !auto_reused {
                eprintln!(
                    "[cloud] ✓ provision_resources 复用 GPU 型号匹配实例 {} · {}（状态 {}）",
                    provider, instance.id, instance.state
                );
            }
                let driver = self.registry.get(&provider)?;
                // ## 状态滞后防御：list() 的状态可能是厂商缓存
                //
                // 上次部署失败回滚关机后，厂商 describe_instances 可能仍返回
                // 滞后的 Running——按它判断 is_serving 会**跳过开机**，后续
                // SSH 探测直接 Operation timed out（实测 uhost-1xg7sng57lst）。
                // 复用前必须用单实例 describe 刷新实时状态。
                if let Ok(fresh) = driver.describe(&instance.id) {
                    if fresh.state != instance.state {
                        eprintln!(
                            "[cloud] ⚠ 实例 {} 状态已刷新：{} → {}（厂商状态滞后）",
                            instance.id, instance.state, fresh.state
                        );
                        instance = fresh;
                    }
                }
                // ## 直接开机 + 秒级探活兜底（与 reuse_instance_id 分支一致）
                eprintln!(
                    "[cloud] 实例 {} 开始启动，当前状态：{}",
                    instance.id, instance.state
                );
                // start 结果必须处理（历史 bug：let _ 丢弃 + 无条件打印
                // 「启动指令已发送」误导排查）：成功则把 Starting 状态赋回
                // instance，wait_until_running 首轮直接进轮询，不再重复
                // start（重复 start 会让 API 调用翻倍，撞厂商 226619 限频，
                // 把「启动中」误判成「部署失败」）；失败则保留原状态，
                // 由 wait_until_running 的重试分支在限频恢复后接管。
                match driver.start(&instance.id) {
                    Ok(fresh) => {
                        instance = fresh;
                        eprintln!("[cloud] ✓ 实例 {} 启动指令已发送", instance.id);
                    }
                    Err(e) => {
                        // 账户类错误快速失败（同 reuse 分支）：重试 600s 必然再失败。
                        // 库存类错误（226604）在自动复用场景不终止部署：存量停机
                        // 实例可能已无库存可开机（实测 uhost-1ze11p7puexv），此时
                        // 应回落新建流程选当前有库存的最便宜规格；显式
                        // --reuse-instance 仍按用户意图快速失败。
                        if let MnError::Provider { code, .. } = &e {
                            if auto_reused
                                && vendor_code_is(code, &[vendor_codes::RESOURCE_NOT_ENOUGH])
                            {
                                eprintln!(
                                    "[cloud] ⚠ 自动复用实例 {} 无库存可开机（{}），回落新建最便宜可用规格",
                                    instance.id, code
                                );
                                continue 'reuse;
                            }
                            let non_retryable = vendor_code_is(
                                code,
                                &[
                                    vendor_codes::ARREARS,
                                    vendor_codes::EXPIRED,
                                    vendor_codes::RESOURCE_NOT_ENOUGH,
                                    vendor_codes::NOT_VERIFIED,
                                    vendor_codes::UNPAID_ORDER,
                                ],
                            );
                            if non_retryable {
                                return Err(MnError::Provider {
                                    provider: instance.provider.clone(),
                                    code: code.clone(),
                                    message: format!(
                                        "实例 {} 启动失败（{}，重试无效）：{}。请处理账户/库存问题后重试。",
                                        instance.id, code, e
                                    ),
                                });
                            }
                        }
                        eprintln!("[cloud] ⚠ 实例 {} 启动指令失败：{e}", instance.id);
                    }
                }
                self.wait_until_running(driver, &mut instance, Some(plan.engine_port), 8)?;
                eprintln!("[cloud] ✓ 实例 {} 已进入 Running 状态", instance.id);
                // ## 优化：用探活循环替代固定 sleep(5)
                //
                // 容器节点开机后 sshd 就绪时间不固定（5~30s）。固定 sleep(5)
                // 是盲等：就绪快的白等 5 秒，就绪慢的 5 秒又不够。
                // 改为「探活成功或到达上限」的短轮询：就绪即走，最坏也不比
                // 原来慢（上限 20s，仍给密码重置留足生效窗口）。
                // 热启动已加固实例（deploy 密钥就绪）无需此盲等：密码重置
                // 会被 restore_login_credential 幂等短路，直接进 SSH 验活。
                if deploy_key_target(&instance).is_none() {
                    let host = instance.network.ssh_host.clone();
                    if let Some(h) = host {
                        let probe = mangosteen_platform::remote::SshTarget {
                            host: h,
                            port: instance.network.ssh_port.unwrap_or(22),
                            user: "root".to_string(),
                            password: None, // 探活与凭据无关：TCP 通即算就绪
                            privilege_password: None,
                            identity_file: None,
                        };
                        let deadline =
                            std::time::Instant::now() + std::time::Duration::from_secs(20);
                        loop {
                            let ok =
                                mangosteen_platform::remote::ssh_probe(&probe, 5).unwrap_or(false);
                            if ok || std::time::Instant::now() >= deadline {
                                break;
                            }
                            std::thread::sleep(std::time::Duration::from_secs(2));
                        }
                    }
                }
                eprintln!("[cloud] ✓ 实例 {} sshd 探活完成，开始重置密码", instance.id);
                force_reboot_if_unreachable(driver, &mut instance, &self.config)?;
                eprintln!("[cloud] ✓ 实例 {} 强制重启检查完成", instance.id);
                restore_login_credential(driver, &mut instance, &self.config);
                // 先把本机公钥装进节点，隧道才走密钥认证（密码 askpass 极易失手）
                // 引擎感知（2026-11-26 修复）：传 engine 使 Strata 等
                // supports_model_path=false 的引擎跳过 llama-server 预下载。
                let ssh = ensure_key_target_with_engine(
                    &instance,
                    &self.config,
                    Some(plan.engine.engine),
                )?;
                eprintln!(
                    "[cloud] ✓ 实例 {} SSH 连接已就绪（{}）",
                    instance.id,
                    ssh_auth_mode_label(&ssh)
                );
                // 冷启动兜底：实例真在开机途中时 sshd 可能还没就绪，
                // 90s 窗口跨过去（此时机器可达，探活已通过，只是慢）。
                mangosteen_platform::remote::confirm_remote_reachable(&ssh)?;
                eprintln!("[cloud] ✓ 实例 {} 远端探活成功，隧道可建立", instance.id);
                // 隧道不在此建立：统一由 commit_cloud 的 ensure_tunnel_to
                // 在引擎启动后建立，端口以台账为准只分配一次。
                return Ok(ProvisionedResources {
                    instance: Some(instance),
                    ssh,
                    workdir: self.config.remote_workdir.trim_end_matches('/').to_string(),
                    local_port,
                });
        }
        if let Some(requested_gpu) = requested_gpu_owned.as_deref().filter(|s| !s.is_empty()) {
            eprintln!(
                "[cloud] provision_resources 未找到 GPU 型号 `{requested_gpu}` 的匹配实例，进入创建流程"
            );
        }

        let (_best, ranked, all) = match pick_result {
            Some(r) => r,
            None => self.pick(constraints)?,
        };
        // 用户点名了 GPU 型号，但该型号全部规格都被上下文资源门槛拒绝时，
        // 主动报错返回，不进入创建流程；报错里给出具体缺口与可重新选择的最小规格。
        reject_incompatible_gpu(
            requested_gpu_owned.as_deref(),
            constraints,
            plan.engine.context_size,
            &all,
            &ranked,
        )?;
        // 用户指定了 GPU 型号时（CLI `--gpu-model 3080Ti` / UI 选定卡型）：
        // **只在该型号的规格里创建**，且不受库存字段影响——优云的库存查询
        // 是模拟调度（对能开出来的机器也返回 false），「先过滤库存再创建」
        // 会把明明能开的型号直接判死。正确顺序：型号匹配 → 按价格顺序真开。
        //
        // 型号匹配大小写/空格不敏感：`3080Ti` 命中 `3080Ti/1x12c/32g`，
        // `RTX4090` / `RTX 4090` 均命中平台规格名 `RTX 4090`。
        let wanted_gpu = requested_gpu_owned
            .as_deref()
            .map(normalize_gpu_match_key)
            .filter(|s| !s.is_empty());
        let mut ordered: Vec<CreateCandidate> = ranked
            .iter()
            .filter(|c| {
                wanted_gpu
                    .as_deref()
                    .map(|w| normalize_gpu_match_key(&c.gpu_model).contains(w))
                    .unwrap_or(true)
            })
            .map(|c| CreateCandidate {
                provider: c.provider.clone(),
                spec_id: c.spec_id.clone(),
                region: c.region.clone(),
                price: c.price_per_hour,
            })
            .collect();
        // 指定了型号却没有任何匹配规格：明确报错，而不是退回全量候选——
        // 退回会创建一台用户没选过的卡型（实测 3080Ti 无货时默默开出 P40），
        // 违背「用户选了什么就用什么」的原则。
        if let Some(w) = wanted_gpu.as_deref() {
            if ordered.is_empty() {
                return Err(MnError::NoViableCandidate {
                    reason: format!(
                        "当前云厂商没有 GPU 型号匹配 `{w}` 的可用规格，请换其它型号或稍后重试"
                    ),
                });
            }
        }
        prefer_requested_spec(&mut ordered, plan.requested_spec_id.as_deref());

        let (provider, mut instance) = self.create_first_running_with_options(
            &ordered,
            Some(&plan.engine_port.to_string()),
            Some(plan.engine_port),
            plan.requested_image_id.as_deref(),
            plan.requested_disk_size_gb,
        )?;
        let driver = self.registry.get(&provider)?;
        eprintln!(
            "[cloud] ✓ 实例 {} 已创建并启动，提供商：{}，实例状态：{}",
            instance.id, provider, instance.state
        );

        // 新创建实例启动后立即重置密码为固定值
        restore_login_credential(driver, &mut instance, &self.config);

        let result = (|| -> MnResult<ProvisionedResources> {
            // 确认实例 Running 后立刻安装公钥：后续下载、启动、隧道全部走密钥，
            // 不再依赖密码 askpass（它对时序极敏感，是本模块最脆的一环）。
            // 引擎感知（2026-11-26 修复）：传 engine 使 Strata 等
            // supports_model_path=false 的引擎跳过 llama-server 预下载。
            let ssh =
                ensure_key_target_with_engine(&instance, &self.config, Some(plan.engine.engine))?;
            eprintln!(
                "[cloud] ✓ 实例 {} SSH 连接已就绪（{}）",
                instance.id,
                ssh_auth_mode_label(&ssh)
            );
            // ## 新建实例必须等厂商 SSH 网关转发就绪（与复用分支同一兜底）
            //
            // 新购实例刚开机时，厂商 SSH 入口的端口转发映射可能需要
            // 30s 以上才稳定——期间 TCP 能连上但握手即被远端关闭
            // （Connection closed by remote host）。密码验证那次往返
            // 恰好挤过窗口不代表转发已稳定，直接建隧道仍会撞墙并触发
            // 整个部署回滚（实测 dep-1a1c097da8f000：新实例建隧道失败，
            // 实例被自动关机）。confirm_remote_reachable 以 90s 窗口
            // 反复 ssh_exec，跨过冷启动期。
            mangosteen_platform::remote::confirm_remote_reachable(&ssh)?;
            eprintln!("[cloud] ✓ 实例 {} 远端探活成功，隧道可建立", instance.id);
            // 隧道不在此建立：统一由 commit_cloud 的 ensure_tunnel_to
            // 在引擎启动后建立，端口以台账为准只分配一次。
            Ok(ProvisionedResources {
                instance: Some(instance.clone()),
                ssh,
                workdir: self.config.remote_workdir.trim_end_matches('/').to_string(),
                local_port,
            })
        })();

        match result {
            Ok(r) => Ok(r),
            Err(e) => {
                let cleanup = stop_with_retry(driver, &instance.id);
                Err(augment_with_cleanup(e, &instance, cleanup))
            }
        }
    }

    pub fn configure_ssh_access(
        &self,
        instance: &Instance,
    ) -> MnResult<mangosteen_platform::remote::SshTarget> {
        vendor_password_target(instance, &self.config)
    }
    pub fn establish_tunnel_to(
        &self,
        ssh: &mangosteen_platform::remote::SshTarget,
        remote_port: u16,
    ) -> MnResult<u16> {
        let spec = tunnel_spec_for(ssh, remote_port, true, Some(remote_port));
        Ok(self
            .tunnels()
            .establish(&spec, self.config.tunnel_timeout)?
            .local_port)
    }

    /// 在远端引擎启动后确认隧道仍然可用。
    ///
    /// 节点配置阶段允许远端端口尚未监听，因此当时建立的隧道可能在
    /// SSH 转发通道真正打开前退出。启动模型阶段必须使用严格模式重新
    /// 建立/复用隧道，确保远端端口确实已经转发，而不是继续使用旧的
    /// `local_port` 假设。
    /// `local_port` 是台账里的本地端口（0 表示未分配）。非 0 时隧道必须
    /// 建在这个端口上：端口由台账分配并全局唯一，启动阶段不能重新分配，
    /// 否则部署期间端口会从台账值漂移到隧道管理器的空闲端口
    /// （实测：provisioning 显示 11438，ready 后变成 11435）。
    pub fn ensure_tunnel_to(
        &self,
        ssh: &mangosteen_platform::remote::SshTarget,
        remote_port: u16,
        local_port: u16,
    ) -> MnResult<u16> {
        // 本地端口不能跟随 remote_port（多模型同节点时必然撞车）：
        // 以台账端口为准；台账未分配（0）时才让 TunnelManager 挑空闲端口。
        // 调用方（commit_cloud）随后会把真实值回写台账。
        let spec = tunnel_spec_for(ssh, remote_port, false, Some(local_port));
        // 严格模式前主动关闭同一目标的旧隧道。旧隧道可能是配置阶段
        // 用 allow_unready_remote 建立的惰性转发：SSH 进程还活着，但
        // 远端端口并未真正转发，继续复用会表现为本地 connection refused。
        let _ = self.tunnels().close(&spec);
        Ok(self
            .tunnels()
            .establish(&spec, self.config.tunnel_timeout)?
            .local_port)
    }
}

/// GPU 型号匹配键：忽略大小写、空白、`-` 与 `_`，兼容
/// `RTX4090` / `RTX 4090` / `rtx-4090` 等用户与平台写法。
fn normalize_gpu_match_key(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-' && *c != '_')
        .collect()
}

/// 所选 GPU 不满足上下文所需资源门槛时，主动报错并返回可重新选择的可行规格。
///
/// 触发条件：用户显式点名 `--gpu-model`（或 UI 选定卡型），平台上确实有该型号规格，
/// 但全部被 `constraints`（显存/内存/磁盘/引擎黑名单/价格上限）拒绝。
/// 此时**不创建任何云资源**，报错给出：
/// 1. 具体缺口（例如「显存需 ≥24.0 GiB，该型号最大 12.0 GiB」）；
/// 2. 按价格升序去重的最多 3 个可行规格，供用户重新选择；
/// 3. 带 `--gpu-model <推荐型号>` 的重试命令。
///
/// 自动选卡（`requested_gpu = None`）或所选型号本身不存在时返回 `Ok(())`，
/// 分别由 `pick` 与「没有匹配型号」分支负责报错。
fn reject_incompatible_gpu(
    requested_gpu: Option<&str>,
    constraints: &SelectionConstraints,
    context_size: u32,
    all: &[(String, AvailableSpec)],
    ranked: &[ScoredCandidate],
) -> MnResult<()> {
    let Some(want) = requested_gpu
        .map(normalize_gpu_match_key)
        .filter(|s| !s.is_empty())
    else {
        return Ok(());
    };
    let matched: Vec<&AvailableSpec> = all
        .iter()
        .filter(|(_, c)| normalize_gpu_match_key(&c.spec.gpu.model).contains(&want))
        .map(|(_, c)| c)
        .collect();
    if matched.is_empty() {
        return Ok(());
    }
    // 该型号有满足全部硬约束的规格 → 允许继续创建
    if ranked
        .iter()
        .any(|c| normalize_gpu_match_key(&c.gpu_model).contains(&want))
    {
        return Ok(());
    }

    let gib = (1u64 << 30) as f64;
    let best = matched
        .iter()
        .max_by_key(|c| {
            (
                c.spec.gpu.total_vram_bytes(),
                c.spec.memory_bytes,
                c.spec.disk_bytes,
            )
        })
        .expect("matched 非空");
    let mut gaps = Vec::new();
    if best.spec.gpu.total_vram_bytes() < constraints.min_vram_bytes {
        gaps.push(format!(
            "显存不足（需 ≥{:.1} GiB，该型号最大 {:.1} GiB）",
            constraints.min_vram_bytes as f64 / gib,
            best.spec.gpu.total_vram_bytes() as f64 / gib
        ));
    }
    if best.spec.memory_bytes < constraints.min_memory_bytes {
        gaps.push(format!(
            "内存不足（需 ≥{:.1} GiB，该型号最大 {:.1} GiB）",
            constraints.min_memory_bytes as f64 / gib,
            best.spec.memory_bytes as f64 / gib
        ));
    }
    if best.spec.disk_bytes < constraints.min_disk_bytes {
        gaps.push(format!(
            "磁盘不足（需 ≥{:.1} GiB，该型号最大 {:.1} GiB）",
            constraints.min_disk_bytes as f64 / gib,
            best.spec.disk_bytes as f64 / gib
        ));
    }
    let gpu_norm = normalize_gpu_match_key(&best.spec.gpu.model).to_ascii_uppercase();
    if constraints
        .excluded_gpu_models
        .iter()
        .any(|x| normalize_gpu_match_key(x).to_ascii_uppercase() == gpu_norm)
    {
        gaps.push("该推理引擎不支持此 GPU 型号（已列入黑名单）".to_string());
    }
    if let Some(max) = constraints.max_price_per_hour {
        if best.price.per_hour_cny > max {
            gaps.push(format!(
                "时价 ¥{:.3}/h 超出 --max-price ¥{:.2}/h",
                best.price.per_hour_cny, max
            ));
        }
    }
    if gaps.is_empty() {
        gaps.push("不满足当前节点约束".to_string());
    }

    let mut reason = format!(
        "GPU 型号 `{}` 无法承载上下文 {context_size} tokens 的资源要求，已主动拒绝创建节点：{}。",
        requested_gpu.unwrap_or_default(),
        gaps.join("；")
    );

    // 可行规格按价格升序去重（同型号只保留最便宜的一条），最多给 3 条建议
    let mut suggestions: Vec<&ScoredCandidate> = Vec::new();
    for c in ranked.iter().filter(|c| c.price_per_hour > 0.0) {
        if suggestions.iter().any(|s| s.gpu_model == c.gpu_model) {
            continue;
        }
        suggestions.push(c);
        if suggestions.len() == 3 {
            break;
        }
    }
    if suggestions.is_empty() {
        reason.push_str(
            " 当前约束下没有可行规格，请放宽 --max-price 或降低上下文要求后重新选择。",
        );
    } else {
        reason.push_str(" 请重新选择支持该上下文的 GPU 规格：");
        for c in &suggestions {
            reason.push_str(&format!(
                "\n  - {}（{} / {}）：显存 {:.1} GiB、内存 {:.1} GiB、¥{:.3}/h",
                c.gpu_model,
                c.spec_id,
                c.region,
                c.vram_bytes as f64 / gib,
                c.memory_bytes.unwrap_or(0) as f64 / gib,
                c.price_per_hour
            ));
        }
        reason.push_str(&format!(
            "\n 重新部署：mangosteen deploy <模型> --gpu-model {}",
            suggestions[0].gpu_model
        ));
    }
    Err(MnError::NoViableCandidate { reason })
}

#[cfg(test)]
mod gpu_match_tests {
    use super::normalize_gpu_match_key;

    #[test]
    fn gpu_match_ignores_spaces_and_case() {
        let spec = normalize_gpu_match_key("RTX 4090");
        assert!(spec.contains(&normalize_gpu_match_key("RTX4090")));
        assert!(spec.contains(&normalize_gpu_match_key("rtx 4090")));
        assert!(spec.contains(&normalize_gpu_match_key("4090")));
        assert!(!spec.contains(&normalize_gpu_match_key("RTX3090")));
        assert!(normalize_gpu_match_key("RTX 3090")
            .contains(&normalize_gpu_match_key("RTX3090")));
    }
}

#[cfg(test)]
mod gpu_context_guard_tests {
    use super::reject_incompatible_gpu;
    use mangosteen_core::cloud::{AvailableSpec, InstanceSpec, PriceQuote};
    use mangosteen_core::policy::{ScoredCandidate, SelectionConstraints};
    use mangosteen_core::MnError;

    const GIB: u64 = 1 << 30;

    fn spec(gpu: &str, spec_id: &str, vram_gib: u64, mem_gib: u64, price: f64) -> AvailableSpec {
        AvailableSpec {
            spec_id: spec_id.to_string(),
            spec: InstanceSpec {
                cpu_cores: 12,
                memory_bytes: mem_gib * GIB,
                disk_bytes: 100 * GIB,
                gpu: mangosteen_core::cloud::GpuSpec {
                    model: gpu.to_string(),
                    count: 1,
                    vram_bytes: vram_gib * GIB,
                },
                image: String::new(),
            },
            price: PriceQuote {
                per_hour_cny: price,
                billing_granularity_secs: 0,
                spot_release_allowed: false,
                note: None,
            },
            region: "cn-wlcb".to_string(),
            stock: Some(1),
            extra: Default::default(),
        }
    }

    fn scored(c: &AvailableSpec) -> ScoredCandidate {
        ScoredCandidate {
            provider: "compshare".to_string(),
            spec_id: c.spec_id.clone(),
            gpu_model: c.spec.gpu.model.clone(),
            region: c.region.clone(),
            price_per_hour: c.price.per_hour_cny,
            latency_ms: None,
            vram_bytes: c.spec.gpu.total_vram_bytes(),
            score_price: 0.0,
            score_latency: 0.0,
            score_availability: 0.0,
            score_hardware: 0.0,
            score_total: 0.0,
            tier: None,
            memory_bytes: Some(c.spec.memory_bytes),
            cpu_cores: Some(c.spec.cpu_cores),
            disk_bytes: Some(c.spec.disk_bytes),
        }
    }

    fn constraints() -> SelectionConstraints {
        SelectionConstraints {
            min_vram_bytes: 24 * GIB,
            min_memory_bytes: 40 * GIB,
            min_disk_bytes: 80 * GIB,
            ..SelectionConstraints::default()
        }
    }

    #[test]
    fn offending_gpu_reports_gaps_and_suggestions() {
        let all = vec![
            ("compshare".into(), spec("RTX 3080TI", "3080Ti/1x12c/32g", 12, 32, 0.7)),
            ("compshare".into(), spec("RTX 3090", "3090/1x16c/64g", 24, 64, 1.13)),
            ("compshare".into(), spec("V100S", "V100S/1x10c/64g", 32, 64, 1.34)),
        ];
        let cons = constraints();
        let ranked: Vec<ScoredCandidate> = all
            .iter()
            .filter(|(_, c)| cons.admits("compshare", c))
            .map(|(_, c)| scored(c))
            .collect();
        let err = reject_incompatible_gpu(Some("3080TI"), &cons, 65536, &all, &ranked)
            .expect_err("3080Ti 不满足 64K 门槛，必须主动报错");
        let MnError::NoViableCandidate { reason } = err else {
            panic!("应为 NoViableCandidate");
        };
        assert!(reason.contains("65536"), "{reason}");
        assert!(reason.contains("显存不足"), "{reason}");
        assert!(reason.contains("内存不足"), "{reason}");
        assert!(reason.contains("RTX 3090"), "{reason}");
        assert!(reason.contains("¥1.130/h"), "{reason}");
        assert!(reason.contains("--gpu-model RTX 3090"), "{reason}");
        assert!(!reason.contains("RTX 3080TI（"), "{reason}");
    }

    #[test]
    fn satisfying_gpu_is_allowed() {
        let all = vec![
            ("compshare".into(), spec("RTX 3080TI", "3080Ti/1x12c/32g", 12, 32, 0.7)),
            ("compshare".into(), spec("RTX 3090", "3090/1x16c/64g", 24, 64, 1.13)),
        ];
        let cons = constraints();
        let ranked: Vec<ScoredCandidate> = all
            .iter()
            .filter(|(_, c)| cons.admits("compshare", c))
            .map(|(_, c)| scored(c))
            .collect();
        assert!(reject_incompatible_gpu(Some("RTX3090"), &cons, 65536, &all, &ranked).is_ok());
        assert!(reject_incompatible_gpu(None, &cons, 65536, &all, &ranked).is_ok());
    }

    #[test]
    fn unknown_gpu_defers_to_existing_branch() {
        let all = vec![("compshare".into(), spec("RTX 3090", "3090/1x16c/64g", 24, 64, 1.13))];
        let cons = constraints();
        let ranked = vec![scored(&all[0].1)];
        assert!(reject_incompatible_gpu(Some("P40"), &cons, 65536, &all, &ranked).is_ok());
    }
}
