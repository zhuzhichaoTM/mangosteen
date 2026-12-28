#!/bin/bash
# CosyVoice3 一键复刻 · 日志与通用工具

log()  { echo "[cosyvoice3] $*"; }
info() { log "$*"; }
ok()   { log "[OK] $*"; }
warn() { log "[WARN] $*" >&2; }
err()  { log "[ERR] $*" >&2; }
fatal() { err "$*"; exit 1; }
ensure_dir() { local d; for d in "$@"; do mkdir -p "$d" || fatal "创建目录失败: $d"; done; }
record_manifest() { echo "$*" >> "$MANIFEST_FILE"; }
