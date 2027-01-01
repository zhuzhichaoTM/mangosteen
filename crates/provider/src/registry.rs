//! 驱动注册表构建：静态清单驱动的动态加载点。
//!
//! 归属：**算力执行层 · 多云统一适配层**。
//!
//! ## 加载规则
//!
//! 遍历 `BUILTIN_PROVIDER_REGISTRATIONS`，按配置的 `driver` 名选第一个
//! 匹配的注册项，把通用 [`ProviderBuildContext`] 交给它的工厂：
//!
//! 1. 专用驱动（当前为 `compshare`：UCloud RPC + SHA1 签名，无法用字段
//!    映射表达）由自己的模块导出 [`ProviderRegistration`]；
//! 2. 通用 REST 驱动是清单最后一个兜底项（`driver = "*"`），吃配置里的
//!    `profile` 段或内置 profile；
//! 3. 都没匹配到 → 记入 `skipped`，**不中断**其它服务商的加载。
//!
//! 「部分失败不中断」是关键：某个服务商密钥没配好，不该导致整个客户端不可用。
//! 这与「部署失败自动降级重试」的容错哲学一致。
//!
//! ## 框架零感知
//!
//! 本文件**不含任何厂商专属分支或字面量**。新增云厂商只需：
//! 实现 `ProviderDriver` → 导出 `pub static REGISTRATION` → 在清单加一行。
//! 本文件与网关、编排器、CLI 一行不动（与引擎静态注册同构）。

use std::sync::Arc;

use mangosteen_core::cloud::{DriverRegistry, ProviderDriver};
use mangosteen_core::config::{Config, ProviderConfig, SecretRef};
use mangosteen_core::{MnError, MnResult};

use super::drivers::rest::SharedRestDriver;
use super::drivers::{builtin_profile, Credentials, CurlTransport, RestDriverProfile, Transport};

/// 驱动构造上下文：框架传给注册项的通用参数。
///
/// 与 `mangosteen_engine::EngineBuildContext` 同构——上层只装配「配置值」，
/// 不认识任何具体云厂商类型。新增服务商不改本结构、不改构造签名。
pub struct ProviderBuildContext<'a> {
    /// 配置里的服务商实例名（如 `compshare-prod`）。
    pub name: &'a str,
    /// 该服务商的完整配置（driver / secret / options / profile / priority）。
    pub provider_config: &'a ProviderConfig,
    /// 传输层工厂。body 走 stdin 避免私钥派生参数进 argv 被 `ps` 看到。
    pub make_transport: &'a dyn Fn() -> Arc<dyn Transport + Send + Sync>,
}

/// 云厂商静态注册项。
///
/// 每个驱动模块导出一个 `pub static REGISTRATION`，声明自己的驱动名与
/// 工厂函数；框架只遍历清单，不 `match` 具体厂商。
#[derive(Debug, Clone, Copy)]
pub struct ProviderRegistration {
    /// 配置里 `driver = "..."` 的匹配标识；`"*"` 表示兜底项（必须放最后）。
    pub driver: &'static str,
    /// 从通用上下文构造驱动实例。
    pub factory: fn(&ProviderBuildContext<'_>) -> MnResult<Box<dyn ProviderDriver>>,
}

impl ProviderRegistration {
    /// 该注册项是否服务给定驱动名（大小写不敏感，与旧 `handles` 语义一致）。
    pub fn matches(&self, driver: &str) -> bool {
        self.driver == "*" || self.driver.eq_ignore_ascii_case(driver.trim())
    }
}

/// 通用 REST 驱动的注册项：配置 profile 路径的兜底实现。
///
/// 必须是清单最后一项——专用驱动优先，避免「看似注册成功、实际调不通」。
pub static REST_REGISTRATION: ProviderRegistration = ProviderRegistration {
    driver: "*",
    factory: register_rest,
};

/// 内置驱动清单（唯一来源，进程级静态）。
///
/// 新增云厂商只在此加一行引用；未适配的驱动名由兜底项给出明确拒绝。
pub static BUILTIN_PROVIDER_REGISTRATIONS: &[&ProviderRegistration] =
    &[&crate::compshare::REGISTRATION, &REST_REGISTRATION];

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
    build_registry_with_registrations(config, make_transport, BUILTIN_PROVIDER_REGISTRATIONS)
}

/// 从配置与指定清单构建注册表。
///
/// 这是自动扩展的通用入口：框架代码不变，注入不同清单即可获得不同驱动集。
pub fn build_registry_with_registrations<F>(
    config: &Config,
    make_transport: F,
    registrations: &[&ProviderRegistration],
) -> RegistryBuild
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
        match build_one(name, pc, &make_transport, registrations) {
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

/// 按静态清单构建单个驱动。框架层无厂商分支。
fn build_one<F>(
    name: &str,
    pc: &ProviderConfig,
    make_transport: &F,
    registrations: &[&ProviderRegistration],
) -> MnResult<Box<dyn ProviderDriver>>
where
    F: Fn() -> Arc<dyn Transport + Send + Sync>,
{
    let ctx = ProviderBuildContext {
        name,
        provider_config: pc,
        make_transport,
    };
    let registration = registrations
        .iter()
        .find(|r| r.matches(&pc.driver))
        .ok_or_else(|| MnError::DriverUnavailable {
            provider: format!("{}（驱动 `{}` 未注册）", name, pc.driver),
        })?;
    (registration.factory)(&ctx)
}

/// 通用 REST 驱动工厂：配置 profile 或内置 profile + 凭证。
fn register_rest(ctx: &ProviderBuildContext<'_>) -> MnResult<Box<dyn ProviderDriver>> {
    let profile = resolve_profile(ctx.name, ctx.provider_config)?;
    let creds = resolve_credentials(ctx.name, ctx.provider_config)?;
    let transport = (ctx.make_transport)();
    Ok(Box::new(SharedRestDriver::from_shared(
        profile, creds, transport,
    )?))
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
/// 供 `mangosteen doctor` 使用。与构建走同一条注册路径——
/// 诊断说「可用」就一定能注册成功，反之亦然。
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
        let make =
            || Arc::new(CurlTransport::with_body_via_stdin(30)) as Arc<dyn Transport + Send + Sync>;
        if let Err(e) = build_one(
            name,
            &config.providers[name],
            &make,
            BUILTIN_PROVIDER_REGISTRATIONS,
        ) {
            let reason = user_facing_reason(&e);
            out.push(format!("服务商 `{name}`：{reason}"));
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
            media: Default::default(),
            cost_guard: Default::default(),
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
        std::env::set_var("MANGOSTEEN_ABSENT_TOKEN_XYZ", "");
        let mut c = base_config();
        c.providers.insert(
            "compshare".into(),
            compshare_provider(SecretRef::Env("MANGOSTEEN_ABSENT_TOKEN_XYZ".into()), true),
        );
        let r = build_registry_with(&c, mock_factory());
        assert!(r.registry.is_empty());
        assert!(r.skipped[0].1.contains("环境变量"), "got {:?}", r.skipped);
        std::env::remove_var("MANGOSTEEN_ABSENT_TOKEN_XYZ");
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

    // ---------------------------------------------------------- 静态注册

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
        // 配置 profile 与专用驱动是两条路径，不能混淆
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

    /// 新厂商只需一个静态注册项即可被框架自动加载——本测试用注入清单模拟，
    /// 证明 registry.rs 的构建逻辑对厂商零感知。
    #[test]
    fn new_vendor_registers_without_framework_change() {
        struct Dummy;
        impl ProviderDriver for Dummy {
            fn name(&self) -> &str {
                "dummy-vendor"
            }
            fn display_name(&self) -> &str {
                "Dummy Vendor"
            }
            fn capabilities(&self) -> mangosteen_core::cloud::DriverCapabilities {
                mangosteen_core::cloud::DriverCapabilities::default()
            }
            fn list_available_specs(&self) -> MnResult<Vec<mangosteen_core::cloud::AvailableSpec>> {
                Ok(vec![])
            }
            fn create(
                &self,
                _spec_id: &str,
                _name: Option<&str>,
            ) -> MnResult<mangosteen_core::cloud::Instance> {
                unimplemented!()
            }
            fn start(&self, _id: &str) -> MnResult<mangosteen_core::cloud::Instance> {
                unimplemented!()
            }
            fn stop(&self, _id: &str) -> MnResult<mangosteen_core::cloud::Instance> {
                unimplemented!()
            }
            fn destroy(&self, _id: &str) -> MnResult<()> {
                unimplemented!()
            }
            fn describe(&self, _id: &str) -> MnResult<mangosteen_core::cloud::Instance> {
                unimplemented!()
            }
            fn list(&self) -> MnResult<Vec<mangosteen_core::cloud::Instance>> {
                Ok(vec![])
            }
        }

        fn register(_ctx: &ProviderBuildContext<'_>) -> MnResult<Box<dyn ProviderDriver>> {
            Ok(Box::new(Dummy))
        }
        static DUMMY: ProviderRegistration = ProviderRegistration {
            driver: "dummy-vendor",
            factory: register,
        };

        let mut c = base_config();
        c.providers.insert(
            "dummy".into(),
            provider("dummy-vendor", SecretRef::Inline("tok".into()), true),
        );
        // 注入清单只含新厂商：框架构建逻辑一行未改，自动识别并注册。
        let r = build_registry_with_registrations(&c, mock_factory(), &[&DUMMY]);
        assert_eq!(r.registry.len(), 1, "skipped: {:?}", r.skipped);
        assert_eq!(
            r.registry.get("dummy-vendor").unwrap().display_name(),
            "Dummy Vendor"
        );
    }
}
