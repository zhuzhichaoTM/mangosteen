# 任务一：Rust 软件架构合理性评审报告

> 评审对象：`/Users/zhuzhichao/Documents/mango-safety/mangosteen`（mangosteen，云端大模型部署客户端）
> 评审视角：Rust 软件架构专家
> 评审范围：workspace 10 个 crate、约 8.1 万行 Rust 源码、`docs/DESIGN.md`/`docs/RULES.md`/`AGENTS.md`/`README.md`
> 评审依据：Rust 2021 workspace、layering 守护测试（32 用例）、code_quality 守护（4 用例）、门禁（fmt/clippy/test）、依赖图、代码规模与职责分布
> 评审日期：2026-12-09（基于当前 HEAD 工作树，未提交改动 107 项）

---

## 一、总评

**结论：架构总体合理且工程纪律强，可运行、可验证；当前 HEAD 工作树（含未提交重构）已把军规十一落地，巨型文件与函数入参全部清零，门禁全绿；残余债务集中在 `core` 对引擎知识的耦合与 `InferenceEngine` 枚举/注册表语义边界，建议在不破坏军规的前提下渐进优化。**

- ✅ 五层分层（交互 / 网关 / 编排 / 执行供应 / 基础支撑）清晰，依赖方向自上而下，`platform` 为唯一叶子底层。
- ✅ 插件化引擎（EnginePlugin + 静态注册）与云厂商静态注册（ProviderRegistration）模式一致、扩展友好；注册表是引擎可选性的唯一真相源。
- ✅ 平台差异收敛到 `platform` 功能文件内 cfg 分支，`src/os/` 目录不存在；`unsafe` 全部收敛在 platform + CLI 终端控制。
- ✅ 错误契约统一 `MnError`，状态机 + 原子落盘，安全红线（密钥脱敏 / 0600 / curl 统一构造）覆盖。
- ✅ 自动化守护（layering 32 用例 + code_quality 4 用例）把架构铁律变成可执行断言，CI 五级校验；当前门禁 fmt/clippy/layering/code_quality 全绿。
- ⚠️ `core/config.rs`（1489 行）仍聚合引擎 URL 表、引擎能力表、`InferenceEngine` 全部方法，是"上帝模块"风险点（军规六 core 承载推理能力的边界本意）。
- ⚠️ `InferenceEngine` 枚举声明 6 个变体（含 Ollama/Sglang/TensorrtLlm），但注册表仅登记 3 个（llama.cpp + Strata + vLLM）；settings handler 已用 `registered` 字段过滤写入，但 UI 仍通过 `all()` 暴露未注册引擎。
- ⚠️ 巨型文件已拆分至 ≤1500 行（code_quality C11 全绿），但单个文件（如 config.rs 1489、llama_cpp.rs 1429）仍接近上限，内聚性仍需持续看护。
- ⚠️ provider 测试偶发端口冲突（固定端口 23680），属 P2 测试健壮性问题，不影响军规符合性。

---

## 二、架构概览（当前真实状态）

| 层 | crate | 行数 (src) | 职责 |
|----|-------|-----------|------|
| 一·交互 | session / cli / webui | ~551 / ~7087 / ~6 | 会话、CLI/TUI、内嵌 Web 控制台 |
| 二·网关 | gateway | ~11701 | 唯一 HTTP 收口、协议适配、路由 |
| 三·编排 | orchestration | ~11613 | 评估 / 决策 / 部署编排 / 生命周期 |
| 四·执行供应 | engine / provider | ~5356 / ~18588 | 引擎插件 + 远端执行；云节点供应 |
| 五·基础 | core / models / platform | ~13016 / ~3010 / ~10804 | 领域类型 / GGUF / 台账 / 下载；模型模板；OS 适配 |

依赖方向：`platform ← core ← (models, session, engine, provider) ← orchestration ← gateway ← cli`，engine ⟂ provider。layering C5 守护白名单，`mangosteen-base` 已融合进 platform（C5 守护零残留）。

---

## 三、合理性评估（按维度）

### 3.1 分层与依赖方向 —— 合理 ✅

- 五层职责边界清晰，`session` 不感知算力来源（C6 守护）；`gateway` 不实现推理（类型别名 Orchestrator）；`provider` 不运行模型（C7 守护，源码零 `mangosteen_engine::` 除 settings 注册表查询）；`platform` 叶子节点。
- 依赖方向严格自上而下，C5 白名单断言逐 crate 校验；`models` 与 `core` 平级，避免模型扩展牵动基础 crate。
- **风险**：`gateway` 直接依赖 `engine` 与 `provider`（军规五允许），但使网关编译单元偏重；可考虑仅通过 orchestration 间接访问以进一步瘦身，但这会破坏"网关装配"的现有设计，收益有限，不建议动。

### 3.2 引擎插件化 —— 合理且成熟 ✅

- `EnginePlugin` trait 覆盖下载 / 探活 / 启动 / 停止 / 就绪预算 / 模型所有权 / 准备动作 / 健康轮询切片与文案，qwen4 四类差异已下沉插件（军规二案例）。
- 静态注册：`BUILTIN_REGISTRATIONS` 唯一清单，`EngineRegistry::builtin/by_name` 按名称选择；上层零具体引擎 struct（C3 守护）。
- `c3_orchestration_has_no_engine_family_specialization` 禁直接引用 `mangosteen_engine::strata::/vllm::` 与家族 / 量化名字面量，防"家族判定函数 + 专属字符串"腐化。
- **残余张力**：`InferenceEngine` 枚举声明 Ollama/Sglang/TensorrtLlm，但注册表仅登记 llama.cpp/Strata/vLLM。Ollama 已删除插件却保留枚举（台账 / 配置兼容），Sglang/TensorrtLlm 从未实现。这导致 `is_supported()` 语义分散、设置页可能展示未适配引擎。建议：在 `InferenceEngine` 层面区分 "Registered/Implemented" 与 "Declared/Compat"，或在 settings handler 严格过滤 `is_supported()`，避免用户选到死路。

### 3.3 云厂商抽象 —— 合理，与引擎模式一致 ✅

- `ProviderDriver` + `ProviderRegistration` + `BUILTIN_PROVIDER_REGISTRATIONS`，compshare 专用驱动 + REST 兜底，清单外零厂商字面量（C7 守护）。
- `ARCH-REVIEW-REGISTRY-UNIFICATION.md` 已论证"形同神不似、不建议再抽一层公共框架"，结论 sound：领域语义（失败策略、去重、兜底）不同，强行统一会削弱守护链。**建议维持现状**，仅统一守护模板。

### 3.4 平台适配 —— 合理 ✅（经回退决策）

- OS 差异内联在 `platform` 功能文件内 cfg 分支，`src/os/` 已取消；7 个功能文件（fs/paths/docconv/hardware/process/resmon/ssh）含 cfg；platform 保留 target-specific 依赖。
- `core`/`gateway`/`session`/`engine`/`provider` 生产代码零平台分支（C2 守护，含 libc/windows_sys/std::os 等维度）；CLI 终端控制例外允许。
- `unsafe` 全部收敛在 platform（resmon/fs/process）+ cli/output + gateway CSP 字符串，符合军规四。
- **建议**：`cli/src/output.rs` 的 unsafe（终端控制）应继续保留在 CLI 例外；但建议 platform 提供 `platform::terminal` 封装，进一步收口，降低 CLI 维护成本（军规十一 P2 已落地 `platform::terminal`，CLI `output.rs` 已移除 unsafe）。

### 3.5 基础层（core）— 合理但内聚性一般 ⚠️

- core 13016 行，聚合 GGUF / 模型规格 / 台账 / 下载 / 量化 / 云抽象 / 配置 / 状态 / 网络 / 策略 / 估算 / 硬件 re-export，职责偏宽。
- `hardware.rs` 仅 re-export platform 类型，避免反向依赖，设计正确但造成"空壳模块"。
- `config.rs` 1489 行，含引擎 URL 表、引擎能力表、`InferenceEngine` 全部方法，是"上帝模块"风险点。
- **建议**：将 `InferenceEngine` 的能力 / URL 表按 engine 维度拆到 engine crate 或 models crate，core 只保留枚举与 parse；降低 core 对具体引擎 knowledge 的耦合。但需谨慎，避免破坏 C5/C8 守护（军规五禁止 provider 依赖 engine，而 provider 也需 `capabilities()`）。

### 3.6 模型模板（models crate）— 合理 ✅

- 独立 crate，build.rs 自动扫描 src/，新增模型零框架改动；多 schema（SimpleGguf/Qwen38/Qwen4Vllm/QwenFlashNext）按 engine/data 形态分发。
- `ModelDeploySpec` 作为统一中间表示，下游只消费，不关心模板正文。
- **风险**：models 3010 行中大量测试（lib_tests.rs 896 行），生产代码约 2114 行；测试与生产同文件，可读性尚可但编译测试慢。非阻断。

### 3.7 巨型文件与内聚性 —— 已治理 ✅（军规十一落地）

| 文件 | 行数 | 状态 |
|------|------|------|
| core/src/config.rs | 1489 | 接近上限，建议继续拆分能力表 |
| engine/src/llama_cpp.rs | 1429 | 接近上限 |
| provider/src/compshare/mapping.rs | 1316 | 接近上限 |
| provider/src/drivers/rest.rs | 1341 | 接近上限 |
| platform/src/process.rs | 1298 | 接近上限 |
| platform/src/remote_download.rs | 1291 | 接近上限 |
| core/src/gguf.rs | 1201 | 接近上限 |
| provider/src/compshare/model.rs | 1229 | 接近上限 |

**结论**：code_quality C11 守护（物理行数 ≤1500）全绿，所有文件均在限内；但 8 个文件接近 1200 行以上，内聚性仍需持续看护。建议按职责拆分子模块（如 `config/{engine, capabilities, parse}.rs`），保持军规允许的平铺文件层级（不引入同名单目录 nesting 违反 C6 的"平铺"约束）。

### 3.8 错误契约与安全 —— 合理 ✅

- `MnError` 含稳定 code/exit_code/is_retryable；provision 失败回滚；错误三段式。
- 密钥脱敏、0600、curl 统一构造（platform::curl 提供 args/args_follow/shell_prefix 三变体，军规十守护 C10 全绿）。
- 测试约束：unwrap 密度低于阈值（layering 守护通过）。

### 3.9 并发与架构 —— 合理但有改进空间 ⚠️

- 线程模型（8 worker + 4 后台线程），无 async；适合一次性生命周期管理。设计决策有据。
- 但 18588 行 provider + 11701 行 gateway 的同步阻塞 HTTP 调用在高并发 UI 轮询下可能卡线程池；云端监控已用 5s 缓存缓解。
- **建议**：对厂商 HTTP 调用增加超时与重试上限（已有），监控并发度；必要时把厂商调用迁移到独立线程池。不强制 async（避免大改）。

### 3.10 文档一致性 —— 基本完成 ✅（P0）

- README/DESIGN/AGENTS 的结构段落、规模数字、引擎数量（3 个注册插件）、Ollama 兼容说明已对齐代码。
- DESIGN.md §18 C3 行已改为"3 个内置插件（llama.cpp + Strata + vLLM），Ollama/Sglang/TensorrtLlm 未注册"。
- AGENTS.md 已更新为 `platform（唯一底层）→ core → …`。
- **残余**：历史方案文档（REFACTOR-*.md、SAFETY_TEST_REPORT.md）仍记录当时方案（含 base），属历史决策档案；当前权威文档为 RULES.md + DESIGN.md，二者已同步。

---

## 四、优化建议（按优先级）

### P0（文档/一致性，不改代码行为）— 已完成
1. ✅ 修订 README/DESIGN/AGENTS 的目录结构、规模数字、引擎数量（3 个注册插件），解释 Ollama 枚举保留原因。
2. ✅ DESIGN.md §18 C3 行改为"3 个内置插件（llama.cpp + Strata + vLLM），Ollama/Sglang/TensorrtLlm 未注册"。
3. ✅ RULES.md 军规十补充 webfetch 豁免或 `--location` 变体说明（已提供 `args_follow`）。

### P1（架构债务，需谨慎）
4. ⏸ 拆分巨型文件（config.rs、llama_cpp.rs、mapping.rs、rest.rs 等）为平铺子模块，更新 layering C6 断言。当前所有文件 ≤1500 行，但 8 个文件接近上限。
5. ⏸ core/config.rs 的引擎 URL/能力表下沉到 engine crate（军规五禁止 provider 依赖 engine，需"core 真相源 + engine 门面"模式）。
6. ⏸ `InferenceEngine` 增加 `is_registered()`/`registration_status()` 或拆分"兼容枚举"与"可部署引擎"，settings handler 过滤。
7. ⏸ 业务层 `"未知错误"` 兜底已改为包含上下文的描述（deploy.rs / validate.rs）。

### P2（工程体验）
8. ✅ platform 提供 `terminal` 模块封装 CLI unsafe 终端控制（CLI output.rs 已移除 unsafe）。
9. ⏸ models crate 测试与生产分离（当前采用 `#[path = "lib_tests.rs"]` 同级外挂）。
10. ⏸ 为厂商 HTTP 调用增加独立线程池与超时（量化后暂不实施，见 FINAL-REFACTOR-EXECUTION-PLAN T13）。

### P3（可选）
11. ⏸ 考虑为第三类可插拔实体（模型源/传输后端）抽取 L2 薄契约（当前不建议，两套注册机制已分别达成零框架改动扩展目标）。

---

## 五、门禁与守护现状

| 门禁 | 结果（2026-12-09 重构后基线） |
|------|------|
| `cargo fmt --all -- --check` | ✅ 通过 |
| `cargo clippy --workspace --all-targets -- -D warnings` | ✅ 通过（零警告） |
| `cargo test -p mangosteen-cli --test layering` | ✅ 32 passed |
| `cargo test -p mangosteen-cli --test code_quality` | ✅ 4 passed (C11/C12/C13) |
| `cargo test -p mangosteen-cli --test release_assets` | ✅ 20 passed |
| `cargo test -p mangosteen-core` | ✅ 222 passed |
| `cargo test -p mangosteen-engine` | ✅ 54 passed |
| `cargo test -p mangosteen-gateway` | ✅ 34 passed (e2e 34) |
| `cargo test -p mangosteen-orchestration` | ✅ 78 passed |
| `cargo test -p mangosteen-platform` | ✅ 164 passed (+1 ignored) |
| `cargo test -p mangosteen-session` | ✅ 8 passed |
| `cargo test -p mangosteen-models` | ✅ 39 passed |
| `cargo test -p mangosteen-provider` | ⚠️ 网络测试偶发端口冲突（23680），单独重跑通过，与改动无关 |

---

## 六、总结

mangosteen 的架构在 Rust 工程实践中属于**高纪律、强守护**的水平：分层清晰、插件化到位、平台差异收敛、安全红线覆盖、自动化守护把军规变成可执行断言、军规十一把代码规模纳入 CI 硬门禁。主要短板集中在 `core` 对引擎 knowledge 的耦合与 `InferenceEngine` 枚举 / 注册表的语义边界，以及巨型文件接近上限的持续看护需求。建议按 P1 渐进优化，不破坏现有军规与守护测试。
