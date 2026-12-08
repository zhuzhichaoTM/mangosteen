//! 产品身份常量。用于 CLI banner、HTTP `Server` 头、配置目录名。
//!
//! 归属：**基础能力层**（与业务无关的产品标识，供所有层共享）。

/// 产品名
pub const PRODUCT_NAME: &str = "Mangosteen";
/// 产品中文名
pub const PRODUCT_NAME_CN: &str = "山竹";
/// 语义化版本（与 workspace 版本一致，各 crate 均继承 workspace version）
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// OpenAI 兼容协议标识
pub const OPENAI_COMPATIBILITY: &str = "OpenAI/v1";
/// 配置目录名（xdg / Library / AppData 之下）
pub const CONFIG_DIR: &str = "mangosteen";
/// 环境变量前缀
pub const ENV_PREFIX: &str = "MANGOSTEEN";
