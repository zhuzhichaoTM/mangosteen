//! Windows 硬件画像采集实现（PowerShell / WMI）。

use std::process::Command;

use crate::hardware_profile::Accelerator;

/// 返回 `(型号, 物理核, 逻辑核)`。
pub fn cpu_info(warnings: &mut Vec<String>) -> (String, u32, u32) {
    let logical = std::thread::available_parallelism()
        .map(|n| n.get() as u32)
        .unwrap_or(1);
    let model = env_or(
        Command::new("powershell")
            .args([
                "-NoProfile",
                "-Command",
                "(Get-CimInstance Win32_Processor).Name",
            ])
            .output(),
        "CPU 型号",
        warnings,
    )
    .unwrap_or_else(|| "unknown".to_string());
    let physical = env_or(
        Command::new("powershell")
            .args([
                "-NoProfile",
                "-Command",
                "(Get-CimInstance Win32_Processor | Measure-Object -Property NumberOfCores -Sum).Sum",
            ])
            .output(),
        "物理核数",
        warnings,
    )
    .and_then(|s| s.trim().parse::<u32>().ok())
    .unwrap_or(logical);
    (model, physical.max(1), logical)
}

/// 返回 `(总内存, 可用内存)` 字节数。
pub fn memory_info(warnings: &mut Vec<String>) -> (u64, u64) {
    match windows_memory() {
        Some((t, a)) => (t, a),
        None => {
            warnings.push("无法读取 Windows 内存信息，按 8GiB 估算".into());
            (8 << 30, 4 << 30)
        }
    }
}

/// Windows 无平台专属 GPU 命令（nvidia-smi 已在公共层采集）。
pub fn platform_gpus(_total_mem: u64, _warnings: &mut Vec<String>) -> Vec<Accelerator> {
    Vec::new()
}

fn windows_memory() -> Option<(u64, u64)> {
    // 用 PowerShell 读，避免引入额外 winapi 调用签名维护成本
    let script = r#"
$os = Get-CimInstance Win32_OperatingSystem
$total = [uint64]$os.TotalVisibleMemorySize * 1024
$free  = [uint64]$os.FreePhysicalMemory * 1024
"$total,$free"
"#;
    let out = Command::new("powershell")
        .args(["-NoProfile", "-Command", script])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let parts: Vec<&str> = text.trim().split(',').map(|s| s.trim()).collect();
    if parts.len() != 2 {
        return None;
    }
    let total = parts[0].parse::<u64>().ok()?;
    let free = parts[1].parse::<u64>().ok()?;
    Some((total, free))
}

/// 从命令输出中取首行；失败时记录告警。
fn env_or(
    result: std::io::Result<std::process::Output>,
    what: &str,
    warnings: &mut Vec<String>,
) -> Option<String> {
    match result {
        Ok(o) if o.status.success() => {
            let s = String::from_utf8_lossy(&o.stdout).trim().to_string();
            if s.is_empty() {
                warnings.push(format!("未能读取{what}（输出为空）"));
                None
            } else {
                Some(s)
            }
        }
        Ok(_) => {
            warnings.push(format!("读取{what}的命令返回非零退出码"));
            None
        }
        Err(e) => {
            warnings.push(format!("读取{what}失败：{e}"));
            None
        }
    }
}
