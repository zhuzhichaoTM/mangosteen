/// 纯函数版优先级解析（与 cloud_launch_config 内联逻辑同构）：
/// config 配置 → 台账定钥 → 随机生成。
fn resolve_key_priority(
    configured: Option<String>,
    ledger_key: Option<String>,
    generated: &str,
) -> String {
    configured
        .filter(|k| !k.trim().is_empty())
        .or(ledger_key)
        .unwrap_or_else(|| generated.to_string())
}

/// 用户配置固定 key 时，台账与启动一致使用配置值。
#[test]
fn configured_key_wins_over_ledger_and_random() {
    let key = resolve_key_priority(
        Some("my-fixed-key".into()),
        Some("ledger-key".into()),
        "random-key",
    );
    assert_eq!(key, "my-fixed-key");
}

/// 未配置时复用台账定钥（重启/恢复路径绝不换钥——修复 400 bug）。
#[test]
fn ledger_key_reused_when_not_configured() {
    let key = resolve_key_priority(None, Some("ledger-key".into()), "random-key");
    assert_eq!(key, "ledger-key");
}

/// 全新部署且未配置：随机兜底。
#[test]
fn random_key_when_nothing_configured() {
    let key = resolve_key_priority(None, None, "random-key");
    assert_eq!(key, "random-key");
}

/// 空白配置视同未配置（filter 语义）。
#[test]
fn blank_config_falls_through_to_ledger() {
    let key = resolve_key_priority(Some("   ".into()), Some("ledger-key".into()), "r");
    assert_eq!(key, "ledger-key");
}
