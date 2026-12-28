#!/bin/bash
# L3/L4 权重软链与资产：只读 /model 共享卷，零下载复用

link_shared_dir() {
    local name="$1" src="$2"
    local dst="$COMFY_DIR/models/$name"
    [ -d "$src" ] || return 0
    if [ -L "$dst" ]; then
        [ "$(readlink "$dst")" = "$src" ] && return 0
        rm -f "$dst"
    elif [ -d "$dst" ]; then
        warn "跳过已存在实体目录：$dst"
        return 0
    fi
    ln -s "$src" "$dst" && ok "软链 $name -> $src"
}

link_sdxl_checkpoint() {
    ensure_dir "$COMFY_DIR/models/checkpoints"
    local dst="$COMFY_DIR/models/checkpoints/sd_xl_base_1.0.safetensors"
    local src="" repo f
    if [ -n "$SHARED_MODEL_FILE" ] && [ -s "$SHARED_MODEL_FILE" ]; then
        src="$SHARED_MODEL_FILE"
    else
        for repo in $SHARED_SDXL_REPOS; do
            [ -f "$repo/sd_xl_base_1.0.safetensors" ] && { src="$repo/sd_xl_base_1.0.safetensors"; break; }
            f="$(find "$repo" -maxdepth 2 -name '*sdxl*base*.safetensors' -size +0c -print -quit 2>/dev/null || true)"
            [ -n "$f" ] && { src="$f"; break; }
        done
    fi
    [ -n "$src" ] || fatal "未找到 SDXL 主权重 sd_xl_base_1.0.safetensors（请确认 /model 共享卷已挂载）"
    if [ -L "$dst" ]; then
        [ "$(readlink "$dst")" = "$src" ] && { ok "复用已有软链：$dst"; return 0; }
        rm -f "$dst"
    elif [ -f "$dst" ]; then
        ok "已有实体权重：$dst"; return 0
    fi
    ln -s "$src" "$dst" && ok "主权重软链：$dst -> $src"
    record_manifest "MODEL sd_xl_base_1.0.safetensors $src"
}

models_main() {
    info "========== L3 权重软链与资产 =========="
    ensure_dir "$COMFY_DIR/models" "$COMFY_DIR/input" "$COMFY_DIR/output" "$COMFY_DIR/user/default/workflows"
    local d
    # checkpoints 必须保持 workdir 内实体目录：主权重软链要写入其中，
    # 若把整个目录链到只读 /model/comfyui/models/checkpoints 会写共享卷失败。
    for d in diffusion_models loras controlnet vae text_encoders upscale_models embeddings clip clip_vision style_models; do
        if [ "$SKIP_MODEL_DOWNLOAD" != "1" ]; then
            link_shared_dir "$d" "$SHARED_COMFY_MODELS/$d"
        fi
    done
    if [ "$SKIP_MODEL_DOWNLOAD" != "1" ]; then
        link_sdxl_checkpoint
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
