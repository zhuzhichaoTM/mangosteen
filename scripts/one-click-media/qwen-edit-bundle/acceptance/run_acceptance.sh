#!/bin/bash
# qwen-image-edit-2511 一键端到端改图验收
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PORT="${COMFY_PORT:-8191}"
BASE="http://127.0.0.1:$PORT"
WORKSPACE_DIR="${WORKSPACE_DIR:-$(cd "$ROOT/../.." && pwd)}"
PYTHON_BIN="${PYTHON_BIN:-$WORKSPACE_DIR/venv-qwen-edit/bin/python}"
[ -x "$PYTHON_BIN" ] || PYTHON_BIN="$(command -v python3)"
"$PYTHON_BIN" "$ROOT/acceptance/check_qwen_edit.py" --base "$BASE" --workflow "$ROOT/assets/workflows/qwen_edit.json"
