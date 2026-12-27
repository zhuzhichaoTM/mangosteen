//! `mangosteen stop`
//!
//! 归属：**用户交互层 → 命令 `stop`**。
//!
//! ## 安全考量
//!
//! 停止云端部署会关闭计费实例（保留实例与磁盘，不销毁），仍会中断在线推理。因此：
//!
//! * `stop <id>` 只停一个，不 `--all` 时不确认；
//! * `stop --all` 先列出将要停止的部署，要求 `--yes` 确认；
//! * 有云端部署时额外提示计费影响。

use mangosteen_core::MnResult;

use crate::cli::Args;
use crate::commands::{build_gateway, reject_unknown_options, state_store};
use crate::output;

/// 允许的选项。
const ALLOWED: &[&str] = &["config", "all", "yes", "json", "quiet"];

/// 入口。
pub fn run(args: Args) -> MnResult<i32> {
    if args.has("help") {
        print_stop_help();
        return Ok(0);
    }
    reject_unknown_options(&args, ALLOWED)?;

    let all = args.has("all");
    let target = args.pos(1).map(|s| s.to_string());

    if !all && target.is_none() {
        return Err(mangosteen_core::MnError::bad_request(
            "请指定部署 ID，或使用 --all 停止全部。用法：mangosteen stop <部署ID> | --all",
        ));
    }

    // --all 且未 --yes：先展示再要求确认
    if all && !args.has("yes") {
        let store = state_store(&args)?;
        let active = store.list_active()?;
        if active.is_empty() {
            output::print_info("没有需要停止的部署");
            return Ok(0);
        }
        println!("{}", output::bold("将要停止以下部署："));
        let rows: Vec<Vec<String>> = active
            .iter()
            .map(|r| {
                vec![
                    r.plan.id.clone(),
                    r.plan.model.name.clone(),
                    r.plan.origin.label(),
                    r.status.as_str().to_string(),
                ]
            })
            .collect();
        output::print_table(&["部署 ID", "模型", "算力来源", "状态"], &rows);

        // 纯云端架构：停止云端部署会关闭实例（保留实例与磁盘，不销毁），
        // 计费立即停止；文案须与 `Orchestrator::teardown` 的真实语义一致。
        let has_cloud = active.iter().any(|r| {
            matches!(
                r.plan.origin,
                mangosteen_core::plan::ComputeOrigin::Cloud { .. }
            )
        });
        if has_cloud {
            println!();
            output::print_warning(
                "其中包含云端部署：停止会关闭实例并停止计费（保留实例、磁盘与已缓存权重，不销毁）",
            );
        }
        println!();
        println!(
            "  确认执行请加 {} 重试：{}",
            output::paint("--yes", output::Color::Cyan),
            output::bold("mangosteen stop --all --yes")
        );
        return Ok(2);
    }

    let gw = build_gateway(&args)?;

    if all {
        let errors = gw.stop_all();
        if errors.is_empty() {
            output::print_success("全部部署已停止");
            return Ok(0);
        }
        for (id, msg) in &errors {
            output::print_warning(&format!("{id} 停止失败：{msg}"));
        }
        return Ok(1);
    }

    let id = target.expect("target required");
    match gw.stop(&id) {
        Ok(()) => {
            output::print_success(&format!("部署 {id} 已停止，资源已释放"));
            // P2 stop 提示（2026-11-19）：密文与密钥已 shred 销毁，其余
            // 数据（OS 卷/日志）随实例保留——销毁实例可彻底清除。
            println!();
            println!("  说明：模型密文与解密密钥已安全销毁（shred）。");
            println!("  实例磁盘保留其余数据（日志等）；如需彻底清除，");
            println!("  请销毁该实例（mangosteen cloud instances destroy）。");
            Ok(0)
        }
        Err(e) => Err(e),
    }
}

/// 打印 stop 子命令帮助。
fn print_stop_help() {
    println!("mangosteen stop <部署ID> | --all [选项]");
    println!();
    println!("停止部署并释放云端资源。");
    println!();
    println!("{}", output::bold("位置参数"));
    println!(
        "  {:<w$}  要停止的部署 ID（可用 `mangosteen status` 查看）",
        "<部署ID>",
        w = 22
    );
    println!();
    println!("{}", output::bold("选项"));
    println!("  {:<w$}  停止全部活跃部署", "--all", w = 22);
    println!(
        "  {:<w$}  免确认直接执行（与 --all 配合使用）",
        "--yes",
        w = 22
    );
    println!("  {:<w$}  以 JSON 输出（便于脚本处理）", "--json", w = 22);
    println!("  {:<w$}  抑制 banner 与进度提示", "--quiet", w = 22);
    println!();
    println!("{}", output::bold("示例"));
    println!("  mangosteen stop dep-1a1c8xxxx --yes");
    println!("  mangosteen stop --all --yes");
    println!();
    println!("注意：停止云端部署会停止 GPU 计费，但保留实例与磁盘，可复用。");
    println!("更多信息：docs/USAGE.md");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requires_target_or_all() {
        let a = crate::cli::parse_args(&["stop".to_string()]).unwrap();
        let e = run(a).unwrap_err();
        assert!(e.to_string().contains("请指定部署 ID"));
        assert!(e.to_string().contains("--all"));
    }

    #[test]
    fn rejects_unknown_option() {
        let a = crate::cli::parse_args(&["stop".to_string(), "--force".to_string()]).unwrap();
        // force 是 json 之外的开关；reject 应通过（force 在 BOOLEAN_FLAGS 中，
        // 但不在 ALLOWED 里）
        let e = run(a).unwrap_err();
        assert!(e.to_string().contains("--force"), "got {e}");
    }
}
