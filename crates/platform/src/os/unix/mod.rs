//! Unix 共享实现（macOS / Linux）。
//!
//! 仅在 `cfg(unix)` 下编译；按 `target_os` 选中的平台目录通过本模块复用
//! 无差异的 Unix 能力，避免 macOS/Linux 两份重复代码。

pub(crate) mod fs;
pub(crate) mod process;
pub(crate) mod ssh;
