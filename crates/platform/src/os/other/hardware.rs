//! 其他平台硬件画像采集兜底实现（保守默认值，不编造数据）。

use crate::hardware_profile::Accelerator;

pub fn cpu_info(warnings: &mut Vec<String>) -> (String, u32, u32) {
    let logical = std::thread::available_parallelism()
        .map(|n| n.get() as u32)
        .unwrap_or(1);
    warnings.push("未知平台，CPU 信息使用默认值".into());
    ("unknown".to_string(), logical, logical)
}

pub fn memory_info(warnings: &mut Vec<String>) -> (u64, u64) {
    warnings.push("未知平台，内存使用默认值".into());
    (8 << 30, 4 << 30)
}

pub fn platform_gpus(_total_mem: u64, _warnings: &mut Vec<String>) -> Vec<Accelerator> {
    Vec::new()
}
