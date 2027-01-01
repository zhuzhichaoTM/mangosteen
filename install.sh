#!/usr/bin/env bash
# Mangosteen 一键安装脚本 —— macOS / Linux / Git Bash / WSL
#
# 用法（固定命令，默认安装最新 Release，后续发版无需更换下载指令）：
#   curl -fsSL https://fastly.jsdelivr.net/gh/zhuzhichaoTM/mangosteen@main/install.sh | bash
# 备用（实时跟随 main，无 CDN 缓存滞后，实测不改写脚本文本）：
#   curl -fsSL https://ghproxy.net/https://raw.githubusercontent.com/zhuzhichaoTM/mangosteen/main/install.sh | bash
# 注意：不要用 gh.catmak.name 获取 install.sh 本体，它会改写脚本文本中的 GitHub URL
#       （注入 https://127.0.0.1:12080/https://）并缓存旧版；该域名仅用于下载 Release 压缩包。
#
# 可选环境变量：
#   MANGOSTEEN_VERSION=v0.2.7      锁定指定 Release 版本（默认 latest，即始终下载最新）
#   MANGOSTEEN_INSTALL_DIR=/path   指定安装目录（默认 $HOME/.local/bin）
#   MANGOSTEEN_NO_INIT=1           跳过 config init
#   MANGOSTEEN_NO_UI=1             跳过安装后自动重启刷新 UI 网关
#   MANGOSTEEN_NO_DOCTOR=1         跳过 doctor 自检
#   MANGOSTEEN_API_BASE=...        自定义 GitHub API 地址（用于镜像/代理）
#   MANGOSTEEN_RELEASE_BASE=...    指定 Release 下载镜像（默认优先稳定镜像，官方源兜底）
#   MANGOSTEEN_NO_LINK=1           跳过向已在 PATH 中的系统目录创建软链接
#   MANGOSTEEN_NO_PROGRESS=1       关闭下载进度条（非 TTY 环境自动静默）

set -euo pipefail

REPO="zhuzhichaoTM/mangosteen"

# 某些 GitHub 文本代理会改写脚本中的 URL（例如注入 https://127.0.0.1:<port>/https://），
# 清洗后恢复标准 GitHub 地址，保证脚本即使经这类代理获取也能正常下载。
sanitize_url() {
  printf '%s\n' "$1" | sed -E 's#https?://127\.0\.0\.1:[0-9]+/https://#https://#g'
}

RAW_API_BASE="${MANGOSTEEN_API_BASE:-https://api.github.com}"
API_BASE="$(sanitize_url "$RAW_API_BASE")"
VERSION="${MANGOSTEEN_VERSION:-latest}"
INSTALL_DIR="${MANGOSTEEN_INSTALL_DIR:-$HOME/.local/bin}"
TMP_DIR=""
LINK_CREATED=""
WRITTEN_PROFILE=""

info()  { printf '\033[36m→\033[0m %s\n' "$*"; }
ok()    { printf '\033[32m✓\033[0m %s\n' "$*"; }
warn()  { printf '\033[33m⚠\033[0m %s\n' "$*"; }
fail()  { printf '\033[31m✗\033[0m %s\n' "$*" >&2; exit 1; }

if [ "$API_BASE" != "$RAW_API_BASE" ]; then
  warn "检测到代理改写脚本 URL，已自动清洗：${RAW_API_BASE}"
fi

for tool in curl tar; do
  command -v "$tool" >/dev/null 2>&1 || fail "缺少必需命令：${tool}"
done

# ---------- 1. 探测操作系统与架构 ----------
detect_platform() {
  local sys arch
  sys=$(uname -s)
  arch=$(uname -m)
  case "$sys" in
    Darwin*)               OS="macos" ;;
    Linux*)                OS="linux" ;;
    MINGW*|MSYS*|CYGWIN*)  OS="windows" ;;
    *)                     fail "不支持的操作系统：${sys}（支持 macOS / Linux / Windows）" ;;
  esac
  case "$arch" in
    x86_64|amd64)  ARCH="x86_64" ;;
    arm64|aarch64) ARCH="aarch64" ;;
    *)             fail "不支持的 CPU 架构：${arch}" ;;
  esac
  if [ "$OS" = "windows" ] && [ "$ARCH" != "x86_64" ]; then
    fail "Windows 目前仅提供 x86_64 版本，当前架构：${ARCH}"
  fi
  if [ "$OS" = "windows" ]; then
    BIN_NAME="mangosteen.exe"
    ARCHIVE_EXT="zip"
    if ! command -v unzip >/dev/null 2>&1 && ! command -v powershell.exe >/dev/null 2>&1; then
      fail "解压 Windows 包需要 unzip 或 powershell.exe"
    fi
  else
    BIN_NAME="mangosteen"
    ARCHIVE_EXT="tar.gz"
  fi
  ASSET="mangosteen-${OS}-${ARCH}.${ARCHIVE_EXT}"
}

# ---------- 2. 解析 Release 版本 ----------
# 单一真相源：始终向 GitHub 查询最新 Release，不内置任何硬编码版本号，
# 这样发版时无需修改安装脚本或用户的安装指令。
resolve_tag() {
  if [ "$VERSION" != "latest" ]; then
    TAG="$VERSION"
    case "$TAG" in v*) ;; *) TAG="v${TAG}" ;; esac
    return 0
  fi
  local api_json url_effective redirect_tag candidate
  api_json=$(curl -fsSL --connect-timeout 15 --retry 2 \
    "${API_BASE}/repos/${REPO}/releases/latest" 2>/dev/null || true)
  TAG=$(printf '%s' "$api_json" | sed -n 's/.*"tag_name"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' | head -1 || true)
  [ -n "$TAG" ] && return 0

  # API 限流/不可达时，用 releases/latest 的 302 重定向兜底（镜像同步支持该跳转）
  for candidate in \
    "https://github.com/${REPO}/releases/latest" \
    "https://ghproxy.net/https://github.com/${REPO}/releases/latest"; do
    candidate=$(sanitize_url "$candidate")
    url_effective=$(curl -sSIL -o /dev/null -w '%{url_effective}' --connect-timeout 10 --max-time 20 "$candidate" 2>/dev/null || true)
    redirect_tag=$(printf '%s' "$url_effective" | sed -n 's#.*/releases/tag/\([^/?#]*\).*#\1#p')
    if [ -n "$redirect_tag" ]; then
      TAG="$redirect_tag"
      return 0
    fi
  done
  fail "无法解析最新 Release 版本（网络受限或限流），请稍后重试，或显式指定 MANGOSTEEN_VERSION=<tag>"
}

# ---------- 3. 下载并校验 ----------
# GitHub Release 资产会 302 到 release-assets.githubusercontent.com，
# 国内部分网络无法访问该资产域名。按实测稳定性与速率排序，官方源放最后兜底。
release_bases() {
  if [ -n "${MANGOSTEEN_RELEASE_BASE:-}" ]; then
    sanitize_url "$MANGOSTEEN_RELEASE_BASE"
    return 0
  fi
  local base
  for base in \
    "https://gh.catmak.name/https://github.com/${REPO}/releases/download" \
    "https://ghproxy.net/https://github.com/${REPO}/releases/download" \
    "https://gh-proxy.com/https://github.com/${REPO}/releases/download" \
    "https://github.com/${REPO}/releases/download"; do
    sanitize_url "$base"
  done
}

verify_sha256() {
  local file="$1" expected="$2" actual=""
  if command -v shasum >/dev/null 2>&1; then
    actual=$(shasum -a 256 "$file" | awk '{print $1}')
  elif command -v sha256sum >/dev/null 2>&1; then
    actual=$(sha256sum "$file" | awk '{print $1}')
  else
    warn "未找到 shasum / sha256sum，跳过 SHA-256 校验"
    return 0
  fi
  if [ "$actual" != "$expected" ]; then
    warn "SHA-256 校验失败：期望 ${expected}，实际 ${actual}"
    return 1
  fi
  return 0
}

format_size() {
  awk -v b="${1:-0}" 'BEGIN {
    if (b + 0 >= 1048576)      printf "%.1f MB", b / 1048576
    else if (b + 0 >= 1024)    printf "%.1f KB", b / 1024
    else                       printf "%d B", b
  }'
}

# 进度条走 stderr，统计走 stdout；非 TTY / 显式关闭时静默，避免日志刷屏
curl_download() {
  # 低速保护：持续 12s 低于 30 KB/s 即判定该源不可用，快速切到下一个镜像
  local url="$1" out="$2" opts=(-fL --http1.1 --connect-timeout 15 --max-time 180 --speed-limit 30000 --speed-time 12 --retry 0)
  if [ -t 2 ] && [ -z "${MANGOSTEEN_NO_PROGRESS:-}" ]; then
    opts+=(-# --show-error)
  else
    opts+=(-sS)
  fi
  curl "${opts[@]}" -w '%{time_total}' -o "$out" "$url"
}

download_and_extract() {
  local tmp="$1" base url sum_url expected="" ok_base="" idx=0 total
  total=$(release_bases | grep -c . || true)
  info "下载 ${TAG} / ${ASSET} ..."
  while IFS= read -r base; do
    [ -n "$base" ] || continue
    idx=$((idx + 1))
    url="${base}/${TAG}/${ASSET}"
    sum_url="${url}.sha256"
    local head_file="${tmp}/head-${idx}.txt" code size_hint="" stats elapsed bytes avg_speed host
    host=$(printf '%s' "$base" | sed -E 's#^https?://([^/]+)/.*#\1#')
    : > "$head_file"
    # GitHub Release 资产正常会 302 到 release-assets.githubusercontent.com；
    # 某些网络只拦目标存储域名，HEAD 跟随失败但 GET 换镜像可成功，因此 3xx 不预先拒绝。
    code=$(curl -sSLI -D "$head_file" -o /dev/null -w '%{http_code}' --connect-timeout 8 --max-time 20 "$url" 2>/dev/null || true)
    case "$code" in
      200|302|303|307|308|405) ;;
      *) warn "下载源不可达（HTTP ${code:-000}）：${host}"; continue ;;
    esac
    size_hint=$(awk 'tolower($1)=="content-length:" && ($2+0)>0 {v=$2} END {if (v+0>0) printf " · %.1f MB", v/1048576}' "$head_file")
    info "[${idx}/${total}] 下载源 ${host}${size_hint}"
    if stats=$(curl_download "$url" "${tmp}/${ASSET}"); then
      elapsed=$(printf '%s' "$stats" | awk '{print $1}')
      bytes=$(wc -c < "${tmp}/${ASSET}" | tr -d '[:space:]')
      avg_speed=$(awk -v b="${bytes:-0}" -v t="${elapsed:-0}" 'BEGIN { print (t+0>0) ? b/t : 0 }')
      ok "下载完成：$(format_size "$bytes") · $(format_size "$avg_speed")/s · $(printf '%.1fs' "${elapsed:-0}")"
      expected=""
      if curl -fsSL --http1.1 --connect-timeout 15 --retry 1 -o "${tmp}/${ASSET}.sha256" "$sum_url" 2>/dev/null; then
        expected=$(awk '{print $1}' "${tmp}/${ASSET}.sha256" | head -1 | tr '[:upper:]' '[:lower:]')
      fi
      if printf '%s' "$expected" | grep -Eq '^[0-9a-f]{64}$'; then
        info "校验 SHA-256 ..."
        if verify_sha256 "${tmp}/${ASSET}" "$expected"; then
          ok_base="$base"
          ok "SHA-256 校验通过（${host}）"
          break
        fi
        warn "资产校验未通过，尝试下一个下载源"
        continue
      fi
      ok_base="$base"
      warn "未获取到有效 .sha256（${sum_url}），跳过完整性校验"
      break
    fi
    warn "下载失败，尝试下一个源：${host}"
  done < <(release_bases)
  [ -n "$ok_base" ] || fail "所有 Release 下载源均失败，可设置 MANGOSTEEN_RELEASE_BASE 指定镜像，例如：MANGOSTEEN_RELEASE_BASE=https://gh.catmak.name/https://github.com/${REPO}/releases/download"

  mkdir -p "${tmp}/extract"
  if [ "$ARCHIVE_EXT" = "zip" ]; then
    if command -v unzip >/dev/null 2>&1; then
      unzip -qo "${tmp}/${ASSET}" -d "${tmp}/extract"
    else
      powershell.exe -NoProfile -Command \
        "Expand-Archive -Force -LiteralPath '${tmp}/${ASSET}' -DestinationPath '${tmp}/extract'"
    fi
  else
    tar -xzf "${tmp}/${ASSET}" -C "${tmp}/extract"
  fi

  local extracted="${tmp}/extract/mangosteen-${OS}-${ARCH}/${BIN_NAME}"
  [ -f "$extracted" ] || fail "归档中找不到 ${BIN_NAME}"
  mkdir -p "$INSTALL_DIR"
  cp "$extracted" "${INSTALL_DIR}/${BIN_NAME}"
  chmod 755 "${INSTALL_DIR}/${BIN_NAME}"
  ok "已安装到 ${INSTALL_DIR}/${BIN_NAME}"
}

# ---------- 4. PATH 持久化 ----------
path_line_for() {
  local dir="$1" shell_base="${2:-}"
  case "$shell_base" in
    *fish*) printf 'fish_add_path "%s"' "$dir" ;;
    *)      printf 'export PATH="%s:$PATH"' "$dir" ;;
  esac
}

ensure_path() {
  case ":${PATH}:" in
    *":${INSTALL_DIR}:"*) ok "PATH 已包含 ${INSTALL_DIR}" ;;
    *) export PATH="${INSTALL_DIR}:${PATH}" ;;
  esac

  local shell_base profile candidates=() preferred=""
  shell_base=$(basename "${SHELL:-/bin/sh}")
  case "$shell_base" in
    zsh)
      preferred="$HOME/.zshrc"
      candidates=("$HOME/.zshrc" "$HOME/.zprofile" "$HOME/.profile")
      ;;
    bash)
      preferred="$HOME/.bashrc"
      candidates=("$HOME/.bashrc" "$HOME/.bash_profile" "$HOME/.profile")
      ;;
    fish)
      preferred="$HOME/.config/fish/config.fish"
      candidates=("$HOME/.config/fish/config.fish")
      ;;
    *)
      preferred="$HOME/.profile"
      candidates=("$HOME/.profile")
      ;;
  esac

  local line written=0
  line=$(path_line_for "$INSTALL_DIR" "$shell_base")
  for profile in "${candidates[@]}"; do
    if [ -f "$profile" ]; then
      if grep -Fq "$INSTALL_DIR" "$profile" 2>/dev/null; then
        continue
      fi
      printf '\n# Added by Mangosteen installer\n%s\n' "$line" >> "$profile"
      written=1
      WRITTEN_PROFILE="$profile"
      ok "已写入 PATH 配置：${profile}"
    fi
  done
  # 交互 zsh/bash 不读 ~/.profile：默认配置缺失时按当前 shell 创建对应文件
  if [ "$written" -eq 0 ] && [ ! -f "$preferred" ]; then
    mkdir -p "$(dirname "$preferred")"
    printf '\n# Added by Mangosteen installer\n%s\n' "$line" >> "$preferred"
    WRITTEN_PROFILE="$preferred"
    ok "已写入 PATH 配置：${preferred}"
  fi
}

# ---------- 4b. 向已在 PATH 中的系统目录建立软链接 ----------
# zsh/bash 仅在启动时读取 rc 文件，单独写 ~/.zshrc 无法让「已打开的终端」立即生效。
# 若 /usr/local/bin 等目录本就在 PATH 中且可写，建立软链接即可零刷新生效，且无需 sudo。
link_to_system_path() {
  LINK_CREATED=""
  [ -z "${MANGOSTEEN_NO_LINK:-}" ] || return 0
  [ "$INSTALL_DIR" != "/usr/local/bin" ] || return 0
  [ "$OS" != "windows" ] || return 0

  local sys_dir target
  for sys_dir in /usr/local/bin /usr/bin "$HOME/bin"; do
    case ":${PATH}:" in
      *":${sys_dir}:"*) ;;
      *) continue ;;
    esac
    [ -d "$sys_dir" ] && [ -w "$sys_dir" ] || continue
    target="${sys_dir}/${BIN_NAME}"
    if [ -L "$target" ]; then
      if [ "$(readlink "$target")" = "${INSTALL_DIR}/${BIN_NAME}" ]; then
        LINK_CREATED="$target"
        return 0
      fi
      rm -f "$target" || continue
    elif [ -e "$target" ]; then
      # 已存在旧版二进制：备份后替换，避免旧终端继续命中旧版本
      mv "$target" "${target}.bak-mangosteen-installer-$(date +%s)" || continue
    fi
    if ln -s "${INSTALL_DIR}/${BIN_NAME}" "$target" 2>/dev/null; then
      LINK_CREATED="$target"
      ok "已链接到已在 PATH 中的 ${target}（当前已打开的终端立即可用）"
      return 0
    fi
  done
}

# ---------- 5. 初始化 ----------
initialize() {
  local bin="${INSTALL_DIR}/${BIN_NAME}"
  info "验证安装：$("$bin" --version)"
  if [ -z "${MANGOSTEEN_NO_INIT:-}" ]; then
    local out rc=0
    out=$("$bin" config init 2>&1) || rc=$?
    if [ "$rc" -eq 0 ]; then
      printf '%s\n' "$out"
      ok "配置模板已生成"
    elif printf '%s' "$out" | grep -q '配置文件已存在'; then
      ok "检测到已有配置，保留不覆盖"
    else
      warn "config init 未成功：$out"
    fi
  fi
  # 安装/升级后自动重启刷新 UI 网关：以新二进制接管 11516，
  # 写入正确的 gateway.pid 并恢复已就绪部署的隧道，避免 doctor 误判端口冲突
  # 以及新部署模型无法立即通过网关访问。
  if [ -z "${MANGOSTEEN_NO_UI:-}" ]; then
    info "重启刷新 UI 网关："
    if "$bin" ui restart >/dev/null 2>&1; then
      ok "UI 网关已刷新"
    else
      warn "UI 网关重启未成功，可手动执行 \`$bin ui restart\`"
    fi
  fi
  if [ -z "${MANGOSTEEN_NO_DOCTOR:-}" ]; then
    info "环境自检（mangosteen doctor）："
    "$bin" doctor || true
  fi
}

print_next_steps() {
  echo
  ok "Mangosteen 安装完成！"
  echo
  echo "  接下来："
  echo "    1. 注册并登录优云智算（compshare）："
  echo "       https://passport.compshare.cn/register?referral_code=D7ulbLWjdVHCJ0gNwdFxoa"
  echo "       在「访问管理 / API 密钥」创建 AccessKey ID（公钥）与 AccessKey Secret（私钥）"
  echo "    2. 配置云服务商凭证："
  echo "       mangosteen cloud key compshare --secret <密钥> --public-key <公钥>"
  echo "       或编辑配置文件：mangosteen config path"
  echo "    3. 环境自检：mangosteen doctor"
  echo "    4. 一键部署模型：mangosteen deploy <模型名>"
  echo
  case "$OS" in
    macos)  echo "  可选：本地推理引擎 brew install llama.cpp" ;;
    linux)  echo "  可选：本地推理引擎见 https://github.com/ggml-org/llama.cpp" ;;
    windows) echo "  可选：本地推理引擎见 https://github.com/ggml-org/llama.cpp/releases" ;;
  esac
  if [ -n "$LINK_CREATED" ]; then
    echo "  提示：已创建软链接 ${LINK_CREATED}，当前已打开的终端可直接运行 mangosteen"
  elif [ ":${PATH}:" != *":${INSTALL_DIR}:"* ]; then
    echo "  提示：当前已打开的终端请执行  source ${WRITTEN_PROFILE:-$HOME/.zshrc}  或重新打开终端"
    echo "        （临时生效：export PATH=\"${INSTALL_DIR}:\$PATH\"）"
  fi
  echo "  文档：$(sanitize_url "https://github.com/${REPO}#readme")"
  echo
}

main() {
  echo "=========================================="
  echo "  Mangosteen 一键安装"
  echo "=========================================="
  detect_platform
  resolve_tag
  info "目标平台：${OS} / ${ARCH} · 版本：${TAG}"
  TMP_DIR=$(mktemp -d)
  trap 'if [ -n "${TMP_DIR:-}" ]; then rm -rf "$TMP_DIR"; fi' EXIT
  download_and_extract "$TMP_DIR"
  ensure_path
  link_to_system_path
  initialize
  print_next_steps
}

main "$@"
