#!/bin/bash
# 权重软链：探测 /model 只读共享卷，命中即零下载复用

models_main() {
    info "========== L3 权重软链 =========="
    ensure_dir "$MODELS_DIR"
    local shared="" repo candidate f
    if [ -n "$AUDIO_MODEL_DIR" ] && [ -d "$AUDIO_MODEL_DIR" ]; then
        shared="$AUDIO_MODEL_DIR"
    else
        for repo in "/model/ModelScope/$AUDIO_REPO" "/model/HuggingFace/$AUDIO_REPO" "/model/Sinapisai/$AUDIO_REPO"; do
            [ -d "$repo" ] || continue
            f="$(find "$repo" -maxdepth 1 -type f \( -name 'model.bin' -o -name 'model.pt' -o -name 'pytorch_model.bin' -o -name '*.onnx' -o -name '*.safetensors' \) -size +0c -print -quit 2>/dev/null || true)"
            if [ -n "$f" ]; then shared="$repo"; break; fi
        done
    fi
    [ -n "$shared" ] || fatal "未找到共享权重 $AUDIO_REPO（请确认 /model 已挂载或手动设置 AUDIO_MODEL_DIR）"
    # 单次部署只服务一个模型，统一落为 active 软链，引擎 start 无需感知仓库名
    local dst="$MODELS_DIR/active"
    if [ -L "$dst" ]; then
        [ "$(readlink "$dst")" = "$shared" ] || { rm -f "$dst"; ln -s "$shared" "$dst"; }
    elif [ -e "$dst" ]; then
        warn "目标已存在实体目录，保留：$dst"
    else
        ln -s "$shared" "$dst"
    fi
    printf '%s\n' "$shared" > "$WORKSPACE_DIR/.audio-model.done"
    ok "权重软链：$dst -> $shared"
    record_manifest "MODEL $AUDIO_MODEL_ID $shared"
}
