//! 命令行解析与分发。
//!
//! 归属：**用户交互层**。
//!
//! ## 为什么手写解析器
//!
//! 按「禁止无依据扩展」原则，未引入 clap。本 CLI 的子命令与参数固定且有限，
//! 手写解析器约 400 行，带来两个额外好处：
//!
//! 1. **错误消息完全可控**：可以直接给出中文提示与下一步建议；
//! 2. **零编译期开销**：不引入 proc-macro 依赖链。
//!
//! ## 解析规则
//!
//! * `--key value` 与 `--key=value` 等价；
//! * 布尔开关只接受 `--flag`（不带值）；
//! * `-h` / `--help` 在每个层级都可用；
//! * 未知参数 → 明确报错并提示最接近的命令（不做静默忽略）。

use std::collections::HashMap;

use mangosteen_core::{MnError, MnResult};

use crate::output;

/// 解析后的参数集合。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Args {
    /// 位置参数
    pub positionals: Vec<String>,
    /// 选项（`--key value` 或 `--key=value`）
    pub options: HashMap<String, String>,
    /// 布尔开关
    pub flags: Vec<String>,
}

impl Args {
    /// 取选项。
    pub fn get(&self, key: &str) -> Option<&str> {
        self.options.get(key).map(|s| s.as_str())
    }

    /// 取选项并解析为数字。
    pub fn get_num<T: std::str::FromStr>(&self, key: &str) -> MnResult<Option<T>> {
        match self.options.get(key) {
            None => Ok(None),
            Some(v) => v
                .parse::<T>()
                .map(Some)
                .map_err(|_| MnError::bad_request(format!("选项 --{key} 的值 `{v}` 不是合法数字"))),
        }
    }

    /// 是否有某个开关。
    pub fn has(&self, flag: &str) -> bool {
        self.flags.iter().any(|f| f == flag)
    }

    /// 第 n 个位置参数。
    pub fn pos(&self, n: usize) -> Option<&str> {
        self.positionals.get(n).map(|s| s.as_str())
    }

    /// 要求第 n 个位置参数存在。
    pub fn require_pos(&self, n: usize, what: &str) -> MnResult<&str> {
        self.pos(n)
            .ok_or_else(|| MnError::bad_request(format!("缺少参数：{what}")))
    }
}

/// 已知的布尔开关名（其余 `--xxx` 一律视为带值选项）。
const BOOLEAN_FLAGS: &[&str] = &[
    "help",
    "version",
    "json",
    "stream",
    "all",
    "force",
    "yes",
    "verbose",
    "quiet",
    "explain",
    "reset",
    "delete-file",
    "prune",
    "no-open",
    "foreground",
    "no-verify",
    // `cloud cheapest --create`：开关语义，不能当成带值选项。
    // 不加进这里的话 `--create --yes` 会把 `--yes` 吃成 create 的值，
    // 表现是「明明加了 --create 却只查询不创建」，且不报错——很难查。
    "create",
    // `connect --print`：不落盘的预览开关。
    "print",
    // `cloud key <厂商> --enable / --disable`：开关语义。
    // 不加进这里的话会被当成带值选项，报「--enable 缺少值」。
    "enable",
    "disable",
    // 节点选择相关的布尔开关
    "running",
    "stopped",
    "require-stock",
    "no-require-stock",
    // deploy 进度查看开关（--async / --interactive 已移除；
    // --local-only / --no-cpu-fallback / --require-full-gpu 随本地链路移除）
    "watch",
    // `deploy minimax-h3 --accept`：部署后执行 7 工作流全量出片验收
    "accept",
    // 闲置止损相关布尔开关：`status --cost`、`hold <部署ID> --off`。
    // 不加进这里会被当成带值选项，报「--cost / --off 缺少值」。
    "cost",
    "off",
];

/// 值可可选的选项：`--x <值>` 取值，裸写 `--x` 视为开关。
///
/// 与 `BOOLEAN_FLAGS` 的区别：布尔开关**永远**不带值；这里的选项两种形态
/// 都合法。解析规则是「下一个 token 不以 `--` 开头才当作它的值」。
///
/// 不单独建这一类的话只有两种坏选择：放进 `BOOLEAN_FLAGS` 会让
/// `--reuse-instance <ID>` 被拆成开关 + 位置参数；不放进任何名单又会让
/// 裸写 `--reuse-instance --watch` 把 `--watch` 吃成实例 ID（2026-11-30 实测：
/// 后端报「未找到要复用的云实例 --watch」）。
const OPTIONAL_VALUE_FLAGS: &[&str] = &["reuse-instance"];

/// 解析参数列表（不含程序名）。
pub fn parse_args(argv: &[String]) -> MnResult<Args> {
    let mut out = Args::default();
    let mut i = 0;
    while i < argv.len() {
        let a = &argv[i];
        if let Some(rest) = a.strip_prefix("--") {
            if rest.is_empty() {
                return Err(MnError::bad_request("发现空的 `--` 参数"));
            }
            // --key=value
            if let Some((k, v)) = rest.split_once('=') {
                out.options.insert(k.to_string(), v.to_string());
                i += 1;
                continue;
            }
            // 短别名归一
            let key = normalize_flag(rest);
            // 值可选的选项：下一个 token 不以 `--` 开头才当作它的值
            if OPTIONAL_VALUE_FLAGS.contains(&key.as_str()) {
                if let Some(next) = argv.get(i + 1).filter(|n| !n.starts_with("--")) {
                    out.options.insert(key, next.clone());
                    i += 2;
                } else {
                    out.flags.push(key);
                    i += 1;
                }
                continue;
            }
            if BOOLEAN_FLAGS.contains(&key.as_str()) {
                out.flags.push(key);
                i += 1;
                continue;
            }
            // 带值选项
            if i + 1 >= argv.len() {
                return Err(MnError::bad_request(format!(
                    "选项 --{rest} 缺少值。用法：--{rest} <值>"
                )));
            }
            out.options.insert(key, argv[i + 1].clone());
            i += 2;
            continue;
        }
        if a == "-h" {
            out.flags.push("help".to_string());
            i += 1;
            continue;
        }
        if a == "-V" {
            out.flags.push("version".to_string());
            i += 1;
            continue;
        }
        if a.starts_with('-') && a.len() > 1 {
            return Err(MnError::bad_request(format!(
                "未知短选项 `{a}`。使用 --help 查看可用选项"
            )));
        }
        out.positionals.push(a.clone());
        i += 1;
    }
    Ok(out)
}

/// 短名/别名归一。
fn normalize_flag(s: &str) -> String {
    match s {
        "h" => "help".to_string(),
        "V" => "version".to_string(),
        "ctx" | "context" => "context".to_string(),
        other => other.to_string(),
    }
}

/// 顶层命令表。
fn commands() -> &'static [(&'static str, &'static str)] {
    &[
        ("deploy", "部署模型到云端"),
        ("stop", "停止部署并释放资源"),
        ("status", "查看网关与部署状态"),
        ("hold", "临时延期或关闭自动止损"),
        ("cloud", "云端算力管理"),
        ("device", "自定义节点管理"),
        ("models", "模型配置模板管理"),
        ("config", "配置管理"),
        ("connect", "连接外部 AI 客户端"),
        ("ui", "启动 Web UI"),
        ("doctor", "环境自检"),
        ("version", "显示版本"),
        ("help", "显示帮助"),
    ]
}

/// 入口。
pub fn run(argv: Vec<String>) -> MnResult<i32> {
    // argv[0] 是程序名
    let rest: Vec<String> = argv.into_iter().skip(1).collect();

    let args = parse_args(&rest)?;

    if args.has("version") || args.pos(0) == Some("version") {
        print_version();
        return Ok(0);
    }
    if args.positionals.is_empty() {
        print_help();
        return Ok(0);
    }

    // 注意：不移除命令名。所有子命令统一约定「positionals[0] = 命令名，
    // 其后的位置参数从索引 1 开始」，这样每个子命令能自行识别 `models add`、
    // `cloud pick` 这类两级子命令，无需在分发层做特殊处理。
    let cmd = args.pos(0).unwrap_or("").to_string();
    if args.has("quiet") {
        // quiet 模式抑制 banner
    } else if cmd != "help" {
        output::print_banner();
    }

    match cmd.as_str() {
        "deploy" => crate::commands::deploy::run(args),
        "stop" => crate::commands::stop::run(args),
        "status" => crate::commands::status::run(args),
        "hold" => crate::commands::hold::run(args),
        "cloud" => crate::commands::cloud::run(args),
        "device" => crate::commands::device::run(args),
        "models" => crate::commands::models::run(args),
        "config" => crate::commands::config::run(args),
        "connect" => crate::commands::connect::run(args),
        "ui" => {
            if args.pos(1).is_some() {
                crate::commands::ui::run_lifecycle(args)
            } else {
                crate::commands::ui::run(args)
            }
        }
        "doctor" => crate::commands::doctor::run(args),
        "help" => {
            // `mangosteen help <命令>` 分发到对应命令的帮助：
            // 把目标命令名重写为首选命令，交给它的 run() 处理 --help。
            // 未指定命令（或未知命令）时打印顶层帮助。
            match args.pos(1) {
                Some(target) if commands().iter().any(|(n, _)| *n == target) => {
                    let sub = crate::cli::Args {
                        positionals: vec![target.to_string()],
                        flags: vec!["help".to_string()],
                        ..Default::default()
                    };
                    match target {
                        "deploy" => crate::commands::deploy::run(sub),
                        "stop" => crate::commands::stop::run(sub),
                        "status" => crate::commands::status::run(sub),
                        "hold" => crate::commands::hold::run(sub),
                        "cloud" => crate::commands::cloud::run(sub),
                        "device" => crate::commands::device::run(sub),
                        "models" => crate::commands::models::run(sub),
                        "config" => crate::commands::config::run(sub),
                        "connect" => crate::commands::connect::run(sub),
                        "ui" => crate::commands::ui::run(sub),
                        "doctor" => crate::commands::doctor::run(sub),
                        _ => {
                            print_help();
                            Ok(0)
                        }
                    }
                }
                _ => {
                    print_help();
                    Ok(0)
                }
            }
        }
        other => Err(MnError::bad_request(format!(
            "未知命令 `{other}`。可用命令：{}。执行 `mangosteen help` 查看详情",
            commands()
                .iter()
                .map(|(n, _)| *n)
                .collect::<Vec<_>>()
                .join(", ")
        ))),
    }
}

/// 打印版本。
fn print_version() {
    println!(
        "{} {} ({} / {})",
        mangosteen_core::identity::PRODUCT_NAME,
        mangosteen_core::identity::VERSION,
        mangosteen_platform::os_name(),
        mangosteen_platform::arch_name()
    );
}

/// 打印帮助。
fn print_help() {
    println!(
        "Mangosteen—— 云端租赁部署大模型部署客户端 v{}",
        mangosteen_core::identity::VERSION
    );
    println!();
    println!("{}", output::bold("用法"));
    println!("  mangosteen <命令> [选项]");
    println!();
    println!("{}", output::bold("命令"));
    let width = commands().iter().map(|(n, _)| n.len()).max().unwrap_or(0);
    for (name, desc) in commands() {
        println!(
            "  {:<w$}  {}",
            output::paint(name, output::Color::Cyan),
            desc,
            w = width
        );
    }
    println!();
    println!("{}", output::bold("全局选项"));
    println!("  {:<w$}  指定配置文件", "--config <path>", w = 18);
    println!("  {:<w$}  以 JSON 输出（便于脚本处理）", "--json", w = 18);
    println!("  {:<w$}  抑制 banner 与进度提示", "--quiet", w = 18);
    println!("  {:<w$}  显示帮助", "--help, -h", w = 18);
    println!("  {:<w$}  显示版本", "--version, -V", w = 18);
    println!();
    println!("{}", output::bold("主要命令"));
    println!("  {:<w$}  部署模型到云端", "deploy", w = 16);
    println!("  {:<w$}  停止部署并释放云端资源", "stop", w = 16);
    println!("  {:<w$}  查看网关与部署状态", "status", w = 16);
    println!("  {:<w$}  云端算力管理", "cloud", w = 16);
    println!("  {:<w$}  自定义节点管理", "device", w = 16);
    println!("  {:<w$}  模型配置模板管理", "models", w = 16);
    println!("  {:<w$}  配置管理", "config", w = 16);
    println!("  {:<w$}  Web UI 生命周期", "ui", w = 16);
    println!("  {:<w$}  环境自检", "doctor", w = 16);
    println!();
    println!("{}", output::bold("models 子命令"));
    println!("  {:<w$}  列出全部模型配置模板", "list", w = 18);
    println!("  {:<w$}  新增或更新配置模板", "add", w = 18);
    println!("  {:<w$}  删除自定义配置模板", "remove", w = 18);
    println!("  {:<w$}  显示模板详情", "show", w = 18);
    println!();
    println!("{}", output::bold("cloud 子命令"));
    println!("  {:<w$}  云端实例管理", "instances", w = 18);
    println!("  {:<w$}  云厂商密钥管理", "key", w = 18);
    println!("  {:<w$}  智能选点", "pick", w = 18);
    println!("  {:<w$}  最便宜优先", "cheapest", w = 18);
    println!("  {:<w$}  云服务商管理", "providers", w = 18);
    println!();
    println!("{}", output::bold("config 子命令"));
    println!("  {:<w$}  显示配置", "show", w = 18);
    println!("  {:<w$}  初始化配置", "init", w = 18);
    println!("  {:<w$}  显示配置路径", "path", w = 18);
    println!();
    println!("{}", output::bold("connect 子命令"));
    println!(
        "  {:<w$}  接入 WorkBuddy 自定义模型配置",
        "agent workbuddy",
        w = 18
    );
    println!(
        "  {:<w$}  接入 Claude Code（写 ~/.claude/settings.json）",
        "agent claude",
        w = 18
    );
    println!("  {:<w$}  仅打印将写入的 JSON（不落盘）", "--print", w = 18);
    println!("  {:<w$}  覆盖坏文件（先备份）", "--force", w = 18);
    println!();
    println!("{}", output::bold("更多信息"));
    println!("  {:<w$}  docs/USAGE.md", "详细文档", w = 12);
    println!("  {:<w$}  mangosteen <命令> --help", "命令帮助", w = 12);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(items: &[&str]) -> Args {
        parse_args(&items.iter().map(|s| s.to_string()).collect::<Vec<_>>()).unwrap()
    }

    #[test]
    fn parses_positionals_and_options() {
        let args = a(&["deploy", "qwen2.5-7b", "--context", "8192", "--json"]);
        assert_eq!(args.positionals, vec!["deploy", "qwen2.5-7b"]);
        assert_eq!(args.get("context"), Some("8192"));
        assert!(args.has("json"));
    }

    #[test]
    fn equals_syntax_works() {
        let args = a(&["deploy", "m", "--context=4096"]);
        assert_eq!(args.get("context"), Some("4096"));
    }

    #[test]
    fn short_flags_normalize() {
        let args = a(&["-h"]);
        assert!(args.has("help"));
        let args = a(&["-V"]);
        assert!(args.has("version"));
    }

    #[test]
    fn ctx_alias_maps_to_context() {
        let args = a(&["deploy", "m", "--ctx", "2048"]);
        assert_eq!(args.get("context"), Some("2048"));
    }

    #[test]
    fn missing_option_value_errors() {
        let e = parse_args(&["deploy".to_string(), "--context".to_string()]).unwrap_err();
        assert!(e.to_string().contains("缺少值"), "got {e}");
    }

    /// `--reuse-instance` 三种合法形态（2026-11-30 回归：裸写曾把 `--watch`
    /// 吃成实例 ID，后端报「未找到要复用的云实例 --watch」）。
    #[test]
    fn reuse_instance_value_is_optional() {
        // 1. 裸写：开关，且绝不能吞掉后面的 `--watch`
        let args = a(&["deploy", "m", "--reuse-instance", "--watch"]);
        assert!(args.has("reuse-instance"));
        assert!(
            args.has("watch"),
            "--watch 被当成 reuse-instance 的值吞掉了"
        );
        assert_eq!(args.get("reuse-instance"), None);
        // 2. 空格分隔带值
        let args = a(&["deploy", "m", "--reuse-instance", "uhost-abc", "--watch"]);
        assert_eq!(args.get("reuse-instance"), Some("uhost-abc"));
        assert!(!args.has("reuse-instance"));
        assert!(args.has("watch"));
        // 3. 等号带值
        let args = a(&["deploy", "m", "--reuse-instance=uhost-abc"]);
        assert_eq!(args.get("reuse-instance"), Some("uhost-abc"));
        // 4. 裸写且是最后一个参数：不报「缺少值」
        let args = a(&["deploy", "m", "--reuse-instance"]);
        assert!(args.has("reuse-instance"));
    }

    #[test]
    fn unknown_short_flag_errors() {
        let e = parse_args(&["-z".to_string()]).unwrap_err();
        assert!(e.to_string().contains("未知短选项"));
    }

    #[test]
    fn get_num_validates() {
        let args = a(&["deploy", "m", "--context", "8192"]);
        let n: Option<u32> = args.get_num("context").unwrap();
        assert_eq!(n, Some(8192));
        let none: Option<u32> = args.get_num("missing").unwrap();
        assert_eq!(none, None);

        let bad = a(&["deploy", "m", "--context", "abc"]);
        assert!(bad.get_num::<u32>("context").is_err());
    }

    #[test]
    fn require_pos_gives_clear_error() {
        let args = a(&["deploy"]);
        let e = args.require_pos(1, "<model>").unwrap_err();
        assert!(e.to_string().contains("<model>"));
    }

    #[test]
    fn boolean_flags_do_not_consume_next_arg() {
        // --watch 是现存布尔开关（--local-only 等已随本地链路移除）
        let args = a(&["deploy", "m", "--watch", "--context", "4096"]);
        assert!(args.has("watch"));
        assert_eq!(args.get("context"), Some("4096"));
        assert_eq!(args.positionals.len(), 2);

        // 闲置止损开关：`status --cost`、`hold <ID> --off`
        let args = a(&["status", "--cost"]);
        assert!(args.has("cost"));
        let args = a(&["hold", "dep-1", "--off"]);
        assert!(args.has("off"));
        assert_eq!(args.pos(1), Some("dep-1"));
    }

    #[test]
    fn double_dash_alone_errors() {
        let e = parse_args(&["--".to_string()]).unwrap_err();
        assert!(e.to_string().contains("空"));
    }

    #[test]
    fn help_and_version_exit_zero() {
        assert_eq!(run(vec!["mangosteen".into()]).unwrap(), 0);
        assert_eq!(run(vec!["mangosteen".into(), "--help".into()]).unwrap(), 0);
        assert_eq!(run(vec!["mangosteen".into(), "-V".into()]).unwrap(), 0);
        assert_eq!(run(vec!["mangosteen".into(), "version".into()]).unwrap(), 0);
    }

    #[test]
    fn unknown_command_is_actionable() {
        let e = run(vec!["mangosteen".into(), "frobnicate".into()]).unwrap_err();
        assert!(e.to_string().contains("未知命令"));
        assert!(e.to_string().contains("deploy"), "应列出可用命令：{e}");
    }

    #[test]
    fn command_table_covers_help_listing() {
        let names: Vec<&str> = commands().iter().map(|(n, _)| *n).collect();
        for expected in [
            "connect", "deploy", "stop", "status", "cloud", "config", "doctor",
        ] {
            assert!(names.contains(&expected), "缺少命令 {expected}");
        }
    }
}
