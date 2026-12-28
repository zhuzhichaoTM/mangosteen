#!/bin/bash
deps_main() {
    info "========== L1 依赖准备 =========="
    if [ "$INSTALL_SYSTEM_PACKAGES" = "1" ]; then
        apt-get update -qq && DEBIAN_FRONTEND=noninteractive apt-get install -y -qq \
            curl ffmpeg ca-certificates build-essential libsndfile1 || fatal "系统包安装失败"
    fi
    ensure_dir "$LOG_DIR"
    local freeze="$ASSETS_DIR/pip-freeze.txt"
    [ -f "$freeze" ] || fatal "缺少冻结依赖清单：$freeze"
    local filtered="$LOG_DIR/audio-pip-freeze.txt"
    grep -vE '^[[:space:]]*(torch==|torchvision==|torchaudio==|triton==|nvidia-)' "$freeze" > "$filtered" || true
    "$PYTHON_BIN" -m pip install --no-cache-dir --extra-index-url "$PIP_EXTRA_INDEX" -r "$filtered" \
        || fatal "音频基础依赖安装失败，详见 $LOG_DIR/install.log"
    # 任务相关依赖：按 audio_task 懒装，避免 ASR 节点装 TTS 包
    if [ "$AUDIO_TASK" = "asr" ]; then
        "$PYTHON_BIN" -m pip install --no-cache-dir --extra-index-url "$PIP_EXTRA_INDEX" \
            faster-whisper soundfile \
            || fatal "faster-whisper / soundfile 安装失败"
    else
        "$PYTHON_BIN" -m pip install --no-cache-dir --extra-index-url "$PIP_EXTRA_INDEX" \
            kokoro soundfile \
            || fatal "kokoro / soundfile 安装失败"
    fi
    "$PYTHON_BIN" -m pip freeze > "$LOG_DIR/resolved-pip-freeze.txt"
    ok "音频运行时依赖就绪（实际版本已固化到 $LOG_DIR/resolved-pip-freeze.txt）"
    record_manifest "DEPS task=$AUDIO_TASK"
}
