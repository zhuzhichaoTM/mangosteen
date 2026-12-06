//! Anthropic 兼容协议数据结构。
//!
//! 归属：**API 网关层 · 统一协议适配层**。
//!
//! ## 设计目标
//!
//! 支持 Anthropic Claude API 的客户端接入 Mangosteen 网关，与 OpenAI 接口并存。
//! 网关会自动将 Anthropic 请求转换为 OpenAI 格式，转发给后端（llama.cpp），
//! 再将响应转换回 Anthropic 格式返回。
//!
//! ## 覆盖范围
//!
//! | 端点 | 结构 |
//! |------|------|
//! | `POST /v1/messages` | [`MessagesRequest`] / [`MessagesResponse`] |
//!
//! 流式响应（SSE）的 chunk 结构见 [`MessageStreamEvent`]。

use serde::{Deserialize, Serialize};

/// Anthropic 消息角色。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AnthropicRole {
    /// 用户
    User,
    /// 助手
    Assistant,
}

impl AnthropicRole {
    pub fn as_str(self) -> &'static str {
        match self {
            AnthropicRole::User => "user",
            AnthropicRole::Assistant => "assistant",
        }
    }
}

/// Anthropic 消息内容块类型。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum ContentBlock {
    /// 文本块
    #[serde(rename = "text")]
    Text { text: String },
    /// 工具使用块（简化实现，不支持工具调用）
    #[serde(rename = "tool_use")]
    ToolUse {
        id: String,
        name: String,
        input: serde_json::Value,
    },
    /// 工具结果块。content 可为字符串或块数组（text/image）；
    /// is_error 标记工具执行失败。
    #[serde(rename = "tool_result")]
    ToolResult {
        tool_use_id: String,
        content: serde_json::Value,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        is_error: Option<bool>,
    },
}

/// Anthropic 消息。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AnthropicMessage {
    /// 角色
    pub role: AnthropicRole,
    /// 内容（字符串或内容块数组）
    pub content: serde_json::Value, // 支持字符串或 ContentBlock 数组
}

/// Anthropic 消息请求。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MessagesRequest {
    /// 模型 ID
    pub model: String,
    /// 消息列表
    pub messages: Vec<AnthropicMessage>,
    /// 系统提示（独立字段，不在 messages 中）。
    ///
    /// Anthropic 协议允许字符串**或**内容块数组（`[{type:"text",text:"..."}]`），
    /// 故用 `serde_json::Value` 承载，转换时由 `system_text` 归一化。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system: Option<serde_json::Value>,
    /// 最大生成 token 数
    pub max_tokens: u32,
    /// 是否流式返回
    #[serde(default)]
    pub stream: bool,
    /// 采样参数
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f32>,
    /// 核采样
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub top_p: Option<f32>,
    /// 停止序列
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_sequences: Option<Vec<String>>,
    /// 元数据（保留字段）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<serde_json::Value>,
    /// 保留的额外字段
    #[serde(flatten, default)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

/// Anthropic 消息响应。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MessagesResponse {
    /// 消息 ID
    pub id: String,
    /// 固定为 "message"
    #[serde(rename = "type")]
    pub kind: String,
    /// 角色（固定为 assistant）
    pub role: String,
    /// 内容块数组
    pub content: Vec<ContentBlock>,
    /// 模型 ID
    pub model: String,
    /// 停止原因
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_reason: Option<String>,
    /// token 用量
    pub usage: Usage,
}

/// token 用量统计。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Usage {
    /// 输入 token 数
    pub input_tokens: u32,
    /// 输出 token 数
    pub output_tokens: u32,
}

/// Anthropic 流式事件类型。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum MessageStreamEvent {
    /// 消息开始
    #[serde(rename = "message_start")]
    MessageStart { message: MessagesResponse },
    /// 内容块开始
    #[serde(rename = "content_block_start")]
    ContentBlockStart {
        index: u32,
        content_block: ContentBlock,
    },
    /// 内容块增量
    #[serde(rename = "content_block_delta")]
    ContentBlockDelta { index: u32, delta: Delta },
    /// 内容块结束
    #[serde(rename = "content_block_stop")]
    ContentBlockStop { index: u32 },
    /// 消息增量
    #[serde(rename = "message_delta")]
    MessageDelta { delta: MessageDelta, usage: Usage },
    /// 消息结束
    #[serde(rename = "message_stop")]
    MessageStop,
    /// 错误事件
    #[serde(rename = "error")]
    Error { error: AnthropicError },
    /// ping 事件
    #[serde(rename = "ping")]
    Ping,
}

/// 内容块增量。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum Delta {
    /// 文本增量
    #[serde(rename = "text_delta")]
    TextDelta { text: String },
    /// 输入 JSON 增量（工具调用）
    #[serde(rename = "input_json_delta")]
    InputJsonDelta { partial_json: String },
}

/// 消息增量。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MessageDelta {
    /// 停止原因
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_reason: Option<String>,
    /// 停止序列
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_sequence: Option<String>,
}

/// Anthropic 错误响应。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AnthropicError {
    /// 错误类型
    #[serde(rename = "type")]
    pub kind: String,
    /// 错误消息
    pub message: String,
}

/// Anthropic 错误响应体。
///
/// 顶层 `type` 固定为 `"error"`——Anthropic 客户端（含 Claude Code）
/// 依赖它识别错误信封，缺失会导致错误被当成正常响应解析。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AnthropicErrorResponse {
    /// 固定为 `"error"`
    #[serde(rename = "type")]
    pub kind: String,
    /// 错误详情
    pub error: AnthropicError,
}

impl AnthropicErrorResponse {
    /// 由内部错误构造。
    pub fn from_mn(e: &mangosteen_core::MnError) -> Self {
        let kind = match e {
            mangosteen_core::MnError::BadRequest { .. } => "invalid_request_error",
            mangosteen_core::MnError::ModelNotFound { .. } => "not_found_error",
            mangosteen_core::MnError::AccessDenied { .. } => "permission_error",
            _ => "api_error",
        };
        Self {
            kind: "error".to_string(),
            error: AnthropicError {
                kind: kind.to_string(),
                message: e.to_string(),
            },
        }
    }

    /// 构造请求参数错误。
    pub fn bad_request(message: impl Into<String>) -> Self {
        Self {
            kind: "error".to_string(),
            error: AnthropicError {
                kind: "invalid_request_error".to_string(),
                message: message.into(),
            },
        }
    }
}

/// 检测上游推理服务的错误响应体是否表示「上下文窗口溢出」。
///
/// 当 prompt 超出模型上下文窗口时，llama.cpp / vLLM 等推理服务会返回
/// 包含特定关键字的错误消息。Claude Code 等客户端需要收到 HTTP 400 +
/// `invalid_request_error` 才能触发自动压缩（auto-compaction），
/// 而非当作服务端临时故障去重试。
///
/// 覆盖的关键字模式（大小写不敏感）：
/// - `"context window"` — llama.cpp 标准错误
/// - `"prompt is too long"` — Anthropic 原生错误
/// - `"leaves no room"` — llama.cpp 变体
/// - `"never truncated"` — llama.cpp 变体
/// - `"exceeds the context"` — 通用表述
/// - `"maximum context length"` — vLLM / OpenAI 兼容表述
/// - `"context_length_exceeded"` — OpenAI API 错误码
pub fn is_context_overflow_error(body: &str) -> bool {
    let lower = body.to_lowercase();
    const PATTERNS: &[&str] = &[
        "context window",
        "prompt is too long",
        "leaves no room",
        "never truncated",
        "exceeds the context",
        "maximum context length",
        "context_length_exceeded",
        "too many tokens",
    ];
    PATTERNS.iter().any(|p| lower.contains(p))
}

impl MessagesRequest {
    /// 校验请求。
    pub fn validate(&self) -> Result<(), (&'static str, String)> {
        if self.model.trim().is_empty() {
            return Err(("model", "不能为空".to_string()));
        }
        if self.messages.is_empty() {
            return Err(("messages", "至少需要一条消息".to_string()));
        }
        if self.max_tokens == 0 {
            return Err(("max_tokens", "不能为 0".to_string()));
        }
        Ok(())
    }
}

#[cfg(test)]
mod overflow_tests {
    use super::*;

    /// 用户实际遇到的上游错误必须被识别为上下文溢出。
    #[test]
    fn detects_real_upstream_overflow_message() {
        let body = "request exceeds the context window: prompt (65842 tokens) \
leaves no room to answer in the context (65536); requests are never truncated.";
        assert!(is_context_overflow_error(body));
    }

    /// llama.cpp / vLLM / Anthropic 原生表述都要覆盖。
    #[test]
    fn detects_known_overflow_variants() {
        assert!(is_context_overflow_error(
            "prompt is too long: 65842 tokens > 65536"
        ));
        assert!(is_context_overflow_error(
            "This model's maximum context length is 65536 tokens"
        ));
        assert!(is_context_overflow_error(
            r#"{"error":{"code":"context_length_exceeded"}}"#
        ));
        assert!(is_context_overflow_error("too many tokens in request"));
        // 大小写不敏感
        assert!(is_context_overflow_error("CONTEXT WINDOW exceeded"));
    }

    /// 普通错误不能误判为溢出——否则真故障会被伪装成 400。
    #[test]
    fn ignores_unrelated_errors() {
        assert!(!is_context_overflow_error("connection refused"));
        assert!(!is_context_overflow_error("model not found"));
        assert!(!is_context_overflow_error(""));
        assert!(!is_context_overflow_error("rate limit exceeded"));
    }

    /// 溢出错误必须映射为 Anthropic 的 invalid_request_error。
    #[test]
    fn overflow_maps_to_invalid_request_error() {
        let err = AnthropicErrorResponse::bad_request("prompt is too long");
        assert_eq!(err.kind, "error");
        assert_eq!(err.error.kind, "invalid_request_error");
    }
}
