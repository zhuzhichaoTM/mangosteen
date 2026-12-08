//! # Mangosteen Core
//!
//! Mangosteen（山竹）**业务基础逻辑层**（2026-12-07 core/base 语义归位后）。
//!
//! 依赖方向（自上而下）：`platform → base → core → engine/provider →
//! orchestration → gateway → cli`。core 依赖 `mangosteen-base`（纯基础
//! 能力）与 `mangosteen-platform`（平台采集），承载模型部署/推理/集成
//! 的业务领域模型与台账：
//!
//! ```text
//! 用户交互层 (mangosteen-cli)
//!        │
//! API 网关层 (mangosteen-gateway) ── 资源评估引擎 / 调度决策器 / 统一协议适配层
//!        │
//! 算力执行层 (mangosteen-engine | mangosteen-provider)
//!        │
//! 业务基础逻辑层 (mangosteen-core)   ← 本 crate
//!        │
//! 纯基础能力层 (mangosteen-base) + 平台适配层 (mangosteen-platform)
//! ```
//!
//! ## 分层约束
//!
//! 本 crate **禁止**引入 `std::process` 的平台分支、`libc` / `windows-sys` 等
//! 平台专属依赖。所有 OS 差异必须收敛到 `mangosteen-base`（fs/paths/docconv）
//! 与 `mangosteen-platform`（硬件/进程/SSH/资源监控）。
//!
//! ## 模块地图
//!
//! | 模块 | 归属 | 职责 |
//! |------|------|------|
//! | [`model`] | 网关层 / 基础台账 | GGUF 模型规格、模型台账条目 |
//! | [`hardware`] | 网关层·资源评估引擎 | 硬件画像数据结构（定义在 platform，此处 re-export） |
//! | [`estimate`] | 网关层·资源评估引擎 | 显存/内存/算力需求计算与可行性判定 |
//! | [`plan`] | 网关层·调度决策器 | 部署方案（本地参数 / 云端参数） |
//! | [`cloud`] | 算力执行层·多云统一适配层 | 算力实例统一抽象、驱动接口 |
//! | [`policy`] | 算力执行层·后端节点选择器 | 多维加权打分与排序 |
//! | [`config`] | 业务基础·配置管理 | 配置驱动模型（服务商/策略/硬件/存储） |
//! | [`config_store`] | 业务基础·配置持久化 | `ConfigStore`（发现/加载/写入业务 `Config`） |
//! | [`net`] | 算力执行层·云端网络工具集 | 端口映射、隧道、存储映射描述 |
//! | [`state`] | 业务基础·部署台账 | 部署台账持久化（自 base 迁入） |
//! | [`models`] | 业务基础·模型台账 | 模型台账：登记/哈希/删除/版本（自 base 迁入） |
//! | [`quantize`] | 业务基础·模型量化 | 可选量化工具能力（自 base 迁入） |
//! | [`remote_model_download`] | 业务基础·远端模型下载 | 远端节点模型下载执行：格式识别 + 候选 URL 测速择优 + 续传/校验（自 engine 迁入） |
//! | [`source`] | 业务基础·模型源解析 | 模型源（ModelScope/HF/私有）领域模型 |
//! | [`template`] | 业务基础·模型部署模板 | 预置模型模板 |
//!
//! ## 跨层共享的基础词表（re-export 自 base）
//!
//! `MnError` / `time` / `privacy` / `transport` / `gguf` / `identity`
//! 的定义在 `mangosteen-base`，此处 re-export 保持
//! `mangosteen_core::MnError` 等既有路径稳定，上层无需改动。

pub mod cloud;
pub mod config;
pub mod config_store;
pub mod download;
pub mod estimate;
pub mod hardware;
pub mod model;
pub mod models;
pub mod net;
pub mod plan;
pub mod policy;
pub mod quantize;
pub mod remote_model_download;
pub mod source;
pub mod state;
pub mod template;

// ---- 基础词表 re-export（定义在 mangosteen-base）----
pub use mangosteen_base::error;
pub use mangosteen_base::gguf;
pub use mangosteen_base::identity;
pub use mangosteen_base::privacy;
pub use mangosteen_base::time;
pub use mangosteen_base::transport;
pub use mangosteen_base::{MnError, MnResult};

// ---- base 模块的常用根导出（保持原 `mangosteen_base::X` 用法的可达性）----
pub use download::{download_model, DownloadOptions, Downloaded};
pub use models::ModelStore;
pub use quantize::{QuantType, QuantizeRequest, QuantizerProbe};
pub use remote_model_download::{
    download_model_node, download_model_node_inner, DownloadCandidate, ModelFileKind,
    RemoteModelDownloadRequest, RemoteModelDownloader,
};
pub use state::StateStore;

/// 统一 HTTP 服务默认端口。本地与云端实例的对外入口均由网关接管。
///
/// 刻意**避开 11434**：那是 Ollama 守护进程的固定端口，网关若占用它，
/// 会与 Ollama 引擎（`OllamaEngine::DEFAULT_PORT`）直接抢端口——
/// 表现为「Ollama 已启动但网关绑不上」或反过来。
/// 选 11516 是相对冷门的端口，与本地引擎区间 11435-11999 有重叠但
/// 分配器会 `is_port_bindable` 探测并跳过，不会真撞。
pub const DEFAULT_GATEWAY_PORT: u16 = 11_516;

/// 分页查询的默认与上限条数。
pub const DEFAULT_PAGE_LIMIT: usize = 100;
pub const MAX_PAGE_LIMIT: usize = 1000;
