//! Linux 进程实现（复用 Unix 共享逻辑 + /proc 查询可执行路径/命令行）。

use std::path::PathBuf;

pub use crate::os::unix::process::{
    configure_command, executable_candidates, find_listener_pid, is_executable, path_separator,
    process_alive, process_is_zombie_or_unknown, send_graceful, send_signal_kill, send_signal_term,
};

/// 查询进程的可执行文件路径（`/proc/<pid>/exe`）。
pub fn process_exe(pid: u32) -> Option<PathBuf> {
    std::fs::read_link(format!("/proc/{pid}/exe")).ok()
}

/// 读取进程完整命令行（`/proc/<pid>/cmdline`，NUL 分隔转空格）。
pub fn pid_command_line(pid: u32) -> Option<String> {
    let bytes = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
    if bytes.is_empty() {
        return None;
    }
    let text = String::from_utf8_lossy(&bytes).replace('\0', " ");
    Some(text.trim().to_string())
}
