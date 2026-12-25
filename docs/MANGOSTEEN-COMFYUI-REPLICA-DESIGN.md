# mangosteen × MiniMax-H3 ComfyUI 嵌入替换 · 最终设计方案

> 基线代码：本仓库（Rust workspace，遵守 `docs/RULES.md` 11 条军规）
> 内嵌载荷：`crates/engine/assets/h3-replica/deploy-bundle.tar.gz`（SHA256 `31286d1031e2739f04beae925b8d8c5fb1fb2e96b64a88960a305cb31d0ef843`）
> 目标：删除旧 ComfyUI 集成，把已验证的一键复刻方案作为**引擎内嵌载荷**接入 mangosteen，使 `mangosteen` 指令可在 3090 / 4090 基础镜像上复刻出 7 条作者工作流，同时保证 llama.cpp / Strata / vLLM 及其已支持大模型零影响。
> 状态：**已落地并完成 3090 真机验证**；CLI 入口定稿为 `mangosteen deploy minimax-h3 --gpu-model RTX3090 --accept --duration 5 --watch`（模型模板 ID `minimax-h3`）。日常使用见 [`MINIMAX-H3-USAGE.md`](MINIMAX-H3-USAGE.md)。

### 配套文档

| 文档 | 内容 |
|---|---|
| [`MINIMAX-H3-USAGE.md`](MINIMAX-H3-USAGE.md) | 使用说明：一键部署、本地端口映射访问、工作流与时长、验收、重启自启与排障 |
| [`MINIMAX-H3-WORKFLOW-PARAMETERS.md`](MINIMAX-H3-WORKFLOW-PARAMETERS.md) | 7 条作者工作流 286 个可调控件完整归档与 5/10/15s 时长机制 |
| [`MINIMAX-H3-REPLICA-TECHNICAL-ARCHIVE.md`](MINIMAX-H3-REPLICA-TECHNICAL-ARCHIVE.md) | 源镜像实地核查、18 插件 commit、权重清单、一键脚本与 3090 实测运维档案 |

---

## 一、旧方案「效果非常差」的根因判定

旧集成把 ComfyUI 当成「Git clone + pip + 自造工作流」的普通推理引擎，与源镜像真实能力存在结构性差距：

| 维度 | 旧集成（现有代码） | 已验证复刻方案 | 效果差距 |
|---|---|---|---|
| 内核版本 | `comfyanonymous/ComfyUI` master/动态 main，门槛仅 `0.30.0` | 精确 commit `d88d77de`（v0.47.0-30） | API 与节点签名不匹配 |
| 自定义节点 | 仅可选 `ComfyUI-Manager` | **18 个插件精确 commit** + `d88d77de` | 缺 `SolAttnMiniMax`、`MiniMaxH3Easy`、`BlockCacheT8` 等核心节点 |
| 加速内核 | 无 `comfy_kitchen` / `comfy-aimdo` | `comfy_kitchen 0.2.42` + `comfy-aimdo 0.6.0`（DynamicVRAM + RAM pressure cache）+ `int8_convrot` | 24G 卡无法装载 34GB DiT |
| 权重 | 3 个模板约 39.6~42.5GB 最小组合（pruned INT8 + NVFP4 + VAE） | **10 个权威必需权重 121.72GB**（含 FL2VA / Ref2VA / INT8 Qwen3-VL）+ 6 个附加模型；同构 UPFS 双根零下载复用 | 权重不匹配作者工作流写死路径 |
| 工作流 | `comfyui_proxy.rs` 中 `build_video_workflow*` 自造简化 JSON | 7 个作者工作流（2519 注册节点），**磁盘 JSON 零改动** | 画面/时长/音视频质量差 |
| 启动 | `python3 main.py --lowvram` | `h3_launcher.py`：3090 sm_86 禁用 cuda backend + `--enable-triton-backend` + `--vram-headroom 3` + `expandable_segments:True`；4090 sm_89 CUDA 全速 | 3090 长序列 OOM 或全程 fallback |
| 素材/配置/安全 | 无 | 9 个示例素材、`comfy.settings.json`、`StringFormat` RCE 加固 | 参考图与前端体验缺失 |
| 验收 | 无 | `acceptance/run_acceptance.sh --duration 5|10|15` 7 工作流全量出片 + ffprobe 校验 | 无质量基线 |

**结论**：不应在 Rust 中重写/修补旧集成，而应**整体替换**为内嵌已验证部署包的引擎插件。

---

## 二、总体架构与军规合规映射

### 2.1 唯一收口链路（军规一 / 五 / 六）

```text
mangosteen CLI (deploy / status)
   │ 仅依赖 mangosteen-core + mangosteen-platform + mangosteen-gateway
   ▼
mangosteen-gateway : POST /api/deploy | /v1/videos/generations | /v1/images/generations
   │ 唯一 HTTP 收口，handler / router 零 ComfyUI 字面量
   ▼
mangosteen-orchestration : provision / lifecycle / engine_ops
   │ 只问 EnginePlugin 通用语义（download_engine / model_provisioning /
   │ download_model / start / stop_on_port / probe_ready）
   ▼
mangosteen-engine : ComfyUIEngine + 内嵌 deploy-bundle.tar.gz
   │ 全部 ComfyUI 专属知识封闭在此 crate
   ▼
远端 3090 / 4090 节点：{workdir}/h3-deploy/install.sh → /workspace/ComfyUI + h3_launcher.py
```

### 2.2 嵌入方式选择

| 方案 | 描述 | 判定 |
|---|---|---|
| A. Rust 重写安装逻辑 | 把 18 插件 commit、10 权重下载、triton 修复、转换器逐条译写为 Rust | ❌ 拒绝：与已验证脚本双源漂移，违反「零散弹修改」 |
| **B. 内嵌已验证 bundle 作为引擎载荷（采用）** | `include_bytes!` 编译进 `mangosteen-engine`，SSH 上传后执行幂等 `install.sh` | ✅ 单一真相源，框架与三大 LLM 引擎零改动 |
| C. 运行时从公网拉取 bundle | 部署时 curl 下载 | ❌ 拒绝：国内网络/供应链不可控、密钥与完整性风险 |

**单一真相源**：`crates/engine/assets/h3-replica/deploy-bundle.tar.gz` 由 `minimax-h3-replica/deploy-bundle.tar.gz` 原样复制（含 SHA256 校验），与本地一键复刻方案同一份产物。

### 2.3 军规逐条落点

| 军规 | 约束 | 本方案落点 |
|---|---|---|
| 一 网关唯一收口 | CLI 不直连引擎/厂商 | 复用 `deploy.rs` → `POST /api/deploy`；CLI 不新增 engine/provider 依赖 |
| 二 插件化 + 元数据自述 | 上层零引擎字面量、零具体引擎 struct | 只改 `crates/engine/src/comfyui.rs` 与 `descriptors.rs`；**不新增 `EnginePlugin` trait 方法**，全部复用现有钩子；`COMFYUI_DESCRIPTOR` 保持 `media_provider = "comfyui"` 单一真相源；`LEGACY_BOOTSTRAP` 7 条冻结不动 |
| 二 媒体平台化 | handler/router 零 ComfyUI 字面量 | 7 工作流、UI→API 转换、帧数归一化全部封闭在 `media/providers/comfyui.rs` + `comfyui_proxy.rs` |
| 三 provider/engine 独立 | provider 不运行模型 | `crates/provider/` 零改动 |
| 四/五 平台差异与依赖方向 | 平台差异只在 platform | 不新增 `cfg(target_os)`，SSH 传输复用 `platform::remote_ssh::{ssh_exec, ssh_exec_with_stdin, scp_upload}` |
| 七 验证门禁 | fmt / clippy / test 必过 | 新增单测 + 全量回归（见 §七） |
| 八 错误契约 | `MnError` 三段式、失败回滚 | 远端安装失败返回 `MnError::EngineLaunch`，含日志尾部与修复建议；幂等重跑不残留 |
| 九 状态机 | 原子落盘、按端口清理 | 复用现有部署状态机；`stop_on_port` 严格按 8188 定位 |
| 十 安全红线 | 密钥不回显、curl 统一构造 | bundle 安装不接触用户密钥；远端探活沿用 `platform::curl::shell_prefix` |
| 十一 规模受控 | 生产文件 ≤1500 行、函数 ≤5 入参 | `comfyui.rs` 拆分为 `comfyui.rs`（trait 实现）+ `comfyui_bundle.rs`（载荷上传/解包/幂等），单函数入参 ≤5 |

---

## 三、旧集成删除清单（已完成，用户确认后执行）

### 3.1 删除文件

| 路径 | 处置 | 说明 |
|---|---|---|
| `docs/MINIMAX-H3-COMFYUI-INTEGRATION.md` | 删除 | 旧 P1~P6 集成方案文档 |
| `docs/MINIMAX-H3-DEPLOYMENT-DESIGN.md` | 删除 | 旧双方案设计（含 SGLang 延后） |
| `crates/models/src/minimax_h3_comfyui_image.rs` | 删除 | 旧 1080p/图像简化模板 |
| `crates/models/src/minimax_h3_comfyui_video.rs` | 删除 | 旧 39.6GB lowvram 模板 |
| `crates/models/src/minimax_h3_comfyui_video_1080p.rs` | 删除 | 旧 1080p 两阶段模板 |
| `crates/engine/src/comfyui.rs` | **删除并重写** | 旧 clone+pip+manifest+lowvram 实现整体替换 |
| `crates/gateway/src/comfyui_proxy.rs` | **删除并重写** | 移除 4 个自造工作流构建器，保留协议工具 |
| `crates/gateway/src/media/providers/comfyui.rs` | **删除并重写** | 改为 7 作者工作流调度 |
| `crates/gateway/src/http/handlers/comfyui.rs` | 保留工具 / 精简 | 仅保留 `urlencode`、`image_content_type` 供 provider 使用，或迁入 provider 后删除 |

### 3.2 删除符号与配置

- `ComfyUIEngine`：`COMFYUI_REPO`、`COMFYUI_TARBALL`、`COMFYUI_MANAGER_REPO`、`COMFYUI_MIN_VERSION`、`COMFYUI_LAUNCH_FLAGS`、`PIP_INDEX_URL`、`PIP_FALLBACK_URL`、`clone_urls()`、`install-comfyui.sh`、`start-comfyui-*.sh`、仅 `mkdir` 的旧 `download_model()`。
- `comfyui_proxy.rs`：`build_video_workflow`、`build_video_workflow_with_images`、`build_video_workflow_1080p`、`build_image_workflow` 及其专用请求结构。
- `model_schema.rs`：`ComfyUISchema::model_names()` 的 3 个旧模型 ID 移除，改为 `["minimax-h3"]`。
- `lib_tests.rs`：针对旧 3 个模板的断言清除，替换为新模板断言。
- 用户自定义配置中残留的旧模型 ID（若存在）：在 `config` 加载时提示迁移到 `minimax-h3`，不静默映射到旧行为。

### 3.3 明确不动的部分（保护三大 LLM 框架）

- `crates/engine/src/{llama_cpp,strata,vllm}.rs` 及全部 `*_tests.rs`
- `crates/models/src/` 除 3 个旧 ComfyUI 模板与 `model_schema.rs`/`lib_tests.rs` 之外全部模板（qwen2.5-0.5b、qwen3.6-35b-a3b、qwen3.8-27b-default/uncensored、qwen3.8-flash-next-125b、qwen4-35b-a3b/fp8 等）
- `crates/core/src/engine_catalog.rs` 的 `LEGACY_BOOTSTRAP`（冻结 7 条）与 `EngineId::ComfyUI`
- `crates/engine/src/descriptors.rs` 的 `LLAMA_CPP_DESCRIPTOR` / `STRATA_DESCRIPTOR` / `VLLM_DESCRIPTOR` / `COMFYUI_DESCRIPTOR`
- `crates/engine/src/lib.rs` 的 `BUILTIN_REGISTRATIONS` 四引擎清单
- `crates/gateway/src/http/handlers/media.rs`、`router.rs`、`media/providers/mod.rs`、`media/job_store.rs`
- `crates/orchestration/`、`crates/provider/`、`crates/platform/`、`crates/cli/src/commands/{cloud,device,connect,config,status,stop,doctor,ui,models}.rs`

---

## 四、新嵌入实现设计

### 4.1 引擎插件：`crates/engine/src/comfyui_bundle.rs` + `comfyui.rs`

**内嵌载荷**

```rust
pub const H3_REPLICA_BUNDLE: &[u8] =
    include_bytes!("../assets/h3-replica/deploy-bundle.tar.gz");
pub const H3_REPLICA_BUNDLE_SHA256: &str =
    "31286d1031e2739f04beae925b8d8c5fb1fb2e96b64a88960a305cb31d0ef843";
```

**`download_engine(p: EngineDownloadParams)`（引擎安装阶段）**

1. **幂等短路**：`{wd}/h3-deploy/install.sh` 可执行且 `{wd}/h3-deploy/.bundle-sha256` 与内嵌 SHA256 一致时跳过上传。
2. **路径隔离**：导出 `WORKSPACE_DIR={wd}`、`COMFY_DIR={wd}/ComfyUI`、`VENV_DIR={wd}/venv-h3`、`MODELS_CACHE_ROOT={wd}/models`、`START_D={wd}/start.d`、`LOG_DIR={wd}/h3-install-logs`、`ENV_FILE`、`MANIFEST_FILE`、`PRESERVE_PLATFORM_SERVICES=1`、`AUTO_START=0`。方案 A 保留基础镜像 Python（避免重复安装 torch），ABI 探测失败时由 bundle 的 `01_preflight.sh` 自动建 `{wd}/venv-h3` 方案 B。
3. **上传 bundle**：`platform::remote_ssh::ssh_exec_with_stdin` 将 base64 写入 `{wd}/h3-deploy.b64`，远端 `sha256sum -c` 强校验后 `base64 -d | tar -xzf - -C {wd}/h3-deploy`；写 `.bundle-sha256` 标记并删除临时 b64。
4. **执行安装（不含权重）**：`bash {wd}/h3-deploy/install.sh --no-auto-start`（deploy 密钥登录 + 提权密码场景经 `su -c` 以 root 执行，结束后把 workdir 属主归回登录用户）
   - 完成：V0 门禁、L1 冻结依赖（方案 A/B）、内核 `d88d77de` + 18 插件精确 commit、`StringFormat` RCE 加固、7 工作流 / 9 素材 / settings 导入、`{wd}/qi_dong.sh`、`{wd}/guan_bi.sh`、`{wd}/start.d/YYZS_qi_dong.sh` 生成。
5. 返回 `Ok(Some("{wd}/h3-deploy/install.sh"))`（`install_engine` 会对返回路径执行 `test -x`）；失败返回远端错误与日志建议。

**`model_provisioning(&extra_args)` → `ModelProvisioning::Framework`（实现修订）**

- 代码核对发现：编排层 `provision_download.rs` 的 `EngineManaged` 分支直接调用 `prepare_engine_managed_model` 后 `return Ok(())`，**既不调用 `download_model` 也不启动 30s 心跳线程**；121.72GB 权重长下载会被看门狗误杀。
- 故插件声明 `Framework`，由 `download_model` 返回 `Some(models_dir)` 短路 framework manifest 并**享有心跳保护**；模板正文仍写 `model_provisioning: engine_managed`，由 `ComfyUISchema` 识别并放行 `model` / `repository` 省略，语义与实现分离，编排层零改动。

**`download_model(target, workdir, cloud_plan)`（模型下载阶段，受心跳保护）**

- 从 `cloud_plan.engine.extra_args` 解析 `--h3-duration N`（默认 5）、`--h3-accept`（默认 false）、`h3_tag`（按 `cloud_plan.gpu_model` 归一为 `3090` / `4090`）。
- 执行 `bash {wd}/h3-deploy/install.sh`（幂等；`04_models.sh` 优先 `find_shared_model` 复用 UPFS 核心权重，缺失 LoRA 下载到可写 `MODELS_CACHE_ROOT` 再软链，导入资产）。
- 若 `h3_accept=true`：追加 `bash {wd}/h3-deploy/acceptance/run_acceptance.sh --duration <N> --tag <tag>` 执行 7 工作流全量出片验收。
- 返回 `Ok(Some("{wd}/ComfyUI/models"))`，短路 framework manifest 流程；该调用位于 `provision_download.rs` 的 30s 心跳线程保护内，适合 121.72GB 长下载。

**路径隔离增强（bundle 侧）**：`lib/config.sh` 与 `lib/05_services.sh` 新增 `WORKSPACE_DIR`（默认 `/workspace`，行为完全向后兼容）；mangosteen 传入 `WORKSPACE_DIR={workdir}` 与 `START_D={workdir}/start.d`，使 `qi_dong.sh` / `guan_bi.sh` / venv / 日志全部落在独立 workdir，不触碰平台 `/workspace` 与 supervisor。

**`launch_config` / `start` / `stop_on_port` / `stop` / `is_running` / `start_diagnostics`**

- `launch_config`：无需拼 `main.py` flags，返回 `EngineLaunchConfig { args: vec!["/workspace/qi_dong.sh".into()], api_key: None }`（或保留 `main.py` 形式但由 `start` 调用 bundle 脚本；以 `start` 实际执行 `/workspace/qi_dong.sh` 为准）。
- `start`：调用 `/workspace/qi_dong.sh`（内部 `exec "$PYTHON_BIN" "$COMFY_DIR/h3_launcher.py"`，自动按 `(8,6)` / `(8,9)` 选择后端）；`/system_stats` 就绪则幂等跳过；启动日志落 `/start.d/log/YYZS_qi_dong.log`。
- `stop_on_port` / `stop`：调用 `/workspace/guan_bi.sh`（`/proc` 四步清理 + 8188 LISTEN inode 反查，进程匹配严格限定 `main.py|h3_launcher.py`），**只清 8188**，不触碰 llama-server / strata / vllm；同节点多 ComfyUI 场景建议在 bundle 侧补充 pid 文件精确化。
- `is_running`：`/system_stats` + 8188 LISTEN + `h3_launcher.py` 三路并集。
- `start_diagnostics`：返回 `/start.d/log/YYZS_qi_dong.log` 尾部 40 行 + `h3-install-logs/install.log` 尾部 20 行 + `nvidia-smi` 摘要。
- `ready_budget_secs`：121.72GB 权重 + DynamicVRAM 流式装载，首次给 900s；`health_poll_slice_secs` 30s；`health_poll_hint`「ComfyUI 加载 FL2VA/Ref2VA/Qwen3-VL/VAE 中」。
- `probe_local` / `probe_ready` / `health_url`：保持 `/system_stats`，HTTP，`ApiKeyMode::None`，`supports_tls=false`。

### 4.2 模型模板：`crates/models/src/minimax_h3.rs`（新增）

```text
template: default
model_id: minimax-h3
engine: comfyui
alias: minimax-h3
# 优云智算专属基础镜像（CUDA 13.2 + PyTorch 2.13.0 + Python 3.12）
image_id: compshareImage-1t1vuerl80np
comfyui_port: 8188
comfyui_listen: 0.0.0.0
h3_duration: 5
h3_accept: false
# 引擎自管权重（bundle 内 10 必需 + 6 附加模型，支持同构 UPFS 双根复用）
model_provisioning: engine_managed
# 节点选择所需资源信息（权重外挂 UPFS，本地系统盘 100 GiB 足够）
resource_vram_bytes: 25769803776       # 24 GiB（RTX 3090）
resource_memory_bytes: 68719476736     # 64 GiB
resource_disk_bytes: 107374182400      # 100 GiB
```

- `ComfyUISchema::parse`：对 `model_provisioning: engine_managed` 的模板，返回 `ModelDeploySpec` 时不要求 `model:` / `repository:`，`download_url` 置空（或给 `ModelDeploySpec` 增 `engine_managed: bool` 默认 false 字段；属 models crate 内部扩展，不动框架）。
- `build.rs` 自动发现新模板，`cargo` 重编译即被 `mangosteen deploy` 识别。

### 4.3 指令层（CLI / API，零新增顶层命令）

```bash
# 3090 专属镜像一键复刻（5s 验收；本次唯一验证卡型）
mangosteen deploy minimax-h3 --gpu-model RTX3090 --accept --duration 5 --watch

# 复用已有 3090 实例；10s / 15s 验收
mangosteen deploy minimax-h3 --gpu-model RTX3090 --accept --duration 10 --watch
mangosteen deploy minimax-h3 --gpu-model RTX3090 --accept --duration 15 --watch

# 显式覆写镜像（一般无需，模板已锁定 compshareImage-1t1vuerl80np）
mangosteen deploy minimax-h3 --gpu-model RTX3090 --image compshareImage-1t1vuerl80np --accept --duration 5 --watch
```

- `crates/cli/src/commands/deploy.rs`：`ALLOWED` 增 `"duration"`、`"accept"`、`"image"`；解析 `--duration 5|10|15`、`--accept` 与 `--image <镜像ID>` 后覆盖模板正文中的 `h3_duration` / `h3_accept` / `image_id`，随现有 `config_template_text` 字段经 `POST /api/deploy` 传入网关——**`DeploymentRequest` 与 `CloudPlan` 结构体零改动**。
- `EngineDownloadParams.gpu_model` 与 `CloudPlan.gpu_model` 已存在，插件据此生成验收 `--tag 3090` / `4090`；后端路径由 `h3_launcher.py` 按 `torch.cuda.get_device_capability()` 自动决定，无需在指令层指定架构。
- 网关 `POST /api/deploy`、`GET /api/deployments/{id}`、`POST /api/deployments/{id}/start-service` 等现有端点行为保持不变。

### 4.4 媒体生成：7 作者工作流替换（网关 provider / proxy）

**封闭位置**：`crates/gateway/src/media/providers/comfyui.rs` + `crates/gateway/src/comfyui_proxy.rs`（符合军规二对媒体平台化的要求）。

7 个工作流由 bundle 内 `assets/workflows/` 在编译期一并内嵌（`crates/gateway/src/media/assets/workflows/`，与引擎 bundle 同源），provider 按 `ctx.model_id` / `GenerationRequest.workflow`（通用可选字段，provider 忽略不支持字段的既有契约）选择：

| # | 作者工作流 | 触发条件（model_id / workflow） | 时长入口 | 默认时长 |
|---:|---|---|---|---:|
| 1 | `H3文生_lora加速_Larryvrh.json` | 纯文生 / `h3-t2v` | `PrimitiveFloat(133).value` | 5s |
| 2 | `H3图生_lora加速_Larryvrh.json` | 单图生 / `h3-i2v` | `PrimitiveFloat(135).value` | 5s |
| 3 | `H3多参_lora加速_Larryvrh.json` | 首尾帧多参考 / `h3-ref2va` | `PrimitiveFloat(132).value` | 15s |
| 4 | `H3_Easy_仿即梦SD2.0提示词输入 .json` | 一站式 / `h3-easy` | `MiniMaxH3Easy(2).seconds` | 5s |
| 5 | `H3_文+图生视频_真实电影感lora_工作流.json` | 电影感 / `h3-cinematic` | `PrimitiveFloat(337).value` | 15s |
| 6 | `T8-H3加速lora-双时钟采样4步工作流.json` | T8 8步 / `h3-t8-8step` | `PrimitiveFloat(14).value` | 5s |
| 7 | `T8-双时钟l_lightx2v加速-图片比例自适应.json` | T8 4步 / `h3-t8-4step` | `PrimitiveFloat(14).value` | 10s |

**提交流程（与已验证 `acceptance/run_all_workflows.py` 等价）**：

1. `GET /object_info` → 按 `input_order` 将 UI JSON 转 API prompt（正确解析 `links[l1,l2]`、`mode=4` bypass、`widgets_values_named`、`COMFY_AUTOGROW_V3` 扁平键 `values.a`、输出节点反向可达剪枝、中文 COMBO 显示文案还原为内部枚举）。
2. **内存级时长归一化**：按 `req.duration_seconds` 改写时长控件为 `5.0 / 10.0 / 15.0`，帧数公式 `length = max(5, round(a*24)) + (5 - (max(5, round(a*24)) % 17))` → 124 / 243 / 362 帧 @24fps；磁盘工作流 JSON 零改动。
3. 注入 L1 控件：提示词、负向提示词、种子、首帧/尾帧（`stage_image` 上传 data URL 到 `/upload/image`）。步数、模型、LoRA、采样器与加速链路保持作者默认。
4. `POST /prompt` → 轮询 `/history/{id}` → `/view?filename=...&type=output` 下载成片；`ffprobe` 可校验 24fps + h264 + AAC 2ch。
5. `comfyui_proxy.rs` 保留 `decode_data_url` / `upload_image` / `submit_prompt` / `history_output_filename` / `http_get_local_bytes`，删除 4 个旧 `build_*_workflow*`。

---

## 五、兼容性隔离设计（llama.cpp / Strata / vLLM 零影响）

| 隔离维度 | 具体措施 | 受影响范围 |
|---|---|---|
| **进程与端口** | ComfyUI 仅 8188；`guan_bi.sh` 仅匹配 `main.py|h3_launcher.py` 与 8188 LISTEN inode；`stop_on_port` 按端口精确清理 | llama.cpp 8080、Strata 8080、vLLM 8000 均不受影响 |
| **Python 依赖** | 独立 venv `{workdir}/venv-h3`，`PYTHON_BIN` 显式传入 bundle；pip 不落系统 / miniconda base | vLLM 所在 Python 环境零污染；llama.cpp / Strata 为独立二进制，完全无关 |
| **系统层** | 不重装 NVIDIA 驱动与系统 CUDA，不改 `/usr/local/cuda`、`ld.so.conf`、全局 PATH | 三大框架的运行库不变 |
| **平台服务** | `PRESERVE_PLATFORM_SERVICES=1`，保留 `/entrypoint.sh`、supervisor 8888/8889、SSH/DNS | 平台既有服务不变 |
| **存储层** | 仅写 `/workspace/ComfyUI`、`/workspace/models`(+`MODELS_CACHE_ROOT`)、`/workspace/h3-install-logs` | 与 LLM 模型目录、台账分离 |
| **框架代码层** | `core` / `orchestration` / `provider` / `cli` 的引擎逻辑零改动；`EnginePlugin` trait 不新增方法；三大插件与 9 个 LLM 模板文件零改动 | 架构守护 C1~C13 全部保持通过 |
| **台账与配置** | 保留 `EngineId::ComfyUI`、`LEGACY_BOOTSTRAP`、`media.provider="comfyui"`；旧部署记录仍可查询与停止 | 历史部署不崩 |

---

## 六、3090 / 4090 双卡行为矩阵

| 卡型 | 后端路径（h3_launcher.py 自动判定） | 关键参数 | 5s / 10s / 15s |
|---|---|---|---|
| RTX 3090 (sm_86 `(8,6)`) | `disable_backend("cuda")` → `set_backend_priority(["triton","eager"])`, `--enable-triton-backend`, dense fallback | `expandable_segments:True`、`--vram-headroom 3`、GPU VAE；不装 sm89 专用 sageattention | 5s 已 7/7 闭环；10s/15s 由 triton 修复消除 OOM，可按 `--duration` 全量执行 |
| RTX 4090 (sm_89 `(8,9)`) | CUDA backend 保持启用，全速 `sol_attn` + xformers/SDPA | 无需降级参数 | 同一 bundle、同一指令，性能复核 |

---

## 七、分阶段实施与验收门禁

| 阶段 | 动作 | 验收标准 |
|---|---|---|
| P0 基线快照 | `git tag pre-h3-replica`；备份 `Documents` 下待删 9 个文件 | 备份校验成功，可一键回滚 |
| P1 删除旧集成 | 执行 §三 删除清单 | `git grep` 无旧模板/旧 `build_*_workflow*` 残留 |
| P2 引擎载荷 | 内嵌 `deploy-bundle.tar.gz`（SHA256 固化）；新增 `comfyui_bundle.rs`，重写 `comfyui.rs` | `cargo test -p mangosteen-engine` 全绿；单文件 ≤1500 行、函数 ≤5 入参 |
| P3 模型模板 | 新增 `minimax_h3.rs`，更新 `ComfyUISchema` | `mangosteen models` 可见 `minimax-h3`；其他模板测试全绿 |
| P4 媒体 7 工作流 | 重写 `media/providers/comfyui.rs` 与 `comfyui_proxy.rs`；内嵌 7 作者工作流 | UI→API 转换 + 5/10/15s dry-run 单测全绿；handler/router 零 ComfyUI 字面量 |
| P5 指令透传 | `deploy.rs` 增 `duration`/`accept` 并覆盖模板正文 | `mangosteen deploy minimax-h3 --gpu-model RTX3090 --accept --duration 5 --watch` 解析正确 |
| P6 门禁与真机 | 执行三道门禁 + 3090/4090 真机 | `cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace` 全绿；3090 5s 7/7 出片 24fps+h264+AAC2ch；llama.cpp/Strata/vLLM 既有单测全绿 |

---

## 八、风险与回退

| 风险 | 缓解 / 回退 |
|---|---|
| 6MB bundle 内嵌增大二进制、SSH 上传慢 | base64 分块 + SHA256 校验 + 幂等短路；仅在首次部署上传 |
| 基础镜像 torch 2.13+cu132 与 `comfy_kitchen` ABI 冲突 | bundle 的 `01_preflight.sh` 自动 A/B 方案（独立 venv `2.9.1+cu130`），不动基础层 |
| 同构 UPFS 只读共享库与缺失 LoRA 断链 | `find_shared_model` + `MODELS_CACHE_ROOT` 显式源软链（已实测修复） |
| 8188 不对公网放行（仅 21/22/23） | 必须通过 23 端口做 SSH 本地端口映射访问，见 §十；服务本机 200、监听 `0.0.0.0:8188` 已验证 |
| 旧台账/配置引用已删除模型 ID | 保留 `EngineId::ComfyUI` 与 provider id，停止/查询链路不受影响；部署时提示迁移 |
| UI→API 转换与作者工作流偏差 | 复用 `acceptance/run_all_workflows.py` 已验证算法并补 dry-run 单测；磁盘 JSON 零改动 |
| 删除操作风险 | 仅按 §三 清单、先备份后回收站、分批 ≤10 文件并逐批校验；用户确认前不执行 |

---

## 九、落地状态与执行前提

P0 基线备份、P1 旧集成清理、P2~P5 新代码已全部落地；`cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace` 全绿（含 layering C1~C13 与 llama.cpp / Strata / vLLM 全部既有单测）。

1. **P1 旧集成清理已完成**：用户确认后，§三 清单的 5 个旧文档/旧模板文件已按「备份校验 → 分 2 批 → 逐批校验」移入 macOS 废纸篓 `~/.Trash/mangosteen-h3-old-20261224/`；基线备份保留于 `/Users/zhuzhichao/WorkBuddy/2026-12-23-09-02-28/mangosteen-backup/`（572 MB tar + 61 KB 工作区 diff），可从两处恢复。全库扫描确认无旧模型 ID、旧 `build_*_workflow*` 与旧安装常量残留。
2. **P6 真机验证范围（用户裁决）**：**仅使用 RTX 3090 显卡验证**，基础镜像锁定为优云智算 `compshareImage-1t1vuerl80np`（预装 CUDA 13.2 + PyTorch 2.13.0 + Python 3.12），**不得回落到平台默认镜像 `compshareImage-1t4xyz67cfmh`**（该镜像缺 torch，V0 门禁失败）；4090 仅保留代码适配，不做本次真机验证。
3. **镜像差异化处理（四层贯通，已落地）**：
   - `crates/models/src/minimax_h3.rs` 模板声明 `image_id: compshareImage-1t1vuerl80np`；
   - `ComfyUISchema::parse` 解析模板 `image_id:` → `ModelDeploySpec.image_id` → `CloudPlan.requested_image_id` → `ProviderDriver::create_with_image`；
   - `crates/cli/src/commands/deploy.rs` 新增 `--image <镜像ID>` 覆写模板镜像（优先级 CLI > 模板 > 配置 > 驱动默认）；
   - `find_reusable_instance(requested_gpu, requested_image)` 在自动复用停机实例时**校验镜像一致**，跳过镜像不匹配的旧实例，避免把 ComfyUI 挂到缺 torch 的机器上；用户显式 `--reuse-instance` 仍严格按 ID 复用。
4. **bundle 真机修复（3090 实测驱动）**：
   - `lib/03_comfy_nodes.sh` 的 `pip_install_plugin_reqs`：`grep -vE` 在全行被过滤时返回 1（`Nvidia_RTX_Nodes_ComfyUI/requirements.txt` 仅 `nvidia-vfx>=0.2`），`set -e` 下静默中断；补 `|| true`；
   - `git_clone_pin` 全部 git 调用加 `-c safe.directory="$dst"`，解决 root/deploy 交替执行时的 dubious ownership；
   - `comfyui_bundle.rs` 安装收尾无条件 `chown -R <ssh_user>`，统一属主；
   - `ComfyUISchema` 与 `--image` 联动，镜像与验收单测全绿。
5. **入口指令（3090 定稿）**：`mangosteen deploy minimax-h3 --gpu-model RTX3090 --accept --duration 5 --watch`。
6. **远端执行模式**：安装与 7 工作流验收改为「远端 setsid 后台执行 + 短 SSH 会话轮询」，避免长 SSH 会话被平台 NAT 掐断，同时保留编排层 30s 心跳。
7. **重启自启接管（真机验证驱动）**：优云智算 `/entrypoint.sh` 开机执行 `/start.d/YYZS_qi_dong.sh`，旧脚本硬编码 `/workspace/ComfyUI`，导致托管部署重启后旧实例抢占 8188、验收打到旧进程（`output` 路径错位 + `execution_error`）。修复已纳入 bundle 与部署流程：
   - `lib/config.sh` 新增 `PLATFORM_START_D=/start.d`；`lib/05_services.sh` 在 `PRESERVE_PLATFORM_SERVICES=1` 且 `START_D != PLATFORM_START_D` 时把指向本 workdir 的 `qi_dong.sh` 同步安装到 `/start.d/YYZS_qi_dong.sh`；
   - `qi_dong.sh` 启动前调用 `guan_bi.sh` 精确清理 8188 上的旧 ComfyUI，保证本 workdir 实例独占端口；
   - `comfyui_bundle.rs::install_platform_autostart_command` 在 `run_install` 中固化自启接管与断言；`comfyui.rs::start/is_running` 按 `{workdir}/ComfyUI/h3_launcher.py` 判活并先清旧端口；
   - `lib/06_check.sh` 增加平台自启指向一致性校验。
8. **端口与提权一致性（重启自启验证连带修复）**：
   - `EngineCapabilities` 新增 `fixed_port: Option<u16>`，ComfyUI descriptor 声明 `Some(8188)`；`crates/orchestration/src/deploy.rs` 与 `provision_download.rs` 在分配/复用端口对后统一按 `engine_capabilities(engine).fixed_port` 固化远端端口，消除通用 `8080+N`（如 8082）与 bundle/作者工作流/验收脚本固定 8188 的错位，且编排主链路不含引擎字面量（C3 门禁通过）；
   - `comfyui.rs` 的 `start` / `stop_on_port` 改用 `comfyui_bundle::run_remote_command`（有提权凭据时经 `su`），使 deploy 密钥登录也能清理平台 root 启动的旧 ComfyUI；`is_running` 按 `{workdir}/ComfyUI/h3_launcher.py` 精确认活。
   - **重启自启实测通过**：`mangosteen cloud instances stop/start compshare/uhost-1z9qal3farly` 后不执行任何部署命令，1 分半内 `/start.d/YYZS_qi_dong.sh` 自动拉起 `/home/deploy/mangosteen/ComfyUI/h3_launcher.py --port 8188`，`127.0.0.1:8188/system_stats` 返回 200，`/start.d/log/YYZS_qi_dong.log` 出现 `To see the GUI go to: http://0.0.0.0:8188`。
   - **一半工作流验证（用户裁决）**：重启后的同一实例执行 5s 归一化前 4/7 条作者工作流，`acceptance-report-3090.md` 记录 **4/4 通过**，全部 5.17s / 24fps / h264 + AAC 2ch，全局峰值显存 20.33 GiB，耗时 207.17~288.2s；剩余 3 条未执行（按用户「只需完成一半」裁决）。

---

## 十、本地访问与端口映射（已集成进部署流程 · 远端仅放行 21/22/23）

远端节点仅开放 21/22/23 端口，ComfyUI 的 `8188` **不对公网开放**，因此不能直接用 `http://<公网IP>:8188/` 访问。部署流程复用 mangosteen 既有的 SSH 隧道机制，经 23 端口把**台账本地端口 11437 → 远端 8188** 自动映射并交由常驻网关持有。

**当前实例**：`compshare/uhost-1z9qal3farly` · `117.50.178.245:23` · 登录用户 `deploy` · 密钥 `~/.ssh/mangosteen_ed25519`

### 10.1 部署成功后的自动映射链路（与主流程一致）

| 步骤 | 代码位置 | 动作 |
|---|---|---|
| 1 台账端口 | `orchestration/deploy.rs`、`provision_download.rs` | 本地端口由网关端口池分配（当前 `11437`），远端端口由引擎能力表 `fixed_port` 固定为 `8188` |
| 2 严格建隧道 | `orchestration/provision_commit.rs::ensure_tunnel_to` | 远端引擎就绪后按台账 `local_port` 关闭惰性隧道并严格重建、`/system_stats` 健康检查 |
| 3 网关接管 | `cli/commands/deploy.rs::ensure_gateway_running` → `POST /api/deployments/{id}/restore-tunnel` | 部署成功即通知常驻网关重建并持有隧道；CLI 退出后本地映射依然有效 |
| 4 网关持有 | `orchestration/lifecycle_core.rs::restore_deployment_tunnel` / `establish_tunnel_for` → `provider/orchestrator_impl.rs::establish_tunnel` | 复用 `TunnelSpec` 与 `ensure_key_target_with_engine` 密钥认证，只绑 `127.0.0.1`，经 SSH 23 转发到远端 8188；`ComfyUIEngine::probe_local` 以 `/system_stats` 判定 active |
| 5 启动自恢复 | `gateway/http/server.rs::restore_deployment_tunnels` | 网关重启时按台账自动恢复所有 ready 部署的隧道 |
| 6 结果展示 | `cli/commands/deploy.rs::print_deploy_result_full` | 打印 `ComfyUI 本地访问：http://127.0.0.1:<local_port>/` |

关键修复（本次真机暴露）：`notify_gateway_restore_tunnel` 过去把网关的 `502` 也当作成功打印「隧道已交由网关节扭持有」。现严格校验 2xx 状态并回显网关错误体；遇到旧版常驻网关解析不了 `comfyui` 台账时，明确提示执行 `mangosteen ui restart`，不再误报。

### 10.2 本地访问入口（台账端口）

| 用途 | 地址 |
|---|---|
| ComfyUI Web UI | `http://127.0.0.1:11437/` |
| 健康检查 | `http://127.0.0.1:11437/system_stats` |
| 队列状态 | `http://127.0.0.1:11437/queue` |
| API 提交 | `http://127.0.0.1:11437/prompt` |

验证映射与后端实例：

```bash
curl -sS http://127.0.0.1:11437/system_stats | python3 -c \
  "import sys,json; d=json.load(sys.stdin); print(d['system']['comfyui_version'], [(x['name'], x['vram_total']//2**30) for x in d['devices']])"
# 预期输出：0.47.0 [('cuda:0 NVIDIA GeForce RTX 3090 : native', 23)]
```

### 10.3 真机验证与应急手段

- **自动映射实测通过**：`mangosteen ui restart` 加载新二进制后，`restore_deployment_tunnels` 自动建立 `ssh` 进程（外连 `117.50.178.245:23`、本机监听 `127.0.0.1:11437`），`http://127.0.0.1:11437/` 与 `/system_stats` 均返回 200，后端为 ComfyUI `0.47.0` / PyTorch `2.13.0+cu132` / RTX 3090（23 GiB）；`mangosteen status` 显示 `ready/active/就绪`。
- **安全边界**：本地映射只绑定 `127.0.0.1`，不对外暴露，符合「仅 21/22/23 入站」；远端 ComfyUI 监听 `0.0.0.0:8188`，仅经 SSH 隧道转发，不依赖公网安全组放行。
- **应急手工映射**（仅当网关异常、自动映射失效时临时使用；节点 IP 可从 `mangosteen cloud instances list` 的 `ssh_target` 获取）：

```bash
ssh -p 23 -N \
  -L 127.0.0.1:11437:127.0.0.1:8188 \
  -i ~/.ssh/mangosteen_ed25519 \
  -o ExitOnForwardFailure=yes \
  -o ServerAliveInterval=30 -o ServerAliveCountMax=3 \
  deploy@117.50.178.245
```
