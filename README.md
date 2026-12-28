# Mangosteen（山竹）

> 个人级大模型部署客户端：**本地算力优先，本地不够时自动挑选云端 GPU 节点，一键部署并暴露 OpenAI 兼容接口**。

你只需说「我要跑这个模型」，Mangosteen 会自动评估资源需求、比价选点、拉起推理引擎，并通过 SSH 隧道把服务映射到本地 `http://127.0.0.1:11516/v1`。上层应用始终只面对一个 OpenAI 兼容入口。

## 特性

- **自动选点**：按价格 / 延迟 / 可用性 / 硬件四维打分挑选 GPU 规格，支持 `--explain` 查看打分明细；当前内置优云智算（compshare），其它厂商可通过配置 profile 接入
- **多引擎多模型**：内置 llama.cpp、Strata、vLLM、ComfyUI 四类引擎插件与 9 个模型模板；对话模型默认 ≥ 64K 上下文，支持 Agent 工具调用与 WorkBuddy / Claude Code 接入
- **零下载复用**：自动探测云主机只读共享卷 `/model`，命中权重即直接加载，无需重复下载
- **本地优先 + 云端补位**：本地跑得动就用本地，跑不动再按需租卡，按量计费、关机不收费
- **开箱即用**：内置单文件 Web 控制台（`mangosteen ui`）与 CLI / TUI；前端内嵌于二进制，离线可用

## 安装

macOS / Linux / Windows（Git Bash 或 WSL）统一一条命令：

```bash
curl -fsSL https://fastly.jsdelivr.net/gh/zhuzhichaoTM/mangosteen@v0.2.1/install.sh | bash
```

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
| `ui` | 启动 Web 控制台并打开浏览器（`--no-open` 仅起服务） |
| `serve` / `tui` | 只启动 API 网关 / 全屏交互界面 |
| `cloud pick --explain` | 查看选点打分明细（不创建实例） |
| `cloud cheapest --min-vram 24` | 查询满足显存要求的最低价规格 |
| `models search/pull/add` | 搜索、下载、登记本地模型文件 |
| `connect agent workbuddy` / `connect agent claude` | 把已就绪模型接入 WorkBuddy / Claude Code |
| `doctor` / `config` | 环境自检 / 配置管理 |

完整命令见 [`docs/COMMANDS.md`](docs/COMMANDS.md)，上手流程见 [`docs/FIRST-USE.md`](docs/FIRST-USE.md)。

## 架构（UML 4+1 视图）

### 用例视图（Use Case）

参与者：终端用户、CLI / Web 控制台、外部 AI 客户端（WorkBuddy、Claude Code、OpenAI SDK）。

| 用例 | 流程 |
|------|------|
| 安装与自检 | 一键安装 → `mangosteen doctor`（硬件、配置、端口、云厂商、网关密钥 5 项全 OK） |
| 配置云凭证 | 注册优云智算 → `mangosteen cloud key` 写入 AccessKey，自动启用厂商 |
| 选点预览 | `cloud pick --explain` / `cloud cheapest`（不创建实例、不计费） |
| 部署模型 | `deploy <模型>` → 评估 → 选点 → 配置 → 下载 → 启动 → SSH 隧道 → 就绪 |
| 推理调用 | 通过 `http://127.0.0.1:11516/v1` 使用 OpenAI / Anthropic 协议、流式与 Agent 工具调用 |
| 接入外部客户端 | `connect agent workbuddy` / `connect agent claude` 写入客户端配置 |
| 生命周期管理 | `ui` / `serve` / `status` / `ps` / `stop`（台账即时落盘，避免忘关计费） |

### 逻辑视图（Logical）

五层静态结构，依赖严格自上而下，`platform` 为唯一最底层：

```
cli / webui / session      交互层（只与网关对话，不直连引擎/厂商）
        ↓
gateway                    HTTP 服务、路由、OpenAI / Anthropic 协议（唯一收口）
        ↓
orchestration              资源评估、调度决策、部署编排、生命周期
        ↓
engine / provider          引擎插件（llama.cpp / Strata / vLLM / ComfyUI） / GPU 节点供给
        ↓
core / models              领域契约、估算打分、内置模型模板
        ↓
platform                   路径/进程/硬件/SSH/监控等 OS 适配（#[cfg] 内联）
```

`engine` 与 `provider` 平级独立，由 `orchestration` 串联；分层约束由 `cargo test -p mangosteen-cli --test layering` 强制校验。

### 进程视图（Process）

网关进程（8 worker 线程池，监听 11516）统一接收 CLI / 前端 / 外部客户端请求，编排层驱动部署状态机；后台线程 `runprobe`（5s 探活 + 隧道自愈）、`sshmon`（20s 刷新登录信息）、`cloudmon`（5s 采集实例指标）维护运行态，部署阶段与状态即时落盘 `state.json`。

```
CLI / WebUI / WorkBuddy / Claude ──HTTP /v1/* & /api/*──▶ 网关进程 (127.0.0.1:11516)
                                                        │ SSE 流式转发 · 部署状态机 · 台账落盘
                                                        ▼
                                               SSH 隧道（本地端口 → 云端引擎端口）
                                                        ▼
                                              云端节点：推理引擎进程
```

部署阶段：`评估 → 选点 → 节点配置 → 模型下载 → 启动引擎 → 隧道 → Ready`；状态机 `Planned → Provisioning → Ready → Stopped → Destroyed`（含 `Failed` 与探测自愈放行）。

### 开发视图（Development）

| 模块 | 职责 |
|------|------|
| `crates/cli` / `webui` / `session` | 命令行、内嵌单文件 HTML 控制台、会话持久化 |
| `crates/gateway` | HTTP 服务、协议适配、54 条路由 |
| `crates/orchestration` | 评估、调度、部署编排、生命周期 |
| `crates/engine` / `provider` | 引擎插件与运行时 / 云厂商驱动与 SSH 隧道 |
| `crates/core` / `models` / `platform` | 领域契约与纯算法 / 声明式内置模板（编译期自动发现）/ OS 适配 |
| `scripts/` | 跨平台 Release 构建、模型权重预取 |

### 物理视图（Physical）

```
本地（macOS / Linux / Windows Git Bash·WSL）
  ├─ mangosteen 二进制 + 内嵌 WebUI（~/.local/bin）
  ├─ 配置、secrets/cloud-*、gateway.key、部署台账 state.json
  └─ 127.0.0.1:11516（OpenAI 入口 /v1，控制台 /）
        │  SSH 隧道（ExitOnForwardFailure + 保活 + 自动重建）
        ▼
云端 GPU 节点（优云智算 compshare，按量计费）
  ├─ 100G / 139G 系统盘 + 推理引擎 + 模型权重
  ├─ 只读共享卷 /model（命中即零下载）
  └─ 推理引擎进程（监听节点本地端口）
```

详细设计见 [`docs/DESIGN.md`](docs/DESIGN.md)。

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

内置 9 个模型模板（编译期自动发现），除 `minimax-h3` 豁免外对话模型均满足 ≥ 64K 上下文。显卡报价为优云智算（compshare）参考时价，实时价格以 `mangosteen cloud cheapest` 为准。

| 模型 ID | 引擎 | 上下文 | 已验证显卡（参考时价） | 验证状态与真机测试记录 |
|---|---|---|---|---|
| `qwen3-0.6b-vllm-smoke` | vLLM | 65536 | RTX 3080Ti 12G（¥0.700/h） | ✅ `/v1/models`、普通对话、60,014 prompt tokens 长输入、Agent 工具调用、`/v1/messages`、WorkBuddy / Claude 接入；零下载复用 0.6s、端到端 13m29s |
| `qwen2.5-0.5b` | llama.cpp | 262144 | V100S 32G（¥1.340/h） | ✅ chat / tools / anthropic 全 200，工具调用 `get_weather({"city":"北京"})` |
| `qwen3.8-27b` | llama.cpp | 65536 | V100S 32G（¥1.340/h） | ✅ chat / tools / anthropic 全 200，工具调用正确 |
| `qwen3.8-27b-uncensored` | llama.cpp | 65536 | RTX 4090-48G（¥3.270–3.610/h） | ✅ chat / tools / anthropic 全 200，工具调用正确 |
| `qwen3.6-35b-a3b` | Strata | 65536 → 262144 | RTX 4090-48G（¥3.270–3.610/h） | ✅ chat / tools / anthropic 全 200（1024 token 预算下工具调用正确） |
| `qwen4-35b-a3b` | Strata | 65536 → 262144 | RTX 3090 24G（¥1.130/h，139G 盘） | ✅ 会话质量评估 200、普通对话、Agent 工具调用、WorkBuddy 接入；aria2c 预取权重跳过重复下载 |
| `qwen3.8-flash-next-125b` | Strata | 65536 | RTX 3090 24G（¥1.130/h，139G 盘） | ✅ `/v1/models`、普通对话、Agent 工具调用、WorkBuddy 接入 |
| `qwen4-35b-a3b-fp8` | vLLM | 131072 | —（需 ≥ 48 GiB，如 RTX 4090-48G） | ⏳ 待续验；FP8 KV / indexer、工具调用 |
| `minimax-h3` | ComfyUI | 4096（占位） | — | ⏸ 豁免 64K 红线；7 条作者工作流、音视频生成 |

> 其他可选规格：RTX 4090 24G（¥2.030–2.250/h，139G 节点已创建待续验）、RTX 5090 32G（¥3.960–4.550/h，未验证）。显存不足 64K 门槛的卡在选卡阶段直接排除（含历史测试卡 RTX 2080 11G）；vLLM 0.31.0 在引擎级排除 V100 / V100S / P40 / P100 / K80（CC ≤ 7.0，无对应内核）。9 个内置模型中 6 个命中只读卷 `/model` 实现零下载。完整规格、模板契约与排障记录见 [`docs/MODELS-AND-DEPLOYMENT-ARCHIVE.md`](docs/MODELS-AND-DEPLOYMENT-ARCHIVE.md)，权重清单见 [`docs/MODEL-FILES-MANIFEST.md`](docs/MODEL-FILES-MANIFEST.md)。
