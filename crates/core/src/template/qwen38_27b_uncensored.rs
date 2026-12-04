//! 内置模型模板：QWEN38_27B_UNCENSORED（独立文件，模型通过文件隔离）。

/// 模板正文（唯一真源）。
pub const TEMPLATE: &str = r#"template: default
model_id: qwen3.8-27b-uncensored
source: https://hf-mirror.com/
repository: JonathanColetti/Qwen3.8-27B-Uncensored-GGUF
model: Qwen3.8-27B-Uncensored-Q4_K_M.gguf
auxiliary_models:
  - mmproj-Qwen3.8-27B-Uncensored-F16.gguf (多模态投影)
context: 65536
gpu_layers: 99
parallel: 1
batch: 2048
ubatch: 512
cache_k: q8_0
cache_v: q8_0
flash_attn: on
image_max_tokens: 1024
mtmd_batch_max_tokens: 512
cache_reuse: 256
jinja: on
metrics: on
# ---- GPU 自适应启动参数（gpu_profiles）----
# 键：归一化 GPU 名（精确，优先）或显存档位 12g/24g/32g/48g/80g（向上取档）；default 兜底。
# 值：空格分隔 key=value；未列字段沿用模板顶层值。与 default 同表（融合 MTP 头不占额外显存，
# 16 GiB 权重 + q8_0 KV ≈ 170 KiB/token）：24g 32768 贴边；32g 79872；48g+ native 满配；
# 12g 部分卸载 28 层；P40 q4_0 KV + 关 FA + batch 512。
gpu_profiles:
  default: context=65536 parallel=1 batch=2048 ubatch=512 cache_k=q8_0 cache_v=q8_0 flash_attn=on gpu_layers=99
  12g: context=8192 parallel=1 batch=512 ubatch=128 cache_k=q8_0 cache_v=q8_0 flash_attn=on gpu_layers=28
  24g: context=32768 parallel=1 batch=1024 ubatch=256 cache_k=q8_0 cache_v=q8_0 flash_attn=on gpu_layers=99
  32g: context=79872 parallel=1 batch=2048 ubatch=512 cache_k=q8_0 cache_v=q8_0 flash_attn=on gpu_layers=99
  48g: context=131072 parallel=1 batch=2048 ubatch=512 cache_k=q8_0 cache_v=q8_0 flash_attn=on gpu_layers=99
  80g: context=131072 parallel=2 batch=4096 ubatch=1024 cache_k=q8_0 cache_v=q8_0 flash_attn=on gpu_layers=99
  P40: context=73728 parallel=1 batch=512 ubatch=128 cache_k=q4_0 cache_v=q4_0 flash_attn=off gpu_layers=99
# ---- 节点选择所需资源信息（通用推理预估，不绑定具体推理引擎）----
# 全量显存驻留：27B Q4_K_M 权重约 16 GiB + KV Cache(q8_0, 65536 ctx) 约 10 GiB；
# 显存必须 ≥24 GiB，推荐 28 GiB 以上；内存 40 GiB 覆盖权重 mmap + 主机侧 KV。
resource_vram_bytes: 30064771072
resource_memory_bytes: 42949672960
resource_disk_bytes: 42949672960
# 注：模板解析器只认十进制字面量（get_u64 → parse::<u64>），不能写 `28 << 30`。
speculative:
  type: draft-mtp
  draft_n_max: 2
multimodal:
  mmproj: mmproj-Qwen3.8-27B-Uncensored-F16.gguf
alias: qwen3.8-27b-uncensored
# ---- 模型规格参数（用于节点选择与评估，去 GGUF 依赖）----
model_params:
  params_b: 27.0
  n_layers: 64
  n_heads: 32
  n_kv_heads: 8
  embedding_dim: 5120
  vocab_size: 151666
  native_context: 131072
  file_size_bytes: 16000000000
# 注：本模板**不使用外置草稿模型**。
# 主权重 GGUF 自带 Qwen3.8 原生内嵌 MTP 头，只传 --spec-type draft-mtp
# 即可获得投机解码加速，无需任何额外文件。
# draft_gpu_layers/draft_cache_k/v 仅适用于外置草稿模型（draft_model_path），
# 内嵌 MTP 头不需要（层数/KV 精度跟随主模型顶层声明）。
"#;


/// 模型标识（与部署页下拉框一致）。
pub const MODEL_ID: &str = "qwen3.8-27b-uncensored";
/// 模板槽位。
pub const SLOT: &str = "default";
/// 展示名（与模板正文首行 `template:` 一致）。
pub const DISPLAY: &str = "default";
/// 该模型全部下载文件的 SHA256（(文件名小写, 哈希)），供 `builtin_file_sha256` 聚合。
pub const HASHES: &[(&str, &str)] = &[
    ("qwen3.8-27b-uncensored-q4_k_m.gguf", "4c5e2db039e9325ac7724c8846c71356a24ad1cdfa28002d73ecb6be645f9675"),
        ("mmproj-qwen3.8-27b-uncensored-f16.gguf", "5ac423f8a29059dc24e51bc6a43e9380dcd57a9347f28b62591e0b3f60b7081c")
];


