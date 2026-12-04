//! 隐私脱敏：统一处理日志中的敏感信息（IP 地址、主机名、凭证等）。
//!
//! ## 为什么需要统一脱敏
//!
//! 部署日志会输出到终端、CLI、以及前端 UI。IP 地址、主机名、API Key、
//! 密码等属于敏感信息，直接打印会泄露基础设施拓扑。
//!
//! 本模块提供纯函数脱敏工具，供各层日志输出前调用。所有函数都是纯函数，
//! 无副作用，易于测试。

/// IPv4 地址正则（简化版，不含 0.0.0.0/255.255.255.255）。
fn is_ipv4(s: &str) -> bool {
    let parts: Vec<&str> = s.split('.').collect();
    if parts.len() != 4 {
        return false;
    }
    parts
        .iter()
        .all(|p| p.parse::<u8>().is_ok() && !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
}

/// 判断字符串是否可能是 IP 地址或主机名（简单启发式）。
///
/// 匹配模式：
/// - IPv4: `1.2.3.4`、`192.168.1.1`
/// - IPv6 简写: `::1`、`fe80::1`（不含完整展开形式）
/// - 主机名: `example.com`、`node-01.internal`
/// - 带端口: `1.2.3.4:8080`、`host:22`
fn looks_like_host(s: &str) -> bool {
    if s.is_empty() || s.len() > 253 {
        return false;
    }
    // 提取 host 部分（去掉端口）
    let host = if let Some(idx) = s.rfind(':') {
        // 检查冒号后是否全是数字（端口）
        let port_part = &s[idx + 1..];
        if port_part.chars().all(|c| c.is_ascii_digit()) && !port_part.is_empty() {
            &s[..idx]
        } else {
            s
        }
    } else {
        s
    };
    if host.is_empty() {
        return false;
    }
    // IPv4
    if is_ipv4(host) {
        return true;
    }
    // IPv6 简写（含 ::）
    if host.contains("::") {
        return true;
    }
    // 主机名：至少一个点，且不含空格/特殊字符
    if host.contains('.')
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_')
    {
        return true;
    }
    false
}

/// 脱敏字符串中的 IP 地址和主机名。
///
/// 将所有匹配的 IP/主机名替换为 `<节点>`。用于日志输出前的统一清洗。
///
/// # 示例
///
/// ```
/// use mangosteen_platform::privacy::redact_ip;
///
/// let s = "实例 117.50.163.222:23 已就绪";
/// assert_eq!(redact_ip(s), "实例 <节点>:23 已就绪");
/// ```
pub fn redact_ip(s: &str) -> String {
    let mut result = s.to_string();
    // 简单逐词扫描替换（避免正则依赖）
    let words: Vec<&str> = s.split_whitespace().collect();
    if words.len() == s.split_whitespace().count() {
        // 重建字符串，逐词替换
        let mut out = String::new();
        let mut first = true;
        for word in words {
            if !first {
                out.push(' ');
            }
            first = false;
            // 检查是否包含 host:port 格式
            if let Some(replaced) = redact_host_port(word) {
                out.push_str(&replaced);
            } else if looks_like_host(word) {
                out.push_str("<节点>");
            } else {
                out.push_str(word);
            }
        }
        return out;
    }
    // fallback：直接返回原字符串
    result.clear();
    result.push_str(s);
    result
}

/// 处理 host:port 格式的脱敏。
fn redact_host_port(word: &str) -> Option<String> {
    // 匹配 user@host:port 或 host:port
    let at_pos = word.find('@');
    let host_start = if let Some(pos) = at_pos { pos + 1 } else { 0 };
    let host_part = &word[host_start..];
    if let Some(colon_pos) = host_part.rfind(':') {
        let host = &host_part[..colon_pos];
        let port = &host_part[colon_pos + 1..];
        if !port.is_empty() && port.chars().all(|c| c.is_ascii_digit()) && looks_like_host(host) {
            let prefix = if let Some(pos) = at_pos {
                &word[..=pos]
            } else {
                ""
            };
            return Some(format!("{}<节点>:{}", prefix, port));
        }
    }
    None
}

/// 脱敏 SSH 端点信息（host:port 或 user@host:port）。
///
/// 返回固定占位符 `<节点>` 或 `<节点>:<port>`。
pub fn redact_ssh_endpoint(_host: &str, port: u16) -> String {
    if port == 22 {
        "<节点>".to_string()
    } else {
        format!("<节点>:{}", port)
    }
}

/// 脱敏错误消息中的敏感信息。
///
/// 替换可能包含的 IP 地址、token、密码、API Key 等。
/// 注意：这是启发式脱敏，不能保证 100% 覆盖所有敏感信息。
pub fn redact_error(e: &str) -> String {
    let mut result = e.to_string();
    // 替换常见敏感模式
    // 1. IP 地址（简单模式）
    result = redact_ip(&result);
    // 2. Bearer token / API Key
    result = redact_token(&result);
    // 3. 密码字段
    result = redact_password(&result);
    result
}

/// 脱敏 token/API Key。
fn redact_token(s: &str) -> String {
    // 匹配 "token xxx"、"api_key xxx"、"Bearer xxx" 等模式
    let patterns = ["token", "api_key", "apikey", "bearer", "authorization"];
    let mut result = s.to_string();
    for pat in patterns {
        // 简单大小写不敏感替换
        let lower = result.to_lowercase();
        let upper = pat.to_uppercase();
        let pat_lower = pat.to_lowercase();
        // 找 "pat value" 或 "pat=value" 模式
        if let Some(idx) = lower.find(&pat_lower) {
            let after = idx + pat_lower.len();
            // 跳过空格和 =
            let mut val_start = after;
            while val_start < result.len()
                && (result.as_bytes()[val_start] == b' ' || result.as_bytes()[val_start] == b'=')
            {
                val_start += 1;
            }
            if val_start < result.len() {
                // 找值的结束（空格或行尾）
                let mut val_end = val_start;
                while val_end < result.len()
                    && result.as_bytes()[val_end] != b' '
                    && result.as_bytes()[val_end] != b'\n'
                    && result.as_bytes()[val_end] != b'\t'
                {
                    val_end += 1;
                }
                if val_end > val_start {
                    let original = &result[val_start..val_end];
                    // 保留前几位，隐藏中间
                    if original.len() > 8 {
                        let masked =
                            format!("{}***{}", &original[..4], &original[original.len() - 4..]);
                        result.replace_range(val_start..val_end, &masked);
                    } else {
                        result.replace_range(val_start..val_end, "***");
                    }
                }
            }
        }
        let _ = upper; // suppress unused
    }
    result
}

/// 脱敏密码字段。
fn redact_password(s: &str) -> String {
    // 匹配 "password xxx"、"passwd xxx"、"密码 xxx" 等
    let patterns = ["password", "passwd", "密码"];
    let mut result = s.to_string();
    for pat in patterns {
        let lower = result.to_lowercase();
        if let Some(idx) = lower.find(&pat.to_lowercase()) {
            let after = idx + pat.len();
            let mut val_start = after;
            while val_start < result.len()
                && (result.as_bytes()[val_start] == b' ' || result.as_bytes()[val_start] == b'=')
            {
                val_start += 1;
            }
            if val_start < result.len() {
                let mut val_end = val_start;
                while val_end < result.len()
                    && result.as_bytes()[val_end] != b' '
                    && result.as_bytes()[val_end] != b'\n'
                    && result.as_bytes()[val_end] != b'\t'
                {
                    val_end += 1;
                }
                if val_end > val_start {
                    result.replace_range(val_start..val_end, "***");
                }
            }
        }
    }
    result
}

/// 脱敏节点显示信息（用于日志，不打印 IP）。
///
/// 返回固定占位符，实例 ID 仍保留以便区分。
pub fn redact_node(instance_id: &str) -> String {
    format!("<实例:{}>", instance_id)
}

/// 脱敏 SSH 用户@主机格式。
///
/// 将 `user@host` 替换为 `<节点>`。
pub fn redact_user_host(s: &str) -> String {
    if let Some(at_pos) = s.find('@') {
        let host_part = &s[at_pos + 1..];
        if looks_like_host(host_part) {
            // 检查是否有端口号，如果有则保留
            let port_suffix = if let Some(idx) = host_part.rfind(':') {
                let port_part = &host_part[idx + 1..];
                if port_part.chars().all(|c| c.is_ascii_digit()) && !port_part.is_empty() {
                    &host_part[idx..] // 包含冒号的端口部分
                } else {
                    ""
                }
            } else {
                ""
            };
            return format!("{}@<节点>{}", &s[..at_pos], port_suffix);
        }
    }
    s.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_is_ipv4() {
        assert!(is_ipv4("127.0.0.1"));
        assert!(is_ipv4("192.168.1.1"));
        assert!(is_ipv4("10.0.0.255"));
        assert!(!is_ipv4("256.1.1.1"));
        assert!(!is_ipv4("1.2.3"));
        assert!(!is_ipv4("example.com"));
    }

    #[test]
    fn test_looks_like_host() {
        assert!(looks_like_host("127.0.0.1"));
        assert!(looks_like_host("192.168.1.1:8080"));
        assert!(looks_like_host("example.com"));
        assert!(looks_like_host("node-01.internal:22"));
        assert!(!looks_like_host("hello world"));
        assert!(!looks_like_host(""));
        assert!(!looks_like_host("just-a-string"));
    }

    #[test]
    fn test_redact_ip_basic() {
        let s = "实例 117.50.163.222:23 已就绪";
        assert_eq!(redact_ip(s), "实例 <节点>:23 已就绪");
    }

    #[test]
    fn test_redact_ip_hostname() {
        let s = "连接 example.com:8080 失败";
        assert_eq!(redact_ip(s), "连接 <节点>:8080 失败");
    }

    #[test]
    fn test_redact_ssh_endpoint() {
        assert_eq!(redact_ssh_endpoint("1.2.3.4", 22), "<节点>");
        assert_eq!(redact_ssh_endpoint("1.2.3.4", 2222), "<节点>:2222");
    }

    #[test]
    fn test_redact_error_token() {
        let s = "auth failed: token abcdef1234567890 invalid";
        let out = redact_error(s);
        assert!(out.contains("***"), "token 应被脱敏: {}", out);
        assert!(!out.contains("abcdef1234567890"));
    }

    #[test]
    fn test_redact_error_password() {
        let s = "password=secret123 login failed";
        let out = redact_error(s);
        assert!(out.contains("***"), "password 应被脱敏: {}", out);
        assert!(!out.contains("secret123"));
    }

    #[test]
    fn test_redact_node() {
        assert_eq!(redact_node("inst-123"), "<实例:inst-123>");
    }

    #[test]
    fn test_redact_user_host() {
        assert_eq!(redact_user_host("deploy@1.2.3.4"), "deploy@<节点>");
        assert_eq!(redact_user_host("root@example.com:22"), "root@<节点>:22");
        assert_eq!(redact_user_host("no-at-sign"), "no-at-sign");
    }
}
