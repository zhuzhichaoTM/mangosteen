# 巨型文件内聚性重构与代码坏味道军规 —— 分析方案（评审稿）

> 日期：2026-12-09　｜　状态：**待评审，暂不执行**
> 关联：`docs/ARCH-REVIEW-RULES-2026-12-08.md` 问题 5（P1 巨型文件内聚性）
> 目标：治理巨型文件、建立防腐化军规，把"文件规模 / 函数入参"纳入自动化门禁

---

## 〇、给评审者的三个决策点（请优先拍板）

本方案的所有执行动作都依赖以下三项决策。**请逐项选择后再进入执行阶段。**

| # | 决策点 | 选项 A（推荐） | 选项 B | 影响 |
|---|--------|---------------|--------|------|
| D1 | 军规统计口径 | **生产代码行数**（剥离 `#[cfg(test)] mod` 后）≤ 1500 | 物理行数（含测试）≤ 1500 | A 需拆分 8 个文件；B 需拆分 14 个文件（多出 6 个纯测试占比高的文件），且要把测试外迁 |
| D2 | 函数入参阈值 | **≤ 5**（排除 `self`/`&self`/`&mut self`） | ≤ 6（放宽，仅 8 处需改） | 决定参数对象改造范围（20 处 vs 8 处） |
| D3 | 守护违规级别 | **硬门禁**（CI 直接 fail，与现有 C1–C10 同级） | 软告警（仅打印，不 fail） | 硬门禁才能真正防腐化，但要求存量一次性清零 |

**我的专业建议：D1=A、D2=A、D3=A**，理由见 §1.3、§2.2、§3.3。若你选择不同组合，下面 §4 的拆分清单和 §5 的参数对象清单需相应调整。

---

## 一、现状量化

### 1.1 文件规模（全仓 `crates/*/src/**/*.rs`，按物理行数降序）

采用"掩码解析"（剥离字符串/注释内容后做括号平衡，避免 shell 字符串里的 `{` 干扰），精确区分生产代码与测试代码：

| 文件 | 物理行数 | 生产代码行数 | 生产代码超标(>1500) |
|------|---------:|-------------:|:---:|
| `provider/src/orchestrator.rs` | 3942 | **3062** | ✅ |
| `platform/src/remote.rs` | 3714 | **2672** | ✅ |
| `orchestration/src/lifecycle.rs` | 3116 | **2684** | ✅ |
| `models/src/lib.rs` | 2504 | **2504** | ✅ |
| `orchestration/src/provision.rs` | 2324 | **2174** | ✅ |
| `provider/src/compshare/driver.rs` | 2226 | 1138 | — |
| `engine/src/llama_cpp.rs` | 1912 | 1411 | — |
| `provider/src/compshare/capacity.rs` | 1766 | 871 | — |
| `core/src/config.rs` | 1732 | **1732** | ✅ |
| `provider/src/compshare/model.rs` | 1636 | **1636** | ✅ |
| `core/src/download.rs` | 1608 | 1376 | — |
| `provider/src/compshare/client.rs` | 1589 | **1589** | ✅ |
| `gateway/src/protocol.rs` | 1548 | 1069 | — |
| `provider/src/net.rs` | 1524 | 943 | — |

- 物理行数 > 1500 的文件：**14 个**
- 生产代码 > 1500 的文件：**8 个**（前表✅项）

### 1.2 函数入参 > 5（排除 self 接收者，共 20 处 / 13 个文件）

| 文件 | 函数 | 入参数 | 调用面 | 改造难度 |
|------|------|-------:|-------:|:---:|
| `gateway/src/pull_worker.rs` | `spawn` | 8 | 3 | 中 |
| `provider/compshare/mapping.rs` | `to_available_spec` | 7 | 5 | 低 |
| `platform/src/remote.rs` | `download_single_url` | 8 | 2 | 中 |
| `platform/src/remote.rs` | `download_model_remote_with_progress` | 8 | 2 | 中 |
| `orchestration/src/provision.rs` | `prepare_cloud` | 7 | 1 | 中 |
| `orchestration/src/provision.rs` | `prepare_device_node` | 6 | 1 | 中 |
| `engine/src/node.rs` | `install_engine` | 7 | 1 | 中 |
| `engine/src/node.rs` | `ensure_engine_binary` | 7 | 1 | 中 |
| `platform/src/remote.rs` | `http_with_key_full` | 6 | 3 | 低 |
| `orchestration/src/runtime.rs` | `new` | 6 | **15** | **高**（构造函数，调用面广） |
| `gateway/src/openai.rs` | `single` | 6 | 2 | 低 |
| `gateway/http/upstream.rs` | `http_post_json_with_key_tls` | 6 | 2 | 低 |
| `engine/src/vllm.rs` | `download_engine` | 6 | 1 | **高**（trait 方法，牵动 4 个实现） |
| `engine/src/strata.rs` | `download_engine` | 6 | 1 | 同上 |
| `engine/src/plugin.rs` | `probe_https_local` | 6 | 2 | 低 |
| `engine/src/plugin.rs` | `download_engine`（trait 定义） | 6 | 1 | 同上 |
| `engine/src/llama_cpp.rs` | `ensure_llama_server_with_progress` | 6 | 1 | 中 |
| `engine/src/llama_cpp.rs` | `download_engine` | 6 | 1 | 同上 |
| `cli/commands/connect.rs` | `write_workbuddy_config` | 6 | 9 | 中 |
| `cli/commands/connect.rs` | `write_claude_config` | 6 | 8 | 中 |

> 注：`download_engine` 是 `EnginePlugin` trait 方法，签名改一处会牵动 4 个引擎实现 + trait 调用点，需作为一组统一设计。

### 1.3 口径建议（对应 D1）

**推荐"生产代码行数"口径**，理由：
1. "巨型文件内聚性"关注的生产逻辑职责混杂，测试密集不等于内聚性差；Rust 惯例就是把单元测试放在同文件尾部，强制外迁反而降低可读性与重构意愿。
2. 工作量从 14 个文件降到 8 个，风险面显著收窄，符合"渐进式优化"既有纪律。
3. 现有 `layering.rs::strip_test_modules()` 已提供成熟剥离逻辑（C1–C10 在用），可直接复用；但需注意它对含 shell 字符串的 `remote.rs` 会误判——**执行时需先把该函数升级为"掩码后再括号平衡"的健壮版本**（见 §4.3）。

若选 D1=B（物理行数），则 §4.1 清单追加 6 个文件，且需将这 6 个文件的测试模块外迁到同目录 `xxx_test.rs` 并用 `#[path]` 挂载，工作量约翻倍。

---

## 二、军规设计

### 2.1 新增军规十一：代码规模与坏味道防治

建议在 `docs/RULES.md` 追加第十一条，正文草案：

> **军规十一：代码规模受控，禁止腐化**
>
> 1. 单文件**生产代码**（剥离 `#[cfg(test)] mod` 后）不得超过 **1500 行**；测试代码不计入，但测试模块必须与生产逻辑保持主题内聚。
> 2. 单个函数入参不得超过 **5 个**（`self` / `&self` / `&mut self` 不计入）；超出必须用参数对象（`XxxParams` / `XxxOptions` 结构体）封装，禁止用元组或 `HashMap<String, Value>` 变相绕过。
> 3. 新增文件/函数在建库时即受门禁约束，存量违规须在评审通过后清零，不得新增例外。
> 4. 由 `code_quality.rs` 的 `C11`（文件规模）、`C12`（函数入参）守护，与 C1–C10 同为 CI 硬门禁。

### 2.2 阈值选择理由（对应 D2）

- **5 个入参**是业界通用经验值（如 Google Java Style、SONAR 默认阈值）：超过 5 个参数，调用点可读性急剧下降且易出现参数顺序错误。
- 放宽到 6 虽只改 8 处，但会把 `Runtime::new`、`download_engine` 等高影响函数留在违规区，军规失去意义。**推荐坚持 5**。

### 2.3 守护级别（对应 D3）

**推荐硬门禁**：软告警无法阻止腐化。存量 19 处 + 8 文件清零后，CI 即可长期保持绿；一次性成本换取持续保障。

---

## 三、修改措施

### 3.1 巨型文件拆分映射（D1=A 时 8 个文件）

拆分遵循三条原则：
- **职责单一**：每个子模块只承载一类内聚职责。
- **API 兼容**：原模块的 `pub` 项在 `mod.rs` 用 `pub use` 重新导出，外部 `crate::xxx::Type` 路径不变。
- **可独立验证**：每拆一个子模块即 `cargo check`，问题局部化。

**① `provider/src/orchestrator.rs`（生产 3062 → 拆为 7 个文件）**

| 目标文件 | 承载内容 |
|---------|---------|
| `orchestrator/mod.rs` | `CloudOrchestrator` 核心字段 + `new`/`registry`/`config` 等 accessor + 统一 re-export |
| `orchestrator/candidates.rs` | `CreateCandidate`、`collect_candidates`、`rank`、`pick`、`cheapest`、`prefer_requested_spec` |
| `orchestrator/create.rs` | `create_cheapest`、`create_first_running*`、`wait_until_running`、`create_first_running_with_image` |
| `orchestrator/ssh_bootstrap.rs` | `bootstrap_deploy_target`、`run_ssh_keyscan`、`pin_known_hosts`、`merge_known_hosts`、`sshd_harden_cmd`、`harden_sshd_after_node_config`、`configure_existing_ssh_access`、`prepare_node_environment` |
| `orchestrator/credentials.rs` | `deploy_key_target`、`root_key_target*`、`vendor_password_target`、`get_login_root_credential`、`restore_login_credential`、`verify_ssh_password`、`ssh_auth_mode_label` |
| `orchestrator/tunnel.rs` | `service_target`、`establish_tunnel`、`tunnel_spec_for`、`force_reboot_if_unreachable`、`wait_until_running_on`、`ensure_key_target*` |
| `orchestrator/retry.rs` | `is_retryable*`、`stop_with_retry`、`vendor_code_is`、`augment_with_cleanup`、`describe_bootstrap_error` |
| `orchestrator/instance.rs` | `teardown`、`destroy_instance`、`instance_state`、`power_off/on`、`find_instance_by_id`、`find_reusable_instance`、`list_instances`、`instance_metrics`、`ProvisionedResources` |

**② `platform/src/remote.rs`（生产 2672 → 拆为 5 个文件）**

| 目标文件 | 承载内容 |
|---------|---------|
| `remote/mod.rs` | 统一 re-export + 模块说明 |
| `remote/http.rs` | `HttpReply`、`http*`、`wait_http_ready*`、`url_host_port`、`url_path`、`is_loopback_host` |
| `remote/ssh_exec.rs` | `SshTarget` 定义与 `impl`、`ssh_exec*`、`ssh_probe`、`ssh_key_auth_ok`、`has_gpu_processes`、`scp_upload`、`SshFailure`、`is_transient_network_*` |
| `remote/download.rs` | `download_model_remote*`、`download_single_url`、`build_download_script*`、`candidate_urls`、`write_command`、`remote_download_completed` |
| `remote/inspect.rs` | `remote_gpu_*`、`remote_file_*`、`remote_http_content_length`、`confirm_remote_reachable`、`listening_probe`、`port_from_args`、`clean_model_download_artifacts`、`ensure_node_download_dependencies` |
| `remote/keys.rs` | `authorized_keys_append_cmd`、`ssh_home_dir`、`default_identity_key`、`ensure_identity_key`、`install_ssh_copy_id`、`shell_quote` |

> ⚠️ 注意：`remote` 与既有 `platform/src/ssh.rs` 存在职责重叠边界，拆分时仅搬运 `remote.rs` 内代码，不动 `ssh.rs`，避免扩大范围。

**③ `orchestration/src/lifecycle.rs`（生产 2684 → 拆为 6 个文件）**

| 目标文件 | 承载内容 |
|---------|---------|
| `lifecycle/mod.rs` | `impl Orchestrator` 入口声明 + re-export |
| `lifecycle/tunnel.rs` | `restore_deployment_tunnels*`、`establish_tunnel_for`、`mark_deployment_lost`、`query_instance_state`、`tunnel_target_for` |
| `lifecycle/unload.rs` | `unload`、`node_key`、`node_is_running`、`state_means_running`、`device_target_for` |
| `lifecycle/stop.rs` | `stop`、`stop_service*`、`stop_shared_instance_service`、`stop_all`、`close_tunnel_for`、`other_deployments_on_instance`、`filter_other_deployments_on_instance` |
| `lifecycle/start.rs` | `start_service`、`start_service_with_progress`、`finish_start`、`vendor_wait_target` |
| `lifecycle/destroy.rs` | `destroy_instances_bound_to_device`、`purge_model_deployments`、`abort_deployment`、`mark_instance_lost`、`invalidate_deployment`、`reap_timed_out_provisioning`、`shutdown` |
| `lifecycle/state.rs` | `update_run_status*`、`refresh_deployment_mapping`、`InstanceRef` |

**④ `orchestration/src/provision.rs`（生产 2174 → 拆为 4 个文件）**
按 `prepare_cloud` / 实例启动 / 配置注入 / 日志与回滚 四组职责拆分，目标文件 `provision/mod.rs`、`provision/cloud.rs`、`provision/bootstrap.rs`、`provision/rollback.rs`。

**⑤ `models/src/lib.rs`（生产 2504）**
此文件主要是声明式模板数据与发现逻辑，按模板类别拆为 `models/templates/*.rs` + `models/discovery.rs` + `models/spec.rs`，`lib.rs` 仅保留 re-export。

**⑥ `core/src/config.rs`（生产 1732 → 拆为 3 个文件）**
`config/mod.rs`（配置结构 + 序列化）、`config/engine.rs`（`InferenceEngine` 枚举 + 能力表 + URL 表）、`config/validate.rs`（校验逻辑）。**顺带缓解任务1指出的"上帝模块"问题。**

**⑦ `provider/src/compshare/model.rs`（生产 1636 → 拆为 2 个文件）**
按数据结构定义 / 转换逻辑拆为 `model/mod.rs` + `model/convert.rs`。

**⑧ `provider/src/compshare/client.rs`（生产 1589 → 拆为 2 个文件）**
按请求构造 / 响应处理拆为 `client/mod.rs` + `client/request.rs`。

### 3.2 函数入参参数对象改造（19 处）

统一手法：为入参 ≥ 6 的函数定义 `XxxParams { ... }` 结构体，函数签名降为 `fn f(params: XxxParams)` 或 `fn f(&self, params: XxxParams)`。分组执行：

| 组 | 函数 | 参数对象 | 备注 |
|----|------|---------|------|
| G1 | `Runtime::new` | `RuntimeBuildParams` | **调用面 15 处**，优先做且单独验证 |
| G2 | `EnginePlugin::download_engine` + 4 实现 | `EngineDownloadParams` | trait 签名统一改，牵动 `plugin.rs`/`llama_cpp.rs`/`vllm.rs`/`strata.rs` |
| G3 | `remote.rs` 的 `download_single_url` / `download_model_remote_with_progress` / `http_with_key_full` | `RemoteDownloadParams` / `HttpOptions` | 与 §3.1② 的 `remote` 拆分同批做，避免重复改 |
| G4 | `engine/node.rs` 的 `install_engine` / `ensure_engine_binary` | `EngineInstallParams` | 与 G2 协同 |
| G5 | `connect.rs` 的 `write_workbuddy_config` / `write_claude_config` | `WriteConfigParams` | 调用面 9/8 处 |
| G6 | 其余 9 处（`spawn` / `to_available_spec` / `prepare_cloud` / `single` / `http_post_json_with_key_tls` / `probe_https_local` / `ensure_llama_server_with_progress`） | 各自定义 Params | 低风险，批量做 |

> 降级方案：若评审认为 G1/G2 影响面过大，可暂缓并登记为"已知例外清单"，但 D3=硬门禁时需在清单中显式豁免（不推荐）。

### 3.3 守护测试实现（`crates/cli/tests/code_quality.rs`，新增）

| 守护 | 检查内容 | 实现要点 |
|------|---------|---------|
| `C11_file_size_within_limit` | 遍历 `crates/*/src/**/*.rs`，生产代码行数 ≤ 1500 | 复用并**升级** `strip_test_modules`：先掩码字符串/注释内容，再括号平衡；统计剥离后行数 |
| `C12_function_param_count_within_limit` | 所有 `fn` 签名入参 ≤ 5 | 用掩码后的源码定位 `fn name(...)`，按括号深度切分参数，排除 `self`/`&self`/`&mut self`；泛型 `<T>` 与闭包 `Fn(...)` 内的逗号不计 |
| `C13_comment_stripper_robustness`（自测） | 验证掩码逻辑对含 shell 字符串 / 嵌套泛型 / 多行签名的文件不误判 | 防止守护自身成为新的腐化源 |

> C11/C12 与现有 C1–C10 同文件还是独立文件？**建议独立 `code_quality.rs`**：职责分离，且 `layering.rs` 已 1585 行，再塞入会让它自己成为"巨型文件"（讽刺且违背军规精神）。

---

## 四、执行阶段计划（评审通过后）

| 阶段 | 内容 | 验证 | 风险 |
|------|------|------|------|
| P0 | 升级 `strip_test_modules` 掩码逻辑；新建 `code_quality.rs` 写 C11/C12/C13；先提交让存量违规**红灯**，证明守护有效 | layering + code_quality 测试运行 | 低 |
| P1 | 修 19 处函数入参（按 G1→G6 顺序，每组单独 `cargo check`） | `cargo check --workspace` | 中（G1/G2 调用面广） |
| P2 | 拆分 3 个点名巨型文件（orchestrator → remote → lifecycle），每个拆完跑对应 crate 测试 | 分 crate `cargo test` | **高** |
| P3 | 拆分剩余 5 个生产代码超标文件 | 分 crate `cargo test` | 中 |
| P4 | 更新 `RULES.md` 军规十一 + 附录；更新 `ARCH-REVIEW-RULES` 问题 5 状态为已解决 | 文档一致性检查 | 低 |
| P5 | 全量门禁：fmt / clippy `-D warnings` / layering / code_quality / 分 crate test / 全量 test | 全绿 | 中（端口冲突偶发，已知） |

**回滚策略**：每个阶段结束是一个可提交的原子单元；P2/P3 的每个文件拆分独立提交，出问题可单文件 `git revert`。

---

## 五、风险与规避

| 风险 | 说明 | 规避 |
|------|------|------|
| 拆分引入行为变化 | 搬运代码时漏改路径 / 可见性 | `pub use` 保持 API 不变；每子模块 check + 对应 crate test |
| 守护误判 | `strip_test_modules` 对 shell 字符串误判（已实测 `remote.rs` 有问题） | P0 先升级掩码逻辑，C13 自测守护本身 |
| trait 方法改动涟漪 | `download_engine` 牵动 4 实现 | G2 一组内统一改，单独验证 |
| 测试端口冲突 | 已知 `net::tests` 固定端口 23680 | 属存量偶发，不在本次范围；若 P5 遇偶发失败，单独重跑确认 |
| 军规过严导致绕过 | `HashMap<String, Value>` 参数变相绕过 | 军规十一第 2 条明令禁止，code_quality C12 检测 |

---

## 六、验收标准

1. `crates/cli/tests/code_quality.rs` 的 C11/C12/C13 全绿，且 C11/C12 为 CI 硬门禁。
2. 全仓 8 个生产代码超标文件降至 ≤ 1500 行（D1=B 时为 14 个）。
3. 20 处函数入参（D2=A）全部 ≤ 5。
4. `docs/RULES.md` 新增军规十一，附录注明日期与案例。
5. `cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets -- -D warnings`、分 crate 测试、全量测试全绿。
6. 无公共 API 破坏：所有原有 `pub` 路径通过 `pub use` 保持兼容。

---

**请评审以上方案，并明确 D1 / D2 / D3 三项决策。收到确认后我再进入执行阶段（P0 → P5）。**
