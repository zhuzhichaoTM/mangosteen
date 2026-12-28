#!/bin/bash
wait_cosyvoice3_ready() {
    local i=0 max="${1:-420}"
    log "等待 CosyVoice3 :$AUDIO_PORT 就绪（最多 ${max}s，含首次模型加载）..."
    while [ "$i" -lt "$max" ]; do
        if curl -sf --max-time 3 "http://127.0.0.1:$AUDIO_PORT/health" >/dev/null 2>&1; then
            ok "CosyVoice3 :$AUDIO_PORT 已就绪（等待 ${i}s）"
            return 0
        fi
        sleep 3; i=$((i + 3))
    done
    fatal "CosyVoice3 :$AUDIO_PORT 在 ${max}s 内未就绪，请检查 $LOG_DIR/install.log"
}

check_main() {
    info "========== V0~V3 静态与服务验收 =========="
    wait_cosyvoice3_ready 420
    local body
    body="$(curl -sf --max-time 10 "http://127.0.0.1:$AUDIO_PORT/health")"
    echo "$body" | "$PYTHON_BIN" -c 'import json,sys;d=json.load(sys.stdin);assert d.get("status")=="ok",d;print("[cosyvoice3][OK] health:",d)'
    [ -d "$AUDIO_MODEL_DIR" ] || fatal "模型目录不可用：$AUDIO_MODEL_DIR"
    ok "健康检查与权重目录校验通过"
}
