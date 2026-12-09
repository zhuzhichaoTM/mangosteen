# Mangosteen 优化计划：解决军规评审问题 1–4（问题 5 延后）

> 基准文档：`docs/ARCH-REVIEW-RULES-2026-12-08.md` §三（不符合项清单）与 §五（优化建议）
> 范围：问题 1（curl 统一）、问题 2（InferenceEngine 枚举/注册表张力）、问题 3（"未知错误"兜底）、问题 4（文档漂移）
> 问题 5（巨型文件内聚性）延后处理
> 评审日期：2026-12-09
> 目标：每项修复后通过 `cargo fmt` / `cargo clippy` / `cargo test` + layering 守护，军规符合性从 9/10 提升至 10/10
> 执行状态（2026-12-09）：**Phase 1–5 全部完成**，问题 1–4 已修复，军规符合性 10/10；问题 5 按用户要求延后

---

## 执行结果速查（2026-12-09）

| 阶段 | 问题 | 状态 | 验证 |
|------|------|------|------|
| Phase 1 | 问题 3（未知错误兜底） | ✅ 完成 | clippy 修掉一处 `unwrap_or_else` 懒求值告警后全绿 |
| Phase 2 | 问题 4（文档漂移） | ✅ 完成 | README/DESIGN/AGENTS 过时引用扫描清零 |
| Phase 3 | 问题 1（curl 统一） | ✅ 完成 | layering 31/31（新增 C10）、platform curl 3/3、provider curl 14/14 |
| Phase 4 | 问题 2（引擎张力） | ✅ 完成 | layering 32/32（新增 C3 守护）、gateway e2e engine 3/3 |
| Phase 5 | 验证与军规确认 | ✅ 完成 | fmt/clippy 全绿、workspace 测试、RULES.md 附录更新 |

**实际改动文件**（17 个）：
- 代码：`platform/src/curl.rs`（新增 `args_follow` + `FOLLOW_MAX_REDIRS`）、`core/src/download.rs`（5 处 curl）、`platform/src/webfetch.rs`、`provider/src/drivers/curl.rs`、`gateway/src/http/handlers/settings.rs`、`cli/src/commands/deploy.rs`、`orchestration/src/validate.rs`、`webui/src/index.html`
- 守护：`cli/tests/layering.rs`（新增 `c10_all_curl_calls_use_platform_curl_module`、`c3_settings_engine_availability_uses_registry`）
- 测试：`gateway/tests/e2e.rs`（新增注册表状态断言）
- 文档：`RULES.md`（军规二第 6 项、军规十场景表、附录）、`README.md`、`docs/DESIGN.md`、`AGENTS.md`、`docs/ARCH-REVIEW-RULES-2026-12-08.md`

**设计决策偏离计划文档的说明**：
- Phase 3：原计划提议 `args_download`/`args_follow` 两个函数，实际只实现 `args_follow`（下载与抓取共用，语义相同）；且**不注入 `--noproxy`**（下载场景用户可能依赖代理访问境外模型源），与云 API 的 `args()`（带 `--noproxy *`）形成明确分工。
- Phase 4：原计划在 core 增加 `is_registered()`，实际改为在 gateway 直接用 `mangosteen_engine::plugin_for_name()` 查询注册表——避免 core 硬编码引擎名单重新引入"core 持有引擎 knowledge"的耦合；注册表是唯一真相源。

---

## 一、总体策略

| 阶段 | 问题 | 类型 | 风险 | 预估改动 |
|------|------|------|------|----------|
| Phase 1 | 问题 3（"未知错误"兜底） | 代码小改 | 低 | 2 文件，~6 行 |
| Phase 2 | 问题 4（文档漂移） | 文档 | 低 | 3 文件，~60 行 |
| Phase 3 | 问题 1（curl 统一） | 平台层 + 调用方 | 中 | 4 文件，~80 行 + 守护测试 |
| Phase 4 | 问题 2（InferenceEngine 张力） | core + gateway + 测试 | 中高 | 3 文件，~60 行 + 守护测试 |
| Phase 5 | 验证与军规符合性确认 | 门禁 + 文档 | 低 | RULES.md 附录更新 |

执行顺序：Phase 1 → 2 → 3 → 4 → 5（低风险先行，高风险后置，便于回滚）。

---

## 二、Phase 1：问题 3 —— "未知错误" 兜底字符串

### 2.1 目标
军规八条文："错误消息遵循三段式（现象 / 上下文 / 建议），`output::suggest()` 不留'未知错误'。"  
业务层两处 `"未知错误"` 兜底虽字面未覆盖，但精神要求改进，避免用户看到无上下文的兜底。

### 2.2 改动

**文件 1：`crates/cli/src/commands/deploy.rs`（约 L444）**

现状：
```rust
"部署失败：{}",
record.error.unwrap_or_else(|| "未知错误".to_string())
```

改为：
```rust
"部署失败：{}",
record.error.unwrap_or_else(|| format!(
    "部署记录未携带错误详情（deploy_id={}）", deploy_id
))
```

**文件 2：`crates/orchestration/src/validate.rs`（约 L115）**

现状：
```rust
last_err.unwrap_or_else(|| "未知错误".to_string())
```

改为：
```rust
last_err.unwrap_or_else(|| "会话测试失败（重试 3 次均未通过），未捕获底层错误".to_string())
```

### 2.3 验证
- `cargo test -p mangosteen-cli`、`cargo test -p mangosteen-orchestration` 全绿
- `grep -rn "未知错误" --include=*.rs crates` 应仅剩注释/字符串中的非兜底用法（retcode.rs 注释、mapping 等），业务兜底清零

### 2.4 军规符合性
军规八"错误消息可操作"精神落地；`output::suggest()` 已覆盖所有 `MnError` 变体，无兜底。

---

## 三、Phase 2：问题 4 —— 文档漂移（P0）

### 3.1 目标
README/DESIGN/AGENTS 的结构段落、规模数字、引擎数量与 `cargo` 实际结构对齐；解释 Ollama 兼容枚举保留原因。

### 3.2 改动

**`README.md` "代码结构" 段落**：
- `crates/device` → `crates/engine`（引擎插件 + 远端执行）
- 删除 `crates/base` 条目（已融合进 platform）
- 删除 `orchestration/src/launch.rs` 条目（已移除）
- "引擎插件注册表 2 个内置插件（llama.cpp + Ollama）" → "3 个内置插件（llama.cpp + Strata + vLLM）；Ollama/Sglang/TensorrtLlm 仅保留枚举兼容，未注册插件"
- "本地推理部署不支持（交由 Ollama）" → 补充"Ollama 作为兼容枚举保留（台账/配置），插件已移除，复用外部守护进程"

**`docs/DESIGN.md`**：
- §18 C3 行："注册表恰好 2 个内置插件（llama.cpp + Ollama）" → "3 个内置插件（llama.cpp + Strata + vLLM），Ollama/Sglang/TensorrtLlm 未注册"
- §2.2 规模数据更新为实际值：core 12,966 / provider 18,539 / gateway 11,621

**`AGENTS.md`**：
- 依赖行 `base（纯基础能力，最底层）→ platform` → `platform（唯一底层，OS 适配 + 通用基础）→ core → …`

### 3.3 验证
- 人工核对 `crates/` 目录与文档一致
- `grep -n "crates/device\|crates/base\b\|launch.rs" README.md docs/DESIGN.md AGENTS.md` 应无过时引用（除历史档案）

### 3.4 军规符合性
军规七"门禁不可跳过" + 文档一致性；README/DESIGN/AGENTS 与 `layering.rs` 断言一致。

---

## 四、Phase 3：问题 1 —— curl 调用统一（军规十）

### 4.1 目标
军规十条文："所有 curl 调用统一由 `mangosteen_platform::curl::{args, shell_prefix}` 构造，其中强制注入 `--max-redirs 0`。"  
当前 `core/download.rs`、`provider/drivers/curl.rs`、`platform/webfetch.rs` 自管 curl。  
下载/抓取场景需跟随重定向，与 `--max-redirs 0` 冲突，需扩展 platform::curl 提供 follow-redirects 变体，并更新条文。

### 4.2 平台层扩展（`crates/platform/src/curl.rs`）

新增两个函数，**均强制注入 `--max-redirs`**（仅上限不同）：

```rust
/// 跟随重定向的安全基础参数（下载/抓取场景）。
/// 默认最多跟随 5 次，防止无限跳转与认证头泄露。
pub fn args_follow(timeout_secs: u64, max_redirs: u32) -> Vec<String> {
    vec![
        "--max-redirs".to_string(), max_redirs.to_string(),
        "--location".to_string(),
        "--silent".to_string(),
        "--show-error".to_string(),
        "--noproxy".to_string(),
        "*".to_string(),
        "--max-time".to_string(),
        timeout_secs.to_string(),
    ]
}

/// 下载场景默认跟随 5 次重定向。
pub fn args_download(timeout_secs: u64) -> Vec<String> {
    args_follow(timeout_secs, 5)
}

/// shell 前缀版本（跟随重定向）。
pub fn shell_prefix_follow(opts: &[&str], timeout_secs: u64, max_redirs: u32) -> String { ... }
```

保留现有 `args()`（no-redirect，云 API）与 `shell_prefix()`（no-redirect）不变。

### 4.3 调用方改造

**`crates/core/src/download.rs`**（5 处）：
- `fetch_header_bytes`：`Command::new(&opts.curl_bin)` → 用 `platform::curl::args_download(30)` 基础参数 + 追加 `--fail`/`--connect-timeout 15`/`--max-time 30`/`--header Range`/`--dump-header`/`--output -`/url
- `measure_url_ms`：`curl_bin` → `platform::curl::args_download(timeout_secs)` + `--head`/`--fail`/`--write-out`/url
- `list_remote_files`、`search_remote`（2 处）：`platform::curl::args_download(30)` + `--fail`/`--max-time 30`/url
- 主下载循环（L660）：`platform::curl::args_download(opts.timeout_secs)` + `--fail`/`--continue-at -`/`--connect-timeout 15`/`--output part`/url

注意：`--location` 已由 `args_download` 提供，移除重复的 `.arg("--location")`。

**`crates/provider/src/drivers/curl.rs`**：
- `build_args`：将 `--location`/`--max-redirs 0` 替换为 `platform::curl::args(self.timeout_secs)` 的基础参数（云 API 不跟随重定向），移除重复实现；保留 `--request`/`--data-binary`/`--write-out`/url 追加
- `execute`：`Command::new(&self.curl_bin).args(self.build_args(req))` 保持，但 build_args 内部已含安全基线

**`crates/platform/src/webfetch.rs`**：
- `fetch`：`Command::new(&opts.curl_bin)` → `platform::curl::args_follow(opts.timeout_secs, 5)` 基础参数 + 追加 `--fail`/`--compressed`/`--connect-timeout 10`/`--max-filesize`/`--user-agent`/url；移除重复 `--location`

### 4.4 守护测试扩展（`crates/cli/tests/layering.rs`）

新增断言（军规十守护扩展）：
- 扫描 `mangosteen-core`/`mangosteen-provider`/`mangosteen-platform` 生产代码，若出现 `Command::new(` 且附近含 `"curl"`，必须在同一文件出现 `platform::curl::` 或 `crate::curl::` 引用（即通过统一模块构造）
- 或更简单：断言 `core/src/download.rs`、`provider/src/drivers/curl.rs`、`platform/src/webfetch.rs` 均含 `platform::curl::` / `crate::curl::` 引用，且不含裸 `.arg("--location")` 与 `.arg("--max-redirs")` 直接调用（强制走 helper）

### 4.5 RULES.md 条文修订（军规十）

原条文：
> 所有 curl 调用统一由 `mangosteen_platform::curl::{args, shell_prefix}` 构造，其中强制注入 `--max-redirs 0`

修订为：
> 所有 curl 调用统一由 `mangosteen_platform::curl` 模块构造。云 API/探活场景使用 `args()`/`shell_prefix()`（注入 `--max-redirs 0`，不跟随重定向）；下载/抓取场景使用 `args_download()`/`args_follow()`/`shell_prefix_follow()`（注入 `--max-redirs N`，N 默认 5，防止无限跳转）。**禁止**在调用方直接 `.arg("--location")`/`.arg("--max-redirs")`/`Command::new(...curl...)` 绕过模块。

### 4.6 验证
- `cargo fmt --all -- --check`
- `cargo clippy --workspace --all-targets -- -D warnings`
- `cargo test -p mangosteen-core`（下载单测）、`cargo test -p mangosteen-provider`、`cargo test -p mangosteen-platform`
- `cargo test -p mangosteen-cli --test layering`（含新增守护）
- 手动 smoke：模型下载（ModelScope 跳转 CDN）仍能完成；webfetch 抓取仍能跟随重定向

### 4.7 军规符合性
军规十"所有 curl 调用统一由 platform::curl 构造"完全落地；`--max-redirs` 在所有路径强制注入（上限因场景而异，但均受模块控制）。

---

## 五、Phase 4：问题 2 —— InferenceEngine 枚举/注册表张力

### 5.1 目标
军规二："新增引擎 = 新增 `crates/engine/src/<engine>.rs` + `lib.rs` 注册 + 注册表一行，主链路一行不动"；"上层不得持有具体引擎类型"。  
当前 `InferenceEngine` 6 变体混用"兼容枚举"与"可部署引擎"，settings 暴露全部 6 个，用户可选 Sglang/TensorrtLlm 死路；`core/config.rs` 1732 行含引擎 URL/能力表，耦合过重。

### 5.2 改动 A：注册状态区分（core）

**`crates/core/src/config.rs`**：

新增方法（不改变枚举本身，保持配置兼容）：
```rust
/// 是否已在 EnginePlugin 注册表登记（可部署）。
/// 与 is_supported() 区分：Ollama 支持但未注册（外部服务模式）。
pub fn is_registered(self) -> bool {
    matches!(self, Self::LlamaCpp | Self::Strata | Self::Vllm)
}
```

更新 `is_supported()` 文档：明确 Ollama = 外部服务模式（支持但未注册）。

### 5.3 改动 B：settings handler 过滤（gateway）

**`crates/gateway/src/http/handlers/settings.rs`**：

GET /settings 的 `engines` 列表：保留 `all()`（供 UI 展示全部 mainstream 引擎 + 状态），但新增 `"registered": e.is_registered()` 字段，与现有 `"supported"` 并存。

PUT /settings 的 engine 切换：拒绝 `!is_supported()` 的引擎（Sglang/TensorrtLlm），返回 400 + "该引擎尚未适配（未注册插件），请改用 llama.cpp / Strata / vLLM / Ollama"。Ollama 仍允许（supported）。

### 5.4 改动 C：capability 表下沉（core → engine）【P1，可选】

将 `InferenceEngine::capabilities()` / `recommended_format()` / `binary_name()` / 引擎 URL 表从 `core/config.rs` 迁移到 `engine` crate，core 仅保留枚举 + parse + `is_supported`/`is_registered`/`id`/`display_name`/`all`。

**风险**：改动面大，需同步 gateway/settings、cli/doctor、models 引用。建议作为独立 PR，不在本次必做范围。军规符合性：core 不再持有引擎 knowledge，更符合军规六"core 承载大模型与推理能力"边界本意；但当前实现未违反军规字面，此为 P1 优化。

### 5.5 守护测试扩展（layering）

新增断言：`crates/gateway/src/http/handlers/settings.rs` 中 engine 列表必须包含 `"registered"` 字段或 `is_registered()` 调用；PUT 路径必须拒绝未支持引擎（源码含 `is_supported()` 检查）。

### 5.6 测试更新

- `crates/gateway/tests/e2e.rs` `e2e_engine_selection_defaults_to_llama_cpp_and_rejects_unsupported`：新增 `is_registered()` 断言（LlamaCpp/Strata/Vllm true；Ollama false；Sglang/TensorrtLlm false）；现有 `all().len() >= 5` 断言保持。
- 新增 `e2e_settings_rejects_unregistered_engine`（可选）。

### 5.7 验证
- `cargo test -p mangosteen-core`、`cargo test -p mangosteen-gateway`、`cargo test -p mangosteen-cli --test layering`
- 手动：settings GET 返回 `registered` 字段；PUT 选 Sglang 返回 400

### 5.8 军规符合性
军规二"新增引擎 = 插件 + 注册一行，主链路不动" + "上层不得持有具体引擎类型"；`deploy.rs` 已按 `engines_registry.by_name()` 判定，settings 现在也按 `is_supported()` 过滤，避免用户选到死路。军规六 core 边界通过 capability 表迁移（P1）进一步巩固。

---

## 六、Phase 5：验证与军规符合性确认

### 6.1 门禁（全量）

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace          # CI 上跑，本机 SIGTERM 风险
cargo test -p mangosteen-cli --test layering
cargo test -p mangosteen-cli --test release_assets
```

### 6.2 军规符合性复核表（目标 10/10）

| 军规 | 修复前 | 修复后 | 证据 |
|------|--------|--------|------|
| 一 网关唯一收口 | ✅ | ✅ | 不变 |
| 二 引擎插件化 | ✅（张力） | ✅ | `is_registered()` + settings 过滤 + deploy.by_name |
| 三 多云驱动 | ✅ | ✅ | 不变 |
| 四 平台差异内联 | ✅ | ✅ | 不变 |
| 五 依赖方向 | ✅ | ✅ | 不变 |
| 六 五层职责 | ✅ | ✅ | capability 表迁移（P1）进一步巩固 |
| 七 验证门禁 | ✅ | ✅ | 全量门禁 + 新增守护 |
| 八 错误契约 | ✅（兜底） | ✅ | "未知错误"兜底清零 |
| 九 状态机 | ✅ | ✅ | 不变 |
| 十 安全红线/curl | ⚠️ | ✅ | 所有 curl 走 platform::curl，`--max-redirs` 强制注入 |

### 6.3 RULES.md 附录更新

在"军规维护"附录追加：
> - 军规十（2026-12-09 修订）：platform::curl 扩展 follow-redirects 变体（`args_download`/`args_follow`/`shell_prefix_follow`），下载/抓取场景注入 `--max-redirs N`（默认 5）；云 API/探活仍用 no-redirect 变体。所有调用方禁止绕过模块。
> - 军规二（2026-12-09 修订）：`InferenceEngine` 新增 `is_registered()` 区分"已注册插件"与"兼容枚举"；settings 层按 `is_supported()` 过滤，避免用户选到未适配引擎。

### 6.4 报告更新
- 更新 `docs/ARCH-REVIEW-RULES-2026-12-08.md` §三（不符合项）标注"已修复"，§五 优化建议标注完成状态。

---

## 七、回滚策略

| 阶段 | 回滚方式 |
|------|----------|
| Phase 1 | git revert 单 commit（2 处字符串） |
| Phase 2 | 文档 revert |
| Phase 3 | 平台层新增函数可保留（向后兼容），仅 revert 调用方改造；layering 新增断言 revert |
| Phase 4 | `is_registered()` 新增方法向后兼容；settings PUT 过滤 revert 为接受任意 parseable |
| Phase 5 | 无代码改动 |

每 Phase 独立 commit，便于 bisect。

---

## 八、不在本次范围（延后）

- 问题 5：巨型文件内聚性（`provider/orchestrator.rs` 3942、`platform/remote.rs` 3714、`orchestration/lifecycle.rs` 3116、`models/src/lib.rs` 2504、`provision.rs` 2324）—— 单独排期，需同步更新 layering C6 存在性断言。
- Phase 4 改动 C：capability 表下沉 core → engine（P1，独立 PR）。
- platform 提供 `terminal` 模块封装 CLI unsafe（P2）。
- models crate 测试与生产分离（P2）。
- 厂商 HTTP 调用独立线程池（P2）。

---

## 九、执行确认

请确认是否按 Phase 1 → 5 顺序执行。建议先执行 Phase 1 + Phase 2（低风险，快速见效），验证门禁后再推进 Phase 3 + Phase 4。
