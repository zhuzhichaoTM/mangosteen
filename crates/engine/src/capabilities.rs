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

/// 当前引擎二进制不支持的 GPU 型号（选卡阶段硬过滤）。
///
/// vLLM 0.31.0 随 `torch==2.13.0+cu130` 分发，wheel 仅编译 CC>=7.5 内核；
/// Volta(V100/V100S, CC 7.0) 与 Pascal(P40/P100, CC 6.x) 启动即报
/// `CUDA error: no kernel image is available for execution on the device`
/// （2026-12-26 V100S 32G 真机实测）。在选卡阶段排除，避免创建实例后卡在健康检查。
pub fn unsupported_gpu_models(engine: InferenceEngine) -> &'static [&'static str] {
    match engine {
        InferenceEngine::Vllm => &["V100", "V100S", "P40", "P100", "K80"],
        _ => &[],
    }
}

/// 按模板 `engine:` 字段（如 `Some("vllm")`）解析引擎不支持的 GPU 型号黑名单；
/// `None` 表示由全局配置决定，此时不做引擎级排除。
pub fn unsupported_gpu_models_by_name(engine_name: Option<&str>) -> Vec<String> {
    engine_name
        .and_then(crate::plugin::plugin_for_name)
        .map(|p| {
            unsupported_gpu_models(p.engine())
                .iter()
                .map(|s| (*s).to_string())
                .collect()
        })
        .unwrap_or_default()
}

/// 可执行文件名（查引擎自述 catalog）。
pub fn binary_name(engine: InferenceEngine) -> &'static str {
    ensure_catalog();
    engine.binary_name()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vllm_excludes_volta_and_pascal_but_keeps_turing_and_newer() {
        let blocked = unsupported_gpu_models(InferenceEngine::Vllm);
        assert!(blocked.contains(&"V100S"));
        assert!(blocked.contains(&"V100"));
        assert!(!blocked.contains(&"RTX 4090"));
        assert!(unsupported_gpu_models(InferenceEngine::LlamaCpp).is_empty());
        let by_name = unsupported_gpu_models_by_name(Some("vllm"));
        assert!(by_name.iter().any(|s| s == "V100S"));
        assert!(unsupported_gpu_models_by_name(Some("llama_cpp")).is_empty());
        assert!(unsupported_gpu_models_by_name(None).is_empty());
    }
}
