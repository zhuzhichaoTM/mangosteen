//! # Mangosteen Base
//!
//! **纯基础能力层**（2026-12-07 core/base 语义归位后）：与模型部署/推理
//! 业务**完全无关**的通用能力 + 最小 OS 原语。本 crate 是依赖图的
//! **最底层**——不依赖任何其它 mangosteen crate。
//!
//! | 模块 | 职责 |
//! |------|------|
//! | [`error`] | `MnError` / `MnResult` 统一错误契约（自 core 迁入） |
//! | [`time`] | 时间戳/格式化纯函数（自 core 迁入） |
//! | [`privacy`] | IP/SSH 端点/错误原文脱敏纯函数（自 core 迁入） |
//! | [`transport`] | 跨层 HTTP 请求/响应 DTO 与 trait（自 core 迁入） |
//! | [`gguf`] | GGUF 头部解析 + 量化格式词表 `Quantization`（自 core 迁入） |
//! | [`identity`] | 产品名/版本/配置目录名常量（自 core 迁入） |
//! | [`fs`] | 原子写、权限收紧、路径归约（自 platform 下沉；**base 唯一 OS 触点**） |
//! | [`paths`] | `ConfigPaths` + 跨平台配置/缓存目录解析（自 platform 下沉） |
//! | [`docconv`] | 富文档转换命令选择（自 platform 下沉，配合 [`extract`]） |
//! | [`json_store`] | 通用 JSON 单文件存储：原子写 + 私有权限 + 可选备份 |
//! | [`guard`] | 文件访问控制：白名单 + 符号链接逃逸防护 |
//! | [`extract`] | 文档文本提取：纯文本直读 + 富文档走系统工具 |
//! | [`webfetch`] | 网页抓取：URL → 正文纯文本（联网搜索的兜底路径） |
//!
//! ## 分层约束
//!
//! * 本 crate **禁止依赖** `mangosteen-core` / `mangosteen-platform` /
//!   `gateway` 等任何上层 crate（依赖方向自上而下，见军规五）；
//! * 平台差异（`cfg`）只允许出现在 [`fs`] / [`paths`] / [`docconv`]
//!   三个模块——它们是 base 承接自 platform 的 OS 触点；
//! * 业务领域类型（`Config` / `ModelSpec` / `DeploymentPlan` …）一律
//!   **不在** base：那是 `mangosteen-core` 的职责。

pub mod docconv;
pub mod error;
pub mod extract;
pub mod fs;
pub mod gguf;
pub mod guard;
pub mod identity;
pub mod json_store;
pub mod paths;
pub mod privacy;
pub mod time;
pub mod transport;
pub mod webfetch;

pub use error::{MnError, MnResult};
pub use extract::{extract, ExtractedText};
pub use guard::AccessGuard;
pub use json_store::JsonStore;
pub use webfetch::{fetch, FetchOptions, FetchedPage};
