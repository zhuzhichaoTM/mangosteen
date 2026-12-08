//! 兼容 re-export：文件系统工具已下沉至 `mangosteen_base::fs`
//! （2026-12-07 core/base 语义归位——原子写/权限/路径归约是纯基础能力，
//! base 是依赖图最底层，platform 也从 base 取用）。
//!
//! 上层 `mangosteen_platform::fs::*` 路径保持稳定，无需改动。

pub use mangosteen_base::fs::*;
