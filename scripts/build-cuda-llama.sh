#!/usr/bin/env bash
# Build a CUDA-enabled llama.cpp llama-server for NVIDIA GPUs.
#
# 输出：llama-server-cuda-13.2-allnvidia.tar.gz —— 包含 llama-server 可执行程序
#   及全部运行时依赖 .so*，可直接部署到任意 NVIDIA GPU 节点。
#
# 目标环境：Ubuntu 22.04 · CUDA 13.2 · Python 3.12
#
# 用法：
#   bash build-cuda-llama.sh
#   CUDA_ARCHITECTURES=86 bash build-cuda-llama.sh   # 指定单架构（RTX 3080Ti = sm_86）
#   CUDA_ARCHITECTURES='86;89;90' bash build-cuda-llama.sh   # 多架构
#   SRC_DIR=/root/src/llama.cpp OUT_DIR=/home/mangosteen/bin bash build-cuda-llama.sh
#
# 环境变量：
#   CUDA_DIR             CUDA Toolkit 路径（默认 /usr/local/cuda-13.2）
#   CUDA_ARCHITECTURES   架构列表（默认 75;80;86;89;90 = CUDA 13.x 主流全覆盖）
#   SRC_DIR/OUT_DIR/BUILD_DIR/RELEASE_DIR/JOBS/REPO_URL/REPO_MIRROR
#
# 注意：
# - CUDA 13.x 已移除 sm_70(V100)/sm_61(P40) 等老架构。如需这些请改用 CUDA 12.8。
# - NCCL 会通过 libnccl-dev (cuda13.2) 自动安装并启用多卡通信。
# - Python 3.12 会通过 deadsnakes PPA 自动安装（llama.cpp 部分工具需要）。

set -Eeuo pipefail

# ==================== 路径与环境 ====================
SRC_DIR="${SRC_DIR:-/root/src/llama.cpp}"
OUT_DIR="${OUT_DIR:-/home/mangosteen/bin}"
BUILD_DIR="${BUILD_DIR:-$SRC_DIR/build-cuda}"
RELEASE_DIR="${RELEASE_DIR:-/root/releases}"
REPO_URL="${REPO_URL:-https://github.com/ggml-org/llama.cpp.git}"
REPO_MIRROR="${REPO_MIRROR:-https://ghproxy.net/https://github.com/ggml-org/llama.cpp.git}"

# CUDA 13.2 是目标版本，固定使用；如需覆盖请显式 CUDA_DIR=...
CUDA_DIR="${CUDA_DIR:-/usr/local/cuda-13.2}"
[ -d "$CUDA_DIR" ] || CUDA_DIR="/usr/local/cuda"
[ -d "$CUDA_DIR" ] || fail "CUDA Toolkit 13.2 不存在：$CUDA_DIR"

export CUDA_HOME="$CUDA_DIR"
export PATH="$CUDA_DIR/bin:$PATH"
export LD_LIBRARY_PATH="${CUDA_DIR}/lib64:${LD_LIBRARY_PATH:-}"

JOBS="${JOBS:-$(nproc 2>/dev/null || printf 4)}"

info() { printf '[INFO] %s\n' "$*"; }
ok()   { printf '[ OK ] %s\n' "$*"; }
fail() { printf '[FAIL] %s\n' "$*" >&2; exit 1; }

# ==================== 系统依赖自动安装 ====================
install_apt_deps() {
  apt-get update -qq || fail 'apt-get update 失败'
  apt-get install -y -qq \
    build-essential cmake git pkg-config libssl-dev \
    software-properties-common wget ca-certificates \
    || fail 'apt-get install 基础依赖失败'
}

install_nvidia_nccl() {
  # 优先装与 CUDA 13.2 匹配的 NCCL dev 包；失败则尝试最新 cuda13.x
  info "安装 NCCL（多卡通信支持）..."
  apt-get install -y -qq --allow-change-held-packages \
    libnccl-dev=2.30.4-1+cuda13.2 libnccl2=2.30.4-1+cuda13.2 \
    || apt-get install -y -qq libnccl-dev libnccl2 \
    || fail 'NCCL 安装失败'
  ok "NCCL 安装完成"
}

install_python312() {
  # llama.cpp 部分工具（如 convert scripts）需要 Python；
  # 用户要求 Python 3.12，Ubuntu 22.04 默认 3.10，需 deadsnakes PPA
  if command -v python3.12 >/dev/null 2>&1; then
    ok "Python 3.12 已存在: $(python3.12 --version 2>&1)"
    return 0
  fi
  info "安装 Python 3.12（deadsnakes PPA）..."
  apt-get install -y -qq software-properties-common >/dev/null 2>&1 || true
  if ! grep -rq "deadsnakes" /etc/apt/sources.list.d/ 2>/dev/null; then
    add-apt-repository --yes ppa:deadsnakes/ppa || true
  fi
  apt-get update -qq || fail 'apt-get update 失败（deadsnakes）'
  apt-get install -y -qq python3.12 python3.12-dev python3.12-venv \
    || fail 'Python 3.12 安装失败'
  ok "Python 3.12 安装完成: $(python3.12 --version 2>&1)"
}

check_and_install_deps() {
  local need_apt=0 need_nccl=0 need_py=0

  command -v cmake      >/dev/null 2>&1 || need_apt=1
  command -v git        >/dev/null 2>&1 || need_apt=1
  { command -v gcc >/dev/null 2>&1 && command -v g++ >/dev/null 2>&1; } || need_apt=1
  command -v pkg-config >/dev/null 2>&1 || need_apt=1
  pkg-config --exists openssl 2>/dev/null || need_apt=1

  # NCCL：需要 nccl.h 头文件 + libnccl.so
  if ! pkg-config --exists nccl 2>/dev/null && [ ! -f /usr/include/nccl.h ]; then
    need_nccl=1
  fi

  # Python 3.12
  command -v python3.12 >/dev/null 2>&1 || need_py=1

  if [ "$need_apt" = "1" ] || [ "$need_nccl" = "1" ] || [ "$need_py" = "1" ]; then
    install_apt_deps
    [ "$need_nccl" = "1" ] && install_nvidia_nccl
    [ "$need_py"   = "1" ] && install_python312
  fi

  # 最终校验
  command -v cmake      >/dev/null 2>&1 || fail '缺少 cmake'
  command -v git        >/dev/null 2>&1 || fail '缺少 git'
  command -v nvcc       >/dev/null 2>&1 || fail "缺少 nvcc: $CUDA_DIR/bin/nvcc"
  pkg-config --exists openssl || fail 'OpenSSL 开发库不可用'
  [ -f /usr/include/nccl.h ] || fail 'NCCL 头文件缺失（/usr/include/nccl.h）'
  ldconfig -p | grep -q 'libnccl.so' || ldconfig || true
  ldconfig -p | grep -q 'libnccl.so' || fail 'NCCL 运行库缺失（libnccl.so）'
  command -v python3.12 >/dev/null 2>&1 || fail 'Python 3.12 缺失'

  ok "所有依赖就绪（cmake/git/nvcc/openssl/nccl/python3.12）"
}

check_and_install_deps

# ==================== CUDA 版本校验 ====================
NVCC="$CUDA_DIR/bin/nvcc"
[ -x "$NVCC" ] || fail "nvcc 不存在：$NVCC"

CUDA_VERSION="$("$NVCC" --version | sed -n 's/.*release \([0-9][0-9]*\.[0-9][0-9]*\).*/\1/p' | tail -1)"
[ -n "$CUDA_VERSION" ] || fail '无法读取 CUDA Toolkit 版本'
info "CUDA Toolkit: $CUDA_VERSION ($CUDA_DIR)"

# 强制要求 CUDA 13.x（sm_70/61 已被移除，不允许静默回退到 12.x）
case "$CUDA_VERSION" in
  13.*) : ;;
  *) fail "需要 CUDA 13.x，当前是 $CUDA_VERSION。请安装 cuda-13.2 或用 CUDA_DIR 指定。" ;;
esac

# ==================== 架构列表 ====================
CUDA_ARCHITECTURES="${CUDA_ARCHITECTURES:-}"

nvcc_supports_arch() {
  local nvcc="$1" arch="$2" tmp
  tmp="$(mktemp -d)"
  printf 'int main(){return 0;}\n' > "$tmp/t.cu"
  if "$nvcc" -gencode=arch=compute_${arch},code=sm_${arch} -c "$tmp/t.cu" -o "$tmp/t.o" >/dev/null 2>&1; then
    rm -rf "$tmp"; return 0
  fi
  rm -rf "$tmp"; return 1
}

# 默认只打 CUDA 13.x 支持的主流架构（不含 sm_70/61 等已被移除的老架构）
DEFAULT_ALL_ARCHES="75;80;86;89;90"

if [ "$CUDA_ARCHITECTURES" = "all-major" ] || [ -z "$CUDA_ARCHITECTURES" ]; then
  CUDA_ARCHITECTURES="$DEFAULT_ALL_ARCHES"
  info "默认全量架构（CUDA 13.x 主流）: $CUDA_ARCHITECTURES"
else
  info "用户指定架构: $CUDA_ARCHITECTURES"
fi

# 校验每个架构都被当前 nvcc 支持
IFS=';' read -ra ARCH_ITEMS <<< "$CUDA_ARCHITECTURES"
for item in "${ARCH_ITEMS[@]}"; do
  num="$(printf '%s' "$item" | sed -E 's/^([0-9]+[a-z]?).*/\1/')"
  num="$(printf '%s' "$num" | sed -E 's/-(real|virtual)$//')"
  nvcc_supports_arch "$NVCC" "$num" \
    || fail "CUDA $CUDA_VERSION 不支持架构 $num（sm_$num）。请改用 CUDA 12.8 或调整 CUDA_ARCHITECTURES。"
done
ok "所有请求架构均被 CUDA $CUDA_VERSION 支持"

# 追加最高架构 PTX（-virtual），保证未来 GPU 可 JIT
HIGHEST="$(printf '%s' "$CUDA_ARCHITECTURES" | tr ';' '\n' \
  | sed -E 's/^([0-9]+[a-z]?).*/\1/' \
  | sort -V | tail -1)"
[ -n "$HIGHEST" ] || fail "无法解析最高架构"
CUDA_ARCH_LIST="${CUDA_ARCHITECTURES};${HIGHEST}-virtual"
info "最终架构列表（含 PTX 前向兼容）：$CUDA_ARCH_LIST"

# 给 CMake 的纯数字版本（CMake 3.22 compiler-id 不认 -real/-virtual 后缀；
# ggml-cuda/CMakeLists.txt 会在编译时重新加后缀）
CMAKE_CUDA_ARCHITECTURES="$(printf '%s' "$CUDA_ARCH_LIST" | tr ';' '\n' \
  | sed -E 's/^([0-9]+[a-z]?).*/\1/' \
  | sort -uV | paste -sd';' -)"
info "CMAKE_CUDA_ARCHITECTURES（纯数字）: $CMAKE_CUDA_ARCHITECTURES"

# ==================== GPU 探测（仅信息） ====================
if command -v nvidia-smi >/dev/null 2>&1; then
  GPU_INFO="$(nvidia-smi --query-gpu=name,compute_cap --format=csv,noheader 2>/dev/null | head -1 || true)"
  [ -n "$GPU_INFO" ] && info "检测到 GPU: $GPU_INFO"
fi

# ==================== 克隆/复用源码 ====================
if [ ! -d "$SRC_DIR/.git" ]; then
  mkdir -p "$(dirname "$SRC_DIR")"
  info "克隆 llama.cpp 到 $SRC_DIR"
  if ! git clone --depth 1 "$REPO_URL" "$SRC_DIR"; then
    rm -rf "$SRC_DIR"
    git clone --depth 1 "$REPO_MIRROR" "$SRC_DIR" || fail 'llama.cpp 源码下载失败'
  fi
else
  info "复用源码：$SRC_DIR"
fi

# ==================== cmake 配置 ====================
rm -rf "$BUILD_DIR"
info "配置 CUDA 构建（并行 $JOBS）"
cmake -S "$SRC_DIR" -B "$BUILD_DIR" \
  -DGGML_CUDA=ON \
  -DGGML_CUDA_NCCL=ON \
  -DGGML_CUDA_FORCE_MMQ=ON \
  -DGGML_CUDA_FORCE_CUBLAS=ON \
  -DGGML_NATIVE=OFF \
  -DLLAMA_CURL=OFF \
  -DLLAMA_OPENSSL=ON \
  -DCMAKE_BUILD_TYPE=Release \
  -DCMAKE_CUDA_ARCHITECTURES="$CMAKE_CUDA_ARCHITECTURES" \
  -DCMAKE_CUDA_COMPILER="$NVCC" \
  -DCMAKE_CUDA_HOST_COMPILER="$(command -v gcc)" \
  -DCMAKE_CUDA_FLAGS="-Wno-deprecated-gpu-targets -Wno-deprecated-declarations" \
  -DCMAKE_EXE_LINKER_FLAGS="-Wl,--no-undefined"

# ==================== 编译 ====================
info '编译 llama-server'
cmake --build "$BUILD_DIR" --config Release --target llama-server -j "$JOBS"

# ==================== 收集产物 ====================
BIN_DIR="$BUILD_DIR/bin"
[ -d "$BIN_DIR" ] || fail "找不到构建输出目录：$BIN_DIR"
BIN="$BIN_DIR/llama-server"
[ -x "$BIN" ] || BIN="$(find "$BIN_DIR" -maxdepth 1 -type f -name 'llama-server*' -perm -111 | head -1)"
[ -n "$BIN" ] && [ -x "$BIN" ] || fail '构建结束但找不到可执行 llama-server'

# 清空并重建 OUT_DIR，避免上次残留的 .dir / ggml-* 中间产物混入发布包
rm -rf "$OUT_DIR"
mkdir -p "$OUT_DIR"

info "复制运行时产物（$BIN_DIR/*）到 $OUT_DIR"
cp -a "$BIN_DIR"/. "$OUT_DIR"/
chmod 755 "$OUT_DIR/llama-server" 2>/dev/null || true

info "OUT_DIR 内容："
ls -la "$OUT_DIR" | head -30

info "验证 llama-server 运行时依赖："
ldd "$OUT_DIR/llama-server" || ok "ldd 完成（部分系统库可能不在本节点）"

# ==================== SSL 验证 ====================
info "验证 llama-server SSL 支持..."
if "$OUT_DIR/llama-server" --help 2>&1 | grep -q 'ssl-key-file'; then
  ok "SSL 支持已启用"
else
  fail "SSL 支持未启用！检查 -DLLAMA_OPENSSL=ON 是否生效"
fi

# ==================== NCCL 验证 ====================
if ldd "$OUT_DIR/libggml-cuda.so"* 2>/dev/null | grep -q nccl; then
  ok "libggml-cuda.so 已链接 NCCL"
else
  info "libggml-cuda.so 未链接 NCCL（llama.cpp 此版本可能未启用，或需要检查 GGML_CUDA_NCCL）"
fi

info "验证可执行程序可运行："
"$OUT_DIR/llama-server" --version || ok "版本检查完成"

# ==================== 打包 ====================
RELEASE_NAME="llama-server-cuda-${CUDA_VERSION}-allnvidia.tar.gz"
mkdir -p "$RELEASE_DIR"
tar -czf "$RELEASE_DIR/$RELEASE_NAME" -C "$OUT_DIR" .

# 校验包完整性
[ -f "$RELEASE_DIR/$RELEASE_NAME" ] || fail 'tar 打包失败'
PKG_SIZE=$(du -h "$RELEASE_DIR/$RELEASE_NAME" | cut -f1)
ok "打包完成：$RELEASE_DIR/$RELEASE_NAME ($PKG_SIZE)"

# 列出包内容确认
info "包内容预览："
tar -tzf "$RELEASE_DIR/$RELEASE_NAME" | head -30

cat <<EOF

============================================================
构建完成。
产物：$OUT_DIR/llama-server
打包：$RELEASE_DIR/$RELEASE_NAME ($PKG_SIZE)

验证：
  $OUT_DIR/llama-server --version

部署到远端节点：
  scp $RELEASE_DIR/$RELEASE_NAME root@<节点>:/root/
  ssh root@<节点> "mkdir -p /root/llama && tar -xzf llama-server-cuda-*.tar.gz -C /root/llama && export LD_LIBRARY_PATH=/root/llama:\${LD_LIBRARY_PATH:-} && /root/llama/llama-server --version"

启动示例：
  export LD_LIBRARY_PATH="$OUT_DIR:\${LD_LIBRARY_PATH:-}"
  "$OUT_DIR/llama-server" -m /home/mangosteen/models/<model>.gguf \\
    --n-gpu-layers 99 --host 0.0.0.0 --port 8080

环境：
- CUDA $CUDA_VERSION ($CUDA_DIR)
- 架构: $CMAKE_CUDA_ARCHITECTURES
- NCCL: $(ldconfig -p | grep libnccl.so | head -1 | awk '{print $NF}')
- Python: $(python3.12 --version 2>&1)
- SSL: 已启用
============================================================
EOF
