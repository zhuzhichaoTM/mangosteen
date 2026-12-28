# 一键复刻脚本（图像生成/编辑 + 音频与语音，共两批 6 个模型）

> 分支：`main`（第 1、2 批均已合干）。本目录保存「一键复刻包」的可读源脚本；构建产物经
> `build-bundles.sh` 生成到 `crates/engine/assets/`，由 `mangosteen-engine` 编译期
> `include_bytes!` 内嵌并固化 SHA256。
> 第 1 批：`sdxl-base` / `whisper-large-v3-turbo` / `kokoro-82m`；
> 第 2 批：`z-image-turbo` / `qwen-image-edit-2511` / `cosyvoice3-0.5b`。

## 目录结构

| 路径 | 作用 |
|---|---|
| `h3-replica/`（既有基线） | MiniMax-H3 视频黄金样板（18 插件精确 commit + 7 作者工作流） |
| `sdxl-bundle/` | 第 1 批：SDXL Base ComfyUI 复刻包（2 条 API 工作流 + 出图验收） |
| `audio-runtime/` | 第 1 批：Whisper ASR + Kokoro TTS 共用 OpenAI 兼容服务包 |
| `zimage-bundle/` | 第 2 批：Z-Image-Turbo ComfyUI 复刻包（官方 8~9 步中文海报工作流） |
| `qwen-edit-bundle/` | 第 2 批：Qwen-Image-Edit-2511 复刻包（中文指令改图 + 局部重绘） |
| `cosyvoice3-bundle/` | 第 2 批：CosyVoice3-0.5B 独立零样本音色克隆 TTS 运行时 |
| `.refs/` | 从真机拉取的 Comfy-Org 官方 UI 工作流参考（转换依据，不参与打包） |
| `build-bundles.sh` | 打包 + 语法/AST 校验 + 输出 `bundles.sha256` |

## 重新打包

```bash
bash scripts/one-click-media/build-bundles.sh
```

> 注意：`tar.gz` 元数据会让已固化包哈希漂移；如只改了第 2 批包，请单独执行对应
> `*_bundle/package.sh <输出路径>`，并从 `bundles.sha256` 回填未改动包的原哈希。

若 `deploy-bundle.tar.gz` 内容变化，须同步更新对应的 SHA256 常量：

- `crates/engine/src/comfyui_bundle.rs`：`SDXL_REPLICA_BUNDLE_SHA256` / `ZIMAGE_REPLICA_BUNDLE_SHA256` / `QWEN_EDIT_REPLICA_BUNDLE_SHA256`
- `crates/engine/src/audio_service.rs`：`AUDIO_RUNTIME_BUNDLE_SHA256` / `COSVOICE3_RUNTIME_BUNDLE_SHA256`

## 与 H3 黄金样板的隔离关系

七条部署路径完全独立、互不影响（同节点可共存）：

| 能力 | 独立目录 | 独占端口 | 独立 venv | 独立启停脚本 |
|---|---|---|---|---|
| MiniMax-H3 视频（既有基线） | `{workdir}/ComfyUI` | 8188 | `{workdir}/venv-h3` | `start.d/YYZS_qi_dong.sh` / `guan_bi.sh` |
| `sdxl-base` 文生图/图生图 | `{workdir}/ComfyUI-sdxl` | 8189 | `{workdir}/venv-sdxl` | `sdxl-start.d/YYZS_qi_dong.sh` / `sdxl-guan-bi.sh` |
| `z-image-turbo` 高速中文出图 | `{workdir}/ComfyUI-zimage` | 8190 | `{workdir}/venv-zimage` | `zimage-start.d/YYZS_qi_dong.sh` / `zimage-guan-bi.sh` |
| `qwen-image-edit-2511` 改图/重绘 | `{workdir}/ComfyUI-qwen-edit` | 8191 | `{workdir}/venv-qwen-edit` | `qwen-edit-start.d/YYZS_qi_dong.sh` / `qwen-edit-guan-bi.sh` |
| `kokoro-82m` 轻量 TTS | `{workdir}/audio-runtime` + `audio-models/8001` | 8001 | `{workdir}/venv-audio-8001` | `audio_qi_dong_8001.sh` / `audio_guan_bi_8001.sh` |
| `whisper-large-v3-turbo` ASR | `{workdir}/audio-runtime` + `audio-models/8002` | 8002 | `{workdir}/venv-audio-8002` | `audio_qi_dong_8002.sh` / `audio_guan_bi_8002.sh` |
| `cosyvoice3-0.5b` 零样本 TTS | `{workdir}/cosyvoice3-runtime` + `cosyvoice3-models/8003` | 8003 | `{workdir}/venv-audio-8003` | `audio_qi_dong_8003.sh` / `audio_guan_bi_8003.sh` |

- 镜像统一 `compshareImage-1t1vuerl80np`（CUDA 13.x + Python 3.12 + torch）；
- 各 venv 以 `--system-site-packages` 继承基础镜像 torch/CUDA，其余依赖各自隔离，零全局 pip 污染；
- ComfyUI 内核精确 commit `d88d77de`，`StringFormat` RCE 加固，零自定义节点；
- 权重探测 `/model` 共享卷：公开卷建逐文件只读软链（不软链只读目录本身）；root-only 私有卷（如 `/model/Sinapisai` 700）经平台提权通道本地拷贝到 `{workdir}/audio-models/{port}/active`，不写 `/model`、不联网下载；`.done` 标记写 `{workdir}`；
- 本地隧道端口由编排层按**活跃部署 `local_port` 全局唯一**分配（11435+N，并避开本机已监听端口），历史端口对仅在未被其它活跃部署占用时才复用；
- 启停脚本只按本 bundle 的目录、端口与 pid 精确清理，保留 H3 与平台 8888/8889；
- 所有生成与合成响应附 `X-AIGC-Generated: 1`（《人工智能生成合成内容标识办法》显式标识）；
- 验收：`--accept` 走真实出 PNG / 转写 / 合成，校验文件格式与 AI 生成标识头。

## 部署命令（一键）

```bash
mangosteen deploy sdxl-base --gpu-model RTX3080TI --watch
mangosteen deploy z-image-turbo --gpu-model RTX3080TI --watch
mangosteen deploy qwen-image-edit-2511 --gpu-model RTX4090 --watch
mangosteen deploy whisper-large-v3-turbo --gpu-model RTX3080TI --watch
mangosteen deploy kokoro-82m --gpu-model RTX3080TI --watch
mangosteen deploy cosyvoice3-0.5b --gpu-model RTX4090 --watch
```

## 运行时兼容说明

- `cosyvoice3-0.5b`：基础镜像的 `torchaudio 2.11.1` 在 `load(backend='soundfile')` 下仍强制加载
  `libtorchcodec_core*.so`，与镜像自带 FFmpeg 4 的符号不兼容。`cosyvoice3_server.py` 在导入
  `AutoModel` 前仅替换 CosyVoice 的 `load_wav` 为 `soundfile.read` + `torchaudio.transforms.Resample`，
  并在依赖阶段卸载 `torchcodec`，不改动共享卷或基础镜像。

## 六模型统一能力测试

`test_media_capabilities.py`（仅标准库）一次覆盖两批全部 6 个媒体模型的网关协议：

```bash
python3 scripts/one-click-media/test_media_capabilities.py \
  --base http://127.0.0.1:11516/v1 \
  --api-key-file "$HOME/Library/Application Support/mangosteen/gateway.key" \
  --save-dir /tmp/mangosteen-media-samples
```

- 图像三模型：提交 `/v1/images/generations`、轮询 `/v1/images/{id}/content`，校验 PNG 签名、IHDR 尺寸与 `X-AIGC-Generated: 1`；
- `qwen-image-edit-2511` 传 `--image-file <png>` 时自动启用中文指令改图（`first_frame` + `edit_mode=edit`）；
- `kokoro-82m` / `cosyvoice3-0.5b`：校验 `/v1/audio/speech` 的 WAV 头、时长、非静音 RMS 与 AIGC 标识；
- `whisper-large-v3-turbo`：上传 `--audio-file` 或自动生成的 1s 静音 WAV 到 `/v1/audio/transcriptions`，校验 JSON `text` 字段；
- `--model <id>` 可重复指定，只测关注的模型；`--timeout` 控制单任务超时。

## CosyVoice3-0.5B 能力测试

`test_cosyvoice3_capabilities.py`（仅标准库）覆盖中文短句、长句与数字标点、
中英混读、语速调节、流式 PCM、3 秒零样本音色克隆、音色注册→合成→删除闭环、错误输入与
`X-AIGC-Generated: 1` 显式标识，并校验 WAV/PCM 采样率、时长与非静音 RMS。

经平台网关测试 OpenAI 兼容 `/v1/audio/speech`：

```bash
python3 scripts/one-click-media/test_cosyvoice3_capabilities.py \
  --base http://127.0.0.1:11516/v1 \
  --api-key-file "$HOME/Library/Application Support/mangosteen/gateway.key" \
  --save-dir /tmp/cosyvoice3-samples
```

直连部署隧道测试全部能力（含克隆、音色注册、流式 PCM；参考音频取 CosyVoice 仓库
`asset/zero_shot_prompt.wav`，约 3.5 秒 24kHz）：

```bash
python3 scripts/one-click-media/test_cosyvoice3_capabilities.py \
  --base http://127.0.0.1:11435 --extended \
  --prompt-wav /tmp/cosyvoice3-samples/zero_shot_prompt.wav \
  --save-dir /tmp/cosyvoice3-samples
```

网关当前仅收口 `/v1/audio/speech`、`/v1/audio/transcriptions`、`/v1/audio/translations`，
并透传 `X-AIGC-Generated: 1`（不透传 `X-Sample-Rate`，采样率以 WAV fmt 为准）；
`/v1/audio/speech/clone`、`/v1/voices/*` 与 `/health` 等扩展端点需直连部署隧道或远端 8003。

