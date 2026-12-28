//! audio-service 引擎插件（OpenAI 兼容 ASR / TTS · 一键复刻运行时）。
//!
//! 归属：**算力执行层 · 引擎插件**（军规二 · 新增引擎标准动作）。
//!
//! 与 speaches（原 faster-whisper-server）/ CosyVoice3-API 对齐 OpenAI 兼容契约：
//! `/v1/audio/transcriptions`、`/v1/audio/translations`、`/v1/audio/speech`。
//! 运行时代码与冻结依赖由 `scripts/one-click-media/audio-runtime` 生成的
//! `audio-runtime/deploy-bundle.tar.gz` 编译期内嵌，经 SSH stdin 上传 + SHA256
//! 强校验 + 幂等 `install.sh` 落位；权重从 `/model` 共享卷复用（公开卷只读软链，
//! root-only 私有卷经平台提权通道本地拷贝到 workdir，绝不写共享卷或联网下载）。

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
    "6066e12c19a080a468a99853c9f8bf125a54ed139546731573a90d67c1aacd62";

pub const AUDIO_BUNDLE: NamedBundle = NamedBundle {
    name: "audio-runtime",
    dir: "audio-runtime",
    bytes: AUDIO_RUNTIME_BUNDLE,
    sha256: AUDIO_RUNTIME_BUNDLE_SHA256,
};

/// 第二批一键复刻：CosyVoice3-0.5B 独立运行时载荷（与 bundle 注册表共用唯一 SHA，避免漂移）。
pub use crate::comfyui_bundle::{COSVOICE3_RUNTIME_BUNDLE, COSVOICE3_RUNTIME_BUNDLE_SHA256};

pub const COSVOICE3_BUNDLE: NamedBundle = NamedBundle {
    name: "cosyvoice3-runtime",
    dir: "cosyvoice3-deploy",
    bytes: COSVOICE3_RUNTIME_BUNDLE,
    sha256: COSVOICE3_RUNTIME_BUNDLE_SHA256,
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

    /// 按模板 `--audio-runtime-bundle` / `--audio-backend` 选择独立运行时载荷。
    fn bundle_for(extra_args: &[String]) -> &'static NamedBundle {
        let bundle = Self::flag_value(extra_args, "--audio-runtime-bundle");
        let backend = Self::flag_value(extra_args, "--audio-backend");
        if bundle == "cosyvoice3-runtime" || backend == "cosyvoice3" {
            &COSVOICE3_BUNDLE
        } else {
            &AUDIO_BUNDLE
        }
    }

    /// 两类音频运行时的 uvicorn 进程精确匹配模式（端口全局唯一，互不串扰）。
    const PROCESS_PATTERN: &'static str =
        "([a]udio_server:app|[c]osyvoice3_server:app).*--port {port}";

    fn repo_from_args_or_url(extra_args: &[String], download_url: Option<&str>) -> String {
        let from_flag = Self::flag_value(extra_args, "--audio-repo");
        if !from_flag.is_empty() {
            return from_flag.to_string();
        }
        shared_model_candidates(download_url)
            .first()
            .and_then(|c| c.rsplit('/').next())
            .unwrap_or("")
            .to_string()
    }

    /// 探测单个目录是否包含可直接读取的权重文件。
    fn probe_weights(target: &SshTarget, dir: &str, sudo: bool) -> bool {
        let cmd = format!(
            "d={dir}; [ -d \"$d\" ] || exit 1; \
             for f in \"$d\"/model.bin \"$d\"/model.pt \"$d\"/pytorch_model.bin \
                       \"$d\"/model.safetensors \"$d\"/*.onnx \"$d\"/*.pth; do \
               [ -s \"$f\" ] && exit 0; \
             done; exit 1",
            dir = shell_quote(dir),
        );
        let out = if sudo {
            remote::ssh_exec_with_sudo(target, &cmd, 60)
        } else {
            remote::ssh_exec(target, &cmd, 30)
        };
        out.is_ok()
    }

    /// 平台私有共享卷（root 700）经提权通道拷贝为 workdir 本地实体目录，不写 `/model`。
    fn copy_private_weights(
        target: &SshTarget,
        workdir: &str,
        port: u16,
        src: &str,
    ) -> MnResult<String> {
        // 权重目录独立于 bundle 且按端口隔离：bundle 重新解压或其它音频
        // 部署都不会触碰本端口的提权拷贝文件，避免权限与权重覆盖冲突。
        let root = format!("{}/audio-models/{port}", workdir.trim_end_matches('/'));
        let dst = format!("{root}/active");
        let owner = &target.user;
        let cmd = format!(
            "set -e; root={root}; dst={dst}; mark=\"$dst/.shared-origin\"; \
             if [ -f \"$mark\" ] && [ \"$(cat \"$mark\")\" = {src} ]; then exit 0; fi; \
             rm -rf \"$dst\"; mkdir -p \"$dst\"; cp -a {src}/. \"$dst\"/; \
             chown -R {owner}:{owner} \"$root\"; \
             echo {src} > \"$mark\"; chown {owner}:{owner} \"$mark\"; echo copied",
            root = shell_quote(&root),
            dst = shell_quote(&dst),
            src = shell_quote(src),
            owner = shell_quote(owner),
        );
        remote::ssh_exec_with_sudo(target, &cmd, 600)?;
        Ok(dst)
    }

    /// 统一解析音频权重目录：优先公开卷只读软链，私有卷提权本地拷贝。
    fn ensure_weights(
        target: &SshTarget,
        workdir: &str,
        repo: &str,
        port: u16,
        preferred: Option<&str>,
    ) -> MnResult<String> {
        let dirs: Vec<String> = match preferred {
            Some(dir) => vec![dir.to_string()],
            None => vec![
                format!("/model/ModelScope/{repo}"),
                format!("/model/HuggingFace/{repo}"),
                format!("/model/Sinapisai/{repo}"),
            ],
        };
        for dir in &dirs {
            if Self::probe_weights(target, dir, false) {
                return Ok(dir.clone());
            }
        }
        for dir in &dirs {
            if Self::probe_weights(target, dir, true) {
                return Self::copy_private_weights(target, workdir, port, dir);
            }
        }
        Err(MnError::Network {
            stage: "音频共享权重探测".to_string(),
            reason: format!(
                "未在 /model 共享卷找到 `{repo}` 的有效权重（需要 model.bin / model.pt / model.safetensors / *.onnx / *.pth）。现象：共享卷未命中或私有目录不可读；上下文：audio-service 仅支持 /model 零外网下载复用；建议：确认节点已挂载 40T 只读共享卷、包含该仓库，且平台提权凭证可用后重试"
            ),
        })
    }

    /// 安装 audio-runtime 并软链共享权重（两种 provisioning 路径共用）。
    fn install_runtime(
        &self,
        target: &SshTarget,
        workdir: &str,
        extra_args: &[String],
        shared_dir: &str,
        repo: &str,
    ) -> MnResult<()> {
        let wd = workdir.trim_end_matches('/');
        let task = Self::flag_value(extra_args, "--audio-task");
        let backend = Self::flag_value(extra_args, "--audio-backend");
        let model_id = repo.rsplit('/').next().unwrap_or("audio-model").to_string();
        let env: &[(&str, &str)] = &[
            ("AUDIO_TASK", task),
            ("AUDIO_BACKEND", backend),
            ("AUDIO_REPO", repo),
            ("AUDIO_MODEL_ID", model_id.as_str()),
            ("AUDIO_MODEL_DIR", shared_dir),
            ("AUDIO_PORT", &Self::port_from_args(extra_args).to_string()),
        ];
        run_named_install(NamedInstallParams {
            asset: Self::bundle_for(extra_args),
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

    fn launch_config(&self, plan: &LocalPlan, bind_host: &str, port: u16) -> EngineLaunchConfig {
        let host = if bind_host.is_empty() {
            "0.0.0.0"
        } else {
            bind_host
        };
        let mut args = vec![
            "--audio-listen".into(),
            host.into(),
            "--audio-port".into(),
            port.to_string(),
        ];
        // 透传运行时分派标记，供 start 选择进程精确匹配模式。
        for key in ["--audio-backend", "--audio-runtime-bundle"] {
            let v = Self::flag_value(&plan.extra_args, key);
            if !v.is_empty() {
                args.push(key.into());
                args.push(v.to_string());
            }
        }
        EngineLaunchConfig {
            args,
            api_key: None,
        }
    }

    fn download_engine(&self, p: EngineDownloadParams<'_>) -> MnResult<Option<String>> {
        let install_sh = ensure_named_bundle_installed(
            Self::bundle_for(p.extra_args.unwrap_or(&[])),
            p.target,
            p.workdir,
        )?;
        eprintln!(
            "[audio-service] 运行时载荷已就绪（{}）：{}",
            redact_node(&p.target.host, p.target.port),
            install_sh
        );
        Ok(Some(install_sh))
    }

    /// 通用 framework 所有权：在编排层 30s 心跳保护下安装运行时 + 准备共享权重。
    fn download_model(
        &self,
        target: &SshTarget,
        workdir: &str,
        plan: &mangosteen_core::plan::CloudPlan,
    ) -> MnResult<Option<String>> {
        let repo =
            Self::repo_from_args_or_url(&plan.engine.extra_args, plan.download_url.as_deref());
        let port = Self::port_from_args(&plan.engine.extra_args);
        let shared_dir = Self::ensure_weights(target, workdir, &repo, port, None)?;
        self.install_runtime(target, workdir, &plan.engine.extra_args, &shared_dir, &repo)?;
        Ok(Some(format!(
            "{}/audio-runtime/models/active_{port}",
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

    /// 共享卷命中时仍须完成 audio-runtime 的安装（pip 依赖 + 服务代码 + 软链/本地副本）。
    fn prepare_shared_model(&self, params: SharedModelReadyParams<'_>) -> MnResult<()> {
        let repo = Self::repo_from_args_or_url(params.extra_args, None);
        let port = Self::port_from_args(params.extra_args);
        let shared_dir = Self::ensure_weights(
            params.target,
            params.workdir,
            &repo,
            port,
            Some(params.shared_dir),
        )?;
        self.install_runtime(
            params.target,
            params.workdir,
            params.extra_args,
            &shared_dir,
            &repo,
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
        let script = format!("{wd}/audio_qi_dong_{port}.sh");
        let stop = format!("{wd}/audio_guan_bi_{port}.sh");
        let log = format!("{wd}/audio-{port}.log");
        let pid = format!("{wd}/audio-{port}.pid");
        let probe = format!(
            "{} http://127.0.0.1:{port}/health >/dev/null 2>&1 && echo ready || echo not_ready",
            mangosteen_platform::curl::shell_prefix(&[], 3)
        );
        let remote_script = format!(
            r#"#!/usr/bin/env bash
set -u
LOG={log}
PID={pid}
if {probe} >/dev/null 2>&1 && pgrep -f '{process_pattern}' >/dev/null 2>&1; then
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
            process_pattern = Self::PROCESS_PATTERN.replace("{port}", &port.to_string()),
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
        let stop = format!("{wd}/audio_guan_bi_{port}.sh");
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
for p in $(pgrep -f '{process_pattern}' 2>/dev/null); do PIDS="$PIDS $p"; done
PIDS=$(printf '%s\n' $PIDS | sort -u)
if [ -z "$PIDS" ]; then rm -f {pid_file} 2>/dev/null || true; echo stopped; exit 0; fi
kill -TERM $PIDS 2>/dev/null || true
sleep 3
kill -KILL $PIDS 2>/dev/null || true
rm -f {pid_file} 2>/dev/null || true
echo stopped"#,
            stop = shell_quote(&stop),
            pid_file = shell_quote(&pid_file),
            process_pattern = Self::PROCESS_PATTERN.replace("{port}", &port.to_string()),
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
             echo '--- audio-install.log ---'; tail -20 {install_log} 2>/dev/null || true; \
             echo '--- cosyvoice3-deploy-install.log ---'; tail -20 {cosy_log} 2>/dev/null || true; \
             echo '--- nvidia-smi ---'; nvidia-smi --query-gpu=name,memory.used,memory.total --format=csv 2>/dev/null || true",
            port = port,
            log = shell_quote(&format!("{wd}/audio-{port}.log")),
            install_log = shell_quote(&format!(
                "{wd}/audio-install-logs-{port}/install.log"
            )),
            cosy_log = shell_quote(&format!("{wd}/cosyvoice3-deploy-install.log")),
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
                 if pgrep -f '{process_pattern}' >/dev/null 2>&1; then echo yes; exit 0; fi; \
                 if {listen}; then echo yes; else echo no; fi",
                pid_file = shell_quote(&pid_file),
                process_pattern = Self::PROCESS_PATTERN.replace("{port}", &port.to_string()),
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

    #[test]
    fn cosyvoice3_selects_independent_runtime_bundle() {
        let args = vec![
            "--audio-backend".into(),
            "cosyvoice3".into(),
            "--audio-port".into(),
            "8003".into(),
            "--audio-runtime-bundle".into(),
            "cosyvoice3-runtime".into(),
        ];
        assert_eq!(
            AudioServiceEngine::bundle_for(&args).name,
            "cosyvoice3-runtime"
        );
        assert_eq!(AudioServiceEngine::bundle_for(&args).sha256.len(), 64);
        assert_eq!(AudioServiceEngine::port_from_args(&args), 8003);
        assert_eq!(AudioServiceEngine::bundle_for(&[]).name, "audio-runtime");
        assert!(AudioServiceEngine::PROCESS_PATTERN.contains("[c]osyvoice3_server:app"));
        assert!(AudioServiceEngine::PROCESS_PATTERN.contains("[a]udio_server:app"));
    }
}
