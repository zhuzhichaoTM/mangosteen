#!/bin/bash
# L5 启停服务：独立目录 / 8191 端口 / 独立启停脚本，与 H3/SDXL/Z-Image/音频零交叉

services_main() {
    info "========== L5 启停服务 =========="
    ensure_dir "$START_D"
    local qi_dong="$START_D/YYZS_qi_dong.sh"
    local guan_bi="$WORKSPACE_DIR/qwen-edit-guan-bi.sh"
    cat > "$qi_dong" <<EOF
#!/usr/bin/env bash
set -e
# 仅启本 bundle 的 ComfyUI-qwen-edit；--lowvram 在 24G 卡上把文本编码器及时卸载后再加载 DiT
exec "$PYTHON_BIN" "$COMFY_DIR/main.py" --listen 0.0.0.0 --port $COMFY_PORT --lowvram
EOF
    cat > "$guan_bi" <<EOF
#!/usr/bin/env bash
# 仅清理本 bundle：$COMFY_DIR/main.py 与 $COMFY_PORT
PIDS=''
if [ -f "$WORKSPACE_DIR/comfyui-$COMFY_PORT.pid" ]; then
    Q=\$(cat "$WORKSPACE_DIR/comfyui-$COMFY_PORT.pid" 2>/dev/null || true)
    [ -n "\$Q" ] && kill -0 "\$Q" 2>/dev/null && PIDS="\$PIDS \$Q"
fi
for p in \$(pgrep -f '$COMFY_DIR/main.py.*--port $COMFY_PORT' 2>/dev/null); do PIDS="\$PIDS \$p"; done
PIDS=\$(printf '%s\n' \$PIDS | sort -u)
if [ -n "\$PIDS" ]; then kill -TERM \$PIDS 2>/dev/null || true; sleep 3; kill -KILL \$PIDS 2>/dev/null || true; fi
echo stopped
EOF
    chmod +x "$qi_dong" "$guan_bi"
    ok "启停脚本就绪（独立）：$qi_dong / $guan_bi（端口 $COMFY_PORT）"
    record_manifest "SERVICES port=$COMFY_PORT isolate=comfyui-qwen-edit preserve=$PRESERVE_PLATFORM_SERVICES"
}
