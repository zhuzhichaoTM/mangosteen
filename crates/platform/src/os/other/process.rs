//! 其他平台进程能力兜底实现（不编造探测结果）。

use std::path::{Path, PathBuf};
use std::process::{Child, Command};

pub const fn path_separator() -> &'static str {
    ":"
}

pub fn executable_candidates(name: &str) -> Vec<PathBuf> {
    vec![PathBuf::from(name)]
}

pub fn is_executable(_path: &Path) -> bool {
    true
}

pub fn configure_command(_cmd: &mut Command) {}

pub fn send_graceful(_child: &Child, _pid: u32) {}

pub fn find_listener_pid(_port: u16) -> Option<u32> {
    None
}

pub fn process_alive(_pid: u32) -> bool {
    false
}

pub fn send_signal_term(_pid: u32) {}

pub fn send_signal_kill(_pid: u32) {}

pub fn process_is_zombie_or_unknown(_pid: u32) -> bool {
    true
}

pub fn process_exe(_pid: u32) -> Option<PathBuf> {
    None
}

pub fn pid_command_line(_pid: u32) -> Option<String> {
    None
}
