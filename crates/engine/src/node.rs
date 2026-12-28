//! 远端节点上的**引擎生命周期**（引擎下载 / 模型下载 / 引擎启停 / 探活）。
//!
//! 归属：**资产与执行层 · engine**（2026-12-07 provider/engine 职责归位，
//! 自 `provider::orchestrator` 迁入——推理引擎的下载、配置、启动、停止、
//! 探活、诊断是引擎执行职责；provider 只负责云实例供给与 SSH 引导及
//! **节点环境准备**（探活 / 依赖安装 / 建目录，见
//! `provider::orchestrator::prepare_node_environment`），编排层把两者
//! 串联成完整部署流程）。
//!
//! ## 与 [`crate::plugin::EnginePlugin`] 的关系
//!
//! 本模块是插件之上的**节点级**入口：把 `SshTarget`（远端节点）+
//! `CloudPlan`（部署计划）翻译成一次插件调用（下载引擎/下载模型/拉起/
//! 停止/探活），并负责失败诊断增强（启动失败时抓取远端日志提取根因）。
//!
//! ## 调用方
//!
//! `mangosteen-orchestration`：先让 provider 建好节点（`service_target`
//! 解析出 SSH 通道）并完成节点环境准备，再调用本模块执行引擎生命周期。

use mangosteen_core::plan::EngineLaunchConfig;
use mangosteen_platform::{MnError, MnResult};

/// 引擎安装阶段：下载/安装推理引擎二进制并确认可执行。
///
/// **只做引擎的事**（2026-12-07 职责归位）：节点环境准备（SSH 探活、
/// 下载依赖安装、模型目录创建）已剥离到
/// `provider::orchestrator::prepare_node_environment`，由编排层先行调用；
/// 本函数不再做任何节点配置动作。
///
/// **引擎无关**（2026-11-21 插件化）：准备动作按 `engine` 分发给
/// `mangosteen-engine` 的引擎插件（llama.cpp / Strata / …）。
/// 新增引擎无需改本函数。
/// 引擎安装参数（军规十一：函数入参 ≤5）。
///
/// 供 `install_engine` / `ensure_engine_binary` 共用；字段与旧签名一一对应。
#[derive(Debug, Clone, Copy)]
pub struct EngineInstallParams<'a> {
    pub target: &'a mangosteen_platform::remote::SshTarget,
    pub workdir: &'a str,
    pub engine: Option<mangosteen_core::config::InferenceEngine>,
    pub engine_url: Option<&'a str>,
    pub github_proxy: &'a str,
    pub sha256: Option<&'a str>,
    pub gpu_model: Option<&'a str>,
    pub venv_snapshot_url: Option<&'a str>,
    pub extra_args: Option<&'a [String]>,
}

pub fn install_engine(p: EngineInstallParams<'_>) -> MnResult<()> {
    let EngineInstallParams {
        target,
        workdir,
        engine,
        engine_url,
        github_proxy,
        sha256,
        gpu_model,
        venv_snapshot_url,
        extra_args,
    } = p;
    let engine = engine.unwrap_or(mangosteen_core::config::InferenceEngine::LlamaCpp);
    // 引擎准备：统一走 EnginePlugin 多态方法（2026-11-23 用户裁决：
    // 「整个完整部署大模型过程涉及后端推理引擎差异的需要做抽象」）。
    // download_engine 各引擎自行实现：llama.cpp 发行包下载（插件内部走
    // 代理池 + SHA256 强校验 + GPU 感知），Strata 官方安装脚本，Ollama 返回 None。
    // 未配置 URL 的引擎由插件内逻辑要求节点/镜像预装。
    let plugin = crate::builtin_plugin(engine);
    let engine_path = match plugin {
        Some(p) => p.download_engine(crate::plugin::EngineDownloadParams {
            target,
            workdir,
            url: engine_url,
            github_proxy,
            sha256: sha256.unwrap_or(""),
            gpu_model,
            venv_snapshot_url,
            extra_args,
        })?,
        None => {
            // 未插件化的引擎（vLLM/SGLang 等）：保守返回错误，
            // 由调用方决定是否回退
            return Err(MnError::Network {
                stage: "准备推理引擎".to_string(),
                reason: format!("引擎 {:?} 未注册插件，无法下载引擎二进制", engine),
            });
        }
    };
    // 确认引擎可执行（找不到时给出明确结论，由启动阶段再校验版本兼容性）
    if let Some(path) = &engine_path {
        mangosteen_platform::remote::ssh_exec(target, &format!("test -x '{path}'"), 30)?;
    }
    eprintln!(
        "[node-config] {} 引擎已就绪（{}），进入模型下载",
        engine.display_name(),
        engine_path.as_deref().unwrap_or("PATH/镜像自带")
    );
    Ok(())
}

fn port_from_launch_args(args: &[String]) -> u16 {
    args.iter()
        .position(|a| a == "--port")
        .and_then(|i| args.get(i + 1))
        .and_then(|p| p.parse().ok())
        .unwrap_or(8080)
}

/// 从远端诊断文本里提取「第一条真正的错误行」作为根因。
///
/// llama-server 启动失败时 stderr 会同时有 WARNING/DEPRECATED 参数回显和
/// 真正的错误（cudaMalloc OOM / invalid argument / failed to load model）。
/// 全量塞进错误信息会把同一段日志在 UI 上滚 4 遍；这里只保留命中错误
/// 关键词的首行，其余交给完整诊断文本（由调用方按需展开）。
fn extract_engine_root_cause(diag: &str) -> Option<String> {
    const KEYWORDS: &[&str] = &[
        "out of memory",
        "cudaMalloc",
        "cudaError",
        "insufficient",
        "invalid argument",
        "failed to load",
        "error loading",
        "not found",
        "no such file",
        "cannot allocate",
        "abort",
    ];
    for line in diag.lines() {
        let l = line.trim();
        if l.is_empty() || l.starts_with('#') {
            continue;
        }
        let lower = l.to_ascii_lowercase();
        if KEYWORDS.iter().any(|k| lower.contains(k)) {
            // 截断超长行（CUDA 错误行可能带完整栈回溯）
            return Some(if l.len() > 300 {
                format!("{}…", &l[..300])
            } else {
                l.to_string()
            });
        }
    }
    None
}

/// 启动阶段的远端引擎拉起（**引擎无关**，2026-11-21 插件化）。
///
/// 按 `plan.engine`（CloudPlan.engine: LocalPlan.engine）取引擎插件，
/// 插件负责拉起与密钥注入：
/// * llama.cpp —— `{workdir}/bin/llama-server` + `--api-key-file`（文件）；
/// * Strata —— `strata launch --family … --model … --no-tui` + `API_KEY` 环境变量。
///
/// ## 为什么不重试（2026-12-02 用户裁决）
///
/// 引擎启动失败几乎都是**确定性**错误：CUDA OOM、参数非法、模型文件
/// 缺失/损坏、动态库缺失。参数和环境在重试间完全不变，第二次结果
/// 必然与第一次相同——只会把同一段错误日志打印 N 遍，白烧 60 秒。
/// 唯一可能自愈的是 SSH/网络瞬时抖动，但那种失败发生在 ssh_exec
/// 层（连接层），本函数根本走不到插件 start。
///
/// 因此：**启动一次，失败即返回**，并把远端诊断里的根因提取进
/// 错误信息（state.json / UI 直接可读），不再留「重试 N 次」噪音。
pub fn start_node_engine(
    target: &mangosteen_platform::remote::SshTarget,
    workdir: &str,
    launch: &EngineLaunchConfig,
    engine: mangosteen_core::config::InferenceEngine,
) -> MnResult<()> {
    let workdir = workdir.trim_end_matches('/').to_string();
    let plugin = crate::builtin_plugin(engine).ok_or_else(|| MnError::Network {
        stage: "启动云端推理服务".to_string(),
        reason: format!("引擎 {:?} 未注册插件，无法启动远端进程", engine),
    })?;
    match plugin.start(target, &workdir, launch) {
        Ok(()) => Ok(()),
        Err(e) => {
            // 启动失败后抓一次远端诊断（pid/监听端口/日志尾部），
            // 从中提取根因行；诊断本身失败不阻塞错误返回。
            let port = port_from_launch_args(&launch.args);
            let diag = plugin
                .start_diagnostics(target, &workdir, port)
                .unwrap_or_else(|de| format!("远端诊断获取失败：{de}"));
            let root_cause = extract_engine_root_cause(&diag);
            let reason = match root_cause {
                Some(line) => format!("{e}\n根因：{line}\n远端诊断：\n{diag}"),
                None => format!("{e}\n远端诊断：\n{diag}"),
            };
            Err(MnError::Network {
                stage: "启动云端推理服务".to_string(),
                reason,
            })
        }
    }
}

/// 停止远端引擎进程（按引擎插件分发；保留节点）。
pub fn stop_engine_process(
    target: &mangosteen_platform::remote::SshTarget,
    workdir: &str,
    engine: mangosteen_core::config::InferenceEngine,
) -> MnResult<()> {
    match crate::builtin_plugin(engine) {
        Some(p) => p.stop(target, workdir),
        None => crate::llama_cpp::stop_llama_server(target, workdir),
    }
}

/// 指定端口的引擎是否在运行（按引擎插件分发）。
pub fn engine_running_on_port(
    target: &mangosteen_platform::remote::SshTarget,
    workdir: &str,
    engine: mangosteen_core::config::InferenceEngine,
    port: u16,
) -> MnResult<bool> {
    match crate::builtin_plugin(engine) {
        Some(p) => p.is_running(target, workdir, port),
        None => Err(MnError::Network {
            stage: "检查引擎运行状态".to_string(),
            reason: format!("引擎 {:?} 未注册插件，无法检查运行状态", engine),
        }),
    }
}

/// 幂等预装引擎二进制（bootstrap 链的 4d-4 引擎包下载）。
///
/// 插件内部检测 `{workdir}/bin/llama-server` 已安装会自动短路（幂等，
/// 已装则秒回）；失败由调用方降级（node-config 会重试 deploy 下载）。
/// 下载产物属主 deploy（deploy 身份下载本就属主 deploy；chown 只为
/// 兜底清理 workdir 内历史 root 残留——属主变更必须 root，经
/// ssh_exec_with_sudo（su 提权）执行）。
///
/// 2026-12-07 provider/engine 职责归位：自 provider 引导链迁入，
/// provider 经编排层注入的钩子调用（provider 不依赖 engine crate）。
pub fn ensure_engine_binary(p: EngineInstallParams<'_>) -> MnResult<()> {
    let EngineInstallParams {
        target,
        workdir,
        engine,
        engine_url,
        github_proxy,
        sha256,
        gpu_model,
        venv_snapshot_url,
        extra_args,
    } = p;
    let engine = engine.unwrap_or(mangosteen_core::config::InferenceEngine::LlamaCpp);
    let plugin = crate::builtin_plugin(engine);
    match plugin
        .map(|p| {
            p.download_engine(crate::plugin::EngineDownloadParams {
                target,
                workdir,
                url: engine_url,
                github_proxy,
                sha256: sha256.unwrap_or(""),
                gpu_model,
                venv_snapshot_url,
                extra_args,
            })
        })
        .unwrap_or_else(|| Ok(None))
    {
        Ok(Some(path)) => {
            // 安装产物归 deploy（node-config/引擎以 deploy 身份执行）。
            // deploy 身份下载的产物本就属主 deploy；此处 chown 只为
            // 兜底清理 workdir 内历史 root 残留——属主变更必须 root，
            // 经 ssh_exec_with_sudo（su 提权）执行，不用 root SSH。
            let chown_cmd = format!("chown -R deploy:deploy {workdir} 2>/dev/null || true");
            let _ = mangosteen_platform::remote::ssh_exec_with_sudo(target, &chown_cmd, 15);
            eprintln!("[cloud] ✓ 实例引擎包已就绪（deploy 身份下载）：{path}");
        }
        Ok(None) => {
            // 插件返回 None（未安装，镜像预装或 PATH 中已有）
            eprintln!("[cloud] ⚠ 实例引擎未安装（镜像预装或 PATH 中已有），跳过下载");
        }
        Err(e) => {
            // 失败路径同样兜底 chown：即使本次是 deploy 下载，workdir
            // 内仍可能有历史 root 残留（旧引导链产物），归 deploy 后
            // node-config 重试才能 rm 坏文件重下（2026-11-19 实测根因）。
            let chown_cmd = format!("chown -R deploy:deploy {workdir} 2>/dev/null || true");
            let _ = mangosteen_platform::remote::ssh_exec_with_sudo(target, &chown_cmd, 15);
            eprintln!(
                "[cloud] ⚠ 实例引擎包 deploy 下载失败（{e}），node-config 将以 deploy 身份重试"
            );
        }
    }
    Ok(())
}

// ============================================================
// 编排接缝用的纯函数（2026-12-07 自 provider::CloudOrchestrator 方法
// 抽取引擎执行部分：实例状态快速通道与 SSH target 解析由编排层负责，
// 这里只对给定 target 执行引擎操作）。

/// 停止指定部署端口的远端推理进程（按引擎插件多态分发）。
///
/// 2026-12-07 自 `CloudOrchestrator::stop_service_on_port_with_engine`
/// 迁入：`engine=None` 时按 llama.cpp 兼容路径处理（向后兼容）。
pub fn stop_on_port(
    target: &mangosteen_platform::remote::SshTarget,
    workdir: &str,
    engine: Option<mangosteen_core::config::InferenceEngine>,
    engine_port: u16,
) -> MnResult<()> {
    let engine = engine.unwrap_or(mangosteen_core::config::InferenceEngine::LlamaCpp);
    match crate::builtin_plugin(engine) {
        Some(p) => p.stop_on_port(target, workdir, engine_port),
        None => Ok(()), // 未注册引擎：保守判断，不停止
    }
}

/// 指定端口的推理服务是否在运行（按引擎插件多态分发）。
///
/// 2026-12-07 自 `CloudOrchestrator::is_service_running_with_engine` 迁入。
pub fn is_running(
    target: &mangosteen_platform::remote::SshTarget,
    workdir: &str,
    engine: Option<mangosteen_core::config::InferenceEngine>,
    engine_port: u16,
) -> MnResult<bool> {
    let engine = engine.unwrap_or(mangosteen_core::config::InferenceEngine::LlamaCpp);
    match crate::builtin_plugin(engine) {
        Some(p) => p.is_running(target, workdir, engine_port),
        None => Err(MnError::Network {
            stage: "检查引擎运行状态".to_string(),
            reason: format!("引擎 {engine:?} 未注册插件，无法检查运行状态"),
        }),
    }
}

/// 检查远端**引擎端口集合**的占用情况，返回**被占用**的端口列表
/// （空 = 全部空闲，可关机）。
///
/// ## 端口占用制（用户策略）
///
/// stop 一个部署后，实例能否关机只看引擎端口是否还有进程占用：
/// 全部空闲 → 关实例；任一被占 → 实例保留（可能还有其他模型在推理）。
///
/// 实现：一条 SSH 命令同时探测所有端口（ss 优先，netstat 兜底；
/// 都没有时退化为「进程活着就算占用」）。
///
/// 2026-12-07 自 `CloudOrchestrator::engine_ports_busy` 迁入
/// （实例状态快速通道由编排层负责）。
pub fn ports_busy(
    target: &mangosteen_platform::remote::SshTarget,
    ports: &[u16],
) -> MnResult<Vec<u16>> {
    if ports.is_empty() {
        return Ok(Vec::new());
    }
    let port_list = ports
        .iter()
        .map(|p| p.to_string())
        .collect::<Vec<_>>()
        .join(" ");
    let script = format!(
        "busy=''; \
         for p in {port_list}; do \
           hex=$(printf '%04X' \"$p\"); \
           if (command -v ss >/dev/null 2>&1 && ss -lnt 2>/dev/null | grep -q ':%p '); then busy=\"$busy %p\"; \
           elif (command -v netstat >/dev/null 2>&1 && netstat -lnt 2>/dev/null | grep -q ':%p '); then busy=\"$busy %p\"; \
           elif grep -qi \":${{hex}} .* 0A \" /proc/net/tcp /proc/net/tcp6 2>/dev/null; then busy=\"$busy %p\"; \
           elif (echo >/dev/tcp/127.0.0.1/$p) 2>/dev/null; then busy=\"$busy %p\"; \
           fi; \
         done; echo \"BUSY:$busy\""
    );
    let out = mangosteen_platform::remote::ssh_exec(target, &script, 60)?;
    let busy = out
        .lines()
        .find_map(|l| l.trim().strip_prefix("BUSY:"))
        .map(|rest| {
            rest.split_whitespace()
                .filter_map(|p| p.parse::<u16>().ok())
                .collect::<Vec<u16>>()
        })
        .unwrap_or_default();
    Ok(busy)
}

/// **启动服务**：在已有节点上重新拉起 `llama-server`。
///
/// 权重与二进制都已在远端（供给时传过/装过），所以这里只需一条启动命令。
/// 启动后等 `/health` 由调用方负责——本函数只保证进程活着。
///
/// 2026-12-07 自 `CloudOrchestrator::start_service` 迁入。
pub fn start_service(
    target: &mangosteen_platform::remote::SshTarget,
    workdir: &str,
    launch: &EngineLaunchConfig,
) -> MnResult<()> {
    let workdir = workdir.trim_end_matches('/').to_string();
    let bin = format!("{workdir}/bin/llama-server");
    // 二进制丢了（用户清理过系统盘 / 换了实例）就不能假装能启动，
    // 直接说清楚要重新部署，而不是抛一个看不懂的 no such file。
    let probe = mangosteen_platform::remote::ssh_exec(
        target,
        &format!("if [ -x {bin} ]; then echo ok; else echo missing; fi"),
        60,
    )?;
    if !probe.contains("ok") {
        return Err(MnError::Network {
            stage: "启动云端推理服务".to_string(),
            reason: format!("远端找不到 {bin}（可能实例被重置或系统盘被清理）。请重新部署一次。"),
        });
    }
    crate::llama_cpp::start_llama_server(target, &bin, &launch.args, &workdir)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 端口从 `--port <n>` 后取值；缺失或非法回落 8080（llama.cpp 默认）。
    #[test]
    fn port_from_launch_args_reads_port_flag() {
        let args = vec![
            "--model".to_string(),
            "/x.gguf".to_string(),
            "--port".to_string(),
            "8083".to_string(),
            "--host".to_string(),
            "127.0.0.1".to_string(),
        ];
        assert_eq!(port_from_launch_args(&args), 8083);
    }

    #[test]
    fn port_from_launch_args_defaults_to_8080() {
        // 无 --port：Strata 等引擎可能不传端口，按 llama.cpp 惯例回落
        let args = vec!["--model".to_string(), "/x.gguf".to_string()];
        assert_eq!(port_from_launch_args(&args), 8080);
        // --port 后是非法值也回落
        let bad = vec!["--port".to_string(), "not-a-number".to_string()];
        assert_eq!(port_from_launch_args(&bad), 8080);
        // --port 是最后一个参数（无值）也回落
        let missing = vec!["--port".to_string()];
        assert_eq!(port_from_launch_args(&missing), 8080);
    }

    /// CUDA OOM 是最常见启动失败：必须命中 `out of memory`/`cudaMalloc` 关键词。
    /// CUDA OOM 是最常见启动失败：必须命中 `out of memory`/`cudaMalloc` 关键词。
    #[test]
    fn extract_root_cause_finds_cuda_oom() {
        let diag = "\
[pid]\n12345\n[listen]\nmissing\n[processes]\nmissing\n[log]\n\
0.02.758.325 E ggml_backend_cuda_buffer_type_alloc_buffer: allocating 15088.32 MiB on device 0: cudaMalloc failed: out of memory\n\
0.02.758.349 E ggml_backend_buft_alloc_buffer_n_default: failed to allocate CUDA0 buffer of size 15821250560\n\
0.04.266.636 E cmn  common_init_: failed to load model\n";
        let cause = extract_engine_root_cause(diag).expect("必须提取到根因");
        assert!(
            cause.contains("out of memory") || cause.contains("cudaMalloc"),
            "根因应命中 OOM 关键词：{cause}"
        );
    }

    /// 参数非法（如 `--spec-type` 拼错）也要能定位到 `invalid argument` 行。
    #[test]
    fn extract_root_cause_finds_invalid_argument() {
        let diag = "main: error: invalid argument: --spec-draft-n-max\nusage: ...";
        let cause = extract_engine_root_cause(diag).expect("必须提取到根因");
        assert!(cause.contains("invalid argument"), "{cause}");
    }

    /// 全是 WARNING/DEPRECATED 噪音时返回 None（调用方退回完整诊断）。
    #[test]
    fn extract_root_cause_returns_none_for_noise_only() {
        let diag =
            "DEPRECATED: --foo is deprecated\nWARNING: something benign\ninfo: loading model...";
        assert_eq!(extract_engine_root_cause(diag), None);
    }

    /// 空诊断 / 只有标题行时返回 None。
    #[test]
    fn extract_root_cause_handles_empty() {
        assert_eq!(extract_engine_root_cause(""), None);
        assert_eq!(extract_engine_root_cause("[pid]\nmissing\n"), None);
    }

    /// 超长错误行（CUDA 栈回溯）要截断到 300 字符，避免错误信息爆炸。
    #[test]
    fn extract_root_cause_truncates_long_lines() {
        let long_msg = "out of memory ".to_string() + &"x".repeat(500);
        let diag = format!("E something: {long_msg}\n");
        let cause = extract_engine_root_cause(&diag).expect("必须提取到根因");
        assert!(cause.ends_with('…'), "超长行应以省略号结尾：{cause}");
        assert!(cause.len() <= 305, "截断后长度应受控：{}", cause.len());
    }

    /// 多个错误关键词行时取**第一条**（最接近崩溃点的根因）。
    #[test]
    fn extract_root_cause_picks_first_match() {
        let diag = "\
E ggml_backend_cuda_buffer_type_alloc_buffer: cudaMalloc failed: out of memory\n\
E llama_model_load: failed to load model\n\
E srv  server_run_i: exiting due to model loading error\n";
        let cause = extract_engine_root_cause(diag).unwrap();
        assert!(
            cause.contains("cudaMalloc") || cause.contains("out of memory"),
            "应取第一条错误行：{cause}"
        );
        assert!(!cause.contains("server_run_i"), "不应跳到最后一行：{cause}");
    }
}
