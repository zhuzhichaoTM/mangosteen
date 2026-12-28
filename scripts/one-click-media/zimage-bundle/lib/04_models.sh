#!/bin/bash
# L3 权重软链：Comfy-Org/z_image_turbo 官方拆包文件，只读 /model 零下载复用

ensure_model_dirs() {
    ensure_dir "$COMFY_DIR/models" "$COMFY_DIR/input" "$COMFY_DIR/output" "$COMFY_DIR/user/default/workflows"
    local d
    # 必须保持 workdir 内实体目录：逐文件软链写不进只读的 /model/comfyui/models/*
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
    local r="$SHARED_ZIMAGE_REPO"
    [ -d "$r" ] || fatal "未找到 Z-Image-Turbo 共享权重仓库：$r"
    link_file "$r/split_files/diffusion_models/z_image_turbo_bf16.safetensors" \
              "$COMFY_DIR/models/diffusion_models/z_image_turbo_bf16.safetensors"
    link_file "$r/split_files/text_encoders/qwen_3_4b.safetensors" \
              "$COMFY_DIR/models/text_encoders/qwen_3_4b.safetensors"
    link_file "$r/split_files/vae/ae.safetensors" \
              "$COMFY_DIR/models/vae/ae.safetensors"
    if [ -s "$r/split_files/loras/z_image_turbo_distill_patch_lora_bf16.safetensors" ]; then
        link_file "$r/split_files/loras/z_image_turbo_distill_patch_lora_bf16.safetensors" \
                  "$COMFY_DIR/models/loras/z_image_turbo_distill_patch_lora_bf16.safetensors"
    fi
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
