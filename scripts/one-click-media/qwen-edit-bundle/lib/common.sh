#!/bin/bash
# qwen-image-edit-2511 一键复刻 · 日志与通用工具

log()  { echo "[qwen-edit] $*"; }
info() { log "$*"; }
ok()   { log "[OK] $*"; }
warn() { log "[WARN] $*" >&2; }
err()  { log "[ERR] $*" >&2; }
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
