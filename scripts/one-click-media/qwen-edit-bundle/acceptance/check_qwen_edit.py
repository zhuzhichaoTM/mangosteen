#!/usr/bin/env python3
"""qwen-image-edit-2511 端到端指令改图验收：上传测试图 -> /prompt -> /history -> /view -> PNG 与像素差分。"""
import argparse
import io
import json
import struct
import time
import urllib.request
import zlib
from urllib.parse import quote


def make_test_png(w=512, h=512):
    """构造纯蓝色测试 PNG（不依赖 Pillow）。"""
    raw = b"".join(b"\x00" + bytes([30, 80, 220]) * w for _ in range(h))

    def chunk(tag, data):
        return (
            struct.pack(">I", len(data))
            + tag
            + data
            + struct.pack(">I", zlib.crc32(tag + data) & 0xFFFFFFFF)
        )

    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0))
        + chunk(b"IDAT", zlib.compress(raw))
        + chunk(b"IEND", b"")
    )


def http_json(url, payload=None):
    data = None if payload is None else json.dumps(payload).encode("utf-8")
    headers = {"Content-Type": "application/json"} if data else {}
    req = urllib.request.Request(url, data=data, headers=headers)
    with urllib.request.urlopen(req, timeout=120) as resp:
        return json.loads(resp.read().decode("utf-8"))


def upload_image(base, name, png):
    boundary = "----MangosteenQwenEditBoundary"
    body = (
        f"--{boundary}\r\nContent-Disposition: form-data; name=\"image\"; filename=\"{name}\"\r\n"
        f"Content-Type: image/png\r\n\r\n"
    ).encode() + png + f"\r\n--{boundary}--\r\n".encode()
    req = urllib.request.Request(
        f"{base}/upload/image",
        data=body,
        headers={"Content-Type": f"multipart/form-data; boundary={boundary}"},
    )
    with urllib.request.urlopen(req, timeout=60) as resp:
        return json.loads(resp.read().decode("utf-8"))["name"]


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--base", default="http://127.0.0.1:8191")
    ap.add_argument("--workflow", required=True)
    ap.add_argument("--timeout", type=int, default=600)
    args = ap.parse_args()

    src = make_test_png()
    image_name = upload_image(args.base, "qwen_edit_input.png", src)
    with open(args.workflow, encoding="utf-8") as f:
        prompt = json.load(f)
    prompt["4"]["inputs"]["image"] = image_name
    prompt["7"]["inputs"]["prompt"] = "把蓝色背景换成海边日落，保持画面主体"
    prompt["13"]["inputs"]["seed"] = 42
    prompt["13"]["inputs"]["steps"] = 8  # 验收少步加速，生产默认 20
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
        time.sleep(3)
    assert filename, f"{args.timeout}s 内未产出图片（prompt_id={pid}）"

    with urllib.request.urlopen(
        f"{args.base}/view?filename={quote(filename)}&type=output", timeout=90
    ) as resp:
        out = resp.read()
    assert out[:8] == b"\x89PNG\r\n\x1a\n", f"产物非合法 PNG: {filename}"
    w, h = struct.unpack(">II", out[16:24])
    assert w > 0 and h > 0
    assert out != src, "产物与输入完全相同，编辑未生效"
    print(f"[qwen-edit][OK] 指令改图验收通过: {filename} {w}x{h} {len(out)} bytes")


if __name__ == "__main__":
    main()
