#!/usr/bin/env python3
"""z-image-turbo 端到端出图验收（含中文提示词）：/prompt -> /history -> /view -> PNG 校验。"""
import argparse
import json
import struct
import time
import urllib.request
from urllib.parse import quote


def http_json(url, payload=None):
    data = None if payload is None else json.dumps(payload).encode("utf-8")
    headers = {"Content-Type": "application/json"} if data else {}
    req = urllib.request.Request(url, data=data, headers=headers)
    with urllib.request.urlopen(req, timeout=90) as resp:
        return json.loads(resp.read().decode("utf-8"))


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--base", default="http://127.0.0.1:8190")
    ap.add_argument("--workflow", required=True)
    ap.add_argument("--timeout", type=int, default=300)
    args = ap.parse_args()

    with open(args.workflow, encoding="utf-8") as f:
        prompt = json.load(f)
    prompt["4"]["inputs"]["text"] = "一张写着「新品上市」的中文海报，简洁现代风格"
    prompt["8"]["inputs"]["seed"] = 42
    prompt["8"]["inputs"]["steps"] = 9
    result = http_json(f"{args.base}/prompt", {"prompt": prompt})
    pid = result.get("prompt_id")
    assert pid, f"/prompt 未返回 prompt_id: {result}"

    deadline = time.time() + args.timeout
    filename = None
    while time.time() < deadline:
        hist = http_json(f"{args.base}/history/{pid}")
        entry = hist.get(pid) or {}
        for node in (entry.get("outputs") or {}).values():
            for img in node.get("images") or []:
                if img.get("filename"):
                    filename = img["filename"]
                    break
            if filename:
                break
        if filename:
            break
        time.sleep(2)
    assert filename, f"{args.timeout}s 内未产出图片（prompt_id={pid}）"

    with urllib.request.urlopen(
        f"{args.base}/view?filename={quote(filename)}&type=output", timeout=90
    ) as resp:
        png = resp.read()
    assert png[:8] == b"\x89PNG\r\n\x1a\n", f"产物非合法 PNG: {filename}"
    w, h = struct.unpack(">II", png[16:24])
    assert w > 0 and h > 0, f"PNG 尺寸非法: {w}x{h}"
    print(f"[zimage][OK] 中文出片验收通过: {filename} {w}x{h} {len(png)} bytes")


if __name__ == "__main__":
    main()
