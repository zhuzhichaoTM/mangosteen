#!/usr/bin/env bash
# build-strata-q4lite.sh — T1: 编译 q4_lite 几何的 strata 二进制
#
# 目标：产出支持 qwen4-35b-a3b（qwen4exp 架构）的 strata 可执行文件。
#   - 几何：-DSTRATA_GEOMETRY=q4_lite（硬性必需，flash_next 二进制不认 qwen4exp）
#   - 加速：STRATA_Q4_OPT（融合 router）/ STRATA_WITH_LOOP / STRATA_KV_FP8 由 q4_lite 自动触发
#   - 架构：CMAKE_CUDA_ARCHITECTURES 按节点 GPU 算力设置（默认 70 = V100/V100S）
#
# 用法：
#   bash scripts/build-strata-q4lite.sh
#   ARCH=75 bash scripts/build-strata-q4lite.sh          # 2080
#   ARCH=86 bash scripts/build-strata-q4lite.sh          # 3090
#   ARCH=61 bash scripts/build-strata-q4lite.sh          # P40（Pascal，需 bf16 兼容，见 T2）
#   SRC_DIR=/root/src/Strata OUT_DIR=/home/mangosteen/bin bash scripts/build-strata-q4lite.sh
#   STRATA_TAG=v0.1.75.2 bash scripts/build-strata-q4lite.sh   # 锁定 tag（默认 main）
#
# 环境变量：
#   SRC_DIR / OUT_DIR / BUILD_DIR     源码、产物、构建目录
#   REPO_URL / REPO_MIRROR            官方仓库 / 镜像（默认 ghproxy）
#   STRATA_TAG                        源码 ref（tag/branch/commit，默认 main；须 ≥ v0.1.75.2）
#   ARCH                              CUDA 架构（默认 70；61 自动开 STRATA_EXPERIMENTAL_SM60）
#   CUDA_DIR                          CUDA Toolkit 路径（默认 /usr/local/cuda-13.2 → /usr/local/cuda）
#   JOBS                              并行度（默认 nproc）
#
# 前置：Ubuntu 20.04/22.04 + NVIDIA GPU 节点（或任意带 CUDA toolkit 的构建机）。

set -Eeuo pipefail

# ==================== 路径与环境 ====================
SRC_DIR="${SRC_DIR:-/root/src/Strata}"
OUT_DIR="${OUT_DIR:-/home/mangosteen/bin}"
BUILD_DIR="${BUILD_DIR:-$SRC_DIR/build-q4lite}"
REPO_URL="${REPO_URL:-https://github.com/Niko1221/Strata.git}"
REPO_MIRROR="${REPO_MIRROR:-https://ghproxy.net/https://github.com/Niko1221/Strata.git}"
STRATA_TAG="${STRATA_TAG:-main}"
ARCH="${ARCH:-70}"
JOBS="${JOBS:-$(nproc 2>/dev/null || printf 4)}"

CUDA_DIR="${CUDA_DIR:-/usr/local/cuda-13.2}"
[ -d "$CUDA_DIR" ] || CUDA_DIR="/usr/local/cuda"
[ -d "$CUDA_DIR" ] || { printf '[FAIL] CUDA Toolkit 不存在：/usr/local/cuda-13.2 或 /usr/local/cuda\n' >&2; exit 1; }

export CUDA_HOME="$CUDA_DIR"
export PATH="$CUDA_DIR/bin:$PATH"
export LD_LIBRARY_PATH="${CUDA_DIR}/lib64:${LD_LIBRARY_PATH:-}"

info() { printf '[INFO] %s\n' "$*"; }
ok()   { printf '[ OK ] %s\n' "$*"; }
fail() { printf '[FAIL] %s\n' "$*" >&2; exit 1; }

# ==================== 1. 依赖检查 ====================
info "检查依赖..."
need() { command -v "$1" >/dev/null 2>&1 || fail "缺少依赖：$1"; }
need cmake; need ninja; need git; need nvcc; need python3
gcc --version >/dev/null 2>&1 || fail "缺少依赖：gcc"
cmake --version | head -1
nvcc --version | tail -2 | head -1
ok "依赖齐全"

# ==================== 2. 源码（clone / 校验 ref） ====================
if [ ! -d "$SRC_DIR/.git" ]; then
  info "克隆 Strata（$REPO_MIRROR）..."
  mkdir -p "$(dirname "$SRC_DIR")"
  git clone "$REPO_MIRROR" "$SRC_DIR" || git clone "$REPO_URL" "$SRC_DIR" \
    || fail "克隆失败，可手动 clone 后重跑"
fi
git -C "$SRC_DIR" fetch --tags --quiet || true
git -C "$SRC_DIR" checkout --quiet "$STRATA_TAG" || fail "checkout $STRATA_TAG 失败"
REF="$(git -C "$SRC_DIR" describe --tags --always 2>/dev/null || echo unknown)"
info "源码 ref：$REF"

# 校验 ≥ v0.1.75.2（q4_lite 几何与 qwen4exp family 识别的最低版本）
if [ -f "$SRC_DIR/engine/include/strata/core/geometries/q4_lite.hpp" ]; then
  ok "q4_lite.hpp 存在"
else
  fail "q4_lite.hpp 不存在：源码版本低于 v0.1.75.2，无法支持 qwen4-35b-a3b"
fi
grep -q "qwen4exp" "$SRC_DIR/engine/include/strata/artifact/model_family.hpp" 2>/dev/null \
  && ok "model_family 已识别 qwen4exp" \
  || fail "model_family.hpp 不识别 qwen4exp：版本低于 v0.1.75.2"

# ==================== 3. 配置 + 编译 ====================
SM60=OFF; [ "$ARCH" = "61" ] && SM60=ON
info "配置（ARCH=$ARCH, STRATA_GEOMETRY=q4_lite, SM60=$SM60）..."
cmake -S "$SRC_DIR/engine" -B "$BUILD_DIR" -G Ninja -DCMAKE_BUILD_TYPE=Release \
      -DSTRATA_ENABLE_CUDA=ON -DSTRATA_NATIVE_EXPERTS=ON \
      -DSTRATA_EXPERIMENTAL_SM60="$SM60" \
      -DCMAKE_CUDA_ARCHITECTURES="$ARCH" \
      -DSTRATA_GEOMETRY=q4_lite \
  || fail "cmake 配置失败"
cmake --build "$BUILD_DIR" --target strata -j "$JOBS" \
  || fail "编译失败"

# ==================== 4. 产物校验 ====================
BIN="$BUILD_DIR/strata"
[ -x "$BIN" ] || fail "产物不存在或不可执行：$BIN"
file "$BIN" | grep -qi executable || fail "产物不是可执行文件：$BIN"
SIZE="$(du -h "$BIN" | cut -f1)"
ok "产物：$BIN（$SIZE）"

# ==================== 5. 安装 ====================
mkdir -p "$OUT_DIR"
install -m 0755 "$BIN" "$OUT_DIR/strata"
ok "已安装到 $OUT_DIR/strata"

# ==================== 6. --version 验证 q4_lite 生效 ====================
info "验证 q4_lite 几何..."
VER_OUT="$("$OUT_DIR/strata" --version 2>&1 || true)"
printf '%s\n' "$VER_OUT"
if printf '%s' "$VER_OUT" | grep -qi "q4_lite"; then
  ok "q4_lite 几何已生效"
elif printf '%s' "$VER_OUT" | grep -qi "qwen4"; then
  ok "版本输出包含 qwen4，几何生效"
else
  printf '[WARN] --version 输出未显式包含 q4_lite/qwen4，请人工确认（部分版本不打印几何名）\n'
fi

cat <<'EOF'

============================================================
 T1 完成。下一步：
   1. 分发二进制到 GPU 节点（scp / 打包），确保节点 CUDA 驱动匹配
   2. T2：GGUF 三步预处理（qwen4_split_gguf.py → iq_pack.py → profile）
   3. T3：手动 strata launch 验证（--family qwen4 显式参数集）
   4. 文档：docs/QWEN4-35B-A3B-STRATA-ADAPTATION.md
============================================================
EOF