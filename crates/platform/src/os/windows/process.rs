//! Windows 进程实现（taskkill / netstat / wmic）。

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

pub const fn path_separator() -> &'static str {
    ";"
}

pub fn executable_candidates(name: &str) -> Vec<PathBuf> {
    vec![
        PathBuf::from(format!("{name}.exe")),
        PathBuf::from(format!("{name}.cmd")),
        PathBuf::from(name),
    ]
}

pub fn is_executable(_path: &Path) -> bool {
    // Windows 通过扩展名与 PATH 判定，文件存在即可尝试执行
    true
}

pub fn configure_command(cmd: &mut Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    cmd.creation_flags(CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW);
}

pub fn send_graceful(_child: &Child, pid: u32) {
    // taskkill 不带 /F 会发送 WM_CLOSE，对控制台程序等价于 CTRL_C_EVENT 的替代
    let _ = Command::new("taskkill")
        .args(["/PID", &pid.to_string(), "/T"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

pub fn find_listener_pid(port: u16) -> Option<u32> {
    // netstat -ano 列出所有连接和监听端口，最后一列是 PID
    // 示例输出：
    //   TCP    0.0.0.0:11516          0.0.0.0:0              LISTENING       12345
    let out = Command::new("netstat")
        .args(["-ano"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.contains(&format!(":{port} ")) && trimmed.contains("LISTENING") {
            let pid = trimmed.split_whitespace().last()?.parse::<u32>().ok()?;
            return Some(pid);
        }
    }
    None
}

pub fn process_alive(pid: u32) -> bool {
    let out = Command::new("tasklist")
        .args(["/FI", &format!("PID eq {pid}"), "/NH"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output();
    match out {
        Ok(o) => String::from_utf8_lossy(&o.stdout).contains(&pid.to_string()),
        Err(_) => false,
    }
}

pub fn send_signal_term(pid: u32) {
    let _ = Command::new("taskkill")
        .args(["/PID", &pid.to_string(), "/T"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

pub fn send_signal_kill(pid: u32) {
    let _ = Command::new("taskkill")
        .args(["/PID", &pid.to_string(), "/T", "/F"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

pub fn process_is_zombie_or_unknown(_pid: u32) -> bool {
    // Windows 无 Unix 僵尸态
    true
}

pub fn process_exe(pid: u32) -> Option<PathBuf> {
    // Windows：wmic 查询可执行路径
    let out = Command::new("wmic")
        .args([
            "process",
            "where",
            &format!("ProcessId={pid}"),
            "get",
            "ExecutablePath",
            "/value",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let path = text
        .lines()
        .find_map(|l| l.strip_prefix("ExecutablePath="))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())?;
    Some(PathBuf::from(path))
}

/// 读取进程完整命令行。
///
/// 不用 WMI API（需要额外 COM 依赖），也不用 PowerShell（冷启动约 1 秒，
/// 探测路径上跑不起）：`wmic` 是 Win10/11 自带的命令行工具，单次调用
/// 约几十毫秒，且输出就是纯文本。wmic 在新版 Windows 被标记弃用但
/// 尚未移除；读不到时返回 `None` 自然降级，不引入硬依赖。
pub fn pid_command_line(pid: u32) -> Option<String> {
    // wmic 输出含表头与空行：「CommandLine」列可能为空（系统进程），
    // 也可能带前导空白（wmic 的对齐填充）。逐行找非空、非表头的那一行。
    let out = Command::new("wmic")
        .args([
            "process",
            "where",
            &format!("processid={pid}"),
            "get",
            "commandline",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    text.lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.eq_ignore_ascii_case("CommandLine"))
        .map(str::to_string)
}
