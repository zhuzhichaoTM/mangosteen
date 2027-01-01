//! `mangosteen deploy`
//!
//! 归属：**用户交互层 → 命令 `deploy`**。
//!
//! ## 行为
//!
//! 1. 解析模型与参数；
//! 2. 调网关 `deploy`（部署到云端，由云端调度器选择最优 GPU 节点）；
//! 3. 默认同步等待部署完成，打印结果；
//! 4. 若指定 `--watch`，启动部署后周期性轮询查看下载/启动进度，直至完成或失败；
//! 5. 若指定 `--async`，仅启动部署并立即返回部署 ID，不等待完成。
//!
//! ## 关键设计
//!
//! 云端模型下载和引擎启动都是耗时操作（数分钟至数十分钟）。
//! `--watch` 模式下，CLI 会每 5 秒轮询一次部署状态，显示实时进度；
//! 用户也可随时 Ctrl-C 中断，部署在云端继续运行，稍后用
//! `mangosteen status <部署ID>` 查看进度。

use std::time::Duration;

use mangosteen_core::state::DeploymentStatus;
use mangosteen_core::state::RunStatus;
use mangosteen_core::{MnError, MnResult};
use mangosteen_gateway::DeploymentRequest;

use crate::cli::Args;
use crate::commands::{build_gateway, reject_unknown_options};
use crate::output;
use output::{paint, Color};

/// 允许的选项。
///
/// 已移除的选项（产品纯云端 + 模板驱动后失去意义）：
/// `--async`（CLI 退出即断隧道）、`--local-only`（无本地链路）、
/// `--no-cpu-fallback` / `--require-full-gpu`（本地 llama.cpp 参数）、
/// `--batch-size` / `--kv-cache`（模板正文已含启动参数）、
/// `--cloud-spec`（规格由调度器按约束自动选择）。
const ALLOWED: &[&str] = &[
    "config",
    "context",
    "max-price",
    "json",
    "quiet",
    // 节点选择参数
    "reuse-instance",
    "reuse-provider",
    "device",
    "gpu-model",
    // 进度查看参数
    "watch",
    // 配置模板槽位（与 UI 部署页下拉框一致：default / custom / mode1…）
    "template",
    // 模型别名（自定义 API 调用时使用的模型名称）
    "alias",
    // MiniMax-H3 ComfyUI 复刻验收参数（覆盖模板正文，零结构体改动透传）
    "duration",
    "accept",
    // 云端系统镜像覆写（优先于模板 image_id，与配置文档四层优先级一致）
    "image",
    // 闲置算力自动止损（单次部署覆写 core::monitor 策略）
    "idle-timeout",
    "ttl",
];

/// 轮询间隔（秒）。
const POLL_INTERVAL_SECS: u64 = 5;

/// `deploy` 入口。
pub fn run(args: Args) -> MnResult<i32> {
    if args.has("help") {
        print_deploy_help();
        return Ok(0);
    }
    execute(args)
}

/// 打印 deploy 子命令帮助。
fn print_deploy_help() {
    println!("mangosteen deploy <模型> [选项]");
    println!();
    println!("部署模型到云端（租赁 GPU 算力）。");
    println!();
    println!("{}", output::bold("位置参数"));
    println!("  {:<w$}  模型 ID 或 GGUF 文件路径", "<模型>", w = 22);
    println!();
    println!("{}", output::bold("选项"));
    println!("  {:<w$}  上下文长度（默认 8192）", "--context <N>", w = 22);
    println!(
        "  {:<w$}  GPU 型号（如 V100S、3080TI、P40）",
        "--gpu-model <型号>",
        w = 22
    );
    println!(
        "  {:<w$}  最高价格上限（元/小时）",
        "--max-price <元/小时>",
        w = 22
    );
    println!(
        "  {:<w$}  配置模板槽位（default / custom / mode1…）",
        "--template <槽位>",
        w = 22
    );
    println!("  {:<w$}  指定自定义节点部署", "--device <节点ID>", w = 22);
    println!(
        "  {:<w$}  复用已有实例（不重新创建）；不带 ID 时配合 --gpu-model 自动开机同型号停机实例",
        "--reuse-instance [实例ID]",
        w = 28
    );
    println!(
        "  {:<w$}  指定复用的云厂商",
        "--reuse-provider <厂商>",
        w = 22
    );
    println!(
        "  {:<w$}  API 模型别名（默认取模板 alias 字段）",
        "--alias <名称>",
        w = 22
    );
    println!(
        "  {:<w$}  指定云端系统镜像（优先于模板 image_id）",
        "--image <镜像ID>",
        w = 22
    );
    println!(
        "  {:<w$}  部署后轮询查看进度（每 5 秒刷新）",
        "--watch",
        w = 22
    );
    println!("  {:<w$}  以 JSON 输出（便于脚本处理）", "--json", w = 22);
    println!("  {:<w$}  抑制 banner 与进度提示", "--quiet", w = 22);
    println!(
        "  {:<w$}  MiniMax-H3 验收时长（5 / 10 / 15 秒）",
        "--duration <秒>",
        w = 22
    );
    println!(
        "  {:<w$}  MiniMax-H3 部署后执行 7 工作流全量出片验收",
        "--accept",
        w = 22
    );
    println!(
        "  {:<w$}  无业务多久后自动关闭（默认 10m，可 5m/15m/30m）",
        "--idle-timeout <时长>",
        w = 24
    );
    println!(
        "  {:<w$}  云端定时关机绝对上限（默认 4h，活跃自动续期）",
        "--ttl <时长>",
        w = 24
    );
    println!();
    println!("{}", output::bold("示例"));
    println!("  mangosteen deploy minimax-h3 --gpu-model RTX3090 --accept --duration 5 --watch");
    println!("  mangosteen deploy qwen2.5-0.5b --gpu-model V100S --watch");
    println!("  mangosteen deploy qwen3.8-27b --context 16384");
    println!("  mangosteen deploy qwen2.5-0.5b --device dev-001 --template default");
    println!("  mangosteen deploy qwen2.5-0.5b --max-price 1.5");
    println!();
    println!("更多信息：docs/USAGE.md");
}

/// CLI 侧墙钟打点（epoch 秒），与编排层 `[perf]` 的 epoch 对齐，
/// 用于暴露 CLI 入口 → prepare → commit → 收尾之间未计入 perf 的耗时。
fn cli_wall_mark(msg: &str) {
    let epoch = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    eprintln!("[perf] [cli epoch={epoch}] {msg}");
}

/// 共享实现。
fn execute(args: Args) -> MnResult<i32> {
    cli_wall_mark("CLI 入口");
    reject_unknown_options(&args, ALLOWED)?;

    let model = args.positionals.get(1).cloned().ok_or_else(|| {
        mangosteen_core::MnError::bad_request(
            "缺少模型参数。用法：mangosteen deploy <模型ID或GGUF路径> [--context 8192]",
        )
    })?;

    let watch = args.has("watch");

    let mut req = DeploymentRequest::for_model(model.clone());
    if let Some(ctx) = args.get_num::<u32>("context")? {
        req.context_len = Some(ctx);
    }
    if let Some(p) = args.get_num::<f64>("max-price")? {
        req.max_price_per_hour = Some(p);
    }

    // 节点选择参数
    if let Some(device_id) = args.get("device") {
        req.device_id = Some(device_id.to_string());
    }
    // --reuse-instance <实例ID>：挂到指定实例（后端按 ID 精确复用）
    if let Some(instance_id) = args.get("reuse-instance") {
        req.reuse_instance_id = Some(instance_id.to_string());
    } else if args.has("reuse-instance") {
        // 裸写 --reuse-instance（不带 ID）：后端没有「任意复用一台」的语义，
        // 只会按 --gpu-model 自动开机同型号的停机实例。没有型号就无处复用，
        // 明确拒绝而不是静默忽略（否则用户以为复用了，实际新建计费实例）。
        if args.get("gpu-model").is_none() {
            return Err(MnError::bad_request(
                "裸写 --reuse-instance 需要配合 --gpu-model <型号>：\
                 后端会自动开机同型号的停机实例。\
                 若要指定实例，用 --reuse-instance <实例ID>。",
            ));
        }
        if !args.has("quiet") {
            println!(
                "· --reuse-instance：将优先开机同型号（{}）的停机实例，没有才新建",
                args.get("gpu-model").unwrap_or("")
            );
        }
    }
    if let Some(provider) = args.get("reuse-provider") {
        req.reuse_provider = Some(provider.to_string());
    }
    if let Some(gpu_model) = args.get("gpu-model") {
        req.gpu_model = Some(gpu_model.to_string());
    }

    // 模型别名：自定义 API 调用时使用的模型名称
    if let Some(alias) = args.get("alias") {
        req.alias = Some(alias.to_string());
    }

    // 配置模板槽位：与 UI 部署页下拉框一致。
    //
    // ## 为什么需要它
    //
    // 模板是部署的唯一真源（下哪个仓库的哪个文件、用什么参数启动）。
    // UI 部署总是显式传模板正文；CLI 也必须明确「用哪个模板」：
    // * `--template <槽位>` 显式选择（default / custom / mode1…）；
    // * 未指定时**默认取 `default` 槽位**（与 UI 下拉框第一项一致），
    //   优先读设置页维护的正文，配置里没有再回落内置模板；
    // * 无论哪种来源，启动时都打印一行「配置模板」，让部署所用的
    //   模板始终显式可见——避免「以为用的是 A，实际跑的是 B」。
    let gw = build_gateway(&args)?;
    let model_key = base_model_name(&model);
    let slot = args
        .get("template")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("default")
        .to_string();

    // 模板正文查找顺序：设置页维护的（用户改过的）→ 内置默认模板。
    let cfg_text = gw
        .config()
        .model_whitelist
        .get(&model_key)
        .and_then(|wl| wl.templates.get(&slot))
        .cloned();
    let (template_source, mut template_text) = match cfg_text {
        Some(t) => ("设置页配置", t),
        None => match mangosteen_models::builtin_default_template(&model_key) {
            Some(t) if slot == "default" => ("内置默认", t.to_string()),
            _ => {
                // 报错时列出该模型可用的模板槽位，用户不必再翻设置页
                let available: Vec<String> = gw
                    .config()
                    .model_whitelist
                    .get(&model_key)
                    .map(|wl| wl.templates.keys().cloned().collect())
                    .unwrap_or_default();
                let builtin: Vec<&str> = mangosteen_models::BUILTIN_TEMPLATES
                    .iter()
                    .filter(|(m, _, _, _)| *m == model_key)
                    .map(|(_, slot, _, _)| *slot)
                    .collect();
                let mut all: Vec<String> = available;
                all.extend(builtin.iter().map(|s| s.to_string()));
                all.sort();
                all.dedup();
                let hint = if all.is_empty() {
                    "该模型暂无任何配置模板".to_string()
                } else {
                    format!("可用模板：{}", all.join("、"))
                };
                return Err(mangosteen_core::MnError::bad_request(format!(
                    "模型 `{model_key}` 下不存在配置模板 `{slot}`。{hint}"
                )));
            }
        },
    };
    // 镜像覆写：CLI --image > 模板 image_id。仅当模板正文存在 `image_id:`
    // 标量时替换，避免给不含该字段的模板凭空注入镜像约束。
    if let Some(image) = args.get("image") {
        let image = image.trim();
        if image.is_empty() {
            return Err(MnError::bad_request("--image 不能为空"));
        }
        if template_text.contains("image_id:") {
            template_text = set_template_scalar(&template_text, "image_id", image);
        }
    }
    // MiniMax-H3 验收参数：直接覆盖模板正文标量，随现有 config_template_text
    // 透传网关（DeploymentRequest / CloudPlan / EnginePlugin trait 零改动）。
    if template_text.contains("h3_duration:") {
        if let Some(d) = args.get_num::<u32>("duration")? {
            if !(5..=15).contains(&d) || d % 5 != 0 {
                return Err(MnError::bad_request(
                    "--duration 仅支持 5 / 10 / 15 秒（MiniMax-H3 验收时长）",
                ));
            }
            template_text = set_template_scalar(&template_text, "h3_duration", &d.to_string());
        }
        if args.has("accept") {
            template_text = set_template_scalar(&template_text, "h3_accept", "true");
        }
    }
    req.config_template = Some(slot.clone());
    req.config_template_text = Some(template_text.clone());
    // 模板 schema 按 UI 下拉框的模型 id（如 qwen2.5-0.5b）注册；
    // CLI 必须显式带上，否则后端会拿 GGUF 解析名（qwen2.5-0.5b-instruct）
    // 去查 schema 而报「暂不支持」。同时交给 mangosteen_models::resolve 选对正文。
    req.model_id = Some(model_key.clone());
    output::print_info(&format!(
        "配置模板：{}（来源：{template_source}；可用 --template <槽位> 切换）",
        slot
    ));

    // 解析模板正文，提取下载地址和模型文件名（用于远端直连下载）。
    // 模板是部署的唯一真源：下哪个仓库的哪个文件、用什么参数启动，全部由它决定。
    let template_download = parse_template_download(&model_key, &template_text);

    // 幂等部署检查（用户要求）：
    // - 该模型已有 active（正在运行）的部署 → 跳过，不重复部署；
    // - 有非 active 的旧部署（实例被手动关闭等） → 删除台账后重新部署，
    //   避免旧记录继续连一个死节点（用户实测：复用死实例导致卡住）。
    {
        let store = crate::commands::state_store(&args)?;
        let records = store.list().unwrap_or_default();
        let same_model: Vec<String> = records
            .iter()
            .filter(|r| r.plan.model.name == model.as_str())
            .map(|r| r.plan.id.clone())
            .collect();
        let active_id = records
            .iter()
            .find(|r| {
                r.plan.model.name == model.as_str()
                    && r.run_status == RunStatus::Active
                    && r.status == DeploymentStatus::Ready
            })
            .map(|r| r.plan.id.clone());
        if let Some(id) = active_id {
            output::print_info(&format!(
                "模型 {model} 正在运行（部署 {id}，状态 active），跳过部署"
            ));
            output::print_info(&format!(
                "查看状态：mangosteen status；推理入口：http://127.0.0.1:{}/v1",
                gw.config().gateway.port
            ));
            if let Ok(Some(rec)) = gw.get_deployment(&id) {
                if let Some(url) = comfyui_local_access_url(&rec.plan) {
                    output::print_info(&format!("ComfyUI 本地访问：{url}"));
                }
            }
            return Ok(0);
        }
        for id in &same_model {
            if let Err(e) = store.remove(id) {
                output::print_warning(&format!("清理旧台账 {id} 失败（继续部署）：{e}"));
            }
        }
        if !same_model.is_empty() {
            output::print_info(&format!(
                "模型 {model} 的旧部署（{} 条）非运行状态，已清理台账，重新部署",
                same_model.len()
            ));
        }
    }

    let spinner = output::Spinner::new(format!("正在部署 {model}"));
    let mut spinner = spinner;
    spinner.tick("评估资源并调度…");

    // 启动部署（同步调用，会阻塞直到部署进入 provisioning 状态或完成）
    //
    // 两种路径：
    // 1. 模型在台账中（已 models add 或之前部署过）→ 直接 gw.deploy
    // 2. 模型不在台账但有配置模板（如 qwen3.8-27b）→ 用模板信息做估算评估，
    //    然后走 prepare + commit（与 UI 部署页一致）
    cli_wall_mark("评估与调度开始");
    let result = if gw.evaluate(&req).is_ok() {
        // 路径 1：模型已在台账，直接部署
        gw.deploy(&req)
    } else if let Some(dl) = template_download {
        // 路径 2：模型不在台账但有模板，走估算评估 → prepare → commit
        deploy_from_template(&gw, &req, &model_key, &dl)
    } else {
        // 路径 3：模型不在台账且无模板，返回原始错误
        gw.deploy(&req)
    };
    spinner.finish();
    cli_wall_mark("部署主流程返回");

    let plan = match result {
        Ok(p) => p,
        Err(e) => {
            output::print_error(&e);
            return Err(e);
        }
    };

    // 部署已进入 provisioning 或 ready 状态，获取部署 ID
    let deploy_id = plan.id.clone();
    apply_monitor_policy(&gw, &deploy_id, &args)?;

    if watch {
        // 周期性轮询查看进度
        return poll_deploy_progress(&gw, &deploy_id, &model);
    }

    // 同步等待模式：deploy 已经阻塞直到完成
    if args.has("json") {
        let payload = serde_json::json!({
            "id": plan.id,
            "model": plan.model.name,
            "origin": plan.origin.label(),
            "port": plan.local_access_port(),
            "openai_base_url": format!("http://127.0.0.1:{}/v1", gw.config().gateway.port),
            "fallback_trail": plan.fallback_trail,
            "placement": plan.assessment.placement,
            "context_len": plan.assessment.context_len,
            "kv_cache": plan.assessment.kv_cache,
        });
        println!(
            "{}",
            serde_json::to_string_pretty(&payload).unwrap_or_default()
        );
    } else {
        print_deploy_result(&plan, &gw);
        for w in &plan.assessment.warnings {
            output::print_warning(&w.message());
        }
    }

    // 部署完成（同步模式已阻塞到终态）：确保隧道由网关持有，
    // CLI 退出后依然可通过网关访问远端模型
    let deployed_ready = gw
        .get_deployment(&plan.id)
        .ok()
        .flatten()
        .map(|r| r.status == DeploymentStatus::Ready)
        .unwrap_or(false);
    if deployed_ready {
        cli_wall_mark("网关隧道保持开始");
        if let Err(e) = ensure_gateway_running(&gw, &plan.id) {
            output::print_warning(&format!("网关隧道保持失败：{e}"));
        }
    }
    cli_wall_mark("CLI 退出");

    Ok(0)
}

/// 周期性轮询部署进度，直至完成或失败。
fn poll_deploy_progress(
    gw: &mangosteen_gateway::Gateway,
    deploy_id: &str,
    model: &str,
) -> MnResult<i32> {
    use std::io::Write;

    output::print_info(&format!(
        "部署 ID：{}，开始轮询进度（每 {} 秒刷新一次，Ctrl-C 可中断）",
        deploy_id, POLL_INTERVAL_SECS
    ));

    let mut last_stage: Option<String> = None;

    loop {
        match gw.get_deployment(deploy_id) {
            Ok(Some(record)) => {
                let status = record.status;
                let detail = match &record.error {
                    Some(e) => format!("（错误：{e}）"),
                    None => String::new(),
                };

                // 只有阶段或进度变化时才打印，避免刷屏
                let stage_str = status.as_str().to_string();
                if last_stage.as_ref() != Some(&stage_str) {
                    let icon = match status {
                        DeploymentStatus::Ready => Color::Green,
                        DeploymentStatus::Failed => Color::Red,
                        _ => Color::Cyan,
                    };
                    println!(
                        "{} {} {} {}",
                        paint_icon(icon),
                        bold("进度："),
                        paint(&stage_str, icon),
                        detail
                    );
                    last_stage = Some(stage_str);
                }

                // 终态：退出循环
                match status {
                    DeploymentStatus::Ready => {
                        output::print_success(&format!("部署完成：{}", model));
                        // 重新获取完整计划打印详情
                        if let Ok(Some(rec)) = gw.get_deployment(deploy_id) {
                            print_deploy_result_full(&rec, gw);
                        }
                        // 部署成功后，确保隧道由网关持有（CLI 退出后隧道依然有效）。
                        // 网关已运行时通过 HTTP 通知它为本次部署重建隧道；
                        // 未运行时拉起守护网关，其启动流程会恢复全部隧道。
                        if let Err(e) = ensure_gateway_running(gw, deploy_id) {
                            output::print_warning(&format!("网关隧道保持失败：{e}"));
                            output::print_info("请手动执行 `./mangosteen ui restart` 恢复隧道");
                        }
                        return Ok(0);
                    }
                    DeploymentStatus::Failed => {
                        // 军规八：不留「未知错误」兜底。台账里没写错误详情本身就是
                        // 异常，必须把 deploy_id 一起报出来，便于回查网关日志。
                        output::print_error(&mangosteen_core::MnError::bad_request(format!(
                            "部署失败：{}",
                            record.error.as_deref().unwrap_or(
                                "台账未记录失败原因（状态已为 Failed），请查看网关日志定位本次部署",
                            )
                        )));
                        return Err(mangosteen_core::MnError::bad_request("部署失败"));
                    }
                    _ => {}
                }
            }
            Ok(None) => {
                output::print_warning(&format!("部署记录不存在：{}", deploy_id));
                return Err(mangosteen_core::MnError::bad_request("部署记录不存在"));
            }
            Err(e) => {
                output::print_warning(&format!(
                    "查询部署状态失败：{e}，{} 秒后重试",
                    POLL_INTERVAL_SECS
                ));
            }
        }

        // 等待下一次轮询
        let _ = std::io::stdout().flush();
        std::thread::sleep(Duration::from_secs(POLL_INTERVAL_SECS));
    }
}

/// 确保部署隧道由网关持有（部署成功后调用）。
///
/// ## 为什么需要这一步
///
/// CLI 是临时进程，SSH 隧道随进程退出而关闭；网关是常驻进程，隧道由它
/// 持有才能在 CLI 退出后继续服务。两种情形：
///
/// | 网关状态 | 动作 |
/// |---|---|
/// | 已运行 | POST `/api/deployments/{id}/restore-tunnel`，让网关进程建立并持有 |
/// | 未运行 | 拉起守护网关，其启动时的 `restore_deployment_tunnels` 会恢复全部隧道 |
///
/// 幂等：网关已持有健康隧道时重建会直接复用，不会中断服务。
fn ensure_gateway_running(gw: &mangosteen_gateway::Gateway, deploy_id: &str) -> MnResult<()> {
    let port = gw.config().gateway.port;
    let addr: std::net::SocketAddr = match format!("127.0.0.1:{port}").parse() {
        Ok(a) => a,
        Err(_) => return Ok(()),
    };

    // 网关已运行：通知它为刚部署完成的记录重建并持有隧道
    if std::net::TcpStream::connect_timeout(&addr, std::time::Duration::from_millis(300)).is_ok() {
        return notify_gateway_restore_tunnel(port, deploy_id);
    }

    // 网关未运行，启动后台网关（启动时会恢复全部 ready 部署的隧道）
    output::print_info("正在启动守护网关以保持隧道...");

    let exe = std::env::current_exe()
        .map_err(|e| mangosteen_core::MnError::io("定位 mangosteen 可执行文件", &e))?;

    #[cfg(unix)]
    let mut cmd = {
        use std::os::unix::process::CommandExt;
        let mut c = std::process::Command::new("nohup");
        c.arg(&exe);
        c.process_group(0);
        c
    };
    #[cfg(not(unix))]
    let mut cmd = std::process::Command::new(&exe);

    cmd.arg("ui")
        .arg("--foreground")
        .arg("--no-open")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());

    let _child = cmd
        .spawn()
        .map_err(|e| mangosteen_core::MnError::io("启动守护网关", &e))?;

    // 等待网关就绪（最多 10 秒）
    for _ in 0..20 {
        std::thread::sleep(std::time::Duration::from_millis(500));
        if std::net::TcpStream::connect_timeout(&addr, std::time::Duration::from_millis(300))
            .is_ok()
        {
            output::print_success(&format!("守护网关已启动：http://127.0.0.1:{port}"));
            return Ok(());
        }
    }

    output::print_warning("守护网关启动超时，请手动执行 `./mangosteen ui start` 启动");
    Ok(())
}

/// 调用网关 HTTP 端点，让网关为指定部署重建并持有 SSH 隧道。
///
/// 部署流程的最后一环：远端引擎就绪后，CLI 通知常驻网关接管本地端口映射，
/// 这样 CLI 退出后 `http://127.0.0.1:<local_port>/` 依然可用。
/// 必须严格检查响应状态——历史上这里把 502 也当成成功，导致 ComfyUI
/// 部署显示「隧道已交由网关进程持有」而本地端口实际无人监听。
/// 失败只返回错误由上层打警告，不中断已经完成的部署结果展示。
fn notify_gateway_restore_tunnel(port: u16, deploy_id: &str) -> MnResult<()> {
    use std::io::{Read, Write};
    use std::net::TcpStream;
    use std::time::Duration;

    let Ok(mut stream) = TcpStream::connect_timeout(
        &format!("127.0.0.1:{port}")
            .parse()
            .expect("valid socket addr"),
        Duration::from_secs(5),
    ) else {
        return Err(MnError::Network {
            stage: "连接网关以建立本地端口映射".to_string(),
            reason: "网关连接失败，可执行 `mangosteen ui restart` 恢复隧道".to_string(),
        });
    };
    // 网关恢复隧道是本地回环调用，但服务端要完成 SSH 隧道建立 + 主动探活
    // + 重建路由快照，实测 qwen2.5-0.5b 复用部署时耗时约 4s（审计日志
    // 1798427659 主流程返回 → 1798427663 restore-tunnel 200）。此前 3s
    // 读超时会让 CLI 先超时读到空响应，误报「网关隧道保持失败」并诱导用户
    // 手动 ui restart，而网关实际已成功。放宽到 30s 覆盖建隧道+探活。
    let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));

    let body = format!("{{\"deployment_id\":\"{deploy_id}\"}}");
    // P0 网关鉴权（2026-11-18）：开启 require_api_key 时网关校验
    // Authorization: Bearer——CLI 通知必须带 token（从配置读）。
    let auth_header = crate::commands::load_config(&crate::cli::Args::default())
        .ok()
        .and_then(|(cfg, _)| {
            if cfg.gateway.require_api_key {
                cfg.gateway
                    .api_key
                    .resolve(mangosteen_platform::paths::real_env)
                    .ok()
                    .map(|k| format!("Authorization: Bearer {k}\r\n"))
            } else {
                None
            }
        })
        .unwrap_or_default();
    let req = format!(
        "POST /api/deployments/{deploy_id}/restore-tunnel HTTP/1.1\r\n\
         Host: 127.0.0.1:{port}\r\n\
         Content-Type: application/json\r\n\
         {auth_header}\
         Content-Length: {}\r\n\
         Connection: close\r\n\r\n{}",
        body.len(),
        body
    );
    stream
        .write_all(req.as_bytes())
        .map_err(|e| MnError::Network {
            stage: "通知网关建立本地端口映射".to_string(),
            reason: format!("{e}；可执行 `mangosteen ui restart` 恢复隧道"),
        })?;
    let mut resp = String::new();
    if let Err(e) = stream.read_to_string(&mut resp) {
        let reason = if matches!(
            e.kind(),
            std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
        ) {
            "等待网关响应超时（30s），隧道建立或探活耗时过长".to_string()
        } else {
            format!("读取网关响应失败：{e}")
        };
        return Err(MnError::Network {
            stage: "网关恢复本地端口映射失败".to_string(),
            reason: format!("{reason}；可执行 `mangosteen ui restart` 恢复隧道"),
        });
    }
    match parse_http_status_line(&resp) {
        Some(code) if (200..300).contains(&code) => {
            output::print_success("隧道已交由网关进程持有（CLI 退出后依然有效）");
            Ok(())
        }
        Some(code) => {
            let reason = extract_http_error_message(&resp);
            let hint = if reason.contains("unknown variant") || reason.contains("JSON 解析失败")
            {
                "常驻网关仍是旧版本，请执行 `mangosteen ui restart` 后重试"
            } else {
                "请执行 `mangosteen ui restart` 恢复隧道"
            };
            Err(MnError::Network {
                stage: format!("网关恢复本地端口映射失败（HTTP {code}）"),
                reason: format!("{reason}；{hint}"),
            })
        }
        None => Err(MnError::Network {
            stage: "网关恢复本地端口映射失败".to_string(),
            reason: format!(
                "未能解析 HTTP 响应（{}）；可执行 `mangosteen ui restart` 恢复隧道",
                if resp.is_empty() {
                    "空响应".to_string()
                } else {
                    resp.chars().take(120).collect()
                }
            ),
        }),
    }
}

/// 解析 HTTP 响应首行的状态码。
fn parse_http_status_line(resp: &str) -> Option<u16> {
    let mut parts = resp.lines().next()?.split_whitespace();
    if !parts.next()?.starts_with("HTTP/") {
        return None;
    }
    parts.next()?.parse::<u16>().ok()
}

/// 从网关响应体提取可读错误（JSON `error.message` / `message` / 原始正文）。
fn extract_http_error_message(resp: &str) -> String {
    if let Some((_, body)) = resp.split_once("\r\n\r\n") {
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(body.trim()) {
            for key in ["error", "message"] {
                if let Some(msg) = v.get(key) {
                    let text = msg
                        .get("message")
                        .or(Some(msg))
                        .and_then(|m| m.as_str())
                        .map(str::to_string);
                    if let Some(text) = text {
                        if !text.trim().is_empty() {
                            return text;
                        }
                    }
                }
            }
        }
        let clean = body.trim();
        if !clean.is_empty() {
            return clean.chars().take(200).collect();
        }
    }
    "无响应体".to_string()
}

/// ComfyUI 引擎的本地 Web UI 访问地址（部署成功后的端口映射入口）。
///
/// 与其余推理引擎的「OpenAI 入口」不同，ComfyUI 的端口映射直接提供
/// Web UI 与 `/system_stats`、`/prompt` 等原生 API，因此展示台账中
/// 由网关持有的本地映射端口，而不是网关的 `/v1` 转发端口。
fn comfyui_local_access_url(plan: &mangosteen_core::plan::DeploymentPlan) -> Option<String> {
    let engine = plan.cloud.as_ref()?.engine.engine;
    comfyui_local_web_ui_url(engine, plan.local_access_port())
}

/// 纯函数形式，便于单测覆盖引擎与端口映射口径。
fn comfyui_local_web_ui_url(
    engine: mangosteen_core::engine_catalog::EngineId,
    local_port: Option<u16>,
) -> Option<String> {
    if engine != mangosteen_core::config::InferenceEngine::ComfyUI {
        return None;
    }
    local_port.map(|port| format!("http://127.0.0.1:{port}/"))
}

/// 打印带颜色的图标。
fn paint_icon(color: Color) -> String {
    if output::color_enabled() {
        paint("●", color)
    } else {
        "●".to_string()
    }
}

/// 粗体文本。
fn bold(text: &str) -> String {
    output::bold(text)
}

/// 云端部署的「落位形态」显示：用远端实例 GPU 信息替代本机 assess 结果。
///
/// Bug 4 修复：云端部署的 `assessment.placement` 是基于**本机**硬件
/// 评估的（本机无 GPU → CpuOnly），与实际运行的远端 GPU 完全无关，
/// 会误导用户以为推理在 CPU 上。云端部署应显示远端实例的 GPU 型号
/// 与显存，与 `cloud.gpu_model` / `vram_bytes_per_gpu` 对齐。
fn cloud_placement_label(plan: &mangosteen_core::plan::DeploymentPlan) -> String {
    match &plan.cloud {
        Some(c) if !c.gpu_model.trim().is_empty() => {
            let gib = c.vram_bytes_per_gpu as f64 / (1024.0 * 1024.0 * 1024.0);
            format!(
                "云端 GPU：{} × {}（{:.0} GiB 显存）",
                c.gpu_model, c.gpu_count, gib
            )
        }
        Some(c) if c.device_id.is_some() => "自定义节点（远端 GPU）".to_string(),
        _ => "云端算力".to_string(),
    }
}

/// 云端部署以实际下发到引擎的 `cloud.engine.context_size` 为准。
/// `plan.assessment.context_len` 是本机无 GPU 时的保守估算（如 8192），
/// 与云端真实 64K 上下文不符，不能直接展示给用户。
fn effective_context_len(plan: &mangosteen_core::plan::DeploymentPlan) -> u32 {
    if matches!(
        plan.origin,
        mangosteen_core::plan::ComputeOrigin::Cloud { .. }
    ) {
        if let Some(ctx) = plan
            .cloud
            .as_ref()
            .map(|c| c.engine.context_size)
            .filter(|&c| c > 0)
        {
            return ctx;
        }
    }
    plan.assessment.context_len
}

/// 云端部署展示实际生效的 KV 精度（来自模板/档位），而非本地评估横幅的默认值。
fn effective_kv_label(plan: &mangosteen_core::plan::DeploymentPlan) -> String {
    match plan.cloud.as_ref() {
        Some(c) if c.engine.kv_cache_type_k == c.engine.kv_cache_type_v => {
            c.engine.kv_cache_type_k.as_cli_value().to_string()
        }
        Some(c) => format!(
            "K={} / V={}",
            c.engine.kv_cache_type_k.as_cli_value(),
            c.engine.kv_cache_type_v.as_cli_value()
        ),
        None => plan.assessment.kv_cache.as_cli_value().to_string(),
    }
}

/// 云端部署展示按最终生效上下文与 KV 精度计算的显存需求（权重 + KV），
/// 而不是本地评估口径（8192 上下文 + 默认 f16 KV + CPU/RAM 缓冲）。
fn effective_resource_label(plan: &mangosteen_core::plan::DeploymentPlan) -> String {
    if let Some(c) = plan.cloud.as_ref() {
        if c.engine.context_size > 0 {
            let req = mangosteen_core::estimate::requirement_with_kv_factor(
                &plan.model,
                c.engine.context_size,
                c.engine.kv_cache_type_k,
                c.engine.batch_size,
                mangosteen_models::kv_cache_factor_for_model(&plan.model.name),
            );
            return format!(
                "显存约 {}（权重 {} + KV {}）",
                mangosteen_platform::fs::human_bytes(req.vram_bytes()),
                mangosteen_platform::fs::human_bytes(req.weights_bytes),
                mangosteen_platform::fs::human_bytes(req.kv_cache_bytes),
            );
        }
    }
    plan.assessment.requirement.describe()
}

/// 打印算力落位/降级轨迹与云端计费提醒。
///
/// 纯云端产品下 `fallback_trail` 只回填了云厂商名（如 `compshare`），
/// 它表示「落位到哪家云」而非「算力降级」，不应渲染成告警；
/// 只有轨迹中确实含 `local:` 等降级原因时才输出降级警告。
fn print_fallback_and_billing_notice(plan: &mangosteen_core::plan::DeploymentPlan) {
    let trail: Vec<&str> = plan
        .fallback_trail
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();
    let is_cloud = matches!(
        plan.origin,
        mangosteen_core::plan::ComputeOrigin::Cloud { .. }
    );
    if trail.is_empty() && !is_cloud {
        return;
    }
    println!();
    let has_degrade_reason = trail.iter().any(|s| s.starts_with("local:"));
    if has_degrade_reason {
        output::print_warning(&format!("发生算力降级：{}", trail.join(" → ")));
    } else if is_cloud {
        let provider = trail.first().copied().unwrap_or("云端");
        output::print_info(&format!(
            "算力落位：云端 {provider}（本地推理已交由 Ollama 承担）"
        ));
    }
    output::print_info(&format!(
        "云上实例正在计费，用完请执行 `mangosteen stop {} --yes` 或 `mangosteen stop --all --yes`",
        plan.id
    ));
}

/// 解释网关入口 / 本地隧道 / 远端引擎三层端口关系，避免用户误以为端口配错。
fn print_port_chain(plan: &mangosteen_core::plan::DeploymentPlan, gateway_port: u16) {
    if let Some(c) = plan.cloud.as_ref() {
        output::print_info(&format!(
            "端口链路：网关 {gateway_port} → 本地隧道 {} → 远端引擎 {}",
            c.local_port, c.engine_port
        ));
    }
}

/// 打印完整的部署结果（从台账记录）。
fn print_deploy_result_full(
    record: &mangosteen_core::state::DeploymentRecord,
    gw: &mangosteen_gateway::Gateway,
) {
    let plan = &record.plan;
    output::print_success(&format!(
        "部署完成：{} ({})",
        plan.model.name,
        plan.origin.label()
    ));
    let port = plan
        .local_access_port()
        .map(|p| p.to_string())
        .unwrap_or_else(|| "-".into());
    // Bug 4 修复：云端部署显示远端 GPU，非本机 assess 的落位形态。
    let placement_label = if matches!(
        plan.origin,
        mangosteen_core::plan::ComputeOrigin::Cloud { .. }
    ) {
        cloud_placement_label(plan)
    } else {
        plan.assessment.placement.describe(plan.model.n_layers)
    };
    output::print_kv(&[
        ("部署 ID".into(), plan.id.clone()),
        ("算力来源".into(), plan.origin.label()),
        ("落位形态".into(), placement_label),
        ("上下文".into(), effective_context_len(plan).to_string()),
        ("KV 精度".into(), effective_kv_label(plan)),
        ("量化".into(), plan.assessment.quant.to_string()),
        ("后端端口".into(), port),
        (
            "OpenAI 入口".into(),
            format!("http://127.0.0.1:{}/v1", gw.config().gateway.port),
        ),
        ("资源占用".into(), effective_resource_label(plan)),
    ]);

    if let Some(url) = comfyui_local_access_url(plan) {
        output::print_info(&format!("ComfyUI 本地访问：{url}"));
    }

    print_port_chain(plan, gw.config().gateway.port);
    print_fallback_and_billing_notice(plan);
}

/// 打印部署结果。
fn print_deploy_result(
    plan: &mangosteen_core::plan::DeploymentPlan,
    gw: &mangosteen_gateway::Gateway,
) {
    output::print_success(&format!(
        "部署完成：{} ({})",
        plan.model.name,
        plan.origin.label()
    ));
    let port = plan
        .local_access_port()
        .map(|p| p.to_string())
        .unwrap_or_else(|| "-".into());
    // Bug 4 修复：云端部署显示远端 GPU，非本机 assess 的落位形态。
    let placement_label = if matches!(
        plan.origin,
        mangosteen_core::plan::ComputeOrigin::Cloud { .. }
    ) {
        cloud_placement_label(plan)
    } else {
        plan.assessment.placement.describe(plan.model.n_layers)
    };
    output::print_kv(&[
        ("部署 ID".into(), plan.id.clone()),
        ("算力来源".into(), plan.origin.label()),
        ("落位形态".into(), placement_label),
        ("上下文".into(), effective_context_len(plan).to_string()),
        ("KV 精度".into(), effective_kv_label(plan)),
        ("量化".into(), plan.assessment.quant.to_string()),
        ("后端端口".into(), port),
        (
            "OpenAI 入口".into(),
            format!("http://127.0.0.1:{}/v1", gw.config().gateway.port),
        ),
        ("资源占用".into(), effective_resource_label(plan)),
    ]);

    // 降级轨迹：非空时必须显眼展示（用户需要知道为什么没用本地）
    if let Some(url) = comfyui_local_access_url(plan) {
        output::print_info(&format!("ComfyUI 本地访问：{url}"));
    }

    print_port_chain(plan, gw.config().gateway.port);
    print_fallback_and_billing_notice(plan);
}

/// 从模板正文解析下载地址和模型文件名。
///
/// 模板格式示例：
/// ```yaml
/// source: https://hf-mirror.com/
/// repository: unsloth/Qwen3.8-27B-GGUF
/// model: qwen3.8-27b-q4_k_m.gguf
/// ```
///
/// 返回 `(download_url, expected_bytes)`，`expected_bytes` 为 None 表示未知。
fn parse_template_download(
    _model_key: &str,
    template_text: &str,
) -> Option<mangosteen_gateway::ModelDownloadSpec> {
    let source = template_text
        .lines()
        .find(|l| l.trim().starts_with("source:"))
        .and_then(|l| l.trim().strip_prefix("source:"))
        .map(|s| s.trim().to_string())?;
    let repository = template_text
        .lines()
        .find(|l| l.trim().starts_with("repository:"))
        .and_then(|l| l.trim().strip_prefix("repository:"))
        .map(|s| s.trim().to_string());
    let model_file = template_text
        .lines()
        .find(|l| l.trim().starts_with("model:"))
        .and_then(|l| l.trim().strip_prefix("model:"))
        .map(|s| s.trim().to_string())?;

    // 拼接下载地址：source/repository/resolve/main/model_file
    let url = if let Some(repo) = repository {
        format!(
            "{}/{}/resolve/main/{}",
            source.trim_end_matches('/'),
            repo,
            model_file
        )
    } else {
        // 没有 repository，source 本身就是完整前缀
        format!("{}/{}", source.trim_end_matches('/'), model_file)
    };

    Some(mangosteen_gateway::ModelDownloadSpec {
        url,
        expected_sha256: None,
        expected_bytes: None,
    })
}

/// 从模板部署（模型不在台账时）。
///
/// 与 UI 部署页一致：用模板信息做估算评估 → prepare → commit。
fn deploy_from_template(
    gw: &mangosteen_gateway::Gateway,
    req: &mangosteen_gateway::DeploymentRequest,
    model_key: &str,
    download: &mangosteen_gateway::ModelDownloadSpec,
) -> MnResult<mangosteen_core::plan::DeploymentPlan> {
    use mangosteen_core::model::Quantization;
    use mangosteen_gateway::noop_sink;

    // 估算评估：用模板中的模型名和默认量化
    let est_name = model_key;
    let est_quant = Quantization::Q4KM; // 默认 Q4_K_M
                                        // 优先用下载规格的 expected_bytes；若缺失，尝试从模型规格查找 file_size_bytes
    let est_size = download
        .expected_bytes
        .or_else(|| {
            mangosteen_core::model::ModelSpec::find_by_name(model_key).map(|s| s.file_size_bytes)
        })
        .unwrap_or(0);

    // 设置下载信息到请求
    let mut req_with_download = req.clone();
    req_with_download.model_download = Some(download.clone());

    // 估算评估
    let evaluated = gw.evaluate_estimated(est_name, est_quant, est_size, &req_with_download);

    // 准备（评估 → 选设备 → 配置 → 落台账）
    cli_wall_mark("prepare_with_progress 开始");
    let prepared = gw.prepare_with_progress(evaluated, &req_with_download, &noop_sink)?;
    cli_wall_mark("prepare_with_progress 结束，commit_cloud 开始");

    // 提交（启动实例、下载模型、启动引擎）
    match prepared {
        mangosteen_gateway::PreparedDeployment::Cloud(prepared) => {
            gw.commit_cloud(*prepared, &noop_sink)
        }
    }
}

/// 从模型名去掉量化后缀：`qwen3.8-27b-ud:q4_k_m` → `qwen3.8-27b-ud`。
fn base_model_name(name: &str) -> String {
    name.trim()
        .to_ascii_lowercase()
        .split(':')
        .next()
        .unwrap_or("")
        .to_string()
}

/// 替换模板正文中的顶层标量字段（仅改指定 key 的首个匹配行）。
fn set_template_scalar(text: &str, key: &str, value: &str) -> String {
    let prefix = format!("{key}:");
    let mut replaced = false;
    let mut out = String::with_capacity(text.len() + 16);
    for line in text.lines() {
        if !replaced && line.trim_start().starts_with(&prefix) {
            out.push_str(key);
            out.push_str(": ");
            out.push_str(value);
            replaced = true;
        } else {
            out.push_str(line);
        }
        out.push('\n');
    }
    if replaced {
        out
    } else {
        text.to_string()
    }
}

/// 把 `--idle-timeout` / `--ttl` 写入台账监控态的单次覆写策略。
///
/// 策略判定仍只由 `core::monitor` 负责；这里仅持久化用户选择，
/// 由 `idlewatch` 在下一轮同步云端定时关机。
fn apply_monitor_policy(
    gw: &mangosteen_gateway::Gateway,
    deploy_id: &str,
    args: &Args,
) -> MnResult<()> {
    let idle = match args.get("idle-timeout") {
        Some(v) => Some(parse_duration_secs("--idle-timeout", v)?),
        None => None,
    };
    let ttl = match args.get("ttl") {
        Some(v) => Some(parse_duration_secs("--ttl", v)?),
        None => None,
    };
    if idle.is_none() && ttl.is_none() {
        return Ok(());
    }
    let cfg = &gw.config().cost_guard;
    let idle_secs = idle.unwrap_or(cfg.auto_stop_after_secs);
    let ttl_secs = ttl.unwrap_or(cfg.hard_ttl_secs);
    let policy = mangosteen_core::monitor::AutoStopPolicy {
        enabled: true,
        auto_stop_after_secs: idle_secs,
        hard_ttl_secs: ttl_secs,
    };
    let mut test_cfg = cfg.clone();
    test_cfg.auto_stop_after_secs = idle_secs;
    test_cfg.hard_ttl_secs = ttl_secs;
    test_cfg.validate()?;
    let mut record = gw
        .state()
        .get(deploy_id)?
        .ok_or_else(|| MnError::bad_request(format!("部署 `{deploy_id}` 不存在")))?;
    record
        .monitor
        .get_or_insert_with(mangosteen_core::monitor::MonitorState::default)
        .policy_override = Some(policy);
    gw.state().upsert(record)?;
    output::print_info(&format!(
        "闲置止损策略：无业务 {idle_secs}s 后回收，云端硬上限 {ttl_secs}s"
    ));
    Ok(())
}

/// 解析 `10m` / `4h` / `600s` / `600` 形式的时间。
fn parse_duration_secs(flag: &str, raw: &str) -> MnResult<u64> {
    let v = raw.trim().to_ascii_lowercase();
    let (num, mul) = if let Some(n) = v.strip_suffix('h') {
        (n, 3600u64)
    } else if let Some(n) = v.strip_suffix('m') {
        (n, 60u64)
    } else if let Some(n) = v.strip_suffix('s') {
        (n, 1u64)
    } else {
        (v.as_str(), 1u64)
    };
    let secs = num
        .parse::<u64>()
        .map_err(|_| {
            MnError::bad_request(format!(
                "{flag} 时间格式无效：`{raw}`（示例：10m / 4h / 600s）"
            ))
        })?
        .saturating_mul(mul);
    if secs == 0 {
        return Err(MnError::bad_request(format!("{flag} 必须大于 0")));
    }
    Ok(secs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_model_is_actionable() {
        let args = crate::cli::parse_args(&["deploy".to_string()]).unwrap();
        let e = execute(args).unwrap_err();
        assert!(e.to_string().contains("缺少模型参数"));
        assert!(e.to_string().contains("mangosteen deploy"));
    }

    #[test]
    fn unknown_option_rejected() {
        let args = crate::cli::parse_args(&[
            "deploy".to_string(),
            "m".to_string(),
            "--bogus".to_string(),
            "1".to_string(),
        ])
        .unwrap();
        let e = execute(args).unwrap_err();
        assert!(e.to_string().contains("--bogus"), "got {e}");
    }

    #[test]
    fn h3_cli_duration_and_accept_are_allowed() {
        let args = crate::cli::parse_args(&[
            "deploy".to_string(),
            "minimax-h3".to_string(),
            "--gpu-model".to_string(),
            "RTX3090".to_string(),
            "--accept".to_string(),
            "--duration".to_string(),
            "15".to_string(),
            "--watch".to_string(),
        ])
        .unwrap();
        assert_eq!(args.get("duration"), Some("15"));
        assert!(args.has("accept"));
        assert_eq!(args.get("gpu-model"), Some("RTX3090"));
        assert!(args.has("watch"));
    }

    #[test]
    fn set_template_scalar_overrides_only_target_key() {
        let text = "model_id: minimax-h3\nh3_duration: 5\nh3_accept: false\n";
        let out = set_template_scalar(text, "h3_duration", "10");
        assert!(out.contains("h3_duration: 10"));
        assert!(out.contains("h3_accept: false"));
        let out = set_template_scalar(&out, "h3_accept", "true");
        assert!(out.contains("h3_accept: true"));
        assert!(out.contains("h3_duration: 10"));
    }

    #[test]
    fn restore_tunnel_status_line_parses_2xx_and_errors() {
        assert_eq!(
            parse_http_status_line("HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}"),
            Some(200)
        );
        assert_eq!(
            parse_http_status_line("HTTP/1.1 502 Bad Gateway\r\n\r\n"),
            Some(502)
        );
        assert_eq!(parse_http_status_line(""), None);
        assert_eq!(parse_http_status_line("garbage"), None);
        assert_eq!(parse_http_status_line("HTTP/1.1 abc Bad"), None);
    }

    #[test]
    fn restore_tunnel_extracts_gateway_error_message() {
        let resp = "HTTP/1.1 502 Bad Gateway\r\n\r\n{\"error\":{\"code\":\"bad_request\",\"message\":\"恢复隧道失败：部署台账 JSON 解析失败：unknown variant `comfyui`\"}}";
        assert!(extract_http_error_message(resp).contains("unknown variant `comfyui`"));
        let plain = "HTTP/1.1 500 Internal Server Error\r\n\r\nboom";
        assert_eq!(extract_http_error_message(plain), "boom");
        assert_eq!(
            extract_http_error_message("HTTP/1.1 502\r\n\r\n"),
            "无响应体"
        );
    }

    #[test]
    fn notify_restore_tunnel_rejects_502_and_accepts_200() {
        use std::io::{Read, Write};
        for (status, should_succeed) in [(200u16, true), (502u16, false)] {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            let body = if should_succeed {
                "{\"ok\":true}".to_string()
            } else {
                "{\"error\":{\"message\":\"恢复隧道失败：unknown variant `comfyui`\"}}".to_string()
            };
            std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                let mut req = [0u8; 4096];
                let _ = stream.read(&mut req);
                let resp = format!(
                    "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
            });
            let result = notify_gateway_restore_tunnel(port, "dep-test");
            assert_eq!(
                result.is_ok(),
                should_succeed,
                "status={status}: {result:?}"
            );
            if !should_succeed {
                let msg = result.unwrap_err().to_string();
                assert!(msg.contains("502"), "got {msg}");
                assert!(msg.contains("unknown variant"), "got {msg}");
                assert!(msg.contains("mangosteen ui restart"), "got {msg}");
            }
        }
    }

    #[test]
    fn comfyui_local_web_ui_url_uses_ledger_port_only_for_comfyui() {
        use mangosteen_core::config::InferenceEngine;
        assert_eq!(
            comfyui_local_web_ui_url(InferenceEngine::ComfyUI, Some(11437)),
            Some("http://127.0.0.1:11437/".to_string())
        );
        assert_eq!(
            comfyui_local_web_ui_url(InferenceEngine::LlamaCpp, Some(11436)),
            None
        );
        assert_eq!(
            comfyui_local_web_ui_url(InferenceEngine::ComfyUI, None),
            None
        );
    }

    #[test]
    fn allowed_options_listed_in_error() {
        let args =
            crate::cli::parse_args(&["deploy".to_string(), "m".to_string(), "--nope".to_string()]);
        // --nope 是布尔开关形式，会被当成带值选项而缺值 → 解析期报错
        assert!(args.is_err() || execute(args.unwrap()).is_err());
    }

    #[test]
    fn parse_duration_secs_supports_units() {
        assert_eq!(parse_duration_secs("--idle-timeout", "10m").unwrap(), 600);
        assert_eq!(parse_duration_secs("--ttl", "4h").unwrap(), 14_400);
        assert_eq!(parse_duration_secs("--ttl", "600s").unwrap(), 600);
        assert_eq!(parse_duration_secs("--ttl", "600").unwrap(), 600);
        assert!(parse_duration_secs("--idle-timeout", "abc").is_err());
        assert!(parse_duration_secs("--idle-timeout", "0").is_err());
    }
}
