// 拆分自 orchestrator.rs（include! 嵌入，同一模块作用域）。

/// 为用户自定义节点配置 SSH 免密登录。
///
/// 与云厂商节点不同：这里绝不调用密码重置接口，只使用用户保存的
/// 原始密码完成首次 `ssh-copy-id`，随后切换到本机密钥登录。这样既
/// 保留用户节点密码不变，又让节点配置、模型下载、隧道和启动阶段
/// 统一使用免密 SSH。
pub fn configure_existing_ssh_access(
    target: &mangosteen_platform::remote::SshTarget,
) -> MnResult<mangosteen_platform::remote::SshTarget> {
    if target.password.is_none() {
        // 没给密码但可能已经装过公钥（同机重复部署、用户手动 ssh-copy-id）。
        // 这种情况不该直接拒绝——先试用本机默认密钥。
        if let Some(key) = mangosteen_platform::remote::default_identity_key() {
            let key_target = mangosteen_platform::remote::SshTarget {
                host: target.host.clone(),
                port: target.port,
                user: target.user.clone(),
                password: None,
                privilege_password: target.password.clone(),
                identity_file: Some(key),
            };
            if mangosteen_platform::remote::ssh_exec(&key_target, "true", 10).is_ok() {
                return Ok(key_target);
            }
        }
        return Err(MnError::Network {
            stage: "节点配置环境 / SSH 免密登录".to_string(),
            reason: "自定义节点未提供登录密码，且本机密钥无法直接登录".to_string(),
        });
    }

    let mut last_error = String::new();
    for attempt in 1..=3 {
        match mangosteen_platform::remote::install_ssh_copy_id(target) {
            Ok(identity_file) => {
                let key_target = mangosteen_platform::remote::SshTarget {
                    host: target.host.clone(),
                    port: target.port,
                    user: target.user.clone(),
                    password: None,
                    privilege_password: target.password.clone(),
                    identity_file: Some(identity_file),
                };
                let deadline = Instant::now() + Duration::from_secs(5);
                loop {
                    match mangosteen_platform::remote::ssh_exec(&key_target, "true", 5) {
                        Ok(_) => return Ok(key_target),
                        Err(_e) if Instant::now() < deadline => {
                            std::thread::sleep(Duration::from_millis(250));
                        }
                        Err(e) => {
                            last_error = format!("第 {attempt} 次密钥确认失败：{e}");
                            break;
                        }
                    }
                }
            }
            Err(e) => {
                last_error = format!("第 {attempt} 次 ssh-copy-id 失败：{e}");
            }
        }
        if attempt < 3 {
            std::thread::sleep(Duration::from_secs(1));
        }
    }

    // 密码认证降级（方案1）：公钥安装连续失败时，若用户提供了密码，
    // 退回密码 askpass 认证而不是直接中止部署。askpass 的平台差异
    // （macOS/Linux `/bin/sh` 脚本、Windows `.cmd` 批处理）全部由
    // `mangosteen_platform::ssh::write_askpass` 收敛，三平台行为一致。
    //
    // 为什么这是「能用但脆」的降级路径：ssh 延迟调用 askpass，临时脚本
    // 必须活到认证时刻（见 `Tunnel` 的 askpass 生命周期注释）；密钥才是
    // 主路径。但降级远好于报错——用户至少还能把模型跑起来。
    if target.password.is_some() {
        eprintln!(
            "[cloud] ⚠ 节点 {}:{} 公钥安装失败，降级为密码认证（后续命令走 askpass）：{last_error}",
            target.host, target.port
        );
        // 降级 target 也要带 privilege_password——密码认证场景下
        // password 即提权密码，ssh_exec_with_sudo 的 fallback 链已覆盖。
        let mut t = target.clone();
        if t.privilege_password.is_none() {
            t.privilege_password = t.password.clone();
        }
        return Ok(t);
    }

    Err(MnError::Network {
        stage: "节点配置环境 / SSH 免密登录".to_string(),
        reason: format!("连续 3 次未能确认自定义节点 SSH 公钥登录成功：{last_error}"),
    })
}

/// 节点环境准备（**节点配置**，与推理引擎无关）：探活 → 依赖安装 → 建模型目录。
///
/// ## 职责归位（2026-12-07 用户裁决）
///
/// 原 `engine::node::install_engine` 前半段是纯节点配置：SSH 通道探活、
/// 下载依赖（curl/wget/aria2c/unzip/tar）安装、模型目录创建——这些都是
/// 「把一台裸节点变成可部署节点」的**供给侧**动作，与推理引擎无关，
/// 归 provider；引擎二进制下载与可执行校验留在 engine::node::install_engine。
/// 编排层按序调用两者完成完整节点配置。
///
/// 远端加固（swapoff/core_pattern/tmpfs）已在引导链（root 身份）执行，
/// 这里不重复——deploy 用户无 sysctl/mount 权限。
pub fn prepare_node_environment(
    target: &mangosteen_platform::remote::SshTarget,
    workdir: &str,
) -> MnResult<()> {
    // 动真格之前先确认这条 SSH 通道真的还能执行命令。
    //
    // 节点配置的每一步都是重活：装依赖最长 600s、引擎包约 600MB、
    // 模型动辄十几 GB。如果连接在建隧道之后、到这里之前已经失效
    // （实例刚开机 sshd 还没起、厂商端口转发抖动、宿主机重启），
    // 直接扎进长任务只会得到一个与真实原因无关的报错。
    // 一次 `true` 只花几百毫秒，却能把故障定位到「连不上」，
    // 而不是等到十分钟后误报成下载或解压失败。
    mangosteen_platform::remote::confirm_remote_reachable(target)?;

    // SSH 免密登录确认成功后，先完成依赖安装并逐项验证；依赖不完整时
    // 立即失败，不允许继续下载推理引擎。
    let deps = mangosteen_platform::remote::ensure_node_download_dependencies(target)?;
    eprintln!("[node-config] 远端下载依赖已就绪：{}", deps.trim());

    // 模型目录：模型下载（core::remote_model_download::download_model_node）与引擎启动
    // 的前置目录，属节点供给动作，在此统一创建。
    mangosteen_platform::remote::ssh_exec(target, &format!("mkdir -p {workdir}/models"), 60)?;
    Ok(())
}

/// 为云端实例建立**密钥认证**的 SSH 通道。
///
/// ## 为什么必须走密钥，而不是密码 askpass
///
/// 密码认证只能通过 askpass 协议传给 ssh：写一个临时脚本、靠环境变量
/// `SSH_ASKPASS` 让 ssh 去 exec 它。这条路在真实环境里非常脆：
///
/// * ssh 是**延迟**调用 askpass 的（TCP 握手 + 密钥交换之后），脚本必须
///   活到那一刻。清理逻辑稍早一步，ssh 就报
///   `exec(...): No such file or directory` → `Permission denied` → 退出 255，
///   而 stderr 往往还是空的，完全看不出原因；
/// * Windows 上没有 `/bin/sh`，同一套脚本根本跑不起来；
/// * 每次建隧道都要铺一遍临时文件，并发/端口复用时还会互相踩。
///
/// 所以正确做法是：**密码只用于「第一次把本机公钥装进远端 authorized_keys」**，
/// 复用实例时恢复登录凭证（不限实例状态，函数内去重）。
///
/// ## 为什么需要重置密码
///
/// 进程重启后，创建实例时的原始密码随内存一起丢失；而厂商的 Describe
/// 接口不回传密码（优云实测）。此时唯一的凭证恢复途径就是调用
/// `ResetCompShareInstancePassword` 把密码重置为本进程已知的值。
/// 之后 [`ensure_key_target`] 用该密码完成最后一次公钥安装，随后
/// 一切连接自动切换为免密——用户全程无需手动输入密码。
///
/// 重置登录密码为固定值 "1qaz@WSX"，等待生效后验证可用性。
///
/// 所有云端实例均强制使用固定密码，确保 SSH 认证一致性。
///
/// ## 为什么重置后必须等待再验证
///
/// 厂商的 `ResetCompShareInstancePassword` 是异步操作：API 返回成功
/// 只代表「重置指令已受理」，实例内部的 sshd 需要数秒才能真正加载
/// 新密码（实测 3080Ti 实例上重置后立即验证会 Permission denied，
/// v100S 上则偶尔成功——纯竞态）。重置后立即探测是**伪失败**：
/// 密码本身没问题，只是还没生效。
///
/// ## 为什么验证失败后需要重启节点
///
/// 某些厂商实例在重置密码后，sshd 虽然启动但仍无法通过密码认证，
/// 只有重启实例后新密码才会真正生效（用户反馈：重置密码后直接 SSH
/// 无回应，重启节点后即可正常登录）。因此在验证失败时，会执行
/// 停机 → 开机的重启流程，再次验证密码。
/// **查询**云端实例当前可用的 root 登录密码（只读，不修改任何状态）。
///
/// 返回值语义：
/// - `Some(password)`：厂商 describe 下发的密码仍在 `instance.network.ssh_password`
///   且非空——可直接用于 root 密码登录，无需重置。
/// - `None`：当前没有可用密码——可能是厂商未下发（需走重置流程），
///   或实例已被 sshd 加固为禁用密码认证（此时应改走 deploy 密钥，
///   由 [`deploy_key_target`] 判断，调用方需自行区分）。
///
/// 本函数是 [`restore_login_credential`]「查询获取」段的抽取：只负责
/// 「拿到厂商已下发的密码」，**绝不**调用 `set_password` 重置、
/// 不等待生效、不写 `instance.network.ssh_password`。是否重置由调用方决定。
pub fn get_login_root_credential(instance: &Instance) -> Option<String> {
    instance
        .network
        .ssh_password
        .clone()
        .filter(|p| !p.trim().is_empty())
}

fn restore_login_credential(
    driver: &dyn mangosteen_core::cloud::ProviderDriver,
    instance: &mut Instance,
    _config: &OrchestratorConfig,
) {
    // deploy 幂等短路（2026-11-17）：已加固实例（deploy 密钥可登录）
    // 不需要重置 root 密码——密码认证已被 sshd 禁用，重置+密码验证流程
    // 必然失败。直接返回，后续 ensure_key_target 走 deploy 密钥。
    if deploy_key_target(instance).is_some() {
        eprintln!(
            "[cloud] ✓ 实例 {} deploy 密钥认证已就绪，跳过密码重置流程",
            instance.id
        );
        return;
    }
    // 密码获取策略（2026-11-19 用户裁决最终版）：
    // ① 优先——厂商 describe 直接下发的密码（AutoDL root_password 等，
    //    NetworkEndpoint.ssh_password 非空）：直接复用，不重置（重置本身
    //    也有短暂窗口与 API 调用风险，能不碰就不碰）；
    // ② 为空——优云等「密码需主动设置」的厂商：重置为随机密码（此前
    //    硬编码 "1qaz@WSX" 在开源代码里，窗口期任何人可 root 登录；
    //    随机密码 32 hex = 128 位熵，只在内存与厂商侧）。
    // had_existing：复用厂商密码（true）时跳过 set_password API 与
    // 生效等待验证——密码本来就可用，直接进 ensure_key_target。
    let mut had_existing = false;
    // ① 查询厂商已下发的密码（get_login_root_credential 只读，不重置）
    let password: String = match get_login_root_credential(instance) {
        Some(existing) => {
            eprintln!(
                "[cloud] ✓ 实例 {} 复用厂商下发密码（无需重置）",
                instance.id
            );
            had_existing = true;
            existing
        }
        None => {
            let generated = {
                use std::io::Read as _;
                std::fs::File::open("/dev/urandom")
                    .ok()
                    .and_then(|mut f| {
                        let mut buf = [0u8; 16];
                        f.read_exact(&mut buf).ok()?;
                        Some(buf.iter().map(|b| format!("{b:02x}")).collect::<String>())
                    })
                    .unwrap_or_else(|| {
                        // 熵降级兜底：时间戳 ^ pid ^ 栈地址
                        let nanos = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map(|d| d.as_nanos() as u64)
                            .unwrap_or(0);
                        let x = nanos
                            ^ ((std::process::id() as u64) << 32)
                            ^ (&instance as *const _ as u64);
                        format!("{x:016x}{nanos:016x}")
                    })
            };
            eprintln!(
                "[cloud] 实例 {} 未获取到现有密码，重置为随机密码（仅内存）",
                instance.id
            );
            generated
        }
    };
    eprintln!(
        "[cloud] 实例 {} 准备登录（密码就绪），当前状态：{}",
        instance.id, instance.state
    );
    if had_existing {
        // 复用路径：密码已可用，直接返回（ensure_key_target 会用
        // instance.network.ssh_password 登录引导）。
        return;
    }
    match driver.set_password(&instance.id, &password) {
        Ok(()) => {
            eprintln!("[cloud] ✓ 实例 {} 已重置登录密码为默认值", instance.id);
            instance.network.ssh_password = Some(password.clone());

            // 重置指令已受理，等待 sshd 加载新密码（厂商异步生效窗口）
            const SETTLE_SECS: u64 = 5;
            // 验证轮次：2 轮（每轮间隔 3s）足够覆盖厂商密码生效窗口。
            // 3 轮是历史遗留的过度保守——第 3 轮几乎不会成功（前两轮
            // 已等 6s+，sshd 早该加载新密码），多等一轮只是把「失败 →
            // 重启实例」的处置推迟 3s。2 次失败立即进入重启流程，
            // 重启后还有一轮完整验证兜底，可靠性不降、恢复更快。
            const VERIFY_ROUNDS: u32 = 2;
            const RETRY_INTERVAL_SECS: u64 = 3;

            eprintln!(
                "[cloud] 实例 {} 等待 {SETTLE_SECS}s 让新密码在 sshd 生效...",
                instance.id
            );
            std::thread::sleep(Duration::from_secs(SETTLE_SECS));

            // 多轮验证：任意一轮成功即认为密码可用
            let verified = verify_ssh_password(
                driver,
                instance,
                &password,
                VERIFY_ROUNDS,
                RETRY_INTERVAL_SECS,
            );

            if verified {
                eprintln!("[cloud] ✓ 实例 {} 密码登录验证成功", instance.id);
                return;
            }

            // 多轮验证全部失败，尝试重启节点（厂商 sshd 可能未正确加载新密码，
            // 重启后新密码会生效）
            eprintln!(
                "[cloud] 实例 {} 密码验证失败，尝试重启节点后重新验证...",
                instance.id
            );

            // 第一步：停机
            match driver.stop(&instance.id) {
                Ok(updated) => {
                    *instance = updated;
                    eprintln!("[cloud] ✓ 实例 {} 已发送停机指令", instance.id);
                }
                Err(e) => {
                    eprintln!(
                        "[cloud] ⚠ 实例 {} 停机失败：{e}，将尝试继续使用固定密码",
                        instance.id
                    );
                }
            }

            // 等待实例进入 Stopped 状态
            if instance.network.ssh_host.is_some() {
                let deadline = Instant::now() + Duration::from_secs(60);
                loop {
                    match driver.describe(&instance.id) {
                        Ok(inst) => {
                            *instance = inst;
                            if instance.state == InstanceState::Stopped {
                                eprintln!("[cloud] ✓ 实例 {} 已进入 Stopped 状态", instance.id);
                                break;
                            }
                        }
                        Err(e) => {
                            eprintln!("[cloud] ⚠ 查询实例状态失败：{e}，继续等待...");
                        }
                    }
                    if Instant::now() >= deadline {
                        eprintln!("[cloud] ⚠ 等待实例停机超时，将尝试直接开机");
                        break;
                    }
                    std::thread::sleep(Duration::from_secs(3));
                }
            }

            // 第二步：开机
            match driver.start(&instance.id) {
                Ok(updated) => {
                    *instance = updated;
                    eprintln!("[cloud] ✓ 实例 {} 已发送开机指令", instance.id);
                }
                Err(e) => {
                    eprintln!(
                        "[cloud] ⚠ 实例 {} 开机失败：{e}，将尝试继续使用固定密码",
                        instance.id
                    );
                }
            }

            // 等待实例进入 Running 状态
            if instance.network.ssh_host.is_some() {
                let deadline = Instant::now() + Duration::from_secs(120);
                loop {
                    match driver.describe(&instance.id) {
                        Ok(inst) => {
                            *instance = inst;
                            if instance.state == InstanceState::Running {
                                eprintln!("[cloud] ✓ 实例 {} 已进入 Running 状态", instance.id);
                                break;
                            }
                        }
                        Err(e) => {
                            eprintln!("[cloud] ⚠ 查询实例状态失败：{e}，继续等待...");
                        }
                    }
                    if Instant::now() >= deadline {
                        eprintln!("[cloud] ⚠ 等待实例启动超时，将尝试继续使用固定密码");
                        break;
                    }
                    std::thread::sleep(Duration::from_secs(5));
                }
            }

            // 重启后再次验证 SSH 密码
            let verified_after_restart = verify_ssh_password(
                driver,
                instance,
                &password,
                VERIFY_ROUNDS,
                RETRY_INTERVAL_SECS,
            );

            if verified_after_restart {
                eprintln!("[cloud] ✓ 实例 {} 重启后密码登录验证成功", instance.id);
            } else {
                eprintln!(
                    "[cloud] ⚠ 实例 {} 重启后密码登录仍失败，但后续隧道建立仍将尝试使用此密码",
                    instance.id
                );
            }
        }
        Err(e) => {
            eprintln!(
                "[cloud] ⚠ 实例 {} 重置密码失败（{e}），将尝试使用固定密码 1qaz@WSX 进行后续连接",
                instance.id
            );
            // 即使重置失败，也强制设置密码，让 vendor_password_target 可用
            instance.network.ssh_password = Some(password.clone());
        }
    }
}

/// 多轮验证 SSH 密码登录是否可用。
///
/// 返回 true 表示任意一轮验证成功，false 表示全部失败。
fn verify_ssh_password(
    _driver: &dyn mangosteen_core::cloud::ProviderDriver,
    instance: &Instance,
    password: &str,
    rounds: u32,
    retry_interval_secs: u64,
) -> bool {
    let Some(host) = instance.network.ssh_host.clone() else {
        eprintln!(
            "[cloud] 实例 {} 没有 SSH 主机地址，无法进行密码登录验证",
            instance.id
        );
        return false;
    };
    let port = instance.network.ssh_port.unwrap_or(22);
    let probe = mangosteen_platform::remote::SshTarget {
        host,
        port,
        user: "root".to_string(),
        privilege_password: Some(password.to_string()),
        password: Some(password.to_string()),
        identity_file: None,
    };

    for round in 1..=rounds {
        match mangosteen_platform::remote::ssh_exec(&probe, "true", 5) {
            Ok(_) => {
                eprintln!(
                    "[cloud] ✓ 实例 {} 密码登录验证成功（第 {round} 轮）",
                    instance.id
                );
                return true;
            }
            Err(e) => {
                if round < rounds {
                    eprintln!(
                        "[cloud] ⚠ 实例 {} 密码登录第 {round}/{rounds} 轮失败：{e}，\
                         {retry_interval_secs}s 后重试（新密码可能尚未生效）",
                        instance.id
                    );
                    std::thread::sleep(Duration::from_secs(retry_interval_secs));
                } else {
                    eprintln!(
                        "[cloud] ⚠ 实例 {} 密码登录验证失败（共 {rounds} 轮）：{e}",
                        instance.id
                    );
                }
            }
        }
    }
    false
}

/// SSH 快速探活失败时**强制重启实例**（伪 Running 的唯一有效处置）。
///
/// ## 为什么 start 不够
///
/// 厂商状态滞后时（上轮回滚关机后 describe_instances 仍报 Running），
/// `driver.start()` 对 Running 幂等返回——**什么都不做**，实例依然是
/// 关机的，后续 SSH 永远超时。唯一有效的处置是先 stop（等到真实
/// Stopped）再 start 重新开机。
///
/// ## 探活方式
///
/// 用厂商密码构造临时 target 发一条 `true`（短超时一次，不做多轮重试）：
/// 密码认证失败（Permission denied）说明机器活着、只是公钥没装——
/// 不算「不可达」，返回 false 交由正常装公钥流程；只有**连接层失败**
/// （超时/拒绝/重置）才判实例实际不可用，触发强制重启。
fn force_reboot_if_unreachable(
    driver: &dyn mangosteen_core::cloud::ProviderDriver,
    instance: &mut Instance,
    config: &OrchestratorConfig,
) -> MnResult<()> {
    // 探活与凭据无关：连接层失败（超时/拒绝）时 TCP 都连不上，机器必然
    // 不可用——不需要密码就能判定。认证失败说明机器活着，交由公钥流程。
    let host = match instance.network.ssh_host.clone() {
        Some(h) if !h.trim().is_empty() => h,
        _ => return Ok(()), // 没有 SSH 地址，交由后续流程报错
    };
    debug_assert!(!host.is_empty()); // host 仅用于存在性检查，探活走下方凭据链
                                     // 探活顺序（2026-11-17）：deploy 密钥优先——已加固实例密码认证被禁，
                                     // 用密码探活必然误判不可达。deploy 密钥不可用（未加固实例/网络层不通）
                                     // 才回落 root 密码探活。连接层失败（超时/拒绝）时两者都判不可达。
    let reachable = deploy_key_target(instance).is_some() || {
        let probe = mangosteen_platform::remote::SshTarget {
            host,
            port: instance.network.ssh_port.unwrap_or(22),
            user: "root".to_string(),
            privilege_password: Some("1qaz@WSX".to_string()),
            password: Some("1qaz@WSX".to_string()),
            identity_file: None,
        };
        mangosteen_platform::remote::ssh_probe(&probe, 10).unwrap_or(false)
    };
    if reachable {
        return Ok(());
    }
    eprintln!(
        "[cloud] ⚠ 实例 {} 标记为 {} 但 SSH 不可达，强制重启实例（stop → 等 Stopped → start）",
        instance.id, instance.state
    );
    // 1. 关机（幂等：已停机直接成功）
    let _ = driver.stop(&instance.id);
    // 2. 等待真实 Stopped（厂商关机是异步的，最多 120s）
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
    loop {
        if std::time::Instant::now() >= deadline {
            return Err(MnError::Provider {
                provider: instance.provider.clone(),
                code: "stop_timeout".to_string(),
                message: format!(
                    "实例 {} 强制重启时 {}s 内未进入 Stopped，放弃开机重试",
                    instance.id,
                    deadline.elapsed().as_secs() + 120
                ),
            });
        }
        std::thread::sleep(std::time::Duration::from_secs(3));
        let cur = driver.describe(&instance.id)?;
        let done = matches!(cur.state, InstanceState::Stopped | InstanceState::Created);
        *instance = cur;
        if done {
            break;
        }
    }
    // 3. 重新开机并等待 Running
    *instance = driver.start(&instance.id)?;
    wait_until_running_on(driver, instance)?;
    // 4. 重置密码可能被重启清掉时效（部分厂商重启后密码需重新下发），
    //    这里再恢复一次凭证供装公钥使用（函数内去重）。
    restore_login_credential(driver, instance, config);
    Ok(())
}

/// 等待实例进入 Running（供强制重启后复用的轮询循环）。
fn wait_until_running_on(
    driver: &dyn mangosteen_core::cloud::ProviderDriver,
    instance: &mut Instance,
) -> MnResult<()> {
    // 节点状态等待（非认证重试，2026-11-17 用户裁决明确分离）：
    // 这是「厂商状态机 Running」的轮询窗口——实例重启本身耗时 1-2 分钟
    // 起步（OS 引导 + sshd 启动 + 厂商转发恢复），300s 窗口覆盖冷启动
    // 与慢重启，与 SSH 登录认证重试（confirm_remote_reachable 的
    // 2 次 × 3s）是两条独立链路：Running 之前轮询状态，Running
    // 之后才做认证探测。两者语义不同，窗口不可互相替代。
    //
    // 轮询间隔 30s（用户裁决 2026-11-17，原 3s 会触发厂商 226619 限频）：
    // 1-2 分钟的启动只需 2-4 次 describe；300s 窗口最多 10 次调用，
    // 把「等待中」误判成「部署失败」的风险彻底消除。状态机粒度足够
    // （厂商 Running 状态本身的最小驻留单位是秒级，30s 采样无损）。
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(300);
    loop {
        if instance.state == InstanceState::Running {
            return Ok(());
        }
        if std::time::Instant::now() >= deadline {
            return Err(MnError::Provider {
                provider: instance.provider.clone(),
                code: "start_timeout".to_string(),
                message: format!(
                    "实例 {} 强制重启后 300s 内未进入 Running（当前 {}）",
                    instance.id, instance.state
                ),
            });
        }
        std::thread::sleep(std::time::Duration::from_secs(30));
        *instance = driver.describe(&instance.id)?;
    }
}

/// 之后所有连接（探测、下载、启动、隧道）一律用密钥 + `BatchMode=yes`。
/// 密钥认证没有交互、没有临时文件、没有时序依赖，天然可靠。
///
/// ## 修复（safety 分支）：恢复密钥安装主路径
///
/// 历史上这里被改成「强制固定密码、跳过公钥安装」，原因是早期免密探测
/// 卡住。但代价是**守护网关重建隧道时只能走 askpass 密码认证**——macOS
/// 后台进程无 GUI 会话，`Brokered program policy check unavailable` 会拦下
/// askpass 脚本，隧道反复断开（表现为「部署突然不可用」）。
///
/// 现在恢复主路径：用密码（一次性）把本机公钥幂等装进远端 authorized_keys，
/// 之后所有连接（含守护网关的隧道重建）一律密钥认证——无交互、无临时
/// 文件、无 askpass，天然不受 macOS 策略拦截。公钥安装失败（密码错 /
/// sshd 禁 root）才降级回密码 target。
fn ensure_key_target(
    instance: &Instance,
    config: &OrchestratorConfig,
    _fixed_password: Option<&str>,
) -> MnResult<mangosteen_platform::remote::SshTarget> {
    // deploy 引导（2026-11-17 裁决）：幂等——已加固实例直接返回 deploy
    // 密钥 target；新实例用 root 密码一次性引导（建 deploy + 装公钥 +
    // sshd 加固禁 root/禁密码）后返回 deploy 密钥 target。
    // 引导失败才降级回 root 密码 target（保底，sshd 未加固的老实例）。
    ensure_key_target_with_engine(instance, config, None)
}

/// 引擎感知的 ensure_key_target（2026-11-25 用户裁决）：
/// TLS 证书生成/日志按引擎 `supports_tls` 能力决定——
/// llama.cpp（true）生成并打印；Strata（false）跳过生成与日志。
fn ensure_key_target_with_engine(
    instance: &Instance,
    config: &OrchestratorConfig,
    engine: Option<mangosteen_core::config::InferenceEngine>,
) -> MnResult<mangosteen_platform::remote::SshTarget> {
    match bootstrap_deploy_target(instance, config, engine) {
        Ok(target) => Ok(target),
        Err(e) => {
            eprintln!(
                "[cloud] ⚠ 实例 {} deploy 引导失败（{}），降级为 root 密码认证",
                instance.id, e
            );
            vendor_password_target(instance, config)
        }
    }
}

/// SSH 认证方式的日志标签：按 SshTarget 实际字段判断，不再硬编码。
///
/// `identity_file.is_some() && password.is_none()` → 密钥认证；
/// 否则（password 有值或都没有）→ 密码认证。引导成功的 deploy target
/// 必为密钥认证，vendor_password_target 降级路径才是密码认证。
fn ssh_auth_mode_label(ssh: &mangosteen_platform::remote::SshTarget) -> &'static str {
    if ssh.identity_file.is_some() && ssh.password.is_none() {
        "密钥认证模式"
    } else {
        "密码认证模式"
    }
}

/// 由远端连接信息构造隧道参数（云实例与自建设备共用）。
pub fn tunnel_spec_for(
    ssh: &mangosteen_platform::remote::SshTarget,
    remote_port: u16,
    allow_unready_remote: bool,
    local_port: Option<u16>,
) -> TunnelSpec {
    TunnelSpec {
        ssh_host: ssh.host.clone(),
        ssh_port: ssh.port,
        ssh_user: ssh.user.clone(),
        identity_file: ssh.identity_file.clone(),
        forwards: vec![mangosteen_core::net::PortForward::loopback(
            local_port.unwrap_or(0),
            remote_port,
        )],
        control_master: true,
        // 两段式部署：设备配置阶段就建隧道，此时引擎还没起，
        // 不能要求转发目标立刻可达。
        allow_unready_remote,
        password: ssh.password.clone(),
    }
}

/// 设备配置阶段的产物：实例（可能为空）、远端连接信息、隧道端口。
#[derive(Debug, Clone)]
pub struct ProvisionedResources {
    /// 厂商实例。用户自建设备时为 `None`。
    pub instance: Option<Instance>,
    /// 远端连接信息
    pub ssh: mangosteen_platform::remote::SshTarget,
    /// 远端工作目录
    pub workdir: String,
    /// 隧道映射到本机的端口
    pub local_port: u16,
}
