# 重构后 core / base 最终代码组成预测与周边改动点

> 状态：**预测/规划（分析态，未改任何代码）**
> 依据：`docs/REFACTOR-GUIDE.md`、`docs/REFACTOR-RESPONSIBILITY-AND-DEPENDENCY.md` §2.6、`docs/RULES.md` 军规五/六
> 目标：让 `base` 成为**与业务无关的纯基础能力层**、`core` 成为**依赖 base 的业务基础逻辑层**，彻底消除当前 `base → core` 的语义倒置。

---

## 一、目标分层与依赖方向（DAG）

```text
交互层    session / cli / webui
   ↑
网关层    gateway
   ↑
编排层    orchestration
   ↑
执行供应  engine  ⟂  provider        （平级独立，互不依赖）
   ↑
业务基础  core    （模型部署 / 推理 / 集成 业务逻辑）
   ↑
基础能力  base    （与业务无关的通用能力 + 最小 OS 原语）
   ↑
平台适配  platform （硬件采集 / 进程 / SSH / 文档转换 / 资源监控）
```

**关键决策（推荐方案 R）**：`base` 置于**最底层**，承载 `error / time / privacy / gguf / transport` 等纯 std 能力，并吸收最小 OS 原语 `fs`（原子写 / 权限 / canonicalize，含 `cfg`）。`platform` 上移一层，只保留硬件/进程/SSH/文档转换/资源监控，并依赖 `base` 取 `MnError`。`core` 依赖 `base + platform`。

> 这样得到严格无环 DAG：`platform → base → core → engine/provider → orchestration → gateway → 交互`。
> 代价：`军规「cfg 只允许出现在 platform」`需修订为「cfg 只允许出现在 platform 与 base::fs」。替代方案 P（把 error/time 留在 platform）见 §七。

---

## 二、base 最终代码组成（纯基础能力，零业务）

| 文件 | 来源 | 职责（与模型部署/推理业务无关） |
|------|------|------|
| `error.rs` | core 迁入 | `MnError / MnResult` 统一错误契约、`code()/exit_code()/is_retryable()` |
| `time.rs` | core 迁入 | 时间戳/格式化纯函数 |
| `privacy.rs` | core 迁入（合并 platform::privacy） | IP/SSH 端点/错误原文脱敏纯函数 |
| `gguf.rs` | core 迁入 | GGUF 头部与元数据**格式解析**（纯解析，不含业务判定） |
| `transport.rs` | core 迁入 | 跨层 HTTP 请求/响应 DTO 与 trait（无 IO） |
| `identity.rs` | core 迁入 | 产品名/版本/配置目录名等常量 |
| `fs.rs` | platform 迁入 | 原子写、私有权限、`read_to_string_opt`、`canonicalize_for_access`、`ensure_dir`、`human_bytes`（含 `cfg`，base 唯一 OS 触点） |
| `paths.rs` | platform 迁入 | `ConfigPaths` 数据模型 + 跨平台配置/缓存目录解析 |
| `json_store.rs` | 保留（删除 platform::json_store 重复） | 通用 JSON 单文件存储：原子写 + 私有权限 + `.bak` 兜底 |
| `guard.rs` | 保留（去 `StorageConfig` 耦合） | 文件访问白名单 + 符号链接逃逸防护（参数化 `max_bytes/whitelist`） |
| `download.rs` | 保留（去 `ModelSource` 耦合） | 通用字节搬运：`.part` + 续传 + SHA-256 + 原子改名（入参改为 `(url, filename)`） |
| `extract.rs` | 保留 | 文档文本提取：纯文本直读 + 富文档走系统工具 |
| `webfetch.rs` | 保留 | URL → 正文纯文本 |
| `config.rs` | 保留（泛型化） | `ConfigStore<T: Serialize+DeserializeOwned>` + `ConfigSource` 发现/加载/写入/权限收紧 |

**base 依赖**：`serde / serde_json / toml / sha2` +（可选）`libc/windows-sys`（仅 `fs.rs`）。**不再依赖 core**。

---

## 三、core 最终代码组成（业务基础逻辑，依赖 base）

| 文件 | 来源 | 职责（模型部署/推理/集成业务） |
|------|------|------|
| `model.rs` | 保留 | `ModelSpec / ModelEntry / ModelLocation` 模型台账领域类型 |
| `hardware.rs` | 保留 | 硬件画像数据结构（消费 platform 采集结果） |
| `estimate.rs` | 保留 | 显存/内存/算力需求计算与可行性判定 |
| `policy.rs` | 保留 | 多维加权打分与节点选择策略 |
| `plan.rs` | 保留 | 部署方案（本地参数/云端参数、`DeploymentPlan`） |
| `cloud.rs` | 保留 | 算力实例统一抽象、`ProviderDriver` 接口 |
| `net.rs` | 保留 | 端口映射/隧道/存储映射描述 |
| `source.rs` | 保留 | 模型源（ModelScope/HF/私有）领域模型与地址解析 |
| `template/` | 保留 | 预置模型模板（qwen 系列等，2918 行） |
| `config.rs` | 保留（业务模型） | `Config / SecretRef / StorageConfig` 等业务配置模型；`type AppConfigStore = base::ConfigStore<Config>` |
| `state.rs` | base 迁入 | 部署台账持久化（`StateStore`，跨会话恢复） |
| `models.rs` | base 迁入 | 模型台账管理（`ModelStore`：登记/哈希/删除/版本） |
| `quantize.rs` | base 迁入 | 模型量化（可选工具能力，`QuantizerProbe`） |

**core 依赖**：`mangosteen-base` + `mangosteen-platform` + `serde/serde_json/toml/sha2`。

---

## 四、platform 精简

保留：`hardware.rs`(采集) / `process.rs` / `resmon.rs` / `docconv.rs` / `ssh.rs`。
迁出：`fs.rs → base`、`paths.rs → base`、`json_store.rs → 删除（base 已有）`、`privacy.rs → 删除（base 已有）`。
platform 依赖改为：`mangosteen-base`（取 `MnError/时间/ConfigPaths`）+ `serde` + 平台 syscall 依赖。

---

## 五、迁移映射表（from → to）

| 模块 | 现位置 | 目标位置 | 跨 crate 引用数（src+tests） |
|------|--------|----------|------|
| error / MnError / MnResult | core | **base** | 50 文件 import 行 |
| time | core | **base** | 48 行（8 crate） |
| privacy | core(+platform 重复) | **base**（合并） | 7 行 |
| gguf | core | **base** | 5 行 |
| transport | core | **base** | 1 行 |
| identity | core | **base** | 10 行 |
| fs / paths | platform | **base** | platform 内部 + base 内部 |
| json_store | platform(重复) | **删 platform，留 base** | 0 外部 |
| state | base | **core** | 35 行（cli/gateway/orchestration） |
| models | base | **core** | 1 行 |
| quantize | base | **core** | 0 外部 |
| config(ConfigStore) | base | **base（泛型化）** | 7 行 |
| config(业务模型) | core | **core** | 89 行 |

---

## 六、周边改动点

### 6.1 Cargo.toml 依赖翻转
- `base`：删除 `mangosteen-core`，保留/新增 `libc/windows-sys`（fs）。
- `platform`：`mangosteen-core` → `mangosteen-base`。
- `core`：新增 `mangosteen-base` + `mangosteen-platform`。
- 上层 crate（engine/provider/orchestration/gateway/cli/session）：`mangosteen-core` 依赖保留，新增/保留 `mangosteen-base`（因 base 现在是底层，通常已传递可用，但直接用了 base 类型的需显式声明）。

### 6.2 use 重映射规模
- `use mangosteen_core::{MnError, MnResult}` → `mangosteen_base::...`：**50 处**。
- `mangosteen_core::time` → `mangosteen_base::time`：**48 处**。
- `core::privacy/gguf/transport/identity` → `base::...`：约 **23 处**。
- `base::state/models` → `core::...`：**36 处**。
- 过渡期在 core 保留 `pub use mangosteen_base::{...}` re-export，可把 50+48 处降到「只改 base 内部」，上层零改动（推荐）。

### 6.3 去业务耦合改造（base 必须做的“通用化”）
- `base::config`：`ConfigStore<Config>` → `ConfigStore<T>` 泛型；`ConfigPaths` 留 base。
- `base::download`：入参 `ModelSource` → `(url, filename)`，切断对 `core::source` 依赖（现 2 处）。
- `base::guard`：入参 `StorageConfig` → 裸 `max_bytes/whitelist`（现 1 处）。
- 以上 3 处是 base 对 core 业务耦合的**全部来源**（`grep base→core::business = 14 行`），改完 base 对 core 依赖归零。

### 6.4 守护测试 `crates/cli/tests/layering.rs`
- **C5 白名单重写**（当前 536–607 行）：
  - `mangosteen-base` → `&[]`（最底层，不依赖任何自家 crate）。
  - `mangosteen-platform` → `&["mangosteen-base"]`。
  - `mangosteen-core` → `&["mangosteen-base","mangosteen-platform"]`。
  - 其余层白名单同步下移（engine/provider 增加 base）。
- **C5 断言翻转**：`c5_base_does_not_depend_on_execution_or_gateway` 保留并新增 `mangosteen-core` 到禁止列表（base 不得依赖 core）。
- **新增 C8**：断言 `core` 的 manifest 含 `mangosteen-base` 且 base 的 manifest **不含** `mangosteen-core`（把“倒置”钉死为可执行门禁）。
- 现有 `c4_default_config_is_cloud_only` 等不受影响。

### 6.5 文档/军规同步
- `docs/RULES.md` 军规五：补充 `base(最底层) → platform → core` 方向；军规「cfg 仅在 platform」修订为「platform + base::fs」。
- `AGENTS.md`：模块地图更新。
- `docs/REFACTOR-RESPONSIBILITY-AND-DEPENDENCY.md` §2.6：标记为「已出目标组成」，重构时勾稽。

---

## 七、风险与回滚

| 风险 | 影响 | 缓解 |
|------|------|------|
| base::fs 引入 cfg，弱化军规 | 架构纯度 | 限定仅 `fs.rs`，C2 测试白名单显式放行 base::fs |
| 50+48 处 import 大改 | 编译中断 | core re-export 过渡，分 crate 批改 |
| state/models 迁 core 后 base 引用倒挂 | 循环依赖 | 先泛型化 config/download/guard，再迁 state/models |
| platform 上移引发 paths 语义变化 | 配置目录解析 | paths 纯函数化 + 单测覆盖 |

**回滚**：每阶段独立可回退（revert 单阶段 commit），re-export 过渡保证任一阶段结束时代码可编译、23 项守护全绿。

**替代方案 P**：若不愿 base 含 cfg，则把 `error/time` 留在 `platform`（platform 最底层），base 依赖 platform。代价是 error 语义上归 platform，且 core 仍需依赖 platform。推荐度低于 R。

---

## 八、建议落地顺序（与 REFACTOR-GUIDE 对齐）

1. **阶段 4a**：core 增 re-export `pub use base::{error,time,privacy,gguf,transport,identity}` → 上层零改动。
2. **阶段 4b**：物理迁移 error/time/privacy/gguf/transport/identity 到 base，platform::fs/paths 下沉 base，删重复 json_store/privacy。
3. **阶段 4c**：泛型化 base::config、去耦合 base::download/guard。
4. **阶段 4d**：state/models/quantize 迁 core。
5. **阶段 4e**：翻转 Cargo 依赖 + 重写 C5 + 新增 C8，跑 `cargo test -p mangosteen-cli --test layering`（目标 24 项全绿）。
---

## 九、实现注记（2026-12-07 落地结果）

阶段 4 已落地，依赖方向 `platform → base → core` 成立，全量门禁绿（layering 24 项，含新增 C8）。与本文预测的组成有以下**有意偏差**：

| 模块 | 预测 | 实际落地 | 原因 |
|------|------|----------|------|
| `config`（ConfigStore/ConfigSource/LoadedConfig） | base 泛型化 `ConfigStore<T>` | **core**（`core::config_store`，`core::config` re-export） | `ConfigStore` 的 load/save API 以业务 `Config` 为类型，泛型化会波及 7 个使用文件（含进行中的 gateway 改动）；随业务落 core 同样达成「base 零业务」，churn 最小 |
| `download` | base，入参 `(url, filename)` | **core**（`core::download`，core 根 re-export） | 与 `core::source`（ModelSource/ModelRef、HF/ModelScope URL 语义）深度耦合约 15 处，强拆会重写 1600 行并波及 gateway 拉取子系统；模型下载 URL 语义本属业务 |
| `docconv` | platform | **base**（`base::docconv`） | `base::extract` 依赖它；若留 platform 会形成 base→platform 反向依赖。cfg 白名单相应扩展为 `base::fs/paths/docconv` |
| `hardware`（数据结构） | core | **platform**（`platform::hardware_profile`，`core::hardware` re-export） | platform 采集直接构建 `HardwareProfile`；定义留 core 会形成 platform→core 环。core 依赖 platform 本是预测方案的一部分 |
| `fs`/`paths` 下沉后的上层引用 | 全量改 use | **platform 保留 re-export shim**（`platform::fs`/`platform::paths` = `pub use base::*`） | 20+ 上层文件零改动，物理归属仍在 base，白名单按 manifest 判定不受影响 |

落地后 DAG（`cargo tree` 实测）：`base→∅`、`platform→base`、`core→base+platform`、`session/engine→core+platform(+base)`、`provider→core+engine+platform`（engine 解耦属阶段 1–3）、`orchestration/gateway/cli` 各层齐全。
