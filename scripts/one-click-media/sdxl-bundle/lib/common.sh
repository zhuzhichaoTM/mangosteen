#!/bin/bash
# 通用日志与工具函数

log()  { echo "[sdxl] $*"; }
info() { log "$*"; }
ok()   { echo "[sdxl][OK] $*"; }
warn() { echo "[sdxl][WARN] $*" >&2; }
err()  { echo "[sdxl][ERR] $*" >&2; }
fatal() { err "$*"; exit 1; }
ensure_dir() { local d; for d in "$@"; do mkdir -p "$d" || fatal "创建目录失败: $d"; done; }
record_manifest() { echo "$*" >> "$MANIFEST_FILE"; }
github_url() {
    local u="$1"
    if [ -n "$GITHUB_MIRROR" ]; then
        echo "${GITHUB_MIRROR%/}/${u#https://github.com/}"
    else
        echo "$u"
    fi
}
