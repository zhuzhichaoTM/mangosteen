# Mangosteen（山竹）

> 云端大模型部署客户端 —— **自动选择租赁多家云厂商GPU算力资源，最优化选择GPU节点，自动化部署开源大模型**

Mangosteen 专注于解决本地资源不足的问题。你只需要说"我要跑这个模型"，它会自动：
- 评估模型所需的 GPU 资源
- 从多家云厂商中选择最优的 GPU 节点（价格、延迟、可用性、硬件四维打分）
- 在该节点上自动化部署开源大模型（支持 llama.cpp / Strata / vLLM / ComfyUI 四类引擎）
- 通过 SSH 隧道将推理服务映射到本地 OpenAI 兼容接口

上层应用始终只面对一个 OpenAI 兼容接口。

```
$ mangosteen deploy qwen2.5-7b --context 8192
✓ 部署完成：qwen2.5-7b-instruct (云端算力 · AutoDL)
  云上实例正在计费，用完请执行 `mangosteen stop <部署ID>`
  落位形态   全部层驻显存（GPU 全量卸载）
  上下文     8192
  资源占用   权重 4.36 GiB + KV 0.44 GiB + 计算缓冲 0.19 GiB + 开销 0.39 GiB = 5.38 GiB
  OpenAI 入口 http://127.0.0.1:11516/v1
```

---

## 快速开始

### 1. 安装

**一键安装（自动识别操作系统与 CPU 架构，下载、校验 SHA-256、配置 PATH 并初始化）**：

macOS / Linux / Windows（Git Bash 或 WSL）统一使用同一条命令（实测可直接执行的 CDN 链接）：

```bash
curl -fsSL https://fastly.jsdelivr.net/gh/zhuzhichaoTM/mangosteen@v0.2.1/install.sh | bash
```

> Windows 用户请先安装 [Git Bash](https://git-scm.com/downloads) 或 [WSL](https://learn.microsoft.com/windows/wsl/install)，然后在 Git Bash / WSL 终端中执行上面的命令；不再提供 PowerShell 安装脚本。

若需实时跟随 `main` 分支，或网络可直连 GitHub Raw，可使用：

```bash
# 实时跟随 main（实测内容与仓库一致）
curl -fsSL https://gh-proxy.com/https://raw.githubusercontent.com/zhuzhichaoTM/mangosteen/main/install.sh | bash
# 官方源（国内部分网络不可达）
curl -fsSL https://raw.githubusercontent.com/zhuzhichaoTM/mangosteen/main/install.sh | bash
```

> 为什么不用 `blob` 链接：`https://github.com/zhuzhichaoTM/mangosteen/blob/main/install.sh` 返回的是 **HTML 网页**（`text/html`，约 290 KB），只能用于浏览器查看/手动下载，直接 `| bash` 会报错；`github.com/.../raw/main/install.sh` 会 302 重定向到 `raw.githubusercontent.com`，同样受网络限制。jsDelivr 直接返回仓库原始脚本（`application/x-sh`），实测 SHA-256 与仓库文件完全一致。注意 jsDelivr 对已存在的 `@main` 和被强制更新过的 `@v0.2.0` 缓存不会立即失效，因此主推新 tag `@v0.2.1`（无缓存滞后；程序版本仍为 0.2.0）；备用：`https://gcore.jsdelivr.net/gh/zhuzhichaoTM/mangosteen@v0.2.1/install.sh`、`https://gh-proxy.com/https://raw.githubusercontent.com/zhuzhichaoTM/mangosteen/main/install.sh`。

默认安装到 `~/.local/bin`（Windows 在 Git Bash / WSL 下同为 `$HOME/.local/bin`），可用 `MANGOSTEEN_INSTALL_DIR` 指定目录、`MANGOSTEEN_VERSION=v0.2.0` 固定版本、`MANGOSTEEN_RELEASE_BASE` 指定下载镜像。脚本会自动探测 Release 下载源：优先官方 `github.com/.../releases/download`，不可达时自动回退到 `gh-proxy.com` 镜像，并对每个源执行 SHA-256 校验（GitHub Release 资产会 302 到 `release-assets.githubusercontent.com`，部分网络可访问脚本 CDN 但无法连接该资产域名）。脚本会自动执行 `mangosteen config init`（已有配置时保留不覆盖）、**`mangosteen ui restart`（以新二进制刷新 UI/API 网关并恢复隧道）**与 `mangosteen doctor`。若 `/usr/local/bin` 已在 PATH 且可写，脚本还会建立软链接，使**当前已打开的终端**无需重启即可直接运行 `mangosteen`；否则执行 `source ~/.zshrc`（或重新打开终端）以刷新 PATH。

也可以手动从 Release 下载对应平台压缩包解压，把 `mangosteen` 放到 `PATH`：

| 平台 | 归档名 |
|------|--------|
| macOS (Intel) | `mangosteen-macos-x86_64.tar.gz` |
| macOS (Apple Silicon) | `mangosteen-macos-aarch64.tar.gz` |
| Linux (x86_64) | `mangosteen-linux-x86_64.tar.gz` |
| Linux (aarch64) | `mangosteen-linux-aarch64.tar.gz` |
| Windows (x86_64) | `mangosteen-windows-x86_64.zip` |

### 2. 安装并自检

```bash
mangosteen config init       # 生成配置模板
mangosteen doctor            # 环境自检（会告诉你还缺什么）
```

### 3. 配置云服务商凭证

配置文件位置（`mangosteen config path` 可查）：

| 平台 | 路径 |
|------|------|
| macOS | `~/Library/Application Support/mangosteen/config.toml` |
| Linux | `${XDG_CONFIG_HOME:-~/.config}/mangosteen/config.toml` |
| Windows | `%APPDATA%\mangosteen\config.toml` |

配置云服务商凭证（示例使用优云智算）：

```toml
[providers.compshare]
driver = "compshare"
enabled = true
display_name = "优云智算"
secret = { env = "COMPSHARE_PRIVATE_KEY" }

[providers.compshare.options]
public_key = "your-accesskey-id"
region = "cn-wlcb"
zone = "cn-wlcb-01"
image_id = "compshareImage-xxxx"   # 必填：从优云智算控制台「镜像」页复制镜像 ID
charge_type = "Postpay"            # 按量计费：关机不收费
gpu_types = "4090,5090"
max_gpu_count = "1"
```

**凭证三种写法**（都不会在 `config show` 里明文输出）：

```toml
secret = { env = "MY_TOKEN" }         # 从环境变量读（推荐）
secret = { file = "/run/secrets/tok" } # 从文件读
secret = { inline = "xxx" }            # 直接内联（仅调试用）
```

### 4. 部署

```bash
mangosteen deploy qwen2.5-7b-instruct --context 8192
```

然后就可以像用 OpenAI 一样用它：

```python
from openai import OpenAI

client = OpenAI(base_url="http://127.0.0.1:11516/v1", api_key="not-needed")
resp = client.chat.completions.create(
    model="auto",                       # "auto" = 用当前部署的模型
    messages=[{"role": "user", "content": "你好"}],
)
print(resp.choices[0].message.content)
```

---

### 6. 图形界面

```bash
mangosteen ui          # 启动控制台并自动打开浏览器
mangosteen ui --no-open  # 只起服务（SSH / 无桌面环境）
```

界面与 `serve` 跑在**同一个网关端口**上，因此前端调 `/api/*` 与 `/v1/*` 天然同源，
不需要 CORS，也没有额外的静态服务进程。四个页签各自独立：

| 页签 | 用途 |
|------|------|
| **对话** | 流式对话；回形针可附加文档（txt/md/csv/代码原生支持，docx/xlsx/pdf 走系统工具）；地球图标开启后消息里的 URL 会被抓取正文 |
| **部署** | 搜索模型仓库 → 下载 → 部署 → 停止/删除；云端部署会先弹窗列出**算力规格、资源需求、预估时价与总花费**，勾选确认后才创建实例 |
| **设备** | CPU / 内存实时曲线、加速卡、磁盘剩余、每个推理进程的 RSS |
| **设置** | 调度策略、本地推理参数、存储与云服务商开关（凭证只显示「是否已配置」，不回显原文） |

> 前端是**内嵌在二进制里的单文件 HTML**，不引 CDN、不引框架、没有构建步骤，
> 所以离线与内网环境也能正常使用，发布件仍约 1.1 MB。

---

## 支持模型与显卡规格

当前内置 **9 个 `default` 模型模板**，由 `crates/models/build.rs` 编译期自动发现；配套 **llama.cpp / Strata / vLLM / ComfyUI** 四类引擎插件。除 `minimax-h3`（ComfyUI 音视频工作流，豁免对话上下文）外，所有对话模型 **上下文窗口 ≥ 65536（64K 红线）**，并支持 OpenAI / Anthropic `tools + tool_choice=auto` Agent 工具调用、WorkBuddy 与 Claude Code 接入。

标识图例：`✅ 已验证`（真机部署并经网关实测）｜`⏳ 待续验`（模板与算力已就绪，尚待真机跑通）｜`⬜ 未验证`｜`⏸ 豁免`。

### 支持的多模型

| 模型 ID | 引擎 | 默认上下文（按显存自动扩展） | 显存 / 内存 / 磁盘 | 系统盘档位 | 关键能力 | 验证状态 |
|---|---|---|---|---|---|---|
| `qwen3-0.6b-vllm-smoke` | vLLM | 65536（YaRN 32K→64K） | 12 / 4 / 4 GiB | 100G | 64K 冒烟、Agent 工具调用、WorkBuddy / Claude | ✅ 已验证 |
| `qwen2.5-0.5b` | llama.cpp | 262144（YaRN 32K→256K） | 6 / 8 / 4.36 GiB | 100G | f16 KV、jinja、工具调用 | ✅ 已验证 |
| `qwen3.8-27b` | llama.cpp | 65536 | 21 / 40 / 40 GiB | 100G | 多模态、外置 MTP 投机解码、工具调用 | ✅ 已验证 |
| `qwen3.8-27b-uncensored` | llama.cpp | 65536 | 20 / 40 / 40 GiB | 100G | 多模态、内嵌 MTP 头、工具调用 | ✅ 已验证 |
| `qwen3.6-35b-a3b` | Strata | 65536 → 262144 | 24 / 32 / 40 GiB | 100G | 35B MoE 分层加载、视觉、工具调用 | ✅ 已验证 |
| `qwen4-35b-a3b` | Strata | 65536 → 262144 | 24 / 40 / 80 GiB | 139G | 35B MoE、aria2c 多连接预取 + `.done` 标记跳过 Strata 单连接下载、T2 预处理、工具调用 | ✅ 已验证 |
| `qwen3.8-flash-next-125b` | Strata | 65536 | 24 / 64 / 80 GiB | 139G | 125B MoE 双分片、视觉、工具调用 | ✅ 已验证 |
| `qwen4-35b-a3b-fp8` | vLLM | 131072 | 48 / 32 / 20 GiB（`/models` 外挂权重） | 100G | FP8 KV / indexer、工具调用、推理解析 | ⏳ 待续验 |
| `minimax-h3` | ComfyUI | 4096（占位，不适用对话上下文） | 24 / 64 / 10 GiB（`/models` 外挂权重） | 100G | 7 条作者工作流、音视频生成 | ⏸ 豁免 64K 红线 |

> 系统盘档位由模板 `resource_disk_bytes` 统一推导：默认 100G 盘中系统镜像与推理引擎依赖约占 50G，模型可用约 50G；超出部分按 39G 步长自动扩容（100G → 139G → 178G），仅在需要 139G 及以上时产生额外磁盘费用。平台只读共享卷 `/model`（同构 UPFS）由通用探测层在下载阶段前置校验：命中仓库即逐文件核验主权重与必需分片，直接读取 `/model` 实现零下载（Strata qwen4 建只读软链）；当前 9 个内置模型中 6 个可命中，未命中的 3 个自动回落 aria2c 下载。2026-12-27 已在 ¥0.700/h 的 RTX 3080TI 上用 `qwen3-0.6b-vllm-smoke` 完成真机验证：模型下载阶段仅 0.6s、本地模型目录 4.0K 无权重、无 aria2c/hf download 进程，64K 上下文与工具调用均 200；指令触发到模型可用共 13m29s（含首次冷启动安装 vLLM）。详见 [`docs/MODELS-AND-DEPLOYMENT-ARCHIVE.md`](docs/MODELS-AND-DEPLOYMENT-ARCHIVE.md) §5.5–§5.6。

### 可支持的 GPU 规格与验证标识

以下为优云智算（compshare）当前可选规格；显存不足 64K 门槛的卡由 `resource_vram_bytes → min_vram_bytes` 在选卡阶段直接排除，不静默降档。若 `--gpu-model` 点名的显卡不满足上下文所需显存/内存/磁盘，部署会**主动报错返回**（列出具体缺口、按价格升序的可行规格与 `--gpu-model` 重试命令），不会创建计费节点；请按提示重新选择支持该上下文的规格。所有规格均可选 100G 默认盘或按需扩容至 139G。

| GPU 型号 | 显存 | 规格（vCPU / 内存） | 参考时价 | 可承载模型（64K 起） | 已验证标识 |
|---|---|---|---|---|---|
| **RTX 3080Ti** | 12 GiB | 1x12c / 32g | ¥0.700/h（历史报价，当前以 `cloud cheapest` 为准） | `qwen3-0.6b-vllm-smoke` | ✅ **已验证** @ 64K（YaRN + Agent + WorkBuddy / Claude 全链路） |
| **RTX 3090** | 24 GiB | 1x16c / 64g | ¥1.130/h | 24 GiB 门槛、内存 40/64 GiB 的 Strata 模型：`qwen4-35b-a3b`、`qwen3.8-flash-next-125b`（均 139G） | ✅ **已验证** @ 64K（`qwen4-35b-a3b`、`qwen3.8-flash-next-125b`，含 WorkBuddy / Agent 工具调用） |
| **V100S** | 32 GiB | 1x10c / 64g | ¥1.340/h | llama.cpp / Strata 中显存门槛 ≤32 GiB 的模型；**vLLM 引擎黑名单排除**（CC 7.0 无内核） | ✅ **已验证** @ 64K / 256K（`qwen2.5-0.5b`、`qwen3.8-27b`） |
| **RTX 4090** | 24 GiB | 1x14c / 32g、1x16c / 64g | ¥2.030–2.250/h | 24 GiB 门槛模型：`qwen3.6-35b-a3b`、`qwen4-35b-a3b`（139G）、`qwen3.8-flash-next-125b`（139G） | ⏳ 139G 节点已创建成功，模型 Ready 待续验 |
| **RTX 4090-48G** | 48 GiB | 1x20c / 64g、1x16c / 96g | ¥3.270–3.610/h | 全部 8 个对话模型（含唯一满足 48 GiB 门槛的 `qwen4-35b-a3b-fp8`） | ✅ **已验证** @ 64K / 256K（`qwen3.8-27b-uncensored`、`qwen3.6-35b-a3b`） |
| **RTX 5090** | 32 GiB | 1x14c / 48g、1x16c / 96g | ¥3.960–4.550/h | 32 GiB 门槛模型（不含需 48 GiB 的 `qwen4-35b-a3b-fp8`） | ⬜ 未验证 |

> 历史测试卡 RTX 2080（11 GiB）曾完成 `qwen3-0.6b-vllm-smoke` 的 8K 冒烟闭环，但在 64K 红线后已被显存门槛排除；vLLM 0.31.0 另在引擎级排除 V100 / V100S / P40 / P100 / K80（CC ≤ 7.0，`torch 2.13+cu130` 无对应内核）。

### 已验证的模型 × 显卡组合

| 模型 | 已验证显卡 | 生效上下文 | 引擎 | 网关实测项 |
|---|---|---|---|---|
| `qwen3-0.6b-vllm-smoke` | RTX 3080Ti 12G | 65536 | vLLM | `/v1/models`、普通对话、60,014 prompt tokens 长输入、Agent 工具调用、`/v1/messages`、WorkBuddy / Claude 接入 ✅ |
| `qwen2.5-0.5b` | V100S 32G | 262144 | llama.cpp | chat / tools / anthropic 全 200，工具调用 `get_weather({"city":"北京"})` ✅ |
| `qwen3.8-27b` | V100S 32G | 65536 | llama.cpp | chat / tools / anthropic 全 200，工具调用正确 ✅ |
| `qwen3.8-27b-uncensored` | RTX 4090-48G | 65536 | llama.cpp | chat / tools / anthropic 全 200，工具调用正确 ✅ |
| `qwen3.6-35b-a3b` | RTX 4090-48G | 262144 | Strata | chat / tools / anthropic 全 200（1024 token 预算下工具调用正确）✅ |
| `qwen3.8-flash-next-125b` | RTX 3090 24G | 65536 | Strata | `/v1/models`、普通对话、Agent 工具调用（`get_weather({"city":"北京"})`）、WorkBuddy 接入 ✅ |
| `qwen4-35b-a3b` | RTX 3090 24G | 65536 | Strata | 会话质量评估 200、普通对话、Agent 工具调用（`get_weather({"city":"北京"})`）、WorkBuddy 接入 ✅ |

> `qwen4-35b-a3b` 慢下载优化：Strata 自管下载走 modelscope 单连接分块（无 aria2c 进程，实测 ~7 MB/s）；现由框架先用 `aria2c -x16 -s16` 从 hf-mirror 预取 3 个权重文件，按 Strata 格式写 `<file>.done`（`sha256 <hash>`），Strata 启动时直接复用本地权重、跳过重复下载，并提供进度上报与 SHA256 强校验。

逐模型所需权重文件、大小、SHA256 与本地落位见 [`docs/MODEL-FILES-MANIFEST.md`](docs/MODEL-FILES-MANIFEST.md)；用 [`scripts/download-models.sh`](scripts/download-models.sh) 可通过 aria2c 一键多连接预取（`./scripts/download-models.sh --list` 查看体积）。优云智算公共模型库 732 个仓库的功能归类与内置模板命中情况见 [`docs/COMPSHARE-MODEL-LIBRARY.md`](docs/COMPSHARE-MODEL-LIBRARY.md)（6/9 个内置模型命中只读卷 `/model`，部署时自动零下载复用）。

完整规格、模板契约、部署实现与排障记录见 [`docs/MODELS-AND-DEPLOYMENT-ARCHIVE.md`](docs/MODELS-AND-DEPLOYMENT-ARCHIVE.md)。

---

## 核心概念

### 云端算力选择

节点选择器对每个候选（服务商 × 规格）做四维归一化打分：

```
总分 = w_price·价格分 + w_latency·延迟分 + w_availability·可用性分 + w_hardware·硬件分
```

| 维度 | 归一化方式 |
|------|-----------|
| 价格 | 候选集内最低价为 1，其它按反比 |
| 延迟 | 最低延迟为 1；未探测到给中性 0.5 |
| 可用性 | 库存富余度 × 0.6 + 支持按量释放 × 0.2 + 有报价 × 0.2 |
| 硬件 | GPU 型号偏好系数 × 0.5 + 显存富余度 × 0.5 |

硬性约束（不满足直接淘汰）：最低显存、最低内存、最低磁盘、价格上限、服务商白名单、地域白名单、库存要求。

用 `--explain` 可以看到每个候选的明细：

```
$ mangosteen cloud pick --min-vram 24 --explain
★ autodl/RTX 4090 [cn-west-1] ¥2.380/h · 42ms · 24.0GiB │ 价格 1.00 延迟 1.00 可用 0.92 硬件 0.94 → 总分 0.9654
  ucloud/RTX 4090 [cn-east-2] ¥2.650/h · 78ms · 24.0GiB │ 价格 0.90 延迟 0.54 可用 0.92 硬件 0.94 → 总分 0.8123
```

### 三个"唯一"

| 唯一 | 含义 | 为什么 |
|------|------|--------|
| 唯一收口 | 所有操作经 API 网关 | 上层不感知算力来源；CLI/TUI 无法绕过调度直连引擎 |
| 唯一引擎 | 默认 llama.cpp，可经插件接入其它框架 | 同一套参数语义；新增框架不改调度主链路 |
| 唯一格式 | 不限格式，但标识类型 | 非 GGUF 是别的引擎要用的；不替用户决定格式 |

### 分层架构

```
┌─────────────────────────────────────────────────────┐
│ 用户交互层    mangosteen-cli                          │  CLI + 全屏 TUI
│               只与网关对话，禁止直连引擎/云厂商          │
└───────────────────────┬─────────────────────────────┘
                        │
┌───────────────────────▼─────────────────────────────┐
│ API 网关层    mangosteen-gateway                      │  系统唯一功能收口
│  ① HTTP 解析 / 路由 / 鉴权                            │
│  ② 统一协议适配  → OpenAI 兼容接口                    │
│  ③ 流式转发（SSE 直通）                               │
└──────────┬────────────────────────┬─────────────────┘
           │ 调用编排核心（评估/决策/部署/生命周期）
┌──────────▼────────────────────────────────────────────┐
│ 编排层        mangosteen-orchestration                │
│  ① 资源评估    → 显存/内存/算力够不够                  │
│  ② 调度决策    → 本地优先，必要时降级                  │
│  ③ 部署编排与运行生命周期（停止/恢复/回滚/探活）        │
└──────────┬────────────────────────┬─────────────────┘
           │                        │
┌──────────▼──────────┐  ┌──────────▼─────────────────┐
│ 算力执行  mangosteen-engine │  │ 节点供应 mangosteen-provider  │
│  引擎插件 / 进程运行时 / 远端执行 │  │  GPU 实例 CRUD / 节点连接  │
└──────────┬──────────┘  └──────────┬─────────────────┘
           │                        │
┌──────────▼────────────────────────▼─────────────────┐
│ 业务基础层    mangosteen-core                         │
│  GGUF/模型规格 / 台账 / 配置 / 下载量化 / 估算打分     │
├─────────────────────────────────────────────────────┤
│ 平台基础层    mangosteen-platform（唯一最底层）         │
│  路径/权限/进程/硬件/监控/SSH；OS 差异内联在各功能文件 cfg 分支   │
└─────────────────────────────────────────────────────┘
```

各层依赖只能自上而下，由 `cargo test -p mangosteen-cli --test layering` 强制校验。

---

## 命令一览

| 命令 | 作用 |
|------|------|
| `deploy <模型>` | 部署到云端GPU节点 |
| `run <模型>` | 部署并前台保持运行，Ctrl-C 优雅退出 |
| `stop <ID> \| --all` | 停止并释放资源 |
| `status` | 系统状态（配置 / 活跃部署） |
| `ps` | 列出全部部署记录 |
| `cloud providers/specs/pick/cheapest/instances/destroy` | 云端算力 |
| `config show/init/path/validate` | 配置管理 |
| `serve` | 只起 API 网关（多个终端协作时用） |
| `tui` | 全屏交互界面 |
| `doctor` | 环境自检 |

### 常用组合

```bash
# 登记模型
mangosteen models add ./qwen2.5-7b-q4_k_m.gguf   # 登记已有文件
mangosteen models pull Qwen/Qwen2.5-7B-GGUF/qwen2.5-7b-instruct-q4_k_m.gguf  # 下载模型并登记
mangosteen models search Qwen/Qwen2.5-7B-GGUF    # 搜索模型仓库
mangosteen models sources                        # 查看可用模型源

# 云端选点，看清打分依据（不创建实例、不产生费用）
mangosteen cloud pick --min-vram 24 --max-price 3.0 --explain

# 就要最便宜的：纯价格序（不受打分策略影响，同样不创建实例）
mangosteen cloud cheapest --min-vram 24

# 一步拿到「当前可用的最低价」机器（省钱档：自动跳过无货的卡型）
mangosteen cloud cheapest --create --yes --name mn-dev
# 用完销毁（裸实例不在部署台账里，不会被 stop/abort 自动回收）
mangosteen cloud destroy --instance compshare/uhost-xxxx --yes

# 一个终端部署，另一个终端只提供 API
mangosteen deploy qwen2.5-7b &
mangosteen ui start --port 8080
```

---

## 配置

配置文件位置（`mangosteen config path` 可查）：

| 平台 | 路径 |
|------|------|
| macOS | `~/Library/Application Support/mangosteen/config.toml` |
| Linux | `${XDG_CONFIG_HOME:-~/.config}/mangosteen/config.toml` |
| Windows | `%APPDATA%\mangosteen\config.toml` |

关键片段：

```toml
[gateway]
port = 11516                # 默认值
host = "127.0.0.1"
require_api_key = false

[scheduler]
max_fallbacks = 2                     # 降级重试上限
max_price_per_hour = 5.0              # 云端价格上限（元/小时）

[scheduler.weights]
price = 40                            # 四维相对权重，不必加和为 1
latency = 15
availability = 30
hardware = 15

[storage]
models_dir = "~/Library/Application Support/mangosteen/models"
cache_dir = "~/Library/Caches/mangosteen"
verify_hash = false                   # 登记时是否立即算 SHA-256（大文件很慢）
allowed_read_roots = []               # 额外授权访问的目录

# 当前唯一内置、已验证的 GPU 供应商：优云智算（UCloud RPC 形态）
# 其它厂商暂不内置（配置 profile 可动态接入，见下文「服务商 API 改版」）
# 凭证两段：公钥放 options，私钥放 secret
[providers.compshare]
driver = "compshare"
enabled = true
display_name = "优云智算"
secret = { env = "COMPSHARE_PRIVATE_KEY" }

[providers.compshare.options]
public_key = "your-accesskey-id"
region = "cn-wlcb"
zone = "cn-wlcb-01"
image_id = "compshareImage-xxxx"   # 必填：从优云智算控制台「镜像」页复制镜像 ID
charge_type = "Postpay"            # 按量计费：关机不收费
gpu_types = "4090,5090"
max_gpu_count = "1"
```

**凭证三种写法**（都不会在 `config show` 里明文输出）：

```toml
secret = { env = "MY_TOKEN" }         # 从环境变量读（推荐）
secret = { file = "/run/secrets/tok" } # 从文件读
secret = { inline = "xxx" }            # 直接内联（仅调试用）
```

#### 为什么优云智算要单独一个 `driver`

它的开放接口是 **UCloud RPC 形态**，与其它服务商的 REST 形态有四处根本差异：

| 维度 | 常见 REST 服务商 | 优云智算 |
|------|------------------|----------|
| 端点 | 每个动作一个路径 | 全部 `POST https://api.compshare.cn` |
| 动作区分 | HTTP 方法 + 路径 | 表单参数 `Action=...` |
| 认证 | 请求头 Token | 参数 `PublicKey` + `Signature`（SHA1 签名） |
| 成功判定 | HTTP 2xx | HTTP 2xx **且** `RetCode == 0` |

签名无法用 profile 的字段映射表达，所以由 `mangosteen-provider/src/compshare` 提供专用驱动。
驱动替你处理了厂商的三个硬限制：**创建前强制查库存**、**销毁前必须先关机**、
**状态并发锁（10 分钟 TTL）**。上层调用方式与其他服务商完全一致。

### 服务商 API 改版怎么办

不用等新版本。在配置里覆盖 profile 即可：

```toml
[providers.mycloud]
driver = "mycloud"
enabled = true
secret = { env = "MYCLOUD_TOKEN" }

[providers.mycloud.profile]
name = "mycloud"
display_name = "我的算力平台"
[providers.mycloud.profile.endpoints]
base_url = "https://api.mycloud.example"
list_specs = "/v1/gpu/specs"          # ← 厂商改了就改这里
# ...
```

这条配置路径**不需要改代码、不需要重新编译**；核对完成的厂商才会进入
内置模板清单（当前为空，唯一受支持的 `compshare` 走专用驱动）。

---

## 资源评估是怎么算的

一次云端部署占用的显存/内存由四块构成：

```
总需求 = 权重 + KV Cache + 计算缓冲 + 运行时开销
```

| 组成 | 决定因素 | 典型值（7B Q4_K_M, 8K ctx） |
|------|----------|---------------------------|
| 权重 | 参数量 × 量化位宽（有实测文件时以实测为准） | 4.36 GiB |
| KV Cache | 层数 × KV头数 × head_dim × 上下文 × KV精度 | 0.44 GiB |
| 计算缓冲 | 批大小 × 隐藏维度 | 0.19 GiB |
| 运行时开销 | CUDA context / Metal / 线程栈 | 0.06–0.39 GiB |

**为什么单独算 KV Cache**：消费级显卡上真正卡人的往往是它。
GQA 模型（如 Qwen2.5，28 heads / 4 KV heads）在 32K 上下文只需 ~1.7 GiB；
而不带 GQA 的老模型（如 Llama-2-7B，32 heads / 32 KV heads）8K 就要 4 GiB。
只看"参数量 × 2"会算错一个数量级。

**量化自动降档**：显存放不下时，先降 KV 精度（f16 → q8_0 → q4_0），
再考虑部分卸载，最后才考虑 CPU。每一步都会在 `warnings` 里说明。

---

## 故障处理

### 部署失败了，怎么知道原因

每次部署都会落台账（`state.json`），失败原因在里面：

```bash
mangosteen ps                          # 看状态
mangosteen status                      # 看活跃部署
```

云端日志在 `<日志目录>/engine-<端口>.log`，错误消息里会给出完整路径。

### 云端实例忘了关

```bash
mangosteen ps                    # 找出来
mangosteen stop <部署ID>          # 停掉
mangosteen stop --all --yes      # 或者全停
mangosteen cloud instances       # 只看云端实例
```

台账是**每次状态变更立即落盘**的，进程重启也不会丢——这是为了避免忘记关机导致持续扣费。

### 端口被占用

```bash
mangosteen stop --all            # 清理残留进程
```

或改配置 `gateway.port`。

---

## 开发

```bash
cargo build --workspace            # 构建
cargo test --workspace             # 全部测试（含 e2e 与架构约束校验）
cargo test -p mangosteen-cli --test layering   # 只跑架构约束
```

### 代码结构

```
crates/
├── platform              第五层·唯一最底层：OS 差异 + 通用基础（不依赖任何自家 crate）
│   ├── fs.rs             原子写 + 权限 + 磁盘空间（文件内 #[cfg(unix/windows)]）
│   ├── paths.rs          XDG / Library / AppData
│   ├── process.rs        子进程 + 信号 + 僵尸回收
│   ├── docconv.rs        富文档转换工具选择
│   ├── hardware.rs       nvidia-smi / system_profiler / /proc / WMI
│   ├── resmon.rs         资源采样
│   ├── ssh.rs            SSH / askpass
│   ├── remote.rs         SSH 远端执行底座（engine 与 provider 共用）
│   ├── curl.rs           curl 参数统一构造（禁重定向 / 跟随重定向两套）
│   ├── error.rs          跨层统一错误 MnError
│   ├── json_store.rs     JSON 台账原子落盘
│   └── time.rs / privacy.rs / identity.rs / guard.rs / extract.rs / transport.rs
├── core                  第五层·业务基础：领域类型 + 纯算法 + 跨层契约
│   ├── model.rs          GGUF 规格、量化格式
│   ├── gguf.rs           GGUF 解析
│   ├── hardware.rs       硬件画像（转发 platform）
│   ├── estimate.rs       资源估算（纯函数）
│   ├── plan.rs           部署方案（本地/云端 + EngineLaunchConfig）
│   ├── cloud.rs          多云统一抽象 + ProviderDriver 接口
│   ├── policy.rs         四维打分
│   ├── config.rs         配置模型 + InferenceEngine 枚举（引擎知识）
│   ├── openai.rs         OpenAI 协议结构
│   ├── state.rs          部署台账
│   ├── download.rs       模型下载 / 校验 / 多格式识别
│   ├── quantize.rs       量化
│   └── net.rs            隧道/端口映射模型
├── models                第五层·内置模型模板库（与 core 平级）
│   └── src/              声明式模板 + 自动发现 + ModelDeploySpec 解析
├── session               第一层：会话持久化（不感知算力来源）
├── cli                   第一层：CLI + TUI（只调用 gateway）
├── webui                 第一层：单文件 Web 控制台资源
├── gateway               第二层：HTTP 服务、路由、OpenAI 协议（唯一收口）
│   ├── http/             解析 / 路由 / handlers / 流式转发
│   ├── gateway.rs        装配（GatewayBuilder）与编排核心的类型别名
│   └── protocol.rs       协议规范化
├── orchestration         第三层：评估 / 决策 / 节点配置 / 部署编排 / 生命周期
│   ├── assess.rs         资源评估
│   ├── scheduler.rs      云端候选打分
│   ├── runtime.rs        编排核心状态、Orchestrator 类型与子模块组装
│   ├── deploy.rs         部署准备与阶段编排（按 EngineRegistry::by_name 选插件）
│   ├── evaluate.rs       本地 / 远端 / 粗估评估入口
│   ├── provision.rs      云端启动配置与实例创建
│   ├── lifecycle.rs      停止 / 恢复 / 中止 / 关停
│   ├── query.rs          状态、活跃后端与监控查询
│   ├── preview.rs        无副作用部署预览
│   ├── validate.rs       会话验证
│   └── cloud.rs          云端规格、选点与裸实例操作
├── engine                第四层·执行：引擎插件 + 节点级引擎生命周期
│   ├── plugin.rs         EnginePlugin trait + 静态注册（BUILTIN_REGISTRATIONS）
│   ├── llama_cpp.rs      llama.cpp 插件
│   ├── strata.rs         Strata 插件
│   ├── vllm.rs           vLLM 插件
│   ├── node.rs           节点级引擎生命周期（configure/download/start/stop/探活）
│   └── remote.rs         远端引擎执行 re-export
└── provider              第四层·供应：GPU 节点供给（不运行模型，与 engine 平级）
    ├── registry.rs       驱动注册表（ProviderRegistration 静态清单）
    ├── drivers/          通用 REST 驱动 + curl 传输 + profile 模板
    ├── orchestrator.rs   实例生命周期与收尾
    └── compshare/        优云智算（UCloud RPC 形态）专用驱动
```

> 引擎插件注册表内置 **4 个**：llama.cpp + Strata + vLLM + ComfyUI（MiniMax-H3 音视频
> 工作流复刻，详见 [`docs/MINIMAX-H3-USAGE.md`](docs/MINIMAX-H3-USAGE.md)）。
> Ollama / SGLang / TensorRT-LLM 仅作配置与台账兼容（Ollama 插件已移除，本地推理
> 需用户自行启动外部服务；SGLang/TensorRT-LLM 未适配，选中会被明确拒绝）。

* [`docs/DESIGN.md`](docs/DESIGN.md) —— 系统架构、模块接口、数据结构、决策流程
* [`docs/VERSUS-OLLAMA.md`](docs/VERSUS-OLLAMA.md) —— 与 Ollama 的差异化分析
* [`docs/MINIMAX-H3-USAGE.md`](docs/MINIMAX-H3-USAGE.md) —— MiniMax-H3 ComfyUI 使用说明（一键部署、本地端口映射、工作流与运维）
* [`docs/MANGOSTEEN-COMFYUI-REPLICA-DESIGN.md`](docs/MANGOSTEEN-COMFYUI-REPLICA-DESIGN.md) —— ComfyUI 内嵌替换最终设计方案与 3090 实绩
* [`docs/MINIMAX-H3-WORKFLOW-PARAMETERS.md`](docs/MINIMAX-H3-WORKFLOW-PARAMETERS.md) —— 7 条作者工作流可调参数归档
* [`docs/MINIMAX-H3-REPLICA-TECHNICAL-ARCHIVE.md`](docs/MINIMAX-H3-REPLICA-TECHNICAL-ARCHIVE.md) —— 源镜像核查与一键复刻技术档案

---

## 产品边界

Mangosteen 是**个人级桌面客户端**，明确不做：

* 集群管理、多租户、分布式推理（企业级能力）
* Agent 框架（只提供部署与推理 API，上层应用自带）
* 未经核对的云厂商内置模板（通过配置 profile 动态接入）

云端优化目标为 RTX 4090 / 5090 等消费级显卡实例；其它硬件仅做扩展兼容。

---

## 许可

Apache-2.0

---

## 免责声明

**本程序提供的AI大模型部署功能仅用于技术研究与合法娱乐，严禁用于任何违反法律法规、侵犯他人肖像权、名誉权及其他合法权益的行为。用户使用本程序时，应确保已获得相关主体的明确授权，对内容的合法性、真实性负责。因用户不当使用本程序导致的任何法律纠纷、民事赔偿或行政处罚，均由用户自行承担，本程序开发者及运营方不承担任何责任。本程序仅提供技术工具，不对用户生成内容的用途及后果负责。请用户遵守《中华人民共和国网络安全法》《中华人民共和国民法典》等相关法律法规，合理合规使用本功能。**
