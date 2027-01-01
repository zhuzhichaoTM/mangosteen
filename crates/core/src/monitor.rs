//! 闲置算力止损监控域（Idle Cost Guard）。
//!
//! 归属：**业务基础逻辑层（core）· 监控域唯一真相源**。
//!
//! ## 为什么单独成模块
//!
//! 闲置止损涉及阈值、迟滞、宽限、三态信号融合、云端定时关机续期与费用估算。
//! 这些策略若散落在 gateway / orchestration / cli，任何一次调参都要改多处，
//! 极易出现「A 处判定已关、B 处仍按旧口径续期」的漂移。因此全部收敛到本模块：
//!
//! - **纯领域逻辑**：只依赖 `serde` 与 `mangosteen-platform::time`，无线程、
//!   无 SSH、无云 API、无 `std::process`，策略可被穷举单测；
//! - **其它层只做单点接线**：gateway 采集信号并执行决策，orchestration 调用
//!   定时关机与 `stop()`，provider 实现厂商接口，cli 透传配置与提示。
//!
//! ## 默认策略（10 min 端到端 + 4 h 云端硬保险）
//!
//! `auto_stop_after_secs = 600` 表示「最后一次真实业务使用 → 完成关闭」的
//! 端到端目标。内部自动扣除迟滞确认窗口与停机预算：
//!
//! ```text
//! confirm_start_secs = 600 - (60s × 3) - 60s = 360s
//! 首次 Reap 命中 ∈ [360 + 2×60, 360 + 3×60] = [480s, 540s]
//! + stop() 10~60s ⇒ 端到端 8:10 ~ 10:00
//! ```
//!
//! 计时的起点是部署进入 `Ready` 的时刻（`on_ready`），不是 deploy 命令开始，
//! 避免模型下载/加载期被误判为空闲。

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::{MnError, MnResult};

/// 单次探测的信号状态。
///
/// 不允许用布尔值表达「测不准」：SSH / `nvidia-smi` 失败必须返回 `Unknown`，
/// 由决策层保守观望，把最终止损交给云端定时关机硬保险。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActivityState {
    /// 明确有业务/引擎/GPU 活动
    Busy,
    /// 明确无活动
    Idle,
    /// 探测失败或能力不支持，无法判定
    Unknown,
}

/// 自动止损触发原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReapReason {
    /// 本地软回收：业务活跃度空闲达到目标时长
    IdleSoft,
    /// 云端硬保险到期（或本机观测到硬 TTL 已过）
    HardTtl,
}

impl ReapReason {
    pub fn as_str(self) -> &'static str {
        match self {
            ReapReason::IdleSoft => "idle_soft",
            ReapReason::HardTtl => "hard_ttl",
        }
    }
}

/// 全局监控策略（`Config.cost_guard` 的类型，全部字段有默认值）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CostGuardConfig {
    /// 是否启用自动止损
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    /// 端到端目标：最后一次真实业务使用之后多少秒内完成检测并关闭（默认 600s = 10min）
    #[serde(default = "default_auto_stop_after_secs")]
    pub auto_stop_after_secs: u64,
    /// 图像/视频/音频类部署的端到端目标（默认 1800s = 30min）
    #[serde(default = "default_media_auto_stop_after_secs")]
    pub media_auto_stop_after_secs: u64,
    /// 后台探测间隔（默认 60s）
    #[serde(default = "default_probe_interval_secs")]
    pub probe_interval_secs: u64,
    /// 连续空闲命中次数（默认 3）
    #[serde(default = "default_idle_hits_required")]
    pub idle_hits_required: u32,
    /// `stop()` 执行耗时预留（默认 60s，用于从目标里反推迟滞起点）
    #[serde(default = "default_stop_budget_secs")]
    pub stop_budget_secs: u64,
    /// 云端定时关机硬上限（默认 14400s = 4h，不依赖本地进程）
    #[serde(default = "default_hard_ttl_secs")]
    pub hard_ttl_secs: u64,
    /// 剩余 TTL 低于该比例且业务活跃时续期（默认 0.5）
    #[serde(default = "default_hard_ttl_renew_ratio")]
    pub hard_ttl_renew_ratio: f64,
    /// 两次云端续期的最小间隔（默认 900s，防厂商 226619 限频）
    #[serde(default = "default_renew_min_interval_secs")]
    pub renew_min_interval_secs: u64,
    /// 连续活跃的最大总寿命（默认 86400s = 24h）
    #[serde(default = "default_max_lifetime_secs")]
    pub max_lifetime_secs: u64,
    /// 关前提醒提前量（默认 60s）
    #[serde(default = "default_warn_before_secs")]
    pub warn_before_secs: u64,
    /// 远端 GPU 采样间隔（默认 60s）
    #[serde(default = "default_gpu_probe_interval_secs")]
    pub gpu_probe_interval_secs: u64,
    /// 是否自动回收台账外的孤儿运行中实例（默认 false，仅告警）
    #[serde(default)]
    pub reclaim_orphans: bool,
}

fn default_enabled() -> bool {
    true
}
fn default_auto_stop_after_secs() -> u64 {
    600
}
fn default_media_auto_stop_after_secs() -> u64 {
    1800
}
fn default_probe_interval_secs() -> u64 {
    60
}
fn default_idle_hits_required() -> u32 {
    3
}
fn default_stop_budget_secs() -> u64 {
    60
}
fn default_hard_ttl_secs() -> u64 {
    14_400
}
fn default_hard_ttl_renew_ratio() -> f64 {
    0.5
}
fn default_renew_min_interval_secs() -> u64 {
    900
}
fn default_max_lifetime_secs() -> u64 {
    86_400
}
fn default_warn_before_secs() -> u64 {
    60
}
fn default_gpu_probe_interval_secs() -> u64 {
    60
}

impl Default for CostGuardConfig {
    fn default() -> Self {
        Self {
            enabled: default_enabled(),
            auto_stop_after_secs: default_auto_stop_after_secs(),
            media_auto_stop_after_secs: default_media_auto_stop_after_secs(),
            probe_interval_secs: default_probe_interval_secs(),
            idle_hits_required: default_idle_hits_required(),
            stop_budget_secs: default_stop_budget_secs(),
            hard_ttl_secs: default_hard_ttl_secs(),
            hard_ttl_renew_ratio: default_hard_ttl_renew_ratio(),
            renew_min_interval_secs: default_renew_min_interval_secs(),
            max_lifetime_secs: default_max_lifetime_secs(),
            warn_before_secs: default_warn_before_secs(),
            gpu_probe_interval_secs: default_gpu_probe_interval_secs(),
            reclaim_orphans: false,
        }
    }
}

impl CostGuardConfig {
    /// 校验配置合法性，防止「目标时长小于迟滞窗口」这类永不触发的配置。
    pub fn validate(&self) -> MnResult<()> {
        let interval = self.probe_interval_secs.max(1);
        let min_window =
            u64::from(self.idle_hits_required.max(1)) * interval + self.stop_budget_secs;
        if self.auto_stop_after_secs < min_window {
            return Err(MnError::config(
                "cost_guard.auto_stop_after_secs",
                format!(
                    "至少需 {} 秒（idle_hits_required × probe_interval_secs + stop_budget_secs），当前 {} 秒",
                    min_window, self.auto_stop_after_secs
                ),
            ));
        }
        if self.media_auto_stop_after_secs < min_window {
            return Err(MnError::config(
                "cost_guard.media_auto_stop_after_secs",
                format!(
                    "至少需 {} 秒，当前 {} 秒",
                    min_window, self.media_auto_stop_after_secs
                ),
            ));
        }
        if !(0.0..=1.0).contains(&self.hard_ttl_renew_ratio) {
            return Err(MnError::config(
                "cost_guard.hard_ttl_renew_ratio",
                "必须在 0.0 ~ 1.0 之间",
            ));
        }
        if self.hard_ttl_secs < 300 {
            return Err(MnError::config(
                "cost_guard.hard_ttl_secs",
                "厂商定时关机要求至少 300 秒之后",
            ));
        }
        if self.max_lifetime_secs < self.hard_ttl_secs {
            return Err(MnError::config(
                "cost_guard.max_lifetime_secs",
                "不得小于 hard_ttl_secs",
            ));
        }
        Ok(())
    }
}

/// 单次部署的策略覆写（`--idle-timeout` / `--ttl` / `hold` 的落地形态）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AutoStopPolicy {
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    #[serde(default = "default_auto_stop_after_secs")]
    pub auto_stop_after_secs: u64,
    #[serde(default = "default_hard_ttl_secs")]
    pub hard_ttl_secs: u64,
}

/// 挂在 `DeploymentRecord.monitor` 上的聚合监控态。
///
/// 全部字段 `#[serde(default)]`，旧台账反序列化后为 `None` / 零值，
/// 平滑升级、不破坏既有状态机。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MonitorState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_activity_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ready_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hard_stop_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_renew_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warned_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub protected_until: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy_override: Option<AutoStopPolicy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_stop_reason: Option<ReapReason>,
    #[serde(default, skip_serializing_if = "zero_u32")]
    pub idle_hits: u32,
}

fn zero_u32(v: &u32) -> bool {
    *v == 0
}

impl MonitorState {
    /// 从部署就绪时间起算的已存活秒数。
    pub fn uptime_secs(&self, now: i64) -> u64 {
        self.ready_at.map(|t| (now - t).max(0) as u64).unwrap_or(0)
    }
}

/// 一轮探测的全部输入（上层只采集，不做判断）。
#[derive(Debug, Clone)]
pub struct MonitorSample {
    pub now_unix: i64,
    /// 距网关最近一次真实业务请求的秒数；`None` = 无映射
    pub gateway_idle_secs: Option<u64>,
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
    /// 保持运行
    Keep,
    /// 即将回收，提示用户
    Warn { remaining_secs: u64 },
    /// 执行 `Orchestrator::stop(id)`
    Reap(ReapReason),
    /// 延长云端定时关机
    RenewHardStop { deadline_unix: i64 },
    /// 信号不明确，观望（由云端硬保险兜底）
    Observe,
}

/// 对外展示的监控视图（`status` / WebUI 直接透传，口径由本模块统一定义）。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MonitorView {
    pub enabled: bool,
    pub auto_stop_after_secs: u64,
    pub hard_ttl_secs: u64,
    pub last_activity_at: Option<i64>,
    pub ready_at: Option<i64>,
    pub hard_stop_at: Option<i64>,
    pub uptime_secs: u64,
    pub remaining_soft_secs: u64,
    pub remaining_hard_secs: Option<u64>,
    /// 按预算上限价估算的累计费用上界（元）。
    pub est_cost_so_far_yuan: Option<f64>,
    pub auto_stop_reason: Option<&'static str>,
    pub idle_hits: u32,
}

/// [`IdleMonitor::view`] 的参数对象（军规十一：函数入参 ≤5）。
pub struct MonitorViewParams<'a> {
    pub cfg: &'a CostGuardConfig,
    pub state: Option<&'a MonitorState>,
    pub now: i64,
    pub idle_secs: u64,
    pub is_media: bool,
    pub price_per_hour: Option<f64>,
}

/// 请求活跃度寄存器（网关内存态，定期合并进 `MonitorState`）。
///
/// 只有真实业务请求才调用 `begin` / `touch`；管理接口与探活绝不调用。
#[derive(Debug, Default)]
pub struct ActivityRegistry {
    /// deployment_id -> (最近一次业务请求 Unix 秒, 进行中请求数)
    entries: BTreeMap<String, (i64, u32)>,
}

impl ActivityRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// 记录一次业务请求开始（同时刷新活跃时间并增加 inflight）。
    pub fn begin(&mut self, deployment_id: &str, now: i64) {
        let entry = self
            .entries
            .entry(deployment_id.to_string())
            .or_insert((now, 0));
        if now > entry.0 {
            entry.0 = now;
        }
        entry.1 = entry.1.saturating_add(1);
    }

    /// 业务请求结束，减少 inflight。
    pub fn end(&mut self, deployment_id: &str) {
        if let Some(entry) = self.entries.get_mut(deployment_id) {
            entry.1 = entry.1.saturating_sub(1);
        }
    }

    /// 仅刷新活跃时间（用于无须跟踪 inflight 的路径，如媒体任务轮询）。
    pub fn touch(&mut self, deployment_id: &str, now: i64) {
        let entry = self
            .entries
            .entry(deployment_id.to_string())
            .or_insert((now, 0));
        if now > entry.0 {
            entry.0 = now;
        }
    }

    /// 进行中请求数。
    pub fn inflight(&self, deployment_id: &str) -> u32 {
        self.entries.get(deployment_id).map(|e| e.1).unwrap_or(0)
    }

    /// 距最近一次业务请求的秒数；无记录返回 `None`。
    pub fn idle_secs(&self, deployment_id: &str, now: i64) -> Option<u64> {
        self.entries
            .get(deployment_id)
            .map(|e| (now - e.0).max(0) as u64)
    }

    /// 合并活跃时间到台账监控态（不回退更晚的时间）。
    pub fn merge_into(&self, state: &mut MonitorState, deployment_id: &str, now: i64) {
        if let Some(at) = self.entries.get(deployment_id).map(|e| e.0) {
            IdleMonitor::on_activity(state, at.min(now));
        }
    }

    /// 清理已不存在的部署条目，避免内存随部署历史增长。
    pub fn retain(&mut self, alive: &BTreeSet<String>) {
        self.entries.retain(|id, _| alive.contains(id));
    }
}

/// 纯判定引擎：全部闲置止损策略的唯一实现点。
pub struct IdleMonitor;

impl IdleMonitor {
    /// 生效的端到端目标秒数（单次覆写 > 媒体宽限 > 默认）。
    pub fn effective_auto_stop_secs(
        cfg: &CostGuardConfig,
        policy: Option<&AutoStopPolicy>,
        is_media: bool,
    ) -> u64 {
        if let Some(p) = policy {
            return p.auto_stop_after_secs;
        }
        if is_media {
            cfg.media_auto_stop_after_secs
        } else {
            cfg.auto_stop_after_secs
        }
    }

    /// 生效的云端硬 TTL 秒数。
    pub fn effective_hard_ttl_secs(cfg: &CostGuardConfig, policy: Option<&AutoStopPolicy>) -> u64 {
        policy.map(|p| p.hard_ttl_secs).unwrap_or(cfg.hard_ttl_secs)
    }

    /// 从目标时长反推「开始累计迟滞命中」的空闲秒数。
    pub fn confirm_start_secs(target_secs: u64, cfg: &CostGuardConfig) -> u64 {
        let hits = u64::from(cfg.idle_hits_required.max(1));
        let window = hits * cfg.probe_interval_secs.max(1) + cfg.stop_budget_secs;
        target_secs.saturating_sub(window)
    }

    /// 部署进入 Ready 时初始化监控态与云端硬保险截止时刻。
    pub fn on_ready(
        state: &mut MonitorState,
        now: i64,
        cfg: &CostGuardConfig,
        policy: Option<&AutoStopPolicy>,
    ) {
        state.ready_at = Some(now);
        if state.last_activity_at.is_none() {
            state.last_activity_at = Some(now);
        }
        state.idle_hits = 0;
        state.warned_at = None;
        state.auto_stop_reason = None;
        if state.hard_stop_at.is_none() {
            state.hard_stop_at = Some(now + Self::effective_hard_ttl_secs(cfg, policy) as i64);
        }
    }

    /// 真实业务请求到达：刷新活跃时间并清零迟滞与提醒。
    pub fn on_activity(state: &mut MonitorState, now: i64) {
        // 进程内活跃度表（ActivityRegistry）的旧时间戳会在每轮 merge_into 重放；
        // 只有严格更新的活动时间才应清零迟滞，否则 idle_hits 永远无法累计到阈值。
        if state.last_activity_at.is_some_and(|latest| now <= latest) {
            return;
        }
        state.last_activity_at = Some(now);
        state.idle_hits = 0;
        state.warned_at = None;
    }

    /// 距自动软回收还剩多少秒（已超时返回 0）。
    pub fn remaining_soft_secs(
        state: &MonitorState,
        sample: &MonitorSample,
        target_secs: u64,
        cfg: &CostGuardConfig,
    ) -> u64 {
        let idle = sample.gateway_idle_secs.unwrap_or_else(|| {
            state
                .last_activity_at
                .map(|t| (sample.now_unix - t).max(0) as u64)
                .unwrap_or(0)
        });
        let _ = cfg;
        target_secs.saturating_sub(idle)
    }

    /// 距云端硬保险截止还剩多少秒。
    pub fn remaining_hard_secs(state: &MonitorState, now: i64) -> Option<u64> {
        state
            .hard_stop_at
            .map(|deadline| (deadline - now).max(0) as u64)
    }

    /// 按小时单价估算自 `started_at` 起的累计费用（元）。
    pub fn estimate_cost_yuan(
        price_per_hour: Option<f64>,
        started_at: i64,
        now: i64,
    ) -> Option<f64> {
        price_per_hour.map(|p| p * (now - started_at).max(0) as f64 / 3600.0)
    }

    /// 判断是否需要续期云端定时关机；返回新的截止 Unix 秒。
    pub fn should_renew_hard_stop(
        state: &MonitorState,
        now: i64,
        cfg: &CostGuardConfig,
        busy: bool,
    ) -> Option<i64> {
        if !busy {
            return None;
        }
        let deadline = state.hard_stop_at?;
        if deadline <= now {
            return None;
        }
        let total = state
            .ready_at
            .map(|t| (deadline - t).max(1))
            .unwrap_or(cfg.hard_ttl_secs as i64);
        let remaining = deadline - now;
        let ratio = cfg.hard_ttl_renew_ratio;
        if (remaining as f64) > (total as f64) * ratio {
            return None;
        }
        if let Some(last) = state.last_renew_at {
            if now - last < cfg.renew_min_interval_secs as i64 {
                return None;
            }
        }
        let started = state.ready_at.unwrap_or(now);
        if now - started >= cfg.max_lifetime_secs as i64 {
            return None;
        }
        Some(now + cfg.hard_ttl_secs as i64)
    }

    /// 生成展示视图；倒计时与费用估算口径只在本模块定义一次。
    pub fn view(p: MonitorViewParams<'_>) -> MonitorView {
        let policy = p.state.and_then(|s| s.policy_override.as_ref());
        let target = Self::effective_auto_stop_secs(p.cfg, policy, p.is_media);
        let hard_ttl = Self::effective_hard_ttl_secs(p.cfg, policy);
        let (ready_at, last_activity_at, hard_stop_at, uptime, remaining_hard, reason, hits) =
            match p.state {
                Some(s) => (
                    s.ready_at,
                    s.last_activity_at,
                    s.hard_stop_at,
                    s.uptime_secs(p.now),
                    Self::remaining_hard_secs(s, p.now),
                    s.auto_stop_reason.map(|r| r.as_str()),
                    s.idle_hits,
                ),
                None => (None, None, None, 0, None, None, 0),
            };
        MonitorView {
            enabled: p.cfg.enabled && policy.map(|x| x.enabled).unwrap_or(true),
            auto_stop_after_secs: target,
            hard_ttl_secs: hard_ttl,
            last_activity_at,
            ready_at,
            hard_stop_at,
            uptime_secs: uptime,
            remaining_soft_secs: target.saturating_sub(p.idle_secs),
            remaining_hard_secs: remaining_hard,
            est_cost_so_far_yuan: Self::estimate_cost_yuan(
                p.price_per_hour,
                ready_at.unwrap_or(p.now),
                p.now,
            ),
            auto_stop_reason: reason,
            idle_hits: hits,
        }
    }

    /// 一轮探测的核心判定。
    ///
    /// 顺序：开关/就绪 → 保护期/停机态 → 硬 TTL → 活跃信号 → 测不准 →
    /// 共享节点 → 迟滞累计 → 提醒 → 续期。
    pub fn evaluate(
        state: &mut MonitorState,
        sample: &MonitorSample,
        cfg: &CostGuardConfig,
        policy: Option<&AutoStopPolicy>,
    ) -> MonitorDecision {
        if !cfg.enabled || policy.is_some_and(|p| !p.enabled) {
            return MonitorDecision::Keep;
        }
        let Some(ready_at) = state.ready_at else {
            return MonitorDecision::Keep;
        };
        if sample.now_unix < ready_at || !sample.node_running {
            return MonitorDecision::Keep;
        }
        if state
            .protected_until
            .is_some_and(|until| sample.now_unix < until)
        {
            return MonitorDecision::Keep;
        }

        // 硬保险到期：不依赖本地观测，必须回收（stop() 自带共享节点保护）。
        if let Some(deadline) = state.hard_stop_at {
            if sample.now_unix >= deadline {
                state.auto_stop_reason = Some(ReapReason::HardTtl);
                return MonitorDecision::Reap(ReapReason::HardTtl);
            }
        }

        let target = Self::effective_auto_stop_secs(cfg, policy, false);
        let confirm_start = Self::confirm_start_secs(target, cfg);
        let gateway_busy = sample.inflight_requests > 0
            || sample
                .gateway_idle_secs
                .is_some_and(|idle| idle < confirm_start);
        let busy = gateway_busy
            || sample.engine_activity == ActivityState::Busy
            || sample.gpu_activity == ActivityState::Busy;

        if busy {
            if gateway_busy {
                state.idle_hits = 0;
                state.warned_at = None;
            } else {
                // 引擎/GPU 判 Busy 但网关无请求（如直连本地端口）：不累计迟滞
                state.idle_hits = 0;
            }
            return Self::renew_or_keep(state, sample.now_unix, cfg, true);
        }

        // 两个辅助信号都测不准：保守观望，不加速关机。
        if sample.engine_activity == ActivityState::Unknown
            && sample.gpu_activity == ActivityState::Unknown
        {
            state.idle_hits = 0;
            return MonitorDecision::Observe;
        }
        // 共享节点上有其它活跃部署：绝不触发 power_off。
        if sample.other_active_on_node {
            state.idle_hits = 0;
            return MonitorDecision::Keep;
        }

        state.idle_hits = state.idle_hits.saturating_add(1);
        let required = cfg.idle_hits_required.max(1);
        if state.idle_hits >= required {
            state.auto_stop_reason = Some(ReapReason::IdleSoft);
            return MonitorDecision::Reap(ReapReason::IdleSoft);
        }

        let remaining = Self::remaining_soft_secs(state, sample, target, cfg);
        if remaining <= cfg.warn_before_secs && state.warned_at.is_none() {
            state.warned_at = Some(sample.now_unix);
            return MonitorDecision::Warn {
                remaining_secs: remaining,
            };
        }
        MonitorDecision::Keep
    }

    fn renew_or_keep(
        state: &mut MonitorState,
        now: i64,
        cfg: &CostGuardConfig,
        busy: bool,
    ) -> MonitorDecision {
        match Self::should_renew_hard_stop(state, now, cfg, busy) {
            Some(deadline_unix) => {
                state.hard_stop_at = Some(deadline_unix);
                state.last_renew_at = Some(now);
                MonitorDecision::RenewHardStop { deadline_unix }
            }
            None => MonitorDecision::Keep,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(now: i64, idle: i64) -> MonitorSample {
        MonitorSample {
            now_unix: now,
            gateway_idle_secs: Some(idle.max(0) as u64),
            inflight_requests: 0,
            engine_activity: ActivityState::Idle,
            gpu_activity: ActivityState::Idle,
            other_active_on_node: false,
            node_running: true,
            price_per_hour: Some(1.0),
        }
    }

    fn ready_state(now: i64, cfg: &CostGuardConfig) -> MonitorState {
        let mut state = MonitorState::default();
        IdleMonitor::on_ready(&mut state, now, cfg, None);
        state
    }

    #[test]
    fn default_is_ten_minutes_end_to_end() {
        let cfg = CostGuardConfig::default();
        assert_eq!(cfg.auto_stop_after_secs, 600);
        assert_eq!(IdleMonitor::confirm_start_secs(600, &cfg), 360);
        assert!(cfg.validate().is_ok());
    }

    #[test]
    fn validate_rejects_too_short_target() {
        let cfg = CostGuardConfig {
            auto_stop_after_secs: 200,
            ..Default::default()
        };
        assert!(cfg.validate().is_err());
        let cfg = CostGuardConfig {
            hard_ttl_secs: 60,
            ..Default::default()
        };
        assert!(cfg.validate().is_err());
    }

    #[test]
    fn replaying_stale_activity_does_not_reset_hysteresis() {
        let cfg = CostGuardConfig::default();
        let mut state = ready_state(0, &cfg);
        IdleMonitor::on_activity(&mut state, 100);
        assert_eq!(
            IdleMonitor::evaluate(&mut state, &sample(460, 360), &cfg, None),
            MonitorDecision::Keep
        );
        assert_eq!(state.idle_hits, 1);
        // 网关进程内残留的旧请求时间戳被重复合并：不能清零迟滞
        IdleMonitor::on_activity(&mut state, 100);
        assert_eq!(state.idle_hits, 1);
        assert_eq!(
            IdleMonitor::evaluate(&mut state, &sample(520, 420), &cfg, None),
            MonitorDecision::Keep
        );
        assert_eq!(state.idle_hits, 2);
        assert_eq!(
            IdleMonitor::evaluate(&mut state, &sample(580, 480), &cfg, None),
            MonitorDecision::Reap(ReapReason::IdleSoft)
        );
    }

    #[test]
    fn hysteresis_resets_on_busy_then_reaps_on_three_idle_hits() {
        let cfg = CostGuardConfig::default();
        let mut state = ready_state(0, &cfg);
        // 360s 起开始累计迟滞；60s 一轮
        assert_eq!(
            IdleMonitor::evaluate(&mut state, &sample(360, 360), &cfg, None),
            MonitorDecision::Keep
        );
        assert_eq!(state.idle_hits, 1);
        assert_eq!(
            IdleMonitor::evaluate(&mut state, &sample(420, 420), &cfg, None),
            MonitorDecision::Keep
        );
        // 中途一次活跃请求清零
        IdleMonitor::on_activity(&mut state, 421);
        assert_eq!(state.idle_hits, 0);
        assert_eq!(
            IdleMonitor::evaluate(&mut state, &sample(480, 59), &cfg, None),
            MonitorDecision::Keep
        );
        assert_eq!(state.idle_hits, 0);
        // 需要重新越过 confirm_start(360s) 才开始累计迟滞
        assert_eq!(
            IdleMonitor::evaluate(&mut state, &sample(780, 359), &cfg, None),
            MonitorDecision::Keep
        );
        assert_eq!(state.idle_hits, 0);
        for (t, expected) in [
            (840, MonitorDecision::Keep),
            (900, MonitorDecision::Keep),
            (960, MonitorDecision::Reap(ReapReason::IdleSoft)),
        ] {
            let d = IdleMonitor::evaluate(&mut state, &sample(t, t - 421), &cfg, None);
            assert_eq!(d, expected, "t={t}");
        }
    }

    #[test]
    fn end_to_end_reap_happens_within_ten_minutes() {
        let cfg = CostGuardConfig::default();
        let mut state = ready_state(0, &cfg);
        let mut reap_at = None;
        for t in (60..=600).step_by(60) {
            let d = IdleMonitor::evaluate(&mut state, &sample(t, t), &cfg, None);
            if matches!(d, MonitorDecision::Reap(ReapReason::IdleSoft)) {
                reap_at = Some(t);
                break;
            }
        }
        let at = reap_at.expect("10 分钟内必须触发软回收");
        assert!(
            (480..=540).contains(&at),
            "首次命中窗口应为 8~9 分钟，实际 {at}s"
        );
    }

    #[test]
    fn busy_inflight_and_unknown_signals_do_not_reap() {
        let cfg = CostGuardConfig::default();
        let mut state = ready_state(0, &cfg);
        let mut s = sample(600, 600);
        s.inflight_requests = 1;
        assert_eq!(
            IdleMonitor::evaluate(&mut state, &s, &cfg, None),
            MonitorDecision::Keep
        );
        assert_eq!(state.idle_hits, 0);

        let mut s = sample(600, 600);
        s.engine_activity = ActivityState::Busy;
        assert_eq!(
            IdleMonitor::evaluate(&mut state, &s, &cfg, None),
            MonitorDecision::Keep
        );

        let mut s = sample(600, 600);
        s.engine_activity = ActivityState::Unknown;
        s.gpu_activity = ActivityState::Unknown;
        assert_eq!(
            IdleMonitor::evaluate(&mut state, &s, &cfg, None),
            MonitorDecision::Observe
        );
    }

    #[test]
    fn other_active_on_node_and_protection_block_reap() {
        let cfg = CostGuardConfig::default();
        let mut state = ready_state(0, &cfg);
        state.protected_until = Some(700);
        assert_eq!(
            IdleMonitor::evaluate(&mut state, &sample(600, 600), &cfg, None),
            MonitorDecision::Keep
        );
        state.protected_until = None;
        let mut s = sample(600, 600);
        s.other_active_on_node = true;
        assert_eq!(
            IdleMonitor::evaluate(&mut state, &s, &cfg, None),
            MonitorDecision::Keep
        );
        assert_eq!(state.idle_hits, 0);
    }

    #[test]
    fn hard_ttl_reaps_and_renews_with_throttle() {
        let cfg = CostGuardConfig::default();
        let mut state = ready_state(0, &cfg);
        assert_eq!(state.hard_stop_at, Some(14_400));

        // 活跃 + 剩余 TTL < 50% 且距上次续期足够 → 续期
        let d = IdleMonitor::should_renew_hard_stop(&state, 8_000, &cfg, true);
        assert_eq!(d, Some(8_000 + 14_400));
        state.hard_stop_at = d;
        state.last_renew_at = Some(8_000);
        // 900s 内不重复续期
        assert_eq!(
            IdleMonitor::should_renew_hard_stop(&state, 8_100, &cfg, true),
            None
        );
        // 超过 max_lifetime 不再续期
        state.last_renew_at = None;
        assert_eq!(
            IdleMonitor::should_renew_hard_stop(&state, 90_000, &cfg, true),
            None
        );

        state.hard_stop_at = Some(100);
        assert_eq!(
            IdleMonitor::evaluate(&mut state, &sample(100, 100), &cfg, None),
            MonitorDecision::Reap(ReapReason::HardTtl)
        );
        assert_eq!(state.auto_stop_reason, Some(ReapReason::HardTtl));
    }

    #[test]
    fn activity_registry_tracks_inflight_and_merges() {
        let mut reg = ActivityRegistry::new();
        reg.begin("dep-1", 100);
        reg.begin("dep-1", 110);
        assert_eq!(reg.inflight("dep-1"), 2);
        assert_eq!(reg.idle_secs("dep-1", 130), Some(20));
        reg.end("dep-1");
        assert_eq!(reg.inflight("dep-1"), 1);
        let mut state = MonitorState::default();
        reg.merge_into(&mut state, "dep-1", 130);
        assert_eq!(state.last_activity_at, Some(110));
        reg.retain(&BTreeSet::new());
        assert_eq!(reg.idle_secs("dep-1", 130), None);
    }

    #[test]
    fn policy_override_and_media_profile() {
        let cfg = CostGuardConfig::default();
        let policy = AutoStopPolicy {
            enabled: true,
            auto_stop_after_secs: 300,
            hard_ttl_secs: 3_600,
        };
        assert_eq!(
            IdleMonitor::effective_auto_stop_secs(&cfg, Some(&policy), false),
            300
        );
        assert_eq!(
            IdleMonitor::effective_auto_stop_secs(&cfg, None, true),
            1800
        );
        assert_eq!(
            IdleMonitor::effective_hard_ttl_secs(&cfg, Some(&policy)),
            3_600
        );
        assert_eq!(IdleMonitor::confirm_start_secs(300, &cfg), 60);
    }

    #[test]
    fn state_serialization_is_backward_compatible() {
        let old = r#"{"idle_hits":2}"#;
        let state: MonitorState = serde_json::from_str(old).expect("旧字段子集应可反序列化");
        assert_eq!(state.idle_hits, 2);
        assert_eq!(state.hard_stop_at, None);
        let json = serde_json::to_string(&MonitorState::default()).expect("序列化成功");
        assert_eq!(json, "{}");
    }

    #[test]
    fn estimates_cost_and_countdowns() {
        let cfg = CostGuardConfig::default();
        let state = ready_state(100, &cfg);
        assert_eq!(state.uptime_secs(3700), 3600);
        assert_eq!(
            IdleMonitor::estimate_cost_yuan(Some(1.5), 100, 3700),
            Some(1.5)
        );
        assert_eq!(IdleMonitor::estimate_cost_yuan(None, 100, 3700), None);
        assert_eq!(IdleMonitor::remaining_hard_secs(&state, 100), Some(14_400));
        assert_eq!(
            IdleMonitor::remaining_soft_secs(&state, &sample(400, 300), 600, &cfg),
            300
        );
    }

    #[test]
    fn view_reports_countdown_and_cost_ceiling() {
        let cfg = CostGuardConfig::default();
        let state = ready_state(100, &cfg);
        let view = IdleMonitor::view(MonitorViewParams {
            cfg: &cfg,
            state: Some(&state),
            now: 400,
            idle_secs: 300,
            is_media: false,
            price_per_hour: Some(1.2),
        });
        assert_eq!(view.remaining_soft_secs, 300);
        assert_eq!(view.remaining_hard_secs, Some(14_100));
        assert!((view.est_cost_so_far_yuan.unwrap_or(-1.0) - 0.1).abs() < 1e-9);
        assert_eq!(view.uptime_secs, 300);

        let media_view = IdleMonitor::view(MonitorViewParams {
            cfg: &cfg,
            state: None,
            now: 400,
            idle_secs: 0,
            is_media: true,
            price_per_hour: None,
        });
        assert_eq!(media_view.auto_stop_after_secs, 1800);
    }

    #[test]
    fn disabled_policy_keeps_running() {
        let cfg = CostGuardConfig::default();
        let mut state = ready_state(0, &cfg);
        let policy = AutoStopPolicy {
            enabled: false,
            auto_stop_after_secs: 600,
            hard_ttl_secs: 14_400,
        };
        assert_eq!(
            IdleMonitor::evaluate(&mut state, &sample(600, 600), &cfg, Some(&policy)),
            MonitorDecision::Keep
        );
    }
}
