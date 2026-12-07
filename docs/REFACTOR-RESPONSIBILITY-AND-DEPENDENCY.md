# provider / engine / orchestration 职责越界与重构方案

> 记录时间：2026-12-07
> 关联军规：`docs/RULES.md` 军规三（多云驱动抽象）、军规五（依赖方向自上而下）、军规六（五层架构完整与职责边界）
> 结论：**当前实现存在架构违规，需重构。** 本文档作为后续重构的统一依据。

---

## 一、目标职责边界（重构后必须成立）

| crate | 层 | 只做 | 绝不做 |
|-------|----|------|--------|
| `provider` | 第四层·节点供应 | 云实例节点的创建 / 删除 / 开关机 / 查询 / 复用；SSH 隧道建立 | 推理引擎的启动、停止、探活、下载、配置；模型下载 |
| `engine` | 第四层·执行 | 推理引擎插件的全部生命周期：引擎下载、模型下载、启动、停止、探活、诊断 | 云厂商 API 调用、实例 CRUD |
| `orchestration` | 第三层·编排 | 把「云实例生命周期」与「推理引擎生命周期」**串联编排**成完整业务流程 | 直接实现引擎细节或厂商细节（只调用 engine / provider 的公开能力） |
| `platform` | 第五层·平台 | SSH 执行底座（`SshTarget` / `ssh_exec` / 密钥 / known_hosts）等纯平台能力 | 业务逻辑 |

依赖方向（自上而下，provider 与 engine 互不依赖、平级独立）：

```
core
 └─ platform
     ├─ base / session / engine
     │        └─ provider   （provider 只依赖 core + platform，不依赖 engine）
     └─ orchestration → engine + provider + base + session
          └─ gateway → orchestration + engine + provider + base + session + webui
               └─ cli → core + platform + base + gateway
```

---

## 二、当前违规点清单

### 2.1 `crates/provider/src/orchestrator.rs`（4993 行，91 处 `mangosteen_engine::`）

provider 内混入的**引擎执行逻辑**（应迁到 `engine`）：

| 函数 | 行号 | 应归属 |
|------|------|--------|
| `configure_node` | 3438 | engine（节点配置：依赖 + 引擎下载） |
| `download_model_node` / `download_model_node_inner` | 3503 / 3515 | engine（模型下载） |
| `prepare_node` | 3607 | engine |
| `start_node_engine` | 3698 | engine（引擎启动） |
| `start_engine`（方法） | 3198 | engine |
| `stop_engine_process` | 3732 | engine（引擎停止） |
| `engine_running_on_port` | 3744 | engine（探活） |
| `is_service_running` / `is_service_running_with_engine` | 947 / 958 | engine |
| `stop_service` / `stop_service_with_engine` / `stop_service_on_port*` | 787 / 803 / 853 / 864 | engine |
| `start_service` | 981 | engine |
| `engine_ports_busy` | 900 | engine（端口占用探测） |
| `ensure_key_target` / `ensure_key_target_with_engine` | 2750 / 2765 | engine（SSH 引导 + 引擎） |
| `bootstrap_deploy_target` | 1401 | engine |

provider 内对 `engine::remote` 的 SSH 调用（`ssh_exec` / `SshTarget` / `default_identity_key` 等）应下沉到 `platform::ssh`，provider 与 engine 都改为依赖 platform。

### 2.2 `crates/orchestration/src/`（第三层直接调用了 provider 的引擎函数，25 处）

| 文件 | 行号 | 调用 |
|------|------|------|
| `lifecycle.rs` | 127 / 1918 | `mangosteen_provider::orchestrator::start_node_engine` |
| `lifecycle.rs` | 142 | `.is_service_running` |
| `lifecycle.rs` | 155 / 2005 | `.start_service` |
| `lifecycle.rs` | 642 / 1038 / 1128 / 1521 / 1560 / 2391 | `.stop_service_on_port_with_engine` |
| `lifecycle.rs` | 1223 / 1508 | `.engine_ports_busy` |
| `lifecycle.rs` | 2237 | `.stop_service_on_port` |
| `provision.rs` | 422 | `.stop_service_on_port` |
| `provision.rs` | 676 | `download_model_node_inner` |
| `provision.rs` | 827 / 1089 | `configure_node` |
| `provision.rs` | 1456 | `start_node_engine` |

这些调用在重构后应指向 `engine`（引擎生命周期）而非 `provider`；orchestration 只负责“先让 provider 建好节点，再让 engine 在节点上拉起引擎”的串联。

### 2.3 守护测试需同步

- `c5_dependency_direction_is_top_down`：白名单改为 `provider → core + platform`（去掉 engine）。
- `c7_provider_does_not_run_models`：目前只拦函数名，需加强为“provider 源码不得出现 `mangosteen_engine::`”。
- 新增/保留 `c7_engine_plugin_is_the_only_runtime_contract`。

---

## 三、重构步骤（建议分三次提交，每步跑 `cargo test --workspace`）

1. **SSH 底座下沉**：`engine::remote` 的 `SshTarget` / `ssh_exec` / `ssh_exec_with_sudo` / `default_identity_key` / `ssh_key_auth_ok` 迁到 `platform::ssh`；engine、provider 改依赖 platform。
2. **引擎执行逻辑上移**：把 §2.1 表中的函数从 provider 迁到 `engine`（`configure_node` / `download_model_node` / `start_node_engine` / `stop_service*` / `is_service_running*` / `engine_ports_busy` / `start_service` 等）。
3. **编排接线 + 守护**：orchestration 的 25 处调用改指向 engine；更新 `layering.rs` C5/C7；provider 的 `Cargo.toml` 删除 `mangosteen-engine` 依赖。

---

## 四、风险

- 跨 crate 大重构，涉及 provider 4993 行、engine、platform、orchestration 接线与守护测试，会短时影响部署主链路。
- 必须按“SSH 下沉 → 引擎上移 → 编排接线”顺序推进，避免中间态编译断裂。
- 每步提交后跑全量门禁（fmt / clippy / test / layering / e2e）。