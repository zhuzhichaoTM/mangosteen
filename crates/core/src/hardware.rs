//! 硬件画像数据结构。
//!
//! 归属：**业务基础逻辑层**（消费方：资源评估引擎、节点选择策略）。
//!
//! 2026-12-07 core/base 语义归位：结构定义随采集实现一并落在
//! `mangosteen-platform::hardware_profile`（platform 构建画像时直接
//! 填充结构体，若定义留在 core 会形成 platform→core 反向依赖）。
//! 此处 re-export 保持 `mangosteen_core::hardware::*` 路径稳定。

pub use mangosteen_platform::hardware_profile::{
    Accelerator, AcceleratorVendor, HardwareProfile, HostProfile,
};
