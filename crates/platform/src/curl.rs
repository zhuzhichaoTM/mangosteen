//! curl 命令行统一构造（平台适配层）。
//!
//! 军规十：任何携带 `Authorization: Bearer` 的 curl 都必须显式禁止跟随
//! 重定向——30x 跳转可能把认证头带到另一个域，造成密钥泄露。这里统一
//! 注入 `--max-redirs 0`，即使调用方误加 `-L` 也能兜底。
//!
//! 本模块只负责**拼参数**，不负责执行进程；执行仍由 [`crate::remote`]
//! 与各插件的本地探活调用方完成。

/// 禁止跟随重定向的标准参数对。
pub const NO_REDIRECT_ARGS: [&str; 2] = ["--max-redirs", "0"];

/// 允许跟随重定向时使用的最大跳数。
///
/// 下载（ModelScope / HuggingFace → CDN）与网页抓取（短链）**必须**跟随
/// 重定向，否则功能直接不可用。但这两个场景都不携带 `Authorization` 头，
/// 因此 30x 跳转不会泄露密钥；仍设上限 5 防止循环跳转拖死进程。
/// 携带认证头的场景一律用 [`args`] / [`NO_REDIRECT_ARGS`]（0 跳）。
pub const FOLLOW_MAX_REDIRS: u32 = 5;

/// 为 `std::process::Command` 生成一组安全基础参数。
///
/// 顺序：禁重定向 → 静默/错误输出 → 绕开环境代理 → 超时。
/// 调用方在此之后追加 method / header / URL 等专属参数。
pub fn args(timeout_secs: u64) -> Vec<String> {
    vec![
        NO_REDIRECT_ARGS[0].to_string(),
        NO_REDIRECT_ARGS[1].to_string(),
        "--silent".to_string(),
        "--show-error".to_string(),
        "--noproxy".to_string(),
        "*".to_string(),
        "--max-time".to_string(),
        timeout_secs.to_string(),
    ]
}

/// 下载 / 网页抓取场景的安全基础参数（允许有限重定向）。
///
/// 与 [`args`] 的区别：这里**必须**跟随重定向（模型源站会跳到 CDN、网页有短链），
/// 因此注入 `--location` + `--max-redirs {FOLLOW_MAX_REDIRS}`（有上限，防循环）。
/// 调用方**不得**自行追加 `--location` / `--max-redirs`，也不得在这类请求里
/// 携带 `Authorization` 头——需要认证头时请改用 [`args`]（0 跳）。
///
/// 不注入 `--noproxy`：下载场景用户可能依赖代理访问境外模型源。
/// 顺序：重定向上限 → 静默/错误输出 → 超时。调用方追加 `--fail` / UA / URL 等。
pub fn args_follow(timeout_secs: u64) -> Vec<String> {
    vec![
        "--location".to_string(),
        "--max-redirs".to_string(),
        FOLLOW_MAX_REDIRS.to_string(),
        "--silent".to_string(),
        "--show-error".to_string(),
        "--max-time".to_string(),
        timeout_secs.to_string(),
    ]
}

/// 生成远端 shell 命令里的 curl 前缀。
///
/// `opts` 为调用方追加的 curl 参数（如 `--insecure`、
/// `--resolve llama-server:…`、`-H 'Authorization: Bearer …'`），
/// 传入空切片即只用统一安全参数。调用方自行拼接 URL 与输出处理。
pub fn shell_prefix(opts: &[&str], timeout_secs: u64) -> String {
    let mut prefix = format!("curl -fsS --max-redirs 0 --max-time {timeout_secs}");
    for opt in opts.iter().filter(|o| !o.is_empty()) {
        prefix.push(' ');
        prefix.push_str(opt);
    }
    prefix
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn args_always_disable_redirect() {
        let args = args(7);
        assert!(args.windows(2).any(|w| w == ["--max-redirs", "0"]));
        assert!(args.ends_with(&["--max-time".to_string(), "7".to_string()]));
    }

    #[test]
    fn args_follow_allows_bounded_redirect_without_auth() {
        let args = args_follow(9);
        // 必须跟随，但跳数有上限（防循环），且认证场景不应用本函数
        assert!(args.windows(2).any(|w| w == ["--max-redirs", "5"]));
        assert!(args.contains(&"--location".to_string()));
        assert!(args.ends_with(&["--max-time".to_string(), "9".to_string()]));
        // 下载场景不得强制绕代理——用户可能依赖代理访问境外模型源
        assert!(!args.iter().any(|a| a == "--noproxy"));
    }

    #[test]
    fn shell_prefix_puts_redirect_guard_before_caller_opts() {
        let prefix = shell_prefix(&["--insecure", "-H 'Authorization: Bearer k'"], 3);
        assert!(prefix.starts_with("curl -fsS --max-redirs 0 --max-time 3"));
        assert!(prefix.contains("--insecure"));
        assert!(prefix.contains("Authorization: Bearer k"));
        assert!(prefix.find("--max-redirs").unwrap() < prefix.find("--insecure").unwrap());
    }
}
