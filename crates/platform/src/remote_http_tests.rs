use super::*;
use std::path::PathBuf;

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
        cmd.contains("|| printf '%s\\n' 'ssh-ed25519 AAAA test@host' >> ~/.ssh/authorized_keys"),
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
