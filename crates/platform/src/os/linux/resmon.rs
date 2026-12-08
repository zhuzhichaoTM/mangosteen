//! Linux 实时资源采样实现。
//!
//! 由 `src/os/mod.rs` 按 `target_os` 选择；其他平台实现不参与编译。

/// 读取 CPU 累计时间片，返回 `(busy, total)`。
pub(crate) fn read_cpu_times() -> Option<(u64, u64)> {
    // /proc/stat 第一行：cpu user nice system idle iowait irq softirq steal ...
    let text = std::fs::read_to_string("/proc/stat").ok()?;
    let line = text.lines().next()?;
    let nums: Vec<u64> = line
        .split_whitespace()
        .skip(1)
        .filter_map(|s| s.parse().ok())
        .collect();
    if nums.len() < 4 {
        return None;
    }
    // user nice system idle iowait irq softirq steal guest guest_nice
    let idle = nums[3] + nums.get(4).copied().unwrap_or(0);
    let total: u64 = nums.iter().take(8).sum();
    Some((total.saturating_sub(idle), total))
}

/// 读取 `(总内存, 可用内存)` 字节数。
pub(crate) fn memory_bytes() -> Option<(u64, u64)> {
    let text = std::fs::read_to_string("/proc/meminfo").ok()?;
    let mut total = 0u64;
    let mut avail = 0u64;
    for line in text.lines() {
        if let Some(v) = line.strip_prefix("MemTotal:") {
            total = parse_kb(v)? * 1024;
        } else if let Some(v) = line.strip_prefix("MemAvailable:") {
            avail = parse_kb(v)? * 1024;
        }
    }
    if total == 0 {
        return None;
    }
    Some((total, avail.min(total)))
}

fn parse_kb(s: &str) -> Option<u64> {
    s.split_whitespace().next()?.parse().ok()
}

/// 读取物理核数。
pub(crate) fn physical_cores() -> Option<u32> {
    let text = std::fs::read_to_string("/proc/cpuinfo").ok()?;
    let mut pairs: Vec<(String, String)> = Vec::new();
    let mut phys_id: Option<String> = None;
    let mut core_id: Option<String> = None;
    for line in text.lines() {
        if line.trim().is_empty() {
            if let (Some(p), Some(c)) = (phys_id.take(), core_id.take()) {
                pairs.push((p, c));
            }
            continue;
        }
        if let Some((k, v)) = line.split_once(':') {
            match k.trim() {
                "physical id" => phys_id = Some(v.trim().to_string()),
                "core id" => core_id = Some(v.trim().to_string()),
                _ => {}
            }
        }
    }
    if let (Some(p), Some(c)) = (phys_id, core_id) {
        pairs.push((p, c));
    }
    pairs.sort();
    pairs.dedup();
    if pairs.is_empty() {
        None
    } else {
        Some(pairs.len() as u32)
    }
}

/// 查询指定 PID 的 RSS 字节数。
pub fn process_rss_bytes(pid: u32) -> Option<u64> {
    // /proc/<pid>/statm 第二列是 RSS 页数
    let text = std::fs::read_to_string(format!("/proc/{pid}/statm")).ok()?;
    let pages: u64 = text.split_whitespace().nth(1)?.parse().ok()?;
    Some(pages * 4096)
}
