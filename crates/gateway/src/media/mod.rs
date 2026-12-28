//! 平台化媒体生成（图像 / 视频）。
//!
//! ## 目标（军规二 / 网关唯一收口）
//!
//! `/v1/videos/*`、`/v1/images/*` 是**平台能力**，不绑定任何具体后端。
//! 网关 handler 只处理通用请求 / 响应与路由；后端差异（ComfyUI 的节点图、
//! 某云厂商的视频 API、其它 diffusion 服务）全部封装在各自的
//! [`provider::MediaProvider`] 实现内。
//!
//! ## 分层
//!
//! ```text
//! handler（通用协议） → registry（按 provider id 选实现）
//!                            │
//!                            ├─ comfyui（本地节点图 + /prompt /history /view）
//!                            └─ <future>（云视频 API / 其它 diffusion 后端）
//!                       ↑
//!                  job_store（不透明 job_id → provider + model + 外部 id）
//! ```
//!
//! ## 为什么需要 job_store
//!
//! `POST /generations` 提交时已知 model（决定用哪个 provider / 哪个后端端口），
//! 但 `GET /v1/videos/{id}` 只有 job_id。旧实现用 `backend_for_model(None)`
//! 猜第一个后端——多模型 / 多 provider 时会串台。现在提交时把
//! `provider + model_id + 上游地址` 登记进 job_store，查询 / 下载按 id 精确还原。
//!
//! ## 新增媒体后端
//!
//! 新建 `providers/<name>.rs` 实现 `MediaProvider`，在 `registry.rs` 的静态清单
//! 加一行；引擎 descriptor 的 `media_provider` 指向它。网关 handler / 路由零改动。

pub mod comfyui_workflow;
pub mod job_store;
pub mod model;
pub mod provider;
pub mod providers;

pub use model::{GenerationRequest, JobStatus, MediaAsset, MediaJob, Modality, SubmitResult};
pub use provider::{provider_for, AudioEndpoint, MediaProvider, ProviderContext};

/// 已注册 provider id 列表（供错误提示，不暴露具体后端给上层业务）。
pub fn registered_provider_ids() -> Vec<&'static str> {
    providers::BUILTIN_MEDIA_PROVIDERS
        .iter()
        .map(|r| r.id)
        .collect()
}

/// 未知 provider 的统一错误（三段式：现象 / 上下文 / 建议）。
pub fn unknown_provider_error(id: &str) -> mangosteen_core::MnError {
    mangosteen_core::MnError::bad_request(format!(
        "媒体 provider `{id}` 不存在。已注册：{}。请在配置 media.provider 中选用已注册 provider，或实现并注册新 provider",
        registered_provider_ids().join(" / ")
    ))
}
