//! 内置模型模板：Z-Image-Turbo（ComfyUI 官方 8~9 步高速中文文生图）。
//!
//! `model_provisioning: comfyui_shared` 走 `/model/ModelScope/Comfy-Org/z_image_turbo`
//! 官方拆包文件只读软链复用（零下载）；`zimage-replica-bundle` 独立目录
//! `ComfyUI-zimage`、独占端口 8190、独立 `venv-zimage` 与启停脚本，
//! 与 H3 视频（8188）、SDXL（8189）及 audio-service 完全隔离。

pub const TEMPLATE: &str = r#"template: default
model_id: z-image-turbo
engine: comfyui
alias: z-image-turbo
image_id: compshareImage-1t1vuerl80np
comfyui_port: 8190
comfyui_listen: 0.0.0.0
model_provisioning: comfyui_shared
comfyui_bundle: zimage-replica-bundle
comfyui_workflow_pack: z-image-turbo
source: https://hf-mirror.com
repository: Comfy-Org/z_image_turbo
model: split_files/diffusion_models/z_image_turbo_bf16.safetensors
resource_vram_bytes: 25769803776
resource_memory_bytes: 17179869184
resource_disk_bytes: 25769803776
"#;

pub const MODEL_ID: &str = "z-image-turbo";
pub const SLOT: &str = "default";
pub const DISPLAY: &str = "Z-Image-Turbo ComfyUI (高速中文文生图)";
pub const HASHES: &[(&str, &str)] = &[];
