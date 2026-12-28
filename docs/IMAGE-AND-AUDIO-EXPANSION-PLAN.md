# 图像生成与编辑、音频与语音能力扩展方案

> 目标：在遵守 `docs/RULES.md` 全部 11 条军规、且不影响当初现有 9 个内置模型与 MiniMax-H3 7 工作流的前提下，把 Mangosteen 从「对话推理 + 单点视频复刻」扩展为覆盖图像生成/编辑与音频/语音的完整平台。
> **落地现状（2026-12-28）**：方案第 1/2 批已按此架构合入 `main`，`sdxl-base` / `z-image-turbo` / `qwen-image-edit-2511` 与 `kokoro-82m` / `whisper-large-v3-turbo` / `cosyvoice3-0.5b` 全部真机验收通过；当前共 15 个内置模板、5 个引擎插件（含 `audio-service`）、7 条完全独立的部署路径，细节见 [`scripts/one-click-media/README.md`](../scripts/one-click-media/README.md)。下文保留方案撰写时的现状与推荐清单作为历史基线。
> 依据：2026-12-27 优云智算模型库全量归档（`docs/COMPSHARE-MODEL-LIBRARY.md`，732 仓库 / 708 Active / 24 Offline）与当前源码（`crates/models`、`crates/engine`、`crates/gateway`、`crates/orchestration`）。

---

## 一、现状与差距

| 能力层次 | 已具备 | 缺口（阻塞点） |
|---|---|---|
| 平台媒体协议 | `/v1/videos/generations`、`/v1/images/generations`、`GET /v1/{videos,images}/{id}[/content]`；`MediaProvider` trait；`media::job_store` 不透明 job_id | `Modality` 仅 `Image` / `Video`，无音频端点；`GenerationRequest` 无 `mask` / `edit_mode` |
| 图像 provider | `crates/gateway/src/media/providers/comfyui.rs` 声明了 `Modality::Image`，但 `submit` 里 `let _ = modality;` 直接复用 H3 视频链路 | `comfyui_workflow.rs` 只有 7 条 `h3_*.json`，全部是视频/音视频工作流；无文生图、图生图、局部重绘工作流 |
| ComfyUI 引擎 | `crates/engine/src/comfyui.rs` 可上传/启动/停止/探活 | 强绑定 `H3_REPLICA_BUNDLE`（`comfyui_bundle.rs`）；`download_model` 固定调 `run_install`，`start` 固定执行 `h3_launcher.py`；无法挂载通用 `/model/comfyui/models` 权重 |
| 模型模板 | `ComfyUISchema` 已按 `engine: comfyui` 自动选路 | `engine_managed` 时硬编码占位名 `"h3-replica-bundle"`，`h3_duration` / `h3_accept` 为 H3 专属参数；无法声明图像或音频模板 |
| 音频服务 | 无 | 无 ASR / TTS / 音乐生成引擎，无 `/v1/audio/*` 端点 |
| 共享权重卷 | `provision_shared_model` 对全引擎通用；`shared_model_candidates` 自动覆盖 `/model/ModelScope|HuggingFace|Sinapisai/<repo>` | 仅对声明了 `repository` + `model` 的模板生效；ComfyUI 平台内置目录 `/model/comfyui/models/checkpoints`（850.60 GiB）、`diffusion_models`（2.78 TiB）、`loras`、`controlnet`、`vae`、`asr`、`mmaudio` 尚未被任何模板消费 |

**三条关键结论**

1. 图像能力的基础设施已完成约 70%：协议、路由、job_store、provider 抽象、ComfyUI 引擎壳、专属镜像 `compshareImage-1t1vuerl80np`（CUDA 13.2 + PyTorch 2.13.0 + Python 3.12）都在，缺的是「通用工作流注册表 + 去 H3 化的引擎启动 + 图像模板」。
2. 模型库里图像 109 个 Active、音频 31 个 Active，且大量已按 ComfyUI 标准目录铺在 `/model/comfyui/models/`，可以零下载复用；不需要重新引 weights 下载链路。
3. 音频不应塞进 ComfyUI。Whisper / Qwen3-TTS / CosyVoice / Kokoro 需要常驻 Python 服务提供 OpenAI 兼容的流式接口，应新增独立引擎插件，按军规二「新增引擎标准动作」落地，core / gateway / orchestration / cli 零散弹修改。

---

## 二、总体架构与军规边界

```text
                       ┌───────────────────────────────────────────┐
                        │  mangosteen-gateway（唯一 HTTP 收口）     │
  POST /v1/images/* ───▶│  handlers/media.rs（后端无关）           │
  POST /v1/videos/* ───▶│    └─ MediaProvider::submit(ctx, modality)│
  POST /v1/audio/*  ───▶│         ├─ comfyui     → 图像 / 视频      │
                        │         └─ audio-service → ASR / TTS / 音乐│
                        │  media::job_store（不透明 job_id）        │
                        └──────────────┬────────────────────────────┘
                                       │ descriptor.media_provider
                        ┌──────────────▼────────────────────────────┐
                        │  mangosteen-engine（插件注册表）           │
                        │   ├─ comfyui        （通用化，保留 H3）     │
                        │   └─ audio-service  （新增）               │
                        └──────────────┬────────────────────────────┘
                                       │ /model 共享卷探测
                        ┌──────────────▼────────────────────────────┐
                        │  mangosteen-models（声明式模板）            │
                        │   src/<model_id>.rs → build.rs 自动发现     │
                        └───────────────────────────────────────────┘
```

**零改动范围（军规一/二/十二）**：`crates/core` 的 `InferenceEngine`/`EngineId`（开放标识，用 `EngineId::new("audio-service")`）、`EngineDescriptor` 结构；`crates/orchestration` 部署/下载/健康检查主链路；`crates/gateway/src/http/router.rs` 之外无引擎名分支；`crates/cli` 不新增执行层依赖。

**允许的预期扩展点**：
- `mangosteen-models`：新增 `src/<model_id>.rs`，扩展 `ComfyUISchema` 通用字段；
- `mangosteen-engine`：新增 `audio_service.rs` + `descriptors.rs` 一条 + `lib.rs` 三处一行；通用化 `comfyui.rs` / `comfyui_bundle.rs`；
- `mangosteen-gateway`：`media/comfyui_workflow.rs` 升级为多模型工作流注册表；新增 `media/providers/audio_service.rs` 与 `/v1/audio/*` 平台 handler；
- `mangosteen-core::media::model`：`Modality` 增加 `Audio`、`GenerationRequest` 增加 `mask` / `edit_mode`（通用协议字段，非后端特化）。

---

## 三、图像生成与编辑方案

### 3.1 模型模板契约（`crates/models/src/model_schema.rs`）

把 `ComfyUISchema::parse` 从 H3 硬编码改为通用字段：

| 模板字段 | 语义 | 兼容 H3 |
|---|---|---|
| `engine: comfyui` | 选 `ComfyUISchema`（已有） | 不变 |
| `model_provisioning: engine_managed` | 引擎自管权重；占位名由 `bundle_id` 决定，不再固定 `"h3-replica-bundle"` | `bundle_id` 缺省 = `h3-replica-bundle` |
| `model_provisioning: comfyui_shared` | 直接把 `/model/comfyui/models` 只读挂到 ComfyUI `models` 目录（主推，零下载） | 新增 |
| `model_provisioning: repo_files` | 声明 `repository` + `model` + `aux_files`，走通用 `provision_shared_model` 逐文件校验后 `/model` 直读 | 新增 |
| `comfyui_workflow_pack` | 指向网关工作流包 ID（如 `flux2-klein`、`z-image-turbo`、`qwen-image-edit`） | 缺省 `minimax-h3` |
| `comfyui_port` / `comfyui_listen` | 已有 | 不变 |
| `h3_duration` / `h3_accept` | 保留为 `accept_duration` / `accept_enabled` 的兼容别名 | 不变 |

新增 `AudioServiceSchema`（`engine: audio-service`），解析 `audio_task: asr | tts | music`、`audio_port`、`voice_defaults`、`repository`、`model`、`aux_files`、`resource_*`。

**模板样例 A：低门槛文生图（FLUX.2-klein-9b-fp8，可跑 24 GiB 卡）**

```rust
// crates/models/src/flux2_klein_9b_fp8.rs
pub const MODEL_ID: &str = "flux2-klein-9b-fp8";
pub const SLOT: &str = "default";
pub const DISPLAY: &str = "FLUX.2 Klein 9B FP8 ComfyUI (文生图/图生图)";
pub const TEMPLATE: &str = r#"template: default
model_id: flux2-klein-9b-fp8
engine: comfyui
alias: flux2-klein-9b-fp8
image_id: compshareImage-1t1vuerl80np
comfyui_port: 8188
comfyui_listen: 0.0.0.0
model_provisioning: comfyui_shared
comfyui_workflow_pack: flux2-klein
repository: black-forest-labs/FLUX.2-klein-9b-fp8
model: flux2-klein-9b-fp8.safetensors
resource_vram_bytes: 25769803776
resource_memory_bytes: 34359738368
resource_disk_bytes: 10737418240
"#;
pub const HASHES: &[(&str, &str)] = &[];
```

**模板样例 B：指令图像编辑（Qwen-Image-Edit-2511）**

```rust
// crates/models/src/qwen_image_edit_2511.rs
pub const MODEL_ID: &str = "qwen-image-edit-2511";
pub const SLOT: &str = "default";
pub const DISPLAY: &str = "Qwen-Image-Edit-2511 ComfyUI (指令改图/局部重绘)";
pub const TEMPLATE: &str = r#"template: default
model_id: qwen-image-edit-2511
engine: comfyui
alias: qwen-image-edit-2511
image_id: compshareImage-1t1vuerl80np
comfyui_port: 8188
comfyui_listen: 0.0.0.0
model_provisioning: repo_files
comfyui_workflow_pack: qwen-image-edit
repository: Qwen/Qwen-Image-Edit-2511
model: Qwen-Image-Edit-2511/Qwen-Image-Edit-2511.safetensors
resource_vram_bytes: 25769803776
resource_memory_bytes: 51539607552
resource_disk_bytes: 10737418240
"#;
pub const HASHES: &[(&str, &str)] = &[];
```

> 模板里的 `repository` 与 `model` 文件名需在接入前用模型库接口的文件列表逐文件核对；`provision_shared_model` 只看文件是否存在且非空，文件不齐自动回落下载，不会静默使用残缺权重。

### 3.2 ComfyUI 引擎通用化（`crates/engine/src/comfyui.rs`、`comfyui_bundle.rs`）

按 `model_provisioning` 分派，全部差异封闭在 `mangosteen-engine` 内：

| 模式 | `download_engine` | `download_model` | `start` |
|---|---|---|---|
| `engine_managed`（H3 及复杂 AIO） | 现有 `ensure_bundle_installed` 上传 bundle（SHA256 强校验） | 现有 `run_install`，按 `bundle_id` 选 bundle 与 tag | 现有 `qi_dong_script` / `h3_launcher.py` |
| `comfyui_shared`（主推） | 上传轻量通用 ComfyUI 引导包（Python venv + ComfyUI 主程序 + 节点清单，约数百 MB，SHA256 校验） | 在共享卷探测前置阶段把 `/model/comfyui/models` 以只读方式挂入 `{workdir}/ComfyUI/models`（按 `extra_args` 声明的子目录软链），不下载任何权重 | 通用 `python main.py --listen 0.0.0.0 --port 8188`，复用现有 `stop_on_port` / `probe_ready` / `is_running` |
| `repo_files` | 同上 | 走框架 `provision_shared_model`，命中后由 `prepare_shared_model` 钩子在 ComfyUI `models/` 下建只读软链 | 同上 |

- `h3_env_exports` 泛化为 `comfyui_env_exports(workdir, bundle_id)`，保留 H3 原样输出保证零回归。
- 镜像统一复用 `compshareImage-1t1vuerl80np`，`descriptors.rs` 的 `COMFYUI_DESCRIPTOR.default_image_id` 可补为该值（模板已逐个声明，不改驱动默认链）。
- H3 的 `stop_on_port` 精准清理 8188 LISTEN inode 与 `main.py|h3_launcher.py`，对通用 ComfyUI 同样适用。

### 3.3 网关工作流注册表（`crates/gateway/src/media/`）

把 `comfyui_workflow.rs` 中单一的 `H3_WORKFLOWS` 升级为按模型包分组的静态注册表：

```rust
pub struct WorkflowPack {
    pub id: &'static str,                 // "minimax-h3" | "flux2-klein" | "z-image-turbo" | "qwen-image-edit"
    pub models: &'static [&'static str],  // 关联的 model_id 前缀
    pub modality: &'static [Modality],
    pub workflows: &'static [(&'static str, &'static [&'static str], &'static str)],
}
pub static WORKFLOW_PACKS: &[WorkflowPack] = &[ /* ... */ ];
pub fn select_workflow(model_id: &str, modality: Modality, workflow: Option<&str>) -> MnResult<&'static str>;
```

配套改动：
1. `media/providers/comfyui.rs` 删除 `let _ = modality;`，把 `modality` 传给 `select_workflow`；`fetch` 已按 `Modality::Video` 区分 `video/mp4` 与 `image_content_type(&filename)`，无需改。
2. `GenerationRequest` 增加 `mask: Option<String>`（data URL / 已上传文件名）与 `edit_mode: Option<String>`（`t2i` / `i2i` / `inpaint` / `edit`）；`comfyui.rs` 的 `stage_image` 泛化为 `stage_image(base, value, slot)` 供 `first` / `last` / `mask` 复用。
3. 工作流 JSON 与 `deploy-bundle.tar.gz/assets/workflows/` 保持「单一真相源」约定：H3 7 条仍 `include_str!` 内嵌；新模型工作流按 pack 放 `assets/workflows/<pack>/*.json`，由 `comfyui_workflow` 统一内嵌与 UI→API 转换。
4. 军规守护：改动只在 `media/providers/comfyui.rs`、`media/comfyui_workflow.rs`、`media/model.rs` 内，`handlers/media.rs` 与 `router.rs` 不出现 ComfyUI 字面量。

**调用示例（无需新增端点）**

```bash
# 文生图
curl -X POST http://127.0.0.1:<port>/v1/images/generations \
  -H 'Content-Type: application/json' -H 'x-model: flux2-klein-9b-fp8' \
  -d '{"prompt":"一只戴眼镜的橘猫，胶片质感","size":"1024x1024","steps":20,"seed":42}'
# → {"id":"job-...","object":"image","status":"queued","model":"flux2-klein-9b-fp8"}

curl http://127.0.0.1:<port>/v1/images/job-.../content -o cat.png

# 指令改图 / 局部重绘
curl -X POST http://127.0.0.1:<port>/v1/images/generations \
  -H 'Content-Type: application/json' -H 'x-model: qwen-image-edit-2511' \
  -d '{"prompt":"把背景换成海边日落","first_frame":"data:image/png;base64,...","mask":"data:image/png;base64,...","edit_mode":"inpaint"}'
```

---

## 四、音频与语音方案

### 4.1 新增 `audio-service` 引擎插件

按 `docs/RULES.md` 军规二「新增引擎标准动作」，core / provider / orchestration / gateway / cli 零散弹修改：

1. 新建 `crates/engine/src/audio_service.rs` 实现 `EnginePlugin`，导出 `REGISTRATION`：
   - `descriptor()` 返回 `AUDIO_SERVICE_DESCRIPTOR`（唯一标识声明点）；
   - `download_engine`：上传随引擎内嵌的轻量 `audio-runtime.tar.gz`（Python venv 依赖：torch/transformers/soundfile/faster-whisper 等，按 `audio_task` 懒加载），SHA256 强校验；
   - `download_model`：走框架通用下载与 `/model` 共享卷探测（模板声明 `repository` + `model` + `aux_files`，`shared_model_candidates` 自动命中 `/model/ModelScope|HuggingFace|Sinapisai/<repo>`）；
   - `model_provisioning` / `prepare_shared_model`：命中 `/model` 后建只读软链到 `{workdir}/models/<repo>`，零下载；
   - `start`：按 `audio_task` 拉起 `audio_server.py --task asr|tts|music --model <path> --port 8001`；
   - `probe_ready`：`GET /health`；`stop_on_port`：精准清理 8001；`health_poll_slice_secs` / `health_poll_hint`：复用通用默认钩子。
2. `crates/engine/src/descriptors.rs` 增加 `AUDIO_SERVICE_DESCRIPTOR`：
   - `id: EngineId::new("audio-service")`（开放标识，不改 core 常量枚举）
   - `display_name: "Audio Service"`，`model_format: "safetensors"`，`binary_name: "python"`
   - `capabilities.health_path: "/health"`，`default_port: 8001`，`fixed_port: Some(8001)`，`api_key_mode: ApiKeyMode::None`
   - `media_provider: Some("audio-service")`，`node_dependencies: &["git"]`
   - `install_source: InstallSource::None`
3. `crates/engine/src/lib.rs` 的 `mod` 段、`BUILTIN_REGISTRATIONS`、`BUILTIN_DESCRIPTORS` 各加一行。
4. `EngineId::parse("audio-service")` 在 `install_catalog()` 后自动归一化（`engine_catalog.rs:128` 为开放集合），设置页通过 `registered=true` 放行，无需改 core。

### 4.2 网关 `/v1/audio/*` 平台端点

新增 `crates/gateway/src/media/providers/audio_service.rs` 实现 `MediaProvider`（或直接实现 `AudioProvider` trait，二者均在 `media` 模块内部，handler 保持后端无关）：

| 端点 | 协议 | 后端转发 | 形态 |
|---|---|---|---|
| `POST /v1/audio/speech` | OpenAI 标准 `{model, input, voice, response_format, speed, stream}` | `audio_server.py` 的 `/v1/audio/speech` | 同步流式返回音频字节（低延迟） |
| `POST /v1/audio/transcriptions` | OpenAI 标准 `file` / `audio_b64` + `language` + `prompt` | `/v1/audio/transcriptions` | 同步 JSON `{text}` |
| `POST /v1/audio/translations` | 同上，目标英语 | `/v1/audio/translations` | 同步 JSON `{text}` |
| `POST /v1/audio/generations` | 音乐生成 `{model, prompt, duration_seconds}` | `/v1/audio/generations` | 异步 job，复用 `media::job_store` |
| `GET /v1/audio/{id}`、`GET /v1/audio/{id}/content` | 查询与下载 | `/v1/audio/{id}`、`/view` 等价物 | 经 job_id 精确还原，禁止猜后端 |

- `Modality` 增加 `Audio` 变体；`provider.modalities()` 中 `comfyui` 仅 `Image | Video`，`audio-service` 仅 `Audio`，由 `MediaConfig.model_bindings` 与 `x-model` 头选择，配置驱动、无引擎名分支。
- `audio_server.py` 按 `audio_task` 统一对外暴露上述 OpenAI 兼容路径，使网关只认识一种协议，不认识 Whisper/CosyVoice/Qwen3-TTS 的实现差异：
  - `asr`：whisper-large-v3 / whisper-large-v3-turbo / Qwen3-ASR（支持分块流式）；
  - `tts`：Qwen3-TTS / IndexTTS-2.5 / CosyVoice3 / Kokoro（支持 `voice` 音色名与音色克隆参考音频）；
  - `music`：ACE-Step 1.5 / MiniMax-Music-3（异步任务 + 音频落盘）。

### 4.3 音频模板样例（ASR 与 TTS）

```rust
// crates/models/src/whisper_large_v3_turbo.rs
pub const MODEL_ID: &str = "whisper-large-v3-turbo";
pub const SLOT: &str = "default";
pub const DISPLAY: &str = "Whisper Large v3 Turbo (多语种 ASR)";
pub const TEMPLATE: &str = r#"template: default
model_id: whisper-large-v3-turbo
engine: audio-service
alias: whisper-large-v3-turbo
audio_task: asr
audio_port: 8001
image_id: compshareImage-1t1vuerl80np
repository: openai/whisper-large-v3-turbo
model: large-v3-turbo.pt
resource_vram_bytes: 12884901888
resource_memory_bytes: 17179869184
resource_disk_bytes: 5368709120
"#;
pub const HASHES: &[(&str, &str)] = &[];
```

```rust
// crates/models/src/qwen3_tts_12hz_0_6b_customvoice.rs
pub const MODEL_ID: &str = "qwen3-tts-12hz-0.6b-customvoice";
pub const SLOT: &str = "default";
pub const DISPLAY: &str = "Qwen3-TTS 0.6B CustomVoice (定制音色 TTS)";
pub const TEMPLATE: &str = r#"template: default
model_id: qwen3-tts-12hz-0.6b-customvoice
engine: audio-service
alias: qwen3-tts-12hz-0.6b-customvoice
audio_task: tts
audio_port: 8001
image_id: compshareImage-1t1vuerl80np
repository: Qwen/Qwen3-TTS-12Hz-0.6B-CustomVoice
model: config.json
resource_vram_bytes: 12884901888
resource_memory_bytes: 17179869184
resource_disk_bytes: 5368709120
"#;
pub const HASHES: &[(&str, &str)] = &[];
```

> Qwen3-TTS 类多文件仓库须在实现前用接口核对 `aux_files` 全量文件名（权重分片 + `Qwen3-TTS-Tokenizer-12Hz`），由 `provision_shared_model` 逐文件校验；此处仅示意外形。

---

## 五、热门大模型部署清单

> 数据来源：`docs/COMPSHARE-MODEL-LIBRARY.md`（2026-12-27）。「库内容量」为平台预置仓库**全档位**总大小，实际模板可只取其中单一量化/精度档位；GPU 门槛按单档位权重估算，最终以真机验收为准。所有推荐项状态均为 `Active`，可从 `/model` 零下载复用。

### 5.1 图像生成与编辑（首批推荐 9 个）

| 优先级 | 建议 model_id | 来源仓库（RepoName） | 主要功能 | 库内容量 | 状态 | `/model` 路径（把 `/models/` 换成 `/model/`） | 建议 GPU |
|---|---|---|---|---:|---|---|---|
| P0 | `flux2-klein-9b-fp8` | `black-forest-labs/FLUX.2-klein-9b-fp8` | 轻量文生图 / 图生图，FP8 单档 8.79 GiB | 8.79 GiB | Active | `/model/ModelScope/black-forest-labs/FLUX.2-klein-9b-fp8` | 24 GiB（3090/4090） |
| P0 | `flux2-klein-4b-fp8` | `black-forest-labs/FLUX.2-klein-4b-fp8` | 最低门槛文生图，快速冒烟 | 3.80 GiB | Active | `/model/ModelScope/black-forest-labs/FLUX.2-klein-4b-fp8` | 12 GiB（3080Ti） |
| P0 | `z-image-turbo` | `Tongyi-MAI/Z-Image-Turbo`（ComfyUI 打包：`Comfy-Org/z_image_turbo`） | 通义 6B 少步出图、中文文字渲染强 | 30.64 / 37.88 GiB | Active | `/model/ModelScope/Tongyi-MAI/Z-Image-Turbo` | 24 GiB |
| P1 | `sdxl-base` | `stabilityai/stable-diffusion-xl-base-1.0` | SDXL 生态基座，可直接消费平台 LoRA/ControlNet/VAE | 71.63 GiB | Active | `/model/ModelScope/stabilityai/stable-diffusion-xl-base-1.0` | 12 GiB（fp16 单文件） |
| P1 | `flux1-kontext-dev` | `Comfy-Org/flux1-kontext-dev_ComfyUI`（全量 `black-forest-labs/FLUX.1-Kontext-dev`） | 上下文图像编辑、指令改图 | 11.09 / 53.92 GiB | Active | `/model/HuggingFace/Comfy-Org/flux1-kontext-dev_ComfyUI` | 24 GiB（量化）/ 48 GiB |
| P1 | `qwen-image-edit-2511` | `Qwen/Qwen-Image-Edit-2511`（GGUF：`QuantStack/Qwen-Image-Edit-2509-GGUF`） | 中文指令改图、局部重绘 | 53.76 / 161.15 GiB | Active | `/model/ModelScope/Qwen/Qwen-Image-Edit-2511` | 24~48 GiB（Q4/fp8） |
| P1 | `flux1-dev` | `black-forest-labs/FLUX.1-dev`（GGUF：`city96/FLUX.1-dev-gguf`） | 高质量文生图，社区工作流最多 | 53.91 / 95.30 GiB | Active | `/model/HuggingFace/black-forest-labs/FLUX.1-dev` | 24 GiB（GGUF/Q4）/ 48 GiB |
| P2 | `flux1-fill-dev` | `black-forest-labs/FLUX.1-Fill-dev` | 局部重绘 / 图像修复 / 扩图 | 54.07 GiB | Active | `/model/HuggingFace/black-forest-labs/FLUX.1-Fill-dev` | 24~48 GiB |
| P2 | `qwen-image-layered` | `Qwen/Qwen-Image-Layered`（`Comfy-Org/Qwen-Image-Layered_ComfyUI`） | 多图层编辑、可分解 PSD 式生成 | 53.76 / 57.41 GiB | Active | `/model/ModelScope/Qwen/Qwen-Image-Layered` | 48 GiB |

**备选（更高画质/中文强化）**：`Qwen/Qwen-Image-2512`（53.74 GiB，Active）、`Comfy-Org/Qwen-Image-2.1`（75.96 GiB，Active）、`ideogram-ai/Ideogram-4.6-dev-Comfy`（52.35 GiB，Active，文字排版强）、`Tencent-Hunyuan/HunyuanImage-3.0`（157.02 GiB，Active）、`black-forest-labs/FLUX.2-dev`（165.44 GiB，Active）、`PrunaAI/P-Image-OSS-Comfy`（4.75 GiB，Active，轻量）。

**避坑（Offline，当前可用区未缓存）**：`Qwen/Qwen-Image-Edit`、`Qwen/Qwen-Image-Edit-2509`、`Comfy-Org/Qwen-Image_ComfyUI`（HF）、`Comfy-Org/Qwen-Image-Edit_ComfyUI`（HF）、`Tencent-Hunyuan/HunyuanImage-2.1`。

### 5.2 音频与语音（首批推荐 9 个）

| 优先级 | 建议 model_id | 来源仓库（RepoName） | 任务 / 主要功能 | 库内容量 | 状态 | `/model` 路径 | 建议 GPU |
|---|---|---|---|---:|---|---|---|
| P0 | `whisper-large-v3-turbo` | `openai/whisper-large-v3-turbo` | ASR，多语种、速度快、1.51 GiB | 1.51 GiB | Active | `/model/Sinapisai/openai/whisper-large-v3-turbo` | 12 GiB |
| P0 | `qwen3-tts-12hz-0.6b-customvoice` | `Qwen/Qwen3-TTS-12Hz-0.6B-CustomVoice` | TTS，定制音色、中文表现好 | 2.33 GiB | Active | `/model/ModelScope/Qwen/Qwen3-TTS-12Hz-0.6B-CustomVoice` | 12 GiB |
| P0 | `kokoro-82m` | `hexgrad/kokoro-82m` | 轻量 TTS，多语种、低资源兜底 | 346.49 MiB | Active | `/model/Sinapisai/hexgrad/kokoro-82m` | CPU / 12 GiB |
| P1 | `whisper-large-v3` | `openai/whisper-large-v3` | ASR，准确率最高、多语种 | 23.01 GiB | Active | `/model/Sinapisai/openai/whisper-large-v3` | 12~24 GiB |
| P1 | `qwen3-asr-1.7b` | `Qwen/Qwen3-ASR-1.7B` | ASR，中文/方言/流式识别 | 4.38 GiB | Active | `/model/ModelScope/Qwen/Qwen3-ASR-1.7B` | 12 GiB |
| P1 | `qwen3-tts-12hz-1.7b-customvoice` | `Qwen/Qwen3-TTS-12Hz-1.7B-CustomVoice`（声音设计版 `-VoiceDesign` 4.21 GiB） | TTS，高保真定制音色 / 声音设计 | 4.21 GiB | Active | `/model/ModelScope/Qwen/Qwen3-TTS-12Hz-1.7B-CustomVoice` | 12~24 GiB |
| P1 | `indextts-2.5` | `IndexTeam/IndexTTS-2.5` | TTS，零样本音色克隆 + 情感控制 | 5.11 GiB | Active | `/model/ModelScope/IndexTeam/IndexTTS-2.5` | 24 GiB |
| P1 | `cosyvoice3-0.5b` | `FunAudioLLM/Fun-CosyVoice3-0.5B-2512` | TTS，流式低延迟对话音色 | 8.18 GiB | Active | `/model/ModelScope/FunAudioLLM/Fun-CosyVoice3-0.5B-2512` | 24 GiB |
| P2 | `ace-step-1.5` | `ACE-Step/Ace-Step1.5` | 音乐生成（文本 → 歌曲/配乐） | 9.40 GiB | Active | `/model/ModelScope/ACE-Step/Ace-Step1.5` | 24 GiB |

**备选**：`Qwen/Qwen3-ASR-0.6B`（1.75 GiB，Active）、`fishaudio/fish-speech-1.5`（1.37 GiB，Active，音色克隆）、`iic/speech_paraformer-large-vad-punc_asr_nat-zh-cn-16k-common-vocab8404-pytorch`（867.46 MiB，Active，中文 VAD+标点）、`inclusionAI/Ming-3.0-tts-0.5B`（2.80 GiB，Active）、`OpenMOSS-Team/MOSS-Music-8B-Instruct`（16.87 GiB，Active）、`Comfy-Org/MiniMax-Music-3`（57.59 GiB，Active）、`fishaudio/drama-3`（38.65 GiB，Active）。

**避坑（Offline）**：`IndexTeam/Index-TTS`（2.88 GiB）。

---

## 六、分阶段落地与验收

| 阶段 | 交付内容 | 主要改动文件 | 验收标准 |
|---|---|---|---|
| **P1 图像生成打通** | `flux2-klein-4b-fp8`、`flux2-klein-9b-fp8`、`z-image-turbo` 三个模板；`comfyui_shared` 通用启动；`flux2-klein` / `z-image-turbo` 工作流包 | `crates/models/src/flux2_*.rs`、`model_schema.rs`、`crates/engine/src/comfyui.rs`、`comfyui_bundle.rs`、`crates/gateway/src/media/comfyui_workflow.rs`、`providers/comfyui.rs`、`media/model.rs` | 3080Ti 跑 4B FP8、3090 跑 9B FP8 与 Z-Image-Turbo；`POST /v1/images/generations` → `GET /v1/images/{id}/content` 返回合法 PNG；H3 7 工作流全部回归通过 |
| **P2 图像编辑** | `sdxl-base`、`flux1-kontext-dev`、`qwen-image-edit-2511`、`flux1-fill-dev`；`mask` / `edit_mode` 协议与节点映射 | 新增模板 + `GenerationRequest` + 对应工作流 JSON | 指令改图、局部重绘、SDXL+LoRA 三种场景在 3090/4090 出图正确；`provision_shared_model` 命中 `/model` 且无 aria2c 进程 |
| **P3 音频与语音** | `audio-service` 引擎 + descriptor + 注册；`/v1/audio/speech`、`/v1/audio/transcriptions`、`/v1/audio/translations`；Whisper Turbo、Qwen3-ASR-1.7B、Qwen3-TTS 0.6B/1.7B、Kokoro、IndexTTS-2.5、CosyVoice3 | `crates/engine/src/audio_service.rs`、`descriptors.rs`、`lib.rs`；`crates/models/src/audio_*.rs`；`crates/gateway/src/media/providers/audio_service.rs`、`handlers/media.rs`、`router.rs` | OpenAI Python SDK 不改 base_url 直接调 `audio.speech.create` / `audio.transcriptions.create`；中文 ASR 字准抽查、TTS 可播放 WAV/MP3；设置页显示 `audio-service` 且 `registered=true` |
| **P4 音乐与辅助服务** | `POST /v1/audio/generations` 异步 job；`ace-step-1.5`、`minimax-music-3`；后续 Embedding/Rerank/OCR 独立服务化 | `media/providers/audio_service.rs` + `job_store` + 新模板 | 音乐任务 job_id 查询/下载闭环；多 provider 并发不串台 |

**每阶段必过的工程门禁**（`docs/COMMANDS.md`）：

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --no-fail-fast
cargo test -p mangosteen-cli --test layering -- --nocapture   # 架构分层守护
```

**真机安全红线**（`docs/COMMANDS.md` §五）：同一时刻只允许 1 台 GPU 实例运行；压测选型每小时 < 1 元，优先最低价有货规格；测试严禁写真实配置，种子写入必须用注入的 `ConfigStore`；密钥绝不回显原文。

---

## 七、风险与约束

1. **H3 零回归**：`minimax-h3` 当前 `engine_managed` 走 `h3-replica-bundle`；所有 ComfyUI 通用化改动必须以 `bundle_id` 缺省值保持原路径，并跑完 7 条作者工作流验收。
2. **64K 上下文红线豁免**：图像/音频模板与 `minimax-h3` 一样不设对话上下文，需在模板与部署横幅中按媒体类豁免，不要误套 `resource_vram_bytes` 的 64K 门槛逻辑。
3. **只读共享卷**：`/model` 为 40T 同构 UPFS 只读卷，所有生成结果、临时文件、mask 上传必须落在 `{workdir}` 可写区；软链只读，不要写 `.done` 标记到 `/model`。
4. **逐文件校验**：`provision_shared_model` 按模板 `model` / `aux_files` 的文件名与非空判断命中；多文件音频模型（Qwen3-TTS、CosyVoice）须在接入前用接口核对完整文件清单，否则自动回落下载链路。
5. **军规守护**：新增引擎 ID 用 `EngineId::new("audio-service")`，禁止往 `LEGACY_BOOTSTRAP` 加条目；媒体 handler / router 禁止出现 ComfyUI、Whisper、Qwen3-TTS 等后端名；编排层不得出现引擎名或模型家族名分支。
