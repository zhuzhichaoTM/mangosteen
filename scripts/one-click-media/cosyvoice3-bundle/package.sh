#!/bin/bash
# 生成可内嵌到 mangosteen-engine 的 cosyvoice3-runtime 一键部署包
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
OUT="${1:-$ROOT/deploy-bundle.tar.gz}"

for f in "$ROOT"/install.sh "$ROOT"/package.sh "$ROOT"/lib/*.sh "$ROOT"/acceptance/*.sh; do
    [ -f "$f" ] || continue
    bash -n "$f"
done
python3 - "$ROOT" <<'PY'
import ast, pathlib, sys
root = pathlib.Path(sys.argv[1])
for f in (root / "assets/cosyvoice3_server.py", root / "acceptance/check_cosyvoice3.py"):
    ast.parse(f.read_text(encoding="utf8"), filename=str(f))
print("[package] Python AST 校验通过")
PY

tar --exclude='__pycache__' --exclude='*.pyc' \
    -czf "$OUT" -C "$ROOT" install.sh package.sh lib acceptance assets
chmod 644 "$OUT"
echo "已生成: $OUT ($(du -h "$OUT" | awk '{print $1}'))"
if command -v sha256sum >/dev/null 2>&1; then sha256sum "$OUT"; else shasum -a 256 "$OUT"; fi
