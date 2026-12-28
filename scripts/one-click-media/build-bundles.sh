#!/bin/bash
# 一键生成并固化两批共 6 个模型所需的内嵌部署包
# 用法: bash scripts/one-click-media/build-bundles.sh
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO="$(cd "$ROOT/../.." && pwd)"
ASSETS="$REPO/crates/engine/assets"

mkdir -p "$ASSETS/sdxl-replica" "$ASSETS/audio-runtime" \
         "$ASSETS/zimage-replica" "$ASSETS/qwen-edit-replica" "$ASSETS/cosyvoice3-runtime"
bash "$ROOT/sdxl-bundle/package.sh" "$ASSETS/sdxl-replica/deploy-bundle.tar.gz"
bash "$ROOT/audio-runtime/package.sh" "$ASSETS/audio-runtime/deploy-bundle.tar.gz"
bash "$ROOT/zimage-bundle/package.sh" "$ASSETS/zimage-replica/deploy-bundle.tar.gz"
bash "$ROOT/qwen-edit-bundle/package.sh" "$ASSETS/qwen-edit-replica/deploy-bundle.tar.gz"
bash "$ROOT/cosyvoice3-bundle/package.sh" "$ASSETS/cosyvoice3-runtime/deploy-bundle.tar.gz"

HASH_CMD="sha256sum"
command -v sha256sum >/dev/null 2>&1 || HASH_CMD="shasum -a 256"
{
    echo "# 由 scripts/one-click-media/build-bundles.sh 生成，与 crates/engine/src/comfyui_bundle.rs / audio_service.rs 中的 SHA256 保持一致"
    $HASH_CMD "$ASSETS/h3-replica/deploy-bundle.tar.gz" \
              "$ASSETS/sdxl-replica/deploy-bundle.tar.gz" \
              "$ASSETS/audio-runtime/deploy-bundle.tar.gz" \
              "$ASSETS/zimage-replica/deploy-bundle.tar.gz" \
              "$ASSETS/qwen-edit-replica/deploy-bundle.tar.gz" \
              "$ASSETS/cosyvoice3-runtime/deploy-bundle.tar.gz"
} > "$ROOT/bundles.sha256"
echo "已写入 $ROOT/bundles.sha256"
cat "$ROOT/bundles.sha256"
