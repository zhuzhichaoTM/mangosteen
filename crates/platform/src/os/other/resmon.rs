//! 其他平台实时资源采样兜底实现。
//!
//! 由 `src/os/mod.rs` 按 `target_os` 选择；不给出任何猜测的数字。

/// 读取 CPU 累计时间片：不支持。
pub(crate) fn read_cpu_times() -> Option<(u64, u64)> {
    None
}

/// 读取 `(总内存, 可用内存)` 字节数：不支持。
pub(crate) fn memory_bytes() -> Option<(u64, u64)> {
    None
}

/// 读取物理核数：不支持。
pub(crate) fn physical_cores() -> Option<u32> {
    None
}

/// 查询指定 PID 的 RSS 字节数：不支持。
pub fn process_rss_bytes(_pid: u32) -> Option<u64> {
    None
}
