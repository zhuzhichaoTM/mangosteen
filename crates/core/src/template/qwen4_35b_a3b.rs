//! 内置模型模板：QWEN4_35B_A3B_DEFAULT（独立文件，模型通过文件隔离）。
//!
//! Qwen4-35B-A3B（4bit UD-Q4_K_XL）MoE 模型，strata 引擎三级存储分层加载。
//! 权重 2 分片（GGUF split 规范，llama.cpp/strata 自动识别合并）。

/// 模板正文（唯一真源）。
pub const TEMPLATE: &str = r#"template: default
model_id: qwen4-35b-a3b
engine: strata
source: https://hf-mirror.com/unsloth/Qwen4-35B-A3B-GGUF
model: UD-Q4_K_XL/Qwen4-35B-A3B-UD-Q4_K_XL-00001-of-00002.gguf
auxiliary_models:
  - UD-Q4_K_XL/Qwen4-35B-A3B-UD-Q4_K_XL-00002-of-00002.gguf (分片2/2，n-gram/MTP 层)
  - mmproj-F16.gguf (视觉编码器，可选)
family: qwen4-35b-a3b
model_quant: ud-q4_k_xl
context: 65536
kv: int8
vision: on
parallel: 1
# ---- GPU 自适应启动参数（gpu_profiles）----
# 键：归一化 GPU 名（精确，优先）或显存档位 12g/24g/32g/48g/80g（向上取档）；default 兜底。
# 值：空格分隔 key=value；未列字段沿用模板顶层值。
# 35B 4bit 权重 ~33 GiB，显存只需覆盖 KV + 热层（strata 分层加载），内存覆盖全量权重：
#   8 GiB 卡（2080）：KV 预算极小 → 32768，关视觉/MTP 省显存
#   12 GiB 卡：40960，关视觉/MTP
#   24 GiB+：106496/131072，开 MTP+视觉
gpu_profiles:
  default: context=65536 parallel=1 kv=int8 mtp=on vision=on
  8g: context=32768 parallel=1 kv=int8 mtp=off vision=off
  12g: context=40960 parallel=1 kv=int8 mtp=off vision=off
  24g: context=106496 parallel=1 kv=int8 mtp=on vision=on
  32g: context=131072 parallel=1 kv=int8 mtp=on vision=on
  48g: context=131072 parallel=1 kv=int8 mtp=on vision=on
  80g: context=131072 parallel=2 kv=int8 mtp=on vision=on
  P40: context=106496 parallel=1 kv=int8 mtp=off vision=off
  V100S: context=131072 parallel=1 kv=int8 mtp=on vision=on
alias: qwen4-35b-a3b
# ---- 模型规格参数（用于节点选择与评估，去 GGUF 依赖）----
# 来源：unsloth/Qwen4-35B-A3B-GGUF 官方 README（qwen4exp 架构，混合线性+稀疏注意力）
model_params:
  params_b: 35.0
  n_layers: 40
  n_heads: 16
  n_kv_heads: 2
  embedding_dim: 2048
  vocab_size: 151936
  native_context: 1048576
  file_size_bytes: 36239364384
# ---- 节点选择所需资源信息（通用推理预估，不绑定具体推理引擎）----
# 分层加载：显存只需覆盖 KV Cache + 热层，8 GiB 即可；内存覆盖全量权重（40 GiB 节点）。
resource_vram_bytes: 8589934592
resource_memory_bytes: 42949672960
resource_disk_bytes: 69793218560
"#;


/// 模型标识（与部署页下拉框一致）。
pub const MODEL_ID: &str = "qwen4-35b-a3b";
/// 模板槽位。
pub const SLOT: &str = "default";
/// 展示名。
pub const DISPLAY: &str = "default";
/// 该模型全部下载文件的 SHA256（(文件名小写, 哈希)），供 `builtin_file_sha256` 聚合。
pub const HASHES: &[(&str, &str)] = &[
    ("qwen4-35b-a3b-ud-q4_k_xl-00001-of-00002.gguf", "c70ce391c1a6bb464837e52c5c5648292cb48b7ab38fb01b2238ed0676b97cb8"),
    ("qwen4-35b-a3b-ud-q4_k_xl-00002-of-00002.gguf", "419b93856e79a6f2338160d98d3b6b75042c57786af92c3010405b7b808dc4b4"),
    ("mmproj-f16.gguf", "3805de49141d2695d7d399ec67766b9f9d9b5f7b00050c1f3e78b3793be77ac6"),
];