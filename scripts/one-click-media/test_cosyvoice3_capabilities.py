#!/usr/bin/env python3
"""CosyVoice3-0.5B 能力测试（仅依赖 Python 标准库）。

两种测试入口：
1) 经平台网关（OpenAI 兼容三端点：/v1/audio/speech 等）
   python3 test_capabilities.py \\
       --base http://127.0.0.1:11516/v1 \\
       --api-key-file "$HOME/Library/Application Support/mangosteen/gateway.key"

2) 直连部署隧道（额外覆盖音色克隆、音色注册/删除、流式 PCM）
   python3 test_capabilities.py --base http://127.0.0.1:11435 --extended \\
       --prompt-wav /path/to/zero_shot_prompt.wav --save-dir /tmp/cosyvoice3-samples

说明：
- --base 以 /v1 结尾表示网关 OpenAI 兼容路径；否则表示服务端点根路径。
- --prompt-wav 取自 CosyVoice 仓库 asset/zero_shot_prompt.wav（3.48s @ 24kHz）
  或任意 3~10 秒清晰单人口播 WAV；不传则从 --base/health 无法获取时自动跳过克隆用例。
- 所有合成响应均校验 X-AIGC-Generated: 1（《人工智能生成合成内容标识办法》显式标识）。
"""
import argparse
import json
import math
import os
import struct
import sys
import time
import urllib.error
import urllib.parse
import urllib.request
import uuid
import wave

SAMPLE_RATE = 24000
PROMPT_TEXT = "You are a helpful assistant.<|endofprompt|>希望你以后能够做的比我还好呦。"


def http_request(url, method="GET", data=None, headers=None, timeout=180):
    req = urllib.request.Request(url, data=data, headers=headers or {}, method=method)
    try:
        with urllib.request.urlopen(req, timeout=timeout) as resp:
            return resp.status, {k.lower(): v for k, v in resp.headers.items()}, resp.read()
    except urllib.error.HTTPError as e:
        return e.code, {k.lower(): v for k, v in e.headers.items()}, e.read()


def json_request(base, path, payload, headers=None, method="POST"):
    body = json.dumps(payload, ensure_ascii=False).encode("utf-8")
    hdr = {"Content-Type": "application/json"}
    hdr.update(headers or {})
    return http_request(base + path, method=method, data=body, headers=hdr)


def multipart_request(base, path, fields, file_field, file_path, headers=None):
    boundary = "----MangosteenBoundary" + uuid.uuid4().hex
    parts = []
    for key, value in fields.items():
        parts.append(
            ("--" + boundary + "\r\n"
             f'Content-Disposition: form-data; name="{key}"\r\n\r\n'
             f"{value}\r\n").encode("utf-8")
        )
    filename = os.path.basename(file_path)
    with open(file_path, "rb") as f:
        audio = f.read()
    parts.append(
        ("--" + boundary + "\r\n"
         f'Content-Disposition: form-data; name="{file_field}"; filename="{filename}"\r\n'
         "Content-Type: audio/wav\r\n\r\n").encode("utf-8")
        + audio + b"\r\n"
    )
    parts.append(("--" + boundary + "--\r\n").encode("utf-8"))
    body = b"".join(parts)
    hdr = {"Content-Type": "multipart/form-data; boundary=" + boundary}
    hdr.update(headers or {})
    return http_request(base + path, method="POST", data=body, headers=hdr)


def parse_wav(data):
    assert data[:4] == b"RIFF" and data[8:12] == b"WAVE", "产物非合法 WAV"
    channels = sampwidth = framerate = frames = 0
    rms = 0.0
    pos = 12
    while pos + 8 <= len(data):
        tag = data[pos:pos + 4]
        size = struct.unpack("<I", data[pos + 4:pos + 8])[0]
        chunk = data[pos + 8:pos + 8 + size]
        if tag == b"fmt " and len(chunk) >= 16:
            _, channels, framerate, _, _, bits_per_sample = struct.unpack("<HHIIHH", chunk[:16])
            sampwidth = bits_per_sample // 8
        elif tag == b"data":
            frames = size // max(sampwidth * channels, 1)
            if sampwidth == 2:
                pcm = chunk[: min(len(chunk) // 2, 160000) * 2]
                samples = struct.unpack("<" + "h" * (len(pcm) // 2), pcm)
                rms = math.sqrt(sum(s * s for s in samples) / max(len(samples), 1))
            else:
                rms = 0.0
        pos += 8 + size + (size % 2)
    assert channels >= 1 and framerate > 0 and frames > 0, "WAV 头不完整"
    return {
        "channels": channels,
        "sampwidth": sampwidth,
        "framerate": framerate,
        "frames": frames,
        "seconds": round(frames / framerate, 2),
        "rms": round(rms, 1),
    }


def check(results, name, fn):
    started = time.time()
    try:
        detail = fn()
        elapsed = time.time() - started
        results.append((name, True, f"{elapsed:.1f}s | {detail}"))
        print(f"[PASS] {name}: {detail} ({elapsed:.1f}s)", flush=True)
    except Exception as e:
        elapsed = time.time() - started
        results.append((name, False, f"{elapsed:.1f}s | {type(e).__name__}: {e}"))
        print(f"[FAIL] {name}: {type(e).__name__}: {e} ({elapsed:.1f}s)", flush=True)


def verify_speech(status, headers, body, save_path=None, min_frames=12000):
    assert status == 200, f"HTTP {status}: {body[:300].decode('utf-8', 'replace')}"
    assert headers.get("x-aigc-generated") == "1", "缺少 X-AIGC-Generated: 1 显式标识"
    if "x-sample-rate" in headers:
        assert headers["x-sample-rate"] == str(SAMPLE_RATE), "采样率头不匹配"
    info = parse_wav(body)
    if save_path:
        with open(save_path, "wb") as f:
            f.write(body)
    assert info["framerate"] == SAMPLE_RATE, f'采样率 {info["framerate"]} != {SAMPLE_RATE}'
    assert info["frames"] >= min_frames, f'音频过短：{info["frames"]} 帧'
    assert info["rms"] > 100, f'音频疑似静音：RMS={info["rms"]}'
    return f'WAV {info["seconds"]}s / {len(body)}B / RMS={info["rms"]} / AIGC=1'


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--base", default="http://127.0.0.1:11516/v1")
    ap.add_argument("--api-key-file", default="")
    ap.add_argument("--extended", action="store_true", help="直连隧道时启用克隆、音色注册与流式 PCM")
    ap.add_argument("--prompt-wav", default="", help="3~10 秒参考音频 WAV，用于零样本音色克隆")
    ap.add_argument("--save-dir", default="", help="保存合成样本 WAV 供人工试听")
    args = ap.parse_args()

    base = args.base.rstrip("/")
    gateway_mode = base.endswith("/v1")
    api_root = "" if gateway_mode else "/v1"
    headers = {}
    if args.api_key_file:
        with open(os.path.expanduser(args.api_key_file), "r", encoding="utf-8") as f:
            headers["Authorization"] = "Bearer " + f.read().strip()
    if args.save_dir:
        os.makedirs(args.save_dir, exist_ok=True)
    results = []

    def save(name):
        return os.path.join(args.save_dir, name + ".wav") if args.save_dir else None

    def speech(text, name, **extra):
        payload = {"model": "cosyvoice3-0.5b", "input": text, "voice": "default"}
        payload.update(extra)
        status, hdr, body = json_request(base, api_root + "/audio/speech", payload, headers)
        return verify_speech(status, hdr, body, save(name))

    def health_check():
        status, _, body = http_request(base + "/health", headers=headers)
        info = json.loads(body.decode("utf-8"))
        assert_eq(status, 200)
        assert_eq(info.get("status"), "ok")
        return f'status=ok, voices={info.get("voices")}, fp16={info.get("fp16")}'

    if not gateway_mode:
        check(results, "health", health_check)
        # 清理历史测试残留的临时音色，保证脚本可反复运行而不污染服务进程
        status, _, body = http_request(base + api_root + "/voices", headers=headers)
        if status == 200:
            for vid in json.loads(body.decode("utf-8")).get("voices", []):
                if vid.startswith("test_voice_"):
                    http_request(base + api_root + "/voices/" + vid, method="DELETE", headers=headers)

    check(results, "中文短句 TTS", lambda: speech("你好，我是优云智算的语音助手。", "01_short_zh"))
    check(results, "中文长句与数字标点", lambda: speech(
        "今天上海天气晴朗，气温二十三度，适合外出。请记得带上身份证、笔记本和充电宝，出发前确认好行程。",
        "02_long_zh"))
    check(results, "中英混读与专有名词", lambda: speech(
        "请用 RTX 4090 显卡部署 Qwen 模型，API 响应时间约为 150 毫秒。", "03_mixed"))

    check(results, "语速 speed=1.25", lambda: speech(
        "欢迎使用优云智算语音合成服务。", "04_speed_125", speed=1.25))
    check(results, "语速 speed=0.85", lambda: speech(
        "欢迎使用优云智算语音合成服务。", "05_speed_085", speed=0.85))

    if not gateway_mode:
        check(results, "GET /v1/models", lambda: (
            lambda s, h, b: f'HTTP {s}, models={len(json.loads(b.decode("utf-8"))["data"])}'
            if s == 200 else (_ for _ in ()).throw(AssertionError(f"HTTP {s}"))
        )(*http_request(base + "/v1/models", headers=headers)))
        check(results, "GET /v1/voices", lambda: (
            lambda s, h, b: f'HTTP {s}, voices={json.loads(b.decode("utf-8"))["voices"]}'
            if s == 200 else (_ for _ in ()).throw(AssertionError(f"HTTP {s}"))
        )(*http_request(base + "/v1/voices", headers=headers)))

    check(results, "错误输入：空文本 400", lambda: (
        lambda s, h, b: None if s == 400 else (_ for _ in ()).throw(AssertionError(f"期望 400，实际 {s}: {b[:200]}"))
    )(*json_request(base, api_root + "/audio/speech", {"model": "cosyvoice3-0.5b", "input": "   "}, headers)))

    check(results, "错误输入：未知音色 400", lambda: (
        lambda s, h, b: None if s == 400 else (_ for _ in ()).throw(AssertionError(f"期望 400，实际 {s}: {b[:200]}"))
    )(*json_request(base, api_root + "/audio/speech", {"model": "cosyvoice3-0.5b", "input": "你好", "voice": "__no_such_voice__"}, headers)))

    if args.extended and not gateway_mode:
        def stream_pcm():
            payload = {"model": "cosyvoice3-0.5b", "input": "这是流式语音输出测试。", "stream": True}
            status, hdr, body = json_request(base, api_root + "/audio/speech", payload, headers)
            assert status == 200, f"HTTP {status}: {body[:200]}"
            assert hdr.get("x-aigc-generated") == "1", "流式响应缺少 AIGC 显式标识"
            assert "audio/pcm" in hdr.get("content-type", ""), hdr.get("Content-Type")
            assert hdr.get("x-channels") == "1" and hdr.get("x-bit-depth") == "16"
            assert len(body) > 16000 and len(body) % 2 == 0, f"PCM 长度异常：{len(body)}"
            pcm = body[: min(len(body) // 2, 80000) * 2]
            samples = struct.unpack("<" + "h" * (len(pcm) // 2), pcm)
            rms = math.sqrt(sum(s * s for s in samples) / len(samples))
            assert rms > 100, f"PCM 疑似静音：RMS={rms:.1f}"
            return f'PCM {len(body)}B / {len(body)/2/SAMPLE_RATE:.2f}s / RMS={rms:.1f} / AIGC=1'
        check(results, "流式 PCM 输出", stream_pcm)

        if args.prompt_wav and os.path.isfile(args.prompt_wav):
            def clone():
                status, hdr, body = multipart_request(
                    base, api_root + "/audio/speech/clone",
                    {"input": "用克隆出来的音色说一句欢迎光临。", "prompt_text": PROMPT_TEXT},
                    "prompt_wav", args.prompt_wav, headers,
                )
                return verify_speech(status, hdr, body, save("07_clone"))
            check(results, "3 秒零样本音色克隆", clone)

            def voice_lifecycle():
                vid = "test_voice_" + uuid.uuid4().hex[:8]
                status, _, body = multipart_request(
                    base, api_root + "/voices/register",
                    {"voice_id": vid, "prompt_text": PROMPT_TEXT},
                    "prompt_wav", args.prompt_wav, headers,
                )
                assert status == 200, f"register HTTP {status}: {body[:200]}"
                try:
                    detail = speech("注册音色合成测试。", "08_registered_voice", voice=vid)
                finally:
                    status, _, body = http_request(
                        base + api_root + "/voices/" + vid, method="DELETE", headers=headers
                    )
                    assert status == 200, f"delete HTTP {status}: {body[:200]}"
                return f"{detail} | 注册/使用/删除闭环通过"
            check(results, "音色注册→合成→删除", voice_lifecycle)
        else:
            print("[SKIP] 音色克隆与注册：未找到可用的 --prompt-wav", flush=True)

    passed = sum(1 for _, ok, _ in results if ok)
    total = len(results)
    print(f"\n=== 汇总：{passed}/{total} 通过 ===")
    for name, ok, detail in results:
        if not ok:
            print(f"  失败项：{name} -> {detail}")
    return 0 if passed == total else 1


def assert_eq(actual, expected):
    if actual != expected:
        raise AssertionError(f"期望 {expected}，实际 {actual}")


if __name__ == "__main__":
    sys.exit(main())
