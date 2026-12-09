// 拆分自 orchestrator.rs（include! 嵌入，同一模块作用域）。
/// 把用户显式选定的规格排到最前。失败时保留原排序，由创建阶段尝试其它候选。
fn prefer_requested_spec(ordered: &mut Vec<CreateCandidate>, requested: Option<&str>) {
    let Some(want) = requested else { return };
    if let Some(hit) = ordered.iter().position(|c| c.spec_id == want) {
        let chosen = ordered.remove(hit);
        ordered.insert(0, chosen);
    }
}

/// 实例建出来但起不来，是否值得换下一个候选。
///
/// 实测踩到：优云 P40 能创建成功，但随后进入 `Failed`（该卡型在目标可用区
/// 实际无可用容量，或镜像与卡型不兼容）。这种失败与「选哪个节点」强相关，
/// 换一台就可能好；而鉴权/余额类错误换节点也一样。
fn is_retryable_instance_failure(e: &MnError) -> bool {
    match e {
        MnError::Provider { code, .. } => {
            matches!(
                code.as_str(),
                "instance_failed" | "instance_destroyed" | "start_timeout"
            )
        }
        _ => false,
    }
}

/// 关闭实例，遇到异步任务中的临时错误时重试；不删除实例和磁盘。
fn stop_with_retry(
    driver: &dyn mangosteen_core::cloud::ProviderDriver,
    instance_id: &str,
) -> MnResult<()> {
    const ATTEMPTS: usize = 6;
    let mut last: Option<MnError> = None;
    for i in 0..ATTEMPTS {
        match driver.stop(instance_id) {
            Ok(_) => return Ok(()),
            Err(e) => {
                let text = e.to_string().to_ascii_lowercase();
                let transient = text.contains("8903")
                    || text.contains("in the task")
                    || text.contains("try again later");
                last = Some(e);
                if !transient || i + 1 == ATTEMPTS {
                    break;
                }
                std::thread::sleep(Duration::from_secs(3 + 2 * i as u64));
            }
        }
    }
    Err(last.unwrap_or_else(|| MnError::Network {
        stage: "关闭云端实例".to_string(),
        reason: "未知失败".to_string(),
    }))
}

/// 创建实例失败是否值得换下一个候选重试。
///
/// ## 判据
///
/// 只看「这个规格/这个可用区暂时没有资源」这一类：
///  * 厂商错误码 226604（规格无库存）
///  * 文案含「无库存」「售罄」「sold out」「no stock」「not enough resource」
///
/// **不**重试的情况：鉴权失败、参数非法、余额不足、配额超限——
/// 这些换节点也一样，继续试只会把同一个错误重复 N 遍并拉长等待。
fn is_retryable_create_error(e: &MnError) -> bool {
    let text = e.to_string();
    let lower = text.to_ascii_lowercase();
    const PATTERNS: &[&str] = &[
        "226604",
        "无库存",
        "售罄",
        "sold out",
        "no stock",
        "not enough resource",
        "insufficient resource",
        "resource not enough",
    ];
    PATTERNS.iter().any(|p| lower.contains(p))
}

/// 厂商返回码是否在给定集合中（用于「账户/库存类错误快速失败」判定）。
///
/// `code` 来自 `MnError::Provider { code }`，通常是字符串形式的厂商数字码
/// （如 "226601"）。解析失败按不匹配处理（保守：宁可重试也不误判为不可重试）。
///
/// 集合成员应全部来自 `crate::compshare::retcode::codes`——本函数只做
/// 「字符串 → i64 → 集合成员」的机械判定，码表本身的唯一权威在 retcode.rs。
fn vendor_code_is(code: &str, candidates: &[i64]) -> bool {
    code.parse::<i64>()
        .map(|c| candidates.contains(&c))
        .unwrap_or(false)
}

/// 在错误消息里附加「资源清理结果」。
///
/// 关键信息：若清理失败，必须让用户看到残留的实例 ID 与手动清理命令，
/// 否则会静默产生费用。
fn augment_with_cleanup(base: MnError, instance: &Instance, cleanup: MnResult<()>) -> MnError {
    let suffix = match cleanup {
        Ok(()) => format!(
            "\n已自动关闭实例 {}，保留实例与磁盘，停止计费，可在后续部署中复用。",
            instance.id
        ),
        Err(e) => format!(
            "\n⚠ 自动关闭实例 {} 失败：{e}\n\
             实例已保留但可能仍在计费，请在云端控制台关闭它。",
            instance.id
        ),
    };
    MnError::Provider {
        provider: instance.provider.clone(),
        code: "provision_rollback".to_string(),
        message: format!("{base}{suffix}"),
    }
}

