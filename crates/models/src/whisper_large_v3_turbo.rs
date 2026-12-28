//! 内置模型模板：Whisper Large v3 Turbo（OpenAI 兼容多语种 ASR）。
//!
//! 由 `audio-service` 引擎插件一键复刻 speaches / faster-whisper 契约：
//! `/v1/audio/transcriptions` 与 `/v1/audio/translations`，权重从
//! `/model/Sinapisai/openai/whisper-large-v3-turbo` 复用（公开卷只读软链，
//! 私有 root-only 卷由引擎侧提权本地拷贝，绝不写共享卷或联网下载）。

pub const TEMPLATE: &str = r#"template: default
model_id: whisper-large-v3-turbo
engine: audio-service
alias: whisper-large-v3-turbo
image_id: compshareImage-1t1vuerl80np
audio_task: asr
audio_backend: whisper
audio_port: 8002
audio_runtime_bundle: audio-runtime
source: https://hf-mirror.com
repository: openai/whisper-large-v3-turbo
model: model.safetensors
resource_vram_bytes: 12884901888
resource_memory_bytes: 17179869184
resource_disk_bytes: 5368709120
"#;

pub const MODEL_ID: &str = "whisper-large-v3-turbo";
pub const SLOT: &str = "default";
pub const DISPLAY: &str = "Whisper Large v3 Turbo (多语种 ASR)";
pub const HASHES: &[(&str, &str)] = &[];
