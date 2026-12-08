//! 硬件画像采集：CPU / 内存 / GPU。
//!
//! 归属：**平台适配层**。资源评估引擎的数据来源。
//!
//! ## 各平台采集策略
//!
//! | 平台 | GPU 显存 | 内存 | CPU |
//! |------|---------|------|-----|
//! | macOS | `system_profiler SPDisplaysDataType -json`（Apple Silicon 读 `unified_memory`） | `sysctl hw.memsize` | `sysctl hw.physicalcpu hw.logicalcpu` |
//! | Linux | `nvidia-smi --query-gpu=... --format=csv`，AMD 读 `rocm-smi` | `/proc/meminfo` `MemTotal` | 解析 `/proc/cpuinfo`（去重 physical id + core id） |
//! | Windows | `nvidia-smi` 同上；无则 WMI 查询 | `GlobalMemoryStatusEx` | `GetSystemInfo` |
//!
//! ## 降级策略（重要）
//!
//! 采集失败**绝不**导致进程退出。每一项失败都退回保守默认值并记录到
//! [`HardwareProbe::warnings`]，让用户在 `mangosteen doctor` 里看到真实原因。
//! 这与「部署失败自动降级重试」是同一设计哲学：宁可慢一点也别跑不起来。
//!
//! ## OS 差异隔离
//!
//! CPU / 内存 / 平台专属 GPU 的采集实现放在
//! `src/os/{macos,linux,windows,other}/hardware.rs`，由 `os/mod.rs`
//! 编译期选择；本文件只保留通用入口与 NVIDIA 公共采集逻辑。

use std::process::Command;

use crate::hardware_profile::{Accelerator, AcceleratorVendor, HardwareProfile, HostProfile};
use serde::{Deserialize, Serialize};

/// 采集结果。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HardwareProbe {
    /// 硬件画像
    pub profile: HardwareProfile,
    /// 降级/异常提示
    #[serde(default)]
    pub warnings: Vec<String>,
}

impl HardwareProbe {
    /// 采集失败时的保守兜底画像：假设 8GB 内存、4 核、无 GPU。
    pub fn fallback<S: Into<String>>(reason: S) -> Self {
        let reason = reason.into();
        Self {
            profile: HardwareProfile {
                os: super::os_name().to_string(),
                arch: super::arch_name().to_string(),
                host: HostProfile {
                    total_memory_bytes: 8 << 30,
                    available_memory_bytes: 4 << 30,
                    physical_cores: 4,
                    logical_cores: 4,
                    cpu_model: "unknown".to_string(),
                },
                accelerators: Vec::new(),
            },
            warnings: vec![format!(
                "硬件采集失败，已回退保守默认值（8GiB 内存 / 4 核 / 无加速卡）：{reason}"
            )],
        }
    }
}

/// 统一采集入口。
pub fn probe() -> HardwareProbe {
    let mut warnings = Vec::new();

    // ---- CPU（平台实现）----
    let (cpu_model, physical, logical) = crate::os::hardware_impl::cpu_info(&mut warnings);

    // ---- 内存（平台实现）----
    let (total_mem, avail_mem) = crate::os::hardware_impl::memory_info(&mut warnings);

    // ---- GPU：公共 NVIDIA 采样 + 平台专属采样 ----
    let mut accelerators = Vec::new();
    let mut gpu_warn = Vec::new();
    accelerators.extend(nvidia_gpus(&mut gpu_warn));
    accelerators.extend(crate::os::hardware_impl::platform_gpus(
        total_mem,
        &mut gpu_warn,
    ));
    warnings.extend(gpu_warn);

    let profile = HardwareProfile {
        os: super::os_name().to_string(),
        arch: super::arch_name().to_string(),
        host: HostProfile {
            total_memory_bytes: total_mem,
            available_memory_bytes: avail_mem,
            physical_cores: physical,
            logical_cores: logical,
            cpu_model,
        },
        accelerators,
    };
    HardwareProbe { profile, warnings }
}

/// NVIDIA GPU 采集（三平台通用，依赖 `nvidia-smi`）。
///
/// 查询字段刻意最小化：显存、名称、算力、带宽。
fn nvidia_gpus(warnings: &mut Vec<String>) -> Vec<Accelerator> {
    let out = match Command::new("nvidia-smi")
        .args([
            "--query-gpu=name,memory.total,compute_cap,memory.bus_width",
            "--format=csv,noheader,nounits",
        ])
        .output()
    {
        Ok(o) => o,
        Err(_) => return Vec::new(), // 未安装 nvidia-smi：正常情况，不告警
    };
    if !out.status.success() {
        warnings.push("nvidia-smi 执行失败，未能获取 NVIDIA 显存信息".into());
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut gpus = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let parts: Vec<&str> = line.split(',').map(|s| s.trim()).collect();
        if parts.len() < 2 {
            continue;
        }
        let name = parts[0].to_string();
        // nvidia-smi 的 memory.total 单位是 MiB
        let vram_mib = parts[1].parse::<u64>().ok().unwrap_or(0);
        let compute_capability = parts
            .get(2)
            .filter(|s| !s.is_empty() && **s != "[N/A]")
            .map(|s| format!("sm_{}", s.replace('.', "")));
        gpus.push(Accelerator {
            name,
            vendor: AcceleratorVendor::Nvidia,
            vram_bytes: vram_mib * (1 << 20),
            unified_memory_bytes: 0,
            compute_capability,
            fp16_tflops: None,
            memory_bandwidth_gbps: None,
        });
    }
    gpus
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probe_never_panics_and_is_plausible() {
        let p = probe();
        assert_eq!(p.profile.os, super::super::os_name());
        assert!(p.profile.host.total_memory_bytes > 0);
        assert!(p.profile.host.physical_cores >= 1);
        assert!(p.profile.host.logical_cores >= p.profile.host.physical_cores);
        assert!(
            p.profile.host.available_memory_bytes <= p.profile.host.total_memory_bytes,
            "available 不应大于 total"
        );
    }

    #[test]
    fn fallback_profile_is_conservative() {
        let p = HardwareProbe::fallback("test");
        assert_eq!(p.profile.host.total_memory_bytes, 8 << 30);
        assert_eq!(p.profile.host.physical_cores, 4);
        assert!(p.profile.accelerators.is_empty());
        assert_eq!(p.warnings.len(), 1);
        assert!(p.warnings[0].contains("test"));
    }

    #[test]
    fn nvidia_probe_does_not_panic_without_tool() {
        // 本机大概率没有 nvidia-smi；无论有无都不应 panic
        let mut w = Vec::new();
        let gpus = nvidia_gpus(&mut w);
        for g in &gpus {
            assert_eq!(g.vendor, AcceleratorVendor::Nvidia);
            assert!(g.vram_bytes > 0);
        }
    }
}
