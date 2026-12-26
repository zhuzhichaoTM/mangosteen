//! 内置模型模板：QWEN25_05B_DEFAULT（独立文件，模型通过文件隔离）。

/// 模板正文（唯一真源）。
///
/// ## 参数来源原则（2026-11-30 用户裁决）
///
/// 远端推理引擎（llama-server）的**全部启动参数**都来自本文件——
/// 编排层只做解析与透传，不再自行推导。每个参数都要写明理由。
pub const TEMPLATE: &str = r#"template: default
model_id: qwen2.5-0.5b
source: https://hf-mirror.com/Qwen/Qwen2.5-0.5B-Instruct-GGUF
model: qwen2.5-0.5b-instruct-q4_k_m.gguf
context: 262144
gpu_layers: 99
batch: 512
ubatch: 128
# RoPE 外推（YaRN）：原生 32K → 256K，倍率 8。
#   --rope-scaling yarn --rope-scale 8 --yarn-orig-ctx 32768
# 0.5B 小模型在 P40 上 256K @ f16 KV 仅约 4 GiB 显存，24 GiB 卡绰绰有余。
# 短文本会有轻微 perplexity 上升，按场景选用 32K / 256K 两套部署。
rope_scaling: yarn
rope_factor: 8
rope_orig_ctx: 32768
# KV cache 不量化（f16）：
#   - q4_0 的 V cache 在无 Flash Attention 时精度崩塌，长上下文多轮对话
#     输出乱码/直接 EOS（2026-11-30 实测，远端 b11996 静默带病运行，
#     新版 llama-server 直接拒绝启动）。
#   - 0.5B @ 8K ctx 的 f16 KV 仅约 400MB，24GB 显存卡毫无压力。
#   - 显存不足时由估算器沿 DOWNGRADE_CHAIN 自动降档。
cache_k: f16
cache_v: f16
# Flash Attention 显式开启：新版 llama.cpp 对量化 V cache 强制要求 FA；
# 显式声明也避免不同版本默认值差异导致行为不一致。
flash_attn: on
# jinja：启用内置 chat 模板渲染（<|im_start|> 协议）。
# 缺省时 llama-server 对多轮消息的渲染依赖版本默认值，显式开启保证一致。
jinja: on
# cache_reuse：前缀缓存复用窗口（token 数），多轮对话命中前缀时跳过
# 重复 prefill，显著降低 TTFT。512 覆盖典型多轮前缀。
cache_reuse: 512
# ---- GPU 自适应启动参数（gpu_profiles）----
# 键：归一化 GPU 名（精确，优先）或显存档位（向上取档）；default 兜底。
# 0.5B 权重仅 4.7 GB，任何卡全量卸载，native 32768 直接满配；
# 档位表仅示范 default 兜底与 P40 关 FA（旧 CUDA 包）。
gpu_profiles:
  default: parallel=1 batch=512 ubatch=128 cache_k=f16 cache_v=f16 flash_attn=on
  P40: parallel=1 batch=512 ubatch=128 cache_k=f16 cache_v=f16 flash_attn=off
alias: qwen2.5-0.5b
# ---- 模型规格参数（用于节点选择与评估，去 GGUF 依赖）----
model_params:
  params_b: 0.5
  n_layers: 24
  n_heads: 14
  n_kv_heads: 2
  embedding_dim: 896
  vocab_size: 151936
  native_context: 262144
  file_size_bytes: 4683073024
# ---- 节点选择所需资源信息 ----
# 磁盘：0.5B Q4 权重 ~4.4GB + llama.cpp 缓存；100G 盘扣 50G 系统/引擎
# 依赖后模型可用 50G，归属 100G 盘档（无需扩容付费）。
resource_vram_bytes: 6442450944
resource_memory_bytes: 8589934592
resource_disk_bytes: 4683073024
"#;


/// 模型标识（与部署页下拉框一致）。
pub const MODEL_ID: &str = "qwen2.5-0.5b";
/// 模板槽位。
pub const SLOT: &str = "default";
/// 展示名。
pub const DISPLAY: &str = "default";
/// 该模型全部下载文件的 SHA256（（文件名小写, 哈希)），供 `builtin_file_sha256` 聚合。
pub const HASHES: &[(&str, &str)] = &[
    ("qwen2.5-0.5b-instruct-q4_k_m.gguf", "74a4da8c9fdbcd15bd1f6d01d621410d31c6fc00986f5eb687824e7b93d7a9db")
];
