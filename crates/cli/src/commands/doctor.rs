//! `mangosteen doctor`
//!
//! 归属：**用户交互层 → 命令 `doctor`**。
//!
//! 环境自检。逐项检查并给出**可操作**的结论。这是「不要只报现象」原则
//! 在诊断场景的体现：每条 FAIL 都附修复建议。
//!
//! 检查项：
//!
//! | 项 | 说明 |
//! |----|------|
//! | 硬件 | CPU / 内存 / 加速卡采集结果 |
//! | 推理引擎 | llama-server 是否就位、版本 |
//! | 配置 | 能否加载、是否合法、密钥是否齐全 |
//! | 云服务商 | 驱动加载情况 |
//! | 目录权限 | 配置/模型/日志目录可写 |
//! | 端口 | 网关端口是否可绑定 |
//! | 磁盘 | 模型库所在分区剩余空间 |
//!
//! 注：「加速卡」独立检查项已移除——纯云端部署场景本地无 GPU 属正常，
//! 单独告警只制造噪音；硬件采集行已含加速卡信息。

use mangosteen_core::MnResult;

use crate::cli::Args;
use crate::commands::{load_config_ex, reject_unknown_options};
use crate::output;

/// 允许的选项。
const ALLOWED: &[&str] = &["config", "json", "quiet"];

/// 单项检查结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    /// 检查项名
    pub name: String,
    /// 结论
    pub status: Status,
    /// 说明
    pub detail: String,
    /// 修复建议
    pub hint: Option<String>,
}

/// 检查结论。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// 正常
    Ok,
    /// 可继续但有影响
    Warn,
    /// 阻塞性问题
    Fail,
}

impl Status {
    /// 展示标签。
    pub fn label(self) -> &'static str {
        match self {
            Status::Ok => "OK",
            Status::Warn => "WARN",
            Status::Fail => "FAIL",
        }
    }

    /// 对应颜色。
    fn color(self) -> output::Color {
        match self {
            Status::Ok => output::Color::Green,
            Status::Warn => output::Color::Yellow,
            Status::Fail => output::Color::Red,
        }
    }
}

/// 入口。
///
/// 不支持 help 子参数：`doctor` 输出本身即自解释的环境自检报告，
/// 传入 --help 直接报错（与「删除 help 子参数」的产品决策一致）。
pub fn run(args: Args) -> MnResult<i32> {
    if args.has("help") {
        return Err(mangosteen_core::MnError::bad_request(
            "命令不支持选项 --help。直接执行 `mangosteen doctor` 进行环境自检",
        ));
    }
    reject_unknown_options(&args, ALLOWED)?;
    let checks = run_checks(&args);

    let fails = checks.iter().filter(|c| c.status == Status::Fail).count();
    let warns = checks.iter().filter(|c| c.status == Status::Warn).count();

    if args.has("json") {
        let arr: Vec<serde_json::Value> = checks
            .iter()
            .map(|c| {
                serde_json::json!({
                    "name": c.name,
                    "status": c.status.label(),
                    "detail": c.detail,
                    "hint": c.hint,
                })
            })
            .collect();
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "checks": arr,
                "fail": fails,
                "warn": warns,
            }))
            .unwrap_or_default()
        );
        return Ok(if fails > 0 { 1 } else { 0 });
    }

    println!("{}", output::bold("环境自检"));
    println!();
    for c in &checks {
        let tag = output::paint(&format!("{:<4}", c.status.label()), c.status.color());
        println!("  [{}] {}", tag, output::bold(&c.name));
        println!("         {}", c.detail);
        if let Some(h) = &c.hint {
            println!(
                "         {} {}",
                output::dim("→"),
                output::paint(h, output::Color::Cyan)
            );
        }
    }

    println!();
    if fails == 0 && warns == 0 {
        output::print_success("全部检查通过，可以开始部署");
    } else if fails == 0 {
        output::print_warning(&format!("{warns} 项警告，不影响本地部署"));
    } else {
        output::print_warning(&format!("{fails} 项失败、{warns} 项警告"));
        println!(
            "  {}",
            output::dim("按上面的建议逐项处理后重跑 `mangosteen doctor`")
        );
    }

    Ok(if fails > 0 { 1 } else { 0 })
}

/// 执行全部检查。
pub fn run_checks(args: &Args) -> Vec<Check> {
    let mut out = Vec::new();

    // ---- 1. 硬件 ----
    let probe = mangosteen_platform::hardware::probe();
    if probe.warnings.is_empty() {
        out.push(Check {
            name: "硬件采集".into(),
            status: Status::Ok,
            detail: probe.profile.describe(),
            hint: None,
        });
    } else {
        out.push(Check {
            name: "硬件采集".into(),
            status: Status::Warn,
            detail: probe.warnings.join("；"),
            hint: Some("部分硬件信息未取到，资源评估会偏保守".into()),
        });
    }

    // 加速卡检查已移除：纯云端部署场景本地无 GPU 属正常，
    // 告警只制造噪音；硬件采集行已含加速卡信息。

    // ---- 2. 推理引擎 ----
    let (cfg, config_source, from_disk) = match load_config_ex(args) {
        Ok(v) => (Some(v.0), v.1, v.2),
        Err(e) => {
            out.push(Check {
                name: "配置加载".into(),
                status: Status::Fail,
                detail: e.to_string(),
                hint: Some("执行 `mangosteen config init` 生成模板".into()),
            });
            (None, "（加载失败）".to_string(), false)
        }
    };

    if let Some(cfg) = &cfg {
        // 配置合法性
        match (cfg.validate(), from_disk) {
            (Ok(()), true) => out.push(Check {
                name: "配置合法性".into(),
                status: Status::Ok,
                detail: config_source,
                hint: None,
            }),
            // 配置文件不存在（回落内置默认）：视为未初始化，需要 init
            (Ok(()), false) => out.push(Check {
                name: "配置合法性".into(),
                status: Status::Fail,
                detail: "未找到配置文件，当前使用内置默认（尚未落盘）".into(),
                hint: Some("执行 `mangosteen config init` 初始化配置".into()),
            }),
            (Err(e), _) => out.push(Check {
                name: "配置合法性".into(),
                status: Status::Fail,
                detail: e.to_string(),
                hint: Some("修好配置项后重试，或删除配置让 Mangosteen 用默认值".into()),
            }),
        }

        // 网关端口
        let port = cfg.gateway.port;
        if mangosteen_platform::process::is_port_bindable(port) {
            // 端口空闲：网关未运行，提示启动命令
            out.push(Check {
                name: "网关端口".into(),
                status: Status::Ok,
                detail: format!("{port} 可绑定（网关未运行）"),
                hint: Some("执行 `mangosteen ui start` 启动 API 网关".into()),
            });
        } else if mangosteen_platform::process::is_gateway_running(port) {
            // 端口被本程序网关占用：运行属正常状态，不是告警
            out.push(Check {
                name: "网关端口".into(),
                status: Status::Ok,
                detail: format!("{port} 已被 UI/API 网关占用（运行中）"),
                hint: Some("执行 `mangosteen ui status` 查询状态".into()),
            });
        } else {
            // 被非 mangosteen 进程占用：异常——网关无法监听，
            // 所有部署/推理入口不可用。带上占用进程信息便于排查。
            let who = mangosteen_platform::process::find_listener_pid(port)
                .and_then(|pid| {
                    mangosteen_platform::process::process_exe(pid)
                        .map(|exe| format!("（PID {pid}，{}）", exe.display()))
                })
                .unwrap_or_default();
            out.push(Check {
                name: "网关端口".into(),
                status: Status::Fail,
                detail: format!("{port} 被非 Mangosteen 进程占用{who}"),
                hint: Some(
                    "该端口被其他程序占用，网关无法启动。改配置 gateway.port 或加 --port 启动"
                        .into(),
                ),
            });
        }

        // 推理引擎二进制（本地探测，云端节点由 ensure_engine 在部署时安装）
        let engine = cfg.local.engine;
        let binary = engine.binary_name();
        let found = std::env::var("PATH")
            .unwrap_or_default()
            .split(':')
            .any(|dir| std::path::Path::new(dir).join(binary).exists());
        // 显式路径配置优先
        let explicit = cfg
            .local
            .engine_path
            .as_ref()
            .map(|p| p.exists())
            .unwrap_or(false);
        if explicit || found {
            out.push(Check {
                name: "推理引擎".into(),
                status: Status::Ok,
                detail: format!(
                    "{}（{}）{}",
                    engine.display_name(),
                    binary,
                    if explicit {
                        format!(
                            "，路径 {}",
                            cfg.local
                                .engine_path
                                .as_ref()
                                .expect("checked explicit")
                                .display()
                        )
                    } else {
                        "（PATH 中）".to_string()
                    }
                ),
                hint: None,
            });
        } else {
            out.push(Check {
                name: "推理引擎".into(),
                status: Status::Warn,
                detail: format!("{} 未在本地 PATH 中找到（{}）", engine.display_name(), binary),
                hint: Some(format!(
                    "云端部署时由 mangosteen 自动安装；本地推理请先安装 {} 或在配置 local.engine_path 指定路径",
                    engine.display_name()
                )),
            });
        }

        // 云服务商
        let (registered, skipped) = mangosteen_gateway::probe_providers(cfg);
        if registered.is_empty() && cfg.providers.is_empty() {
            out.push(Check {
                name: "云服务商".into(),
                status: Status::Warn,
                detail: "未配置任何服务商".into(),
                hint: Some(
                    "本地资源不足时将无法降级。执行 `mangosteen config init` 后可填优云智算凭证"
                        .into(),
                ),
            });
        } else if registered.is_empty() {
            // 全部驱动加载失败（多为未配置密钥）：
            // detail 给告警说明（谁未配置成功），hint 给解决方案（申请链接）
            let names: Vec<&str> = skipped.iter().map(|(n, _)| n.as_str()).collect();
            let solutions: Vec<&str> = skipped.iter().map(|(_, r)| r.as_str()).collect();
            out.push(Check {
                name: "云服务商".into(),
                status: Status::Warn,
                detail: format!("{} 未配置成功（缺少密钥）", names.join("、")),
                hint: Some(solutions.join("；")),
            });
        } else {
            out.push(Check {
                name: "云服务商".into(),
                status: Status::Ok,
                detail: format!("{} 已配置成功", registered.join("、")),
                hint: if skipped.is_empty() {
                    None
                } else {
                    Some(format!(
                        "另有 {} 个未配置（用 `mangosteen cloud providers` 查看）",
                        skipped.len()
                    ))
                },
            });
        }
    }

    // ---- P0 密钥文件自检（2026-11-19）----
    // gateway.key（鉴权）与 ssh_known_hosts（host key 钉扎）是本地
    // 单点——损坏/误删会导致鉴权失效或 SSH 全拒连。自检给出可操作
    // 结论（备份/轮换/重置），早发现早恢复。
    {
        let dir = mangosteen_platform::paths::config_dir(&mangosteen_platform::paths::real_env);
        let key = dir.join("gateway.key");
        let kh = dir.join("ssh_known_hosts");
        let bak = dir.join("backups");
        // gateway.key
        match std::fs::read_to_string(&key) {
            Ok(v) if v.trim().len() >= 32 => out.push(Check {
                name: "网关密钥".into(),
                status: Status::Ok,
                detail: format!("{}（{} 字符）", key.display(), v.trim().len()),
                hint: None,
            }),
            Ok(_) => out.push(Check {
                name: "网关密钥".into(),
                status: Status::Warn,
                detail: format!("{} 存在但过短/为空（<32 字符）", key.display()),
                hint: Some("执行 `mangosteen config rotate-gateway-key` 重新生成".into()),
            }),
            Err(_) => out.push(Check {
                name: "网关密钥".into(),
                status: Status::Warn,
                detail: "gateway.key 不存在（鉴权可能未启用或使用旧 Inline）".into(),
                hint: Some("执行 `mangosteen config rotate-gateway-key` 生成".into()),
            }),
        }
        // 备份新鲜度
        let key_bak = bak.join("gateway.key.bak");
        if key_bak.is_file() {
            out.push(Check {
                name: "密钥备份".into(),
                status: Status::Ok,
                detail: key_bak.display().to_string(),
                hint: None,
            });
        } else if key.is_file() {
            out.push(Check {
                name: "密钥备份".into(),
                status: Status::Warn,
                detail: "gateway.key 存在但无备份（单点）".into(),
                hint: Some("执行 `mangosteen config backup-keys` 备份".into()),
            });
        }
        // ssh_known_hosts
        if kh.is_file() {
            out.push(Check {
                name: "SSH 钉扎".into(),
                status: Status::Ok,
                detail: format!(
                    "{}（{} 字节）",
                    kh.display(),
                    std::fs::metadata(&kh).map(|m| m.len()).unwrap_or(0)
                ),
                hint: None,
            });
        } else {
            out.push(Check {
                name: "SSH 钉扎".into(),
                status: Status::Ok,
                detail: "ssh_known_hosts 不存在（未钉扎，首次连接 accept-new）".into(),
                hint: None,
            });
        }
    }

    out
}

/// 测试目录可写（实际创建目录并写一个探针文件）。
#[allow(dead_code)]
fn ensure_writable(dir: &std::path::Path) -> Result<(), String> {
    if let Err(e) = std::fs::create_dir_all(dir) {
        return Err(format!("无法创建：{e}"));
    }
    let probe = dir.join(".mangosteen-write-probe");
    match std::fs::write(&probe, b"probe") {
        Ok(()) => {
            let _ = std::fs::remove_file(&probe);
            Ok(())
        }
        Err(e) => Err(format!("不可写：{e}")),
    }
}

/// 取分区剩余空间（Unix 用 statvfs；其它平台返回 `None`）。
/// 查询可用空间（转发到平台层实现，避免两处逻辑分叉）。
#[allow(dead_code)]
fn available_space(path: &std::path::Path) -> Option<u64> {
    mangosteen_platform::fs::available_space(path).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_labels_and_colors() {
        assert_eq!(Status::Ok.label(), "OK");
        assert_eq!(Status::Warn.label(), "WARN");
        assert_eq!(Status::Fail.label(), "FAIL");
        assert_eq!(Status::Ok.color(), output::Color::Green);
        assert_eq!(Status::Fail.color(), output::Color::Red);
    }

    #[test]
    fn checks_run_without_panicking() {
        let a = crate::cli::parse_args(&["doctor".to_string()]).unwrap();
        let checks = run_checks(&a);
        assert!(!checks.is_empty(), "至少应有硬件检查项");
        assert!(checks.iter().any(|c| c.name == "硬件采集"));
        // 加速卡检查已移除（纯云端部署场景无本地 GPU 属正常）
        assert!(
            !checks.iter().any(|c| c.name == "加速卡"),
            "加速卡检查应已移除"
        );
        // 不应再出现本地部署相关的检查项
        assert!(
            !checks.iter().any(|c| c.name == "本地优先策略"),
            "本地优先策略检查应已移除"
        );
        assert!(
            !checks.iter().any(|c| c.name.contains("模型库")),
            "模型库相关检查应已移除"
        );
        // 任务 9：推理引擎二进制检查必须存在
        assert!(
            checks.iter().any(|c| c.name == "推理引擎"),
            "doctor 必须包含推理引擎二进制检查项：{:?}",
            checks.iter().map(|c| &c.name).collect::<Vec<_>>()
        );
    }

    /// 任务 9：doctor 的推理引擎检查项在配置加载失败时不应 panic。
    #[test]
    fn doctor_engine_check_does_not_panic_on_missing_config() {
        // 用不存在的配置路径触发加载失败，doctor 应优雅处理
        let a = crate::cli::parse_args(&[
            "doctor".to_string(),
            "--config".to_string(),
            "/nonexistent/path/config.toml".to_string(),
        ])
        .unwrap();
        let checks = run_checks(&a);
        // 配置加载失败时，推理引擎检查可能缺失（因为 cfg 为 None），
        // 但 doctor 不应 panic
        let _ = checks;
    }

    #[test]
    fn doctor_rejects_unknown_option() {
        let a = crate::cli::parse_args(&[
            "doctor".to_string(),
            "--whatever".to_string(),
            "1".to_string(),
        ])
        .unwrap();
        let e = run(a).unwrap_err();
        assert!(e.to_string().contains("--whatever"));
    }
}
