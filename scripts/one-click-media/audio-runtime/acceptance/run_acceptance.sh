#!/bin/bash
# 一键端到端音频验收：ASR 转写或 TTS 合成
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PORT="${AUDIO_PORT:-8001}"
WORKSPACE_DIR="${WORKSPACE_DIR:-$(cd "$ROOT/../.." && pwd)}"
PYTHON_BIN="${PYTHON_BIN:-$WORKSPACE_DIR/venv-audio/bin/python}"
[ -x "$PYTHON_BIN" ] || PYTHON_BIN="$(command -v python3)"
"$PYTHON_BIN" "$ROOT/acceptance/check_audio.py" --base "http://127.0.0.1:$PORT" --task "${AUDIO_TASK:-asr}"
