# 图像与音频能力扩展 · 成熟镜像与参考复刻清单

> 配套方案：[`IMAGE-AND-AUDIO-EXPANSION-PLAN.md`](IMAGE-AND-AUDIO-EXPANSION-PLAN.md)
> 核查日期：2026-12-27。清单区分「平台可直接使用的镜像」「社区可直接跑的成品 API 镜像」「需要抽取代码复刻的开源参考实现」三类。

---

## 一、结论先行：三层复刻策略

| 层级 | 来源 | 复刻方式 | 适用 |
|---|---|---|---|
| **L0 平台内已验证样板** | `compshareImage-1t1vuerl80np` + `h3-replica/deploy-bundle.tar.gz` | 照搬工程范式（pin commit、bundle + SHA256、幂等 `install.sh`、8188 生命周期、`/model` 软链），换工作流与权重 | 图像生成/编辑（ComfyUI 路线） |
| **L1 社区成品 API 镜像** | `ghcr.io/speaches-ai/speaches`、`ghcr.io/hsiang-han/cosyvoice3-api`、`visoar/ace-step-1.5` | 直接对齐其 OpenAI 兼容契约与环境变量；在平台无 Docker 时抽取应用代码与 `pip-freeze` 打包成 bundle | ASR / TTS / 音乐服务 |
| **L2 官方工程化参考** | `Comfy-Org/workflow_templates`、`comfy-cli`、`QwenAudio/CosyVoice`、`cnb-Prime/IndexTTS-2.5` | 只借「工作流 JSON、依赖分层、健康检查与任务接口」设计，不整体照搬 | 新增模板与 API 契约 |

**最关键的一条经验来自 H3 复刻**：旧方案「效果差」不是代码写得不对，而是把 ComfyUI 当成「git clone + pip + 自造工作流」的普通引擎；真正跑通靠的是 **精确 commit + 18 个插件精确 commit + 394 包 pip-freeze + 作者原版工作流 JSON + 权威权重集**。通用图像模型扩展必须沿用这条方法论，否则会重蹈覆辙。

---

## 二、L0 · 项目内已验证的黄金样板（优先复用）

### 2.1 平台镜像清单（来自本仓库代码）

| 镜像 ID | 用途 | 代码位置 |
|---|---|---|
| `compshareImage-1t1vuerl80np` | MiniMax-H3 ComfyUI 专属镜像（源镜像实地核查基线） | `crates/models/src/minimax_h3.rs` |
| `compshareImage-1t4y5aeosple` | vLLM 专属镜像（预装 torch / vllm） | `crates/core/src/engine_catalog.rs:265` |
| `compshareImage-1t4xyz67cfmh` | 平台默认镜像，CUDA 13.2 | `crates/core/src/config.rs:1299` |
| `compshareImage-1k99rzcvdg6j` | P40 / V100S 旧卡回退镜像 | `crates/core/src/config.rs:1298` |

### 2.2 H3 源镜像（`compshareImage-1t1vuerl80np`）实测底座

见 `docs/MINIMAX-H3-REPLICA-TECHNICAL-ARCHIVE.md`，一手 SSH 核查数据：

- OS Ubuntu 22.04.5；Python 为 Miniconda `py312`（3.12.11），系统 python3 为 3.10 且无 torch；
- `torch==2.9.1+cu130`、`triton==3.5.1`、cuDNN 9.13.0、CUDA 13.0；
- ComfyUI 精确 commit `d88d77de`（`v0.47.0-30-gd88d77de7`），前端 `1.61.13`，模板包 `0.11.126`；
- 18 个 custom_nodes 精确 commit（`ComfyUI-Manager`、`Crystools`、`DD-Translation` 等，无 KJNodes）；
- 加速内核 `comfy_kitchen==0.2.42` + `comfy-aimdo==0.6.0`（DynamicVRAM + RAM pressure cache），这是 24G 卡装载 34GB DiT 的关键；
- 22 个模型文件软链到 `/model/ModelScope/Comfy-Org/MiniMax-H3`（40T UPFS 只读共享卷），镜像实体仅约 16GB LoRA/放大模型；
- 7 个作者工作流（2519 注册节点）位于 `user/default/workflows/`；端口 8188（ComfyUI）、8888（JupyterLab）、8889（FileBrowser）。

### 2.3 `deploy-bundle.tar.gz`（6.0 MB / 39 文件，SHA256 固化）

位置：`crates/engine/assets/h3-replica/deploy-bundle.tar.gz`，由 `crates/engine/src/comfyui_bundle.rs` 编译期 `include_bytes!` 内嵌，SSH stdin 上传后强校验再解包执行。可直接照抄的工程骨架：

```
install.sh                     幂等安装入口
package.sh                     打包并固化 SHA256
lib/01_preflight.sh            环境/显存/磁盘预检
lib/02_dependencies.sh         miniconda + pip-freeze 安装
lib/03_comfy_nodes.sh          按精确 commit 安装 custom_nodes
lib/04_models.sh               /model 共享卷探测 + 软链 + .done 标记
lib/05_services.sh             启动/自启接管
lib/06_check.sh                安装后自检
lib/config.sh                  远端探测 MODELS_ROOT（不硬编码路径）
acceptance/run_acceptance.sh   5/10/15s 全工作流出片 + ffprobe 校验
assets/pip-freeze.txt          394 个包精确版本
assets/workflows/*.json        7 个作者工作流
assets/comfy.settings.json     前端配置
assets/reference-scripts/      平台 entrypoint / qi_dong / guan_bi 原文
```

**复刻要点**：新增图像模型时，不建议复制整份 H3 bundle（它绑定专属镜像与 H3 插件），而是复制 `lib/01..06` + `package.sh` + `acceptance/` 的骨架，换一份 `pip-freeze.txt` 与工作流 JSON，形成 `flux-bundle` / `qwen-image-bundle`。ComfyUI 内核建议仍 pin 到与 `/model` 中 Comfy-Org 权重匹配的 commit，避免节点签名漂移。

---

## 三、L1 · 图像生成与编辑：可复刻的成熟镜像与工作流

> 官方口径：`docs.comfy.org/zh/development/deploy/self-hosting` 明确说明 **ComfyUI 不提供官方 Docker 镜像**，社区镜像非官方维护；官方提供的是 `comfy-cli` 的 Build/Deploy 工程化链路。

### 3.1 社区 ComfyUI 镜像（运行环境参考）

| 项目 / 镜像 | 说明 | 复刻什么 |
|---|---|---|
| `yanwk/comfyui-boot` | Docker Hub 上最活跃的 ComfyUI 镜像之一，维护到 2026-12；`cu130-slim-v2` / `cu132-slim` / `cu134-megapak-pt216` 等 tag，CUDA 13.x + Python 3.13，含 ComfyUI-Manager；`megapak` 预装大量常用节点 | **卷布局与启动参数**：`models/`、`custom_nodes/`、`input/`、`output/`、`user/` 分离挂载，`CLI_ARGS=--listen 0.0.0.0`，8188 只绑内网；`shm_size >= 8gb`；CUDA 13 与 torch 2.9+/2.11+ 的匹配矩阵 |
| `comfyanonymous/ComfyUI`（源码） + `Comfy-Org/ComfyUI-Manager` | 内核与插件管理事实标准 | 精确 commit pin；节点安装脚本参考 |
| `universonic/stable-diffusion-webui`、`lllyasviel/stable-diffusion-webui-forge` | SDXL 时代成熟 WebUI/API（7860） | 若需要 A1111 生态 LoRA/ControlNet 兼容，可作备选引擎，非首选 |
| `vllm/vllm-openai` | 官方 vLLM 镜像（8000） | 已由平台镜像 `compshareImage-1t4y5aeosple` 覆盖，仅作 API 契约对照 |

### 3.2 官方工作流与打包范式（优先级最高）

| 项目 | 地址 / 关键文件 | 复刻什么 |
|---|---|---|
| `Comfy-Org/workflow_templates` | `github.com/Comfy-Org/workflow_templates`，`templates/image_z_image_turbo.json`、`templates/image_qwen_image_edit*.json`、`templates/image_qwen_image_instantx_inpainting_controlnet.json` | **直接作为 `WORKFLOW_PACKS` 的 JSON 来源**；模板内已写死模型文件名、LoadImage 输入名、model hash，照抄可避免「加载器找不到模型」；注意模板是 UI 格式，提交 `/prompt` 需转 API 格式（H3 bundle 已有转换逻辑可复用） |
| `docs.comfy.org/tutorials/image/qwen/qwen-image-edit-2511` 等 | 官方教程给出每个模型的扩散模型 / text_encoder / VAE / Lightning LoRA 的精确目录与文件名 | 构造 `comfyui_shared` 软链映射表（`diffusion_models/`、`text_encoders/`、`vae/`、`loras/`、`controlnet/`、`upscale_models/`） |
| `Comfy-Org/z_image_turbo`、`Comfy-Org/Qwen-Image-Edit_ComfyUI`、`Comfy-Org/flux1-kontext-dev_ComfyUI` | HuggingFace / ModelScope 上的 ComfyUI 重打包权重 | 与 `/model` 共享卷中的 Active 仓库一一对应，权重路径和文件名已对齐官方工作流 |
| `comfy-cli`（`pip install -U comfy-cli`） | `comfy build init --name ... --models-dir ... --custom-nodes-dir ...` → `comfy build push` → `comfy build release create --target linux/nvidia` → `comfy deploy run --workflow workflow_api.json` | **官方版「H3 bundle」范式**：把自定义节点 + 模型 + pin 依赖打包成可发布 Build，并用 `workflow_api.json` 驱动。可用它先在本地生成/校验工作流与依赖清单，再转成平台 bundle |
| Comfy SDK + API Proxy | `docs.comfy.org/zh/development/deploy/self-hosting` 的下一步 | 网关 `/v1/images/generations` 与 ComfyUI `/prompt` 之间的协议转换参考；对应 `crates/gateway/src/media/providers/comfyui.rs` |

### 3.3 复刻时的目录约定（ComfyUI 标准，与 `/model/comfyui/models` 一致）

```
models/
├── diffusion_models/   FLUX.2-klein、Z-Image-Turbo、Qwen-Image-Edit 主权重
├── checkpoints/        SDXL 一体化 checkpoint
├── text_encoders/      t5xxl_fp8、clip_l、qwen_2.5_vl_7b_fp8_scaled
├── vae/                ae.safetensors、qwen_image_vae.safetensors
├── loras/              Lightning 4steps、风格 LoRA
├── controlnet/         InstantX Inpainting ControlNet 等
└── upscale_models/     ESRGAN / SeedVR2
```

---

## 四、L1/L2 · 音频与语音：可直接对齐的成熟服务端

这一层的最佳参考是「OpenAI 兼容 + 环境变量驱动 + 单端口 FastAPI」的speaches 系服务，与方案里的 `audio-service` 引擎插件、`/v1/audio/*` 网关端点几乎一一对应。

### 4.1 ASR + 轻量 TTS 一体：`speaches`（原 `fedirz/faster-whisper-server`）

- 镜像：`ghcr.io/speaches-ai/speaches:latest`（CPU / CUDA 双版本），仓库 `github.com/speaches-ai/speaches`；
- 能力：
  - `POST /v1/audio/transcriptions`（multipart `file`，支持 `stream=true` SSE 与 `verbose_json`、word 级时间戳）
  - `POST /v1/audio/translations`
  - `POST /v1/audio/speech`（Kokoro / Piper ONNX，含流式）
  - `WS /v1/audio/transcriptions`（16kHz 单声道 s16le 实时转写，LocalAgreement2）
  - `POST /v1/models/<model>` 按需拉起/卸载模型
- 关键配置：`WHISPER__MODEL=Systran/faster-whisper-large-v3-turbo`、`WHISPER__LANGUAGE=zh`、模型缓存卷挂 `/root/.cache/huggingface`；
- **复刻价值**：一套服务同时覆盖方案里的 `whisper-large-v3-turbo` ASR 与 `kokoro-82m` TTS，OpenAI SDK 只改 `base_url` 即可用；是最适合做 `audio-service` 第一个落地的参考实现。

### 4.2 中文 TTS + 音色克隆：`CosyVoice3-API`

- 镜像：`ghcr.io/hsiang-han/cosyvoice3-api:latest`，仓库 `github.com/hsiang-han/CosyVoice3-API`；
- 能力：`POST /v1/audio/speech`（JSON body，OpenAI 兼容）、`POST /v1/audio/speech/clone`、`POST /v1/voices/register`、`GET /health`、`GET /v1/models`；`"stream": true` 返回 24kHz PCM16；3 秒参考音频零样本克隆；4GB+ 显存（FP16）；
- 关键配置：`MODEL_DIR=FunAudioLLM/Fun-CosyVoice3-0.5B-2512` 可改为**本地路径**，直接指向 `/model` 共享卷，实现零下载；`FP16=true`；
- **复刻价值**：OpenAI 兼容 `/v1/audio/speech` 的最小可用参考，音色注册接口可原样映射到网关。

### 4.3 官方多变体 TTS：`QwenAudio/CosyVoice`

- 仓库：`github.com/QwenAudio/CosyVoice`（原 FunAudioLLM/CosyVoice，已迁至 QwenAudio）；
- `runtime/python/Dockerfile` 自构建镜像，内置 FastAPI（`:50000`）与 gRPC 服务，支持 `sft / zero_shot / cross_lingual / instruct` 四种模式；
- 另提供 vLLM 加速（CosyVoice 2/3，vLLM 0.11.x）与 `runtime/triton_trtllm` TensorRT-LLM 运行时（CosyVoice 2 LLM 约 4× 提速）；
- `webui.py` 可直接加载 `FunAudioLLM/Fun-CosyVoice3-0.5B-2512`，与 `/model` 中 Active 仓库一致；
- **复刻价值**：需要 instruct 控制或 TensorRT 加速时的进阶参考；注意官方不发布预构建镜像，需自构建。

### 4.4 情感/音色克隆 TTS：`IndexTTS-2.5` Docker API

- 仓库：`cnb.cool/cnb-Prime/IndexTTS-2.5`（`docker-api/deploy` 目录）；
- 接口：`GET /healthz`、`GET /v1/voices`、`POST /v1/tts`、`POST /v1/tts/stream`、`POST /v1/audio/speech`（OpenAI 兼容别名，把 `speed` 换算为 `duration_factor = 1/speed`）；
- 依赖权重清单（可逐项映射到 `/model`）：`IndexTeam/IndexTTS-2.5`（5.2 GiB）、`facebook/w2v-bert-2.0`（4.4 GiB）、`amphion/MaskGCT`（169 MiB）、`funasr/campplus`（27 MiB）、`nvidia/bigvgan_v2_22khz_80band_256x`（429 MiB）；
- **复刻价值**：三层 Dockerfile 依赖缓存分层（`base-deps` → `app-deps` → `runtime`，改业务代码秒级重建）、`entrypoint.sh` 启动前校验权重、RTF 0.168 基线；`USE_QWEN_EMO=1` 情绪文本控制是差异化能力。

### 4.5 音乐生成：`ACE-Step 1.5`

- 官方：`github.com/ace-step/ACE-Step-1.5`（本地推理服务 `uv run acestep-openrouter --host 0.0.0.0 --port 8002`）；ComfyUI 节点 `github.com/ace-step/ACE-Step-ComfyUI`（`workflows/text2music.json`）；
- 成品 Docker：`github.com/visoar/ace-step-1.5`（约 15GB 预烘焙镜像，CUDA 12.8）；
  - 接口：`GET /health`、`GET /v1/models`、`POST /release_task`、`POST /query_result`、`POST /format_input`、`GET /v1/audio`；
  - 环境变量：`ACESTEP_CONFIG_PATH`、`ACESTEP_LM_MODEL_PATH`、`ACESTEP_OUTPUT_DIR`、`ACESTEP_LM_BACKEND=pt|vllm`；
- **复刻价值**：`/release_task` + `/query_result` 异步任务契约，与 Mangosteen `job_store` + `/v1/audio/generations` 完全同构；自带 VRAM guard、自适应 VAE decode、INT8 量化，适合 12~24GiB 卡。

### 4.6 其他值得留意的参考

| 项目 | 定位 | 备注 |
|---|---|---|
| `SYSTRAN/faster-whisper` + `OpenNMT/CTranslate2` | ASR 推理底层 | speaches 的引擎，支持 int8 / int8_float16 / fp16、VAD、词级时间戳 |
| `ggml-org/whisper.cpp` | C/C++ Whisper 服务（含 `server` HTTP） | CPU / 低显存兜底，模型走 GGUF |
| `hexgrad/kokoro` | 82M 轻量多语种 TTS | 已在 speaches 中以 ONNX 集成，346 MiB |
| `modelscope/FunASR` | 中文工业级 ASR / VAD / 标点 | 适合后续补中文高精度 ASR |
| `BentoML` / `Ray Serve` / `NVIDIA Triton` | 通用模型服务化框架 | 仅作工程范式参考，不建议引入 Mangosteen 依赖 |

---

## 五、参考项目 → Mangosteen 落点对照表

| 参考对象 | 复刻内容 | Mangosteen 落点 | 预计改动 |
|---|---|---|---|
| `compshareImage-1t1vuerl80np` + `deploy-bundle.tar.gz` | pin commit、SHA256 内嵌、幂等 `install.sh`、8188 `stop_on_port`、平台自启接管、`/model` 软链 | `crates/engine/src/comfyui.rs`、`comfyui_bundle.rs`、`assets/<family>-bundle.tar.gz` | 骨架复用；新增 bundle 资产 |
| `yanwk/comfyui-boot` | 卷布局、CUDA 13 / torch 匹配、8188 内网绑定、shm 8G | `comfyui_shared` provisioning 与 `extra_args` | 低 |
| `Comfy-Org/workflow_templates` + `docs.comfy.org` 教程 | 官方 API 工作流 JSON、模型文件名与目录映射 | `crates/gateway/src/media/assets/workflows/` + `comfyui_workflow.rs` `WORKFLOW_PACKS` | 中（主工作量） |
| `comfy-cli` / Comfy SDK + API Proxy | Build 清单与 `/prompt` 调用契约 | `crates/models/src/<model_id>.rs`、`media/providers/comfyui.rs` | 低 |
| `speaches` | OpenAI `/v1/audio/transcriptions` / `translations` / `speech` + WS；环境变量配置 | `crates/engine/src/audio_service.rs`、`descriptors.rs`、`lib.rs`；`crates/gateway/src/http/handlers/media.rs` | 中（首个音频服务） |
| `CosyVoice3-API` | `MODEL_DIR` 指向本地 `/model`、`/v1/voices/register`、流式 PCM16 | `audio-service` 的 TTS 模板 + 网关 `/v1/audio/speech` | 低～中 |
| `QwenAudio/CosyVoice` | FastAPI/gRPC 双服务、instruct 模式、vLLM/TRT-LLM 加速 | 第二级 TTS 模板（CosyVoice3） | 中 |
| `IndexTTS-2.5` docker-api | 三层依赖缓存、`/healthz`、OpenAI 别名、多依赖权重校验 | bundle 分层脚本 + 音色克隆模板 | 中 |
| `ACE-Step 1.5` Docker | `/release_task` + `/query_result` 异步任务契约、VRAM guard | `/v1/audio/generations` + `job_store` | 中（P4） |

---

## 六、平台适配避坑清单（照搬镜像前必看）

1. **平台节点不保证有 Docker daemon**：H3 采用 `tar.gz` 经 SSH stdin 上传 + `install.sh` 的方案，而不是 `docker run`。speaches / CosyVoice3-API / ACE-Step 的 Docker 镜像，复刻时应**抽取其 Python 应用代码 + `pip-freeze.txt` 打进 bundle**（或在平台镜像上建 venv），把镜像当「配方」而非直接运行的容器。
2. **必须替换模型下载逻辑**：社区镜像默认首次启动从 HuggingFace 下载权重；平台必须改为探测 `/model/ModelScope|HuggingFace|Sinapisai` 只读共享卷 → 软链到引擎 `models/` → `.done` 标记，复用 `provision_shared_model`，避免重复占用系统盘。
3. **端口与探活**：ComfyUI 固定 8188、`health_path: /system_stats`（`EngineCapabilities.fixed_port = Some(8188)`）；`audio-service` 建议 8000 + `/health`，沿用 `stop_on_port`；不要触碰平台 8888/8889 与 `/entrypoint.sh`（H3 通过 `PRESERVE_PLATFORM_SERVICES=1` 保留）。
4. **安全**：ComfyUI 与多数音频服务无鉴权，只经 `127.0.0.1:<本地端口>` SSH 隧道暴露；H3 bundle 已做 `StringFormat` RCE 加固，通用 bundle 需带上。
5. **版本 pin**：ComfyUI 内核与插件必须精确 commit，Python 依赖用 `pip-freeze.txt` 固定，CUDA/torch 与平台镜像（`compshareImage-1t4xyz67cfmh` = CUDA 13.2）对齐；3090（sm_86）需关注 `comfy_kitchen` CUDA cubin 缺 sm_86 的降级处理（H3 已有 triton/eager 兜底经验）。
6. **军规边界**：`core` / `orchestration` / `cli` 不改；ComfyUI 知识封闭在 `crates/engine` + `crates/gateway/src/media`；新音频引擎只改 `crates/engine/src/audio_service.rs` + `descriptors.rs` + `lib.rs` 三处，使用开放标识 `EngineId::new("audio-service")`。

---

## 七、建议复刻顺序

1. **P1 图像生成**：抄 `yanwk/comfyui-boot` 卷布局 + `Comfy-Org/workflow_templates` 的 `image_z_image_turbo.json` / FLUX.2-klein 工作流 + H3 bundle 的 `lib/01..06` 骨架，出 `flux2-klein-4b-fp8`、`flux2-klein-9b-fp8`、`z-image-turbo` 三个模板，回归 H3 7 工作流。
2. **P2 图像编辑**：抄 `image_qwen_image_edit_2511.json` 与 `image_qwen_image_instantx_inpainting_controlnet.json`，给 `GenerationRequest` 补 `mask` / `edit_mode`。
3. **P3 音频语音**：以 `speaches` 为 API 契约蓝本实现 `audio-service` + `/v1/audio/*`，先落 `whisper-large-v3-turbo` ASR；再抄 `CosyVoice3-API` 的 `MODEL_DIR` 做法落 `qwen3-tts-12hz-0.6b-customvoice` 与 `kokoro-82m`。
4. **P4 进阶音频**：`CosyVoice` instruct / `IndexTTS-2.5` 情绪克隆 / `ACE-Step 1.5` 异步音乐 job。

每阶段按 `COMMANDS.md` 过 `cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace --no-fail-fast` 与 `layering` 架构守护测试；真机遵循「同一时刻 1 台 GPU、压测 < ¥1/h」红线。
