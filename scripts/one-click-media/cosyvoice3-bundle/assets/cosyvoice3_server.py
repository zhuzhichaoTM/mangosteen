#!/usr/bin/env python3
"""CosyVoice3 OpenAI 兼容语音合成服务（对齐 CosyVoice3-API，MODEL_DIR 指向本地 /model 软链）。

- /health、/v1/models、/v1/voices
- /v1/audio/speech（JSON body，OpenAI 兼容）
- /v1/audio/speech/clone（multipart，3 秒零样本音色克隆）
- /v1/voices/register（multipart，注册音色）
- 所有合成响应附 `X-AIGC-Generated: 1`（《人工智能生成合成内容标识办法》显式标识）
"""
import io
import os
import sys
import tempfile
import wave
from contextlib import asynccontextmanager
from typing import Optional

import numpy as np
import soundfile as sf
import torch
import torchaudio
from fastapi import FastAPI, File, Form, HTTPException, UploadFile
from fastapi.responses import Response, StreamingResponse
from pydantic import BaseModel

MODEL_DIR = os.getenv("MODEL_DIR", "/model/ModelScope/FunAudioLLM/Fun-CosyVoice3-0.5B-2512")
COSYVOICE_ASSET = os.getenv("COSYVOICE_ASSET", "")
FP16 = os.getenv("FP16", "true").lower() == "true"
SAMPLE_RATE = 24000
DEFAULT_VOICE = "default"
DEFAULT_PROMPT_TEXT = "You are a helpful assistant.<|endofprompt|>希望你以后能够做的比我还好呦。"

_model = None
_voices = {}


def _default_prompt_wav():
    candidates = [
        os.path.join(COSYVOICE_ASSET, "zero_shot_prompt.wav"),
        os.path.join(os.path.dirname(MODEL_DIR), "asset", "zero_shot_prompt.wav"),
        os.path.join(MODEL_DIR, "asset", "zero_shot_prompt.wav"),
    ]
    for p in candidates:
        if os.path.isfile(p):
            return p
    return ""


def _install_audio_compat():
    """绕开 torchaudio.load -> TorchCodec 的 FFmpeg ABI 依赖，仅替换 CosyVoice 的 load_wav。

    基础镜像配套 torchaudio 2.11.1 即使在 backend='soundfile' 下也强制加载
    libtorchcodec_core*.so；这些库与镜像内 FFmpeg 4 的符号不兼容。CosyVoice 只需
    读取本地 WAV 并重采样，直接用 soundfile + torchaudio.transforms.Resample 等价实现。
    """
    import cosyvoice.utils.file_utils as file_utils

    def load_wav(wav, target_sr, min_sr=16000):
        data, sample_rate = sf.read(wav, dtype="float32", always_2d=True)
        speech = torch.from_numpy(data.T).contiguous()
        if speech.shape[0] > 1:
            speech = speech.mean(dim=0, keepdim=True)
        if sample_rate != target_sr:
            assert sample_rate >= min_sr, (
                "wav sample rate {} must be greater than {}".format(sample_rate, target_sr)
            )
            speech = torchaudio.transforms.Resample(
                orig_freq=sample_rate, new_freq=target_sr
            )(speech)
        return speech

    file_utils.load_wav = load_wav
    frontend = sys.modules.get("cosyvoice.cli.frontend")
    if frontend is not None:
        frontend.load_wav = load_wav


@asynccontextmanager
async def lifespan(app: FastAPI):
    global _model
    _install_audio_compat()
    from cosyvoice.cli.cosyvoice import AutoModel

    if not os.path.isfile(os.path.join(MODEL_DIR, "cosyvoice3.yaml")):
        raise RuntimeError(f"MODEL_DIR 不是有效的 CosyVoice3 权重目录：{MODEL_DIR}")
    _model = AutoModel(model_dir=MODEL_DIR, fp16=FP16)
    _voices.clear()
    prompt_wav = _default_prompt_wav()
    if prompt_wav:
        _voices[DEFAULT_VOICE] = (DEFAULT_PROMPT_TEXT, prompt_wav)
    yield
    _model = None


app = FastAPI(title="CosyVoice3-API", version="0.2.0", lifespan=lifespan)


@app.get("/health")
async def health():
    return {
        "status": "ok" if _model else "loading",
        "model": MODEL_DIR,
        "fp16": FP16,
        "voices": sorted(_voices.keys()),
    }


@app.get("/v1/models")
async def list_models():
    return {
        "object": "list",
        "data": [{"id": "cosyvoice3-0.5b", "object": "model", "owned_by": "FunAudioLLM"}],
    }


@app.get("/v1/voices")
async def list_voices():
    return {"voices": sorted(_voices.keys())}


class SpeechRequest(BaseModel):
    model: Optional[str] = "cosyvoice3-0.5b"
    input: str
    voice: Optional[str] = DEFAULT_VOICE
    response_format: str = "wav"
    speed: float = 1.0
    stream: bool = False


@app.post("/v1/audio/speech")
async def text_to_speech(req: SpeechRequest):
    if not _model:
        raise HTTPException(status_code=503, detail="Model not loaded")
    text = req.input.strip()
    if not text:
        raise HTTPException(status_code=400, detail="Input text is empty")
    voice = req.voice or DEFAULT_VOICE
    if voice not in _voices:
        raise HTTPException(
            status_code=400,
            detail=f"Voice '{voice}' not found. Available: {sorted(_voices.keys())}",
        )
    prompt_text, prompt_wav = _voices[voice]
    headers = {"X-AIGC-Generated": "1", "X-Sample-Rate": str(SAMPLE_RATE)}
    if req.stream:
        return StreamingResponse(
            _stream_synthesis(text, prompt_text, prompt_wav, req.speed),
            media_type="audio/pcm",
            headers={**headers, "X-Channels": "1", "X-Bit-Depth": "16"},
        )
    audio = _synthesize(text, prompt_text, prompt_wav, req.speed)
    return Response(content=_to_wav(audio), media_type="audio/wav", headers=headers)


@app.post("/v1/audio/speech/clone")
async def clone_speech(
    input: str = Form(...),
    prompt_text: str = Form(...),
    prompt_wav: UploadFile = File(...),
    speed: float = Form(default=1.0),
):
    if not _model:
        raise HTTPException(status_code=503, detail="Model not loaded")
    if not input.strip():
        raise HTTPException(status_code=400, detail="Input text is empty")
    data = await prompt_wav.read()
    with tempfile.NamedTemporaryFile(suffix=".wav", delete=False) as tmp:
        tmp.write(data)
        tmp_path = tmp.name
    try:
        audio = _synthesize(input, prompt_text, tmp_path, speed)
    finally:
        os.unlink(tmp_path)
    return Response(
        content=_to_wav(audio),
        media_type="audio/wav",
        headers={"X-AIGC-Generated": "1", "X-Sample-Rate": str(SAMPLE_RATE)},
    )


@app.post("/v1/voices/register")
async def register_voice(
    voice_id: str = Form(...),
    prompt_text: str = Form(...),
    prompt_wav: UploadFile = File(...),
):
    """注册音色仅保存在本进程内存，不写 /model 共享卷。"""
    if not _model:
        raise HTTPException(status_code=503, detail="Model not loaded")
    if not voice_id.strip() or not prompt_text.strip():
        raise HTTPException(status_code=400, detail="voice_id / prompt_text 不能为空")
    if voice_id in _voices:
        raise HTTPException(status_code=409, detail=f"Voice '{voice_id}' already exists")
    data = await prompt_wav.read()
    with tempfile.NamedTemporaryFile(suffix=".wav", delete=False) as tmp:
        tmp.write(data)
        tmp_path = tmp.name
    try:
        _voices[voice_id] = (prompt_text, tmp_path)
    except Exception as e:
        os.unlink(tmp_path)
        raise HTTPException(status_code=500, detail=f"Failed to register voice: {e}")
    return {"status": "ok", "voice_id": voice_id, "total_voices": len(_voices)}


@app.delete("/v1/voices/{voice_id}")
async def delete_voice(voice_id: str):
    if voice_id == DEFAULT_VOICE:
        raise HTTPException(status_code=400, detail="内置 default 音色不可删除")
    if voice_id not in _voices:
        raise HTTPException(status_code=404, detail=f"Voice '{voice_id}' not found")
    _, path = _voices.pop(voice_id)
    if os.path.isfile(path):
        os.unlink(path)
    return {"status": "ok", "deleted": voice_id, "remaining_voices": len(_voices)}


def _synthesize(text: str, prompt_text: str, prompt_wav: str, speed: float) -> np.ndarray:
    chunks = []
    for out in _model.inference_zero_shot(
        text, prompt_text, prompt_wav, stream=False, speed=speed
    ):
        chunks.append(out["tts_speech"].numpy().flatten())
    if not chunks:
        raise RuntimeError("CosyVoice3 未产出音频")
    return np.concatenate(chunks)


def _stream_synthesis(text: str, prompt_text: str, prompt_wav: str, speed: float):
    for out in _model.inference_zero_shot(
        text, prompt_text, prompt_wav, stream=True, speed=speed
    ):
        chunk = np.clip(out["tts_speech"].numpy().flatten(), -1.0, 1.0)
        yield (chunk * 32767).astype(np.int16).tobytes()


def _to_wav(audio: np.ndarray) -> bytes:
    pcm = (np.clip(audio, -1.0, 1.0) * 32767).astype(np.int16)
    buf = io.BytesIO()
    with wave.open(buf, "wb") as wf:
        wf.setnchannels(1)
        wf.setsampwidth(2)
        wf.setframerate(SAMPLE_RATE)
        wf.writeframes(pcm.tobytes())
    return buf.getvalue()
