use super::*;

/// 默认配置下，注册表必须包含全部内置源。
///
/// 这条守的是一个真实踩过的坑：`model_source_registry()` 曾手写
/// `vec![modelscope, huggingface]`，与 `ModelSourceRegistry::builtin()`
/// 形成两份清单。新增 hf-mirror 时只改了后者，导致配置路径上
/// 永远报「未知模型源 hf-mirror」，而 UI 的默认源正是它。
#[test]
fn default_config_exposes_all_builtin_sources() {
    let cfg = Config::sample();
    let reg = cfg.model_source_registry().unwrap();

    for expected in ["modelscope", "hf", "hf-mirror"] {
        assert!(
            reg.get(expected).is_some(),
            "内置源 `{expected}` 不在注册表里——内置清单又分叉了"
        );
    }
}

/// 只有 hf-mirror / hf 支持关键字搜索；modelscope 必须明确不支持。
#[test]
fn search_capability_matches_reality() {
    let reg = crate::source::ModelSourceRegistry::builtin();
    assert!(reg
        .get("hf-mirror")
        .and_then(|s| s.search_url_template.as_ref())
        .is_some());
    assert!(
        reg.get("modelscope")
            .and_then(|s| s.search_url_template.as_ref())
            .is_none(),
        "ModelScope 没有公开检索接口，不应声明支持搜索"
    );
}
