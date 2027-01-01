# Mangosteen 编译、测试、构建与部署常用指令

> 本文汇总 Mangosteen 仓库下编译构建、测试执行、版本更新与大模型部署的常用指令，供开发者与用户快速参考。

---

## 一、编译构建（本地开发）

| 指令 | 说明 |
|------|------|
| `cargo build --workspace` | 调试构建全部工作区（快速校验编译） |
| `cargo build --release --workspace` | 发布构建全部工作区 |
| `cargo build --release -p mangosteen-cli` | 仅构建 CLI 可执行文件（发布件安装常用） |
| `cargo build --release --workspace --target x86_64-pc-windows-msvc` | 跨平台构建（需安装对应 target） |
| `cargo fmt --all -- --check` | 代码格式检查（CI 第一步，必须过） |
| `cargo clippy --workspace --all-targets -- -D warnings` | 静态检查（CI 第二步，零警告） |
| `./scripts/build-macos.sh` | macOS 双架构发布构建（macOS 宿主机） |
| `./scripts/build-all.sh` | macOS + Windows 全平台发布构建（macOS + Docker） |

**版本号**：`Cargo.toml` `[workspace.package] version = "0.2.5"`（对应 tag `v0.2.7`），需改版本时直接改该行，其余 crate 继承 `version.workspace = true`。

**输出路径**：`target/release/mangosteen`（发布件）。

---

## 二、测试执行

| 指令 | 说明 |
|------|------|
| `cargo test --workspace` | 全量测试（含单测、集成测试、架构约束） |
| `cargo test --workspace --no-fail-fast` | 全量测试不快速失败（CI 等价） |
| `cargo test -p mangosteen-cli --test layering -- --nocapture` | 架构分层约束单独跑（必须过，否则上层代码泄漏） |
| `cargo test -p mangosteen-core -p mangosteen-cli` | 仅跑 core 与 cli 测试 |
| `cargo test -p mangosteen-engine` | 引擎插件与节点级引擎生命周期测试（含 strata_*） |

---

## 三、更新版本与发布

**用户安装命令恒定不变**（默认下载最新 Release，发版无需更换指令，也不要在 `install.sh` 中内置回退版本号）：

```bash
curl -fsSL https://fastly.jsdelivr.net/gh/zhuzhichaoTM/mangosteen@main/install.sh | bash
```

1. 改 `Cargo.toml` 的 `version = "0.2.5"` 为新版本，并更新 `docs/CHANGELOG.md`；**不要修改 `install.sh` 的版本号或 README 安装命令**（脚本通过 GitHub API / `releases/latest` 重定向动态解析最新 tag）；
2. `cargo fmt --all -- --check` + `cargo clippy --workspace --all-targets -- -D warnings`；
3. `cargo test --workspace` 与 `cargo test -p mangosteen-cli --test layering -- --nocapture` 全绿；
4. 本地 `./scripts/build-release.sh --all-native` 生成 macOS 双架构包，或用 `cargo build --release -p mangosteen-cli` 产物 `target/release/mangosteen`；
5. 打 tag 并推送触发 `.github/workflows/release.yml` 全量构建五平台并发布 GitHub Release（每包附 `.sha256`）：

```bash
git tag -a v0.2.8 -m "Mangosteen v0.2.8"
git push origin main --follow-tags
```

---

## 四、部署大模型（日常操作）

### 4.1 前置：配置云服务商凭证

```bash
mangosteen config init              # 初始化配置文件（~/Library/Application Support/mangosteen/config.toml）
mangosteen cloud key compshare --secret      # 输入 AccessKey Secret（不回显）
mangosteen cloud key compshare --public-key AK_xxxx
mangosteen doctor                   # 环境自检，全部应通过
```

### 4.2 选点

```bash
mangosteen cloud cheapest --min-vram 1      # 最便宜节点
mangosteen cloud cheapest --min-vram 8 --json
mangosteen cloud pick --max-price 1.5 --explain   # 四维打分选点
```

### 4.3 部署模型

```bash
mangosteen deploy qwen2.5-0.5b --gpu-model V100S --watch   # 推荐新手，带进度
mangosteen deploy qwen2.5-0.5b --gpu-model 3080TI --max-price 1.0 --watch
mangosteen deploy qwen2.5-0.5b --device dev-001 --template default   # 指定自定义节点
mangosteen deploy qwen2.5-0.5b --context 16384 --watch   # 调整上下文
mangosteen deploy qwen2.5-0.5b --gpu-model V100S --alias qwen-05b --watch   # API 别名
mangosteen deploy qwen2.5-0.5b --gpu-model V100S --idle-timeout 10m --ttl 4h --watch  # 闲置止损覆写
```

部署成功后通过 `http://127.0.0.1:<本地端口>/v1` 调用（端口由 `status` 显示）。

#### MiniMax-H3 ComfyUI 一键复刻（专属镜像 + 3090）

```bash
mangosteen deploy minimax-h3 --gpu-model RTX3090 --accept --duration 5 --watch
mangosteen deploy minimax-h3 --gpu-model RTX3090 --accept --duration 10 --watch
mangosteen deploy minimax-h3 --gpu-model RTX3090 --image compshareImage-1t1vuerl80np --accept --duration 5 --watch
```

模板已锁定专属镜像 `compshareImage-1t1vuerl80np`，远端固定 8188；部署成功后网关自动经 SSH 23 建立
`127.0.0.1:<本地端口> → 远端 8188` 映射，浏览器打开 `http://127.0.0.1:<本地端口>/`（详见
[`MINIMAX-H3-USAGE.md`](MINIMAX-H3-USAGE.md)）。

### 4.4 管理部署与实例

```bash
mangosteen status                    # 查看网关与部署状态（ready/active）
mangosteen status --cost             # 查看自动关机倒计时、云端硬上限与已计费上界
mangosteen hold dep-xxx --minutes 30 # 临时推迟自动关机 30 分钟（并同步延长云端定时关机）
mangosteen hold dep-xxx --off        # 显式关闭该部署自动止损（不推荐，需手动 stop）
mangosteen stop dep-xxx-qwen2.5-0.5b --yes   # 停止单个部署
mangosteen stop --all --yes          # 停止全部活跃部署（停止计费，保留实例）

mangosteen cloud instances list      # 查看云端实例（含已关机）
mangosteen cloud instances start compshare/uhost-xxxx   # 开机
mangosteen cloud instances stop compshare/uhost-xxxx    # 关机
mangosteen cloud instances destroy compshare/uhost-xxxx --yes   # 删除实例（彻底停止计费）
```

#### 闲置算力自动止损（默认开启，策略实现在 `crates/core/src/monitor.rs`）

- 默认约 **10 分钟**无真实业务请求即自动 `stop()`（停进程 → 关隧道 → 关实例，停止 GPU 计费），媒体类默认 30 分钟；
- 云端定时关机硬上限默认 **4 小时**，有真实活跃时自动限频续期；即使本机网关退出/休眠，云端也会到期关机；
- 评测与长任务可用 `--idle-timeout 30m --ttl 8h` 或 `mangosteen hold <部署ID> --minutes 30` 临时放宽；
- 全局参数在 `config.toml` 的 `[cost_guard]` 段调整（全部字段有默认值，旧配置无需修改）；
- `mangosteen status --cost` 可查看倒计时与按预算价估算的费用上界。

### 4.5 Web UI

```bash
mangosteen ui start                  # 启动 Web 控制台（自动打开浏览器）
mangosteen ui start --no-open        # 只起服务，不打开浏览器（SSH/容器环境）
mangosteen ui status                 # 查看网关状态
mangosteen ui stop                   # 停止网关
```

### 4.6 其他

```bash
mangosteen version                   # 查看版本
mangosteen help                      # 顶层帮助；mangosteen help <命令> 查子命令帮助
mangosteen models list               # 列出模型配置模板
mangosteen models add <模型> --slot <槽位> --file <文件>   # 新增模板
mangosteen config show               # 显示配置（密钥已脱敏）
mangosteen config path               # 显示配置文件路径
```

---

## 五、安全红线（用户强制）

- 同一时刻只允许 1 台 GPU 实例运行；压测选型每小时 < 1 元，优先最低价有货规格；
- 测试严禁写真实配置：种子写入必须用注入的 `ConfigStore`；
- 密钥绝不回显原文，只写用户本机配置（`cloud key` 命令）；
- 远程节点部署后 root 密码/密钥 SSH 登录即禁，所有下载/安装在 deploy 账号下通过 su 提权完成，避免 root 长期暴露。
