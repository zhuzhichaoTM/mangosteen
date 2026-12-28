#!/bin/bash
# V0~V3 静态与服务验收

wait_zimage_ready() {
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
    wait_zimage_ready 240
    curl -sf --max-time 90 "http://127.0.0.1:$COMFY_PORT/object_info" -o "$LOG_DIR/object_info.json" \
        || fatal "无法获取 /object_info"
    "$PYTHON_BIN" - "$LOG_DIR/object_info.json" <<'PY'
import json, sys
d = json.load(open(sys.argv[1], encoding="utf-8"))
must = ["UNETLoader", "CLIPLoader", "VAELoader", "CLIPTextEncode",
        "ConditioningZeroOut", "ModelSamplingAuraFlow", "EmptySD3LatentImage",
        "KSampler", "VAEDecode", "SaveImage"]
missing = [k for k in must if k not in d]
print(f"[zimage] 注册节点总数: {len(d)}；关键节点缺失: {missing}")
if missing:
    raise SystemExit(1)
PY
    [ -s "$COMFY_DIR/models/diffusion_models/z_image_turbo_bf16.safetensors" ] \
        || fatal "缺失 DiT 软链：$COMFY_DIR/models/diffusion_models/z_image_turbo_bf16.safetensors"
    [ -s "$COMFY_DIR/models/text_encoders/qwen_3_4b.safetensors" ] \
        || fatal "缺失文本编码器软链：$COMFY_DIR/models/text_encoders/qwen_3_4b.safetensors"
    [ -s "$COMFY_DIR/models/vae/ae.safetensors" ] \
        || fatal "缺失 VAE 软链：$COMFY_DIR/models/vae/ae.safetensors"
    ok "节点注册与权重软链校验通过"
}
