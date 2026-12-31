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
# 值：空格分隔 key=value；未列字段沿用模板顶层值。与 default 同表（融合 MTP 头不占额外显存）。
# 真机口径（V100S，n_ctx_slot=65536，q8_0 KV）：nvidia-smi 实测 19,152 MiB ≈ 18.7 GiB；
# 通用估算器按「全层标准 GQA」公式高估 Qwen3.8 的 KV（估 10.6 GiB、实测约 3 GiB），
# 故以 kv_cache_factor=0.28 校准（10.6×0.28≈2.97 GiB，合计≈18.9 GiB），
# 避免 24G 卡被高估值误判为放不下而错误降档；12g 档仍由 resource_vram_bytes 排除；
# 32g 79872；48g+ native 满配；P40 q4_0 KV + 关 FA + batch 512。
kv_cache_factor: 0.28
gpu_profiles:
  default: parallel=1 batch=2048 ubatch=512 cache_k=q8_0 cache_v=q8_0 flash_attn=on gpu_layers=99
  24g: parallel=1 batch=1024 ubatch=512 cache_k=q8_0 cache_v=q8_0 flash_attn=on gpu_layers=99
  32g: parallel=1 batch=2048 ubatch=512 cache_k=q8_0 cache_v=q8_0 flash_attn=on gpu_layers=99
  48g: parallel=1 batch=2048 ubatch=512 cache_k=q8_0 cache_v=q8_0 flash_attn=on gpu_layers=99
  80g: parallel=2 batch=4096 ubatch=1024 cache_k=q8_0 cache_v=q8_0 flash_attn=on gpu_layers=99
  P40: parallel=1 batch=512 ubatch=128 cache_k=q4_0 cache_v=q4_0 flash_attn=off gpu_layers=99
# ---- 节点选择所需资源信息（真机实测 + 安全余量）----
# Q4_K_M 主权重 16,810,714,528 B ≈ 15.66 GiB（已量化，非 FP16 的 54 GiB）；
# 64K + q8_0 KV 真机实测总占用 19,152 MiB ≈ 18.7 GiB，按 20 GiB 申报留 ~1.3 GiB 余量，
# 24 GiB 卡（P40 / 3090 / 4090 24G）可承载，12 GiB 卡由本门槛排除。
# 内存 40 GiB 覆盖权重 mmap + 主机侧 KV；磁盘 40 GiB（100G 盘档无需扩容付费）。
resource_vram_bytes: 21474836480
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
  file_size_bytes: 16810714528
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


