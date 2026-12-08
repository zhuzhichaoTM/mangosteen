# 模型下载从 engine 迁移到 core — 重构计划

> 记录时间：2026-12-07
> 关联军规：军规五（依赖方向自上而下）、军规六（五层架构完整与职责边界）、军规一（引擎差异插件化）
> 目标：把 `engine::node::{download_model_node, download_model_node_inner}` 的**远端节点模型下载**逻辑迁移到 `core`，新增 `crates/core/src/remote_model_download.rs` 模块，支持在远端节点执行各种模型权重文件下载（GGUF / safetensors / onnx / pytorch / 辅助文件等）；**下载哪个模型、何时下载由编排层 orchestration 调度决定，从哪个 URL 下载由 core 底层测速择优决定**（core 提供下载执行与选源能力）。

---

## 一、目标职责边界

| crate | 层 | 只做 | 绝不做 |
|-------|----|------|--------|
| `engine` | 第四层·执行 | 推理引擎插件的全部生命周期：**引擎二进制**下载、启动、停止、探活、诊断 | 模型权重文件的下载、URL 选择、格式校验 |
| `core` | 第三层·业务基础 | **模型下载执行能力**（远端节点 + 本地）：格式识别、候选 URL 生成与测速择优（国内/国外）、进度/取消、SHA-256/大小校验、GGUF 魔数校验 | 决定下载哪个模型 / 何时下载（调度权在 orchestration）；云厂商 API、SSH 引导、引擎启停 |
| `orchestration` | 第三层·编排 | **调度**：决定下载哪个模型（主/辅助清单）、何时下载（顺序/并发/重试）、进度/取消回调、回写 `cloud_plan` | 直接实现下载细节；决定从哪个 URL 下载（交给 core 测速择优） |

依赖方向不变：`core → platform → base`，engine/provider/orchestration 通过 core 公开 API 调用，engine 不再暴露模型下载符号。

---

## 二、当前状态（迁移前）

- `crates/engine/src/node.rs`：
  - `download_model_node(target, plan, hf_token, on_progress, should_cancel) -> MnResult<String>`
  - `download_model_node_inner(target, plan, hf_token, on_progress, should_cancel, skip_gguf_check) -> MnResult<String>`
- 唯一外部调用方：`crates/orchestration/src/provision.rs::download_all_node_models`（line ~729，`download_model_node_inner`）。
- `download_model_node`（公开包装）无外部调用方，仅 engine 单元测试引用。
- 逻辑依赖：
  - `plan: &CloudPlan`（`model_path` / `download_url` / `download_bytes` / `download_sha256` / `engine.engine`）
  - `platform::remote`：`remote_file_size`、`remote_download_completed`、`remote_file_is_gguf`、`remote_http_content_length`、`download_model_remote_with_progress`
  - `MnError::Network`、HF token、进度回调、取消回调
- 已有本地下载能力：`core::download`（`download_model` / `DownloadOptions` / `Downloaded`）+ `core::source`（`ModelSource` / `ModelRef` / `huggingface_candidates` / `ranked_candidates` / `pick_fastest`）——支持国内/国外 URL 候选与测速择优，但仅本地磁盘。
- `core::download::detect_format` 已支持 gguf/safetensors/onnx/pytorch/tensorrt/config/其他 格式识别。

---

## 三、目标设计

### 3.1 新模块：`crates/core/src/remote_model_download.rs`

> 命名 `remote_model_download` 以区别于既有的本地 `download`；对外 re-export 为 `mangosteen_core::remote_model_download`。
>
> ### 调度边界（核心原则）
>
> - **core 只做“执行 + 选源”**：给定一个 `RemoteModelDownloadRequest`（目标路径 + 候选 URL 列表 + 格式 kind + 校验信息），在 SSH 远端节点完成下载/续传/校验并返回最终路径；**从哪个 URL 下载由 core 底层决定**——core 对候选 URL 做测速并择优最佳下载方式（国内/国外镜像/源站），失败自动 fallback 到下一个候选。core **不决定**下载哪个模型、何时下载、是否并发。
> - **orchestration 负责“调度”**：决定主模型/辅助模型清单、何时下载（顺序/并发/重试）、进度/取消回调、回写 `cloud_plan`。候选 URL 的**集合**可由 orchestration 提供（如白名单/用户指定），但**最终从哪个 URL 下**由 core 测速择优决定。所有“下什么/何时下”信息通过 `RemoteModelDownloadRequest` 传入 core。
> - 这样 core 保持纯执行能力，可被 engine/provider/orchestration 任意复用；调度策略的变更只影响 orchestration，不触碰下载实现。

#### 3.1.1 类型

```rust
/// 远端节点上的模型文件格式（决定校验策略）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelFileKind {
    /// GGUF 容器：必须通过 GGUF 魔数校验（前 4 字节）。
    Gguf,
    /// 原始权重/其他格式（safetensors/onnx/pt/bin/…）：不校验魔数。
    Raw,
    /// 辅助数据（mmproj/MTP/imatrix/LoRA/分片）：跳过魔数校验。
    Auxiliary,
}

impl ModelFileKind {
    /// 由远端路径/文件名推断；识别不了回落 Raw（不阻断下载）。
    pub fn from_path(path: &str) -> Self;
    /// 是否跳过 GGUF 魔数校验。
    pub fn skip_gguf_check(&self) -> bool;
}

/// 单个下载候选地址（国内/国外/镜像）。
#[derive(Debug, Clone)]
pub struct DownloadCandidate {
    pub label: String,   // "hf-mirror" / "huggingface" / "modelscope" / 自定义
    pub url: String,
}

/// 远端模型下载请求（与 CloudPlan 解耦，便于单测与复用）。
#[derive(Debug, Clone)]
pub struct RemoteModelDownloadRequest {
    pub remote_path: String,            // 落盘到节点的绝对路径（plan.model_path）
    pub candidates: Vec<DownloadCandidate>, // URL 候选（国内/国外/镜像），由 orchestration 提供集合；core 底层测速择优 + fallback
    pub expected_bytes: Option<u64>,    // 计划字节数（仅参考，不强校验）
    pub expected_sha256: Option<String>,// 期望 SHA-256（提供则强制校验）
    pub hf_token: Option<String>,       // HF 鉴权 token
    pub kind: ModelFileKind,            // 文件格式（决定校验）；GGUF 魔数仅在 Gguf kind 执行
}

/// 远端模型下载器（SSH 节点）。
pub struct RemoteModelDownloader<'a> {
    pub target: &'a SshTarget,
    pub request: &'a RemoteModelDownloadRequest,
    pub on_progress: Option<&'a (dyn Fn(u64, Option<u64>) + Send + Sync)>,
    pub should_cancel: Option<&'a (dyn Fn() -> bool + Send + Sync)>,
}

impl RemoteModelDownloader<'_> {
    pub fn execute(&self) -> MnResult<String> {
        // 1. 探活（confirm_remote_reachable）——可选，由调用方保证
        // 2. 远端文件就绪检查：大小 > 0 && .download.ok 标记 && (kind 非 Gguf || GGUF 魔数)
        // 3. 不就绪 → 依次尝试 candidates（主 + fallback），download_model_remote_with_progress
        // 4. 最终核验：非空 + (kind 非 Gguf || GGUF 魔数)
        // 5. 返回 remote_path
    }
}
```

#### 3.1.2 便捷函数（兼容旧调用签名）

```rust
/// 兼容旧 `engine::node::download_model_node` 签名的包装。
pub fn download_model_node(
    target: &SshTarget,
    plan: &CloudPlan,
    hf_token: Option<&str>,
    on_progress: Option<&(dyn Fn(u64, Option<u64>) + Send + Sync)>,
    should_cancel: Option<&(dyn Fn() -> bool + Send + Sync)>,
) -> MnResult<String>;

/// 兼容旧 `engine::node::download_model_node_inner` 签名的包装（skip_gguf_check）。
pub fn download_model_node_inner(
    target: &SshTarget,
    plan: &CloudPlan,
    hf_token: Option<&str>,
    on_progress: Option<&(dyn Fn(u64, Option<u64>) + Send + Sync)>,
    should_cancel: Option<&(dyn Fn() -> bool + Send + Sync)>,
    skip_gguf_check: bool,
) -> MnResult<String>;
```

内部把 `CloudPlan` 映射为 `RemoteModelDownloadRequest`：
- `remote_path = plan.model_path`
- `candidates = vec![DownloadCandidate { label: "plan", url: plan.download_url? }]`（**过渡期**单 URL；core 底层仍会做测速/择优，但候选集合仅一个）
- `expected_bytes = plan.download_bytes`
- `expected_sha256 = plan.download_sha256`
- `hf_token`
- `kind = if skip_gguf_check { Auxiliary } else { ModelFileKind::from_path(&plan.model_path) }`（主模型默认 Gguf 推断）

#### 3.1.3 URL 候选与测速择优（core 底层）

- 候选 URL 的**集合**由 orchestration 提供（白名单/用户指定/模型模板），core 不决定“下什么/从哪下”的业务语义；但**最终从哪个 URL 下载由 core 底层决定**：core 对候选做测速并择优最佳下载方式（国内镜像/国外源/源站），单个失败自动 fallback 到下一个候选（与本地 `download_model` 的 `'candidates` 循环一致）。
- 复用 `core::download` / `core::source` 已有的候选与测速能力（`huggingface_candidates`、`ranked_candidates`、`pick_fastest`）；remote_model_download 内部在 execute 前对 candidates 做 `pick_fastest` 排序。
- orchestration **不再**对主模型 URL 做 `pick_fastest`（避免与 core 重复）；只负责提供候选集合与调度时机。

#### 3.1.4 格式支持

- `ModelFileKind::from_path` 复用 `core::download::detect_format` 的扩展名识别逻辑（gguf → Gguf；safetensors/onnx/pt/bin/… → Raw；mmproj/imatrix/lora/adapter/分片 → Auxiliary）。
- GGUF 魔数校验仅在 `Gguf` kind 执行；`Raw`/`Auxiliary` 跳过（与现有 `skip_gguf_check` 语义对齐，且更语义化）。

### 3.2 调用方迁移

- `orchestration/src/provision.rs::download_all_node_models`：把 `mangosteen_engine::node::download_model_node_inner(...)` 调用改为 `mangosteen_core::remote_model_download::download_model_node_inner(...)`（或 `RemoteModelDownloader`）。
- `engine/src/node.rs`：删除 `download_model_node` / `download_model_node_inner`；如需过渡期兼容，保留 `pub use mangosteen_core::remote_model_download::*;` shim（与 remote.rs shim 同策略），下阶段再删。
- `engine/src/lib.rs` 模块图：`download_model_node` 行移除。
- `provider/src/orchestrator.rs` doc 注释更新。

### 3.3 依赖与分层

- 新模块只依赖 `mangosteen-base` + `mangosteen-platform`（SSH 底座），符合 core → platform → base。
- `engine` 不再依赖 `platform::remote` 的下载函数（仅 install_engine 仍用 ssh_exec/test -x，可后续再收口）。
- layering.rs：无需新增约束；若 engine shim 保留，C5/C7 守护不受影响。shim 删除后 grep `mangosteen_engine::` 在 orchestration 中应为 0（除 engineOps）。

### 3.4 测试

- 迁移 `engine/src/node.rs` 中 `download_model_node_inner_is_public` 单元测试到 `core::remote_model_download`（验证函数签名公开可调）。
- 新增单测：`ModelFileKind::from_path` 覆盖 gguf/raw/auxiliary；`DownloadCandidate` fallback 顺序；`RemoteModelDownloadRequest` 构建。
- 门禁：`cargo fmt` / `cargo clippy -D warnings` / `cargo test --workspace` / layering 24 守护。

---

## 四、分阶段实施步骤

### 阶段 A — 新增 core 模块（不破坏现有调用）

1. 创建 `crates/core/src/remote_model_download.rs`，实现 `ModelFileKind`、`DownloadCandidate`、`RemoteModelDownloadRequest`、`RemoteModelDownloader` 与兼容函数 `download_model_node` / `download_model_node_inner`（逻辑从 `engine::node` 原样迁入，SSH 调用改 `mangosteen_platform::remote::*`）。
2. `crates/core/src/lib.rs`：`pub mod remote_model_download;` + `pub use remote_model_download::{...};`
3. `crates/core/Cargo.toml`：无新增依赖（base+platform 已有）。
4. 门禁绿。

### 阶段 B — 编排层切换

1. `orchestration/src/provision.rs`：729 行调用改为 `mangosteen_core::remote_model_download::download_model_node_inner(...)`。
2. 门禁绿；确认 `mangosteen_engine::node::download_model_node*` 无其他调用方。

### 阶段 C — engine 收口（可选，建议下一迭代）

1. `engine/src/node.rs` 删除 `download_model_node` / `download_model_node_inner`，改为 `pub use mangosteen_core::remote_model_download::*;` shim（过渡）。
2. `engine/src/lib.rs` 模块图移除 download_model_node 行。
3. `provider/src/orchestrator.rs` doc 注释更新。
4. 下一迭代删除 shim，全量 grep `mangosteen_engine::node::download_model` 应为 0。

### 阶段 D — 增强（URL 候选 + 格式）

1. `RemoteModelDownloadRequest` 支持 `candidates: Vec<DownloadCandidate>` 多 URL fallback（execute 内 `'candidates` 循环）。
2. core 底层在 execute 前对 candidates 做 `pick_fastest` 测速择优，把最快可达镜像排第一；orchestration 只提供候选集合，不再重复测速。
3. `ModelFileKind` 从 `core::download::detect_format` 推断，替代 `skip_gguf_check: bool`（保留 bool 兼容入口）。

---

## 五、风险与回滚

- **风险 1**：`download_model_node_inner` 逻辑含 `.download.ok` / GGUF 魔数 / 大小语义，迁移时必须原样保留，否则完整性校验退化。→ 阶段 A 采用“先原样迁入、再增强”的策略，diff 可对照。
- **风险 2**：进度回调与取消回调跨线程，类型签名必须完全一致（`&(dyn Fn(u64, Option<u64>) + Send + Sync)`），否则 orchestration 编译失败。→ 兼容函数签名与旧完全相同。
- **风险 3**：`CloudPlan` 字段访问（`plan.engine.engine` 等）在 core 中合法（core 定义 plan），无依赖问题。
- **回滚**：每阶段独立 commit；阶段 A/B 失败可 `git revert` 单阶段，engine shim 保证调用方不受影响。

---

## 六、验收标准

1. `cargo fmt --all` 通过。
2. `cargo clippy --workspace --all-targets -- -D warnings` 通过。
3. `cargo test --workspace` 全绿（含 layering 24 守护）。
4. orchestration 不再直接调用 `mangosteen_engine::node::download_model_node*`（阶段 B 后）。
5. 新模块 `core::remote_model_download` 公开 `RemoteModelDownloader` 与兼容函数，支持 GGUF/Raw/Auxiliary 三种 kind 与多 URL 候选。
6. 候选 URL 集合由 orchestration 提供，最终从哪个 URL 下载由 core 底层测速择优决定（阶段 D）。

---

## 七、与既有文档的关系

- 《REFACTOR-RESPONSIBILITY-AND-DEPENDENCY.md》§2.1 已标记 provider/engine 职责归位完成；本次把 engine 中残余的**模型下载**职责继续下沉到 core，是该文档 §2.3（engine 只做引擎生命周期）的自然延伸——engine 仅保留引擎二进制下载（`install_engine`）与启停/探活/诊断。
- 《REFACTOR-CORE-BASE-TARGET-COMPOSITION.md》描述 core/base 组成，本次新增 `remote_model_download` 模块需同步更新其模块地图。
EOF
echo done