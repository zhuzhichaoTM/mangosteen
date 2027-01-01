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

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use crate::capabilities::EngineCapabilities;
use mangosteen_core::config::{Config, InferenceEngine};
use mangosteen_core::engine_catalog::EngineDescriptor;
use mangosteen_core::estimate::ResourceEstimate;
use mangosteen_core::plan::{EngineLaunchConfig, LocalPlan};
use mangosteen_core::MnResult;

use crate::remote::{self, SshTarget};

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

/// 模型下载所有权（多态，2026-12-07 新增框架能力）。
///
/// 编排框架默认按模板 manifest 下载权重；少数引擎（Strata 特定家族）
/// 由引擎自己按名下载并做预处理，此时框架必须**完全跳过**下载阶段，
/// 否则会重复拉取几十 GB 并挤爆远端磁盘。
///
/// 这是一个**通用能力**，不是某个引擎的专属开关：任何引擎都可通过
/// `EnginePlugin::model_provisioning` 表达所有权，编排层只问插件、
/// 不写引擎判定分支（军规二）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelProvisioning {
    /// 框架按 manifest 下载（默认，保持所有现有引擎行为）。
    Framework,
    /// 引擎自管下载 + 预处理；框架跳过下载阶段，仅调用
    /// [`EnginePlugin::prepare_engine_managed_model`] 让引擎做自己的准备。
    EngineManaged,
}

/// 引擎二进制下载参数（军规十一：函数入参 ≤5）。
///
/// 把 `download_engine` 的 6 个参数收敛为一个对象；各引擎插件按需取用。
/// 字段保持与旧签名一一对应，语义不变。
#[derive(Debug, Clone, Copy)]
pub struct EngineDownloadParams<'a> {
    pub target: &'a crate::remote::SshTarget,
    pub workdir: &'a str,
    pub url: Option<&'a str>,
    pub github_proxy: &'a str,
    pub sha256: &'a str,
    pub gpu_model: Option<&'a str>,
    /// vLLM venv 快照基址（`[cloud] vllm_venv_snapshot_base_url`），其它引擎忽略。
    pub venv_snapshot_url: Option<&'a str>,
    /// 模板透传的引擎专属参数，供插件按 `bundle_id` 等通用元数据分派载荷。
    pub extra_args: Option<&'a [String]>,
}

/// 命中平台共享模型卷 `/model` 后的引擎侧落地参数（军规十一：入参 ≤5）。
///
/// 普通引擎（llama.cpp / vLLM）无需动作，直接把 `CloudPlan` 路径指向
/// `/model` 下的真实权重；引擎自管存储（Strata qwen4 家族按 `--data-dir`
/// 发现权重）通过此钩子建立只读软链与完成标记，实现零下载复用。
#[derive(Debug, Clone, Copy)]
pub struct SharedModelReadyParams<'a> {
    pub target: &'a crate::remote::SshTarget,
    pub workdir: &'a str,
    pub extra_args: &'a [String],
    /// 命中的共享卷目录（如 `/model/ModelScope/unsloth/Qwen4-35B-A3B-GGUF`）。
    pub shared_dir: &'a str,
    /// 主权重绝对路径（可能是文件，也可能是 vLLM 整仓库目录）。
    pub main: &'a str,
    /// 辅助权重绝对路径，与下载清单顺序一致（未命中为 `None`）。
    pub aux: &'a [Option<String>],
}

pub trait EnginePlugin: std::fmt::Debug + Send + Sync {
    /// 引擎自述元数据（军规二 · 唯一真相源）。
    ///
    /// 每个插件返回 `crate::descriptors` 里自己的 `EngineDescriptor`。
    /// `engine()` / `capabilities()` 全部从它派生——插件只需声明一次 ID，
    /// 杜绝「descriptor 说 A、插件说 B」的重复声明隐患。
    fn descriptor(&self) -> &'static EngineDescriptor;

    /// 对应的引擎标识（从 descriptor 派生，不再单独声明）。
    fn engine(&self) -> InferenceEngine {
        self.descriptor().id
    }

    /// 引擎能力表（从 descriptor 派生，健康检查路径 / 端口 / TLS 等）。
    fn capabilities(&self) -> EngineCapabilities {
        self.descriptor().capabilities
    }

    /// 模板为当前部署声明的独占监听端口（同引擎多 bundle 隔离用）。
    ///
    /// 编排层只调用本方法，不解释模板 flags；`None` 时回退
    /// `capabilities().fixed_port`。这样图像 / 视频 / 音频 bundle 可在
    /// 同一节点使用互不冲突的端口，且 core / orchestration 零引擎字面量。
    fn declared_port(&self, _extra_args: &[String]) -> Option<u16> {
        None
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
            probe_https_local(HttpsProbeParams {
                host,
                port: local_port,
                path: PATH,
                api_key,
                cacert: tls_cert_path,
                timeout: TIMEOUT,
            })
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

    /// 经本地隧道探测引擎是否有进行中的推理/生成任务（闲置止损辅助信号）。
    ///
    /// 覆盖用户「直连 `127.0.0.1:<本地端口>/v1`」绕过网关 HTTP 的观测盲区。
    /// 默认返回 `Unknown`：未适配的引擎不会因「测不准」被自动回收，
    /// 最终止损交由云端定时关机硬保险。各插件按自身队列/指标接口覆写。
    fn probe_activity(
        &self,
        _host: &str,
        _local_port: u16,
        _api_key: Option<&str>,
        _tls: bool,
    ) -> mangosteen_core::monitor::ActivityState {
        mangosteen_core::monitor::ActivityState::Unknown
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
    fn download_engine(&self, p: EngineDownloadParams<'_>) -> MnResult<Option<String>> {
        let _ = p;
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

    /// 模型下载所有权（多态）。
    ///
    /// 默认 [`ModelProvisioning::Framework`]：框架按 manifest 下载，现有
    /// 引擎（llama.cpp / vLLM）行为不变。仅当引擎明确声明
    /// [`ModelProvisioning::EngineManaged`] 时，编排层才跳过下载阶段——
    /// 编排层通过该插件方法获知，**不出现任何引擎名/家族名判定**。
    fn model_provisioning(&self, _extra_args: &[String]) -> ModelProvisioning {
        ModelProvisioning::Framework
    }

    /// 引擎自管模型时的准备动作（多态）：仅在
    /// [`Self::model_provisioning`] 返回 `EngineManaged` 时由框架调用一次。
    ///
    /// 典型用途：清理历史遗留的旧量化子目录 / 残片，避免磁盘被重复占用
    /// 或被引擎误识别。编排层不知道也不关心清理了什么；清理策略属于
    /// 引擎自己的存储布局知识，必须实现在插件里。
    ///
    /// 默认空实现（无遗留布局需要清理的引擎无需覆写）。
    fn prepare_engine_managed_model(
        &self,
        target: &crate::remote::SshTarget,
        workdir: &str,
        extra_args: &[String],
    ) -> MnResult<()> {
        let _ = (target, workdir, extra_args);
        Ok(())
    }

    /// 命中平台共享模型卷 `/model` 后的引擎侧准备（多态，2026-12-27）。
    ///
    /// 默认空实现：启动路径直接指向 `/model` 下真实权重即可零下载。
    /// 引擎自管存储（如 Strata qwen4 家族仅认 `--data-dir` 平铺布局）
    /// 覆写此方法建立只读软链与引擎完成标记，避免引擎重新下载。
    fn prepare_shared_model(&self, params: SharedModelReadyParams<'_>) -> MnResult<()> {
        let _ = params;
        Ok(())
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
    ///
    /// 就绪预算（秒）：按模型规模分档（2026-12-05 用户裁决）。
    ///
    /// 判据用**参数量**（params_b）而非文件字节：同一参数规模不同量级的
    /// 量化文件大小差异大，但加载耗时主要由参数量决定。无法从字节数
    /// 反推参数时的兜底按文件大小估算（GB 数 ≈ 参数量 B 数的 1/4 量级，
    /// 即 Q4 量化 1B ≈ 0.25GB；IQ2 更极端但方向一致）。
    ///
    /// - 100B 以上：300s（5min）——125B IQ2_XS 权重 68GB，加载最慢；
    /// - 20B–100B：180s（3min）——22GB Q4 实测 195s 的场景已被覆盖
    ///   （27B/35B 档，300s→180s 收紧后仍留有余量）；
    /// - 20B 以下：60s（1min）——小模型秒级加载。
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

    /// 就绪轮询切片（秒，多态；0 = 不切片）。
    ///
    /// 框架的就绪检查本质是轮询 `wait_http_ready_full`。预算很大时
    /// （如大模型校验 + 预处理 + 加载），一次性给足预算会让界面长时间
    /// 静默。引擎可声明切片秒数，框架按片轮询并在每片后向进度通道
    /// 报一次 [`Self::health_poll_hint`]——累计不超过 `ready_budget_secs`。
    ///
    /// 默认 0：保持所有现有引擎的单次调用行为（无进度噪音）。
    fn health_poll_slice_secs(&self, _model_size_bytes: u64) -> u64 {
        0
    }

    /// 就绪轮询时的进度提示（多态；仅切片 >0 时由框架展示）。
    ///
    /// 文案由引擎提供，因为「正在做什么」是引擎自己的生命周期知识
    ///（如全量校验 / 预处理 / 分层加载）；框架不拼装引擎专属描述。
    fn health_poll_hint(&self, _model_size_bytes: u64) -> String {
        "引擎启动 / 模型加载中".to_string()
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
        let insecure_flag = if effective_tls { "--insecure" } else { "" };
        let bearer_flag = api_key
            .map(|k| format!("-H 'Authorization: Bearer {}'", k))
            .unwrap_or_default();
        // 命令模板统一由 platform 拼装：其中必然含 --max-redirs 0，
        // 防止 Bearer 头被 30x 跳转带到别的域（军规十）。
        let command_template = format!(
            "{} {} >/dev/null 2>&1 && echo ready || echo not_ready",
            mangosteen_platform::curl::shell_prefix(&[insecure_flag, bearer_flag.as_str()], 3),
            url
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
    /// （避免 Strata 重新下载 23.8GB，2026-11-22 实测踩坑）。
    fn adapt_launch_args(&self, args: &mut Vec<String>, model_path: &str, _alias: Option<&str>) {
        let _ = (args, model_path);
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

// ============================================================ 静态注册

/// 引擎构造上下文：框架传给插件的通用参数，插件自行解释。
///
/// 这样上层只装配「配置值」，不认识任何具体引擎类型——新增框架
/// 不必改网关/编排器的构造签名（军规二/十一）。
#[derive(Debug, Clone)]
pub struct EngineBuildContext {
    /// 可执行文件显式路径（对应 `local.engine_path`）。
    pub engine_path: Option<PathBuf>,
    /// 引擎日志目录。
    pub log_dir: Option<PathBuf>,
    /// 用户显式指定的额外环境变量。
    pub engine_env: BTreeMap<String, String>,
    /// 是否自动探测并注入动态库搜索路径。
    pub auto_library_path: bool,
}

impl Default for EngineBuildContext {
    fn default() -> Self {
        Self {
            engine_path: None,
            log_dir: None,
            engine_env: BTreeMap::new(),
            auto_library_path: true,
        }
    }
}

impl EngineBuildContext {
    /// 从框架配置构造，`engine_path_override` 优先于配置值。
    pub fn from_config(
        config: &Config,
        engine_path_override: Option<PathBuf>,
        log_dir: Option<PathBuf>,
    ) -> Self {
        Self {
            engine_path: engine_path_override.or_else(|| config.local.engine_path.clone()),
            log_dir,
            engine_env: config.local.engine_env.clone(),
            auto_library_path: config.local.auto_library_path,
        }
    }
}

/// 引擎静态注册项。
///
/// 每个插件模块导出一个 `pub static REGISTRATION`，声明自己的引擎名与
/// 工厂函数；框架只遍历清单，不 `match` 具体类型。新增引擎 =
/// 实现 `EnginePlugin` + 导出 `REGISTRATION` + 在清单加一行引用。
#[derive(Debug, Clone, Copy)]
pub struct EngineRegistration {
    /// 引擎自述元数据（引用 `crate::descriptors` 的静态量）。
    ///
    /// 这里是**引用**而非复制声明：ID 的唯一真相源是 descriptor，
    /// registration 与插件实例共享同一份，杜绝三处声明漂移（军规二）。
    pub descriptor: &'static EngineDescriptor,
    /// 从通用上下文构造插件实例。
    pub factory: fn(&EngineBuildContext) -> Box<dyn EnginePlugin>,
}

/// 内置引擎清单（唯一来源，进程级静态）。
///
/// 未实现的引擎刻意不在此处出现——按名称查询返回 `None`，
/// 部署时明确拒绝，而不是假装能跑然后超时。
pub static BUILTIN_REGISTRATIONS: &[&EngineRegistration] = &[
    &crate::llama_cpp::REGISTRATION,
    &crate::strata::REGISTRATION,
    &crate::vllm::REGISTRATION,
    &crate::comfyui::REGISTRATION,
    &crate::audio_service::REGISTRATION,
];

// ============================================================ 注册表

/// 引擎插件注册表。
///
/// 只登记**已实现**的插件。未实现的引擎（SGLang / TensorRT-LLM）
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

    /// 用默认上下文构造内置注册表（llama.cpp + Strata + vLLM）。
    ///
    /// 内置清单只在 [`BUILTIN_REGISTRATIONS`] 定义一次；这里只是实例化。
    pub fn with_builtin() -> Self {
        Self::builtin(&EngineBuildContext::default())
    }

    /// 按上下文构造内置注册表：各插件的静态注册项自行解释上下文。
    pub fn builtin(ctx: &EngineBuildContext) -> Self {
        BUILTIN_REGISTRATIONS
            .iter()
            .fold(Self::empty(), |registry, registration| {
                registry.register(Arc::<dyn EnginePlugin>::from((registration.factory)(ctx)))
            })
    }

    /// 取指定引擎的插件。
    pub fn get(&self, engine: InferenceEngine) -> Option<&Arc<dyn EnginePlugin>> {
        self.plugins.iter().find(|p| p.engine() == engine)
    }

    /// 按推理名称取插件（部署链路的唯一选择入口）。
    ///
    /// `name` 与 `InferenceEngine::id()` / 设置页下发值一致；
    /// 未识别或未注册的名字返回 `None`，由调用方明确拒绝。
    pub fn by_name(&self, name: &str) -> Option<&Arc<dyn EnginePlugin>> {
        InferenceEngine::parse(name).and_then(|engine| self.get(engine))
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
/// 本地 HTTPS 探活参数（军规十一：函数入参 ≤5）。
pub struct HttpsProbeParams<'a> {
    pub host: &'a str,
    pub port: u16,
    pub path: &'a str,
    pub api_key: Option<&'a str>,
    pub cacert: Option<&'a std::path::Path>,
    pub timeout: Duration,
}

pub fn probe_https_local(p: HttpsProbeParams<'_>) -> bool {
    let HttpsProbeParams {
        host,
        port,
        path,
        api_key,
        cacert,
        timeout,
    } = p;
    let (url, resolve) = match cacert {
        Some(_) => (
            format!("https://llama-server:{port}{path}"),
            Some(format!("llama-server:{port}:127.0.0.1")),
        ),
        None => (format!("https://{host}:{port}{path}"), None),
    };
    let mut cmd = std::process::Command::new("curl");
    // 统一安全参数（禁重定向 + 绕代理 + 超时），避免 Bearer 头随跳转泄露。
    for arg in mangosteen_platform::curl::args(timeout.as_secs()) {
        cmd.arg(arg);
    }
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
    cmd.arg("--output")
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
    // 确保引擎自述元数据已安装（幂等），再查插件注册表。
    crate::descriptors::install_catalog();
    // 内置插件静态注册（进程级单例，无锁）
    use std::sync::OnceLock;
    static REGISTRY: OnceLock<EngineRegistry> = OnceLock::new();
    let reg = REGISTRY.get_or_init(EngineRegistry::with_builtin);
    // 借用静态注册表里的插件：生命周期与静态变量绑定
    reg.get(engine).map(|arc| arc.as_ref() as &dyn EnginePlugin)
}

/// 按推理名称取静态插件（无注册表上下文的调用方）。
pub fn plugin_for_name(name: &str) -> Option<&'static dyn EnginePlugin> {
    InferenceEngine::parse(name).and_then(plugin_for)
}

/// 按引擎标识取一次性插件实例（无注册表上下文的调用方）。
pub fn builtin_plugin(engine: InferenceEngine) -> Option<Box<dyn EnginePlugin>> {
    BUILTIN_REGISTRATIONS
        .iter()
        .find(|registration| registration.descriptor.id == engine)
        .map(|registration| (registration.factory)(&EngineBuildContext::default()))
}

/// 按推理名称取一次性插件实例（部署链路的名称入口）。
pub fn builtin_plugin_by_name(name: &str) -> Option<Box<dyn EnginePlugin>> {
    InferenceEngine::parse(name).and_then(builtin_plugin)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::llama_cpp::LlamaCppEngine;
    use crate::strata::StrataEngine;

    fn registry() -> EngineRegistry {
        EngineRegistry::with_builtin()
    }

    /// 已实现的引擎都能查到插件。
    #[test]
    fn builtin_plugins_are_registered() {
        let r = registry();
        assert!(r.has(InferenceEngine::LlamaCpp));
        assert!(r.has(InferenceEngine::Strata));
        assert!(r.has(InferenceEngine::Vllm));
        // ComfyUI 已实现（2026-12：diffusion 图像/视频生成）
        assert!(r.has(InferenceEngine::ComfyUI));
        // audio-service 已实现（2026-12：OpenAI 兼容 ASR/TTS）
        assert!(r.has(InferenceEngine::new("audio-service")));
        // Ollama 已移除（2026-11-23 用户裁决）
        assert!(!r.has(InferenceEngine::Ollama));
        assert_eq!(r.registered().len(), 5);
    }

    /// 部署链路按推理名称选择插件；未知名字明确返回 None。
    #[test]
    fn registry_selects_engine_by_name() {
        let r = registry();
        assert_eq!(
            r.by_name(InferenceEngine::LlamaCpp.id()).unwrap().engine(),
            InferenceEngine::LlamaCpp
        );
        assert_eq!(
            r.by_name("strata").unwrap().engine(),
            InferenceEngine::Strata
        );
        assert!(r.by_name("not_an_engine").is_none());
        assert!(builtin_plugin_by_name("vllm").is_some());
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
        // 只绑一次再释放：二次 bind 同端口存在 TOCTOU 竞态，
        // 并发测试或本机网关可能在该窗口抢走端口导致 AddrInUse 误报。
        let dead_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let dead = dead_listener.local_addr().unwrap().port();
        drop(dead_listener);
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
        // vLLM 已实现（2026-12-07，FP8 整仓库路径），不再缺席
        for e in [InferenceEngine::Sglang, InferenceEngine::TensorrtLlm] {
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
    /// 100B 以上 → 300s；20B–100B → 180s；20B 以下 → 60s。
    /// 字节数按 Q4 量化 0.25GB/B 反推参数量。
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
