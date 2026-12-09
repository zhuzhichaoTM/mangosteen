//! 模型领域模型：GGUF 规格、量化格式、模型台账条目。
//!
//! 归属：**基础能力层 · 模型管理模块**，同时被网关层·资源评估引擎消费。
//!
//! Mangosteen 只支持 GGUF 格式（推理引擎唯一性原则），因此本模块不定义
//! safetensors / PyTorch 等格式的抽象，避免无依据扩展。

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// GGUF 量化格式 [`Quantization`] 的词表定义已下沉至
/// [`crate::gguf`](crate::gguf)（2026-12-07 core/base
/// 语义归位：量化格式是 GGUF 解析的伴生词表，属纯基础能力）。
/// 此处 re-export 保持 `mangosteen_core::model::Quantization` 路径稳定。
pub use crate::gguf::Quantization;

/// 从 GGUF 头部信息构建资源评估用 [`ModelSpec`]。
///
/// 2026-12-07 自 `base::gguf::GgufInfo::to_model_spec` 迁入：
/// `ModelSpec` 是业务领域类型（留在 core），base 不能反向引用。
pub fn model_spec_from_gguf(info: &crate::gguf::GgufInfo) -> ModelSpec {
    ModelSpec {
        name: info
            .name
            .clone()
            .unwrap_or_else(|| format!("{}-{}L", info.architecture, info.n_layers)),
        alias: None, // GGUF 解析时没有别名
        params_b: info.derived_params_b(),
        quant: info.quant.unwrap_or(Quantization::Q4KM),
        n_layers: info.n_layers,
        n_heads: info.n_heads,
        n_kv_heads: info.n_kv_heads,
        embedding_dim: info.embedding_dim,
        vocab_size: info.vocab_size,
        native_context: info.native_context,
        file_size_bytes: info.file_size_bytes,
    }
}

/// 模型架构参数。**不含**任何部署决策，只描述模型自身。
///
/// 这些字段是资源评估引擎做显存/KV Cache 估算的最小充分集。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelSpec {
    /// 模型标识（用户可见名，如 `qwen2.5-7b-instruct`）
    pub name: String,
    /// 模型别名（自定义 API 调用时使用的模型名称）。
    ///
    /// 有值时，API 返回的模型列表和推理请求中使用此别名代替 `name`。
    /// 例如：`--alias qwen2.5-0.5b` → API 返回 `qwen2.5-0.5b` 而不是 `qwen2.5-0.5b-instruct:q4_k_m`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alias: Option<String>,
    /// 参数量（十亿为单位，如 7.6 表示 7.6B）
    pub params_b: f64,
    /// 量化格式
    pub quant: Quantization,
    /// Transformer 层数
    pub n_layers: u32,
    /// 注意力头数
    pub n_heads: u32,
    /// KV 头数（GQA/MQA 时小于 `n_heads`；等于 `n_heads` 即标准 MHA）
    pub n_kv_heads: u32,
    /// 隐藏维度（embedding dim）
    pub embedding_dim: u32,
    /// 词表大小
    pub vocab_size: u32,
    /// 训练时的原生上下文长度（模型能力上限）
    pub native_context: u32,
    /// GGUF 文件实际字节数（用于校核量化位宽）
    pub file_size_bytes: u64,
}

impl ModelSpec {
    /// 单个 attention head 的维度。
    pub fn head_dim(&self) -> u32 {
        if self.n_heads == 0 {
            return 0;
        }
        self.embedding_dim / self.n_heads
    }

    /// 是否使用 GQA / MQA。
    pub fn is_gqa(&self) -> bool {
        self.n_kv_heads < self.n_heads
    }

    /// 权重张量的名义字节数（不含 KV Cache、不含计算缓冲）。
    pub fn weight_bytes(&self) -> u64 {
        let bits = (self.params_b * 1e9) * self.quant.bits_per_weight() as f64;
        (bits / 8.0).round() as u64
    }

    /// 基于实测文件尺寸推导的真实位宽。
    ///
    /// 资源评估时若两者偏差超过 15%，说明用户填写的量化格式或参数量有误，
    /// 评估引擎会以实测值优先，并给出提示（见 `estimate::Assessment::warnings`）。
    pub fn effective_bits_per_weight(&self) -> f32 {
        if self.params_b <= 0.0 || self.file_size_bytes == 0 {
            return self.quant.bits_per_weight();
        }
        let bytes_per_param = self.file_size_bytes as f64 / (self.params_b * 1e9);
        (bytes_per_param * 8.0) as f32
    }

    /// 粗略估算每个 token 的 KV Cache 字节数（f16 存储）。
    ///
    /// 公式：`2(K 和 V) × n_layers × n_kv_heads × head_dim × 2字节`
    pub fn kv_bytes_per_token(&self) -> u64 {
        2u64.saturating_mul(self.n_layers as u64)
            .saturating_mul(self.n_kv_heads as u64)
            .saturating_mul(self.head_dim() as u64)
            .saturating_mul(2) // f16
    }

    /// 给定上下文长度的 KV Cache 总字节数。
    pub fn kv_bytes(&self, context_len: u32) -> u64 {
        self.kv_bytes_per_token().saturating_mul(context_len as u64)
    }

    /// 按模型名称查找已知模型规格（用于 CLI 部署时的估算兜底）。
    ///
    /// 当前只支持常用模型。未来可从配置文件或模板中动态加载。
    pub fn find_by_name(name: &str) -> Option<ModelSpec> {
        let name = name.to_lowercase();
        if name.contains("qwen2.5") && name.contains("0.5b") {
            return Some(ModelSpec {
                name: "qwen2.5-0.5b".to_string(),
                alias: None,
                params_b: 0.5,
                quant: Quantization::Q4KM,
                n_layers: 24,
                n_heads: 14,
                n_kv_heads: 2,
                embedding_dim: 896,
                vocab_size: 151936,
                native_context: 262144,
                file_size_bytes: 386_000_000, // qwen2.5-0.5b-instruct-q4_k_m.gguf ≈ 386MB
            });
        }
        if name.contains("qwen3.8") && name.contains("27b") {
            return Some(ModelSpec {
                name: "qwen3.8-27b".to_string(),
                alias: None,
                params_b: 27.0,
                quant: Quantization::Q4KM,
                n_layers: 62,
                n_heads: 40,
                n_kv_heads: 8,
                embedding_dim: 5120,
                vocab_size: 152064,
                native_context: 32768,
                file_size_bytes: 16_464_440_224,
            });
        }
        // qwen4-35b-a3b（Strata / UD-Q4_K_XL）——模板未加载时的兜底规格。
        // 参数来源：unsloth/Qwen4-35B-A3B-GGUF 官方 README（qwen4exp 架构，
        // 混合线性 + 稀疏注意力），与内置模板 qwen4_35b_a3b.rs 保持一致。
        // 分层加载下显存只需覆盖 KV + 热层，8GB 卡即可（2080 实测）。
        if name.contains("qwen4") && name.contains("35b") {
            return Some(ModelSpec {
                name: "qwen4-35b-a3b".to_string(),
                alias: None,
                params_b: 35.0,
                quant: Quantization::Q4KM, // UD-Q4_K_XL ≈ Q4_K 族，bits/weight ~4.5
                n_layers: 40,
                n_heads: 16,
                n_kv_heads: 2,
                embedding_dim: 2048,
                vocab_size: 151936,
                native_context: 1048576,
                file_size_bytes: 36_239_364_384,
            });
        }
        None
    }

    /// 校验字段自洽性。返回第一条不合法原因。
    pub fn validate(&self) -> Result<(), String> {
        if self.name.trim().is_empty() {
            return Err("model.name 不能为空".into());
        }
        if self.params_b <= 0.0 || !self.params_b.is_finite() {
            return Err("params_b 必须为正数".into());
        }
        if self.n_layers == 0 {
            return Err("n_layers 必须大于 0".into());
        }
        if self.n_heads == 0 || self.n_kv_heads == 0 {
            return Err("n_heads / n_kv_heads 必须大于 0".into());
        }
        if self.n_kv_heads > self.n_heads {
            return Err(format!(
                "n_kv_heads({}) 不得大于 n_heads({})",
                self.n_kv_heads, self.n_heads
            ));
        }
        if self.embedding_dim == 0 || self.embedding_dim % self.n_heads != 0 {
            return Err(format!(
                "embedding_dim({}) 必须能被 n_heads({}) 整除",
                self.embedding_dim, self.n_heads
            ));
        }
        if self.native_context == 0 {
            return Err("native_context 必须大于 0".into());
        }
        Ok(())
    }
}

/// 模型所在地（本地路径 / 云端实例）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ModelLocation {
    /// 本机文件系统路径
    Local { path: PathBuf },
    /// 云端实例内路径，附实例 ID
    Cloud { instance_id: String, path: String },
}

/// 模型台账条目。基础能力层·模型管理模块的持久化实体。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelEntry {
    /// 稳定 ID（由 `name + quant` 派生，便于幂等注册）
    pub id: String,
    /// 模型规格
    pub spec: ModelSpec,
    /// 物理位置
    pub location: ModelLocation,
    /// 模型文件的直连下载地址。
    ///
    /// 云端部署要求「远端自己下载」，已下载到本地的模型也必须保留这个地址，
    /// 否则「本地有文件 → 部署到云端」会因为拿不到 URL 被直接拒绝。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_url: Option<String>,
    /// 模型来源（如 `modelscope`、`hf-mirror`、`huggingface`）。
    ///
    /// 旧台账没有该字段时保持 `None`，不根据文件名猜测来源。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// SHA-256 摘要（十六进制小写）。`None` 表示尚未计算。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    /// 语义化版本标签（同家族不同迭代，如 `2024-11`）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// 最近一次校验通过的时间（Unix 秒）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verified_at: Option<i64>,
}

impl ModelEntry {
    /// 由规格推导稳定 ID。
    ///
    /// 如果提供了别名，直接使用别名作为 ID；
    /// 否则从模型名称生成 slug（小写、连字符分隔），不附加量化后缀。
    ///
    /// 例如：
    /// - `derive_id("Qwen2.5-0.5B-Instruct", Q4_K_M, None)` → `"qwen2.5-0.5b-instruct"`
    /// - `derive_id("Qwen2.5-0.5B-Instruct", Q4_K_M, Some("qwen2.5-0.5b"))` → `"qwen2.5-0.5b"`
    pub fn derive_id(name: &str, _quant: Quantization, alias: Option<&str>) -> String {
        // 如果有别名，直接使用别名（转小写、替换非法字符）
        if let Some(alias) = alias {
            let slug: String = alias
                .chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' {
                        c.to_ascii_lowercase()
                    } else {
                        '-'
                    }
                })
                .collect();
            return slug.trim_matches('-').to_string();
        }

        // 否则从模型名称生成 slug
        let slug: String = name
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' {
                    c.to_ascii_lowercase()
                } else {
                    '-'
                }
            })
            .collect();
        slug.trim_matches('-').to_string()
    }

    /// 该条目是否部署在本地。
    pub fn is_local(&self) -> bool {
        matches!(self.location, ModelLocation::Local { .. })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use std::path::Path;

    fn qwen_7b() -> ModelSpec {
        // Qwen2.5-7B-Instruct 公开架构参数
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

    /// qwen4-35b-a3b 兜底 ModelSpec：模板未加载时 find_by_name 仍能给出规格，
    /// 且与内置模板 qwen4_35b_a3b.rs 保持一致（避免资源评估失真）。
    #[test]
    fn find_by_name_qwen4_35b_a3b() {
        let spec = ModelSpec::find_by_name("qwen4-35b-a3b-ud-q4_k_xl").expect("应有兜底");
        assert_eq!(spec.name, "qwen4-35b-a3b");
        assert!((spec.params_b - 35.0).abs() < f64::EPSILON);
        assert_eq!(spec.n_layers, 40);
        assert_eq!(spec.n_heads, 16);
        assert_eq!(spec.n_kv_heads, 2);
        assert_eq!(spec.embedding_dim, 2048);
        assert_eq!(spec.native_context, 1_048_576);
        assert_eq!(spec.file_size_bytes, 36_239_364_384);
        assert!(spec.validate().is_ok(), "兜底规格必须自洽：{spec:?}");

        // 大小写不敏感
        assert!(ModelSpec::find_by_name("QWEN4-35B-A3B").is_some());
        // 已有模型不受影响
        assert!(ModelSpec::find_by_name("qwen3.8-27b").is_some());
        assert!(ModelSpec::find_by_name("qwen2.5-0.5b").is_some());
    }

    #[test]
    fn head_dim_and_gqa() {
        let s = qwen_7b();
        assert_eq!(s.head_dim(), 128);
        assert!(s.is_gqa());
    }

    #[test]
    fn kv_cache_scales_linearly_with_context() {
        let s = qwen_7b();
        let a = s.kv_bytes(4_096);
        let b = s.kv_bytes(8_192);
        assert_eq!(b, a * 2);
        // 28 层 × 4 KV头 × 128 dim × 2(KV) × 2B = 57344 B/token
        assert_eq!(s.kv_bytes_per_token(), 57_344);
    }

    #[test]
    fn weight_bytes_tracks_quantization() {
        let mut s = qwen_7b();
        let q4 = s.weight_bytes();
        s.quant = Quantization::F16;
        let f16 = s.weight_bytes();
        assert!(f16 > q4);
        // Q4_K_M 名义 4.8375 bpw → 约 4.6 GB
        assert!((4.0e9..5.2e9).contains(&(q4 as f64)));
    }

    #[test]
    fn effective_bits_detects_mismatch() {
        let mut s = qwen_7b();
        // 实际文件 4.68GB / 7.615B params ≈ 4.92 bpw
        let eff = s.effective_bits_per_weight();
        assert!((4.5..5.3).contains(&eff));
        // 故意声明为 F16 但文件仍是 4.6GB → 实测位宽暴露矛盾
        s.quant = Quantization::F16;
        assert!(s.effective_bits_per_weight() < 8.0);
    }

    #[test]
    fn validation_rejects_bad_geometry() {
        let mut s = qwen_7b();
        s.n_kv_heads = 64;
        assert!(s.validate().is_err());

        let mut s = qwen_7b();
        s.embedding_dim = 3585;
        assert!(s.validate().is_err());

        assert!(qwen_7b().validate().is_ok());
    }

    #[test]
    fn quant_roundtrip_str() {
        for q in Quantization::ALL_DESCENDING {
            let s = q.as_str();
            let parsed: Quantization = s.parse().unwrap();
            assert_eq!(parsed, *q, "roundtrip failed for {s}");
        }
        assert!("q4_k_m".parse::<Quantization>().is_ok());
        assert!("bogus".parse::<Quantization>().is_err());
    }

    #[test]
    fn quant_ordering_is_monotonic_by_size() {
        let bits: Vec<f32> = Quantization::ALL_DESCENDING
            .iter()
            .map(|q| q.bits_per_weight())
            .collect();
        for w in bits.windows(2) {
            assert!(w[0] >= w[1], "ALL_DESCENDING must be non-increasing: {w:?}");
        }
    }

    #[test]
    fn gguf_file_type_mapping() {
        assert_eq!(
            Quantization::from_gguf_file_type(15),
            Some(Quantization::Q4KM)
        );
        assert_eq!(
            Quantization::from_gguf_file_type(1),
            Some(Quantization::F16)
        );
        assert_eq!(Quantization::from_gguf_file_type(999), None);
    }

    #[test]
    fn stable_model_id() {
        // 无别名：用模型名生成 slug（不带量化后缀）
        assert_eq!(
            ModelEntry::derive_id("Qwen2.5 7B Instruct", Quantization::Q4KM, None),
            "qwen2.5-7b-instruct"
        );
        // 有别名：优先使用别名
        assert_eq!(
            ModelEntry::derive_id("Qwen2.5 7B Instruct", Quantization::Q4KM, Some("qwen-7b")),
            "qwen-7b"
        );
    }
    #[test]
    fn to_model_spec_derives_params_from_size() {
        let bytes = crate::gguf::build_test_gguf(crate::gguf::TestGgufParams {
            architecture: "qwen2",
            n_layers: 28,
            n_heads: 28,
            n_kv_heads: 4,
            embedding: 3584,
            ctx: 32768,
        });
        let (_v, _t, meta) =
            crate::gguf::parse_reader(Cursor::new(&bytes), bytes.len() as u64).unwrap();
        // 假设真实文件 4.68GB
        let info =
            crate::gguf::extract_info(Path::new("/t.gguf"), 3, 0, meta, 4_683_073_024).unwrap();
        let spec = model_spec_from_gguf(&info);
        assert_eq!(spec.n_layers, 28);
        assert_eq!(spec.n_kv_heads, 4);
        assert!(spec.is_gqa());
        assert_eq!(spec.native_context, 32768);
        // 无 file_type → 默认 Q4_K_M
        assert_eq!(spec.quant, Quantization::Q4KM);
        // 参数量应在 7~9B 量级
        assert!(
            (7.0..9.0).contains(&spec.params_b),
            "params={}",
            spec.params_b
        );
        assert!(spec.validate().is_ok());
    }
}
