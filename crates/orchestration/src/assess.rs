//! 资源评估引擎。
//!
//! 归属：**第三层·编排调度核心 · 模型资源评估**。
//!
//! ## 输入输出
//!
//! ```text
//! 输入：部署请求（模型 + 上下文诉求 + 是否允许 CPU 回退）
//!      硬件快照（由平台适配层采集，可缓存）
//! 输出：Assessment（可行性 + 落位形态 + 最优参数 + 告警）
//! ```
//!
//! ## 与 `mangosteen_core::estimate` 的分工
//!
//! * `core::estimate` 是**纯函数算法**（不读文件、不碰硬件）；
//! * 本模块是**编排层**：读 GGUF 拿真实架构参数 → 调纯函数算法 →
//!   把结果包装成带上下文的决策依据。
//!
//! 这样算法可以 100% 单测，编排层只需测「参数是否正确传递」。

use std::path::{Path, PathBuf};

use mangosteen_core::estimate::{self, AssessRequest, Assessment, KvCacheType, Placement};
use mangosteen_core::gguf;
use mangosteen_core::hardware::HardwareProfile;
use mangosteen_core::model::ModelSpec;
use mangosteen_core::{MnError, MnResult};
use serde::{Deserialize, Serialize};
/// 用户指定的算力落位。
///
/// Mangosteen 只把模型部署到远端 GPU 节点（云端实例 + 已保存 SSH 设备），
/// 本地推理交由 Ollama 承担。因此 `Local` 已不再被支持——请求它会在
/// 决策阶段被明确拒绝（绝不静默降级产生计费）；`Auto` 与 `Cloud` 都走云端。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ComputeTarget {
    /// 自动：纯云端（产品已不再支持本地部署）
    #[default]
    Auto,
    /// 本地：已不再支持，请求会被拒绝
    Local,
    /// 强制云端：资源全部在远端 GPU 节点
    Cloud,
}

impl ComputeTarget {
    /// 从字符串解析（HTTP 入参）。`auto`/`cloud`/`local` 都能解析，
    /// 但 `local` 在决策阶段会被拒绝（见 [`crate::Scheduler::decide`]）。
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "auto" => Some(Self::Auto),
            "cloud" => Some(Self::Cloud),
            "local" => Some(Self::Local),
            _ => None,
        }
    }

    /// 是否强制本地（已不再支持，仅用于拒绝）。
    pub fn forces_local(self) -> bool {
        matches!(self, Self::Local)
    }

    /// 是否强制云端（含 `Auto`：产品已纯云端）。
    pub fn forces_cloud(self) -> bool {
        matches!(self, Self::Auto | Self::Cloud)
    }
}

/// 部署诉求。
///
/// 需要 `Clone`：`prepare` 与 `commit` 分成两段后，降级判据（
/// `target.forces_local()`）要在 commit 阶段再用一次，而两段之间可能
/// 已跨越下载（几十分钟）。传引用会让上层难以持有（下载线程需要
/// `'static`），克隆一份成本极低（几个字段）。
#[derive(Debug, Clone)]
pub struct DeploymentRequest {
    /// 模型 ID（台账中的 ID，或本地 GGUF 路径）
    pub model: String,
    /// 期望上下文长度。`None` 表示「尽量大」
    pub context_len: Option<u32>,
    /// 期望 KV 精度
    pub kv_cache: Option<KvCacheType>,
    /// 是否接受纯 CPU 回退
    pub allow_cpu_fallback: bool,
    /// 是否接受部分卸载
    pub allow_partial_offload: bool,
    /// 是否允许云端降级
    pub allow_cloud: bool,
    /// 最高可接受云端时价（元/小时）
    pub max_price_per_hour: Option<f64>,
    /// 批大小
    pub batch_size: u32,
    /// 用户指定的算力落位（默认 `Auto`：本地优先）
    pub target: ComputeTarget,
    /// UI 模型白名单 ID，用于选择完整配置模板。
    pub model_id: Option<String>,
    /// 模型文件的**远端下载信息**（云端直连下载用）。
    ///
    /// 设备选云端时，模型的下载应该发生在云端。这里带上「从哪下、多大」，
    /// 编排层才能把它写进云端方案，让远端自己下——而不是要求本地先下一份
    /// 再传上去。
    ///
    /// `None` 的情形：本地文件路径直接部署（`models add` 的产物）、或调用方
    /// 是 CLI/e2e 且没走下载流程。此时云端只能走「上传本地文件」的备选链路。
    pub model_download: Option<ModelDownloadSpec>,
    /// 用户显式选定的云端规格 ID（如 `V100S/1x10c/64g`）。
    ///
    /// UI 在云端确认弹窗里让用户挑 GPU 型号；选定后由此传给编排层，
    /// 编排层优先创建该规格。`None` 表示按调度策略自动选。
    pub cloud_spec: Option<String>,
    /// 用户选定的 GPU 型号（如 P40、V100S），用于已有实例复用匹配。
    pub gpu_model: Option<String>,
    /// 用户选定的**已有云端实例**（节点选择弹窗里列出的运行中/已停机机器）。
    ///
    /// 有值时部署**不再创建新实例**：直接复用这台机器（停机实例先开机）。
    /// 这是「方便节点复用」诉求的落点——用户明确挑了机器，就不该再开一台。
    pub reuse_instance_id: Option<String>,
    /// 复用目标实例所属的服务商驱动名（实例 ID 跨厂商不保证唯一，必须成对）。
    pub reuse_provider: Option<String>,
    /// 用户选定的**已保存设备**（设置页「设备列表」里的 SSH 节点）。
    ///
    /// 有值时**不创建云实例**：直接连上这台机器部署。它优先于
    /// [`Self::cloud_spec`]——用户明确指了机器，就不该再开一台新的
    /// 计费实例。
    pub device_id: Option<String>,
    /// 配置模板原文/名称之外的辅助模型下载清单。
    /// 模板解析后由网关传入，不能只停留在 UI 展示层。
    pub auxiliary_models: Vec<AuxiliaryModelSpec>,
    /// UI/调用方最终选定的配置模板名称（键名 b）。
    pub config_template: Option<String>,
    /// 配置模板**正文**（YAML 全文）。
    ///
    /// ## 为什么必须把正文传进来
    ///
    /// 模板是部署的唯一真源：下哪个仓库的哪个文件、用什么参数启动，
    /// 全部由正文决定。只传名称的话后端只能靠模型名硬编码特判，
    /// 用户选 Uncensored 却下载 default 权重的错配正是这么来的。
    ///
    /// 由 UI 提交（设置页是模板的唯一维护入口），后端解析后驱动下载与启动。
    pub config_template_text: Option<String>,
    /// 模型别名（自定义 API 调用时使用的模型名称）。
    ///
    /// 有值时，API 返回的模型列表和推理请求中使用此别名代替自动生成的模型 ID。
    /// 例如：`--alias qwen2.5-0.5b` → API 返回 `qwen2.5-0.5b` 而不是 `qwen2.5-0.5b-instruct:q4_k_m`。
    pub alias: Option<String>,
    /// 部署引擎（如 llama.cpp / Strata），`None` = 使用默认引擎。
    /// 部署时引擎插件负责下载/启动，编排层只负责调度触发。
    pub engine: Option<mangosteen_core::config::InferenceEngine>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AuxiliaryModelSpec {
    pub file_name: String,
    pub url: String,
}

/// 模型文件的远端下载信息。
#[derive(Debug, Clone, PartialEq)]
pub struct ModelDownloadSpec {
    /// 直连下载地址（由 `ModelSource::download_url` 拼出，与本地下载同规则）
    pub url: String,
    /// 期望字节数。`None` 表示未知，此时不做大小校验（不假装校验过）
    pub expected_bytes: Option<u64>,
    /// 期望 SHA256（P0-1 供应链防线，2026-11-19）：下载后远端强校验。
    /// `None` = 未知（仅非空 + GGUF 魔数校验）；已内置白名单：
    /// qwen2.5-0.5b Q4_K_M / qwen3.8-27b（default + Uncensored）。
    pub expected_sha256: Option<String>,
}

impl Default for DeploymentRequest {
    fn default() -> Self {
        Self {
            model: String::new(),
            context_len: None,
            kv_cache: None,
            allow_cpu_fallback: true,
            allow_partial_offload: true,
            allow_cloud: true,
            max_price_per_hour: None,
            batch_size: 512,
            target: ComputeTarget::Auto,
            model_download: None,
            model_id: None,
            cloud_spec: None,
            gpu_model: None,
            reuse_instance_id: None,
            reuse_provider: None,
            device_id: None,
            config_template: None,
            config_template_text: None,
            auxiliary_models: Vec::new(),
            alias: None,
            engine: None,
        }
    }
}

impl DeploymentRequest {
    /// 指定模型。
    pub fn for_model(model: impl Into<String>) -> Self {
        Self {
            model: model.into(),
            ..Default::default()
        }
    }

    /// 生效的模型别名（API 调用时使用的模型名称）。
    ///
    /// 优先级：
    /// 1. `alias`——用户显式传入 `--alias`；
    /// 2. `model_id`——模板注册名（如 `qwen2.5-0.5b`，与 UI 下拉框一致）；
    /// 3. `model`——用户命令行输入的模型名（文件路径除外）。
    ///
    /// 返回 Some 时作为 API 模型 ID 使用，让 curl 调用无需拼接量化后缀。
    pub fn effective_alias(&self) -> Option<String> {
        if let Some(a) = self.alias.as_deref().map(str::trim) {
            if !a.is_empty() {
                return Some(a.to_string());
            }
        }
        // 模板正文的 alias 字段（模板驱动部署的默认 API 模型名，
        // 如 qwen2.5-0.5b；让 curl 调用无需拼接量化后缀）
        if let Some(text) = self.config_template_text.as_deref() {
            if let Ok(raw) = mangosteen_models::parse_raw(text) {
                if let Some(a) = raw.get("alias").map(str::trim).filter(|s| !s.is_empty()) {
                    return Some(a.to_string());
                }
            }
        }
        if let Some(id) = self.model_id.as_deref().map(str::trim) {
            if !id.is_empty() {
                return Some(id.to_string());
            }
        }
        // 用户输入的模型名：非路径（不含 '/'、不以 .gguf 结尾）时可直接用作别名
        let m = self.model.as_str().trim();
        if !m.is_empty() && !m.contains('/') && !m.ends_with(".gguf") {
            return Some(m.to_string());
        }
        None
    }

    /// 指定上下文。
    pub fn with_context(mut self, ctx: u32) -> Self {
        self.context_len = Some(ctx);
        self
    }

    /// 禁止云端降级（用于「只想知道本地能不能跑」的查询场景）。
    pub fn local_only(mut self) -> Self {
        self.allow_cloud = false;
        self
    }

    /// 转成纯算法的请求参数。
    pub fn to_assess_request(&self) -> AssessRequest {
        AssessRequest {
            context_len: self.context_len,
            kv_cache: self.kv_cache,
            allow_cpu_fallback: self.allow_cpu_fallback,
            allow_partial_offload: self.allow_partial_offload,
            batch_size: self.batch_size,
        }
    }
}

/// 评估结果（带解析出的模型信息）。
#[derive(Debug, Clone, PartialEq)]
pub struct Evaluated {
    /// 解析出的模型规格
    pub spec: ModelSpec,
    /// 模型文件绝对路径（本地部署用）
    pub model_path: PathBuf,
    /// 评估结论
    pub assessment: Assessment,
}

impl Evaluated {
    /// 该模型是否能在**本机**直接承载（纯评估查询，不影响部署决策）。
    ///
    /// 注意：Mangosteen 只把模型部署到远端节点，本地推理交由 Ollama 承担，
    /// 因此该查询仅用于 `assess` 命令展示硬件能力，不参与「部署落位」决策。
    pub fn is_local_viable(&self) -> bool {
        self.assessment.placement.is_local_satisfiable()
    }

    /// 是否为「全量 GPU 卸载」这一最优形态。
    pub fn is_full_gpu(&self) -> bool {
        matches!(self.assessment.placement, Placement::FullGpu)
    }

    /// 一行摘要。
    pub fn summary(&self) -> String {
        format!(
            "{} · {} · ctx={} · {}",
            self.spec.name,
            self.assessment.placement.describe(self.spec.n_layers),
            self.assessment.context_len,
            self.assessment.requirement.describe()
        )
    }
}

/// 粗估兜底用的典型架构参数（7B 级稠密模型）。
///
/// 只在远端元数据预取失败时使用，见 [`Assessor::evaluate_estimated`]。
const ESTIMATE_LAYERS: u32 = 32;
const ESTIMATE_HEADS: u32 = 32;
const ESTIMATE_KV_HEADS: u32 = 8;
const ESTIMATE_EMBEDDING: u32 = 4096;
const ESTIMATE_VOCAB: u32 = 151_936;
const ESTIMATE_NATIVE_CTX: u32 = 32_768;

/// 资源评估引擎。
///
/// 缓存硬件快照：硬件不会在秒级内变化，而采集要跑外部命令（`nvidia-smi`），
/// 频繁调用会拖慢交互。
pub struct Assessor {
    hardware: HardwareProfile,
}

impl Assessor {
    /// 使用给定硬件快照。
    pub fn new(hardware: HardwareProfile) -> Self {
        Self { hardware }
    }

    /// 现场采集硬件。
    pub fn probe() -> Self {
        let probe = mangosteen_platform::hardware::probe();
        Self::new(probe.profile)
    }

    /// 硬件快照引用。
    pub fn hardware(&self) -> &HardwareProfile {
        &self.hardware
    }

    /// 评估一个**本地 GGUF 文件**。
    ///
    /// 已废弃：部署评估统一采用模板内置 `model_params`，不再读 GGUF 元数据。
    /// 保留此方法仅为向后兼容，新代码应走 `evaluate_spec`（模板兜底）或
    /// `evaluate_estimated`（纯粗估）。
    #[deprecated(note = "使用 evaluate_spec（模板参数）或 evaluate_estimated（纯粗估）代替")]
    pub fn evaluate_file(&self, path: &Path, req: &DeploymentRequest) -> MnResult<Evaluated> {
        let info = gguf::parse_file(path)?;
        let spec = mangosteen_core::model::model_spec_from_gguf(&info);
        spec.validate().map_err(|reason| MnError::GgufFormat {
            path: path.to_path_buf(),
            reason,
        })?;
        let assessment = estimate::assess(&spec, &self.hardware, &req.to_assess_request());
        Ok(Evaluated {
            spec,
            model_path: path.to_path_buf(),
            assessment,
        })
    }

    /// 评估一个**已知规格**（云端模型、或台账里已有记录的模型）。
    ///
    /// 不读文件，因此不校验磁盘存在性。
    pub fn evaluate_spec(&self, spec: &ModelSpec, req: &DeploymentRequest) -> Evaluated {
        let assessment = estimate::assess(spec, &self.hardware, &req.to_assess_request());
        Evaluated {
            spec: spec.clone(),
            model_path: PathBuf::new(),
            assessment,
        }
    }

    /// 用**远端预取的 GGUF 元数据**评估（模型尚未下载到本地）。
    ///
    /// 已废弃：部署评估统一采用模板内置 `model_params`，不再读 GGUF 元数据。
    /// 保留此方法仅为向后兼容，新代码应走 `evaluate_spec`（模板兜底）或
    /// `evaluate_estimated`（纯粗估）。
    #[deprecated(note = "使用 evaluate_spec（模板参数）或 evaluate_estimated（纯粗估）代替")]
    pub fn evaluate_remote(
        &self,
        info: &mangosteen_core::gguf::GgufInfo,
        req: &DeploymentRequest,
    ) -> Evaluated {
        self.evaluate_spec(&mangosteen_core::model::model_spec_from_gguf(info), req)
    }

    /// 仅凭「名字 + 量化 + 字节数」的**粗估**评估。
    ///
    /// ## 什么时候才用它
    ///
    /// 只在远端元数据预取失败（源不支持 Range、网络抖动）时兜底，
    /// 目的是**不让一次网络问题阻断整个部署**。调用方必须把结论标注为
    /// 「估算」，不能与精确评估混为一谈。
    ///
    /// ## 为什么架构参数取保守中位值
    ///
    /// 层数与 KV 头数决定 KV Cache 大小，而这两项从文件名与体积推不出来。
    /// 取「32 层 / 32 头 / 8 KV 头 / 4096 维」这组主流 7B 级稠密模型的
    /// 典型值：对多数模型误差在 2 倍以内，够用来判断「大概能不能跑」，
    /// 不足以据此精调参数。因此下载完成后会用**真实文件重估**，
    /// 实际启动参数以那次为准。
    pub fn evaluate_estimated(
        &self,
        name: &str,
        quant: mangosteen_core::model::Quantization,
        file_size_bytes: u64,
        req: &DeploymentRequest,
    ) -> Evaluated {
        let bpw = quant.bits_per_weight();
        let params_b = if file_size_bytes > 0 {
            (file_size_bytes as f64 * 8.0 / bpw as f64) / 1e9 * 0.99
        } else {
            0.0
        };
        let spec = ModelSpec {
            name: name.to_string(),
            alias: req.effective_alias(), // 默认激活简化别名（--alias > 模板名 > 输入名）
            params_b,
            quant,
            n_layers: ESTIMATE_LAYERS,
            n_heads: ESTIMATE_HEADS,
            n_kv_heads: ESTIMATE_KV_HEADS,
            embedding_dim: ESTIMATE_EMBEDDING,
            vocab_size: ESTIMATE_VOCAB,
            native_context: ESTIMATE_NATIVE_CTX,
            file_size_bytes,
        };
        self.evaluate_spec(&spec, req)
    }

    pub fn clone_for_scheduler(&self) -> Assessor {
        Assessor::new(self.hardware().clone())
    }

    /// 在给定预算内挑选能跑的最高质量量化档。
    ///
    /// 用于「用户说想要 32B，但只有 24GB 卡」这类场景：
    /// 与其直接报「跑不了」，不如告诉用户「Q3_K_M 可以跑」。
    pub fn suggest_quantization(
        &self,
        spec: &ModelSpec,
        req: &DeploymentRequest,
        budget_bytes: u64,
    ) -> Option<(mangosteen_core::model::Quantization, Assessment)> {
        estimate::best_quant_within(spec, &self.hardware, &req.to_assess_request(), budget_bytes)
    }

    /// 云端实例需要多少显存才能承载。
    pub fn cloud_vram_requirement(
        &self,
        spec: &ModelSpec,
        context_len: u32,
        kv: KvCacheType,
        batch: u32,
    ) -> u64 {
        estimate::cloud_requirement_bytes(spec, context_len, kv, batch)
    }

    /// 云端实例需要多少**显存**（权重 + KV）才能承载。
    ///
    /// 与 [`Self::cloud_vram_requirement`]（内存口径 total_bytes）区分：
    /// GPU 档位「默认配置能否驻显」的判定必须用显存口径。
    pub fn gpu_vram_requirement(
        &self,
        spec: &ModelSpec,
        context_len: u32,
        kv: KvCacheType,
        batch: u32,
    ) -> u64 {
        estimate::gpu_vram_requirement(spec, context_len, kv, batch)
    }

    /// 带模板 KV 实测校准系数的显存需求（权重 + KV）。
    pub fn gpu_vram_requirement_with_kv_factor(
        &self,
        spec: &ModelSpec,
        context_len: u32,
        kv: KvCacheType,
        batch: u32,
        kv_factor: f64,
    ) -> u64 {
        estimate::gpu_vram_requirement_with_kv_factor(spec, context_len, kv, batch, kv_factor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mangosteen_core::hardware::{Accelerator, AcceleratorVendor, HostProfile};
    use mangosteen_core::model::Quantization;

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

    fn write_gguf(dir: &Path) -> PathBuf {
        let mut bytes = gguf::build_test_gguf(gguf::TestGgufParams {
            architecture: "qwen2",
            n_layers: 28,
            n_heads: 28,
            n_kv_heads: 4,
            embedding: 3584,
            ctx: 32768,
        });
        bytes.extend(std::iter::repeat(0u8).take(4096));
        let p = dir.join("q.gguf");
        std::fs::write(&p, &bytes).unwrap();
        p
    }

    fn tmpdir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("mn-assess-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    #[allow(deprecated)] // 测试废弃方法的兼容性
    fn evaluates_real_gguf_file() {
        let d = tmpdir("file");
        let f = write_gguf(&d);
        let a = Assessor::new(hw(24, 64));
        let e = a.evaluate_file(&f, &DeploymentRequest::default()).unwrap();
        assert_eq!(e.spec.n_layers, 28);
        assert_eq!(e.spec.n_kv_heads, 4);
        assert!(e.is_local_viable());
        assert!(e.summary().contains("qwen2"));
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    #[allow(deprecated)] // 测试废弃方法的兼容性
    fn corrupt_file_returns_gguf_error() {
        let d = tmpdir("corrupt");
        let f = d.join("bad.gguf");
        std::fs::write(&f, b"not a gguf at all, just text padding here").unwrap();
        let a = Assessor::new(hw(24, 64));
        let err = a
            .evaluate_file(&f, &DeploymentRequest::default())
            .unwrap_err();
        assert!(matches!(err, MnError::GgufFormat { .. }));
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    #[allow(deprecated)] // 测试废弃方法的兼容性
    fn missing_file_returns_model_not_found() {
        let a = Assessor::new(hw(24, 64));
        let err = a
            .evaluate_file(
                Path::new("/no/such/model.gguf"),
                &DeploymentRequest::default(),
            )
            .unwrap_err();
        assert!(matches!(err, MnError::ModelNotFound { .. }));
    }

    #[test]
    fn spec_evaluation_skips_disk() {
        let spec = ModelSpec {
            name: "qwen2.5-32b".into(),
            alias: None,
            params_b: 32.5,
            quant: Quantization::Q4KM,
            n_layers: 64,
            n_heads: 40,
            n_kv_heads: 8,
            embedding_dim: 5120,
            vocab_size: 152_064,
            native_context: 32_768,
            file_size_bytes: 19_800_000_000,
        };
        let a = Assessor::new(hw(8, 64));
        let e = a.evaluate_spec(&spec, &DeploymentRequest::default().with_context(4096));
        // 8GB 卡放 18.4GiB 权重 → 只能部分卸载
        assert!(matches!(
            e.assessment.placement,
            Placement::PartialOffload { .. }
        ));
        assert!(e.is_local_viable());
        assert!(!e.is_full_gpu());
    }

    #[test]
    fn small_card_insufficient_marks_not_viable() {
        let spec = ModelSpec {
            name: "huge".into(),
            alias: None,
            params_b: 70.0,
            quant: Quantization::Q4KM,
            n_layers: 80,
            n_heads: 64,
            n_kv_heads: 8,
            embedding_dim: 8192,
            vocab_size: 152_064,
            native_context: 32_768,
            file_size_bytes: 40_000_000_000,
        };
        let a = Assessor::new(hw(4, 8));
        let mut req = DeploymentRequest::default().with_context(4096);
        req.allow_cpu_fallback = false;
        req.allow_partial_offload = false;
        let e = a.evaluate_spec(&spec, &req);
        assert!(!e.is_local_viable());
        assert_eq!(e.assessment.placement, Placement::Impossible);
    }

    #[test]
    fn request_translates_to_assess_request() {
        let r = DeploymentRequest {
            model: "m".into(),
            context_len: Some(16384),
            kv_cache: Some(KvCacheType::Q8_0),
            allow_cpu_fallback: false,
            allow_partial_offload: false,
            allow_cloud: false,
            max_price_per_hour: Some(3.0),
            batch_size: 1024,
            target: ComputeTarget::Auto,
            // 测试只验证「请求翻译到纯算法层」，不涉及远端下载信息
            model_download: None,
            model_id: None,
            cloud_spec: None,
            gpu_model: None,
            reuse_instance_id: None,
            reuse_provider: None,
            device_id: None,
            alias: None,
            config_template: None,
            config_template_text: None,
            auxiliary_models: Vec::new(),
            engine: None,
        };
        let ar = r.to_assess_request();
        assert_eq!(ar.context_len, Some(16384));
        assert_eq!(ar.kv_cache, Some(KvCacheType::Q8_0));
        assert!(!ar.allow_cpu_fallback);
        assert!(!ar.allow_partial_offload);
        assert_eq!(ar.batch_size, 1024);
        // allow_cloud / max_price 不属于纯算法层
        assert!(!r.allow_cloud);
    }

    #[test]
    fn local_only_builder() {
        let r = DeploymentRequest::for_model("m").local_only();
        assert!(!r.allow_cloud);
        assert_eq!(r.model, "m");
    }

    #[test]
    fn suggest_quantization_finds_workable_option() {
        let spec = ModelSpec {
            name: "qwen2.5-32b".into(),
            alias: None,
            params_b: 32.5,
            quant: Quantization::Q4KM,
            n_layers: 64,
            n_heads: 40,
            n_kv_heads: 8,
            embedding_dim: 5120,
            vocab_size: 152_064,
            native_context: 32_768,
            file_size_bytes: 0,
        };
        let a = Assessor::new(hw(24, 64));
        let req = DeploymentRequest::default().with_context(4096);
        let (q, _) = a
            .suggest_quantization(&spec, &req, 24 << 30)
            .expect("24GB 应能跑 32B 的低比特量化");
        assert!(q.bits_per_weight() < 6.0, "picked {q}");
    }

    #[test]
    fn cloud_vram_requirement_is_monotonic_in_context() {
        let spec = ModelSpec {
            name: "m".into(),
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
        };
        let a = Assessor::new(hw(0, 64));
        let small = a.cloud_vram_requirement(&spec, 4096, KvCacheType::F16, 512);
        let large = a.cloud_vram_requirement(&spec, 32768, KvCacheType::F16, 512);
        assert!(large > small);
    }

    #[test]
    fn hardware_accessor_returns_snapshot() {
        let a = Assessor::new(hw(24, 64));
        assert_eq!(a.hardware().accelerators.len(), 1);
        assert!(a.hardware().has_accelerator());
    }
}
