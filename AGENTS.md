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
- `cli/tests/layering.rs` —— 架构约束的可执行断言（C1–C7）