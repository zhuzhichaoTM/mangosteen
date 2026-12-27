//! HTTP 就绪探测与 URL 辅助（拆分自 remote.rs）。
use super::*;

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
    http_with_key_full(HttpFullParams {
        method,
        url,
        json_body,
        timeout_secs,
        api_key,
        cacert: None,
    })
}

/// 带上游 API Key + 可选证书钉扎的 HTTP 请求（Bug 3 修复）。
///
/// `cacert` 为 `Some` 时 https 请求用 `--cacert` 强校验（替代 `--insecure`）——
/// 钉扎证书由引导链拉回本地 `{config_dir}/tls/<instance>.crt`，防隧道
/// 端点 MITM。证书缺失或路径无效时自动降级 `--insecure`（兼容旧台账）。
/// 带密钥/证书的 HTTP 请求参数（军规十一：函数入参 ≤5）。
pub struct HttpFullParams<'a> {
    pub method: &'a str,
    pub url: &'a str,
    pub json_body: Option<&'a str>,
    pub timeout_secs: u64,
    pub api_key: Option<&'a str>,
    pub cacert: Option<&'a std::path::Path>,
}

pub fn http_with_key_full(p: HttpFullParams<'_>) -> MnResult<HttpReply> {
    let HttpFullParams {
        method,
        url,
        json_body,
        timeout_secs,
        api_key,
        cacert,
    } = p;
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
    let mut attempt: u32 = 0;
    // Strata 22GB 实测加载 ~195s，100 × 2s = 200s 给足余量，
    // 避免加载期间 reset 误杀。
    let max_conn_err_streak: u32 = 100;
    while started.elapsed() < budget {
        attempt += 1;
        match http_with_key_full(HttpFullParams {
            method: "GET",
            url,
            json_body: None,
            timeout_secs: 5,
            api_key,
            cacert,
        }) {
            Ok(r) if r.is_ok() => return Ok(started.elapsed()),
            Ok(r) => {
                last = format!("HTTP {}", r.status);
                if attempt <= 3 {
                    eprintln!("[health] 探测 {url} 第 {attempt} 次返回 {last}");
                }
                // HTTP 层错误（4xx/5xx）说明服务在监听，不算连接失败
                conn_err_streak = 0;
            }
            Err(e) => {
                if attempt <= 3 {
                    eprintln!("[health] 探测 {url} 第 {attempt} 次失败：{e}");
                }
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
#[path = "remote_http_tests.rs"]
mod tests;
