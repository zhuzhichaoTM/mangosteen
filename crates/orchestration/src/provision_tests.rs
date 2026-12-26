use super::apply_gpu_profile_to_plan;
use mangosteen_core::estimate::KvCacheType;
use mangosteen_core::plan::{CloudPlan, LocalPlan};
use mangosteen_models::ModelDeploySpec;

pub(super) fn plan(context_size: u32, context_explicit: bool) -> CloudPlan {
    let engine = LocalPlan {
        model_path: "/m".into(),
        context_size,
        threads: 8,
        batch_size: 512,
        gpu_layers: 99,
        kv_cache_type_k: KvCacheType::F16,
        kv_cache_type_v: KvCacheType::F16,
        flash_attention: true,
        use_mmap: true,
        use_mlock: false,
        port: 8080,
        host: "127.0.0.1".into(),
        engine: Default::default(),
        mmproj_path: None,
        draft_model_path: None,
        draft_gpu_layers: None,
        draft_cache_type_k: None,
        draft_cache_type_v: None,
        spec_type: None,
        model_alias: None,
        resolved_args: Vec::new(),
        auxiliary_downloads: Vec::new(),
        extra_args: Vec::new(),
        api_key: None,
    };
    CloudPlan {
        provider: String::new(),
        gpu_model: "RTX 3080TI".into(),
        gpu_count: 1,
        vram_bytes_per_gpu: 12 << 30,
        cpu_cores: 8,
        memory_bytes: 32 << 30,
        disk_bytes: 50 << 30,
        image: "i".into(),
        model_path: "/m".into(),
        engine_port: 8080,
        mmproj_path: None,
        draft_model_path: None,
        api_key: None,
        tls: false,
        auxiliary_downloads: Vec::new(),
        download_url: None,
        download_bytes: None,
        remote_model: None,
        node_ip: None,
        requested_spec_id: None,
        requested_image_id: None,
        requested_disk_size_gb: None,
        requested_gpu_model: None,
        node_ssh_port: None,
        node_ssh_user: None,
        device_id: None,
        reuse_instance_id: None,
        reuse_provider: None,
        search_candidates: None,
        local_port: 11435,
        context_explicit,
        engine,
        max_price_per_hour: None,
        download_sha256: None,
        tls_cert_path: None,
        engine_name: None,
        engine_download_url: None,
    }
}

fn spec(context: u32) -> ModelDeploySpec {
    // 用真实模板解析构造，避免手写 30+ 字段的脆弱字面量。
    let text = format!(
        "template: default\nmodel_id: qwen3.6-35b-a3b\nengine: strata\n\
             model: Qwen3.6-35B-A3B-UD-Q4_K_XL.gguf\n\
             source: https://example.com/repo\n\
             family: qwen36\n\
             model_quant: ud-q4_k_xl\n\
             context: {context}\n\
             kv: int8\n"
    );
    mangosteen_models::resolve("qwen3.6-35b-a3b", &text).expect("模板必须可解析")
}

/// 3080Ti 12GB：模板默认 65536 放不下，档位 45056 必须落到 context_size，
/// 不能只改 extra_args（插件层会把它剥离）。
#[test]
fn gpu_profile_context_reaches_context_size() {
    let mut p = plan(65536, false);
    let s = spec(45056);
    let expected_args = s.extra_args.clone();
    apply_gpu_profile_to_plan(&mut p, &s);
    assert_eq!(p.engine.context_size, 45056);
    assert_eq!(p.engine.extra_args, expected_args);
    assert_eq!(p.engine.batch_size, s.batch);
    assert_eq!(p.engine.gpu_layers, s.gpu_layers);
}

/// 用户显式 --context 时档位不得覆盖（保留用户意图）。
#[test]
fn explicit_context_wins_over_gpu_profile() {
    let mut p = plan(8192, true);
    apply_gpu_profile_to_plan(&mut p, &spec(45056));
    assert_eq!(p.engine.context_size, 8192);
}
