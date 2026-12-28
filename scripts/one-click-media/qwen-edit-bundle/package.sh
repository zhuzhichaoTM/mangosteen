#!/bin/bash
# 生成可内嵌到 mangosteen-engine 的 qwen-edit-replica 一键部署包
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
OUT="${1:-$ROOT/deploy-bundle.tar.gz}"

for f in "$ROOT"/install.sh "$ROOT"/package.sh "$ROOT"/lib/*.sh "$ROOT"/acceptance/*.sh; do
    [ -f "$f" ] || continue
    bash -n "$f"
done
python3 - "$ROOT" <<'PY'
import ast, json, pathlib, sys
root = pathlib.Path(sys.argv[1])
ast.parse((root / "acceptance/check_qwen_edit.py").read_text(encoding="utf8"))
wfs = sorted((root / "assets/workflows").glob("*.json"))
assert len(wfs) == 2, f"工作流数量异常: {len(wfs)}"
for wf in wfs:
    json.loads(wf.read_text(encoding="utf8"))
print(f"[package] Python AST 与 {len(wfs)} 个工作流 JSON 校验通过")
PY

tar --exclude='__pycache__' --exclude='*.pyc' \
    -czf "$OUT" -C "$ROOT" install.sh package.sh lib acceptance assets
chmod 644 "$OUT"
echo "已生成: $OUT ($(du -h "$OUT" | awk '{print $1}'))"
if command -v sha256sum >/dev/null 2>&1; then sha256sum "$OUT"; else shasum -a 256 "$OUT"; fi
