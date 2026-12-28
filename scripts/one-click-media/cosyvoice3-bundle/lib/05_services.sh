#!/bin/bash
services_main() {
    info "========== L4 启停服务 =========="
    ensure_dir "$LOG_DIR"
    local app_dir="$RUNTIME_DIR/app"
    local cv="$RUNTIME_DIR/CosyVoice"
    local start_sh="$WORKSPACE_DIR/audio_qi_dong_$AUDIO_PORT.sh"
    local stop_sh="$WORKSPACE_DIR/audio_guan_bi_$AUDIO_PORT.sh"
    cat > "$start_sh" <<EOF
#!/usr/bin/env bash
set -e
export AUDIO_TASK="$AUDIO_TASK"
export AUDIO_BACKEND="$AUDIO_BACKEND"
export MODEL_DIR="$AUDIO_MODEL_DIR"
export COSYVOICE_ASSET="$cv/asset"
export FP16=true
export PYTHONPATH="$app_dir:$cv:$cv/third_party/Matcha-TTS\${PYTHONPATH:+:\$PYTHONPATH}"
exec "$PYTHON_BIN" -m uvicorn cosyvoice3_server:app --host 0.0.0.0 --port $AUDIO_PORT
EOF
    cat > "$stop_sh" <<EOF
#!/usr/bin/env bash
# 仅清理 $AUDIO_PORT 上的 CosyVoice3 服务进程，不触碰 8080/8188/8189/8888/8889
PIDS=''
for p in \$(pgrep -f '[c]osyvoice3_server:app.*--port $AUDIO_PORT' 2>/dev/null); do PIDS="\$PIDS \$p"; done
if [ -f "$WORKSPACE_DIR/audio-$AUDIO_PORT.pid" ]; then
    Q=\$(cat "$WORKSPACE_DIR/audio-$AUDIO_PORT.pid" 2>/dev/null || true)
    [ -n "\$Q" ] && kill -0 "\$Q" 2>/dev/null && PIDS="\$PIDS \$Q"
fi
PIDS=\$(printf '%s\n' \$PIDS | sort -u)
if [ -n "\$PIDS" ]; then kill -TERM \$PIDS 2>/dev/null || true; sleep 3; kill -KILL \$PIDS 2>/dev/null || true; fi
echo stopped
EOF
    chmod +x "$start_sh" "$stop_sh"
    ok "启停脚本就绪（独立）：$start_sh / $stop_sh"
    record_manifest "SERVICES port=$AUDIO_PORT isolate=cosyvoice3-runtime"
}
