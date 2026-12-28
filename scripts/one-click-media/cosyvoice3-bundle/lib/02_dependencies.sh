#!/bin/bash
# L1 依赖：隔离 venv 内固定 CosyVoice3 依赖，绝不污染基础镜像或其它音频部署

deps_main() {
    info "========== L1 依赖准备 =========="
    if [ "$INSTALL_SYSTEM_PACKAGES" = "1" ]; then
        apt-get update -qq && DEBIAN_FRONTEND=noninteractive apt-get install -y -qq \
            git curl ca-certificates build-essential libsndfile1 || fatal "系统包安装失败"
    fi
    ensure_dir "$LOG_DIR" "$RUNTIME_DIR"

    # 与 CosyVoice3-API Dockerfile 对齐：transformers 4.51.3 / numpy 1.26.4
    # 其余 torch/CUDA 由 --system-site-packages 继承，不重装 torch。
    local freeze="$ASSETS_DIR/pip-freeze.txt"
    [ -f "$freeze" ] || fatal "缺少冻结依赖清单：$freeze"
    local filtered="$LOG_DIR/cosyvoice3-pip-freeze.txt"
    grep -vE '^[[:space:]]*(torch==|torchvision==|torchaudio==|triton==|nvidia-)' "$freeze" > "$filtered" || true
    "$PYTHON_BIN" -m pip install --no-cache-dir --extra-index-url "$PIP_EXTRA_INDEX" -r "$filtered" \
        || fatal "CosyVoice3 依赖安装失败，详见 $LOG_DIR/install.log"

    # CosyVoice 官方推理框架（精确 commit + Matcha-TTS 子模块）
    local cv="$RUNTIME_DIR/CosyVoice"
    if [ -f "$cv/cosyvoice/cli/cosyvoice.py" ] && \
       [ "$(git -C "$cv" rev-parse HEAD 2>/dev/null || true)" = "$COSYVOICE_COMMIT" ]; then
        ok "CosyVoice 框架已就位 @ ${COSYVOICE_COMMIT:0:8}"
    else
        warn "部署 CosyVoice 框架 @ ${COSYVOICE_COMMIT:0:8}（首次约需 1~3 分钟）"
        rm -rf "$cv"
        mkdir -p "$cv"
        git -C "$cv" init -q
        git -C "$cv" remote add origin "$COSYVOICE_REPO"
        git -C "$cv" fetch --depth 1 -q origin "$COSYVOICE_COMMIT" \
            || fatal "拉取 CosyVoice commit 失败：$COSYVOICE_COMMIT"
        git -C "$cv" checkout -q FETCH_HEAD \
            || fatal "checkout CosyVoice commit 失败"
        git -C "$cv" submodule update --init --recursive --depth 1 -q \
            || fatal "拉取 Matcha-TTS 子模块失败"
    fi
    # 基础镜像自带 torch 2.13.0+cu132 与配套 torchaudio；x-transformers 等
    # 传递依赖可能把另一版本 torch 装进 venv，导致 libtorchaudio.so 出现
    # undefined symbol。统一清除 venv 内 torch 栈，继承基础镜像的配套版本。
    "$PYTHON_BIN" -m pip uninstall -y torch torchvision torchaudio torchcodec >/dev/null 2>&1 || true
    "$PYTHON_BIN" -m pip freeze > "$LOG_DIR/resolved-pip-freeze.txt"
    ok "CosyVoice3 运行时依赖就绪（实际版本已固化到 $LOG_DIR/resolved-pip-freeze.txt）"
    record_manifest "DEPS cosyvoice=$COSYVOICE_COMMIT"
}
