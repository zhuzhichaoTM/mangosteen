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

use mangosteen_core::openai::{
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
) -> MnResult<mangosteen_core::openai::EmbeddingResponse> {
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
    req: &mangosteen_core::anthropic::MessagesRequest,
    target: &BackendTarget,
) -> MnResult<mangosteen_core::openai::ChatRequest> {
    use mangosteen_core::anthropic::AnthropicRole;
    use mangosteen_core::openai::{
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
) -> MnResult<mangosteen_core::anthropic::MessagesResponse> {
    use mangosteen_core::anthropic::{ContentBlock, MessagesResponse, Usage};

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
        use mangosteen_core::anthropic::{
            ContentBlock, Delta, MessageStreamEvent, MessagesResponse, Usage,
        };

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
        use mangosteen_core::anthropic::{MessageDelta, MessageStreamEvent, Usage};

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
        event: mangosteen_core::anthropic::MessageStreamEvent,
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
mod tests {
    use super::*;
    use mangosteen_core::openai::{ChatMessage, FinishReason, SamplingParams, Usage};

    fn target() -> BackendTarget {
        BackendTarget {
            host: "127.0.0.1".into(),
            port: 11435,
            model_id: "qwen2.5-7b-instruct:q4_k_m".into(),
            origin_label: "本地算力".into(),
            api_key: None,
            tls: false,
            tls_cert_path: None,
        }
    }

    fn chat_req(model: &str) -> ChatRequest {
        ChatRequest {
            model: model.into(),
            messages: vec![ChatMessage::user("hi")],
            stream: false,
            sampling: SamplingParams::default(),
            extra: Default::default(),
        }
    }

    #[test]
    fn auto_model_is_replaced() {
        let n = normalize_chat(chat_req("auto"), &target()).unwrap();
        assert_eq!(n.model, "qwen2.5-7b-instruct:q4_k_m");
    }

    #[test]
    fn empty_model_is_treated_as_auto() {
        let n = normalize_chat(chat_req("  "), &target()).unwrap();
        assert_eq!(n.model, "qwen2.5-7b-instruct:q4_k_m");
    }

    #[test]
    fn explicit_model_is_preserved() {
        let n = normalize_chat(chat_req("my-own-model"), &target()).unwrap();
        assert_eq!(n.model, "my-own-model", "上层指定的模型名不应被改写");
    }

    #[test]
    fn normalization_preserves_unknown_fields() {
        let mut r = chat_req("auto");
        r.extra.insert("logprobs".into(), serde_json::json!(true));
        r.extra.insert("custom".into(), serde_json::json!({"k": 1}));
        let n = normalize_chat(r, &target()).unwrap();
        assert_eq!(n.extra.get("logprobs").unwrap(), &serde_json::json!(true));
        assert_eq!(n.extra.get("custom").unwrap()["k"], 1);
    }

    #[test]
    fn normalization_validates_sampling() {
        let mut r = chat_req("auto");
        r.sampling.temperature = Some(9.0);
        let e = normalize_chat(r, &target()).unwrap_err();
        assert!(matches!(e, MnError::BadRequest { .. }));
        assert!(e.to_string().contains("temperature"));
    }

    #[test]
    fn empty_messages_rejected() {
        let mut r = chat_req("auto");
        r.messages.clear();
        assert!(normalize_chat(r, &target()).is_err());
    }

    #[test]
    fn completion_normalization() {
        let r = CompletionRequest {
            model: "auto".into(),
            prompt: "hello".into(),
            stream: false,
            sampling: SamplingParams::default(),
            extra: Default::default(),
        };
        let n = normalize_completion(r, &target()).unwrap();
        assert_eq!(n.model, "qwen2.5-7b-instruct:q4_k_m");
    }

    #[test]
    fn embedding_normalization_rejects_blank_input() {
        let r = EmbeddingRequest {
            model: "auto".into(),
            input: mangosteen_core::openai::EmbeddingInput::Multiple(vec!["  ".into(), "".into()]),
        };
        assert!(normalize_embedding(r, &target()).is_err());

        let ok = EmbeddingRequest {
            model: "auto".into(),
            input: mangosteen_core::openai::EmbeddingInput::Single("text".into()),
        };
        assert_eq!(
            normalize_embedding(ok, &target()).unwrap().model,
            "qwen2.5-7b-instruct:q4_k_m"
        );
    }

    #[test]
    fn backend_target_urls() {
        let t = target();
        assert_eq!(t.base_url(), "http://127.0.0.1:11435");
        assert_eq!(t.openai_base_url(), "http://127.0.0.1:11435/v1");
        assert_eq!(
            t.url_for("/v1/chat/completions"),
            "http://127.0.0.1:11435/v1/chat/completions"
        );
        assert_eq!(
            t.url_for("chat/completions"),
            "http://127.0.0.1:11435/v1/chat/completions"
        );
    }

    #[test]
    fn model_list_marks_origin() {
        let l = build_model_list(
            &[
                ("qwen2.5-7b:q4_k_m".into(), "local".into()),
                ("qwen2.5-32b:q4_k_m".into(), "cloud:autodl".into()),
            ],
            1_700_000_000,
        );
        assert_eq!(l.data.len(), 2);
        assert_eq!(l.data[0].owned_by, "local");
        assert_eq!(l.data[1].owned_by, "cloud:autodl");
        assert_eq!(l.object, "list");
    }

    #[test]
    fn parses_valid_chat_response() {
        let r = ChatResponse::single("id1", "m", 0, "hello", FinishReason::Stop, Usage::new(3, 1));
        let body = serde_json::to_string(&r).unwrap();
        let parsed = parse_chat_response(&body, 200).unwrap();
        assert_eq!(parsed.choices[0].message.content, "hello");
    }

    #[test]
    fn upstream_error_is_normalized() {
        let body =
            r#"{"error":{"message":"context length exceeded","type":"invalid_request_error"}}"#;
        let e = parse_chat_response(body, 400).unwrap_err();
        let msg = e.to_string();
        assert!(msg.contains("context length exceeded"), "got {msg}");
        assert!(msg.contains("400"), "got {msg}");
        assert!(e.is_retryable(), "上游错误应可重试/降级");
    }

    #[test]
    fn upstream_error_without_json_falls_back_to_body() {
        let e = parse_chat_response("gateway timeout", 504).unwrap_err();
        assert!(e.to_string().contains("gateway timeout"));
    }

    #[test]
    fn malformed_success_body_is_reported() {
        let e = parse_chat_response("<html>", 200).unwrap_err();
        assert!(e.to_string().contains("不是合法"), "got {e}");
    }

    #[test]
    fn embedding_response_parsing_and_errors() {
        let ok = r#"{"object":"list","data":[{"object":"embedding","embedding":[0.1],"index":0}],"model":"m","usage":{"prompt_tokens":1,"completion_tokens":0,"total_tokens":1}}"#;
        assert!(parse_embedding_response(ok, 200).is_ok());
        assert!(parse_embedding_response("{}", 500).is_err());
    }

    #[test]
    fn error_payload_maps_status() {
        let (code, body) = error_payload(&MnError::bad_request("x"));
        assert_eq!(code, 400);
        assert_eq!(body.error.kind, "invalid_request_error");

        let (code, _) = error_payload(&MnError::ModelNotFound {
            path: std::path::PathBuf::from("/m"),
        });
        assert_eq!(code, 400);

        let (code, _) = error_payload(&MnError::InsufficientLocalResource { detail: "x".into() });
        assert_eq!(code, 503);
    }

    #[test]
    fn request_ids_are_unique_and_prefixed() {
        let a = new_request_id("chatcmpl", 1);
        let b = new_request_id("chatcmpl", 2);
        assert!(a.starts_with("chatcmpl-"));
        assert_ne!(a, b);
    }

    /* ---- Anthropic 协议适配 ---- */

    fn anthropic_req(
        system: Option<serde_json::Value>,
        messages: Vec<serde_json::Value>,
    ) -> mangosteen_core::anthropic::MessagesRequest {
        mangosteen_core::anthropic::MessagesRequest {
            model: "claude-3".to_string(),
            messages: messages
                .into_iter()
                .map(|m| serde_json::from_value(m).unwrap())
                .collect(),
            system,
            max_tokens: 64,
            stream: false,
            temperature: None,
            top_p: None,
            stop_sequences: None,
            metadata: None,
            extra: Default::default(),
        }
    }

    fn event_types(frames: &[String]) -> Vec<String> {
        frames
            .iter()
            .flat_map(|f| {
                f.lines()
                    .filter_map(|l| l.strip_prefix("event: ").map(str::to_string))
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    #[test]
    fn system_text_handles_string_and_array() {
        let arr = serde_json::json!([
            {"type": "text", "text": "a"},
            {"type": "text", "text": "b"}
        ]);
        assert_eq!(system_text(&Some(arr)), "a\nb");
        assert_eq!(system_text(&Some(serde_json::json!("solo"))), "solo");
        assert_eq!(system_text(&None), "");
    }

    /// Anthropic image / tool_result 块 → OpenAI 多模态内容（P0 适配）。
    #[test]
    fn anthropic_image_and_tool_result_blocks_translate() {
        // user：text + image(base64) → OpenAI content 块数组
        let req = anthropic_req(
            None,
            vec![serde_json::json!({
                "role": "user",
                "content": [
                    {"type": "text", "text": "这是什么图？"},
                    {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "AAA"}}
                ]
            })],
        );
        let out = normalize_anthropic_to_openai(&req, &target()).unwrap();
        let content = out.messages[0].content.as_array().unwrap();
        assert_eq!(content[0]["type"], "text");
        assert_eq!(content[1]["type"], "image_url");
        assert_eq!(content[1]["image_url"]["url"], "data:image/png;base64,AAA");

        // tool_result is_error 字符串 → role:tool + [错误] 前缀
        let req2 = anthropic_req(
            None,
            vec![
                serde_json::json!({"role": "assistant", "content": [
                    {"type": "tool_use", "id": "t1", "name": "Bash", "input": {}}
                ]}),
                serde_json::json!({"role": "user", "content": [
                    {"type": "tool_result", "tool_use_id": "t1", "is_error": true, "content": "boom"}
                ]}),
            ],
        );
        let out2 = normalize_anthropic_to_openai(&req2, &target()).unwrap();
        let tool_msg = out2
            .messages
            .iter()
            .find(|m| m.role == mangosteen_core::openai::Role::Tool)
            .unwrap();
        assert_eq!(tool_msg.tool_call_id.as_deref(), Some("t1"));
        assert_eq!(tool_msg.content_text(), "[错误] boom");

        // tool_result 数组 content（无 is_error）→ 原样数组透传
        let req3 = anthropic_req(
            None,
            vec![
                serde_json::json!({"role": "assistant", "content": [
                    {"type": "tool_use", "id": "t2", "name": "Read", "input": {}}
                ]}),
                serde_json::json!({"role": "user", "content": [
                    {"type": "tool_result", "tool_use_id": "t2", "content": [
                        {"type": "text", "text": "file-body"}
                    ]}
                ]}),
            ],
        );
        let out3 = normalize_anthropic_to_openai(&req3, &target()).unwrap();
        let tool_msg3 = out3
            .messages
            .iter()
            .find(|m| m.role == mangosteen_core::openai::Role::Tool)
            .unwrap();
        assert_eq!(tool_msg3.content_text(), "file-body");
    }

    /// Anthropic thinking → reasoning_effort 适配（Claude Code 简单问答提速）。
    #[test]
    fn anthropic_thinking_maps_to_reasoning_effort() {
        let base = anthropic_req(
            None,
            vec![serde_json::json!({"role": "user", "content": "hi"})],
        );

        // 缺省 thinking（Anthropic 默认 disabled）→ low
        let out = normalize_anthropic_to_openai(&base, &target()).unwrap();
        assert_eq!(out.sampling.reasoning_effort.as_deref(), Some("low"));

        // disabled → low
        let mut req = base.clone();
        req.extra
            .insert("thinking".into(), serde_json::json!({"type": "disabled"}));
        let out = normalize_anthropic_to_openai(&req, &target()).unwrap();
        assert_eq!(out.sampling.reasoning_effort.as_deref(), Some("low"));

        // enabled + 预算分档
        for (budget, want) in [(2000u64, "low"), (8000, "medium"), (32000, "xhigh")] {
            let mut req = base.clone();
            req.extra.insert(
                "thinking".into(),
                serde_json::json!({"type": "enabled", "budget_tokens": budget}),
            );
            let out = normalize_anthropic_to_openai(&req, &target()).unwrap();
            assert_eq!(
                out.sampling.reasoning_effort.as_deref(),
                Some(want),
                "budget {budget}"
            );
        }
    }

    #[test]
    fn anthropic_tools_map_to_openai() {
        let mut req = anthropic_req(
            None,
            vec![serde_json::json!({"role": "user", "content": "hi"})],
        );
        req.extra.insert(
            "tools".into(),
            serde_json::json!([
                {"name": "get_time", "description": "d", "input_schema": {"type": "object"}}
            ]),
        );
        let out = normalize_anthropic_to_openai(&req, &target()).unwrap();
        let tools = out.extra.get("tools").unwrap().as_array().unwrap();
        assert_eq!(tools[0]["type"], "function");
        assert_eq!(tools[0]["function"]["name"], "get_time");
        assert_eq!(tools[0]["function"]["parameters"]["type"], "object");
    }

    #[test]
    fn anthropic_tool_choice_maps() {
        let mut req = anthropic_req(
            None,
            vec![serde_json::json!({"role": "user", "content": "hi"})],
        );
        req.extra
            .insert("tool_choice".into(), serde_json::json!({"type": "any"}));
        let out = normalize_anthropic_to_openai(&req, &target()).unwrap();
        assert_eq!(out.extra.get("tool_choice").unwrap(), "required");

        req.extra.insert(
            "tool_choice".into(),
            serde_json::json!({"type": "tool", "name": "get_time"}),
        );
        let out = normalize_anthropic_to_openai(&req, &target()).unwrap();
        assert_eq!(out.extra["tool_choice"]["function"]["name"], "get_time");
    }

    #[test]
    fn anthropic_tool_use_and_result_convert() {
        let messages = vec![
            serde_json::json!({"role": "user", "content": "run ls"}),
            serde_json::json!({
                "role": "assistant",
                "content": [{"type": "tool_use", "id": "t1", "name": "Bash", "input": {"cmd": "ls"}}]
            }),
            serde_json::json!({
                "role": "user",
                "content": [{"type": "tool_result", "tool_use_id": "t1", "content": "file.txt"}]
            }),
        ];
        let req = anthropic_req(None, messages);
        let out = normalize_anthropic_to_openai(&req, &target()).unwrap();

        let assistant = out
            .messages
            .iter()
            .find(|m| m.role == mangosteen_core::openai::Role::Assistant)
            .unwrap();
        let tc = assistant.tool_calls.as_ref().unwrap();
        assert_eq!(tc[0].id, "t1");
        assert_eq!(tc[0].function.name, "Bash");
        assert_eq!(tc[0].function.arguments, r#"{"cmd":"ls"}"#);

        let tool_msg = out
            .messages
            .iter()
            .find(|m| m.role == mangosteen_core::openai::Role::Tool)
            .unwrap();
        assert_eq!(tool_msg.tool_call_id.as_deref(), Some("t1"));
        assert_eq!(tool_msg.content, "file.txt");
    }

    #[test]
    fn openai_tool_calls_to_anthropic_response() {
        let body = serde_json::json!({
            "choices": [{
                "index": 0,
                "message": {
                    "role": "assistant",
                    "content": null,
                    "tool_calls": [{
                        "id": "t1", "type": "function",
                        "function": {"name": "Bash", "arguments": "{\"cmd\":\"ls\"}"}
                    }]
                },
                "finish_reason": "tool_calls"
            }],
            "usage": {"prompt_tokens": 5, "completion_tokens": 3}
        })
        .to_string();
        let resp = parse_openai_to_anthropic_response(&body, 200, "qwen").unwrap();
        assert_eq!(resp.stop_reason.as_deref(), Some("tool_use"));
        let tool_use = resp
            .content
            .iter()
            .find_map(|b| match b {
                mangosteen_core::anthropic::ContentBlock::ToolUse { id, name, input } => {
                    Some((id, name, input))
                }
                _ => None,
            })
            .unwrap();
        assert_eq!(tool_use.0, "t1");
        assert_eq!(tool_use.1, "Bash");
        assert_eq!(tool_use.2["cmd"], "ls");
    }

    #[test]
    fn translator_text_stream_order() {
        let mut t = AnthropicStreamTranslator::new("qwen");
        let mut frames = Vec::new();
        frames.extend(t.push(r#"{"choices":[{"delta":{"role":"assistant"}}]}"#));
        frames.extend(t.push(r#"{"choices":[{"delta":{"content":"He"}}]}"#));
        frames.extend(t.push(r#"{"choices":[{"delta":{"content":"llo"}}]}"#));
        frames.extend(t.push(r#"{"choices":[{"delta":{},"finish_reason":"stop"}]}"#));
        frames.extend(t.finish());

        let types = event_types(&frames);
        assert_eq!(types[0], "message_start");
        assert_eq!(types[1], "content_block_start");
        assert_eq!(types[2], "content_block_delta");
        assert_eq!(types[3], "content_block_delta");
        assert_eq!(types[4], "content_block_stop");
        assert_eq!(types[5], "message_delta");
        assert_eq!(types[6], "message_stop");

        let joined = frames.join("");
        assert!(!joined.contains("[DONE]"), "Anthropic 流不得含 [DONE]");
        assert!(joined.contains("\"stop_reason\":\"end_turn\""));
        assert!(joined.contains("\"text\":\"He\""));
    }

    #[test]
    fn translator_tool_stream_order() {
        let mut t = AnthropicStreamTranslator::new("qwen");
        let mut frames = Vec::new();
        frames.extend(t.push(r#"{"choices":[{"delta":{"role":"assistant"}}]}"#));
        frames.extend(t.push(
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"t1","type":"function","function":{"name":"Bash","arguments":""}}]}}]}"#,
        ));
        frames.extend(t.push(
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"{\"cmd\":"}}]}}]}"#,
        ));
        frames.extend(t.push(
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"\"ls\"}"}}]}}]}"#,
        ));
        frames.extend(t.push(r#"{"choices":[{"delta":{},"finish_reason":"tool_calls"}]}"#));
        frames.extend(t.finish());

        let types = event_types(&frames);
        assert_eq!(types[0], "message_start");
        assert!(types.contains(&"content_block_start".to_string()));
        assert!(types.contains(&"content_block_delta".to_string()));
        assert!(types.contains(&"content_block_stop".to_string()));
        assert_eq!(types.last().unwrap(), "message_stop");

        let joined = frames.join("");
        assert!(!joined.contains("[DONE]"));
        assert!(joined.contains("\"type\":\"tool_use\""));
        assert!(joined.contains("input_json_delta"));
        assert!(joined.contains("\"stop_reason\":\"tool_use\""));
        // 参数分片累积
        assert!(joined.contains(r#"\"cmd\":"#));
        assert!(joined.contains(r#"\"ls\"}"#));
    }

    #[test]
    fn translator_text_then_tool_does_not_interleave() {
        let mut t = AnthropicStreamTranslator::new("qwen");
        let mut frames = Vec::new();
        frames.extend(t.push(r#"{"choices":[{"delta":{"content":"hi"}}]}"#));
        frames.extend(t.push(
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"t1","type":"function","function":{"name":"Bash","arguments":"{}"}}]}}]}"#,
        ));
        frames.extend(t.finish());

        // 文本块必须在工具块之前关闭：content_block_stop 出现在第二个
        // content_block_start 之前。
        let joined = frames.join("");
        let first_start = joined.find("event: content_block_start").unwrap();
        let stop = joined[first_start..]
            .find("event: content_block_stop")
            .unwrap()
            + first_start;
        let second_start = joined[first_start + 1..]
            .find("event: content_block_start")
            .unwrap()
            + first_start
            + 1;
        assert!(stop < second_start, "文本块必须先于工具块关闭");
    }

    #[test]
    fn anthropic_error_envelope_has_top_level_type() {
        let e = mangosteen_core::anthropic::AnthropicErrorResponse::bad_request("x");
        let v = serde_json::to_value(&e).unwrap();
        assert_eq!(v["type"], "error");
        assert_eq!(v["error"]["type"], "invalid_request_error");
    }
}
