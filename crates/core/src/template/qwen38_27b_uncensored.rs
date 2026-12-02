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
# P1 资源预编码（2026-12-02）：Qwen3.8-27B-Q4_K_M（~16.8 GB 权重）+ mmproj 多模态投影
# + ctx 65536 q8_0 KV + CUDA 激活张量。实测需 ≥28 GiB 显存，P40（24 GiB）
# 跑不动会在 llama-server 启动阶段 cudaMalloc OOM，此处预编码让节点选择器
# 在下载前就淘汰 P40，直选 V100S（32 GiB）或更大卡型。
# 显存：权重 16.8 + mmproj ~1 + KV(q8_0,65536) ~0.5 + compute buffer(保守 4) +
# CUDA/context/激活 ~3 ≈ 27 GiB，取 28 GiB（30064771072 字节）留余量。
# 内存：权重 mmap + KV 主机侧缓存 + CUDA pinned ≈ 40 GiB。
# 磁盘：主模型 16.8 + mmproj ~1 + 引擎包 ~1 + 日志/临时 ≈ 35 GiB。
# 注：模板解析器只认十进制字面量（get_u64 → parse::<u64>），不能写 `28 << 30`。
resource_vram_bytes: 30064771072
resource_memory_bytes: 42949672960
resource_disk_bytes: 37580963840
speculative:
  type: draft-mtp
  draft_n_max: 2
multimodal:
  mmproj: mmproj-Qwen3.8-27B-Uncensored-F16.gguf
alias: qwen3.8-27b-uncensored
# 注：本模板**不使用外置草稿模型**。
# 主权重 GGUF 自带 Qwen3.8 原生内嵌 MTP 头，只传 --spec-type draft-mtp
# 即可获得投机解码加速，无需任何额外文件。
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


