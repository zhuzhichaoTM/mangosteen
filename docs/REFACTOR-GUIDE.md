# Mangosteen 架构重构指导文档

> 版本：2026-12-07
> 依据：`docs/RULES.md`（10 条军规）、`docs/REFACTOR-RESPONSIBILITY-AND-DEPENDENCY.md`（违规清单）
> 目标：在不破坏功能的前提下，把架构拉回“分层清晰、依赖自上而下、职责单一”的基线。
> 原则：**先立后破、小步提交、每步过门禁**。任何一步编译不过或测试红，立即回滚该步，不带病推进。

---

## 〇、重构总览

| 阶段 | 主题 | 解决违规 | 影响面 | 风险 |
|------|------|----------|--------|------|
| 阶段 0 | 基线固化与护栏 | — | 无 | 低 |
| 阶段 1 | SSH 底座下沉 platform | 军规四 §2.4 | engine/provider/platform | 中 |
| 阶段 2 | 引擎执行逻辑上移 engine | 军规三 §2.1 | provider/engine | 高 |
| 阶段 3 | 编排接线 + 守护收紧 | 军规三/五 §2.2–2.3 | orchestration/layering | 中 |
| 阶段 4 | core/base 语义归位 | 军规六 §2.6 | 全仓 | 高 |

**推荐顺序**：0 → 1 → 2 → 3 → 4。阶段 1–3 是“provider/engine 解耦”三部曲，必须连续完成；阶段 4 独立成里程碑，可在 1–3 稳定后再做。

**每阶段通用门禁**（缺一不可）：

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo test -p mangosteen-cli --test layering -- --nocapture
```

---

## 阶段 0：基线固化与护栏（前置，必做）

**目的**：重构前先让“现有正确部分”被测试钉死，避免重构中误伤。

1. 跑一次全量门禁，确认绿：
   ```bash
   cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
   ```
2. 记录当前 `layering` 23 用例全绿（作为基线）。
3. 打 tag 或记 commit：`baseline-before-refactor`。
4. 在 `docs/REFACTOR-RESPONSIBILITY-AND-DEPENDENCY.md` 顶部追加“重构启动”时间戳。

**退出标准**：全绿 + 基线 commit 记录完成。

---

## 阶段 1：SSH 底座下沉 platform（军规四）

**目的**：让 `engine` 与 `provider` 都不再直接写 `cfg(unix)` / `PermissionsExt`，SSH 执行统一走 `platform::ssh`。

### 1.1 迁移内容

从 `crates/engine/src/remote.rs` 迁到 `crates/platform/src/ssh.rs`（或新建 `platform/src/ssh_exec.rs`）：

- `SshTarget` 结构体
- `ssh_exec` / `ssh_exec_with_sudo`
- `default_identity_key` / `ssh_key_auth_ok`
- `write_askpass` 相关（platform 已有部分，合并）
- `known_hosts` 读写与 `set_permissions(0o600)`（吸收 §2.4 的 orchestrator.rs:2053）
- 证书文件 `set_permissions(0o644)`（吸收 §2.4 的 orchestrator.rs:1810）

### 1.2 改造点

- `engine/src/remote.rs`：删除上述实现，改为 `pub use mangosteen_platform::ssh::*` 或直接改调用方。
- `provider/src/orchestrator.rs`：删除 1810 / 2053 的 `cfg(unix)` 块，改调 `platform::ssh::write_private_file` / `write_public_file`。
- `engine/src/remote.rs:473` 的 `use std::os::unix::fs::PermissionsExt` 删除。

### 1.3 验证

```bash
# 生产代码不得再有 cfg(unix)（test 模块除外）
grep -rn "cfg(unix)" crates/engine/src crates/provider/src | grep -v "test"
# 全量门禁
cargo test --workspace
```

**退出标准**：§2.4 三处清零；全绿；SSH 部署 e2e 通过。

---

## 阶段 2：引擎执行逻辑上移 engine（军规三 §2.1）

**目的**：把 `provider/orchestrator.rs` 中的引擎生命周期函数迁到 `engine`，让 provider 只剩节点 CRUD。

### 2.1 迁移清单（对应 §2.1 表）

| 函数 | 现位置 | 目标模块 |
|------|--------|----------|
| `configure_node` | provider:3438 | `engine/node.rs`（新建） |
| `download_model_node(_inner)` | provider:3503/3515 | `engine/node.rs` |
| `prepare_node` | provider:3607 | `engine/node.rs` |
| `start_node_engine` / `start_engine` | provider:3698/3198 | `engine/node.rs` |
| `stop_engine_process` | provider:3732 | `engine/node.rs` |
| `engine_running_on_port` | provider:3744 | `engine/node.rs` |
| `is_service_running(_with_engine)` | provider:947/958 | `engine/node.rs` |
| `stop_service*`（4 个） | provider:787/803/853/864 | `engine/node.rs` |
| `start_service` | provider:981 | `engine/node.rs` |
| `engine_ports_busy` | provider:900 | `engine/node.rs` |
| `ensure_key_target*` | provider:2750/2765 | `engine/node.rs` |
| `bootstrap_deploy_target` | provider:1401 | `engine/node.rs` |

### 2.2 步骤

1. 新建 `crates/engine/src/node.rs`，把上述函数逐个搬入（保持签名不变，内部 `mangosteen_engine::remote::` 改 `mangosteen_platform::ssh::`）。
2. `engine/src/lib.rs` 增加 `pub mod node; pub use node::*;`。
3. provider 中删除这些函数，保留 `provision` / `create` / `destroy` / `power_on/off` / `list` / `teardown` / `establish_tunnel`。
4. 此步先**不**改 orchestration 调用方（阶段 3 统一改），provider 通过 re-export 过渡：
   ```rust
   // provider/src/lib.rs 临时兼容
   pub use mangosteen_engine::node::*;
   ```
   保证编译不断。

### 2.3 验证

```bash
cargo build --workspace   # 必须过
cargo test --workspace
```

**退出标准**：provider 不再“定义”引擎函数（仅 re-export）；全绿。

---

## 阶段 3：编排接线 + 守护收紧（军规三/五 §2.2–2.3）

**目的**：orchestration 改为直接调 `engine`，provider 删除 engine 依赖，C5/C7 收紧。

### 3.1 改调用方（§2.2 的 25 处）

- `lifecycle.rs` 127/1918：`mangosteen_provider::orchestrator::start_node_engine` → `mangosteen_engine::node::start_node_engine`
- `lifecycle.rs` 142/155/2005/642/1038/1128/1521/1560/2391/1223/1508/2237：`.is_service_running` / `.start_service` / `.stop_service*` / `.engine_ports_busy` → `mangosteen_engine::node::*`
- `provision.rs` 422/676/827/1089/1456：同理改指向 engine

### 3.2 删依赖

- `crates/provider/Cargo.toml`：删除 `mangosteen-engine = { workspace = true }`。
- `provider/src/lib.rs`：删除阶段 2 的临时 re-export。

### 3.3 守护收紧（`layering.rs`）

- `c5`：`provider` 白名单改为 `["mangosteen-core", "mangosteen-platform"]`。
- `c7_provider_does_not_run_models`：增加断言 `!code.contains("mangosteen_engine::")`。
- 保留 `c7_engine_plugin_is_the_only_runtime_contract`。

### 3.4 验证

```bash
cargo test -p mangosteen-cli --test layering -- --nocapture  # 必须全绿
cargo test --workspace
```

**退出标准**：provider 与 engine 完全解耦；C5/C7 全绿；部署 e2e 通过。

---

## 阶段 4：core/base 语义归位（军规六 §2.6，独立里程碑）

**目的**：`base` 只放与业务无关的基础能力，`core` 放模型部署/推理/集成业务逻辑，依赖方向 `core → base`。

### 4.1 目标结构

```
platform（OS 适配）
 └─ base（纯基础能力）
     └─ core（业务基础逻辑）
         └─ session / engine / provider
             └─ orchestration → gateway → cli
```

### 4.2 三小步

**步骤 4.1：基础能力下沉 base**

从 `core` 迁到 `base`：
- `error.rs` / `time.rs` / `privacy.rs` / `transport.rs` / `gguf.rs`
- `config.rs` 的 `lexical_normalize` / `ConfigPaths` / `identity`
- 新建 `base/src/fs.rs` 承接路径归约

**步骤 4.2：业务台账上移 core**

从 `base` 迁到 `core`：
- `state.rs`（部署台账）/ `models.rs`（模型台账）/ `quantize.rs`

**步骤 4.3：依赖反转 + 重写 C5**

- `base/Cargo.toml`：删除 `mangosteen-core` 依赖。
- `core/Cargo.toml`：增加 `mangosteen-base` 依赖。
- `platform/Cargo.toml`：`mangosteen-core` → `mangosteen-base`（error/time/hardware/config 改指向 base）。
- 全仓 `use mangosteen_core::` / `use mangosteen_base::` 批量重映射（按 4.1/4.2 清单）。
- `layering.rs` C5 白名单重写：
  ```
  core → base
  platform → base
  base → (无)
  session/engine → core + platform
  provider → core + platform
  orchestration → core + platform + base + session + engine + provider
  gateway → ... + webui
  cli → core + platform + base + gateway
  ```

### 4.3 验证

```bash
cargo test --workspace
cargo test -p mangosteen-cli --test layering -- --nocapture
```

**退出标准**：依赖方向 `core → base` 成立；C5 全绿；全量测试通过。

---

## 五、回滚策略

- 每个阶段单独 commit，commit message 注明阶段号。
- 任一步门禁红：立即 `git revert` 该步 commit，不带病推进。
- 阶段 2/4 影响面大，建议在独立分支进行，验证通过后再合回 main。

## 六、完成定义（DoD）

- [ ] §2.4 三处生产 `cfg(unix)` 清零
- [ ] provider 不再依赖 engine（C5 白名单 `provider → core + platform`）
- [ ] provider 源码无 `mangosteen_engine::`（C7 加强）
- [ ] orchestration 25 处调用改指向 engine
- [x] `core → base` 依赖成立，C5 白名单重写 ✅ 2026-12-07 完成（阶段 4）
- [ ] 全量门禁绿（fmt / clippy / test / layering / e2e）✅ 阶段 4 已全绿（layering 24 项）
- [x] `docs/REFACTOR-RESPONSIBILITY-AND-DEPENDENCY.md` §2.6 标记“已重构完成”