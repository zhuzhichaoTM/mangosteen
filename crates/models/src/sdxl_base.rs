//! 内置模型模板：SDXL Base ComfyUI 一键复刻（文生图 + 图生图基座）。
//!
//! `model_provisioning: comfyui_shared` 走共享卷零下载复用：
//! `/model/comfyui/models` 标准子目录与 `/model/ModelScope|HuggingFace/
//! stabilityai/stable-diffusion-xl-base-1.0` 主权重经引擎插件建只读软链；
//! 平台 `/v1/images/generations` 调用 `WORKFLOW_PACKS` 中的 sdxl-base 工作流；
//! 独占端口 8189、独立目录 `ComfyUI-sdxl` 与 `venv-sdxl`，与 H3 视频（8188）
//! 及 audio-service 语音（8001）完全隔离、互不影响。

pub const TEMPLATE: &str = r#"template: default
model_id: sdxl-base
engine: comfyui
alias: sdxl-base
image_id: compshareImage-1t1vuerl80np
comfyui_port: 8189
comfyui_listen: 0.0.0.0
model_provisioning: comfyui_shared
comfyui_bundle: sdxl-replica-bundle
comfyui_workflow_pack: sdxl-base
source: https://hf-mirror.com
repository: stabilityai/stable-diffusion-xl-base-1.0
model: sd_xl_base_1.0.safetensors
resource_vram_bytes: 12884901888
resource_memory_bytes: 17179869184
resource_disk_bytes: 10737418240
"#;

pub const MODEL_ID: &str = "sdxl-base";
pub const SLOT: &str = "default";
pub const DISPLAY: &str = "SDXL Base ComfyUI (文生图/图生图)";
pub const HASHES: &[(&str, &str)] = &[];
