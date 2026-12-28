#!/bin/bash
# L1 依赖：pip-freeze 固定版本，保留基础镜像 torch/CUDA ABI

deps_main() {
    info "========== L1 依赖准备 =========="
    if [ "$INSTALL_SYSTEM_PACKAGES" = "1" ]; then
        apt-get update -qq && DEBIAN_FRONTEND=noninteractive apt-get install -y -qq \
            git curl ca-certificates build-essential libgl1 libglib2.0-0 || fatal "系统包安装失败"
    fi
    ensure_dir "$LOG_DIR"
    local freeze="$ASSETS_DIR/pip-freeze.txt"
    [ -f "$freeze" ] || fatal "缺少冻结依赖清单：$freeze"
    local filtered="$LOG_DIR/qwen-edit-pip-freeze.txt"
    grep -vE '^[[:space:]]*(torch==|torchvision==|torchaudio==|triton==|xformers==|sageattention==|nvidia-)' \
        "$freeze" > "$filtered" || true
    if [ -s "$filtered" ]; then
        log "安装 $(wc -l < "$filtered") 个固定版本包"
        "$PYTHON_BIN" -m pip install --no-cache-dir --extra-index-url "$PIP_EXTRA_INDEX" -r "$filtered" \
            || fatal "pip 依赖安装失败，详见 $LOG_DIR/install.log"
    fi
    ok "Python 冻结依赖就绪（保留基础镜像 torch ABI）"
    record_manifest "DEPS $(wc -l < "$filtered") packages"
}
