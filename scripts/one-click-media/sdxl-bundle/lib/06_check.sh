#!/bin/bash
# V0~V3 静态与服务验收

wait_sdxl_ready() {
    local i=0 max="${1:-240}"
    log "等待 ComfyUI :$COMFY_PORT 就绪（最多 ${max}s）..."
    while [ "$i" -lt "$max" ]; do
        if curl -sf --max-time 3 "http://127.0.0.1:$COMFY_PORT/system_stats" >/dev/null 2>&1; then
            ok "ComfyUI :$COMFY_PORT 已就绪（等待 ${i}s）"
            return 0
        fi
        sleep 3; i=$((i + 3))
    done
    fatal "ComfyUI :$COMFY_PORT 在 ${max}s 内未就绪，请检查 $LOG_DIR/install.log"
}

check_main() {
    info "========== V0~V3 静态与服务验收 =========="
    wait_sdxl_ready 240
    curl -sf --max-time 90 "http://127.0.0.1:$COMFY_PORT/object_info" -o "$LOG_DIR/object_info.json" \
        || fatal "无法获取 /object_info"
    "$PYTHON_BIN" - "$LOG_DIR/object_info.json" <<'PY'
import json, sys
d = json.load(open(sys.argv[1], encoding="utf-8"))
must = ["CheckpointLoaderSimple", "CLIPTextEncode", "EmptyLatentImage",
        "KSampler", "VAEDecode", "SaveImage", "LoadImage", "VAEEncode"]
missing = [k for k in must if k not in d]
print(f"[sdxl] 注册节点总数: {len(d)}；标准节点缺失: {missing}")
if missing:
    raise SystemExit(1)
PY
    [ -s "$COMFY_DIR/models/checkpoints/sd_xl_base_1.0.safetensors" ] \
        || fatal "SDXL 主权重软链缺失或为空：$COMFY_DIR/models/checkpoints/sd_xl_base_1.0.safetensors"
    ok "节点注册与权重软链校验通过"
}
