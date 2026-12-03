//! 部署评估：本地文件 / 远端元数据 / 粗估三条入口。
//!
//! 归属：第三层 · 编排调度核心（部署编排子模块）。

use super::*;
use mangosteen_core::model::ModelSpec;
use mangosteen_core::template;

impl Orchestrator {
    /// 用远端预取的 GGUF 元数据评估（模型尚未下载到本地）。
    ///
    /// 已废弃：部署评估统一采用模板内置 `model_params`，不再读 GGUF 元数据。
    /// 保留此方法仅为向后兼容，新代码应走 `evaluate`（模板优先）或
    /// `evaluate_estimated`（纯粗估）。
    #[deprecated(note = "使用 evaluate（模板优先）或 evaluate_estimated（纯粗估）代替")]
    #[allow(deprecated)] // 内部调用已废弃方法，仅为兼容旧调用方
    pub fn evaluate_remote(
        &self,
        info: &mangosteen_core::gguf::GgufInfo,
        req: &DeploymentRequest,
    ) -> Evaluated {
        self.assessor.evaluate_remote(info, req)
    }
    /// 按「名字 + 量化 + 体积」粗估评估（远端元数据预取失败时的兜底）。
    ///
    /// 调用方必须把结论标注为估算——见 [`Assessor::evaluate_estimated`]。
    pub fn evaluate_estimated(
        &self,
        name: &str,
        quant: mangosteen_core::model::Quantization,
        file_size_bytes: u64,
        req: &DeploymentRequest,
    ) -> Evaluated {
        self.assessor
            .evaluate_estimated(name, quant, file_size_bytes, req)
    }
    /// 评估：按模型 ID 查台账或按路径直接解析。
    ///
    /// 评估链路统一采用「模板优先」策略：
    /// 1. 优先从 `config_template_text` / `config_template` / `model_id` 定位模板，
    ///    解析出 `model_params`，构造 `ModelSpec` 后精确评估；
    /// 2. 模板缺 `model_params` 或模型不在内置模板里时，降级为
    ///    `evaluate_estimated`（按体积粗估，标注为估算）。
    ///
    /// 不再读取 GGUF 文件元数据。
    pub fn evaluate(&self, req: &DeploymentRequest) -> MnResult<Evaluated> {
        // 路径 A：模板优先评估
        if let Some(template_text) = self.resolve_template_text(req) {
            if let Ok(spec) = template::resolve(&req.model, &template_text) {
                let params = &spec.model_params;
                if params.params_b.is_some() || params.n_layers.is_some() {
                    let ms = ModelSpec {
                        name: req.model.clone(),
                        alias: req.effective_alias(),
                        params_b: params.params_b.unwrap_or(0.0),
                        quant: mangosteen_core::model::Quantization::Q4KM,
                        n_layers: params.n_layers.unwrap_or(32),
                        n_heads: params.n_heads.unwrap_or(32),
                        n_kv_heads: params.n_kv_heads.unwrap_or(8),
                        embedding_dim: params.embedding_dim.unwrap_or(4096),
                        vocab_size: params.vocab_size.unwrap_or(152064),
                        native_context: params.native_context.unwrap_or(32768),
                        file_size_bytes: params.file_size_bytes.unwrap_or(0),
                    };
                    let mut evaluated = self.assessor.evaluate_spec(&ms, req);
                    if evaluated.spec.alias.is_none() {
                        evaluated.spec.alias = req.effective_alias();
                    }
                    return Ok(evaluated);
                }
            }
        }

        // 路径 B：估算兜底
        let name = req.model.clone();
        let quant = mangosteen_core::model::Quantization::Q4KM;
        let file_size_bytes = req
            .model_download
            .as_ref()
            .and_then(|d| d.expected_bytes)
            .unwrap_or(0);

        let mut evaluated = self
            .assessor
            .evaluate_estimated(&name, quant, file_size_bytes, req);
        if evaluated.spec.alias.is_none() {
            evaluated.spec.alias = req.effective_alias();
        }
        Ok(evaluated)
    }

    /// 解析部署请求中的模板正文。
    ///
    /// 优先级：`config_template_text`（正文全文）>
    /// `config_template` + `model_id`（在 BUILTIN_TEMPLATES 查槽位）>
    /// `builtin_default_template(model_id)`（默认槽位）。
    fn resolve_template_text(&self, req: &DeploymentRequest) -> Option<String> {
        // 1. 正文全文（UI 传来的模板编辑内容，最高优先级）
        if let Some(t) = req.config_template_text.as_deref() {
            if !t.trim().is_empty() {
                return Some(t.to_string());
            }
        }
        // 2. 槽位名 + model_id：在 BUILTIN_TEMPLATES 查匹配
        if let Some(slot) = req.config_template.as_deref() {
            if !slot.trim().is_empty() {
                let model = req.model_id.as_deref().unwrap_or(&req.model);
                for (m, s, _, text) in mangosteen_core::template::BUILTIN_TEMPLATES.iter() {
                    if *m == model && *s == slot {
                        return Some((*text).to_string());
                    }
                }
            }
        }
        // 3. 默认槽位
        mangosteen_core::template::builtin_default_template(&req.model).map(|t| t.to_string())
    }
    /// 评估器引用（供上层在**不重入网关方法**时直接做一次评估）。
    ///
    /// 为什么需要：`pulljobs` 的部署钩子在 prepare 阶段要判断
    /// 「本地文件在不在，在就读盘精确评估」，而这个判断发生在闭包内、
    /// 已经短暂持有网关锁。走 [`Orchestrator::evaluate`] 会绕一圈（它按 ID
    /// 查台账），而这里手上的就是确切路径，直接用评估器更准。
    pub fn assessor_public(&self) -> &Assessor {
        &self.assessor
    }
}
