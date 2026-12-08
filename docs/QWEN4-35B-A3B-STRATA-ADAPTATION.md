# Qwen4-35B-A3B 在 Strata 上的完整适配方案（实测版）

> 基于 Strata 0.1.75.2（2026-12-07 实测）与 mangosteen 0.2.0。
> 目标：让 `qwen4-35b-a3b`（4bit UD-Q4_K_XL）在 Strata 引擎上正确识别、下载、预处理并运行。
> 硬性约束：不影响已有模型（qwen35moe / flash-next / qwen3.8-flash-next）行为。

---

## 〇、实测结论先行

1. **Strata 0.1.75.2 已原生支持 qwen4-35b-a3b**：`strata launch --family qwen4-35b-a3b --model ud-q4_k_xl` 一条命令完成「下载 → T2 预处理 → 启动」，**无需手动编译 q4_lite 几何**（Strata 组件机制自动拉取 qwen4 专用引擎 0.1.75.1）。
2. **2080（8GB）可行**：分层加载生效，实际显存占用 ~7.2GB，与文档原"2080 不可行"的结论相反。
3. **Mangosteen 的真实 bug 是 4 个**：设置页模板覆盖内置模板（旧 UD-Q4_K_M）、下载落盘带量化子目录、start-strata.sh 幂等检查缺 API Key、健康检查预算 180s 不够（实际 ~7 分钟）。
4. **Strata 管理下载 + 预处理**：所有权已定——qwen4 完全委托 strata launch 自管下载 + T2 预处理，mangosteen 跳过预下载（见 §3.2 / §四，均已实现）。

---

## 一、Strata 侧关键事实（已验证）

### 1.1 family / quant 标识（大小写不敏感）

| 项 | 正确值 | 错误值（旧） |
|----|--------|-------------|
| `--family` | `qwen4-35b-a3b` | `qwen4` |
| `--model` | `ud-q4_k_xl` | `ud-q4_k_m`（strata 0.2.28 不认识） |

strata 0.1.75.2 的 `GGUF_BUILDS` 只有 `UD-Q4_K_XL/UD-IQ4_XS/UD-IQ3_XXS/UD-Q5_K_XL/UD-Q6_K_XL/UD-Q8_K_XL`，**无 `UD-Q4_K_M`**。用错档位会导致 strata 回退默认模型 `coder-IQ1_M`（之前事故根因）。

### 1.2 GGUF 文件布局（平铺，无 quant 子目录）

```
{data_dir}/models/qwen4-35b-a3b/
├── Qwen4-35B-A3B-UD-Q4_K_XL-00001-of-00002.gguf   (24.7GB, 主分片)
├── Qwen4-35B-A3B-UD-Q4_K_XL-00002-of-00002.gguf   (11.5GB, PLE/n-gram)
├── mmproj-F16.gguf / mmproj-BF16.gguf              (视觉编码器)
├── trunk40.gguf                                     (24.1GB, T2 预处理产物)
└── expert-profile-40x256.bin                        (STRP v1, 40×256)
```

其他家族保持 `{data_dir}/models/{family}/{quant}/` 布局。strata 从 qwen4 目录直接识别 shard + mmproj。

### 1.3 T2 预处理链（strata 自动执行）

```
qwen4_split_gguf.py --gguf shard1 --out trunk40.gguf   # 41→40 层+拆分合并张量
iq_pack.py --gguf trunk40 --out pack --compat-bf16     # bf16 兼容（P40 必须）
write_uniform_profile (qwen4_family.py:893)            # STRP v1, 40×256, 81944B
shard2 原样作 --ple-gguf
```

- 必须用 strata 自带 python：`/home/deploy/mangosteen/strata-data/terminal/current/python/bin/python3.12`（系统 python3 无 numpy）
- stamp 机制防重跑（`*.done` 标记）
- 预处理产物 ~24GB，磁盘需 ≥80GB

### 1.4 Strata 启动参数（auto-generated）

```
strata launch --family qwen4-35b-a3b --model ud-q4_k_xl
# Strata 自动追加：--expert-cache auto --prefill 4096 --vram-reserve-mib 512 --spec 2
```

Strata args（`GGUF_RUN_ARGS`）：`["--expert-cache","auto","--prefill","4096","--vram-reserve-mib","512"]`，`GGUF_PLAIN_SPEC = ["--spec","2"]`。

### 1.5 Strata 引擎自动安装

qwen4 启动时 strata 自动下载安装 qwen4 专用引擎 0.1.75.1（组件机制），**无需手动编译**（T1 由 Strata 解决）。引擎路径：`~/.local/share/strata/components/engine/0.1.75.1-linux-x86_64-cuda-...`。

---

## 二、完整部署 Runbook（实测成功，2080 节点）

### 前置条件

- 2080 节点（compshare/uhost-1ylbgps464y6, 117.50.198.137:23），deploy 用户，SSH 密钥 `~/.ssh/mangosteen_ed25519`
- 磁盘 ≥80GB（清理旧模型释放空间）
- Strata 0.1.75.2 已安装（`strata-bin/strata`）

### 步骤

```bash
# 1. 清理旧模型（UD-Q4_K_M 旧档位，strata 不认）
ssh deploy@... 'rm -rf /home/deploy/mangosteen/models/qwen4-35b-a3b/UD-Q4_K_XL; rm -f .../*.part'

# 2. 部署（mangosteen 自动：实例复用 → strata launch → 下载 37GB → 预处理 → 启动 → 健康检查）
mangosteen deploy qwen4-35b-a3b --gpu-model 2080 --watch
# 预计 30-60 分钟（下载 ~10min + 预处理 ~10min + 加载 ~7min）

# 3. 验证
mangosteen status                          # ready + active
curl -H "Authorization: Bearer $KEY" http://127.0.0.1:11516/v1/models   # qwen4-35b-a3b 出现
curl .../v1/chat/completions               # 正常返回
```

### 实测数据

- 部署 ID：`dep-1a250481fe4000-qwen4-35b-a3b`
- GPU 显存：7.2GB / 8GB（分层加载生效）
- 上下文：64K（模板配置）
- 加载时间：~7 分钟（首次），~4 分钟（有缓存）
- 预处理：trunk40.gguf 24.1GB + expert-profile-40x256.bin

### 验收（全部通过）

| 项 | 结果 |
|----|------|
| `/v1/models` | qwen4-35b-a3b-ud-q4_k_xl loaded 64K ctx |
| 对话 | 正常推理（思考链 + 中文） |
| Needle 测试 | 4716 token 上下文准确提取"玄武七号" |
| 流式 SSE | 81 chunks，[DONE] 结束 |
| Claude Code 工具调用 | Bash 工具正常 |

---

## 三、Mangosteen 代码适配现状

### 3.1 已完成 ✅

| 文件 | 改动 | 状态 |
|------|------|------|
| `crates/core/src/template/qwen4_35b_a3b.rs` | family: qwen4-35b-a3b, quant: ud-q4_k_xl, HASHES 更新为官方 SHA256, file_size 36239364384, resource_disk 69793218560 | ✅ |
| `crates/engine/src/strata.rs` `is_qwen4_family` | `--family` 值 starts_with "qwen4"（大小写不敏感），兼容 qwen4 和 qwen4-35b-a3b | ✅ |
| `crates/engine/src/strata.rs` `adapt_launch_args` | qwen4 分支改为 no-op（保留 --family/--model，不注入 --model-path） | ✅ |
| `crates/engine/src/strata.rs` `model_download_dir` | qwen4 → `{wd}/models/qwen4-35b-a3b`（平铺布局） | ✅ |
| `crates/core/src/template/mod.rs` `QwenFlashNextSchema::parse` | 落盘文件名取 basename（平铺），URL 保留仓库相对路径；sha256 匹配修复 | ✅ |
| `crates/engine/src/strata.rs` `start-strata.sh` | 幂等检查带 Authorization 头（API Key），避免 401 误判未运行 | ✅ |
| `crates/engine/src/strata.rs` `ready_budget_secs` | 主分片 ≥20GB → 900s（qwen4 首启校验 37GB + 加载 ~7min） | ✅ |
| 用户 `config.toml` 设置页模板 | 同步更新为 UD-Q4_K_XL + family qwen4-35b-a3b | ✅ |
| `crates/base/src/state.rs` `touch` | 心跳方法，下载回调 30s 节流 touch，健康检查阻塞段心跳线程 | ✅ |
| Claude Code 集成 | `~/.claude-qwen4/` 隔离配置 + `claude-qwen4` 启动器，网关 Anthropic 协议 | ✅ |

### 3.2 剩余环节 ✅（2026-12-07 全部完成）

#### A. 下载所有权决策 ✅（采用 A1）

**决策**：qwen4 家族完全委托 strata launch 自管下载 + `.done` stamp + T2 预处理。所有权由引擎插件通过 `EnginePlugin::model_provisioning` 声明（qwen4 → `EngineManaged`，其它家族 → `Framework`），`provision.rs` 只问插件并跳过 manifest 下载（仅做实例准备 + 调用 launch + 健康检查），**编排层不含任何 qwen4 判定**。彻底消除 37GB 双下载 + 磁盘爆满风险。

#### B. GGUF 预处理就绪探测 ✅

**实现**：`ready_budget_secs` 对主分片 ≥20GB 给 1800s；Strata 插件通过 `health_poll_slice_secs` / `health_poll_hint` 声明 30s 切片与专属进度文案，框架按插件声明分片轮询 `/v1/models` 并向阶段报进度，累计达预算才判失败——覆盖 strata 全量校验 + T2 预处理 + 分层加载全过程，且不再静默估算。切片=0 的其它引擎保持原单次调用。进度文案由插件提供，框架不拼装引擎专属描述。

#### C. 部署注册与网关转发 ✅

**结论**：必须通过 `mangosteen deploy` 注册（即使 strata 已运行，幂等跳过启动）。deploy 写入台账 + 网关快照，11516 正确转发 qwen4。

#### D. Strata API Key 一致性 ✅

**实现**：`start-strata.sh` 幂等检查带 `Authorization: Bearer $API_KEY` 头，开 key 后不再因 401 误判未运行而重启重载；密钥走 `--api-key-env STRATA_API_KEY` 环境变量，不进 argv/日志。

#### E. 实例生命周期 ✅

**实现**：`stop_on_port` 扩大 pgrep 匹配面（`strata launch` / `strata-bin/strata` / `strata_control.runtime` / `serve.server` / workdir），排除 SSH 命令自身 PID，TERM→KILL 兜底，覆盖手动 `setsid nohup` 残留。

#### F. model.rs find_by_name 兜底 ✅

`find_by_name` 增加 qwen4-35b-a3b 兜底 ModelSpec（35B / 40 层 / 16→2 GQA / native ctx 1M / file 36.2GB），与内置模板一致，模板未加载时资源评估不失真。

#### G. 磁盘清理自动化 ✅

清理策略下沉到 Strata 插件 `prepare_engine_managed_model`（框架仅在该引擎声明 `EngineManaged` 时调用一次）：清理 `models/qwen4-35b-a3b/` 下旧 quant 子目录（UD-*/IQ*/Q*/BF16/F16）与 `.part` 残片，避免残留占用几十 GB 磁盘或被 strata 误识别；清理失败不阻断部署。

---

## 四、代码改动清单（全部完成 ✅）

| # | 文件 | 改动 | 优先级 | 状态 |
|---|------|------|--------|------|
| 1 | `crates/engine/src/plugin.rs` + `strata.rs` | `model_provisioning` 通用能力 + Strata qwen4 覆写；`provision.rs` 只问插件（委托 strata） | 高 | ✅ |
| 2 | `crates/engine/src/plugin.rs` + `strata.rs` | `health_poll_slice_secs` / `health_poll_hint` + Strata 覆写；框架按声明分片轮询 /v1/models | 中 | ✅ |
| 3 | `crates/engine/src/strata.rs` | stop 时 kill 所有 strata 进程（含手动 launch） | 低 | ✅ |
| 4 | `crates/core/src/model.rs` | find_by_name 兜底 ModelSpec | 低 | ✅ |
| 5 | `crates/engine/src/plugin.rs` + `strata.rs` | `prepare_engine_managed_model` + Strata 清理旧 quant 子目录 | 低 | ✅ |

> **架构归位（2026-12-07）**：初版把 1/2/5 直接写进 `provision.rs`，违反军规二/十一。现全部下沉到 `EnginePlugin` 通用钩子 + Strata 插件覆写，编排层零引擎特化；新增 `c3_orchestration_has_no_engine_family_specialization` 自动检查防复发。
>
> 门禁：`cargo fmt --all --check` / `cargo clippy --workspace --all-targets -- -D warnings` / `cargo test --workspace` 全绿（新增 9 项 qwen4 回归测试）。

---

## 五、硬件选型（实测修正）

| GPU | 显存 | 可行性 | 实测 |
|-----|------|--------|------|
| RTX 2080 | 8 GiB | ✅ 可行 | 显存占用 7.2GB，分层加载生效 |
| RTX 3080TI | 12 GiB | ✅ 可行 | 预计可行（未实测） |
| P40 | 24 GiB | ✅ 可行 | 需 --compat-bf16（Pascal 无 bf16） |
| RTX 3090 | 24 GiB | ✅ 可行 | 推荐最终部署 |
| V100S | 32 GiB | ✅ 推荐 | 单卡最小可行（官方测试 3×V100） |

**内存**：≥40 GiB（2080 节点 40 GiB 够）
**磁盘**：≥80 GiB（权重 33 GiB + 预处理产物 24 GiB + 引擎 + 系统）

---

## 六、Claude Code 集成

- 网关 11516 支持 Anthropic 协议（`/v1/messages`），qwen4-35b-a3b 已注册
- 隔离配置：`~/.claude-qwen4/settings.json` + `claude-qwen4` 启动器
- 上下文窗口：65536（`modelSettings.autoCompactWindow`）
- 工具调用：Bash 等工具正常工作

---

## 七、验收标准（全部通过 ✅）

1. ✅ `strata launch --family qwen4-35b-a3b --model ud-q4_k_xl` 成功
2. ✅ `/v1/models` 返回 qwen4-35b-a3b-ud-q4_k_xl loaded 64K ctx
3. ✅ `/v1/chat/completions` 正常返回（非乱码）
4. ✅ 4716 token 上下文 needle 测试召回"玄武七号"
5. ✅ 流式 SSE 81 chunks + [DONE]
6. ✅ Claude Code 工具调用正常
7. ⏳ 3090 最终部署（账户余额不足，待充值）

---

## 八、风险与限制（更新）

| 风险 | 说明 | 状态 |
|------|------|------|
| 重复下载 | mangosteen + strata 各下 37GB | ✅ 已解决（插件声明 EngineManaged，委托 strata；编排层零特化） |
| 健康检查超时 | 900s 估算，预处理可能更长 | ✅ 已解决（插件声明 1800s 预算 + 30s 分片轮询 /v1/models） |
| 磁盘不足 | 预处理产物 + 权重需 ~80 GiB | ✅ 已清理（76G→40G 可用） |
| MTP 不支持 | qwen4 的 hc_* 布局，runtime 是 fc_* | ℹ️ --spec 2 走 lookup drafting |
| P40 无 bf16 | Pascal 架构 | ℹ️ --compat-bf16 必须加 |
