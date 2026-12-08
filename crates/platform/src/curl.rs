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
    fn shell_prefix_puts_redirect_guard_before_caller_opts() {
        let prefix = shell_prefix(&["--insecure", "-H 'Authorization: Bearer k'"], 3);
        assert!(prefix.starts_with("curl -fsS --max-redirs 0 --max-time 3"));
        assert!(prefix.contains("--insecure"));
        assert!(prefix.contains("Authorization: Bearer k"));
        assert!(prefix.find("--max-redirs").unwrap() < prefix.find("--insecure").unwrap());
    }
}
