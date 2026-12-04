//! 内置模型模板：QWEN36_35B_A3B_DEFAULT（独立文件，模型通过文件隔离）。

/// 模板正文（唯一真源）。
pub const TEMPLATE: &str = r#"template: default
model_id: qwen3.6-35b-a3b
engine: strata
source: https://hf-mirror.com/unsloth/Qwen3.6-35B-A3B-GGUF
model: Qwen3.6-35B-A3B-UD-Q4_K_XL.gguf
auxiliary_models:
  - mmproj-F16.gguf (视觉编码器，可选)
family: qwen36
model_quant: ud-q4_k_xl
context: 65536
kv: int8
vision: on
parallel: 1
# ---- GPU 自适应启动参数（gpu_profiles）----
# 键：归一化 GPU 名（精确，优先）或显存档位 12g/24g/32g/48g/80g（向上取档）；default 兜底。
# 值：空格分隔 key=value；未列字段沿用模板顶层值。档位按 int8 KV ≈ 170 KiB/token 推导：
#   12 GiB 卡 KV 预算 ~7.5 GiB → 45056；24 GiB ~17.5 GiB → 106496；32 GiB+ → native 131072 满配。
#   12g 档贴边（11.8/12 GiB），OOM 则回退 40960；P40（Pascal 无 bf16）关 MTP/视觉。
gpu_profiles:
  default: context=65536 parallel=1 kv=int8 mtp=on vision=on
  12g: context=45056 parallel=1 kv=int8 mtp=off vision=off
  24g: context=106496 parallel=1 kv=int8 mtp=on vision=on
  32g: context=131072 parallel=1 kv=int8 mtp=on vision=on
  48g: context=131072 parallel=1 kv=int8 mtp=on vision=on
  80g: context=131072 parallel=2 kv=int8 mtp=on vision=on
  P40: context=106496 parallel=1 kv=int8 mtp=off vision=off
  V100S: context=131072 parallel=1 kv=int8 mtp=on vision=on
alias: qwen3.6-35b-a3b
# Qwen3.6-35B-A3B 档位（~22GB）：
#   - 推荐 3090 24GB / V100S 32GB 节点（三级存储要求 32GB+ 内存、80GB+ SSD）
#   - 相比 Qwen3.8-Flash-Next 125B（83.6GB）更小，适合显存/磁盘受限的节点
#   - API Key 由网关任务级下发（Authorization: Bearer），不裸暴露端口
# GGUF 模型文件下载到 {workdir}/models/qwen36/ud-q4_k_xl/，
# 启动时以 {workdir} 为根目录，发现同量化文件时直接复用，
# 未命中则自动从 HF/ModelScope 拉取。
# ---- 模型规格参数（用于节点选择与评估，去 GGUF 依赖）----
model_params:
  params_b: 35.0
  n_layers: 64
  n_heads: 32
  n_kv_heads: 8
  embedding_dim: 5120
  vocab_size: 151666
  native_context: 131072
  file_size_bytes: 20000000000
# ---- 节点选择所需资源信息（通用推理预估，不绑定具体推理引擎）----
# 分层加载：显存只需覆盖 KV Cache + 热层，24 GiB 即可；内存覆盖全量权重。
resource_vram_bytes: 25769803776
resource_memory_bytes: 34359738368
resource_disk_bytes: 42949672960
"#;


/// 模型标识（与部署页下拉框一致）。
pub const MODEL_ID: &str = "qwen3.6-35b-a3b";
/// 模板槽位。
pub const SLOT: &str = "default";
/// 展示名。
pub const DISPLAY: &str = "default";
/// 该模型全部下载文件的 SHA256（(文件名小写, 哈希)），供 `builtin_file_sha256` 聚合。
pub const HASHES: &[(&str, &str)] = &[
    ("qwen3.6-35b-a3b-ud-q4_k_xl.gguf", "707a55a8a4397ecde0c499d3e68c1ad1d240d1da65826b4949d1043f4450"),
        ("mmproj-f16.gguf", "8971ee4f331ff0a4c609374f32984b3d4e6dc086c0aa35f1d637fad1829e887f")
];


