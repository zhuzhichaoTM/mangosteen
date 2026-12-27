//! 内置模型模板：QWEN3_0_6B_VLLM_SMOKE（独立文件，模型通过文件隔离）。
//!
//! Qwen/Qwen3-0.6B BF16（~1.5GB）整仓库，由 vLLM 引擎加载，用于 vLLM
//! 部署链路的端到端冒烟测试（节点配置→引擎探测/安装→整仓库下载→拉起→
//! `/health`→SSH 隧道→`/v1` 推理）。2026-12-07 在 RTX 2080（7.6GiB 实测
//! 可用显存）上完成全链路正向闭环验证，详见
//! `docs/QWEN4-35B-A3B-VLLM-DEPLOYMENT.md` 附录。
//!
//! 配套 schema：`Qwen4VllmSchema`（按 `engine: vllm` 分发，`download_url`
//! 为仓库地址而非 `resolve/main/<file>`）。整仓库下载 → `HASHES` 为空，
//! 完整性由 `hf download` 与 index 分片数终检保证。
//! 未声明 `vllm_requirement`，沿用全局 `VLLM_MIN_VERSION=0.31.0`。
//!
//! 权重来源：国内镜像 `hf-mirror.com`（HF 官方为备选，改 `source` 即可）。
//!
//! 外部 AI 客户端（WorkBuddy / Claude Code）接入适配：`context: 65536`（满足
//! 64K 上下文窗口红线，YaRN 2× 从原生 32768 外推），并启用
//! `enable_auto_tool_choice` + `tool_call_parser: hermes`（vLLM 0.31.0 合法值，
//! Qwen3 通用 function calling 格式），避免带 `tools` / `tool_choice=auto`
//! 的请求返回 400。64K 所需 f16 KV 实测 7.00 GiB（2×28×8×128×2B×65536），
//! 加权重 1.13 GiB 共约 8.12 GiB，3080Ti 12G 实测可驻留（0.85 利用率下
//! KV 可用 8.12 GiB / 75,984 tokens）；resource_vram_bytes 设 12 GiB，
//! 选卡时自动排除 12G 以下无法承载 64K 的 GPU。

/// 模板正文（唯一真源）。
pub const TEMPLATE: &str = r#"template: default
model_id: qwen3-0.6b-vllm-smoke
engine: vllm
source: https://hf-mirror.com
repository: Qwen/Qwen3-0.6B
context: 65536
max_num_seqs: 16
max_num_batched_tokens: 16384
enable_prefix_caching: on
enable_chunked_prefill: on
# 0.6B 冒烟模型跳过 CUDA graph capture / torch.compile，压缩冷启动耗时
enforce_eager: on
gpu_memory_utilization: 0.85
rope_scaling: yarn
rope_factor: 2
rope_orig_ctx: 32768
enable_auto_tool_choice: on
tool_call_parser: hermes
alias: qwen3-0.6b-vllm-smoke
# ---- 模型规格参数（用于节点选择与评估）----
model_params:
  params_b: 0.6
  n_layers: 28
  native_context: 32768
  file_size_bytes: 1500000000
# ---- 资源预算：0.6B BF16 约 1.13GiB + 64K f16 KV 7.00GiB，需 >=12GiB 显存 ----
# 3080Ti 12G 真机实测通过（KV 可用 8.12GiB）；<12G 卡由 min_vram_bytes 排除。
resource_vram_bytes: 12884901888
resource_memory_bytes: 4294967296
# 磁盘：0.6B BF16 权重 ~1.5GB + vLLM 缓存 4 GiB；归属 100G 盘档（无需扩容付费）。
resource_disk_bytes: 4294967296
"#;

/// 模型标识（与部署页下拉框一致）。
pub const MODEL_ID: &str = "qwen3-0.6b-vllm-smoke";
/// 模板槽位。
pub const SLOT: &str = "default";
/// 展示名。
pub const DISPLAY: &str = "default";
/// 整仓库下载（`hf download`），无单文件白名单 → 空表。
pub const HASHES: &[(&str, &str)] = &[];
