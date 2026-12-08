# 架构军规符合性评审报告（2026-12-08 · base/platform 融合 + OS 差异回归功能文件）

> 依据：`docs/RULES.md`（架构看护 **10 条**军规）
> 范围：本轮 `base` 与 `platform` 融合为单层 `platform`、OS 差异从 `src/os/` 目录**回退为功能文件内 `#[cfg]` 分支**、GGUF/模型解析上移 `core` 后的最新磁盘代码
> 方法：生产代码扫描（剥离测试模块 + 注释/字符串）+ 依赖清单核对 + 29 条 layering 守护 + 三道门禁 + 交叉编译 target 解析

---

## 一、结论摘要

| 军规 | 主题 | 结论 | 关键证据 |
|------|------|------|----------|
| 一 | 网关唯一收口 | ✅ 符合 | CLI 仅依赖 core/platform/gateway；无 engine/provider 引用、无厂商 API |
| 二 | 推理引擎插件化与框架扩展优先 | ✅ 符合 | 编排/网关零引擎家族特化；`EnginePlugin` + 静态注册唯一清单 |
| 三 | 多云驱动抽象，provider ⟂ engine | ✅ 符合 | provider 源码零 `mangosteen_engine::`；`ProviderDriver` 静态注册 |
| 四 | 平台差异内联在 platform 功能文件内 | ✅ 符合 | `src/os/` 目录不存在；7 个功能文件内以 `#[cfg]` 分支适配各 OS |
| 五 | 依赖方向自上而下，platform 唯一底层 | ✅ 符合 | platform 依赖图叶子；`mangosteen-base` 全仓零残留；core 直接依赖 platform |
| 六 | 五层架构完整与职责边界 | ✅ 符合 | GGUF/模型/推理能力归 core；platform 只做 OS 相关能力；模块齐备 |
| 七 | 验证门禁不可跳过 | ✅ 符合 | fmt / clippy / test 全绿，1107 项测试通过 |
| 八 | 错误契约与失败回滚 | ✅ 符合 | 生产代码 `unwrap` 密度低于阈值；统一 `MnError` |
| 九 | 状态机与生命周期原子转换 | ✅ 符合 | `StateStore` 原子落盘（pid + seq + nanos 唯一临时名） |
| 十 | 安全红线与测试约束 | ✅ 符合 | 密钥脱敏、`0600`、curl `--max-redirs 0` 全覆盖 |

**总评**：10 条军规全部符合。本轮"OS 差异回归功能文件"重构未发现新的架构级违规。

---

## 二、本轮架构变更与军规对齐

### 2.1 base 与 platform 融合为单层 platform（军规五）

- 删除 `crates/base`、workspace member 与 `mangosteen-base` 依赖；上层引用统一改为 `mangosteen_platform::`（332 处）。
- 依赖方向收敛为 `platform → core → engine/provider → orchestration → gateway → cli`；`platform` 不依赖任何自家 crate。
- `c5_base_crate_is_removed` 扫描 workspace、各 crate manifest、全部源码与测试，断言零 `mangosteen-base`/`mangosteen_base` 残留。

### 2.2 OS 差异回归功能文件内 cfg 分支（军规四）

**决策回退**：曾按操作系统拆成 `src/os/{macos,linux,windows,other,unix}/` 目录，但导致功能散落、看不到全貌。本轮取消目录分类，**恢复为「一个功能一份文件，文件内用 `#[cfg]` 分支适配各 OS」** 的 platform 原始形式。

```text
crates/platform/src/
├── docconv.rs     # 函数内 #[cfg(target_os)] 选 textutil / pdftotext / Word COM
├── fs.rs          # 函数内 #[cfg(unix)] / #[cfg(windows)] 选权限位 / 磁盘空间
├── hardware.rs    # 函数级 #[cfg(target_os)] 选 CPU/内存/GPU 采集实现
├── paths.rs       # 函数内 #[cfg] 选各平台路径约定
├── process.rs     # 函数级 #[cfg] 选信号/进程查找/端口探测实现
├── resmon.rs      # 函数级 #[cfg] 选各平台资源采样 syscall
└── ssh.rs         # 函数内 #[cfg] 选设备名 / askpass 脚本
```

- `crates/platform/src/os/` 目录**已删除**，`c2_platform_os_differences_are_in_feature_files` 断言其不存在。
- 全部代码来自拆分前的原始单文件（`e0773fc`），仅做机械路径替换 `mangosteen_base::` → `crate::`（base 已融合），**逻辑零重写**：platform 163 项单测数量与行为与拆分前完全一致。
- `remote.rs` 的权限设置统一走 `platform::fs::set_permissions_mode`。

### 2.3 交叉编译隔离（军规四）

`cargo build --target <triple>` 时 `#[cfg]` 只展开当前 target 分支，其他平台代码不进发布件。发布矩阵覆盖：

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

1. **历史方案文档未同步**：`docs/REFACTOR-*.md`、`docs/SAFETY_TEST_REPORT.md` 等记录的是当时方案（含 base），属于历史决策档案；当前权威文档为 `docs/RULES.md` + `docs/DESIGN.md`，二者已同步为 platform 单一底层 + OS 差异功能文件内 cfg 分支。
2. **Windows 交叉编译未在 macOS 本机实编**：本机未安装 `x86_64-pc-windows-msvc` target，已通过依赖解析验证 feature 完整性；实际编译由 CI `release.yml` 矩阵覆盖。
3. **新平台接入**：需在相关功能文件内补齐对应 `#[cfg(target_os)]` 分支及兜底实现（不编造硬件/资源数字），并更新发布矩阵。
4. **CLI 终端控制例外**：军规四允许 CLI 保留终端相关平台分支；其余 crate 生产代码零 OS 分支（守护测试已验证）。

---

## 五、后续建议

- 将 Windows/Linux 交叉编译加入本地可选验证脚本（安装 target 后 `cargo check --target <triple> --workspace`），提前暴露 feature 缺口。
- 新增平台时在 `c2_platform_os_differences_are_in_feature_files` 中补充功能文件的 cfg 分支断言，确保守护矩阵与实现同步。
- 后续若再次调整能力归属，优先更新 `RULES.md` 与 `DESIGN.md`，再改代码，避免文档与守护测试脱节。
