# 架构军规符合性评审报告（2026-12-08 · base/platform 融合后）

> 依据：`docs/RULES.md`（架构看护 **10 条**军规）
> 范围：本轮 `base` 与 `platform` 融合为单层 `platform`、`src/os/` 目录隔离 OS 差异、GGUF/模型解析上移 `core` 后的最新磁盘代码
> 方法：生产代码扫描（剥离测试模块 + 注释/字符串）+ 依赖清单核对 + 29 条 layering 守护 + 三道门禁 + 交叉编译 target 解析

---

## 一、结论摘要

| 军规 | 主题 | 结论 | 关键证据 |
|------|------|------|----------|
| 一 | 网关唯一收口 | ✅ 符合 | CLI 仅依赖 core/platform/gateway；无 engine/provider 引用、无厂商 API |
| 二 | 推理引擎插件化与框架扩展优先 | ✅ 符合 | 编排/网关零引擎家族特化；`EnginePlugin` + 静态注册唯一清单 |
| 三 | 多云驱动抽象，provider ⟂ engine | ✅ 符合 | provider 源码零 `mangosteen_engine::`；`ProviderDriver` 静态注册 |
| 四 | 平台差异收敛到 `platform/os` 目录 | ✅ 符合 | platform **主目录生产代码零 `cfg`**；差异全部在 `src/os/{macos,linux,windows,other,unix}/` |
| 五 | 依赖方向自上而下，platform 唯一底层 | ✅ 符合 | platform 依赖图叶子；`mangosteen-base` 全仓零残留；core 直接依赖 platform |
| 六 | 五层架构完整与职责边界 | ✅ 符合 | GGUF/模型/推理能力归 core；platform 只做 OS 相关能力；模块齐备 |
| 七 | 验证门禁不可跳过 | ✅ 符合 | fmt / clippy / test 全绿，1107 项测试通过 |
| 八 | 错误契约与失败回滚 | ✅ 符合 | 生产代码 `unwrap` 密度低于阈值；统一 `MnError` |
| 九 | 状态机与生命周期原子转换 | ✅ 符合 | `StateStore` 原子落盘（pid + seq + nanos 唯一临时名） |
| 十 | 安全红线与测试约束 | ✅ 符合 | 密钥脱敏、`0600`、curl `--max-redirs 0` 全覆盖 |

**总评**：10 条军规全部符合。本轮融合重构未发现新的架构级违规。

---

## 二、本轮架构变更与军规对齐

### 2.1 base 与 platform 融合为单层 platform（军规五）

- 删除 `crates/base`、workspace member 与 `mangosteen-base` 依赖；上层引用统一改为 `mangosteen_platform::`（332 处）。
- 依赖方向收敛为 `platform → core → engine/provider → orchestration → gateway → cli`；`platform` 不依赖任何自家 crate。
- `c5_base_crate_is_removed` 扫描 workspace、各 crate manifest、全部源码与测试，断言零 `mangosteen-base`/`mangosteen_base` 残留。

### 2.2 OS 差异目录隔离（军规四）

platform 主目录（`src/*.rs`）的生产代码**零 `cfg` 分支**，编译期选择只发生在 `os/mod.rs`：

```text
crates/platform/src/os/
├── mod.rs                  # 唯一选择点，#[cfg(target_os)] 选目录
├── macos/ linux/ windows/  # 各平台差异实现
├── other/                  # 其他平台兜底（不编造探测结果）
└── unix/                   # macOS/Linux 无差异的共享实现
```

已下沉的能力：`docconv`（命令选择）、`fs`（权限位/磁盘空间）、`hardware`（CPU/内存/GPU 采集）、`paths`（路径约定）、`process`（信号/进程探测）、`resmon`（资源采样）、`ssh`（askpass 脚本/设备名）。公共入口只保留平台无关签名，内部转发到 `crate::os::<module>_impl`。

`remote.rs` 原有的 `#[cfg(unix)] PermissionsExt` 已改为调用 `platform::fs::set_permissions_mode`，主目录不再有平台分支。

### 2.3 交叉编译隔离（军规四）

`cargo build --target <triple>` 时只编译目标 OS 目录，其他平台实现不进发布件。发布矩阵覆盖：

- `aarch64-apple-darwin` / `x86_64-apple-darwin`
- `x86_64-unknown-linux-gnu` / `aarch64-unknown-linux-gnu`
- `x86_64-pc-windows-msvc`

`c2_release_matrix_covers_all_os_targets` 守护该矩阵；Windows 依赖 feature（含 `Win32_System_SystemInformation`）经 `cargo tree --target x86_64-pc-windows-msvc` 解析通过。

### 2.4 大模型/推理能力上移 core（军规六）

- `gguf.rs` 从 platform 迁入 core（`core::gguf`），`model.rs`/`models.rs`/`download.rs` 引用改为 `crate::gguf`；`c8_platform_is_the_only_foundation` 断言 `crates/platform/src/gguf.rs` 不存在且 `core` 有 `pub mod gguf;`。
- platform 只保留操作系统相关能力：路径、文件权限、进程与信号、硬件采集、资源监控、SSH 适配、文档转换命令选择。

---

## 三、门禁执行结果

| 门禁 | 命令 | 结果 |
|------|------|------|
| 格式 | `cargo fmt --all -- --check` | ✅ 通过 |
| 静态检查 | `cargo clippy --workspace --all-targets -- -D warnings` | ✅ 通过，零 warning |
| 全量测试 | `cargo test --workspace` | ✅ **1107 passed / 0 failed** |
| 架构守护 | `cargo test -p mangosteen-cli --test layering` | ✅ **29/29** |
| 交付件守护 | `cargo test -p mangosteen-cli --test release_assets` | ✅ 通过 |

---

## 四、残余提示与风险

1. **历史方案文档未同步**：`docs/REFACTOR-*.md`、`docs/SAFETY_TEST_REPORT.md` 等记录的是当时方案（含 base），属于历史决策档案；当前权威文档为 `docs/RULES.md` + `docs/DESIGN.md`，二者已同步为 platform 单一底层。
2. **Windows 交叉编译未在 macOS 本机实编**：本机未安装 `x86_64-pc-windows-msvc` target，已通过依赖解析验证 feature 完整性；实际编译由 CI `release.yml` 矩阵覆盖。
3. **`os/other` 为保守兜底**：新平台接入需新增目录并在 `os/mod.rs` 加 `#[cfg(target_os)]` 选择分支；兜底实现不编造硬件/资源数字。
4. **CLI 终端控制例外**：军规四允许 CLI 保留终端相关平台分支；其余 crate 生产代码零 OS 分支（守护测试已验证）。

---

## 五、后续建议

- 将 Windows/Linux 交叉编译加入本地可选验证脚本（安装 target 后 `cargo check --target <triple> --workspace`），提前暴露 feature 缺口。
- 新增平台时在 `c2_platform_os_differences_are_isolated_in_os_dir` 中补充目录断言，确保守护矩阵与实现同步。
- 后续若再次调整能力归属，优先更新 `RULES.md` 与 `DESIGN.md`，再改代码，避免文档与守护测试脱节。
