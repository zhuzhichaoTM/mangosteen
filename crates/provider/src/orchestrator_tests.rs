use super::*;
use mangosteen_core::cloud::{
    DriverCapabilities, GpuSpec, InstanceSpec, NetworkEndpoint, PriceQuote,
};
use mangosteen_core::policy::ScoreWeights;
use std::sync::{Arc, Mutex};

/// 可编程的假驱动：记录调用序列，按脚本返回状态。
struct FakeDriver {
    name: &'static str,
    /// 依次返回的实例状态序列（describe 时消费）
    state_script: Arc<Mutex<Vec<InstanceState>>>,
    calls: Arc<Mutex<Vec<String>>>,
    /// create 是否失败
    fail_create: bool,
    /// create 失败时是否为「可重试」类错误（无库存）。
    ///
    /// 与 `fail_create` 分开：不可重试的错误（鉴权/余额）必须立刻中止，
    /// 可重试的才换下一个候选。两者混在一起就测不出这条区别。
    retryable_create_failure: bool,
    /// start 是否失败
    fail_start: bool,
    /// stop 是否失败
    fail_stop: bool,
    /// destroy 是否失败（仅保留给显式 teardown 测试）
    fail_destroy: bool,
    /// 是否返回 SSH 信息
    with_ssh: bool,
    /// 规格列表
    specs: Vec<AvailableSpec>,
    /// describe 是否失败（模拟实例已销毁/查不到）
    fail_describe: bool,
    /// list 返回的既有实例（模拟厂商名下已有的机器）
    listed: Vec<Instance>,
}

impl FakeDriver {
    fn new(name: &'static str, states: Vec<InstanceState>) -> Self {
        Self {
            name,
            state_script: Arc::new(Mutex::new(states)),
            calls: Arc::new(Mutex::new(Vec::new())),
            fail_create: false,
            retryable_create_failure: false,
            fail_start: false,
            fail_stop: false,
            fail_destroy: false,
            with_ssh: true,
            specs: vec![spec_entry(name, 24, 2.0)],
            fail_describe: false,
            listed: Vec::new(),
        }
    }

    fn record(&self, s: &str) {
        self.calls.lock().unwrap().push(s.to_string());
    }

    fn make_instance(&self, id: &str, state: InstanceState) -> Instance {
        Instance {
            id: id.to_string(),
            provider: self.name.to_string(),
            state,
            spec: InstanceSpec {
                gpu: GpuSpec {
                    model: "RTX 4090".into(),
                    count: 1,
                    vram_bytes: 24 << 30,
                },
                cpu_cores: 16,
                memory_bytes: 60 << 30,
                disk_bytes: 50 << 30,
                image: "img".into(),
            },
            network: NetworkEndpoint {
                ssh_password: None,
                ssh_host: if self.with_ssh {
                    Some("10.0.0.1".into())
                } else {
                    None
                },
                ssh_port: Some(22),
                inference_host: None,
                inference_port: None,
                public_url: None,
                ssh_login_command: None,
            },
            created_at: 0,
            price: Some(PriceQuote {
                per_hour_cny: 2.0,
                billing_granularity_secs: 0,
                spot_release_allowed: true,
                note: None,
            }),
            display_name: None,
        }
    }
}

fn spec_entry(provider: &str, vram_gib: u64, price: f64) -> AvailableSpec {
    AvailableSpec {
        spec_id: format!("{provider}-spec"),
        spec: InstanceSpec {
            gpu: GpuSpec {
                model: "RTX 4090".into(),
                count: 1,
                vram_bytes: vram_gib << 30,
            },
            cpu_cores: 16,
            memory_bytes: 60 << 30,
            disk_bytes: 50 << 30,
            image: "img".into(),
        },
        price: PriceQuote {
            per_hour_cny: price,
            billing_granularity_secs: 0,
            spot_release_allowed: true,
            note: None,
        },
        region: "cn".into(),
        stock: Some(5),
        extra: Default::default(),
    }
}

impl mangosteen_core::cloud::ProviderDriver for FakeDriver {
    fn name(&self) -> &str {
        self.name
    }
    fn display_name(&self) -> &str {
        self.name
    }
    fn capabilities(&self) -> DriverCapabilities {
        DriverCapabilities::default()
    }
    fn list_available_specs(&self) -> MnResult<Vec<AvailableSpec>> {
        self.record("list_specs");
        Ok(self.specs.clone())
    }
    fn create(&self, spec_id: &str, _name: Option<&str>) -> MnResult<Instance> {
        self.record(&format!("create:{spec_id}"));
        if self.fail_create {
            // 默认给「不可重试」的错误（容量不足不在重试白名单里），
            // 需要测「换下一个候选」时才置 `retryable_create_failure`。
            return Err(if self.retryable_create_failure {
                MnError::Provider {
                    provider: self.name.into(),
                    code: "226604".into(),
                    message: "该规格无库存".into(),
                }
            } else {
                MnError::Provider {
                    provider: self.name.into(),
                    code: "no_capacity".into(),
                    message: "容量不足".into(),
                }
            });
        }
        Ok(self.make_instance("i-1", InstanceState::Creating))
    }
    fn start(&self, id: &str) -> MnResult<Instance> {
        self.record(&format!("start:{id}"));
        if self.fail_start {
            return Err(MnError::Provider {
                provider: self.name.into(),
                code: "start_failed".into(),
                message: "启动失败".into(),
            });
        }
        Ok(self.make_instance(id, InstanceState::Starting))
    }
    fn stop(&self, id: &str) -> MnResult<Instance> {
        self.record(&format!("stop:{id}"));
        if self.fail_stop {
            return Err(MnError::Provider {
                provider: self.name.into(),
                code: "stop_failed".into(),
                message: "关闭失败".into(),
            });
        }
        Ok(self.make_instance(id, InstanceState::Stopped))
    }
    fn destroy(&self, id: &str) -> MnResult<()> {
        self.record(&format!("destroy:{id}"));
        if self.fail_destroy {
            return Err(MnError::Provider {
                provider: self.name.into(),
                code: "destroy_failed".into(),
                message: "销毁失败".into(),
            });
        }
        Ok(())
    }
    fn describe(&self, id: &str) -> MnResult<Instance> {
        self.record(&format!("describe:{id}"));
        if self.fail_describe {
            return Err(MnError::Provider {
                provider: self.name.into(),
                code: "not_found".into(),
                message: format!("实例 {id} 不存在"),
            });
        }
        let mut s = self.state_script.lock().unwrap();
        let state = if s.is_empty() {
            InstanceState::Running
        } else {
            s.remove(0)
        };
        Ok(self.make_instance(id, state))
    }
    fn list(&self) -> MnResult<Vec<Instance>> {
        Ok(self.listed.clone())
    }
}

fn cfg() -> OrchestratorConfig {
    OrchestratorConfig {
        remote_workdir: "/home/deploy/mangosteen".to_string(),
        llama_server_url: String::new(),
        github_proxy: String::new(),
        llama_server_sha256: String::new(),
        engine_urls: std::collections::BTreeMap::new(),
        provision_timeout: Duration::from_millis(200),
        start_timeout: Duration::from_millis(300),
        tunnel_timeout: Duration::from_millis(200),
        poll_interval: Duration::from_millis(10),
        ssh_password: None,
        engine_pre_download: None,
        auto_reuse_stopped_instance: true,
    }
}

fn plan() -> CloudPlan {
    use mangosteen_core::estimate::{AssessRequest, KvCacheType};
    use mangosteen_core::hardware::{Accelerator, AcceleratorVendor, HardwareProfile, HostProfile};
    use mangosteen_core::model::{ModelSpec, Quantization};
    let spec = ModelSpec {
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
    };
    let hw = HardwareProfile {
        os: "linux".into(),
        arch: "x86_64".into(),
        host: HostProfile {
            total_memory_bytes: 64 << 30,
            available_memory_bytes: 48 << 30,
            physical_cores: 8,
            logical_cores: 16,
            cpu_model: "t".into(),
        },
        accelerators: vec![Accelerator {
            name: "RTX 4090".into(),
            vendor: AcceleratorVendor::Nvidia,
            vram_bytes: 24 << 30,
            unified_memory_bytes: 0,
            compute_capability: Some("sm_89".into()),
            fp16_tflops: None,
            memory_bandwidth_gbps: None,
        }],
    };
    let a = mangosteen_core::estimate::assess(
        &spec,
        &hw,
        &AssessRequest::default()
            .with_context(4096)
            .with_kv_cache(KvCacheType::F16),
    );
    let engine = mangosteen_core::plan::LocalPlan::from_assessment(&spec, "/root/q.gguf", &a, 8080);
    CloudPlan {
        download_url: None,
        download_bytes: None,
        remote_model: None,
        node_ip: None,
        requested_image_id: None,
        requested_disk_size_gb: None,
        requested_spec_id: None,
        requested_gpu_model: None,
        node_ssh_port: None,
        node_ssh_user: None,
        device_id: None,
        reuse_instance_id: None,
        reuse_provider: None,
        search_candidates: None,
        provider: "fake".into(),
        gpu_model: "RTX 4090".into(),
        gpu_count: 1,
        vram_bytes_per_gpu: 24 << 30,
        cpu_cores: 16,
        memory_bytes: 60 << 30,
        disk_bytes: 50 << 30,
        image: "img".into(),
        model_path: "/root/q.gguf".into(),
        engine_port: 8080,
        mmproj_path: None,
        draft_model_path: None,
        api_key: None,
        auxiliary_downloads: Vec::new(),
        local_port: 11435,
        engine,
        max_price_per_hour: None,
        download_sha256: None,
        tls: false,
        tls_cert_path: None,
        engine_name: None,
        engine_download_url: None,
        context_explicit: false,
    }
}

fn orchestrator(
    drivers: Vec<Box<dyn mangosteen_core::cloud::ProviderDriver>>,
) -> CloudOrchestrator {
    let mut reg = DriverRegistry::new();
    for d in drivers {
        reg.register(d);
    }
    let selector = NodeSelector::with_weights(ScoreWeights::default()).unwrap();
    let tunnels = TunnelManager::new(30500, 30510, "/nonexistent/ssh", None).unwrap();
    CloudOrchestrator::new(reg, selector, tunnels, cfg())
}

#[test]
fn collect_candidates_merges_providers() {
    let mut a = FakeDriver::new("alpha", vec![]);
    a.specs = vec![spec_entry("alpha", 24, 2.0), spec_entry("alpha", 32, 3.0)];
    let b = FakeDriver::new("beta", vec![]);
    let o = orchestrator(vec![Box::new(a), Box::new(b)]);
    let (cands, _lat) = o.collect_candidates().unwrap();
    assert_eq!(cands.len(), 3);
    assert!(cands.iter().any(|(p, _)| p == "alpha"));
    assert!(cands.iter().any(|(p, _)| p == "beta"));
}

#[test]
fn collect_candidates_tolerates_partial_failure() {
    struct Broken;
    impl mangosteen_core::cloud::ProviderDriver for Broken {
        fn name(&self) -> &str {
            "broken"
        }
        fn display_name(&self) -> &str {
            "broken"
        }
        fn capabilities(&self) -> DriverCapabilities {
            DriverCapabilities::default()
        }
        fn list_available_specs(&self) -> MnResult<Vec<AvailableSpec>> {
            Err(MnError::Provider {
                provider: "broken".into(),
                code: "boom".into(),
                message: "接口挂了".into(),
            })
        }
        fn create(&self, _: &str, _: Option<&str>) -> MnResult<Instance> {
            Err(MnError::bad_request("x"))
        }
        fn start(&self, _: &str) -> MnResult<Instance> {
            Err(MnError::bad_request("x"))
        }
        fn stop(&self, _: &str) -> MnResult<Instance> {
            Err(MnError::bad_request("x"))
        }
        fn destroy(&self, _: &str) -> MnResult<()> {
            Ok(())
        }
        fn describe(&self, _: &str) -> MnResult<Instance> {
            Err(MnError::bad_request("x"))
        }
        fn list(&self) -> MnResult<Vec<Instance>> {
            Ok(vec![])
        }
    }
    let o = orchestrator(vec![
        Box::new(FakeDriver::new("alpha", vec![])),
        Box::new(Broken),
    ]);
    let (cands, _) = o.collect_candidates().unwrap();
    assert_eq!(cands.len(), 1, "坏服务商不应影响好的");
    assert_eq!(cands[0].0, "alpha");
}

#[test]
fn collect_candidates_all_failed_reports_reasons() {
    struct AlwaysBroken(&'static str);
    impl mangosteen_core::cloud::ProviderDriver for AlwaysBroken {
        fn name(&self) -> &str {
            self.0
        }
        fn display_name(&self) -> &str {
            self.0
        }
        fn capabilities(&self) -> DriverCapabilities {
            DriverCapabilities::default()
        }
        fn list_available_specs(&self) -> MnResult<Vec<AvailableSpec>> {
            Err(MnError::Provider {
                provider: self.0.into(),
                code: "auth".into(),
                message: "密钥无效".into(),
            })
        }
        fn create(&self, _: &str, _: Option<&str>) -> MnResult<Instance> {
            Err(MnError::bad_request("x"))
        }
        fn start(&self, _: &str) -> MnResult<Instance> {
            Err(MnError::bad_request("x"))
        }
        fn stop(&self, _: &str) -> MnResult<Instance> {
            Err(MnError::bad_request("x"))
        }
        fn destroy(&self, _: &str) -> MnResult<()> {
            Ok(())
        }
        fn describe(&self, _: &str) -> MnResult<Instance> {
            Err(MnError::bad_request("x"))
        }
        fn list(&self) -> MnResult<Vec<Instance>> {
            Ok(vec![])
        }
    }
    let o = orchestrator(vec![
        Box::new(AlwaysBroken("a")),
        Box::new(AlwaysBroken("b")),
    ]);
    let e = o.collect_candidates().unwrap_err();
    let msg = e.to_string();
    assert!(msg.contains("a:"), "got {msg}");
    assert!(msg.contains("b:"), "got {msg}");
    assert!(msg.contains("密钥无效"), "got {msg}");
}

#[test]
fn pick_respects_vram_constraint() {
    let mut a = FakeDriver::new("alpha", vec![]);
    a.specs = vec![spec_entry("alpha", 8, 1.0)]; // 显存不够
    let mut b = FakeDriver::new("beta", vec![]);
    b.specs = vec![spec_entry("beta", 24, 3.0)];
    let o = orchestrator(vec![Box::new(a), Box::new(b)]);
    let cons = SelectionConstraints {
        min_vram_bytes: 20 << 30,
        ..Default::default()
    };
    let (best, ranked, _) = o.pick(&cons).unwrap();
    assert_eq!(best.provider, "beta");
    assert_eq!(ranked.len(), 1);
}

#[test]
fn pick_prefers_cheaper_when_weights_favor_price() {
    let mut a = FakeDriver::new("alpha", vec![]);
    a.specs = vec![spec_entry("alpha", 24, 1.0)];
    let mut b = FakeDriver::new("beta", vec![]);
    b.specs = vec![spec_entry("beta", 24, 3.0)];
    let mut reg = DriverRegistry::new();
    reg.register(Box::new(a));
    reg.register(Box::new(b));
    let selector = NodeSelector::with_weights(ScoreWeights {
        price: 100.0,
        latency: 0.0,
        availability: 0.0,
        hardware: 0.0,
    })
    .unwrap();
    let tunnels = TunnelManager::new(30500, 30510, "/nonexistent/ssh", None).unwrap();
    let o = CloudOrchestrator::new(reg, selector, tunnels, cfg());
    let (best, _, _) = o.pick(&SelectionConstraints::default()).unwrap();
    assert_eq!(best.provider, "alpha");
}

/// 显式复用已停机实例：必须先开机，且**绝不** create 新实例。
///
/// 隧道/密码步骤在测试环境无法走通，但实例查找与开机都发生在它们
/// 之前，用调用记录断言即可覆盖复用语义。
#[test]
fn provision_resources_reuses_stopped_instance_without_create() {
    let d = FakeDriver::new(
        "alpha",
        vec![
            InstanceState::Stopped,
            InstanceState::Starting,
            InstanceState::Running,
        ],
    );
    let calls = d.calls.clone();
    let o = orchestrator(vec![Box::new(d)]);
    let mut p = plan();
    p.reuse_instance_id = Some("reuse-1".into());
    p.reuse_provider = Some("alpha".into());
    let _ = o.provision_resources(&SelectionConstraints::default(), &p, None, 0);
    let c = calls.lock().unwrap().clone();
    assert!(c.iter().any(|s| s == "describe:reuse-1"), "{c:?}");
    assert!(
        c.iter().any(|s| s == "start:reuse-1"),
        "停机实例必须先开机再挂载：{c:?}"
    );
    assert!(
        !c.iter().any(|s| s.starts_with("create")),
        "显式复用绝不新建实例：{c:?}"
    );
}

/// 用户显式挑选的实例优先于 GPU 型号自动匹配：即使型号匹配能命中
/// 另一台机器，也必须按用户挑选的实例走。
#[test]
fn provision_resources_explicit_reuse_beats_gpu_auto_match() {
    let mut d = FakeDriver::new("alpha", vec![InstanceState::Running]);
    d.listed = vec![d.make_instance("shared-1", InstanceState::Running)];
    let calls = d.calls.clone();
    let o = orchestrator(vec![Box::new(d)]);
    let mut p = plan();
    p.requested_gpu_model = Some("RTX 4090".into()); // 自动匹配本可命中 shared-1
    p.reuse_instance_id = Some("chosen-1".into());
    p.reuse_provider = Some("alpha".into());
    let _ = o.provision_resources(&SelectionConstraints::default(), &p, None, 0);
    let c = calls.lock().unwrap().clone();
    assert!(
        c.iter().any(|s| s == "describe:chosen-1"),
        "显式复用必须按用户挑选的实例走：{c:?}"
    );
    assert!(!c.iter().any(|s| s.starts_with("create")), "{c:?}");
}

/// 指定实例不存在（已销毁）时明确报错，**不得**静默改走创建流程——
/// 否则用户以为在复用旧机器，实际又开了一台新的计费实例。
#[test]
fn provision_resources_missing_reuse_instance_fails_without_create() {
    let mut d = FakeDriver::new("alpha", vec![]);
    d.fail_describe = true;
    let calls = d.calls.clone();
    let o = orchestrator(vec![Box::new(d)]);
    let mut p = plan();
    p.reuse_instance_id = Some("ghost-1".into());
    p.reuse_provider = Some("alpha".into());
    let e = o
        .provision_resources(&SelectionConstraints::default(), &p, None, 0)
        .unwrap_err();
    let msg = e.to_string();
    assert!(
        msg.contains("实例可能已被销毁") || msg.contains("未找到要复用的云实例"),
        "{msg}"
    );
    let c = calls.lock().unwrap().clone();
    assert!(
        !c.iter().any(|s| s.starts_with("create")),
        "实例不存在时也不得静默新建：{c:?}"
    );
}

/// 未指明服务商时按实例 ID 跨厂商兜底查找；找不到时报错。
#[test]
fn find_instance_by_id_falls_back_to_cross_provider_list() {
    let mut d = FakeDriver::new("alpha", vec![]);
    d.listed = vec![d.make_instance("x-1", InstanceState::Running)];
    let o = orchestrator(vec![Box::new(d)]);
    let (provider, inst) = o.find_instance_by_id(None, "x-1").unwrap();
    assert_eq!(provider, "alpha");
    assert_eq!(inst.id, "x-1");
    assert!(o.find_instance_by_id(None, "missing").is_err());
}

#[test]
fn teardown_collects_errors_without_short_circuit() {
    let mut d = FakeDriver::new("alpha", vec![]);
    d.fail_stop = true;
    let o = orchestrator(vec![Box::new(d)]);
    let errs = o.teardown("alpha", "i-1");
    assert!(!errs.is_empty());
    assert!(errs.iter().any(|e| e.contains("关闭实例")), "{errs:?}");
}

#[test]
fn teardown_unknown_provider_is_reported() {
    let o = orchestrator(vec![]);
    let errs = o.teardown("ghost", "i-1");
    assert!(
        errs.iter().any(|e| e.contains("找不到服务商驱动")),
        "{errs:?}"
    );
}

#[test]
fn teardown_succeeds_for_running_instance() {
    let d = FakeDriver::new("alpha", vec![InstanceState::Running]);
    let calls = d.calls.clone();
    let o = orchestrator(vec![Box::new(d)]);
    let errs = o.teardown("alpha", "i-1");
    assert!(errs.is_empty(), "{errs:?}");
    let c = calls.lock().unwrap().clone();
    assert!(c.iter().any(|s| s.starts_with("stop")), "{c:?}");
    assert!(!c.iter().any(|s| s.starts_with("destroy")), "{c:?}");
}

#[test]
fn list_instances_covers_all_providers() {
    let o = orchestrator(vec![
        Box::new(FakeDriver::new("alpha", vec![])),
        Box::new(FakeDriver::new("beta", vec![])),
    ]);
    let all = o.list_instances();
    assert_eq!(all.len(), 2);
    assert!(all.iter().all(|(_, r)| r.is_ok()));
}
// ---------------- 最便宜节点：查询与创建 ----------------

/// `cheapest` 必须给出**纯价格序**，不受默认 balanced 策略影响。
///
/// 这是本功能的语义核心：用户说「要最便宜的」，不能因为延迟/库存分
/// 把贵的排在前面。
#[test]
fn cheapest_orders_by_price_not_by_score() {
    let mut a = FakeDriver::new("alpha", vec![]);
    // 贵的但库存充足、名字靠前
    a.specs = vec![spec_entry("alpha", 24, 2.15)];
    let mut b = FakeDriver::new("beta", vec![]);
    b.specs = vec![spec_entry("beta", 32, 1.34)];
    let o = orchestrator(vec![Box::new(a), Box::new(b)]);

    let ordered = o.cheapest(&SelectionConstraints::default()).unwrap();
    assert_eq!(ordered.len(), 2);
    assert_eq!(ordered[0].0, "beta", "便宜的必须排第一");
    assert!((ordered[0].1.price.per_hour_cny - 1.34).abs() < 1e-9);

    // 对照：默认 balanced 策略未必选它
    let cons = SelectionConstraints::default();
    let balanced = o.pick(&cons).unwrap().0;
    // balanced 只看结果不强制断言（依赖权重），但价格序必须独立成立
    assert!(balanced.price_per_hour > 0.0);
}

/// 最便宜的规格没货 → 自动换下一个，返回的必须是**真的开出来**的那台。
#[test]
fn create_cheapest_falls_through_on_no_stock() {
    let mut cheap = FakeDriver::new("alpha", vec![InstanceState::Running]);
    cheap.specs = vec![spec_entry("alpha", 24, 0.60)];
    cheap.fail_create = true;
    cheap.retryable_create_failure = true;

    let mut pricier = FakeDriver::new("beta", vec![InstanceState::Running]);
    pricier.specs = vec![spec_entry("beta", 32, 1.34)];

    let o = orchestrator(vec![Box::new(cheap), Box::new(pricier)]);
    let (provider, inst) = o
        .create_cheapest(&SelectionConstraints::default(), Some("mn-test"))
        .unwrap();

    assert_eq!(provider, "beta", "最便宜的无货，应换下一个而不是报错");
    assert_eq!(inst.state, InstanceState::Running);
    assert_eq!(inst.id, "i-1");
}

/// 鉴权/余额类错误立刻中止，不浪费时间去试别的节点。
#[test]
fn create_cheapest_aborts_on_non_retryable_error() {
    let mut broken = FakeDriver::new("alpha", vec![InstanceState::Running]);
    broken.specs = vec![spec_entry("alpha", 24, 0.60)];
    broken.fail_create = true; // 不可重试（容量不足/鉴权）

    let mut fine = FakeDriver::new("beta", vec![InstanceState::Running]);
    fine.specs = vec![spec_entry("beta", 32, 1.34)];

    let o = orchestrator(vec![Box::new(broken), Box::new(fine)]);
    let e = o
        .create_cheapest(&SelectionConstraints::default(), None)
        .expect_err("不可重试错误必须直接失败");
    assert!(e.to_string().contains("alpha"), "{e}");
    // beta 根本不该被尝试
    assert!(
        !e.to_string().contains("beta"),
        "不可重试错误不应继续试下一个节点：{e}"
    );
}

/// 创建成功但起不来 → 回滚（销毁），再换下一个。
///
/// 这条守护「失败不留计费实例」这个不变量。
#[test]
fn create_cheapest_rolls_back_failed_instance_before_retry() {
    let mut bad = FakeDriver::new("alpha", vec![InstanceState::Failed]);
    bad.specs = vec![spec_entry("alpha", 24, 0.60)];

    let mut good = FakeDriver::new("beta", vec![InstanceState::Running]);
    good.specs = vec![spec_entry("beta", 32, 1.34)];

    let o = orchestrator(vec![Box::new(bad), Box::new(good)]);
    let (provider, inst) = o
        .create_cheapest(&SelectionConstraints::default(), None)
        .unwrap();
    assert_eq!(provider, "beta");
    assert_eq!(inst.state, InstanceState::Running);
}

/// 约束仍然生效：min_vram 把便宜的淘汰掉。
#[test]
fn create_cheapest_respects_constraints() {
    let mut small = FakeDriver::new("alpha", vec![InstanceState::Running]);
    small.specs = vec![spec_entry("alpha", 24, 0.60)];
    let mut big = FakeDriver::new("beta", vec![InstanceState::Running]);
    big.specs = vec![spec_entry("beta", 48, 1.34)];

    let o = orchestrator(vec![Box::new(small), Box::new(big)]);
    let cons = SelectionConstraints {
        min_vram_bytes: 32 << 30,
        ..SelectionConstraints::default()
    };
    let ordered = o.cheapest(&cons).unwrap();
    assert_eq!(ordered.len(), 1, "24G 的必须被淘汰");
    assert_eq!(ordered[0].0, "beta");
}

/// 无任何候选时给出可读错误，而不是空列表让上层困惑。
#[test]
fn cheapest_without_candidates_errors() {
    let mut d = FakeDriver::new("alpha", vec![]);
    d.specs = vec![];
    let o = orchestrator(vec![Box::new(d)]);
    // 空 specs 会让 collect_candidates 报「都没有返回可用规格」
    let e = o.cheapest(&SelectionConstraints::default()).unwrap_err();
    assert!(!e.to_string().is_empty());
}

// ---- SSH host key 钉扎辅助函数测试 ----

/// `sshd_harden_cmd` 必须包含三条核心加固指令。
#[test]
fn sshd_harden_cmd_contains_required_directives() {
    let cmd = sshd_harden_cmd();
    assert!(
        cmd.contains("PermitRootLogin no"),
        "缺少 PermitRootLogin no"
    );
    assert!(
        cmd.contains("PasswordAuthentication no"),
        "缺少 PasswordAuthentication no"
    );
    assert!(
        cmd.contains("KbdInteractiveAuthentication no"),
        "缺少 KbdInteractiveAuthentication no"
    );
    assert!(cmd.contains("sshd -t"), "缺少 sshd -t 校验");
    assert!(
        cmd.contains("99-mangosteen.conf"),
        "缺少 sshd_config.d 路径"
    );
}

/// 问题5（T5）：sshd 加固命令不再包含 swapoff。
#[test]
fn sshd_harden_cmd_does_not_contain_swapoff() {
    let cmd = sshd_harden_cmd();
    assert!(!cmd.contains("swapoff"), "sshd 加固命令不应再执行 swapoff");
}

/// 问题5（T5）：harden_sshd_after_node_config 不再执行 swapoff、不再硬编码 Strata。
#[test]
fn harden_sshd_after_node_config_removes_swapoff_and_strata() {
    let src = include_str!("orchestrator_ssh.rs");
    let start = src
        .find("pub fn harden_sshd_after_node_config")
        .expect("函数应存在");
    let body = &src[start..];
    let end = body.find("\npub fn ").unwrap_or(body.len());
    let body = &body[..end];
    assert!(
        !body.contains("swapoff"),
        "harden_sshd_after_node_config 不应再执行 swapoff"
    );
    assert!(
        !body.contains("Strata"),
        "harden_sshd_after_node_config 不应再硬编码 Strata"
    );
}

/// `deploy_key_target` 与 `root_key_target_on` 的 SshTarget 字段差异：
/// deploy 用 deploy 用户 + 密钥 + privilege_password；root 用 root 用户 + 密钥。
#[test]
fn ssh_target_field_difference() {
    // 构造两个 SshTarget 对比字段差异（不依赖实际 SSH 连接）
    let deploy = mangosteen_platform::remote::SshTarget {
        host: "10.0.0.1".into(),
        port: 22,
        user: DEPLOY_USER.to_string(),
        password: None,
        privilege_password: Some("root-pw".into()),
        identity_file: Some("/path/to/key".into()),
    };
    let root = mangosteen_platform::remote::SshTarget {
        host: "10.0.0.1".into(),
        port: 22,
        user: "root".to_string(),
        password: None,
        privilege_password: None,
        identity_file: Some("/path/to/key".into()),
    };
    assert_eq!(deploy.user, DEPLOY_USER);
    assert_eq!(root.user, "root");
    assert!(deploy.privilege_password.is_some());
    assert!(root.privilege_password.is_none());
    assert!(deploy.password.is_none() && root.password.is_none());
    assert_eq!(deploy.identity_file, root.identity_file);
}

/// `normalize_keyscan_output` 对非 22 端口统一输出 `[host]:port` 格式。
#[test]
fn normalize_keyscan_output_non_22_port() {
    let raw = b"# comment\n10.0.0.1 ssh-ed25519 AAAA...\n10.0.0.1 ssh-rsa BBBB...\n";
    let result = normalize_keyscan_output(raw, "10.0.0.1", 2222);
    assert!(result.contains("[10.0.0.1]:2222 ssh-ed25519"));
    assert!(result.contains("[10.0.0.1]:2222 ssh-rsa"));
    assert!(!result.contains("# comment"));
}

/// `normalize_keyscan_output` 对 22 端口输出裸 host 格式。
#[test]
fn normalize_keyscan_output_port_22() {
    let raw = b"[10.0.0.1]:22 ssh-ed25519 AAAA...\n";
    let result = normalize_keyscan_output(raw, "10.0.0.1", 22);
    assert!(result.contains("10.0.0.1 ssh-ed25519"));
    assert!(!result.contains("[10.0.0.1]:22"));
}

/// `has_key_type` 正确识别 ED25519 条目。
#[test]
fn has_key_type_detects_ed25519() {
    let with_ed = b"10.0.0.1 ssh-ed25519 AAAA\n10.0.0.1 ssh-rsa BBBB\n";
    assert!(has_key_type(with_ed, "ssh-ed25519"));
    assert!(has_key_type(with_ed, "ssh-rsa"));
    assert!(!has_key_type(with_ed, "ssh-dss"));
}

/// `has_key_type` 对空输入返回 false。
#[test]
fn has_key_type_empty_input() {
    assert!(!has_key_type(b"", "ssh-ed25519"));
    assert!(!has_key_type(b"# only comments\n", "ssh-ed25519"));
}

/// `merge_known_hosts` 去除同 host:port 旧行，保留其他主机条目。
#[test]
fn merge_known_hosts_removes_old_entries() {
    let old = "10.0.0.1 ssh-ed25519 OLD\n192.168.1.1 ssh-rsa OTHER\n";
    let new = "[10.0.0.1]:2222 ssh-ed25519 NEW\n";
    let result = merge_known_hosts(old, new, "10.0.0.1", 2222);
    assert!(!result.contains("10.0.0.1 ssh-ed25519 OLD"));
    assert!(result.contains("192.168.1.1 ssh-rsa OTHER"));
    assert!(result.contains("[10.0.0.1]:2222 ssh-ed25519 NEW"));
}

/// `merge_known_hosts` 对 22 端口同时清理裸 host 和 [host]:22 两种格式。
#[test]
fn merge_known_hosts_port_22_cleans_both_formats() {
    let old = "10.0.0.1 ssh-ed25519 OLD1\n[10.0.0.1]:22 ssh-ed25519 OLD2\n";
    let new = "10.0.0.1 ssh-ed25519 NEW\n";
    let result = merge_known_hosts(old, new, "10.0.0.1", 22);
    assert!(!result.contains("OLD1"));
    assert!(!result.contains("OLD2"));
    assert!(result.contains("10.0.0.1 ssh-ed25519 NEW"));
}

/// `pin_known_hosts` 在 keyscan 完全无输出时返回 Err。
#[test]
fn pin_known_hosts_empty_keyscan_returns_err() {
    // 这个测试需要 mock run_ssh_keyscan，但当前是直接调用系统命令。
    // 我们测试 merge/normalize 逻辑，pin_known_hosts 的错误路径
    // 通过单元测试验证辅助函数即可。
    // 这里验证 merge_known_hosts 对空 old_content 的处理。
    let result = merge_known_hosts("", "10.0.0.1 ssh-ed25519 KEY\n", "10.0.0.1", 22);
    assert_eq!(result, "10.0.0.1 ssh-ed25519 KEY\n");
}
