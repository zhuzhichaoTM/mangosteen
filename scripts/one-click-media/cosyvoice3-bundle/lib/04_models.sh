#!/bin/bash
# L3 权重核验：公开卷只读复用 / 私有卷提权本地拷贝，绝不写 /model、绝不联网下载

models_main() {
    info "========== L3 权重核验 =========="
    [ "$SKIP_MODEL_DOWNLOAD" = "1" ] && { warn "跳过权重核验"; return 0; }
    local d="${AUDIO_MODEL_DIR:-$SHARED_COSYVOICE_REPO}"
    [ -d "$d" ] || fatal "未找到 CosyVoice3 共享权重目录：$d"
    local must="cosyvoice3.yaml llm.pt flow.pt hift.pt speech_tokenizer_v3.onnx campplus.onnx"
    local f
    for f in $must; do
        [ -s "$d/$f" ] || fatal "CosyVoice3 权重缺失：$d/$f"
    done
    [ -s "$d/CosyVoice-BlankEN/model.safetensors" ] \
        || fatal "CosyVoice3 LLM 权重缺失：$d/CosyVoice-BlankEN/model.safetensors"
    export AUDIO_MODEL_DIR="$d"
    printf '%s\n' "$d" > "$WORKSPACE_DIR/.cosyvoice3-model-$AUDIO_PORT.done"
    ok "权重核验通过（零下载复用）：$d"
    record_manifest "MODEL $AUDIO_MODEL_ID $d"
}
