//! 云端/远端节点部署：设备配置阶段（建资源）与启动模型阶段（拉引擎）。
//!
//! 归属：第三层 · 编排调度核心（部署编排子模块）。
//!
//! ## 为什么分两段
//!
//! 产品要求「节点选好后先完成设备初始化配置，再启动推理引擎」。两段各自
//! 有独立的失败语义：
//!
//! | 阶段 | 做什么 | 失败时 |
//! |------|--------|--------|
//! | 设备配置 | 建实例（或连已有设备）→ 准备二进制 → 远端下载模型 → 建隧道 | 云厂商实例销毁；自建设备只停进程 |
//! | 启动模型 | SSH 拉起 `llama-server` → 经隧道探 `/health` | 同上，且台账标 `Failed` |
//!
//! 拆开之后，用户能在界面上看到「设备已就绪（IP/端口/用户）」再看到
//! 「推理进程已就绪」，而不是一个漫长的黑盒等待。

use super::*;
use crate::progress::{stage_done, stage_done_warn, stage_enter, stage_fail, DeployStage};
use mangosteen_engine::remote::SshTarget;
use std::process::Command;

use crate::deployment::DeviceTarget;
use crate::perf::DeployPerfTrace;
use mangosteen_core::privacy::{redact_error, redact_ip, redact_node, redact_ssh};

// 以下参数对象把部署阶段原本 6~7 个位置参数收敛为单个具名契约
// （军规十一 C12：函数入参 ≤ 5）。各 impl 子模块通过 `use super::*`
// 取用，deploy.rs 经 `cloud::XxxParams` 构造，避免调用点出现
// 「两个 &str / 两个 u16 谁是哪一个」的顺序误用。

/// [`Orchestrator::prepare_cloud`] 的参数对象。
pub(crate) struct PrepareCloudParams<'a> {
    pub evaluated: &'a Evaluated,
    pub cloud_plan: mangosteen_core::plan::CloudPlan,
    pub trail: Vec<String>,
    pub why_cloud: &'a str,
    pub device: Option<DeviceTarget>,
    pub config_template_text: Option<&'a str>,
    pub sink: crate::progress::ProgressSink<'a>,
}

/// [`Orchestrator::download_all_node_models`] 的参数对象。
pub(crate) struct DownloadAllNodeModelsParams<'a> {
    pub id: &'a str,
    pub ssh: &'a SshTarget,
    pub workdir: &'a str,
    pub cloud_plan: &'a mut mangosteen_core::plan::CloudPlan,
    pub progress: &'a (dyn Fn(u64, Option<u64>) + Send + Sync),
    pub sink: crate::progress::ProgressSink<'a>,
}

/// [`Orchestrator::prepare_device_node`] 的参数对象。
pub(crate) struct PrepareDeviceNodeParams<'a> {
    pub id: &'a str,
    pub plan: mangosteen_core::plan::DeploymentPlan,
    pub device: DeviceTarget,
    pub progress: &'a (dyn Fn(u64, Option<u64>) + Send + Sync),
    pub config_template_text: Option<&'a str>,
    pub sink: crate::progress::ProgressSink<'a>,
}

/// [`Orchestrator::prepare_vendor_node`] 的参数对象。
pub(crate) struct PrepareVendorNodeParams<'a> {
    pub id: &'a str,
    pub plan: mangosteen_core::plan::DeploymentPlan,
    pub progress: &'a (dyn Fn(u64, Option<u64>) + Send + Sync),
    pub why_cloud: &'a str,
    pub config_template_text: Option<&'a str>,
    pub sink: crate::progress::ProgressSink<'a>,
}

mod provision_commit;
mod provision_core;
mod provision_download;
mod provision_shared_model;

/// 生成任务级 API Key（safety 分支，改动点 2）——自由函数版。
///
/// 供 `scheduler` 在构建部署计划时调用（`CloudPlan::api_key` 定钥）。
/// 逻辑与 [`Orchestrator::generate_api_key`] 相同：openssl 优先、
/// `/dev/urandom` 兜底、极端环境降级混合并打 safety-warn。
pub(crate) fn generate_api_key_pub() -> String {
    fn urandom_hex(n: usize) -> Option<String> {
        use std::io::Read as _;
        let mut f = std::fs::File::open("/dev/urandom").ok()?;
        let mut buf = vec![0u8; n];
        f.read_exact(&mut buf).ok()?;
        Some(buf.iter().map(|b| format!("{b:02x}")).collect())
    }
    if let Ok(out) = Command::new("openssl")
        .args(["rand", "-hex", "32"])
        .output()
    {
        if out.status.success() {
            let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if s.len() == 64 && s.chars().all(|c| c.is_ascii_hexdigit()) {
                return s;
            }
        }
    }
    urandom_hex(32).unwrap_or_else(|| {
        // 最后兜底：时间 + pid 混合（仅当 openssl 与 /dev/urandom 均不可用的
        // 极端环境；安全性弱于 CSPRNG，触发时打日志提醒）
        eprintln!("[safety-warn] openssl 与 /dev/urandom 均不可用，API Key 熵降级");
        format!(
            "{:016x}{:016x}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos() as u64)
                .unwrap_or(0),
            std::process::id() as u64
        )
    })
}

/// 把 GPU 档位解析结果落到云端方案（纯逻辑，便于回归）。
///
/// 所有引擎插件都以 `LocalPlan.context_size` 为上下文唯一真源——`extra_args`
/// 里的 `--context` / `--max-model-len` 在插件层一律被剥离后重新注入。
/// `spec` 已由 `apply_gpu_profile` 产出，其 `context` 恒等于模型模板声明值
/// （GPU 档位不覆盖，与 `mangosteen models show` 输出一致）。
/// 用户显式 `--context` 时保留调度层已设好的值（由 `context_explicit` 标记）。
fn apply_gpu_profile_to_plan(
    cloud_plan: &mut mangosteen_core::plan::CloudPlan,
    spec: &mangosteen_models::ModelDeploySpec,
) {
    if !cloud_plan.context_explicit {
        eprintln!(
            "[gpu-profile]   context: 以模板为准 {}（档位不覆盖）",
            spec.context
        );
        cloud_plan.engine.context_size = spec.context;
    } else {
        eprintln!(
            "[gpu-profile]   context: 用户显式 {}，档位 {} 不覆盖",
            cloud_plan.engine.context_size, spec.context
        );
    }
    cloud_plan.engine.batch_size = spec.batch;
    cloud_plan.engine.gpu_layers = spec.gpu_layers;
    cloud_plan.engine.kv_cache_type_k = crate::template_plan::parse_kv_cache(&spec.cache_k);
    cloud_plan.engine.kv_cache_type_v = crate::template_plan::parse_kv_cache(&spec.cache_v);
    cloud_plan.engine.flash_attention = spec.flash_attn;
    cloud_plan.engine.extra_args = spec.extra_args.clone();
}

#[cfg(test)]
#[path = "provision_tests.rs"]
mod gpu_profile_plan_tests;

#[cfg(test)]
#[path = "provision_rollback_tests.rs"]
mod safety_key_tests;
