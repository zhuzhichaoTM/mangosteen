/// 停滞次数上限必须是 3，且必须真的被判定逻辑引用。
///
/// 现场：日志刷了 3 轮 × 5 次 `已下载 16810714528 字节，大小已停滞`，
/// 字节数一个都没涨，白白烧掉十几分钟。旧逻辑只看「尝试次数」，
/// 不看「有没有真的下动」。
#[test]
fn stall_limit_is_three() {
    let src = include_str!("remote_download.rs");
    assert!(
        src.contains("const MAX_STALLED_ATTEMPTS: u32 = 3;"),
        "停滞上限应为 3"
    );
    // 必须真的用在判定里，不能只是声明
    assert!(
        src.contains("stalled_attempts >= MAX_STALLED_ATTEMPTS"),
        "停滞上限必须参与判定"
    );
    // 跨续传比较：有增长（文件变大或 `.aria2` 位图刷新）就要清零，
    // 否则连接还活着也会被误判为卡死
    assert!(
        src.contains("if size > size_at_last_attempt || amtime > amtime_at_last_attempt {"),
        "必须以『本次续传是否带来增长』为判据"
    );
}

/// 「连续」语义：有增长必须清零计数。
#[test]
fn stall_counter_resets_on_growth() {
    let src = include_str!("remote_download.rs");
    let idx = src
        .find("if size > size_at_last_attempt || amtime > amtime_at_last_attempt {")
        .expect("缺少增长判定");
    // 按字符取窗口，避免字节索引切到中文注释中间
    let window: String = src[idx..].chars().take(200).collect();
    assert!(
        window.contains("stalled_attempts = 0;"),
        "有增长时必须把停滞计数清零，否则慢速下载会被误杀"
    );
}
