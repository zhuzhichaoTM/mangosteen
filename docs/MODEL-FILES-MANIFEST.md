# Mangosteen 支持模型文件清单与 aria2c 一键下载

> 数据来源：9 个走 aria2c 下载的 `default` 模型模板（`crates/models/src/*.rs` 的 `HASHES` 常量与模板正文）+ HuggingFace / hf-mirror 仓库元数据（`?blobs=true`）。
> 本表由 `scripts/model-files.tsv` 生成，与 `scripts/download-models.sh --table` 严格同源；新增/调整模型时只需更新 TSV，脚本与文档同步生效。
>
> **范围说明（2026-12-28）**：当前内置模板共 15 个，其余 6 个媒体模型（`sdxl-base`、`z-image-turbo`、`qwen-image-edit-2511`、`kokoro-82m`、`whisper-large-v3-turbo`、`cosyvoice3-0.5b`）通过 `/model` 只读共享卷或编译期内嵌 `deploy-bundle.tar.gz` 实现零下载复用，不经过本清单的 aria2c 下载链路；`minimax-h3` 同为引擎自管 bundle，仅在此保留外挂权重说明。

## 一、模型总览

| 模型 ID | 引擎 | 仓库 | 文件数（必需/可选） | 总大小 | 系统盘档位 | 下载方式 |
|---|---|---|---:|---:|---|---|
| `qwen3-0.6b-vllm-smoke` | vllm | `Qwen/Qwen3-0.6B` | 10（10/0） | 1.41 GiB（1,519,209,243 B） | 100G | aria2c 整仓库 |
| `qwen2.5-0.5b` | llama.cpp | `Qwen/Qwen2.5-0.5B-Instruct-GGUF` | 1（1/0） | 468.64 MiB（491,400,032 B） | 100G | aria2c manifest |
| `qwen3.8-27b` | llama.cpp | `unsloth/Qwen3.8-27B-GGUF` | 3（1/2） | 17.57 GiB（18,864,996,832 B） | 100G | aria2c manifest |
| `qwen3.8-27b-uncensored` | llama.cpp | `JonathanColetti/Qwen3.8-27B-Uncensored-GGUF` | 2（1/1） | 16.52 GiB（17,738,321,440 B） | 100G | aria2c manifest |
| `qwen3.6-35b-a3b` | strata | `unsloth/Qwen3.6-35B-A3B-GGUF` | 2（1/1） | 21.66 GiB（23,259,739,840 B） | 100G | aria2c manifest |
| `qwen4-35b-a3b` | strata | `unsloth/Qwen4-35B-A3B-GGUF` | 3（2/1） | 34.59 GiB（37,142,186,528 B） | 139G | aria2c manifest |
| `qwen3.8-flash-next-125b` | strata | `ISTA-DASLab/Qwen3.8-Flash-Next-GSQ-RCO-GGUF` | 3（2/1） | 64.20 GiB（68,933,636,032 B） | 139G | aria2c manifest |
| `qwen4-35b-a3b-fp8` | vllm | `Qwen/Qwen4-35B-A3B-FP8` | 55（55/0） | 56.07 GiB（60,201,793,218 B） | 100G | aria2c 整仓库 |
| `minimax-h3` | comfyui | `/model/ModelScope/Comfy-Org/MiniMax-H3` | 1（0/1） | 约 121.7 GB（外挂，不计入下载总量） | 100G | 共享只读卷 /models（零下载） |
| **合计** | — | — | **80**（8 个可下载模型） | **212.48 GiB（228,151,283,165 B）** | — | — |

> 100G 系统盘扣除约 50G 系统/引擎依赖后模型可用约 50G；`qwen4-35b-a3b`（34.59 GiB）与 `qwen3.8-flash-next-125b`（64.20 GiB）归属 139G 扩容档。`qwen4-35b-a3b-fp8` 与 `minimax-h3` 在优云智算节点复用同构 UPFS 只读外挂卷 `/models`，无需本节点下载。

## 二、逐模型文件清单（80 条）

`本地落位` 相对 `--dir`（即云端 `remote_workdir`，默认 `./mangosteen-workdir`）；`SHA256` 为 GGUF/HF LFS 强校验值，小配置文件无 SHA256 仅校验大小。

| 模型 ID | 引擎 | 仓库 | 文件（仓库相对路径） | 本地落位 | 大小 | SHA256 | 用途 | 必需 |
|---|---|---|---|---|---:|---|---|---|
| `qwen2.5-0.5b` | llama.cpp | `Qwen/Qwen2.5-0.5B-Instruct-GGUF` | `qwen2.5-0.5b-instruct-q4_k_m.gguf` | `models/qwen2.5-0.5b-instruct-q4_k_m.gguf` | 468.64 MiB（491,400,032 B） | `74a4da8c9fdbcd15bd1f6d01d621410d31c6fc00986f5eb687824e7b93d7a9db` | 主权重 Q4_K_M | 是 |
| `qwen3.8-27b` | llama.cpp | `unsloth/Qwen3.8-27B-GGUF` | `Qwen3.8-27B-UD-Q4_K_M.gguf` | `models/Qwen3.8-27B-UD-Q4_K_M.gguf` | 15.43 GiB（16,564,259,744 B） | `1bce504dfecd84153666928a41d8a66706f0158d3a317bc5196b72819d7dc529` | 主权重 UD-Q4_K_M | 是 |
| `qwen3.8-27b` | llama.cpp | `unsloth/Qwen3.8-27B-GGUF` | `mmproj-BF16.gguf` | `models/mmproj-BF16.gguf` | 888.01 MiB（931,146,432 B） | `83ee4f4f205fa514161778c41df1ea14144faa0f713510893b63c2395f5c2d53` | 视觉编码器 mmproj（可选） | 可选 |
| `qwen3.8-27b` | llama.cpp | `unsloth/Qwen3.8-27B-GGUF` | `MTP/mtp-Qwen3.8-27B-Q4_0.gguf` | `models/MTP/mtp-Qwen3.8-27B-Q4_0.gguf` | 1.28 GiB（1,369,590,656 B） | `50d9ce5a6da381bbcfb31061cf73df94a90e6faf8efeddee379a9cb8f1501c6e` | 外置 MTP draft（可选） | 可选 |
| `qwen3.8-27b-uncensored` | llama.cpp | `JonathanColetti/Qwen3.8-27B-Uncensored-GGUF` | `Qwen3.8-27B-Uncensored-Q4_K_M.gguf` | `models/Qwen3.8-27B-Uncensored-Q4_K_M.gguf` | 15.66 GiB（16,810,714,528 B） | `4c5e2db039e9325ac7724c8846c71356a24ad1cdfa28002d73ecb6be645f9675` | 主权重 Q4_K_M（内嵌 MTP 头） | 是 |
| `qwen3.8-27b-uncensored` | llama.cpp | `JonathanColetti/Qwen3.8-27B-Uncensored-GGUF` | `mmproj-Qwen3.8-27B-Uncensored-F16.gguf` | `models/mmproj-Qwen3.8-27B-Uncensored-F16.gguf` | 884.63 MiB（927,606,912 B） | `5ac423f8a29059dc24e51bc6a43e9380dcd57a9347f28b62591e0b3f60b7081c` | 视觉编码器 mmproj（可选） | 可选 |
| `qwen3.6-35b-a3b` | strata | `unsloth/Qwen3.6-35B-A3B-GGUF` | `Qwen3.6-35B-A3B-UD-Q4_K_XL.gguf` | `models/qwen36/ud-q4_k_xl/Qwen3.6-35B-A3B-UD-Q4_K_XL.gguf` | 20.82 GiB（22,360,456,160 B） | `707a55a8a4397ecde44de0c499d3e68c1ad1d240d1da65826b4949d1043f4450` | 主权重 UD-Q4_K_XL | 是 |
| `qwen3.6-35b-a3b` | strata | `unsloth/Qwen3.6-35B-A3B-GGUF` | `mmproj-F16.gguf` | `models/qwen36/ud-q4_k_xl/mmproj-F16.gguf` | 857.62 MiB（899,283,680 B） | `8971ee4f331ff0a4c609374f32984b3d4e6dc086c0aa35f1d637fad1829e887f` | 视觉编码器 mmproj（可选） | 可选 |
| `qwen3.8-flash-next-125b` | strata | `ISTA-DASLab/Qwen3.8-Flash-Next-GSQ-RCO-GGUF` | `IQ2_XS/Qwen3.8-Flash-Next-GSQ-RCO-IQ2_XS-00001-of-00002.gguf` | `models/qwen/iq2_xs/Qwen3.8-Flash-Next-GSQ-RCO-IQ2_XS-00001-of-00002.gguf` | 36.53 GiB（39,225,954,592 B） | `92cee27ae5bbadcd732416a0f7a7f0acc092399dbbe8f5a5efa707c2ec0a49d7` | 主权重分片 1/2 | 是 |
| `qwen3.8-flash-next-125b` | strata | `ISTA-DASLab/Qwen3.8-Flash-Next-GSQ-RCO-GGUF` | `IQ2_XS/Qwen3.8-Flash-Next-GSQ-RCO-IQ2_XS-00002-of-00002.gguf` | `models/qwen/iq2_xs/Qwen3.8-Flash-Next-GSQ-RCO-IQ2_XS-00002-of-00002.gguf` | 26.82 GiB（28,800,138,432 B） | `316b46f3a2dbd68c900f43136ab9449f9dcc3725dfd8c794847c204bc161e113` | 主权重分片 2/2 | 是 |
| `qwen3.8-flash-next-125b` | strata | `ISTA-DASLab/Qwen3.8-Flash-Next-GSQ-RCO-GGUF` | `mmproj-Qwen3.8-Flash-Next-BF16.gguf` | `models/qwen/iq2_xs/mmproj-Qwen3.8-Flash-Next-BF16.gguf` | 865.50 MiB（907,543,008 B） | `b1a82259702816a5330d7bd7607cd9676b11780e79ff7348c21103ff3ce49bd0` | 视觉编码器 mmproj（可选） | 可选 |
| `qwen4-35b-a3b` | strata | `unsloth/Qwen4-35B-A3B-GGUF` | `UD-Q4_K_XL/Qwen4-35B-A3B-UD-Q4_K_XL-00001-of-00002.gguf` | `models/qwen4-35b-a3b/Qwen4-35B-A3B-UD-Q4_K_XL-00001-of-00002.gguf` | 23.02 GiB（24,719,106,144 B） | `df7f699db92f4950ec820c89925eb40d912ea6a4c3f0388610b37ffe8a9421e6` | 主权重分片 1/2 | 是 |
| `qwen4-35b-a3b` | strata | `unsloth/Qwen4-35B-A3B-GGUF` | `UD-Q4_K_XL/Qwen4-35B-A3B-UD-Q4_K_XL-00002-of-00002.gguf` | `models/qwen4-35b-a3b/Qwen4-35B-A3B-UD-Q4_K_XL-00002-of-00002.gguf` | 10.73 GiB（11,520,258,240 B） | `419b93856e79a6f2338160d98d3b6b75042c57786af92c3010405b7b808dc4b4` | 主权重分片 2/2（n-gram/MTP） | 是 |
| `qwen4-35b-a3b` | strata | `unsloth/Qwen4-35B-A3B-GGUF` | `mmproj-BF16.gguf` | `models/qwen4-35b-a3b/mmproj-BF16.gguf` | 861.00 MiB（902,822,144 B） | `db3ccef727493272bd338ca87a3e186caaf5fe442118de1c561f7e07ac15a70e` | 视觉编码器 mmproj（可选） | 可选 |
| `qwen3-0.6b-vllm-smoke` | vllm | `Qwen/Qwen3-0.6B` | `.gitattributes` | `models/Qwen3-0.6B/.gitattributes` | 1.53 KiB（1,570 B） | — | 整仓库权重/配置 | 是 |
| `qwen3-0.6b-vllm-smoke` | vllm | `Qwen/Qwen3-0.6B` | `LICENSE` | `models/Qwen3-0.6B/LICENSE` | 11.08 KiB（11,343 B） | — | 整仓库权重/配置 | 是 |
| `qwen3-0.6b-vllm-smoke` | vllm | `Qwen/Qwen3-0.6B` | `README.md` | `models/Qwen3-0.6B/README.md` | 13.64 KiB（13,965 B） | — | 整仓库权重/配置 | 是 |
| `qwen3-0.6b-vllm-smoke` | vllm | `Qwen/Qwen3-0.6B` | `config.json` | `models/Qwen3-0.6B/config.json` | 726.00 B（726 B） | — | 整仓库权重/配置 | 是 |
| `qwen3-0.6b-vllm-smoke` | vllm | `Qwen/Qwen3-0.6B` | `generation_config.json` | `models/Qwen3-0.6B/generation_config.json` | 239.00 B（239 B） | — | 整仓库权重/配置 | 是 |
| `qwen3-0.6b-vllm-smoke` | vllm | `Qwen/Qwen3-0.6B` | `merges.txt` | `models/Qwen3-0.6B/merges.txt` | 1.59 MiB（1,671,853 B） | — | 整仓库权重/配置 | 是 |
| `qwen3-0.6b-vllm-smoke` | vllm | `Qwen/Qwen3-0.6B` | `model.safetensors` | `models/Qwen3-0.6B/model.safetensors` | 1.40 GiB（1,503,300,328 B） | `f47f71177f32bcd101b7573ec9171e6a57f4f4d31148d38e382306f42996874b` | 整仓库权重/配置 | 是 |
| `qwen3-0.6b-vllm-smoke` | vllm | `Qwen/Qwen3-0.6B` | `tokenizer.json` | `models/Qwen3-0.6B/tokenizer.json` | 10.89 MiB（11,422,654 B） | `aeb13307a71acd8fe81861d94ad54ab689df773318809eed3cbe794b4492dae4` | 整仓库权重/配置 | 是 |
| `qwen3-0.6b-vllm-smoke` | vllm | `Qwen/Qwen3-0.6B` | `tokenizer_config.json` | `models/Qwen3-0.6B/tokenizer_config.json` | 9.50 KiB（9,732 B） | — | 整仓库权重/配置 | 是 |
| `qwen3-0.6b-vllm-smoke` | vllm | `Qwen/Qwen3-0.6B` | `vocab.json` | `models/Qwen3-0.6B/vocab.json` | 2.65 MiB（2,776,833 B） | — | 整仓库权重/配置 | 是 |
| `qwen4-35b-a3b-fp8` | vllm | `Qwen/Qwen4-35B-A3B-FP8` | `.gitattributes` | `models/Qwen4-35B-A3B-FP8/.gitattributes` | 2.36 KiB（2,416 B） | — | 整仓库权重/配置 | 是 |
| `qwen4-35b-a3b-fp8` | vllm | `Qwen/Qwen4-35B-A3B-FP8` | `LICENSE` | `models/Qwen4-35B-A3B-FP8/LICENSE` | 11.27 KiB（11,544 B） | — | 整仓库权重/配置 | 是 |
| `qwen4-35b-a3b-fp8` | vllm | `Qwen/Qwen4-35B-A3B-FP8` | `README-tokenizer.md` | `models/Qwen4-35B-A3B-FP8/README-tokenizer.md` | 7.26 KiB（7,431 B） | — | 整仓库权重/配置 | 是 |
| `qwen4-35b-a3b-fp8` | vllm | `Qwen/Qwen4-35B-A3B-FP8` | `README.md` | `models/Qwen4-35B-A3B-FP8/README.md` | 15.86 KiB（16,239 B） | — | 整仓库权重/配置 | 是 |
| `qwen4-35b-a3b-fp8` | vllm | `Qwen/Qwen4-35B-A3B-FP8` | `config.json` | `models/Qwen4-35B-A3B-FP8/config.json` | 60.73 KiB（62,190 B） | — | 整仓库权重/配置 | 是 |
| `qwen4-35b-a3b-fp8` | vllm | `Qwen/Qwen4-35B-A3B-FP8` | `configuration.json` | `models/Qwen4-35B-A3B-FP8/configuration.json` | 29.00 B（29 B） | — | 整仓库权重/配置 | 是 |
| `qwen4-35b-a3b-fp8` | vllm | `Qwen/Qwen4-35B-A3B-FP8` | `encoding_qwen4.py` | `models/Qwen4-35B-A3B-FP8/encoding_qwen4.py` | 31.98 KiB（32,745 B） | — | 整仓库权重/配置 | 是 |
| `qwen4-35b-a3b-fp8` | vllm | `Qwen/Qwen4-35B-A3B-FP8` | `generation_config.json` | `models/Qwen4-35B-A3B-FP8/generation_config.json` | 201.00 B（201 B） | — | 整仓库权重/配置 | 是 |
| `qwen4-35b-a3b-fp8` | vllm | `Qwen/Qwen4-35B-A3B-FP8` | `model-00001-of-00033.safetensors` | `models/Qwen4-35B-A3B-FP8/model-00001-of-00033.safetensors` | 1.79 GiB（1,920,045,114 B） | `590b39795890b183ec2611a98426cb940769ab4ed0ec99d37c1483dc93250554` | 整仓库权重/配置 | 是 |
| `qwen4-35b-a3b-fp8` | vllm | `Qwen/Qwen4-35B-A3B-FP8` | `model-00002-of-00033.safetensors` | `models/Qwen4-35B-A3B-FP8/model-00002-of-00033.safetensors` | 1.79 GiB（1,920,044,992 B） | `1b259768572b67f4d552398fd02d9392c6b97541473bcac720cdfd80357d8a0d` | 整仓库权重/配置 | 是 |
| `qwen4-35b-a3b-fp8` | vllm | `Qwen/Qwen4-35B-A3B-FP8` | `model-00003-of-00033.safetensors` | `models/Qwen4-35B-A3B-FP8/model-00003-of-00033.safetensors` | 1.79 GiB（1,920,044,992 B） | `7232efe5ad1b509f5395b4161fb53de238432e35c72b0e97ff441ccac0840053` | 整仓库权重/配置 | 是 |
| `qwen4-35b-a3b-fp8` | vllm | `Qwen/Qwen4-35B-A3B-FP8` | `model-00004-of-00033.safetensors` | `models/Qwen4-35B-A3B-FP8/model-00004-of-00033.safetensors` | 1.79 GiB（1,920,044,992 B） | `4edb8b804706f1c2c079846688cdeb317cbd71517e5f66626a48f4e31899f3ca` | 整仓库权重/配置 | 是 |
| `qwen4-35b-a3b-fp8` | vllm | `Qwen/Qwen4-35B-A3B-FP8` | `model-00005-of-00033.safetensors` | `models/Qwen4-35B-A3B-FP8/model-00005-of-00033.safetensors` | 1.79 GiB（1,920,044,992 B） | `2f7cf2fbc45bb3a070e7a1fe06d351485a2ce24078a211986a6af3b68989aa1b` | 整仓库权重/配置 | 是 |
| `qwen4-35b-a3b-fp8` | vllm | `Qwen/Qwen4-35B-A3B-FP8` | `model-00006-of-00033.safetensors` | `models/Qwen4-35B-A3B-FP8/model-00006-of-00033.safetensors` | 1.79 GiB（1,920,044,992 B） | `65b02d642526b9c88498b226e6fe268ad28013e8885ed325847d1e49e758376d` | 整仓库权重/配置 | 是 |
| `qwen4-35b-a3b-fp8` | vllm | `Qwen/Qwen4-35B-A3B-FP8` | `model-00007-of-00033.safetensors` | `models/Qwen4-35B-A3B-FP8/model-00007-of-00033.safetensors` | 1.79 GiB（1,920,044,992 B） | `14c77631d60cf2bbcf18de77ed508943194b52a5653a3f1777d02fce7002f95f` | 整仓库权重/配置 | 是 |
| `qwen4-35b-a3b-fp8` | vllm | `Qwen/Qwen4-35B-A3B-FP8` | `model-00008-of-00033.safetensors` | `models/Qwen4-35B-A3B-FP8/model-00008-of-00033.safetensors` | 1.79 GiB（1,920,044,992 B） | `0c1f67f91b7427f3302d025fb83e82e06664c39dec09d894b2ac0014b78611a3` | 整仓库权重/配置 | 是 |
| `qwen4-35b-a3b-fp8` | vllm | `Qwen/Qwen4-35B-A3B-FP8` | `model-00009-of-00033.safetensors` | `models/Qwen4-35B-A3B-FP8/model-00009-of-00033.safetensors` | 1.79 GiB（1,920,045,000 B） | `f4e6292823969e6255073f9d4512ee1b9730ccf5514c1bbafc4beab2f39dbba6` | 整仓库权重/配置 | 是 |
| `qwen4-35b-a3b-fp8` | vllm | `Qwen/Qwen4-35B-A3B-FP8` | `model-00010-of-00033.safetensors` | `models/Qwen4-35B-A3B-FP8/model-00010-of-00033.safetensors` | 1.79 GiB（1,920,045,000 B） | `25bca5d4e2298594af8968bea60b4ca6031c2d7f97aafb47b41636114c349d8d` | 整仓库权重/配置 | 是 |
| `qwen4-35b-a3b-fp8` | vllm | `Qwen/Qwen4-35B-A3B-FP8` | `model-00011-of-00033.safetensors` | `models/Qwen4-35B-A3B-FP8/model-00011-of-00033.safetensors` | 1.71 GiB（1,841,239,424 B） | `dcf8a4a0de7b8ec037346419730efa457c6c9af816e0e1b7793c3e2f3612e3f8` | 整仓库权重/配置 | 是 |
| `qwen4-35b-a3b-fp8` | vllm | `Qwen/Qwen4-35B-A3B-FP8` | `model-00012-of-00033.safetensors` | `models/Qwen4-35B-A3B-FP8/model-00012-of-00033.safetensors` | 1.75 GiB（1,880,020,064 B） | `0fe1c383327a46b88fb6d5b575b625a9bf25de4186c2944186655846d6c4eef0` | 整仓库权重/配置 | 是 |
| `qwen4-35b-a3b-fp8` | vllm | `Qwen/Qwen4-35B-A3B-FP8` | `model-00013-of-00033.safetensors` | `models/Qwen4-35B-A3B-FP8/model-00013-of-00033.safetensors` | 1.50 GiB（1,611,445,048 B） | `1ccd75d58b0acbbcd293bf880ff22cd9410a2af8ae8cd0c3d7e506f57b085d8c` | 整仓库权重/配置 | 是 |
| `qwen4-35b-a3b-fp8` | vllm | `Qwen/Qwen4-35B-A3B-FP8` | `model-00014-of-00033.safetensors` | `models/Qwen4-35B-A3B-FP8/model-00014-of-00033.safetensors` | 1.50 GiB（1,611,445,048 B） | `7fedd361d91743099116970af1618aed011337eab391bc9ea4910cb3a485fee5` | 整仓库权重/配置 | 是 |
| `qwen4-35b-a3b-fp8` | vllm | `Qwen/Qwen4-35B-A3B-FP8` | `model-00015-of-00033.safetensors` | `models/Qwen4-35B-A3B-FP8/model-00015-of-00033.safetensors` | 1.50 GiB（1,611,445,048 B） | `1f701e139138ea97f8d78224f15a4238906cc8bdff7a636cf98e41159eabe6cb` | 整仓库权重/配置 | 是 |
| `qwen4-35b-a3b-fp8` | vllm | `Qwen/Qwen4-35B-A3B-FP8` | `model-00016-of-00033.safetensors` | `models/Qwen4-35B-A3B-FP8/model-00016-of-00033.safetensors` | 1.50 GiB（1,611,446,584 B） | `994f5895c63e83e04094fe0d1de00d1952c5d9fcf1ed6a0aa8e2456e54868027` | 整仓库权重/配置 | 是 |
| `qwen4-35b-a3b-fp8` | vllm | `Qwen/Qwen4-35B-A3B-FP8` | `model-00017-of-00033.safetensors` | `models/Qwen4-35B-A3B-FP8/model-00017-of-00033.safetensors` | 1.50 GiB（1,611,513,792 B） | `e18e5f4039ec4a64fa876679544cddde10a9391a229a42c3f49b73f7e825d5cf` | 整仓库权重/配置 | 是 |
| `qwen4-35b-a3b-fp8` | vllm | `Qwen/Qwen4-35B-A3B-FP8` | `model-00018-of-00033.safetensors` | `models/Qwen4-35B-A3B-FP8/model-00018-of-00033.safetensors` | 1.50 GiB（1,611,448,120 B） | `c8064280afc7f6f5db62a0b440fab295143bbb733206c70c0fdcc9ba03f34d25` | 整仓库权重/配置 | 是 |
| `qwen4-35b-a3b-fp8` | vllm | `Qwen/Qwen4-35B-A3B-FP8` | `model-00019-of-00033.safetensors` | `models/Qwen4-35B-A3B-FP8/model-00019-of-00033.safetensors` | 1.52 GiB（1,628,225,560 B） | `2638b74dec33c509cc40747582221690321afc7a137ad73e23e6b603033745da` | 整仓库权重/配置 | 是 |
| `qwen4-35b-a3b-fp8` | vllm | `Qwen/Qwen4-35B-A3B-FP8` | `model-00020-of-00033.safetensors` | `models/Qwen4-35B-A3B-FP8/model-00020-of-00033.safetensors` | 1.50 GiB（1,613,611,120 B） | `a7a852d73d7f667ec5dc8134e905aefc481bcaf37c59be99cc637cd76f5a1274` | 整仓库权重/配置 | 是 |
| `qwen4-35b-a3b-fp8` | vllm | `Qwen/Qwen4-35B-A3B-FP8` | `model-00021-of-00033.safetensors` | `models/Qwen4-35B-A3B-FP8/model-00021-of-00033.safetensors` | 1.50 GiB（1,615,642,608 B） | `b274bbd769a5336ae1d0349429d559f5d3856359be3bded0ae24b6801f055fb2` | 整仓库权重/配置 | 是 |
| `qwen4-35b-a3b-fp8` | vllm | `Qwen/Qwen4-35B-A3B-FP8` | `model-00022-of-00033.safetensors` | `models/Qwen4-35B-A3B-FP8/model-00022-of-00033.safetensors` | 1.50 GiB（1,611,448,120 B） | `4688193b50b7c161d9eec8c54517f7daa780efce5e55b6d91b2943bc430de7f4` | 整仓库权重/配置 | 是 |
| `qwen4-35b-a3b-fp8` | vllm | `Qwen/Qwen4-35B-A3B-FP8` | `model-00023-of-00033.safetensors` | `models/Qwen4-35B-A3B-FP8/model-00023-of-00033.safetensors` | 1.50 GiB（1,611,464,648 B） | `c0b41f8fdcea2908d02fb919d16251b13c7a8cb8e9ed0b474a5ec5dcf855f596` | 整仓库权重/配置 | 是 |
| `qwen4-35b-a3b-fp8` | vllm | `Qwen/Qwen4-35B-A3B-FP8` | `model-00024-of-00033.safetensors` | `models/Qwen4-35B-A3B-FP8/model-00024-of-00033.safetensors` | 1.50 GiB（1,611,448,120 B） | `0f751896eeb14d9a1d2b1d5e06d5bcff6286ac2dd9c42c6f19a53184c0d1b1ab` | 整仓库权重/配置 | 是 |
| `qwen4-35b-a3b-fp8` | vllm | `Qwen/Qwen4-35B-A3B-FP8` | `model-00025-of-00033.safetensors` | `models/Qwen4-35B-A3B-FP8/model-00025-of-00033.safetensors` | 1.50 GiB（1,612,496,832 B） | `1fcc83952a05816836530bce4eb7157a4205b88bb6f98a115b2b92c5ace8c9b9` | 整仓库权重/配置 | 是 |
| `qwen4-35b-a3b-fp8` | vllm | `Qwen/Qwen4-35B-A3B-FP8` | `model-00026-of-00033.safetensors` | `models/Qwen4-35B-A3B-FP8/model-00026-of-00033.safetensors` | 1.50 GiB（1,611,448,120 B） | `eea002917b42fc5943672758014f188b0367834ae89e05c25703580045292891` | 整仓库权重/配置 | 是 |
| `qwen4-35b-a3b-fp8` | vllm | `Qwen/Qwen4-35B-A3B-FP8` | `model-00027-of-00033.safetensors` | `models/Qwen4-35B-A3B-FP8/model-00027-of-00033.safetensors` | 1.57 GiB（1,682,752,024 B） | `99c8abd88da7007b948b3f247c7376b1fb57caf6cb2c6a47ccb68589f5820180` | 整仓库权重/配置 | 是 |
| `qwen4-35b-a3b-fp8` | vllm | `Qwen/Qwen4-35B-A3B-FP8` | `model-00028-of-00033.safetensors` | `models/Qwen4-35B-A3B-FP8/model-00028-of-00033.safetensors` | 1.50 GiB（1,613,545,432 B） | `90df3470c7652c5e9afd5a9b31df9dc249fd0d5e08314d50fde5f8bda69f81f5` | 整仓库权重/配置 | 是 |
| `qwen4-35b-a3b-fp8` | vllm | `Qwen/Qwen4-35B-A3B-FP8` | `model-00029-of-00033.safetensors` | `models/Qwen4-35B-A3B-FP8/model-00029-of-00033.safetensors` | 1.50 GiB（1,611,513,808 B） | `fb4b395a1b844972323c5d23963643b5a014373f0ed5ebe0f958e6bfdd0900f5` | 整仓库权重/配置 | 是 |
| `qwen4-35b-a3b-fp8` | vllm | `Qwen/Qwen4-35B-A3B-FP8` | `model-00030-of-00033.safetensors` | `models/Qwen4-35B-A3B-FP8/model-00030-of-00033.safetensors` | 1.50 GiB（1,611,464,648 B） | `056888b2ef57e7e69a7ca0af343189f766272c7984835fb486ba40edae4ffe92` | 整仓库权重/配置 | 是 |
| `qwen4-35b-a3b-fp8` | vllm | `Qwen/Qwen4-35B-A3B-FP8` | `model-00031-of-00033.safetensors` | `models/Qwen4-35B-A3B-FP8/model-00031-of-00033.safetensors` | 2.22 GiB（2,380,878,184 B） | `24af2a2940a18bda08409d2be50d53778b8ddacc9d11d403b0a95441a05e6f8d` | 整仓库权重/配置 | 是 |
| `qwen4-35b-a3b-fp8` | vllm | `Qwen/Qwen4-35B-A3B-FP8` | `model-00032-of-00033.safetensors` | `models/Qwen4-35B-A3B-FP8/model-00032-of-00033.safetensors` | 3.71 GiB（3,983,573,400 B） | `3673dc5c3af753b83c52a1e654b7c5fd2337f9d8d43b5d90b406050f73293c6e` | 整仓库权重/配置 | 是 |
| `qwen4-35b-a3b-fp8` | vllm | `Qwen/Qwen4-35B-A3B-FP8` | `model-00033-of-00033.safetensors` | `models/Qwen4-35B-A3B-FP8/model-00033-of-00033.safetensors` | 1.65 GiB（1,775,814,456 B） | `59865f32c67e822cb00fec3e8ba42fc2c5e151618d2d912c725619882c13ff58` | 整仓库权重/配置 | 是 |
| `qwen4-35b-a3b-fp8` | vllm | `Qwen/Qwen4-35B-A3B-FP8` | `model.safetensors.index.json` | `models/Qwen4-35B-A3B-FP8/model.safetensors.index.json` | 7.00 MiB（7,340,981 B） | — | 整仓库权重/配置 | 是 |
| `qwen4-35b-a3b-fp8` | vllm | `Qwen/Qwen4-35B-A3B-FP8` | `preprocessor_config.json` | `models/Qwen4-35B-A3B-FP8/preprocessor_config.json` | 476.00 B（476 B） | — | 整仓库权重/配置 | 是 |
| `qwen4-35b-a3b-fp8` | vllm | `Qwen/Qwen4-35B-A3B-FP8` | `processing_qwen4.py` | `models/Qwen4-35B-A3B-FP8/processing_qwen4.py` | 30.60 KiB（31,336 B） | — | 整仓库权重/配置 | 是 |
| `qwen4-35b-a3b-fp8` | vllm | `Qwen/Qwen4-35B-A3B-FP8` | `processor_config.json` | `models/Qwen4-35B-A3B-FP8/processor_config.json` | 132.00 B（132 B） | — | 整仓库权重/配置 | 是 |
| `qwen4-35b-a3b-fp8` | vllm | `Qwen/Qwen4-35B-A3B-FP8` | `qwen4_detector.py` | `models/Qwen4-35B-A3B-FP8/qwen4_detector.py` | 7.60 KiB（7,781 B） | — | 整仓库权重/配置 | 是 |
| `qwen4-35b-a3b-fp8` | vllm | `Qwen/Qwen4-35B-A3B-FP8` | `tiktoken.model` | `models/Qwen4-35B-A3B-FP8/tiktoken.model` | 4.37 MiB（4,579,414 B） | `8dde380a6405e935f5de16a99eb61c824f3f814dd1ed298784c72babb7a03cdd` | 整仓库权重/配置 | 是 |
| `qwen4-35b-a3b-fp8` | vllm | `Qwen/Qwen4-35B-A3B-FP8` | `tokenization_qwen4.py` | `models/Qwen4-35B-A3B-FP8/tokenization_qwen4.py` | 14.42 KiB（14,766 B） | — | 整仓库权重/配置 | 是 |
| `qwen4-35b-a3b-fp8` | vllm | `Qwen/Qwen4-35B-A3B-FP8` | `tokenizer-compat/chat_template.jinja` | `models/Qwen4-35B-A3B-FP8/tokenizer-compat/chat_template.jinja` | 11.62 KiB（11,897 B） | — | 整仓库权重/配置 | 是 |
| `qwen4-35b-a3b-fp8` | vllm | `Qwen/Qwen4-35B-A3B-FP8` | `tokenizer-compat/merges.txt` | `models/Qwen4-35B-A3B-FP8/tokenizer-compat/merges.txt` | 3.43 MiB（3,600,846 B） | — | 整仓库权重/配置 | 是 |
| `qwen4-35b-a3b-fp8` | vllm | `Qwen/Qwen4-35B-A3B-FP8` | `tokenizer-compat/tokenizer.json` | `models/Qwen4-35B-A3B-FP8/tokenizer-compat/tokenizer.json` | 12.69 MiB（13,305,274 B） | `acfb8b5f1aefe5b6705cb33f4bd82e0525efcd6c26658f26a15397696983262e` | 整仓库权重/配置 | 是 |
| `qwen4-35b-a3b-fp8` | vllm | `Qwen/Qwen4-35B-A3B-FP8` | `tokenizer-compat/tokenizer_config.json` | `models/Qwen4-35B-A3B-FP8/tokenizer-compat/tokenizer_config.json` | 8.44 KiB（8,645 B） | — | 整仓库权重/配置 | 是 |
| `qwen4-35b-a3b-fp8` | vllm | `Qwen/Qwen4-35B-A3B-FP8` | `tokenizer-compat/vocab.json` | `models/Qwen4-35B-A3B-FP8/tokenizer-compat/vocab.json` | 6.65 MiB（6,970,804 B） | — | 整仓库权重/配置 | 是 |
| `qwen4-35b-a3b-fp8` | vllm | `Qwen/Qwen4-35B-A3B-FP8` | `tokenizer_config.json` | `models/Qwen4-35B-A3B-FP8/tokenizer_config.json` | 7.16 KiB（7,334 B） | — | 整仓库权重/配置 | 是 |
| `qwen4-35b-a3b-fp8` | vllm | `Qwen/Qwen4-35B-A3B-FP8` | `video_preprocessor_config.json` | `models/Qwen4-35B-A3B-FP8/video_preprocessor_config.json` | 471.00 B（471 B） | — | 整仓库权重/配置 | 是 |
| `minimax-h3` | comfyui | 外挂卷 | — | `/models` | 约 121.7 GB | — | 外挂 /models 共享权重库（10 个权威权重，约 121.7 GB） | 外挂 |

## 三、一键下载脚本

脚本：`scripts/download-models.sh`；清单：`scripts/model-files.tsv`（同目录，脚本自动定位，不依赖当前工作目录）。

```bash
# 查看模型体积统计 / 导出 Markdown 表格
./scripts/download-models.sh --list
./scripts/download-models.sh --table

# 一键下载全部 8 个可下载模型（仅必需文件，约 212 GiB）
./scripts/download-models.sh

# 仅下载指定模型，含可选视觉编码器/MTP draft，并写 Strata .done 完成标记
./scripts/download-models.sh --optional --strata-done qwen4-35b-a3b qwen3.8-flash-next-125b

# 落到云端 GPU 节点 workdir，供部署直接复用（跳过重复下载）
./scripts/download-models.sh --dir /home/deploy/mangosteen --optional --strata-done qwen4-35b-a3b

# 仅校验已下载文件 / 断点续传重试 / 干跑
./scripts/download-models.sh --verify-only qwen4-35b-a3b
./scripts/download-models.sh --force qwen2.5-0.5b
./scripts/download-models.sh --dry-run qwen3.8-flash-next-125b
```

### 下载实现要点

- **aria2c 多连接**：默认 `-x 16 -s 16 -k 16M`，`--continue=true` 断点续传，`--file-allocation=none` 避免大文件预分配，`.download.ok` 记录文件大小；支持 `--connections/--splits/--min-split-size` 调参。
- **镜像自动回退**：主源 `hf-mirror.com`，失败自动切换 `huggingface.co`（`--mirror` 可指定反向优先级）；这与 Mangosteen 框架 `RemoteModelDownloader::candidate_urls` 的策略一致（hf-mirror 走 aria2c 实测可达 ~26–74 MB/s，huggingface.co xet CDN 常见 403）。
- **强校验**：下载完成后核对字节数与 SHA256（macOS `shasum -a 256` / Linux `sha256sum`），失败立即报错不写完成标记；可用 `--no-verify` 跳过（不推荐）。
- **Strata 完成标记**：`--strata-done` 时按 `<file>.done` 写入 `sha256 <hash>`，与 `StrataEngine::prepare_engine_managed_model` 的格式一致，使 `strata launch` 直接复用本地权重、跳过 modelscope 单连接下载（实测 7 MB/s）。
- **落位与云端一致**：`models/` 下按引擎插件目录规则平铺（llama.cpp 保留仓内相对路径如 `MTP/`；Strata 按 `models/<family>/<quant>/` 且取 basename；vLLM 整仓库落 `models/<repo>/`），可直接作为 `--reuse-instance` 的本地预热目录。
- **外挂模型**：`minimax-h3` 由 `/models` 外挂卷提供，脚本默认跳过；`qwen4-35b-a3b-fp8` 在 compshare 节点同样可复用 `/models`，但脚本无参数一键下载时仍会一并预取整仓库（56.07 GiB），如不需要请显式指定模型 ID 列表。加 `--external` 可打印 `minimax-h3` 的 10 个权威权重说明（约 121.7 GB，来自 `/model/ModelScope/Comfy-Org/MiniMax-H3`，详见 `docs/MINIMAX-H3-REPLICA-TECHNICAL-ARCHIVE.md` §四）。
- **依赖安装**：macOS `brew install aria2`，Linux `apt-get install aria2` / `yum install aria2`。

## 四、模板与清单的对应关系

| 模板字段 | 清单列 | 说明 |
|---|---|---|
| `model` / `auxiliary_models` | `file`、`role`、`required` | `model` 中逗号分隔的多个分片全部按必需文件处理；`auxiliary_models` 中的 mmproj / MTP draft 为可选 |
| `source` + `repository` | `repo` | 下载 URL = `https://<mirror>/<repo>/resolve/main/<file>` |
| `HASHES` 常量 | `sha256` | 来自 `crates/models/src/*.rs`，与 HF LFS `lfs.sha256` 逐一核对一致 |
| 引擎插件 `model_download_dir` | `local_rel` | 决定 Strata 平铺目录与 vLLM 整仓库目录 |
| `resource_disk_bytes` | 总览「系统盘档位」 | 模板唯一真源推导 100G / 139G 盘 |

