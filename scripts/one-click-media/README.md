# 第一批一键复刻脚本（sdxl-base / whisper-large-v3-turbo / kokoro-82m）

> 分支：`img_auto`。本目录保存「一键复刻包」的可读源脚本；构建产物经 `build-bundles.sh`
> 生成到 `crates/engine/assets/`，由 `mangosteen-engine` 编译期 `include_bytes!` 内嵌并固化 SHA256。

## 目录结构

| 路径 | 作用 |
|---|---|
| `sdxl-bundle/` | SDXL Base ComfyUI 复刻包（`install.sh` + `lib/01..06` + 2 条 API 工作流 + 出图验收） |
| `audio-runtime/` | Whisper ASR + Kokoro TTS 共用 OpenAI 兼容服务包（`audio_server.py` + 转写/合成验收） |
| `build-bundles.sh` | 打包 + 语法/AST 校验 + 输出 `bundles.sha256` |

## 重新打包

```bash
bash scripts/one-click-media/build-bundles.sh
```

若 `deploy-bundle.tar.gz` 内容变化，须同步更新对应的 `*_BUNDLE_SHA256` 常量：

- `crates/engine/src/comfyui_bundle.rs::SDXL_REPLICA_BUNDLE_SHA256`
- `crates/engine/src/audio_service.rs::AUDIO_RUNTIME_BUNDLE_SHA256`

## 与 H3 黄金样板的隔离关系

三条部署路径完全独立、互不影响（同节点可共存）：

| 能力 | 独立目录 | 独占端口 | 独立 venv | 独立启停脚本 |
|---|---|---|---|---|
| MiniMax-H3 视频（既有基线） | `{workdir}/ComfyUI` | 8188 | `{workdir}/venv-h3` | `start.d/YYZS_qi_dong.sh` / `guan_bi.sh` |
| `sdxl-base` 图像（新增） | `{workdir}/ComfyUI-sdxl` | 8189 | `{workdir}/venv-sdxl` | `sdxl-start.d/YYZS_qi_dong.sh` / `sdxl-guan-bi.sh` |
| Whisper / Kokoro 音频（新增） | `{workdir}/audio-runtime` | 8001 | `{workdir}/venv-audio` | `audio_qi_dong.sh` / `audio_guan_bi.sh` |

- 镜像统一 `compshareImage-1t1vuerl80np`（CUDA 13.x + Python 3.12 + torch）；
- 三个 venv 以 `--system-site-packages` 继承基础镜像 torch/CUDA，其余依赖各自隔离，零全局 pip 污染；
- ComfyUI 内核精确 commit `d88d77de`，`StringFormat` RCE 加固，零自定义节点；
- 权重一律探测 `/model` 只读共享卷后建只读软链，`.done` 标记写 `{workdir}`；
- 启停脚本只按本 bundle 的目录、端口与 pid 精确清理，保留 H3 与平台 8888/8889；
- 验收：`--accept` 走真实出 PNG / 转写 / 合成，校验文件格式与 AI 生成标识头。

## 部署命令（一键）

```bash
mangosteen deploy sdxl-base --gpu-model RTX3080TI --watch
mangosteen deploy whisper-large-v3-turbo --gpu-model RTX3080TI --watch
mangosteen deploy kokoro-82m --gpu-model RTX3080TI --watch
```
