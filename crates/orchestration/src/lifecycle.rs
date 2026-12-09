//! 部署生命周期：停止服务（保留节点）、恢复服务、中止回滚与整体关停。
//!
//! 归属：第三层 · 编排调度核心。
//! `Orchestrator` 的字段在 `super` 中定义，子模块可直接访问。

use std::time::{Duration, Instant};

use super::*;
use crate::deployment::{DeviceTarget, UnloadOutcome};
mod lifecycle_core;
mod lifecycle_start;
mod lifecycle_stop;
mod lifecycle_unload;

/// 超时回滚用的 SSH 目标兜底：台账里没有 SSH 信息时返回占位目标，
/// 让 `rollback_failed_cloud` 的「按模型名停进程」尽力而为（失败只记日志）。
///
/// 真实 SSH 目标在正常部署路径上由 `PreparedCloud` 内存持有；看门狗只能
/// 从台账恢复，故此处构造「仅 host/port/user」的目标——密钥认证走默认
/// `~/.ssh` 查找，与部署期 `ssh-copy-id` 写入的位置一致。
///
/// 注意：这个函数只在 `tunnel_target_for` 推导不出来时才用到（比如
/// 厂商实例的 SSH 信息还没回写台账）。host 为空时 SSH 必然失败，
/// 但 `rollback_failed_cloud` 对进程停止失败是容忍的，不会中断关机流程。
fn fallback_ssh_for(rec: &DeploymentRecord) -> mangosteen_engine::remote::SshTarget {
    let cloud = rec.plan.cloud.as_ref();
    mangosteen_engine::remote::SshTarget {
        host: cloud.and_then(|c| c.node_ip.clone()).unwrap_or_default(),
        port: cloud.and_then(|c| c.node_ssh_port).unwrap_or(22),
        user: cloud
            .and_then(|c| c.node_ssh_user.clone())
            .unwrap_or_else(|| "root".to_string()),
        password: None,
        privilege_password: None,
        identity_file: None,
    }
}

/// 台账记录的「实例占用视图」：过滤共享部署所需的最小投影。
struct InstanceRef {
    id: String,
    provider: String,
    instance_id: String,
    status: String,
}

/// 从实例占用视图中筛出共享同一 `provider/instance_id` 的其他部署（纯函数）。
///
/// 判据与 [`Orchestrator::stop`] 一致；终态（stopped/destroyed）不占实例。
fn filter_other_deployments_on_instance(
    records: &[InstanceRef],
    provider: &str,
    instance_id: &str,
    exclude_id: &str,
) -> Vec<(String, String)> {
    records
        .iter()
        .filter(|r| r.id != exclude_id)
        .filter(|r| r.provider == provider && r.instance_id == instance_id)
        .filter(|r| !matches!(r.status.as_str(), "stopped" | "destroyed"))
        .map(|r| (r.id.clone(), r.status.clone()))
        .collect()
}

#[cfg(test)]
#[path = "lifecycle_tests.rs"]
mod tests;
