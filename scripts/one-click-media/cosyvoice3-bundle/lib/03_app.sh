#!/bin/bash
app_main() {
    info "========== L2 应用校验 =========="
    ensure_dir "$RUNTIME_DIR/app"
    [ -s "$ASSETS_DIR/cosyvoice3_server.py" ] || fatal "缺少 cosyvoice3_server.py"
    cp -f "$ASSETS_DIR/cosyvoice3_server.py" "$RUNTIME_DIR/app/cosyvoice3_server.py"
    "$PYTHON_BIN" -m py_compile "$RUNTIME_DIR/app/cosyvoice3_server.py" \
        || fatal "cosyvoice3_server.py 语法校验失败"
    ok "OpenAI 兼容 CosyVoice3 服务代码就位"
    record_manifest "APP $RUNTIME_DIR/app/cosyvoice3_server.py"
}
