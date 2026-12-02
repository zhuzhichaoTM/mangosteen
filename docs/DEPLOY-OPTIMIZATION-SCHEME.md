# Mangosteen 部署日志优化方案（2026-12-02）

> 场景：`mangosteen deploy qwen3.8-27b --gpu-model P40 --watch` 部署最终成功，但日志中存在「发生算力降级：cloud:unspecified」、`aria2c 缺失` 等可疑信息。本方案覆盖两项 P1 优化的根因、代码路径、修复方案与验证步骤。

---

## 一、优化 1：「发生算力降级：cloud:unspecified」降级原因不透明

### 1.1 现象

```
⚠ 发生算力降级：cloud:unspecified
```

本机评估得出 `placement=Impossible`（27B Q4_K_M 需 ≥30.7 GiB 显存，本机无法承载），于是降级到云端 compshare。但 `fallback_trail` 只记了 `cloud:unspecified`，用户无法得知：
- 为什么本地跑不了（本地资源缺口多少）
- 实际选中了哪个云厂商（compshare / autodl / 优云 等）

### 1.2 根因

产品已纯云端（不再支持本地部署），不存在「本地资源计算 → 降级」语义，`cloud:unspecified` 是纯兜底值，掩盖了真实厂商。

| 文件 | 行 | 问题 |
|------|-----|------|
| `crates/orchestration/src/scheduler.rs` | 546–547 | `assemble_plan` 发现 `trail.is_empty()` 时兜底 `vec!["cloud:unspecified"]` |
| `crates/orchestration/src/deploy.rs` | 260–261 | `prepare_inner` 构造空 `trail: Vec<String>` 传给 `prepare_cloud` |
| `crates/orchestration/src/deploy.rs` | 287 | `why` 通过 `explain_local_failure()` 算出本地不可行原因，但只用于日志，未写入 trail |

### 1.3 修复方案

#### 步骤 A：移除 `cloud:unspecified` 兜底（scheduler.rs）

`assemble_plan` 不再兜底，保留调用方传入的 trail：

```rust
// crates/orchestration/src/scheduler.rs，assemble_plan 内
fallback_trail: trail, // 不再兜底 "cloud:unspecified"
```

对应单测重命名并改断言：

```rust
// crates/orchestration/src/scheduler.rs，assemble_plan_keeps_empty_trail_for_cloud
assert!(plan.fallback_trail.is_empty());
```

#### 步骤 B：deploy.rs 不再传空 trail，使用固定文案

纯云端部署不存在本地降级，`why` 固定为 `LOCAL_REMOVED`，`trail` 直接传入 `Vec::new()`：

```rust
// crates/orchestration/src/deploy.rs，prepare_inner
let reason = LOCAL_REMOVED.to_string();
let mut cloud_plan = ...;
...
let device = self.resolve_device(req);
let why = LOCAL_REMOVED.to_string();
self.prepare_cloud(&evaluated, cloud_plan, Vec::new(), &why, device, sink)
```

#### 步骤 C：节点选定后回填实际厂商名（provision.rs）

`prepare_cloud` 成功返回后，从 `plan.cloud.provider` 读取实际厂商（`compshare` / `ssh` 等），写入 `fallback_trail` 并同步到台账：

```rust
// crates/orchestration/src/provision.rs，prepare_cloud 成功分支
let provider = p.plan.cloud.as_ref()
    .map(|c| c.provider.clone())
    .unwrap_or_else(|| "ssh".to_string());
if p.plan.fallback_trail != vec![provider.clone()] {
    p.plan.fallback_trail = vec![provider];
    self.state.update_plan(&id, p.plan.clone())?;
}
```

### 1.4 预期效果

部署成功后，CLI 与 UI 显示：

```
⚠ 发生算力降级：compshare
云上实例正在计费，用完请执行 `mangosteen stop <部署ID>` 或 `mangosteen stop --all`
```

或自定义节点：

```
⚠ 发生算力降级：ssh
```

不再出现 `cloud:unspecified`。

---

## 二、优化 2：远端节点依赖缺失，只打警告不补装 → 阻断进入模型下载

### 2.1 现象

```
[node-config] 远端下载依赖全部已存在：curl wget aria2c unzip tar
[cloud] ⚠ 实例 uhost-1yejwp7bn5is aria2c 缺失（模型/引擎下载将失败）
[ssh-debug] exit=Some(127) stderr=bash: line 1: sudo: command not found
```

两处依赖检查结论不一致；远端下载脚本首选 aria2c（多连接、断点续传），缺失时退化为 curl 单连接。本次 17 GB 模型下载花了 1023 s，勉强成功；对更大模型或更差链路，缺 aria2c 很可能导致下载停滞/判死。

### 2.2 根因

| 文件 | 行 | 问题 |
|------|-----|------|
| `crates/engine/src/llama_cpp.rs` | 467–477 | `ensure_node_download_dependencies` 提权安装失败仅 `eprintln!` 告警，返回 `Ok(...)` 继续部署 |
| `crates/provider/src/orchestrator.rs` | 1482–1492 | `bootstrap_deploy_target` aria2c 检查缺失时仅 `eprintln!` 警告，不阻断 |
| `crates/engine/src/remote.rs` | 1823–1834 | 远端下载脚本首选 aria2c，缺失才回落 curl 单连接 |

### 2.3 修复方案

#### 步骤 A：引导链预装依赖 + 配置 sudo（provider/orchestrator.rs 4d 段）

引导时一次性装齐 `aria2 curl wget tar unzip sudo`，并配置 deploy NOPASSWD sudoers：

```rust
// crates/provider/src/orchestrator.rs，bootstrap_deploy_target 4d 段
let deps_cmd = "export DEBIAN_FRONTEND=noninteractive; \
    (apt-get update -y >/dev/null 2>&1 || true); \
    (apt-get install -y aria2 curl wget tar unzip sudo 2>/dev/null || \
     dnf install -y aria2 curl wget tar unzip sudo 2>/dev/null || \
     yum install -y aria2 curl wget tar unzip sudo 2>/dev/null || true); \
    ...";
// 若 aria2c 仍缺失 → 直接返回 Err，阻断部署

// 4d-1：配置 deploy NOPASSWD sudo
let sudoers_cmd = "mkdir -p /etc/sudoers.d && \
    echo 'deploy ALL=(ALL) NOPASSWD: ALL' > /etc/sudoers.d/99-mangosteen-deploy && \
    chmod 440 /etc/sudoers.d/99-mangosteen-deploy && \
    visudo -c -f /etc/sudoers.d/99-mangosteen-deploy >/dev/null 2>&1 || \
    (rm -f /etc/sudoers.d/99-mangosteen-deploy && echo sudoers-invalid)";
```

存量实例（deploy_key_target 短路分支）同样用 `ssh_exec_with_sudo`（su 提权）补齐 sudoers，密码不可得时 su -c 兜底，不阻断。

#### 步骤 B：`ensure_node_download_dependencies` 安装失败直接返回 Err（engine/llama_cpp.rs）

提权安装失败不再继续，而是返回 `Err(MnError::Network)`，由调用方 `park_failed_instance` 停机并标记 `Failed`：

```rust
// crates/engine/src/llama_cpp.rs，ensure_node_download_dependencies 错误分支
Err(e) => {
    return Err(MnError::Network {
        stage: "节点配置环境 / 下载依赖安装".to_string(),
        reason: format!(
            "远端缺少下载依赖：{missing}。\n安装失败：{e}\n建议：检查节点 SSH 提权（sudo -n / su 密码）是否可用",
        ),
    });
}
```

#### 步骤 C：aria2c 缺失快速失败（provider/orchestrator.rs）

引导后的存在性检查若发现 aria2c 仍缺失，直接返回 `Err`，让用户在实例配置阶段就能看到明确原因：

```rust
// crates/provider/src/orchestrator.rs，bootstrap_deploy_target aria2c 检查
if out.trim() == "aria2-missing" {
    return Err(MnError::Network {
        stage: "节点配置环境 / 下载依赖检查".to_string(),
        reason: format!(
            "实例 {} aria2c 缺失。ensure_node_download_dependencies 已尝试安装但未成功；\n请检查远端提权（sudo -n / su 密码）是否可用",
            instance.id
        ),
    });
}
```

### 2.4 预期效果

- 远端依赖缺失时，部署在「节点配置」阶段即失败并明确报错，不会流入「模型下载」阶段静默退化为 curl 单连接。
- `sudo: command not found` 噪音消失（sudo 预装 + NOPASSWD 后 sudo -n 直接命中）。
- 大模型下载走 aria2c 多连接，速度更稳，不再出现 1000+s 的极端下载时间。

---

## 三、验证步骤

1. **编译零错误零警告**：
   ```bash
   cargo build --release -p mangosteen-cli
   cargo clippy --workspace --all-targets -- -D warnings
   ```

2. **全量测试通过**：
   ```bash
   cargo test --workspace --no-fail-fast
   ```

3. **真机验证**（`mangosteen deploy qwen3.8-27b --gpu-model P40 --watch`）：
   - 无「发生算力降级：cloud:unspecified」，应显示实际厂商（如 `compshare`）
   - 无 `sudo: command not found`（sudo -n 直接命中）
   - 无 `aria2c 缺失（模型/引擎下载将失败）` 仅警告；缺失时直接失败并给出明确原因
   - 部署成功后 `fallback_trail` 台账字段为实际厂商名

---

## 四、修改文件清单

| 文件 | 修改内容 | 状态 |
|------|---------|------|
| `crates/orchestration/src/scheduler.rs` | 移除 `cloud:unspecified` 兜底；单测断言改为 `is_empty()` | ✅ |
| `crates/orchestration/src/deploy.rs` | 移除空 trail 变量；`why` 改用 `LOCAL_REMOVED` | ✅ |
| `crates/orchestration/src/provision.rs` | 节点选定后回填 `fallback_trail` 为实际厂商并同步台账 | ✅ |
| `crates/engine/src/llama_cpp.rs` | `ensure_node_download_dependencies` 安装失败返回 `Err` 阻断部署 | ✅ |
| `crates/provider/src/orchestrator.rs` | 引导预装依赖 + sudo NOPASSWD；aria2c 缺失直接返回 `Err` | ✅ |
| `crates/base/src/state.rs` | `save` 增加 `quiet` 参数，减少 upsert 冗余日志 | ✅ |
| `crates/cli/src/commands/deploy.rs` | 云端部署显示远端 GPU 信息（非本机 assess 误导） | ✅ |
| `crates/engine/src/remote.rs` | 新增 `http_with_key_full` / `wait_http_ready_full` 支持证书钉扎 | ✅ |
| `crates/orchestration/src/lifecycle.rs` | 健康检查传入 `tls_cert_path` 用 `--cacert` 强校验 | ✅ |
| `docs/DEPLOY-OPTIMIZATION-SCHEME.md` | 本方案文档 | ✅ |

---

## 五、不需要修复的项（日志噪音，非 bug）

| 日志 | 结论 |
|------|------|
| `[ssh-debug] Permission denied (publickey,password)` | deploy_key_target 探测失败日志，引导回落正常，非错误 |
| `bash: line 1: sudo: command not found` | 已通过预装 sudo + NOPASSWD 解决 |
| 状态机 `Failed → Ready` 闪烁 | 隧道重建后健康检查通过覆写，属正常状态机迁移，非越阶 |
