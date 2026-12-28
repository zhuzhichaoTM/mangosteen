#!/bin/bash
# audio-service 一键复刻 · 全局配置

SCRIPT_ROOT="${SCRIPT_ROOT:-$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)}"
ASSETS_DIR="${ASSETS_DIR:-$SCRIPT_ROOT/assets}"
WORKSPACE_DIR="${WORKSPACE_DIR:-/workspace}"
APP_DIR="${APP_DIR:-$WORKSPACE_DIR/audio-runtime}"
MODELS_DIR="${MODELS_DIR:-$APP_DIR/models}"
LOG_DIR="${LOG_DIR:-$WORKSPACE_DIR/audio-install-logs}"
MANIFEST_FILE="${MANIFEST_FILE:-$WORKSPACE_DIR/audio-install-manifest.txt}"
AUDIO_PORT="${AUDIO_PORT:-8001}"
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

PYTHON_BIN="${PYTHON_BIN:-}"
if [ -z "$PYTHON_BIN" ]; then
    if [ -x /usr/local/miniconda3/envs/py312/bin/python ]; then
        PYTHON_BIN=/usr/local/miniconda3/envs/py312/bin/python
    elif command -v python3.12 >/dev/null 2>&1; then
        PYTHON_BIN="$(command -v python3.12)"
    else
        PYTHON_BIN="$(command -v python3 || echo /usr/bin/python3)"
    fi
fi
