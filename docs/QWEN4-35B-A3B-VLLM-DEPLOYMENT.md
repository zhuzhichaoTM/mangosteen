# Qwen4-35B-A3B-FP8 vLLM 部署设计文档

> 状态：2080 节点集成验证完成（下载/引擎/启动链路全通，终点=显存不足正确识别）| 待换大显存节点做 FP8 实测 | 关联军规：`docs/RULES.md` | 前序方案：`docs/QWEN4-35B-A3B-STRATA-ADAPTATION.md`（strata 4bit GGUF，保留不变）
>
> 落地纪要：`VllmEngine`（`crates/engine/src/vllm.rs`）+ `Qwen4VllmSchema`/FP8 模板 +
> 三引擎注册接线 + 编排层 `download_model` 多态分发（含插件下载阶段台账心跳）+
> 镜像 ID 四层贯通（`CloudPlan.requested_image_id` → `ProviderDriver::create_with_image` →
> compshare 驱动覆写）。另补 `StateStore::touch`（长操作心跳，下载/健康检查阶段共用）。

---

## 一、背景与目标

| 项目 | 内容 |
|---|---|
| 模型 | `Qwen/Qwen4-35B-A3B-FP8`（多模态 MoE，35B 主参 / 约 3B 激活） |
| 引擎 | vLLM ≥ 0.31.0（2026-12 PyPI 实测最新 0.31.0；0.32+ 要求 Python≥3.11，`0.35.0` 版本号不存在——最初设计写 0.35.0，2080 节点 pip 秒败后修正） |
| 硬件 | 48GB GPU（单卡） |
| 上下文 | 64K（65536） |
| 镜像 | 优云智算 Ubuntu 22.04 · CUDA 13.2 · vLLM 0.25.1 · Python 3.12（ID：`compshareImage-1t4y5aeosple`） |
| 权重来源 | 国内镜像 `hf-mirror.com`（HF 官方为备选） |
| 量化 | FP8（checkpoint 约 60.2GB，非 4bit） |

**核心架构约束（军规一/二）**：引擎差异全部收敛在 `EnginePlugin` 实现内，编排主链路（`provision.rs`）零引擎分支。新增引擎 = 新增一个 `impl EnginePlugin` + 注册表加一行。

---

## 二、模型与硬件分析

### 2.1 模型结构要点

- **MoE 架构**：40 层，35B 主参数 / 约 3B 激活，vLLM 需 `--trust-remote-code`。
- **N-gram PLE 嵌入表**：20.5GB，vLLM 放锁页主机内存（不占显存），需 ≥ 32GB 主机内存余量。
- **MTP 模块**：2B，投机解码用。
- **原生上下文**：1M，本次限 64K。
- **FP8 checkpoint**：约 60.2GB，磁盘预留 ≥ 120GB。

### 2.2 48GB 显存预算

| 项 | 预算 |
|---|---|
| 权重（FP8） | ~60GB → 超单卡，依赖 vLLM 自动分片/量化加载策略，util 0.92 下可用 ~44GB |
| KV Cache（64K） | vLLM 按剩余显存自动分配 |
| 激活/临时 | ~2-3GB |
| 回退策略 | OOM 时 `--max-num-seqs 16→8`、`--gpu-memory-utilization 0.92→0.90` |

### 2.3 吞吐调优参数（写入模板 extra_args）

```
--max-model-len 65536
--max-num-seqs 16
--max-num-batched-tokens 8192
--enable-chunked-prefill
--enable-prefix-caching
--gpu-memory-utilization 0.92
--trust-remote-code
--enable-auto-tool-choice
--tool-call-parser qwen4
--reasoning-parser qwen4
```

> 注意：**不传 `--quantization`**（FP8 checkpoint 自带量化元数据，vLLM 自动识别）。

---

## 三、总体架构

```
CLI (mangosteen deploy)
   │
   ▼
orchestration::provision  ──► EngineRegistry::plugin_for(engine)  ──► Box<dyn EnginePlugin>
   │  （主链路无引擎分支）                 │
   │                                      ├─ LlamaCppEngine
   │                                      ├─ StrataEngine
   │                                      └─ VllmEngine   ◄── 新增（crates/engine/src/vllm.rs）
   │
   ├─ download_all_node_models ──► plugin.download_model(...)   （多态分发，Some 短路）
   ├─ cloud_launch_config     ──► plugin.launch_config(...)
   ├─ TLS/健康检查             ──► plugin.tls_enabled / health_url / probe_ready
   └─ start_diagnostics       ──► plugin.start_diagnostics(...)
```

### 3.1 新增/修改文件清单

| 文件 | 操作 | 说明 |
|---|---|---|
| `crates/engine/src/vllm.rs` | **新建** | `VllmEngine` 插件全部实现（含 `download_model` 整仓库预取） |
| `crates/engine/src/lib.rs` | 修改 | `pub mod vllm` + re-export + `builtin_plugin` Vllm 分支 |
| `crates/engine/src/plugin.rs` | 修改 | `with_builtin` 三参 + `plugin_for` 注册 + 测试更新（3 插件） |
| `crates/core/src/config.rs` | 修改 | `is_supported` 加 `Self::Vllm` |
| `crates/core/src/template/qwen4_35b_a3b_fp8.rs` | 已建 | FP8 模板 |
| `crates/core/src/template/mod.rs` | 已建 | `Qwen4VllmSchema` + 分发 |
| `crates/orchestration/src/provision.rs` | 已回滚 | vLLM 分支已删除，仅保留插件多态分发入口（待加） |
| 镜像 ID 相关 7 处 | 修改 | assess/deploy/plan/scheduler/cloud/compshare driver/orchestrator |
| `docs/RULES.md` | 已建 | 项目军规 |

---

## 四、模板设计（已完成）

`crates/core/src/template/qwen4_35b_a3b_fp8.rs`：

```rust
model_id: "qwen4-35b-a3b-fp8"
engine: "vllm"
framework: "vllm"
source: "https://hf-mirror.com"          // 国内镜像
repository: "Qwen/Qwen4-35B-A3B-FP8"
image_id: "compshareImage-1t4y5aeosple"  // 优云智算 vLLM 镜像
context: 65536
quantization: "fp8"
max_num_seqs: 16
max_num_batched_tokens: 8192
enable_prefix_caching: on
enable_chunked_prefill: on
gpu_memory_utilization: 0.92
file_size_bytes: 64_600_000_000
resource_vram_bytes: 51_539_607_552      // 48GB
resource_memory_bytes: 34_359_738_368    // 32GB（N-gram 锁页内存）
resource_disk_bytes: 128_849_018_880     // 120GB
HASHES: &[]                              // 整仓库下载，无单文件白名单
```

`Qwen4VllmSchema`（template/mod.rs）生成：
- `download_url = "{source}/{repository}"`（即 `https://hf-mirror.com/Qwen/Qwen4-35B-A3B-FP8`）
- `extra_args` = §2.3 全部吞吐 flags
- `model_file` = 仓库名（整仓库目录）
- `aux_files` = 空

---

## 五、VllmEngine 插件设计（待实现）

`crates/engine/src/vllm.rs`，以 `StrataEngine` 为结构模板。

### 5.1 能力表（config.rs 已定义）

| 能力 | 值 |
|---|---|
| health_path | `/health` |
| default_port | 8000 |
| supports_tls | true |
| api_key_mode | File |
| model_path_flags | `["--model"]` |
| pid_name | `vllm` |
| supports_model_path | true |

### 5.2 方法实现要点

| 方法 | 实现 |
|---|---|
| `launch_config` | `vllm serve <model> --host 0.0.0.0 --port <p>` + extra_args + 固定尾参（trust-remote-code 等已在 extra_args，此处不重复） |
| `download_engine` | `vllm --version` 检测；< 0.31.0 或缺失 → 清华镜像 `pip install -U "vllm>=0.31.0"`（pip 按 Python 版本自动解析可装的最高版）（-i https://pypi.tuna.tsinghua.edu.cn/simple） |
| `download_model` | **整仓库预取**：从 `plan.download_url` 提取 repo；`ssh_exec` 执行 `HF_ENDPOINT=https://hf-mirror.com hf download <repo> --local-dir <dir>`（`hf` 缺失回退 `huggingface-cli download`）；`du -sb` 终检非空；回写 `cloud_plan.model_path` / `engine.model_path`；失败 `MnError::Network` |
| `start` | 生成 `start-vllm.sh`（setsid nohup + pid 文件 + curl 幂等检查 + 残留清理），参考 strata.rs 347 行 remote_script 模式 |
| `stop` / `stop_on_port` | pid 文件 + `pkill -f vllm` + 端口三路兜底 |
| `probe_ready` | `/health` curl 模板，`ready_budget_secs = 180`（20B-100B 档） |
| `start_diagnostics` | `tail -30` 日志 |
| `is_running` | pid 文件 → 进程名 → 端口监听三路并集 |
| `tls_ready` | `{workdir}/tls/server.{key,crt}` 存在性（默认实现即可） |
| `adapt_launch_args` | 模型路径以 `--model` 传入（默认行为即满足，无需覆写） |
| `model_download_dir` | `{workdir}/models`（默认） |
| `preflight_model_check` | 目录存在且非空 |
| `resource_estimate` | file_size × 2（默认） |

### 5.3 API Key（File 模式）

`{workdir}/.vllm_api_key` 写入（600 权限），启动参数追加 `--api-key-file {workdir}/.vllm_api_key`。

---

## 六、编排层集成（多态分发）

`download_all_node_models`（provision.rs 474 行）开头插入：

```rust
// 插件多态分发：插件返回 Some 表示模型已就位，短路默认 manifest 流程
if let Some(plugin) = plugin_for(plan.engine.engine) {
    if let Some(path) = plugin.download_model(target, &device.workdir, plan)? {
        cloud_plan.model_path = path.clone();
        cloud_plan.engine.model_path = path;
        // stage 事件由插件内部发出
        return Ok(());
    }
}
```

> 原则：这是**插件接口调用**，不是引擎 if 分支——任何引擎的 `download_model` 默认 `Ok(None)` 走原流程，只有覆写了该方法的插件（Vllm）才短路。符合军规一。

---

## 七、镜像 ID 四层优先级

```
CLI --image  >  模板 image_id  >  配置 options.image_id  >  image_id_for_gpu 默认
```

贯通点（模板已带 `compshareImage-1t4y5aeosple`，其余 7 处待改）：
assess.rs / deploy.rs / plan.rs / scheduler.rs / cloud.rs / compshare driver / orchestrator。

---

## 八、验证门禁（军规三，不可跳过）

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

---

## 九、当前任务完成现状（基于本文档）

| # | 任务 | 状态 |
|---|---|---|
| 1 | FP8 模板 `qwen4_35b_a3b_fp8.rs` | ✅ 完成 |
| 2 | `Qwen4VllmSchema` + SCHEMAS 注册 + engine 分发 | ✅ 完成 |
| 3 | `provision.rs` vLLM 分支回滚（军规一违规修复） | ✅ 完成（2135→2000 行，grep 验证清零） |
| 4 | `docs/RULES.md` 军规文档 | ✅ 完成 |
| 5 | `config.rs` Vllm 能力表/parse/recommended_format/binary_name | ✅ 完成 |
| 6 | `crates/engine/src/vllm.rs`（VllmEngine 插件） | ✅ 完成（2026-12-07） |
| 7 | 注册接线（lib.rs / plugin.rs / is_supported / runtime.rs / layering.rs） | ✅ 完成（2026-12-07，with_builtin 三引擎） |
| 8 | 编排层 `download_model` 多态分发入口 | ✅ 完成（2026-12-07，provision.rs） |
| 9 | 镜像 ID 四层贯通其余 7 处 | ✅ 完成（2026-12-07，CLI --image / 模板 image_id / CloudPlan.requested_image_id / ProviderDriver::create / compshare 覆写 / orchestrator 传递） |
| 10 | 全量验证（fmt/clippy/test） | ✅ 通过（2026-12-07；provider net 隧道测试 1 例 flaky，单独重跑通过） |

**下一步**：P40 环境实测（注意 P40 24GB 显存低于 FP8 权重 ~60GB，需 ≥48GB 显存节点或 vLLM 自动分片/CPU offload 验证）。

## 附录：2080 节点集成验证记录（2026-12-07）

环境：RTX 2080（11GB 标称/7.6GiB 实测）· Ubuntu 22.04 · Python 3.10 · vLLM 0.31.0 · hf CLI 1.33.0。验证对象：`qwen3-0.6b-vllm-smoke` 自定义模板（engine: vllm，Qwen/Qwen3-0.6B BF16 1.5GB），复用运行中实例 `uhost-1ylbgps464y6`。

### 实测发现并修复的 5 个集成缺陷

1. **hf CLI 参数不兼容**：huggingface_hub 1.0+（hf 2.x）移除 `--local-dir-use-symlinks`，旧命令退出码 2。→ 全链路去除该参数。
2. **节点缺 pip**：Ubuntu 系统 python 无 pip 且 ensurepip 被禁。→ 插件安装链加 get-pip.py 引导（`curl bootstrap.pypa.io/get-pip.py --user`）。
3. **vLLM 版本约束虚构**：`vllm>=0.35.0` 不存在（PyPI 最新 0.31.0，0.32+ 需 Python≥3.11）。→ `VLLM_MIN_VERSION=0.31.0`，pip 按 Python 自动解析。
4. **pkill/pgrep 自匹配**：内联脚本 `pkill -f 'vllm serve'` 会匹配 SSH 会话自身 → 退出码 255×2。→ 改 `'[v]llm serve'` 正则技巧。
5. **目录模型误判不存在**：`remote_file_size` 用 `[ -f ]`，vLLM 模型路径是目录 → 误报「模型文件不存在」。→ 改 `[ -e ]` + `du -sb`。

### 同步实测修正

- vLLM 0.31.0 **无** `--api-key-file` 参数 → 密钥改经 600 文件 + `VLLM_API_KEY` 环境变量注入（不进 argv）。
- `--tool-call-parser qwen4` 不在合法值列表（argparse 拒绝）、`--reasoning-parser qwen4` 未注册 → 模板暂移除，真机节点实测后再启用。
- pip `huggingface_hub[cli]` 需约束 `<2`（vLLM 0.31.0 要求 hub<2.0，否则依赖冲突）。
- 探测命令需 `export PATH="$HOME/.local/bin:$PATH"`（pip --user 安装位置）且回传 `command -v` 完整路径（编排层 `test -x` 校验）。

### 验证结论

| 环节 | 结果 |
|------|------|
| 实例复用 + 密钥认证 + TLS | ✅ 11s |
| 引擎探测/安装（pip 引导、版本比较、路径回传） | ✅ 9-16s |
| 模型下载（插件多态分发 → hf download → 落位校验 1.5GB） | ✅ 90s |
| 启动脚本 + 参数解析（max-model-len/gpu-memory-utilization 等） | ✅ 引擎核心正常初始化 |
| 资源不足识别 | ✅ vLLM 显存预检报错（0.46/7.6 GiB 可用 < 6.46 GiB 需求），失败原因正确入库，实例与在跑 Strata 服务不受影响 |
| /health 就绪 + /v1 调用 | ⏸️ 需空闲显存，留待大显存节点 |

### FP8 实测前置条件（更换节点时核查）

- **磁盘 ≥120GB 可用**（FP8 仓库实测 60.2GB，全部为 safetensors，无可裁剪）；本次 2080 仅 40G 可用故未跑 FP8 下载。
- **显存**：FP8 权重 ~60GB，48GB 卡需依赖 CPU offload（PLE 表 20.5GB 锁页内存），真机验证 `gpu-memory-utilization` 回退参数。
- **SM 架构**：FP8 量化需 SM80+（Marlin）或 SM89+；P40（SM61）/2080（SM75）均不支持，FP8 部署必须选 Ampere+ 节点。

## 附录 B：2026-12-08 解耦加固与下载方案说明

### 下载方案（当前实现，`VllmEngine::download_model`）

编排层只做插件多态分发（`provision.rs` 调 `plugin.download_model()`，零引擎分支），
下载差异全部收敛在 vLLM 插件内：

1. **仓库标识**：从 `download_url` 提取 `Qwen/Qwen4-35B-A3B-FP8`（模板 `source` +
   `repository` 拼出）。
2. **幂等短路（权重完整性判据）**：目录存在时，比对
   `model.safetensors.index.json` 声明的分片数与实际落地的非空 `*.safetensors` 数；
   相等才短路。仅「目录非空」会在中断残留配置碎片时误判（本次实测踩坑，已修）。
3. **整仓库预取**：`HF_ENDPOINT=https://hf-mirror.com hf download <repo> --local-dir <dir>`。
   hf CLI 缺失时回落 `huggingface-cli`，再缺失则 get-pip.py 引导 + 装
   `huggingface_hub[cli]<2`（`<2` 避免与 vLLM 依赖冲突）。命令级断点续传，
   预算 14400s（4h）；编排层另有 30s 台账心跳守看门狗。
4. **终检**：同样按分片完整性校验；不完整则报错「请确认磁盘 ≥120GB」并重试。

`hf download --dry-run` 实测确认：完整仓库为 **34 个 safetensors 文件（33 个 GB 级分片）
+ 配置/tokenizer**，合计约 60.2GB——下载方案本身能拉全量权重。

**为什么本次只下到 65MB 配置文件**：2080 节点仅 37GB 可用磁盘 < 60.2GB 仓库，
若放任下载会打满 overlay 并危及节点上受保护的 58GB Strata 模型，故在配置文件
阶段主动 `stop` 中断（下载进程、心跳均工作正常）。这是**环境约束下的主动中断**，
不是下载缺陷；换 ≥120GB 磁盘节点即可完整拉取。

### 本次修复（均在插件内，core/编排层零改动）

| 问题 | 修复 | 军规 |
|------|------|------|
| GPU 档位给 vLLM 注入 `--parallel 1` 致 argparse 拒绝启动 | `vllm_args` 白名单过滤：只透传 vLLM 认识的 flag（含值/开关分类），外来 flag 连值剥离 | 二/十一：差异收敛插件内 |
| `InferenceEngine::Vllm` 能力表 `supports_tls=true` 致健康检查用 https 探纯 http 服务失败 | 改 `false`（vLLM 与 Strata 一样不原生支持 TLS，加密由 SSH 隧道承担） | 三：provider/engine 职责 |
| 已装 vLLM 但缺 `Python.h`，Triton JIT 编译失败 | `download_engine` 幂等短路前置 `ensure_python_dev_headers`：无 root 用户级解包 libpython-dev + usercustomize 覆盖 sysconfig | 二：插件内引擎准备 |
| 下载中断残留配置碎片被误判「已就位」 | 幂等短路 + 终检改为按 index 分片数校验完整性 | 八：失败不静默 |
| 新增回归测试 | `vllm_args_strips_foreign_gpu_profile_flags`（插件层），core/编排层不加引擎分支 | 十一：其它引擎默认能力零变化 |

**验证**：小模型 qwen3-0.6b-vllm-smoke 走完整正向闭环成功（DEPLOY_EXIT=0，节点配置→
引擎探测→下载→拉起→/health→隧道→/v1 推理全通）；FP8 大模型启动参数已无 `--parallel`
污染，终点为预期的启动失败（qwen4_moe 架构需新版 Transformers + 显存不足）。
门禁：fmt ✓ / clippy -D warnings ✓ / test --workspace 24 套件 ✓ / layering 28 项 ✓。
