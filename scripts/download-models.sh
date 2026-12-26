#!/usr/bin/env bash
# 一键下载 Mangosteen 当前支持的全部模型文件（aria2c 多连接 + 断点续传 + SHA256 强校验）。
#
# 清单来自 scripts/model-files.tsv，与 docs/MODEL-FILES-MANIFEST.md 同源；
# 文件落位与云端 workdir 一致（$DIR/models/...），可直接复用到 GPU 节点。
#
# 示例：
#   ./scripts/download-models.sh --list                      # 查看模型与体积统计
#   ./scripts/download-models.sh qwen4-35b-a3b               # 只下载指定模型
#   ./scripts/download-models.sh --optional --strata-done    # 含可选视觉/MTP 文件并写 Strata 完成标记
#   ./scripts/download-models.sh --dir ~/mangosteen-workdir  # 指定工作目录
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
MANIFEST="$SCRIPT_DIR/model-files.tsv"

DEFAULT_DIR="./mangosteen-workdir"
CONNECTIONS=16
SPLITS=16
MIN_SPLIT="16M"
MIRROR="hf-mirror.com"
DO_LIST=0
DO_TABLE=0
DRY_RUN=0
INCLUDE_OPTIONAL=0
INCLUDE_EXTERNAL=0
NO_VERIFY=0
STRATA_DONE=0
VERIFY_ONLY=0
FORCE=0
SELECTED=()

usage() {
  cat <<'EOF'
用法：./scripts/download-models.sh [选项] [model_id ...]

选项：
  --all               下载全部可下载模型（未指定 model_id 时的默认行为）
  --list              列出模型、文件数、体积统计后退出
  --table             输出模型文件 Markdown 表格后退出
  --dry-run           仅打印 aria2c 命令，不实际下载
  --verify-only       仅校验本地已下载文件的大小 / SHA256
  --dir DIR           本地工作目录（默认 ./mangosteen-workdir）
  --connections N     每服务器最大连接数（默认 16）
  --splits N          每文件分段数（默认 16）
  --min-split-size S  最小分片大小（默认 16M）
  --mirror MIRROR     hf-mirror.com（默认）| huggingface.co；失败自动回退另一源
  --optional          同时下载可选辅助文件（mmproj 视觉编码器 / MTP draft）
  --external          显示外挂共享卷模型（minimax-h3 等）的权重清单提示
  --strata-done       为 Strata 模型写 <file>.done（sha256 <hash>）完成标记
  --no-verify         跳过 SHA256 / 大小校验（不推荐）
  --force             已存在且校验通过的文件也重新下载
  -h, --help          显示帮助

示例：
  ./scripts/download-models.sh --list
  ./scripts/download-models.sh qwen4-35b-a3b qwen3.8-flash-next-125b
  ./scripts/download-models.sh --optional --strata-done --dir ~/mangosteen-workdir
EOF
}

while [ $# -gt 0 ]; do
  case "$1" in
    --all) ;;
    --list) DO_LIST=1 ;;
    --table) DO_TABLE=1 ;;
    --dry-run) DRY_RUN=1 ;;
    --verify-only) VERIFY_ONLY=1 ;;
    --optional) INCLUDE_OPTIONAL=1 ;;
    --external) INCLUDE_EXTERNAL=1 ;;
    --no-verify) NO_VERIFY=1 ;;
    --strata-done) STRATA_DONE=1 ;;
    --force) FORCE=1 ;;
    --dir) [ $# -ge 2 ] || { echo "✗ --dir 缺少参数" >&2; exit 2; }; DEFAULT_DIR="$2"; shift ;;
    --connections) [ $# -ge 2 ] || { echo "✗ --connections 缺少参数" >&2; exit 2; }; CONNECTIONS="$2"; shift ;;
    --splits) [ $# -ge 2 ] || { echo "✗ --splits 缺少参数" >&2; exit 2; }; SPLITS="$2"; shift ;;
    --min-split-size) [ $# -ge 2 ] || { echo "✗ --min-split-size 缺少参数" >&2; exit 2; }; MIN_SPLIT="$2"; shift ;;
    --mirror) [ $# -ge 2 ] || { echo "✗ --mirror 缺少参数" >&2; exit 2; }; MIRROR="$2"; shift ;;
    -h|--help) usage; exit 0 ;;
    -*) echo "✗ 未知选项：$1" >&2; usage >&2; exit 2 ;;
    *) SELECTED+=("$1") ;;
  esac
  shift
done

[ -f "$MANIFEST" ] || { echo "✗ 清单文件不存在：$MANIFEST" >&2; exit 1; }
case "$MIRROR" in
  hf-mirror.com) ALT_MIRROR="huggingface.co" ;;
  huggingface.co) ALT_MIRROR="hf-mirror.com" ;;
  *) echo "✗ --mirror 仅支持 hf-mirror.com 或 huggingface.co" >&2; exit 2 ;;
esac

WORKDIR="${DEFAULT_DIR%/}"
mkdir -p "$WORKDIR" 2>/dev/null || true

read_row() {
  local line="$1"
  IFS='|' read -r model_id engine repo file local_rel size_bytes sha256 role required strata_done <<< "$line"
}

human_size() {
  awk -v b="${1:-0}" 'BEGIN{ if(b<=0){print "-";exit} u="B"; while(b>=1024 && u!="GiB"){b/=1024; u=(u=="B"?"KiB":(u=="KiB"?"MiB":"GiB"))} printf "%.2f %s", b, u }'
}

selected_match() {
  [ ${#SELECTED[@]} -eq 0 ] && return 0
  local m
  for m in "${SELECTED[@]}"; do
    [ "$m" = "$model_id" ] && return 0
  done
  return 1
}

emit_table() {
  echo "| 模型 ID | 引擎 | 仓库 | 文件（仓库相对路径） | 本地落位（相对工作目录） | 大小 | SHA256 | 用途 | 必需 |"
  echo "|---|---|---|---|---|---:|---|---|---|"
  local line
  while IFS= read -r line || [ -n "$line" ]; do
    [[ "$line" =~ ^# ]] && continue
    [ -z "$line" ] && continue
    read_row "$line"
    selected_match || continue
    [ "$engine" = "comfyui" ] && [ "$INCLUDE_EXTERNAL" -eq 0 ] && continue
    local size_disp="$size_bytes"
    [ "$size_bytes" -gt 0 ] && size_disp="$(human_size "$size_bytes") ($size_bytes B)"
    [ "$sha256" = "-" ] && sha256="—"
    local req_disp="是"
    [ "$required" = "0" ] && req_disp="可选"
    echo "| \`$model_id\` | $engine | \`$repo\` | \`$file\` | \`$local_rel\` | $size_disp | \`$sha256\` | $role | $req_disp |"
  done < "$MANIFEST"
}

if [ "$DO_TABLE" -eq 1 ]; then
  emit_table
  exit 0
fi

if [ "$DO_LIST" -eq 1 ]; then
  echo "Mangosteen 模型文件清单 (manifest: $MANIFEST)"
  echo
  printf "%-28s %-10s %5s %12s\n" "模型 ID" "引擎" "文件数" "总大小"
  printf "%-28s %-10s %5s %12s\n" "----------------------------" "----------" "-----" "------------"
  total_files=0 total_bytes=0
  line="" cur_model="" n=0 b=0 eng=""

  flush_model() {
    [ -z "$cur_model" ] && return 0
    printf "%-28s %-10s %5d %12s\n" "$cur_model" "$eng" "$n" "$(human_size "$b")"
    total_files=$((total_files + n))
    total_bytes=$((total_bytes + b))
  }

  while IFS= read -r line || [ -n "$line" ]; do
    [[ "$line" =~ ^# ]] && continue
    [ -z "$line" ] && continue
    read_row "$line"
    selected_match || continue
    if [ "$cur_model" != "$model_id" ]; then
      flush_model
      cur_model="$model_id"; eng="$engine"; n=0; b=0
    fi
    n=$((n + 1)); b=$((b + size_bytes))
  done < "$MANIFEST"
  flush_model
  printf "%-28s %-10s %5s %12s\n" "----------------------------" "----------" "-----" "------------"
  printf "%-28s %-10s %5d %12s\n" "合计（外挂模型不计）" "-" "$total_files" "$(human_size "$total_bytes")"
  echo
  echo "默认仅下载必需文件；加 --optional 同时下载 mmproj 视觉编码器/MTP draft。"
  echo "minimax-h3 与 compshare 上的 qwen4-35b-a3b-fp8 默认复用 /models 共享只读卷，无需下载。"
  exit 0
fi

if ! command -v aria2c >/dev/null 2>&1 && [ "$DRY_RUN" -eq 0 ] && [ "$VERIFY_ONLY" -eq 0 ]; then
  echo "✗ 未找到 aria2c，请先安装：" >&2
  echo "  macOS: brew install aria2    Linux: apt-get install aria2 / yum install aria2" >&2
  exit 1
fi

sha_of() {
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$1" | awk '{print $1}'
  else
    shasum -a 256 "$1" | awk '{print $1}'
  fi
}

size_of() {
  if stat -c%s "$1" >/dev/null 2>&1; then stat -c%s "$1"; else stat -f%z "$1"; fi
}

check_file() {
  local dest="$1" expect_size="$2" expect_sha="$3"
  [ -f "$dest" ] || return 1
  local actual_size
  actual_size="$(size_of "$dest")"
  [ "$expect_size" -eq 0 ] || [ "$actual_size" -eq "$expect_size" ] || return 1
  if [ "$NO_VERIFY" -eq 0 ] && [ "$expect_sha" != "-" ] && [ -n "$expect_sha" ]; then
    [ "$(sha_of "$dest")" = "$expect_sha" ] || return 1
  fi
  return 0
}

download_one() {
  local url="$1" destdir="$2" out="$3" expect_size="$4" expect_sha="$5"
  if [ "$DRY_RUN" -eq 1 ]; then
    echo "aria2c -x$CONNECTIONS -s$SPLITS -k$MIN_SPLIT --continue=true --dir='$destdir' --out='$out' '$url'"
    return 0
  fi
  local dest="$destdir/$out" mirror="$MIRROR" attempt
  for attempt in 1 2; do
    url="https://$mirror/$repo/resolve/main/$file"
    echo "→ 下载 [$model_id] $out  ($(human_size "$expect_size"))  via $mirror"
    if aria2c \
      --continue=true \
      --max-tries=5 --retry-wait=3 --timeout=30 \
      --max-connections-per-server="$CONNECTIONS" \
      --split="$SPLITS" --min-split-size="$MIN_SPLIT" \
      --file-allocation=none --auto-file-renaming=false --allow-overwrite=false \
      --console-log-level=warn --summary-interval=0 \
      --dir="$destdir" --out="$out" "$url"; then
      if check_file "$dest" "$expect_size" "$expect_sha"; then
        printf '%s\n' "$expect_size" > "$dest.download.ok"
        if [ "$STRATA_DONE" -eq 1 ] && [ "$strata_done" = "1" ] && [ "$expect_sha" != "-" ]; then
          printf 'sha256 %s\n' "$expect_sha" > "$dest.done"
        fi
        echo "✓ 校验通过：$dest"
        return 0
      fi
      echo "✗ 校验失败（大小或 SHA256 不匹配）：$dest" >&2
      return 1
    fi
    if [ "$attempt" -eq 1 ]; then
      echo "⚠ 源 $mirror 下载失败，尝试备用源 $ALT_MIRROR" >&2
    fi
    mirror="$ALT_MIRROR"
  done
  echo "✗ 全部镜像源均失败：$file" >&2
  return 1
}

ok_count=0 fail_count=0 skip_count=0
line_count=0

while IFS= read -r line || [ -n "$line" ]; do
  [[ "$line" =~ ^# ]] && continue
  [ -z "$line" ] && continue
  read_row "$line"
  selected_match || continue

  if [ "$engine" = "comfyui" ]; then
    if [ "$INCLUDE_EXTERNAL" -eq 1 ]; then
      echo "ℹ minimax-h3: 权重由同构 UPFS 只读卷 /models 提供 ($role), 无需 aria2c 下载。"
    fi
    continue
  fi
  if [ "$required" = "0" ] && [ "$INCLUDE_OPTIONAL" -eq 0 ]; then
    continue
  fi

  line_count=$((line_count + 1))
  dest="$WORKDIR/$local_rel"
  destdir="$(dirname "$dest")"
  out="$(basename "$dest")"
  url="https://$MIRROR/$repo/resolve/main/$file"

  if [ "$DRY_RUN" -eq 0 ] && [ "$VERIFY_ONLY" -eq 0 ]; then
    mkdir -p "$destdir"
  fi

  if [ "$VERIFY_ONLY" -eq 1 ]; then
    if check_file "$dest" "$size_bytes" "$sha256"; then
      echo "✓ $dest"
      ok_count=$((ok_count + 1))
    else
      echo "✗ 缺失或校验失败：$dest" >&2
      fail_count=$((fail_count + 1))
    fi
    continue
  fi

  if [ "$FORCE" -eq 0 ] && [ "$DRY_RUN" -eq 0 ] && check_file "$dest" "$size_bytes" "$sha256"; then
    echo "↷ 已存在且校验通过，跳过：$dest"
    skip_count=$((skip_count + 1))
    if [ "$STRATA_DONE" -eq 1 ] && [ "$strata_done" = "1" ] && [ "$sha256" != "-" ] && [ ! -s "$dest.done" ]; then
      printf 'sha256 %s\n' "$sha256" > "$dest.done"
    fi
    continue
  fi

  if download_one "$url" "$destdir" "$out" "$size_bytes" "$sha256"; then
    ok_count=$((ok_count + 1))
  else
    fail_count=$((fail_count + 1))
  fi
done < "$MANIFEST"

if [ "$VERIFY_ONLY" -eq 0 ] && [ "$DRY_RUN" -eq 0 ]; then
  echo
  echo "完成: 成功 $ok_count, 跳过 $skip_count, 失败 $fail_count (共 $line_count 个文件)"
  [ "$fail_count" -eq 0 ] || exit 1
else
  echo "统计：目标 $line_count 个文件"
fi
