//! **编排接缝**：把 provider 的节点供给（SSH target / 实例状态）与 engine
//! 的引擎生命周期（启停 / 探活 / 端口探测）**串联**起来。
//!
//! 2026-12-07 provider/engine 职责归位后（军规五）：provider 与 engine
//! 平级、互不依赖——provider 不再提供带引擎语义的方法。编排层的职责正是
//! 本模块：**先让 provider 解析节点（状态快速通道 + `service_target`），
//! 再让 engine 在节点上执行引擎操作**。上层（lifecycle / provision /
//! gateway）只调用本模块，不直接拼接两段。
//!
//! ```text
//! orchestration（本模块）
//!      ├─ mangosteen_provider::CloudOrchestrator   实例状态 / SSH target
//!      └─ mangosteen_engine::node                  stop_on_port / is_running /
//!                                                  ports_busy / start_service
//! ```

use mangosteen_core::cloud::InstanceState;
use mangosteen_core::config::InferenceEngine;
use mangosteen_core::plan::EngineLaunchConfig;
use mangosteen_core::MnResult;
use mangosteen_provider::orchestrator::CloudOrchestrator;

/// 取远端工作目录（编排配置）。
fn workdir_of(o: &CloudOrchestrator) -> String {
    o.config().remote_workdir.trim_end_matches('/').to_string()
}

/// **停止服务**（指定部署端口）：实例未运行 → 无进程可停（避免对已关机
/// 实例做无谓的 SSH 连接重试，用户实测会假死）；否则按引擎插件多态分发。
///
/// 2026-12-07 自 `CloudOrchestrator::stop_service_on_port_with_engine`
/// 拆分而来：实例状态快速通道走 provider，引擎停止走 engine。
pub fn stop_service_on_port(
    o: &CloudOrchestrator,
    provider: &str,
    instance_id: &str,
    engine_port: u16,
    engine: Option<InferenceEngine>,
) -> MnResult<()> {
    // 快速通道：实例未运行 → 无进程可停（同原 stop_service 语义）
    if let Ok(state) = o.instance_state(provider, instance_id) {
        if state != InstanceState::Running {
            eprintln!("[cloud] 实例 {instance_id} 当前状态 {state}，无需停止服务");
            return Ok(());
        }
    }
    let target = o.service_target(provider, instance_id)?;
    let workdir = workdir_of(o);
    let result = mangosteen_engine::node::stop_on_port(&target, &workdir, engine, engine_port);
    match &result {
        Ok(()) => eprintln!(
            "[cloud] ✓ 实例 {instance_id} 端口 {engine_port} 的推理进程已停止（不影响同节点其它模型）"
        ),
        Err(e) => eprintln!("[cloud] ⚠ 实例 {instance_id} 停止服务失败：{e}"),
    }
    result
}

/// 检查远端**引擎端口集合**的占用情况（stop 关闭实例的判据）。
///
/// 返回**被占用**的端口列表（空 = 全部空闲，可关机）。实例未运行 →
/// 返回空（关机状态下无端口占用，可直接关机）。
///
/// 2026-12-07 自 `CloudOrchestrator::engine_ports_busy` 拆分而来。
pub fn engine_ports_busy(
    o: &CloudOrchestrator,
    provider: &str,
    instance_id: &str,
    ports: &[u16],
) -> MnResult<Vec<u16>> {
    if ports.is_empty() {
        return Ok(Vec::new());
    }
    // 快速通道：实例不在运行 → 无端口占用
    if let Ok(state) = o.instance_state(provider, instance_id) {
        if state != InstanceState::Running {
            return Ok(Vec::new());
        }
    }
    let target = o.service_target(provider, instance_id)?;
    mangosteen_engine::node::ports_busy(&target, ports)
}

/// 检查指定端口的推理服务是否在运行（引擎感知探活）。
///
/// 2026-12-07 自 `CloudOrchestrator::is_service_running_with_engine`
/// 拆分而来。
pub fn is_service_running(
    o: &CloudOrchestrator,
    provider: &str,
    instance_id: &str,
    engine_port: u16,
    engine: Option<InferenceEngine>,
) -> MnResult<bool> {
    let target = o.service_target(provider, instance_id)?;
    let workdir = workdir_of(o);
    mangosteen_engine::node::is_running(&target, &workdir, engine, engine_port)
}

/// **启动服务**：在已有实例上重新拉起推理引擎。
///
/// 权重与二进制都已在远端（供给时传过/装过），所以这里只需一条启动命令。
/// 启动后等 `/health` 由调用方负责——本函数只保证进程活着。
///
/// 2026-12-07 自 `CloudOrchestrator::start_service` 拆分而来
/// （原方法的 `plan` 参数未被使用，已去掉）。
pub fn start_service(
    o: &CloudOrchestrator,
    provider: &str,
    instance_id: &str,
    launch: &EngineLaunchConfig,
) -> MnResult<()> {
    let target = o.service_target(provider, instance_id)?;
    let workdir = workdir_of(o);
    mangosteen_engine::node::start_service(&target, &workdir, launch)
}

/// 引擎包幂等预下载钩子（注入 [`mangosteen_provider::OrchestratorConfig`]）。
///
/// 2026-12-07 provider/engine 职责归位：provider 引导链（bootstrap 4d-4）
/// 的引擎包预下载是引擎执行职责，但 provider 不依赖 engine crate——
/// 编排层（本模块）持有 engine 依赖，提供本构造器把
/// `engine::node::ensure_engine_binary` 注入 provider 的引导链。
///
/// 调用时机：provider 引导 deploy 用户成功后（幂等——已安装则插件内部
/// 短路秒回）；失败仅告警，node-config 阶段会以 deploy 身份重试。
pub fn engine_pre_download_hook(
    llama_server_url: String,
    github_proxy: String,
    llama_server_sha256: String,
    vllm_venv_snapshot_base_url: Option<String>,
) -> mangosteen_provider::orchestrator::EnginePreDownloadHook {
    std::sync::Arc::new(move |target, workdir, engine, gpu_model| {
        mangosteen_engine::node::ensure_engine_binary(mangosteen_engine::EngineInstallParams {
            target,
            workdir,
            engine,
            engine_url: Some(llama_server_url.as_str()),
            github_proxy: &github_proxy,
            sha256: Some(&llama_server_sha256),
            gpu_model,
            venv_snapshot_url: vllm_venv_snapshot_base_url.as_deref(),
            extra_args: None,
        })
    })
}
