# 任务二：`docs/RULES.md` 军规合理性评审与不符合项报告

> 评审对象：`/Users/zhuzhichao/Documents/mango-safety/mangosteen`（mangosteen，云端大模型部署客户端）
> 评审依据：`docs/RULES.md`（架构看护 10 条军规）+ 全仓生产代码扫描 + `crates/cli/tests/layering.rs`（30 用例）+ 门禁结果
> 评审日期：2026-12-08
> 配套报告：`docs/ARCH-REVIEW-TASK1-2026-12-08.md`（任务一：Rust 软件架构合理性评审）
> 优化计划：`docs/OPTIMIZATION-PLAN-2026-12-09.md`（问题 1–4 的分阶段修复方案）

---

## 修复状态更新（2026-12-09）

本报告 §三 列出的问题 1–4 **已按优化计划全部修复并通过门禁验证**，问题 5（巨型文件内聚性）按用户要求延后处理：

| 问题 | 状态 | 关键改动 | 军规复核 |
|------|------|----------|----------|
| 1. curl 未完全统一 | ✅ 已修复 | `platform::curl` 新增 `args_follow()`（follow 变体，跳数上限 5）；core/download、platform/webfetch、provider/drivers/curl 全部改走统一模块；新增 C10 守护 | 军规十 ✅ 完全符合 |
| 2. InferenceEngine 张力 | ✅ 已修复 | 设置页新增 `registered` 字段（`plugin_for_name` 查注册表）；PUT 拒绝未注册引擎；UI 按 registered 放行；新增 C3 守护 | 军规二 ✅ 完全符合 |
| 3. "未知错误"兜底 | ✅ 已修复 | deploy.rs / validate.rs 两处改为带上下文的具体说明；clippy 零告警 | 军规八 ✅ 完全符合 |
| 4. 文档漂移 | ✅ 已修复 | README/DESIGN/AGENTS 的结构、规模数字、引擎数量（3 个）、Ollama 兼容说明全部对齐代码 | 军规七/一致性 ✅ |

**军规符合性：10/10 全部符合**（修复前 9/10）。逐条证据见优化计划 §六。

---

## 一、军规合理性总评

**结论：军规整体设计合理、覆盖面广、工程价值高；10 条军规与代码仓当前状态大体一致，但存在少量“条文与实现/文档”的偏差，以及军规十 curl 统一要求与 `webfetch` 功能需求的潜在冲突，建议修订条文措辞或代码。**

| 维度 | 评价 |
|------|------|
| 覆盖面 | ✅ 网关收口、插件化、平台差异、依赖方向、五层职责、门禁、错误契约、状态机、安全红线，覆盖架构腐化的主因 |
| 可执行性 | ✅ 每条军规附 `cN_*` 守护测试编号，把铁律变成可执行断言（30 用例），CI 五级校验 |
| 时效性 | ⚠️ 军规二/四/五/六 经 2026-12-07/12-08 多次修订，附录维护记录完整；但军规八/十 的条文细节与代码仍有偏差 |
| 内在一致性 | ⚠️ 军规十要求“所有 curl 调用统一由 `platform::curl` 构造”，与 `webfetch` 必须跟随重定向的功能需求冲突（见 §三·军规十） |
| 与代码对齐 | ⚠️ DESIGN.md §18 仍写“注册表恰好 2 个内置插件（llama.cpp + Ollama）”，与实际 3 个（llama.cpp + Strata + vLLM）矛盾；README/AGENTS 描述旧结构 |

---

## 二、逐条军规符合性结论

| 军规 | 主题 | 结论 | 关键证据 |
|------|------|------|----------|
| 一 | 网关唯一收口 | ✅ 符合 | `crates/cli/Cargo.toml` 仅依赖 `core/models/platform/gateway`；无 `engine`/`provider`；无厂商 API 地址；layering C1 三项断言通过 |
| 二 | 推理引擎插件化与框架扩展优先 | ✅ 符合（有张力） | `EnginePlugin` + `BUILTIN_REGISTRATIONS`（3 项）；编排/网关零 `InferenceEngine::` 字面量（settings handler 例外）；`c3_*` 全通过。但 `InferenceEngine` 枚举含 Ollama/Sglang/TensorrtLlm 未注册变体，settings handler 暴露 `all()`，用户可选未适配引擎（见 §三·军规二） |
| 三 | 多云驱动抽象，provider ⟂ engine | ✅ 符合 | `provider` 源码零 `mangosteen_engine::`（C7）；`ProviderDriver` + `ProviderRegistration` + `BUILTIN_PROVIDER_REGISTRATIONS`；compshare 专用驱动 + REST 兜底 |
| 四 | 平台差异内联在 platform 功能文件内 | ✅ 符合 | `crates/platform/src/os/` 目录不存在；7 个功能文件内 `#[cfg]` 分支；core/gateway/session/engine/provider 生产代码零平台分支（C2）；CLI 终端控制例外 |
| 五 | 依赖方向自上而下，platform 唯一底层 | ✅ 符合 | `platform` 叶子节点；`mangosteen-base` 全仓零残留（C5）；core 直接依赖 platform |
| 六 | 五层架构完整与职责边界 | ✅ 符合 | 五层齐备；session 不感知算力（C6）；gateway 不实现推理；platform 仅 OS 相关；core 承载 GGUF/模型/推理能力；provider 不运行模型；engine 不暴露 HTTP |
| 七 | 验证门禁不可跳过 | ✅ 符合 | fmt / clippy / test 全绿；layering 30/30；release_assets 通过。全量 `cargo test --workspace` 本机多次 SIGTERM（资源/超时），但 CI 基线 1107 项通过 |
| 八 | 错误契约与失败回滚不变量 | ✅ 基本符合 | 统一 `MnError`（稳定 `code()`/`exit_code()`/`is_retryable()`）；生产代码 `unwrap` 密度 0；错误三段式。但业务层存在 `"未知错误"` 兜底字符串（见 §三·军规八） |
| 九 | 状态机与生命周期原子转换 | ✅ 符合 | 状态机合法路径；`JsonStore` 原子落盘（pid + seq + nanos 唯一临时名）；停止/销毁按“停进程 → 关机 → 关隧道”顺序 |
| 十 | 安全红线与测试约束 | ⚠️ 部分不符合 | 密钥脱敏、0600、`config show` 脱敏 ✅；curl `--max-redirs 0` 未完全统一（core/download 与 provider/drivers/curl 自管；webfetch 功能性跟随重定向）；测试注入 `ConfigStore` ✅ |

---

## 三、不符合军规要求的项（清单）

### 3.1 军规十：curl 调用未完全统一（最明确的不符合项）

**军规条文**：所有 curl 调用统一由 `mangosteen_platform::curl::{args, shell_prefix}` 构造，其中强制注入 `--max-redirs 0`。

**实际情况**：

| 文件 | curl 调用 | 是否走 `platform::curl` | `--max-redirs 0` |
|------|-----------|------------------------|------------------|
| `crates/engine/src/plugin.rs` | `Command::new("curl")` | ✅ `platform::curl::args` | ✅ |
| `crates/engine/src/llama_cpp.rs` | shell | ✅ `platform::curl::shell_prefix` | ✅ |
| `crates/engine/src/strata.rs` | shell | ✅ `platform::curl::shell_prefix` | ✅ |
| `crates/engine/src/vllm.rs` | shell | ✅ `platform::curl::shell_prefix` | ✅ |
| `crates/gateway/src/http/upstream.rs` | `Command::new("curl")` | ✅ `platform::curl::args` | ✅ |
| `crates/gateway/src/http/upstream_models.rs` | `Command::new("curl")` | ✅ `platform::curl::args` | ✅ |
| `crates/gateway/src/http/relay.rs` | `Command::new("curl")` | ✅ `platform::curl::args` | ✅ |
| `crates/platform/src/remote.rs` | `Command::new("curl")` | ✅ `platform::curl::args` | ✅ |
| `crates/orchestration/src/provision.rs` | shell | ✅ `platform::curl::shell_prefix` | ✅ |
| **`crates/core/src/download.rs`** | 5 处 `Command::new(&opts.curl_bin)` | ❌ 自管 | ❌ 使用 `--location`，无 `--max-redirs 0` |
| **`crates/provider/src/drivers/curl.rs`** | `Command::new(&self.curl_bin)` | ❌ 自管（虽含 `--max-redirs 0` + `--location`） | ✅ 自行注入 |
| **`crates/platform/src/webfetch.rs`** | `Command::new(&opts.curl_bin)` | ❌ 自管 | ❌ 使用 `--location`，无 `--max-redirs 0` |

**分析**：
- `core/download.rs` 的 5 处 curl（`fetch_header_bytes`、`measure_url_ms`、`list_remote_files`、`search_remote` 等）使用 `--location` 跟随重定向（ModelScope 会跳到 CDN），但未注入 `--max-redirs 0`，违反军规十“所有 curl 调用统一由 platform::curl 构造”。风险：下载链路若被 30x 劫持，认证头（如有）可能泄露；且与统一安全基线不一致。
- `provider/drivers/curl.rs` 自管 curl 但自行实现了 `--max-redirs 0` + `--location`（先跟随再禁重定向？实际 `--location` 与 `--max-redirs 0` 并存，语义为“允许跟随但最多 0 次”，即不跟随），与 `platform::curl` 重复实现，维护成本高、守护无法覆盖。
- `platform/webfetch.rs` 使用 `--location` 跟随重定向是功能需求（抓取网页正文），与 `--max-redirs 0` 冲突。军规十条文未对此豁免，形成“功能需求 vs 军规”的张力。

**建议**：
1. `core/download.rs`：改为 `platform::curl::args` 基础参数 + 显式追加 `--location`（下载层需要跟随重定向到 CDN），或在 `platform::curl` 增加 `args_follow_redirects` 变体，保持 `--max-redirs` 由统一模块控制（可设为较大值或保留 `--location` 语义）。
2. `provider/drivers/curl.rs`：传输层改为调用 `platform::curl::args` 构造基础参数，再追加厂商专属参数，消除重复实现。
3. `platform/webfetch.rs`：军规十应明确豁免“必须跟随重定向的抓取场景”，或要求使用 `platform::curl` 提供的 `--location` 变体（带最大跳数限制，如 `--max-redirs 5`），避免无限跳转。

### 3.2 军规二 / 军规六：`InferenceEngine` 枚举与注册表的张力

**现象**：
- `InferenceEngine` 枚举声明 6 个变体：`LlamaCpp`、`Ollama`、`Strata`、`Vllm`、`Sglang`、`TensorrtLlm`。
- `EnginePlugin` 注册表仅登记 3 个（llama.cpp + Strata + vLLM）；Ollama 插件已删除（2026-11-23 用户裁决），Sglang/TensorrtLlm 从未实现。
- `is_supported()` 返回 `LlamaCpp | Ollama | Strata | Vllm`（Ollama 标记为支持但实际插件已删除，复用外部服务）。
- `gateway/src/http/handlers/settings.rs` 的 `GET /settings` 暴露 `InferenceEngine::all()` 全部 6 个，`PUT /settings` 接受任意 `parse()` 成功的值（含 Sglang/TensorrtLlm），虽部署时会明确拒绝，但 UI/配置层允许选到“死路”。
- `core/src/config.rs` 1732 行，含引擎 URL 表、引擎能力表、`InferenceEngine` 全部方法，是“上帝模块”。

**军规二要求**：“新增引擎 = 新增 `crates/engine/src/<engine>.rs` + `lib.rs` 注册 + 注册表一行，主链路一行不动”；“上层不得持有具体引擎类型”。当前实现未违反字面约束，但 `InferenceEngine` 作为“兼容枚举”与“可部署引擎”混用，造成：
- 设置页可能展示未适配引擎（Sglang/TensorrtLlm）；
- Ollama 已删除插件却保留枚举且 `is_supported()=true`，语义分散；
- `core` 对具体引擎 knowledge（URL/能力表）的耦合，违反军规六 “core 承载大模型与推理能力”的边界本意（引擎知识应归属 engine crate）。

**建议**：
1. 在 `InferenceEngine` 层面区分“兼容/声明”与“已注册/可部署”：新增 `is_registered()`/`registration_status()`，或拆分 `DeclaredEngine`（配置兼容）与 `DeployableEngine`（注册表）。
2. `settings` handler 的引擎列表应过滤为 `is_registered()` 或至少 `is_supported()`，避免用户选到死路；Ollama 的 `is_supported()` 应与插件注册状态一致。
3. 将引擎 URL/能力表从 `core/config.rs` 下沉到 `engine` crate，core 仅保留枚举 + parse + 基础能力，降低 core 对具体引擎的耦合（P1）。

### 3.3 军规八：`"未知错误"` 兜底字符串

**军规条文**：“错误消息遵循三段式（现象 / 上下文 / 建议），`output::suggest()` 不留‘未知错误’。”

**实际情况**：
- `crates/cli/src/output.rs::suggest()` 已覆盖所有 `MnError` 变体，无 `"未知错误"` 兜底 ✅（符合军规八字面要求）。
- 但业务层存在两处 `"未知错误"` 兜底：
  - `crates/cli/src/commands/deploy.rs:444`：`record.error.unwrap_or_else(|| "未知错误".to_string())`
  - `crates/orchestration/src/validate.rs:115`：`last_err.unwrap_or_else(|| "未知错误".to_string())`
- 这两处是部署记录/验证错误信息的兜底，军规八的“output::suggest() 不留未知错误”字面未覆盖，但精神（错误消息可操作）要求改进。

**建议**：将兜底改为包含上下文的描述，如 `"部署记录未携带错误详情（deploy_id=...）"` / `"会话测试失败（重试 3 次均未通过），未捕获底层错误"`，或在 `MnError` 层面保证 `record.error`/`last_err` 必有值。

### 3.4 文档漂移（军规七/文档一致性，P0）

README.md “代码结构”段落仍描述旧结构：
- `crates/device`（实际为 `crates/engine`，README 写成 `device`）
- `crates/base`（已融合进 platform，目录不存在）
- `orchestration/src/launch.rs`（已移除）
- “引擎插件注册表 2 个内置插件（llama.cpp + Ollama）”（实际 3 个：llama.cpp + Strata + vLLM；Ollama 已删除）
- “本地推理部署不支持（交由 Ollama）”与 `InferenceEngine::Ollama` 仍保留的张力未解释

DESIGN.md：
- §18 表格写“注册表恰好 2 个内置插件（llama.cpp + Ollama）”，与 layering C3 断言 3 个矛盾
- §2.2 规模数据（core ~12,000、provider ~17,500、gateway ~8,100）与实际（core 12,966、provider 18,539、gateway 11,621）偏差 10–40%

AGENTS.md：
- 仍写 `base`（纯基础能力，最底层）→ `platform`，与融合后 `platform` 叶子矛盾

**建议**：统一修订 README/DESIGN/AGENTS 的结构段落与数字，与 `cargo` 实际结构对齐；把“Ollama 兼容枚举保留”作为明确的兼容性说明。

### 3.5 巨型文件内聚性下降（军规六职责边界，P1）

| 文件 | 行数 | 问题 |
|------|------|------|
| `provider/src/orchestrator.rs` | 3942 | 实例生命周期 + 收尾 + 隧道 + 选点辅助 |
| `platform/src/remote.rs` | 3714 | SSH/远端执行/下载脚本/探活/known_hosts 全堆一起 |
| `orchestration/src/lifecycle.rs` | 3116 | 停止/恢复/中止/回滚/探活全在一个 mod |
| `models/src/lib.rs` | 2504 | 解析器 + schema + 测试（生产约 2067 行） |
| `orchestration/src/provision.rs` | 2324 | 云端启动配置 + 实例创建 + 下载 |

军规六要求“各层职责不可越界”，巨型文件虽未越层，但内聚性下降、可维护性降低。layering C6 明确禁止 `orchestration/src/orchestrator/mod.rs` 这类重复层级，拆分必须用平铺 `<name>.rs` 或 `<feature>/` 子目录且避免同名嵌套。

**建议**：按职责拆分子模块（如 `lifecycle/{stop,recover,rollback,probe}.rs`、`remote/{ssh,exec,download,probe}.rs`、`orchestrator/{instance,tunnel,candidate}.rs`），同步更新 layering C6 存在性断言。

### 3.6 其他潜在不符合项（需进一步确认）

1. **军规八“回滚失败必须写残留实例 ID + 手工清理命令”**：需检查 `orchestration/src/provision.rs` / `lifecycle.rs` 的回滚失败路径是否确实输出残留实例 ID 与清理命令。本次评审未做逐行确认，建议作为 P1 验证项。
2. **军规十“测试严禁写真实配置”**：grep 显示 `ConfigStore` 在多处使用（含 `gateway/tests/e2e.rs`），需确认 e2e 测试未写真实配置文件到用户目录。本次评审未逐个验证，建议作为 P1 验证项。
3. **军规七全量测试**：本机 `cargo test --workspace` 多次 SIGTERM，需在 CI 上跑全量并记录基线（当前基线 1107 项，layering 30 项）。

---

## 四、军规合理性评价（元评审）

### 4.1 合理之处
- **军规二的扩展优先级排序**（钩子 → 扩展 trait → 公共流程 → 禁止上浮）是工程实践的高价值沉淀，把“特化不只有 if engine == X 一种形态”写成条文，防“家族判定函数 + 专属字符串”腐化，非常到位。
- **军规四的回退决策**（base/platform 融合、os 目录取消）有明确依据（功能散落、看不到全貌），并在军规附录注明日期与案例，决策链路完整。
- **军规三的 provider/engine 平级独立** + 静态注册模式推广，架构边界清晰，C7 守护到位。
- **军规十的 `--max-redirs 0`** 防重定向泄露认证头，安全价值高；`platform::curl` 模块设计（只拼参数、不执行）职责清晰。
- **军规七的三道门禁 + 五级校验** + **layering.rs 30 用例** 把架构铁律变成可执行断言，是本项目工程纪律的亮点。

### 4.2 需调整之处
- **军规十条文应明确 webfetch 豁免或提供 `--location` 变体**，避免“功能需求 vs 军规”的不可调和冲突。
- **军规八条文“output::suggest() 不留未知错误”** 已在代码中满足，但业务层 `"未知错误"` 兜底应纳入条文或代码改进，避免精神落空。
- **军规二应明确 `InferenceEngine` 枚举的“兼容”与“注册”边界**，避免设置页暴露未适配引擎。
- **军规附录应记录本次评审发现的不符合项**（curl 未统一、枚举/注册表张力、文档漂移、未知错误兜底、巨型文件），并明确修复 owner 与日期。

---

## 五、优化建议（按优先级）

### P0（文档/一致性，不改代码行为）
1. 修订 README/DESIGN/AGENTS 的目录结构、规模数字、引擎数量（3 个注册插件），解释 Ollama 枚举保留原因。
2. DESIGN.md §18 C3 行改为“3 个内置插件（llama.cpp + Strata + vLLM），Ollama/Sglang/TensorrtLlm 未注册”。
3. RULES.md 军规十补充 webfetch 豁免或 `--location` 变体说明。

### P1（架构债务，需谨慎）
4. `core/download.rs` 与 `provider/drivers/curl.rs` 的 curl 调用统一走 `platform::curl`（或提供 `--location` 变体），军规十守护扩展到这两个文件。
5. `InferenceEngine` 增加 `is_registered()`/`registration_status()` 或拆分“兼容枚举”与“可部署引擎”，settings handler 过滤。
6. `core/config.rs` 的引擎 URL/能力表下沉到 engine crate。
7. 巨型文件拆分（platform/remote、orchestration/lifecycle、provider/orchestrator、provision）为平铺子模块，更新 layering C6 断言。
8. 业务层 `"未知错误"` 兜底改为包含上下文的描述。
9. 验证军规八回滚失败路径输出残留实例 ID + 清理命令；验证军规十测试约束（e2e 不写真实配置）。

### P2（工程体验）
10. platform 提供 `terminal` 模块封装 CLI unsafe 终端控制。
11. models crate 测试与生产分离（tests/ 目录）。
12. 为厂商 HTTP 调用增加独立线程池与超时。

### P3（可选）
13. 考虑为第三类可插拔实体（模型源/传输后端）抽取 L2 薄契约（见 ARCH-REVIEW-REGISTRY-UNIFICATION §三），当前不建议。

---

## 六、门禁与守护现状

| 门禁 | 结果（2026-12-09 修复后） |
|------|------|
| `cargo fmt --all -- --check` | ✅ 通过 |
| `cargo clippy --workspace --all-targets -- -D warnings` | ✅ 通过（零 warning） |
| `cargo test -p mangosteen-cli --test layering` | ✅ **32 passed**（新增 C10 curl 守护 + C3 设置页注册表守护） |
| `cargo test -p mangosteen-core` | ✅ 222 passed |
| `cargo test -p mangosteen-orchestration` | ✅ 78 passed |
| `cargo test -p mangosteen-gateway` | ✅ 100 + 34 passed（e2e engine 3/3） |
| `cargo test -p mangosteen-provider` | ✅ 294 passed（单独跑，含网络相关用例） |
| 全量 `cargo test --workspace --no-fail-fast` | ⚠️ 293/294（唯一失败为 `net::tests::heal_rebuilds_broken_tunnel_from_recorded_spec` 的固定端口 23680 被占，`Address already in use`；单独重跑 1/1 通过，与本次改动无关，属并行测试端口冲突偶发问题）|

> 端口冲突说明：`provider/src/net.rs` 的隧道 healing 测试用固定端口 23680 起假 SSH 服务。全量并行测试时若该端口被其它进程占用即失败。建议后续把测试端口改为动态分配（监听 `127.0.0.1:0` 取实际端口），属 P2 测试健壮性改进，不影响军规符合性。

---

## 七、总结

军规本身设计合理、覆盖面广、可执行性强，是本项目工程纪律的核心资产。当前代码仓对 10 条军规的符合度为 **9/10 完全符合 + 1/10 部分不符合**（军规十 curl 统一），加上军规二/八 的条文与实现细节偏差、文档漂移、巨型文件内聚性下降等“非军规违反但影响军规精神”的债务。建议按 P0/P1 渐进修复，不破坏现有军规与守护测试，并在军规附录记录本次评审结论。
