#!/bin/bash
# SDXL 一键复刻 · 全局配置（ALL 变量支持环境覆盖，WORKSPACE_DIR 由 mangosteen 注入）

# 与 H3 / audio-service 完全独立：独立目录、端口、venv、启停脚本
SCRIPT_ROOT="${SCRIPT_ROOT:-$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)}"
ASSETS_DIR="${ASSETS_DIR:-$SCRIPT_ROOT/assets}"
WORKSPACE_DIR="${WORKSPACE_DIR:-/workspace}"
COMFY_DIR="${COMFY_DIR:-$WORKSPACE_DIR/ComfyUI-sdxl}"
LOG_DIR="${LOG_DIR:-$WORKSPACE_DIR/sdxl-install-logs}"
MANIFEST_FILE="${MANIFEST_FILE:-$WORKSPACE_DIR/sdxl-install-manifest.txt}"
START_D="${START_D:-$WORKSPACE_DIR/sdxl-start.d}"
SHARED_COMFY_MODELS="${SHARED_COMFY_MODELS:-/model/comfyui/models}"
SHARED_SDXL_REPOS="${SHARED_SDXL_REPOS:-/model/ModelScope/stabilityai/stable-diffusion-xl-base-1.0 /model/HuggingFace/stabilityai/stable-diffusion-xl-base-1.0}"
SHARED_MODEL_FILE="${SHARED_MODEL_FILE:-}"
PRESERVE_PLATFORM_SERVICES="${PRESERVE_PLATFORM_SERVICES:-1}"
AUTO_START="${AUTO_START:-1}"
SKIP_MODEL_DOWNLOAD="${SKIP_MODEL_DOWNLOAD:-0}"
INSTALL_SYSTEM_PACKAGES="${INSTALL_SYSTEM_PACKAGES:-0}"
COMFY_PORT="${COMFY_PORT:-8189}"
GITHUB_MIRROR="${GITHUB_MIRROR:-}"
PIP_EXTRA_INDEX="${PIP_EXTRA_INDEX:-https://pypi.org/simple}"

VENV_DIR="${VENV_DIR:-$WORKSPACE_DIR/venv-sdxl}"
BASE_PYTHON="${BASE_PYTHON:-}"
if [ -z "$BASE_PYTHON" ]; then
    if [ -x /usr/local/miniconda3/envs/py312/bin/python ]; then
        BASE_PYTHON=/usr/local/miniconda3/envs/py312/bin/python
    elif command -v python3.12 >/dev/null 2>&1; then
        BASE_PYTHON="$(command -v python3.12)"
    elif /usr/bin/python3 --version 2>/dev/null | grep -q '3\.12'; then
        BASE_PYTHON=/usr/bin/python3
    else
        BASE_PYTHON="$(command -v python3 || echo /usr/bin/python3)"
    fi
fi
PYTHON_BIN="${PYTHON_BIN:-$VENV_DIR/bin/python}"

# 与源镜像实测一致的内核 commit；标准节点开箱即用，无需任何自定义插件
COMFY_REPO="https://github.com/Comfy-Org/ComfyUI"
COMFY_COMMIT="d88d77de7186d9e088b3724a316e17d0ee861180"
