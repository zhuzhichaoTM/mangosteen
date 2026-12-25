# Mangosteen 项目军规（架构看护 11 条）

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

## 军规二：推理引擎插件化与框架扩展优先

**条文**

推理引擎（llama.cpp / strata / vLLM / 未来新增）的全部差异化行为（权重下载、启动参数拼装、就绪探测、停止逻辑、诊断输出）必须收敛在该引擎自己的 `EnginePlugin` 实现内。编排主链路（`orchestration`/`gateway`）**严禁**出现 `InferenceEngine::` 字面量分支。

> 注意：仅禁止枚举字面量不够。通过调用引擎专属函数（如 `is_qwen4_family(...)`）或硬编码家族名/量化名实现的特化，同样违反本条——特化不只有 `if engine == X` 一种形态，**家族判定函数 + 专属字符串同样腐化框架**。

新增引擎 = 新增 `crates/engine/src/<engine>.rs` + `lib.rs` 注册 + 注册表一行，主链路一行不动。

**扩展优先级（严禁反向）**：新增模型/引擎适配时，差异化行为一律按以下顺序落位，修改核心调度框架（`orchestration` 的部署/下载/健康检查链路）必须是最后手段：

1. **现有插件钩子**：先用 `EnginePlugin` 已有能力（`download_model` / `probe_ready` / `ready_budget_secs` / `stop_on_port` / `adapt_launch_args` 等）表达差异；
2. **扩展框架能力**：若现有钩子不足，在 `EnginePlugin` trait 增加**通用能力**（如 `model_provisioning`、`prepare_engine_managed_model`、`health_poll_slice_secs`、`health_poll_hint`），给默认实现保证其它引擎行为零变化，再由目标引擎覆写；
3. **公共业务流程上升框架**：仅当该行为对所有引擎同构（如统一的心跳、进度通道、状态机）时才写进框架；
4. **禁止上浮**：编排层/网关不得出现引擎名、模型家族名、量化名硬编码，不得直接调用引擎专属模块函数（`mangosteen_engine::strata::*` 等），不得在编排层拼装引擎专属 shell 脚本或进度文案。编排层只做「问插件 → 按通用语义调度」。

**配套机制：静态注册 + 按名称选择**

上层不得持有具体引擎类型（如 `LlamaCppEngine`）。框架在 `mangosteen-engine` 提供统一的静态注册接口：

1. 每个推理引擎在自身模块导出 `pub static REGISTRATION: EngineRegistration`，声明 `engine`（推理名称）与工厂函数；
2. `BUILTIN_REGISTRATIONS` 是内置清单的**唯一来源**，新增引擎只加一行引用；
3. 框架用 `EngineRegistry::builtin(&EngineBuildContext)` 从清单实例化；上层只装配通用上下文；
4. 部署时按推理名称选插件：`EngineRegistry::by_name(name)` / `plugin_for_name(name)`，未知名称明确拒绝；
5. 上层（orchestration / gateway / provider / cli）禁止出现具体引擎 struct 名，`c3_no_concrete_engine_types_outside_engine` 守护该约束。
6. **引擎可选性以注册表为唯一真相源**（2026-12-09）：`InferenceEngine::is_supported()` 只表示「声明支持」，不代表插件已注册。设置页（`/api/settings`）列表必须返回 `registered` 字段（由 `plugin_for_name(name).is_some()` 得出），写入时拒绝未注册引擎；UI 只放行 `registered=true`。禁止把「声明支持」当作「可部署」——否则用户能选到 Ollama（插件已删）或 SGLang/TensorRT（从未适配）这类必死配置。

> 同一模式已推广到云厂商：`ProviderRegistration` / `BUILTIN_PROVIDER_REGISTRATIONS` / `ProviderBuildContext` 与引擎一一对应；`registry.rs` 只按 `driver` 名从清单选工厂，compshare 与通用 REST 均为清单项。新增云厂商 = 实现 + 导出 `REGISTRATION` + 清单加一行，`registry.rs` 构建逻辑与上层零感知。

#### 2026-12-12 强化：扩展零散弹修改（引擎 / 模型 / 媒体后端）

**总原则**：扩展一种新的推理框架、一个新的大模型、一种新的媒体（图像/视频）后端，
**核心框架（core / gateway / provider / orchestration / platform / cli）不允许出现散弹式修改**。
每接一种能力就要在框架多处补 `match` / `if engine == X` / 函数分支，一律视为违反军规、回滚重写。

**1. 引擎元数据由引擎自述，上层按 ID 查询（去枚举化）**

- `mangosteen_core::engine_catalog::EngineId` 是**开放标识**（不是封闭枚举）：任何引擎
  用 `EngineId::new("x")` 即可声明自己的 ID，新增引擎**不得**在 core 新增枚举变体。
- 引擎的形态元数据（展示名 / 能力表 / 模型格式 / 二进制名 / 安装地址来源 / 媒体 provider /
  远端节点依赖）由引擎在 `mangosteen-engine::descriptors` 声明 `EngineDescriptor`，
  经 `install_catalog()` 注册进 core catalog；上层一律按 `EngineId` 从 catalog 查询。
- **严禁**在 core / provider / orchestration / gateway / cli 写按引擎 ID 的元数据
  `match` / `if`（`display_name` / `capabilities` / `recommended_format` / `binary_name`
  等）。`core/src/config.rs` 的 `InferenceEngine` 只是 `EngineId` 的类型别名，不得恢复成枚举。
- `engine_catalog::LEGACY_BOOTSTRAP` 是**冻结的兼容引导表**（供只依赖 core 的 provider
  在引擎初始化前查询），**禁止**为新引擎往里加条目；新引擎只写自己的 descriptor。
- **引擎标识只有一个声明点**：`descriptors.rs` 里该引擎的 `EngineDescriptor.id`。
  `EnginePlugin::descriptor()` 返回该静态量，`engine()` / `capabilities()` 一律从它派生；
  `EngineRegistration` 只**引用**同一 descriptor（`&'static EngineDescriptor`），
  **严禁**再写 `fn engine() -> InferenceEngine` 或 `EngineRegistration { engine: ... }`
  这类重复声明——三处漂移会导致「catalog 说 A、插件说 B」的隐蔽故障。
  本次（2026-12-12）已将 llama.cpp / Strata / vLLM / ComfyUI 四个插件统一收敛，见守护测试
  `c3_engine_id_has_single_source_of_truth`。

**2. 新增引擎的标准动作（框架零改动）**

1. 新建 `crates/engine/src/<engine>.rs` 实现 `EnginePlugin`，导出 `REGISTRATION`；
2. 在 `crates/engine/src/descriptors.rs` 加一条 `EngineDescriptor`（引擎自述元数据）；
3. 在 `crates/engine/src/lib.rs` 的 `mod` 段、`BUILTIN_REGISTRATIONS`、
   `BUILTIN_DESCRIPTORS` 三处各加一行。

模型扩展仍遵循 `mangosteen-models` crate 的既有约定（新增模板文件 + schema，
框架零改动）。以上三处均在 `mangosteen-engine` crate 内部，属预期扩展点。

**3. 媒体生成（图像 / 视频）平台化，不锁定任何后端**

- `/v1/videos/*`、`/v1/images/*` 是**平台能力**：网关 handler / 路由只处理通用请求、
  provider 选择、任务登记与响应归一化，**严禁**出现具体后端名（如 ComfyUI 的
  `/prompt` / `/history` / `/view`、工作流 JSON、权重文件名）。
- 后端差异收敛在 `mangosteen-gateway::media::provider::MediaProvider` 实现内；
  后端选择由 `Config.media` 配置驱动（默认 provider + 按模型的 `model_bindings`），
  引擎 descriptor 的 `media_provider` 声明该引擎的媒体能力归属、供配置绑定与
  能力发现使用；新增后端 = 新增 provider 文件 + `BUILTIN_MEDIA_PROVIDERS` 清单一行
  + 配置引用，网关框架零改动。
- 任务查询 / 下载必须经 `media::job_store` 的不透明 `job_id` 精确还原
  `provider + model + 上游地址`，**禁止**用 `backend_for_model(None)` 猜后端（多模型/多
  provider 时会串台）。

**检查方式（新增）**

- `core` / `provider` / `orchestration` / `gateway` / `cli` 生产源码不得出现
  `match <engine>` / `if engine ==` 形式的元数据分支；`InferenceEngine` 不得恢复成 enum
- `engine_catalog::LEGACY_BOOTSTRAP` 条目数冻结（只含 7 个历史引擎），新引擎不得写入
- 媒体 handler（`gateway/src/http/handlers/media.rs`）与 router 不得出现 ComfyUI 字面量；
  ComfyUI 专属知识只能在 `media/providers/comfyui.rs` 与 `comfyui_proxy.rs`
- 数据驱动守护：catalog 全量 descriptor 的 ID 唯一、媒体 provider 清单 ID 唯一；
  每个 `EnginePlugin` 必须实现 `descriptor()` 且不得手写 `fn engine()`，
  `EngineRegistration` 不得声明 `engine:` 字段

**案例（2026-12-07）**

qwen4 的四类差异均下沉插件：下载所有权（`model_provisioning` → `EngineManaged`）、旧布局清理（`prepare_engine_managed_model`）、就绪轮询切片/文案（`health_poll_slice_secs` / `health_poll_hint`），编排层删除全部 `is_qwen4_family` 调用。

**检查方式**

- `c3_engine_differences_are_pluginized`
- `c3_engine_registry_is_single_source`
- `c3_unimplemented_engines_are_absent_from_registry`
- `c3_orchestration_has_no_engine_family_specialization`（禁直接引用引擎模块、禁家族/量化名字面量、确认通用钩子存在）
- `c3_no_concrete_engine_types_outside_engine`（上层零具体引擎类型引用）
- `c3_settings_engine_availability_uses_registry`（设置页以注册表为引擎可选性真相源）
- `c7_provider_registry_is_vendor_agnostic` / `c7_provider_drivers_export_static_registration`（云厂商静态注册守护）
- 新增适配的 code review：钩子不足时先扩展 trait 并给默认实现，禁止直接改编排主链路
- 回归门禁：其它引擎的默认能力测试必须通过（证明扩展没有改变已有模型行为）

---

## 军规三：多云驱动抽象，provider 与 engine 独立

**条文**

新增云服务商仅通过实现 `ProviderDriver` 接口、导出 `pub static REGISTRATION`、在 `BUILTIN_PROVIDER_REGISTRATIONS` 静态清单加一行接入；**注册表构建逻辑与编排 / 网关 / CLI 一行不动**（与引擎静态注册同构，见军规二）。按配置的 `driver` 名选择实现，禁止 `if driver == "xxx"` 式厂商分支。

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

## 军规四：平台差异内联在 platform 功能文件内

**条文**

所有平台差异（`cfg(target_os)`、`cfg(unix)`、`cfg(windows)`、`libc::`、`windows_sys::`、`std::os::unix`/`std::os::windows`）必须只出现在 `mangosteen-platform` crate。**按功能文件为单位组织**：`docconv.rs`/`fs.rs`/`hardware.rs`/`paths.rs`/`process.rs`/`resmon.rs`/`ssh.rs` 等每个功能一份文件，在该文件内用 `#[cfg(target_os)]` / `#[cfg(unix)]` 分支表达各操作系统差异——打开一个文件即可看到该功能的全貌。

> ⚠️ 2026-12-08 决策回退：曾短暂按操作系统拆成 `src/os/{macos,linux,windows,other}/` 目录，但导致功能散落、难以看全貌，已取消。恢复为「功能文件内 cfg 分支」的原有形式（platform 原始组织方式）。`crates/platform/src/os/` 目录不得存在。

```text
crates/platform/src/
├── docconv.rs     # 文档转换：文件内 #[cfg] 选 textutil / pdftotext / Word COM
├── fs.rs          # 文件权限/磁盘空间：文件内 #[cfg(unix)] / #[cfg(windows)]
├── hardware.rs    # 硬件采集：文件内 #[cfg(target_os)] 选各平台采集函数
├── paths.rs       # 路径解析：文件内 #[cfg] 选各平台目录约定
├── process.rs     # 进程管理：文件内 #[cfg] 选信号/查找/端口探测实现
├── resmon.rs      # 资源采样：文件内 #[cfg] 选各平台采样 syscall
└── ssh.rs         # SSH 适配：文件内 #[cfg] 选可执行名/askpass 脚本
```

编译发布件时 `cargo build --target <triple>` 只展开当前 target 的 `#[cfg]` 分支，其他平台代码不进发布件；发布矩阵必须覆盖 macOS（x86_64/aarch64）、Linux（x86_64/aarch64）、Windows（x86_64-msvc）。

`core`/`gateway`/`session`/`engine`/`provider`/`orchestration` 生产代码禁止出现平台分支或直接调平台 API（测试模块内的 `cfg` 不算违规）；仅 `mangosteen-cli` 的终端控制允许例外。路径一律用 `PathBuf`，外部命令经 `platform::process`。

**检查方式**

- `c2_platform_os_differences_are_in_feature_files`（os 目录不存在 + 关键功能文件内含 cfg 分支 + platform 保留 target-specific 依赖）
- `c2_release_matrix_covers_all_os_targets`（五大交叉编译 target 全覆盖）
- `c2_core_has_no_platform_branches` / `c2_gateway_has_no_platform_branches`
- `c2_core_no_direct_syscall_deps`（core 不得直接依赖 libc/windows-sys）
- `c2_platform_code_is_centralized`（除 CLI 终端控制外，OS 差异只在 platform）

---

## 军规五：依赖方向自上而下，platform 是唯一底层

**条文**

各 crate 依赖方向必须严格自上而下，禁止反向依赖。2026-12-08 `base` 与 `platform` 融合为单层 `platform` 后：

- **`platform` 不依赖任何自家 crate**：唯一最底层，承载系统相关基础能力与 OS 差异（内联在各功能文件内 cfg 分支）；
- **`core` → `platform`**：业务基础逻辑层，GGUF 解析、模型规格推导、量化词表、模型台账、下载/量化与远端模型下载执行均在此层；
- `session` → `core` + `platform`：只记录状态，不感知算力来源；
- **`engine` → `core` + `platform`**：承载引擎插件与远端节点上的引擎生命周期（`engine::node`）；
- **`provider` → `core` + `platform`，与 `engine` 平级独立、互不依赖**：只做云实例节点供给（CRUD / 开关机 / SSH 引导 / 隧道）；引擎预下载经 `OrchestratorConfig::engine_pre_download` 钩子由编排层注入；
- `orchestration` → `core` + `platform` + `session` + `engine` + `provider`：持有编排接缝 `engine_ops`；
- `gateway` → `core` + `platform` + `session` + `orchestration` + `engine` + `provider` + `webui`；
- `cli` → `core` + `platform` + `gateway`；
- `webui` 无 Rust 依赖。

**`mangosteen-base` 已删除**：workspace、各 crate manifest、源码与测试中均不得残留 `mangosteen-base`/`mangosteen_base` 引用。上层直接依赖 `mangosteen-platform` 的公共 API，平台差异由各功能文件内的 cfg 分支在编译期消化，上层无感。

> SSH/远端执行底座在 `platform::remote`，engine 与 provider 平级共用；权限与磁盘空间原语在 `platform::fs`（转发 os 实现）。

**检查方式**

- `c5_dependency_direction_is_top_down`（platform→[]、core→[platform]、上层白名单）
- `c5_base_crate_is_removed`（workspace/manifest/源码零 base 残留）
- `c8_platform_is_the_only_foundation`（platform 叶子 + core 直接依赖 platform + GGUF 归 core）

---

## 军规六：五层架构完整与职责边界

**条文**

维护五层（交互 / 网关 / 编排 / 执行供应 / 基础支撑）完整，各层职责不可越界：

- `session` 只记录状态、**不感知算力来源**；
- `gateway` 不实现推理、只做路由与协议适配；
- **`platform` 是系统基础能力层**：只放与操作系统相关的能力（路径约定、文件权限、进程与信号、硬件采集、资源监控、SSH 适配、文档转换命令选择），差异以 cfg 分支内联在功能文件内；公钥/时间/脱敏/错误契约等无平台差异的通用基础能力也在 platform；
- **`core` 承载大模型与推理能力**：GGUF 解析、量化词表、模型规格推导、模型台账、下载/量化与远端模型下载执行；业务领域类型（`Config`/`ModelSpec`/`DeploymentPlan`）同在 core；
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

**curl 参数按场景分两类，一律由 `mangosteen_platform::curl` 统一构造**（2026-12-09 补齐下载/抓取场景，禁止调用方自行拼 `--location` / `--max-redirs`）：

| 场景 | 构造函数 | 重定向策略 | 是否带认证头 |
|------|----------|-----------|--------------|
| 云 API / 引擎探活 / 网关转发 | `args()` / `shell_prefix()` | `--max-redirs 0`（禁跟随） | 可能带 Bearer（必须 0 跳） |
| 模型下载 / 网页抓取 | `args_follow()` | `--location` + `--max-redirs 5`（有限跳，防循环） | **禁止**带认证头 |

> 为什么下载/抓取不是 0 跳：模型源站（ModelScope/HF）会跳 CDN、网页有短链，0 跳会让功能直接不可用。这两类请求不携带 `Authorization`，30x 跳转不会泄露密钥；`--max-redirs 5` 设上限防循环。带认证头的场景仍强制 0 跳。

**检查方式**

- `COMMANDS.md` 第五章安全红线
- MEMORY.md 测试约束
- `c10_all_curl_calls_use_platform_curl_module`：扫描 `core/download`、`platform/webfetch`、`provider/drivers/curl`，断言走统一模块且无裸 `--location` / `--max-redirs`
- 所有 curl 调用统一由 `mangosteen_platform::curl::{args, args_follow, shell_prefix}` 构造（2026-12-07 建立、2026-12-09 补齐 follow 变体，覆盖 engine 探活、vLLM 脚本、orchestration 兜底模板、网关转发、模型下载与网页抓取）

---

## 军规十一：代码规模受控，禁止腐化

**条文**

1. 单文件物理行数分级上限：生产源码（`crates/*/src/**/*.rs`，不含 `*_tests.rs`）≤ 1500 行；测试夹具（`*_tests.rs`、`crates/*/tests/**/*.rs`）与构建脚本（`build.rs`）≤ 3000 行。均为不可绕过的客观指标，CI 硬门禁。
2. 单个函数入参不得超过 5 个（self 接收者不计）；超出必须用参数对象（XxxParams 结构体）封装，禁止用 `HashMap<String, Value>` 等变相绕过。
3. 新增文件/函数在建库时即受门禁约束，存量违规须清零，不得新增例外。
4. 由 `code_quality.rs` 的 C11/C12/C13 守护，与 C1-C10 同为 CI 硬门禁。

**检查方式**

- `c11_file_size_within_limit`：遍历 `crates/*/src/**/*.rs` + `crates/*/tests/**/*.rs` + `crates/*/build.rs`，按分级上限断言（生产 ≤1500，测试/构建 ≤3000）
- `c11_tiered_limit_self_check`：自检分级判定与扫描覆盖——证明 `tests/`、`build.rs` 确实纳入扫描，防止把超长代码塞进 `tests/` 绕过军规
- `c12_function_param_count_within_limit`：掩码字符串/注释后定位 fn 签名，按括号深度切分参数，排除 self 接收者、泛型、闭包内逗号，断言 ≤ 5；作用于 `src/**/*.rs` 全部文件（含 `*_tests.rs` 同层外挂）
- `c13_guard_self_check`：用**合成函数签名**（6 参数、含 `&self` 接收者、嵌套泛型闭包等）自检 C12 的计数逻辑，不依赖真实代码的 ground truth——存量违规清零后 ground truth 会消失，守护不能因此失效

**案例（2026-12-09）**

ARCH-REVIEW §3.7 识别 8 个巨型文件（生产代码 > 1500 行），内聚性下降；20 处函数入参 > 5。建立 C11/C12/C13 守护后，通过测试外挂、扁平前缀子模块、`include!` 同作用域嵌入完成拆分，并通过 `XxxParams` 参数对象治理全部超标函数；**存量违规已清零**（C11/C12/C13 全绿），后续 AI 自动生成代码受门禁约束，防止架构腐化。

配套守护的源码扫描口径：

- C11（规模）：`crates/*/src/**/*.rs` + `crates/*/tests/**/*.rs` + `crates/*/build.rs`，分级上限生产 1500 / 测试与构建 3000。
- C12（入参）：`crates/*/src/**/*.rs`，**含** `*_tests.rs` 同层外挂——函数入参约束对测试代码同样生效，不因 `#[cfg(test)]` 豁免。
- C1-C10（架构分层）：`crates/*/src/**/*.rs`，**过滤** `*_tests.rs` ——测试夹具里的 `cfg(unix)`、模型家族名、`unwrap()` 不是生产架构违规（layering.rs 的 `crate_sources` 统一过滤）。

三层口径刻意不同：规模约束看物理文件（防绕过），入参约束看所有函数（代码质量），架构约束看生产代码（避免测试夹具误判）。

---

## 附：军规维护

- 新增军规需项目维护者确认，追加到本文档并注明日期与案例；军规二（2026-12-07，qwen4 适配绕过 C3 检查案例，原军规十一；2026-12-09 增加第 6 项「注册表为引擎可选性真相源」；2026-12-12 强化「扩展零散弹修改」：引擎元数据自述 + 开放 EngineId + catalog 查询、媒体生成 provider 平台化不锁定 ComfyUI；同日再强化「引擎标识单一真相源」：descriptor 是唯一声明点，四引擎的 `fn engine()` / `registration.engine` 重复声明已收敛删除）；军规四/五/六（2026-12-08，base 与 platform 融合为单层 platform、OS 差异改回功能文件内 cfg 分支、GGUF 上移 core）；军规八/十（2026-12-09，消除「未知错误」兜底、curl 参数统一构造补齐 follow 变体）；军规十一（2026-12-09，代码规模受控：物理行数 ≤ 1500、函数入参 ≤ 5，C11/C12/C13 守护）；
- 每次违规复盘后，若教训具有普适性，应沉淀为新的军规条目；
- 本文档与 `docs/COMMANDS.md`（指令）、`docs/DESIGN.md`（设计）、`docs/REFACTOR-RESPONSIBILITY-AND-DEPENDENCY.md`（重构依据）并列，均为强制约束。