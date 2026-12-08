# 架构军规符合性评审报告（2026-12-07）

> 依据：`docs/RULES.md`（架构看护 10 条 + 新增军规十一）
> 范围：重构（core/base 归位、provider/engine 职责归位、模型下载下沉 core）完成后的全量排查
> 方法：源码静态扫描（剥离注释/字符串/测试模块）+ 依赖清单核对 + layering 守护测试 + 门禁验证

---

## 一、结论摘要

| 军规 | 主题 | 评审结论 | 说明 |
|------|------|----------|------|
| 一 | 网关唯一收口 | ✅ 符合 | CLI 仅依赖 core/platform/base/gateway，源码无 engine/provider 引用、无厂商 API |
| 二 | 推理引擎插件化 | ✅ 符合（经修正） | 曾有 qwen4 家族特化绕过检查，已下沉插件；见军规十一 |
| 三 | 多云驱动 + provider⟂engine | ✅ 符合（经修正） | provider 源码 `mangosteen_engine::` = 0 |
| 四 | 平台差异收敛 | ✅ 符合（经修正） | provider 2 处 `cfg(unix)` 已下沉 `platform::fs` |
| 五 | 依赖方向自上而下 | ✅ 符合 | 各 crate 依赖均在白名单内，base 为最底层 |
| 六 | 五层架构完整与职责边界 | ✅ 符合 | 模块/类型齐备，session 不感知算力 |
| 七 | 验证门禁不可跳过 | ✅ 符合 | fmt/clippy/test 三级门禁全绿 |
| 八 | 错误契约与失败回滚 | ✅ 符合 | 生产代码 unwrap 密度 0.6/kloc（阈值 3），无 panic! 兜底 |
| 九 | 状态机原子转换 | ✅ 符合 | 状态变更走 StateStore 原子落盘 |
| 十 | 安全红线与测试约束 | ✅ 符合（经修正） | 密钥不回显、配置 0600；curl 统一由 `platform::curl` 构造，`--max-redirs 0` 全覆盖 |
| 十一 | 框架扩展优先于上层特化 | ✅ 符合（新增并加固） | 本次评审催生；静态注册 + 按名称选择消除上层具体引擎依赖，详见 §二/§四 |

**总评**：11 条军规当前均符合。评审中发现并修正 4 类问题（§二），随后将 3 条「不阻断残余提示」全部整改（§四）：curl 安全参数统一、C2 守护补齐平台分支维度、引擎静态注册 + 按推理名称选择。新增 2 条守护测试，无遗留违规。

---

## 二、本次评审发现并修正的问题

### 问题 1【军规二/十一 · 高危】编排层引擎家族特化绕过检查

- **现象**：`provision.rs` 曾用 `if mangosteen_engine::strata::is_qwen4_family(...)` 直接判定模型家族，并在编排层拼装 qwen4 专属清理 shell 脚本与就绪轮询分支。
- **为何绕过旧检查**：军规二/守护测试只扫 `InferenceEngine::` 字面量，而该写法通过调用引擎专属函数 + 硬编码家族字符串实现特化，完全不含枚举字面量。
- **修正**：四类差异全部下沉插件（qwen4）：
  - 下载所有权 → `EnginePlugin::model_provisioning()`（`EngineManaged`）
  - 旧布局清理 → `EnginePlugin::prepare_engine_managed_model()`
  - 就绪轮询切片 → `EnginePlugin::health_poll_slice_secs()`
  - 进度文案 → `EnginePlugin::health_poll_hint()`
  - 编排层删除全部 `is_qwen4_family` 调用与专属脚本。
- **防复发**：新增守护 `c3_orchestration_has_no_engine_family_specialization`（禁直接引用 `mangosteen_engine::strata::/vllm::`、禁家族/量化名字面量、确认通用钩子存在）。

### 问题 2【军规四 · 中危】provider 生产代码直接调用平台 API

- **现象**：`provider/src/orchestrator.rs` 有 2 处 `#[cfg(unix)]` + `std::os::unix::fs::PermissionsExt`（TLS 证书 0644、known_hosts 0600）。
- **修正**：改用 `mangosteen_platform::fs::set_permissions_mode(path, mode)`，平台差异收敛到 base/platform 的 OS 触点。
- **修正后核对**：provider 生产代码 `cfg(unix)` / `std::os::unix` / `PermissionsExt` 均为 0。

### 问题 3【文档一致性 · 低危】RULES.md 过时违规警示

- **现象**：军规三仍写「⚠ 当前 provider 存在 91 处 `mangosteen_engine::`，属违规」，与重构完成状态矛盾。
- **修正**：改为「✅ 2026-12-07 已归位，引用为 0（C7 守护）」。

### 问题 4【文档一致性 · 低危】provision.rs doc 指向已迁移函数

- **现象**：`download_all_node_models` 文档注释仍指向 `mangosteen_provider::orchestrator::download_model_node`（该函数已迁至 core）。
- **修正**：改为 `mangosteen_core::remote_model_download::download_model_node_inner`，并同步校验语义描述。

---

## 三、当前架构依赖图（复核结果）

```
base  （最底层，无任何自家依赖）
  ↑
platform ──────┐
  ↑            │
core ──────────┤
  ↑       ↑    │
engine  provider│  （平级独立，互不依赖）
  └──┬────┘    │
orchestration ←┘  （编排接缝 engine_ops 串联 engine + provider）
  ↑
gateway
  ↑
cli / webui
```

- provider 与 engine 无互相引用（双向 grep 均为 0）。
- engine 的 SSH/远端底座 re-export 自 `platform::remote`。
- 模型下载执行在 `core::remote_model_download`，调度在 orchestration。

---

## 四、残余项复核：三条已全部修正（2026-12-07 23:xx）

原报告的三条「不阻断提示」已按本次要求完成整改，均已纳入守护测试：

1. **【军规十 · 已完成】curl `--max-redirs 0` 统一到 platform**
   - 新增 `mangosteen_platform::curl::{args, shell_prefix, NO_REDIRECT_ARGS}`，所有带 Bearer 头的 curl 一处强制禁重定向。
   - 替换点：`engine/plugin.rs`（默认 probe_ready + `probe_https_local`）、`engine/llama_cpp.rs`、`engine/strata.rs`、`engine/vllm.rs`（远端启动脚本幂等探活）、`orchestration/provision.rs`（兜底 probe + 去重探活）、`platform/remote.rs::http_with_key_full`、`gateway/http/{upstream,upstream_models,relay}.rs`。
   - `provider/drivers/curl.rs` 原有显式设置保持不变；`platform::curl` 单测断言参数顺序与禁重定向存在。

2. **【守护盲区 · 已完成】C2 扫描维度补齐**
   - `c2_platform_code_is_centralized` 现在扫描 `libc::` / `windows_sys::` / `cfg(target_os` / `cfg!(target_os` / `cfg(unix)` / `cfg(windows)` / `std::os::unix` / `std::os::windows` / `PermissionsExt` / `from_mode(`。
   - 先 `strip_test_modules`（测试夹具允许平台分支），再 `strip_comments_and_strings`；base 白名单扩为 `fs.rs` / `paths.rs` / `docconv.rs`。

3. **【军规二 · 已完成】上层去除具体引擎类型依赖**
   - 框架新增静态注册接口：`EngineRegistration`（`engine` + `factory`）、各插件导出 `pub static REGISTRATION`、`BUILTIN_REGISTRATIONS` 为内置清单唯一来源。
   - `EngineRegistry::builtin(&EngineBuildContext)` 从清单实例化；`EngineBuildContext::from_config(&config, engine_path, log_dir)` 只传通用配置值。
   - 部署按推理名称选插件：`EngineRegistry::by_name(engine.id())`（deploy/provision/runprobe）、`plugin_for_name` / `builtin_plugin_by_name`（无状态调用方）。
   - `runtime.rs` 的 `local_engine: LlamaCppEngine` 与 `gateway.rs` 的 `LlamaCppEngine::from_config(...)` 已删除；上层具体引擎类型引用归零。
   - 新增守护 `c3_no_concrete_engine_types_outside_engine`；`c3_unimplemented_engines_are_absent_from_registry` 改为校验静态清单；RULES.md 军规十/十一同步补充检查口径。

---

## 五、门禁验证记录

```
cargo fmt --all -- --check                       ✅
cargo clippy --workspace --all-targets -- -D warnings  ✅
cargo build --workspace                          ✅
cargo test --workspace                           ✅ 全绿（1105 passed / 3 ignored）
cargo test -p mangosteen-cli --test layering     ✅ 28 passed（新增 2 条云厂商静态注册守护）
cargo test -p mangosteen-provider                ✅ 294 passed（新增 new_vendor_registers_without_framework_change）
cargo test -p mangosteen-platform                ✅ 新增 curl 参数守护通过
cargo test -p mangosteen-core                    ✅ 243 passed
cargo test -p mangosteen-engine                  ✅ 53 passed（新增按名称选择单测）
```

---

## 六、行动清单

| 优先级 | 事项 | 状态 |
|--------|------|------|
| P0 | 编排层 qwen4 家族特化下沉插件 + 新增守护 | ✅ 已完成 |
| P0 | provider 2 处平台 API 直调下沉 platform::fs | ✅ 已完成 |
| P1 | 新增军规十一并写入 RULES.md | ✅ 已完成 |
| P2 | RULES.md / provision.rs 过时文档修正 | ✅ 已完成 |
| P2 | 补齐 curl 探活 `--max-redirs 0`（platform 统一封装） | ✅ 已完成 |
| P2 | C2 守护增加 `cfg(unix)` 扫描维度 | ✅ 已完成 |
| P3 | runtime.rs 去除 `LlamaCppEngine` 编译期依赖 | ✅ 已完成（静态注册 + 按名称选择） |

---

## 七、云厂商静态注册与按名称选择（2026-12-08 补充评审）

### 分析结论

引擎侧已完成静态注册改造，但 provider 侧仍是旧模式：`registry.rs::build_one` 用
`if crate::compshare::handles(&pc.driver)` 硬编码分流，其余走通用 REST profile。
这与引擎改造前的 `match InferenceEngine::` 完全同构，属于军规三/十一的同类违规：

- 新增厂商必须改 `registry.rs` 的 `build_one` 与 `diagnose` 两处分支；
- 厂商专属错误文案（申请链接、公钥提示）散落在框架管理文件里；
- `diagnose` 与 `build` 各写一套分流，容易「诊断说可用、实际注册失败」漂移。

### 改造内容（与引擎一一对齐）

| 引擎侧 | provider 侧 | 说明 |
|--------|-------------|------|
| `EngineRegistration` | `ProviderRegistration` | `driver` + `factory` |
| `EngineBuildContext` | `ProviderBuildContext` | 通用构造参数，上层不认识具体类型 |
| `BUILTIN_REGISTRATIONS` | `BUILTIN_PROVIDER_REGISTRATIONS` | 清单唯一来源 |
| 各引擎 `pub static REGISTRATION` | `compshare::REGISTRATION` | 厂商自声明 |
| `EngineRegistry::by_name` | 按 `pc.driver` 遍历清单匹配 | 部署按名称选择 |
| `c3_*` 守护 | `c7_provider_registry_is_vendor_agnostic` / `c7_provider_drivers_export_static_registration` | 清单外零厂商字面量 |

- `registry.rs` 生产代码的厂商字面量清零；`build_registry_with_registrations()` 提供注入清单的通用入口。
- compshare 的私钥解析与申请引导文案下沉到 `compshare` 模块；REST 降级为清单最后的 `REST_REGISTRATION` 兜底项（专用协议优先，避免假就绪）。
- `diagnose` 复用同一 `build_one` 路径，消除诊断/构建漂移。

### 新增云厂商的接入步骤（框架 0 改动）

1. 新建 `crates/provider/src/<vendor>/` 模块，实现 `mangosteen_core::cloud::ProviderDriver`；
2. 在模块内导出 `pub static REGISTRATION: ProviderRegistration { driver: "<vendor>", factory: ... }`；
3. 在 `BUILTIN_PROVIDER_REGISTRATIONS` 清单加一行引用（放在 REST 兜底项之前）；
4. 配置侧写 `providers.<name>.driver = "<vendor>"` 及 `secret` / `options`。

`registry.rs`、`CloudOrchestrator`、网关、编排器、CLI 均无需改动。若厂商 API 完全符合
通用 REST profile，连代码都不用写——直接在配置的 `profile` 段描述端点与字段映射即可。

### 验证

- `registry::tests::new_vendor_registers_without_framework_change`：注入仅含自定义厂商的清单，
  框架代码不变即完成识别与注册。
- `c7_provider_registry_is_vendor_agnostic`：清单之外的 `registry.rs` 生产代码不得出现厂商字面量，
  且 REST 兜底必须排在专用驱动之后。
- `c7_provider_drivers_export_static_registration`：专用驱动必须导出 `REGISTRATION`，
  上层 crate 不得重复定义清单。

