//! ComfyUI 媒体生成 provider（MiniMax-H3 7 作者工作流调度）。
//!
//! 所有 ComfyUI 专属知识（`/prompt` / `/history` / `/view`、7 作者工作流、
//! UI→API 转换、时长归一化、图片上传）封闭在本文件、`comfyui_workflow` 与
//! `comfyui_proxy` 内；网关 handler / router / 其它模块不认识 ComfyUI。

use mangosteen_core::{MnError, MnResult};

use crate::comfyui_proxy;
use crate::media::comfyui_workflow;
use crate::media::model::{GenerationRequest, JobStatus, MediaAsset, MediaJob, Modality};
use crate::media::provider::{MediaProvider, ProviderContext};

#[derive(Debug, Default)]
pub struct ComfyUiProvider;

impl MediaProvider for ComfyUiProvider {
    fn id(&self) -> &'static str {
        "comfyui"
    }

    fn modalities(&self) -> &'static [Modality] {
        &[Modality::Image, Modality::Video]
    }

    fn submit(
        &self,
        ctx: &ProviderContext,
        modality: Modality,
        req: &GenerationRequest,
    ) -> MnResult<String> {
        let base = ctx.base_url.trim_end_matches('/');
        // 图像且带掩码 / 编辑模式 / 参考图时，在所属模型包内选择局部重绘或图生图；
        // H3 视频链路保持原选择。
        let workflow_hint = if modality == Modality::Image && req.workflow.is_none() {
            if req.mask.is_some() || req.edit_mode.as_deref() == Some("inpaint") {
                Some("inpaint")
            } else if req.first_frame.is_some()
                || req.last_frame.is_some()
                || req.edit_mode.as_deref() == Some("edit")
            {
                Some("i2i")
            } else {
                None
            }
        } else {
            req.workflow.as_deref()
        };
        let workflow_id = comfyui_workflow::select_workflow(&ctx.model_id, workflow_hint);
        let first = stage_image(base, req.first_frame.as_deref(), "first")?;
        let last = stage_image(base, req.last_frame.as_deref(), "last")?;
        let mask = stage_image(base, req.mask.as_deref(), "mask")?;
        let mut effective = req.clone();
        effective.mask = mask;
        let prompt = comfyui_workflow::build_prompt_for(
            base,
            workflow_id,
            &effective,
            first.as_deref(),
            last.as_deref(),
        )?;
        comfyui_proxy::submit_prompt(base, &prompt)
    }

    fn status(&self, job: &MediaJob) -> MnResult<JobStatus> {
        match comfyui_proxy::history_output_filename(&job.base_url, &job.external_id)? {
            Some(_) => Ok(JobStatus::Completed),
            None => Ok(JobStatus::InProgress),
        }
    }

    fn fetch(&self, job: &MediaJob) -> MnResult<MediaAsset> {
        let filename = comfyui_proxy::history_output_filename(&job.base_url, &job.external_id)?
            .ok_or_else(|| MnError::bad_request("任务尚未完成，媒体文件未生成"))?;
        let content_type = if job.modality == Modality::Video {
            "video/mp4".to_string()
        } else {
            crate::http::handlers::comfyui::image_content_type(&filename)
        };
        Ok(MediaAsset {
            identifier: filename,
            content_type,
        })
    }

    fn download(&self, job: &MediaJob, asset: &MediaAsset) -> MnResult<(u16, Vec<u8>)> {
        let path = format!(
            "/view?filename={}&type=output",
            crate::http::handlers::comfyui::urlencode(&asset.identifier)
        );
        comfyui_proxy::http_get_local_bytes(&job.base_url, &path)
    }
}

/// 把首帧 / 尾帧 data URL 上传，返回 ComfyUI input 目录文件名。
fn stage_image(base: &str, value: Option<&str>, slot: &str) -> MnResult<Option<String>> {
    let Some(v) = value else { return Ok(None) };
    if v.starts_with("data:") {
        let (ext, bytes) = comfyui_proxy::decode_data_url(v)?;
        let name = format!("mangosteen_i2v_{slot}.{ext}");
        Ok(Some(comfyui_proxy::upload_image(base, &name, &bytes)?))
    } else {
        Ok(Some(v.to_string()))
    }
}

/// 供注册清单取单例（与 provider.rs 的 factory 签名对接）。
pub fn comfyui_provider() -> &'static dyn MediaProvider {
    use std::sync::OnceLock;
    static INSTANCE: OnceLock<ComfyUiProvider> = OnceLock::new();
    INSTANCE.get_or_init(ComfyUiProvider::default)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comfyui_provider_declares_video_and_image() {
        let p = comfyui_provider();
        assert_eq!(p.id(), "comfyui");
        assert!(p.modalities().contains(&Modality::Video));
        assert!(p.modalities().contains(&Modality::Image));
    }

    #[test]
    fn select_workflow_covers_all_seven_author_workflows() {
        for (id, _, _) in comfyui_workflow::H3_WORKFLOWS {
            let mut req =
                GenerationRequest::from_image("x".into(), None, "1024x1024".into(), 0, 20);
            req.workflow = Some((*id).to_string());
            assert_eq!(
                comfyui_workflow::select_workflow("minimax-h3", req.workflow.as_deref()),
                *id
            );
        }
    }
}
