# Mangosteen 更新日志

## v0.2.5（2027-01-01）—— 闲置算力自动止损与真实云端 E2E 验收

**基线提交**：`main` 代码更新后重新编译发布；`Cargo.toml` workspace 版本升至 `0.2.5`，发布标签 `v0.2.7`。

- **安装命令恒定、默认最新**：`install.sh` 移除硬编码 `FALLBACK_TAG`，改用 GitHub API + `releases/latest` 重定向动态解析最新 Release；README / COMMANDS 统一固定 `@main` 安装命令，后续发版不再更换下载指令（需要锁定旧版时用 `MANGOSTEEN_VERSION=<tag>`）。
- **闲置算力自动止损**（策略唯一真相源 `crates/core/src/monitor.rs`）：默认 10min 无真实业务请求自动复用 `Orchestrator::stop()` 停进程、关隧道、关云实例；3×60s 迟滞 + 360s 网关活跃宽限 + 4h 云端定时关机硬保险（活跃限频续期）；媒体类默认 30min。
- **三态信号采集**（`crates/gateway/src/idlewatch.rs`）：网关 `/v1/*` 活跃度与 inflight、引擎插件活跃度探针（llama.cpp `/slots`、vLLM `/metrics`、ComfyUI `/queue`，兼容自签 TLS）、`gpu_activity_snapshot()` 以 GPU 利用率判忙；`MANGOSTEEN_DEBUG_IDLE_WATCH` 可选诊断日志。
- **CLI / API**：新增 `deploy --idle-timeout / --ttl`、`status --cost`、`hold <部署ID> --minutes N / --off`；`/api/deployments`、`/api/status` 透传 `monitor` 视图；`docs/IDLE-COST-GUARD-DESIGN.md` 与 `docs/COMMANDS.md` 同步。
- **稳定性修复**：`on_activity()` 仅接受严格更新的活动时间以防旧时间戳重放清零迟滞；`idlewatch` 先持久化 Reap 决策再执行 `stop()` 并校验最新台账状态避免并发覆盖；补充 `BOOLEAN_FLAGS` 中 `cost`/`off`；`llama_cpp.rs` 的 `EnginePlugin` impl 拆到 `llama_cpp_plugin.rs` 守住 C11 行数上限。
- **真实云端 2 轮验收**：`qwen2.5-0.5b` 与 `qwen3.8-27b-uncensored` 各 2 轮默认策略闭环全部通过——活跃访问 9/9 全 200 无误删，静置后 521~563s 命中 `idle_soft`、实例停机且台账稳定。

---

## v0.2.4（2026-12-31）—— 云端可用区过滤日志降噪

- `mangosteen cloud cheapest` / `cloud pick` 等命令不再逐条打印「跳过不可部署可用区（容器，不支持系统镜像或非虚机）」这类用户无法干预的固定元数据告警；诊断明细仅在 `MANGOSTEEN_DEBUG` 下输出。发布标签 `v0.2.6`，`install.sh` 与 README 安装基线同步。

---

## v0.2.3（2026-12-31）—— 显存校准、安全脱敏与部署可观测性基线

**基线提交**：`main` 代码更新后重新编译发布；`Cargo.toml` workspace 版本升至 `0.2.3`，发布标签 `v0.2.5`，`install.sh` 与 README 安装基线同步。

**核心变化**

- **KV 显存实测校准**：新增模板字段 `kv_cache_factor` 与 `requirement_with_kv_factor` / `gpu_vram_requirement_with_kv_factor`，`qwen3.8-27b-uncensored` 声明 `0.28`，避免稀疏/混合注意力模型被「全层标准 GQA」公式高估 KV 而将 24G 卡误判放不下；部署结果同时展示实际生效上下文、KV 精度与显存明细，并打印「网关 → 本地隧道 → 远端引擎」端口链路。
- **密钥与节点信息脱敏**：`mangosteen status` 部署表彻底移除 API Key 列（不回显原文也不显示掩码占位符）；新增 `redact_bearer` / `redact_text` / `mask_api_key`，网络错误统一逐行脱敏 IP、SSH 端点与 Bearer Token，回环地址 `127.x.x.x` 保留便于本地排障。
- **部署效率与稳定性**：Unix 下启用 SSH ControlMaster 复用（无空格临时路径，规避 macOS `sun_path` 长度限制）；`llama-server` 探测与下载脚本补 `LD_LIBRARY_PATH` 与幂等守卫，避免每次部署重复下载解压 600MB 预编译包；新增 `StageOrderGuard` 阶段顺序闸门拦截乱序事件，`DeployPerfTrace::resume` 合并分段 trace 的全程耗时汇总。
- **日志降噪**：成功落盘细节仅在 `MANGOSTEEN_DEBUG` 下输出，WebUI 登录页的密钥提示改为 `mangosteen config path`。
- **发布与安装**：`v0.2.3` / `v0.2.4` 已修复 Release 下载源优先级、低速熔断与代理 URL 改写清洗；本版随代码一起提供 5 平台发布件与更新后的 `@v0.2.5` 一键安装脚本。

---

## v0.2.2（2026-12-28）—— 图像与音频一键复刻基线

**基线提交**：以 `main` 上第 1/2 批媒体模型全部合入后的快照重新打标（不再沿用 `v0.2.0` / `v0.2.1` 指向的 `21977c5`）；`Cargo.toml` workspace 版本升至 `0.2.2`，`install.sh` 安装命令与回退标签同步到 `v0.2.2`。

**核心变化**

- 新增 6 个图像/音频一键复刻模型模板，内置模板总数由 9 个扩展至 **15 个**（8 个对话 LLM + 3 个图像 + 3 个音频 + 1 个视频），5 类主引擎插件（llama.cpp、Strata、vLLM、ComfyUI、audio-service），其中 12 个命中只读共享卷 `/model` 实现零下载。
  - 第 1 批：`sdxl-base`、`whisper-large-v3-turbo`、`kokoro-82m`
  - 第 2 批：`z-image-turbo`、`qwen-image-edit-2511`、`cosyvoice3-0.5b`
- 图像与音频、H3 视频三条路径完全独立：各自独立目录、独立 venv、独立远端端口（8189 / 8190 / 8191、8001 / 8002 / 8003、8188），互不影响；`ComfyBundleSpec` / `COMFY_BUNDLES` 按 `--comfyui-bundle` 查表，引擎插件零模型名硬编码。
- 新增 `audio-service` 引擎插件与 `AUDIO_TASK` / `AUDIO_BACKEND` 后端选择，网关统一收口 `/v1/images/generations`、`GET /v1/images/{id}/content`、`/v1/audio/speech`、`/v1/audio/transcriptions`、`/v1/audio/translations`，支持 `x-model` 与 body `model` 指定模型。
- 本地隧道端口按活跃 `local_port` 全局唯一分配，检查本机监听，彻底修复 `11435` 在多模型同时激活时重叠的问题。
- 所有生成与合成响应及内容下载统一附 `X-AIGC-Generated: 1`，符合《人工智能生成合成内容标识办法》。
- WebUI 部署页模型下拉改由 `/api/model-templates` 的 `supported` 动态驱动，不再硬编码模型列表；`mangosteen models list`、`/api/model-templates`、`/api/settings` 口径统一为 15 模型 / 5 引擎。
- CosyVoice3 bundle 内置 TorchCodec 兼容补丁，修复 `torchaudio.load` 在 FFmpeg 4 环境下的导入失败；新增 `scripts/one-click-media/test_media_capabilities.py` 统一能力测试（覆盖 6 个模型，仅标准库）。
- `install.sh` 下载兜底与体验优化：不再把 GitHub 资产正常 302 重定向误判为不可达，HEAD 超时放宽至 20s、GET 限时 300s，默认镜像列表新增 `gh.catmak.name`；国内网络也可显式设置 `MANGOSTEEN_RELEASE_BASE` 指定镜像。下载阶段新增实时进度条、候选源序号、文件大小与平均速率提示（非 TTY 自动静默，可用 `MANGOSTEEN_NO_PROGRESS=1` 关闭），并显示 SHA-256 校验状态。安装完成提示新增优云智算（compshare）注册登录链接与 API 密钥配置指引，部署示例简化为 `mangosteen deploy <模型名>`。
- 第 3 批模型落地草案已撤销，本次不包含第 3 批 bundle。

**发布产物**：`.github/workflows/release.yml` 全量构建 5 平台（macOS aarch64/x86_64、Linux x86_64/aarch64、Windows x86_64），每包附 SHA-256 校验和与 `INSTALL.txt`；一键安装脚本见 [`install.sh`](../install.sh)。

---

## 历史变更：a73da47

提交：`a73da47`（`feat: 隧道按节点隔离、端口台账权威、引擎插件多态化与网关主动注册`）

文件：34 个，新增 2350 行，删除 877 行。

## 一、变更目标

1. 消除不同云节点复用远端端口 8080 时，隧道 spec 互相覆盖导致模型 `unactive` 的根因。
2. 部署期间本地端口不跳变，以台账为唯一权威，全流程只分配一次。
3. 部署成功后主动注册到模型网关，不必等待 UI/网关重启或下一轮探测。
4. 统一健康探活口径，修复 TLS/Strata 等引擎健康检查分歧导致的 `active/unactive` 误判。
5. 将引擎专属能力下沉到 `EnginePlugin`，便于 Strata 与 llama.cpp 独立演进。

## 二、模块变更详情

### crates/provider/src/net.rs —— 隧道按节点隔离

- `TunnelManager.specs` 从 `HashMap<u16, TunnelSpec>` 改为 `HashMap<String, TunnelSpec>`，key 由 `remote_port` 改为 `host:port:user:remote_port`。
- `heal`、`close_by_spec`、`local_port_for_spec` 签名统一接收 `&TunnelSpec`，替代仅按 `remote_port` 定位的旧 API。
- 新增 `is_stale_tunnel_port`：端口分配器把残留的 mangosteen SSH 隧道端口判为可用，避免跳过 11435 而分配到 11438。
- 新增回归用例：不同节点同用 8080 时各自 `heal` 不互相影响；`heal` 按台账端口重建；端口不符的旧隧道被替换。

### crates/provider/src/orchestrator.rs —— 隧道建立下沉

- `ensure_tunnel_to` 新增 `local_port` 参数；非 0 时必须在台账端口上建立隧道，不再让隧道管理器自选空闲端口。
- `provision_resources` 三个分支（复用实例、GPU 匹配、新建实例）不再建立隧道，直接回传调用方分配的 `local_port`；隧道统一由 `commit_cloud` 的 `ensure_tunnel_to` 在引擎启动后建立。

### crates/orchestration/src/provision.rs —— 端口一次分配，台账权威

- `prepare_vendor_node` / `prepare_device_node`：若 `cloud_plan.local_port != 0`，直接复用历史或 deploy 层设置的端口；否则先预留活跃部署端口，再 `allocate_local_port()`。
- Prepare 阶段不再建立 SSH 隧道，只把端口回写到台账。
- `commit_cloud_inner` 去掉兜底重新分配：台账缺少 `local_port` 时直接报错，而不是偷偷分配新端口。
- 云端 `engine_port` 在实例确定后按节点维度分配；本地端口由 `cloud_plan.local_port` 传入 `ensure_tunnel_to`。
- 远端就绪探测改为引擎插件 `ReadyProbe`，预算按模型规模差异化；Strata 走 HTTP，llama.cpp 走 HTTPS。

### crates/orchestration/src/deploy.rs —— 部署流程与历史端口复用

- 部署前不再调用 `prune_inactive`，台账记录永久保留，供审查与历史端口复用。
- `purge_model_deployments` 前保留同模型历史 `local_port`，部署后写回 `cloud_plan.local_port`，避免 `11435 -> 11436 -> 11435` 的端口跳变。
- 新增 `allocate_remote_engine_port_for_node(node_key)`：不同节点可共享 8080，同节点必须递增。
- 删除 `deploy_inner` 中远端端口的预分配，避免在节点身份确定前就占用端口。

### crates/orchestration/src/lifecycle.rs —— 精确关闭与恢复

- 新增 `tunnel_target_for(record)`：自定义节点用 `device_target_for`，云端实例从 `record.plan.origin` 取 provider/instance_id 调用 `service_target`。
- 新增 `close_tunnel_for(record)`：同时清理本工具 `tunnels()` 和编排器 `cloud().tunnels_mut()` 两张隧道表，按完整 spec 关闭，不退化为按 `remote_port` 盲关。
- `unload` 与 `stop` 保留实例分支均改用 `close_tunnel_for`。
- `restore_deployment_tunnel` 建隧道后回写 `local_port`；探活改用 `plugin.probe_local`，与 runprobe 口径一致。

### crates/orchestration/src/scheduler.rs —— 调度器端口策略

- `build_cloud_plan` 中 `local_port` 初始化为 `0`，由 `prepare_vendor_node` / `prepare_device_node` 统一分配，避免重复分配导致端口跳变。
- `allocate_local_port` 可复用残留隧道端口，避免将可用端口误判为被占用。
- 移除已废弃的 Strata 特定价格上限相关测试。

### crates/gateway/src/http/handlers/deployment.rs —— 网关主动注册

- `/api/deploy` 成功后立即调用 `restore_deployment_tunnel`，随后 `rebuild_backend_snapshot()`，新模型当轮即可通过 `127.0.0.1:11516/v1` 访问。
- `restore_tunnel` 接口在隧道就绪后立即重建 backend_snapshot，不再等待 runprobe 下一轮探测。

### crates/gateway/src/runprobe.rs —— 探活统一与迟滞

- 健康检查下沉到 `EnginePlugin.probe_local`，经本地 SSH 隧道探测，带 API Key，scheme 按引擎能力决定（llama.cpp HTTPS，Strata HTTP）。
- 删除旧手写 `probe_https_ok`，消除与插件探测的口径分歧。
- 新增 `run_status` 迟滞：连续 `RESTORE_AFTER_MISSES` 轮失败才翻转为 `unactive`，任何一轮成功立即恢复，消除探测抖动导致的路由瞬断。

### crates/engine/src/plugin.rs —— 引擎插件多态化

- 新增 `ReadyProbe` 结构体：`command_template`、`url`、`ready_budget_secs`、`needs_api_key`。
- `EnginePlugin` 新增 `probe_ready`、`probe_local`、`tls_ready`，替代旧的 `probe(&self, plan) -> bool`。
- `probe_ready` 用于远端就绪探测命令模板；`probe_local` 用于网关 runprobe 的本地隧道探活；`tls_ready` 下沉 TLS 证书就绪检查，编排层不再独立检查证书文件。

### crates/engine/src/llama_cpp.rs 与 crates/engine/src/strata.rs

- `LlamaCppEngine` 与 `StrataEngine` 各自实现 `EnginePlugin`，启动参数、远端进程管理、健康检查、TLS 证书探测下沉到插件。
- llama.cpp 新增 `--alias` 模型别名，以及 `--spec-type`、`--spec-draft-type-k`、`--spec-draft-type-v` 投机解码参数；TLS 恒启用，探测使用 `--resolve llama-server:port:127.0.0.1`。
- Strata 密钥改为 `--api-key-env STRATA_API_KEY`，密钥不进 argv 和日志；启动后新增 `choices.json` 参数一致性校验，若模板声明 `--kv` 但 `args_written` 未包含 `--kv`，会打印醒目警告。

### crates/core/src/template/mod.rs / plan.rs / model.rs —— 模板与参数

- `ModelDeploySpec` / `LocalPlan` 新增 `draft_cache_k`、`draft_cache_v`、`spec_type`、`resource_vram_bytes`、`resource_memory_bytes`、`resource_disk_bytes`、`model_alias`、`resolved_args`。
- `cache_k` / `cache_v` 缺省改为 `f16`，避免 `q4_0` KV 兜底静默降低多轮对话质量；显存不足时由估算器沿 `DOWNGRADE_CHAIN` 自动降档。
- 解析模板 `speculative.draft_cache_k / draft_cache_v / type`；`SimpleGgufSchema` 的 `extra_args` 透传 `ubatch`、`cache_reuse`、`jinja`、`metrics`。
- `ModelSpec::find_by_name` 补全 `qwen2.5-0.5b` 与 `qwen3.8-27b` 规格兜底。

### crates/cli/src/cli.rs / crates/cli/src/commands/deploy.rs —— CLI 复用实例

- `--reuse-instance` 值可选：裸写时必须配合 `--gpu-model`，否则明确报错；带实例 ID 时精确复用指定实例。
- 部署时协助历史 `local_port` 复用，避免端口重新分配。

### 其他模块

- `crates/orchestration/src/backend.rs`：TLS 时 `base_url` host 使用证书 CN `llama-server`，配合 `--resolve` 映射生效。
- `crates/gateway/src/protocol.rs`：Anthropic 转 OpenAI 新增 `reasoning_effort`。
- `crates/gateway/src/http/handlers/inference.rs`：`max_tokens` clamp 上限从 4096 提到 65536。
- `crates/engine/src/remote.rs`：新增 `ssh_exec_with_sudo`（`sudo -n` 降级到 `sudo -S` 密码提权）；修复 `sha256sum -c` 引号解析问题；aria2c 下载增加多级降级（8 分片 -> 2 分片 -> wget）。
- `crates/platform/src/ssh.rs`：密码嵌入脚本，不再单独落 `.secret` 明文文件。
- `crates/provider/src/compshare/driver.rs`：测试改为 `FakeVendor` 按 Action 路由；新增多可用区覆盖与 `region`/`zone` 标签测试。
- `scripts/build-cuda-llama.sh`：CUDA llama-server 构建脚本同步更新。
- `docs/DESIGN.md`：同步设计文档。

## 三、端口行为对比

| 字段 | 修复前 | 修复后 |
|---|---|---|
| 本地端口分配 | prepare / commit 各自可能分配，端口可从 11438 跳变到 11435 | deploy 层或历史台账确定后只分配一次，prepare / commit 复用 |
| 同模型重新部署 | 可能分配新端口 | 先复用同模型历史 `local_port` |
| 远端端口 | 全局唯一或固定 8080，不同节点容易冲突 | 按节点维度分配，不同节点可共享 8080，同节点递增 |
| 隧道关闭 | `close_by_remote_port` 可能误删其它节点隧道 | `close_by_spec` 按节点 + 端口精确关闭 |
| 网关注册 | 需等 UI 重启或 runprobe 下一轮 | `/api/deploy` 成功后立即恢复隧道并重建路由快照 |
| 探活口径 | 裸 HTTP 与 runprobe 分歧 | 统一 `plugin.probe_local`，TLS / API Key 一致 |

## 四、验证建议

- 重新部署同一模型，本地端口应保持历史值，例如 `11435`，不应跳变。
- 在两个不同节点部署同一模型，远端 `engine_port` 可同为 `8080`，本地端口应分别监听不同端口。
- 网关重启后，已部署模型应自动恢复 `active`，无需手动执行 restore。
- 部署完成后应立即能通过 `127.0.0.1:11516/v1/chat/completions` 访问新模型。
