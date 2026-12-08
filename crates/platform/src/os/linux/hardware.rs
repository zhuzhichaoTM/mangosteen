//! Linux 硬件画像采集实现（/proc + rocm-smi）。

use std::process::Command;

use crate::hardware_profile::{Accelerator, AcceleratorVendor};

/// 返回 `(型号, 物理核, 逻辑核)`。
pub fn cpu_info(warnings: &mut Vec<String>) -> (String, u32, u32) {
    let logical = std::thread::available_parallelism()
        .map(|n| n.get() as u32)
        .unwrap_or(1);
    let info = std::fs::read_to_string("/proc/cpuinfo").unwrap_or_default();
    let model = info
        .lines()
        .find_map(|l| {
            l.strip_prefix("model name")
                .and_then(|r| r.split_once(':'))
                .map(|(_, v)| v.trim().to_string())
        })
        .or_else(|| {
            info.lines().find_map(|l| {
                l.strip_prefix("Model")
                    .and_then(|r| r.split_once(':'))
                    .map(|(_, v)| v.trim().to_string())
            })
        })
        .unwrap_or_else(|| {
            warnings.push("无法从 /proc/cpuinfo 读取 CPU 型号".into());
            "unknown".to_string()
        });
    // 物理核 = 去重后的 (physical id, core id) 对数
    let physical = count_physical_cores(&info).unwrap_or(logical);
    (model, physical, logical)
}

/// 返回 `(总内存, 可用内存)` 字节数。
pub fn memory_info(warnings: &mut Vec<String>) -> (u64, u64) {
    let info = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
    let total = parse_meminfo_kb(&info, "MemTotal")
        .map(|kb| kb * 1024)
        .unwrap_or_else(|| {
            warnings.push("无法从 /proc/meminfo 读取 MemTotal".into());
            8 << 30
        });
    let avail = parse_meminfo_kb(&info, "MemAvailable")
        .map(|kb| kb * 1024)
        .unwrap_or(total / 2);
    (total, avail.min(total))
}

/// Linux 平台专属 GPU（AMD rocm-smi）。
pub fn platform_gpus(_total_mem: u64, warnings: &mut Vec<String>) -> Vec<Accelerator> {
    amd_gpus(warnings)
}

/// 解析 Linux `/proc/cpuinfo` 中的物理核数量。
fn count_physical_cores(info: &str) -> Option<u32> {
    use std::collections::HashSet;
    let mut set = HashSet::new();
    let mut cur_phys: Option<String> = None;
    let mut cur_core: Option<String> = None;
    for line in info.lines() {
        let line = line.trim();
        if line.is_empty() {
            if let (Some(p), Some(c)) = (cur_phys.take(), cur_core.take()) {
                set.insert((p, c));
            }
            continue;
        }
        if let Some((k, v)) = line.split_once(':') {
            let (k, v) = (k.trim(), v.trim().to_string());
            match k {
                "physical id" => cur_phys = Some(v),
                "core id" => cur_core = Some(v),
                _ => {}
            }
        }
    }
    if let (Some(p), Some(c)) = (cur_phys, cur_core) {
        set.insert((p, c));
    }
    if set.is_empty() {
        None
    } else {
        Some(set.len() as u32)
    }
}

/// 解析 `/proc/meminfo` 中某个键的 kB 值。
fn parse_meminfo_kb(info: &str, key: &str) -> Option<u64> {
    info.lines().find_map(|l| {
        let rest = l.strip_prefix(key)?;
        let rest = rest.strip_prefix(':')?;
        rest.split_whitespace().next()?.parse::<u64>().ok()
    })
}

/// AMD GPU（Linux，`rocm-smi`）。
fn amd_gpus(warnings: &mut Vec<String>) -> Vec<Accelerator> {
    let out = match Command::new("rocm-smi")
        .args(["--showproductname", "--showmeminfo", "vram", "--csv"])
        .output()
    {
        Ok(o) if o.status.success() => o,
        _ => return Vec::new(),
    };
    let text = String::from_utf8_lossy(&out.stdout);
    // 输出格式跨版本不稳定，只做尽力而为的解析
    let mut gpus = Vec::new();
    for line in text.lines().skip(1) {
        let parts: Vec<&str> = line.split(',').map(|s| s.trim()).collect();
        if parts.len() < 2 {
            continue;
        }
        let name = parts
            .iter()
            .find(|p| p.to_lowercase().contains("radeon") || p.to_lowercase().contains("instinct"))
            .map(|s| s.to_string());
        let vram = parts
            .iter()
            .find_map(|p| p.parse::<u64>().ok().filter(|v| *v > 1 << 20));
        if let (Some(name), Some(bytes)) = (name, vram) {
            gpus.push(Accelerator {
                name,
                vendor: AcceleratorVendor::Amd,
                vram_bytes: bytes,
                unified_memory_bytes: 0,
                compute_capability: Some("rocm".into()),
                fp16_tflops: None,
                memory_bandwidth_gbps: None,
            });
        }
    }
    if gpus.is_empty() {
        warnings.push("检测到 rocm-smi 但未解析出 AMD 显存信息".into());
    }
    gpus
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_meminfo_handles_real_format() {
        let sample = "MemTotal:       32716512 kB\n\
                      MemFree:         1234567 kB\n\
                      MemAvailable:   20971520 kB\n\
                      Buffers:          123456 kB\n";
        assert_eq!(parse_meminfo_kb(sample, "MemTotal"), Some(32_716_512));
        assert_eq!(parse_meminfo_kb(sample, "MemAvailable"), Some(20_971_520));
        assert_eq!(parse_meminfo_kb(sample, "Nonexistent"), None);
    }

    #[test]
    fn count_physical_cores_dedups_hyperthreads() {
        // 2 物理核 × 2 超线程 = 4 逻辑核
        let sample = "\
processor\t: 0
physical id\t: 0
core id\t\t: 0

processor\t: 1
physical id\t: 0
core id\t\t: 1

processor\t: 2
physical id\t: 0
core id\t\t: 0

processor\t: 3
physical id\t: 0
core id\t\t: 1

";
        assert_eq!(count_physical_cores(sample), Some(2));
    }

    #[test]
    fn count_physical_cores_returns_none_when_absent() {
        assert_eq!(count_physical_cores("processor\t: 0\n"), None);
        assert_eq!(count_physical_cores(""), None);
    }
}
