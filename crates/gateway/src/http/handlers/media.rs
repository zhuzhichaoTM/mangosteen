//! 平台化媒体生成 handler（`/v1/videos/*`、`/v1/images/*`、`/v1/audio/*`）。
//!
//! 本文件**不认识任何具体后端**：只做通用请求解析、provider 选择、任务登记
//! 与响应归一化。各后端差异全部封装在 `crate::media::providers`。

use crate::http::server::*;
use crate::media::{
    job_store, provider_for, AudioEndpoint, GenerationRequest, Modality, ProviderContext,
};
use crate::openai::ErrorResponse;
use serde_json::json;

impl GatewayServer {
    /// `POST /v1/videos/generations`：提交视频生成任务。
    pub(crate) fn video_generations(&self, req: &ParsedRequest) -> Response {
        self.handle_generation(req, Modality::Video)
    }

    /// `POST /v1/images/generations`：提交图像生成任务。
    pub(crate) fn image_generations(&self, req: &ParsedRequest) -> Response {
        self.handle_generation(req, Modality::Image)
    }

    /// `POST /v1/audio/transcriptions`：音频转写（OpenAI 兼容）。
    pub(crate) fn audio_transcriptions(&self, req: &ParsedRequest) -> Response {
        self.handle_audio(req, AudioEndpoint::Transcriptions)
    }

    /// `POST /v1/audio/translations`：音频翻译（OpenAI 兼容）。
    pub(crate) fn audio_translations(&self, req: &ParsedRequest) -> Response {
        self.handle_audio(req, AudioEndpoint::Translations)
    }

    /// `POST /v1/audio/speech`：语音合成（OpenAI 兼容）。
    pub(crate) fn audio_speech(&self, req: &ParsedRequest) -> Response {
        self.handle_audio(req, AudioEndpoint::Speech)
    }

    /// 通用音频端点转发：解析模型 → 选 provider → 原样透传 → 合规标识头。
    fn handle_audio(&self, req: &ParsedRequest, endpoint: AudioEndpoint) -> Response {
        let model_hint = model_hint_from_request(req);
        let target = match self.backend_for_model(model_hint.as_deref()) {
            Ok(t) => t,
            Err(e) => return Response::error(&e),
        };
        let cfg = self.gateway.config();
        let provider_id = cfg.media.provider_for_model(Some(&target.model_id));
        let provider = match provider_for(provider_id) {
            Some(p) => p,
            None => {
                return Response::json(
                    400,
                    &ErrorResponse::bad_request(
                        format!(
                            "媒体 provider `{provider_id}` 未注册；已注册：{}",
                            crate::media::registered_provider_ids().join(" / ")
                        ),
                        Some("media.provider"),
                    ),
                )
            }
        };
        if !provider.modalities().contains(&Modality::Audio) {
            return Response::json(
                400,
                &ErrorResponse::bad_request(
                    format!("provider `{provider_id}` 不支持音频处理"),
                    None,
                ),
            );
        }
        let ctx = ProviderContext::new(target.base_url(), target.model_id.clone());
        let content_type = req
            .header("content-type")
            .unwrap_or("application/octet-stream");
        let (status, body, content_type) =
            match provider.audio_forward(&ctx, endpoint, content_type, &req.body) {
                Ok(v) => v,
                Err(e) => return Response::error(&e),
            };
        let mut headers = Vec::new();
        // 《人工智能生成合成内容标识办法》：合成音频强制附加显式标识头。
        if endpoint == AudioEndpoint::Speech {
            headers.extend(Self::aigc_headers());
        }
        Response {
            status,
            content_type,
            body,
            headers,
        }
    }

    /// 生成合成内容的显式标识头（图像/视频/音频统一收口，不绑定任何后端）。
    fn aigc_headers() -> Vec<(String, String)> {
        vec![("X-AIGC-Generated".to_string(), "1".to_string())]
    }

    /// 通用提交路径：解析请求 → 选 provider → 解析后端 → 提交 → 登记 job。
    fn handle_generation(&self, req: &ParsedRequest, modality: Modality) -> Response {
        let mut parsed: GenerationRequest = match serde_json::from_slice(&req.body) {
            Ok(r) => r,
            Err(e) => {
                return Response::json(
                    400,
                    &ErrorResponse::bad_request(format!("请求体不是合法生成请求：{e}"), None),
                )
            }
        };
        // 图像生成优先用 size 字段同步宽高，保持与旧接口一致。
        if modality == Modality::Image {
            let (w, h) = parsed.image_size();
            parsed.width = w;
            parsed.height = h;
        }

        // 优先 x-model 头，其次 JSON body 的 model 字段：OpenAI 风格客户端
        // 通常只在请求体里传 model，不应该强制要求额外设置 x-model。
        let model_hint = model_hint_from_request(req);
        let target = match self.backend_for_model(model_hint.as_deref()) {
            Ok(t) => t,
            Err(e) => return Response::error(&e),
        };

        let cfg = self.gateway.config();
        let provider_id = cfg.media.provider_for_model(Some(&target.model_id));
        let provider = match provider_for(provider_id) {
            Some(p) => p,
            None => {
                return Response::json(
                    400,
                    &ErrorResponse::bad_request(
                        format!(
                            "媒体 provider `{provider_id}` 未注册；已注册：{}",
                            crate::media::registered_provider_ids().join(" / ")
                        ),
                        Some("media.provider"),
                    ),
                )
            }
        };
        if !provider.modalities().contains(&modality) {
            return Response::json(
                400,
                &ErrorResponse::bad_request(
                    format!("provider `{provider_id}` 不支持 {} 生成", modality.as_str()),
                    None,
                ),
            );
        }

        let ctx = ProviderContext::new(target.base_url(), target.model_id.clone());
        let external_id = match provider.submit(&ctx, modality, &parsed) {
            Ok(id) => id,
            Err(e) => return Response::error(&e),
        };
        let job = crate::media::MediaJob {
            provider_id: provider.id().to_string(),
            external_id,
            modality,
            model_id: target.model_id.clone(),
            base_url: ctx.base_url,
        };
        let job_id = job_store::register(job);

        Response::json(
            200,
            &json!({
                "id": job_id,
                "object": modality.as_str(),
                "status": "queued",
                "model": target.model_id,
            }),
        )
        .with_headers(Self::aigc_headers())
    }

    /// `GET /v1/videos/{id}`：查询任务状态（按 job_id 精确还原 provider / 后端）。
    pub(crate) fn video_status(&self, job_id: &str) -> Response {
        self.handle_status(job_id, Modality::Video)
    }

    fn handle_status(&self, job_id: &str, modality: Modality) -> Response {
        let job = match job_store::get(job_id) {
            Ok(j) => j,
            Err(e) => return Response::error(&e),
        };
        if job.modality != modality {
            return Response::json(
                400,
                &ErrorResponse::bad_request(
                    format!(
                        "任务 `{job_id}` 是 {} 生成，不能用 {} 接口查询",
                        job.modality.as_str(),
                        modality.as_str()
                    ),
                    None,
                ),
            );
        }
        let provider = match provider_for(&job.provider_id) {
            Some(p) => p,
            None => {
                return Response::error(&crate::media::unknown_provider_error(&job.provider_id))
            }
        };
        let status = match provider.status(&job) {
            Ok(s) => s,
            Err(e) => return Response::error(&e),
        };
        let mut body = json!({
            "id": job_id,
            "object": modality.as_str(),
            "status": status.as_str(),
            "model": job.model_id,
        });
        if status == crate::media::JobStatus::Completed {
            if let Ok(asset) = provider.fetch(&job) {
                body["filename"] = json!(asset.identifier);
            }
        }
        Response::json(200, &body)
    }

    /// `GET /v1/videos/{id}/content`：下载生成的文件。
    pub(crate) fn video_content(&self, job_id: &str) -> Response {
        self.handle_content(job_id, Modality::Video)
    }

    /// `GET /v1/images/{id}/content`：下载生成的图片。
    pub(crate) fn image_content(&self, job_id: &str) -> Response {
        self.handle_content(job_id, Modality::Image)
    }

    fn handle_content(&self, job_id: &str, modality: Modality) -> Response {
        let job = match job_store::get(job_id) {
            Ok(j) => j,
            Err(e) => return Response::error(&e),
        };
        if job.modality != modality {
            return Response::json(
                400,
                &ErrorResponse::bad_request(
                    format!(
                        "任务 `{job_id}` 是 {} 生成，不能用 {} 内容接口下载",
                        job.modality.as_str(),
                        modality.as_str()
                    ),
                    None,
                ),
            );
        }
        let provider = match provider_for(&job.provider_id) {
            Some(p) => p,
            None => {
                return Response::error(&crate::media::unknown_provider_error(&job.provider_id))
            }
        };
        let asset = match provider.fetch(&job) {
            Ok(a) => a,
            Err(e) => {
                // 任务未完成：fetch 会返回「尚未完成」，映射为 202。
                return Response::json(
                    202,
                    &json!({"id": job_id, "status": "in_progress", "detail": e.to_string()}),
                );
            }
        };
        match provider.download(&job, &asset) {
            Ok((200, bytes)) => Response {
                status: 200,
                content_type: asset.content_type,
                body: bytes,
                headers: Vec::new(),
            }
            .with_headers(Self::aigc_headers()),
            Ok((status, _)) => Response::json(
                502,
                &json!({"error": format!("provider `{}` 下载返回 {status}", job.provider_id)}),
            ),
            Err(e) => Response::error(&e),
        }
    }
}

/// 从 `x-model` 头、JSON `model` 字段或 multipart `model` 表单取模型提示。
/// 纯协议层解析，不认识任何具体模型或后端。
fn model_hint_from_request(req: &ParsedRequest) -> Option<String> {
    if let Some(h) = req
        .header("x-model")
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return Some(h.to_string());
    }
    let text = String::from_utf8_lossy(&req.body);
    if text.trim_start().starts_with('{') {
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) {
            return v
                .get("model")
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
        }
    }
    // multipart/form-data：匹配 name="model" 表单项，跳过头尾空行取值。
    let needle = b"name=\"model\"";
    let pos = req.body.windows(needle.len()).position(|w| w == needle)?;
    let rest = &req.body[pos + needle.len()..];
    let value_start = rest.windows(4).position(|w| w == b"\r\n\r\n")? + 4;
    let after = &rest[value_start..];
    let line_end = after
        .windows(2)
        .position(|w| w == b"\r\n")
        .unwrap_or(after.len());
    let value = String::from_utf8_lossy(&after[..line_end])
        .trim()
        .to_string();
    (!value.is_empty()).then_some(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_hint_reads_header_json_and_multipart() {
        let mut req = ParsedRequest {
            method: "POST".into(),
            path: "/v1/audio/speech".into(),
            query: String::new(),
            headers: Default::default(),
            body: b"{\"model\":\"kokoro-82m\"}".to_vec(),
        };
        assert_eq!(model_hint_from_request(&req).as_deref(), Some("kokoro-82m"));
        req.headers
            .insert("x-model".into(), "whisper-large-v3-turbo".into());
        assert_eq!(
            model_hint_from_request(&req).as_deref(),
            Some("whisper-large-v3-turbo")
        );
        req.headers.clear();
        req.body = b"--bound\r\nContent-Disposition: form-data; name=\"model\"\r\n\r\nwhisper-large-v3-turbo\r\n--bound--\r\n".to_vec();
        assert_eq!(
            model_hint_from_request(&req).as_deref(),
            Some("whisper-large-v3-turbo")
        );
    }
}
