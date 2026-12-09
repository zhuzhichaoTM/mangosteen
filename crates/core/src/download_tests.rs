use super::*;
use crate::source::ModelSource;

#[test]
fn human_bytes_scales() {
    assert_eq!(human_bytes(0), "0 B");
    assert_eq!(human_bytes(1023), "1023 B");
    assert_eq!(human_bytes(1024), "1.0 KiB");
    assert_eq!(human_bytes(468 * 1024 * 1024), "468.0 MiB");
}

/// `Content-Range: bytes 0-4095/12345678` 里 `/` 后面是总长度。
#[test]
fn parse_content_range_total_reads_full_size() {
    let head = "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-4194303/491400032\r\n";
    assert_eq!(parse_content_range_total(head), Some(491_400_032));
}

/// 多组响应头（重定向/代理 CONNECT）时，必须取**最后**一组：
/// 前面那组属于跳转，尺寸不对。
#[test]
fn parse_content_range_total_prefers_last_block() {
    let head = "HTTP/1.1 200 Connection Established\r\n\r\n\
                    HTTP/1.1 302 Found\r\nContent-Range: bytes 0-1/999999999\r\n\r\n\
                    HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-4194303/491400032\r\n";
    assert_eq!(parse_content_range_total(head), Some(491_400_032));
}

#[test]
fn parse_content_range_total_handles_unknown_star() {
    // 服务端不知道总长时会写 `*`
    let head = "Content-Range: bytes 0-999/*\r\n";
    assert_eq!(parse_content_range_total(head), None);
}

/// 源忽略 Range 返回 200 时，退回用 `Content-Length` 当总大小。
#[test]
fn parse_content_length_reads_last_occurrence() {
    let head = "HTTP/1.1 302 Found\r\nContent-Length: 12\r\n\r\n\
                    HTTP/1.1 200 OK\r\nContent-Length: 491400032\r\n\r\n";
    assert_eq!(parse_content_length(head), Some(491_400_032));
}

/// 头部预取失败**不能**panic，必须返回 Err 让调用方降级。
#[test]
fn probe_fails_cleanly_on_unreachable_host() {
    let src = ModelSource::hf_mirror();
    let model = ModelRef {
        source: "hf-mirror".into(),
        repo: "nonexistent/repo-does-not-exist".into(),
        file: "nope.gguf".into(),
        revision: None,
    };
    let mut opts = DownloadOptions::new(std::env::temp_dir().join("mn-probe-nope"), 1 << 30);
    // 用不存在的 curl 立即失败，避免测试依赖网络
    opts.curl_bin = "/nonexistent/curl-binary".to_string();
    let r = probe_remote_metadata(&src, &model, &opts, 4096);
    assert!(r.is_err(), "curl 不存在必须返回 Err 而不是 panic");
}

#[test]
fn human_speed_scales() {
    assert_eq!(human_speed(512.0), "512.0 B/s");
    assert_eq!(human_speed(2048.0), "2.0 KiB/s");
}

#[test]
fn parse_modelscope_file_list() {
    // 真实响应结构的精简版
    let body = r#"{
            "Code": 200,
            "Data": {
                "Files": [
                    {"Name": "qwen2.5-0.5b-instruct-q4_k_m.gguf", "Size": 491400000,
                     "Sha256": "74a4da8c9fdbcd15bd1f6d01d621410d31c6fc00986f5eb687824e7b93d7a9db"},
                    {"Name": "README.md", "Size": 1234},
                    {"Name": "config.json", "Size": 700}
                ]
            }
        }"#;
    let files = parse_file_list(&ModelSource::modelscope(), body).unwrap();

    // 语义已变更：不再按扩展名过滤。
    //
    // 原先是「只保留 .gguf」，但这挡住了用 vLLM / SGLang / TensorRT
    // 的用户（他们要 safetensors / 编译产物）。现在**任何格式都列出**，
    // 由 `format` 字段标识类型，用户按自己用的引擎判断。
    assert_eq!(files.len(), 3, "任何格式都应列出：{files:?}");

    let by = |n: &str| files.iter().find(|f| f.name == n).unwrap();
    let gguf = by("qwen2.5-0.5b-instruct-q4_k_m.gguf");
    assert_eq!(gguf.size, 491400000);
    assert!(gguf.sha256.is_some());
    assert_eq!(gguf.format, "gguf", "格式必须被标识出来");

    // 非模型文件也列出，但格式清楚标着
    assert_eq!(by("README.md").format, "其他");
    assert_eq!(by("config.json").format, "config");
}

#[test]
fn parse_hf_file_list() {
    let body = r#"{
            "id": "Qwen/Qwen2.5-0.5B-Instruct-GGUF",
            "siblings": [
                {"rfilename": "a-q4_k_m.gguf", "size": 100},
                {"rfilename": "b-f16.gguf", "size": 200}
            ]
        }"#;
    let files = parse_file_list(&ModelSource::huggingface(), body).unwrap();
    assert_eq!(files.len(), 2);
    assert_eq!(files[0].name, "a-q4_k_m.gguf");
    assert_eq!(files[1].size, 200);
}

#[test]
fn parse_rejects_non_json() {
    let e = parse_file_list(&ModelSource::modelscope(), "<html>404</html>").unwrap_err();
    assert!(e.to_string().contains("JSON"), "got {e}");
}

#[test]
fn parse_ignores_short_sha() {
    let body = r#"[{"Name":"x.gguf","Size":1,"Sha256":"abc"}]"#;
    let files = parse_file_list(&ModelSource::modelscope(), body).unwrap();
    assert_eq!(files[0].sha256, None, "长度不是 64 的 sha 必须忽略");
}

#[test]
fn sidecar_roundtrip() {
    let dir = std::env::temp_dir().join(format!(
        "mn-dl-test-{}-{}",
        std::process::id(),
        mangosteen_platform::time::now_unix_millis()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let model = dir.join("m.gguf");
    std::fs::write(&model, b"x").unwrap();

    let sha = "a".repeat(64);
    write_sha_sidecar(&model, &sha).unwrap();
    assert_eq!(read_sha_sidecar(&model), Some(sha));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn fastest_of_skips_failures_and_picks_lowest_latency() {
    let measured = vec![
        ("hf-mirror".to_string(), "mirror".to_string(), Some(120.0)),
        ("hf".to_string(), "official".to_string(), None),
        ("hf".to_string(), "official-2".to_string(), Some(80.0)),
    ];
    assert_eq!(
        fastest_of(&measured),
        Some(("hf".to_string(), "official-2".to_string()))
    );
}

#[test]
fn fastest_of_returns_none_when_all_candidates_fail() {
    let measured = vec![("hf-mirror".to_string(), "mirror".to_string(), None)];
    assert_eq!(fastest_of(&measured), None);
}

#[test]
fn rank_candidates_prefers_fastest_and_keeps_failures_last() {
    // 失败候选不能被丢弃：HEAD 被拒不代表 GET 不可用，
    // 因此它们只排在最后，仍会作为回退尝试。
    let measured = vec![
        ("hf".to_string(), "slow".to_string(), Some(300.0)),
        ("hf-mirror".to_string(), "dead".to_string(), None),
        ("hf".to_string(), "fast".to_string(), Some(50.0)),
    ];
    let ranked = rank_candidates(&measured);
    assert_eq!(ranked[0].1, "fast");
    assert_eq!(ranked[1].1, "slow");
    assert_eq!(ranked[2].1, "dead");
}

#[test]
fn huggingface_candidates_cover_mirror_and_official() {
    let m = ModelRef::new("hf-mirror", "Qwen/repo", "m.gguf");
    let c = huggingface_candidates(&m);
    assert_eq!(c.len(), 2);
    assert!(c
        .iter()
        .any(|(n, u)| n == "hf-mirror" && u.contains("hf-mirror.com")));
    assert!(c
        .iter()
        .any(|(n, u)| n == "hf" && u.contains("huggingface.co")));
}

#[test]
fn partial_file_not_treated_as_final() {
    // .part 后缀不能被 `.gguf` 匹配，否则登记逻辑会把残缺文件当模型
    let name = "m.gguf";
    let part = format!("{name}.{PART_SUFFIX}");
    assert!(!part.ends_with(".gguf"), "临时文件不得以 .gguf 结尾");
}
