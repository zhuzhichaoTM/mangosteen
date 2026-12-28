//! 内置模型模板：CosyVoice3-0.5B（零样本音色克隆与中文语音合成）。
//!
//! 由 `audio-service` 引擎插件加载独立 `cosyvoice3-runtime` 载荷与
//! `/model/ModelScope/FunAudioLLM/Fun-CosyVoice3-0.5B-2512` 静态权重，
//! 提供 `/v1/audio/speech` 与 `/v1/audio/speech/clone`；独占端口 8003、
//! 独立 `venv-audio-8003` 与启停脚本，与 Kokoro(8001)/Whisper(8002) 完全隔离。

pub const TEMPLATE: &str = r#"template: default
model_id: cosyvoice3-0.5b
engine: audio-service
alias: cosyvoice3-0.5b
image_id: compshareImage-1t1vuerl80np
audio_task: tts
audio_backend: cosyvoice3
audio_port: 8003
audio_runtime_bundle: cosyvoice3-runtime
source: https://hf-mirror.com
repository: FunAudioLLM/Fun-CosyVoice3-0.5B-2512
model: llm.pt
resource_vram_bytes: 8589934592
resource_memory_bytes: 17179869184
resource_disk_bytes: 12884901888
"#;

pub const MODEL_ID: &str = "cosyvoice3-0.5b";
pub const SLOT: &str = "default";
pub const DISPLAY: &str = "CosyVoice3-0.5B (零样本音色克隆 TTS)";
pub const HASHES: &[(&str, &str)] = &[];
