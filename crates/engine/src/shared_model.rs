//! 平台共享模型卷 `/model` 零下载复用探测（全引擎通用）。
//!
//! ## 背景
//!
//! 优云智算节点挂载 40T 同构 UPFS 只读共享卷 `/model`，按
//! `/model/ModelScope/<owner>/<repo>`、`/model/HuggingFace/<owner>/<repo>`、
//! `/model/Sinapisai/<owner>/<repo>` 预置了 732 个模型仓库（31.85 TiB）。
//! `qwen4-35b-a3b-fp8` 的 vLLM 插件已通过 `shared_model_probe_script`
//! 实现了「命中共享卷即跳过 60GB 重复下载」；本模块把该能力**提升为
//! 引擎无关的通用前置阶段**，让 llama.cpp / Strata / vLLM 全部受益
//! （军规一：编排主链路不出现引擎判定分支）。
//!
//! ## 判定口径（绝不「只看目录存在」）
//!
//! 对候选目录逐个校验模板真正需要的权重：
//! * 主文件（或 vLLM 整仓库目录）：非空文件，或 safetensors 分片数与
//!   `model.safetensors.index.json` 声明一致（单文件仓库则要求存在非空
//!   `.safetensors`）；
//! * 全部 `required` 辅助分片（如 125B 的 00002、35B 的分片2/2）必须非空；
//! * 可选辅助（mmproj / MTP draft）命中则一并映射，缺失不阻断。
//!
//! 同时兼容两种落盘布局：模板平铺名（`UD-Q4_K_XL/…` 取 basename）与
//! 仓库内相对路径（`UD-Q4_K_XL/…` 原名），避免把下载 URL 的路径语义
//! 与本地落盘路径混为一谈。
//!
//! 命中后输出 `<dir>`、`<main>` 及每个辅助文件的实际绝对路径，由编排层
//! 回写 `CloudPlan` 并短路下载阶段；未命中时原样回落框架下载链路。

use crate::remote::{self, SshTarget};
use mangosteen_core::{MnError, MnResult};

/// 一个辅助文件的探测描述。
#[derive(Debug, Clone)]
pub struct SharedAuxSpec {
    /// 相对 `models_dir` 的平铺文件名（下载落盘口径）。
    pub flat_rel: String,
    /// 仓库内相对路径（下载 URL 口径，可能与 `flat_rel` 不同）。
    pub repo_rel: Option<String>,
    /// 是否为必须文件（分片缺失会导致权重不完整）。
    pub required: bool,
}

/// 探测入参（军规十一：函数入参 ≤5 时使用结构体）。
#[derive(Debug, Clone)]
pub struct SharedModelProbeParams<'a> {
    pub target: &'a SshTarget,
    /// 候选共享目录（按优先级排序，如 `/model/ModelScope/<repo>`）。
    pub candidates: Vec<String>,
    /// 主文件相对 `models_dir` 的路径；vLLM 整仓库时为仓库目录名。
    pub main_rel: String,
    /// 主文件在仓库内的相对路径（含 `UD-Q4_K_XL/` 等子目录时与 `main_rel` 不同）。
    pub main_repo_rel: Option<String>,
    /// 辅助文件清单，顺序与返回值的 `aux` 一一对应。
    pub aux: Vec<SharedAuxSpec>,
}

/// 命中结果：共享目录 + 主路径 + 与入参 `aux` 一一对应的实际路径。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SharedModelHit {
    pub dir: String,
    pub main: String,
    pub aux: Vec<Option<String>>,
}

/// 从 `download_url` 推导平台共享卷候选目录。
///
/// 兼容两种模板形态：
/// * GGUF 文件地址：`https://hf-mirror.com/unsloth/Qwen3.8-27B-GGUF/resolve/main/<file>`
///   → 仓库 `unsloth/Qwen3.8-27B-GGUF`；
/// * vLLM 整仓库地址：`https://hf-mirror.com/Qwen/Qwen4-35B-A3B-FP8`
///   → 仓库 `Qwen/Qwen4-35B-A3B-FP8`。
///
/// 无 `download_url`（如 `minimax-h3` 的引擎自管 bundle）时返回空列表，
/// 由引擎插件自己的 `/model` 复用逻辑处理。
pub fn shared_model_candidates(download_url: Option<&str>) -> Vec<String> {
    let Some(url) = download_url.map(str::trim).filter(|s| !s.is_empty()) else {
        return Vec::new();
    };
    let after_scheme = url.split_once("://").map(|(_, rest)| rest).unwrap_or(url);
    let before_file = after_scheme
        .split_once("resolve/main/")
        .map(|(before, _)| before)
        .unwrap_or(after_scheme)
        .trim_end_matches('/');
    let repo = before_file
        .split_once('/')
        .map(|(_, rest)| rest)
        .unwrap_or("")
        .trim_end_matches('/');
    // 仓库标识必须形如 `<owner>/<repo>`，且不含路径穿越/shell 危险字符。
    if !repo.contains('/')
        || repo.contains("..")
        || repo
            .chars()
            .any(|c| c.is_whitespace() || c == '\'' || c == '"' || c == '$' || c == ';')
    {
        return Vec::new();
    }
    vec![
        format!("/model/ModelScope/{repo}"),
        format!("/model/HuggingFace/{repo}"),
        format!("/model/Sinapisai/{repo}"),
        format!("/model/{repo}"),
    ]
}

/// 从 `download_url` 提取 `resolve/main/` 之后的仓库内相对路径。
pub fn repo_relative_path(download_url: Option<&str>) -> Option<String> {
    let url = download_url?.trim();
    let rel = url.split_once("resolve/main/")?.1.trim();
    if rel.is_empty() || rel.contains("..") || rel.contains('\'') {
        return None;
    }
    Some(rel.to_string())
}

/// 远端 shell 参数安全引用（单引号包裹并转义内部单引号）。
pub(crate) fn sh_quote(s: &str) -> String {
    if !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./:=+@".contains(c))
    {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}

/// 去重并过滤空路径。
fn unique_paths(flat: &str, repo: Option<&str>) -> Vec<String> {
    let mut out = Vec::new();
    for p in [Some(flat), repo] {
        if let Some(p) = p.map(str::trim).filter(|s| !s.is_empty()) {
            if !out.iter().any(|x| x == p) && !p.contains("..") && !p.contains('\'') {
                out.push(p.to_string());
            }
        }
    }
    out
}

/// 生成共享卷探测脚本：命中输出 `HIT|…` + `MAIN|…` + `AUX|<idx>|…`，否则 `none`。
pub fn shared_model_probe_script(params: &SharedModelProbeParams<'_>) -> String {
    let mut s = String::new();
    if params.candidates.is_empty() {
        s.push_str("echo none\n");
        return s;
    }
    let mut main_paths = unique_paths(&params.main_rel, params.main_repo_rel.as_deref());
    // 整仓库目录形态（vLLM）：候选目录本身就是仓库根，无需再拼 `<repo_basename>`；
    // 放在最后，保证 GGUF 文件形态优先按文件名精确匹配。
    main_paths.push(String::new());
    s.push_str("for d in");
    for cand in &params.candidates {
        s.push(' ');
        s.push_str(&sh_quote(cand));
    }
    s.push_str("; do\n");
    s.push_str("  [ -d \"$d\" ] || continue\n");
    s.push_str("  MAIN=''\n");
    s.push_str("  for rel in");
    for rel in &main_paths {
        s.push(' ');
        s.push_str(&sh_quote(rel));
    }
    s.push_str("; do\n");
    s.push_str("    p=\"$d/$rel\"\n");
    s.push_str("    if [ -d \"$p\" ]; then\n");
    // vLLM 整仓库目录：按 model.safetensors.index.json 声明的分片数校验，
    // 或单文件仓库要求存在非空 .safetensors（与 vllm.rs 同口径）。
    s.push_str("      idx=\"$p/model.safetensors.index.json\"\n");
    s.push_str("      if [ -f \"$idx\" ]; then\n");
    s.push_str("        exp=$(grep -o '\"[^\"]*\\.safetensors\"' \"$idx\" 2>/dev/null | sort -u | wc -l)\n");
    s.push_str("        act=$(find \"$p\" -maxdepth 1 -name '*.safetensors' -size +0c 2>/dev/null | wc -l)\n");
    s.push_str(
        "        if [ \"$exp\" -gt 0 ] && [ \"$act\" -ge \"$exp\" ]; then MAIN=\"${p%/}\"; break; fi\n",
    );
    s.push_str("      elif find \"$p\" -maxdepth 1 -name '*.safetensors' -size +0c 2>/dev/null | grep -q .; then\n");
    s.push_str("        MAIN=\"${p%/}\"; break\n");
    s.push_str("      fi\n");
    s.push_str("    elif [ -s \"$p\" ]; then\n");
    s.push_str("      MAIN=\"$p\"; break\n");
    s.push_str("    fi\n");
    s.push_str("  done\n");
    s.push_str("  [ -n \"$MAIN\" ] || continue\n");
    s.push_str("  MISSING=0\n");
    for (i, aux) in params.aux.iter().enumerate() {
        let var = format!("AUX{i}");
        let paths = unique_paths(&aux.flat_rel, aux.repo_rel.as_deref());
        s.push_str(&format!("  {var}=''\n"));
        s.push_str("  for rel in");
        for rel in &paths {
            s.push(' ');
            s.push_str(&sh_quote(rel));
        }
        s.push_str("; do\n");
        s.push_str("    p=\"$d/$rel\"\n");
        s.push_str("    if [ -s \"$p\" ]; then ");
        s.push_str(&format!("{var}=\"$p\"; break"));
        s.push_str("; fi\n");
        s.push_str("  done\n");
        if aux.required {
            s.push_str(&format!("  [ -n \"${var}\" ] || MISSING=1\n"));
        }
    }
    s.push_str("  [ \"$MISSING\" -eq 0 ] || continue\n");
    s.push_str("  echo \"HIT|$d\"\n");
    s.push_str("  echo \"MAIN|$MAIN\"\n");
    for (i, aux) in params.aux.iter().enumerate() {
        let var = format!("AUX{i}");
        let label = if aux.required { "REQ" } else { "OPT" };
        s.push_str(&format!("  echo \"AUX|{i}|{label}|${{{var}:-none}}\"\n"));
    }
    s.push_str("  exit 0\n");
    s.push_str("done\n");
    s.push_str("echo none\n");
    s
}

/// 解析探测输出；未命中返回 `Ok(None)`。
pub fn parse_shared_model_probe(output: &str, aux_len: usize) -> Option<SharedModelHit> {
    let mut dir: Option<String> = None;
    let mut main: Option<String> = None;
    let mut aux: Vec<Option<String>> = vec![None; aux_len];
    for line in output.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("HIT|") {
            dir = Some(rest.trim().to_string());
        } else if let Some(rest) = line.strip_prefix("MAIN|") {
            main = Some(rest.trim().to_string());
        } else if let Some(rest) = line.strip_prefix("AUX|") {
            let mut it = rest.splitn(3, '|');
            let idx = it.next()?.parse::<usize>().ok()?;
            let _kind = it.next()?;
            let path = it.next()?.trim();
            if let Some(slot) = aux.get_mut(idx) {
                *slot = (path != "none" && !path.is_empty()).then(|| path.to_string());
            }
        }
    }
    Some(SharedModelHit {
        dir: dir?,
        main: main?,
        aux,
    })
}

/// 经 SSH 探测平台共享模型卷，命中则返回实际权重路径映射。
pub fn probe_shared_model(params: SharedModelProbeParams<'_>) -> MnResult<Option<SharedModelHit>> {
    if params.candidates.is_empty() || params.main_rel.is_empty() {
        return Ok(None);
    }
    let script = shared_model_probe_script(&params);
    let out = remote::ssh_exec(params.target, &script, 120)?;
    let last = out.trim().lines().last().unwrap_or("").trim();
    if last == "none" {
        return Ok(None);
    }
    parse_shared_model_probe(&out, params.aux.len())
        .map(Some)
        .ok_or_else(|| MnError::Network {
            stage: "共享模型卷探测".to_string(),
            reason: format!("远端返回无法解析的探测结果：{out}"),
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn candidates_derived_from_gguf_and_vllm_urls() {
        assert_eq!(
            shared_model_candidates(Some(
                "https://hf-mirror.com/unsloth/Qwen3.8-27B-GGUF/resolve/main/Qwen3.8-27B-UD-Q4_K_M.gguf"
            )),
            vec![
                "/model/ModelScope/unsloth/Qwen3.8-27B-GGUF",
                "/model/HuggingFace/unsloth/Qwen3.8-27B-GGUF",
                "/model/Sinapisai/unsloth/Qwen3.8-27B-GGUF",
                "/model/unsloth/Qwen3.8-27B-GGUF",
            ]
        );
        assert_eq!(
            shared_model_candidates(Some("https://hf-mirror.com/Qwen/Qwen4-35B-A3B-FP8"))[0],
            "/model/ModelScope/Qwen/Qwen4-35B-A3B-FP8"
        );
        assert!(shared_model_candidates(None).is_empty());
        assert!(shared_model_candidates(Some("https://hf-mirror.com/")).is_empty());
        assert!(shared_model_candidates(Some("https://hf-mirror.com/a/../b")).is_empty());
    }

    #[test]
    fn repo_relative_path_extracts_subdirectory() {
        assert_eq!(
            repo_relative_path(Some(
                "https://hf-mirror.com/unsloth/Qwen4-35B-A3B-GGUF/resolve/main/UD-Q4_K_XL/Qwen4-35B-A3B-UD-Q4_K_XL-00001-of-00002.gguf"
            ))
            .as_deref(),
            Some("UD-Q4_K_XL/Qwen4-35B-A3B-UD-Q4_K_XL-00001-of-00002.gguf")
        );
        assert_eq!(
            repo_relative_path(Some("https://hf-mirror.com/Qwen/Qwen3-0.6B")),
            None
        );
    }

    #[test]
    fn probe_script_is_valid_bash_and_checks_required_aux() {
        let params = SharedModelProbeParams {
            target: &SshTarget {
                host: "127.0.0.1".into(),
                port: 22,
                user: "root".into(),
                password: None,
                privilege_password: None,
                identity_file: None,
            },
            candidates: vec!["/model/ModelScope/unsloth/Qwen4-35B-A3B-GGUF".into()],
            main_rel: "Qwen4-35B-A3B-UD-Q4_K_XL-00001-of-00002.gguf".into(),
            main_repo_rel: Some("UD-Q4_K_XL/Qwen4-35B-A3B-UD-Q4_K_XL-00001-of-00002.gguf".into()),
            aux: vec![
                SharedAuxSpec {
                    flat_rel: "Qwen4-35B-A3B-UD-Q4_K_XL-00002-of-00002.gguf".into(),
                    repo_rel: Some(
                        "UD-Q4_K_XL/Qwen4-35B-A3B-UD-Q4_K_XL-00002-of-00002.gguf".into(),
                    ),
                    required: true,
                },
                SharedAuxSpec {
                    flat_rel: "mmproj-BF16.gguf".into(),
                    repo_rel: None,
                    required: false,
                },
            ],
        };
        let script = shared_model_probe_script(&params);
        assert!(script.contains("/model/ModelScope/unsloth/Qwen4-35B-A3B-GGUF"));
        assert!(script.contains("UD-Q4_K_XL/Qwen4-35B-A3B-UD-Q4_K_XL-00001-of-00002.gguf"));
        assert!(script.contains("MISSING=1"));
        let out = std::process::Command::new("bash")
            .args(["-n", "-c", &script])
            .output()
            .expect("bash -n 可执行");
        assert!(
            out.status.success(),
            "脚本语法错误：{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    #[test]
    fn probe_script_executes_hit_and_miss_on_local_fixture() {
        let base =
            std::env::temp_dir().join(format!("mangosteen-shared-probe-{}", std::process::id()));
        let repo_dir = base.join("unsloth/Qwen3.8-27B-GGUF");
        let mtp_dir = repo_dir.join("MTP");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&mtp_dir).unwrap();
        std::fs::write(repo_dir.join("Qwen3.8-27B-UD-Q4_K_M.gguf"), b"GGUF").unwrap();
        std::fs::write(mtp_dir.join("mtp-Qwen3.8-27B-Q4_0.gguf"), b"GGUF").unwrap();

        let params = SharedModelProbeParams {
            target: &SshTarget {
                host: "127.0.0.1".into(),
                port: 22,
                user: "root".into(),
                password: None,
                privilege_password: None,
                identity_file: None,
            },
            candidates: vec![repo_dir.to_string_lossy().to_string()],
            main_rel: "Qwen3.8-27B-UD-Q4_K_M.gguf".into(),
            main_repo_rel: None,
            aux: vec![
                SharedAuxSpec {
                    flat_rel: "MTP/mtp-Qwen3.8-27B-Q4_0.gguf".into(),
                    repo_rel: None,
                    required: false,
                },
                SharedAuxSpec {
                    flat_rel: "mmproj-BF16.gguf".into(),
                    repo_rel: None,
                    required: false,
                },
            ],
        };
        let script = shared_model_probe_script(&params);
        let out = std::process::Command::new("bash")
            .args(["-c", &script])
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        let hit = parse_shared_model_probe(&text, params.aux.len()).expect("应命中共享卷");
        assert_eq!(
            hit.main,
            repo_dir
                .join("Qwen3.8-27B-UD-Q4_K_M.gguf")
                .to_string_lossy()
        );
        assert_eq!(
            hit.aux[0],
            Some(
                mtp_dir
                    .join("mtp-Qwen3.8-27B-Q4_0.gguf")
                    .to_string_lossy()
                    .to_string()
            )
        );
        assert_eq!(hit.aux[1], None, "可选 mmproj 缺失不阻断");

        // 主文件缺失 → none
        std::fs::remove_file(repo_dir.join("Qwen3.8-27B-UD-Q4_K_M.gguf")).unwrap();
        let out = std::process::Command::new("bash")
            .args(["-c", &script])
            .output()
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "none");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// vLLM 整仓库：候选目录本身就是仓库根，无需再拼 `<repo_basename>`；
    /// 按 index 分片数校验，命中输出不带尾斜杠的绝对路径。
    #[test]
    fn probe_script_matches_vllm_repo_root() {
        let dir =
            std::env::temp_dir().join(format!("mangosteen-shared-vllm-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("model.safetensors.index.json"),
            r#"{"weight_map":{"w":"model-00001-of-00001.safetensors"}}"#,
        )
        .unwrap();
        std::fs::write(dir.join("model-00001-of-00001.safetensors"), b"weights").unwrap();

        let params = SharedModelProbeParams {
            target: &SshTarget {
                host: "127.0.0.1".into(),
                port: 22,
                user: "root".into(),
                password: None,
                privilege_password: None,
                identity_file: None,
            },
            candidates: vec![dir.to_string_lossy().to_string()],
            main_rel: "Qwen3-0.6B".into(),
            main_repo_rel: None,
            aux: vec![],
        };
        let script = shared_model_probe_script(&params);
        let out = std::process::Command::new("bash")
            .args(["-c", &script])
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        let hit = parse_shared_model_probe(&text, 0).expect("应命中整仓库目录");
        assert_eq!(hit.main, dir.to_string_lossy().to_string());
        assert!(!hit.main.ends_with('/'), "命中路径不应带尾斜杠");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
