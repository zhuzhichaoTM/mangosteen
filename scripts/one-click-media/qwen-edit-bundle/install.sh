#!/bin/bash
# ============================================================
# Qwen-Image-Edit-2511 ComfyUI 一键复刻安装脚本
# 镜像：compshareImage-1t1vuerl80np；权重：/model 只读共享卷零下载
# 用法：bash install.sh [--skip-models] [--no-auto-start] [--check-only] [--accept]
# ============================================================
set -euo pipefail
SCRIPT_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
export SCRIPT_ROOT

RUN_ACCEPT=0
CHECK_ONLY=0
while [ "$#" -gt 0 ]; do
    case "$1" in
        --skip-models)   export SKIP_MODEL_DOWNLOAD=1 ;;
        --no-auto-start) export AUTO_START=0 ;;
        --check-only)    CHECK_ONLY=1 ;;
        --accept)        RUN_ACCEPT=1 ;;
        -h|--help)
            echo "用法: bash install.sh [--skip-models] [--no-auto-start] [--check-only] [--accept]"
            exit 0 ;;
        *) echo "未知参数: $1" >&2; exit 1 ;;
    esac
    shift
done

# shellcheck source=lib/config.sh
source "$SCRIPT_ROOT/lib/config.sh"
# shellcheck source=lib/common.sh
source "$SCRIPT_ROOT/lib/common.sh"
# shellcheck source=lib/01_preflight.sh
source "$SCRIPT_ROOT/lib/01_preflight.sh"
# shellcheck source=lib/02_dependencies.sh
source "$SCRIPT_ROOT/lib/02_dependencies.sh"
# shellcheck source=lib/03_comfy_nodes.sh
source "$SCRIPT_ROOT/lib/03_comfy_nodes.sh"
# shellcheck source=lib/04_models.sh
source "$SCRIPT_ROOT/lib/04_models.sh"
# shellcheck source=lib/05_services.sh
source "$SCRIPT_ROOT/lib/05_services.sh"
# shellcheck source=lib/06_check.sh
source "$SCRIPT_ROOT/lib/06_check.sh"

ensure_dir "$LOG_DIR"
exec > >(tee -a "$LOG_DIR/install.log") 2>&1
echo "============================================================"
echo " SDXL Base 一键复刻 | WORKSPACE_DIR=$WORKSPACE_DIR"
echo " COMFY_DIR=$COMFY_DIR | PYTHON_BIN=$PYTHON_BIN"
echo "============================================================"

if [ "$CHECK_ONLY" = "1" ]; then
    check_main
    exit 0
fi

preflight_base
deps_main
comfy_nodes_main
models_main
services_main
if [ "$AUTO_START" = "1" ]; then
    check_main
fi
ok "安装完成！ComfyUI: http://127.0.0.1:$COMFY_PORT/"
if [ "$RUN_ACCEPT" = "1" ]; then
    bash "$SCRIPT_ROOT/acceptance/run_acceptance.sh"
fi
