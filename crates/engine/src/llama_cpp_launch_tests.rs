use super::*;
use mangosteen_core::estimate::{AssessRequest, KvCacheType};
use mangosteen_core::hardware::{Accelerator, AcceleratorVendor, HardwareProfile, HostProfile};
use mangosteen_core::model::{ModelSpec, Quantization};

fn tmpdir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("mn-engine-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn spec() -> ModelSpec {
    ModelSpec {
        name: "qwen2.5-7b-instruct".into(),
        alias: None,
        params_b: 7.615,
        quant: Quantization::Q4KM,
        n_layers: 28,
        n_heads: 28,
        n_kv_heads: 4,
        embedding_dim: 3584,
        vocab_size: 152_064,
        native_context: 32_768,
        file_size_bytes: 4_683_073_024,
    }
}

fn hw() -> HardwareProfile {
    HardwareProfile {
        os: "linux".into(),
        arch: "x86_64".into(),
        host: HostProfile {
            total_memory_bytes: 64 << 30,
            available_memory_bytes: 48 << 30,
            physical_cores: 12,
            logical_cores: 24,
            cpu_model: "t".into(),
        },
        accelerators: vec![Accelerator {
            name: "RTX 4090".into(),
            vendor: AcceleratorVendor::Nvidia,
            vram_bytes: 24 << 30,
            unified_memory_bytes: 0,
            compute_capability: Some("sm_89".into()),
            fp16_tflops: Some(165.0),
            memory_bandwidth_gbps: Some(1008.0),
        }],
    }
}

fn plan_with_port(port: u16, model: &str) -> LocalPlan {
    let a = mangosteen_core::estimate::assess(
        &spec(),
        &hw(),
        &AssessRequest::default()
            .with_context(4096)
            .with_kv_cache(KvCacheType::F16),
    );
    LocalPlan::from_assessment(&spec(), model, &a, port)
}

#[test]
fn missing_explicit_path_is_actionable() {
    let e = LlamaCppEngine::new(
        Some(PathBuf::from("/nonexistent/llama-server")),
        vec![],
        None,
    );
    let err = e.locate().unwrap_err();
    assert!(matches!(err, MnError::EngineLaunch { .. }));
    assert!(err.to_string().contains("local.engine_path"));
    assert!(err.is_retryable(), "引擎缺失应触发云端降级");
}

#[test]
fn not_installed_gives_install_hint() {
    // 用一个必定不存在的名字
    let e = LlamaCppEngine::new(None, vec![], None);
    // 无法控制 PATH，这里只验证错误类型与文案结构（若本机已装则跳过）
    if let Err(err) = e.locate() {
        assert!(matches!(err, MnError::EngineLaunch { .. }));
        let msg = err.to_string();
        assert!(msg.contains("llama-server"));
        assert!(msg.contains("llama.cpp"), "应给出安装指引：{msg}");
    }
}

#[test]
fn explicit_path_wins_over_path_search() {
    let d = tmpdir("explicit");
    let fake = d.join("llama-server");
    std::fs::write(&fake, "#!/bin/sh\nexit 0\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let e = LlamaCppEngine::new(Some(fake.clone()), vec![], None);
        assert_eq!(e.locate().unwrap(), fake);
    }
    std::fs::remove_dir_all(&d).ok();
}

#[cfg(unix)]
#[test]
fn non_executable_explicit_path_is_rejected_with_reason() {
    let d = tmpdir("noexec");
    let f = d.join("llama-server");
    std::fs::write(&f, "not executable").unwrap();
    let e = LlamaCppEngine::new(Some(f), vec![], None);
    let err = e.locate().unwrap_err();
    assert!(err.to_string().contains("可执行权限"), "got {err}");
    std::fs::remove_dir_all(&d).ok();
}

#[test]
fn extra_dirs_are_searched() {
    let d = tmpdir("extradir");
    let fake = d.join("llama-server");
    std::fs::write(&fake, "#!/bin/sh\nexit 0\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let e = LlamaCppEngine::new(None, vec![d.clone()], None);
        assert_eq!(e.locate().unwrap(), fake);
    }
    std::fs::remove_dir_all(&d).ok();
}

#[test]
fn engine_status_descriptions() {
    assert_eq!(EngineStatus::Absent.describe(), "未启动");
    assert_eq!(EngineStatus::Serving.describe(), "服务就绪");
    assert!(EngineStatus::Loading { elapsed_secs: 3 }
        .describe()
        .contains("加载中"));
    assert!(EngineStatus::Exited { code: Some(1) }
        .describe()
        .contains("退出码 1"));
    assert!(EngineStatus::Exited { code: None }
        .describe()
        .contains("信号"));
    assert!(EngineStatus::Serving.is_serving());
    assert!(EngineStatus::Absent.is_dead());
    assert!(EngineStatus::Exited { code: Some(0) }.is_dead());
    assert!(!EngineStatus::Loading { elapsed_secs: 1 }.is_serving());
}

#[test]
fn from_config_includes_binary_sibling_dirs() {
    let e = LlamaCppEngine::from_config(None, None);
    // 至少应尝试当前可执行文件目录及其 bin/
    assert!(!e.extra_dirs.is_empty());
}

#[test]
fn port_availability_probe() {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    assert!(!LlamaCppEngine::is_port_available(port));
    drop(listener);
}

// ---- CLI 参数适配测试（原 llama_args.rs，随迁移收拢至此）----

use mangosteen_core::config::InferenceEngine;

fn args_plan() -> LocalPlan {
    let spec = ModelSpec {
        name: "qwen2.5-7b-instruct".into(),
        alias: None,
        params_b: 7.0,
        quant: Quantization::Q4KM,
        n_layers: 28,
        n_heads: 28,
        n_kv_heads: 4,
        embedding_dim: 3584,
        vocab_size: 152064,
        native_context: 32768,
        file_size_bytes: 4 << 30,
    };
    let hw = HardwareProfile {
        os: "linux".into(),
        arch: "x86_64".into(),
        host: HostProfile {
            total_memory_bytes: 64 << 30,
            available_memory_bytes: 48 << 30,
            physical_cores: 16,
            logical_cores: 24,
            cpu_model: "test".into(),
        },
        accelerators: vec![Accelerator {
            name: "RTX 4090".into(),
            vendor: AcceleratorVendor::Nvidia,
            vram_bytes: 24 << 30,
            unified_memory_bytes: 0,
            compute_capability: None,
            fp16_tflops: None,
            memory_bandwidth_gbps: None,
        }],
    };
    let assessment =
        mangosteen_core::estimate::assess(&spec, &hw, &AssessRequest::default().with_context(4096));
    let mut plan = LocalPlan::from_assessment(&spec, "/models/q.gguf", &assessment, 11516);
    plan.engine = InferenceEngine::LlamaCpp;
    plan
}

/// 真实模板驱动：uncensored（独立 model_id）生成的命令必须包含全部
/// 用户在模板里声明的参数，且 **uncensored 不得引用外置草稿模型**。
#[test]
fn builtin_templates_translate_to_expected_cli() {
    use mangosteen_models::BUILTIN_TEMPLATES;

    for (model, slot, _name, text) in BUILTIN_TEMPLATES {
        if *model != "qwen3.8-27b-uncensored" || *slot != "default" {
            continue;
        }
        let spec = mangosteen_models::resolve(model, text).expect("模板可解析");
        let mut p = args_plan();
        p.context_size = spec.context;
        p.batch_size = spec.batch;
        p.gpu_layers = spec.gpu_layers;
        p.flash_attention = spec.flash_attn;
        p.mmproj_path = spec.mmproj.clone();
        p.draft_model_path = spec.draft_model.clone();
        p.spec_type = spec.spec_type.clone();
        p.extra_args = spec.extra_args;

        let args = llama_cpp_args(&p, "0.0.0.0", 8080);
        let joined = args.join(" ");

        for flag in ["--ubatch-size", "--cache-reuse", "--jinja", "--metrics"] {
            assert!(joined.contains(flag), "缺少模板声明的 {flag}：{joined}");
        }
        assert!(joined.contains("512"), "ubatch 的值应下发：{joined}");
        assert!(joined.contains("--spec-draft-n-max"), "{joined}");
        // 回归：内嵌 MTP 头（无外置草稿）必须发射 --spec-type，
        // 否则 --spec-draft-n-max 形同虚设，MTP 不会启用。
        assert!(
            joined.contains("--spec-type draft-mtp"),
            "内嵌 MTP 头必须翻译为 --spec-type draft-mtp：{joined}"
        );
        assert!(joined.contains("--mmproj"), "多模态投影必须下发：{joined}");
        assert!(
            !joined.contains("--model-draft"),
            "uncensored 模板不应引用外置草稿模型：{joined}"
        );
        assert!(
            !args.iter().any(|a| a.contains("FastMTP")),
            "不应出现 FastMTP 侧车路径：{joined}"
        );
    }
}

/// 同一 flag 绝不允许出现两次。
#[test]
fn duplicated_flag_is_not_emitted_twice() {
    let mut p = args_plan();
    p.draft_model_path = Some("/models/draft.gguf".into());
    p.extra_args = vec![
        "--parallel".into(),
        "1".into(),
        "--spec-draft-n-max".into(),
        "4".into(),
    ];
    let args = llama_cpp_args(&p, "0.0.0.0", 8080);
    let n = args.iter().filter(|a| *a == "--spec-draft-n-max").count();
    assert_eq!(n, 1, "flag 重复注入：{args:?}");
    assert!(args.contains(&"--parallel".to_string()), "{args:?}");
}

/// 适配器已生成、模板未声明的 flag 也不该被模板覆盖成两份。
#[test]
fn template_flag_does_not_duplicate_adapter_flag() {
    let mut p = args_plan();
    p.extra_args = vec!["--ctx-size".into(), "4096".into()];
    let args = llama_cpp_args(&p, "0.0.0.0", 8080);
    let n = args.iter().filter(|a| *a == "--ctx-size").count();
    assert_eq!(n, 1, "适配器已有的 flag 不应被模板重复追加：{args:?}");
}

#[test]
fn parameters_are_complete_ordered_and_bindable() {
    let p = args_plan();
    let args = llama_cpp_args(&p, "0.0.0.0", 8080);
    for flag in [
        "--model",
        "--ctx-size",
        "--batch-size",
        "--n-gpu-layers",
        "--cache-type-k",
        "--cache-type-v",
        "--host",
        "--port",
    ] {
        let pos = args
            .iter()
            .position(|arg| arg == flag)
            .expect("required flag");
        assert!(pos + 1 < args.len());
    }
    // 回归：--threads 不再发射（评估线程数取自本机硬件，云端不符），
    // 由 llama-server 使用远端默认全部 CPU 线程。
    assert!(
        !args.iter().any(|a| a == "--threads"),
        "不应发射 --threads：{args:?}"
    );
    assert_eq!(
        args[args.iter().position(|a| a == "--host").unwrap() + 1],
        "0.0.0.0"
    );
    assert_eq!(
        args[args.iter().position(|a| a == "--port").unwrap() + 1],
        "8080"
    );
    assert!(args.contains(&"/models/q.gguf".to_string()));
}

/// safety 分支：bind_host 由调用方注入——回环地址产出
/// 回环监听参数，保证「默认安全」在适配器层原样传导。
#[test]
fn bind_host_loopback_is_passed_through() {
    let p = args_plan();
    let args = llama_cpp_args(&p, "127.0.0.1", 8080);
    assert_eq!(
        args[args.iter().position(|a| a == "--host").unwrap() + 1],
        "127.0.0.1",
        "回环 bind_host 必须原样出现在 --host 后"
    );
    let args2 = llama_cpp_args(&p, "0.0.0.0", 8080);
    assert_eq!(
        args2[args2.iter().position(|a| a == "--host").unwrap() + 1],
        "0.0.0.0"
    );
}

/// 内嵌 MTP 头（无外置草稿模型）：spec_type 必须翻译为 --spec-type，
/// 否则模板的 draft_n_max 形同虚设；无投机配置时不得凭空发射。
#[test]
fn draftless_mtp_emits_spec_type() {
    let mut p = args_plan();
    p.spec_type = Some("draft-mtp".into());
    p.extra_args = vec!["--spec-draft-n-max".into(), "2".into()];
    let args = llama_cpp_args(&p, "127.0.0.1", 8080);
    let joined = args.join(" ");
    assert!(joined.contains("--spec-type draft-mtp"), "{joined}");
    assert!(!joined.contains("--model-draft"), "{joined}");
    assert!(!joined.contains("--n-gpu-layers-draft"), "{joined}");
    assert!(!joined.contains("--spec-draft-type-k"), "{joined}");

    // 外置草稿 + 无 spec_type → 缺省 draft-mtp，草稿参数照常发射
    let mut p2 = args_plan();
    p2.draft_model_path = Some("/models/draft.gguf".into());
    let args2 = llama_cpp_args(&p2, "127.0.0.1", 8080);
    let joined2 = args2.join(" ");
    assert!(joined2.contains("--spec-type draft-mtp"), "{joined2}");
    assert!(
        joined2.contains("--model-draft /models/draft.gguf"),
        "{joined2}"
    );

    // 两者皆无 → 不发 --spec-type
    let p3 = args_plan();
    let args3 = llama_cpp_args(&p3, "127.0.0.1", 8080);
    assert!(
        !args3.iter().any(|a| a == "--spec-type"),
        "无投机配置时不得发射 --spec-type：{args3:?}"
    );
}

/// draft_gpu_layers：Some(24) → --n-gpu-layers-draft 24；None → 回落主模型 gpu_layers。
#[test]
fn draft_gpu_layers_override() {
    let mut p = args_plan();
    // 进入 draft 分支需要 draft_model_path
    p.draft_model_path = Some("/models/draft.gguf".into());
    p.gpu_layers = 99;
    p.draft_gpu_layers = None;
    let args = llama_cpp_args(&p, "127.0.0.1", 8080);
    let idx = args
        .iter()
        .position(|a| a == "--n-gpu-layers-draft")
        .unwrap();
    assert_eq!(args[idx + 1], "99", "None 应回落主模型 gpu_layers");
    // draft 指定 24 → 用 24
    p.draft_gpu_layers = Some(24);
    let args2 = llama_cpp_args(&p, "127.0.0.1", 8080);
    let idx2 = args2
        .iter()
        .position(|a| a == "--n-gpu-layers-draft")
        .unwrap();
    assert_eq!(args2[idx2 + 1], "24", "Some(24) 应覆盖");
}

#[allow(dead_code)]
fn _plan_with_port_unused(port: u16) -> LocalPlan {
    plan_with_port(port, "/m.gguf")
}

// ============================================================ llama-server 下载降级链

/// 降级链必须包含 curl -fL 兜底，且生成合法 bash 脚本。
#[test]
fn llama_fetch_script_has_curl_fallback_and_valid_shell() {
    let script = llama_fetch_script(
        "/home/deploy/mangosteen/tmp",
        "llama.tar.gz",
        "https://github.com/zhuzhichaoTM/mangosteen/releases/download/v0.1.0/llama-server-cuda-13.2-allnvidia.tar.gz",
        "'https://ghfast.top/' 'https://shturl.cc/'",
        "ad18b3f8",
    );
    assert!(script.contains("aria2c -x8 -s8"), "缺 8 分片下载");
    assert!(script.contains("aria2c -x2 -s2"), "缺 2 分片降级");
    assert!(script.contains("wget -q --continue"), "缺 wget 降级");
    assert!(script.contains("curl -fL"), "缺 curl -fL 重定向兜底");
    assert!(
        script.find("curl -fL").unwrap() > script.find("wget -q --continue").unwrap(),
        "curl -fL 应作为最后一级兜底"
    );
    assert!(script.contains("sha256sum -c -"), "必须保留 SHA256 强校验");
    assert!(script.contains("1f8b|504b"), "应清理 404 HTML 等非法残留");
    assert_eq!(
        script.matches("if fetch_one ").count(),
        2,
        "代理池与直连应共用 fetch_one"
    );

    let out = std::process::Command::new("bash")
        .args(["-n", "-c", &script])
        .output()
        .expect("bash -n 可执行");
    assert!(
        out.status.success(),
        "生成脚本语法错误：{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// 模拟 aria2c/wget 被 GitHub 二次重定向带 404，验证 set -e 下仍能降级到 curl -fL 成功。
#[test]
fn llama_fetch_script_curl_fallback_recovers_from_404() {
    let root = tmpdir("llama-fetch-fallback");
    let bin = root.join("bin");
    let tmp = root.join("tmp");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::create_dir_all(&tmp).unwrap();

    let fake_fail = format!(
        "#!/bin/sh\nprintf '<html>404 Not Found</html>\\n' > \"{}/llama.tar.gz\"\nexit 22\n",
        tmp.display()
    );
    let fake_curl = format!(
        "#!/bin/sh\nprintf '\\037\\213fake-payload' > \"{}/llama.tar.gz\"\necho CURL_FALLBACK_HIT\n",
        tmp.display()
    );
    let fake_timeout = "#!/bin/sh\nshift\nexec \"$@\"\n";
    let fake_sha256sum = "#!/bin/sh\nread -r h f rest\nactual=$(shasum -a 256 \"$f\" | awk '{print $1}')\n[ \"$h\" = \"$actual\" ]\n";
    for (name, body) in [
        ("aria2c", fake_fail.as_str()),
        ("wget", fake_fail.as_str()),
        ("curl", fake_curl.as_str()),
        ("timeout", fake_timeout),
        ("sha256sum", fake_sha256sum),
    ] {
        let p = bin.join(name);
        std::fs::write(&p, body).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    let fetch = llama_fetch_script(
        &shell_quote(&tmp.display().to_string()),
        "llama.tar.gz",
        "https://github.com/zhuzhichaoTM/mangosteen/releases/download/v0.1.0/llama-server-cuda-13.2-allnvidia.tar.gz",
        "",
        "e9e524cddffe1e9af734ef4f874e8de726bf62a013045de9cc477ab23605eeee",
    );
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let out = std::process::Command::new("bash")
        .args([
            "-c",
            &format!("set -e; cd {}; {fetch}; echo FETCH_DONE", tmp.display()),
        ])
        .env("PATH", path)
        .output()
        .expect("bash 可执行");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "curl 兜底应成功：stdout={stdout} stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        stdout.contains("CURL_FALLBACK_HIT"),
        "未走到 curl -fL：{stdout}"
    );
    assert!(
        stdout.contains("llama 包 SHA256 校验通过"),
        "SHA 校验未通过：{stdout}"
    );
    assert!(stdout.contains("FETCH_DONE"), "脚本未正常收尾：{stdout}");
    let _ = std::fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn llama_probe_and_guard_skip_existing_binary() {
    use std::os::unix::fs::PermissionsExt;

    let root = tmpdir("llama-probe-existing");
    let bin = root.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let installed = bin.join("llama-server");
    std::fs::write(&installed, "#!/bin/sh\necho ok\n").unwrap();
    std::fs::set_permissions(&installed, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(bin.join("libllama-server-impl.so"), "").unwrap();

    // 假 ldd：要求 LD_LIBRARY_PATH 指向 <workdir>/bin，且报告依赖已解析。
    let fake_bin = root.join("fakebin");
    std::fs::create_dir_all(&fake_bin).unwrap();
    let fake_ldd = fake_bin.join("ldd");
    std::fs::write(
        &fake_ldd,
        format!(
            "#!/bin/sh\n[ \"$LD_LIBRARY_PATH\" = \"{}:\" ] || exit 9\n\
             echo 'libllama-server-impl.so => {}'\n",
            bin.display(),
            bin.join("libllama-server-impl.so").display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&fake_ldd, std::fs::Permissions::from_mode(0o755)).unwrap();
    // 隔离 PATH：宿主可能自带 /usr/local/bin/llama-server，会抢先命中
    let path = format!("{}:/bin:/usr/bin", fake_bin.display());

    let workdir = root.to_str().unwrap();
    let bin_path = installed.to_str().unwrap();
    let probe = llama_probe_script(workdir, bin_path);
    let out = std::process::Command::new("bash")
        .args(["-c", &probe])
        .env("PATH", &path)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "探测应命中已安装二进制：stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), bin_path);

    // 下载脚本守卫：即便直接走到脚本，也必须立刻返回而不执行下载体
    let guard = llama_install_guard(workdir, bin_path);
    let script = format!("{guard} echo SHOULD_NOT_DOWNLOAD");
    let out = std::process::Command::new("bash")
        .args(["-c", &script])
        .env("PATH", &path)
        .output()
        .unwrap();
    assert!(out.status.success());
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), bin_path);
    let _ = std::fs::remove_dir_all(&root);
}
