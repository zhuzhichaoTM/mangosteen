//! Validating 阶段：模型会话测试与响应质量评估。
//!
//! 在隧道健康检查通过后、set Ready 前调用。向本地隧道端口发送
//! `/v1/chat/completions`，验证模型能否正常对话，用于初步判断
//! 模型是否可用。

use std::time::Duration;

use mangosteen_core::plan::CloudPlan;
use mangosteen_core::MnResult;
use mangosteen_engine::remote::http_with_key_full;

/// Validating 阶段结果。
#[derive(Debug, Clone)]
pub struct ValidationOutcome {
    /// 模型是否可用（HTTP 200 + 内容非空）。
    pub usable: bool,
    /// HTTP 状态码。
    pub status_code: Option<u16>,
    /// 响应内容长度（字节）。
    pub content_len: usize,
    /// 是否包含 reasoning_content。
    pub has_reasoning: bool,
    /// 详情（通过摘要或失败原因）。
    pub detail: String,
}

/// 模型会话测试：向远端推理服务发送一次对话请求，判断模型是否可用。
///
/// 调用 `POST http://127.0.0.1:<local_port>/v1/chat/completions`，携带
/// 任务级 API Key 作为 Bearer Token。超时 60s，重试 2 次。
///
/// # 判定标准
/// HTTP 200 且 `choices[0].message.content` 或 `reasoning_content` 非空
/// → 可用；否则 → 不可用。
pub(crate) fn validate_model_session(
    local_port: u16,
    model: &str,
    api_key: Option<&str>,
    tls: bool,
    tls_cert_path: Option<&std::path::Path>,
) -> MnResult<ValidationOutcome> {
    let url = if tls {
        format!("https://127.0.0.1:{local_port}/v1/chat/completions")
    } else {
        format!("http://127.0.0.1:{local_port}/v1/chat/completions")
    };

    let body = serde_json::json!({
        "model": model,
        "messages": [
            {"role": "user", "content": "你好，请用一句话介绍你自己。"}
        ],
        "max_tokens": 64,
        "stream": false
    })
    .to_string();

    let mut last_err: Option<String> = None;
    for attempt in 0..3 {
        match http_with_key_full(mangosteen_platform::remote::HttpFullParams {
            method: "POST",
            url: &url,
            json_body: Some(&body),
            timeout_secs: 60,
            api_key,
            cacert: tls_cert_path.map(std::path::Path::new),
        }) {
            Ok(reply) => {
                let status = reply.status;
                let body = reply.body;
                let content_len = body.len();

                if status == 200 {
                    // 解析响应，判断 content 或 reasoning_content 是否非空
                    let (has_content, has_reasoning) = parse_chat_response(&body);
                    if has_content || has_reasoning {
                        return Ok(ValidationOutcome {
                            usable: true,
                            status_code: Some(status),
                            content_len,
                            has_reasoning,
                            detail: format!(
                                "会话测试通过（HTTP {status}，内容 {} 字节{}）",
                                content_len,
                                if has_reasoning {
                                    "，含 reasoning_content"
                                } else {
                                    ""
                                }
                            ),
                        });
                    }
                }

                last_err = Some(format!("HTTP {status}，响应内容为空（{content_len} 字节）"));
            }
            Err(e) => {
                last_err = Some(e.to_string());
            }
        }

        if attempt < 2 {
            std::thread::sleep(Duration::from_secs(2));
        }
    }

    Ok(ValidationOutcome {
        usable: false,
        status_code: None,
        content_len: 0,
        has_reasoning: false,
        // 军规八：不留「未知错误」兜底。三次循环里每次失败都会写 last_err，
        // 若仍为空只能说明探测链路本身异常，如实说明而非笼统报「未知错误」。
        detail: format!(
            "会话测试失败（重试 3 次均未通过）：{}",
            last_err.unwrap_or_else(|| {
                "三次请求均未返回可记录的错误信息，请检查上游服务是否可达".to_string()
            })
        ),
    })
}

/// 解析 /v1/chat/completions 响应体，判断 content 或 reasoning_content 是否非空。
fn parse_chat_response(body: &str) -> (bool, bool) {
    let has_content = body.contains("\"content\"") && !body.contains("\"content\":\"\"");
    let has_reasoning =
        body.contains("\"reasoning_content\"") && !body.contains("\"reasoning_content\":\"\"");
    (has_content, has_reasoning)
}

/// 从 CloudPlan 构造 Validating 所需的模型名。
///
/// 优先使用 alias（与 /v1/chat/completions 的 model 参数一致），
/// 其次使用 "auto"。
pub(crate) fn validating_model_name(cloud_plan: &CloudPlan) -> String {
    // alias 存储在 engine.model_alias 中；如果没有，使用 "auto"
    cloud_plan
        .engine
        .model_alias
        .clone()
        .unwrap_or_else(|| "auto".to_string())
}
