#!/usr/bin/env python3
"""CosyVoice3 端到端中文 TTS 验收：/health -> /v1/audio/speech -> WAV 头与长度。"""
import argparse
import json
import struct
import urllib.request


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--base", default="http://127.0.0.1:8003")
    args = ap.parse_args()

    with urllib.request.urlopen(f"{args.base}/health", timeout=30) as resp:
        health = json.loads(resp.read().decode("utf-8"))
    assert health.get("status") == "ok", health

    payload = json.dumps(
        {"model": "cosyvoice3-0.5b", "input": "欢迎使用优云智算语音合成服务。", "voice": "default"}
    ).encode("utf-8")
    req = urllib.request.Request(
        f"{args.base}/v1/audio/speech",
        data=payload,
        headers={"Content-Type": "application/json"},
    )
    with urllib.request.urlopen(req, timeout=180) as resp:
        wav = resp.read()
        assert resp.headers.get("X-AIGC-Generated") == "1", "缺少 AIGC 显式标识头"
    assert wav[:4] == b"RIFF" and wav[8:12] == b"WAVE", "产物非合法 WAV"
    assert len(wav) > 4096, f"音频过短：{len(wav)} bytes"
    # 读取 WAV data chunk 长度
    pos = 12
    frames = 0
    while pos + 8 <= len(wav):
        tag = wav[pos:pos + 4]
        size = struct.unpack("<I", wav[pos + 4:pos + 8])[0]
        if tag == b"data":
            frames = size // 2
            break
        pos += 8 + size + (size % 2)
    assert frames > 24000, f"音频帧数过少：{frames}"
    print(f"[cosyvoice3][OK] 中文 TTS 验收通过: {frames} 帧 @ 24000Hz, {len(wav)} bytes")


if __name__ == "__main__":
    main()
