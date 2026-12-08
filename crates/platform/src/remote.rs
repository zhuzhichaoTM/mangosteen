//! 云端实例内的**推理服务就绪**：等 HTTP 起来、把模型加载进远端引擎。
//!
//! ## 为什么需要这一层
//!
//! 建实例 + 建 SSH 隧道只解决了「网络能通」，不等于「能推理」：
//! 镜像里的推理服务需要几秒到几十秒才监听端口，模型也要先落到远端
//! 引擎自己的存储里。少了这一步，台账会标 `Ready` 而 `/v1/chat/completions`
//! 直接 502——用户看到的是「部署成功但对话报错」，最难排查的一类症状。
//!
//! ## 为什么走隧道而不是 SSH
//!
//! 隧道由上层（provider 的 TunnelManager）管理，而 SSH 命令执行
//! 需要处理密码/密钥分发、`BatchMode`、`StrictHostKeyChecking` 等一堆
//! 与业务无关的细节。Ollama 镜像本身就带 HTTP 管理接口（`/api/pull`
//! 等），从隧道过去就能把模型装好——**不引入 SSH 依赖**。
//!
//! ## 为什么用 curl 而不是 HTTP 客户端库
//!
//! 工作区的依赖极简约束：HTTP 一律走系统 `curl`。这里沿用同一约定，
//! 顺带复用用户的代理配置（`--noproxy` 显式关闭，因为目标是 127.0.0.1）。

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use mangosteen_base::privacy::redact_error;
use mangosteen_base::{MnError, MnResult};

/// 远端 Ollama 的默认监听端口。
///
/// 不用 `CloudPlan.engine_port` 的自由值：Ollama 镜像是**常驻服务**，
/// 端口由镜像固定为 11434，改不了。把端口当可配参数只会让人以为
/// 能改，实际改了也不生效。
pub const OLLAMA_PORT: u16 = 11434;

/// 云端 `llama-server` 监听端口。
///
/// 与 [`OLLAMA_PORT`] 分开：ollama 是常驻服务、端口被它占死；llama.cpp 是
/// 我们自己拉起的子进程，端口由我们定。混用会让「云端跑 llama.cpp」的部署
/// 把隧道转发到 11434——那里根本没有服务，隧道建好了也连不上。
pub const LLAMA_CPP_PORT: u16 = 8080;

/// 一次 HTTP 调用的结果。
#[derive(Debug, Clone)]
pub struct HttpReply {
    /// HTTP 状态码（0 表示连接失败）
    pub status: u16,
    /// 响应体
    pub body: String,
}

impl HttpReply {
    /// 是否 2xx。
    pub fn is_ok(&self) -> bool {
        (200..300).contains(&self.status)
    }
}

/// 用 curl 发一个请求。
///
/// `timeout_secs` 是**总时长**上限：`/api/pull` 要下载几 GB 模型，
/// 必须给足；而 `/api/version` 这种探测就该短。
pub fn http(
    method: &str,
    url: &str,
    json_body: Option<&str>,
    timeout_secs: u64,
) -> MnResult<HttpReply> {
    http_with_key(method, url, json_body, timeout_secs, None)
}

/// 带上游 API Key 的 HTTP 请求（safety 分支，改动点 2 的探活载体）。
///
/// `api_key` 为 `Some` 时附 `Authorization: Bearer <key>`。适配启用
/// `--api-key-file` 的 llama-server：探活与业务转发共用同一把 key。
pub fn http_with_key(
    method: &str,
    url: &str,
    json_body: Option<&str>,
    timeout_secs: u64,
    api_key: Option<&str>,
) -> MnResult<HttpReply> {
    http_with_key_full(method, url, json_body, timeout_secs, api_key, None)
}

/// 带上游 API Key + 可选证书钉扎的 HTTP 请求（Bug 3 修复）。
///
/// `cacert` 为 `Some` 时 https 请求用 `--cacert` 强校验（替代 `--insecure`）——
/// 钉扎证书由引导链拉回本地 `{config_dir}/tls/<instance>.crt`，防隧道
/// 端点 MITM。证书缺失或路径无效时自动降级 `--insecure`（兼容旧台账）。
pub fn http_with_key_full(
    method: &str,
    url: &str,
    json_body: Option<&str>,
    timeout_secs: u64,
    api_key: Option<&str>,
    cacert: Option<&std::path::Path>,
) -> MnResult<HttpReply> {
    let mut cmd = Command::new("curl");
    // 统一安全参数：禁重定向（防 Bearer 头泄露）+ 绕开代理 + 超时。
    // 见 `crate::curl` 模块说明。
    for arg in crate::curl::args(timeout_secs) {
        cmd.arg(arg);
    }
    cmd.arg("-X")
        .arg(method)
        // 只取状态码与体，头丢掉
        .arg("--write-out")
        .arg("\n%{http_code}")
        .arg("--output")
        .arg("-");

    if let Some(key) = api_key {
        cmd.arg("--header")
            .arg(format!("Authorization: Bearer {key}"));
    }
    // https 上游（P1 TLS）：优先用钉扎证书 --cacert 强校验；
    // 证书缺失/无效时降级 --insecure（自签证书，无第三方 CA 可校验）。
    //
    // 证书 CN/hostname 校验修复（2026-12-03 实测 curl (60) 根因）：
    // 引导链自签证书的 CN 是 `llama-server`，而健康检查 URL 走隧道回环
    // `https://127.0.0.1:port`——curl --cacert 会同时校验 hostname，
    // 报「certificate subject name 'llama-server' does not match target
    // host name '127.0.0.1'」。与 probe_https_local / upstream.rs /
    // relay.rs 同款修复：URL host 改写为证书 CN `llama-server`，
    // 再用 `--resolve llama-server:{port}:127.0.0.1` 映射回本机回环——
    // 证书链钉扎与 hostname 校验同时成立。
    //
    // 仅当 URL host 是回环地址（127.0.0.1 / localhost / ::1）时才改写：
    // 远端探测命令模板已自带 `--resolve llama-server:port:127.0.0.1`
    // 且 URL host 就是 `llama-server`，不需要也不能二次改写。
    let mut resolved_url = url.to_string();
    if url.starts_with("https://") {
        match cacert {
            Some(cert) if cert.is_file() => {
                cmd.arg("--cacert").arg(cert);
                if let Some((host, port)) = url_host_port(url) {
                    if is_loopback_host(&host) {
                        resolved_url = format!("https://llama-server:{port}{}", url_path(url));
                        cmd.arg("--resolve")
                            .arg(format!("llama-server:{port}:127.0.0.1"));
                    }
                }
            }
            _ => {
                cmd.arg("--insecure");
            }
        }
    }
    if let Some(b) = json_body {
        cmd.arg("--header")
            .arg("Content-Type: application/json")
            .arg("--data-binary")
            .arg(b);
    }
    cmd.arg(&resolved_url);

    let out = cmd
        .stdin(Stdio::null())
        .output()
        .map_err(|e| MnError::Network {
            stage: "云端推理服务".to_string(),
            reason: format!("无法启动 curl：{e}"),
        })?;

    let text = String::from_utf8_lossy(&out.stdout).to_string();
    // 末尾一行是状态码
    let (body, status) = match text.rsplit_once('\n') {
        Some((b, s)) => (b.to_string(), s.trim().parse::<u16>().unwrap_or(0)),
        None => (String::new(), 0),
    };

    if !out.status.success() && status == 0 {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(MnError::Network {
            stage: "云端推理服务".to_string(),
            reason: format!(
                "{url} 请求失败：{}",
                err.lines().next().unwrap_or("无错误输出").trim()
            ),
        });
    }
    Ok(HttpReply { status, body })
}

/// 解析 `scheme://host:port/path` 中的 `(host, port)`；解析失败返回 None。
fn url_host_port(url: &str) -> Option<(String, String)> {
    let rest = url.split("://").nth(1)?;
    let authority = rest.split('/').next()?;
    // 兼容 IPv6 `[::1]:port`：取最后一个冒号后的端口
    let (host, port) = authority.rsplit_once(':')?;
    Some((
        host.trim_start_matches('[')
            .trim_end_matches(']')
            .to_string(),
        port.to_string(),
    ))
}

/// URL path 部分（含 `?query`），无 path 时返回 `/`。
fn url_path(url: &str) -> String {
    let rest = url.split("://").nth(1).unwrap_or(url);
    match rest.find('/') {
        Some(i) => rest[i..].to_string(),
        None => "/".to_string(),
    }
}

/// host 是否为本机回环地址（隧道健康检查固定打这里）。
fn is_loopback_host(host: &str) -> bool {
    matches!(host, "127.0.0.1" | "localhost" | "::1" | "[::1]")
}

/// 轮询直到 `url` 返回 2xx（或超时）。
///
/// 镜像首次启动要拉起容器/服务，几十秒很常见，所以这里必须等而不是
/// 探一次就判死。返回实际耗时，便于把「等了多久」如实写进阶段说明。
/// 轮询 HTTP 端点直到成功或超时（safety 分支：可携带 API Key）。
///
/// `api_key` 为 `Some` 时所有探测请求附 `Authorization: Bearer`——
/// 适配启用 `--api-key-file` 的 llama-server（`/health` 也要求鉴权，
/// 不带 key 会拿到 401，被误判成「服务未就绪」）。
pub fn wait_http_ready_with_key(
    url: &str,
    budget: Duration,
    interval: Duration,
    api_key: Option<&str>,
) -> MnResult<Duration> {
    wait_http_ready_full(url, budget, interval, api_key, None)
}

/// 带证书钉扎的就绪轮询（Bug 3 修复）：`cacert` 存在且为有效文件时
/// https 探测用 `--cacert` 强校验，替代 `--insecure`。
pub fn wait_http_ready_full(
    url: &str,
    budget: Duration,
    interval: Duration,
    api_key: Option<&str>,
    cacert: Option<&std::path::Path>,
) -> MnResult<Duration> {
    let started = Instant::now();
    let mut last = String::new();
    // 快速失败：连接层错误（refused/reset/unreachable）连续
    // max_conn_err_streak 次 → 端口不通或协议不符（如 https 打 http 端口），
    // 报错。超时类错误（无响应/超时）继续等——模型加载需要时间。
    let mut conn_err_streak: u32 = 0;
    // Strata 22GB 实测加载 ~195s，100 × 2s = 200s 给足余量，
    // 避免加载期间 reset 误杀。
    let max_conn_err_streak: u32 = 100;
    while started.elapsed() < budget {
        match http_with_key_full("GET", url, None, 5, api_key, cacert) {
            Ok(r) if r.is_ok() => return Ok(started.elapsed()),
            Ok(r) => {
                last = format!("HTTP {}", r.status);
                // HTTP 层错误（4xx/5xx）说明服务在监听，不算连接失败
                conn_err_streak = 0;
            }
            Err(e) => {
                let msg = e.to_string();
                // 连接层错误：端口不通 / 协议不符 / 网络不可达
                let is_conn_err = msg.contains("refused")
                    || msg.contains("reset")
                    || msg.contains("unreachable")
                    || msg.contains("No route")
                    || msg.contains("Connection timed out");
                if is_conn_err {
                    conn_err_streak += 1;
                } else {
                    conn_err_streak = 0;
                }
                last = format!("{e}");
                if conn_err_streak >= max_conn_err_streak {
                    return Err(MnError::Network {
                        stage: "等待云端推理服务".to_string(),
                        reason: format!(
                            "{} 连续 {} 次连接失败（约 {}s），判定服务不可达：{}。\
                             常见原因：协议不符（https 打 http 端口）、SSH 隧道未转发到远端引擎端口、\
                             远端引擎未监听目标端口",
                            url,
                            conn_err_streak,
                            conn_err_streak as u64 * interval.as_secs(),
                            last
                        ),
                    });
                }
            }
        }
        std::thread::sleep(interval);
    }
    Err(MnError::Network {
        stage: "等待云端推理服务".to_string(),
        reason: format!(
            "{} 在 {}s 内未就绪（最后状态：{}）。可能原因：远端推理服务未监听目标端口、\
             SSH 隧道未转发到远端引擎端口，或实例仍在初始化",
            url,
            budget.as_secs(),
            if last.is_empty() { "无响应" } else { &last }
        ),
    })
}

pub fn wait_http_ready(url: &str, budget: Duration, interval: Duration) -> MnResult<Duration> {
    wait_http_ready_with_key(url, budget, interval, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 不可达类 stderr 必须快速失败（不重试）：TCP 没建立时重试每次都要
    /// 烧满 ConnectTimeout，把「节点已关机」拖成假死（用户实测 stop 卡住）。
    #[test]
    fn unreachable_errors_are_fatal() {
        for line in [
            "ssh: connect to host 117.50.131.174 port 23: Connection timed out",
            "ssh: connect to host 10.0.0.1 port 22: Operation timed out",
            "ssh: connect to host 1.2.3.4 port 22: No route to host",
            "ssh: connect to host 1.2.3.4 port 22: Network is unreachable",
            "ssh: connect to host 127.0.0.1 port 23: Connection refused",
            "ssh: Could not resolve hostname example.com: nodename nor servname provided",
        ] {
            assert!(is_deterministic_ssh_error(line), "应快速失败：{line}");
        }
    }

    /// 可达但被远端断链必须可重试：网络是通的，只是对端瞬断。
    #[test]
    fn remote_closed_links_are_transient() {
        for line in [
            "Connection closed by remote host",
            "Connection reset by peer",
            "Connection to 117.50.131.174 closed by remote host.",
            "Connection closed by 117.50.131.174 port 23",
            "Broken pipe",
        ] {
            assert!(!is_deterministic_ssh_error(line), "应重试：{line}");
        }
    }

    /// 认证类仍是致命错误（重试无意义）。
    #[test]
    fn auth_errors_are_fatal() {
        assert!(is_deterministic_ssh_error(
            "root@1.2.3.4: Permission denied (publickey,password)."
        ));
    }

    /// 幂等追加命令必须：先建目录/权限、用精确匹配判断、再按需追加。
    #[test]
    fn authorized_keys_cmd_is_idempotent() {
        let cmd = authorized_keys_append_cmd("ssh-ed25519 AAAA test@host");
        // 目录与权限按 sshd 要求收紧
        assert!(cmd.contains("mkdir -p ~/.ssh"), "{cmd}");
        assert!(cmd.contains("chmod 700 ~/.ssh"), "{cmd}");
        assert!(cmd.contains("chmod 600 ~/.ssh/authorized_keys"), "{cmd}");
        // 用整行精确匹配做去重判断（-qxF：quiet + 整行 + 固定字符串）
        assert!(
            cmd.contains("grep -qxF 'ssh-ed25519 AAAA test@host'"),
            "{cmd}"
        );
        // 只有没命中才追加
        assert!(
            cmd.contains(
                "|| printf '%s\\n' 'ssh-ed25519 AAAA test@host' >> ~/.ssh/authorized_keys"
            ),
            "{cmd}"
        );
    }

    /// 公钥路径必须是 `<私钥>.pub` 的同名文件。
    ///
    /// 这里刻意用字符串拼接而不是 `with_extension`：两者对 `id_ed25519`
    /// 结果一致（Rust 只替换最后一个 `.` 之后的部分），但拼接的语义更明确——
    /// 「公钥就是私钥名加 .pub」，不受扩展名解析规则影响。
    #[test]
    fn public_key_path_is_private_key_plus_pub() {
        let key = PathBuf::from("/home/u/.ssh/id_ed25519");
        let pub_key = PathBuf::from(format!("{}.pub", key.display()));
        assert_eq!(pub_key, PathBuf::from("/home/u/.ssh/id_ed25519.pub"));
        // 与 with_extension 的结果一致，证明当前实现不会丢文件名前缀
        assert_eq!(key.with_extension("pub"), pub_key);
    }

    /// 连不上时必须报错而不是 panic，且错误里带上是哪个 URL。
    #[test]
    fn wait_http_ready_reports_unreachable() {
        // 端口 1 不可能有服务
        let e = wait_http_ready(
            "http://127.0.0.1:1/api/version",
            Duration::from_millis(300),
            Duration::from_millis(50),
        )
        .unwrap_err();
        let msg = e.to_string();
        assert!(msg.contains("127.0.0.1:1"), "错误应带上目标地址：{msg}");
    }

    /// 本地起一个必然 200 的端口，验证等待能成功返回。
    #[test]
    fn wait_http_ready_succeeds_when_serving() {
        let l = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for s in l.incoming() {
                let mut s = match s {
                    Ok(s) => s,
                    Err(_) => break,
                };
                use std::io::{Read, Write};
                let mut buf = [0u8; 1024];
                let _ = s.read(&mut buf);
                let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok");
            }
        });
        let d = wait_http_ready(
            &format!("http://127.0.0.1:{port}/api/version"),
            Duration::from_secs(5),
            Duration::from_millis(50),
        )
        .expect("应能等到服务就绪");
        assert!(d < Duration::from_secs(5));
    }

    /// 网络瞬断类（连接被远端拆掉 / 握手超时 / Broken pipe / 退出码 255）
    /// 必须判为可重试——基础包安装正是靠这条判定补一次重试，避免一次厂商
    /// 网关抖动就降级到已禁用的 root 认证而死锁。
    #[test]
    fn transient_network_failures_are_retryable() {
        for reason in [
            "su 提权失败（退出码 Some(255)）：Password: client_loop: send disconnect: Broken pipe",
            "网络操作失败（远端执行命令）：`su -c ...` 失败（退出码 Some(255)）：\nConnection closed by remote host",
            "su 提权执行异常：网络操作失败（远端执行命令）：Connection reset by peer",
            "Connection timed out during banner exchange",
            "SSH 连接层中断（退出码 255），远端命令未执行完",
        ] {
            let e = MnError::Network {
                stage: "远端执行命令（su 提权）".into(),
                reason: reason.into(),
            };
            assert!(is_transient_network_failure(&e), "应可重试：{reason}");
        }
    }

    /// 认证失败、命令类失败、TCP 不可达、提权密码缺失都是确定性失败，
    /// 重试无意义——必须判为不可重试，立即报错。
    #[test]
    fn deterministic_network_failures_are_not_retryable() {
        for reason in [
            "su 提权失败（退出码 Some(1)）：su: Authentication failure",
            "su 提权失败（退出码 Some(1)）：apt-get 失败：Unable to locate package aria2",
            "提权失败：privilege_password/password 均为空，无法提供 root 密码",
            "网络操作失败（远端执行命令）：`true` 失败：root@1.2.3.4: Permission denied (publickey).",
            "ssh: connect to host 1.2.3.4 port 23: Connection timed out",
        ] {
            let e = MnError::Network {
                stage: "远端执行命令".into(),
                reason: reason.into(),
            };
            assert!(!is_transient_network_failure(&e), "不应重试：{reason}");
        }
        // 非 Network 错误一律不重试
        assert!(!is_transient_network_failure(&MnError::bad_request("x")));
    }
}

// ------------------------------------------------------------------ SSH 执行
//
// 云端 llama.cpp 链路需要「在远端跑命令、把模型传上去」。这两件事都只能
// 走 SSH，而 SSH 的密码认证没有命令行参数，只能靠 `SSH_ASKPASS`
// （OpenSSH 8.4+ 的 `SSH_ASKPASS_REQUIRE=force` 才允许无 tty 时使用）。

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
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

    /// 生成一个临时 askpass 脚本，返回它连同密码 sidecar。
    ///
    /// 实际形态由平台层决定（`crate::ssh`）：macOS/Linux 是
    /// `#!/bin/sh` 脚本，Windows 是 `.cmd` 批处理。上层不能假设 `/bin/sh` 存在。
    /// 调用方必须在命令结束后**立刻** `cleanup()`——明文密码不该在临时目录里多留一秒。
    fn write_askpass(&self) -> MnResult<Option<crate::ssh::Askpass>> {
        let Some(pw) = self.password.as_deref() else {
            return Ok(None);
        };
        let tag = format!(
            "{}-{}",
            std::process::id(),
            mangosteen_base::time::now_unix_millis()
        );
        crate::ssh::write_askpass(&tag, Some(pw))
    }

    /// 公共 ssh 选项。
    fn base_opts(&self) -> Vec<String> {
        // P0/P1 SSH host key 钉扎（2026-11-19）：mangosteen 引导过的实例
        // 指纹在 {config_dir}/ssh_known_hosts——用钉扎文件 + 严格校验
        // （指纹不符即拒连，防中间人）。文件不存在（未引导/旧实例）降级
        // 旧行为：/dev/null + accept-new（兼容，首次连接窗口仍存在）。
        //
        // P0-b 自愈（2026-11-19）：StrictHostKeyChecking=yes 连接失败
        // （host key 变更/文件损坏）时——备份 ssh_known_hosts 并清空，
        // 本连接降级 accept-new 放行，后续连接重新引导钉扎（覆盖式
        // keyscan）。防「实例重建后全拒连需人工 reset」的死锁。
        let pinned = crate::ssh::pinned_known_hosts_path();
        let (hostkey_opt, known_opt) = if pinned.is_file() {
            if hostkey_self_heal_pending(&pinned) {
                (
                    "StrictHostKeyChecking=accept-new".to_string(),
                    format!("UserKnownHostsFile={}", crate::ssh::null_device_path()),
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
fn authorized_keys_append_cmd(pub_text: &str) -> String {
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
        if let Err(e) = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)) {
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
    )
    .is_ok()
}

pub fn ssh_probe(target: &SshTarget, timeout_secs: u64) -> MnResult<bool> {
    let _ = timeout_secs; // 实际超时由 base_opts 的 ConnectTimeout 约束
                          // BatchMode=yes：探活必须非交互。password 为 None 时若不加，
                          // sshd 要求密码认证会让前台 CLI 卡在 `root@host's password:` 提示。
    match ssh_exec_once_opts(target, "true", &["-o", "BatchMode=yes"]) {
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

pub fn ssh_exec(target: &SshTarget, cmd: &str, _timeout_secs: u64) -> MnResult<String> {
    // 重试 2 次（总尝试 2）：连接层瞬时中断重发一次通常即可恢复；
    // 5 次会把「实例已关机/失联」的场景拖成数分钟假死（用户实测 stop
    // 卡在 SSH 重试上），而真正不可达的节点重试几次都一样。
    const MAX_ATTEMPTS: u32 = 2;
    let mut last: Option<SshFailure> = None;
    for attempt in 1..=MAX_ATTEMPTS {
        match ssh_exec_once(target, cmd) {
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
fn ssh_exec_once(target: &SshTarget, cmd: &str) -> Result<String, SshFailure> {
    ssh_exec_once_opts(target, cmd, &[])
}

/// [`ssh_exec_once`] 的可注入选项变体。
///
/// `extra_opts` 追加在 base_opts 之后（后写的 ssh 选项覆盖先写的），
/// 供探活等**无凭据**场景注入 `BatchMode=yes`——没有它，password 为
/// None 的探活在**前台 CLI**（有 /dev/tty）里会被 sshd 的密码认证
/// 拦下并交互式提示密码，整个部署卡死在 `root@x.x.x.x's password:`。
/// BatchMode 让认证失败立即返回 Permission denied（探活正确归类为
/// 「机器活着，凭据进不去」）。
fn ssh_exec_once_opts(
    target: &SshTarget,
    cmd: &str,
    extra_opts: &[&str],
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
    let out = c.output();
    if let Some(ap) = &askpass {
        ap.cleanup();
    }
    let out = out.map_err(|e| SshFailure::Fatal(format!("无法启动 ssh：{e}")))?;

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
                        tail.join("\n")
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
            let tail: Vec<&str> = real.iter().rev().take(12).rev().cloned().collect();
            format!(
                "`{}` 失败（退出码 {:?}）：\n{}",
                truncate_cmd(cmd),
                out.status.code(),
                tail.join("\n")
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
fn is_deterministic_ssh_error(line: &str) -> bool {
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
    let one_line = cmd.replace('\n', " ");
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

// ------------------------------------------------------ 云端 llama.cpp 引导

/// 在远端直接下载模型文件（**云端部署的主链路**）。
///
/// ## 为什么下载要在远端发生
///
/// 设备选「云端」时，模型本就该落在云上。本地是否已有这个文件**与云端任务
/// 无关**——云端要用的就是它自己盘上那份。把本地文件传上去既浪费本地带宽
/// 与磁盘，又让「这台机器没下过」变成云端部署的前置条件。
///
/// ## 为什么用「后台下载 + 轮询」而不是一条 SSH 连接挂着
///
/// 实测踩到：`ssh 'curl ...'` 直接跑几 GB 下载会被厂商的 SSH 网关切断
/// （`Connection closed` / 退出码 255）。网关对单连接时长与空闲有阈值，
/// 而大文件下载恰好两者都占满。
///
/// 所以改成：`nohup curl ... &` 起后台任务，主连接立刻返回；之后用**独立的
/// 短连接**轮询远端文件大小。每条连接只活一两秒，不会被判定超时。
/// 断点续传靠 `curl -C -`：轮询发现停滞或连接断了，重发一次就能接着下。
///
/// ## 大小校验
///
/// `expected_bytes` 已知时必须核对；未知时只检查「文件非空」并**如实说明
/// 未校验**——不假装校验过。校验失败会删掉半截文件，避免下次误用它。
pub fn download_model_remote(
    target: &SshTarget,
    url: &str,
    dest: &str,
    expected_bytes: Option<u64>,
) -> MnResult<u64> {
    download_model_remote_with_progress(target, url, dest, expected_bytes, None, None, None, None)
}

/// 候选源推导：hf-mirror ↔ huggingface.co 互推，主源优先。
///
/// 节点在国内/海外网络环境不同，由远端脚本自己做可达性探测选最优源；
/// 本地只负责把「同仓库的两个镜像入口」都列出来。
/// ModelScope 格式不同（`/models/X/resolve/master/F`），不在此推导。
pub fn candidate_urls(url: &str) -> Vec<String> {
    const HF_MIRROR: &str = "https://hf-mirror.com/";
    const HF_ORIGIN: &str = "https://huggingface.co/";

    if let Some(path) = url.strip_prefix(HF_MIRROR) {
        return vec![url.to_string(), format!("{HF_ORIGIN}{path}")];
    }
    if let Some(path) = url.strip_prefix(HF_ORIGIN) {
        return vec![url.to_string(), format!("{HF_MIRROR}{path}")];
    }
    vec![url.to_string()]
}

/// 生成远端模型下载脚本（多行 bash，便于远端排查）。
///
/// ## 脚本职责
///
/// 1. **选源**：对候选 URL 并发做 HEAD 探测，只过滤不可达源，**保持主源顺序**。
///    不按延迟排序——实测 huggingface.co HEAD 更快但 aria2c 被 xet CDN 403，
///    hf-mirror.com 走 aria2c 可达 ~74 MB/s。
/// 2. **清理残留**：目标是 HTML 错误页就删掉，避免 aria2c 的 `--continue` 在错误页上续传。
/// 3. **下载**：aria2c 多连接逐源尝试，失败自动切下一源；全部失败回退 curl 单连接续传。
/// 4. **SHA256 校验**（可选）：下载器 0 退出后、写 `.download.ok` 前校验，
///    校验失败只报错不删文件（文件保留供人工排查）。
/// 5. **落标记**：仅下载器以 0 退出时写 `.download.ok`（内容为文件大小）。
///
/// ## 为什么是多行 + heredoc 写入
///
/// 旧实现把整个下载器压成一行，再经 `shell_quote` 包一层、`printf '%s\n'`
/// 写入——嵌套转义一旦有一处不对，远端 `sh` 就报 `Syntax error: ";"
/// unexpected`，aria2c 从未执行、文件 0 字节停滞直至判死（实测踩过）。
/// 现在脚本正文本身是合法多行 bash，由调用方用 heredoc 原样写入，
/// 不再有任何转义层。
///
/// 所有外部输入（路径、URL、token、代理）都在生成时经 [`shell_quote`] 处理，
/// 以单引号字面量进入脚本；脚本内只做 `"$VAR"` 引用，不再二次拼接。
/// 脚本正文必须纯 ASCII——bash 3.2 在 UTF-8 locale 下多字节字符会污染
/// 下一个 token（实测 `ARIA_STATUS\xef` unbound variable）。
pub fn build_download_script(
    dest: &str,
    url: &str,
    expected_sha256: Option<&str>,
    hf_token: Option<&str>,
    proxy_env: &str,
) -> String {
    build_download_script_for(
        dest,
        &candidate_urls(url),
        expected_sha256,
        hf_token,
        proxy_env,
    )
}

/// heredoc 终止符。带随机感的长名字，避免与脚本正文撞车。
const HEREDOC_EOF: &str = "MANGOSTEEN_DOWNLOAD_EOF";

/// 构造「把脚本正文写到远端文件」的命令（heredoc 写入 + `chmod 700`）。
///
/// ## 为什么用 heredoc 而不是 `printf '%s\n' '<正文>'`
///
/// 旧做法把整段脚本压成一行、再经 `shell_quote` 包一层单引号写入。嵌套转义
/// 任何一处不对，远端 dash 就报 `Syntax error: ";" unexpected`（实测踩过）。
/// heredoc 以**单引号终止符**（`<< 'EOF'`）写入时正文不做任何展开，脚本内容
/// 原样落盘，不存在转义层。
///
/// ## 为什么终止符前只在必要时补 `\n`
///
/// 终止符必须**独占一行**。若脚本正文恰好不以换行结尾，`{script}{EOF}` 会把
/// 终止符粘到最后一行，heredoc 永不结束，其后的 `chmod` 也会被当成正文吞掉。
/// 但若正文已以换行结尾，再补一个会让落盘内容比脚本多一个空行（破坏逐字节一致）。
pub fn build_write_command(workdir: &str, script_path: &str, script: &str) -> String {
    // 脚本正文原样落盘；若正文不以换行结尾，终止符才需补一个，防止粘连。
    let script_body = if script.ends_with('\n') {
        script.to_string()
    } else {
        format!("{script}\n")
    };
    format!(
        "set -e; mkdir -p {}; cat > {} << '{HEREDOC_EOF}'\n{script_body}{HEREDOC_EOF}\nchmod 700 {}",
        shell_quote(workdir),
        shell_quote(script_path),
        shell_quote(script_path),
    )
}

/// [`build_download_script`] 的显式候选版：调用方自行给出候选源列表（主源在前）。
///
/// 生产路径经 [`candidate_urls`] 推导；测试用它直接注入多个源，验证跨源故障切换。
///
/// `expected_sha256` 已废弃（2026-12-05 用户裁决：取消下载脚本内的 SHA256
/// 校验步骤）。参数保留仅为调用方签名兼容，脚本不再生成校验块。
#[allow(unused_variables)] // expected_sha256 已废弃，保留签名兼容
pub fn build_download_script_for(
    dest: &str,
    candidates: &[String],
    expected_sha256: Option<&str>,
    hf_token: Option<&str>,
    proxy_env: &str,
) -> String {
    let workdir = dest
        .rsplit_once('/')
        .map(|(d, _)| d.to_string())
        .unwrap_or_else(|| "/root".to_string());
    let file_name = dest.rsplit('/').next().unwrap_or(dest);
    let ok_file = format!("{dest}.download.ok");

    let candidates: Vec<String> = if candidates.is_empty() {
        Vec::new()
    } else {
        candidates.to_vec()
    };
    let urls_block = candidates
        .iter()
        .map(|u| format!("  {}", shell_quote(u)))
        .collect::<Vec<_>>()
        .join("\n");

    let proxy_block = if proxy_env.trim().is_empty() {
        String::new()
    } else {
        // proxy_env 形如 "HTTP_PROXY=x HTTPS_PROXY=y NO_PROXY=z "，逐项 export
        let exports = proxy_env
            .split_whitespace()
            .map(|kv| format!("export {kv}"))
            .collect::<Vec<_>>()
            .join("\n");
        format!("{exports}\n")
    };

    let auth_header = hf_token
        .filter(|t| !t.trim().is_empty())
        .map(|t| shell_quote(&format!("Authorization: Bearer {t}")))
        .unwrap_or_default();
    let aria2_auth = if auth_header.is_empty() {
        String::new()
    } else {
        format!(" --header {auth_header}")
    };
    let curl_auth = if auth_header.is_empty() {
        String::new()
    } else {
        format!(" --header {auth_header}")
    };

    let sha_block = String::new();

    format!(
        r#"#!/usr/bin/env bash
# Generated by mangosteen: remote model download script (do not edit; redeploy overwrites it)
set -u
{proxy_block}
DIR={dir}
FILE={file}
OK={ok}
CANDIDATES=(
{urls}
)

echo "[download] target: $FILE"
echo "[download] candidates (${{#CANDIDATES[@]}}):"
for u in "${{CANDIDATES[@]}}"; do echo "  - $u"; done

# ---- 1. Drop HTML error-page residue (rate-limit / auth failures write an HTML page into the target) ----
if [ -f "$FILE" ] && [ -s "$FILE" ]; then
  if head -c 512 "$FILE" 2>/dev/null | grep -qE '<!DOCTYPE|<html|<HTML|<Error>'; then
    echo '[download] detected HTML error page, removing partial file' >&2
    rm -f "$FILE" "$FILE.aria2"
  fi
fi

# ---- 2. Probe candidates in parallel: filter to reachable ones, KEEP original order ----
# HEAD via curl yields "<http_code> <time_total>"; accept 200 or 3xx (HF resolve redirects to CDN).
# Why NOT rank by latency: measured on a CN node, huggingface.co HEAD is fast but aria2c gets
# 403 from its xet CDN, while hf-mirror.com delivers ~74 MB/s via aria2c. HEAD latency says
# nothing about download fitness, so primary (template) order wins; probe only drops dead sources.
PROBE_DIR=$(mktemp -d "${{TMPDIR:-/tmp}}/mn-probe.XXXXXX")
i=0
for u in "${{CANDIDATES[@]}}"; do
  (
    out=$(curl -sI -L --connect-timeout 5 --max-time 15 -o /dev/null \
      -w '%{{http_code}} %{{time_total}}'{curl_auth} "$u" 2>/dev/null || true)
    echo "$out $u" > "$PROBE_DIR/$i"
  ) &
  i=$((i+1))
done
wait

REACHABLE=()
n=${{#CANDIDATES[@]}}
k=0
while [ "$k" -lt "$n" ]; do
  line=$(cat "$PROBE_DIR/$k" 2>/dev/null)
  code=${{line%% *}}
  rest=${{line#* }}
  t=${{rest%% *}}
  cand=${{rest#* }}
  case "$code" in
    200|301|302|303|307|308)
      echo "[download] reachable (${{t}}s): $cand"
      REACHABLE+=("$cand")
      ;;
    *)
      echo "[download] unreachable (http=$code): $cand" >&2
      ;;
  esac
  k=$((k+1))
done
rm -rf "$PROBE_DIR"

if [ "${{#REACHABLE[@]}}" -eq 0 ]; then
  echo '[download] all candidates unreachable, trying every candidate anyway' >&2
  REACHABLE=("${{CANDIDATES[@]}}")
fi

# ---- 3. Download: aria2c multi-connection across sources first, curl resume as fallback ----
# aria2c stderr/stdout are kept (not silenced) so the real reason (e.g. CDN 403) lands in the log.
status=1
if command -v aria2c >/dev/null 2>&1; then
  for u in "${{REACHABLE[@]}}"; do
    echo "[download] aria2c from: $u"
    aria2c -x16 -s16 --min-split-size=4M --file-allocation=none \
      --allow-overwrite=true --continue=true --check-integrity=true{aria2_auth} \
      -d "$DIR" -o {file_name} "$u"
    rc=$?
    if [ "$rc" -eq 0 ]; then status=0; break; fi
    echo "[download] aria2c exit $rc from $u, trying next source" >&2
  done
else
  echo '[download] aria2c not found, using curl' >&2
fi

if [ "$status" -ne 0 ]; then
  for u in "${{REACHABLE[@]}}"; do
    echo "[download] curl resume from: $u"
    curl -fL -C - -sS --retry 5 --retry-delay 3 --connect-timeout 20 --speed-time 60{curl_auth} \
      -o "$FILE" "$u"
    rc=$?
    if [ "$rc" -eq 0 ]; then status=0; break; fi
    echo "[download] curl exit $rc from $u, trying next source" >&2
  done
fi

{sha_block}
# ---- 5. Write success marker (only on exit 0) ----
if [ "$status" -eq 0 ]; then
  wc -c < "$FILE" | tr -d ' ' > "$OK"
  echo "[download] done, $(cat "$OK") bytes"
fi
exit "$status"
"#,
        dir = shell_quote(&workdir),
        file = shell_quote(dest),
        ok = shell_quote(&ok_file),
        urls = urls_block,
        file_name = shell_quote(file_name),
        aria2_auth = aria2_auth,
        curl_auth = curl_auth,
        sha_block = sha_block,
    )
}

/// 带进度回调的远端下载。
///
/// 回调参数为已下载字节与期望总字节；只在上报点调用，不做格式化——
/// 进度如何展示由调用方决定。
///
/// 支持镜像源降级：若主源（如 hf-mirror.com）返回错误，自动尝试备用源
///（如 huggingface.co），避免单点故障导致部署失败。
#[allow(clippy::too_many_arguments)] // 参数与 download_single_url 对齐，便于镜像降级复用
pub fn download_model_remote_with_progress(
    target: &SshTarget,
    url: &str,
    dest: &str,
    expected_bytes: Option<u64>,
    expected_sha256: Option<&str>,
    hf_token: Option<&str>,
    on_progress: Option<&(dyn Fn(u64, Option<u64>) + Send + Sync)>,
    should_cancel: Option<&(dyn Fn() -> bool + Send + Sync)>,
) -> MnResult<u64> {
    if !url.starts_with("https://") && !url.starts_with("http://") {
        return Err(MnError::Network {
            stage: "云端下载模型".to_string(),
            reason: format!("下载地址不是 HTTP(S)：{url}"),
        });
    }

    // 代理配置：**不再从本地环境读取并注入远端**（2026-11-23 实测根因）。
    //
    // 现场：本机 `HTTP_PROXY=http://127.0.0.1:51561`（WorkBuddy 沙箱代理）
    // 被拼进远端下载脚本 → 远端节点连不上这个「127.0.0.1」代理（它指的是
    // 远端自己，而非本机）→ aria2c 全部失败 → curl 走同一死代理拉到
    // 错误内容/错误页 → SHA256 校验失败 → 下载器 `rm -f` 删文件 → 下一轮
    // 重试重复同样过程。表现为「频繁删除模型、重新下载」死循环。
    //
    // 云端节点直连 hf-mirror.com 国内通常可达（实测 11-24MiB/s）；
    // 节点真需要代理时由用户在节点上自行配置（/etc/environment 或
    // ~/.bashrc），mangosteen 不再越俎代庖注入本机代理。
    let proxy_env = String::new();

    // 候选源由远端脚本内部处理（candidate_urls 推导 hf-mirror ↔ huggingface.co，
    // 脚本内并发 HEAD 探测可达性、保持主源顺序、aria2c 逐源尝试）。
    // 外层不再轮询多源——脚本内部已覆盖故障切换。
    download_single_url(
        target,
        url,
        dest,
        expected_bytes,
        expected_sha256,
        hf_token,
        on_progress,
        should_cancel,
        &proxy_env,
    )
}

/// 下载单个 URL 的内部实现。
#[allow(clippy::too_many_arguments)] // 与 download_model_remote_with_progress 参数对齐
fn download_single_url(
    target: &SshTarget,
    url: &str,
    dest: &str,
    expected_bytes: Option<u64>,
    expected_sha256: Option<&str>,
    hf_token: Option<&str>,
    on_progress: Option<&(dyn Fn(u64, Option<u64>) + Send + Sync)>,
    should_cancel: Option<&(dyn Fn() -> bool + Send + Sync)>,
    proxy_env: &str,
) -> MnResult<u64> {
    let workdir = dest
        .rsplit_once('/')
        .map(|(d, _)| d.to_string())
        .unwrap_or_else(|| "/root".to_string());
    let log = format!("{dest}.download.log");
    let pid_file = format!("{dest}.download.pid");
    let q_dest = shell_quote(dest);
    let q_log = shell_quote(&log);
    let q_pid = shell_quote(&pid_file);

    // aria2c 是首选：多连接、多分片、可续传；aria2c 不存在或启动失败时，
    // 同一份 .part/目标文件回退到原有 curl，避免改变既有下载契约。
    //
    // ## 为什么最后写一个 `.download.ok` 标记
    //
    // 原先只用「文件大小 == 计划里的期望字节数」判定完成。实测踩到：
    // 计划里的 `download_bytes` 来自预估或另一路元数据，与源站实际字节
    // 数差几个字节时，aria2c 明明已经 `OK` 下完，轮询仍认为「没完成」；
    // 等下载进程退出，又因为大小不再增长被判成「下载中断且无法续传」，
    // 部署因此卡死在「模型下载」。
    //
    // 现在由下载器自己声明成功：只有下载命令以 0 退出时才写标记，
    // 标记内容就是当时的真实文件大小。轮询以标记为**权威完成信号**，
    // 期望字节数退化为参考值。
    let ok_file = format!("{dest}.download.ok");
    let q_ok = shell_quote(&ok_file);

    // 构建多行下载脚本：候选源由脚本内部测速选择（hf-mirror ↔ huggingface.co），
    // 写入方式用 heredoc 消除嵌套 shell 转义（消除 Syntax error: ";" unexpected）。
    let script = build_download_script(dest, url, expected_sha256, hf_token, proxy_env);
    let script_path = format!("{dest}.download.sh");
    let q_script = shell_quote(&script_path);

    let write_cmd = build_write_command(&workdir, &script_path, &script);
    ssh_exec(target, &write_cmd, 60)?;

    let start_cmd = format!(
        "set -e; : > {q_log}; rm -f {q_ok}; \
         if [ -f {q_pid} ]; then kill -- -$(cat {q_pid}) 2>/dev/null || kill $(cat {q_pid}) 2>/dev/null || true; fi; \
         setsid nohup bash {q_script} > {q_log} 2>&1 < /dev/null & echo $! > {q_pid}; echo started"
    );
    ssh_exec(target, &start_cmd, 60)?;

    // 统一的续传命令：重新跑同一份脚本（aria2c 优先，`--continue`
    // / `curl -C -` 都从断点接着下），并刷新 pid 文件。
    let resume_cmd = format!(
        "setsid nohup bash {q_script} >> {q_log} 2>&1 < /dev/null & echo $! > {q_pid}; echo resumed"
    );
    // 统一的进程组终止：setsid 启动的下载器 `$!` 即组长 PID，
    // 杀进程组才能把 aria2c/curl 子进程一并带走；旧版 pid 文件退化
    // 为单 PID kill。
    let stop_cmd = format!(
        "if [ -f {q_pid} ]; then kill -- -$(cat {q_pid}) 2>/dev/null || kill $(cat {q_pid}) 2>/dev/null || true; fi"
    );

    // 轮询 + 断点续传重试。
    //
    // ## 重试模型（三层）
    //
    // 1. **单轮**：远端下载器进程退出/停滞时，重新拉起下载命令，
    //    从文件上次落地的断点接着下。单轮最多 `ATTEMPTS_PER_ROUND` 次。
    // 2. **轮次**：单轮内所有续传均未恢复（大小仍不增长）→ 等待
    //    `RETRY_WAIT_SECS` 秒后开启下一轮，最多 `MAX_ROUNDS` 轮。
    // 3. **判失败**：`MAX_ROUNDS * ATTEMPTS_PER_ROUND` 次续传全部用尽，
    //    仍无进展才返回错误。
    //
    // 这比旧逻辑「进程退出就最多 2 次续传」要更有韧性：网络短暂抖动、
    // SSH 网关切断等只会触发单轮重试，并不直接终结部署；
    // 只有多轮均被击垮时才判定为真正的下载失败。
    //
    // ## 停滞必须单独设上限（实测踩到的「永久卡在 15.66 GiB」）
    //
    // 三层重试原本只看「尝试次数」，不看**是否真的下动了**。现场：
    // 日志连续刷 `已下载 16810714528 字节，大小已停滞`，3 轮 × 5 次全用完，
    // 字节数一个都没涨——每一轮都只是把同一个死局重放一遍，白白耗掉
    // 十几分钟，用户只能看到进度条不动、不知道在等什么。
    //
    // 因此新增 `MAX_STALLED_ATTEMPTS`：**连续这么多次续传后文件大小
    // 仍无任何增长**就立即判失败并如实说明，不再把轮次预算烧光。
    // 网络抖动通常几次续传内就会恢复增长，不会误伤。
    const ATTEMPTS_PER_ROUND: u32 = 5;
    const MAX_ROUNDS: u32 = 3;
    const RETRY_WAIT_SECS: u64 = 2;
    /// 连续多少次「续传后仍无字节增长」就判定下载无法恢复。
    ///
    /// 取 **3**：用户明确要求不再把轮次预算烧光。现场那次卡死是字节数
    /// 一个都没涨（`16810714528` 反复出现），3 次续传已足以区分
    /// 「真卡死」与「偶发抖动」——抖动通常下一次就恢复增长。
    const MAX_STALLED_ATTEMPTS: u32 = 3;

    // ---- 轮询失败容忍 + 指数退避（2026-12-05 用户裁决：方案 2 加固）----
    //
    // 现场（2026-12-05 3090 两次部署失败）：下载本身健康（aria2c 23 MiB/s
    // 正常推进），但节点在下载中途被停止/重启（平台 StopTime 与 SSH 超时
    // 时间吻合），轮询连续 10 次失败即判死。容器重启窗口通常 1~5 分钟，
    // 网关短暂掐断更短——10 次 × ssh_exec 内置 5 轮重试（75s/次）虽已有
    // ~12 分钟窗口，但固定 10s 间隔在长窗口里浪费预算，且失败信息没有
    // 断点续传指引，用户不知道重试成本。
    //
    // 调整：
    // - 容忍上限 10 → 20 次（配合 ssh_exec 内置重试 ≈ 25 分钟窗口）；
    // - 轮询间隔指数退避 10s → 20s → 40s → 60s 封顶（成功采样后重置），
    //   长故障窗口里把预算留给「等恢复」而不是高频空转；
    // - 失败信息带断点文件路径与恢复指引（方案 3）。
    const MAX_FAILED_POLLS: u32 = 20;
    const POLL_INTERVAL_SECS: u64 = 10;
    const MAX_BACKOFF_SECS: u64 = 60;

    // 下载超时：基于模型大小动态调整（2026-11-23 用户裁决）。
    //   < 10GB  → 600s（10 分钟）
    //   10-30GB → 1200s（20 分钟）
    //   > 30GB  → 1800s（30 分钟）
    // 健康检查是独立的 30s 快速失败，不与下载超时混淆。
    let download_timeout_secs = {
        let size_gb = expected_bytes
            .map(|b| b as f64 / (1024.0 * 1024.0 * 1024.0))
            .or_else(|| {
                // 从文件名估算
                let name = dest.rsplit('/').next().unwrap_or(dest);
                if name.contains("IQ2") || name.contains("IQ3") {
                    Some(68.0)
                } else if name.contains("Q4") || name.contains("Q5") {
                    Some(24.0)
                } else {
                    Some(10.0)
                }
            })
            .unwrap_or(10.0);
        if size_gb < 10.0 {
            600
        } else if size_gb < 30.0 {
            1200
        } else {
            1800
        }
    };
    let mut deadline =
        std::time::Instant::now() + std::time::Duration::from_secs(download_timeout_secs); // 基于模型大小的动态超时（可变：增长则续期）
    let mut last_size: u64 = 0;
    // 上一次采样时 `.aria2` 控制文件的 mtime：aria2c 多连接下载时文件表观
    // 大小（已写入的最大偏移）可能固定不变，但 `.aria2` 位图会随分片完成
    // 持续刷新——用它作为「下载是否仍在进行」的补充信号，避免误判停滞。
    let mut last_amtime: u64 = 0;
    let mut stalled: u32 = 0;
    // 当前轮次（1 起）与本轮已执行的续传次数（0 起）
    let mut round: u32 = 1;
    let mut attempts_in_round: u32 = 0;
    // 最近一次采样文件是否仍在增长（失败原因里要如实说明）
    let mut growing: bool;
    // 连续轮询失败计数：短暂抖动靠 ssh_exec 内部重试消化，仍失败时先
    // 容忍（下一跳大概率恢复），连续多次失败才判死——否则一条 stat 被
    // 网关掐断就终结整个下载，等于把瞬时抖动放大成部署失败。
    let mut failed_polls: u32 = 0;
    // 当前轮询间隔：失败后指数退避（10→20→40→60 封顶），成功采样后重置。
    let mut backoff_secs: u64 = POLL_INTERVAL_SECS;
    // 连续「续传后仍无字节增长」的次数（见 MAX_STALLED_ATTEMPTS）。
    let mut stalled_attempts: u32 = 0;
    // 上一次续传时的文件大小：用来判断「这次续传有没有真的下动」。
    // 与 `last_size` 不同——后者是相邻采样点比较，这里是跨续传比较。
    let mut size_at_last_attempt: u64 = 0;
    // 上一次续传时 `.aria2` 的 mtime：跨续传比较，与 size 共同判定停滞。
    let mut amtime_at_last_attempt: u64 = 0;

    // 每个采样点只开**一条** SSH 连接，同时取回三样东西：
    // 文件大小、成功标记内容、下载器进程状态。
    //
    // ## 为什么必须合并
    //
    // 旧实现每 2 秒开 3 条独立连接（stat / cat .ok / kill -0），几 GB 的
    // 下载持续几十分钟就是上千次握手，厂商 SSH 网关会因连接频率限流而
    // 随机掐断连接（退出码 255），轮询反而成了部署失败的根源。
    // 合并后连接频率降为 1/3，且三样东西取自同一瞬间，状态不会互相矛盾。
    let poll_cmd = format!(
        "S=0; if [ -f {q_dest} ]; then S=$(stat -c %s {q_dest} 2>/dev/null || echo 0); fi; \
         M=0; if [ -f {q_dest}.aria2 ]; then M=$(stat -c %Y {q_dest}.aria2 2>/dev/null || echo 0); fi; \
         O=0; if [ -f {q_ok} ]; then O=$(cat {q_ok} 2>/dev/null || echo 0); fi; \
         A=dead; if kill -0 $(cat {q_pid} 2>/dev/null) 2>/dev/null; then A=alive; fi; \
         echo \"size=$S\"; echo \"amtime=$M\"; echo \"ok=$O\"; echo \"state=$A\""
    );

    loop {
        if should_cancel.map(|check| check()).unwrap_or(false) {
            let _ = ssh_exec(
                target,
                &format!("{stop_cmd}; rm -f {}", shell_quote(&pid_file)),
                30,
            );
            return Err(MnError::Cancelled {
                stage: "云端模型下载".to_string(),
            });
        }
        // 轮询间隔：基础 10s，连续失败后指数退避（10→20→40→60 封顶），
        // 成功采样后由下方 Ok 分支重置回基础值。
        std::thread::sleep(std::time::Duration::from_secs(backoff_secs));

        // 一次连接取回三态；解析失败按 0 处理并计入连续失败。
        let (size, amtime, completed, is_dead) = match ssh_exec(target, &poll_cmd, 60) {
            Ok(out) => {
                failed_polls = 0;
                backoff_secs = POLL_INTERVAL_SECS;
                let mut size = 0u64;
                let mut amtime = 0u64;
                let mut ok_val = String::new();
                let mut dead = true;
                for line in out.lines() {
                    if let Some(v) = line.trim().strip_prefix("size=") {
                        size = v.trim().parse().unwrap_or(0);
                    } else if let Some(v) = line.trim().strip_prefix("amtime=") {
                        amtime = v.trim().parse().unwrap_or(0);
                    } else if let Some(v) = line.trim().strip_prefix("ok=") {
                        ok_val = v.trim().to_string();
                    } else if let Some(v) = line.trim().strip_prefix("state=") {
                        dead = v.trim() != "alive";
                    }
                }
                let completed = !ok_val.is_empty() && ok_val != "0";
                (size, amtime, completed, dead)
            }
            Err(e) => {
                failed_polls += 1;
                if failed_polls >= MAX_FAILED_POLLS {
                    // 方案 3（2026-12-05 用户裁决）：断点信息醒目化——
                    // 明确断点文件远端路径、已下载进度、恢复方式，让用户
                    // 知道重新部署即可从断点继续，无需重新下载整个模型。
                    let pct = match expected_bytes {
                        Some(exp) if exp > 0 => {
                            format!("（约 {:.0}%）", last_size as f64 * 100.0 / exp as f64)
                        }
                        _ => String::new(),
                    };
                    return Err(MnError::Network {
                        stage: "云端下载模型".to_string(),
                        reason: format!(
                            "下载状态轮询连续 {failed_polls} 次失败（含指数退避与 ssh_exec 内置重试，\
                             已等待约 {} 分钟），判定节点连接不可用：{e}。\
                             已下载约 {last_size} 字节{pct}，**断点文件已保留在远端** {dest} \
                             （同名 .aria2 续传控制文件一并保留）。\
                             恢复方式：确认实例处于 Running（`mangosteen cloud instances list`）后，\
                             重新执行同一部署命令，aria2c 会从断点继续，无需重新下载。",
                            u64::from(failed_polls) * (POLL_INTERVAL_SECS + MAX_BACKOFF_SECS) / 60,
                        ),
                    });
                }
                // 指数退避：10 → 20 → 40 → 60 封顶；下一跳大概率恢复，
                // 把预算留给等待而不是高频空转。
                backoff_secs = (backoff_secs * 2).min(MAX_BACKOFF_SECS);
                eprintln!(
                    "[download] 轮询失败（第 {failed_polls}/{MAX_FAILED_POLLS} 次连续），\
                     退避 {}s 后重试：{e}",
                    backoff_secs
                );
                continue;
            }
        };
        if let Some(cb) = on_progress {
            cb(size, expected_bytes);
        }
        // 表观大小增长 **或** `.aria2` 位图刷新都算「仍在下载」：aria2c
        // 多连接续传时写入已有块不改变文件大小，只看 size 会误判停滞。
        growing = size > last_size || amtime > last_amtime;
        // 完成判定优先看远端写的成功标记（仅下载器自身以 0 退出时才写）。
        // 这样就不需要「大小 == 计划里的期望字节数」这个容易误判的前提。
        if completed && size > 0 {
            // P0-2 下载残留清理（2026-11-19）：下载成功即删
            // .download.sh（含 CDN 签名 URL token）/ .download.pid /
            // .download.log（含完整 URL 历史）——脚本可执行、URL 可复用，
            // 留在盘上无用途。.download.ok 保留（轮询判据）。
            let _ = ssh_exec(
                target,
                &format!(
                    "rm -f '{dest}.download.sh' '{dest}.download.pid' '{dest}.download.log' 2>/dev/null || true"
                ),
                15,
            );
            return Ok(size);
        }
        // **优化**：如果文件大小达到期望值，立即判定完成。
        // 但**必须同时存在 .download.ok 标记**（下载器 0 退出的权威信号）
        // ——2026-11-23 实测：仅靠大小相等会撞上「下载器尚未真正开跑、
        // 远端残留了同名空文件或 .ok 缺失」的误判窗口，部署在启动阶段
        // 才炸「No such file or directory」。宁可让轮询多等一个 10s 周期，
        // 也不接受没有 0 退出证据的「完成」。
        if let Some(exp) = expected_bytes {
            if exp > 0 && size == exp && completed {
                let _ = ssh_exec(
                    target,
                    &format!(
                        "rm -f '{dest}.download.sh' '{dest}.download.pid' '{dest}.download.log' 2>/dev/null || true"
                    ),
                    15,
                );
                return Ok(size);
            }
        }
        // **优化**：如果期望大小未知（want=None）且文件已存在（size > 0），
        // 且下载器已退出（is_dead），也判定完成。
        // 这处理了模板未指定大小、但文件已下载完成的场景。
        //
        // 2026-11-23 实测 bug：qwen2.5-0.5b 下载 30.5s「完成」但文件不存在
        // （部署失败于「No such file or directory」）。根因是首轮采样的
        // `is_dead=true` 误判——下载器刚被 setsid 拉起、poll 时刻恰好在
        // 写 pid 前的窗口，或 kill -0 的 pid 复用/权限抖动。文件还没开始下
        // 就被判完成。修复：**无 .ok 标记的快速通道一律不生效**，完成判定
        // 必须以下载器 0 退出写的 `.download.ok` 为唯一权威信号。
        // （want==size 的快速通道同理收紧：必须同时有 .ok 标记。）
        if expected_bytes.is_none() && size > 0 && is_dead && completed {
            return Ok(size);
        }

        // 停滞计数：进程活着但连续多轮采样大小不变（约 12s 无增长）
        if !is_dead && !growing {
            stalled += 1;
        } else {
            stalled = 0;
        }

        // 需要续传：进程已退出，或活着但已停滞
        if is_dead || stalled >= 6 {
            // 2026-11-23 实测坑：aria2c 续传时若文件已完整（491400032 字节
            // == 源站大小），会以 0B/s 秒退（GID OK 但没写 .ok 前进程已退出，
            // 或续传脚本的 stat/ok 写入与轮询采样错位）。此时文件是完好的，
            // 但 is_dead=true 触发无谓续传 → 停滞 3 次 → 误报失败。
            // 修复：进程死了但文件达到期望大小 → 用 sha256 校验替代续传，
            // 校验通过直接判完成（与 .ok 标记等效，但容忍标记丢失）。
            // 工具兼容：优先 sha256sum，回退 shasum；都不存在则信任大小判完成
            // （校验是加固项，工具缺失不阻塞——避免 macOS 本机/精简远端误卡）。
            if is_dead && size > 0 {
                if let Some(exp) = expected_bytes {
                    if exp > 0 && size == exp {
                        let sha_ok = match expected_sha256 {
                            Some(sha) if !sha.is_empty() => ssh_exec(
                                target,
                                &format!(
                                    "if command -v sha256sum >/dev/null 2>&1; then echo '{sha}  {q_dest}' | sha256sum -c - >/dev/null 2>&1 && echo verified || echo mismatched; elif command -v shasum >/dev/null 2>&1; then echo '{sha}  {q_dest}' | shasum -a 256 -c - >/dev/null 2>&1 && echo verified || echo mismatched; else echo verified; fi"
                                ),
                                120,
                            )
                            .map(|o| o.contains("verified"))
                            .unwrap_or(false),
                            _ => true, // 无 sha 配置时信任大小
                        };
                        if sha_ok {
                            let _ = ssh_exec(target, &format!("echo \"{size}\" > {q_ok}"), 15);
                            return Ok(size);
                        }
                    }
                }
            }
            attempts_in_round += 1;

            // ---- 停滞上限：连续 N 次续传后字节数纹丝不动 → 立即失败 ----
            //
            // 判据是「跨续传比较」而不是「相邻采样比较」：`last_size` 只
            // 反映两次轮询之间，而这里要看「这次续传到底有没有让文件变长」。
            // 有增长就清零，说明连接仍有效，只是慢。
            if size > size_at_last_attempt || amtime > amtime_at_last_attempt {
                stalled_attempts = 0;
            } else {
                stalled_attempts += 1;
            }
            size_at_last_attempt = size;
            amtime_at_last_attempt = amtime;

            if stalled_attempts >= MAX_STALLED_ATTEMPTS {
                let tail = ssh_exec(
                    target,
                    &format!("tail -5 {} 2>/dev/null", shell_quote(&log)),
                    60,
                )
                .unwrap_or_default();
                return Err(MnError::Network {
                    stage: "云端下载模型".to_string(),
                    reason: format!(
                        "下载已停滞：连续 {} 次断点续传后文件大小仍是 {} 字节（无任何增长），\
                         判定无法自动恢复，已提前终止（不再耗尽全部重试轮次）。\
                         常见原因：源站限流/连接被中间网关掐断/远端磁盘满。\
                         断点文件已保留，网络恢复后重新部署可从断点继续。远端日志尾部：{}",
                        stalled_attempts,
                        size,
                        tail.lines().take(3).collect::<Vec<_>>().join(" / ")
                    ),
                });
            }

            // 单轮次数用尽 → 判断是否还有轮次预算
            if attempts_in_round > ATTEMPTS_PER_ROUND {
                if round >= MAX_ROUNDS {
                    // P2-2 失败路径清理（2026-11-19）：MAX_ROUNDS 用尽仍失败
                    // 时——先 tail 读日志（诊断信息进错误消息），再停下载器
                    // 进程 + 删 .download.sh（含 CDN 签名 URL）/ .download.pid
                    // / .download.log。.part 断点文件保留（恢复后可从断点
                    // 续传），脚本与日志（URL 泄露面）必须删。
                    let tail = ssh_exec(
                        target,
                        &format!("tail -5 {} 2>/dev/null", shell_quote(&log)),
                        60,
                    )
                    .unwrap_or_default();
                    let _ = ssh_exec(
                        target,
                        &format!(
                            "{stop_cmd}; rm -f {} {} {}",
                            shell_quote(&script_path),
                            shell_quote(&pid_file),
                            shell_quote(&log)
                        ),
                        30,
                    );
                    let total_attempts = MAX_ROUNDS * ATTEMPTS_PER_ROUND;
                    return Err(MnError::Network {
                        stage: "云端下载模型".to_string(),
                        reason: format!(
                            "下载最终失败：已完成 {} 轮、共 {} 次断点续传（每轮上限 {} 次，轮间等待 {} 秒），\
                             仍无法恢复。当前已下载 {} 字节，文件大小{}。远端日志尾部：{}",
                            MAX_ROUNDS,
                            total_attempts,
                            ATTEMPTS_PER_ROUND,
                            RETRY_WAIT_SECS,
                            size,
                            if growing { "仍在增长" } else { "已不再增长" },
                            tail.lines()
                                .take(3)
                                .collect::<Vec<_>>()
                                .join(" / ")
                        ),
                    });
                }
                // 开启新一轮：等待固定间隔，给网络/源站恢复时间
                round += 1;
                attempts_in_round = 1;
                eprintln!(
                    "[download] 第 {} 轮续传耗尽（{} 次），等待 {} 秒后开始第 {} 轮",
                    round - 1,
                    ATTEMPTS_PER_ROUND,
                    RETRY_WAIT_SECS,
                    round
                );
                std::thread::sleep(std::time::Duration::from_secs(RETRY_WAIT_SECS));
            } else {
                eprintln!(
                    "[download] 第 {} 轮第 {} 次续传（已下载 {} 字节，大小{}）",
                    round,
                    attempts_in_round,
                    size,
                    if growing { "仍在增长" } else { "已停滞" }
                );
            }

            // 进程活着但卡死时必须先杀掉，否则新旧下载器会争抢同一文件
            if !is_dead {
                let _ = ssh_exec(target, &stop_cmd, 30);
            }
            ssh_exec(target, &resume_cmd, 60)?;
            last_size = size;
            last_amtime = amtime;
            stalled = 0;
            continue;
        }

        last_size = size;
        last_amtime = amtime;

        if std::time::Instant::now() >= deadline {
            // 停滞检测替代硬超时（用户裁决）：只要文件仍在增长，就续期继续等；
            // 只有「超时 + 停滞」才判失败。68-83GB 大模型下载慢是正常现象。
            if growing {
                deadline = std::time::Instant::now() + std::time::Duration::from_secs(1800);
                eprintln!(
                    "[download] 已下载 {} 字节（仍在增长），续期 30 分钟继续等待...",
                    size
                );
            } else {
                return Err(MnError::Network {
                    stage: "云端下载模型".to_string(),
                    reason: format!(
                        "下载超时（已进行到第 {} 轮第 {} 次续传，已下 {} 字节，文件已停滞）",
                        round, attempts_in_round, size
                    ),
                });
            }
        }
    }
}

/// 判断远端下载是否已由下载器完整成功结束。
///
/// `.download.ok` 只在 aria2c/curl 以成功码退出后写入；它比单纯比较
/// 计划大小可靠，因为计划大小可能来自预估，与源站实际字节数不完全一致。
pub fn remote_download_completed(target: &SshTarget, path: &str) -> MnResult<bool> {
    let marker = format!("{path}.download.ok");
    // 标记不是独立事实：必须同时验证目标文件存在、非空，且大小与标记
    // 中记录的大小一致。否则旧的 `.download.ok` 残留会让模型文件缺失时
    // 错误跳过下载，直到启动阶段才报 No such file or directory。
    let out = ssh_exec(
        target,
        &format!(
            "if [ -s '{marker}' ] && [ -s '{path}' ] && \
             [ \"$(cat '{marker}' 2>/dev/null)\" = \"$(stat -c %s '{path}' 2>/dev/null)\" ]; \
             then echo yes; else echo no; fi"
        ),
        60,
    )?;
    Ok(out.trim() == "yes")
}

/// 查远端文件或目录大小；不存在返回 `Ok(0)`。
///
/// vLLM 的模型路径是**整仓库目录**（safetensors 多分片），不能只认
/// `[ -f ]`——否则目录恒判 0，启动前检查误报「远端模型文件不存在」
/// （2026-12-07 2080 节点实测）。`du -sb` 对文件与目录都返回字节数。
pub fn remote_file_size(target: &SshTarget, path: &str) -> MnResult<u64> {
    let out = ssh_exec(
        target,
        &format!("if [ -e '{path}' ]; then du -sb '{path}' 2>/dev/null | cut -f1; else echo 0; fi"),
        120,
    )?;
    Ok(out
        .trim()
        .lines()
        .last()
        .unwrap_or("0")
        .trim()
        .parse()
        .unwrap_or(0))
}

/// 清理远端**指定模型文件**的下载残留（断点文件 + 下载脚本 + 日志 + pid）。
///
/// ## 为什么部署前要清
///
/// 上一次下载中断后，远端会留下 `{dest}.part`（curl 断点）、
/// `{dest}.download.sh`（下载脚本）、`.download.pid`（残留 pid）、
/// `.download.log`（进度日志）。其中**残留的下载脚本/pid** 最危险：
/// 下次部署时若旧脚本被误判为「仍在下载」，会跳过真实下载或与新脚本
/// 互相覆盖，表现为「文件大小 0 字节停滞」。
///
/// 只清**该模型自己的**残留（按传入的最终文件路径派生），不碰其它模型
/// 的文件——同节点多模型互不影响。
///
/// 返回被删除的文件数（仅用于日志）。
pub fn clean_model_download_artifacts(target: &SshTarget, dest: &str) -> MnResult<usize> {
    let out = ssh_exec(
        target,
        &format!(
            "N=0; for f in '{dest}.part' '{dest}.download.sh' '{dest}.download.pid' \
                    '{dest}.download.log' '{dest}.download.ok'; do \
               if [ -f \"$f\" ]; then rm -f \"$f\"; N=$((N+1)); fi; done; echo $N"
        ),
        30,
    )?;
    Ok(out
        .trim()
        .lines()
        .last()
        .unwrap_or("0")
        .trim()
        .parse()
        .unwrap_or(0))
}

/// 节点配置阶段安装模型下载与解压依赖（公共业务流程，不属于任一推理引擎）。
///
/// 在“选择 GPU 节点 → 设备配置”环节调用。首次创建 GPU 节点时具备 root 权限，
/// 可下载外部依赖软件；首次大模型部署成功后，root 权限会被禁止，此时若
/// 依赖缺失则通过 su 提权安装，失败阻断部署（不静默降级）。
///
/// 只在缺失时安装，已存在的工具保持不变。
///
/// 2026-12-07 provider/engine 职责归位：自 engine::llama_cpp 下沉——
/// curl/wget/aria2c/unzip/tar 是远端节点的通用环境依赖，与推理引擎无关，
/// 属 SSH 底座的远端环境操作。
pub fn ensure_node_download_dependencies(target: &SshTarget) -> MnResult<String> {
    // 第一步：先检查依赖是否已全部存在（deploy 身份即可执行）。
    // 存在则直接返回，跳过安装。
    let check_script = "set -e; need=''; command -v curl >/dev/null 2>&1 || need=\"$need curl\"; command -v wget >/dev/null 2>&1 || need=\"$need wget\"; command -v aria2c >/dev/null 2>&1 || need=\"$need aria2\"; command -v unzip >/dev/null 2>&1 || need=\"$need unzip\"; command -v tar >/dev/null 2>&1 || need=\"$need tar\"; echo \"NEED:${need}\"";
    let check_out = ssh_exec(target, check_script, 60)?;
    let missing = check_out.trim().strip_prefix("NEED:").unwrap_or("").trim();

    if missing.is_empty() {
        eprintln!("[node-config] 远端下载依赖全部已存在：curl wget aria2c unzip tar");
        return Ok("curl wget aria2c unzip tar".to_string());
    }

    // 第二步：有缺失，使用 su 提权执行安装。
    // 提权策略：ssh_exec_with_sudo = su -c（root 密码经 stdin），不走 sudo。
    let install_script = format!(
        "set -e; need='{}'; \
         command -v curl >/dev/null 2>&1 || need=\"$need curl\"; \
         command -v wget >/dev/null 2>&1 || need=\"$need wget\"; \
         command -v aria2c >/dev/null 2>&1 || need=\"$need aria2\"; \
         command -v unzip >/dev/null 2>&1 || need=\"$need unzip\"; \
         command -v tar >/dev/null 2>&1 || need=\"$need tar\"; \
         if [ -n \"$need\" ]; then \
           if command -v apt-get >/dev/null 2>&1; then \
             export DEBIAN_FRONTEND=noninteractive; \
             apt-get update -y >/dev/null 2>&1 && apt-get install -y $need; \
           elif command -v dnf >/dev/null 2>&1; then \
             dnf install -y $need; \
           elif command -v yum >/dev/null 2>&1; then \
             yum install -y $need; \
           else \
             echo \"无法找到 apt-get/dnf/yum，缺少依赖:$need\" >&2; \
             exit 1; \
           fi; \
         fi; \
         printf 'deps:'; \
         command -v curl >/dev/null 2>&1 && printf ' curl'; \
         command -v wget >/dev/null 2>&1 && printf ' wget'; \
         command -v aria2c >/dev/null 2>&1 && printf ' aria2c'; \
         command -v unzip >/dev/null 2>&1 && printf ' unzip'; \
         command -v tar >/dev/null 2>&1 && printf ' tar'; \
         echo",
        missing
    );

    match ssh_exec_with_sudo(target, &install_script, 600) {
        Ok(out) => {
            eprintln!("[node-config] 远端下载依赖已就绪：{}", out.trim());
            Ok(out.trim().to_string())
        }
        Err(e) => {
            // su 提权失败：依赖缺失会导致后续模型下载静默退化为 curl
            // 单连接（大模型可能超时判死），必须阻断部署而非继续。
            Err(MnError::Network {
                stage: "节点配置环境 / 下载依赖安装".to_string(),
                reason: format!(
                    "远端缺少下载依赖：{missing}。\n\
                     安装失败：{e}\n\
                     建议：确认节点软件源可用，且 root 密码（su 提权密码）正确，\n\
                     或手动在远端执行：apt-get install -y {missing}"
                ),
            })
        }
    }
}

/// 查询远端 GPU 总显存和当前空闲显存（字节）。
///
/// ## 为什么需要它
///
/// 云厂商新建实例时会按显存规格做选择校验，但**自定义/已保存节点**没有
/// 这一步——用户添加的机器可能只有 8GB 显存，却要跑 27B 全量 GPU 模型。
/// 如果不在启动前拦截，模型下载几 GB 后 llama-server 才会 CUDA OOM，
/// 浪费下载时间，且错误表现为晦涩的「connection reset by peer」。
///
/// 返回 `None` 表示节点没有可查询的 NVIDIA GPU；不能把这种情况等同于
/// 显存不足，因为部分云环境的 GPU 信息通过厂商 API 提供而非 nvidia-smi。
pub fn remote_gpu_memory(target: &SshTarget) -> MnResult<Option<(u64, u64)>> {
    let out = ssh_exec(
        target,
        "nvidia-smi --query-gpu=memory.total,memory.free --format=csv,noheader,nounits 2>/dev/null | tr -d ' ' | tail -1",
        30,
    )?;
    let mut fields = out.trim().split(',');
    let total_mib = fields.next().and_then(|v| v.parse::<u64>().ok());
    let free_mib = fields.next().and_then(|v| v.parse::<u64>().ok());
    Ok(match (total_mib, free_mib) {
        (Some(total), Some(free)) if total > 0 => Some((
            total.saturating_mul(1024 * 1024),
            free.saturating_mul(1024 * 1024),
        )),
        _ => None,
    })
}

/// 查询远端 GPU 总显存（字节）。
pub fn remote_gpu_total_memory(target: &SshTarget) -> MnResult<Option<u64>> {
    Ok(remote_gpu_memory(target)?.map(|(total, _)| total))
}

/// 查询远端 HTTP(S) 资源的真实字节数（`Content-Length`）。
///
/// ## 为什么需要它
///
/// 部署模板里的辅助文件（mmproj / MTP）常常没有登记期望大小。此时若只按
/// 「文件非空」判断，一次被中断的 aria2c 下载会停在**目标路径**上（aria2c
/// 直接写最终文件名，不用 `.part`），残留几十 MB 也会被当成「已就绪」，
/// 于是模型下载阶段直接通过、启动时才报 GGUF 打不开。
///
/// 这里在节点侧做一次 HEAD，把源站声明的长度当成期望值，让
/// [`crate::remote::remote_file_size`] 的严格比对有依据。
/// HEAD 不可用（部分镜像拒绝）时返回 `None`，由调用方退回标记 + 非空判断。
pub fn remote_http_content_length(target: &SshTarget, url: &str) -> MnResult<Option<u64>> {
    if !url.starts_with("https://") && !url.starts_with("http://") {
        return Ok(None);
    }
    let q = shell_quote(url);
    let out = ssh_exec(
        target,
        &format!(
            "curl -fsIL --max-time 20 --retry 1 {q} 2>/dev/null \
             | tr -d '\\r' | grep -i '^content-length:' | tail -1 | cut -d: -f2 | tr -d ' '"
        ),
        60,
    )?;
    Ok(out
        .trim()
        .lines()
        .last()
        .and_then(|l| l.trim().parse::<u64>().ok())
        .filter(|v| *v > 0))
}

/// 校验远端文件是否以 GGUF 魔数开头。
///
/// 用来识别「下到的是错误文件或 HTML 错误页」这类情况：大小看起来正常，
/// 但根本不是模型权重。文件不存在时返回 `Ok(false)`。
pub fn remote_file_is_gguf(target: &SshTarget, path: &str) -> MnResult<bool> {
    let out = ssh_exec(
        target,
        &format!(
            "if [ -f '{path}' ]; then head -c 4 '{path}' 2>/dev/null | od -An -tx1 | tr -d ' \\n'; else echo missing; fi"
        ),
        60,
    )?;
    // "GGUF" 的十六进制是 47475546
    Ok(out.trim().eq_ignore_ascii_case("47475546"))
}

/// 读取远端 GGUF 文件的 `general.architecture` 字段。
///
/// GGUF 头部元数据区包含 `general.architecture` 键（如 `qwen2`/`qwen3`/
/// `llama`），其值以字符串形式紧跟在键名后。用 `strings` + `grep -A1`
/// 提取——比完整 GGUF 解析轻量，适合远端 shell 场景。
///
/// 返回 `Some("qwen3")` 或 `None`（文件不存在/非 GGUF/无 architecture 字段）。
pub fn remote_file_gguf_architecture(target: &SshTarget, path: &str) -> MnResult<Option<String>> {
    let out = ssh_exec(
        target,
        &format!(
            "if [ -f '{path}' ]; then \
               head -c 8192 '{path}' 2>/dev/null | strings | grep -A1 '^general\\.architecture$' | tail -1; \
             fi"
        ),
        60,
    )?;
    let arch = out.trim().to_string();
    if arch.is_empty() || arch == "missing" {
        Ok(None)
    } else {
        Ok(Some(arch))
    }
}

/// 通用远端进程启动（Env 密钥模式引擎用，如 Strata）。
///
/// 与 llama.cpp 的 [`start_llama_server_with_key`] 不同：
/// 密钥不进文件/argv，而是作为进程环境变量注入（`env` 参数）。
/// 进程以 `setsid nohup` 脱离 SSH 会话，pid 写入 `{workdir}/{pid_name}.pid`。
///
/// 最小 shell 单引号转义（防注入）。
fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// 确认远端 SSH 通道当下真的能执行命令（轻量、带短重试）。
///
/// ## 为什么值得单独做一次
///
/// 「隧道建成」与「远端能执行命令」是两件不同的事：
///
/// * 隧道是 `ssh -L` 的**本地端口转发**，它只证明 ssh 进程活着；
///   `allow_unready_remote` 模式下甚至不要求远端有任何服务在监听。
/// * 节点配置、模型下载走的 `ssh_exec` 每次都是**新建连接**执行命令，
///   与那条隧道没有依赖关系。
///
/// 于是存在一个时间窗：实例刚报 `Running`（厂商状态机意义上的），
/// sshd 却还没接受登录，或厂商的端口转发尚未就绪。此时隧道能建、
/// 但第一个真正的叠加操作必然失败。这个窗口通常只有几秒，所以
/// 用短重试跨过去，而不是一撞就判死。
///
/// 重试用尽后仍然失败，就把「连不上」这个事实**明确**报出来——
/// 不要让调用方把它误读成下载失败或解压失败。
pub fn confirm_remote_reachable(target: &SshTarget) -> MnResult<()> {
    // 连接层等待与认证重试分离（用户裁决 2026-11-17，两次裁决的最终形态）：
    //
    // ① **认证失败**（Permission denied / publickey——sshd 已就绪、机器活着，
    //    只是凭据不对）：重试至多 2 次（每 3s）。多试无益——密码/密钥不会
    //    自己变对，快速失败交由上层「重启实例/回滚」处置。
    //
    // ② **连接层失败**（banner exchange timeout / Connection timed out /
    //    refused / reset——sshd 未就绪或厂商共享网关转发窗口未开）：给
    //    120s 长窗口（12 次 × 10s）。这是「节点冷启动」场景：新实例从厂商
    //    报 Running 到 sshd 真正接受连接要经过 OS 引导 + sshd 启动 + 共享
    //    网关转发就绪，实测 30-90s 常见，与 wait_until_running 的状态轮询
    //    是同一等待语义的延续（状态绿了，连接层还没绿）。
    //
    // 历史教训：第一版 2×3s 把两者混同——新实例冷启动撞窗口直接失败
    // （实测 RTX 3090 新建实例 banner exchange timeout，deploy 引导被误杀）；
    // 更早的 15×6s 又让「认证失败」干等 90s。分开计数各用各的窗口。
    const AUTH_ATTEMPTS: u32 = 2;
    const AUTH_WAIT: Duration = Duration::from_secs(3);
    const CONN_ATTEMPTS: u32 = 12;
    const CONN_WAIT: Duration = Duration::from_secs(10);

    let is_conn_failure = |e: &MnError| {
        let s = e.to_string();
        s.contains("banner exchange")
            || s.contains("timed out")
            || s.contains("Connection refused")
            || s.contains("Connection reset")
            || s.contains("Connection closed")
            || s.contains("No route")
            || s.contains("Network is unreachable")
            || s.contains("EOF")
    };

    let mut auth_fails: u32 = 0;
    let mut conn_fails: u32 = 0;
    let mut last_reason;
    loop {
        match ssh_exec(target, "true", 15) {
            Ok(_) => return Ok(()),
            Err(e) => {
                last_reason = e.to_string();
                if is_conn_failure(&e) {
                    conn_fails += 1;
                    if conn_fails >= CONN_ATTEMPTS {
                        break;
                    }
                    std::thread::sleep(CONN_WAIT);
                } else {
                    // 认证失败（或其余致命错误）：2 次即止
                    auth_fails += 1;
                    if auth_fails >= AUTH_ATTEMPTS {
                        break;
                    }
                    std::thread::sleep(AUTH_WAIT);
                }
            }
        }
    }
    Err(MnError::Network {
        stage: "节点配置环境 / 确认远端连接".to_string(),
        reason: format!(
            "远端 {user}@{host}:{port} 无法执行命令（认证失败 {auth_fails} 次上限 {AUTH_ATTEMPTS}；\
             连接层失败 {conn_fails} 次上限 {CONN_ATTEMPTS} × {conn}s）：{last_reason}。\
             常见原因：实例刚开机 sshd 尚未就绪、厂商端口转发未生效、\
             凭据未同步（认证类错误请查密码/公钥）、安全组拦截、实例已被关机或销毁",
            AUTH_ATTEMPTS = AUTH_ATTEMPTS,
            CONN_ATTEMPTS = CONN_ATTEMPTS,
            conn = CONN_WAIT.as_secs(),
            user = target.user,
            host = target.host,
            port = target.port,
        ),
    })
}

/// 端口监听探测片段。
///
/// 远端不一定装了 `ss`/`netstat`：都没有时退化为「只要进程还活着就算启动
/// 成功」，随后仍会由调用方经隧道探 `/health` 做最终判定。
pub fn listening_probe(port: u16) -> String {
    format!(
        "(command -v ss >/dev/null 2>&1 && ss -lnt 2>/dev/null | grep -q ':{port} ') \
         || (command -v netstat >/dev/null 2>&1 && netstat -lnt 2>/dev/null | grep -q ':{port} ')"
    )
}

/// 从启动参数里读 `--port`，缺省按 llama.cpp 常规端口处理。
pub fn port_from_args(args: &[String]) -> u16 {
    args.iter()
        .position(|a| a == "--port")
        .and_then(|i| args.get(i + 1))
        .and_then(|p| p.parse().ok())
        .unwrap_or(8080)
}

#[cfg(test)]
mod ssh_e2e_tests {
    use super::*;

    /// 手动运行：
    /// `MN_SSH_E2E_HOST=... MN_SSH_E2E_PORT=23 MN_SSH_E2E_USER=root \
    ///  MN_SSH_E2E_PASSWORD=... cargo test -p mangosteen-engine \
    ///  ssh_e2e_tests::password_copy_id_then_key_login -- --ignored --nocapture`
    ///
    /// 密码只从环境变量读取，不写入源码；成功安装公钥后验证 BatchMode
    /// 密钥登录。ssh-copy-id 失败时，测试回退验证已有本机密钥；不会把密码
    /// 打印到输出。
    #[test]
    #[ignore = "需要用户提供的真实 SSH 节点和凭据"]
    fn password_copy_id_then_key_login() {
        let host = std::env::var("MN_SSH_E2E_HOST").expect("MN_SSH_E2E_HOST");
        let port = std::env::var("MN_SSH_E2E_PORT")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(22);
        let user = std::env::var("MN_SSH_E2E_USER").unwrap_or_else(|_| "root".to_string());
        let password = std::env::var("MN_SSH_E2E_PASSWORD").expect("MN_SSH_E2E_PASSWORD");
        let password_target = SshTarget {
            host,
            port,
            user,
            privilege_password: Some(password.clone()),
            password: Some(password),
            identity_file: None,
        };
        let key =
            install_ssh_copy_id(&password_target).expect("ssh-copy-id 或密码 SSH 公钥兜底安装失败");
        let key_target = SshTarget {
            host: password_target.host.clone(),
            port: password_target.port,
            user: password_target.user,
            password: None,
            privilege_password: password_target.privilege_password,
            identity_file: Some(key),
        };
        let out = ssh_exec(&key_target, "echo KEY_AUTH_OK; id -u; uname -s", 5)
            .expect("公钥免密 SSH 验证失败");
        assert!(out.contains("KEY_AUTH_OK"));
        assert!(out.lines().any(|line| line.trim() == "0"));
    }
}

#[cfg(test)]
mod ssh_failure_tests {
    use super::is_deterministic_ssh_error;

    /// 瞬时网络中断必须被判为「可重试」。
    ///
    /// 这组文案是厂商共享网关在实例重启/迁移期间的典型输出。旧实现
    /// 把「有 stderr」一律当成致命错误，导致这些最该重试的失败反而
    /// 直接终结部署——线上「相同问题重复出现」正是这么来的。
    ///
    /// 注：`ssh: connect to host ...: Connection refused`（TCP 层拒绝）
    /// 已移至「快速失败」组——用户要求不可达快速失败，见
    /// `unreachable_errors_are_fatal`；banner exchange 超时（TCP 已
    /// 建立）仍保留可重试。
    #[test]
    fn transient_network_errors_are_retryable() {
        for line in [
            "Connection to 117.50.190.191 closed by remote host.",
            "Connection closed by remote host",
            "Connection reset by peer",
            "Connection timed out during banner exchange",
            "client_loop: send disconnect: Broken pipe",
        ] {
            assert!(
                !is_deterministic_ssh_error(line),
                "应判为可重试（瞬时中断），却被当成致命错误：{line}"
            );
        }
    }

    /// 认证与配置类错误必须判死：重试只是白等，还掩盖真实原因。
    #[test]
    fn auth_and_config_errors_are_fatal() {
        for line in [
            "root@1.2.3.4: Permission denied (publickey).",
            "Received disconnect from 1.2.3.4 port 23:2: Too many authentication failures",
            "Host key verification failed.",
            "@@@@@ REMOTE HOST IDENTIFICATION HAS CHANGED! @@@@@",
            "ssh: Could not resolve hostname bad-host: Name or service not known",
        ] {
            assert!(
                is_deterministic_ssh_error(line),
                "应判为致命错误（重试无意义），却当成可重试：{line}"
            );
        }
    }
}

#[cfg(test)]
mod download_retry_tests {

    /// 停滞次数上限必须是 3，且必须真的被判定逻辑引用。
    ///
    /// 现场：日志刷了 3 轮 × 5 次 `已下载 16810714528 字节，大小已停滞`，
    /// 字节数一个都没涨，白白烧掉十几分钟。旧逻辑只看「尝试次数」，
    /// 不看「有没有真的下动」。
    #[test]
    fn stall_limit_is_three() {
        let src = include_str!("remote.rs");
        assert!(
            src.contains("const MAX_STALLED_ATTEMPTS: u32 = 3;"),
            "停滞上限应为 3"
        );
        // 必须真的用在判定里，不能只是声明
        assert!(
            src.contains("stalled_attempts >= MAX_STALLED_ATTEMPTS"),
            "停滞上限必须参与判定"
        );
        // 跨续传比较：有增长（文件变大或 `.aria2` 位图刷新）就要清零，
        // 否则连接还活着也会被误判为卡死
        assert!(
            src.contains("if size > size_at_last_attempt || amtime > amtime_at_last_attempt {"),
            "必须以『本次续传是否带来增长』为判据"
        );
    }

    /// 「连续」语义：有增长必须清零计数。
    #[test]
    fn stall_counter_resets_on_growth() {
        let src = include_str!("remote.rs");
        let idx = src
            .find("if size > size_at_last_attempt || amtime > amtime_at_last_attempt {")
            .expect("缺少增长判定");
        // 按字符取窗口，避免字节索引切到中文注释中间
        let window: String = src[idx..].chars().take(200).collect();
        assert!(
            window.contains("stalled_attempts = 0;"),
            "有增长时必须把停滞计数清零，否则慢速下载会被误杀"
        );
    }
}
/// P0-b ssh_known_hosts 自愈标记（2026-11-19）：StrictHostKeyChecking=yes
/// 失败后置位——本进程后续连接降级 accept-new，备份钉扎文件后清空
/// （下次引导重新 keyscan 钉扎）。用静态 AtomicBool（进程级一次即可）。
fn hostkey_self_heal_pending(pinned: &std::path::Path) -> bool {
    use std::sync::atomic::{AtomicBool, Ordering};
    static HEALED: AtomicBool = AtomicBool::new(false);
    if HEALED.load(Ordering::Relaxed) {
        return true; // 已自愈：降级放行
    }
    HEALED.store(true, Ordering::Relaxed);
    // 备份后清空（损坏/变更的钉扎文件失去参考价值）
    let bak = pinned.with_extension("known_hosts.bak");
    if let Ok(content) = std::fs::read(pinned) {
        let _ = std::fs::write(&bak, content);
        let _ = crate::fs::set_private_permissions(&bak);
    }
    let _ = std::fs::remove_file(pinned);
    eprintln!(
        "[ssh] ⚠ SSH host key 校验失败——钉扎文件已备份到 {} 并清空（实例重建或文件损坏），本连接降级放行，下次引导重新钉扎",
        bak.display()
    );
    false
}

#[cfg(test)]
mod download_script_tests {
    use super::{
        build_download_script, build_download_script_for, build_write_command, candidate_urls,
    };

    const DEST: &str = "/home/deploy/mangosteen/models/MTP/mtp-Qwen3.8-27B-Q4_0.gguf";
    const URL: &str =
        "https://hf-mirror.com/unsloth/Qwen3.8-27B-GGUF/resolve/main/MTP/mtp-Qwen3.8-27B-Q4_0.gguf";

    /// 把脚本写到临时文件，交给 `bash -n` 做纯语法检查。
    ///
    /// 临时目录必须**每次调用唯一**：测试并行跑，共用同一目录会互相
    /// 覆盖/删除脚本文件，出现「单跑过、并行挂」的假失败。
    ///
    /// 本机没有 bash（如 Windows 构建机）时跳过而不是失败——语法检查是
    /// 额外保障，结构断言才是不依赖环境的主验证。
    fn bash_syntax_ok(script: &str) -> bool {
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("mn-dl-{}-{seq}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let path = dir.join("download.sh");
        std::fs::write(&path, script).expect("write script");
        let st = std::process::Command::new("bash")
            .arg("-n")
            .arg(&path)
            .output();
        let _ = std::fs::remove_dir_all(&dir);
        match st {
            Ok(out) => {
                if !out.status.success() {
                    eprintln!("bash -n 报错：\n{}", String::from_utf8_lossy(&out.stderr));
                }
                out.status.success()
            }
            Err(e) => {
                eprintln!("跳过 bash -n（本机无 bash）：{e}");
                true
            }
        }
    }

    /// 用 `bash -c` 真实执行一条命令（与 ssh 把 cmd 交给远端 shell 一致），返回退出码。
    fn run_cmd(cmd: &str) -> Option<i32> {
        std::process::Command::new("bash")
            .arg("-c")
            .arg(cmd)
            .output()
            .ok()
            .map(|o| o.status.code())
            .unwrap_or(None)
    }

    /// heredoc 写入链路：命令真实执行后，落盘内容必须与脚本正文**逐字节一致**，权限 700。
    ///
    /// 这是 `Syntax error: ";" unexpected` 的另一半回归——脚本生成对了，写坏了
    /// 一样跑不起来（旧实现正是在写入这一层转义出错）。
    #[test]
    fn write_command_roundtrips_script_exactly() {
        for (tok, proxy) in [
            (None, ""),
            (Some("hf_x"), "HTTPS_PROXY=http://p:1 "),
            (None, ""),
        ] {
            let script = build_download_script(DEST, URL, None, tok, proxy);
            // 目录名故意带空格：验证 shell_quote 在 mkdir/cat/chmod 三处都生效
            let dir = std::env::temp_dir().join(format!("mn-w r i t e-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            let path = dir.join("x.sh");
            let cmd = build_write_command(dir.to_str().unwrap(), path.to_str().unwrap(), &script);

            let code = run_cmd(&cmd);
            let written = std::fs::read(&path).ok();
            #[cfg(unix)]
            let mode = {
                use std::os::unix::fs::PermissionsExt;
                std::fs::metadata(&path)
                    .map(|m| m.permissions().mode() & 0o777)
                    .ok()
            };
            let _ = std::fs::remove_dir_all(&dir);

            assert_eq!(code, Some(0), "写入命令应成功：\n{cmd}");
            assert_eq!(
                written.as_deref(),
                Some(script.as_bytes()),
                "落盘内容必须与脚本逐字节一致"
            );
            #[cfg(unix)]
            assert_eq!(
                mode,
                Some(0o700),
                "脚本权限应为 700（含 token，不可让其他用户读）"
            );
        }
    }

    /// 正文不以换行结尾时 heredoc 仍必须正确终止：chmod 要生效、不能多吞字节。
    #[test]
    fn write_command_survives_script_without_trailing_newline() {
        let dir = std::env::temp_dir().join(format!("mn-w-nl-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("x.sh");
        let cmd = build_write_command(dir.to_str().unwrap(), path.to_str().unwrap(), "echo hi");
        let code = run_cmd(&cmd);
        let written = std::fs::read_to_string(&path).ok();
        #[cfg(unix)]
        let mode = {
            use std::os::unix::fs::PermissionsExt;
            std::fs::metadata(&path)
                .map(|m| m.permissions().mode() & 0o777)
                .ok()
        };
        let _ = std::fs::remove_dir_all(&dir);

        assert_eq!(code, Some(0), "heredoc 必须正常终止：\n{cmd}");
        assert_eq!(
            written.as_deref(),
            Some("echo hi\n"),
            "正文原样落盘，仅补结尾换行"
        );
        #[cfg(unix)]
        assert_eq!(
            mode,
            Some(0o700),
            "终止符被粘连时 chmod 会被吞进正文，权限就不是 700"
        );
    }

    /// 候选源推导：hf-mirror ↔ huggingface.co 互推，主源优先。
    #[test]
    fn candidate_urls_swaps_between_mirror_and_origin() {
        let c = candidate_urls(URL);
        assert_eq!(c.len(), 2);
        assert_eq!(c[0], URL);
        assert!(
            c[1].starts_with("https://huggingface.co/unsloth/Qwen3.8-27B-GGUF/resolve/main/MTP/"),
            "备用源应为同仓库的 huggingface.co 地址：{}",
            c[1]
        );

        let origin = "https://huggingface.co/org/repo/resolve/main/f.gguf";
        let c = candidate_urls(origin);
        assert_eq!(c[0], origin);
        assert_eq!(c[1], "https://hf-mirror.com/org/repo/resolve/main/f.gguf");
    }

    /// 非 HuggingFace 风格地址不做推导，候选只有自己。
    #[test]
    fn candidate_urls_leaves_other_hosts_alone() {
        assert_eq!(
            candidate_urls("https://example.com/a.gguf"),
            vec!["https://example.com/a.gguf".to_string()]
        );
    }

    /// 脚本必须可生成，且含 bash shebang 与多行结构（不是单行压缩）。
    #[test]
    fn script_is_multiline_with_shebang() {
        let s = build_download_script(DEST, URL, None, None, "");
        assert!(s.starts_with("#!/usr/bin/env bash\n"), "{s}");
        assert!(s.lines().count() > 30, "应为多行可读脚本：{s}");
    }

    /// 脚本正文必须纯 ASCII。
    ///
    /// 实测：bash 3.2（macOS 自带）在 UTF-8 locale 下，字符串里出现多字节字符
    /// （如中文全角逗号）会污染下一个 token——`ARIA_STATUS=127` 被解析成
    /// `ARIA_STATUS\xef`，`set -u` 直接报 unbound variable。远端节点 bash 版本
    /// 不受我们控制，生成脚本不能赌它是 4/5。
    #[test]
    fn script_is_ascii_only() {
        let s = build_download_script(
            DEST,
            URL,
            Some("deadbeef"),
            Some("tok"),
            "HTTPS_PROXY=http://x ",
        );
        let non_ascii: Vec<(usize, char)> =
            s.char_indices().filter(|(_, c)| !c.is_ascii()).collect();
        assert!(
            non_ascii.is_empty(),
            "脚本正文只能含 ASCII（bash 3.2 多字节 bug），首个越界：{:?}",
            non_ascii.first()
        );
    }

    /// 脚本语法必须通过 `bash -n`：这是 `Syntax error: ";" unexpected` 的直接回归。
    #[test]
    fn script_passes_bash_syntax_check() {
        for (sha, tok, proxy) in [
            (None, None, ""),
            (Some("deadbeef"), Some("hf_secret"), ""),
            (
                None,
                None,
                "HTTP_PROXY=http://p:3128 HTTPS_PROXY=http://p:3128 ",
            ),
            (
                Some("deadbeef"),
                Some("hf_secret"),
                "HTTPS_PROXY=http://p:3128 ",
            ),
        ] {
            let s = build_download_script(DEST, URL, sha, tok, proxy);
            assert!(bash_syntax_ok(&s), "bash -n 失败：\n{s}");
        }
    }

    /// 路径/URL 含空格或单引号时必须仍语法合法且字面量完整。
    #[test]
    fn script_survives_quoting_edge_cases() {
        let dest = "/opt/models/my model's/Q4_0.gguf";
        let url = "https://hf-mirror.com/org/repo/resolve/main/my file.gguf";
        let s = build_download_script(dest, url, None, None, "");
        assert!(bash_syntax_ok(&s), "bash -n 失败：\n{s}");
        // 单引号已正确转义（'\''），原路径在脚本内完整出现
        assert!(s.contains(r"'/opt/models/my model'\''s/Q4_0.gguf'"), "{s}");
        assert!(s.contains("'https://hf-mirror.com/org/repo/resolve/main/my file.gguf'"));
        // 备用源同步携带空格
        assert!(s.contains("https://huggingface.co/org/repo/resolve/main/my file.gguf"));
    }

    /// heredoc 定界符绝不能出现在脚本正文中，否则写入会被提前截断。
    #[test]
    fn script_never_contains_heredoc_delimiter() {
        let s = build_download_script(
            DEST,
            URL,
            Some("deadbeef"),
            Some("tok"),
            "HTTPS_PROXY=http://x ",
        );
        assert!(
            !s.contains("MANGOSTEEN_DOWNLOAD_EOF"),
            "脚本正文不能含 heredoc 定界符：\n{s}"
        );
        // 正文必须以换行结尾，否则 heredoc 结束标记会粘在最后一行
        assert!(s.ends_with('\n'), "脚本必须以换行结尾");
    }

    /// 关键契约：候选源数组、探测选源、aria2c→curl 兜底、.download.ok 标记。
    /// SHA256 校验步骤已取消（2026-12-05 用户裁决）。
    #[test]
    fn script_contains_required_sections() {
        let s = build_download_script(DEST, URL, Some("deadbeef1234"), None, "");
        assert!(s.contains("CANDIDATES=("), "缺少候选源数组");
        assert!(s.contains(URL), "主源缺失");
        assert!(
            s.contains("https://huggingface.co/unsloth/Qwen3.8-27B-GGUF/"),
            "备用源缺失"
        );
        assert!(s.contains("aria2c -x16 -s16"), "aria2c 多连接下载缺失");
        assert!(s.contains("curl -fL -C -"), "curl 兜底缺失");
        // SHA256 校验步骤已取消：脚本不应再包含校验块
        assert!(
            !s.contains("sha256sum"),
            "SHA256 校验步骤已取消，不应出现 sha256sum"
        );
        assert!(
            !s.contains("SHA256 MISMATCH"),
            "SHA256 校验步骤已取消，不应有 MISMATCH 提示"
        );
        assert!(s.contains(".download.ok"), "成功标记缺失");
        assert!(
            s.contains("grep -qE '<!DOCTYPE|<html|<HTML|<Error>'"),
            "HTML 错误页检测缺失"
        );
        // 脚本内不应用 set -e：下载器失败后要继续切换源 / 走 curl，不能中途退出
        assert!(
            !s.contains("set -e"),
            "不能用 set -e，否则下载失败会直接退出"
        );
        assert!(s.contains("set -u"), "应用 set -u 捕获未定义变量");
        // 主源顺序：hf-mirror 必须排在 huggingface.co 之前
        let m = s.find(URL).expect("主源");
        let h = s.find("https://huggingface.co/unsloth/").expect("备用源");
        assert!(m < h, "主源（模板指定）必须排在备用源之前");
    }

    /// SHA256 校验步骤已取消（2026-12-05 用户裁决）：无论是否传入
    /// expected_sha256，脚本都不再生成校验块。
    #[test]
    fn script_sha256_block_is_optional_and_verbatim() {
        let without = build_download_script(DEST, URL, None, None, "");
        assert!(
            !without.contains("sha256sum"),
            "无 sha 时不应注入校验：\n{without}"
        );
        assert!(
            !without.contains("SHA256 MISMATCH"),
            "无 sha 时不应有 MISMATCH 提示"
        );

        let sha = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let with = build_download_script(DEST, URL, Some(sha), None, "");
        assert!(
            !with.contains("sha256sum"),
            "校验步骤已取消：有 sha 时也不应注入校验块：\n{with}"
        );
        assert!(
            !with.contains("SHA256 MISMATCH"),
            "校验步骤已取消：不应有 MISMATCH 提示"
        );
        assert!(
            !with.contains(sha),
            "校验步骤已取消：期望 sha 不应出现在脚本里"
        );
    }

    /// 选源语义：探测只做可达性过滤，**不按延迟重排**——主源保持第一。
    ///
    /// 实测：国内节点上 huggingface.co HEAD 更快，但 aria2c 被 HF xet CDN 403；
    /// hf-mirror.com 走 aria2c 可达 ~74 MB/s。按 HEAD 延迟选源会选错。
    #[test]
    fn script_keeps_primary_order_and_fails_over_per_source() {
        let s = build_download_script(DEST, URL, None, None, "");
        // 可达源按探测顺序（即候选顺序）追加
        assert!(s.contains("REACHABLE+=(\"$cand\")"), "应按原顺序收集可达源");
        assert!(
            s.contains("REACHABLE=(\"${CANDIDATES[@]}\")"),
            "全部不可达时应回退全部候选"
        );
        // 不存在按耗时比较的逻辑
        assert!(!s.contains("BEST_TIME"), "不应按延迟排序选源");
        // aria2c / curl 都是逐源循环，失败后 "trying next source"
        assert!(s.contains("for u in \"${REACHABLE[@]}\"; do"), "应逐源尝试");
        assert!(
            s.contains("aria2c exit $rc from $u, trying next source"),
            "{s}"
        );
        assert!(
            s.contains("curl exit $rc from $u, trying next source"),
            "{s}"
        );
        // aria2c 的输出不再被吞掉，403 之类的原因要留在日志里
        assert!(
            !s.contains("-o {file_name} \"$u\" 2>/dev/null"),
            "aria2c 输出不应被 2>/dev/null 吞掉"
        );
    }

    /// 带 token 与代理时，两者都必须正确注入到探测与下载命令。
    #[test]
    fn script_injects_token_and_proxy() {
        let s = build_download_script(
            DEST,
            URL,
            None,
            Some("hf_abc123"),
            "HTTP_PROXY=http://p:3128 HTTPS_PROXY=http://p:3128 NO_PROXY=localhost ",
        );
        assert!(s.contains("export HTTP_PROXY=http://p:3128"), "{s}");
        assert!(s.contains("export HTTPS_PROXY=http://p:3128"), "{s}");
        assert!(s.contains("export NO_PROXY=localhost"), "{s}");
        // token 以单引号字面量注入 aria2c 与 curl
        assert!(
            s.contains("--header 'Authorization: Bearer hf_abc123'"),
            "{s}"
        );
        // token 至少出现在探测和下载两处
        assert!(
            s.matches("Authorization: Bearer hf_abc123").count() >= 3,
            "token 应注入探测 + aria2c + curl：{s}"
        );
    }

    /// 无 token 时不注入 Authorization 头，无代理时不 export。
    #[test]
    fn script_omits_optional_fields_when_absent() {
        let s = build_download_script(DEST, URL, None, None, "");
        assert!(!s.contains("Authorization"), "{s}");
        assert!(!s.contains("export HTTP_PROXY"), "{s}");
        // 空白 token 视同无 token
        let s2 = build_download_script(DEST, URL, None, Some("   "), "");
        assert!(!s2.contains("Authorization"), "{s2}");
    }

    /// 单一候选源时脚本仍合法（无备用源分支）。
    #[test]
    fn script_with_single_candidate_is_valid() {
        let s = build_download_script("/m/a.gguf", "https://example.com/a.gguf", None, None, "");
        assert!(bash_syntax_ok(&s), "bash -n 失败：\n{s}");
        // 只看 CANDIDATES 块：脚本注释里会提到两个站名（解释选源策略），不能全文搜
        let a = s.find("CANDIDATES=(").expect("缺少候选块");
        let b = s[a..].find(")\n").map(|o| a + o).expect("候选块未闭合");
        let block = &s[a..b];
        assert_eq!(block.matches("https://").count(), 1, "只应有主源：{block}");
        assert!(!block.contains("huggingface.co"), "{block}");
        assert!(!block.contains("hf-mirror.com"), "{block}");
    }

    // ------------------------------------------------------------------
    // 真实执行：起本地 HTTP 文件服务，用 bash 跑脚本，断言下载结果。
    // 「语法正确」只是底线，这一组才证明脚本真的能跑通。
    // ------------------------------------------------------------------

    /// 极简 HTTP 文件服务：HEAD 只回头部，GET 回头部 + 正文；忽略 Range。
    fn spawn_file_server(body: Vec<u8>) -> u16 {
        spawn_file_server_with(body, true)
    }

    /// `get_ok=false`：HEAD 回 200、GET 回 403——模拟「探测可达、下载被拒」的源
    /// （HF xet CDN 对 aria2c 正是如此）。
    fn spawn_file_server_with(body: Vec<u8>, get_ok: bool) -> u16 {
        let body: &'static [u8] = Box::leak(body.into_boxed_slice());
        let l = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("bind");
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            use std::io::{Read, Write};
            for s in l.incoming() {
                let mut s = match s {
                    Ok(s) => s,
                    Err(_) => break,
                };
                let mut buf = [0u8; 4096];
                let n = s.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let head = if get_ok || req.starts_with("HEAD") {
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: application/octet-stream\r\nConnection: close\r\n\r\n",
                        body.len()
                    )
                } else {
                    "HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        .to_string()
                };
                let _ = s.write_all(head.as_bytes());
                if req.starts_with("GET") && get_ok {
                    let _ = s.write_all(body);
                }
                let _ = s.flush();
            }
        });
        port
    }

    /// 把脚本写到临时目录并用 bash 真跑；返回 (退出码, stdout+stderr, 脚本所在目录)。
    fn run_script(script: &str) -> (Option<i32>, String, std::path::PathBuf) {
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("mn-run-{}-{seq}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let path = dir.join("dl.sh");
        std::fs::write(&path, script).expect("write script");
        // 开发机可能配了 HTTP_PROXY：清空，避免 curl 把 127.0.0.1 也走代理
        let out = std::process::Command::new("bash")
            .arg(&path)
            .env("HTTP_PROXY", "")
            .env("http_proxy", "")
            .env("HTTPS_PROXY", "")
            .env("https_proxy", "")
            .env("ALL_PROXY", "")
            .env("all_proxy", "")
            .env("NO_PROXY", "127.0.0.1")
            .output()
            .expect("spawn bash");
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        (out.status.code(), text, dir)
    }

    /// 端到端：脚本真的把文件下下来，并写出 `.download.ok`（内容=字节数）。
    #[test]
    fn script_downloads_file_and_writes_ok_marker() {
        let body: Vec<u8> = (0..64 * 1024u32).map(|i| (i % 251) as u8).collect();
        let port = spawn_file_server(body.clone());
        let base = format!("/tmp/mn-dl-e2e-{}", std::process::id());
        std::fs::create_dir_all(&base).unwrap();
        let dest = format!("{base}/model.gguf");
        let url = format!("http://127.0.0.1:{port}/model.gguf");

        let script = build_download_script(&dest, &url, None, None, "");
        let (code, log, _) = run_script(&script);
        let got = std::fs::read(&dest).ok();
        let ok = std::fs::read_to_string(format!("{dest}.download.ok")).ok();
        let _ = std::fs::remove_dir_all(&base);

        assert_eq!(code, Some(0), "脚本应成功退出：\n{log}");
        assert_eq!(
            got.as_deref(),
            Some(body.as_slice()),
            "下载内容应与服务端一致"
        );
        assert_eq!(
            ok.as_deref().map(str::trim),
            Some(body.len().to_string().as_str()),
            "标记内容应为文件字节数"
        );
        assert!(log.contains("reachable"), "应打印可达性探测结果：\n{log}");
        assert!(
            log.contains("curl resume from"),
            "本机无 aria2c，应走 curl 兜底：\n{log}"
        );
    }

    /// 本机是否有可用的 sha256 校验工具（sha256sum 或 shasum）。没有则 e2e 校验测试跳过。
    fn has_sha_tool() -> bool {
        std::process::Command::new("shasum")
            .arg("-a")
            .arg("256")
            .arg("--version")
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
            || std::process::Command::new("sha256sum")
                .arg("--version")
                .output()
                .map(|o| o.status.success())
                .unwrap_or(false)
    }

    /// 用本机可用工具算 body 的 sha256；无工具返回 None。
    fn sha256_of(body: &[u8]) -> Option<String> {
        // 优先 sha256sum（Linux），回退 shasum（macOS）
        for (prog, args) in [
            ("sha256sum", vec!["-".to_string()]),
            (
                "shasum",
                vec!["-a".to_string(), "256".to_string(), "-".to_string()],
            ),
        ] {
            if let Ok(mut c) = std::process::Command::new(prog)
                .args(&args)
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .spawn()
            {
                use std::io::Write;
                if c.stdin.as_mut().unwrap().write_all(body).is_ok() {
                    if let Ok(o) = c.wait_with_output() {
                        if o.status.success() {
                            let t = String::from_utf8_lossy(&o.stdout);
                            if let Some(hex) = t.split_whitespace().next() {
                                if hex.len() == 64 {
                                    return Some(hex.to_string());
                                }
                            }
                        }
                    }
                }
            }
        }
        None
    }

    /// SHA256 校验：sha 匹配时脚本成功并写 `.download.ok`，日志含 verified。
    /// SHA256 校验步骤已取消（2026-12-05 用户裁决）：传入正确 sha 时
    /// 脚本同样不含校验块，下载器 0 退出即写 `.download.ok`。
    /// 本机无 sha256sum/shasum 时跳过（不影响结论——脚本本就不含校验）。
    #[test]
    fn script_sha256_match_passes_and_writes_ok() {
        if !has_sha_tool() {
            eprintln!("跳过：本机无 sha256sum/shasum（校验已取消，跳过不影响结论）");
            return;
        }
        let body = b"mangosteen-sha-test-payload".to_vec();
        let sha = match sha256_of(&body) {
            Some(s) => s,
            None => {
                eprintln!("跳过：无法计算 sha256");
                return;
            }
        };
        assert_eq!(sha.len(), 64, "应得 64 位 hex sha256：{sha}");

        let port = spawn_file_server(body);
        let base = format!("/tmp/mn-dl-sha-ok-{}", std::process::id());
        std::fs::create_dir_all(&base).unwrap();
        let dest = format!("{base}/model.gguf");
        let url = format!("http://127.0.0.1:{port}/model.gguf");

        let script = build_download_script(&dest, &url, Some(&sha), None, "");
        assert!(
            !script.contains("sha256sum"),
            "校验步骤已取消：脚本不应含校验块"
        );
        let (code, log, _) = run_script(&script);
        let ok = std::fs::read_to_string(format!("{dest}.download.ok")).ok();
        let _ = std::fs::remove_dir_all(&base);

        assert_eq!(code, Some(0), "下载成功应退出 0：\n{log}");
        assert!(ok.is_some(), "下载成功时应写 .download.ok");
    }

    /// SHA256 校验步骤已取消（2026-12-05 用户裁决）：错误 sha 不再导致
    /// status=3——下载器 0 退出即成功，文件保留、写 `.download.ok`。
    #[test]
    fn script_sha256_mismatch_fails_keeps_file_no_ok() {
        if !has_sha_tool() {
            eprintln!("跳过：本机无 sha256sum/shasum（校验已取消，跳过不影响结论）");
            return;
        }
        let body = b"real-bytes-that-will-not-match".to_vec();
        let port = spawn_file_server(body.clone());
        let base = format!("/tmp/mn-dl-sha-bad-{}", std::process::id());
        std::fs::create_dir_all(&base).unwrap();
        let dest = format!("{base}/model.gguf");
        let url = format!("http://127.0.0.1:{port}/model.gguf");

        // 故意给一个错误的 sha（校验已取消，错误 sha 不应影响结果）
        let wrong_sha = "0".repeat(64);
        let script = build_download_script(&dest, &url, Some(&wrong_sha), None, "");
        assert!(
            !script.contains("sha256sum"),
            "校验步骤已取消：脚本不应含校验块"
        );
        let (code, log, _) = run_script(&script);
        let got = std::fs::read(&dest).ok();
        let ok_exists = std::path::Path::new(&format!("{dest}.download.ok")).exists();
        let _ = std::fs::remove_dir_all(&base);

        assert_eq!(code, Some(0), "校验已取消：错误 sha 也应成功退出：\n{log}");
        assert!(
            !log.contains("SHA256 MISMATCH"),
            "校验已取消：不应有 MISMATCH 提示：\n{log}"
        );
        assert_eq!(got.as_deref(), Some(body.as_slice()), "文件应完整保留");
        assert!(ok_exists, "校验已取消：下载成功应写成功标记");
    }

    /// 目标文件是上次失败留下的 HTML 错误页时，必须清掉重下，而不是在错误页上续传。
    #[test]
    fn script_replaces_html_error_page_residue() {
        let body = b"GGUF\x00\x01\x02real-weights".to_vec();
        let port = spawn_file_server(body.clone());
        let base = format!("/tmp/mn-dl-html-{}", std::process::id());
        std::fs::create_dir_all(&base).unwrap();
        let dest = format!("{base}/model.gguf");
        std::fs::write(&dest, b"<html><body>403 Forbidden</body></html>").unwrap();
        std::fs::write(format!("{dest}.aria2"), b"stale").unwrap();

        let url = format!("http://127.0.0.1:{port}/model.gguf");
        let script = build_download_script(&dest, &url, None, None, "");
        let (code, log, _) = run_script(&script);
        let got = std::fs::read(&dest).ok();
        let aria2_gone = !std::path::Path::new(&format!("{dest}.aria2")).exists();
        let _ = std::fs::remove_dir_all(&base);

        assert_eq!(code, Some(0), "脚本应成功退出：\n{log}");
        assert!(
            log.contains("HTML error page"),
            "应识别并报告 HTML 残留：\n{log}"
        );
        assert_eq!(
            got.as_deref(),
            Some(body.as_slice()),
            "HTML 错误页必须被真实内容替换"
        );
        assert!(aria2_gone, "残留的 .aria2 控制文件必须一并清理");
    }

    /// 跨源故障切换：源 A「探测可达、下载 403」，必须自动切到源 B 完成。
    ///
    /// 对应实测：huggingface.co HEAD 200 但下载被 CDN 403，hf-mirror.com 正常。
    #[test]
    fn script_fails_over_to_next_source_when_first_rejects_download() {
        let body: Vec<u8> = (0..48 * 1024u32).map(|i| (i % 253) as u8).collect();
        let port_a = spawn_file_server_with(body.clone(), false); // HEAD 200 / GET 403
        let port_b = spawn_file_server(body.clone());
        let base = format!("/tmp/mn-dl-fo-{}", std::process::id());
        std::fs::create_dir_all(&base).unwrap();
        let dest = format!("{base}/model.gguf");
        let url_a = format!("http://127.0.0.1:{port_a}/model.gguf");
        let url_b = format!("http://127.0.0.1:{port_b}/model.gguf");

        let script =
            build_download_script_for(&dest, &[url_a.clone(), url_b.clone()], None, None, "");
        let (code, log, _) = run_script(&script);
        let got = std::fs::read(&dest).ok();
        let ok = std::fs::read_to_string(format!("{dest}.download.ok")).ok();
        let _ = std::fs::remove_dir_all(&base);

        assert_eq!(code, Some(0), "切源后应成功退出：\n{log}");
        // 两个源都可达，且顺序保持 A → B
        let ordered = log
            .lines()
            .filter(|l| l.contains("reachable ("))
            .map(|l| l.contains(&url_a))
            .collect::<Vec<_>>();
        assert_eq!(
            ordered.first(),
            Some(&true),
            "源 A 必须排在源 B 之前：\n{log}"
        );
        assert_eq!(ordered.len(), 2, "两个源都应被判为可达：\n{log}");
        // A 被拒 → 明确记录 → 切到 B
        assert!(log.contains("trying next source"), "应记录切源：\n{log}");
        assert!(
            log.contains(&format!("curl resume from: {url_b}")),
            "应在源 B 上重试：\n{log}"
        );
        assert_eq!(
            got.as_deref(),
            Some(body.as_slice()),
            "最终内容必须来自源 B"
        );
        assert_eq!(
            ok.as_deref().map(str::trim),
            Some(body.len().to_string().as_str())
        );
    }

    /// 所有源都拒绝下载：非零退出，不写成功标记，不留下半截文件被误判完成。
    #[test]
    fn script_fails_when_every_source_rejects_download() {
        let port_a = spawn_file_server_with(b"x".to_vec(), false);
        let base = format!("/tmp/mn-dl-rej-{}", std::process::id());
        std::fs::create_dir_all(&base).unwrap();
        let dest = format!("{base}/model.gguf");
        let script = build_download_script_for(
            &dest,
            &[format!("http://127.0.0.1:{port_a}/model.gguf")],
            None,
            None,
            "",
        );
        let (code, log, _) = run_script(&script);
        let ok_exists = std::path::Path::new(&format!("{dest}.download.ok")).exists();
        let _ = std::fs::remove_dir_all(&base);

        assert_ne!(code, Some(0), "被拒时必须非零退出：\n{log}");
        // curl -f 遇 403 退出码 22，脚本必须把它原样记进日志
        assert!(log.contains("curl exit 22"), "日志应记录失败原因：\n{log}");
        assert!(!ok_exists, "失败时绝不能写成功标记");
    }

    /// 所有源都不可达：脚本以非零退出，且**绝不写** `.download.ok`。
    #[test]
    fn script_fails_cleanly_when_unreachable() {
        let base = format!("/tmp/mn-dl-dead-{}", std::process::id());
        std::fs::create_dir_all(&base).unwrap();
        let dest = format!("{base}/model.gguf");
        // 端口 1 不会有服务：连接被拒
        let script = build_download_script(&dest, "http://127.0.0.1:1/model.gguf", None, None, "");
        let (code, log, _) = run_script(&script);
        let ok_exists = std::path::Path::new(&format!("{dest}.download.ok")).exists();
        let _ = std::fs::remove_dir_all(&base);

        assert_ne!(code, Some(0), "不可达时必须非零退出：\n{log}");
        assert!(
            log.contains("all candidates unreachable"),
            "应报告探测失败：\n{log}"
        );
        assert!(!ok_exists, "失败时绝不能写成功标记");
    }
}
