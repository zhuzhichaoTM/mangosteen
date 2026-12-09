use super::*;
use crate::model::Quantization;

fn base_config() -> Config {
    Config::sample()
}

#[test]
fn sample_config_is_valid() {
    assert!(base_config().validate().is_ok());
}

#[test]
fn sample_roundtrips_through_toml() {
    let c = base_config();
    let text = c.to_toml().unwrap();
    let back = Config::from_toml(&text).unwrap();
    assert_eq!(back, c);
}

#[test]
fn tomllib_defaults_fill_missing_sections() {
    // 只给最小必填（storage），其余取默认
    let text = r#"
[storage]
models_dir = "/m"
cache_dir = "/c"
"#;
    let c = Config::from_toml(text).unwrap();
    assert_eq!(c.gateway.port, crate::DEFAULT_GATEWAY_PORT);
    assert!(c.scheduler.local_first, "local_first 必须默认 true");
    assert_eq!(c.local.default_context, default_ctx());
    assert!(c.providers.is_empty());
    assert!(!c.has_cloud_capability());
}

#[test]
fn disabled_providers_not_counted() {
    // 内置服务商只剩 compshare（启用）；占位服务商已移除，
    // 其余厂商由用户在 config.toml 按需添加
    let c = base_config();
    let enabled = c.enabled_providers();
    assert!(enabled.contains(&"compshare"));
    assert_eq!(enabled.len(), 1);
}

#[test]
fn secret_inline_and_env() {
    let s = SecretRef::Inline("abc".into());
    assert_eq!(s.resolve(|_| None).unwrap(), "abc");
    assert_eq!(s.redacted(), "<inline:***redacted***>");

    let s = SecretRef::Env("MY_KEY".into());
    assert_eq!(
        s.resolve(|k| if k == "MY_KEY" {
            Some("v".into())
        } else {
            None
        })
        .unwrap(),
        "v"
    );
    assert!(s.resolve(|_| None).is_err());
    assert_eq!(s.redacted(), "${MY_KEY}");
}

#[test]
fn secret_none_resolves_empty() {
    assert_eq!(SecretRef::None.resolve(|_| None).unwrap(), "");
    assert!(SecretRef::None.is_none());
}

#[test]
fn secret_empty_inline_rejected() {
    assert!(SecretRef::Inline(String::new()).resolve(|_| None).is_err());
}

#[test]
fn storage_access_control_blocks_escape() {
    let s = StorageConfig {
        allowed_read_roots: vec![PathBuf::from("/data/gguf")],
        verify_hash: false,
        max_model_bytes: 1 << 30,
        default_source: default_model_source(),
    };
    assert!(s.is_read_allowed(Path::new("/data/gguf/q.gguf")));
    assert!(s.is_read_allowed(Path::new("/data/gguf/other.gguf")));
    assert!(!s.is_read_allowed(Path::new("/etc/passwd")));
    // 路径穿越必须被拦住
    assert!(!s.is_read_allowed(Path::new("/opt/mangosteen/models/../../etc/passwd")));
    // 前缀相同但不是子目录，也不应放行
    assert!(!s.is_read_allowed(Path::new("/opt/mangosteen/models-evil/x.gguf")));
}

#[test]
fn local_config_validation() {
    let mut l = LocalConfig::default();
    assert!(l.validate().is_ok());

    l.default_context = 1024;
    l.min_context = 2048;
    assert!(l.validate().is_err());

    let l = LocalConfig {
        port_range_start: 80,
        ..Default::default()
    };
    assert!(l.validate().is_err());

    let l = LocalConfig {
        batch_size: 0,
        ..Default::default()
    };
    assert!(l.validate().is_err());
}

#[test]
fn port_allocation_wraps() {
    let l = LocalConfig {
        port_range_start: 11_435,
        port_range_end: 11_437,
        ..Default::default()
    };
    assert_eq!(l.port_at_offset(0), 11_435);
    assert_eq!(l.port_at_offset(2), 11_437);
    assert_eq!(l.port_at_offset(3), 11_435); // 回绕
    assert_eq!(l.port_at_offset(100), 11_436);
}

#[test]
fn scheduler_rejects_excessive_retries() {
    let mut s = SchedulerConfig::default();
    assert!(s.validate().is_ok());
    s.max_fallbacks = 100;
    assert!(s.validate().is_err());
}

#[test]
fn gateway_requires_key_when_enabled() {
    let mut g = GatewayConfig::default();
    assert!(g.validate().is_ok());
    g.require_api_key = true;
    assert!(g.validate().is_err(), "开启鉴权但无密钥必须报错");
    g.api_key = SecretRef::Env("GATEWAY_KEY".into());
    assert!(g.validate().is_ok());
}

#[test]
fn config_paths_priority_order() {
    let p = ConfigPaths {
        explicit: Some(PathBuf::from("/explicit/config.toml")),
        user_config_dir: PathBuf::from("/home/u/.config/mangosteen"),
        system_config_dir: Some(PathBuf::from("/etc/mangosteen")),
    };
    let c = p.candidates();
    assert_eq!(c.len(), 3);
    assert_eq!(c[0], PathBuf::from("/explicit/config.toml"));
    assert_eq!(
        c[1],
        PathBuf::from("/home/u/.config/mangosteen/config.toml")
    );
    assert_eq!(c[2], PathBuf::from("/etc/mangosteen/config.toml"));
}

#[test]
fn invalid_toml_reports_field() {
    let text = "[storage]\nmax_model_bytes = 0\n";
    let e = Config::from_toml(text).unwrap_err();
    let msg = e.to_string();
    assert!(msg.contains("storage.max_model_bytes"), "got: {msg}");
}

#[test]
fn quant_and_kv_parse_from_config_text() {
    let text = r#"
[local]
kv_cache = "q8_0"
"#;
    let c = Config::from_toml(text).unwrap();
    assert_eq!(c.local.kv_cache, KvCacheType::Q8_0);
    // 确保 Quantization 的 serde 表达与文本形式一致
    let q: Quantization = "Q4_K_M".parse().unwrap();
    assert_eq!(q, Quantization::Q4KM);
}
