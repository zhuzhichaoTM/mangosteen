#!/bin/bash
app_main() {
    info "========== L2 音频应用校验 =========="
    [ -s "$ASSETS_DIR/audio_server.py" ] || fatal "缺少 audio_server.py"
    "$PYTHON_BIN" -m py_compile "$ASSETS_DIR/audio_server.py" \
        || fatal "audio_server.py 语法校验失败"
    ok "OpenAI 兼容服务代码就位"
    record_manifest "APP $ASSETS_DIR/audio_server.py"
}
