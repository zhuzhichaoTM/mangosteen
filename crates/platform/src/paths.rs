//! 兼容 re-export：跨平台路径解析已下沉至 `mangosteen_base::paths`
//! （2026-12-07 core/base 语义归位——路径发现是纯基础能力）。
//!
//! 上层 `mangosteen_platform::paths::*` 路径保持稳定，无需改动。

pub use mangosteen_base::paths::*;
