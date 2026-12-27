//! 网关门面：系统唯一功能收口。
//!
//! 归属：**API 网关层**。
//!
//! ## 为什么需要门面
//!
//! 「网关唯一收口原则」要求上层（CLI / TUI / 任何客户端）不得直连本地引擎或
//! 云厂商 API。本模块提供这条约束的**唯一入口**：
//!
//! * [`Gateway`] 是 [`Orchestrator`] 的类型别名——部署编排与运行生命周期
//!   的实体位于第三层 `mangosteen-orchestration`，网关不再持有执行状态；
//! * [`GatewayBuilder`] 负责「读配置 → 采集硬件 → 建各组件」的装配，
//!   CLI 不必知道下层有哪些 crate。
//!
//! ```text
//! CLI/TUI/HTTP ──▶ gateway::Gateway ──▶ orchestration::Orchestrator
//!                                          ├── Assessor（资源评估）
//!                                          ├── Scheduler（决策与选点）
//!                                          ├── device::EngineRegistry（引擎）
//!                                          └── provider::CloudOrchestrator（节点）
//! ```
//!
//! ## 部署执行顺序
//!
//! ```text
//! 1. 评估 → 2. 节点决策(基于用户配置决定是本地还是云端部署) → 3. 执行
//! 4. 落台账（每步状态变更都立即持久化）
//! ```
//!
//! 顺序与阶段语义由 `mangosteen_orchestration::orchestrator` 实现，
//! 本模块只负责装配与转发。

use std::path::PathBuf;
use std::time::Duration;

use mangosteen_core::config::{Config, SchedulerConfig};
use mangosteen_core::models::ModelStore;
use mangosteen_core::state::StateStore;
use mangosteen_core::MnResult;
use mangosteen_engine::EngineBuildContext;
pub use mangosteen_orchestration::deployment::{
    CloudCandidateBrief, CloudInstanceBrief, CloudPreview, DeploymentPreview, PreparedDeployment,
};
use mangosteen_orchestration::Assessor;
pub use mangosteen_orchestration::{ActiveDeployment, GatewayStatus, Orchestrator};
use mangosteen_provider::orchestrator::CloudOrchestrator;

/// 网关门面：第二层只保留编排核心的类型别名，HTTP 层通过它统一收口。
pub type Gateway = Orchestrator;

/// 从配置与平台能力组装一个网关。
///
/// 这是 CLI 唯一需要的构造入口——它把「读配置 → 采集硬件 → 建各组件」
/// 这些装配细节收在网关层内部，CLI 不必知道下层有哪些 crate。
pub struct GatewayBuilder {
    config: Config,
    engine_path: Option<PathBuf>,
    log_dir: Option<PathBuf>,
    state_path: Option<PathBuf>,
    model_index_path: Option<PathBuf>,
    /// 配置持久化目标。`None` = 平台默认（真实用户配置路径）。
    ///
    /// 必须可覆盖：内置模板补齐与设置页保存都会写配置，若测试注入的
    /// 配置走平台默认路径，就会覆盖开发者本机的真实 `config.toml`。
    config_store_override: Option<mangosteen_core::config::ConfigStore>,
}

impl GatewayBuilder {
    /// 用配置构造 builder。
    pub fn new(config: Config) -> Self {
        Self {
            config,
            engine_path: None,
            log_dir: None,
            state_path: None,
            model_index_path: None,
            config_store_override: None,
        }
    }

    /// 覆盖配置持久化目标。
    ///
    /// **测试必须调用**：否则内置模板补齐会把测试配置写进真实用户配置。
    pub fn config_store(mut self, store: mangosteen_core::config::ConfigStore) -> Self {
        self.config_store_override = Some(store);
        self
    }

    /// 覆盖引擎路径。
    pub fn engine_path(mut self, p: Option<PathBuf>) -> Self {
        self.engine_path = p;
        self
    }

    /// 覆盖日志目录。
    pub fn log_dir(mut self, p: Option<PathBuf>) -> Self {
        self.log_dir = p;
        self
    }

    /// 覆盖台账路径。
    pub fn state_path(mut self, p: PathBuf) -> Self {
        self.state_path = Some(p);
        self
    }

    /// 覆盖模型台账路径。
    pub fn model_index_path(mut self, p: PathBuf) -> Self {
        self.model_index_path = Some(p);
        self
    }

    /// 构建。
    pub fn build(mut self) -> MnResult<Gateway> {
        // 启动时把引擎自述元数据安装进 core catalog（幂等）：
        // 设置页引擎列表 / 能力查询的真相源始终是引擎自己的 descriptor。
        mangosteen_engine::install_catalog();

        let env = &mangosteen_platform::paths::real_env as &dyn Fn(&str) -> Option<String>;

        let log_dir = self
            .log_dir
            .unwrap_or_else(|| mangosteen_platform::paths::log_dir(env));
        mangosteen_platform::fs::ensure_dir(&log_dir)?;

        let state_path = self
            .state_path
            .unwrap_or_else(|| mangosteen_platform::paths::state_file(env));
        let model_index_path = self
            .model_index_path
            .unwrap_or_else(|| mangosteen_platform::paths::model_index_file(env));

        // 硬件采集（失败也继续，用保守兜底）
        let probe = mangosteen_platform::hardware::probe();
        let assessor = Assessor::new(probe.profile);

        let engine_path = self
            .engine_path
            .or_else(|| self.config.local.engine_path.clone());
        // 只装配框架级构造上下文；具体引擎由静态注册清单按名称实例化，
        // 网关不认识 LlamaCppEngine / StrataEngine 等具体类型。
        let engine_ctx =
            EngineBuildContext::from_config(&self.config, engine_path, Some(log_dir.clone()));

        // 云端编排器：始终构造（即使当前无启用的服务商），以便后续
        // 通过 UI 配置密钥后能热重建驱动（reload_cloud_drivers 需要
        // 一个非 None 的 CloudOrchestrator 才能 replace_registry）。
        let build = mangosteen_provider::build_registry(&self.config);
        let mut pref = mangosteen_core::policy::default_gpu_preference();
        for (k, v) in &self.config.scheduler.gpu_preference {
            pref.insert(k.clone(), *v);
        }
        let selector =
            mangosteen_core::policy::NodeSelector::new(self.config.scheduler.weights, pref)?
                .with_strategy(self.config.scheduler.strategy);
        let tunnels = mangosteen_provider::TunnelManager::new(
            self.config.local.port_range_start,
            self.config.local.port_range_end,
            "ssh",
            Some(log_dir),
        )?;
        let cloud = Some(CloudOrchestrator::new(
            build.registry,
            selector,
            tunnels,
            mangosteen_provider::OrchestratorConfig {
                provision_timeout: Duration::from_secs(
                    self.config.scheduler.provision_timeout_secs,
                ),
                start_timeout: Duration::from_secs(self.config.scheduler.provision_timeout_secs),
                ssh_password: self
                    .config
                    .cloud
                    .resolved_password(mangosteen_platform::paths::real_env)
                    .unwrap_or(None),
                remote_workdir: self.config.cloud.remote_workdir.clone(),
                llama_server_url: self.config.cloud.llama_server_url.clone(),
                github_proxy: self.config.cloud.github_proxy.clone(),
                llama_server_sha256: self.config.cloud.llama_server_sha256.clone(),
                engine_urls: self.config.cloud.engine_urls(),
                auto_reuse_stopped_instance: self.config.cloud.auto_reuse_stopped_instance,
                engine_pre_download: Some(
                    mangosteen_orchestration::engine_ops::engine_pre_download_hook(
                        self.config.cloud.llama_server_url.clone(),
                        self.config.cloud.github_proxy.clone(),
                        self.config.cloud.llama_server_sha256.clone(),
                        self.config.cloud.vllm_venv_snapshot_base_url.clone(),
                    ),
                ),
                ..Default::default()
            },
        ));

        let guard = mangosteen_platform::AccessGuard::new(
            self.config.storage.allowed_read_roots.clone(),
            self.config.storage.max_model_bytes,
        );
        let models = ModelStore::new(model_index_path, guard, self.config.storage.verify_hash);
        let state = StateStore::new(state_path);

        // 注意：不再在构建网关时自动清理终态记录。
        // 状态查询（如 status）应当是只读操作，不修改 state.json 数据。
        // 终态记录的清理由用户显式触发（如 stop --all 或专用清理命令）。

        // 首次启动把内置配置模板灌入用户配置（幂等：已存在的不覆盖）。
        //
        // 模板是部署的唯一真源，必须落在用户配置里才能被设置页编辑、
        // 被部署页下拉框索引。这里只补「缺失」的槽位，绝不覆盖用户已改过
        // 的内容——否则升级会把用户的自定义配置冲掉。
        //
        // ## 落盘路径必须跟随本实例的配置来源
        //
        // 早期实现无条件用 `ConfigStore::platform_default(None)`——那是
        // **真实用户配置路径**，与调用方给的 cfg 无关。e2e 测试注入的
        // 配置（临时 models_dir、已清空的 providers）因此被写进了开发者
        // 本机的 `~/Library/Application Support/mangosteen/config.toml`：
        // 跑一次测试，真实配置就被改成「模型库指向 /var/folders 临时目录、
        // 云服务商全部消失」。表现为「设置莫名丢失」「部署时找不到云端节点」。
        //
        // 现在改为优先沿用调用方传入的 store；仅在未指定时（生产默认路径）
        // 才回落到平台默认。测试侧只要传入自己的 store，就绝不会触碰真实文件。
        {
            // seed_builtin_templates 把内置模板补进内存 config.model_whitelist，
            // 让 models list / UI / 部署能看到内置模板（builtin_default_template 兜底）。
            // 故意不 store.save()：内置模板不落盘到 config.toml，
            // 这样网关重启后 config.toml 不会被写入 model_whitelist。
            // 用户自定义模板仍通过 models add / PUT /api/model-templates
            // 的独立 persist_config() / store.save() 落盘。
            let mut config = self.config.clone();
            if seed_builtin_templates(&mut config) {
                self.config = config;
            }
        }

        let orch = mangosteen_orchestration::Orchestrator::new(
            mangosteen_orchestration::OrchestratorNewParams {
                config: self.config,
                assessor,
                engine_ctx,
                cloud,
                state,
                models,
            },
        )?;
        // 把同一个 store 交给编排器：设置页/模板接口的保存走它，
        // 与上面的种子写入保持同一目标文件，避免「一处写真实路径、
        // 一处写测试路径」这种割裂。
        Ok(match self.config_store_override {
            Some(store) => orch.with_config_store(store),
            None => orch,
        })
    }
}

/// 把 `SchedulerConfig` 转成调度器可用的形式（便于 CLI 覆盖）。
pub fn scheduler_config_with_overrides(
    base: &SchedulerConfig,
    max_price: Option<f64>,
) -> SchedulerConfig {
    let mut c = base.clone();
    if let Some(p) = max_price {
        c.max_price_per_hour = Some(p);
    }
    c
}

/// 把内置模型配置模板补进配置（幂等）。
///
/// ## 为什么只补不覆盖
///
/// 模板是用户可编辑的部署真源。升级时若直接覆盖，用户辛苦调好的
/// 上下文/仓库会被冲掉。因此只在「该模型或该槽位还不存在」时写入，
/// 已存在的一律保持用户版本。
///
/// ## 过时内置 slot 清理
///
/// 历史版本中 `uncensored` 曾是 `qwen3.8-27b` 的内置 slot，后来拆成独立
/// 模型 `qwen3.8-27b-uncensored`。旧配置里残留的 `uncensored` slot 会让
/// `models list` 显示重复项，这里做一次性清理。
///
/// 清理条件（必须同时满足，避免误删用户自定义）：
/// 1. slot 名为 `uncensored`；
/// 2. 该 `(model, slot)` 不在当前 `BUILTIN_TEMPLATES` 中；
/// 3. 正文包含旧内置模板的独有仓库指纹 `JonathanColetti/Qwen3.8-27B-Uncensored-GGUF`。
///
/// 返回是否发生了改动（true 表示需要落盘）。
fn seed_builtin_templates(cfg: &mut mangosteen_core::config::Config) -> bool {
    let mut changed = false;
    let legacy_fingerprint = "JonathanColetti/Qwen3.8-27B-Uncensored-GGUF";
    for (model, slot, _display, text) in mangosteen_models::BUILTIN_TEMPLATES {
        let entry = cfg
            .model_whitelist
            .entry((*model).to_string())
            .or_insert_with(|| mangosteen_core::config::WhitelistedModel {
                display_name: String::new(),
                source_spec: String::new(),
                template: String::new(),
                templates: Default::default(),
            });
        // 只在缺失或内容与内置不一致时刷新：用户已定制的版本必须保留，
        // 但内置模板本身升级后（如 `template:` 显示名变更）需要自动同步。
        // 主段辅助字段（display_name/template）保持为空——空值不序列化，
        // 生成的配置只含 templates 段，展示端空时回落模型 ID。
        match entry.templates.get(*slot) {
            Some(existing) if existing == text => {}
            Some(existing) => {
                // 内容不同：若与旧内置指纹一致（或首行仍是旧显示名）则视为
                // 内置残留，刷新为最新内置；否则视为用户定制，保留不动。
                let stale_display = existing
                    .lines()
                    .next()
                    .map(|l| l.trim() == "template: Uncensored")
                    .unwrap_or(false);
                if existing.contains(legacy_fingerprint) || stale_display {
                    entry
                        .templates
                        .insert((*slot).to_string(), (*text).to_string());
                    changed = true;
                }
            }
            None => {
                entry
                    .templates
                    .insert((*slot).to_string(), (*text).to_string());
                changed = true;
            }
        }
    }

    // 清理过时内置 slot：只删「内容匹配旧内置指纹」的条目，
    // 用户手动新增或修改过的同名 slot 不受影响。
    let models_to_clean: Vec<String> = cfg.model_whitelist.keys().cloned().collect();
    for model in models_to_clean {
        let Some(entry) = cfg.model_whitelist.get_mut(&model) else {
            continue;
        };
        let is_current_builtin = |m: &str, s: &str| {
            mangosteen_models::BUILTIN_TEMPLATES
                .iter()
                .any(|(bm, bs, _, _)| *bm == m && *bs == s)
        };
        let stale_slots: Vec<String> = entry
            .templates
            .iter()
            .filter(|(slot, text)| {
                slot.as_str() == "uncensored"
                    && !is_current_builtin(&model, slot)
                    && text.contains(legacy_fingerprint)
            })
            .map(|(slot, _)| slot.clone())
            .collect();
        for slot in stale_slots {
            entry.templates.remove(&slot);
            changed = true;
        }
        // 模型下没有任何模板了就移除整个条目，避免空壳残留
        if entry.templates.is_empty() {
            cfg.model_whitelist.remove(&model);
        }
    }

    changed
}
