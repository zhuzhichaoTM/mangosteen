#!/usr/bin/env python3
"""audio-service 端到端验收：ASR /v1/audio/transcriptions 或 TTS /v1/audio/speech。"""
import argparse
import io
import json
import math
import struct
import urllib.request
import wave


def make_wav():
    buf = io.BytesIO()
    with wave.open(buf, "wb") as wf:
        wf.setnchannels(1)
        wf.setsampwidth(2)
        wf.setframerate(16000)
        samples = [
            int(8000 * math.sin(2 * math.pi * 220 * i / 16000)) for i in range(16000)
        ]
        wf.writeframes(struct.pack(f"<{len(samples)}h", *samples))
    return buf.getvalue()


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--base", default="http://127.0.0.1:8001")
    ap.add_argument("--task", default="asr", choices=["asr", "tts"])
    args = ap.parse_args()

    if args.task == "asr":
        boundary = "----mangosteen_audio_acceptance"
        wav = make_wav()
        body = b"".join(
            [
                f"--{boundary}\r\nContent-Disposition: form-data; name=\"model\"\r\n\r\nwhisper-large-v3-turbo\r\n".encode(),
                f"--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"tone.wav\"\r\nContent-Type: audio/wav\r\n\r\n".encode(),
                wav,
                f"\r\n--{boundary}--\r\n".encode(),
            ]
        )
        req = urllib.request.Request(
            f"{args.base}/v1/audio/transcriptions",
            data=body,
            headers={"Content-Type": f"multipart/form-data; boundary={boundary}"},
        )
        with urllib.request.urlopen(req, timeout=120) as resp:
            result = json.loads(resp.read().decode("utf-8"))
        assert "text" in result, f"转写响应缺少 text: {result}"
        print(f"[audio][OK] ASR 验收通过: {result}")
    else:
        payload = json.dumps(
            {"model": "kokoro-82m", "input": "Hello, this is a voice test.", "response_format": "wav"}
        ).encode("utf-8")
        req = urllib.request.Request(
            f"{args.base}/v1/audio/speech",
            data=payload,
            headers={"Content-Type": "application/json"},
        )
        with urllib.request.urlopen(req, timeout=120) as resp:
            audio = resp.read()
            ctype = resp.headers.get("Content-Type", "")
            label = resp.headers.get("X-AIGC-Generated", "")
        assert len(audio) > 100, f"合成音频过短: {len(audio)} bytes"
        assert "wav" in ctype or audio[:4] == b"RIFF", f"音频格式异常: {ctype}"
        assert label == "1", "缺少 AI 生成标识头 X-AIGC-Generated"
        with wave.open(io.BytesIO(audio), "rb") as wf:
            print(f"[audio][OK] TTS 验收通过: {wf.getnframes()} 帧 @ {wf.getframerate()}Hz")


if __name__ == "__main__":
    main()
