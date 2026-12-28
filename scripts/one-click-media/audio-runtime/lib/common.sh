#!/bin/bash
log()  { echo "[audio] $*"; }
info() { log "$*"; }
ok()   { echo "[audio][OK] $*"; }
warn() { echo "[audio][WARN] $*" >&2; }
err()  { echo "[audio][ERR] $*" >&2; }
fatal() { err "$*"; exit 1; }
ensure_dir() { local d; for d in "$@"; do mkdir -p "$d" || fatal "创建目录失败: $d"; done; }
record_manifest() { echo "$*" >> "$MANIFEST_FILE"; }
