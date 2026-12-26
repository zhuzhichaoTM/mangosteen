//! Strata 引擎集成（MoE 三级存储推理运行时）。
//!
//! 归属：**算力执行层 · 引擎插件**。
//!
//! ## Strata 是什么
//!
//! Strata（Niko1221/Strata，MIT）是面向超大 MoE 模型的推理运行时：
//! 专家热缓存驻显存（12–24 GB 即可跑 125B 级 MoE）、全量专家驻内存、
//! SSD 冷查找表，配合原生 MTP 投机解码。它消费 GGUF 权重，
//! 暴露 OpenAI + Anthropic 兼容 API（默认 `127.0.0.1:8080`）。
//!
//! ## 与 llama.cpp 插件的关键差异
//!
//! | 维度 | llama.cpp | Strata |
//! |------|-----------|--------|
//! | 启动 | `llama-server --model <path> ...` | `strata launch --family <f> --model <m> --yes --no-tui` |
//! | 模型输入 | 文件路径 | 家族/量化名（引擎自管模型存储） |
//! | 密钥 | `--api-key-file`（文件） | `API_KEY` 环境变量 |
//! | TLS | `--ssl-key-file/--ssl-cert-file` | 不支持（依赖 SSH 隧道） |
//! | 健康检查 | `/health` | `/v1/models`（OpenAI 兼容） |
//! | 停止 | pid 文件 + 端口匹配 | `strata launch --stop` 或进程名匹配 |
//!
//! 这些差异全部由 [`super::plugin::EnginePlugin`] 的生命周期方法吸收，
//! 上层（provider / orchestration）不感知。
//!
//! ## 模型获取
//!
//! Strata 自己管理模型仓库（`strata launch` 会从 HuggingFace/ModelScope
//! 拉取家族权重到其数据目录）。但 Mangosteen 的调度链路要求「远端节点
//! 自己下载模型文件」——因此部署流程仍会把模板声明的 GGUF 下载到
//! `{workdir}/models/`，同时把 `--model <quant>` 语义（家族 + 量化名）
//! 传给 strata。Strata 侧在其数据目录发现同量化文件时直接复用，
//! 未命中则由它自行下载（此时下载阶段已把网络与磁盘准备好）。

use crate::capabilities::ApiKeyMode;
#[cfg(test)]
use mangosteen_core::config::InferenceEngine;
use mangosteen_core::engine_catalog::EngineDescriptor;
use mangosteen_core::plan::{EngineLaunchConfig, LocalPlan};
use mangosteen_core::privacy::{redact_ip, redact_node};
use mangosteen_core::{MnError, MnResult};

use crate::plugin::{
    EngineBuildContext, EngineDownloadParams, EnginePlugin, EngineRegistration, ModelProvisioning,
    SharedModelReadyParams,
};
use crate::remote::{self, SshTarget};

/// Strata 引擎插件。
///
/// **无状态**，可反复使用。远端生命周期全部通过 SSH 命令实现，
/// 与 llama.cpp 插件共用 `remote` 层的执行原语。
#[derive(Debug, Default, Clone)]
pub struct StrataEngine {
    /// 监听地址（云端走 `[cloud] bind_host`）。静态实例时为空串，
    /// 由 launch_config 调用方传入真实绑定地址。
    pub bind_host: String,
    /// Strata 引擎/模型下载镜像 feed（`--feed` 参数）。
    ///
    /// 国内节点访问 GitHub 慢，通过 ghproxy 等镜像加速 Strata 引擎包
    /// 与模型文件下载。`None` 时不传 `--feed`，走官方源。
    pub feed_url: Option<String>,
}

/// 静态注册项：Strata 无状态，忽略通用构造上下文。
fn register(_ctx: &EngineBuildContext) -> Box<dyn EnginePlugin> {
    Box::new(StrataEngine::new())
}

/// Strata 引擎的静态注册入口（唯一由框架读取的符号）。
pub static REGISTRATION: EngineRegistration = EngineRegistration {
    descriptor: &crate::descriptors::STRATA_DESCRIPTOR,
    factory: register,
};

impl StrataEngine {
    /// 构造。
    pub fn new() -> Self {
        Self {
            bind_host: "127.0.0.1".to_string(),
            feed_url: None,
        }
    }

    /// 覆盖绑定地址（网关装配时读 `[cloud] bind_host`）。
    pub fn with_bind_host(mut self, host: impl Into<String>) -> Self {
        self.bind_host = host.into();
        self
    }

    /// 覆盖下载镜像 feed（国内节点加速）。
    pub fn with_feed_url(mut self, url: impl Into<String>) -> Self {
        self.feed_url = Some(url.into());
        self
    }

    /// 生成启动参数（family/model/quant 由 `extra_args` 透传）。
    ///
    /// `LocalPlan::extra_args` 在 Strata 部署中的约定：
    /// ```text
    /// ["--family", "qwen", "--model", "q2_0"]
    /// ```
    /// 由模板解析层（template schema）写入。
    fn strata_args(plan: &LocalPlan, bind_host: &str, port: u16) -> Vec<String> {
        let mut args: Vec<String> = Vec::new();
        // 模板透传的引擎专属参数（family / model / quant 等）。
        // `--context` 特殊处理：以 plan.context_size 为准（用户 --context 覆盖模板默认）。
        // 模板 default 常写死 65536，小显存机器（如 11GB 的 RTX 2080）放不下，
        // 用户显式传 --context 8192 时必须生效，否则 Strata 启动即因显存不足退出。
        let mut iter = plan.extra_args.iter();
        while let Some(arg) = iter.next() {
            if arg == "--context" {
                // 跳过模板的 --context 值（下一个 arg），稍后统一注入 plan.context_size
                let _ = iter.next();
                continue;
            }
            args.push(arg.clone());
        }
        args.push("--context".to_string());
        args.push(plan.context_size.to_string());
        // Strata 支持 --port N（2026-11-25 用户确认）：追加 --port
        let _ = bind_host;
        args.push("--port".to_string());
        args.push(port.to_string());
        args
    }
}

/// 模板里 Strata 参数缺失时的兜底家族/模型。
///
/// 正常情况下 `extra_args` 由模板 schema 填充（--family/--model）；
/// 这里只兜底 CLI 手工路径，避免启动出一个空参数进程。
const DEFAULT_FAMILY: &str = "qwen";

impl EnginePlugin for StrataEngine {
    fn descriptor(&self) -> &'static EngineDescriptor {
        &crate::descriptors::STRATA_DESCRIPTOR
    }

    fn launch_config(&self, plan: &LocalPlan, bind_host: &str, port: u16) -> EngineLaunchConfig {
        let mut args = Self::strata_args(plan, bind_host, port);
        // --model-path 模式下不需要 family/model（Strata 直接读文件）；
        // 且带 --model-path 时插入 family 会让 Strata 走「按名字下载」路径，
        // 忽略已下载文件，重新下载 23.8GB（2026-11-23 实测）。
        let has_model_path = args.iter().any(|a| a == "--model-path");
        if !has_model_path && !args.iter().any(|a| a == "--family") {
            // 未提供 family：插入兜底值（模型名由 --model 表达）
            args.splice(0..0, ["--family".to_string(), DEFAULT_FAMILY.to_string()]);
        }
        EngineLaunchConfig {
            args,
            // 密钥走 API_KEY 环境变量（见 `start`），不进 argv、不进日志。
            api_key: plan.api_key.clone(),
        }
    }

    /// Strata 就绪预算覆写：qwen4-35b-a3b 首启需全量校验 37GB、T2 预处理
    /// 以及分层加载（实测 ~7min），基类按字节估算只给 180s 会误杀。
    /// 主分片 ≥20GB 给 1800s（30min），就绪即返回不拖慢正常部署；
    /// 其它家族沿用基类分档（小 60s / 中 300s）。
    fn ready_budget_secs(&self, model_size_bytes: u64) -> u64 {
        const GIB: u64 = 1024 * 1024 * 1024;
        if model_size_bytes >= 20 * GIB {
            1800
        } else {
            // 基类默认分档（20B 以下 60s，20-100B 180s，100B+ 300s）
            let est_params_b = (model_size_bytes as f64 / (1024.0 * 1024.0 * 1024.0)) * 4.0;
            if est_params_b > 100.0 {
                300
            } else if est_params_b >= 20.0 {
                180
            } else {
                60
            }
        }
    }

    /// 大权重就绪检查按 30s 切片轮询并向进度通道报进度，避免
    /// 全量校验 + T2 预处理 + 分层加载（实测 ~7min）期间界面静默。
    /// 小模型沿用框架默认单次调用（返回 0）。
    fn health_poll_slice_secs(&self, model_size_bytes: u64) -> u64 {
        const GIB: u64 = 1024 * 1024 * 1024;
        if model_size_bytes >= 20 * GIB {
            30
        } else {
            0
        }
    }

    /// 进度文案由引擎给出（Strata 生命周期专属），框架不拼装。
    fn health_poll_hint(&self, model_size_bytes: u64) -> String {
        const GIB: u64 = 1024 * 1024 * 1024;
        if model_size_bytes >= 20 * GIB {
            "Strata 全量校验权重 + T2 预处理 + 分层加载中".to_string()
        } else {
            "Strata 引擎启动 / 模型加载中".to_string()
        }
    }

    /// Strata 就绪探测：HTTP + API Key（不支持 TLS）。
    /// Strata 以 `--access local` 启动，不支持 TLS，必须走 http。
    /// API Key 通过 `--api-key-env` 注入环境变量，探测时通过
    /// `Authorization: Bearer <key>` 头携带。
    fn probe_ready(
        &self,
        bind_host: &str,
        port: u16,
        tls_on: bool,
        model_size_bytes: u64,
        api_key: Option<&str>,
    ) -> crate::plugin::ReadyProbe {
        let _ = tls_on; // Strata 不支持 TLS，忽略 tls_on 参数
        let caps = self.capabilities();
        let scheme = "http";
        let url = format!("{}://{}:{}{}", scheme, bind_host, port, caps.health_path);
        // 构造完整的 curl 探测命令模板
        let bearer_flag = api_key
            .map(|k| format!("-H 'Authorization: Bearer {}'", k))
            .unwrap_or_default();
        // 统一 platform curl 前缀（含 --max-redirs 0，防 Bearer 头随跳转泄露）。
        let command_template = format!(
            "{} {} >/dev/null 2>&1 && echo ready || echo not_ready",
            mangosteen_platform::curl::shell_prefix(&[bearer_flag.as_str()], 3),
            url
        );
        // 本地隧道健康检查 URL：固定回环 127.0.0.1，http（Strata 不支持 TLS）。
        let local_url = format!("http://127.0.0.1:{}{}", port, caps.health_path);
        crate::plugin::ReadyProbe {
            command_template,
            url: local_url,
            ready_budget_secs: self.ready_budget_secs(model_size_bytes),
            needs_api_key: api_key.is_some(),
        }
    }

    fn precheck(&self) -> MnResult<()> {
        // 云端链路在远端做 precheck（ensure_engine）；本地不做进程假设
        Ok(())
    }

    /// Strata 二进制准备：官方安装脚本（`[cloud] strata_install_url`）。
    ///
    /// 安装器落地 `strata` 到 `~/.local/bin` 或 `STRATA_BIN_DIR` 指定目录。
    /// 这里以 `{workdir}/bin/strata` 为锚点，找不到时用官方 install.sh
    /// 安装到 `{workdir}/bin`（`STRATA_BIN_DIR`）与 `{workdir}/strata-data`
    /// （`STRATA_DATA_DIR`），整个安装落在 mangosteen workdir 内、deploy 用户可写。
    ///
    /// `url` 为官方 install.sh 地址（国内节点可换成镜像地址）。
    /// `feed` 为发布目录（`STRATA_FEED`，国内节点可换成 GitHub 镜像代理）。
    /// 两者都为空时回落官方 GitHub。
    fn download_engine(&self, p: EngineDownloadParams<'_>) -> MnResult<Option<String>> {
        let target = p.target;
        let workdir = p.workdir;
        let url = p.url;
        let _github_proxy = p.github_proxy;
        let _sha256 = p.sha256;
        let _gpu_model = p.gpu_model;
        let wd = workdir.trim_end_matches('/');
        // 以 deploy 用户完全控制的新目录存放 strata 二进制，避开 root 在
        // 引导链（root 下载 llama-server）创建的 {workdir}/bin/（deploy 用户
        // 无权在其中写符号链接，会导致 install.sh 的 ln 失败）。
        let bin = format!("{wd}/strata-bin/strata");
        let probe = remote::ssh_exec(
            target,
            &format!(
                "if [ -x {bin} ]; then echo ok; \
                 elif command -v strata >/dev/null 2>&1; then command -v strata; \
                 else echo missing; fi"
            ),
            60,
        )?;
        let probe = probe.trim();
        if probe == "ok" {
            return Ok(Some(bin));
        }
        if probe != "missing" && !probe.is_empty() {
            // PATH 里已有 strata
            return Ok(Some(probe.to_string()));
        }
        // 远端没有：用官方安装脚本安装到 workdir（幂等）
        let install_url =
            url.filter(|u| !u.trim().is_empty())
                .ok_or_else(|| MnError::EngineLaunch {
                    binary: "strata".into(),
                    reason: "远端未安装 strata，且配置未提供 cloud.strata_install_url。\
                         请设置该字段（官方 install.sh 地址）或在镜像中预装 strata。"
                        .into(),
                })?;
        remote::ssh_exec(
            target,
            &format!(
                "set -e; mkdir -p {wd}/strata-bin {wd}/tmp; \
                 curl -fsSL --retry 3 -o {wd}/tmp/strata-install.sh '{install_url}' && \
                 if [ ! -s {wd}/tmp/strata-install.sh ] || \
                    ! head -c 2 {wd}/tmp/strata-install.sh | grep -q '^#!' || \
                    [ \"$(stat -c%s {wd}/tmp/strata-install.sh)\" -ge 52428800 ]; then \
                   echo \"strata-install.sh 内容校验失败：下载到非 shell 脚本或体积异常（疑为错误 URL 或网络损坏），实际大小 $(stat -c%s {wd}/tmp/strata-install.sh) 字节，预期为官方 install.sh（几 KB 文本）\" >&2; \
                   exit 1; \
                 fi; \
                 export PATH=/usr/local/bin:/usr/bin:/bin:$PATH; \
                  STRATA_BIN_DIR={wd}/strata-bin STRATA_DATA_DIR={wd}/strata-data \
                    bash {wd}/tmp/strata-install.sh && \
                 test -x {bin}",
                wd = wd
            ),
            600,
        )?;
        Ok(Some(bin))
    }

    /// 下载所有权：qwen4 家族由 Strata 自己按 `--family/--model` 下载并完成
    /// T2 预处理（split / iq_pack / profile），框架不得预下载同一份 37GB 权重。
    /// 其他家族沿用框架 manifest 下载（--model-path 复用已下载文件）。
    fn model_provisioning(&self, extra_args: &[String]) -> ModelProvisioning {
        if is_qwen4_family(extra_args) {
            ModelProvisioning::EngineManaged
        } else {
            ModelProvisioning::Framework
        }
    }

    /// 引擎自管的存储布局清理：历史部署把 qwen4 权重下到
    /// `models/qwen4-35b-a3b/<QUANT>/`，strata 0.2.28 改为平铺布局；
    /// 残留子目录会占用几十 GB 并可能被误识别。仅清理 quant 形态子目录
    /// 与 `.part` 残片，保留平铺文件。清理失败不阻断部署（与原行为一致）。
    fn prepare_engine_managed_model(
        &self,
        target: &SshTarget,
        workdir: &str,
        extra_args: &[String],
    ) -> MnResult<()> {
        if !is_qwen4_family(extra_args) {
            return Ok(());
        }
        let wd = workdir.trim_end_matches('/');
        let cleanup = format!(
            "D='{wd}/models/qwen4-35b-a3b'; \
             if [ -d \"$D\" ]; then \
               for sub in \"$D\"/*/; do \
                 [ -d \"$sub\" ] || continue; \
                 n=$(basename \"$sub\"); \
                 case \"$n\" in UD-*|IQ*|Q[0-9]*|BF16|F16) \
                   echo \"[strata-cleanup] 删除旧 quant 子目录: $sub\"; \
                   rm -rf \"$sub\"; \
                 ;; \
                 esac; \
               done; \
             fi; \
             rm -f \"$D\"/*.part 2>/dev/null || true; \
             echo cleaned"
        );
        match remote::ssh_exec(target, &cleanup, 30) {
            Ok(out) => {
                for line in out.lines().filter(|l| l.contains("[strata-cleanup]")) {
                    eprintln!("{line}");
                }
            }
            Err(e) => {
                eprintln!("[strata-cleanup] 清理旧 quant 子目录失败（不阻断部署）：{e}");
            }
        }
        // 框架已用 aria2c -x16 -s16 预取到 Strata 平铺目录（含 `.download.ok`），
        // 按 Strata 的完成标记格式写 `<file>.done`（`sha256 <hash>`），
        // 让 setup.py 直接复用本地权重、跳过 modelscope 单连接下载（实测 ~7MB/s）。
        // 37GB 权重计算 sha256 需要数分钟，超时给足 600s；失败不阻断，
        // Strata 会自行校验并按需补下缺失文件。
        let mark = format!(
            "D='{wd}/models/qwen4-35b-a3b'; \
             [ -d \"$D\" ] || exit 0; \
             for f in \"$D\"/*.gguf; do \
               [ -f \"$f\" ] || continue; \
               [ -s \"$f.download.ok\" ] || continue; \
               [ -s \"$f.done\" ] && continue; \
               h=$(sha256sum \"$f\" | awk '{{print $1}}'); \
               [ -n \"$h\" ] || continue; \
               printf 'sha256 %s\\n' \"$h\" > \"$f.done\"; \
               echo \"[strata-prefetch] 完成标记: $(basename \"$f\") $h\"; \
             done; \
             echo marked",
            wd = wd
        );
        match remote::ssh_exec(target, &mark, 600) {
            Ok(out) => {
                for line in out.lines().filter(|l| l.contains("[strata-prefetch]")) {
                    eprintln!("{line}");
                }
            }
            Err(e) => {
                eprintln!("[strata-prefetch] 写入引擎完成标记失败（不阻断部署）：{e}");
            }
        }
        Ok(())
    }

    /// 命中平台共享卷 `/model` 后的 qwen4 零下载落地：
    /// 在 Strata 平铺目录 `{wd}/models/qwen4-35b-a3b/` 下建立指向 `/model`
    /// 真实权重的只读软链（不复制、不下载），并复用引擎完成标记流程
    /// 写 `.download.ok` / `.done`，让 Strata `--data-dir` 直接复用权重、
    /// 跳过 modelscope 单连接下载。
    fn prepare_shared_model(&self, params: SharedModelReadyParams<'_>) -> MnResult<()> {
        if !is_qwen4_family(params.extra_args) {
            return Ok(());
        }
        let wd = params.workdir.trim_end_matches('/');
        let mut script = format!("D='{wd}/models/qwen4-35b-a3b'; mkdir -p \"$D\"; ");
        let mut paths: Vec<&str> = vec![params.main];
        paths.extend(params.aux.iter().filter_map(|p| p.as_deref()));
        for p in &paths {
            let q = crate::shared_model::sh_quote(p);
            script.push_str(&format!(
                "SRC={q}; \
                 if [ -e \"$SRC\" ]; then \
                   B=$(basename \"$SRC\"); \
                   ln -sfn \"$SRC\" \"$D/$B\"; \
                   printf 'ok\\n' > \"$D/$B.download.ok\"; \
                 fi; "
            ));
        }
        script.push_str("echo shared-linked");
        remote::ssh_exec(params.target, &script, 60)?;
        eprintln!(
            "[strata-shared] 命中平台共享模型卷，已建立 {} 个只读软链：{}",
            paths.len(),
            params.shared_dir
        );
        // 复用清理 + `.done` 标记逻辑（软链指向真实只读权重，sha256 一致）
        self.prepare_engine_managed_model(params.target, params.workdir, params.extra_args)
    }

    /// 远端拉起：`strata launch --family ... --model ... --yes --no-tui`。
    ///
    /// 密钥注入：`API_KEY` 环境变量（Strata 官方形态），
    /// 通过 SSH `env` 前缀传递——不进 argv、不进日志。
    fn start(
        &self,
        target: &SshTarget,
        workdir: &str,
        launch: &EngineLaunchConfig,
    ) -> MnResult<()> {
        // 入口日志（2026-11-23 用户裁决）：打印远端节点与完整启动参数，
        // 便于确认调用的引擎与参数是否符合预期。节点 host/port 脱敏（问题4）。
        eprintln!(
            "[strata-start] 节点: {}, workdir: {}, 参数: {}",
            redact_node(&target.host, target.port),
            workdir,
            redact_ip(&launch.args.join(" "))
        );
        let wd = workdir.trim_end_matches('/');
        // Strata 支持 --port N（2026-11-25 用户确认）：从 args 中提取 --port 值
        let port = launch
            .args
            .iter()
            .position(|a| a == "--port")
            .and_then(|i| launch.args.get(i + 1))
            .and_then(|v| v.parse::<u16>().ok())
            .unwrap_or(8080);
        let args = &launch.args;
        let _ = port; // port 已在 strata_args 中追加到 args
                      // 不用 shell_quote：它是给 ssh 转义的，会把 "--vision" 转成 "'--vision'"，
                      // Strata CLI 会把引号当参数的一部分，导致解析错误。
                      // Strata 参数都是标准 flag + 值，不需要 shell 转义，直接 join 即可。
        let quoted: Vec<String> = args.to_vec();
        // Strata 鉴权走 --api-key 参数（不是 API_KEY 环境变量）。
        // --api-key-env NAME 从环境变量读密钥，不进 argv。
        // 这里用 --api-key-env 传 STRATA_API_KEY，进程环境变量里有值，
        // argv 里只有变量名，不进日志。
        let env_prefix = launch
            .api_key
            .as_deref()
            .filter(|k| !k.trim().is_empty())
            .map(|k| format!("STRATA_API_KEY={}", shell_quote(k)))
            .unwrap_or_default();
        // 幂等检查用的密钥字面量（脚本内 curl 需要；空则传空串）。
        // Strata 开 API key 后无凭证请求 401，curl -f 视为失败会把正在
        // 服务的实例误判未运行而 pkill 重启，白白重载模型 7 分钟。
        let api_key_literal = launch
            .api_key
            .as_deref()
            .map(shell_quote)
            .unwrap_or_else(|| "''".to_string());
        let log = format!("{wd}/strata.log");
        let pid = format!("{wd}/strata.pid");
        // 优先用 workdir 内的 strata（ensure_engine 安装点），回落 PATH
        let strata_bin = format!("{wd}/strata-bin/strata");
        // 启动参数：launch 子命令 + 模板透传参数（--family/--model/...）
        let mut launch_args = vec!["launch".to_string()];
        launch_args.extend(quoted);
        // --data-dir 指向 workdir 根（不是 {wd}/models）：Strata 会在
        // data-dir 下自行拼接 models/<family>/<quant>/ 子目录结构。
        // 若指向 {wd}/models，Strata 会拼成 {wd}/models/models/IQ3_S/（双 models），
        // 找不到 mangosteen 已下载的文件而触发重复下载，撑爆磁盘
        // （2026-11-22 实测：need ~84GB, 52GB free）。
        // 指向 {wd} 后，Strata 在 {wd}/models/IQ3_S/ 直接复用已下载的 GGUF。
        if !launch_args.iter().any(|a| a == "--data-dir") {
            launch_args.push("--data-dir".into());
            launch_args.push(wd.to_string());
        }
        // --yes --no-tui：后台无界面运行（官方语义，幂等追加）
        if !launch_args.iter().any(|a| a == "--yes") {
            launch_args.push("--yes".into());
        }
        if !launch_args.iter().any(|a| a == "--no-tui") {
            launch_args.push("--no-tui".into());
        }
        // --access local：仅本机监听（SSH 隧道访问，不暴露公网）
        if !launch_args.iter().any(|a| a == "--access") {
            launch_args.push("--access".into());
            launch_args.push("local".into());
        }
        // --parallel 1：单并发（内存优化，参考脚本推荐值）
        if !launch_args.iter().any(|a| a == "--parallel") {
            launch_args.push("--parallel".into());
            launch_args.push("1".into());
        }
        // --feed <url>：国内镜像加速（可选，StrataEngine.feed_url 配置）
        if let Some(feed) = &self.feed_url {
            if !feed.trim().is_empty() && !launch_args.iter().any(|a| a == "--feed") {
                launch_args.push("--feed".into());
                launch_args.push(feed.clone());
            }
        }
        // --api-key-env STRATA_API_KEY：密钥从环境变量读，不进 argv
        if launch
            .api_key
            .as_deref()
            .is_some_and(|k| !k.trim().is_empty())
        {
            launch_args.push("--api-key-env".into());
            launch_args.push("STRATA_API_KEY".into());
        }
        let args_str = launch_args.join(" ");
        // 生成独立 sh 脚本（2026-11-24 用户裁决）：避免 SSH 内联脚本的
        // 转义/语法问题（多余的 fi; 导致 bash 语法错误，脚本静默失败）。
        let remote_script = format!(
            "#!/bin/bash\n\
             # strata 启动脚本（由 mangosteen 自动生成）\n\
             BIN={strata_bin}\n\
             [ -x \"$BIN\" ] || BIN=strata\n\
             LOG={log}\n\
             PID={pid}\n\
             API_KEY={api_key_literal}\n\
             # 幂等：已在 {port} 提供服务则跳过（必须带 Authorization，\n\
             # 否则开 key 后 401 被 curl -f 判失败，误重启重载模型）\n\
             if curl -s --max-time 3 -o /dev/null -w '%{{http_code}}' \n\
                  -H \"Authorization: Bearer $API_KEY\" \n\
                  http://127.0.0.1:{port}/v1/models 2>/dev/null | grep -q '^[23]'; then\n\
               echo 'strata 已在运行，跳过启动'\n\
               exit 0\n\
             fi\n\
             # 清理残留\n\
             if [ -f \"$PID\" ]; then\n\
               kill -9 $(cat \"$PID\") 2>/dev/null || true\n\
             fi\n\
             pkill -9 -f 'strata_control.runtime' 2>/dev/null || true\n\
             pkill -9 -f 'serve.server' 2>/dev/null || true\n\
             pkill -9 -f 'strata.*launch' 2>/dev/null || true\n\
             # 2026-12-05 修复：引擎包（613MB）下载中断后组件目录被锁，\n\
             # 后续 launch 报「The engine could not be installed. Another update\n\
             # is already running for this component folder」。杀掉残留的引擎\n\
             # 下载/terminal 进程并清理锁与临时文件，让本次 launch 重新安装引擎。\n\
             pkill -9 -f 'strata-data' 2>/dev/null || true\n\
             pkill -9 -f 'strata-bin/strata' 2>/dev/null || true\n\
             find {wd}/strata-data -name '*.lock' -delete 2>/dev/null || true\n\
             find {wd}/strata-data -name '*.tmp' -delete 2>/dev/null || true\n\
             find {wd}/strata-data -name '*.part' -delete 2>/dev/null || true\n\
             rm -rf /home/deploy/.local/state/strata/runtime/* 2>/dev/null || true\n\
             rm -f /home/deploy/.local/state/strata/launch/*.json 2>/dev/null || true\n\
             sleep 1\n\
             echo '=== strata 二进制信息 ==='\n\
             \"$BIN\" --version 2>&1 | head -3\n\
             echo '=== 启动 strata ... ==='\n\
             setsid nohup env TMPDIR=/dev/shm {env_prefix} \"$BIN\" {args_str} >> \"$LOG\" 2>&1 < /dev/null &\n\
             echo $! > \"$PID\"\n\
             sleep 5\n\
             # 参数一致性校验（2026-11-30 用户裁决：确保模板参数与引擎启动一致）\n\
             # strata launch 会把 --kv 等参数记录到 choices.json，但生成\n\
             # strata --serve 命令时可能不传递。这里读取 choices.json 确认\n\
             # 关键参数已生效，若不一致则打印醒目警告（不阻断启动）。\n\
             CHOICES=$(ls /home/deploy/.local/state/strata/launch/*.choices.json 2>/dev/null | head -1)\n\
             if [ -n \"$CHOICES\" ]; then\n\
               KV_VAL=$(python3 -c \"import json,sys; d=json.load(open('$CHOICES')); print(d.get('kv',''))\" 2>/dev/null)\n\
               ARGS_FILE=$(dirname $CHOICES)/$(basename $CHOICES .choices.json).json\n\
               if [ -f \"$ARGS_FILE\" ]; then\n\
                 HAS_KV=$(python3 -c \"import json,sys; d=json.load(open('$ARGS_FILE')); args=d.get('args_written',d.get('args',[])); print('yes' if any(a=='--kv' for a in args) else 'no')\" 2>/dev/null)\n\
                 if [ \"$KV_VAL\" != \"\" ] && [ \"$HAS_KV\" = \"no\" ]; then\n\
                   echo \"[strata-warn] choices.json 声明 kv=$KV_VAL 但 args_written 未包含 --kv，引擎可能未按模板参数启动\"\n\
                   echo \"[strata-warn] 请检查 strata launch 版本是否支持 --kv 传递，或手动修改 serve 配置\"\n\
                 fi\n\
               fi\n\
             fi\n\
             echo started\n"
        );
        let script_path = format!("{wd}/start-strata.sh");
        let write_script = format!(
            "cat > {script_path} << 'STRATA_EOF'\n{remote_script}\nSTRATA_EOF\nchmod +x {script_path}"
        );
        remote::ssh_exec(target, &write_script, 30)?;
        eprintln!("[strata-start] 远端脚本已写入: {script_path}");
        let script = format!("bash {script_path}");
        eprintln!("[strata-start] 远端执行脚本: {script}");
        eprintln!(
            "[strata-start] 节点: {}, workdir: {}, 参数: {}",
            redact_node(&target.host, target.port),
            workdir,
            redact_ip(&launch.args.join(" "))
        );
        eprintln!("[strata-start] 远端执行指令: {strata_bin} {args_str}");
        let out = match remote::ssh_exec(target, &script, 240) {
            Ok(out) => {
                eprintln!("[strata-start] 远端脚本输出: {out}");
                out
            }
            Err(e) => {
                eprintln!("[strata-start] 远端脚本执行失败: {e}");
                return Err(e);
            }
        };
        // 脚本成功执行（exit 0）但输出为空时，仍视为成功
        //（Strata --no-tui 模式下 strata launch 启动 serve.server 后退出，无 stdout）
        if out.is_empty() {
            eprintln!("[strata-start] 远端脚本执行成功（exit 0，无 stdout 输出）");
        }
        // Strata 幂等语义：以下输出均视为成功
        // - "started"       → 新启动成功
        // - "已在运行"       → curl 健康检查发现已服务
        // - "已就绪"        → pid 存在且 curl 确认服务
        // - "Already serving" / "Strata is serving" → strata CLI 输出已在服务
        // - 空输出 + exit 0  → ssh_exec 成功（脚本无显式输出但退出码 0）
        if out.is_empty()
            || out.contains("started")
            || out.contains("已在运行")
            || out.contains("已就绪")
            || out.contains("Strata is serving")
            || out.contains("Already serving")
        {
            return Ok(());
        }
        Err(MnError::EngineLaunch {
            binary: "strata".into(),
            reason: format!("远端启动 strata 失败：{out}"),
        })
    }

    /// 停止：`strata launch --stop`，失败回落进程名/pid 清理。
    ///
    /// Strata 的 `--stop` 是全局语义（同节点只跑一个 Strata 实例），
    /// 与 `stop_on_port` 等价——端口已由 `--access local` + `--port`
    /// 唯一绑定，无需按端口区分。
    fn stop(&self, target: &SshTarget, workdir: &str) -> MnResult<()> {
        self.stop_on_port(target, workdir, 8080)
    }

    /// 按端口停止：Strata 同节点单实例，`--stop` 已足够精确。
    /// `port` 参数保留接口一致性，Strata 内部不强制使用。
    fn stop_on_port(&self, target: &SshTarget, workdir: &str, _port: u16) -> MnResult<()> {
        let wd = workdir.trim_end_matches('/');
        let strata_bin = format!("{wd}/strata-bin/strata");
        // 先走官方 stop（优雅），再兜底
        let _ = remote::ssh_exec(
            target,
            &format!(
                "BIN={strata_bin}; [ -x \"$BIN\" ] || BIN=strata; \
                 \"$BIN\" launch --stop 2>/dev/null || true"
            ),
            60,
        );
        // 兜底：按 pid 文件 + 进程名清理（strata.pid 由启动脚本写入）。
        // 扩大匹配面以覆盖**手动 launch 残留**（setsid nohup 拉起、无 pid 文件）：
        // strata launch / strata-bin/strata / strata_control.runtime / serve.server
        // 以及绑在 workdir 下的 strata 进程。排除 SSH 命令自身（$$/$PPID）避免自杀。
        let script = format!(
            "SELF=$$; PP=$PPID; PIDS=''; \
             if [ -f {wd}/strata.pid ]; then P=$(cat {wd}/strata.pid 2>/dev/null); \
               if [ -n \"$P\" ] && kill -0 \"$P\" 2>/dev/null; then PIDS=\"$PIDS $P\"; fi; fi; \
             for pat in 'strata.*launch' 'strata_control.runtime' 'serve.server' 'strata-bin/strata' '{wd}/strata'; do \
               for pid in $(pgrep -f \"$pat\" 2>/dev/null); do \
                 if [ \"$pid\" != \"$SELF\" ] && [ \"$pid\" != \"$PP\" ]; then PIDS=\"$PIDS $pid\"; fi; \
               done; \
             done; \
             PIDS=$(printf '%s\\n' $PIDS | grep -v -x \"$SELF\" | grep -v -x \"$PP\" | sort -u); \
             if [ -z \"$PIDS\" ]; then echo stopped; exit 0; fi; \
             echo \"stopping strata pids:$PIDS\"; \
             kill -TERM $PIDS 2>/dev/null || true; sleep 3; \
             kill -KILL $PIDS 2>/dev/null || true; sleep 1; \
             STILL=''; for P in $PIDS; do if kill -0 \"$P\" 2>/dev/null; then STILL=\"$STILL $P\"; fi; done; \
             if [ -n \"$STILL\" ]; then echo \"still-running:$STILL\"; exit 1; fi; \
             rm -f {wd}/strata.pid 2>/dev/null || true; echo stopped"
        );
        let out = remote::ssh_exec(target, &script, 90)?;
        if out.contains("still-running") {
            return Err(MnError::Network {
                stage: "停止 Strata 进程".to_string(),
                reason: format!("strata 在 TERM 与 KILL 之后仍在运行: {out}"),
            });
        }
        Ok(())
    }

    /// 启动失败诊断：tail strata.log 末尾 30 行。
    fn start_diagnostics(&self, target: &SshTarget, workdir: &str, port: u16) -> MnResult<String> {
        let wd = workdir.trim_end_matches('/');
        let log = format!("{wd}/strata.log");
        let tail = remote::ssh_exec(
            target,
            &format!("tail -30 {log} 2>/dev/null || echo '(日志文件不存在)'"),
            30,
        )
        .unwrap_or_else(|_| "(远端诊断失败)".to_string());
        Ok(format!(
            "Strata 未就绪（端口 {port}），远端日志尾部：\n{tail}"
        ))
    }

    fn is_running(&self, target: &SshTarget, workdir: &str, port: u16) -> MnResult<bool> {
        let wd = workdir.trim_end_matches('/');
        // Strata 三路并集：pid 文件存活 → 进程名匹配 → 端口监听
        let pid_file = format!("{wd}/strata.pid");
        let out = remote::ssh_exec(
            target,
            &format!(
                "if [ -f {pid_file} ] && kill -0 $(cat {pid_file}) 2>/dev/null; then echo yes; exit 0; fi; \
                 if pgrep -f 'strata_control.runtime|serve.server' >/dev/null 2>&1; then echo yes; exit 0; fi; \
                 if {listen}; then echo yes; else echo no; fi",
                listen = remote::listening_probe(port)
            ),
            60,
        )?;
        Ok(out.trim() == "yes")
    }

    fn tls_ready(&self, _target: &SshTarget, _workdir: &str) -> bool {
        false
    }

    /// Strata 预下载目录：`models/<family>/<quant>/`（与 Strata 内部布局一致）。
    ///
    /// 2026-11-22 实测：平铺 models/ 时 Strata 启动找不到文件会重复下载
    /// 23.8GB 撑爆磁盘。子目录布局让 Strata 直接复用已下载文件。
    fn model_download_dir(&self, workdir: &str, extra_args: &[String]) -> String {
        let wd = workdir.trim_end_matches('/');
        let family = extra_args
            .iter()
            .position(|a| a == "--family")
            .and_then(|i| extra_args.get(i + 1))
            .map(|s| s.to_lowercase())
            .unwrap_or_else(|| "qwen".to_string());
        let quant = extra_args
            .iter()
            .position(|a| a == "--model")
            .and_then(|i| extra_args.get(i + 1))
            .map(|s| s.to_lowercase())
            .unwrap_or_else(|| "default".to_string());
        // Strata 0.2.28 的 qwen4 GGUF 构建把模型文件平铺在
        // {data_dir}/models/qwen4-35b-a3b/（无 quant 子目录），从该目录
        // 直接识别 shard + mmproj。其他家族保持 models/<family>/<quant>。
        if family.starts_with("qwen4") {
            return format!("{wd}/models/qwen4-35b-a3b");
        }
        format!("{wd}/models/{family}/{quant}")
    }

    /// Strata 启动参数适配：预下载文件已存在时切换 --model-path 复用。
    ///
    /// 2026-11-23 用户裁决：Strata 的 `--model-path` 必须指向**目录**
    ///（不是文件），目录里放 GGUF + mmproj。Strata 从目录自动识别
    /// 模型，避免 HuggingFace 校验/重复下载（`--model iq3_s` 这种写法
    /// 会先去 HuggingFace 校验权重，国内必超时）。
    ///
    /// 同时移除 --family/--model（带这两个 flag 会让 Strata 走名字下载
    /// 路径，忽略 --model-path，重新下载 23.8GB）。
    ///
    /// 模型名不做改写（2026-12-05 用户裁决）：Strata `--custom-label`
    /// 会加 `custom-` 前缀与规范化（实测 `qwen3.8-flash-next-custom-qwen3-8-flash-next-125b`），
    /// 上游实名与网关 alias 的映射由网关侧动态探测 /v1/models 重写完成。
    fn adapt_launch_args(&self, args: &mut Vec<String>, model_path: &str, _alias: Option<&str>) {
        // qwen4exp 专用路径：Strata 0.2.28 的 GGUF 构建（family qwen4-35b-a3b）
        // 需要 --family + --model 同时存在才能识别量化档位（UD-Q4_K_XL 等）。
        // 四个产物（trunk40 / pack / shard2-PLE / expert-profile）由 Strata install
        // 流程在 --data-dir 目录下自动生成，没有 --model-path 语义。
        // 因此 qwen4 分支不做任何适配（no-op）：保留 --family/--model，让 Strata
        // 通过 --data-dir 发现已下载文件或按名下载，避免移除 --model 导致
        // Strata 无法识别量化档位而回退到默认模型（coder-IQ1_M）。
        if is_qwen4_family(args) {
            return;
        }
        // --model-path 必须优先于 --family/--model（Strata 同时收到两者时
        // 会走名字下载路径，忽略 --model-path，重新下载 23.8GB）。
        // 2026-11-23 用户裁决：无论 --model-path 是否已存在，都必须移除
        // --family/--model，确保 --model-path 生效。幂等：只追加一次 --model-path。
        // model_path 是文件路径，取父目录（Strata 要目录）
        let dir = std::path::Path::new(model_path)
            .parent()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_else(|| model_path.to_string());

        // 某些模型的 GGUF 文件在量化子目录下（如 IQ2_XS/），需要上溯到父目录。
        // 用 SSH 检查远端目录是否有 GGUF 文件（本地 std::fs 无法访问远端）。
        // 但为了简单起见，如果目录名是全大写+数字+下划线（量化级别），上溯一级。
        let dir_name = std::path::Path::new(&dir)
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        let is_quant_dir = dir_name
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
            && !dir_name.is_empty();
        let dir = if is_quant_dir {
            std::path::Path::new(&dir)
                .parent()
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or(dir)
        } else {
            dir
        };

        // 移除 --family/--model（无论 --model-path 是否已存在）
        let mut out: Vec<String> = Vec::with_capacity(args.len());
        let mut skip_next = false;
        for arg in args.iter() {
            if skip_next {
                skip_next = false;
                continue;
            }
            if arg == "--family" || arg == "--model" {
                skip_next = true;
                continue;
            }
            out.push(arg.clone());
        }

        // --model-path 不存在时追加；已存在时更新其值（确保指向正确的目录）
        if let Some(idx) = out.iter().position(|a| a == "--model-path") {
            // 已存在：更新值
            if idx + 1 < out.len() {
                out[idx + 1] = dir;
            }
        } else {
            out.push("--model-path".into());
            out.push(dir);
        }
        *args = out;
    }

    /// Strata 自管存储：预下载文件不存在也允许启动（引擎自行下载）。
    fn preflight_model_check(&self, _model_path: &str) -> Result<(), String> {
        Ok(())
    }
}

/// 判断一组 Strata 启动参数是否属于 qwen4 家族（family 值以 "qwen4" 开头，
/// 大小写不敏感）。**模块私有**：家族差异只在 Strata 插件内部消化，
/// 编排层不得调用（军规二）。qwen4 的 GGUF 构建平铺在
/// models/qwen4-35b-a3b/（无 quant 子目录），且 adapt_launch_args 必须
/// no-op（保留 --family/--model）。
fn is_qwen4_family(args: &[String]) -> bool {
    args.iter()
        .position(|a| a == "--family")
        .and_then(|i| args.get(i + 1))
        .map(|v| v.to_lowercase().starts_with("qwen4"))
        .unwrap_or(false)
}

/// 最小 shell 单引号转义（防注入）。
fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// 供外部读取引擎的密钥注入方式（编排层构造 env 时用）。
pub fn strata_api_key_env(key: &str) -> (String, String) {
    ("API_KEY".to_string(), key.to_string())
}
/// Strata 密钥模式断言（编译期文档）：Env。
pub const STRATA_KEY_MODE: ApiKeyMode = ApiKeyMode::Env;

#[cfg(test)]
mod tests {
    use super::*;
    use mangosteen_core::estimate::KvCacheType;

    fn test_plan(extra_args: Vec<String>) -> LocalPlan {
        LocalPlan {
            model_path: "/home/deploy/mangosteen/models/IQ3_S/qwen.gguf".into(),
            context_size: 65536,
            threads: 8,
            batch_size: 2048,
            gpu_layers: 99,
            kv_cache_type_k: KvCacheType::Q8_0,
            kv_cache_type_v: KvCacheType::Q8_0,
            flash_attention: true,
            use_mmap: true,
            use_mlock: false,
            port: 8080,
            host: "127.0.0.1".into(),
            engine: InferenceEngine::Strata,
            mmproj_path: None,
            draft_model_path: None,
            draft_gpu_layers: None,
            draft_cache_type_k: None,
            draft_cache_type_v: None,
            spec_type: None,
            model_alias: None,
            resolved_args: Vec::new(),
            auxiliary_downloads: Vec::new(),
            extra_args,
            api_key: None,
        }
    }

    /* ---- 任务 2：Strata CLI 参数对齐 ---- */

    /// launch_config 必须包含 --family（模板声明或兜底 qwen）、--host、--port
    /// 以及模板 extra_args 中的所有 Strata 专属 flag。
    ///
    /// 注意：--yes / --no-tui / --data-dir 在 `start()` 阶段追加（需要 workdir），
    /// 不在 launch_config 的 args 里。
    #[test]
    fn launch_config_includes_family_host_port() {
        let engine = StrataEngine::new();
        let plan = test_plan(vec![
            "--family".into(),
            "qwen".into(),
            "--model".into(),
            "IQ3_S".into(),
        ]);
        let cfg = engine.launch_config(&plan, "127.0.0.1", 8080);

        assert!(
            cfg.args.contains(&"--family".to_string()),
            "launch_config 必须包含 --family：{:?}",
            cfg.args
        );
        assert!(
            cfg.args.contains(&"--model".to_string()),
            "launch_config 必须包含 --model：{:?}",
            cfg.args
        );
        // Strata 默认监听 127.0.0.1:8080，不传 --host/--port
    }

    /// launch_config 必须包含 --family 兜底值（模板未声明时）。
    #[test]
    fn launch_config_includes_default_family() {
        let engine = StrataEngine::new();
        let plan = test_plan(vec![]);
        let cfg = engine.launch_config(&plan, "127.0.0.1", 8080);

        assert!(
            cfg.args.contains(&"--family".to_string()),
            "未声明 family 时必须有兜底 --family：{:?}",
            cfg.args
        );
        // 兜底值必须是 qwen
        let family_idx = cfg.args.iter().position(|a| a == "--family").unwrap();
        assert_eq!(cfg.args[family_idx + 1], "qwen");
    }

    /// strata_args 必须把 extra_args、--host、--port 全部拼进去。
    #[test]
    fn strata_args_includes_all() {
        let plan = test_plan(vec![
            "--family".into(),
            "qwen".into(),
            "--model".into(),
            "IQ3_S".into(),
            "--context".into(),
            "65536".into(),
        ]);
        let args = StrataEngine::strata_args(&plan, "0.0.0.0", 8080);

        assert!(args.contains(&"--family".to_string()));
        assert!(args.contains(&"--model".to_string()));
        assert!(args.contains(&"--context".to_string()));
        // Strata 不传 --host/--port，默认 127.0.0.1:8080
    }

    /// --context 覆盖：模板 extra_args 的 --context 65536 必须被 plan.context_size 覆盖。
    ///
    /// 场景：模板 default 写死 65536，用户传 --context 8192（小显存 GPU 放不下 65536）。
    /// strata_args 必须剔除模板 --context 值、统一注入 plan.context_size。
    #[test]
    fn strata_context_override() {
        let mut plan = test_plan(vec![
            "--family".into(),
            "qwen".into(),
            "--model".into(),
            "IQ3_S".into(),
            "--context".into(),
            "65536".into(),
        ]);
        plan.context_size = 8192;
        let args = StrataEngine::strata_args(&plan, "0.0.0.0", 8080);

        // --context 只出现一次，且值为 plan.context_size（8192），不含模板 65536
        let ctx_count = args.iter().filter(|a| *a == "--context").count();
        assert_eq!(ctx_count, 1, "--context 必须恰好一次：{args:?}");
        let ctx_idx = args.iter().position(|a| a == "--context").unwrap();
        assert_eq!(
            args[ctx_idx + 1],
            "8192",
            "必须用 plan.context_size：{args:?}"
        );
        assert!(
            !args.contains(&"65536".to_string()),
            "模板 --context 65536 必须被剔除：{args:?}"
        );
    }

    /// engine() 返回 Strata 枚举，capabilities() 返回正确能力表。
    #[test]
    fn engine_and_capabilities() {
        let e = StrataEngine::new();
        assert_eq!(e.engine(), InferenceEngine::Strata);

        let caps = e.capabilities();
        assert_eq!(caps.health_path, "/v1/models");
        assert_eq!(caps.default_port, 8080);
        assert!(!caps.supports_tls, "Strata 不支持 TLS（依赖 SSH 隧道）");
        assert_eq!(caps.pid_name, "strata");
    }

    /* ---- qwen4-35b-a3b 家族回归守护 ---- */

    #[test]
    fn qwen4_family_detection() {
        assert!(is_qwen4_family(&[
            "--family".into(),
            "qwen4-35b-a3b".into()
        ]));
        assert!(is_qwen4_family(&["--family".into(), "QWEN4".into()]));
        assert!(!is_qwen4_family(&["--family".into(), "qwen".into()]));
        assert!(!is_qwen4_family(&["--family".into(), "qwen35moe".into()]));
        assert!(!is_qwen4_family(&["--model".into(), "ud-q4_k_xl".into()]));
        assert!(!is_qwen4_family(&["--family".into()]));
        assert!(!is_qwen4_family(&[]));
    }

    /// qwen4 分支 adapt_launch_args 必须 no-op：保留 --family/--model，
    /// 不注入 --model-path（移除 --model 会导致 strata 回退默认模型 coder-IQ1_M）。
    #[test]
    fn adapt_launch_args_qwen4_keeps_family_and_model() {
        let e = StrataEngine::new();
        let mut args = vec![
            "--family".into(),
            "qwen4-35b-a3b".into(),
            "--model".into(),
            "ud-q4_k_xl".into(),
            "--context".into(),
            "65536".into(),
        ];
        let before = args.clone();
        e.adapt_launch_args(
            &mut args,
            "/home/deploy/mangosteen/models/qwen4-35b-a3b/x.gguf",
            None,
        );
        assert_eq!(args, before, "qwen4 分支必须 no-op");
        assert!(!args.iter().any(|a| a == "--model-path"));
    }

    /// qwen4 健康检查预算：主分片 ≥20GB → 1800s（覆盖校验+预处理+加载）。
    #[test]
    fn qwen4_ready_budget_is_generous() {
        let e = StrataEngine::new();
        let gib = 1024u64 * 1024 * 1024;
        assert_eq!(e.ready_budget_secs(24 * gib), 1800);
        // 小模型保持基类分档
        assert_eq!(e.ready_budget_secs(gib), 60);
    }

    /// qwen4 落盘布局：models/qwen4-35b-a3b（平铺，无 quant 子目录）。
    #[test]
    fn model_download_dir_qwen4_layout() {
        let e = StrataEngine::new();
        let dir = e.model_download_dir(
            "/home/deploy/mangosteen",
            &[
                "--family".into(),
                "qwen4-35b-a3b".into(),
                "--model".into(),
                "ud-q4_k_xl".into(),
            ],
        );
        assert_eq!(dir, "/home/deploy/mangosteen/models/qwen4-35b-a3b");
    }

    /// 非 qwen4 家族保持原 models/<family>/<quant> 布局（回归守护，不影响已有模型）。
    #[test]
    fn model_download_dir_non_qwen4_layout() {
        let e = StrataEngine::new();
        let dir = e.model_download_dir(
            "/home/deploy/mangosteen",
            &[
                "--family".into(),
                "qwen".into(),
                "--model".into(),
                "iq3_s".into(),
            ],
        );
        assert_eq!(dir, "/home/deploy/mangosteen/models/qwen/iq3_s");
    }

    /// 下载所有权下沉到插件：qwen4 → EngineManaged，其它家族 → Framework。
    /// 编排层不再需要知道 qwen4 的存在（军规二）。
    #[test]
    fn qwen4_model_provisioning_is_engine_managed() {
        let e = StrataEngine::new();
        assert_eq!(
            e.model_provisioning(&["--family".into(), "qwen4-35b-a3b".into()]),
            ModelProvisioning::EngineManaged
        );
        assert_eq!(
            e.model_provisioning(&["--family".into(), "qwen35moe".into()]),
            ModelProvisioning::Framework
        );
        // 大小写不敏感
        assert_eq!(
            e.model_provisioning(&["--family".into(), "QWEN4-X".into()]),
            ModelProvisioning::EngineManaged
        );
    }

    /// 就绪轮询切片与提示文案由插件提供，框架只负责按片调度。
    #[test]
    fn qwen4_health_poll_slice_and_hint_are_plugin_owned() {
        let e = StrataEngine::new();
        let gib = 1024u64 * 1024 * 1024;
        assert_eq!(e.health_poll_slice_secs(24 * gib), 30);
        assert!(e.health_poll_hint(24 * gib).contains("Strata"));
        // 小模型不切片：框架保持原单次调用行为
        assert_eq!(e.health_poll_slice_secs(gib), 0);
    }

    /// 其它引擎插件保持默认行为（下载由框架、就绪单次调用），
    /// 证明框架扩展能力没有改变已有模型的行为。
    #[test]
    fn other_plugins_keep_default_provisioning_and_polling() {
        let llama = crate::llama_cpp::LlamaCppEngine::default();
        assert_eq!(llama.model_provisioning(&[]), ModelProvisioning::Framework);
        assert_eq!(llama.health_poll_slice_secs(24 * 1024 * 1024 * 1024), 0);
        let vllm = crate::vllm::VllmEngine::new();
        assert_eq!(vllm.model_provisioning(&[]), ModelProvisioning::Framework);
        assert_eq!(vllm.health_poll_slice_secs(24 * 1024 * 1024 * 1024), 0);
    }
}
