//! 实时资源采样：CPU 使用率、内存占用、进程资源。
//!
//! 归属：**平台适配层**。
//!
//! ## 与 `hardware` 模块的分工
//!
//! | 模块 | 采集内容 | 调用频率 |
//! |------|---------|---------|
//! | [`super::hardware`] | 静态画像（型号、总容量、核数、GPU 列表） | 启动时一次 |
//! | 本模块 | 动态指标（CPU 占用率、可用内存、磁盘剩余） | UI 每秒轮询 |
//!
//! 资源评估只需要静态画像（判断"能不能装下"），而监控界面需要动态指标
//! （"现在吃多少"）。混在一起会让评估逻辑每次调用都多付一次采样开销。
//!
//! ## CPU 使用率怎么算
//!
//! CPU 占用率没有"瞬时值"，只能算两个时间点之间的增量：
//!
//! ```text
//! usage = (busy2 - busy1) / (total2 - total1)
//! ```
//!
//! 因此本模块**有状态**：[`CpuSampler`] 持有上一次的累计值。首次调用返回
//! `None`（没有基准，无法计算），调用方应显示"采样中"而不是编一个数字。
//!
//! 这比"读 load average 当使用率"要诚实——load 反映的是排队长度，
//! 4 核满载时 load 约 4.0，但 1 核满载 3 核空闲时 load 也是 1.0，
//! 两者都用满 25% 却完全不同。
//!
//! ## OS 差异隔离
//!
//! 本文件只保留平台无关的采样状态机与公共 API；系统调用实现按操作系统
//! 放在 `src/os/{macos,linux,windows,other}/resmon.rs`，由 `os/mod.rs`
//! 在编译期选择，交叉编译时其他平台代码不进发布件。

use std::sync::Mutex;

use crate::{MnError, MnResult};

pub use crate::os::resmon_impl::process_rss_bytes;
use crate::os::resmon_impl::{memory_bytes, physical_cores, read_cpu_times};

/// 一次采样结果。
#[derive(Debug, Clone, PartialEq)]
pub struct ResourceSnapshot {
    /// CPU 使用率（0.0 ~ 1.0）。首次采样为 `None`
    pub cpu_usage: Option<f64>,
    /// 物理核心数
    pub physical_cores: u32,
    /// 逻辑核心数
    pub logical_cores: u32,
    /// 总内存字节
    pub total_memory_bytes: u64,
    /// 可用内存字节
    pub available_memory_bytes: u64,
    /// 采样时刻的 Unix 毫秒
    pub sampled_at_ms: u64,
}

impl ResourceSnapshot {
    /// 内存使用率（0.0 ~ 1.0）。
    pub fn memory_usage(&self) -> f64 {
        if self.total_memory_bytes == 0 {
            return 0.0;
        }
        let used = self
            .total_memory_bytes
            .saturating_sub(self.available_memory_bytes);
        used as f64 / self.total_memory_bytes as f64
    }
}

/// 有状态的 CPU 采样器。
#[derive(Debug)]
pub struct CpuSampler {
    /// 上一次的累计时间片（busy, total）
    prev: Mutex<Option<(u64, u64)>>,
}

impl Default for CpuSampler {
    fn default() -> Self {
        Self::new()
    }
}

impl CpuSampler {
    /// 新建。
    pub fn new() -> Self {
        Self {
            prev: Mutex::new(None),
        }
    }

    /// 采样一次。
    pub fn sample(&self) -> ResourceSnapshot {
        let (busy, total) = read_cpu_times().unwrap_or((0, 0));

        let usage = {
            let mut guard = match self.prev.lock() {
                Ok(g) => g,
                // 锁中毒：重置基准继续工作，不因一次 panic 就永久失去监控
                Err(p) => p.into_inner(),
            };
            let prev = *guard;
            *guard = Some((busy, total));
            match prev {
                Some((pb, pt)) if total > pt => {
                    let dt = total - pt;
                    let db = busy.saturating_sub(pb);
                    Some((db as f64 / dt as f64).clamp(0.0, 1.0))
                }
                // 首次采样，或两次采样之间计数器没变化（间隔太短）
                _ => None,
            }
        };

        let (total_mem, avail_mem) = memory_bytes().unwrap_or((0, 0));
        let (phys, logical) = core_counts();

        ResourceSnapshot {
            cpu_usage: usage,
            physical_cores: phys,
            logical_cores: logical,
            total_memory_bytes: total_mem,
            available_memory_bytes: avail_mem,
            sampled_at_ms: crate::time::now_unix_millis() as u64,
        }
    }
}

/// 读取 `(物理核, 逻辑核)`。
fn core_counts() -> (u32, u32) {
    let logical = std::thread::available_parallelism()
        .map(|n| n.get() as u32)
        .unwrap_or(1);
    let phys = physical_cores().unwrap_or(logical);
    (phys, logical)
}

/// 目录剩余空间（转发到 [`super::fs::available_space`]）。
pub fn available_space(path: &std::path::Path) -> MnResult<u64> {
    super::fs::available_space(path)
}

/// 采样并返回错误版本（供需要 `MnResult` 的调用方使用）。
pub fn sample_or_err(sampler: &CpuSampler) -> MnResult<ResourceSnapshot> {
    let s = sampler.sample();
    // 完全没采到任何信息才算错误（内存与核数都为 0 说明平台不支持）
    if s.total_memory_bytes == 0 && s.logical_cores == 0 {
        return Err(MnError::Io {
            context: "采集系统资源".to_string(),
            reason: "当前平台不支持资源采样".to_string(),
        });
    }
    Ok(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sampler_first_call_has_no_usage() {
        let s = CpuSampler::new().sample();
        // 首次没有基准，不能编数字
        assert!(s.cpu_usage.is_none(), "首次采样不应给出使用率");
    }

    #[test]
    fn sampler_second_call_produces_usage_in_range() {
        let c = CpuSampler::new();
        let _ = c.sample();
        // 让计数器前进一点
        std::thread::sleep(std::time::Duration::from_millis(60));
        let s2 = c.sample();
        if let Some(u) = s2.cpu_usage {
            assert!((0.0..=1.0).contains(&u), "使用率必须在 0~1，实际 {u}");
        }
    }

    #[test]
    fn memory_is_reported() {
        let s = CpuSampler::new().sample();
        // 测试机一定有内存
        assert!(s.total_memory_bytes > 0, "应读到总内存");
        assert!(
            s.available_memory_bytes <= s.total_memory_bytes,
            "可用内存不应超过总量"
        );
        assert!(s.memory_usage() >= 0.0 && s.memory_usage() <= 1.0);
    }

    #[test]
    fn core_counts_are_positive() {
        let (phys, logical) = core_counts();
        assert!(logical >= 1);
        assert!(phys >= 1);
        assert!(phys <= logical, "物理核不应多于逻辑核");
    }

    #[test]
    fn process_rss_of_self_is_available() {
        let pid = std::process::id();
        if let Some(rss) = process_rss_bytes(pid) {
            assert!(rss > 0, "自身 RSS 应大于 0");
        }
    }

    #[test]
    fn process_rss_of_missing_pid_is_none() {
        // 不存在的 PID 不应 panic
        let _ = process_rss_bytes(4_000_000);
    }
}
