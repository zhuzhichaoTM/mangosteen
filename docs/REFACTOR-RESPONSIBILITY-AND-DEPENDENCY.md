# provider / engine / orchestration 职责越界与重构方案

> 记录时间：2026-12-07
> 关联军规：`docs/RULES.md` 军规三（多云驱动抽象）、军规五（依赖方向自上而下）、军规六（五层架构完整与职责边界）
> 结论：**当前实现存在架构违规，需重构。** 本文档作为后续重构的统一依据。
>
> 2026-12-07 复核：基于最新 10 条军规全量排查，确认违规集中在 provider/engine 职责越界（§2.1–2.3）与若干生产代码平台分支（§2.4）。军规体系整体能看护架构与功能，评估结论见 §五。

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

### 2.1 `crates/provider/src/orchestrator.rs`（4993 行，91 处 `mangosteen_engine::`）——✅ 已重构完成（2026-12-07）

> **重构落地**：① SSH/远端执行底座（`SshTarget`/`ssh_exec`/密钥/known_hosts/
> 远端文件与 GPU 检查/远端 HTTP 探测/下载脚本）整体自 `engine::remote` 下沉
> `platform::remote`（engine 留 re-export shim；顺带修复 remote.rs:473 与
> provider 两处生产代码 `cfg(unix)` 越界，收敛为 `base::fs::set_permissions_mode`）。
> ② 引擎执行逻辑上移 `engine::node`（`configure_node` / `download_model_node(_inner)`
> / `prepare_node` / `start_node_engine` / `stop_engine_process` / `engine_running_on_port`
> / `confirm_remote_reachable`(→platform) / `ensure_engine_binary` + 自方法抽取的
> `stop_on_port` / `is_running` / `ports_busy` / `start_service`）。
> ③ provider 删除引擎方法与旧 provision 主链路（外部无调用方，编排走
> orchestration 自己的流水线）；bootstrap 的引擎预下载改为编排层注入钩子
> `OrchestratorConfig::engine_pre_download`；provider Cargo 删除 mangosteen-engine。
> 与文档偏差：`bootstrap_deploy_target` / `ensure_key_target`（SSH 引导：建 deploy
> 用户/装公钥/加固/TLS 证书）是**节点供给**语义，留在 provider（文档表格原判
> engine）；provider 旧 `provision()/provision_with_progress()/finish_provision()`
> 因外部无调用方而删除（编排已由 orchestration::provision 流水线承担）。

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

### 2.2 `crates/orchestration/src/`（第三层直接调用了 provider 的引擎函数，25 处）——✅ 已重构完成（2026-12-07）

> **重构落地**：新增编排接缝模块 `orchestration::engine_ops`
> （`stop_service_on_port` / `engine_ports_busy` / `is_service_running` /
> `start_service` / `engine_pre_download_hook`）——实例状态快速通道与
> `service_target` 走 provider，引擎执行走 `engine::node`；lifecycle 25 处
> 与 provision 的 `configure_node` / `download_model_node_inner` /
> `start_node_engine` 调用改指向 `mangosteen_engine::node`。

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

### 2.3 守护测试需同步——✅ 已完成（2026-12-07）

> C5 白名单重写：`provider → core+platform+base`（去 engine）；C7 加固为
> 「provider 源码不得出现 `mangosteen_engine::`」（钩子注入合法）；全量门禁绿
> （fmt / clippy -D warnings / cargo test 全绿 / layering 24 项）。

- `c5_dependency_direction_is_top_down`：白名单改为 `provider → core + platform`（去掉 engine）。
- `c7_provider_does_not_run_models`：目前只拦函数名，需加强为“provider 源码不得出现 `mangosteen_engine::`”。
- 新增/保留 `c7_engine_plugin_is_the_only_runtime_contract`。

### 2.4 生产代码平台分支越界（军规四）

以下 `#[cfg(unix)]` 位于**生产代码**（非 `#[cfg(test)]` 模块），违反“平台差异只允许在 platform 与 cli”：

| 文件 | 行号 | 说明 |
|------|------|------|
| `crates/engine/src/remote.rs` | 473 | `use std::os::unix::fs::PermissionsExt`（生产代码） |
| `crates/provider/src/orchestrator.rs` | 1810 | 写证书文件后 `set_permissions(0o644)` |
| `crates/provider/src/orchestrator.rs` | 2053 | 写 known_hosts 后 `set_permissions(0o600)` |

> 其余 `#[cfg(unix)]`（`base/config.rs:308`、`base/guard.rs:212`、`engine/llama_cpp.rs:1599+`、`provider/net.rs:972+`、`provider/drivers/curl.rs:400` 等）均位于 `#[cfg(test)]` 测试模块内，不算违规。
> 修复方向：把 `set_permissions` / `PermissionsExt` 收敛到 `platform::fs`（或 `platform::ssh`），engine/provider 调用平台函数，不直接写 `cfg(unix)`。

### 2.5 军规八相关：生产代码 unwrap 密度偏高（观察项，非硬性违规）

- 全仓 `unwrap()` 约 870 处（含测试）；生产文件 top：`base/state.rs`(64)、`core/template/mod.rs`(49)、`provider/compshare/driver.rs`(47)、`provider/net.rs`(42)、`provider/compshare/client.rs`(39)、`gateway/protocol.rs`(36) 等。
- `layering.rs::no_unwrap_in_production_paths` 仅做密度阈值守护（< 3/kloc），当前通过；但部分热点文件密度接近阈值，重构时建议顺手替换为 `MnError` 传播，避免 `panic` 兜底破坏“错误契约”。
- 结论：不列为阻断性违规，登记为重构优化项。

### 2.6 core / base 分层语义倒置（军规六，架构性违规）——✅ 已重构完成（2026-12-07）

> **重构落地**：依赖方向已反转为 `platform → base → core`；error/time/privacy/
> transport/gguf/identity 自 core 迁入 base，fs/paths/docconv 自 platform 下沉 base
> （cfg 白名单同步扩展），state/models/quantize/download/ConfigStore 自 base 迁入
> core；`guard` 去 StorageConfig 耦合；守护新增 `c8_base_is_below_core`（24 项全绿）。
> 与预测文档的偏差：`ConfigStore`/`download` 因与业务 `Config`/`ModelSource` 深度
> 耦合，随业务一并落 core（未做 base 泛型化），见
> `docs/REFACTOR-CORE-BASE-TARGET-COMPOSITION.md` 实现注记。

**原问题**：重构前 `core` 被定义为“最底层领域层、零 IO”，`base` 依赖 `core`。但按“base = 单个基础功能能力（与业务无关）、core = 单个业务逻辑功能”的语义，`core` 应依赖 `base`，现状正好反了。

**证据**：

- `core` 名不副实，混入了 IO 与业务：
  - `core/config.rs`：`std::fs::read_to_string` / `create_dir_all` / `write`（配置持久化，属基础能力）；
  - `core/gguf.rs`：`File::open` / `BufReader` / `read_exact`（模型文件解析，属基础能力）；
  - `core/estimate.rs` / `policy.rs` / `plan.rs` / `cloud.rs` / `template/`：资源评估、打分排序、部署方案、云实例抽象、模型模板（属业务逻辑）。
- `base` 名不副实，混入了业务：
  - `base/state.rs`：`DeploymentPlan` / `DeploymentStatus` / 部署台账（业务）；
  - `base/models.rs`：`ModelSpec` / `ModelEntry` / 模型台账（业务）；
  - `base/quantize.rs`：模型量化（业务工具）。
- 真正“与业务无关的基础能力”反而散落在 `core`：`time.rs`（时间）、`privacy.rs`（脱敏）、`transport.rs`（HTTP DTO）、`source.rs`（源解析）、`error.rs`（错误类型）。

**目标分层（重构后）**：

```
platform（OS 适配）
 └─ base（纯基础能力，与业务无关）
     └─ core（模型部署 / 推理 / 集成业务基础逻辑）
         └─ session / engine / provider
             └─ orchestration → gateway → cli
```

**base 保留（纯基础能力，与业务无关）**：

| 模块 | 说明 |
|------|------|
| `json_store` | 通用 JSON 单文件存储（原子写 + 备份） |
| `guard` | 文件访问控制（白名单 + 符号链接防护） |
| `download` | 通用文件下载（`.part` + 续传 + SHA-256 + 原子改名） |
| `extract` | 文档文本提取 |
| `webfetch` | 网页抓取 |
| `config`(ConfigStore) | 配置发现 / 加载 / 写入（不含业务字段） |
| `error` | `MnError` / `MnResult`（从 core 迁入） |
| `time` | 时间工具（从 core 迁入） |
| `privacy` | 脱敏纯函数（从 core 迁入） |
| `transport` | HTTP 请求/响应 DTO + trait（从 core 迁入） |
| `gguf` | GGUF 头部解析（从 core 迁入，纯解析能力） |
| `fs` | 路径归约 `lexical_normalize` 等（从 core/config 抽出） |

**core 保留/迁入（业务基础逻辑：模型部署 / 推理 / 集成）**：

| 模块 | 说明 |
|------|------|
| `model` | 模型规格 `ModelSpec` / `ModelEntry` / `Quantization` |
| `hardware` | 硬件画像数据结构 |
| `estimate` | 资源评估 |
| `policy` | 节点打分排序 |
| `plan` | 部署方案 `CloudPlan` / `EngineLaunchConfig` |
| `cloud` | 云实例抽象 + `ProviderDriver` SPI |
| `net` | 隧道 / 端口 / 存储映射领域模型 |
| `source` | 模型源解析（业务标识 `源:仓库/文件`） |
| `template` | 模型部署模板 |
| `config`(业务部分) | `Config` / `ProviderConfig` / `CloudConfig` / `SchedulerConfig` / `InferenceEngine` / `ConfigPaths` / `identity` |
| `state`（从 base 迁入） | 部署台账 `DeploymentPlan` / `DeploymentStatus` |
| `models`（从 base 迁入） | 模型台账 `ModelStore` |
| `quantize`（从 base 迁入） | 模型量化（业务工具） |

**迁移清单**：

| 现位置 | 内容 | 目标 |
|--------|------|------|
| `core/error.rs` `time.rs` `privacy.rs` `transport.rs` `gguf.rs` | 基础能力 | `base` |
| `core/config.rs` 的 `lexical_normalize` / `ConfigPaths` / `identity` | 基础能力 | `base`（`Config` 等业务字段留 `core`） |
| `base/state.rs` `models.rs` `quantize.rs` | 业务台账/工具 | `core` |
| `core/estimate.rs` `policy.rs` `plan.rs` `cloud.rs` `net.rs` `template/` `model.rs` `hardware.rs` `source.rs` `config.rs`(业务) | 业务逻辑 | 留 `core` |
| `base/download.rs` `json_store.rs` `guard.rs` `extract.rs` `webfetch.rs` `config.rs`(ConfigStore) | 基础能力 | 留 `base` |

**影响**：`core` 与 `base` 依赖方向反转（`base` 不再依赖 `core`，`core` 依赖 `base`）；`platform` 当前依赖 `core` 的 `error/time/hardware/config`，需改为依赖 `base`；所有 crate 的 `use mangosteen_core::` / `use mangosteen_base::` 需批量改；`layering.rs` C5 白名单重写。属高影响重构，建议独立里程碑推进。

---

## 三、重构步骤（建议分三次提交，每步跑 `cargo test --workspace`）

1. ✅ **SSH 底座下沉（2026-12-07 完成）**：`engine::remote` 的 `SshTarget` / `ssh_exec` / `ssh_exec_with_sudo` / `default_identity_key` / `ssh_key_auth_ok` 迁到 `platform::ssh`；engine、provider 改依赖 platform。
2. ✅ **引擎执行逻辑上移（2026-12-07 完成）**：把 §2.1 表中的函数从 provider 迁到 `engine`（`configure_node` / `download_model_node` / `start_node_engine` / `stop_service*` / `is_service_running*` / `engine_ports_busy` / `start_service` 等）。
3. ✅ **编排接线 + 守护（2026-12-07 完成）**：orchestration 的 25 处调用改指向 engine；更新 `layering.rs` C5/C7；provider 的 `Cargo.toml` 删除 `mangosteen-engine` 依赖。
4. **core / base 语义归位**（§2.6，独立里程碑）：base 保留纯基础能力（json_store/guard/download/extract/webfetch/ConfigStore + 从 core 迁入 error/time/privacy/transport/gguf/fs）；core 承载业务基础逻辑（model/estimate/policy/plan/cloud/net/source/template/config 业务 + 从 base 迁入 state/models/quantize）；反转依赖方向（core→base）、platform 改依赖 base、重写 C5 白名单。

---

## 四、风险

- 跨 crate 大重构，涉及 provider 4993 行、engine、platform、orchestration 接线与守护测试，会短时影响部署主链路。
- 必须按“SSH 下沉 → 引擎上移 → 编排接线”顺序推进，避免中间态编译断裂。
- 每步提交后跑全量门禁（fmt / clippy / test / layering / e2e）。

---

## 五、军规符合性评估结论（2026-12-07 全量排查）

| 军规 | 结论 | 依据 |
|------|------|------|
| 一 网关唯一收口 | ✅ 符合 | CLI 仅依赖 core/platform/base/gateway；`TcpStream` 仅用于回环 `/health` 自检（serve/ui/deploy，已被 C1 豁免）；无厂商 URL |
| 二 引擎插件化 | ✅ 符合 | orchestration/gateway 无 `InferenceEngine::` 字面量（仅注释）；注册表内置 llama.cpp + strata + vLLM 三个 |
| 三 多云驱动 + provider⟂engine | ❌ 违规 | provider→engine 依赖（91 处），见 §2.1–2.3 |
| 四 平台差异收敛 | ⚠ 部分违规 | 3 处生产代码 `cfg(unix)`，见 §2.4；其余在 test 模块 |
| 五 依赖方向自上而下 | ❌ 违规 | provider→engine 与军规五冲突，见 §2.1–2.3；core/base 语义倒置见 §2.6；其余 crate 方向正确 |
| 六 五层完整与职责边界 | ⚠ 部分违规 | 五层文件齐备；session 不感知算力；gateway 不实现推理；但 core/base 职责倒置（§2.6） |
| 七 验证门禁 | ✅ 符合 | CI verify 任务 + layering 23 用例全绿 |
| 八 错误契约与回滚 | ✅ 基本符合 | MnError 20 变体 + code/exit_code/is_retryable；provision 失败 park_failed_instance 回滚；三段式 suggest；unwrap 密度为观察项 §2.5 |
| 九 状态机与生命周期 | ✅ 符合 | `base/state.rs::transition` 白名单迁移 + InvalidTransition；Failed→Ready 放行；台账原子写 |
| 十 安全红线 | ✅ 符合 | config show 脱敏；gateway.key 0600；curl `--max-redirs 0`；测试用注入 ConfigStore + tmpdir |

**总体结论**：10 条军规能覆盖架构边界（分层/依赖/插件化/平台收敛）与功能底线（错误契约/状态机/安全），可有效防止架构与功能被误导破坏。当前阻断性违规有两类：**provider 与 engine 未解耦（军规三/五，§2.1–2.3）** 与 **core/base 分层语义倒置（军规六，§2.6）**；另有 3 处生产代码平台分支（军规四，§2.4）需一并清理。建议按 §三 四步重构（前两步解耦 provider/engine，第三步编排接线，第四步 core/base 归位），重构完成后再把 C5 白名单收紧为 `provider → core + platform`、C7 加强为禁止 `mangosteen_engine::`。