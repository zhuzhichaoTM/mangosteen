//! 平台化媒体生成的通用协议模型（OpenAI 风格，不绑定任何后端）。

use serde::{Deserialize, Serialize};

/// 模态：图像 / 视频 / 音频。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Modality {
    Image,
    Video,
    Audio,
}

impl Modality {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Image => "image",
            Self::Video => "video",
            Self::Audio => "audio",
        }
    }
}

/// 通用生成请求（所有 provider 的输入契约）。
///
/// 字段是各后端的**交集**：provider 忽略自己不支持的字段，不认识的请求字段
/// 由各 provider 的 JSON 反序列化容错处理。这样网关协议稳定，后端可自由替换。
#[derive(Debug, Clone, serde::Deserialize)]
pub struct GenerationRequest {
    pub prompt: String,
    #[serde(default)]
    pub negative_prompt: Option<String>,
    /// 首帧（data URL / URL / 后端已上传的文件名）。
    #[serde(default)]
    pub first_frame: Option<String>,
    /// 尾帧（FL2VA）。
    #[serde(default)]
    pub last_frame: Option<String>,
    /// 局部重绘掩码（data URL / URL / 后端已上传的文件名）。
    #[serde(default)]
    pub mask: Option<String>,
    /// 编辑模式（`inpaint` / `edit`），供 provider 选择工作流。
    #[serde(default)]
    pub edit_mode: Option<String>,
    #[serde(default = "default_width")]
    pub width: u32,
    #[serde(default = "default_height")]
    pub height: u32,
    /// 视频时长秒数（图像生成忽略）。
    #[serde(default = "default_duration")]
    pub duration_seconds: f32,
    #[serde(default)]
    pub seed: u64,
    /// 显式采样步数；缺省时保留工作流作者配方（如 Z-Image-Turbo 的 9 步）。
    #[serde(default)]
    pub steps: Option<u32>,
    /// 是否为 1080P 两阶段生成（后端不支持则忽略）。
    #[serde(default)]
    pub upscale_to_1080p: bool,
    /// 图像尺寸字符串（`1024x1024`），图像生成优先用此字段。
    #[serde(default = "default_size")]
    pub size: String,
    /// 可选工作流标识（provider 忽略不支持字段；ComfyUI 用于选 7 条作者工作流）。
    #[serde(default)]
    pub workflow: Option<String>,
}

fn default_width() -> u32 {
    768
}
fn default_height() -> u32 {
    768
}
fn default_duration() -> f32 {
    5.0
}
fn default_size() -> String {
    "1024x1024".to_string()
}

impl GenerationRequest {
    /// 从图像生成请求构造（兼容旧的 `size` 字段）。
    pub fn from_image(
        prompt: String,
        negative: Option<String>,
        size: String,
        seed: u64,
        steps: u32,
    ) -> Self {
        Self {
            prompt,
            negative_prompt: negative,
            first_frame: None,
            last_frame: None,
            mask: None,
            edit_mode: None,
            width: 0,
            height: 0,
            duration_seconds: 0.0,
            seed,
            steps: Some(steps),
            upscale_to_1080p: false,
            size,
            workflow: None,
        }
    }

    /// 解析 `WxH` 尺寸，非法回落 1024x1024。
    pub fn image_size(&self) -> (u32, u32) {
        self.size
            .split_once('x')
            .and_then(|(w, h)| {
                let w = w.trim().parse::<u32>().ok()?;
                let h = h.trim().parse::<u32>().ok()?;
                (w > 0 && h > 0).then_some((w, h))
            })
            .unwrap_or((1024, 1024))
    }
}

/// 提交结果（平台统一，job_id 不透明）。
#[derive(Debug, Clone)]
pub struct SubmitResult {
    /// 网关生成的不透明任务 ID（对外暴露）。
    pub job_id: String,
    /// 后端原始任务 ID（内部保存，不对外）。
    pub external_id: String,
    pub modality: Modality,
    pub model_id: String,
}

/// 任务状态（平台统一）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum JobStatus {
    Queued,
    InProgress,
    Completed,
    Failed,
}

impl JobStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::InProgress => "in_progress",
            Self::Completed => "completed",
            Self::Failed => "failed",
        }
    }
}

/// 已生成的媒体资产（状态查询成功后返回）。
#[derive(Debug, Clone)]
pub struct MediaAsset {
    /// 后端输出文件名或对象键。
    pub identifier: String,
    /// 建议的 MIME 类型。
    pub content_type: String,
}

/// 一次已登记的任务：provider 提交后写入 job_store 的快照。
#[derive(Debug, Clone)]
pub struct MediaJob {
    pub provider_id: String,
    pub external_id: String,
    pub modality: Modality,
    pub model_id: String,
    /// 后端上游地址（提交时确定，查询时精确还原，避免串台）。
    pub base_url: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_size_parsing() {
        let mut req = GenerationRequest::from_image("x".into(), None, "800x600".into(), 0, 20);
        assert_eq!(req.image_size(), (800, 600));
        req.size = "bad".into();
        assert_eq!(req.image_size(), (1024, 1024));
    }

    #[test]
    fn modality_and_status_strings() {
        assert_eq!(Modality::Video.as_str(), "video");
        assert_eq!(Modality::Audio.as_str(), "audio");
        assert_eq!(JobStatus::InProgress.as_str(), "in_progress");
    }
}
