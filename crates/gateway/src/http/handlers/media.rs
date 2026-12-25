//! 平台化媒体生成 handler（`/v1/videos/*`、`/v1/images/*`）。
//!
//! 本文件**不认识任何具体后端**：只做通用请求解析、provider 选择、任务登记
//! 与响应归一化。ComfyUI / 云视频 API 等差异全部封装在 `crate::media::providers`。

use crate::http::server::*;
use crate::media::{job_store, provider_for, GenerationRequest, Modality, ProviderContext};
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

        let model_hint = req.header("x-model").map(str::to_string);
        let target = match self.backend_for_model(model_hint.as_deref()) {
            Ok(t) => t,
            Err(e) => return Response::error(&e),
        };

        let cfg = self.gateway.config();
        let provider_id = cfg.media.provider_for_model(model_hint.as_deref());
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
            },
            Ok((status, _)) => Response::json(
                502,
                &json!({"error": format!("provider `{}` 下载返回 {status}", job.provider_id)}),
            ),
            Err(e) => Response::error(&e),
        }
    }
}
