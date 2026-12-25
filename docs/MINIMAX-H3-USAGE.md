# MiniMax-H3 ComfyUI 使用说明

> 对象：`minimax-h3` 模板（ComfyUI `v0.47.0-30` + 18 个自定义节点 + 7 条作者工作流 + MiniMax-H3 音视频权重）
> 适用卡型：RTX 3090（已真机验证）/ RTX 4090（同 bundle 适配）
> 所属引擎：`comfyui`（与 llama.cpp / Strata / vLLM 三大框架完全隔离，互不影响）
> 设计方案见 [`MANGOSTEEN-COMFYUI-REPLICA-DESIGN.md`](MANGOSTEEN-COMFYUI-REPLICA-DESIGN.md)

---

## 目录

1. [前置条件](#1-前置条件)
2. [一键部署](#2-一键部署)
3. [本地访问与端口映射](#3-本地访问与端口映射)
4. [使用 7 条作者工作流](#4-使用-7-条作者工作流)
5. [验收与质量基线](#5-验收与质量基线)
6. [日常运维](#6-日常运维)
7. [常见问题与排障](#7-常见问题与排障)
8. [相关文档](#8-相关文档)

---

## 1. 前置条件

```bash
# 1) 配置优云智算（compshare）密钥并自检
mangosteen cloud key compshare --public-key AK_xxxx
mangosteen cloud key compshare --secret
mangosteen doctor

# 2) 确认当前无其他运行中的 GPU 实例（个人版安全红线：同时只允许 1 台）
mangosteen status
mangosteen cloud instances list
```

**镜像要求**：模板已锁定优云智算专属基础镜像 `compshareImage-1t1vuerl80np`（Ubuntu 22.04 · CUDA 13.2 · PyTorch 2.13.0 · Python 3.12）。
不要手动改用平台默认镜像：默认镜像缺 `torch`，V0 门禁会失败；自动复用停机实例时也会校验镜像一致性，跳过不匹配的旧实例。

**资源要求**：24 GiB 显存（3090 / 4090）、64 GiB 内存、100 GiB 系统盘；权威权重约 121.72 GB 通过 UPFS 只读共享卷复用，可写盘仅需约 10 GiB 缓存。

---

## 2. 一键部署

### 2.1 标准指令

```bash
# 推荐：3090 + 专属镜像 + 5s 验收 + 实时进度
mangosteen deploy minimax-h3 --gpu-model RTX3090 --accept --duration 5 --watch
```

| 参数 | 取值 | 说明 |
|---|---|---|
| `minimax-h3` | 模型模板 ID | 唯一 ComfyUI 模板，对应 7 条作者工作流 |
| `--gpu-model` | `RTX3090`（已验证）/ `RTX4090` | 平台显卡名自动归一化（`RTX3090` 命中 `RTX 3090`） |
| `--accept` | 开关 | 部署后自动跑工作流出片验收；省略则只安装不验收 |
| `--duration` | `5` / `10` / `15` | 验收视频时长（秒），默认 5 |
| `--image` | 镜像 ID | 一般无需指定；显式覆写优先级：CLI > 模板 > 配置 > 驱动默认 |
| `--watch` | 开关 | 打印部署全过程进度 |

可选变体：

```bash
# 10s / 15s 出片验收
mangosteen deploy minimax-h3 --gpu-model RTX3090 --accept --duration 10 --watch
mangosteen deploy minimax-h3 --gpu-model RTX3090 --accept --duration 15 --watch

# 仅安装、不跑验收（省去约 15~30 分钟出片时间）
mangosteen deploy minimax-h3 --gpu-model RTX3090 --watch

# 显式锁定镜像（排查镜像漂移时使用）
mangosteen deploy minimax-h3 --gpu-model RTX3090 \
  --image compshareImage-1t1vuerl80np --accept --duration 5 --watch
```

> 重复执行同一命令会命中幂等分支，不会重复上传 bundle 或重装，并直接打印本地访问入口。

### 2.2 部署过程发生了什么

`mangosteen-engine` 把已验证的 `deploy-bundle.tar.gz`（SHA256 `31286d10…0ef843`）编译期内嵌，部署时经 SSH 上传、校验并幂等执行：

1. **V0 门禁 + 依赖**：核对 CUDA/torch，ABI 不匹配时自动启用独立 venv `2.9.1+cu130`（方案 B）；
2. **内核与插件**：ComfyUI `d88d77de`（v0.47.0-30）+ 18 个精确 commit 插件（`SolAttnMiniMax`、`MiniMaxH3Easy`、`BlockCacheT8` 等），`StringFormat` RCE 加固；
3. **资产导入**：7 条作者工作流、9 个示例素材、`comfy.settings.json`；
4. **权重复用**：`04_models.sh` 优先从 UPFS 双根复用 10 个权威必需权重 + 6 个附加模型，缺失部分写入可写缓存后软链；
5. **自启接管**：安装指向本 workdir 的 `/start.d/YYZS_qi_dong.sh`，重启后自动清理 8188 旧实例并拉起本实例；
6. **验收（可选）**：`acceptance/run_acceptance.sh --duration <N> --tag 3090` 逐条出片并用 `ffprobe` 校验；
7. **本地映射**：网关按台账建立 `127.0.0.1:<本地端口> → 远端 8188` 的 SSH 隧道并持有。

远端固定监听 **8188**；`h3_launcher.py` 按 GPU capability 自动选择后端：3090 (sm_86) 禁用 cuda backend 并启用 triton/dense fallback，4090 (sm_89) CUDA 全速。

### 2.3 部署成功输出示例

```text
ComfyUI 本地访问：http://127.0.0.1:11437/
隧道已交由网关持有（CLI 退出后依然有效）
```

本地端口由网关端口池分配（当前台账为 `11437`），每次部署以 `mangosteen status` 显示为准。

---

## 3. 本地访问与端口映射

远端安全策略**仅放行 21/22/23 端口**，`8188` 不对公网开放。因此浏览器必须走本地端口映射，由 mangosteen 网关经 SSH 23 自动建立并持有，无需手工操作。

### 3.1 访问入口（当前台账：本地 11437 → 远端 8188）

| 用途 | 地址 |
|---|---|
| ComfyUI Web UI | `http://127.0.0.1:11437/` |
| 健康检查 | `http://127.0.0.1:11437/system_stats` |
| 队列状态 | `http://127.0.0.1:11437/queue` |
| API 提交 | `http://127.0.0.1:11437/prompt` |

确认映射与后端：

```bash
mangosteen status
curl -sS http://127.0.0.1:11437/system_stats | python3 -c \
  "import sys,json; d=json.load(sys.stdin); print(d['system']['comfyui_version'], [(x['name'], x['vram_total']//2**30) for x in d['devices']])"
# 预期：0.47.0 [('cuda:0 NVIDIA GeForce RTX 3090 : native', 23)]
```

### 3.2 自动映射链路

| 环节 | 行为 |
|---|---|
| 端口分配 | 本地端口由网关端口池分配；远端 `8188` 由 `EngineCapabilities.fixed_port` 固化 |
| 部署完成 | 引擎就绪后按台账重建隧道并 `/system_stats` 探活 |
| 网关接管 | CLI 通过 `POST /api/deployments/{id}/restore-tunnel` 通知常驻网关持有隧道，CLI 退出后仍有效 |
| 网关重启 | `restore_deployment_tunnels` 按台账自动恢复所有 ready 部署的隧道 |

映射只绑定 `127.0.0.1`，不对外暴露，符合仅 21/22/23 入站的安全策略。

### 3.3 应急手工映射

仅当网关异常、自动映射失效时临时使用；IP 以 `mangosteen cloud instances list` 的 `ssh_target` 为准：

```bash
ssh -p 23 -N \
  -L 127.0.0.1:11437:127.0.0.1:8188 \
  -i ~/.ssh/mangosteen_ed25519 \
  -o ExitOnForwardFailure=yes \
  -o ServerAliveInterval=30 -o ServerAliveCountMax=3 \
  deploy@117.50.178.245
```

恢复自动映射时先结束该手工 ssh 进程，再执行 `mangosteen ui restart`。

---

## 4. 使用 7 条作者工作流

### 4.1 方式一：Web UI 直接加载

打开 `http://127.0.0.1:11437/`，在左侧工作流列表选择 7 条作者工作流之一（磁盘 JSON 零改动，作者默认步数/LoRA/加速链原样保留），填入提示词、图片与种子后点击运行；输出视频在远端 `ComfyUI/output/`。

### 4.2 方式二：经 mangosteen 网关 API 生成

网关默认端口 `11516`，需 `Authorization: Bearer <API Key>`（API Key 见 `mangosteen status`）：

```bash
curl -sS -X POST http://127.0.0.1:11516/v1/videos/generations \
  -H "Authorization: Bearer <API_KEY>" \
  -H "Content-Type: application/json" \
  -H "x-model: minimax-h3" \
  -d '{
    "prompt": "A cinematic slow-motion shot of sunlight through rainy glass",
    "workflow": "h3-t2v",
    "duration_seconds": 5,
    "seed": 42
  }'
```

任务提交后返回 `job_id`，查询状态与下载成片：

```bash
curl -sS http://127.0.0.1:11516/v1/videos/<job_id> \
  -H "Authorization: Bearer <API_KEY>"
curl -sS -o output.mp4 http://127.0.0.1:11516/v1/videos/<job_id>/content \
  -H "Authorization: Bearer <API_KEY>"
```

**常用请求字段**（平台通用协议，未提供时按作者工作流默认）：

| 字段 | 说明 |
|---|---|
| `prompt` / `negative_prompt` | 正向 / 负向提示词 |
| `first_frame` / `last_frame` | 首帧 / 尾帧（data URL、URL 或后端已上传文件名） |
| `workflow` | 7 条工作流标识或中文别名，见下表 |
| `duration_seconds` | 视频时长，统一归一化为 `5` / `10` / `15` 秒 |
| `seed` | 随机种子 |

> 步数、模型、LoRA、采样器与加速链保持作者默认；步数等控件不建议随意覆盖。控件逐项说明见
> [`MINIMAX-H3-WORKFLOW-PARAMETERS.md`](MINIMAX-H3-WORKFLOW-PARAMETERS.md)。

### 4.3 工作流标识与时长入口

| 标识（别名） | 作者工作流 | 时长控件 | 默认时长 |
|---|---|---|---:|
| `h3-t2v`（`t2v`、`文生`） | `H3文生_lora加速_Larryvrh.json` | `PrimitiveFloat(133).value` | 5s |
| `h3-i2v`（`i2v`、`图生`） | `H3图生_lora加速_Larryvrh.json` | `PrimitiveFloat(135).value` | 5s |
| `h3-ref2va`（`ref2va`、`多参`） | `H3多参_lora加速_Larryvrh.json` | `PrimitiveFloat(132).value` | 15s |
| `h3-easy`（`easy`、`一站式`） | `H3_Easy_仿即梦SD2.0提示词输入 .json` | `MiniMaxH3Easy(2).seconds` | 5s |
| `h3-cinematic`（`cinematic`、`电影感`） | `H3_文+图生视频_真实电影感lora_工作流.json` | `PrimitiveFloat(337).value` | 15s |
| `h3-t8-8step`（`t8-8step`） | `T8-H3加速lora-双时钟采样4步工作流.json` | `PrimitiveFloat(14).value` | 5s |
| `h3-t8-4step`（`t8-4step`） | `T8-双时钟l_lightx2v加速-图片比例自适应.json` | `PrimitiveFloat(14).value` | 10s |

**时长归一化机制**：网关按 `duration_seconds` 在内存中改写对应时长控件为 `5.0 / 10.0 / 15.0`，帧数公式为
`length = max(5, round(a*24)) + (5 - (max(5, round(a*24)) % 17))` → **124 / 243 / 362 帧 @ 24fps**，
磁盘工作流 JSON 零改动。`UI → API` 转换完整实现 `input_order`、`mode=4` bypass、`COMFY_AUTOGROW_V3`、中文 COMBO 还原与输出可达剪枝。

---

## 5. 验收与质量基线

### 5.1 部署期自动验收

带 `--accept --duration N` 时，安装完成自动串行执行 7 条作者工作流（**不得并发**，3090 允许慢，不得跳过），结果写入远端
`/home/deploy/mangosteen/h3-install-logs/acceptance-report-<tag>.md`。

### 5.2 3090 真机半量验收实测（用户裁决 4/7，5s 归一化）

| 工作流 | 耗时 | 分辨率 | 规格 |
|---|---:|---|---|
| `H3文生_lora加速_Larryvrh.json` | 234.74s | 1152×640 | 5.17s / 24fps / h264 + AAC 2ch |
| `H3图生_lora加速_Larryvrh.json` | 288.20s | 704×1152 | 5.17s / 24fps / h264 + AAC 2ch |
| `T8-双时钟l_lightx2v加速-图片比例自适应.json` | 207.17s | 704×1216 | 5.17s / 24fps / h264 + AAC 2ch |
| `T8-H3加速lora-双时钟采样4步工作流.json` | 255.18s | 736×992 | 5.17s / 24fps / h264 + AAC 2ch |

**4/4 通过**，全局峰值显存 **20.33 GiB**；其余 3 条按「只需完成一半」裁决未执行。

### 5.3 手动补跑验收（可选）

远端执行（按需选择时长，串行）：

```bash
bash /home/deploy/mangosteen/h3-deploy/acceptance/run_acceptance.sh --duration 5 --tag 3090
bash /home/deploy/mangosteen/h3-deploy/acceptance/run_acceptance.sh --duration 10 --tag 3090
bash /home/deploy/mangosteen/h3-deploy/acceptance/run_acceptance.sh --duration 15 --tag 3090
```

---

## 6. 日常运维

### 6.1 节点重启与自启

优云智算 `/entrypoint.sh` 开机执行 `/start.d/YYZS_qi_dong.sh`。部署后该脚本已接管为指向本 workdir 的启动脚本，启动前精确清理 8188 上的旧 ComfyUI，约 1 分半内自动拉起服务，**无需重新执行部署命令**。

实测：`mangosteen cloud instances stop/start compshare/uhost-1z9qal3farly` 后 `127.0.0.1:8188/system_stats` 返回 200，`/start.d/log/YYZS_qi_dong.log` 出现 `To see the GUI go to: http://0.0.0.0:8188`。

节点重启后若公网 IP 变化，执行 `mangosteen ui restart` 让网关按新 `ssh_target` 恢复本地隧道。

### 6.2 常用运维指令

```bash
mangosteen status                                # 查看部署状态、本地端口、健康
mangosteen stop <部署ID> --yes                   # 停止单个部署（不销毁实例）
mangosteen ui restart                            # 重启常驻网关并恢复所有部署隧道
mangosteen cloud instances list                  # 查看实例与 ssh_target
mangosteen cloud instances stop <实例ID>         # 关机停止计费
mangosteen cloud instances start <实例ID>        # 开机（ComfyUI 自动拉起）
```

### 6.3 日志位置

| 日志 | 内容 |
|---|---|
| `/start.d/log/YYZS_qi_dong.log` | 平台自启脚本输出（进程启动与监听） |
| `/home/deploy/mangosteen/h3-install-logs/install.log` | bundle 安装全过程 |
| `/home/deploy/mangosteen/h3-install-logs/acceptance-report-3090.md` | 出片验收报告 |
| `~/Library/Logs/mangosteen/gateway.log`（macOS） | 网关与隧道恢复日志 |

本地端口映射状态可用 `lsof -nP -iTCP:11437 -sTCP:LISTEN` 检查（应看到 `ssh` 进程监听 `127.0.0.1`）。

### 6.4 隔离边界

ComfyUI 仅使用 8188 端口与 workdir 内独立目录，清理进程严格限定 `main.py|h3_launcher.py` 与 8188 LISTEN inode；
不重装 NVIDIA 驱动与系统 CUDA，不改全局 PATH，不触碰 llama.cpp（8080）、Strata（8080）、vLLM（8000）及其模型目录。

---

## 7. 常见问题与排障

| 现象 | 原因 | 处置 |
|---|---|---|
| `http://<公网IP>:8188/` 打不开 | 安全策略仅放行 21/22/23 | 改用本地映射 `http://127.0.0.1:<本地端口>/` |
| `127.0.0.1:11437` 无监听 | 常驻网关为旧版本或隧道恢复失败 | `mangosteen ui restart`；仍失败看 `gateway.log` 中 `restore-tunnel` 错误体 |
| 部署提示镜像不匹配 / V0 门禁失败 | 落到了平台默认镜像（缺 torch） | 使用 `--image compshareImage-1t1vuerl80np` 或按模板重新部署 |
| 重启后跑的是旧工作流 | `/start.d/YYZS_qi_dong.sh` 指向 `/workspace/ComfyUI` | 重新执行部署命令安装自启接管脚本，确认本 workdir `qi_dong.sh` 已写入 `/start.d` |
| 3090 长序列 OOM | cuda backend 与 triton 冲突 | 确认由 `h3_launcher.py` 启动（禁用 cuda backend + triton + `--vram-headroom 3`），勿直接 `python3 main.py` |
| 出片花屏或画面异常 | 工作流被手工改写或跳步 | 使用 7 条作者工作流原版 JSON，仅通过 API 注入 L1 控件与时长 |
| 多工作流同时提交 | 3090 单卡显存与队列竞争 | 串行提交，勿并发跑验收 |
| `mangosteen status` 显示 `not_ready` | 权重首载或隧道端口错位 | 等待首次装载（最多 900s）；核对远端 `8188` 与 `mangosteen status` 远端端口一致 |

---

## 8. 相关文档

- [`MANGOSTEEN-COMFYUI-REPLICA-DESIGN.md`](MANGOSTEEN-COMFYUI-REPLICA-DESIGN.md) —— 内嵌替换架构、军规落点、隔离设计与真机验证记录
- [`MINIMAX-H3-WORKFLOW-PARAMETERS.md`](MINIMAX-H3-WORKFLOW-PARAMETERS.md) —— 7 条工作流 286 个可调控件归档与 5/10/15s 修改指引
- [`MINIMAX-H3-REPLICA-TECHNICAL-ARCHIVE.md`](MINIMAX-H3-REPLICA-TECHNICAL-ARCHIVE.md) —— 源镜像实地核查、18 插件 commit、权重清单与一键脚本手册
- [`COMMANDS.md`](COMMANDS.md) —— 编译、测试、部署常用指令
