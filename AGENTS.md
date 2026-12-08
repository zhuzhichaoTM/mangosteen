# Mangosteen AI 编程约定

本仓库的架构看护军规（红线，非建议）统一在：

`docs/RULES.md`

## 使用要求

每次开发（含 AI 辅助编程）开始前必读 `docs/RULES.md`，并遵守其中 10 条架构看护军规；代码变更后必须自行运行验证门禁：

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

违反军规的实现，无论功能是否“跑通”，一律回滚重写。违规案例及处置详见 `docs/RULES.md` 与 `docs/REFACTOR-RESPONSIBILITY-AND-DEPENDENCY.md`。

关联文档：
- `docs/DESIGN.md` —— 系统设计基线（与代码严格对齐，偏离先改文档、再改代码）
- `docs/COMMANDS.md` —— 编译、测试、构建与部署指令
- `docs/REFACTOR-RESPONSIBILITY-AND-DEPENDENCY.md` —— provider/engine/orchestration 职责越界与重构方案
- `cli/tests/layering.rs` —— 架构约束的可执行断言（C1–C8）

## 分层速记（2026-12-07 core/base 语义归位后）

依赖方向：`base`（纯基础能力，最底层）→ `platform`（OS 适配 + SSH/远端执行底座 `platform::remote`）→ `core`（业务基础逻辑：模型规格/评估/方案/云抽象/配置/台账/下载/量化）→ `engine` ⟂ `provider` → `orchestration` → `gateway` → `cli`。base 禁止依赖任何自家 crate；业务类型不进 base。engine 与 provider 平级互不依赖（C7 守护 provider 源码不得出现 `mangosteen_engine::`）：engine 承载引擎插件 + 节点级引擎生命周期（`engine::node`：configure/download/start/stop/探活/诊断）；provider 只做云实例供给与 SSH 引导（引擎预下载走 `OrchestratorConfig::engine_pre_download` 钩子）；两者的串联在 orchestration（`engine_ops` 编排接缝 + provision/lifecycle 流水线）。