# Mangosteen 项目军规（架构看护 11 条）

> 军规是红线，不是建议。违反军规的实现，无论功能是否“跑通”，一律回滚重写。
> 军规由项目维护者制定，任何成员（含 AI 助手）不得绕过。
> 本文 11 条为最核心的架构看护原则，聚焦“架构不被腐化、功能不被破坏”，在精不在多。

---

## 军规一：网关唯一收口

**条文**

所有算力操作（部署、推理转发、模型下载调度）必须经 `mangosteen-gateway` 唯一 HTTP 收口。CLI 与 WebUI **严禁**直连推理引擎（`mangosteen-engine`）或云厂商 API（compshare / autodl 等）；CLI 的 `Cargo.toml` 不得依赖 `engine`/`provider`，源码不得出现厂商 API 地址或自建 TCP 连接。

**检查方式**

- `c1_cli_does_not_depend_on_execution_crates`
- `c1_cli_sources_do_not_import_execution_crates`
- `c1_cli_does_not_talk_to_vendors_directly`

---

## 军规二：推理引擎插件化

**条文**

推理引擎（llama.cpp / strata / vLLM / 未来新增）的全部差异化行为（权重下载、启动参数拼装、就绪探测、停止逻辑、诊断输出）必须收敛在该引擎自己的 `EnginePlugin` 实现内。编排主链路（`orchestration`/`gateway`）**严禁**出现 `InferenceEngine::` 字面量分支。新增引擎 = 新增 `crates/engine/src/<engine>.rs` + `lib.rs` 注册 + 注册表一行，主链路一行不动。

> 注意：仅禁止枚举字面量不够。通过调用引擎专属函数（如 `is_qwen4_family(...)`）或硬编码家族名实现的特化，同样违反本条；具体判据见军规十一。

**检查方式**

- `c3_engine_differences_are_pluginized`
- `c3_engine_registry_is_single_source`
- `c3_unimplemented_engines_are_absent_from_registry`
- `c3_orchestration_has_no_engine_family_specialization`

---

## 军规三：多云驱动抽象，provider 与 engine 独立

**条文**

新增云服务商仅通过实现 `ProviderDriver` 接口、导出 `pub static REGISTRATION`、在 `BUILTIN_PROVIDER_REGISTRATIONS` 静态清单加一行接入；**注册表构建逻辑与编排 / 网关 / CLI 一行不动**（与引擎静态注册同构，见军规十一）。按配置的 `driver` 名选择实现，禁止 `if driver == "xxx"` 式厂商分支。

`provider` 是**云实例节点供应者**，只负责节点的创建 / 删除 / 开关机 / 查询 / 复用与 SSH 隧道；**不运行模型、不启停推理引擎、不下载模型**。
`engine` 持有推理引擎的全部生命周期；`provider` 与 `engine` **平级独立、互不依赖**，二者的串联编排由第三层 `orchestration` 完成。

> ✅ 2026-12-07 已归位：原 `crates/provider/src/orchestrator.rs` 的 91 处 `mangosteen_engine::` 引擎执行逻辑已全部上移到 `engine::node`，provider 源码 `mangosteen_engine::` 引用为 0（C7 守护）。引擎预下载经 `OrchestratorConfig::engine_pre_download` 钩子由编排层注入。重构依据见 `docs/REFACTOR-RESPONSIBILITY-AND-DEPENDENCY.md`。
> ✅ 2026-12-08 云厂商静态注册已落地：`registry.rs` 遍历 `BUILTIN_PROVIDER_REGISTRATIONS` 构建，compshare 与通用 REST 均为清单项，框架管理代码厂商字面量清零。

**检查方式**

- `c7_provider_does_not_run_models`（重构后加强为：provider 源码不得出现 `mangosteen_engine::`）
- `c7_engine_plugin_is_the_only_runtime_contract`
- `c7_provider_registry_is_vendor_agnostic`（清单外 registry.rs 不得出现厂商特化，REST 兜底必须最后）
- `c7_provider_drivers_export_static_registration`（专用驱动导出 REGISTRATION，上层不重复定义清单）

---

## 军规四：平台差异收敛

**条文**

所有平台差异（`cfg(target_os)`、`cfg!(target_os)`、`cfg(unix)`、`cfg(windows)`、`libc::`、`windows_sys::`）必须只出现在 `mangosteen-platform`、`mangosteen-cli` 终端控制，以及 `mangosteen-base` 的 `fs.rs` / `paths.rs` / `docconv.rs` 三个 OS 触点文件中（2026-12-07 core/base 语义归位：原子写/路径发现/文档转换命令选择下沉 base，方案 R）；`core`/`gateway`/`session`/`engine`/`provider`/`orchestration` 生产代码禁止出现平台分支或直接调平台 API（测试模块内的 `cfg` 不算违规）。路径一律用 `PathBuf`，外部命令经 `platform::process`。

**检查方式**

- `c2_core_has_no_platform_branches`（剥测试模块后扫描）
- `c2_gateway_has_no_platform_branches`
- `c2_base_has_no_platform_branches`（fs/paths/docconv 白名单）
- `c2_core_no_direct_syscall_deps`（core 不得直接依赖 libc/windows-sys）
- `c2_platform_code_is_centralized`（base::fs.rs 豁免）

---

## 军规五：依赖方向自上而下

**条文**

各 crate 依赖方向必须严格自上而下，禁止反向依赖。2026-12-07 core/base 语义归位后（`base` = 与业务无关的纯基础能力、`core` = 业务基础逻辑）：

- **`base` 不依赖任何自家 crate（依赖图最底层）**；
- `platform` → `base`；
- `core` → `base` + `platform`；
- `session` → `core` + `platform`（+ base）；
- **`engine` → `core` + `platform`（+ base）**：承载引擎插件与远端节点上的引擎生命周期（`engine::node`）；
- **`provider` → `core` + `platform`（+ base），与 `engine` 平级独立、互不依赖**：只做云实例节点供给（CRUD / 开关机 / SSH 引导 / 隧道）；引擎预下载经 `OrchestratorConfig::engine_pre_download` 钩子由编排层注入；
- `orchestration` → `core` + `platform` + `base` + `session` + `engine` + `provider`：持有编排接缝 `engine_ops`（provider 解析节点 → engine 执行引擎操作）；
- `gateway` → `core` + `platform` + `base` + `session` + `orchestration` + `engine` + `provider` + `webui`；
- `cli` → `core` + `platform` + `base` + `gateway`；
- `webui` 无 Rust 依赖。

> 2026-12-07 provider/engine 职责归位落地：provider 源码不得出现
> `mangosteen_engine::`（C7 加固守护）；SSH/远端执行底座在
> `platform::remote`（engine 与 provider 平级共用）。

**检查方式**

- `c5_dependency_direction_is_top_down`（白名单：core→[base,platform]、platform→[base]、base→[]、provider→[core,platform,base] 无 engine）
- `c5_base_does_not_depend_on_execution_or_gateway`（含禁止 core/platform）
- `c8_base_is_below_core`（钉死 base 不依赖 core、core 必须依赖 base）

---

## 军规六：五层架构完整与职责边界

**条文**

维护五层（交互 / 网关 / 编排 / 执行供应 / 基础支撑）完整，各层职责不可越界：

- `session` 只记录状态、**不感知算力来源**；
- `gateway` 不实现推理、只做路由与协议适配；
- **`base` 只放与业务无关的纯基础能力（错误契约/时间/脱敏/GGUF 解析/路径/文件原语/JSON 存储/访问控制），业务领域类型（`Config`/`ModelSpec`/`DeploymentPlan`/模型下载/量化/台账）一律在 `core`**（2026-12-07 语义归位）；
- `provider` 不运行模型（见军规三）；
- `engine` 不向上层暴露 HTTP。

基线定义的模块/类型必须真实存在于代码中，重构不得误删。

**检查方式**

- `c6_five_layer_architecture_is_complete`
- `c6_session_layer_does_not_know_about_compute`

---

## 军规七：验证门禁不可跳过

**条文**

任何合并前改动必须依次通过三道门禁，缺一不可：

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

架构违规改动即使门禁全绿也无效——门禁验证代码质量，军规验证架构边界，必须回滚重写。

**检查方式**

- CI `release.yml` `verify` 任务
- 五级校验：fmt → clippy → test → layering → e2e

---

## 军规八：错误契约与失败回滚不变量

**条文**

所有失败必须走统一错误模型 `MnError`（含稳定 `code()` 与 `exit_code()`），禁止 `unwrap`/`panic` 兜底或吞错误；`provision()` 返回 `Err` 时云端不得残留本次创建的任何资源，回滚失败必须把**残留实例 ID + 手工清理命令**写入错误消息；错误消息遵循三段式（现象 / 上下文 / 建议），`output::suggest()` 不留“未知错误”。

**检查方式**

- DESIGN.md §15 错误处理与降级
- `MnError::is_retryable()` 单测
- e2e 失败清理链路

---

## 军规九：状态机与生命周期原子转换

**条文**

部署状态必须按状态机合法路径推进（不跳过 Starting 直接 Running、终态不可复活、Failed → Ready 仅经探测自愈）；台账每次状态变更立即原子落盘（临时名唯一：pid + seq + nanos）；停止/销毁按“停进程 → 关机 → 关隧道”顺序，销毁前必先关机。

**检查方式**

- DESIGN.md §9.5 状态机、§9.4 生命周期
- `orchestration` 状态机单测
- 台账原子写测试

---

## 军规十：安全红线与测试约束

**条文**

密钥绝不回显原文、绝不写入群聊/公开网页/Git，只存用户本机配置（文件权限 `0600`）；`config show` 脱敏；HTTP 认证头不进进程参数列表，curl 使用 `--max-redirs 0` 防重定向泄露。**测试严禁写真实配置**，种子写入必须用注入的 `ConfigStore`。

**检查方式**

- `COMMANDS.md` 第五章安全红线
- MEMORY.md 测试约束
- 所有 curl 调用统一由 `mangosteen_platform::curl::{args, shell_prefix}` 构造，其中强制注入 `--max-redirs 0`（2026-12-07 加固，覆盖 engine 探活、vLLM 脚本、orchestration 兜底模板与网关转发）

---

## 军规十一：框架扩展优先于上层特化

**条文**

新增模型/引擎适配时，差异化行为一律按以下顺序落位，**严禁反向**，修改核心调度框架（`orchestration` 的部署/下载/健康检查链路）必须是最后手段：

1. **现有插件钩子**：先用 `EnginePlugin` 已有能力（`download_model` / `probe_ready` / `ready_budget_secs` / `stop_on_port` / `adapt_launch_args` 等）表达差异；
2. **扩展框架能力**：若现有钩子不足，在 `EnginePlugin` trait 增加**通用能力**（如 `model_provisioning`、`prepare_engine_managed_model`、`health_poll_slice_secs`、`health_poll_hint`），给默认实现保证其它引擎行为零变化，再由目标引擎覆写；
3. **公共业务流程上升框架**：仅当该行为对所有引擎同构（如统一的心跳、进度通道、状态机）时才写进框架；
4. **禁止上浮**：编排层/网关不得出现引擎名、模型家族名、量化名硬编码，不得直接调用引擎专属模块函数（`mangosteen_engine::strata::*` 等），不得在编排层拼装引擎专属 shell 脚本或进度文案。编排层只做「问插件 → 按通用语义调度」。

**为什么单列一条**

军规二只检查 `InferenceEngine::` 字面量。2026-12-07 qwen4 适配通过 `is_qwen4_family(&extra_args)` 调用、清理脚本与轮询分支把引擎差异写进 `provision.rs`，绕过了旧检查。教训：特化不只有 `if engine == X` 一种形态，**家族判定函数 + 专属字符串同样腐化框架**。

**配套机制：静态注册 + 按名称选择（2026-12-07 加固）**

上层不得持有具体引擎类型（如 `LlamaCppEngine`）。框架在 `mangosteen-engine` 提供统一的静态注册接口：

1. 每个推理引擎在自身模块导出 `pub static REGISTRATION: EngineRegistration`，声明 `engine`（推理名称）与工厂函数；
2. `BUILTIN_REGISTRATIONS` 是内置清单的**唯一来源**，新增引擎只加一行引用；
3. 框架用 `EngineRegistry::builtin(&EngineBuildContext)` 从清单实例化；上层只装配通用上下文；
4. 部署时按推理名称选插件：`EngineRegistry::by_name(name)` / `plugin_for_name(name)`，未知名称明确拒绝；
5. 上层（orchestration / gateway / provider / cli）禁止出现具体引擎 struct 名，`c3_no_concrete_engine_types_outside_engine` 守护该约束。

> 同一模式已推广到云厂商（2026-12-08）：`ProviderRegistration` / `BUILTIN_PROVIDER_REGISTRATIONS` / `ProviderBuildContext` 与引擎一一对应；`registry.rs` 只按 `driver` 名从清单选工厂，compshare 与通用 REST 均为清单项。新增云厂商 = 实现 + 导出 `REGISTRATION` + 清单加一行，`registry.rs` 构建逻辑与上层零感知。

**检查方式**

- `c3_orchestration_has_no_engine_family_specialization`（禁直接引用引擎模块、禁家族/量化名字面量、确认通用钩子存在）
- `c3_no_concrete_engine_types_outside_engine`（上层零具体引擎类型引用）
- `c2_platform_code_is_centralized`（同时扫 `cfg(unix)` / `std::os::unix` 等平台分支，不再只扫 `libc::`）
- `c7_provider_registry_is_vendor_agnostic` / `c7_provider_drivers_export_static_registration`（云厂商静态注册守护）
- 新增适配的 code review：钩子不足时先扩展 trait 并给默认实现，禁止直接改编排主链路
- 回归门禁：其它引擎的默认能力测试必须通过（证明扩展没有改变已有模型行为）

**案例（2026-12-07）**

qwen4 的四类差异均下沉插件：下载所有权（`model_provisioning` → `EngineManaged`）、旧布局清理（`prepare_engine_managed_model`）、就绪轮询切片/文案（`health_poll_slice_secs` / `health_poll_hint`），编排层删除全部 `is_qwen4_family` 调用。

---

## 附：军规维护

- 新增军规需项目维护者确认，追加到本文档并注明日期与案例；军规十一（2026-12-07，qwen4 适配绕过 C3 检查案例）；
- 每次违规复盘后，若教训具有普适性，应沉淀为新的军规条目；
- 本文档与 `docs/COMMANDS.md`（指令）、`docs/DESIGN.md`（设计）、`docs/REFACTOR-RESPONSIBILITY-AND-DEPENDENCY.md`（重构依据）并列，均为强制约束。