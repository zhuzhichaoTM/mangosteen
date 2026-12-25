//! 内置模型模板：MiniMax-H3 ComfyUI 7 工作流完整复刻。
//!
//! 本模板不声明 `model:` / `repository:`：权重与引擎全部由内嵌的
//! `deploy-bundle.tar.gz` 自管（详见 `mangosteen-engine::comfyui_bundle`），
//! 对应 10 个权威必需权重 121.72GB + 6 个附加模型，支持同构 UPFS 只读
//! 共享权重库零下载复用；3090 / 4090 均按同一模板部署，由 `h3_launcher.py`
//! 依 CUDA capability 自动选择 triton/eager（sm_86）或 CUDA 全速（sm_89）。
//!
//! `h3_duration` / `h3_accept` 由 CLI `--duration` / `--accept` 覆盖，
//! 经 `ComfyUISchema` 映射为 `--h3-duration N` / `--h3-accept` 交给插件。

pub const TEMPLATE: &str = r#"template: default
model_id: minimax-h3
engine: comfyui
alias: minimax-h3
# 优云智算专属基础镜像：CUDA 13.2 + PyTorch 2.13.0 + Python 3.12
# 平台默认镜像 compshareImage-1t4xyz67cfmh 不带 torch，不可用于 ComfyUI
image_id: compshareImage-1t1vuerl80np
comfyui_port: 8188
comfyui_listen: 0.0.0.0
# 权重由引擎内嵌 bundle 自管（同构 UPFS 复用或下载）
model_provisioning: engine_managed
# 验收时长（5 / 10 / 15 秒）与是否执行 7 工作流全量出片验收
h3_duration: 5
h3_accept: false
# 节点选择所需资源信息（3090 / 4090 均为 24 GiB 显存）
resource_vram_bytes: 25769803776
resource_memory_bytes: 68719476736
# 权重由同构 UPFS 只读外挂卷提供（见 README §11.9），本地系统盘 100 GiB 足够
resource_disk_bytes: 107374182400
"#;

pub const MODEL_ID: &str = "minimax-h3";
pub const SLOT: &str = "default";
pub const DISPLAY: &str = "MiniMax-H3 ComfyUI (7 工作流复刻)";
pub const HASHES: &[(&str, &str)] = &[];
