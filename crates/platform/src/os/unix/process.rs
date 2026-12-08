//! Unix 共享进程实现（macOS / Linux）。
//!
//! 仅在 `cfg(unix)` 下编译；`process_exe` / `pid_command_line` 由各平台目录实现。

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

pub const fn path_separator() -> &'static str {
    ":"
}

pub fn executable_candidates(name: &str) -> Vec<PathBuf> {
    vec![PathBuf::from(name)]
}

pub fn is_executable(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    use std::os::unix::fs::PermissionsExt;
    meta.permissions().mode() & 0o111 != 0
}

pub fn configure_command(cmd: &mut Command) {
    use std::os::unix::process::CommandExt;
    // 新进程组：父进程意外退出时子进程不会收到同一终端的 Ctrl-C，
    // 但也避免了信号风暴；配合显式 terminate 使用。
    cmd.process_group(0);
}

pub fn send_graceful(child: &Child, pid: u32) {
    // SAFETY: kill(2) 接收 pid 与信号号，均为纯值参数；失败时返回 -1 不影响内存安全。
    unsafe {
        libc::kill(pid as libc::pid_t, libc::SIGTERM);
    }
    let _ = child;
}

pub fn find_listener_pid(port: u16) -> Option<u32> {
    let out = Command::new("lsof")
        .args(["-nP", &format!("-tiTCP:{port}"), "-sTCP:LISTEN"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::trim)
        .find_map(|l| l.parse::<u32>().ok())
}

pub fn process_alive(pid: u32) -> bool {
    // SAFETY: kill(pid, 0) 只做存在性与权限检查，不发送实际信号。
    unsafe { libc::kill(pid as libc::pid_t, 0) == 0 }
}

pub fn send_signal_term(pid: u32) {
    // SAFETY: kill(2) 参数均为纯值，不涉及内存访问。
    unsafe {
        libc::kill(pid as libc::pid_t, libc::SIGTERM);
    }
}

pub fn send_signal_kill(pid: u32) {
    // SAFETY: 同上。
    unsafe {
        libc::kill(pid as libc::pid_t, libc::SIGKILL);
    }
}

/// 判断进程是否为僵尸；无法判定时返回 `true`（倾向于「已终止」）。
///
/// 设计理由：SIGKILL 发出后，进程在正常权限下一定会死。此时若无法调用
/// `ps` 确认状态（受限环境），把「疑似僵尸」当成僵尸比误报失败更安全——
/// 误报会让你以为需要人工介入，而实际上资源已经释放了。
pub fn process_is_zombie_or_unknown(pid: u32) -> bool {
    let out = Command::new("ps")
        .args(["-o", "stat=", "-p", &pid.to_string()])
        .output();
    match out {
        Ok(o) => {
            let stat = String::from_utf8_lossy(&o.stdout).trim().to_string();
            if stat.is_empty() {
                // ps 查不到该 pid → 进程确实没了
                return true;
            }
            stat.starts_with('Z')
        }
        // 无法执行 ps（权限/沙箱）→ 无法判定，倾向已终止
        Err(_) => true,
    }
}
