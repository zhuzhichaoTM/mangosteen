//! 内置模型模板：Qwen-Image-Edit-2511（ComfyUI 中文指令改图与局部重绘）。
//!
//! 权重来自 `/model/ModelScope/Comfy-Org/Qwen-Image-Edit_ComfyUI` 与
//! `/model/ModelScope/Comfy-Org/Qwen-Image_ComfyUI` 三个官方拆包文件只读软链；
//! `qwen-edit-replica-bundle` 独立目录 `ComfyUI-qwen-edit`、独占端口 8191、
//! 独立 `venv-qwen-edit` 与 `--lowvram` 启停脚本，与其它路径完全隔离。

pub const TEMPLATE: &str = r#"template: default
model_id: qwen-image-edit-2511
engine: comfyui
alias: qwen-image-edit-2511
image_id: compshareImage-1t1vuerl80np
comfyui_port: 8191
comfyui_listen: 0.0.0.0
model_provisioning: comfyui_shared
comfyui_bundle: qwen-edit-replica-bundle
comfyui_workflow_pack: qwen-image-edit-2511
source: https://hf-mirror.com
repository: Comfy-Org/Qwen-Image-Edit_ComfyUI
model: split_files/diffusion_models/qwen_image_edit_2511_fp8mixed.safetensors
resource_vram_bytes: 25769803776
resource_memory_bytes: 17179869184
resource_disk_bytes: 32212254720
"#;

pub const MODEL_ID: &str = "qwen-image-edit-2511";
pub const SLOT: &str = "default";
pub const DISPLAY: &str = "Qwen-Image-Edit-2511 ComfyUI (中文指令改图/局部重绘)";
pub const HASHES: &[(&str, &str)] = &[];
