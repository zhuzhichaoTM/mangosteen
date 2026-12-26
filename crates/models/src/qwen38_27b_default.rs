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
# 值：空格分隔 key=value；未列字段沿用模板顶层值。llama.cpp 全量权重 16 GiB 驻显存，
# KV q8_0 ≈ 170 KiB/token：64K 需约 11.3 GiB KV + 16 GiB 权重 ≈ 28 GiB。
# 64K 上下文红线：12g（8192）/24g（32768）档位已移除并由 resource_vram_bytes 排除。
# 32g 79872；48g+ native 满配；P40（Pascal）q4_0 KV + 关 FA + batch 512。
gpu_profiles:
  default: parallel=1 batch=2048 ubatch=512 cache_k=q8_0 cache_v=q8_0 flash_attn=on gpu_layers=99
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
  file_size_bytes: 16000000000
# ---- 节点选择所需资源信息（通用推理预估，不绑定具体推理引擎）----
# 全量显存驻留：27B Q4_K_M 权重约 16 GiB + KV Cache(q8_0, 65536 ctx) 约 10 GiB；
# 显存必须 ≥24 GiB，推荐 28 GiB 以上；内存 40 GiB 覆盖权重 mmap + 主机侧 KV。
# 磁盘：27B Q4_K_M 权重 ~18GB + llama.cpp 引擎与缓存，按 40 GiB 申报；
# 100G 盘扣 50G 系统/引擎依赖后模型可用 50G，归属 100G 盘档（无需扩容付费）。
resource_vram_bytes: 30064771072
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


