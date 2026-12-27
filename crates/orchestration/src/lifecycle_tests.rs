use super::*;

/// 实例占用视图构造（字段与台账投影一致）。
fn iref(id: &str, provider: &str, instance_id: &str, status: &str) -> InstanceRef {
    InstanceRef {
        id: id.into(),
        provider: provider.into(),
        instance_id: instance_id.into(),
        status: status.into(),
    }
}

/// 实测踩坑场景：qwen2.5-0.5b 与 qwen3.8-27b 共享同一台 V100S。
/// stop 其中一个时，另一个必须被识别为「共享部署」。
#[test]
fn shared_instance_detected() {
    let records = vec![
        iref("dep-a", "compshare", "uhost-1", "stopped"),
        iref("dep-b", "compshare", "uhost-1", "ready"),
        iref("dep-c", "compshare", "uhost-2", "ready"),
    ];
    let others = filter_other_deployments_on_instance(&records, "compshare", "uhost-1", "dep-a");
    assert_eq!(others.len(), 1, "同实例其他部署应被识别：{others:?}");
    assert_eq!(others[0].0, "dep-b");
    assert_eq!(others[0].1, "ready");
}

/// 终态（Stopped/Destroyed）不占实例，不算共享。
#[test]
fn terminal_status_not_counted() {
    let records = vec![
        iref("dep-a", "compshare", "uhost-1", "ready"),
        iref("dep-b", "compshare", "uhost-1", "stopped"),
        iref("dep-c", "compshare", "uhost-1", "destroyed"),
    ];
    let others = filter_other_deployments_on_instance(&records, "compshare", "uhost-1", "dep-a");
    assert!(others.is_empty(), "终态不应算共享：{others:?}");
}

/// Failed/Provisioning 等非终态仍占实例（可能重试/恢复），必须算共享。
#[test]
fn failed_and_provisioning_count_as_shared() {
    let records = vec![
        iref("dep-a", "compshare", "uhost-1", "ready"),
        iref("dep-b", "compshare", "uhost-1", "failed"),
        iref("dep-c", "compshare", "uhost-1", "provisioning"),
    ];
    let others = filter_other_deployments_on_instance(&records, "compshare", "uhost-1", "dep-a");
    assert_eq!(others.len(), 2, "非终态应算共享：{others:?}");
}

/// 空 instance_id（origin 非云端且 cloud 也为空）不会误匹配真实实例。
#[test]
fn empty_instance_id_not_matched() {
    let records = vec![iref("dep-b", "compshare", "", "ready")];
    let others = filter_other_deployments_on_instance(&records, "compshare", "uhost-1", "dep-a");
    assert!(others.is_empty(), "空实例号不应命中：{others:?}");
}

// ===== 卸载节点状态预判（2026-12-05）：node_is_running 看护测试 =====

use mangosteen_core::cloud::{
    AvailableSpec, DriverCapabilities, DriverRegistry, GpuSpec, Instance, InstanceSpec,
    InstanceState, NetworkEndpoint, ProviderDriver,
};
use mangosteen_core::estimate::{Assessment, KvCacheType, Placement, ResourceRequirement};
use mangosteen_core::hardware::{HardwareProfile, HostProfile};
use mangosteen_core::model::{ModelSpec, Quantization};
use mangosteen_core::models::ModelStore;
use mangosteen_core::plan::ComputeOrigin;
use mangosteen_core::plan::{CloudPlan, DeploymentPlan, LocalPlan};
use mangosteen_core::policy::{NodeSelector, ScoreWeights};
use mangosteen_core::state::StateStore;
use mangosteen_core::MnResult;
use mangosteen_engine::EngineBuildContext;
use mangosteen_platform::guard::AccessGuard;
use mangosteen_provider::net::TunnelManager;
use mangosteen_provider::orchestrator::{CloudOrchestrator, OrchestratorConfig};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// 云 API 明确状态 → 节点是否仍在运行的纯判定（表驱动）。
///
/// 仅 `Running` 为 true（走 SSH 停进程）；其余状态均为 false（已关闭/
/// 未启动，卸载时短路远端 SSH，只做本地清理）。
#[test]
fn state_means_running_only_for_running() {
    use mangosteen_core::cloud::InstanceState::*;
    assert!(
        Orchestrator::state_means_running(Running),
        "Running 应走 SSH"
    );
    for s in [
        Pending, Creating, Created, Starting, Stopping, Stopped, Destroyed,
    ] {
        assert!(
            !Orchestrator::state_means_running(s),
            "{s:?} 已关闭/未启动，应短路 SSH"
        );
    }
}

/// 可编排的 mock 驱动：describe 返回可配置状态或错误，并记录调用次数。
struct MockDriver {
    name: String,
    describe_result: Mutex<Option<Result<InstanceState, mangosteen_core::MnError>>>,
    describe_calls: Arc<AtomicU64>,
}

impl MockDriver {
    fn new(name: &str, result: Result<InstanceState, mangosteen_core::MnError>) -> Self {
        Self {
            name: name.into(),
            describe_result: Mutex::new(Some(result)),
            describe_calls: Arc::new(AtomicU64::new(0)),
        }
    }
}

fn make_instance(id: &str, state: InstanceState) -> Instance {
    Instance {
        id: id.into(),
        provider: "mock".into(),
        state,
        spec: InstanceSpec {
            gpu: GpuSpec {
                model: "RTX 4090".into(),
                count: 1,
                vram_bytes: 24 << 30,
            },
            cpu_cores: 8,
            memory_bytes: 32 << 30,
            disk_bytes: 50 << 30,
            image: "cuda".into(),
        },
        network: NetworkEndpoint {
            ssh_host: Some("1.2.3.4".into()),
            ssh_port: Some(23),
            inference_host: None,
            inference_port: None,
            public_url: None,
            ssh_password: None,
            ssh_login_command: None,
        },
        created_at: 0,
        price: None,
        display_name: None,
    }
}

impl ProviderDriver for MockDriver {
    fn name(&self) -> &str {
        &self.name
    }
    fn display_name(&self) -> &str {
        &self.name
    }
    fn capabilities(&self) -> DriverCapabilities {
        DriverCapabilities::default()
    }
    fn list_available_specs(&self) -> MnResult<Vec<AvailableSpec>> {
        Ok(vec![])
    }
    fn create(&self, _spec_id: &str, _name: Option<&str>) -> MnResult<Instance> {
        unreachable!("create 不应被调用")
    }
    fn start(&self, _id: &str) -> MnResult<Instance> {
        unreachable!("start 不应被调用")
    }
    fn stop(&self, _id: &str) -> MnResult<Instance> {
        unreachable!("stop 不应被调用")
    }
    fn destroy(&self, _id: &str) -> MnResult<()> {
        unreachable!("destroy 不应被调用")
    }
    fn describe(&self, id: &str) -> MnResult<Instance> {
        self.describe_calls.fetch_add(1, Ordering::Relaxed);
        match self.describe_result.lock().unwrap().take() {
            Some(Ok(s)) => Ok(make_instance(id, s)),
            Some(Err(e)) => Err(e),
            None => Ok(make_instance(id, InstanceState::Running)),
        }
    }
    fn list(&self) -> MnResult<Vec<Instance>> {
        Ok(vec![])
    }
}

/// 构造仅关心 node_is_running 的云端部署记录。
fn cloud_record(
    provider: &str,
    instance_id: &str,
    device_id: Option<&str>,
) -> mangosteen_core::state::DeploymentRecord {
    let spec = ModelSpec {
        name: "qwen".into(),
        alias: None,
        params_b: 0.5,
        quant: Quantization::Q4KM,
        n_layers: 24,
        n_heads: 14,
        n_kv_heads: 2,
        embedding_dim: 896,
        vocab_size: 151_936,
        native_context: 32_768,
        file_size_bytes: 491_400_032,
    };
    let assessment = Assessment {
        placement: Placement::FullGpu,
        requirement: ResourceRequirement {
            weights_bytes: 400 << 20,
            kv_cache_bytes: 100 << 20,
            compute_buffer_bytes: 64 << 20,
            runtime_overhead_bytes: 200 << 20,
        },
        context_len: 8192,
        kv_cache: KvCacheType::F16,
        quant: Quantization::Q4KM,
        threads: 4,
        batch_size: 512,
        accelerator_budget_bytes: 24 << 30,
        host_budget_bytes: 48 << 30,
        warnings: vec![],
    };
    let engine = LocalPlan::from_assessment(
        &spec,
        "/root/mangosteen/models/qwen.gguf".to_string(),
        &assessment,
        8080,
    );
    let plan = DeploymentPlan {
        id: "dep-test".into(),
        model: spec,
        origin: ComputeOrigin::Cloud {
            provider: provider.to_string(),
            instance_id: instance_id.to_string(),
        },
        cloud: Some(CloudPlan {
            provider: provider.to_string(),
            gpu_model: "RTX 4090".to_string(),
            gpu_count: 1,
            vram_bytes_per_gpu: 24 << 30,
            cpu_cores: 8,
            memory_bytes: 32 << 30,
            disk_bytes: 50 << 30,
            image: "cuda128".to_string(),
            model_path: "/root/mangosteen/models/qwen.gguf".to_string(),
            engine_port: 8080,
            mmproj_path: None,
            draft_model_path: None,
            api_key: None,
            auxiliary_downloads: Vec::new(),
            local_port: 0,
            engine,
            context_explicit: false,
            max_price_per_hour: None,
            download_url: Some("https://example.com/qwen.gguf".to_string()),
            download_bytes: Some(491_400_032),
            download_sha256: None,
            tls: false,
            tls_cert_path: None,
            remote_model: None,
            node_ip: None,
            requested_spec_id: None,
            requested_image_id: None,
            requested_disk_size_gb: None,
            requested_gpu_model: None,
            node_ssh_port: None,
            node_ssh_user: None,
            device_id: device_id.map(|d| d.to_string()),
            reuse_instance_id: None,
            reuse_provider: None,
            search_candidates: None,
            engine_name: None,
            engine_download_url: None,
        }),
        assessment,
        created_at: 1_700_000_000,
        fallback_trail: vec![],
    };
    let mut r = mangosteen_core::state::DeploymentRecord::from_plan(plan);
    r.status = DeploymentStatus::Ready;
    r.updated_at = 1_700_000_000;
    r
}

/// 构造带 mock 驱动的编排器（临时台账，不触真实文件系统业务路径）。
///
/// 返回 `(编排器, describe 调用计数)`：driver 已 move 进 registry，
/// 用 Arc 共享计数句柄供断言。
fn test_orchestrator(driver: MockDriver) -> (Orchestrator, Arc<AtomicU64>) {
    let calls = driver.calls_handle();
    let config: mangosteen_core::config::Config = serde_json::from_str("{}").unwrap();
    let assessor = crate::assess::Assessor::new(HardwareProfile {
        os: "linux".into(),
        arch: "x86_64".into(),
        host: HostProfile {
            total_memory_bytes: 48 << 30,
            available_memory_bytes: 32 << 30,
            physical_cores: 8,
            logical_cores: 16,
            cpu_model: "test".into(),
        },
        accelerators: vec![],
    });
    let engine = EngineBuildContext::default();
    let mut reg = DriverRegistry::new();
    reg.register(Box::new(driver));
    let selector = NodeSelector::with_weights(ScoreWeights::default()).unwrap();
    let tunnels = TunnelManager::new(30500, 30510, "/nonexistent/ssh", None).unwrap();
    let orch_cfg = OrchestratorConfig {
        engine_pre_download: Some(crate::engine_ops::engine_pre_download_hook(
            String::new(),
            String::new(),
            String::new(),
            None,
        )),
        ..OrchestratorConfig::default()
    };
    let cloud = CloudOrchestrator::new(reg, selector, tunnels, orch_cfg);
    let tmp = std::env::temp_dir().join(format!(
        "mangosteen-node-test-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let state = StateStore::new(tmp.join("state.json"));
    let models = ModelStore::new(
        tmp.join("models.json"),
        AccessGuard::new(vec![], u64::MAX),
        false,
    );
    let orch = Orchestrator::new(OrchestratorNewParams {
        config,
        assessor,
        engine_ctx: engine,
        cloud: Some(cloud),
        state,
        models,
    })
    .unwrap();
    (orch, calls)
}

impl MockDriver {
    /// describe 调用计数的共享句柄（driver move 后仍可读）。
    fn calls_handle(&self) -> Arc<AtomicU64> {
        self.describe_calls.clone()
    }
}

/// 实例 Running：node_is_running=true（走 SSH 停进程），describe 被调用。
#[test]
fn node_running_true_for_running_instance() {
    let driver = MockDriver::new("mock", Ok(InstanceState::Running));
    let (orch, calls) = test_orchestrator(driver);
    let rec = cloud_record("mock", "i-1", None);
    assert!(orch.node_is_running(&rec), "Running 应走 SSH");
    assert_eq!(calls.load(Ordering::Relaxed), 1, "describe 应被调用一次");
}

/// 实例 Stopped：node_is_running=false（短路 SSH），describe 被调用。
#[test]
fn node_not_running_for_stopped_instance() {
    let driver = MockDriver::new("mock", Ok(InstanceState::Stopped));
    let (orch, calls) = test_orchestrator(driver);
    let rec = cloud_record("mock", "i-1", None);
    assert!(!orch.node_is_running(&rec), "Stopped 应短路 SSH");
    assert_eq!(calls.load(Ordering::Relaxed), 1, "describe 应被调用一次");
}

/// describe 查询失败：保守 true（走 SSH，由原有错误处理兜底）。
#[test]
fn node_running_true_when_describe_fails() {
    let driver = MockDriver::new(
        "mock",
        Err(mangosteen_core::MnError::Provider {
            provider: "mock".into(),
            code: "boom".into(),
            message: "查询失败".into(),
        }),
    );
    let (orch, _drv) = test_orchestrator(driver);
    let rec = cloud_record("mock", "i-1", None);
    assert!(orch.node_is_running(&rec), "查询失败应保守视为运行中");
}

/// driver 未注册：保守 true（走 SSH）。
#[test]
fn node_running_true_when_driver_missing() {
    let driver = MockDriver::new("other", Ok(InstanceState::Stopped));
    let (orch, _drv) = test_orchestrator(driver);
    let rec = cloud_record("mock", "i-1", None);
    assert!(orch.node_is_running(&rec), "无 driver 应保守视为运行中");
}

/// 自定义节点（device_id 非空）：保守 true，且不调用 describe。
#[test]
fn node_running_true_for_custom_device_without_describe() {
    let driver = MockDriver::new("mock", Ok(InstanceState::Stopped));
    let (orch, calls) = test_orchestrator(driver);
    let rec = cloud_record("mock", "i-1", Some("dev-1"));
    assert!(orch.node_is_running(&rec), "自定义节点应保守视为运行中");
    assert_eq!(
        calls.load(Ordering::Relaxed),
        0,
        "自定义节点不应调用 describe"
    );
}

/// provider 为空：保守 true，且不调用 describe。
#[test]
fn node_running_true_when_provider_empty() {
    let driver = MockDriver::new("mock", Ok(InstanceState::Stopped));
    let (orch, calls) = test_orchestrator(driver);
    let rec = cloud_record("", "i-1", None);
    assert!(orch.node_is_running(&rec), "provider 空应保守视为运行中");
    assert_eq!(
        calls.load(Ordering::Relaxed),
        0,
        "provider 空不应调用 describe"
    );
}

/// instance_id 为空：保守 true，且不调用 describe。
#[test]
fn node_running_true_when_instance_id_empty() {
    let driver = MockDriver::new("mock", Ok(InstanceState::Stopped));
    let (orch, calls) = test_orchestrator(driver);
    let rec = cloud_record("mock", "", None);
    assert!(orch.node_is_running(&rec), "instance_id 空应保守视为运行中");
    assert_eq!(
        calls.load(Ordering::Relaxed),
        0,
        "instance_id 空不应调用 describe"
    );
}
