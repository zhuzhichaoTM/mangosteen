use super::*;
use mangosteen_core::net::PortForward;

fn tmpdir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("mn-tunnel-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// 为本测试进程派生一段独占的端口区间。
///
/// ## 为什么不能写死端口
///
/// 这些用例要真的绑定本地端口转发。写死固定区间在同一台机器上
/// 并行跑多份测试（`cargo test --workspace` 会同时启动多个测试二进制）时
/// 会互相抢占，表现为偶发失败——每次失败的用例还不一样，非常难查。
///
/// 按 pid 派生：不同进程段不同；进程内各用例用 `offset` 错开。
/// 每段 100 个端口，足够容纳全部 offset（0/10/20/30/40/50）。
fn port_base(offset: u16) -> (u16, u16) {
    let seg = (std::process::id() % 150) as u16;
    let start = 21_000 + seg * 100 + offset;
    (start, start + 9)
}

/// 构造一个假的 ssh 脚本：只保持存活，不真连接。
#[cfg(unix)]
fn fake_ssh(dir: &std::path::Path, behavior: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let p = dir.join("fake-ssh");
    std::fs::write(&p, format!("#!/bin/sh\n{behavior}\n")).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    p
}

/// 构造隧道规格。`local_port` 用 0 占位，真实端口由管理器分配。
fn spec(remote_port: u16) -> TunnelSpec {
    TunnelSpec {
        ssh_host: "10.0.0.1".into(),
        ssh_port: 22,
        ssh_user: "root".into(),
        identity_file: None,
        forwards: vec![PortForward::loopback(0, remote_port)],
        control_master: false,
        allow_unready_remote: false,
        password: None,
    }
}

#[test]
fn manager_construction_validates_ports() {
    let (lo, hi) = port_base(0);
    assert!(TunnelManager::new(lo, hi, "ssh", None).is_ok());
    // 特权端口必须拒绝
    assert!(TunnelManager::new(80, hi, "ssh", None).is_err());
    // 区间反向必须拒绝
    assert!(TunnelManager::new(hi, lo, "ssh", None).is_err());
}

#[test]
fn empty_manager_state() {
    let (lo, _hi) = port_base(0);
    let m = TunnelManager::new(lo, lo + 5, "ssh", None).unwrap();
    assert!(m.is_empty());
    assert_eq!(m.len(), 0);
    assert!(m.occupied_ports().is_empty());
    assert!(m.snapshot().is_empty());
}

#[test]
fn status_helpers() {
    assert!(TunnelStatus::Up { local_port: 1 }.is_up());
    assert!(!TunnelStatus::Down.is_up());
    assert!(!TunnelStatus::Degraded {
        local_port: 1,
        reason: "x".into()
    }
    .is_up());
    assert_eq!(TunnelStatus::Up { local_port: 9 }.local_port(), Some(9));
    assert_eq!(TunnelStatus::Down.local_port(), None);
    assert!(TunnelStatus::Up { local_port: 11435 }
        .describe()
        .contains("11435"));
    assert!(TunnelStatus::Degraded {
        local_port: 1,
        reason: "boom".into()
    }
    .describe()
    .contains("boom"));
}

#[cfg(unix)]
#[test]
fn establish_fails_when_ssh_exits() {
    let d = tmpdir("ssh-fail");
    // 假 ssh 立即报错退出，模拟密钥未授权
    let bin = fake_ssh(&d, "echo 'Permission denied (publickey)' >&2; exit 255");
    let mut m = TunnelManager::new(
        port_base(10).0,
        port_base(10).1,
        bin.to_string_lossy(),
        Some(d.clone()),
    )
    .unwrap();
    let s = spec(8080);
    let e = m.establish(&s, Duration::from_millis(500)).unwrap_err();
    assert!(matches!(e, MnError::Network { .. }));
    let msg = e.to_string();
    assert!(msg.contains("退出"), "got {msg}");
    // 失败后端口必须归还，不能泄漏
    assert!(m.occupied_ports().is_empty(), "失败时端口未归还");
    assert!(m.is_empty());
    std::fs::remove_dir_all(&d).ok();
}

#[cfg(unix)]
#[test]
fn establish_retries_transient_gateway_failure() {
    // 云厂商 SSH 网关在实例重启期间会把连接「连上后立刻关闭」。
    // 第一次照做，第二次正常转发——必须能自愈，而不是直接判死部署。
    let d = tmpdir("ssh-transient");
    let marker = d.join("first-done");
    let script = format!(
        r#"
port=""
prev=""
for a in "$@"; do
  if [ "$prev" = "-L" ]; then port=$(echo "$a" | cut -d: -f2); fi
  prev="$a"
done
if [ ! -f '{marker}' ]; then
  : > '{marker}'
  echo 'Connection closed by remote host.' >&2
  exit 255
fi
exec python3 -c "import socket,time
s=socket.socket(); s.setsockopt(socket.SOL_SOCKET,socket.SO_REUSEADDR,1)
s.bind(('127.0.0.1',$port)); s.listen(5); time.sleep(30)"
"#,
        marker = marker.display()
    );
    let bin = fake_ssh(&d, &script);
    let mut m = TunnelManager::new(
        port_base(60).0,
        port_base(60).1,
        bin.to_string_lossy(),
        Some(d.clone()),
    )
    .unwrap();
    let t = m
        .establish(&spec(8080), Duration::from_secs(8))
        .expect("瞬时网关故障应被重试跨过");
    assert!(t.local_port >= port_base(60).0);
    assert_eq!(m.len(), 1);
    std::fs::remove_dir_all(&d).ok();
}

/// 回归：OpenSSH 9.x 的断链文案「Connection to <IP> closed by remote
/// host」不含连续子串「Connection closed by」——只匹配后者会漏判，
//  6 次重试机制被跳过、部署直接失败（实测 dep-1a1d34af363000：
// 探活通过、建隧道被网关拆链）。必须重试跨过。
#[cfg(unix)]
#[test]
fn establish_retries_ip_form_closed_by_remote_host() {
    let d = tmpdir("ssh-closed-by-ip");
    let marker = d.join("first-done");
    let script = format!(
        r#"
port=""
prev=""
for a in "$@"; do
  if [ "$prev" = "-L" ]; then port=$(echo "$a" | cut -d: -f2); fi
  prev="$a"
done
if [ ! -f '{marker}' ]; then
  : > '{marker}'
  echo 'Connection to 117.50.131.174 closed by remote host.' >&2
  exit 255
fi
exec python3 -c "import socket,time
s=socket.socket(); s.setsockopt(socket.SOL_SOCKET,socket.SO_REUSEADDR,1)
s.bind(('127.0.0.1',$port)); s.listen(5); time.sleep(30)"
"#,
        marker = marker.display()
    );
    let bin = fake_ssh(&d, &script);
    let mut m = TunnelManager::new(
        port_base(61).0,
        port_base(61).1,
        bin.to_string_lossy(),
        Some(d.clone()),
    )
    .unwrap();
    let t = m
        .establish(&spec(8080), Duration::from_secs(8))
        .expect("Connection to <IP> closed by 格式应被重试跨过");
    assert!(t.local_port >= port_base(61).0);
    assert_eq!(m.len(), 1);
    std::fs::remove_dir_all(&d).ok();
}

#[cfg(unix)]
#[test]
fn establish_does_not_retry_auth_failures() {
    // 认证失败重试毫无意义，只会把真实错误拖成超时。
    let d = tmpdir("ssh-auth-fail");
    let bin = fake_ssh(&d, "echo 'Permission denied (publickey).' >&2; exit 255");
    let mut m = TunnelManager::new(
        port_base(70).0,
        port_base(70).1,
        bin.to_string_lossy(),
        Some(d.clone()),
    )
    .unwrap();
    let started = Instant::now();
    let e = m
        .establish(&spec(8080), Duration::from_secs(3))
        .unwrap_err();
    assert!(e.to_string().contains("Permission denied"), "got {e}");
    // 不重试 → 耗时远小于一次重试退避（2 秒）
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "认证失败不应重试，实际耗时 {:?}",
        started.elapsed()
    );
    assert!(m.occupied_ports().is_empty());
    std::fs::remove_dir_all(&d).ok();
}

#[cfg(unix)]
#[test]
fn establish_times_out_when_port_never_comes_up() {
    let d = tmpdir("ssh-stall");
    // 假 ssh 活着但不转发任何端口
    let bin = fake_ssh(&d, "sleep 30");
    let mut m = TunnelManager::new(
        port_base(20).0,
        port_base(20).1,
        bin.to_string_lossy(),
        Some(d.clone()),
    )
    .unwrap();
    let s = spec(8080);
    let started = Instant::now();
    let e = m.establish(&s, Duration::from_millis(600)).unwrap_err();
    assert!(
        started.elapsed() >= Duration::from_millis(500),
        "应真的等待超时"
    );
    assert!(e.to_string().contains("未连通"), "got {e}");
    assert!(m.occupied_ports().is_empty());
    std::fs::remove_dir_all(&d).ok();
}

#[cfg(unix)]
#[test]
fn establish_succeeds_with_real_forwarding() {
    // 用真实 ssh 到本地不可行（无 sshd）。改为模拟：假 ssh 直接监听目标端口，
    // 这验证了「端口连通即视为隧道就绪」的判据。
    let d = tmpdir("ssh-ok");
    // 假 ssh 从参数里取 -L 的本地端口并监听它
    let script = r#"
port=""
prev=""
for a in "$@"; do
  if [ "$prev" = "-L" ]; then
    port=$(echo "$a" | cut -d: -f2)
  fi
  prev="$a"
done
if [ -n "$port" ]; then
  exec python3 -c "import socket,time
s=socket.socket(); s.setsockopt(socket.SOL_SOCKET,socket.SO_REUSEADDR,1)
s.bind(('127.0.0.1',$port)); s.listen(5); time.sleep(30)"
fi
sleep 30
"#;
    let bin = fake_ssh(&d, script);
    let mut m = TunnelManager::new(
        port_base(0).0,
        port_base(0).1,
        bin.to_string_lossy(),
        Some(d.clone()),
    )
    .unwrap();
    let s = spec(8080);
    let t = m
        .establish(&s, Duration::from_secs(8))
        .expect("隧道应建立成功");
    let port = t.local_port;
    assert!(
        port >= port_base(0).0 && port <= port_base(0).1,
        "端口 {port} 应在本进程区间内"
    );
    assert_eq!(m.len(), 1);
    assert_eq!(m.snapshot().len(), 1);
    assert!(m.occupied_ports().contains(&port));

    // 复用：再次 establish 同一目标应返回同一端口，不新建
    let t2 = m.establish(&s, Duration::from_secs(2)).unwrap();
    assert_eq!(t2.local_port, port);
    assert_eq!(m.len(), 1, "不应重复建立隧道");

    // 关闭
    assert!(m.close(&s).unwrap());
    assert!(m.is_empty());
    assert!(!m.close(&s).unwrap());
    std::fs::remove_dir_all(&d).ok();
}

#[cfg(unix)]
#[test]
fn ensure_alive_rebuilds_dead_tunnel() {
    let d = tmpdir("rebuild");
    let script = r#"
port=""
prev=""
for a in "$@"; do
  if [ "$prev" = "-L" ]; then port=$(echo "$a" | cut -d: -f2); fi
  prev="$a"
done
exec python3 -c "import socket,time
s=socket.socket(); s.setsockopt(socket.SOL_SOCKET,socket.SO_REUSEADDR,1)
s.bind(('127.0.0.1',$port)); s.listen(5); time.sleep(30)"
"#;
    let bin = fake_ssh(&d, script);
    let mut m = TunnelManager::new(
        port_base(30).0,
        port_base(30).1,
        bin.to_string_lossy(),
        Some(d.clone()),
    )
    .unwrap();
    let s = spec(8080);
    let status = m.ensure_alive(&s, Duration::from_secs(8)).unwrap();
    assert!(status.is_up(), "{status:?}");

    // 模拟进程被杀
    m.close_all().unwrap();
    assert!(m.is_empty());

    // 再次 ensure_alive 应重建
    let status2 = m.ensure_alive(&s, Duration::from_secs(8)).unwrap();
    assert!(status2.is_up(), "{status2:?}");
    // 端口应仍在分配区间内。注意：上一个端口可能处于 TIME_WAIT，
    // 分配器会跳到下一个可用端口，这是预期行为而非泄漏。
    let port2 = status2.local_port().unwrap();
    assert!(
        port2 >= port_base(30).0 && port2 <= port_base(30).1,
        "重建后的端口应仍在分配区间内，实际 {port2}"
    );
    std::fs::remove_dir_all(&d).ok();
}

/// 隧道被远端断开后，heal 必须能按记录下来的规格原地重建。
///
/// 这是「部署成功但过一段时间对话报错」的根因路径：`ssh -N -L` 是长连接，
/// 云端 NAT 超时/网关重启会把它断掉，而本地端口随之不再监听。
#[cfg(unix)]
#[test]
fn heal_rebuilds_broken_tunnel_from_recorded_spec() {
    let d = tmpdir("heal");
    let script = r#"
port=""
prev=""
for a in "$@"; do
  if [ "$prev" = "-L" ]; then port=$(echo "$a" | cut -d: -f2); fi
  prev="$a"
done
exec python3 -c "import socket,time
s=socket.socket(); s.setsockopt(socket.SOL_SOCKET,socket.SO_REUSEADDR,1)
s.bind(('127.0.0.1',$port)); s.listen(5); time.sleep(30)"
"#;
    let bin = fake_ssh(&d, script);
    let mut m = TunnelManager::new(
        port_base(80).0,
        port_base(80).1,
        bin.to_string_lossy(),
        Some(d.clone()),
    )
    .unwrap();
    let first = m
        .establish(&spec(8080), Duration::from_secs(8))
        .unwrap()
        .local_port;

    let s = spec(8080);
    // 健康时 heal 是空操作：端口不变
    let st = m.heal(&s, Duration::from_secs(8)).unwrap();
    assert!(st.is_up(), "{st:?}");
    assert_eq!(st.local_port(), Some(first), "健康隧道不应被重建");

    // 制造「在册但已死」的状态：把底层 ssh 进程杀掉，记录仍保留
    {
        let pos = m
            .tunnels
            .iter()
            .position(|(_, t)| t.remote_port == 8080)
            .expect("应有隧道记录");
        let _ = m.tunnels[pos].1.close();
    }
    let st = m.heal(&s, Duration::from_secs(8)).unwrap();
    assert!(st.is_up(), "断开后 heal 应重建成功，实际 {st:?}");
    assert_eq!(m.len(), 1, "重建后不应残留多余隧道");
    std::fs::remove_dir_all(&d).ok();
}

/// 没有记录过的（节点, 端口）不能瞎猜规格，必须明确报错。
#[test]
fn heal_without_spec_errors_clearly() {
    let mut m = TunnelManager::new(port_base(90).0, port_base(90).1, "ssh", None).unwrap();
    let e = m.heal(&spec(9999), Duration::from_millis(200)).unwrap_err();
    assert!(e.to_string().contains("没有对应的隧道规格"), "got {e}");
}

/// 不同节点复用同一 remote_port（8080）时，spec 记录必须各存各的，
/// heal 只认「节点 + 端口」，不能串到别的节点。
///
/// 这是 qwen2.5-0.5b unactive 的根因回归用例：两台机器都用 8080，
/// 旧实现 specs[8080] 被后者覆盖，heal 时拿到的是别的节点的 spec。
#[cfg(unix)]
#[test]
fn heal_distinguishes_same_remote_port_on_different_nodes() {
    let d = tmpdir("twonodes");
    let script = r#"
port=""
prev=""
for a in "$@"; do
  if [ "$prev" = "-L" ]; then port=$(echo "$a" | cut -d: -f2); fi
  prev="$a"
done
exec python3 -c "import socket,time
s=socket.socket(); s.setsockopt(socket.SOL_SOCKET,socket.SO_REUSEADDR,1)
s.bind(('127.0.0.1',$port)); s.listen(5); time.sleep(30)"
"#;
    let bin = fake_ssh(&d, script);
    let mut m = TunnelManager::new(
        port_base(60).0,
        port_base(60).1,
        bin.to_string_lossy(),
        Some(d.clone()),
    )
    .unwrap();
    let a = spec(8080); // 节点 A（fake host）
    let mut b = a.clone();
    b.ssh_host = "10.0.0.2".to_string(); // 节点 B，同一 remote_port
    let pa = m.establish(&a, Duration::from_secs(8)).unwrap().local_port;
    let pb = m.establish(&b, Duration::from_secs(8)).unwrap().local_port;
    assert_ne!(pa, pb, "本地端口必须全局唯一");

    // 各自 heal 都是空操作：端口不变，且没有多出隧道
    let sa = m.heal(&a, Duration::from_secs(8)).unwrap();
    let sb = m.heal(&b, Duration::from_secs(8)).unwrap();
    assert_eq!(sa.local_port(), Some(pa));
    assert_eq!(sb.local_port(), Some(pb));
    assert_eq!(m.len(), 2);
    assert_eq!(m.local_port_for_spec(&a), Some(pa));
    assert_eq!(m.local_port_for_spec(&b), Some(pb));

    // 只关节点 A：B 必须完好
    assert!(m.close_by_spec(&a).unwrap());
    assert_eq!(m.len(), 1, "关 A 不能误关 B");
    assert_eq!(m.local_port_for_spec(&a), None);
    assert_eq!(m.local_port_for_spec(&b), Some(pb));
    assert!(!m.close_by_spec(&a).unwrap(), "重复关闭应幂等");
    let sb = m.heal(&b, Duration::from_secs(8)).unwrap();
    assert_eq!(sb.local_port(), Some(pb));
    std::fs::remove_dir_all(&d).ok();
}

/// 同节点同远端端口：台账端口变了（同模型重新部署），网关进程里
/// 旧部署的隧道还活着。heal 必须以台账端口为准：关旧隧道、在新端口
/// 重建，而不是复用旧隧道返回旧端口（实测导致永远 unactive）。
#[test]
fn heal_follows_ledger_port_over_stale_tunnel() {
    let d = tmpdir("ledgerport");
    let script = r#"
port=""
prev=""
for a in "$@"; do
  if [ "$prev" = "-L" ]; then port=$(echo "$a" | cut -d: -f2); fi
  prev="$a"
done
exec python3 -c "import socket,time
s=socket.socket(); s.setsockopt(socket.SOL_SOCKET,socket.SO_REUSEADDR,1)
s.bind(('127.0.0.1',$port)); s.listen(5); time.sleep(30)"
"#;
    let bin = fake_ssh(&d, script);
    let (lo, hi) = port_base(80);
    let mut m = TunnelManager::new(lo, hi, bin.to_string_lossy(), Some(d.clone())).unwrap();

    // 旧部署：端口由管理器分配
    let old = spec(8080);
    let p_old = m
        .establish(&old, Duration::from_secs(8))
        .unwrap()
        .local_port;

    // 新部署：同节点同远端端口，台账端口是区间内另一个可绑定端口
    let ledger_port = (lo..=hi)
        .find(|p| *p != p_old && process::is_port_bindable(*p))
        .expect("区间内应有可用端口");
    let mut ledger = old.clone();
    ledger.forwards[0].local_port = ledger_port;

    let st = m.heal(&ledger, Duration::from_secs(8)).unwrap();
    assert!(st.is_up(), "{st:?}");
    assert_eq!(st.local_port(), Some(ledger_port), "必须建在台账端口上");
    assert_eq!(m.len(), 1, "端口不符的旧隧道必须被关闭，不能残留");
    assert_eq!(m.local_port_for_spec(&ledger), Some(ledger_port));

    // 再次 heal：健康时是空操作，端口不变
    let st = m.heal(&ledger, Duration::from_secs(8)).unwrap();
    assert_eq!(st.local_port(), Some(ledger_port));
    assert_eq!(m.len(), 1);
    std::fs::remove_dir_all(&d).ok();
}

/// establish 同样不能复用端口不符的旧隧道。
#[test]
fn establish_replaces_stale_tunnel_with_other_local_port() {
    let d = tmpdir("staleport");
    let script = r#"
port=""
prev=""
for a in "$@"; do
  if [ "$prev" = "-L" ]; then port=$(echo "$a" | cut -d: -f2); fi
  prev="$a"
done
exec python3 -c "import socket,time
s=socket.socket(); s.setsockopt(socket.SOL_SOCKET,socket.SO_REUSEADDR,1)
s.bind(('127.0.0.1',$port)); s.listen(5); time.sleep(30)"
"#;
    let bin = fake_ssh(&d, script);
    let (lo, hi) = port_base(90);
    let mut m = TunnelManager::new(lo, hi, bin.to_string_lossy(), Some(d.clone())).unwrap();
    let old = spec(8080);
    let p_old = m
        .establish(&old, Duration::from_secs(8))
        .unwrap()
        .local_port;
    let ledger_port = (lo..=hi)
        .find(|p| *p != p_old && process::is_port_bindable(*p))
        .expect("区间内应有可用端口");
    let mut ledger = old.clone();
    ledger.forwards[0].local_port = ledger_port;
    let p = m
        .establish(&ledger, Duration::from_secs(8))
        .unwrap()
        .local_port;
    assert_eq!(p, ledger_port);
    assert_eq!(m.len(), 1, "旧隧道必须被替换");
    assert!(!process::is_port_bindable(ledger_port), "新端口应在监听");
    std::fs::remove_dir_all(&d).ok();
}

#[test]
fn close_all_is_idempotent() {
    let mut m = TunnelManager::new(port_base(40).0, port_base(40).1, "ssh", None).unwrap();
    assert_eq!(m.close_all().unwrap(), 0);
    assert_eq!(m.close_all().unwrap(), 0);
}

#[test]
fn missing_ssh_binary_reports_clearly() {
    let mut m = TunnelManager::new(
        port_base(50).0,
        port_base(50).1,
        "/nonexistent/ssh-xyz",
        None,
    )
    .unwrap();
    let e = m
        .establish(&spec(8080), Duration::from_millis(300))
        .unwrap_err();
    assert!(matches!(e, MnError::Network { .. }));
    assert!(m.occupied_ports().is_empty());
}
