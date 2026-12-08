//! 上游模型名动态探测与请求重写（2026-12-05 用户裁决）。
//!
//! ## 背景
//!
//! 网关 alias（如 `qwen3.8-flash-next-125b`）与上游引擎实际 served name
//! 不一致时，上游返回 404 `model_not_found`：
//!
//! - llama.cpp：`--model-alias` 与台账 ID 一致，无需重写；
//! - Strata `--model-path` 模式：以「文件自身名」作为模型 ID（如
//!   `qwen3.8-flash-next-iq2_xs`），与 alias 不一致。
//!
//! Strata `--custom-label` 实测会加 `custom-` 前缀并规范化（用户否决），
//! 因此在网关侧动态探测上游 `/v1/models` 拿实名并重写出站请求。
//!
//! ## 缓存
//!
//! 按后端 `host:port` 缓存上游模型名列表（进程内静态，首查后复用）。
//! 上游模型列表变化极罕见（部署不变则不变），网关重启即刷新。

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

/// 上游后端标识（与转发目标的关键字段，避免依赖编排层类型）。
pub(crate) struct UpstreamInfo {
    pub host: String,
    pub port: u16,
    pub api_key: Option<String>,
    pub tls: bool,
    pub tls_cert_path: Option<String>,
}

/// 上游模型名缓存：key = `host:port`。
fn cache() -> &'static Mutex<HashMap<String, Vec<String>>> {
    static CACHE: OnceLock<Mutex<HashMap<String, Vec<String>>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// 查询上游 `/v1/models`（带鉴权），返回模型 ID 列表。
fn fetch_upstream_models(info: &UpstreamInfo) -> Option<Vec<String>> {
    let scheme = if info.tls { "https" } else { "http" };
    let url = format!("{}://{}:{}/v1/models", scheme, info.host, info.port);
    let mut cmd = std::process::Command::new("curl");
    // 统一安全参数（禁重定向，防 Bearer 头随 30x 泄露）。
    for arg in mangosteen_platform::curl::args(10) {
        cmd.arg(arg);
    }
    cmd.arg("-H").arg("Content-Type: application/json");
    if let Some(key) = &info.api_key {
        cmd.arg("-H").arg(format!("Authorization: Bearer {key}"));
    }
    if info.tls {
        if let Some(cert) = &info.tls_cert_path {
            cmd.arg("--cacert").arg(cert);
        } else {
            cmd.arg("--insecure");
        }
        if let Some(port) = url
            .split("://")
            .nth(1)
            .and_then(|s| s.split('/').next())
            .and_then(|s| s.rsplit_once(':'))
            .map(|(_, p)| p)
        {
            cmd.arg("--resolve")
                .arg(format!("llama-server:{port}:127.0.0.1"));
        }
    }
    let out = cmd.arg(&url).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let body: serde_json::Value = serde_json::from_slice(&out.stdout).ok()?;
    let ids: Vec<String> = body
        .get("data")?
        .as_array()?
        .iter()
        .filter_map(|m| m.get("id").and_then(|i| i.as_str()).map(String::from))
        .collect();
    if ids.is_empty() {
        None
    } else {
        Some(ids)
    }
}

/// 取上游实名映射：请求 model → 上游实际 served name。
///
/// 命中规则（按优先级）：
/// 1. 请求 model 为空/auto → 不改写（调用方 normalize 已填 model_id）；
/// 2. 请求 model 恰为上游实名之一 → 不改写；
/// 3. 单模型上游 → 改写为唯一实名；
/// 4. 多模型上游且无精确匹配 → 不改写（交由上游报错，避免误路由）。
pub(crate) fn resolve_upstream_model(info: &UpstreamInfo, requested: &str) -> Option<String> {
    let requested = requested.trim();
    if requested.is_empty() || requested == "auto" {
        return None;
    }
    let key = format!("{}:{}", info.host, info.port);
    let models = {
        let guard = cache().lock().unwrap_or_else(|e| e.into_inner());
        guard.get(&key).cloned()
    };
    let models = match models {
        Some(m) => m,
        None => {
            let fetched = fetch_upstream_models(info)?;
            cache()
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(key, fetched.clone());
            fetched
        }
    };
    if models.iter().any(|m| m == requested) {
        return None; // 已是实名
    }
    if models.len() == 1 {
        return models.into_iter().next();
    }
    None
}

/// 改写出站请求 body 的 `model` 字段为上游实名。
///
/// 解析失败或无映射时原样返回。非推理路径调用方自行跳过。
pub(crate) fn rewrite_body_model(body: Vec<u8>, info: &UpstreamInfo) -> Vec<u8> {
    let mut v: serde_json::Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(_) => return body,
    };
    let requested = v.get("model").and_then(|m| m.as_str()).unwrap_or("");
    match resolve_upstream_model(info, requested) {
        Some(real) => {
            v["model"] = serde_json::Value::String(real);
            serde_json::to_vec(&v).unwrap_or(body)
        }
        None => body,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(port: u16) -> UpstreamInfo {
        UpstreamInfo {
            host: "127.0.0.1".to_string(),
            port,
            api_key: Some("k".to_string()),
            tls: false,
            tls_cert_path: None,
        }
    }

    #[test]
    fn rewrite_replaces_alias_with_single_upstream_name() {
        let i = info(18081);
        cache().lock().unwrap_or_else(|e| e.into_inner()).insert(
            "127.0.0.1:18081".to_string(),
            vec!["qwen3.8-flash-next-iq2_xs".to_string()],
        );
        let body = br#"{"model":"qwen3.8-flash-next-125b","messages":[]}"#.to_vec();
        let out = rewrite_body_model(body, &i);
        let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(v["model"], "qwen3.8-flash-next-iq2_xs");
    }

    #[test]
    fn rewrite_keeps_body_when_model_already_real() {
        let i = info(18082);
        cache().lock().unwrap_or_else(|e| e.into_inner()).insert(
            "127.0.0.1:18082".to_string(),
            vec!["qwen3.8-flash-next-iq2_xs".to_string()],
        );
        let body = br#"{"model":"qwen3.8-flash-next-iq2_xs","messages":[]}"#.to_vec();
        let out = rewrite_body_model(body.clone(), &i);
        assert_eq!(out, body);
    }

    #[test]
    fn rewrite_skips_empty_and_auto() {
        let i = info(18083);
        cache()
            .lock()
            .unwrap()
            .insert("127.0.0.1:18083".to_string(), vec!["real-name".to_string()]);
        for m in ["", "auto"] {
            let body = format!(r#"{{"model":"{m}","messages":[]}}"#).into_bytes();
            let out = rewrite_body_model(body.clone(), &i);
            assert_eq!(out, body, "model={m:?} 不应改写");
        }
    }

    #[test]
    fn rewrite_keeps_body_for_multi_model_without_match() {
        let i = info(18084);
        cache().lock().unwrap_or_else(|e| e.into_inner()).insert(
            "127.0.0.1:18084".to_string(),
            vec!["a".to_string(), "b".to_string()],
        );
        let body = br#"{"model":"qwen3.8-flash-next-125b","messages":[]}"#.to_vec();
        let out = rewrite_body_model(body.clone(), &i);
        assert_eq!(out, body, "多模型无匹配不应改写");
    }
}
