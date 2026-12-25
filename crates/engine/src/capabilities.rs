//! 引擎能力表门面（engine 侧统一入口）。
//!
//! ## 依赖约束（为何不是"完全下沉"）
//!
//! 军规五：`provider` 与 `engine` 平级独立、互不依赖；而 provider 的
//! `orchestrator.rs` 也需读取 `supports_tls` / `supports_model_path`。
//! `InferenceEngine` 枚举及其能力表由 core 定义，是 provider / engine /
//! orchestration 的**共同下层真相源**。因此本模块不重复定义类型，而是
//! re-export core 的真相源并提供转发函数，让 engine / orchestration /
//! gateway 从 engine 侧一致地获取引擎能力，避免两套 `EngineCapabilities`
//! 类型导致未来类型混淆。
//!
//! 这是执行计划 T9 在"provider 不依赖 engine"硬约束下的落地调整：
//! 能力表真相源仍在 core，engine 提供门面 API。

use mangosteen_core::config::InferenceEngine;

pub use mangosteen_core::config::{ApiKeyMode, EngineCapabilities};

/// 确保引擎自述已安装进 catalog（幂等）。
/// 任何从 engine 门面查询元数据的路径都先走这里，保证拿到引擎自述而非兼容引导值。
#[inline]
fn ensure_catalog() {
    crate::descriptors::install_catalog();
}

/// 引擎能力表（查引擎自述 catalog）。
pub fn engine_capabilities(engine: InferenceEngine) -> EngineCapabilities {
    ensure_catalog();
    engine.capabilities()
}

/// 该引擎推荐的模型格式（查引擎自述 catalog）。
pub fn recommended_format(engine: InferenceEngine) -> &'static str {
    ensure_catalog();
    engine.recommended_format()
}

/// 可执行文件名（查引擎自述 catalog）。
pub fn binary_name(engine: InferenceEngine) -> &'static str {
    ensure_catalog();
    engine.binary_name()
}
