# Deploy 日志报错分析与优化方案

> 场景：`mangosteen deploy qwen2.5-0.5b --gpu-model P40 --watch` 部署成功，但日志中存在 8 处可疑信息。本方案覆盖需要修复的 Bug 和优化项。

---

## 一、Bug 修复（4 项）

### Bug 1：SSH host key 钉扎格式不匹配（已实测验证）

**现象**：
```
[cloud] ✓ 实例 uhost-1yejwp7bn5is SSH host key 已钉扎（指纹不符将拒连）
[ssh-debug] exit=Some(255) stderr=No ED25519 host key is known for [117.50.189.150]:23 and you have requested strict checking.
Host key verification failed.
```

**根因（已实测确认）**：`bootstrap_deploy_target`（orchestrator.rs:1846）用 `ssh-keyscan -p 23 host` 输出 `[host]:port ssh-xxx AAAA...` 格式写入 `ssh_known_hosts`。**实测验证**：

- `[host]:port` 格式条目 → SSH 客户端匹配成功（`Host '[117.50.189.150]:23' is known and matches`）✅
- 裸 `host` 格式条目 → SSH 客户端也能匹配（`found matching key w/out port`）✅
- **但两种格式互不通用**：`ssh-keygen -F "host"` 找不到 `[host]:port` 条目，反之亦然。

实际部署中失败的原因：`ssh-keyscan` 对**非 22 端口**输出 `[host]:port`，但代码中 `remove_known_host_entry`（remote.rs:496-500）按 `[host]:port` 清理旧条目时，若历史文件里是裸 `host` 格式（22 端口时期写入的），清理不彻底 → 新旧条目并存 → SSH 按序匹配到旧指纹 → strict checking 失败。

**修复**：`crates/provider/src/orchestrator.rs` 钉扎写入逻辑（1843-1882 行）：
- 过滤 ssh-keyscan 输出时，**统一改写为 `[host]:port` 格式**（非 22 端口）或裸 `host`（22 端口），消除格式混杂；
- 清理旧条目时同时清理 `host` 和 `[host]:port` 两种规范（当前只清了 `hostpat` 和 `host`，已覆盖，但需确认 filter 逻辑对 ssh-keyscan 输出行首匹配正确）；
- 更稳妥：写入前对每行 `ssh-keyscan` 输出做规范化——`awk '{print $1, $2, $3}'` 后统一替换首字段为目标规范。

### Bug 2：「密码认证模式」日志与实际不符

**现象**：`[cloud] ✓ 实例 ... SSH 连接已就绪（密码认证模式）`，但实际走 deploy 密钥认证。

**根因**：orchestrator.rs:2883-2886 和 2963-2966 硬编码「密码认证模式」，未检查返回 target 的认证方式。

**修复**：根据 `ssh.identity_file.is_some() && ssh.password.is_none()` → 打印「密钥认证模式」；否则「密码认证模式」。

### Bug 3：TLS 探活始终 --insecure，钉扎证书未生效

**现象**：日志显示 `TLS 证书已钉扎到 .../tls/uhost-xxx.crt`，但 ready-poll 探活命令始终 `--insecure`。

**根因**：`crates/engine/src/llama_cpp.rs:1482-1518` `probe_ready` 中 `insecure_flag` 硬编码，注释承诺「有钉扎证书时 --cacert 强校验」未兑现。

**修复**：`probe_ready` 检查 `{config_dir}/tls/<instance_id>.crt` 是否存在，存在时用 `--cacert <path>` 替代 `--insecure`。需将证书路径通过 `EngineLaunchConfig` 或函数参数传入。

### Bug 4：云端部署显示「纯 CPU 推理」误导用户

**现象**：`落位形态 纯 CPU 推理（无加速卡参与）`，但云端实例是 P40 GPU。

**根因**：`assess` 基于本机硬件评估（本机无 GPU → CpuOnly）；云端部署应显示远端实例 GPU 信息。

**修复**：云端部署链路中，日志改为显示远端实例的 GPU（通过远端 `nvidia-smi` 已采集的 `HardwareProfile`），位置：`crates/orchestration/src/provision.rs` 部署完成日志或 `scheduler.rs` plan 展示。

---

## 二、优化项（2 项）

### 优化 1：安装 sudo + 配置 deploy NOPASSWD（用户已确认方向）

**现象**：`bash: line 1: sudo: command not found` (exit=127)——精简镜像无 sudo，`ssh_exec_with_sudo` 第一级 `sudo -n` 必然失败，只能回落 `su -c`，多一跳且 stderr 噪音。

**方案**（已写入代码，待编译验证）：

1. **bootstrap 4d 段**（orchestrator.rs:1571-1580）：`apt-get/dnf/yum install` 列表追加 `sudo`；
2. **新增 4d-1 段**：root 身份执行
   ```
   echo 'deploy ALL=(ALL) NOPASSWD: ALL' > /etc/sudoers.d/99-mangosteen-deploy
   chmod 440 /etc/sudoers.d/99-mangosteen-deploy
   visudo -c -f /etc/sudoers.d/99-mangosteen-deploy || rm -f ...
   ```
   - NOPASSWD 仅授予 deploy 用户；sudoers.d 属 root 440，deploy 不可改；visudo 校验失败自动删除；
3. **存量实例幂等分支**（deploy_key_target 短路）：用 `ssh_exec_with_sudo`（su 提权）执行同样的 sudoers 配置——密码不可得时 su -c 仍兜底，不阻断；
4. **`ssh_exec_with_sudo` 三级策略不变**：sudo -n（主）→ su -c（兜底）→ sudo -S（兜底）。sudo 装好后 sudo -n 命中，`sudo: command not found` 日志消失。

**安全边界**：NOPASSWD 仅 deploy 用户；deploy 本就能 su 拿 root，不扩大攻击面；root 密码不进 sudoers。

### 优化 2：[state] 日志冗余

**现象**：每次 upsert 打印 4 行（upsert 开始 + save 开始 + save 成功 + upsert 成功）。

**修复**：`crates/base/src/state.rs` `save` 增加 `quiet: bool` 参数，`upsert` 内部调用时设 `true`，只在顶层 `save` 直接调用时打印详细日志。

---

## 三、不需要修复的项

| 日志 | 结论 |
|------|------|
| `[ssh-debug] Permission denied (publickey,password)` | 预期内的 deploy_key_target 探测失败日志，引导回落正常 |
| `⚠ 发生算力降级：cloud:unspecified` | scheduler.rs 默认 trail 值，非 bug |
| P40 识别 | 已在 mapping.rs/policy.rs/is_legacy_gpu 正确支持 |

---

## 四、修改文件清单

| 文件 | 修改内容 | 状态 |
|------|---------|------|
| `crates/provider/src/orchestrator.rs` | 优化1：4d 装 sudo + 4d-1 sudoers 配置 + 幂等分支补 sudoers | ✅ 已改 |
| `crates/provider/src/orchestrator.rs` | Bug 1：钉扎格式规范化；Bug 2：认证模式日志 | ⏳ 待改 |
| `crates/engine/src/llama_cpp.rs` | Bug 3：probe_ready --cacert 分支 | ⏳ 待改 |
| `crates/orchestration/src/provision.rs` 或 `scheduler.rs` | Bug 4：云端 GPU 显示 | ⏳ 待改 |
| `crates/base/src/state.rs` | 优化 2：save quiet 参数 | ⏳ 待改 |

## 五、验证

1. `cargo build --workspace` 零错误零警告；
2. `cargo test --workspace` 全绿；
3. 真机验证：`mangosteen deploy qwen2.5-0.5b --gpu-model P40 --watch`，确认：
   - 无「密码认证模式」误报（应为「密钥认证模式」）；
   - 无 host key strict checking 失败；
   - ready-poll 探活使用 --cacert（证书存在时）；
   - 落位形态显示云端 GPU（P40 24G）；
   - 无 `sudo: command not found`（sudo -n 直接命中）。
