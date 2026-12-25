//! 内置模型模板：QWEN4_35B_A3B_FP8（独立文件，模型通过文件隔离）。
//!
//! Qwen/Qwen4-35B-A3B-FP8：多模态 MoE（35B 主参 / 约 3B 激活），
//! FP8 checkpoint 约 60.2GB，由 vLLM 引擎加载（自动识别 FP8 量化元数据，
//! 不传 `--quantization`）。整仓库下载（safetensors 多分片 + 配置文件），
//! 无单文件白名单 → `HASHES` 为空。
//!
//! 注意（2026-12-07 2080 节点实测）：vLLM 0.31.0 的 `--tool-call-parser`
//! 合法值里没有 `qwen4`（argparse 直接拒绝），`--reasoning-parser` 为
//! 自由串但 `qwen4` 未注册——两者都会让启动链路在参数校验阶段失败。
//! 模板先不带 parser 参数保证可启动；工具/推理解析在真机节点上按
//! vLLM 实际支持（如 qwen3_xml）再启用。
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
context: 65536
quantization: fp8
max_num_seqs: 16
max_num_batched_tokens: 8192
enable_prefix_caching: on
enable_chunked_prefill: on
gpu_memory_utilization: 0.92
trust_remote_code: on
# FP8 权重 ~60.2GB > 单卡 48GB：卸载 24GB 权重到 CPU 内存（UVA 零拷贝），
# GPU 侧保留 ~36GB 权重，余量给 KV Cache 与激活；64GB 主机内存可承载。
cpu_offload_gb: 24
alias: qwen4-35b-a3b-fp8
# ---- 模型规格参数（用于节点选择与评估，去权重文件依赖）----
model_params:
  params_b: 35.0
  n_layers: 40
  native_context: 1048576
  file_size_bytes: 64600000000
# ---- 节点选择所需资源信息（vLLM FP8 实测预算）----
# 显存：FP8 权重 ~60GB 超单卡 48GB，通过 cpu_offload_gb: 24 将部分权重
# 卸载到主机内存；util 0.92 下 GPU 预算 ~44GB，KV Cache 按剩余显存分配。
# 内存：N-gram PLE 嵌入表 20.5GB 放锁页主机内存（不占显存），需 ≥32GB。
# 磁盘：FP8 checkpoint ~60GB + vLLM uv 依赖，平台上限 100GB。
resource_vram_bytes: 51539607552
resource_memory_bytes: 34359738368
resource_disk_bytes: 107374182400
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
