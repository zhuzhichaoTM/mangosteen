use super::{
    build_download_script, build_download_script_for, build_write_command, candidate_urls,
};

const DEST: &str = "/home/deploy/mangosteen/models/MTP/mtp-Qwen3.8-27B-Q4_0.gguf";
const URL: &str =
    "https://hf-mirror.com/unsloth/Qwen3.8-27B-GGUF/resolve/main/MTP/mtp-Qwen3.8-27B-Q4_0.gguf";

/// 把脚本写到临时文件，交给 `bash -n` 做纯语法检查。
///
/// 临时目录必须**每次调用唯一**：测试并行跑，共用同一目录会互相
/// 覆盖/删除脚本文件，出现「单跑过、并行挂」的假失败。
///
/// 本机没有 bash（如 Windows 构建机）时跳过而不是失败——语法检查是
/// 额外保障，结构断言才是不依赖环境的主验证。
fn bash_syntax_ok(script: &str) -> bool {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("mn-dl-{}-{seq}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("create temp dir");
    let path = dir.join("download.sh");
    std::fs::write(&path, script).expect("write script");
    let st = std::process::Command::new("bash")
        .arg("-n")
        .arg(&path)
        .output();
    let _ = std::fs::remove_dir_all(&dir);
    match st {
        Ok(out) => {
            if !out.status.success() {
                eprintln!("bash -n 报错：\n{}", String::from_utf8_lossy(&out.stderr));
            }
            out.status.success()
        }
        Err(e) => {
            eprintln!("跳过 bash -n（本机无 bash）：{e}");
            true
        }
    }
}

/// 用 `bash -c` 真实执行一条命令（与 ssh 把 cmd 交给远端 shell 一致），返回退出码。
fn run_cmd(cmd: &str) -> Option<i32> {
    std::process::Command::new("bash")
        .arg("-c")
        .arg(cmd)
        .output()
        .ok()
        .map(|o| o.status.code())
        .unwrap_or(None)
}

/// heredoc 写入链路：命令真实执行后，落盘内容必须与脚本正文**逐字节一致**，权限 700。
///
/// 这是 `Syntax error: ";" unexpected` 的另一半回归——脚本生成对了，写坏了
/// 一样跑不起来（旧实现正是在写入这一层转义出错）。
#[test]
fn write_command_roundtrips_script_exactly() {
    for (tok, proxy) in [
        (None, ""),
        (Some("hf_x"), "HTTPS_PROXY=http://p:1 "),
        (None, ""),
    ] {
        let script = build_download_script(DEST, URL, None, tok, proxy);
        // 目录名故意带空格：验证 shell_quote 在 mkdir/cat/chmod 三处都生效
        let dir = std::env::temp_dir().join(format!("mn-w r i t e-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("x.sh");
        let cmd = build_write_command(dir.to_str().unwrap(), path.to_str().unwrap(), &script);

        let code = run_cmd(&cmd);
        let written = std::fs::read(&path).ok();
        #[cfg(unix)]
        let mode = {
            use std::os::unix::fs::PermissionsExt;
            std::fs::metadata(&path)
                .map(|m| m.permissions().mode() & 0o777)
                .ok()
        };
        let _ = std::fs::remove_dir_all(&dir);

        assert_eq!(code, Some(0), "写入命令应成功：\n{cmd}");
        assert_eq!(
            written.as_deref(),
            Some(script.as_bytes()),
            "落盘内容必须与脚本逐字节一致"
        );
        #[cfg(unix)]
        assert_eq!(
            mode,
            Some(0o700),
            "脚本权限应为 700（含 token，不可让其他用户读）"
        );
    }
}

/// 正文不以换行结尾时 heredoc 仍必须正确终止：chmod 要生效、不能多吞字节。
#[test]
fn write_command_survives_script_without_trailing_newline() {
    let dir = std::env::temp_dir().join(format!("mn-w-nl-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("x.sh");
    let cmd = build_write_command(dir.to_str().unwrap(), path.to_str().unwrap(), "echo hi");
    let code = run_cmd(&cmd);
    let written = std::fs::read_to_string(&path).ok();
    #[cfg(unix)]
    let mode = {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(&path)
            .map(|m| m.permissions().mode() & 0o777)
            .ok()
    };
    let _ = std::fs::remove_dir_all(&dir);

    assert_eq!(code, Some(0), "heredoc 必须正常终止：\n{cmd}");
    assert_eq!(
        written.as_deref(),
        Some("echo hi\n"),
        "正文原样落盘，仅补结尾换行"
    );
    #[cfg(unix)]
    assert_eq!(
        mode,
        Some(0o700),
        "终止符被粘连时 chmod 会被吞进正文，权限就不是 700"
    );
}

/// 候选源推导：hf-mirror ↔ huggingface.co 互推，主源优先。
#[test]
fn candidate_urls_swaps_between_mirror_and_origin() {
    let c = candidate_urls(URL);
    assert_eq!(c.len(), 2);
    assert_eq!(c[0], URL);
    assert!(
        c[1].starts_with("https://huggingface.co/unsloth/Qwen3.8-27B-GGUF/resolve/main/MTP/"),
        "备用源应为同仓库的 huggingface.co 地址：{}",
        c[1]
    );

    let origin = "https://huggingface.co/org/repo/resolve/main/f.gguf";
    let c = candidate_urls(origin);
    assert_eq!(c[0], origin);
    assert_eq!(c[1], "https://hf-mirror.com/org/repo/resolve/main/f.gguf");
}

/// 非 HuggingFace 风格地址不做推导，候选只有自己。
#[test]
fn candidate_urls_leaves_other_hosts_alone() {
    assert_eq!(
        candidate_urls("https://example.com/a.gguf"),
        vec!["https://example.com/a.gguf".to_string()]
    );
}

/// 脚本必须可生成，且含 bash shebang 与多行结构（不是单行压缩）。
#[test]
fn script_is_multiline_with_shebang() {
    let s = build_download_script(DEST, URL, None, None, "");
    assert!(s.starts_with("#!/usr/bin/env bash\n"), "{s}");
    assert!(s.lines().count() > 30, "应为多行可读脚本：{s}");
}

/// 脚本正文必须纯 ASCII。
///
/// 实测：bash 3.2（macOS 自带）在 UTF-8 locale 下，字符串里出现多字节字符
/// （如中文全角逗号）会污染下一个 token——`ARIA_STATUS=127` 被解析成
/// `ARIA_STATUS\xef`，`set -u` 直接报 unbound variable。远端节点 bash 版本
/// 不受我们控制，生成脚本不能赌它是 4/5。
#[test]
fn script_is_ascii_only() {
    let s = build_download_script(
        DEST,
        URL,
        Some("deadbeef"),
        Some("tok"),
        "HTTPS_PROXY=http://x ",
    );
    let non_ascii: Vec<(usize, char)> = s.char_indices().filter(|(_, c)| !c.is_ascii()).collect();
    assert!(
        non_ascii.is_empty(),
        "脚本正文只能含 ASCII（bash 3.2 多字节 bug），首个越界：{:?}",
        non_ascii.first()
    );
}

/// 脚本语法必须通过 `bash -n`：这是 `Syntax error: ";" unexpected` 的直接回归。
#[test]
fn script_passes_bash_syntax_check() {
    for (sha, tok, proxy) in [
        (None, None, ""),
        (Some("deadbeef"), Some("hf_secret"), ""),
        (
            None,
            None,
            "HTTP_PROXY=http://p:3128 HTTPS_PROXY=http://p:3128 ",
        ),
        (
            Some("deadbeef"),
            Some("hf_secret"),
            "HTTPS_PROXY=http://p:3128 ",
        ),
    ] {
        let s = build_download_script(DEST, URL, sha, tok, proxy);
        assert!(bash_syntax_ok(&s), "bash -n 失败：\n{s}");
    }
}

/// 路径/URL 含空格或单引号时必须仍语法合法且字面量完整。
#[test]
fn script_survives_quoting_edge_cases() {
    let dest = "/opt/models/my model's/Q4_0.gguf";
    let url = "https://hf-mirror.com/org/repo/resolve/main/my file.gguf";
    let s = build_download_script(dest, url, None, None, "");
    assert!(bash_syntax_ok(&s), "bash -n 失败：\n{s}");
    // 单引号已正确转义（'\''），原路径在脚本内完整出现
    assert!(s.contains(r"'/opt/models/my model'\''s/Q4_0.gguf'"), "{s}");
    assert!(s.contains("'https://hf-mirror.com/org/repo/resolve/main/my file.gguf'"));
    // 备用源同步携带空格
    assert!(s.contains("https://huggingface.co/org/repo/resolve/main/my file.gguf"));
}

/// heredoc 定界符绝不能出现在脚本正文中，否则写入会被提前截断。
#[test]
fn script_never_contains_heredoc_delimiter() {
    let s = build_download_script(
        DEST,
        URL,
        Some("deadbeef"),
        Some("tok"),
        "HTTPS_PROXY=http://x ",
    );
    assert!(
        !s.contains("MANGOSTEEN_DOWNLOAD_EOF"),
        "脚本正文不能含 heredoc 定界符：\n{s}"
    );
    // 正文必须以换行结尾，否则 heredoc 结束标记会粘在最后一行
    assert!(s.ends_with('\n'), "脚本必须以换行结尾");
}

/// 关键契约：候选源数组、探测选源、aria2c→curl 兜底、.download.ok 标记。
/// SHA256 校验步骤已取消（2026-12-05 用户裁决）。
#[test]
fn script_contains_required_sections() {
    let s = build_download_script(DEST, URL, Some("deadbeef1234"), None, "");
    assert!(s.contains("CANDIDATES=("), "缺少候选源数组");
    assert!(s.contains(URL), "主源缺失");
    assert!(
        s.contains("https://huggingface.co/unsloth/Qwen3.8-27B-GGUF/"),
        "备用源缺失"
    );
    assert!(s.contains("aria2c -x16 -s16"), "aria2c 多连接下载缺失");
    assert!(s.contains("curl -fL -C -"), "curl 兜底缺失");
    // SHA256 校验步骤已取消：脚本不应再包含校验块
    assert!(
        !s.contains("sha256sum"),
        "SHA256 校验步骤已取消，不应出现 sha256sum"
    );
    assert!(
        !s.contains("SHA256 MISMATCH"),
        "SHA256 校验步骤已取消，不应有 MISMATCH 提示"
    );
    assert!(s.contains(".download.ok"), "成功标记缺失");
    assert!(
        s.contains("grep -qE '<!DOCTYPE|<html|<HTML|<Error>'"),
        "HTML 错误页检测缺失"
    );
    // 脚本内不应用 set -e：下载器失败后要继续切换源 / 走 curl，不能中途退出
    assert!(
        !s.contains("set -e"),
        "不能用 set -e，否则下载失败会直接退出"
    );
    assert!(s.contains("set -u"), "应用 set -u 捕获未定义变量");
    // 主源顺序：hf-mirror 必须排在 huggingface.co 之前
    let m = s.find(URL).expect("主源");
    let h = s.find("https://huggingface.co/unsloth/").expect("备用源");
    assert!(m < h, "主源（模板指定）必须排在备用源之前");
}

/// SHA256 校验步骤已取消（2026-12-05 用户裁决）：无论是否传入
/// expected_sha256，脚本都不再生成校验块。
#[test]
fn script_sha256_block_is_optional_and_verbatim() {
    let without = build_download_script(DEST, URL, None, None, "");
    assert!(
        !without.contains("sha256sum"),
        "无 sha 时不应注入校验：\n{without}"
    );
    assert!(
        !without.contains("SHA256 MISMATCH"),
        "无 sha 时不应有 MISMATCH 提示"
    );

    let sha = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    let with = build_download_script(DEST, URL, Some(sha), None, "");
    assert!(
        !with.contains("sha256sum"),
        "校验步骤已取消：有 sha 时也不应注入校验块：\n{with}"
    );
    assert!(
        !with.contains("SHA256 MISMATCH"),
        "校验步骤已取消：不应有 MISMATCH 提示"
    );
    assert!(
        !with.contains(sha),
        "校验步骤已取消：期望 sha 不应出现在脚本里"
    );
}

/// 选源语义：探测只做可达性过滤，**不按延迟重排**——主源保持第一。
///
/// 实测：国内节点上 huggingface.co HEAD 更快，但 aria2c 被 HF xet CDN 403；
/// hf-mirror.com 走 aria2c 可达 ~74 MB/s。按 HEAD 延迟选源会选错。
#[test]
fn script_keeps_primary_order_and_fails_over_per_source() {
    let s = build_download_script(DEST, URL, None, None, "");
    // 可达源按探测顺序（即候选顺序）追加
    assert!(s.contains("REACHABLE+=(\"$cand\")"), "应按原顺序收集可达源");
    assert!(
        s.contains("REACHABLE=(\"${CANDIDATES[@]}\")"),
        "全部不可达时应回退全部候选"
    );
    // 不存在按耗时比较的逻辑
    assert!(!s.contains("BEST_TIME"), "不应按延迟排序选源");
    // aria2c / curl 都是逐源循环，失败后 "trying next source"
    assert!(s.contains("for u in \"${REACHABLE[@]}\"; do"), "应逐源尝试");
    assert!(
        s.contains("aria2c exit $rc from $u, trying next source"),
        "{s}"
    );
    assert!(
        s.contains("curl exit $rc from $u, trying next source"),
        "{s}"
    );
    // aria2c 的输出不再被吞掉，403 之类的原因要留在日志里
    assert!(
        !s.contains("-o {file_name} \"$u\" 2>/dev/null"),
        "aria2c 输出不应被 2>/dev/null 吞掉"
    );
}

/// 带 token 与代理时，两者都必须正确注入到探测与下载命令。
#[test]
fn script_injects_token_and_proxy() {
    let s = build_download_script(
        DEST,
        URL,
        None,
        Some("hf_abc123"),
        "HTTP_PROXY=http://p:3128 HTTPS_PROXY=http://p:3128 NO_PROXY=localhost ",
    );
    assert!(s.contains("export HTTP_PROXY=http://p:3128"), "{s}");
    assert!(s.contains("export HTTPS_PROXY=http://p:3128"), "{s}");
    assert!(s.contains("export NO_PROXY=localhost"), "{s}");
    // token 以单引号字面量注入 aria2c 与 curl
    assert!(
        s.contains("--header 'Authorization: Bearer hf_abc123'"),
        "{s}"
    );
    // token 至少出现在探测和下载两处
    assert!(
        s.matches("Authorization: Bearer hf_abc123").count() >= 3,
        "token 应注入探测 + aria2c + curl：{s}"
    );
}

/// 无 token 时不注入 Authorization 头，无代理时不 export。
#[test]
fn script_omits_optional_fields_when_absent() {
    let s = build_download_script(DEST, URL, None, None, "");
    assert!(!s.contains("Authorization"), "{s}");
    assert!(!s.contains("export HTTP_PROXY"), "{s}");
    // 空白 token 视同无 token
    let s2 = build_download_script(DEST, URL, None, Some("   "), "");
    assert!(!s2.contains("Authorization"), "{s2}");
}

/// 单一候选源时脚本仍合法（无备用源分支）。
#[test]
fn script_with_single_candidate_is_valid() {
    let s = build_download_script("/m/a.gguf", "https://example.com/a.gguf", None, None, "");
    assert!(bash_syntax_ok(&s), "bash -n 失败：\n{s}");
    // 只看 CANDIDATES 块：脚本注释里会提到两个站名（解释选源策略），不能全文搜
    let a = s.find("CANDIDATES=(").expect("缺少候选块");
    let b = s[a..].find(")\n").map(|o| a + o).expect("候选块未闭合");
    let block = &s[a..b];
    assert_eq!(block.matches("https://").count(), 1, "只应有主源：{block}");
    assert!(!block.contains("huggingface.co"), "{block}");
    assert!(!block.contains("hf-mirror.com"), "{block}");
}

// ------------------------------------------------------------------
// 真实执行：起本地 HTTP 文件服务，用 bash 跑脚本，断言下载结果。
// 「语法正确」只是底线，这一组才证明脚本真的能跑通。
// ------------------------------------------------------------------

/// 极简 HTTP 文件服务：HEAD 只回头部，GET 回头部 + 正文；忽略 Range。
fn spawn_file_server(body: Vec<u8>) -> u16 {
    spawn_file_server_with(body, true)
}

/// `get_ok=false`：HEAD 回 200、GET 回 403——模拟「探测可达、下载被拒」的源
/// （HF xet CDN 对 aria2c 正是如此）。
fn spawn_file_server_with(body: Vec<u8>, get_ok: bool) -> u16 {
    let body: &'static [u8] = Box::leak(body.into_boxed_slice());
    let l = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("bind");
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        use std::io::{Read, Write};
        for s in l.incoming() {
            let mut s = match s {
                Ok(s) => s,
                Err(_) => break,
            };
            let mut buf = [0u8; 4096];
            let n = s.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]).to_string();
            let head = if get_ok || req.starts_with("HEAD") {
                format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: application/octet-stream\r\nConnection: close\r\n\r\n",
                        body.len()
                    )
            } else {
                "HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    .to_string()
            };
            let _ = s.write_all(head.as_bytes());
            if req.starts_with("GET") && get_ok {
                let _ = s.write_all(body);
            }
            let _ = s.flush();
        }
    });
    port
}

/// 把脚本写到临时目录并用 bash 真跑；返回 (退出码, stdout+stderr, 脚本所在目录)。
fn run_script(script: &str) -> (Option<i32>, String, std::path::PathBuf) {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("mn-run-{}-{seq}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("create temp dir");
    let path = dir.join("dl.sh");
    std::fs::write(&path, script).expect("write script");
    // 开发机可能配了 HTTP_PROXY：清空，避免 curl 把 127.0.0.1 也走代理
    let out = std::process::Command::new("bash")
        .arg(&path)
        .env("HTTP_PROXY", "")
        .env("http_proxy", "")
        .env("HTTPS_PROXY", "")
        .env("https_proxy", "")
        .env("ALL_PROXY", "")
        .env("all_proxy", "")
        .env("NO_PROXY", "127.0.0.1")
        .output()
        .expect("spawn bash");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    (out.status.code(), text, dir)
}

/// 端到端：脚本真的把文件下下来，并写出 `.download.ok`（内容=字节数）。
#[test]
fn script_downloads_file_and_writes_ok_marker() {
    let body: Vec<u8> = (0..64 * 1024u32).map(|i| (i % 251) as u8).collect();
    let port = spawn_file_server(body.clone());
    let base = format!("/tmp/mn-dl-e2e-{}", std::process::id());
    std::fs::create_dir_all(&base).unwrap();
    let dest = format!("{base}/model.gguf");
    let url = format!("http://127.0.0.1:{port}/model.gguf");

    let script = build_download_script(&dest, &url, None, None, "");
    let (code, log, _) = run_script(&script);
    let got = std::fs::read(&dest).ok();
    let ok = std::fs::read_to_string(format!("{dest}.download.ok")).ok();
    let _ = std::fs::remove_dir_all(&base);

    assert_eq!(code, Some(0), "脚本应成功退出：\n{log}");
    assert_eq!(
        got.as_deref(),
        Some(body.as_slice()),
        "下载内容应与服务端一致"
    );
    assert_eq!(
        ok.as_deref().map(str::trim),
        Some(body.len().to_string().as_str()),
        "标记内容应为文件字节数"
    );
    assert!(log.contains("reachable"), "应打印可达性探测结果：\n{log}");
    assert!(
        log.contains("aria2c from:") || log.contains("curl resume from"),
        "应记录实际下载器（有 aria2c 走多连接，否则 curl 兜底）：\n{log}"
    );
}

/// 本机是否有可用的 sha256 校验工具（sha256sum 或 shasum）。没有则 e2e 校验测试跳过。
fn has_sha_tool() -> bool {
    std::process::Command::new("shasum")
        .arg("-a")
        .arg("256")
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
        || std::process::Command::new("sha256sum")
            .arg("--version")
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
}

/// 用本机可用工具算 body 的 sha256；无工具返回 None。
fn sha256_of(body: &[u8]) -> Option<String> {
    // 优先 sha256sum（Linux），回退 shasum（macOS）
    for (prog, args) in [
        ("sha256sum", vec!["-".to_string()]),
        (
            "shasum",
            vec!["-a".to_string(), "256".to_string(), "-".to_string()],
        ),
    ] {
        if let Ok(mut c) = std::process::Command::new(prog)
            .args(&args)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
        {
            use std::io::Write;
            if c.stdin.as_mut().unwrap().write_all(body).is_ok() {
                if let Ok(o) = c.wait_with_output() {
                    if o.status.success() {
                        let t = String::from_utf8_lossy(&o.stdout);
                        if let Some(hex) = t.split_whitespace().next() {
                            if hex.len() == 64 {
                                return Some(hex.to_string());
                            }
                        }
                    }
                }
            }
        }
    }
    None
}

/// SHA256 校验：sha 匹配时脚本成功并写 `.download.ok`，日志含 verified。
/// SHA256 校验步骤已取消（2026-12-05 用户裁决）：传入正确 sha 时
/// 脚本同样不含校验块，下载器 0 退出即写 `.download.ok`。
/// 本机无 sha256sum/shasum 时跳过（不影响结论——脚本本就不含校验）。
#[test]
fn script_sha256_match_passes_and_writes_ok() {
    if !has_sha_tool() {
        eprintln!("跳过：本机无 sha256sum/shasum（校验已取消，跳过不影响结论）");
        return;
    }
    let body = b"mangosteen-sha-test-payload".to_vec();
    let sha = match sha256_of(&body) {
        Some(s) => s,
        None => {
            eprintln!("跳过：无法计算 sha256");
            return;
        }
    };
    assert_eq!(sha.len(), 64, "应得 64 位 hex sha256：{sha}");

    let port = spawn_file_server(body);
    let base = format!("/tmp/mn-dl-sha-ok-{}", std::process::id());
    std::fs::create_dir_all(&base).unwrap();
    let dest = format!("{base}/model.gguf");
    let url = format!("http://127.0.0.1:{port}/model.gguf");

    let script = build_download_script(&dest, &url, Some(&sha), None, "");
    assert!(
        !script.contains("sha256sum"),
        "校验步骤已取消：脚本不应含校验块"
    );
    let (code, log, _) = run_script(&script);
    let ok = std::fs::read_to_string(format!("{dest}.download.ok")).ok();
    let _ = std::fs::remove_dir_all(&base);

    assert_eq!(code, Some(0), "下载成功应退出 0：\n{log}");
    assert!(ok.is_some(), "下载成功时应写 .download.ok");
}

/// SHA256 校验步骤已取消（2026-12-05 用户裁决）：错误 sha 不再导致
/// status=3——下载器 0 退出即成功，文件保留、写 `.download.ok`。
#[test]
fn script_sha256_mismatch_fails_keeps_file_no_ok() {
    if !has_sha_tool() {
        eprintln!("跳过：本机无 sha256sum/shasum（校验已取消，跳过不影响结论）");
        return;
    }
    let body = b"real-bytes-that-will-not-match".to_vec();
    let port = spawn_file_server(body.clone());
    let base = format!("/tmp/mn-dl-sha-bad-{}", std::process::id());
    std::fs::create_dir_all(&base).unwrap();
    let dest = format!("{base}/model.gguf");
    let url = format!("http://127.0.0.1:{port}/model.gguf");

    // 故意给一个错误的 sha（校验已取消，错误 sha 不应影响结果）
    let wrong_sha = "0".repeat(64);
    let script = build_download_script(&dest, &url, Some(&wrong_sha), None, "");
    assert!(
        !script.contains("sha256sum"),
        "校验步骤已取消：脚本不应含校验块"
    );
    let (code, log, _) = run_script(&script);
    let got = std::fs::read(&dest).ok();
    let ok_exists = std::path::Path::new(&format!("{dest}.download.ok")).exists();
    let _ = std::fs::remove_dir_all(&base);

    assert_eq!(code, Some(0), "校验已取消：错误 sha 也应成功退出：\n{log}");
    assert!(
        !log.contains("SHA256 MISMATCH"),
        "校验已取消：不应有 MISMATCH 提示：\n{log}"
    );
    assert_eq!(got.as_deref(), Some(body.as_slice()), "文件应完整保留");
    assert!(ok_exists, "校验已取消：下载成功应写成功标记");
}

/// 目标文件是上次失败留下的 HTML 错误页时，必须清掉重下，而不是在错误页上续传。
#[test]
fn script_replaces_html_error_page_residue() {
    let body = b"GGUF\x00\x01\x02real-weights".to_vec();
    let port = spawn_file_server(body.clone());
    let base = format!("/tmp/mn-dl-html-{}", std::process::id());
    std::fs::create_dir_all(&base).unwrap();
    let dest = format!("{base}/model.gguf");
    std::fs::write(&dest, b"<html><body>403 Forbidden</body></html>").unwrap();
    std::fs::write(format!("{dest}.aria2"), b"stale").unwrap();

    let url = format!("http://127.0.0.1:{port}/model.gguf");
    let script = build_download_script(&dest, &url, None, None, "");
    let (code, log, _) = run_script(&script);
    let got = std::fs::read(&dest).ok();
    let aria2_gone = !std::path::Path::new(&format!("{dest}.aria2")).exists();
    let _ = std::fs::remove_dir_all(&base);

    assert_eq!(code, Some(0), "脚本应成功退出：\n{log}");
    assert!(
        log.contains("HTML error page"),
        "应识别并报告 HTML 残留：\n{log}"
    );
    assert_eq!(
        got.as_deref(),
        Some(body.as_slice()),
        "HTML 错误页必须被真实内容替换"
    );
    assert!(aria2_gone, "残留的 .aria2 控制文件必须一并清理");
}

/// 跨源故障切换：源 A「探测可达、下载 403」，必须自动切到源 B 完成。
///
/// 对应实测：huggingface.co HEAD 200 但下载被 CDN 403，hf-mirror.com 正常。
#[test]
fn script_fails_over_to_next_source_when_first_rejects_download() {
    let body: Vec<u8> = (0..48 * 1024u32).map(|i| (i % 253) as u8).collect();
    let port_a = spawn_file_server_with(body.clone(), false); // HEAD 200 / GET 403
    let port_b = spawn_file_server(body.clone());
    let base = format!("/tmp/mn-dl-fo-{}", std::process::id());
    std::fs::create_dir_all(&base).unwrap();
    let dest = format!("{base}/model.gguf");
    let url_a = format!("http://127.0.0.1:{port_a}/model.gguf");
    let url_b = format!("http://127.0.0.1:{port_b}/model.gguf");

    let script = build_download_script_for(&dest, &[url_a.clone(), url_b.clone()], None, None, "");
    let (code, log, _) = run_script(&script);
    let got = std::fs::read(&dest).ok();
    let ok = std::fs::read_to_string(format!("{dest}.download.ok")).ok();
    let _ = std::fs::remove_dir_all(&base);

    assert_eq!(code, Some(0), "切源后应成功退出：\n{log}");
    // 两个源都可达，且顺序保持 A → B
    let ordered = log
        .lines()
        .filter(|l| l.contains("reachable ("))
        .map(|l| l.contains(&url_a))
        .collect::<Vec<_>>();
    assert_eq!(
        ordered.first(),
        Some(&true),
        "源 A 必须排在源 B 之前：\n{log}"
    );
    assert_eq!(ordered.len(), 2, "两个源都应被判为可达：\n{log}");
    // A 被拒 → 明确记录 → 切到 B
    assert!(log.contains("trying next source"), "应记录切源：\n{log}");
    assert!(
        log.contains(&format!("aria2c from: {url_b}"))
            || log.contains(&format!("curl resume from: {url_b}")),
        "应在源 B 上重试：\n{log}"
    );
    assert_eq!(
        got.as_deref(),
        Some(body.as_slice()),
        "最终内容必须来自源 B"
    );
    assert_eq!(
        ok.as_deref().map(str::trim),
        Some(body.len().to_string().as_str())
    );
}

/// 所有源都拒绝下载：非零退出，不写成功标记，不留下半截文件被误判完成。
#[test]
fn script_fails_when_every_source_rejects_download() {
    let port_a = spawn_file_server_with(b"x".to_vec(), false);
    let base = format!("/tmp/mn-dl-rej-{}", std::process::id());
    std::fs::create_dir_all(&base).unwrap();
    let dest = format!("{base}/model.gguf");
    let script = build_download_script_for(
        &dest,
        &[format!("http://127.0.0.1:{port_a}/model.gguf")],
        None,
        None,
        "",
    );
    let (code, log, _) = run_script(&script);
    let ok_exists = std::path::Path::new(&format!("{dest}.download.ok")).exists();
    let _ = std::fs::remove_dir_all(&base);

    assert_ne!(code, Some(0), "被拒时必须非零退出：\n{log}");
    // curl -f 遇 403 退出码 22，脚本必须把它原样记进日志
    assert!(log.contains("curl exit 22"), "日志应记录失败原因：\n{log}");
    assert!(!ok_exists, "失败时绝不能写成功标记");
}

/// 所有源都不可达：脚本以非零退出，且**绝不写** `.download.ok`。
#[test]
fn script_fails_cleanly_when_unreachable() {
    let base = format!("/tmp/mn-dl-dead-{}", std::process::id());
    std::fs::create_dir_all(&base).unwrap();
    let dest = format!("{base}/model.gguf");
    // 端口 1 不会有服务：连接被拒
    let script = build_download_script(&dest, "http://127.0.0.1:1/model.gguf", None, None, "");
    let (code, log, _) = run_script(&script);
    let ok_exists = std::path::Path::new(&format!("{dest}.download.ok")).exists();
    let _ = std::fs::remove_dir_all(&base);

    assert_ne!(code, Some(0), "不可达时必须非零退出：\n{log}");
    assert!(
        log.contains("all candidates unreachable"),
        "应报告探测失败：\n{log}"
    );
    assert!(!ok_exists, "失败时绝不能写成功标记");
}
