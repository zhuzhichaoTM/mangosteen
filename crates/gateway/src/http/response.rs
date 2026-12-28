//! HTTP 响应值与序列化。
//!
//! 归属：**第二层 · API Server**。

use crate::openai::ErrorResponse;
use mangosteen_core::MnError;

use crate::protocol;

/// 响应。
#[derive(Debug, Clone)]
pub struct Response {
    pub status: u16,
    pub content_type: String,
    pub body: Vec<u8>,
    /// P1 额外响应头（2026-11-19）：503/429 时的 Retry-After（秒）。
    /// 空 = 不发送额外头（默认行为不变）。
    pub headers: Vec<(String, String)>,
}

impl Response {
    /// JSON 响应。
    pub fn json<T: serde::Serialize>(status: u16, value: &T) -> Self {
        let body = serde_json::to_vec(value).unwrap_or_else(|_| b"{}".to_vec());
        Self {
            status,
            content_type: "application/json".to_string(),
            body,
            headers: Vec::new(),
        }
    }

    /// 附加额外响应头（如生成合成内容显式标识）。
    pub fn with_headers(mut self, extra: Vec<(String, String)>) -> Self {
        self.headers.extend(extra);
        self
    }

    /// 纯文本。
    pub fn text(status: u16, body: impl Into<String>) -> Self {
        Self {
            status,
            content_type: "text/plain; charset=utf-8".to_string(),
            body: body.into().into_bytes(),
            headers: Vec::new(),
        }
    }

    /// 原样透传上游 JSON（状态码与错误体保持不变，代理原则）。
    pub fn raw_json(status: u16, body: String) -> Self {
        Self {
            status,
            content_type: "application/json".to_string(),
            body: body.into_bytes(),
            headers: Vec::new(),
        }
    }

    /// 错误响应。
    pub fn error(e: &MnError) -> Self {
        let (status, payload) = protocol::error_payload(e);
        Self::json(status, &payload)
    }

    /// 404。
    pub fn not_found(path: &str) -> Self {
        let payload = ErrorResponse::bad_request(format!("未知路由：{path}"), None);
        Self::json(404, &payload)
    }

    /// 序列化为 HTTP 报文。
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut head = format!(
            "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nServer: mangosteen/{}\r\nConnection: close\r\n",
            self.status,
            reason_phrase(self.status),
            self.content_type,
            self.body.len(),
            mangosteen_core::identity::VERSION
        );
        for (k, v) in &self.headers {
            head.push_str(&format!("{k}: {v}\r\n"));
        }
        // P1-3 安全响应头（2026-11-19）：webui 与控制台同源——统一加
        // CSP（default-src 'self'，禁内联/外链脚本）/ 禁 iframe 嵌套 /
        // 禁 MIME 嗅探。防本机恶意页面点击劫持与内容注入。
        // 修复（2026-11-19 实测）：若响应已自定义 CSP（登录页放宽
        // script-src 'unsafe-inline'），不追加全局严格版——两个 CSP
        // 并存时浏览器取交集，全局 'self' 会禁掉登录页内联 JS，
        // 导致「登录页显示但点登录无反应」。
        let has_csp = self
            .headers
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case("Content-Security-Policy"));
        if !has_csp {
            head.push_str("Content-Security-Policy: default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; connect-src 'self'\r\n");
        }
        head.push_str("X-Frame-Options: DENY\r\n");
        head.push_str("X-Content-Type-Options: nosniff\r\n");
        head.push_str("\r\n");
        let mut out = head.into_bytes();
        out.extend_from_slice(&self.body);
        out
    }
}

/// 状态码短语。
pub(crate) fn reason_phrase(code: u16) -> &'static str {
    match code {
        200 => "OK",
        201 => "Created",
        204 => "No Content",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        413 => "Payload Too Large",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        _ => "Unknown",
    }
}
