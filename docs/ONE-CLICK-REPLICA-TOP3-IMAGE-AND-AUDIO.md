# 图像生成与编辑 / 音频与语音 · 可一键复刻的成熟 Top3 与复刻总结

> 配套文档：[`IMAGE-AND-AUDIO-EXPANSION-PLAN.md`](IMAGE-AND-AUDIO-EXPANSION-PLAN.md)、[`REFERENCE-IMAGES-AND-REPLICAS.md`](REFERENCE-IMAGES-AND-REPLICAS.md)、[`COMMERCIAL-SCENARIOS-IMAGE-AND-AUDIO.md`](COMMERCIAL-SCENARIOS-IMAGE-AND-AUDIO.md)
> 依据：2026-12-27 优云智算模型库归档（`COMPSHARE-MODEL-LIBRARY.md`）、项目内 3090 真机已验证的 `h3-replica/deploy-bundle.tar.gz`、社区成熟镜像与官方工作流模板核查。

---

## 一、筛选标准与结论总表

「成熟 + 可一键复刻完毕使用」同时满足以下 5 条才入选：

1. **权重现成**：模型库状态 `Active`，已缓存在 40T 只读共享卷 `/model`（归档中的 `/models/` 前缀为接口口径，运行时挂载为 `/model/`），零下载；
2. **链路有事实标准**：有官方 ComfyUI 工作流模板 / 官方重打包权重，或有 OpenAI 兼容的成品 API 服务端，不需要自研推理适配；
3. **依赖收敛**：单 checkpoint 或对齐 ComfyUI 标准目录，或单端口 FastAPI + 少量收敛依赖；
4. **单卡可交付**：24 GiB 内（图像）或 12~24 GiB（音频）的 3090/4090 可端到端跑通，符合平台「同一时刻 1 台 GPU、压测 < ¥1/h」红线；
5. **一键可封装**：可复用 H3 bundle 的 `install.sh + lib/01..06 + acceptance/` 骨架，部署后自动探活、自动出样、经 SSH 隧道直接调用。

### 图像生成与编辑 Top3

| 排序 | model_id | 权重仓库（Active） | 库内容量 | 定位 | 一键复刻难度 | 成熟度核心依据 |
|---:|---|---|---:|---|---|---|
| 1 | `sdxl-base` | `stabilityai/stable-diffusion-xl-base-1.0` | 71.63 GiB | 生态基座：文生图 / LoRA / ControlNet | ★☆☆☆☆ 最低 | 单 checkpoint；平台 `/model/comfyui/models/{checkpoints,loras,controlnet,vae}` 已铺 850.60 GiB 配套；工作流模板全网最全 |
| 2 | `z-image-turbo` | `Comfy-Org/z_image_turbo`（37.88 GiB）/ `Tongyi-MAI/Z-Image-Turbo`（30.64 GiB） | 37.88 GiB | 少步出图 / 中文文字渲染 | ★★☆☆☆ | Comfy-Org 官方 `image_z_image_turbo.json` + 官方重打包权重；4~9 步出图；3090 可跑 |
| 3 | `qwen-image-edit-2511` | `Qwen/Qwen-Image-Edit-2511`（53.76 GiB）；轻量档 `1038lab/Qwen-Image-Edit-2511-FP8`（19.03 GiB） | 19.03~53.76 GiB | 中文指令改图 / 局部重绘 | ★★★☆☆ | 官方 `image_qwen_image_edit_2511.json` + `docs.comfy.org` 教程；有 FP8/4bit 档位可压进 24 GiB |

### 音频与语音 Top3

| 排序 | model_id | 权重仓库（Active） | 库内容量 | 定位 | 一键复刻难度 | 成熟度核心依据 |
|---:|---|---|---:|---|---|---|
| 1 | `whisper-large-v3-turbo` | `openai/whisper-large-v3-turbo`（Sinapisai） | 1.51 GiB | 多语种 ASR / 翻译 | ★☆☆☆☆ 最低 | `speaches`（原 faster-whisper-server）OpenAI 兼容契约事实标准；`/v1/audio/transcriptions` + SSE + 词级时间戳 |
| 2 | `kokoro-82m` | `hexgrad/kokoro-82m`（Sinapisai） | 346.49 MiB | 轻量 TTS / CPU 兜底 | ★☆☆☆☆ | 与 Whisper **同属 speaches 一套 runtime**，一个包同时出 ASR + TTS；ONNX、CPU 可跑 |
| 3 | `cosyvoice3-0.5b` | `FunAudioLLM/Fun-CosyVoice3-0.5B-2512` | 8.18 GiB | 中文 TTS + 3 秒零样本音色克隆 | ★★☆☆☆ | `CosyVoice3-API` 成品服务，`MODEL_DIR` 可直接指本地 `/model`；OpenAI 兼容 + `/v1/voices/register`；FP16 仅需 4 GB 显存 |

> **为什么前三不是「最热门」而是「最成熟可一键」**：`FLUX.2-klein-9b-fp8`（8.79 GiB）和 `flux1-kontext-dev`（11.09 GiB）画质新、体积小，但官方工作流模板与节点 pin 沉淀不如 SDXL / Z-Image / Qwen-Image-Edit 稳定；`indextts-2.5`（需 5 个权重）和 `ace-step-1.5`（异步音乐任务）能力更强，但依赖链和任务契约复杂度高一档，归入 P4 扩展。前三组合刚好覆盖**生成基座 → 少步出图 → 指令编辑**和 **ASR → 兜底 TTS → 中文音色克隆**，每一环都有可直接照抄的成熟参考。

---

## 二、什么才算「一键复刻完毕使用」

以项目内已通过 3090 真机 5s 7/7 全工作流出片验收的 `minimax-h3` 为黄金基线：

```bash
# 用户侧最终只执行一条命令，不手工装环境、不下载权重、不改配置
mangosteen deploy <model_id> --gpu-model RTX3090 --watch
# 成功后统一走 http://127.0.0.1:<本地端口>/v1/... 调用，网关自动建 SSH 隧道
```

支撑这条命令的 5 个固化要素（缺一即不算一键）：

| 要素 | H3 已验证做法 | 新模型复刻要求 |
|---|---|---|
| 镜像 | `compshareImage-1t1vuerl80np`（CUDA 13.x + Python 3.12） | 直接复用同一镜像，不新增镜像依赖 |
| 载荷 | `deploy-bundle.tar.gz` 编译期 `include_bytes!` 内嵌 + 64 位 SHA256 固化，SSH stdin 上传后 `sha256sum -c` 强校验 | 每个模型族产出独立 bundle 或共用 `comfyui-common` / `audio-runtime`，同样内嵌并固化 SHA256 |
| 安装 | `install.sh` 幂等；`lib/01_preflight` → `02_dependencies`（pip-freeze）→ `03_comfy_nodes`（精确 commit）→ `04_models`（`/model` 软链 + `.done`）→ `05_services` → `06_check` | 复用 `lib/01..06` + `package.sh` + `acceptance/` 骨架，仅替换依赖清单、权重映射、工作流/服务端入口 |
| 权重 | 22 个软链指向 `/model/ModelScope/Comfy-Org/MiniMax-H3`，只读；`.done` 标记写 `{workdir}` | 探测 `/model/ModelScope|HuggingFace|Sinapisai/<repo>` → 逐文件校验 → 只读软链 → `.done`；不写 `/model` |
| 验收 | `lib/06_check.sh` 查 `/system_stats`、`/object_info` 关键节点、软链尺寸；`acceptance/run_acceptance.sh --duration 5|10|15` 全工作流出片 + ffprobe | 每个模型提供等价「启动 + 关键节点/模型 + 真实出图/出声 + 产物格式校验」一键验收 |

**一次性底座改造（做完后新增每个模型才是「一条命令」）**：
- 图像：按 `IMAGE-AND-AUDIO-EXPANSION-PLAN.md` §3，把 `ComfyUISchema` 去 H3 化，新增 `comfyui_shared` / `repo_files` 两种 provisioning，`comfyui_workflow.rs` 升级 `WORKFLOW_PACKS` 注册表，`GenerationRequest` 补 `mask` / `edit_mode`；`comfyui.rs` 按 `bundle_id` 分派，H3 原路径零回归。
- 音频：按 §4，新增 `crates/engine/src/audio_service.rs` + `descriptors.rs` 一条 + `lib.rs` 三处一行，用开放标识 `EngineId::new("audio-service")`；`audio_server.py` 统一对外暴露 OpenAI 兼容 `/v1/audio/speech`、`/v1/audio/transcriptions`、`/v1/audio/translations`、`/v1/audio/generations`；网关新增对应端点。
- 两个底座均不触碰 `core` / `orchestration` / `cli` 的执行层，符合 `docs/RULES.md` 军规边界。

---

## 三、图像生成与编辑 Top3 · 逐个复刻总结

### 3.1 `sdxl-base` —— 生态最成熟、一键风险最低的基座

| 维度 | 内容 |
|---|---|
| **成熟度依据** | SDXL 1.0 自 2023 年发布至今是开源图像生态的事实基座；ComfyUI 原生节点 `CheckpointLoaderSimple` / `KSampler` / `VAEDecode` 无需任何自定义节点；LoRA、ControlNet、IP-Adapter、VAE、超分全生态兼容；官方与社区工作流数量最多、坑最少 |
| **权重与路径** | `stabilityai/stable-diffusion-xl-base-1.0`：`Active`，71.63 GiB（全档位，含 fp16 checkpoint + refiner 等）；ModelScope 与 HuggingFace 双源均缓存。路径：`/model/ModelScope/stabilityai/stable-diffusion-xl-base-1.0`。平台内置 `/model/comfyui/models/checkpoints`（850.60 GiB）、`loras`、`controlnet`、`vae`、`upscale_models` 已就绪，可直接消费 |
| **参考蓝本** | `yanwk/comfyui-boot` 卷布局（`models/`、`custom_nodes/`、`input/`、`output/`、`user/` 分离，`--listen 0.0.0.0`，8188 只绑内网，`shm_size ≥ 8gb`）；ComfyUI 官方标准 t2i 工作流 JSON；H3 bundle 的 `lib/01..06` 骨架 |
| **一键复刻包** | `assets/sdxl-bundle.tar.gz`（轻量引导包：ComfyUI 精确 commit + 最小节点集 + pip-freeze + `install.sh`）；模板 `crates/models/src/sdxl_base.rs` 声明 `model_provisioning: comfyui_shared`、`comfyui_workflow_pack: sdxl-base`、`image_id: compshareImage-1t1vuerl80np`、`comfyui_port: 8188`；网关 `assets/workflows/sdxl-base/t2i.json` |
| **一键命令** | `mangosteen deploy sdxl-base --gpu-model RTX3080TI --watch`，随后 `POST /v1/images/generations` → `GET /v1/images/{id}/content` |
| **验收判据** | `/system_stats` 200；`/object_info` 含 `CheckpointLoaderSimple`/`KSampler`；`diffusion_models` 或 `checkpoints` 下 SDXL 软链尺寸 ≥ 98%；生成 1024×1024 PNG 且 `file`/`ffprobe` 校验通过；`provision_shared_model` 零 aria2c 进程 |
| **风险与避坑** | ① 71.63 GiB 是仓库全档位总量，模板只需单一 `sd_xl_base_1.0.safetensors`，接入前按文件清单逐项核对 `model`/`aux_files`；② 不要写 `/model` 只读卷，LoRA/输出落 `{workdir}`；③ comfyui_shared 挂载只软链必需子目录，避免把 850 GiB 全目录塞进单节点 |
| **商业化落点** | 电商批量主图、SDXL LoRA 风格化、ControlNet 构图控制；API 按张计价（公开锚点 ¥0.04~0.25/张），是 P0 电商视觉量产的成本地板 |

### 3.2 `z-image-turbo` —— 官方工作流对齐、中文海报首选

| 维度 | 内容 |
|---|---|
| **成熟度依据** | 阿里通义 6B 蒸馏少步模型，Comfy-Org 官方维护重打包权重 `Comfy-Org/z_image_turbo` 与官方工作流模板 `image_z_image_turbo.json`，文件目录/文件名/hash 已与 ComfyUI 对齐；4~9 步即可出图、中文文字渲染强；同期还有 `PAI/Z-Image-Turbo-Fun-Controlnet-Union`（2.90 GiB，Active）可扩展构图控制 |
| **权重与路径** | 首选 `Comfy-Org/z_image_turbo`：`Active`，37.88 GiB，`/model/ModelScope/Comfy-Org/z_image_turbo`；原版权重 `Tongyi-MAI/Z-Image-Turbo`（30.64 GiB，Active）`/model/ModelScope/Tongyi-MAI/Z-Image-Turbo`；备选 `nunchaku-tech/nunchaku-z-image-turbo`（18.78 GiB，Active，4-bit 加速） |
| **参考蓝本** | `Comfy-Org/workflow_templates` 的 `templates/image_z_image_turbo.json`（唯一真相源，UI 格式按 H3 bundle 已有逻辑转 `/prompt` API 格式）；`docs.comfy.org/tutorials/image/z-image` 的目录映射；`comfy-cli` 校验依赖与模型 hash |
| **一键复刻包** | `assets/z-image-bundle.tar.gz`（共用 `comfyui-common` 引导包 + 官方工作流 JSON + 模型文件名映射表）；模板 `crates/models/src/z_image_turbo.rs` 声明 `model_provisioning: repo_files`（或 `comfyui_shared`）、`comfyui_workflow_pack: z-image-turbo`、`repository: Comfy-Org/z_image_turbo`；网关 `assets/workflows/z-image-turbo/api.json` |
| **一键命令** | `mangosteen deploy z-image-turbo --gpu-model RTX3090 --watch`，随后 `POST /v1/images/generations`（`steps` 默认 9） |
| **验收判据** | 关键加载器节点（UNET/DiT、TextEncoder、VAE）在 `/object_info` 全部注册；`MODEL_SPECS` 软链尺寸校验通过；中文提示词「一张写着『新品上市』的海报」端到端出 PNG；出图耗时与显存峰值落 24 GiB 内；H3 7 工作流回归通过 |
| **风险与避坑** | ① 官方模板写死模型文件名与 hash，必须与 `/model` 中的 `Comfy-Org/z_image_turbo` 精确一致，否则加载器报缺文件；② ComfyUI 内核建议 pin 到与 `/model` 权重同期的 commit，防节点签名漂移；③ 3090(sm_86) 需关注 `comfy_kitchen` cubin 降级，沿用 H3 的 triton/eager 兜底经验 |
| **商业化落点** | 中文营销海报、电商带字主图、社媒套图；少步出图压低单张 GPU 成本，适合按「套图算力点」打包售卖 |

### 3.3 `qwen-image-edit-2511` —— 中文指令改图 / 局部重绘的高溢价能力

| 维度 | 内容 |
|---|---|
| **成熟度依据** | 通义千问图像编辑系列，Comfy-Org 官方发布 `image_qwen_image_edit_2511.json` 工作流模板与 `docs.comfy.org/tutorials/image/qwen/qwen-image-edit-2511` 教程；配套 `image_qwen_image_instantx_inpainting_controlnet.json` 局部重绘模板；模型库同时缓存 FP8（19.03 GiB）和 4bit（15.79 GiB）轻量档，24 GiB 卡可落地 |
| **权重与路径** | 主仓 `Qwen/Qwen-Image-Edit-2511`：`Active`，53.76 GiB，`/model/ModelScope/Qwen/Qwen-Image-Edit-2511`；**推荐轻量档** `1038lab/Qwen-Image-Edit-2511-FP8`（19.03 GiB，Active）、`ovedrive/Qwen-Image-Edit-2511-4bit`（15.79 GiB，Active，HF）、`lightx2v/Qwen-Image-Edit-2511-Lightning`（41.37 GiB，Active，少步加速）。依赖 TextEncoder（`qwen_2.5_vl_7b_fp8_scaled`）与 VAE（`qwen_image_vae.safetensors`），接入前核对 `/model/comfyui/models/{text_encoders,vae}` |
| **参考蓝本** | `Comfy-Org/workflow_templates` 的两个官方 JSON；`Comfy-Org/Qwen-Image-Edit_ComfyUI` 重打包权重结构；`IMAGE-AND-AUDIO-EXPANSION-PLAN.md` §3.3 的 `WORKFLOW_PACKS` + `mask`/`edit_mode` 协议 |
| **一键复刻包** | `assets/qwen-image-bundle.tar.gz`（共用 ComfyUI 引导包 + 2 条官方工作流 + `text_encoders`/`vae` 软链映射）；模板 `crates/models/src/qwen_image_edit_2511.rs` 声明 `model_provisioning: repo_files`、`comfyui_workflow_pack: qwen-image-edit`、`repository: 1038lab/Qwen-Image-Edit-2511-FP8`；`GenerationRequest` 支持 `first_frame` + `mask` + `edit_mode: edit|inpaint` |
| **一键命令** | `mangosteen deploy qwen-image-edit-2511 --gpu-model RTX3090 --watch`，随后 `POST /v1/images/generations` 带 `first_frame`（base64/文件名）、`prompt`（中文编辑指令）、可选 `mask` |
| **验收判据** | `mask` / `edit_mode` 字段经 `stage_image` 正确落到 LoadImage 节点；中文指令「把背景换成海边日落」输出分辨率与原图一致、非原图直出（像素差分校验）；`GET /v1/images/{id}/content` 返回合法 PNG；缺 `mask` 时自动走 edit 分支不报错 |
| **风险与避坑** | ① **避坑 Offline 仓库**：`Qwen/Qwen-Image-Edit`、`Qwen/Qwen-Image-Edit-2509`、`Comfy-Org/Qwen-Image-Edit_ComfyUI`（HF）均为 `Offline`，不可选用；② 53.76 GiB 全量版在 24 GiB 卡易 OOM，务必选 FP8/4bit 档；③ 多文件依赖须 `provision_shared_model` 逐文件校验，文件不齐自动回落外部下载；④ 显式 AI 生成标识与元数据隐式标识必须在网关出口统一注入 |
| **商业化落点** | 电商换背景/换模特/局部重绘、摄影精修 SaaS 的高溢价编辑档；编辑类单价可显著高于文生图，是最容易做出毛利的模型 |

> **可平替方案**：若更偏好英文/通用指令改图且追求最小体积，用 `flux1-kontext-dev`（`Comfy-Org/flux1-kontext-dev_ComfyUI`，11.09 GiB，Active，官方 `image_flux1_kontext_dev.json` 工作流）直接替换第 3 位，一键流程完全一致。

---

## 四、音频与语音 Top3 · 逐个复刻总结

### 4.1 `whisper-large-v3-turbo` —— 最成熟的 ASR 事实标准

| 维度 | 内容 |
|---|---|
| **成熟度依据** | OpenAI Whisper large-v3-turbo 经 CTranslate2 优化为 faster-whisper，`speaches`（原 `fedirz/faster-whisper-server`）已把它做成 OpenAI 兼容服务的事实标准：`/v1/audio/transcriptions`、`/v1/audio/translations`、SSE 流式、`verbose_json` + word 级时间戳、`WS /v1/audio/transcriptions` 实时转写；模型仅 1.51 GiB，12 GiB 卡富余 |
| **权重与路径** | `openai/whisper-large-v3-turbo`：`Active`，1.51 GiB，Sinapisai 源，路径 `/model/Sinapisai/openai/whisper-large-v3-turbo`；高精度备选 `openai/whisper-large-v3`（23.01 GiB，Active，同路径前缀）；中文/方言备选 `Qwen/Qwen3-ASR-1.7B`（4.38 GiB，Active，`/model/ModelScope/Qwen/Qwen3-ASR-1.7B`） |
| **参考蓝本** | `ghcr.io/speaches-ai/speaches`（CPU/CUDA 双镜像）的 API 契约与环境变量：`WHISPER__MODEL=Systran/faster-whisper-large-v3-turbo`、`WHISPER__LANGUAGE=zh`，模型缓存卷改指 `/model`；底层 `SYSTRAN/faster-whisper` + `OpenNMT/CTranslate2`（int8 / int8_float16 / fp16、VAD、词级时间戳） |
| **一键复刻包** | `assets/audio-runtime.tar.gz`（抽取 speaches Python 应用代码 + `pip-freeze.txt`，在平台镜像建 venv，非 `docker run`）；模板 `crates/models/src/whisper_large_v3_turbo.rs` 声明 `engine: audio-service`、`audio_task: asr`、`audio_port: 8001`、`repository: openai/whisper-large-v3-turbo`；`audio_server.py` 暴露 `/v1/audio/transcriptions`、`/v1/audio/translations`、`/health` |
| **一键命令** | `mangosteen deploy whisper-large-v3-turbo --gpu-model RTX3080TI --watch`；`curl -F file=@meeting.wav -F model=whisper-large-v3-turbo http://127.0.0.1:<port>/v1/audio/transcriptions`，或 OpenAI Python SDK 直接 `audio.transcriptions.create` |
| **验收判据** | `GET /health` 200；`/model` 软链命中且零 HF 下载；中文 60s 音频转写返回 `{"text": ...}`、`verbose_json` 含时间戳；`stream=true` SSE 正常；与已有 LLM 模板串通「转写 → 摘要」闭环 |
| **风险与避坑** | ① speaches 默认 `WHISPER__MODEL` 会触发 HF 下载，必须改为本地 `/model` 路径探测 + 软链；② 固定端口 8001 与 `/health` 探活，沿用 `stop_on_port`，不触碰平台 8888/8889 与 `/entrypoint.sh`；③ 服务无鉴权，仅经 `127.0.0.1:<本地端口>` SSH 隧道暴露 |
| **商业化落点** | 会议转写与智能纪要（ASR 公开锚点 ¥0.39~0.93/小时），单位 GPU 成本分～角级；平台已有 LLM 模板，天然组成「ASR + 纪要」P0 闭环 |

### 4.2 `kokoro-82m` —— 一个 runtime 顺带拿下的轻量 TTS 兜底

| 维度 | 内容 |
|---|---|
| **成熟度依据** | `hexgrad/kokoro` 82M 参数多语种 TTS，ONNX 推理、CPU 即可跑；已被 `speaches` 原生集成进 `/v1/audio/speech`（含流式），意味着**与 Whisper 共用同一套 `audio-runtime.tar.gz` 和同一套 OpenAI 兼容网关**，零额外引擎成本；346.49 MiB 是全库最小可用语音生成模型 |
| **权重与路径** | `hexgrad/kokoro-82m`：`Active`，346.49 MiB，Sinapisai 源，路径 `/model/Sinapisai/hexgrad/kokoro-82m` |
| **参考蓝本** | `speaches` 的 `/v1/audio/speech`（Kokoro / Piper ONNX，`response_format` 与 `stream` 与 OpenAI 一致）；`hexgrad/kokoro` 官方 ONNX 模型与音素表 |
| **一键复刻包** | **不新增独立 bundle**，与 `whisper-large-v3-turbo` 共享 `audio-runtime.tar.gz`；模板 `crates/models/src/kokoro_82m.rs` 声明 `engine: audio-service`、`audio_task: tts`、`audio_port: 8001`、`repository: hexgrad/kokoro-82m`；`audio_server.py` 按 `audio_task` 懒加载 Kokoro 并挂 `/v1/audio/speech` |
| **一键命令** | `mangosteen deploy kokoro-82m --gpu-model RTX3080TI --watch`；`curl http://127.0.0.1:<port>/v1/audio/speech -d '{"model":"kokoro-82m","input":"欢迎使用","voice":"af_heart","response_format":"mp3"}' -o out.mp3` |
| **验收判据** | `/health` 200；返回音频字节可被 `ffprobe` 识别为合法 mp3/wav、时长 > 0；`stream=true` 分块返回；CPU-only 节点同样跑通（兜底价值验证） |
| **风险与避坑** | ① 中文音色与表现力不如 CosyVoice3/Qwen3-TTS，定位是「低成本兜底 + 多语种旁白」，不要当主力中文配音卖；② ONNX 模型文件与 voice 列表须逐文件校验；③ 音频输出须按合规办法写入隐式元数据标识 |
| **商业化落点** | 批量旁白、告警播报、ASR 服务的同节点轻量配音兜底；以「一个 runtime 两种能力」压低整体运维与镜像体积 |

### 4.3 `cosyvoice3-0.5b` —— 中文 TTS + 3 秒音色克隆的成熟成品服务

| 维度 | 内容 |
|---|---|
| **成熟度依据** | `ghcr.io/hsiang-han/cosyvoice3-api:latest` 已是成熟成品：`POST /v1/audio/speech`（OpenAI 兼容 JSON body）、`/v1/audio/speech/clone`、`/v1/voices/register`、`GET /health`、`GET /v1/models`；`"stream": true` 返回 24 kHz PCM16；3 秒参考音频零样本克隆；FP16 仅需 4 GB+ 显存。官方 `QwenAudio/CosyVoice`（原 FunAudioLLM/CosyVoice）`runtime/python` 提供 FastAPI+gRPC、sft/zero_shot/cross_lingual/instruct 四模式与 vLLM/TRT-LLM 加速作进阶支撑 |
| **权重与路径** | `FunAudioLLM/Fun-CosyVoice3-0.5B-2512`：`Active`，8.18 GiB，路径 `/model/ModelScope/FunAudioLLM/Fun-CosyVoice3-0.5B-2512`；进阶备选 `IndexTeam/IndexTTS-2.5`（5.11 GiB，Active + 4 个依赖权重，情感/情绪向量克隆，列 P4） |
| **参考蓝本** | `CosyVoice3-API` 的 **`MODEL_DIR` 指向本地 `/model`**（关键：直接规避首次启动拉 HF）、`FP16=true`、音色注册接口；官方 `QwenAudio/CosyVoice` 的 `webui.py` 加载方式与流式分块策略 |
| **一键复刻包** | `assets/cosyvoice3-bundle.tar.gz`（抽取 CosyVoice3-API 应用代码 + 精确 pip-freeze + `install.sh` + `lib/01..06` 骨架）；模板 `crates/models/src/cosyvoice3_0_5b.rs` 声明 `engine: audio-service`、`audio_task: tts`、`audio_port: 8001`、`repository: FunAudioLLM/Fun-CosyVoice3-0.5B-2512`；`audio_server.py` 把 `MODEL_DIR` 设为 `/model/ModelScope/...` 软链目录，并提供 `/v1/voices/register` |
| **一键命令** | `mangosteen deploy cosyvoice3-0.5b --gpu-model RTX3090 --watch`；`POST /v1/audio/speech` 传 `{model, input, voice}`，或 POST `/v1/audio/speech/clone` 传 3s 参考音频注册音色，网关 `/v1/audio/speech` 统一转出 |
| **验收判据** | `/health` 200；`MODEL_DIR` 指向 `/model` 软链且无外部下载；24 kHz PCM16 流式返回、ffprobe 校验有效；`/v1/voices/register` 注册 → 指定 `voice` 合成成功；显存峰值 ≤ 8 GiB（24 GiB 卡宽裕） |
| **风险与避坑** | ① 多文件仓库须接入前用接口核对 `config.json`、tokenizer、codec、权重分片全量清单，`provision_shared_model` 逐文件校验，不齐自动回落下载；② 音色克隆须校验声纹授权，禁止未授权克隆真人；③ 输出音频须写入隐式标识并在起止加语音/节奏提示；④ 官方不发布预构建镜像，必须从 `CosyVoice3-API` 抽应用代码打 bundle，不能指望平台 `docker run` |
| **商业化落点** | 中文内容配音（公开锚点 TTS ¥1.5~2.8/万字符、豆包级配音约 ¥0.035/分钟）、数字人音色克隆（¥1000/音色级别的高溢价点）、实时语音 Agent 的低延迟 TTS |

---

## 五、6 个模型的一键复刻共性清单

| 检查项 | 图像 3 个 | 音频 3 个 | 落地文件 |
|---|---|---|---|
| 声明式模板 | `sdxl_base.rs`、`z_image_turbo.rs`、`qwen_image_edit_2511.rs` | `whisper_large_v3_turbo.rs`、`kokoro_82m.rs`、`cosyvoice3_0_5b.rs` | `crates/models/src/`（`build.rs` 自动发现） |
| 内嵌载荷 | `sdxl-bundle.tar.gz` / `z-image-bundle.tar.gz` / `qwen-image-bundle.tar.gz`（或共用 `comfyui-common.tar.gz`） | `audio-runtime.tar.gz` + `cosyvoice3-bundle.tar.gz` | `crates/engine/assets/`，`include_bytes!` + SHA256 固化 |
| 工作流 / API | `WORKFLOW_PACKS` 三条 pack，UI JSON → `/prompt` API 格式 | `audio_server.py` 按 `audio_task` 暴露 OpenAI 兼容路径 | `crates/gateway/src/media/` |
| 权重复用 | `/model` 只读软链 + `.done`，零下载 | `/model` 只读软链 + `.done`，`MODEL_DIR`/`WHISPER__MODEL` 改指本地 | `provision_shared_model` + `lib/04_models.sh` |
| 端口与探活 | 8188 + `/system_stats` | 8001 + `/health` | `EngineCapabilities.fixed_port` + `stop_on_port` |
| 一键验收 | `lib/06_check.sh` + `acceptance/` 出 PNG + `file`/`ffprobe` | `/health` + 转写/合成真实样例 + `ffprobe` | bundle `acceptance/` |
| 合规出口 | 显式提示 + 元数据隐式标识 + 去标识日志 ≥6 个月 | 起止语音/节奏提示 + 元数据隐式标识 + 声纹授权 | 网关 `/v1/images/*`、`/v1/audio/*` 统一标识中间件 |

**每轮代码门禁（`docs/COMMANDS.md`）**：`cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace --no-fail-fast`、`cargo test -p mangosteen-cli --test layering -- --nocapture`；真机同一时刻仅 1 台 GPU 且压测 < ¥1/h。

---

## 六、推荐落地顺序与「次成熟」备选

| 顺序 | 模型 | 前置底座 | 一键产出 | 备注 |
|---|---|---|---|---|
| 第 1 批 | `sdxl-base` + `whisper-large-v3-turbo` + `kokoro-82m` | ComfyUI 通用化 + `audio-service` 插件（一次性） | 3 条 `deploy` 命令即可用 | 最低风险，同时打通图像 ASR/TTS 三条平台链路，快速验证一键闭环 |
| 第 2 批 | `z-image-turbo` + `cosyvoice3-0.5b` | 复用第 1 批底座，仅加模板 + 工作流/bundle | 2 条命令 | 补中文海报与中文配音/克隆，切入商业化主战场 |
| 第 3 批 | `qwen-image-edit-2511` | 补 `mask` / `edit_mode` 协议 | 1 条命令 | 打开高溢价编辑与电商换景 |
| P4 备选 | `flux1-kontext-dev`、`flux2-klein-9b-fp8`、`indextts-2.5`、`ace-step-1.5` | 情感克隆多权重校验、异步音乐 `job_store` | 后续扩展 | 成熟但依赖链或任务契约复杂度更高，不进首批一键包 |

> 关键边界：**当前仓库尚未内置以上 6 个模板与 bundle**。所谓「一键复刻完毕使用」，指的是按本文 §二 完成一次性的 ComfyUI 通用化与 `audio-service` 底座改造、并把对应 bundle/模板固化入库之后，用户侧对每个模型只需一条 `mangosteen deploy <model_id> --watch` 即可获得可用 API，与现有 `minimax-h3` 的一键体验完全一致。
