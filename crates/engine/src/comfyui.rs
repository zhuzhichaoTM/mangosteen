//! ComfyUI 引擎集成（MiniMax-H3 复刻载荷 · 引擎插件）。
//!
//! 归属：**算力执行层 · 引擎插件**。
//!
//! ## 实现形态
//!
//! 本插件不再 `git clone` 动态 main 或自造简化工作流，而是把已在 3090
//! 真机完成 5s 7/7 全量出片验收的一键复刻包内嵌为引擎载荷
//! （见 [`crate::comfyui_bundle`]）：
//!
//! | 阶段 | 插件动作 |
//! |------|---------|
//! | `download_engine` | 上传内嵌 bundle（SHA256 强校验）并解包到 `{workdir}/h3-deploy`，仅秒级操作、不执行安装（`install_engine` 阶段无心跳，避免 10 分钟看门狗误杀） |
//! | `download_model` | 在编排层 30s 心跳保护下执行 `install.sh`：冻结依赖、内核 `d88d77de` + 18 插件精确 commit、`StringFormat` RCE 加固、7 工作流/素材/settings、启停脚本；权重部署（同构 UPFS 零下载复用或下载 10 权威权重 + 6 附加模型）；可选先拉起 ComfyUI 再跑 7 工作流 5/10/15s 全量验收；返回 `Some(models_dir)` 短路 framework manifest |
//! | `start` | 执行 `{workdir}/start.d/YYZS_qi_dong.sh`（内部 `exec h3_launcher.py`，自动按 sm_86 / sm_89 选择后端） |
//! | `stop_on_port` | 按 workdir 内 bundle 标记分派：通用 bundle 执行 `sdxl-guan-bi.sh`（仅 8189 + `ComfyUI-sdxl`），H3 保留 `guan_bi.sh`（仅 8188 + `h3_launcher.py`），互不触碰 |
//!
//! ## 隔离保证
//!
//! 所有路径经 `WORKSPACE_DIR={workdir}` 参数化，独立 venv `{workdir}/venv-h3`，
//! `PRESERVE_PLATFORM_SERVICES=1` 保留平台既有 supervisor 与 `/entrypoint.sh`；
//! `EnginePlugin` trait 与 core / orchestration / provider / cli 引擎分支零改动。

#[cfg(test)]
use mangosteen_core::config::InferenceEngine;
use mangosteen_core::engine_catalog::EngineDescriptor;
use mangosteen_core::plan::{EngineLaunchConfig, LocalPlan};
use mangosteen_core::privacy::{redact_ip, redact_node};
use mangosteen_core::{MnError, MnResult};

use crate::comfyui_bundle;
use crate::plugin::{
    EngineBuildContext, EngineDownloadParams, EnginePlugin, EngineRegistration, ModelProvisioning,
};
use crate::remote::{self, SshTarget};

/// ComfyUI 引擎插件（无状态，可反复使用）。
#[derive(Debug, Default, Clone)]
pub struct ComfyUIEngine {
    /// 监听地址。
    pub bind_host: String,
    /// ComfyUI 端口。
    pub port: u16,
}

/// 静态注册项。
fn register(_ctx: &EngineBuildContext) -> Box<dyn EnginePlugin> {
    Box::new(ComfyUIEngine::new())
}

/// ComfyUI 引擎的静态注册入口。
pub static REGISTRATION: EngineRegistration = EngineRegistration {
    descriptor: &crate::descriptors::COMFYUI_DESCRIPTOR,
    factory: register,
};

impl ComfyUIEngine {
    pub fn new() -> Self {
        Self {
            bind_host: "0.0.0.0".to_string(),
            port: 8188,
        }
    }

    pub fn with_bind_host(mut self, host: impl Into<String>) -> Self {
        self.bind_host = host.into();
        self
    }

    pub fn with_port(mut self, port: u16) -> Self {
        self.port = port;
        self
    }

    /// 从启动参数解析 `--port`（缺省 8188）。
    fn port_from_args(args: &[String]) -> u16 {
        args.iter()
            .position(|a| a == "--port")
            .and_then(|i| args.get(i + 1))
            .and_then(|p| p.parse().ok())
            .unwrap_or(8188)
    }

    /// 组装远端健康检查命令（幂等短路用）。
    fn probe_health_cmd(port: u16) -> String {
        format!(
            "{} http://127.0.0.1:{port}/system_stats >/dev/null 2>&1 && echo ready || echo not_ready",
            mangosteen_platform::curl::shell_prefix(&[], 3)
        )
    }

    /// 从 extra_args 取 `--comfyui-bundle <id>`；缺省为 H3 专属 bundle。
    fn bundle_id(extra_args: &[String]) -> String {
        extra_args
            .iter()
            .position(|a| a == "--comfyui-bundle")
            .and_then(|i| extra_args.get(i + 1))
            .cloned()
            .unwrap_or_else(|| "h3-replica-bundle".to_string())
    }

    fn is_generic(extra_args: &[String]) -> bool {
        comfyui_bundle::comfy_bundle_spec(&Self::bundle_id(extra_args)).is_some()
    }

    /// 按模板独占端口匹配通用 bundle 规格（纯函数，零远端假设）。
    fn spec_for_port(port: u16) -> Option<&'static comfyui_bundle::ComfyBundleSpec> {
        comfyui_bundle::COMFY_BUNDLES
            .iter()
            .find(|s| s.port == port)
    }

    /// 模板 `--comfyui-port`，缺省 8189（与 H3 的 8188 完全分离）。
    fn template_port(extra_args: &[String]) -> u16 {
        extra_args
            .iter()
            .position(|a| a == "--comfyui-port")
            .and_then(|i| extra_args.get(i + 1))
            .and_then(|p| p.parse().ok())
            .unwrap_or(8189)
    }

    /// 通用 ComfyUI 路径：执行该 bundle 独立 `<start-d>/YYZS_qi_dong.sh`（标准 main.py）。
    /// 进程匹配精确到本 bundle 的 `<comfy-dir>/main.py --port <port>`，不触碰其它 bundle。
    fn start_generic(
        &self,
        target: &SshTarget,
        wd: &str,
        port: u16,
        spec: &comfyui_bundle::ComfyBundleSpec,
    ) -> MnResult<()> {
        let script = spec.qi_dong_script(wd);
        let guan_bi = spec.guan_bi_script(wd);
        let comfy_dir = spec.comfy_dir(wd);
        let log = format!("{wd}/comfyui-{port}.log");
        let pid = format!("{wd}/comfyui-{port}.pid");
        let remote_script = format!(
            r#"#!/usr/bin/env bash
set -u
LOG={log}
PID={pid}
SCRIPT={script}
if {probe} >/dev/null 2>&1 && pgrep -f '{comfy_dir}/main.py.*--port {port}' >/dev/null 2>&1; then
  echo 'comfyui 已在运行，跳过启动'
  exit 0
fi
if [ -f {guan_bi} ]; then bash {guan_bi} >/dev/null 2>&1 || true; fi
if [ -f "$PID" ]; then
  OLDPID=$(cat "$PID" 2>/dev/null || true)
  if [ -n "$OLDPID" ] && kill -0 "$OLDPID" 2>/dev/null; then kill -9 "$OLDPID" 2>/dev/null || true; fi
fi
for p in $(pgrep -f '{comfy_dir}/main.py.*--port {port}' 2>/dev/null); do kill -9 "$p" 2>/dev/null || true; done
sleep 1
[ -f "$SCRIPT" ] || {{ echo "启动脚本不存在：$SCRIPT" >&2; exit 1; }}
setsid nohup bash "$SCRIPT" >> "$LOG" 2>&1 < /dev/null &
echo $! > "$PID"
sleep 3
echo started
"#,
            log = shell_quote(&log),
            pid = shell_quote(&pid),
            script = shell_quote(&script),
            guan_bi = shell_quote(&guan_bi),
            comfy_dir = comfy_dir,
            probe = Self::probe_health_cmd(port),
            port = port,
        );
        let script_path = format!("{wd}/start-comfyui-{port}.sh");
        let write_script = format!(
            "cat > {script_path} << 'COMFYUI_START_EOF'\n{remote_script}\nCOMFYUI_START_EOF\nchmod +x {script_path}"
        );
        comfyui_bundle::run_remote_command(target, &write_script, 30)?;
        let out = comfyui_bundle::run_remote_command(target, &format!("bash {script_path}"), 240)?;
        eprintln!("[comfyui-start] 远端脚本输出: {}", out.trim());
        if out.contains("started") || out.contains("已在运行") || out.trim().is_empty() {
            return Ok(());
        }
        Err(MnError::EngineLaunch {
            binary: "comfyui".into(),
            reason: format!("远端启动 ComfyUI 失败：{out}"),
        })
    }
}

impl EnginePlugin for ComfyUIEngine {
    fn descriptor(&self) -> &'static EngineDescriptor {
        &crate::descriptors::COMFYUI_DESCRIPTOR
    }

    /// 模板可为不同 ComfyUI bundle 声明独立端口（H3 8188 / SDXL 8189）。
    fn declared_port(&self, extra_args: &[String]) -> Option<u16> {
        extra_args
            .iter()
            .position(|a| a == "--comfyui-port")
            .and_then(|i| extra_args.get(i + 1))
            .and_then(|p| p.parse().ok())
    }

    /// 逻辑启动配置：实际进程由 `start` 按 workdir 调用
    /// `{workdir}/start.d/YYZS_qi_dong.sh` 拉起（该脚本 `exec h3_launcher.py`）。
    fn launch_config(&self, plan: &LocalPlan, bind_host: &str, port: u16) -> EngineLaunchConfig {
        let host = if bind_host.is_empty() {
            "0.0.0.0"
        } else {
            bind_host
        };
        let mut args = vec![
            "start.d/YYZS_qi_dong.sh".to_string(),
            "--listen".to_string(),
            host.to_string(),
            "--port".to_string(),
            port.to_string(),
        ];
        // 通用模式把 bundle 分派标记透传给 start（H3 不附加任何新参数）
        if Self::is_generic(&plan.extra_args) {
            args.push("--comfyui-bundle".into());
            args.push(Self::bundle_id(&plan.extra_args));
            args.push("--comfyui-shared".into());
        }
        EngineLaunchConfig {
            args,
            api_key: None,
        }
    }

    /// 仅上传解包内嵌 bundle（秒级，SHA256 强校验）；实际引擎安装放在
    /// `download_model` 中，以复用编排层 30s 心跳保护、避免 10 分钟看门狗误杀。
    fn download_engine(&self, p: EngineDownloadParams<'_>) -> MnResult<Option<String>> {
        let extra_args = p.extra_args.unwrap_or(&[]);
        let install_sh = match comfyui_bundle::comfy_bundle_spec(&Self::bundle_id(extra_args)) {
            Some(spec) => {
                comfyui_bundle::ensure_named_bundle_installed(spec.bundle, p.target, p.workdir)?
            }
            None => comfyui_bundle::ensure_bundle_installed(p.target, p.workdir)?,
        };
        eprintln!(
            "[comfyui-bundle] 部署包已就绪（{}）：{}",
            redact_node(&p.target.host, p.target.port),
            install_sh
        );
        Ok(Some(install_sh))
    }

    /// 权重部署与可选 7 工作流全量验收（受编排层 30s 心跳保护）。
    ///
    /// 返回 `Some(models_dir)` 短路 framework manifest 下载；故这里声明
    /// `ModelProvisioning::Framework`（编排层仅在 Framework 分支调用
    /// `download_model` 并启动心跳线程），不声明 `EngineManaged`（该分支
    /// 会直接 return 且无心跳，121.72GB 长下载会被看门狗误杀）。
    fn download_model(
        &self,
        target: &SshTarget,
        workdir: &str,
        plan: &mangosteen_core::plan::CloudPlan,
    ) -> MnResult<Option<String>> {
        if let Some(spec) =
            comfyui_bundle::comfy_bundle_spec(&Self::bundle_id(&plan.engine.extra_args))
        {
            let port = Self::template_port(&plan.engine.extra_args).to_string();
            comfyui_bundle::run_named_install(comfyui_bundle::NamedInstallParams {
                asset: spec.bundle,
                target,
                workdir,
                env: &[("COMFY_PORT", port.as_str())],
                accept: false,
            })?;
            return Ok(Some(format!("{}/models", spec.comfy_dir(workdir))));
        }
        let mut opts = comfyui_bundle::parse_h3_options(&plan.engine.extra_args);
        opts.tag = comfyui_bundle::h3_tag(Some(&plan.gpu_model));
        comfyui_bundle::run_install(target, workdir, &opts)?;
        Ok(Some(format!(
            "{}/ComfyUI/models",
            workdir.trim_end_matches('/')
        )))
    }

    /// 命中 `/model` 共享卷后仍执行通用一键 bundle 的 `install.sh`：
    /// pip-freeze + ComfyUI 内核 pin + 标准节点 + 工作流 + 权重软链（零下载）。
    /// `download_engine` 只上传解包载荷，故本钩子是共享卷命中路径上唯一的
    /// 安装入口；H3 走 `engine_managed` 不经过此钩子，行为零变化。
    fn prepare_shared_model(&self, p: crate::plugin::SharedModelReadyParams<'_>) -> MnResult<()> {
        let Some(spec) = comfyui_bundle::comfy_bundle_spec(&Self::bundle_id(p.extra_args)) else {
            return Ok(());
        };
        // 04_models.sh 按共享卷官方拆包路径建逐文件只读软链（不写只读共享卷）。
        let port = Self::template_port(p.extra_args).to_string();
        let env: &[(&str, &str)] = &[("SHARED_MODEL_FILE", p.main), ("COMFY_PORT", port.as_str())];
        comfyui_bundle::run_named_install(comfyui_bundle::NamedInstallParams {
            asset: spec.bundle,
            target: p.target,
            workdir: p.workdir,
            env,
            accept: false,
        })?;
        Ok(())
    }

    fn model_provisioning(&self, _extra_args: &[String]) -> ModelProvisioning {
        ModelProvisioning::Framework
    }

    fn model_download_dir(&self, workdir: &str, extra_args: &[String]) -> String {
        match comfyui_bundle::comfy_bundle_spec(&Self::bundle_id(extra_args)) {
            Some(spec) => format!("{}/models", spec.comfy_dir(workdir)),
            None => format!("{}/ComfyUI/models", workdir.trim_end_matches('/')),
        }
    }

    /// 远端拉起 ComfyUI：执行 bundle 生成的启停脚本（幂等）。
    fn start(
        &self,
        target: &SshTarget,
        workdir: &str,
        launch: &EngineLaunchConfig,
    ) -> MnResult<()> {
        eprintln!(
            "[comfyui-start] 节点: {}, workdir: {}, 参数: {}",
            redact_node(&target.host, target.port),
            workdir,
            redact_ip(&launch.args.join(" "))
        );
        let wd = workdir.trim_end_matches('/');
        let port = Self::port_from_args(&launch.args);
        if let Some(spec) = comfyui_bundle::comfy_bundle_spec(&Self::bundle_id(&launch.args)) {
            return self.start_generic(target, wd, port, spec);
        }
        let script = comfyui_bundle::qi_dong_script(wd);
        let guan_bi = comfyui_bundle::guan_bi_script(wd);
        let log = format!("{wd}/comfyui-{port}.log");
        let pid = format!("{wd}/comfyui-{port}.pid");
        let own_launcher = format!("{wd}/ComfyUI/h3_launcher.py");

        let remote_script = format!(
            r#"#!/usr/bin/env bash
set -u
LOG={log}
PID={pid}
SCRIPT={script}
if {probe} >/dev/null 2>&1 && pgrep -f '{own_launcher}' >/dev/null 2>&1; then
  echo 'comfyui 已在运行，跳过启动'
  exit 0
fi
# 精确清理 8188 上的旧 ComfyUI（含平台预装 /workspace/ComfyUI）后再启动本 workdir 实例
if [ -f {guan_bi} ]; then bash {guan_bi} >/dev/null 2>&1 || true; fi
if [ -f "$PID" ]; then
  OLDPID=$(cat "$PID" 2>/dev/null || true)
  if [ -n "$OLDPID" ] && kill -0 "$OLDPID" 2>/dev/null; then kill -9 "$OLDPID" 2>/dev/null || true; fi
fi
for p in $(pgrep -f '[h]3_launcher.py|[m]ain.py.*--port {port}' 2>/dev/null); do kill -9 "$p" 2>/dev/null || true; done
sleep 1
[ -f "$SCRIPT" ] || {{ echo "启动脚本不存在：$SCRIPT" >&2; exit 1; }}
setsid nohup bash "$SCRIPT" >> "$LOG" 2>&1 < /dev/null &
echo $! > "$PID"
sleep 3
echo started
"#,
            log = shell_quote(&log),
            pid = shell_quote(&pid),
            script = shell_quote(&script),
            guan_bi = shell_quote(&guan_bi),
            own_launcher = own_launcher,
            probe = Self::probe_health_cmd(port),
            port = port,
        );
        let script_path = format!("{wd}/start-comfyui-{port}.sh");
        let write_script = format!(
            "cat > {script_path} << 'COMFYUI_START_EOF'\n{remote_script}\nCOMFYUI_START_EOF\nchmod +x {script_path}"
        );
        comfyui_bundle::run_remote_command(target, &write_script, 30)?;
        let out = comfyui_bundle::run_remote_command(target, &format!("bash {script_path}"), 240)?;
        eprintln!("[comfyui-start] 远端脚本输出: {}", out.trim());
        if out.contains("started") || out.contains("已在运行") || out.trim().is_empty() {
            return Ok(());
        }
        Err(MnError::EngineLaunch {
            binary: "comfyui".into(),
            reason: format!("远端启动 ComfyUI 失败：{out}"),
        })
    }

    /// 停止指定端口的 ComfyUI：按模板独占端口精确匹配本 bundle 的关闭脚本。
    /// 各 bundle 的端口与关闭脚本一一对应，绝不跨 bundle 或跨 H3 误杀。
    fn stop_on_port(&self, target: &SshTarget, workdir: &str, port: u16) -> MnResult<()> {
        let wd = workdir.trim_end_matches('/');
        let guan_bi = comfyui_bundle::guan_bi_script(wd);
        let pid_file = format!("{wd}/comfyui-{port}.pid");
        let mut generic_stops = String::new();
        for spec in comfyui_bundle::COMFY_BUNDLES {
            if spec.port != port {
                continue;
            }
            generic_stops.push_str(&format!(
                "if [ -f {stop} ]; then\n  bash {stop} >/dev/null 2>&1 || true\n  rm -f {pid_file} 2>/dev/null || true\n  echo stopped\n  exit 0\nfi\n",
                stop = shell_quote(&spec.guan_bi_script(wd)),
                pid_file = shell_quote(&pid_file),
            ));
        }
        let script = format!(
            r#"#!/usr/bin/env bash
set -u
{generic_stops}if [ -f {guan_bi} ]; then
  bash {guan_bi} >/dev/null 2>&1 || true
fi
PIDS=''
if [ -f {pid_file} ]; then
  P=$(cat {pid_file} 2>/dev/null || true)
  if [ -n "$P" ] && kill -0 "$P" 2>/dev/null; then PIDS="$PIDS $P"; fi
fi
for p in $(pgrep -f '[h]3_launcher.py|[m]ain.py.*--port {port}' 2>/dev/null); do PIDS="$PIDS $p"; done
PIDS=$(printf '%s\n' $PIDS | sort -u)
if [ -z "$PIDS" ]; then rm -f {pid_file} 2>/dev/null || true; echo stopped; exit 0; fi
kill -TERM $PIDS 2>/dev/null || true
sleep 5
kill -KILL $PIDS 2>/dev/null || true
sleep 1
STILL=''
for P in $PIDS; do if kill -0 "$P" 2>/dev/null; then STILL="$STILL $P"; fi; done
if [ -n "$STILL" ]; then echo "still-running:$STILL"; exit 1; fi
rm -f {pid_file} 2>/dev/null || true
echo stopped"#,
            generic_stops = generic_stops,
            guan_bi = shell_quote(&guan_bi),
            pid_file = shell_quote(&pid_file),
            port = port,
        );
        let script_path = format!("{wd}/stop-comfyui-{port}.sh");
        comfyui_bundle::run_remote_command(
            target,
            &format!(
                "cat > {script_path} << 'COMFYUI_STOP_EOF'\n{script}\nCOMFYUI_STOP_EOF\nbash {script_path}",
            ),
            90,
        )?;
        Ok(())
    }

    fn stop(&self, target: &SshTarget, workdir: &str) -> MnResult<()> {
        self.stop_on_port(target, workdir, self.port)
    }

    /// 启动失败诊断：启动日志 + 自启日志 + 安装日志 + GPU 摘要。
    fn start_diagnostics(&self, target: &SshTarget, workdir: &str, port: u16) -> MnResult<String> {
        let wd = workdir.trim_end_matches('/');
        let cmd = format!(
            "echo '--- comfyui-{port}.log ---'; tail -30 {log} 2>/dev/null || true; \
             echo '--- YYZS_qi_dong.log ---'; tail -20 {wd}/start.d/log/YYZS_qi_dong.log 2>/dev/null || true; \
             echo '--- install.log ---'; tail -20 {wd}/h3-install-logs/install.log 2>/dev/null || true; \
             echo '--- nvidia-smi ---'; nvidia-smi --query-gpu=name,memory.used,memory.total --format=csv 2>/dev/null || true",
            port = port,
            log = shell_quote(&format!("{wd}/comfyui-{port}.log")),
            wd = shell_quote(wd),
        );
        let tail =
            remote::ssh_exec(target, &cmd, 30).unwrap_or_else(|_| "(远端诊断失败)".to_string());
        Ok(format!("ComfyUI 未就绪（端口 {port}）：\n{tail}"))
    }

    /// 三路并集判活：pid 文件 → 本 bundle 的 `main.py`（或 H3 `h3_launcher.py`）→ 端口监听。
    fn is_running(&self, target: &SshTarget, workdir: &str, port: u16) -> MnResult<bool> {
        let wd = workdir.trim_end_matches('/');
        let pid_file = format!("{wd}/comfyui-{port}.pid");
        let own_launcher = format!("{wd}/ComfyUI/h3_launcher.py");
        let listen = remote::listening_probe(port);
        let cmd = if let Some(spec) = Self::spec_for_port(port) {
            let start_script = spec.qi_dong_script(wd);
            let comfy_dir = spec.comfy_dir(wd);
            format!(
                "if [ -f {start_script} ]; then \
                   if [ -f {pid_file} ] && kill -0 $(cat {pid_file} 2>/dev/null) 2>/dev/null; then echo yes; exit 0; fi; \
                   if pgrep -f '{comfy_dir}/main.py.*--port {port}' >/dev/null 2>&1; then echo yes; exit 0; fi; \
                   if {listen}; then echo yes; else echo no; fi; \
                 fi; echo no",
                start_script = shell_quote(&start_script),
                comfy_dir = comfy_dir,
                pid_file = shell_quote(&pid_file),
                port = port,
                listen = listen,
            )
        } else {
            format!(
                "if [ -f {pid_file} ] && kill -0 $(cat {pid_file} 2>/dev/null) 2>/dev/null; then echo yes; exit 0; fi; \
                 if pgrep -f '{own_launcher}' >/dev/null 2>&1; then echo yes; exit 0; fi; \
                 if pgrep -f '[m]ain.py.*--port {port}' >/dev/null 2>&1; then echo yes; exit 0; fi; \
                 if {listen}; then echo yes; else echo no; fi",
                pid_file = shell_quote(&pid_file),
                own_launcher = own_launcher,
                port = port,
                listen = listen,
            )
        };
        let out = remote::ssh_exec(target, &cmd, 60)?;
        Ok(out.trim() == "yes")
    }

    fn tls_enabled(&self, _requested: bool) -> bool {
        false
    }

    fn tls_ready(&self, _target: &SshTarget, _workdir: &str) -> bool {
        false
    }

    fn ready_budget_secs(&self, _model_size_bytes: u64) -> u64 {
        // 121.72GB 权威权重 + DynamicVRAM 流式装载，首次给 15 分钟预算
        900
    }

    fn health_poll_slice_secs(&self, _model_size_bytes: u64) -> u64 {
        30
    }

    fn health_poll_hint(&self, _model_size_bytes: u64) -> String {
        "ComfyUI 加载扩散模型 / VAE 权重中".to_string()
    }

    /// 本地隧道探活：ComfyUI 无 API Key、不支持 TLS，探测 `/system_stats`。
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
            "/system_stats",
            std::time::Duration::from_secs(3),
        )
    }

    /// 队列探针：`/queue` 的 `queue_running` / `queue_pending` 非空即 Busy。
    fn probe_activity(
        &self,
        host: &str,
        local_port: u16,
        _api_key: Option<&str>,
        tls: bool,
    ) -> mangosteen_core::monitor::ActivityState {
        use mangosteen_core::monitor::ActivityState;
        let Some((status, body)) = mangosteen_platform::process::http_get_local(
            mangosteen_platform::process::HttpGetLocalParams {
                host,
                port: local_port,
                path: "/queue",
                token: "",
                per_op: std::time::Duration::from_secs(2),
                max_bytes: 64 * 1024,
                tls,
            },
        ) else {
            return ActivityState::Unknown;
        };
        if status != 200 {
            return ActivityState::Unknown;
        }
        match serde_json::from_str::<serde_json::Value>(&body) {
            Ok(v) => {
                let busy = v
                    .get("queue_running")
                    .and_then(|x| x.as_array())
                    .is_some_and(|a| !a.is_empty())
                    || v.get("queue_pending")
                        .and_then(|x| x.as_array())
                        .is_some_and(|a| !a.is_empty());
                if busy {
                    ActivityState::Busy
                } else {
                    ActivityState::Idle
                }
            }
            Err(_) => ActivityState::Unknown,
        }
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
                "curl -s http://127.0.0.1:{port}/system_stats >/dev/null 2>&1 && echo ready || echo not_ready"
            ),
            url: format!("http://127.0.0.1:{port}/system_stats"),
            ready_budget_secs: self.ready_budget_secs(0),
            needs_api_key: false,
        }
    }
}

// --------------------------------------------------------------------------- 工具

/// 仅在需要时加单引号（防 shell 注入）。
fn shell_quote(s: &str) -> String {
    if !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./:=@".contains(c))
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
    fn engine_and_capabilities() {
        let engine = ComfyUIEngine::new();
        assert_eq!(engine.engine(), InferenceEngine::ComfyUI);
        let caps = engine.capabilities();
        assert_eq!(caps.health_path, "/system_stats");
        assert_eq!(caps.default_port, 8188);
        assert!(!caps.supports_tls);
        assert!(!caps.supports_model_path);
    }

    #[test]
    fn launch_config_uses_bundle_start_script() {
        let engine = ComfyUIEngine::new();
        let plan = test_plan(vec![]);
        let cfg = engine.launch_config(&plan, "0.0.0.0", 8188);
        assert_eq!(cfg.args[0], "start.d/YYZS_qi_dong.sh");
        assert!(cfg.args.windows(2).any(|w| w == ["--port", "8188"]));
        assert!(cfg.api_key.is_none());
    }

    #[test]
    fn parse_port_from_args() {
        let args = vec![
            "start.d/YYZS_qi_dong.sh".into(),
            "--listen".into(),
            "127.0.0.1".into(),
            "--port".into(),
            "9000".into(),
        ];
        assert_eq!(ComfyUIEngine::port_from_args(&args), 9000);
        assert_eq!(ComfyUIEngine::port_from_args(&[]), 8188);
    }

    #[test]
    fn model_download_dir_uses_comfyui_layout() {
        let engine = ComfyUIEngine::new();
        assert_eq!(
            engine.model_download_dir("/home/deploy/mangosteen", &[]),
            "/home/deploy/mangosteen/ComfyUI/models"
        );
        assert_eq!(
            engine.model_download_dir(
                "/home/deploy/mangosteen",
                &["--comfyui-bundle".into(), "sdxl-replica-bundle".into()]
            ),
            "/home/deploy/mangosteen/ComfyUI-sdxl/models"
        );
    }

    #[test]
    fn sdxl_paths_and_port_are_isolated_from_h3() {
        let wd = "/home/deploy/mangosteen";
        assert_ne!(
            comfyui_bundle::qi_dong_script(wd),
            comfyui_bundle::sdxl_qi_dong_script(wd)
        );
        assert_ne!(
            comfyui_bundle::guan_bi_script(wd),
            comfyui_bundle::sdxl_guan_bi_script(wd)
        );
        assert_ne!(format!("{wd}/ComfyUI"), comfyui_bundle::sdxl_comfy_dir(wd));
        let engine = ComfyUIEngine::new();
        assert_eq!(engine.declared_port(&[]), None);
        assert_eq!(
            engine.declared_port(&["--comfyui-port".into(), "8189".into()]),
            Some(8189)
        );
        assert_eq!(ComfyUIEngine::template_port(&[]), 8189);
    }

    #[test]
    fn batch_two_bundles_are_isolated_from_h3_and_each_other() {
        let wd = "/home/deploy/mangosteen";
        let bundle_ids = [
            "sdxl-replica-bundle",
            "zimage-replica-bundle",
            "qwen-edit-replica-bundle",
        ];
        let mut dirs = std::collections::HashSet::new();
        let mut ports = std::collections::HashSet::new();
        let mut starts = std::collections::HashSet::new();
        let mut stops = std::collections::HashSet::new();
        let engine = ComfyUIEngine::new();
        for id in bundle_ids {
            let args = vec!["--comfyui-bundle".into(), id.into()];
            assert!(ComfyUIEngine::is_generic(&args), "{id} 应走通用 bundle");
            let spec = comfyui_bundle::comfy_bundle_spec(id).expect("规格存在");
            assert!(dirs.insert(spec.comfy_dir(wd)), "ComfyUI 目录冲突：{id}");
            assert!(ports.insert(spec.port), "端口冲突：{id}");
            assert_eq!(
                engine.declared_port(&["--comfyui-port".into(), spec.port.to_string()]),
                Some(spec.port)
            );
            assert!(starts.insert(spec.qi_dong_script(wd)), "启动脚本冲突：{id}");
            assert!(stops.insert(spec.guan_bi_script(wd)), "关闭脚本冲突：{id}");
            assert_eq!(
                engine.model_download_dir(wd, &args),
                format!("{}/models", spec.comfy_dir(wd))
            );
            assert_eq!(
                ComfyUIEngine::spec_for_port(spec.port).map(|s| s.bundle_id),
                Some(id)
            );
        }
        assert_eq!(dirs.len(), 3);
        assert!(!dirs.contains(&format!("{wd}/ComfyUI")), "不得触碰 H3 目录");
    }

    #[test]
    fn model_provisioning_is_framework_for_heartbeat_protection() {
        let engine = ComfyUIEngine::new();
        assert_eq!(engine.model_provisioning(&[]), ModelProvisioning::Framework);
        assert_eq!(engine.ready_budget_secs(0), 900);
    }

    #[test]
    fn shell_quote_escapes_unsafe_chars() {
        assert_eq!(
            shell_quote("/home/deploy/mangosteen"),
            "/home/deploy/mangosteen"
        );
        assert_eq!(shell_quote("a'b"), "'a'\"'\"'b'");
    }

    fn test_plan(extra_args: Vec<String>) -> LocalPlan {
        LocalPlan {
            model_path: "/models/minimax-h3".to_string(),
            context_size: 4096,
            threads: 8,
            batch_size: 1,
            gpu_layers: 99,
            kv_cache_type_k: mangosteen_core::estimate::KvCacheType::F16,
            kv_cache_type_v: mangosteen_core::estimate::KvCacheType::F16,
            flash_attention: true,
            use_mmap: true,
            use_mlock: false,
            port: 8188,
            host: "127.0.0.1".into(),
            engine: InferenceEngine::ComfyUI,
            mmproj_path: None,
            draft_model_path: None,
            draft_gpu_layers: None,
            draft_cache_type_k: None,
            draft_cache_type_v: None,
            spec_type: None,
            model_alias: None,
            resolved_args: Vec::new(),
            auxiliary_downloads: Vec::new(),
            extra_args,
            api_key: None,
        }
    }
}
