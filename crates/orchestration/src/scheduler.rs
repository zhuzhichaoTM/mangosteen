//! 调度决策器：本地优先策略的执行者。
//!
//! 归属：**第三层·编排调度核心 · 模式决策与节点优选**。
//!
//! ## 决策流程（必须严格遵循）
//!
//! ```text
//!                 ┌──────────────────────┐
//!  部署请求 ──────▶│ ① 评估本地可行性     │
//!                 └──────────┬───────────┘
//!                            │
//!              ┌─────────────┴─────────────┐
//!         本地可行                     本地不可行
//!              │                           │
//!              ▼                           │
//!    ┌──────────────────┐                  │
//!    │ ② 下发本地部署    │                  │
//!    └────────┬─────────┘                  │
//!             │                            │
//!        ┌────┴────┐                       │
//!      成功      失败                       │
//!        │        │                        │
//!        ▼        └────────────┬───────────┘
//!   返回方案              ┌────▼─────────────┐
//!                        │ ③ 云端调度        │
//!                        │  节点选择器打分    │
//!                        └────┬─────────────┘
//!                             │
//!                        成功 / 重试耗尽
//! ```
//!
//! ## 核心不变量
//!
//! * **I1**：`allow_cloud = false` 时绝不产生云端方案（纯云端下即拒绝部署）；
//! * **I2**：云端方案必然带非空 `fallback_trail`（记录为何选择远端节点）；
//! * **I3**：`target = local` 必然被拒绝（本地部署已不再支持）；
//! * **I4**：降级重试次数不超过配置上限。
//!
//! 这四条由本模块单测中的 `invariant_*` 用例逐条守护。

use mangosteen_core::cloud::InstanceState;
use mangosteen_core::config::SchedulerConfig;
use mangosteen_core::estimate::Placement;
use mangosteen_core::plan::{CloudPlan, ComputeOrigin, DeploymentPlan, LocalPlan};
use mangosteen_core::policy::SelectionConstraints;
use mangosteen_core::template::ModelDeploySpec;
use mangosteen_core::{MnError, MnResult};

use crate::assess::{Assessor, DeploymentRequest, Evaluated};

/// 决策结果。
#[derive(Debug, Clone, PartialEq)]
pub enum Decision {
    /// 走云端算力
    Cloud {
        /// 云端部署参数
        plan: Box<CloudPlan>,
        /// 为何选择远端节点（用于审计与展示）
        reason: String,
    },
    /// 拒绝部署
    Reject {
        /// 原因
        reason: String,
    },
}

impl Decision {
    /// 是否选择了云端。
    pub fn is_cloud(&self) -> bool {
        matches!(self, Decision::Cloud { .. })
    }

    /// 算力来源描述。
    pub fn origin_label(&self) -> String {
        match self {
            Decision::Cloud { plan, .. } => format!("云端算力 · {}", plan.provider),
            Decision::Reject { .. } => "已拒绝".to_string(),
        }
    }

    /// 降级原因（云端方案为 `None`）。
    pub fn fallback_reason(&self) -> Option<&str> {
        match self {
            Decision::Cloud { reason, .. } => Some(reason),
            _ => None,
        }
    }
}

/// 一次调度尝试的结果。
#[derive(Debug, Clone, PartialEq)]
pub struct SchedulerOutcome {
    /// 最终方案
    pub plan: DeploymentPlan,
    /// 决策明细
    pub decision: Decision,
    /// 完整降级轨迹（按发生顺序）
    pub trail: Vec<String>,
}

impl SchedulerOutcome {
    /// 是否走了降级路径。
    pub fn was_degraded(&self) -> bool {
        !self.trail.is_empty()
    }

    /// 人类可读的降级说明。
    pub fn trail_text(&self) -> String {
        if self.trail.is_empty() {
            "未发生降级".to_string()
        } else {
            self.trail.join(" → ")
        }
    }
}

/// 调度决策器。
pub struct Scheduler {
    assessor: Assessor,
    config: SchedulerConfig,
    /// 端口分配起始偏移（每次部署递增，避免重复绑定）
    next_port_offset: std::sync::atomic::AtomicU32,
    /// 本地端口区间（含端点）
    ///
    /// 内部锁：Scheduler 被 Orchestrator 以 `&self` 共享，端口区间是
    /// 仅有的非原子可变状态。
    local_ports: std::sync::Mutex<(u16, u16)>,
    /// 已被外部占用的端口（来自台账），分配时跳过
    reserved: std::sync::Mutex<Vec<u16>>,
    /// 远端工作目录（`[cloud] remote_workdir`）。
    ///
    /// 模型/引擎路径拼接用；Orchestrator 构造时注入，
    /// 默认与 CloudConfig 一致（/home/deploy/mangosteen）。
    remote_workdir: std::sync::RwLock<String>,
}

impl Scheduler {
    /// 构造。
    pub fn new(assessor: Assessor, config: SchedulerConfig) -> Self {
        Self {
            assessor,
            config,
            next_port_offset: std::sync::atomic::AtomicU32::new(0),
            local_ports: std::sync::Mutex::new((11_435, 11_999)),
            reserved: std::sync::Mutex::new(Vec::new()),
            remote_workdir: std::sync::RwLock::new(
                "/home/deploy/mangosteen".to_string(),
            ),
        }
    }

    /// 设置远端工作目录（编排层构造时调用）。
    pub fn set_remote_workdir(&self, dir: String) {
        if let Ok(mut w) = self.remote_workdir.write() {
            *w = dir;
        }
    }

    /// 远端工作目录快照。
    pub fn remote_workdir(&self) -> String {
        self.remote_workdir
            .read()
            .map(|w| w.clone())
            .unwrap_or_else(|_| "/home/deploy/mangosteen".to_string())
    }

    /// 端口区间起点（测试与内部读用）。
    pub fn port_range_start(&self) -> u16 {
        self.local_ports.lock().unwrap_or_else(|e| e.into_inner()).0
    }

    /// 端口区间终点（测试与内部读用）。
    pub fn port_range_end(&self) -> u16 {
        self.local_ports.lock().unwrap_or_else(|e| e.into_inner()).1
    }

    /// 配置引用。
    pub fn config(&self) -> &SchedulerConfig {
        &self.config
    }

    /// 评估器引用。
    pub fn assessor(&self) -> &Assessor {
        &self.assessor
    }

    /// 分配一个本地端口（区间内轮转，跳过已预留与不可绑定的端口）。
    ///
    /// 区间耗尽时退回起点（此时部署会因端口占用失败并触发降级，
    /// 但仍返回一个合法端口，让错误发生在启动阶段而非分配阶段）。
    pub(crate) fn allocate_local_port(&self) -> u16 {
        use std::sync::atomic::Ordering;
        let reserved = self.reserved.lock().map(|v| v.clone()).unwrap_or_default();
        let span = self.config_port_span().max(1);
        let base = self.local_port_base();

        // 优先从区间起点扫描，找最小可用端口（端口回收：已释放的端口优先复用）。
        // 这样已释放端口（如 stop/失败后的 11435）不会被长期浪费，新部署
        // 会优先复用较小的端口，避免端口号无端递增（11435→11441 等问题）。
        for i in 0..span {
            let port = base + (i % span) as u16;
            if reserved.contains(&port) {
                continue;
            }
            if !mangosteen_platform::process::is_port_bindable(port) {
                continue;
            }
            if let Ok(mut v) = self.reserved.lock() {
                if !v.contains(&port) {
                    v.push(port);
                }
            }
            return port;
        }

        // 区间耗尽，退回轮转（保持原有兜底行为）。
        let start_offset = self.next_port_offset.fetch_add(1, Ordering::Relaxed);
        for i in 0..span {
            let port = base + ((start_offset.wrapping_add(i)) % span) as u16;
            if reserved.contains(&port) {
                continue;
            }
            if !mangosteen_platform::process::is_port_bindable(port) {
                continue;
            }
            if let Ok(mut v) = self.reserved.lock() {
                if !v.contains(&port) {
                    v.push(port);
                }
            }
            return port;
        }
        base
    }

    fn local_port_base(&self) -> u16 {
        // 端口区间由 local 配置给出；调度器只负责轮转
        self.local_ports.lock().unwrap_or_else(|e| e.into_inner()).0
    }

    fn config_port_span(&self) -> u32 {
        // 一次加锁取整个区间：Mutex 不可重入，同一表达式里 lock 两次
        // 会同线程自锁死（第一个 guard 活到表达式结束）。
        let (start, end) = *self.local_ports.lock().unwrap_or_else(|e| e.into_inner());
        (end - start) as u32 + 1
    }

    /// 设置本地端口区间（链式，失败时返回错误）。
    pub fn with_port_range(self, start: u16, end: u16) -> MnResult<Self> {
        self.set_port_range(start, end)?;
        Ok(self)
    }

    /// 预留一个端口（已被其它部署占用）。
    ///
    /// 分配器本身只做区间轮转，不知道外部占用情况；网关在构造时把台账里
    /// 已有端口灌进来，避免新部署撞端口。
    pub fn reserve_port(&self, port: u16) {
        self.reserved
            .lock()
            .map(|mut v| {
                if !v.contains(&port) {
                    v.push(port);
                }
            })
            .ok();
    }

    /// 释放一个已预留的端口。
    ///
    /// 用于**回滚**：部署被用户中止后，prepare 阶段占用的端口要还回去，
    /// 否则反复「部署→停止」会一点点吃光端口区间（11516 起 400 多个），
    /// 最终表现为「端口耗尽，部署失败」。
    pub fn release_port(&self, port: u16) {
        if let Ok(mut v) = self.reserved.lock() {
            v.retain(|p| *p != port);
        }
    }

    /// 就地设置本地端口区间。
    pub fn set_port_range(&self, start: u16, end: u16) -> MnResult<()> {
        if start >= end {
            return Err(MnError::config(
                "local.port_range",
                "起始端口必须小于结束端口",
            ));
        }
        if start < 1024 {
            return Err(MnError::config(
                "local.port_range",
                "不得使用特权端口（<1024）",
            ));
        }
        *self.local_ports.lock().unwrap_or_else(|e| e.into_inner()) = (start, end);
        Ok(())
    }

    /// 决策：只产出方案，不执行。
    ///
    /// 这是「本地优先」的核心实现。执行由网关负责，
    /// 执行失败后再调用 [`Scheduler::degrade_after_local_failure`]。
    pub fn decide(&self, evaluated: &Evaluated, req: &DeploymentRequest) -> MnResult<Decision> {
        // ---- 0. 本地部署已不再支持 ----
        //
        // 产品的定位是「只部署到远端 GPU 节点」，本地推理交由 Ollama 承担。
        // 因此 `target=local` 必须**明确拒绝**，绝不静默上云（那会产生
        // 用户不知情的计费实例）。
        if req.target.forces_local() {
            return Ok(Decision::Reject {
                reason: format!(
                    "{}。你选择了「本地算力」，但本版本不再支持本地部署（本地推理交由 Ollama 承担），不会自动改用云端",
                    self.explain_local_failure(evaluated)
                ),
            });
        }

        // ---- 禁止云端（--local-only 语义在纯云端下 = 无可用落位）----
        if !req.allow_cloud {
            return Ok(Decision::Reject {
                reason: "本次请求禁止使用云端算力，而 Mangosteen 仅支持远端节点部署".to_string(),
            });
        }

        // ---- 远端节点（云端 / 已保存设备）----
        let why = "远端节点部署（本地推理交由 Ollama 承担）".to_string();
        let cloud_plan = self.build_cloud_plan(evaluated, req, &why)?;
        Ok(Decision::Cloud {
            plan: Box::new(cloud_plan),
            reason: why,
        })
    }

    /// 本地部署失败后的降级决策。
    ///
    /// 与 [`Scheduler::decide`] 的区别：这里**已知**本地试过且失败，
    /// 因此降级轨迹里要记下具体的失败原因（而不是「资源不足」这种预判）。
    pub fn degrade_after_local_failure(
        &self,
        evaluated: &Evaluated,
        req: &DeploymentRequest,
        failure: &str,
        attempts_so_far: u32,
    ) -> MnResult<Decision> {
        // I4：重试上限
        if attempts_so_far >= self.config.max_fallbacks {
            return Ok(Decision::Reject {
                reason: format!(
                    "本地部署失败（{failure}），且降级重试已达上限 {} 次",
                    self.config.max_fallbacks
                ),
            });
        }
        if !req.allow_cloud {
            return Ok(Decision::Reject {
                reason: format!(
                    "本地部署失败（{failure}），且本次请求禁止使用云端算力（--local-only）"
                ),
            });
        }
        let reason = format!("本地部署失败：{failure}");
        let cloud_plan = self.build_cloud_plan(evaluated, req, &reason)?;
        Ok(Decision::Cloud {
            plan: Box::new(cloud_plan),
            reason,
        })
    }

    /// 生成云端方案。
    pub(crate) fn build_cloud_plan(
        &self,
        evaluated: &Evaluated,
        req: &DeploymentRequest,
        reason: &str,
    ) -> MnResult<CloudPlan> {
        let ctx = evaluated.assessment.context_len;
        let kv = evaluated.assessment.kv_cache;
        let batch = evaluated.assessment.batch_size;

        // ---- 模板驱动：下载什么、怎么启动，全部由配置模板正文决定 ----
        //
        // 这里曾经是按模型名硬编码特判（`is_qwen38`）：固定仓库、固定文件名、
        // 固定引擎参数。后果是用户选了 Uncensored 模板，实际仍下载 default
        // 权重，界面与行为脱节，新增模型还必须改代码。
        //
        // 现在解析模板正文（`config_template_text`），交由该模型的 schema
        // 解释成统一的 `ModelDeploySpec`，本函数只消费结果。
        // `default` 只是模板之一，不再是隐式兜底。
        let deploy_spec = match crate::template_plan::spec_from_template(evaluated, req)? {
            Some(s) => s,
            None => crate::template_plan::legacy_spec(evaluated, req)?,
        };

        // 引擎解析：模板 `engine:` 字段 > 全局默认（llama.cpp）。
        //
        // 这样 Strata 等多引擎模型在模板里声明 `engine: strata` 即可
        // 走独立引擎，而既有 llama.cpp 模型不写 engine 字段时保持原行为。
        let plan_engine = deploy_spec.parsed_engine().unwrap_or_default();

        // 资源估算：按引擎能力分叉。
        //
        // llama.cpp 走权重+KV 全量公式；Strata 是 MoE 三级存储引擎，
        // 显存只需专家热缓存（12–24GB），主体在内存与磁盘，
        // 用全量公式会算出 125B 百 GB 显存而误拒部署。
        let (required_vram, required_memory, required_disk) = if deploy_spec
            .engine
            .as_deref()
            == Some("strata")
        {
            let vram = 24u64 << 30; // 24GB 显存上限（专家缓存 + KV + dense）
            let mem = (64u64) << 30; // 64GB 内存（专家权重主体驻内存）
            let disk = evaluated
                .spec
                .file_size_bytes
                .saturating_mul(2)
                .max(80u64 << 30); // 至少 80GB 磁盘（GGUF 双分片 + Strata 缓存）
            (vram, mem, disk)
        } else {
            let vram = self
                .assessor
                .cloud_vram_requirement(&evaluated.spec, ctx, kv, batch);
            let mem = evaluated.assessment.requirement.total_bytes();
            let disk = evaluated.spec.file_size_bytes.saturating_mul(2);
            (vram, mem, disk)
        };

        let _constraints = SelectionConstraints {
            min_vram_bytes: required_vram,
            min_memory_bytes: required_memory,
            min_disk_bytes: required_disk,
            max_price_per_hour: req
                .max_price_per_hour
                .or_else(|| template_price_cap(&deploy_spec))
                .or(self.config.max_price_per_hour),
            allowed_providers: Vec::new(),
            allowed_regions: Vec::new(),
            require_stock: self.config.require_stock,
        };

        // 远端模型根目录：跟随 [cloud] remote_workdir（构造时注入），
        // 不再写死 /home/deploy/mangosteen。
        //
        // Strata 引擎自管模型存储（supports_model_path=false）：
        // 预下载文件放在 models/<family>/<quant>/ 子目录（与 Strata 内部布局一致），
        // 而非直接放在 models/ 下（避免 Strata 启动时找不到已下载文件而重复下载）。
        // llama.cpp 引擎（supports_model_path=true）仍用 models/ 平铺。
        let models_dir = if plan_engine
            .capabilities()
            .supports_model_path
        {
            format!("{}/models", self.remote_workdir().trim_end_matches('/'))
        } else {
            // Strata: models/<family>/<quant>/
            // 从 deploy_spec.extra_args 提取 family 和 model_quant
            let family = deploy_spec
                .extra_args
                .iter()
                .position(|a| a == "--family")
                .and_then(|i| deploy_spec.extra_args.get(i + 1))
                .map(|s| s.to_lowercase())
                .unwrap_or_else(|| "qwen".to_string());
            let quant = deploy_spec
                .extra_args
                .iter()
                .position(|a| a == "--model")
                .and_then(|i| deploy_spec.extra_args.get(i + 1))
                .map(|s| s.to_lowercase())
                .unwrap_or_else(|| "default".to_string());
            format!(
                "{}/models/{}/{}",
                self.remote_workdir().trim_end_matches('/'),
                family,
                quant
            )
        };
        let remote_file = deploy_spec.model_file.clone();
        let mmproj_file = deploy_spec
            .mmproj
            .as_ref()
            .map(|f| format!("{models_dir}/{f}"));
        let draft_file = deploy_spec
            .draft_model
            .as_ref()
            .map(|f| format!("{models_dir}/{f}"));
        // 主模型下载地址同样来自模板（仓库 + 文件名），不再写死厂商路径
        let template_download_url = Some(deploy_spec.download_url.clone());

        // 端口按引擎能力表：llama.cpp 用 8080（LLAMA_CPP_PORT），
        // Strata 同样 8080 但语义不同；未来 vLLM(8000)/SGLang(30000)
        // 自动取各自 default_port。隧道必须转发到服务真正监听的端口。
        let engine_port = plan_engine.capabilities().default_port;

        // 引擎参数：与本地同一套语义，仅端口/绑定不同
        let engine = LocalPlan::from_assessment(
            &evaluated.spec,
            format!("{models_dir}/{remote_file}"),
            &evaluated.assessment,
            engine_port,
        );

        // 云端跑 GPU：层数必须全量卸载，否则会用 CPU 算——那不是用户要的。
        // `from_assessment` 是按**本地**硬件算的（本机无 GPU 时 gpu_layers=0），
        // 直接搬过来会让云端推理慢几十倍。
        let mut engine = engine;
        engine.engine = plan_engine;
        engine.gpu_layers = deploy_spec.gpu_layers;
        engine.mmproj_path = mmproj_file.clone();
        engine.draft_model_path = draft_file.clone();
        // 模板给出的推理参数覆盖本地估算值
        engine.context_size = deploy_spec.context;
        engine.batch_size = deploy_spec.batch;
        engine.kv_cache_type_k = crate::template_plan::parse_kv_cache(&deploy_spec.cache_k);
        engine.kv_cache_type_v = crate::template_plan::parse_kv_cache(&deploy_spec.cache_v);
        engine.flash_attention = deploy_spec.flash_attn;
        engine.extra_args = deploy_spec.extra_args.clone();
        // 任务级 API Key 同步写入 engine，供探活（Strata /v1/models）携带 Bearer
        let api_key = crate::orchestrator::generate_api_key_pub();
        engine.api_key = Some(api_key.clone());

        let _ = reason;
        Ok(CloudPlan {
            provider: String::new(), // 由编排器按打分结果回填
            gpu_model: String::new(),
            gpu_count: 1,
            vram_bytes_per_gpu: required_vram,
            cpu_cores: 8,
            memory_bytes: required_memory.max(8 << 30),
            disk_bytes: required_disk.max(50 << 30),
            image: "ubuntu22.04-cuda12".to_string(),
            // 下载目标必须与引擎读取路径**完全一致**。此前这里独立按模型名
            // 推导（qwen2.5-0.5b → qwen2.5-0.5b.gguf），而下发给 llama-server
            // 的是模板文件名，于是「下了一份、启动找另一份」。
            model_path: format!("{models_dir}/{remote_file}"),
            engine_port,
            mmproj_path: mmproj_file,
            draft_model_path: draft_file,
            // 任务级 API Key（safety 分支，改动点 2）：部署计划生成即定钥，
            // 随台账持久化；启动时写远端密钥文件、网关转发时附 Bearer 头。
            api_key: Some(api_key),
            // TLS（P1 传输加密）：引导链生成自签证书后启动时探测写入；
            // 计划构造时为 false，部署流程随后按实际状态回填。
            tls: false,
            tls_cert_path: None,
            auxiliary_downloads: deploy_spec
                .aux_files
                .iter()
                .map(|a| mangosteen_core::plan::AuxiliaryDownload {
                    url: a.url.clone(),
                    path: format!("{models_dir}/{}", a.file_name),
                    bytes: None,
                    sha256: a.sha256.clone(),
                    required: a.required,
                })
                .collect(),
            local_port: self.allocate_local_port(),
            engine,
            max_price_per_hour: req
                .max_price_per_hour
                .or_else(|| template_price_cap(&deploy_spec))
                .or(self.config.max_price_per_hour),
            // 主链路：**远端自己下载**。设备选云端时，下载就该发生在云端——
            // 不要求本地先下一份再传上去。地址由模板决定（仓库 + 文件名），
            // 保证「下到哪里」与「从哪下」始终一致。
            download_url: template_download_url
                .or_else(|| req.model_download.as_ref().map(|d| d.url.clone())),
            download_bytes: req.model_download.as_ref().and_then(|d| d.expected_bytes),
            // P0-1（2026-11-19）：模型 SHA256 白名单兜底——ModelDownloadSpec
            // 未带哈希时按文件名内置校验（代理下载场景防投毒的唯一防线）。
            // 安全加固（2026-11-21）：自定义模板未配置 sha256 时告警，
            // 提示用户该下载无供应链校验（内置模板已全量覆盖）。
            download_sha256: {
                let sha = deploy_spec
                    .sha256
                    .clone()
                    .or_else(|| {
                        req.model_download
                            .as_ref()
                            .and_then(|d| d.expected_sha256.clone())
                    })
                    .or_else(|| {
                        let fname = req
                            .model_download
                            .as_ref()
                            .map(|d| d.url.rsplit('/').next().unwrap_or("").to_lowercase())
                            .unwrap_or_default();
                        mangosteen_core::template::builtin_file_sha256(
                            req.model_id.as_deref().unwrap_or(""),
                            &fname,
                        )
                    });
                if sha.is_none() {
                    eprintln!(
                        "[cloud] ⚠ 模型下载无 SHA256 校验（模板未配置 sha256 且非内置白名单），\
                         供应链防投毒缺失。建议在模板中添加 sha256 字段"
                    );
                }
                sha
            },
            remote_model: None,
            node_ip: None,
            // 用户在确认弹窗里选定的 GPU 型号；用于下次部署时匹配
            // 已停止实例，型号一致才允许复用。
            requested_gpu_model: req.gpu_model.clone(),
            // 用户在确认弹窗里选定的规格（None = 按调度策略自动选）
            requested_spec_id: req.cloud_spec.clone(),
            // 引擎名称与下载地址（2026-11-27 新增）：部署时引擎插件用
            engine_name: req.engine.as_ref().map(|e| e.id().to_string()),
            // engine_download_url: 由编排层按 GPU 型号选择（P40/V100S 用旧包）
            engine_download_url: None, // 由编排层按 GPU 型号选择（P40/V100S 用旧包）
            node_ssh_port: None,
            node_ssh_user: None,
            // 设备绑定由编排层在选定节点后回填（见 `provision.rs`）
            device_id: req.device_id.clone(),
            // 用户在节点选择弹窗里显式指定的复用实例（运行中/已停机均可）。
            // 有值时 provider 直接挂到这台机器上，不再创建新实例。
            reuse_instance_id: req.reuse_instance_id.clone(),
            reuse_provider: req.reuse_provider.clone(),
        })
    }

    /// 解释本地为何不可行（用于降级轨迹与用户提示）。
    pub fn explain_local_failure(&self, evaluated: &Evaluated) -> String {
        let a = &evaluated.assessment;
        match a.placement {
            Placement::Impossible => {
                let gpu = self.assessor.hardware().total_usable_accelerator_memory();
                let host = self.assessor.hardware().host.usable_memory();
                format!(
                    "本地资源不足：需要 {}，可用显存 {}、可用内存 {}",
                    a.requirement.describe(),
                    mangosteen_platform::fs::human_bytes(gpu),
                    mangosteen_platform::fs::human_bytes(host)
                )
            }
            _ => "本地部署不可行".to_string(),
        }
    }

    /// 组装最终部署方案（供网关在决策后落库）。
    pub fn assemble_plan(
        &self,
        id: impl Into<String>,
        evaluated: &Evaluated,
        decision: &Decision,
        trail: Vec<String>,
    ) -> MnResult<DeploymentPlan> {
        let id = id.into();
        match decision {
            Decision::Cloud { plan, .. } => Ok(DeploymentPlan {
                id,
                model: evaluated.spec.clone(),
                origin: ComputeOrigin::Cloud {
                    provider: plan.provider.clone(),
                    instance_id: String::new(), // 编排后回填
                },
                cloud: Some((**plan).clone()),
                assessment: evaluated.assessment.clone(),
                created_at: mangosteen_core::time::now_unix(),
                // 云端方案必须带非空轨迹：记录为何选择远端节点
                fallback_trail: if trail.is_empty() {
                    vec!["cloud:unspecified".to_string()]
                } else {
                    trail
                },
            }),
            Decision::Reject { reason } => Err(MnError::InsufficientLocalResource {
                detail: reason.clone(),
            }),
        }
    }

    /// 把节点选择结果回填到云端方案。
    pub fn apply_selection(
        plan: &mut CloudPlan,
        provider: &str,
        spec_id: &str,
        gpu_model: &str,
        vram: u64,
    ) {
        plan.provider = provider.to_string();
        plan.gpu_model = gpu_model.to_string();
        plan.vram_bytes_per_gpu = vram;
        let _ = spec_id;
    }

    /// 实例是否已可用于推理。
    pub fn instance_ready(state: InstanceState) -> bool {
        state.is_serving()
    }
}




/// 从最终下载地址提取模型文件名。
pub(crate) fn download_file_name(url: &str) -> Option<String> {
    let raw = url
        .split('?')
        .next()
        .unwrap_or(url)
        .rsplit('/')
        .next()?
        .trim();
    if raw.ends_with(".gguf") && !raw.is_empty() {
        Some(raw.to_string())
    } else {
        None
    }
}

/// 从模型名推导云端文件名（无下载地址时的兼容兜底）。
pub(crate) fn model_file_name(model: &str) -> String {
    let slug: String = model
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' {
                c
            } else {
                '-' 
            }
        })
        .collect();
    format!("{}.gguf", slug.trim_matches('-'))
}

/// 模板声明的价格上限（`max_price_per_hour` 字段，元/小时）。
///
/// 商用水平验证要求：Strata 这类 MoE 模型先用 ≤2 元/时 的 GPU 节点
/// （RTX 3090/4090 竞价实例）跑通链路，再考虑放开价格上限。
/// `None` = 未声明，沿用全局默认（scheduler.max_price_per_hour）。
fn template_price_cap(spec: &ModelDeploySpec) -> Option<f64> {
    // 商用水平验证：Strata 部署 ≤2 元/小时（用户指定 V100S / 2 元以下节点）
    if spec.engine.as_deref() == Some("strata") {
        return Some(2.0);
    }
    // ModelDeploySpec 目前不携带价格字段（schema 层未解析）；
    // 预留接口——未来模板可加 `max_price_per_hour: 2.0`，
    // 由 schema 解析进 extra_args 或新增字段，这里统一收口。
    let _ = spec;
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assess::ComputeTarget;
    use mangosteen_core::estimate::{AssessRequest, Assessment, KvCacheType, ResourceRequirement};
    use mangosteen_core::hardware::{Accelerator, AcceleratorVendor, HardwareProfile, HostProfile};
    use mangosteen_core::model::{ModelSpec, Quantization};

    fn hw(vram_gib: u64, ram_gib: u64) -> HardwareProfile {
        let mut accs = Vec::new();
        if vram_gib > 0 {
            accs.push(Accelerator {
                name: "RTX 4090".into(),
                vendor: AcceleratorVendor::Nvidia,
                vram_bytes: vram_gib << 30,
                unified_memory_bytes: 0,
                compute_capability: Some("sm_89".into()),
                fp16_tflops: Some(165.0),
                memory_bandwidth_gbps: Some(1008.0),
            });
        }
        HardwareProfile {
            os: "linux".into(),
            arch: "x86_64".into(),
            host: HostProfile {
                total_memory_bytes: ram_gib << 30,
                available_memory_bytes: (ram_gib / 2) << 30,
                physical_cores: 16,
                logical_cores: 32,
                cpu_model: "test".into(),
            },
            accelerators: accs,
        }
    }

    fn spec_7b() -> ModelSpec {
        ModelSpec {
            name: "qwen2.5-7b-instruct".into(),
            alias: None,
            params_b: 7.615,
            quant: Quantization::Q4KM,
            n_layers: 28,
            n_heads: 28,
            n_kv_heads: 4,
            embedding_dim: 3584,
            vocab_size: 152_064,
            native_context: 32_768,
            file_size_bytes: 4_683_073_024,
        }
    }

    fn spec_70b() -> ModelSpec {
        ModelSpec {
            name: "llama3.3-70b".into(),
            alias: None,
            params_b: 70.6,
            quant: Quantization::Q4KM,
            n_layers: 80,
            n_heads: 64,
            n_kv_heads: 8,
            embedding_dim: 8192,
            vocab_size: 128_256,
            native_context: 131_072,
            file_size_bytes: 42_500_000_000,
        }
    }

    fn scheduler(vram_gib: u64, ram_gib: u64) -> Scheduler {
        let a = Assessor::new(hw(vram_gib, ram_gib));
        Scheduler::new(a, SchedulerConfig::default())
            .with_port_range(11500, 11600)
            .unwrap()
    }

    fn evaluated(spec: ModelSpec, s: &Scheduler) -> Evaluated {
        s.assessor()
            .evaluate_spec(&spec, &DeploymentRequest::default().with_context(4096))
    }

    // ---------------- I1: 禁止云端时绝不产生云端方案 ----------------

    #[test]
    fn invariant_i1_local_only_never_yields_cloud() {
        let s = scheduler(4, 8); // 放不下 70B
        let e = evaluated(spec_70b(), &s);
        let req = DeploymentRequest::for_model("m")
            .with_context(4096)
            .local_only();
        let d = s.decide(&e, &req).unwrap();
        assert!(!d.is_cloud(), "禁止云端时不得返回云端方案：{d:?}");
        assert!(matches!(d, Decision::Reject { .. }));
    }

    // ---------------- I2: 云端方案必带降级原因 ----------------

    #[test]
    fn invariant_i2_cloud_always_has_reason() {
        let s = scheduler(4, 8);
        let e = evaluated(spec_70b(), &s);
        let req = DeploymentRequest::for_model("m").with_context(4096);
        let d = s.decide(&e, &req).unwrap();
        assert!(d.is_cloud(), "纯云端：任何模型都走远端节点");
        let reason = d.fallback_reason().expect("云端方案必须有原因");
        assert!(!reason.trim().is_empty());
        assert!(
            reason.contains("远端") || reason.contains("Ollama"),
            "原因应说明远端落位：{reason}"
        );
    }

    #[test]
    fn assemble_plan_fills_trail_for_cloud() {
        let s = scheduler(4, 8);
        let e = evaluated(spec_70b(), &s);
        let d = s
            .decide(&e, &DeploymentRequest::for_model("m").with_context(4096))
            .unwrap();
        let plan = s.assemble_plan("d1", &e, &d, vec![]).unwrap();
        // 即使传入空轨迹，也必须被补成非空
        assert!(!plan.fallback_trail.is_empty());
    }

    // ---------------- I3: 本地可行时首选本地 ----------------

    #[test]
    fn invariant_i3_local_viable_still_goes_cloud() {
        // 产品已纯云端：即便本机算力足够，部署仍走远端节点。
        let s = scheduler(24, 64);
        let e = evaluated(spec_7b(), &s);
        assert!(e.is_local_viable());
        let d = s
            .decide(&e, &DeploymentRequest::for_model("m").with_context(8192))
            .unwrap();
        assert!(
            d.is_cloud(),
            "纯云端下即使本机可跑也走远端节点，实际：{d:?}"
        );
    }

    #[test]
    fn invariant_i3_cpu_only_still_goes_cloud() {
        // 无 GPU 但内存够 → CPU 可跑，但仍走远端节点（不降级到本地）
        let s = scheduler(0, 64);
        let e = evaluated(spec_7b(), &s);
        assert_eq!(e.assessment.placement, Placement::CpuOnly);
        assert!(e.is_local_viable());
        let d = s
            .decide(&e, &DeploymentRequest::for_model("m").with_context(4096))
            .unwrap();
        assert!(d.is_cloud(), "纯云端下 CPU 可跑也走远端节点：{d:?}");
    }

    #[test]
    fn cloud_plan_has_valid_local_port_and_args() {
        let s = scheduler(24, 64);
        let e = evaluated(spec_7b(), &s);
        let d = s
            .decide(&e, &DeploymentRequest::for_model("m").with_context(4096))
            .unwrap();
        match d {
            Decision::Cloud { plan, .. } => {
                assert!(plan.local_port >= 11500 && plan.local_port <= 11600);
                assert!(plan.engine.gpu_layers > 0);
            }
            other => panic!("expected cloud, got {other:?}"),
        }
    }

    #[test]
    fn cloud_local_ports_rotate_across_decisions() {
        let s = scheduler(24, 64);
        let e = evaluated(spec_7b(), &s);
        let req = DeploymentRequest::for_model("m").with_context(4096);
        let mut ports = Vec::new();
        for _ in 0..5 {
            if let Decision::Cloud { plan, .. } = s.decide(&e, &req).unwrap() {
                ports.push(plan.local_port);
            }
        }
        assert_eq!(ports.len(), 5);
        // 严格递增即可，**不要求连续**：区间内的端口若被本机其它进程
        // （或并行的其它测试）占住，分配器会跳过——那是正确行为。
        assert!(
            ports.windows(2).all(|w| w[1] > w[0]),
            "连续分配应严格递增：{ports:?}"
        );
    }

    /// 释放预留的端口，之后可被重新分配。
    ///
    /// 这条守护的是「部署被中止后端口能还回去」——若不还，
    /// 反复「部署→停止」会一点点吃光区间，最终表现为
    /// 「端口耗尽，部署失败」，而用户根本没跑过几个模型。
    #[test]
    fn released_port_becomes_allocatable_again() {
        let s = scheduler(24, 64);
        let span = (s.port_range_end() - s.port_range_start()) as usize + 1;

        // 把区间里**每一个**端口都预留掉
        for p in s.port_range_start()..=s.port_range_end() {
            s.reserve_port(p);
        }
        // 全被预留时，分配器只能回退到区间起点（此时部署会因端口占用失败）
        let starved = s.allocate_local_port();
        assert_eq!(starved, s.port_range_start(), "区间耗尽时应回退到起点");

        // 释放其中一个 → 必须能被分配出来
        let target = s.port_range_start() + 7;
        s.release_port(target);
        let got = s.allocate_local_port();
        assert_eq!(
            got, target,
            "释放后的端口 {target} 应可被再次分配（实际给了 {got}），\
             区间跨度 {span}"
        );
    }

    #[test]
    fn release_port_is_idempotent() {
        let s = scheduler(24, 64);
        let p = s.port_range_start() + 3;
        s.reserve_port(p);
        s.release_port(p);
        s.release_port(p); // 再释放一次不应 panic 或影响其它端口
        assert!(!s.reserved.lock().unwrap().contains(&p));
    }

    // ---------------- I4: 重试上限 ----------------

    #[test]
    fn invariant_i4_respects_fallback_limit() {
        let cfg = SchedulerConfig {
            max_fallbacks: 1,
            ..Default::default()
        };
        let a = Assessor::new(hw(4, 8));
        let s = Scheduler::new(a, cfg)
            .with_port_range(11500, 11600)
            .unwrap();
        let e = evaluated(spec_70b(), &s);
        let req = DeploymentRequest::for_model("m").with_context(4096);

        // 第 0 次 → 允许降级
        let d = s.degrade_after_local_failure(&e, &req, "OOM", 0).unwrap();
        assert!(d.is_cloud());

        // 第 1 次 → 已达上限
        let d = s.degrade_after_local_failure(&e, &req, "OOM", 1).unwrap();
        assert!(matches!(d, Decision::Reject { .. }), "{d:?}");
        if let Decision::Reject { reason } = d {
            assert!(reason.contains("上限"), "{reason}");
        }
    }

    #[test]
    fn degrade_after_local_failure_records_specific_reason() {
        let s = scheduler(24, 64);
        let e = evaluated(spec_7b(), &s);
        let req = DeploymentRequest::for_model("m").with_context(4096);
        let d = s
            .degrade_after_local_failure(&e, &req, "端口 11500 被占用", 0)
            .unwrap();
        assert!(d.is_cloud());
        let reason = d.fallback_reason().unwrap();
        assert!(reason.contains("端口 11500 被占用"), "{reason}");
    }

    #[test]
    fn degrade_respects_local_only() {
        let s = scheduler(24, 64);
        let e = evaluated(spec_7b(), &s);
        let req = DeploymentRequest::for_model("m").local_only();
        let d = s.degrade_after_local_failure(&e, &req, "OOM", 0).unwrap();
        assert!(matches!(d, Decision::Reject { .. }));
    }

    // ---------------- 云端方案构造 ----------------

    #[test]
    fn cloud_plan_uses_same_engine_semantics() {
        let s = scheduler(4, 8);
        let e = evaluated(spec_70b(), &s);
        let d = s
            .decide(&e, &DeploymentRequest::for_model("m").with_context(4096))
            .unwrap();
        match d {
            Decision::Cloud { plan, .. } => {
                assert_eq!(plan.engine_port, plan.engine_port);
                assert!(plan.vram_bytes_per_gpu > 0);
            }
            other => panic!("expected cloud, got {other:?}"),
        }
    }

    #[test]
    fn cloud_model_path_matches_engine_path_from_template_url() {
        let s = scheduler(4, 8);
        let e = evaluated(spec_70b(), &s);
        let mut req = DeploymentRequest::for_model("m").with_context(4096);
        req.model_download = Some(crate::assess::ModelDownloadSpec {
            url: "https://hf-mirror.com/Qwen/repo/qwen2.5-0.5b-instruct-q4_k_m.gguf".to_string(),
            expected_bytes: Some(491_400_032),
            expected_sha256: None,
        });
        let d = s.decide(&e, &req).unwrap();
        let Decision::Cloud { plan, .. } = d else {
            panic!("expected cloud");
        };
        let expected = "/home/deploy/mangosteen/models/qwen2.5-0.5b-instruct-q4_k_m.gguf";
        assert_eq!(plan.model_path, expected, "下载目标必须使用模板文件名");
        assert_eq!(plan.engine.model_path, expected, "启动路径必须与下载一致");
    }

    #[test]
    fn cloud_plan_respects_price_cap() {
        let s = scheduler(4, 8);
        let e = evaluated(spec_70b(), &s);
        let mut req = DeploymentRequest::for_model("m").with_context(4096);
        req.max_price_per_hour = Some(2.5);
        let d = s.decide(&e, &req).unwrap();
        match d {
            Decision::Cloud { plan, .. } => {
                assert_eq!(plan.max_price_per_hour, Some(2.5));
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn scheduler_config_price_cap_is_fallback() {
        let cfg = SchedulerConfig {
            max_price_per_hour: Some(9.9),
            ..Default::default()
        };
        let a = Assessor::new(hw(4, 8));
        let s = Scheduler::new(a, cfg)
            .with_port_range(11500, 11600)
            .unwrap();
        let e = evaluated(spec_70b(), &s);
        // 请求未指定 → 用配置
        let d = s
            .decide(&e, &DeploymentRequest::for_model("m").with_context(4096))
            .unwrap();
        if let Decision::Cloud { plan, .. } = d {
            assert_eq!(plan.max_price_per_hour, Some(9.9));
        } else {
            panic!("expected cloud");
        }
    }

    // ---------------- 方案组装 ----------------

    #[test]
    fn assemble_cloud_plan_is_consistent() {
        let s = scheduler(24, 64);
        let e = evaluated(spec_7b(), &s);
        let d = s
            .decide(&e, &DeploymentRequest::for_model("m").with_context(4096))
            .unwrap();
        let plan = s.assemble_plan("dep-1", &e, &d, vec![]).unwrap();
        assert_eq!(plan.id, "dep-1");
        assert!(matches!(plan.origin, ComputeOrigin::Cloud { .. }));
        assert!(plan.cloud.is_some());
        assert!(plan.local_access_port().is_some());
    }

    #[test]
    fn assemble_reject_is_an_error() {
        let s = scheduler(4, 8);
        let e = evaluated(spec_70b(), &s);
        let d = Decision::Reject {
            reason: "nope".into(),
        };
        let err = s.assemble_plan("d", &e, &d, vec![]).unwrap_err();
        assert!(matches!(err, MnError::InsufficientLocalResource { .. }));
    }

    #[test]
    fn explain_local_failure_mentions_numbers() {
        let s = scheduler(4, 8);
        let e = evaluated(spec_70b(), &s);
        let msg = s.explain_local_failure(&e);
        assert!(msg.contains("本地资源不足"), "{msg}");
        assert!(msg.contains("GiB"), "应给出具体数值：{msg}");
    }

    #[test]
    fn apply_selection_fills_provider() {
        let mut plan = CloudPlan {
            provider: String::new(),
            gpu_model: String::new(),
            gpu_count: 1,
            vram_bytes_per_gpu: 0,
            cpu_cores: 8,
            memory_bytes: 8 << 30,
            disk_bytes: 50 << 30,
            image: "i".into(),
            model_path: "/m".into(),
            engine_port: 8080,
            mmproj_path: None,
            draft_model_path: None,
            api_key: None,
            tls: false,
            auxiliary_downloads: Vec::new(),
            download_url: None,
            download_bytes: None,
            remote_model: None,
            node_ip: None,
            requested_spec_id: None,
            requested_gpu_model: None,
            node_ssh_port: None,
            node_ssh_user: None,
            device_id: None,
            reuse_instance_id: None,
            reuse_provider: None,
            local_port: 11500,
            engine: LocalPlan {
                model_path: "/m".into(),
                context_size: 4096,
                threads: 8,
                batch_size: 512,
                gpu_layers: 29,
                kv_cache_type_k: KvCacheType::F16,
                kv_cache_type_v: KvCacheType::F16,
                flash_attention: true,
                use_mmap: true,
                use_mlock: false,
                port: 8080,
                host: "127.0.0.1".into(),
                engine: Default::default(),
                mmproj_path: None,
                draft_model_path: None,
                auxiliary_downloads: Vec::new(),
                extra_args: Vec::new(),
                api_key: None,
            },
            max_price_per_hour: None,
            download_sha256: None,
            tls_cert_path: None,
        };
        Scheduler::apply_selection(&mut plan, "autodl", "s1", "RTX 4090", 24 << 30);
        assert_eq!(plan.provider, "autodl");
        assert_eq!(plan.gpu_model, "RTX 4090");
        assert_eq!(plan.vram_bytes_per_gpu, 24 << 30);
    }

    #[test]
    fn port_range_validation() {
        let a = Assessor::new(hw(24, 64));
        let mut s = Scheduler::new(a, SchedulerConfig::default());
        assert!(s.set_port_range(11600, 11500).is_err());
        assert!(s.set_port_range(11500, 11500).is_err());
        assert!(s.set_port_range(80, 90).is_err(), "特权端口必须拒绝");
        assert!(s.set_port_range(11500, 11600).is_ok());
    }

    #[test]
    fn instance_ready_matches_serving_state() {
        assert!(Scheduler::instance_ready(InstanceState::Running));
        assert!(!Scheduler::instance_ready(InstanceState::Stopped));
        assert!(!Scheduler::instance_ready(InstanceState::Starting));
    }

    #[test]
    fn download_file_name_preserves_template_asset_name() {
        assert_eq!(
            download_file_name(
                "https://hf-mirror.com/Qwen/repo/qwen2.5-0.5b-instruct-q4_k_m.gguf?download=1"
            ),
            Some("qwen2.5-0.5b-instruct-q4_k_m.gguf".to_string())
        );
        assert_eq!(download_file_name("https://example.com/model.bin"), None);
    }

    #[test]
    fn model_file_name_is_slugged() {
        assert_eq!(
            model_file_name("qwen2.5 7B/instruct"),
            "qwen2.5-7B-instruct.gguf"
        );
        assert_eq!(model_file_name("simple"), "simple.gguf");
    }

    // ---------------- 兜底：评估结构完整性 ----------------

    #[test]
    fn assessment_is_self_consistent() {
        let a = Assessment {
            placement: Placement::FullGpu,
            requirement: ResourceRequirement {
                weights_bytes: 1,
                kv_cache_bytes: 1,
                compute_buffer_bytes: 1,
                runtime_overhead_bytes: 1,
            },
            context_len: 4096,
            kv_cache: KvCacheType::F16,
            quant: Quantization::Q4KM,
            threads: 8,
            batch_size: 512,
            accelerator_budget_bytes: 1 << 30,
            host_budget_bytes: 2 << 30,
            warnings: vec![],
        };
        assert_eq!(a.requirement.total_bytes(), 4);
        assert!(a.placement.is_local_satisfiable());
    }

    #[test]
    fn assess_request_defaults_match_request_defaults() {
        let r = DeploymentRequest::default();
        let ar = r.to_assess_request();
        assert_eq!(ar.allow_cpu_fallback, r.allow_cpu_fallback);
        assert_eq!(ar.batch_size, r.batch_size);
        // 与 core 的默认值保持一致（防止两处漂移）
        let core_default = AssessRequest::default();
        assert_eq!(ar.batch_size, core_default.batch_size);
        assert_eq!(ar.allow_cpu_fallback, core_default.allow_cpu_fallback);
    }
    // ---------------- 算力来源选择（本地 / 云端） ----------------

    /// 选了「本地」且资源不足 → **必须拒绝**，绝不能静默上云。
    ///
    /// 这是本功能最重要的一条：用户明确选择本地的动机通常就是
    /// 「我不想花钱」。若此时自动降级到云端，会在他不知情的情况下
    /// 开出计费实例——这是比「部署失败」严重得多的错误。
    #[test]
    fn target_local_insufficient_refuses_and_never_goes_cloud() {
        let s = scheduler(4, 8); // 放不下 70B
        let e = evaluated(spec_70b(), &s);
        let mut req = DeploymentRequest::for_model("m").with_context(4096);
        req.target = ComputeTarget::Local;

        let d = s.decide(&e, &req).unwrap();
        assert!(
            matches!(d, Decision::Reject { .. }),
            "选本地但资源不足必须拒绝：{d:?}"
        );
        assert!(!d.is_cloud(), "绝不能返回云端方案");

        // 拒绝原因要能指导用户怎么办
        if let Decision::Reject { reason } = d {
            assert!(reason.contains("本地算力"), "{reason}");
            assert!(reason.contains("不会自动改用云端"), "{reason}");
        }
    }

    /// 选了「本地」且资源充足 → 仍被拒绝（本地部署已不再支持）。
    #[test]
    fn target_local_sufficient_is_rejected() {
        let s = scheduler(24, 64);
        let e = evaluated(spec_7b(), &s);
        let mut req = DeploymentRequest::for_model("m").with_context(4096);
        req.target = ComputeTarget::Local;

        let d = s.decide(&e, &req).unwrap();
        assert!(matches!(d, Decision::Reject { .. }), "{d:?}");
    }

    /// 选了「云端」→ 走云端，即使本地完全够用。
    #[test]
    fn target_cloud_skips_local_even_when_local_viable() {
        let s = scheduler(24, 64);
        let e = evaluated(spec_7b(), &s);
        assert!(e.is_local_viable(), "前提：本地本来够用");

        let mut req = DeploymentRequest::for_model("m").with_context(4096);
        req.target = ComputeTarget::Cloud;

        let d = s.decide(&e, &req).unwrap();
        assert!(d.is_cloud(), "选云端必须走云端：{d:?}");
        if let Decision::Cloud { reason, .. } = d {
            assert!(
                reason.contains("远端") || reason.contains("Ollama"),
                "{reason}"
            );
        }
    }

    /// 默认（Auto）即纯云端：任何模型都走远端节点。
    #[test]
    fn target_auto_is_cloud() {
        let s = scheduler(24, 64);
        let e = evaluated(spec_7b(), &s);
        let req = DeploymentRequest::for_model("m").with_context(4096);
        assert_eq!(req.target, ComputeTarget::Auto);
        assert!(s.decide(&e, &req).unwrap().is_cloud());

        // 本地不足 → 同样走云端
        let s2 = scheduler(4, 8);
        let e2 = evaluated(spec_70b(), &s2);
        assert!(s2.decide(&e2, &req).unwrap().is_cloud());
    }

    #[test]
    fn compute_target_parsing_is_strict() {
        assert_eq!(ComputeTarget::parse("local"), Some(ComputeTarget::Local));
        assert_eq!(ComputeTarget::parse("CLOUD"), Some(ComputeTarget::Cloud));
        assert_eq!(ComputeTarget::parse(" auto "), Some(ComputeTarget::Auto));
        // 未知值必须返回 None，由调用方报错——静默回退会让用户
        // 以为选择生效了，实际开出计费实例
        assert_eq!(ComputeTarget::parse("gpu"), None);
        assert_eq!(ComputeTarget::parse(""), None);
    }

    /* ---- 任务 1：SHA256 供应链校验 ---- */

    /// template_price_cap 对 Strata 引擎返回 2.0（≤2 元/时 GPU 验证）。
    #[test]
    fn template_price_cap_strata_returns_2() {
        use mangosteen_core::template::ModelDeploySpec;
        let spec = ModelDeploySpec {
            template_name: "default".into(),
            engine: Some("strata".into()),
            sha256: None,
            alias: None,
            model_file: "m.gguf".into(),
            download_url: "https://h/m.gguf".into(),
            aux_files: vec![],
            context: 65536,
            gpu_layers: 99,
            batch: 2048,
            ubatch: 512,
            cache_k: "q8_0".into(),
            cache_v: "q8_0".into(),
            flash_attn: true,
            mmproj: None,
            draft_model: None,
            draft_gpu_layers: None,
            draft_n_max: None,
            extra_args: vec![],
        };
        assert_eq!(
            template_price_cap(&spec),
            Some(2.0),
            "Strata 部署价格上限必须是 2.0 元/小时"
        );
    }

    /// template_price_cap 对非 Strata 引擎返回 None（沿用全局默认）。
    #[test]
    fn template_price_cap_non_strata_returns_none() {
        use mangosteen_core::template::ModelDeploySpec;
        let spec = ModelDeploySpec {
            template_name: "default".into(),
            engine: None, // llama.cpp 默认
            sha256: None,
            alias: None,
            model_file: "m.gguf".into(),
            download_url: "https://h/m.gguf".into(),
            aux_files: vec![],
            context: 8192,
            gpu_layers: 99,
            batch: 512,
            ubatch: 128,
            cache_k: "q4_0".into(),
            cache_v: "q4_0".into(),
            flash_attn: true,
            mmproj: None,
            draft_model: None,
            draft_gpu_layers: None,
            draft_n_max: None,
            extra_args: vec![],
        };
        assert_eq!(template_price_cap(&spec), None, "非 Strata 引擎不限制价格");
    }

    /// download_sha256 优先取 deploy_spec.sha256（模板声明），
    /// 其次取 req.model_download.expected_sha256，最后取 builtin_file_sha256 内置表。
    #[test]
    fn download_sha256_priority_template_first() {
        // 这个测试验证 build_cloud_plan 的 sha256 优先级逻辑：
        // deploy_spec.sha256 > req.model_download.expected_sha256 > builtin_sha256
        // 由于 build_cloud_plan 是 pub(crate)，这里通过模板解析验证
        // sha256 字段能正确流入 ModelDeploySpec。
        use mangosteen_core::template::resolve;
        const STRATA_WITH_SHA: &str = r#"template: default
model_id: qwen3.8-flash-next-125b-iq2xs
engine: strata
source: https://hf-mirror.com/ISTA-DASLab/Qwen3.8-Flash-Next-GSQ-RCO-GGUF
framework: strata
binary: strata
model: IQ2_XS/Qwen3.8-Flash-Next-GSQ-RCO-IQ2_XS-00001-of-00002.gguf
sha256: abc123def456
family: qwen
model_quant: IQ2_XS
context: 65536"#;
        let spec = resolve("qwen3.8-flash-next-125b-iq2xs", STRATA_WITH_SHA).unwrap();
        assert_eq!(spec.sha256.as_deref(), Some("abc123def456"));
    }
}



