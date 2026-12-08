//! # Mangosteen Cloud
//!
//! **算力执行层 · 分支 B：云端算力链路**。
//!
//! ```text
//! 网关层·调度决策器
//!      │  需要云端算力
//!      ▼
//! ┌──────────────────────────────────────────────┐
//! │ NodeSelector（core::policy）                  │  打分排序
//! └──────────────────────────────────────────────┘
//!      │  最优候选
//!      ▼
//! ┌──────────────────────────────────────────────┐
//! │ CloudOrchestrator                             │  统一 CRUD
//! │  · 驱动注册表（配置驱动动态加载）              │
//! │  · 实例生命周期（create→start→ready）          │
//! │  · 失败清理与重试                              │
//! └──────────────────────────────────────────────┘
//!      │
//!      ├── registry::BUILTIN_PROVIDER_REGISTRATIONS（静态清单 → 按 driver 名选择）
//!      │    ├── compshare（UCloud RPC + SHA1 专用驱动）
//!      │    └── REST_REGISTRATION（配置 profile 通用兜底）
//!      └── net::TunnelManager（SSH 端口映射）
//! ```
//!
//! ## 多云抽象的核心承诺
//!
//! 上层只调用 [`CloudOrchestrator`] 的方法，拿 [`Instance`] 结构；
//! 新增服务商只需实现 `ProviderDriver`、导出 `pub static REGISTRATION`、
//! 在 [`registry`] 的静态清单加一行，**不改动注册表构建逻辑与网关 /
//! 编排器 / CLI 任何代码**（与引擎静态注册同构）。
//!
//! [`Instance`]: mangosteen_core::cloud::Instance

pub mod compshare;
pub mod drivers;
pub mod net;
pub mod orchestrator;
pub mod registry;

pub use compshare::CompshareDriver;
pub use net::TunnelManager;
pub use orchestrator::{CloudOrchestrator, OrchestratorConfig};
pub use registry::{
    build_registry, build_registry_with_registrations, ProviderBuildContext, ProviderRegistration,
    BUILTIN_PROVIDER_REGISTRATIONS, REST_REGISTRATION,
};
