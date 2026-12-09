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
