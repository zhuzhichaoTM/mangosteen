//! windows 平台差异实现集合。
//!
//! 交叉编译时由 `src/os/mod.rs` 的 #[cfg(target_os)] 选择，
//! 只编译目标平台目录，其他平台代码不进发布件。

pub(crate) mod docconv;
pub(crate) mod fs;
pub(crate) mod hardware;
pub(crate) mod paths;
pub(crate) mod process;
pub(crate) mod resmon;
pub(crate) mod ssh;

/// 当前平台标识（编译期常量，仅用于日志与诊断）。
pub const fn os_name() -> &'static str {
    "windows"
}

/// 当前 CPU 架构标识。
pub const fn arch_name() -> &'static str {
    if cfg!(target_arch = "aarch64") {
        "aarch64"
    } else if cfg!(target_arch = "x86_64") {
        "x86_64"
    } else {
        "unknown"
    }
}

/// 本平台 llama-server 可执行文件名（Windows 需 `.exe` 后缀）。
pub const fn engine_binary_name() -> &'static str {
    "llama-server.exe"
}

/// 本平台 llama-quantize 可执行文件名。
pub const fn quantizer_binary_name() -> &'static str {
    "llama-quantize.exe"
}
