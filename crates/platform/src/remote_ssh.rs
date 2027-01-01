//! SSH 执行与密钥管理（拆分自 remote.rs）。
use super::*;

// ------------------------------------------------------------------ SSH 执行
//
// 云端 llama.cpp 链路需要「在远端跑命令、把模型传上去」。这两件事都只能
// 走 SSH，而 SSH 的密码认证没有命令行参数，只能靠 `SSH_ASKPASS`
// （OpenSSH 8.4+ 的 `SSH_ASKPASS_REQUIRE=force` 才允许无 tty 时使用）。

use std::path::PathBuf;

/// SSH 目标。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SshTarget {
    /// 主机（域名或 IP）
    pub host: String,
    /// 端口
    pub port: u16,
    /// 用户
    pub user: String,
    /// 密码（`None` 表示走密钥/agent）。**仅用于 SSH 登录认证**——
    /// 密钥认证场景必须为 `None`，否则 `base_opts` 会禁用公钥认证。
    pub password: Option<String>,
    /// 提权密码（`su -c` 经 stdin 喂给 root 的密码）。
    ///
    /// 与 `password` 分离的原因：deploy 用户走**密钥认证**登录
    /// （`password=None`），但提权需要 root 密码——`password` 字段
    /// 不能同时承担两种语义（设了会触发 askpass + 禁用公钥）。
    ///
    /// - 云端 deploy target：`privilege_password = instance.network.ssh_password`
    ///   （root 密码，厂商下发或 restore_login_credential 重置值）。
    /// - 自建设备 key_target：`privilege_password = target.password`
    ///   （用户登录密码，若该用户是 root 或有 su 权限则可用）。
    ///
    /// `base_opts`/`write_askpass` 不读此字段——它只被
    /// [`ssh_exec_with_sudo`] 的 stdin 提权分支消费。
    pub privilege_password: Option<String>,
    /// 已安装到远端后的本地私钥路径；为空时使用 ssh 默认密钥/agent。
    pub identity_file: Option<PathBuf>,
}

impl SshTarget {
    /// 仅删除本次目标节点的 known_hosts 指纹，不影响其他 SSH 主机。
    fn remove_known_host_entry(&self) -> MnResult<()> {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .ok_or_else(|| MnError::config("HOME", "无法确定本机 HOME 目录"))?;
        let known_hosts = home.join(".ssh").join("known_hosts");
        if !known_hosts.is_file() {
            return Ok(());
        }
        let host = if self.port == 22 {
            self.host.clone()
        } else {
            format!("[{}]:{}", self.host, self.port)
        };
        let status = Command::new("ssh-keygen")
            .args(["-f"])
            .arg(&known_hosts)
            .args(["-R", &host])
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .status()
            .map_err(|e| MnError::Network {
                stage: "清理 SSH 主机指纹".to_string(),
                reason: format!("无法执行 ssh-keygen：{e}"),
            })?;
        if !status.success() {
            return Err(MnError::Network {
                stage: "清理 SSH 主机指纹".to_string(),
                reason: format!("无法清理目标节点 {} 的 known_hosts 记录", host),
            });
        }
        Ok(())
    }

    /// SSH ControlMaster 复用套接字路径（Unix only）。
    ///
    /// 按 `host:port:user` 生成稳定短哈希，避免不同目标互相串连；
    /// Unix domain socket 路径超过 100 字节时放弃复用（防超长路径失败）。
    ///
    /// 不能放在 `config_dir` 下：macOS 上是 `~/Library/Application Support/...`，
    /// 含空格会让 OpenSSH 解析 `-o ControlPath=...` 时报
    /// `keyword controlpath extra arguments at end of line`。改放用户私有临时目录
    /// （macOS 的 `$TMPDIR` 天然按用户隔离），并满足两项约束：
    /// 1. 路径不能含空白；
    /// 2. macOS `sun_path` 上限 104 字节，且 ssh 创建 listener 时会在路径后
    ///    追加 `.XXXXXXXXXXXXXXXX`（17 字节），因此基础路径必须留出后缀余量。
    #[cfg(unix)]
    fn control_path(&self) -> Option<PathBuf> {
        let base = std::env::temp_dir();
        if base.to_string_lossy().chars().any(char::is_whitespace) {
            return None;
        }
        let mut hash: u64 = 0xcbf29ce484222325;
        let key = format!(
            "{}:{}:{}:{}",
            std::env::var("HOME").unwrap_or_default(),
            self.host,
            self.port,
            self.user
        );
        for b in key.bytes() {
            hash ^= b as u64;
            hash = hash.wrapping_mul(0x100000001b3);
        }
        let path = base.join(format!("m-{hash:016x}.sock"));
        ((path.as_os_str().len() + 18) <= 103).then_some(path)
    }

    /// 生成一个临时 askpass 脚本，返回它连同密码 sidecar。
    ///
    /// 实际形态由平台层决定（`crate::ssh`）：macOS/Linux 是
    /// `#!/bin/sh` 脚本，Windows 是 `.cmd` 批处理。上层不能假设 `/bin/sh` 存在。
    /// 调用方必须在命令结束后**立刻** `cleanup()`——明文密码不该在临时目录里多留一秒。
    fn write_askpass(&self) -> MnResult<Option<crate::ssh::Askpass>> {
        let Some(pw) = self.password.as_deref() else {
            return Ok(None);
        };
        let tag = format!("{}-{}", std::process::id(), crate::time::now_unix_millis());
        crate::ssh::write_askpass(&tag, Some(pw))
    }

    /// 公共 ssh 选项。
    fn base_opts(&self) -> Vec<String> {
        // P0/P1 SSH host key 钉扎（2026-11-19）：mangosteen 引导过的实例
        // 指纹在 {config_dir}/ssh_known_hosts——用钉扎文件 + 严格校验
        // （指纹不符即拒连，防中间人）。文件不存在（未引导/旧实例）降级
        // 旧行为：/dev/null + accept-new（兼容，首次连接窗口仍存在）。
        //
        // P0-b 精准自愈（2026-12-27）：旧实现在进程首次调用 base_opts 时
        // 就无条件备份并清空整个钉扎文件、全程 accept-new，导致 P0 钉扎
        // 形同虚设，多实例/端口复用时还会互相踩踏。现在只在 StrictHostKeyChecking=yes
        // **实际失败**后按 `[host]:port` 精准移除该目标的旧条目，并仅对
        // 该目标用 accept-new 重钉扎一次；其它主机始终保持严格校验。
        let pinned = crate::ssh::pinned_known_hosts_path();
        let (hostkey_opt, known_opt) = if pinned.is_file() {
            if is_hostkey_healed(&self.host, self.port) {
                (
                    "StrictHostKeyChecking=accept-new".to_string(),
                    format!("UserKnownHostsFile={}", pinned.display()),
                )
            } else {
                (
                    "StrictHostKeyChecking=yes".to_string(),
                    format!("UserKnownHostsFile={}", pinned.display()),
                )
            }
        } else {
            (
                "StrictHostKeyChecking=accept-new".to_string(),
                // 丢弃式的 known_hosts 路径是平台差异：Unix 是 /dev/null，
                // Windows 是 NUL。写死 /dev/null 会让 OpenSSH for Windows
                // 把它当成相对路径去创建文件而报错。
                format!("UserKnownHostsFile={}", crate::ssh::null_device_path()),
            )
        };
        let mut a = vec![
            "-o".to_string(),
            hostkey_opt,
            "-o".to_string(),
            known_opt,
            // P0-1 exec 通道密码套件 pin（2026-11-19）：与 net.rs 隧道
            // 同款锁定——此前隧道已 pin 但 exec 通道（部署/停止/探活
            // 全部走这里）未 pin，降级面不对称。RekeyLimit 长会话定期
            // 重换密钥（隧道同款口径 1G/1h）。
            "-o".to_string(),
            "Ciphers=chacha20-poly1305@openssh.com,aes256-gcm@openssh.com".to_string(),
            "-o".to_string(),
            "MACs=hmac-sha2-256-etm@openssh.com".to_string(),
            "-o".to_string(),
            "KexAlgorithms=curve25519-sha256".to_string(),
            "-o".to_string(),
            "RekeyLimit=1G 1h".to_string(),
            // 丢弃主机指纹时，OpenSSH 会把首次连接提示写到
            // stderr；这是正常现象，但会污染远端命令错误信息。
            "-o".to_string(),
            "LogLevel=ERROR".to_string(),
            "-o".to_string(),
            // 连接超时 5s + 内部重试 2 次：实例不可达时快速失败
            // （实测：手动关闭节点后 SSH 探测会把 stop/deploy 拖成假死）。
            // 「可达但被远端断链」由应用层重试覆盖。
            "ConnectTimeout=5".to_string(),
            // 连接级重试：厂商 SSH 入口是共享转发网关，转发重建期间会
            // 出现「连上即被关闭」和「端口拒绝」的秒级窗口。这组参数让
            // ssh 在建立 TCP 连接阶段自己重试，与应用层重试形成双保险
            // （应用层还负责被远端关闭之后的重新建连）。
            "-o".to_string(),
            "ConnectionAttempts=2".to_string(),
            // 应用层保活：长命令（apt-get、解压、启动等待循环）可能几十秒
            // 没有任何输出，中间 NAT/网关会把静默连接掐掉。SSP 每 15 秒发
            // 一次心跳，连续 4 次无响应才判定断连——既保活又能及时发现真断。
            "-o".to_string(),
            "ServerAliveInterval=15".to_string(),
            "-o".to_string(),
            "ServerAliveCountMax=4".to_string(),
            "-o".to_string(),
            "TCPKeepAlive=yes".to_string(),
            "-p".to_string(),
            self.port.to_string(),
        ];
        if let Some(identity) = &self.identity_file {
            a.push("-i".to_string());
            a.push(identity.display().to_string());
            a.push("-o".to_string());
            a.push("IdentitiesOnly=yes".to_string());
            // BatchMode（2026-11-18 压测修复）：密钥 target 必须非交互。
            // 网关后台进程无 tty，密钥认证失败时 ssh 会试图从 stdin 读
            // 密码——stdin 是命令本体/管道，读不到就永远挂住（实测：
            // 压测每轮 unload 卡 192s，8 个 HTTP worker 全被占死）。
            a.push("-o".to_string());
            a.push("BatchMode=yes".to_string());
            a.push("-o".to_string());
            a.push("PreferredAuthentications=publickey".to_string());
        }
        if self.password.is_some() {
            a.push("-o".to_string());
            a.push("PreferredAuthentications=keyboard-interactive,password".to_string());
            a.push("-o".to_string());
            a.push("PasswordAuthentication=yes".to_string());
            a.push("-o".to_string());
            a.push("KbdInteractiveAuthentication=yes".to_string());
            a.push("-o".to_string());
            a.push("PubkeyAuthentication=no".to_string());
        }
        // SSH 连接复用：厂商 SSH 入口建连常需 4~11s，一次部署内十余条短命令
        // 若逐条新建连接会白耗 40~50s。仅对密钥认证目标启用（密码认证依赖
        // askpass 脚本生命周期，不复用）；ControlPersist=60s 让短命 CLI 进程
        // 间也能复用，超时自动退出，避免实例重建/指纹轮换后长期持有旧连接。
        #[cfg(unix)]
        if self.identity_file.is_some() {
            if let Some(path) = self.control_path() {
                a.push("-o".to_string());
                a.push("ControlMaster=auto".to_string());
                a.push("-o".to_string());
                a.push(format!("ControlPath={}", path.display()));
                a.push("-o".to_string());
                a.push("ControlPersist=60".to_string());
            }
        }
        a
    }
}

/// 生成「把公钥幂等追加到远端 authorized_keys」的远端命令。
///
/// ## 为什么是幂等的
///
/// 同一台机器重复部署、或用户手动装过公钥时，直接 `>>` 会把同一行
/// 反复追加，authorized_keys 越来越长。用 `grep -qxF` 做整行精确匹配，
/// 命中就跳过，保证「装过一次就不会有第二行」。
///
/// ## 为什么不用 ssh-copy-id
///
/// 它是 shell 脚本，内部会再 fork `cat`/`ssh-add` 取身份列表；macOS 对
/// 子进程有策略拦截（`Brokered program policy check unavailable`），
/// 一旦 `GET_ID` 求值为空就报 `ERROR: No identities found` 退出 1——
/// 与调用方参数无关，无法通过调参规避。改成只用 ssh 一条链路。
pub(crate) fn authorized_keys_append_cmd(pub_text: &str) -> String {
    format!(
        "mkdir -p ~/.ssh && chmod 700 ~/.ssh && \
         touch ~/.ssh/authorized_keys && chmod 600 ~/.ssh/authorized_keys && \
         grep -qxF '{pub_text}' ~/.ssh/authorized_keys || \
         printf '%s\\n' '{pub_text}' >> ~/.ssh/authorized_keys"
    )
}

/// 在节点配置环境中安装 SSH 公钥；调用方负责按节点生命周期重试。
///
/// ## 顺序（每一步都不能省）
///
/// 1. **先探测免密登录**：公钥可能早就装过（同节点重复部署、或用户手动
///    `ssh-copy-id` 过）。此时直接返回密钥，绝不能再装一次——
///    重复安装不仅多余，还会踩 `ssh-copy-id` 的「All keys were skipped」
///    分支（退出码 0 但没有 added 标记），旧实现会把它误判成失败。
/// 2. 没有免密才安装。**不用 `ssh-copy-id`**：它是 shell 脚本，内部会
///    再 fork `cat`/`ssh-add` 取身份列表；macOS 对子进程有策略拦截
///    （`Brokered program policy check unavailable`），一旦 `GET_ID`
///    求值为空就直接 `ERROR: No identities found` 退出 1——
///    与我们自己的参数无关，无法通过调参规避。
///    改成「本地读公钥 → ssh 追加到远端 authorized_keys」这条只用
///    ssh 一条链路的方式，行为完全可控。
/// 3. **本机 SSH 用户目录（`~/.ssh`）**。
///
/// Windows 没有 `HOME`，必须回退到 `USERPROFILE`；两者都取不到就明确报错，
/// 而不是默默把密钥生成到进程的当前目录。
fn ssh_home_dir() -> MnResult<PathBuf> {
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .ok_or_else(|| MnError::config("HOME", "无法确定本机用户主目录"))?;
    let dir = home.join(".ssh");
    std::fs::create_dir_all(&dir)
        .map_err(|e| MnError::io(format!("创建 SSH 目录 {}", dir.display()), &e))?;
    Ok(dir)
}

/// 本机默认私钥路径（独立密钥优先，2026-11-17 用户裁决）。
///
/// 优先级：`~/.ssh/mangosteen_ed25519`（独立部署密钥）→ 旧版
/// `~/.ssh/id_ed25519`（存量实例兼容——其 authorized_keys 里是旧公钥）。
///
/// **不**保证文件存在；只用于「尝试用已有密钥登录」的探测场景。
pub fn default_identity_key() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))?;
    let ssh_dir = PathBuf::from(home).join(".ssh");
    let dedicated = ssh_dir.join("mangosteen_ed25519");
    if dedicated.is_file() {
        return Some(dedicated);
    }
    let legacy = ssh_dir.join("id_ed25519");
    legacy.is_file().then_some(legacy)
}

/// 返回本机默认可用的 ed25519 私钥路径，不存在时用 `ssh-keygen` 无交互生成。
///
/// 密钥是「装一次、长期复用」的：后续所有 SSH 都走密钥认证，不再需要密码。
/// 生成时 `-N ""` 表示空口令——隧道与自动化命令无人值守，带口令的密钥
/// 会在 ssh 启动时卡在交互输入上。
fn ensure_identity_key() -> MnResult<PathBuf> {
    let ssh_dir = ssh_home_dir()?;
    // 独立密钥 mangosteen_ed25519（safety 加固）：与日常 git/办公密钥分离，
    // 丢失只影响 mangosteen 一个应用，可单独吊销。
    // 兼容旧版：若 mangosteen_ed25519 不存在但 id_ed25519 存在，优先用旧的
    // （避免已部署实例的公钥失配）；都没有则生成新密钥。
    let key = ssh_dir.join("mangosteen_ed25519");
    let pub_key = ssh_dir.join("mangosteen_ed25519.pub");
    if key.is_file() && pub_key.is_file() {
        return Ok(key);
    }
    // 兼容旧版 id_ed25519
    let legacy_key = ssh_dir.join("id_ed25519");
    let legacy_pub = ssh_dir.join("id_ed25519.pub");
    if legacy_key.is_file() && legacy_pub.is_file() {
        eprintln!("[ssh] 使用兼容旧版 id_ed25519（建议迁移到 mangosteen_ed25519）");
        return Ok(legacy_key);
    }
    let status = Command::new("ssh-keygen")
        .args(["-q", "-t", "ed25519", "-N", "", "-f"])
        .arg(&key)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .status()
        .map_err(|e| MnError::Network {
            stage: "生成 SSH 密钥".to_string(),
            reason: e.to_string(),
        })?;
    if !status.success() || !key.is_file() || !pub_key.is_file() {
        return Err(MnError::Network {
            stage: "生成 SSH 密钥".to_string(),
            reason: "本机没有默认公钥且 ssh-keygen 无法无交互生成密钥".to_string(),
        });
    }
    // SSH 管道加固 D（2026-11-19）：密钥文件权限收紧——目录 700、
    // 私钥 600（ssh-keygen 默认 644 私钥过宽；同机其他用户/进程可读）。
    // 失败仅告警（权限收紧失败不应阻断密钥可用）。
    let ssh_dir = ssh_dir_of(&key);
    for (path, mode) in [(ssh_dir, 0o700u32), (key.clone(), 0o600u32)] {
        if let Err(e) = crate::fs::set_permissions_mode(&path, mode) {
            eprintln!("[ssh] ⚠ 密钥权限收紧失败（{}）：{e}", path.display());
        }
    }
    Ok(key)
}

/// 取密钥所在目录（父目录）。
fn ssh_dir_of(key: &std::path::Path) -> std::path::PathBuf {
    key.parent().map(|p| p.to_path_buf()).unwrap_or_default()
}

pub fn install_ssh_copy_id(target: &SshTarget) -> MnResult<PathBuf> {
    let key = ensure_identity_key()?;
    // 公钥 = 私钥名 + `.pub`，用拼接表达这个语义（与 with_extension 结果一致）
    let pub_key = PathBuf::from(format!("{}.pub", key.display()));

    // ---- 步骤 1：公钥可能已装好，先探测，避免重复导入 ----
    //
    // 探测用「仅公钥认证」的独立 target：优先 password 那个会把
    // PubkeyAuthentication 关掉，永远探不出免密是否可用。
    //
    // 探测前先清掉该主机的旧指纹：云厂商的 IP 会被重新分配给别的机器，
    // 残留的 known_hosts 条目会让 ssh 因 host key 变更直接拒连，
    // 看起来像「公钥没装好」。
    let _ = target.remove_known_host_entry();
    let probe = SshTarget {
        host: target.host.clone(),
        port: target.port,
        user: target.user.clone(),
        password: None,
        privilege_password: None,
        identity_file: Some(key.clone()),
    };
    if ssh_exec(&probe, "true", 10).is_ok() {
        return Ok(key);
    }

    // ---- 步骤 2：安装公钥（ssh + cat，不依赖 ssh-copy-id 脚本） ----
    let pub_text = std::fs::read_to_string(&pub_key)
        .map_err(|e| MnError::io(format!("读取公钥 {}", pub_key.display()), &e))?;
    let pub_text = pub_text.trim();
    if pub_text.is_empty() {
        return Err(MnError::Network {
            stage: "安装 SSH 公钥".to_string(),
            reason: format!("公钥文件为空：{}", pub_key.display()),
        });
    }
    // 幂等追加：远端已有同一行就跳过，避免 authorized_keys 堆积重复项。
    // 用 grep -qxF 精确整行匹配；父目录与权限按 sshd 要求收紧。
    let remote_cmd = authorized_keys_append_cmd(pub_text);
    ssh_exec(target, &remote_cmd, 30)?;

    // 写入后给 sshd 一点时间重新读取 authorized_keys 与 sshd_config，
    // 避免立即探测时还未生效。
    std::thread::sleep(std::time::Duration::from_secs(2));

    // ---- 步骤 3：确认免密真的可用 ----
    //
    // 刚写入时 sshd 可能需要几秒才重新读取 authorized_keys，
    // 给足够的重试窗口；仍不通就明确失败。
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        match ssh_exec(&probe, "true", 5) {
            Ok(_) => return Ok(key),
            Err(e) => {
                if std::time::Instant::now() >= deadline {
                    return Err(MnError::Network {
                        stage: "安装 SSH 公钥".to_string(),
                        reason: format!(
                            "公钥已写入远端 {user}@{host}:{port} 的 authorized_keys，\
                             但仍无法免密登录：{e}。请检查远端 sshd 是否允许 \
                             PubkeyAuthentication、authorized_keys 权限是否为 600",
                            user = target.user,
                            host = target.host,
                            port = target.port
                        ),
                    });
                }
                std::thread::sleep(std::time::Duration::from_millis(500));
            }
        }
    }
}

/// 在远端执行一条命令，返回 stdout。
///
/// 命令用 `sh -c` 包一层，避免引号/管道在本地被解释成别的东西。
///
/// ## 为什么内置重试
///
/// 每条命令都是**全新的 SSH 连接**。云厂商的 SSH 入口是共享转发网关：
/// 实例重启/迁移、网关滚动更新期间会出现一段「连上即被远端关闭」的窗口
/// （`Connection closed by remote host`），紧跟着是转发重建中的
/// `Connection refused`。这属于秒级瞬时故障，重发一次通常就成功。
///
/// 判定规则：退出码 255 且 stderr 未命中认证/配置类关键词 → 可重试。
/// 认证失败（`Permission denied`）、host key 冲突、无法解析主机名是确定性
/// 失败，重试只会白等，立即报错。
///
/// 重试 5 次、退避 1s/2s/3s/4s：厂商网关重建转发通常需要数秒，
/// 只重试 3 次窗口太窄，实测仍会被穿透。
/// 检查远端是否有 GPU 进程在运行（通过 nvidia-smi）。
///
/// 返回 `Ok(true)` 表示有进程占用 GPU，`Ok(false)` 表示无进程，
/// `Err` 表示 nvidia-smi 不可用或查询失败。
pub fn has_gpu_processes(target: &SshTarget) -> MnResult<bool> {
    // 使用 nvidia-smi 查询 GPU 进程，仅输出进程数
    let cmd = "nvidia-smi --query-compute-apps=pid --format=csv,noheader 2>/dev/null | wc -l";
    let output = ssh_exec(target, cmd, 60)?;

    let count = output.trim().parse::<u32>().unwrap_or(0);
    Ok(count > 0)
}

/// 远端 GPU 活动三态（闲置止损辅助信号）。
///
/// `Unknown` 表示 SSH / `nvidia-smi` 不可用或非 NVIDIA 卡，
/// 上层必须保守观望，不允许据此自动关机。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GpuActivity {
    Busy,
    Idle,
    Unknown,
}

/// 单次 SSH 同时采集 GPU 利用率与计算进程数，返回三态快照。
///
/// 单次命令内完成两次查询并按节点缓存，避免多部署共享节点时重复 SSH。
/// 判据以**算力利用率**为准：任一卡 `utilization.gpu >= 5%` 即 `Busy`；
/// 利用率可解析且全部 <5% 即 `Idle`——vLLM / llama.cpp 加载权重后
/// compute app 会 7×24 常驻，绝不能仅凭「进程数 >0」判 Busy（否则永不回收）。
/// 利用率不可解析时进程数 0 判 `Idle`，其余 `Unknown`。
pub fn gpu_activity_snapshot(target: &SshTarget) -> GpuActivity {
    let cmd = "nvidia-smi --query-gpu=utilization.gpu --format=csv,noheader,nounits 2>/dev/null || true; \
               echo '---'; \
               nvidia-smi --query-compute-apps=pid --format=csv,noheader 2>/dev/null | wc -l";
    let Ok(output) = ssh_exec(target, cmd, 20) else {
        return GpuActivity::Unknown;
    };
    parse_gpu_activity(&output)
}

/// 解析 `gpu_activity_snapshot` 的双段输出（纯函数，便于单测）。
fn parse_gpu_activity(output: &str) -> GpuActivity {
    let Some((util_part, count_part)) = output.split_once("---") else {
        return GpuActivity::Unknown;
    };
    let mut saw_util = false;
    for line in util_part.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let Ok(util) = line.parse::<u32>() else {
            return GpuActivity::Unknown;
        };
        saw_util = true;
        if util >= 5 {
            return GpuActivity::Busy;
        }
    }
    let Ok(count) = count_part.trim().parse::<u32>() else {
        return GpuActivity::Unknown;
    };
    if saw_util {
        // 利用率有效：常驻推理进程不算算力在用。
        GpuActivity::Idle
    } else if count == 0 {
        GpuActivity::Idle
    } else {
        GpuActivity::Unknown
    }
}

#[cfg(test)]
mod gpu_activity_tests {
    use super::*;

    #[test]
    fn resident_process_with_zero_util_is_idle() {
        assert_eq!(parse_gpu_activity("0\n---\n1\n"), GpuActivity::Idle);
        assert_eq!(parse_gpu_activity("3\n0\n---\n2\n"), GpuActivity::Idle);
    }

    #[test]
    fn high_util_is_busy() {
        assert_eq!(parse_gpu_activity("0\n27\n---\n1\n"), GpuActivity::Busy);
    }

    #[test]
    fn missing_util_with_resident_process_is_unknown() {
        assert_eq!(parse_gpu_activity("\n---\n1\n"), GpuActivity::Unknown);
        assert_eq!(parse_gpu_activity("bad\n---\n0\n"), GpuActivity::Unknown);
        assert_eq!(parse_gpu_activity("nonsense"), GpuActivity::Unknown);
    }
}

/// SSH 快速探活：**单次连接、无应用层重试**。
///
/// ## 为什么不用 `ssh_exec`
///
/// `ssh_exec` 内置 5 轮重试（每轮 ConnectTimeout 15s × ConnectionAttempts 5），
/// 探活一次要耗 80 秒以上才返回失败——「不可达 → 强制重启」的决策被
/// 拖到重试窗口耗尽之后，用户看到的就是「SSH 失败但迟迟不重启」。
///
/// 探活的判定与**凭据无关**：连接层失败（超时/拒绝/重置）说明 TCP 都
/// 连不上，机器必然不可用；认证失败（Permission denied）说明 TCP 通了、
/// 机器活着——返回 `Err` 但调用方应把认证失败与连接失败区分开。
/// 密钥认证真实验证（deploy 引导幂等入口专用，2026-11-17 修复假阳性）。
///
/// 与 [`ssh_probe`] 的区别：ssh_probe 是**探活**语义——Permission denied
/// 也返回 true（机器活着即算通）；本函数只有**公钥认证成功**才返回 true。
///
/// 历史 bug：deploy_key_target 用 ssh_probe 做幂等判断——deploy 用户
/// 不存在时 sshd 同样应答 Permission denied，被误判为「密钥已就绪」，
/// 引导被跳过，deploy 密钥永远装不上（表现为「deploy 无法通过密钥
/// 登录」，而日志却显示「密钥认证已就绪」）。
pub fn ssh_key_auth_ok(target: &SshTarget) -> bool {
    ssh_exec_once_opts(
        target,
        "true",
        &[
            "-o",
            "BatchMode=yes",
            "-o",
            "PreferredAuthentications=publickey",
        ],
        15,
    )
    .is_ok()
}

pub fn ssh_probe(target: &SshTarget, timeout_secs: u64) -> MnResult<bool> {
    // BatchMode=yes：探活必须非交互。password 为 None 时若不加，
    // sshd 要求密码认证会让前台 CLI 卡在 `root@host's password:` 提示。
    match ssh_exec_once_opts(target, "true", &["-o", "BatchMode=yes"], timeout_secs) {
        Ok(_) => Ok(true),
        Err(SshFailure::Transient(reason)) => {
            // 连接层失败：真不可达
            let _ = reason;
            Ok(false)
        }
        Err(SshFailure::Fatal(reason)) => {
            // 认证失败：机器活着，但当前凭据进不去——对探活而言也算「通」
            if reason.contains("Permission denied")
                || reason.contains("publickey")
                || reason.contains("password")
            {
                Ok(true)
            } else {
                Ok(false)
            }
        }
    }
}

pub fn ssh_exec(target: &SshTarget, cmd: &str, timeout_secs: u64) -> MnResult<String> {
    // 重试 2 次（总尝试 2）：连接层瞬时中断重发一次通常即可恢复；
    // 5 次会把「实例已关机/失联」的场景拖成数分钟假死（用户实测 stop
    // 卡在 SSH 重试上），而真正不可达的节点重试几次都一样。
    const MAX_ATTEMPTS: u32 = 2;
    let mut last: Option<SshFailure> = None;
    for attempt in 1..=MAX_ATTEMPTS {
        match ssh_exec_once(target, cmd, timeout_secs) {
            Ok(out) => return Ok(out),
            Err(f) => {
                let transient = matches!(f, SshFailure::Transient(_));
                last = Some(f);
                if !transient || attempt == MAX_ATTEMPTS {
                    break;
                }
                // 1s / 2s / 3s / 4s 退避：厂商网关重建转发通常要数秒，
                // 退避太短会在同一个故障窗口里连续撞墙。
                let wait = std::time::Duration::from_secs(attempt as u64);
                eprintln!(
                    "[ssh] 连接层中断（第 {attempt}/{MAX_ATTEMPTS} 次），{}s 后重试：{}",
                    wait.as_secs(),
                    match &last {
                        Some(SshFailure::Transient(r)) => r.as_str(),
                        _ => "",
                    }
                );
                std::thread::sleep(wait);
            }
        }
    }
    Err(match last {
        Some(SshFailure::Transient(reason)) => MnError::Network {
            stage: "远端执行命令".to_string(),
            reason: format!(
                "{reason}。已自动重试 {MAX_ATTEMPTS} 次仍中断，节点可能已失联（实例被回收/重启，\
                 或厂商网关持续限流），请到部署页确认节点状态后重试"
            ),
        },
        Some(SshFailure::Fatal(reason)) => MnError::Network {
            stage: "远端执行命令".to_string(),
            reason,
        },
        None => MnError::Network {
            stage: "远端执行命令".to_string(),
            reason: "未知失败".to_string(),
        },
    })
}

/// [`ssh_exec`] 的失败分类：决定能否安全重试。
enum SshFailure {
    /// 连接层中断（退出码 255 且无真实 stderr）。每条命令都是新连接，
    /// 重发不影响远端状态。
    Transient(String),
    /// 认证失败、远端命令非零退出等真实失败。重试无意义甚至有害。
    Fatal(String),
}

/// 带 stdin 的远程执行（safety 分支，改动点 2 的密钥注入载体）。
///
/// 与 [`ssh_exec`] 的差别：stdin 从 `Stdio::null()` 改为管道并写入
/// `input`，远端命令以 `cat > file` 形态消费。典型用途是把 API Key
/// 直接写进远端密钥文件——**密钥不出现在 argv、不出现在远端进程列表、
/// 不出现在任何日志**。不做重试：stdin 重放语义不明确，失败即报错。
pub fn ssh_exec_with_stdin(
    target: &SshTarget,
    cmd: &str,
    input: Vec<u8>,
    timeout_secs: u64,
) -> MnResult<()> {
    use std::io::Write as _;
    let askpass = target.write_askpass().map_err(|e| MnError::Network {
        stage: "远端执行命令".to_string(),
        reason: e.to_string(),
    })?;
    let mut args = target.base_opts();
    args.push(format!("{}@{}", target.user, target.host));
    args.push(cmd.to_string());

    // 关键：密码认证时设置 SSH_ASKPASS——否则 ssh 会从 stdin 读取密码
    // 提示的响应，而 stdin 里是密钥内容，认证失败导致远端命令根本没执行。
    // 与 ssh_exec_once_opts 保持一致（safety 实测：少了这段环境变量，
    // `cat > .llama_api_key` 静默失败，密钥文件不存在）。
    let mut command = Command::new(crate::ssh::ssh_binary_name());
    command
        .args(&args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(ap) = &askpass {
        command
            .env("SSH_ASKPASS", ap.script_arg())
            .env("SSH_ASKPASS_REQUIRE", "force");
        #[cfg(not(target_os = "windows"))]
        command.env("DISPLAY", ":0");
    }

    let mut child = command.spawn();
    let child = match &mut child {
        Ok(c) => c,
        Err(e) => {
            if let Some(ap) = &askpass {
                ap.cleanup();
            }
            return Err(MnError::Network {
                stage: "远端执行命令".to_string(),
                reason: format!("无法启动 ssh：{e}"),
            });
        }
    };
    // stdin 写入：密钥内容写入管道后关闭写端，ssh 转发 EOF 给远端命令。
    // （SSH_ASKPASS 已在 spawn 前设置，ssh 不会从 stdin 读密码响应）
    let write_result = child.stdin.take().map(|mut stdin| stdin.write_all(&input));
    let _ = write_result;
    drop(child.stdin.take());

    let deadline = Instant::now() + Duration::from_secs(timeout_secs);
    let out = loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                // 已退出：读取管道内剩余输出不会阻塞
                let mut so = String::new();
                let mut se = String::new();
                use std::io::Read as _;
                if let Some(mut o) = child.stdout.take() {
                    let _ = o.read_to_string(&mut so);
                }
                if let Some(mut e) = child.stderr.take() {
                    let _ = e.read_to_string(&mut se);
                }
                break (status, se);
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    break (std::process::ExitStatus::default(), String::new());
                }
                std::thread::sleep(Duration::from_millis(200));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                break (
                    std::process::ExitStatus::default(),
                    format!("wait 失败：{e}"),
                );
            }
        }
    };
    let (status, se) = out;
    if let Some(ap) = &askpass {
        ap.cleanup();
    }
    if status.success() {
        Ok(())
    } else {
        let tail: Vec<&str> = se
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with("Warning: Permanently added"))
            .rev()
            .take(8)
            .collect();
        Err(MnError::Network {
            stage: "远端执行命令".to_string(),
            reason: if tail.is_empty() {
                format!(
                    "`{}` 失败（退出码 {:?}），无 stderr",
                    truncate_cmd(cmd),
                    status.code()
                )
            } else {
                format!(
                    "`{}` 失败：{}",
                    truncate_cmd(cmd),
                    tail.into_iter().rev().collect::<Vec<_>>().join(" / ")
                )
            },
        })
    }
}

/// 带 stdin 且返回完整输出的远程执行：与 [`ssh_exec_with_stdin`] 逻辑一致，
/// 但把远端命令的 stdout/stderr 都返回，供 su 提权分支读取 su 的输出。
/// stdin 写入的内容会原样转发给远端命令（如 su 的密码）；**不做重试**。
fn ssh_exec_with_stdin_capture(
    target: &SshTarget,
    cmd: &str,
    input: Vec<u8>,
    timeout_secs: u64,
) -> MnResult<(std::process::ExitStatus, String, String)> {
    use std::io::{Read as _, Write as _};

    let askpass = target.write_askpass().map_err(|e| MnError::Network {
        stage: "远端执行命令".to_string(),
        reason: e.to_string(),
    })?;
    let mut args = target.base_opts();
    args.push(format!("{}@{}", target.user, target.host));
    args.push(cmd.to_string());

    let mut command = Command::new(crate::ssh::ssh_binary_name());
    command
        .args(&args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(ap) = &askpass {
        command
            .env("SSH_ASKPASS", ap.script_arg())
            .env("SSH_ASKPASS_REQUIRE", "force");
        #[cfg(not(target_os = "windows"))]
        command.env("DISPLAY", ":0");
    }

    let mut child = command.spawn().map_err(|e| MnError::Network {
        stage: "远端执行命令".to_string(),
        reason: format!("无法启动 ssh：{e}"),
    })?;
    let write_result = child.stdin.take().map(|mut stdin| stdin.write_all(&input));
    let _ = write_result;
    drop(child.stdin.take());

    let deadline = Instant::now() + Duration::from_secs(timeout_secs);
    let out = loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let mut so = String::new();
                let mut se = String::new();
                if let Some(mut o) = child.stdout.take() {
                    let _ = o.read_to_string(&mut so);
                }
                if let Some(mut e) = child.stderr.take() {
                    let _ = e.read_to_string(&mut se);
                }
                break (status, so, se);
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    break (
                        std::process::ExitStatus::default(),
                        String::new(),
                        String::new(),
                    );
                }
                std::thread::sleep(Duration::from_millis(200));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                break (
                    std::process::ExitStatus::default(),
                    String::new(),
                    format!("wait 失败：{e}"),
                );
            }
        }
    };
    if let Some(ap) = &askpass {
        ap.cleanup();
    }
    Ok(out)
}

/// 普通用户提权执行指令（su 提权）。
///
/// ## 使用场景
/// 远端 SSH 以普通用户（如 deploy）登录，安装系统依赖（curl/wget/aria2c/tar 等）
/// 需要 root 权限。此函数封装「提权」逻辑，供各调用方复用。
///
/// ## 提权策略
/// **su -c**（root 密码 su）：`privilege_password`/`password` 存在时，经 stdin
/// 传 root 密码。覆盖**无 sudo 命令/无 sudo 权限**的精简节点
/// （实测 deploy 用户无 sudo，但 `echo pass | su -c 'cmd'` 可正常提权）。
///
/// 故意**不再**走 sudo 路径（`sudo -n` 免密 sudo、`sudo -S` 密码 sudo）：
/// 精简节点通常不预装 sudo，且配置 NOPASSWD sudoers 会扩大提权面，存在
/// 安全风险。su -c 仅经 stdin 喂给 root 密码，密码不出现在 argv、不出现在
/// 远端进程列表、不写任何日志。
///
/// ## 密码源（2026-12-02）
///
/// 提权密码优先取 `privilege_password`（deploy 密钥登录场景的 root 密码），
/// 其次 `password`（自建设备密码登录场景，登录密码即提权密码）。
/// 两者都 None 时无法提权，直接返回错误。
///
/// ## 密码安全
/// su 的密码都通过 stdin 传递，**密码不出现在 argv、不出现在远端进程列表、
/// 不写任何日志**。
pub fn ssh_exec_with_sudo(target: &SshTarget, cmd: &str, timeout_secs: u64) -> MnResult<String> {
    // 提权密码源：优先 privilege_password（deploy 密钥登录场景的 root 密码），
    // 其次 password（自建设备密码登录场景，登录密码即提权密码）。
    let priv_pw = target
        .privilege_password
        .as_deref()
        .or(target.password.as_deref())
        .filter(|p| !p.is_empty());

    let Some(password) = priv_pw else {
        return Err(MnError::Network {
            stage: "远端执行命令（su 提权）".to_string(),
            reason: "提权失败：privilege_password/password 均为空，无法提供 root 密码".to_string(),
        });
    };

    // su -c（root 密码，经 stdin 喂给 su；覆盖无 sudo 的精简节点）。
    // su -c 的参数是单个 shell 命令串；cmd 已是完整 shell 命令，整体加引号。
    // stdin 内容 = "密码\n"：su 从 stdin 读密码行，命令不读剩余 stdin（apt 安全）。
    let su_cmd = format!("su -c {}", shell_quote(cmd));
    let mut stdin_data = password.as_bytes().to_vec();
    stdin_data.push(b'\n');
    match ssh_exec_with_stdin_capture(target, &su_cmd, stdin_data, timeout_secs) {
        Ok((status, stdout, stderr)) => {
            if status.success() {
                Ok(stdout)
            } else {
                // su 认证失败/命令失败
                Err(MnError::Network {
                    stage: "远端执行命令（su 提权）".to_string(),
                    reason: format!(
                        "su 提权失败（退出码 {:?}）：{}",
                        status.code(),
                        stderr
                            .lines()
                            .map(str::trim)
                            .rfind(|l| !l.is_empty())
                            .unwrap_or("")
                    ),
                })
            }
        }
        Err(e) => Err(MnError::Network {
            stage: "远端执行命令（su 提权）".to_string(),
            reason: format!("su 提权执行异常：{e}"),
        }),
    }
}

/// 执行一次（无重试）。
fn ssh_exec_once(target: &SshTarget, cmd: &str, timeout_secs: u64) -> Result<String, SshFailure> {
    ssh_exec_once_opts(target, cmd, &[], timeout_secs)
}

/// [`ssh_exec_once`] 的可注入选项变体。
///
/// `extra_opts` 追加在 base_opts 之后（后写的 ssh 选项覆盖先写的），
/// 供探活等**无凭据**场景注入 `BatchMode=yes`——没有它，password 为
/// None 的探活在**前台 CLI**（有 /dev/tty）里会被 sshd 的密码认证
/// 拦下并交互式提示密码，整个部署卡死在 `root@x.x.x.x's password:`。
/// BatchMode 让认证失败立即返回 Permission denied（探活正确归类为
/// 「机器活着，凭据进不去」）。
/// 带进程级 deadline 的子进程执行：超时立即 kill，避免 ssh 挂死阻塞部署链路。
fn spawn_with_deadline(
    mut command: Command,
    timeout: Duration,
) -> Result<std::process::Output, SshFailure> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| SshFailure::Fatal(format!("无法启动 ssh：{e}")))?;
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(SshFailure::Transient(format!(
                        "SSH 命令超时（{}s）",
                        timeout.as_secs()
                    )));
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(SshFailure::Fatal(format!("wait 失败：{e}")));
            }
        }
    }
    child
        .wait_with_output()
        .map_err(|e| SshFailure::Fatal(format!("读取 ssh 输出失败：{e}")))
}

/// 单次 SSH 执行的外层：捕获 host key 校验失败后精准自愈并重试一次。
///
/// 只针对失败的目标 `(host, port)` 移除旧钉扎条目并改用 accept-new 重钉扎，
/// **不清空钉扎文件、不全局降级**，其它主机始终受 `StrictHostKeyChecking=yes`
/// 保护。
fn ssh_exec_once_opts(
    target: &SshTarget,
    cmd: &str,
    extra_opts: &[&str],
    timeout_secs: u64,
) -> Result<String, SshFailure> {
    match ssh_exec_once_opts_inner(target, cmd, extra_opts, timeout_secs) {
        Ok(out) => Ok(out),
        Err(SshFailure::Fatal(reason)) if is_hostkey_failure(&reason) => {
            let pinned = crate::ssh::pinned_known_hosts_path();
            if pinned.is_file() {
                heal_pinned_host_key(&pinned, &target.host, target.port);
                mark_hostkey_healed(&target.host, target.port);
                return ssh_exec_once_opts_inner(target, cmd, extra_opts, timeout_secs);
            }
            Err(SshFailure::Fatal(reason))
        }
        Err(e) => Err(e),
    }
}

fn is_hostkey_failure(reason: &str) -> bool {
    const HINTS: [&str; 3] = [
        "Host key verification failed",
        "REMOTE HOST IDENTIFICATION HAS CHANGED",
        "HOST_KEY_CHANGED",
    ];
    HINTS.iter().any(|h| reason.contains(h))
}

fn healed_hostkey_targets() -> &'static std::sync::Mutex<std::collections::HashSet<(String, u16)>> {
    static HEAL_TARGETS: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashSet<(String, u16)>>,
    > = std::sync::OnceLock::new();
    HEAL_TARGETS.get_or_init(|| std::sync::Mutex::new(std::collections::HashSet::new()))
}

fn is_hostkey_healed(host: &str, port: u16) -> bool {
    healed_hostkey_targets()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .contains(&(host.to_string(), port))
}

fn mark_hostkey_healed(host: &str, port: u16) {
    healed_hostkey_targets()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert((host.to_string(), port));
}

/// 从钉扎文件内容中只移除目标 `(host, port)` 的条目，保留其它主机。
fn remove_pinned_host_entry(content: &str, host: &str, port: u16) -> String {
    let canonical = if port == 22 {
        host.to_string()
    } else {
        format!("[{host}]:{port}")
    };
    let bracketed = format!("[{host}]:{port}");
    let plain_port = format!("{host}:{port}");
    content
        .lines()
        .filter(|l| {
            let hp = l.split_whitespace().next().unwrap_or("");
            hp != canonical && hp != bracketed && hp != plain_port && hp != host
        })
        .map(|l| format!("{l}\n"))
        .collect()
}

/// 精准自愈：备份原钉扎文件，只删失效目标的旧条目。返回是否有改动。
fn heal_pinned_host_key(pinned: &std::path::Path, host: &str, port: u16) -> bool {
    let Ok(content) = std::fs::read_to_string(pinned) else {
        return false;
    };
    let kept = remove_pinned_host_entry(&content, host, port);
    if kept == content {
        return false;
    }
    let bak = pinned.with_extension("known_hosts.bak");
    if std::fs::write(&bak, &content).is_ok() {
        let _ = crate::fs::set_private_permissions(&bak);
    }
    if std::fs::write(pinned, &kept).is_err() {
        return false;
    }
    eprintln!(
        "[ssh] ⚠ 目标 {host}:{port} host key 校验失败——仅移除该目标旧钉扎（原文件备份至 {}），其它主机钉扎保持不变",
        bak.display()
    );
    true
}

fn ssh_exec_once_opts_inner(
    target: &SshTarget,
    cmd: &str,
    extra_opts: &[&str],
    timeout_secs: u64,
) -> Result<String, SshFailure> {
    let askpass = target
        .write_askpass()
        .map_err(|e| SshFailure::Fatal(e.to_string()))?;
    let mut args = target.base_opts();
    for o in extra_opts {
        args.push(o.to_string());
    }
    args.push(format!("{}@{}", target.user, target.host));
    args.push(cmd.to_string());

    let mut c = Command::new(crate::ssh::ssh_binary_name());
    c.args(&args).stdin(Stdio::null());
    if let Some(ap) = &askpass {
        c.env("SSH_ASKPASS", ap.script_arg())
            .env("SSH_ASKPASS_REQUIRE", "force");
        #[cfg(not(target_os = "windows"))]
        {
            c.env("DISPLAY", ":0");
        }
    }
    // 进程级硬超时：历史上 `ssh_exec` 的 timeout_secs 参数被丢弃，
    // 直接 `c.output()` 阻塞等待。ServerAliveCountMax=4 × 15s=60s 的
    // 静默断链检测叠加应用层 2 次尝试，会让一条幂等探测命令挂死 120s+
    // （实测 qwen2.5-0.5b 节点配置 128.9s 全部耗在两条 `test -x` 上）。
    // 现在 deadline 真正生效，超时即 kill 并归类为可重试的连接层中断。
    let started = Instant::now();
    let out = spawn_with_deadline(c, Duration::from_secs(timeout_secs.max(1)));
    if let Some(ap) = &askpass {
        ap.cleanup();
    }
    let elapsed = started.elapsed().as_secs_f64();
    // 只报真正异常的连接/命令耗时（≥5s），避免 2~4s 的常规往返刷屏；
    // 命令文本先经 truncate_cmd 脱敏 Bearer Token，防止回显 API Key。
    if elapsed >= 5.0 {
        eprintln!(
            "[ssh] 慢命令 {elapsed:.1}s（超时 {timeout_secs}s）：{}",
            truncate_cmd(cmd)
        );
    }
    let out = out?;

    // 诊断（2026-11-18 压测排查）：非 0 退出时把脱敏后的 stderr 打日志，
    // 便于区分「认证失败/连接断/远端被杀」——线上错误的过滤视图经常
    // 把关键信息藏掉（网关内 255 但手动全参数成功，stderr 只有 Warning）。
    // 脱敏（问题4）：只取首非空行、掩码 IP/端点、截断 200 字符。
    if !out.status.success() {
        eprintln!(
            "[ssh-debug] exit={:?} stderr={}",
            out.status.code(),
            redact_error(&String::from_utf8_lossy(&out.stderr))
        );
    }

    // UserKnownHostsFile=/dev/null + accept-new：每次连接都会往 stderr
    // 打一条指纹 Warning。它是 SSH 的正常提示，不是命令的失败原因，
    // 不能原样当成错误展示——否则真实故障（如远端 shell 被杀导致
    // 退出码 255）会被这条无害提示掩盖，用户看到的是一脸懵的
    // "Warning: Permanently added ..."。
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let real: Vec<&str> = err
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with("Warning: Permanently added"))
            .collect();
        let reason = if real.is_empty() {
            if out.status.code() == Some(255) {
                format!(
                    "`{}` 失败：SSH 连接层中断（退出码 255），远端命令未执行完。\
                     常见原因：网络中断、承载命令的远端会话被终止、节点重启",
                    truncate_cmd(cmd)
                )
            } else {
                // 远端命令非零退出但 stderr 为空：诊断信息可能全在 stdout
                // （如 strata 启动脚本把版本/库依赖/日志摘要打到 stdout）。
                // 带上 stdout 尾部，避免「远端命令没有输出错误信息」式的
                // 黑洞错误——那会让用户完全无法定位失败原因。
                let stdout = String::from_utf8_lossy(&out.stdout);
                let lines: Vec<&str> = stdout
                    .lines()
                    .map(str::trim)
                    .filter(|l| !l.is_empty())
                    .collect();
                let tail: Vec<&str> = lines.iter().rev().take(30).rev().cloned().collect();
                if tail.is_empty() {
                    format!(
                        "`{}` 失败（退出码 {:?}）：远端命令没有输出错误信息",
                        truncate_cmd(cmd),
                        out.status.code()
                    )
                } else {
                    format!(
                        "`{}` 失败（退出码 {:?}），远端输出：\n{}",
                        truncate_cmd(cmd),
                        out.status.code(),
                        crate::privacy::redact_text(&tail.join("\n"))
                    )
                }
            }
        } else {
            // 保留尾部 12 行并用换行分隔，而不是只取前 3 行用 " / " 拼成一行。
            //
            // 远端命令的 stderr 往往是「先说结论、再贴细节」——例如启动失败
            // 时先打 `--- 启动失败，关键日志 ---`，真正原因在随后的几行。
            // 只取前 3 行会恰好把结论留下、把原因丢掉；压成一行则让多行
            // 日志（参数回显、堆栈）彻底不可读。
            // 逐行脱敏 IP / SSH 端点 / Bearer Token，避免 `root@ip: Permission denied`
            // 等原文顺着错误回显到终端与台账。
            let tail: Vec<&str> = real.iter().rev().take(12).rev().cloned().collect();
            format!(
                "`{}` 失败（退出码 {:?}）：\n{}",
                truncate_cmd(cmd),
                out.status.code(),
                crate::privacy::redact_text(&tail.join("\n"))
            )
        };
        // 判定「值不值得重试」不能只看 stderr 是否为空。
        //
        // ## 曾经的错误判定
        //
        // 旧逻辑是「255 且 stderr 为空 → 可重试」，理由是「有 stderr 说明
        // SSH 给出了明确原因」。但这个前提不成立：`Connection closed by
        // remote host` / `Connection reset by peer` / `Connection timed out`
        // 都是**瞬时网络中断**，SSH 恰恰会为它们写出 stderr。于是最该重试
        // 的一类失败被归成了致命错误——用户看到「相同问题重复出现」。
        //
        // ## 现在的判定
        //
        // 退出码 255 且 stderr 未命中「认证/配置类」关键词 → 视为连接层
        // 中断，可重试。判定逻辑见 [`classify_ssh_failure`]。
        let transient =
            out.status.code() == Some(255) && !real.iter().any(|l| is_deterministic_ssh_error(l));
        return Err(if transient {
            SshFailure::Transient(reason)
        } else {
            SshFailure::Fatal(reason)
        });
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

/// 判断某行 stderr 是否表示**确定性失败**（重试无意义）。
///
/// 两类确定性失败：
///
/// 1. **认证/配置类**（任何阶段重试都没用）：Permission denied、
///    host key 变更、DNS 解析失败等；
/// 2. **TCP 不可达类**（快速失败：`ssh: connect to host ...` 阶段的
///    timeout/refused/unreachable——重试每次都要烧满 ConnectTimeout，
///    把「节点已关机」的场景拖成假死。实测用户手动关闭 GPU 节点后
///    stop/deploy 卡在 SSH 重试上）。
///
/// 注意区分：「connect to host 阶段超时」（TCP 没建立）快速失败；
/// 「banner exchange 超时」（TCP 已建立，sshd 响应慢/负载高）仍可
/// 重试。只有「TCP 已建立、会话被远端拆掉」和「握手阶段超时」属于
/// 瞬态：`Connection closed by remote host` / `Connection reset by
/// peer` / `Connection to <IP> closed by <...>` / `Broken pipe`。
pub(crate) fn is_deterministic_ssh_error(line: &str) -> bool {
    // 认证/配置类（任何阶段都致命）
    const AUTH_HINTS: [&str; 6] = [
        "Permission denied",
        "Too many authentication failures",
        "Host key verification failed",
        "REMOTE HOST IDENTIFICATION HAS CHANGED",
        "Could not resolve hostname",
        "No such file or directory",
    ];
    if AUTH_HINTS.iter().any(|h| line.contains(h)) {
        return true;
    }
    // TCP 连接阶段失败（ssh: connect to host ...）：不可达类快速失败
    if line.contains("connect to host") || line.contains("Connecting to") {
        const UNREACHABLE_HINTS: [&str; 5] = [
            "Connection timed out",
            "Operation timed out",
            "No route to host",
            "Network is unreachable",
            "Connection refused",
        ];
        return UNREACHABLE_HINTS.iter().any(|h| line.contains(h));
    }
    false
}

/// 判断一个错误是否为「网络瞬断」类——可安全重试一次。
///
/// 面向已经包装成 [`MnError`] 的错误（如 [`ssh_exec_with_sudo`] 的返回）：
/// 其 `reason` 里携带了 ssh/su 的 stderr 摘要（可能内嵌多行）。逐行复用
/// [`is_deterministic_ssh_error`] 排除认证/配置/TCP 不可达类确定性失败，
/// 命中「连接被远端拆掉 / 握手超时 / Broken pipe / 连接层中断（退出码
/// 255）」等瞬态特征才返回 `true`。
///
/// ## 用途
///
/// 基础软件包安装等环节「失败即触发上层降级」：一次厂商共享转发网关抖动
/// （`Broken pipe` / `client_loop: send disconnect`）就让 su 提权安装失败，
/// 而 sshd 加固后 root 通道已禁用，上层「降级 root 密码认证」会死锁。用本
/// 函数把「值得重试的网络瞬断」与「重试无意义的确定性失败」区分开，只对
/// 前者补一次重试。
pub fn is_transient_network_failure(e: &MnError) -> bool {
    let MnError::Network { reason, .. } = e else {
        return false;
    };
    is_transient_network_reason(reason)
}

/// [`is_transient_network_failure`] 的字符串判定核心（便于单测直接喂 reason）。
fn is_transient_network_reason(reason: &str) -> bool {
    // 认证/配置/TCP 不可达类：逐行复用 ssh 的确定性判定，命中即不重试。
    if reason.lines().any(is_deterministic_ssh_error) {
        return false;
    }
    // 连接被远端拆掉 / 握手阶段超时 / 连接层中断：瞬态，可重试。
    const TRANSIENT_HINTS: [&str; 9] = [
        "Broken pipe",
        "client_loop",
        "send disconnect",
        "Connection closed",
        "Connection reset",
        "Connection to",
        "SSH 连接层中断",
        "退出码 Some(255)",
        "banner exchange",
    ];
    TRANSIENT_HINTS.iter().any(|h| reason.contains(h))
}

/// 把本地文件传到远端（用 `scp`）。
///
/// 不用 rsync：目标机不一定装了 rsync，而 `scp` 是 OpenSSH 自带的。
fn truncate_cmd(cmd: &str) -> String {
    // 先脱敏 Bearer Token 与 IPv4 再截断，避免 `[ssh] 慢命令` 回显密钥或节点 IP。
    let one_line =
        crate::privacy::redact_ip(&crate::privacy::redact_bearer(cmd)).replace('\n', " ");
    if one_line.chars().count() > 120 {
        format!("{}…", one_line.chars().take(120).collect::<String>())
    } else {
        one_line
    }
}

/* removed local archive upload path */
pub fn scp_upload(target: &SshTarget, local: &std::path::Path, remote: &str) -> MnResult<()> {
    if !local.is_file() {
        return Err(MnError::Network {
            stage: "上传云端推理引擎".to_string(),
            reason: format!("本地引擎归档不存在：{}", local.display()),
        });
    }
    let askpass = target.write_askpass()?;
    let mut args = target.base_opts();
    args.push(local.display().to_string());
    args.push(format!("{}@{}:{}", target.user, target.host, remote));
    let mut c = Command::new(crate::ssh::scp_binary_name());
    c.args(&args).stdin(Stdio::null());
    if let Some(ap) = &askpass {
        c.env("SSH_ASKPASS", ap.script_arg())
            .env("SSH_ASKPASS_REQUIRE", "force");
        #[cfg(not(target_os = "windows"))]
        {
            c.env("DISPLAY", ":0");
        }
    }
    let out = c.output();
    if let Some(ap) = &askpass {
        ap.cleanup();
    }
    let out = out.map_err(|e| MnError::Network {
        stage: "上传云端推理引擎".to_string(),
        reason: format!("无法启动 scp：{e}"),
    })?;
    if !out.status.success() {
        return Err(MnError::Network {
            stage: "上传云端推理引擎".to_string(),
            reason: String::from_utf8_lossy(&out.stderr).trim().to_string(),
        });
    }
    Ok(())
}

#[cfg(test)]
mod hostkey_pin_tests {
    use super::*;

    #[test]
    fn remove_pinned_host_entry_only_drops_matching_target() {
        let content = concat!(
            "117.50.163.25 ssh-ed25519 AAAOldKey\n",
            "[117.50.163.25]:23 ssh-ed25519 AAAOldKey23\n",
            "10.0.0.1 ssh-ed25519 AAAOther22\n",
            "[10.0.0.2]:23 ssh-ed25519 AAAOther23\n",
        );
        let kept = remove_pinned_host_entry(content, "117.50.163.25", 23);
        assert!(!kept.contains("AAAOldKey"));
        assert!(kept.contains("10.0.0.1 ssh-ed25519 AAAOther22"));
        assert!(kept.contains("[10.0.0.2]:23 ssh-ed25519 AAAOther23"));
    }

    #[test]
    fn is_hostkey_failure_matches_openssh_messages() {
        assert!(is_hostkey_failure("Host key verification failed."));
        assert!(is_hostkey_failure(
            "@@@@@@@ REMOTE HOST IDENTIFICATION HAS CHANGED!"
        ));
        assert!(!is_hostkey_failure("Permission denied (publickey)."));
    }

    #[cfg(unix)]
    #[test]
    fn control_path_option_has_no_whitespace() {
        let target = SshTarget {
            host: "example.com".to_string(),
            port: 23,
            user: "deploy".to_string(),
            password: None,
            privilege_password: None,
            identity_file: Some(PathBuf::from("/tmp/id_test")),
        };
        let opts = target.base_opts();
        // ControlPath 路径含空格会让 OpenSSH 报
        // "keyword controlpath extra arguments at end of line"。
        let control_paths: Vec<&str> = opts
            .iter()
            .filter_map(|o| o.strip_prefix("ControlPath="))
            .collect();
        for p in &control_paths {
            assert!(
                !p.chars().any(char::is_whitespace),
                "ControlPath 含空白：{p:?}"
            );
        }
        assert!(opts.iter().any(|o| o == "ControlMaster=auto"));
        assert!(opts.iter().any(|o| o == "ControlPersist=60"));
        if let Some(path) = target.control_path() {
            assert!(
                path.as_os_str().len() + 18 <= 103,
                "ControlPath 必须为 ssh 的临时 listener 后缀留出 sun_path 余量：{path:?}"
            );
        }
    }
}
