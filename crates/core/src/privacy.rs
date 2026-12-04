//! 隐私脱敏纯函数：掩码 IP / SSH 端点 / 错误原文，**保留实例 ID 明文**。
//!
//! ## 为什么放 core
//!
//! core 是所有 crate 的最底层公共依赖（engine / provider / base / orchestration
//! 均直接依赖 core），脱敏函数放这里零新增依赖边，各层统一调用同一份实现。
//!
//! ## 设计约束
//!
//! - 纯 `std`，无 regex 等外部依赖；
//! - 只脱敏「会暴露拓扑/凭证」的字符串：IP、主机、端口、SSH 端点、错误原文；
//! - 实例 ID（如 `i-abc123`、`uhost-xxx`）不是敏感信息，保持明文，便于运维定位；
//! - 判定采取保守策略：无法确定的数字串（如版本号）不掩码，只掩码结构明确的
//!   IPv4 四段字面量与 SSH 端点。

/// 掩码 IPv4 字面量：`192.168.1.100` → `***.***.***.***`。
///
/// 判定规则：连续四段、每段 0-255 的纯数字、以点分隔，且第四段后不紧跟数字。
///
/// 非 IPv4 的文本（含中文）按原样保留，避免切断多字节 UTF-8 字符。
pub fn redact_ip(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut i = 0usize;
    let mut last = 0usize;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            if let Some(end) = scan_ipv4_end(bytes, i) {
                out.push_str(&s[last..i]);
                out.push_str("***.***.***.***");
                i = end;
                last = i;
                continue;
            }
        }
        i += 1;
    }
    out.push_str(&s[last..]);
    out
}

/// 从 `start` 开始扫描 IPv4 字面量，返回第四段结束位置（若匹配）。
fn scan_ipv4_end(bytes: &[u8], start: usize) -> Option<usize> {
    let mut pos = start;
    for idx in 0..4 {
        let num_start = pos;
        while pos < bytes.len() && bytes[pos].is_ascii_digit() {
            pos += 1;
        }
        if pos == num_start {
            return None;
        }
        let part: u32 = std::str::from_utf8(&bytes[num_start..pos])
            .ok()?
            .parse()
            .ok()?;
        if part > 255 {
            return None;
        }
        if idx < 3 {
            if pos >= bytes.len() || bytes[pos] != b'.' {
                return None;
            }
            pos += 1;
        }
    }
    // 第四段后若紧跟数字，说明是更长的数字串（如 1.2.3.4.5），不视为 IPv4。
    if pos < bytes.len() && bytes[pos].is_ascii_digit() {
        return None;
    }
    Some(pos)
}

/// 掩码 SSH 端点：`user@192.168.1.10:22` → `user@***:***`。
///
/// 保留 `user`，掩码 host（IP 或域名）与端口。
pub fn redact_ssh(s: &str) -> String {
    let bytes = s.as_bytes();
    if let Some(at) = bytes.iter().position(|b| *b == b'@') {
        let before = &s[..at];
        let after = &s[at + 1..];
        let colon = after
            .as_bytes()
            .iter()
            .position(|b| *b == b':')
            .unwrap_or(after.len());
        let port_tail = &after[colon..];
        // host（IP 或域名）与端口均掩码为 ***。
        let host_masked = "***".to_string();
        // 端口部分 `:22` → `:***`；其余（如 `/path`）原样保留。
        let port_masked = if let Some(rest) = port_tail.strip_prefix(':') {
            let digits_end = rest
                .find(|c: char| !c.is_ascii_digit())
                .unwrap_or(rest.len());
            if digits_end == 0 {
                port_tail.to_string()
            } else {
                format!(":***{}", &rest[digits_end..])
            }
        } else {
            port_tail.to_string()
        };
        format!("{}@{}{}", before, host_masked, port_masked)
    } else {
        redact_ip(s)
    }
}

/// 掩码错误原文：取首个非空行，脱敏 IP / SSH 端点，截断到 200 字符。
///
/// 实例 ID 不会被误伤（如 `i-abc123 failed` 保持原样）。
pub fn redact_error(s: &str) -> String {
    let first = s.lines().find(|l| !l.trim().is_empty()).unwrap_or(s);
    let first = redact_ip(first);
    let first = redact_ssh(&first);
    if first.chars().count() > 200 {
        format!("{}…", first.chars().take(200).collect::<String>())
    } else {
        first
    }
}

/// 掩码节点端点：`host:port` → `***:***`（host 与 port 均掩码）。
///
/// 传入 `port` 只为表达「此处存在端口」，实际不输出，保持占位稳定。
pub fn redact_node(host: &str, port: u16) -> String {
    let _ = (host, port);
    "***:***".to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redact_ip_masks_ipv4() {
        assert_eq!(redact_ip("192.168.1.100"), "***.***.***.***");
        assert_eq!(
            redact_ip("实例 10.0.0.1:22 已就绪"),
            "实例 ***.***.***.***:22 已就绪"
        );
    }

    #[test]
    fn redact_ip_keeps_non_ip_numbers() {
        // 三段、版本号、单独端口不应被掩码
        assert_eq!(
            redact_ip("qwen2.5-7b-instruct:q4_k_m"),
            "qwen2.5-7b-instruct:q4_k_m"
        );
        assert_eq!(redact_ip("端口 22"), "端口 22");
    }

    #[test]
    fn redact_ssh_masks_host_and_port() {
        assert_eq!(redact_ssh("root@192.168.1.10:22"), "root@***:***");
        assert_eq!(redact_ssh("root@example.com:2222"), "root@***:***");
    }

    #[test]
    fn redact_error_takes_first_line_and_truncates() {
        // 多行只取首行
        assert_eq!(
            redact_error("连接 10.1.2.3 失败\n细节：password=x"),
            "连接 ***.***.***.*** 失败"
        );
        // 超 200 字符截断（字符数 ≤ 201 = 200 内容 + …）
        let long = "x".repeat(300);
        let out = redact_error(&long);
        assert!(out.chars().count() <= 201);
        assert!(out.ends_with('…'));
    }

    #[test]
    fn redact_node_masks_all() {
        assert_eq!(redact_node("10.0.0.1", 22), "***:***");
        assert_eq!(redact_node("example.com", 2222), "***:***");
    }

    #[test]
    fn instance_id_not_redacted() {
        // 实例 ID 保留明文（不敏感，便于运维定位）
        assert_eq!(
            redact_error("实例 i-abc123 部署失败"),
            "实例 i-abc123 部署失败"
        );
        assert_eq!(redact_error("uhost-xyz timeout"), "uhost-xyz timeout");
    }
}
