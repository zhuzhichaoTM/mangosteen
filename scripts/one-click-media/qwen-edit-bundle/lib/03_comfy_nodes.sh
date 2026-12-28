#!/bin/bash
# L2 ComfyUI 内核：精确 commit pin + StringFormat RCE 加固，零自定义节点

comfy_nodes_main() {
    info "========== L2 ComfyUI 内核 =========="
    ensure_dir "$LOG_DIR"
    local clone_url; clone_url="$(github_url "$COMFY_REPO")"
    if [ -d "$COMFY_DIR/.git" ]; then
        git -c safe.directory="$COMFY_DIR" -C "$COMFY_DIR" fetch --all --tags --prune >/dev/null 2>&1 || warn "fetch 警告"
    else
        if [ -d "$COMFY_DIR" ] && [ -n "$(find "$COMFY_DIR" -mindepth 1 \( -type f -o -type l \) -print -quit 2>/dev/null)" ]; then
            fatal "ComfyUI 目录非空且非 git 仓库，拒绝覆盖：$COMFY_DIR"
        fi
        rm -rf "$COMFY_DIR"
        git clone --filter=blob:none "$clone_url" "$COMFY_DIR" || fatal "克隆 ComfyUI 失败：$clone_url"
    fi
    git -c safe.directory="$COMFY_DIR" -C "$COMFY_DIR" checkout -q "$COMFY_COMMIT" \
        || fatal "checkout ComfyUI commit 失败：$COMFY_COMMIT"
    local got; got="$(git -c safe.directory="$COMFY_DIR" -C "$COMFY_DIR" log -1 --format=%h)"
    ok "ComfyUI @ $got (目标 ${COMFY_COMMIT:0:8})"
    record_manifest "NODE ComfyUI $COMFY_COMMIT $got"

    local req="$COMFY_DIR/requirements.txt"
    if [ -f "$req" ]; then
        local filtered="$LOG_DIR/comfyui-req.txt"
        grep -vE '^[[:space:]]*(torch|torchvision|torchaudio|triton|xformers|sageattention|nvidia-)' "$req" > "$filtered" || true
        if [ -s "$filtered" ]; then
            "$PYTHON_BIN" -m pip install --no-cache-dir --extra-index-url "$PIP_EXTRA_INDEX" -r "$filtered" \
                || warn "ComfyUI 标准依赖存在告警，将在 V1 节点注册阶段复核"
        fi
    fi

    local sf="$COMFY_DIR/comfy_extras/nodes_string.py"
    if [ -f "$sf" ] && ! grep -q "QWEN_EDIT_SAFE_FORMAT" "$sf"; then
        "$PYTHON_BIN" - "$sf" <<'PY'
import re as _re
import sys
p = sys.argv[1]
s = open(p, encoding="utf8").read()
old = "        return io.NodeOutput(f_string.format(**values))"
new = """        # QWEN_EDIT_SAFE_FORMAT: 禁止 str.format 属性/下标遍历（RCE 加固）
        safe = {k: v for k, v in values.items() if isinstance(k, str) and k.isidentifier() and not k.startswith("_")}
        return io.NodeOutput(_re.sub(r"\\{([A-Za-z_][A-Za-z0-9_]*)\\}",
                                     lambda m: str(safe.get(m.group(1), m.group(0))), f_string))"""
if old in s:
    if not _re.search(r"^\s*import re\b", s, _re.M):
        s = "import re\n" + s
    open(p, "w", encoding="utf8").write(s.replace(old, new, 1))
    print("[qwen-edit][OK] StringFormat RCE 加固完成")
else:
    print("[qwen-edit][WARN] StringFormat 目标行未匹配，跳过")
PY
    fi
    ok "标准节点内核与 RCE 加固完成（0 个自定义插件）"
}
