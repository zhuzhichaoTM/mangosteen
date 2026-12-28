#!/usr/bin/env python3
"""OpenAI 兼容音频服务（ASR / TTS），供 Mangosteen audio-service 引擎使用。

环境变量：
  AUDIO_TASK       asr | tts
  AUDIO_BACKEND    whisper | kokoro
  AUDIO_MODEL_DIR  模型目录（引擎建好的 /model 只读软链）
  AUDIO_PORT       默认 8001
  AUDIO_DEVICE     auto | cpu | cuda
"""
import io
import os
import wave
from contextlib import asynccontextmanager

from fastapi import FastAPI, File, Form, HTTPException, UploadFile
from fastapi.responses import Response

TASK = os.getenv("AUDIO_TASK", "asr").strip().lower()
BACKEND = os.getenv("AUDIO_BACKEND", "whisper").strip().lower()
MODEL_DIR = os.getenv("AUDIO_MODEL_DIR", "").strip()
DEVICE = os.getenv("AUDIO_DEVICE", "auto").strip().lower()

_engine = None


def _select_device():
    import torch

    if DEVICE == "cpu":
        return "cpu"
    return "cuda" if torch.cuda.is_available() else "cpu"


def load_whisper():
    """优先 CTranslate2（faster-whisper），否则直接加载 OpenAI .pt（transformers）。"""
    if os.path.isfile(os.path.join(MODEL_DIR, "model.bin")):
        from faster_whisper import WhisperModel

        device = _select_device()
        compute = "float16" if device == "cuda" else "int8"
        return {
            "kind": "faster-whisper",
            "model": WhisperModel(MODEL_DIR, device=device, compute_type=compute),
        }
    if os.path.isfile(os.path.join(MODEL_DIR, "model.pt")) or os.path.isfile(
        os.path.join(MODEL_DIR, "pytorch_model.bin")
    ):
        import torch
        from transformers import WhisperForConditionalGeneration, WhisperProcessor

        device = _select_device()
        dtype = torch.float16 if device == "cuda" else torch.float32
        processor = WhisperProcessor.from_pretrained(MODEL_DIR)
        model = WhisperForConditionalGeneration.from_pretrained(
            MODEL_DIR, torch_dtype=dtype
        ).to(device)
        model.eval()
        return {"kind": "transformers", "model": model, "processor": processor, "device": device}
    raise RuntimeError(f"Whisper 权重目录缺少 model.bin 或 model.pt：{MODEL_DIR}")


def load_kokoro():
    from kokoro import KPipeline

    if not os.path.isdir(MODEL_DIR):
        raise RuntimeError(f"Kokoro 权重目录不存在：{MODEL_DIR}")
    return {"kind": "kokoro", "pipeline": KPipeline(lang_code="a", repo_folder=MODEL_DIR)}


def transcribe_whisper(audio_bytes: bytes, language=None, task="transcribe"):
    import numpy as np
    import soundfile as sf

    samples, sample_rate = sf.read(io.BytesIO(audio_bytes), dtype="float32")
    if samples.ndim > 1:
        samples = samples.mean(axis=1)
    if sample_rate != 16000:
        import torch
        import torchaudio.functional as F

        waveform = torch.from_numpy(samples).unsqueeze(0)
        samples = F.resample(waveform, sample_rate, 16000).squeeze(0).numpy()

    eng = _engine
    if eng["kind"] == "faster-whisper":
        segments, _info = eng["model"].transcribe(
            samples, language=language, task=task, vad_filter=True
        )
        parts = [s.text for s in segments]
        return "".join(parts).strip(), {"language": language, "task": task}

    import torch

    processor, model, device = eng["processor"], eng["model"], eng["device"]
    inputs = processor(samples, sampling_rate=16000, return_tensors="pt")
    input_features = inputs.input_features.to(device=device, dtype=model.dtype)
    forced = processor.get_decoder_prompt_ids(language=language, task=task)
    with torch.no_grad():
        predicted = model.generate(input_features, forced_decoder_ids=forced)
    text = processor.batch_decode(predicted, skip_special_tokens=True)[0]
    return text.strip(), {"language": language, "task": task}


def synthesize_kokoro(text: str, voice: str, speed: float, fmt: str):
    import numpy as np

    pipeline = _engine["pipeline"]
    chunks = []
    for _graphemes, _phonemes, audio in pipeline(text, voice=voice, speed=speed):
        chunks.append(np.asarray(audio, dtype=np.float32))
    if not chunks:
        raise RuntimeError("Kokoro 未生成音频")
    pcm = np.concatenate(chunks)
    buf = io.BytesIO()
    with wave.open(buf, "wb") as wf:
        wf.setnchannels(1)
        wf.setsampwidth(2)
        wf.setframerate(24000)
        wf.writeframes((np.clip(pcm, -1.0, 1.0) * 32767).astype("<i2").tobytes())
    wav_bytes = buf.getvalue()
    if fmt in ("wav", ""):
        return wav_bytes, "audio/wav"
    # mp3 / opus / flac 由 ffmpeg 转码（平台镜像已预装）
    import subprocess

    codec = {"mp3": ("libmp3lame", "audio/mpeg"), "opus": ("libopus", "audio/ogg"), "flac": ("flac", "audio/flac")}
    if fmt not in codec:
        raise HTTPException(status_code=400, detail=f"不支持的 response_format: {fmt}")
    c, mime = codec[fmt]
    proc = subprocess.run(
        ["ffmpeg", "-v", "error", "-f", "wav", "-i", "pipe:0", "-c:a", c, "-f", fmt, "pipe:1"],
        input=wav_bytes,
        capture_output=True,
        check=True,
    )
    return proc.stdout, mime


@asynccontextmanager
async def lifespan(app: FastAPI):
    global _engine
    if TASK == "asr":
        _engine = load_whisper()
    elif TASK == "tts":
        _engine = load_kokoro()
    else:
        raise RuntimeError(f"未知 AUDIO_TASK: {TASK}")
    yield
    _engine = None


app = FastAPI(title="Mangosteen Audio Service", lifespan=lifespan)


@app.get("/health")
def health():
    return {"status": "ok", "task": TASK, "backend": BACKEND, "model_dir": MODEL_DIR}


@app.get("/v1/models")
def models():
    return {"object": "list", "data": [{"id": os.path.basename(MODEL_DIR), "object": "model"}]}


@app.post("/v1/audio/transcriptions")
async def transcriptions(
    file: UploadFile = File(...),
    model: str = Form(default="whisper-large-v3-turbo"),
    language: str = Form(default=None),
    response_format: str = Form(default="json"),
    task: str = Form(default="transcribe"),
):
    if TASK != "asr":
        raise HTTPException(status_code=400, detail="当前服务不是 ASR 任务")
    data = await file.read()
    if not data:
        raise HTTPException(status_code=400, detail="音频文件为空")
    try:
        text, meta = transcribe_whisper(data, language=language, task=task)
    except Exception as e:
        raise HTTPException(status_code=500, detail=f"转写失败: {e}") from e
    if response_format == "verbose_json":
        return {"text": text, **meta}
    return {"text": text}


@app.post("/v1/audio/translations")
async def translations(
    file: UploadFile = File(...),
    model: str = Form(default="whisper-large-v3-turbo"),
    response_format: str = Form(default="json"),
):
    return await transcriptions(file, model, None, response_format, "translate")


@app.post("/v1/audio/speech")
async def speech(payload: dict):
    if TASK != "tts":
        raise HTTPException(status_code=400, detail="当前服务不是 TTS 任务")
    text = str(payload.get("input") or "").strip()
    if not text:
        raise HTTPException(status_code=400, detail="缺少 input 文本")
    voice = str(payload.get("voice") or "af_heart")
    speed = float(payload.get("speed") or 1.0)
    fmt = str(payload.get("response_format") or "wav").lower()
    try:
        audio, mime = synthesize_kokoro(text, voice, speed, fmt)
    except HTTPException:
        raise
    except Exception as e:
        raise HTTPException(status_code=500, detail=f"语音合成失败: {e}") from e
    return Response(content=audio, media_type=mime, headers={"X-AIGC-Generated": "1"})
