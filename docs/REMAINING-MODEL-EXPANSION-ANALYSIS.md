# 剩余模型扩展分析：还有哪些可做、怎么分级、下一步做什么

> 数据口径：`docs/COMPSHARE-MODEL-LIBRARY.md`（2026-12-27 全量归档，`DescribeModelRepositoryModels`，732 仓库 / 708 Active / 24 Offline / 31.85 TiB）与代码内 15 个内置模板（`crates/models/src/*.rs`）逐项比对。
> 本轮聚焦媒体能力（图像生成与编辑、音频与语音、视频与动态生成）及配套辅助权重；大语言模型仅给出边界说明。

## 一、现状盘点与覆盖矩阵

15 个已内置模板 = 8 个对话 LLM + 3 个图像 + 3 个音频 + 1 个视频。

| 功能分类 | 库内总数 | Active / Offline | 已内置 | 剩余 | 剩余 Active | 当前能力状态 |
|---|---:|---:|---:|---:|---:|---|
| 大语言模型 / 对话推理 | 248 | 233 / 15 | 8 | 240 | 225 | 对话/推理/代码为主，本轮不展开 |
| 图像生成与编辑 | 114 | 109 / 5 | 3 | 111 | 106 | 已覆盖 SDXL、Z-Image-Turbo、Qwen-Image-Edit-2511（T2I + 指令改图 + 局部重绘） |
| 音频与语音 | 32 | 31 / 1 | 3 | 29 | 28 | 已覆盖 Whisper ASR、Kokoro 轻量 TTS、CosyVoice3 中文 TTS/克隆 |
| 视频与动态生成 | 125 | 123 / 2 | 1 | 124 | 122 | 仅 MiniMax-H3 单点 |
| 视觉/嵌入/辅助权重 | 213 | 212 / 1 | 0（仅作附属依赖） | 213 | 212 | ControlNet / 超分 / SAM / OCR / VAE / 文本编码器 |
| **合计** | **732** | **708 / 24** | **15** | **717** | **693** | — |

媒体三类（114 + 32 + 125 = 271）中已落地 7 个，**剩余 264 条（256 Active / 8 Offline）**。数量多并不等于都要做：其中大量是同一底座的量化变体、社区 LoRA 或 H3/Wan/LTX 的同系衍生。真正值得扩展的是**补齐能力带**（新模态、新编辑范式、新精度/时延档位）的少数关键模型。

## 二、剩余模型全景（按能力带）

### 2.1 图像生成与编辑：111 条剩余（106 Active / 5 Offline）

| 能力带 | 代表仓库（Active） | 大小 | 商业价值与定位 |
|---|---|---:|---|
| FLUX.2 Klein 轻量高速 | `black-forest-labs/FLUX.2-klein-4b-fp8`、`...-9b-fp8`、`...-4b-nvfp4`、`Comfy-Org/flux2-klein-4B` | 2.30~8.79 GiB | **最高性价比**：FP8/NVFP4 小体积、单卡 24G 轻松跑，补齐 FLUX 家族 |
| Qwen-Image 新一代文生图 | `unsloth/Qwen-Image-2512-FP8`、`Qwen/Qwen-Image-2512`、`Qwen/Qwen-Image-2.1`、`Comfy-Org/Qwen-Image-2.1` | 19.07~75.96 GiB | 中文海报/文字渲染强，与已内置 Qwen-Edit-2511 共享 VAE/VL 文本编码器生态 |
| 图层分解与精细修图 | `Comfy-Org/Qwen-Image-Layered_ComfyUI`、`Qwen/Qwen-Image-Layered`、`DiffSynth-Studio/Qwen-Image-Layered-Control` | 38.05~57.41 GiB | 商业修图 SaaS 杀手级：图层可独立重绘/导出，差异化于普通 inpaint |
| 指令改图与电商视觉 | `Comfy-Org/flux1-kontext-dev_ComfyUI`、`6chan/flux1-kontext-dev-fp8`、`FireRedTeam/FireRed-Image-Edit-1.1-ComfyUI`、`cocorang/FireRed-Image-Edit-1.0-FP8_And_BF16` | 1.58~127.43 GiB | 商品换景/换装/多图参考，与 Qwen-Edit 形成双引擎冗余 |
| 文字渲染/设计海报 | `ideogram-ai/ideogram-4-fp8`、`ideogram-ai/Ideogram-4.6-dev-Comfy`、`Comfy-Org/Ideogram-4` | 25.66~52.35 GiB | 英文排版与 LOGO 文字准确率高，广告设计赛道 |
| 4-bit 加速与低显存 | `nunchaku-tech/nunchaku-z-image-turbo`、`nunchaku-flux.1-dev`、`nunchaku-qwen-image-edit-2509` | 12.18~18.78 GiB | SVDQuant 4-bit，单位算力吞吐更高，适合降本压价 |
| 国产大模型 | `Tencent-Hunyuan/HunyuanImage-3.0`、`meituan-longcat/LongCat-Image-Edit-Turbo`、`Boogu/Boogu-Image-0.1-Edit` | 19.14~157.02 GiB | 中文语料与本土审美强；Hunyuan 体积大，LongCat/Boogu 更轻 |
| 其余 | SDXL Refiner、DreamShaper XL Turbo、Juggernaut XL、NewBie、Emu35、P-Image-OSS-Comfy 等 | 0.9~95.76 GiB | 风格化/二次元/通用替代，优先级低 |
| Offline（5 条，暂缓） | `Comfy-Org/Qwen-Image-Edit_ComfyUI`(HF)、`Comfy-Org/Qwen-Image_ComfyUI`(HF)、`Qwen/Qwen-Image-Edit`、`Qwen/Qwen-Image-Edit-2509`、`Tencent-Hunyuan/HunyuanImage-2.1` | — | 可用区未缓存，需平台导入 |

### 2.2 音频与语音：29 条剩余（28 Active / 1 Offline）

| 能力带 | 代表仓库（Active） | 大小 | 商业价值与定位 |
|---|---|---:|---|
| 中文 ASR（VAD+标点） | `iic/speech_paraformer-large-vad-punc_asr_nat-zh-cn-16k-common-vocab8404-pytorch` | 867.46 MiB | **会议转写/智能纪要首选**：FunASR 一键 VAD+标点，中文准确率优于 Whisper |
| 新一代 ASR | `Qwen/Qwen3-ASR-0.6B`、`Qwen/Qwen3-ASR-1.7B` | 1.75 / 4.38 GiB | 多语种+中文热词，可与现有 `/v1/audio/transcriptions` 无缝对接 |
| 情感控制 / 音色设计 TTS | `IndexTeam/IndexTTS-2.5`、`IndexTeam/IndexTTS-2` | 5.11 / 5.49 GiB | 情感标签 + 3 秒克隆，有声书/短剧/数字人配音 |
| 指令式 TTS | `Qwen/Qwen3-TTS-12Hz-1.7B-CustomVoice`、`...-VoiceDesign`、`...-0.6B-CustomVoice`、`inclusionAI/Ming-3.0-tts-0.5B` | 2.33~4.23 GiB | 自然语言描述音色/情绪，差异化于 CosyVoice3 的参考音频克隆 |
| 轻量/流式 TTS | `fishaudio/fish-speech-1.5` | 1.37 GiB | 低时延流式语音，客服外呼场景 |
| 音乐生成（新能力带） | `ACE-Step/Ace-Step1.5`、`OpenMOSS-Team/MOSS-Music-8B-Instruct`、`Comfy-Org/MiniMax-Music-3`、`MiniMax/MiniMax-Music3`、`mmaudio`(Internal) | 6.69~57.59 GiB | 需新增 `/v1/audio/generations` 与新引擎插件，商业空间大但工程成本高 |
| 老 Whisper 变体 | `openai/whisper-large-v3`、`openai/whisper-small` | 23.01 / 3.61 GiB | 已被 whisper-large-v3-turbo 覆盖，同质化，不建议重复做 |
| Offline（1 条） | `IndexTeam/Index-TTS`(HF) | 2.88 GiB | 已有 Active 的 IndexTTS-2 / 2.5 替代 |

### 2.3 视频与动态生成：124 条剩余（122 Active / 2 Offline）

| 能力带 | 代表仓库（Active） | 大小 | 商业价值与定位 |
|---|---|---:|---|
| Wan 家族轻量蒸馏 | `TurboDiffusion/TurboWan2.1-T2V-1.3B-480P`、`lightx2v/Wan2.2-Lightning`(HF 3.91 GiB)、`Wan-AI/Wan2.1-T2V-1.3B` | 3.91~16.37 GiB | 低显存快速 T2V/I2V，单卡可跑的视频第二路径 |
| LTX 音视频联合 | `Lightricks/LTX-2.3-nvfp4`、`Lightricks/LTX-2.3-fp8`、`Comfy-Org/ltx-2`(HF) | 20.21~57.15 GiB | 原生带音频的视频生成，与 H3 同赛道但模型结构不同 |
| 数字人 / 语音驱动 | `meituan-longcat/LongCat-Video-Avatar-1.6`、`Wan-AI/Wan2.2-S2V-14B`、`Wan-AI/Wan2.2-Animate-14B` | 53.05~72.30 GiB | 直播/口播/数字人，商业单价高但显存与编排复杂 |
| H3 生态加速件（非新模型） | `lightx2v/Minimax-h3-Turbo-SLA`、`Abiray/Minimax-H3-nvfp4-INT4-INT8-Convrot`、`alibaba-pai/MiniMax-H3-Acc-LoRAs-ComfyUI` | 2.56~11.67 GiB | 作为现有 H3 bundle 的可选加速 LoRA / 量化升级，复用 8188 路径 |
| CogVideoX | `ZhipuAI/CogVideoX1.5-5B`、`...-I2V` | 28.92 GiB | 中文视频生成备选 |
| 重型/同质化 | HunyuanVideo-1.5(314.93 GiB)、WanVideo_comfy(1.44 TiB)、大量 H3 社区魔改 | — | 体积过大或同质，暂缓 |
| Offline（2 条） | `Comfy-Org/ltx-2`(MS)、`Lightricks/LTX-2.3`(HF) | — | 暂缓 |

### 2.4 视觉/辅助权重：213 条（212 Active）—— 作为能力插件而非独立模型

高价值 Active 项可直接注入现有图像/视频工作流包，无需新建引擎：

- **超分/修复**：`Comfy-Org/Real-ESRGAN_repackaged`(63.76 MiB)、`Comfy-Org/SeedVR2`(15.35 GiB)、`alex191/seedvr2_7b_int8_convrot.safetensors`(7.76 GiB)、`camenduru/SUPIR`(59.78 GiB)、`akhaliq/GPEN-BFR-512`(270.93 MiB)、`andzhang01/Codeformer`(545 MiB)
- **结构控制**：`InstantX/Qwen-Image-ControlNet-Union`(3.30 GiB)、`PAI/Z-Image-Turbo-Fun-Controlnet-Union`(2.90 GiB)、`Shakker-Labs/FLUX.1-dev-ControlNet-Union-Pro-2.0`(3.99 GiB)、`InstantX/FLUX.1-dev-Controlnet-Union`(6.16 GiB)
- **分割/抠图/人脸**：`Comfy-Org/sam3.1`(1.63 GiB)、`facebook/sam3`(6.42 GiB)、`Comfy-Org/Depth-Anything-3`(3.12 GiB)、`models/insightface`(608.70 MiB)
- **OCR/文档**：`deepseek-ai/DeepSeek-OCR-2`(6.32 GiB)、`baidu/unlimited-ocr`(6.31 GiB，Sinapisai 私有卷)、`ATH-MaaS/OvisOCR2`(1.61 GiB)
- **文本编码器/VAE**：`Comfy-Org/vae-text-encorder-for-flux-klein-4b`(25.83 GiB)、`comfyanonymous/flux_text_encoders`(18.71 GiB)、`stabilityai/sdxl-vae`(957.49 MiB)

### 2.5 大语言模型 / 对话推理：240 条剩余（本轮不展开）

已有 8 个对话模板（Qwen 系列 GGUF/FP8 与 0.6B vLLM 冒烟）。剩余以各量化档位、 abliterated / 角色微调、代码模型（starcoder2-7b）和全模态（`Qwen/Qwen2.5-Omni-7B`、`ai-toolkit/Qwen2.5-Omni-7B`）为主；若要扩展，属于既有 llama.cpp / vLLM 引擎的模板增量，与本次媒体扩展正交。

## 三、一键复刻可行性分级

沿用 H3 黄金范式（`include_bytes!` + SHA256 固化、SSH stdin 上传、幂等 `install.sh` + `lib/01..06` + `acceptance/`、只读 `/model` 软链、零下载复用、独立目录/端口/venv/启停脚本、网关唯一收口）。

| 级别 | 判定标准 | 推荐模型 | 引擎/协议影响 |
|---|---|---|---|
| **A 级（第 3 批，低风险）** | Active、共享卷零下载、复用现有引擎插件与 OpenAI 协议，仅增 bundle + 模板 + 工作流包 | `flux2-klein-4b-fp8`、`qwen-image-2512-fp8`、`qwen3-asr-0.6b` | 图像侧零新增引擎；音频侧 `audio-service` 增一个 ASR 后端分支 |
| **B 级（第 4 批，中风险）** | 需新工作流节点/引擎后端分支或扩充媒体协议，但已有成熟开源服务范式 | `IndexTTS-2.5`、`Qwen3-TTS-12Hz-1.7B-CustomVoice`、`ACE-Step/Ace-Step1.5`（音乐）、`Comfy-Org/SeedVR2`（超分）、`TurboWan2.1-T2V-1.3B-480P`（视频第二路径）、`Qwen-Image-Layered_ComfyUI`（图层编辑） | 可能新增 `music-service` 引擎与 `/v1/audio/generations`；视频侧增独立 ComfyUI bundle |
| **C 级（第 5 批，高价值高成本）** | 大权重、多卡或复杂定制流水线，单卡 24G 难以覆盖 | `Ideogram-4.6-dev-Comfy`、`FireRed-Image-Edit-1.1-ComfyUI`、`HunyuanImage-3.0`、`LTX-2.3-nvfp4`、`LongCat-Video-Avatar-1.6`、`Wan2.2-S2V-14B`、`MiniMax-Music3` | 需显存分级调度与专项工作流校准 |
| **D 级（暂缓/排除）** | Offline（24 条）、Sinapisai `root:root 700` 私有卷需提权拷贝、>100 GiB 同质化量化变体、社区 NSFW/魔改、无 OpenAI 兼容参考实现 | Old Whisper、各 H3 社区魔改、离线 Qwen-Image-Edit 原仓库等 | 不作为独立模型落地 |

## 四、第 3 批落地方案草案（推荐）

三条**完全独立**的新增路径，延续 7 路径隔离纪律，不触碰 H3 / SDXL / Z-Image / Qwen-Edit / Kokoro / Whisper / CosyVoice3：

| 模型 ID（建议） | 仓库与大小 | `/model` 路径 | 远端端口 | 独立目录 / venv / 启停脚本 | 引擎与新增点 |
|---|---|---|---:|---|---|
| `flux2-klein-4b-fp8` | `black-forest-labs/FLUX.2-klein-4b-fp8` (3.80 GiB) + `Comfy-Org/vae-text-encorder-for-flux-klein-4b` (25.83 GiB) | `/model/ModelScope/...` | **8192** | `ComfyUI-flux2` / `venv-flux2` / `flux2-start.d/YYZS_qi_dong.sh` + `flux2-guan-bi.sh` | `comfyui` + `COMFY_BUNDLES` 新增一项 + 网关 `flux2` 工作流包 |
| `qwen-image-2512-fp8` | `unsloth/Qwen-Image-2512-FP8` (19.07 GiB) + 复用 `Comfy-Org/Qwen-Image_ComfyUI` 的 VAE/VL 编码器 | `/model/ModelScope/...` | **8193** | `ComfyUI-qwen2512` / `venv-qwen2512` / `qwen2512-start.d/...` | `comfyui` + `COMFY_BUNDLES` 新增一项 + 网关 `qwen-image-2512` 工作流包 |
| `qwen3-asr-0.6b` | `Qwen/Qwen3-ASR-0.6B` (1.75 GiB) | `/model/ModelScope/Qwen/Qwen3-ASR-0.6B` | **8004** | `audio-runtime` 独立实例 + `audio-models/8004` / `venv-audio-8004` / `audio_qi_dong_8004.sh` | `audio-service` 新增 `asr_backend=qwen3_asr`，复用 `/v1/audio/transcriptions` |

**推荐理由**：
1. `flux2-klein-4b-fp8` 用 3.8 GiB 主权重补齐 FLUX 家族，单卡 24G 下时延与成本最优，商业上适合高并发低价出图；
2. `qwen-image-2512-fp8` 补齐新一代中文文字渲染，与前两批的 Z-Image（快）、Qwen-Edit（改图）形成「快 / 准 / 改」三角；
3. `qwen3-asr-0.6b` 直接接入已有 `/v1/audio/transcriptions`，补齐中文会议转写精度，不引入新 API 协议。

**落地前必须真机核验**（延续第 1/2 批做法）：核对共享卷实际文件名与依赖清单、ComfyUI commit 是否支持对应节点、从真机拉取官方工作流模板校准节点契约、确认 Qwen3-ASR 所需 Python 包与基础镜像 torch/transformers 兼容。

## 五、架构影响与军规边界

- 图像侧 A 级两项**零新增引擎**：仅扩 `COMFY_BUNDLES` 规格表、新增 bundle 源目录与 `WORKFLOW_PACKS`；引擎插件按 `--comfyui-bundle` 查表，不出现模型家族名硬编码。
- 音频侧 A 级一项**不新增引擎**：`audio-service` 增一个后端分支，媒体 handler / router 仍零后端字面量，`/v1/audio/transcriptions` 协议不变。
- 新增一个引擎（B 级音乐生成 `music-service`）时才按军规标准动作执行：`crates/engine/src/<engine>.rs` + `descriptors.rs` 一条 + `lib.rs` 三处一行；`core`/`orchestration`/`cli` 不得出现引擎名或模型家族名。
- 每个 bundle 独立 SHA256 固化并同步 `bundles.sha256` 与 `.gitignore` 白名单；合成/生成响应统一附 `X-AIGC-Generated: 1`。
- 本地隧道端口仍按活跃 `local_port` 全局唯一分配，不承担固定端口映射。

## 六、风险清单与排除标准

1. **`/model/Sinapisai` 为 `root:root 700`**：`deploy` 不可读。涉及该前缀（如 `baidu/unlimited-ocr`、`qwen/qwen3-tts-12hz-1.7b-base`）必须走提权本地拷贝到 `{workdir}` 且按端口隔离，成本高，A 级已全部避开。
2. **依赖漂移**：venv 传递依赖可能覆盖基础镜像 torch/torchaudio（CosyVoice3 曾踩坑）；新 bundle 一律继承 `--system-site-packages` 并卸载 venv 内重复 torch 栈。
3. **共享卷只读**：不得写入 `/model`，不得把只读目录整目录软链后再在其中创建主权重软链（SDXL 曾踩坑）。
4. **Offline 仓库不可盲目承诺一键**：24 条 Offline 需平台先导入，否则会回落公网下载，违背"零下载复用"口径。
5. **同质化变体不重复造轮子**：同一底座的 GGUF / INT4 / NVFP4 / 社区魔改优先作为现有 bundle 的可选加速权重，而非独立模型。

## 七、下一步决策

建议按 **第 3 批 A 级三模型** 继续落地，流程与前两批一致：真机核验 → bundle 源与打包 → Rust 引擎/模板/工作流包接入 → 单测与门禁 → 真机端到端验收 → 回合主干。

若希望调整范围，可从以下方向选择：
- 只做图像两项（纯 ComfyUI 增量，零新协议，最快）；
- 把 ASR 换成中文 TTS（`IndexTTS-2.5` 或 `Qwen3-TTS-12Hz-1.7B-CustomVoice`，B 级）；
- 直接跳到新能力带（音乐生成 `ACE-Step/Ace-Step1.5` 或视频第二路径 `TurboWan2.1-T2V-1.3B-480P`）；
- 先做辅助权重插件（Real-ESRGAN / SeedVR2 / ControlNet-Union）嵌入现有 3 个图像 bundle，提升出图质量而不新增部署路径。
