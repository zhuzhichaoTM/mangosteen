# 闲置算力自动止损（Idle Cost Guard）设计方案

> 目标：杜绝「部署完大模型、用完后忘记关节点」造成的持续计费。
> 默认策略：**最后一次真实业务使用之后约 10 分钟内检测并关闭闲置模型**（可配、可临时延期）。
> 基线代码：v0.2.6 / `main` 分支，遵循 `docs/RULES.md` 11 条军规与 `docs/COMMANDS.md` 操作约定。
> 架构原则：**监控域逻辑全部收敛到 `crates/core/src/monitor.rs` 单一模块，其它层只做单点接线，禁止零散修改。**

---

## 一、问题定义与现状基线

### 1.1 故障链路

```text
deploy 成功 → 云端实例 Running（按量计费） → 用户使用一段时间后离开
  → 本地网关/CLI 可能仍在、也可能已退出；笔记本可能休眠
  → 无人调用 stop / cloud instances stop
  → 云端实例 7×24 运行，持续扣费（数小时 ~ 数天）
```

根因不是「没有检测到 GPU 空闲」，而是**缺少一个不依赖用户记忆、也不依赖本地进程存活的计费终止保证**。

### 1.2 仓库里已经具备的能力（可复用，勿重复造轮子）

| 能力 | 落点 | 现状 |
|---|---|---|
| 网关后台探测线程 | `crates/gateway/src/http/server.rs::with_runtime_probe()`、`runprobe.rs`（5s 本地隧道 `/health`）、`deploywatch.rs`（30s `provisioning` 超时回收） | 已有成熟的后台维护线程范式，可并列新增 `idlewatch` |
| 安全停机全链路 | `crates/orchestration/src/lifecycle_stop.rs::Orchestrator::stop()` | 已含：停远端进程 → 关隧道 → 同实例其它活跃部署与端口占用保护 → `power_off` → 台账改 `Stopped`；`stop_service()` 只停进程保留实例 |
| 远端 GPU 进程检测 | `crates/platform/src/remote_ssh.rs::has_gpu_processes()`；`lifecycle_unload.rs` 已用它判断「无其他进程才关实例」 | 仅查 `nvidia-smi --query-compute-apps=pid` 进程数，非算力利用率 |
| 厂商定时关机 | `crates/provider/src/compshare/driver.rs::schedule_stop()` / `cancel_scheduled_stop()`、`client.rs::update_stop_scheduler()` / `delete_stop_scheduler()` | **已实现但从未被业务链路调用**（仅单测覆盖）；厂商要求目标时间 ≥ 当前 + 300s，且接口必须带 `ProjectId`（驱动已缓存） |
| 按量计费默认 | `crates/provider/src/compshare/config.rs` 默认 `Postpay`（关机不收费，避免包月闲置） | 满足止损前提；关机保留磁盘/权重，配合 `auto_reuse_stopped_instance=true` 二次部署可快速复用 |
| 防限频教训 | `server.rs::with_cloud_monitor()` 注释：旧 `sshmon` 20s 无限 describe 触发厂商 226619 限频，已删除 | 新设计严禁高频轮询厂商 API |
| 状态台账 | `crates/core/src/state.rs`：状态 `planned / provisioning / ready / stopped / failed / destroyed`；`is_active()` 显式把 `Failed` 纳入，防「失败但仍计费」幽灵实例 | 只在 `DeploymentRecord` 增加**一个** `monitor` 字段，不散落加字段 |

**结论**：约 70% 的底层能力已经在仓库里，缺的是「可信活跃度信号 + 分层决策策略 + 云端硬保险接线 + 可观测/人工干预」，以及承载策略的**单一监控模块**。

---

## 二、对用户原方案的评审

> 原方案（迭代后口径）：模型部署成功后启动后台监控，每 **2 min** 探测远端 GPU 节点是否有运行，累计 **3 次** 发现 GPU 算力未被使用，即判定没有执行大模型，主动关闭该模型，杜绝持续计费。

### 2.1 值得保留的部分

1. 「部署成功后由后台常驻监控负责」的方向正确，符合网关唯一收口（军规一）。
2. 「连续 N 次才动作」的迟滞防抖思路正确，与 `runprobe.rs` 既有经验一致。
3. 探测与动作分离：判定归判定，最终复用 `Orchestrator::stop()` 执行停机。

### 2.2 关键缺陷与风险

| # | 问题 | 具体机理与代码依据 | 后果 |
|---|---|---|---|
| R1 | **「GPU 进程在」≠「算力在用」** | vLLM（`--gpu-memory-utilization 0.85~0.95`）、llama.cpp 加载权重后进程 7×24 常驻，哪怕 0 请求，`nvidia-smi --query-compute-apps=pid` 也始终 ≥1；`has_gpu_processes()` 返回 `Ok(true)` 永远不触发 | 原方案在主力推理引擎上**几乎永不关机**，问题依旧 |
| R2 | **「进程不在」≠「用户不在用」** | ComfyUI / 音频服务在两次任务之间可能没有 compute app；用户正在编排工作流、调参数、阅读结果，或视频/音频任务刚结束准备跑下一个 | 误杀正在交互的用户，权重重载成本高于节省的算力费 |
| R3 | **算力利用率瞬时采样不可靠** | 若改读 `utilization.gpu`，GPU 利用率是瞬时脉冲（一次 chat 仅数百毫秒）；2 min 采样点极易全部落在脉冲间隙 | 活跃使用中被误判空闲 |
| R4 | **后台监控本身是单点故障（最致命）** | 监控在用户本机网关进程内：CLI/网关退出、笔记本合盖休眠、Wi-Fi 断开、进程崩溃、SSH 入口抖动 → 监控停摆，但云端实例照常计费 | 「杜绝持续计费」的目标完全落空；原方案只能算「正常运行时优化」，不是止损保证 |
| R5 | **只覆盖「部署成功」太窄** | `state.rs::is_active()` 已注明 `Failed` 实例可能仍在计费；此外 `Provisioning` 卡死、`mangosteen cloud instances start` 手工开机、重启后遗留的孤儿实例都没有监控 | 残留实例成为计费黑洞 |
| R6 | **探测失败语义含糊** | `has_gpu_processes()` 在 `nvidia-smi` 不可用/SSH 超时时返回 `Err`；若当作「未使用」会误关，若当作「使用中」则永不关 | 需要明确的 `Busy / Idle / Unknown` 三态，而非布尔值 |
| R7 | **「关闭模型」语义不清** | 只停推理进程（`stop_service` 在自建节点/共享端口路径仅停进程）不改实例电源状态 → **仍在计费**；必须走到 `power_off`；同时共享节点需保护其他部署 | 用户以为关了，账单照跑；或误关共享节点上别人的模型 |
| R8 | **关机 ≠ 零成本** | 按量实例 `power_off` 停止 GPU/计算计费，但云盘与公网 IP 等资源可能单独计费；包月/`MonthOnly` 规格关机仍计费 | 文案需如实说明，且默认强制按量模式 |
| R9 | **忽略了直连本地端口的调用路径** | `docs/COMMANDS.md` 4.3 明确告知用户「部署成功后通过 `http://127.0.0.1:<本地端口>/v1` 调用」，该流量经 SSH 隧道直达远端引擎，**不经过网关 HTTP 处理器** | 仅统计网关请求活跃度会误杀直连用户 |

### 2.3 评审结论

保留「后台周期检查 + 连续 N 次迟滞 + 复用 `Orchestrator::stop()`」的骨架，做三处结构性升级：

1. **判据升级**：从「单一 GPU 进程/利用率布尔值」升级为**三信号融合**（网关业务活跃度为主、引擎插件活跃度/队列探针为辅、GPU 状态为佐证），区分 `Busy / Idle / Unknown`。
2. **保证升级**：引入**云端定时关机硬上限（绝对 TTL）**作为不依赖本地进程的止损保险，本地空闲回收只是「更早、更省钱的软回收」。
3. **结构升级**：把全部监控策略、状态、判定、计时与估算收敛到 `core::monitor` 单一模块，其它层只采集信号、执行动作。

---

## 三、方案对比：还有哪些合理思路

| 方案 | 机制 | 防「忘记关机」 | 不依赖本地进程 | 误杀风险 | 成本/复杂度 | 评价 |
|---|---|---|---|---|---|---|
| **A. 云厂商定时关机 + 活跃续期（硬保险）** | 部署即设置云端 stop scheduler（已有 API），有真实请求则滑动续期，到期云端自动关机 | ★★★★★ | ✅ | 低（TTL 足够宽） | 中（接线 + 限频控制） | **必选，唯一能真正「杜绝」的手段** |
| **B. 网关业务活跃度空闲回收（软回收）** | 统计 `/v1/*` 真实请求，空闲约 10 min 走 `stop()` | ★★★★ | ❌ | 中（需处理直连路径） | 低 | **必选，更早止损、体验更平滑** |
| **C. 远端 GPU 进程/利用率探测** | 每 60s SSH `nvidia-smi` 采样 | ★★ | ❌ | 高（R1~R3、R6） | 中（SSH 开销） | **仅作辅助佐证 + 共享节点保护**，不能当主判据 |
| **D. 引擎插件活跃度/队列探针** | 统一 `EnginePlugin::probe_activity()`：vLLM `/metrics` running、llama.cpp `/props`、ComfyUI `/queue` | ★★★ | ❌ | 低 | 低（插件内实现，符合军规二） | **必选，补齐直连本地端口的观测盲区** |
| **E. 部署租约（Lease / `--ttl`）通用化** | 把现有 MiniMax-H3 专属 `--duration` 提升为所有部署的 `--ttl / --idle-timeout` | ★★★ | 部分（需 A 落地） | 用户可控 | 低 | **必选，作为 A/B 的逐次部署入口** |
| **F. 费用可见 + 倒计时提醒** | `status` 显示已运行时长、估算费用、自动关机倒计时，关前提醒 | ★★（促成人主动） | ❌ | 无 | 低 | **必选配套**，消除「无感知扣费」 |
| **G. 手工 cron / launchd 定时关机** | 用户本机系统定时任务 | ★★ | ❌ | 中 | 低（跨端难管理） | 不采纳：与本地进程同生命周期，管理割裂 |
| **H. 厂商账单预算告警/配额** | 云控制台费用上限 | ★★★ | ✅ | 无 | 依赖厂商能力 | 建议作为用户侧额外保险，不作为产品内依赖 |

**推荐组合：`A + B + D + E + F`，`C` 仅作佐证与共享节点保护；全部策略由 `core::monitor` 统一承载。**

---

## 四、总体架构与分层设计

```mermaid
flowchart TB
  subgraph Core["core::monitor（唯一策略与状态真相源）"]
    M1["CostGuardConfig / MonitorState / AutoStopPolicy"]
    M2["ActivityRegistry：请求打点 + inflight"]
    M3["IdleMonitor::evaluate() 纯判定：迟滞/宽限/三态融合/TTL/费用估算"]
    M1 & M2 --> M3
  end

  subgraph L1["L1 云端硬保险（不依赖本地进程）"]
    A1["deploy → ProviderDriver::schedule_stop(now + hard_ttl)"]
    A2["活跃且临近到期 → 限频滑动续期"]
    A3["到期 → 云厂商自动 power_off"]
    A1 --> A2 --> A3
  end

  subgraph L2["L2 本地智能空闲回收（gateway::idlewatch 薄执行器）"]
    S1["信号1: /v1/* 请求活跃度"]
    S2["信号2: EnginePlugin::probe_activity()（覆盖直连）"]
    S3["信号3: GPU 三态（按节点缓存）"]
    S1 & S2 & S3 --> M3
    M3 -->|"Decision::Reap"| S5["Orchestrator::stop(id)：停进程→关隧道→共享保护→power_off→改台账"]
  end

  subgraph L3["L3 可观测与人工干预"]
    U1["status / WebUI：运行时长、估价、倒计时、告警"]
    U2["deploy --ttl / --idle-timeout；hold / keepalive 延期"]
  end

  L1 --> M3
  M3 -->|"Decision::RenewHardStop"| A2
  S5 -. "实例已关机 → cancel_scheduled_stop" .-> A3
  M3 --> U1
  U2 --> M1
```

### 4.1 「不做零散修改」的落位约束

所有**业务策略、计时、迟滞计数、状态字段、费用估算、续期判定**只写在 `crates/core/src/monitor.rs`。其它 crate 仅允许下表所列**单点接线**，且不得复制判定逻辑：

| 层/文件 | 单点接线内容 | 改动量 | 军规约束 |
|---|---|---|---|
| `core/src/lib.rs` | `pub mod monitor;` + 模块地图一行 | 2 行 | 军规五、六、八（C8 守护） |
| `core/src/monitor.rs` | **新增整模块**：配置、台账监控态、活跃度寄存器、纯判定引擎、单元测试 | 唯一业务实现落点 | core 仅依赖 `platform` + `serde`，零 OS/IO/网络 |
| `core/src/config.rs` | `Config` 增加 `#[serde(default)] pub cost_guard: monitor::CostGuardConfig` | 1 字段 | 向前兼容，旧 config.toml 无需改 |
| `core/src/state.rs` | `DeploymentRecord` 增加 `#[serde(default)] pub monitor: Option<monitor::MonitorState>` | 1 字段 | 向前兼容，旧台账无需迁移 |
| `core/src/cloud.rs` | `ProviderDriver` 增加 `schedule_stop` / `cancel_scheduled_stop` 默认方法 | 2 默认方法 | 军规三，多云抽象 |
| `engine/src/plugin.rs` | `EnginePlugin` 增加 `probe_activity` 默认方法（返回 `Unknown`） | 1 默认方法 | 军规二，插件扩展优先 |
| `platform/src/remote_ssh.rs` | 新增 `gpu_activity_snapshot()` 三态采集函数 | 1 函数 | 军规四，平台差异内联文件内 |
| `provider/src/compshare/driver.rs` | 实现 `ProviderDriver` 的定时关机两方法（复用已有实现） | 1 impl 块 | 军规三，provider 不碰模型/引擎 |
| `orchestration` | `deploy` 成功后初始化 `MonitorState` + 设硬 TTL；`stop()` 成功后取消定时关机 | 2 处钩子 | 军规六、九，复用既有 `stop()` |
| `gateway` | 新增单一文件 `idlewatch.rs`；`with_runtime_probe()` 启动线程；`ActivityRegistry` 在路由分发处打点；`/api/status` 透传监控态 | 1 新文件 + 3 处薄接线 | 军规一，网关唯一收口 |
| `cli` | `deploy --ttl/--idle-timeout`、`status --cost`、`hold` 命令，全部走 HTTP 网关 | 仅命令层 | 军规一，C1 分层测试必过 |

> **反零散守则**：任何新出现的「要不要关」「要不要续期」「算不算活跃」「还剩多久」「估多少钱」的判断都**只能**在 `core/src/monitor.rs` 中新增/修改函数，禁止在 gateway / orchestration / cli 里写 `if idle > ...`。

---

## 五、`core::monitor` 模块详细设计

### 5.1 模块职责边界

`core::monitor` 是**纯领域逻辑模块**（无线程、无 SSH、无云 API、无 `std::process`），只依赖 `mangosteen-platform::time::now_unix` 与 `serde`。上层负责「采集信号 + 执行决策」，模块负责「保存状态 + 产生决策」。这样既满足「不零散」，又让全部策略可被单测穷举，且不触碰军规四/五对 core 的约束。

### 5.2 核心类型（建议 API 形态）

```rust
//! crates/core/src/monitor.rs
//! 归属：业务基础逻辑层 · 闲置算力止损监控域。
//! 本模块是闲置检测策略、计时状态、活跃度寄存器与决策引擎的唯一真相源。

/// 单次探测的信号状态：不允许用 bool 表达"未知"。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActivityState { Busy, Idle, Unknown }

/// 自动回收触发原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReapReason { IdleSoft, HardTtl }

/// 全局监控策略（Config.cost_guard 的类型）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CostGuardConfig {
    pub enabled: bool,                    // default true
    /// 端到端目标：最后一次真实业务使用之后多少秒内完成检测并关闭（默认 600s = 10min）
    pub auto_stop_after_secs: u64,
    pub media_auto_stop_after_secs: u64,  // default 1800s（图像/视频/音频）
    pub probe_interval_secs: u64,         // default 60s
    pub idle_hits_required: u32,          // default 3
    pub stop_budget_secs: u64,            // default 60s（stop() 执行预留）
    pub hard_ttl_secs: u64,               // default 14400s = 4h（云端硬保险）
    pub hard_ttl_renew_ratio: f64,        // default 0.5
    pub renew_min_interval_secs: u64,     // default 900s（防 226619 限频）
    pub max_lifetime_secs: u64,           // default 86400s = 24h
    pub warn_before_secs: u64,            // default 60s
    pub gpu_probe_interval_secs: u64,     // default 60s
    pub reclaim_orphans: bool,            // default false（孤儿实例仅告警）
}
// 手写 Default + validate()：确保 auto_stop_after_secs >= idle_hits_required*probe_interval_secs + stop_budget_secs

/// 单条部署的监控态，挂在 DeploymentRecord.monitor（单字段聚合，不散落）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MonitorState {
    #[serde(default)] pub last_activity_at: Option<i64>,
    #[serde(default)] pub ready_at: Option<i64>,
    #[serde(default)] pub hard_stop_at: Option<i64>,
    #[serde(default)] pub last_renew_at: Option<i64>,
    #[serde(default)] pub idle_hits: u32,
    #[serde(default)] pub warned_at: Option<i64>,
    #[serde(default)] pub protected_until: Option<i64>,  // hold 延期
    #[serde(default)] pub policy_override: Option<AutoStopPolicy>,
    #[serde(default)] pub auto_stop_reason: Option<ReapReason>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AutoStopPolicy {
    pub enabled: bool,
    pub auto_stop_after_secs: u64,
    pub hard_ttl_secs: u64,
}

/// 一轮探测的全部输入（由 gateway::idlewatch 采集，纯值传递）。
#[derive(Debug, Clone)]
pub struct MonitorSample {
    pub now_unix: i64,
    pub gateway_idle_secs: Option<u64>,     // None = 该部署无映射
    pub inflight_requests: u32,
    pub engine_activity: ActivityState,
    pub gpu_activity: ActivityState,
    pub other_active_on_node: bool,
    pub node_running: bool,
    pub price_per_hour: Option<f64>,
}

/// 决策输出：执行器只按枚举分派，不含策略判断。
#[derive(Debug, Clone, PartialEq)]
pub enum MonitorDecision {
    Keep,
    Warn { remaining_secs: u64 },
    Reap(ReapReason),
    RenewHardStop { deadline_unix: i64 },
    Observe, // 信号 Unknown：观望，交给云端硬保险兜底
}

/// 请求活跃度寄存器（gateway 内存态，定期合并进 MonitorState）。
#[derive(Debug, Default)]
pub struct ActivityRegistry { /* deployment_id -> (last_activity_at, inflight) */ }

/// 纯判定引擎（无 I/O）。
pub struct IdleMonitor;
impl IdleMonitor {
    pub fn on_ready(state: &mut MonitorState, now: i64, cfg: &CostGuardConfig, policy: Option<&AutoStopPolicy>);
    pub fn on_activity(state: &mut MonitorState, now: i64);
    pub fn evaluate(state: &mut MonitorState, sample: &MonitorSample, cfg: &CostGuardConfig,
                    policy: Option<&AutoStopPolicy>) -> MonitorDecision;
    pub fn effective_auto_stop_secs(cfg: &CostGuardConfig, policy: Option<&AutoStopPolicy>, is_media: bool) -> u64;
    pub fn confirm_start_secs(target_secs: u64, cfg: &CostGuardConfig) -> u64;
    pub fn remaining_soft_secs(state: &MonitorState, sample: &MonitorSample, target_secs: u64, cfg: &CostGuardConfig) -> u64;
    pub fn remaining_hard_secs(state: &MonitorState, now: i64) -> Option<u64>;
    pub fn estimate_cost_yuan(price_per_hour: Option<f64>, started_at: i64, now: i64) -> Option<f64>;
}
```

### 5.3 默认 10 分钟端到端参数的精确语义

用户配置的 `auto_stop_after_secs = 600` 表达的是**从最后一次真实业务使用到完成关机的端到端目标**，而不是「开始计迟滞的时长」。`core::monitor` 内部通过纯函数扣出迟滞与停机预留：

```text
confirm_start_secs = auto_stop_after_secs - idle_hits_required × probe_interval_secs - stop_budget_secs
                   = 600 - 3×60 - 60 = 360s   （6 分钟）
```

判定流程（每 60s 一轮）：

```text
1. 若 now < ready_at 或 now < protected_until → Keep（计时从 Ready 起，不是 deploy 命令起）
2. 若 inflight > 0 或 gateway_idle_secs < confirm_start_secs
      或 engine_activity == Busy 或 gpu_activity == Busy → idle_hits = 0；Keep
3. 若 engine_activity == Unknown 且 gpu_activity == Unknown → Observe（测不准不自动关）
4. 若 other_active_on_node → Keep（共享节点保护，绝不 power_off）
5. idle_hits += 1
   命中条件：gateway_idle_secs >= confirm_start_secs
            && engine_activity != Busy && gpu_activity != Busy
6. 若 idle_hits >= idle_hits_required(3) → Reap(IdleSoft)
   期望命中窗口 ∈ [360+2×60, 360+3×60] = [480s, 540s]（8~9 min）
   + stop() 正常 10~20s / 最坏 ~60s ⇒ 端到端 8:10 ~ 10:00，满足 10 min 目标
7. 关前 warn_before_secs(60s) 内且未提醒 → Warn
8. 硬保险：now >= hard_stop_at → Reap(HardTtl)；
   业务活跃 && 剩余 TTL < 50% && now - last_renew_at >= 900s → RenewHardStop
```

三态探针：**任一 Busy 即不关；全部明确 Idle 才累计命中；Unknown 观望，把最终止损交给 L1 云端硬保险**。

### 5.4 信号采集（gateway::idlewatch 唯一执行器）

| 信号 | 采集方式 | 频率 |
|---|---|---|
| 网关业务活跃度 | `ActivityRegistry` 在路由分发处打点；白名单仅 `/v1/*` 业务路径（含媒体任务状态轮询、ComfyUI 代理），**排除 `/health`、`/api/*`、WebUI 轮询**；请求进入即 `touch + inflight += 1`，结束 `inflight -= 1`；每 60s 合并落盘到 `MonitorState` | 按请求 |
| 引擎活跃度 | `EnginePlugin::probe_activity()` 经本地隧道端口；vLLM `/metrics` running 请求、ComfyUI `/queue`、llama.cpp `/props`；默认 `Unknown` 保证其它引擎行为零变化 | 60s |
| GPU 状态 | `platform::remote_ssh::gpu_activity_snapshot()`：一次 SSH 同时采 `utilization.gpu` + `compute-apps`，按 `(provider, instance_id)` 去重缓存 | ≤ 1/60s/节点 |

`ActivityRegistry` 与 `IdleMonitor::evaluate()` 同属 `core::monitor`，网关不持有任何阈值常量；`gateway::idlewatch` 只做「轮询 → 组 `MonitorSample` → 调 `evaluate` → 按 `MonitorDecision` 执行 `Orchestrator::stop()` / `schedule_stop` / 写告警」。

### 5.5 云端硬保险（L1，解决 R4 单点故障）

`core::cloud::ProviderDriver` 新增默认方法，`CompshareDriver` 接线已有 `schedule_stop` / `cancel_scheduled_stop`：

- 部署 `Ready` 后由 `IdleMonitor::on_ready()` 得出 `hard_stop_at = now + hard_ttl_secs`（默认 4h，满足厂商 ≥300s 限制），`orchestration` 据此调用 `schedule_stop`。
- 续期完全由 `IdleMonitor::evaluate()` 输出 `RenewHardStop` 决策，满足：真实业务活跃 + 剩余 TTL < `hard_ttl_renew_ratio` + 距上次续期 ≥900s + 未超 `max_lifetime_secs`；限频由 `core::monitor` 统一计算，厂商失败退避不影响推理。
- `Orchestrator::stop()` 确认 `power_off` 成功后调用 `cancel_scheduled_stop()`。
- **即使网关崩溃、电脑休眠、断网、用户彻底忘记，云厂商仍会在 `hard_stop_at` 关机，计费损失存在明确上界（≤ `hard_ttl_secs` × 单价）**。

### 5.6 档位对照与动态覆盖（默认 10min）

| 档位 | `auto_stop_after_secs` | `I × N` | 端到端（含 `stop()`） | 适用 |
|---|---|---|---|---|
| **默认档（本设计）** | **600（10min）** | 60s × 3 | **8:10 ~ 10:00** | 日常文本/通用模型 |
| 媒体档 | 1800（30min） | 60s × 3 | 28:10 ~ 30:00 | 图像/视频/音频生成，防任务间隙误杀 |
| 快速档（可选） | 300（5min） | 45s × 5 / 60s × 4 | 3:30 ~ 5:00 | 演示、短时压测，需接受更高误杀率 |

单次部署可用 `--idle-timeout 5m/10m/30m` 写入 `AutoStopPolicy.policy_override`；`hold <id> --minutes N` 改写 `protected_until` 并同步延长云端 `hard_stop_at`；媒体类按模型模板能力自动取 `media_auto_stop_after_secs`（能力来自 `core::engine_catalog`，无引擎名硬编码，符合军规二）。

### 5.7 配置、`status` 与重启自愈

```toml
# config.toml（全部字段有默认值且 serde(default)，旧配置零迁移）
[cost_guard]
enabled = true
auto_stop_after_secs = 600         # 默认 10 min 内检测并关闭闲置模型
media_auto_stop_after_secs = 1800
probe_interval_secs = 60
idle_hits_required = 3
stop_budget_secs = 60
hard_ttl_secs = 14400              # 4 h 云端定时关机硬上限
hard_ttl_renew_ratio = 0.5
renew_min_interval_secs = 900
max_lifetime_secs = 86400
warn_before_secs = 60
gpu_probe_interval_secs = 60
reclaim_orphans = false
```

`GET /api/status`、`GET /api/deployments` 直接透传 `MonitorState` + `IdleMonitor` 计算的 `remaining_soft_secs` / `remaining_hard_secs` / `estimate_cost_yuan`，WebUI 展示倒计时与「延长 30 分钟」。

**重启自愈**：网关启动时从 `DeploymentRecord.monitor` 读回 `last_activity_at` / `hard_stop_at` / `idle_hits`，**不重新计时**；已超时首轮即进入 `evaluate()`。这防止「反复重启网关无限续命」。

---

## 六、异常场景与安全边界

| 场景 | 处理 |
|---|---|
| 用户绕过网关直连本地端口调用 | 引擎插件 `probe_activity()` + GPU 三态探针兜底；文档同步引导统一走网关地址 |
| ComfyUI / 视频 / 音频长任务 | `inflight` 与 `job_store` 进行中任务直接判 Busy；媒体类按 `media_auto_stop_after_secs`（30 min） |
| 模型加载/预热期 GPU 利用率为 0 | 计时从 `Ready` 起；`Provisioning` 由 `deploywatch` 单独管，避免下载期被误杀 |
| SSH / `nvidia-smi` 失败或换卡型 | 返回 `Unknown`，不触发自动关机；云端硬 TTL 仍生效 |
| 共享节点上有多个模型 | 复用 `Orchestrator::stop()` 的「同实例其它活跃部署 + 引擎端口占用」保护；`other_active_on_node` 在 `core::monitor` 层也否决回收 |
| 网关崩溃 / 电脑休眠 / 断网 | 云端定时关机到期自动 `power_off`，硬上界止损 |
| 厂商定时关机 API 限频（226619） | 续期最小间隔 900s + 半衰期触发 + 退避；不轮询 describe |
| 用户手工 `cloud instances start` 开机 | 孤儿实例巡检（≥5min 一次）在 `status`/WebUI 醒目告警；`reclaim_orphans=true` 时可自动回收 |
| 关机后仍产生磁盘费用 | UI/CLI 文案明确「GPU 计费已停止，云盘等资源按厂商规则可能继续计费」；长期不用提示 `cloud instances destroy` |
| 测试污染真实配置 | 沿用 `ConfigStore` 注入；`idlewatch` 在 e2e 测试中默认不启用（与 `with_runtime_probe` 约定一致） |
| 单 GPU 实例安全红线（COMMANDS.md） | 自动回收只会减少运行实例数，不触发新建实例；`auto_reuse_stopped_instance` 复用前仍受既有选点约束 |

---

## 七、分期实施计划与验收

| 阶段 | 内容 | 验收标准 |
|---|---|---|
| P0（最小止损） | 新增 `core/src/monitor.rs` 骨架（`CostGuardConfig` / `MonitorState` / `IdleMonitor::on_ready` / `hard_stop_at`）；接线 `ProviderDriver` → `CompshareDriver::schedule_stop` | 部署后即使杀掉本地网关/合盖休眠，4h 内云端实例自动关机；`cargo test --workspace` 全绿 |
| P1（10min 软回收） | 补齐 `ActivityRegistry` / `MonitorSample` / `evaluate()` + `gateway::idlewatch.rs` + 复用 `Orchestrator::stop()`；重启自愈；`hold` | 最后业务请求后 **8~10 min 内**实例关机且台账 `stopped`；活跃请求期间不被误关；重启后不重新计时 |
| P2（信号完善） | `EnginePlugin::probe_activity()` + `platform::remote_ssh::gpu_activity_snapshot()` 三态与按节点缓存 | 直连本地端口调用不被误关；SSH 失败判 `Unknown` 不触发关机；连续空闲 SSH ≤ 1/60s/节点 |
| P3（体验与运维） | WebUI 倒计时/费用/延期按钮、`status --cost`、`--ttl/--idle-timeout`、孤儿实例告警 | 用户可随时看到即将关机时间与累计费用，并一键延期 |

必过门禁（`AGENTS.md` / `docs/RULES.md` 军规七）：

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo test -p mangosteen-cli --test layering -- --nocapture
```

`core/src/monitor.rs` 内聚单元测试矩阵（纯函数、零 IO、毫秒级）：

1. `confirm_start_secs(600, 60, 3, 60) == 360`；`validate()` 拒绝 `auto_stop_after_secs` 小于迟滞窗口+停机的配置。
2. `idle_hits` 迟滞：连续 2 次 Idle + 1 次 Busy → 清零；3 次 Idle → `Reap(IdleSoft)`。
3. 三信号融合：`inflight > 0`、`engine_activity == Busy`、`gpu_activity == Busy` 任一成立均 `Keep`；双 `Unknown` → `Observe`；`other_active_on_node` → `Keep`。
4. 端到端时间断言：模拟从 `ready_at=t0` 起、最后一次 `on_activity(t0)`，逐轮 60s `evaluate()`，首次 `Reap` 落在 `[480s, 540s]`。
5. 硬保险：`on_ready()` 写 `hard_stop_at`；活跃时按限频条件输出 `RenewHardStop`；超 `max_lifetime_secs` 不再续期；`now >= hard_stop_at` → `Reap(HardTtl)`。
6. 重启自愈：`MonitorState` 序列化后重建，不重置 `last_activity_at` / `idle_hits`；旧台账 `monitor: None` 兼容。
7. 费用与倒计时：`estimate_cost_yuan()`、`remaining_soft_secs()`、`remaining_hard_secs()` 边界值。
8. 架构守护：新增 `core/src/monitor.rs` 后 C1~C8 全绿；`core` 不出现 `std::process` / `cfg(target_os)` / 厂商与引擎字面量。

---

## 八、设计决策摘要

1. **不把「GPU 没在跑」当主判据**：主力推理引擎权重常驻，GPU 进程存在不代表在用；主判据是业务活跃度，GPU 只作佐证。
2. **必须有一条不依赖本机的保险**：云厂商定时关机（仓库已有 API，只差接线）是唯一能把「忘记关机」损失封顶的手段。
3. **默认 10 min 软回收 + 4 h 硬上限**：软回收按端到端目标 10 min 精确计算迟滞窗口，省小钱且平滑；硬 TTL 封顶防灾难；两者都复用既有 `Orchestrator::stop()`。
4. **测不准就不自动关**：三态 `Busy / Idle / Unknown`，不确定性交给 L1 硬保险兜底，避免误杀活跃任务。
5. **单一模块承载，杜绝零散修改**：策略、状态、判定、计时、估算全部内聚在 `core::monitor`，其余层仅做单点信号采集与动作执行；任何策略变更只改一个文件。
