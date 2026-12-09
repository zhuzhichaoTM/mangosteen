# 任务一：Rust 软件架构合理性评审报告

> 评审对象：`/Users/zhuzhichao/Documents/mango-safety/mangosteen`（mangosteen，云端大模型部署客户端）
> 评审视角：Rust 软件架构专家
> 评审范围：workspace 10 个 crate、约 8.8 万行 Rust 源码、`docs/DESIGN.md`/`docs/RULES.md`/`AGENTS.md`/`README.md`
> 评审依据：Rust 2021 workspace、layering 守护测试（30 用例）、门禁（fmt/clippy/test）、依赖图、代码规模与职责分布
> 评审日期：2026-12-08

---

## 一、总评

**结论：架构总体合理且工程纪律强，可运行、可验证；但存在若干结构性债务与文档漂移，建议在不破坏军规的前提下渐进优化。**

- ✅ 五层分层（交互/网关/编排/执行供应/基础）清晰，依赖方向自上而下，`platform` 为唯一叶子底层。
- ✅ 插件化引擎（EnginePlugin + 静态注册）与云厂商静态注册（ProviderRegistration）模式一致、扩展友好。
- ✅ 平台差异收敛到 `platform` 功能文件内 cfg 分支，`src/os/` 目录已取消。
- ✅ 错误契约统一 `MnError`，状态机 + 原子落盘，安全红线（密钥脱敏/0600/curl --max-redirs 0）覆盖。
- ✅ 自动化守护（layering.rs 30 用例）把架构铁律变成可执行断言，CI 五级校验。
- ⚠️ 三个巨型文件（provider/orchestrator 3942、platform/remote 3714、orchestration/lifecycle 3116）承担过多职责，内聚性下降。
- ⚠️ 文档与代码多处漂移（README 仍描述 `crates/device`/`crates/base`/`launch.rs`/Ollama 已实现等过时结构）。
- ⚠️ `models` crate 与 `core` 边界、`engine` 内 `remote` re-export、`unsafe` 集中在 platform，需持续看护。
- ⚠️ `InferenceEngine` 枚举含 Ollama/Sglang/TensorrtLlm 等“未实现”变体，与注册表“只登记已实现”策略存在张力。

---

## 二、架构概览（当前真实状态）

| 层 | crate | 行数 | 职责 |
|----|-------|------|------|
| 一·交互 | session/cli/webui | ~551/7002/6 | 会话、CLI/TUI、内嵌 Web 控制台 |
| 二·网关 | gateway | ~11621 | 唯一 HTTP 收口、协议适配、路由 |
| 三·编排 | orchestration | ~11469 | 评估/决策/部署编排/生命周期 |
| 四·执行供应 | engine/provider | ~5258/18539 | 引擎插件 + 远端执行；云节点供应 |
| 五·基础 | core/models/platform | ~12966/3006/10626 | 领域类型/GGUF/台账/下载；模型模板；OS 适配 |

依赖方向：`platform ← core ← (models, session, engine, provider) ← orchestration ← gateway ← cli`，engine ⟂ provider。layering C5 守护白名单，`mangosteen-base` 已融合进 platform（C5 守护零残留）。

---

## 三、合理性评估（按维度）

### 3.1 分层与依赖方向 —— 合理 ✅

- 五层职责边界清晰，`session` 不感知算力来源（C6 守护）；`gateway` 不实现推理（类型别名 Orchestrator）；`provider` 不运行模型（C7 守护，源码零 `mangosteen_engine::`）；`platform` 叶子节点。
- 依赖方向严格自上而下，C5 白名单断言逐 crate 校验；`models` 与 `core` 平级，避免模型扩展牵动基础 crate。
- **风险**：`gateway` 直接依赖 `engine` 与 `provider`（军规五允许），但使网关编译单元偏重；可考虑仅通过 orchestration 间接访问以进一步瘦身，但这会破坏“网关装配”的现有设计，收益有限，不建议动。

### 3.2 引擎插件化 —— 合理且成熟 ✅

- `EnginePlugin` trait 覆盖下载/探活/启动/停止/就绪预算/模型所有权/准备动作/健康轮询切片与文案，qwen4 四类差异已下沉插件（军规二案例）。
- 静态注册：`BUILTIN_REGISTRATIONS` 唯一清单，`EngineRegistry::builtin/by_name` 按名称选择；上层零具体引擎 struct（C3 守护）。
- `c3_orchestration_has_no_engine_family_specialization` 禁直接引用 `mangosteen_engine::strata::/vllm::` 与家族/量化名字面量，防“家族判定函数 + 专属字符串”腐化。
- **残余张力**：`InferenceEngine` 枚举声明 Ollama/Sglang/TensorrtLlm，但注册表仅登记 llama.cpp/Strata/vLLM。Ollama 已删除插件却保留枚举（台账/配置兼容），Sglang/TensorrtLlm 从未实现。这导致 `is_supported()` 语义分散、设置页可能展示未适配引擎。建议：在 `InferenceEngine` 层面区分 “Registered/Implemented” 与 “Declared/Compat”，或在 settings handler 严格过滤 `is_supported()`，避免用户选到死路。

### 3.3 云厂商抽象 —— 合理，与引擎模式一致 ✅

- `ProviderDriver` + `ProviderRegistration` + `BUILTIN_PROVIDER_REGISTRATIONS`，compshare 专用驱动 + REST 兜底，清单外零厂商字面量（C7 守护）。
- `ARCH-REVIEW-REGISTRY-UNIFICATION.md` 已论证“形同神不似、不建议再抽一层公共框架”，结论 sound：领域语义（失败策略、去重、兜底）不同，强行统一会削弱守护链。**建议维持现状**，仅统一守护模板。

### 3.4 平台适配 —— 合理 ✅（经回退决策）

- OS 差异内联在 `platform` 功能文件内 cfg 分支，`src/os/` 已取消；7 个功能文件（fs/paths/docconv/hardware/process/resmon/ssh）含 cfg；platform 保留 target-specific 依赖。
- `core`/`gateway`/`session`/`engine`/`provider` 生产代码零平台分支（C2 守护，含 libc/windows_sys/std::os 等维度）；CLI 终端控制例外允许。
- `unsafe` 全部收敛在 platform（resmon/fs/process）+ cli/output + gateway CSP 字符串，符合军规四。
- **建议**：`cli/src/output.rs` 的 unsafe（终端控制）应继续保留在 CLI 例外；但建议 platform 提供 `platform::terminal` 封装，进一步收口，降低 CLI 维护成本。

### 3.5 基础层（core）— 合理但内聚性一般 ⚠️

- core 12966 行，聚合 GGUF/模型规格/台账/下载/量化/云抽象/配置/状态/网络/策略/估算/硬件 re-export，职责偏宽。
- `hardware.rs` 仅 re-export platform 类型，避免反向依赖，设计正确但造成“空壳模块”。
- `config.rs` 1732 行，含引擎 URL 表、引擎能力表、InferenceEngine 全部方法，是“上帝模块”风险点。
- **建议**：将 `InferenceEngine` 的能力/URL 表按 engine 维度拆到 engine crate 或 models crate，core 只保留枚举与 parse；降低 core 对具体引擎 knowledge 的耦合。但需谨慎，避免破坏 C5/C8 守护。

### 3.6 模型模板（models crate）— 合理 ✅

- 独立 crate，build.rs 自动扫描 src/，新增模型零框架改动；多 schema（SimpleGguf/Qwen38/Qwen4Vllm/QwenFlashNext）按 engine/data 形态分发。
- `ModelDeploySpec` 作为统一中间表示，下游只消费，不关心模板正文。
- **风险**：models 3006 行中大量测试（lib.rs 2504 行），生产代码约 2067 行；测试与生产同文件，可读性尚可但编译测试慢。非阻断。

### 3.7 巨型文件与内聚性 —— 需优化 ⚠️（P1）

| 文件 | 行数 | 问题 |
|------|------|------|
| provider/src/orchestrator.rs | 3942 | 实例生命周期 + 收尾 + 隧道 + 选点辅助，单一文件过长 |
| platform/src/remote.rs | 3714 | SSH/远端执行/下载脚本/探活/known_hosts 全堆一起 |
| orchestration/src/lifecycle.rs | 3116 | 停止/恢复/中止/回滚/探活全在一个 mod |
| models/src/lib.rs | 2504 | 解析器 + schema + 测试 |
| orchestration/src/provision.rs | 2324 | 云端启动配置 + 实例创建 + 下载 |

**建议**：按职责拆分子模块（如 `lifecycle/{stop,recover,rollback,probe}.rs`、`remote/{ssh,exec,download,probe}.rs`、`orchestrator/{instance,tunnel,candidate}.rs`），保持军规允许的目录层级（不引入同名单目录 nesting 违反 C6 的“平铺”约束——C6 明确禁止 `orchestration/src/orchestrator/mod.rs` 这类重复层级，拆分必须用平铺 `<name>.rs` 或 `<feature>/` 子目录但避免同名嵌套）。拆分时同步更新 layering C6 文件存在性断言。

### 3.8 错误契约与安全 —— 合理 ✅

- `MnError` 含稳定 code/exit_code/is_retryable；provision 失败回滚；错误三段式。
- 密钥脱敏、0600、curl --max-redirs 0（platform::curl 统一，9 处外部 curl 中 9 处已用 platform::curl::args 或 shell_prefix？实际 grep 显示 9 处 `Command::new("curl")` 仍在 core/download、provider/drivers/curl、engine/plugin、gateway/upstream*、relay；其中 engine/plugin 与 gateway/upstream* 已用 `platform::curl::args`，core/download 与 provider/drivers/curl 自管）。军规十要求“所有 curl 调用统一由 platform::curl 构造”——**core/download 与 provider/drivers/curl 仍自管 curl**，这是不符合项（见任务二）。
- 测试约束：unwrap 密度 < 3/kloc（实际生产unwrap=0，layering 守护通过）。

### 3.9 并发与架构 —— 合理但有改进空间 ⚠️

- 线程模型（8 worker + 4 后台线程），无 async；适合一次性生命周期管理。设计决策有据。
- 但 18539 行 provider + 11621 行 gateway 的同步阻塞 HTTP 调用在高并发 UI 轮询下可能卡线程池；云端监控已用 5s 缓存缓解。
- **建议**：对厂商 HTTP 调用增加超时与重试上限（已有），监控并发度；必要时把厂商调用迁移到独立线程池。不强制 async（避免大改）。

### 3.10 文档一致性 —— 需修复 ⚠️（P0/P1）

README.md 的“代码结构”段落仍描述旧结构：
- `crates/device`（实际为 `crates/engine`，README 里 engine 目录名写成 `device`）
- `crates/base`（已融合进 platform，目录不存在）
- `orchestration/src/launch.rs`（已移除，README 仍列出）
- “引擎插件注册表 2 个内置插件（llama.cpp + Ollama）”（实际 3 个：llama.cpp + Strata + vLLM；Ollama 已删除）
- “本地推理部署不支持（交由 Ollama）”与 `InferenceEngine::Ollama` 仍保留的张力未解释。
- DESIGN.md §18 表格写“注册表恰好 2 个内置插件（llama.cpp + Ollama）”，与 layering C3 断言 3 个（llama.cpp + Strata + vLLM）矛盾。
- DESIGN.md §2.2 规模数据（core ~12,000、provider ~17,500、gateway ~8,100）与实际（core 12,966、provider 18,539、gateway 11,621）偏差 10–40%。
- AGENTS.md 仍写 `base`（纯基础能力，最底层）→ `platform`，与融合后 `platform` 叶子矛盾。

**建议**：统一修订 README/DESIGN/AGENTS 的结构段落与数字，使其与 `cargo` 实际结构对齐；把“Ollama 兼容枚举保留”作为明确的兼容性说明。

---

## 四、优化建议（按优先级）

### P0（文档/一致性，不改代码行为）
1. 修订 README/DESIGN/AGENTS 的目录结构、规模数字、引擎数量（3 个注册插件），解释 Ollama 枚举保留原因。
2. DESIGN.md §18 C3 行改为“3 个内置插件（llama.cpp + Strata + vLLM），Ollama/Sglang/TensorrtLlm 未注册”。
3. 将 `docs/ARCH-REVIEW-2026-12-08.md` 的结论同步到 RULES.md（军规四/五已符合）。

### P1（架构债务，需谨慎）
4. 拆分巨型文件（platform/remote、orchestration/lifecycle、provider/orchestrator、provision）为平铺子模块，更新 layering C6 存在性断言。
5. core/config.rs 的引擎 URL/能力表下沉到 engine crate，core 仅保留枚举 + parse + 基础能力。
6. `InferenceEngine` 增加 `is_registered()`/`registration_status()` 或拆分“兼容枚举”与“可部署引擎”，settings handler 过滤。
7. core/download 与 provider/drivers/curl 的 curl 调用统一走 `platform::curl`（军规十），或在 RULES.md 明确豁免“下载层可自管 curl 但必须注入 --max-redirs 0”。

### P2（工程体验）
8. platform 提供 `terminal` 模块封装 CLI unsafe 终端控制。
9. models crate 测试与生产分离（tests/ 目录），缩短编译。
10. 为厂商 HTTP 调用增加独立线程池与超时，避免 UI 轮询卡顿。

### P3（可选）
11. 考虑为第三类可插拔实体（模型源/传输后端）抽取 L2 薄契约（见 ARCH-REVIEW-REGISTRY-UNIFICATION §三），当前不建议。

### 执行状态（2026-12-09，按 `FINAL-REFACTOR-EXECUTION-PLAN-2026-12-09.md` 执行）

| # | 建议 | 状态 | 落地方式 / 偏差说明 |
|---|------|------|----------------------|
| 1 | P0 文档一致性 | ✅ | README / DESIGN / AGENTS / docs 与 cargo workspace 结构对齐，引擎注册真相源修正为 3 个内置插件 |
| 2 | P0 DESIGN §18 C3 | ✅ | 已改为「3 个内置插件（llama.cpp + Strata + vLLM），其余未注册」表述 |
| 3 | P0 RULES 同步 | ✅ | 军规四/五维持，新增军规十一及附录 |
| 4 | P1 巨型文件拆分 | ✅ | 8 个巨型文件全部降至 ≤1500 行；测试外挂为 `*_tests.rs`，生产拆为扁平前缀子模块；`provider/orchestrator.rs` 用 `include!` 同作用域嵌入以保留跨组私有可见性 |
| 5 | P1 能力表下沉 engine | ✅（调整） | 采用「core 真相源 + engine 门面」：军规五禁止 provider 依赖 engine，而 provider 也需 `capabilities()`；engine 侧 re-export core 类型并转发函数 |
| 6 | P1 `is_registered()` | ✅（调整） | core 新增该方法并注明「非真相源」；settings 仍走 `mangosteen_engine::plugin_for_name` 注册表——C3 守护要求注册表是引擎可选性唯一真相源 |
| 7 | P1 curl 统一 platform | ✅ | core/download 与 provider/drivers/curl 统一走 `platform::curl`，C10 守护通过 |
| 8 | P2 terminal 模块 | ✅ | `platform::terminal` 封装 Unix/Windows 终端查询，CLI `output.rs` 移除 `unsafe` |
| 9 | P2 models 测试分离 | ✅（调整） | 采用 `#[path = "lib_tests.rs"]` 同级外挂而非 `models/tests/` 目录：保持相对 include 路径与军规六扁平文件约定；守护层统一过滤 `*_tests.rs` 不计入生产代码判定 |
| 10 | P2 HTTP 独立线程池 | ⏸️ 量化后暂不实施 | 只读评估：业务转发只读 `backend_snapshot` 不触发厂商 HTTP；厂商并发已有 `thread::scope` + `max_price_queries=10` + 超时兜底。网关 8 worker 有理论风险但缺实测证据，见 `FINAL-REFACTOR-EXECUTION-PLAN` T13 量化结论；已登记重启条件 |
| 11 | P3 L2 薄契约 | ⏸️ 跳过 | 按执行计划建议：两套注册机制已分别达成零框架改动扩展目标 |

P0/P1 全部落地，P2 完成 8/9（第 10 项未排期）；P3 按建议跳过。三项调整（#5/#6/#9）均因军规约束而偏离原始建议，已在 `FINAL-REFACTOR-EXECUTION-PLAN` 中记录原因。

---

## 五、门禁与守护现状

| 门禁 | 结果（2026-12-09 重构后基线） |
|------|------|
| `cargo fmt --all -- --check` | ✅ 通过 |
| `cargo clippy --workspace --all-targets -- -D warnings` | ✅ 通过（零警告） |
| `cargo check --workspace --all-targets` | ✅ 通过 |
| `cargo test -p mangosteen-cli --test layering` | ✅ 32 passed（C1-C10） |
| `cargo test -p mangosteen-cli --test code_quality` | ✅ 4 passed（C11 分级 + 自检探针 + C12/C13） |
| `cargo test -p mangosteen-cli --test release_assets` | ✅ 20 passed |
| `cargo test --workspace --no-fail-fast` | ✅ 1118 passed / 0 failed / 3 ignored，退出码 0 |

分 crate 明细：cli 69、core 222、engine 54、gateway 100 + e2e 34、models 39、orchestration 78、platform 164、provider 294、session 8（webui 0）。

> 历史备注已更新：早期 `cargo test --workspace` 多次被系统终止（SIGTERM，疑似资源/超时），故此前只记录分 crate 结果。本次重构后全量测试在单命令下完整跑通（provider 含网络相关用例耗时约 173 秒），退出码 0；建议 CI 继续以全量为准并保留此基线。

---

## 六、总结

mangosteen 的架构在 Rust 工程实践中属于**高纪律、强守护**的水平：分层清晰、插件化到位、平台差异收敛、安全红线覆盖、自动化守护把军规变成可执行断言。主要短板集中在**文档漂移**与**巨型文件内聚性下降**，以及 `core` 对引擎 knowledge 的耦合。建议按 P0/P1 渐进优化，不破坏现有军规与守护测试。
