# Mangosteen 项目军规（架构看护 10 条）

> 军规是红线，不是建议。违反军规的实现，无论功能是否“跑通”，一律回滚重写。
> 军规由项目维护者制定，任何成员（含 AI 助手）不得绕过。
> 本文 10 条为最核心的架构看护原则，聚焦“架构不被腐化、功能不被破坏”，在精不在多。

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

**检查方式**

- `c3_engine_differences_are_pluginized`
- `c3_engine_registry_is_single_source`
- `c3_unimplemented_engines_are_absent_from_registry`

---

## 军规三：多云驱动抽象，provider 与 engine 独立

**条文**

新增云服务商仅通过实现 `ProviderDriver` 接口并注册到 `ProviderRegistry` 接入；编排/网关层不得为单一厂商开专属分支。

`provider` 是**云实例节点供应者**，只负责节点的创建 / 删除 / 开关机 / 查询 / 复用与 SSH 隧道；**不运行模型、不启停推理引擎、不下载模型**。
`engine` 持有推理引擎的全部生命周期；`provider` 与 `engine` **平级独立、互不依赖**，二者的串联编排由第三层 `orchestration` 完成。

> ⚠ 当前 `crates/provider/src/orchestrator.rs` 存在引擎执行逻辑越界（91 处 `mangosteen_engine::`），属违规，重构依据见 `docs/REFACTOR-RESPONSIBILITY-AND-DEPENDENCY.md`。

**检查方式**

- `c7_provider_does_not_run_models`（重构后加强为：provider 源码不得出现 `mangosteen_engine::`）
- `c7_engine_plugin_is_the_only_runtime_contract`

---

## 军规四：平台差异收敛

**条文**

所有平台差异（`cfg(target_os)`、`cfg!(target_os)`、`cfg(unix)`、`cfg(windows)`、`libc::`、`windows_sys::`）必须只出现在 `mangosteen-platform` 与 `mangosteen-cli` 终端控制中；`core`/`gateway`/`base`/`session`/`engine`/`provider`/`orchestration` 生产代码禁止出现平台分支或直接调平台 API。路径一律用 `PathBuf`，外部命令经 `platform::process`。

**检查方式**

- `c2_core_has_no_platform_branches`
- `c2_gateway_has_no_platform_branches`
- `c2_base_has_no_platform_branches`
- `c2_core_does_not_depend_on_platform`
- `c2_platform_code_is_centralized`

---

## 军规五：依赖方向自上而下

**条文**

各 crate 依赖方向必须严格自上而下，禁止反向依赖：

- `core` 不依赖任何自家 crate；
- `platform` → `core`；
- `base` / `session` / `engine` → `core` + `platform`；
- **`provider` → `core` + `platform`（与 `engine` 平级独立，互不依赖）**；
- `orchestration` → `core` + `platform` + `base` + `session` + `engine` + `provider`；
- `gateway` → `core` + `platform` + `base` + `session` + `orchestration` + `engine` + `provider` + `webui`；
- `cli` → `core` + `platform` + `base` + `gateway`；
- `webui` 无 Rust 依赖。

**检查方式**

- `c5_dependency_direction_is_top_down`（白名单需同步：provider 去掉 engine、gateway 加 webui、cli 去掉 session）
- `c5_base_does_not_depend_on_execution_or_gateway`

---

## 军规六：五层架构完整与职责边界

**条文**

维护五层（交互 / 网关 / 编排 / 执行供应 / 基础支撑）完整，各层职责不可越界：

- `session` 只记录状态、**不感知算力来源**；
- `gateway` 不实现推理、只做路由与协议适配；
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

---

## 附：军规维护

- 新增军规需项目维护者确认，追加到本文档并注明日期与案例；
- 每次违规复盘后，若教训具有普适性，应沉淀为新的军规条目；
- 本文档与 `docs/COMMANDS.md`（指令）、`docs/DESIGN.md`（设计）、`docs/REFACTOR-RESPONSIBILITY-AND-DEPENDENCY.md`（重构依据）并列，均为强制约束。