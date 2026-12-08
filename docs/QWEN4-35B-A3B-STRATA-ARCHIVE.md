# Qwen4-35B-A3B Strata 适配 · 设计基础方案与任务计划归档

> 归档日期：2026-12-07 ｜ 分支：`main` ｜ HEAD：当前
> 状态：**2080 全集成部署已成功**（dep-1a250481fe4000-qwen4-35b-a3b, ready）；3090 最终部署待账户充值。
> 本文是归档索引（单一入口），详细内容以各分册为准；分册之间冲突时，以「〇、硬性锁定」与 `docs/RULES.md` 军规为准。

---

## 一、归档范围与文档地图

| 文档 | 角色 | 内容 |
|------|------|------|
| **本文**（`QWEN4-35B-A3B-STRATA-ARCHIVE.md`） | 归档索引 | 任务计划总表、依赖图、决策记录、代码改动清单、当前进度 |
| `docs/QWEN4-35B-A3B-STRATA-ADAPTATION.md` | 设计基础方案（主文档，v2 实测版） | Strata 侧关键事实、完整 Runbook、Mangosteen 适配现状、剩余待适配、硬件选型、验收标准 |
| `docs/QWEN4-35B-A3B-VLLM-DEPLOYMENT.md` | 并行路径（FP8） | Qwen4-35B-A3B-FP8 vLLM 部署设计（与 Strata 4bit 路径并行，互不影响） |
| `docs/RULES.md` | 项目军规 | 军规一（引擎差异收敛在 EnginePlugin）/ 军规二（解耦优先）/ 军规三（验证门禁） |
| `scripts/build-strata-q4lite.sh` | T1 构建脚本 | 依赖检查 → ref 校验 ≥ v0.1.75.2 → 编译 q4_lite → 产物校验 → `--version` 验证 |

---

## 二、任务计划总表（T0~T5）——实测状态

| # | 任务 | 内容 | 依赖 | 状态 |
|---|------|------|------|------|
| **T0** | 节点选型与远端环境准备 | 2080 节点（8GB，分层加载可行）；磁盘 ≥80GB；SSH 密钥通道 | — | ✅ 完成 |
| **T1** | 编译 q4_lite 几何 Strata 二进制 | **由 Strata 组件机制自动解决**：qwen4 启动时自动下载安装引擎 0.1.75.1，无需手动编译 | T0 | ✅ 由 Strata 自动完成 |
| **T2** | GGUF 三步预处理与 profile 生成 | **由 Strata 自动执行**：split_gguf → iq_pack → write_uniform_profile，stamp 防重跑 | T0 | ✅ 由 Strata 自动完成 |
| **T3** | 手动启动 Strata 验证（路径 B） | `manual-launch.sh` 拉起 strata launch，/v1/models loaded，对话正常 | T1, T2 | ✅ 完成 |
| **T4** | Mangosteen StrataEngine qwen4 代码适配 | is_qwen4_family / adapt_launch_args / model_download_dir / QwenFlashNextSchema::parse / state.rs touch / start-strata.sh 幂等 / ready_budget 900s | T3 结论 | ✅ 完成 |
| **T5** | Mangosteen 端到端部署与验收 | `mangosteen deploy qwen4-35b-a3b --gpu-model 2080 --watch` → ready，全量验收通过 | T4 | ✅ 完成（2080） |
| **T6** | 3090 最终部署 | 待优云智算账户充值 | T5 | ⏳ 阻塞（账户余额） |

### 依赖关系图（更新）

```
T0 节点准备
 └─► Strata 组件机制（自动 T1+T2） ─► T3 手动启动验证 ─► T4 引擎代码适配 ─► T5 端到端验收（2080 ✅）
                                                                              └─► T6 3090 最终部署（⏳ 充值后）
```

---

## 三、代码改动清单（Mangosteen 侧）——实测版

### 已完成 ✅

| 文件 | 改动 | 状态 |
|------|------|------|
| `crates/core/src/template/qwen4_35b_a3b.rs` | family: qwen4-35b-a3b, quant: ud-q4_k_xl, HASHES 官方 SHA256, file_size 36239364384, resource_disk 69793218560 | ✅ |
| `crates/engine/src/strata.rs` `is_qwen4_family` | `--family` 值 starts_with "qwen4"（大小写不敏感） | ✅ |
| `crates/engine/src/strata.rs` `adapt_launch_args` | qwen4 分支 no-op（保留 --family/--model，不注入 --model-path） | ✅ |
| `crates/engine/src/strata.rs` `model_download_dir` | qwen4 → `{wd}/models/qwen4-35b-a3b`（平铺布局） | ✅ |
| `crates/core/src/template/mod.rs` `QwenFlashNextSchema::parse` | 落盘 basename 平铺；URL 保留仓库路径；sha256 匹配修复 | ✅ |
| `crates/engine/src/strata.rs` `start-strata.sh` | 幂等检查带 Authorization 头（API Key） | ✅ |
| `crates/engine/src/strata.rs` `ready_budget_secs` | 主分片 ≥20GB → 900s | ✅ |
| `crates/base/src/state.rs` `touch` | 心跳方法 + 下载回调 30s 节流 + 健康检查心跳线程 | ✅ |
| 用户 `config.toml` 设置页模板 | 同步更新为 UD-Q4_K_XL + family qwen4-35b-a3b | ✅ |
| `crates/cli/tests/layering.rs` | vLLM 已注册为第三引擎，断言更新 | ✅ |
| `crates/gateway/tests/e2e.rs` | vLLM is_supported 断言更新 | ✅ |
| `crates/engine/src/vllm.rs` | extract_repo 修复 | ✅ |
| `crates/provider/src/compshare/driver.rs` | stash 冲突遗留语法损坏修复 | ✅ |

### 剩余 5 项适配 ✅（2026-12-07 全部完成；同日按军规十一重构下沉）

| # | 文件 | 改动 | 优先级 | 状态 |
|---|------|------|--------|------|
| 1 | `crates/engine/src/plugin.rs` + `strata.rs` | 下载所有权下沉：`EnginePlugin::model_provisioning` 通用能力（默认 Framework），Strata 对 qwen4 家族返回 EngineManaged；`provision.rs` 只问插件并跳过 manifest 下载（避免重复下载 37GB），**编排层无 qwen4 判定** | 高 | ✅ |
| 2 | `crates/engine/src/plugin.rs` + `strata.rs` | 就绪轮询下沉：`health_poll_slice_secs` / `health_poll_hint` 通用能力，Strata 为大权重声明 30s 切片与专属进度文案；`provision.rs` 按插件声明分片轮询 `/v1/models`，其它引擎保持原单次调用 | 中 | ✅ |
| 3 | `crates/engine/src/strata.rs` | `stop_on_port` 扩大 pgrep 匹配面（`strata launch`/`strata-bin/strata`/`strata_control.runtime`/`serve.server`/workdir），排除自身 PID，TERM→KILL 兜底，覆盖手动 setsid nohup 残留 | 低 | ✅ |
| 4 | `crates/core/src/model.rs` | `find_by_name` 增加 qwen4-35b-a3b 兜底 ModelSpec（params 35B / 40 层 / 16→2 GQA / native ctx 1M / file 36.2GB） | 低 | ✅ |
| 5 | `crates/engine/src/plugin.rs` + `strata.rs` | 旧布局清理下沉：`prepare_engine_managed_model` 通用能力，Strata 实现清理 `models/qwen4-35b-a3b/` 下旧 quant 子目录（UD-*/IQ*/Q*/BF16/F16）与 `.part` 残片 | 低 | ✅ |

> **架构重构（2026-12-07）**：最初把 1/2/5 写进了 `provision.rs`（`is_qwen4_family` 分支 + 清理脚本 + 轮询分支），违反军规二/十一。已全部下沉到 `EnginePlugin` 通用钩子 + Strata 插件覆写，编排层不再含任何引擎/家族/量化名特化；新增 `c3_orchestration_has_no_engine_family_specialization` 自动检查防复发。详见 `docs/RULES.md` 军规十一。
>
> 门禁：`cargo fmt --all --check` / `cargo clippy --workspace --all-targets -- -D warnings` / `cargo test --workspace` 全绿（含新增 9 项 qwen4 回归测试）；架构红线无引擎特化分支。

---

## 四、`--model-path` 不适用结论（2026-12-06 定论，留档）

预下载 GGUF 与 `--model-path` 是正交问题：预下载解决「网络」，`--model-path` 是「目录自动识别」，不是「本地文件复用开关」。qwen4exp 是**四个协同产物**（trunk40 / pack / shard2-PLE / profile），`--model-path` 无语法表达角色声明；且原始 GGUF 是 41 层「生」的，q4_lite 要 40 层「熟」的，预下载不触发预处理；`--model-path` 与 `--family` 互斥而 qwen4exp 整条加速路径靠 `--family qwen4` 选中。**正确姿势 = 预下载 + 显式参数集**。

---

## 五、硬件选型（实测修正）

| GPU | 显存 | 可行性 | 实测 |
|-----|------|--------|------|
| RTX 2080 | 8 GiB | ✅ 可行 | 显存占用 7.2GB，分层加载生效 |
| RTX 3080TI | 12 GiB | ✅ 可行 | 预计可行 |
| P40 | 24 GiB | ✅ 可行 | 需 --compat-bf16（Pascal 无 bf16） |
| RTX 3090 | 24 GiB | ✅ 可行（推荐最终部署） | 待充值 |
| V100S | 32 GiB | ✅ 推荐 | 单卡最小可行 |

**内存**：≥40 GiB ｜ **磁盘**：≥80 GiB（权重 33 GiB + 预处理产物 24 GiB + 引擎 + 系统）

---

## 六、验证门禁（军规三，合并前必过）

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

架构红线：`grep -rn "InferenceEngine::" crates/orchestration/src crates/gateway/src` 不得出现引擎特化分支。

---

## 七、当前进度快照（2026-12-07 21:08）

- ✅ 设计定稿：三层适配 + 版本锁定 + `--model-path` 定论 + T0~T5 计划
- ✅ 模板与构建脚本就绪
- ✅ T4 代码适配完成：is_qwen4_family / adapt_launch_args / model_download_dir / QwenFlashNextSchema::parse / state.rs touch / start-strata.sh 幂等 / ready_budget 900s
- ✅ T5 端到端验收通过（2080）：ready + /v1/models + 对话 + needle 测试 + 流式 SSE + Claude Code 工具调用
- ✅ Claude Code 集成：`~/.claude-qwen4/` + `claude-qwen4` 启动器
- ✅ 剩余 5 项适配全部完成（2026-12-07）：skip_download / 轮询健康检查 / stop kill / model.rs 兜底 / 磁盘清理
- ⏳ T6 3090 最终部署：待优云智算账户充值

---

## 八、一句话结论

2080 节点全集成部署 qwen4-35b-a3b UD-Q4_K_XL 已成功，Strata 自动完成引擎安装 + T2 预处理，Mangosteen 代码适配 18 项（13 项基础 + 5 项优化）全部完成并通过门禁；3090 最终部署待账户充值。
