# Mangosteen 支持模型与部署实现方案全盘梳理（归档）

> 归档日期：2026-12-26 ｜ 基线版本：`Cargo.toml` workspace `0.2.0`
>
> **本文是「当前支持哪些模型、每个模型怎么部署」的单一全景索引**，与代码严格对齐；
> 事实来源以 `crates/models/src/<model>.rs`、`crates/engine/src/descriptors.rs`、
> `crates/orchestration/src/` 与 `crates/gateway/src/` 为准。
> 架构红线见 [`RULES.md`](RULES.md)，设计基线见 [`DESIGN.md`](DESIGN.md)，日常指令见 [`COMMANDS.md`](COMMANDS.md)。
>
> **现状补记（2026-12-28）**：正文保留 2026-12-26 的 9 模型归档快照，便于回溯；
> 此后第 1/2 批一键复刻已合入 `main`，当前基线为 **v0.2.2（workspace `0.2.2`）**，内置模板 **15 个**、已注册引擎插件 **5 个**
> （新增 `audio-service`），其中 **12 个**命中 `/model` 或引擎自管 bundle 实现零下载。
> 新增 6 个媒体模型见 [`README.md`](../README.md)「图像生成/编辑与音频与语音一键复刻」、
> [`scripts/one-click-media/README.md`](../scripts/one-click-media/README.md) 与
> [`ONE-CLICK-REPLICA-TOP3-IMAGE-AND-AUDIO.md`](ONE-CLICK-REPLICA-TOP3-IMAGE-AND-AUDIO.md)：
> `sdxl-base` / `z-image-turbo` / `qwen-image-edit-2511`（ComfyUI，8189–8191）与
> `kokoro-82m` / `whisper-large-v3-turbo` / `cosyvoice3-0.5b`（audio-service，8001–8003）。

---

## 目录

1. [总览：支持矩阵](#一总览支持矩阵)
2. [逐模型规格与部署方案](#二逐模型规格与部署方案)
3. [模板机制：唯一真源与扩展方式](#三模板机制唯一真源与扩展方式)
4. [引擎插件实现方案](#四引擎插件实现方案)
5. [端到端部署流水线](#五端到端部署流水线)
6. [安全与资源约束](#六安全与资源约束)
7. [扩展新模型 / 新引擎的标准路径](#七扩展新模型--新引擎的标准路径)
8. [边界、已知差异与专题文档索引](#八边界已知差异与专题文档索引)

---

## 一、总览：支持矩阵

当前共有 **9 个内置模型模板**（`crates/models/src/` 下含 `pub const MODEL_ID` 的 9 个文件，
由 `crates/models/build.rs` 在编译期扫描聚合成 `BUILTIN_TEMPLATES` 与 `MODEL_HASHES`，
槽位均为 `default`）；配套 **4 个已注册引擎插件**
（`BUILTIN_REGISTRATIONS`：llama.cpp / Strata / vLLM / ComfyUI）。

| # | model_id | 引擎 | 权重形态 | 默认上下文 | 资源预编码（显存/内存/磁盘） | 关键能力 | 来源 |
|---|----------|------|----------|-----------|------------------------------|----------|------|
| 1 | `qwen2.5-0.5b` | `llama_cpp` | 单 GGUF Q4_K_M | 262144（YaRN 32K→256K） | 6 / 8 / 4.36 GiB | f16 KV、FA、YaRN、jinja、前缀缓存复用 | 内置 |
| 2 | `qwen3.8-27b` | `llama_cpp` | GGUF Q4_K_M + mmproj + 外置 MTP draft | 65536（native 131072） | 21 / 40 / 40 GiB | 多模态 + `draft-mtp` 投机解码、q8_0 KV | 内置 |
| 3 | `qwen3.8-27b-uncensored` | `llama_cpp` | GGUF Q4_K_M（内嵌 MTP 头）+ mmproj | 65536（native 131072） | 20 / 40 / 40 GiB | 多模态 + 内嵌 MTP（无外置 draft） | 内置 |
| 4 | `qwen3.6-35b-a3b` | `strata` | GGUF UD-Q4_K_XL + mmproj-F16 | 65536（档位 106K–131K） | 24 / 32 / 40 GiB | Strata 三级存储、`int8` KV、MTP、视觉 | 内置 |
| 5 | `qwen3.8-flash-next-125b` | `strata` | GGUF IQ2_XS 双分片 + mmproj-BF16 | 65536（档位 98K–131K） | 24 / 64 / 80 GiB | 125B MoE 分层加载，分片必需 | 内置 |
| 6 | `qwen4-35b-a3b` | `strata` | GGUF UD-Q4_K_XL 双分片 + mmproj-BF16（共享卷命中时只读软链零下载，否则 aria2c 预取） | 65536（档位 106K–131K） | 24 / 40 / 80 GiB | 共享卷零下载 / `.done` 标记 + Strata T2 预处理（EngineManaged） | 内置 |
| 7 | `qwen4-35b-a3b-fp8` | `vllm` | FP8 整仓库（共享卷 `/model` 优先，零下载） | 131072（native 1M） | 48 / 32 / 20 GiB | vLLM nightly、FP8 KV/indexer、工具/推理解析 | 内置 |
| 8 | `minimax-h3` | `comfyui` | 内嵌 bundle 自管 121.72 GB 权重 + 6 附加模型 | 4096（占位，不适用对话上下文） | 24 / 64 / 10 GiB | 7 条作者工作流、音视频生成、UPFS 复用 | 内置 |
| 9 | `qwen3-0.6b-vllm-smoke` | `vllm` | HF 整仓库 Qwen3-0.6B BF16（~1.5 GB） | 65536（YaRN 32K→64K） | 12 / 4 / 4 GiB | vLLM 端到端冒烟测试、WorkBuddy/Claude 双向接入 | 内置 |

**64K 上下文窗口红线 + 显存感知动态扩展（2026-12-26 裁决）**：除 `minimax-h3`（ComfyUI 音视频工作流，非对话 LLM）外，
其余 8 个内置模型的模板顶层 `context` 均 ≥65536；`apply_gpu_profile` 已统一不改 `context`，
`gpu_profiles` 中所有 <65536 的低显存档位（8g/12g/24g 等）已移除，对应显存不足的 GPU 卡由
`resource_vram_bytes` → `SelectionConstraints.min_vram_bytes` 在选卡阶段直接排除，不再静默降档。
若用户通过 `--gpu-model` / 部署弹窗点名的显卡不满足上下文所需显存、内存、磁盘或引擎黑名单约束，
`orchestrator_lifecycle.rs::reject_incompatible_gpu` 在**创建任何云资源之前**主动返回
`MnError::NoViableCandidate`，报错列出具体缺口、按价格升序去重的最多 3 个可行规格及
`--gpu-model <推荐型号>` 重试命令，用户据此重新选择支持该上下文的 GPU 大小；
自动选卡无候选时 `CloudOrchestrator::pick` 同样返回显存/内存/磁盘/价格上限的完整约束说明。

实例选定后由 `provision_download.rs` 调用 `mangosteen_models::auto_context_tier` 按真实显存
（`vram * 0.85` 安全系数）在 `[65536, 131072, 262144]` 中取最大可承载档位：64K 保底，
显存足够自动扩展到 128K / 256K；同时同步 `--max-model-len` / `--context` 与 `--hf-overrides` JSON 中的
`max_position_embeddings` 及 `rope_scaling.factor`（最多 2× native_context，不越界）。用户显式 `--context` 时完全尊重，不自动覆盖。
`qwen3-0.6b-vllm-smoke` 以 YaRN `rope_factor=2` 从原生 32768 外推至 65536，64K f16 KV 实测 7.00 GiB
（2×28×8×128×2B×65536），加权重 1.13 GiB 共约 8.12 GiB；`resource_vram_bytes=12 GiB`，
RTX 3080Ti 12G 真机实测可驻留（0.85 利用率下 KV 可用 8.12 GiB / 75,984 tokens），
自动排除 12G 以下卡（最低价满足卡为 RTX 3080Ti 12G ¥0.700/h）。
另由引擎级 GPU 黑名单（`SelectionConstraints.excluded_gpu_models`）排除 vLLM 0.31.0
内核不支持的 Volta/Pascal 卡（V100S/V100/P40/P100/K80，CC≤7.0，启动报
`CUDA error: no kernel image is available for execution on the device`）。

**Agent 工具调用支持矩阵**：8 个对话模型全部支持 OpenAI/Anthropic `tools` + `tool_choice=auto`：
llama.cpp 3 个靠 `jinja: on` + Qwen chat template 内建工具格式；Strata 3 个由引擎原生支持
（T5 实测 Claude Code Bash 工具调用正常）；vLLM 2 个依赖 `enable_auto_tool_choice: on` +
`tool_call_parser`（Qwen3 用 `hermes`，Qwen4-FP8 用 nightly 的 `qwen4`）。网关 `/v1/messages`
与 `/v1/chat/completions` 均做双向协议转换，`connect agent workbuddy` 写 `supportsToolCall: true`。

资源预编码说明：模板中用 `resource_vram_bytes` / `resource_memory_bytes` /
`resource_disk_bytes` 写死「已知事实」，部署横幅、节点选择、约束判定读同一份数字；
未写时回落引擎插件估算或 `file_size * 2` 兜底（见 `scheduler.rs::build_cloud_plan`）。

**系统盘档位统一推导（2026-12-26 用户裁决，不做模型特判）**：唯一真源是模板里的
`resource_disk_bytes`。默认节点系统盘 100 GB，其中系统镜像与推理引擎依赖占用约 50 GB，
模型实际可用约 50 GB；超出部分按 39 GB 扩容步长（100 → 139 → 178 …）以
`ceil((需求 − 50) / 39)` 推导，写入 `CloudPlan.requested_disk_size_gb`，
经 `ProviderDriver::create_with_options` 贯穿 `CheckCompShareResourceCapacity` 库存预检与
`CreateCompShareInstance.Disks.0.Size` 创建请求，保证库存口径与创建口径一致。
按 2026-12-27 公共模型库归档，6/9 个内置模型可命中同构 UPFS 只读共享权重卷 `/model`
（`/model/ModelScope|HuggingFace|Sinapisai/<repo>`）：`qwen3-0.6b-vllm-smoke`、
`qwen3.8-27b`、`qwen3.8-27b-uncensored`、`qwen4-35b-a3b`、`qwen4-35b-a3b-fp8`
与引擎自管的 `minimax-h3`，均通过通用零下载探测复用共享权重；`minimax-h3` 与
`qwen4-35b-a3b-fp8` 仅申报本地可写缓存/依赖空间，落在默认 100G 档（见 §5.5）。

| 磁盘档位 | 模型可用空间 | 归属模型（`resource_disk_bytes`） |
|---|---|---|
| 100G（默认，不额外付费） | ~50 GB | `qwen3-0.6b-vllm-smoke` 4 GiB、`qwen2.5-0.5b` 4.36 GiB、`minimax-h3` 10 GiB（`/models` 外挂）、`qwen4-35b-a3b-fp8` 20 GiB（`/models` 外挂）、`qwen3.6-35b-a3b` 40 GiB、`qwen3.8-27b` 40 GiB、`qwen3.8-27b-uncensored` 40 GiB |
| 139G（扩容，额外付费） | ~89 GB | `qwen4-35b-a3b` 80 GiB（Strata 实测需 ~67 GB 可用 + 引擎解包缓存）、`qwen3.8-flash-next-125b` 80 GiB（IQ2_XS 双分片 ~73 GB + mmproj/缓存） |

> `qwen4-35b-a3b-fp8` 早期按整仓库下载申报 100 GiB，已按「复用 `/models` 外挂权重」事实下调为
> 20 GiB；`minimax-h3` 同步下调为 10 GiB。二者不再误触发 139G 扩容计费。

引擎分布：**llama.cpp 3 个、Strata 3 个、vLLM 2 个、ComfyUI 1 个**。
除内置模板外，用户可通过设置页或 `mangosteen models add <模型> --slot <槽位> --file <YAML>`
注册任意自定义 model_id 与模板正文；只有**既不在 `model_whitelist`
又无内置模板**的 model_id 才会明确报错，不会猜默认规格。

---

## 二、逐模型规格与部署方案

### 2.1 `qwen2.5-0.5b`（llama.cpp · 单文件 GGUF）

- 模板：`crates/models/src/qwen25_05b.rs`，schema：`SimpleGgufSchema`。
- 来源：`https://hf-mirror.com/Qwen/Qwen2.5-0.5B-Instruct-GGUF`，主文件 `qwen2.5-0.5b-instruct-q4_k_m.gguf`（约 4.36 GiB，SHA256 已登记）。
- 参数：`context=262144`、`gpu_layers=99`、`batch=512`、`ubatch=128`、`cache_k/v=f16`、`flash_attn=on`、`jinja=on`、`cache_reuse=512`。
- RoPE 外推：`rope_scaling: yarn`、`rope_factor: 8`、`rope_orig_ctx: 32768` → `--rope-scaling yarn --rope-scale 8 --yarn-orig-ctx 32768`。
- `gpu_profiles`：`default` 与 `P40` 两档（P40 关 FA，其余参数一致）；context 恒以模板为准，档位不覆盖。
- 模型规格：`params_b=0.5, n_layers=24, n_heads=14, n_kv_heads=2, embedding_dim=896, vocab_size=151936`。
- 部署示例：`mangosteen deploy qwen2.5-0.5b --gpu-model V100S --watch`。
- 设计要点：f16 KV 是硬约束（q4_0 V cache 在多轮对话中会静默坍缩）；显存不足时由估算器沿 `DOWNGRADE_CHAIN` 降档，而非默认降精度。

### 2.2 `qwen3.8-27b`（llama.cpp · 多模态 + 外置 MTP 投机解码）

- 模板：`crates/models/src/qwen38_27b_default.rs`，schema：`Qwen38Schema`。
- 来源：`https://hf-mirror.com/unsloth/Qwen3.8-27B-GGUF`；主文件 `Qwen3.8-27B-UD-Q4_K_M.gguf`（~16 GiB），辅助文件 `mmproj-BF16.gguf`、`MTP/mtp-Qwen3.8-27B-Q4_0.gguf`（均为可选，`required=false`，3 个文件 SHA256 全登记）。
- 参数：`context=65536`、`gpu_layers=99`、`parallel=1`、`batch=2048`、`ubatch=512`、`cache_k/v=q8_0`、`flash_attn=on`、`image_max_tokens=1024`、`mtmd_batch_max_tokens=512`、`cache_reuse=256`、`jinja=on`、`metrics=on`。
- 投机解码：`speculative.type=draft-mtp`、`speculative.draft_model_path=MTP/mtp-Qwen3.8-27B-Q4_0.gguf`、`draft_gpu_layers=99`、`draft_n_max=2`、`draft_cache_k/v=q8_0`。
- 多模态：`multimodal.mmproj=mmproj-BF16.gguf`。
- `gpu_profiles`：`default / 24g / 32g / 48g / 80g / P40`（12g 档由 `resource_vram_bytes=21 GiB` 在选卡阶段排除；24g 档按 §5.12 真机实测恢复）；P40 用 `q4_0` KV + 关 FA + batch 512，context 恒为 65536。
- 磁盘：`resource_disk_bytes=40 GiB`，归属 100G 盘档。
- 部署示例：`mangosteen deploy qwen3.8-27b --gpu-model RTX3090 --watch`。

### 2.3 `qwen3.8-27b-uncensored`（llama.cpp · 内嵌 MTP 头）

- 模板：`crates/models/src/qwen38_27b_uncensored.rs`，schema：`Qwen38Schema`（与 default 共用解析逻辑）。
- 来源：`https://hf-mirror.com/JonathanColetti/Qwen3.8-27B-Uncensored-GGUF`；主文件 `Qwen3.8-27B-Uncensored-Q4_K_M.gguf` + 辅助 `mmproj-Qwen3.8-27B-Uncensored-F16.gguf`（2 个 SHA256 全登记）。
- 与 default 的差异：**不使用外置草稿模型**，主权重自带 Qwen3.8 原生内嵌 MTP 头；仅声明 `speculative.type=draft-mtp`、`draft_n_max=2`，引擎据此发射 `--spec-type draft-mtp --spec-draft-n-max 2`，层数/KV 精度跟随主模型。
- 其余参数与 `gpu_profiles` 同 default 表；资源预编码 20/40/40 GiB（无外置 draft，比 default 少 1 GiB），归属 100G 盘档。

### 2.4 `qwen3.6-35b-a3b`（Strata · 三级存储 MoE）

- 模板：`crates/models/src/qwen36_35b_a3b.rs`，schema：`QwenFlashNextSchema`。
- 来源：`https://hf-mirror.com/unsloth/Qwen3.6-35B-A3B-GGUF`，主文件 `Qwen3.6-35B-A3B-UD-Q4_K_XL.gguf` + 可选 `mmproj-F16.gguf`（2 个 SHA256 登记）。
- Strata 声明：`engine: strata`、`family: qwen36`、`model_quant: ud-q4_k_xl`、`kv: int8`、`vision: on`、`parallel: 1`、`context: 65536`。
- `gpu_profiles`：`default / 24g / 32g / 48g / 80g / P40 / V100S`（64K 红线后已移除 12g 低显存档位，24 GiB 以下卡由 `resource_vram_bytes=24 GiB` 选卡排除）；P40（Pascal 无 bf16）关 MTP/视觉，context 恒为 65536（实例选定后可按显存自动扩展至 131072/262144）。
- 磁盘：`resource_disk_bytes=40 GiB`，归属 100G 盘档。
- 模型规格：`params_b=35, n_layers=64, n_heads=32, n_kv_heads=8, embedding_dim=5120, native_context=131072`。
- 部署示例：`mangosteen deploy qwen3.6-35b-a3b --gpu-model RTX3090 --watch`。

### 2.5 `qwen3.8-flash-next-125b`（Strata · 双分片 125B MoE）

- 模板：`crates/models/src/qwen38_flash_next_125b.rs`，schema：`QwenFlashNextSchema`。
- 来源：`https://hf-mirror.com/ISTA-DASLab/Qwen3.8-Flash-Next-GSQ-RCO-GGUF`；`model:` 逗号分隔两个分片 `qwen/iq2_xs/IQ2_XS/Qwen3.8-Flash-Next-GSQ-RCO-IQ2_XS-00001-of-00002.gguf` 与 `...00002-of-00002.gguf`，辅助 `qwen/iq2_xs/mmproj-Qwen3.8-Flash-Next-BF16.gguf`（3 个 SHA256 登记）。
- **下载 URL 保留仓库相对路径，落盘名取 basename**；分片 2 作为 `AuxFile.required=true`（下载失败阻断部署），mmproj 为 `required=false`。
- Strata 声明：`family: qwen`、`model_quant: iq2_xs`、`kv: int8`、`mtp: on`、`vision: on`、`parallel: 1`、`context: 65536`。
- `gpu_profiles`：`default / 24g / 32g / 48g / 80g / P40 / V100S`（64K 红线后已移除 12g 低显存档位）；24g 档关 MTP/视觉，context 恒为 65536，显存足够时自动扩展。
- 资源口径：显存仅覆盖专家热缓存 + KV（24 GiB），内存 64 GiB 承载全量权重，磁盘 `resource_disk_bytes=80 GiB` → 归属 **139G 扩容档**（模型可用 ~89G，需额外付费）。

### 2.6 `qwen4-35b-a3b`（Strata · 引擎自管下载 + T2 预处理）

- 模板：`crates/models/src/qwen4_35b_a3b.rs`，schema：`QwenFlashNextSchema`。
- 来源：`https://hf-mirror.com/unsloth/Qwen4-35B-A3B-GGUF`；主文件 `UD-Q4_K_XL/Qwen4-35B-A3B-UD-Q4_K_XL-00001-of-00002.gguf`，`auxiliary_models` 列分片 2（n-gram/MTP 层）与 Strata 实际使用的 `mmproj-BF16.gguf`（3 个 SHA256 登记；分片 1 已按 HF LFS 实值修正为 `df7f699d…`）。
- Strata 声明：`family: qwen4-35b-a3b`、`model_quant: ud-q4_k_xl`、`kv: int8`、`vision: on`、`context: 65536`。
- **所有权特例与下载优化**：`StrataEngine::model_provisioning` 检测到 `--family` 以 `qwen4` 开头时返回 `ModelProvisioning::EngineManaged`。原实现让 `strata launch` 用内置 modelscope 单连接分块器自管下载（无 aria2c 进程、无阶段进度、实测 ~7 MB/s 且整体 30+ 分钟）。现编排层 `download_all_node_models` 对该分支仍走统一 manifest（`aria2c -x16 -s16` + hf-mirror + `.download.ok` + SHA256 强校验），下载完成后由 `StrataEngine::prepare_engine_managed_model` 为每个平铺 GGUF 写 `<file>.done`（内容 `sha256 <hash>`），Strata 启动时识别完成标记直接跳过下载，仅执行 T2 预处理（split / iq_pack / profile）；同时清理历史 quant 子目录与 `.part` 残片。
- **启动参数特例**：`adapt_launch_args` 对 qwen4 no-op（保留 `--family/--model`，不切 `--model-path`）；`model_download_dir` 返回平铺目录 `{workdir}/models/qwen4-35b-a3b`（Strata 0.2.28 布局）。
- `gpu_profiles`：`default / 24g / 32g / 48g / 80g / P40 / V100S`（64K 红线后已移除 8g/12g 低显存档位，24 GiB 以下卡由 `resource_vram_bytes=24 GiB` 选卡排除）；context 恒为 65536，实例选定后按显存自动扩展。
- 资源口径：磁盘 `resource_disk_bytes=80 GiB`（Strata 实测需 ~67 GB 可用空间放权重 + 独立引擎 638MB 解包与缓存）→ 归属 **139G 扩容档**（模型可用 ~89G，需额外付费）。
- 详细实测记录见 [`QWEN4-35B-A3B-STRATA-ADAPTATION.md`](QWEN4-35B-A3B-STRATA-ADAPTATION.md) 与 [`QWEN4-35B-A3B-STRATA-ARCHIVE.md`](QWEN4-35B-A3B-STRATA-ARCHIVE.md)。

### 2.7 `qwen4-35b-a3b-fp8`（vLLM · FP8 整仓库）

- 模板：`crates/models/src/qwen4_35b_a3b_fp8.rs`，schema：`Qwen4VllmSchema`。
- 来源：`https://hf-mirror.com/Qwen/Qwen4-35B-A3B-FP8`；**下载单位是仓库而非文件**，`download_url = source/repository`，`model_file = Qwen4-35B-A3B-FP8`，`aux_files` 为空，`HASHES` 为空（完整性由 `huggingface_hub` 与分片数终检保证）。2026-12-26 起支持直接读取系统外挂只读卷 `/models`（同构 UPFS 共享权重库）复用权重，无需本节点下载。
- 镜像：`image_id: compshareImage-1t4y5aeosple`（预装 torch/vLLM 依赖）；版本要求 `vllm>=0.36.0.dev0`（nightly，仅本模型生效，不抬高全局 `VLLM_MIN_VERSION=0.31.0`）。
- 关键参数：`context=131072`、`max_num_seqs=16`、`max_num_batched_tokens=8192`、`enable_prefix_caching=on`、`enable_chunked_prefill=on`、`gpu_memory_utilization=0.95`、`kv_cache_dtype=fp8`、`attention_config_indexer_kv_dtype=fp8`、`disable_flashinfer_autotune=on`、`trust_remote_code=on`、`enable_auto_tool_choice=on`、`tool_call_parser=qwen4`、`reasoning_parser=qwen4`。FP8 checkpoint 自带量化元数据，**不传 `--quantization`**。
- 资源口径：60.17 GB 中 GPU 常驻权重 39.7 GB、20.5 GB N-gram/PLE 嵌入表自动放锁页主机内存，48 GB 单卡（如 RTX 4090-48G SM89）即可承载；内存 ≥32 GiB，磁盘 `resource_disk_bytes=20 GiB`（仅 vLLM 依赖与临时缓存，权重复用 `/models` 外挂卷）→ 归属 100G 盘档。
- 详细设计见 [`QWEN4-35B-A3B-VLLM-DEPLOYMENT.md`](QWEN4-35B-A3B-VLLM-DEPLOYMENT.md)。

### 2.8 `minimax-h3`（ComfyUI · 7 工作流一键复刻）

- 模板：`crates/models/src/minimax_h3.rs`，schema：`ComfyUISchema`。
- **引擎自管权重**：模板声明 `model_provisioning: engine_managed`，不设 `model:` / `repository:`；权重与 18 个插件全部由编译期内嵌的 `crates/engine/assets/h3-replica/deploy-bundle.tar.gz`（6 MB / 39 文件，SHA256 固化在 `comfyui_bundle.rs`）自管，对应 10 个权威必需权重 121.72 GB + 6 个附加模型，支持同构 UPFS 只读共享权重库 `/models` 零下载复用；磁盘 `resource_disk_bytes=10 GiB`（仅本地可写缓存）→ 归属 100G 盘档。
- 专属镜像：`image_id: compshareImage-1t1vuerl80np`（CUDA 13.2 + PyTorch 2.13.0 + Python 3.12）；远端固定端口 `8188`（descriptor `fixed_port=Some(8188)`），网关经 SSH 隧道映射为 `127.0.0.1:<本地端口>/`。
- CLI 透传：`--duration 5|10|15`（`h3_duration`）与 `--accept`（`h3_accept`）由 CLI 直接覆写模板正文标量，经 schema 变成 `--h3-duration N` / `--h3-accept` 传给插件，零结构体改动。
- `h3_launcher.py` 按 CUDA capability 自动选择 triton/eager（sm_86，3090）或 CUDA 全速（sm_89，4090）；`--accept` 时先拉起 ComfyUI 再跑 7 工作流全量出片验收。
- 部署示例：`mangosteen deploy minimax-h3 --gpu-model RTX3090 --accept --duration 5 --watch`。
- 详细档案见 [`MINIMAX-H3-USAGE.md`](MINIMAX-H3-USAGE.md)、[`MANGOSTEEN-COMFYUI-REPLICA-DESIGN.md`](MANGOSTEEN-COMFYUI-REPLICA-DESIGN.md)、[`MINIMAX-H3-REPLICA-TECHNICAL-ARCHIVE.md`](MINIMAX-H3-REPLICA-TECHNICAL-ARCHIVE.md)。

### 2.9 `qwen3-0.6b-vllm-smoke`（vLLM · 冒烟测试内置模板）

- 模板：`crates/models/src/qwen3_0_6b_vllm_smoke.rs`，`SLOT="default"`，`HASHES=&[]`；`engine: vllm` → `Qwen4VllmSchema` 分发，由 `build.rs` 编译期自动发现（2026-12-26 由 `custom` 槽位 YAML 转正为内置 `default`）。
- 来源：`https://hf-mirror.com/Qwen/Qwen3-0.6B`（整仓库目录，BF16 ~1.5 GB，无 SHA256），落位目录名 `Qwen3-0.6B`，走 `VllmEngine::download_model` 的 `hf download` 整仓库预取（共享模型盘优先）。
- 参数：`context=65536`（YaRN `rope_scaling=yarn` + `rope_factor=2` + `rope_orig_ctx=32768` 从原生 32K 外推到 64K；vLLM 0.31.0 已移除 `--rope-scaling/--rope-scale/--yarn-orig-ctx` CLI 参数，由 `Qwen4VllmSchema` 转成 `--hf-overrides '{"rope_scaling": {...}, "max_position_embeddings": 65536}'` 下发，远端启动脚本对 JSON 做单引号包裹）、`max_num_seqs=16`、`max_num_batched_tokens=16384`、`enable_prefix_caching=on`、`enable_chunked_prefill=on`、`gpu_memory_utilization=0.85`、`enable_auto_tool_choice=on`、`tool_call_parser=hermes`（vLLM 0.31.0 合法值，Qwen3 通用 function calling）、`alias=qwen3-0.6b-vllm-smoke`（→ `--served-model-name`）；未声明 `vllm_requirement`，沿用全局 `VLLM_MIN_VERSION=0.31.0`。
- 模型规格与资源：`params_b=0.6, n_layers=28, native_context=32768, file_size_bytes=1500000000`；预编码显存 12 GiB（`12884901888`，64K f16 KV 实测 7.00 GiB + 权重 1.13 GiB）、内存/磁盘各 4 GiB；显存门槛自动排除 12G 以下不支持 64K 的卡，vLLM 引擎黑名单另排除 V100S 等 CC≤7.0 卡。
- 部署示例：`mangosteen deploy qwen3-0.6b-vllm-smoke --max-price 1.5 --watch`（无需 `models add` 或显式 `--gpu-model`；按 `resource_vram_bytes=12 GiB` 自动选中最低价 RTX 3080Ti 12G ¥0.700/h）。
- **实测定位**：2026-12-07 在 RTX 2080（11 GB 标称 / 7.6 GiB 实测）节点复用实例 `uhost-1ylbgps464y6` 完成 vLLM 全链路正向闭环（`DEPLOY_EXIT=0`），同批实测发现并修复了 5 个集成缺陷，详见 [`QWEN4-35B-A3B-VLLM-DEPLOYMENT.md`](QWEN4-35B-A3B-VLLM-DEPLOYMENT.md) 附录。
- **2026-12-26 内置转正后复验**：全部门禁通过（`fmt` / `clippy -D warnings` / `cargo test --workspace` / release 构建）；`mangosteen models list` 显示 `default [内置]`。在最低价有货节点 `3080Ti/1x12c/32g`（¥0.700/h，实例 `uhost-1zcm45v3m2hj`）完整部署 Ready：命中共享模型盘 `/model/ModelScope/Qwen/Qwen3-0.6B` 跳过下载，vLLM 0.31.0 以 `--served-model-name qwen3-0.6b-vllm-smoke --max-model-len 8192` 启动，远端 `/health` 217s 就绪，`validating` HTTP 200，本地隧道 `127.0.0.1:11438`，`GET /v1/models` 返回 `qwen3-0.6b-vllm-smoke`、`POST /v1/chat/completions` 返回 200 且生成正常；部署 ID `dep-1a2b051d5b0000-qwen3-0.6b-vllm-smoke`。
- **2026-12-26 64K + YaRN + Agent 工具调用真机复验**：在 `3080Ti 12G`（实例 `uhost-1zcm45v3m2hj`）以 `--hf-overrides '{"rope_scaling": {"rope_type": "yarn", "factor": 2, "original_max_position_embeddings": 32768}, "max_position_embeddings": 65536}' --max-model-len 65536 --enable-auto-tool-choice --tool-call-parser hermes` 启动，`/health` 200，`Available KV cache memory: 8.12 GiB`、`GPU KV cache size: 75,984 tokens`（1.16× 并发 64K）；`GET /v1/models` 返回 `max_model_len: 65536`；带 `tools` + `tool_choice=auto` 的请求正确返回 `tool_calls: [get_weather({"city": "北京"})]`、`finish_reason: tool_calls`。同期排除两个真机陷阱：① V100S(CC 7.0) 不被 `torch 2.13+cu130` 内核支持 → 引擎级 GPU 黑名单；② vLLM 0.31.0 已移除 `--rope-scaling/--rope-scale/--yarn-orig-ctx` → 改走 `--hf-overrides`。
- **2026-12-26 正式 Mangosteen 部署 + 网关全链路验收**：清理手工测试残留 `VLLM::EngineCore`（曾占 9966 MiB 导致 `Free memory ... less than desired GPU memory utilization`）后，以 `mangosteen deploy qwen3-0.6b-vllm-smoke --reuse-instance uhost-1zcm45v3m2hj --max-price 1.5 --watch` 部署 Ready（ID `dep-1a2b0d9182a000-qwen3-0.6b-vllm-smoke`，隧道 `127.0.0.1:11438`，网关 `127.0.0.1:11516`）。台账 `cloud.engine.context_size=65536`，`extra_args` 含 `--max-model-len 65536` 与 `--hf-overrides`。经网关实测：`GET /v1/models` 200；普通 `POST /v1/chat/completions` 200；60,014 prompt tokens 长输入 200（确证 64K 窗口）；`tools + tool_choice=auto` 返回 `get_weather({"city": "北京"})`、`finish_reason: tool_calls`；Anthropic `POST /v1/messages` 200；`mangosteen connect agent workbuddy` 写入 `url=http://127.0.0.1:11516/v1`、`maxInputTokens=61440/maxOutputTokens=4096`、`supportsToolCall=true`、`supportsImages=false`、`supportsReasoning=false`，`mangosteen connect agent claude` 写入 `ANTHROPIC_BASE_URL=http://127.0.0.1:11516` 等 env，均用 `gateway.key` 鉴权通过。
- **2026-12-26 台账/摘要显示修复**：`prepare_vendor_node` 末尾用旧 `cloud_plan` 覆盖了 `Scheduler::apply_selection` 回填的 `provider / gpu_model / vram_bytes_per_gpu`，导致台账 `provider=""`、`fallback_trail=[""]`、落位形态丢失 GPU 型号；现显式同步这三个字段。CLI 部署摘要原本展示本机 CPU 保守评估的 `assessment.context_len=8192` 并渲染空降级轨迹，改为云端部署优先展示 `cloud.engine.context_size`（65536），并在云端场景恒显示计费提醒（`crates/cli/src/commands/deploy.rs`）；`models remove` 删除最后一个模板时一并移除空壳白名单条目，避免 `config.toml` 残留过时 `template = "custom"`（`crates/cli/src/commands/models.rs`）。

---

## 三、模板机制：唯一真源与扩展方式

### 3.1 编译期自动发现（新增模型不改框架代码）

`crates/models/build.rs` 扫描 `src/*.rs`，仅纳入含 `pub const MODEL_ID` 的文件，生成 `pub mod`、
`BUILTIN_TEMPLATES: &[(&str, &str, &str, &str)]`（模型 ID、槽位、展示名、正文）与
`MODEL_HASHES: &[(&str, &[(&str, &str)])]`。每个模型文件实现 5 常量契约：

```text
MODEL_ID / SLOT / DISPLAY / TEMPLATE / HASHES
```

`supported_models()` 从 `BUILTIN_TEMPLATES` 去重提取，供 CLI/UI 展示与校验；
`builtin_default_template(model)` 取 `default` 槽位正文，供 CLI 未传模板正文时回落（确保拿到完整 `仓库/resolve/main/` URL）。

### 3.2 五类 Schema 自动选择

`schema_for_text_with_model(model, text)` 按模板正文选解析器（优先级从高到低）：

| 模板声明 / 结构 | Schema | 服务模型 |
|---|---|---|
| `engine: comfyui` | `ComfyUISchema` | `minimax-h3` |
| `engine: vllm` | `Qwen4VllmSchema` | `qwen4-35b-a3b-fp8`、`qwen3-0.6b-vllm-smoke` |
| `engine: strata` | `QwenFlashNextSchema` | `qwen3.6-35b-a3b`、`qwen3.8-flash-next-125b`、`qwen4-35b-a3b` |
| 含 `speculative:` / `multimodal:` 嵌套 | `Qwen38Schema` | `qwen3.8-27b`、`qwen3.8-27b-uncensored` |
| 其余 | `SimpleGgufSchema` | `qwen2.5-0.5b` |

所有 schema 输出统一的 `ModelDeploySpec`（`crates/models/src/lib.rs`），
下游 `build_cloud_plan` / 下载 / 引擎启动只消费该中间表示，不关心模板正文形态。
模板解析采用自研 YAML 子集解析器 `parse_raw`（`key: value`、一层缩进嵌套、`- ` 列表、`#` 注释），
非法行带行号直接报错，不静默忽略写错的字段。

### 3.3 模板字段总表

| 分组 | 字段 | 说明 |
|---|---|---|
| 身份 | `template`、`model_id`、`alias` | 展示名、模型维度、API 模型别名（优先级低于 CLI `--alias`） |
| 来源 | `source`、`repository`、`model`、`auxiliary_models`、`sha256` | 下载站点/仓库/主文件（支持逗号多分片）/辅助清单/主文件哈希；`HASHES` 按 `(model_id, 文件名)` 消歧 |
| 引擎 | `engine`、`image_id`、`vllm_requirement`、`model_provisioning` | 引擎选择、专属镜像、模型级引擎版本要求、下载所有权 |
| 推理 | `context`、`gpu_layers`、`batch`、`ubatch`、`cache_k/v`、`flash_attn`、`threads` | 通用推理参数；`context` 为唯一真源，GPU 档位不得覆盖 |
| 模型专属 | `speculative.*`、`multimodal.*`、`gpu_profiles.*`、`model_params.*`、`resource_*_bytes` | 投机解码、视觉投影、GPU 自适应档位、架构规格、预编码资源 |
| 引擎透传 | Strata：`family/model_quant/kv/mtp/vision/parallel`；vLLM：`max_num_seqs/kv_cache_dtype/...`；ComfyUI：`comfyui_port/comfyui_listen/h3_duration/h3_accept` | 由各自 schema 转成 `extra_args` 后由插件拼成 CLI flags |

### 3.4 GPU 自适应档位（`gpu_profiles`）

- 匹配优先级：**归一化 GPU 精确名 → 显存档位（`12g/24g/32g/48g/80g`，向上取档）→ `default`**；档位之间不继承。
- 覆盖方式：字段层（`batch/ubatch/gpu_layers/threads/flash_attn/cache_k/cache_v`）+ `extra_args` 按 flag 名替换（Strata 用 `--kv/--mtp/--vision/--parallel`，其它引擎用 `--parallel/--ubatch-size/--image-max-tokens/--mtmd-batch-max-tokens/--cache-reuse`），防止跨引擎 flag 污染。
- **不变量**：`context` 恒以模板顶层声明为准（`apply_gpu_profile` 显式不覆盖），用户显式 `--context` 再优先；`apply_gpu_profile_to_plan` 落盘字段。
- 触发时机（`provision_download.rs`）：默认配置显存需求 ≤ 所选 GPU 显存时保留默认配置，放不下才应用档位。

### 3.5 用户自定义模板

- 配置中 `model_whitelist.<model>.templates.<slot>` 保存模板正文；`GatewayBuilder` 启动时把内置模板补进配置，**只补不覆盖用户已定制版本**，并一次性清理历史 `uncensored` slot 残留。
- UI：`GET/PUT/DELETE /api/model-templates`，保存前调用 `mangosteen_models::resolve` 试解析，错误停在写入前。
- CLI：`mangosteen models list` / `add <模型> --slot <槽位> --file <文件>` / `show` / `remove`；部署时 `--template <槽位>` 选择，未指定默认 `default`。
- CLI 模板正文查找顺序：**设置页维护的（用户改过的）→ 内置默认模板**；`--image`、`--duration`、`--accept` 会先覆写模板正文标量再下发。
- `GatewayBuilder::seed_builtin_templates` 只向 `model_whitelist` 补内置模板、不清空自定义模型条目，因此用户导入的自定义模板重启后仍保留；若自定义槽位与内置 `default` 同名，部署时「设置页配置」优先于内置默认，排障时可用 `models remove <模型> --slot <槽位>` 清理旧自定义槽位。

---

## 四、引擎插件实现方案

### 4.1 插件化契约与能力目录

引擎差异全部收敛在 `EnginePlugin`（`crates/engine/src/plugin.rs`）+ `EngineDescriptor`（`descriptors.rs`），
启动时 `install_catalog()` 把自述元数据注册进 core 的 `engine_catalog`，上层按 `EngineId`（`InferenceEngine` 类型别名）查询。
新增引擎 = 新增一个 `impl EnginePlugin` + 导出 `REGISTRATION` + `BUILTIN_REGISTRATIONS` 加一行 + `BUILTIN_DESCRIPTORS` 加一行，core / provider / orchestration / gateway / CLI 零改动。

| 能力 | `llama_cpp` | `strata` | `vllm` | `comfyui` |
|---|---|---|---|---|
| 模型格式 | gguf | gguf | safetensors | safetensors |
| 二进制 | `llama-server` | `strata` | `vllm` | `python` |
| 远端端口 | 8080 | 8080 | 8000 | 8188（fixed） |
| 健康检查路径 | `/v1/models` | `/v1/models` | `/health` | `/system_stats` |
| TLS | 支持（恒启用，自签 CN=`llama-server`） | 不支持（HTTP） | 不支持（HTTP） | 不支持（HTTP） |
| API Key 模式 | `File`（`--api-key-file`，600 文件） | `Env`（`--api-key-env STRATA_API_KEY`） | `File`（600 文件 → `VLLM_API_KEY` env） | `None` |
| 模型路径能力 | `supports_model_path=true` | `false`（自管布局） | `true`（整仓库目录） | `false`（引擎自管） |
| 模型下载所有权 | Framework（manifest） | qwen4=EngineManaged（共享卷命中时只读软链，否则框架 aria2c 预取 + `.done` 标记），其余 Framework | Framework，但覆写 `download_model` 整仓库预取 | Framework，但覆写 `download_model` 执行 bundle install（保 30s 心跳） |
| 共享卷 `/model` 零下载 | 通用探测命中→直接读 `/model` 路径 | 通用探测命中→非 qwen4 直接读 `/model`，qwen4 经 `prepare_shared_model` 建只读软链 | 通用探测命中→`vllm serve /model/.../<repo>`（插件探测兜底） | `install.sh` 内嵌 UPFS 复用逻辑（无 `download_url`，不进通用探测） |
| 引擎安装 | 预编译包（新卡 CUDA 13.2 / P40·V100S 老包） | 官方 `install.sh` → `{workdir}/strata-bin` | 专属镜像预装或 `uv` 安装（常规 ≥0.31.0 / nightly py312 venv） | 内嵌 bundle 上传解包 + `install.sh` |
| 默认镜像 | — | — | `compshareImage-1t4y5aeosple` | 模板 `compshareImage-1t1vuerl80np` |

### 4.2 llama.cpp 插件（`llama_cpp.rs`）

- **启动参数**：`llama_cpp_args` 生成 `--model/--ctx-size/--batch-size/--n-gpu-layers/--cache-type-k/v/--host/--port`，按 plan 追加 `--flash-attn on`、`--mmproj`、`--spec-type`、`--model-draft`、`--n-gpu-layers-draft`、`--spec-draft-type-k/v`、`--alias`，再按 flag 去重合并 `extra_args`（模板参数优先级最高，重复 flag 只保留一次以免警告淹没诊断）。不发射 `--threads`（云端用远端全核）与 `--mmap`（新版参数已变）。
- **引擎就位**：`download_engine` 幂等检查 `{workdir}/bin/llama-server`；P40/V100S 自动切老包（`LLAMA_SERVER_URL_LEGACY_GPU` + 独立 SHA256）；下载器降级链 `aria2c -x8 → aria2c -x2 → wget --continue → curl -fL`（处理 GitHub 二次重定向 404 与 HTML 残片），SHA256 校验；无 URL 时复用镜像/PATH。
- **启动/停止**：`start_llama_server_with_key` 先写远端 `.llama_api_key`（600，stdin 不进 argv）再追加 `--api-key-file`，`setsid nohup` 脱离终端；`stop_on_port` 用 pid 文件 + 端口监听三路并集精确停进程；诊断按错误关键词优先抽取日志行。
- **TLS 与探活**：`--ssl-key-file/--ssl-cert-file` 自签证书 CN=`llama-server`；远端探测 `https://llama-server:<port>/v1/models --insecure --resolve llama-server:<port>:127.0.0.1` + Bearer；本地隧道探测 `https://127.0.0.1:<port>/v1/models`，有钉扎证书时 `--cacert` 强校验。
- **就绪预算**：基类按字节反推参数量分档（<20B 60s / 20–100B 180s / >100B 300s）。

### 4.3 Strata 插件（`strata.rs`）

- **启动**：`strata launch <extra_args> --context <plan.context_size> --port <port> --data-dir <workdir> --yes --no-tui --access local --parallel 1 [--feed <url>] [--api-key-env STRATA_API_KEY]`；剥离模板 `--context`，以 `LocalPlan.context_size` 为唯一真源；`--api-key-env` 保证密钥不进 argv。脚本落盘执行而非 SSH 内联，避免转义问题；幂等检查带 Bearer（防 401 误重启）。
- **引擎安装**：`STRATA_BIN_DIR={workdir}/strata-bin`、`STRATA_DATA_DIR={workdir}/strata-data` 执行官方 install.sh（校验脚本 shebang 与体积），落在 deploy 用户可写目录。
- **存储布局与复用**：`model_download_dir` 按 family/quant 生成 `{workdir}/models/<family>/<quant>`（qwen4 平铺到 `models/qwen4-35b-a3b`）；`adapt_launch_args` 在预下载命中时移除 `--family/--model` 并追加 `--model-path <目录>`（避免 Strata 重新拉几十 GB）；qwen4 分支 no-op 保留 family/model，由 `prepare_engine_managed_model` 为框架 aria2c 预取的每个 GGUF 写 `<file>.done`（`sha256 <hash>`），Strata 识别后跳过内置单连接下载，直接 T2 预处理。命中 `/model` 共享卷时由 `prepare_shared_model` 在平铺目录建立指向只读权重的软链 + `.download.ok`，并复用 `.done` 标记，实现零下载。
- **就绪预算**：主分片 ≥20 GiB 给 1800s（qwen4 全量校验 + T2 预处理 + 分层加载实测 ~7min）并按 30s 切片上报进度；其它沿用基类分档。
- **停止**：`strata launch --stop` + 进程名兜底；`preflight_model_check` 和 `tls_ready` 恒放行/恒 false（自管存储、无 TLS）。

### 4.4 vLLM 插件（`vllm.rs`）

- **启动**：`vllm serve <model_dir> ... --max-model-len <plan.context_size> --served-model-name <alias> --host <bind_host> --port <port>`；`--max-model-len` 统一从 plan 注入；`vllm_args` 白名单过滤 `extra_args`（丢弃 GPU 档位注入的 llama.cpp/Strata flag，避免 argparse 拒绝启动）。
- **引擎准备**：`ensure_python_dev_headers` 用户级解包 `libpython3.X-dev` + `usercustomize.py` 覆盖 sysconfig（Triton/torch.compile JIT 需要 `Python.h`，无 root）；常规要求 ≥0.31.0 经 `uv`（清华源）安装，nightly/预发布用 uv 管理的 CPython 3.12 独立 venv（`vllm-venv312`，wheel 仅 cp311-abi3），全程不用 pip。
- **整仓库预取**：平台共享盘探测已提升为编排层通用前置阶段（§5.5），插件内 `shared_model_probe_script` 作为兜底保留；命中则 `vllm serve /model/.../<repo>` 零下载；否则用 `hf download` 按「镜像 → 官方源」循环回落（防 429 限流，断点续传），幂等短路与终检按 `model.safetensors.index.json` 声明分片数比对非空 `.safetensors` 数量，预算 4 小时。
- **鉴权与探活**：写 `.vllm_api_key`（600）→ 脚本内 `VLLM_API_KEY` env（0.31.0 无 `--api-key-file`）；HTTP `/health`；就绪预算 ≥20 GiB 给 900s，小模型 300s（覆盖 torch.compile + FlashInfer JIT 冷启动）。

### 4.5 ComfyUI 插件（`comfyui.rs` + `comfyui_bundle.rs`）

- **阶段拆分**：`download_engine` 仅上传内嵌 `deploy-bundle.tar.gz`（SHA256 强校验）并解包到 `{workdir}/h3-deploy`，秒级完成（安装阶段无心跳，避免 10 分钟看门狗误杀）；`download_model` 在编排层 30s 心跳保护下执行 `install.sh`（冻结依赖、内核 `d88d77de` + 18 插件精确 commit、`StringFormat` RCE 加固、7 工作流/素材/settings、启停脚本与权重部署），返回 `Some({workdir}/ComfyUI/models)` 短路 manifest 下载；因此刻意声明 `ModelProvisioning::Framework`（`EngineManaged` 分支无心跳）。
- **启停隔离**：`start` 执行 `{workdir}/start.d/YYZS_qi_dong.sh`（`exec h3_launcher.py`），`stop_on_port` 执行 `{workdir}/guan_bi.sh`，仅清理 8188 LISTEN inode 与 `main.py|h3_launcher.py`，不触碰 8080/8000 的推理引擎；`PRESERVE_PLATFORM_SERVICES=1` 保留平台 supervisor 与 `/entrypoint.sh`；平台开机自启 `/start.d` 接管。
- **探活**：HTTP `GET {port}/system_stats`；`probe_local` 与 `probe_ready` 均覆写为 ComfyUI 路径。

### 4.6 网关媒体与协议适配

- 文本推理：网关在 `127.0.0.1:11516` 统一提供 `/v1/models`、`/v1/chat/completions`、`/v1/completions`、`/v1/embeddings`、`/v1/messages`（Anthropic 兼容），经 SSH 隧道转发到 `BackendTarget`；`upstream_models.rs` 动态探测上游 `/v1/models` 实名并缓存重写（解决 Strata `--model-path` 模式实名与 alias 不一致导致的 404）；`runprobe.rs` 5s 一轮经隧道探活，连续 3 轮失败触发隧道自愈重建，状态翻转带迟滞防抖。
- 媒体生成：`descriptor.media_provider = Some("comfyui")` 让 `/v1/videos/generations`、`/v1/images/generations` 路由到 `comfyui` 媒体 provider（7 条作者工作流由 `crates/gateway/src/media/assets/workflows/` 提供，任务台账 + `/v1/videos/{id}`、`/v1/images/{id}/content` 查询下载），框架不认识具体引擎。

---

## 五、端到端部署流水线

### 5.1 分层与调用链

依据 `AGENTS.md` / `RULES.md`（2026-12-08 分层基线）：

```text
platform（唯一最底层：OS 差异 + SSH/远端执行底座 + 基础能力）
   ↑
core（领域类型/估算/方案/配置/台账/下载/量化） ⟂ models（内置模板库，与 core 平级）
   ↑
session
   ↑
engine（引擎插件 + 节点级引擎生命周期） ⟂ provider（云实例供给 + SSH 引导）
   ↑
orchestration（engine_ops 编排接缝 + provision/lifecycle 流水线）
   ↑
gateway（HTTP API + 统一协议 + 媒体 provider + 隧道探活）
   ↑
cli / webui
```

`engine` 与 `provider` 平级互不依赖；两者串联在 `orchestration::engine_ops`：
provider 解析节点状态与 `service_target`，engine 在节点上执行引擎操作。

### 5.2 部署阶段（与进度通道一致）

| 阶段 | 入口 / 主要动作 |
|---|---|
| **Assessing** | `Orchestrator::evaluate`：解析模型元数据、评估资源需求；CLI 先选模板正文（设置页 → 内置默认）并覆写 `--image/--duration/--accept`，带上 `model_id` 与 `config_template_text` |
| **Searching / 选点** | `mangosteen cloud cheapest`（价格序）或 `cloud pick`（价格 40 / 延迟 15 / 库存 30 / 硬件 15 四维打分）；provider 查规格/库存/价格，镜像按四层优先级确定；GPU 型号归一化后在 `apply_selection` 回填 `CloudPlan` |
| **Configuring（prepare）** | `template_plan::spec_from_template` → `mangosteen_models::resolve` → `ModelDeploySpec`；`scheduler::build_cloud_plan` 生成 `CloudPlan`（引擎、资源、端口、下载 URL、辅助清单、任务级 API Key、专属镜像、`engine_download_url` 与按模板推导的 `requested_disk_size_gb`）；provider 引导 deploy 用户与密钥通道、执行引擎包预下载钩子（禁 root SSH 登录放在部署成功后）；按 GPU 应用 `gpu_profiles`；分配本地隧道端口 |
| **Downloading** | `download_all_node_models`：① 先经 `provision_shared_model::try_reuse_shared_model_volume` 探测平台共享卷 `/model`，命中则回写全部路径并短路（零下载，§5.5）；② 再问插件 `model_provisioning` —— `EngineManaged` 先由插件清理旧布局，仍走统一 manifest 用 `aria2c -x16 -s16` 预取权重，完成后再调插件写引擎完成标记（Strata `.done`）；③ 其余分支调用插件覆写的 `download_model`（vLLM 整仓库 / ComfyUI bundle install，附 30s 台账心跳）或通用 manifest（主模型 + 辅助清单，按 `required` 决定失败阻断或跳过）；通用下载由 `RemoteModelDownloader` 多候选 HEAD 测速择优、`.download.ok` + 非空 + GGUF 魔数 + 可选 SHA256 校验，进度按 5% 粒度上报 |
| **Launching** | `commit_cloud_inner`：`adapt_launch_args`（Strata 复用预下载）→ `cloud_launch_config`（`EnginePlugin::launch_config` + API Key 优先级）→ 自定义节点显存预检（仅 `supports_model_path=true`）→ TLS 探测回写台账 → `start_node_engine` → **先远端就绪轮询** `probe_ready`（防隧道空闲被回收；预算按 `effective_model_size` 取远端实测大小，缺失/0 时回落模板声明权重）→ 建本地 SSH 隧道 → 本地隧道健康检查（切片轮询 + 心跳）→ 失败时 `start_diagnostics` + `rollback_failed_cloud` |
| **Validating** | 向 `127.0.0.1:<local_port>/v1/chat/completions` 发对话测试（3 次，60s 超时），不通过只记 warning 不回滚 |
| **Tunneling / Ready** | sshd 加固（部署成功后禁 root 密码/密钥登录，失败仅安全降级）→ 隧道复核 10s → `DeploymentStatus::Ready` → 写回节点信息与 TLS 标记；`runprobe` 接管持续探活 |

镜像四层优先级（`scheduler.rs` + `compshare/driver.rs`）：
**CLI `--image` > 模板 `image_id` > 引擎 capability `default_image_id` > 驱动按 GPU 型号的镜像**
（默认 CUDA 13.2 镜像 `compshareImage-1t4xyz67cfmh`；P40/V100S 老卡回落 `compshareImage-1k99rzcvdg6j`）。

API Key 优先级：`[cloud] api_key` 配置 > 台账 `plan.api_key`（部署计划生成时由 openssl/urandom 生成并持久化）> 临时随机。

### 5.3 系统盘容量推导与节点创建（2026-12-26 统一设计）

```text
模板 resource_disk_bytes
  → scheduler::nominal_disk_size_gb_for（100G 扣 50G 系统/引擎依赖，超出按 39G 步长扩容）
  → CloudPlan.requested_disk_size_gb
  → CloudOrchestrator::create_first_running_with_options
  → ProviderDriver::create_with_options
  → CompshareDriver::create_inner（disk_size_gb 同时传入
      CheckCompShareResourceCapacity 库存预检与 CreateCompShareInstance.Disks.0.Size）
```

驱动侧 `disk_override` 低于配置默认 100G 时忽略，保证不会缩盘；`PlaceholderInstanceParams` 同步携带实际盘容，
避免台账 `spec.disk_bytes` 与真实实例不一致。新增模型只改模板 `resource_disk_bytes`，无需任何模型特判。

### 5.4 共享实例保护与就绪预算修复（2026-12-26 真机暴露并修复）

- **共享实例保护**：`lifecycle_stop.rs::engine_ports_to_check` 收集固定端口 `8080/8081` 与同实例所有活跃部署真实分配的动态引擎端口（如 `8083/8085`）；`stop()` / `stop_service()` 的关机判据改为
  `!busy_ports.is_empty() || !others.is_empty()`——只要同实例还有其它活跃部署记录就绝不 `power_off`。
  修复前硬编码只查 8080/8081，停止任一动态端口部署会误关整台共享实例，连带中断同机其它模型。
  真机验证：停止 `qwen3.6-35b-a3b` 后实例 `uhost-1zcu9yi1ywf0` 保持 `running`，仅端口 8083 推理进程停止。
- **远端端口探测**：`engine/src/node.rs::ports_busy` 在 `ss` / `netstat` 缺失时增加 `/proc/net/tcp` 与 `/proc/net/tcp6` 的 LISTEN (`0A`) 十六进制端口检测，弥补引擎只绑内网 IP 时 `127.0.0.1` 探活失败的漏判。
- **Strata 首启就绪预算**：`provision_commit.rs::effective_model_size` 在 `remote_file_size` 返回 `Ok(0)`（权重尚未下载，`cloud_plan.model_path` 不存在）或 `Err` 时回落到模板声明的 `file_size_bytes`，再兜底 24 GiB；避免就绪预算落到最低档 60s 误杀几十 GB 的首次下载。两处轮询（远端就绪轮询与 health check）口径统一，并补充单测 `effective_model_size_falls_back_when_remote_file_not_downloaded`。

### 5.5 共享模型卷 `/model` 零下载流程（2026-12-27 全引擎通用）

参考 `qwen4-35b-a3b-fp8` 的共享盘命中逻辑，把 `/model` 复用提升为引擎无关的通用前置阶段，避免同一个几十 GB 权重在节点系统盘上重复下载：

```text
download_all_node_models（provision_download.rs）
  └─ provision_shared_model::try_reuse_shared_model_volume
       ├─ shared_model_candidates(download_url)  → /model/ModelScope|HuggingFace|Sinapisai/<owner>/<repo>、/model/<owner>/<repo>
       ├─ mangosteen_engine::shared_model::probe_shared_model（远端 bash 逐文件校验）
       │    ├─ 主文件：-s 非空；整仓库目录：model.safetensors.index.json 分片数与非空 .safetensors 一致
       │    ├─ required 辅助分片：必须全部非空（如 35B 分片2/2、125B 00002）
       │    └─ 可选辅助（mmproj / MTP）：命中则输出路径，缺失不阻断
       ├─ 命中 → apply_shared_model_hit 回写 model_path / engine.model_path / mmproj_path / draft_model_path / auxiliary_downloads
       ├─ 命中 → plugin.prepare_shared_model（Strata qwen4 在 --data-dir 平铺目录建只读软链 + .download.ok/.done；其余引擎默认空实现）
       └─ 上报 Downloading Done 并 return Ok(())：零下载短路
       └─ 未命中 → 原样回落插件下载 / aria2c manifest 链路
```

关键实现文件：

| 文件 | 职责 |
|---|---|
| `crates/engine/src/shared_model.rs` | 仓库标识推导、候选目录生成、远端探测脚本、`SharedModelHit` 解析与 SSH 探测 |
| `crates/engine/src/plugin.rs` | 新增 `SharedModelReadyParams` 与 `EnginePlugin::prepare_shared_model` 默认钩子 |
| `crates/engine/src/strata.rs` | 覆写 `prepare_shared_model`：qwen4 家族只读软链 + 复用 `.done` 标记 |
| `crates/orchestration/src/provision_shared_model.rs` | 编排层入口、路径回写纯函数 `apply_shared_model_hit` 与单测 |
| `crates/orchestration/src/provision_download.rs` | 下载阶段最前置调用，命中即短路 |

**9 个内置模型的可获取与零下载矩阵**（依据 [`COMPSHARE-MODEL-LIBRARY.md`](COMPSHARE-MODEL-LIBRARY.md) 的 732 仓库归档）：

| 模型 | 模型库命中 | 零下载路径 | 回退下载 |
|---|---|---|---|
| `qwen3-0.6b-vllm-smoke` | ✅ `/model/ModelScope/Qwen/Qwen3-0.6B` | `vllm serve /model/.../Qwen3-0.6B` | `hf download` |
| `qwen3.8-27b` | ✅ `/model/ModelScope/unsloth/Qwen3.8-27B-GGUF` | `llama-server --model /model/.../Qwen3.8-27B-UD-Q4_K_M.gguf`（mmproj/MTP 同目录映射） | aria2c manifest |
| `qwen3.8-27b-uncensored` | ✅ `/model/HuggingFace/JonathanColetti/Qwen3.8-27B-Uncensored-GGUF` | `llama-server --model /model/.../Qwen3.8-27B-Uncensored-Q4_K_M.gguf` | aria2c manifest |
| `qwen4-35b-a3b` | ✅ `/model/ModelScope/unsloth/Qwen4-35B-A3B-GGUF` | Strata `--data-dir` 平铺目录建只读软链（含 `UD-Q4_K_XL` 分片2/2） | aria2c 预取 + `.done` |
| `qwen4-35b-a3b-fp8` | ✅ `/model/ModelScope/Qwen/Qwen4-35B-A3B-FP8` | `vllm serve /model/.../Qwen4-35B-A3B-FP8` | `hf download` |
| `minimax-h3` | ✅ `/model/ModelScope/Comfy-Org/MiniMax-H3` | ComfyUI bundle `install.sh` 内嵌 UPFS 复用（无 `download_url`） | 引擎自管 |
| `qwen2.5-0.5b` | ❌ GGUF 仓库未入库 | — | aria2c manifest |
| `qwen3.6-35b-a3b` | ❌ GGUF 仓库未入库 | — | aria2c 预取 + `.done` |
| `qwen3.8-flash-next-125b` | ❌ IQ2_XS 仓库未入库 | — | aria2c 预取 + `.done` |

> 判定口径是**逐文件校验**而非「目录存在即命中」：云端 `/model` 实际挂载内容、可用区与文件清单以节点现场为准；若共享卷缺少模板所需文件（如量化档位不同、可选辅助缺失），自动回落既有下载链路，不静默使用残缺权重。

### 5.6 真机零下载验证与部署时长统计（2026-12-27）

在最便宜可用节点 `compshare · RTX 3080TI 12G · ¥0.700/h · cn-wlcb`
（`3080Ti/1x12c/32g`，实例 `uhost-1zdyspqo9lwy`）上部署 `qwen3-0.6b-vllm-smoke`（vLLM 整仓库分支）：

| 证据项 | 实测结果 |
|---|---|
| 共享卷命中 | `[stage:downloading] 命中平台共享模型卷 /model，跳过权重下载：/model/ModelScope/Qwen/Qwen3-0.6B`，**模型下载阶段耗时 0.6s** |
| 远端文件 | `/model/ModelScope/Qwen/Qwen3-0.6B` 1.5 GiB（含 `model.safetensors` 1.5G）；`/home/deploy/mangosteen/models` 仅 4.0K 空目录 |
| 下载进程 | `pgrep -af "aria2c|hf download|modelscope|python.*download"` 无下载进程 |
| 引擎启动 | `vllm serve /model/ModelScope/Qwen/Qwen3-0.6B ... --max-model-len 65536 --hf-overrides '{"rope_scaling":...}' --enable-auto-tool-choice --tool-call-parser hermes` |
| 接口验证 | `/v1/models` 返回 `root=/model/ModelScope/Qwen/Qwen3-0.6B`、`max_model_len=65536`；对话 200；工具调用 200（生成 `get_weather` 调用）；60014 prompt tokens 长上下文 200 |

**部署时长（指令触发 → 模型可用）**：09:52:06 发出 `deploy` → 10:05:35 台账 `ready`，共 **809 s（13m29s）**；`--watch` 于 10:05:47 退出（821 s）。

| 阶段 | 耗时 | 占比 | 说明 |
|---|---:|---:|---|
| 实例创建（等待 Running + SSH 确认） | 503.4 s | 62% | 云侧创建、SSH 加固、基础包与首次 vLLM pip 安装（冷启动主因） |
| 节点配置（依赖安装 + 引擎准备） | 38.3 s | 5% | 依赖复核与 vLLM 0.31.0 可执行确认 |
| **模型下载（零下载复用）** | **0.6 s** | **0.07%** | 命中 `/model` 即短路，无权重传输 |
| 启动模型（拉引擎 + 健康检查） | 244.3 s | 30% | 拉起 vLLM 16.4 s + 远端 `/health` 就绪轮询 192 s + 健康检查/隧道 30.6 s |
| 前置评估/选点、会话质量评估与状态落盘 | ~22 s | 3% | perf 汇总外开销 |

> 热启动复用已装好 vLLM 的同型实例时，实例创建与引擎安装两段可大幅压缩；零下载把权重获取从数十分钟降至亚秒级。该轮验证按当时口径已销毁实例与磁盘；**2026-12-27 起新口径见 §六：验证完成后只关机不销毁**。

### 5.7 部署耗时代码级剖析与提速方案（2026-12-27）

以 0.6B 冒烟实测 809s 为样本，逐段定位代码位置与根因：

| 阶段 | 实测 | 代码位置 | 根因 |
|---|---:|---|---|
| 实例创建 + SSH 引导 | 503.4 s（62%） | `provision_download.rs:637` → `orchestrator_lifecycle.rs::provision_resources` → `orchestrator_impl.rs::wait_until_running` → `orchestrator_ssh.rs::bootstrap_deploy_target` | ① 平台最高 vLLM 镜像 `compshareImage-1t4y5aeosple` 为 **vLLM v0.25.1**，而 `VLLM_MIN_VERSION=0.31.0`，必须在 `engine_pre_download` 里 `uv pip install --upgrade-package vllm` 拉数 GB torch/CUDA wheel（uv 与腾讯云源已启用，pip 不是瓶颈）；② `wait_until_running` 为防 226619 限频按 **30s** 粒度 describe 轮询；③ bootstrap 串行 12+ 次 SSH；④ `uv cache clean` 清空 wheel 缓存，同型新实例无法复用 |
| 节点配置 | 38.3 s（5%） | `orchestrator_node.rs::prepare_node_environment` + `engine::node::install_engine` + `vllm.rs::ensure_python_dev_headers` | bootstrap 已 apt 装 5 个包，node-config 因缺 `git` 再跑一次 `apt-get update && install` 并升级 curl/wget/tar/perl；`vllm --version` 同步 import 约 10s |
| 模型下载 | 0.6 s | `provision_shared_model.rs` | 命中 `/model` 短路，已达最优 |
| 拉起 vLLM 进程 | 16.4 s | `vllm.rs::start` | 同步 `vllm --version` + `sleep 3` 白等 |
| 远端引擎就绪 | 192 s（24%） | `provision_commit.rs:266` ready-poll（原 5s 间隔） | 0.6B 权重仅 1.5G，加载不是主因；主要是 vLLM 首次 `torch.compile` / Triton JIT + CUDA graph capture；`TORCHINDUCTOR_CACHE_DIR` 默认 `/tmp`，关机即丢 |
| 健康检查 | 30.0 s（4%） | `provision_commit.rs:421` `wait_http_ready_full`（原 2s 间隔） | 远端 `/health` 已 200 后本地隧道仍等待，需补诊断日志进一步定位 |

**已落地提速改动（P0+P1，门禁全绿）**：

| 改动 | 代码 | 预期节省 |
|---|---|---|
| bootstrap 一次装齐下载依赖（含 `git`），消除 node-config 第二次 apt | `orchestrator_ssh.rs::deps_cmd` | ~25–30 s |
| 启动脚本移除同步 `vllm --version`、`sleep 3`→`sleep 1` | `vllm.rs::start` | ~10–14 s |
| 编译缓存持久化到 `$HOME/.cache/mangosteen`（`TORCHINDUCTOR_CACHE_DIR` / `VLLM_CACHE_ROOT` / `XDG_CACHE_HOME`） | `vllm.rs::start` | 同节点重启复用 JIT，数十秒～分钟级 |
| ready-poll 5s→2s、健康检查 2s→1s | `provision_commit.rs` | ~5–10 s |
| 模板新增 `enforce_eager: on` → `--enforce-eager`，0.6B 冒烟模板启用 | `model_schema.rs`、`qwen3_0_6b_vllm_smoke.rs`、`vllm.rs::vllm_flag_kind` | 跳过 CUDA graph capture，预计 60–120 s |

**P2 落地（2026-12-27，消除 503s 冷装）**：

1. **停机实例热启动复用**（零外部依赖、默认生效）：按 §六新口径只关机保留实例与磁盘；`provision_resources` 的 `find_reusable_instance` 按 GPU 型号 + 镜像自动匹配 `Stopped/Created/Starting/Running` 实例，复用分支完全跳过 `bootstrap_deploy_target` 的 12+ 次 SSH、apt 与 `engine_pre_download`，venv / JIT 缓存 / 权重全留在盘上。本轮进一步压缩：

   | 改动 | 代码 | 预期节省 |
   |---|---|---|
   | 单台实例 `wait_until_running` 轮询粒度 30s→8s（新实例批量创建仍 30s 防 226619 限频） | `orchestrator_impl.rs`、`orchestrator_lifecycle.rs` | ~15–22 s |
   | `bootstrap_deploy_target` 增加快速幂等探测：单条 SSH 核验 workdir / `.model_key` / TLS / sshd 加固，全齐直接返回 | `orchestrator_ssh.rs` | ~8–15 s（省 4–5 次 SSH + su 提权） |
   | 已加固实例跳过复用分支的 20s sshd 探活盲等 | `orchestrator_lifecycle.rs` | ~20 s |

2. **vLLM venv 快照下载恢复**（覆盖新建实例 / 换卡型场景）：
   - `[cloud] vllm_venv_snapshot_base_url` 指向预装 vLLM ≥0.31.0 的 venv 快照目录；按 Python 版本自动拼接 `vllm-venv.tar.gz`（稳定版）或 `vllm-venv312.tar.gz`（nightly）。
   - 引擎探测版本不达标时，优先 `curl -fLsS --retry 2 <base>/<venv>.tar.gz | tar -xzf` 恢复到 `$HOME/.local/share/mangosteen`，再校验 `vllm --version`；达标即跳过数 GB wheel 冷装，下载/解压失败自动回落 uv 安装，不阻断部署。
   - 常规 uv 安装成功后，后台 `setsid nohup` 打包当前 venv 到节点 `$HOME/.cache/mangosteen/vllm-snapshots/<venv>.tar.gz`（`GZIP=-1` + 排除 `__pycache__`/`*.pyc`），不阻塞部署；将该文件托管到 HTTP/OSS 并在配置里填入基址，后续新节点即可秒级恢复。
   - 实现位于 `crates/engine/src/vllm_snapshot.rs`（配置字段贯穿 `core::CloudConfig` → `gateway` → `EngineInstallParams` / `EngineDownloadParams` → `vllm.rs`），含本地 `file://` fixture 端到端恢复与幂等单测。

**目标口径**：热启动（复用停机实例）2–4 min；新实例 + venv 快照 5–6 min；纯新实例冷装经 P0+P1 后约 9–10 min。

### 5.8 P2 真机 A/B 验证（2026-12-27）

同一最便宜规格 `compshare · RTX 3080TI 12G · ¥0.700/h · cn-wlcb`、同一模型 `qwen3-0.6b-vllm-smoke`（`/model` 共享卷零下载）两轮对照，完成后均**只关机不销毁**（实例 `uhost-1ze11p7puexv` 保留）：

| 阶段 | 基线（§5.6） | P2 冷启（新建） | P2 热启（复用停机实例） |
|---|---:|---:|---:|
| 实例创建 / 开机 + SSH | 503.4 s | 504.8 s（vLLM 0.25.1→0.31.0 冷装） | **84.5 s** |
| 节点配置 | 38.3 s | 26.0 s | 21.7 s |
| 模型下载（`/model` 零下载） | 0.6 s | 0.5 s | 0.5 s |
| 拉起 vLLM 进程 | 16.4 s | 3.1 s | 3.7 s |
| 远端引擎就绪 | 192 s | **53 s**（`--enforce-eager` 跳过 CUDA graph capture） | **41 s** |
| 健康检查就绪 / 隧道 | 30.6 s | 30.6 s | 30.6 s |
| **指令触发 → 模型可用** | **809 s（13m29s）** | **~727 s（12m07s）** | **223 s（3m43s）** / 复测 226 s（3m46s） |

**结论**：按新口径只关机保留实例后，同型复用的热启动全链路 **3m43s**，远低于 5–6 min 目标；冷启主要耗时仍是镜像 vLLM 0.25.1 与运行要求 0.31.0 的版本落差（504.8s），可通过 venv 快照分发覆盖。

**venv 快照真机验证**：安装成功后后台 `setsid nohup` 自动打包（带 `build.log`），实测 7.8 GiB `vllm-venv` → 3.9 GiB `vllm-venv.tar.gz`，耗时 204 s（3m24s，**不阻塞部署**）；下载解压端由本地 `file://` fixture 端到端单测覆盖，新节点配置 `[cloud] vllm_venv_snapshot_base_url` 托管该包即可跳过 504 s 冷装。

**热启动链路的两处实测修复**：
- `99-mangosteen.conf` 权限 `600 root:root`，deploy 用户无法 `grep` 内容导致快速幂等探测恒判 `incomplete`；改为仅核验文件存在（内容由 bootstrap 幂等覆盖写保证）。
- 复用分支 `deploy_key_target` 在刚开机时可能尚未就绪，20s sshd 探活盲等属于必要兜底，保留；仅对已就绪实例跳过。

**健康检查固定 30.0s 根因（2026-12-27 定位并修复，见 §5.9）**：并非隧道或网关时序问题，而是启动阶段台账心跳线程使用不可中断的 `sleep(30)`，主流程在 `wait_http_ready_full` 秒级返回后 `beat_handle.join()` 必须等满这一轮睡眠；改为 200ms 可中断分片后该阶段降至 <1s。

### 5.9 `qwen2.5-0.5b` 冷部署极致提速：892s → 111s（2026-12-27）

**目标**：从 deploy 指令触发到模型可用（含权重未缓存的 aria2c 下载）端到端 ≤ 5 min（300s）。
同一实例 `uhost-1ze11p7puexv`（compshare · RTX 3080TI 12G · ¥0.700/h · cn-wlcb），
每轮均把远端 `models/` 下 GGUF 移走、停止 `llama-server` 并清理该模型台账，确保是**真冷部署**。

#### 基线根因（`892s / 14m52s`）

| 段落 | 基线耗时 | 根因 |
|---|---:|---|
| 实例创建 | 62.7 s | 复用 running 实例，但 SSH 探测挂死 |
| 节点配置 | 128.9 s | `ssh_exec` 的 `timeout_secs` 参数被丢弃，`c.output()` 无进程级 deadline；`ServerAliveCountMax=4 × 15s = 60s` 静默断链检测叠加 2 次尝试，两条 `test -x` 幂等探测挂死 ~120s |
| 模型下载 | 191.0 s | 469 MiB GGUF 均速 2.45 MiB/s（当时远端链路抖动；同链路复测 aria2c 可达 25 MiB/s） |
| 拉起 llama.cpp | 64.1 s | 启动脚本含模型加载；叠加辅助 SSH |
| 健康检查就绪 | 30.0 s | **台账心跳线程不可中断 `sleep(30)` + 主流程 `beat_handle.join()`**，与隧道/引擎无关 |
| 未计入 perf / 收尾 | 356 s | 两个独立 `DeployPerfTrace` 实例 + 网关恢复隧道 `read_timeout=60s` 空响应等待 |
| 模板评估误判 | — | `file_size_bytes: 4683073024` 比真实 `491400032` 大 10 倍，触发「4.36 GiB / 74.93 bpw」错误告警 |

#### 代码级优化（全部通用，非模型特判）

1. **`crates/platform/src/remote_ssh.rs`**：`ssh_exec` / `ssh_probe` 的 `timeout_secs` 真正生效——
   新增 `spawn_with_deadline`，超时即 kill 并归类为可重试连接中断；超过 2s 的命令打 `[ssh] 慢命令` 诊断。
   *效果：节点配置 128.9s → 3.1s，实例创建 62.7s → 6.6s。*
2. **`crates/orchestration/src/provision_commit.rs` / `provision_download.rs`**：
   两处台账心跳线程改用 200ms 可中断分片等待，`stop` 后 `join()` 最多 200ms。
   *效果：五轮恒定的健康检查 30.0s → 0.2s。*
3. **`crates/orchestration/src/perf.rs`**：进程级统一起点 `PROCESS_START`，所有 `[perf]` 日志打 `+{:.1}s` 与 `epoch`，
   汇总表新增「未覆盖」行并统一按进程起点计算墙钟总计；CLI 与 prepare→commit 切换点打 `wall_marker`。
   *效果：356s 盲区被完整拆分定位。*
4. **`crates/cli/src/commands/deploy.rs`**：网关恢复隧道 `read_timeout` 60s → 8s；收尾成功不再空等。
5. **`crates/models/src/qwen25_05b.rs` 与本机 `config.toml`**：`file_size_bytes` 修正为 `491400032`（469 MiB），
   评估权重 4.36 GiB → 0.46 GiB，消除 bpw 误判告警。

#### 真机 A/B 结果

| 阶段 | 基线 | 优化 A（SSH 超时+计时+网关） | 优化 B（再修心跳 join） |
|---|---:|---:|---:|
| 实例创建（running 复用） | 62.7 s | 7.4 s | **6.6 s** |
| 节点配置 | 128.9 s | 3.3 s | **3.1 s** |
| 模型下载（469 MiB GGUF 冷拉） | 191.0 s | 45.9 s | **40.6 s** |
| 拉起 llama.cpp 进程 | 64.1 s | 33.0 s | **33.1 s** |
| 远端引擎就绪 | 2 s | 0 s | **0 s** |
| 重建隧道 | 2.7 s | 0.1 s | **0.1 s** |
| 健康检查就绪 | 30.0 s | 30.0 s | **0.2 s** |
| 隧道复核 / 会话评估 / Ready | ~35 s | ~15 s | **~10 s** |
| 网关隧道保持 | 60 s 空响应 | 7 s | **6 s** |
| **指令触发 → 模型可用（墙钟）** | **892 s（14m52s）** | **165 s（2m45s）** | **111 s（1m51s）** |

> 如实例处于停机状态需先开机，实测开机 + SSH 约 78.9 s，端到端约 **190 s（3m10s）**，仍在 5 min 内。
> 最终验证：网关 `11516` `/v1/models` 返回 `qwen2.5-0.5b`，`/v1/chat/completions` HTTP 200
> （「你好，我是Qwen，由阿里云开发的AI助手。」，414 tok/s），会话质量评估 HTTP 200。
> 剩余最大项是「拉起 llama.cpp 33.1s」（469 MiB 权重入显存 + 256K YaRN KV 初始化，属真实引擎加载）与
> 下载 40.6s（受远端链路波动，20–46s 区间）；两项合计 ~74s，进一步优化空间已有限。

### 5.10 全新节点 311s 与可靠性优先的五项收口（2026-12-27）

在 V100S（¥1.340/h，3090 缺货降级）上做「当前最便宜可创建节点」全新冷部署，实测 **311s Ready / 319s CLI 退出**，超 5 min 约 11s。
逐项判定收益/成本后，只落地**不牺牲可靠性、且匹配「只关机不销毁 + 反复部署」真实路径**的五项改动：

| 改动 | 位置 | 实测/预期收益 | 可靠性保障 |
|---|---|---:|---|
| 跨可用区并发查询 | `crates/provider/src/compshare/driver.rs` | 前置选点 **18.9s → 7.9s** | scoped 线程按区域顺序回收，列表稳定；单区失败不影响其它区 |
| 网关恢复隧道读超时 8s→3s | `crates/cli/src/commands/deploy.rs` | 收尾 **~8s → ~3s** | 本地回环调用，失败仅告警并提示 `mangosteen ui restart` |
| 同型/兼容停机实例自动优先复用 | `CloudConfig::auto_reuse_stopped_instance`（默认 `true`）、`orchestrator_impl.rs`、`orchestrator_lifecycle.rs` | 同实例热复用 **111s**（全新节点 311s → 约 150s 级节省） | 仅复用满足 `SelectionConstraints`（64K 推导显存下限、GPU 黑名单、模板磁盘档位、价格上限、镜像）的实例，按小时价升序选最便宜；列实例失败自动回落新建 |
| 过滤不支持系统镜像的容器可用区 | `compshare/driver.rs` 并发查询前 | 消除 226603 整次创建失败 | 复用 `ZoneInfo::is_ready_for_deploy("System")` 判据（虚机 + 支持 System 镜像），跳过前打告警日志 |
| SSH host key 钉扎精准替换 | `crates/platform/src/remote_ssh.rs` | 消除进程首次连接无条件清空钉扎文件与全进程 accept-new 降级 | 仅当 `StrictHostKeyChecking=yes` 实际报 host key 校验失败时，按 `[host]:port` 精准删该目标旧条目并备份，仅对该目标 accept-new 重钉扎一次；其它主机钉扎不变 |

**明确不做（收益/成本不划算或前提不成立）**：选点本机短 TTL 缓存（库存 5 min 内剧变，过期缓存反而诱发创建失败）、
引擎包与 apt 镜像/tar 分发（仅全新节点生效，需要托管与驱动兼容维护；真要做应改自定义云镜像预置）、
引擎下载与 apt 并行（被分发方案覆盖且并发提权日志难排查）、GGUF 纳入 `/model` 共享卷（`/model` 当前无 GGUF，需先投数据）、
引擎加载预热与上下文调优（收益 ~10s，触碰 64K 红线风险）、统一计时 trace（epoch 时间戳已够用）。

**配置开关**：`[cloud] auto_reuse_stopped_instance = false` 可关闭自动复用，强制每次新建；
`mangosteen config reset-host-keys` 保留手动全量重置能力（用户主动清空时不受精准自愈影响）。

### 5.11 最便宜节点（P40 ¥0.380/h）冷部署验证与自动复用加固（2026-12-27）

用户要求「选当前最便宜 GPU 节点重新部署 `qwen2.5-0.5b`，验证优化时间 <5 min」。厂商库存在此期间变化：3080TI 存量停机实例开机返回 `226604 无库存`，新创建最便宜规格由 V100S ¥1.340/h 变为 **P40 ¥0.380/h**。

**全新节点实测（P40 ¥0.380/h）**：两轮均成功，但端到端 **328s（5m28s）** 与 **357s（5m57s）**，略超 5 min。耗时构成：实例创建+SSH 引导 220–233s（含 deploy 引导、apt 17.4MB、引擎包下载 67–68s、TLS 证书、host key 钉扎）、节点配置 3–4s、模型下载 47–63s、引擎加载 37s、健康检查 0.2s。与 §5.10 结论一致：全新节点受厂商引导与冷装制约，±30s 波动下不宜为硬压 20–50s 堆分发基建；真实路径应优先复用停机实例。

**本轮真机暴露并修复的 5 处可靠性/策略问题**：

| 问题 | 位置 | 修复 |
|---|---|---|
| 自动复用命中停机实例但开机撞 `226604` 时直接终止部署，跳过其它更便宜的兼容实例 | `orchestrator_lifecycle.rs` | 单个 `'reuse` 标签循环按候选逐个尝试；`226604` 仅 `continue`，账户类错误仍快速失败，全部失败才回落新建 |
| 停机实例 `price=None` 导致排序按实例 ID 而非开机后单价，¥0.700/h 的 3080TI 抢在 ¥0.380/h 的 P40 前 | `orchestrator_impl.rs`、`orchestrator_lifecycle.rs` | 用本次 `pick` 的规格报价按归一化 GPU 型号推断开机单价排序；`pick_result` 缓存复用，回落新建不重复查云 API |
| `cloud_plan` 是选点前的深拷贝，真实 GPU 型号只回填了 `plan.cloud`，导致引擎包选择误判为默认 CUDA 13.2 包 | `provision_download.rs` | 同步 `Scheduler::apply_selection(&mut cloud_plan, ...)`；P40/V100S 老卡回落 `LLAMA_SERVER_URL_LEGACY_GPU` |
| `llama-server` 三层幂等探测仅查 `-x` / `.so` 存在，且 `ldd` 遇 `not found` 退出码仍为 0；V100S 上 11-28 混装残留的 `libllama-server-impl.so` 缺 `libcudart.so.13`，一直复用坏二进制且无法自愈 | `llama_cpp.rs`（`download_engine`、`ensure_llama_server_from_archive`、`ensure_llama_server`） | 三层统一改为 `! ldd <bin> 2>&1 \| grep -q 'not found'`，检出传递依赖缺失即重下兼容包并 SHA256 校验 |
| 依赖安装日志重复打印两行 | `remote_download.rs` | 去掉 `ensure_node_download_dependencies` 内重复 `eprintln`，保留调用方单行输出 |

**最终真机 A/B（V100S ¥1.340/h，自动复用按开机价尝试 2 台 P40 + 3080TI 均 226604 后命中 V100S）**：

| 阶段 | 耗时 |
|---|---:|
| 实例创建（自动复用 + 快速幂等密钥探测） | 19.4s |
| 节点配置（三层依赖校验触发重下 legacy 引擎包 62.4s） | 68.6s |
| 模型下载（本地权重缓存命中） | 8.7s |
| 拉起 llama.cpp 进程（256K YaRN KV 初始化） | 36.8s |
| 重建隧道 / 健康检查就绪 / 隧道复核 | 0.9s |
| **端到端墙钟（CLI 入口 → Ready）** | **151s（2m31s）** |

会话质量评估 HTTP 200，重启网关后 `11516` `/v1/models` 与 `/v1/chat/completions` 均正常。结论：**真实复用路径稳定 <5 min（151s），且坏引擎包可自愈、无库存实例自动跳过**；全新冷创建节点在 5–6 min 量级，符合此前「不为此额外维护快照分发基建」的取舍。

### 5.12 `qwen3.8-27b-uncensored` 显存门槛误判与真机口径校准（2026-12-27）

**部署实测（V100S ¥1.340/h，cn-wlcb，全新冷创建）**：CLI 入口 → Ready **363s（6m03s）**，主流程 350.4s 超出 5 min。构成：实例创建+SSH 引导 221.2s（apt 17.4MB 19s + legacy 引擎包 61.7s + 一次 20s SSH 超时重试）、节点配置 71.3s（三层 `ldd` 校验触发 legacy 引擎包重下 65.7s，与引导阶段重复下载）、模型下载 1.9s（`/model` 共享卷零下载命中）、引擎拉起 38.0s、远端健康轮询 8s、隧道与会话验收 2.4s。与 §5.11 一致：全新冷创建稳定 5.5–6 min，复用停机实例 151s。

**显存门槛误判诊断（用户指出「实际量化后只需 18G，为何写 28G」）**：

| 口径 | 数值 | 来源与问题 |
|---|---|---|
| 模板 `resource_vram_bytes` | 28 GiB | `scheduler.rs:378` 选卡硬门槛；按 `model_params` 推得 f16 320 KiB/token → q8_0 170 KiB/token × 65536 = 10.6 GiB KV + 14.9 GiB 量化权重 + 余量。**权重量化已考虑**，但 KV 公式假设「64 层全层标准 GQA」，与 Qwen3.8 实际 KV 布局不符，严重高估 |
| CLI 评估横幅 | 17.65 GiB | `assessment.context_len=8192` + `kv_cache=f16`，权重 14.90 GiB（Q4_K_M 16e9 B）+ 8K f16 KV 2.50 GiB，仅用于本地可行性展示 |
| `[gpu-profile]` 判定 | 16.23 GiB | `provision_download.rs:933` 误用 `plan.assessment.context_len`（8192）+ q8_0 KV 1.33 GiB，而实际启动 `cloud_plan.engine.context_size=65536`——**上下文口径错配** |
| **真机 `nvidia-smi`** | **19,152 MiB ≈ 18.7 GiB** | V100S 32G，`n_ctx_slot=65536`、`q8_0` KV、内嵌 MTP 头，空闲 13,339 MiB；反推实际 KV ≈ 3 GiB（约 48 KiB/token），仅为通用估算的 28% |

**修复**：
1. `qwen38_27b_uncensored.rs`：`resource_vram_bytes` 28 → **20 GiB**（实测 18.7 + 1.3 GiB 余量），`file_size_bytes` 16e9 → 实测 `16810714528`，注释改为真机口径；恢复 `24g` 档位（batch 1024 / q8_0 / FA on），`P40` 档保留 q4_0 KV 保守配置。
2. `qwen38_27b_default.rs`：同架构含外置 MTP draft（1.28 GiB），门槛 28 → **21 GiB**，`file_size_bytes` → 实测 `16564259744`，同样恢复 `24g` 档位。
3. `provision_download.rs`：`gpu-profile` 判定改用最终生效的 `cloud_plan.engine.context_size`（65536 或用户 `--context`），消除「8K 判定通过、64K 实际 OOM」风险。
4. 收益：24 GiB 卡（P40 ¥0.380/h、3090 ¥1.130/h、4090 24G ¥2.250/h）不再被误排除；12 GiB 卡仍由 20 GiB 门槛挡住，64K 红线不破。

**修复后复用复验（同一 V100S `uhost-1zei1lcmbihl` 关机保留后重新部署）**：CLI 入口 → Ready **256s（4m16s）< 5 min**。构成：实例开机+SSH 92.4s、节点配置 71.4s（legacy 引擎包重下 65.8s）、共享卷零下载 0.6s、引擎拉起 35.9s、健康轮询+隧道+验收 55.7s。选卡约束已变为 `显存≥20.0GiB`，`[gpu-profile]` 按真实生效 `65536` 上下文判定（26.28 GiB ≤ 32.00 GiB），真机 `nvidia-smi` 仍稳定 19,156 MiB；网关 `/v1/models` 与 `/v1/chat/completions` 均 HTTP 200。提交 `3d475a8`。

### 5.13 `--reuse-instance` 指定实例复用复验（2026-12-27）

**背景**：库存恢复前一次自动复用启动停机 `uhost-1zei1lcmbihl` 撞 `226604`、回落新建 4090 撞 `520 Lack of balance`（账户余额）；随后一次中断的部署实际在后台新建了 `uhost-1zejc5u4zt11` 并卡在 SSH 连接超时（该实例最终不在账号内）。改用 `deploy qwen3.8-27b-uncensored --reuse-instance uhost-1zei1lcmbihl --reuse-provider compshare --watch` 严格挂载指定实例，不再新建。

| 阶段 | 耗时 |
|---|---:|
| 实例创建(等待 Running+SSH 确认)（running 实例幂等挂载，密钥快速命中） | 9.9s |
| 节点配置（依赖已存在；llama.cpp 引擎三层 `ldd` 校验 + legacy 包重下） | 72.8s |
| 模型下载（`/model` 共享卷零下载） | 1.9s |
| 启动模型（拉引擎+健康检查）/ 拉起 llama.cpp 进程 | 2.0s + 36.0s |
| 重建隧道 / 健康检查 / 隧道复核 | 0.9s |
| **端到端墙钟（CLI 入口 → Ready）** | **142s（2m22s）< 5 min** |

`[gpu-profile]` 按 65536 上下文判定 26.28 GiB ≤ 32.00 GiB；真机 `nvidia-smi` 占用 19,156 MiB（18.7 GiB）。部署末尾提示网关隧道恢复失败，执行 `mangosteen ui restart` 后 `/v1/models` 与 `/v1/chat/completions` 均 HTTP 200（会话质量评估已 HTTP 200）。按约定 `stop --all --yes` 关机保留 `uhost-1zei1lcmbihl`，未销毁。

---

## 六、安全与资源约束

- **单实例红线**：同一时刻只允许 1 台 GPU 实例运行；压测选型 <1 元/小时，优先最低价有货规格。
- **收尾口径（用户强制，2026-12-27）**：部署/验证完成后**只关闭 GPU 节点**（`mangosteen stop --all`，停止计费但保留实例与磁盘以便复用与热启动），**不销毁实例**；仅当用户明确要求「销毁」时才执行 `cloud instances destroy`。
- **网络暴露**：`cloud.bind_host` 默认 `127.0.0.1`，引擎只监听回环，外部访问一律经 SSH 隧道；非回环配置会打 `[safety-warn]`。
- **密钥不落 argv / 不回显**：任务级 API Key 经 600 文件（`--api-key-file` / `VLLM_API_KEY` env）或 `--api-key-env` 注入；所有探测 curl 统一使用 `platform::curl` 前缀（`--max-redirs 0` 防 Bearer 随 30x 泄露、绕代理、超时）；`cloud key` 只写本机配置，`config show` 脱敏。
- **节点加固**：远端节点部署后 root 密码/密钥 SSH 登录即禁；下载与安装全部在 `deploy` 账号下通过 `su` 提权完成；加固放在部署成功后执行，保留排障窗口。
- **供应链与完整性**：内置模板主/辅助文件 SHA256 登记在 `HASHES`，GGUF 魔数 + `.download.ok` + 非空校验；vLLM 整仓库按 index 声明分片数终检；ComfyUI bundle 上传强校验 SHA256。注意 `CloudPlan.download_sha256` 当前按用户裁决置 `None`（主文件完整性由 GGUF 魔数 + `.download.ok` 保证），辅助文件哈希仍随 `auxiliary_downloads.sha256` 传递。
- **架构门禁**：`cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace`（含 `crates/cli/tests/layering.rs` 的 C1–C8 分层断言、code_quality 与 release_assets）。

### 6.1 外部 AI 客户端接入（`connect agent`）

`mangosteen connect agent workbuddy` / `connect agent claude` 只连接**部署成功（Ready）且运行中（Active）**的模型，避免把已停止的历史模型写进客户端配置导致「连接成功但一发消息就报模型不可用」。写前备份、0600 原子写；`--print` 仅预览不落盘。

- **WorkBuddy**：写入 `~/.workbuddy/models.json`（JSON 数组，含 `id / name / vendor=Custom / url / apiKey / maxInputTokens / maxOutputTokens / supportsToolCall / supportsImages / supportsReasoning / useCustomProtocol`）。`connect.rs::workbuddy_token_budget` 按内置模板 `context` 自动推导 `maxInputTokens = context - 4096`、`maxOutputTokens = 4096`（64K → 61440 / 4096），保证 `prompt_tokens + max_tokens ≤ max_model_len`。已有未知字段在 upsert 时保留；`supportsReasoning` / `supportsImages` 保留既有值。WorkBuddy 侧因产品特性 `CustomModelIdPrefix` 会给自定义模型统一加 `custom-local:` 前缀，这是客户端命名策略，请求仍走条目里的 `url`。
- **同网关多模型 upsert（2026-12-26 修复）**：`connect.rs::build_document` 的合并键从 `vendor + url` 改为 `vendor + url + id`。此前多个模型共用同一网关 `http://127.0.0.1:11516/v1` 时，后一个模型会命中前一个条目并覆盖，最终 `models.json` 只剩最后一个模型；现同网关每个 `model_id` 独立成条，单测 `build_document_keeps_multiple_models_on_same_gateway` 守护。
- **Claude Code**：写入 `~/.claude/settings.json` 的 `env` 块 4 个键（`ANTHROPIC_BASE_URL` 用裸 origin `http://127.0.0.1:<port>`，不带 `/v1`；`ANTHROPIC_AUTH_TOKEN` / `ANTHROPIC_MODEL` / `ANTHROPIC_SMALL_FAST_MODEL`）。Claude Code 走网关 `/v1/messages`（Anthropic Messages API），由 `protocol::normalize_anthropic_to_openai` 转成 OpenAI 请求并转发，支持 `tools` / `tool_choice` 与流式响应，上下文溢出映射为 400 `invalid_request_error` 触发 auto-compaction。

**接入排障（2026-12-26 于 `qwen3-0.6b-vllm-smoke` 实测确认）**：

1. **`url` 不得带尾斜杠**：`connect.rs::build_document` 生成 `http://127.0.0.1:<port>/v1`。WorkBuddy 直接在其后拼 `/chat/completions`，带 `/` 会形成 `/v1//chat/completions`，网关返回 **405**（`POST /v1//chat/completions` 无路由）。若历史配置残留 `/v1/`，重跑 `mangosteen connect agent workbuddy` 即可按 `vendor+url` 归一化 upsert 修正。
2. **`maxOutputTokens` 必须小于 `max_model_len` 且留足提示词余量**：vLLM 校验 `prompt_tokens + max_tokens ≤ max_model_len`；64K 上下文下由 `connect` 统一写 `maxInputTokens=61440` / `maxOutputTokens=4096`（历史 8192 上下文时 65536/8192 均返回 **400**）。
3. **工具调用解析器必须启用**：WorkBuddy / Claude Code 会话会携带 `tools` + `tool_choice=auto`（WorkBuddy 带 45 个工具定义）。vLLM 未配置 `--enable-auto-tool-choice --tool-call-parser <parser>` 时返回 **400**（`"auto" tool choice requires --enable-auto-tool-choice and --tool-call-parser to be set`）。Qwen3 系列用 `hermes`（vLLM 0.31.0 合法值，见 `ToolParserManager.list_registered()`），模板已声明。
4. **能力标记须与真实模型一致**：从其他模型条目改名复用时容易残留 `onlyReasoning` / `reasoning` / `supportsImages: true` 等字段，需按实际能力修正（纯文本小模型应设 `supportsImages=false`、`supportsReasoning=false` 并移除 `onlyReasoning`/`reasoning`）。
5. 排查顺序：`mangosteen connect agent workbuddy --print` 核对将写入的字段 → 查 `~/Library/Application Support/mangosteen/logs/audit-YYYYMMDD.log` 中 `/v1/...` 的状态码（405 查尾斜杠、400 查 `max_tokens` 或工具调用解析器）→ 修改后重启 WorkBuddy 或在设置页重载模型列表。

### 6.2 剩余模型逐模型验证矩阵（2026-12-26）

验证口径：网关 `127.0.0.1:11516` 上统一检查 `GET /v1/models`、`POST /v1/chat/completions`、
`tools + tool_choice=auto`（期望 `get_weather({"city": "北京"})`、`finish_reason: tool_calls`）、
Anthropic `POST /v1/messages`；上下文 ≥65536（`minimax-h3` 豁免）；48G 卡仅留给
`qwen4-35b-a3b-fp8`，其余采用 4090 24G（¥2.250/h）或更低价有货规格。

| 模型 | 节点 / 盘档 | 生效上下文 | 网关验证结果 | 结论 |
|---|---|---|---|---|
| `qwen3-0.6b-vllm-smoke` | 3080Ti 12G / 100G | 65536 | `/v1/models`、chat、60,014 prompt tokens 长输入、tools、`/v1/messages`、WorkBuddy/Claude 写入全通过 | ✅ 通过 |
| `qwen2.5-0.5b` | V100S 32G / 100G | 262144（自动扩展） | chat / tools / anthropic 全 200，工具调用正确 | ✅ 通过 |
| `qwen3.8-27b` | V100S 32G / 100G | 65536 | chat / tools / anthropic 全 200，工具调用正确 | ✅ 通过 |
| `qwen3.8-27b-uncensored` | RTX 4090-48G / 100G | 65536 | chat / tools / anthropic 全 200，工具调用正确 | ✅ 通过 |
| `qwen3.6-35b-a3b` | RTX 4090-48G / 100G | 65536 → 262144（自动扩展） | chat / tools / anthropic 全 200；1024 token 预算下工具调用正确（128 token 全耗在 reasoning） | ✅ 通过 |
| `qwen4-35b-a3b` | RTX 3090 24G / 139G（¥1.130/h） | 65536 | 会话质量评估 HTTP 200、普通对话与 Agent 工具调用 `get_weather({"city":"北京"})` 正确、`mangosteen connect agent workbuddy` 写入 61440/4096 + `supportsToolCall=true`；优化后 aria2c 预取三权重 + `.done` 标记跳过 Strata 下载再次验证通过 | ✅ 通过 |
| `qwen3.8-flash-next-125b` | RTX 3090 24G / 139G（¥1.130/h） | 65536 | `/v1/models`、普通对话（72.9 tok/s）、Agent 工具调用 `get_weather({"city":"北京"})` 正确、WorkBuddy 写入 61440/4096 + `supportsToolCall=true`；修正模板中误加的 `qwen/iq2_xs/` 路径前缀后真机通过 | ✅ 通过 |
| `qwen4-35b-a3b-fp8` | `/models` 外挂 / 100G | 131072 起 | 复用系统外挂权重、磁盘需求下调至 20 GiB 后归属 100G 档，尚未真机部署 | ⏳ 待续验 |
| `minimax-h3` | `/models` 外挂 / 100G | 4096（占位） | 用户明确豁免 64K 对话上下文红线 | ⏸ 豁免 |

> 验证期间先后修复：WorkBuddy 多模型同网关覆盖、`lifecycle_stop` 共享实例误关机、
> `ports_busy` 缺 `/proc/net/tcp` 探测、`provision_commit` Strata 首启 60s 预算误判，
> 以及本机 `config.toml` 残留旧内置模板副本覆盖新 64K 模板（已备份
> `config.toml.bak-pre-sync-builtin-20261226` 并逐槽位清理）。
> 最终多模型同时 Ready 后的 `connect agent workbuddy/claude` 复验与实例计费收尾见后续记录。

---

## 七、扩展新模型 / 新引擎的标准路径

**新增内置模型（不改框架代码）**：
1. 在 `crates/models/src/` 新建 `<model_id>.rs`，提供 `MODEL_ID` / `SLOT` / `DISPLAY` / `TEMPLATE` / `HASHES` 五常量；
2. 在 `TEMPLATE` 中声明 `engine:` 让 schema 自动选择；若数据形态超出 5 类 schema，仅在本 crate 内新增 schema 实现；
3. 填齐 `source`/`repository`/`model`/`auxiliary_models`、`model_params`、`resource_*_bytes` 与 `gpu_profiles`；
4. 编译触发 `build.rs` 自动发现 → `mangosteen models list` 与部署链路自动识别；跑门禁验证。

**新增自定义 YAML 模板（不改任何代码、不重编译）**：
1. 参照任一内置模板的 `TEMPLATE` 正文编写 YAML，声明 `engine:` 以命中对应 schema，并填齐 `source`/`repository`、`context`、`model_params`、`resource_*_bytes`；
2. `mangosteen models add <model_id> --slot <槽位> --file <YAML>`（写入本机 `config.model_whitelist`，`resolve` 先校验语法）；
3. `mangosteen deploy <model_id> --template <槽位> --watch`；若该模型需要随版本分发，走上面的「新增内置模型」路径放进 `crates/models/src/`。

**新增推理引擎（不改调度主链路）**：
1. 在 `crates/engine/src/<engine>.rs` 实现 `EnginePlugin`（launch_config、download_engine/model_provisioning/download_model、start/stop_on_port/stop/start_diagnostics/is_running、probe_ready/tls_ready/ready_budget_secs）并导出 `REGISTRATION`；
2. 在 `descriptors.rs` 新增 `EngineDescriptor`，在 `lib.rs` 加 `mod` 与两处清单各一行；
3. 按引擎能力表驱动端口、TLS、鉴权、健康路径与下载所有权；必要时补充媒体 provider 注册与引擎安装钩子。

---

## 八、边界、已知差异与专题文档索引

- **未实现/已移除引擎**：`ollama` 插件已删除（枚举保留台账兼容）；`sglang`、`tensorrt_llm` 在 catalog 中 `supported=false`、无插件，按名称查询返回 `None` 并明确拒绝，不静默回退。
- **仅纯云端**：本地推理链路已移除，`target=local` 被调度器明确拒绝；`mangosteen doctor` 对本机 `local_first` 配置仍保留兼容项。
- **内置云厂商**：仅优云智算（`driver = "compshare"`）经过完整验证；`config/providers/builtin.toml` 中的 autodl / ucloud / aliyun profile 仅作字段映射参考，按配置可接入自定义服务商。
- **文档差异提示**：`README.md` 顶部与命令示例中的 `qwen2.5-7b` 为早期版本遗留示例，**非当前内置模型**；实际内置清单以本文 §一与 `BUILTIN_TEMPLATES` 为准。`qwen3-0.6b-vllm-smoke` 已于 2026-12-26 由 `custom` 槽位 YAML 转为内置 `default`（§2.9），历史 `scripts/templates/qwen3-0.6b-vllm-smoke.yaml` 已删除；如本机仍残留旧 `custom` 槽位，执行 `mangosteen models remove qwen3-0.6b-vllm-smoke --slot custom` 清理。

### 关联专题文档

| 文档 | 主题 |
|---|---|
| [`DESIGN.md`](DESIGN.md) | 系统设计基线（分层、数据结构、评估、调度、多云、安全） |
| [`RULES.md`](RULES.md) | 架构看护 11 条军规与验证门禁 |
| [`COMMANDS.md`](COMMANDS.md) | 编译/测试/构建/部署常用指令 |
| [`USAGE.md`](USAGE.md) / [`FIRST-USE.md`](FIRST-USE.md) | 使用指南与初次上手 |
| [`STRATA-ENGINE-EXTENSION.md`](STRATA-ENGINE-EXTENSION.md) | Strata 引擎接入架构扩展分析（125B 路径） |
| [`QWEN4-35B-A3B-STRATA-ADAPTATION.md`](QWEN4-35B-A3B-STRATA-ADAPTATION.md) / [`QWEN4-35B-A3B-STRATA-ARCHIVE.md`](QWEN4-35B-A3B-STRATA-ARCHIVE.md) | Qwen4 Strata 4bit 适配实测与归档索引 |
| [`QWEN4-35B-A3B-VLLM-DEPLOYMENT.md`](QWEN4-35B-A3B-VLLM-DEPLOYMENT.md) | Qwen4 FP8 vLLM 部署设计 |
| [`MANGOSTEEN-COMFYUI-REPLICA-DESIGN.md`](MANGOSTEEN-COMFYUI-REPLICA-DESIGN.md) / [`MINIMAX-H3-USAGE.md`](MINIMAX-H3-USAGE.md) / [`MINIMAX-H3-REPLICA-TECHNICAL-ARCHIVE.md`](MINIMAX-H3-REPLICA-TECHNICAL-ARCHIVE.md) / [`MINIMAX-H3-WORKFLOW-PARAMETERS.md`](MINIMAX-H3-WORKFLOW-PARAMETERS.md) | MiniMax-H3 ComfyUI 一键复刻设计、使用、技术档案与工作流参数 |
| [`DEPLOY-OPTIMIZATION-SCHEME.md`](DEPLOY-OPTIMIZATION-SCHEME.md) / [`DEPLOY-LOG-OPTIMIZATION.md`](DEPLOY-LOG-OPTIMIZATION.md) | 部署链路与日志优化记录 |
