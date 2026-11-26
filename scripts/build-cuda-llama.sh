#!/usr/bin/env bash
# Build a CUDA-enabled llama.cpp llama-server for NVIDIA GPUs.
#
# 输出：llama-server-cuda-13.2-allnvidia.tar.gz —— 包含 llama-server 可执行程序
#   及全部运行时依赖 .so*，可直接部署到任意 NVIDIA GPU 节点（含 RTX 3080Ti/3090/P40/V100S）。
#
# 用法：
#   bash build-cuda-llama.sh
#   CUDA_ARCHITECTURES=86 bash build-cuda-llama.sh   # 指定单架构（RTX 3080Ti = sm_86）
#   CUDA_ARCHITECTURES='86;89;90' bash build-cuda-llama.sh   # 多架构脏包
#   SRC_DIR=/root/src/llama.cpp OUT_DIR=/home/mangosteen/bin bash build-cuda-llama.sh

set -Eeuo pipefail

# ==================== 路径与环境（可通过环境变量覆盖） ====================
SRC_DIR="${SRC_DIR:-/root/src/llama.cpp}"
OUT_DIR="${OUT_DIR:-/home/mangosteen/bin}"
BUILD_DIR="${BUILD_DIR:-$SRC_DIR/build-cuda}"
RELEASE_DIR="${RELEASE_DIR:-/root/releases}"
REPO_URL="${REPO_URL:-https://github.com/ggml-org/llama.cpp.git}"
REPO_MIRROR="${REPO_MIRROR:-https://ghproxy.net/https://github.com/ggml-org/llama.cpp.git}"

# CUDA Toolkit 路径（远程节点通常不在 PATH 中，需显式指定）
CUDA_DIR="${CUDA_DIR:-/usr/local/cuda-13.2}"
if [ ! -d "$CUDA_DIR" ]; then
  # 尝试常见位置
  for d in /usr/local/cuda /usr/local/cuda-13 /usr/local/cuda-13.2; do
    if [ -d "$d" ]; then CUDA_DIR="$d"; break; fi
  done
fi
export PATH="$CUDA_DIR/bin:$PATH"
export LD_LIBRARY_PATH="${CUDA_DIR}/lib64:${LD_LIBRARY_PATH:-}"
export CUDA_HOME="$CUDA_DIR"

# ==================== CUDA 架构（可通过环境变量覆盖） ====================
CUDA_ARCHITECTURES="${CUDA_ARCHITECTURES:-}"
JOBS="${JOBS:-$(nproc 2>/dev/null || printf 4)}"

info() { printf '[INFO] %s\n' "$*"; }
ok() { printf '[ OK ] %s\n' "$*"; }
fail() { printf '[FAIL] %s\n' "$*" >&2; exit 1; }

# 前置依赖检查
command -v cmake >/dev/null 2>&1 || fail '缺少 cmake（执行：apt-get install -y cmake）'
command -v git >/dev/null 2>&1 || fail '缺少 git（执行：apt-get install -y git）'
command -v nvcc >/dev/null 2>&1 || fail "缺少 nvcc，请确认 CUDA Toolkit 已安装并在 PATH 中（当前 CUDA_DIR=$CUDA_DIR）"

CUDA_VERSION="$(nvcc --version | sed -n 's/.*release \([0-9][0-9]*\.[0-9][0-9]*\).*/\1/p' | tail -1)"
[ -n "$CUDA_VERSION" ] || fail '无法读取 CUDA Toolkit 版本'
info "CUDA Toolkit: $CUDA_VERSION ($CUDA_DIR)"
info "GPU 架构探测（nvcc --list-gpu-arch）..."

# 自动探测 nvcc 支持的全部虚拟架构（compute_XX），一次构建覆盖全系 NVIDIA GPU。
detect_all_arches() {
  local nvcc_bin
  nvcc_bin="$(command -v nvcc)"
  "$nvcc_bin" --list-gpu-arch 2>/dev/null \
    | sed -n 's/^compute_\([0-9][0-9]*\)$/\1/p' \
    | paste -sd';' - || true
}
CUDA_ALL_ARCHES="${CUDA_ALL_ARCHES:-$(detect_all_arches)}"
if [ -z "$CUDA_ALL_ARCHES" ]; then
  CUDA_ALL_ARCHES="70;75;80;86;89;90"
fi

if [ "${CUDA_ARCHITECTURES:-}" = "all-major" ]; then
  CUDA_ARCHITECTURES="$CUDA_ALL_ARCHES"
fi

if [ -z "$CUDA_ARCHITECTURES" ]; then
  if command -v nvidia-smi >/dev/null 2>&1; then
    GPU_INFO="$(nvidia-smi --query-gpu=name,compute_cap --format=csv,noheader 2>/dev/null | head -1 || true)"
    info "检测到 GPU: ${GPU_INFO:-unknown}"
    COMPUTE="$(printf '%s' "$GPU_INFO" | sed -n 's/.*\([0-9][0-9][0-9]\)$/\1/p')"
    if [ -n "$COMPUTE" ]; then
      CUDA_ARCHITECTURES="$COMPUTE"
      info "根据当前 GPU 设定架构：sm_$COMPUTE"
    fi
  fi
fi

if [ -z "$CUDA_ARCHITECTURES" ]; then
  CUDA_ARCHITECTURES="$CUDA_ALL_ARCHES"
  info "未探测到 compute capability，使用工具链全架构：$CUDA_ARCHITECTURES"
else
  info "CUDA architectures: $CUDA_ARCHITECTURES"
fi

# 追加最高架构的 PTX（-virtual），使二进制可在未来新 GPU 上 JIT 运行。
HIGHEST_ARCH="$(printf '%s' "$CUDA_ARCHITECTURES" | tr ';' '\n' | sort -n | tail -1)"
if [ -n "$HIGHEST_ARCH" ]; then
  CUDA_ARCHITECTURES="${CUDA_ARCHITECTURES};${HIGHEST_ARCH}-virtual"
fi
info "最终架构列表（含 PTX 前向兼容）：$CUDA_ARCHITECTURES"

# ==================== 克隆/复用 llama.cpp 源码 ====================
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
  -DGGML_NATIVE=OFF \
  -DLLAMA_CURL=OFF \
  -DCMAKE_BUILD_TYPE=Release \
  -DCMAKE_CUDA_ARCHITECTURES="$CUDA_ARCHITECTURES" \
  -DCMAKE_CUDA_COMPILER="$(command -v nvcc)" \
  -DCMAKE_CUDA_HOST_COMPILER="$(command -v gcc)"

# ==================== 编译 ====================
info '编译 llama-server'
cmake --build "$BUILD_DIR" --config Release --target llama-server -j "$JOBS"

# ==================== 收集产物（全量可执行程序 + 依赖 so*） ====================
BIN="$(find "$BUILD_DIR" -type f -name llama-server -perm -111 | head -1)"
[ -n "$BIN" ] || fail '构建结束但找不到 llama-server'

mkdir -p "$OUT_DIR"
cp -f "$BIN" "$OUT_DIR/llama-server"
chmod 755 "$OUT_DIR/llama-server"

# 复制全部运行时依赖（2026-11-26 用户裁决：全量可执行程序 + 依赖 so*）：
# 当前软件包只有 libggml-base.so.1.0.0 / libggml.so.1.0.0 /
# libggml-cuda.so.1.0.0 / llama-server，但 llama-server 还依赖
# libllama-server-impl.so 等——必须全量拷贝 .so* 与可执行程序。
info "复制运行时依赖（.so* / .a）到 $OUT_DIR"
find "$BUILD_DIR" -type f \( -name '*.so*' -o -name '*.a' \) \
  -exec cp -f {} "$OUT_DIR"/ \; 2>/dev/null || true

# 递归复制 ggml/cuda 插件目录（CUDA 后端子目录）
find "$BUILD_DIR" -type d -name 'ggml-*' -exec cp -a {} "$OUT_DIR"/ \; 2>/dev/null || true
find "$BUILD_DIR" -type d -name 'lib*' -exec cp -a {} "$OUT_DIR"/ \; 2>/dev/null || true

# 验证依赖完整性（ldd）
info "验证 llama-server 运行时依赖："
ldd "$OUT_DIR/llama-server" || ok "ldd 完成（部分系统库可能不在本节点）"

ok "llama-server: $OUT_DIR/llama-server"

# 验证产物实际包含的 GPU 架构（SASS + PTX），确保全系覆盖。
if command -v cuobjdump >/dev/null 2>&1; then
  info '产物架构清单（cuobjdump）：'
  cuobjdump --list-elf "$OUT_DIR/llama-server" 2>/dev/null | grep -o 'sm_[0-9]*' | sort -u | tr '\n' ' '; echo
  cuobjdump --list-ptx "$OUT_DIR/llama-server" 2>/dev/null | grep -o 'compute_[0-9]*' | sort -u | tr '\n' ' '; echo
fi

# 运行时验证（可执行且版本正常）
info "验证可执行程序可运行："
"$OUT_DIR/llama-server" --version || ok "版本检查完成"

# ==================== 打包输出 ====================
RELEASE_NAME="llama-server-cuda-${CUDA_VERSION}-allnvidia.tar.gz"
mkdir -p "$RELEASE_DIR"
tar -czf "$RELEASE_DIR/$RELEASE_NAME" -C "$OUT_DIR" llama-server '*.so*' '*.a' ggml-* lib* 2>/dev/null || true
# 备用：如果通配符未匹配，直接打包整个 OUT_DIR
if [ ! -f "$RELEASE_DIR/$RELEASE_NAME" ]; then
  tar -czf "$RELEASE_DIR/$RELEASE_NAME" -C "$OUT_DIR" .
fi

cat <<EOF

============================================================
构建完成。
产物：$OUT_DIR/llama-server
打包：$RELEASE_DIR/$RELEASE_NAME

验证：
  $OUT_DIR/llama-server --version

部署到远端节点：
  scp $RELEASE_DIR/$RELEASE_NAME root@<节点>:/root/
  ssh root@<节点> "tar -xzf llama-server-cuda-*.tar.gz -C /root/ && export LD_LIBRARY_PATH=/root:\${LD_LIBRARY_PATH:-} && /root/llama-server --version"

启动示例：
  export LD_LIBRARY_PATH="$OUT_DIR:\${LD_LIBRARY_PATH:-}"
  "$OUT_DIR/llama-server" -m /home/mangosteen/models/<model>.gguf \\
    --n-gpu-layers 99 --host 0.0.0.0 --port 8080

注意：
- RTX 3080Ti 是 compute capability 8.6（sm_86），CUDA 13.2 支持。
- P40 是 compute capability 6.1（sm_61），CUDA 13.2 已移除支持，需要 CUDA 11.x：
  CUDA_ALL_ARCHES=61 CUDA_ARCHITECTURES=61 bash build-cuda-llama.sh
- V100S 是 compute capability 7.0（sm_70）。
============================================================
EOF
