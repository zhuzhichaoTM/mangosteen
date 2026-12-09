//! # Mangosteen Platform
//!
//! **平台实现层**（依赖图最底层，无自家 crate 依赖）。
//! 所有 `#[cfg]` 分支、所有 OS 系统调用、所有硬件探测命令都收敛在这个 crate 里。
//!
//! ## 铁律
//!
//! 上层（core / gateway / engine / provider / orchestration / cli）通过本 crate
//! 的公共 API 取用平台能力，上层不写任何 `cfg` 分支。OS 差异以 `#[cfg]` 分支
//! **内联在各功能文件内**（一个功能一份文件，打开即可看到全貌），不按操作系统
//! 拆目录。本 crate 自身**不得依赖任何 mangosteen 自家 crate**
//! （它是依赖图唯一最底层）。
//! `cargo test -p mangosteen-platform` 与 `crates/cli/tests/layering.rs`
//! 会检查这条约束。
//!
//! ## 模块地图
//!
//! | 模块 | 职责 |
//! |------|------|
//! | [`error`] | `MnError` / `MnResult` 统一错误契约（自 base 下沉，platform 自身需要） |
//! | [`time`] / [`privacy`] / [`identity`] | 时间/脱敏/产品常量（纯函数，platform 自身需要） |
//! | [`fs`] | 原子写、权限收紧、路径归约（OS 触点实现） |
//! | [`paths`] | 配置目录/模型目录/缓存目录解析（OS 触点实现） |
//! | [`docconv`] | 富文档转换命令选择（OS 触点实现） |
//! | [`hardware`] / [`hardware_profile`] | CPU / 内存 / GPU 采集 |
//! | [`process`] | 子进程拉起、健康探测、优雅终止 |
//! | [`curl`] | curl 命令行统一参数（禁重定向防 Bearer 头泄露） |
//! | [`resmon`] | 实时资源采样 |
//! | [`remote`] | SSH/远端执行底座 |
//! | [`ssh`] | SSH 客户端适配 |

pub use error::{MnError, MnResult};
pub use extract::{extract, ExtractedText};
pub use guard::AccessGuard;
pub use json_store::JsonStore;
pub use webfetch::{fetch, FetchOptions, FetchedPage};

pub mod curl;
pub mod docconv;
pub mod error;
pub mod extract;
pub mod fs;
pub mod guard;
pub mod hardware;
pub mod hardware_profile;
pub mod identity;
pub mod json_store;
pub mod paths;
pub mod privacy;
pub mod process;
pub mod remote;
pub mod resmon;
pub mod ssh;
pub mod terminal;
pub mod time;
pub mod transport;
pub mod webfetch;

// 平台标识常量：仅用于日志/诊断与可执行文件定位，不参与业务决策。
// 平台差异以 cfg! 分支内联在本文件，编译期只展开当前 target 分支。

/// 当前平台标识。用于日志与诊断输出，不参与业务决策。
pub const fn os_name() -> &'static str {
    if cfg!(target_os = "macos") {
        "macos"
    } else if cfg!(target_os = "windows") {
        "windows"
    } else if cfg!(target_os = "linux") {
        "linux"
    } else {
        "unknown"
    }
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

/// 本平台 llama-server 可执行文件名。Windows 需要 `.exe` 后缀。
pub const fn engine_binary_name() -> &'static str {
    if cfg!(target_os = "windows") {
        "llama-server.exe"
    } else {
        "llama-server"
    }
}

/// 本平台 `llama-quantize` 可执行文件名。
///
/// 与 `llama-server` 同目录发布（llama.cpp 的 release 包一起给），
/// 所以量化工具的定位复用同一套搜索目录。
pub const fn quantizer_binary_name() -> &'static str {
    if cfg!(target_os = "windows") {
        "llama-quantize.exe"
    } else {
        "llama-quantize"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn os_and_arch_are_known() {
        assert_ne!(os_name(), "unknown");
        assert_ne!(arch_name(), "unknown");
        assert!(
            ["macos", "windows", "linux"].contains(&os_name()),
            "unexpected os {}",
            os_name()
        );
    }

    #[test]
    fn engine_binary_suffix_matches_platform() {
        if cfg!(target_os = "windows") {
            assert!(engine_binary_name().ends_with(".exe"));
        } else {
            assert!(!engine_binary_name().ends_with(".exe"));
        }
    }
}
