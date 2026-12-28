#!/bin/bash
# L3 权重软链：官方 ComfyUI 重打包 Qwen-Image-Edit-2511 + Qwen2.5-VL-7B fp8 + qwen_image_vae

ensure_model_dirs() {
    ensure_dir "$COMFY_DIR/models" "$COMFY_DIR/input" "$COMFY_DIR/output" "$COMFY_DIR/user/default/workflows"
    local d
    for d in diffusion_models text_encoders vae loras clip clip_vision controlnet upscale_models embeddings; do
        ensure_dir "$COMFY_DIR/models/$d"
    done
}

link_file() {
    local src="$1" dst="$2"
    [ -s "$src" ] || fatal "共享卷缺少必需权重：$src"
    if [ -L "$dst" ]; then
        [ "$(readlink "$dst")" = "$src" ] && { ok "复用软链：$(basename "$dst")"; return 0; }
        rm -f "$dst"
    elif [ -e "$dst" ]; then
        ok "已有实体权重：$dst"; return 0
    fi
    ln -s "$src" "$dst" && ok "软链 $(basename "$dst") -> $src"
    record_manifest "MODEL $(basename "$dst") $src"
}

models_main() {
    info "========== L3 权重软链与资产 =========="
    [ "$SKIP_MODEL_DOWNLOAD" = "1" ] && { warn "跳过权重软链"; return 0; }
    ensure_model_dirs
    local r="$SHARED_QWEN_EDIT_REPO" e="$SHARED_QWEN_IMAGE_REPO"
    [ -d "$r" ] || fatal "未找到 Qwen-Image-Edit 共享仓库：$r"
    [ -d "$e" ] || fatal "未找到 Qwen-Image 编码器共享仓库：$e"
    link_file "$r/split_files/diffusion_models/qwen_image_edit_2511_fp8mixed.safetensors" \
              "$COMFY_DIR/models/diffusion_models/qwen_image_edit_2511_fp8mixed.safetensors"
    link_file "$e/split_files/text_encoders/qwen_2.5_vl_7b_fp8_scaled.safetensors" \
              "$COMFY_DIR/models/text_encoders/qwen_2.5_vl_7b_fp8_scaled.safetensors"
    link_file "$e/split_files/vae/qwen_image_vae.safetensors" \
              "$COMFY_DIR/models/vae/qwen_image_vae.safetensors"
    local n=0 f
    for f in "$ASSETS_DIR/workflows"/*.json; do
        [ -f "$f" ] || continue
        cp -f "$f" "$COMFY_DIR/user/default/workflows/"
        n=$((n + 1))
    done
    cp -f "$ASSETS_DIR/comfy.settings.json" "$COMFY_DIR/user/default/comfy.settings.json"
    ok "已导入 $n 个工作流与 comfy.settings.json"
    record_manifest "ASSETS workflows=$n"
}
