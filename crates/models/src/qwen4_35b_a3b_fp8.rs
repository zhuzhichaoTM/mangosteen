//! 内置模型模板：QWEN4_35B_A3B_FP8（独立文件，模型通过文件隔离）。
//!
//! Qwen/Qwen4-35B-A3B-FP8：多模态 MoE（35B 主参 / 约 3B 激活），
//! FP8 checkpoint 约 60.17GB，由 vLLM 引擎加载（自动识别 FP8 量化元数据，
//! 不传 `--quantization`）。整仓库下载（safetensors 多分片 + 配置文件），
//! 无单文件白名单 → `HASHES` 为空。
//!
//! 资源口径（vLLM 官方 Day-0 配方）：60.17GB 中 GPU 常驻权重 39.7GB，
//! 20.5GB N-gram/PLE 嵌入表由 vLLM 自动放锁页主机内存，故单卡 48GB
//! （RTX 4090-48G，SM89）即可承载，不需要 `--cpu-offload-gb`。
//! KV Cache 仅 10 个 QSA 层保留，SM89 用 FP8 KV + FP8 indexer。
//!
//! 版本要求：`qwen4_moe`（PR #71659）未进入 vLLM 0.35.0，需 0.36.0+
//! 或官方 nightly wheel（wheels.vllm.ai/nightly），故模板通过
//! `vllm_requirement` 声明，仅影响本模型、不改变全局 VLLM_MIN_VERSION。
//!
//! 配套 schema：`Qwen4VllmSchema`（template/mod.rs，按 `engine: vllm` 分发）。
//! 权重来源：国内镜像 `hf-mirror.com`（HF 官方为备选，改 `source` 即可）。

/// 模板正文（唯一真源）。
pub const TEMPLATE: &str = r#"template: default
model_id: qwen4-35b-a3b-fp8
engine: vllm
source: https://hf-mirror.com
repository: Qwen/Qwen4-35B-A3B-FP8
image_id: compshareImage-1t4y5aeosple
# Qwen4 MoE 架构（qwen4_moe）需 vLLM >=0.36.0；PyPI 最新 0.35.0 尚未包含，
# 故从官方 nightly 索引安装预发布 wheel（仅本模型生效）。
vllm_requirement: vllm>=0.36.0.dev0
context: 131072
quantization: fp8
max_num_seqs: 16
max_num_batched_tokens: 8192
enable_prefix_caching: on
enable_chunked_prefill: on
gpu_memory_utilization: 0.95
# SM89(Ada) / SM90(Hopper) 上用 FP8 KV + FP8 indexer（2×RTX 4090 实测配方），
# 避免默认精度导致 48GB 单卡 OOM；同时跳过 FlashInfer autotune 缩短冷启动。
kv_cache_dtype: fp8
attention_config_indexer_kv_dtype: fp8
disable_flashinfer_autotune: on
trust_remote_code: on
# vLLM 0.36 原生 Qwen4 工具/推理解析器（WorkBuddy Agent 依赖工具调用）
enable_auto_tool_choice: on
tool_call_parser: qwen4
reasoning_parser: qwen4
alias: qwen4-35b-a3b-fp8
# ---- 模型规格参数（用于节点选择与评估，去权重文件依赖）----
model_params:
  params_b: 35.0
  n_layers: 40
  native_context: 1048576
  file_size_bytes: 64600000000
# ---- 节点选择所需资源信息（vLLM 官方 Day-0 口径）----
# 显存：GPU 常驻 FP8 权重 39.7GB + KV/激活/CUDA graph 余量，48GB 单卡可承载；
#   64K 上下文 + util 0.95 下预算 ~45.6GB。
# 内存：N-gram PLE 嵌入表 20.5GB 放锁页主机内存（不占显存），需 ≥32GB。
# 磁盘：FP8 权重直接读取系统外挂只读卷 `/models`（同构 UPFS 共享
#   权重库），无需本节点下载；本地仅需 ~20 GiB 的 vLLM 依赖与临时缓存。
# 100G 盘档位中系统与 vLLM 依赖约 50G，模型可用 50G，无需扩容付费。
resource_vram_bytes: 51539607552
resource_memory_bytes: 34359738368
resource_disk_bytes: 21474836480
"#;

/// 模型标识（与部署页下拉框一致）。
pub const MODEL_ID: &str = "qwen4-35b-a3b-fp8";
/// 模板槽位。
pub const SLOT: &str = "default";
/// 展示名。
pub const DISPLAY: &str = "default";
/// 该模型全部下载文件的 SHA256（(文件名小写, 哈希)）。
///
/// FP8 整仓库下载（`hf download` 按仓库元数据断点续传），无单文件白名单
/// → 空表。完整性由 huggingface 下载器自身的校验保证。
pub const HASHES: &[(&str, &str)] = &[];
