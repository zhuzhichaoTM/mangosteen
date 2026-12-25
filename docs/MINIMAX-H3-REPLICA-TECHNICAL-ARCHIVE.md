# MiniMax-H3 ComfyUI 镜像（v1.56）复刻方案 · 实地核查终版

> **定位**：本文为一键复刻包 `deploy-bundle.tar.gz` 内的原始技术档案（保留原文以逐字对应包内脚本与资产），文中 `assets/` 等相对路径均指 bundle 内目录；在 mangosteen 中的部署与使用请从 [`MINIMAX-H3-USAGE.md`](MINIMAX-H3-USAGE.md) 开始，架构与落点见 [`MANGOSTEEN-COMFYUI-REPLICA-DESIGN.md`](MANGOSTEEN-COMFYUI-REPLICA-DESIGN.md)。
> **核查方式**：2026-12-23 通过 SSH 直连优云智算已启动的源镜像实例（RTX 4090 24G / 驱动 595.80），逐项读取真实运行时、源码、commit、模型目录、启动脚本、工作流与二进制架构；并导出 7 个预置工作流、用户设置与 pip 冻结清单到 `assets/`。
> **结论**：源镜像的软件与工作流资产已 100% 可见，可按 1:1 从 0 到 1 复刻；但此前基于页面元数据的若干推断已被实测推翻，本版为唯一有效依据。
> **配套资产**：`assets/workflows/*.json`（7 个作者预置工作流）、`assets/input/`（7 个工作流引用的示例输入素材）、`assets/comfy.settings.json`、`assets/pip-freeze.txt`（394 个包精确版本）、`assets/reference-scripts/`（源镜像启停脚本与 supervisor 配置原文）。
> **归档刷新（2026-12-24）**：3090 真机已可一键重新复刻部署；本版按最终实测刷新 §十二 实施代码说明、新增 §十三 真机实测与运维手册，三份文档与全部实施代码统一打入 `deploy-bundle.tar.gz` 归档。
> **阅读指引**：**§十一「最终实现方案（规整版）」为总纲**，汇总完整复刻判定、50 GB 基础镜像约束、**§11.8 资源开销与 100G 默认硬盘判定**、**§11.9 源镜像模型资源分配与「0 盘」机制**、分层实现清单与启动/关闭设计；**§十二「实施开发计划与一键式安装脚本」为落地执行手册**，配套 `IMPLEMENTATION_PLAN.md`、`install.sh`、`lib/`、`acceptance/` 与 `deploy-bundle.tar.gz`；**§十三「3090 真机复刻实测与运维手册」为最终归档**，记录一键复刻实测结果、5 s / 10 s / 15 s 时长验收机制、triton 显存修复、安全加固与故障处置；**`WORKFLOW_PARAMETERS.md` 为 7 工作流 286 项可调参数完整归档**（控件、当前值、类型/范围、作用、5 s / 10 s / 15 s 切换指引）；§一~§十为支撑该方案的一手核查证据与细节。

---

## 一、结论摘要与前序方案修正

| 项 | 此前推断 | 实地核查结果 | 对复刻的影响 |
|---|---|---|---|
| 内核版本 | ComfyUI `v0.47.0` tag `4ff9e843` | **`v0.47.0-30-gd88d77de7`**（2026-12-04，tag 后 30 个 commit）；前端 `1.61.13`；模板 `0.11.126` | 必须按 commit `d88d77de` 克隆，不能用 tag |
| 插件数量 | 19 个（含 `ComfyUI-KJNodes`） | **18 个，无 KJNodes**；`Patch Sage Attention KJ` 不存在 | 插件清单与加速链路重写 |
| 实际稀疏加速 | SageAttention 全局 `--use-sage-attention` | 启动参数为默认（日志 `Using xformers attention`）；**`SolAttnMiniMax` 节点来自 `comfyui-minimax-h3-audio-T8`，调用 `comfy_kitchen.sol_attn`**；`sageattention==2.2.0+sm89` 已装但仅可选调用 | 加速核心从 Sage 改为 comfy_kitchen + SolAttn |
| 模型存储 | 53 GB 镜像内打包约 53 GB 权重 | `/workspace/ComfyUI/models` 中 22 个文件**软链到平台 `/model/ModelScope/Comfy-Org/MiniMax-H3`**（40T UPFS 共享库）；镜像实体仅 LoRA/放大模型 ≈16 GB | 自建无 `/model`，必须自行下载；7 个工作流权威必需集为 **121.7 GB** |
| 预置工作流 | 作者私有工作流不可得，用官方模板替代 | **7 个作者工作流全部在 `user/default/workflows/` 并已导出**；采样用 `dual_clock_euler` / `euler` + `SolAttnMiniMax` + BlockCache | 可直接 1:1 复刻，无需重建 |
| Python | Python 3.12（不明发行版） | **Miniconda `py312` 环境 Python 3.12.11**（`/usr/local/miniconda3/envs/py312`）；系统 `/usr/bin/python3` 为 3.10.12 且无 torch；JupyterLab 在 base 环境 3.13 | 复刻须显式固定解释器路径 |
| CUDA | 系统 CUDA 13.0 + 编译期对齐 | `/usr/local/cuda -> cuda-13.0`（nvcc 13.0.48，不在 PATH）；另残留 `cuda-12.8`；运行期 CUDA 13.0 由 `torch==2.9.1+cu130` wheel 提供，cuDNN 9.13.0 | 与用户基础环境 CUDA 13.2 存在编译期次版本差 |
| 显存优化 | 未识别 | `comfy-aimdo==0.6.0` 提供 **DynamicVRAM** + ComfyUI **RAM pressure cache**，日志均显示已启用 | 这是 24G 卡装下 34 GB DiT 的关键，必须保留 |
| 3090 可行性 | sm_86 可完整跑通 | **`comfy_kitchen 0.2.42` CUDA 后端 cubin 仅 sm_75/80/89/90a/100/120，PTX 最低 sm_89，无 sm_86**；需启用 eager/triton 兜底或 dense fallback | 3090 可做全流程验证，但必须加一层后端降级（见 §六） |

---

## 二、源镜像真实环境清单（一手数据）

### 2.1 系统、运行时与服务

| 层 | 实测值 |
|---|---|
| OS / 内核 | Ubuntu 22.04.5 LTS / `5.15.0-113-generic` |
| GPU / 驱动 | NVIDIA GeForce RTX 4090 24564 MiB / 驱动 595.80 / capability `(8,9)` |
| CPU / 内存 | AMD EPYC 7543 32-Core / 62 GiB RAM（日志显示 65536 MB） |
| Python | `/usr/local/miniconda3/envs/py312/bin/python` = 3.12.11（Anaconda） |
| PyTorch | `torch==2.9.1+cu130`、`torchvision==0.24.1+cu130`、`torchaudio==2.9.1+cu130`、`triton==3.5.1`、cuDNN 9.13.0 |
| CUDA 工具链 | `/usr/local/cuda-13.0/bin/nvcc` = 13.0.48（PATH 未含 `/usr/local/cuda/bin`）；gcc 11.4.0 |
| 核心二进制包 | `comfy-kitchen==0.2.42`、`comfy-aimdo==0.6.0`、`xformers==0.0.33.post2`、`sageattention==2.2.0+sm89`、`av==19.0.2`、`transformers==4.57.6`、`safetensors==0.8.0`、`numpy==2.2.6` |
| ComfyUI 内核 | `v0.47.0-30-gd88d77de7`（`comfyui_version.py` = `0.47.0`）；`comfyui_frontend_package==1.61.13`、`comfyui_workflow_templates==0.11.126`、`comfyui-embedded-docs==0.5.18` |
| 启动命令 | `/usr/local/miniconda3/envs/py312/bin/python main.py --listen 0.0.0.0 --auto-launch --enable-cors-header --port 8188`（**无 `--use-sage-attention`**） |
| 注意力后端 | 日志 `Using xformers attention` + `DynamicVRAM support detected and enabled` + `Using RAM pressure cache`；`comfy_kitchen` 四后端 eager/cuda/triton/hip 中 cuda 与 eager 可用、triton 默认 disabled |
| 注册节点数 | `/object_info` 共 **2519** 个节点；18 个 custom_nodes 全部 0 报错加载 |
| 服务端口 | ComfyUI `:8188`、JupyterLab `:8888`（base conda 3.13，token=`JUPYTER_TOKEN`）、FileBrowser `:8889`（`root:"/"`，共用同一 token） |

### 2.2 启动链路（`/entrypoint.sh` 与 `/workspace/*.sh` 实测）

1. `set_sshd_option Port 23` + 按 `SSH_LOGIN_MODE`（Password/KeyPair）设置 root 登录，启动 sshd，并 `unset` 注入的凭据
2. 启动 `/usr/bin/supervisord`（优先 `/usr/supervisor/supervisord.conf`，否则 `/etc/supervisor/supervisord.conf`），加载 `/etc/supervisor/conf.d/{jupyterlab,filebrowser}.conf` 两个 `autostart=true / autorestart=true` 程序
   - JupyterLab：`/usr/local/miniconda3/bin/jupyter-lab --ip=0.0.0.0 --port=8888 --no-browser --allow-root --ServerApp.token=${JUPYTER_TOKEN} --notebook-dir=/ --ServerApp.terminado_settings='{"shell_command": ["/bin/bash","-l"]}'`（base conda 3.13）
   - FileBrowser：`/model/other/filebrowser/filebrowser -c /filebrowser/config.json`（`0.0.0.0:8889`、`root:"/"`、`locale: zh-cn`）；启动前用 `${JUPYTER_TOKEN}` 删除并重建 admin 用户
   - 另有 `[program:bdkeep]`（`/root/.wd/bd_keep.sh`）属平台侧保活，非镜像能力
3. 遍历 `/start.d/*.sh`，后台 nohup 执行并写日志到 `/start.d/log/<name>.log`；其中 `YYZS_qi_dong.sh` 与 `/workspace/qi_dong.sh` **内容完全一致（2211 B）**，负责 `cd /workspace/ComfyUI` 后用 py312 绝对路径启动 ComfyUI；`zz.sh` 为平台侧注入守护进程
4. 写入内网 DNS（`100.90.90.90/100`）并 `exec "$@"`
5. 手动模式：`/workspace/qi_dong.sh`（前台启动）与 `/workspace/guan_bi.sh`（按 `/proc` 清理 `main.py` 进程、检查 `/proc/net/tcp{,6}` 的 8188 LISTEN 状态并反查 socket inode、清 5 类锁文件且保留 `comfyui.db`）

> **平台侧不可复刻 / 必须剔除部分**：SSH 端口与密码/密钥注入、内网 DNS、JUPYTER_TOKEN 生成、8188/8888/8889 的公网代理与 `...` 免密登录、GPU 分配与 `/model` UPFS 共享存储挂载，以及 `/start.d/zz.sh`、`[program:bdkeep]` 两个平台注入守护。自建环境用自建 token + Nginx/鉴权网关 + 本地模型目录替代。完整启停设计与逐脚本机制见 **§11.4**。

---

## 三、18 个 custom_nodes 精确 commit 与作用

全部位于 `/workspace/ComfyUI/custom_nodes/`，以下 commit 为 `git log -1 --format=%h` 实测值。

| 分组 | 插件目录 | commit | 作用 |
|---|---|---|---|
| 运维/界面 | `ComfyUI-Manager` | `f9edca91` | 插件与模型管理（V3.44），启动拉取 4 个缓存索引 |
| | `ComfyUI-Crystools` | `2f18256` | GPU/显存/队列监控（v1.27.4） |
| | `ComfyUI-DD-Translation` | `d2d4a6a` | 中文界面汉化 |
| H3 核心加速 | `comfyui-minimax-h3-audio-T8` | `2820d28` | **最关键插件**：提供 `SolAttnMiniMax`、`MiniMaxH3DualClockSamplerT8`（双时钟采样）、`MiniMaxH3AVDecodeT8`、`MiniMaxH3AudioConditioningT8`、Sage 合成器节点 |
| | `comfyui-minimax-h3-blockcache-T8` | `36336dc` | `MiniMaxH3BlockCacheT8` 跨步缓存，`cache_device='cpu'` |
| | `ComfyUI-MiniMax-H3-Turbo` | `4274783` | `MiniMaxH3TurboSampler` / `MiniMaxH3TurboLoRA` |
| | `ComfyUI-MiniMaxH3-Easy` | `5c026b9` | `MiniMaxH3EasyLoader`  bundle 化加载与简易输出 |
| | `ComfyUI-Yusu-MiniMaxH3-Unified` | `4421a91` | 统一封装节点 |
| | `ComfyUI_JR_MiniMaxH3Node` | `cf8a27a` | 自适应缓存/统一加速等扩展节点 |
| 提示/参考/放大 | `comfyui-minimax-h3-prompt-enhancer-T8` | `06c700d` | 提示词增强 |
| | `ComfyUI_Qwen_H3_Prompt` | `e122859` | Qwen 提示词优化 |
| | `ComfyUI-MiniMax-ContextIR` | `a60e0de` | 上下文参考一致性 |
| | `Comfyui_Minimax_h3_latent_Upscaler` | `f34cadb` | 3D 潜空间放大（配 `minimax_h3_latent_upscaler_3d_fp16/fp32`） |
| | `ComfyUI-H3LatentUpscale-jingchen573` | `1b8d93c` | 另一套 H3 潜空间放大 |
| | `Nvidia_RTX_Nodes_ComfyUI` | `38d790d` | NVIDIA RTX 节点 |
| 通用与视频 I/O | `ComfyUI-VideoHelperSuite` | `775ae69` | 视频合成/帧处理（`VHS_VideoCombine`） |
| | `ComfyUI-Easy-Use` | `f141539` | 通用易用节点与 `easy cleanGpuUsed` |
| | `ComfyUI_Comfyroll_CustomNodes` | `d78b780` | 175 个辅助节点（含 `CR Prompt Text`） |

> 另有两个 ComfyUI 自带示例文件 `websocket_image_save.py`、`example_node.py.example`，非插件。

---

## 四、模型资产：7 个工作流的权威必需集

`/workspace/ComfyUI/models` 中 22 个权重文件为指向 `/model/ModelScope/Comfy-Org/MiniMax-H3/...` 的软链，覆盖 12 个 DiT 档位、3 个文本编码器、4 个 ControlNet、3 个 VAE；实体文件为 8 个 LoRA + 2 个 latent upscaler。

**7 个预置工作流实际引用的模型共 10 个，全部存在，合计 121.7 GB（复刻完整能力的权威下载清单）**：

| 类别 | 文件名 | 大小 | 引用工作流 |
|---|---|---:|---|
| DiT | `minimax_h3_fl2va_int8_convrot.safetensors` | 34.04 GB | 7/7 中除 Ref2VA 外全部 |
| DiT | `minimax_h3_ref2va_int8_convrot.safetensors` | 34.04 GB | `H3多参_lora加速_Larryvrh` |
| 文本编码器 | `qwen3vl_32b_minimax_h3_int8_convrot.safetensors` | 27.14 GB | 3 个工作流 |
| 文本编码器 | `qwen3vl_32b_minimax_h3_nvfp4_awq.safetensors` | 15.69 GB | 4 个工作流 |
| 视频 VAE | `minimax_h3_video_vae_fp16.safetensors` | 5.21 GB | 7/7 |
| 音频 VAE | `minimax_h3_audio_vae_fp32.safetensors` | 0.61 GB | 7/7 |
| LoRA | `minimax_h3_turbo_4步加速_comfyui.safetensors` | 0.78 GB | 3 个工作流 |
| LoRA | `lightx2v-h3/minimax_h3_fl2v_turbo_4step_v0.1_comfyui_alpha8-T8-convert.safetensors` | 1.96 GB | T8 双时钟工作流 |
| LoRA | `lightx2v-h3/minimax_h3_fl2v_turbo_8step_v1.0_comfyui_bf16.safetensors` | 1.96 GB | 真实电影感 / H3_Easy |
| LoRA | `Minimax H3真实电影质感V0.1.safetensors` | 0.31 GB | 真实电影感工作流 |

**实体附加文件（镜像内自带，约 16 GB）**：`latent_upscale_models/minimax_h3_latent_upscaler_3d_fp16.safetensors`（690 MB）、`..._fp32.pth`（1.38 GB）、`h3-realism-people_真实人物-t2v-i2v-r2v.safetensors`（131 MB）、以及 `lightx2v-h3/` 下其余 4 个 Turbo LoRA（v0.1 768p、v1.0 768p、v1.1 768p、ref2v 4step，各 1.96 GB）。

**平台共享库额外可选档位（复刻时按需下载，非 7 工作流必需）**：
- `fl2va/ref2va` × `pruned_int8_convrot`（20.97 GB）、`pruned_w6a8`（15.98 GB）、`pruned_fp8_scaled`（20.96 GB）、`pruned_bf16`（40.23 GB）、`bf16`（66.28 GB）
- `minimax_h3_fun_controlnet_union{,_2.0}_pruned_{bf16,int8_convrot}`（2.30~8.38 GB）
- `minimax_h3_video_vae_int8_convrot`（2.81 GB）、10 个 embeddings、3 个官方 LoRA

> 注意：7 个工作流写死了 **非 pruned 的 `minimax_h3_fl2va_int8_convrot`（34.04 GB）** 与 `minimax_h3_video_vae_fp16`（5.21 GB），而非文档原先推断的 `pruned_int8_convrot` + `video_vae_int8_convrot`。若要改用降档权重，必须同步修改工作流下拉值。

---

## 五、7 个预置工作流与加速参数（已导出到 `assets/workflows/`）

| 工作流 | 节点数 | DiT / TE | 采样器与步数 | 加速链路 |
|---|---:|---|---|---|
| `H3文生_lora加速_Larryvrh.json` | 23 | fl2va_int8_convrot / TE int8_convrot | `MiniMaxH3TurboSampler` + `beta 6` | 4步 Turbo LoRA + `easy cleanGpuUsed` |
| `H3图生_lora加速_Larryvrh.json` | 26 | fl2va_int8_convrot / TE nvfp4_awq | `MiniMaxH3TurboSampler` + `simple 8` | 4步 Turbo LoRA |
| `H3多参_lora加速_Larryvrh.json` | 28 | ref2va_int8_convrot / TE nvfp4_awq | `MiniMaxH3TurboSampler` + `simple 12` | `SolAttnMiniMax` + 多参考（9图/3视频/3音频） |
| `H3_Easy_仿即梦SD2.0提示词输入 .json` | 19 | fl2va+ref2va / TE nvfp4_awq | `euler` + `simple 8` | 8step Turbo LoRA + `SolAttnMiniMax` |
| `H3_文+图生视频_真实电影感lora_工作流.json` | 47 | fl2va_int8_convrot / TE int8_convrot | `euler` + `beta 10`（双分支） | 真实电影感 LoRA + 8step Turbo + `BlockCacheT8` + `SolAttnMiniMax` |
| `T8-H3加速lora-双时钟采样4步工作流.json` | 27 | fl2va_int8_convrot / TE int8_convrot | `MiniMaxH3DualClockSamplerT8`: **8 步, shift_video=12, shift_audio=3, dual_clock_euler, native_flow** | `SolAttnMiniMax` + 4步 Turbo LoRA + `MiniMaxH3AVDecodeT8` |
| `T8-双时钟l_lightx2v加速-图片比例自适应.json` | 25 | fl2va_int8_convrot / TE nvfp4_awq | `MiniMaxH3DualClockSamplerT8`: **4 步, shift_video=12, shift_audio=3** | `SolAttnMiniMax` + lightx2v 4step T8-convert LoRA |

**关键参数固化值**：
- `SolAttnMiniMax`：`tau=1.3, start=0.2, end=0.9, min_tokens=12288, sink_conditioning='exact_kv_and_rows', morton=False, morton_curve='2d_frame', centroid_tail=True, routed_cap_percent=0, reuse_qkv_memory=False, dense_blocks=False`
- `MiniMaxH3BlockCacheT8`：`residual_diff_threshold=0.14, start=0.15, end=0.9, max_consecutive_hits=2, cache_device='cpu', metric_stride=8`
- 帧数公式：`max(5, round(a * 24)) + (5 - (max(5, round(a * 24)) % 17)) % 17`（5 s → 124 帧，24 fps，对齐 17 倍数）
- 分辨率：`ResolutionSelector` 16:9 scale 0.7 / 1.0；Ref2VA 默认 1344×768 / 124 帧
- 输出：`CreateVideo` 或 `VHS_VideoCombine` 合成 MP4 + 同步 AAC 立体声

---

## 六、复刻方案与 3090/4090 双卡适配

### 6.1 方案选择（唯一交付主干）

**方案 A 终版（应用层 1:1 + 双卡适配层）**：在已有 Ubuntu 22.04 + CUDA 13.2 + PyTorch 2.13.0 + Python 3.12 上就地部署，不重装系统层；应用层完全对齐源镜像实测坐标。**前置门禁 V0 必须验证 `comfy_kitchen`/`comfy-aimdo` 在目标 PyTorch 2.13.0 下可运行**；若 ABI 不通过，切**方案 B**：独立 venv 安装 `torch==2.9.1+cu130 / torchvision==0.24.1+cu130 / torchaudio==2.9.1+cu130` 并配 CUDA 13.0 nvcc，与源镜像逐版本一致。

### 6.2 3090 的真实约束与必须增加的适配层

实测 `comfy_kitchen-0.2.42/backends/cuda/_C.abi3.so`（45.7 MB）：
- cubin：`sm_75, sm_80, sm_89, sm_90a, sm_100, sm_120`
- PTX：`sm_89, sm_100f, sm_120f`
- **无 sm_86 cubin，也无可用于 sm_86 的 PTX**。`registry` 门控仅检查 `capability >= (8,0)`，3090 `(8,6)` 会通过检查，但在调用 `_C.sol_attn` / int8 CUDA 内核时报错。

三层兜底（按优先级，均已在源码中确认存在）：
1. **启动期后端降级**：在 py312 环境初始化后检测 capability；若 `== (8,6)`，执行 `comfy_kitchen.disable_backend("cuda")` 或 `set_backend_priority(["triton","eager","cuda"])`，走 triton（min `(8,0)` 的 int8 算子）与 eager（纯 PyTorch `sol_attn` 参考实现，cos≈0.999，O(T²) 内存，4 GB score 上限）
2. **节点级 dense fallback**：`sol_attn_minimax_v2.py` 在内核失败时自动回退 dense attention 并计数 `dense_fallback`
3. **工作流旁路**：移除 `SolAttnMiniMax` 节点，使用 ComfyUI 已启用的 `xformers attention`

此外 `sageattention==2.2.0+sm89` 的 `_qattn_sm80.so`/`_qattn_sm89.so` 均只含 sm_89，3090 上不可启用 Sage 合成器节点；但默认 7 个工作流不依赖它。

### 6.3 显存与内存基线

- 源镜像在 4090 24G 上依赖 `comfy-aimdo` DynamicVRAM + RAM pressure cache 顺序加载 34 GB DiT 与 27/15.7 GB TE；系统内存 62 GiB
- 3090 同为 24 GB，可复用同一机制，但**建议内存 ≥64 GB**；不启用 CPU offload 之外的额外放大，先以 scale 0.7 / 5 s / 4 步验证
- 磁盘：仅 7 工作流必需集 **121.7 GB**，加上 conda 环境 11 GB + 实体 LoRA/放大器 16 GB + 缓存，**建议 NVMe ≥200 GB**；若要全档位软链（含 bf16 / pruned / ControlNet），另需约 360 GB

### 6.4 与源镜像的能力对照

| 能力 | 复刻方式 | 判定 |
|---|---|---|
| ComfyUI 内核 + 18 插件 | commit `d88d77de` + 上表 18 个精确 commit | 完全一致 |
| 7 个预置工作流 + `comfy.settings.json` | 直接复用 `assets/` 导出文件 | 完全一致 |
| 模型档位与软链结构 | 下载 10 个必需权重；可选下载完整共享库档位并建软链 | 完全一致 / 可选扩展 |
| 三服务 + 双启动模式 | supervisord（jupyterlab/filebrowser）+ `/start.d` + `/workspace/qi_dong.sh` & `guan_bi.sh` 机制，见 §11.4 | 等价（鉴权网关自建） |
| 加速栈 | comfy_kitchen sol_attn + BlockCache + Turbo/LightX2V LoRA + DynamicVRAM | 完全一致（3090 走 triton/eager/dense 兜底） |
| 双卡统一工作流 | 同一份工作流与权重目录，按 capability 自动选后端 | 超集（源镜像仅 sm_89） |

---

## 七、从 0 到 1 实施顺序与刷新后的验证方案

判定口径：**功能零妥协，只放宽 3090 耗时**；4090 用于性能与全速内核复核。

| 阶段 | 动作 | 通过标准（可量化） |
|---|---|---|
| **V0 底座门禁** | 确认 `torch.version.cuda` ∈ {13.0,13.2}、驱动 ≥580、capability (8,6)/(8,9)、内存 ≥64 GB、NVMe ≥200 GB；部署 py312 + `assets/pip-freeze.txt` 依赖、ComfyUI `d88d77de`、18 插件 | `comfy_kitchen`、`comfy-aimdo`、`xformers` 在目标 torch 下可 import 且能执行最小算子；**启动日志须出现 `DynamicVRAM support detected and enabled` 与 `Using RAM pressure cache`**（24G 卡装载 34.04 GB DiT 的硬前提）；若失败转方案 B |
| **V1 服务与节点** | 配置 supervisord + `/start.d` + 手动脚本；导入 `assets/workflows/`、`assets/input/` 与 `comfy.settings.json`；8188/8888/8889 与 `input`/`output` 契约 | `/object_info` 节点数 ≈2519；18 插件零报错；三服务与文件双向正常；7 个工作流打开后 `LoadImage` 零红框 |
| **V2 模型与全工作流（3090 主验）** | 下载 10 个必需权重（121.7 GB）建模型目录；在 3090 上依次跑通 7 个工作流（对照 §8.2 逐条清单，含 `H3多参` 的 2 个 `LoadAudio` 按需上传） | 每条产出 24 fps、含 AAC 立体声 MP4（基准 `736×1280 / 5.167 s / h264 + aac 2ch`）；`SolAttnMiniMax` 降级路径工作；记录峰值显存与耗时 |
| **V3 双卡内核适配** | 3090 验证 `disable_backend("cuda")` 后 triton/eager/dense fallback；4090 验证 cuda backend 全速 sol_attn | 两卡同一工作流零改动均可出片；4090 无降级计数 |
| **V4 一致性复核** | 同 seed、相同提示词与分辨率，两卡各跑一次（禁用稀疏注意力统一 dense） | 画面规格与内容一致、无伪影；耗时差异属允许 |
| **V5 交付判定** | 按 §6.4 能力对照逐项签字 | 全部「完全一致/等价/超集」项通过 |

**关键避坑清单**：
1. 不要把 `pruned_int8_convrot`（20.97 GB）直接套进 7 个工作流——工作流写死 34.04 GB 的 `fl2va_int8_convrot`；降档需同步改工作流。
2. `int8_convrot` 依赖 `comfy_kitchen` 的 `dequantize_int8_convrot_weight` / `int8_linear` 算子；`comfy_kitchen` 不可省略；但 `SolAttnMiniMax` 可降级。
3. 视频 VAE 必须是 **fp16 (5.21 GB)**，不能用 int8 版替代而不改工作流。
4. 3090 上严禁启用 `sageattention==2.2.0+sm89` 与 Sage 合成器节点。
5. 源镜像 `/model` 与 `/entrypoint.sh` 属平台侧，复刻时不要照搬路径；模型目录改为自建绝对路径。

---

## 八、登录前端后的工作流满足度与系统方案覆盖核验

> 核验对象：`http://117.50.48.69:8188/` 实际登录后的 7 个作者预置工作流。核验手段：`/object_info`（2519 注册节点）、`models/` 全量软链与目标文件大小、`input/` 素材清单、`/queue` 实时 API prompt、`output/H3/` 成片 `ffprobe`，以及逐工作流节点/连线/枚举/模型/输入素材的脚本化全量校验。

### 8.1 总体结论

**7/7 工作流全部满足，系统方案对每条工作流所依赖的组件均有设计覆盖。** 核验期间实例上正有 1 个由 `H3图生_lora加速_Larryvrh.json` 前端提交、后端执行的真实任务（23 API 节点 / 21 种节点类型，与该工作流去掉 3 个 `Note` 后 100% 一致），`output/H3/` 已有 `easy-_00003-audio.mp4` 成片（`736×1280`、`24 fps`、`h264 + aac 2ch`、`5.167 s`、4.36 MB）——构成「前端可打开 → 参数可提交 → 后端可执行 → 音画可落盘」的完整闭环证据。

校验口径中两类"缺失"属正常，不应误判为功能缺口：
- `Note` / `MarkdownNote` 是 ComfyUI 前端注释节点，不在 `/object_info` 注册、不参与 API 执行（7 个工作流共 21 个）；
- `H3多参_lora加速_Larryvrh.json` 的 2 个 `LoadAudio` 节点 `widgets_values=[null, null]`，为运行期按需上传音频，非绑定文件缺失。

### 8.2 逐工作流满足度矩阵

| 工作流 | 节点/连线 | 必需模型（全部存在） | 示例素材 | SolAttn / 加速链路 | 输出节点 | 判定 |
|---|---:|---|---|---|---:|---|
| `H3文生_lora加速_Larryvrh.json` | 23 / 24 | fl2va_int8_convrot + TE int8_convrot + 音视频 VAE + turbo 4步 LoRA | 无（纯文生） | 无 SolAttn；TurboLoRA + TurboSampler + 4步 | 3 | ✅ |
| `H3图生_lora加速_Larryvrh.json` | 26 / 27 | fl2va_int8_convrot + TE nvfp4_awq + 音视频 VAE + turbo 4步 LoRA | `古装白衣服.png` | 无 SolAttn；TurboLoRA + TurboSampler + 8步 | 3 | ✅ **实测执行中** |
| `H3多参_lora加速_Larryvrh.json` | 28 / 30 | ref2va_int8_convrot + TE nvfp4_awq + 音视频 VAE | `对打首帧.png`、`对打尾帧.png`（音频按需上传） | `SolAttnMiniMax` + ReferenceToVideo + TurboSampler | 3 | ✅ |
| `H3_Easy_仿即梦SD2.0提示词输入 .json` | 19 / 20 | fl2va + ref2va + TE nvfp4_awq + 音视频 VAE + 8step LoRA | `人物捧花素材.jpg` | `SolAttnMiniMax` + EasyLoader + 8step Turbo | 3 | ✅ **已有成片** |
| `H3_文+图生视频_真实电影感lora_工作流.json` | 47 / 53 | fl2va_int8_convrot + TE int8_convrot + 音视频 VAE + 8step LoRA + 电影感 LoRA | `白衣武侠女剑.png` | `SolAttnMiniMax` + `BlockCacheT8` + 双分支 | 6 | ✅ |
| `T8-H3加速lora-双时钟采样4步工作流.json` | 27 / 28 | fl2va_int8_convrot + TE int8_convrot + 音视频 VAE + turbo 4步 LoRA | `丝手帕.png` | `SolAttnMiniMax` + DualClockSamplerT8 + AVDecodeT8 | 2 | ✅ |
| `T8-双时钟l_lightx2v加速-图片比例自适应.json` | 25 / 27 | fl2va_int8_convrot + TE nvfp4_awq + 音视频 VAE + lightx2v 4step T8-convert LoRA | `开始起飞.png` | `SolAttnMiniMax` + DualClockSamplerT8 + 比例自适应 | 1 | ✅ |

静态校验四项全零：`missing_types`（排除注释节点）= 0、`missing_models` = 0、`bad_links` = 0、`bad_inputs`（非法枚举）= 0；所有模型软链目标可读、所有 `LoadImage` 素材存在。

### 8.3 系统方案覆盖矩阵（逐组件核对设计考虑）

| 系统组件 / 机制 | 作用与用途 | 覆盖工作流 | 方案条款 | 设计是否已考虑 |
|---|---|---|---|---|
| ComfyUI `d88d77de` + frontend `1.61.13` + templates `0.11.126` | 节点图反序列化、队列调度、前端渲染 | 7/7 | §2.1、§6.4 | ✅ 按 commit 而非 tag 克隆 |
| 18 个 custom_nodes 精确 commit | 提供 `MiniMaxH3*`、`SolAttnMiniMax`、`BlockCacheT8`、`VHS_VideoCombine`、`easy cleanGpuUsed` 等全部节点 | 7/7 | §3 | ✅ 逐个 commit 钉死 |
| `comfy-kitchen==0.2.42` | `int8_convrot` 反量化与 `sol_attn` CUDA 内核，34.04 GB DiT 加载必需 | 7/7 | §6.2、§7 避坑 2 | ✅ 不可省略；3090 走 triton/eager 兜底 |
| `comfy-aimdo==0.6.0` DynamicVRAM + RAM pressure cache | 顺序加载与权重按需 staging，使 **24G 卡可装载 34.04 GB DiT**（日志 `32427MB Staged`、`Force pre-loaded 210 weights`） | 7/7 | §6.3、§7 V0 | ✅ 已升级为 V0 强制门禁 |
| `xformers==0.0.33.post2`（默认 attention） | 启动默认后端；无 `SolAttnMiniMax` 的两条工作流及 3090 三级兜底的终点 | 7/7（主力 2/7、兜底 5/7） | §2.1、§6.2 | ✅ 保留默认启动参数，不加 `--use-sage-attention` |
| `SolAttnMiniMax` 稀疏注意力 | `tau=1.3, start=0.2, end=0.9, min_tokens=12288` 稀疏路由降低单步耗时 | 5/7 | §5、§6.2 | ✅ 三层降级：后端切换 → dense fallback → 节点旁路 |
| `MiniMaxH3BlockCacheT8` | 跨步复用不变块，`cache_device='cpu'` | 1/7（真实电影感） | §5 | ✅ 随 T8 插件与 18 插件清单覆盖 |
| 审核后的 Turbo / LightX2V / 电影感 LoRA 家族 | 4/8 步少步采样与风格控制 | 7/7 | §4、§5、§7 避坑 1/3 | ✅ 4 个 LoRA 全部列入权威必需集，pruned 权重不可混用 |
| 视频 VAE `fp16`（5.21 GB）+ 音频 VAE `fp32`（0.61 GB）+ `CreateVideo` / `VHS_VideoCombine` / `SaveVideo` | 音视频同步解码与 MP4/AAC 合成 | 7/7 | §4、§5、§7 避坑 3 | ✅ fp16 版 VAE 写死，不以 int8 替代 |
| 10 个权威权重 + 7 个示例输入素材 | 工作流零改动打开即可运行 | 7/7 | §4、§8.4 | ✅ 已导出 `assets/workflows/` 与 `assets/input/` |
| 8188 / 8888 / 8889 + AutoStart/手动双模式 + `input`/`output` 契约 | 推理、文件进出、运维重启 | 7/7 | §2.2、§6.4 | ✅ 平台侧鉴权由自建网关替代 |
| 3090 / 4090 双卡适配层 | 同一份工作流与权重目录，按 capability 自动选后端与显存档位 | 7/7 | §6.2、§6.3、§7 V2~V4 | ✅ 4090 全速 cuda，3090 三级降级，功能不裁剪 |
| `pip-freeze.txt`（394 包）+ `comfy.settings.json` | Python 依赖快照与前端 UI 状态 | 7/7 | §2、§7 V0/V1 | ✅ 已导出；`settings` 仅 5 个 UI 项，无隐藏系统开关 |

### 8.4 本次核验新发现并已补齐的 4 项

1. **示例输入素材此前未纳入交付资产**：7 个工作流的 `LoadImage` 共引用 7 个素材文件，已从源镜像 `input/` 导出至 `assets/input/`（约 7.2 MB），复刻后直接放入 `ComfyUI/input/` 即可零改动打开全部工作流。
2. **DynamicVRAM 实证升级为硬门禁**：日志明确 `Model MiniMaxH3 prepared for dynamic VRAM loading. 32427MB Staged. 0 patches attached. Force pre-loaded 210 weights: 1142 KB`。这是 24G 卡承载 34.04 GB DiT 的真正原因，已写入 V0 启动日志检查项，避免复刻后因缺失 `comfy-aimdo` 而 OOM。
3. **量化耗时与成片规格基线**：源实例 4090 上 `736×1280 / 124 帧 / 8 步 / Turbo 4步 LoRA` 实测每步约 **82 s**、整条约 **11 min**（`x.shape=(1,1,5500224)`）；已有成片 `easy-_00003-audio.mp4` 为 `736×1280 / 24 fps / 5.167 s / h264 + aac 2ch / 4.36 MB`。可作为 3090「全流程可跑通、耗时约 2~4 倍」的验收参照。
4. **验收口径纠偏**：`Note`/`MarkdownNote` 不注册、`LoadAudio` 默认空值属正常，已明确写入 §8.1，避免 V1/V2 误判为安装失败。

### 8.5 核验边界说明

为避免干扰实例上正在运行的 1 个执行任务与 2 个排队任务，本次未抢占 GPU 逐个提交其余 6 个工作流；采用的是「7/7 全量静态校验 + 1 条真实前端提交闭环 + 1 条已落盘成片规格」三重证据。其余 6 条工作流的端到端出片验收，按 §七 V2 在复刻环境（3090 主验、4090 复核）逐条执行并记录耗时与峰值显存。

---

## 九、7 个工作流深度解析：内容、差异、实现方案与节点作用

> 数据来源：逐一解析 `assets/workflows/*.json` 的 `nodes`（195 个）、`links`（209 条）、`groups`（27 组）与 `widgets_values`，共 40 种节点类型（含 2 种注释节点）。下文先给总览与差异，再给全类型节点作用词典，最后逐工作流给出节点级实现链路。

### 9.1 7 个工作流分别做什么

| # | 工作流 | 任务类型 | 输入 | 输出 | 定位与典型场景 |
|---|---|---|---|---|---|
| 1 | `H3文生_lora加速_Larryvrh` | **纯文生音视频** | 长分镜提示词（无图） | 24 fps 含 AAC 立体声 MP4 | 从分镜脚本直接生成带配音/音效的短片；起步最快、零素材 |
| 2 | `H3图生_lora加速_Larryvrh` | **单图生音视频（尺寸自适应）** | `古装白衣服.png` + 提示词 | 同上 | 给一张首帧图，按图片比例自动定分辨率出片；**源镜像实测执行中** |
| 3 | `H3多参_lora加速_Larryvrh` | **多模态参考生音视频** | 首帧/尾帧 2 图（`对打首帧/尾帧.png`）+ 可选 3 音频/3 视频/9 图 + 提示词 | 同上 | 首尾帧锁定、角色/场景/动作连续性，武侠打戏等剧情向镜头；唯一使用 `ref2va` 的工作流 |
| 4 | `H3_Easy_仿即梦SD2.0提示词输入 ` | **一站式简易图/文生视频** | `人物捧花素材.jpg` + 即梦 SD2.0 风格分镜文本 | `VHS_VideoCombine` 输出 `H3/easy-*.mp4` | 把即梦风格分镜提示词直接贴进单个节点；bundle 化加载，最易上手；**已有成片** |
| 5 | `H3_文+图生视频_真实电影感lora_工作流` | **电影质感风格化（双分支）** | 提示词 + 图片（启用分支当前未接首帧，bypass 分支接 `白衣武侠女剑.png`） | `VHS_VideoCombine` 输出 H3-I2VA 系列 | 双 LoRA 串联 + BlockCache 做胶片/写实电影质感；内置 15 s 与 5 s 两套可切换分支 |
| 6 | `T8-H3加速lora-双时钟采样4步工作流` | **T8 双时钟 8 步加速** | `丝手帕.png` + `CR Prompt Text` | `VHS_VideoCombine` 输出 `H3/turbo版` | 视频/音频独立时钟调度，8 步稳定档，兼顾画质与速度 |
| 7 | `T8-双时钟l_lightx2v加速-图片比例自适应` | **T8 双时钟 + LightX2V 4 步极速** | `开始起飞.png` + `CR Prompt Text` | `VHS_VideoCombine` 输出 `T8-light2v-4步-10秒` | 仅 4 步出 10 秒长镜，图片比例自适应；速度优先档 |

**共同点**：全部基于 MiniMax-H3 全模态 DiT，原生生成**同步立体声音频**（无后期配音）；全部 24 fps；全部使用 `minimax_h3_video_vae_fp16` + `minimax_h3_audio_vae_fp32`；全部走 ComfyUI 节点图拓扑顺序执行，无外部 Python 脚本。

### 9.2 7 个工作流差异对比矩阵

| 维度 | 1 文生 | 2 图生 | 3 多参 | 4 Easy | 5 真实电影感 | 6 T8 双时钟 8步 | 7 T8 LightX2V 4步 |
|---|---|---|---|---|---|---|---|
| DiT | fl2va_int8_convrot | fl2va_int8_convrot | **ref2va_int8_convrot** | **fl2va + ref2va** | fl2va_int8_convrot | fl2va_int8_convrot | fl2va_int8_convrot |
| 文本编码器 | **int8_convrot** 27.14G | nvfp4_awq 15.69G | nvfp4_awq 15.69G | nvfp4_awq 15.69G | **int8_convrot** 27.14G | **int8_convrot** 27.14G | nvfp4_awq 15.69G |
| 条件节点 | `MiniMaxH3ImageToVideo` | `MiniMaxH3ImageToVideo` | `MiniMaxH3ReferenceToVideo` | `MiniMaxH3Easy` + `EasyOutput` | `MiniMaxH3ImageToVideo` | `MiniMaxH3AudioConditioningT8` | `MiniMaxH3AudioConditioningT8` |
| 提示词入口 | 节点内长文本 | 节点内长文本 | `PrimitiveStringMultiline` | `MiniMaxH3Easy` 内即梦分镜 | 节点内长文本 | `CR Prompt Text` | `CR Prompt Text` |
| LoRA | `TurboLoRA` 4步 0.78G | `TurboLoRA` 4步 0.78G | **无 LoRA** | `LoraLoaderBypass` 8step 1.96G | **电影感 0.7 + 8step 1.0 串联** | `LoraLoaderBypass` 4步 0.78G | `LoraLoaderModelOnly` LightX2V 4step 1.96G |
| 稀疏注意力 | ❌ 无 | ❌ 无 | ✅ `SolAttnMiniMax` | ✅ `SolAttnMiniMax` | ✅ `SolAttnMiniMax`（双分支各 1） | ✅ `SolAttnMiniMax`（1 主 + 1 孤立） | ✅ `SolAttnMiniMax` |
| 采样器 | `MiniMaxH3TurboSampler` | `MiniMaxH3TurboSampler` | `MiniMaxH3TurboSampler` | `KSamplerSelect(euler)` | `KSamplerSelect(euler)` | `MiniMaxH3DualClockSamplerT8` | `MiniMaxH3DualClockSamplerT8` |
| 调度/步数 | `beta 6` | `simple 8` | `simple 12` | `simple 8` | `beta 10`（双分支） | 8 步 / shift_v 12 / shift_a 3 / dual_clock_euler / native_flow | 4 步 / shift_v 12 / shift_a 3 |
| 分辨率 | 16:9 × 0.7 → 1152×640 | 按图缩放 0.75 MP | 16:9 × 1.0（默认 1344×768） | Easy 节点内设定 | 16:9 × 0.7 → 1056×608（启用）/ 1152×640（bypass） | 按图缩放 0.7 MP | 按图缩放 0.8 MP |
| 时长/帧数 | 5 s → 124 帧 | 5 s → 124 帧 | 15 s → 公式动态计算 | 由 Easy 分镜决定 | 15 s（启用）/ 5 s（bypass） | 5 s → 124 帧 | 10 s → 公式动态计算 |
| 输出封装 | `CreateVideo`→`SaveVideo` | `CreateVideo`→`SaveVideo` | `CreateVideo`→`SaveVideo` | `VHS_VideoCombine` | `VHS_VideoCombine` ×2 | `VHS_VideoCombine` | `VHS_VideoCombine` |
| 3090 降级需求 | 无 SolAttn，直接可跑 | 无 SolAttn，直接可跑 | SolAttn 兜底 | SolAttn 兜底 | SolAttn 兜底 | SolAttn 兜底 | SolAttn 兜底 |

> 帧数公式（7 个工作流共用）：`max(5, round(秒数 × 24)) + (5 - (max(5, round(秒数 × 24)) % 17)) % 17`，即 24 fps 且对齐 17 的倍数以匹配 H3 的时序插值块。

### 9.3 节点类型作用词典（40 种，按执行阶段分组）

**A. 输入、提示词与尺寸控制（9 种）**

| 节点 | 作用 | 关键参数与说明 |
|---|---|---|
| `LoadImage` | 从 `input/` 读取首帧/参考图 | 7 个工作流各 1~2 个；被引用 7 个素材已在 `assets/input/` |
| `LoadAudio` | 从 `input/` 读取参考音视频音轨 | 仅工作流 3，默认 `[null,null]` 且 `mode=4` 禁用，运行期按需上传 |
| `CR Prompt Text` | 多行提示词输入（Comfyroll 插件） | 工作流 6/7 的提示词框 |
| `PrimitiveStringMultiline` | ComfyUI 原生多行字符串 | 工作流 3 的提示词框；另有 1 个空备用节点 |
| `PrimitiveFloat` | 定义视频秒数 | 5 / 10 / 15 s，输出送帧数公式 |
| `ComfyMathExpression` | 计算对齐 17 倍数的帧数 | 表达式见 §9.2 末尾，输入 `a` 接 `PrimitiveFloat` |
| `ResolutionSelector` | 按宽高比 + 百万像素选 32 的倍数尺寸 | 输出宽/高两路；16:9 scale 0.7 → 1152×640 |
| `ImageScaleToTotalPixels` | 将参考图缩放到目标像素量 | 0.75 / 0.7 / 0.8 MP，配合 `GetImageSize` 实现图片比例自适应 |
| `GetImageSize` | 读取缩放后图像宽高 | 送条件节点 `width/height`，保证输出与参考图同比例 |

**B. 模型加载与条件构建（8 种）**

| 节点 | 作用 | 关键参数与说明 |
|---|---|---|
| `UNETLoader` | 加载 H3 DiT 主权重 | `fl2va` / `ref2va` 的 `int8_convrot`（34.04 GB），由 `comfy-aimdo` DynamicVRAM 顺序装载 |
| `CLIPLoader` | 加载 Qwen3-VL-32B 文本编码器 | `type="minimax"`；int8_convrot 27.14G 或 nvfp4_awq 15.69G |
| `VAELoader` | 加载视频/音频 VAE | 每个工作流各 2 个：`video_vae_fp16`（5.21G）+ `audio_vae_fp32`（0.61G） |
| `MiniMaxH3ImageToVideo` | 构建 FL2VA 文/图生视频条件 | 接收 clip、vae、prompt、width/height/length、可选 first_frame/last_frame，输出 `conditioning` 与 `latent` |
| `MiniMaxH3ReferenceToVideo` | 构建 Ref2VA 多模态参考条件 | 支持 `ref_images` / `ref_videos` / `ref_video_audios` / `ref_audios` 动态多槽，以及 `ref_image_size`（`match`/`max`）、`length`；本工作流实接 2 图 + 2 个禁用音频 |
| `MiniMaxH3AudioConditioningT8` | T8 统一音视频条件构建 | 含 `task_type`、`audio_mode`、`audio_denoise_strength`、`strict_prompt_tags`、`reference_video_policy`、`drive_audio`、`first_frame` 等 |
| `MiniMaxH3EasyLoader` | 一次性打包加载 5 个模型 | 输出 `h3_bundle`，仅工作流 4 使用 |
| `MiniMaxH3Easy` | 即梦风格分镜解析与 Easy 条件封装 | 输出 `model` 与 `h3_context`；注释提示"隐藏图片即文生图" |

**C. 加速与 LoRA 注入（7 种）**

| 节点 | 作用 | 关键参数与说明 |
|---|---|---|
| `SolAttnMiniMax` | 稀疏注意力（T8 插件，调 `comfy_kitchen.sol_attn`） | 7 个工作流共 7 个实例；固化 `tau=1.3, start=0.2, end=0.9, min_tokens=12288, sink_conditioning='exact_kv_and_rows', morton=False, morton_curve='2d_frame', centroid_tail=True, routed_cap_percent=0, reuse_qkv_memory=False, dense_blocks=False`。参数含义：`tau` 越高越稀疏（1.0≈16%、1.5≈7%、2.0≈2.7% 块保持精算）；`start_percent=0.2` 前段走 dense；`min_tokens=12288` 短序列保持 dense；`sink_conditioning` 精算文本/音频/参考行；`centroid_tail` 每 64-token 块按质心算一次约提速 1.4×；工作流 6 的节点 45 为孤立备用 |
| `MiniMaxH3TurboLoRA` | Turbo 专用 LoRA 注入（含 BypassForwardHook） | 工作流 1/2：`turbo_4步加速_comfyui`，strength=1.0，low_vram=false；日志显示 259 backbone modules、0 injections |
| `MiniMaxH3TurboSampler` | 与 Turbo LoRA 配套的单调度采样器 | `native ModelSamplingAV -> single-schedule Euler`，供 `SamplerCustomAdvanced` 作 sampler |
| `MiniMaxH3BlockCacheT8` | 跨步复用不变块，降低单步耗时 | `residual_diff_threshold=0.14, start=0.15, end=0.9, max_consecutive_hits=2, cache_device='cpu', metric_stride=8`；仅工作流 5 启用 |
| `MiniMaxH3DualClockSamplerT8` | 视频/音频双时钟独立调度采样器 | 同时输出 `model`（给 BasicGuider）、`sampler` 与 `sigmas`（给 SamplerCustomAdvanced）；`shift_video=12, shift_audio=3` |
| `LoraLoaderModelOnly` | 通用 LoRA 注入 | 电影感 LoRA（0.7）、LightX2V T8-convert 4step（1.0）、8step Turbo（1.0） |
| `LoraLoaderBypassModelOnly` | 带旁路钩子的 LoRA 注入 | 适配 SolAttn/T8 链路，工作流 4/6 使用 |

**D. 采样核心（6 种）**

| 节点 | 作用 | 关键参数与说明 |
|---|---|---|
| `RandomNoise` | 生成初始高斯噪声 | `noise_seed` + `randomize`/`fixed` |
| `BasicGuider` | 把条件张量按 CFG 引导模型 | 接收上链路的 `model` 与条件节点输出的 `conditioning` |
| `BasicScheduler` | 生成 sigma 噪声调度序列 | `beta 6` / `simple 8` / `simple 12` / `beta 10` |
| `KSamplerSelect` | 选择标准采样器 | `euler`，用于工作流 4/5 |
| `SamplerCustomAdvanced` | ComfyUI 通用采样执行器 | 汇合 noise / guider / sampler / sigmas / latent_image，输出视频与音频两路 latent |
| `MiniMaxH3EasyOutput` | 从 `h3_context` 解包 4 路输出 | conditioning、latent、video VAE、audio VAE，仅工作流 4 使用 |

**E. 解码、合成与显存辅助（8 种）**

| 节点 | 作用 | 关键参数与说明 |
|---|---|---|
| `VAEDecode` | 视频 latent → 帧序列 | 用 `video_vae_fp16` |
| `VAEDecodeAudio` | 音频 latent → 立体声波形 | 用 `audio_vae_fp32` |
| `MiniMaxH3AVDecodeT8` | T8 一体化音视频同步解码 | 单节点同时出 `images` 与 `audio`，供 VHS 合成 |
| `CreateVideo` | 将帧+音频封装为视频对象 | `fps=24, bit_depth=8, sRGB, codec=auto` |
| `SaveVideo` | 落盘 MP4 到 `output/` | 工作流 1/2/3 使用，前缀 `video/MiniMax_H3` 等 |
| `VHS_VideoCombine` | VideoHelperSuite 合成并落盘 | `video/h264-mp4, yuv420p, crf=19, frame_rate=24, save_metadata=true`，工作流 4/5/6/7 使用 |
| `easy cleanGpuUsed` | 采样后主动清理显存 | ComfyUI-Easy-Use 节点，接在采样器输出与 VAE 解码之间，降低 24G 卡峰值 |
| `easy showAnything` | 前端显示尺寸/调试值 | 仅工作流 5 用于显示 ResolutionSelector 计算的宽高 |

**F. 注释（2 种，不注册、不执行）**：`Note`（12 个）、`MarkdownNote`（11 个）；含尺寸对照表、模型下载链接、H3 官方说明与使用提示。

---

### 9.4 逐工作流节点级实现方案

#### 9.4.1 `H3文生_lora加速_Larryvrh.json`（23 节点，纯文生基线）

**链路**：`ResolutionSelector(16:9,0.7) + PrimitiveFloat(5) → ComfyMathExpression(124帧)` → `CLIPLoader(int8_convrot) + VAELoader(video/audio) → MiniMaxH3ImageToVideo(prompt, first/last_frame 未连)` → `UNETLoader(fl2va_int8_convrot) → MiniMaxH3TurboLoRA(4步,1.0)` → `BasicGuider / BasicScheduler(beta,6)` + `RandomNoise` + `MiniMaxH3TurboSampler` → `SamplerCustomAdvanced` → 2×`easy cleanGpuUsed` → `VAEDecode` + `VAEDecodeAudio` → `CreateVideo(24fps)` → `SaveVideo`。

| 节点 ID | 类型 | 本工作流职责与参数 |
|---|---|---|
| 115, 132, 133 | ResolutionSelector / ComfyMathExpression / PrimitiveFloat | 1152×640、5 s → 124 帧 |
| 119, 120 | VAELoader ×2 | 视频 fp16 + 音频 fp32 |
| 128, 127 | CLIPLoader / UNETLoader | TE int8_convrot 27.14G + fl2va 34.04G |
| 131 | MiniMaxH3ImageToVideo | 承载分镜长提示词，双 frame 输入留空即纯文生 |
| 136, 135 | MiniMaxH3TurboLoRA / MiniMaxH3TurboSampler | 4步 Turbo LoRA + 原生单调度采样器 |
| 124, 126, 129 | BasicScheduler(beta 6) / BasicGuider / RandomNoise | 6 步 beta 调度与条件引导 |
| 125 | SamplerCustomAdvanced | 输出视频/音频两路 latent |
| 137, 138 | easy cleanGpuUsed ×2 | 采样后立即释放显存 |
| 122, 121, 130, 92 | VAEDecode / VAEDecodeAudio / CreateVideo / SaveVideo | 24 fps 封装落盘 `video/MiniMax_H3` |
| 116,117,118 | MarkdownNote ×3 | 官方说明、模型链接、尺寸对照表 |

**实现要点**：最简链路，不依赖 `SolAttnMiniMax`，是 3090 上 first-run 冒烟首选；需 27.14G TE，若显存紧张可改用工作流 2 的 15.69G nvfp4_awq TE。

#### 9.4.2 `H3图生_lora加速_Larryvrh.json`（26 节点，单图自适应）

**链路**：`LoadImage(古装白衣服.png) → ImageScaleToTotalPixels(0.75 MP) → GetImageSize` 定宽高；同图直连 `MiniMaxH3ImageToVideo.first_frame`；其余与工作流 1 相同，但 TE 换 `nvfp4_awq`、调度换 `simple 8`。

| 节点 ID | 类型 | 本工作流职责与参数 |
|---|---|---|
| 114 | LoadImage | `古装白衣服.png`，同时送 119 与 133:first_frame |
| 119, 120 | ImageScaleToTotalPixels / GetImageSize | 0.75 MP、nearest-exact、32 倍数；输出宽/高到 133 |
| 115, 134, 135 | ResolutionSelector / ComfyMathExpression / PrimitiveFloat | 尺寸选择器留作备用；5 s → 124 帧 |
| 130, 129, 121, 122 | CLIPLoader / UNETLoader / VAELoader ×2 | nvfp4_awq TE + fl2va 34.04G + 双 VAE |
| 133 | MiniMaxH3ImageToVideo | 首帧锁定 + 古风 MV 长提示词 |
| 143, 141 | MiniMaxH3TurboLoRA / MiniMaxH3TurboSampler | 4步 Turbo LoRA（bypass 模式） |
| 126, 128, 131, 127 | BasicScheduler(simple 8) / BasicGuider / RandomNoise / SamplerCustomAdvanced | 8 步采样 |
| 139, 140, 124, 123, 132, 92 | cleanGpuUsed ×2 / VAEDecode / VAEDecodeAudio / CreateVideo / SaveVideo | 24 fps 含音轨落盘 |
| 116,117,118 | MarkdownNote ×3 | 说明与尺寸表 |

**实现要点**：与工作流 1 构成「文生 / 图生」最小对照对，仅 3 处差异（首帧输入、TE 档位、调度器）；实测正跑的就是此工作流（736×1280 / 8 步 / ~82 s 每步）。

#### 9.4.3 `H3多参_lora加速_Larryvrh.json`（28 节点，多模态参考）

**链路**：`LoadImage(首帧/尾帧) + LoadAudio×2(禁用可选) + PrimitiveStringMultiline(prompt) + ResolutionSelector + ComfyMathExpression(15s)` → `MiniMaxH3ReferenceToVideo`；`UNETLoader(ref2va_int8_convrot) → SolAttnMiniMax` → `BasicGuider / BasicScheduler(simple 12)` + `MiniMaxH3TurboSampler` → `SamplerCustomAdvanced` → VAE 解码 → `CreateVideo → SaveVideo`。

| 节点 ID | 类型 | 本工作流职责与参数 |
|---|---|---|
| 115, 131, 132 | ResolutionSelector / ComfyMathExpression / PrimitiveFloat | 16:9 × 1.0、15 s 动态帧数 |
| 137, 139 | LoadImage ×2 | 对打首帧/尾帧 → `ref_images.ref_image_0/1` |
| 145, 146 | LoadAudio ×2 | `mode=4` 禁用、`[null,null]`，按需启用可喂 `ref_video_audios` |
| 138, 141 | PrimitiveStringMultiline ×2 | 15 s 首尾帧绑定剧情提示词；141 为空白备用 |
| 128, 127, 119, 120 | CLIPLoader / UNETLoader / VAELoader ×2 | nvfp4_awq TE + **ref2va 34.04G** + 双 VAE |
| 136 | MiniMaxH3ReferenceToVideo | 多模态参考核心；`ref_image_size="match"`（参考图缩放到生成像素面积），`1344/768/124` 为被连线覆盖的默认宽高/帧数，实际由 115 与 131 提供 |
| 150 | SolAttnMiniMax | 直接接 UNETLoader，**本工作流不叠加 LoRA** |
| 124, 126, 129, 148, 125 | BasicScheduler(simple 12) / BasicGuider / RandomNoise / TurboSampler / SamplerCustomAdvanced | 12 步采样 |
| 143, 144, 122, 121, 130, 149 | cleanGpuUsed ×2 / VAEDecode / VAEDecodeAudio / CreateVideo / SaveVideo | 24 fps 落盘 `打-0.4-10步` |
| 116, 140 | MarkdownNote ×2 | 说明与尺寸表 |

**实现要点**：唯一需要下载 `ref2va_int8_convrot`（34.04 GB）的工作流；`SolAttnMiniMax` 为必选链路节点，3090 上须走 §6.2 三层降级；音频参考默认关闭，开启前需在 `input/` 放音频文件并解除 `mode=4`。

#### 9.4.4 `H3_Easy_仿即梦SD2.0提示词输入 .json`（19 节点，一站式简易）

**链路**：`MiniMaxH3EasyLoader(fl2va+ref2va+TE+双VAE) → MiniMaxH3Easy(分镜文本 + LoadImage 人物捧花素材.jpg) → MiniMaxH3EasyOutput(4路解包)`；模型侧 `MiniMaxH3Easy.model → SolAttnMiniMax → LoraLoaderBypassModelOnly(8step Turbo)`；采样侧 `BasicScheduler(simple 8) + RandomNoise + KSamplerSelect(euler) → SamplerCustomAdvanced`；解码侧 `VAEDecode + VAEDecodeAudio → VHS_VideoCombine`。

| 节点 ID | 类型 | 本工作流职责与参数 |
|---|---|---|
| 1 | MiniMaxH3EasyLoader | 一次加载 fl2va + ref2va + nvfp4_awq TE + video fp16 + audio fp32 共 5 个权重 |
| 2 | MiniMaxH3Easy | 核心输入节点：内置即梦 SD2.0 风格 `<Picture 1>` 分镜提示词，模式 `reference` |
| 15 | LoadImage | `人物捧花素材.jpg`（作为 `<Picture 1>` 参考；隐藏图片即转文生） |
| 13 | MiniMaxH3EasyOutput | 解包出 conditioning / latent / video VAE / audio VAE 四路 |
| 25 | SolAttnMiniMax | 稀疏注意力，参数同 §9.3 固化值 |
| 20 | LoraLoaderBypassModelOnly | 8step Turbo LoRA（1.96 GB），strength=1.0 |
| 4, 5, 6, 7, 8 | BasicGuider / BasicScheduler(simple 8) / RandomNoise / KSamplerSelect(euler) / SamplerCustomAdvanced | 标准 8 步采样 |
| 26, 27 | easy cleanGpuUsed ×2 | 视频/音频 latent 分支分别清显存 |
| 9, 10, 24 | VAEDecode / VAEDecodeAudio / VHS_VideoCombine | 24 fps、`H3/easy-` 前缀、h264+aac |
| 29, 30, 31 | Note ×3 | 加速 LoRA 步数提示、Ctrl+B 隐藏图片转文生、分镜提示词模板 |

**实现要点**：唯一同时加载 fl2va 与 ref2va 的工作流（下载量最大），但把多模型封装在一个 Easy 节点里，最适合做「开箱即用」展示；已有实测成片 `easy-_00003-audio.mp4`；3090 上按 §6.2 降级 SolAttn 即可。

#### 9.4.5 `H3_文+图生视频_真实电影感lora_工作流.json`（47 节点，双分支 + 双 LoRA + BlockCache）

**链路**（当前启用组，mode=0）：`ResolutionSelector(16:9,0.7→1056×608) + PrimitiveFloat(15) → ComfyMathExpression` → `CLIPLoader(int8_convrot) + VAELoader×2 → MiniMaxH3ImageToVideo(纯提示词)`；`UNETLoader(fl2va) → LoraLoaderModelOnly(电影感 0.7) → LoraLoaderModelOnly(8step Turbo 1.0) → SolAttnMiniMax → MiniMaxH3BlockCacheT8(cpu)` → `BasicGuider + BasicScheduler(beta 10) + KSamplerSelect(euler) + RandomNoise → SamplerCustomAdvanced` → `VAEDecode + VAEDecodeAudio → VHS_VideoCombine`。另有完整一组 mode=4（bypass）分支：5 s / 1152×640 / 接 `白衣武侠女剑.png` 首帧 / 相同加速链，切换 mode 即可启用。

| 节点 ID | 类型 | 本工作流职责与参数 |
|---|---|---|
| 329, 332, 336, 335, 337 | ResolutionSelector / easy showAnything ×2 / ComfyMathExpression / PrimitiveFloat | 启用组：16:9 × 0.7 → 1056×608、15 s |
| 307, 311, 313, 312, 314 | 同组 bypass 备用 | 1152×640、5 s、尺寸展示 |
| 333, 334, 331, 330 | CLIPLoader / UNETLoader / VAELoader ×2 | TE int8_convrot + fl2va + 双 VAE（启用组） |
| 306, 308, 310, 309, 328 | 同组 bypass 备用 | 含 `LoadImage(白衣武侠女剑.png)` 首帧输入 |
| 338 | MiniMaxH3ImageToVideo | 启用组：复古胶片/暖金色调提示词，first/last_frame 未连 |
| 316 | MiniMaxH3ImageToVideo | bypass 组：武侠雨景提示词，first_frame 接 328 |
| 347, 353, 352, 339 | LoraLoaderModelOnly(电影感 0.7) → LoraLoaderModelOnly(8step 1.0) → SolAttnMiniMax → BlockCacheT8 | **唯一双 LoRA 串联 + CPU 跨步缓存**的加速链 |
| 324, 355, 354, 315 | 同组 bypass 备用 | 相同两级 LoRA + SolAttn + BlockCache |
| 341, 343, 342, 344, 346 | BasicGuider / BasicScheduler(beta 10) / KSamplerSelect(euler) / RandomNoise / SamplerCustomAdvanced | 启用组 10 步采样 |
| 318, 322, 320, 319, 323 | 同组 bypass 备用 | 相同采样结构 |
| 348, 349, 350 | VAEDecode / VAEDecodeAudio / VHS_VideoCombine | 启用组输出 `H3-I2VA-10步-15秒-小美人鱼-真实lora` |
| 325, 326, 327 | 同组 bypass 备用 | 输出 `H3-I2VA-10步15秒-白衣舞剑-无真实` |
| 351, 356 | MarkdownNote / Note | 尺寸对照表、比例调整提示 |

**实现要点**：节点最多（47）、依赖 `MiniMaxH3BlockCacheT8` 与 `Minimax H3真实电影质感V0.1.safetensors`；两组分支通过 `mode=4` 切换，复刻时保留原 mode 即可完全等价；3090 上 SolAttn 降级后 BlockCache 仍生效，功能不缺失。

#### 9.4.6 `T8-H3加速lora-双时钟采样4步工作流.json`（27 节点，T8 8 步稳定档）

**链路**：`LoadImage(丝手帕.png) → ImageScaleToTotalPixels(0.7 MP) → GetImageSize`；`CR Prompt Text → MiniMaxH3AudioConditioningT8(clip int8_convrot, video/audio VAE, width/height/length, ref_image_0)`；`UNETLoader(fl2va) → SolAttnMiniMax(47) → LoraLoaderBypassModelOnly(4步 Turbo 1.0) → MiniMaxH3DualClockSamplerT8(8 步, shift_v=12, shift_a=3, dual_clock_euler, native_flow)` → `BasicGuider + RandomNoise + SamplerCustomAdvanced` → `easy cleanGpuUsed → MiniMaxH3AVDecodeT8 → VHS_VideoCombine`。

| 节点 ID | 类型 | 本工作流职责与参数 |
|---|---|---|
| 13, 42, 43 | LoadImage / ImageScaleToTotalPixels / GetImageSize | `丝手帕.png` 缩至 0.7 MP，按图比例自适应 |
| 14, 15, 16 | PrimitiveFloat(5) / ComfyMathExpression / ResolutionSelector | 5 s → 124 帧；16 为备用尺寸选择器 |
| 39 | CR Prompt Text | 古风汉服分镜提示词 |
| 3, 1, 4, 5 | CLIPLoader / UNETLoader / VAELoader ×2 | TE int8_convrot + fl2va + 双 VAE |
| 6 | MiniMaxH3AudioConditioningT8 | 统一构建音视频条件，并接入 `ref_images.ref_image_0=13` |
| 47, 2 | SolAttnMiniMax / LoraLoaderBypassModelOnly | 稀疏注意力 + `turbo_4步加速_comfyui` 1.0 |
| 7 | MiniMaxH3DualClockSamplerT8 | 标题 `STABLE 4 video / 4 audio`，实际 `steps=8`、shift 12/3、dual_clock_euler / native_flow，一节点出 model/sampler/sigmas |
| 8, 9, 10 | BasicGuider / RandomNoise / SamplerCustomAdvanced | 执行双时钟采样 |
| 48, 11, 12 | easy cleanGpuUsed / MiniMaxH3AVDecodeT8 / VHS_VideoCombine | 一体化音视频解码 + `H3/turbo版` 落盘 |
| 45, 35~38, 40 | SolAttnMiniMax(孤立) / Note ×5 | 45 为未连线备用；注释含尺寸表、"SAGE 加速-KJ"旧标签（实为 SolAttn，无 KJNodes） |

**实现要点**：T8 体系的「稳定档」，用 `MiniMaxH3AVDecodeT8` 替代分离的 `VAEDecode + VAEDecodeAudio`；标题写"4步"但实际参数 8 步，复刻时以 `widgets_values` 为准；节点 45 孤立不影响执行，保留以对齐源图。

#### 9.4.7 `T8-双时钟l_lightx2v加速-图片比例自适应.json`（25 节点，T8 4 步极速档）

**链路**：`LoadImage(开始起飞.png) → ImageScaleToTotalPixels(0.8 MP) → GetImageSize`；`CR Prompt Text → MiniMaxH3AudioConditioningT8(widgets_values 含任务标签 'I2VA — 图生音视频（首帧）'、audio_mode='native'、audio_denoise_strength=1、strict_prompt_tags=true、ref_image_size='match'、reference_video_policy='official_2_to_15s'、drive_audio=true)`；`UNETLoader(fl2va) → SolAttnMiniMax(48) → LoraLoaderModelOnly(lightx2v 4step T8-convert 1.0) → MiniMaxH3DualClockSamplerT8(steps=4, shift_v=12, shift_a=3)` → `SamplerCustomAdvanced` → `MiniMaxH3AVDecodeT8 → VHS_VideoCombine`。

| 节点 ID | 类型 | 本工作流职责与参数 |
|---|---|---|
| 37, 45, 46 | LoadImage / ImageScaleToTotalPixels / GetImageSize | `开始起飞.png` → 0.8 MP → 宽高送条件节点，同时作 `first_frame` |
| 14, 15, 16 | PrimitiveFloat(10) / ComfyMathExpression / ResolutionSelector | 10 s 长镜动态帧数；16 为备用尺寸选择器 |
| 36 | CR Prompt Text | 10 s 台词口型同步提示词 |
| 3, 1, 4, 5 | CLIPLoader / UNETLoader / VAELoader ×2 | **nvfp4_awq TE 15.69G** + fl2va + 双 VAE |
| 6 | MiniMaxH3AudioConditioningT8 | 12 项显式参数（见上），`first_frame` 接 37 |
| 48, 49 | SolAttnMiniMax / LoraLoaderModelOnly | 稀疏注意力 + **LightX2V 4step T8-convert**（1.96 GB） |
| 7 | MiniMaxH3DualClockSamplerT8 | `steps=4`、shift 12/3，速度最快档 |
| 8, 9, 10 | BasicGuider / RandomNoise(fixed) / SamplerCustomAdvanced | 固定种子，结果可复现 |
| 11, 12 | MiniMaxH3AVDecodeT8 / VHS_VideoCombine | 一体化解码，输出 `T8-light2v-4步-10秒` |
| 35, 41~44 | MarkdownNote / Note ×4 | 尺寸表、模型/LoRA/提示词分区说明 |

**实现要点**：最快出片档（4 步 + 10 s + 固定种子），用 15.69G nvfp4_awq TE 与 1.96G T8-convert LoRA，适合 3090 上验证「长时长 + 少步数」组合；3090 上 SolAttn 降级后仍可完整执行。

### 9.5 复刻落地实现方案

1. **资产就位**：`assets/workflows/*.json` → `ComfyUI/user/default/workflows/`；`assets/input/*` → `ComfyUI/input/`；`assets/comfy.settings.json` → `ComfyUI/user/default/`；`assets/pip-freeze.txt` 建 py312 环境；下载 §4 的 10 个权重（121.7 GB）并按原目录名建软链或实文件。
2. **软件前提**：ComfyUI `d88d77de` + 18 插件精确 commit + `comfy-kitchen==0.2.42` + `comfy-aimdo==0.6.0` + `xformers==0.0.33.post2`；启动参数与源镜像一致（**不加** `--use-sage-attention`）。
3. **执行顺序（由易到难，对应 V2 验收）**：`1 文生 → 2 图生 → 7 T8 4步 → 6 T8 8步 → 4 Easy → 5 真实电影感 → 3 多参`。前两条不经过 `SolAttnMiniMax`，可先验证 DynamicVRAM + Turbo 主链路；中间两条验证 T8 双时钟与 AVDecode；后三条依次验证 Easy bundle、双 LoRA + BlockCache、Ref2VA 多模态参考。
4. **3090 统一适配**：7 条工作流共用同一份文件；其中 5 条含 `SolAttnMiniMax`，由 §6.2 的后端降级 / dense fallback / 节点旁路承接，不修改工作流 JSON；2 条无 SolAttn 的工作流（1/2）在 3090 上无需额外处理。
5. **验收口径**：每条产出 24 fps、含 AAC 立体声 MP4，记录峰值显存与耗时；以 §8.4 实测基线（4090 736×1280 / 8 步 / ~11 min）为参照，3090 允许耗时 2~4 倍但不得跳过任何功能项。

---

## 十、实地核查证据索引

| 证据 | 获取方式 / 结果 |
|---|---|
| GPU/驱动 | `nvidia-smi` → RTX 4090 / 595.80 / 24564 MiB |
| 运行时 | `py312/bin/python -c "import torch..."` → `2.9.1+cu130`, cuDNN 91300, `cap=(8,9)` |
| 内核版本 | `git log -1` → `d88d77de7186d9e088b3724a316e17d0ee861180`；`/system_stats` → `0.47.0`, frontend `1.61.13`, templates `0.11.126` |
| 节点与后端 | `/object_info` → 2519 节点；启动日志 → `Using xformers attention`, `DynamicVRAM`, `RAM pressure cache`, `comfy_kitchen backend cuda/eager` |
| 18 插件 commit | `git -C custom_nodes/*/ log -1 --format=%h` |
| 模型清单与软链 | `find /workspace/ComfyUI/models -maxdepth 3 -printf "%y %s %p -> %l"`；`/model/ModelScope/Comfy-Org/MiniMax-H3` 全量文件大小 |
| 二进制架构 | `/usr/local/cuda-13.0/bin/cuobjdump --list-elf / --list-ptx comfy_kitchen/backends/cuda/_C.abi3.so` |
| 工作流参数 | 解析 `assets/workflows/*.json` 的 `nodes[].type` 与 `widgets_values` |
| 服务可用性 | 外部 HTTP `8188 /system_stats`、`8888 → 302`、`8889 → 200` |
| 工作流全量校验 | 逐工作流 `/object_info` 类型、连线、枚举、模型软链目标、`input/` 素材：7/7 通过，仅 21 个前端 `Note`/`MarkdownNote` 不注册（正常） |
| 前端提交闭环 | `/queue` 实时 API prompt 与 `H3图生_lora加速_Larryvrh.json` 去注释后 21 类节点 / 23 节点 100% 一致；日志 `32427MB Staged`、`Force pre-loaded 210 weights`，8 步每步约 82 s |
| 成片规格 | `ffprobe output/H3/easy-_00003-audio.mp4` → `736×1280 / h264 24 fps + aac 2ch / 5.167 s / 4359832 B` |
| 示例素材 | `assets/input/` 7 个文件（7.2 MB），与 7 个工作流 `LoadImage` 引用逐一对应 |
| 启停脚本 | `assets/reference-scripts/` 7 个文件：`qi_dong.sh`、`guan_bi.sh`、`YYZS_qi_dong.sh`、`entrypoint.sh`、`jupyterlab.conf`、`filebrowser.conf`、`config.json` |
| 磁盘分层 | `df -h` / `findmnt` / `du -sh`：overlay 79G（已用 305M）、conda 11G、cuda-13.0 7.1G、cuda-12.8 12G、workspace 16G、root 2.3G ≈ 48.4G 镜像实体；`/model` 40T UPFS 共享库承载 22 个软链权重 |
| ABI 依赖 | `ldd`：`comfy_kitchen/_C.abi3.so` 与 `comfy_aimdo/aimdo.so` 无 libtorch/libcudart 依赖；`xformers/_C.so` 链接 libtorch + `libcudart.so.12` |

---

## 十一、最终实现方案（规整版）

> 本章是整份方案的总纲，回答两个问题：**① 基于本方案能否在新基础镜像中完整复刻源镜像的内容与能力；② 启动与关闭如何按 `/workspace` 下脚本机制落地。**
> 目标基础镜像：**Ubuntu 22.04 + CUDA 13.2 + PyTorch 2.13.0 + Python 3.12 · 50 GB**（已具备，不重装系统层）。50 GB 约束的定量判定见 **§11.7**。

### 11.1 复刻可行性总判定

**结论：镜像「内容能力」100% 可复刻；平台「接入外壳与注入守护」不可复刻且不应复刻。** 二者必须分开判定，否则会把平台侧机制误当成镜像功能去照搬。

| 层 | 范围 | 可复刻性 | 判定依据 |
|---|---|---|---|
| **L1 内容能力（用户可见）** | 7 个作者工作流、40 种节点、10 个权威权重（121.7 GB）、7 个示例素材、`comfy.settings.json`、`input`/`output` 契约 | **完全 1:1** | `assets/` 已全量导出；7/7 静态校验通过 + 真实前端提交闭环 + 成片 `ffprobe` 佐证（§八） |
| **L2 应用与加速软件** | ComfyUI `d88d77de` + 18 插件精确 commit + `pip-freeze.txt` 394 包 + `comfy-kitchen` / `comfy-aimdo` / `xformers` | **1:1（V0 门禁通过为前提）** | commit 与 wheel 版本已锁定；ABI 不通则切方案 B 独立 venv |
| **L3 服务与启停** | 8188 ComfyUI + 8888 JupyterLab + 8889 FileBrowser + AutoStart / 手动双模式 + `qi_dong.sh` / `guan_bi.sh` 清理机制 | **等价 1:1** | 7 个源脚本/配置已导出，按新路径与自生成 token 改造（§11.4） |
| **L4 运行时底座** | Ubuntu 22.04 / CUDA 13.2 / PyTorch 2.13.0 / Python 3.12 | **差异项，保留不动** | CUDA 13.x 运行期向下兼容；仅编译期需对齐，V0 实测兜底 |
| **L5 平台接入层** | SSH 端口 23 与密码/密钥注入、`JUPYTER_TOKEN` 生成、8188/8888/8889 公网代理、`...` 免密登录、GPU 计费调度、`/model` 40T UPFS 共享库 | **不可复刻（非镜像内容）** | `/entrypoint.sh` 与 supervisor 配置实证；自建以本地模型目录 + Nginx/鉴权网关替代 |
| **L6 平台注入守护** | `/start.d/zz.sh`（下载并拉起 `mz --config`）、`[program:bdkeep]`（`/root/.wd/bd_keep.sh`）、内网 DNS `100.90.90.90/100` | **必须剔除** | 与 ComfyUI/H3 能力无关，属平台侧保活与调度，复刻时不得复制 |

一句话：**能完整复刻的是 L1+L2+L3，即用户登录后看到的全部镜像内容与能力；L5/L6 是优云平台外壳，替换为自建等价机制并剔除注入守护。** 在 50 GB 基础镜像上，这一结论成立的前提是**沿用源镜像自身的「软件镜像 + 外挂权重卷」架构**（121.7 GB 权重不可塞入 50 GB 镜像层，详见 §11.7）。

### 11.2 基础镜像差异与处置（V0 门禁）

| 维度 | 目标基础镜像 | 源镜像实测 | 处置 |
|---|---|---|---|
| OS | Ubuntu 22.04 | Ubuntu 22.04.5 LTS | 一致 ✅ |
| Python | 3.12 | Miniconda `py312` 3.12.11（绝对路径调用） | 一致；**必须固定解释器绝对路径**，避免 PATH 指向系统 python3.10 |
| CUDA | 13.2（系统） | 13.0.48（`/usr/local/cuda-13.0/bin/nvcc`，不在 PATH） | 13.x 运行期兼容；仅编译期需 `nvcc` 与 `torch.version.cuda` 同主次版本 |
| PyTorch | 2.13.0（cu130 或 cu132 wheel） | `2.9.1+cu130` + cuDNN 9.13.0 | 默认走方案 A 保留；**V0 先验 `torch.version.cuda` 与 `comfy_kitchen`/`comfy-aimdo` 最小算子** |
| 模型路径 | 无 `/model` 共享库 | 22 个权重软链到 `/model/ModelScope/Comfy-Org/MiniMax-H3` | 自建 `MODELS_ROOT` + 软链（工作流写死相对文件名，目录结构不变） |
| 鉴权 | 自生成 token | 平台注入 `${JUPYTER_TOKEN}` 并代理 `...` | 自建 token 同时供 JupyterLab 与 FileBrowser 使用，前端加鉴权网关 |

**V0 一票否决项**：`comfy_kitchen==0.2.42` 的 `dequantize_int8_convrot_weight` / `int8_linear` / `sol_attn` 与 `comfy-aimdo==0.6.0` 的 DynamicVRAM 在目标 PyTorch 下可 import 且能执行最小算子；启动日志出现 `DynamicVRAM support detected and enabled` 与 `Using RAM pressure cache`。**任一失败即切方案 B**：在独立 venv 装 `torch==2.9.1+cu130 / torchvision==0.24.1+cu130 / torchaudio==2.9.1+cu130` 并配 CUDA 13.0 nvcc，不污染基础环境。

**ABI 风险精确判定（`ldd` 实测，决定 V0 通过概率）**：

| 包 | 动态库依赖（`ldd`） | 对 PyTorch 2.13.0 的风险 |
|---|---|---|
| `comfy_kitchen 0.2.42/backends/cuda/_C.abi3.so` | 仅 `libc / libstdc++ / libpthread / libdl / librt / libm / libgcc_s`，**无 libtorch、无 libcudart** | **低**：不链接 torch C++ ABI，经 Python abi3 与 CUDA 运行期交互，跨 torch 版本兼容概率高 |
| `comfy_aimdo 0.6.0/aimdo.so`（1.2 MB） | 仅 `libc / libdl / libpthread` | **低**：DynamicVRAM 为纯 Python 侧调度，不依赖 torch ABI |
| `xformers 0.0.33.post2/_C.so` | 链接 `libtorch.so / libtorch_cpu.so / libtorch_cuda.so / libc10*.so` + **`libcudart.so.12`** | **高**：为 CUDA 12 + torch 2.9.1 编译，在 CUDA 13.2 + torch 2.13.0 下极可能 ABI 不兼容 |

> 处置：`xformers` 不作为硬前提。若与 torch 2.13.0 不匹配，改装与 `cu132` 对应的 xformers 版本，或由 ComfyUI 自动回退 PyTorch SDPA（7 个工作流中有 2 条不经 `SolAttnMiniMax`，仅依赖通用注意力后端，功能等价）。`comfy_kitchen` 与 `comfy-aimdo` 才是不可省略的核心。

### 11.3 分层实现清单（从 0 到 1）

| 层 | 实现内容 | 源镜像坐标 | 新基础镜像落点 | 验收点 |
|---|---|---|---|---|
| **L0 路径规划** | 固定 4 个变量：`PYTHON_BIN`（3.12 绝对路径）、`COMFY_DIR`、`MODELS_ROOT`、`JUPYTER_TOKEN` | `/usr/local/miniconda3/envs/py312/bin/python`、`/workspace/ComfyUI`、`/model` | 自建绝对路径；全链路脚本显式引用 **不依赖 PATH** | 解释器 `--version` = 3.12.x，`torch.version.cuda` ∈ {13.0, 13.2} |
| **L1 依赖恢复** | 系统包（`git git-lfs curl aria2 jq ffmpeg supervisor python3-venv libgl1 libgomp1`）+ `assets/pip-freeze.txt` 394 包 + `jupyterlab` + `filebrowser` 二进制 | `pip list --format=freeze` | 先按 V0 处理 torch，再恢复其余包；`filebrowser` 自装替代 `/model/other/filebrowser/filebrowser` | `comfy_kitchen`、`comfy-aimdo`、`xformers` 可 import 且跑通最小算子 |
| **L2 内核与插件** | ComfyUI commit `d88d77de7186d9e088b3724a316e17d0ee861180`（`v0.47.0-30-gd88d77de7`）+ 18 插件按 §3 commit 克隆 | `/workspace/ComfyUI`、`custom_nodes/` | 同结构部署；**无 KJNodes**，不装 Sage 全局启动参数 | `/object_info` ≈2519 节点，18 插件 0 报错 |
| **L3 模型与素材** | §4 的 10 个必需权重（121.7 GB）+ 实体 LoRA/放大器 ≈16 GB + `assets/input/` 7 素材 + `assets/comfy.settings.json` | `ComfyUI/models/` 软链 + `input/` + `user/default/` | 按原相对文件名建实文件或软链到 `MODELS_ROOT`；完整共享库档位按需扩展 | 7 个工作流 `LoadImage` 零红框、模型引用全部可读（§8.2） |
| **L4 工作流与前端** | `assets/workflows/*.json` → `user/default/workflows/`，`assets/comfy.settings.json` → `user/default/` | 7 个作者工作流 | 直接复制，JSON 零改动 | 前端列出 7 条工作流，参数与 §5 一致 |
| **L5 服务与启停** | 8188 / 8888 / 8889 + AutoStart / 手动双模式 + 启停清理机制 | `/entrypoint.sh`、`/start.d/`、`/workspace/*.sh`、supervisor conf | 按 §11.4 改造；剔除 L6 注入项 | 三服务外部可达，`guan_bi.sh` 清理后可无残留重启 |
| **L6 验收** | V0~V5 + 7 工作流由易到难出片（§7、§9.5） | 源实例 4090 实测基线 | 3090 主验全流程、4090 复核性能 | 7/7 产出 24 fps + AAC 立体声 MP4（§11.6） |

### 11.4 启动与关闭方案（参考 `/workspace` 脚本机制）

源脚本原文已导出到 `assets/reference-scripts/`，以下为机制拆解与新基础镜像的对应设计。

#### 11.4.1 源镜像启停体系逐脚本拆解

| 文件（资产名） | 角色 | 关键机制 |
|---|---|---|
| `/workspace/qi_dong.sh`（`qi_dong.sh`，2211 B） | **手动启动** | `PYTHON_BIN=/usr/local/miniconda3/envs/py312/bin/python`（注释明确"避免开机时 PATH 指向系统 python3.10 导致缺包"）→ 检查解释器可执行、`/workspace/ComfyUI` 目录、`main.py` 存在 → `cd /workspace/ComfyUI` → `"$PYTHON_BIN" main.py --listen 0.0.0.0 --auto-launch --enable-cors-header --port 8188`（前台阻塞；**无 `--use-sage-attention`、无 `--lowvram`**） |
| `/start.d/YYZS_qi_dong.sh`（`YYZS_qi_dong.sh`，2211 B） | **自动启动** | 与 `qi_dong.sh` **内容完全一致**；由 `/entrypoint.sh` 后台 `nohup` 调用，日志写 `/start.d/log/YYZS_qi_dong.log` |
| `/workspace/guan_bi.sh`（`guan_bi.sh`，4200 B） | **关闭 / 清理** | 四步：① 遍历 `/proc/[0-9]*/cmdline`，`grep -qE "python[0-9.]* .*main\.py"` 找 ComfyUI 进程 → `kill` → 等 2 s → 仍存活 `kill -9`；② 端口 8188 的十六进制 `1FF8`，扫 `/proc/net/tcp` 与 `/proc/net/tcp6` 中状态 `0A`（LISTEN）的 socket inode，遍历 `/proc/$pid/fd/*` 匹配 `socket:[inode]` 反查并 `kill -9`，**不把 `06`（TIME_WAIT）当占用**；③ 清理 5 类锁：`user/comfyui.db.lock`、`comfyui.pid`、`/tmp/comfyui*.lock`、`/var/run/comfyui*.pid`、`user/__manager/config.ini.lock`，**明确不删 `comfyui.db`**；④ 最终确认无 LISTEN 并提示用 `/start.d/YYZS_qi_dong.sh` 重启 |
| `/entrypoint.sh`（`entrypoint.sh`，3.0 KB） | **容器入口** | 三段：① SSH 端口 23 + `SSH_LOGIN_MODE`（Password/KeyPair）凭据注入 + `sshd -t` + `service ssh restart` + `unset` 凭据；② 启动 supervisord（优先 `/usr/supervisor/supervisord.conf`，否则 `/etc/supervisor/supervisord.conf`）；③ 遍历 `/start.d/*.sh` → `chmod +x` → `nohup bash "$script" >> /start.d/log/<name>.log 2>&1 &` → 写内网 DNS → `exec "$@"` |
| `/etc/supervisor/conf.d/jupyterlab.conf`（`jupyterlab.conf`） | **文件入口 :8888** | `autostart/autorestart=true`，`stopsignal=KILL`；`/usr/local/miniconda3/bin/jupyter-lab --ip=0.0.0.0 --port=8888 --no-browser --allow-root --ServerApp.token=${JUPYTER_TOKEN} --notebook-dir=/ --ServerApp.terminado_settings='{"shell_command": ["/bin/bash","-l"]}'` |
| `/etc/supervisor/conf.d/filebrowser.conf` + `/filebrowser/config.json` | **文件入口 :8889** | 启动前用 `${JUPYTER_TOKEN}` 执行 `users rm admin` / `users add admin ${JUPYTER_TOKEN} --perm.admin --locale=zh-cn` 重建管理员，再 `filebrowser -c /filebrowser/config.json`；配置为 `0.0.0.0:8889`、db `/filebrowser/filebrowser.db`、root `"/"`、`zh-cn` |

> **关键设计意图**：`qi_dong.sh` 与 `YYZS_qi_dong.sh` 复用同一内容，保证「开机自启」与「手动重启」参数零偏差；`${JUPYTER_TOKEN}` 同时驱动 8888 token 与 8889 admin 密码，实现双文件入口同步鉴权；`guan_bi.sh` 用 `/proc` 而非 `pkill`，可在无 `lsof`/`ss` 的精简镜像里精确清理 8188 监听进程与锁文件，同时保留数据库。

#### 11.4.2 新基础镜像下的改造对照（沿用机制，替换路径）

| 源镜像坐标 | 复刻落点 | 改造原因 |
|---|---|---|
| `PYTHON_BIN=/usr/local/miniconda3/envs/py312/bin/python` | 指向新基础镜像 Python 3.12 的**绝对路径**（方案 B 则指向独立 venv） | 保持"不依赖 PATH"的防护；避免落到系统 python3.10 |
| `/workspace/ComfyUI` | `COMFY_DIR` 绝对路径 | 建议保持 `/workspace/ComfyUI` 以与工作流资产、脚本原文一致 |
| `/model/ModelScope/...` 软链 | `MODELS_ROOT` 下的本地/共享目录，仍以软链挂到 `ComfyUI/models/` | 无平台 UPFS；软链目录结构不变，工作流 JSON 零改动 |
| `${JUPYTER_TOKEN}` 平台注入 | 自建生成环境变量，注入 supervisor 供 8888/8889 共用 | 保持双入口同步鉴权行为一致 |
| `/model/other/filebrowser/filebrowser` | 自装 `filebrowser` 二进制及其 db 路径 | 脱离平台共享盘 |
| `/entrypoint.sh` 的 SSH/DNS/凭据段 | **剔除**；仅保留 supervisord + `/start.d/*.sh` 遍历骨架 | 属 L5 平台接入层 |
| `/start.d/zz.sh`、`[program:bdkeep]` | **剔除，不部署、不执行** | 属 L6 平台注入守护 |

**自动启动模式（对应 `AutoStart=true`）**：注入 `JUPYTER_TOKEN` → 启动 supervisord 托管 `jupyterlab :8888` 与 `filebrowser :8889`（沿用 `autostart/autorestart` 与 `users add admin` 逻辑）→ 遍历 `/start.d/*.sh` 后台拉起 ComfyUI 8188 并写日志 → 三端口就绪后接入自建鉴权网关。

**手动模式（对应 `qi_dong.sh` / `guan_bi.sh`）**：
- **启动**：沿用 `PYTHON_BIN` 绝对路径 + 三项环境检查 + `cd "$COMFY_DIR"` + `main.py --listen 0.0.0.0 --auto-launch --enable-cors-header --port 8188`；**参数逐字对齐，不加 `--use-sage-attention`**。
- **关闭**：完整沿用 `guan_bi.sh` 四步清理（`main.py` 进程 → 8188 LISTEN inode 反查 → 5 类锁文件 → TIME_WAIT 区分），仅把路径换为 `COMFY_DIR`；**保留 `comfyui.db`**。
- **重启顺序**：关闭脚本 → 确认 8188 无 `0A` LISTEN → 启动脚本（手动或 `/start.d/YYZS_qi_dong.sh`）。注意 `guan_bi.sh` **只停 8188**，不动 supervisord 下的 8888/8889；全停需额外 `supervisorctl stop jupyterlab filebrowser`。
- **3090 唯一新增逻辑**：在启动 ComfyUI 之前按 `torch.cuda.get_device_capability()` 判断，若 `== (8,6)` 则执行 `comfy_kitchen.disable_backend("cuda")` 切 triton/eager；使 7 个工作流 JSON 零改动（§6.2）。

#### 11.4.3 启停验收口径

| 检查项 | 方法 | 期望结果 |
|---|---|---|
| ComfyUI 前端 | `curl http://<IP>:8188/system_stats` | 返回 `0.47.0`，`frontend 1.61.13`，`templates 0.11.126` |
| 节点注册 | `curl http://<IP>:8188/object_info` | ≈2519 节点；18 插件 0 报错；`SolAttnMiniMax` 等 H3 节点齐全 |
| JupyterLab | `curl -o /dev/null -w "%{http_code}" http://<IP>:8888/` | `302`（跳转登录，token 生效） |
| FileBrowser | `curl -o /dev/null -w "%{http_code}" http://<IP>:8889/` | `200`（zh-cn 界面，admin 与 token 一致） |
| 关闭清理 | 执行关闭脚本后查 `/proc/net/tcp` 的 `:1FF8` + `0A` | 无 LISTEN；5 类锁文件已清；`comfyui.db` 仍在 |
| 重启恢复 | 关闭后再执行启动脚本 | 三服务恢复，队列与历史记录保留 |

### 11.5 从 0 到 1 执行顺序（V0 → V5）

| 阶段 | 核心动作 | 与本章对应 |
|---|---|---|
| **V0 底座门禁** | L0 路径规划 + L1 依赖恢复 + V0 算子与 DynamicVRAM 验证；ABI 失败切方案 B | §11.2、§11.3 |
| **V1 服务与节点** | L2 内核/18 插件 + L4 工作流资产 + L5 双模式启停；验 `/object_info`、三端口、关闭清理后重启 | §11.3、§11.4 |
| **V2 全工作流（3090 主验）** | L3 下载 10 权重（121.7 GB）+ 7 素材；按 `1 文生 → 2 图生 → 7 T8 4步 → 6 T8 8步 → 4 Easy → 5 真实电影感 → 3 多参` 出片 | §7、§9.5 |
| **V3 双卡内核适配** | 3090 验 triton/eager/dense 降级；4090 验 cuda 全速 `sol_attn` | §6.2 |
| **V4 一致性复核** | 同 seed 统一 dense 后端，两卡输出规格与内容一致；记录耗时/峰值显存 | §7 |
| **V5 交付判定** | 按 §11.6 逐项签字 | §11.6 |

### 11.6 完整能力判定清单与不可复刻边界

| 判定 | 项目 | 说明 |
|---|---|---|
| **完全一致（1:1）** | 7 个作者工作流、40 种节点、10 个权威权重、7 个示例素材、`comfy.settings.json`、ComfyUI `d88d77de`、18 插件 commit、394 包依赖、DynamicVRAM + RAM pressure cache、`comfy_kitchen` int8_convrot / sol_attn、默认 xformers 后端、Turbo/LightX2V/电影感 LoRA、BlockCacheT8、fp16 视频 VAE + fp32 音频 VAE | 全部有精确坐标与导出资产，V0 通过后即可逐项对齐 |
| **等价替代** | 8188/8888/8889 的公网访问与 `...` 免密登录 → 自建 token + 鉴权网关；`/model` 共享库软链 → 本地 `MODELS_ROOT` 软链；平台 SSH 凭据注入 → 自建 SSH 配置；`/model/other/filebrowser` 二进制 → 自装 | 用户可见操作与文件契约不变 |
| **超集（新增）** | 3090/4090 双卡自动后端选择与降级链；启动前按 capability 切 `comfy_kitchen` 后端；独立 venv 方案 B 兜底 | 源镜像仅 sm_89，复刻后跨卡零改工作流 |
| **不可复刻 / 必须剔除** | 优云 GPU 调度与计费、`...` 前端注入、公网端口代理、`/start.d/zz.sh`、`[program:bdkeep]`、平台内网 DNS | 属平台外壳或注入守护，与镜像内容能力无关 |

**最终回答**：按 §11.3 ~ §11.4、§11.7 实现，在 **50 GB 的 Ubuntu 22.04 + CUDA 13.2 + PyTorch 2.13.0 + Python 3.12 基础镜像 + ≥150 GB 外挂权重卷**上，**可以完整复刻源镜像中用户可见的全部内容与能力（7 个工作流、全部节点、模型、加速栈、三服务与双模式启停）**；前提是 V0 通过 `comfy_kitchen`/`comfy-aimdo` 算子验证（不通过则切方案 B 对齐 `torch 2.9.1+cu130`），并按 §11.2 处置 `xformers` 的版本差异。平台侧鉴权与共享存储以自建等价机制替代，平台注入守护明确剔除。

### 11.7 50GB 基础镜像约束确认与磁盘架构

**源镜像磁盘账（实测，解释 53 GB 镜像为何能"带" 121.7 GB 权重）**：

| 挂载 / 目录 | 实测占用 | 性质 |
|---|---:|---|
| `overlay /` 可写层 | 79 G 总量，已用 305 M | 镜像层由平台只读挂载，不计入可写层 |
| `/usr/local/miniconda3` | **11 G** | 镜像实体（py312 + base 3.13 + JupyterLab） |
| `/usr/local/cuda-13.0` | **7.1 G** | 镜像实体（nvcc 13.0.48，编译期用） |
| `/usr/local/cuda-12.8` | **12 G** | 镜像实体（历史残留，功能上可省） |
| `/workspace/ComfyUI` | **16 G** | 镜像实体：`models/loras` 13 G + `models/latent_upscale_models` 2.0 G + 代码/插件 |
| `/root` | 2.3 G | 镜像实体 |
| **镜像实体合计** | **≈ 48.4 G** | 与平台标称 `54272 MB`（53 GiB）吻合 |
| `/model` | **40 T UPFS**（已用 30 T） | **平台共享存储，不占镜像层**；22 个权重软链指向 `/model/ModelScope/Comfy-Org/MiniMax-H3` |
| `/dev/shm` | 32 G tmpfs | 内存盘 |

**结论：源镜像本身就是「约 50 GB 软件镜像 + 外挂共享权重库」架构。** 7 个工作流必需的 121.7 GB 权重从未进入镜像层，而是通过 22 个软链接入。这正是本方案必须在 50 GB 基础镜像上沿用同一架构的直接依据。

**两种「50GB」口径的判定（必须先确认目标环境属于哪种）**：

| 口径 | 判定 | 落地方式 |
|---|---|---|
| **A. 基础镜像体积 50 GB，实例可挂数据盘 / 共享存储**（与源镜像同构，优云常见形态） | **✅ 可完整 1:1 覆盖内容能力** | 基础镜像不动或仅增量叠加软件层；**121.7 GB 权重外挂到独立卷**，按原相对目录建软链到 `ComfyUI/models/`。若允许重制镜像，成品软件镜像约 50~70 GB（可省掉 cuda-12.8 残留 12 G 压回 50 GB 级）；若 50 GB 为成品上限，则把 16 G 实体 LoRA/放大器也随权重外挂，软件镜像可 ≤50 GB |
| **B. 实例总可用磁盘仅 50 GB，且无外挂卷** | **❌ 无法完整覆盖 7 个工作流** | 仅能覆盖软件/工作流/服务层。121.7 GB > 50 GB 是硬约束；强行降档会撞上 7 个工作流写死的 `fl2va_int8_convrot`（34.04 G）+ `ref2va_int8_convrot`（34.04 G）+ `video_vae_fp16`（5.21 G），必须改写 JSON 且丢失 Ref2VA 多参考能力，不满足"完整覆盖" |

**推荐存储分层（口径 A）**：

| 卷 | 容量建议 | 内容 |
|---|---|---|
| 基础镜像层 | 50 GB（已有） | Ubuntu 22.04 + CUDA 13.2 + PyTorch 2.13.0 + Python 3.12 |
| 软件增量层（镜像或可写层） | +20~22 GB | ComfyUI `d88d77de` + 18 插件 + 依赖包 ≈3~5 GB；实体 LoRA/放大器 ≈16 GB（可外挂）；JupyterLab + FileBrowser ≈0.5 GB |
| **权重外挂卷（必需）** | **≥150 GB NVMe / 共享存储** | §4 的 10 个权威权重 121.7 GB + 16 G 实体 LoRA/放大器 + 下载缓存与 `output/`；以软链挂到 `ComfyUI/models/` |
| 全档位扩展卷（可选） | +360 GB | pruned / bf16 / ControlNet / embeddings 等完整共享库档位 |

> 与 3090/4090 双卡的关系：**一份 50 GB 软件镜像 + 一份 ≥150 GB 权重卷**，两卡挂载同一存储，按 capability 自动选后端，工作流与权重目录零改动。V0 门禁需在这套 50 GB 基础镜像上实测 `comfy_kitchen`/`comfy-aimdo` 与 `xformers` 处置（§11.2），通过后即可按 §11.3~§11.6 完整覆盖。

### 11.8 资源开销核算与 100G 默认硬盘适配评估

**实测基准（源节点 `df -h` / `free -h` / `nvidia-smi`）**：

| 资源 | 源节点实测 | 说明 |
|---|---|---|
| 系统盘 `overlay /` | **79 G，已用 311 M** | 镜像层由平台只读挂载，不占可写层；**权重从未放系统盘** |
| 外挂共享存储 `/model` | **40 T UPFS**（已用 30 T，**只读**） | 全档位 490 GB，121.72 GB 权威权重在此，22 个软链接入 `ComfyUI/models/` |
| 宿主本地盘 `vda` | 100 G，未挂给容器 | 仅透传驱动与 `/etc/hosts` 等文件，控制台因此显示系统盘/数据盘为 0，详见 §11.9 |
| 内存 | 62 GiB，运行时 used **54 GiB** | DynamicVRAM + RAM pressure cache 吃内存，非磁盘 |
| CPU / GPU | 16 核 / RTX 4090 24 GB（驱动 595.80） | 峰值显存 23.75 GB，8 步 736×1280 ≈82 s/步 |
| 缓存 | `/root/.cache` 2.2 G，`/tmp` 494 M | 安装后清理可释放 |

> 单位口径：模型体积按十进制 GB（与 HuggingFace 页面一致）；硬盘按十进制 100 GB 乐观估算（实际约 93 GiB，再扣文件系统 5% 预留后更少），因此下述「不满足」结论在真实容量下只会更严格。

**完整复刻的资源总账**

| 项目 | 精确开销 | 构成 |
|---|---:|---|
| 基础镜像（已有） | 50 GB | Ubuntu 22.04 + CUDA 13.2 + PyTorch 2.13.0 + Python 3.12（`torch` 1.2 G + `nvidia` 2.6 G + `triton` 0.59 G 已含在内） |
| 软件增量 | **4~5 GB** | ComfyUI `d88d77de` + 18 插件 `custom_nodes` 1.5 G；`comfy_kitchen` 217 M、`xformers` 395 M、`transformers` 112 M 等；FileBrowser + 系统包 ≈0.3 G |
| 7 工作流权威必需权重（10 文件，§4） | **121.72 GB** | 34.04×2 DiT + 27.14/15.69 两档 TE + 5.21/0.61 双 VAE + 4 个 LoRA 5.00 G |
| 镜像实体附加模型（非 7 工作流引用） | **10.03 GB** | 其余 4 个 lightx2v Turbo LoRA 7.83 G + 2 个 3D Latent Upscaler 2.07 G + 真实人物 LoRA 0.13 G |
| 输入素材与用户数据 | 0.05 GB | `assets/input/` 7 文件 7.2 M、`user/` 22 M、`output/` 20 M |
| 运维与运行开销 | **≥10~15 GB** | `output/` 成片累积（5.17 s ≈4.4 MB，按百条计 1~2 G）、`/root/.cache` 2.2 G、下载缓存、文件系统预留、日志 |
| **合计（完整 1:1 + 安全余量）** | **≈201~207 GB** | 其中权重与实体模型 **131.75 GB** 必须落在数据盘或外挂卷 |

**100G 默认硬盘是否够：两种口径判定**

| 口径 | 可给业务的净空间 | 判定 | 算账依据 |
|---|---|---|---|
| **100 GB = 系统盘总容量**（含 50 GB 基础镜像） | ≈20~25 GB（扣 5% 预留、软件增量 4~5 G、运维 5~10 G） | ❌ **0/7 工作流** | 实体 LoRA/放大器全量就占 15.03 G，剩余连单个 `fl2va_int8_convrot`（34.04 G）都放不下 |
| **100 GB = 独立数据盘**（50 GB 基础镜像另算） | 100 GB 全给模型（软件放基础镜像） | ❌ **最多 4/7 工作流** | 权威 10 权重 121.72 G > 100 G，缺 **21.72 G**；若连实体附加模型 10.03 G 一起保留则缺 **31.75 G**。仅去掉 `TE int8_convrot`（27.14 G）可压至 94.58 G、覆盖图生/多参/Easy/T8-lightx2v 4 条，但文生、真实电影感、T8-H3 4步 3 条因缺该 TE 打不开，且仅剩 5.4 G 无下载缓存与成片余量 |

**隐藏空间杀手：HuggingFace 下载缓存双份**

用 `huggingface_hub` 默认缓存拉取 121.72 G 权重时，缓存目录与模型目录会同时存在，**瞬时磁盘峰值可达 ~243 GB**。必须直下到目标目录（`HF_HUB_ENABLE_HF_TRANSFER=1`、下载后清理 `/root/.cache/huggingface`），或直接从共享库复制/软链；否则会在下载中途写满磁盘。

**三种可行配置（按推荐度）**

| 方案 | 配置 | 覆盖度 | 代价 |
|---|---|---|---|
| **① 推荐 · 同构外挂**（与源镜像一致） | 50 GB 基础镜像 + **≥150 GB 外挂权重卷**（建议 200 GB 留余量） | **7/7，1:1 零改动** | 需在平台加挂数据盘/共享存储；3090 与 4090 挂同一卷即可 |
| **② 备选 · 单盘扩容** | 系统盘 **≥220 GB（建议 240 GB）**（50 + 4~5 + 15.03 + 121.72 + 10~15 ≈ 201~207 GB，且厂商标称 240 GB 实际约 223 GiB） | **7/7，1:1 零改动** | 无需外挂卷；双卡需各自下载或以 NFS 共享权重 |
| **③ 妥协 · 严格 100 GB 不扩容** | 仅保留 `TE nvfp4_awq` 档，去掉 `TE int8_convrot`（94.58 G） | **4/7，需改 3 条工作流** | 不满足「完整覆盖」，且无缓存/成片余量，不建议 |

**其他资源开销是否合适**

- **内存 ≥64 GB 为硬门槛**：源节点 62 GiB 运行中已用 54 GiB，DynamicVRAM + RAM pressure cache 靠系统内存承接 34.04 GB DiT 的分页与卸载；32 GB 内存会在加载阶段卡死或 OOM。
- **GPU 24 GB（3090 / 4090）**：4090 实测峰值 23.75 GB；3090 可跑完全流程但耗时约 2~4 倍，且须走 §6.2 三层降级。
- **CPU ≥8 核**（源 16 核）、**NVMe SSD 必需**（机械盘加载 34 GB DiT 明显拖慢）、**网络支持断点续传**（121.72 GB 下载量）。

**结论**：默认 100G 硬盘**不满足**完整复刻所需资源开销（单盘最小需 ≈201~207 GB，建议 240 GB；或 50 GB 基础镜像 + ≥150 GB 外挂权重卷）；这恰好与源镜像「79 G 系统盘 + 40 T 外挂共享权重库」的真实架构一致，因此应优先走方案 ① 加挂权重卷，而非在 100 G 内降档裁剪。

### 11.9 原始镜像的模型资源分配与部署机制（解释控制台「系统盘/数据盘 = 0」）

**直接回答**：该实例是 nerdctl 容器形态，**不使用「系统盘 + 数据盘」的云硬盘模型**。控制台显示 0 / 0 是因为没有给实例挂载任何云硬盘；软件来自平台的「分层镜像加速存储」，模型来自「只读 UPFS 共享文件存储」，两者都不计入系统盘/数据盘配额。

**实测挂载拓扑（`/proc/mounts` / `findmnt` / `lsblk`）**

| 层 | 内核挂载 | 真实来源 | 容器可见 | 计入控制台盘？ |
|---|---|---|---|---|
| 根文件系统 `/` | `overlay`（rw） | `lowerdir` 为 30+ 层 `/var/lib/uimgacc/uclfs/...`（uimgacc 镜像加速只读分层）；`upperdir=/data/snapshotter/snapshots/3/fs` | 78.6 G，已用 **310.5 M** | ❌ 镜像层，非云盘 |
| 模型库 `/model` | `UPFS:upfs-13n5o97wrrr4`（`fuse.upfs`，**ro**） | 平台 39.1 T 共享文件存储（已用 29 T，剩余 10 T） | **39.1 T** | ❌ 共享文件存储，非数据盘 |
| 宿主机本地盘 `vda` | **未整体挂给容器** | `vda1 19.9 G`（宿主二进制/驱动只读透传：`/entrypoint.sh`、`nvidia-smi`、`libnvidia-*`）；`vda2 80 G`（宿主 overlay/snapshotter backing，仅把 `/etc/hosts` 等 bind mount 进容器）；`vda10 10 M`（`/cloud`） | 100 G 物理盘 | ❌ 宿主机盘，未作为实例盘分配 |
| `/dev/shm` | `tmpfs` | 内存盘 | 31.4 G | ❌ 内存 |

**模型资源如何分配部署（四步机制）**

1. **平台预先把全档位权重导入 UPFS 公共库**：`/model/ModelScope/Comfy-Org/MiniMax-H3/` 共 39 个文件、**490 GB**（12 个 DiT 档位、3 档文本编码器、4 档 ControlNet、3 档 VAE 等）；`/model/HuggingFace/` 184 项、`/model/ModelScope/` 125 项。`/model/.compshare-model-preparation` 与 `/model/.cpod-model-import` 即平台模型预置与导入缓存目录。
2. **容器运行时在容器外只读挂载 `/model`**：`UPFS:... /model fuse.upfs ro,relatime,allow_other`。已 grep 证实 `/entrypoint.sh` 中**没有任何 mount 语句**，镜像自身既不携带全部权重，也不负责挂载模型盘。
3. **镜像内仅建 22 个相对路径软链**：`/workspace/ComfyUI/models/<类别>/<文件名> -> /model/ModelScope/Comfy-Org/MiniMax-H3/<类别>/<同名文件>`。ComfyUI 按本地路径加载，实际 I/O 落到只读 UPFS，**不占镜像层、也不占可写层**。
4. **高频小模型实体留在镜像层**：`loras/` 13 G + `latent_upscale_models/` 2.0 G（合计 15.03 GB，8 个 LoRA + 2 个 3D Upscaler）打包进 overlay lowerdir；连同 conda 11 G、cuda-13.0 7.1 G、cuda-12.8 残留 12 G、root 2.3 G，构成 ≈48.4 G 镜像实体（平台标称 `54272 MB` = 53 GiB）。

**三级模型结构解释「490 GB 公共库 vs 121.72 GB 工作流必需集」**

`UPFS 公共全档位库 490 GB` → `镜像按需软链 22 个文件` → `7 个工作流实际引用 10 个文件（121.72 GB）`。这正是 53 GiB 镜像能同时提供 bf16 / pruned / int8_convrot / w6a8 / fp8 / ControlNet 全档位切换、却无需把 490 GB 塞进镜像的根本原因。

**另外一个关键约束**：`/model` 挂载选项为 **ro（只读）**，实例无法写入 UPFS；因此 `input/` 与 `output/` 必须落在 overlay 可写层（`/workspace/ComfyUI/output/`），由宿主机 `vda2` 上的 snapshotter 承载。

**对复刻的直接影响**

- 控制台「系统盘 0 / 数据盘 0」不等于没有存储，而是存储形态不同。新环境不必照搬「0 盘」，但必须显式提供等价的两类存储：① ≈50 GB 软件镜像层；② **≥150 GB 模型卷**（本地 NVMe、NFS、CFS 或对象存储 FUSE 均可），再把权重按原相对路径软链进 `ComfyUI/models/`（或直接放入）。
- 若新环境同样提供平台级只读共享模型库，则可与源镜像完全同构：一份软件镜像供多实例共享、零拷贝切换权重档位，是最省空间的形态。
- 若使用云硬盘，则按 §11.8：优先外挂 **≥150 GB 数据盘**；单盘则选 **≥220 GB（建议 240 GB）**。

### 11.10 主要风险与回退

1. **V0 ABI 失败**：PyTorch 2.13.0 与 `comfy_kitchen 0.2.42` / `comfy-aimdo 0.6.0` 不兼容 → 独立 venv 装 `2.9.1+cu130`（方案 B），基础层不动。
2. **3090 稀疏内核失效**：`comfy_kitchen` CUDA 后端无 sm_86 → 三层降级（后端切换 → dense fallback → 节点旁路 xformers），功能零裁剪、只放宽耗时。
3. **显存 OOM**：未出现 `DynamicVRAM support detected and enabled` 时 24G 卡无法装载 34.04 GB DiT → 先查 `comfy-aimdo` 与 RAM pressure cache，再降分辨率/步数，**不可直接换 pruned 权重而不改工作流**。
4. **启停残留**：重启后 8188 占端口或 `comfyui.db.lock` 未清 → 先执行关闭脚本四步清理，确认 `:1FF8` 无 `0A` LISTEN 后再启动；切勿删除 `comfyui.db`。
5. **平台注入误复制**：`zz.sh` / `bdkeep` / 内网 DNS / SSH 凭据注入不得进入复刻镜像。

---

## 十二、实施开发计划与一键式安装脚本

> 本章为 §十一总纲的工程落地。完整分阶段开发计划见 `IMPLEMENTATION_PLAN.md`；一键式安装脚本套件已在 3090 真机完成复刻验证并刷新归档，打包为 `deploy-bundle.tar.gz`，**copy 到目标环境执行 `bash install.sh` 即可重新完整复刻**，同一包亦可用于 4090 性能与全速加速复核。

### 12.1 脚本套件（最终归档版）

| 文件 | 作用 |
|---|---|
| `install.sh` | 唯一入口：V0 底座门禁 → L1 依赖恢复与 ABI 探测（失败自动切方案 B）→ L2 内核 `d88d77de` + 18 插件 commit + `StringFormat` RCE 加固 → L3/L4 权重双根复用/下载与软链 + 7 工作流/素材/settings → L5 三服务与双模式启停 → V0~V3 验收；支持 `--accept --duration 5|10|15` |
| `lib/config.sh` | 全部精确坐标：18 插件 remote/commit、10 必需权重与 6 个附加模型的下载源及期望字节数；自动探测同构 UPFS 只读共享库 `/model` 与平台 `/entrypoint.sh`，启用双根 `MODELS_ROOT` + `MODELS_CACHE_ROOT` 与 `PRESERVE_PLATFORM_SERVICES=1` |
| `lib/01_preflight.sh` | 驱动 ≥580、`torch.version.cuda` ∈ {13.0,13.2}、capability、内存、**双根磁盘门禁**；`comfy_kitchen`/`comfy-aimdo` ABI 探测；不通过自动建方案 B 独立 venv（`2.9.1+cu130`） |
| `lib/02_dependencies.sh` | 系统包、`assets/pip-freeze.txt` 差异安装（方案 A 保留基础 torch 2.13.0+cu132、保留 `nvidia-vfx`，补装 `torchaudio==2.11.1+cu132` 与 `xformers==0.0.36`；官方 PyPI 作为 `--extra-index-url` 解决国内镜像漏同步）、JupyterLab、FileBrowser |
| `lib/03_comfy_nodes.sh` | blobless clone + 精确 checkout、空目录自愈、逐插件 requirements 过滤安装；**修补 `comfy_extras/nodes_string.py` 的 `StringFormat` 节点 RCE**（见 §13.4） |
| `lib/04_models.sh` | `find_shared_model` 优先复用只读共享库（核心 6 权重 121.72 GB 零下载），缺失 LoRA/放大器下载到可写 `MODELS_CACHE_ROOT` 再软链；aria2/curl 断点续传、尺寸校验、ms→hf 自动回退、资产导入 |
| `lib/common.sh` | 日志、URL 编码、下载、尺寸校验、`find_shared_model` / `link_model` 显式源软链、manifest 记录 |
| `lib/05_services.sh` | 生成 `/workspace/qi_dong.sh`、`/start.d/YYZS_qi_dong.sh`、`/workspace/guan_bi.sh`（`/proc` 四步清理）、supervisor 8888/8889、自生成 token、精简 `/entrypoint.sh`；同构平台模式保留原有 entrypoint/supervisor/SSH/DNS，剔除 `zz.sh`/`bdkeep` |
| `lib/06_check.sh` | V0~V3 静态与服务验收（2519 节点注册、18 插件 commit、10 权重尺寸、三服务、DynamicVRAM + RAM pressure cache 日志） |
| `acceptance/h3_launcher.py` | **双卡统一适配核心**：3090 `(8,6)` 启动前 `disable_backend("cuda")` + 修正 `registry._compute_capability` 缓存 + `set_backend_priority(["triton","eager"])` + `PYTORCH_CUDA_ALLOC_CONF=expandable_segments:True` + 追加 `--enable-triton-backend` 与 `--vram-headroom 3`；4090 `(8,9)` 保持 CUDA 全速 `sol_attn`；`runpy` 透传启动原生 `main.py` |
| `acceptance/run_all_workflows.py` | 7 工作流按 `input_order` 精确转 API prompt（解析 `links[l1,l2]`、`mode=4` bypass、`widgets_values_named`、`COMFY_AUTOGROW_V3` 扁平键 `values.a`、输出节点反向可达剪枝、中文 COMBO 还原）；**内存级 5 s / 10 s / 15 s 时长归一化（磁盘 JSON 零改动）**；逐条提交、失败重试一次、ffprobe 校验 `24fps + h264 + AAC 2ch`、输出耗时/峰值显存报告 |
| `acceptance/run_acceptance.sh` | 全功能验收入口，支持 `--duration 5|10|15`、`--tag`、`--only`、`--dry-run`、`--timeout` |
| `package.sh` | 打包前执行 shell/Python 语法与关键交付预检，排除 `__pycache__`/`*.pyc`，生成含全部三份文档（`README.md`、`IMPLEMENTATION_PLAN.md`、`WORKFLOW_PARAMETERS.md`）的 `deploy-bundle.tar.gz` |

### 12.2 一键部署与验收命令

```bash
# 本地打包（自动语法/完整性预检）
bash package.sh

# copy 到目标机（50GB 基础镜像 + >=150GB 权重卷；同构 UPFS 环境仅需 10GiB 可写缓存）
scp deploy-bundle.tar.gz root@<3090-IP>:/root/
ssh root@<3090-IP> 'mkdir -p /workspace/h3-deploy && tar -xzf /root/deploy-bundle.tar.gz -C /workspace/h3-deploy'
cd /workspace/h3-deploy

# 一键复刻：含 V0~V3 门禁；--accept 自动跑 7 工作流出片验收（默认 5s，可指定 10/15）
bash install.sh --accept --duration 5

# 或分步执行：仅安装 + 静态与三服务验收
bash install.sh
bash install.sh --check-only

# 时长归一化静态自检（不占 GPU，5/10/15s 均可）
for D in 5 10 15; do
    bash acceptance/run_acceptance.sh --duration "$D" --tag "${D}s86" --dry-run
done

# 7 工作流全量出片（单进程串行，不得并发；3090 允许慢，不得跳过）
bash acceptance/run_acceptance.sh --duration 5  --tag 3090
bash acceptance/run_acceptance.sh --duration 10 --tag 3090-10s
bash acceptance/run_acceptance.sh --duration 15 --tag 3090-15s

# 同一 bundle 部署到 4090，复用同一权重卷，执行性能与全速加速复核
bash acceptance/run_acceptance.sh --duration 5 --tag 4090
```

> 平台侧需放行 TCP **8188** 入站（详见 §13.5）；否则服务仅能经 SSH 隧道访问。

### 12.3 关键设计约束

1. **工作流 JSON 零改动**：5 s / 10 s / 15 s（124 / 243 / 362 帧 @24 fps）归一化仅作用于提交 `/prompt` 的内存副本（`PrimitiveFloat` / `MiniMaxH3Easy.seconds` / 直连 `length`），步数、模型、LoRA、采样器与加速链路全部保持源镜像原样；286 项可调控件完整归档于 `WORKFLOW_PARAMETERS.md`。
2. **功能零裁剪**：7/7 工作流均执行，失败自动重试一次，单条超时默认 3600 s；3090 仅放宽耗时，不得以慢跳过；`SolAttnMiniMax` 在 3090 走 triton/eager → dense fallback，4090 走 CUDA 全速 `sol_attn`。
3. **基础镜像不破坏**：方案 A 默认保留 PyTorch 2.13.0 + CUDA 13.2；V0 ABI 探测不通过时自动切方案 B 独立 venv `2.9.1+cu130`。
4. **存储同构与双根模式**：遵循 §11.9 源镜像「软件镜像 + 外挂权重卷」架构；命中同构 UPFS `/model` 时核心权重直接软链（0 下载），缺失小模型落到可写 `MODELS_CACHE_ROOT` 再软链；`input/`、`output/` 留在可写层。100 G 单盘不满足完整覆盖（见 §11.8）。
5. **默认安全基线**：`StringFormat` RCE 加固默认随 L2 安装；验收期间保证单进程；所有平台凭据、SSH 与 DNS 注入保持原状。

---

## 十三、3090 真机复刻实测与运维手册

> 本章为 2026-12-24 在优云智算 3090 实例（`117.50.178.245:23`，主机 `10-60-230-107`）完成一键复刻、全功能出片、时长扩展与故障处置后的最终归档，与 §十二 代码逐项对齐。

### 13.1 实测底座与一键复刻结果

| 项 | 实测值 |
|---|---|
| GPU / 驱动 / 架构 | RTX 3090 24G / driver 595.80 / sm_86 `(8,6)` |
| 系统与运行时 | Ubuntu 22.04.5，Python 3.12.11，torch 2.13.0+cu132，CUDA 13.2，62 GiB RAM |
| 存储 | 同构只读 UPFS `/model` 40T 已挂载，`/model/ModelScope/Comfy-Org/MiniMax-H3` 含 6 个核心权重与部分 LoRA |
| 安装模式 | `config.sh` 自动命中双根模式，核心 121.72 GB 权重零下载、`PRESERVE_PLATFORM_SERVICES=1` 保留平台 SSH/DNS/supervisor 8888/8889 |
| V0~V3 静态验收 | **通过**：2519 注册节点、9 个 H3 关键节点 0 缺失、18 插件 commit 对齐、10 必需权重尺寸校验通过、7 工作流/9 素材、`DynamicVRAM` + `RAM pressure cache` 启用、16 条有效软链 0 断链 |
| 完整能力 | 7 个工作流、18 插件、10 必需权重 + 6 附加模型、JupyterLab 8888、FileBrowser 8889、ComfyUI 8188、启停脚本三件套全部就位 |

### 13.2 全功能出片验收矩阵（5 s / 10 s / 15 s）

| 时长 | 目标帧数 | 真机状态 | 关键证据 |
|---|---:|---|---|
| **5 s** | 124 | **7/7 全量出片通过（已闭环）** | 全部 24fps + h264 + AAC 2ch / 5.17 s，峰值显存 23.26~23.31 GiB，单条耗时 261~874 s；报告 `/workspace/h3-install-logs/acceptance-report-86.{json,md}` |
| **10 s** | 243 | 根因已修复并单次出片通过；全量最终 7/7 报告未闭环 | 第 1 条 637 s / 18.32 GiB / 10.125 s 出片；前 4 条全通（含 T8 双时钟 4 步 1732 s）；第 5 条 Easy 1MP 曾 OOM，已由 `--enable-triton-backend` 消除根因；15s/10s 全量复跑只需单进程执行 `run_acceptance.sh --duration 10` |
| **15 s** | 362 | 静态归一化 dry-run 7/7 通过；真机全量出片尚未闭环 | 时长控件与帧数映射已验证（见 `WORKFLOW_PARAMETERS.md` §六）；真机需按 §12.2 串行执行 |

> 帧数公式：`length = max(5, round(a * 24)) + (5 - (max(5, round(a * 24)) % 17))`，对应 5 s / 10 s / 15 s → 124 / 243 / 362 帧，成片 5.17 s / 10.13 s / 15.08 s。

### 13.3 3090 显存与后端适配关键修复（已固化进代码）

1. **sm_86 cubin 缺失**：`comfy_kitchen 0.2.42` CUDA 后端仅含 sm_75/80/89/90a/100/120 cubin，PTX 最低 sm_89。`h3_launcher.py` 启动前 `disable_backend("cuda")` 并修正 `registry.__dict__["_compute_capability"]` 缓存，使带 `min_compute_capability` 的 triton 算子不被误判回退到 eager。
2. **长序列 OOM 根因**：ComfyUI `comfy/quant_ops.py` 默认 `ck.registry.disable("triton")`，导致 3090 上 `int8_linear` 走 eager 后端，在 10 s / 15 s 长序列对 `scaled_parts` 做 `torch.cat` 一次性申请 3.62~4.71 GiB 连续显存，24G 卡触发 OOM；`--enable-triton-backend` 启用 triton 融合内核后实测与 eager 输出逐元素一致（maxdiff = 0.0）且无显存尖峰。
3. **显存保护参数**：`PYTORCH_CUDA_ALLOC_CONF=expandable_segments:True`（import torch 前设置）、`--vram-headroom 3`、保留 GPU VAE（禁用 `--cpu-vae`，243 帧 CPU VAE 解码超 30 分钟）。
4. **OOM 后上下文损坏**：`comfy-aimdo` 的 `malloc_graph_abort` 可能引发 `CUDA illegal memory access`，需 `supervisorctl restart comfyui` 或 `/workspace/guan_bi.sh` + `/workspace/qi_dong.sh` 重启恢复。

### 13.4 安全加固（已固化进 L2 安装）

- **漏洞入口**：ComfyUI 原生 `StringFormat` 节点直接执行 `f_string.format(**values)`，可被格式串属性/下标遍历（如 `{a.__class__...}`）利用实现 RCE。实测目标机曾因此被植入 bzminer 挖矿木马（`/root/.hm/q/mx`、`/tmp/.q/mx`、`/workspace/ComfyUI/input/.x9.sh` 每 30 s 自愈守护、`/etc/cron.d/qw`、`/root/.q_watch.sh`、恶意 SSH 公钥、`/etc/hosts` 矿池域名 `pool.hens.bbroot.com`），占用 GPU 6.6 GiB 并中和平台反挖矿看门狗。
- **加固措施**：`lib/03_comfy_nodes.sh` 的 `harden_string_format` 在 clone 内核后立即将 `StringFormat` 收窄为仅支持 `{identifier}` 简单占位符（自动补 `import re`）；7 个工作流均不使用该节点，功能零影响。
- **处置记录**：木马进程与全部持久化项已清除，载荷隔离至 `/workspace/h3-install-logs/quarantine/`，GPU 恢复独占；重新部署时该加固随安装自动生效。

### 13.5 端口与平台运维

| 现象 | 结论与处置 |
|---|---|
| 公网 `http://<IP>:8188/` 超时，8888/8889 正常 | 目标机 `0.0.0.0:1FFC` 监听、本机 `curl 127.0.0.1:8188` = 200、无 iptables/nft/ufw；属**云平台安全组未放行 TCP 8188**，需在控制台添加入站放行，或临时用 SSH 本地端口转发 |
| SSH 退出后长任务中断 | 该平台会清理 SSH 退出后的孤儿进程；安装/全量验收需由常驻 supervisord 守护，或保持单一 SSH 会话与监控任务存活 |
| 多条工作流互相 `/interrupt`、随机 OOM | 曾遗留 6 个孤儿 `run_acceptance.sh` 并发提交；**验收期间必须确保只有一个 `run_all_workflows.py` 进程**，重跑前先 `pkill -f run_all_workflows.py` 并确认 `nvidia-smi` 无残留 |

### 13.6 常见故障速查

| 症状 | 排查与修复 |
|---|---|
| `V0` 报 `torch.version.cuda` 不符 | 必须为 13.0 或 13.2；否则安装器自动切方案 B 独立 venv `2.9.1+cu130` |
| 缺 `comfyui-workflow-templates-media-assets-02` | 清华 PyPI 漏同步；`config.sh` 已追加 `--extra-index-url https://pypi.org/simple` |
| 18 插件中 4 个报缺 `torchaudio` | 方案 A 已补装 `torchaudio==2.11.1+cu132` 与 `xformers==0.0.36` |
| 模型软链断链 | 检查 `find_shared_model` 是否命中只读 UPFS，缺失小模型应下载到可写 `MODELS_CACHE_ROOT` 后软链（见 `lib/common.sh`） |
| 节点总数不足 / 中文 COMBO 提交 400 | 重跑 `bash acceptance/run_acceptance.sh --duration 5 --dry-run` 核对 `/object_info` 与本地化枚举还原表 |
| 3090 10 s / 15 s OOM | 确认启动日志包含 `--enable-triton-backend` 与 `h3_launcher` sm_86 适配行；必要时下调 `megapixels`（0.7→0.5）或设 `BlockCacheT8.cache_device=cpu` |

### 13.7 交付物清单

| 路径 | 内容 |
|---|---|
| `README.md` | 13 章总纲：一手核查、18 插件、模型资产、7 工作流解析、最终方案、一键脚本、真机实测与运维 |
| `IMPLEMENTATION_PLAN.md` | P0~P6 开发计划与实测修订记录 |
| `WORKFLOW_PARAMETERS.md` | 7 工作流 286 项可调参数、帧数映射、5 s / 10 s / 15 s 操作指引 |
| `install.sh` + `lib/`（8 个模块） | 唯一安装入口与分层实施代码 |
| `acceptance/`（3 个文件） | 双卡启动器、7 工作流 API 转换与时长归一化验收器、验收入口 |
| `assets/` | 7 个作者工作流、9 个示例素材、`comfy.settings.json`、394 包 `pip-freeze.txt`、参考启停脚本 |
| `deploy-bundle.tar.gz` | 上述全部内容的自包含一键部署包（已排除 `__pycache__`） |

