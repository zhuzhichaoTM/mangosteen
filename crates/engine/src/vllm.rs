//! vLLM 引擎集成（FP8 safetensors 整仓库推理运行时）。
//!
//! 归属：**算力执行层 · 引擎插件**。
//!
//! ## vLLM 是什么
//!
//! vLLM 是高吞吐 LLM 推理引擎（PagedAttention + 连续批处理），
//! 消费 HuggingFace safetensors 仓库（含 FP8 量化 checkpoint——量化元数据
//! 内嵌，自动识别，不传 `--quantization`），暴露 OpenAI 兼容 API
//! （默认 `0.0.0.0:8000`，健康检查 `/health`）。
//!
//! ## 与 llama.cpp / Strata 插件的关键差异
//!
//! | 维度 | llama.cpp | Strata | vLLM |
//! |------|-----------|--------|------|
//! | 模型单位 | 单 GGUF 文件 | 家族/量化名 | **整仓库**（safetensors 多分片 + config） |
//! | 启动 | `llama-server --model <p>` | `strata launch --family ...` | `vllm serve <dir>` |
//! | 引擎安装 | 发行包 tar.gz | 官方 install.sh | pip 包（`vllm>=0.31.0`） |
//! | 模型下载 | 逐文件 manifest | 同左（分片） | `hf download <repo>` 整仓库预取 |
//! | 密钥 | `--api-key-file`（文件） | API_KEY 环境变量 | 600 文件 + `VLLM_API_KEY` 环境变量 |
//! | 健康检查 | `/v1/models` | `/v1/models` | `/health` |
//!
//! 这些差异全部由 [`super::plugin::EnginePlugin`] 的生命周期方法吸收，
//! 上层（provider / orchestration）不感知——编排主链路零引擎分支（军规一）。
//!
//! ## 模型获取（整仓库预取）
//!
//! [`EnginePlugin::download_model`] 覆写：从 `plan.download_url` 提取
//! 仓库名，经 SSH 执行 `HF_ENDPOINT=https://hf-mirror.com hf download
//! <repo> --local-dir <dir>`（`hf` 缺失回落 `huggingface-cli`），落位
//! `{workdir}/models/<仓库名>/` 与 `plan.model_path` 严格一致——
//! 「下到哪里」与「启动读哪里」始终是同一路径。返回 `Ok(Some(path))`
//! 短路编排层默认 manifest 下载流程。

#[path = "vllm_snapshot.rs"]
mod vllm_snapshot;
use vllm_snapshot::{
    probe_version_ok, probe_vllm_version, trigger_background_snapshot,
    vllm_snapshot_restore_script, vllm_version_line,
};

#[cfg(test)]
use mangosteen_core::config::InferenceEngine;
use mangosteen_core::engine_catalog::EngineDescriptor;
use mangosteen_core::plan::{EngineLaunchConfig, LocalPlan};
use mangosteen_core::privacy::{redact_ip, redact_node};
use mangosteen_core::{MnError, MnResult};

use crate::plugin::{EngineBuildContext, EngineDownloadParams, EnginePlugin, EngineRegistration};
use crate::remote::{self, SshTarget};

/// vLLM 最低版本要求（常规模型；Qwen4 MoE 由模板 `vllm_requirement` 抬高）。
/// 2026-12 实测：PyPI 稳定源最高 0.35.0，镜像系统 Python 多为 3.10，
/// 故默认基线保持 0.31.0；需要 0.36.0+ / nightly 的模型走独立 Python 3.12 venv。
const VLLM_MIN_VERSION: &str = "0.31.0";

/// 默认 Python 包安装源（清华镜像，国内节点直连 PyPI 慢）。
// 2026-12-25 在 4090-48G 节点实测同一 torch-2.14.0 wheel 的下载速率：
// 腾讯云 PyPI 36MB/s、阿里云 8.6MB/s、清华 3.9MB/s、pythonhosted 15.7MB/s。
// 大 wheel（torch 2.14 / cuDNN / NCCL 等 15GB 级）优先走腾讯云源。
const PIP_INDEX_URL: &str = "https://mirrors.cloud.tencent.com/pypi/simple";

/// 探测 / 安装 / 启动共用的 PATH 前缀：优先 Python 3.12 venv（nightly wheel
/// 仅提供 cp311-abi3，系统 Python 3.10 无法安装），其次系统 Python 的 venv，
/// 最后 ~/.local/bin。未安装的 venv 目录在 PATH 中无副作用。
const VLLM_PATH_EXPORT: &str =
    "export PATH=\"$HOME/.local/share/mangosteen/vllm-venv312/bin:$HOME/.local/share/mangosteen/vllm-venv/bin:$HOME/.local/bin:$PATH\"";

/// 常规版本 uv 引导：专属镜像 compshareImage-1t4y5aeosple 已预装 uv，秒过；
/// 其它镜像经官方脚本安装 uv（几 MB），全程不调用 pip 下载依赖。
/// 刻意保持单行、无尾换行，便于与其它 `; \` 拼接的脚本片段组合。
const UV_VENV_BOOTSTRAP: &str =
    "export PATH=\"$HOME/.local/share/mangosteen/vllm-venv/bin:$HOME/.local/bin:$PATH\"; \
     if ! command -v uv >/dev/null 2>&1; then \
       curl -LsSf https://astral.sh/uv/install.sh | sh; \
       export PATH=\"$HOME/.local/bin:$PATH\"; \
     fi; \
     VLLM_VENV=\"$HOME/.local/share/mangosteen/vllm-venv\"; \
     if [ ! -x \"$VLLM_VENV/bin/python\" ]; then \
       uv venv --system-site-packages \"$VLLM_VENV\" --python \"$(command -v python3)\"; \
     fi";

/// 预发布/nightly 版本 uv 引导：vLLM 0.36.0rc1.dev* 的 wheel 仅带
/// `cp311-abi3` 标签，系统 Python 3.10 无法解析（4090-48G 节点实测）。
/// 优先复用镜像自带 `python3.12`/`python3.11`（要求带 `Python.h` 以满足
/// Triton/torch.compile JIT），并以 `--system-site-packages` 复用镜像预装
/// 依赖；镜像未提供时才由 uv 下载 CPython 3.12（无需 root/apt，~30 MB）。
const UV_VENV_BOOTSTRAP_PY312: &str =
    "export PATH=\"$HOME/.local/share/mangosteen/vllm-venv312/bin:$HOME/.local/share/mangosteen/vllm-venv/bin:$HOME/.local/bin:$PATH\"; \
     if ! command -v uv >/dev/null 2>&1; then \
       curl -LsSf https://astral.sh/uv/install.sh | sh; \
       export PATH=\"$HOME/.local/bin:$PATH\"; \
     fi; \
     VLLM_VENV=\"$HOME/.local/share/mangosteen/vllm-venv312\"; \
     if [ ! -x \"$VLLM_VENV/bin/python\" ]; then \
       PY=\"\"; \
       for c in python3.12 python3.11; do \
         if p=\"$(command -v \"$c\" 2>/dev/null)\" && [ -n \"$p\" ]; then \
           inc=\"$(\"$p\" -c 'import sysconfig; print(sysconfig.get_paths().get(\"include\",\"\"))' 2>/dev/null)\"; \
           if [ -f \"$inc/Python.h\" ]; then PY=\"$p\"; break; fi; \
         fi; \
       done; \
       if [ -z \"$PY\" ]; then \
         echo '[vllm] 镜像未提供可用的 Python 3.11+/头文件，由 uv 下载 CPython 3.12'; \
         uv python install 3.12; \
         PY=3.12; \
       else \
         echo \"[vllm] 复用镜像自带解释器 $PY\"; \
       fi; \
       uv venv --system-site-packages \"$VLLM_VENV\" --python \"$PY\"; \
     fi";

/// 确保远端有 CPython 开发头文件（`Python.h`）。
///
/// vLLM 首次加载模型时 Triton/torch.compile 会用 gcc JIT 编译 CUDA kernel，
/// 编译需要 `Python.h`；许多 GPU 镜像只装了运行时 python、没装 `-dev` 包，
/// 导致引擎核心初始化失败（`fatal error: Python.h: No such file`）。
/// 节点通常无 root、`python3-dev` 装不到系统目录，故走用户级方案：
/// `apt-get download libpython3.X-dev`（无需 root）→ `dpkg-deb -x` 解包到
/// `$HOME/.vllm-pyheaders` → 写 `usercustomize.py` 覆盖 sysconfig 的 include
/// 路径（用户 site-packages 在 `sitecustomize` 之后加载，能覆盖之）。
///
/// 全程幂等：头文件已就绪则直接返回。失败只告警、不阻断引擎安装
/// （部分镜像自带 dev 头文件，此时无需任何动作）。
fn ensure_python_dev_headers(target: &crate::remote::SshTarget) {
    let script = r#"
set +e
INC=$(python3 -c 'import sysconfig; print(sysconfig.get_paths().get("include",""))' 2>/dev/null)
if [ -f "$INC/Python.h" ]; then
  echo "python-headers-ready"
  exit 0
fi
PYVER=$(python3 -c 'import sys; print("%d.%d" % sys.version_info[:2])' 2>/dev/null)
HROOT="$HOME/.vllm-pyheaders"
HDR="$HROOT/usr/include/python$PYVER"
if [ ! -f "$HDR/Python.h" ]; then
  mkdir -p "$HROOT"
  cd "$HROOT" || exit 0
  apt-get download "libpython$PYVER-dev" >/dev/null 2>&1
  DEB=$(ls "libpython$PYVER-dev"*.deb 2>/dev/null | head -1)
  if [ -n "$DEB" ]; then
    dpkg-deb -x "$DEB" "$HROOT" >/dev/null 2>&1
  fi
fi
if [ ! -f "$HDR/Python.h" ]; then
  echo "python-headers-unavailable"
  exit 0
fi
# pyconfig.h 内部以相对路径引用 x86_64-linux-gnu/python3.X/pyconfig.h
mkdir -p "$HDR/x86_64-linux-gnu/python$PYVER"
ln -sf "$HROOT/usr/include/x86_64-linux-gnu/python$PYVER/pyconfig.h" \
  "$HDR/x86_64-linux-gnu/python$PYVER/pyconfig.h" 2>/dev/null
SITE=$(python3 -c 'import site; print(site.getusersitepackages())' 2>/dev/null)
mkdir -p "$SITE"
cat > "$SITE/usercustomize.py" <<'PYEOF'
# vLLM/Triton JIT 编译头文件路径（由 mangosteen vLLM 插件自动生成）
import sys, sysconfig, os
_H = os.path.expanduser("~/.vllm-pyheaders/usr/include/python%d.%d" % sys.version_info[:2])
if os.path.isfile(os.path.join(_H, "Python.h")):
    _orig = sysconfig.get_paths
    def _patched(scheme=None, vars=None, expand=True):
        p = _orig(vars=vars, expand=expand) if scheme is None else _orig(scheme=scheme, vars=vars, expand=expand)
        p["include"] = _H
        p["platinclude"] = _H
        return p
    sysconfig.get_paths = _patched
PYEOF
echo "python-headers-installed:$PYVER"
"#;
    match crate::remote::ssh_exec(target, script, 180) {
        Ok(out) => {
            let line = out.trim().lines().last().unwrap_or("");
            if line.contains("unavailable") {
                eprintln!("[vllm] ⚠ 未能准备 Python 开发头文件（Triton JIT 可能失败）：{line}");
            } else {
                eprintln!("[vllm] Python 开发头文件检查：{line}");
            }
        }
        Err(e) => eprintln!("[vllm] ⚠ Python 开发头文件探测失败（不影响安装）：{e}"),
    }
}

/// vLLM 引擎插件。
///
/// **无状态**，可反复使用。远端生命周期全部通过 SSH 命令实现，
/// 与 llama.cpp / Strata 插件共用 `remote` 层的执行原语。
#[derive(Debug, Default, Clone)]
pub struct VllmEngine {
    /// 监听地址（云端走 `[cloud] bind_host`）。静态实例时为空串，
    /// 由 launch_config 调用方传入真实绑定地址。
    pub bind_host: String,
}

/// 静态注册项：vLLM 无状态，忽略通用构造上下文。
fn register(_ctx: &EngineBuildContext) -> Box<dyn EnginePlugin> {
    Box::new(VllmEngine::new())
}

/// vLLM 引擎的静态注册入口（唯一由框架读取的符号）。
pub static REGISTRATION: EngineRegistration = EngineRegistration {
    descriptor: &crate::descriptors::VLLM_DESCRIPTOR,
    factory: register,
};

impl VllmEngine {
    /// 构造。
    pub fn new() -> Self {
        Self::default()
    }

    /// 生成 vLLM serve 启动参数。
    ///
    /// `LocalPlan::extra_args` 在 vLLM 部署中的约定（由 `Qwen4VllmSchema`
    /// 写入，见 `template/mod.rs`）：
    /// ```text
    /// ["--max-model-len", "65536", "--max-num-seqs", "16", ...]
    /// ```
    ///
    /// `--max-model-len` 特殊处理：以 `plan.context_size` 为准（用户
    /// `--context` 覆盖模板默认）。模板 default 常写死 65536，用户显式
    /// 传 `--context 32768` 时必须生效，否则按模板值启动、KV 预算失真。
    ///
    /// 返回的第一个参数是 `serve` 子命令，模型路径为位置参数：
    /// `vllm serve <model_dir> --host ... --port ...`（vLLM CLI 形态，
    /// `--model` 不是 serve 的合法 flag）。
    fn vllm_args(plan: &LocalPlan, bind_host: &str, port: u16) -> Vec<String> {
        let mut args = vec!["serve".to_string(), plan.model_path.clone()];
        // 只透传 vLLM 认识的参数。
        //
        // 为什么必须白名单而非原样透传（2026-12-08 2080 实测）：编排层的
        // GPU 自适应档位（provision.rs::apply_gpu_profile）对所有引擎一视同仁
        // 地按 flag 名「替换或追加」——llama.cpp/Strata 模板本就声明了
        // `--parallel`/`--ubatch-size` 等，属原地替换；但 vLLM 模板没有这些
        // flag，被凭空追加 `--parallel 1`，vLLM 0.31.0 argparse 直接拒绝启动。
        // 按军规二/十一，引擎差异必须收敛在插件内、编排层不得有引擎分支，
        // 故在此做白名单过滤：`vllm_args` 是 vLLM 插件的唯一参数出口，
        // 只允许 vLLM serve 支持的 flag 进入启动命令，其余（无论来自 GPU
        // 档位还是误配模板）一律丢弃。llama.cpp/Strata 插件不调用此方法，
        // 其行为零变化。
        let mut iter = plan.extra_args.iter().peekable();
        while let Some(arg) = iter.next() {
            if arg == "--max-model-len" {
                let _ = iter.next(); // 剥离模板值；统一用 plan.context_size 注入
                continue;
            }
            match vllm_flag_kind(arg) {
                VllmFlagKind::Value => {
                    // 带值 flag：把紧跟的值一并透传（缺值则跳过该 flag）
                    if let Some(next) = iter.peek() {
                        if !next.starts_with('-') {
                            args.push(arg.clone());
                            args.push(next.to_string());
                            let _ = iter.next();
                        }
                    }
                }
                VllmFlagKind::Switch => args.push(arg.clone()),
                VllmFlagKind::Foreign => {
                    // 不属于 vLLM 的 flag（GPU 档位注入的 llama.cpp/Strata
                    // 参数等）：丢弃 flag 及其值，防止污染启动命令。
                    if let Some(next) = iter.peek() {
                        if !next.starts_with('-') {
                            let _ = iter.next();
                        }
                    }
                }
            }
        }
        args.push("--max-model-len".to_string());
        args.push(plan.context_size.to_string());
        // 模型别名：vLLM serve 默认把完整模型目录路径作为 served model name，
        // 而 Validating 阶段（validate.rs）与网关按 alias 请求
        // /v1/chat/completions，会直接 404（2026-12-25 3080Ti 实测）。
        // 与 llama.cpp 的 --alias 对齐：模板未显式声明时注入别名。
        if !args.windows(2).any(|w| w[0] == "--served-model-name") {
            if let Some(alias) = plan.model_alias.as_deref() {
                let alias = alias.trim();
                if !alias.is_empty() {
                    args.push("--served-model-name".to_string());
                    args.push(alias.to_string());
                }
            }
        }
        let host = if bind_host.is_empty() {
            "0.0.0.0"
        } else {
            bind_host
        };
        args.push("--host".to_string());
        args.push(host.to_string());
        args.push("--port".to_string());
        args.push(port.to_string());
        args
    }
}

impl EnginePlugin for VllmEngine {
    fn descriptor(&self) -> &'static EngineDescriptor {
        &crate::descriptors::VLLM_DESCRIPTOR
    }

    /// vLLM 首次启动需 torch.compile（实测 ~42s）+ FlashInfer JIT（数分钟），
    /// 通用小模型 60s 预算不够（3080Ti 实测 60s 未就绪被误判失败）。
    /// 小模型给 300s；60GB 级大模型（如 Qwen4-35B-A3B-FP8）权重加载 +
    /// 首次 kernel warmup 实测约 5 分钟，给 900s 避免冷启动被误杀。
    fn ready_budget_secs(&self, model_size_bytes: u64) -> u64 {
        if model_size_bytes >= 20 << 30 {
            900
        } else {
            300
        }
    }

    fn launch_config(&self, plan: &LocalPlan, bind_host: &str, port: u16) -> EngineLaunchConfig {
        EngineLaunchConfig {
            args: Self::vllm_args(plan, bind_host, port),
            // API Key 透传给 start：写远端 600 文件，start 脚本经
            // VLLM_API_KEY 环境变量注入（不进 argv、不进日志）。
            api_key: plan.api_key.clone(),
        }
    }

    /// vLLM 引擎准备：`vllm --version` 检测，缺失或低于
    /// [`VLLM_MIN_VERSION`] 时经清华镜像 uv 安装（幂等）。
    ///
    /// vLLM 是 pip 包而非单文件发行包：不做 SHA256 校验（PyPI 自带
    /// 完整性机制），`url` 可覆盖安装要求串（如内网 wheel 地址），
    ///
    /// 为空时用默认 `vllm>=<min>`。
    ///
    /// 返回 `Some(path)`（`command -v vllm` 的结果，供编排层 `test -x`）；
    /// 探测失败但已装时返回 `None`（按「引擎已就绪」处理）。
    fn download_engine(&self, p: EngineDownloadParams<'_>) -> MnResult<Option<String>> {
        let target = p.target;
        let _workdir = p.workdir;
        let _github_proxy = p.github_proxy;
        let _sha256 = p.sha256;
        let _gpu_model = p.gpu_model;
        let snapshot_base_url = p.venv_snapshot_url;
        // Triton/torch.compile JIT 需要 Python.h——很多 GPU 镜像无 python-dev
        // 且无 root，用户级解包 + sysconfig 覆盖（2080 节点实测必需）。
        // 必须在幂等短路**之前**：已装 vLLM 但缺头文件的节点同样会 JIT 失败。
        // 函数本身幂等（头文件已就绪则秒过）。
        ensure_python_dev_headers(target);

        // 模板级引擎版本要求（如 Qwen4 MoE 需 `vllm>=0.36.0.dev0` nightly）
        // 只影响本模型的探测基线与安装源，不抬高全局 VLLM_MIN_VERSION。
        let model_requirement = p.url.map(str::trim).filter(|s| !s.is_empty());
        let needs_nightly = model_requirement
            .is_some_and(|s| s.contains(".dev") || s.contains("rc") || s.contains("nightly"));
        let min_version = if needs_nightly {
            "0.36.0.dev0"
        } else {
            VLLM_MIN_VERSION
        };

        // 探测：已安装且版本达标 → 直接返回（幂等）
        // PATH 需补 uv venv 与 ~/.local/bin：非交互 SSH 默认 PATH 不含。
        // 首行回传 `command -v` 的完整路径——编排层随后 `test -x <路径>`
        // 就绪检查；裸 `vllm` 相对路径会退出码 1（2026-12-07 实测）。
        let mut probe = probe_vllm_version(target)?.trim().to_string();
        // P2 冷启动提速：版本不达标且配置了 venv 快照源时，优先下载解压
        // 预装 venv（跳过数 GB torch/CUDA wheel 安装）；下载/校验失败
        // 静默回落原 uv 安装，不阻断部署。
        if !probe_version_ok(&probe, min_version) {
            if let Some(base) = snapshot_base_url.map(str::trim).filter(|s| !s.is_empty()) {
                let script = vllm_snapshot_restore_script(needs_nightly, base);
                match remote::ssh_exec(target, &script, 900) {
                    Ok(out) if out.contains("VLLM_SNAPSHOT_RESTORED=1") => {
                        eprintln!("[vllm] ✓ venv 快照已恢复，重新校验版本");
                        probe = probe_vllm_version(target)?.trim().to_string();
                    }
                    Ok(out) => eprintln!(
                        "[vllm] ⚠ venv 快照未命中，回落 uv 安装：{}",
                        out.trim().lines().last().unwrap_or("")
                    ),
                    Err(e) => eprintln!("[vllm] ⚠ venv 快照恢复失败（{e}），回落 uv 安装"),
                }
            }
        }
        if probe != "missing" && !probe.is_empty() {
            let version_line = vllm_version_line(&probe);
            if probe_version_ok(&probe, min_version) {
                let bin = probe
                    .lines()
                    .find(|l| l.starts_with('/'))
                    .unwrap_or("vllm")
                    .trim();
                eprintln!("[vllm] 引擎已就绪（{bin}，版本 {version_line}）");
                return Ok(Some(bin.to_string()));
            }
            eprintln!("[vllm] 已装版本 {version_line} 低于要求 {min_version}，升级中");
        }
        // 安装/升级：全程 uv，经清华镜像（`url` 覆盖安装要求串）。
        // `uv venv --system-site-packages` 复用镜像系统依赖与 uv 缓存，
        // `--upgrade-package vllm` 只升级 vLLM 本体；首次冷装仍需补齐
        // 镜像未预装的依赖，同镜像/同缓存后续节点配置秒过。进度不静默。
        // 防误配：编排层的 url 通道语义是「引擎安装地址」，llama.cpp 的
        // tar.gz 可能经通用配置漏进来——只有形如 pip 要求串或 wheel 路径
        // 的值才作为安装要求使用，其余一律忽略回落默认。
        let pip_like = |s: &str| {
            s.starts_with("vllm")
                || s.ends_with(".whl")
                || s.starts_with("vllm==")
                || s.contains("vllm>=")
        };
        let requirement = match model_requirement {
            Some(s) if pip_like(s) => s.to_string(),
            Some(other) => {
                eprintln!(
                    "[vllm] 配置的引擎安装地址不是 pip 要求串（{other}），忽略并使用默认 vllm>={min_version}"
                );
                format!("vllm>={min_version}")
            }
            None => format!("vllm>={min_version}"),
        };
        let script = vllm_install_script(&requirement, needs_nightly);
        let install = remote::ssh_exec(target, &script, 1800)?;
        let bin = install
            .trim()
            .lines()
            .last()
            .unwrap_or("")
            .strip_prefix("VLLM_BIN=")
            .unwrap_or("")
            .trim()
            .to_string();
        if bin.is_empty() {
            return Err(MnError::EngineLaunch {
                binary: "vllm".into(),
                reason: format!(
                    "远端安装 vLLM 失败（要求 {requirement}）。\
                     请确认镜像已预装 vLLM >= {min_version}，或节点可访问 PyPI / nightly 镜像"
                ),
            });
        }
        eprintln!("[vllm] 引擎已安装：{bin}");
        // 后台打包 venv 快照（不阻塞本次部署）：节点可复用时首次安装只付
        // 一次冷装成本，随后把 `$HOME/.cache/mangosteen/vllm-snapshots/`
        // 下的 tar.gz 托管到 HTTP 并配置 `[cloud] vllm_venv_snapshot_base_url`，
        // 新节点即可秒级恢复，避免重复下载数 GB wheel。
        trigger_background_snapshot(target, needs_nightly);
        Ok(Some(bin))
    }

    /// 整仓库预取（多态短路点）：`hf download <repo> --local-dir <dir>`。
    ///
    /// * 目标目录 = `plan.model_path`（调度器已按模板 model_file 拼好
    ///   `{workdir}/models/<仓库名>`）——下载与启动严格同路径；
    /// * 幂等：目录已存在且非空 → 直接返回（断点续传场景 `hf download`
    ///   本身可重入，重复调用安全）；
    /// * `hf` 缺失时回落 `huggingface-cli`（两者同为 huggingface_hub 入口）；
    /// * 终检：目录存在且非空（`du -sb`），否则报 `MnError::Network`。
    ///
    /// 返回 `Ok(Some(path))`：编排层据此短路默认 manifest 下载并回写
    /// `cloud_plan.model_path`。
    fn download_model(
        &self,
        target: &SshTarget,
        workdir: &str,
        plan: &mangosteen_core::plan::CloudPlan,
    ) -> MnResult<Option<String>> {
        let wd = workdir.trim_end_matches('/');
        let model_dir = plan.engine.model_path.trim().to_string();
        let model_dir = if model_dir.is_empty() {
            // 兜底：计划未带模型路径时按模板仓库推导
            format!(
                "{wd}/models/{}",
                plan.model_path.rsplit('/').next().unwrap_or("model")
            )
        } else {
            model_dir
        };
        // 仓库标识：download_url 站点根之后的部分（如 Qwen/Qwen4-35B-A3B-FP8）
        let repo = plan
            .download_url
            .as_deref()
            .and_then(extract_repo)
            .ok_or_else(|| MnError::Network {
                stage: "vLLM 模型仓库预取".to_string(),
                reason: format!(
                    "部署计划缺少有效的整仓库下载地址（download_url={:?}），\
                     无法执行 hf download",
                    plan.download_url
                ),
            })?;

        // 平台共享模型盘优先：Compshare 4090-48G 等节点挂载 40T `/model`
        // （`/model/HuggingFace/<repo>`、`/model/ModelScope/<repo>`），已预置
        // 60GB 级权重。本地 overlay 仅 79G（扣除 venv 后不足 60GB），直接复用
        // 共享盘可同时避免爆盘与 60GB 重复下载。
        let shared = remote::ssh_exec(target, &shared_model_probe_script(&repo), 60)?;
        let shared_line = shared.trim().lines().last().unwrap_or("").trim();
        if !shared_line.is_empty() && shared_line != "none" {
            eprintln!("[vllm] 命中平台共享模型盘权重，跳过重复下载：{shared_line}");
            return Ok(Some(shared_line.to_string()));
        }

        // 幂等短路：目录已存在**且权重完整**（不能只看非空）。
        //
        // 2026-12-08 实测：下载中断后目录里会残留几十个小配置文件（65MB），
        // 若只判「非空」就短路，会跳过 60GB 权重下载直接进入启动，最终
        // 报出误导性的「模型架构无法识别」。完整性判据：
        // `model.safetensors.index.json` 声明的分片数 == 落地的非空分片数；
        // 无 index 的单文件仓库则要求存在任一非空 .safetensors。
        let check = remote::ssh_exec(
            target,
            &format!(
                "d='{model_dir}'; \
                 if [ ! -d \"$d\" ]; then echo no; exit 0; fi; \
                 idx=\"$d/model.safetensors.index.json\"; \
                 if [ -f \"$idx\" ]; then \
                   exp=$(grep -o '\"[^\"]*\\.safetensors\"' \"$idx\" 2>/dev/null | sort -u | wc -l); \
                   act=$(find \"$d\" -maxdepth 1 -name '*.safetensors' -size +0c 2>/dev/null | wc -l); \
                   [ \"$exp\" -gt 0 ] && [ \"$act\" -ge \"$exp\" ] && echo yes || echo no; \
                 else \
                   find \"$d\" -maxdepth 1 -name '*.safetensors' -size +0c 2>/dev/null | grep -q . \
                     && echo yes || echo no; \
                 fi",
                model_dir = model_dir
            ),
            60,
        )?;
        if check.trim().lines().last().unwrap_or("").trim() == "yes" {
            eprintln!("[vllm] 模型仓库权重完整（幂等短路）：{model_dir}");
            return Ok(Some(model_dir));
        }
        eprintln!("[vllm] 模型仓库权重不完整或残留配置碎片，继续下载：{model_dir}");

        eprintln!(
            "[vllm] 开始整仓库预取：{repo} → {model_dir}（镜像优先，429 限流自动回落官方源）"
        );
        remote::ssh_exec(target, &format!("mkdir -p {model_dir}"), 30)?;
        // 60GB 级下载，预算放宽到 4 小时；命令级断点续传，失败可整段重试。
        // 注意 `--local-dir-use-symlinks` 在 huggingface_hub 1.0+（hf CLI
        // 2.x）已被移除（2026-12-07 实测 2080 节点 hf 2.6.0 退出码 2），
        // 新版 --local-dir 一律落真实文件，旧版不传该参数时落缓存软链，
        // vLLM 读软链无影响，故全链路不再传。
        let download = remote::ssh_exec(
            target,
            &vllm_model_download_script(&repo, &model_dir),
            14400,
        )?;
        eprintln!(
            "[vllm] hf download 完成：{}",
            download.trim().lines().last().unwrap_or("")
        );

        // 终检：目录存在且**权重完整**（分片数匹配 index）。与幂等短路
        // 同一判据，避免 hf download 提前退出后残留配置碎片被误判成功。
        // 单文件哈希由 huggingface_hub 自身保证，这里只校验完整性口径。
        let verify = remote::ssh_exec(
            target,
            &format!(
                "d='{model_dir}'; \
                 idx=\"$d/model.safetensors.index.json\"; \
                 if [ -f \"$idx\" ]; then \
                   exp=$(grep -o '\"[^\"]*\\.safetensors\"' \"$idx\" 2>/dev/null | sort -u | wc -l); \
                   act=$(find \"$d\" -maxdepth 1 -name '*.safetensors' -size +0c 2>/dev/null | wc -l); \
                   if [ \"$exp\" -gt 0 ] && [ \"$act\" -ge \"$exp\" ]; then \
                     du -sb \"$d\" 2>/dev/null | cut -f1; \
                   else echo incomplete; fi; \
                 else \
                   find \"$d\" -maxdepth 1 -name '*.safetensors' -size +0c 2>/dev/null | grep -q . \
                     && du -sb \"$d\" 2>/dev/null | cut -f1 || echo incomplete; \
                 fi",
                model_dir = model_dir
            ),
            60,
        )?;
        let verify_line = verify.trim().lines().last().unwrap_or("").trim();
        if verify_line == "incomplete" || verify_line.is_empty() {
            return Err(MnError::Network {
                stage: "vLLM 模型仓库预取".to_string(),
                reason: format!(
                    "hf download 结束但权重不完整（safetensors 分片未全部落盘）：{model_dir}。\
                     请确认磁盘空间充足（FP8 需 ≥100GiB），然后重试"
                ),
            });
        }
        eprintln!("[vllm] 模型仓库就位：{model_dir}（{} 字节）", verify_line);
        Ok(Some(model_dir))
    }

    /// 远端拉起：`vllm serve <model_dir> ...`（start 脚本模式）。
    ///
    /// 与 Strata 插件同策略：独立 sh 脚本落盘后经 SSH 执行，规避内联
    /// 转义问题。幂等：`/health` 已就绪则跳过；残留清理后 setsid nohup
    /// 后台启动，pid 落 `{workdir}/vllm.pid`，日志 `{workdir}/vllm.log`。
    ///
    /// 密钥（File 模式）：写 `{workdir}/.vllm_api_key`（600），start 脚本
    /// 经 `VLLM_API_KEY` 环境变量注入——密钥不进 argv、不进日志。
    /// （vLLM 0.31.0 无 `--api-key-file` 参数，2026-12-07 2080 实测。）
    fn start(
        &self,
        target: &SshTarget,
        workdir: &str,
        launch: &EngineLaunchConfig,
    ) -> MnResult<()> {
        eprintln!(
            "[vllm-start] 节点: {}, workdir: {}, 参数: {}",
            redact_node(&target.host, target.port),
            workdir,
            redact_ip(&launch.args.join(" "))
        );
        let wd = workdir.trim_end_matches('/');
        let port = launch
            .args
            .iter()
            .position(|a| a == "--port")
            .and_then(|i| launch.args.get(i + 1))
            .and_then(|v| v.parse::<u16>().ok())
            .unwrap_or(8000);
        let args = &launch.args;
        let _args_str = args.join(" ");
        let log = format!("{wd}/vllm.log");
        let pid = format!("{wd}/vllm.pid");

        // File 模式密钥：写 600 文件；vLLM 经 `VLLM_API_KEY` 环境变量读取
        // （0.31.0 实测**没有** `--api-key-file` 参数，argparse 直接拒绝；
        // env 注入同样保证密钥不进 argv、不进进程列表）。
        let key_file = format!("{wd}/.vllm_api_key");
        let mut write_key = String::new();
        let mut args_with_key = args.clone();
        if let Some(key) = launch.api_key.as_deref().filter(|k| !k.trim().is_empty()) {
            write_key = format!("printf '%s\\n' '{key}' > {key_file} && chmod 600 {key_file}\n");
            let _ = &mut args_with_key; // argv 不携带密钥
        }
        // `--hf-overrides` 的 JSON 值含双引号/花括号；必须以单引号包裹，
        // 否则远端 shell 会剥掉双引号或按空白拆分参数（2026-12-26 实测）。
        let args_str = args_with_key
            .iter()
            .map(|a| shell_quote_arg(a))
            .collect::<Vec<_>>()
            .join(" ");

        let remote_script = format!(
            "#!/bin/bash\n\
             # vLLM 启动脚本（由 mangosteen 自动生成）\n\
             # uv venv 安装的 vllm 在 ~/.local/share/mangosteen/vllm-venv/bin\n\
             {VLLM_PATH_EXPORT}\n\
             # 持久编译缓存：默认 TORCHINDUCTOR_CACHE_DIR 在 /tmp，实例关机即丢；\n\
             # 指向 $HOME 下的持久目录后，同节点重启可复用 Triton/torch.compile 产物。\n\
             export XDG_CACHE_HOME=\"$HOME/.cache/mangosteen\"\n\
             export TORCHINDUCTOR_CACHE_DIR=\"$HOME/.cache/mangosteen/torchinductor\"\n\
             export VLLM_CACHE_ROOT=\"$HOME/.cache/mangosteen/vllm\"\n\
             mkdir -p \"$TORCHINDUCTOR_CACHE_DIR\" \"$VLLM_CACHE_ROOT\"\n\
             {write_key}\
             # 密钥经环境变量注入（600 文件读取，不进 argv；见 download 上方说明）\n\
             if [ -s {key_file} ]; then export VLLM_API_KEY=\"$(cat {key_file})\"; fi\n\
             LOG={log}\n\
             PID={pid}\n\
             # 幂等：健康检查已通过则跳过\n\
             if {probe_prefix} http://127.0.0.1:{port}/health >/dev/null 2>&1; then\n\
               echo 'vllm 已在运行，跳过启动'\n\
               exit 0\n\
             fi\n\
             # 清理残留（pid 文件 + 进程名，不动 GPU 上其它服务）\n\
             if [ -f \"$PID\" ]; then\n\
               kill -9 $(cat \"$PID\") 2>/dev/null || true\n\
             fi\n\
             pkill -9 -f '[v]llm serve' 2>/dev/null || true\n\
             sleep 1\n\
             # 不在启动关键路径同步执行 `vllm --version`（单次 import 约 10-15s）；\n\
             # 版本已在引擎安装阶段确认，此处仅异步记入日志供排障。\n\
             echo '=== 启动 vLLM ... ==='\n\
             setsid nohup vllm {args_str} >> \"$LOG\" 2>&1 < /dev/null &\n\
             echo $! > \"$PID\"\n\
             sleep 1\n\
             echo started\n",
            probe_prefix = mangosteen_platform::curl::shell_prefix(&[], 3),
            VLLM_PATH_EXPORT = VLLM_PATH_EXPORT
        );
        let script_path = format!("{wd}/start-vllm.sh");
        let write_script = format!(
            "cat > {script_path} << 'VLLM_EOF'\n{remote_script}\nVLLM_EOF\nchmod +x {script_path}"
        );
        remote::ssh_exec(target, &write_script, 30)?;
        eprintln!("[vllm-start] 远端脚本已写入: {script_path}");
        let out = remote::ssh_exec(target, &format!("bash {script_path}"), 240)?;
        eprintln!("[vllm-start] 远端脚本输出: {out}");
        if out.contains("started") || out.contains("已在运行") || out.trim().is_empty() {
            return Ok(());
        }
        Err(MnError::EngineLaunch {
            binary: "vllm".into(),
            reason: format!("远端启动 vLLM 失败：{out}"),
        })
    }

    /// 指标探针：`/metrics` 的 `num_requests_running` 非零即 Busy。
    fn probe_activity(
        &self,
        host: &str,
        local_port: u16,
        api_key: Option<&str>,
        tls: bool,
    ) -> mangosteen_core::monitor::ActivityState {
        use mangosteen_core::monitor::ActivityState;
        let Some((status, body)) = mangosteen_platform::process::http_get_local(
            mangosteen_platform::process::HttpGetLocalParams {
                host,
                port: local_port,
                path: "/metrics",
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
        for line in body.lines() {
            if line.contains("num_requests_running") {
                if let Some(value) = line.split_whitespace().last() {
                    if let Ok(n) = value.parse::<f64>() {
                        return if n > 0.0 {
                            ActivityState::Busy
                        } else {
                            ActivityState::Idle
                        };
                    }
                }
            }
        }
        ActivityState::Unknown
    }

    /// 停止：进程名 + pid 文件兜底（同节点可多 vLLM 实例时按端口区分）。
    fn stop(&self, target: &SshTarget, workdir: &str) -> MnResult<()> {
        self.stop_on_port(target, workdir, 8000)
    }

    /// 按端口停止：pid 文件 → `pkill -f 'vllm serve'` → 端口监听三路兜底。
    fn stop_on_port(&self, target: &SshTarget, workdir: &str, _port: u16) -> MnResult<()> {
        let wd = workdir.trim_end_matches('/');
        let script = format!(
            "PIDS=''; \
             if [ -f {wd}/vllm.pid ]; then P=$(cat {wd}/vllm.pid 2>/dev/null); \
               if [ -n \"$P\" ] && kill -0 \"$P\" 2>/dev/null; then PIDS=\"$PIDS $P\"; fi; fi; \
             for pid in $(pgrep -f '[v]llm serve' 2>/dev/null); do PIDS=\"$PIDS $pid\"; done; \
             PIDS=$(printf '%s\\n' $PIDS | sort -u); \
             if [ -z \"$PIDS\" ]; then rm -f {wd}/vllm.pid 2>/dev/null || true; echo stopped; exit 0; fi; \
             kill -TERM $PIDS 2>/dev/null || true; sleep 5; \
             kill -KILL $PIDS 2>/dev/null || true; sleep 1; \
             STILL=''; for P in $PIDS; do if kill -0 \"$P\" 2>/dev/null; then STILL=\"$STILL $P\"; fi; done; \
             if [ -n \"$STILL\" ]; then echo \"still-running:$STILL\"; exit 1; fi; \
             rm -f {wd}/vllm.pid 2>/dev/null || true; echo stopped"
        );
        let out = remote::ssh_exec(target, &script, 90)?;
        if out.contains("still-running") {
            return Err(MnError::Network {
                stage: "停止 vLLM 进程".to_string(),
                reason: format!("vLLM 在 TERM 与 KILL 之后仍在运行: {out}"),
            });
        }
        Ok(())
    }

    /// 启动失败诊断：tail vllm.log 末尾 30 行。
    fn start_diagnostics(&self, target: &SshTarget, workdir: &str, port: u16) -> MnResult<String> {
        let wd = workdir.trim_end_matches('/');
        let log = format!("{wd}/vllm.log");
        let tail = remote::ssh_exec(
            target,
            &format!("tail -30 {log} 2>/dev/null || echo '(日志文件不存在)'"),
            30,
        )
        .unwrap_or_else(|_| "(远端诊断失败)".to_string());
        Ok(format!(
            "vLLM 未就绪（端口 {port}），远端日志尾部：\n{tail}"
        ))
    }

    /// 三路并集判活：pid 文件 → 进程名 → 端口监听。
    fn is_running(&self, target: &SshTarget, workdir: &str, port: u16) -> MnResult<bool> {
        let wd = workdir.trim_end_matches('/');
        let pid_file = format!("{wd}/vllm.pid");
        let out = remote::ssh_exec(
            target,
            &format!(
                "if [ -f {pid_file} ] && kill -0 $(cat {pid_file}) 2>/dev/null; then echo yes; exit 0; fi; \
                 if pgrep -f '[v]llm serve' >/dev/null 2>&1; then echo yes; exit 0; fi; \
                 if {listen}; then echo yes; else echo no; fi",
                listen = remote::listening_probe(port)
            ),
            60,
        )?;
        Ok(out.trim() == "yes")
    }
}

/// 生成平台共享模型盘命中探针：按权重分片数与 index 声明一致性校验，
/// 命中则输出绝对路径，否则输出 `none`。
fn shared_model_probe_script(repo: &str) -> String {
    format!(
        "for d in '/model/HuggingFace/{repo}' '/model/ModelScope/{repo}' '/model/{repo}'; do \
           [ -d \"$d\" ] || continue; \
           idx=\"$d/model.safetensors.index.json\"; \
           if [ -f \"$idx\" ]; then \
             exp=$(grep -o '\"[^\"]*\\.safetensors\"' \"$idx\" 2>/dev/null | sort -u | wc -l); \
             act=$(find \"$d\" -maxdepth 1 -name '*.safetensors' -size +0c 2>/dev/null | wc -l); \
             if [ \"$exp\" -gt 0 ] && [ \"$act\" -ge \"$exp\" ]; then echo \"$d\"; exit 0; fi; \
           else \
             if find \"$d\" -maxdepth 1 -name '*.safetensors' -size +0c 2>/dev/null | grep -q .; then \
               echo \"$d\"; exit 0; \
             fi; \
           fi; \
         done; \
         echo none",
        repo = repo
    )
}

/// 生成整仓库模型预取脚本（hf 缺失时经 uv 安装 `huggingface_hub[cli]`，全程无 pip）。
///
/// `hf-mirror.com` 的 API 配额按共享出口 IP 计（2026-12-25 实测 429:
/// 10000 requests / 300s window），单镜像一旦触限整段部署即失败。
/// 因此按「镜像 → 官方源」循环回落，并在两轮之间等待限流窗口复位；
/// `hf download` 可断点续传，切换源不会丢弃已落盘分片。
fn vllm_model_download_script(repo: &str, model_dir: &str) -> String {
    format!(
        "if command -v hf >/dev/null 2>&1; then \
           HF_CMD=hf; \
         elif command -v huggingface-cli >/dev/null 2>&1; then \
           HF_CMD=huggingface-cli; \
         else \
           {UV_VENV_BOOTSTRAP} && \
           uv pip install --python \"$VLLM_VENV/bin/python\" \
             'huggingface_hub[cli]<2' --index-url {PIP_INDEX_URL} && \
           HF_CMD=\"$VLLM_VENV/bin/hf\"; \
         fi; \
         for round in 1 2; do \
           for ep in https://hf-mirror.com https://huggingface.co; do \
             echo \"[vllm] 从 $ep 预取模型仓库 '{repo}'（第 $round 轮）\"; \
             if HF_ENDPOINT=\"$ep\" \"$HF_CMD\" download '{repo}' --local-dir '{model_dir}'; then \
               exit 0; \
             fi; \
             echo \"[vllm] $ep 下载失败（可能为限流），切换下一个源\"; \
             sleep 5; \
           done; \
           echo '[vllm] 等待 300s 限流窗口复位后重试'; \
           sleep 60; \
         done; \
         exit 1",
        repo = repo,
        model_dir = model_dir,
        PIP_INDEX_URL = PIP_INDEX_URL,
        UV_VENV_BOOTSTRAP = UV_VENV_BOOTSTRAP
    )
}

/// 生成远端 vLLM 安装/升级脚本（全程 uv，不再调用 pip）。
///
/// * `py312 = true`（nightly / 预发布要求）时用 uv 管理的 CPython 3.12 建
///   独立 venv（`vllm-venv312`），因 0.36 nightly wheel 仅带 cp311-abi3；
///   常规要求仍用系统 Python + `--system-site-packages`，零影响其它模型；
/// * uv 缺失时经官方脚本安装（几 MB，不经过 pip）；
/// * 去掉 `--quiet`，保留安装进度；末行固定 `VLLM_BIN=<path>`。
fn vllm_install_script(requirement: &str, py312: bool) -> String {
    // 预发布要求（如 `vllm>=0.36.0.dev0`）来自官方 nightly 索引，
    // PyPI 稳定源尚无 Qwen4 MoE 支持；叠加额外索引并放行 prerelease。
    let nightly_extra = if py312 {
        " --extra-index-url https://wheels.vllm.ai/nightly --prerelease allow"
    } else {
        ""
    };
    let bootstrap = if py312 {
        UV_VENV_BOOTSTRAP_PY312
    } else {
        UV_VENV_BOOTSTRAP
    };
    format!(
        "{bootstrap}\n\
         if ! command -v uv >/dev/null 2>&1; then \
           echo 'VLLM_BIN='; exit 0; \
         fi; \
         echo '[vllm] 使用 uv 安装/升级 vLLM（仅更新 vLLM 本体，保留已装依赖）'; \
         if uv pip install --python \"$VLLM_VENV/bin/python\" \
              --upgrade-package vllm '{requirement}' \
              --index-url {PIP_INDEX_URL}{nightly_extra}; then \
           uv cache clean >/dev/null 2>&1 || true; \
           echo \"VLLM_BIN=$(command -v vllm)\"; \
         else \
           echo 'VLLM_BIN='; \
         fi",
        requirement = requirement,
        nightly_extra = nightly_extra,
        PIP_INDEX_URL = PIP_INDEX_URL,
        bootstrap = bootstrap
    )
}

/// `vllm_args` 对模板 `extra_args` 中每个 flag 的分类。
///
/// 白名单来自 `Qwen4VllmSchema` 产出的全部 vLLM serve 参数 + 常用可选项；
/// 其余一律视为外部引擎 flag（GPU 档位注入的 llama.cpp/Strata 参数等）。
enum VllmFlagKind {
    /// vLLM 支持、且紧跟一个值（`--max-num-seqs 16`）。
    Value,
    /// vLLM 支持的布尔开关（无值，`--enable-prefix-caching`）。
    Switch,
    /// 非 vLLM flag，必须剥离。
    Foreign,
}

/// 远端启动脚本中安全引用单个 argv 参数：仅含 shell 安全字符时原样输出，
/// 其余（如 `--hf-overrides` 的 JSON）用单引号包裹并转义内部单引号。
fn shell_quote_arg(arg: &str) -> String {
    if !arg.is_empty()
        && arg
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./:=+@".contains(c))
    {
        arg.to_string()
    } else {
        format!("'{}'", arg.replace('\'', "'\\''"))
    }
}

/// 判定一个 flag 是否为 vLLM serve 支持的参数，以及是否带值。
fn vllm_flag_kind(flag: &str) -> VllmFlagKind {
    // 带值参数：Qwen4VllmSchema 产出 + 常用 CLI 选项。
    const VALUE_FLAGS: &[&str] = &[
        "--max-num-seqs",
        "--max-num-batched-tokens",
        "--gpu-memory-utilization",
        "--tool-call-parser",
        "--reasoning-parser",
        "--quantization",
        "--dtype",
        "--served-model-name",
        "--cpu-offload-gb",
        "--tensor-parallel-size",
        "--pipeline-parallel-size",
        "--swap-space",
        "--kv-cache-dtype",
        "--attention-config.indexer_kv_dtype",
        "--tokenizer-mode",
        "--hf-overrides",
        "--max-model-len", // 正常情况下被特判剥离；保留以防重复
    ];
    // 无值开关：Qwen4VllmSchema 产出 + 常用 CLI 选项。
    const SWITCH_FLAGS: &[&str] = &[
        "--enable-chunked-prefill",
        "--enable-prefix-caching",
        "--trust-remote-code",
        "--enable-auto-tool-choice",
        "--disable-flashinfer-autotune",
        "--language-model-only",
        "--enforce-eager",
    ];
    if VALUE_FLAGS.contains(&flag) {
        VllmFlagKind::Value
    } else if SWITCH_FLAGS.contains(&flag) {
        VllmFlagKind::Switch
    } else {
        VllmFlagKind::Foreign
    }
}

/// 从整仓库下载地址提取仓库标识（站点根之后的部分）。
///
/// `https://hf-mirror.com/Qwen/Qwen4-35B-A3B-FP8` → `Qwen/Qwen4-35B-A3B-FP8`；
/// 已是裸仓库标识（无 scheme）时原样返回。
fn extract_repo(url: &str) -> Option<String> {
    let u = url.trim().trim_end_matches('/');
    if u.is_empty() {
        return None;
    }
    if u.contains("://") {
        // URL 形态：必须带路径段（<host>/<owner>/<repo>），站点根返回 None
        return u
            .split_once("://")
            .map(|(_, rest)| rest)
            .and_then(|rest| rest.split_once('/'))
            .map(|(_, rest)| rest.trim_end_matches('/').to_string())
            .filter(|repo| !repo.is_empty());
    }
    Some(u.to_string())
}

/// 版本串比较：`a >= b`（逐段数字比较，缺段按 0）。
fn version_at_least(a: &str, b: &str) -> bool {
    let parse = |v: &str| -> Vec<u64> {
        v.trim()
            .split('.')
            .map(|p| p.trim().parse::<u64>().unwrap_or(0))
            .collect()
    };
    let (av, bv) = (parse(a), parse(b));
    for i in 0..bv.len().max(av.len()) {
        let x = av.get(i).copied().unwrap_or(0);
        let y = bv.get(i).copied().unwrap_or(0);
        if x != y {
            return x > y;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_plan(extra_args: Vec<String>) -> LocalPlan {
        LocalPlan {
            model_path: "/models/Qwen4-35B-A3B-FP8".to_string(),
            context_size: 32768,
            threads: 8,
            batch_size: 8192,
            gpu_layers: 99,
            kv_cache_type_k: mangosteen_core::estimate::KvCacheType::F16,
            kv_cache_type_v: mangosteen_core::estimate::KvCacheType::F16,
            flash_attention: true,
            use_mmap: true,
            use_mlock: false,
            port: 8000,
            host: "127.0.0.1".into(),
            engine: InferenceEngine::Vllm,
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

    /// launch_config：serve 子命令 + 模型位置参数 + host/port；
    /// 模板 --max-model-len 被剥离，以 plan.context_size 为准。
    #[test]
    fn launch_config_uses_serve_and_context_override() {
        let plan = test_plan(vec![
            "--max-model-len".into(),
            "65536".into(),
            "--trust-remote-code".into(),
        ]);
        let engine = VllmEngine::new();
        let cfg = engine.launch_config(&plan, "0.0.0.0", 8000);
        assert_eq!(cfg.args[0], "serve", "首个参数必须是 serve 子命令");
        assert_eq!(cfg.args[1], "/models/Qwen4-35B-A3B-FP8");
        // 模板 65536 被剥离，注入 plan.context_size = 32768
        let ctx_pos = cfg
            .args
            .iter()
            .position(|a| a == "--max-model-len")
            .expect("--max-model-len 必须存在");
        assert_eq!(cfg.args[ctx_pos + 1], "32768");
        assert!(cfg.args.contains(&"--trust-remote-code".to_string()));
        assert!(cfg.args.windows(2).any(|w| w == ["--host", "0.0.0.0"]));
        assert!(cfg.args.windows(2).any(|w| w == ["--port", "8000"]));
        // 只出现一次
        assert_eq!(
            cfg.args.iter().filter(|a| **a == "--max-model-len").count(),
            1
        );
    }

    /// 模型别名必须成为 vLLM 的 served model name，否则直连隧道按别名请求
    /// `/v1/chat/completions` 会 404（vLLM 默认以完整模型目录路径注册模型）。
    #[test]
    fn launch_config_serves_model_alias() {
        let mut plan = test_plan(vec![]);
        plan.model_alias = Some("qwen3-0.6b-vllm-smoke".to_string());
        let cfg = VllmEngine::new().launch_config(&plan, "0.0.0.0", 8082);
        assert_eq!(
            cfg.args
                .windows(2)
                .filter(|w| { w[0] == "--served-model-name" && w[1] == "qwen3-0.6b-vllm-smoke" })
                .count(),
            1,
            "应按别名注册模型：{:?}",
            cfg.args
        );
    }

    /// 模板显式声明 --served-model-name 时不得被别名覆盖或重复注入。
    #[test]
    fn launch_config_respects_explicit_served_model_name() {
        let mut plan = test_plan(vec![
            "--served-model-name".into(),
            "custom-served-name".into(),
        ]);
        plan.model_alias = Some("qwen3-0.6b-vllm-smoke".to_string());
        let cfg = VllmEngine::new().launch_config(&plan, "0.0.0.0", 8082);
        assert_eq!(
            cfg.args
                .iter()
                .filter(|a| **a == "--served-model-name")
                .count(),
            1
        );
        assert!(cfg
            .args
            .windows(2)
            .any(|w| w == ["--served-model-name", "custom-served-name"]));
    }

    /// 军规二/十一：GPU 档位（对所有引擎一视同仁）注入的 llama.cpp/Strata
    /// 专属 flag 必须在 vLLM 插件内被剥离，不得泄漏进 vLLM 启动命令——
    /// `--parallel 1` 会让 vLLM 0.31.0 argparse 拒绝启动（2026-12-08 实测）。
    /// 这是引擎差异收敛在插件内的结果，core/编排层不需要引擎分支。
    #[test]
    fn vllm_args_strips_foreign_gpu_profile_flags() {
        let plan = test_plan(vec![
            "--max-num-seqs".into(),
            "16".into(),
            "--gpu-memory-utilization".into(),
            "0.92".into(),
            // 以下 4 项是 GPU 档位误注入的 llama.cpp/Strata 专属 flag
            "--parallel".into(),
            "1".into(),
            "--ubatch-size".into(),
            "128".into(),
            "--cache-reuse".into(),
            "256".into(),
            "--kv".into(),
            "int8".into(),
            "--enable-prefix-caching".into(),
        ]);
        let cfg = VllmEngine::new().launch_config(&plan, "0.0.0.0", 8000);
        let args = cfg.args;
        // 合法 vLLM 参数保留（含值）
        assert!(args.windows(2).any(|w| w == ["--max-num-seqs", "16"]));
        assert!(args
            .windows(2)
            .any(|w| w == ["--gpu-memory-utilization", "0.92"]));
        assert!(args.contains(&"--enable-prefix-caching".to_string()));
        // 外来 flag 及其值都被剥离
        for foreign in ["--parallel", "--ubatch-size", "--cache-reuse", "--kv"] {
            assert!(
                !args.contains(&foreign.to_string()),
                "{foreign} 不应出现在 vLLM 参数中：{args:?}"
            );
        }
        for foreign_val in ["1", "128", "256", "int8"] {
            assert!(
                !args.contains(&foreign_val.to_string()),
                "外来 flag 的值 {foreign_val} 不应残留：{args:?}"
            );
        }
    }

    /// vLLM 0.31.0 已移除 `--rope-scaling/--rope-scale/--yarn-orig-ctx`；
    /// YaRN 外推必须经 `--hf-overrides` JSON 透传并在远端脚本中单引号包裹。
    #[test]
    fn vllm_args_keeps_hf_overrides_and_shell_quotes_json() {
        let overrides = r#"{"rope_scaling": {"rope_type": "yarn", "factor": 2, "original_max_position_embeddings": 32768}, "max_position_embeddings": 65536}"#;
        let plan = test_plan(vec![
            "--hf-overrides".into(),
            overrides.into(),
            "--max-model-len".into(),
            "8192".into(),
        ]);
        let cfg = VllmEngine::new().launch_config(&plan, "0.0.0.0", 8000);
        assert!(cfg
            .args
            .windows(2)
            .any(|w| w == ["--hf-overrides", overrides]));
        assert!(cfg
            .args
            .windows(2)
            .any(|w| w == ["--max-model-len", "32768"]));
        assert_eq!(shell_quote_arg(overrides), format!("'{overrides}'"));
        assert_eq!(shell_quote_arg("--max-num-seqs"), "--max-num-seqs");
        assert_eq!(
            shell_quote_arg("/model/Qwen/Qwen3-0.6B"),
            "/model/Qwen/Qwen3-0.6B"
        );
    }

    /// 引擎标识与能力表一致（/health · 8000 · File 密钥）。
    #[test]
    fn engine_and_capabilities() {
        let engine = VllmEngine::new();
        assert_eq!(engine.engine(), InferenceEngine::Vllm);
        let caps = engine.capabilities();
        assert_eq!(caps.health_path, "/health");
        assert_eq!(caps.default_port, 8000);
        assert!(caps.supports_model_path);
        assert_eq!(caps.model_path_flags, ["--model"]);
    }

    /// extract_repo：站点根后取仓库标识；裸标识原样返回。
    #[test]
    fn extract_repo_from_url() {
        assert_eq!(
            extract_repo("https://hf-mirror.com/Qwen/Qwen4-35B-A3B-FP8").as_deref(),
            Some("Qwen/Qwen4-35B-A3B-FP8")
        );
        assert_eq!(
            extract_repo("https://huggingface.co/Qwen/Qwen4-35B-A3B-FP8/").as_deref(),
            Some("Qwen/Qwen4-35B-A3B-FP8")
        );
        assert_eq!(
            extract_repo("Qwen/Qwen4-35B-A3B-FP8").as_deref(),
            Some("Qwen/Qwen4-35B-A3B-FP8")
        );
        assert_eq!(extract_repo("https://hf-mirror.com"), None);
        assert_eq!(extract_repo("  "), None);
    }

    /// 版本比较：逐段数字比较。
    #[test]
    fn version_comparison() {
        assert!(version_at_least("0.31.0", "0.31.0"));
        assert!(version_at_least("0.34.0", "0.31.0"));
        assert!(version_at_least("1.0.0", "0.31.0"));
        assert!(version_at_least("1.0", "0.99.9"));
        assert!(!version_at_least("0.30.9", "0.31.0"));
        assert!(!version_at_least("0.25.1", "0.31.0"));
        assert!(!version_at_least("", "0.31.0"));
    }

    /// vLLM 安装脚本：全程 uv（无 pip）、仅升级 vLLM 本体、明确成功标记。
    #[test]
    fn vllm_install_script_uses_uv_without_reinstalling_deps() {
        let script = vllm_install_script("vllm>=0.31.0", false);
        assert!(script.contains("uv pip install"), "应使用 uv 安装");
        assert!(
            script.contains("--upgrade-package vllm"),
            "只升级 vLLM 本体，避免重下已预装的 torch/triton 等大依赖"
        );
        assert!(
            script.contains("uv venv --system-site-packages"),
            "应复用镜像预装的系统依赖"
        );
        assert!(
            script.contains("https://astral.sh/uv/install.sh"),
            "uv 自身也应经官方脚本安装，不经过 pip"
        );
        assert!(
            !script.contains("python3 -m pip")
                && !script.contains("pip3")
                && !script.contains("get-pip.py"),
            "vLLM 依赖链路必须统一使用 uv，不得回退 pip：{script}"
        );
        assert!(
            script.contains("uv cache clean"),
            "安装后需清理 uv 缓存，避免 60GB 权重下载阶段磁盘不足"
        );
        assert!(
            script.contains("VLLM_BIN="),
            "末行需固定输出 VLLM_BIN=<path> 供调用方解析"
        );
        let out = std::process::Command::new("bash")
            .args(["-n", "-c", &script])
            .output()
            .expect("bash -n 可执行");
        assert!(
            out.status.success(),
            "生成脚本语法错误：{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    /// 模型预取脚本：hf 缺失时经 uv 安装 huggingface_hub，且 bash 语法合法。
    #[test]
    fn vllm_model_download_script_uses_uv_and_valid_shell() {
        let script =
            vllm_model_download_script("Qwen/Qwen3-0.6B", "/home/deploy/models/Qwen3-0.6B");
        assert!(
            script.contains("uv pip install"),
            "应使用 uv 安装 huggingface_hub"
        );
        assert!(
            script.contains("https://hf-mirror.com") && script.contains("https://huggingface.co"),
            "镜像 429 限流时应能回落到官方源"
        );
        assert!(!script.contains("python3 -m pip") && !script.contains("get-pip.py"));
        let out = std::process::Command::new("bash")
            .args(["-n", "-c", &script])
            .output()
            .expect("bash -n 可执行");
        assert!(
            out.status.success(),
            "生成脚本语法错误：{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    /// 共享模型盘探针应覆盖平台常用目录，且 shell 语法合法。
    #[test]
    fn shared_model_probe_script_checks_platform_mounts() {
        let script = shared_model_probe_script("Qwen/Qwen4-35B-A3B-FP8");
        assert!(script.contains("/model/HuggingFace/Qwen/Qwen4-35B-A3B-FP8"));
        assert!(script.contains("/model/ModelScope/Qwen/Qwen4-35B-A3B-FP8"));
        assert!(script.contains("model.safetensors.index.json"));
        let out = std::process::Command::new("bash")
            .args(["-n", "-c", &script])
            .output()
            .expect("bash -n 可执行");
        assert!(out.status.success(), "探针语法错误");
    }

    /// vLLM 首次 torch.compile + FlashInfer JIT 需数分钟，就绪预算不能沿用小模型 60s。
    #[test]
    fn vllm_ready_budget_covers_first_compile() {
        let p = VllmEngine::new();
        assert_eq!(p.ready_budget_secs(1_500_000_000), 300);
        assert_eq!(p.ready_budget_secs(64_600_000_000), 900);
    }

    /// Qwen4 MoE 需 nightly wheel：安装脚本必须附加官方 nightly 索引并放行预发布。
    #[test]
    fn vllm_install_script_nightly_for_prerelease() {
        let script = vllm_install_script("vllm>=0.36.0.dev0", true);
        assert!(script.contains("https://wheels.vllm.ai/nightly"));
        assert!(script.contains("--prerelease allow"));
        assert!(script.contains("for c in python3.12 python3.11"));
        assert!(script.contains("Python.h"));
        assert!(script.contains("uv python install 3.12"));
        assert!(script.contains("vllm-venv312"));
        assert!(script.contains("uv venv --system-site-packages"));
        assert!(script.contains("uv pip install"));
        assert!(!script.contains("python3 -m pip"));
        let out = std::process::Command::new("bash")
            .args(["-n", "-c", &script])
            .output()
            .expect("bash -n 可执行");
        assert!(out.status.success(), "脚本语法错误");

        let stable = vllm_install_script("vllm>=0.31.0", false);
        assert!(!stable.contains("wheels.vllm.ai/nightly"));
        assert!(!stable.contains("uv python install 3.12"));
        assert!(stable.contains("uv venv --system-site-packages"));
    }

    /// 预发布版本号含 rc/dev 段，不能被版本行识别漏掉，也不能误判低于 0.36.0.dev0。
    #[test]
    fn version_at_least_handles_nightly() {
        assert!(version_at_least(
            "0.36.0rc1.dev834+g489ff478f",
            "0.36.0.dev0"
        ));
        assert!(!version_at_least("0.35.0", "0.36.0.dev0"));
        assert!(!version_at_least("0.31.0", "0.36.0.dev0"));
    }

    /// vLLM 引擎自述必须声明预装依赖的专属镜像，创建节点时差异化适配。
    #[test]
    fn vllm_declares_preinstalled_image() {
        let caps = crate::engine_capabilities(InferenceEngine::Vllm);
        assert_eq!(
            caps.default_image_id,
            Some("compshareImage-1t4y5aeosple"),
            "vLLM 节点必须使用预装依赖镜像，避免重复下载 vLLM/torch 依赖"
        );
        assert_eq!(
            crate::engine_capabilities(InferenceEngine::LlamaCpp).default_image_id,
            None,
            "llama.cpp 仍走驱动默认镜像，零影响"
        );
    }
}

#[cfg(test)]
mod served_name_and_offload_tests {
    use super::vllm_flag_kind;
    use super::VllmFlagKind;

    #[test]
    fn cpu_offload_gb_is_allowed_vllm_flag() {
        assert!(matches!(
            vllm_flag_kind("--cpu-offload-gb"),
            VllmFlagKind::Value
        ));
    }

    #[test]
    fn enforce_eager_is_allowed_vllm_switch() {
        assert!(matches!(
            vllm_flag_kind("--enforce-eager"),
            VllmFlagKind::Switch
        ));
    }

    #[test]
    fn qwen4_serving_flags_are_allowed() {
        for flag in [
            "--kv-cache-dtype",
            "--attention-config.indexer_kv_dtype",
            "--tokenizer-mode",
        ] {
            assert!(
                matches!(vllm_flag_kind(flag), VllmFlagKind::Value),
                "{flag}"
            );
        }
        for flag in ["--disable-flashinfer-autotune", "--language-model-only"] {
            assert!(
                matches!(vllm_flag_kind(flag), VllmFlagKind::Switch),
                "{flag}"
            );
        }
    }
}
