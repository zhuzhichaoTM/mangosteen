#!/usr/bin/env python3
"""SDXL Base 端到端出图验收：/prompt -> /history -> /view -> PNG 头与尺寸校验。"""
import argparse
import json
import struct
import time
import urllib.request


def http_json(url, payload=None):
    data = None if payload is None else json.dumps(payload).encode("utf-8")
    headers = {"Content-Type": "application/json"} if data else {}
    req = urllib.request.Request(url, data=data, headers=headers)
    with urllib.request.urlopen(req, timeout=60) as resp:
        return json.loads(resp.read().decode("utf-8"))


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--base", default="http://127.0.0.1:8189")
    ap.add_argument("--workflow", required=True)
    ap.add_argument("--timeout", type=int, default=180)
    args = ap.parse_args()

    with open(args.workflow, encoding="utf-8") as f:
        prompt = json.load(f)
    prompt["2"]["inputs"]["text"] = "a red apple on a wooden table, studio light"
    prompt["5"]["inputs"]["seed"] = 42
    prompt["5"]["inputs"]["steps"] = 4  # 验收用少步加速，生产默认 25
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

    from urllib.parse import quote
    with urllib.request.urlopen(
        f"{args.base}/view?filename={quote(filename)}&type=output", timeout=60
    ) as resp:
        png = resp.read()
    assert png[:8] == b"\x89PNG\r\n\x1a\n", f"产物非合法 PNG: {filename}"
    w, h = struct.unpack(">II", png[16:24])
    assert w > 0 and h > 0, f"PNG 尺寸非法: {w}x{h}"
    print(f"[sdxl][OK] 出片验收通过: {filename} {w}x{h} {len(png)} bytes")


if __name__ == "__main__":
    main()
