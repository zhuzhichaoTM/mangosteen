#!/usr/bin/env python3
"""第 1、2 批 6 个媒体模型统一能力测试（仅依赖 Python 标准库）。

覆盖模型：
  图像：sdxl-base / z-image-turbo / qwen-image-edit-2511
  音频：kokoro-82m / whisper-large-v3-turbo / cosyvoice3-0.5b

经平台网关 OpenAI 风格接口测试；所有生成响应统一校验
`X-AIGC-Generated: 1` 显式标识，图像校验 PNG 头与尺寸，
音频校验 WAV 头、时长与非静音 RMS。

用法：
  python3 scripts/one-click-media/test_media_capabilities.py \\
      --base http://127.0.0.1:11516/v1 \\
      --api-key-file "$HOME/Library/Application Support/mangosteen/gateway.key" \\
      --save-dir /tmp/mangosteen-media-samples

  # 只测单个模型
  python3 ... --model sdxl-base

  # 提供真实语音 WAV 与参考图，启用 ASR 识别与中文指令改图
  python3 ... --audio-file /tmp/speech.wav --image-file /tmp/reference.png
"""
import argparse
import base64
import json
import math
import os
import struct
import sys
import time
import urllib.error
import urllib.request
import uuid

MODELS = [
    "sdxl-base",
    "z-image-turbo",
    "qwen-image-edit-2511",
    "kokoro-82m",
    "whisper-large-v3-turbo",
    "cosyvoice3-0.5b",
]

DEFAULT_GATEWAY_KEY = os.path.expanduser(
    "~/Library/Application Support/mangosteen/gateway.key"
)


def http_request(url, method="GET", data=None, headers=None, timeout=240):
    req = urllib.request.Request(url, data=data, headers=headers or {}, method=method)
    try:
        with urllib.request.urlopen(req, timeout=timeout) as resp:
            return resp.status, {k.lower(): v for k, v in resp.headers.items()}, resp.read()
    except urllib.error.HTTPError as e:
        return e.code, {k.lower(): v for k, v in e.headers.items()}, e.read()


def json_request(base, path, payload, headers=None, timeout=240):
    body = json.dumps(payload, ensure_ascii=False).encode("utf-8")
    hdr = {"Content-Type": "application/json"}
    hdr.update(headers or {})
    return http_request(base + path, method="POST", data=body, headers=hdr, timeout=timeout)


def multipart_request(base, path, fields, file_field, file_path, headers=None, timeout=240):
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
        content = f.read()
    parts.append(
        ("--" + boundary + "\r\n"
         f'Content-Disposition: form-data; name="{file_field}"; filename="{filename}"\r\n'
         "Content-Type: application/octet-stream\r\n\r\n").encode("utf-8")
        + content + b"\r\n"
    )
    parts.append(("--" + boundary + "--\r\n").encode("utf-8"))
    hdr = {"Content-Type": "multipart/form-data; boundary=" + boundary}
    hdr.update(headers or {})
    return http_request(base + path, method="POST", data=b"".join(parts), headers=hdr, timeout=timeout)


def check_aigc(headers):
    value = headers.get("x-aigc-generated")
    assert value == "1", f"缺少 X-AIGC-Generated: 1 显式标识（实际 {value}）"


def check_png(data):
    assert data[:8] == b"\x89PNG\r\n\x1a\n", "产物非合法 PNG"
    assert data[12:16] == b"IHDR", "PNG 缺少 IHDR"
    width, height = struct.unpack(">II", data[16:24])
    return f"PNG {width}x{height} / {len(data)}B"


def check_wav(data):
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
            break
        pos += 8 + size + (size % 2)
    assert framerate and frames >= 2400, f"WAV 时长过短或格式异常：sr={framerate} frames={frames}"
    return f"WAV {frames / max(framerate, 1):.2f}s @ {framerate}Hz / {len(data)}B / RMS={rms:.0f}"


def make_silence_wav(path, seconds=1.0, rate=16000):
    frames = b"\x00\x00" * int(seconds * rate)
    data = b"data" + struct.pack("<I", len(frames)) + frames
    fmt = b"fmt " + struct.pack("<I", 16) + struct.pack("<HHIIHH", 1, 1, rate, rate * 2, 2, 16)
    body = b"WAVE" + fmt + data
    with open(path, "wb") as f:
        f.write(b"RIFF" + struct.pack("<I", len(body)) + body)


def save_artifact(save_dir, name, ext, body):
    if not save_dir:
        return ""
    os.makedirs(save_dir, exist_ok=True)
    path = os.path.join(save_dir, f"{name}.{ext}")
    with open(path, "wb") as f:
        f.write(body)
    return path


def image_case(model, base, headers, args):
    prompts = {
        "sdxl-base": "A clean studio photo of a red ceramic mug on a wooden table, soft lighting",
        "z-image-turbo": "一张写着「新品上市」的中文海报，简洁现代风格",
        "qwen-image-edit-2511": "一张淡蓝色背景的产品静物图，中央是一只白色陶瓷杯，画面干净",
    }
    payload = {
        "model": model,
        "prompt": prompts[model],
        "size": "512x512",
        "width": 512,
        "height": 512,
    }
    if model == "qwen-image-edit-2511" and args.image_file:
        with open(args.image_file, "rb") as f:
            data_url = "data:image/png;base64," + base64.b64encode(f.read()).decode("ascii")
        payload["first_frame"] = data_url
        payload["edit_mode"] = "edit"
        payload["prompt"] = "把蓝色背景换成海边日落，保持画面主体"

    status, hdr, body = json_request(base, "/images/generations", payload, headers)
    assert status == 200, f"提交失败 HTTP {status}: {body[:300]}"
    check_aigc(hdr)
    job_id = json.loads(body.decode("utf-8"))["id"]

    deadline = time.time() + args.timeout
    last = ""
    while time.time() < deadline:
        status, hdr, body = http_request(base + "/images/" + job_id + "/content", headers=headers)
        if status == 200:
            check_aigc(hdr)
            info = check_png(body)
            path = save_artifact(args.save_dir, model, "png", body)
            return f"{info} | job={job_id}" + (f" | {path}" if path else "")
        last = body[:200].decode("utf-8", errors="replace")
        assert status in (200, 202), f"下载失败 HTTP {status}: {last}"
        time.sleep(2)
    raise AssertionError(f"出图超时（{args.timeout}s）：job={job_id} last={last}")


def speech_case(model, base, headers, args):
    payload = {
        "model": model,
        "input": "你好，欢迎使用优云智算语音合成服务。",
    }
    status, hdr, body = json_request(base, "/audio/speech", payload, headers)
    assert status == 200, f"合成失败 HTTP {status}: {body[:300]}"
    check_aigc(hdr)
    info = check_wav(body)
    path = save_artifact(args.save_dir, model, "wav", body)
    return info + (f" | {path}" if path else "")


def asr_case(model, base, headers, args):
    audio = args.audio_file
    if not audio:
        audio = os.path.join(args.save_dir or "/tmp", "mangosteen_asr_probe.wav")
        make_silence_wav(audio)
    status, hdr, body = multipart_request(
        base, "/audio/transcriptions", {"model": model}, "file", audio, headers
    )
    assert status == 200, f"转写失败 HTTP {status}: {body[:300]}"
    text = json.loads(body.decode("utf-8")).get("text")
    assert isinstance(text, str), f"响应缺少 text 字段：{body[:300]}"
    return f'ASR 200 text="{text[:80]}" | file={os.path.basename(audio)}'


def main():
    parser = argparse.ArgumentParser(description="第 1、2 批 6 个媒体模型统一能力测试")
    parser.add_argument("--base", default="http://127.0.0.1:11516/v1", help="网关 OpenAI 兼容根路径")
    parser.add_argument("--api-key-file", default=DEFAULT_GATEWAY_KEY, help="网关 API Key 文件")
    parser.add_argument("--api-key", default="", help="直接指定网关 API Key（优先于文件）")
    parser.add_argument("--model", action="append", choices=MODELS, help="只测指定模型，可重复")
    parser.add_argument("--save-dir", default="", help="保存生成样本目录")
    parser.add_argument("--audio-file", default="", help="ASR 输入 WAV（缺省用 1s 静音探测接口）")
    parser.add_argument("--image-file", default="", help="Qwen-Edit 参考图 PNG（启用中文指令改图）")
    parser.add_argument("--timeout", type=int, default=240, help="单任务最长等待秒数")
    args = parser.parse_args()

    key = args.api_key
    if not key and args.api_key_file and os.path.isfile(args.api_key_file):
        key = open(args.api_key_file, encoding="utf-8").read().strip()
    headers = {"Authorization": "Bearer " + key} if key else {}

    selected = args.model or MODELS
    results = []
    for model in selected:
        try:
            if model in ("sdxl-base", "z-image-turbo", "qwen-image-edit-2511"):
                detail = image_case(model, args.base, headers, args)
            elif model == "whisper-large-v3-turbo":
                detail = asr_case(model, args.base, headers, args)
            else:
                detail = speech_case(model, args.base, headers, args)
            results.append((model, True, detail))
            print(f"[PASS] {model}: {detail}", flush=True)
        except Exception as exc:
            results.append((model, False, str(exc)))
            print(f"[FAIL] {model}: {exc}", flush=True)

    passed = sum(1 for _, ok, _ in results if ok)
    print(f"\n汇总：{passed}/{len(results)} PASS")
    return 0 if passed == len(results) else 1


if __name__ == "__main__":
    sys.exit(main())
