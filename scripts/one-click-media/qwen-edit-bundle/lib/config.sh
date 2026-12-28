#!/bin/bash
# qwen-image-edit-2511 一键复刻 · 全局配置（与 H3/SDXL/Z-Image/音频完全独立）

SCRIPT_ROOT="${SCRIPT_ROOT:-$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)}"
ASSETS_DIR="${ASSETS_DIR:-$SCRIPT_ROOT/assets}"
WORKSPACE_DIR="${WORKSPACE_DIR:-/workspace}"
COMFY_DIR="${COMFY_DIR:-$WORKSPACE_DIR/ComfyUI-qwen-edit}"
LOG_DIR="${LOG_DIR:-$WORKSPACE_DIR/qwen-edit-install-logs}"
MANIFEST_FILE="${MANIFEST_FILE:-$WORKSPACE_DIR/qwen-edit-install-manifest.txt}"
START_D="${START_D:-$WORKSPACE_DIR/qwen-edit-start.d}"
SHARED_QWEN_EDIT_REPO="${SHARED_QWEN_EDIT_REPO:-/model/ModelScope/Comfy-Org/Qwen-Image-Edit_ComfyUI}"
SHARED_QWEN_IMAGE_REPO="${SHARED_QWEN_IMAGE_REPO:-/model/ModelScope/Comfy-Org/Qwen-Image_ComfyUI}"
PRESERVE_PLATFORM_SERVICES="${PRESERVE_PLATFORM_SERVICES:-1}"
AUTO_START="${AUTO_START:-1}"
SKIP_MODEL_DOWNLOAD="${SKIP_MODEL_DOWNLOAD:-0}"
INSTALL_SYSTEM_PACKAGES="${INSTALL_SYSTEM_PACKAGES:-0}"
COMFY_PORT="${COMFY_PORT:-8191}"
GITHUB_MIRROR="${GITHUB_MIRROR:-}"
PIP_EXTRA_INDEX="${PIP_EXTRA_INDEX:-https://pypi.org/simple}"

VENV_DIR="${VENV_DIR:-$WORKSPACE_DIR/venv-qwen-edit}"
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

COMFY_REPO="https://github.com/Comfy-Org/ComfyUI"
COMFY_COMMIT="d88d77de7186d9e088b3724a316e17d0ee861180"
