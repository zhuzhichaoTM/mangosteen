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

当前内置云厂商为[优云智算（compshare）](https://passport.compshare.cn/register?referral_code=D7ulbLWjdVHCJ0gNwdFxoa)（注册送试用额度，首次充值 5~10 元即可创建 GPU 实例）：

1. 注册并登录[优云智算控制台](https://console.compshare.cn/)，在「访问管理 / API 密钥」创建 **AccessKey ID（公钥）** 与 **AccessKey Secret（私钥，仅显示一次）**。
2. 生成配置模板（已内置 `compshare` 段与默认镜像，如需更换镜像可在 `[providers.compshare.options]` 中填 `image_id`，从控制台「云服务器 → 创建实例 → 镜像」复制）：

   ```bash
   mangosteen config init     # 生成配置模板
   mangosteen config path     # 查看配置文件位置
   ```

3. 用 CLI 写入密钥（私钥加密落盘，公钥写入配置并自动启用该厂商）：

   ```bash
   mangosteen cloud key compshare --secret <AccessKey Secret> --public-key <AccessKey ID>
   ```

4. 自检，确认 5 项全部 `OK` 即可开始部署：

   ```bash
   mangosteen doctor
   ```

   ```
   [OK  ] 硬件采集
   [OK  ] 配置合法性
   [OK  ] 网关端口
   [OK  ] 云服务商      compshare 已配置成功
   [OK  ] 网关密钥
   ✓ 全部检查通过，可以开始部署
   ```

> 也可直接在配置文件中写 `secret = { env = "COMPSHARE_PRIVATE_KEY" }`（另支持 `{ file = "..." }`、`{ inline = "..." }`），均不会在 `config show` 中明文回显。完整步骤见 [`docs/FIRST-USE.md`](docs/FIRST-USE.md)。

**2. 自检并部署**

```bash
mangosteen doctor
mangosteen deploy qwen2.5-0.5b --context 8192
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

**4. 用完及时停止云端实例**，避免持续计费：

```bash
mangosteen stop <部署ID>       # 或 mangosteen stop --all --yes
```

## 常用命令

| 命令 | 说明 |
|------|------|
| `deploy <模型>` / `run <模型>` | 部署模型 / 部署并前台保持运行 |
| `stop <ID> \| --all` | 停止部署并释放云端资源 |
| `status` / `ps` | 查看活跃部署 / 全部部署台账 |
| `ui` | 启动 Web 控制台并打开浏览器（`--no-open` 仅起服务） |
| `serve` / `tui` | 只启动 API 网关 / 全屏交互界面 |
| `cloud pick --explain` | 查看选点打分明细（不创建实例） |
| `cloud cheapest --min-vram 24` | 查询满足显存要求的最低价规格 |
| `models search/pull/add` | 搜索、下载、登记本地模型文件 |
| `doctor` / `config` | 环境自检 / 配置管理 |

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

## 附录：已验证模型 × 显卡价格与真机记录

优云智算（compshare）可选 GPU 规格与参考时价（实时价格以 `mangosteen cloud cheapest` 为准；显存不足 64K 门槛的卡在选卡阶段直接排除，不静默降档）：

| GPU 型号 | 显存 | 规格（vCPU / 内存） | 参考时价 | 可承载模型（64K 起） | 验证状态 |
|---|---|---|---|---|---|
| **RTX 3080Ti** | 12 GiB | 1x12c / 32g | ¥0.700/h | `qwen3-0.6b-vllm-smoke` | ✅ 已验证 @ 64K |
| **RTX 3090** | 24 GiB | 1x16c / 64g | ¥1.130/h | `qwen4-35b-a3b`、`qwen3.8-flash-next-125b`（139G） | ✅ 已验证 @ 64K |
| **V100S** | 32 GiB | 1x10c / 64g | ¥1.340/h | llama.cpp / Strata 中显存门槛 ≤32 GiB 的模型（vLLM 黑名单排除） | ✅ 已验证 @ 64K / 256K |
| **RTX 4090** | 24 GiB | 1x14c / 32g、1x16c / 64g | ¥2.030–2.250/h | `qwen3.6-35b-a3b`、`qwen4-35b-a3b`、`qwen3.8-flash-next-125b` | ⏳ 139G 节点已创建，模型 Ready 待续验 |
| **RTX 4090-48G** | 48 GiB | 1x20c / 64g、1x16c / 96g | ¥3.270–3.610/h | 全部 8 个对话模型（含 `qwen4-35b-a3b-fp8`） | ✅ 已验证 @ 64K / 256K |
| **RTX 5090** | 32 GiB | 1x14c / 48g、1x16c / 96g | ¥3.960–4.550/h | 32 GiB 门槛模型（不含需 48 GiB 的 `qwen4-35b-a3b-fp8`） | ⬜ 未验证 |

> 历史测试卡 RTX 2080（11 GiB）曾完成 `qwen3-0.6b-vllm-smoke` 的 8K 冒烟闭环，64K 红线后已被显存门槛排除；vLLM 0.31.0 在引擎级排除 V100 / V100S / P40 / P100 / K80（CC ≤ 7.0，无对应内核）。

### 真机测试记录

| 模型 | 已验证显卡 | 生效上下文 | 引擎 | 网关实测项 |
|---|---|---|---|---|
| `qwen3-0.6b-vllm-smoke` | RTX 3080Ti 12G | 65536 | vLLM | `/v1/models`、普通对话、60,014 prompt tokens 长输入、Agent 工具调用、`/v1/messages`、WorkBuddy / Claude 接入 ✅ |
| `qwen2.5-0.5b` | V100S 32G | 262144 | llama.cpp | chat / tools / anthropic 全 200，工具调用 `get_weather({"city":"北京"})` ✅ |
| `qwen3.8-27b` | V100S 32G | 65536 | llama.cpp | chat / tools / anthropic 全 200，工具调用正确 ✅ |
| `qwen3.8-27b-uncensored` | RTX 4090-48G | 65536 | llama.cpp | chat / tools / anthropic 全 200，工具调用正确 ✅ |
| `qwen3.6-35b-a3b` | RTX 4090-48G | 262144 | Strata | chat / tools / anthropic 全 200（1024 token 预算下工具调用正确）✅ |
| `qwen3.8-flash-next-125b` | RTX 3090 24G | 65536 | Strata | `/v1/models`、普通对话、Agent 工具调用、WorkBuddy 接入 ✅ |
| `qwen4-35b-a3b` | RTX 3090 24G | 65536 | Strata | 会话质量评估 200、普通对话、Agent 工具调用、WorkBuddy 接入 ✅ |

- **零下载复用**：2026-12-27 在 ¥0.700/h 的 RTX 3080Ti 上用 `qwen3-0.6b-vllm-smoke` 完成真机验证——模型下载阶段 0.6s、本地模型目录 4.0K 无权重，64K 上下文与工具调用均 200；指令触发到模型可用共 13m29s（含首次冷启动安装 vLLM）。9 个内置模型中 6 个命中只读卷 `/model`。
- **下载提速**：`qwen4-35b-a3b` 由框架先用 `aria2c -x16 -s16` 从 hf-mirror 预取权重并写 `.done` 标记，Strata 启动时直接复用本地权重、跳过重复下载。
- 完整规格、模板契约、部署实现与排障记录见 [`docs/MODELS-AND-DEPLOYMENT-ARCHIVE.md`](docs/MODELS-AND-DEPLOYMENT-ARCHIVE.md)；权重文件与本地落位见 [`docs/MODEL-FILES-MANIFEST.md`](docs/MODEL-FILES-MANIFEST.md)。
