//! macOS 进程实现（复用 Unix 共享逻辑 + ps 查询可执行路径/命令行）。

use std::path::PathBuf;
use std::process::{Command, Stdio};

pub use crate::os::unix::process::{
    configure_command, executable_candidates, find_listener_pid, is_executable, path_separator,
    process_alive, process_is_zombie_or_unknown, send_graceful, send_signal_kill, send_signal_term,
};

/// 查询进程的可执行文件路径（`ps -o comm=` 给出完整路径）。
pub fn process_exe(pid: u32) -> Option<PathBuf> {
    let out = Command::new("ps")
        .args(["-o", "comm=", "-p", &pid.to_string()])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!s.is_empty()).then(|| PathBuf::from(s))
}

/// 读取进程完整命令行。
pub fn pid_command_line(pid: u32) -> Option<String> {
    let out = Command::new("ps")
        .args(["-p", &pid.to_string(), "-o", "command="])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!text.is_empty()).then_some(text)
}
