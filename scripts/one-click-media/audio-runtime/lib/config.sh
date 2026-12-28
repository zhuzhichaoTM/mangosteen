#!/bin/bash
# audio-service 一键复刻 · 全局配置

SCRIPT_ROOT="${SCRIPT_ROOT:-$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)}"
ASSETS_DIR="${ASSETS_DIR:-$SCRIPT_ROOT/assets}"
WORKSPACE_DIR="${WORKSPACE_DIR:-/workspace}"
APP_DIR="${APP_DIR:-$WORKSPACE_DIR/audio-runtime}"
MODELS_DIR="${MODELS_DIR:-$APP_DIR/models}"
AUDIO_PORT="${AUDIO_PORT:-8001}"
LOG_DIR="${LOG_DIR:-$WORKSPACE_DIR/audio-install-logs-$AUDIO_PORT}"
MANIFEST_FILE="${MANIFEST_FILE:-$WORKSPACE_DIR/audio-install-manifest-$AUDIO_PORT.txt}"
AUDIO_TASK="${AUDIO_TASK:-asr}"
AUDIO_BACKEND="${AUDIO_BACKEND:-whisper}"
AUDIO_REPO="${AUDIO_REPO:-openai/whisper-large-v3-turbo}"
AUDIO_MODEL_ID="${AUDIO_MODEL_ID:-whisper-large-v3-turbo}"
AUDIO_MODEL_DIR="${AUDIO_MODEL_DIR:-$MODELS_DIR/active}"
PRESERVE_PLATFORM_SERVICES="${PRESERVE_PLATFORM_SERVICES:-1}"
AUTO_START="${AUTO_START:-1}"
SKIP_MODEL_DOWNLOAD="${SKIP_MODEL_DOWNLOAD:-0}"
INSTALL_SYSTEM_PACKAGES="${INSTALL_SYSTEM_PACKAGES:-0}"
PIP_EXTRA_INDEX="${PIP_EXTRA_INDEX:-https://pypi.org/simple}"

# 与 H3 / SDXL 完全独立：独立目录、端口、venv、启停脚本
VENV_DIR="${VENV_DIR:-$WORKSPACE_DIR/venv-audio-$AUDIO_PORT}"
BASE_PYTHON="${BASE_PYTHON:-}"
if [ -z "$BASE_PYTHON" ]; then
    if [ -x /usr/local/miniconda3/envs/py312/bin/python ]; then
        BASE_PYTHON=/usr/local/miniconda3/envs/py312/bin/python
    elif command -v python3.12 >/dev/null 2>&1; then
        BASE_PYTHON="$(command -v python3.12)"
    else
        BASE_PYTHON="$(command -v python3 || echo /usr/bin/python3)"
    fi
fi
PYTHON_BIN="${PYTHON_BIN:-$VENV_DIR/bin/python}"
