# Mangosteen 本地大模型接入 Claude Code 配置指导方案

> 适用环境：macOS / Windows / Linux，Mangosteen 0.2.0 网关（Anthropic Messages API 兼容，云端 GPU 后端）
> 编写日期：2026-12-04 · 网关已支持 `/v1/messages` 流式 + 工具调用，`connect agent claude` 一键写入

---

## 0. 当前环境核对

| 项目 | 说明 |
|------|------|
| 网关入口 | `http://127.0.0.1:11516`（Anthropic 兼容端点 `/v1/messages`） |
| 在线模型 | `connect` 只取**部署成功且运行中（ready + active）**的模型；多模型时用 `--model <id>` 指定，未指定则取第一个可连接模型 |
| API Key | `~/Library/Application Support/mangosteen/gateway.key`（macOS）/ `%APPDATA%\mangosteen\gateway.key`（Windows）/ `~/.config/mangosteen/gateway.key`（Linux） |
| 鉴权方式 | `x-api-key: <key>` 或 `Authorization: Bearer <key>`（Claude Code 默认发 `x-api-key`） |
| 工具调用 | ✅ 支持 OpenAI `tools` 参数的完整互转（Bash/Read/Write/Edit/Glob/Grep 等） |
| 流式 | ✅ `stream:true` 返回标准 Anthropic SSE 事件序列 |
| Claude Code 配置 | `~/.claude/settings.json` 的 `env` 块 |

---

## 1. 方案总览

```
┌──────────────┐  Anthropic 协议  ┌──────────────────────┐  SSH 隧道  ┌────────────────┐
│ Claude Code  │ ───────────────▶ │ Mangosteen 网关       │ ─────────▶ │ 云端 GPU 实例   │
│ (本机已安装) │  x-api-key +     │ 127.0.0.1:11516/v1    │ 11435→8080 │ llama-server   │
│              │ ◀─────────────── │ /v1/messages 流式+工具│ ◀───────── │ 部署的开源模型  │
└──────────────┘  Anthropic SSE   └──────────────────────┘            └────────────────┘
```

两条接入路径：

| 路径 | 适用 | 操作量 |
|------|------|--------|
| A. 一键 `mangosteen connect agent claude` | Claude Code 用户（推荐） | 一条命令 |
| B. 手动配置（settings.json / 环境变量） | 临时 / CI / 多版本共存 | 手动填 4 个变量 |

---

## 2. 路径 A：一键接入 Claude Code（推荐）

### 2.1 前置检查

```bash
mangosteen status        # 期望模型 ready / 健康就绪
```

网关未运行时：`mangosteen ui start`。

### 2.2 一键连接

```bash
mangosteen connect agent claude
```

命令自动完成：

1. 从部署台账取**部署成功且运行中（ready + active）**的模型作为主模型（多模型时用 `--model <id>` 指定）；
2. 把 `ANTHROPIC_BASE_URL` / `ANTHROPIC_AUTH_TOKEN` / `ANTHROPIC_MODEL` /
   `ANTHROPIC_SMALL_FAST_MODEL` 写入 `~/.claude/settings.json` 的 `env` 块；
3. 写前自动备份（`settings.json.bak-<时间戳>`），0600 原子写；
4. 仅改 `env` 块 4 个键，`permissions` / `apiKeyHelper` 等其它设置原样保留。

**选项：**

| 选项 | 作用 |
|------|------|
| `--print` | 只打印将写入的 JSON，不落盘 |
| `--model <id>` | 只连接指定模型（必须是 ready + active） |
| `--force` | 既有 settings.json 解析失败/顶层非对象时，备份后重建 |
| `--json` | 机器可读输出 |
| `--quiet` | 抑制 banner |

### 2.3 生效与验证

1. **新开一个终端**（或重启 Claude Code）使 env 生效；
2. 运行 `claude`；
3. 发送：`请读取当前目录的 README 并总结`（触发 Read 工具）、`运行 ls 看看有哪些文件`（触发 Bash 工具）。能流式返回并正确调用工具即接入完成。

---

## 3. 路径 B：手动配置

### 3.1 写 `~/.claude/settings.json`

```json
{
  "env": {
    "ANTHROPIC_BASE_URL": "http://127.0.0.1:11516",
    "ANTHROPIC_AUTH_TOKEN": "<gateway.key 内容>",
    "ANTHROPIC_MODEL": "<模型 ID>",
    "ANTHROPIC_SMALL_FAST_MODEL": "<模型 ID>"
  }
}
```

> `ANTHROPIC_BASE_URL` 填裸 origin（不带 `/v1`），Claude Code 会自行拼接 `/v1/messages`。

### 3.2 临时用环境变量（不落盘）

```bash
export ANTHROPIC_BASE_URL=http://127.0.0.1:11516
export ANTHROPIC_AUTH_TOKEN=$(cat ~/Library/Application\ Support/mangosteen/gateway.key)
export ANTHROPIC_MODEL=<模型 ID>
export ANTHROPIC_SMALL_FAST_MODEL=<模型 ID>
claude
```

### 3.3 参数速查

| 参数 | 值 | 备注 |
|------|-----|------|
| `ANTHROPIC_BASE_URL` | `http://127.0.0.1:11516` | 裸 origin，不带 `/v1` |
| `ANTHROPIC_AUTH_TOKEN` | gateway.key 内容 | 只填 Key 本身 |
| `ANTHROPIC_MODEL` | `/v1/models` 返回的 ID | 大小写敏感 |
| `ANTHROPIC_SMALL_FAST_MODEL` | 同上 | 单模型网关填同一个 |
| 上下文窗口 | 部署默认 8192 | 长任务重部署时 `--context 16384` |

---

## 4. 实施计划

| 阶段 | 内容 | 验收标准 |
|------|------|----------|
| 0 前置检查 | `mangosteen status` | 模型 ready |
| 1 一键接入 | `mangosteen connect agent claude` | 输出已写入 + 备份路径 |
| 2 生效验证 | 新终端 → `claude` → 发测试消息 | 流式回复 |
| 3 能力验证 | 触发 Read / Bash 工具 | 工具调用成功 |
| 4 成本固化 | 用完 `mangosteen stop --all --yes` | 计费归零 |

---

## 5. 安全与成本红线

- 🔑 密钥不回显、不外传：只存本机文件与本地客户端配置，严禁贴入群聊 / 公开网页 / 提交 Git。
- 💰 同时刻仅 1 台 GPU 实例；压测选型 < 1 元 / 小时；**测完就停**（忘记停约 ¥27 / 天）。
- 📝 测试种子写入只用注入的 ConfigStore，不写真实配置。

---

## 6. 故障排查

| 现象 | 原因 | 处理 |
|------|------|------|
| connect 报「无法连接 127.0.0.1」 | 网关未启动 | `mangosteen ui start` 后重试 |
| connect 报「解析 settings.json 失败」 | 文件被手动改坏 | 检查内容，或 `--force`（自动备份） |
| 401 / 密钥无效 | key 填错或带了 Bearer 前缀 | 重新复制 gateway.key，只填 Key 本身 |
| 模型 400 未在快照中 | 模型名不匹配且无回退 | 用 `/v1/models` 的准确 ID；`claude-*` 名会自动回退 |
| 流式无输出 / 空回复 | 网关未就绪或上游异常 | 看网关日志 `~/.config/mangosteen/logs/gateway.log` |
| 工具调用不生效 | 模型不支持或上下文太小 | 用支持工具调用的模型；`--context 16384` 重部署 |
| 写入后不生效 | 未重启 Claude Code | 新开终端或重启 |

**回滚**：`cp ~/.claude/settings.json.bak-<时间戳> ~/.claude/settings.json` 并重启 Claude Code。

---

## 7. 附录：一键自检

```bash
mangosteen status
KEY=$(cat ~/Library/Application\ Support/mangosteen/gateway.key)
curl -s http://127.0.0.1:11516/v1/models -H "x-api-key: $KEY"
# 流式自检：应看到 event: message_start / content_block_delta / message_stop
curl -N -X POST http://127.0.0.1:11516/v1/messages \
  -H "x-api-key: $KEY" -H "Content-Type: application/json" \
  -d '{"model":"<模型 ID>","max_tokens":64,"stream":true,"messages":[{"role":"user","content":"hi"}]}'
```