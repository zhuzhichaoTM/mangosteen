//! 内置模型模板：QWEN38_27B_DEFAULT（独立文件，模型通过文件隔离）。

/// 模板正文（唯一真源）。
pub const TEMPLATE: &str = r#"template: default
model_id: qwen3.8-27b
source: https://hf-mirror.com/
repository: unsloth/Qwen3.8-27B-GGUF
model: Qwen3.8-27B-UD-Q4_K_M.gguf
auxiliary_models:
  - mmproj-BF16.gguf (多模态投影)
  - MTP/mtp-Qwen3.8-27B-Q4_0.gguf (MTP draft)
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
# 值：空格分隔 key=value；未列字段沿用模板顶层值。
# 真机口径（同架构 Qwen3.8-27B，V100S 64K + q8_0 KV 实测 19,152 MiB ≈ 18.7 GiB）：
# 通用估算器按「全层标准 GQA」高估 KV（估 10.6 GiB、实测约 3 GiB），
# 本模板另有外置 MTP draft（1.28 GiB），按 21 GiB 申报；24g 档位恢复，
# 12g 档由 resource_vram_bytes 排除；32g 79872；48g+ native 满配；
# P40（Pascal）q4_0 KV + 关 FA + batch 512。
gpu_profiles:
  default: parallel=1 batch=2048 ubatch=512 cache_k=q8_0 cache_v=q8_0 flash_attn=on gpu_layers=99
  24g: parallel=1 batch=1024 ubatch=512 cache_k=q8_0 cache_v=q8_0 flash_attn=on gpu_layers=99
  32g: parallel=1 batch=2048 ubatch=512 cache_k=q8_0 cache_v=q8_0 flash_attn=on gpu_layers=99
  48g: parallel=1 batch=2048 ubatch=512 cache_k=q8_0 cache_v=q8_0 flash_attn=on gpu_layers=99
  80g: parallel=2 batch=4096 ubatch=1024 cache_k=q8_0 cache_v=q8_0 flash_attn=on gpu_layers=99
  P40: parallel=1 batch=512 ubatch=128 cache_k=q4_0 cache_v=q4_0 flash_attn=off gpu_layers=99
speculative:
  type: draft-mtp
  draft_model_path: MTP/mtp-Qwen3.8-27B-Q4_0.gguf
  draft_gpu_layers: 99
  draft_n_max: 2
  draft_cache_k: q8_0
  draft_cache_v: q8_0
multimodal:
  mmproj: mmproj-BF16.gguf
alias: qwen3.8-27b
# ---- 模型规格参数（用于节点选择与评估，去 GGUF 依赖）----
model_params:
  params_b: 27.0
  n_layers: 64
  n_heads: 32
  n_kv_heads: 8
  embedding_dim: 5120
  vocab_size: 151666
  native_context: 131072
  file_size_bytes: 16564259744
# ---- 节点选择所需资源信息（真机实测 + 安全余量）----
# Q4_K_M 主权重 16,564,259,744 B ≈ 15.42 GiB（已量化，非 FP16 的 54 GiB）；
# 同架构 64K + q8_0 KV 真机实测总占用 ≈ 18.7 GiB，加外置 MTP draft 1.28 GiB ≈ 20 GiB，
# 按 21 GiB 申报留余量；24 GiB 卡（P40 / 3090 / 4090 24G）可承载，12 GiB 卡排除。
# 内存 40 GiB 覆盖权重 mmap + 主机侧 KV；磁盘 40 GiB（100G 盘档无需扩容付费）。
resource_vram_bytes: 22549329920
resource_memory_bytes: 42949672960
resource_disk_bytes: 42949672960
"#;


/// 模型标识（与部署页下拉框一致）。
pub const MODEL_ID: &str = "qwen3.8-27b";
/// 模板槽位。
pub const SLOT: &str = "default";
/// 展示名。
pub const DISPLAY: &str = "default";
/// 该模型全部下载文件的 SHA256（(文件名小写, 哈希)），供 `builtin_file_sha256` 聚合。
pub const HASHES: &[(&str, &str)] = &[
    ("qwen3.8-27b-ud-q4_k_m.gguf", "1bce504dfecd84153666928a41d8a66706f0158d3a317bc5196b72819d7dc529"),
        ("mmproj-bf16.gguf", "83ee4f4f205fa514161778c41df1ea14144faa0f713510893b63c2395f5c2d53"),
        ("mtp-qwen3.8-27b-q4_0.gguf", "50d9ce5a6da381bbcfb31061cf73df94a90e6faf8efeddee379a9cb8f1501c6e")
];


