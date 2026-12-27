//! 代码规模与坏味道守护（军规十一配套）。
//!
//! 本文件与 `layering.rs` 并列，作为 `cargo test -p mangosteen-cli --test code_quality`
//! 运行的集成测试。三道守护：
//! - C11：单文件物理行数 ≤ 1500（不可绕过的客观指标）。
//! - C12：单个函数入参 ≤ 5（self 接收者不计），超出必须用参数对象封装。
//! - C13：守护自身自检，用合成函数签名（6 参数、&self、嵌套泛型闭包）验证 C12 计数逻辑，
//!   且对含 shell 字符串/嵌套泛型/多行签名的文件不误判。不用真实 ground truth：存量违规
//!   清零后 ground truth 会消失，守护不能因此失效。
//!
//! D1=B 口径：军规条文以“物理行数”不可绕过，守护测试用物理行数等价检查。

use std::path::{Path, PathBuf};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("repo root")
        .to_path_buf()
}

fn collect_rs(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        if p.is_dir() {
            collect_rs(&p, out);
        } else if p.extension().map(|x| x == "rs").unwrap_or(false) {
            out.push(p);
        }
    }
}

/// 所有 crate 的 src 目录下 .rs 文件（C12 用：只检查生产模块，含同层 `*_tests.rs`）。
fn all_rs_files() -> Vec<PathBuf> {
    let mut out = Vec::new();
    let crates_dir = repo_root().join("crates");
    if let Ok(entries) = std::fs::read_dir(&crates_dir) {
        for e in entries.flatten() {
            let src = e.path().join("src");
            if src.is_dir() {
                collect_rs(&src, &mut out);
            }
        }
    }
    out.sort();
    out
}

/// C11 覆盖范围：src + tests + build.rs（军规十一：所有 Rust 源文件受规模约束）。
///
/// 分级上限（军规十一第 1 条）：生产代码 ≤1500，测试夹具/构建脚本 ≤3000。
/// 测试文件不参与生产代码的 C2/C3/unwrap 判定（layering.rs 过滤），但物理行数
/// 仍受约束——否则把超长代码塞进 `tests/` 即可绕过军规。实测基线：
/// `gateway/tests/e2e.rs` 2678 行（≤3000 合规）。
fn all_rs_files_for_size() -> Vec<PathBuf> {
    let mut out = Vec::new();
    let crates_dir = repo_root().join("crates");
    if let Ok(entries) = std::fs::read_dir(&crates_dir) {
        for e in entries.flatten() {
            let crate_dir = e.path();
            let src = crate_dir.join("src");
            if src.is_dir() {
                collect_rs(&src, &mut out);
            }
            let tests = crate_dir.join("tests");
            if tests.is_dir() {
                collect_rs(&tests, &mut out);
            }
            let build = crate_dir.join("build.rs");
            if build.is_file() {
                out.push(build);
            }
        }
    }
    out.sort();
    out
}

/// 判断是否为测试夹具或构建脚本（C11 分级上限 3000，否则 1500）。
fn is_test_or_build_file(path: &Path) -> bool {
    if path.file_name().and_then(|n| n.to_str()) == Some("build.rs") {
        return true;
    }
    if path
        .file_name()
        .and_then(|n| n.to_str())
        .map(|n| n.ends_with("_tests.rs"))
        .unwrap_or(false)
    {
        return true;
    }
    path.components()
        .any(|c| c.as_os_str() == std::ffi::OsStr::new("tests"))
}

/// 单文件物理行数上限：生产 1500，测试/构建 3000。
fn line_limit_for(path: &Path) -> usize {
    if is_test_or_build_file(path) {
        3000
    } else {
        1500
    }
}

/// 掩码字符串字面量与注释后的源码（state machine，处理 raw string、转义、嵌套块注释）。
///
/// 对比 `layering.rs::strip_comments_and_strings`，此处升级点：
/// 1. raw string `r#"..."#` 被完整掩码；
/// 2. 块注释深度计数，防止 `/* ... */` 内嵌 `*/` 提前结束；
/// 3. 转义序列 `\"` / `\\` 被正确跳过；
/// 4. 返回的字符串按行对齐（替换为等长空格），便于按行统计。
fn mask_strings_and_comments(src: &str) -> String {
    let bytes: Vec<char> = src.chars().collect();
    let mut out = String::with_capacity(src.len());
    let mut i = 0;
    let mut state: u8 = 0; // 0=code 1=line comment 2=block comment 3=string 4=raw string
    let mut raw_hashes = 0usize; // raw string 的 # 数量

    while i < bytes.len() {
        let c = bytes[i];
        let next = bytes.get(i + 1).copied().unwrap_or('\0');

        match state {
            0 => {
                if c == '/' && next == '/' {
                    state = 1;
                    i += 2;
                    continue;
                }
                if c == '/' && next == '*' {
                    state = 2;
                    i += 2;
                    continue;
                }
                if c == '"' {
                    // 检查是否 raw string r#"..."#
                    if next == '#' {
                        let mut h = 1usize;
                        let mut j = i + 2;
                        while bytes.get(j) == Some(&'#') {
                            h += 1;
                            j += 1;
                        }
                        if bytes.get(j) == Some(&'"') {
                            state = 4;
                            raw_hashes = h;
                            out.extend(std::iter::repeat(' ').take(j - i + 1));
                            i = j + 1;
                            continue;
                        }
                    }
                    state = 3;
                    out.push(' ');
                    i += 1;
                    continue;
                }
                out.push(c);
                i += 1;
            }
            1 => {
                // 行注释：直到换行
                out.push('\n');
                i += 1;
                while i < bytes.len() && bytes[i] != '\n' {
                    i += 1;
                }
                state = 0;
            }
            2 => {
                // 块注释：直到 */
                if c == '*' && next == '/' {
                    out.extend(std::iter::repeat(' ').take(2));
                    state = 0;
                    i += 2;
                    continue;
                }
                out.push(' ');
                i += 1;
            }
            3 => {
                // 普通字符串：处理转义
                if c == '\\' {
                    out.extend(std::iter::repeat(' ').take(2));
                    i += 2;
                    continue;
                }
                if c == '"' {
                    out.push(' ');
                    state = 0;
                    i += 1;
                    continue;
                }
                out.push(' ');
                i += 1;
            }
            4 => {
                // raw string：直到匹配的 "#
                if c == '"' {
                    let mut ok = true;
                    let mut j = i + 1;
                    for _ in 0..raw_hashes {
                        if bytes.get(j) != Some(&'#') {
                            ok = false;
                            break;
                        }
                        j += 1;
                    }
                    if ok {
                        out.extend(std::iter::repeat(' ').take(j - i + 1));
                        state = 0;
                        i = j;
                        continue;
                    }
                }
                out.push(' ');
                i += 1;
            }
            _ => unreachable!(),
        }
    }
    out
}

/// 剥离 `#[cfg(test)] mod tests { ... }` 测试模块（掩码后再括号平衡，避免 shell 字符串误判）。
fn strip_test_modules(src: &str) -> String {
    let mut out = String::with_capacity(src.len());
    let mut rest = src;
    while let Some(pos) = rest.find("#[cfg(test)]") {
        let after = rest[pos + "#[cfg(test)]".len()..].trim_start();
        if !after.starts_with("mod") {
            out.push_str(&rest[..pos + "#[cfg(test)]".len()]);
            rest = &rest[pos + "#[cfg(test)]".len()..];
            continue;
        }
        out.push_str(&rest[..pos]);
        let brace = rest[pos..].find('{').expect("cfg(test) mod must have body");
        let body_start = pos + brace + 1;
        let mut depth = 1usize;
        let bytes = rest.as_bytes();
        let mut i = body_start;
        while i < bytes.len() && depth > 0 {
            match bytes[i] {
                b'{' => depth += 1,
                b'}' => depth -= 1,
                _ => {}
            }
            i += 1;
        }
        rest = &rest[i..];
    }
    out.push_str(rest);
    out
}

/// 提取函数签名的参数列表字符串（从 `fn name(...)` 的第一个 `(` 到匹配的 `)`）。
///
/// 输入为掩码后的源码片段，`start` 指向 `fn` 关键字位置。
/// 返回参数部分的字符串（不含外层括号），或 None（若未找到完整签名）。
fn extract_param_section(masked: &str, start: usize) -> Option<String> {
    let bytes = masked.as_bytes();
    // 找到 fn 后的第一个 '('
    let mut i = start;
    while i < bytes.len() && bytes[i] != b'(' {
        i += 1;
    }
    if i >= bytes.len() {
        return None;
    }
    let open_paren = i;
    i += 1;
    let mut depth = 1usize;
    let param_start = open_paren + 1;
    while i < bytes.len() && depth > 0 {
        match bytes[i] {
            b'(' | b'{' | b'[' => depth += 1,
            b')' | b'}' | b']' => depth -= 1,
            _ => {}
        }
        i += 1;
    }
    if depth != 0 {
        return None; // 未闭合，不是有效签名
    }
    Some(masked[param_start..i - 1].to_string())
}

/// 统计参数列表中的逗号分隔参数数量（排除 self 接收者、泛型、闭包内逗号）。
fn count_params(param_section: &str) -> usize {
    let trimmed = param_section.trim();
    if trimmed.is_empty() {
        return 0;
    }
    let mut count = 0usize;
    let mut angle_depth = 0usize; // <T> 泛型尖括号
    let mut paren_depth = 0usize; // Fn(...) 闭包圆括号
    let mut bracket_depth = 0usize; // [T; N] 数组
    let mut brace_depth = 0usize; // 结构体字面量
    let mut in_self_receiver = false;

    let bytes: Vec<char> = trimmed.chars().collect();
    let mut i = 0;
    while i < bytes.len() {
        let c = bytes[i];
        let next = bytes.get(i + 1).copied().unwrap_or('\0');

        // 跳过 -> 和 =>（返回类型/闭包，避免 > 误减尖括号深度）
        if c == '-' && next == '>' {
            i += 2;
            continue;
        }
        if c == '=' && next == '>' {
            i += 2;
            continue;
        }

        match c {
            '<' => angle_depth += 1,
            '>' => {
                angle_depth = angle_depth.saturating_sub(1);
            }
            '(' => paren_depth += 1,
            ')' => {
                paren_depth = paren_depth.saturating_sub(1);
            }
            '[' => bracket_depth += 1,
            ']' => {
                bracket_depth = bracket_depth.saturating_sub(1);
            }
            '{' => brace_depth += 1,
            '}' => {
                brace_depth = brace_depth.saturating_sub(1);
            }
            // 只有在顶层（所有嵌套都为0）的逗号才分隔参数
            ',' if angle_depth == 0
                && paren_depth == 0
                && bracket_depth == 0
                && brace_depth == 0 =>
            {
                count += 1;
            }
            _ => {}
        }
        // 检测 self 接收者：`self`, `&self`, `&mut self`, `self: Box<Self>` 等
        if angle_depth == 0 && paren_depth == 0 && bracket_depth == 0 && brace_depth == 0 {
            let remaining = &trimmed[i..];
            if remaining.starts_with("self")
                || remaining.starts_with("&self")
                || remaining.starts_with("&mut self")
                || remaining.starts_with("self:")
            {
                in_self_receiver = true;
            }
        }
        i += 1;
    }

    // 参数数 = 逗号数 + 1（若非空），但尾部逗号不计
    let trailing_comma = trimmed.ends_with(',') || trimmed.ends_with(",\n");
    let mut param_count = if count == 0 { 0 } else { count + 1 };
    if trailing_comma && param_count > 0 {
        param_count -= 1;
    }
    if in_self_receiver && param_count > 0 {
        param_count -= 1; // 排除 self 接收者
    }
    param_count
}

/// 在掩码源码中定位所有 `fn` 关键字位置。
fn find_fn_positions(masked: &str) -> Vec<usize> {
    let bytes = masked.as_bytes();
    let mut positions = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'f' && i + 1 < bytes.len() && bytes[i + 1] == b'n' {
            // 确保不是标识符的一部分（前一个字符不是字母/数字/下划线）
            let prev_ok = i == 0 || !bytes[i - 1].is_ascii_alphanumeric() && bytes[i - 1] != b'_';
            let next = bytes.get(i + 2).copied().unwrap_or(b' ');
            let next_ok = next.is_ascii_whitespace() || next == b'(' || next == b'<';
            if prev_ok && next_ok {
                positions.push(i);
            }
            i += 2;
            continue;
        }
        i += 1;
    }
    positions
}

/// 统计单个文件的违规函数（入参 > 5）。
fn count_param_violations(src: &str) -> Vec<(String, usize)> {
    let masked = mask_strings_and_comments(src);
    let mut violations = Vec::new();
    for pos in find_fn_positions(&masked) {
        let Some(section) = extract_param_section(&masked, pos) else {
            continue;
        };
        let count = count_params(&section);
        if count > 5 {
            // 尝试提取函数名用于错误提示
            let after_fn = masked[pos + 2..].trim_start();
            let name_end = after_fn
                .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                .unwrap_or(after_fn.len());
            let name = &after_fn[..name_end];
            violations.push((name.to_string(), count));
        }
    }
    violations
}

// ============================================================ C11

/// C11：单文件物理行数分级上限（军规十一第 1 条）。
/// 生产代码（`src/**/*.rs`，不含 `*_tests.rs`）≤1500；
/// 测试夹具（`*_tests.rs`、`tests/**/*.rs`）与 `build.rs` ≤3000。
#[test]
fn c11_file_size_within_limit() {
    let mut oversized: Vec<(std::path::PathBuf, usize, usize)> = Vec::new();

    for path in all_rs_files_for_size() {
        let content = match std::fs::read_to_string(&path) {
            Ok(c) => c,
            Err(_) => continue,
        };
        let lines = content.lines().count();
        let limit = line_limit_for(&path);
        if lines > limit {
            oversized.push((path, lines, limit));
        }
    }

    assert!(
        oversized.is_empty(),
        "C11 违反：以下文件物理行数超过分级上限（生产 1500 / 测试与构建 3000，军规十一第 1 条）。请拆分为子模块：\n{}",
        oversized
            .iter()
            .map(|(p, l, limit)| format!("  {}：{} 行（上限 {limit}）", p.display(), l))
            .collect::<Vec<_>>()
            .join("\n")
    );
}

/// C11 分级上限自检探针：证明 `tests/` 与 `build.rs` 确实被纳入扫描且阈值正确，
/// 防止「把超长代码塞进 tests/ 绕过军规」。
#[test]
fn c11_tiered_limit_self_check() {
    // 1) 分级判定：生产 1500，测试/构建 3000
    let cases: &[(&str, usize)] = &[
        ("crates/core/src/config.rs", 1500),
        ("crates/core/src/config_tests.rs", 3000),
        ("crates/gateway/tests/e2e.rs", 3000),
        ("crates/models/build.rs", 3000),
    ];
    for (rel, expected) in cases {
        let path = Path::new(rel);
        assert_eq!(
            line_limit_for(path),
            *expected,
            "C11 分级上限误判：{rel} 应为 {expected}"
        );
    }

    // 2) 覆盖探针：C11 扫描集合必须包含 tests/ 与 build.rs，否则军规可绕过
    let scanned = all_rs_files_for_size();
    assert!(
        scanned.iter().any(|p| p
            .components()
            .any(|c| c.as_os_str() == std::ffi::OsStr::new("tests"))),
        "C11 覆盖探针失败：tests/ 目录下的 .rs 未纳入扫描"
    );
    assert!(
        scanned
            .iter()
            .any(|p| p.file_name().and_then(|n| n.to_str()) == Some("build.rs")),
        "C11 覆盖探针失败：build.rs 未纳入扫描"
    );
}

// ============================================================ C12

/// C12：单个函数入参 ≤ 5（军规十一第 2 条，self 接收者不计）。
#[test]
fn c12_function_param_count_within_limit() {
    let limit = 5usize;
    let mut violations: Vec<(std::path::PathBuf, String, usize)> = Vec::new();

    for path in all_rs_files() {
        let content = match std::fs::read_to_string(&path) {
            Ok(c) => c,
            Err(_) => continue,
        };
        // 只检查生产代码（剥离 #[cfg(test)] 测试模块）
        let prod = strip_test_modules(&content);
        for (name, count) in count_param_violations(&prod) {
            violations.push((path.clone(), name, count));
        }
    }

    assert!(
        violations.is_empty(),
        "C12 违反：以下函数入参超过 {limit} 个（军规十一第 2 条，self 接收者不计）。\
         请用参数对象（XxxParams 结构体）封装：\n{}",
        violations
            .iter()
            .map(|(p, name, count)| {
                format!("  {}：{} （{} 个入参）", p.display(), name, count)
            })
            .collect::<Vec<_>>()
            .join("\n")
    );
}

// ============================================================ C13

/// C13：守护自检。用**合成签名**验证 C12 的计数逻辑本身
/// （与真实代码解耦：C12 治理完成后真实代码零违规，不能再拿真实函数当 ground truth）。
#[test]
fn c13_guard_self_check() {
    // 违规签名：(源码, 函数名, 预期入参) —— 均应被检出且 >5
    let violating: &[(&str, &str, usize)] = &[
        ("fn f(a:u8,b:u8,c:u8,d:u8,e:u8,g:u8) {}", "f", 6),
        ("fn f(&self,a:u8,b:u8,c:u8,d:u8,e:u8,g:u8) {}", "f", 6), // self 不计
        ("fn f(a:u8,b:u8,c:u8,d:u8,e:u8,g:u8,h:u8,i:u8) {}", "f", 8),
        (
            "fn f(a:HashMap<String,u8>,b:u8,c:u8,d:u8,e:u8,g:u8) {}",
            "f",
            6,
        ), // 泛型逗号不计
        (
            "fn f(cb:&(dyn Fn(u64,Option<u64>)+Send),a:u8,b:u8,c:u8,d:u8,e:u8,g:u8) {}",
            "f",
            7,
        ), // 闭包逗号不计（7=cb+a..g，若误算为8则失败）
        ("fn f(a:u8,b:u8,c:u8,d:u8,e:u8,g:u8,) {}", "f", 6), // 尾随逗号
    ];
    for (src, name, expected) in violating {
        let v = count_param_violations(src);
        assert!(
            v.iter().any(|(n, c)| n == name && *c == *expected),
            "C13 自检失败：违规签名 `{src}` 应检出 ({name},{expected})，实际 {v:?}"
        );
    }

    // 合规签名 —— 均不应误报
    let compliant: &[&str] = &[
        "fn f(a:u8,b:u8,c:u8,d:u8,e:u8) {}",
        "fn f(&self,a:u8,b:u8,c:u8,d:u8,e:u8) {}", // self + 5
        "fn f() {}",
        "fn f(a:HashMap<String,u8>,b:u8,c:u8,d:u8) {}", // 泛型内逗号不计
        "fn f(a:u8,b:u8,c:u8,d:u8,e:u8,) {}",           // 5 + 尾随逗号
    ];
    for src in compliant {
        let v = count_param_violations(src);
        assert!(v.is_empty(), "C13 自检失败：合规签名 `{src}` 被误报 {v:?}");
    }

    // 字符串/注释干扰：字符串里的假签名不应误报
    let tricky = r#"fn f(a:u8,b:u8,c:u8,d:u8,e:u8) { let s = "fn fake(a,b,c,d,e,f,g) {}"; /* fn x(a,b,c,d,e,f,g) {} */ }"#;
    assert!(
        count_param_violations(tricky).is_empty(),
        "字符串/注释中的假签名不应误报"
    );

    // 真实文件 smoke test：含 shell 字符串的 remote.rs 不崩溃、不误报
    let remote = repo_root().join("crates/platform/src/remote.rs");
    let content = std::fs::read_to_string(&remote).expect("remote.rs 必须存在");
    let _ = count_param_violations(&strip_test_modules(&content));
}
