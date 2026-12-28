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

**1. 配置云凭证**

```bash
mangosteen config init     # 生成配置模板
mangosteen config path     # 查看配置文件位置
```

在配置中填入云服务商凭证（以优云智算为例）：

```toml
[providers.compshare]
driver = "compshare"
enabled = true
secret = { env = "COMPSHARE_PRIVATE_KEY" }

[providers.compshare.options]
public_key = "your-accesskey-id"
region = "cn-wlcb"
zone = "cn-wlcb-01"
image_id = "compshareImage-xxxx"   # 控制台「镜像」页复制
charge_type = "Postpay"            # 按量计费：关机不收费
gpu_types = "4090,5090"
```

凭证支持 `{ env = "MY_TOKEN" }`、`{ file = "/run/secrets/tok" }`、`{ inline = "xxx" }` 三种写法，不会在 `config show` 中明文回显。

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
