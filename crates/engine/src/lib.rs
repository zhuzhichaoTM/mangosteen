//! # Mangosteen Local
//!
//! **资产与执行层 · 模块 3：加载执行**（对应基线五层架构的第四层）。
//!
//! ```text
//! 网关调度指令（节点配置 + 模型路径）
//!      │
//!      ▼
//! ┌────────────────────────────────────────────┐
//! │ 引擎插件注册表  plugin.rs                    │
//! │  · EnginePlugin trait：统一部署 API          │
//! │    （TLS 协商 / 健康检查 URL / 预下载目录 /  │
//! │      启动参数适配 / 启动前检查 / 启停探活）   │
//! │  · EngineRegistry：引擎标识 → 插件           │
//! │  · 静态注册：各插件导出 REGISTRATION，       │
//! │    框架按推理名称选取，不认识具体类型        │
//! ├────────────────────────────────────────────┤
//! │ 节点级引擎生命周期  node.rs                  │
//! │  · install_engine(引擎下载)│
//! │  · start_node_engine / stop / 探活 / 诊断    │
//! │  （2026-12-07 自 provider::orchestrator 迁入）│
//! ├────────────────────────────────────────────┤
//! │ llama.cpp 插件   llama_cpp.rs                │
//! │  · qwen2.5-0.5b / qwen3.8-27b 等 GGUF 部署  │
//! │  · 二进制定位 / CLI 参数 / 远端进程管理      │
//! ├────────────────────────────────────────────┤
//! │ Strata 插件      strata.rs                   │
//! │  · qwen3.6-35b-a3b 等 MoE 三级存储推理       │
//! │  · --family/--model 启动 / --model-path 复用 │
//! └────────────────────────────────────────────┘
//!      │
//!      ▼  平台适配层（process / paths / fs）
//! ```
//!
//! ## 与架构的对应关系
//!
//! * 本 crate 只做「把 [`LocalPlan`] 变成运行中的推理服务」；
//! * 它**不决定**是否该用本地算力——那是编排核心层·节点选择的职责；
//! * 它**不暴露** HTTP 接口给上层——那是 API 网关层的职责；
//! * 引擎差异全部收敛在 [`plugin::EnginePlugin`]，**新增框架不改上层**。
//!
//! [`LocalPlan`]: mangosteen_core::plan::LocalPlan

pub mod capabilities;
pub mod descriptors;
pub use node::EngineInstallParams;
pub mod audio_service;
pub mod comfyui;
pub mod comfyui_bundle;
pub mod llama_cpp;
pub mod llama_cpp_plugin;
pub mod node;
pub mod plugin;
pub mod remote;
pub mod shared_model;
pub mod strata;
pub mod vllm;

pub use audio_service::AudioServiceEngine;
pub use capabilities::{
    binary_name, engine_capabilities, recommended_format, unsupported_gpu_models,
    unsupported_gpu_models_by_name, ApiKeyMode, EngineCapabilities,
};
pub use comfyui::ComfyUIEngine;
/// 把引擎自述元数据安装进 core catalog（进程级幂等）。
/// 上层在启动时调用一次即可；引擎门面函数内部也会自动调用，确保任何入口查询都拿到真相源。
pub use descriptors::install_catalog;
pub use llama_cpp::{llama_cpp_args, EngineStatus, EnsureLlamaParams, LlamaCppEngine};
pub use plugin::{
    builtin_plugin, builtin_plugin_by_name, plugin_for, plugin_for_name, EngineBuildContext,
    EngineDownloadParams, EnginePlugin, EngineRegistration, EngineRegistry, HttpsProbeParams,
    BUILTIN_REGISTRATIONS,
};
pub use shared_model::{
    probe_shared_model, repo_relative_path, shared_model_candidates, SharedAuxSpec, SharedModelHit,
    SharedModelProbeParams,
};
pub use strata::StrataEngine;
pub use vllm::VllmEngine;

// ============================================================ Ollama
// OllamaEngine 已删除（2026-11-23 用户裁决：暂时不需要）。
// InferenceEngine::Ollama 枚举保留（台账/配置兼容），插件注册表不再登记。

// `builtin_plugin` / `builtin_plugin_by_name` 由 `plugin.rs` 按静态注册清单
// 统一实现并 re-export；框架不再 `match` 具体引擎类型（军规十一）。
