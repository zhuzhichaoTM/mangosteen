//! audio-service 引擎插件（OpenAI 兼容 ASR / TTS · 一键复刻运行时）。
//!
//! 归属：**算力执行层 · 引擎插件**（军规二 · 新增引擎标准动作）。
//!
//! 与 speaches（原 faster-whisper-server）/ CosyVoice3-API 对齐 OpenAI 兼容契约：
//! `/v1/audio/transcriptions`、`/v1/audio/translations`、`/v1/audio/speech`。
//! 运行时代码与冻结依赖由 `scripts/one-click-media/audio-runtime` 生成的
//! `audio-runtime/deploy-bundle.tar.gz` 编译期内嵌，经 SSH stdin 上传 + SHA256
//! 强校验 + 幂等 `install.sh` 落位；权重从 `/model` 只读共享卷建软链，零下载。

use mangosteen_core::engine_catalog::EngineDescriptor;
#[cfg(test)]
use mangosteen_core::engine_catalog::EngineId;
use mangosteen_core::plan::{EngineLaunchConfig, LocalPlan};
use mangosteen_core::privacy::{redact_ip, redact_node};
use mangosteen_core::{MnError, MnResult};

use crate::comfyui_bundle::{
    self, ensure_named_bundle_installed, run_named_install, NamedBundle, NamedInstallParams,
};
use crate::plugin::{
    EngineBuildContext, EngineDownloadParams, EnginePlugin, EngineRegistration, ModelProvisioning,
    SharedModelReadyParams,
};
use crate::remote::{self, SshTarget};
use crate::shared_model::shared_model_candidates;

/// 编译期内嵌的 audio-service 一键运行时载荷。
pub const AUDIO_RUNTIME_BUNDLE: &[u8] =
    include_bytes!("../assets/audio-runtime/deploy-bundle.tar.gz");

/// 载荷 SHA256（`bash scripts/one-click-media/build-bundles.sh` 固化）。
pub const AUDIO_RUNTIME_BUNDLE_SHA256: &str =
    "96a6bf75c935194f0331b48a7b60017a2475882cf5748a4c081d99bf7c60942d";

pub const AUDIO_BUNDLE: NamedBundle = NamedBundle {
    name: "audio-runtime",
    dir: "audio-runtime",
    bytes: AUDIO_RUNTIME_BUNDLE,
    sha256: AUDIO_RUNTIME_BUNDLE_SHA256,
};

/// 音频服务引擎插件（无状态，可反复使用）。
#[derive(Debug, Default, Clone)]
pub struct AudioServiceEngine {
    pub port: u16,
}

fn register(_ctx: &EngineBuildContext) -> Box<dyn EnginePlugin> {
    Box::new(AudioServiceEngine::new())
}

pub static REGISTRATION: EngineRegistration = EngineRegistration {
    descriptor: &crate::descriptors::AUDIO_SERVICE_DESCRIPTOR,
    factory: register,
};

impl AudioServiceEngine {
    pub fn new() -> Self {
        Self { port: 8001 }
    }

    /// 从 extra_args 取 `--<key> <value>`。
    fn flag_value<'a>(args: &'a [String], key: &str) -> &'a str {
        args.iter()
            .position(|a| a == key)
            .and_then(|i| args.get(i + 1))
            .map(String::as_str)
            .unwrap_or("")
    }

    fn port_from_args(args: &[String]) -> u16 {
        Self::flag_value(args, "--audio-port")
            .parse::<u16>()
            .unwrap_or(8001)
    }

    fn repo_from_url(download_url: Option<&str>) -> String {
        shared_model_candidates(download_url)
            .first()
            .and_then(|c| c.rsplit('/').next())
            .unwrap_or("")
            .to_string()
    }

    /// 安装 audio-runtime 并软链共享权重（两种 provisioning 路径共用）。
    fn install_runtime(
        &self,
        target: &SshTarget,
        workdir: &str,
        extra_args: &[String],
        shared_dir: &str,
    ) -> MnResult<()> {
        let wd = workdir.trim_end_matches('/');
        let task = Self::flag_value(extra_args, "--audio-task");
        let backend = Self::flag_value(extra_args, "--audio-backend");
        let repo = shared_dir
            .rsplit('/')
            .take(2)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect::<Vec<_>>()
            .join("/");
        let model_id = repo.rsplit('/').next().unwrap_or("audio-model").to_string();
        let env: &[(&str, &str)] = &[
            ("AUDIO_TASK", task),
            ("AUDIO_BACKEND", backend),
            ("AUDIO_REPO", repo.as_str()),
            ("AUDIO_MODEL_ID", model_id.as_str()),
            ("AUDIO_MODEL_DIR", shared_dir),
            ("AUDIO_PORT", &Self::port_from_args(extra_args).to_string()),
        ];
        run_named_install(NamedInstallParams {
            asset: &AUDIO_BUNDLE,
            target,
            workdir: wd,
            env,
            accept: false,
        })?;
        Ok(())
    }
}

impl EnginePlugin for AudioServiceEngine {
    fn descriptor(&self) -> &'static EngineDescriptor {
        &crate::descriptors::AUDIO_SERVICE_DESCRIPTOR
    }

    /// 模板可为音频部署声明独占监听端口（缺省回退 8001）。
    fn declared_port(&self, extra_args: &[String]) -> Option<u16> {
        Self::flag_value(extra_args, "--audio-port").parse().ok()
    }

    fn launch_config(&self, _plan: &LocalPlan, bind_host: &str, port: u16) -> EngineLaunchConfig {
        let host = if bind_host.is_empty() {
            "0.0.0.0"
        } else {
            bind_host
        };
        EngineLaunchConfig {
            args: vec![
                "--audio-listen".into(),
                host.into(),
                "--audio-port".into(),
                port.to_string(),
            ],
            api_key: None,
        }
    }

    fn download_engine(&self, p: EngineDownloadParams<'_>) -> MnResult<Option<String>> {
        let install_sh = ensure_named_bundle_installed(&AUDIO_BUNDLE, p.target, p.workdir)?;
        eprintln!(
            "[audio-service] 运行时载荷已就绪（{}）：{}",
            redact_node(&p.target.host, p.target.port),
            install_sh
        );
        Ok(Some(install_sh))
    }

    /// 通用 framework 所有权：在编排层 30s 心跳保护下安装运行时 + 软链共享权重。
    fn download_model(
        &self,
        target: &SshTarget,
        workdir: &str,
        plan: &mangosteen_core::plan::CloudPlan,
    ) -> MnResult<Option<String>> {
        let repo = Self::repo_from_url(plan.download_url.as_deref());
        let check = format!(
            "for d in /model/ModelScope/{repo} /model/HuggingFace/{repo} /model/Sinapisai/{repo}; do \
               [ -d \"$d\" ] || continue; \
               for f in \"$d\"/model.bin \"$d\"/model.pt \"$d\"/pytorch_model.bin \"$d\"/*.onnx \"$d\"/*.safetensors; do \
                 [ -s \"$f\" ] && {{ echo \"$d\"; exit 0; }}; \
               done; \
             done; exit 1",
            repo = shell_quote(&repo),
        );
        let shared = remote::ssh_exec(target, &check, 30)
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let Some(shared_dir) = shared else {
            return Err(MnError::Network {
                stage: "音频共享权重探测".to_string(),
                reason: format!(
                    "未在 /model 共享卷找到 `{repo}` 的有效权重（需要 model.bin / model.pt / *.onnx / *.safetensors）。现象：共享卷未命中；上下文：audio-service 仅支持 /model 零下载复用；建议：确认节点已挂载 40T 只读共享卷并包含该仓库后重试"
                ),
            });
        };
        self.install_runtime(target, workdir, &plan.engine.extra_args, &shared_dir)?;
        Ok(Some(format!(
            "{}/audio-runtime/models/active",
            workdir.trim_end_matches('/')
        )))
    }

    fn model_provisioning(&self, _extra_args: &[String]) -> ModelProvisioning {
        // Framework：保证 download_model 在编排层 30s 心跳保护下执行，
        // 且共享卷探测命中有机会短路权重下载。
        ModelProvisioning::Framework
    }

    fn model_download_dir(&self, workdir: &str, _extra_args: &[String]) -> String {
        format!("{}/audio-runtime/models", workdir.trim_end_matches('/'))
    }

    /// 共享卷命中时仍须完成 audio-runtime 的安装（pip 依赖 + 服务代码 + 软链）。
    fn prepare_shared_model(&self, params: SharedModelReadyParams<'_>) -> MnResult<()> {
        self.install_runtime(
            params.target,
            params.workdir,
            params.extra_args,
            params.shared_dir,
        )
    }

    fn start(
        &self,
        target: &SshTarget,
        workdir: &str,
        launch: &EngineLaunchConfig,
    ) -> MnResult<()> {
        let wd = workdir.trim_end_matches('/');
        let port = Self::port_from_args(&launch.args);
        let script = format!("{wd}/audio_qi_dong.sh");
        let stop = format!("{wd}/audio_guan_bi.sh");
        let log = format!("{wd}/audio-{port}.log");
        let pid = format!("{wd}/audio-{port}.pid");
        let probe = format!(
            "{} http://127.0.0.1:{port}/health >/dev/null 2>&1 && echo ready || echo not_ready",
            mangosteen_platform::curl::shell_prefix(&[], 3)
        );
        let remote_script = format!(
            r#"#!/usr/bin/env bash
set -u
if {probe} >/dev/null 2>&1 && pgrep -f '[a]udio_server:app.*--port {port}' >/dev/null 2>&1; then
  echo 'audio-service 已在运行，跳过启动'
  exit 0
fi
if [ -f {stop} ]; then bash {stop} >/dev/null 2>&1 || true; fi
if [ -f "$PID" ]; then
  OLDPID=$(cat "$PID" 2>/dev/null || true)
  if [ -n "$OLDPID" ] && kill -0 "$OLDPID" 2>/dev/null; then kill -9 "$OLDPID" 2>/dev/null || true; fi
fi
[ -f {script} ] || {{ echo "启动脚本不存在：{script}" >&2; exit 1; }}
setsid nohup bash {script} >> {log} 2>&1 < /dev/null &
echo $! > {pid}
sleep 3
echo started
"#,
            probe = probe,
            port = port,
            stop = shell_quote(&stop),
            script = shell_quote(&script),
            log = shell_quote(&log),
            pid = shell_quote(&pid),
        );
        let script_path = format!("{wd}/start-audio-{port}.sh");
        let write = format!(
            "cat > {script_path} << 'AUDIO_START_EOF'\n{remote_script}\nAUDIO_START_EOF\nchmod +x {script_path}"
        );
        comfyui_bundle::run_remote_command(target, &write, 30)?;
        let out = comfyui_bundle::run_remote_command(target, &format!("bash {script_path}"), 120)?;
        eprintln!("[audio-start] 远端脚本输出: {}", redact_ip(out.trim()));
        if out.contains("started") || out.contains("已在运行") || out.trim().is_empty() {
            return Ok(());
        }
        Err(MnError::EngineLaunch {
            binary: "audio-service".into(),
            reason: format!("远端启动音频服务失败：{out}"),
        })
    }

    fn stop_on_port(&self, target: &SshTarget, workdir: &str, port: u16) -> MnResult<()> {
        let wd = workdir.trim_end_matches('/');
        let stop = format!("{wd}/audio_guan_bi.sh");
        let pid_file = format!("{wd}/audio-{port}.pid");
        let script = format!(
            r#"#!/usr/bin/env bash
set -u
if [ -f {stop} ]; then bash {stop} >/dev/null 2>&1 || true; fi
PIDS=''
if [ -f {pid_file} ]; then
  P=$(cat {pid_file} 2>/dev/null || true)
  if [ -n "$P" ] && kill -0 "$P" 2>/dev/null; then PIDS="$PIDS $P"; fi
fi
for p in $(pgrep -f '[a]udio_server:app.*--port {port}' 2>/dev/null); do PIDS="$PIDS $p"; done
PIDS=$(printf '%s\n' $PIDS | sort -u)
if [ -z "$PIDS" ]; then rm -f {pid_file} 2>/dev/null || true; echo stopped; exit 0; fi
kill -TERM $PIDS 2>/dev/null || true
sleep 3
kill -KILL $PIDS 2>/dev/null || true
rm -f {pid_file} 2>/dev/null || true
echo stopped"#,
            stop = shell_quote(&stop),
            pid_file = shell_quote(&pid_file),
            port = port,
        );
        comfyui_bundle::run_remote_command(target, &script, 90)?;
        Ok(())
    }

    fn stop(&self, target: &SshTarget, workdir: &str) -> MnResult<()> {
        self.stop_on_port(target, workdir, self.port)
    }

    fn start_diagnostics(&self, target: &SshTarget, workdir: &str, port: u16) -> MnResult<String> {
        let wd = workdir.trim_end_matches('/');
        let cmd = format!(
            "echo '--- audio-{port}.log ---'; tail -30 {log} 2>/dev/null || true; \
             echo '--- audio-install.log ---'; tail -20 {wd}/audio-runtime-install.log 2>/dev/null || true; \
             echo '--- nvidia-smi ---'; nvidia-smi --query-gpu=name,memory.used,memory.total --format=csv 2>/dev/null || true",
            port = port,
            log = shell_quote(&format!("{wd}/audio-{port}.log")),
            wd = shell_quote(wd),
        );
        let tail =
            remote::ssh_exec(target, &cmd, 30).unwrap_or_else(|_| "(远端诊断失败)".to_string());
        Ok(format!("audio-service 未就绪（端口 {port}）：\n{tail}"))
    }

    fn is_running(&self, target: &SshTarget, workdir: &str, port: u16) -> MnResult<bool> {
        let wd = workdir.trim_end_matches('/');
        let pid_file = format!("{wd}/audio-{port}.pid");
        let out = remote::ssh_exec(
            target,
            &format!(
                "if [ -f {pid_file} ] && kill -0 $(cat {pid_file} 2>/dev/null) 2>/dev/null; then echo yes; exit 0; fi; \
                 if pgrep -f '[a]udio_server:app.*--port {port}' >/dev/null 2>&1; then echo yes; exit 0; fi; \
                 if {listen}; then echo yes; else echo no; fi",
                pid_file = shell_quote(&pid_file),
                port = port,
                listen = remote::listening_probe(port),
            ),
            60,
        )?;
        Ok(out.trim() == "yes")
    }

    fn tls_enabled(&self, _requested: bool) -> bool {
        false
    }

    fn tls_ready(&self, _target: &SshTarget, _workdir: &str) -> bool {
        false
    }

    fn ready_budget_secs(&self, _model_size_bytes: u64) -> u64 {
        600
    }

    fn health_poll_slice_secs(&self, _model_size_bytes: u64) -> u64 {
        20
    }

    fn health_poll_hint(&self, _model_size_bytes: u64) -> String {
        "audio-service 加载 ASR/TTS 权重中".to_string()
    }

    fn probe_local(
        &self,
        host: &str,
        local_port: u16,
        _api_key: Option<&str>,
        _tls: bool,
        _tls_cert_path: Option<&std::path::Path>,
    ) -> bool {
        mangosteen_platform::process::probe_http_ok(
            host,
            local_port,
            "/health",
            std::time::Duration::from_secs(3),
        )
    }

    fn probe_ready(
        &self,
        _bind_host: &str,
        port: u16,
        _tls_on: bool,
        _model_size_bytes: u64,
        _api_key: Option<&str>,
    ) -> crate::plugin::ReadyProbe {
        crate::plugin::ReadyProbe {
            command_template: format!(
                "{} http://127.0.0.1:{port}/health >/dev/null 2>&1 && echo ready || echo not_ready",
                mangosteen_platform::curl::shell_prefix(&[], 3)
            ),
            url: format!("http://127.0.0.1:{port}/health"),
            ready_budget_secs: self.ready_budget_secs(0),
            needs_api_key: false,
        }
    }
}

fn shell_quote(s: &str) -> String {
    if !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./:=+@".contains(c))
    {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', "'\"'\"'"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_bundle_and_sha256_are_pinned() {
        assert!(!AUDIO_RUNTIME_BUNDLE.is_empty());
        assert_eq!(AUDIO_RUNTIME_BUNDLE_SHA256.len(), 64);
        assert!(AUDIO_RUNTIME_BUNDLE_SHA256
            .chars()
            .all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn flag_parsing_and_descriptor() {
        let args = vec![
            "--audio-task".into(),
            "asr".into(),
            "--audio-backend".into(),
            "whisper".into(),
            "--audio-port".into(),
            "8001".into(),
        ];
        assert_eq!(AudioServiceEngine::flag_value(&args, "--audio-task"), "asr");
        assert_eq!(AudioServiceEngine::port_from_args(&args), 8001);
        let e = AudioServiceEngine::new();
        assert_eq!(e.declared_port(&args), Some(8001));
        assert_eq!(e.declared_port(&[]), None);
        assert_eq!(e.engine(), EngineId::new("audio-service"));
        assert_eq!(e.capabilities().health_path, "/health");
    }
}
