# 注册机制共用性评审报告（2026-12-08）

## 一、结论摘要（TL;DR）

| 问题 | 结论 |
|------|------|
| 引擎注册与云厂商注册是否同构？ | **形同神不似**：四要素一一对应，四处领域语义本质不同 |
| 能否共用公共能力？ | **能，但只能共用"薄契约"，不能共用"厚策略"** |
| 是否应统一为一个 Registry 框架？ | **不建议**：会把领域差异塞进泛型参数，制造配置怪胎 |
| "新云厂商框架零改动"目标是否已达成？ | **已达成**：上一轮 provider 静态注册已实现，无需更高层抽象 |
| 推荐动作 | 抽取 `base::registry` 薄契约 + 两侧薄适配 + 守护模板共用；或维持现状仅统一守护口径 |

**核心洞察**：让"框架机制不需要更改"的是**静态清单模式本身**，而不是一个凌驾其上的公共框架。两套机制已经用同一个模式各自达成了这个目标。再抽一层公共框架，增加的是层次，不是扩展性。

---

## 二、现状对比（基于当前磁盘代码）

| 维度 | 引擎注册（`engine::plugin`） | 云厂商注册（`provider::registry`） | 可统一性 |
|------|------------------------------|-------------------------------------|----------|
| 注册项 | `EngineRegistration { engine: InferenceEngine, factory }` | `ProviderRegistration { driver: &'static str, factory }` | 形同：key + 工厂 |
| 清单 | `BUILTIN_REGISTRATIONS`（3 项） | `BUILTIN_PROVIDER_REGISTRATIONS`（2 项） | ✅ 语义相同 |
| 构建上下文 | `EngineBuildContext`（路径/日志/env） | `ProviderBuildContext`（配置/凭证/传输） | ✅ 都是通用值对象 |
| Key 类型 | **封闭枚举** `InferenceEngine`，编译期穷尽 | **开放字符串** `&'static str`，运行时配置 | ❌ 本质差异 |
| 工厂签名 | `fn(&Ctx) -> Box<dyn Trait>`（infallible） | `fn(&Ctx) -> MnResult<Box<dyn Trait>>`（fallible） | ⚠️ 可用 Result 统一，但引入噪音 |
| 注册表生命周期 | 进程级 `OnceLock` 单例（`plugin_for`） | 按 `config.providers` 每次重建 | ❌ 本质差异 |
| 失败策略 | 无失败；未实现引擎明确拒绝 | 部分失败收集 `skipped`，不中断其它 | ❌ 领域容错要求 |
| 兜底语义 | 无兜底 | REST 通配兜底 `driver = "*"` | ❌ 引擎无对应概念 |
| 去重策略 | 同引擎保留首个 | 同名覆盖（配置热更新预期） | ❌ 语义相反 |
| Trait 归属 | `EnginePlugin` 在 engine crate | `ProviderDriver` 在 core crate | ⚠️ 分层位置不同 |
| 消费者 | orchestration / gateway 持有 | core 定义容器，provider 构建 | ❌ 依赖方向不同 |

**关键判断**：四处 `❌` 不是实现细节，而是**领域规则**。云厂商凭证可能缺失（`secret.resolve(env)` 失败）必须"跳过不中断"；引擎插件从纯配置构造不会失败；引擎的封闭枚举让守护 `c3_unimplemented_engines_are_absent_from_registry` 能编译期识别"未适配器"。统一这些会同时破坏两条守护链。

---

## 三、共用边界：三层划分

### L1 契约层 —— 应当共用（零风险，已在用）

- 命名与结构约定：`Registration { key, factory }` + `BUILTIN_*_REGISTRATIONS` + `*BuildContext` + 各模块 `pub static REGISTRATION`。
- 扩展公式统一：**实现 trait + 导出 REGISTRATION + 清单加一行 + 上层零改动**。
- 现状已天然对齐，只需写进文档（RULES 军规十一已含此表述）。

### L2 工具层 —— 可选共用（中等收益，需谨慎）

在 `base` 层放一个**纯泛型**注册原语（无业务语义、无 crate 依赖，与 `json_store`/`guard` 同级）：

```rust
// crates/base/src/registry.rs（建议新增）
pub trait StaticRegistration {
    type Context;
    type Item;
    type Error;
    fn key(&self) -> &str;
    fn build(&self, ctx: &Self::Context) -> Result<Self::Item, Self::Error>;
}

pub fn select<'a, R: StaticRegistration>(
    manifest: &'a [&'a R],
    key: &str,
    ctx: &R::Context,
) -> Option<Result<R::Item, R::Error>> {
    manifest.iter().copied().find(|r| r.key() == key).map(|r| r.build(ctx))
}
```

两侧薄适配：
- 引擎侧：`Error = Infallible`，`key() = self.engine.id()`，工厂包 `Ok(...)`；`by_name` 保留 `InferenceEngine::parse` 做别名归并。
- 云厂商侧：`Error = MnError`，`key() = self.driver`，通配兜底由 `build_one` 在 `select` 返回 `None` 时再查 `"*"`。

**收益**：为未来第三类可插拔实体（模型源 `source`、传输后端 `transport`、通知渠道）提供统一范式；守护可共用模板。
**代价**：base 多一个模块；引擎工厂要包 `Ok`；两侧各加一层 trait impl。

### L3 策略层 —— 不建议共用（高风险，负收益）

以下必须留在各自领域，禁止塞进公共框架：

- `EngineRegistry` 的 `Vec<Arc<dyn>>` + `OnceLock` 单例 vs `DriverRegistry` 的 `BTreeMap<String, Box<dyn>>` + 按配置重建。
- 引擎的"未实现明确拒绝" vs 云厂商的"通配兜底 + 部分失败不中断"。
- 去重策略（保留首个 vs 覆盖）。
- key 的封闭枚举 vs 开放字符串——**统一成字符串会丢掉编译期穷尽检查**，直接削弱 `c3_unimplemented_engines_are_absent_from_registry`。

强行统一的结果是一个带 5+ 泛型参数和 matcher/fallback/dedup 策略闭包的"配置怪胎"，违反 YAGNI，且让框架理解过多领域语义。

---

## 四、关于"零清单改动"的边界说明

若目标是**连清单那一行都不用加**（真正自动发现），需要 `inventory` / `linkme` 式链接期自注册。当前仓库无此类依赖，且该方案有三个硬伤：

1. 清单顺序不确定（链接器决定），破坏当前稳定遍历与守护断言；
2. 被迫引入新 crate 依赖，与"离线可构建"约束冲突；
3. Rust 链接模型下**新模块仍需被 crate 引用才会链接进来**，"零改动"实际做不到。

因此"加一行清单"是当前 Rust 工程下零感知与可控性的最优点，不建议替换。

---

## 五、ROI 与决策建议

| 方案 | 收益 | 成本/风险 | 适用条件 |
|------|------|-----------|----------|
| **保持现状 + 共用守护模板** | 零风险，文档统一口径 | 无 | 近期只有引擎、云厂商两类插件，且不频繁变动 —— **当前推荐** |
| **L2 薄契约抽取** | 统一扩展范式，惠及未来第三类插件 | base 加模块 + 两侧适配 + 全量回归 | 明确计划接入第三类可插拔实体 |
| **L3 完全统一** | 理论上一套框架 | 破坏两条守护链，语义泄漏，1105 测试需重写 | 不建议 |

**建议**：先采用"保持现状 + 共用守护模板"；若确认要接入第三类可插拔实体，再按 L2 抽取 `base::registry`，并在抽取时同步把 `c3_*` / `c7_*` 注册守护改成共用模板。

---

## 六、附：本次评审未改动生产代码

本报告仅做评审，未修改任何 `.rs` 生产代码。工作区门禁保持上一轮状态：`fmt` / `clippy -D warnings` / `build` / `cargo test --workspace`（1105 passed / 3 ignored）全绿。
