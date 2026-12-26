//! 内置模型模板：QWEN38_FLASH_NEXT_125B_DEFAULT（独立文件，模型通过文件隔离）。

/// 模板正文（唯一真源）。
pub const TEMPLATE: &str = r#"template: default
model_id: qwen3.8-flash-next-125b
engine: strata
source: https://hf-mirror.com/ISTA-DASLab/Qwen3.8-Flash-Next-GSQ-RCO-GGUF
model: IQ2_XS/Qwen3.8-Flash-Next-GSQ-RCO-IQ2_XS-00001-of-00002.gguf, IQ2_XS/Qwen3.8-Flash-Next-GSQ-RCO-IQ2_XS-00002-of-00002.gguf
auxiliary_models:
  - mmproj-Qwen3.8-Flash-Next-BF16.gguf (视觉编码器，可选)
family: qwen
model_quant: iq2_xs
context: 65536
kv: int8
mtp: on
vision: on
parallel: 1
# ---- GPU 自适应启动参数（gpu_profiles）----
# 键：归一化 GPU 名（精确，优先）或显存档位 12g/24g/32g/48g/80g（向上取档）；default 兜底。
# 值：空格分隔 key=value；未列字段沿用模板顶层值。125B 权重 73 GB 全驻内存/SSD，
# 显存只放热缓存 + KV（int8 ≈ 170 KiB/token）：24g 档 KV 预算 ~17.5 GiB → 98304；
# 32 GiB+ → native 131072 满配；64K 红线下 12g 档已移除并由 resource_vram_bytes 排除；
# P40 关 MTP/视觉省热缓存预算。
gpu_profiles:
  default: parallel=1 kv=int8 mtp=on vision=on
  24g: parallel=1 kv=int8 mtp=off vision=off
  32g: parallel=1 kv=int8 mtp=on vision=on
  48g: parallel=1 kv=int8 mtp=on vision=on
  80g: parallel=2 kv=int8 mtp=on vision=on
  P40: parallel=1 kv=int8 mtp=off vision=off
  V100S: parallel=1 kv=int8 mtp=on vision=on
alias: qwen3.8-flash-next-125b
# IQ2_XS 档位（68GB）：
#   - 推荐 3090 24GB / V100S 32GB 节点（三级存储要求 32GB+ 内存、80GB+ SSD）
#   - 相比 IQ3_S（83.6GB）更小，适合显存/磁盘受限的节点
#   - API Key 由网关任务级下发（Authorization: Bearer），不裸暴露端口
# GGUF 模型文件下载到 {workdir}/models/IQ2_XS/，
# 启动时以 {workdir} 为根目录，发现同量化文件时直接复用，
# 未命中则自动从 HF/ModelScope 拉取。
# ---- 模型规格参数（用于节点选择与评估，去 GGUF 依赖）----
model_params:
  params_b: 125.0
  n_layers: 80
  n_heads: 64
  n_kv_heads: 8
  embedding_dim: 8192
  vocab_size: 151666
  native_context: 131072
  file_size_bytes: 73000000000
# ---- 节点选择所需资源信息（通用推理预估，不绑定具体推理引擎）----
# 分层加载：显存 24 GiB 覆盖 KV + 热层即可；内存 64 GiB 覆盖全量权重。
# int8 KV ≈ 160 KiB/token，64K 需 10 GiB KV + 热层/计算缓冲，12 GiB 卡放不下 → 排除。
# 磁盘：IQ2_XS 权重约 73GB + mmproj 与引擎缓存，按 80 GiB 申报；
# 100G 盘扣 50G 系统/引擎依赖后模型可用仅 50G，归属 139G 扩容档
# （模型可用 89G，需额外付费），由建节点流程统一推导申请。
resource_vram_bytes: 25769803776
resource_memory_bytes: 68719476736
resource_disk_bytes: 85899345920
"#;


/// 模型标识（与部署页下拉框一致）。
pub const MODEL_ID: &str = "qwen3.8-flash-next-125b";
/// 模板槽位。
pub const SLOT: &str = "default";
/// 展示名。
pub const DISPLAY: &str = "default";
/// 该模型全部下载文件的 SHA256（(文件名小写, 哈希)），供 `builtin_file_sha256` 聚合。
pub const HASHES: &[(&str, &str)] = &[
    ("qwen3.8-flash-next-gsq-rco-iq2_xs-00001-of-00002.gguf", "92cee27ae5bbadcd732416a0f7a7f0acc092399dbbe8f5a5efa707c2ec0a49d7"),
        ("qwen3.8-flash-next-gsq-rco-iq2_xs-00002-of-00002.gguf", "316b46f3a2dbd68c900f43136ab9449f9dcc3725dfd8c794847c204bc161e113"),
        ("mmproj-qwen3.8-flash-next-bf16.gguf", "b1a82259702816a5330d7bd7607cd9676b11780e79ff7348c21103ff3ce49bd0")
];


