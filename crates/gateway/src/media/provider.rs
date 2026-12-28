//! 媒体生成 provider 抽象：后端差异的唯一收敛点（军规二）。

use mangosteen_core::MnResult;

use super::model::{GenerationRequest, JobStatus, MediaAsset, MediaJob, Modality};

/// 后端上下文：由网关从部署后端解析出的通用信息，provider 不认识网关内部结构。
#[derive(Debug, Clone)]
pub struct ProviderContext {
    /// 上游服务地址（SSH 隧道映射后的本地 HTTP 地址）。
    pub base_url: String,
    /// 本次请求的模型标识（用于选择工作流 / 权重档位）。
    pub model_id: String,
}

impl ProviderContext {
    pub fn new(base_url: impl Into<String>, model_id: impl Into<String>) -> Self {
        Self {
            base_url: base_url.into(),
            model_id: model_id.into(),
        }
    }
}

/// OpenAI 风格音频端点（协议层标识，不绑定具体后端）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioEndpoint {
    Transcriptions,
    Translations,
    Speech,
}

impl AudioEndpoint {
    /// 上游协议路径。
    pub fn path(self) -> &'static str {
        match self {
            Self::Transcriptions => "/v1/audio/transcriptions",
            Self::Translations => "/v1/audio/translations",
            Self::Speech => "/v1/audio/speech",
        }
    }
}

/// 媒体生成后端统一接口。
///
/// 每个 provider 实现一种后端的 API 形态（节点图 / 云 API / 其它）。
/// 网关 handler 只调用这四个方法，不认识任何具体后端。
pub trait MediaProvider: Send + Sync + std::fmt::Debug {
    /// provider 标识（引擎 descriptor 的 `media_provider` 指向它）。
    fn id(&self) -> &'static str;

    /// 支持的模态。
    fn modalities(&self) -> &'static [Modality];

    /// 是否支持该模型（默认支持所有；provider 可按 model_id 过滤）。
    fn supports_model(&self, _model_id: &str) -> bool {
        true
    }

    /// 提交生成任务，返回后端外部 id。
    fn submit(
        &self,
        ctx: &ProviderContext,
        modality: Modality,
        req: &GenerationRequest,
    ) -> MnResult<String>;

    /// 查询任务状态。
    fn status(&self, job: &MediaJob) -> MnResult<JobStatus>;

    /// 任务完成后取回媒体资产（文件名 / 对象键 + MIME）。
    fn fetch(&self, job: &MediaJob) -> MnResult<MediaAsset>;

    /// 下载媒体资产字节：返回 (HTTP 状态码, 字节)。
    fn download(&self, job: &MediaJob, asset: &MediaAsset) -> MnResult<(u16, Vec<u8>)> {
        let _ = (job, asset);
        Err(mangosteen_core::MnError::bad_request(format!(
            "provider `{}` 不支持内容下载",
            self.id()
        )))
    }

    /// OpenAI 风格音频端点透传：返回 `(状态码, 响应体, Content-Type)`。
    ///
    /// 音频转写/合成为请求-响应形态（multipart / JSON 进，JSON / 音频二进制出），
    /// 故不经过 `submit`/`status`/`fetch` 异步任务路径；各音频 provider 覆写本方法，
    /// 网关 handler 只按协议端点分派，不认识任何具体后端。
    fn audio_forward(
        &self,
        ctx: &ProviderContext,
        endpoint: AudioEndpoint,
        content_type: &str,
        body: &[u8],
    ) -> MnResult<(u16, Vec<u8>, String)> {
        let _ = (ctx, endpoint, content_type, body);
        Err(mangosteen_core::MnError::bad_request(format!(
            "provider `{}` 不支持音频端点",
            self.id()
        )))
    }
}

/// 内置 provider 静态注册项（与 engine/provider 注册模式同构）。
#[derive(Debug, Clone, Copy)]
pub struct MediaProviderRegistration {
    pub id: &'static str,
    pub factory: fn() -> &'static dyn MediaProvider,
}

/// 按 id 取 provider（未知 id 返回 None，由 handler 明确拒绝）。
pub fn provider_for(id: &str) -> Option<&'static dyn MediaProvider> {
    super::providers::BUILTIN_MEDIA_PROVIDERS
        .iter()
        .find(|r| r.id.eq_ignore_ascii_case(id))
        .map(|r| (r.factory)())
}
