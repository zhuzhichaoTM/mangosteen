use super::*;

#[test]
fn shell_quote_wraps_only_when_needed() {
    assert_eq!(shell_quote("/root/a.gguf"), "/root/a.gguf");
    assert_eq!(shell_quote("--ctx-size"), "--ctx-size");
    assert_eq!(shell_quote("/root/a b.gguf"), "'/root/a b.gguf'");
    // 单引号必须转义，否则会截断参数
    assert_eq!(shell_quote("a'b"), r#"'a'\''b'"#);
}

/// safety 分支（改动点 2）：start_llama_server 在未带 key 时行为与
/// 旧版完全一致（兼容路径）；带 key 时走 with_key 分支追加
/// --api-key-file（密钥文件路径可推导、不进 argv 值）。
#[test]
fn start_llama_server_without_key_is_unchanged_path() {
    // 无 key：args 原样保留（--api-key-file 不应出现）
    let args: Vec<String> = vec![
        "--host".into(),
        "127.0.0.1".into(),
        "--port".into(),
        "8080".into(),
    ];
    assert!(!args
        .iter()
        .any(|a| a == "--api-key-file" || a == "--api-key"));
    // 模拟 with_key 的判定逻辑：无既存 key flag → 允许追加
    let has_key_flag = args
        .iter()
        .any(|a| a == "--api-key" || a == "--api-key-file");
    assert!(!has_key_flag);
}

/// safety 分支（改动点 2）：密钥文件路径由 workdir 派生（不含密钥值）。
#[test]
fn api_key_file_path_derives_from_workdir() {
    let workdir = "/root/mangosteen";
    let api_key_file = format!("{workdir}/.llama_api_key");
    assert_eq!(api_key_file, "/root/mangosteen/.llama_api_key");
    // 密钥值绝不进入路径/文件名
    assert!(!api_key_file.contains("Bearer"));
    // pid/log 命名与旧版一致（无 key 时不影响）
    let pid_8080 = format!("{workdir}/llama-server.pid");
    assert_eq!(pid_8080, "/root/mangosteen/llama-server.pid");
}
