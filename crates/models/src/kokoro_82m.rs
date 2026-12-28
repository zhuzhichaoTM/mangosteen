//! 内置模型模板：Kokoro-82M（OpenAI 兼容轻量 TTS，CPU 可兜底）。
//!
//! 与 `whisper-large-v3-turbo` 共用同一份 `audio-runtime` 内嵌载荷，
//! 通过 `audio_task: tts` 懒加载 Kokoro ONNX，权重从
//! `/model/Sinapisai/hexgrad/kokoro-82m` 只读软链复用。

pub const TEMPLATE: &str = r#"template: default
model_id: kokoro-82m
engine: audio-service
alias: kokoro-82m
image_id: compshareImage-1t1vuerl80np
audio_task: tts
audio_backend: kokoro
audio_port: 8001
audio_runtime_bundle: audio-runtime
source: https://hf-mirror.com
repository: hexgrad/kokoro-82m
model: kokoro-v1.0.onnx
resource_vram_bytes: 2147483648
resource_memory_bytes: 4294967296
resource_disk_bytes: 2147483648
"#;

pub const MODEL_ID: &str = "kokoro-82m";
pub const SLOT: &str = "default";
pub const DISPLAY: &str = "Kokoro-82M (轻量多语种 TTS)";
pub const HASHES: &[(&str, &str)] = &[];
