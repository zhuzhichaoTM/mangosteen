# Mangosteen（山竹）

> 个人级大模型部署客户端：**本地算力优先，本地不够时自动挑选云端 GPU 节点，一键部署并暴露 OpenAI 兼容接口**。

你只需说「我要跑这个模型」，Mangosteen 会自动评估资源需求、比价选点、拉起推理引擎，并通过 SSH 隧道把服务映射到本地 `http://127.0.0.1:11516/v1`。上层应用始终只面对一个 OpenAI 兼容入口。

## 特性

- **自动选点**：按价格 / 延迟 / 可用性 / 硬件四维打分挑选 GPU 规格，支持 `--explain` 查看打分明细；当前内置优云智算（compshare），其它厂商可通过配置 profile 接入
- **多引擎多模型**：内置 llama.cpp、Strata、vLLM、ComfyUI、audio-service 五类引擎插件与 15 个模型模板（8 个对话 LLM + 3 个图像 + 3 个音频 + 1 个视频）；对话模型默认 ≥ 64K 上下文，支持 Agent 工具调用与 WorkBuddy / Claude Code 接入
- **零下载复用**：自动探测云主机只读共享卷 `/model`，命中权重即直接加载，无需重复下载
- **本地优先 + 云端补位**：本地跑得动就用本地，跑不动再按需租卡，按量计费、关机不收费
- **开箱即用**：内置单文件 Web 控制台（`mangosteen ui`）与 CLI / TUI；前端内嵌于二进制，离线可用

## 安装

macOS / Linux / Windows（Git Bash 或 WSL）统一一条命令，**默认安装最新 Release**，后续发版无需更换下载指令：

```bash
curl -fsSL https://fastly.jsdelivr.net/gh/zhuzhichaoTM/mangosteen@main/install.sh | bash
```

备用：实时跟随 `main` 分支（脚本原文，不改写 URL，无 CDN 缓存滞后）：

```bash
curl -fsSL https://ghproxy.net/https://raw.githubusercontent.com/zhuzhichaoTM/mangosteen/main/install.sh | bash
```

> **不要用 `gh.catmak.name` 获取 `install.sh` 本体**：该代理会改写脚本文本中的 GitHub URL（注入 `https://127.0.0.1:12080/https://`）并缓存旧版，直接 `| bash` 会导致所有下载源拼接错误（HTTP 000 / 403 / 404）。`gh.catmak.name` 仅用于脚本内部下载 Release 二进制压缩包，不受文本改写影响。脚本本身也已加入 URL 清洗兜底。

脚本默认动态解析 GitHub 最新 Release（API 限流时自动改用 `releases/latest` 重定向兜底，不内置任何写死版本号），按实测稳定性与速率优先选择镜像：`gh.catmak.name` → `ghproxy.net` → `gh-proxy.com` → 官方 `github.com` 兜底；低速源会自动跳过，校验 SHA-256 后安装，国内网络无需额外参数。

下载时显示实时进度条、候选源序号、文件大小与平均速率（非 TTY 或日志重定向时自动静默）。可用环境变量：`MANGOSTEEN_VERSION=<tag>` 锁定指定版本（例如 `v0.2.7`，默认 `latest` 始终下载最新），`MANGOSTEEN_RELEASE_BASE=<镜像前缀>` 自定义 Release 下载源（拼接规则为 `${BASE}/${TAG}/${ASSET}`），`MANGOSTEEN_INSTALL_DIR` 指定安装目录，`MANGOSTEEN_NO_PROGRESS=1` 关闭下载进度条。

Windows 用户请先安装 [Git Bash](https://git-scm.com/downloads) 或 [WSL](https://learn.microsoft.com/windows/wsl/install)，再在其中执行。脚本自动识别平台与架构、校验 SHA-256、配置 PATH、刷新 UI 网关并运行 `mangosteen doctor`。也可从 [Releases](https://github.com/zhuzhichaoTM/mangosteen/releases) 手动下载对应平台压缩包。

## 快速开始

**1. 注册云厂商并配置密钥**

1. 注册并登录[优云智算（compshare）控制台](https://passport.compshare.cn/register?referral_code=D7ulbLWjdVHCJ0gNwdFxoa)，在「访问管理 / API 密钥」创建 **AccessKey ID（公钥）** 与 **AccessKey Secret（私钥，仅显示一次）**。
2. 用 CLI 写入密钥（私钥加密落盘，公钥写入配置并自动启用厂商）：

   ```bash
   mangosteen cloud key compshare --secret <AccessKey Secret> --public-key <AccessKey ID>
   ```

**2. 自检并部署**

```bash
mangosteen doctor
mangosteen deploy qwen2.5-0.5b
```

**3. 调用模型**（与 OpenAI API 兼容）

```python
from openai import OpenAI

client = OpenAI(base_url="http://127.0.0.1:11516/v1", api_key="not-needed")
resp = client.chat.completions.create(
    model="auto",  # 当前部署的模型
    messages=[{"role": "user", "content": "你好"}],
)
print(resp.choices[0].message.content)
```

**4. 对接 WorkBuddy / Claude Code**

部署成功后，把已就绪的模型一键接入外部 AI 客户端（仅连接 Ready + Active 的模型）：

```bash
mangosteen connect agent workbuddy   # 写入 WorkBuddy 自定义模型配置
mangosteen connect agent claude      # 写入 Claude Code 的 ~/.claude/settings.json
```

重启 WorkBuddy / Claude Code 即可选用 Mangosteen 部署的模型；加 `--print` 可预览将写入的配置。

**5. 用完及时停止云端实例**，避免持续计费：

```bash
mangosteen stop <部署ID>       # 或 mangosteen stop --all --yes
```

## 常用命令

| 命令 | 说明 |
|------|------|
| `deploy <模型>` / `run <模型>` | 部署模型 / 部署并前台保持运行 |
| `stop <ID>` / `stop --all` | 停止部署并释放云端资源 |
| `status` / `ps` | 查看活跃部署 / 全部部署台账 |
| `ui` | 启动 Web 控制台并打开浏览器（`--no-open` 仅起服务）；含「对话」「部署」「设备」「设置」页签 |
| `serve` / `tui` | 只启动 API 网关 / 全屏交互界面 |
| `cloud pick --explain` | 查看选点打分明细（不创建实例） |
| `cloud cheapest --min-vram 24` | 查询满足显存要求的最低价规格 |
| `models search` / `models pull` / `models sources` / `models add` | 搜索模型源、下载与登记本地模型文件 |
| `connect agent workbuddy` / `connect agent claude` | 把已就绪模型接入 WorkBuddy / Claude Code |
| `doctor` / `config` | 环境自检 / 配置管理 |

云端部署前会展示预估时价并要求确认，避免误开计费实例。

完整命令见 [`docs/COMMANDS.md`](docs/COMMANDS.md)，上手流程见 [`docs/FIRST-USE.md`](docs/FIRST-USE.md)。

## 架构

分层依赖自上而下，由 `cargo test -p mangosteen-cli --test layering` 强制校验：

```
cli / webui / session      交互层（只与网关对话）
        ↓
gateway                    HTTP 服务、路由、OpenAI 协议（唯一收口）
        ↓
orchestration              资源评估、调度决策、部署与生命周期
        ↓
engine / provider          推理引擎插件 / GPU 节点供给
        ↓
core / models              领域模型、估算打分、内置模型模板
        ↓
platform                   操作系统差异与基础能力（最底层）
```

源码位于 `crates/`，详细设计见 [`docs/DESIGN.md`](docs/DESIGN.md)。

## 文档

- [使用指南](docs/USAGE.md) · [命令全集](docs/COMMANDS.md) · [首次使用](docs/FIRST-USE.md)
- [架构设计](docs/DESIGN.md) · [MiniMax-H3 音视频工作流](docs/MINIMAX-H3-USAGE.md)
- [模型与部署档案](docs/MODELS-AND-DEPLOYMENT-ARCHIVE.md) · [模型权重清单](docs/MODEL-FILES-MANIFEST.md) · [公共模型库](docs/COMPSHARE-MODEL-LIBRARY.md)
- [更新日志](docs/CHANGELOG.md)

## 开发

```bash
cargo build --workspace
cargo test --workspace
cargo test -p mangosteen-cli --test layering   # 分层依赖约束
```

发布构建脚本见 [`scripts/BUILD.md`](scripts/BUILD.md)。

## 产品边界

Mangosteen 是个人级桌面客户端，不做集群管理、多租户、分布式推理，也不内置 Agent 框架（只提供部署与推理 API）。云端优化目标为 RTX 4090 / 5090 等消费级显卡实例。

## 许可

Apache-2.0

## 免责声明

**本程序提供的AI大模型部署功能仅用于技术研究与合法娱乐，严禁用于任何违反法律法规、侵犯他人肖像权、名誉权及其他合法权益的行为。用户使用本程序时，应确保已获得相关主体的明确授权，对内容的合法性、真实性负责。因用户不当使用本程序导致的任何法律纠纷、民事赔偿或行政处罚，均由用户自行承担，本程序开发者及运营方不承担任何责任。本程序仅提供技术工具，不对用户生成内容的用途及后果负责。请用户遵守《中华人民共和国网络安全法》《中华人民共和国民法典》等相关法律法规，合理合规使用本功能。**

---

## 附录：已支持模型验证列表

内置 15 个模型模板（编译期自动发现），除 `minimax-h3` 与 6 个图像/音频媒体模型豁免外，8 个对话模型均满足 ≥ 64K 上下文。显卡报价为优云智算（compshare）参考时价，实时价格以 `mangosteen cloud cheapest` 为准。

| 模型 ID | 能力 | 引擎 | 上下文 | 已验证显卡（参考时价） | 验证状态与真机测试记录 |
|---|---|---|---|---|---|
| `qwen3-0.6b-vllm-smoke` | 轻量对话 / Agent 工具调用（vLLM 冒烟） | vLLM | 65536 | RTX 3080Ti 12G（¥0.700/h） | ✅ `/v1/models`、普通对话、60,014 prompt tokens 长输入、Agent 工具调用、`/v1/messages`、WorkBuddy / Claude 接入；零下载复用 0.6s、端到端 13m29s |
| `qwen2.5-0.5b` | 轻量对话 / Agent 工具调用 | llama.cpp | 262144 | V100S 32G（¥1.340/h） | ✅ chat / tools / anthropic 全 200，工具调用 `get_weather({"city":"北京"})` |
| `qwen3.8-27b` | 对话 / Agent 工具调用 | llama.cpp | 65536 | V100S 32G（¥1.340/h） | ✅ chat / tools / anthropic 全 200，工具调用正确 |
| `qwen3.8-27b-uncensored` | 对话 / Agent 工具调用（无审查变体） | llama.cpp | 65536 | RTX 4090-48G（¥3.270–3.610/h） | ✅ chat / tools / anthropic 全 200，工具调用正确 |
| `qwen3.6-35b-a3b` | 对话 / Agent 工具调用（MoE） | Strata | 65536 → 262144 | RTX 4090-48G（¥3.270–3.610/h） | ✅ chat / tools / anthropic 全 200（1024 token 预算下工具调用正确） |
| `qwen4-35b-a3b` | 对话 / 会话质量评估 / Agent 工具调用 | Strata | 65536 → 262144 | RTX 3090 24G（¥1.130/h，139G 盘） | ✅ 会话质量评估 200、普通对话、Agent 工具调用、WorkBuddy 接入；aria2c 预取权重跳过重复下载 |
| `qwen3.8-flash-next-125b` | 对话 / Agent 工具调用（MoE 大模型） | Strata | 65536 | RTX 3090 24G（¥1.130/h，139G 盘） | ✅ `/v1/models`、普通对话、Agent 工具调用、WorkBuddy 接入 |
| `qwen4-35b-a3b-fp8` | 对话 / Agent 工具调用（FP8 量化） | vLLM | 131072 | RTX 4090-48G（¥3.270–3.610/h） | ✅ 已验证；FP8 KV / indexer、工具调用 |
| `minimax-h3` | 视频生成（7 条作者工作流） | ComfyUI | 4096（占位，豁免） | RTX 4090-48G（¥3.270–3.610/h）、RTX 4090 24G（¥2.030–2.250/h）、RTX 3090 24G（¥1.130/h） | ✅ 已验证；音视频生成、独立目录 `ComfyUI` / 远端 8188 / `venv-h3` |
| `sdxl-base` | 文生图 / 图生图（SDXL 生态基座，支持 LoRA / ControlNet） | ComfyUI | —（豁免） | RTX 4090 24G（¥2.030–2.250/h） | ✅ `/v1/images/generations` → `GET /v1/images/{id}/content` 出 PNG 与 `X-AIGC-Generated: 1` 校验；独立目录 `ComfyUI-sdxl` / 8189 / `venv-sdxl` |
| `z-image-turbo` | 8~9 步高速中文文生图（中文文字渲染） | ComfyUI | —（豁免） | RTX 4090 24G（¥2.030–2.250/h） | ✅ 官方少步出图工作流、PNG 与 AIGC 标识校验；独立目录 `ComfyUI-zimage` / 8190 / `venv-zimage` |
| `qwen-image-edit-2511` | 中文指令改图 / 局部重绘 | ComfyUI | —（豁免） | RTX 4090 24G（¥2.030–2.250/h） | ✅ 中文指令改图（`first_frame` + `edit_mode=edit`）、PNG 与 AIGC 标识校验；独立目录 `ComfyUI-qwen-edit` / 8191 / `venv-qwen-edit` |
| `kokoro-82m` | 轻量多语种 TTS（CPU 兜底） | audio-service | —（豁免） | 已真机部署（显卡未记录） | ✅ `/v1/audio/speech` 合成 WAV（非静音 RMS、AIGC 标识）；`audio-runtime` + `audio-models/8001` / 8001 / `venv-audio-8001` |
| `whisper-large-v3-turbo` | 多语种 ASR / 翻译 | audio-service | —（豁免） | 已真机部署（显卡未记录） | ✅ `/v1/audio/transcriptions` 转写 JSON；`audio-runtime` + `audio-models/8002` / 8002 / `venv-audio-8002` |
| `cosyvoice3-0.5b` | 零样本音色克隆 TTS（3 秒参考音频、流式 PCM） | audio-service | —（豁免） | 已真机部署（显卡未记录） | ✅ 音色注册→合成→删除闭环、克隆与流式 PCM 全部通过；`cosyvoice3-runtime` + `cosyvoice3-models/8003` / 8003 / `venv-audio-8003` |

> 其他可选规格：RTX 5090 32G（¥3.960–4.550/h，未验证）。显存不足 64K 门槛的卡在选卡阶段直接排除（含历史测试卡 RTX 2080 11G）；vLLM 0.31.0 在引擎级排除 V100 / V100S / P40 / P100 / K80（CC ≤ 7.0，无对应内核）。15 个内置模型（8 个对话 LLM + 6 个图像/音频模型 + 1 个视频模型）中 12 个命中只读卷 `/model` 实现零下载；6 个媒体模型全部复用 `/model` 只读共享卷，并通过内嵌 `deploy-bundle.tar.gz`（SHA256 强校验 + SSH stdin 上传）一键部署，7 条路径各自独立目录、独立 venv、独立远端端口，同节点可共存。

**媒体接口与能力测试**：网关统一收口 OpenAI 风格接口 `/v1/images/generations`、`GET /v1/images/{id}/content`、`/v1/audio/speech`、`/v1/audio/transcriptions`、`/v1/audio/translations`；请求头 `x-model` 或 body `model` 指定模型，本地隧道端口按活跃部署全局唯一分配，所有生成与合成响应统一附 `X-AIGC-Generated: 1` 显式标识（《人工智能生成合成内容标识办法》）。统一能力测试（覆盖 6 个模型，仅标准库）：

```bash
python3 scripts/one-click-media/test_media_capabilities.py \
  --base http://127.0.0.1:11516/v1 \
  --api-key-file "$HOME/Library/Application Support/mangosteen/gateway.key" \
  --save-dir /tmp/mangosteen-media-samples
```

完整规格、模板契约与排障记录见 [`docs/MODELS-AND-DEPLOYMENT-ARCHIVE.md`](docs/MODELS-AND-DEPLOYMENT-ARCHIVE.md)，权重清单见 [`docs/MODEL-FILES-MANIFEST.md`](docs/MODEL-FILES-MANIFEST.md)，复刻源脚本与隔离细节见 [`scripts/one-click-media/README.md`](scripts/one-click-media/README.md)，方案与场景分析见 [`docs/IMAGE-AND-AUDIO-EXPANSION-PLAN.md`](docs/IMAGE-AND-AUDIO-EXPANSION-PLAN.md)。
