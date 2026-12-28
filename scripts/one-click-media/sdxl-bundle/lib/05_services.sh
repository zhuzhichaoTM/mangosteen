#!/bin/bash
# L5 启停服务：8188 精确管理，保留平台既有 8888/8889

services_main() {
    info "========== L5 启停服务 =========="
    ensure_dir "$START_D"
    local qi_dong="$START_D/YYZS_qi_dong.sh"
    local guan_bi="$WORKSPACE_DIR/guan_bi.sh"
    cat > "$qi_dong" <<EOF
#!/usr/bin/env bash
set -e
# PRESERVE_PLATFORM_SERVICES=1：不触碰平台 JupyterLab :8888 / FileBrowser :8889
exec "$PYTHON_BIN" "$COMFY_DIR/main.py" --listen 0.0.0.0 --port $COMFY_PORT
EOF
    cat > "$guan_bi" <<EOF
#!/usr/bin/env bash
# 仅清理 8188 LISTEN inode 与本 workdir 的 main.py，不触碰 8080/8000/8888/8889
PIDS=''
for p in \$(pgrep -f '[m]ain.py.*--port $COMFY_PORT' 2>/dev/null); do PIDS="\$PIDS \$p"; done
if [ -f "$WORKSPACE_DIR/comfyui-$COMFY_PORT.pid" ]; then
    Q=\$(cat "$WORKSPACE_DIR/comfyui-$COMFY_PORT.pid" 2>/dev/null || true)
    [ -n "\$Q" ] && kill -0 "\$Q" 2>/dev/null && PIDS="\$PIDS \$Q"
fi
PIDS=\$(printf '%s\n' \$PIDS | sort -u)
if [ -n "\$PIDS" ]; then kill -TERM \$PIDS 2>/dev/null || true; sleep 3; kill -KILL \$PIDS 2>/dev/null || true; fi
echo stopped
EOF
    chmod +x "$qi_dong" "$guan_bi"
    ok "启停脚本就绪：$qi_dong / $guan_bi"
    record_manifest "SERVICES port=$COMFY_PORT preserve=$PRESERVE_PLATFORM_SERVICES"
}
