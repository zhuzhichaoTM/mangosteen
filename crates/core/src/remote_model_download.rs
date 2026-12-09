//! 远端节点模型下载：在 SSH 远端节点上下载/续传/校验模型权重文件。
//!
//! ## 职责边界（2026-12-07）
//!
//! - **core 只做“执行 + 选源”**：给定一个 `RemoteModelDownloadRequest`（目标路径 +
//!   候选 URL 集合 + 格式 kind + 校验信息），在 SSH 远端节点完成下载/续传/校验
//!   并返回最终路径；**从哪个 URL 下载由 core 底层决定**（测速择优 + fallback）。
//! - **orchestration 负责“调度”**：决定下载哪个模型（主/辅助清单）、何时下载
//!   （顺序/并发/重试）、进度/取消回调、回写 `cloud_plan`；候选 URL 的**集合**
//!   由 orchestration 提供，最终从哪个 URL 下由 core 测速择优决定。
//!
//! 本模块只依赖 `mangosteen-platform`（SSH 底座 + 系统能力），符合
//! core → platform → base 依赖方向；engine/provider/orchestration 通过公开 API 调用。
//!
//! ## 格式支持
//!
//! 通过 `ModelFileKind` 区分 GGUF / Raw / Auxiliary：
//! - `Gguf`：下载后强制 GGUF 魔数校验（前 4 字节）。
//! - `Raw`：safetensors/onnx/pt/bin/… 等原始权重，跳过魔数校验。
//! - `Auxiliary`：mmproj/imatrix/LoRA/adapter/分片等辅助数据，跳过魔数校验。
//!
//! ## 与本地下载的关系
//!
//! 本地磁盘下载见 `crate::download`（`download_model`）；本模块是其**远端节点**
//! 对应物，共享 `core::source` 的候选生成与 `core::download::detect_format` /
//! `pick_fastest` 等能力。

use crate::plan::CloudPlan;
use mangosteen_platform::remote;
use mangosteen_platform::{MnError, MnResult};

/// 远端节点上的模型文件格式（决定校验策略）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelFileKind {
    /// GGUF 容器：必须通过 GGUF 魔数校验（前 4 字节）。
    Gguf,
    /// 原始权重/其他格式（safetensors/onnx/pt/bin/…）：不校验魔数。
    Raw,
    /// 辅助数据（mmproj/MTP/imatrix/LoRA/adapter/分片）：跳过魔数校验。
    Auxiliary,
}

impl ModelFileKind {
    /// 由远端路径/文件名推断；识别不了回落 Raw（不阻断下载）。
    pub fn from_path(path: &str) -> Self {
        let lower = path.to_ascii_lowercase();
        // 辅助数据：社区通行命名（imatrix/mmproj/lora/adapter/vocab）或分片。
        if lower.contains("imatrix")
            || lower.contains("mmproj")
            || lower.contains("lora")
            || lower.contains("adapter")
            || lower.contains("vocab")
            || lower.contains("-of-000")
        {
            return ModelFileKind::Auxiliary;
        }
        let fmt = crate::download::detect_format(path);
        if fmt == "gguf" || fmt == "ggml" {
            ModelFileKind::Gguf
        } else {
            ModelFileKind::Raw
        }
    }

    /// 是否跳过 GGUF 魔数校验。
    pub fn skip_gguf_check(&self) -> bool {
        !matches!(self, ModelFileKind::Gguf)
    }
}

/// 单个下载候选地址（国内/国外/镜像）。
#[derive(Debug, Clone)]
pub struct DownloadCandidate {
    /// 候选标签（"hf-mirror" / "huggingface" / "modelscope" / 自定义）。
    pub label: String,
    /// 下载地址。
    pub url: String,
}

/// 远端模型下载请求（与 CloudPlan 解耦，便于单测与复用）。
///
/// 具体下载哪个模型、何时下载由 orchestration 调度层决定并传入；
/// 本结构体仅描述“在远端节点把哪个文件从哪些候选 URL 下载到哪里”。
/// 最终从哪个 URL 下载由 core 底层测速择优决定。
#[derive(Debug, Clone)]
pub struct RemoteModelDownloadRequest {
    /// 落盘到节点的绝对路径（plan.model_path）。
    pub remote_path: String,
    /// URL 候选集合（国内/国外/镜像），由 orchestration 提供；
    /// core 底层测速择优 + fallback。
    pub candidates: Vec<DownloadCandidate>,
    /// 计划字节数（仅参考，不强校验）。
    pub expected_bytes: Option<u64>,
    /// 期望 SHA-256（提供则强制校验）。
    pub expected_sha256: Option<String>,
    /// HF 鉴权 token。
    pub hf_token: Option<String>,
    /// 文件格式（决定校验策略）。
    pub kind: ModelFileKind,
}

impl RemoteModelDownloadRequest {
    /// 从候选 URL 列表构造（orchestration 调度层传入）。
    pub fn from_candidates(
        remote_path: impl Into<String>,
        candidates: Vec<DownloadCandidate>,
        kind: ModelFileKind,
    ) -> Self {
        Self {
            remote_path: remote_path.into(),
            candidates,
            expected_bytes: None,
            expected_sha256: None,
            hf_token: None,
            kind,
        }
    }
}

/// 远端模型下载器（SSH 节点）。
pub struct RemoteModelDownloader<'a> {
    pub target: &'a mangosteen_platform::remote::SshTarget,
    pub request: &'a RemoteModelDownloadRequest,
    pub on_progress: Option<&'a (dyn Fn(u64, Option<u64>) + Send + Sync)>,
    pub should_cancel: Option<&'a (dyn Fn() -> bool + Send + Sync)>,
}

impl RemoteModelDownloader<'_> {
    /// 执行下载，返回远端最终路径。
    pub fn execute(&self) -> MnResult<String> {
        let target = self.target;
        let req = self.request;
        let remote_model = &req.remote_path;

        // 期望大小只是**参考值**，不是完成判据（与本地下载路径同一结论）。
        // 计划里的字节数来自白名单默认文件的元数据，而实际下载哪个文件由
        // 配置模板决定——两者不是同一个文件时大小必然对不上。
        // 完整性改由三道真实证据保证：下载器 0 退出写的 `.download.ok` 标记、
        // 文件非空、GGUF 魔数正确。期望大小只在无标记时作快速通道。
        let planned = req.expected_bytes.filter(|v| *v > 0);
        let first_url = req.candidates.first().map(|c| c.url.clone());
        let want = match planned {
            Some(v) => Some(v),
            None => match first_url.as_deref() {
                Some(url) => remote::remote_http_content_length(target, url)?,
                None => None,
            },
        };

        // `.download.ok` 由下载器 0 退出后写入，是「传输完整跑完」的权威证据。
        let remote_size = remote::remote_file_size(target, remote_model)?;
        let marked_complete = remote::remote_download_completed(target, remote_model)?;
        let size_ready = remote_size > 0 && marked_complete;
        let is_gguf = remote::remote_file_is_gguf(target, remote_model).unwrap_or(false);
        // 格式感知的就绪判定：仅 Gguf kind 要求魔数；Raw/Auxiliary 不要求。
        let ready = size_ready && (req.kind != ModelFileKind::Gguf || is_gguf);

        if !ready {
            // 候选 URL 集合由 orchestration 提供；最终从哪个 URL 下载由
            // core 底层测速择优决定。
            let mut ranked: Vec<(String, String)> = req
                .candidates
                .iter()
                .map(|c| (c.label.clone(), c.url.clone()))
                .collect();
            if ranked.is_empty() {
                return Err(MnError::Network {
                    stage: "下载云端模型".to_string(),
                    reason: format!("没有可用的下载地址，无法获取模型 {}", remote_model),
                });
            }
            if ranked.len() > 1 {
                // 测速择优：对候选做 HEAD 测速，把最快可达的排第一。
                ranked = crate::download::ranked_candidates(&ranked, "curl", 10);
            }

            let mut last_err: Option<MnError> = None;
            let mut downloaded = false;
            for (_label, url) in &ranked {
                if let Some(check) = self.should_cancel {
                    if check() {
                        return Err(MnError::Network {
                            stage: "下载云端模型".to_string(),
                            reason: "下载被取消".to_string(),
                        });
                    }
                }
                match remote::download_model_remote_with_progress(remote::RemoteDownloadParams {
                    target,
                    url,
                    dest: remote_model,
                    expected_bytes: want,
                    expected_sha256: req.expected_sha256.as_deref(),
                    hf_token: req.hf_token.as_deref(),
                    on_progress: self.on_progress,
                    should_cancel: self.should_cancel,
                    proxy_env: "",
                }) {
                    Ok(_) => {
                        downloaded = true;
                        break;
                    }
                    Err(e) => {
                        last_err = Some(e);
                        // 失败则 fallback 到下一个候选
                    }
                }
            }
            if !downloaded {
                return Err(last_err.unwrap_or_else(|| MnError::Network {
                    stage: "下载云端模型".to_string(),
                    reason: format!("所有候选 URL 均下载失败：{}", remote_model),
                }));
            }
        }

        // 下载函数返回后做最终核验，确认文件真的落到远端再进入下一阶段。
        let final_size = remote::remote_file_size(target, remote_model)?;
        if final_size == 0 {
            return Err(MnError::Network {
                stage: "云端下载模型".to_string(),
                reason: format!("下载结束但远端文件为空：{remote_model}"),
            });
        }
        // GGUF 魔数是最后一道廉价检查，只在 Gguf kind 上执行。
        if req.kind == ModelFileKind::Gguf && !remote::remote_file_is_gguf(target, remote_model)? {
            return Err(MnError::Network {
                stage: "云端下载模型".to_string(),
                reason: format!(
                    "远端文件不是有效的 GGUF（魔数不符）：{remote_model}，请检查下载地址是否指向正确的模型文件"
                ),
            });
        }

        // 直接返回明文路径。
        Ok(remote_model.clone())
    }
}

// ---------------------------------------------------------------------------
// 兼容函数（保留旧 engine::node 签名，过渡期使用）
// ---------------------------------------------------------------------------

/// 兼容旧 `engine::node::download_model_node` 签名的包装。
pub fn download_model_node(
    target: &mangosteen_platform::remote::SshTarget,
    plan: &CloudPlan,
    hf_token: Option<&str>,
    on_progress: Option<&(dyn Fn(u64, Option<u64>) + Send + Sync)>,
    should_cancel: Option<&(dyn Fn() -> bool + Send + Sync)>,
) -> MnResult<String> {
    download_model_node_inner(DownloadModelNodeParams {
        target,
        plan,
        hf_token,
        on_progress,
        should_cancel,
        skip_gguf_check: false,
    })
}

/// 兼容旧 `engine::node::download_model_node_inner` 签名的包装（skip_gguf_check）。
/// 模型下载执行参数（军规十一：函数入参 ≤5）。
pub struct DownloadModelNodeParams<'a> {
    pub target: &'a mangosteen_platform::remote::SshTarget,
    pub plan: &'a CloudPlan,
    pub hf_token: Option<&'a str>,
    pub on_progress: Option<&'a (dyn Fn(u64, Option<u64>) + Send + Sync)>,
    pub should_cancel: Option<&'a (dyn Fn() -> bool + Send + Sync)>,
    pub skip_gguf_check: bool,
}

pub fn download_model_node_inner(p: DownloadModelNodeParams<'_>) -> MnResult<String> {
    let DownloadModelNodeParams {
        target,
        plan,
        hf_token,
        on_progress,
        should_cancel,
        skip_gguf_check,
    } = p;
    // 候选集合：过渡期仅单 URL（来自 plan.download_url）；
    // orchestration 后续可传入多候选集合。
    let candidates = match plan.download_url.clone() {
        Some(url) => vec![DownloadCandidate {
            label: "plan".to_string(),
            url,
        }],
        None => Vec::new(),
    };
    let kind = if skip_gguf_check {
        ModelFileKind::Auxiliary
    } else {
        ModelFileKind::from_path(&plan.model_path)
    };
    let req = RemoteModelDownloadRequest {
        remote_path: plan.model_path.clone(),
        candidates,
        expected_bytes: plan.download_bytes,
        expected_sha256: plan.download_sha256.clone(),
        hf_token: hf_token.map(|s| s.to_string()),
        kind,
    };
    let downloader = RemoteModelDownloader {
        target,
        request: &req,
        on_progress,
        should_cancel,
    };
    downloader.execute()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_file_kind_from_path_gguf() {
        assert_eq!(
            ModelFileKind::from_path("foo/bar.gguf"),
            ModelFileKind::Gguf
        );
        assert_eq!(ModelFileKind::from_path("X.GGUF"), ModelFileKind::Gguf);
    }

    #[test]
    fn model_file_kind_from_path_raw() {
        assert_eq!(
            ModelFileKind::from_path("model.safetensors"),
            ModelFileKind::Raw
        );
        assert_eq!(ModelFileKind::from_path("model.onnx"), ModelFileKind::Raw);
        assert_eq!(ModelFileKind::from_path("weights.bin"), ModelFileKind::Raw);
        assert_eq!(ModelFileKind::from_path("config.json"), ModelFileKind::Raw);
    }

    #[test]
    fn model_file_kind_from_path_auxiliary() {
        assert_eq!(
            ModelFileKind::from_path("mmproj-F16.gguf"),
            ModelFileKind::Auxiliary
        );
        assert_eq!(
            ModelFileKind::from_path("model-imatrix.gguf"),
            ModelFileKind::Auxiliary
        );
        assert_eq!(
            ModelFileKind::from_path("lora-adapter.gguf"),
            ModelFileKind::Auxiliary
        );
        assert_eq!(
            ModelFileKind::from_path("model-00001-of-00002.gguf"),
            ModelFileKind::Auxiliary
        );
    }

    #[test]
    fn skip_gguf_check_matches_kind() {
        assert!(!ModelFileKind::Gguf.skip_gguf_check());
        assert!(ModelFileKind::Raw.skip_gguf_check());
        assert!(ModelFileKind::Auxiliary.skip_gguf_check());
    }

    #[test]
    fn from_candidates_builds_request() {
        let req = RemoteModelDownloadRequest::from_candidates(
            "/data/models/x.gguf",
            vec![DownloadCandidate {
                label: "hf-mirror".to_string(),
                url: "https://example.com/x.gguf".to_string(),
            }],
            ModelFileKind::Gguf,
        );
        assert_eq!(req.remote_path, "/data/models/x.gguf");
        assert_eq!(req.candidates.len(), 1);
        assert_eq!(req.kind, ModelFileKind::Gguf);
        assert!(!req.kind.skip_gguf_check());
    }

    /// download_model_node_inner 是 public 的，skip_gguf_check 参数存在。
    /// 这个测试验证函数签名正确（编译通过即证明）。
    #[test]
    fn download_model_node_inner_is_public() {
        let _f = download_model_node_inner;
        let _f2 = download_model_node;
    }
}
