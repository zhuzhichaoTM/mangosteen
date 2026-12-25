# MiniMax-H3 复刻 · 7 工作流可调参数完整归档

> **使用入口**：在 mangosteen 中部署、调用与运维见 [`MINIMAX-H3-USAGE.md`](MINIMAX-H3-USAGE.md)；本文为 7 条作者工作流参数的权威清单。
> 数据来源：目标机 `117.50.178.245:23` 线上 `/object_info`（2519 个注册节点）+ 7 个作者 UI 工作流 JSON 实测审计。
> 归档日期：2026-12-24。所有参数均为**前端可配置控件**，磁盘上的作者工作流 JSON 保持零改动。

## 一、参数分层与修改原则

| 层级 | 包含参数 | 调整影响 | 建议 |
|---|---|---|---|
| L1 日常创作 | 时长、提示词、参考图、画幅比例、随机种子 | 改变画面内容与时长 | 常规修改，随时可调 |
| L2 风格与采样 | 步数、scheduler、采样器、shift_video/audio、LoRA 及强度、megapixels | 改变画质、风格、耗时与显存 | 3090 上 `megapixels` 建议 ≤1.0 |
| L3 性能与高级 | SolAttnMiniMax、BlockCacheT8、Loader 权重精度、编码输出 | 改变加速路径、显存占用与封装 | 无调优需求保持作者默认值 |

**修改方式**：UI 中直接编辑对应节点的控件后运行；或在提交 API prompt 时仅修改内存副本（`assets/workflows/*.json` 不改动）。

## 二、时长与帧数机制（核心）

除 Easy 外的 6 个工作流用 `PrimitiveFloat.value`、Easy 工作流用 `MiniMaxH3Easy.seconds` 作为时长输入 `a`，
再经 `ComfyMathExpression` 统一换算帧数：

```text
length = max(5, round(a * 24)) + (5 - (max(5, round(a * 24)) % 17))
```

| 时长 a | 帧数 | 实际成片时长 @24fps | 说明 |
|---:|---:|---:|---|
| 5 s | 124 | 5.17 s | 首轮 3090 全量验收值 |
| 10 s | 243 | 10.13 s | 本轮提升测试值 |
| 15 s | 362 | 15.08 s | `H3_文+图生视频` / `H3多参` 作者默认值 |

注意：`VHS_VideoCombine.frame_rate` / `CreateVideo.fps` 固定 24，无需随时长改动；
提示词内的时间轴分段（如 `[0秒-3秒]`）与作者标题中的「5秒/10秒/15秒」仅为文案，不会自动联动帧数。

## 三、7 工作流差异总览

| # | 工作流 | 定位 | 时长入口 | 默认时长 | 采样步数 | 分辨率控制 | 加速组合 |
|---:|---|---|---|---:|---:|---|---|
| 1 | H3文生_lora加速_Larryvrh | 文生音视频 FL2VA | PrimitiveFloat(133) | 5s | beta / 6 | ResolutionSelector 16:9, 0.7MP | TurboLoRA 4步 |
| 2 | H3图生_lora加速_Larryvrh | 单图生音视频 FL2VA | PrimitiveFloat(135) | 5s | simple / 8 | ImageScale 0.75MP | TurboLoRA 4步 |
| 3 | T8-双时钟l_lightx2v加速-图片比例自适应 | FL2VA 图生 + LightX2V | PrimitiveFloat(14) | 10s | dual_clock_euler / 4 | ImageScale 0.8MP | LightX2V LoRA + SolAttnMiniMax |
| 4 | T8-H3加速lora-双时钟采样4步工作流 | T8 双时钟 + Larryvrh | PrimitiveFloat(14) | 5s | dual_clock_euler / 8 | ImageScale 0.7MP | Turbo LoRA + SolAttnMiniMax |
| 5 | H3_Easy_仿即梦SD2.0提示词输入 | Easy 一站式多模式 | MiniMaxH3Easy(2).seconds | 5s | simple / 8 | 9:16, 720P, 1344×768 | lightx2v 8步 LoRA + SolAttnMiniMax |
| 6 | H3_文+图生视频_真实电影感lora_工作流 | 文+图 + 电影质感 | PrimitiveFloat(337) | 15s | beta / 10 | ResolutionSelector 16:9, 0.7MP | 电影质感 LoRA 0.7 + lightx2v 8步 + BlockCacheT8 + SolAttnMiniMax |
| 7 | H3多参_lora加速_Larryvrh | 首尾帧/多参考 Ref2VA | PrimitiveFloat(132) | 15s | simple / 12 | ResolutionSelector 16:9, 1.0MP | 电影质感 LoRA + SolAttnMiniMax |

## 四、逐工作流可调参数清单

表中「节点」列为 UI 节点 ID；SolAttnMiniMax 的 12 项高级参数在 5 个工作流中取值完全一致，统一列于 §五.1。

### 4.1 H3文生_lora加速_Larryvrh.json

- **定位**：文生音视频 · FL2VA · Larryvrh 4 步 Turbo LoRA
- **链路**：UNETLoader(FL2VA) + CLIPLoader(int8_convrot) + MiniMaxH3ImageToVideo + BasicScheduler(beta,6) + MiniMaxH3TurboLoRA + CreateVideo → SaveVideo
- **时长入口**：PrimitiveFloat(133).value = 5；实际生效节点数 20，可调控件 28 项

| 节点 | 节点类型 | 参数 | 当前值 | 类型 / 范围 | 作用 |
|---:|---|---|---|---|---|
| 119 | `VAELoader` | `vae_name` | `minimax_h3_video_vae_fp16.safetensors` | [['minimax_h3_audio_vae_fp32.safetensors', 'minimax_h3_video_vae_fp16.safetensors', 'pixel_space']] | 视频/音频 VAE 权重 |
| 120 | `VAELoader` | `vae_name` | `minimax_h3_audio_vae_fp32.safetensors` | [['minimax_h3_audio_vae_fp32.safetensors', 'minimax_h3_video_vae_fp16.safetensors', 'pixel_space']] | 视频/音频 VAE 权重 |
| 129 | `RandomNoise` | `noise_seed` | `21393026990048` | INT [0,18446744073709551615] | 随机种子；固定种子可复现，随机化可换构图 |
| 128 | `CLIPLoader` | `clip_name` | `qwen3vl_32b_minimax_h3_int8_convrot.safetensors` | [['qwen3vl_32b_minimax_h3_int8_convrot.safetensors', 'qwen3vl_32b_minimax_h3_nvfp4_awq.safetensors']] | Qwen3-VL 文本编码器 |
| 128 | `CLIPLoader` | `device` | `default` | COMBO；选项: default / cpu | 文本编码器驻留设备（default / cpu） |
| 128 | `CLIPLoader` | `type` | `minimax` | [['stable_diffusion', 'stable_cascade', 'sd3', 'stable_audio', 'mochi', 'ltxv', 'pixart', 'cosmos', 'lumina2', 'wan', 'hidream', 'chroma', 'ace', 'omnigen2', 'qwen_image', 'hunyuan_image', 'flux2', 'ovis', 'longcat_image', 'cogvideox', 'lens', 'pixeldit', 'ideogram4', 'boogu', 'krea2', 'joyimage', 'mage', 'minimax', 'yue2', 'flux3', 'moss_image', 'fibo2', 'pan2']] | CLIP 类型，H3 固定 minimax |
| 127 | `UNETLoader` | `unet_name` | `minimax_h3_fl2va_int8_convrot.safetensors` | [['minimax_h3_fl2va_int8_convrot.safetensors', 'minimax_h3_ref2va_int8_convrot.safetensors']] | 主扩散模型权重（FL2VA / Ref2VA int8_convrot） |
| 127 | `UNETLoader` | `weight_dtype` | `default` | COMBO；选项: default / fp8_e4m3fn / fp8_e4m3fn_fast / fp8_e5m2 | 权重精度（default） |
| 130 | `CreateVideo` | `bit_depth` | `8` | COMBO；选项: auto / 8 / 10 | 位深（8） |
| 130 | `CreateVideo` | `chroma_subsampling` | `auto` | COMBO；选项: auto / 444 / 422 / 420 / none | 色度抽样 |
| 130 | `CreateVideo` | `codec` | `none` | COMBO；选项: none / auto / h264 / av1 / prores | 内部视频编码（none 表示交给 SaveVideo） |
| 130 | `CreateVideo` | `color_space` | `sRGB` | COMBO；选项: sRGB / HDR / HDR PQ | 色彩空间（sRGB） |
| 130 | `CreateVideo` | `fps` | `24` | FLOAT [1.0,120.0] step=1.0 | CreateVideo 输出帧率（24） |
| 133 | `PrimitiveFloat` | `value` | `5` | FLOAT [-9223372036854775807,9223372036854775807] step=0.1 | 时长驱动变量 a（秒），经 ComfyMathExpression 换算为帧数；改这里即可统一改生成时长 |
| 132 | `ComfyMathExpression` | `expression` | `max(5, round(a * 24)) + (5 - (max(5, round(a * 24)) % 17)) ...` | STRING | 帧数公式：max(5, round(a*24)) + (5 - (结果 % 17))，保证符合模型 17n+5 帧约束 |
| 115 | `ResolutionSelector` | `aspect_ratio` | `16:9 (Widescreen)` | COMBO；选项: 1:1 (Square) / 2:3 (Portrait Photo) / 3:2 (Photo) / 3:4 (Portrait Standard) / 4:3 (Standard) / 9:16 (Portrait Widescreen) / 16:9 (Widescreen) / 21:9 (Ultrawide) | 输出画幅比例（1:1 / 16:9 / 9:16 / 21:9 等） |
| 115 | `ResolutionSelector` | `megapixels` | `0.7` | FLOAT [0.1,16.0] step=0.01 | 输出总像素数（MP），直接决定显存与耗时，3090 建议 ≤1.0 |
| 115 | `ResolutionSelector` | `multiple` | `32` | INT [8,128] step=4 | 宽高对齐步长（32 的倍数，便于 VAE 下采样） |
| 92 | `SaveVideo` | `codec` | `auto` | COMFY_DYNAMICCOMBO_V3；选项: auto / h264 / av1 / prores | 视频编码器（auto → h264） |
| 92 | `SaveVideo` | `filename_prefix` | `video/MiniMax_H3` | STRING | 输出文件名前缀（可含子目录） |
| 92 | `SaveVideo` | `format` | `auto` | COMFY_DYNAMICCOMBO_V3；选项: auto / mp4 / mkv / webm / mov | 封装格式（auto） |
| 131 | `MiniMaxH3ImageToVideo` | `prompt` | `<多行提示词：[0秒-3秒] 从雾气弥漫的废弃神殿内景开始。保持构图1秒，然后以极缓慢的推进镜头穿过坍塌的石柱群，朝向神殿中央一座高耸…>` | STRING | 主提示词；支持时间轴分段、@图片N 引用及 integrated_multimodal_description 格式 |
| 124 | `BasicScheduler` | `denoise` | `1` | FLOAT [0.0,1.0] step=0.01 | 去噪强度，1.0 为完整重绘 |
| 124 | `BasicScheduler` | `scheduler` | `beta` | COMBO；选项: simple / sgm_uniform / karras / exponential / ddim_uniform / beta / normal / linear_quadratic / kl_optimal | 噪声调度器（simple / beta / karras / sgm_uniform 等） |
| 124 | `BasicScheduler` | `steps` | `6` | INT [1,10000] | 去噪步数；Turbo LoRA 通常 4~8 步，电影感 LoRA 10~12 步 |
| 136 | `MiniMaxH3TurboLoRA` | `lora_name` | `minimax_h3_turbo_4步加速_comfyui.safetensors` | [['Minimax H3真实电影质感V0.1.safetensors', 'lightx2v-h3/minimax_h3_fl2v_turbo_4step_v0.1_comfyui_alpha8-T8-convert.safetensors', 'lightx2v-h3/minimax_h3_fl2v_turbo_4step_v1.0_768p_comfyui_bf16.safetensors', 'lightx2v-h3/minimax_h3_fl2v_turbo_4step_v1.1_768p_comfyui_bf16.safetensors', 'lightx2v-h3/minimax_h3_fl2v_turbo_8step_v1.0_768p_comfyui_bf16.safetensors', 'lightx2v-h3/minimax_h3_fl2v_turbo_8step_v1.0_comfyui_bf16.safetensors', 'lightx2v-h3/minimax_h3_ref2v_turbo_4step_v0.1_comfyui_bf16.safetensors', 'minimax_h3_turbo_4步加速_comfyui.safetensors']] | Turbo 加速 LoRA（4 步加速权重） |
| 136 | `MiniMaxH3TurboLoRA` | `low_vram` | `False` | BOOLEAN | 低显存模式开关（int8 权重分块） |
| 136 | `MiniMaxH3TurboLoRA` | `strength` | `1` | FLOAT [-10.0,10.0] step=0.01 | Turbo LoRA 强度，默认 1.0 |

### 4.2 H3图生_lora加速_Larryvrh.json

- **定位**：单图生音视频 · FL2VA · Larryvrh 4 步 Turbo LoRA
- **链路**：LoadImage → ImageScaleToTotalPixels → MiniMaxH3ImageToVideo + BasicScheduler(simple,8) + MiniMaxH3TurboLoRA + CreateVideo → SaveVideo
- **时长入口**：PrimitiveFloat(135).value = 5；实际生效节点数 22，可调控件 29 项

| 节点 | 节点类型 | 参数 | 当前值 | 类型 / 范围 | 作用 |
|---:|---|---|---|---|---|
| 121 | `VAELoader` | `vae_name` | `minimax_h3_video_vae_fp16.safetensors` | [['minimax_h3_audio_vae_fp32.safetensors', 'minimax_h3_video_vae_fp16.safetensors', 'pixel_space']] | 视频/音频 VAE 权重 |
| 122 | `VAELoader` | `vae_name` | `minimax_h3_audio_vae_fp32.safetensors` | [['minimax_h3_audio_vae_fp32.safetensors', 'minimax_h3_video_vae_fp16.safetensors', 'pixel_space']] | 视频/音频 VAE 权重 |
| 130 | `CLIPLoader` | `clip_name` | `qwen3vl_32b_minimax_h3_nvfp4_awq.safetensors` | [['qwen3vl_32b_minimax_h3_int8_convrot.safetensors', 'qwen3vl_32b_minimax_h3_nvfp4_awq.safetensors']] | Qwen3-VL 文本编码器 |
| 130 | `CLIPLoader` | `device` | `default` | COMBO；选项: default / cpu | 文本编码器驻留设备（default / cpu） |
| 130 | `CLIPLoader` | `type` | `minimax` | [['stable_diffusion', 'stable_cascade', 'sd3', 'stable_audio', 'mochi', 'ltxv', 'pixart', 'cosmos', 'lumina2', 'wan', 'hidream', 'chroma', 'ace', 'omnigen2', 'qwen_image', 'hunyuan_image', 'flux2', 'ovis', 'longcat_image', 'cogvideox', 'lens', 'pixeldit', 'ideogram4', 'boogu', 'krea2', 'joyimage', 'mage', 'minimax', 'yue2', 'flux3', 'moss_image', 'fibo2', 'pan2']] | CLIP 类型，H3 固定 minimax |
| 131 | `RandomNoise` | `noise_seed` | `562767702262169` | INT [0,18446744073709551615] | 随机种子；固定种子可复现，随机化可换构图 |
| 132 | `CreateVideo` | `bit_depth` | `8` | COMBO；选项: auto / 8 / 10 | 位深（8） |
| 132 | `CreateVideo` | `chroma_subsampling` | `auto` | COMBO；选项: auto / 444 / 422 / 420 / none | 色度抽样 |
| 132 | `CreateVideo` | `codec` | `none` | COMBO；选项: none / auto / h264 / av1 / prores | 内部视频编码（none 表示交给 SaveVideo） |
| 132 | `CreateVideo` | `color_space` | `sRGB` | COMBO；选项: sRGB / HDR / HDR PQ | 色彩空间（sRGB） |
| 132 | `CreateVideo` | `fps` | `24` | FLOAT [1.0,120.0] step=1.0 | CreateVideo 输出帧率（24） |
| 134 | `ComfyMathExpression` | `expression` | `max(5, round(a * 24)) + (5 - (max(5, round(a * 24)) % 17)) ...` | STRING | 帧数公式：max(5, round(a*24)) + (5 - (结果 % 17))，保证符合模型 17n+5 帧约束 |
| 119 | `ImageScaleToTotalPixels` | `megapixels` | `0.75` | FLOAT [0.01,16.0] step=0.01 | 输入参考图缩放到的总像素数（MP），影响 token 数与显存 |
| 119 | `ImageScaleToTotalPixels` | `resolution_steps` | `32` | INT [1,256] | 缩放对齐步长 |
| 119 | `ImageScaleToTotalPixels` | `upscale_method` | `nearest-exact` | COMBO；选项: nearest-exact / bilinear / area / bicubic / lanczos | 缩放插值算法 |
| 114 | `LoadImage` | `image` | `古装白衣服.png` | COMBO；选项: example.png / 丝手帕.png / 人物捧花素材.jpg / 古装白衣服.png / 对打尾帧.png / 对打首帧.png / 开始起飞.png / 白衣武侠女剑.png | 从 ComfyUI/input 选择参考图文件 |
| 129 | `UNETLoader` | `unet_name` | `minimax_h3_fl2va_int8_convrot.safetensors` | [['minimax_h3_fl2va_int8_convrot.safetensors', 'minimax_h3_ref2va_int8_convrot.safetensors']] | 主扩散模型权重（FL2VA / Ref2VA int8_convrot） |
| 129 | `UNETLoader` | `weight_dtype` | `default` | COMBO；选项: default / fp8_e4m3fn / fp8_e4m3fn_fast / fp8_e5m2 | 权重精度（default） |
| 126 | `BasicScheduler` | `denoise` | `1` | FLOAT [0.0,1.0] step=0.01 | 去噪强度，1.0 为完整重绘 |
| 126 | `BasicScheduler` | `scheduler` | `simple` | COMBO；选项: simple / sgm_uniform / karras / exponential / ddim_uniform / beta / normal / linear_quadratic / kl_optimal | 噪声调度器（simple / beta / karras / sgm_uniform 等） |
| 126 | `BasicScheduler` | `steps` | `8` | INT [1,10000] | 去噪步数；Turbo LoRA 通常 4~8 步，电影感 LoRA 10~12 步 |
| 135 | `PrimitiveFloat` | `value` | `5` | FLOAT [-9223372036854775807,9223372036854775807] step=0.1 | 时长驱动变量 a（秒），经 ComfyMathExpression 换算为帧数；改这里即可统一改生成时长 |
| 92 | `SaveVideo` | `codec` | `auto` | COMFY_DYNAMICCOMBO_V3；选项: auto / h264 / av1 / prores | 视频编码器（auto → h264） |
| 92 | `SaveVideo` | `filename_prefix` | `video/MiniMax_H3` | STRING | 输出文件名前缀（可含子目录） |
| 92 | `SaveVideo` | `format` | `auto` | COMFY_DYNAMICCOMBO_V3；选项: auto / mp4 / mkv / webm / mov | 封装格式（auto） |
| 133 | `MiniMaxH3ImageToVideo` | `prompt` | `<多行提示词：# MiniMax H3 5秒古风MV完整提示词…>` | STRING | 主提示词；支持时间轴分段、@图片N 引用及 integrated_multimodal_description 格式 |
| 143 | `MiniMaxH3TurboLoRA` | `lora_name` | `minimax_h3_turbo_4步加速_comfyui.safetensors` | [['Minimax H3真实电影质感V0.1.safetensors', 'lightx2v-h3/minimax_h3_fl2v_turbo_4step_v0.1_comfyui_alpha8-T8-convert.safetensors', 'lightx2v-h3/minimax_h3_fl2v_turbo_4step_v1.0_768p_comfyui_bf16.safetensors', 'lightx2v-h3/minimax_h3_fl2v_turbo_4step_v1.1_768p_comfyui_bf16.safetensors', 'lightx2v-h3/minimax_h3_fl2v_turbo_8step_v1.0_768p_comfyui_bf16.safetensors', 'lightx2v-h3/minimax_h3_fl2v_turbo_8step_v1.0_comfyui_bf16.safetensors', 'lightx2v-h3/minimax_h3_ref2v_turbo_4step_v0.1_comfyui_bf16.safetensors', 'minimax_h3_turbo_4步加速_comfyui.safetensors']] | Turbo 加速 LoRA（4 步加速权重） |
| 143 | `MiniMaxH3TurboLoRA` | `low_vram` | `False` | BOOLEAN | 低显存模式开关（int8 权重分块） |
| 143 | `MiniMaxH3TurboLoRA` | `strength` | `1` | FLOAT [-10.0,10.0] step=0.01 | Turbo LoRA 强度，默认 1.0 |

### 4.3 T8-双时钟l_lightx2v加速-图片比例自适应.json

- **定位**：图生音视频 · FL2VA · T8 双时钟采样 + LightX2V 4 步 LoRA + SolAttnMiniMax
- **链路**：LoadImage → ImageScaleToTotalPixels + CR Prompt Text → MiniMaxH3AudioConditioningT8 → MiniMaxH3DualClockSamplerT8(4) + SolAttnMiniMax + LoraLoaderModelOnly(lightx2v) → VHS_VideoCombine
- **时长入口**：PrimitiveFloat(14).value = 10（作者默认即 10s）；实际生效节点数 19，可调控件 49 项

| 节点 | 节点类型 | 参数 | 当前值 | 类型 / 范围 | 作用 |
|---:|---|---|---|---|---|
| 3 | `CLIPLoader` | `clip_name` | `qwen3vl_32b_minimax_h3_nvfp4_awq.safetensors` | [['qwen3vl_32b_minimax_h3_int8_convrot.safetensors', 'qwen3vl_32b_minimax_h3_nvfp4_awq.safetensors']] | Qwen3-VL 文本编码器 |
| 3 | `CLIPLoader` | `device` | `default` | COMBO；选项: default / cpu | 文本编码器驻留设备（default / cpu） |
| 3 | `CLIPLoader` | `type` | `minimax` | [['stable_diffusion', 'stable_cascade', 'sd3', 'stable_audio', 'mochi', 'ltxv', 'pixart', 'cosmos', 'lumina2', 'wan', 'hidream', 'chroma', 'ace', 'omnigen2', 'qwen_image', 'hunyuan_image', 'flux2', 'ovis', 'longcat_image', 'cogvideox', 'lens', 'pixeldit', 'ideogram4', 'boogu', 'krea2', 'joyimage', 'mage', 'minimax', 'yue2', 'flux3', 'moss_image', 'fibo2', 'pan2']] | CLIP 类型，H3 固定 minimax |
| 4 | `VAELoader` | `vae_name` | `minimax_h3_video_vae_fp16.safetensors` | [['minimax_h3_audio_vae_fp32.safetensors', 'minimax_h3_video_vae_fp16.safetensors', 'pixel_space']] | 视频/音频 VAE 权重 |
| 5 | `VAELoader` | `vae_name` | `minimax_h3_audio_vae_fp32.safetensors` | [['minimax_h3_audio_vae_fp32.safetensors', 'minimax_h3_video_vae_fp16.safetensors', 'pixel_space']] | 视频/音频 VAE 权重 |
| 15 | `ComfyMathExpression` | `expression` | `max(5, round(a * 24)) + (5 - (max(5, round(a * 24)) % 17)) ...` | STRING | 帧数公式：max(5, round(a*24)) + (5 - (结果 % 17))，保证符合模型 17n+5 帧约束 |
| 6 | `MiniMaxH3AudioConditioningT8` | `add_source_as_reference` | `False` | BOOLEAN | 是否把源音频同时作为参考 |
| 6 | `MiniMaxH3AudioConditioningT8` | `allow_above_reference_area` | `True` | BOOLEAN | 是否允许超出参考图画幅区域 |
| 6 | `MiniMaxH3AudioConditioningT8` | `audio_denoise_strength` | `1` | FLOAT [0.0,1.0] step=0.01 | 音频去噪强度 0~1 |
| 6 | `MiniMaxH3AudioConditioningT8` | `audio_mode` | `native` | COMBO；选项: lock_source / remix_source / reference_only / native | 音频模式：native(原生生成) / lock_source(锁定源音频) / remix_source(重混) / reference_only(仅参考) |
| 6 | `MiniMaxH3AudioConditioningT8` | `prompt_primary_audio_ordinal` | `0` | INT [0,9] step=1 | 多音频输入时主音频序号（0~9） |
| 6 | `MiniMaxH3AudioConditioningT8` | `ref_image_size` | `match` | COMBO；选项: match / max | 参考图尺寸策略：match(匹配输出) / max(最大允许) |
| 6 | `MiniMaxH3AudioConditioningT8` | `reference_video_policy` | `official_2_to_15s` | COMBO；选项: official_2_to_15s / model_minimum | 参考视频时长策略：official_2_to_15s / model_minimum |
| 6 | `MiniMaxH3AudioConditioningT8` | `strict_prompt_tags` | `True` | BOOLEAN | 是否严格解析提示词中的 @图片N / 时间轴标签 |
| 6 | `MiniMaxH3AudioConditioningT8` | `task_type` | `I2VA` | COMBO；选项: auto / T2VA / I2VA / FL2VA / L2VA / Ref2VA / Hybrid | 任务类型自动识别或强制指定：auto / T2VA / I2VA / FL2VA / L2VA / Ref2VA / Hybrid |
| 1 | `UNETLoader` | `unet_name` | `minimax_h3_fl2va_int8_convrot.safetensors` | [['minimax_h3_fl2va_int8_convrot.safetensors', 'minimax_h3_ref2va_int8_convrot.safetensors']] | 主扩散模型权重（FL2VA / Ref2VA int8_convrot） |
| 1 | `UNETLoader` | `weight_dtype` | `default` | COMBO；选项: default / fp8_e4m3fn / fp8_e4m3fn_fast / fp8_e5m2 | 权重精度（default） |
| 9 | `RandomNoise` | `noise_seed` | `1121998429603485` | INT [0,18446744073709551615] | 随机种子；固定种子可复现，随机化可换构图 |
| 7 | `MiniMaxH3DualClockSamplerT8` | `sampler_name` | `dual_clock_euler` | COMBO；46 项枚举（如 dual_clock_euler / euler / euler_cfg_pp / euler_ancestral / euler_ancestral_cfg_pp …） | T8 双时钟专用采样器，默认 dual_clock_euler |
| 7 | `MiniMaxH3DualClockSamplerT8` | `scheduler` | `native_flow` | COMBO；选项: native_flow / beta57 / simple / sgm_uniform / karras / exponential / ddim_uniform / beta / normal / linear_quadratic / kl_optimal | 调度器，默认 native_flow（原生流匹配） |
| 7 | `MiniMaxH3DualClockSamplerT8` | `shift_audio` | `3` | FLOAT [0.01,100.0] step=0.01 | 音频时间轴 shift，控制音频分支噪声偏移 |
| 7 | `MiniMaxH3DualClockSamplerT8` | `shift_video` | `12` | FLOAT [0.01,100.0] step=0.01 | 视频时间轴 shift，控制视频分支噪声偏移 |
| 7 | `MiniMaxH3DualClockSamplerT8` | `steps` | `4` | INT [1,1000] | T8 双时钟采样步数（4 步 turbo / 8 步精细） |
| 14 | `PrimitiveFloat` | `value` | `10` | FLOAT [-9223372036854775807,9223372036854775807] step=0.1 | 时长驱动变量 a（秒），经 ComfyMathExpression 换算为帧数；改这里即可统一改生成时长 |
| 12 | `VHS_VideoCombine` | `filename_prefix` | `T8-light2v-4步-10秒` | STRING | 输出文件名前缀 |
| 12 | `VHS_VideoCombine` | `format` | `video/h264-mp4` | COMBO；14 项枚举（如 image/gif / image/webp / video/nvenc_av1-mp4 / video/h265-mp4 / video/nvenc_hevc-mp4 …） | 输出格式 video/h264-mp4 |
| 12 | `VHS_VideoCombine` | `frame_rate` | `24` | FLOAT [1,None] step=1 | 输出帧率 24fps |
| 12 | `VHS_VideoCombine` | `loop_count` | `0` | INT [0,100] step=1 | 循环次数（0 为不循环） |
| 12 | `VHS_VideoCombine` | `pingpong` | `False` | BOOLEAN | 是否乒乓回放 |
| 12 | `VHS_VideoCombine` | `save_output` | `True` | BOOLEAN | 是否写入 ComfyUI/output |
| 36 | `CR Prompt Text` | `prompt` | `<多行提示词：# 10秒FL2VA图生视频提示词（单参考图生视频，无独立首帧，卧室图为形象、场景、光影基准）…>` | STRING | 作者提示词文本框（中文分镜脚本，含素材与时间轴说明） |
| 37 | `LoadImage` | `image` | `开始起飞.png` | COMBO；选项: example.png / 丝手帕.png / 人物捧花素材.jpg / 古装白衣服.png / 对打尾帧.png / 对打首帧.png / 开始起飞.png / 白衣武侠女剑.png | 从 ComfyUI/input 选择参考图文件 |
| 45 | `ImageScaleToTotalPixels` | `megapixels` | `0.8` | FLOAT [0.01,16.0] step=0.01 | 输入参考图缩放到的总像素数（MP），影响 token 数与显存 |
| 45 | `ImageScaleToTotalPixels` | `resolution_steps` | `32` | INT [1,256] | 缩放对齐步长 |
| 45 | `ImageScaleToTotalPixels` | `upscale_method` | `nearest-exact` | COMBO；选项: nearest-exact / bilinear / area / bicubic / lanczos | 缩放插值算法 |
| 49 | `LoraLoaderModelOnly` | `lora_name` | `lightx2v-h3/minimax_h3_fl2v_turbo_4step_v0.1_comfyui_alpha8...` | [['Minimax H3真实电影质感V0.1.safetensors', 'lightx2v-h3/minimax_h3_fl2v_turbo_4step_v0.1_comfyui_alpha8-T8-convert.safetensors', 'lightx2v-h3/minimax_h3_fl2v_turbo_4step_v1.0_768p_comfyui_bf16.safetensors', 'lightx2v-h3/minimax_h3_fl2v_turbo_4step_v1.1_768p_comfyui_bf16.safetensors', 'lightx2v-h3/minimax_h3_fl2v_turbo_8step_v1.0_768p_comfyui_bf16.safetensors', 'lightx2v-h3/minimax_h3_fl2v_turbo_8step_v1.0_comfyui_bf16.safetensors', 'lightx2v-h3/minimax_h3_ref2v_turbo_4step_v0.1_comfyui_bf16.safetensors', 'minimax_h3_turbo_4步加速_comfyui.safetensors']] | 挂载到 UNET 的 LoRA（Turbo 或电影质感） |
| 49 | `LoraLoaderModelOnly` | `strength_model` | `1` | FLOAT [-100.0,100.0] step=0.01 | LoRA 权重强度（电影质感作者值 0.7） |
| 多节点 | `SolAttnMiniMax` | 12 项高级参数 | 与作者默认一致 | 见 §五.1 | 稀疏注意力加速，见 §五.1 全表 |

### 4.4 T8-H3加速lora-双时钟采样4步工作流.json

- **定位**：图生音视频 · T8 双时钟采样 + Larryvrh 4 步 LoRA + SolAttnMiniMax
- **链路**：LoadImage → ImageScaleToTotalPixels + CR Prompt Text → MiniMaxH3AudioConditioningT8 → MiniMaxH3DualClockSamplerT8(8) + SolAttnMiniMax + LoraLoaderBypassModelOnly → VHS_VideoCombine
- **时长入口**：PrimitiveFloat(14).value = 5；实际生效节点数 20，可调控件 49 项

| 节点 | 节点类型 | 参数 | 当前值 | 类型 / 范围 | 作用 |
|---:|---|---|---|---|---|
| 15 | `ComfyMathExpression` | `expression` | `max(5, round(a * 24)) + (5 - (max(5, round(a * 24)) % 17)) ...` | STRING | 帧数公式：max(5, round(a*24)) + (5 - (结果 % 17))，保证符合模型 17n+5 帧约束 |
| 1 | `UNETLoader` | `unet_name` | `minimax_h3_fl2va_int8_convrot.safetensors` | [['minimax_h3_fl2va_int8_convrot.safetensors', 'minimax_h3_ref2va_int8_convrot.safetensors']] | 主扩散模型权重（FL2VA / Ref2VA int8_convrot） |
| 1 | `UNETLoader` | `weight_dtype` | `default` | COMBO；选项: default / fp8_e4m3fn / fp8_e4m3fn_fast / fp8_e5m2 | 权重精度（default） |
| 14 | `PrimitiveFloat` | `value` | `5` | FLOAT [-9223372036854775807,9223372036854775807] step=0.1 | 时长驱动变量 a（秒），经 ComfyMathExpression 换算为帧数；改这里即可统一改生成时长 |
| 9 | `RandomNoise` | `noise_seed` | `579448276422442` | INT [0,18446744073709551615] | 随机种子；固定种子可复现，随机化可换构图 |
| 12 | `VHS_VideoCombine` | `filename_prefix` | `H3/turbo版` | STRING | 输出文件名前缀 |
| 12 | `VHS_VideoCombine` | `format` | `video/h264-mp4` | COMBO；14 项枚举（如 image/gif / image/webp / video/nvenc_av1-mp4 / video/h265-mp4 / video/nvenc_hevc-mp4 …） | 输出格式 video/h264-mp4 |
| 12 | `VHS_VideoCombine` | `frame_rate` | `24` | FLOAT [1,None] step=1 | 输出帧率 24fps |
| 12 | `VHS_VideoCombine` | `loop_count` | `0` | INT [0,100] step=1 | 循环次数（0 为不循环） |
| 12 | `VHS_VideoCombine` | `pingpong` | `False` | BOOLEAN | 是否乒乓回放 |
| 12 | `VHS_VideoCombine` | `save_output` | `True` | BOOLEAN | 是否写入 ComfyUI/output |
| 4 | `VAELoader` | `vae_name` | `minimax_h3_video_vae_fp16.safetensors` | [['minimax_h3_audio_vae_fp32.safetensors', 'minimax_h3_video_vae_fp16.safetensors', 'pixel_space']] | 视频/音频 VAE 权重 |
| 5 | `VAELoader` | `vae_name` | `minimax_h3_audio_vae_fp32.safetensors` | [['minimax_h3_audio_vae_fp32.safetensors', 'minimax_h3_video_vae_fp16.safetensors', 'pixel_space']] | 视频/音频 VAE 权重 |
| 13 | `LoadImage` | `image` | `丝手帕.png` | COMBO；选项: example.png / 丝手帕.png / 人物捧花素材.jpg / 古装白衣服.png / 对打尾帧.png / 对打首帧.png / 开始起飞.png / 白衣武侠女剑.png | 从 ComfyUI/input 选择参考图文件 |
| 42 | `ImageScaleToTotalPixels` | `megapixels` | `0.7` | FLOAT [0.01,16.0] step=0.01 | 输入参考图缩放到的总像素数（MP），影响 token 数与显存 |
| 42 | `ImageScaleToTotalPixels` | `resolution_steps` | `32` | INT [1,256] | 缩放对齐步长 |
| 42 | `ImageScaleToTotalPixels` | `upscale_method` | `nearest-exact` | COMBO；选项: nearest-exact / bilinear / area / bicubic / lanczos | 缩放插值算法 |
| 2 | `LoraLoaderBypassModelOnly` | `lora_name` | `minimax_h3_turbo_4步加速_comfyui.safetensors` | [['Minimax H3真实电影质感V0.1.safetensors', 'lightx2v-h3/minimax_h3_fl2v_turbo_4step_v0.1_comfyui_alpha8-T8-convert.safetensors', 'lightx2v-h3/minimax_h3_fl2v_turbo_4step_v1.0_768p_comfyui_bf16.safetensors', 'lightx2v-h3/minimax_h3_fl2v_turbo_4step_v1.1_768p_comfyui_bf16.safetensors', 'lightx2v-h3/minimax_h3_fl2v_turbo_8step_v1.0_768p_comfyui_bf16.safetensors', 'lightx2v-h3/minimax_h3_fl2v_turbo_8step_v1.0_comfyui_bf16.safetensors', 'lightx2v-h3/minimax_h3_ref2v_turbo_4step_v0.1_comfyui_bf16.safetensors', 'minimax_h3_turbo_4步加速_comfyui.safetensors']] | 带 bypass 包装的 LoRA 加载器（配合 T8/Turbo 采样器） |
| 2 | `LoraLoaderBypassModelOnly` | `strength_model` | `1` | FLOAT [-100.0,100.0] step=0.01 | LoRA 权重强度 |
| 7 | `MiniMaxH3DualClockSamplerT8` | `sampler_name` | `dual_clock_euler` | COMBO；46 项枚举（如 dual_clock_euler / euler / euler_cfg_pp / euler_ancestral / euler_ancestral_cfg_pp …） | T8 双时钟专用采样器，默认 dual_clock_euler |
| 7 | `MiniMaxH3DualClockSamplerT8` | `scheduler` | `native_flow` | COMBO；选项: native_flow / beta57 / simple / sgm_uniform / karras / exponential / ddim_uniform / beta / normal / linear_quadratic / kl_optimal | 调度器，默认 native_flow（原生流匹配） |
| 7 | `MiniMaxH3DualClockSamplerT8` | `shift_audio` | `3` | FLOAT [0.01,100.0] step=0.01 | 音频时间轴 shift，控制音频分支噪声偏移 |
| 7 | `MiniMaxH3DualClockSamplerT8` | `shift_video` | `12` | FLOAT [0.01,100.0] step=0.01 | 视频时间轴 shift，控制视频分支噪声偏移 |
| 7 | `MiniMaxH3DualClockSamplerT8` | `steps` | `8` | INT [1,1000] | T8 双时钟采样步数（4 步 turbo / 8 步精细） |
| 3 | `CLIPLoader` | `clip_name` | `qwen3vl_32b_minimax_h3_int8_convrot.safetensors` | [['qwen3vl_32b_minimax_h3_int8_convrot.safetensors', 'qwen3vl_32b_minimax_h3_nvfp4_awq.safetensors']] | Qwen3-VL 文本编码器 |
| 3 | `CLIPLoader` | `device` | `default` | COMBO；选项: default / cpu | 文本编码器驻留设备（default / cpu） |
| 3 | `CLIPLoader` | `type` | `minimax` | [['stable_diffusion', 'stable_cascade', 'sd3', 'stable_audio', 'mochi', 'ltxv', 'pixart', 'cosmos', 'lumina2', 'wan', 'hidream', 'chroma', 'ace', 'omnigen2', 'qwen_image', 'hunyuan_image', 'flux2', 'ovis', 'longcat_image', 'cogvideox', 'lens', 'pixeldit', 'ideogram4', 'boogu', 'krea2', 'joyimage', 'mage', 'minimax', 'yue2', 'flux3', 'moss_image', 'fibo2', 'pan2']] | CLIP 类型，H3 固定 minimax |
| 6 | `MiniMaxH3AudioConditioningT8` | `add_source_as_reference` | `False` | BOOLEAN | 是否把源音频同时作为参考 |
| 6 | `MiniMaxH3AudioConditioningT8` | `allow_above_reference_area` | `True` | BOOLEAN | 是否允许超出参考图画幅区域 |
| 6 | `MiniMaxH3AudioConditioningT8` | `audio_denoise_strength` | `1` | FLOAT [0.0,1.0] step=0.01 | 音频去噪强度 0~1 |
| 6 | `MiniMaxH3AudioConditioningT8` | `audio_mode` | `native` | COMBO；选项: lock_source / remix_source / reference_only / native | 音频模式：native(原生生成) / lock_source(锁定源音频) / remix_source(重混) / reference_only(仅参考) |
| 6 | `MiniMaxH3AudioConditioningT8` | `prompt_primary_audio_ordinal` | `0` | INT [0,9] step=1 | 多音频输入时主音频序号（0~9） |
| 6 | `MiniMaxH3AudioConditioningT8` | `ref_image_size` | `match` | COMBO；选项: match / max | 参考图尺寸策略：match(匹配输出) / max(最大允许) |
| 6 | `MiniMaxH3AudioConditioningT8` | `reference_video_policy` | `official_2_to_15s` | COMBO；选项: official_2_to_15s / model_minimum | 参考视频时长策略：official_2_to_15s / model_minimum |
| 6 | `MiniMaxH3AudioConditioningT8` | `strict_prompt_tags` | `True` | BOOLEAN | 是否严格解析提示词中的 @图片N / 时间轴标签 |
| 6 | `MiniMaxH3AudioConditioningT8` | `task_type` | `auto` | COMBO；选项: auto / T2VA / I2VA / FL2VA / L2VA / Ref2VA / Hybrid | 任务类型自动识别或强制指定：auto / T2VA / I2VA / FL2VA / L2VA / Ref2VA / Hybrid |
| 39 | `CR Prompt Text` | `prompt` | `<多行提示词：### 一、素材说明…>` | STRING | 作者提示词文本框（中文分镜脚本，含素材与时间轴说明） |
| 多节点 | `SolAttnMiniMax` | 12 项高级参数 | 与作者默认一致 | 见 §五.1 | 稀疏注意力加速，见 §五.1 全表 |

### 4.5 H3_Easy_仿即梦SD2.0提示词输入 .json

- **定位**：一站式 Easy 模式 · 参考图/图生/数字人 · 多合一 Loader
- **链路**：MiniMaxH3EasyLoader（一次加载 5 件套）+ MiniMaxH3Easy（模式/比例/时长/提示词）+ KSamplerSelect + BasicScheduler + SolAttnMiniMax + LoraLoaderBypassModelOnly → VHS_VideoCombine
- **时长入口**：MiniMaxH3Easy(2).seconds = 5；实际生效节点数 15，可调控件 44 项

| 节点 | 节点类型 | 参数 | 当前值 | 类型 / 范围 | 作用 |
|---:|---|---|---|---|---|
| 6 | `RandomNoise` | `noise_seed` | `542020999941896` | INT [0,18446744073709551615] | 随机种子；固定种子可复现，随机化可换构图 |
| 1 | `MiniMaxH3EasyLoader` | `audio_vae` | `minimax_h3_audio_vae_fp32.safetensors` | [['minimax_h3_audio_vae_fp32.safetensors', 'minimax_h3_video_vae_fp16.safetensors']] | 音频 VAE（fp32） |
| 1 | `MiniMaxH3EasyLoader` | `fl2va_model` | `minimax_h3_fl2va_int8_convrot.safetensors` | [['minimax_h3_fl2va_int8_convrot.safetensors', 'minimax_h3_ref2va_int8_convrot.safetensors', 'none', 'None', '无']] | FL2VA 主扩散模型（文/图生视频） |
| 1 | `MiniMaxH3EasyLoader` | `ref2va_model` | `minimax_h3_ref2va_int8_convrot.safetensors` | [['minimax_h3_fl2va_int8_convrot.safetensors', 'minimax_h3_ref2va_int8_convrot.safetensors', 'none', 'None', '无']] | Ref2VA 多参考模型（首尾帧/多图参考） |
| 1 | `MiniMaxH3EasyLoader` | `text_encoder` | `qwen3vl_32b_minimax_h3_nvfp4_awq.safetensors` | [['qwen3vl_32b_minimax_h3_int8_convrot.safetensors', 'qwen3vl_32b_minimax_h3_nvfp4_awq.safetensors']] | Qwen3-VL 文本编码器（int8_convrot / nvfp4_awq） |
| 1 | `MiniMaxH3EasyLoader` | `video_vae` | `minimax_h3_video_vae_fp16.safetensors` | [['minimax_h3_audio_vae_fp32.safetensors', 'minimax_h3_video_vae_fp16.safetensors']] | 视频 VAE（fp16） |
| 7 | `KSamplerSelect` | `sampler_name` | `euler` | COMBO；45 项枚举（如 euler / euler_cfg_pp / euler_ancestral / euler_ancestral_cfg_pp / heun …） | 采样器算法（默认 euler） |
| 24 | `VHS_VideoCombine` | `filename_prefix` | `H3/easy-` | STRING | 输出文件名前缀 |
| 24 | `VHS_VideoCombine` | `format` | `video/h264-mp4` | COMBO；14 项枚举（如 image/gif / image/webp / video/nvenc_av1-mp4 / video/h265-mp4 / video/nvenc_hevc-mp4 …） | 输出格式 video/h264-mp4 |
| 24 | `VHS_VideoCombine` | `frame_rate` | `24` | FLOAT [1,None] step=1 | 输出帧率 24fps |
| 24 | `VHS_VideoCombine` | `loop_count` | `0` | INT [0,100] step=1 | 循环次数（0 为不循环） |
| 24 | `VHS_VideoCombine` | `pingpong` | `False` | BOOLEAN | 是否乒乓回放 |
| 24 | `VHS_VideoCombine` | `save_output` | `True` | BOOLEAN | 是否写入 ComfyUI/output |
| 2 | `MiniMaxH3Easy` | `advanced` | `False` | BOOLEAN | 是否在 Easy 节点展开高级参数 |
| 2 | `MiniMaxH3Easy` | `aspect_ratio` | `9:16` | COMBO；选项: 1:1 / 2:3 / 3:2 / 3:4 / 4:3 / 9:16 / 16:9 / 21:9 | 画面比例，联动 width/height；选自定义时以 width/height 为准 |
| 2 | `MiniMaxH3Easy` | `fps` | `24` | FLOAT [1.0,120.0] step=1.0 | 输出帧率，默认 24 |
| 2 | `MiniMaxH3Easy` | `height` | `768` | INT [32,16384] step=32 | 输出高度（32 的倍数） |
| 2 | `MiniMaxH3Easy` | `keyframe_role` | `first` | COMBO；选项: first / last | 参考图角色：first(首帧优先) / last(尾帧优先) |
| 2 | `MiniMaxH3Easy` | `mode` | `reference` | COMBO；选项: image / reference / digital_human | Easy 模式任务类型：image(图生) / reference(多模态参考) / digital_human(数字人) |
| 2 | `MiniMaxH3Easy` | `prompt` | `<多行提示词：<Picture 1>…>` | STRING | Easy 模式多模态提示词，支持 <Picture 1> 等素材引用标记 |
| 2 | `MiniMaxH3Easy` | `prompt_optimizer_scene_guide` | `none` | COMBO；选项: none / 3d_animation_short / brand_promo / coop_game_intro / handdrawn_live / minimalist_product_ad / music_video_subtitle / paper_collage / papercraft_stop_motion / zh_dialogue / zh_action / zh_advertisement | 提示词优化场景引导（none 为关闭），可选 3D 动画、品牌广告、MV 等 |
| 2 | `MiniMaxH3Easy` | `prompt_optimizer_settings` | `False` | BOOLEAN | 是否启用提示词优化器详细设置 |
| 2 | `MiniMaxH3Easy` | `ref_image_size` | `1k` | COMBO；选项: match / 1k / 1.5k / 2k / original | 参考图缩放档位：match(匹配输出) / 1k / 1.5k / 2k / original |
| 2 | `MiniMaxH3Easy` | `reference_mention_mode` | `filename` | COMBO；选项: filename / index | 提示词中引用素材的方式：filename(按文件名) / index(按序号) |
| 2 | `MiniMaxH3Easy` | `resolution` | `720P` | COMBO；选项: 360P / 416P / 480P / 540P / 640P / 720P / 768P / 832P / 928P / 1024P / 1080P / custom | Easy 预设分辨率档位（360P~1080P 等） |
| 2 | `MiniMaxH3Easy` | `seconds` | `5` | FLOAT [0.2,30.0] step=0.1 | Easy 模式生成时长（秒），0.2~30，步长 0.1；等价于其他工作流的 PrimitiveFloat.value |
| 2 | `MiniMaxH3Easy` | `width` | `1344` | INT [32,16384] step=32 | 输出宽度（32 的倍数） |
| 20 | `LoraLoaderBypassModelOnly` | `lora_name` | `lightx2v-h3/minimax_h3_fl2v_turbo_8step_v1.0_comfyui_bf16.s...` | [['Minimax H3真实电影质感V0.1.safetensors', 'lightx2v-h3/minimax_h3_fl2v_turbo_4step_v0.1_comfyui_alpha8-T8-convert.safetensors', 'lightx2v-h3/minimax_h3_fl2v_turbo_4step_v1.0_768p_comfyui_bf16.safetensors', 'lightx2v-h3/minimax_h3_fl2v_turbo_4step_v1.1_768p_comfyui_bf16.safetensors', 'lightx2v-h3/minimax_h3_fl2v_turbo_8step_v1.0_768p_comfyui_bf16.safetensors', 'lightx2v-h3/minimax_h3_fl2v_turbo_8step_v1.0_comfyui_bf16.safetensors', 'lightx2v-h3/minimax_h3_ref2v_turbo_4step_v0.1_comfyui_bf16.safetensors', 'minimax_h3_turbo_4步加速_comfyui.safetensors']] | 带 bypass 包装的 LoRA 加载器（配合 T8/Turbo 采样器） |
| 20 | `LoraLoaderBypassModelOnly` | `strength_model` | `1` | FLOAT [-100.0,100.0] step=0.01 | LoRA 权重强度 |
| 5 | `BasicScheduler` | `denoise` | `1` | FLOAT [0.0,1.0] step=0.01 | 去噪强度，1.0 为完整重绘 |
| 5 | `BasicScheduler` | `scheduler` | `simple` | COMBO；选项: simple / sgm_uniform / karras / exponential / ddim_uniform / beta / normal / linear_quadratic / kl_optimal | 噪声调度器（simple / beta / karras / sgm_uniform 等） |
| 5 | `BasicScheduler` | `steps` | `8` | INT [1,10000] | 去噪步数；Turbo LoRA 通常 4~8 步，电影感 LoRA 10~12 步 |
| 多节点 | `SolAttnMiniMax` | 12 项高级参数 | 与作者默认一致 | 见 §五.1 | 稀疏注意力加速，见 §五.1 全表 |

### 4.6 H3_文+图生视频_真实电影感lora_工作流.json

- **定位**：文+图生音视频 · 真实电影质感 LoRA + T8 BlockCache + SolAttnMiniMax
- **链路**：ResolutionSelector + MiniMaxH3ImageToVideo + MiniMaxH3BlockCacheT8 + KSamplerSelect/BasicScheduler(beta,10) + 电影质感 LoRA + lightx2v 8 步 LoRA + SolAttnMiniMax → VHS_VideoCombine
- **时长入口**：PrimitiveFloat(337).value = 15（作者默认 15s）；实际生效节点数 22，可调控件 47 项

| 节点 | 节点类型 | 参数 | 当前值 | 类型 / 范围 | 作用 |
|---:|---|---|---|---|---|
| 329 | `ResolutionSelector` | `aspect_ratio` | `16:9 (Widescreen)` | COMBO；选项: 1:1 (Square) / 2:3 (Portrait Photo) / 3:2 (Photo) / 3:4 (Portrait Standard) / 4:3 (Standard) / 9:16 (Portrait Widescreen) / 16:9 (Widescreen) / 21:9 (Ultrawide) | 输出画幅比例（1:1 / 16:9 / 9:16 / 21:9 等） |
| 329 | `ResolutionSelector` | `megapixels` | `0.7` | FLOAT [0.1,16.0] step=0.01 | 输出总像素数（MP），直接决定显存与耗时，3090 建议 ≤1.0 |
| 329 | `ResolutionSelector` | `multiple` | `32` | INT [8,128] step=4 | 宽高对齐步长（32 的倍数，便于 VAE 下采样） |
| 330 | `VAELoader` | `vae_name` | `minimax_h3_audio_vae_fp32.safetensors` | [['minimax_h3_audio_vae_fp32.safetensors', 'minimax_h3_video_vae_fp16.safetensors', 'pixel_space']] | 视频/音频 VAE 权重 |
| 331 | `VAELoader` | `vae_name` | `minimax_h3_video_vae_fp16.safetensors` | [['minimax_h3_audio_vae_fp32.safetensors', 'minimax_h3_video_vae_fp16.safetensors', 'pixel_space']] | 视频/音频 VAE 权重 |
| 333 | `CLIPLoader` | `clip_name` | `qwen3vl_32b_minimax_h3_int8_convrot.safetensors` | [['qwen3vl_32b_minimax_h3_int8_convrot.safetensors', 'qwen3vl_32b_minimax_h3_nvfp4_awq.safetensors']] | Qwen3-VL 文本编码器 |
| 333 | `CLIPLoader` | `device` | `default` | COMBO；选项: default / cpu | 文本编码器驻留设备（default / cpu） |
| 333 | `CLIPLoader` | `type` | `minimax` | [['stable_diffusion', 'stable_cascade', 'sd3', 'stable_audio', 'mochi', 'ltxv', 'pixart', 'cosmos', 'lumina2', 'wan', 'hidream', 'chroma', 'ace', 'omnigen2', 'qwen_image', 'hunyuan_image', 'flux2', 'ovis', 'longcat_image', 'cogvideox', 'lens', 'pixeldit', 'ideogram4', 'boogu', 'krea2', 'joyimage', 'mage', 'minimax', 'yue2', 'flux3', 'moss_image', 'fibo2', 'pan2']] | CLIP 类型，H3 固定 minimax |
| 334 | `UNETLoader` | `unet_name` | `minimax_h3_fl2va_int8_convrot.safetensors` | [['minimax_h3_fl2va_int8_convrot.safetensors', 'minimax_h3_ref2va_int8_convrot.safetensors']] | 主扩散模型权重（FL2VA / Ref2VA int8_convrot） |
| 334 | `UNETLoader` | `weight_dtype` | `default` | COMBO；选项: default / fp8_e4m3fn / fp8_e4m3fn_fast / fp8_e5m2 | 权重精度（default） |
| 335 | `ComfyMathExpression` | `expression` | `max(5, round(a * 24)) + (5 - (max(5, round(a * 24)) % 17)) ...` | STRING | 帧数公式：max(5, round(a*24)) + (5 - (结果 % 17))，保证符合模型 17n+5 帧约束 |
| 339 | `MiniMaxH3BlockCacheT8` | `cache_device` | `cpu` | COMBO；选项: cpu / gpu | BlockCache 存放设备：cpu(省显存) / gpu(更快) |
| 339 | `MiniMaxH3BlockCacheT8` | `end_percent` | `0.9000000000000001` | FLOAT [0.0,1.0] step=0.01 | 缓存生效结束采样进度（0.90） |
| 339 | `MiniMaxH3BlockCacheT8` | `max_consecutive_hits` | `2` | INT [1,10] step=1 | 最大连续缓存命中次数 |
| 339 | `MiniMaxH3BlockCacheT8` | `metric_stride` | `8` | INT [1,32] step=1 | 度量步长 |
| 339 | `MiniMaxH3BlockCacheT8` | `residual_diff_threshold` | `0.14` | FLOAT [0.0,1.0] step=0.01 | 残差差异阈值，越大复用越多、越快，越小越精确 |
| 339 | `MiniMaxH3BlockCacheT8` | `start_percent` | `0.15000000000000002` | FLOAT [0.0,1.0] step=0.01 | 缓存生效起始采样进度（0.15） |
| 339 | `MiniMaxH3BlockCacheT8` | `verbose` | `False` | BOOLEAN | 是否输出缓存命中调试日志 |
| 342 | `KSamplerSelect` | `sampler_name` | `euler` | COMBO；45 项枚举（如 euler / euler_cfg_pp / euler_ancestral / euler_ancestral_cfg_pp / heun …） | 采样器算法（默认 euler） |
| 343 | `BasicScheduler` | `denoise` | `1` | FLOAT [0.0,1.0] step=0.01 | 去噪强度，1.0 为完整重绘 |
| 343 | `BasicScheduler` | `scheduler` | `beta` | COMBO；选项: simple / sgm_uniform / karras / exponential / ddim_uniform / beta / normal / linear_quadratic / kl_optimal | 噪声调度器（simple / beta / karras / sgm_uniform 等） |
| 343 | `BasicScheduler` | `steps` | `10` | INT [1,10000] | 去噪步数；Turbo LoRA 通常 4~8 步，电影感 LoRA 10~12 步 |
| 344 | `RandomNoise` | `noise_seed` | `804009205687593` | INT [0,18446744073709551615] | 随机种子；固定种子可复现，随机化可换构图 |
| 347 | `LoraLoaderModelOnly` | `lora_name` | `Minimax H3真实电影质感V0.1.safetensors` | [['Minimax H3真实电影质感V0.1.safetensors', 'lightx2v-h3/minimax_h3_fl2v_turbo_4step_v0.1_comfyui_alpha8-T8-convert.safetensors', 'lightx2v-h3/minimax_h3_fl2v_turbo_4step_v1.0_768p_comfyui_bf16.safetensors', 'lightx2v-h3/minimax_h3_fl2v_turbo_4step_v1.1_768p_comfyui_bf16.safetensors', 'lightx2v-h3/minimax_h3_fl2v_turbo_8step_v1.0_768p_comfyui_bf16.safetensors', 'lightx2v-h3/minimax_h3_fl2v_turbo_8step_v1.0_comfyui_bf16.safetensors', 'lightx2v-h3/minimax_h3_ref2v_turbo_4step_v0.1_comfyui_bf16.safetensors', 'minimax_h3_turbo_4步加速_comfyui.safetensors']] | 挂载到 UNET 的 LoRA（Turbo 或电影质感） |
| 347 | `LoraLoaderModelOnly` | `strength_model` | `0.7000000000000002` | FLOAT [-100.0,100.0] step=0.01 | LoRA 权重强度（电影质感作者值 0.7） |
| 337 | `PrimitiveFloat` | `value` | `15` | FLOAT [-9223372036854775807,9223372036854775807] step=0.1 | 时长驱动变量 a（秒），经 ComfyMathExpression 换算为帧数；改这里即可统一改生成时长 |
| 350 | `VHS_VideoCombine` | `filename_prefix` | `H3-I2VA-10步-15秒-小美人鱼-真实lora` | STRING | 输出文件名前缀 |
| 350 | `VHS_VideoCombine` | `format` | `video/h264-mp4` | COMBO；14 项枚举（如 image/gif / image/webp / video/nvenc_av1-mp4 / video/h265-mp4 / video/nvenc_hevc-mp4 …） | 输出格式 video/h264-mp4 |
| 350 | `VHS_VideoCombine` | `frame_rate` | `24` | FLOAT [1,None] step=1 | 输出帧率 24fps |
| 350 | `VHS_VideoCombine` | `loop_count` | `0` | INT [0,100] step=1 | 循环次数（0 为不循环） |
| 350 | `VHS_VideoCombine` | `pingpong` | `False` | BOOLEAN | 是否乒乓回放 |
| 350 | `VHS_VideoCombine` | `save_output` | `True` | BOOLEAN | 是否写入 ComfyUI/output |
| 338 | `MiniMaxH3ImageToVideo` | `prompt` | `<多行提示词：integrated_multimodal_description: [Shot 1] Live-action, cin…>` | STRING | 主提示词；支持时间轴分段、@图片N 引用及 integrated_multimodal_description 格式 |
| 353 | `LoraLoaderModelOnly` | `lora_name` | `lightx2v-h3/minimax_h3_fl2v_turbo_8step_v1.0_comfyui_bf16.s...` | [['Minimax H3真实电影质感V0.1.safetensors', 'lightx2v-h3/minimax_h3_fl2v_turbo_4step_v0.1_comfyui_alpha8-T8-convert.safetensors', 'lightx2v-h3/minimax_h3_fl2v_turbo_4step_v1.0_768p_comfyui_bf16.safetensors', 'lightx2v-h3/minimax_h3_fl2v_turbo_4step_v1.1_768p_comfyui_bf16.safetensors', 'lightx2v-h3/minimax_h3_fl2v_turbo_8step_v1.0_768p_comfyui_bf16.safetensors', 'lightx2v-h3/minimax_h3_fl2v_turbo_8step_v1.0_comfyui_bf16.safetensors', 'lightx2v-h3/minimax_h3_ref2v_turbo_4step_v0.1_comfyui_bf16.safetensors', 'minimax_h3_turbo_4步加速_comfyui.safetensors']] | 挂载到 UNET 的 LoRA（Turbo 或电影质感） |
| 353 | `LoraLoaderModelOnly` | `strength_model` | `1` | FLOAT [-100.0,100.0] step=0.01 | LoRA 权重强度（电影质感作者值 0.7） |
| 多节点 | `SolAttnMiniMax` | 12 项高级参数 | 与作者默认一致 | 见 §五.1 | 稀疏注意力加速，见 §五.1 全表 |

### 4.7 H3多参_lora加速_Larryvrh.json

- **定位**：多参考/首尾帧绑定 · Ref2VA · 电影感 LoRA + SolAttnMiniMax
- **链路**：LoadImage(首帧/尾帧) + PrimitiveStringMultiline → MiniMaxH3ReferenceToVideo + ResolutionSelector + BasicScheduler(simple,12) + LoraLoaderModelOnly(电影质感) + SolAttnMiniMax → SaveVideo
- **时长入口**：PrimitiveFloat(132).value = 15（作者默认 15s）；实际生效节点数 23，可调控件 40 项

| 节点 | 节点类型 | 参数 | 当前值 | 类型 / 范围 | 作用 |
|---:|---|---|---|---|---|
| 119 | `VAELoader` | `vae_name` | `minimax_h3_video_vae_fp16.safetensors` | [['minimax_h3_audio_vae_fp32.safetensors', 'minimax_h3_video_vae_fp16.safetensors', 'pixel_space']] | 视频/音频 VAE 权重 |
| 120 | `VAELoader` | `vae_name` | `minimax_h3_audio_vae_fp32.safetensors` | [['minimax_h3_audio_vae_fp32.safetensors', 'minimax_h3_video_vae_fp16.safetensors', 'pixel_space']] | 视频/音频 VAE 权重 |
| 128 | `CLIPLoader` | `clip_name` | `qwen3vl_32b_minimax_h3_nvfp4_awq.safetensors` | [['qwen3vl_32b_minimax_h3_int8_convrot.safetensors', 'qwen3vl_32b_minimax_h3_nvfp4_awq.safetensors']] | Qwen3-VL 文本编码器 |
| 128 | `CLIPLoader` | `device` | `default` | COMBO；选项: default / cpu | 文本编码器驻留设备（default / cpu） |
| 128 | `CLIPLoader` | `type` | `minimax` | [['stable_diffusion', 'stable_cascade', 'sd3', 'stable_audio', 'mochi', 'ltxv', 'pixart', 'cosmos', 'lumina2', 'wan', 'hidream', 'chroma', 'ace', 'omnigen2', 'qwen_image', 'hunyuan_image', 'flux2', 'ovis', 'longcat_image', 'cogvideox', 'lens', 'pixeldit', 'ideogram4', 'boogu', 'krea2', 'joyimage', 'mage', 'minimax', 'yue2', 'flux3', 'moss_image', 'fibo2', 'pan2']] | CLIP 类型，H3 固定 minimax |
| 129 | `RandomNoise` | `noise_seed` | `1080752107397260` | INT [0,18446744073709551615] | 随机种子；固定种子可复现，随机化可换构图 |
| 130 | `CreateVideo` | `bit_depth` | `8` | COMBO；选项: auto / 8 / 10 | 位深（8） |
| 130 | `CreateVideo` | `chroma_subsampling` | `auto` | COMBO；选项: auto / 444 / 422 / 420 / none | 色度抽样 |
| 130 | `CreateVideo` | `codec` | `none` | COMBO；选项: none / auto / h264 / av1 / prores | 内部视频编码（none 表示交给 SaveVideo） |
| 130 | `CreateVideo` | `color_space` | `sRGB` | COMBO；选项: sRGB / HDR / HDR PQ | 色彩空间（sRGB） |
| 130 | `CreateVideo` | `fps` | `24` | FLOAT [1.0,120.0] step=1.0 | CreateVideo 输出帧率（24） |
| 131 | `ComfyMathExpression` | `expression` | `max(5, round(a * 24)) + (5 - (max(5, round(a * 24)) % 17)) ...` | STRING | 帧数公式：max(5, round(a*24)) + (5 - (结果 % 17))，保证符合模型 17n+5 帧约束 |
| 139 | `LoadImage` | `image` | `对打尾帧.png` | COMBO；选项: example.png / 丝手帕.png / 人物捧花素材.jpg / 古装白衣服.png / 对打尾帧.png / 对打首帧.png / 开始起飞.png / 白衣武侠女剑.png | 从 ComfyUI/input 选择参考图文件 |
| 136 | `MiniMaxH3ReferenceToVideo` | `ref_image_size` | `match` | COMBO；选项: match / max | 多参考图尺寸策略：match / max |
| 127 | `UNETLoader` | `unet_name` | `minimax_h3_ref2va_int8_convrot.safetensors` | [['minimax_h3_fl2va_int8_convrot.safetensors', 'minimax_h3_ref2va_int8_convrot.safetensors']] | 主扩散模型权重（FL2VA / Ref2VA int8_convrot） |
| 127 | `UNETLoader` | `weight_dtype` | `default` | COMBO；选项: default / fp8_e4m3fn / fp8_e4m3fn_fast / fp8_e5m2 | 权重精度（default） |
| 132 | `PrimitiveFloat` | `value` | `15` | FLOAT [-9223372036854775807,9223372036854775807] step=0.1 | 时长驱动变量 a（秒），经 ComfyMathExpression 换算为帧数；改这里即可统一改生成时长 |
| 137 | `LoadImage` | `image` | `对打首帧.png` | COMBO；选项: example.png / 丝手帕.png / 人物捧花素材.jpg / 古装白衣服.png / 对打尾帧.png / 对打首帧.png / 开始起飞.png / 白衣武侠女剑.png | 从 ComfyUI/input 选择参考图文件 |
| 138 | `PrimitiveStringMultiline` | `value` | `<多行提示词：# 15秒I2VA首尾帧绑定视频完整提示词…>` | STRING | 作者多行提示词文本（首尾帧绑定说明） |
| 124 | `BasicScheduler` | `denoise` | `1` | FLOAT [0.0,1.0] step=0.01 | 去噪强度，1.0 为完整重绘 |
| 124 | `BasicScheduler` | `scheduler` | `simple` | COMBO；选项: simple / sgm_uniform / karras / exponential / ddim_uniform / beta / normal / linear_quadratic / kl_optimal | 噪声调度器（simple / beta / karras / sgm_uniform 等） |
| 124 | `BasicScheduler` | `steps` | `12` | INT [1,10000] | 去噪步数；Turbo LoRA 通常 4~8 步，电影感 LoRA 10~12 步 |
| 115 | `ResolutionSelector` | `aspect_ratio` | `16:9 (Widescreen)` | COMBO；选项: 1:1 (Square) / 2:3 (Portrait Photo) / 3:2 (Photo) / 3:4 (Portrait Standard) / 4:3 (Standard) / 9:16 (Portrait Widescreen) / 16:9 (Widescreen) / 21:9 (Ultrawide) | 输出画幅比例（1:1 / 16:9 / 9:16 / 21:9 等） |
| 115 | `ResolutionSelector` | `megapixels` | `1` | FLOAT [0.1,16.0] step=0.01 | 输出总像素数（MP），直接决定显存与耗时，3090 建议 ≤1.0 |
| 115 | `ResolutionSelector` | `multiple` | `32` | INT [8,128] step=4 | 宽高对齐步长（32 的倍数，便于 VAE 下采样） |
| 149 | `SaveVideo` | `codec` | `auto` | COMFY_DYNAMICCOMBO_V3；选项: auto / h264 / av1 / prores | 视频编码器（auto → h264） |
| 149 | `SaveVideo` | `filename_prefix` | `打-0.4-10步` | STRING | 输出文件名前缀（可含子目录） |
| 149 | `SaveVideo` | `format` | `auto` | COMFY_DYNAMICCOMBO_V3；选项: auto / mp4 / mkv / webm / mov | 封装格式（auto） |
| 多节点 | `SolAttnMiniMax` | 12 项高级参数 | 与作者默认一致 | 见 §五.1 | 稀疏注意力加速，见 §五.1 全表 |

## 五、通用高级参数与模型清单

### 5.1 SolAttnMiniMax（5 个工作流完全一致）

适用：工作流 3、4、5、6、7。这是源镜像真正启用的稀疏注意力加速节点，在 3090 (sm_86) 上由 `h3_launcher.py` 自动禁用 CUDA 后端、切 triton/eager + dense fallback 执行；4090 (sm_89) 保持 CUDA 全速 `sol_attn`。

| 参数 | 当前值 | 作用 |
|---|---|---|
| `centroid_tail` | `True` | 质心 tail 处理开关 |
| `dense_blocks` | `` | 指定走 dense 注意力的 block 列表（空表示自动） |
| `end_percent` | `0.9` | 节点控件 |
| `min_tokens` | `12288` | 启用稀疏路由的最小 token 阈值 |
| `morton` | `False` | 节点控件 |
| `morton_curve` | `2d_frame` | 节点控件 |
| `reuse_qkv_memory` | `False` | 是否复用 QKV 显存 |
| `routed_cap_percent` | `0` | 路由 token 上限百分比（0 为不限） |
| `sink_conditioning` | `exact_kv_and_rows` | sink 条件模式 |
| `start_percent` | `0.2` | 节点控件 |
| `tau` | `1.3` | 稀疏路由温度/阈值参数 |
| `verbose` | `False` | 是否输出稀疏注意力调试信息 |

### 5.2 已安装的模型与 LoRA 下拉项

**UNET / FL2VA**：`minimax_h3_fl2va_int8_convrot.safetensors`；**Ref2VA**：`minimax_h3_ref2va_int8_convrot.safetensors`

**文本编码器**：`qwen3vl_32b_minimax_h3_int8_convrot.safetensors`、`qwen3vl_32b_minimax_h3_nvfp4_awq.safetensors`

**VAE**：`minimax_h3_video_vae_fp16.safetensors`（视频）、`minimax_h3_audio_vae_fp32.safetensors`（音频）

**LoRA（`ComfyUI/models/loras/` 下拉框全部可选项）**：

- `minimax_h3_turbo_4步加速_comfyui.safetensors`
- `Minimax H3真实电影质感V0.1.safetensors`
- `lightx2v-h3/minimax_h3_fl2v_turbo_4step_v0.1_comfyui_alpha8-T8-convert.safetensors`
- `lightx2v-h3/minimax_h3_fl2v_turbo_4step_v1.0_768p_comfyui_bf16.safetensors`
- `lightx2v-h3/minimax_h3_fl2v_turbo_4step_v1.1_768p_comfyui_bf16.safetensors`
- `lightx2v-h3/minimax_h3_fl2v_turbo_8step_v1.0_768p_comfyui_bf16.safetensors`
- `lightx2v-h3/minimax_h3_fl2v_turbo_8step_v1.0_comfyui_bf16.safetensors`
- `lightx2v-h3/minimax_h3_ref2v_turbo_4step_v0.1_comfyui_bf16.safetensors`

### 5.3 中文界面 COMBO 与 API 内部值对照

前端 DD-Translation 会把中文显示文案写入 `widgets_values_named`，提交 API 前验收器 `acceptance/run_all_workflows.py` 会自动还原为内部枚举值（磁盘 JSON 零改动）：

| 中文界面显示 | API 内部值 |
|---|---|
| 首帧优先 / 末帧优先 | `first` / `last` |
| 按文件名 / 按序号 | `filename` / `index` |
| 通用 / 匹配参考图 | `none` / `match` |
| 1K / 1.5K / 2K / 原图尺寸 | `1k` / `1.5k` / `2k` / `original` |

## 六、5s / 10s / 15s 时长测试与修改操作指引

### 6.1 一键测试（内存级归一化，不动作者 JSON）

```bash
cd /workspace/h3-deploy
for D in 5 10 15; do
    bash acceptance/run_acceptance.sh --duration "$D" --tag "${D}s86" --dry-run   # 静态自检
    bash acceptance/run_acceptance.sh --duration "$D" --tag "${D}s86"            # 7 条全量出片 + ffprobe 校验
done
```

归一化目标（dry-run 实测，时长控件按 `D=5/10/15` 依次替换）：

| 工作流 | 被修改的时长控件 | 5s / 10s / 15s 目标值 |
|---|---|---|
| H3文生_lora加速_Larryvrh.json | `PrimitiveFloat(133).value` | `5.0` / `10.0` / `15.0` |
| H3图生_lora加速_Larryvrh.json | `PrimitiveFloat(135).value` | `5.0` / `10.0` / `15.0` |
| T8-双时钟l_lightx2v加速-图片比例自适应.json | `PrimitiveFloat(14).value` | `5.0` / `10.0` / `15.0` |
| T8-H3加速lora-双时钟采样4步工作流.json | `PrimitiveFloat(14).value` | `5.0` / `10.0` / `15.0` |
| H3_Easy_仿即梦SD2.0提示词输入 .json | `MiniMaxH3Easy(2).seconds` | `5.0` / `10.0` / `15.0` |
| H3_文+图生视频_真实电影感lora_工作流.json | `PrimitiveFloat(337).value` | `5.0` / `10.0` / `15.0` |
| H3多参_lora加速_Larryvrh.json | `PrimitiveFloat(132).value` | `5.0` / `10.0` / `15.0` |

对应帧数（24fps，公式见 §二）：`124 / 243 / 362` 帧，成片实测 `5.17s / 10.13s / 15.08s`。

### 6.2 3090 显存注意事项（已固化修复）

- `h3_launcher.py` 在 import torch 前设置 `PYTORCH_CUDA_ALLOC_CONF=expandable_segments:True`，
  并为 sm_86 追加 `--vram-headroom 3` 与 `--enable-triton-backend`。
- **关键**：ComfyUI `comfy/quant_ops.py` 默认 `ck.registry.disable("triton")`，使 eager `int8_linear`
  的长序列 `torch.cat(scaled_parts)` 在 10s/15s 一次性申请 3.6~4.7 GiB 导致 24G 卡 OOM。
  启用 `--enable-triton-backend` 后走 triton 融合内核（实测与 eager 输出逐元素一致，maxdiff=0.0），
  消除该显存尖峰，同时提升速度。
- 若长期仍需进一步降低显存，可下调 `ResolutionSelector.megapixels` 或
  `ImageScaleToTotalPixels.megapixels`（0.7→0.5），或将 `MiniMaxH3BlockCacheT8.cache_device` 设为 `cpu`、
  `MiniMaxH3TurboLoRA.low_vram` 设为 `True`。
- OOM 后 `comfy-aimdo` 的 `malloc_graph_abort` 可能把 CUDA 上下文打坏（`illegal memory access`），
  此时需执行 `supervisorctl restart comfyui` 重启 ComfyUI。
- 验收期间必须保证**只有一个** `run_all_workflows.py` 进程；多进程并发提交会互相抢占 24G 显存导致全部失败。

