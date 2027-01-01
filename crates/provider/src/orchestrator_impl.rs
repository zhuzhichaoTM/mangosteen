// 拆分自 orchestrator.rs（include! 嵌入，同一模块作用域）。

impl CloudOrchestrator {
    /// 构造。
    pub fn new(
        registry: DriverRegistry,
        selector: NodeSelector,
        tunnels: TunnelManager,
        config: OrchestratorConfig,
    ) -> Self {
        Self {
            registry,
            selector,
            tunnels: std::sync::Mutex::new(tunnels),
            config,
        }
    }

    /// 驱动注册表引用。
    pub fn registry(&self) -> &DriverRegistry {
        &self.registry
    }

    /// 用新的驱动注册表替换当前注册表（设置页热更新厂商密钥后调用）。
    ///
    /// 驱动无状态（每次调用独立发 curl），替换不影响活跃部署；
    /// 隧道管理器与节点选择器保持原样。
    pub fn replace_registry(&mut self, registry: DriverRegistry) {
        self.registry = registry;
    }

    /// 取隧道表锁（细粒度内部锁，见字段注释）。
    pub fn tunnels(&self) -> std::sync::MutexGuard<'_, TunnelManager> {
        // 隧道表只是一张「远端端口 → 本地转发」映射，锁中毒后继续用
        // 比让整条部署链路崩掉代价小。
        self.tunnels.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// 收集全部候选规格（跨服务商），并探测延迟。
    ///
    /// 单个服务商失败不影响其它服务商的结果（容错要求）。
    /// 全部失败时返回错误消息汇总，便于排障。
    pub fn collect_candidates(&self) -> MnResult<CandidateSnapshot> {
        let mut candidates = Vec::new();
        let mut latencies = std::collections::HashMap::new();
        let mut failures = Vec::new();

        for (name, driver) in self.registry.iter() {
            // 延迟探测（可选能力）
            if let Some(ms) = driver.probe_latency_ms() {
                latencies.insert(name.to_string(), ms);
            }
            match driver.list_available_specs() {
                Ok(specs) => {
                    for s in specs {
                        candidates.push((name.to_string(), s));
                    }
                }
                Err(e) => failures.push(format!("{name}: {e}")),
            }
        }

        if candidates.is_empty() {
            return Err(if failures.is_empty() {
                MnError::NoViableCandidate {
                    reason: "所有已启用的服务商都没有返回可用规格（检查密钥权限或账户余额）"
                        .to_string(),
                }
            } else {
                MnError::NoViableCandidate {
                    reason: format!("所有服务商查询均失败：{}", failures.join("；")),
                }
            });
        }
        Ok((candidates, latencies))
    }

    /// 列出所有可用规格（跨服务商），不执行排序或创建。
    pub fn collect_all_available_specs(&self) -> MnResult<Vec<(String, AvailableSpec)>> {
        self.collect_candidates().map(|(candidates, _)| candidates)
    }

    /// 按打分排序（不创建资源）。供 CLI 的 `cloud pick` 使用。
    pub fn rank(
        &self,
        candidates: &[(String, AvailableSpec)],
        latencies: &std::collections::HashMap<String, u32>,
        constraints: &SelectionConstraints,
    ) -> Vec<ScoredCandidate> {
        self.selector.rank(candidates, latencies, constraints)
    }

    /// 选出最优候选（不创建资源）。
    ///
    /// 供 `mangosteen cloud pick --explain` 使用，便于用户在花钱前看清决策依据。
    pub fn pick(&self, constraints: &SelectionConstraints) -> MnResult<PickResult> {
        let (candidates, latencies) = self.collect_candidates()?;
        let ranked = self.selector.rank(&candidates, &latencies, constraints);
        let best = ranked
            .first()
            .cloned()
            .ok_or_else(|| MnError::NoViableCandidate {
                reason: format!(
                    "{} 个候选规格均不满足上下文所需资源约束（最低显存 {:.1} GiB、内存 {:.1} GiB、磁盘 {:.1} GiB{}）；请重新选择更大显存的 GPU 或放宽价格上限",
                    candidates.len(),
                    constraints.min_vram_bytes as f64 / (1u64 << 30) as f64,
                    constraints.min_memory_bytes as f64 / (1u64 << 30) as f64,
                    constraints.min_disk_bytes as f64 / (1u64 << 30) as f64,
                    constraints
                        .max_price_per_hour
                        .map(|p| format!("，价格上限 ¥{p:.2}/h"))
                        .unwrap_or_default()
                ),
            })?;
        Ok((best, ranked, candidates))
    }

    /// 只看价格：满足约束的候选按**价格升序**返回（不创建资源）。
    ///
    /// ## 与 [`Self::pick`] 的区别
    ///
    /// `pick` 走 `NodeSelector`，受配置里的 `scheduler.strategy` 与四维权重
    /// 影响——默认 `balanced` 时「综合最优」未必最便宜（延迟/库存分能翻盘，
    /// 实测出现过 ¥2.15/h 的 4090 排在 ¥1.34/h 的 V100S 前面）。
    /// 用户明确说「要最便宜」时不能拿它凑合，所以单开一条纯价格序。
    ///
    /// 约束（显存/内存/磁盘/价格上限/库存）仍然生效。
    pub fn cheapest(
        &self,
        constraints: &SelectionConstraints,
    ) -> MnResult<Vec<(String, AvailableSpec)>> {
        let (candidates, _) = self.collect_candidates()?;
        let ordered = constraints.cheapest_first(&candidates);
        if ordered.is_empty() {
            return Err(MnError::NoViableCandidate {
                reason: format!(
                    "{} 个候选规格均不满足约束（最低显存 {:.1} GiB{}）",
                    candidates.len(),
                    constraints.min_vram_bytes as f64 / (1u64 << 30) as f64,
                    constraints
                        .max_price_per_hour
                        .map(|p| format!("，价格上限 ¥{p:.2}/h"))
                        .unwrap_or_default()
                ),
            });
        }
        Ok(ordered)
    }

    /// 创建一台「当前可用的最低价」实例，直到真的有一台跑起来。
    ///
    /// 返回 `(服务商名, 实例)`。
    ///
    /// ## 「可用」由创建结果定义，不由库存字段定义
    ///
    /// 优云的库存接口是模拟调度（对能开出来的机器也返回 false），AutoDL 的
    /// 库存只覆盖部分机型。所以这里**不拿 `stock` 当准入条件**，而是按价格
    /// 顺序逐个真开：谁先开出来，谁就是「当前可用的最低价」。这比「先过滤
    /// 库存再开」更准——后者会在一批明明能开的机器上直接报「无可用节点」。
    ///
    /// ## 不建立 SSH 隧道、不上传模型
    ///
    /// 这是「先拿到一台机器」的裸创建。要跑推理请走
    /// [`Self::provision`]（它会建隧道、传权重、起引擎）。
    pub fn create_cheapest(
        &self,
        constraints: &SelectionConstraints,
        name: Option<&str>,
    ) -> MnResult<(String, Instance)> {
        let ordered = self.cheapest(constraints)?;
        let cands: Vec<CreateCandidate> = ordered
            .iter()
            .map(|(p, s)| CreateCandidate {
                provider: p.clone(),
                spec_id: s.spec_id.clone(),
                region: s.region.clone(),
                price: s.price.per_hour_cny,
            })
            .collect();
        self.create_first_running(&cands, name, None)
    }
    /// 按给定顺序逐个尝试创建，直到有一台进入 `Running`。
    ///
    /// 返回 `(服务商名, 实例)`。全部失败时返回汇总错误，带上「试过哪些节点、
    /// 各自最后错误」——只回一个最后错误无法区分「全都没货」和「被限流」。
    ///
    /// ## 不变量
    ///
    /// 本函数返回 `Err` 时**不留下任何计费中的实例**：创建成功但启动失败的
    /// 那台会先被销毁（带重试），销毁成功后才换下一个候选；销毁失败则
    /// 立刻返回错误并带上残留实例 ID，绝不继续建下一台（会同时留两台计费）。
    fn create_first_running(
        &self,
        ordered: &[CreateCandidate],
        name: Option<&str>,
        engine_port: Option<u16>,
    ) -> MnResult<(String, Instance)> {
        self.create_first_running_with_image(ordered, name, engine_port, None)
    }

    /// [`Self::create_first_running`] 的镜像覆写版（2026-12-07）。
    ///
    /// `requested_image_id` 来自部署计划（模板 `image_id:` / CLI `--image`），
    /// 经 `ProviderDriver::create_with_image` 传给驱动：vLLM FP8 模板声明
    /// 专属镜像，必须用它创建实例。`None` = 行为与 `create_first_running`
    /// 完全一致（走驱动默认镜像链）。
    fn create_first_running_with_image(
        &self,
        ordered: &[CreateCandidate],
        name: Option<&str>,
        engine_port: Option<u16>,
        requested_image_id: Option<&str>,
    ) -> MnResult<(String, Instance)> {
        self.create_first_running_with_options(ordered, name, engine_port, requested_image_id, None)
    }

    /// 镜像 + 系统盘容量覆写版：盘容由模板 `resource_disk_bytes` 统一推导，
    /// `None` 时沿用驱动默认盘容。
    fn create_first_running_with_options(
        &self,
        ordered: &[CreateCandidate],
        name: Option<&str>,
        engine_port: Option<u16>,
        requested_image_id: Option<&str>,
        requested_disk_size_gb: Option<u32>,
    ) -> MnResult<(String, Instance)> {
        let mut last_err: Option<MnError> = None;
        let mut tried: Vec<String> = Vec::new();

        for cand in ordered {
            let driver = self.registry.get(&cand.provider)?;
            let label = cand.label();
            tried.push(label.clone());

            let mut instance =
                match driver.create_with_options(
                    &cand.spec_id,
                    name,
                    requested_image_id,
                    requested_disk_size_gb,
                    Some(&cand.region),
                ) {
                    Ok(i) => {
                        eprintln!("[cloud] ✓ 已创建 {label} → {}", i.id);
                        i
                    }
                    Err(e) => {
                        eprintln!("[cloud] ✗ {label}：{e}");
                        if is_retryable_create_error(&e) {
                            // 该规格没货 → 换下一个（这就是「最便宜优先」的落地方式）
                            last_err = Some(e);
                            continue;
                        }
                        return Err(e);
                    }
                };

            match self.wait_until_running(driver, &mut instance, engine_port, 30) {
                Ok(()) => {}
                Err(e) => {
                    eprintln!("[cloud] ✗ {} 启动失败：{e}", instance.id);
                    // 回滚：关闭实例但不删除，保留实例和磁盘供后续复用。
                    let cleanup = stop_with_retry(driver, &instance.id);
                    // 实例自己起不来（Failed / 启动超时）是**该节点**的问题，
                    // 换个节点可能就好了。只有在清理干净之后才换——清理没成功
                    // 就继续建下一台，会同时留两台机器计费。
                    if cleanup.is_ok() && is_retryable_instance_failure(&e) {
                        last_err = Some(e);
                        continue;
                    }
                    return Err(augment_with_cleanup(e, &instance, cleanup));
                }
            }

            return Ok((cand.provider.clone(), instance));
        }

        // 全部候选都没开出来
        Err(MnError::NoViableCandidate {
            reason: format!(
                "按价格顺序尝试了 {} 个候选，均无法创建实例（{}）。\
                 最后错误：{}",
                tried.len(),
                tried.join("、"),
                last_err
                    .map(|e| e.to_string())
                    .unwrap_or_else(|| "未知".to_string())
            ),
        })
    }

    /// 轮询实例直到 Running。必要时调用 start。
    ///
    /// `engine_port` 只用于超时错误里的提示（`None` 表示这次创建没有绑定
    /// 推理端口，例如「只开一台机器」的裸创建）。
    /// `poll_secs` 为描述轮询粒度：新实例/批量创建用 30s 防 226619 限频；
    /// 复用单台已知停机实例用 8s（仅查这一台，省 15–22s 开机等待）。
    fn wait_until_running(
        &self,
        driver: &dyn mangosteen_core::cloud::ProviderDriver,
        instance: &mut Instance,
        engine_port: Option<u16>,
        poll_secs: u64,
    ) -> MnResult<()> {
        let deadline = Instant::now() + self.config.start_timeout;
        let mut started = false;

        // describe/start 的响应不含密码字段（厂商不回传），直接覆盖会把
        // 创建时设置的登录密码冲掉——后续「用密码装公钥」就没凭证了。
        // 这里记住原密码，刷新后补回（仅当新值没带密码时）。
        let login_password = instance.network.ssh_password.clone();

        loop {
            match instance.state {
                InstanceState::Running => return Ok(()),
                InstanceState::Failed => {
                    return Err(MnError::Provider {
                        provider: instance.provider.clone(),
                        code: "instance_failed".to_string(),
                        message: format!("实例 {} 进入 Failed 状态", instance.id),
                    })
                }
                InstanceState::Destroyed => {
                    return Err(MnError::Provider {
                        provider: instance.provider.clone(),
                        code: "instance_destroyed".to_string(),
                        message: format!("实例 {} 已被销毁", instance.id),
                    })
                }
                InstanceState::Created | InstanceState::Stopped if !started => {
                    // 创建后处于关机态 → 主动启动。start 失败不立即抛错
                    // （多为厂商限频 226619 瞬时拒绝）：等 30s 后下一轮
                    // 循环重试，deadline 兜底。历史上这里 `?` 直接抛出，
                    // 一次限频就报废整个部署。
                    match driver.start(&instance.id) {
                        Ok(fresh) => {
                            *instance = fresh;
                        }
                        Err(e) => {
                            // 账户类错误（欠费/未实名/鉴权失败/参数非法/已过期）
                            // 重试必然再失败——直接快速失败并告诉用户去处理，
                            // 不浪费 300s 空等后报 start_timeout（掩盖真实原因）。
                            if let MnError::Provider { code, .. } = &e {
                                let non_retryable = vendor_code_is(
                                    code,
                                    &[
                                        vendor_codes::ARREARS,
                                        vendor_codes::EXPIRED,
                                        vendor_codes::NOT_VERIFIED,
                                        vendor_codes::UNPAID_ORDER,
                                    ],
                                );
                                if non_retryable {
                                    return Err(MnError::Provider {
                                        provider: instance.provider.clone(),
                                        code: code.clone(),
                                        message: format!(
                                            "实例 {} 启动失败（账户类问题，重试无效）：{}。\
                                             请到优云智算控制台结清未支付订单/欠费后重试。",
                                            instance.id, e
                                        ),
                                    });
                                }
                            }
                            eprintln!(
                                "[cloud] ⚠ 实例 {} 启动指令失败（{}），{}s 后重试",
                                instance.id,
                                e,
                                poll_secs.max(2)
                            );
                        }
                    }
                    started = true;
                    if instance.network.ssh_password.is_none() {
                        instance.network.ssh_password = login_password.clone();
                    }
                }
                _ => {}
            }

            if Instant::now() >= deadline {
                let port_hint = engine_port
                    .map(|p| format!("目标端口 {p}"))
                    .unwrap_or_else(|| "本次创建未绑定推理端口".to_string());
                return Err(MnError::Provider {
                    provider: instance.provider.clone(),
                    code: "start_timeout".to_string(),
                    message: format!(
                        "实例 {} 在 {}s 内未进入 Running（当前 {}）。若为镜像首次启动，\
                         可能需要更长的初始化时间，可调大 scheduler.provision_timeout_secs。\
                         {port_hint}",
                        instance.id,
                        self.config.start_timeout.as_secs(),
                        instance.state,
                    ),
                });
            }
            // describe 轮询 30s（2026-11-17 用户裁决）：实例启动 1-2 分钟，
            // 30s 采样只需 2-4 次厂商调用，300s 窗口最多 10 次，避免
            // 226619 接口限频（原 2s 轮询会打 30-60 次，必然触发限频，
            // 把「等待中」误判成「部署失败」）。注意 poll_interval（2s）
            // 仍用于本地 HTTP 探活（wait_http_ready），那是本机 curl，
            // 不经过厂商 API，无需放宽。
            std::thread::sleep(Duration::from_secs(poll_secs.max(2)));
            *instance = driver.describe(&instance.id)?;
            if instance.network.ssh_password.is_none() {
                instance.network.ssh_password = login_password.clone();
            }
        }
    }

    /// 关闭部署：关隧道 + 关闭实例（**绝不删除实例与磁盘**）。
    ///
    /// 返回关闭过程中遇到的错误列表（**不中断**后续清理步骤）。
    ///
    /// ## 为什么不删除
    ///
    /// 产品要求「任何环节失败、卸载都只关闭，不删除实例」：机器上的权重、
    /// 引擎和运行环境是重新部署时最贵的部分（几 GB 下载 + 依赖安装）。
    /// 删除等于把下次部署的成本全部重付一遍。关机已停止 GPU 计费，
    /// 实例与磁盘保留供后续复用。
    pub fn teardown(&self, provider: &str, instance_id: &str) -> Vec<String> {
        let mut errors = Vec::new();

        // 1. 关隧道（失败只记录）
        if let Err(e) = self.tunnels().close_all() {
            errors.push(format!("关闭隧道失败：{e}"));
        }

        // 2. 关闭实例（关键步骤：关机保留，不删除）
        match self.registry.get(provider) {
            Ok(driver) => {
                // 已经是终态（已不存在）就不再操作；其余状态一律尝试关机。
                match driver.describe(instance_id) {
                    Ok(inst) if inst.state == InstanceState::Destroyed => {}
                    Ok(_) => {
                        if let Err(e) = stop_with_retry(driver, instance_id) {
                            errors.push(format!("关闭实例 {instance_id} 失败：{e}"));
                        }
                    }
                    // 查不到实例：可能是记录残留，视为已不存在，不报错也不删除。
                    Err(_) => {}
                }
            }
            Err(e) => errors.push(format!("找不到服务商驱动 {provider}：{e}")),
        }

        errors
    }

    /// **真正销毁**实例（区别于 [`Self::teardown`] 的「关机保留」）。
    ///
    /// `cloud destroy --instance` 的语义就是销毁：实例消失、计费彻底停止。
    /// 此前的实现错拿了 [`Self::teardown`]——只关机不删除，CLI 却输出
    /// 「实例已销毁」，用户以为资源释放了，实际实例一直挂在厂商那里。
    ///
    /// 销毁前的关机由驱动内部保证（Terminate 仅对 Stopped 有效）；厂商
    /// 处于异步任务中（8903）时按 [`stop_with_retry`] 的节奏重试。
    pub fn destroy_instance(&self, provider: &str, instance_id: &str) -> Vec<String> {
        let mut errors = Vec::new();

        // 隧道关了实例就不可达，先清理本地侧资源（失败只记录）
        if let Err(e) = self.tunnels().close_all() {
            errors.push(format!("关闭隧道失败：{e}"));
        }

        match self.registry.get(provider) {
            Ok(driver) => {
                match driver.describe(instance_id) {
                    // 已是终态：幂等成功
                    Ok(inst) if inst.state == InstanceState::Destroyed => {}
                    Ok(_) => {
                        const ATTEMPTS: usize = 6;
                        let mut last: Option<MnError> = None;
                        for i in 0..ATTEMPTS {
                            match driver.destroy(instance_id) {
                                Ok(()) => {
                                    last = None;
                                    break;
                                }
                                Err(e) => {
                                    let text = e.to_string().to_ascii_lowercase();
                                    let transient = text.contains("8903")
                                        || text.contains("in the task")
                                        || text.contains("try again later")
                                        // 226619 接口调用过于频繁（厂商限流）：
                                        // 退避重试可恢复，不应直接判失败。
                                        // 实测 UI 删除 Running 实例时，stop 后的
                                        // describe 轮询撞限流 → 500「删除失败」。
                                        || text.contains("226619")
                                        // 部分限流错误以「too frequent」/
                                        // 「rate limit」文案返回，一并兜底。
                                        || text.contains("too frequent")
                                        || text.contains("rate limit");
                                    last = Some(e);
                                    if !transient || i + 1 == ATTEMPTS {
                                        break;
                                    }
                                    std::thread::sleep(Duration::from_secs(3 + 2 * i as u64));
                                }
                            }
                        }
                        if let Some(e) = last {
                            errors
                                .push(format!("销毁实例 {instance_id} 失败（可能仍在计费）：{e}"));
                        }
                    }
                    // 查不到实例：可能已删除，视为幂等成功
                    Err(_) => {}
                }
            }
            Err(e) => errors.push(format!("找不到服务商驱动 {provider}：{e}")),
        }

        errors
    }

    /// 构造某个实例的 SSH 目标（供「启动/停止服务」用）。
    ///
    /// ## 必须与供给流程用同一套认证策略
    ///
    /// 供给阶段走 [`ensure_key_target`]：密码只用于**第一次**把本机公钥装进
    /// 远端 `authorized_keys`，之后所有连接一律密钥 + `BatchMode=yes`。
    ///
    /// 这个函数曾经自己拼一个「只有密码」的目标（`identity_file: None`），
    /// 于是与供给阶段脱节：实例一旦被回收重建——厂商换机、用户手动重装、
    /// 或被别的实例覆盖了 `authorized_keys`——密码认证就会失效，报
    /// `Permission denied (publickey,password)`。此时启动/停止服务全部失败，
    /// 而远端推理进程可能仍在跑、仍在计费。
    ///
    /// 现在统一复用 [`ensure_key_target`]：它会先尝试安装公钥（幂等，装过
    /// 就直接命中），失败才降级回密码。这样「新建实例」与「复用实例」走的是
    /// 同一条认证路径，不会出现只有一条路径能用的情况。
    /// 查询实例当前状态（编排快速通道用：实例未运行时跳过 SSH 操作）。
    ///
    /// 2026-12-07 provider/engine 职责归位：原 `stop_service*` /
    /// `engine_ports_busy` 方法内嵌的「实例状态快速通道」拆出为独立
    /// 只读方法——编排层先查状态，再决定是否调用 engine 的引擎操作。
    pub fn instance_state(&self, provider: &str, instance_id: &str) -> MnResult<InstanceState> {
        let driver = self.registry.get(provider)?;
        Ok(driver.describe(instance_id)?.state)
    }

    /// 编排配置只读访问（编排层取 `remote_workdir` 等字段）。
    pub fn config(&self) -> &OrchestratorConfig {
        &self.config
    }

    pub fn service_target(
        &self,
        provider: &str,
        instance_id: &str,
    ) -> MnResult<mangosteen_platform::remote::SshTarget> {
        let driver = self.registry.get(provider)?;
        let inst = driver.describe(instance_id)?;
        // P0-1（2026-11-19）：不再覆盖固定密码——restore_login_credential
        // 已设随机密码到 inst.network.ssh_password（内存），沿用之。
        // 优化（2026-11-25 用户裁决）：部署成功后只用 deploy 用户操作。
        // deploy 密钥通道可用时直接返回（不触发 root 引导/幂等补齐的
        // 噪音日志——stop/探活等操作不需要 aria2/TLS 补齐）。
        if let Some(target) = deploy_key_target(&inst) {
            return Ok(target);
        }
        ensure_key_target(&inst, &self.config, None)
    }

    /// 隧道管理器（可变访问，用于关闭全部隧道）。
    pub fn tunnels_mut(&self) -> std::sync::MutexGuard<'_, TunnelManager> {
        self.tunnels()
    }

    /// 实例启动超时。
    pub fn start_timeout(&self) -> Duration {
        self.config.start_timeout
    }

    /// 状态轮询间隔。
    pub fn poll_interval(&self) -> Duration {
        self.config.poll_interval
    }

    /// 为**已存在的**实例重建 SSH 隧道，返回 `[OI]` 兼容 base URL。
    ///
    /// 「停止服务」会把隧道一起关掉（机器都关了，留着只会反复重连），
    /// 所以「启动服务」必须能把它重新建起来。这里复用与供给流程完全相同的
    /// 隧道参数构造，避免两处逻辑漂移。
    ///
    /// **注意**：本地端口必须与 CLI 部署时分配的一致（plan.local_port），
    /// 不能传远端端口（engine_port），否则 UI 重启后会覆盖台账中的 local_port，
    /// 导致部署后的端口信息被篡改。
    pub fn establish_tunnel(
        &self,
        provider: &str,
        instance_id: &str,
        plan: &CloudPlan,
    ) -> MnResult<String> {
        let driver = self.registry.get(provider)?;
        let instance = driver.describe(instance_id)?;
        // 使用台账中已保存的 local_port 作为隧道本地端口，保持与 CLI 部署一致。
        // 如果 local_port 为 0（未分配），则传 Some(0) 让 TunnelManager 在固定范围内分配。
        let spec = self.tunnel_spec_for(&instance, plan, Some(plan.local_port))?;
        // 优先用 heal：隧道已存在且健康时直接复用，断了则原地重建。
        // heal 按 spec（含节点标识 host:port:user:remote_port）定位，
        // 避免不同节点复用同一 remote_port 时拿错 spec。
        let mut local_port = match self.tunnels().heal(&spec, self.config.tunnel_timeout) {
            Ok(status) if status.is_up() => status.local_port(),
            _ => None,
        };
        if local_port.is_none() {
            // 没有记录（首次启动服务）或重建失败：走完整建立流程
            local_port = Some(
                self.tunnels()
                    .establish(&spec, self.config.tunnel_timeout)?
                    .local_port,
            );
        }
        let local_port = local_port.ok_or_else(|| MnError::Network {
            stage: "建立 ssh 隧道".to_string(),
            reason: "隧道建立后仍未获得本地端口".to_string(),
        })?;
        Ok(format!("http://127.0.0.1:{local_port}/v1"))
    }

    /// 由实例信息与方案构造隧道参数（供给与「启动服务」共用）。
    fn tunnel_spec_for(
        &self,
        instance: &Instance,
        plan: &CloudPlan,
        local_port: Option<u16>,
    ) -> MnResult<TunnelSpec> {
        // 与部署路径统一：走 ensure_key_target（幂等装公钥 → 密钥认证）。
        // 历史上这里硬编码 identity_file: None + 密码，导致守护网关重建隧道
        // 只能走 askpass 密码认证，macOS 后台进程策略拦截（Brokered program
        // policy check unavailable）→ 隧道反复断 → 部署突然不可用。
        // 密钥认证无交互/无 askpass，守护进程也能稳定重建。
        // 引擎感知（2026-11-26 修复）：传 engine 使 Strata 等
        // supports_model_path=false 的引擎在引导链跳过 llama-server 预下载。
        let ssh = ensure_key_target_with_engine(instance, &self.config, Some(plan.engine.engine))?;
        Ok(TunnelSpec {
            ssh_host: ssh.host,
            ssh_port: ssh.port,
            ssh_user: ssh.user,
            identity_file: ssh.identity_file,
            forwards: vec![mangosteen_core::net::PortForward::loopback(
                local_port.unwrap_or(0),
                plan.engine_port,
            )],
            control_master: true,
            allow_unready_remote: false,
            password: ssh.password,
        })
    }

    /// 关机实例（停止 GPU 计费，保留磁盘与数据）。
    ///
    /// 与 [`Self::teardown`] 的区别：关机只是把机器停了，实例还在、数据还在，
    /// 按量付费下不再收计算费用（磁盘可能仍计少量）。这是「停止」的正确语义——
    /// 用户想暂停一下，不是想删机器。
    ///
    /// 直接调用厂商 API 关机，不检查 llama-server 进程——关机后进程自然终止。
    pub fn power_off(&self, provider: &str, instance_id: &str) -> MnResult<()> {
        let driver = self.registry.get(provider)?;
        let mut inst = driver.describe(instance_id)?;

        // 如果实例已经是 stopped 状态，直接返回成功
        if inst.state == InstanceState::Stopped {
            return Ok(());
        }

        // 直接调用厂商 API 关机，不检查进程
        driver.stop(instance_id)?;

        // 关机后立即验证实例状态（防止厂商 API 延迟导致状态还是 running）
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            inst = driver.describe(instance_id)?;
            if inst.state == InstanceState::Stopped {
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err(MnError::Network {
                    stage: "关机（停止实例）".to_string(),
                    reason: format!("实例 {instance_id} 关机后状态仍为 running：{}", inst.state),
                });
            }
            std::thread::sleep(Duration::from_millis(500));
        }
    }

    /// 设置云端定时关机（幂等覆盖），返回厂商生效的截止 Unix 秒。
    pub fn schedule_stop(
        &self,
        provider: &str,
        instance_id: &str,
        deadline_unix: i64,
    ) -> MnResult<i64> {
        self.registry
            .get(provider)?
            .schedule_stop(instance_id, deadline_unix)
    }

    /// 取消云端定时关机。
    pub fn cancel_scheduled_stop(&self, provider: &str, instance_id: &str) -> MnResult<()> {
        self.registry
            .get(provider)?
            .cancel_scheduled_stop(instance_id)
    }

    /// 开机实例并等待 Running（**管理动作**：无部署上下文，不绑定引擎端口）。
    ///
    /// 供编排层「云端节点」管理页调用——那里只有 (provider, instance_id)，
    /// 没有 CloudPlan。与 [`Self::power_on`] 的区别只是缺少 plan 参数。
    pub fn power_on_managed(&self, provider: &str, instance_id: &str) -> MnResult<()> {
        let driver = self.registry.get(provider)?;
        let mut instance = driver.describe(instance_id)?;
        if instance.state == InstanceState::Running {
            return Ok(());
        }
        if instance.state == InstanceState::Stopped || instance.state == InstanceState::Created {
            instance = driver.start(instance_id)?;
        }
        self.wait_until_running(driver, &mut instance, None, 8)
    }

    /// 开机实例并等到 Running。
    pub fn power_on(&self, provider: &str, instance_id: &str, plan: &CloudPlan) -> MnResult<()> {
        let driver = self.registry.get(provider)?;
        let mut instance = driver.describe(instance_id)?;
        if instance.state == InstanceState::Running {
            return Ok(());
        }
        if instance.state == InstanceState::Stopped || instance.state == InstanceState::Created {
            instance = driver.start(instance_id)?;
        }
        self.wait_until_running(driver, &mut instance, Some(plan.engine_port), 8)
    }

    /// 按 `(provider, instance_id)` 精确查找用户指定复用的实例。
    ///
    /// `provider` 为空时跨全部驱动查找兜底（实例 ID 跨厂商不保证唯一，
    /// UI 必须成对传回；这里的遍历只为兼容旧调用方）。
    /// 实例不存在（已销毁）时返回明确错误——不能静默改走创建流程，
    /// 否则用户以为在复用旧机器，实际又开了一台新的计费实例。
    fn find_instance_by_id(
        &self,
        provider: Option<&str>,
        instance_id: &str,
    ) -> MnResult<(String, Instance)> {
        if let Some(name) = provider.map(str::trim).filter(|s| !s.is_empty()) {
            let d = self.registry.get(name)?;
            return d
                .describe(instance_id)
                .map(|inst| (name.to_string(), inst))
                .map_err(|e| {
                    MnError::bad_request(format!(
                        "要复用的云实例 {instance_id} 不可用（{name}）：{e}。\
                     实例可能已被销毁，请重新选择 GPU 节点"
                    ))
                });
        }
        for (name, result) in self.list_instances() {
            let Ok(list) = result else { continue };
            if let Some(inst) = list.into_iter().find(|i| i.id == instance_id) {
                return Ok((name, inst));
            }
        }
        Err(MnError::bad_request(format!(
            "未找到要复用的云实例 {instance_id}：实例可能已被销毁，请重新选择 GPU 节点"
        )))
    }

    /// GPU 型号包含匹配用的规范化 key：忽略大小写、空格、下划线与连字符。
    /// CLI `--gpu-model 4090_48G` 与平台型号 `RTX 4090-48G` 必须能互相命中，
    /// 否则已保存的同型号实例会被无视、反复新建并撞上无库存。
    fn gpu_model_match_key(raw: &str) -> String {
        raw.chars()
            .filter(|c| !matches!(c, '_' | '-' | ' '))
            .flat_map(char::to_lowercase)
            .collect()
    }

    /// 查询可复用的同 GPU 型号实例（跨服务商）。
    ///
    /// 只接受能够继续进入 Running 的实例状态：Created、Stopped、Starting
    /// 和 Running。Failed/Destroyed/Stopping/Creating 不作为复用候选，避免
    /// 把处于不可恢复或过渡状态的实例误交给部署流程。
    ///
    /// 查询某个服务商失败不会阻断其它服务商；如果所有查询都失败，返回
    /// `None`，调用方仍可按原有策略创建新实例。
    fn find_reusable_instance(
        &self,
        requested_gpu: &str,
        requested_image: Option<&str>,
    ) -> MnResult<Option<(String, Instance)>> {
        self.find_reusable_instance_filtered(requested_gpu, requested_image, &|_| true)
    }

    /// 带附加兼容性判定的型号复用查找（供自动复用与显式型号复用共用）。
    fn find_reusable_instance_filtered(
        &self,
        requested_gpu: &str,
        requested_image: Option<&str>,
        accept: &dyn Fn(&Instance) -> bool,
    ) -> MnResult<Option<(String, Instance)>> {
        let wanted = mangosteen_core::policy::normalize_gpu_model(requested_gpu);
        if wanted.is_empty() || wanted == "unknown" {
            return Ok(None);
        }
        // ## 匹配语义必须与创建路径一致（实测 dep-1a1c22b5400000）
        //
        // 厂商实例的型号是 "RTX 3080TI"，用户输入 "3080TI"。归一化后
        // `normalize("3080TI")` == "3080TI"（无 RTX 前缀时原样返回），
        // 精确相等永远失败 → 已保留的同型号实例被无视 → 反复新建。
        // 创建路径（型号过滤）用的是 contains，这里必须对齐：
        // 大小写不敏感的包含匹配。
        let wanted_key = Self::gpu_model_match_key(&wanted);
        let instances = self.list_instances_with_retry()?;
        // 模板声明专属系统镜像时（如 ComfyUI 必须使用
        // compshareImage-1t1vuerl80np，默认镜像缺 torch），只复用
        // 镜像一致的实例；否则会误挂到旧镜像机器上导致 V0 门禁失败。
        let want_image = requested_image
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_ascii_lowercase());
        for (provider, list) in instances {
            if let Some(instance) = list.into_iter().find(|instance| {
                let model = mangosteen_core::policy::normalize_gpu_model(&instance.spec.gpu.model);
                let image_ok = want_image
                    .as_deref()
                    .map(|want| instance.spec.image.eq_ignore_ascii_case(want))
                    .unwrap_or(true);
                let gpu_ok = Self::gpu_model_match_key(&model).contains(&wanted_key)
                    && matches!(
                        instance.state,
                        InstanceState::Created
                            | InstanceState::Stopped
                            | InstanceState::Starting
                            | InstanceState::Running
                    );
                if gpu_ok && !image_ok {
                    eprintln!(
                        "[cloud] ⚠ 跳过镜像不匹配实例 {}（当前 {}，要求 {}）",
                        instance.id, instance.spec.image, want_image.as_deref().unwrap_or("")
                    );
                }
                gpu_ok && image_ok && accept(instance)
            }) {
                return Ok(Some((provider, instance)));
            }
        }
        Ok(None)
    }

    /// 自动复用：从账户下所有可复用实例中挑满足部署硬约束的最便宜一台。
    ///
    /// 与型号匹配的差别：普通 `deploy` 并未指定 GPU 型号，此时以
    /// `SelectionConstraints`（已含 64K 上下文推导出的显存下限、GPU 黑名单、
    /// 模板磁盘档位、价格上限）作为兼容性准绳，避免「为省时间复用了跑不动
    /// 的旧卡」。价格未知的实例排在已知价格之后，仅作兜底。
    /// 返回全部兼容的存量实例，按「开机后每小时单价」升序排列。
    ///
    /// 停机实例 `price` 为 None（不计费），排序时用当前规格报价表按 GPU 型号
    /// 推断开机单价，避免把 ¥0.700/h 的 3080TI 排在 ¥0.380/h 的 P40 前面。
    /// 多候选供调用方逐个尝试：若最便宜实例因厂商库存（226604）无法开机，
    /// 继续尝试下一台，而不是直接新建更贵的机器。
    fn find_reusable_instances_by_price(
        &self,
        constraints: &SelectionConstraints,
        requested_image: Option<&str>,
        price_by_gpu: &std::collections::BTreeMap<String, f64>,
    ) -> MnResult<Vec<(String, Instance)>> {
        let want_image = requested_image
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_ascii_lowercase());
        let mut candidates: Vec<(String, Instance)> = self
            .list_instances_with_retry()?
            .into_iter()
            .flat_map(|(provider, list)| {
                list.into_iter()
                    .filter(|inst| {
                        matches!(
                            inst.state,
                            InstanceState::Created
                                | InstanceState::Stopped
                                | InstanceState::Starting
                                | InstanceState::Running
                        ) && want_image.as_deref().map_or(true, |want| {
                            inst.spec.image.eq_ignore_ascii_case(want)
                        }) && instance_admitted_by_constraints(inst, constraints)
                    })
                    .map(move |inst| (provider.clone(), inst))
                    .collect::<Vec<_>>()
            })
            .collect();
        let effective_price = |item: &(String, Instance)| -> Option<f64> {
            item.1
                .price
                .as_ref()
                .map(|p| p.per_hour_cny)
                .or_else(|| {
                    let key = mangosteen_core::policy::normalize_gpu_model(&item.1.spec.gpu.model);
                    price_by_gpu
                        .iter()
                        .find(|(gpu, _)| {
                            let g = mangosteen_core::policy::normalize_gpu_model(gpu);
                            g.contains(&key) || key.contains(&g)
                        })
                        .map(|(_, p)| *p)
                })
        };
        // 按开机后每小时单价升序；无报价的排最后（仍可用，但不应抢在有报价的前面）
        candidates.sort_by(|a, b| {
            effective_price(a)
                .partial_cmp(&effective_price(b))
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.1.id.cmp(&b.1.id))
        });
        Ok(candidates)
    }

    /// 列取全部服务商实例并对限流做退避重试；全失败则报错终止。
    ///
    /// ## 为什么不能静默跳过（实测 dep-1a1c213635a000）
    ///
    /// 厂商限流（[226619] 接口调用过于频繁）时 driver.list() 返回 Err。
    /// 旧实现把失败当成「没有实例」→ 复用查找返回 None → **默默新建一台**
    /// （多花钱），而同一时刻 UI 部署恰好限流间隙通过——表现为「UI 成功
    /// CLI 失败」的假象，实际只是限流时序随机。宁可让用户稍后重试，也
    /// 不能静默多开机器。
    fn list_instances_with_retry(&self) -> MnResult<Vec<(String, Vec<Instance>)>> {
        const LIST_ATTEMPTS: u32 = 3;
        const LIST_WAIT_SECS: u64 = 4;
        let mut all_failed = true;
        let mut last_err = String::new();
        let mut out = Vec::new();
        for (provider, result) in self.list_instances() {
            let instances = match result {
                Ok(v) => {
                    all_failed = false;
                    v
                }
                Err(e) => {
                    last_err = e.to_string();
                    let mut retried = None;
                    for attempt in 1..=LIST_ATTEMPTS {
                        eprintln!(
                            "[cloud] ⚠ 服务商 {provider} 列实例失败（第 {attempt}/{LIST_ATTEMPTS} 次重试）：{last_err}"
                        );
                        std::thread::sleep(std::time::Duration::from_secs(
                            LIST_WAIT_SECS * attempt as u64,
                        ));
                        let again = self
                            .list_instances()
                            .into_iter()
                            .find(|(name, _)| *name == provider)
                            .map(|(_, r)| r);
                        match again {
                            Some(Ok(v)) => {
                                retried = Some(v);
                                break;
                            }
                            Some(Err(e)) => last_err = e.to_string(),
                            None => break,
                        }
                    }
                    match retried {
                        Some(v) => {
                            all_failed = false;
                            v
                        }
                        None => continue,
                    }
                }
            };
            out.push((provider, instances));
        }
        if all_failed {
            return Err(MnError::Network {
                stage: "查找可复用实例".to_string(),
                reason: format!(
                    "列取云端实例失败（含重试），无法确认是否已有可复用的实例。\
                     为避免重复创建实例计费，本次部署终止。\
                     最后错误：{last_err}。请稍后重试"
                ),
            });
        }
        Ok(out)
    }

    /// 列出全部云端实例（跨服务商）。
    pub fn list_instances(&self) -> Vec<(String, MnResult<Vec<Instance>>)> {
        self.registry
            .iter()
            .map(|(name, d)| (name.to_string(), d.list()))
            .collect()
    }

    /// 查询指定实例的实时监控（跨服务商）。
    ///
    /// 返回值语义（与 [`ProviderDriver::instance_metrics`] 一致）：
    ///
    /// * `Ok(Some(m))` — 取到指标（`has_any()` 可能为 `false`，表示暂无数据）；
    /// * `Ok(None)` — 服务商未提供监控能力，或实例不在其返回列表里；
    /// * `Err(..)` — 调用失败（鉴权/网络/厂商错误码）。
    ///
    /// `provider` 为空时按名字遍历全部驱动找第一个能回答的——
    /// 台账里通常记了服务商名，但老记录可能缺失，遍历比直接报错更实用。
    pub fn instance_metrics(
        &self,
        provider: Option<&str>,
        instance_id: &str,
    ) -> MnResult<Option<mangosteen_core::cloud::InstanceMetrics>> {
        // 1. 指明了服务商：直接问它
        if let Some(name) = provider.filter(|n| !n.trim().is_empty()) {
            let d = self.registry.get(name)?;
            return d.instance_metrics(instance_id);
        }

        // 2. 未指明：逐个试，取第一个有结果的。
        //    单个驱动失败不影响其它驱动（容错要求）。
        let mut last_err = None;
        for (_, d) in self.registry.iter() {
            match d.instance_metrics(instance_id) {
                Ok(Some(m)) => return Ok(Some(m)),
                Ok(None) => {}
                Err(e) => last_err = Some(e),
            }
        }
        match last_err {
            Some(e) => Err(e),
            None => Ok(None),
        }
    }
}

/// 从实例信息构造可用的 SSH 目标（必要时先设密码并等 sshd 接受）。
///
/// ## 顺序为什么不能反
///
/// 先设密码再连 ssh：反过来会用一个实例还不知道的密码去认证，ssh 直接
/// `Permission denied`，而错误信息看起来像「网络不通」。厂商已经下发了
/// 密码就不用再设——AutoDL 直接给 `root_password`，再调一次「重置密码」
/// 反而会把密码改成一个我们并不知道的值。
/// deploy 引导用户名（2026-11-17 用户裁决）：mangosteen 所有远端操作
/// 已有实例是否满足当前部署的硬约束（口径对齐 `SelectionConstraints::admits`）。
///
/// 自动复用时不能只看「有台停机机器」：显存/内存/磁盘不足会直接 OOM 或
/// 写不下权重，GPU 黑名单会撞 `no kernel image`，价格超上限会违背用户预算。
/// 实例没有报价时按「未知」放行（与 `AvailableSpec` 缺价时可被选中的历史
/// 行为一致），排序时排在有报价的候选之后。
fn instance_admitted_by_constraints(
    instance: &Instance,
    constraints: &SelectionConstraints,
) -> bool {
    if !constraints.allowed_providers.is_empty()
        && !constraints
            .allowed_providers
            .iter()
            .any(|p| p == &instance.provider)
    {
        return false;
    }
    if !constraints.excluded_gpu_models.is_empty() {
        let gpu = mangosteen_core::policy::normalize_gpu_model(&instance.spec.gpu.model)
            .to_ascii_uppercase();
        if constraints.excluded_gpu_models.iter().any(|x| {
            mangosteen_core::policy::normalize_gpu_model(x).to_ascii_uppercase() == gpu
        }) {
            return false;
        }
    }
    if instance.spec.gpu.total_vram_bytes() < constraints.min_vram_bytes {
        return false;
    }
    if instance.spec.memory_bytes < constraints.min_memory_bytes {
        return false;
    }
    if instance.spec.disk_bytes < constraints.min_disk_bytes {
        return false;
    }
    if let Some(max) = constraints.max_price_per_hour {
        if instance
            .price
            .as_ref()
            .is_some_and(|p| p.per_hour_cny > max)
        {
            return false;
        }
    }
    true
}

/// 一律通过 deploy 用户密钥认证；root 仅在部署引导时用密码登录一次。
const DEPLOY_USER: &str = "deploy";

#[cfg(test)]
mod gpu_reuse_tests {
    use super::{instance_admitted_by_constraints, CloudOrchestrator};
    use mangosteen_core::cloud::{
        GpuSpec, Instance, InstanceSpec, InstanceState, NetworkEndpoint, PriceQuote,
    };
    use mangosteen_core::policy::SelectionConstraints;

    #[test]
    fn gpu_model_match_key_ignores_separator_differences() {
        let key = CloudOrchestrator::gpu_model_match_key;
        assert!(key("RTX 4090-48G").contains(&key("4090_48G")));
        assert!(key("RTX 3080TI").contains(&key("3080TI")));
        assert!(key("RTX 3090").contains(&key("RTX3090")));
    }

    fn sample_instance(gpu: &str, vram_gb: u64, disk_gb: u64, price: f64) -> Instance {
        let gib = 1u64 << 30;
        Instance {
            id: "uhost-test".into(),
            provider: "compshare".into(),
            state: InstanceState::Stopped,
            spec: InstanceSpec {
                gpu: GpuSpec {
                    model: gpu.into(),
                    count: 1,
                    vram_bytes: vram_gb * gib,
                },
                cpu_cores: 8,
                memory_bytes: 32 * gib,
                disk_bytes: disk_gb * gib,
                image: "compshareImage-default".into(),
            },
            network: NetworkEndpoint::default(),
            created_at: 0,
            price: Some(PriceQuote {
                per_hour_cny: price,
                billing_granularity_secs: 3600,
                spot_release_allowed: true,
                note: None,
            }),
            display_name: None,
        }
    }

    #[test]
    fn auto_reuse_constraints_reject_underpowered_blacklisted_or_overbudget_instances() {
        let constraints = SelectionConstraints {
            min_vram_bytes: 24 << 30,
            min_memory_bytes: 16 << 30,
            min_disk_bytes: 139 << 30,
            max_price_per_hour: Some(1.5),
            excluded_gpu_models: vec!["V100S".into()],
            ..SelectionConstraints::default()
        };
        // 满足全部硬约束
        assert!(instance_admitted_by_constraints(
            &sample_instance("RTX 3090", 24, 139, 1.13),
            &constraints
        ));
        // 显存不足（3080TI 12G 跑不了需要 24G 的模型）
        assert!(!instance_admitted_by_constraints(
            &sample_instance("RTX 3080TI", 12, 139, 0.7),
            &constraints
        ));
        // 磁盘不足（模板声明 139G）
        assert!(!instance_admitted_by_constraints(
            &sample_instance("RTX 3090", 24, 100, 1.13),
            &constraints
        ));
        // GPU 黑名单
        assert!(!instance_admitted_by_constraints(
            &sample_instance("V100S", 32, 139, 1.34),
            &constraints
        ));
        // 超价格上限
        assert!(!instance_admitted_by_constraints(
            &sample_instance("RTX 4090", 24, 139, 2.25),
            &constraints
        ));
    }
}
