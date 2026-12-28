//! 共享模型卷 `/model` 零下载复用（拆分自 `provision_download.rs`）。
//!
//! 参考 `qwen4-35b-a3b-fp8` 的 vLLM 共享盘命中逻辑，把「`/model` 存在就
//! 跳过模型下载、直接读取共享权重」提升为**所有引擎通用的前置阶段**：
//!
//! * 从 `download_url` 推导平台仓库标识，生成 `/model/ModelScope|HuggingFace|
//!   Sinapisai/<repo>` 候选；
//! * 逐文件校验模板实际需要的主权重与 required 辅助分片，命中才复用；
//! * 命中后把 `CloudPlan` 全部模型路径（主模型 / mmproj / draft / aux）
//!   回写为 `/model` 下真实路径，并调用引擎插件的 `prepare_shared_model`
//!   钩子（Strata qwen4 建只读软链与完成标记），随后短路下载阶段；
//! * 未命中则原样回落框架下载链路，零行为变化。
//!
//! 按 2026-12-27 模型库归档（732 仓库 / 31.85 TiB）与第 1/2 批一键复刻，
//! 15 个内置模型中 12 个精确命中 `/model` 或引擎自管 bundle 实现零下载：
//! `qwen3-0.6b-vllm-smoke`、`qwen3.8-27b`、`qwen3.8-27b-uncensored`、
//! `qwen4-35b-a3b`、`qwen4-35b-a3b-fp8`、`minimax-h3`，以及
//! `sdxl-base`、`z-image-turbo`、`qwen-image-edit-2511`、
//! `kokoro-82m`、`whisper-large-v3-turbo`、`cosyvoice3-0.5b`；
//! 其余 3 个 GGUF 仓库未入库，自动回落下载。

use super::*;
use crate::progress::{stage_done, stage_enter, DeployStage};
use mangosteen_engine::{
    plugin::SharedModelReadyParams,
    shared_model::{
        probe_shared_model, repo_relative_path, shared_model_candidates, SharedAuxSpec,
        SharedModelProbeParams,
    },
};

/// 把命中结果回写到 `CloudPlan` 的全部路径字段（纯函数，便于单测）。
///
/// 未命中的可选辅助（mmproj / MTP draft）从下载清单移除并置 `None`，
/// 避免启动参数指向不存在的本地文件；必需分片缺失则报错。
fn apply_shared_model_hit(
    cloud_plan: &mut mangosteen_core::plan::CloudPlan,
    hit: &mangosteen_engine::SharedModelHit,
) -> MnResult<()> {
    let old_aux_paths: Vec<String> = cloud_plan
        .auxiliary_downloads
        .iter()
        .map(|a| a.path.clone())
        .collect();
    for (i, old_path) in old_aux_paths.iter().enumerate() {
        let hit_path = hit.aux.get(i).and_then(|p| p.clone());
        for field in [
            &mut cloud_plan.mmproj_path,
            &mut cloud_plan.draft_model_path,
            &mut cloud_plan.engine.mmproj_path,
            &mut cloud_plan.engine.draft_model_path,
        ] {
            if field.as_deref() == Some(old_path.as_str()) {
                *field = hit_path.clone();
            }
        }
    }

    let mut retained = Vec::new();
    for (i, aux) in cloud_plan.auxiliary_downloads.drain(..).enumerate() {
        match hit.aux.get(i).and_then(|p| p.as_deref()) {
            Some(path) => retained.push(mangosteen_core::plan::AuxiliaryDownload {
                path: path.to_string(),
                ..aux
            }),
            None if aux.required => {
                return Err(MnError::Network {
                    stage: "共享模型卷探测".to_string(),
                    reason: format!("共享权重缺少必需分片：{}", aux.path),
                });
            }
            None => {} // 可选辅助（mmproj / MTP）缺失，跳过不阻断
        }
    }
    cloud_plan.auxiliary_downloads = retained;
    cloud_plan.model_path = hit.main.clone();
    cloud_plan.engine.model_path = hit.main.clone();
    Ok(())
}

/// 尝试命中平台共享卷；返回 `Ok(true)` 表示已零下载复用并短路下载阶段。
pub(crate) fn try_reuse_shared_model_volume(
    ssh: &SshTarget,
    workdir: &str,
    cloud_plan: &mut mangosteen_core::plan::CloudPlan,
    sink: crate::progress::ProgressSink<'_>,
) -> MnResult<bool> {
    let candidates = shared_model_candidates(cloud_plan.download_url.as_deref());
    if candidates.is_empty() {
        return Ok(false);
    }
    let plugin = mangosteen_engine::plugin::plugin_for(cloud_plan.engine.engine);
    let models_dir = plugin.map_or_else(
        || format!("{}/models", workdir.trim_end_matches('/')),
        |p| p.model_download_dir(workdir, &cloud_plan.engine.extra_args),
    );
    let prefix = format!("{}/", models_dir.trim_end_matches('/'));
    let rel_of = |path: &str| -> String {
        path.strip_prefix(&prefix)
            .map(str::to_string)
            .unwrap_or_else(|| path.rsplit('/').next().unwrap_or(path).to_string())
    };
    let main_rel = rel_of(&cloud_plan.model_path);
    let main_repo_rel = repo_relative_path(cloud_plan.download_url.as_deref());
    let aux: Vec<SharedAuxSpec> = cloud_plan
        .auxiliary_downloads
        .iter()
        .map(|a| SharedAuxSpec {
            flat_rel: rel_of(&a.path),
            repo_rel: repo_relative_path(Some(&a.url)),
            required: a.required,
        })
        .collect();

    let hit = match probe_shared_model(SharedModelProbeParams {
        target: ssh,
        candidates,
        main_rel,
        main_repo_rel,
        aux,
    })? {
        Some(hit) => hit,
        None => return Ok(false),
    };

    stage_enter(
        sink,
        DeployStage::Downloading,
        format!("命中平台共享模型卷 /model，跳过权重下载：{}", hit.dir),
    );
    // 引擎侧落地：普通引擎默认空实现（直接读 /model 路径）；
    // Strata qwen4 家族建只读软链到 --data-dir 平铺目录并写完成标记。
    if let Some(p) = plugin {
        p.prepare_shared_model(SharedModelReadyParams {
            target: ssh,
            workdir,
            extra_args: &cloud_plan.engine.extra_args,
            shared_dir: &hit.dir,
            main: &hit.main,
            aux: &hit.aux,
        })?;
    }

    apply_shared_model_hit(cloud_plan, &hit)?;

    let linked = hit.aux.iter().filter(|p| p.is_some()).count();
    stage_done(
        sink,
        DeployStage::Downloading,
        format!(
            "共享模型卷零下载复用完成：{}（主权重 + {linked} 个辅助文件）",
            hit.dir
        ),
    );
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 候选推导覆盖对话模板中的 `/model` 可获取模型；未入库 3 个 GGUF 仓库
    /// 仍产生候选但探测会因目录不存在而回落下载（此测试验证 URL → 仓库路径无偏差）。
    #[test]
    fn builtin_templates_candidate_repositories() {
        let cases = [
            (
                "https://hf-mirror.com/Qwen/Qwen3-0.6B",
                "/model/ModelScope/Qwen/Qwen3-0.6B",
            ),
            (
                "https://hf-mirror.com/Qwen/Qwen4-35B-A3B-FP8",
                "/model/ModelScope/Qwen/Qwen4-35B-A3B-FP8",
            ),
            (
                "https://hf-mirror.com/unsloth/Qwen3.8-27B-GGUF/resolve/main/Qwen3.8-27B-UD-Q4_K_M.gguf",
                "/model/ModelScope/unsloth/Qwen3.8-27B-GGUF",
            ),
            (
                "https://hf-mirror.com/JonathanColetti/Qwen3.8-27B-Uncensored-GGUF/resolve/main/Qwen3.8-27B-Uncensored-Q4_K_M.gguf",
                "/model/HuggingFace/JonathanColetti/Qwen3.8-27B-Uncensored-GGUF",
            ),
            (
                "https://hf-mirror.com/unsloth/Qwen4-35B-A3B-GGUF/resolve/main/UD-Q4_K_XL/Qwen4-35B-A3B-UD-Q4_K_XL-00001-of-00002.gguf",
                "/model/ModelScope/unsloth/Qwen4-35B-A3B-GGUF",
            ),
        ];
        for (url, expected_first) in cases {
            let cands = shared_model_candidates(Some(url));
            assert!(
                cands.iter().any(|c| c == expected_first),
                "url={url}, cands={cands:?}"
            );
            assert_eq!(cands.len(), 4);
        }
        // minimax-h3 引擎自管 bundle 无 download_url → 不走通用探测
        assert!(shared_model_candidates(None).is_empty());
    }

    /// 命中回写：主模型、mmproj、draft 与必需分片全部指向 /model 真实路径；
    /// 未命中的可选辅助置 None 且不残留在下载清单中。
    #[test]
    fn apply_shared_model_hit_rewrites_all_paths() {
        use mangosteen_core::plan::AuxiliaryDownload;
        let mut plan = super::super::gpu_profile_plan_tests::plan(65536, false);
        let dir = "/model/ModelScope/unsloth/Qwen3.8-27B-GGUF";
        let main = format!("{dir}/Qwen3.8-27B-UD-Q4_K_M.gguf");
        let mmproj = format!("{dir}/mmproj-BF16.gguf");
        plan.model_path = "/home/deploy/mangosteen/models/Qwen3.8-27B-UD-Q4_K_M.gguf".into();
        plan.engine.model_path = plan.model_path.clone();
        plan.mmproj_path = Some("/home/deploy/mangosteen/models/mmproj-BF16.gguf".into());
        plan.engine.mmproj_path = plan.mmproj_path.clone();
        plan.draft_model_path =
            Some("/home/deploy/mangosteen/models/MTP/mtp-Qwen3.8-27B-Q4_0.gguf".into());
        plan.engine.draft_model_path = plan.draft_model_path.clone();
        plan.auxiliary_downloads = vec![
            AuxiliaryDownload {
                url: "https://hf-mirror.com/unsloth/Qwen3.8-27B-GGUF/resolve/main/mmproj-BF16.gguf".into(),
                path: "/home/deploy/mangosteen/models/mmproj-BF16.gguf".into(),
                bytes: None,
                sha256: None,
                required: false,
            },
            AuxiliaryDownload {
                url: "https://hf-mirror.com/unsloth/Qwen3.8-27B-GGUF/resolve/main/MTP/mtp-Qwen3.8-27B-Q4_0.gguf".into(),
                path: "/home/deploy/mangosteen/models/MTP/mtp-Qwen3.8-27B-Q4_0.gguf".into(),
                bytes: None,
                sha256: None,
                required: false,
            },
        ];
        let hit = mangosteen_engine::SharedModelHit {
            dir: dir.into(),
            main: main.clone(),
            aux: vec![Some(mmproj.clone()), None],
        };
        apply_shared_model_hit(&mut plan, &hit).unwrap();
        assert_eq!(plan.model_path, main);
        assert_eq!(plan.engine.model_path, main);
        assert_eq!(plan.mmproj_path.as_deref(), Some(mmproj.as_str()));
        assert_eq!(plan.engine.mmproj_path.as_deref(), Some(mmproj.as_str()));
        assert_eq!(plan.draft_model_path, None);
        assert_eq!(plan.engine.draft_model_path, None);
        assert_eq!(plan.auxiliary_downloads.len(), 1);
        assert_eq!(plan.auxiliary_downloads[0].path, mmproj);
    }
}
