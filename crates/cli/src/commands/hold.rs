//! `mangosteen hold <部署ID>` — 临时延期或关闭自动止损。
//!
//! 归属：**用户交互层 → 命令 `hold`**。
//!
//! 仅通过网关门面与台账操作，不复制任何判定策略（策略在 `core::monitor`）。

use crate::cli::Args;
use crate::commands::{build_gateway, reject_unknown_options};
use crate::output;
use mangosteen_core::monitor::{AutoStopPolicy, IdleMonitor, MonitorState};
use mangosteen_core::{MnError, MnResult};

const ALLOWED: &[&str] = &["config", "minutes", "off", "quiet", "json"];

pub fn run(args: Args) -> MnResult<i32> {
    if args.has("help") {
        print_help();
        return Ok(0);
    }
    reject_unknown_options(&args, ALLOWED)?;
    let id = args
        .pos(1)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            MnError::bad_request("缺少部署 ID。用法：mangosteen hold <部署ID> [--minutes 30]")
        })?;
    let gw = build_gateway(&args)?;
    let mut record = gw
        .state()
        .get(id)?
        .ok_or_else(|| MnError::bad_request(format!("部署 `{id}` 不存在")))?;
    if record.status != mangosteen_core::state::DeploymentStatus::Ready {
        return Err(MnError::bad_request(format!(
            "部署 `{id}` 当前状态为 {}，只有 ready 部署可以延期",
            record.status.as_str()
        )));
    }
    let cfg = gw.config().cost_guard.clone();
    let now = mangosteen_core::time::now_unix();
    let state = record.monitor.get_or_insert_with(MonitorState::default);

    if args.has("off") {
        state.policy_override = Some(AutoStopPolicy {
            enabled: false,
            auto_stop_after_secs: cfg.auto_stop_after_secs,
            hard_ttl_secs: cfg.hard_ttl_secs,
        });
        let cloud_identity = match &record.plan.origin {
            mangosteen_core::plan::ComputeOrigin::Cloud {
                provider,
                instance_id,
            } => Some((provider.clone(), instance_id.clone())),
        };
        gw.state().upsert(record)?;
        if let Some((provider, instance_id)) = cloud_identity {
            let others = gw
                .state()
                .list()
                .unwrap_or_default()
                .into_iter()
                .any(|other| {
                    other.plan.id != id
                        && other.status.is_active()
                        && matches!(
                            &other.plan.origin,
                            mangosteen_core::plan::ComputeOrigin::Cloud {
                                provider: p,
                                instance_id: i
                            } if p == &provider && i == &instance_id
                        )
                });
            if !others {
                if let Err(e) = gw.cancel_instance_scheduled_stop(&provider, &instance_id) {
                    output::print_warning(&format!("取消云端定时关机失败：{e}"));
                }
            }
        }
        output::print_warning("已关闭该部署的自动止损，忘记关节点将持续计费，请务必手动 stop。");
        return Ok(0);
    }

    let minutes = args.get_num::<u64>("minutes")?.unwrap_or(30);
    if minutes == 0 || minutes > 24 * 60 {
        return Err(MnError::bad_request("--minutes 需在 1 ~ 1440 之间"));
    }
    let extend = minutes.saturating_mul(60) as i64;
    state.protected_until = Some(
        now.saturating_add(extend)
            .max(state.protected_until.unwrap_or(0)),
    );
    state.last_activity_at = Some(now);
    state.idle_hits = 0;
    state.warned_at = None;
    let new_deadline =
        now + IdleMonitor::effective_hard_ttl_secs(&cfg, state.policy_override.as_ref()) as i64;
    if state.hard_stop_at.map_or(true, |old| new_deadline > old) {
        state.hard_stop_at = Some(new_deadline);
    }
    let deadline = state.hard_stop_at;
    let cloud_identity = match &record.plan.origin {
        mangosteen_core::plan::ComputeOrigin::Cloud {
            provider,
            instance_id,
        } => Some((provider.clone(), instance_id.clone())),
    };
    gw.state().upsert(record)?;
    if let (Some((provider, instance_id)), Some(at)) = (cloud_identity, deadline) {
        if let Err(e) = gw.schedule_instance_stop(&provider, &instance_id, at) {
            output::print_warning(&format!("云端定时关机延期同步失败（下轮监控会重试）：{e}"));
        }
    }
    if args.has("json") {
        println!(
            "{}",
            serde_json::json!({ "id": id, "protected_minutes": minutes, "hard_stop_at": deadline })
        );
    } else {
        output::print_info(&format!(
            "已为 `{id}` 延长 {minutes} 分钟，云端硬上限截止 Unix {deadline:?}"
        ));
    }
    Ok(0)
}

fn print_help() {
    println!("mangosteen hold <部署ID> [选项]");
    println!();
    println!("临时推迟自动关机，或对长驻任务显式关闭自动止损。");
    println!();
    println!("{}", output::bold("选项"));
    println!(
        "  {:<w$}  延期分钟数（默认 30，最大 1440）",
        "--minutes <N>",
        w = 22
    );
    println!("  {:<w$}  关闭该部署的自动止损（不推荐）", "--off", w = 22);
    println!("  {:<w$}  以 JSON 输出", "--json", w = 22);
    println!();
    println!("{}", output::bold("示例"));
    println!("  mangosteen hold dep-xxx --minutes 30");
    println!("  mangosteen hold dep-xxx --off");
}
