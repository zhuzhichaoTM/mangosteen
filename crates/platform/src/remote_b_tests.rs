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
