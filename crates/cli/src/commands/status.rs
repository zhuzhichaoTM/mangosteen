//! `mangosteen status` / `mangosteen ps`
//!
//! 归属：**用户交互层 → 命令 `status` / `ps`**。
//!
//! `status` 给出「一眼看清整个系统」的概览：硬件、引擎、配置来源、全部部署状态。
//! `ps` 只列部署表格，适合脚本化与频繁查看。

use mangosteen_core::MnResult;

use crate::cli::Args;
use crate::commands::{build_gateway, load_config, reject_unknown_options};
use crate::output;

/// `status` 允许的选项。
const ALLOWED: &[&str] = &["config", "json", "quiet", "cost"];

/// `status` 入口。
pub fn run(args: Args) -> MnResult<i32> {
    if args.has("help") {
        print_status_help();
        return Ok(0);
    }
    reject_unknown_options(&args, ALLOWED)?;
    let gw = build_gateway(&args)?;
    let st = gw.status()?;
    // 获取全部部署记录（包括非 active 状态），用于显示全部部署
    let all_records = gw.list_deployments()?;

    if args.has("json") {
        let payload = serde_json::json!({
            "version": st.version,
            "hardware": st.hardware,
            "providers": st.providers,
            "active": st.active.iter().map(|a| serde_json::json!({
                "id": a.id,
                "model": a.model,
                "origin": a.origin.label(),
                "status": a.status.as_str(),
                "run_status": a.run_status.as_str(),
                "port": a.port,
                "remote_port": a.remote_port,
                "ready": a.ready,
            })).collect::<Vec<_>>(),
            "all": all_records.iter().map(|r| serde_json::json!({
                "id": r.plan.id,
                "model": mangosteen_core::model::ModelEntry::derive_id(&r.plan.model.name, r.plan.model.quant, r.plan.model.alias.as_deref()),
                "origin": r.plan.origin.label(),
                "status": r.status.as_str(),
                "run_status": r.run_status.as_str(),
                "port": r.plan.local_access_port(),
                "remote_port": r.plan.cloud.as_ref().map(|c| c.engine_port),
                "ready": r.run_status == mangosteen_core::state::RunStatus::Active,
                "monitor": monitor_view(&gw, r),
            })).collect::<Vec<_>>(),
        });
        println!(
            "{}",
            serde_json::to_string_pretty(&payload).unwrap_or_default()
        );
        return Ok(0);
    }

    println!("{}", output::bold("系统状态"));
    println!();
    output::print_kv(&[
        ("版本".into(), st.version.clone()),
        ("硬件".into(), st.hardware.clone()),
        (
            "云服务商".into(),
            if st.providers.is_empty() {
                output::dim("未配置（无法部署云端算力）")
            } else {
                st.providers.join(", ")
            },
        ),
        (
            "配置文件".into(),
            load_config(&args)
                .map(|(_, s)| s)
                .unwrap_or_else(|e| format!("读取失败：{e}")),
        ),
    ]);

    println!();
    println!("{}", output::bold("全部部署"));
    println!();
    print_all_deployments(&st.active, &all_records);
    if args.has("cost") {
        println!();
        println!("{}", output::bold("闲置止损（自动关机倒计时 / 费用上界）"));
        println!();
        let rows: Vec<Vec<String>> = all_records
            .iter()
            .filter(|r| r.status == mangosteen_core::state::DeploymentStatus::Ready)
            .map(|r| {
                let v = monitor_view(&gw, r);
                let soft = v
                    .get("remaining_soft_secs")
                    .and_then(|x| x.as_u64())
                    .map(|s| format!("{}s", s))
                    .unwrap_or_else(|| "-".into());
                let hard = v
                    .get("remaining_hard_secs")
                    .and_then(|x| x.as_u64())
                    .map(|s| format!("{}s", s))
                    .unwrap_or_else(|| "-".into());
                let cost = v
                    .get("est_cost_so_far_yuan")
                    .and_then(|x| x.as_f64())
                    .map(|c| format!("¥{c:.2}"))
                    .unwrap_or_else(|| "-".into());
                vec![r.plan.id.clone(), soft, hard, cost]
            })
            .collect();
        if rows.is_empty() {
            println!("  {}", output::dim("当前没有运行中的计费部署"));
        } else {
            output::print_table(
                &["部署 ID", "软回收倒计时", "云端硬上限", "已计费上界"],
                &rows,
            );
            println!(
                "  {}",
                output::dim("无真实业务请求达到阈值即自动关闭；可用 `mangosteen hold <部署ID> --minutes 30` 延期")
            );
        }
    }
    println!();
    println!(
        "  {}",
        output::dim(&format!(
            "推理入口：http://127.0.0.1:{}/v1",
            gw.config().gateway.port
        ))
    );
    println!();
    Ok(0)
}

/// 从台账监控态计算展示视图（策略口径统一在 `core::monitor`）。
fn monitor_view(
    gw: &mangosteen_gateway::Gateway,
    r: &mangosteen_core::state::DeploymentRecord,
) -> serde_json::Value {
    let now = mangosteen_core::time::now_unix();
    let idle_secs = r
        .monitor
        .as_ref()
        .and_then(|s| s.last_activity_at)
        .map(|at| (now - at).max(0) as u64)
        .unwrap_or(0);
    let view =
        mangosteen_core::monitor::IdleMonitor::view(mangosteen_core::monitor::MonitorViewParams {
            cfg: &gw.config().cost_guard,
            state: r.monitor.as_ref(),
            now,
            idle_secs,
            is_media: r
                .plan
                .cloud
                .as_ref()
                .and_then(|c| mangosteen_core::engine_catalog::get(c.engine.engine))
                .is_some_and(|d| d.media_provider.is_some()),
            price_per_hour: r.plan.cloud.as_ref().and_then(|c| c.max_price_per_hour),
        });
    serde_json::json!({
        "enabled": view.enabled,
        "auto_stop_after_secs": view.auto_stop_after_secs,
        "hard_ttl_secs": view.hard_ttl_secs,
        "last_activity_at": view.last_activity_at,
        "ready_at": view.ready_at,
        "hard_stop_at": view.hard_stop_at,
        "uptime_secs": view.uptime_secs,
        "remaining_soft_secs": view.remaining_soft_secs,
        "remaining_hard_secs": view.remaining_hard_secs,
        "est_cost_so_far_yuan": view.est_cost_so_far_yuan,
        "auto_stop_reason": view.auto_stop_reason,
        "idle_hits": view.idle_hits,
    })
}

/// 部署表格列：不展示 API Key（安全红线：终端不回显密钥，也不显示掩码占位符）。
/// 需要密钥时请查看本机 `gateway.key` 配置文件。
const DEPLOY_COLUMNS: &[&str] = &[
    "部署 ID",
    "模型",
    "算力来源",
    "状态",
    "运行状态",
    "本地端口",
    "远端端口",
    "健康",
];

/// 活跃部署行（与 DEPLOY_COLUMNS 一一对应）。
fn active_row(a: &mangosteen_gateway::ActiveDeployment) -> Vec<String> {
    vec![
        a.id.clone(),
        a.model.clone(),
        a.origin.label(),
        a.status.as_str().to_string(),
        a.run_status.as_str().to_string(),
        a.port.map(|p| p.to_string()).unwrap_or_else(|| "-".into()),
        a.remote_port
            .map(|p| p.to_string())
            .unwrap_or_else(|| "-".into()),
        if a.ready { "就绪" } else { "未就绪" }.to_string(),
    ]
}

/// 历史部署行（与 DEPLOY_COLUMNS 一一对应）。
fn inactive_row(r: &mangosteen_core::state::DeploymentRecord) -> Vec<String> {
    let model_id = mangosteen_core::model::ModelEntry::derive_id(
        &r.plan.model.name,
        r.plan.model.quant,
        r.plan.model.alias.as_deref(),
    );
    vec![
        r.plan.id.clone(),
        model_id,
        r.plan.origin.label(),
        r.status.as_str().to_string(),
        r.run_status.as_str().to_string(),
        r.plan
            .local_access_port()
            .map(|p| p.to_string())
            .unwrap_or_else(|| "-".into()),
        r.plan
            .cloud
            .as_ref()
            .map(|c| c.engine_port.to_string())
            .unwrap_or_else(|| "-".into()),
        if r.run_status == mangosteen_core::state::RunStatus::Active {
            "就绪".to_string()
        } else {
            "未就绪".to_string()
        },
    ]
}

/// 打印全部部署表（包含 active 和非 active 部署）。
fn print_all_deployments(
    active: &[mangosteen_gateway::ActiveDeployment],
    all_records: &[mangosteen_core::state::DeploymentRecord],
) {
    if all_records.is_empty() {
        println!("  {}", output::dim("当前没有部署记录"));
        println!(
            "  {}",
            output::dim("执行 `mangosteen deploy <模型>` 开始部署")
        );
        return;
    }

    // 先显示 active 部署（带完整信息）
    if !active.is_empty() {
        println!("{}", output::bold("活跃部署（正在运行）："));
        println!();
        let rows: Vec<Vec<String>> = active.iter().map(active_row).collect();
        output::print_table(DEPLOY_COLUMNS, &rows);
        println!();
    }

    // 再显示非 active 部署（已停止/失败/销毁等）
    let inactive: Vec<&mangosteen_core::state::DeploymentRecord> = all_records
        .iter()
        .filter(|r| {
            !matches!(
                r.status,
                mangosteen_core::state::DeploymentStatus::Provisioning
                    | mangosteen_core::state::DeploymentStatus::Ready
            )
        })
        .collect();

    if !inactive.is_empty() {
        println!("{}", output::bold("历史部署（已停止/失败/销毁）："));
        println!();
        let rows: Vec<Vec<String>> = inactive.iter().map(|r| inactive_row(r)).collect();
        output::print_table(DEPLOY_COLUMNS, &rows);
    }
}

/// 打印 status 子命令帮助。
fn print_status_help() {
    println!("mangosteen status [选项]");
    println!();
    println!("查看网关与部署状态。");
    println!();
    println!("{}", output::bold("选项"));
    println!("  {:<w$}  以 JSON 输出（便于脚本处理）", "--json", w = 22);
    println!("  {:<w$}  抑制 banner 与进度提示", "--quiet", w = 22);
    println!(
        "  {:<w$}  显示自动关机倒计时与累计费用上界",
        "--cost",
        w = 22
    );
    println!();
    println!("{}", output::bold("示例"));
    println!("  mangosteen status");
    println!("  mangosteen status --cost");
    println!("  mangosteen status --json");
    println!();
    println!("输出包含：版本、硬件信息、云服务商、活跃部署列表（ID、模型、算力来源、状态、端口、健康）。");
    println!("更多信息：docs/USAGE.md");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allowed_options_reject_typos() {
        // 用带值的拼错选项（布尔形式的拼错会在解析期就因缺值报错）
        let a =
            crate::cli::parse_args(&["status".to_string(), "--formt".to_string(), "x".to_string()])
                .unwrap();
        let e = reject_unknown_options(&a, ALLOWED).unwrap_err();
        assert!(e.to_string().contains("--formt"), "got {e}");
    }

    #[test]
    fn deploy_table_never_shows_api_key_or_mask() {
        assert!(!DEPLOY_COLUMNS.iter().any(|c| c.contains("API Key")));
        let secret = "47732cbb4f1ca0419b73d451c8988e1638c24b75b73c74aed3dd0b44527eca8a";
        let a = mangosteen_gateway::ActiveDeployment {
            id: "dep-test-qwen".into(),
            model: "qwen3.8-27b-uncensored".into(),
            origin: mangosteen_core::plan::ComputeOrigin::Cloud {
                provider: "compshare".into(),
                instance_id: "uhost-test".into(),
            },
            status: mangosteen_core::state::DeploymentStatus::Ready,
            ready: true,
            run_status: mangosteen_core::state::RunStatus::Active,
            port: Some(11435),
            remote_port: Some(8080),
            tls: true,
            api_key: Some(secret.into()),
        };
        let row = active_row(&a);
        assert_eq!(row.len(), DEPLOY_COLUMNS.len());
        let joined = row.join("|");
        assert!(!joined.contains(secret), "状态表不得回显密钥原文");
        assert!(!joined.contains("********"), "状态表不得显示掩码占位符");
    }
}
