//! llama.cpp 引擎插件 trait 实现与活跃度探针。
//!
//! 从 `llama_cpp.rs` 拆出，遵守军规十一单文件行数上限；
//! 引擎专属差异留在引擎插件层（军规二 / 军规三）。

use mangosteen_core::engine_catalog::EngineDescriptor;
use mangosteen_core::monitor::ActivityState;
use mangosteen_core::plan::{EngineLaunchConfig, LocalPlan};
use mangosteen_core::MnResult;

use crate::llama_cpp::{
    ensure_llama_server_from_archive, llama_cpp_args, llama_server_running_on_port,
    llama_server_start_diagnostics, start_llama_server_with_key, stop_llama_server,
    stop_llama_server_on_port, LlamaCppEngine,
};
use crate::plugin::{EngineDownloadParams, EnginePlugin, ReadyProbe};
use crate::remote::{self, SshTarget};

/// llama.cpp 引擎插件实现（自 `plugin.rs` 迁入，与 `strata.rs` 对称）。
///
/// 引擎专属的启动参数、远端进程管理、健康检查、TLS 证书探测与
/// 闲置止损活跃度探针全部由本 impl 承载；`plugin.rs` 只保留 trait 定义
/// 与注册表——新增引擎 = 新增一个 `impl EnginePlugin` + 注册表加一行。
impl EnginePlugin for LlamaCppEngine {
    fn descriptor(&self) -> &'static EngineDescriptor {
        &crate::descriptors::LLAMA_CPP_DESCRIPTOR
    }

    fn launch_config(&self, plan: &LocalPlan, bind_host: &str, port: u16) -> EngineLaunchConfig {
        EngineLaunchConfig {
            args: llama_cpp_args(plan, bind_host, port),
            // API Key 由编排层按任务生成后填充（safety 分支，改动点 2）；
            // 引擎插件不感知密钥内容，只透传启动参数。
            api_key: None,
        }
    }

    /// llama.cpp 就绪探测：恒启用 TLS（llama-server --ssl-*），
    /// 证书 CN=llama-server，需 --resolve 映射到 127.0.0.1。
    /// 有本地钉扎证书时 --cacert 强校验，否则 --insecure。
    fn probe_ready(
        &self,
        bind_host: &str,
        port: u16,
        tls_on: bool,
        model_size_bytes: u64,
        api_key: Option<&str>,
    ) -> ReadyProbe {
        let _ = tls_on; // llama.cpp 恒启用 TLS，忽略 tls_on 参数
        let _ = bind_host; // 远端探测固定走 127.0.0.1（引擎本机回环）
        let caps = self.capabilities();
        // llama-server 证书 CN 是 llama-server，需要 --resolve 映射
        let url_host = "llama-server";
        let scheme = "https";
        let url = format!("{}://{}:{}{}", scheme, url_host, port, caps.health_path);
        // 构造完整的 curl 探测命令模板
        let insecure_flag = "--insecure"; // llama.cpp 自签证书，始终 --insecure
        let resolve_arg = format!("--resolve {}:{}:127.0.0.1", url_host, port);
        let bearer_flag = api_key
            .map(|k| format!("-H 'Authorization: Bearer {}'", k))
            .unwrap_or_default();
        // 统一 platform curl 前缀（含 --max-redirs 0，防 Bearer 头随跳转泄露）。
        let command_template = format!(
            "{} {} >/dev/null 2>&1 && echo ready || echo not_ready",
            mangosteen_platform::curl::shell_prefix(
                &[insecure_flag, resolve_arg.as_str(), bearer_flag.as_str()],
                3
            ),
            url
        );
        // 本地隧道健康检查 URL：固定回环 127.0.0.1（隧道入口），
        // scheme 恒 https（llama.cpp 恒启用 TLS）。
        // 注意：不能用证书 CN `llama-server`——本地无该主机名解析，
        // 且 `http_with_key` 对 https 统一 --insecure，回环即可。
        let local_url = format!("https://127.0.0.1:{}{}", port, caps.health_path);
        ReadyProbe {
            command_template,
            url: local_url,
            ready_budget_secs: self.ready_budget_secs(model_size_bytes),
            needs_api_key: api_key.is_some(),
        }
    }

    fn precheck(&self) -> MnResult<()> {
        // 只做定位，不跑 `--version`（本机实测 20~30 秒，不能进请求路径）
        self.locate().map(|_| ())
    }

    /// llama.cpp：下载发行包到 `{workdir}/bin/`（幂等）。
    ///
    /// GPU 感知：P40/V100S 等老卡回落旧版 llama.cpp 包（CUDA 13.2 包不兼容）。
    /// 无 URL 或代理信息时退回「PATH / 镜像自带」探测（历史行为）。
    fn download_engine(&self, p: EngineDownloadParams<'_>) -> MnResult<Option<String>> {
        let target = p.target;
        let workdir = p.workdir;
        let url = p.url;
        let github_proxy = p.github_proxy;
        let sha256 = p.sha256;
        let gpu_model = p.gpu_model;
        // GPU 感知：P40/V100S 等老卡回落旧版 llama.cpp 包（CUDA 13.2 包不兼容）。
        // 编排层不再做 is_legacy_gpu 判断，由引擎插件自行决定。
        let (download_url, download_sha256) = match gpu_model
            .filter(|m| !m.trim().is_empty())
            .map(mangosteen_core::config::is_legacy_gpu)
            .unwrap_or(false)
        {
            true => (
                Some(mangosteen_core::config::LLAMA_SERVER_URL_LEGACY_GPU),
                mangosteen_core::config::LLAMA_SERVER_SHA256_LEGACY_GPU,
            ),
            false => (url, sha256),
        };
        let download_url = download_url.filter(|u| !u.trim().is_empty());
        // 已存在、可执行且传递依赖全部可解析 → 直接复用（幂等）。
        // 注意：`ldd` 遇到 "not found" 时退出码仍为 0，必须检查输出；
        // 实测 V100S 上 11-28 混装残留的 libllama-server-impl.so 缺
        // libcudart.so.13，仅靠 `ldd >/dev/null` 会一直复用坏二进制。
        let bin = format!("{}/bin/llama-server", workdir.trim_end_matches('/'));
        let probe = remote::ssh_exec(
            target,
            &format!(
                "if [ -x {bin} ] && ! ldd {bin} 2>&1 | grep -q 'not found'; then echo ok; else echo missing; fi"
            ),
            60,
        )?;
        if probe.trim() == "ok" {
            return Ok(Some(bin));
        }
        match download_url {
            Some(url) => {
                ensure_llama_server_from_archive(
                    target,
                    workdir,
                    url,
                    github_proxy,
                    download_sha256,
                )?;
                Ok(Some(bin))
            }
            // 无 URL：沿用镜像/系统 PATH 里的 llama-server（历史行为）
            None => Ok(None),
        }
    }

    fn start(
        &self,
        target: &SshTarget,
        workdir: &str,
        launch: &EngineLaunchConfig,
    ) -> MnResult<()> {
        let bin = format!("{}/bin/llama-server", workdir.trim_end_matches('/'));
        start_llama_server_with_key(
            target,
            &bin,
            &launch.args,
            workdir,
            launch.api_key.as_deref(),
        )
    }

    /// 活跃度探针：经本地隧道读 `/slots`，任一 slot 正在推理即 Busy。
    ///
    /// 覆盖用户直连 `127.0.0.1:<本地端口>/v1` 绕过网关的观测盲区；
    /// 同时兼容 P1 TLS 自签隧道，避免 SSH 探活抖动导致软回收长期观望。
    fn probe_activity(
        &self,
        host: &str,
        local_port: u16,
        api_key: Option<&str>,
        tls: bool,
    ) -> ActivityState {
        let Some((status, body)) = mangosteen_platform::process::http_get_local(
            mangosteen_platform::process::HttpGetLocalParams {
                host,
                port: local_port,
                path: "/slots",
                token: api_key.unwrap_or(""),
                per_op: std::time::Duration::from_secs(2),
                max_bytes: 256 * 1024,
                tls,
            },
        ) else {
            return ActivityState::Unknown;
        };
        if status != 200 {
            return ActivityState::Unknown;
        }
        slots_activity(&body)
    }

    fn stop(&self, target: &SshTarget, workdir: &str) -> MnResult<()> {
        stop_llama_server(target, workdir)
    }

    fn stop_on_port(&self, target: &SshTarget, workdir: &str, port: u16) -> MnResult<()> {
        stop_llama_server_on_port(target, workdir, Some(port))
    }

    fn start_diagnostics(&self, target: &SshTarget, workdir: &str, port: u16) -> MnResult<String> {
        llama_server_start_diagnostics(target, workdir, port)
    }

    fn is_running(&self, target: &SshTarget, workdir: &str, port: u16) -> MnResult<bool> {
        llama_server_running_on_port(target, workdir, port)
    }

    fn tls_ready(&self, target: &SshTarget, workdir: &str) -> bool {
        let key = format!("{workdir}/tls/server.key");
        let crt = format!("{workdir}/tls/server.crt");
        let check = format!("test -f {crt} && test -f {key} && echo yes || echo no");
        remote::ssh_exec(target, &check, 15)
            .map(|o| o.trim() == "yes")
            .unwrap_or(false)
    }
}

/// 解析 llama-server `/slots` 响应，返回三态活跃度。
fn slots_activity(body: &str) -> ActivityState {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(body) else {
        return ActivityState::Unknown;
    };
    let Some(slots) = value
        .as_array()
        .or_else(|| value.get("slots").and_then(|s| s.as_array()))
    else {
        return ActivityState::Unknown;
    };
    if slots.is_empty() {
        return ActivityState::Unknown;
    }
    for slot in slots {
        if slot.get("is_processing").and_then(|v| v.as_bool()) == Some(true)
            || slot.get("state").and_then(|v| v.as_str()) == Some("busy")
        {
            return ActivityState::Busy;
        }
    }
    ActivityState::Idle
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slots_activity_distinguishes_busy_idle_unknown() {
        assert_eq!(
            slots_activity(r#"[{"is_processing":false},{"is_processing":false}]"#),
            ActivityState::Idle
        );
        assert_eq!(
            slots_activity(r#"[{"is_processing":false},{"is_processing":true}]"#),
            ActivityState::Busy
        );
        assert_eq!(
            slots_activity(r#"{"slots":[{"state":"busy"}]}"#),
            ActivityState::Busy
        );
        assert_eq!(slots_activity(r#"[]"#), ActivityState::Unknown);
        assert_eq!(slots_activity(r#"not json"#), ActivityState::Unknown);
    }
}
