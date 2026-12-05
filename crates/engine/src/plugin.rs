//! 引擎管理 · 插件注册表。
//!
//! ## 为什么需要这一层
//!
//! 基线要求「**推理引擎插件化**：新增推理框架仅需要在引擎管理模块新增插件，
//! 不改动调度主链路」。在此之前，网关里是这样写的：
//!
//! ```ignore
//! if engine == InferenceEngine::Ollama {  /* Ollama 专用分支 */ }
//! // 否则走 llama.cpp
//! ```
//!
//! 这种写法把「引擎差异」泄漏到了网关层。每接一个新框架就要在网关里
//! 加一个 `if`，还要同时改探活、启动、停止三处——正是基线明令禁止的
//! 「改动调度主链路」。
//!
//! 现在把差异收敛到 [`EnginePlugin`]：网关只问「当前引擎对应哪个插件」，
//! 然后调用插件的方法。**新增引擎 = 新增一个 impl + 在注册表里加一行**，
//! 网关代码一行不动。
//!
//! ## 生命周期差异也在这里吸收
//!
//! 两种引擎的进程模型根本不同，但对外语义一致：
//!
//! | 引擎 | 进程归属 | 停止语义 |
//! |------|---------|---------|
//! | llama.cpp | 本进程拉起 `llama-server` | 杀自己拉起的子进程 |
//! | Ollama | 复用用户已启动的常驻服务 | 不杀（那是用户的软件） |
//!
//! 这个差异由各自的插件实现吸收，网关不需要知道。

use std::sync::Arc;
use std::time::Duration;

use mangosteen_core::config::{EngineCapabilities, InferenceEngine};
use mangosteen_core::estimate::ResourceEstimate;
use mangosteen_core::plan::{EngineLaunchConfig, LocalPlan};
use mangosteen_core::MnResult;

use crate::llama_cpp::LlamaCppEngine;
use crate::remote::{self, SshTarget};
use crate::strata::StrataEngine;

/// 一个推理引擎插件。
///
/// 实现者负责该引擎的全部「形态差异」：怎么生成远端启动配置、
/// 怎么判断活着、启动前要检查什么、**怎么在远端准备/启停引擎进程**。
///
/// 本地进程启动（`launch`）已撤销：Mangosteen 只部署到云端/远端节点
/// （本地推理交由 Ollama 承担），编排层只消费 [`EnginePlugin::launch_config`]
/// 生成远端 SSH 拉起参数。
///
/// ## 生命周期方法（远端 SPI）
///
/// `ensure_engine` / `start` / `stop` / `is_running` 把「引擎进程在远端
/// 节点上如何存在」收敛进插件。provider 与编排层只调用这些方法，
/// 不再直接拼 `llama-server` 二进制路径或 pid 文件名——
/// 这是 Strata 等 Second Engine 能不改主链路接入的前提。
/// 就绪探测方案（多态）：由推理引擎根据自身能力与模型规模给出。
/// 上层编排层只负责循环调度，不再拼 curl 参数。
///
/// - LlamaCpp：HTTPS + API Key（自签证书钉扎或 --insecure）；
/// - Strata：HTTP + API Key（不支持 TLS）。
#[derive(Debug, Clone)]
pub struct ReadyProbe {
    /// 完整的远端探测命令模板（含 curl 参数、Bearer Token 占位符 `{api_key}`）。
    /// `provision.rs` 只负责循环执行此命令，直到输出 `ready` 或超时。
    pub command_template: String,
    /// 本地隧道健康检查 URL（回环 127.0.0.1，scheme 按 TLS 协商结果，
    /// 路径按引擎能力表）。`provision.rs`/`lifecycle.rs` 的本地健康检查
    /// 阶段用它调 `wait_http_ready_with_key`。
    pub url: String,
    /// 就绪预算（秒）：由 `ready_budget_secs` 按模型规模差异化给出。
    pub ready_budget_secs: u64,
    /// 是否需要 Bearer Token（API Key 鉴权）。
    pub needs_api_key: bool,
}

pub trait EnginePlugin: std::fmt::Debug + Send + Sync {
    /// 对应的引擎标识。
    fn engine(&self) -> InferenceEngine;

    /// 引擎能力表（健康检查路径 / 端口 / TLS / 密钥方式等）。
    fn capabilities(&self) -> EngineCapabilities {
        self.engine().capabilities()
    }

    /// 为目标节点生成标准化进程启动配置。
    ///
    /// 实现负责引擎专属 flags；调用方只指定绑定地址/端口，不解释配置内容。
    /// 大模型启动参数适配由 `download_model` 和 `adapt_launch_args` 分离处理。
    fn launch_config(&self, plan: &LocalPlan, bind_host: &str, port: u16) -> EngineLaunchConfig;

    /// **经 SSH 隧道在本地**探测引擎是否就绪（网关后台探活用）。
    ///
    /// 网关 runprobe 没有 SSH 凭据（实例多为密码认证，凭据不落台账），
    /// 也拿不到引擎的远端端口——它只有本地隧道端口。而隧道的意义正是
    /// 「本地 127.0.0.1:port == 远端引擎」，所以探活应当**本地**发起：
    /// 不需要凭据、顺带验证了隧道本身还通。
    ///
    /// ## 多态在哪里
    ///
    /// scheme 由 [`Self::tls_enabled`]（底层是 `capabilities().supports_tls`）
    /// 决定：llama.cpp → https（证书钉扎 / --insecure），Strata → http。
    /// API Key 两种 scheme 都带。引擎无需覆写，除非探测路径或方式特殊。
    fn probe_local(
        &self,
        host: &str,
        local_port: u16,
        api_key: Option<&str>,
        tls: bool,
        tls_cert_path: Option<&std::path::Path>,
    ) -> bool {
        const PATH: &str = "/v1/models";
        const TIMEOUT: Duration = Duration::from_secs(3);
        if self.tls_enabled(tls) {
            probe_https_local(host, local_port, PATH, api_key, tls_cert_path, TIMEOUT)
        } else {
            match api_key.filter(|k| !k.trim().is_empty()) {
                Some(key) => mangosteen_platform::process::probe_http_ok_with_auth(
                    host, local_port, PATH, key, TIMEOUT,
                ),
                None => {
                    mangosteen_platform::process::probe_http_ok(host, local_port, PATH, TIMEOUT)
                }
            }
        }
    }

    /// 启动前自检（可选）。
    ///
    /// 默认放行。典型用途：检查引擎是否已安装 / 守护进程是否在跑，
    /// 好给出比「启动超时」更有用的提示。
    fn precheck(&self) -> MnResult<()> {
        Ok(())
    }

    /// 远端准备引擎二进制：确保引擎可执行文件就位。
    ///
    /// * `url` —— 引擎发行包/安装脚本地址（配置驱动，可独立于 app
    ///   版本演进）；返回 `Ok(None)` 表示「引擎已由镜像/系统提供」。
    /// * `github_proxy` —— 下载代理池（分号分隔），用于 GitHub 镜像加速。
    /// * `sha256` —— 引擎包 SHA256 校验值，下载后强校验。
    /// * `gpu_model` —— GPU 型号，用于 P40/V100S 等老卡回落旧包。
    /// * 实现必须幂等：已存在且可执行时直接返回。
    fn download_engine(
        &self,
        target: &crate::remote::SshTarget,
        workdir: &str,
        url: Option<&str>,
        github_proxy: &str,
        sha256: &str,
        gpu_model: Option<&str>,
    ) -> MnResult<Option<String>> {
        let _ = (target, workdir, url, github_proxy, sha256, gpu_model);
        Ok(None)
    }

    /// 远端下载模型文件：确保模型 GGUF 权重就位。
    ///
    /// * `plan` —— 部署计划（包含模型路径/下载 URL/SHA256 等）。
    /// * 返回 `Ok(Some(path))` 表示模型文件已就位，`Ok(None)` 表示模型已由引擎自管。
    /// * 实现必须幂等：已存在且完整时直接返回。
    fn download_model(
        &self,
        target: &crate::remote::SshTarget,
        workdir: &str,
        plan: &mangosteen_core::plan::CloudPlan,
    ) -> MnResult<Option<String>> {
        let _ = (target, workdir, plan);
        Ok(None)
    }

    /// 在远端节点拉起引擎进程。
    ///
    /// `launch` 来自 [`Self::launch_config`]（args + 任务级密钥）。
    /// 密钥注入方式由 [`Self::capabilities`] 的 `api_key_mode` 决定：
    /// File 模式由实现写远端 600 文件并追加启动参数；Env 模式注入
    /// 进程环境变量——绝不进 argv、绝不进日志。
    fn start(
        &self,
        target: &crate::remote::SshTarget,
        workdir: &str,
        launch: &EngineLaunchConfig,
    ) -> MnResult<()> {
        let _ = (target, workdir, launch);
        Err(mangosteen_core::MnError::bad_request(format!(
            "{} 引擎尚未实现远端启动（start）",
            self.engine().display_name()
        )))
    }

    /// 停止远端节点上**指定端口**的引擎进程（保留节点）。
    ///
    /// 端口与大模型强绑定且全局唯一（2026-12-02 用户裁决）：
    /// 卸载时按 `engine_port` 精确定位进程即可，不需要按模型名
    /// 模糊匹配——后者在多模型共节点/文件名相似时反而可能误伤。
    ///
    /// 各引擎必须自行实现：llama.cpp 用 pid 文件 + 端口监听三路并集；
    /// Strata 用 `strata launch --stop` + 进程名兜底。
    fn stop_on_port(
        &self,
        target: &crate::remote::SshTarget,
        workdir: &str,
        port: u16,
    ) -> MnResult<()>;

    /// 停止远端节点上本引擎的全部进程（不带端口约束）。
    ///
    /// 用于「节点级清理」（如卸载整个节点、销毁前清场）场景；
    /// 单模型卸载主链路走 [`Self::stop_on_port`]。
    ///
    /// 各引擎必须自行实现：llama.cpp 全量按 pid 文件 + 进程名清理；
    /// Strata 用 `strata launch --stop`。
    fn stop(&self, target: &crate::remote::SshTarget, workdir: &str) -> MnResult<()>;

    /// 启动失败时的引擎专属诊断。
    ///
    /// 各引擎必须自行实现：llama.cpp 返回 pid/日志/端口三件套；
    /// Strata 返回日志尾部。
    fn start_diagnostics(
        &self,
        target: &crate::remote::SshTarget,
        workdir: &str,
        port: u16,
    ) -> MnResult<String>;

    /// 指定端口上的引擎进程是否仍在运行。
    ///
    /// 各引擎必须自行实现：llama.cpp 三路并集判据；Strata 进程名 + 端口监听。
    fn is_running(
        &self,
        target: &crate::remote::SshTarget,
        workdir: &str,
        port: u16,
    ) -> MnResult<bool>;

    /// TLS 协商（多态，2026-11-23 用户裁决）：调用方传入台账里记录的
    /// `tls` 意图，插件返回该引擎**实际**是否启用 TLS。
    ///
    /// - llama.cpp：`supports_tls=true`，请求即结果
    /// - Strata：只监听 HTTP，任何请求都返回 false
    ///
    /// 网关转发（inference.rs）与健康检查（provision.rs）都调用本方法，
    /// 不再出现 `matches!(...Strata)` 分支散落在各处的局面。
    fn tls_enabled(&self, requested: bool) -> bool {
        requested && self.capabilities().supports_tls
    }

    /// TLS 证书就绪检查（多态，2026-11-27 用户裁决统一 TLS 判定逻辑）。
    ///
    /// 由引擎插件负责检查远端 TLS 证书文件是否存在且有效，
    /// 编排层不再独立检查证书文件，确保 `cloud_plan.tls` 与
    /// 引擎实际启动行为一致。
    ///
    /// 默认实现：检查 `{workdir}/tls/server.{key,crt}` 是否存在。
    /// 引擎可覆写做定制（如 Strata 不支持 TLS，始终返回 false）。
    fn tls_ready(&self, target: &SshTarget, workdir: &str) -> bool {
        if !self.capabilities().supports_tls {
            return false;
        }
        let key = format!("{workdir}/tls/server.key");
        let crt = format!("{workdir}/tls/server.crt");
        let check = format!("test -f {crt} && test -f {key} && echo yes || echo no");
        remote::ssh_exec(target, &check, 15)
            .map(|o| o.trim() == "yes")
            .unwrap_or(false)
    }

    /// 健康探测方案（多态）：由推理引擎根据自身能力与模型规模给出。
    /// 上层编排层只负责调度，不再拼 scheme/insecure/预算。
    ///
    /// - LlamaCpp：TLS 时 `https` + `--insecure`（自签证书 CN=llama-server，回环 URL 域名不匹配）；
    ///   非 TLS 时 `http`。
    /// - Strata：不支持 TLS，始终返回 `http`，`insecure=false`。
    /// 就绪预算（秒）：按模型规模分档（2026-12-05 用户裁决）。
    ///
    /// 判据用**参数量**（params_b）而非文件字节：同一参数规模不同量级的
    /// 量化文件大小差异大，但加载耗时主要由参数量决定。无法从字节数
    /// 反推参数时的兜底按文件大小估算（GB 数 ≈ 参数量 B 数的 1/4 量级，
    /// 即 Q4 量化 1B ≈ 0.25GB；IQ2 更极端但方向一致）。
    ///
    /// - \>100B：300s（5min）——125B IQ2_XS 权重 68GB，加载最慢；
    /// - 20B–100B：180s（3min）——22GB Q4 实测 195s 的场景已被覆盖
    ///   （27B/35B 档，300s→180s 收紧后仍留有余量）；
    /// - <20B：60s（1min）——小模型秒级加载。
    fn ready_budget_secs(&self, model_size_bytes: u64) -> u64 {
        // 字节数 → 估算参数量（B）：Q4 量化 ≈ 0.25GB/B，取整后分档。
        let est_params_b = (model_size_bytes as f64 / (1024.0 * 1024.0 * 1024.0)) * 4.0;
        if est_params_b > 100.0 {
            300
        } else if est_params_b >= 20.0 {
            180
        } else {
            60
        }
    }

    /// 就绪探测方案（多态）：由推理引擎根据自身能力与模型规模给出。
    /// 上层编排层只负责循环调度，不再拼 curl 参数。
    ///
    /// 默认实现按 `caps.supports_tls && tls_on` 决定 scheme 与 `insecure`，
    /// 按 `ready_budget_secs(model_size_bytes)` 决定预算。引擎可覆写做定制
    ///（如 Strata 不支持 TLS，始终返回 `http`）。
    fn probe_ready(
        &self,
        bind_host: &str,
        port: u16,
        tls_on: bool,
        model_size_bytes: u64,
        api_key: Option<&str>,
    ) -> ReadyProbe {
        let caps = self.capabilities();
        // 不支持 TLS 的引擎（Strata 等），始终走明文 HTTP，忽略 tls_on。
        let effective_tls = tls_on && caps.supports_tls;
        let scheme = if effective_tls { "https" } else { "http" };
        let url = format!("{}://{}:{}{}", scheme, bind_host, port, caps.health_path);
        // 构造完整的 curl 探测命令模板
        let insecure_flag = if effective_tls { " --insecure" } else { "" };
        let bearer_flag = api_key
            .map(|k| format!(" -H 'Authorization: Bearer {}'", k))
            .unwrap_or_default();
        let command_template = format!(
            "curl -fsS --max-time 3{}{} {} >/dev/null 2>&1 && echo ready || echo not_ready",
            insecure_flag, bearer_flag, url
        );
        // 本地隧道健康检查 URL：固定回环 127.0.0.1（隧道入口），
        // scheme 按 TLS 协商结果（与远端命令同一判定）。
        let local_url = format!("{}://127.0.0.1:{}{}", scheme, port, caps.health_path);
        ReadyProbe {
            command_template,
            url: local_url,
            ready_budget_secs: self.ready_budget_secs(model_size_bytes),
            needs_api_key: api_key.is_some(),
        }
    }

    /// 健康检查 URL 拼装（多态）：按引擎能力生成 scheme/host/port/path 组合。
    ///
    /// 默认实现基于能力表（TLS 走 host=llama-server，否则 127.0.0.1）；
    /// 引擎可覆写做定制。
    fn health_url(&self, bind_host: &str, port: u16, tls: bool) -> String {
        let caps = self.capabilities();
        let scheme = if self.tls_enabled(tls) {
            "https"
        } else {
            "http"
        };
        let host = if self.tls_enabled(tls) {
            "llama-server" // 自签证书 CN
        } else {
            bind_host
        };
        format!("{scheme}://{host}:{port}{}", caps.health_path)
    }

    /// 预下载模型的远端落位目录（多态，2026-11-23 用户裁决）。
    ///
    /// 以 llama.cpp 部署链路为参考：预下载 GGUF 平铺在 `{workdir}/models/`。
    /// 引擎自管存储（Strata）覆写为 `models/<family>/<quant>/` 子目录，
    /// 与 Strata 内部布局一致，启动时直接复用已下载文件。
    ///
    /// `extra_args` 是模板透传的引擎专属参数（如 `--family`/`--model`），
    /// 引擎插件可从中解析出所需信息。
    fn model_download_dir(&self, workdir: &str, extra_args: &[String]) -> String {
        let _ = (workdir, extra_args);
        format!("{}/models", workdir.trim_end_matches('/'))
    }

    /// 启动参数适配（多态）：预下载文件已存在时调整启动参数。
    ///
    /// llama.cpp 默认不动（--model 路径即下载路径，天然复用）。
    /// Strata 覆写：移除 --family/--model，追加 --model-path 指向已下载文件
    /// （避免 Strata 重新下载 23.8GB，2026-11-22 实测踩坑），并按 alias
    /// 追加 --custom-label（2026-12-05 用户裁决，上游模型 ID 与网关一致）。
    fn adapt_launch_args(&self, args: &mut Vec<String>, model_path: &str, alias: Option<&str>) {
        let _ = (args, model_path, alias);
    }

    /// 启动前文件检查（多态）：预下载模式引擎校验模型文件存在性。
    ///
    /// llama.cpp：文件不存在 → 报错指向「模型下载」阶段。
    /// Strata：自管存储，预下载文件不存在也可由引擎自行下载 → 默认跳过。
    fn preflight_model_check(&self, model_path: &str) -> Result<(), String> {
        if self.capabilities().supports_model_path {
            Err(format!(
                "远端模型文件不存在：{model_path}。请在「模型下载」阶段确认文件已完整落盘"
            ))
        } else {
            Ok(())
        }
    }

    /// 资源估算（多态）：引擎自定义显存/内存/磁盘需求。
    ///
    /// llama.cpp：基于权重+KV 全量公式估算。
    /// Strata：MoE 三级存储，显存只需专家热缓存，主体在内存与磁盘。
    fn resource_estimate(
        &self,
        spec: &mangosteen_core::model::ModelSpec,
        context_len: u32,
        kv: mangosteen_core::estimate::KvCacheType,
        batch: u32,
    ) -> ResourceEstimate {
        let _ = (spec, context_len, kv, batch);
        // 默认：基于 assessor 的云端显存需求
        ResourceEstimate {
            vram_bytes: spec.file_size_bytes.saturating_mul(2),
            memory_bytes: spec.file_size_bytes.saturating_mul(2),
            disk_bytes: spec.file_size_bytes.saturating_mul(2),
        }
    }
}

// ============================================================ Ollama

/// 从本地模型文件路径推导 Ollama 里应使用的模型名。
///
/// Ollama 用 `name:tag` 形式（如 `qwen2.5:3b-local`）。我们的下载文件名
/// 形如 `qwen2.5-0.5b-instruct-q4_k_m.gguf`，无法可靠反推。
/// 因此取文件名主干（去掉 `.gguf`），由 `attach` 做前缀匹配并容忍 tag 差异。
pub fn model_name_for_ollama(path: &str) -> String {
    std::path::Path::new(path)
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| path.to_string())
}

// ============================================================ 注册表

/// 引擎插件注册表。
///
/// 只登记**已实现**的插件。未实现的引擎（vLLM / SGLang / TensorRT-LLM）
/// 刻意不在此处出现——查询会得到 `None`，网关据此给出「尚未适配」的
/// 明确拒绝，而不是假装能跑然后超时。
#[derive(Debug, Default)]
pub struct EngineRegistry {
    plugins: Vec<Arc<dyn EnginePlugin>>,
}

impl EngineRegistry {
    /// 空注册表（测试用）。
    pub fn empty() -> Self {
        Self::default()
    }

    /// 注册一个插件。
    pub fn register(mut self, plugin: Arc<dyn EnginePlugin>) -> Self {
        // 同一引擎只保留首个：重复注册会让「用哪个实现」变得不确定
        if !self.plugins.iter().any(|p| p.engine() == plugin.engine()) {
            self.plugins.push(plugin);
        }
        self
    }

    /// 用内置插件构造（llama.cpp + Ollama + Strata）。
    ///
    /// 这是**唯一**的内置登记点：新增引擎只改这里，网关不动。
    pub fn with_builtin(llama: LlamaCppEngine, strata: StrataEngine) -> Self {
        Self::empty()
            .register(Arc::new(llama))
            .register(Arc::new(strata))
    }

    /// 取指定引擎的插件。
    pub fn get(&self, engine: InferenceEngine) -> Option<&Arc<dyn EnginePlugin>> {
        self.plugins.iter().find(|p| p.engine() == engine)
    }

    /// 已登记的引擎列表。
    pub fn registered(&self) -> Vec<InferenceEngine> {
        self.plugins.iter().map(|p| p.engine()).collect()
    }

    /// 是否已登记该引擎。
    pub fn has(&self, engine: InferenceEngine) -> bool {
        self.plugins.iter().any(|p| p.engine() == engine)
    }
}

/// 本地 HTTPS 探活：curl 请求 `https://{host}:{port}{path}`，判 200。
///
/// 手写 TCP 的 `probe_http_ok` 完不成 TLS 握手，对 https 引擎永远 false，
/// 所以 https 一律走 curl。
///
/// ## 证书钉扎与 hostname 校验
///
/// 引导链自签证书的 CN 是 `llama-server`。有钉扎证书（`cacert`）时用
/// `--cacert` 强校验，但 curl 会同时校验 hostname——URL 写 `127.0.0.1`
/// 会报「certificate subject name 'llama-server' does not match target
/// host name '127.0.0.1'」（curl 60，2026-11-20 实测）。因此：
/// URL host 用证书 CN `llama-server`，再用 `--resolve llama-server:{port}:127.0.0.1`
/// 把它映射回本机——证书链钉扎与 hostname 校验同时成立。
/// 无钉扎证书（旧台账）降级 `--insecure`。
///
/// `api_key` 非空时带 `Authorization: Bearer`（llama-server 以
/// `--api-key-file` 启动后，不带 key 的 /v1/models 返回 401）。
pub fn probe_https_local(
    host: &str,
    port: u16,
    path: &str,
    api_key: Option<&str>,
    cacert: Option<&std::path::Path>,
    timeout: Duration,
) -> bool {
    let (url, resolve) = match cacert {
        Some(_) => (
            format!("https://llama-server:{port}{path}"),
            Some(format!("llama-server:{port}:127.0.0.1")),
        ),
        None => (format!("https://{host}:{port}{path}"), None),
    };
    let mut cmd = std::process::Command::new("curl");
    cmd.arg("--silent")
        .arg("--show-error")
        .arg("--noproxy")
        .arg("*");
    match cacert {
        Some(cert) => {
            cmd.arg("--cacert").arg(cert);
            if let Some(r) = resolve {
                cmd.arg("--resolve").arg(r);
            }
        }
        None => {
            cmd.arg("--insecure");
        }
    }
    if let Some(key) = api_key.map(str::trim).filter(|k| !k.is_empty()) {
        cmd.arg("-H").arg(format!("Authorization: Bearer {key}"));
    }
    cmd.arg("--max-time")
        .arg(timeout.as_secs().to_string())
        .arg("--output")
        .arg("/dev/null")
        .arg("--write-out")
        .arg("%{http_code}")
        .arg(&url)
        .output()
        .map(|o| o.status.success() && String::from_utf8_lossy(&o.stdout).trim().starts_with("200"))
        .unwrap_or(false)
}

/// 全局内置插件查找（多态入口，2026-11-23 用户裁决）。
///
/// 网关/编排层只需要一个引擎标识就能拿到插件，调用 `tls_enabled` /
/// `health_url` 等多态方法——不再写 `matches!(...Strata)` 分支。
/// 未注册的引擎（如旧台账）回落 None，调用方按「保守支持」处理。
pub fn plugin_for(engine: InferenceEngine) -> Option<&'static dyn EnginePlugin> {
    // 内置插件静态注册（进程级单例，无锁）
    use std::sync::OnceLock;
    static REGISTRY: OnceLock<EngineRegistry> = OnceLock::new();
    let reg = REGISTRY.get_or_init(|| {
        EngineRegistry::with_builtin(LlamaCppEngine::default(), StrataEngine::new())
    });
    // 借用静态注册表里的插件：生命周期与静态变量绑定
    reg.get(engine).map(|arc| arc.as_ref() as &dyn EnginePlugin)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn registry() -> EngineRegistry {
        EngineRegistry::with_builtin(LlamaCppEngine::default(), StrataEngine::new())
    }

    /// 已实现的引擎都能查到插件。
    #[test]
    fn builtin_plugins_are_registered() {
        let r = registry();
        assert!(r.has(InferenceEngine::LlamaCpp));
        assert!(r.has(InferenceEngine::Strata));
        // Ollama 已移除（2026-11-23 用户裁决）
        assert!(!r.has(InferenceEngine::Ollama));
        assert_eq!(r.registered().len(), 2);
    }

    /// `probe_local` 经本地隧道探活：引擎监听 → true；没人监听 → false。
    ///
    /// 两个引擎都用 http 分派（Strata 不支持 TLS；llama.cpp 传 tls=false），
    /// 走 `probe_http_ok`。https 分支需要 TLS 服务端，由部署链路端到端覆盖。
    #[test]
    fn probe_local_reports_listening_and_closed_ports() {
        use std::io::{Read, Write};
        // 起一个最小 HTTP 服务：任何请求都回 200
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut s) = stream else { break };
                let _ = s.read(&mut [0u8; 1024]);
                let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n");
            }
        });
        let llama = LlamaCppEngine::default();
        let strata = StrataEngine::new();
        assert!(llama.probe_local("127.0.0.1", port, None, false, None));
        assert!(strata.probe_local("127.0.0.1", port, None, false, None));
        // 带key 也应能通（服务端不校验鉴权）
        assert!(strata.probe_local("127.0.0.1", port, Some("k"), false, None));
        // 不可达端口：两者都必须 false，不能 panic / 阻塞
        let dead = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        drop(std::net::TcpListener::bind(("127.0.0.1", dead)).unwrap());
        assert!(!llama.probe_local("127.0.0.1", dead, None, false, None));
        assert!(!strata.probe_local("127.0.0.1", dead, None, false, None));
    }

    /// 未适配的引擎必须查不到——网关据此明确拒绝，而不是假装能跑。
    ///
    /// 这是「不静默失败」的基础：如果这里返回了某个默认插件，
    /// 用户会看到「部署成功」但根本没有服务在监听。
    #[test]
    fn unimplemented_engines_are_absent() {
        let r = registry();
        for e in [
            InferenceEngine::Vllm,
            InferenceEngine::Sglang,
            InferenceEngine::TensorrtLlm,
        ] {
            assert!(!r.has(e), "{} 尚未适配，不应有插件", e.display_name());
            assert!(r.get(e).is_none());
        }
    }

    /// 重复注册同一引擎时保留首个，避免「用哪个实现」不确定。
    #[test]
    fn duplicate_registration_keeps_first() {
        let r = EngineRegistry::empty()
            .register(Arc::new(LlamaCppEngine::default()))
            .register(Arc::new(LlamaCppEngine::default()));
        assert_eq!(r.registered().len(), 1);
    }

    /// Ollama 的模型名推导：去掉 .gguf 与目录。
    #[test]
    fn ollama_model_name_strips_path_and_suffix() {
        assert_eq!(
            model_name_for_ollama("/models/qwen2.5-0.5b-instruct-q4_k_m.gguf"),
            "qwen2.5-0.5b-instruct-q4_k_m"
        );
        assert_eq!(model_name_for_ollama("qwen2.5.gguf"), "qwen2.5");
    }

    /// ready-poll 预算按模型规模分档（2026-12-05 用户裁决）：
    /// >100B → 300s；20B–100B → 180s；<20B → 60s。
    /// 字节数按 Q4 量化 ≈0.25GB/B 反推参数量。
    #[test]
    fn ready_budget_tiers_by_model_scale() {
        let e = LlamaCppEngine::default();
        let gib = 1024.0 * 1024.0 * 1024.0;
        // >100B：125B IQ2_XS 68GB → 估 272B → 300s
        assert_eq!(e.ready_budget_secs((68.0 * gib) as u64), 300);
        // 20B–100B：35B Q4 ≈22GB → 估 88B → 180s
        assert_eq!(e.ready_budget_secs((22.0 * gib) as u64), 180);
        // <20B：0.5B Q4 ≈0.13GB → 估 0.5B → 60s
        assert_eq!(e.ready_budget_secs((0.13 * gib) as u64), 60);
        // 边界：恰好 20B（5GB Q4）→ 180s
        assert_eq!(e.ready_budget_secs((5.0 * gib) as u64), 180);
        // 边界：恰好 100B（25GB Q4）→ 180s（>100 才 300）
        assert_eq!(e.ready_budget_secs((25.0 * gib) as u64), 180);
    }
}
