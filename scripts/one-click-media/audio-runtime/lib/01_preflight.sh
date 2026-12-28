#!/bin/bash
preflight_base() {
    info "========== V0 基础门禁 =========="
    [ -x "$PYTHON_BIN" ] || fatal "Python 解释器不可用：$PYTHON_BIN"
    "$PYTHON_BIN" -c 'import torch' || fatal "torch 未就绪（请使用预装 torch 的平台镜像）"
    command -v ffmpeg >/dev/null 2>&1 || warn "ffmpeg 不可用：TTS 仅能输出 wav"
    local free_gib
    free_gib="$(df -Pk "$WORKSPACE_DIR" | awk 'NR==2{printf "%d", $4/1024/1024}')"
    [ "${free_gib:-0}" -ge 5 ] || fatal "可写磁盘不足 5 GiB：$WORKSPACE_DIR"
    ok "Python=$PYTHON_BIN task=$AUDIO_TASK backend=$AUDIO_BACKEND 预检通过"
    record_manifest "PREFLIGHT python=$PYTHON_BIN task=$AUDIO_TASK"
}
