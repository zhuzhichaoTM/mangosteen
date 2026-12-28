#!/bin/bash
# CosyVoice3 一键端到端中文合成验收
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PORT="${AUDIO_PORT:-8003}"
BASE="http://127.0.0.1:$PORT"
WORKSPACE_DIR="${WORKSPACE_DIR:-$(cd "$ROOT/../.." && pwd)}"
PYTHON_BIN="${PYTHON_BIN:-$WORKSPACE_DIR/venv-audio-$PORT/bin/python}"
[ -x "$PYTHON_BIN" ] || PYTHON_BIN="$(command -v python3)"
"$PYTHON_BIN" "$ROOT/acceptance/check_cosyvoice3.py" --base "$BASE"
