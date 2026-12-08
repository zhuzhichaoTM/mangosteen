//! macOS 实时资源采样实现。
//!
//! 由 `src/os/mod.rs` 按 `target_os` 选择；其他平台实现不参与编译。

use std::process::Command;

/// 读取 CPU 累计时间片，返回 `(busy, total)`。
// `mach_host_self` 在 libc 中标为 deprecated（建议改用 mach2 crate）。
// 但 mach2 会引入一个新依赖，而这里的用法正是官方文档给的标准写法，
// 且返回值无需释放。为一个已弃用但仍受支持、且语义正确的 API 引入
// 新依赖不划算，因此显式忽略该告警。
#[allow(deprecated)]
pub(crate) fn read_cpu_times() -> Option<(u64, u64)> {
    // macOS 没有 `kern.cp_time`（那是 FreeBSD 的）。正确做法是 mach 的
    // host_statistics(HOST_CPU_LOAD_INFO)，它返回 CPU_STATE_USER/SYSTEM/
    // IDLE/NICE 四个累计 tick。
    //
    // SAFETY: host_cpu_load_info 与 count 都在栈上分配且正确初始化；
    // mach_host_self 返回当前任务的 host 端口（无需释放）。
    unsafe {
        let mut info: libc::host_cpu_load_info = std::mem::zeroed();
        let mut count = libc::HOST_CPU_LOAD_INFO_COUNT;
        let kr = libc::host_statistics(
            libc::mach_host_self(),
            libc::HOST_CPU_LOAD_INFO,
            &mut info as *mut _ as libc::host_info_t,
            &mut count,
        );
        if kr != 0 {
            return None;
        }
        // cpu_ticks 顺序：USER, SYSTEM, IDLE, NICE
        let user = info.cpu_ticks[libc::CPU_STATE_USER as usize] as u64;
        let system = info.cpu_ticks[libc::CPU_STATE_SYSTEM as usize] as u64;
        let idle = info.cpu_ticks[libc::CPU_STATE_IDLE as usize] as u64;
        let nice = info.cpu_ticks[libc::CPU_STATE_NICE as usize] as u64;
        let busy = user + system + nice;
        Some((busy, busy + idle))
    }
}

/// 读取 `(总内存, 可用内存)` 字节数。
pub(crate) fn memory_bytes() -> Option<(u64, u64)> {
    // 总量：hw.memsize；可用：vm_stat 的 free + inactive（inactive 可被回收）
    let total = {
        let out = Command::new("sysctl")
            .arg("-n")
            .arg("hw.memsize")
            .output()
            .ok()?;
        String::from_utf8_lossy(&out.stdout)
            .trim()
            .parse::<u64>()
            .ok()?
    };

    let out = Command::new("vm_stat").output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    // 页大小写在首行："Mach Virtual Memory Statistics: (page size of 16384 bytes)"
    let page_size: u64 = text
        .lines()
        .next()
        .and_then(|l| l.split("page size of ").nth(1))
        .and_then(|s| s.split_whitespace().next())
        .and_then(|s| s.parse().ok())
        .unwrap_or(4096);

    let mut free_pages = 0u64;
    let mut inactive_pages = 0u64;
    for line in text.lines() {
        let Some((key, val)) = line.split_once(':') else {
            continue;
        };
        let v: u64 = val
            .trim()
            .trim_end_matches('.')
            .replace(',', "")
            .parse()
            .unwrap_or(0);
        if key.contains("Pages free") {
            free_pages = v;
        } else if key.contains("Pages inactive") {
            inactive_pages = v;
        }
    }
    let avail = (free_pages + inactive_pages) * page_size;
    Some((total, avail.min(total)))
}

/// 读取 `(物理核, 逻辑核)` 中的物理核数。
pub(crate) fn physical_cores() -> Option<u32> {
    let out = Command::new("sysctl")
        .arg("-n")
        .arg("hw.physicalcpu")
        .output()
        .ok()?;
    String::from_utf8_lossy(&out.stdout).trim().parse().ok()
}

/// 查询指定 PID 的 RSS 字节数。
pub fn process_rss_bytes(pid: u32) -> Option<u64> {
    // 用 libproc 直接查，不依赖 `ps` 子进程：
    // 受限环境（沙箱、精简的系统镜像）里 ps 可能不可用或没权限，
    // 而监控面板不该因为一个外部命令缺失就整块空白。
    //
    // SAFETY: proc_pidinfo 只写入本函数提供的栈上缓冲区，
    // 缓冲区大小与实际结构体大小一致。
    unsafe {
        let mut info: libc::proc_taskinfo = std::mem::zeroed();
        let size = std::mem::size_of::<libc::proc_taskinfo>() as libc::c_int;
        let n = libc::proc_pidinfo(
            pid as libc::c_int,
            libc::PROC_PIDTASKINFO,
            0,
            &mut info as *mut _ as *mut libc::c_void,
            size,
        );
        if n == size {
            return Some(info.pti_resident_size);
        }
    }
    None
}
