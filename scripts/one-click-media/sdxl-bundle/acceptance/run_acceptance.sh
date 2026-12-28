#!/bin/bash
# SDXL 一键端到端出图验收：提交 sdxl_t2i.json → 轮询 /history → 校验 PNG
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PORT="${COMFY_PORT:-8189}"
BASE="http://127.0.0.1:$PORT"
WORKSPACE_DIR="${WORKSPACE_DIR:-$(cd "$ROOT/../.." && pwd)}"
PYTHON_BIN="${PYTHON_BIN:-$WORKSPACE_DIR/venv-sdxl/bin/python}"
[ -x "$PYTHON_BIN" ] || PYTHON_BIN="$(command -v python3)"
"$PYTHON_BIN" "$ROOT/acceptance/check_sdxl.py" --base "$BASE" --workflow "$ROOT/assets/workflows/sdxl_t2i.json"
