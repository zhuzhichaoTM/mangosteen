//! 驱动注册表构建：配置驱动的动态加载点。
//!
//! 归属：**算力执行层 · 多云统一适配层**。
//!
//! ## 加载规则
//!
//! 遍历 `config.providers`，对每个启用的服务商：
//!
//! 0. 若 `driver` 是**协议形态特殊**的服务商（当前为 `compshare`：
//!    UCloud RPC + SHA1 签名，无法用字段映射表达）→ 转交
//!    `cloud::compshare` 构造专用驱动；
//! 1. 若配置带了 `profile` 段 → 用它构造 [`RestDriver`]（**配置路径**）；
//! 2. 否则查内置 profile（autodl / ucloud / aliyun）→ 构造 [`RestDriver`]；
//! 3. 都没有 → 记入 `skipped`，**不中断**其它服务商的加载。
//!
//! 「部分失败不中断」是关键：某个服务商密钥没配好，不该导致整个客户端不可用。
//! 这与「部署失败自动降级重试」的容错哲学一致。
//!
//! ## 为什么第 0 步要排在最前
//!
//! `compshare` 若走通用 REST 路径会构造出一个「看起来注册成功、实际调不通」
//! 的驱动：签名算法无法用 `AuthStyle` 表达。必须先分流，避免用户拿到
//! 一个假就绪的服务商。

use std::sync::Arc;

use mangosteen_core::cloud::{DriverRegistry, ProviderDriver};
use mangosteen_core::config::{Config, ProviderConfig, SecretRef};
use mangosteen_core::{MnError, MnResult};

use super::drivers::rest::SharedRestDriver;
use super::drivers::{builtin_profile, Credentials, CurlTransport, RestDriverProfile, Transport};

/// 构建结果。
pub struct RegistryBuild {
    /// 已注册驱动
    pub registry: DriverRegistry,
    /// 跳过的服务商及原因
    pub skipped: Vec<(String, String)>,
}

/// 从配置构建驱动注册表。
///
/// 使用系统 curl 作为传输后端。
pub fn build_registry(config: &Config) -> RegistryBuild {
    build_registry_with(config, || {
        // body 走 stdin：UCloud 签名参数含私钥派生值，进 argv 会被 `ps` 看到。
        Arc::new(CurlTransport::with_body_via_stdin(30)) as Arc<dyn Transport + Send + Sync>
    })
}

/// 从配置构建，传输层由调用方提供（测试注入 mock）。
pub fn build_registry_with<F>(config: &Config, make_transport: F) -> RegistryBuild
where
    F: Fn() -> Arc<dyn Transport + Send + Sync>,
{
    let mut registry = DriverRegistry::new();
    let mut skipped = Vec::new();

    for (name, pc) in &config.providers {
        if !pc.enabled {
            skipped.push((name.clone(), "未启用（enabled = false）".to_string()));
            continue;
        }
        match build_one(name, pc, &make_transport) {
            Ok(driver) => registry.register(driver),
            Err(e) => skipped.push((name.clone(), user_facing_reason(&e))),
        }
    }

    RegistryBuild { registry, skipped }
}

/// 把内部错误转成「doctor / cloud providers 可直接展示」的用户向文案。
///
/// 原则：**只保留对用户有意义的信息**，剥离错误类型前缀（「配置项 `x`
/// 非法：」「请求非法：」等）——这些前缀是排障用，展示给用户只会制造
/// 噪音。comp share 缺密钥场景直接展示申请引导文案。
fn user_facing_reason(e: &MnError) -> String {
    match e {
        // 配置类错误：reason 已是面向用户的完整描述（申请链接等），
        // 去掉「配置项 `field` 非法：」前缀直接展示
        MnError::Config { reason, .. } => reason.clone(),
        // 请求类错误：去掉「请求非法：」前缀
        MnError::BadRequest { reason } => reason.clone(),
        // 其它错误：保留原 Display（已是用户向描述）
        other => other.to_string(),
    }
}

/// 构建单个驱动。
fn build_one<F>(
    name: &str,
    pc: &ProviderConfig,
    make_transport: &F,
) -> MnResult<Box<dyn ProviderDriver>>
where
    F: Fn() -> Arc<dyn Transport + Send + Sync>,
{
    // 0. 优云智算：UCloud RPC + SHA1 签名（通用 REST profile 表达不了），
    //    走 `compshare` 专用驱动。这是当前唯一内置、经验证的云厂商。
    if crate::compshare::handles(&pc.driver) {
        return build_compshare(name, pc, make_transport);
    }

    // 1. 解析 profile：内置优先，配置可覆盖
    let profile = resolve_profile(name, pc)?;

    // 2. 解析凭证
    let creds = resolve_credentials(name, pc)?;

    // 3. 构造驱动
    let transport = make_transport();
    let driver = SharedRestDriver::from_shared(profile, creds, transport)?;
    Ok(Box::new(driver))
}

/// 构造优云智算驱动。
///
/// 凭证分两段：`PublicKey` 放在 `options.public_key`（公开标识），
/// `PrivateKey` 走 `secret`（可加密来源）。这一点与 REST 服务商不同，
/// 所以单独一条路径。
fn build_compshare<F>(
    name: &str,
    pc: &ProviderConfig,
    make_transport: &F,
) -> MnResult<Box<dyn ProviderDriver>>
where
    F: Fn() -> Arc<dyn Transport + Send + Sync>,
{
    let private_key = resolve_private_key(name, pc)?;
    let transport: Arc<dyn crate::compshare::Transport + Send + Sync> = make_transport();
    let driver = crate::compshare::build_from_options(name, &pc.options, &private_key, transport)?;
    Ok(Box::new(driver))
}

/// 解析私钥（`secret` 字段）。
///
/// 错误文案以「优云智算需要申请 API 公钥和私钥」开头、附注册链接；
/// `build_registry_with` 的 `user_facing_reason` 会剥掉「配置项 `field`
/// 非法：」前缀，doctor / cloud providers 展示时即为干净的申请引导。
fn resolve_private_key(name: &str, pc: &ProviderConfig) -> MnResult<String> {
    if pc.secret.is_none() {
        return Err(MnError::config(
            format!("providers.{name}.secret"),
            "优云智算需要申请 API 公钥和私钥，申请链接:\
             https://passport.compshare.cn/register?referral_code=D7ulbLWjdVHCJ0gNwdFxoa",
        ));
    }
    let key = pc.secret.resolve(mangosteen_platform::paths::real_env)?;
    if key.trim().is_empty() {
        return Err(MnError::config(
            format!("providers.{name}.secret"),
            "优云智算需要申请 API 公钥和私钥，申请链接:\
             https://passport.compshare.cn/register?referral_code=D7ulbLWjdVHCJ0gNwdFxoa",
        ));
    }
    Ok(key)
}

/// 解析 profile。
fn resolve_profile(name: &str, pc: &ProviderConfig) -> MnResult<RestDriverProfile> {
    // 优先用配置里覆盖的 profile（用户自定义或厂商改版后的修正）
    if let Some(overridden) = pc.profile.as_ref() {
        let mut p: RestDriverProfile = serde_json::from_value(overridden.clone()).map_err(|e| {
            MnError::config(
                format!("providers.{name}.profile"),
                format!("profile 结构非法：{e}"),
            )
        })?;
        if p.name.trim().is_empty() {
            p.name = name.to_string();
        }
        p.validate()?;
        return Ok(p);
    }
    // 退回内置
    builtin_profile(&pc.driver).ok_or_else(|| MnError::DriverUnavailable {
        provider: format!(
            "{}（驱动 `{}` 既无内置 profile，配置里也没有 profile 段）",
            name, pc.driver
        ),
    })
}

/// 解析凭证。
///
/// 双凭证只在驱动**确实使用** `DoubleHeader` 认证时才成立。
/// 不能凭「配置里有没有 access_key_id」判断——那会把单 Token 服务商误判成双凭证。
fn resolve_credentials(name: &str, pc: &ProviderConfig) -> MnResult<Credentials> {
    let secret = &pc.secret;
    if secret.is_none() {
        return Err(MnError::config(
            format!("providers.{name}.secret"),
            "未配置凭证。云端算力必须提供 API Token（推荐用 env 形式避免明文落盘）",
        ));
    }
    let id = secret.resolve(mangosteen_platform::paths::real_env)?;

    // 只有 profile 声明了 DoubleHeader，才去 options 里取第二段凭证
    let needs_second = pc
        .profile
        .as_ref()
        .map(profile_uses_double_header)
        .unwrap_or(false)
        || pc
            .profile
            .is_none()
            .then(|| builtin_profile(&pc.driver))
            .flatten()
            .map(|p| matches!(p.auth, super::drivers::AuthStyle::DoubleHeader { .. }))
            .unwrap_or(false);

    if !needs_second {
        return Ok(Credentials::token(id));
    }

    let second = pc
        .options
        .get("access_key_id")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            MnError::config(
                format!("providers.{name}.options.access_key_id"),
                "该服务商使用双凭证认证，必须提供 access_key_id",
            )
        })?;
    Ok(Credentials::pair(id, second))
}

/// 判断配置里的 profile 是否使用双凭证认证。
fn profile_uses_double_header(profile: &serde_json::Value) -> bool {
    profile
        .get("auth")
        .and_then(|a| a.get("type"))
        .and_then(|t| t.as_str())
        .map(|t| t == "double_header")
        .unwrap_or(false)
}

/// 检查配置能否构成可用的云端能力，返回人类可读的诊断。
///
/// 供 `mangosteen doctor` 使用。
pub fn diagnose(config: &Config) -> Vec<String> {
    let mut out = Vec::new();
    let enabled: Vec<&String> = config
        .providers
        .iter()
        .filter(|(_, p)| p.enabled)
        .map(|(k, _)| k)
        .collect();

    if enabled.is_empty() {
        out.push("未启用任何云服务商：本地资源不足时无法降级到云端".to_string());
        return out;
    }

    for name in enabled {
        let pc = &config.providers[name];

        // 优云智算走专用驱动，**没有** REST profile——漏掉这个分流会让诊断
        // 输出「无内置 profile，将被跳过」这种与事实相反的警告。
        // body 走 stdin：UCloud 签名参数含私钥派生值，进 argv 会被 `ps` 看到。
        if crate::compshare::handles(&pc.driver) {
            let built = build_compshare(name, pc, &|| {
                Arc::new(CurlTransport::with_body_via_stdin(30)) as Arc<dyn Transport + Send + Sync>
            });
            if let Err(e) = built {
                out.push(format!("服务商 `{name}`：{e}"));
            }
            continue;
        }

        match resolve_credentials(name, pc) {
            Ok(_) => {
                if builtin_profile(&pc.driver).is_none() && pc.profile.is_none() {
                    out.push(format!(
                        "服务商 `{name}`：驱动 `{}` 无内置 profile 且未提供 profile 段，将被跳过",
                        pc.driver
                    ));
                }
            }
            Err(e) => out.push(format!("服务商 `{name}`：{e}")),
        }
    }

    if let SecretRef::Inline(_) = config
        .providers
        .values()
        .find(|p| p.enabled)
        .map(|p| p.secret.clone())
        .unwrap_or(SecretRef::None)
    {
        out.push("检测到内联明文密钥：建议改用 secret = { env = \"VAR_NAME\" } 形式".to_string());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::drivers::transport::MockTransport;
    use mangosteen_core::config::SchedulerConfig;
    use std::collections::BTreeMap;

    fn base_config() -> Config {
        Config {
            cloud: Default::default(),
            config_version: 1,
            gateway: Default::default(),
            scheduler: SchedulerConfig::default(),
            local: Default::default(),
            storage: mangosteen_core::config::StorageConfig {
                default_source: "modelscope".to_string(),
                allowed_read_roots: vec![],
                verify_hash: false,
                max_model_bytes: 1 << 30,
            },
            providers: BTreeMap::new(),
            model_sources: BTreeMap::new(),
            remote_devices: Vec::new(),
            model_whitelist: BTreeMap::new(),
            remote_inference: None,
            remote_inferences: Vec::new(),
        }
    }

    fn provider(driver: &str, secret: SecretRef, enabled: bool) -> ProviderConfig {
        ProviderConfig {
            driver: driver.to_string(),
            enabled,
            display_name: None,
            secret,
            options: BTreeMap::new(),
            priority: 1.0,
            profile: None,
        }
    }

    fn mock_factory() -> impl Fn() -> Arc<dyn Transport + Send + Sync> {
        || {
            Arc::new(MockTransport::always(
                200,
                r#"{"code":"Success","data":{"list":[]}}"#,
            )) as Arc<dyn Transport + Send + Sync>
        }
    }

    /// 构造一个 compshare 服务商配置。
    fn compshare_provider(secret: SecretRef, with_public_key: bool) -> ProviderConfig {
        let mut options = BTreeMap::new();
        options.insert("image_id".to_string(), "img-1".to_string());
        options.insert("region".to_string(), "cn-wlcb".to_string());
        options.insert("zone".to_string(), "cn-wlcb-01".to_string());
        if with_public_key {
            options.insert("public_key".to_string(), "pk-test".to_string());
        }
        ProviderConfig {
            driver: "compshare".to_string(),
            enabled: true,
            display_name: None,
            secret,
            options,
            priority: 1.0,
            profile: None,
        }
    }

    #[test]
    fn skips_disabled_providers() {
        let mut c = base_config();
        c.providers.insert(
            "compshare".into(),
            compshare_provider(SecretRef::Inline("sk".into()), true),
        );
        c.providers.get_mut("compshare").unwrap().enabled = false;
        let r = build_registry_with(&c, mock_factory());
        assert!(r.registry.is_empty());
        assert_eq!(r.skipped.len(), 1);
        assert!(r.skipped[0].1.contains("未启用"));
    }

    #[test]
    fn registers_enabled_compshare_provider() {
        let mut c = base_config();
        c.providers.insert(
            "compshare".into(),
            compshare_provider(SecretRef::Inline("sk".into()), true),
        );
        let r = build_registry_with(&c, mock_factory());
        assert_eq!(r.registry.len(), 1, "skipped: {:?}", r.skipped);
        assert!(r.registry.contains("compshare"));
    }

    #[test]
    fn missing_secret_is_skipped_not_fatal() {
        let mut c = base_config();
        c.providers.insert(
            "compshare".into(),
            compshare_provider(SecretRef::None, true),
        );
        c.providers.insert(
            "other".into(),
            provider("other-rest", SecretRef::Inline("tok".into()), true),
        );
        let r = build_registry_with(&c, mock_factory());
        // 一个失败不应影响另一个（容错要求）；`other-rest` 无内置 profile 会被跳过
        assert_eq!(r.registry.len(), 0);
        assert_eq!(r.skipped.len(), 2);
        assert!(r.skipped.iter().any(|(n, _)| n == "compshare"));
        assert!(r.skipped[0].1.contains("私钥") || r.skipped[1].1.contains("私钥"));
    }

    #[test]
    fn unknown_driver_is_skipped_with_reason() {
        let mut c = base_config();
        c.providers.insert(
            "mystery".into(),
            provider("mystery-cloud", SecretRef::Inline("tok".into()), true),
        );
        let r = build_registry_with(&c, mock_factory());
        assert!(r.registry.is_empty());
        assert!(r.skipped[0].1.contains("mystery-cloud"));
    }

    #[test]
    fn env_secret_resolution() {
        std::env::set_var("MANGOSTEEN_TEST_TOKEN", "env-token-value");
        let mut c = base_config();
        c.providers.insert(
            "compshare".into(),
            compshare_provider(SecretRef::Env("MANGOSTEEN_TEST_TOKEN".into()), true),
        );
        let r = build_registry_with(&c, mock_factory());
        assert_eq!(r.registry.len(), 1, "skipped: {:?}", r.skipped);
        std::env::remove_var("MANGOSTEEN_TEST_TOKEN");
    }

    #[test]
    fn missing_env_secret_is_reported() {
        let mut c = base_config();
        c.providers.insert(
            "compshare".into(),
            compshare_provider(SecretRef::Env("MANGOSTEEN_ABSENT_TOKEN_XYZ".into()), true),
        );
        let r = build_registry_with(&c, mock_factory());
        assert!(r.registry.is_empty());
        assert!(r.skipped[0].1.contains("环境变量"), "got {:?}", r.skipped);
    }

    #[test]
    fn diagnose_flags_no_providers() {
        let c = base_config();
        let d = diagnose(&c);
        assert!(d[0].contains("未启用任何云服务商"));
    }

    #[test]
    fn diagnose_flags_inline_secret() {
        let mut c = base_config();
        c.providers.insert(
            "compshare".into(),
            compshare_provider(SecretRef::Inline("plain-text-key".into()), true),
        );
        let d = diagnose(&c);
        assert!(d.iter().any(|s| s.contains("内联明文密钥")), "{d:?}");
    }

    #[test]
    fn diagnose_flags_missing_credentials() {
        let mut c = base_config();
        c.providers.insert(
            "compshare".into(),
            compshare_provider(SecretRef::None, true),
        );
        let d = diagnose(&c);
        assert!(
            d.iter().any(|s| s.contains("未配置") || s.contains("私钥")),
            "{d:?}"
        );
    }

    // ---------------------------------------------------------- compshare 分流

    #[test]
    fn compshare_is_registered_via_driver() {
        let mut c = base_config();
        c.providers.insert(
            "compshare".into(),
            compshare_provider(SecretRef::Inline("sk-test".into()), true),
        );
        let r = build_registry_with(&c, mock_factory());
        assert_eq!(r.registry.len(), 1, "skipped: {:?}", r.skipped);
        let d = r.registry.get("compshare").unwrap();
        assert_eq!(d.display_name(), "优云智算（Compshare）");
        // 能力必须如实声明
        let caps = d.capabilities();
        assert!(caps.on_demand_create);
        assert!(caps.stop_start);
    }

    #[test]
    fn compshare_without_public_key_is_skipped_with_hint() {
        let mut c = base_config();
        c.providers.insert(
            "compshare".into(),
            compshare_provider(SecretRef::Inline("sk-test".into()), false),
        );
        let r = build_registry_with(&c, mock_factory());
        assert!(r.registry.is_empty());
        assert_eq!(r.skipped.len(), 1);
        // 错误必须告诉用户公钥该填哪
        assert!(r.skipped[0].1.contains("public_key"), "{:?}", r.skipped);
    }

    #[test]
    fn compshare_without_secret_is_skipped() {
        let mut c = base_config();
        c.providers.insert(
            "compshare".into(),
            compshare_provider(SecretRef::None, true),
        );
        let r = build_registry_with(&c, mock_factory());
        assert!(r.registry.is_empty());
        // 跳过原因应包含申请链接（用户据此去注册账号）
        assert!(
            r.skipped[0].1.contains("passport.compshare.cn"),
            "{:?}",
            r.skipped
        );
    }

    #[test]
    fn compshare_without_image_id_is_skipped() {
        // 设计：build 阶段不校验 image_id（list 查询不需要），
        // 缺 image_id 的驱动仍能注册（部署创建实例时才报错）
        let mut c = base_config();
        let mut pc = compshare_provider(SecretRef::Inline("sk".into()), true);
        pc.options.remove("image_id");
        c.providers.insert("compshare".into(), pc);
        let r = build_registry_with(&c, mock_factory());
        assert_eq!(r.registry.len(), 1, "缺 image_id 仍应注册（延迟校验）");
        assert!(r.skipped.is_empty(), "{:?}", r.skipped);
    }

    #[test]
    fn compshare_failure_does_not_break_other_providers() {
        // 容错要求：一个服务商配置错误，其它仍应可用
        let mut c = base_config();
        c.providers.insert(
            "compshare".into(),
            compshare_provider(SecretRef::None, true), // 缺私钥 → 失败
        );
        c.providers.insert(
            "other".into(),
            provider("other-rest", SecretRef::Inline("tok".into()), true),
        );
        let r = build_registry_with(&c, mock_factory());
        assert!(r.registry.is_empty());
        assert_eq!(r.skipped.len(), 2);
        assert!(r.skipped.iter().any(|(n, _)| n == "compshare"));
    }

    #[test]
    fn compshare_driver_name_is_not_confused_with_ucloud_profile() {
        // 配置 profile 与 compshare 专用驱动是两条路径，不能混淆
        assert!(crate::compshare::handles("compshare"));
        assert!(!crate::compshare::handles("ucloud"));
        assert!(builtin_profile("ucloud").is_none());
    }

    #[test]
    fn diagnose_reports_compshare_config_problem() {
        let mut c = base_config();
        c.providers.insert(
            "compshare".into(),
            compshare_provider(SecretRef::None, true),
        );
        let d = diagnose(&c);
        assert!(
            d.iter()
                .any(|s| s.contains("compshare") && s.contains("私钥")),
            "{d:?}"
        );
    }

    #[test]
    fn diagnose_is_silent_for_valid_compshare() {
        // 用 env 形式提供私钥，避免触发「内联明文密钥」告警——
        // 那是有意保留的既有提示，不属于 compshare 配置问题
        std::env::set_var("MANGOSTEEN_TEST_COMPSHARE_SK", "sk-test");
        let mut c = base_config();
        c.providers.insert(
            "compshare".into(),
            compshare_provider(SecretRef::Env("MANGOSTEEN_TEST_COMPSHARE_SK".into()), true),
        );
        let d = diagnose(&c);
        assert!(d.is_empty(), "合法配置不应有告警：{d:?}");
        std::env::remove_var("MANGOSTEEN_TEST_COMPSHARE_SK");
    }
}
