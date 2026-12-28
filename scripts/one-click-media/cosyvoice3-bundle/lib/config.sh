#!/bin/bash
# CosyVoice3-0.5B 一键复刻 · 全局配置（与 H3/SDXL/Z-Image/Qwen-Edit/Kokoro/Whisper 完全独立）

SCRIPT_ROOT="${SCRIPT_ROOT:-$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)}"
ASSETS_DIR="${ASSETS_DIR:-$SCRIPT_ROOT/assets}"
WORKSPACE_DIR="${WORKSPACE_DIR:-/workspace}"
AUDIO_PORT="${AUDIO_PORT:-8003}"
RUNTIME_DIR="${RUNTIME_DIR:-$WORKSPACE_DIR/cosyvoice3-runtime}"
VENV_DIR="${VENV_DIR:-$WORKSPACE_DIR/venv-audio-$AUDIO_PORT}"
MODELS_DIR="${MODELS_DIR:-$WORKSPACE_DIR/cosyvoice3-models/$AUDIO_PORT}"
LOG_DIR="${LOG_DIR:-$WORKSPACE_DIR/cosyvoice3-install-logs-$AUDIO_PORT}"
MANIFEST_FILE="${MANIFEST_FILE:-$WORKSPACE_DIR/cosyvoice3-install-manifest-$AUDIO_PORT.txt}"
AUDIO_TASK="${AUDIO_TASK:-tts}"
AUDIO_BACKEND="${AUDIO_BACKEND:-cosyvoice3}"
AUDIO_REPO="${AUDIO_REPO:-FunAudioLLM/Fun-CosyVoice3-0.5B-2512}"
AUDIO_MODEL_ID="${AUDIO_MODEL_ID:-cosyvoice3-0.5b}"
AUDIO_MODEL_DIR="${AUDIO_MODEL_DIR:-$MODELS_DIR/active}"
SHARED_COSYVOICE_REPO="${SHARED_COSYVOICE_REPO:-/model/ModelScope/FunAudioLLM/Fun-CosyVoice3-0.5B-2512}"
PIP_EXTRA_INDEX="${PIP_EXTRA_INDEX:-https://pypi.org/simple}"
INSTALL_SYSTEM_PACKAGES="${INSTALL_SYSTEM_PACKAGES:-0}"
SKIP_MODEL_DOWNLOAD="${SKIP_MODEL_DOWNLOAD:-0}"
AUTO_START="${AUTO_START:-1}"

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

# CosyVoice 官方推理框架（含 Matcha-TTS 子模块），与 CosyVoice3-API Dockerfile 对齐
COSYVOICE_REPO="https://github.com/QwenAudio/CosyVoice.git"
COSYVOICE_COMMIT="06becc8476ae40d1cb9afe8143e7311e650a301c"
