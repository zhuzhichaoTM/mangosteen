// 拆分自 orchestrator.rs（include! 嵌入，同一模块作用域）。

/// 探测 deploy 密钥是否已可用（幂等入口）。
///
/// 已加固的实例（sshd 禁 root/禁密码）直接命中返回；未加固返回 None，
/// 交由 [`bootstrap_deploy_target`] 引导。
///
/// 必须用 `ssh_key_auth_ok`（真实验证公钥认证）而非 `ssh_probe`
/// （探活语义——Permission denied 也返回 true，会把「deploy 用户不
/// 存在」误判为「密钥已就绪」，引导被跳过，密钥永远装不上）。
/// 同时 BatchMode 避免 deploy 用户不存在时卡在交互式密码提示。
fn deploy_key_target(instance: &Instance) -> Option<mangosteen_platform::remote::SshTarget> {
    let host = instance.network.ssh_host.clone()?;
    let key = mangosteen_platform::remote::default_identity_key()?;
    let probe = mangosteen_platform::remote::SshTarget {
        host,
        port: instance.network.ssh_port.unwrap_or(22),
        user: DEPLOY_USER.to_string(),
        password: None,
        // 提权密码：deploy 密钥登录场景的 root 密码（厂商下发或
        // restore_login_credential 重置值）。ssh_exec_with_sudo 的
        // su -c 分支经 stdin 消费，用于装依赖/chown 等提权操作。
        privilege_password: instance
            .network
            .ssh_password
            .clone()
            .filter(|p| !p.trim().is_empty()),
        identity_file: Some(key),
    };
    if mangosteen_platform::remote::ssh_key_auth_ok(&probe) {
        Some(probe)
    } else {
        None
    }
}

/// deploy 引导 + sshd 加固（幂等，全新实例与已加固实例都安全）。
///
/// ## 流程（root 密码仅用于此引导，一次性）
///
/// 1. **幂等短路**：deploy 密钥可登录 → 直接返回（已加固实例零开销）；
/// 2. root 密码登录（厂商重置后的固定密码）→ 建 deploy 用户（useradd，幂等）；
/// 3. 本机公钥写入 deploy 的 authorized_keys（700/600/属主 deploy）；
/// 4. sshd 加固：`/etc/ssh/sshd_config.d/99-mangosteen.conf`
///    （PermitRootLogin no + PasswordAuthentication no + KbdInteractive no）
///    → `sshd -t` 校验 → systemd reload 或 SIGHUP（容器兼容）；
/// 5. 验证 deploy 密钥登录成功 → 返回 deploy target。
///
/// 引导后 root 密码登录与所有密码认证被禁用，mangosteen 后续所有操作
/// （配置/下载/启动/隧道/探活）都走 deploy 密钥。
fn bootstrap_deploy_target(
    instance: &Instance,
    config: &OrchestratorConfig,
    engine: Option<mangosteen_core::config::InferenceEngine>,
) -> MnResult<mangosteen_platform::remote::SshTarget> {
    // 1. 幂等短路：已加固的实例直接返回 deploy 密钥 target。
    //    但不能只短路——存量实例可能缺 workdir 或 aria2（旧引导没装）：
    //    用 root 密钥通道幂等补齐（mkdir workdir + apt 装 aria2）。
    //    注意：加固后的实例 root 登录被 sshd 完全拒绝（PermitRootLogin
    //    no，用户裁决）——root_key_target 验证失败，补装自然跳过；
    //    而补装内容在引导链 4b/4d 已做过，跳过无影响。补装兜底只对
    //    「未加固存量实例」（root 密码/密钥可用）有意义。
    let workdir = config.remote_workdir.trim_end_matches('/').to_string();
    let supports_tls = engine
        .map(|e| e.capabilities().supports_tls)
        .unwrap_or(true);
    if let Some(target) = deploy_key_target(instance) {
        // 热启动快速幂等探测（2026-12-27）：停机实例复用时所有补齐项通常
        // 已在首轮引导完成。先以**单条 SSH** 核验 workdir / .model_key /
        // TLS / sshd 加固，全齐则直接返回，省去下方 4–5 次串行 SSH
        // （含一次 su 提权加固），把热启动引导压到 ~1s。
        let tls_check = if supports_tls {
            "[ -s \"$d/tls/server.crt\" ] && [ -s \"$d/tls/server.key\" ] && "
        } else {
            ""
        };
        // 注意：99-mangosteen.conf 权限 600 root:root，deploy 无法读取内容，
        // 只核验文件存在（sshd 加固由 bootstrap 幂等覆盖写保证内容正确）。
        let quick = format!(
            "d='{workdir}'; \
             [ -d \"$d\" ] && [ -s \"$d/tls/.model_key\" ] && {tls_check}\
             [ -f /etc/ssh/sshd_config.d/99-mangosteen.conf ] && \
             echo ready || echo incomplete"
        );
        if mangosteen_platform::remote::ssh_exec(&target, &quick, 10)
            .map(|out| out.contains("ready"))
            .unwrap_or(false)
        {
            eprintln!(
                "[cloud] ✓ 实例 {} deploy 密钥认证已就绪（快速幂等命中，跳过补齐）",
                instance.id
            );
            return Ok(target);
        }
        // deploy 密钥通道可用（加固后仍有效）——用 deploy 身份（家目录可写）
        // 幂等补齐 workdir / aria2 / TLS 证书；均不需要 root。
        // workdir 残留清理（2026-11-19 实测根因）：root 引导链（4d-4）
        // 下载的损坏 llama.tar.gz 属主 root，deploy 的 node-config
        // rm/覆盖均 Permission denied → 部署死路。
        // 2026-12-02 改造：root 密码 SSH 通道已随 sshd 加固关闭，
        // 改用 deploy 密钥 + su 提权（ssh_exec_with_sudo）执行 chown。
        // privilege_password 来自 instance.network.ssh_password（内存态
        // root 密码）；不可得时 ssh_exec_with_sudo 直接返回错误——
        // 失败静默跳过（workdir 属主问题在新引导链已不存在）。
        let chown_cmd =
            format!("chown -R {DEPLOY_USER}:{DEPLOY_USER} {workdir} 2>/dev/null || true");
        let _ = mangosteen_platform::remote::ssh_exec_with_sudo(&target, &chown_cmd, 15);
        // sshd 加固幂等补跑（2026-12-02）：bootstrap 已把加固前移到
        // deploy 密钥验证后，但存量实例（加固功能上线前引导）可能仍
        // 未加固——deploy 密钥已就绪，用 su 提权补加固（密钥不受影响，
        // PasswordAuthentication no 只禁密码）。
        harden_sshd_after_node_config(&target).unwrap_or_else(|e| {
            eprintln!("[cloud] ⚠ 实例 {} sshd 加固失败：{}", instance.id, e);
        });
        let workdir_cmd = format!("mkdir -p {workdir}");
        let _ = mangosteen_platform::remote::ssh_exec(&target, &workdir_cmd, 15);
        // 模型加密密钥幂等补齐（2026-11-19 实测）：复用实例走幂等短路
        // 时 4d-3（root 引导链）不会执行——.model_key 缺失导致模型
        // AES-256 加密被跳过（明文保留）。deploy 身份即可生成（tls
        // 目录 deploy 属主），权限 600。
        let model_key_cmd = format!(
            "mkdir -p {workdir}/tls; \
             if [ ! -s {workdir}/tls/.model_key ]; then \
               (openssl rand -hex 32 > {workdir}/tls/.model_key 2>/dev/null || \
                head -c 32 /dev/urandom | od -An -tx1 | tr -d ' \\n' > {workdir}/tls/.model_key); \
             fi; \
             chmod 600 {workdir}/tls/.model_key 2>/dev/null || true; \
             echo model-key-ready"
        );
        if let Ok(out) = mangosteen_platform::remote::ssh_exec(&target, &model_key_cmd, 20) {
            if out.contains("model-key-ready") {
                eprintln!(
                    "[cloud] ✓ 实例 {} 模型加密密钥已就绪（幂等补齐）",
                    instance.id
                );
            }
        }
        // TLS 证书幂等生成（P1）：存量实例（引导早于证书逻辑）补齐；
        // 新实例由 4d-2 生成，此处幂等可重入。
        // 引擎能力判断（2026-11-25 用户裁决）：仅 supports_tls=true 的
        // 引擎（llama.cpp）生成证书并打印就绪日志；Strata 等不支持的
        // 引擎跳过生成与日志。engine=None（旧调用路径）按生成处理。
        if supports_tls {
            let tls_cmd = format!(
                "mkdir -p {workdir}/tls && \
                 if [ ! -f {workdir}/tls/server.crt ]; then \
                   openssl req -x509 -newkey rsa:2048 -keyout {workdir}/tls/server.key \
                     -out {workdir}/tls/server.crt -days 3650 -nodes \
                     -subj '/CN=llama-server' >/dev/null 2>&1 || true; \
                 fi; \
                 if [ -f {workdir}/tls/server.crt ]; then \
                   chown {DEPLOY_USER}:{DEPLOY_USER} {workdir}/tls/server.key {workdir}/tls/server.crt 2>/dev/null || true; \
                   chmod 600 {workdir}/tls/server.key 2>/dev/null || true; \
                   echo tls-ready; \
                 fi"
            );
            if let Ok(out) = mangosteen_platform::remote::ssh_exec(&target, &tls_cmd, 30) {
                if out.contains("tls-ready") {
                    eprintln!("[cloud] ✓ 实例 {} TLS 证书已就绪", instance.id);
                }
            }
        }
        eprintln!(
            "[cloud] ✓ 实例 {} deploy 密钥认证已就绪（跳过引导）",
            instance.id
        );
        return Ok(target);
    }

    // 2. root 密码引导 target（密码仅此一次使用）
    let root = vendor_password_target(instance, config)?;

    // 3. 建 deploy 用户（幂等：已存在则跳过）
    mangosteen_platform::remote::ssh_exec(
        &root,
        &format!("id {DEPLOY_USER} >/dev/null 2>&1 || useradd -m -s /bin/bash {DEPLOY_USER}"),
        20,
    )
    .map_err(|e| describe_bootstrap_error(instance, "创建 deploy 用户", &e))?;

    // 4. 本机公钥写入 deploy 的 authorized_keys（幂等去重）
    let key =
        mangosteen_platform::remote::default_identity_key().ok_or_else(|| MnError::Network {
            stage: "deploy 引导".to_string(),
            reason: "本机没有可用的 SSH 密钥（~/.ssh/id_ed25519 不存在）".to_string(),
        })?;
    let pub_text = std::fs::read_to_string(format!("{}.pub", key.display()))
        .map_err(|e| MnError::io(format!("读取公钥 {}", key.display()), &e))?
        .trim()
        .to_string();
    if pub_text.is_empty() {
        return Err(MnError::Network {
            stage: "deploy 引导".to_string(),
            reason: format!("公钥文件为空：{}.pub", key.display()),
        });
    }
    // SSH 管道加固 B（2026-11-19 用户裁决）：deploy 公钥加
    // permitopen="127.0.0.1:*" 限制——密钥泄露时只能转发回环（引擎端口），
    // 不能作为跳板转发到任意外部主机。引擎端口未知（bootstrap 早于计划），
    // 回环通配是安全与兼容的折中；exec（部署/探测命令）不受影响。
    let restricted_pub = format!("permitopen=\"127.0.0.1:*\" {pub_text}");
    let append_cmd = format!(
        "install -d -m 700 -o {DEPLOY_USER} -g {DEPLOY_USER} /home/{DEPLOY_USER}/.ssh && \
         touch /home/{DEPLOY_USER}/.ssh/authorized_keys && \
         chown {DEPLOY_USER}:{DEPLOY_USER} /home/{DEPLOY_USER}/.ssh/authorized_keys && \
         chmod 600 /home/{DEPLOY_USER}/.ssh/authorized_keys && \
         grep -qxF '{restricted_pub}' /home/{DEPLOY_USER}/.ssh/authorized_keys || \
         printf '%s\\n' '{restricted_pub}' >> /home/{DEPLOY_USER}/.ssh/authorized_keys"
    );
    mangosteen_platform::remote::ssh_exec(&root, &append_cmd, 20)
        .map_err(|e| describe_bootstrap_error(instance, "安装 deploy 公钥", &e))?;

    // 4b. workdir 创建与授权（2026-11-17 用户裁决 workdir = /home/deploy/mangosteen）：
    // 不是 deploy 的家目录（/home/deploy），root 引导时显式创建并 chown，
    // 否则 deploy 用户对 workdir 无写权限，mkdir 模型目录直接失败。
    let workdir = config.remote_workdir.trim_end_matches('/').to_string();
    let mkdir_cmd = format!("mkdir -p {workdir} && chown {DEPLOY_USER}:{DEPLOY_USER} {workdir}");
    mangosteen_platform::remote::ssh_exec(&root, &mkdir_cmd, 15)
        .map_err(|e| describe_bootstrap_error(instance, "创建远端工作目录", &e))?;

    // 4c. root 密钥通道（加固禁密码后的运维通道，幂等）：
    // sshd 加固后 PasswordAuthentication no，root 密码登录被禁——如果
    // 此时 root 的 authorized_keys 没有我们的公钥，root 将彻底进不去
    // （密码禁了、密钥没装），后续 workdir 维护/故障排查都做不了。
    // 公钥对 root 的授权让「禁密码、留密钥」闭环： root 密钥登录可用，
    // 密码登录依然被 sshd 拒绝。
    let root_key_cmd = format!(
        "install -d -m 700 /root/.ssh && \
         touch /root/.ssh/authorized_keys && \
         chmod 600 /root/.ssh/authorized_keys && \
         grep -qxF '{pub_text}' /root/.ssh/authorized_keys || \
         printf '%s\\n' '{pub_text}' >> /root/.ssh/authorized_keys"
    );
    mangosteen_platform::remote::ssh_exec(&root, &root_key_cmd, 15)
        .map_err(|e| describe_bootstrap_error(instance, "配置 root 密钥通道", &e))?;

    // 5. 验证 deploy 密钥（公钥认证必须成功）。
    //    2026-12-02 用户裁决：deploy 密钥一旦验证成功，**立即**执行
    //    sshd 加固（禁 root 密码/密钥登录）——root 登录面不再等
    //    设备配置完成，部署全程 root 无 SSH 通道。后续所有下载/安装/
    //    模型部署都在 deploy 账号下进行，提权走 su -c（root 密码经
    //    stdin，见 ssh_exec_with_sudo）。
    let target = deploy_key_target(instance).ok_or_else(|| MnError::Network {
        stage: "deploy 引导".to_string(),
        reason: format!(
            "实例 {} deploy 密钥登录仍失败——请检查实例 authorized_keys",
            instance.id
        ),
    })?;
    // 5b. sshd 加固（立即执行，不等设备配置）：deploy 密钥已就绪，
    //     用 root 密码 target（引导期唯一可用的 root 通道）写
    //     sshd_config.d 并 reload。失败仅告警——deploy 密钥不受影响，
    //     但 root 登录面保持开启（安全降级）。
    match mangosteen_platform::remote::ssh_exec(&root, &sshd_harden_cmd(), 30) {
        Ok(_) => eprintln!(
            "[cloud] ✓ 实例 {} sshd 加固完成：root 密码与密钥均已禁用，仅保留 deploy 密钥认证（su 提权可用）",
            instance.id
        ),
        Err(e) => eprintln!(
            "[cloud] ⚠ 实例 {} sshd 加固失败（安全降级，root 登录面保持开启）：{e}",
            instance.id
        ),
    }
    eprintln!(
        "[cloud] ✓ 实例 {} deploy 引导完成：密钥认证就绪，root SSH 已禁用",
        instance.id
    );

    // 5c. 基础软件包安装（设备配置环节·deploy 账号 + su 提权，2026-12-03 用户裁决）：
    // 加固后 root SSH 已禁用，基础包不再用 root 密码通道装——改由 deploy 身份
    // 经 ssh_exec_with_sudo（su -c，root 密码经 stdin）提权安装。保留节点源更新
    //（apt-get update / dnf makecache），包列表去掉 sudo（不装 sudo，不配 NOPASSWD，
    // 避免扩大提权面）。缺失即失败，不静默降级，防止后续模型下载退化为单连接。
    //
    // 快速路径：全部依赖已存在时跳过 apt-get update，避免在重试/复用实例上重复
    // 拉取软件包索引（全新实例首次仍会走 apt，但已装过的节点即秒过）。
    {
        // 一次装齐 node-config 所需的全部下载依赖（含 git），避免后续
        // prepare_node_environment 再触发一次 apt-get update + install。
        // 2026-12-27 实测两次 apt 串行浪费 ~30s（第二次还升级 curl/wget/tar/perl）。
        let deps_cmd = "export DEBIAN_FRONTEND=noninteractive; \
            if command -v aria2c >/dev/null 2>&1 && command -v curl >/dev/null 2>&1 && \
               command -v wget >/dev/null 2>&1 && command -v tar >/dev/null 2>&1 && \
               command -v unzip >/dev/null 2>&1 && command -v git >/dev/null 2>&1; then \
              printf 'deps:'; \
              for c in aria2c curl wget tar unzip git; do printf \" $c\"; done; \
              echo ' (cached)'; \
            else \
              (apt-get update -y >/dev/null 2>&1 || true); \
              (apt-get install -y aria2 curl wget tar unzip git 2>/dev/null || \
               dnf install -y aria2 curl wget tar unzip git 2>/dev/null || \
               yum install -y aria2 curl wget tar unzip git 2>/dev/null || true); \
              printf 'deps:'; \
              for c in aria2c curl wget tar unzip git; do command -v $c >/dev/null 2>&1 && printf \" $c\"; done; \
              echo; \
            fi";
        // 网络瞬断重试（2026-12-03 用户裁决）：基础包安装经 su 提权走一条
        // 全新 SSH 连接，厂商共享转发网关抖动（Broken pipe / 连接被拆）会让
        // 首次安装失败；而 sshd 加固后 root 通道已禁用，上层「降级 root 密码
        // 认证」会死锁。故对基础包安装单独补一次重试——仅在网络瞬断类失败
        // （见 is_transient_network_failure）时触发；认证失败、命令类确定性
        // 失败立即报错，不做无谓重试。aria2c 缺失（apt 内部 `|| true` 吞掉
        // 网络错误后整体退出 0）同样按瞬断处理，补一次重试。
        const MAX_ATTEMPTS: u32 = 2;
        let mut deps_out: Option<String> = None;
        let mut last_err: Option<MnError> = None;
        for attempt in 1..=MAX_ATTEMPTS {
            let attempt_result =
                mangosteen_platform::remote::ssh_exec_with_sudo(&target, deps_cmd, 600)
                    .map_err(|e| MnError::Network {
                        stage: "节点配置环境 / 安装基础软件包".to_string(),
                        reason: format!(
                            "实例 {} deploy 身份经 su 提权安装基础包失败：{e}\n\
                             建议：确认节点软件源可用，且 root 密码（su 提权密码）正确。",
                            instance.id
                        ),
                    })
                    .and_then(|out| {
                        if out.contains("aria2c") {
                            Ok(out)
                        } else {
                            Err(MnError::Network {
                                stage: "节点配置环境 / 安装基础软件包".to_string(),
                                reason: format!(
                                    "实例 {} 基础包安装后 aria2c 仍缺失（输出：{}）。\
                                     aria2c 是模型/引擎下载唯一通道，缺失即失败。",
                                    instance.id,
                                    out.trim()
                                ),
                            })
                        }
                    });
            match attempt_result {
                Ok(out) => {
                    deps_out = Some(out);
                    break;
                }
                Err(e) => {
                    let transient = mangosteen_platform::remote::is_transient_network_failure(&e);
                    if transient && attempt < MAX_ATTEMPTS {
                        eprintln!(
                            "[cloud] ⚠ 实例 {} 基础包安装遭遇网络瞬断（第 {attempt}/{MAX_ATTEMPTS} 次）：{e}\n\
                             5s 后重试",
                            instance.id
                        );
                        std::thread::sleep(std::time::Duration::from_secs(5));
                    } else {
                        last_err = Some(e);
                        break;
                    }
                }
            }
        }
        match (deps_out, last_err) {
            (Some(out), _) => eprintln!(
                "[cloud] ✓ 实例 {} 基础软件包已就绪（deploy + su 提权）：{}",
                instance.id,
                out.trim()
            ),
            (None, Some(e)) => return Err(e),
            (None, None) => unreachable!("基础包安装循环必然产出结果"),
        }
    }

    // 4d-4. 引擎包下载安装（2026-12-02 改造：root 密码 SSH → deploy 身份）。
    //
    // 旧实现（2026-11-18 裁决）用 root 密码 target 下载：当时 deploy 身份
    // aria2 下载静默失败（exit 3），且 root 通道在加固前一直可用，root
    // 下载「最稳」。2026-12-02 改造后 sshd 加固提前——deploy 密钥验证成功
    // 即禁 root 登录，root 密码只剩 su 提权通道，4d-4 不再占用 root SSH。
    //
    // 现在下载/解压/安装全部落在 {workdir}（属主 deploy）内，引擎插件
    // 内部只走 ssh_exec（deploy 身份），无需提权——与模型下载同语义。
    // node-config 的 ensure_llama_server_from_archive 检测到
    // `{workdir}/bin/llama-server` 已安装会自动短路，deploy 只做校验。
    // 幂等：已安装则秒回；失败仅告警降级（node-config 会再试 deploy 下载）。
    {
        let workdir = config.remote_workdir.trim_end_matches('/').to_string();
        // 引擎感知下载（2026-11-26 修复）：Strata 等不支持 model_path 的
        // 引擎不需要预下载 llama.cpp 包（模型由引擎自管），跳过下载避免
        // 代理拼接失败导致部署失败。
        let needs_llama_cpp = engine
            .map(|e| e.capabilities().supports_model_path)
            .unwrap_or(true);
        if needs_llama_cpp {
            // 引擎感知下载（2026-11-27 收敛）：统一通过 EnginePlugin 的
            // download_engine 让引擎自己决定下载逻辑。GPU 感知（P40/V100S
            // 用旧包 URL/hash）由引擎插件内部处理。
            // 2026-12-07 provider/engine 职责归位：引擎包预下载是引擎执行
            // 职责，provider 经编排层注入的钩子调用（engine_pre_download），
            // 本 crate 不依赖 engine crate。未注入钩子 → 跳过（node-config
            // 阶段仍会下载，行为兜底不变）。
            // gpu_model 从 instance.spec.gpu.model 获取（Instance.spec 是 InstanceSpec）
            let gpu_model = Some(instance.spec.gpu.model.as_str()).filter(|s| !s.trim().is_empty());
            // deploy target：4c 已把本机公钥写入 deploy 的 authorized_keys，加固后
            // root SSH 已禁用，统一走 deploy 身份（密钥认证）下载。
            // 成功/失败日志与 workdir chown 兜底都在钩子实现
            // （engine::node::ensure_engine_binary）内完成；失败不阻断引导
            // ——node-config 阶段会以 deploy 身份重试下载。
            if let Some(hook) = &config.engine_pre_download {
                let _ = hook(&target, &workdir, engine, gpu_model);
            } else {
                eprintln!(
                    "[cloud] ⚠ 实例 {} 未注入引擎预下载钩子，跳过（node-config 阶段下载）",
                    instance.id
                );
            }
        }
    }

    // 4d-2. TLS 证书生成（P1 传输加密，root 身份）：为 llama-server 生成
    // 自签证书 `{workdir}/tls/server.{key,crt}`（10 年有效期）——推理流量
    // 在 SSH 隧道内再套一层 TLS，防隧道端点（本地网关/中间进程）明文读取
    // prompt/回复。密钥 600、证书 644，属主 deploy。失败仅降级（裸 HTTP
    // 仍可用，记日志）。
    {
        let workdir = config.remote_workdir.trim_end_matches('/').to_string();
        let tls_cmd = format!(
            "mkdir -p {workdir}/tls && \
             if [ ! -f {workdir}/tls/server.crt ]; then \
               openssl req -x509 -newkey rsa:2048 -keyout {workdir}/tls/server.key \
                 -out {workdir}/tls/server.crt -days 3650 -nodes \
                 -subj '/CN=llama-server' >/dev/null 2>&1 || true; \
             fi; \
             if [ -f {workdir}/tls/server.crt ] && [ -f {workdir}/tls/server.key ]; then \
               chown {DEPLOY_USER}:{DEPLOY_USER} {workdir}/tls/server.key {workdir}/tls/server.crt && \
               chmod 600 {workdir}/tls/server.key && chmod 644 {workdir}/tls/server.crt && \
               echo tls-ready; \
             else \
               echo tls-unavailable; \
             fi"
        );
        match mangosteen_platform::remote::ssh_exec(&target, &tls_cmd, 30) {
            Ok(out) if out.contains("tls-ready") => {
                eprintln!("[cloud] ✓ 实例 {} TLS 证书已就绪（llama-server 将启用 https）", instance.id);
                // P0 TLS 证书钉扎（2026-11-19）：服务器证书拉回本地
                // {config_dir}/tls/<instance_id>.crt，relay/runprobe 用
                // --cacert 校验（替代 --insecure）——防隧道端点 MITM。
                // 拉回失败仅告警（降级 --insecure，兼容旧行为）。
                let local_tls_dir = mangosteen_platform::paths::config_dir(
                    &mangosteen_platform::paths::real_env,
                )
                .join("tls");
                if let Err(e) = std::fs::create_dir_all(&local_tls_dir) {
                    eprintln!("[cloud] ⚠ 实例 {} 本地 TLS 目录创建失败（{e}）", instance.id);
                } else {
                    let local_cert = local_tls_dir.join(format!("{}.crt", instance.id));
                    match mangosteen_platform::remote::ssh_exec(
                        &target,
                        &format!("cat {workdir}/tls/server.crt"),
                        30,
                    ) {
                        Ok(pem) if !pem.trim().is_empty() => {
                            match std::fs::write(&local_cert, pem.trim().as_bytes()) {
                                Ok(_) => {
                                    let _ = mangosteen_platform::fs::set_permissions_mode(&local_cert, 0o644);
                                    eprintln!(
                                        "[cloud] ✓ 实例 {} TLS 证书已钉扎到 {}",
                                        instance.id,
                                        local_cert.display()
                                    );
                                }
                                Err(e) => eprintln!(
                                    "[cloud] ⚠ 实例 {} 本地证书写入失败（{e}），降级 --insecure",
                                    instance.id
                                ),
                            }
                        }
                        _ => eprintln!("[cloud] ⚠ 实例 {} 远端证书读取失败，降级 --insecure", instance.id),
                    }
                }
            }
            Ok(_) => eprintln!(
                "[cloud] ⚠ 实例 {} TLS 证书生成失败（openssl 缺失？），推理走明文 HTTP（SSH 隧道仍加密）",
                instance.id
            ),
            Err(e) => eprintln!("[cloud] ⚠ 实例 {} TLS 证书生成失败（{e}），推理走明文 HTTP", instance.id),
        }
    }

    // 4d-3. 模型静态加密密钥（P2，2026-11-18）：与证书同目录，600 权限，
    // 32 字节随机（openssl rand -hex 32 → AES-256 密钥）。
    // 幂等：已存在则跳过；失败不阻断（加密步骤会跳过）。
    let model_key_cmd = "mkdir -p /home/deploy/mangosteen/tls; \
        if [ ! -f /home/deploy/mangosteen/tls/.model_key ]; then \
          (openssl rand -hex 32 > /home/deploy/mangosteen/tls/.model_key 2>/dev/null || \
           head -c 32 /dev/urandom | od -An -tx1 | tr -d ' \\n' > /home/deploy/mangosteen/tls/.model_key); \
        fi; \
        chmod 600 /home/deploy/mangosteen/tls/.model_key 2>/dev/null || true; \
        chown {DEPLOY_USER}:{DEPLOY_USER} /home/deploy/mangosteen/tls/.model_key 2>/dev/null || true; \
        echo model-key-ready";
    let model_key_cmd = model_key_cmd.replace("{DEPLOY_USER}", DEPLOY_USER);
    match mangosteen_platform::remote::ssh_exec(&target, &model_key_cmd, 20) {
        Ok(out) if out.contains("model-key-ready") => {
            eprintln!("[cloud] ✓ 实例 {} 模型加密密钥已就绪", instance.id);
        }
        _ => eprintln!(
            "[cloud] ⚠ 实例 {} 模型加密密钥生成失败（模型加密将跳过）",
            instance.id
        ),
    }

    // 4e. 远端主机加固（2026-11-17 用户裁决，root 身份执行）。
    //
    // ⚠️ 平台现实：优云智算实例是 Docker 容器——/proc/sys 只读（swappiness/
    // core_pattern 不可改）、mount 需 CAP_SYS_ADMIN（tmpfs 不可挂）。这些
    // 内核层加固由厂商宿主机保证，容器内尝试会静默失败。容器内可做的：
    // 1. /dev/shm tmpfs 验证（容器宿主预挂的内存盘，可写）——llama-server
    //    启动时 TMPDIR 指向它（start_llama_server_with_key），推理临时
    //    文件只进内存；
    // 2. 尝试性加固（失败仅降级）：swapoff/swappiness/core_pattern——
    //    裸机或特权容器上会生效，容器上静默跳过。
    let host_harden_cmd = "swapoff -a 2>/dev/null || true; \
        sysctl -w vm.swappiness=0 >/dev/null 2>&1 || true; \
        (echo '|/bin/false' > /proc/sys/kernel/core_pattern 2>/dev/null) || \
        (sysctl -w 'kernel.core_pattern=|/bin/false' >/dev/null 2>&1) || true; \
        mkdir -p {shm_tmp} 2>/dev/null && chown {DEPLOY_USER}:{DEPLOY_USER} {shm_tmp} 2>/dev/null || true; \
        printf 'harden: virt=%s shm=%s\\n' \
          \"$(systemd-detect-virt 2>/dev/null || echo unknown)\" \
          \"$(touch {shm_tmp}/.w 2>/dev/null && echo writable && rm -f {shm_tmp}/.w || echo unavailable)\""
        .replace("{shm_tmp}", "/dev/shm/mangosteen")
        .replace("{DEPLOY_USER}", DEPLOY_USER);
    match mangosteen_platform::remote::ssh_exec_with_sudo(&target, &host_harden_cmd, 20) {
        Ok(out) => eprintln!("[cloud] ✓ 实例 {} 加固检查：{}", instance.id, out.trim()),
        Err(e) => eprintln!(
            "[cloud] ⚠ 实例 {} 加固检查失败（安全降级，不影响部署）：{}",
            instance.id, e
        ),
    }

    // P0/P1 SSH host key 钉扎（2026-11-19）：引导成功时 ssh-keyscan
    // 记录实例指纹到 {config_dir}/ssh_known_hosts——此后 base_opts 用
    // StrictHostKeyChecking=yes + 钉扎文件强校验（防中间人，指纹不符
    // 即拒连）。失败仅告警（降级 accept-new 旧行为）。
    let host = target.host.clone();
    let port = target.port;
    let kh_file = mangosteen_platform::ssh::pinned_known_hosts_path();
    match pin_known_hosts(&host, port, &kh_file, &instance.id) {
        Ok(()) => eprintln!(
            "[cloud] ✓ 实例 {} SSH host key 已钉扎（指纹不符将拒连）",
            instance.id
        ),
        Err(e) => eprintln!(
            "[cloud] ⚠ 实例 {} SSH host key 钉扎降级（{e}；后续连接走 accept-new）：{}",
            instance.id, e
        ),
    }
    Ok(target)
}

/// 执行一次 ssh-keyscan，返回原始 stdout 字节。
///
/// 抽出为独立函数便于测试：测试用 mock 注入替代命令执行。
fn run_ssh_keyscan(
    host: &str,
    port: u16,
    key_types: &str,
    timeout_secs: u64,
) -> std::io::Result<Vec<u8>> {
    let out = std::process::Command::new("ssh-keyscan")
        .args([
            "-T",
            &timeout_secs.to_string(),
            "-t",
            key_types,
            "-p",
            &port.to_string(),
            host,
        ])
        .output()?;
    Ok(out.stdout)
}

/// 检查 keyscan 输出是否包含指定 key 类型的条目。
fn has_key_type(stdout: &[u8], key_type: &str) -> bool {
    String::from_utf8_lossy(stdout)
        .lines()
        .any(|l| l.contains(key_type))
}

/// 将 keyscan 原始输出规范化为 known_hosts 行（统一 host 字段格式）。
///
/// ssh-keyscan 对非 22 端口输出 `[host]:port`，对 22 端口输出裸 `host`。
/// 历史文件里可能存在另一种格式的旧条目，必须统一改写为目标规范，
/// 避免新旧格式并存导致 ssh 客户端按序匹配到旧指纹。
///
/// 目标规范：port==22 → 裸 host；port!=22 → `[host]:port`。
fn normalize_keyscan_output(stdout: &[u8], host: &str, port: u16) -> String {
    let target_host_field = if port == 22 {
        host.to_string()
    } else {
        format!("[{host}]:{port}")
    };
    String::from_utf8_lossy(stdout)
        .lines()
        .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
        .map(|l| {
            // ssh-keyscan 行格式：`<host_field> <key_type> <key_data>`
            // 统一改写首字段为 target_host_field。
            let mut parts = l.splitn(3, ' ');
            let _old_host = parts.next();
            let key_type = parts.next().unwrap_or("");
            let key_data = parts.next().unwrap_or("");
            format!("{target_host_field} {key_type} {key_data}\n")
        })
        .collect()
}

/// 将新 keyscan 行与旧 known_hosts 内容合并（去重同 host:port 旧行）。
fn merge_known_hosts(old_content: &str, new_lines: &str, host: &str, port: u16) -> String {
    let hostpat = format!("[{host}]:{port}");
    let canonical_hostpat = if port == 22 {
        host.to_string()
    } else {
        hostpat.clone()
    };
    // 覆盖式：先删同 host:port 旧行（实例被厂商重建后 host key
    // 会变——append 会让 known_hosts 按序匹配旧指纹先失败拒连）。
    // 同时清理 host 与 [host]:port 两种规范——ssh-keyscan 对非 22
    // 端口输出 [host]:port，22 端口输出裸 host；历史文件里可能
    // 两种格式并存，必须都删干净，否则旧指纹会抢先匹配导致
    // strict checking 失败（实测：`ssh-keygen -F` 按格式查不到
    // 对方条目，但 ssh 客户端按序匹配先到先得）。
    let old_lines: Vec<String> = old_content
        .lines()
        .filter(|l| {
            let hp = l.split(' ').next().unwrap_or("");
            hp != host && hp != hostpat.as_str() && hp != canonical_hostpat.as_str()
        })
        .map(|l| format!("{l}\n"))
        .collect();
    let mut content = old_lines.concat();
    content.push_str(new_lines);
    content
}

/// SSH host key 钉扎主流程：keyscan → 校验 ED25519 → 合并 → 写文件。
///
/// 返回 `Ok(())` 表示钉扎成功（含降级告警路径）；`Err` 表示 keyscan
/// 完全失败（无输出），调用方应降级为 accept-new。
fn pin_known_hosts(
    host: &str,
    port: u16,
    kh_file: &std::path::Path,
    instance_id: &str,
) -> MnResult<()> {
    // 第一次 keyscan：请求所有常见算法，超时 10s（多算法并行握手需要更长时间）
    let mut stdout =
        run_ssh_keyscan(host, port, "rsa,ecdsa,ed25519", 10).map_err(|e| MnError::Network {
            stage: "ssh-keyscan".into(),
            reason: format!("实例 {instance_id}：{e}"),
        })?;

    // 若未获取到 ED25519，专项重试（只扫 ed25519）
    if !has_key_type(&stdout, "ssh-ed25519") {
        eprintln!(
            "[cloud] ⚠ 实例 {instance_id} ssh-keyscan 未获取到 ED25519 host key，尝试专项重试"
        );
        if let Ok(retry_stdout) = run_ssh_keyscan(host, port, "ed25519", 10) {
            if has_key_type(&retry_stdout, "ssh-ed25519") {
                // 合并重试结果（追加到首次结果后）
                let mut merged = stdout;
                merged.extend_from_slice(&retry_stdout);
                stdout = merged;
            }
        }
    }

    if stdout.is_empty() {
        return Err(MnError::Network {
            stage: "ssh-keyscan".into(),
            reason: format!("实例 {instance_id}：keyscan 无输出"),
        });
    }

    // 若仍无 ED25519，告警但继续（不阻断部署）
    if !has_key_type(&stdout, "ssh-ed25519") {
        eprintln!(
            "[cloud] ⚠ 实例 {instance_id} sshd 未部署 ED25519 host key，后续连接将走 accept-new 降级"
        );
    }

    let normalized = normalize_keyscan_output(&stdout, host, port);
    let old_content = std::fs::read_to_string(kh_file).unwrap_or_default();
    let merged = merge_known_hosts(&old_content, &normalized, host, port);

    std::fs::write(kh_file, merged).map_err(|e| MnError::Network {
        stage: "写入 known_hosts".into(),
        reason: format!("实例 {instance_id}：{e}"),
    })?;

    let _ = mangosteen_platform::fs::set_permissions_mode(kh_file, 0o600);
    Ok(())
}

/// sshd 加固命令（写入 sshd_config.d + 校验 + reload）。
///
/// 抽出为纯函数：bootstrap 内联加固（root 密码 target）与
/// `harden_sshd_after_node_config`（deploy + su）共用同一份命令，
/// 避免两处漂移。
fn sshd_harden_cmd() -> String {
    "mkdir -p /etc/ssh/sshd_config.d && \
        printf '%s\\n' \
          'PermitRootLogin no' \
          'PasswordAuthentication no' \
          'KbdInteractiveAuthentication no' \
          > /etc/ssh/sshd_config.d/99-mangosteen.conf && \
        chmod 600 /etc/ssh/sshd_config.d/99-mangosteen.conf && \
        sshd -t && \
        (systemctl reload ssh 2>/dev/null || systemctl reload sshd 2>/dev/null || \
         kill -HUP $(pgrep -o -x sshd) 2>/dev/null || true)"
        .to_string()
}

/// 设备配置完成后执行 sshd 加固（2026-11-17 用户裁决：不过早禁用
/// root 密码登录——设备配置期间依赖安装/故障修复可能还需要它）。
///
/// ## 2026-12-02 改造：root 密钥通道 → deploy + su 提权
///
/// 旧实现用 `root_key_target_on`（root 密钥）执行加固——但 bootstrap
/// 已把加固前移到 deploy 密钥验证后，`PermitRootLogin no` 使 root 密钥
/// 通道失效。本函数改为经 **deploy 密钥 target + `ssh_exec_with_sudo`**
/// （su -c，root 密码经 stdin）执行：deploy 密钥登录不受影响，
/// su 用 `privilege_password`（root 密码）经 stdin 提权。
///
/// 调用方需保证传入的 `deploy_target` 已带 `privilege_password`
/// （`deploy_key_target` 产物天然带，来自 `instance.network.ssh_password`）。
/// 密码不可得时 `ssh_exec_with_sudo` 直接返回错误——
/// 调用方按「安全降级不阻断」处理。
pub fn harden_sshd_after_node_config(
    deploy_target: &mangosteen_platform::remote::SshTarget,
) -> MnResult<()> {
    let ssh_host = &deploy_target.host;

    // swap 处理已移除（2026-12-03 用户裁决）：llama.cpp 不主动关闭系统 swap，
    // mlock 由用户通过配置 local.mlock 显式开启（默认 false）。原 swap 关闭
    // 分支及引擎专属说明一并清除，避免硬编码引擎造成误导。
    mangosteen_platform::remote::ssh_exec_with_sudo(deploy_target, &sshd_harden_cmd(), 30)?;
    // 加固语义（2026-11-17 用户裁决最终版）：root 的密码与密钥**全部**
    // 禁止（PermitRootLogin no 拒绝一切 root 登录方式），实例上唯一
    // 登录通道 = deploy 密钥认证。root 密码仅存内存（instance.network
    // .ssh_password），供 ssh_exec_with_sudo 的 su 提权使用。
    eprintln!(
        "[cloud] ✓ 实例 {} sshd 加固完成：root 密码与密钥均已禁用，仅保留 deploy 密钥认证（su 提权可用）",
        mangosteen_platform::privacy::redact_node(ssh_host, 22)
    );
    Ok(())
}

/// 引导失败的错误上下文包装（阶段名 + 原始错误）。
fn describe_bootstrap_error(instance: &Instance, stage: &str, e: &MnError) -> MnError {
    MnError::Network {
        stage: format!("deploy 引导 / {stage}"),
        reason: format!("实例 {}：{e}", instance.id),
    }
}

/// 探测 root 密钥是否已可用（引导后运维通道，幂等判断）。
#[allow(dead_code)]
fn root_key_target(instance: &Instance) -> Option<mangosteen_platform::remote::SshTarget> {
    let host = instance.network.ssh_host.clone()?;
    let port = instance.network.ssh_port.unwrap_or(22);
    root_key_target_on(&host, port)
}

/// root 密钥 target（host/port 版，供 DeviceTarget/ProvisionedResources
/// 等无 Instance 的调用路径使用）。
fn root_key_target_on(host: &str, port: u16) -> Option<mangosteen_platform::remote::SshTarget> {
    let key = mangosteen_platform::remote::default_identity_key()?;
    let probe = mangosteen_platform::remote::SshTarget {
        host: host.to_string(),
        port,
        user: "root".to_string(),
        password: None,
        privilege_password: None,
        identity_file: Some(key),
    };
    if mangosteen_platform::remote::ssh_key_auth_ok(&probe) {
        Some(probe)
    } else {
        None
    }
}

fn vendor_password_target(
    instance: &Instance,
    _config: &OrchestratorConfig,
) -> MnResult<mangosteen_platform::remote::SshTarget> {
    let host = instance
        .network
        .ssh_host
        .clone()
        .ok_or_else(|| MnError::Network {
            stage: "读取 SSH 信息".to_string(),
            reason: format!(
                "服务商 {} 未返回实例 {} 的 SSH 地址",
                instance.provider, instance.id
            ),
        })?;
    let port = instance.network.ssh_port.unwrap_or(22);
    // P0-1（2026-11-19）：密码来自 instance.network.ssh_password（内存，
    // restore_login_credential 设的随机值）——不再硬编码固定密码。
    // 存量未加固实例若 describe 无密码（厂商不回传）：返回错误由调用方
    // 降级处理（deploy 引导失败时重新重置）。
    let password = instance
        .network
        .ssh_password
        .clone()
        .filter(|p| !p.trim().is_empty());

    Ok(mangosteen_platform::remote::SshTarget {
        host,
        port,
        user: "root".to_string(),
        privilege_password: password.clone(),
        password,
        identity_file: None,
    })
}
