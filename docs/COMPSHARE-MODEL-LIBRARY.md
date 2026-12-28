# 优云智算（Compshare）公共模型库统计与 Mangosteen 匹配

> 数据来源：控制台「模型库」页 `https://console.compshare.cn/light-gpu/console/models` 对应的官方接口 `POST https://api.compshare.cn` `Action=DescribeModelRepositoryModels`（`Region=cn-wlcb`，`Limit/Offset` 分页拉取全量）。统计时间：2026-12-27；`TotalCount=732`，`Active=708`、`Offline=24`。
> 这些权重托管在平台 **40T 同构 UPFS 只读共享卷 `/model`** 上，节点内按 `/model/ModelScope/<org>/<repo>`、`/model/HuggingFace/<org>/<repo>`、`/model/comfyui/models/...` 只读挂载，不占系统盘；下表 `CanonicalPath` 为库内规范路径（以 `/models/` 开头），节点内实际读取时把 `/models/` 替换为 `/model/`。

## 一、来源与状态分布

| 来源（Source / Category） | 仓库数 | 挂载前缀 | 说明 |
|---|---:|---|---|
| ModelScope / `modelscope` | 325 | `/model/ModelScope/` | 平台预置开源仓库 |
| HuggingFace / `huggingface` | 293 | `/model/HuggingFace/` | 平台预置开源仓库 |
| Sinapisai / `sinapisai` | 53 | `/model/Sinapisai/` | 平台预置开源仓库 |
| Internal / `comfyui` | 50 | `/model/comfyui/models/` | 平台内置 ComfyUI / SD-WebUI 目录（含 yolo / sam3 / mmaudio / interpolation） |
| Internal / `stable-diffusion-webui` | 7 | `/model/comfyui/models/` | 平台内置 Stable Diffusion WebUI 目录权重 |
| (平台内置) / `(平台内置)` | 4 | `/model/comfyui/models/` | 从工作区迁移的 ComfyUI 辅助目录（`yolo` / `sam3` / `mmaudio` / `interpolation`） |
| **合计** | **732** | — | 总容量 **31.85 TiB（35,023,118,815,589 B）**，其中 Active 708、Offline 24 |

## 二、按主要功能作用归类

> 归类依据仓库名/名称关键词与官方 Category，互斥划分；同一仓库可能同时具备多种用途（例如 MiniMax-H3 既生成视频又生成同步音频），按主用途归入一类。

| 功能分类 | 仓库数 | 占比 | 累计容量 | 主要功能作用 | 代表模型 |
|---|---:|---:|---:|---|---|
| 大语言模型 / 对话推理 | 248 | 33.9% | 9.12 TiB | 对话、推理、代码、Agent 工具调用；覆盖 GGUF / FP8 / NVFP4 / EXL3 / AWQ 等量化 | Qwen3.8-27B、Qwen4-35B-A3B、DeepSeek-V4.1-Flash-1214、Nemotron-3.5-Decision-8B |
| 视频与动态生成 | 125 | 17.1% | 11.31 TiB | 文生视频、图生视频、视频编辑、数字人、全模态音视频同步生成 | Comfy-Org/MiniMax-H3、Wan、LongCat-Video-Avatar、FastH3-Omni-Comfy、Kling/Vidu |
| 图像生成与编辑 | 114 | 15.6% | 9.30 TiB | 文生图、图生图、局部重绘、图像修复、换脸、多图层编辑 | Flux、Ideogram-4.6-dev-Comfy、Qwen-Image-2.1、Kandinsky、Seedream、Kolors |
| 视觉/嵌入/辅助权重 | 213 | 29.1% | 1.79 TiB | LoRA、ControlNet、VAE、超分/放大、OCR、文档解析、CLIP/Embedding、重排、目标检测/分割 | Qwen-image-2.1_loras、seedvr2_7b、VOSR2、BFS-Best-Face-Swap、SAM3/YOLO、multilingual-e5 |
| 音频与语音 | 32 | 4.4% | 342.68 GiB | 语音合成 TTS、语音识别 ASR、音乐生成、音频 VAE | Whisper-large-v3、Qwen3-TTS-1.7B、IndexTTS、Kokoro-82M、MOSS-Music-8B、Ming-3.0-tts |
| **合计** | **732** | **100%** | **31.85 TiB** | — | — |

## 三、与 Mangosteen 内置模型的匹配（含 2026-12-28 补记）

匹配口径：仓库名（`RepoName`）不区分大小写精确一致；「库内容量」为平台预置的**全档位**大小，Mangosteen 模板实际只取其中指定量化文件（见 [`MODEL-FILES-MANIFEST.md`](MODEL-FILES-MANIFEST.md)）。

| Mangosteen 模型 ID | 模板源仓库 | 模型库命中 | 库内规范路径（`CanonicalPath`） | 库内容量（全档位） | 模板所需权重 | 获取结论 |
|---|---|---|---|---:|---:|---|
| `qwen3-0.6b-vllm-smoke` | `Qwen/Qwen3-0.6B` | ✅ 精确命中（ModelScope + Sinapisai 两份） | `/models/ModelScope/Qwen/Qwen3-0.6B` | 1.41 GiB | 1.41 GiB | 可直接复用 `/model`；vLLM 整仓库 |
| `qwen2.5-0.5b` | `Qwen/Qwen2.5-0.5B-Instruct-GGUF` | ❌ 未命中 GGUF 仓库 | —（仅有 `Qwen/Qwen2.5-0.5B-Instruct` 0.93 GiB 非 GGUF） | — | 468.64 MiB | 仍需 aria2c 从 HF 下载 `qwen2.5-0.5b-instruct-q4_k_m.gguf` |
| `qwen3.8-27b` | `unsloth/Qwen3.8-27B-GGUF` | ✅ 精确命中（ModelScope） | `/models/ModelScope/unsloth/Qwen3.8-27B-GGUF` | 18.47 GiB | 17.57 GiB | 可直接复用；同系列另有 FP8 / NVFP4 / EXL3 / abliterated 等变体 |
| `qwen3.8-27b-uncensored` | `JonathanColetti/Qwen3.8-27B-Uncensored-GGUF` | ✅ 精确命中（HuggingFace） | `/models/HuggingFace/JonathanColetti/Qwen3.8-27B-Uncensored-GGUF` | 213.81 GiB | 16.52 GiB | 可直接复用；同系列另有 AEON-ULTIMATE-UNCENSORED-NVFP4 |
| `qwen3.6-35b-a3b` | `unsloth/Qwen3.6-35B-A3B-GGUF` | ❌ 未命中 GGUF 仓库 | —（仅有 `Qwen/Qwen3.6-35B-A3B-FP8` 34.92 GiB） | — | 21.66 GiB | 仍需 aria2c 下载 UD-Q4_K_XL GGUF；FP8 变体需另行适配模板 |
| `qwen4-35b-a3b` | `unsloth/Qwen4-35B-A3B-GGUF` | ✅ 精确命中（ModelScope） | `/models/ModelScope/unsloth/Qwen4-35B-A3B-GGUF` | 932.87 GiB | 34.59 GiB | 可直接复用 UD-Q4_K_XL 三文件（Strata 平铺目录建只读软链，零下载）；库内另含 Basalt / NVFP4 / Dflash2 等 |
| `qwen3.8-flash-next-125b` | `ISTA-DASLab/Qwen3.8-Flash-Next-GSQ-RCO-GGUF` | ❌ 未命中 IQ2_XS GGUF | —（仅有 `Qwen/Qwen3.8-Flash-Next-FP8` 172.82 GiB、`RadixArk/Qwen3.8-Flash-Next-NVFP4` 125.96 GiB） | — | 64.20 GiB | 仍需 aria2c 下载 IQ2_XS 双分片；FP8/NVFP4 为不同引擎路径 |
| `qwen4-35b-a3b-fp8` | `Qwen/Qwen4-35B-A3B-FP8` | ✅ 精确命中（ModelScope） | `/models/ModelScope/Qwen/Qwen4-35B-A3B-FP8` | 56.07 GiB | 56.07 GiB | 与模板清单字节数一致，外挂卷零下载 |
| `minimax-h3` | `Comfy-Org/MiniMax-H3` | ✅ 精确命中（ModelScope 489.12 GiB + HuggingFace 3.96 GiB） | `/models/ModelScope/Comfy-Org/MiniMax-H3` | 489.12 GiB | 约 121.7 GB（10 个权威权重） | 已实际挂载为只读 UPFS `/model`，零下载，22 个软链接入 ComfyUI |

> **2026-12-28 补记**：上表与「6/9」结论为 2026-12-27 的首批 9 个内置模型快照。
> 第 1/2 批落地后内置模板已增至 15 个，新增的 6 个媒体模型全部命中本归档中的活跃仓库，
> 合计 **12/15 个内置模型零下载**：
> `stabilityai/stable-diffusion-xl-base-1.0`（`sdxl-base`）、
> `Comfy-Org/z_image_turbo`（`z-image-turbo`）、
> `Comfy-Org/Qwen-Image-Edit_ComfyUI` + `Comfy-Org/Qwen-Image_ComfyUI`（`qwen-image-edit-2511`）、
> `hexgrad/kokoro-82m` 与 `openai/whisper-large-v3-turbo`（`/model/Sinapisai` 私有卷，提权本地拷贝）、
> `FunAudioLLM/Fun-CosyVoice3-0.5B-2512`（`cosyvoice3-0.5b`）。
> 其中 Sinapisai 前缀为 `root:root 700`，部署阶段按端口隔离拷贝到 `{workdir}`，不写 `/model`、不联网下载。

**结论（2026-12-27 快照）：6/9 个内置模型在模型库中精确命中仓库**，已全部接入 [`docs/MODELS-AND-DEPLOYMENT-ARCHIVE.md`](MODELS-AND-DEPLOYMENT-ARCHIVE.md) §5.5 的**全引擎通用 `/model` 零下载流程**：部署时由 `provision_shared_model` 从 `download_url` 推导仓库候选目录，逐文件核验主权重与必需辅助分片后直接读取 `/model`（Strata qwen4 家族建只读软链），命中即短路下载阶段；剩余 3 个（`qwen2.5-0.5b`、`qwen3.6-35b-a3b`、`qwen3.8-flash-next-125b`）所需 GGUF 量化仓库尚未入库，自动回落 aria2c 下载链路，也可通过 [`scripts/download-models.sh`](../scripts/download-models.sh) 预取。

> 注意：模型库按**仓库级**入库，平台预置的完整档位可能包含模板未使用的量化；通用探测会按 `docs/MODEL-FILES-MANIFEST.md` 的文件名做逐文件非空/分片数核验，只有模板所需文件齐全才跳过下载，否则自动回落，不会静默使用残缺权重。

## 四、完整模型明细（732 条）

按功能分类分组，表内「状态」为 `Active` / `Offline`；`Offline` 表示当前可用区尚未缓存该仓库，需平台导入后可用。

### 大语言模型 / 对话推理（248 条）

| 名称 | 仓库（RepoName） | 来源 | 大小 | 状态 | 可用区 ID | 挂载路径 |
|---|---|---|---:|---|---|---|
| huggingface | `.cache/huggingface` | HuggingFace | 1.86 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/.cache/huggingface` |
| BiRefNet | `1038lab/BiRefNet` | ModelScope | 843.89 MiB | Active | 5001,8100,10027 | `/models/ModelScope/1038lab/BiRefNet` |
| FlashVSR | `AI-ModelScope/FlashVSR` | ModelScope | 6.47 GiB | Active | 5001,8100,10027 | `/models/ModelScope/AI-ModelScope/FlashVSR` |
| Ministral-8B-Instruct-2410 | `AI-ModelScope/Ministral-8B-Instruct-2410` | ModelScope | 29.91 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/AI-ModelScope/Ministral-8B-Instruct-2410` |
| Sec-4B | `AI-ModelScope/Sec-4B` | ModelScope | 32.80 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/AI-ModelScope/Sec-4B` |
| Huihui-Qwen3-Omni-30B-A3B-Thinking-abliterated | `ai-toolkit/Huihui-Qwen3-Omni-30B-A3B-Thinking-abliterated` | HuggingFace | 30.23 GiB | Active | 5001,8100,10027 | `/models/HuggingFace/ai-toolkit/Huihui-Qwen3-Omni-30B-A3B-Thinking-abliterated` |
| melbandroformer | `ai-toolkit/melbandroformer` | HuggingFace | 870.60 MiB | Active | 5001,8100,10027 | `/models/HuggingFace/ai-toolkit/melbandroformer` |
| Qwen2.5-Omni-7B | `ai-toolkit/Qwen2.5-Omni-7B` | HuggingFace | 10.34 GiB | Active | 10027,5001,8100 | `/models/HuggingFace/ai-toolkit/Qwen2.5-Omni-7B` |
| wav2vec2-large-xlsr-53-th | `airesearch/wav2vec2-large-xlsr-53-th` | HuggingFace | 1.18 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/airesearch/wav2vec2-large-xlsr-53-th` |
| GPEN-BFR-512 | `akhaliq/GPEN-BFR-512` | HuggingFace | 270.93 MiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/akhaliq/GPEN-BFR-512` |
| ACE_Plus | `ali-vilab/ACE_Plus` | HuggingFace | 2.90 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/ali-vilab/ACE_Plus` |
| Codeformer | `andzhang01/Codeformer` | HuggingFace | 545.00 MiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/andzhang01/Codeformer` |
| google_gemma-4-26B-A4B-it-GGUF | `bartowski/google_gemma-4-26B-A4B-it-GGUF` | HuggingFace | 13.75 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/bartowski/google_gemma-4-26B-A4B-it-GGUF` |
| starcoder2-7b | `bigcode/starcoder2-7b` | ModelScope | 13.37 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/bigcode/starcoder2-7b` |
| adetailer | `Bingsu/adetailer` | HuggingFace | 313.13 MiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/Bingsu/adetailer` |
| Stand-In | `BowenXue/Stand-In` | HuggingFace | 600.17 MiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/BowenXue/Stand-In` |
| HuMo | `bytedance-research/HuMo` | ModelScope | 70.21 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/bytedance-research/HuMo` |
| Phantom | `bytedance-research/Phantom` | HuggingFace | 53.88 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/bytedance-research/Phantom` |
| SUPIR | `camenduru/SUPIR` | HuggingFace | 59.78 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/camenduru/SUPIR` |
| Ovi | `chetwinlow1/Ovi` | HuggingFace | 65.20 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/chetwinlow1/Ovi` |
| ComfyUI_LayerStyle | `chflame163/ComfyUI_LayerStyle` | HuggingFace | 57.81 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/chflame163/ComfyUI_LayerStyle` |
| Anima | `circlestone-labs/Anima` | ModelScope | 16.93 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/circlestone-labs/Anima` |
| Anima-Base-v1.0-Diffusers | `circlestone-labs/Anima-Base-v1.0-Diffusers` | ModelScope | 5.25 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/circlestone-labs/Anima-Base-v1.0-Diffusers` |
| t5-v1_1-xxl-encoder-gguf | `city96/t5-v1_1-xxl-encoder-gguf` | HuggingFace | 52.82 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/city96/t5-v1_1-xxl-encoder-gguf` |
| ace_step_1.5_ComfyUI_files | `Comfy-Org/ace_step_1.5_ComfyUI_files` | ModelScope | 35.77 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/Comfy-Org/ace_step_1.5_ComfyUI_files` |
| Bernini-R | `Comfy-Org/Bernini-R` | ModelScope | 112.76 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/Comfy-Org/Bernini-R` |
| gemma-4 | `Comfy-Org/gemma-4` | HuggingFace | 4.84 GiB | Active | 5001,8100,10027 | `/models/HuggingFace/Comfy-Org/gemma-4` |
| HuMo_ComfyUI | `Comfy-Org/HuMo_ComfyUI` | HuggingFace | 47.08 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/Comfy-Org/HuMo_ComfyUI` |
| marigold-v2-0 | `Comfy-Org/marigold-v2-0` | ModelScope | 24.57 GiB | Active | 5001,8100,10027 | `/models/ModelScope/Comfy-Org/marigold-v2-0` |
| MoGe | `Comfy-Org/MoGe` | ModelScope | 1.31 GiB | Active | 5001,8100,10027 | `/models/ModelScope/Comfy-Org/MoGe` |
| Pixal3D | `Comfy-Org/Pixal3D` | ModelScope | 32.02 GiB | Active | 10027,8100,5001,8300 | `/models/ModelScope/Comfy-Org/Pixal3D` |
| Qwen3.8-27B | `Comfy-Org/Qwen3.8-27B` | ModelScope | 16.10 GiB | Active | 10027,5001,8300,8100 | `/models/ModelScope/Comfy-Org/Qwen3.8-27B` |
| SCAIL-2 | `Comfy-Org/SCAIL-2` | ModelScope | 79.65 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/Comfy-Org/SCAIL-2` |
| SDPose | `Comfy-Org/SDPose` | ModelScope | 2.13 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/Comfy-Org/SDPose` |
| TRELLIS.2 | `Comfy-Org/TRELLIS.2` | ModelScope | 12.66 GiB | Active | 5001,8100,10027 | `/models/ModelScope/Comfy-Org/TRELLIS.2` |
| USO_1.0_Repackaged | `Comfy-Org/USO_1.0_Repackaged` | ModelScope | 20.55 MiB | Active | 5001,8100,10027 | `/models/ModelScope/Comfy-Org/USO_1.0_Repackaged` |
| Yue2 | `Comfy-Org/Yue2` | ModelScope | 12.24 GiB | Active | 10027,5001,8100 | `/models/ModelScope/Comfy-Org/Yue2` |
| Qwen3.5-35B-A3B-AWQ-4bit | `cyankiwi/Qwen3.5-35B-A3B-AWQ-4bit` | ModelScope | 22.81 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/cyankiwi/Qwen3.5-35B-A3B-AWQ-4bit` |
| DeepSeek-V4-Flash | `deepseek-ai/DeepSeek-V4-Flash` | ModelScope | 148.67 GiB | Active | 5001,8200,10027 | `/models/ModelScope/deepseek-ai/DeepSeek-V4-Flash` |
| DeepSeek-V4-Flash-DSpark | `deepseek-ai/DeepSeek-V4-Flash-DSpark` | ModelScope | 155.44 GiB | Active | 5001,10027 | `/models/ModelScope/deepseek-ai/DeepSeek-V4-Flash-DSpark` |
| DeepSeek-V4.1-Flash-1214 | `deepseek-ai/DeepSeek-V4.1-Flash-1214` | ModelScope | 475.26 GiB | Active | 10027 | `/models/ModelScope/deepseek-ai/DeepSeek-V4.1-Flash-1214` |
| melbandroformer-fp32.safetensors | `denisbalon/melbandroformer-fp32.safetensors` | HuggingFace | 870.60 MiB | Active | 10027,8200,8100,5001 | `/models/HuggingFace/denisbalon/melbandroformer-fp32.safetensors` |
| consistence_edit_v2 | `dooszypehnees/consistence_edit_v2` | HuggingFace | 585.16 MiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/dooszypehnees/consistence_edit_v2` |
| Dream-v0-Instruct-7B | `Dream-org/Dream-v0-Instruct-7B` | ModelScope | 14.19 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/Dream-org/Dream-v0-Instruct-7B` |
| Qwen3-VL-4b-Heretic-ComfyUI | `DreamFast/Qwen3-VL-4b-Heretic-ComfyUI` | HuggingFace | 4.50 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/DreamFast/Qwen3-VL-4b-Heretic-ComfyUI` |
| Fast_dLLM_v2_7B | `Efficient-Large-Model/Fast_dLLM_v2_7B` | ModelScope | 14.20 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/Efficient-Large-Model/Fast_dLLM_v2_7B` |
| wav2vec2-large-xlsr-53 | `facebook/wav2vec2-large-xlsr-53` | HuggingFace | 2.36 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/facebook/wav2vec2-large-xlsr-53` |
| models-3.3.0 | `facefusion/models-3.3.0` | HuggingFace | 1.83 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/facefusion/models-3.3.0` |
| buffalo_l | `fireicewolf/buffalo_l` | ModelScope | 325.46 MiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/fireicewolf/buffalo_l` |
| campplus | `gongjy/campplus` | ModelScope | 13.52 MiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/gongjy/campplus` |
| mimi | `gongjy/mimi` | ModelScope | 183.44 MiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/gongjy/mimi` |
| minimind-3o-moe | `gongjy/minimind-3o-moe` | ModelScope | 601.19 MiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/gongjy/minimind-3o-moe` |
| minimind-3o-pytorch | `gongjy/minimind-3o-pytorch` | ModelScope | 1.54 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/gongjy/minimind-3o-pytorch` |
| SenseVoiceSmall | `gongjy/SenseVoiceSmall` | ModelScope | 447.31 MiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/gongjy/SenseVoiceSmall` |
| t5-11b | `google-t5/t5-11b` | HuggingFace | 86.21 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/google-t5/t5-11b` |
| gemma-3-12b-it-qat-q4_0-unquantized | `google/gemma-3-12b-it-qat-q4_0-unquantized` | ModelScope | 22.74 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/google/gemma-3-12b-it-qat-q4_0-unquantized` |
| gemma-3-12b-pt | `google/gemma-3-12b-pt` | HuggingFace | 22.74 GiB | Active | 5001,8100,10027 | `/models/HuggingFace/google/gemma-3-12b-pt` |
| gemma-4-31B-it | `google/gemma-4-31B-it` | ModelScope | 58.28 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/google/gemma-4-31B-it` |
| LLaDA-8B-Instruct | `GSAI-ML/LLaDA-8B-Instruct` | ModelScope | 14.94 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/GSAI-ML/LLaDA-8B-Instruct` |
| Qwen3.5-9B-Uncensored-HauhauCS-Aggressive | `HauhauCS/Qwen3.5-9B-Uncensored-HauhauCS-Aggressive` | HuggingFace | 8.87 GiB | Active | 10027,5001,8100,8200 | `/models/HuggingFace/HauhauCS/Qwen3.5-9B-Uncensored-HauhauCS-Aggressive` |
| Qwen3.6-35B-A3B-Uncensored-HauhauCS-Aggressive | `HauhauCS/Qwen3.6-35B-A3B-Uncensored-HauhauCS-Aggressive` | HuggingFace | 10.86 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/HauhauCS/Qwen3.6-35B-A3B-Uncensored-HauhauCS-Aggressive` |
| HeartCodec-oss | `HeartMuLa/HeartCodec-oss` | ModelScope | 6.18 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/HeartMuLa/HeartCodec-oss` |
| HeartCodec-oss-20260123 | `HeartMuLa/HeartCodec-oss-20260123` | ModelScope | 6.18 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/HeartMuLa/HeartCodec-oss-20260123` |
| HeartMuLa-oss-3B | `HeartMuLa/HeartMuLa-oss-3B` | ModelScope | 14.67 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/HeartMuLa/HeartMuLa-oss-3B` |
| HeartMuLa-RL-oss-3B-20260123 | `HeartMuLa/HeartMuLa-RL-oss-3B-20260123` | ModelScope | 14.67 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/HeartMuLa/HeartMuLa-RL-oss-3B-20260123` |
| HeartTranscriptor-oss | `HeartMuLa/HeartTranscriptor-oss` | ModelScope | 2.85 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/HeartMuLa/HeartTranscriptor-oss` |
| neroued-Qwen4-35B-A3B-NInfer | `hf/neroued-Qwen4-35B-A3B-NInfer` | ModelScope | 31.86 GiB | Active | 10027,8100,5001,8300 | `/models/ModelScope/hf/neroued-Qwen4-35B-A3B-NInfer` |
| HiDream-E1-Full | `HiDream-ai/HiDream-E1-Full` | HuggingFace | 35.49 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/HiDream-ai/HiDream-E1-Full` |
| Huihui-Qwen3-VL-32B-Thinking-abliterated | `huihui-ai/Huihui-Qwen3-VL-32B-Thinking-abliterated` | HuggingFace | 175.12 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/huihui-ai/Huihui-Qwen3-VL-32B-Thinking-abliterated` |
| Huihui-Qwen3.6-27B-abliterated | `huihui-ai/Huihui-Qwen3.6-27B-abliterated` | HuggingFace | 1.08 GiB | Active | 5001,8100,10027 | `/models/HuggingFace/huihui-ai/Huihui-Qwen3.6-27B-abliterated` |
| Huihui-Qwen3.8-27B-abliterated-GGUF | `huihui-ai/Huihui-Qwen3.8-27B-abliterated-GGUF` | HuggingFace | 16.19 GiB | Active | 8300 | `/models/HuggingFace/huihui-ai/Huihui-Qwen3.8-27B-abliterated-GGUF` |
| punc_ct-transformer_cn-en-common-vocab471067-large | `iic/punc_ct-transformer_cn-en-common-vocab471067-large` | ModelScope | 1.11 GiB | Active | 10027,5001,8100,8200,8300 | `/models/ModelScope/iic/punc_ct-transformer_cn-en-common-vocab471067-large` |
| Qwen3.8-27B-DFlash2 | `incoai/Qwen3.8-27B-DFlash2` | ModelScope | 3.58 GiB | Active | 10027,5001,8100 | `/models/ModelScope/incoai/Qwen3.8-27B-DFlash2` |
| Seed-VC | `jaman21/Seed-VC` | ModelScope | 3.67 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/jaman21/Seed-VC` |
| Qwen4-35B-A3B-Basalt | `jesdga/Qwen4-35B-A3B-Basalt` | ModelScope | 89.65 GiB | Active | 10027,8100,8300 | `/models/ModelScope/jesdga/Qwen4-35B-A3B-Basalt` |
| Qwen3.8-27B-Uncensored-GGUF | `JonathanColetti/Qwen3.8-27B-Uncensored-GGUF` | HuggingFace | 213.81 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/JonathanColetti/Qwen3.8-27B-Uncensored-GGUF` |
| FlashVSR-v1.1 | `JunhaoZhuang/FlashVSR-v1.1` | HuggingFace | 6.47 GiB | Active | 5001,8100,8300,10027 | `/models/HuggingFace/JunhaoZhuang/FlashVSR-v1.1` |
| easy_ViTPose | `JunkyByte/easy_ViTPose` | HuggingFace | 82.98 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/JunkyByte/easy_ViTPose` |
| umt5_xxl_fp8_e4m3fn_scaled.safetensors | `junweifeng/umt5_xxl_fp8_e4m3fn_scaled.safetensors` | ModelScope | 6.27 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/junweifeng/umt5_xxl_fp8_e4m3fn_scaled.safetensors` |
| Qwen3.8-27B-NVFP4-GDN | `juzbox/Qwen3.8-27B-NVFP4-GDN` | HuggingFace | 18.18 GiB | Active | 8100,8300,10027 | `/models/HuggingFace/juzbox/Qwen3.8-27B-NVFP4-GDN` |
| vitpose_comfy | `Kijai/vitpose_comfy` | ModelScope | 2.37 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/Kijai/vitpose_comfy` |
| wav2vec2_safetensors | `Kijai/wav2vec2_safetensors` | HuggingFace | 181.31 MiB | Active | 5001,8100,10027 | `/models/HuggingFace/Kijai/wav2vec2_safetensors` |
| F2P | `landon2022/F2P` | HuggingFace | 450.18 MiB | Active | 5001,8100,10027 | `/models/HuggingFace/landon2022/F2P` |
| gemma-3-12b-it-qat-q4_0-unquantized | `Lightricks/gemma-3-12b-it-qat-q4_0-unquantized` | ModelScope | 22.74 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/Lightricks/gemma-3-12b-it-qat-q4_0-unquantized` |
| Autoencoders | `lightx2v/Autoencoders` | ModelScope | 30.72 MiB | Active | 5001,8100,8300,10027 | `/models/ModelScope/lightx2v/Autoencoders` |
| llava-onevision-qwen2-0.5b-ov-hf | `llava-hf/llava-onevision-qwen2-0.5b-ov-hf` | HuggingFace | 10.76 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/llava-hf/llava-onevision-qwen2-0.5b-ov-hf` |
| sd_control_collection | `lllyasviel/sd_control_collection` | ModelScope | 26.22 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/lllyasviel/sd_control_collection` |
| gemma-3-12b-it | `LLM-Research/gemma-3-12b-it` | ModelScope | 22.74 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/LLM-Research/gemma-3-12b-it` |
| gemma-3-1b-pt | `LLM-Research/gemma-3-1b-pt` | ModelScope | 1.90 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/LLM-Research/gemma-3-1b-pt` |
| Llama-4-Scout-17B-16E | `LLM-Research/Llama-4-Scout-17B-16E` | ModelScope | 81.60 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/LLM-Research/Llama-4-Scout-17B-16E` |
| Llama-4-Scout-17B-16E-Instruct | `LLM-Research/Llama-4-Scout-17B-16E-Instruct` | ModelScope | 69.30 GiB | Active | 5001,8100,10027 | `/models/ModelScope/LLM-Research/Llama-4-Scout-17B-16E-Instruct` |
| Meta-Llama-3.1-8B | `LLM-Research/Meta-Llama-3.1-8B` | ModelScope | 29.93 GiB | Active | 5001,8100,10027 | `/models/ModelScope/LLM-Research/Meta-Llama-3.1-8B` |
| Meta-Llama-3.1-8B-Instruct | `LLM-Research/Meta-Llama-3.1-8B-Instruct` | ModelScope | 29.93 GiB | Active | 5001,8100,10027 | `/models/ModelScope/LLM-Research/Meta-Llama-3.1-8B-Instruct` |
| Qwen3-Coder-Next-GGUF | `lmstudio-community/Qwen3-Coder-Next-GGUF` | ModelScope | 185.17 GiB | Active | 5001,8100,10027 | `/models/ModelScope/lmstudio-community/Qwen3-Coder-Next-GGUF` |
| MagicTryOn | `LuckyLiGY/MagicTryOn` | HuggingFace | 46.18 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/LuckyLiGY/MagicTryOn` |
| MERT-v2-FullSong | `m-a-p/MERT-v2-FullSong` | ModelScope | 2.36 GiB | Active | 10027,5001,8100 | `/models/ModelScope/m-a-p/MERT-v2-FullSong` |
| YuE2-3B | `m-a-p/YuE2-3B` | ModelScope | 6.76 GiB | Active | 5001,8100,10027 | `/models/ModelScope/m-a-p/YuE2-3B` |
| TransNetV2 | `magnusdtd/TransNetV2` | HuggingFace | 29.12 MiB | Active | 5001,8100,8200,8300,10027 | `/models/HuggingFace/magnusdtd/TransNetV2` |
| Qwen3.5-9B-Uncensored-HauhauCS-Aggressive-Q4_K_M.gguf | `Manojb/Qwen3.5-9B-Uncensored-HauhauCS-Aggressive-Q4_K_M.gguf` | HuggingFace | 5.24 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/Manojb/Qwen3.5-9B-Uncensored-HauhauCS-Aggressive-Q4_K_M.gguf` |
| InfiniteTalk | `MeiGen-AI/InfiniteTalk` | HuggingFace | 156.98 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/MeiGen-AI/InfiniteTalk` |
| Qwen3.8-27B-DFlash2-EXL3-5.0bpw | `Mia-AiLab/Qwen3.8-27B-DFlash2-EXL3-5.0bpw` | ModelScope | 1.37 GiB | Active | 10027,5001,8100 | `/models/ModelScope/Mia-AiLab/Qwen3.8-27B-DFlash2-EXL3-5.0bpw` |
| Qwen3.8-27B-EXL3-3.5bpw | `Mia-AiLab/Qwen3.8-27B-EXL3-3.5bpw` | ModelScope | 14.31 GiB | Active | 5001,8100,10027 | `/models/ModelScope/Mia-AiLab/Qwen3.8-27B-EXL3-3.5bpw` |
| QWEN-EDIT_360 | `mickmumpitz/QWEN-EDIT_360` | HuggingFace | 281.47 MiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/mickmumpitz/QWEN-EDIT_360` |
| TRELLIS.2-4B | `microsoft/TRELLIS.2-4B` | ModelScope | 15.12 GiB | Active | 5001,8100,10027 | `/models/ModelScope/microsoft/TRELLIS.2-4B` |
| VibeVoice-1.5B | `microsoft/VibeVoice-1.5B` | HuggingFace | 5.04 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/microsoft/VibeVoice-1.5B` |
| leosamsHelloworldXL_helloworldXL70 | `misri/leosamsHelloworldXL_helloworldXL70` | HuggingFace | 25.85 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/misri/leosamsHelloworldXL_helloworldXL70` |
| background_removal | `models/background_removal` | Internal | 1.24 GiB | Active | 5001,8100,10027 | `/models/comfyui/models/background_removal` |
| facedetection | `models/facedetection` | Internal | 185.13 MiB | Active | 8100,5001 | `/models/comfyui/models/facedetection` |
| foley | `models/foley` | Internal | 17.32 GiB | Active | 8100,5001 | `/models/comfyui/models/foley` |
| geometry_estimation | `models/geometry_estimation` | Internal | 1.20 GiB | Active | 10027,5001,8100 | `/models/comfyui/models/geometry_estimation` |
| gguf | `models/gguf` | Internal | 18.58 GiB | Active | 5001,8100,10027 | `/models/comfyui/models/gguf` |
| LLM | `models/LLM` | Internal | 113.64 GiB | Active | 10027,5001,8100,8200 | `/models/comfyui/models/LLM` |
| model_patches | `models/model_patches` | Internal | 1.90 GiB | Active | 5001,8100,10027 | `/models/comfyui/models/model_patches` |
| optical_flow | `models/optical_flow` | Internal | 20.09 MiB | Active | 5001,8100,10027 | `/models/comfyui/models/optical_flow` |
| prompt_generator | `models/prompt_generator` | Internal | 5.62 GiB | Active | 8100,5001 | `/models/comfyui/models/prompt_generator` |
| sams | `models/sams` | Internal | 357.67 MiB | Active | 5001,8100,8200,10027 | `/models/comfyui/models/sams` |
| segformer_b2_clothes | `models/segformer_b2_clothes` | Internal | 208.95 MiB | Active | 5001,8100,10027 | `/models/comfyui/models/segformer_b2_clothes` |
| sharp | `models/sharp` | Internal | 2.62 GiB | Active | 8100,5001 | `/models/comfyui/models/sharp` |
| stt | `models/stt` | Internal | 9.01 GiB | Active | 5001,8100,10027 | `/models/comfyui/models/stt` |
| text_encoders | `models/text_encoders` | Internal | 342.49 GiB | Active | 5001,8100,8200,8300,10027 | `/models/comfyui/models/text_encoders` |
| ultralytics | `models/ultralytics` | Internal | 182.10 MiB | Active | 5001,8100,8200,10027 | `/models/comfyui/models/ultralytics` |
| unet | `models/unet` | Internal | 85.75 GiB | Active | 5001,8100,8200,10027 | `/models/comfyui/models/unet` |
| m3e-large | `moka-ai/m3e-large` | HuggingFace | 1.21 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/moka-ai/m3e-large` |
| Qwen3-VL-8B-Instruct-abliterated-v2.0-GGUF | `mradermacher/Qwen3-VL-8B-Instruct-abliterated-v2.0-GGUF` | HuggingFace | 4.68 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/mradermacher/Qwen3-VL-8B-Instruct-abliterated-v2.0-GGUF` |
| gfpgan-v1.3 | `nlightcho/gfpgan-v1.3` | HuggingFace | 332.48 MiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/nlightcho/gfpgan-v1.3` |
| gfpgan_v14 | `nlightcho/gfpgan_v14` | HuggingFace | 518.29 MiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/nlightcho/gfpgan_v14` |
| nunchaku-t5 | `nunchaku-tech/nunchaku-t5` | HuggingFace | 2.78 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/nunchaku-tech/nunchaku-t5` |
| NVIDIA-Nemotron-3-Nano-30B-A3B-BF16 | `nv-community/NVIDIA-Nemotron-3-Nano-30B-A3B-BF16` | ModelScope | 58.84 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/nv-community/NVIDIA-Nemotron-3-Nano-30B-A3B-BF16` |
| NVIDIA-Nemotron-3.5-Decision-8B-NVFP4 | `nv-community/NVIDIA-Nemotron-3.5-Decision-8B-NVFP4` | ModelScope | 6.62 GiB | Active | 10027,8300,8100 | `/models/ModelScope/nv-community/NVIDIA-Nemotron-3.5-Decision-8B-NVFP4` |
| bigvgan_v2_22khz_80band_256x | `nvidia/bigvgan_v2_22khz_80band_256x` | HuggingFace | 3.53 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/nvidia/bigvgan_v2_22khz_80band_256x` |
| gpt-oss-20b | `openai/gpt-oss-20b` | HuggingFace | 38.47 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/openai/gpt-oss-20b` |
| MiniCPM-2B-sft-bf16 | `openbmb/MiniCPM-2B-sft-bf16` | ModelScope | 5.08 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/openbmb/MiniCPM-2B-sft-bf16` |
| MiniCPM-V-2_6 | `OpenBMB/MiniCPM-V-2_6` | ModelScope | 15.10 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/OpenBMB/MiniCPM-V-2_6` |
| MiniCPM-V-4_5 | `openbmb/MiniCPM-V-4_5` | HuggingFace | 16.21 GiB | Active | 5001,8100,10027 | `/models/HuggingFace/openbmb/MiniCPM-V-4_5` |
| VisRAG-Ret | `OpenBMB/VisRAG-Ret` | ModelScope | 6.41 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/OpenBMB/VisRAG-Ret` |
| VoxCPM2 | `OpenBMB/VoxCPM2` | ModelScope | 4.62 GiB | Active | 5001,8100,8200,8300,10027 | `/models/ModelScope/OpenBMB/VoxCPM2` |
| Llama-3.1-8B-Lexi-Uncensored-V2 | `Orenguteng/Llama-3.1-8B-Lexi-Uncensored-V2` | HuggingFace | 14.97 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/Orenguteng/Llama-3.1-8B-Lexi-Uncensored-V2` |
| ace_step_1.5_ComfyUI_files | `ostris/ace_step_1.5_ComfyUI_files` | HuggingFace | 23.50 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/ostris/ace_step_1.5_ComfyUI_files` |
| 4xNomos8kSCHAT-L | `Phips/4xNomos8kSCHAT-L` | HuggingFace | 157.64 MiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/Phips/4xNomos8kSCHAT-L` |
| Ditto_models | `QingyanBai/Ditto_models` | HuggingFace | 17.72 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/QingyanBai/Ditto_models` |
| qwen2-1.5b-instruct | `qwen/qwen2-1.5b-instruct` | Sinapisai | 2.89 GiB | Active | 8300 | `/models/Sinapisai/qwen/qwen2-1.5b-instruct` |
| qwen2.5-0.5b-instruct | `qwen/qwen2.5-0.5b-instruct` | Sinapisai | 953.30 MiB | Active | 8300 | `/models/Sinapisai/qwen/qwen2.5-0.5b-instruct` |
| Qwen2.5-0.5B-Instruct | `Qwen/Qwen2.5-0.5B-Instruct` | ModelScope | 953.30 MiB | Active | 5001,8100,10027 | `/models/ModelScope/Qwen/Qwen2.5-0.5B-Instruct` |
| qwen2.5-1.5b-instruct | `qwen/qwen2.5-1.5b-instruct` | Sinapisai | 2.89 GiB | Active | 8300 | `/models/Sinapisai/qwen/qwen2.5-1.5b-instruct` |
| Qwen2.5-14B-Instruct-GPTQ-Int4 | `Qwen/Qwen2.5-14B-Instruct-GPTQ-Int4` | ModelScope | 9.31 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/Qwen/Qwen2.5-14B-Instruct-GPTQ-Int4` |
| Qwen2.5-3B-Instruct | `Qwen/Qwen2.5-3B-Instruct` | ModelScope | 5.76 GiB | Active | 5001,8100,10027 | `/models/ModelScope/Qwen/Qwen2.5-3B-Instruct` |
| Qwen2.5-72B-Instruct | `Qwen/Qwen2.5-72B-Instruct` | ModelScope | 135.44 GiB | Active | 10027 | `/models/ModelScope/Qwen/Qwen2.5-72B-Instruct` |
| Qwen2.5-7B-Instruct | `Qwen/Qwen2.5-7B-Instruct` | ModelScope | 14.20 GiB | Active | 5001,8100,10027 | `/models/ModelScope/Qwen/Qwen2.5-7B-Instruct` |
| Qwen2.5-Coder-7B-Instruct | `Qwen/Qwen2.5-Coder-7B-Instruct` | ModelScope | 14.20 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/Qwen/Qwen2.5-Coder-7B-Instruct` |
| Qwen2.5-Omni-7B | `Qwen/Qwen2.5-Omni-7B` | ModelScope | 20.84 GiB | Active | 10027,8100,5001 | `/models/ModelScope/Qwen/Qwen2.5-Omni-7B` |
| Qwen2.5-VL-3B-Instruct | `Qwen/Qwen2.5-VL-3B-Instruct` | ModelScope | 7.00 GiB | Active | 5001,8100,10027 | `/models/ModelScope/Qwen/Qwen2.5-VL-3B-Instruct` |
| Qwen2.5-VL-72B-Instruct | `Qwen/Qwen2.5-VL-72B-Instruct` | ModelScope | 136.75 GiB | Active | 10027 | `/models/ModelScope/Qwen/Qwen2.5-VL-72B-Instruct` |
| qwen3-0.6b | `qwen/qwen3-0.6b` | Sinapisai | 1.41 GiB | Active | 10027,8100,8300 | `/models/Sinapisai/qwen/qwen3-0.6b` |
| Qwen3-0.6B | `Qwen/Qwen3-0.6B` | ModelScope | 1.41 GiB | Active | 5001,8100,10027 | `/models/ModelScope/Qwen/Qwen3-0.6B` |
| qwen3-1.7b | `qwen/qwen3-1.7b` | Sinapisai | 3.80 GiB | Active | 8300 | `/models/Sinapisai/qwen/qwen3-1.7b` |
| Qwen3-14B | `Qwen/Qwen3-14B` | ModelScope | 27.52 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/Qwen/Qwen3-14B` |
| Qwen3-32B | `Qwen/Qwen3-32B` | ModelScope | 61.04 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/Qwen/Qwen3-32B` |
| Qwen3-32B-FP8 | `Qwen/Qwen3-32B-FP8` | ModelScope | 31.98 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/Qwen/Qwen3-32B-FP8` |
| Qwen3-32B-GGUF | `Qwen/Qwen3-32B-GGUF` | ModelScope | 118.57 GiB | Active | 5001,8100,10027 | `/models/ModelScope/Qwen/Qwen3-32B-GGUF` |
| Qwen3-4B | `Qwen/Qwen3-4B` | ModelScope | 7.51 GiB | Active | 5001,8100,10027 | `/models/ModelScope/Qwen/Qwen3-4B` |
| Qwen3-8B | `Qwen/Qwen3-8B` | ModelScope | 15.27 GiB | Active | 5001,8100,10027 | `/models/ModelScope/Qwen/Qwen3-8B` |
| Qwen3-Coder-30B-A3B-Instruct | `Qwen/Qwen3-Coder-30B-A3B-Instruct` | ModelScope | 56.89 GiB | Active | 5001,8100,10027 | `/models/ModelScope/Qwen/Qwen3-Coder-30B-A3B-Instruct` |
| Qwen3-Next-80B-A3B-Instruct | `Qwen/Qwen3-Next-80B-A3B-Instruct` | ModelScope | 151.51 GiB | Active | 10027 | `/models/ModelScope/Qwen/Qwen3-Next-80B-A3B-Instruct` |
| Qwen3-Omni-30B-A3B-Instruct | `Qwen/Qwen3-Omni-30B-A3B-Instruct` | ModelScope | 65.69 GiB | Active | 5001,8100,10027 | `/models/ModelScope/Qwen/Qwen3-Omni-30B-A3B-Instruct` |
| Qwen3-VL-30B-A3B-Instruct | `Qwen/Qwen3-VL-30B-A3B-Instruct` | ModelScope | 57.88 GiB | Active | 5001,8100,10027 | `/models/ModelScope/Qwen/Qwen3-VL-30B-A3B-Instruct` |
| Qwen3-VL-32B-Instruct | `Qwen/Qwen3-VL-32B-Instruct` | ModelScope | 62.14 GiB | Active | 5001,8100,10027 | `/models/ModelScope/Qwen/Qwen3-VL-32B-Instruct` |
| Qwen3-VL-32B-Thinking | `Qwen/Qwen3-VL-32B-Thinking` | ModelScope | 62.14 GiB | Active | 5001,8100,10027 | `/models/ModelScope/Qwen/Qwen3-VL-32B-Thinking` |
| Qwen3-VL-32B-Thinking-FP8 | `Qwen/Qwen3-VL-32B-Thinking-FP8` | ModelScope | 33.09 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/Qwen/Qwen3-VL-32B-Thinking-FP8` |
| qwen3-vl-4b-instruct | `qwen/qwen3-vl-4b-instruct` | Sinapisai | 8.28 GiB | Active | 8300 | `/models/Sinapisai/qwen/qwen3-vl-4b-instruct` |
| Qwen3-VL-4B-Instruct | `Qwen/Qwen3-VL-4B-Instruct` | ModelScope | 8.28 GiB | Active | 5001,8100,10027 | `/models/ModelScope/Qwen/Qwen3-VL-4B-Instruct` |
| Qwen3-VL-8B-Instruct | `Qwen/Qwen3-VL-8B-Instruct` | ModelScope | 16.34 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/Qwen/Qwen3-VL-8B-Instruct` |
| qwen3.5-0.8b | `qwen/qwen3.5-0.8b` | Sinapisai | 1.65 GiB | Active | 8300 | `/models/Sinapisai/qwen/qwen3.5-0.8b` |
| Qwen3.5-0.8B | `Qwen/Qwen3.5-0.8B` | ModelScope | 1.65 GiB | Active | 5001,8100,10027 | `/models/ModelScope/Qwen/Qwen3.5-0.8B` |
| Qwen3.5-27B | `Qwen/Qwen3.5-27B` | ModelScope | 51.77 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/Qwen/Qwen3.5-27B` |
| Qwen3.5-27B-FP8 | `Qwen/Qwen3.5-27B-FP8` | ModelScope | 28.77 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/Qwen/Qwen3.5-27B-FP8` |
| Qwen3.5-27b-GPTQ-Int4 | `Qwen/Qwen3.5-27b-GPTQ-Int4` | ModelScope | 28.18 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/Qwen/Qwen3.5-27b-GPTQ-Int4` |
| qwen3.5-2b | `qwen/qwen3.5-2b` | Sinapisai | 4.26 GiB | Active | 8300 | `/models/Sinapisai/qwen/qwen3.5-2b` |
| Qwen3.5-35B-A3B | `Qwen/Qwen3.5-35B-A3B` | ModelScope | 66.99 GiB | Active | 5001,8100,10027 | `/models/ModelScope/Qwen/Qwen3.5-35B-A3B` |
| Qwen3.5-35B-A3B-FP8 | `Qwen/Qwen3.5-35B-A3B-FP8` | ModelScope | 34.92 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/Qwen/Qwen3.5-35B-A3B-FP8` |
| qwen3.5-4b | `qwen/qwen3.5-4b` | Sinapisai | 8.70 GiB | Active | 10027,8300 | `/models/Sinapisai/qwen/qwen3.5-4b` |
| Qwen3.5-9B | `Qwen/Qwen3.5-9B` | ModelScope | 18.00 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/Qwen/Qwen3.5-9B` |
| Qwen3.6-35B-A3B-FP8 | `Qwen/Qwen3.6-35B-A3B-FP8` | ModelScope | 34.92 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/Qwen/Qwen3.6-35B-A3B-FP8` |
| Qwen3.8-27B | `Qwen/Qwen3.8-27B` | ModelScope | 51.77 GiB | Active | 5001,8100,10027 | `/models/ModelScope/Qwen/Qwen3.8-27B` |
| Qwen3.8-27B-FP8 | `Qwen/Qwen3.8-27B-FP8` | ModelScope | 28.77 GiB | Active | 5001,8100,10027,8300,8200 | `/models/ModelScope/Qwen/Qwen3.8-27B-FP8` |
| Qwen3.8-Flash-Next-FP8 | `Qwen/Qwen3.8-Flash-Next-FP8` | ModelScope | 172.82 GiB | Active | 10027,8300 | `/models/ModelScope/Qwen/Qwen3.8-Flash-Next-FP8` |
| Qwen4-35B-A3B | `Qwen/Qwen4-35B-A3B` | ModelScope | 105.87 GiB | Active | 5001,8100,8300,10027 | `/models/ModelScope/Qwen/Qwen4-35B-A3B` |
| Qwen4-35B-A3B-FP8 | `Qwen/Qwen4-35B-A3B-FP8` | ModelScope | 56.07 GiB | Active | 10027,8100,5001,8300 | `/models/ModelScope/Qwen/Qwen4-35B-A3B-FP8` |
| mox_oneObsession_v16Noobai | `qwen7894/mox_oneObsession_v16Noobai` | ModelScope | 6.46 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/qwen7894/mox_oneObsession_v16Noobai` |
| Qwen3.8-27B-NVFP4 | `RadixArk/Qwen3.8-27B-NVFP4` | ModelScope | 20.44 GiB | Active | 5001,8100,10027 | `/models/ModelScope/RadixArk/Qwen3.8-27B-NVFP4` |
| Qwen3.8-Flash-Next-NVFP4 | `RadixArk/Qwen3.8-Flash-Next-NVFP4` | ModelScope | 125.96 GiB | Active | 5001,8100,10027 | `/models/ModelScope/RadixArk/Qwen3.8-Flash-Next-NVFP4` |
| Qwen4-35B-A3B-Dflash2 | `RadixArk/Qwen4-35B-A3B-Dflash2` | ModelScope | 753.73 MiB | Active | 10027,8300 | `/models/ModelScope/RadixArk/Qwen4-35B-A3B-Dflash2` |
| Qwen4-35B-A3B-NVFP4 | `RadixArk/Qwen4-35B-A3B-NVFP4` | ModelScope | 43.70 GiB | Active | 10027,8300 | `/models/ModelScope/RadixArk/Qwen4-35B-A3B-NVFP4` |
| KEEP_models | `rcfeng/KEEP_models` | HuggingFace | 790.52 MiB | Active | 5001,8100,8300,10027 | `/models/HuggingFace/rcfeng/KEEP_models` |
| Qwen3.8-27B-AEON-ULTIMATE-UNCENSORED-NVFP4 | `sakamakismile/Qwen3.8-27B-AEON-ULTIMATE-UNCENSORED-NVFP4` | HuggingFace | 19.17 GiB | Active | 5001,8100,10027 | `/models/HuggingFace/sakamakismile/Qwen3.8-27B-AEON-ULTIMATE-UNCENSORED-NVFP4` |
| Satori-7B-Round2 | `Satori-reasoning/Satori-7B-Round2` | HuggingFace | 14.20 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/Satori-reasoning/Satori-7B-Round2` |
| SenseNova-U1-A3B-MoT-SFT | `SenseNova/SenseNova-U1-A3B-MoT-SFT` | ModelScope | 72.26 GiB | Active | 8200 | `/models/ModelScope/SenseNova/SenseNova-U1-A3B-MoT-SFT` |
| SenseNova-U1.5-8B-MoT | `SenseNova/SenseNova-U1.5-8B-MoT` | ModelScope | 32.66 GiB | Active | 8300,10027 | `/models/ModelScope/SenseNova/SenseNova-U1.5-8B-MoT` |
| SenseNova-U1.6-8B-MoT | `SenseNova/SenseNova-U1.6-8B-MoT` | ModelScope | 32.66 GiB | Active | 5001,8100,8300,10027 | `/models/ModelScope/SenseNova/SenseNova-U1.6-8B-MoT` |
| chilloutmix | `Serenak/chilloutmix` | HuggingFace | 568.82 MiB | Active | 5001,8100,10027 | `/models/HuggingFace/Serenak/chilloutmix` |
| FsfairX-LLaMA3-RM-v0.1 | `sfairXC/FsfairX-LLaMA3-RM-v0.1` | HuggingFace | 13.99 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/sfairXC/FsfairX-LLaMA3-RM-v0.1` |
| Llama-2-13b | `shakechen/Llama-2-13b` | ModelScope | 24.25 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/shakechen/Llama-2-13b` |
| Llama-2-7b-chat-hf | `shakechen/Llama-2-7b-chat-hf` | ModelScope | 25.10 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/shakechen/Llama-2-7b-chat-hf` |
| Llama-2-7b-hf | `shakechen/Llama-2-7b-hf` | ModelScope | 25.11 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/shakechen/Llama-2-7b-hf` |
| AWPortrait-Z | `Shakker-Labs/AWPortrait-Z` | HuggingFace | 648.81 MiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/Shakker-Labs/AWPortrait-Z` |
| ComfyUI-sams | `shiertier/ComfyUI-sams` | ModelScope | 7.86 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/shiertier/ComfyUI-sams` |
| vitmatte | `shiertier/vitmatte` | HuggingFace | 197.08 MiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/shiertier/vitmatte` |
| Qwopus3.8-27B-Flash-NVFP4-MTP | `Shiftedx/Qwopus3.8-27B-Flash-NVFP4-MTP` | HuggingFace | 18.34 GiB | Active | 5001,8100,10027 | `/models/HuggingFace/Shiftedx/Qwopus3.8-27B-Flash-NVFP4-MTP` |
| SoulX-FlashTalk-14B | `Soul-AILab/SoulX-FlashTalk-14B` | ModelScope | 50.72 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/Soul-AILab/SoulX-FlashTalk-14B` |
| Step3-VL-10B | `stepfun-ai/Step3-VL-10B` | ModelScope | 18.96 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/stepfun-ai/Step3-VL-10B` |
| SenseNova-U1.5-Comfy | `t8star/SenseNova-U1.5-Comfy` | HuggingFace | 32.66 GiB | Active | 5001,8100,10027 | `/models/HuggingFace/t8star/SenseNova-U1.5-Comfy` |
| SDPose-Body | `teemosliang/SDPose-Body` | HuggingFace | 4.93 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/teemosliang/SDPose-Body` |
| SDPose-Wholebody | `teemosliang/SDPose-Wholebody` | HuggingFace | 4.95 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/teemosliang/SDPose-Wholebody` |
| AuK | `Tencent-Hunyuan/AuK` | ModelScope | 5.70 GiB | Active | 5001,8100,10027 | `/models/ModelScope/Tencent-Hunyuan/AuK` |
| AuK-Flash | `Tencent-Hunyuan/AuK-Flash` | ModelScope | 5.70 GiB | Active | 5001,8100,10027 | `/models/ModelScope/Tencent-Hunyuan/AuK-Flash` |
| Hunyuan-0.5B-Pretrain | `tencent/Hunyuan-0.5B-Pretrain` | HuggingFace | 1.01 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/tencent/Hunyuan-0.5B-Pretrain` |
| Hunyuan3D-2.1 | `tencent/Hunyuan3D-2.1` | HuggingFace | 7.21 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/tencent/Hunyuan3D-2.1` |
| HunyuanWorld-1 | `tencent/HunyuanWorld-1` | HuggingFace | 1.45 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/tencent/HunyuanWorld-1` |
| Pixal3D | `TencentARC/Pixal3D` | ModelScope | 22.39 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/TencentARC/Pixal3D` |
| chinese-wav2vec2-base | `TencentGameMate/chinese-wav2vec2-base` | HuggingFace | 1.42 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/TencentGameMate/chinese-wav2vec2-base` |
| 10Eros-Max | `TenStrip/10Eros-Max` | HuggingFace | 58.59 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/TenStrip/10Eros-Max` |
| Qwen3.8-27B-GGUF | `unsloth/Qwen3.8-27B-GGUF` | ModelScope | 18.47 GiB | Active | 8100,10027 | `/models/ModelScope/unsloth/Qwen3.8-27B-GGUF` |
| Qwen4-35B-A3B-GGUF | `unsloth/Qwen4-35B-A3B-GGUF` | ModelScope | 932.87 GiB | Active | 10027,8200,8300,8100 | `/models/ModelScope/unsloth/Qwen4-35B-A3B-GGUF` |
| OmniShotCut_v1.5 | `uva-cv-lab/OmniShotCut_v1.5` | HuggingFace | 201.48 MiB | Active | 10027,8200,8300,5001,8100 | `/models/HuggingFace/uva-cv-lab/OmniShotCut_v1.5` |
| Qwen3.8-27B-Uncensored-HauhauCS-Aggressive-MTP-GGUF-Q4_K_P | `Vincentt/Qwen3.8-27B-Uncensored-HauhauCS-Aggressive-MTP-GGUF-Q4_K_P` | HuggingFace | 16.69 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/Vincentt/Qwen3.8-27B-Uncensored-HauhauCS-Aggressive-MTP-GGUF-Q4_K_P` |
| BiRefNet | `ViperYX/BiRefNet` | HuggingFace | 3.07 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/ViperYX/BiRefNet` |
| Anything_to_Real_Characters_2511 | `WarmBloodAban/Anything_to_Real_Characters_2511` | HuggingFace | 337.68 MiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/WarmBloodAban/Anything_to_Real_Characters_2511` |
| VibeVoice-Large-pt | `WestZhang/VibeVoice-Large-pt` | HuggingFace | 17.40 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/WestZhang/VibeVoice-Large-pt` |
| llava-llama-3-8b-v1_1-transformers | `xtuner/llava-llama-3-8b-v1_1-transformers` | HuggingFace | 15.61 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/xtuner/llava-llama-3-8b-v1_1-transformers` |
| DreamID-V | `XuGuo699/DreamID-V` | HuggingFace | 12.02 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/XuGuo699/DreamID-V` |
| selfie_multiclass_256x256 | `yolain/selfie_multiclass_256x256` | HuggingFace | 16.36 MiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/yolain/selfie_multiclass_256x256` |
| SCAIL-Preview | `zai-org/SCAIL-Preview` | HuggingFace | 43.97 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/zai-org/SCAIL-Preview` |
| GLM-4.7-Flash | `ZhipuAI/GLM-4.7-Flash` | ModelScope | 58.18 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/ZhipuAI/GLM-4.7-Flash` |
| AI_model | `zhl438443467/AI_model` | ModelScope | 130.68 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/zhl438443467/AI_model` |
| HiDream-I1_ComfyUI | `Comfy-Org/HiDream-I1_ComfyUI` | HuggingFace | 86.85 GiB | Offline |  | `/models/HuggingFace/Comfy-Org/HiDream-I1_ComfyUI` |
| SCAIL-2 | `Comfy-Org/SCAIL-2` | HuggingFace | 16.48 GiB | Offline |  | `/models/HuggingFace/Comfy-Org/SCAIL-2` |
| DeepSeek-R1-0528 | `deepseek-ai/DeepSeek-R1-0528` | HuggingFace | 27.73 GiB | Offline |  | `/models/HuggingFace/deepseek-ai/DeepSeek-R1-0528` |
| DeepSeek-R1-Distill-Llama-70B | `deepseek-ai/DeepSeek-R1-Distill-Llama-70B` | HuggingFace | 131.43 GiB | Offline |  | `/models/HuggingFace/deepseek-ai/DeepSeek-R1-Distill-Llama-70B` |
| DeepSeek-R1-Distill-Llama-8B | `deepseek-ai/DeepSeek-R1-Distill-Llama-8B` | HuggingFace | 14.97 GiB | Offline |  | `/models/HuggingFace/deepseek-ai/DeepSeek-R1-Distill-Llama-8B` |
| DeepSeek-R1-Distill-Qwen-1.5B | `deepseek-ai/DeepSeek-R1-Distill-Qwen-1.5B` | HuggingFace | 3.32 GiB | Offline |  | `/models/HuggingFace/deepseek-ai/DeepSeek-R1-Distill-Qwen-1.5B` |
| DeepSeek-R1-Distill-Qwen-14B | `deepseek-ai/DeepSeek-R1-Distill-Qwen-14B` | HuggingFace | 29.37 GiB | Offline |  | `/models/HuggingFace/deepseek-ai/DeepSeek-R1-Distill-Qwen-14B` |
| DeepSeek-R1-Distill-Qwen-32B | `deepseek-ai/DeepSeek-R1-Distill-Qwen-32B` | HuggingFace | 61.03 GiB | Offline |  | `/models/HuggingFace/deepseek-ai/DeepSeek-R1-Distill-Qwen-32B` |
| DeepSeek-R1-Distill-Qwen-7B | `deepseek-ai/DeepSeek-R1-Distill-Qwen-7B` | HuggingFace | 14.19 GiB | Offline |  | `/models/HuggingFace/deepseek-ai/DeepSeek-R1-Distill-Qwen-7B` |
| Janus-Pro-7B | `deepseek-ai/Janus-Pro-7B` | HuggingFace | 13.83 GiB | Offline |  | `/models/HuggingFace/deepseek-ai/Janus-Pro-7B` |
| Qwen3-VL-32B-Thinking | `Qwen/Qwen3-VL-32B-Thinking` | HuggingFace | 62.14 GiB | Offline |  | `/models/HuggingFace/Qwen/Qwen3-VL-32B-Thinking` |
| Qwen3-VL-4B-Instruct | `Qwen/Qwen3-VL-4B-Instruct` | HuggingFace | 8.28 GiB | Offline |  | `/models/HuggingFace/Qwen/Qwen3-VL-4B-Instruct` |
| Qwen3.5-122B-A10B-GPTQ-Int4 | `Qwen/Qwen3.5-122B-A10B-GPTQ-Int4` | HuggingFace | 71.98 GiB | Offline |  | `/models/HuggingFace/Qwen/Qwen3.5-122B-A10B-GPTQ-Int4` |
| Qwen3-Next-80B-A3B-Instruct-bnb-4bit | `unsloth/Qwen3-Next-80B-A3B-Instruct-bnb-4bit` | ModelScope | 9.32 GiB | Offline |  | `/models/ModelScope/unsloth/Qwen3-Next-80B-A3B-Instruct-bnb-4bit` |
| GLM-5-FP8 | `ZhipuAI/GLM-5-FP8` | ModelScope | 704.27 GiB | Offline |  | `/models/ModelScope/ZhipuAI/GLM-5-FP8` |

### 视频与动态生成（125 条）

| 名称 | 仓库（RepoName） | 来源 | 大小 | 状态 | 可用区 ID | 挂载路径 |
|---|---|---|---:|---|---|---|
| MiniMax-H3-GGUF | `Abiray/MiniMax-H3-GGUF` | ModelScope | 46.00 GiB | Active | 5001,8100,10027 | `/models/ModelScope/Abiray/MiniMax-H3-GGUF` |
| Minimax-H3-nvfp4-INT4-INT8-Convrot | `Abiray/Minimax-H3-nvfp4-INT4-INT8-Convrot` | HuggingFace | 11.67 GiB | Active | 10027 | `/models/HuggingFace/Abiray/Minimax-H3-nvfp4-INT4-INT8-Convrot` |
| Wan2.2-I2V-A14B-Diffusers-bf16 | `ai-toolkit/Wan2.2-I2V-A14B-Diffusers-bf16` | HuggingFace | 53.23 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/ai-toolkit/Wan2.2-I2V-A14B-Diffusers-bf16` |
| Wan2.2-T2V-A14B-Diffusers-bf16 | `ai-toolkit/Wan2.2-T2V-A14B-Diffusers-bf16` | HuggingFace | 53.23 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/ai-toolkit/Wan2.2-T2V-A14B-Diffusers-bf16` |
| minimax_h3_hybrid_fl2va_ref2va_b25-49-int8.safetensors | `alex191/minimax_h3_hybrid_fl2va_ref2va_b25-49-int8.safetensors` | ModelScope | 19.53 GiB | Active | 5001,8100,8300,10027 | `/models/ModelScope/alex191/minimax_h3_hybrid_fl2va_ref2va_b25-49-int8.safetensors` |
| minimax_h3_turbo_v4_step600_ema_pruned_comfyui.safetensors | `alex191/minimax_h3_turbo_v4_step600_ema_pruned_comfyui.safetensors` | ModelScope | 591.55 MiB | Active | 5001,8100,8300,10027 | `/models/ModelScope/alex191/minimax_h3_turbo_v4_step600_ema_pruned_comfyui.safetensors` |
| Wan2.1-I2V-14B-480P-gguf | `city96/Wan2.1-I2V-14B-480P-gguf` | HuggingFace | 99.31 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/city96/Wan2.1-I2V-14B-480P-gguf` |
| HunyuanVideo_1.5_repackaged | `Comfy-Org/HunyuanVideo_1.5_repackaged` | HuggingFace | 190.89 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/Comfy-Org/HunyuanVideo_1.5_repackaged` |
| ltx-2 | `Comfy-Org/ltx-2` | HuggingFace | 57.15 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/Comfy-Org/ltx-2` |
| MiniMax-H3 | `Comfy-Org/MiniMax-H3` | HuggingFace | 3.96 GiB | Active | 5001,8100,8300,10027 | `/models/HuggingFace/Comfy-Org/MiniMax-H3` |
| MiniMax-H3 | `Comfy-Org/MiniMax-H3` | ModelScope | 489.12 GiB | Active | 5001,8100,10027,8300 | `/models/ModelScope/Comfy-Org/MiniMax-H3` |
| MiniMax-H3-Image | `Comfy-Org/MiniMax-H3-Image` | ModelScope | 116.51 GiB | Active | 8100,8200,8300,10027 | `/models/ModelScope/Comfy-Org/MiniMax-H3-Image` |
| Wan-Animate-2 | `Comfy-Org/Wan-Animate-2` | HuggingFace | 15.51 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/Comfy-Org/Wan-Animate-2` |
| Wan_2.1_ComfyUI_repackaged | `Comfy-Org/Wan_2.1_ComfyUI_repackaged` | HuggingFace | 311.26 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/Comfy-Org/Wan_2.1_ComfyUI_repackaged` |
| Wan_2.2_ComfyUI_Repackaged | `Comfy-Org/Wan_2.2_ComfyUI_Repackaged` | HuggingFace | 500.17 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/Comfy-Org/Wan_2.2_ComfyUI_Repackaged` |
| LTX_Video | `DeepBeepMeep/LTX_Video` | HuggingFace | 116.65 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/DeepBeepMeep/LTX_Video` |
| Wan2.1 | `DeepBeepMeep/Wan2.1` | HuggingFace | 41.21 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/DeepBeepMeep/Wan2.1` |
| Wan2.2 | `DeepBeepMeep/Wan2.2` | HuggingFace | 121.40 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/DeepBeepMeep/Wan2.2` |
| AniWan_I2V_14B_720P_GGUF | `DesignerAZ/AniWan_I2V_14B_720P_GGUF` | ModelScope | 20.67 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/DesignerAZ/AniWan_I2V_14B_720P_GGUF` |
| lightx2v_it2v_adaptive_fusionv_1.safetensors | `eddy1111111/lightx2v_it2v_adaptive_fusionv_1.safetensors` | ModelScope | 21.69 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/eddy1111111/lightx2v_it2v_adaptive_fusionv_1.safetensors` |
| Qwen3-VL-32B-Ultra-Heretic-H3-ComfyUI-INT8-ConvRot | `ethanfel/Qwen3-VL-32B-Ultra-Heretic-H3-ComfyUI-INT8-ConvRot` | HuggingFace | 115.98 GiB | Active | 8100,10027 | `/models/HuggingFace/ethanfel/Qwen3-VL-32B-Ultra-Heretic-H3-ComfyUI-INT8-ConvRot` |
| FastH3-Omni-Comfy | `FastVideo/FastH3-Omni-Comfy` | ModelScope | 157.78 GiB | Active | 10027,5001,8300,8100 | `/models/ModelScope/FastVideo/FastH3-Omni-Comfy` |
| FastVideo-FastH3-4-step-Preview-v1-VSA-DataFree | `FastVideo/FastVideo-FastH3-4-step-Preview-v1-VSA-DataFree` | ModelScope | 137.71 GiB | Active | 5001,8100,10027 | `/models/ModelScope/FastVideo/FastVideo-FastH3-4-step-Preview-v1-VSA-DataFree` |
| FastVideo-FastH3-Comfy | `FastVideo/FastVideo-FastH3-Comfy` | ModelScope | 20.61 GiB | Active | 5001,8200,10027 | `/models/ModelScope/FastVideo/FastVideo-FastH3-Comfy` |
| FastVideo-Minimax-FastH3-Preview-v0.2 | `FastVideo/FastVideo-Minimax-FastH3-Preview-v0.2` | ModelScope | 137.71 GiB | Active | 5001,8100,10027 | `/models/ModelScope/FastVideo/FastVideo-Minimax-FastH3-Preview-v0.2` |
| DasiwaMinimaxH3_dasiwaHybridV2_int8 | `feixiangdedaxigua/DasiwaMinimaxH3_dasiwaHybridV2_int8` | ModelScope | 19.53 GiB | Active | 10027 | `/models/ModelScope/feixiangdedaxigua/DasiwaMinimaxH3_dasiwaHybridV2_int8` |
| DasiwaH3mirror | `frauleinpiss/DasiwaH3mirror` | HuggingFace | 31.70 GiB | Active | 5001,8100,10027 | `/models/HuggingFace/frauleinpiss/DasiwaH3mirror` |
| MiniMax-H3-Remix | `FX-FeiHou/MiniMax-H3-Remix` | HuggingFace | 31.67 GiB | Active | 10027,5001,8100 | `/models/HuggingFace/FX-FeiHou/MiniMax-H3-Remix` |
| Ltx2.3-Licon-VBVR-I2V-390K-R32 | `fyg0518/Ltx2.3-Licon-VBVR-I2V-390K-R32` | ModelScope | 528.34 MiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/fyg0518/Ltx2.3-Licon-VBVR-I2V-390K-R32` |
| Wan22_Bernini_HIGH_fp8_e4m3fn_scaled.safetensors | `GDGDFDFG/Wan22_Bernini_HIGH_fp8_e4m3fn_scaled.safetensors` | HuggingFace | 14.51 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/GDGDFDFG/Wan22_Bernini_HIGH_fp8_e4m3fn_scaled.safetensors` |
| Wan22_Bernini_LOW_fp8_e4m3fn_scaled.safetensors | `GDGDFDFG/Wan22_Bernini_LOW_fp8_e4m3fn_scaled.safetensors` | HuggingFace | 14.51 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/GDGDFDFG/Wan22_Bernini_LOW_fp8_e4m3fn_scaled.safetensors` |
| LTX-2-comfy_gemma_fp8_e4m3fn | `GitMylo/LTX-2-comfy_gemma_fp8_e4m3fn` | HuggingFace | 25.10 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/GitMylo/LTX-2-comfy_gemma_fp8_e4m3fn` |
| smoothMixWan22 | `huyuefeitool/smoothMixWan22` | ModelScope | 118.93 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/huyuefeitool/smoothMixWan22` |
| MiniMax-H3-Combat-Base-V2 | `JOKER141/MiniMax-H3-Combat-Base-V2` | HuggingFace | 147.92 MiB | Active | 10027,5001,8200,8100 | `/models/HuggingFace/JOKER141/MiniMax-H3-Combat-Base-V2` |
| MiniMax-H3-General-Motion-Continuity-Repair | `JOKER141/MiniMax-H3-General-Motion-Continuity-Repair` | HuggingFace | 147.92 MiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/JOKER141/MiniMax-H3-General-Motion-Continuity-Repair` |
| FramePack_F1_I2V_HY_20250503_comfy | `kabachuha/FramePack_F1_I2V_HY_20250503_comfy` | HuggingFace | 39.19 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/kabachuha/FramePack_F1_I2V_HY_20250503_comfy` |
| LongCat-Video_comfy | `Kijai/LongCat-Video_comfy` | HuggingFace | 88.52 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/Kijai/LongCat-Video_comfy` |
| LTX2.3_comfy | `Kijai/LTX2.3_comfy` | ModelScope | 350.67 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/Kijai/LTX2.3_comfy` |
| MiniMax-H3-experimental | `Kijai/MiniMax-H3-experimental` | HuggingFace | 13.92 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/Kijai/MiniMax-H3-experimental` |
| MiniMax-H3-experimental | `Kijai/MiniMax-H3-experimental` | ModelScope | 11.68 GiB | Active | 5001,8100,10027 | `/models/ModelScope/Kijai/MiniMax-H3-experimental` |
| MiniMax-H3_comfy | `Kijai/MiniMax-H3_comfy` | ModelScope | 2.12 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/Kijai/MiniMax-H3_comfy` |
| WanVideo_comfy | `Kijai/WanVideo_comfy` | HuggingFace | 1.44 TiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/Kijai/WanVideo_comfy` |
| WanVideo_comfy_fp8_scaled | `Kijai/WanVideo_comfy_fp8_scaled` | HuggingFace | 905.08 GiB | Active | 5001,10027 | `/models/HuggingFace/Kijai/WanVideo_comfy_fp8_scaled` |
| wan2.1_14B_SCAIL_2_nvfp4_comfy_V2 | `LHQAQ-Li/wan2.1_14B_SCAIL_2_nvfp4_comfy_V2` | HuggingFace | 8.91 GiB | Active | 10027,8100,8200,5001 | `/models/HuggingFace/LHQAQ-Li/wan2.1_14B_SCAIL_2_nvfp4_comfy_V2` |
| LTX-2 | `Lightricks/LTX-2` | ModelScope | 292.76 GiB | Active | 5001,8200,10027 | `/models/ModelScope/Lightricks/LTX-2` |
| LTX-2.3 | `Lightricks/LTX-2.3` | ModelScope | 139.14 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/Lightricks/LTX-2.3` |
| LTX-2.3-fp8 | `Lightricks/LTX-2.3-fp8` | ModelScope | 54.65 GiB | Active | 5001,8100,10027 | `/models/ModelScope/Lightricks/LTX-2.3-fp8` |
| LTX-2.3-nvfp4 | `Lightricks/LTX-2.3-nvfp4` | ModelScope | 20.21 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/Lightricks/LTX-2.3-nvfp4` |
| LTX-2.5 | `Lightricks/LTX-2.5` | ModelScope | 187.06 GiB | Active | 5001,8100,10027 | `/models/ModelScope/Lightricks/LTX-2.5` |
| LTX-Video | `Lightricks/LTX-Video` | HuggingFace | 123.30 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/Lightricks/LTX-Video` |
| LTX-Video-0.9.7-dev | `Lightricks/LTX-Video-0.9.7-dev` | HuggingFace | 41.23 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/Lightricks/LTX-Video-0.9.7-dev` |
| Minimax-h3-Turbo | `lightx2v/Minimax-h3-Turbo` | ModelScope | 54.75 GiB | Active | 5001,8100,8300,10027 | `/models/ModelScope/lightx2v/Minimax-h3-Turbo` |
| Minimax-h3-Turbo-SLA | `lightx2v/Minimax-h3-Turbo-SLA` | ModelScope | 3.11 GiB | Active | 5001,8100,10027 | `/models/ModelScope/lightx2v/Minimax-h3-Turbo-SLA` |
| Wan2.1-I2V-14B-480P-StepDistill-CfgDistill-Lightx2v | `lightx2v/Wan2.1-I2V-14B-480P-StepDistill-CfgDistill-Lightx2v` | HuggingFace | 4.75 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/lightx2v/Wan2.1-I2V-14B-480P-StepDistill-CfgDistill-Lightx2v` |
| Wan2.1-T2V-14B-StepDistill-CfgDistill | `lightx2v/Wan2.1-T2V-14B-StepDistill-CfgDistill` | HuggingFace | 37.72 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/lightx2v/Wan2.1-T2V-14B-StepDistill-CfgDistill` |
| Wan2.2-Distill-Models | `lightx2v/Wan2.2-Distill-Models` | HuggingFace | 205.63 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/lightx2v/Wan2.2-Distill-Models` |
| Wan2.2-I2V-A14B-Moe-Distill-Lightx2v | `lightx2v/Wan2.2-I2V-A14B-Moe-Distill-Lightx2v` | ModelScope | 54.51 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/lightx2v/Wan2.2-I2V-A14B-Moe-Distill-Lightx2v` |
| Wan2.2-Lightning | `lightx2v/Wan2.2-Lightning` | ModelScope | 36.95 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/lightx2v/Wan2.2-Lightning` |
| Wan2.2-Lightning | `lightx2v/Wan2.2-Lightning` | HuggingFace | 3.91 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/lightx2v/Wan2.2-Lightning` |
| DaSiWa_MiniMax_H3 | `lynaNSFW/DaSiWa_MiniMax_H3` | HuggingFace | 19.53 GiB | Active | 5001,8100,10027 | `/models/HuggingFace/lynaNSFW/DaSiWa_MiniMax_H3` |
| LongCat-Image | `meituan-longcat/LongCat-Image` | ModelScope | 27.31 GiB | Active | 10027 | `/models/ModelScope/meituan-longcat/LongCat-Image` |
| LongCat-Image-Edit | `meituan-longcat/LongCat-Image-Edit` | ModelScope | 27.31 GiB | Active | 10027 | `/models/ModelScope/meituan-longcat/LongCat-Image-Edit` |
| LongCat-Image-Edit-Turbo | `meituan-longcat/LongCat-Image-Edit-Turbo` | ModelScope | 27.31 GiB | Active | 10027 | `/models/ModelScope/meituan-longcat/LongCat-Image-Edit-Turbo` |
| LongCat-Video | `meituan-longcat/LongCat-Video` | ModelScope | 77.59 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/meituan-longcat/LongCat-Video` |
| LongCat-Video-Avatar | `meituan-longcat/LongCat-Video-Avatar` | ModelScope | 119.74 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/meituan-longcat/LongCat-Video-Avatar` |
| LongCat-Video-Avatar-1.5 | `meituan-longcat/LongCat-Video-Avatar-1.5` | ModelScope | 69.75 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/meituan-longcat/LongCat-Video-Avatar-1.5` |
| LongCat-Video-Avatar-1.6 | `meituan-longcat/LongCat-Video-Avatar-1.6` | ModelScope | 72.30 GiB | Active | 5001,8100,8300,10027 | `/models/ModelScope/meituan-longcat/LongCat-Video-Avatar-1.6` |
| MiniMax-H3 | `MiniMax/MiniMax-H3` | ModelScope | 464.33 GiB | Active | 5001,8100,10027 | `/models/ModelScope/MiniMax/MiniMax-H3` |
| MiniMax-H3-Image | `MiniMax/MiniMax-H3-Image` | ModelScope | 63.95 GiB | Active | 5001,8100,8200,8300,10027 | `/models/ModelScope/MiniMax/MiniMax-H3-Image` |
| AnimateDiff | `models/AnimateDiff` | Internal | 1.56 GiB | Active | 5001,8100,8200,10027 | `/models/comfyui/models/AnimateDiff` |
| animatediff_models | `models/animatediff_models` | Internal | 24.70 GiB | Active | 5001,8100,8200,10027 | `/models/comfyui/models/animatediff_models` |
| h3-ncnn | `nihuisyzl/h3-ncnn` | ModelScope | 191.89 GiB | Active | 10027 | `/models/ModelScope/nihuisyzl/h3-ncnn` |
| Cosmos-1.0-Autoregressive-12B | `nvidia/Cosmos-1.0-Autoregressive-12B` | HuggingFace | 57.68 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/nvidia/Cosmos-1.0-Autoregressive-12B` |
| Cosmos-1.0-Autoregressive-13B-Video2World | `nvidia/Cosmos-1.0-Autoregressive-13B-Video2World` | HuggingFace | 25.26 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/nvidia/Cosmos-1.0-Autoregressive-13B-Video2World` |
| Cosmos-1.0-Autoregressive-4B | `nvidia/Cosmos-1.0-Autoregressive-4B` | HuggingFace | 61.52 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/nvidia/Cosmos-1.0-Autoregressive-4B` |
| Cosmos-1.0-Autoregressive-5B-Video2World | `nvidia/Cosmos-1.0-Autoregressive-5B-Video2World` | HuggingFace | 8.98 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/nvidia/Cosmos-1.0-Autoregressive-5B-Video2World` |
| Cosmos-1.0-Diffusion-7B-Decoder-DV8x16x16ToCV8x8x8 | `nvidia/Cosmos-1.0-Diffusion-7B-Decoder-DV8x16x16ToCV8x8x8` | HuggingFace | 13.93 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/nvidia/Cosmos-1.0-Diffusion-7B-Decoder-DV8x16x16ToCV8x8x8` |
| Cosmos-1.0-Diffusion-7B-Text2World | `nvidia/Cosmos-1.0-Diffusion-7B-Text2World` | HuggingFace | 33.58 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/nvidia/Cosmos-1.0-Diffusion-7B-Text2World` |
| Cosmos-1.0-Guardrail | `nvidia/Cosmos-1.0-Guardrail` | HuggingFace | 32.09 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/nvidia/Cosmos-1.0-Guardrail` |
| Cosmos-1.0-Prompt-Upsampler-12B-Text2World | `nvidia/Cosmos-1.0-Prompt-Upsampler-12B-Text2World` | HuggingFace | 23.27 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/nvidia/Cosmos-1.0-Prompt-Upsampler-12B-Text2World` |
| Cosmos-1.0-Tokenizer-CV8x8x8 | `nvidia/Cosmos-1.0-Tokenizer-CV8x8x8` | HuggingFace | 404.96 MiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/nvidia/Cosmos-1.0-Tokenizer-CV8x8x8` |
| Cosmos-1.0-Tokenizer-DV8x16x16 | `nvidia/Cosmos-1.0-Tokenizer-DV8x16x16` | HuggingFace | 427.19 MiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/nvidia/Cosmos-1.0-Tokenizer-DV8x16x16` |
| vdn-minimax-h3 | `OpenVDN/vdn-minimax-h3` | HuggingFace | 5.09 GiB | Active | 5001,8100,10027 | `/models/HuggingFace/OpenVDN/vdn-minimax-h3` |
| nsfw_wan_umt5-xxl_fp8_scaled.safetensors | `Osrivers/nsfw_wan_umt5-xxl_fp8_scaled.safetensors` | HuggingFace | 6.27 GiB | Active | 10027,8100,8200,5001 | `/models/HuggingFace/Osrivers/nsfw_wan_umt5-xxl_fp8_scaled.safetensors` |
| WAN2.2-14B-Rapid-AllInOne | `Phr00t/WAN2.2-14B-Rapid-AllInOne` | ModelScope | 1.06 TiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/Phr00t/WAN2.2-14B-Rapid-AllInOne` |
| P-H3-Image-Comfy | `PrunaAI/P-H3-Image-Comfy` | ModelScope | 4.75 GiB | Active | 10027 | `/models/ModelScope/PrunaAI/P-H3-Image-Comfy` |
| P-H3-Image-Comfy | `PrunaAI/P-H3-Image-Comfy` | HuggingFace | 19.76 GiB | Active | 10027 | `/models/HuggingFace/PrunaAI/P-H3-Image-Comfy` |
| H3_Turbo_ComfyUI | `QrusherZA/H3_Turbo_ComfyUI` | HuggingFace | 1.88 GiB | Active | 5001,8100,10027 | `/models/HuggingFace/QrusherZA/H3_Turbo_ComfyUI` |
| Wan2.1-14B-T2V-FusionX-VACE | `QuantStack/Wan2.1-14B-T2V-FusionX-VACE` | ModelScope | 83.59 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/QuantStack/Wan2.1-14B-T2V-FusionX-VACE` |
| Llama3.1-8B-Chinese-Chat | `shenzhi-wang/Llama3.1-8B-Chinese-Chat` | HuggingFace | 26.00 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/shenzhi-wang/Llama3.1-8B-Chinese-Chat` |
| Wan2.2-I2V-A14B-Moe-Distill-Lightx2v-fp8_scaled_hybrid | `silveroxides/Wan2.2-I2V-A14B-Moe-Distill-Lightx2v-fp8_scaled_hybrid` | ModelScope | 28.20 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/silveroxides/Wan2.2-I2V-A14B-Moe-Distill-Lightx2v-fp8_scaled_hybrid` |
| Minimax-H3-fl2va-ref2va-hybrid-models | `smhfacct/Minimax-H3-fl2va-ref2va-hybrid-models` | HuggingFace | 39.06 GiB | Active | 5001,8100,8300,10027 | `/models/HuggingFace/smhfacct/Minimax-H3-fl2va-ref2va-hybrid-models` |
| minimax_h3_turbo_4step_10ErosMax_test4_pruned_curveproj1025_T8 | `t8star/minimax_h3_turbo_4step_10ErosMax_test4_pruned_curveproj1025_T8` | HuggingFace | 758.07 MiB | Active | 10027,5001,8100,8200 | `/models/HuggingFace/t8star/minimax_h3_turbo_4step_10ErosMax_test4_pruned_curveproj1025_T8` |
| minimax_h3_turbo_v4_step600_ema_DasiwaREF2VAHybridV1_0_curveproj1025_compat_v001 | `t8star/minimax_h3_turbo_v4_step600_ema_DasiwaREF2VAHybridV1_0_curveproj1025_compat_v001` | HuggingFace | 758.07 MiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/t8star/minimax_h3_turbo_v4_step600_ema_DasiwaREF2VAHybridV1_0_curveproj1025_compat_v001` |
| Taeh3-Comfy | `t8star/Taeh3-Comfy` | HuggingFace | 21.66 MiB | Active | 5001,8100,10027 | `/models/HuggingFace/t8star/Taeh3-Comfy` |
| HunyuanVideo-1.5 | `Tencent-Hunyuan/HunyuanVideo-1.5` | ModelScope | 314.93 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/Tencent-Hunyuan/HunyuanVideo-1.5` |
| Minimax_H3_INT4MixedConvRot | `tsolful/Minimax_H3_INT4MixedConvRot` | ModelScope | 63.32 GiB | Active | 5001,8100,10027 | `/models/ModelScope/tsolful/Minimax_H3_INT4MixedConvRot` |
| TurboWan2.1-T2V-1.3B-480P | `TurboDiffusion/TurboWan2.1-T2V-1.3B-480P` | ModelScope | 3.99 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/TurboDiffusion/TurboWan2.1-T2V-1.3B-480P` |
| TurboWan2.2-I2V-A14B-720P | `TurboDiffusion/TurboWan2.2-I2V-A14B-720P` | ModelScope | 80.31 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/TurboDiffusion/TurboWan2.2-I2V-A14B-720P` |
| LTX-2.3-GGUF | `unsloth/LTX-2.3-GGUF` | HuggingFace | 30.36 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/unsloth/LTX-2.3-GGUF` |
| Minimax-H3-R2VA-Veda-Preview | `Veda-Sparse/Minimax-H3-R2VA-Veda-Preview` | ModelScope | 429.03 MiB | Active | 5001,8100,8200,8300,10027 | `/models/ModelScope/Veda-Sparse/Minimax-H3-R2VA-Veda-Preview` |
| Minimax-H3-T2VA-Veda-8NFE-600Step-Preview | `Veda-Sparse/Minimax-H3-T2VA-Veda-8NFE-600Step-Preview` | ModelScope | 286.09 MiB | Active | 5001,8100,8200,8300,10027 | `/models/ModelScope/Veda-Sparse/Minimax-H3-T2VA-Veda-8NFE-600Step-Preview` |
| Wan2.1-I2V-14B-480P-Diffusers | `Wan-AI/Wan2.1-I2V-14B-480P-Diffusers` | HuggingFace | 83.92 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/Wan-AI/Wan2.1-I2V-14B-480P-Diffusers` |
| Wan2.1-T2V-1.3B | `Wan-AI/Wan2.1-T2V-1.3B` | HuggingFace | 16.37 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/Wan-AI/Wan2.1-T2V-1.3B` |
| Wan2.1-T2V-1.3B-Diffusers | `Wan-AI/Wan2.1-T2V-1.3B-Diffusers` | ModelScope | 26.95 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/Wan-AI/Wan2.1-T2V-1.3B-Diffusers` |
| Wan2.2-Animate-14B | `Wan-AI/Wan2.2-Animate-14B` | HuggingFace | 67.41 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/Wan-AI/Wan2.2-Animate-14B` |
| Wan2.2-I2V-A14B | `Wan-AI/Wan2.2-I2V-A14B` | HuggingFace | 117.54 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/Wan-AI/Wan2.2-I2V-A14B` |
| Wan2.2-I2V-A14B-Diffusers | `Wan-AI/Wan2.2-I2V-A14B-Diffusers` | HuggingFace | 117.54 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/Wan-AI/Wan2.2-I2V-A14B-Diffusers` |
| Wan2.2-S2V-14B | `Wan-AI/Wan2.2-S2V-14B` | HuggingFace | 53.05 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/Wan-AI/Wan2.2-S2V-14B` |
| Wan2.2-T2V-A14B | `Wan-AI/Wan2.2-T2V-A14B` | HuggingFace | 117.53 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/Wan-AI/Wan2.2-T2V-A14B` |
| Wan2.2-T2V-A14B-Diffusers | `Wan-AI/Wan2.2-T2V-A14B-Diffusers` | HuggingFace | 117.53 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/Wan-AI/Wan2.2-T2V-A14B-Diffusers` |
| Wan2.2-TI2V-5B | `Wan-AI/Wan2.2-TI2V-5B` | HuggingFace | 31.85 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/Wan-AI/Wan2.2-TI2V-5B` |
| Wan2.2-TI2V-5B-Diffusers | `Wan-AI/Wan2.2-TI2V-5B-Diffusers` | HuggingFace | 31.85 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/Wan-AI/Wan2.2-TI2V-5B-Diffusers` |
| Minimax-h3_Singularity | `WarmBloodAban/Minimax-h3_Singularity` | ModelScope | 39.06 GiB | Active | 10027,5001,8100,8300 | `/models/ModelScope/WarmBloodAban/Minimax-h3_Singularity` |
| controlavideo-canny | `weifeng-chen/controlavideo-canny` | HuggingFace | 3.77 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/weifeng-chen/controlavideo-canny` |
| Cobijada_Minimax-H3_Hybrid_Pruned_ComfyUI | `Winnougan/Cobijada_Minimax-H3_Hybrid_Pruned_ComfyUI` | HuggingFace | 19.53 GiB | Active | 10027,5001,8100,8300 | `/models/HuggingFace/Winnougan/Cobijada_Minimax-H3_Hybrid_Pruned_ComfyUI` |
| MiniMax-H3-mmh3 | `yniw/MiniMax-H3-mmh3` | HuggingFace | 1.16 GiB | Active | 10027,8300,5001,8100 | `/models/HuggingFace/yniw/MiniMax-H3-mmh3` |
| InteractAvatar | `youliang1233214/InteractAvatar` | HuggingFace | 63.08 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/youliang1233214/InteractAvatar` |
| DasiwaWAN22I2V14BLightspeed_boundbiteHighV10 | `YZisM3/DasiwaWAN22I2V14BLightspeed_boundbiteHighV10` | HuggingFace | 13.53 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/YZisM3/DasiwaWAN22I2V14BLightspeed_boundbiteHighV10` |
| Qwen2.5-Omni-7B-H3-Prompt-Rewriter | `zhaoke1006/Qwen2.5-Omni-7B-H3-Prompt-Rewriter` | ModelScope | 16.65 GiB | Active | 5001,8100,10027 | `/models/ModelScope/zhaoke1006/Qwen2.5-Omni-7B-H3-Prompt-Rewriter` |
| CogVideoX1.5-5B | `ZhipuAI/CogVideoX1.5-5B` | ModelScope | 28.92 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/ZhipuAI/CogVideoX1.5-5B` |
| CogVideoX1.5-5B-I2V | `ZhipuAI/CogVideoX1.5-5B-I2V` | ModelScope | 28.92 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/ZhipuAI/CogVideoX1.5-5B-I2V` |
| CogVideoX1.5-5B-SAT | `ZhipuAI/CogVideoX1.5-5B-SAT` | ModelScope | 38.11 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/ZhipuAI/CogVideoX1.5-5B-SAT` |
| ltx-2 | `Comfy-Org/ltx-2` | ModelScope | 22.71 GiB | Offline |  | `/models/ModelScope/Comfy-Org/ltx-2` |
| LTX-2.3 | `Lightricks/LTX-2.3` | HuggingFace | 8.01 GiB | Offline |  | `/models/HuggingFace/Lightricks/LTX-2.3` |

### 图像生成与编辑（114 条）

| 名称 | 仓库（RepoName） | 来源 | 大小 | 状态 | 可用区 ID | 挂载路径 |
|---|---|---|---:|---|---|---|
| Qwen-Image-Edit-2511-FP8 | `1038lab/Qwen-Image-Edit-2511-FP8` | ModelScope | 19.03 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/1038lab/Qwen-Image-Edit-2511-FP8` |
| flux1-kontext-dev-fp8 | `6chan/flux1-kontext-dev-fp8` | HuggingFace | 22.17 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/6chan/flux1-kontext-dev-fp8` |
| flux.1-dev-modern-anime-full | `alfredplpl/flux.1-dev-modern-anime-full` | HuggingFace | 29.40 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/alfredplpl/flux.1-dev-modern-anime-full` |
| FLUX.1-Turbo-Alpha | `alimama-creative/FLUX.1-Turbo-Alpha` | HuggingFace | 678.41 MiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/alimama-creative/FLUX.1-Turbo-Alpha` |
| Qwen3-4b-Z-Image-Engineer-V4 | `BennyDaBall/Qwen3-4b-Z-Image-Engineer-V4` | HuggingFace | 3.99 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/BennyDaBall/Qwen3-4b-Z-Image-Engineer-V4` |
| flux-3-image-klein-comfy | `black-forest-labs/flux-3-image-klein-comfy` | ModelScope | 87.28 GiB | Active | 5001,8100,8300,10027 | `/models/ModelScope/black-forest-labs/flux-3-image-klein-comfy` |
| FLUX.1-dev | `black-forest-labs/FLUX.1-dev` | HuggingFace | 53.91 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/black-forest-labs/FLUX.1-dev` |
| FLUX.1-Fill-dev | `black-forest-labs/FLUX.1-Fill-dev` | HuggingFace | 54.07 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/black-forest-labs/FLUX.1-Fill-dev` |
| FLUX.1-Kontext-dev | `black-forest-labs/FLUX.1-Kontext-dev` | HuggingFace | 53.92 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/black-forest-labs/FLUX.1-Kontext-dev` |
| FLUX.1-Redux-dev | `black-forest-labs/FLUX.1-Redux-dev` | HuggingFace | 1.04 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/black-forest-labs/FLUX.1-Redux-dev` |
| FLUX.2-dev | `black-forest-labs/FLUX.2-dev` | ModelScope | 165.44 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/black-forest-labs/FLUX.2-dev` |
| FLUX.2-dev-NVFP4 | `black-forest-labs/FLUX.2-dev-NVFP4` | HuggingFace | 40.83 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/black-forest-labs/FLUX.2-dev-NVFP4` |
| FLUX.2-klein-4B | `black-forest-labs/FLUX.2-klein-4B` | ModelScope | 22.11 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/black-forest-labs/FLUX.2-klein-4B` |
| FLUX.2-klein-4b-fp8 | `black-forest-labs/FLUX.2-klein-4b-fp8` | ModelScope | 3.80 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/black-forest-labs/FLUX.2-klein-4b-fp8` |
| FLUX.2-klein-4b-nvfp4 | `black-forest-labs/FLUX.2-klein-4b-nvfp4` | HuggingFace | 2.30 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/black-forest-labs/FLUX.2-klein-4b-nvfp4` |
| FLUX.2-klein-9B | `black-forest-labs/FLUX.2-klein-9B` | ModelScope | 49.26 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/black-forest-labs/FLUX.2-klein-9B` |
| FLUX.2-klein-9b-fp8 | `black-forest-labs/FLUX.2-klein-9b-fp8` | ModelScope | 8.79 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/black-forest-labs/FLUX.2-klein-9b-fp8` |
| FLUX.2-klein-9b-kv-fp8 | `black-forest-labs/FLUX.2-klein-9b-kv-fp8` | HuggingFace | 9.14 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/black-forest-labs/FLUX.2-klein-9b-kv-fp8` |
| FLUX.2-klein-9b-nvfp4 | `black-forest-labs/FLUX.2-klein-9b-nvfp4` | ModelScope | 5.37 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/black-forest-labs/FLUX.2-klein-9b-nvfp4` |
| FLUX.2-klein-base-4B | `black-forest-labs/FLUX.2-klein-base-4B` | ModelScope | 22.11 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/black-forest-labs/FLUX.2-klein-base-4B` |
| FLUX.2-klein-base-4b-nvfp4 | `black-forest-labs/FLUX.2-klein-base-4b-nvfp4` | HuggingFace | 2.32 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/black-forest-labs/FLUX.2-klein-base-4b-nvfp4` |
| FLUX.2-klein-base-9B | `black-forest-labs/FLUX.2-klein-base-9B` | ModelScope | 49.26 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/black-forest-labs/FLUX.2-klein-base-9B` |
| FLUX.2-klein-base-9b-nvfp4 | `black-forest-labs/FLUX.2-klein-base-9b-nvfp4` | ModelScope | 5.42 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/black-forest-labs/FLUX.2-klein-base-9b-nvfp4` |
| Boogu-Image-0.1-Base | `Boogu/Boogu-Image-0.1-Base` | ModelScope | 35.90 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/Boogu/Boogu-Image-0.1-Base` |
| Boogu-Image-0.1-Edit | `Boogu/Boogu-Image-0.1-Edit` | ModelScope | 35.90 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/Boogu/Boogu-Image-0.1-Edit` |
| FLUX2 | `chis767/FLUX2` | HuggingFace | 73.10 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/chis767/FLUX2` |
| FLUX.1-dev-gguf | `city96/FLUX.1-dev-gguf` | HuggingFace | 95.30 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/city96/FLUX.1-dev-gguf` |
| Qwen-Image-gguf | `city96/Qwen-Image-gguf` | ModelScope | 199.21 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/city96/Qwen-Image-gguf` |
| FireRed-Image-Edit-1.0-FP8_And_BF16 | `cocorang/FireRed-Image-Edit-1.0-FP8_And_BF16` | HuggingFace | 19.93 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/cocorang/FireRed-Image-Edit-1.0-FP8_And_BF16` |
| flux1-kontext-dev_ComfyUI | `Comfy-Org/flux1-kontext-dev_ComfyUI` | HuggingFace | 11.09 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/Comfy-Org/flux1-kontext-dev_ComfyUI` |
| flux2-klein-4B | `Comfy-Org/flux2-klein-4B` | ModelScope | 25.83 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/Comfy-Org/flux2-klein-4B` |
| flux2-klein-9B | `Comfy-Org/flux2-klein-9B` | ModelScope | 29.97 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/Comfy-Org/flux2-klein-9B` |
| HiDream-O1-Image | `Comfy-Org/HiDream-O1-Image` | ModelScope | 62.13 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/Comfy-Org/HiDream-O1-Image` |
| Ideogram-4 | `Comfy-Org/Ideogram-4` | ModelScope | 43.56 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/Comfy-Org/Ideogram-4` |
| MOSS-Image | `Comfy-Org/MOSS-Image` | ModelScope | 63.46 GiB | Active | 5001,8100,8300,10027 | `/models/ModelScope/Comfy-Org/MOSS-Image` |
| Qwen-Image-2.1 | `Comfy-Org/Qwen-Image-2.1` | ModelScope | 75.96 GiB | Active | 10027,8100,8200,5001 | `/models/ModelScope/Comfy-Org/Qwen-Image-2.1` |
| Qwen-Image-Edit_ComfyUI | `Comfy-Org/Qwen-Image-Edit_ComfyUI` | ModelScope | 211.01 GiB | Active | 5001,8100,10027 | `/models/ModelScope/Comfy-Org/Qwen-Image-Edit_ComfyUI` |
| Qwen-Image-Layered_ComfyUI | `Comfy-Org/Qwen-Image-Layered_ComfyUI` | ModelScope | 57.41 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/Comfy-Org/Qwen-Image-Layered_ComfyUI` |
| Qwen-Image_ComfyUI | `Comfy-Org/Qwen-Image_ComfyUI` | ModelScope | 195.67 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/Comfy-Org/Qwen-Image_ComfyUI` |
| z_image | `Comfy-Org/z_image` | ModelScope | 33.53 GiB | Active | 5001,8100,10027 | `/models/ModelScope/Comfy-Org/z_image` |
| z_image_turbo | `Comfy-Org/z_image_turbo` | ModelScope | 37.88 GiB | Active | 5001,8100,8200,10027,8300 | `/models/ModelScope/Comfy-Org/z_image_turbo` |
| flux_text_encoders | `comfyanonymous/flux_text_encoders` | HuggingFace | 18.71 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/comfyanonymous/flux_text_encoders` |
| Flux | `DeepBeepMeep/Flux` | HuggingFace | 60.89 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/DeepBeepMeep/Flux` |
| Qwen_image | `DeepBeepMeep/Qwen_image` | HuggingFace | 29.64 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/DeepBeepMeep/Qwen_image` |
| Qwen-Image-Layered-Control | `DiffSynth-Studio/Qwen-Image-Layered-Control` | ModelScope | 38.05 GiB | Active | 5001,8100,10027 | `/models/ModelScope/DiffSynth-Studio/Qwen-Image-Layered-Control` |
| Diffusion_Models | `f5aiteam/Diffusion_Models` | HuggingFace | 363.36 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/f5aiteam/Diffusion_Models` |
| FireRed-Image-Edit-1.0-Lightning | `FireRedTeam/FireRed-Image-Edit-1.0-Lightning` | ModelScope | 1.58 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/FireRedTeam/FireRed-Image-Edit-1.0-Lightning` |
| FireRed-Image-Edit-1.1 | `FireRedTeam/FireRed-Image-Edit-1.1` | ModelScope | 53.76 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/FireRedTeam/FireRed-Image-Edit-1.1` |
| FireRed-Image-Edit-1.1-ComfyUI | `FireRedTeam/FireRed-Image-Edit-1.1-ComfyUI` | ModelScope | 127.43 GiB | Active | 5001,8100,10027 | `/models/ModelScope/FireRedTeam/FireRed-Image-Edit-1.1-ComfyUI` |
| FLUX.1-dev | `frankjoshua/FLUX.1-dev` | HuggingFace | 1.38 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/frankjoshua/FLUX.1-dev` |
| SeeSee21-Z-Image-Turbo-AIO | `hf/SeeSee21-Z-Image-Turbo-AIO` | ModelScope | 95.76 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/hf/SeeSee21-Z-Image-Turbo-AIO` |
| ideogram-4-fp8 | `ideogram-ai/ideogram-4-fp8` | ModelScope | 25.66 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/ideogram-ai/ideogram-4-fp8` |
| Ideogram-4.6-dev-Comfy | `ideogram-ai/Ideogram-4.6-dev-Comfy` | ModelScope | 52.35 GiB | Active | 10027,8300,8100,5001 | `/models/ModelScope/ideogram-ai/Ideogram-4.6-dev-Comfy` |
| Z-Image-Turbo-GGUF | `jayn7/Z-Image-Turbo-GGUF` | ModelScope | 38.56 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/jayn7/Z-Image-Turbo-GGUF` |
| counterfeit-xl-v25-sdxl-spo | `John6666/counterfeit-xl-v25-sdxl-spo` | HuggingFace | 6.46 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/John6666/counterfeit-xl-v25-sdxl-spo` |
| Kandinsky-ImageSR-2.0 | `kandinskylab/Kandinsky-ImageSR-2.0` | ModelScope | 7.57 GiB | Active | 10027,8100,8300,5001 | `/models/ModelScope/kandinskylab/Kandinsky-ImageSR-2.0` |
| MOSS-Image-heal | `KBlueLeaf/MOSS-Image-heal` | HuggingFace | 33.44 GiB | Active | 10027 | `/models/HuggingFace/KBlueLeaf/MOSS-Image-heal` |
| Qwen-Image-Edit-2511-Lightning | `lightx2v/Qwen-Image-Edit-2511-Lightning` | ModelScope | 41.37 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/lightx2v/Qwen-Image-Edit-2511-Lightning` |
| Qwen-Image-Lightning | `lightx2v/Qwen-Image-Lightning` | HuggingFace | 57.93 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/lightx2v/Qwen-Image-Lightning` |
| control_v11p_sd15_lineart | `lllyasviel/control_v11p_sd15_lineart` | HuggingFace | 4.04 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/lllyasviel/control_v11p_sd15_lineart` |
| fooocus_inpaint | `lllyasviel/fooocus_inpaint` | HuggingFace | 4.77 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/lllyasviel/fooocus_inpaint` |
| MOSS-Image-SFT-8-steps-dmd | `lodestones/MOSS-Image-SFT-8-steps-dmd` | ModelScope | 22.33 GiB | Active | 10027,5001,8100,8300 | `/models/ModelScope/lodestones/MOSS-Image-SFT-8-steps-dmd` |
| ObjectRemovalFluxFill | `lrzjason/ObjectRemovalFluxFill` | HuggingFace | 85.59 MiB | Active | 5001,8100,10027 | `/models/HuggingFace/lrzjason/ObjectRemovalFluxFill` |
| dreamshaper-xl-v2-turbo | `Lykon/dreamshaper-xl-v2-turbo` | HuggingFace | 38.78 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/Lykon/dreamshaper-xl-v2-turbo` |
| checkpoints | `models/checkpoints` | Internal | 850.60 GiB | Active | 5001,8100,8200,10027 | `/models/comfyui/models/checkpoints` |
| Deforum | `models/Deforum` | Internal | 65.83 MiB | Active | 5001,8100,8200,10027 | `/models/stable-diffusion-webui/models/Deforum` |
| diffusion_models | `models/diffusion_models` | Internal | 2.78 TiB | Active | 5001,8100,8200,8300,10027 | `/models/comfyui/models/diffusion_models` |
| GFPGAN | `models/GFPGAN` | Internal | 185.80 MiB | Active | 5001,8100,8200,10027 | `/models/stable-diffusion-webui/models/GFPGAN` |
| inpaint | `models/inpaint` | Internal | 358.49 MiB | Active | 5001,8100,10027 | `/models/comfyui/models/inpaint` |
| instantid | `models/instantid` | Internal | 1.57 GiB | Active | 10027,5001,8100 | `/models/comfyui/models/instantid` |
| interrogators | `models/interrogators` | Internal | 622.66 MiB | Active | 5001,8100,8200,10027 | `/models/stable-diffusion-webui/models/interrogators` |
| pulid | `models/pulid` | Internal | 1.98 GiB | Active | 5001,8100,10027 | `/models/comfyui/models/pulid` |
| Stable-diffusion | `models/Stable-diffusion` | Internal | 121.76 GiB | Active | 5001,8100,8200,10027 | `/models/stable-diffusion-webui/models/Stable-diffusion` |
| torch_deepdanbooru | `models/torch_deepdanbooru` | Internal | 614.30 MiB | Active | 5001,8100,8200,10027 | `/models/stable-diffusion-webui/models/torch_deepdanbooru` |
| NewBie-image-Exp0.1 | `NewBieAi-lab/NewBie-image-Exp0.1` | ModelScope | 16.34 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/NewBieAi-lab/NewBie-image-Exp0.1` |
| nunchaku-flux.1-dev | `nunchaku-tech/nunchaku-flux.1-dev` | HuggingFace | 12.86 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/nunchaku-tech/nunchaku-flux.1-dev` |
| nunchaku-qwen-image | `nunchaku-tech/nunchaku-qwen-image` | HuggingFace | 105.39 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/nunchaku-tech/nunchaku-qwen-image` |
| nunchaku-qwen-image-edit-2509 | `nunchaku-tech/nunchaku-qwen-image-edit-2509` | ModelScope | 12.18 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/nunchaku-tech/nunchaku-qwen-image-edit-2509` |
| nunchaku-qwen-image-edit-2509 | `nunchaku-tech/nunchaku-qwen-image-edit-2509` | HuggingFace | 137.48 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/nunchaku-tech/nunchaku-qwen-image-edit-2509` |
| nunchaku-z-image-turbo | `nunchaku-tech/nunchaku-z-image-turbo` | ModelScope | 18.78 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/nunchaku-tech/nunchaku-z-image-turbo` |
| juggernaut_XL_V9_Lightning | `ONETranquil/juggernaut_XL_V9_Lightning` | ModelScope | 6.62 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/ONETranquil/juggernaut_XL_V9_Lightning` |
| Qwen-Image-Edit-2511-4bit | `ovedrive/Qwen-Image-Edit-2511-4bit` | HuggingFace | 15.79 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/ovedrive/Qwen-Image-Edit-2511-4bit` |
| Qwen-Image-Edit-Rapid-AIO | `Phr00t/Qwen-Image-Edit-Rapid-AIO` | HuggingFace | 559.19 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/Phr00t/Qwen-Image-Edit-Rapid-AIO` |
| Qwen-Image-2.1-PE-T2I-GGUF | `prithivMLmods/Qwen-Image-2.1-PE-T2I-GGUF` | HuggingFace | 47.71 GiB | Active | 10027,8300,8100,5001 | `/models/HuggingFace/prithivMLmods/Qwen-Image-2.1-PE-T2I-GGUF` |
| P-Image-OSS-Comfy | `PrunaAI/P-Image-OSS-Comfy` | ModelScope | 4.75 GiB | Active | 10027,5001,8300,8100 | `/models/ModelScope/PrunaAI/P-Image-OSS-Comfy` |
| Qwen-Image-Edit-2509-GGUF | `QuantStack/Qwen-Image-Edit-2509-GGUF` | ModelScope | 161.15 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/QuantStack/Qwen-Image-Edit-2509-GGUF` |
| Qwen-Image-GGUF | `QuantStack/Qwen-Image-GGUF` | HuggingFace | 67.53 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/QuantStack/Qwen-Image-GGUF` |
| Qwen-Image-2.1 | `Qwen/Qwen-Image-2.1` | ModelScope | 30.86 GiB | Active | 8100,10027 | `/models/ModelScope/Qwen/Qwen-Image-2.1` |
| Qwen-Image-2512 | `Qwen/Qwen-Image-2512` | ModelScope | 53.74 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/Qwen/Qwen-Image-2512` |
| Qwen-Image-Edit-2511 | `Qwen/Qwen-Image-Edit-2511` | ModelScope | 53.76 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/Qwen/Qwen-Image-Edit-2511` |
| Qwen-Image-Layered | `Qwen/Qwen-Image-Layered` | ModelScope | 53.76 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/Qwen/Qwen-Image-Layered` |
| Juggernaut-XL-v9 | `RunDiffusion/Juggernaut-XL-v9` | HuggingFace | 13.08 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/RunDiffusion/Juggernaut-XL-v9` |
| FLUX.2-dev-fp8_scaled | `silveroxides/FLUX.2-dev-fp8_scaled` | HuggingFace | 30.03 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/silveroxides/FLUX.2-dev-fp8_scaled` |
| FLUX.1-Canny-dev-GGUF | `SporkySporkness/FLUX.1-Canny-dev-GGUF` | HuggingFace | 31.39 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/SporkySporkness/FLUX.1-Canny-dev-GGUF` |
| FLUX.1-Fill-dev-GGUF | `SporkySporkness/FLUX.1-Fill-dev-GGUF` | HuggingFace | 34.63 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/SporkySporkness/FLUX.1-Fill-dev-GGUF` |
| stable-diffusion-xl-base-1.0 | `stabilityai/stable-diffusion-xl-base-1.0` | HuggingFace | 71.63 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/stabilityai/stable-diffusion-xl-base-1.0` |
| stable-diffusion-xl-base-1.0 | `stabilityai/stable-diffusion-xl-base-1.0` | ModelScope | 71.63 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/stabilityai/stable-diffusion-xl-base-1.0` |
| stable-diffusion-xl-refiner-1.0 | `stabilityai/stable-diffusion-xl-refiner-1.0` | HuggingFace | 21.13 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/stabilityai/stable-diffusion-xl-refiner-1.0` |
| stable-diffusion-xl-refiner-1.0 | `stabilityai/stable-diffusion-xl-refiner-1.0` | ModelScope | 28.77 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/stabilityai/stable-diffusion-xl-refiner-1.0` |
| HunyuanImage-3.0 | `Tencent-Hunyuan/HunyuanImage-3.0` | ModelScope | 157.02 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/Tencent-Hunyuan/HunyuanImage-3.0` |
| Z-Image | `Tongyi-MAI/Z-Image` | ModelScope | 19.14 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/Tongyi-MAI/Z-Image` |
| Z-Image-Turbo | `Tongyi-MAI/Z-Image-Turbo` | ModelScope | 30.64 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/Tongyi-MAI/Z-Image-Turbo` |
| Anime2Real | `trucdz04/Anime2Real` | HuggingFace | 900.18 MiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/trucdz04/Anime2Real` |
| Qwen-Image-2512-FP8 | `unsloth/Qwen-Image-2512-FP8` | ModelScope | 19.07 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/unsloth/Qwen-Image-2512-FP8` |
| Qwen-Image-2.1-viggle-turbo | `Viggle/Qwen-Image-2.1-viggle-turbo` | ModelScope | 97.67 GiB | Active | 10027,5001,8300,8200,8100 | `/models/ModelScope/Viggle/Qwen-Image-2.1-viggle-turbo` |
| Emu35-Image-NF4 | `wikeeyang/Emu35-Image-NF4` | HuggingFace | 20.40 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/wikeeyang/Emu35-Image-NF4` |
| Flux2-Klein-9B-True-V2 | `wikeeyang/Flux2-Klein-9B-True-V2` | ModelScope | 77.05 GiB | Active | 5001,8100,10027 | `/models/ModelScope/wikeeyang/Flux2-Klein-9B-True-V2` |
| FLUX.2-klein-base-9b-fp8 | `wissxi/FLUX.2-klein-base-9b-fp8` | HuggingFace | 8.91 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/wissxi/FLUX.2-klein-base-9b-fp8` |
| Z-Image-De-Turbo | `zhaotutu12/Z-Image-De-Turbo` | ModelScope | 19.13 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/zhaotutu12/Z-Image-De-Turbo` |
| Qwen-Image-Edit_ComfyUI | `Comfy-Org/Qwen-Image-Edit_ComfyUI` | HuggingFace | 114.16 GiB | Offline |  | `/models/HuggingFace/Comfy-Org/Qwen-Image-Edit_ComfyUI` |
| Qwen-Image_ComfyUI | `Comfy-Org/Qwen-Image_ComfyUI` | HuggingFace | 123.56 GiB | Offline |  | `/models/HuggingFace/Comfy-Org/Qwen-Image_ComfyUI` |
| Qwen-Image-Edit | `Qwen/Qwen-Image-Edit` | ModelScope | 53.76 GiB | Offline |  | `/models/ModelScope/Qwen/Qwen-Image-Edit` |
| Qwen-Image-Edit-2509 | `Qwen/Qwen-Image-Edit-2509` | ModelScope | 53.76 GiB | Offline |  | `/models/ModelScope/Qwen/Qwen-Image-Edit-2509` |
| HunyuanImage-2.1 | `Tencent-Hunyuan/HunyuanImage-2.1` | ModelScope | 98.52 GiB | Offline |  | `/models/ModelScope/Tencent-Hunyuan/HunyuanImage-2.1` |

### 视觉/嵌入/辅助权重（213 条）

| 名称 | 仓库（RepoName） | 来源 | 大小 | 状态 | 可用区 ID | 挂载路径 |
|---|---|---|---:|---|---|---|
| acestep-captioner | `ACE-Step/acestep-captioner` | HuggingFace | 20.84 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/ACE-Step/acestep-captioner` |
| ae.safetensors | `acevsok/ae.safetensors` | ModelScope | 561.83 MiB | Active | 10027,8100,5001,8300 | `/models/ModelScope/acevsok/ae.safetensors` |
| ESRGAN_4x.pth | `Afizi/ESRGAN_4x.pth` | HuggingFace | 63.83 MiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/Afizi/ESRGAN_4x.pth` |
| Real-ESRGAN | `ai-forever/Real-ESRGAN` | HuggingFace | 191.97 MiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/ai-forever/Real-ESRGAN` |
| Realistic_Vision_V5.1_noVAE | `AI-ModelScope/Realistic_Vision_V5.1_noVAE` | ModelScope | 1.99 GiB | Active | 10027,5001,8100 | `/models/ModelScope/AI-ModelScope/Realistic_Vision_V5.1_noVAE` |
| SeedVR2_comfyUI | `AInVFX/SeedVR2_comfyUI` | HuggingFace | 29.90 GiB | Active | 5001,8100,8300,10027 | `/models/HuggingFace/AInVFX/SeedVR2_comfyUI` |
| MiniMax-H3-Character-Swap-LoRA | `akatz-ai/MiniMax-H3-Character-Swap-LoRA` | ModelScope | 322.55 MiB | Active | 5001,8100,8200,8300,10027 | `/models/ModelScope/akatz-ai/MiniMax-H3-Character-Swap-LoRA` |
| minimax_h3_audio_vae_fp32.safetensors | `alex191/minimax_h3_audio_vae_fp32.safetensors` | ModelScope | 577.22 MiB | Active | 10027,5001,8300,8100 | `/models/ModelScope/alex191/minimax_h3_audio_vae_fp32.safetensors` |
| seedvr2_7b_int8_convrot.safetensors | `alex191/seedvr2_7b_int8_convrot.safetensors` | ModelScope | 7.76 GiB | Active | 10027,8300,8100,5001 | `/models/ModelScope/alex191/seedvr2_7b_int8_convrot.safetensors` |
| flux.1-dev-modern-anime-lora | `alfredplpl/flux.1-dev-modern-anime-lora` | HuggingFace | 456.92 MiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/alfredplpl/flux.1-dev-modern-anime-lora` |
| MiniMax-H3-Acc-LoRAs | `alibaba-pai/MiniMax-H3-Acc-LoRAs` | HuggingFace | 2.56 GiB | Active | 10027,8100,5001 | `/models/HuggingFace/alibaba-pai/MiniMax-H3-Acc-LoRAs` |
| Z-Image-Fun-Lora-Distill | `alibaba-pai/Z-Image-Fun-Lora-Distill` | HuggingFace | 541.95 MiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/alibaba-pai/Z-Image-Fun-Lora-Distill` |
| BFS-Best-Face-Swap | `Alissonerdx/BFS-Best-Face-Swap` | HuggingFace | 12.37 GiB | Active | 10027,5001,8300 | `/models/HuggingFace/Alissonerdx/BFS-Best-Face-Swap` |
| flux.1-dev-SRPO-LoRas | `Alissonerdx/flux.1-dev-SRPO-LoRas` | HuggingFace | 16.33 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/Alissonerdx/flux.1-dev-SRPO-LoRas` |
| chronos-2 | `amazon/chronos-2` | Sinapisai | 455.80 MiB | Active | 8300 | `/models/Sinapisai/amazon/chronos-2` |
| chronos-2 | `amazon/chronos-2` | ModelScope | 455.80 MiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/amazon/chronos-2` |
| chronos-bolt-small | `amazon/chronos-bolt-small` | Sinapisai | 182.06 MiB | Active | 8300 | `/models/Sinapisai/amazon/chronos-bolt-small` |
| SD-VAE | `andzhang01/SD-VAE` | HuggingFace | 5.60 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/andzhang01/SD-VAE` |
| Flux-2-Klein-Base-9B-to-turbo-lora | `anyMODE/Flux-2-Klein-Base-9B-to-turbo-lora` | HuggingFace | 1.29 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/anyMODE/Flux-2-Klein-Base-9B-to-turbo-lora` |
| MiniMax-H3-Acc-LoRAs-ComfyUI | `aptech0081/MiniMax-H3-Acc-LoRAs-ComfyUI` | HuggingFace | 3.09 GiB | Active | 5001,8100,10027 | `/models/HuggingFace/aptech0081/MiniMax-H3-Acc-LoRAs-ComfyUI` |
| OvisOCR2 | `ATH-MaaS/OvisOCR2` | ModelScope | 1.61 GiB | Active | 10027 | `/models/ModelScope/ATH-MaaS/OvisOCR2` |
| chronos-2 | `autogluon/chronos-2` | Sinapisai | 455.80 MiB | Active | 8300 | `/models/Sinapisai/autogluon/chronos-2` |
| chronos-bolt-small | `autogluon/chronos-bolt-small` | Sinapisai | 182.06 MiB | Active | 8300 | `/models/Sinapisai/autogluon/chronos-bolt-small` |
| bge-base-en-v1.5 | `baai/bge-base-en-v1.5` | Sinapisai | 1.22 GiB | Active | 8300 | `/models/Sinapisai/baai/bge-base-en-v1.5` |
| bge-large-en-v1.5 | `baai/bge-large-en-v1.5` | Sinapisai | 3.74 GiB | Active | 8300 | `/models/Sinapisai/baai/bge-large-en-v1.5` |
| bge-reranker-v2-m3 | `baai/bge-reranker-v2-m3` | Sinapisai | 2.14 GiB | Active | 8300 | `/models/Sinapisai/baai/bge-reranker-v2-m3` |
| bge-small-en-v1.5 | `baai/bge-small-en-v1.5` | Sinapisai | 382.53 MiB | Active | 8300 | `/models/Sinapisai/baai/bge-small-en-v1.5` |
| unlimited-ocr | `baidu/unlimited-ocr` | Sinapisai | 6.31 GiB | Active | 8300,10027 | `/models/Sinapisai/baidu/unlimited-ocr` |
| Qwen-Image-ControlNet-Union | `Bertorino/Qwen-Image-ControlNet-Union` | HuggingFace | 3.29 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/Bertorino/Qwen-Image-ControlNet-Union` |
| FLUX.1-Krea-dev | `black-forest-labs/FLUX.1-Krea-dev` | HuggingFace | 51.67 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/black-forest-labs/FLUX.1-Krea-dev` |
| RMBG-1.4 | `briaai/RMBG-1.4` | HuggingFace | 803.20 MiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/briaai/RMBG-1.4` |
| FLUX.1-Krea-dev-scaled-fp8 | `Clybius/FLUX.1-Krea-dev-scaled-fp8` | HuggingFace | 22.17 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/Clybius/FLUX.1-Krea-dev-scaled-fp8` |
| Depth-Anything-3 | `Comfy-Org/Depth-Anything-3` | ModelScope | 3.12 GiB | Active | 5001,8100,10027 | `/models/ModelScope/Comfy-Org/Depth-Anything-3` |
| FLUX.1-Krea-dev_ComfyUI | `Comfy-Org/FLUX.1-Krea-dev_ComfyUI` | HuggingFace | 11.09 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/Comfy-Org/FLUX.1-Krea-dev_ComfyUI` |
| Krea-2 | `Comfy-Org/Krea-2` | ModelScope | 136.50 GiB | Active | 5001,8100,10027 | `/models/ModelScope/Comfy-Org/Krea-2` |
| Qwen-Image-DiffSynth-ControlNets | `Comfy-Org/Qwen-Image-DiffSynth-ControlNets` | HuggingFace | 7.21 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/Comfy-Org/Qwen-Image-DiffSynth-ControlNets` |
| Qwen-Image-InstantX-ControlNets | `Comfy-Org/Qwen-Image-InstantX-ControlNets` | HuggingFace | 3.29 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/Comfy-Org/Qwen-Image-InstantX-ControlNets` |
| Real-ESRGAN_repackaged | `Comfy-Org/Real-ESRGAN_repackaged` | ModelScope | 63.76 MiB | Active | 5001,8100,10027 | `/models/ModelScope/Comfy-Org/Real-ESRGAN_repackaged` |
| sam3.1 | `Comfy-Org/sam3.1` | ModelScope | 1.63 GiB | Active | 5001,8100,10027 | `/models/ModelScope/Comfy-Org/sam3.1` |
| SeedVR2 | `Comfy-Org/SeedVR2` | ModelScope | 15.35 GiB | Active | 5001,8100,10027 | `/models/ModelScope/Comfy-Org/SeedVR2` |
| sigclip_vision_384 | `Comfy-Org/sigclip_vision_384` | HuggingFace | 816.83 MiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/Comfy-Org/sigclip_vision_384` |
| vae-text-encorder-for-flux-klein-4b | `Comfy-Org/vae-text-encorder-for-flux-klein-4b` | ModelScope | 25.83 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/Comfy-Org/vae-text-encorder-for-flux-klein-4b` |
| vae-text-encorder-for-flux-klein-9b | `Comfy-Org/vae-text-encorder-for-flux-klein-9b` | ModelScope | 29.97 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/Comfy-Org/vae-text-encorder-for-flux-klein-9b` |
| clip_vision_g | `comfyanonymous/clip_vision_g` | HuggingFace | 3.44 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/comfyanonymous/clip_vision_g` |
| krea2-identity-edit | `conradlocke/krea2-identity-edit` | HuggingFace | 1.70 GiB | Active | 10027,8200,8100,5001 | `/models/HuggingFace/conradlocke/krea2-identity-edit` |
| ms-marco-minilm-l4-v2 | `cross-encoder/ms-marco-minilm-l4-v2` | Sinapisai | 715.97 MiB | Active | 8300 | `/models/Sinapisai/cross-encoder/ms-marco-minilm-l4-v2` |
| ms-marco-minilm-l6-v2 | `cross-encoder/ms-marco-minilm-l6-v2` | Sinapisai | 848.92 MiB | Active | 8300 | `/models/Sinapisai/cross-encoder/ms-marco-minilm-l6-v2` |
| VOSR | `CSWRY/VOSR` | HuggingFace | 22.15 GiB | Active | 5001,8100,10027 | `/models/HuggingFace/CSWRY/VOSR` |
| DeepSeek-OCR-2 | `deepseek-ai/DeepSeek-OCR-2` | ModelScope | 6.32 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/deepseek-ai/DeepSeek-OCR-2` |
| Video-Depth-Anything-Small | `depth-anything/Video-Depth-Anything-Small` | ModelScope | 111.05 MiB | Active | 5001,8100,10027 | `/models/ModelScope/depth-anything/Video-Depth-Anything-Small` |
| baidu.Unlimited-OCR-GGUF | `DevQuasar/baidu.Unlimited-OCR-GGUF` | ModelScope | 11.44 GiB | Active | 5001,8100,10027 | `/models/ModelScope/DevQuasar/baidu.Unlimited-OCR-GGUF` |
| distilbert-base-uncased | `distilbert/distilbert-base-uncased` | Sinapisai | 1.42 GiB | Active | 8300 | `/models/Sinapisai/distilbert/distilbert-base-uncased` |
| MiniMax-H3-Turbo-Lora-ComfyUI | `drbaph/MiniMax-H3-Turbo-Lora-ComfyUI` | HuggingFace | 591.55 MiB | Active | 10027,5001,8100 | `/models/HuggingFace/drbaph/MiniMax-H3-Turbo-Lora-ComfyUI` |
| pythia-160m | `eleutherai/pythia-160m` | Sinapisai | 717.32 MiB | Active | 8300 | `/models/Sinapisai/eleutherai/pythia-160m` |
| sam3 | `facebook/sam3` | ModelScope | 6.42 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/facebook/sam3` |
| w2v-bert-2.0 | `facebook/w2v-bert-2.0` | HuggingFace | 4.33 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/facebook/w2v-bert-2.0` |
| roberta-base | `facebookai/roberta-base` | Sinapisai | 2.62 GiB | Active | 8300 | `/models/Sinapisai/facebookai/roberta-base` |
| roberta-large | `facebookai/roberta-large` | Sinapisai | 7.02 GiB | Active | 8300 | `/models/Sinapisai/facebookai/roberta-large` |
| xlm-roberta-base | `facebookai/xlm-roberta-base` | Sinapisai | 5.92 GiB | Active | 8300 | `/models/Sinapisai/facebookai/xlm-roberta-base` |
| llama-joycaption-alpha-two-hf-llava | `fancyfeast/llama-joycaption-alpha-two-hf-llava` | HuggingFace | 16.64 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/fancyfeast/llama-joycaption-alpha-two-hf-llava` |
| llama-joycaption-beta-one-hf-llava | `fancyfeast/llama-joycaption-beta-one-hf-llava` | HuggingFace | 15.81 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/fancyfeast/llama-joycaption-beta-one-hf-llava` |
| FastVideo-FastH3-4-step-Preview-v1-LoRA | `FastVideo/FastVideo-FastH3-4-step-Preview-v1-LoRA` | ModelScope | 16.30 GiB | Active | 10027,8100,5001 | `/models/ModelScope/FastVideo/FastVideo-FastH3-4-step-Preview-v1-LoRA` |
| FireRed-Image-Edit-LoRA-Zoo | `FireRedTeam/FireRed-Image-Edit-LoRA-Zoo` | ModelScope | 1.89 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/FireRedTeam/FireRed-Image-Edit-LoRA-Zoo` |
| clip_vision | `gartajackhats1985/clip_vision` | HuggingFace | 6.58 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/gartajackhats1985/clip_vision` |
| siglip2-base-p32-256-ve | `gongjy/siglip2-base-p32-256-ve` | ModelScope | 180.37 MiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/gongjy/siglip2-base-p32-256-ve` |
| bert-base-cased | `google-bert/bert-base-cased` | Sinapisai | 1.71 GiB | Active | 8300 | `/models/Sinapisai/google-bert/bert-base-cased` |
| bert-base-uncased | `google-bert/bert-base-uncased` | Sinapisai | 3.22 GiB | Active | 8300 | `/models/Sinapisai/google-bert/bert-base-uncased` |
| t5-small | `google-t5/t5-small` | Sinapisai | 2.09 GiB | Active | 8300 | `/models/Sinapisai/google-t5/t5-small` |
| vit-base-patch16-224 | `google/vit-base-patch16-224` | Sinapisai | 1.29 GiB | Active | 8300,10027 | `/models/Sinapisai/google/vit-base-patch16-224` |
| Qwen-image-2.1_loras | `GooHAI/Qwen-image-2.1_loras` | HuggingFace | 456.15 MiB | Active | 5001,8100,8300,10027 | `/models/HuggingFace/GooHAI/Qwen-image-2.1_loras` |
| IP-Adapter | `h94/IP-Adapter` | HuggingFace | 18.46 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/h94/IP-Adapter` |
| mv-adapter | `huanngzh/mv-adapter` | HuggingFace | 6.32 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/huanngzh/mv-adapter` |
| granite-embedding-small-english-r2 | `ibm-granite/granite-embedding-small-english-r2` | Sinapisai | 185.29 MiB | Active | 8300 | `/models/Sinapisai/ibm-granite/granite-embedding-small-english-r2` |
| FLUX.1-dev-Controlnet-Union | `InstantX/FLUX.1-dev-Controlnet-Union` | HuggingFace | 6.16 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/InstantX/FLUX.1-dev-Controlnet-Union` |
| FLUX.1-dev-IP-Adapter | `InstantX/FLUX.1-dev-IP-Adapter` | HuggingFace | 4.97 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/InstantX/FLUX.1-dev-IP-Adapter` |
| Qwen-Image-ControlNet-Inpainting | `InstantX/Qwen-Image-ControlNet-Inpainting` | ModelScope | 3.97 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/InstantX/Qwen-Image-ControlNet-Inpainting` |
| Qwen-Image-ControlNet-Inpainting | `InstantX/Qwen-Image-ControlNet-Inpainting` | HuggingFace | 3.97 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/InstantX/Qwen-Image-ControlNet-Inpainting` |
| Qwen-Image-ControlNet-Union | `InstantX/Qwen-Image-ControlNet-Union` | HuggingFace | 3.30 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/InstantX/Qwen-Image-ControlNet-Union` |
| interpolation | `—` | Internal | 274.50 MiB | Active | 5001,8100,8200,10027 | `/models/comfyui/models/interpolation` |
| multilingual-e5-base | `intfloat/multilingual-e5-base` | Sinapisai | 4.96 GiB | Active | 8300 | `/models/Sinapisai/intfloat/multilingual-e5-base` |
| multilingual-e5-large | `intfloat/multilingual-e5-large` | Sinapisai | 8.90 GiB | Active | 8300 | `/models/Sinapisai/intfloat/multilingual-e5-large` |
| multilingual-e5-small | `intfloat/multilingual-e5-small` | Sinapisai | 2.12 GiB | Active | 8300 | `/models/Sinapisai/intfloat/multilingual-e5-small` |
| seduca_lora | `jason0573/seduca_lora` | HuggingFace | 11.91 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/jason0573/seduca_lora` |
| LTX-2.3-Transition-LORA | `joyfox/LTX-2.3-Transition-LORA` | HuggingFace | 372.15 MiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/joyfox/LTX-2.3-Transition-LORA` |
| minimax_h3_latent_upscaler_3d_fp16_V2 | `KENIC-1/minimax_h3_latent_upscaler_3d_fp16_V2` | HuggingFace | 658.60 MiB | Active | 10027,5001,8300,8100 | `/models/HuggingFace/KENIC-1/minimax_h3_latent_upscaler_3d_fp16_V2` |
| DepthAnythingV2-safetensors | `Kijai/DepthAnythingV2-safetensors` | ModelScope | 5.06 GiB | Active | 5001,8100,10027 | `/models/ModelScope/Kijai/DepthAnythingV2-safetensors` |
| Krea-2-Raw | `krea/Krea-2-Raw` | ModelScope | 57.75 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/krea/Krea-2-Raw` |
| Krea-2-Turbo | `krea/Krea-2-Turbo` | ModelScope | 57.74 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/krea/Krea-2-Turbo` |
| clap-htsat-fused | `laion/clap-htsat-fused` | Sinapisai | 1.15 GiB | Active | 10027,8300 | `/models/Sinapisai/laion/clap-htsat-fused` |
| clip-vit-b-32-laion2b-s34b-b79k | `laion/clip-vit-b-32-laion2b-s34b-b79k` | Sinapisai | 2.26 GiB | Active | 8300 | `/models/Sinapisai/laion/clip-vit-b-32-laion2b-s34b-b79k` |
| MiniMax-H3-Turbo-Lora | `larryvrh/MiniMax-H3-Turbo-Lora` | HuggingFace | 103.14 GiB | Active | 8100,10027 | `/models/HuggingFace/larryvrh/MiniMax-H3-Turbo-Lora` |
| Minimax_h3_latent_Upscaler | `LBH-123-AI/Minimax_h3_latent_Upscaler` | HuggingFace | 2.58 GiB | Active | 10027,8100,5001 | `/models/HuggingFace/LBH-123-AI/Minimax_h3_latent_Upscaler` |
| Minimax_h3_latent_Upscaler | `LBH-123-AI/Minimax_h3_latent_Upscaler` | ModelScope | 5.15 GiB | Active | 5001,8100,8200,8300,10027 | `/models/ModelScope/LBH-123-AI/Minimax_h3_latent_Upscaler` |
| Krea-2-Turbo-bf16 | `Leonaraa/Krea-2-Turbo-bf16` | ModelScope | 37.32 GiB | Active | 5001,8100,10027 | `/models/ModelScope/Leonaraa/Krea-2-Turbo-bf16` |
| FLUX.1-Kontext-dev-LoRA-Illustration-Style | `LiblibAI/FLUX.1-Kontext-dev-LoRA-Illustration-Style` | ModelScope | 151.64 MiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/LiblibAI/FLUX.1-Kontext-dev-LoRA-Illustration-Style` |
| Ltx2.3-VBVR-lora-I2V | `LiconStudio/Ltx2.3-VBVR-lora-I2V` | HuggingFace | 528.34 MiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/LiconStudio/Ltx2.3-VBVR-lora-I2V` |
| LTX-2-19b-IC-LoRA-Canny-Control | `Lightricks/LTX-2-19b-IC-LoRA-Canny-Control` | ModelScope | 624.15 MiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/Lightricks/LTX-2-19b-IC-LoRA-Canny-Control` |
| LTX-2-19b-IC-LoRA-Depth-Control | `Lightricks/LTX-2-19b-IC-LoRA-Depth-Control` | ModelScope | 624.15 MiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/Lightricks/LTX-2-19b-IC-LoRA-Depth-Control` |
| LTX-2-19b-IC-LoRA-Detailer | `Lightricks/LTX-2-19b-IC-LoRA-Detailer` | ModelScope | 2.44 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/Lightricks/LTX-2-19b-IC-LoRA-Detailer` |
| LTX-2-19b-IC-LoRA-Pose-Control | `Lightricks/LTX-2-19b-IC-LoRA-Pose-Control` | ModelScope | 624.15 MiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/Lightricks/LTX-2-19b-IC-LoRA-Pose-Control` |
| LTX-2-19b-LoRA-Camera-Control-Dolly-In | `Lightricks/LTX-2-19b-LoRA-Camera-Control-Dolly-In` | ModelScope | 312.15 MiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/Lightricks/LTX-2-19b-LoRA-Camera-Control-Dolly-In` |
| LTX-2-19b-LoRA-Camera-Control-Dolly-Left | `Lightricks/LTX-2-19b-LoRA-Camera-Control-Dolly-Left` | ModelScope | 312.15 MiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/Lightricks/LTX-2-19b-LoRA-Camera-Control-Dolly-Left` |
| LTX-2-19b-LoRA-Camera-Control-Dolly-Out | `Lightricks/LTX-2-19b-LoRA-Camera-Control-Dolly-Out` | ModelScope | 312.15 MiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/Lightricks/LTX-2-19b-LoRA-Camera-Control-Dolly-Out` |
| LTX-2-19b-LoRA-Camera-Control-Dolly-Right | `Lightricks/LTX-2-19b-LoRA-Camera-Control-Dolly-Right` | ModelScope | 312.15 MiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/Lightricks/LTX-2-19b-LoRA-Camera-Control-Dolly-Right` |
| LTX-2-19b-LoRA-Camera-Control-Jib-Down | `Lightricks/LTX-2-19b-LoRA-Camera-Control-Jib-Down` | ModelScope | 2.06 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/Lightricks/LTX-2-19b-LoRA-Camera-Control-Jib-Down` |
| LTX-2-19b-LoRA-Camera-Control-Jib-Up | `Lightricks/LTX-2-19b-LoRA-Camera-Control-Jib-Up` | ModelScope | 2.06 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/Lightricks/LTX-2-19b-LoRA-Camera-Control-Jib-Up` |
| LTX-2-19b-LoRA-Camera-Control-Static | `Lightricks/LTX-2-19b-LoRA-Camera-Control-Static` | ModelScope | 2.06 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/Lightricks/LTX-2-19b-LoRA-Camera-Control-Static` |
| LTX-2.3-22b-IC-LoRA-Colorization | `Lightricks/LTX-2.3-22b-IC-LoRA-Colorization` | ModelScope | 864.10 MiB | Active | 5001,8100,10027 | `/models/ModelScope/Lightricks/LTX-2.3-22b-IC-LoRA-Colorization` |
| LTX-2.3-22b-IC-LoRA-Day-To-Night | `Lightricks/LTX-2.3-22b-IC-LoRA-Day-To-Night` | ModelScope | 312.15 MiB | Active | 5001,8100,10027 | `/models/ModelScope/Lightricks/LTX-2.3-22b-IC-LoRA-Day-To-Night` |
| LTX-2.3-22b-IC-LoRA-Deblur | `Lightricks/LTX-2.3-22b-IC-LoRA-Deblur` | ModelScope | 864.10 MiB | Active | 5001,8100,10027 | `/models/ModelScope/Lightricks/LTX-2.3-22b-IC-LoRA-Deblur` |
| LTX-2.3-22b-IC-LoRA-Decompression | `Lightricks/LTX-2.3-22b-IC-LoRA-Decompression` | ModelScope | 864.10 MiB | Active | 5001,8100,10027 | `/models/ModelScope/Lightricks/LTX-2.3-22b-IC-LoRA-Decompression` |
| LTX-2.3-22b-IC-LoRA-DubIt | `Lightricks/LTX-2.3-22b-IC-LoRA-DubIt` | ModelScope | 2.30 GiB | Active | 5001,8100,10027 | `/models/ModelScope/Lightricks/LTX-2.3-22b-IC-LoRA-DubIt` |
| LTX-2.3-22b-IC-LoRA-In-Outpainting | `Lightricks/LTX-2.3-22b-IC-LoRA-In-Outpainting` | ModelScope | 1.22 GiB | Active | 5001,8100,10027 | `/models/ModelScope/Lightricks/LTX-2.3-22b-IC-LoRA-In-Outpainting` |
| LTX-2.3-22b-IC-LoRA-Motion-Track-Control | `Lightricks/LTX-2.3-22b-IC-LoRA-Motion-Track-Control` | ModelScope | 312.17 MiB | Active | 5001,8100,10027 | `/models/ModelScope/Lightricks/LTX-2.3-22b-IC-LoRA-Motion-Track-Control` |
| LTX-2.3-22b-IC-LoRA-Pixel-Spatial-Upscaler | `Lightricks/LTX-2.3-22b-IC-LoRA-Pixel-Spatial-Upscaler` | ModelScope | 1.22 GiB | Active | 5001,8100,10027 | `/models/ModelScope/Lightricks/LTX-2.3-22b-IC-LoRA-Pixel-Spatial-Upscaler` |
| LTX-2.3-22b-IC-LoRA-Union-Control | `Lightricks/LTX-2.3-22b-IC-LoRA-Union-Control` | ModelScope | 624.17 MiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/Lightricks/LTX-2.3-22b-IC-LoRA-Union-Control` |
| LTX-2.3-22b-IC-LoRA-Water-Simulation | `Lightricks/LTX-2.3-22b-IC-LoRA-Water-Simulation` | ModelScope | 864.10 MiB | Active | 5001,8100,10027 | `/models/ModelScope/Lightricks/LTX-2.3-22b-IC-LoRA-Water-Simulation` |
| ltxv-spatial-upscaler-0.9.7 | `Lightricks/ltxv-spatial-upscaler-0.9.7` | HuggingFace | 2.61 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/Lightricks/ltxv-spatial-upscaler-0.9.7` |
| Wan2.2-Distill-Loras | `lightx2v/Wan2.2-Distill-Loras` | HuggingFace | 2.42 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/lightx2v/Wan2.2-Distill-Loras` |
| MiniMax-H3-VAE-ONNX | `lihaoyun6/MiniMax-H3-VAE-ONNX` | HuggingFace | 4.85 GiB | Active | 10027,5001,8100 | `/models/HuggingFace/lihaoyun6/MiniMax-H3-VAE-ONNX` |
| Linq-Embed-Mistral | `Linq-AI-Research/Linq-Embed-Mistral` | HuggingFace | 13.25 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/Linq-AI-Research/Linq-Embed-Mistral` |
| ControlNet | `lllyasviel/ControlNet` | HuggingFace | 34.16 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/lllyasviel/ControlNet` |
| next-scene-qwen-image-lora-2509 | `lovis93/next-scene-qwen-image-lora-2509` | HuggingFace | 587.40 MiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/lovis93/next-scene-qwen-image-lora-2509` |
| YuE2-Vae | `m-a-p/YuE2-Vae` | ModelScope | 505.94 MiB | Active | 5001,8100,10027 | `/models/ModelScope/m-a-p/YuE2-Vae` |
| VOSR2 | `mailzwj/VOSR2` | ModelScope | 6.49 GiB | Active | 10027,5001,8100,8300 | `/models/ModelScope/mailzwj/VOSR2` |
| Florence-2-large-PromptGen-v1.5 | `MiaoshouAI/Florence-2-large-PromptGen-v1.5` | HuggingFace | 3.07 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/MiaoshouAI/Florence-2-large-PromptGen-v1.5` |
| Florence-2-large-PromptGen-v2.0 | `MiaoshouAI/Florence-2-large-PromptGen-v2.0` | HuggingFace | 3.07 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/MiaoshouAI/Florence-2-large-PromptGen-v2.0` |
| florence-2-base | `microsoft/florence-2-base` | Sinapisai | 887.22 MiB | Active | 8300 | `/models/Sinapisai/microsoft/florence-2-base` |
| SeedVR2_comfyUI | `mirror013/SeedVR2_comfyUI` | ModelScope | 18.97 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/mirror013/SeedVR2_comfyUI` |
| animatediff-motion-lora-pan-left | `models/animatediff-motion-lora-pan-left` | Internal | 73.80 MiB | Active | 5001,8100,8200,10027 | `/models/comfyui/models/animatediff-motion-lora-pan-left` |
| animatediff-motion-lora-rolling-anticlockwise | `models/animatediff-motion-lora-rolling-anticlockwise` | Internal | 73.80 MiB | Active | 5001,8100,8200,10027 | `/models/comfyui/models/animatediff-motion-lora-rolling-anticlockwise` |
| animatediff-motion-lora-zoom-in | `models/animatediff-motion-lora-zoom-in` | Internal | 73.80 MiB | Active | 5001,8100,8200,10027 | `/models/comfyui/models/animatediff-motion-lora-zoom-in` |
| animatediff-motion-lora-zoom-out | `models/animatediff-motion-lora-zoom-out` | Internal | 73.80 MiB | Active | 5001,8100,8200,10027 | `/models/comfyui/models/animatediff-motion-lora-zoom-out` |
| animatediff_motion_lora | `models/animatediff_motion_lora` | Internal | 1.01 GiB | Active | 5001,8100,8200,10027 | `/models/comfyui/models/animatediff_motion_lora` |
| bert-base-uncased | `models/bert-base-uncased` | Internal | 1016.84 MiB | Active | 8100,5001,10027 | `/models/comfyui/models/bert-base-uncased` |
| clip | `models/clip` | Internal | 13.90 GiB | Active | 5001,8100,8200,10027 | `/models/comfyui/models/clip` |
| clip_vision | `models/clip_vision` | Internal | 10.36 GiB | Active | 5001,8100,8200,10027 | `/models/comfyui/models/clip_vision` |
| ComfyUI_IPAdapter_plus | `models/ComfyUI_IPAdapter_plus` | Internal | 44.98 GiB | Active | 5001,8100,8200,10027 | `/models/comfyui/models/ComfyUI_IPAdapter_plus` |
| controlnet | `models/controlnet` | Internal | 31.49 GiB | Active | 5001,8100,8200,10027 | `/models/comfyui/models/controlnet` |
| Controlnet | `models/Controlnet` | Internal | 40.73 GiB | Active | 5001,8100,8200,10027 | `/models/comfyui/models/Controlnet` |
| ControlNet | `models/ControlNet` | Internal | 13.33 GiB | Active | 5001,8100,8200,10027 | `/models/stable-diffusion-webui/models/ControlNet` |
| hyperflow | `models/hyperflow` | Internal | 7.31 GiB | Active | 10027,5001,8100 | `/models/comfyui/models/hyperflow` |
| insightface | `models/insightface` | Internal | 608.70 MiB | Active | 8100,5001 | `/models/comfyui/models/insightface` |
| ipadapter | `models/ipadapter` | Internal | 12.65 GiB | Active | 5001,8100,8200,10027 | `/models/comfyui/models/ipadapter` |
| krea2 | `models/krea2` | Internal | 1.70 GiB | Active | 5001,8100,10027 | `/models/comfyui/models/krea2` |
| latent_upscale_models | `models/latent_upscale_models` | Internal | 1.98 GiB | Active | 8300 | `/models/comfyui/models/latent_upscale_models` |
| Lora | `models/Lora` | Internal | 1.32 GiB | Active | 5001,8100,8200,10027 | `/models/stable-diffusion-webui/models/Lora` |
| loras | `models/loras` | Internal | 174.14 GiB | Active | 5001,8100,8200,10027,8300 | `/models/comfyui/models/loras` |
| RMBG | `models/RMBG` | Internal | 180.27 MiB | Active | 10027,5001,8100 | `/models/comfyui/models/RMBG` |
| sam2 | `models/sam2` | Internal | 3.64 GiB | Active | 5001,8100,10027 | `/models/comfyui/models/sam2` |
| SEEDVR2 | `models/SEEDVR2` | Internal | 28.19 GiB | Active | 8100,5001 | `/models/comfyui/models/SEEDVR2` |
| semantic_bridge | `models/semantic_bridge` | Internal | 10.51 MiB | Active | 5001,8100,10027 | `/models/comfyui/models/semantic_bridge` |
| upscale_models | `models/upscale_models` | Internal | 1.15 GiB | Active | 5001,8100,8200,10027 | `/models/comfyui/models/upscale_models` |
| vae | `models/vae` | Internal | 15.56 GiB | Active | 5001,8100,8200,10027,8300 | `/models/comfyui/models/vae` |
| vosr2 | `models/vosr2` | Internal | 1.13 GiB | Active | 8300 | `/models/comfyui/models/vosr2` |
| YuE2-instrumental-cot-full-loras | `Mothersuperior/YuE2-instrumental-cot-full-loras` | ModelScope | 602.12 MiB | Active | 5001,8100,8200,8300,10027 | `/models/ModelScope/Mothersuperior/YuE2-instrumental-cot-full-loras` |
| wan2.2-vae | `muse/wan2.2-vae` | ModelScope | 1.31 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/muse/wan2.2-vae` |
| nomic-embed-text-v1.5 | `nomic-ai/nomic-embed-text-v1.5` | Sinapisai | 2.06 GiB | Active | 8300 | `/models/Sinapisai/nomic-ai/nomic-embed-text-v1.5` |
| SeedVR2_comfyUI | `numz/SeedVR2_comfyUI` | HuggingFace | 29.38 GiB | Active | 5001,8100,10027 | `/models/HuggingFace/numz/SeedVR2_comfyUI` |
| gpt2 | `openai-community/gpt2` | Sinapisai | 5.25 GiB | Active | 8300 | `/models/Sinapisai/openai-community/gpt2` |
| clip-vit-large-patch14 | `openai/clip-vit-large-patch14` | HuggingFace | 6.38 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/openai/clip-vit-large-patch14` |
| mineru-4_models_torch | `opendatalab/mineru-4_models_torch` | Sinapisai | 853.43 MiB | Active | 8300 | `/models/Sinapisai/opendatalab/mineru-4_models_torch` |
| mineru2.5-pro-2605-1.2b | `opendatalab/mineru2.5-pro-2605-1.2b` | Sinapisai | 2.17 GiB | Active | 8300 | `/models/Sinapisai/opendatalab/mineru2.5-pro-2605-1.2b` |
| caption_grounding_2B | `ostris/caption_grounding_2B` | HuggingFace | 4.25 GiB | Active | 5001,8100,8300,10027 | `/models/HuggingFace/ostris/caption_grounding_2B` |
| ideogram_4_training_adapter | `ostris/ideogram_4_training_adapter` | HuggingFace | 201.93 MiB | Active | 10027,8100,8300,5001 | `/models/HuggingFace/ostris/ideogram_4_training_adapter` |
| ideogram_4_unconditional_lora | `ostris/ideogram_4_unconditional_lora` | HuggingFace | 103.92 MiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/ostris/ideogram_4_unconditional_lora` |
| krea2_turbo_training_adapter | `ostris/krea2_turbo_training_adapter` | ModelScope | 218.00 MiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/ostris/krea2_turbo_training_adapter` |
| minimax_h3_training_adapter | `ostris/minimax_h3_training_adapter` | ModelScope | 1.92 GiB | Active | 10027 | `/models/ModelScope/ostris/minimax_h3_training_adapter` |
| minimax_h3_training_adapter | `ostris/minimax_h3_training_adapter` | HuggingFace | 906.70 MiB | Active | 5001,8100,8300,10027 | `/models/HuggingFace/ostris/minimax_h3_training_adapter` |
| face_yolov8m | `outfly/face_yolov8m` | HuggingFace | 41.23 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/outfly/face_yolov8m` |
| ERNIE-Image | `PaddlePaddle/ERNIE-Image` | ModelScope | 29.47 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/PaddlePaddle/ERNIE-Image` |
| Qwen-Image-2512-Fun-Controlnet-Union | `PAI/Qwen-Image-2512-Fun-Controlnet-Union` | ModelScope | 3.27 GiB | Active | 5001,8100,10027 | `/models/ModelScope/PAI/Qwen-Image-2512-Fun-Controlnet-Union` |
| Wan2.2-Fun-Reward-LoRAs | `PAI/Wan2.2-Fun-Reward-LoRAs` | ModelScope | 3.20 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/PAI/Wan2.2-Fun-Reward-LoRAs` |
| Z-Image-Turbo-Fun-Controlnet-Union | `PAI/Z-Image-Turbo-Fun-Controlnet-Union` | ModelScope | 2.90 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/PAI/Z-Image-Turbo-Fun-Controlnet-Union` |
| Z-Image-Turbo-Fun-Controlnet-Union-2.1 | `PAI/Z-Image-Turbo-Fun-Controlnet-Union-2.1` | ModelScope | 41.36 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/PAI/Z-Image-Turbo-Fun-Controlnet-Union-2.1` |
| Real-ESRGAN-x4plus | `qualcomm/Real-ESRGAN-x4plus` | HuggingFace | 222.77 MiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/qualcomm/Real-ESRGAN-x4plus` |
| qwen3-embedding-0.6b | `qwen/qwen3-embedding-0.6b` | Sinapisai | 1.12 GiB | Active | 8300 | `/models/Sinapisai/qwen/qwen3-embedding-0.6b` |
| Qwen3-Embedding-8B-GGUF | `Qwen/Qwen3-Embedding-8B-GGUF` | ModelScope | 41.72 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/Qwen/Qwen3-Embedding-8B-GGUF` |
| Qwen3-VL-Embedding-8B | `Qwen/Qwen3-VL-Embedding-8B` | ModelScope | 15.19 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/Qwen/Qwen3-VL-Embedding-8B` |
| clip_vision_h | `ratoenien/clip_vision_h` | HuggingFace | 1.18 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/ratoenien/clip_vision_h` |
| flux_dev_openpose_controlnet | `raulc0399/flux_dev_openpose_controlnet` | HuggingFace | 2.77 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/raulc0399/flux_dev_openpose_controlnet` |
| UltraFlux-vae_v1 | `Ricky520/UltraFlux-vae_v1` | ModelScope | 319.77 MiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/Ricky520/UltraFlux-vae_v1` |
| Krea2-realism-V2 | `RudySen/Krea2-realism-V2` | HuggingFace | 1.46 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/RudySen/Krea2-realism-V2` |
| rh-kook-moss-base-lora | `RunningHubAI/rh-kook-moss-base-lora` | HuggingFace | 142.02 MiB | Active | 5001,8100,8300,10027 | `/models/HuggingFace/RunningHubAI/rh-kook-moss-base-lora` |
| rh-kook-moss-sft-lora | `RunningHubAI/rh-kook-moss-sft-lora` | HuggingFace | 142.02 MiB | Active | 5001,8300,10027 | `/models/HuggingFace/RunningHubAI/rh-kook-moss-sft-lora` |
| sam3 | `—` | Internal | 4.81 GiB | Active | 5001,8100,8200,10027 | `/models/comfyui/models/sam3` |
| SenseNova-U1.5-8B-MoT-LoRAs | `SenseNova/SenseNova-U1.5-8B-MoT-LoRAs` | ModelScope | 777.13 MiB | Active | 10027 | `/models/ModelScope/SenseNova/SenseNova-U1.5-8B-MoT-LoRAs` |
| all-minilm-l6-v2 | `sentence-transformers/all-minilm-l6-v2` | Sinapisai | 931.69 MiB | Active | 8300 | `/models/Sinapisai/sentence-transformers/all-minilm-l6-v2` |
| all-mpnet-base-v2 | `sentence-transformers/all-mpnet-base-v2` | Sinapisai | 3.56 GiB | Active | 8300 | `/models/Sinapisai/sentence-transformers/all-mpnet-base-v2` |
| paraphrase-multilingual-minilm-l12-v2 | `sentence-transformers/paraphrase-multilingual-minilm-l12-v2` | Sinapisai | 4.30 GiB | Active | 8300 | `/models/Sinapisai/sentence-transformers/paraphrase-multilingual-minilm-l12-v2` |
| paraphrase-multilingual-mpnet-base-v2 | `sentence-transformers/paraphrase-multilingual-mpnet-base-v2` | Sinapisai | 10.11 GiB | Active | 8300 | `/models/Sinapisai/sentence-transformers/paraphrase-multilingual-mpnet-base-v2` |
| FLUX.1-dev-ControlNet-Union-Pro-2.0 | `Shakker-Labs/FLUX.1-dev-ControlNet-Union-Pro-2.0` | HuggingFace | 3.99 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/Shakker-Labs/FLUX.1-dev-ControlNet-Union-Pro-2.0` |
| GroundingDINO | `ShilongLiu/GroundingDINO` | HuggingFace | 1.52 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/ShilongLiu/GroundingDINO` |
| Fizgig-MiniMax-H3-Image-Training-Adapter | `ShootTheSound/Fizgig-MiniMax-H3-Image-Training-Adapter` | HuggingFace | 142.27 MiB | Active | 10027,8100,8300,5001 | `/models/HuggingFace/ShootTheSound/Fizgig-MiniMax-H3-Image-Training-Adapter` |
| Z-Image-Turbo-Fun-Controlnet-Union-2.1-8steps-fp8 | `shuhanash/Z-Image-Turbo-Fun-Controlnet-Union-2.1-8steps-fp8` | ModelScope | 7.19 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/shuhanash/Z-Image-Turbo-Fun-Controlnet-Union-2.1-8steps-fp8` |
| sdxl-vae | `stabilityai/sdxl-vae` | HuggingFace | 957.49 MiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/stabilityai/sdxl-vae` |
| t2i-adapter-lineart-sdxl-1.0 | `TencentARC/t2i-adapter-lineart-sdxl-1.0` | HuggingFace | 452.22 MiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/TencentARC/t2i-adapter-lineart-sdxl-1.0` |
| LTX2.3_Distilled_Lora_1.1_Experiments | `TenStrip/LTX2.3_Distilled_Lora_1.1_Experiments` | HuggingFace | 2.61 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/TenStrip/LTX2.3_Distilled_Lora_1.1_Experiments` |
| refcontrol-flux-kontext-reference-pose-lora | `thedeoxen/refcontrol-flux-kontext-reference-pose-lora` | HuggingFace | 359.86 MiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/thedeoxen/refcontrol-flux-kontext-reference-pose-lora` |
| mobilenetv3_small_100.lamb_in1k | `timm/mobilenetv3_small_100.lamb_in1k` | Sinapisai | 19.60 MiB | Active | 8300 | `/models/Sinapisai/timm/mobilenetv3_small_100.lamb_in1k` |
| tf_efficientnetv2_s.in21k_ft_in1k | `timm/tf_efficientnetv2_s.in21k_ft_in1k` | Sinapisai | 165.22 MiB | Active | 8300 | `/models/Sinapisai/timm/tf_efficientnetv2_s.in21k_ft_in1k` |
| upscaler | `uwg/upscaler` | HuggingFace | 8.09 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/uwg/upscaler` |
| numz_SeedVR2_comfyUI | `VerStella/numz_SeedVR2_comfyUI` | ModelScope | 18.97 GiB | Active | 10027,8300,8100,5001 | `/models/ModelScope/VerStella/numz_SeedVR2_comfyUI` |
| Qwen3-Reranker-8B-GGUF-llama_cpp | `Voodisss/Qwen3-Reranker-8B-GGUF-llama_cpp` | HuggingFace | 7.49 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/Voodisss/Qwen3-Reranker-8B-GGUF-llama_cpp` |
| indonesian-roberta-base-posp-tagger | `w11wo/indonesian-roberta-base-posp-tagger` | Sinapisai | 1.39 GiB | Active | 8300 | `/models/Sinapisai/w11wo/indonesian-roberta-base-posp-tagger` |
| controlavideo-depth | `weifeng-chen/controlavideo-depth` | HuggingFace | 3.77 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/weifeng-chen/controlavideo-depth` |
| controlnet-tile-sdxl-1.0 | `xinsir/controlnet-tile-sdxl-1.0` | HuggingFace | 2.34 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/xinsir/controlnet-tile-sdxl-1.0` |
| controlnet-union-sdxl-1.0 | `xinsir/controlnet-union-sdxl-1.0` | HuggingFace | 4.72 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/xinsir/controlnet-union-sdxl-1.0` |
| flux-controlnet-collections | `XLabs-AI/flux-controlnet-collections` | HuggingFace | 712.82 MiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/XLabs-AI/flux-controlnet-collections` |
| flux-ip-adapter | `XLabs-AI/flux-ip-adapter` | HuggingFace | 945.02 MiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/XLabs-AI/flux-ip-adapter` |
| flux-ip-adapter-v2 | `XLabs-AI/flux-ip-adapter-v2` | HuggingFace | 1009.13 MiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/XLabs-AI/flux-ip-adapter-v2` |
| yolo | `—` | Internal | 161.88 MiB | Active | 10027,8100,8200,5001 | `/models/comfyui/models/yolo` |
| Qwen3.6-27B-NVFP4-GGUF | `LibertAIDAI/Qwen3.6-27B-NVFP4-GGUF` | HuggingFace | 61.46 GiB | Offline |  | `/models/HuggingFace/LibertAIDAI/Qwen3.6-27B-NVFP4-GGUF` |

### 音频与语音（32 条）

| 名称 | 仓库（RepoName） | 来源 | 大小 | 状态 | 可用区 ID | 挂载路径 |
|---|---|---|---:|---|---|---|
| Ace-Step1.5 | `ACE-Step/Ace-Step1.5` | ModelScope | 9.40 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/ACE-Step/Ace-Step1.5` |
| acestep-transcriber | `ACE-Step/acestep-transcriber` | HuggingFace | 20.84 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/ACE-Step/acestep-transcriber` |
| MiniMax-Music-3 | `Comfy-Org/MiniMax-Music-3` | ModelScope | 57.59 GiB | Active | 5001,8100,10027 | `/models/ModelScope/Comfy-Org/MiniMax-Music-3` |
| drama-3 | `fishaudio/drama-3` | ModelScope | 38.65 GiB | Active | 5001,8100,8200,8300,10027 | `/models/ModelScope/fishaudio/drama-3` |
| fish-speech-1.5 | `fishaudio/fish-speech-1.5` | ModelScope | 1.37 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/fishaudio/fish-speech-1.5` |
| Fun-CosyVoice3-0.5B-2512 | `FunAudioLLM/Fun-CosyVoice3-0.5B-2512` | ModelScope | 8.18 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/FunAudioLLM/Fun-CosyVoice3-0.5B-2512` |
| kokoro-82m | `hexgrad/kokoro-82m` | Sinapisai | 346.49 MiB | Active | 8300,10027 | `/models/Sinapisai/hexgrad/kokoro-82m` |
| speech_paraformer-large-vad-punc_asr_nat-zh-cn-16k-common-vocab8404-pytorch | `iic/speech_paraformer-large-vad-punc_asr_nat-zh-cn-16k-common-vocab8404-pytorch` | ModelScope | 867.46 MiB | Active | 10027,8200,8100,5001,8300 | `/models/ModelScope/iic/speech_paraformer-large-vad-punc_asr_nat-zh-cn-16k-common-vocab8404-pytorch` |
| Ming-3.0-tts-0.5B | `inclusionAI/Ming-3.0-tts-0.5B` | ModelScope | 2.80 GiB | Active | 5001,8100,8300,10027 | `/models/ModelScope/inclusionAI/Ming-3.0-tts-0.5B` |
| Ming-3.0-tts-tiny | `inclusionAI/Ming-3.0-tts-tiny` | ModelScope | 16.77 GiB | Active | 10027,8300,5001,8100 | `/models/ModelScope/inclusionAI/Ming-3.0-tts-tiny` |
| IndexTTS-2 | `IndexTeam/IndexTTS-2` | ModelScope | 5.49 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/IndexTeam/IndexTTS-2` |
| IndexTTS-2 | `IndexTeam/IndexTTS-2` | HuggingFace | 5.49 GiB | Active | 5001,8100,8200,10027 | `/models/HuggingFace/IndexTeam/IndexTTS-2` |
| IndexTTS-2.5 | `IndexTeam/IndexTTS-2.5` | ModelScope | 5.11 GiB | Active | 5001,8100,10027 | `/models/ModelScope/IndexTeam/IndexTTS-2.5` |
| MiniMax-Music3 | `MiniMax/MiniMax-Music3` | ModelScope | 53.41 GiB | Active | 5001,8100,10027 | `/models/ModelScope/MiniMax/MiniMax-Music3` |
| mmaudio | `—` | Internal | 6.69 GiB | Active | 5001,8100,8200,10027 | `/models/comfyui/models/mmaudio` |
| asr | `models/asr` | Internal | 5.51 GiB | Active | 8300 | `/models/comfyui/models/asr` |
| fishaudioS2 | `models/fishaudioS2` | Internal | 23.46 GiB | Active | 5001,8100,8200,10027 | `/models/comfyui/models/fishaudioS2` |
| Qwen3-TTS-Models | `models/Qwen3-TTS-Models` | Internal | 4.21 GiB | Active | 5001,8100,10027 | `/models/comfyui/models/Qwen3-TTS-Models` |
| yue2-mothersuperior-realaudio-tokenizer-v4 | `Mothersuperior/yue2-mothersuperior-realaudio-tokenizer-v4` | ModelScope | 2.68 GiB | Active | 5001,8100,10027 | `/models/ModelScope/Mothersuperior/yue2-mothersuperior-realaudio-tokenizer-v4` |
| whisper-large-v3 | `openai/whisper-large-v3` | Sinapisai | 23.01 GiB | Active | 8300 | `/models/Sinapisai/openai/whisper-large-v3` |
| whisper-large-v3-turbo | `openai/whisper-large-v3-turbo` | Sinapisai | 1.51 GiB | Active | 10027,8300 | `/models/Sinapisai/openai/whisper-large-v3-turbo` |
| whisper-small | `openai/whisper-small` | Sinapisai | 3.61 GiB | Active | 8300 | `/models/Sinapisai/openai/whisper-small` |
| MOSS-Music-8B-Instruct | `OpenMOSS-Team/MOSS-Music-8B-Instruct` | HuggingFace | 16.87 GiB | Active | 8100,10027 | `/models/HuggingFace/OpenMOSS-Team/MOSS-Music-8B-Instruct` |
| Qwen3-ASR-0.6B | `Qwen/Qwen3-ASR-0.6B` | ModelScope | 1.75 GiB | Active | 10027,8100,5001,8300 | `/models/ModelScope/Qwen/Qwen3-ASR-0.6B` |
| Qwen3-ASR-1.7B | `Qwen/Qwen3-ASR-1.7B` | ModelScope | 4.38 GiB | Active | 10027,5001,8300,8100 | `/models/ModelScope/Qwen/Qwen3-ASR-1.7B` |
| Qwen3-TTS-12Hz-0.6B-CustomVoice | `Qwen/Qwen3-TTS-12Hz-0.6B-CustomVoice` | ModelScope | 2.33 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/Qwen/Qwen3-TTS-12Hz-0.6B-CustomVoice` |
| qwen3-tts-12hz-1.7b-base | `qwen/qwen3-tts-12hz-1.7b-base` | Sinapisai | 4.23 GiB | Active | 8300 | `/models/Sinapisai/qwen/qwen3-tts-12hz-1.7b-base` |
| Qwen3-TTS-12Hz-1.7B-Base | `Qwen/Qwen3-TTS-12Hz-1.7B-Base` | ModelScope | 4.23 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/Qwen/Qwen3-TTS-12Hz-1.7B-Base` |
| Qwen3-TTS-12Hz-1.7B-CustomVoice | `Qwen/Qwen3-TTS-12Hz-1.7B-CustomVoice` | ModelScope | 4.21 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/Qwen/Qwen3-TTS-12Hz-1.7B-CustomVoice` |
| Qwen3-TTS-12Hz-1.7B-VoiceDesign | `Qwen/Qwen3-TTS-12Hz-1.7B-VoiceDesign` | ModelScope | 4.21 GiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/Qwen/Qwen3-TTS-12Hz-1.7B-VoiceDesign` |
| Qwen3-TTS-Tokenizer-12Hz | `Qwen/Qwen3-TTS-Tokenizer-12Hz` | ModelScope | 650.74 MiB | Active | 5001,8100,8200,10027 | `/models/ModelScope/Qwen/Qwen3-TTS-Tokenizer-12Hz` |
| Index-TTS | `IndexTeam/Index-TTS` | HuggingFace | 2.88 GiB | Offline |  | `/models/HuggingFace/IndexTeam/Index-TTS` |

