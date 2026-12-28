#!/bin/bash
# V0 基础门禁：Python / torch / GPU / 磁盘

preflight_base() {
    info "========== V0 基础门禁 =========="
    [ -x "$PYTHON_BIN" ] || fatal "Python 解释器不可用：$PYTHON_BIN"
    "$PYTHON_BIN" -c 'import torch; assert torch.cuda.is_available(), "CUDA 不可用"' \
        || fatal "torch/CUDA 未就绪（请使用 compshareImage-1t1vuerl80np 镜像）"
    command -v git >/dev/null 2>&1 || fatal "缺少 git"
    command -v curl >/dev/null 2>&1 || fatal "缺少 curl"
    local free_gib
    free_gib="$(df -Pk "$WORKSPACE_DIR" | awk 'NR==2{printf "%d", $4/1024/1024}')"
    [ "${free_gib:-0}" -ge 10 ] || fatal "可写磁盘不足 10 GiB：$WORKSPACE_DIR"
    ok "Python=$PYTHON_BIN CPU/GPU 与磁盘预检通过（剩余 ${free_gib} GiB）"
    record_manifest "PREFLIGHT python=$PYTHON_BIN free_gib=$free_gib"
}
