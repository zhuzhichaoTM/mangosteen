//! macOS 硬件画像采集实现（sysctl / system_profiler / Apple Silicon）。

use std::process::Command;

use crate::hardware_profile::{Accelerator, AcceleratorVendor};

/// 返回 `(型号, 物理核, 逻辑核)`。
pub fn cpu_info(warnings: &mut Vec<String>) -> (String, u32, u32) {
    let logical = std::thread::available_parallelism()
        .map(|n| n.get() as u32)
        .unwrap_or(1);
    let physical = sysctl_u64("hw.physicalcpu")
        .unwrap_or(logical as u64)
        .max(1) as u32;
    let model = sysctl_str("machdep.cpu.brand_string")
        .or_else(|| sysctl_str("hw.model"))
        .unwrap_or_else(|| {
            warnings.push("无法读取 CPU 型号（sysctl 不可用）".into());
            "Apple Silicon".to_string()
        });
    (model, physical, logical)
}

/// 返回 `(总内存, 可用内存)` 字节数。
pub fn memory_info(warnings: &mut Vec<String>) -> (u64, u64) {
    let total = sysctl_u64("hw.memsize").unwrap_or_else(|| {
        warnings.push("无法读取 hw.memsize，内存按 8GiB 估算".into());
        8 << 30
    });
    // macOS 无简单可靠的空闲内存接口；用 vm_stat 的 free+inactive 近似
    let avail = available_memory().unwrap_or(total / 2);
    (total, avail.min(total))
}

/// macOS 平台专属 GPU（Apple Silicon 统一内存 + Intel Mac 独显）。
pub fn platform_gpus(total_mem: u64, warnings: &mut Vec<String>) -> Vec<Accelerator> {
    let mut gpus = Vec::new();
    if let Some(apple) = apple_silicon_gpu(total_mem, warnings) {
        gpus.push(apple);
    } else {
        gpus.extend(discrete_gpus(warnings));
    }
    gpus
}

fn available_memory() -> Option<u64> {
    let out = Command::new("vm_stat").output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let page_size = text
        .lines()
        .find(|l| l.contains("page size of"))
        .and_then(|l| {
            l.split("page size of")
                .nth(1)?
                .split_whitespace()
                .next()?
                .parse::<u64>()
                .ok()
        })
        .unwrap_or(4096);
    let get = |label: &str| -> u64 {
        text.lines()
            .find(|l| l.trim_start().starts_with(label))
            .and_then(|l| l.split(':').nth(1))
            .map(|v| v.trim().trim_end_matches('.').replace('.', ""))
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(0)
    };
    // free + inactive + speculative 约等于可用
    let pages = get("Pages free") + get("Pages inactive") + get("Pages speculative");
    if pages == 0 {
        None
    } else {
        Some(pages * page_size)
    }
}

fn apple_silicon_gpu(total_mem: u64, warnings: &mut Vec<String>) -> Option<Accelerator> {
    if !cfg!(target_arch = "aarch64") {
        return None;
    }
    // Apple Silicon：统一内存，显存不独立。型号从 sysctl 的系统标识推出。
    let brand = sysctl_str("machdep.cpu.brand_string")
        .or_else(|| sysctl_str("hw.model"))
        .unwrap_or_else(|| {
            warnings.push("无法读取 Apple Silicon 型号".into());
            "Apple Silicon".to_string()
        });
    // 内存带宽：不同代差别很大，只对已知系列给出保守值
    let bandwidth = if brand.contains("M1") {
        Some(68.0)
    } else if brand.contains("M2") {
        Some(100.0)
    } else if brand.contains("M3") {
        Some(150.0)
    } else if brand.contains("M4") {
        Some(120.0)
    } else if brand.contains("Ultra") {
        Some(800.0)
    } else if brand.contains("Max") {
        Some(400.0)
    } else {
        None
    };
    Some(Accelerator {
        name: brand,
        vendor: AcceleratorVendor::Apple,
        vram_bytes: 0,
        unified_memory_bytes: total_mem,
        compute_capability: Some("metal".to_string()),
        fp16_tflops: None,
        memory_bandwidth_gbps: bandwidth,
    })
}

/// macOS 独显（Intel Mac）。
fn discrete_gpus(warnings: &mut Vec<String>) -> Vec<Accelerator> {
    let out = match Command::new("system_profiler")
        .args(["SPDisplaysDataType", "-json"])
        .output()
    {
        Ok(o) if o.status.success() => o,
        _ => {
            warnings.push("system_profiler 不可用，无法探测 macOS 独显".into());
            return Vec::new();
        }
    };
    let text = String::from_utf8_lossy(&out.stdout);
    // 不引入 JSON 依赖：手动扫描 "model" / "vram" 字段
    let mut gpus = Vec::new();
    let mut cur_name: Option<String> = None;
    for line in text.lines() {
        let t = line.trim();
        if let Some(v) = json_field(t, "sppci_model") {
            cur_name = Some(v);
        } else if let Some(v) = json_field(t, "spdisplays_vram_shared") {
            if let (Some(name), Some(gib)) = (cur_name.take(), parse_vram(&v)) {
                gpus.push(Accelerator {
                    name: name.clone(),
                    vendor: vendor_of(&name),
                    vram_bytes: 0,
                    unified_memory_bytes: gib,
                    compute_capability: Some("metal".into()),
                    fp16_tflops: None,
                    memory_bandwidth_gbps: None,
                });
            }
        } else if let Some(v) = json_field(t, "spdisplays_vram") {
            if let (Some(name), Some(bytes)) = (cur_name.take(), parse_vram(&v)) {
                gpus.push(Accelerator {
                    name: name.clone(),
                    vendor: vendor_of(&name),
                    vram_bytes: bytes,
                    unified_memory_bytes: 0,
                    compute_capability: Some("metal".into()),
                    fp16_tflops: None,
                    memory_bandwidth_gbps: None,
                });
            }
        }
    }
    gpus
}

/// 从 `"key" : "value"` 形式的 JSON 行中取值。
fn json_field(line: &str, key: &str) -> Option<String> {
    if !line.contains(key) {
        return None;
    }
    let after = line.split(':').nth(1)?.trim();
    let v = after.trim_matches(|c| c == '"' || c == ',').trim();
    if v.is_empty() {
        None
    } else {
        Some(v.to_string())
    }
}

/// 解析 `"24 GB"` / `"8192 MB"` / `"8 GB"` 这类显存描述。
fn parse_vram(s: &str) -> Option<u64> {
    let s = s.trim();
    let num: String = s
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    let val: f64 = num.parse().ok()?;
    let upper = s.to_ascii_uppercase();
    let multiplier: f64 = if upper.contains("GB") {
        (1u64 << 30) as f64
    } else if upper.contains("MB") {
        (1u64 << 20) as f64
    } else if upper.contains("TB") {
        (1u64 << 40) as f64
    } else {
        return None;
    };
    Some((val * multiplier) as u64)
}

fn vendor_of(name: &str) -> AcceleratorVendor {
    let n = name.to_lowercase();
    if n.contains("amd") || n.contains("radeon") {
        AcceleratorVendor::Amd
    } else if n.contains("intel") {
        AcceleratorVendor::Intel
    } else {
        AcceleratorVendor::Nvidia
    }
}

fn sysctl_u64(key: &str) -> Option<u64> {
    let out = Command::new("sysctl").args(["-n", key]).output().ok()?;
    if !out.status.success() {
        return None;
    }
    String::from_utf8_lossy(&out.stdout).trim().parse().ok()
}

fn sysctl_str(key: &str) -> Option<String> {
    let out = Command::new("sysctl").args(["-n", key]).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vram_string_parsing() {
        assert_eq!(parse_vram("24 GB"), Some(24 << 30));
        assert_eq!(parse_vram("8192 MB"), Some(8192 << 20));
        assert_eq!(parse_vram("1 TB"), Some(1 << 40));
        assert_eq!(parse_vram("unknown"), None);
    }

    #[test]
    fn json_field_extraction() {
        assert_eq!(
            json_field(
                r#"  "sppci_model" : "AMD Radeon Pro 5500M","#,
                "sppci_model"
            ),
            Some("AMD Radeon Pro 5500M".to_string())
        );
        assert_eq!(json_field(r#""foo" : "bar","#, "sppci_model"), None);
    }

    #[test]
    fn vendor_classification() {
        assert_eq!(vendor_of("AMD Radeon Pro"), AcceleratorVendor::Amd);
        assert_eq!(vendor_of("Intel UHD 630"), AcceleratorVendor::Intel);
        assert_eq!(vendor_of("GeForce GTX 780M"), AcceleratorVendor::Nvidia);
    }
}
