//! 传输抽象的兼容出口。
//!
//! 历史上本模块独立实现了 `CurlTransport`（body 走 stdin 防签名泄露），
//! 后与 `crate::drivers::curl::CurlTransport` 合并。现统一 re-export
//! 驱动层实现，调用方无需感知差异。
//!
//! **优云专用实例**请使用 [`crate::drivers::curl::CurlTransport::with_body_via_stdin`]
//! 构造（body 走 stdin），避免 `Signature` 等敏感参数进入进程参数列表。

pub use crate::drivers::curl::CurlTransport;
pub use crate::drivers::transport::{HttpRequest, HttpResponse, MockTransport, Transport};
