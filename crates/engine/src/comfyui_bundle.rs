//! MiniMax-H3 ComfyUI 内嵌部署载荷（军规二 · 单一真相源）。
//!
//! 已验证的一键复刻包 `deploy-bundle.tar.gz` 在编译期 `include_bytes!`
//! 内嵌进 `mangosteen-engine`，部署时经 SSH stdin 上传、SHA256 校验后
//! 解包到 `{workdir}/h3-deploy` 并幂等执行 `install.sh`。
//!
//! ## 为什么不把安装逻辑翻译成 Rust
//!
//! 该 bundle 已在 3090 真机完成 5s 7/7 全量出片验收，含 18 个插件精确
//! commit、10 个权威权重、7 个作者工作流、sm_86 triton 显存修复与
//! `StringFormat` RCE 加固。在 Rust 侧重写会形成双源漂移，违反军规十一。
//!
//! ## 与三大 LLM 框架的隔离
//!
//! - 所有路径通过 `WORKSPACE_DIR={workdir}` 参数化，默认落在 mangosteen
//!   的独立 workdir，不写平台 `/workspace` 与 supervisor 配置；
//! - 唯一例外是平台开机自启 `/start.d/YYZS_qi_dong.sh`：托管部署会把它
//!   接管为指向 `{workdir}/ComfyUI` 的脚本，并在启动前精确清理 8188 上的
//!   旧 ComfyUI 实例，确保实例重启后自动拉起的是本次部署；
//! - `PRESERVE_PLATFORM_SERVICES=1` 保留平台既有 8888/8889 与 `/entrypoint.sh`；
//! - 仅 8188 端口由 `guan_bi.sh` 精确清理，不触碰 8080 / 8000。

use mangosteen_core::{MnError, MnResult};

use crate::remote::{self, SshTarget};

/// 编译期内嵌的已验证一键复刻包（6.0 MB / 39 文件）。
pub const H3_REPLICA_BUNDLE: &[u8] = include_bytes!("../assets/h3-replica/deploy-bundle.tar.gz");

/// 内嵌包 SHA256（`bash package.sh` 产出时固化），上传后远端强校验。
pub const H3_REPLICA_BUNDLE_SHA256: &str =
    "31286d1031e2739f04beae925b8d8c5fb1fb2e96b64a88960a305cb31d0ef843";

/// 第一批一键复刻：SDXL Base ComfyUI 通用载荷（由 `scripts/one-click-media` 生成）。
pub const SDXL_REPLICA_BUNDLE: &[u8] =
    include_bytes!("../assets/sdxl-replica/deploy-bundle.tar.gz");

/// SDXL 载荷 SHA256（`bash scripts/one-click-media/build-bundles.sh` 固化）。
pub const SDXL_REPLICA_BUNDLE_SHA256: &str =
    "97e2287fdefd36b859bdb26886c37d0859bf67bc4cd65fd1cce5d3d48054d56a";

/// 第二批一键复刻：Z-Image-Turbo ComfyUI 通用载荷。
pub const ZIMAGE_REPLICA_BUNDLE: &[u8] =
    include_bytes!("../assets/zimage-replica/deploy-bundle.tar.gz");

/// Z-Image-Turbo 载荷 SHA256。
pub const ZIMAGE_REPLICA_BUNDLE_SHA256: &str =
    "95b4584baadc21a1c8b64b42c1eb27b79bdf0dcf47cba27abc7e2b03fcab7354";

/// 第二批一键复刻：Qwen-Image-Edit-2511 ComfyUI 通用载荷。
pub const QWEN_EDIT_REPLICA_BUNDLE: &[u8] =
    include_bytes!("../assets/qwen-edit-replica/deploy-bundle.tar.gz");

/// Qwen-Image-Edit-2511 载荷 SHA256。
pub const QWEN_EDIT_REPLICA_BUNDLE_SHA256: &str =
    "ef842da66b2800e7a1bb975116e6cc6505f850b83d78e7bec7f32f4df0bf77bf";

/// 第二批一键复刻：CosyVoice3-0.5B 独立音频运行时载荷。
pub const COSVOICE3_RUNTIME_BUNDLE: &[u8] =
    include_bytes!("../assets/cosyvoice3-runtime/deploy-bundle.tar.gz");

/// CosyVoice3 运行时载荷 SHA256。
pub const COSVOICE3_RUNTIME_BUNDLE_SHA256: &str =
    "bd63e34cc5610d96136708c71b5837e7ad247eb490a4fc5a92e5c70831f87d32";

/// 通用内嵌部署载荷描述（编译期字节 + SHA256 + 远端解包目录）。
#[derive(Debug, Clone, Copy)]
pub struct NamedBundle {
    pub name: &'static str,
    pub dir: &'static str,
    pub bytes: &'static [u8],
    pub sha256: &'static str,
}

pub const H3_BUNDLE: NamedBundle = NamedBundle {
    name: "h3-replica",
    dir: "h3-deploy",
    bytes: H3_REPLICA_BUNDLE,
    sha256: H3_REPLICA_BUNDLE_SHA256,
};

pub const SDXL_BUNDLE: NamedBundle = NamedBundle {
    name: "sdxl-replica",
    dir: "sdxl-deploy",
    bytes: SDXL_REPLICA_BUNDLE,
    sha256: SDXL_REPLICA_BUNDLE_SHA256,
};

pub const ZIMAGE_BUNDLE: NamedBundle = NamedBundle {
    name: "zimage-replica",
    dir: "zimage-deploy",
    bytes: ZIMAGE_REPLICA_BUNDLE,
    sha256: ZIMAGE_REPLICA_BUNDLE_SHA256,
};

pub const QWEN_EDIT_BUNDLE: NamedBundle = NamedBundle {
    name: "qwen-edit-replica",
    dir: "qwen-edit-deploy",
    bytes: QWEN_EDIT_REPLICA_BUNDLE,
    sha256: QWEN_EDIT_REPLICA_BUNDLE_SHA256,
};

pub const COSVOICE3_BUNDLE: NamedBundle = NamedBundle {
    name: "cosyvoice3-runtime",
    dir: "cosyvoice3-deploy",
    bytes: COSVOICE3_RUNTIME_BUNDLE,
    sha256: COSVOICE3_RUNTIME_BUNDLE_SHA256,
};

/// 通用 ComfyUI 一键载荷的目录/端口/启停脚本规格（每条路径完全独立）。
///
/// 引擎插件只按 `--comfyui-bundle` 查表，不出现任何模型家族名硬编码。
#[derive(Debug, Clone, Copy)]
pub struct ComfyBundleSpec {
    pub bundle: &'static NamedBundle,
    pub bundle_id: &'static str,
    pub comfy_dir_name: &'static str,
    pub start_d_name: &'static str,
    pub guan_bi_name: &'static str,
    pub port: u16,
}

impl ComfyBundleSpec {
    pub fn comfy_dir(&self, workdir: &str) -> String {
        format!("{}/{}", workdir.trim_end_matches('/'), self.comfy_dir_name)
    }

    pub fn qi_dong_script(&self, workdir: &str) -> String {
        format!(
            "{}/{}/YYZS_qi_dong.sh",
            workdir.trim_end_matches('/'),
            self.start_d_name
        )
    }

    pub fn guan_bi_script(&self, workdir: &str) -> String {
        format!("{}/{}", workdir.trim_end_matches('/'), self.guan_bi_name)
    }
}

/// 全部通用 ComfyUI bundle 规格（H3 走保留的专属路径，不在此表内）。
pub static COMFY_BUNDLES: &[ComfyBundleSpec] = &[
    ComfyBundleSpec {
        bundle: &SDXL_BUNDLE,
        bundle_id: "sdxl-replica-bundle",
        comfy_dir_name: "ComfyUI-sdxl",
        start_d_name: "sdxl-start.d",
        guan_bi_name: "sdxl-guan-bi.sh",
        port: 8189,
    },
    ComfyBundleSpec {
        bundle: &ZIMAGE_BUNDLE,
        bundle_id: "zimage-replica-bundle",
        comfy_dir_name: "ComfyUI-zimage",
        start_d_name: "zimage-start.d",
        guan_bi_name: "zimage-guan-bi.sh",
        port: 8190,
    },
    ComfyBundleSpec {
        bundle: &QWEN_EDIT_BUNDLE,
        bundle_id: "qwen-edit-replica-bundle",
        comfy_dir_name: "ComfyUI-qwen-edit",
        start_d_name: "qwen-edit-start.d",
        guan_bi_name: "qwen-edit-guan-bi.sh",
        port: 8191,
    },
];

/// 按 `--comfyui-bundle` 查找通用载荷规格。
pub fn comfy_bundle_spec(bundle_id: &str) -> Option<&'static ComfyBundleSpec> {
    COMFY_BUNDLES
        .iter()
        .find(|s| s.bundle_id == bundle_id.trim())
}

/// 安装与验收选项（由模板 `extra_args` / `gpu_model` 解析）。
#[derive(Debug, Clone, Default)]
pub struct H3InstallOptions {
    /// 仅安装引擎与节点，不下载权重（download_engine 阶段为 true）。
    pub skip_models: bool,
    /// 不由 bundle 自动拉起服务（由 mangosteen 生命周期统一 start）。
    pub no_auto_start: bool,
    /// 验收时长（5 / 10 / 15 秒）。
    pub duration: u8,
    /// 是否执行 7 工作流全量出片验收。
    pub accept: bool,
    /// 验收标签（3090 / 4090 / 空表示自动）。
    pub tag: String,
}

impl H3InstallOptions {
    /// 创建引擎安装阶段选项。
    pub fn engine_only() -> Self {
        Self {
            skip_models: true,
            no_auto_start: true,
            ..Self::default()
        }
    }
}

/// 从模板 `extra_args` 解析 H3 选项（`--h3-duration N`、`--h3-accept`）。
pub fn parse_h3_options(extra_args: &[String]) -> H3InstallOptions {
    let mut opts = H3InstallOptions::default();
    let mut iter = extra_args.iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--h3-duration" => {
                if let Some(v) = iter.next().and_then(|s| s.parse::<u8>().ok()) {
                    if (5..=15).contains(&v) {
                        opts.duration = v;
                    }
                }
            }
            "--h3-accept" => opts.accept = true,
            _ => {}
        }
    }
    if opts.duration == 0 {
        opts.duration = 5;
    }
    opts
}

/// 按 GPU 型号生成验收标签。
pub fn h3_tag(gpu_model: Option<&str>) -> String {
    let g = gpu_model.unwrap_or("").to_ascii_lowercase();
    if g.contains("3090") {
        "3090".into()
    } else if g.contains("4090") {
        "4090".into()
    } else {
        String::new()
    }
}

/// bundle 生成的启动脚本（内部 `exec "$PYTHON_BIN" "$COMFY_DIR/h3_launcher.py"`）。
pub fn qi_dong_script(workdir: &str) -> String {
    format!("{}/start.d/YYZS_qi_dong.sh", workdir.trim_end_matches('/'))
}

/// 优云智算平台开机自启脚本路径（`/entrypoint.sh` 执行该目录）。
pub const PLATFORM_START_D: &str = "/start.d";

/// 生成平台开机自启接管命令：确保重启后由本 workdir 的 ComfyUI 独有 8188。
pub(crate) fn install_platform_autostart_command(wd: &str) -> String {
    let qi_dong = qi_dong_script(wd);
    let comfy_dir = format!("{wd}/ComfyUI");
    let target = format!("{PLATFORM_START_D}/YYZS_qi_dong.sh");
    format!(
        "if [ -d {start_d} ]; then\n\
           cp -f {src} {dst} && chmod +x {dst}\n\
           grep -q 'COMFY_DIR=\"{comfy_dir}\"' {dst} || {{ echo '平台自启接管失败' >&2; exit 1; }}\n\
           echo 'platform_autostart_ready'\n\
         fi\n",
        start_d = shell_quote(PLATFORM_START_D),
        src = shell_quote(&qi_dong),
        dst = shell_quote(&target),
        comfy_dir = comfy_dir,
    )
}

/// bundle 生成的关闭清理脚本（严格按 8188 LISTEN inode 与进程名清理）。
pub fn guan_bi_script(workdir: &str) -> String {
    format!("{}/guan_bi.sh", workdir.trim_end_matches('/'))
}

/// SDXL 独立 bundle 的启动脚本（不复用 H3 的 `start.d/YYZS_qi_dong.sh`）。
pub fn sdxl_qi_dong_script(workdir: &str) -> String {
    let wd = workdir.trim_end_matches('/');
    format!("{wd}/sdxl-start.d/YYZS_qi_dong.sh")
}

/// SDXL 独立 bundle 的关闭脚本（不复用 H3 的 `guan_bi.sh`）。
pub fn sdxl_guan_bi_script(workdir: &str) -> String {
    let wd = workdir.trim_end_matches('/');
    format!("{wd}/sdxl-guan-bi.sh")
}

/// SDXL 独立 bundle 的 ComfyUI 内核目录（不复用 H3 的 `ComfyUI`）。
pub fn sdxl_comfy_dir(workdir: &str) -> String {
    let wd = workdir.trim_end_matches('/');
    format!("{wd}/ComfyUI-sdxl")
}

/// 生成 bundle 所需的全部环境变量导出语句（参数化到 workdir，零系统污染）。
///
/// `MODELS_ROOT` 故意不导出：由 bundle 的 `lib/config.sh` 在**远端**自动探测
/// 同构 UPFS 只读共享权重库（`/model/ModelScope/Comfy-Org/MiniMax-H3`），实现零下载复用。
pub fn h3_env_exports(workdir: &str) -> String {
    let wd = workdir.trim_end_matches('/');
    format!(
        "export WORKSPACE_DIR={wd}\n\
         export COMFY_DIR={wd}/ComfyUI\n\
         export VENV_DIR={wd}/venv-h3\n\
         export MODELS_CACHE_ROOT={wd}/models\n\
         export START_D={wd}/start.d\n\
         export LOG_DIR={wd}/h3-install-logs\n\
         export ENV_FILE={wd}/.h3_env\n\
         export MANIFEST_FILE={wd}/h3-install-manifest.txt\n\
         export PRESERVE_PLATFORM_SERVICES=1\n"
    )
}

/// 幂等确保 bundle 已上传解包且 SHA256 一致，返回 `install.sh` 绝对路径。
pub fn ensure_bundle_installed(target: &SshTarget, workdir: &str) -> MnResult<String> {
    let wd = workdir.trim_end_matches('/');
    let install_sh = format!("{wd}/h3-deploy/install.sh");
    let marker = format!("{wd}/h3-deploy/.bundle-sha256");
    let check = format!(
        "test -x {install_sh} && test -f {marker} && grep -q {sha} {marker} && echo yes || echo no",
        install_sh = shell_quote(&install_sh),
        marker = shell_quote(&marker),
        sha = shell_quote(H3_REPLICA_BUNDLE_SHA256),
    );
    if remote::ssh_exec(target, &check, 30)
        .map(|o| o.trim() == "yes")
        .unwrap_or(false)
    {
        return Ok(install_sh);
    }
    upload_bundle(target, wd)?;
    Ok(install_sh)
}

/// 上传内嵌 bundle 并执行 SHA256 校验 + 解包。
fn upload_bundle(target: &SshTarget, wd: &str) -> MnResult<()> {
    let b64 = base64_encode(H3_REPLICA_BUNDLE);
    let b64_path = format!("{wd}/h3-deploy.b64");
    remote::ssh_exec_with_stdin(
        target,
        &format!("cat > {}", shell_quote(&b64_path)),
        b64.into_bytes(),
        600,
    )?;

    let unpack = unpack_command(wd);
    let out = remote::ssh_exec(target, &unpack, 600)?;
    if !out.contains("bundle_ready") {
        return Err(MnError::Network {
            stage: "解包 H3 部署包".to_string(),
            reason: format!("远端解包未返回 bundle_ready：{}", out.trim()),
        });
    }
    Ok(())
}

/// 生成远端解包与 SHA256 强校验命令（校验 base64 解码后的 tar.gz 实体，
/// 而非 base64 文本本身）。
pub(crate) fn unpack_command(wd: &str) -> String {
    let wd = wd.trim_end_matches('/');
    let b64 = format!("{wd}/h3-deploy.b64");
    let archive = format!("{wd}/h3-deploy.tar.gz");
    let deploy = format!("{wd}/h3-deploy");
    let marker = format!("{deploy}/.bundle-sha256");
    let install_sh = format!("{deploy}/install.sh");
    format!(
        "set -e\n\
         cd {wd}\n\
         base64 -d {b64} > {archive}\n\
         printf '%s  %s\\n' '{sha}' {archive} | sha256sum -c -\n\
         rm -rf {deploy}\n\
         mkdir -p {deploy}\n\
         tar -xzf {archive} -C {deploy}\n\
         printf '%s\\n' '{sha}' > {marker}\n\
         chmod +x {install_sh}\n\
         rm -f {b64} {archive}\n\
         echo bundle_ready",
        wd = shell_quote(wd),
        sha = H3_REPLICA_BUNDLE_SHA256,
        b64 = shell_quote(&b64),
        archive = shell_quote(&archive),
        deploy = shell_quote(&deploy),
        marker = shell_quote(&marker),
        install_sh = shell_quote(&install_sh),
    )
}

/// 生成远端安装脚本内容（幂等；失败写 status 文件，成功写 OK）。
fn build_install_script(
    wd: &str,
    install_sh: &str,
    status_path: &str,
    opts: &H3InstallOptions,
    target: &SshTarget,
) -> String {
    let mut script = String::from("set -e\n");
    script.push_str(&format!(
        "trap 'echo \"FAIL:$?\" > {}' ERR\n",
        shell_quote(status_path)
    ));
    script.push_str(&h3_env_exports(wd));
    script.push_str("export AUTO_START=0\n");
    if opts.skip_models {
        script.push_str("export SKIP_MODEL_DOWNLOAD=1\n");
    }
    script.push_str(&format!(
        "bash {} --no-auto-start\n",
        shell_quote(install_sh)
    ));
    // 部署流程固化：接管平台开机自启，避免重启后旧 /workspace ComfyUI 抢占 8188。
    script.push_str(&install_platform_autostart_command(wd));
    if !opts.skip_models && opts.accept {
        // 验收脚本要求 ComfyUI :8188 已就绪；此时 mangosteen 尚未进入
        // start 阶段，故先用 bundle 生成的 qi_dong.sh 幂等拉起并等待
        // /system_stats 就绪（最多 900s，覆盖 121.72GB 权重首次装载）。
        script.push_str(&format!(
            "if ! curl -sf --max-time 5 http://127.0.0.1:8188/system_stats >/dev/null 2>&1; then\n\
               setsid nohup bash {qi_dong} >> {log} 2>&1 < /dev/null &\n\
             fi\n\
             for i in $(seq 1 180); do\n\
               if curl -sf --max-time 5 http://127.0.0.1:8188/system_stats >/dev/null 2>&1; then break; fi\n\
               sleep 5\n\
             done\n\
             curl -sf --max-time 5 http://127.0.0.1:8188/system_stats >/dev/null 2>&1 || {{ echo 'ComfyUI 未就绪，无法执行 7 工作流验收' >&2; exit 1; }}\n",
            qi_dong = shell_quote(&qi_dong_script(wd)),
            log = shell_quote(&format!("{wd}/comfyui-8188.log")),
        ));
        let mut acc = format!(
            "bash {} --duration {}",
            shell_quote(&format!("{wd}/h3-deploy/acceptance/run_acceptance.sh")),
            opts.duration
        );
        if !opts.tag.is_empty() {
            acc.push_str(&format!(" --tag {}", shell_quote(&opts.tag)));
        }
        script.push_str(&acc);
        script.push('\n');
    }
    // 统一把产物属主归回 SSH 登录用户：无论本次以 root(su) 还是 deploy
    // 执行，都保证后续 output/input 可写且 git 不触发 dubious ownership。
    script.push_str(&format!(
        "chown -R {u}:{u} {wd} 2>/dev/null || true\n",
        u = shell_quote(&target.user),
        wd = shell_quote(wd)
    ));
    script.push_str(&format!("echo OK > {}\n", shell_quote(status_path)));
    script
}

/// 执行 bundle 安装（可选权重与验收），返回合并后的远端输出。
///
/// 采用「远端 setsid 后台执行 + 短 SSH 会话轮询」：torch/插件/121GB 权重/
/// 7 工作流验收可长达 1~2 小时，单条长 SSH 会话易被平台 NAT 或 sshd 掐断；
/// 拆成短会话后，安装进程与 SSH 生命周期解耦，瞬时断连可自动重连，同时
/// 编排层 30s 心跳线程持续保活台账。
pub fn run_install(target: &SshTarget, workdir: &str, opts: &H3InstallOptions) -> MnResult<String> {
    let wd = workdir.trim_end_matches('/');
    let install_sh = ensure_bundle_installed(target, wd)?;
    let deploy = format!("{wd}/h3-deploy");
    let script_path = format!("{deploy}/.run-install.sh");
    let status_path = format!("{deploy}/.run-install.status");
    let pid_path = format!("{deploy}/.run-install.pid");
    let log_path = format!("{wd}/h3-install-logs/run-install.log");
    let script = build_install_script(wd, &install_sh, &status_path, opts, target);

    let launch = format!(
        "mkdir -p {logs}\n\
         rm -f {status} {pid}\n\
         cat > {script} << 'H3_INSTALL_EOF'\n{body}\nH3_INSTALL_EOF\n\
         chmod +x {script}\n\
         setsid nohup bash {script} > {log} 2>&1 < /dev/null &\n\
         echo $! > {pid}\n\
         echo launched",
        logs = shell_quote(&format!("{wd}/h3-install-logs")),
        status = shell_quote(&status_path),
        pid = shell_quote(&pid_path),
        script = shell_quote(&script_path),
        log = shell_quote(&log_path),
        body = script,
    );
    let out = run_remote_command(target, &launch, 120)?;
    if !out.contains("launched") {
        return Err(MnError::Network {
            stage: "启动 H3 后台安装".to_string(),
            reason: format!("未返回 launched：{}", out.trim()),
        });
    }

    let probe = format!(
        "if [ -f {status} ]; then cat {status}; \
         elif [ -f {pid} ] && kill -0 $(cat {pid} 2>/dev/null) 2>/dev/null; then echo RUNNING; \
         else echo 'FAIL:process_exited'; fi",
        status = shell_quote(&status_path),
        pid = shell_quote(&pid_path),
    );
    let tail_cmd = format!("tail -30 {} 2>/dev/null || true", shell_quote(&log_path));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(7200);
    let mut consecutive_errors: u32 = 0;
    while std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_secs(20));
        match run_remote_command(target, &probe, 60) {
            Ok(state) => {
                consecutive_errors = 0;
                match state.trim() {
                    "OK" => {
                        return Ok(run_remote_command(target, &tail_cmd, 60).unwrap_or_default())
                    }
                    "RUNNING" => continue,
                    other => {
                        let tail = run_remote_command(target, &tail_cmd, 60).unwrap_or_default();
                        return Err(MnError::Network {
                            stage: "MiniMax-H3 安装与验收".to_string(),
                            reason: format!("远端安装失败（{other}），日志尾部：{tail}"),
                        });
                    }
                }
            }
            Err(e) => {
                // 短会话可能被平台瞬时掐断，允许连续 10 次重连；安装进程在远端独立运行
                consecutive_errors += 1;
                if consecutive_errors >= 10 {
                    return Err(e);
                }
            }
        }
    }
    Err(MnError::Network {
        stage: "MiniMax-H3 安装与验收".to_string(),
        reason: "等待远端安装超过 7200s 未完成".to_string(),
    })
}

/// 通用一键载荷：幂等确保已上传解包且 SHA256 一致，返回 `install.sh` 路径。
pub fn ensure_named_bundle_installed(
    asset: &NamedBundle,
    target: &SshTarget,
    workdir: &str,
) -> MnResult<String> {
    let wd = workdir.trim_end_matches('/');
    let install_sh = format!("{wd}/{}/install.sh", asset.dir);
    let marker = format!("{wd}/{}/.bundle-sha256", asset.dir);
    let check = format!(
        "test -x {install_sh} && test -f {marker} && grep -q {sha} {marker} && echo yes || echo no",
        install_sh = shell_quote(&install_sh),
        marker = shell_quote(&marker),
        sha = shell_quote(asset.sha256),
    );
    if remote::ssh_exec(target, &check, 30)
        .map(|o| o.trim() == "yes")
        .unwrap_or(false)
    {
        return Ok(install_sh);
    }
    let b64 = base64_encode(asset.bytes);
    let b64_path = format!("{wd}/{}.b64", asset.dir);
    remote::ssh_exec_with_stdin(
        target,
        &format!("cat > {}", shell_quote(&b64_path)),
        b64.into_bytes(),
        600,
    )?;
    let unpack = unpack_command_for(wd, asset);
    let out = remote::ssh_exec(target, &unpack, 600)?;
    if !out.contains("bundle_ready") {
        return Err(MnError::Network {
            stage: format!("解包 {} 部署包", asset.name),
            reason: format!("远端解包未返回 bundle_ready：{}", out.trim()),
        });
    }
    Ok(install_sh)
}

/// 通用载荷远端解包与 SHA256 强校验命令（校验 tar.gz 实体，而非 base64 文本）。
pub fn unpack_command_for(wd: &str, asset: &NamedBundle) -> String {
    let wd = wd.trim_end_matches('/');
    let b64 = format!("{wd}/{}.b64", asset.dir);
    let archive = format!("{wd}/{}.tar.gz", asset.dir);
    let deploy = format!("{wd}/{}", asset.dir);
    let marker = format!("{deploy}/.bundle-sha256");
    let install_sh = format!("{deploy}/install.sh");
    format!(
        "set -e\n\
         cd {wd}\n\
         base64 -d {b64} > {archive}\n\
         printf '%s  %s\\n' '{sha}' {archive} | sha256sum -c -\n\
         rm -rf {deploy}\n\
         mkdir -p {deploy}\n\
         tar -xzf {archive} -C {deploy}\n\
         printf '%s\\n' '{sha}' > {marker}\n\
         chmod +x {install_sh}\n\
         rm -f {b64} {archive}\n\
         echo bundle_ready",
        wd = shell_quote(wd),
        sha = asset.sha256,
        b64 = shell_quote(&b64),
        archive = shell_quote(&archive),
        deploy = shell_quote(&deploy),
        marker = shell_quote(&marker),
        install_sh = shell_quote(&install_sh),
    )
}

/// 通用载荷安装参数（军规十一：入参 ≤5）。
#[derive(Debug, Clone, Copy)]
pub struct NamedInstallParams<'a> {
    pub asset: &'a NamedBundle,
    pub target: &'a SshTarget,
    pub workdir: &'a str,
    /// 注入 install.sh 的环境变量（如 `AUDIO_TASK=asr`），不含密钥。
    pub env: &'a [(&'a str, &'a str)],
    /// 是否执行 `--accept` 端到端验收。
    pub accept: bool,
}

/// 执行通用一键载荷安装（短 SSH 会话轮询，复用编排层 30s 心跳保护）。
pub fn run_named_install(p: NamedInstallParams<'_>) -> MnResult<String> {
    let NamedInstallParams {
        asset,
        target,
        workdir,
        env,
        accept,
    } = p;
    let wd = workdir.trim_end_matches('/');
    let install_sh = ensure_named_bundle_installed(asset, target, wd)?;
    let deploy = format!("{wd}/{}", asset.dir);
    let script_path = format!("{deploy}/.run-install.sh");
    let status_path = format!("{deploy}/.run-install.status");
    let pid_path = format!("{deploy}/.run-install.pid");
    let log_path = format!("{wd}/{}-install.log", asset.dir);

    let mut script = String::from("set -e\n");
    script.push_str(&format!(
        "trap 'echo \"FAIL:$?\" > {}' ERR\n",
        shell_quote(&status_path)
    ));
    script.push_str(&format!("export WORKSPACE_DIR={}\n", shell_quote(wd)));
    script.push_str("export PRESERVE_PLATFORM_SERVICES=1\n");
    script.push_str("export AUTO_START=0\n");
    for (k, v) in env {
        script.push_str(&format!("export {}={}\n", k, shell_quote(v)));
    }
    script.push_str(&format!(
        "bash {} --no-auto-start{}\n",
        shell_quote(&install_sh),
        if accept { " --accept" } else { "" }
    ));
    script.push_str(&format!(
        "chown -R {u}:{u} {wd} 2>/dev/null || true\n",
        u = shell_quote(&target.user),
        wd = shell_quote(wd)
    ));
    script.push_str(&format!("echo OK > {}\n", shell_quote(&status_path)));

    let launch = format!(
        "mkdir -p {deploy}\n\
         rm -f {status} {pid}\n\
         cat > {script} << 'BUNDLE_INSTALL_EOF'\n{body}\nBUNDLE_INSTALL_EOF\n\
         chmod +x {script}\n\
         setsid nohup bash {script} > {log} 2>&1 < /dev/null &\n\
         echo $! > {pid}\n\
         echo launched",
        deploy = shell_quote(&deploy),
        status = shell_quote(&status_path),
        pid = shell_quote(&pid_path),
        script = shell_quote(&script_path),
        log = shell_quote(&log_path),
        body = script,
    );
    let out = run_remote_command(target, &launch, 120)?;
    if !out.contains("launched") {
        return Err(MnError::Network {
            stage: format!("启动 {} 后台安装", asset.name),
            reason: format!("未返回 launched：{}", out.trim()),
        });
    }
    let probe = format!(
        "if [ -f {status} ]; then cat {status}; \
         elif [ -f {pid} ] && kill -0 $(cat {pid} 2>/dev/null) 2>/dev/null; then echo RUNNING; \
         else echo 'FAIL:process_exited'; fi",
        status = shell_quote(&status_path),
        pid = shell_quote(&pid_path),
    );
    let tail_cmd = format!("tail -30 {} 2>/dev/null || true", shell_quote(&log_path));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3600);
    let mut consecutive_errors: u32 = 0;
    while std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_secs(10));
        match run_remote_command(target, &probe, 60) {
            Ok(state) => {
                consecutive_errors = 0;
                match state.trim() {
                    "OK" => {
                        return Ok(run_remote_command(target, &tail_cmd, 60).unwrap_or_default())
                    }
                    "RUNNING" => continue,
                    other => {
                        let tail = run_remote_command(target, &tail_cmd, 60).unwrap_or_default();
                        return Err(MnError::Network {
                            stage: format!("{} 安装与验收", asset.name),
                            reason: format!("远端安装失败（{other}），日志尾部：{tail}"),
                        });
                    }
                }
            }
            Err(e) => {
                consecutive_errors += 1;
                if consecutive_errors >= 10 {
                    return Err(e);
                }
            }
        }
    }
    Err(MnError::Network {
        stage: format!("{} 安装与验收", asset.name),
        reason: "等待远端安装超过 3600s 未完成".to_string(),
    })
}

/// 判断是否需要 su 提权执行安装（deploy 密钥登录 + root 提权密码场景）。
pub(crate) fn needs_privilege(target: &SshTarget) -> bool {
    if target.user == "root" {
        return false;
    }
    target
        .privilege_password
        .as_deref()
        .or(target.password.as_deref())
        .map(|p| !p.is_empty())
        .unwrap_or(false)
}

/// 统一远端执行：有提权凭据时经 `su -c` 以 root 执行，否则直接执行。
pub(crate) fn run_remote_command(
    target: &SshTarget,
    cmd: &str,
    timeout_secs: u64,
) -> MnResult<String> {
    if needs_privilege(target) {
        remote::ssh_exec_with_sudo(target, cmd, timeout_secs)
    } else {
        remote::ssh_exec(target, cmd, timeout_secs)
    }
}

/// 最小 base64 编码器（纯标准库，避免引入新依赖导致 Cargo.lock 漂移）。
fn base64_encode(data: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 63) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 63) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

/// 仅在需要时加单引号（与 llama_cpp/strata 同语义，防 shell 注入）。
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
    fn embedded_bundle_is_nonempty_and_sha256_is_pinned() {
        assert!(H3_REPLICA_BUNDLE.len() > 1_000_000);
        assert_eq!(H3_REPLICA_BUNDLE_SHA256.len(), 64);
        assert!(H3_REPLICA_BUNDLE_SHA256
            .chars()
            .all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn unpack_command_verifies_decoded_archive_not_base64_text() {
        let cmd = unpack_command("/home/deploy/mangosteen");
        assert!(cmd.contains(&format!(
            "printf '%s  %s\\n' '{}' /home/deploy/mangosteen/h3-deploy.tar.gz | sha256sum -c -",
            H3_REPLICA_BUNDLE_SHA256
        )));
        assert!(!cmd.contains("h3-deploy.b64' | sha256sum"));
        assert!(cmd.contains("echo bundle_ready"));
    }

    #[test]
    fn base64_matches_reference() {
        assert_eq!(base64_encode(b"m"), "bQ==");
        assert_eq!(base64_encode(b"ma"), "bWE=");
        assert_eq!(base64_encode(b"man"), "bWFu");
        assert_eq!(base64_encode(b"mangosteen"), "bWFuZ29zdGVlbg==");
    }

    #[test]
    fn parse_h3_options_reads_duration_and_accept() {
        let args = vec![
            "--h3-duration".to_string(),
            "15".to_string(),
            "--h3-accept".to_string(),
        ];
        let opts = parse_h3_options(&args);
        assert_eq!(opts.duration, 15);
        assert!(opts.accept);
        assert_eq!(parse_h3_options(&[]).duration, 5);
    }

    #[test]
    fn h3_tag_normalizes_gpu_model() {
        assert_eq!(h3_tag(Some("RTX3090")), "3090");
        assert_eq!(h3_tag(Some("RTX4090")), "4090");
        assert_eq!(h3_tag(None), "");
    }

    #[test]
    fn platform_autostart_points_to_workdir() {
        let cmd = install_platform_autostart_command("/home/deploy/mangosteen");
        assert!(cmd.contains("/start.d/YYZS_qi_dong.sh"));
        assert!(cmd.contains("/home/deploy/mangosteen/start.d/YYZS_qi_dong.sh"));
        assert!(cmd.contains("COMFY_DIR=\"/home/deploy/mangosteen/ComfyUI\""));
        assert!(cmd.contains("platform_autostart_ready"));
    }

    #[test]
    fn comfy_bundle_specs_have_distinct_paths_and_ports() {
        let mut dirs = std::collections::HashSet::new();
        let mut ports = std::collections::HashSet::new();
        let mut scripts = std::collections::HashSet::new();
        for spec in COMFY_BUNDLES {
            assert!(dirs.insert(spec.comfy_dir_name), "目录冲突");
            assert!(ports.insert(spec.port), "端口冲突");
            assert!(scripts.insert(spec.guan_bi_name), "关闭脚本冲突");
            assert_eq!(
                comfy_bundle_spec(spec.bundle_id).map(|s| s.port),
                Some(spec.port)
            );
            assert_eq!(spec.bundle.sha256.len(), 64);
            assert!(!spec.bundle.bytes.is_empty());
        }
        assert_eq!(COMFY_BUNDLES.len(), 3);
        assert!(comfy_bundle_spec("h3-replica-bundle").is_none());
    }

    #[test]
    fn env_exports_are_isolated_to_workdir() {
        let env = h3_env_exports("/home/deploy/mangosteen");
        assert!(env.contains("export COMFY_DIR=/home/deploy/mangosteen/ComfyUI"));
        assert!(env.contains("export PRESERVE_PLATFORM_SERVICES=1"));
        assert!(!env.contains("export COMFY_DIR=/workspace"));
        assert_eq!(
            qi_dong_script("/home/deploy/mangosteen"),
            "/home/deploy/mangosteen/start.d/YYZS_qi_dong.sh"
        );
        assert_eq!(
            guan_bi_script("/home/deploy/mangosteen"),
            "/home/deploy/mangosteen/guan_bi.sh"
        );
    }
}
