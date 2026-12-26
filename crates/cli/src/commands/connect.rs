//! `mangosteen connect agent <目标>`
//!
//! 归属：**用户交互层 → 命令 `connect`**。
//!
//! 把本机已就绪的 Mangosteen 网关（OpenAI 兼容接口）接入外部 AI 客户端。
//! 目标结构预留两级扩展（`connect <类型> <目标>`），当前支持：
//!
//! | 目标 | 作用 |
//! |------|------|
//! | `workbuddy` | 写入 WorkBuddy 自定义模型配置（`~/.workbuddy/models.json`） |
//! | `claude` | 写入 Claude Code 环境变量（`~/.claude/settings.json` 的 `env` 块） |
//!
//! 流水线：装载配置 → 读取部署台账，筛出**部署成功（Ready）且运行中（Active）**的模型
//! → 读/合并/备份/写入目标配置 → 输出后续步骤指引。
//!
//! ## 为什么只连 Ready + Active 模型
//!
//! 网关的 `GET /v1/models` 会列出**全部已下载模型**（含 stopped / failed 的历史部署），
//! 若直接取用，会把未运行的模型写进 Claude Code / WorkBuddy 配置——表现为
//! 「连接成功，但一发消息就报模型不可用」。因此 connect 只信任部署台账：
//! 仅 `status == Ready && run_status == Active` 的部署才可连接。
//!
//! ## WorkBuddy models.json 真实结构
//!
//! JSON 数组，条目字段：`id / name / vendor / url / apiKey / supportsToolCall /
//! supportsImages / supportsReasoning / useCustomProtocol`（WorkBuddy App 管理，
//! 可能带 `reasoning` / `maxInputTokens` 等可选字段）。
//!
//! ## 安全边界
//! * 模型来源只读本地部署台账（`Gateway::status`），不触网、不依赖网关进程是否在跑；
//! * models.json 写前自动备份（`models.json.bak-<ts>`），0600 原子写；
//! * 既有文件解析失败/结构不符时默认中止，`--force` 才覆盖（且先备份）。

use std::path::{Path, PathBuf};

use mangosteen_core::state::{DeploymentStatus, RunStatus};
use mangosteen_core::{MnError, MnResult};
use mangosteen_gateway::{ActiveDeployment, Gateway};

use crate::cli::Args;
use crate::commands::{build_gateway, reject_unknown_options};
use crate::output;

/// 允许的选项（--json / --quiet 为全局开关，由 reject_unknown_options 放行）。
const ALLOWED: &[&str] = &["force", "print", "model"];

/// 入口。
pub fn run(args: Args) -> MnResult<i32> {
    if args.has("help") {
        print_connect_help();
        return Ok(0);
    }
    reject_unknown_options(&args, ALLOWED)?;

    match args.pos(1).unwrap_or("agent") {
        "agent" => run_agent(args),
        other => Err(MnError::bad_request(format!(
            "未知连接类型 `{other}`。当前支持：agent（AI 客户端）"
        ))),
    }
}

/// `connect agent <目标>`：按目标分发。
fn run_agent(args: Args) -> MnResult<i32> {
    let target = args.require_pos(2, "<目标>")?;
    match target {
        "workbuddy" => connect_workbuddy(args),
        "claude" => connect_claude(args),
        other => Err(MnError::bad_request(format!(
            "未知目标 `{other}`。当前支持：workbuddy, claude"
        ))),
    }
}

/// `connect agent workbuddy`：把**部署成功（Ready）且运行中（Active）**的模型
/// 写入 WorkBuddy models.json。
///
/// 默认写入全部可连接模型；`--model <id>` 只写指定模型（必须是 Ready + Active）。
fn connect_workbuddy(args: Args) -> MnResult<i32> {
    let gw = build_gateway(&args)?;
    let port = gw.config().gateway.port;
    let key = if gw.config().gateway.require_api_key {
        gw.config()
            .gateway
            .api_key
            .resolve(mangosteen_platform::paths::real_env)?
    } else {
        String::new()
    };

    let dry_run = args.has("print");

    // 模型来源：只取「部署成功（Ready）且运行中（Active）」的部署，
    // 不再用 /v1/models（它会混入 stopped/failed 的历史模型）。
    let connectable = connectable_models(&gw)?;
    let model_ids = select_models(&connectable, args.get("model"))?;
    if model_ids.is_empty() {
        return Err(no_connectable_error());
    }

    let path =
        mangosteen_platform::paths::workbuddy_models_file(&mangosteen_platform::paths::real_env);

    let outcome = write_workbuddy_config(WriteWorkbuddyParams {
        path: &path,
        model_ids: &model_ids,
        key: &key,
        port,
        force: args.has("force"),
        dry_run,
    })?;

    if dry_run {
        println!("{}", outcome.text);
        return Ok(0);
    }

    if args.has("json") {
        println!(
            "{}",
            serde_json::json!({
                "ok": true,
                "path": path.display().to_string(),
                "models": outcome.models,
                "backup": outcome.backup.map(|p| p.display().to_string()),
            })
        );
        return Ok(0);
    }

    output::print_success(&format!("已写入 {}", path.display()));
    output::print_kv(&[
        (
            "接口地址".to_string(),
            format!("http://127.0.0.1:{port}/v1"),
        ),
        ("模型".to_string(), format!("{} 个", outcome.models.len())),
        (
            "备份".to_string(),
            outcome
                .backup
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "-".to_string()),
        ),
    ]);
    println!();
    println!("{}", output::bold("后续步骤"));
    println!("  1. 重启 WorkBuddy（或在设置页重新加载模型列表）");
    println!("  2. 在模型选择中选择「自定义 / Mangosteen」下的模型");
    println!("  3. 若未生效：`mangosteen connect agent workbuddy --print` 查看将写入的内容");
    Ok(0)
}

/// `connect agent claude`：把**部署成功（Ready）且运行中（Active）**的模型
/// 写入 Claude Code 配置（`~/.claude/settings.json`）。
///
/// Claude Code 通过 `env` 块读取 `ANTHROPIC_BASE_URL` / `ANTHROPIC_AUTH_TOKEN` /
/// `ANTHROPIC_MODEL` / `ANTHROPIC_SMALL_FAST_MODEL`。单模型网关下主模型与
/// 小模型都取同一个可连接模型；多模型时用 `--model <id>` 指定。
fn connect_claude(args: Args) -> MnResult<i32> {
    let gw = build_gateway(&args)?;
    let port = gw.config().gateway.port;
    let key = if gw.config().gateway.require_api_key {
        gw.config()
            .gateway
            .api_key
            .resolve(mangosteen_platform::paths::real_env)?
    } else {
        String::new()
    };

    let dry_run = args.has("print");

    // 模型来源：只取「部署成功（Ready）且运行中（Active）」的部署，
    // 不再用 /v1/models（它会混入 stopped/failed 的历史模型）。
    let connectable = connectable_models(&gw)?;
    let mut model_ids = select_models(&connectable, args.get("model"))?;
    if model_ids.is_empty() {
        return Err(no_connectable_error());
    }
    // Claude Code 单模型：取第一个可连接模型（--model 已收敛为唯一）。
    let model = model_ids.remove(0);

    let path =
        mangosteen_platform::paths::claude_settings_file(&mangosteen_platform::paths::real_env);

    let outcome = write_claude_config(WriteClaudeParams {
        path: &path,
        model: &model,
        key: &key,
        port,
        force: args.has("force"),
        dry_run,
    })?;

    if dry_run {
        println!("{}", outcome.text);
        return Ok(0);
    }

    if args.has("json") {
        println!(
            "{}",
            serde_json::json!({
                "ok": true,
                "path": path.display().to_string(),
                "models": outcome.models,
                "backup": outcome.backup.map(|p| p.display().to_string()),
            })
        );
        return Ok(0);
    }

    output::print_success(&format!("已写入 {}", path.display()));
    output::print_kv(&[
        ("接口地址".to_string(), format!("http://127.0.0.1:{port}")),
        ("模型".to_string(), model),
        (
            "备份".to_string(),
            outcome
                .backup
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "-".to_string()),
        ),
    ]);
    println!();
    println!("{}", output::bold("后续步骤"));
    println!("  1. 新开一个终端（或重启 Claude Code）使 env 生效");
    println!("  2. 运行 `claude` 即可使用 Mangosteen 部署的模型");
    println!("  3. 若未生效：`mangosteen connect agent claude --print` 查看将写入的内容");
    Ok(0)
}

/// 读取部署台账，返回**可连接**的部署（`status == Ready && run_status == Active`）。
///
/// 这是 connect 的唯一模型来源：只读本地台账，不触网、不依赖网关进程是否在跑。
fn connectable_models(gw: &Gateway) -> MnResult<Vec<ActiveDeployment>> {
    Ok(filter_connectable(gw.status()?.active))
}

/// 从活跃部署列表中筛出「Ready + Active」的可连接部署（纯函数，便于单测）。
fn filter_connectable(active: Vec<ActiveDeployment>) -> Vec<ActiveDeployment> {
    active
        .into_iter()
        .filter(|a| a.status == DeploymentStatus::Ready && a.run_status == RunStatus::Active)
        .collect()
}

/// 从可连接部署中解析要写入的模型 ID 列表（纯函数，便于单测）。
///
/// - `want` 为 `None` / 空串：返回全部可连接模型 ID；
/// - `want` 指定：精确匹配 `model`，或去量化后缀（`:` 前段）宽松匹配；
///   未命中返回错误，并列出当前可连接模型。
fn select_models(connectable: &[ActiveDeployment], want: Option<&str>) -> MnResult<Vec<String>> {
    let want = want.map(str::trim).filter(|s| !s.is_empty());
    let Some(want) = want else {
        return Ok(connectable.iter().map(|a| a.model.clone()).collect());
    };
    let hit = connectable
        .iter()
        .find(|a| a.model == want || a.model.split(':').next() == Some(want));
    match hit {
        Some(a) => Ok(vec![a.model.clone()]),
        None => {
            let running: Vec<&str> = connectable.iter().map(|a| a.model.as_str()).collect();
            Err(MnError::bad_request(format!(
                "模型 `{want}` 未部署成功或未运行，无法连接。\n\
                 当前可连接（Ready + Active）：{}",
                if running.is_empty() {
                    "（无）".to_string()
                } else {
                    running.join(", ")
                }
            )))
        }
    }
}

/// 没有任何可连接模型时的错误（部署成功 + 运行 active 缺一不可）。
fn no_connectable_error() -> MnError {
    MnError::bad_request(
        "没有可连接的模型：未找到部署成功（ready）且运行中（active）的部署。\n\
         请先执行 `mangosteen deploy <模型>` 部署并等待就绪后再连接"
            .to_string(),
    )
}

/// 写入结果。
#[derive(Debug)]
struct WriteOutcome {
    /// 将写入（或已写入）的 JSON 文本。
    text: String,
    /// 备份文件路径（无既有文件时为 `None`）。
    backup: Option<PathBuf>,
    /// 写入的模型 ID 列表。
    models: Vec<String>,
}

/// 读-合并-备份-写 models.json。
///
/// `path` 显式传入（而非内部读环境变量），便于测试用临时目录隔离。
/// `dry_run`（`--print`）只返回将写入的文本，不落盘、不产生备份。
///
/// WorkBuddy models.json 的真实结构为 **JSON 数组**，条目字段：
/// `id / name / vendor / url / apiKey / supportsToolCall / supportsImages /
/// supportsReasoning / useCustomProtocol`。解析成功但顶层不是数组时，
/// 与解析失败同等对待（默认报错，`--force` 备份后重建）。
/// WorkBuddy 配置写入参数（军规十一：函数入参 ≤5）。
struct WriteWorkbuddyParams<'a> {
    path: &'a Path,
    model_ids: &'a [String],
    key: &'a str,
    port: u16,
    force: bool,
    dry_run: bool,
}

/// Claude 配置写入参数（军规十一：函数入参 ≤5）。
struct WriteClaudeParams<'a> {
    path: &'a Path,
    model: &'a str,
    key: &'a str,
    port: u16,
    force: bool,
    dry_run: bool,
}

fn write_workbuddy_config(p: WriteWorkbuddyParams<'_>) -> MnResult<WriteOutcome> {
    let WriteWorkbuddyParams {
        path,
        model_ids,
        key,
        port,
        force,
        dry_run,
    } = p;
    // 1. 读现有文件：不存在 → None；解析失败/结构不符 → 报错（--force 时置 None 走重建）
    let existing: Option<Vec<serde_json::Value>> = match std::fs::read_to_string(path) {
        Ok(text) => match serde_json::from_str::<serde_json::Value>(&text) {
            Ok(serde_json::Value::Array(arr)) => Some(arr),
            Ok(_) => {
                if !force {
                    return Err(MnError::bad_request(format!(
                        "{} 顶层不是 JSON 数组，与 WorkBuddy models.json 结构不符。\
                         请检查其内容，或加 --force 覆盖（会先备份）",
                        path.display()
                    )));
                }
                None
            }
            Err(e) => {
                if !force {
                    return Err(MnError::bad_request(format!(
                        "解析 {} 失败：{e}。该文件由 WorkBuddy 管理，请检查其内容，\
                         或加 --force 覆盖（会先备份）",
                        path.display()
                    )));
                }
                None
            }
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(MnError::io(format!("读取 {}", path.display()), &e)),
    };

    // 2. 备份（存在既有文件时；--force 重建场景下备份同样生效）
    let backup = if path.is_file() {
        Some(backup_file(path)?)
    } else {
        None
    };

    // 3. 合并 + 序列化
    let doc = build_document(existing, model_ids, key, port);
    let text = serde_json::to_string_pretty(&doc)
        .map_err(|e| MnError::bad_request(format!("序列化失败：{e}")))?;

    // 4. 原子写 0600（--print 跳过）
    if !dry_run {
        mangosteen_platform::fs::atomic_write_private(path, text.as_bytes())?;
    }

    Ok(WriteOutcome {
        text,
        backup,
        models: model_ids.to_vec(),
    })
}

/// 备份为 `models.json.bak-<unix_ts>`，返回备份路径。
fn backup_file(path: &Path) -> MnResult<PathBuf> {
    let ts = mangosteen_core::time::now_unix();
    let bak = path.with_extension(format!("json.bak-{ts}"));
    std::fs::copy(path, &bak).map_err(|e| MnError::io("备份 models.json", &e))?;
    Ok(bak)
}

/// 构造/合并 WorkBuddy models.json（JSON 数组，`serde_json::Value` 合并保留未知字段）。
///
/// 已实测具备视觉理解能力的模型前缀（vLLM 加载视觉编码器并支持 `image_url`）。
/// 其余模型默认关闭，upsert 时仍保留用户已确认的值。
fn model_supports_images(model_id: &str) -> bool {
    model_id.starts_with("qwen4-")
}

/// 按模型模板声明的上下文推导 WorkBuddy 输入/输出预算。
///
/// 64K 上下文窗口红线：内置对话模型默认 ≥65536；`maxInputTokens + maxOutputTokens
/// ≤ context`，避免客户端在提示词拼满时触发 vLLM 的 `prompt + max_tokens >
/// max_model_len` 400。输出预算取 4096（且不超过 context/4），其余留给输入。
fn workbuddy_token_budget(model_id: &str) -> (u64, u64) {
    let context = mangosteen_models::builtin_default_template(model_id)
        .and_then(|t| mangosteen_models::resolve(model_id, t).ok())
        .map(|s| s.context as u64)
        .unwrap_or(65536);
    let max_output = 4096_u64.min(context / 4).max(1);
    let max_input = context.saturating_sub(max_output);
    (max_input, max_output)
}

/// 每个模型生成一个条目；合并键：`vendor` 为 `Custom` 且 `url` 归一化
/// （去首尾 `/`）后相同 → upsert（逐键覆盖已知字段、保留条目内未知字段，
/// 如 WorkBuddy 自加的 `reasoning` / `maxInputTokens`）。
fn build_document(
    existing: Option<Vec<serde_json::Value>>,
    model_ids: &[String],
    key: &str,
    port: u16,
) -> serde_json::Value {
    // 不带尾斜杠：WorkBuddy 会直接拼接 `/chat/completions`，带 `/` 会形成
    // `/v1//chat/completions`，Mangosteen 网关返回 405。
    let base_url = format!("http://127.0.0.1:{port}/v1");
    let norm = base_url.trim_matches('/').to_string();
    let mut arr = existing.unwrap_or_default();
    for model_id in model_ids {
        let (max_input_tokens, max_output_tokens) = workbuddy_token_budget(model_id);
        let entry = serde_json::json!({
            "id": model_id,
            "name": model_id,
            "vendor": "Custom",
            "url": base_url,
            "apiKey": key,
            "maxInputTokens": max_input_tokens,
            "maxOutputTokens": max_output_tokens,
            "supportsToolCall": true,
            "supportsImages": model_supports_images(model_id),
            "supportsReasoning": false,
            "useCustomProtocol": false,
        });
        // 合并键必须包含 `id`：同一网关 URL 下可同时挂载多个模型，
        // 否则第二次循环会命中第一条并覆盖，最终只剩最后一个模型。
        match arr.iter_mut().find(|e| {
            e["vendor"].as_str() == Some("Custom")
                && e["url"].as_str().map(|u| u.trim_matches('/')) == Some(norm.as_str())
                && e["id"].as_str() == Some(model_id.as_str())
        }) {
            Some(slot) => {
                // `supportsReasoning` / `supportsImages` 取决于上游模型与解析器，
                // CLI 无法探测，upsert 时保留用户/WorkBuddy 已确认的值，避免误降级为 false。
                let prev_reasoning = slot.get("supportsReasoning").cloned();
                let prev_images = slot.get("supportsImages").cloned();
                if let Some(obj) = entry.as_object() {
                    for (k, v) in obj {
                        slot[k] = v.clone();
                    }
                }
                if let Some(prev) = prev_reasoning {
                    slot["supportsReasoning"] = prev;
                }
                if let Some(prev) = prev_images {
                    slot["supportsImages"] = prev;
                }
            }
            None => arr.push(entry),
        }
    }
    serde_json::Value::Array(arr)
}

/// 读-合并-备份-写 Claude Code `settings.json`。
///
/// 与 WorkBuddy 版不同：目标是 **JSON 对象**，只改 `env` 块里的 4 个键，
/// 其余顶层键（`permissions` / `apiKeyHelper` 等）与其它 `env` 键原样保留。
/// 解析失败或顶层非对象时默认报错，`--force` 备份后重建。
fn write_claude_config(p: WriteClaudeParams<'_>) -> MnResult<WriteOutcome> {
    let WriteClaudeParams {
        path,
        model,
        key,
        port,
        force,
        dry_run,
    } = p;
    // 1. 读现有文件
    let existing: Option<serde_json::Value> = match std::fs::read_to_string(path) {
        Ok(text) => match serde_json::from_str::<serde_json::Value>(&text) {
            Ok(v @ serde_json::Value::Object(_)) => Some(v),
            Ok(_) => {
                if !force {
                    return Err(MnError::bad_request(format!(
                        "{} 顶层不是 JSON 对象，与 Claude Code settings.json 结构不符。\
                         请检查其内容，或加 --force 覆盖（会先备份）",
                        path.display()
                    )));
                }
                None
            }
            Err(e) => {
                if !force {
                    return Err(MnError::bad_request(format!(
                        "解析 {} 失败：{e}。该文件由 Claude Code 管理，请检查其内容，\
                         或加 --force 覆盖（会先备份）",
                        path.display()
                    )));
                }
                None
            }
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(MnError::io(format!("读取 {}", path.display()), &e)),
    };

    // 2. 备份
    let backup = if path.is_file() {
        Some(backup_file(path)?)
    } else {
        None
    };

    // 3. 合并 + 序列化
    let doc = build_claude_document(existing, model, key, port);
    let text = serde_json::to_string_pretty(&doc)
        .map_err(|e| MnError::bad_request(format!("序列化失败：{e}")))?;

    // 4. 原子写 0600（--print 跳过）
    if !dry_run {
        mangosteen_platform::fs::atomic_write_private(path, text.as_bytes())?;
    }

    Ok(WriteOutcome {
        text,
        backup,
        models: vec![model.to_string()],
    })
}

/// 构造/合并 Claude Code `settings.json`（JSON 对象，只改 `env` 块 4 个键）。
///
/// `ANTHROPIC_BASE_URL` 用裸 origin（不带 `/v1`）——Claude Code 会自行拼接
/// `/v1/messages`。
fn build_claude_document(
    existing: Option<serde_json::Value>,
    model: &str,
    key: &str,
    port: u16,
) -> serde_json::Value {
    let mut obj = existing
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();
    // 取出既有 env（非对象则丢弃重建），改完再放回
    let mut env = match obj.remove("env") {
        Some(serde_json::Value::Object(m)) => m,
        _ => serde_json::Map::new(),
    };
    env.insert(
        "ANTHROPIC_BASE_URL".to_string(),
        serde_json::json!(format!("http://127.0.0.1:{port}")),
    );
    env.insert("ANTHROPIC_AUTH_TOKEN".to_string(), serde_json::json!(key));
    env.insert("ANTHROPIC_MODEL".to_string(), serde_json::json!(model));
    env.insert(
        "ANTHROPIC_SMALL_FAST_MODEL".to_string(),
        serde_json::json!(model),
    );
    obj.insert("env".to_string(), serde_json::Value::Object(env));
    serde_json::Value::Object(obj)
}

/// 打印 connect 帮助。
fn print_connect_help() {
    println!("mangosteen connect <类型> <目标> [选项]");
    println!();
    println!("把本机已就绪的 Mangosteen 网关接入外部 AI 客户端（OpenAI 兼容协议）。");
    println!("仅连接「部署成功（ready）且运行中（active）」的模型，未运行的模型不会写入。");
    println!();
    println!("{}", output::bold("类型与目标"));
    println!("  {:<w$}  连接 AI 客户端", "agent <目标>", w = 14);
    println!(
        "  {:<w$}  WorkBuddy（写入其自定义模型配置）",
        "workbuddy",
        w = 14
    );
    println!(
        "  {:<w$}  Claude Code（写入 ~/.claude/settings.json 的 env 块）",
        "claude",
        w = 14
    );
    println!();
    println!("{}", output::bold("选项"));
    println!(
        "  {:<w$}  覆盖无法解析的既有 models.json（先备份）",
        "--force",
        w = 14
    );
    println!("  {:<w$}  只打印将写入的 JSON，不落盘", "--print", w = 14);
    println!(
        "  {:<w$}  只连接指定模型（必须是 Ready + Active）",
        "--model <id>",
        w = 14
    );
    println!();
    println!("{}", output::bold("全局选项"));
    println!("  {:<w$}  以 JSON 输出（便于脚本处理）", "--json", w = 14);
    println!("  {:<w$}  抑制 banner 与进度提示", "--quiet", w = 14);
    println!("  {:<w$}  显示帮助", "--help, -h", w = 14);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(items: &[&str]) -> Args {
        crate::cli::parse_args(&items.iter().map(|s| s.to_string()).collect::<Vec<_>>()).unwrap()
    }

    fn tmp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("mn-connect-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /* ---- 参数分发（均在探测/落盘前失败，不触网） ---- */

    #[test]
    fn unknown_connect_type_rejected() {
        let e = run(args(&["connect", "frobnicate"])).unwrap_err();
        assert!(e.to_string().contains("未知连接类型"), "got {e}");
    }

    #[test]
    fn unknown_agent_target_rejected() {
        let e = run(args(&["connect", "agent", "cursor"])).unwrap_err();
        assert!(e.to_string().contains("未知目标"), "got {e}");
    }

    #[test]
    fn missing_agent_target_rejected() {
        let e = run(args(&["connect", "agent"])).unwrap_err();
        assert!(e.to_string().contains("<目标>"), "got {e}");
    }

    /* ---- build_document：合并语义（真实结构：JSON 数组 + vendor/url 字段） ---- */

    #[test]
    fn build_document_new_shape() {
        let doc = build_document(None, &["m1".to_string()], "k", 11516);
        let arr = doc.as_array().expect("顶层应为数组");
        assert_eq!(arr.len(), 1);
        let entry = &arr[0];
        assert_eq!(entry["id"], "m1");
        assert_eq!(entry["name"], "m1");
        assert_eq!(entry["vendor"], "Custom");
        assert_eq!(entry["url"], "http://127.0.0.1:11516/v1");
        assert_eq!(entry["apiKey"], "k");
        assert_eq!(entry["supportsToolCall"], true);
        assert_eq!(entry["supportsImages"], false);
        assert_eq!(entry["supportsReasoning"], false);
        assert_eq!(entry["useCustomProtocol"], false);
    }

    #[test]
    fn build_document_upsert_preserves_unknown_fields() {
        // 模拟用户已手动配置过的条目（带尾斜杠与 WorkBuddy 自加字段）
        let existing = vec![serde_json::json!({
            "id": "new-model",
            "name": "old-name",
            "vendor": "Custom",
            "url": "http://127.0.0.1:11516/v1/",
            "apiKey": "old-key",
            "supportsToolCall": false,
            "reasoning": { "defaultEffort": "high" },
            "maxInputTokens": 8192
        })];
        let doc = build_document(Some(existing), &["new-model".to_string()], "new-key", 11516);
        let arr = doc.as_array().unwrap();
        assert_eq!(arr.len(), 1, "同 id + 同 url 应原地 upsert，不新增重复条目");
        assert_eq!(arr[0]["apiKey"], "new-key");
        assert_eq!(arr[0]["supportsToolCall"], true);
        assert_eq!(
            arr[0]["reasoning"]["defaultEffort"], "high",
            "条目内未知字段必须保留"
        );
        // 64K 上下文红线：token 预算由 connect 统一按模板上下文校准，不沿用旧的 8192
        assert_eq!(arr[0]["maxInputTokens"], 61440);
        assert_eq!(arr[0]["maxOutputTokens"], 4096);
    }

    #[test]
    fn build_document_upsert_preserves_reasoning_capability() {
        let existing = vec![serde_json::json!({
            "id": "qwen4-35b-a3b-fp8",
            "vendor": "Custom",
            "url": "http://127.0.0.1:11516/v1",
            "apiKey": "old-key",
            "supportsReasoning": true,
            "supportsImages": true,
            "supportsToolCall": true,
            "reasoning": { "defaultEffort": "high", "supportedEfforts": ["low", "high"] }
        })];
        let doc = build_document(
            Some(existing),
            &["qwen4-35b-a3b-fp8".to_string()],
            "new-key",
            11516,
        );
        let arr = doc.as_array().unwrap();
        assert_eq!(arr[0]["apiKey"], "new-key");
        assert_eq!(
            arr[0]["supportsReasoning"], true,
            "已确认的推理能力不应被 upsert 降级"
        );
        assert_eq!(
            arr[0]["supportsImages"], true,
            "已确认的视觉能力不应被 upsert 降级"
        );
        assert_eq!(arr[0]["reasoning"]["defaultEffort"], "high");
    }

    #[test]
    fn build_document_keeps_multiple_models_on_same_gateway() {
        let doc = build_document(
            None,
            &[
                "qwen2.5-0.5b".to_string(),
                "qwen3-0.6b-vllm-smoke".to_string(),
                "qwen4-35b-a3b-fp8".to_string(),
            ],
            "k",
            11516,
        );
        let arr = doc.as_array().unwrap();
        assert_eq!(arr.len(), 3, "同网关多模型必须各自成条，不能互相覆盖");
        assert_eq!(arr[0]["id"], "qwen2.5-0.5b");
        assert_eq!(arr[1]["id"], "qwen3-0.6b-vllm-smoke");
        assert_eq!(arr[2]["id"], "qwen4-35b-a3b-fp8");
        assert!(arr.iter().all(|e| e["url"] == "http://127.0.0.1:11516/v1"));
    }

    #[test]
    fn build_document_multimodal_model_defaults_images_true() {
        let doc = build_document(None, &["qwen4-35b-a3b-fp8".to_string()], "k", 11516);
        assert_eq!(doc[0]["supportsImages"], true, "Qwen4 已实测支持 image_url");
        let doc = build_document(None, &["qwen3.8-27b".to_string()], "k", 11516);
        assert_eq!(doc[0]["supportsImages"], false, "纯文本模型默认关闭视觉");
    }

    #[test]
    fn build_document_appends_other_vendor_entries() {
        // 其他厂商条目（非 Custom / 不同 url）不受影响，新条目追加
        let existing = vec![serde_json::json!({
            "id": "glm-5.3",
            "name": "glm-5.3",
            "vendor": "Custom",
            "url": "http://qiyovo.com:3000/v1",
            "apiKey": "sk-xxx",
            "supportsToolCall": true
        })];
        let doc = build_document(Some(existing), &["m".to_string()], "k", 11516);
        let arr = doc.as_array().unwrap();
        assert_eq!(arr.len(), 2, "不同 url 的条目应保留并追加新条目");
        assert_eq!(arr[0]["id"], "glm-5.3");
        assert_eq!(arr[1]["id"], "m");
    }

    /* ---- write_workbuddy_config：落盘行为 ---- */

    #[test]
    fn write_creates_file_then_backs_up_on_second_write() {
        let dir = tmp_dir("write");
        let path = dir.join("models.json");

        // 第一次：新建，无备份
        let out = write_workbuddy_config(WriteWorkbuddyParams {
            path: &path,
            model_ids: &["m1".to_string()],
            key: "k",
            port: 11516,
            force: false,
            dry_run: false,
        })
        .unwrap();
        assert!(out.backup.is_none());
        assert!(path.is_file());
        let first = std::fs::read_to_string(&path).unwrap();

        // 第二次：备份 + upsert
        let out = write_workbuddy_config(WriteWorkbuddyParams {
            path: &path,
            model_ids: &["m2".to_string()],
            key: "k2",
            port: 11516,
            force: false,
            dry_run: false,
        })
        .unwrap();
        let bak = out.backup.expect("第二次写入应产生备份");
        assert!(bak.is_file());
        assert_eq!(std::fs::read_to_string(&bak).unwrap(), first);
        let second = std::fs::read_to_string(&path).unwrap();
        assert!(second.contains("m2"));

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn dry_run_does_not_create_file() {
        let dir = tmp_dir("dry");
        let path = dir.join("models.json");

        let out = write_workbuddy_config(WriteWorkbuddyParams {
            path: &path,
            model_ids: &["m".to_string()],
            key: "k",
            port: 11516,
            force: false,
            dry_run: true,
        })
        .unwrap();
        assert!(!path.exists(), "--print 不应落盘");
        assert!(out.text.contains("\"vendor\""));

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn corrupt_existing_requires_force() {
        let dir = tmp_dir("corrupt");
        let path = dir.join("models.json");
        std::fs::write(&path, "not json {[}").unwrap();

        // 默认：报错并提示 --force
        let e = write_workbuddy_config(WriteWorkbuddyParams {
            path: &path,
            model_ids: &["m".to_string()],
            key: "k",
            port: 11516,
            force: false,
            dry_run: true,
        })
        .unwrap_err();
        assert!(e.to_string().contains("--force"), "got {e}");

        // --force：备份后重建
        let out = write_workbuddy_config(WriteWorkbuddyParams {
            path: &path,
            model_ids: &["m".to_string()],
            key: "k",
            port: 11516,
            force: true,
            dry_run: true,
        })
        .unwrap();
        assert!(out.backup.is_some(), "--force 重建也应先备份");
        assert!(out.text.contains("\"vendor\""));

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn non_array_existing_requires_force() {
        // 合法 JSON 但顶层是对象：与解析失败同等对待
        let dir = tmp_dir("nonarray");
        let path = dir.join("models.json");
        std::fs::write(&path, r#"{"models": []}"#).unwrap();

        let e = write_workbuddy_config(WriteWorkbuddyParams {
            path: &path,
            model_ids: &["m".to_string()],
            key: "k",
            port: 11516,
            force: false,
            dry_run: true,
        })
        .unwrap_err();
        assert!(e.to_string().contains("数组"), "got {e}");

        // --force：备份后重建为数组
        let out = write_workbuddy_config(WriteWorkbuddyParams {
            path: &path,
            model_ids: &["m".to_string()],
            key: "k",
            port: 11516,
            force: true,
            dry_run: true,
        })
        .unwrap();
        assert!(out.backup.is_some());
        let doc: serde_json::Value = serde_json::from_str(&out.text).unwrap();
        assert!(doc.is_array());

        std::fs::remove_dir_all(&dir).ok();
    }

    /* ---- connect agent claude ---- */

    #[test]
    fn claude_build_document_new() {
        let doc = build_claude_document(None, "qwen3.6-35b-a3b", "secret", 11516);
        let env = doc["env"].as_object().expect("env 应为对象");
        assert_eq!(env["ANTHROPIC_BASE_URL"], "http://127.0.0.1:11516");
        assert_eq!(env["ANTHROPIC_AUTH_TOKEN"], "secret");
        assert_eq!(env["ANTHROPIC_MODEL"], "qwen3.6-35b-a3b");
        assert_eq!(env["ANTHROPIC_SMALL_FAST_MODEL"], "qwen3.6-35b-a3b");
    }

    #[test]
    fn claude_build_document_preserves_other_keys() {
        let existing = serde_json::json!({
            "permissions": {"allow": ["Bash"]},
            "env": {"FOO": "bar", "ANTHROPIC_MODEL": "old"}
        });
        let doc = build_claude_document(Some(existing), "m", "k", 11516);
        assert_eq!(doc["permissions"]["allow"][0], "Bash", "其它顶层键必须保留");
        assert_eq!(doc["env"]["FOO"], "bar", "其它 env 键必须保留");
        assert_eq!(doc["env"]["ANTHROPIC_MODEL"], "m", "目标键应被覆盖");
    }

    #[test]
    fn claude_write_creates_then_backs_up() {
        let dir = tmp_dir("claude-write");
        let path = dir.join("settings.json");

        let out = write_claude_config(WriteClaudeParams {
            path: &path,
            model: "m1",
            key: "k",
            port: 11516,
            force: false,
            dry_run: false,
        })
        .unwrap();
        assert!(out.backup.is_none());
        assert!(path.is_file());
        let first = std::fs::read_to_string(&path).unwrap();

        let out = write_claude_config(WriteClaudeParams {
            path: &path,
            model: "m2",
            key: "k2",
            port: 11516,
            force: false,
            dry_run: false,
        })
        .unwrap();
        let bak = out.backup.expect("第二次写入应产生备份");
        assert_eq!(std::fs::read_to_string(&bak).unwrap(), first);
        assert!(std::fs::read_to_string(&path).unwrap().contains("m2"));

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn claude_dry_run_no_file() {
        let dir = tmp_dir("claude-dry");
        let path = dir.join("settings.json");
        let out = write_claude_config(WriteClaudeParams {
            path: &path,
            model: "m",
            key: "k",
            port: 11516,
            force: false,
            dry_run: true,
        })
        .unwrap();
        assert!(!path.exists(), "--print 不应落盘");
        assert!(out.text.contains("ANTHROPIC_BASE_URL"));

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn claude_corrupt_requires_force() {
        let dir = tmp_dir("claude-corrupt");
        let path = dir.join("settings.json");
        std::fs::write(&path, "not json {[}").unwrap();

        let e = write_claude_config(WriteClaudeParams {
            path: &path,
            model: "m",
            key: "k",
            port: 11516,
            force: false,
            dry_run: true,
        })
        .unwrap_err();
        assert!(e.to_string().contains("--force"), "got {e}");

        let out = write_claude_config(WriteClaudeParams {
            path: &path,
            model: "m",
            key: "k",
            port: 11516,
            force: true,
            dry_run: true,
        })
        .unwrap();
        assert!(out.backup.is_some());
        assert!(out.text.contains("ANTHROPIC_BASE_URL"));

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn claude_non_object_requires_force() {
        let dir = tmp_dir("claude-nonobj");
        let path = dir.join("settings.json");
        std::fs::write(&path, r#"["a"]"#).unwrap();

        let e = write_claude_config(WriteClaudeParams {
            path: &path,
            model: "m",
            key: "k",
            port: 11516,
            force: false,
            dry_run: true,
        })
        .unwrap_err();
        assert!(e.to_string().contains("对象"), "got {e}");

        std::fs::remove_dir_all(&dir).ok();
    }

    /* ---- 可连接模型筛选（Ready + Active）与选择（--model） ---- */

    /// 构造一条只关心筛选字段字段的活跃部署。
    fn dep(id: &str, model: &str, status: DeploymentStatus, run: RunStatus) -> ActiveDeployment {
        ActiveDeployment {
            id: id.to_string(),
            model: model.to_string(),
            origin: mangosteen_core::plan::ComputeOrigin::Cloud {
                provider: "compshare".to_string(),
                instance_id: id.to_string(),
            },
            status,
            ready: run == RunStatus::Active,
            run_status: run,
            port: Some(11435),
            remote_port: Some(8080),
            tls: false,
            api_key: None,
        }
    }

    #[test]
    fn filter_connectable_keeps_only_ready_active() {
        // 复刻用户现场：仅 qwen2.5-0.5b 是 Ready + Active，其余为 stopped/failed/未运行。
        let active = vec![
            dep(
                "dep-1a24663c2f0000-qwen2.5-0.5b",
                "qwen2.5-0.5b",
                DeploymentStatus::Ready,
                RunStatus::Active,
            ),
            dep(
                "dep-1a243b89b9b000",
                "qwen3.8-27b-uncensored",
                DeploymentStatus::Stopped,
                RunStatus::Unactive,
            ),
            dep(
                "dep-1a246631eba000",
                "qwen3.8-flash-next-125b",
                DeploymentStatus::Failed,
                RunStatus::Unactive,
            ),
            // Ready 但未运行（服务已停）→ 不可连接
            dep(
                "dep-ready-unactive",
                "qwen3.6-35b-a3b",
                DeploymentStatus::Ready,
                RunStatus::Unactive,
            ),
            // 运行中但尚未就绪（provisioning）→ 不可连接
            dep(
                "dep-provisioning",
                "qwen-provisioning",
                DeploymentStatus::Provisioning,
                RunStatus::Active,
            ),
        ];
        let connectable = filter_connectable(active);
        let got: Vec<&str> = connectable.iter().map(|a| a.model.as_str()).collect();
        assert_eq!(
            got,
            vec!["qwen2.5-0.5b"],
            "只有 Ready + Active 的部署才可连接"
        );
    }

    #[test]
    fn select_models_returns_all_when_no_filter() {
        let connectable = vec![
            dep("d1", "m1", DeploymentStatus::Ready, RunStatus::Active),
            dep("d2", "m2", DeploymentStatus::Ready, RunStatus::Active),
        ];
        let ids = select_models(&connectable, None).unwrap();
        assert_eq!(ids, vec!["m1".to_string(), "m2".to_string()]);
    }

    #[test]
    fn select_models_exact_and_loose_match() {
        let connectable = vec![dep(
            "d1",
            "qwen2.5-0.5b:q4_k_m",
            DeploymentStatus::Ready,
            RunStatus::Active,
        )];
        // 精确匹配
        assert_eq!(
            select_models(&connectable, Some("qwen2.5-0.5b:q4_k_m")).unwrap(),
            vec!["qwen2.5-0.5b:q4_k_m".to_string()]
        );
        // 去量化后缀宽松匹配
        assert_eq!(
            select_models(&connectable, Some("qwen2.5-0.5b")).unwrap(),
            vec!["qwen2.5-0.5b:q4_k_m".to_string()]
        );
    }

    #[test]
    fn select_models_unknown_errors_and_lists_running() {
        let connectable = vec![dep("d1", "m1", DeploymentStatus::Ready, RunStatus::Active)];
        let e = select_models(&connectable, Some("nope")).unwrap_err();
        assert!(e.to_string().contains("nope"), "got {e}");
        assert!(e.to_string().contains("m1"), "应列出当前可连接模型：{e}");
    }
}
