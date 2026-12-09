//! 统一协议适配层。
//!
//! 归属：**API 网关层 · 统一协议适配层**（网关三大组件之一）。
//!
//! ## 职责
//!
//! 屏蔽「本地 llama.cpp」与「云端实例」的接口差异，向上输出两套统一接口：
//!
//! 1. **部署管理接口**：由网关门面 `Gateway` 提供（create/start/stop/destroy/status）；
//! 2. **OpenAI 兼容推理接口**：由本模块负责**请求规范化 + 上游转发**。
//!
//! ## 为什么转发而不是自己实现推理
//!
//! 网关不碰推理逻辑，只做协议转换与路由。这样：
//!
//! * 本地与云端走同一份转发代码，行为一致（**推理引擎唯一性**的延伸）；
//! * 上游升级 llama.cpp 时，网关无需改动；
//! * 网关不可用时，用户仍可直连后端排障。
//!
//! ## 请求规范化要点
//!
//! * `model = "auto"` → 替换为当前已部署的模型 ID（上层应用无需知道实际模型）；
//! * 采样参数缺失 → 不补默认值（交给 llama.cpp 用它自己的默认值，避免双重默认）；
//! * 未知字段 → 原样透传（OpenAI 兼容性的关键）。

use std::collections::BTreeMap;

use crate::openai::{
    ChatRequest, ChatResponse, CompletionRequest, EmbeddingRequest, ErrorResponse, ModelList,
    ModelObject, AUTO_MODEL_ID,
};
use mangosteen_core::{MnError, MnResult};

pub use mangosteen_orchestration::backend::BackendTarget;

/// 推理强度归一化：OpenAI 标准值 → llama.cpp 模板支持集。
///
/// Qwen3.8 系列模板（`--jinja`）的 reasoning_effort 只认
/// `xhigh` / `medium` / `low`；客户端按 OpenAI 标准传 `high` /
/// `minimal` 会触发上游 Jinja 500（Unexpected reasoning effort）。
pub fn normalize_reasoning_effort(e: &str) -> String {
    match e {
        "minimal" | "low" => "low".to_string(),
        "medium" => "medium".to_string(),
        // high / xhigh / 未知值 → 最高档：宁可多想，不会 500
        _ => "xhigh".to_string(),
    }
}

/// 规范化对话请求。
///
/// **只改 `model` 字段**，其余一律原样保留以维持 OpenAI 兼容性。
pub fn normalize_chat(mut req: ChatRequest, target: &BackendTarget) -> MnResult<ChatRequest> {
    // 先把 auto/空 model 收敛掉，再校验——否则空 model 会被 validate 直接拒绝，
    // 而「不写 model」在 Mangosteen 里是合法用法（等于 auto）。
    if req.model == AUTO_MODEL_ID || req.model.trim().is_empty() {
        req.model = target.model_id.clone();
    }
    // 推理强度归一化（high/minimal → xhigh/low），防上游 Jinja 500
    req.sampling.reasoning_effort = req
        .sampling
        .reasoning_effort
        .map(|e| normalize_reasoning_effort(&e));

    req.validate().map_err(|(param, reason)| {
        MnError::bad_request(format!("参数 `{param}` 非法：{reason}"))
    })?;

    Ok(req)
}

/// 规范化文本补全请求。
pub fn normalize_completion(
    mut req: CompletionRequest,
    target: &BackendTarget,
) -> MnResult<CompletionRequest> {
    if req.model == AUTO_MODEL_ID || req.model.trim().is_empty() {
        req.model = target.model_id.clone();
    }
    req.sampling.validate().map_err(|(param, reason)| {
        MnError::bad_request(format!("参数 `{param}` 非法：{reason}"))
    })?;
    Ok(req)
}

/// 规范化向量化请求。
pub fn normalize_embedding(
    mut req: EmbeddingRequest,
    target: &BackendTarget,
) -> MnResult<EmbeddingRequest> {
    if req.model == AUTO_MODEL_ID || req.model.trim().is_empty() {
        req.model = target.model_id.clone();
    }
    if req.input.as_slice().iter().all(|s| s.trim().is_empty()) {
        return Err(MnError::bad_request("input 不能全为空字符串"));
    }
    Ok(req)
}

/// 构造模型列表响应。
///
/// `owned_by` 用算力来源表达：`local` 或 `cloud:<provider>`，
/// 让上层应用在需要时能区分，但不影响其调用方式。
pub fn build_model_list(entries: &[(String, String)], created: i64) -> ModelList {
    ModelList::new(
        entries
            .iter()
            .map(|(id, owned_by)| ModelObject::new(id.clone(), created, owned_by.clone()))
            .collect(),
    )
}

/// 从上游响应文本解析对话响应。
///
/// 上游报错时把它的错误体**归一化**成 Mangosteen 的错误格式，
/// 确保上层应用只需处理一种错误结构。
pub fn parse_chat_response(body: &str, status: u16) -> MnResult<ChatResponse> {
    if !(200..300).contains(&status) {
        return Err(upstream_error(body, status));
    }
    serde_json::from_str(body).map_err(|e| MnError::Network {
        stage: "解析上游响应".to_string(),
        reason: format!("上游返回的不是合法 chat.completion JSON：{e}"),
    })
}

/// 把上游响应体里的 `model` 字段改写为统一的模型 ID。
///
/// ## 为什么必须改写
///
/// llama.cpp 在响应里填的是**模型文件的绝对路径**
/// （如 `/Users/x/models/qwen2.5-0.5b.gguf`），而 `/v1/models` 返回的是
/// Mangosteen 的模型 ID（`qwen2.5-0.5b-instruct:q4_k_m`）。两者不一致时：
///
/// * 上层应用做「请求模型 == 响应模型」的校验会失败；
/// * 日志/Tracing 里出现本机绝对路径，泄漏部署细节且难以聚合统计。
///
/// 这正是**统一协议适配层**该做的事：屏蔽本地/云端的上游差异，
/// 向上只暴露一套一致的标识。
///
/// 实现上只改 `model` 一个字段，其余字段原样保留——不用重新序列化整个
/// 结构体，避免因 `ChatResponse` 字段增减而丢字段。
pub fn rewrite_response_model(body: &str, model_id: &str) -> String {
    // 流式响应是 SSE：每个 `data: {...}` 行都是一个独立 chunk，
    // 每个 chunk 都带 model 字段，必须逐行处理。
    if looks_like_sse(body) {
        return rewrite_sse_model(body, model_id);
    }

    let Ok(mut v) = serde_json::from_str::<serde_json::Value>(body) else {
        // 不是 JSON（例如上游返回纯文本错误）→ 原样返回，由调用方判断
        return body.to_string();
    };
    let Some(obj) = v.as_object_mut() else {
        return body.to_string();
    };
    if obj.contains_key("model") {
        obj.insert(
            "model".to_string(),
            serde_json::Value::String(model_id.to_string()),
        );
    }
    // 上游（llama.cpp）额外塞了一些非标准字段（timings / system_fingerprint 等），
    // 保留它们：OpenAI 客户端都容忍未知字段，删掉反而丢了性能观测信息。
    serde_json::to_string(&v).unwrap_or_else(|_| body.to_string())
}

/// 响应体是否为 SSE（Server-Sent Events）。
pub fn looks_like_sse(body: &str) -> bool {
    body.trim_start().starts_with("data:")
}

/// 逐行改写 SSE 里的 `model` 字段。
///
/// 改写**单行** SSE 的 `model` 字段（流式直通用）。
///
/// 与 [`rewrite_sse_model`] 的区别：那个处理整段 body，这个处理一行。
/// 流式转发不能等整段——必须来一行改一行、立刻发给客户端，
/// 否则就退化成「全部读完再返回」，流式语义全丢。
///
/// 非 `data:` 行（空行、`event:`、`[DONE]`）原样返回：
/// 破坏 SSE 帧结构会让标准客户端直接解析失败。
pub fn rewrite_sse_line(line: &str, model_id: &str) -> String {
    let Some(payload) = line.strip_prefix("data:") else {
        return line.to_string();
    };
    let payload = payload.trim_start();
    if payload == "[DONE]" || payload.is_empty() {
        return line.to_string();
    }
    match serde_json::from_str::<serde_json::Value>(payload) {
        Ok(mut v) => {
            if let Some(obj) = v.as_object_mut() {
                if obj.contains_key("model") {
                    obj.insert(
                        "model".to_string(),
                        serde_json::Value::String(model_id.to_string()),
                    );
                }
            }
            // 序列化失败就退回原文：宁可多暴露一个路径，也不能丢帧
            match serde_json::to_string(&v) {
                Ok(j) => format!("data: {j}"),
                Err(_) => line.to_string(),
            }
        }
        Err(_) => line.to_string(),
    }
}

/// 非 `data:` 行（空行、`event:`、`[DONE]`）原样保留——破坏 SSE 帧结构
/// 会让标准客户端直接解析失败。
fn rewrite_sse_model(body: &str, model_id: &str) -> String {
    let mut out = String::with_capacity(body.len());
    for line in body.lines() {
        let Some(payload) = line.strip_prefix("data:") else {
            out.push_str(line);
            out.push('\n');
            continue;
        };
        let payload = payload.trim_start();
        if payload == "[DONE]" || payload.is_empty() {
            out.push_str(line);
            out.push('\n');
            continue;
        }
        match serde_json::from_str::<serde_json::Value>(payload) {
            Ok(mut v) => {
                if let Some(obj) = v.as_object_mut() {
                    if obj.contains_key("model") {
                        obj.insert(
                            "model".to_string(),
                            serde_json::Value::String(model_id.to_string()),
                        );
                    }
                }
                out.push_str("data: ");
                out.push_str(&serde_json::to_string(&v).unwrap_or_else(|_| payload.to_string()));
                out.push('\n');
            }
            // 解析失败的行原样透传，不吞数据
            Err(_) => {
                out.push_str(line);
                out.push('\n');
            }
        }
    }
    out
}

/// 解析向量化响应。
pub fn parse_embedding_response(
    body: &str,
    status: u16,
) -> MnResult<crate::openai::EmbeddingResponse> {
    if !(200..300).contains(&status) {
        return Err(upstream_error(body, status));
    }
    serde_json::from_str(body).map_err(|e| MnError::Network {
        stage: "解析上游响应".to_string(),
        reason: format!("上游返回的不是合法 embeddings JSON：{e}"),
    })
}

/// 把上游错误归一化为 Mangosteen 错误。
fn upstream_error(body: &str, status: u16) -> MnError {
    let detail = serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|v| {
            v.get("error")
                .and_then(|e| e.get("message"))
                .and_then(|m| m.as_str())
                .map(|s| s.to_string())
                .or_else(|| {
                    v.get("message")
                        .and_then(|m| m.as_str())
                        .map(|s| s.to_string())
                })
        })
        .unwrap_or_else(|| body.chars().take(200).collect());

    MnError::Network {
        stage: format!("上游推理服务（HTTP {status}）"),
        reason: detail,
    }
}

/// 生成请求 ID（不引入 UUID 依赖：时间戳 + 序号）。
pub fn new_request_id(prefix: &str, seq: u64) -> String {
    format!(
        "{prefix}-{:x}{:04x}",
        mangosteen_core::time::now_unix_millis(),
        seq & 0xffff
    )
}

/// 统一错误 → (HTTP 状态码, OpenAI 错误响应)。
pub fn error_payload(e: &MnError) -> (u16, ErrorResponse) {
    let r = ErrorResponse::from_mn(e);
    (r.http_status(), r)
}

// ============================================================================
// Anthropic 协议适配
// ============================================================================

/// 归一化 Anthropic `system` 字段（字符串或内容块数组）为纯文本。
///
/// Claude Code 发送的是 `[{type:"text",text:"..."}]` 数组；旧版/简单客户端
/// 发送字符串。两者都要支持。
pub fn system_text(system: &Option<serde_json::Value>) -> String {
    match system {
        None => String::new(),
        Some(serde_json::Value::String(s)) => s.clone(),
        Some(serde_json::Value::Array(blocks)) => blocks
            .iter()
            .filter_map(|b| b.get("text").and_then(|t| t.as_str()))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

/// 将 Anthropic 请求转换为 OpenAI 请求。
///
/// 覆盖：`system`（字符串/数组）→ 系统消息；`tools`/`tool_choice` 映射；
/// assistant `tool_use` → `tool_calls`；user `tool_result` → `role:tool` 消息；
/// `stop_sequences` → `stop`。
pub fn normalize_anthropic_to_openai(
    req: &crate::anthropic::MessagesRequest,
    target: &BackendTarget,
) -> MnResult<crate::openai::ChatRequest> {
    use crate::anthropic::AnthropicRole;
    use crate::openai::{
        ChatMessage, ChatRequest, Role, SamplingParams, ToolCall, ToolCallFunction,
    };

    // 构建 messages 数组
    let mut messages: Vec<ChatMessage> = Vec::new();

    // 系统提示插入到开头
    let sys = system_text(&req.system);
    if !sys.trim().is_empty() {
        messages.push(ChatMessage::system(sys));
    }

    // 转换消息
    for msg in &req.messages {
        let role = match msg.role {
            AnthropicRole::User => Role::User,
            AnthropicRole::Assistant => Role::Assistant,
        };

        match &msg.content {
            serde_json::Value::String(s) => {
                messages.push(ChatMessage {
                    role,
                    content: serde_json::Value::String(s.clone()),
                    tool_call_id: None,
                    tool_calls: None,
                });
            }
            serde_json::Value::Array(blocks) => {
                let mut text = String::new();
                let mut images: Vec<serde_json::Value> = Vec::new();
                let mut tool_calls: Vec<ToolCall> = Vec::new();
                let mut tool_results: Vec<(String, serde_json::Value, bool)> = Vec::new();
                for b in blocks {
                    match b.get("type").and_then(|t| t.as_str()) {
                        Some("text") => {
                            if let Some(t) = b.get("text").and_then(|x| x.as_str()) {
                                if !text.is_empty() {
                                    text.push('\n');
                                }
                                text.push_str(t);
                            }
                        }
                        // Anthropic image → OpenAI image_url（base64 转 data URL，
                        // url 直通），端到端多模态（llama.cpp mmproj）。
                        Some("image") => {
                            if let Some(src) = b.get("source") {
                                let url = match src.get("type").and_then(|x| x.as_str()) {
                                    Some("base64") => {
                                        let media = src
                                            .get("media_type")
                                            .and_then(|x| x.as_str())
                                            .unwrap_or("image/png");
                                        let data =
                                            src.get("data").and_then(|x| x.as_str()).unwrap_or("");
                                        format!("data:{};base64,{}", media, data)
                                    }
                                    Some("url") => src
                                        .get("url")
                                        .and_then(|x| x.as_str())
                                        .unwrap_or("")
                                        .to_string(),
                                    _ => String::new(),
                                };
                                if !url.is_empty() {
                                    images.push(serde_json::json!({
                                        "type": "image_url",
                                        "image_url": {"url": url}
                                    }));
                                }
                            }
                        }
                        Some("tool_use") => {
                            tool_calls.push(ToolCall {
                                id: b
                                    .get("id")
                                    .and_then(|x| x.as_str())
                                    .unwrap_or("")
                                    .to_string(),
                                kind: "function".to_string(),
                                function: ToolCallFunction {
                                    name: b
                                        .get("name")
                                        .and_then(|x| x.as_str())
                                        .unwrap_or("")
                                        .to_string(),
                                    arguments: serde_json::to_string(
                                        b.get("input").unwrap_or(&serde_json::Value::Null),
                                    )
                                    .unwrap_or_else(|_| "{}".to_string()),
                                },
                            });
                        }
                        // tool_result：content 可为字符串或块数组；is_error 标注失败
                        Some("tool_result") => {
                            let content =
                                b.get("content").cloned().unwrap_or(serde_json::Value::Null);
                            let is_error =
                                b.get("is_error").and_then(|x| x.as_bool()).unwrap_or(false);
                            tool_results.push((
                                b.get("tool_use_id")
                                    .and_then(|x| x.as_str())
                                    .unwrap_or("")
                                    .to_string(),
                                content,
                                is_error,
                            ));
                        }
                        // thinking / redacted_thinking / 未知块：llama.cpp 不需要
                        // 历史思考内容，跳过。
                        _ => {}
                    }
                }
                // OpenAI 内容：纯文本用字符串（向后兼容），含图片用块数组
                let has_text = !text.is_empty();
                let content = if images.is_empty() {
                    serde_json::Value::String(text)
                } else {
                    let mut parts: Vec<serde_json::Value> = Vec::new();
                    if has_text {
                        parts.push(serde_json::json!({"type": "text", "text": text}));
                    }
                    parts.extend(images);
                    serde_json::Value::Array(parts)
                };
                if role == Role::Assistant {
                    messages.push(ChatMessage {
                        role,
                        content,
                        tool_call_id: None,
                        tool_calls: if tool_calls.is_empty() {
                            None
                        } else {
                            Some(tool_calls)
                        },
                    });
                } else {
                    // 用户轮：tool_result 先转成 role:tool 消息（保留 tool_use_id
                    // 关联，OpenAI 要求 tool 消息必须引用前一条 assistant tool_calls），
                    // 再追加剩余文本。
                    for (id, c, is_error) in &tool_results {
                        let content = match c {
                            serde_json::Value::String(s) if *is_error => {
                                serde_json::Value::String(format!("[错误] {s}"))
                            }
                            other => other.clone(),
                        };
                        messages.push(ChatMessage {
                            role: Role::Tool,
                            content,
                            tool_call_id: Some(id.clone()),
                            tool_calls: None,
                        });
                    }
                    if has_text || tool_results.is_empty() {
                        messages.push(ChatMessage {
                            role,
                            content,
                            tool_call_id: None,
                            tool_calls: None,
                        });
                    }
                }
            }
            _ => {}
        }
    }

    // 构建 OpenAI 请求
    let model = if req.model.trim().is_empty() {
        target.model_id.clone()
    } else {
        req.model.clone()
    };

    // Anthropic thinking → OpenAI reasoning_effort（Claude Code 适配）。
    // Anthropic 语义 thinking 默认 disabled：Claude Code 简单问答不带
    // thinking 或为 disabled，若沿用上游模板默认 xhigh，会为「你好」类
    // 问题生成上千 token 思考（P40 上 1 分钟级）。enabled 时按
    // budget_tokens 分档（≤4096 low / ≤16384 medium / 其余 xhigh）。
    let reasoning_effort = match req
        .extra
        .get("thinking")
        .and_then(|t| t.get("type"))
        .and_then(|x| x.as_str())
    {
        Some("enabled") => {
            let budget = req
                .extra
                .get("thinking")
                .and_then(|t| t.get("budget_tokens"))
                .and_then(|b| b.as_u64())
                .unwrap_or(0);
            if budget <= 4096 {
                "low"
            } else if budget <= 16384 {
                "medium"
            } else {
                "xhigh"
            }
        }
        // disabled / 缺省 → 低思考（对齐 Anthropic 默认 disabled 语义）
        _ => "low",
    };

    let sampling = SamplingParams {
        temperature: req.temperature,
        top_p: req.top_p,
        max_tokens: Some(req.max_tokens),
        stop: req.stop_sequences.clone(),
        seed: None,
        reasoning_effort: Some(reasoning_effort.to_string()),
        frequency_penalty: None,
        presence_penalty: None,
    };

    let mut extra = req.extra.clone();
    // 保留 Anthropic 特有字段，方便调试
    if let Some(metadata) = &req.metadata {
        extra.insert("anthropic_metadata".to_string(), metadata.clone());
    }
    // tools：Anthropic [{name,description,input_schema}] → OpenAI
    // [{type:function,function:{name,description,parameters}}]
    if let Some(tools) = req.extra.get("tools").and_then(|t| t.as_array()) {
        let oai: Vec<serde_json::Value> = tools
            .iter()
            .map(|t| {
                serde_json::json!({
                    "type": "function",
                    "function": {
                        "name": t.get("name").cloned().unwrap_or(serde_json::json!("")),
                        "description": t.get("description").cloned().unwrap_or(serde_json::json!("")),
                        "parameters": t.get("input_schema").cloned().unwrap_or(serde_json::json!({})),
                    }
                })
            })
            .collect();
        extra.insert("tools".to_string(), serde_json::Value::Array(oai));
    }
    // tool_choice：auto→"auto"、any→"required"、tool→function 对象
    if let Some(tc) = req.extra.get("tool_choice") {
        let mapped = match tc.get("type").and_then(|x| x.as_str()) {
            Some("any") => serde_json::json!("required"),
            Some("tool") => serde_json::json!({
                "type": "function",
                "function": {"name": tc.get("name").cloned().unwrap_or(serde_json::json!(""))}
            }),
            _ => serde_json::json!("auto"),
        };
        extra.insert("tool_choice".to_string(), mapped);
    }

    Ok(ChatRequest {
        model,
        messages,
        stream: req.stream,
        sampling,
        extra,
    })
}

/// 将 OpenAI 响应转换为 Anthropic 响应。
///
/// 覆盖文本与工具调用：`message.tool_calls` → `tool_use` 内容块；
/// `finish_reason:"tool_calls"` → `stop_reason:"tool_use"`。
pub fn parse_openai_to_anthropic_response(
    body: &str,
    status: u16,
    model_id: &str,
) -> MnResult<crate::anthropic::MessagesResponse> {
    use crate::anthropic::{ContentBlock, MessagesResponse, Usage};

    if !(200..300).contains(&status) {
        return Err(upstream_error(body, status));
    }

    let v: serde_json::Value = serde_json::from_str(body).map_err(|e| MnError::Network {
        stage: "解析上游响应".to_string(),
        reason: format!("上游返回的不是合法 JSON：{e}"),
    })?;

    let choice = v
        .get("choices")
        .and_then(|c| c.as_array())
        .and_then(|arr| arr.first());

    // 文本内容
    let content_text = choice
        .and_then(|c| c.get("message"))
        .and_then(|m| m.get("content"))
        .and_then(|c| c.as_str())
        .unwrap_or("");

    // 工具调用
    let tool_calls = choice
        .and_then(|c| c.get("message"))
        .and_then(|m| m.get("tool_calls"))
        .and_then(|t| t.as_array());

    let mut content: Vec<ContentBlock> = Vec::new();
    if !content_text.is_empty() {
        content.push(ContentBlock::Text {
            text: content_text.to_string(),
        });
    }
    if let Some(tcs) = tool_calls {
        for tc in tcs {
            let input: serde_json::Value = tc
                .get("function")
                .and_then(|f| f.get("arguments"))
                .and_then(|a| a.as_str())
                .and_then(|s| serde_json::from_str(s).ok())
                .unwrap_or_else(|| serde_json::json!({}));
            content.push(ContentBlock::ToolUse {
                id: tc
                    .get("id")
                    .and_then(|i| i.as_str())
                    .unwrap_or("")
                    .to_string(),
                name: tc
                    .get("function")
                    .and_then(|f| f.get("name"))
                    .and_then(|n| n.as_str())
                    .unwrap_or("")
                    .to_string(),
                input,
            });
        }
    }
    // 内容块数组不能为空（Claude Code 要求至少一个块）
    if content.is_empty() {
        content.push(ContentBlock::Text {
            text: String::new(),
        });
    }

    // 提取 token 用量
    let usage = v.get("usage");
    let input_tokens = usage
        .and_then(|u| u.get("prompt_tokens"))
        .and_then(|t| t.as_u64())
        .unwrap_or(0) as u32;
    let output_tokens = usage
        .and_then(|u| u.get("completion_tokens"))
        .and_then(|t| t.as_u64())
        .unwrap_or(0) as u32;

    // 提取停止原因
    let stop_reason = choice
        .and_then(|c| c.get("finish_reason"))
        .and_then(|f| f.as_str())
        .map(|s| match s {
            "stop" => "end_turn".to_string(),
            "length" => "max_tokens".to_string(),
            "tool_calls" => "tool_use".to_string(),
            _ => s.to_string(),
        });

    Ok(MessagesResponse {
        id: new_request_id("msg", 0),
        kind: "message".to_string(),
        role: "assistant".to_string(),
        content,
        model: model_id.to_string(),
        stop_reason,
        usage: Usage {
            input_tokens,
            output_tokens,
        },
    })
}

/// 有状态转换器：OpenAI `chat.completion.chunk` SSE → Anthropic message SSE。
///
/// Claude Code 始终流式，且要求严格的事件序：
/// `message_start` → `content_block_start` → `content_block_delta`* →
/// `content_block_stop` → `message_delta` → `message_stop`。
///
/// 转换器喂一个 OpenAI chunk 载荷（去掉 `data:` 前缀）一次，返回应立即发给
/// 客户端的 Anthropic SSE 帧（已按 `event: ...\r\ndata: ...\r\n\r\n` 格式化）。
///
/// `finish()` 在上游结束（`[DONE]` 或 curl EOF）时调用，负责把还没关的
/// 内容块关掉并发 `message_delta`/`message_stop`。它会吞掉 `[DONE]`，
/// 永不把 `data: [DONE]` 外发（Anthropic 客户端不认）。
pub struct AnthropicStreamTranslator {
    model_id: String,
    msg_id: String,
    /// message_start 是否已发
    started: bool,
    /// 下一个内容块索引
    next_block_index: u32,
    /// 当前打开的文本块索引（最多一个，text 与 tool 块不交错）
    text_block: Option<u32>,
    /// 当前打开的工具块索引（最多一个）
    open_tool: Option<u32>,
    /// OpenAI tool_call 索引 → Anthropic 块索引（持久，避免重复开）
    tool_blocks: BTreeMap<u32, u32>,
    /// 串流结束原因（映射后：end_turn / max_tokens / tool_use / ...）
    stop_reason: Option<String>,
    input_tokens: u32,
    output_tokens: u32,
    finished: bool,
}

impl AnthropicStreamTranslator {
    pub fn new(model_id: &str) -> Self {
        Self {
            model_id: model_id.to_string(),
            msg_id: new_request_id("msg", 0),
            started: false,
            next_block_index: 0,
            text_block: None,
            open_tool: None,
            tool_blocks: BTreeMap::new(),
            stop_reason: None,
            input_tokens: 0,
            output_tokens: 0,
            finished: false,
        }
    }

    /// 喂一个 OpenAI chunk 载荷，返回 Anthropic SSE 帧（可能为空）。
    pub fn push(&mut self, payload_json: &str) -> Vec<String> {
        use crate::anthropic::{ContentBlock, Delta, MessageStreamEvent, MessagesResponse, Usage};

        let mut events: Vec<String> = Vec::new();

        let v: serde_json::Value = match serde_json::from_str(payload_json) {
            Ok(v) => v,
            // 非 JSON（心跳、注释、空行等）：不发帧
            Err(_) => return events,
        };

        // 第一次见到 chunk 时发 message_start（内容块按首个 delta 类型再开）
        if !self.started {
            let message = MessagesResponse {
                id: self.msg_id.clone(),
                kind: "message".to_string(),
                role: "assistant".to_string(),
                content: Vec::new(),
                model: self.model_id.clone(),
                stop_reason: None,
                usage: Usage {
                    input_tokens: 0,
                    output_tokens: 0,
                },
            };
            self.push_event(&mut events, MessageStreamEvent::MessageStart { message });
            self.started = true;
        }

        let choices = v.get("choices").and_then(|c| c.as_array());
        let delta = choices
            .and_then(|arr| arr.first())
            .and_then(|c| c.get("delta"));

        // 文本增量
        let delta_text = delta
            .and_then(|d| d.get("content"))
            .and_then(|c| c.as_str())
            .unwrap_or("");

        // 工具调用增量（OpenAI 把多个 tool_call 按 index 分片，逐条处理）
        let tool_calls = delta
            .and_then(|d| d.get("tool_calls"))
            .and_then(|t| t.as_array());

        // 上游用量（可能只在末帧出现）
        let usage = v.get("usage");
        if let Some(u) = usage {
            if let Some(p) = u.get("prompt_tokens").and_then(|t| t.as_u64()) {
                self.input_tokens = p as u32;
            }
            if let Some(c) = u.get("completion_tokens").and_then(|t| t.as_u64()) {
                self.output_tokens = c as u32;
            }
        }

        // 停止原因只缓存，由 finish() 统一发 message_delta
        let finish_reason = delta
            .and_then(|d| d.get("finish_reason"))
            .or_else(|| {
                choices
                    .and_then(|arr| arr.first())
                    .and_then(|c| c.get("finish_reason"))
            })
            .and_then(|f| f.as_str());

        if !delta_text.is_empty() {
            // 先关闭可能打开的工具块（text 与 tool 不交错）
            if let Some(idx) = self.open_tool.take() {
                self.push_event(
                    &mut events,
                    MessageStreamEvent::ContentBlockStop { index: idx },
                );
            }
            if self.text_block.is_none() {
                let idx = self.next_block_index;
                self.next_block_index += 1;
                self.text_block = Some(idx);
                self.push_event(
                    &mut events,
                    MessageStreamEvent::ContentBlockStart {
                        index: idx,
                        content_block: ContentBlock::Text {
                            text: String::new(),
                        },
                    },
                );
            }
            if let Some(idx) = self.text_block {
                self.push_event(
                    &mut events,
                    MessageStreamEvent::ContentBlockDelta {
                        index: idx,
                        delta: Delta::TextDelta {
                            text: delta_text.to_string(),
                        },
                    },
                );
            }
        }

        if let Some(tcs) = tool_calls {
            for tc in tcs {
                let openai_idx = tc.get("index").and_then(|i| i.as_u64()).unwrap_or(0) as u32;

                // 先关文本块（不交错）
                if let Some(idx) = self.text_block.take() {
                    self.push_event(
                        &mut events,
                        MessageStreamEvent::ContentBlockStop { index: idx },
                    );
                }

                // 首次见到该 OpenAI index 时，打开 Anthropic tool_use 块
                let block_idx = if let Some(&bi) = self.tool_blocks.get(&openai_idx) {
                    bi
                } else {
                    let bi = self.next_block_index;
                    self.next_block_index += 1;
                    self.tool_blocks.insert(openai_idx, bi);
                    let id = tc
                        .get("id")
                        .and_then(|i| i.as_str())
                        .unwrap_or("")
                        .to_string();
                    let name = tc
                        .get("function")
                        .and_then(|f| f.get("name"))
                        .and_then(|n| n.as_str())
                        .unwrap_or("")
                        .to_string();
                    self.push_event(
                        &mut events,
                        MessageStreamEvent::ContentBlockStart {
                            index: bi,
                            content_block: ContentBlock::ToolUse {
                                id,
                                name,
                                input: serde_json::json!({}),
                            },
                        },
                    );
                    bi
                };

                // 不同索引的工具块之间也要 close 前一个（防御，正常不会出现）
                if self.open_tool != Some(block_idx) {
                    if let Some(idx) = self.open_tool.take() {
                        self.push_event(
                            &mut events,
                            MessageStreamEvent::ContentBlockStop { index: idx },
                        );
                    }
                }
                self.open_tool = Some(block_idx);

                if let Some(args) = tc
                    .get("function")
                    .and_then(|f| f.get("arguments"))
                    .and_then(|a| a.as_str())
                {
                    if !args.is_empty() {
                        self.push_event(
                            &mut events,
                            MessageStreamEvent::ContentBlockDelta {
                                index: block_idx,
                                delta: Delta::InputJsonDelta {
                                    partial_json: args.to_string(),
                                },
                            },
                        );
                    }
                }
            }
        }

        if let Some(reason) = finish_reason {
            self.stop_reason = Some(match reason {
                "stop" => "end_turn".to_string(),
                "length" => "max_tokens".to_string(),
                "tool_calls" => "tool_use".to_string(),
                _ => reason.to_string(),
            });
        }

        events
    }

    /// 流结束：关闭仍打开的内容块，发 `message_delta` + `message_stop`。
    ///
    /// 调用后标记 finished，后续 push 不再产生帧。
    pub fn finish(&mut self) -> Vec<String> {
        use crate::anthropic::{MessageDelta, MessageStreamEvent, Usage};

        let mut events: Vec<String> = Vec::new();
        if self.finished {
            return events;
        }

        if let Some(idx) = self.text_block.take() {
            self.push_event(
                &mut events,
                MessageStreamEvent::ContentBlockStop { index: idx },
            );
        }
        if let Some(idx) = self.open_tool.take() {
            self.push_event(
                &mut events,
                MessageStreamEvent::ContentBlockStop { index: idx },
            );
        }

        let stop_reason = self
            .stop_reason
            .take()
            .unwrap_or_else(|| "end_turn".to_string());
        self.push_event(
            &mut events,
            MessageStreamEvent::MessageDelta {
                delta: MessageDelta {
                    stop_reason: Some(stop_reason),
                    stop_sequence: None,
                },
                usage: Usage {
                    input_tokens: self.input_tokens,
                    output_tokens: self.output_tokens,
                },
            },
        );

        self.push_event(&mut events, MessageStreamEvent::MessageStop);
        self.finished = true;
        events
    }

    /// 把一个流式事件序列化为 `event: <type>\r\ndata: <json>\r\n\r\n` 帧。
    fn push_event(
        &mut self,
        events: &mut Vec<String>,
        event: crate::anthropic::MessageStreamEvent,
    ) {
        if let Ok(v) = serde_json::to_value(&event) {
            if let Some(t) = v.get("type").and_then(|x| x.as_str()) {
                let json = serde_json::to_string(&v).unwrap_or_default();
                events.push(format!("event: {t}\r\ndata: {json}\r\n\r\n"));
            }
        }
    }
}

// ============================================================================
// Anthropic 协议适配（结束）
// ============================================================================

#[cfg(test)]
#[path = "protocol_tests.rs"]
mod tests;
