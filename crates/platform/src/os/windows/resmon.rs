//! Windows 实时资源采样实现。
//!
//! 由 `src/os/mod.rs` 按 `target_os` 选择；其他平台实现不参与编译。

use std::process::Command;

/// 读取 CPU 累计时间片，返回 `(busy, total)`。
pub(crate) fn read_cpu_times() -> Option<(u64, u64)> {
    // Windows 无 /proc；用 typeperf 单次采样代价高（约 1s），不适合每秒轮询。
    // 因此这里返回 None，UI 会显示"不可用"，而不是给出错误的数字。
    // 需要精确 CPU 占用时应改用 PDH 计数器（引入 windows-sys 的 PDH 绑定），
    // 这属于后续优化项，当前不为了一个指标牺牲启动速度。
    None
}

/// 读取 `(总内存, 可用内存)` 字节数。
pub(crate) fn memory_bytes() -> Option<(u64, u64)> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    // SAFETY: MEMORYSTATUSEX 由本函数在栈上分配并正确初始化 dwLength，
    // 系统调用只写入该结构体。
    unsafe {
        let mut st: MEMORYSTATUSEX = std::mem::zeroed();
        st.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
        if GlobalMemoryStatusEx(&mut st) != 0 {
            Some((st.ullTotalPhys, st.ullAvailPhys))
        } else {
            None
        }
    }
}

/// 读取物理核数。
pub(crate) fn physical_cores() -> Option<u32> {
    use windows_sys::Win32::System::SystemInformation::{GetSystemInfo, SYSTEM_INFO};
    // SAFETY: SYSTEM_INFO 由本函数在栈上分配，系统调用只写入该结构体。
    unsafe {
        let mut info: SYSTEM_INFO = std::mem::zeroed();
        GetSystemInfo(&mut info);
        Some(info.dwNumberOfProcessors)
    }
}

/// 查询指定 PID 的 RSS 字节数。
pub fn process_rss_bytes(pid: u32) -> Option<u64> {
    // tasklist 的 CSV 输出里 Mem Usage 形如 "123,456 K"
    let out = Command::new("tasklist")
        .args(["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"])
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let line = text.lines().next()?;
    let kb: u64 = line
        .split("\",\"")
        .nth(4)?
        .replace(" K", "")
        .replace(',', "")
        .parse()
        .ok()?;
    Some(kb * 1024)
}
