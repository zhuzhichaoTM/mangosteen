//! 配置模型：配置驱动原则的唯一载体。
//!
//! 归属：**基础能力层 · 配置管理模块**。
//!
//! ## 约束
//!
//! 1. **服务商列表、调度策略、硬件参数全部配置化**，改配置不需要重新编译。
//! 2. 模型字段全部用 `snake_case`，与 TOML 书写习惯一致。
//! 3. 每个字段都提供默认值（`serde(default)`），缺失即取默认，
//!    保证旧版配置在新版本下仍可加载（向前兼容）。
//! 4. 密钥字段单独用 [`SecretRef`] 表达，支持「内联值 / 环境变量 / 文件」三种来源，
//!    避免把明文密钥写进版本控制。
//!
//! ## 配置文件的搜索顺序
//!
//! 由 [`ConfigPaths`] 定义（平台差异在 `mangosteen-platform` 中收敛）。
//! 优先级从高到低：`--config` 显式指定 → 环境变量 → 用户配置目录 → 内置默认。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{MnError, MnResult};
use crate::estimate::KvCacheType;
use crate::policy::{ScoreWeights, SelectionStrategy};

/// 密钥引用。三种来源互斥，按顺序解析。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SecretRef {
    /// 直接内联（**不推荐**，仅用于本地临时调试）
    Inline(String),
    /// 从环境变量读取
    Env(String),
    /// 从文件读取（文件中为单行密钥，自动 trim）
    File(PathBuf),
    /// 无密钥（部分服务商的本地 mock / 免费额度）
    #[default]
    None,
}

impl SecretRef {
    /// 解析出实际密钥值。
    ///
    /// * `env_lookup` 允许测试注入假的环境变量读取器；
    /// * 生产代码传 `|k| std::env::var(k).ok()`。
    pub fn resolve<F>(&self, env_lookup: F) -> MnResult<String>
    where
        F: Fn(&str) -> Option<String>,
    {
        match self {
            SecretRef::Inline(v) => {
                if v.is_empty() {
                    Err(MnError::config("secret", "内联密钥为空"))
                } else {
                    Ok(v.clone())
                }
            }
            SecretRef::Env(key) => env_lookup(key).ok_or_else(|| {
                MnError::config("secret.env", format!("环境变量 `{key}` 未设置或非 UTF-8"))
            }),
            SecretRef::File(path) => {
                let content = std::fs::read_to_string(path)
                    .map_err(|e| MnError::io(format!("读取密钥文件 {}", path.display()), &e))?;
                let trimmed = content.trim().to_string();
                if trimmed.is_empty() {
                    Err(MnError::config(
                        "secret.file",
                        format!("密钥文件 {} 内容为空", path.display()),
                    ))
                } else {
                    Ok(trimmed)
                }
            }
            SecretRef::None => Ok(String::new()),
        }
    }

    /// 是否为「无密钥」。
    pub fn is_none(&self) -> bool {
        matches!(self, SecretRef::None)
    }

    /// 展示用的脱敏形式（用于 `mangosteen config show`）。
    pub fn redacted(&self) -> String {
        match self {
            SecretRef::Inline(_) => "<inline:***redacted***>".to_string(),
            SecretRef::Env(k) => format!("${{{k}}}"),
            SecretRef::File(p) => format!("file:{}", p.display()),
            SecretRef::None => "<none>".to_string(),
        }
    }
}

/// 单个云服务商配置。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProviderConfig {
    /// 驱动名（对应已编译进二进制的驱动实现）
    pub driver: String,
    /// 是否启用
    #[serde(default = "yes")]
    pub enabled: bool,
    /// 展示名（覆盖驱动默认）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    /// 密钥。None 时生成配置里省略——由 `mangosteen cloud key <厂商>`
    /// 命令写入（加密存储），不需要用户手写。
    #[serde(default, skip_serializing_if = "SecretRef::is_none")]
    pub secret: SecretRef,
    /// 驱动专属参数。<b>不参与上层逻辑</b>，由驱动自行解释。
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub options: BTreeMap<String, String>,
    /// 该服务商的相对权重系数，用于在同分时微调偏好（1.0 为中性）
    #[serde(default = "one")]
    pub priority: f64,
    /// 驱动 profile 覆盖。
    ///
    /// 用于两种情况：
    /// 1. 厂商 API 改版后修正端点/字段，**不必等新版本发布**；
    /// 2. 接入未内置的服务商（此时 `driver` 也需相应填写）。
    ///
    /// 类型为自由 JSON 对象，由云端链路反序列化为 `RestDriverProfile`，
    /// 从而让本 crate 不依赖云端层（保持分层干净）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<serde_json::Value>,
}

fn yes() -> bool {
    true
}

fn one() -> f64 {
    1.0
}

impl ProviderConfig {
    /// 校验配置项。
    pub fn validate(&self, key: &str) -> MnResult<()> {
        if self.driver.trim().is_empty() {
            return Err(MnError::config(
                format!("providers.{key}.driver"),
                "driver 不能为空",
            ));
        }
        if !self.priority.is_finite() || self.priority < 0.0 {
            return Err(MnError::config(
                format!("providers.{key}.priority"),
                "priority 必须为非负有限数",
            ));
        }
        Ok(())
    }
}

/// 云端通用配置（与具体服务商无关）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CloudConfig {
    /// 自定义节点 root 登录密码（云端实例由厂商 API 返回，不使用本字段）。
    ///
    /// 云端实例通过厂商 API (`DescribeCompShareInstance`) 返回密码，
    /// 本字段仅用于自定义节点的首次 SSH 免密配置。
    ///
    /// ## 安全
    ///
    /// 这是明文密码，**不要**直接写在配置里。用引用形式：
    ///
    /// ```toml
    /// [cloud]
    /// ssh_password = { file = "/path/to/pw" }    # 文件内容为单行密码
    /// # 或
    /// ssh_password = { env = "MN_NODE_SSH_PASSWORD" }
    /// ```
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh_password: Option<SecretRef>,
    /// 云端工作目录：模型、llama-server、日志都放在这里。
    #[serde(default = "default_remote_workdir")]
    pub remote_workdir: String,
    /// Hugging Face 下载令牌，仅用于远端 aria2c/curl 请求。
    /// 使用环境变量或文件引用，不在配置中保存明文令牌。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hf_token: Option<SecretRef>,
    /// llama.cpp 预编译包下载地址（裸 GitHub URL，不带代理前缀）。
    ///
    /// 远端没有 `llama-server` 时会下载这个包并解压。实际下载 URL 由
    /// `github_proxy` 的代理与它拼接轮询（见 `github_proxy` 字段）。
    #[serde(default = "default_llama_server_url")]
    pub llama_server_url: String,
    /// llama 包 SHA256 校验值（P0-1 供应链防线，2026-11-19）。
    ///
    /// 下载完成后远端 `sha256sum -c` 强校验——代理池 + aria2c
    /// `--check-certificate=false` 下，哈希是唯一防投毒防线。留空跳过
    /// （不推荐）。当前默认值 = v0.1.0 llama-cpp-bin-linux-x86_64.tar.gz
    /// 官方哈希（637481848 bytes）。
    #[serde(default = "default_llama_server_sha256")]
    pub llama_server_sha256: String,
    /// GitHub 代理池（2026-11-19 用户裁决）：分号分隔的代理前缀列表。
    ///
    /// 下载 `llama_server_url`（裸 GitHub URL）时依次拼接每个代理轮询
    /// 尝试，任一成功即停。示例（config.toml）：
    ///
    /// ```toml
    /// github_proxy = "https://ghfast.top/;https://shturl.cc//;https://gh.llkk.cc/"
    /// ```
    ///
    /// 留空则直连（不经代理）。
    #[serde(default = "default_github_proxy")]
    pub github_proxy: String,
    /// 云端 llama-server 的监听地址（safety 分支，改动点 1）。
    ///
    /// **安全默认 `127.0.0.1`**：服务只绑回环，公网不可达，访问经 SSH
    /// 隧道转发。需要直接对外暴露时显式改为 `"0.0.0.0"`，并自行确保
    /// API Key 鉴权与安全组限制就位（编排层会打印 safety-warn 提示）。
    #[serde(default = "default_bind_host")]
    pub bind_host: String,
    /// 上游 llama-server 的固定 API Key（safety 分支，改动点 2）。
    ///
    /// 优先级：本配置 → 台账已定钥（同一次部署复用）→ 随机生成。
    /// 支持引用形式（明文不落配置）：
    ///
    /// ```toml
    /// [cloud]
    /// api_key = { file = "/path/to/key" }   # 文件内容为单行 key
    /// # 或
    /// api_key = { env = "MN_CLOUD_API_KEY" }
    /// ```
    ///
    /// 不配置时行为不变：部署计划阶段随机生成并持久化台账，重启/恢复
    /// 路径复用同一把 key（不会每次启动换新钥导致网关 400）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key: Option<SecretRef>,
    /// stop 时是否保留模型密文与密钥（2026-11-21 安全加固）。
    ///
    /// - `true`（默认）：stop 保留 `.enc` + `.model_key`，二次部署跳过
    ///   16GB 下载（18min → 2min）。适合开发/测试频繁 stop+deploy。
    /// - `false`：stop 时 shred 密文与密钥，满足高安全/合规场景
    ///   （生产环境长期不用、多租户共享、等保审计）。
    #[serde(default = "default_keep_ciphertext")]
    pub stop_keep_ciphertext: bool,
    /// Strata 引擎安装脚本 URL（`[cloud] strata_install_url`）。
    ///
    /// 为空 = 要求镜像/节点预装 strata（`strata` 在 PATH 或
    /// `{workdir}/bin/strata` 可执行）。配置后节点缺引擎时由
    /// device 层插件自动下载安装——引擎版本演进不改 mangosteen。
    ///
    /// 默认官方地址；国内节点可换镜像（如 `https://ghfast.top/https://github.com/...`）。
    #[serde(default = "default_strata_install_url")]
    pub strata_install_url: String,
    /// Strata 发布目录（`[cloud] strata_feed`），传给官方安装器的
    /// `STRATA_FEED`（默认官方 GitHub Releases）。国内节点可填镜像代理，
    /// 如 `https://ghfast.top/https://github.com/Niko1221/Strata/releases/latest/download`。
    #[serde(default)]
    pub strata_feed: String,
}

fn default_strata_install_url() -> String {
    "https://github.com/Niko1221/Strata/releases/latest/download/install.sh".to_string()
}

impl CloudConfig {
    /// 引擎安装/下载地址（key = `InferenceEngine::id()`）。
    ///
    /// llama.cpp 复用既有 `llama_server_url`；Strata 空值回落官方安装脚本
    /// （自动安装）；其它引擎返回 None = 要求节点/镜像预装。
    pub fn engine_install_url(
        &self,
        engine: crate::config::InferenceEngine,
    ) -> Option<String> {
        self.engine_install_url_for_gpu(engine, None)
    }

    /// 引擎安装/下载地址（GPU 型号感知，2026-11-25 用户裁决）。
    ///
    /// llama.cpp 默认 CUDA 13.2 全 NVIDIA 卡包；P40/V100S 老卡回落
    /// `lllama-cpp-bin-linux-x86_64.tar.gz`（CUDA 13.2 包不兼容）。
    /// `gpu_model=None`（旧调用路径）时按默认包处理。
    pub fn engine_install_url_for_gpu(
        &self,
        engine: crate::config::InferenceEngine,
        gpu_model: Option<&str>,
    ) -> Option<String> {
        match engine {
            crate::config::InferenceEngine::LlamaCpp => {
                if gpu_model.is_some_and(crate::config::is_legacy_gpu) {
                    Some(LLAMA_SERVER_URL_LEGACY_GPU.to_string())
                } else {
                    Some(self.llama_server_url.clone())
                        .filter(|u| !u.trim().is_empty())
                }
            }
            crate::config::InferenceEngine::Strata => {
                let configured = self.strata_install_url.trim();
                if configured.is_empty() {
                    Some(default_strata_install_url())
                } else {
                    Some(configured.to_string())
                }
            }
            _ => None,
        }
    }

    /// 引擎二进制下载地址表（key = `InferenceEngine::id()`）。
    ///
    /// 供 provider 的 `OrchestratorConfig` 构造。新增引擎：
    /// 在此登记一条（key 用 `id()`，value 从对应配置字段取）。
    pub fn engine_urls(&self) -> std::collections::BTreeMap<String, String> {
        use crate::config::InferenceEngine;
        let mut m = std::collections::BTreeMap::new();
        for e in InferenceEngine::all() {
            if let Some(url) = self.engine_install_url(*e) {
                m.insert(e.id().to_string(), url);
            }
        }
        m
    }
}

fn default_bind_host() -> String {
    "127.0.0.1".to_string()
}

fn default_remote_workdir() -> String {
    // deploy 用户家目录（2026-11-17 裁决）：mangosteen 全链路以 deploy
    // 身份密钥认证操作，workdir 必须落在 deploy 可写的家目录下。
    "/home/deploy/mangosteen".to_string()
}

fn default_llama_server_url() -> String {
    // 默认 CUDA 13.2 全 NVIDIA 卡版本（2026-11-25 用户更新）；
    // P40/V100S 老卡由 configure_node 按 GPU 型号切换到
    // lllama-cpp-bin-linux-x86_64.tar.gz（见 engine_install_url_for_gpu）。
    "https://github.com/zhuzhichaoTM/mangosteen/releases/download/v0.1.0/llama-server-cuda-13.2-allnvidia.tar.gz".to_string()
}

/// P40/V100S 老 GPU 专用 llama.cpp 包（CUDA 13.2 包不支持这些卡，
/// 2026-11-25 用户裁决）。
pub const LLAMA_SERVER_URL_LEGACY_GPU: &str =
    "https://github.com/zhuzhichaoTM/mangosteen/releases/download/v0.1.0/lllama-cpp-bin-linux-x86_64.tar.gz";

/// 旧版 llama.cpp 包（lllama-cpp-bin-linux-x86_64.tar.gz）SHA256，
/// 供 P40/V100S 老卡使用（2026-11-26 用户提供）。
pub const LLAMA_SERVER_SHA256_LEGACY_GPU: &str =
    "d1a8e2ca57f818f5e9523badb73242e8c4444e27860931d0a391fcbb83e9f195";

fn default_llama_server_sha256() -> String {
    // llama-server-cuda-13.2-allnvidia.tar.gz SHA256（2026-11-26 用户提供）
    "01f568debed94033fce608ec1875b722993069ecf569801225d228639cdedb86".to_string()
}

/// 需要回退旧版 llama.cpp 包的老 GPU 型号（CUDA 13.2 包不兼容）。
pub fn is_legacy_gpu(gpu_model: &str) -> bool {
    let m = gpu_model.to_ascii_lowercase();
    m.contains("p40") || m.contains("v100s")
}

fn default_github_proxy() -> String {
    "https://ghfast.top/;https://shturl.cc//;https://gh.llkk.cc/".to_string()
}

fn default_keep_ciphertext() -> bool {
    true
}

impl Default for CloudConfig {
    fn default() -> Self {
        Self {
            ssh_password: None,
            remote_workdir: default_remote_workdir(),
            hf_token: None,
            llama_server_url: default_llama_server_url(),
            llama_server_sha256: default_llama_server_sha256(),
            github_proxy: default_github_proxy(),
            bind_host: default_bind_host(),
            api_key: None,
            stop_keep_ciphertext: default_keep_ciphertext(),
            strata_install_url: default_strata_install_url(),
            strata_feed: String::new(),
        }
    }
}

impl CloudConfig {
    /// 解析出密码原文。`None`/空值都视为「不配置密码」。
    pub fn resolved_password<F>(&self, env_lookup: F) -> MnResult<Option<String>>
    where
        F: Fn(&str) -> Option<String>,
    {
        match &self.ssh_password {
            None | Some(SecretRef::None) => Ok(None),
            Some(r) => r.resolve(env_lookup).map(Some),
        }
    }
}

/// 用户手工登记的远端设备（设置页「设备列表」）。
///
/// ## 为什么是配置的一部分
///
/// 「有哪些机器可用」属于**配置驱动原则**覆盖的范畴：用户换一台机器、
/// 改一个端口，不该需要重新编译。放进配置后，设置页写入即生效，
/// CLI 也能直接读取。
///
/// ## 密码为什么不回显
///
/// 本结构用 [`SecretRef`] 表达密码，与 `cloud.ssh_password` 一致：
/// 支持内联 / 环境变量 / 文件三种来源。`GET /api/devices` 只回显
/// 「是否已配置」，绝不回传原文——配置文件本身是 0600，但接口可能被
/// 浏览器缓存或截图。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RemoteDevice {
    /// 稳定 ID（由 `host:port` 派生）。留空时由接口层补齐。
    #[serde(default)]
    pub id: String,
    /// 用户定义的节点名称，用于 GPU 节点选择展示。
    #[serde(default)]
    pub name: String,
    /// 主机名或 IP
    pub host: String,
    /// SSH 端口
    #[serde(default = "default_ssh_port")]
    pub port: u16,
    /// 登录用户
    #[serde(default = "default_ssh_user")]
    pub user: String,
    /// 登录密码（引用形式，避免明文直接写进配置）
    #[serde(default)]
    pub password: SecretRef,
    /// 远端工作目录（模型、llama-server、日志）
    #[serde(default = "default_remote_workdir")]
    pub workdir: String,
    /// 登记时间（Unix 秒）
    #[serde(default)]
    pub created_at: i64,
}

fn default_ssh_port() -> u16 {
    22
}
fn default_ssh_user() -> String {
    "root".to_string()
}

impl RemoteDevice {
    /// 由主机与端口派生稳定 ID。
    ///
    /// 同一台机器重复登记时应当**更新**而不是新增一条——否则列表里
    /// 会出现两个同样的 IP，用户分不清该点哪个。
    pub fn derive_id(host: &str, port: u16) -> String {
        let slug: String = host
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '.' || c == '-' {
                    c
                } else {
                    '-'
                }
            })
            .collect();
        format!("dev-{}:{port}", slug.trim_matches('-'))
    }

    /// 规范化：裁剪空白、补默认值、派生 ID。
    pub fn normalized(mut self) -> MnResult<Self> {
        self.host = self.host.trim().to_string();
        self.name = self.name.trim().to_string();
        self.user = self.user.trim().to_string();
        self.workdir = self.workdir.trim().trim_end_matches('/').to_string();
        if self.host.is_empty() {
            return Err(MnError::bad_request("设备主机名不能为空".to_string()));
        }
        if self.port == 0 {
            return Err(MnError::bad_request("设备 SSH 端口不能为 0".to_string()));
        }
        if self.user.is_empty() {
            return Err(MnError::bad_request("设备登录用户不能为空".to_string()));
        }
        if self.workdir.is_empty() {
            self.workdir = default_remote_workdir();
        }
        if !self.workdir.starts_with('/') {
            return Err(MnError::bad_request(format!(
                "设备工作目录必须是绝对路径，收到 `{}`",
                self.workdir
            )));
        }
        self.id = Self::derive_id(&self.host, self.port);
        Ok(self)
    }

    /// 是否配置了密码。
    pub fn has_password(&self) -> bool {
        !self.password.is_none()
    }
}

/// 调度策略配置。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SchedulerConfig {
    /// 「本地优先」总开关。
    ///
    /// **默认且必须为 `true`**。此字段存在仅为应对极端场景
    /// （如本地 GPU 被占用需临时全量走云端），关闭时 CLI 会打印显著警告。
    /// 违反本地优先原则需用户显式确认。
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub local_first: bool,
    /// 四维权重（**仅 `strategy = "balanced"` 时生效**）。
    ///
    /// 与 strategy 的关系：strategy 是「用哪种策略选节点」，weights 是
    /// balanced 策略内部的打分权重（价格/延迟/库存/硬件四维相对重要性）。
    /// 默认策略 cheapest 不看权重，故默认值不写入配置。
    #[serde(default, skip_serializing_if = "is_default_value")]
    pub weights: ScoreWeights,
    /// 云端节点选择策略（默认 `cheapest` 最便宜优先）。
    ///
    /// `balanced` 走四维加权打分（配合 `weights`）；`cheapest` 在满足约束的
    /// 候选里直接按价格升序取第一个。后者不看延迟/硬件偏好——「最便宜」就是
    /// 字面意思，只在同价时才用库存与名称做稳定排序。
    #[serde(default, skip_serializing_if = "is_cheapest")]
    pub strategy: SelectionStrategy,
    /// 总降级重试次数上限（本地失败 → 换云端节点）。默认 2，一般无需配置。
    #[serde(default = "default_max_fallbacks", skip_serializing_if = "is_default_max_fallbacks")]
    pub max_fallbacks: u32,
    /// 引擎启动后等待 `/health` 就绪的超时（秒）。默认 120，一般无需配置。
    #[serde(default = "default_launch_timeout", skip_serializing_if = "is_default_launch_timeout")]
    pub launch_timeout_secs: u64,
    /// 云端实例创建超时（秒）。默认 600，一般无需配置。
    #[serde(default = "default_provision_timeout", skip_serializing_if = "is_default_provision_timeout")]
    pub provision_timeout_secs: u64,
    /// 单次部署可接受的最高时价（元/小时）。`None` 不限。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_price_per_hour: Option<f64>,
    /// 是否只考虑厂商声称「有库存」的候选。**必须为 true**。
    ///
    /// ## 为什么要能关掉
    ///
    /// 部分厂商的库存接口是**模拟调度**而非实时预占。实测优云智算：
    /// `CheckCompShareResourceCapacity` 对全部规格返回
    /// `ResourceEnough: false`，但同一组合直接调创建接口却能成功。
    /// 此时若强制要求库存，会把唯一能用的节点也过滤掉，
    /// 表现为「没有符合约束的规格」——而实际上机器就在那儿。
    ///
    /// 关掉后由真实创建失败来兜底：创建失败会明确报错并回滚，
    /// 不会产生「以为部署了其实没部署」的假象。
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub require_stock: bool,
    /// GPU 型号偏好表覆盖（归一化型号 → 系数）
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub gpu_preference: BTreeMap<String, f64>,
    /// 本地模型名 → 云端引擎模型名的映射。
    ///
    /// 云端镜像自带 Ollama，它按**官方 tag** 拉权重，命名规则与本地
    /// GGUF 文件名不同（`qwen2.5-0.5b-instruct` → `qwen2.5:0.5b-instruct`）。
    /// 不配置时按「家族-尺寸-变体」启发式推导；推导不对就在这里显式覆盖，
    /// 例如：
    ///
    /// ```toml
    /// [scheduler.cloud_model_map]
    /// "qwen2.5-0.5b-instruct" = "qwen2.5:0.5b"
    /// ```
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub cloud_model_map: BTreeMap<String, String>,
}

fn default_max_fallbacks() -> u32 {
    2
}
fn default_launch_timeout() -> u64 {
    // 600s → 1800s（2026-11-22）：Strata 加载 68-83GB MoE 模型需要
    // 「校验文件完整性（几分钟）+ 专家热缓存到显存 + 初始化」，
    // 600s 对慢盘/大加载不够。llama.cpp 启动快（<30s），1800s 超时不会
    // 造成问题（失败时进程立即退出，不会等满超时）。
    1800
}
fn default_provision_timeout() -> u64 {
    600
}

/* -------- skip_serializing_if 判定（默认值不写入生成配置） -------- */

/// 布尔开关为 true（本地优先/需库存等默认开启项，生成配置里省略）。
fn is_true(b: &bool) -> bool {
    *b
}

/// 值与类型默认相等（weights/local/storage 等整段默认时省略）。
fn is_default_value<T: Default + PartialEq>(v: &T) -> bool {
    *v == T::default()
}

/// 策略为 cheapest（新默认，生成配置里省略）。
fn is_cheapest(s: &SelectionStrategy) -> bool {
    matches!(s, SelectionStrategy::Cheapest)
}

fn is_default_max_fallbacks(v: &u32) -> bool {
    *v == default_max_fallbacks()
}

fn is_default_launch_timeout(v: &u64) -> bool {
    *v == default_launch_timeout()
}

fn is_default_provision_timeout(v: &u64) -> bool {
    *v == default_provision_timeout()
}

impl Default for SchedulerConfig {
    fn default() -> Self {
        Self {
            local_first: true,
            weights: ScoreWeights::default(),
            strategy: SelectionStrategy::default(),
            max_fallbacks: default_max_fallbacks(),
            launch_timeout_secs: default_launch_timeout(),
            provision_timeout_secs: default_provision_timeout(),
            max_price_per_hour: None,
            require_stock: true,
            gpu_preference: BTreeMap::new(),
            cloud_model_map: BTreeMap::new(),
        }
    }
}

impl SchedulerConfig {
    /// 校验。
    pub fn validate(&self) -> MnResult<()> {
        self.weights.validate()?;
        if self.max_fallbacks > 10 {
            return Err(MnError::config(
                "scheduler.max_fallbacks",
                "重试次数上限过大（>10），可能导致部署风暴",
            ));
        }
        if self.launch_timeout_secs == 0 {
            return Err(MnError::config("scheduler.launch_timeout_secs", "不能为 0"));
        }
        if let Some(p) = self.max_price_per_hour {
            if !p.is_finite() || p <= 0.0 {
                return Err(MnError::config(
                    "scheduler.max_price_per_hour",
                    "必须为正数",
                ));
            }
        }
        Ok(())
    }
}

/// 推理引擎。
///
/// ## 为什么现在支持多种
///
/// 原基线是「推理引擎唯一 llama.cpp」，理由是参数语义与资源估算可以复用。
/// 但用户的实际需求分化了：有人要 llama.cpp 的单文件 GGUF 便利，
/// 有人已经有 vLLM / SGLang 的集群，有人要 TensorRT 的极限吞吐。
/// 因此改为**可配置选择**，默认仍是 llama.cpp（本地优先、单文件、零依赖）。
///
/// ## 诚实说明当前状态
///
/// 只有 `llama_cpp` 是完整实现并经过验证的。`ollama` 走它自己的
/// 服务进程，适配中。其余三种（vLLM / SGLang / TensorRT-LLM）
/// 需要 safetensors 或编译产物，与本项目的 GGUF 台账模型不同，
/// 目前仅登记为「可选但未验证」——选中时部署会明确报错，
/// 不会假装能跑。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InferenceEngine {
    /// llama.cpp 的 `llama-server`（默认，完整支持）
    #[default]
    LlamaCpp,
    /// Ollama 服务（适配中）
    Ollama,
    /// Strata（Niko1221/Strata）：MoE 三级存储推理运行时，
    /// 12–24 GB 显存跑 125B 级 MoE；GGUF 格式，OpenAI 兼容 API。
    Strata,
    /// vLLM（未验证）
    Vllm,
    /// SGLang（未验证）
    Sglang,
    /// NVIDIA TensorRT-LLM（未验证）
    TensorrtLlm,
}

impl InferenceEngine {
    /// 全部可选引擎（供 UI 下拉与文档生成）。
    pub fn all() -> &'static [InferenceEngine] {
        &[
            Self::LlamaCpp,
            Self::Ollama,
            Self::Strata,
            Self::Vllm,
            Self::Sglang,
            Self::TensorrtLlm,
        ]
    }

    /// 稳定标识（配置值 / HTTP 入参）。
    pub fn id(self) -> &'static str {
        match self {
            Self::LlamaCpp => "llama_cpp",
            Self::Ollama => "ollama",
            Self::Strata => "strata",
            Self::Vllm => "vllm",
            Self::Sglang => "sglang",
            Self::TensorrtLlm => "tensorrt_llm",
        }
    }

    /// 展示名。
    pub fn display_name(self) -> &'static str {
        match self {
            Self::LlamaCpp => "llama.cpp",
            Self::Ollama => "Ollama",
            Self::Strata => "Strata",
            Self::Vllm => "vLLM",
            Self::Sglang => "SGLang",
            Self::TensorrtLlm => "TensorRT-LLM",
        }
    }

    /// 从字符串解析。
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "llama_cpp" | "llamacpp" | "llama.cpp" => Some(Self::LlamaCpp),
            "ollama" => Some(Self::Ollama),
            "strata" => Some(Self::Strata),
            "vllm" => Some(Self::Vllm),
            "sglang" => Some(Self::Sglang),
            "tensorrt_llm" | "tensorrt" | "trt" => Some(Self::TensorrtLlm),
            _ => None,
        }
    }

    /// 当前是否**已实现**。
    ///
    /// UI 据此标注状态，避免用户选了一个其实跑不起来的引擎。
    ///
    /// - `LlamaCpp`：完整实现（拉起 llama-server 进程）
    /// - `Ollama`：复用已运行的守护进程（不拉进程，没在跑就报错）
    /// - `Strata`：完整实现（远端拉起 strata launch 服务，OpenAI 兼容）
    /// - 其余：未适配，选中后部署会明确拒绝
    pub fn is_supported(self) -> bool {
        matches!(self, Self::LlamaCpp | Self::Ollama | Self::Strata)
    }

    /// 是否复用外部常驻服务（而非本进程拉起）。
    pub fn reuses_external_service(self) -> bool {
        matches!(self, Self::Ollama)
    }

    /// 该引擎推荐的模型格式（供下载/部署时参考）。
    ///
    /// **不再作为强约束**：GGUF 由 llama.cpp / Strata 消费，
    /// vLLM / SGLang / TensorRT-LLM 消费 safetensors。实际能否部署
    /// 由模板 schema 与引擎插件判定，不由本枚举硬编码。
    pub fn recommended_format(self) -> &'static str {
        match self {
            Self::LlamaCpp | Self::Ollama | Self::Strata => "gguf",
            Self::Vllm | Self::Sglang | Self::TensorrtLlm => "safetensors",
        }
    }

    /// 可执行文件名（用于探测是否已安装）。
    pub fn binary_name(self) -> &'static str {
        match self {
            Self::LlamaCpp => "llama-server",
            Self::Ollama => "ollama",
            Self::Strata => "strata",
            Self::Vllm => "vllm",
            Self::Sglang => "sglang",
            Self::TensorrtLlm => "trtllm-serve",
        }
    }

    /// 引擎能力表（形态差异的单一收敛点）。
    ///
    /// 新增引擎 = 枚举变体 + 这里一行能力 + device 层一个插件实现。
    /// 下游（provider / orchestration / gateway）只读能力表，不写引擎分支。
    pub fn capabilities(self) -> EngineCapabilities {
        match self {
            Self::LlamaCpp => EngineCapabilities {
                health_path: "/health",
                default_port: 8080,
                supports_tls: true,
                api_key_mode: ApiKeyMode::File,
                model_path_flags: &["--model", "-m", "--mmproj", "--model-draft"],
                pid_name: "llama-server",
                supports_model_path: true,
            },
            Self::Ollama => EngineCapabilities {
                health_path: "/",
                default_port: 11434,
                supports_tls: false,
                api_key_mode: ApiKeyMode::None,
                model_path_flags: &[],
                pid_name: "ollama",
                supports_model_path: false,
            },
            Self::Strata => EngineCapabilities {
                // Strata 自带 OpenAI 兼容 API，健康检查用 /v1/models（带 Bearer 时 200）
                health_path: "/v1/models",
                default_port: 8080,
                // Strata 不识别 --ssl-* 参数；传输加密由 SSH 隧道承担
                supports_tls: false,
                // 密钥经 API_KEY 环境变量注入（不进 argv、不进日志）
                api_key_mode: ApiKeyMode::Env,
                model_path_flags: &["--model"],
                pid_name: "strata",
                supports_model_path: false,
            },
            Self::Vllm => EngineCapabilities {
                health_path: "/health",
                default_port: 8000,
                supports_tls: true,
                api_key_mode: ApiKeyMode::File,
                model_path_flags: &["--model"],
                pid_name: "vllm",
                supports_model_path: true,
            },
            Self::Sglang => EngineCapabilities {
                health_path: "/health",
                default_port: 30000,
                supports_tls: true,
                api_key_mode: ApiKeyMode::File,
                model_path_flags: &["--model-path"],
                pid_name: "sglang",
                supports_model_path: true,
            },
            Self::TensorrtLlm => EngineCapabilities {
                health_path: "/health",
                default_port: 8000,
                supports_tls: true,
                api_key_mode: ApiKeyMode::File,
                model_path_flags: &["--model"],
                pid_name: "trtllm-serve",
                supports_model_path: true,
            },
        }
    }
}

/// 引擎密钥注入方式。
///
/// 不同推理框架对 API Key 的接受形态不同：llama.cpp 走
/// `--api-key-file`（文件），Strata 走 `API_KEY` 环境变量。
/// 差异收敛在这里，由 device 层插件按能力实现。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApiKeyMode {
    /// 写远端 600 权限文件 + 启动参数引用（llama.cpp / vLLM / SGLang）
    File,
    /// 进程环境变量注入（Strata）
    Env,
    /// 引擎不提供鉴权（Ollama）
    None,
}

/// 引擎形态能力（单一收敛点）。
///
/// ## 为什么集中成一张表
///
/// 引擎差异曾散落在 provider / device / lifecycle 各处：`llama-server`
/// 二进制路径、pid 文件命名、`/health` 路径、`--ssl-*` 参数、
/// `--api-key-file` 机制全部是硬编码分支。新增一个引擎就要在
/// 七八个文件里各改一遍，漏一处就表现为「部署成功但探活失败」。
/// 能力表把这些差异显式化，下游只按能力分发。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EngineCapabilities {
    /// 健康检查路径（探活与就绪判定用）。
    pub health_path: &'static str,
    /// 默认监听端口（分配器起始段）。
    pub default_port: u16,
    /// 是否支持启动参数级 TLS（`--ssl-*` 族）。false 时依赖 SSH 隧道加密。
    pub supports_tls: bool,
    /// API Key 注入方式。
    pub api_key_mode: ApiKeyMode,
    /// 启动参数中「模型路径」类参数的旗标（`.enc` 解密识别用）。
    pub model_path_flags: &'static [&'static str],
    /// 远端进程/pid 命名锚点。
    pub pid_name: &'static str,
    /// 引擎是否接受「模型文件路径」作为启动输入。
    /// false 表示引擎自管模型存储（如 Ollama 的 name:tag、Strata 的
    /// family/model 名），远端下载的 GGUF 路径不参与启动参数。
    pub supports_model_path: bool,
}

/// 本地部署默认参数。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LocalConfig {
    /// llama-server 可执行文件路径。`None` 表示在 PATH 中查找。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine_path: Option<PathBuf>,
    /// 默认上下文长度（请求未指定时使用）
    #[serde(default = "default_ctx")]
    pub default_context: u32,
    /// 上下文长度下限。低于此值不认为「本地可用」。
    #[serde(default = "default_min_ctx")]
    pub min_context: u32,
    /// 默认 KV 精度
    #[serde(default = "default_kv")]
    pub kv_cache: KvCacheType,
    /// 默认批大小
    #[serde(default = "default_batch")]
    pub batch_size: u32,
    /// 是否允许纯 CPU 回退
    #[serde(default = "yes")]
    pub allow_cpu_fallback: bool,
    /// 是否允许部分卸载
    #[serde(default = "yes")]
    pub allow_partial_offload: bool,
    /// 端口分配起始值（网关会自动寻找空闲端口）
    #[serde(default = "default_port_base")]
    pub port_range_start: u16,
    /// 端口分配结束值
    #[serde(default = "default_port_end")]
    pub port_range_end: u16,
    /// 启动 llama-server 时额外注入的环境变量。
    ///
    /// 典型用途：动态库搜索路径。例如 Homebrew 安装的 `llama-server`
    /// 在部分版本上缺少 `LC_RPATH`，需要
    /// `DYLD_FALLBACK_LIBRARY_PATH=/usr/local/lib` 才能找到同目录的 `.dylib`。
    /// Mangosteen 会自动探测常见的库目录并注入，此配置用于「自动探测失败时
    /// 手动指定」，而不是让用户每次都手写。
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub engine_env: BTreeMap<String, String>,
    /// 是否允许自动注入动态库搜索路径（默认开启）。
    ///
    /// 关闭后只使用 `engine_env` 显式指定的值，便于排查"是不是注入导致的"。
    #[serde(default = "yes")]
    pub auto_library_path: bool,
    /// 是否用 `mlock` 把模型锁在物理内存里（默认 **false**）。
    ///
    /// 默认关闭的理由：锁定内存能避免换页、让延迟更稳定，但代价是
    /// **挤压系统其它部分**。个人桌面机通常同时开着浏览器等程序，
    /// 锁定模型会触发内存压缩，实测反而更慢。
    ///
    /// 只有专用机 / 服务器这类「内存几乎只给推理用」的场景才建议开启。
    #[serde(default)]
    pub mlock: bool,
    /// 推理引擎（默认 llama.cpp）。
    ///
    /// 可配置是刻意的：不同用户已有不同栈（llama.cpp / Ollama / vLLM…），
    /// 强制单一引擎会把已经装好别的引擎的人挡在门外。
    #[serde(default)]
    pub engine: InferenceEngine,
}

fn default_ctx() -> u32 {
    8192
}
fn default_min_ctx() -> u32 {
    2048
}
fn default_kv() -> KvCacheType {
    KvCacheType::F16
}
fn default_batch() -> u32 {
    512
}
fn default_port_base() -> u16 {
    11_435
}
fn default_port_end() -> u16 {
    11_999
}

impl Default for LocalConfig {
    fn default() -> Self {
        Self {
            engine_path: None,
            default_context: default_ctx(),
            min_context: default_min_ctx(),
            kv_cache: default_kv(),
            batch_size: default_batch(),
            allow_cpu_fallback: true,
            allow_partial_offload: true,
            port_range_start: default_port_base(),
            port_range_end: default_port_end(),
            engine_env: BTreeMap::new(),
            auto_library_path: true,
            mlock: false,
            engine: InferenceEngine::LlamaCpp,
        }
    }
}

impl LocalConfig {
    /// 校验。
    pub fn validate(&self) -> MnResult<()> {
        if self.default_context < self.min_context {
            return Err(MnError::config(
                "local.default_context",
                format!(
                    "默认上下文 {} 小于下限 {}",
                    self.default_context, self.min_context
                ),
            ));
        }
        if self.min_context < 512 {
            return Err(MnError::config(
                "local.min_context",
                "下限不得低于 512（再小无实用价值）",
            ));
        }
        if self.batch_size == 0 || self.batch_size > 8192 {
            return Err(MnError::config("local.batch_size", "必须在 1..=8192 之间"));
        }
        if self.port_range_start >= self.port_range_end {
            return Err(MnError::config(
                "local.port_range_start",
                "端口区间起始必须小于结束",
            ));
        }
        if self.port_range_start < 1024 {
            return Err(MnError::config(
                "local.port_range_start",
                "不得使用特权端口（<1024）",
            ));
        }
        Ok(())
    }

    /// 端口区间内某个偏移对应的端口（越界时从起点回绕）。
    pub fn port_at_offset(&self, offset: u32) -> u16 {
        let span = (self.port_range_end - self.port_range_start) as u32 + 1;
        self.port_range_start + (offset % span) as u16
    }
}

/// 模型存储与访问控制配置。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StorageConfig {
    /// 允许访问的本地路径白名单（前缀匹配）。
    ///
    /// **文件访问控制模块**据此拒绝越权读取。空表示拒绝所有本地读取。
    #[serde(default)]
    pub allowed_read_roots: Vec<PathBuf>,
    /// 是否在**登记时**立即计算 SHA-256。
    ///
    /// 默认 `false`：7B 模型约 4.5 GiB，全量哈希在机械盘上需数十秒，
    /// 会让 `models add` 的体验极差。哈希在 `models verify` 时按需计算
    /// （首次计算并记录，后续比对），既能校验完整性又不阻塞登记。
    #[serde(default)]
    pub verify_hash: bool,
    /// 单个模型文件体积上限（字节）。防止误指向超大文件。
    #[serde(default = "default_max_model_size")]
    pub max_model_bytes: u64,
    /// 默认模型源名（`models pull` 未写 `<源>:` 前缀时使用）
    #[serde(default = "default_model_source")]
    pub default_source: String,
}

fn default_model_source() -> String {
    "modelscope".to_string()
}

impl Default for StorageConfig {
    fn default() -> Self {
        Self {
            allowed_read_roots: Vec::new(),
            verify_hash: false,
            max_model_bytes: default_max_model_size(),
            default_source: default_model_source(),
        }
    }
}

fn default_max_model_size() -> u64 {
    200 * (1u64 << 30) // 200 GiB
}

impl StorageConfig {
    /// 校验。
    pub fn validate(&self) -> MnResult<()> {
        if self.max_model_bytes == 0 {
            return Err(MnError::config("storage.max_model_bytes", "不能为 0"));
        }
        Ok(())
    }

    /// 给定路径是否在允许读取的范围内。
    ///
    /// 授权范围 = `allowed_read_roots`。
    /// 使用**规范化的词法前缀比较**，不跟随符号链接解析（避免 TOCTOU）。
    pub fn is_read_allowed(&self, path: &Path) -> bool {
        let roots: Vec<&Path> = self.allowed_read_roots.iter().map(|p| p.as_path()).collect();
        roots.iter().any(|root| lexical_starts_with(path, root))
    }
}

/// 词法层面的前缀比较：`path` 是否位于 `root` 之下（或等于 `root`）。
///
/// 与 `Path::starts_with` 不同，这里先做 `..` 归约，防止
/// `/models/../../etc/passwd` 这类绕过。
pub fn lexical_starts_with(path: &Path, root: &Path) -> bool {
    let p = lexical_normalize(path);
    let r = lexical_normalize(root);
    p.starts_with(&r)
}

/// 纯词法归一化：消解 `.` 与 `..`，不触碰文件系统。
pub fn lexical_normalize(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                // 无法再上溯时保留 `..`（相对路径场景）
                if !out.pop() {
                    out.push("..");
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    if out.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        out
    }
}

/// 网关配置。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GatewayConfig {
    /// 网关监听端口
    #[serde(default = "default_gateway_port")]
    pub port: u16,
    /// 网关监听地址。默认仅本机。
    #[serde(default = "default_loopback")]
    pub host: String,
    /// 是否要求客户端携带 API Key
    #[serde(default)]
    pub require_api_key: bool,
    /// 网关自身的 API Key（`require_api_key` 为真时必填）。
    /// None 时生成配置里省略——需要鉴权时由用户显式配置。
    #[serde(default, skip_serializing_if = "SecretRef::is_none")]
    pub api_key: SecretRef,
}

fn default_gateway_port() -> u16 {
    crate::DEFAULT_GATEWAY_PORT
}
fn default_loopback() -> String {
    "127.0.0.1".to_string()
}

impl Default for GatewayConfig {
    fn default() -> Self {
        Self {
            port: default_gateway_port(),
            host: default_loopback(),
            require_api_key: false,
            api_key: SecretRef::None,
        }
    }
}

impl GatewayConfig {
    /// 校验。
    pub fn validate(&self) -> MnResult<()> {
        if self.port < 1024 {
            return Err(MnError::config("gateway.port", "不得使用特权端口（<1024）"));
        }
        if self.require_api_key && self.api_key.is_none() {
            return Err(MnError::config(
                "gateway.api_key",
                "require_api_key 为真时必须提供 api_key",
            ));
        }
        Ok(())
    }
}

/// 已验证支持的模型资产配置。
///
/// ## 序列化精简
///
/// `display_name` / `source_spec` / `template` 是展示与兼容辅助字段，
/// 空值时**不写入 TOML**——生成配置里只保留核心的 `templates` 段
/// （槽位 → 正文）。反序列化侧 `#[serde(default)]` 补空串，
/// 展示端空时回落模型 ID，功能不受影响。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WhitelistedModel {
    /// 展示名（空时展示端回落模型 ID）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub display_name: String,
    /// 模型源覆盖（空表示用默认源；pull 链路的 spec 覆盖）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source_spec: String,
    /// 默认槽位名（空表示无默认）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub template: String,
    /// 该模型的全部配置模板：槽位名 → YAML 正文。
    ///
    /// ## 为什么模板存在配置里，而不是硬编码在代码或 UI
    ///
    /// 模板是部署的唯一真源（下哪个仓库的哪个文件、用什么参数启动）。
    /// 它必须能被用户随时修改并持久化，因此落在用户配置里：
    /// * 设置页是**唯一维护入口**，新增/编辑后立即写盘；
    /// * 部署页两个下拉框（模型名、配置模板名）由这里的数据驱动；
    /// * 部署请求把 `(模型名, 模板名)` 对应的正文发给后端解析。
    ///
    /// `default` 只是其中一种方案，不再是隐式兜底。
    ///
    /// ## 序列化形态
    ///
    /// 模板正文在 `Config::to_toml` 中后处理为**单行字符串**：换行写成
    /// `\n` 转义序列（`default = "template: default\nmodel_id: ..."`），
    /// 而不是 toml crate 默认的多行 `"""` 形式。反序列化侧 TOML 解析器
    /// 把 `\n` 还原为真实换行，内容完全等价；好处是生成的配置结构扁平、
    /// 便于脚本处理与 diff。老配置文件里的 `"""` 多行形式仍可正常读取。
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub templates: BTreeMap<String, String>,
}

/// 根配置。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Config {
    /// 配置版本，用于未来迁移
    #[serde(default = "default_config_version")]
    pub config_version: u32,
    /// 网关配置
    #[serde(default)]
    pub gateway: GatewayConfig,
    /// 调度策略（全部默认时生成配置里省略——默认即 cheapest 最便宜优先）
    #[serde(default, skip_serializing_if = "is_default_value")]
    pub scheduler: SchedulerConfig,
    /// 本地部署（默认值即适用绝大多数场景，生成配置里默认时省略）
    #[serde(default, skip_serializing_if = "is_default_value")]
    pub local: LocalConfig,
    /// 云端通用配置
    #[serde(default)]
    pub cloud: CloudConfig,
    /// 存储与访问控制（默认值即适用，生成配置里默认时省略）
    #[serde(default, skip_serializing_if = "is_default_value")]
    pub storage: StorageConfig,
    /// 云服务商表（键为配置内唯一名）
    #[serde(default)]
    pub providers: BTreeMap<String, ProviderConfig>,
    /// 模型源表（键为源名）。为空时使用内置 ModelScope + HuggingFace。
    /// 当前已验证支持的模型白名单（key 为模型 ID，value 为模型资产配置）。
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub model_whitelist: BTreeMap<String, WhitelistedModel>,
    ///
    /// 配置驱动：新增 / 修改模型源不需要改代码。厂商改版时可在配置里
    /// 覆盖 `url_template` 修正。
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub model_sources: BTreeMap<String, crate::source::ModelSource>,
    /// 用户登记的远端设备（设置页「设备列表」）。
    ///
    /// 部署时优先用这里的机器；列表为空才去云厂商创建节点。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub remote_devices: Vec<RemoteDevice>,
    /// 手动接入的远端推理服务（旧版单节点配置，兼容保留）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_inference: Option<RemoteInference>,
    /// 多模型远端推理服务；网关按 model_id 建立独立隧道并路由。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub remote_inferences: Vec<RemoteInference>,
}

/// 远端已启动推理服务的 SSH 隧道配置。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RemoteInference {
    pub host: String,
    #[serde(default = "default_ssh_port")]
    pub port: u16,
    #[serde(default = "default_ssh_user")]
    pub user: String,
    #[serde(default)]
    pub password: SecretRef,
    #[serde(default = "default_engine_port")]
    pub remote_port: u16,
    pub model_id: String,
}

fn default_engine_port() -> u16 {
    8000
}

fn default_config_version() -> u32 {
    1
}

impl Config {
    /// 组装模型源注册表。
    ///
    /// 内置 ModelScope + HuggingFace 始终存在；配置里的 `model_sources`
    /// 按**同名覆盖**合并。这样用户可以：
    /// * 只写一行 `[model_sources.modelscope] url_template = "..."` 修正厂商改版；
    /// * 或新增自定义源，不必等新版本。
    pub fn model_source_registry(&self) -> MnResult<crate::source::ModelSourceRegistry> {
        // 内置源清单只能有一处定义：早先这里手写了 modelscope + huggingface，
        // 而 `ModelSourceRegistry::builtin()` 里也有一份——新增 hf-mirror 时
        // 只改了后者，于是配置路径上永远看不到新源。
        // 现在统一从 builtin() 取，避免两处再次分叉。
        let mut sources: Vec<crate::source::ModelSource> =
            crate::source::ModelSourceRegistry::builtin().all().to_vec();
        for (name, cfg) in &self.model_sources {
            let mut s = cfg.clone();
            if s.name.trim().is_empty() {
                s.name = name.clone();
            }
            match sources.iter_mut().find(|x| x.name == s.name) {
                Some(slot) => *slot = s,
                None => sources.push(s),
            }
        }
        crate::source::ModelSourceRegistry::new(sources, self.storage.default_source.clone())
    }

    /// 校验全部配置。
    pub fn validate(&self) -> MnResult<()> {
        if self.config_version == 0 {
            return Err(MnError::config("config_version", "不能为 0"));
        }
        self.gateway.validate()?;
        self.scheduler.validate()?;
        self.local.validate()?;
        self.storage.validate()?;
        for (k, p) in &self.providers {
            p.validate(k)?;
        }
        // 设备 ID 必须唯一：重复会让「按 ID 部署」指向不确定的机器
        let mut ids = std::collections::BTreeSet::new();
        for d in &self.remote_devices {
            if d.host.trim().is_empty() {
                return Err(MnError::config("remote_devices.host", "主机名不能为空"));
            }
            if d.port == 0 {
                return Err(MnError::config("remote_devices.port", "端口不能为 0"));
            }
            let id = if d.id.trim().is_empty() {
                RemoteDevice::derive_id(d.host.trim(), d.port)
            } else {
                d.id.clone()
            };
            if !ids.insert(id.clone()) {
                return Err(MnError::config(
                    "remote_devices",
                    format!("设备 ID 重复：{id}"),
                ));
            }
        }
        // 至少一个启用的服务商，除非用户明确只要本地算力
        Ok(())
    }

    /// 已启用的服务商名列表（有序）。
    pub fn enabled_providers(&self) -> Vec<&str> {
        self.providers
            .iter()
            .filter(|(_, p)| p.enabled)
            .map(|(k, _)| k.as_str())
            .collect()
    }

    /// 是否有任何云端能力可用。
    pub fn has_cloud_capability(&self) -> bool {
        !self.enabled_providers().is_empty()
    }

    /// 从 TOML 文本解析并校验。
    pub fn from_toml(text: &str) -> MnResult<Self> {
        let cfg: Config =
            toml::from_str(text).map_err(|e| MnError::config("toml", format!("解析失败：{e}")))?;
        cfg.validate()?;
        Ok(cfg)
    }

    /// 序列化为 TOML（密钥按引用形式输出，不泄露明文）。
    pub fn to_toml(&self) -> MnResult<String> {
        let text = toml::to_string_pretty(self)
            .map_err(|e| MnError::config("toml", format!("序列化失败：{e}")))?;
        Ok(newline_before_closing(&text))
    }

    /// 从文件加载。
    pub fn load(path: &Path) -> MnResult<Self> {
        let text = std::fs::read_to_string(path).map_err(|e| MnError::ConfigIo {
            path: path.to_path_buf(),
            reason: e.to_string(),
        })?;
        Config::from_toml(&text).map_err(|e| match e {
            MnError::Config { field, reason } => MnError::ConfigIo {
                path: path.to_path_buf(),
                reason: format!("{field}: {reason}"),
            },
            other => other,
        })
    }

    /// 写入文件（自动创建父目录）。
    pub fn save(&self, path: &Path) -> MnResult<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| MnError::io(format!("创建目录 {}", parent.display()), &e))?;
        }
        let text = self.to_toml()?;
        std::fs::write(path, text).map_err(|e| MnError::io(format!("写入 {}", path.display()), &e))
    }

    /// 内置示例配置。`mangosteen init` 输出此内容。
    pub fn sample() -> Self {
        // 只内置 compshare（优云智算，UCloud RPC + SHA1 签名专用驱动）。
        // 其余厂商按需添加：在 config.toml 写 [providers.<name>] 段 + profile 即可，
        // 无需改代码（见 docs/DESIGN.md 多云抽象）。
        let mut providers = BTreeMap::new();
        // 优云智算 compshare：UCloud RPC + SHA1 签名，专用驱动
        // options 只保留 image_id（其余 region/zone/charge_type/disk_* 等
        // 均走 CompshareConfig 默认值：cn-wlcb / cn-wlcb-01 / Postpay /
        // CLOUD_SSD / 100GB）；secret 用 None——由 `mangosteen cloud key compshare`
        // 命令写入（加密存储），配置里不出现密钥占位。
        providers.insert(
            "compshare".to_string(),
            ProviderConfig {
                driver: "compshare".into(),
                enabled: true,
                display_name: Some("优云智算".into()),
                secret: SecretRef::None,
                options: BTreeMap::from([(
                    "image_id".to_string(),
                    // 默认镜像（2026-11-25 用户更新）：CUDA 13.2 环境；
                    // P40/V100S 由 driver 的 image_id_for_gpu 切换到旧镜像
                    // compshareImage-1k99rzcvdg6j。
                    "compshareImage-1t4xyz67cfmh".to_string(),
                )]),
                priority: 1.0,
                profile: None,
            },
        );

        // 内置模型配置模板：config init 直接生成，部署页下拉框开箱可用。
        // 与 GatewayBuilder::build 的 seed_builtin_templates 同一真源
        // （BUILTIN_TEMPLATES），seed 只补缺失槽位、不覆盖用户已改内容，
        // 两边不会产生漂移。
        //
        // 主段辅助字段（display_name / source_spec / template）留空：
        // 空值不序列化，生成的 TOML 只含 templates 段；展示端空时回落模型 ID。
        let mut model_whitelist: BTreeMap<String, WhitelistedModel> = BTreeMap::new();
        for (model, slot, _display, text) in crate::template::BUILTIN_TEMPLATES {
            let entry = model_whitelist
                .entry((*model).to_string())
                .or_insert_with(|| WhitelistedModel {
                    display_name: String::new(),
                    source_spec: String::new(),
                    template: String::new(),
                    templates: Default::default(),
                });
            entry
                .templates
                .insert((*slot).to_string(), (*text).to_string());
        }

        Self {
            config_version: 1,
            gateway: GatewayConfig::default(),
            scheduler: SchedulerConfig::default(),
            local: LocalConfig::default(),
            cloud: CloudConfig::default(),
            storage: StorageConfig {
                allowed_read_roots: Vec::new(),
                verify_hash: false,
                max_model_bytes: default_max_model_size(),
                default_source: default_model_source(),
            },
            providers,
            model_whitelist,
            model_sources: BTreeMap::new(),
            remote_devices: Vec::new(),
            remote_inference: None,
            remote_inferences: Vec::new(),
        }
    }
}

/// 让多行字符串的闭合 `"""` 独立成行：`alias: x"""` → `alias: x\n"""`。
///
/// ## 为什么需要
///
/// 模板正文以 `alias: qwen2.5-0.5b` 等内容结尾时，toml 序列化会把闭合
/// 三引号紧跟在最后一行内容后面，最后一行变成 `alias: x"""`，可读性差。
/// 在闭合引号前补一个换行，内容行与结束符分离——解析后字符串仅在末尾
/// 多一个换行（解析器忽略尾部空行，功能等价）。
///
/// ## 起始/闭合区分
///
/// 状态机扫描：`"""` 交替出现，第一个是起始（不处理），第二个是闭合
/// （前插换行），依次类推。toml 序列化器保证字符串内容不含 `"""`，
/// 状态机不会误判。
fn newline_before_closing(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 16);
    let mut rest = text;
    let mut in_string = false;
    while let Some(pos) = rest.find("\"\"\"") {
        out.push_str(&rest[..pos]);
        if in_string {
            // 闭合：前补换行（若前不是换行）
            if !out.ends_with('\n') {
                out.push('\n');
            }
            in_string = false;
        } else {
            in_string = true;
        }
        out.push_str("\"\"\"");
        rest = &rest[pos + 3..];
    }
    out.push_str(rest);
    out
}

/// 配置文件的候选路径。
///
/// 平台差异（`~/Library/Application Support` vs `~/.config` vs `%APPDATA%`）
/// 由 `mangosteen-platform` 提供，这里只定义结构。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigPaths {
    /// 显式指定的路径（最高优先级）
    pub explicit: Option<PathBuf>,
    /// 用户配置目录（平台相关）
    pub user_config_dir: PathBuf,
    /// 系统级配置目录（只读兜底）
    pub system_config_dir: Option<PathBuf>,
}

impl ConfigPaths {
    /// 按优先级返回待尝试的配置文件路径。
    pub fn candidates(&self) -> Vec<PathBuf> {
        let mut v = Vec::new();
        if let Some(p) = &self.explicit {
            v.push(p.clone());
        }
        v.push(self.user_config_dir.join("config.toml"));
        if let Some(sys) = &self.system_config_dir {
            v.push(sys.join("config.toml"));
        }
        v
    }

    /// 找到第一个存在的配置文件。
    pub fn discover(&self) -> Option<PathBuf> {
        self.candidates().into_iter().find(|p| p.is_file())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Quantization;

    fn base_config() -> Config {
        Config::sample()
    }

    #[test]
    fn sample_config_is_valid() {
        assert!(base_config().validate().is_ok());
    }

    #[test]
    fn sample_roundtrips_through_toml() {
        let c = base_config();
        let text = c.to_toml().unwrap();
        let back = Config::from_toml(&text).unwrap();
        assert_eq!(back, c);
    }

    #[test]
    fn tomllib_defaults_fill_missing_sections() {
        // 只给最小必填（storage），其余取默认
        let text = r#"
[storage]
models_dir = "/m"
cache_dir = "/c"
"#;
        let c = Config::from_toml(text).unwrap();
        assert_eq!(c.gateway.port, crate::DEFAULT_GATEWAY_PORT);
        assert!(c.scheduler.local_first, "local_first 必须默认 true");
        assert_eq!(c.local.default_context, default_ctx());
        assert!(c.providers.is_empty());
        assert!(!c.has_cloud_capability());
    }

    #[test]
    fn disabled_providers_not_counted() {
        // 内置服务商只剩 compshare（启用）；占位服务商已移除，
        // 其余厂商由用户在 config.toml 按需添加
        let c = base_config();
        let enabled = c.enabled_providers();
        assert!(enabled.contains(&"compshare"));
        assert_eq!(enabled.len(), 1);
    }

    #[test]
    fn secret_inline_and_env() {
        let s = SecretRef::Inline("abc".into());
        assert_eq!(s.resolve(|_| None).unwrap(), "abc");
        assert_eq!(s.redacted(), "<inline:***redacted***>");

        let s = SecretRef::Env("MY_KEY".into());
        assert_eq!(
            s.resolve(|k| if k == "MY_KEY" {
                Some("v".into())
            } else {
                None
            })
            .unwrap(),
            "v"
        );
        assert!(s.resolve(|_| None).is_err());
        assert_eq!(s.redacted(), "${MY_KEY}");
    }

    #[test]
    fn secret_none_resolves_empty() {
        assert_eq!(SecretRef::None.resolve(|_| None).unwrap(), "");
        assert!(SecretRef::None.is_none());
    }

    #[test]
    fn secret_empty_inline_rejected() {
        assert!(SecretRef::Inline(String::new()).resolve(|_| None).is_err());
    }

    #[test]
    fn storage_access_control_blocks_escape() {
        let s = StorageConfig {
            allowed_read_roots: vec![PathBuf::from("/data/gguf")],
            verify_hash: false,
            max_model_bytes: 1 << 30,
            default_source: default_model_source(),
        };
        assert!(s.is_read_allowed(Path::new("/data/gguf/q.gguf")));
        assert!(s.is_read_allowed(Path::new("/data/gguf/other.gguf")));
        assert!(!s.is_read_allowed(Path::new("/etc/passwd")));
        // 路径穿越必须被拦住
        assert!(!s.is_read_allowed(Path::new("/opt/mangosteen/models/../../etc/passwd")));
        // 前缀相同但不是子目录，也不应放行
        assert!(!s.is_read_allowed(Path::new("/opt/mangosteen/models-evil/x.gguf")));
    }

    #[test]
    fn lexical_normalize_handles_dot_segments() {
        assert_eq!(
            lexical_normalize(Path::new("/a/b/../c/./d")),
            PathBuf::from("/a/c/d")
        );
        assert_eq!(lexical_normalize(Path::new("")), PathBuf::from("."));
        assert_eq!(lexical_normalize(Path::new("/a/b/..")), PathBuf::from("/a"));
    }

    #[test]
    fn local_config_validation() {
        let mut l = LocalConfig::default();
        assert!(l.validate().is_ok());

        l.default_context = 1024;
        l.min_context = 2048;
        assert!(l.validate().is_err());

        let l = LocalConfig {
            port_range_start: 80,
            ..Default::default()
        };
        assert!(l.validate().is_err());

        let l = LocalConfig {
            batch_size: 0,
            ..Default::default()
        };
        assert!(l.validate().is_err());
    }

    #[test]
    fn port_allocation_wraps() {
        let l = LocalConfig {
            port_range_start: 11_435,
            port_range_end: 11_437,
            ..Default::default()
        };
        assert_eq!(l.port_at_offset(0), 11_435);
        assert_eq!(l.port_at_offset(2), 11_437);
        assert_eq!(l.port_at_offset(3), 11_435); // 回绕
        assert_eq!(l.port_at_offset(100), 11_436);
    }

    #[test]
    fn scheduler_rejects_excessive_retries() {
        let mut s = SchedulerConfig::default();
        assert!(s.validate().is_ok());
        s.max_fallbacks = 100;
        assert!(s.validate().is_err());
    }

    #[test]
    fn gateway_requires_key_when_enabled() {
        let mut g = GatewayConfig::default();
        assert!(g.validate().is_ok());
        g.require_api_key = true;
        assert!(g.validate().is_err(), "开启鉴权但无密钥必须报错");
        g.api_key = SecretRef::Env("GATEWAY_KEY".into());
        assert!(g.validate().is_ok());
    }

    #[test]
    fn config_paths_priority_order() {
        let p = ConfigPaths {
            explicit: Some(PathBuf::from("/explicit/config.toml")),
            user_config_dir: PathBuf::from("/home/u/.config/mangosteen"),
            system_config_dir: Some(PathBuf::from("/etc/mangosteen")),
        };
        let c = p.candidates();
        assert_eq!(c.len(), 3);
        assert_eq!(c[0], PathBuf::from("/explicit/config.toml"));
        assert_eq!(
            c[1],
            PathBuf::from("/home/u/.config/mangosteen/config.toml")
        );
        assert_eq!(c[2], PathBuf::from("/etc/mangosteen/config.toml"));
    }

    #[test]
    fn invalid_toml_reports_field() {
        let text = "[storage]\nmax_model_bytes = 0\n";
        let e = Config::from_toml(text).unwrap_err();
        let msg = e.to_string();
        assert!(msg.contains("storage.max_model_bytes"), "got: {msg}");
    }

    #[test]
    fn quant_and_kv_parse_from_config_text() {
        let text = r#"
[local]
kv_cache = "q8_0"
"#;
        let c = Config::from_toml(text).unwrap();
        assert_eq!(c.local.kv_cache, KvCacheType::Q8_0);
        // 确保 Quantization 的 serde 表达与文本形式一致
        let q: Quantization = "Q4_K_M".parse().unwrap();
        assert_eq!(q, Quantization::Q4KM);
    }
}

#[cfg(test)]
mod registry_consistency_tests {
    use super::*;

    /// 默认配置下，注册表必须包含全部内置源。
    ///
    /// 这条守的是一个真实踩过的坑：`model_source_registry()` 曾手写
    /// `vec![modelscope, huggingface]`，与 `ModelSourceRegistry::builtin()`
    /// 形成两份清单。新增 hf-mirror 时只改了后者，导致配置路径上
    /// 永远报「未知模型源 hf-mirror」，而 UI 的默认源正是它。
    #[test]
    fn default_config_exposes_all_builtin_sources() {
        let cfg = Config::sample();
        let reg = cfg.model_source_registry().unwrap();

        for expected in ["modelscope", "hf", "hf-mirror"] {
            assert!(
                reg.get(expected).is_some(),
                "内置源 `{expected}` 不在注册表里——内置清单又分叉了"
            );
        }
    }

    /// 只有 hf-mirror / hf 支持关键字搜索；modelscope 必须明确不支持。
    #[test]
    fn search_capability_matches_reality() {
        let reg = crate::source::ModelSourceRegistry::builtin();
        assert!(reg
            .get("hf-mirror")
            .and_then(|s| s.search_url_template.as_ref())
            .is_some());
        assert!(
            reg.get("modelscope")
                .and_then(|s| s.search_url_template.as_ref())
                .is_none(),
            "ModelScope 没有公开检索接口，不应声明支持搜索"
        );
    }
}
