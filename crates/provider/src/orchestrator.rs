//! 云端算力编排器：多云实例的统一生命周期管理。
//!
//! 归属：**算力执行层 · 云端算力链路**。
//!
//! ## 职责
//!
//! 把「在云端跑起一个 llama.cpp 推理服务」这件事，从「选节点、建实例、等启动、
//! 建隧道、等引擎就绪」这一串步骤收敛成一个方法调用：
//!
//! ```text
//! provision(约束) →
//!   1. 遍历各驱动 list_available_specs   收集候选
//!   2. 探测各服务商延迟
//!   3. NodeSelector 打分排序 → 最优候选
//!   4. create → 轮询至 Created → start → 轮询至 Running
//!   5. 建 SSH 隧道到实例内的引擎端口
//!   6. 返回 (Instance, Tunnel, local_url)
//! ```
//!
//! ## 失败处理原则
//!
//! 任何一步失败都要**回滚已创建的云资源**（销毁实例、关隧道），
//! 否则用户会被持续计费。这是本模块最重要的不变量：
//! `provision` 返回 `Err` 时，云端不应残留任何由本次调用创建的资源。
//! 若回滚本身也失败，必须把「残留实例 ID」写进错误消息，让用户能手工清理。

use std::time::{Duration, Instant};

use mangosteen_core::cloud::{AvailableSpec, DriverRegistry, Instance, InstanceState};
use mangosteen_core::net::TunnelSpec;
use mangosteen_core::plan::CloudPlan;
use mangosteen_core::policy::{NodeSelector, ScoredCandidate, SelectionConstraints};
use mangosteen_core::{MnError, MnResult};

use super::compshare::retcode::codes as vendor_codes;
use super::net::TunnelManager;

/// 候选快照：`(候选规格, 各服务商探测到的延迟毫秒)`。
///
/// 单独成别名而非内联元组：`collect_candidates` 与 `rank` 之间传递的是
/// **同一次采集**的结果，两处写法分叉过一次（一边 `Vec` 一边 `HashMap`
/// 顺序颠倒），别名把形状钉死。
pub type CandidateSnapshot = (
    Vec<(String, AvailableSpec)>,
    std::collections::HashMap<String, u32>,
);

/// `pick` 的三元返回：`(最优, 全部排序结果, 原始候选)`。
pub type PickResult = (
    ScoredCandidate,
    Vec<ScoredCandidate>,
    Vec<(String, AvailableSpec)>,
);

/// 待尝试创建的候选（只保留创建所需的三项）。
///
/// 刻意不用 `ScoredCandidate` 也不用 `AvailableSpec`：前者带着四维分数
/// （创建时毫无用处），后者带着一整套规格详情（创建只需要 `spec_id`）。
/// 只保留「谁家、哪个规格、多少钱」能让「按价格顺序重试」的意图一眼看清。
#[derive(Debug, Clone)]
struct CreateCandidate {
    provider: String,
    spec_id: String,
    region: String,
    price: f64,
}

impl CreateCandidate {
    /// 日志标签：`provider · spec_id [region]（¥x.xxx/h）`。
    ///
    /// 带上价格与地域是刻意的——排障时最常问的就是「它为什么先试这个贵的」
    /// 以及「创建打到了哪个可用区」，都直接印在日志里。
    fn label(&self) -> String {
        let region = if self.region.trim().is_empty() {
            String::new()
        } else {
            format!(" [{}]", self.region)
        };
        format!(
            "{} · {}{}（¥{:.3}/h）",
            self.provider, self.spec_id, region, self.price
        )
    }
}

/// 引擎包幂等预下载钩子类型（编排层注入，见
/// `mangosteen_orchestration::engine_ops::engine_pre_download_hook`）。
///
/// 参数：`(SSH target, 远端工作目录, 引擎标识, GPU 型号)`。
pub type EnginePreDownloadHook = std::sync::Arc<
    dyn Fn(
            &mangosteen_platform::remote::SshTarget,
            &str,
            Option<mangosteen_core::config::InferenceEngine>,
            Option<&str>,
        ) -> MnResult<()>
        + Send
        + Sync,
>;

/// 编排配置。
///
/// `Debug` 手动实现：`engine_pre_download` 是函数指针（不可 Debug）。
#[derive(Clone)]
pub struct OrchestratorConfig {
    /// 实例创建超时
    pub provision_timeout: Duration,
    /// 实例启动超时（从 start 到 Running）
    pub start_timeout: Duration,
    /// 隧道建立超时
    pub tunnel_timeout: Duration,
    /// 轮询间隔
    pub poll_interval: Duration,
    /// 实例 root 登录密码（仅用于隧道认证，不用于重置密码）。
    ///
    /// 云端实例密码由厂商 API 返回，本字段仅用于厂商不返回密码时的兜底。
    /// 不会调用 `reset_root_password` API。
    pub ssh_password: Option<String>,
    /// 云端工作目录（模型、二进制、日志都放这儿）
    pub remote_workdir: String,
    /// llama.cpp 预编译包下载地址（裸 GitHub URL，不带代理前缀）
    pub llama_server_url: String,
    /// GitHub 代理池（分号分隔，2026-11-19 用户裁决）：下载时依次拼接
    /// `llama_server_url` 轮询，任一成功即停。空串 = 直连。
    pub github_proxy: String,
    /// llama 包 SHA256（P0-1，2026-11-19）：下载后强校验。空串 = 跳过。
    pub llama_server_sha256: String,
    /// 引擎包幂等预下载钩子（2026-12-07 provider/engine 职责归位）。
    ///
    /// 引导链 4d-4 的「引擎包预下载」属引擎执行职责：provider 不依赖
    /// engine crate，由编排层注入本钩子（见
    /// `mangosteen_orchestration::engine_ops::engine_pre_download_hook`）。
    /// `None` = 跳过预下载（node-config 阶段仍会下载，行为兜底不变）。
    pub engine_pre_download: Option<EnginePreDownloadHook>,
    /// 引擎二进制下载/安装地址表：key = `InferenceEngine::id()`。
    ///
    /// 引擎准备（`install_engine` → plugin.ensure_engine）从这里取 URL，
    /// 缺条目 = 该引擎要求镜像/节点预装。新增引擎只加表项，不改函数。
    pub engine_urls: std::collections::BTreeMap<String, String>,
    /// 普通 deploy 时自动优先复用满足硬约束的已有停机/运行实例（默认 true）。
    pub auto_reuse_stopped_instance: bool,
}

impl Default for OrchestratorConfig {
    fn default() -> Self {
        Self {
            provision_timeout: Duration::from_secs(600),
            start_timeout: Duration::from_secs(300),
            tunnel_timeout: Duration::from_secs(30),
            poll_interval: Duration::from_secs(2),
            ssh_password: None,
            remote_workdir: "/home/deploy/mangosteen".to_string(),
            llama_server_url: String::new(),
            github_proxy: String::new(),
            llama_server_sha256: String::new(),
            engine_urls: std::collections::BTreeMap::new(),
            engine_pre_download: None,
            auto_reuse_stopped_instance: true,
        }
    }
}

impl std::fmt::Debug for OrchestratorConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OrchestratorConfig")
            .field("provision_timeout", &self.provision_timeout)
            .field("start_timeout", &self.start_timeout)
            .field("tunnel_timeout", &self.tunnel_timeout)
            .field("poll_interval", &self.poll_interval)
            .field("ssh_password", &self.ssh_password)
            .field("remote_workdir", &self.remote_workdir)
            .field("llama_server_url", &self.llama_server_url)
            .field("github_proxy", &self.github_proxy)
            .field("llama_server_sha256", &self.llama_server_sha256)
            .field("engine_urls", &self.engine_urls)
            .field("engine_pre_download", &self.engine_pre_download.is_some())
            .field(
                "auto_reuse_stopped_instance",
                &self.auto_reuse_stopped_instance,
            )
            .finish()
    }
}

impl OrchestratorConfig {
    /// 取引擎的安装/下载地址（未登记返回 None）。
    pub fn engine_url(&self, engine: mangosteen_core::config::InferenceEngine) -> Option<&str> {
        self.engine_urls
            .get(engine.id())
            .map(String::as_str)
            .filter(|u| !u.trim().is_empty())
    }
}

/// 云端编排器。
pub struct CloudOrchestrator {
    registry: DriverRegistry,
    selector: NodeSelector,
    /// 云端隧道表。
    ///
    /// 内部锁：部署长操作（创建实例、等开机、下载权重）绝不能在整段时间
    /// 里独占上层网关锁，否则 `/api/status` 等管理接口全部排队阻塞、UI
    /// 一直显示「连接中」。把它下沉为细粒度锁后，编排器方法一律 `&self`。
    tunnels: std::sync::Mutex<TunnelManager>,
    config: OrchestratorConfig,
}

include!("orchestrator_impl.rs");
include!("orchestrator_ssh.rs");
include!("orchestrator_node.rs");
include!("orchestrator_lifecycle.rs");
include!("orchestrator_retry.rs");

#[cfg(test)]
#[path = "orchestrator_tests.rs"]
mod tests;
