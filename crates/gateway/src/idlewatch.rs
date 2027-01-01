//! 闲置算力止损后台执行器（Idle Cost Guard）。
//!
//! 归属：**API 网关层**（与 `runprobe` / `deploywatch` 同级的后台维护线程）。
//!
//! ## 职责边界（军规：策略不散落）
//!
//! 本文件**不含任何阈值、时长或迟滞判断**，只做三件事：
//!
//! 1. 采集三态信号（网关 `ActivityRegistry`、`EnginePlugin::probe_activity`、
//!    `platform::remote_ssh::gpu_activity_snapshot` 按节点缓存）；
//! 2. 调 `core::monitor::IdleMonitor::evaluate()` 取得 `MonitorDecision`；
//! 3. 按决策执行 `Orchestrator::stop()` / 云端定时关机设置与续期 / 取消。
//!
//! 全部策略与状态定义在 `crates/core/src/monitor.rs`，调参只改那一个文件。
//!
//! ## 为什么不等到「部署成功」才启动
//!
//! `spawn_idle_watch` 随网关启动常驻，每轮重扫台账：进程重启后从
//! `DeploymentRecord.monitor` 读回计时状态，不重新计时；首次遇到的历史
//! `Ready` 记录也会补建监控态与云端硬保险，覆盖老部署与孤儿风险。

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use mangosteen_core::monitor::{
    ActivityRegistry, ActivityState, AutoStopPolicy, CostGuardConfig, IdleMonitor, MonitorDecision,
    MonitorSample, MonitorState,
};
use mangosteen_core::state::{DeploymentRecord, DeploymentStatus};
use mangosteen_core::time::now_unix;
use mangosteen_platform::remote::{gpu_activity_snapshot, GpuActivity, SshTarget};

use crate::gateway::Gateway;

/// SSH 目标与厂商描述的缓存时长（避免每轮 describe 触发 226619 限频）。
const TARGET_TTL: Duration = Duration::from_secs(900);

/// 按节点缓存的远端信息。
struct NodeCache {
    target: SshTarget,
    fetched: Instant,
    gpu_at: Option<Instant>,
    gpu_state: ActivityState,
}

/// 决策执行上下文（军规十一：函数入参 ≤5）。
struct DecisionContext<'a> {
    record: &'a DeploymentRecord,
    decision: MonitorDecision,
    key: &'a str,
    provider: &'a str,
    instance_id: &'a str,
}

/// 信号采集参数对象（军规十一：函数入参 ≤5）。
struct SampleParams<'a> {
    gw: &'a Gateway,
    record: &'a DeploymentRecord,
    state: &'a MonitorState,
    cfg: &'a CostGuardConfig,
    ready: &'a [DeploymentRecord],
    now: i64,
}

/// 闲置止损执行器状态（仅网关进程内可见）。
pub struct IdleWatch {
    activity: Arc<Mutex<ActivityRegistry>>,
    model_index: Arc<RwLock<BTreeMap<String, String>>>,
    nodes: BTreeMap<String, NodeCache>,
    /// 本轮期望的云端定时关机截止时刻（节点键 → Unix 秒）
    scheduled: BTreeMap<String, i64>,
    /// 已成功提交到厂商的截止时刻，避免每轮重复调用厂商 API
    submitted: BTreeMap<String, i64>,
    last_persist: Instant,
}

impl IdleWatch {
    pub fn new(
        activity: Arc<Mutex<ActivityRegistry>>,
        model_index: Arc<RwLock<BTreeMap<String, String>>>,
    ) -> Self {
        Self {
            activity,
            model_index,
            nodes: BTreeMap::new(),
            scheduled: BTreeMap::new(),
            submitted: BTreeMap::new(),
            last_persist: Instant::now(),
        }
    }

    /// 启动后台线程；与 `runprobe`、`deploywatch` 同生命周期。
    pub fn spawn(
        gateway: Arc<Gateway>,
        activity: Arc<Mutex<ActivityRegistry>>,
        model_index: Arc<RwLock<BTreeMap<String, String>>>,
    ) -> std::thread::JoinHandle<()> {
        std::thread::Builder::new()
            .name("mn-idle-watch".to_string())
            .spawn(move || {
                let mut watch = Self::new(activity, model_index);
                loop {
                    let interval =
                        Duration::from_secs(gateway.config().cost_guard.probe_interval_secs.max(1));
                    watch.tick(gateway.as_ref());
                    std::thread::sleep(interval);
                }
            })
            .unwrap_or_else(|e| {
                eprintln!("[idle-watch] 启动失败，自动止损仅依赖云端定时关机：{e}");
                std::thread::spawn(|| {})
            })
    }

    /// 一轮扫描。
    fn tick(&mut self, gw: &Gateway) {
        let cfg = gw.config().cost_guard.clone();
        if !cfg.enabled {
            return;
        }
        let Ok(records) = gw.list_deployments() else {
            return;
        };
        let ready: Vec<DeploymentRecord> = records
            .iter()
            .filter(|r| r.status == DeploymentStatus::Ready)
            .cloned()
            .collect();
        let now = now_unix();
        self.rebuild_model_index(&ready);

        let mut live_nodes = BTreeSet::new();
        for record in &ready {
            let Some((provider, instance_id)) = node_identity(record) else {
                // 本地部署不产生云端算力费用，不参与自动关机。
                continue;
            };
            let key = format!("{provider}/{instance_id}");
            live_nodes.insert(key.clone());

            let mut state = record.monitor.clone().unwrap_or_default();
            let was_fresh = state.ready_at.is_none();
            if was_fresh {
                if state.policy_override.is_none() && is_media_record(record) {
                    state.policy_override = Some(AutoStopPolicy {
                        enabled: true,
                        auto_stop_after_secs: cfg.media_auto_stop_after_secs,
                        hard_ttl_secs: cfg.hard_ttl_secs,
                    });
                }
                let policy = state.policy_override.clone();
                IdleMonitor::on_ready(&mut state, now, &cfg, policy.as_ref());
            }
            {
                let reg = self.activity.lock().expect("activity lock");
                reg.merge_into(&mut state, &record.plan.id, now);
            }

            let sample = self.build_sample(SampleParams {
                gw,
                record,
                state: &state,
                cfg: &cfg,
                ready: &ready,
                now,
            });
            let policy = state.policy_override.clone();
            let decision = IdleMonitor::evaluate(&mut state, &sample, &cfg, policy.as_ref());
            if state.idle_hits == 0
                && record
                    .monitor
                    .as_ref()
                    .is_some_and(|prev| prev.idle_hits > 0)
            {
                eprintln!(
                    "[idle-watch] {}：活跃信号清零迟滞（gateway_idle={:?}s inflight={} engine={:?} gpu={:?}）",
                    record.plan.id,
                    sample.gateway_idle_secs,
                    sample.inflight_requests,
                    sample.engine_activity,
                    sample.gpu_activity
                );
            }
            if std::env::var_os("MANGOSTEEN_DEBUG_IDLE_WATCH").is_some() {
                eprintln!(
                    "[idle-watch] {}：gateway_idle={:?}s inflight={} engine={:?} gpu={:?} other_active={} hits={} decision={:?}",
                    record.plan.id,
                    sample.gateway_idle_secs,
                    sample.inflight_requests,
                    sample.engine_activity,
                    sample.gpu_activity,
                    sample.other_active_on_node,
                    state.idle_hits,
                    decision
                );
            }
            // 同一实例上所有部署取最晚硬截止，避免先到期的部署提前关掉共享机器；
            // 用户显式 --off 的部署不设置云端定时关机。
            if policy.map(|p| p.enabled).unwrap_or(true) {
                if let Some(deadline) = state.hard_stop_at {
                    self.plan_cloud_schedule(&key, deadline);
                }
            }
            // 必须先落盘本轮判定结果（含 Reap 写入的 idle_hits / auto_stop_reason），
            // 再执行 stop()：否则 stop() 将状态置为 Stopped 后，persist 会因状态不再 Ready 而跳过。
            let changed = was_fresh
                || self.last_persist.elapsed() >= Duration::from_secs(cfg.probe_interval_secs)
                || state != record.monitor.clone().unwrap_or_default();
            if changed {
                self.persist(gw, record, &state, now);
                self.last_persist = std::time::Instant::now();
            }
            self.apply_decision(
                gw,
                DecisionContext {
                    record,
                    decision,
                    key: &key,
                    provider: &provider,
                    instance_id: &instance_id,
                },
            );
        }
        self.flush_cloud_schedules(gw);
        self.cancel_stale_schedules(gw, &live_nodes);
        if self.last_persist.elapsed() >= Duration::from_secs(cfg.probe_interval_secs) {
            self.last_persist = Instant::now();
        }
    }

    fn rebuild_model_index(&mut self, ready: &[DeploymentRecord]) {
        let mut index = BTreeMap::new();
        let mut alive = BTreeSet::new();
        for r in ready {
            alive.insert(r.plan.id.clone());
            let model_id = mangosteen_core::model::ModelEntry::derive_id(
                &r.plan.model.name,
                r.plan.model.quant,
                r.plan.model.alias.as_deref(),
            );
            index.insert(model_id, r.plan.id.clone());
        }
        if let Ok(mut guard) = self.model_index.write() {
            *guard = index;
        }
        if let Ok(mut reg) = self.activity.lock() {
            reg.retain(&alive);
        }
    }

    fn build_sample(&mut self, p: SampleParams<'_>) -> MonitorSample {
        let SampleParams {
            gw,
            record,
            state,
            cfg,
            ready,
            now,
        } = p;
        let (inflight, gateway_idle_secs) = {
            let reg = self.activity.lock().expect("activity lock");
            (
                reg.inflight(&record.plan.id),
                reg.idle_secs(&record.plan.id, now)
                    .or_else(|| state.last_activity_at.map(|at| (now - at).max(0) as u64)),
            )
        };
        let engine_activity = self.engine_activity(gw, record);
        let node_key = node_identity(record).map(|(p, i)| format!("{p}/{i}"));
        let gpu_activity = node_key
            .as_deref()
            .map(|key| self.gpu_state(gw, key, record, cfg))
            .unwrap_or(ActivityState::Unknown);

        let other_active_on_node = ready.iter().any(|other| {
            other.plan.id != record.plan.id
                && other.status.is_active()
                && node_identity(other) == node_identity(record)
        });
        MonitorSample {
            now_unix: now,
            gateway_idle_secs,
            inflight_requests: inflight,
            engine_activity,
            gpu_activity,
            other_active_on_node,
            // 云端部署有厂商实例即视为可计费；实例已关机时 stop() 自带幂等保护。
            node_running: node_key.is_some(),
            // 台账只存预算上限价，用其作费用上界估算，不伪报精确账单。
            price_per_hour: record
                .plan
                .cloud
                .as_ref()
                .and_then(|c| c.max_price_per_hour),
        }
    }

    fn engine_activity(&self, gw: &Gateway, record: &DeploymentRecord) -> ActivityState {
        let Some(cloud) = record.plan.cloud.as_ref() else {
            return ActivityState::Unknown;
        };
        let Some(port) = record.plan.local_access_port() else {
            return ActivityState::Unknown;
        };
        let Some(plugin) = gw.engines_registry().by_name(cloud.engine.engine.id()) else {
            return ActivityState::Unknown;
        };
        plugin.probe_activity("127.0.0.1", port, cloud.api_key.as_deref(), cloud.tls)
    }

    fn gpu_state(
        &mut self,
        gw: &Gateway,
        key: &str,
        record: &DeploymentRecord,
        cfg: &CostGuardConfig,
    ) -> ActivityState {
        let now = Instant::now();
        let interval = Duration::from_secs(cfg.gpu_probe_interval_secs.max(1));
        if let Some(cache) = self.nodes.get(key) {
            if cache
                .gpu_at
                .is_some_and(|at| now.duration_since(at) < interval)
            {
                return cache.gpu_state;
            }
        }
        let Some((provider, instance_id)) = node_identity(record) else {
            return ActivityState::Unknown;
        };
        let target = match self.ensure_target(gw, key, &provider, &instance_id) {
            Some(t) => t,
            None => return ActivityState::Unknown,
        };
        let state = match gpu_activity_snapshot(&target) {
            GpuActivity::Busy => ActivityState::Busy,
            GpuActivity::Idle => ActivityState::Idle,
            GpuActivity::Unknown => ActivityState::Unknown,
        };
        if let Some(cache) = self.nodes.get_mut(key) {
            cache.gpu_at = Some(now);
            cache.gpu_state = state;
        }
        state
    }

    /// 缓存 SSH 目标 15 分钟；失败时清缓存以便下轮重试。
    fn ensure_target(
        &mut self,
        gw: &Gateway,
        key: &str,
        provider: &str,
        instance_id: &str,
    ) -> Option<SshTarget> {
        if let Some(cache) = self.nodes.get(key) {
            if cache.fetched.elapsed() < TARGET_TTL {
                return Some(cache.target.clone());
            }
        }
        match gw.cloud_ssh_target(provider, instance_id) {
            Ok(target) => {
                self.nodes.insert(
                    key.to_string(),
                    NodeCache {
                        target: target.clone(),
                        fetched: Instant::now(),
                        gpu_at: None,
                        gpu_state: ActivityState::Unknown,
                    },
                );
                Some(target)
            }
            Err(e) => {
                self.nodes.remove(key);
                eprintln!("[idle-watch] 无法获取 {key} 的 SSH 目标：{e}");
                None
            }
        }
    }

    fn apply_decision(&mut self, gw: &Gateway, ctx: DecisionContext<'_>) {
        let DecisionContext {
            record,
            decision,
            key,
            provider,
            instance_id,
        } = ctx;
        match decision {
            MonitorDecision::Keep => {}
            MonitorDecision::Observe => {
                eprintln!(
                    "[idle-watch] {}：辅助信号测不准，观望（云端硬保险仍生效）",
                    record.plan.id
                );
            }
            MonitorDecision::Warn { remaining_secs } => {
                eprintln!(
                    "[idle-watch] {}：{} 秒后无业务活动将自动关闭（可用 hold 延期）",
                    record.plan.id, remaining_secs
                );
            }
            MonitorDecision::RenewHardStop { deadline_unix } => {
                self.plan_cloud_schedule(key, deadline_unix);
            }
            MonitorDecision::Reap(reason) => {
                eprintln!(
                    "[idle-watch] {}：命中 {}，执行自动关闭",
                    record.plan.id,
                    reason.as_str()
                );
                match gw.stop(&record.plan.id) {
                    Ok(()) => {
                        self.scheduled.remove(key);
                        self.submitted.remove(key);
                        if let Err(e) = gw.cancel_instance_scheduled_stop(provider, instance_id) {
                            eprintln!("[idle-watch] 取消 {key} 定时关机失败：{e}");
                        }
                    }
                    Err(e) => {
                        eprintln!(
                            "[idle-watch] {} 自动关闭失败（下轮重试，云端硬保险兜底）：{e}",
                            record.plan.id
                        );
                    }
                }
            }
        }
    }

    /// 记录本轮期望的最晚云端关机时刻；实际调用在 `flush_cloud_schedules` 合并后执行。
    fn plan_cloud_schedule(&mut self, key: &str, deadline: i64) {
        let entry = self.scheduled.entry(key.to_string()).or_insert(deadline);
        if deadline > *entry {
            *entry = deadline;
        }
    }

    /// 统一提交云端定时关机：同实例多部署只调用一次，且截止时刻无实质变化不重复调用。
    fn flush_cloud_schedules(&mut self, gw: &Gateway) {
        let now = now_unix();
        let pending: Vec<(String, String, String, i64)> = self
            .scheduled
            .iter()
            .filter(|(k, &deadline)| {
                self.submitted
                    .get(*k)
                    .map_or(true, |&old| deadline > old + 60)
            })
            .map(|(k, &deadline)| {
                let (provider, instance_id) = k.split_once('/').unwrap_or(("", ""));
                (
                    k.clone(),
                    provider.to_string(),
                    instance_id.to_string(),
                    deadline,
                )
            })
            .collect();
        for (key, provider, instance_id, deadline) in pending {
            if provider.is_empty() || instance_id.is_empty() || deadline <= now {
                continue;
            }
            match gw.schedule_instance_stop(&provider, &instance_id, deadline) {
                Ok(at) => {
                    self.submitted.insert(key, at);
                }
                Err(e) => {
                    // 定时关机失败不阻断业务；下轮会重试，本地软回收仍可用。
                    eprintln!("[idle-watch] {key} 设置云端定时关机失败：{e}");
                }
            }
        }
    }

    fn cancel_stale_schedules(&mut self, gw: &Gateway, live_nodes: &BTreeSet<String>) {
        let stale: Vec<String> = self
            .scheduled
            .keys()
            .filter(|k| !live_nodes.contains(*k))
            .cloned()
            .collect();
        for key in stale {
            if let Some((provider, instance_id)) = key.split_once('/') {
                if let Err(e) = gw.cancel_instance_scheduled_stop(provider, instance_id) {
                    eprintln!("[idle-watch] 清理 {key} 定时关机失败：{e}");
                }
            }
            self.scheduled.remove(&key);
            self.submitted.remove(&key);
        }
    }

    fn persist(&self, gw: &Gateway, record: &DeploymentRecord, state: &MonitorState, _now: i64) {
        // 读取最新台账再写入：stop() 等状态机操作可能与周期持久化并发，
        // 直接回写本轮开始时克隆的 Ready 记录会把 Stopped 覆盖回 ready。
        let Ok(Some(mut latest)) = gw.state().get(&record.plan.id) else {
            return;
        };
        if latest.status != DeploymentStatus::Ready {
            return;
        }
        latest.monitor = Some(state.clone());
        // 不改写 updated_at：runprobe 用它做同模型最新记录判定，周期持久化不应干扰状态机。
        if let Err(e) = gw.state().upsert(latest) {
            eprintln!("[idle-watch] 持久化 {} 监控态失败：{e}", record.plan.id);
        }
    }
}

/// 提取云端实例身份；本地/无实例部署返回 `None`。
pub(crate) fn node_identity(record: &DeploymentRecord) -> Option<(String, String)> {
    let mangosteen_core::plan::ComputeOrigin::Cloud {
        provider,
        instance_id,
    } = &record.plan.origin;
    if provider.trim().is_empty() || instance_id.trim().is_empty() {
        return None;
    }
    Some((provider.clone(), instance_id.clone()))
}

/// 是否媒体类部署（按引擎 descriptor 能力判定，零引擎名硬编码）。
pub(crate) fn is_media_record(record: &DeploymentRecord) -> bool {
    record
        .plan
        .cloud
        .as_ref()
        .and_then(|c| mangosteen_core::engine_catalog::get(c.engine.engine))
        .is_some_and(|d| d.media_provider.is_some())
}

/// 由请求体提取客户端指定的模型 ID（用于活跃度归属）。
pub(crate) fn model_hint(body: &[u8]) -> Option<String> {
    let v: serde_json::Value = serde_json::from_slice(body).ok()?;
    v.get("model")?
        .as_str()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty() && s != "auto")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_hint_ignores_auto_and_invalid_json() {
        assert_eq!(
            model_hint(br#"{"model":"qwen2.5-0.5b"}"#).as_deref(),
            Some("qwen2.5-0.5b")
        );
        assert_eq!(model_hint(br#"{"model":"auto"}"#), None);
        assert_eq!(model_hint(b"not-json"), None);
    }
}
