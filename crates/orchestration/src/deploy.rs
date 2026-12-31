//! 部署编排：「评估 → 选择 → 配置 → 执行」，统一部署到远端 GPU 节点。
//!
//! 归属：第三层 · 编排调度核心。
//! `Orchestrator` 的字段在 `super` 中定义，子模块可直接访问。

use super::*;
use crate::progress::{stage_done, stage_enter, stage_fail};
use mangosteen_core::config::InferenceEngine;
use mangosteen_core::plan::{DeploymentPlan, SearchCandidate};

#[path = "provision.rs"]
mod cloud;
#[path = "evaluate.rs"]
mod evaluate;

// safety 分支（改动点 2）：任务级 API Key 生成函数 re-export，
// 供 scheduler 构建部署计划时调用（CloudPlan::api_key 定钥）。
pub(crate) use cloud::generate_api_key_pub;

/// 本地部署移除后的固定说明（评估与拒绝路径共用，避免文案漂移）。
const LOCAL_REMOVED: &str = "本地推理已交由 Ollama 承担，Mangosteen 只部署到远端节点";

impl Orchestrator {
    /// 执行部署。这是系统的主入口（模型已在本地时用）。
    ///
    /// 完整流程见模块文档。返回的 `DeploymentPlan` 已落台账。
    pub fn deploy(&self, req: &DeploymentRequest) -> MnResult<DeploymentPlan> {
        self.deploy_with_progress(req, &crate::progress::noop_sink)
    }
    /// 「准备」阶段：评估 → 选择设备 → 生成配置，**不启动**。
    ///
    /// `evaluated` 由调用方给出，因为网关无法自己决定它的来源：
    ///
    /// | 情形 | 获取方式 |
    /// |------|---------|
    /// | 本地已有文件 | [`Orchestrator::evaluate`]（读盘，精确） |
    /// | 远端未下载 | [`Orchestrator::evaluate_remote`]（HTTP `Range` 预取头部，精确） |
    /// | 预取失败 | [`Orchestrator::evaluate_estimated`]（按体积粗估，标注为估算） |
    ///
    /// ## 为什么必须拆成两段
    ///
    /// UI 的「部署」对未下载的模型走「评估 → 选设备 → 配置 → 下载 → 启动」：
    /// 先让用户看到「跑不跑得动、占多少内存」，再花时间下载。
    /// 下载若排在评估前，用户白等几 GB 才知道跑不动；启动若排在下载前，
    /// 引擎找不到文件必然失败。所以下载必须夹在 prepare 与 commit 之间，
    /// 且由上层在**不持网关锁**的线程里执行（见 [`the pull job manager`]）。
    ///
    /// 本方法返回时已落台账（`provisioning`），因此下载失败会留下一条
    /// 失败记录——便于用户查「刚才那次为什么没成」。
    pub fn prepare_with_progress(
        &self,
        evaluated: Evaluated,
        req: &DeploymentRequest,
        sink: crate::progress::ProgressSink<'_>,
    ) -> MnResult<PreparedDeployment> {
        // 部署记录永久保留，不可删除（用户裁决：台账记录用于审查）。
        // 不再调用 prune_inactive()。
        // 失败兜底收敛（2026-12-03）：具体阶段的失败由 stage_fail 上报，
        // 终态 Failed 由 deploy_with_progress 统一兜底，这里不再重复补 Failed。
        self.prepare_inner(evaluated, req, sink)
    }
    /// 执行部署，并在每个阶段上报进度。
    ///
    /// `sink` 是在**持有网关锁的状态下**被调用的（部署全程 `&self`），
    /// 因此实现必须极轻：只写内存里的任务表，不做网络/磁盘 IO。
    /// 否则几 GB 的下载期间会把整个 API 拖死。
    ///
    /// 阶段语义见 [`crate::progress`]。
    pub fn deploy_with_progress(
        &self,
        req: &DeploymentRequest,
        sink: crate::progress::ProgressSink<'_>,
    ) -> MnResult<DeploymentPlan> {
        let result = self.deploy_inner(req, sink);
        // 失败统一在这里上报：主体里有十几处 `return Err`，逐个埋点既
        // 啰嗦又容易漏——漏掉的那条会表现为「进度条永远卡在某一步」。
        if let Err(e) = &result {
            sink(
                crate::progress::DeployStage::Failed,
                crate::progress::StageOutcome::Failed,
                format!("{e}"),
            );
        }
        result
    }
    /// 部署主体（一次跑完：模型已在本地时用）。
    ///
    /// 实现上就是「prepare + commit」背靠背，中间不插下载。
    pub(crate) fn deploy_inner(
        &self,
        req: &DeploymentRequest,
        sink: crate::progress::ProgressSink<'_>,
    ) -> MnResult<DeploymentPlan> {
        use crate::progress::DeployStage;

        // 新部署开始，重置阶段顺序闸门（按线程隔离，避免同线程连续部署串扰）。
        crate::progress::reset_stage_order();

        // 部署记录永久保留，不可删除（用户裁决：台账记录用于审查）。
        // 不再调用 prune_inactive()。
        let evaluated = self.evaluate(req)?;
        stage_enter(
            sink,
            DeployStage::Assessing,
            "正在解析模型元数据并评估所需算力资源",
        );
        stage_done(sink, DeployStage::Assessing, assessed_detail(&evaluated));

        match self.prepare_with_progress(evaluated, req, sink)? {
            PreparedDeployment::Cloud(prepared) => self.commit_cloud(*prepared, sink),
        }
    }
    /// 「准备」阶段主体：唯一性检查 → 引擎检查 → 选择设备 → 落台账。
    pub(crate) fn prepare_inner(
        &self,
        evaluated: Evaluated,
        req: &DeploymentRequest,
        sink: crate::progress::ProgressSink<'_>,
    ) -> MnResult<PreparedDeployment> {
        use crate::progress::{DeployStage, StageOutcome};

        // ---- 云端部署必须有远端下载地址 ----
        //
        // UI 的「部署」对已下载到本地的模型走 `/api/deploy`，这条路径没有
        // 下载流程，`req.model_download` 是空的。云端部署要求「远端自己下」，
        // 所以这里从模型台账回填登记时保存的直连地址；台账里也没有时，
        // 保持为空并由 `deploy_cloud` 给出明确错误（不偷偷上传本地文件）。
        let mut req_owned;
        let req = if req.model_download.is_none() && req.target.forces_cloud() {
            let from_index = self
                .models
                .get(&req.model)
                .ok()
                .flatten()
                .and_then(|m| m.remote_url.map(|url| (url, m.spec.file_size_bytes)));
            if let Some((url, size)) = from_index {
                req_owned = req.clone();
                req_owned.model_download = Some(crate::assess::ModelDownloadSpec {
                    url,
                    expected_bytes: Some(size).filter(|s| *s > 0),
                    expected_sha256: None,
                });
                &req_owned
            } else {
                req
            }
        } else {
            req
        };

        // ---- 0. 同一模型只允许一个活跃实例 ----
        //
        // 为什么必须在这里拦：部署会占用端口、显存/内存与（云端）计费额度。
        // 同一模型起两个实例既浪费资源，又让「停止」语义变得含糊
        // （停哪个？）。因此按**模型 ID** 做唯一性约束。
        //
        // 判定用「模型 ID 相同 + 状态为活跃」，而不是「模型名相同」：
        // 同家族不同量化（q4_k_m / q4_0）是不同的模型，允许各跑一个。
        let wanted_id = mangosteen_core::model::ModelEntry::derive_id(
            &evaluated.spec.name,
            evaluated.spec.quant,
            req.alias.as_deref(),
        );
        // 部署前清理同模型的历史残留记录：UI 的 pull 和直接 /api/deploy
        // 都必须经过同一条清理路径。否则旧的 Ready/Provisioning 台账会被
        // 唯一性检查误判为活跃实例，直接返回"已有同 GPU 型号实例"，
        // 实际新部署根本没有开始。
        // 只停止该模型自己的进程、释放端口并移除台账；远端模型文件和实例
        // 保留，后续下载阶段会校验并复用资源。
        //
        // 在 purge 前先保留同模型历史端口对，部署时直接复用，
        // 避免端口重新分配导致跳变（历史用 11435/8080，新部署却分到 11436/8081）。
        // 但只有当该本地端口**未被其它活跃部署占用**时才允许复用——历史脏台账
        // 可能都写着 11435，盲目复用会让多个模型抢同一个本地隧道端口。
        let active_local_ports: std::collections::BTreeSet<u16> = self
            .state
            .list()?
            .into_iter()
            .filter(|rec| rec.status.is_active())
            .filter_map(|rec| rec.plan.cloud.as_ref().map(|c| c.local_port))
            .collect();
        let reuse_port_pair = self
            .state
            .list()?
            .iter()
            .find(|rec| {
                let id = mangosteen_core::model::ModelEntry::derive_id(
                    &rec.plan.model.name,
                    rec.plan.model.quant,
                    rec.plan.model.alias.as_deref(),
                );
                id == wanted_id
            })
            .and_then(|rec| {
                let c = rec.plan.cloud.as_ref()?;
                (c.local_port != 0 && !active_local_ports.contains(&c.local_port))
                    .then_some((c.local_port, c.engine_port))
            });
        self.purge_model_deployments(&wanted_id)?;

        for rec in self.state.list()? {
            if !rec.status.is_active() {
                continue;
            }
            let running_id = mangosteen_core::model::ModelEntry::derive_id(
                &rec.plan.model.name,
                rec.plan.model.quant,
                rec.plan.model.alias.as_deref(),
            );
            if running_id == wanted_id {
                // 只有「同一模型 + 同一 GPU 型号」才互相冲突。
                // 用户明确选择了另一种 GPU（例如当前活跃的是 P40、
                // 本次选择 V100S），必须允许创建新实例，不能把旧实例
                // 的存在错误地变成「请先停止」阻断。
                let same_gpu = match (
                    req.gpu_model.as_deref().filter(|s| !s.trim().is_empty()),
                    rec.plan.cloud.as_ref().map(|c| c.gpu_model.as_str()),
                ) {
                    (Some(want), Some(actual)) => actual.eq_ignore_ascii_case(want),
                    // 无法严格确认型号时不能假定匹配，避免 P40 被当成 V100S。
                    _ => false,
                };
                if !same_gpu {
                    continue;
                }
                return Err(MnError::bad_request(format!(
                    "模型 `{wanted_id}` 已有同 GPU 型号的活跃实例（{}，端口 {}）。\
                     若要重新启动，请先停止该实例",
                    rec.plan.id,
                    rec.plan
                        .local_access_port()
                        .map(|p| p.to_string())
                        .unwrap_or_else(|| "—".into())
                )));
            }
        }

        // ---- 0.5 引擎可用性检查 ----
        //
        // 判断依据是「注册表里有没有这个引擎的插件」，而不是在网关里
        // 维护一份「哪些引擎能用」的名单——后者每接一个框架都要改本文件。
        //
        // 未适配的引擎必须**明确拒绝并说明**，绝不假装能跑：
        // 假装的结果是用户等到超时才发现根本没有服务在监听。
        let engine = self.config().local.engine;
        // 按推理名称（InferenceEngine::id()，与设置页下发值一致）选插件：
        // 未注册就明确拒绝，不写引擎专属名单。
        if self.engines_registry.by_name(engine.id()).is_none() {
            return Err(MnError::bad_request(format!(
                "当前推理引擎为 {}，但该引擎尚未适配（未注册插件）。\n\
                 请在设置页改用已支持的引擎（如 llama.cpp / Strata / vLLM），\
                 或使用命令行工具自行启动 {}。",
                engine.display_name(),
                engine.display_name()
            )));
        }

        // ---- 1. Searching：云端搜索（按价格升序输出可用 GPU 规格）----
        stage_enter(sink, DeployStage::Searching, "正在查询可用云端 GPU 规格...");
        let candidates = match self.cloud_searching(&evaluated, req, sink) {
            Ok(c) => c,
            Err(e) => {
                stage_fail(sink, DeployStage::Searching, e.to_string());
                return Err(e);
            }
        };
        stage_done(
            sink,
            DeployStage::Searching,
            format!("云端可用候选 {} 个，已按价格升序排列", candidates.len()),
        );

        // ---- 2. 决策：远端节点（云端/已保存设备）----
        //
        // 产品层面仅部署到远端节点（本地推理交给 Ollama）。
        stage_enter(
            sink,
            DeployStage::Selecting,
            "正在选择部署节点（已保存设备优先）",
        );

        let reason = LOCAL_REMOVED.to_string();
        let mut cloud_plan = match self.scheduler().build_cloud_plan(&evaluated, req, &reason) {
            Ok(p) => p,
            Err(e) => {
                sink(DeployStage::Selecting, StageOutcome::Failed, e.to_string());
                return Err(e);
            }
        };
        cloud_plan.search_candidates = Some(candidates);

        // ---- 端口对分配：local_port + engine_port 绑定 ----
        //
        // 优先复用台账中同模型的历史端口对（若有），保证端口不跳变；
        // 否则分配新的 (local_port, engine_port) 对：
        //   local_port = 11435 + N, engine_port = 8080 + N
        let (local_port, engine_port) = if let Some((lp, ep)) = reuse_port_pair {
            // 复用路径：台账已有完整端口对，直接复用
            (lp, ep)
        } else {
            // 新模型：分配新的端口对
            self.allocate_port_pair()
        };
        cloud_plan.local_port = local_port;
        cloud_plan.engine_port = engine_port;
        cloud_plan.engine.port = engine_port;
        // 独占监听端口：优先取模板声明（同引擎多 bundle 如 H3 / SDXL 各自独立端口），
        // 否则回退引擎能力表的固定端口。编排层只经插件接口查询，不认识具体引擎。
        let fixed = mangosteen_engine::plugin_for(engine)
            .and_then(|p| p.declared_port(&cloud_plan.engine.extra_args))
            .or_else(|| mangosteen_engine::engine_capabilities(engine).fixed_port);
        if let Some(fixed) = fixed {
            cloud_plan.engine_port = fixed;
            cloud_plan.engine.port = fixed;
        }

        let device = self.resolve_device(req);
        let why = LOCAL_REMOVED.to_string();
        // 远端模型下载和节点配置由 prepare_cloud 按严格顺序执行：
        // 先等待实例创建并完成节点配置，再在节点侧下载模型。这里不能提前
        // 下载阶段由 prepare 内部在节点确认后上报，随后直接进入启动阶段。
        self.prepare_cloud(cloud::PrepareCloudParams {
            evaluated: &evaluated,
            cloud_plan,
            trail: Vec::new(),
            why_cloud: &why,
            device,
            config_template_text: req.config_template_text.as_deref(),
            sink,
        })
    }

    /// 为新部署分配 `(local_port, remote_port)` 端口对。
    ///
    /// ## 映射规则
    ///
    /// `local_port = 11435 + N`，`remote_port = 8080 + N`，N 从 0 开始递增。
    /// **本地端口全局唯一**：只看 `local_port` 是否被占用，不按
    /// `(local_port, engine_port)` 端口对比较——因为媒体/音频引擎的远端
    /// 端口由模板独占声明（8001/8002/8189/8188 等），不再随 N 递增。
    ///
    /// ## 分配策略
    ///
    /// 1. 扫描台账中所有活跃部署的 `local_port`；
    /// 2. 找最小未被活跃部署占用、且本机 loopback 可绑定的偏移量 N；
    /// 3. 返回 `(11435+N, 8080+N)`。
    ///
    /// 只有 `ready` / `provisioning` 的记录才算占用——`stopped` / `failed`
    /// 的记录已释放端口，不阻塞新分配。
    pub(crate) fn allocate_port_pair(&self) -> (u16, u16) {
        let used_locals: std::collections::BTreeSet<u16> = self
            .state
            .list()
            .unwrap_or_default()
            .into_iter()
            .filter(|r| r.status.is_active())
            .filter_map(|r| r.plan.cloud.as_ref().map(|c| c.local_port))
            .collect();
        Self::pick_port_pair(&used_locals)
    }

    /// 纯函数版端口选择：跳过活跃部署占用的本地端口与本机已监听端口。
    fn pick_port_pair(used_locals: &std::collections::BTreeSet<u16>) -> (u16, u16) {
        const LOCAL_BASE: u16 = 11435;
        const REMOTE_BASE: u16 = 8080;
        const MAX_PORTS: u32 = 565; // 11435..=11999 对应 8080..=8644

        for n in 0..MAX_PORTS {
            let local = LOCAL_BASE + n as u16;
            if used_locals.contains(&local) {
                continue;
            }
            // 避开网关自身监听端口（如 11516）与其它本机进程占用的端口
            if std::net::TcpListener::bind(("127.0.0.1", local)).is_err() {
                continue;
            }
            return (local, REMOTE_BASE + n as u16);
        }

        // 端口耗尽时退回基准（让启动阶段报错而非分配阶段）
        (LOCAL_BASE, REMOTE_BASE)
    }

    /// 生成部署 ID。
    pub(crate) fn new_deployment_id(&self, evaluated: &Evaluated) -> String {
        let seq = self.next_seq();
        // 展示名优先用别名（与 API 模型名一致，如 qwen2.5-0.5b），
        // 没有别名时回落到规格名（如 qwen2.5-0.5b-instruct）
        let display_name = evaluated
            .spec
            .alias
            .as_deref()
            .unwrap_or(&evaluated.spec.name);
        format!(
            "dep-{:x}{:03x}",
            mangosteen_core::time::now_unix_millis(),
            seq & 0xfff
        ) + &format!("-{}", sanitize(display_name))
    }

    /// 解析本次部署的实际引擎，用于选卡阶段排除引擎内核不支持的 GPU 型号。
    /// 优先级：显式 `req.engine` → 模板正文 `engine:` → 内置 default 模板 `engine:`。
    pub(crate) fn request_engine(req: &DeploymentRequest) -> Option<InferenceEngine> {
        if let Some(e) = req.engine {
            return Some(e);
        }
        let model = req.model_id.as_deref().unwrap_or(&req.model);
        req.config_template_text
            .as_deref()
            .and_then(|t| mangosteen_models::resolve(model, t).ok())
            .or_else(|| {
                mangosteen_models::builtin_default_template(model)
                    .and_then(|t| mangosteen_models::resolve(model, t).ok())
            })
            .and_then(|s| s.engine)
            .and_then(|name| mangosteen_engine::plugin_for_name(&name).map(|p| p.engine()))
    }

    /// Searching 阶段：调本地已配置云厂商驱动查询可用 GPU 规格，
    /// 按价格升序排列输出候选列表。
    ///
    /// 仅列出候选、不创建资源。结果供后续 Starting/Selecting 复用，
    /// 避免重复调用厂商 API。
    fn cloud_searching(
        &self,
        evaluated: &Evaluated,
        req: &DeploymentRequest,
        _sink: crate::progress::ProgressSink<'_>,
    ) -> MnResult<Vec<SearchCandidate>> {
        let cloud = self.cloud();
        let Some(orchestrator) = cloud.as_ref() else {
            // 没有配置云服务商：返回空候选，Searching 阶段正常结束，
            // 后续 Selecting 会尝试已保存设备（若无也会失败）。
            return Ok(Vec::new());
        };

        let (all, _latencies) = match orchestrator.collect_candidates() {
            Ok(v) => v,
            Err(_) => return Ok(Vec::new()), // 厂商查询全部失败：返回空候选
        };

        // 构造约束：从评估结果和请求中提取资源需求
        let constraints = SelectionConstraints {
            min_vram_bytes: evaluated
                .assessment
                .requirement
                .total_bytes()
                .saturating_div(2), // 粗略按一半作为显存下限，避免过度过滤
            min_memory_bytes: evaluated.assessment.requirement.total_bytes(),
            min_disk_bytes: evaluated
                .spec
                .file_size_bytes
                .saturating_mul(2)
                .max(50 << 30),
            max_price_per_hour: req.max_price_per_hour,
            allowed_providers: Vec::new(),
            allowed_regions: Vec::new(),
            excluded_gpu_models: Self::request_engine(req)
                .map(|e| {
                    mangosteen_engine::unsupported_gpu_models(e)
                        .iter()
                        .map(|s| (*s).to_string())
                        .collect()
                })
                .unwrap_or_default(),
            require_stock: self.config().scheduler.require_stock,
        };

        // 按价格升序排序（满足硬约束的候选）
        let ordered = constraints.cheapest_first(&all);

        Ok(ordered
            .into_iter()
            .map(|(provider, spec)| SearchCandidate {
                provider,
                spec_id: spec.spec_id.clone(),
                gpu_model: spec.spec.gpu.model.clone(),
                region: spec.region.clone(),
                price_per_hour: spec.price.per_hour_cny,
                vram_bytes: spec.spec.gpu.total_vram_bytes(),
                stock: spec.stock,
            })
            .collect())
    }
}

#[cfg(test)]
mod port_allocation_tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn local_port_is_globally_unique_even_when_engine_ports_differ() {
        // 两个活跃部署都写着 11435，但远端端口不同（8001/8002/8189）：
        // 新部署绝不能拿到已占用的本地端口；远端端口按同序号顺延。
        // 不固定断言 11436，因为本机可能已有活跃隧道监听该端口。
        let used: BTreeSet<u16> = [11435].into_iter().collect();
        let (local, remote) = Orchestrator::pick_port_pair(&used);
        assert!(!used.contains(&local), "local port {local} 与活跃部署重叠");
        assert_eq!(local as u32 - 11435, remote as u32 - 8080);
        // 不在此处断言 bind：并行单测 `skips_locally_bound_ports` 会临时占用
        // 回环端口，绑定成功与否由该单测单独覆盖，避免同进程端口竞争抖动。
    }

    #[test]
    fn skips_locally_bound_ports() {
        let bound = (11435..=11999).find_map(|p| {
            std::net::TcpListener::bind(("127.0.0.1", p))
                .ok()
                .map(|l| (p, l))
        });
        let Some((port, listener)) = bound else {
            return;
        };
        let (local, _) = Orchestrator::pick_port_pair(&BTreeSet::new());
        assert_ne!(local, port);
        drop(listener);
    }
}
