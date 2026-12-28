//! 架构分层约束的自动化校验。
//!
//! 本测试把提示词里的**强制设计约束**变成可执行的断言。任何违反都会让
//! `cargo test` 失败，从而在 CI 阶段拦住架构腐化。
//!
//! ## 被守护的约束
//!
//! | 编号 | 约束 | 校验方式 |
//! |------|------|----------|
//! | C1 | 网关唯一收口：CLI 不直连本地引擎 / 云厂商抽象 | 检查 CLI 的 Cargo.toml 依赖与源码 `use` |
//! | C2 | 平台无关：核心层不出现 `cfg(target_os)`；OS 差异在 platform 功能文件内 | 扫描各层源码 + 禁止 platform/os 目录 |
//! | C3 | **推理引擎插件化**：编排主链路不出现引擎专属分支 | 扫描 gateway/scheduler/assess，要求经注册表分发 |
//! | C4 | 本地优先：`Scheduler::decide` 对本地可行输入必然返回本地 | 已在 scheduler 单测中覆盖，这里再做源码级检查 |
//! | C5 | 分层方向：只允许依赖更底层 | 检查各 crate 的依赖声明 |
//! | C6 | **五层架构完整性**：基线定义的模块都必须存在 | 检查关键文件与类型是否齐备 |
//!
//! ## 演进记录
//!
//! 早先有两条约束是「单引擎 / 单格式」时代的产物，与新基线冲突，已改写：
//!
//! | 旧约束 | 旧语义 | 现约束 |
//! |--------|--------|--------|
//! | C3 | 全仓不出现 vLLM / TensorRT 等引擎名 | 引擎差异必须插件化（可多引擎） |
//! | 格式 | 只支持 GGUF | 下载不限格式，但必须标识类型 |
//!
//! 测试通过读取仓库内的源文件实现——这不是「测试实现细节」，
//! 而是「测试架构契约」，正是这类约束最合适的校验手段。

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// 仓库根目录。
fn repo_root() -> PathBuf {
    // 测试运行时 cwd 是 crate 目录（crates/cli）
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("repo root")
        .to_path_buf()
}

/// 包名 → 目录名。
///
/// 目录统一去掉了 `mangosteen-` 前缀（`crates/core` → `crates/core`），
/// 但 Cargo 包名保留前缀（避免与 std 的 `core` 命名空间混淆）。
/// 本文件的断言一律用**包名**书写，这里做唯一一次换算。
fn crate_dir(crate_name: &str) -> String {
    crate_name
        .strip_prefix("mangosteen-")
        .unwrap_or(crate_name)
        .to_string()
}

/// 读取某 crate 的全部 `.rs` 源码（拼接）。
fn crate_sources(crate_name: &str) -> Vec<(PathBuf, String)> {
    let dir = repo_root()
        .join("crates")
        .join(crate_dir(crate_name))
        .join("src");
    let mut out = Vec::new();
    collect_rs(&dir, &mut out);
    // C11（单文件 ≤1500 行）治理把测试模块外挂为 `*_tests.rs`，由 hub 中
    // `#[cfg(test)] #[path = "..."] mod ...;` 引入——它们只在测试编译中
    // 可见，绝非生产代码。若混入生产扫描，测试夹具里的 `cfg(unix)`、
    // 模型家族名、大量 `unwrap()` 会被误判为架构违规（2026-12-09 踩过）。
    out.retain(|(p, _)| {
        !p.file_name()
            .and_then(|n| n.to_str())
            .map(|n| n.ends_with("_tests.rs"))
            .unwrap_or(false)
    });
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

fn collect_rs(dir: &Path, out: &mut Vec<(PathBuf, String)>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        if p.is_dir() {
            collect_rs(&p, out);
        } else if p.extension().map(|x| x == "rs").unwrap_or(false) {
            if let Ok(text) = std::fs::read_to_string(&p) {
                out.push((p, text));
            }
        }
    }
}

/// 读取 crate 的 Cargo.toml。
fn crate_manifest(crate_name: &str) -> String {
    let p = repo_root()
        .join("crates")
        .join(crate_dir(crate_name))
        .join("Cargo.toml");
    std::fs::read_to_string(&p).unwrap_or_default()
}

/// 去掉注释与字符串字面量后的源码，避免注释里的反例被误判。
///
/// 这是必要的：本仓库大量注释在**解释**为什么不用某个技术栈
/// （例如「禁止引入 vLLM」），若直接扫原文会把自己写死。
fn strip_comments_and_strings(src: &str) -> String {
    let mut out = String::with_capacity(src.len());
    let bytes: Vec<char> = src.chars().collect();
    let mut i = 0;
    let mut state = 0u8; // 0=code 1=line comment 2=block comment(depth) 3=string 4=raw?

    while i < bytes.len() {
        let c = bytes[i];
        let next = bytes.get(i + 1).copied().unwrap_or('\0');
        match state {
            0 => {
                if c == '/' && next == '/' {
                    state = 1;
                    i += 2;
                    continue;
                }
                if c == '/' && next == '*' {
                    state = 2;
                    i += 2;
                    continue;
                }
                if c == '"' {
                    state = 3;
                    out.push(' ');
                    i += 1;
                    continue;
                }
                out.push(c);
                i += 1;
            }
            1 => {
                if c == '\n' {
                    state = 0;
                    out.push('\n');
                }
                i += 1;
            }
            2 => {
                if c == '*' && next == '/' {
                    state = 0;
                    i += 2;
                    continue;
                }
                i += 1;
            }
            3 => {
                if c == '\\' {
                    i += 2;
                    continue;
                }
                if c == '"' {
                    state = 0;
                    out.push(' ');
                }
                i += 1;
            }
            _ => {
                i += 1;
            }
        }
    }
    out
}

/// 只剥注释、**保留字符串字面量**：用于检查代码里硬编码的家族名/量化名。
/// 与 `strip_comments_and_strings` 的区别是 state=3 时保留原文，
/// 否则注释里解释历史模型名的文字会误报。
fn strip_comments_keep_strings(src: &str) -> String {
    let mut out = String::with_capacity(src.len());
    let chars: Vec<char> = src.chars().collect();
    let mut i = 0;
    let mut state = 0u8; // 0=code 1=line comment 2=block comment 3=string
    while i < chars.len() {
        let c = chars[i];
        let next = chars.get(i + 1).copied().unwrap_or('\0');
        match state {
            0 => {
                if c == '/' && next == '/' {
                    state = 1;
                    i += 2;
                    continue;
                }
                if c == '/' && next == '*' {
                    state = 2;
                    i += 2;
                    continue;
                }
                if c == '"' {
                    state = 3;
                }
                out.push(c);
                i += 1;
            }
            1 => {
                if c == '\n' {
                    state = 0;
                    out.push('\n');
                }
                i += 1;
            }
            2 => {
                if c == '*' && next == '/' {
                    state = 0;
                    i += 2;
                    continue;
                }
                i += 1;
            }
            3 => {
                out.push(c);
                if c == '\\' {
                    if let Some(n) = chars.get(i + 1) {
                        out.push(*n);
                    }
                    i += 2;
                    continue;
                }
                if c == '"' {
                    state = 0;
                }
                i += 1;
            }
            _ => i += 1,
        }
    }
    out
}

/// 剥离 `#[cfg(test)] mod tests { ... }` 测试模块（平衡括号）。
///
/// 军规四裁决（REFACTOR-RESPONSIBILITY §2.4）：生产代码的平台分支才算
/// 违规，测试模块内的 `cfg(unix)` 不算。C2 扫描前先剥离测试模块。
fn strip_test_modules(src: &str) -> String {
    let mut out = String::with_capacity(src.len());
    let mut rest = src;
    while let Some(pos) = rest.find("#[cfg(test)]") {
        // 只处理紧跟 `mod` 的（属性后允许换行/空白）
        let after = rest[pos + "#[cfg(test)]".len()..].trim_start();
        if !after.starts_with("mod") {
            out.push_str(&rest[..pos + "#[cfg(test)]".len()]);
            rest = &rest[pos + "#[cfg(test)]".len()..];
            continue;
        }
        out.push_str(&rest[..pos]);
        // 找到 mod 体起点 `{`，做平衡括号匹配
        let brace = rest[pos..].find('{').expect("cfg(test) mod must have body");
        let body_start = pos + brace + 1;
        let mut depth = 1usize;
        let bytes = rest.as_bytes();
        let mut i = body_start;
        while i < bytes.len() && depth > 0 {
            match bytes[i] {
                b'{' => depth += 1,
                b'}' => depth -= 1,
                _ => {}
            }
            i += 1;
        }
        rest = &rest[i..];
    }
    out.push_str(rest);
    out
}

// ============================================================ C1

#[test]
fn c1_cli_does_not_depend_on_execution_crates() {
    let manifest = crate_manifest("mangosteen-cli");

    // CLI 只允许依赖：core（领域类型）、platform（路径/终端能力）、
    // gateway（唯一后端入口）
    for forbidden in ["mangosteen-engine", "mangosteen-provider"] {
        assert!(
            !manifest.contains(forbidden),
            "C1 违反：CLI 不得依赖 `{forbidden}`（网关唯一收口原则）。\
             所有算力操作必须经 `mangosteen-gateway`。"
        );
    }
    // 正向断言：必须确实依赖网关
    assert!(
        manifest.contains("mangosteen-gateway"),
        "CLI 必须依赖网关层作为唯一后端入口"
    );
}

#[test]
fn c1_cli_sources_do_not_import_execution_crates() {
    for (path, src) in crate_sources("mangosteen-cli") {
        let code = strip_comments_and_strings(&src);
        for forbidden in ["mangosteen_engine::", "mangosteen_provider::"] {
            assert!(
                !code.contains(forbidden),
                "C1 违反：{} 中出现 `{forbidden}`。\
                 CLI 只能通过网关层访问算力能力。",
                path.display()
            );
        }
    }
}

#[test]
fn c1_cli_does_not_talk_to_vendors_directly() {
    // CLI 不应自己发 HTTP 给云厂商，也不应自己拉起引擎
    for (path, src) in crate_sources("mangosteen-cli") {
        let code = strip_comments_and_strings(&src);
        for pattern in ["api.autodl.com", "api.ucloudai.com", "aliyuncs.com"] {
            assert!(
                !code.contains(pattern),
                "C1 违反：{} 中出现厂商 API 地址 `{pattern}`",
                path.display()
            );
        }
        // 只允许 gateway::GatewayServer 提供的 HTTP 服务，
        // 不允许 CLI 自建 TcpListener 去请求后端（serve 命令绑定监听是合法的）。
        // ui.rs / deploy.rs 的回环 /health 自检同理：它们只探测自己刚拉起
        // （或已存在）的 127.0.0.1 网关服务，不属于「自行请求后端/厂商」。
        if path
            .file_name()
            .map(|f| f == "serve.rs" || f == "ui.rs" || f == "deploy.rs")
            .unwrap_or(false)
        {
            continue;
        }
        assert!(
            !code.contains("TcpStream::connect"),
            "C1 违反：{} 自行发起 TCP 连接。转发必须由网关完成。",
            path.display()
        );
    }
}

// ============================================================ C2

#[test]
fn c2_core_has_no_platform_branches() {
    for (path, src) in crate_sources("mangosteen-core") {
        let src = strip_test_modules(&src);
        let code = strip_comments_and_strings(&src);
        for pat in [
            "cfg(target_os",
            "cfg!(target_os",
            "cfg(unix)",
            "cfg(windows)",
        ] {
            assert!(
                !code.contains(pat),
                "C2 违反：{} 出现平台分支 `{pat}`。\
                 平台差异必须收敛到 mangosteen-platform。",
                path.display()
            );
        }
    }
}

#[test]
fn c2_gateway_has_no_platform_branches() {
    for (path, src) in crate_sources("mangosteen-gateway") {
        let code = strip_comments_and_strings(&src);
        for pat in [
            "cfg(target_os",
            "cfg!(target_os",
            "cfg(unix)",
            "cfg(windows)",
        ] {
            assert!(
                !code.contains(pat),
                "C2 违反：{} 出现平台分支 `{pat}`",
                path.display()
            );
        }
    }
}

/// C2：OS 差异必须以「功能文件为单位」内联 `#[cfg]` 分支，不按操作系统拆目录。
///
/// 2026-12-08 决策回退：按 OS 拆目录让功能散落、看不到全貌，恢复为
/// 「一个功能一份文件，文件内用 `#[cfg(target_os)]` / `#[cfg(unix)]` 适配各平台」。
/// platform 是唯一最底层；OS 分支允许出现在 platform 的功能文件内，
/// 但上层 crate（core/session/engine/provider/gateway）仍禁止出现（由
/// `c2_platform_code_is_centralized` 守护）。
#[test]
fn c2_platform_os_differences_are_in_feature_files() {
    // 1) 不得再按操作系统拆目录。
    let os_dir = repo_root().join("crates/platform/src/os");
    assert!(
        !os_dir.exists(),
        "C2 违反：crates/platform/src/os/ 目录应已取消，OS 差异改回功能文件内 cfg 分支"
    );

    // 2) 平台差异确实内联在功能文件内（正向断言：关键文件含 cfg 分支）。
    let required_cfg_files = [
        "fs.rs",
        "paths.rs",
        "docconv.rs",
        "hardware.rs",
        "process.rs",
        "resmon.rs",
        "ssh.rs",
    ];
    for name in required_cfg_files {
        let path = repo_root().join("crates/platform/src").join(name);
        let src = std::fs::read_to_string(&path).unwrap_or_default();
        let src = strip_test_modules(&src);
        let code = strip_comments_and_strings(&src);
        assert!(
            code.contains("cfg(") || code.contains("cfg!("),
            "C2 违反：功能文件 {name} 缺少平台差异 cfg 分支（应在本文件内适配各 OS）"
        );
    }

    // 3) 平台专属 syscall API 只允许出现在 platform（上层由
    //    c2_platform_code_is_centralized / c2_core_no_direct_syscall_deps 守护）。
    //    这里确认 platform 的 Cargo.toml 仍持有 target-specific 依赖。
    let manifest = crate_manifest("mangosteen-platform");
    assert!(
        manifest.contains("cfg(unix)") || manifest.contains("target_os"),
        "C2 违反：platform 应保留 target-specific 依赖声明"
    );
}

/// C2：交叉编译发布件必须按平台隔离——发布矩阵覆盖五大 target。
#[test]
fn c2_release_matrix_covers_all_os_targets() {
    let workflow = std::fs::read_to_string(repo_root().join(".github/workflows/release.yml"))
        .unwrap_or_default();
    for target in [
        "aarch64-apple-darwin",
        "x86_64-apple-darwin",
        "x86_64-unknown-linux-gnu",
        "aarch64-unknown-linux-gnu",
        "x86_64-pc-windows-msvc",
    ] {
        assert!(
            workflow.contains(target),
            "C2 违反：发布矩阵缺少交叉编译 target `{target}`"
        );
    }
}

#[test]
fn c2_core_no_direct_syscall_deps() {
    // 2026-12-08：core **不得直接依赖** libc / windows-sys——syscall
    // 差异只允许收敛在 mangosteen-platform 的功能文件内。
    let manifest = crate_manifest("mangosteen-core");
    assert!(!manifest.contains("libc"), "core 不得直接依赖 libc");
    assert!(
        !manifest.contains("windows-sys"),
        "core 不得直接依赖 windows-sys"
    );
}

/// 平台专属代码必须只出现在平台适配层（或 CLI 的终端控制）。
#[test]
fn c2_platform_code_is_centralized() {
    // 允许出现平台分支的 crate
    let allowed: BTreeSet<&str> = ["mangosteen-platform", "mangosteen-cli"]
        .into_iter()
        .collect();

    for crate_name in [
        "mangosteen-core",
        "mangosteen-session",
        "mangosteen-engine",
        "mangosteen-provider",
        "mangosteen-gateway",
    ] {
        assert!(!allowed.contains(crate_name));
        for (path, src) in crate_sources(crate_name) {
            // 2026-12-08 决策回退：平台差异在 platform 功能文件内 cfg 分支。
            // 测试模块允许用 cfg(unix) 造平台专属夹具；只扫生产代码。
            let src = strip_test_modules(&src);
            let code = strip_comments_and_strings(&src);
            // 2026-12-07 评审补齐：旧检查只扫 libc::/windows_sys::，
            // 漏掉了 cfg(unix) + std::os::unix::fs::PermissionsExt 这类
            // 「不用 libc 但仍然跨平台分叉」的写法（provider 曾因此违规）。
            for pat in [
                "libc::",
                "windows_sys::",
                "cfg(target_os",
                "cfg!(target_os",
                "cfg(unix)",
                "cfg(windows)",
                "std::os::unix",
                "std::os::windows",
                "PermissionsExt",
                "from_mode(",
            ] {
                assert!(
                    !code.contains(pat),
                    "C2 违反：{} 出现平台分支/API `{pat}`。\n\
                     平台差异必须收敛到 mangosteen-platform。",
                    path.display()
                );
            }
        }
    }
}

// ============================================================ C3

/// C3 推理引擎插件化：编排主链路不得出现引擎专属分支。
///
/// 基线原文：「推理引擎插件化原则：新增推理框架仅需要在引擎管理模块
/// 新增插件，不改动调度主链路。」
///
/// 反例（曾经的写法）：
/// ```ignore
/// if engine == InferenceEngine::Ollama { /* Ollama 专用 */ }
/// ```
/// 这种代码每接一个框架就要改网关，正是约束要禁止的。
///
/// 现在的判定：编排主链路（gateway / scheduler / assess）里
/// **不得出现任何 `InferenceEngine::` 字面量**——出现了就说明
/// 某个引擎被特殊对待了。
#[test]
fn c3_engine_differences_are_pluginized() {
    // 编排主链路已按基线归位到 `mangosteen-orchestration`（第三层），
    // 因此引擎字面量禁令扫**编排层**；网关只做装配与协议转换。
    for crate_name in ["mangosteen-orchestration", "mangosteen-gateway"] {
        for (path, src) in crate_sources(crate_name) {
            // 设置页需要把可选引擎列成下拉项：那是**配置序列化**，不是
            // 按引擎分支的执行逻辑，允许出现枚举名。判据是文件归属：
            // 只有 `handlers/settings.rs` 这一处是配置读写。
            if path
                .file_name()
                .map(|f| f == "settings.rs")
                .unwrap_or(false)
            {
                continue;
            }
            let code = strip_comments_and_strings(&src);
            assert!(
                !code.contains("InferenceEngine::"),
                "C3 违反：{} 出现引擎字面量。引擎差异必须收敛到插件，\
                 主链路只允许通过 EngineRegistry 分发。",
                path.display()
            );
        }
    }

    // 编排主链路必须确实经注册表取插件（防止「删掉了分支但也没接上插件」）。
    // 编排逻辑分布在多个 `orchestrator*.rs` 平铺模块（deploy / lifecycle /
    // engine_admin 等），因此按整个 crate 汇总扫描，而不是只看单个文件。
    let orch: String = crate_sources("mangosteen-orchestration")
        .into_iter()
        .map(|(_, s)| strip_comments_and_strings(&s))
        .collect();
    assert!(
        orch.contains("engines_registry.get(") || orch.contains("engines_registry.by_name("),
        "C3 违反：编排层未通过注册表按引擎名取插件"
    );
}

/// C3 加固（2026-12-07 新军规十一）：编排层不得出现引擎/模型家族特化。
///
/// 背景：仅扫 `InferenceEngine::` 字面量挡不住这类写法——
/// `if is_qwen4_family(&plan.engine.extra_args) { ... }` 通过调用引擎
/// 专属函数实现了同样的特化，却完全绕过了旧检查。本检查堵住该缺口：
/// 1. 编排/网关不得直接引用远端引擎插件模块（差异必须走 EngineRegistry
///    或 EnginePlugin 通用钩子）；
/// 2. 源码不得硬编码具体模型家族/量化名（配置页除外）；
/// 3. 框架必须提供可扩展的通用钩子，差异有处可去。
#[test]
fn c3_orchestration_has_no_engine_family_specialization() {
    for crate_name in ["mangosteen-orchestration", "mangosteen-gateway"] {
        for (path, src) in crate_sources(crate_name) {
            // 设置页下拉项属于配置序列化，不是执行分支（与 C3 既有豁免一致）
            if path
                .file_name()
                .map(|f| f == "settings.rs")
                .unwrap_or(false)
            {
                continue;
            }
            // 军规十一只约束生产代码；测试夹具中的模型名不算特化。
            let src = strip_test_modules(&src);
            let code = strip_comments_and_strings(&src);
            // 远端引擎插件模块必须经注册表/插件接口访问，不得直接按名调用。
            // （本地 LlamaCppEngine 是历史依赖注入字段，由军规三重构跟踪，
            //  不在本条禁令范围。）
            for forbidden in [
                "mangosteen_engine::strata::",
                "mangosteen_engine::vllm::",
                "engine::strata::",
                "engine::vllm::",
            ] {
                assert!(
                    !code.contains(forbidden),
                    "新军规十一违反：{} 直接引用引擎专属模块 `{forbidden}`。\
                     差异必须收敛到 EnginePlugin 实现。",
                    path.display()
                );
            }
            // 家族名/量化名属于引擎插件的私有知识；出现在编排层即是特化。
            let lower = strip_comments_keep_strings(&src).to_lowercase();
            for literal in ["qwen4", "qwen35moe", "ud-q4_k_", "coder-iq1"] {
                assert!(
                    !lower.contains(literal),
                    "新军规十一违反：{} 硬编码模型家族/量化名 `{literal}`。\
                     编排层只处理通用部署语义。",
                    path.display()
                );
            }
        }
    }

    // 差异必须有「可去之处」：框架扩展能力不能被删掉。
    let plugin_src = crate_sources("mangosteen-engine")
        .into_iter()
        .find(|(p, _)| p.file_name().map(|f| f == "plugin.rs").unwrap_or(false))
        .map(|(_, s)| s)
        .expect("plugin.rs 必须存在");
    let code = strip_comments_and_strings(&plugin_src);
    for need in [
        "fn model_provisioning",
        "fn prepare_engine_managed_model",
        "fn health_poll_slice_secs",
        "fn health_poll_hint",
    ] {
        assert!(
            code.contains(need),
            "新军规十一违反：EnginePlugin 缺少通用扩展能力 `{need}`。\
             引擎差异必须在插件内表达，不能上浮到编排层。"
        );
    }
}

/// 引擎插件抽象必须存在，且内置清单只有一处。
///
/// 「内置清单只有一处」是防止漂移的关键：如果网关、配置、UI 各维护
/// 一份「支持哪些引擎」的列表，新增引擎时漏改一处就会表现为
/// 「设置页能选、部署说未适配」这类自相矛盾。
#[test]
fn c3_engine_registry_is_single_source() {
    let local: String = crate_sources("mangosteen-engine")
        .into_iter()
        .map(|(_, s)| s)
        .collect();
    let code = strip_comments_and_strings(&local);

    for need in [
        "pub trait EnginePlugin",
        "pub struct EngineRegistry",
        "pub fn with_builtin",
    ] {
        assert!(
            code.contains(need),
            "C3 违反：引擎管理模块缺少 `{need}`（插件化基础设施）"
        );
    }

    // 内置清单的**定义**只能有一处。
    //
    // 注意：网关调用 `EngineRegistry::with_builtin(...)` 是允许的
    // （那是「实例化」）；被禁止的是在别处**再定义**一份清单。
    for other in [
        "mangosteen-gateway",
        "mangosteen-platform",
        "mangosteen-provider",
        "mangosteen-cli",
    ] {
        for (path, src) in crate_sources(other) {
            let c = strip_comments_and_strings(&src);
            assert!(
                !c.contains("pub fn with_builtin"),
                "C3 违反：{} 自定义了引擎插件清单。\
                 内置清单必须唯一（在 mangosteen-engine）。",
                path.display()
            );
        }
    }
}

/// 未适配的引擎必须**不在**注册表里——这样网关会明确拒绝，
/// 而不是拿到一个默认实现然后启动超时。
#[test]
fn c3_unimplemented_engines_are_absent_from_registry() {
    // 这条是行为契约，实现在 local crate 的单测里（plugin::tests），
    // 这里做源码级确认：内置注册只登记已实现的引擎。
    // 2026-11-23 用户裁决：Ollama 移除。
    // 2026-12-07：当前内置登记 llama.cpp + Strata + vLLM 三个（vLLM 已实现
    // EnginePlugin，FP8 路径走插件）。
    let src = crate_sources("mangosteen-engine")
        .into_iter()
        .find(|(p, _)| p.file_name().map(|f| f == "plugin.rs").unwrap_or(false))
        .map(|(_, s)| s)
        .expect("plugin.rs 必须存在");
    let code = strip_comments_and_strings(&src);
    // 2026-12-07：内置清单改为静态注册项清单，各插件导出自己的 REGISTRATION。
    let i = code
        .find("pub static BUILTIN_REGISTRATIONS")
        .expect("BUILTIN_REGISTRATIONS");
    let seg = &code[i..];
    let end = seg.find(';').unwrap_or(seg.len());
    let body = &seg[..end];
    // 只允许登记已实现的引擎（llama.cpp + Strata + vLLM + ComfyUI + audio-service）
    let registrations = body.matches("::REGISTRATION").count();
    assert_eq!(
        registrations, 5,
        "内置注册应只登记已实现的引擎（llama.cpp + Strata + vLLM + ComfyUI + audio-service），实际 {registrations} 项"
    );
    // Ollama 已删除（2026-11-23 用户裁决）
    assert!(
        !body.contains("Ollama"),
        "Ollama 已从内置注册移除，静态清单不应再引用"
    );
}

/// 引擎静态注册原则：上层只认框架类型与推理名称，不认具体引擎 struct。
///
/// 旧写法 `use mangosteen_engine::LlamaCppEngine` 让网关/编排层与某个
/// 引擎强耦合；新增框架就要改上层装配代码。现在各插件导出 `REGISTRATION`，
/// 框架按名称实例化，上层只持有 `EngineBuildContext` / `EngineRegistry`。
#[test]
fn c3_no_concrete_engine_types_outside_engine() {
    for crate_name in ["mangosteen-orchestration", "mangosteen-gateway"] {
        for (path, src) in crate_sources(crate_name) {
            let src = strip_test_modules(&src);
            let code = strip_comments_and_strings(&src);
            for concrete in ["LlamaCppEngine", "StrataEngine", "VllmEngine"] {
                assert!(
                    !code.contains(concrete),
                    "C3 违反：{} 直接引用具体引擎类型 `{concrete}`。\n\
                     请通过 EngineRegistry::by_name（推理名称）或静态 REGISTRATION 选择插件。",
                    path.display()
                );
            }
        }
    }
}

/// C7：云供应商层只负责节点供应，不得持有模型下载/引擎启停逻辑。
///
/// 云端部署同样要下载模型、准备并拉起推理引擎；这些执行语义必须复用
/// `mangosteen-engine`，否则同一套「模型 → 引擎」行为会出现两份实现，
/// 改一处漏一处。
#[test]
fn c7_provider_does_not_run_models() {
    let forbidden = [
        "fn ensure_llama_server",
        "fn start_llama_server",
        "fn stop_llama_server",
        "fn download_model_remote",
    ];
    for (path, src) in crate_sources("mangosteen-provider") {
        let code = strip_comments_and_strings(&src);
        for pat in forbidden {
            assert!(
                !code.contains(pat),
                "C7 违反：{} 定义了 `{pat}`。\
                 模型/引擎执行属于 engine::node（2026-12-07 归位后），\
                 provider 只负责节点供给与连接。",
                path.display()
            );
        }
        // 加固（2026-12-07 provider/engine 职责归位）：provider 源码不得
        // 引用 engine crate——两 crate 平级，引擎执行一律经 orchestration
        // 的编排接缝（engine_ops）串联；provider 引导链的引擎预下载走
        // OrchestratorConfig::engine_pre_download 钩子（编排层注入）。
        assert!(
            !code.contains("mangosteen_engine::"),
            "C7 违反：{} 引用了 mangosteen_engine::。\
             provider 与 engine 平级互不依赖（军规五），\
             引擎执行请走 mangosteen_engine::node（在 orchestration 层调用）\
             或 OrchestratorConfig::engine_pre_download 钩子。",
            path.display()
        );
    }
}

/// C7b：`EnginePlugin` 是引擎抽象的唯一契约。
///
/// 2026-12-02 重构：废弃 `DeviceRuntime`（本地/远端双 trait 并存），
/// 统一为 `EnginePlugin`（plugin.rs），引擎进程管理由各插件自实现。
#[test]
fn c7_engine_plugin_is_the_only_runtime_contract() {
    let src: String = crate_sources("mangosteen-engine")
        .into_iter()
        .map(|(_, s)| s)
        .collect();
    let code = strip_comments_and_strings(&src);
    assert!(
        code.contains("pub trait EnginePlugin"),
        "C7 违反：device 缺少统一引擎契约（EnginePlugin）"
    );
    assert!(
        !code.contains("pub trait DeviceRuntime"),
        "C7 违反：DeviceRuntime 已废弃，不得再存在"
    );
}

/// C7c：云厂商静态注册与引擎同构——框架管理代码对厂商零感知。
///
/// 新增云厂商 = 实现 ProviderDriver + 导出 REGISTRATION + 清单加一行；
/// `registry.rs` 的构建逻辑、网关、编排器、CLI 都不出现厂商分支。
#[test]
fn c7_provider_registry_is_vendor_agnostic() {
    let registry = crate_sources("mangosteen-provider")
        .into_iter()
        .find(|(p, _)| p.file_name().map(|f| f == "registry.rs").unwrap_or(false))
        .map(|(_, s)| s)
        .expect("provider/registry.rs must exist");
    // 测试夹具允许出现厂商名（要构造具体配置）；只扫描生产代码段。
    let prod_end = registry.find("#[cfg(test)]").unwrap_or(registry.len());
    let code = strip_comments_and_strings(&registry[..prod_end]);

    for need in [
        "pub struct ProviderRegistration",
        "pub struct ProviderBuildContext",
        "pub static BUILTIN_PROVIDER_REGISTRATIONS",
        "fn build_one",
    ] {
        assert!(
            code.contains(need),
            "C7 违反：provider 注册表缺少 `{need}`（静态注册基础设施）"
        );
    }

    // 清单是唯一允许出现具体厂商模块路径的位置；REST 兜底必须最后。
    let start = code
        .find("pub static BUILTIN_PROVIDER_REGISTRATIONS")
        .expect("内置清单");
    let end = code[start..]
        .find("];")
        .map(|i| start + i + 2)
        .expect("清单结束");
    let list = &code[start..end];
    let vendor_pos = list
        .find("compshare::REGISTRATION")
        .expect("清单应引用专用驱动注册项");
    let rest_pos = list
        .find("REST_REGISTRATION")
        .expect("清单应有 REST 兜底项");
    assert!(
        vendor_pos < rest_pos,
        "C7 违反：REST 兜底项必须在专用驱动之后，否则专用协议会被通用路径误注册"
    );

    // 清单之外的 registry.rs 代码不得出现任何厂商字面量。
    let without_list = format!("{}{}", &code[..start], &code[end..]);
    assert!(
        !without_list.contains("compshare"),
        "C7 违反：registry.rs 的构建逻辑出现厂商特化。\
         新增云厂商应导出 REGISTRATION 并在清单加一行，框架管理代码零感知。"
    );
}

/// C7d：专用驱动导出静态注册项；上层 crate 不重复定义驱动清单。
#[test]
fn c7_provider_drivers_export_static_registration() {
    let compshare = crate_sources("mangosteen-provider")
        .into_iter()
        .find(|(p, _)| p.to_string_lossy().ends_with("compshare/mod.rs"))
        .map(|(_, s)| s)
        .expect("provider/compshare/mod.rs must exist");
    let code = strip_comments_and_strings(&compshare);
    assert!(
        code.contains("pub static REGISTRATION"),
        "C7 违反：专用云厂商未导出静态注册项"
    );
    assert!(
        code.contains("ProviderRegistration"),
        "C7 违反：注册项类型不是框架定义的 ProviderRegistration"
    );

    for crate_name in [
        "mangosteen-gateway",
        "mangosteen-orchestration",
        "mangosteen-cli",
    ] {
        for (path, src) in crate_sources(crate_name) {
            let c = strip_comments_and_strings(&src);
            assert!(
                !c.contains("pub static BUILTIN_PROVIDER_REGISTRATIONS"),
                "C7 违反：{} 自定义了云厂商清单。唯一来源必须是 provider crate。",
                path.display()
            );
        }
    }
}

// ============================================================ C4

/// C4：纯云端基线——调度器只产出云端方案。
///
/// 本地部署已随产品调整移除，原「本地优先 / 拒绝静默上云」守护已失效，
/// 替换为「decide() 必须构造云端方案、不得静默拒绝或回退本地」。
#[test]
fn c4_default_config_is_cloud_only() {
    let orch = crate_sources("mangosteen-orchestration")
        .into_iter()
        .find(|(p, _)| p.file_name().map(|f| f == "scheduler.rs").unwrap_or(false))
        .map(|(_, s)| s)
        .expect("orchestration/scheduler.rs must exist");
    let code = strip_comments_and_strings(&orch);
    assert!(
        code.contains("pub fn decide"),
        "C4 违反：调度器缺少 decide() 决策入口"
    );
    assert!(
        code.contains("build_cloud_plan"),
        "C4 违反：decide() 必须构造云端方案（纯云端基线）"
    );
}

// ============================================================ C5

#[test]
fn c5_dependency_direction_is_top_down() {
    // 每层只允许依赖更底层。
    // 2026-12-08 依赖方向（军规五/六）：
    //   platform（唯一最底层，OS 差异在各功能文件内 cfg 分支）
    //     ↑
    //   core ──→ models（内置大模型模板，与 core 平级）
    //     ↑        ↑
    //   session / engine / provider → orchestration → gateway → cli
    // 上层只见 core + models + platform；mangosteen-base 已删除。
    let rules: &[(&str, &[&str])] = &[
        // platform 是依赖图叶子节点，不依赖任何自家 crate
        ("mangosteen-platform", &[]),
        // core 是业务基础逻辑层：GGUF/模型/推理能力在此，平台能力取用 platform
        ("mangosteen-core", &["mangosteen-platform"]),
        // models 是模型模板扩展层：只取 core 的领域类型，不感知上层框架
        ("mangosteen-models", &["mangosteen-core"]),
        // session 只记录状态，不感知算力来源
        (
            "mangosteen-session",
            &["mangosteen-core", "mangosteen-platform"],
        ),
        (
            "mangosteen-engine",
            &[
                "mangosteen-core",
                "mangosteen-models",
                "mangosteen-platform",
            ],
        ),
        (
            // provider 与 engine 平级独立、互不依赖
            "mangosteen-provider",
            &["mangosteen-core", "mangosteen-platform"],
        ),
        (
            // 第三层编排调度核心：持有评估、决策、部署编排与运行生命周期。
            "mangosteen-orchestration",
            &[
                "mangosteen-core",
                "mangosteen-models",
                "mangosteen-platform",
                "mangosteen-session",
                "mangosteen-engine",
                "mangosteen-provider",
            ],
        ),
        (
            "mangosteen-gateway",
            &[
                "mangosteen-core",
                "mangosteen-models",
                "mangosteen-platform",
                // 网关要为上层暴露会话接口 → 依赖会话层
                "mangosteen-session",
                // 部署编排与运行生命周期在第三层，网关只做收口
                "mangosteen-orchestration",
                "mangosteen-engine",
                "mangosteen-provider",
                // 网关内嵌 Web 控制台静态资源
                "mangosteen-webui",
            ],
        ),
        (
            "mangosteen-cli",
            &[
                "mangosteen-core",
                "mangosteen-models",
                "mangosteen-platform",
                "mangosteen-gateway",
            ],
        ),
    ];

    let all = [
        "mangosteen-core",
        "mangosteen-models",
        "mangosteen-platform",
        "mangosteen-session",
        "mangosteen-engine",
        "mangosteen-provider",
        "mangosteen-orchestration",
        "mangosteen-gateway",
        "mangosteen-cli",
    ];

    for (crate_name, allowed) in rules {
        let manifest = crate_manifest(crate_name);
        for other in all {
            if other == *crate_name {
                continue;
            }
            let declared = manifest.contains(&format!("{other} = "));
            if allowed.contains(&other) {
                continue;
            }
            assert!(
                !declared,
                "C5 违反：`{crate_name}` 不得依赖 `{other}`（依赖方向必须自上而下）"
            );
        }
    }
}

/// C5：`mangosteen-base` 已融合进 platform，仓库中不得再有残留引用。
#[test]
fn c5_base_crate_is_removed() {
    assert!(
        !repo_root().join("crates/base").exists(),
        "C5 违反：crates/base 目录应已融合进 crates/platform"
    );
    let root_manifest = std::fs::read_to_string(repo_root().join("Cargo.toml")).unwrap_or_default();
    assert!(
        !root_manifest.contains("mangosteen-base") && !root_manifest.contains("crates/base"),
        "C5 违反：workspace 仍声明 mangosteen-base"
    );

    for manifest in std::fs::read_dir(repo_root().join("crates"))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().is_dir())
        .map(|e| e.path().join("Cargo.toml"))
    {
        let text = std::fs::read_to_string(&manifest).unwrap_or_default();
        assert!(
            !text.contains("mangosteen-base"),
            "C5 违反：{} 仍引用 mangosteen-base",
            manifest.display()
        );
    }

    // 源码与测试代码中也不得残留 base 引用（注释除外）。
    for crate_dir in std::fs::read_dir(repo_root().join("crates"))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().is_dir())
    {
        let mut files = Vec::new();
        collect_rs(&crate_dir.path(), &mut files);
        for (path, src) in files {
            let code = strip_comments_and_strings(&src);
            assert!(
                !code.contains("mangosteen_base") && !code.contains("mangosteen-base"),
                "C5 违反：{} 仍引用 mangosteen-base",
                path.display()
            );
        }
    }
}

/// C8：platform 是唯一最底层，core 直接依赖 platform。
#[test]
fn c8_platform_is_the_only_foundation() {
    let platform_manifest = crate_manifest("mangosteen-platform");
    for self_crate in [
        "mangosteen-core",
        "mangosteen-models",
        "mangosteen-gateway",
        "mangosteen-engine",
        "mangosteen-provider",
        "mangosteen-session",
        "mangosteen-orchestration",
    ] {
        assert!(
            !platform_manifest.contains(&format!("{self_crate} = ")),
            "C8 违反：platform 是依赖图最底层，不得依赖 `{self_crate}`"
        );
    }

    let core_manifest = crate_manifest("mangosteen-core");
    assert!(
        core_manifest.contains("mangosteen-platform = "),
        "C8 违反：core 必须显式依赖 mangosteen-platform"
    );

    // 大模型/推理能力归 core：GGUF 解析必须在 core 而非 platform。
    assert!(
        crate_has("mangosteen-core", "pub mod gguf;"),
        "C8 违反：GGUF/模型解析能力必须归 core"
    );
    assert!(
        !file_exists("crates/platform/src/gguf.rs"),
        "C8 违反：platform 不应保留 GGUF 解析实现"
    );
}

/// C3：设置页的引擎可选性必须以引擎静态注册表为唯一真相源（军规二 2026-12-09）。
///
/// 背景：`InferenceEngine` 枚举含 6 个变体，但注册表只有 3 个插件。若设置页
/// 按 `is_supported()`（声明支持）放行，用户能选到 Ollama（插件已删）或
/// SGLang/TensorRT（从未适配）——配置写得进去但部署必然失败。守护要求
/// settings handler 走 `plugin_for_name` 查询注册表，且 writes 侧拒绝未注册。
#[test]
fn c3_settings_engine_availability_uses_registry() {
    let src = crate_sources("mangosteen-gateway")
        .into_iter()
        .find(|(p, _)| p.file_name().map(|f| f == "settings.rs").unwrap_or(false))
        .map(|(_, s)| s)
        .expect("settings.rs 必须存在");
    let code = strip_comments_and_strings(&strip_test_modules(&src));
    let code_keep_strings = strip_comments_keep_strings(&strip_test_modules(&src));

    assert!(
        code.contains("plugin_for_name"),
        "C3 违反：settings.rs 必须通过 mangosteen_engine::plugin_for_name 查询注册状态"
    );
    assert!(
        code_keep_strings.contains("\"registered\""),
        "C3 违反：settings 列表必须返回 registered 字段供 UI 区分可部署引擎"
    );
}

/// C10：所有 curl 调用的参数必须由 `platform::curl` 统一构造（军规十）。
///
/// 背景（2026-12-09）：`core/download`、`provider/drivers/curl`、`platform/webfetch`
/// 曾各自拼 curl 参数，出现「同样禁重定向、有人写有人漏」的分裂。现在统一：
/// - 带认证头场景（云 API / 探活 / 转发）→ `curl::args()` / `shell_prefix()`（0 跳）；
/// - 无认证头场景（模型下载 / 网页抓取）→ `curl::args_follow()`（有限跳）。
///
/// 守护点：这几个文件必须出现统一模块调用，且不得再自行 `.arg("--location")` /
/// `.arg("--max-redirs")`（重定向策略只能由 platform 模块决定）。
#[test]
fn c10_all_curl_calls_use_platform_curl_module() {
    let targets = [
        (
            "mangosteen-core",
            "download.rs",
            "mangosteen_platform::curl::args_follow",
        ),
        (
            "mangosteen-platform",
            "webfetch.rs",
            "crate::curl::args_follow",
        ),
        (
            "mangosteen-provider",
            "curl.rs",
            "mangosteen_platform::curl::args",
        ),
    ];
    for (crate_name, file_name, required_call) in targets {
        let src = crate_sources(crate_name)
            .into_iter()
            .find(|(p, _)| p.file_name().map(|f| f == file_name).unwrap_or(false))
            .map(|(_, s)| s)
            .unwrap_or_else(|| panic!("C10：{crate_name}/{file_name} 必须存在"));
        let code = strip_comments_keep_strings(&strip_test_modules(&src));

        assert!(
            code.contains(required_call),
            "C10 违反：{crate_name}/{file_name} 必须通过 `{required_call}` 构造 curl 参数"
        );
        // 重定向策略只能由 platform::curl 决定，调用方不得自行拼装
        for forbidden in [".arg(\"--location\")", ".arg(\"--max-redirs\")"] {
            assert!(
                !code.contains(forbidden),
                "C10 违反：{crate_name}/{file_name} 不得自行拼装 `{forbidden}`，\
                 请使用 platform::curl 的 args / args_follow"
            );
        }
    }
}

/// C5：内置大模型模板必须是独立 crate，core 不得再持有模板实现。
///
/// 新增模型 = 在 `crates/models/src/` 下新增一个模板文件，
/// `build.rs` 自动发现并聚合；框架 crate 零改动。
#[test]
fn c5_models_is_independent_from_core() {
    assert!(
        file_exists("crates/models/Cargo.toml"),
        "C5 违反：内置模型模板应独立为 crates/models"
    );
    assert!(
        !repo_root().join("crates/core/src/template").exists(),
        "C5 违反：crates/core/src/template 已迁出，不得残留"
    );
    assert!(
        !crate_has("mangosteen-core", "pub mod template;"),
        "C5 违反：core 不得再声明 template 模块"
    );
    let manifest = crate_manifest("mangosteen-models");
    assert!(
        manifest.contains("mangosteen-core = "),
        "C5 违反：models 必须依赖 core 的领域类型"
    );
    for upper in [
        "mangosteen-engine",
        "mangosteen-orchestration",
        "mangosteen-gateway",
        "mangosteen-cli",
    ] {
        assert!(
            !manifest.contains(&format!("{upper} = ")),
            "C5 违反：models 不得反向依赖上层框架 `{upper}`"
        );
    }
    let build =
        std::fs::read_to_string(repo_root().join("crates/models/build.rs")).unwrap_or_default();
    assert!(
        build.contains("Path::new(\"src\")") && build.contains("n != \"lib.rs\""),
        "models/build.rs 必须自动扫描 src/ 并排除 lib.rs"
    );
}

// ============================================================ C6

/// 仓库内某文件是否存在（相对仓库根）。
fn file_exists(rel: &str) -> bool {
    repo_root().join(rel).is_file()
}

/// 某 crate 的源码里是否包含给定片段（**不去注释**，用于查类型/函数名）。
fn crate_has(crate_name: &str, needle: &str) -> bool {
    crate_sources(crate_name)
        .iter()
        .any(|(_, src)| src.contains(needle))
}

/// C6 基线五层架构完整性。
///
/// 逐层核对基线定义的模块是否**真的存在于代码里**。
///
/// 这条测试的意义：架构不能只写在文档里。文档说「有模型评估模块」，
/// 但代码里找不到对应类型，那就是空话。反过来，这条测试也防止
/// 「重构时不小心删掉了某一层的入口」。
#[test]
fn c6_five_layer_architecture_is_complete() {
    // ---------- 第一层：用户会话与交互层 ----------
    assert!(
        file_exists("crates/session/src/lib.rs"),
        "第一层缺少「用户会话管理」模块（mangosteen-session）"
    );
    assert!(
        crate_has("mangosteen-session", "pub struct SessionStore"),
        "第一层缺少会话存储（SessionStore）"
    );
    assert!(
        crate_has("mangosteen-session", "pub enum SessionKind"),
        "第一层应区分推理会话与部署任务会话（SessionKind）"
    );
    // 交互入口：CLI + 内嵌 Web UI
    assert!(file_exists("crates/cli/src/main.rs"), "缺少 CLI 入口");
    assert!(
        file_exists("crates/webui/src/lib.rs"),
        "第一层缺少独立 Web UI crate"
    );

    // ---------- 第二层：API 网关层（唯一收口） ----------
    assert!(
        file_exists("crates/gateway/src/server.rs"),
        "第二层缺少 API Server"
    );
    for module in [
        "crates/gateway/src/http/server.rs",
        "crates/gateway/src/http/request.rs",
        "crates/gateway/src/http/response.rs",
        "crates/gateway/src/http/router.rs",
        "crates/gateway/src/http/upstream.rs",
        "crates/gateway/src/http/handlers/mod.rs",
        "crates/gateway/src/http/handlers/status.rs",
        "crates/gateway/src/http/handlers/models.rs",
        "crates/gateway/src/http/handlers/pull.rs",
        "crates/gateway/src/http/handlers/deployment.rs",
        "crates/gateway/src/http/handlers/sessions.rs",
        "crates/gateway/src/http/handlers/inference.rs",
        "crates/gateway/src/http/handlers/attachments.rs",
        "crates/gateway/src/http/handlers/settings.rs",
    ] {
        assert!(file_exists(module), "第二层缺少 HTTP 模块边界：{module}");
    }
    let server = crate_sources("mangosteen-gateway")
        .into_iter()
        .find(|(p, _)| p.ends_with("http/server.rs"))
        .map(|(_, src)| src)
        .expect("HTTP server implementation must exist");
    assert!(
        !server.contains("pub struct ParsedRequest")
            && !server.contains("pub struct Response")
            && !server.contains("pub fn parse_request"),
        "HTTP request parsing and response DTOs must live in dedicated modules"
    );
    assert!(
        file_exists("crates/gateway/src/http/router.rs"),
        "第二层缺少独立 HTTP 路由模块"
    );

    for route in ["\"/v1/chat/completions\"", "\"/api/deploy\""] {
        assert!(
            crate_has("mangosteen-gateway", route),
            "API Server 缺少路由 {route}"
        );
    }

    // ---------- 第三层：编排调度核心层 ----------
    // 模块 1：引擎管理（插件式多推理框架）
    assert!(
        file_exists("crates/engine/src/plugin.rs"),
        "第三层缺少「引擎管理」插件模块"
    );
    assert!(
        crate_has("mangosteen-engine", "pub trait EnginePlugin"),
        "引擎管理缺少插件抽象（EnginePlugin）"
    );
    // 模块 2：模型评估
    assert!(
        file_exists("crates/orchestration/src/assess.rs"),
        "第三层缺少「模型评估」模块"
    );
    assert!(
        crate_has("mangosteen-orchestration", "pub struct Assessor"),
        "模型评估缺少 Assessor"
    );
    // 模块 3：节点选择（多云调度决策器）
    assert!(
        file_exists("crates/orchestration/src/scheduler.rs"),
        "第三层缺少「节点选择」模块"
    );
    assert!(
        crate_has("mangosteen-orchestration", "pub fn decide"),
        "节点选择缺少决策入口（decide）"
    );
    // 模块 3.5：部署编排与运行生命周期（第三层的执行面）
    // launch.rs 已随「本地推理交由 Ollama」的产品调整移除；
    // 云端提交（commit_cloud）在 provision.rs，预览在 preview.rs。
    for f in [
        "crates/orchestration/src/runtime.rs",
        "crates/orchestration/src/deploy.rs",
        "crates/orchestration/src/evaluate.rs",
        "crates/orchestration/src/provision.rs",
        "crates/orchestration/src/preview.rs",
        "crates/orchestration/src/lifecycle.rs",
        "crates/orchestration/src/query.rs",
    ] {
        assert!(file_exists(f), "第三层缺少「部署编排与生命周期」模块：{f}");
    }
    // 模块目录只用于真实子命名空间：同名单模块必须平铺成 `<name>.rs`，
    // 不得出现 `orchestration/src/orchestrator/` 这类重复层级。
    assert!(
        !file_exists("crates/orchestration/src/orchestrator/mod.rs")
            && !file_exists("crates/gateway/src/gateway/mod.rs")
            && !file_exists("crates/core/src/transport/mod.rs"),
        "同名单模块必须使用平铺文件，不得再引入同层目录"
    );
    assert!(
        crate_has("mangosteen-orchestration", "pub struct Orchestrator"),
        "部署编排核心缺少 Orchestrator"
    );
    // 模块 4：节点配置（本地 / 云端两套配置生成）
    assert!(
        crate_has("mangosteen-core", "pub struct LocalPlan"),
        "节点配置缺少本地方案（LocalPlan）"
    );
    assert!(
        crate_has("mangosteen-core", "pub struct CloudPlan"),
        "节点配置缺少云端方案（CloudPlan）"
    );
    // 模块 5：多云厂商插件适配
    assert!(
        file_exists("crates/provider/src/registry.rs"),
        "第三层缺少多云驱动注册表"
    );
    assert!(
        crate_has("mangosteen-core", "pub trait ProviderDriver"),
        "多云抽象缺少驱动接口（ProviderDriver）"
    );

    // ---------- 第四层：资产与执行层 ----------
    // （2026-12-07 core/base 语义归位：模型下载/量化/台账是业务能力，
    // 已从 base 上移到 core；base 只留与业务无关的基础能力。）
    // 模块 1：模型下载管理
    assert!(
        crate_has("mangosteen-core", "pub fn download_model"),
        "第四层缺少「模型下载管理」"
    );
    // 模块 2：模型量化管理（可选能力）
    assert!(
        file_exists("crates/core/src/quantize.rs"),
        "第四层缺少「模型量化管理」模块（基线的可选工具能力）"
    );
    assert!(
        crate_has("mangosteen-core", "pub struct QuantizeRequest"),
        "量化模块缺少任务描述（QuantizeRequest）"
    );
    // 模块 3：加载执行
    //
    // 本地进程启动（EngineHandle / launch）已撤销：Mangosteen 只部署到
    // 云端/远端节点，编排层消费 EnginePlugin::launch_config 生成远端
    // SSH 拉起参数。守护对象改为「引擎插件化」本体。
    assert!(
        crate_has("mangosteen-engine", "pub struct LlamaCppEngine"),
        "第四层缺少 llama.cpp 引擎插件（LlamaCppEngine）"
    );
    assert!(
        crate_has("mangosteen-engine", "pub struct EngineRegistry"),
        "第四层缺少引擎插件注册表（EngineRegistry）"
    );

    // ---------- 第五层：基础支撑层 ----------
    assert!(
        crate_has("mangosteen-core", "pub struct Config"),
        "第五层缺少配置持久化（Config）"
    );
    assert!(
        crate_has("mangosteen-core", "pub struct StateStore"),
        "第五层缺少状态持久化（StateStore）（2026-12-07 迁至 core）"
    );
    assert!(
        crate_has("mangosteen-platform", "pub struct AccessGuard"),
        "第五层缺少文件访问权限控制（AccessGuard）"
    );
    assert!(
        file_exists("crates/platform/src/process.rs"),
        "第五层缺少进程/平台基础能力"
    );
}

/// C6 会话层不得感知算力来源。
///
/// 基线把会话管理放在**第一层**，它的职责是「维护任务状态、上下文、
/// 操作记录」，不判断能不能部署、不启动引擎。若它引用了引擎或云厂商，
/// 就说明分层被打穿了。
#[test]
fn c6_session_layer_does_not_know_about_compute() {
    for (path, src) in crate_sources("mangosteen-session") {
        let code = strip_comments_and_strings(&src);
        for forbidden in [
            "LlamaCppEngine",
            "EngineHandle",
            "CloudOrchestrator",
            "ProviderDriver",
            "deploy(",
        ] {
            assert!(
                !code.contains(forbidden),
                "C6 违反：{} 出现 `{forbidden}`。\
                 会话层只记录状态，不得参与部署或引擎管理。",
                path.display()
            );
        }
    }
}

// ============================================================ 其它结构约束

#[test]
fn workspace_contains_all_layers() {
    let manifest = std::fs::read_to_string(repo_root().join("Cargo.toml")).unwrap();
    for c in [
        "mangosteen-core",
        "mangosteen-models",
        "mangosteen-platform",
        "mangosteen-session",
        "mangosteen-engine",
        "mangosteen-provider",
        "mangosteen-gateway",
        "mangosteen-cli",
    ] {
        // 目录名去掉了 `mangosteen-` 前缀，包名保留。
        let dir = c.strip_prefix("mangosteen-").unwrap_or(c);
        assert!(
            manifest.contains(&format!("crates/{dir}")),
            "工作区缺少 crate `{c}`（目录 crates/{dir}）"
        );
        // `mangosteen-cli` 是二进制目标，不出现在 [workspace.dependencies]，
        // 只校验目录存在（上面那条）与它自己的 Cargo.toml 存在。
        if c != "mangosteen-cli" {
            assert!(
                manifest.contains(&format!("{c} = ")),
                "工作区缺少 crate `{c}` 的包名声明"
            );
        }
    }
}

#[test]
fn no_unwrap_in_production_paths() {
    // 生产代码中 `unwrap()` 会在异常输入下 panic，对客户端是致命的。
    // 允许在测试模块与非关键常量解析中使用，因此只做**统计性**检查：
    // 每千行 unwrap 数必须低于阈值，防止成片蔓延。
    let mut total_lines = 0usize;
    let mut total_unwraps = 0usize;

    for crate_name in [
        "mangosteen-core",
        "mangosteen-platform",
        "mangosteen-engine",
        "mangosteen-provider",
        "mangosteen-gateway",
    ] {
        for (_, src) in crate_sources(crate_name) {
            // 只看测试模块之前的部分
            let prod = match src.find("#[cfg(test)]") {
                Some(pos) => &src[..pos],
                None => &src[..],
            };
            let code = strip_comments_and_strings(prod);
            total_lines += code.lines().count();
            total_unwraps += code.matches(".unwrap()").count();
        }
    }

    let per_kloc = total_unwraps as f64 * 1000.0 / total_lines.max(1) as f64;
    assert!(
        per_kloc < 3.0,
        "生产代码中 unwrap 密度过高：{total_unwraps} 次 / {total_lines} 行 = {per_kloc:.2}/kloc。\
         请改用 ? 或显式 match。"
    );
}

/// 多模型格式：下载**不限格式**，但必须标识类型。
///
/// 基线原文：「支持多种模型格式（GGUF、Safetensors 等）」。
///
/// 这条**取代**了旧约束「只支持 GGUF」。旧语义下下载会按扩展名过滤，
/// 挡住了用 vLLM / SGLang / TensorRT 的用户。现在改为：任何格式都能下，
/// 但必须如实标注是什么格式，让用户按自己用的引擎判断。
#[test]
fn multi_format_is_identified_not_filtered() {
    let src = crate_sources("mangosteen-core")
        .into_iter()
        .find(|(p, _)| p.file_name().map(|f| f == "download.rs").unwrap_or(false))
        .map(|(_, s)| s)
        .expect("download.rs 必须存在");
    let code = strip_comments_and_strings(&src);

    // 必须有多格式识别能力
    assert!(
        code.contains("fn detect_format"),
        "下载层必须能识别模型格式（否则用户不知道自己下的是什么）"
    );

    // 格式名本身是**字符串字面量**，会被剥离器抹掉，所以这里查原文。
    // 只在 detect_format 函数体内查，避免被注释或无关代码误命中。
    let i = src.find("fn detect_format").expect("detect_format");
    let seg = &src[i..];
    let end = seg.find("\n}\n").unwrap_or(seg.len().min(2000));
    let body = &seg[..end];
    for fmt in ["gguf", "safetensors", "onnx", "pytorch"] {
        assert!(
            body.contains(fmt),
            "格式识别必须覆盖 `{fmt}`（基线要求支持多格式）"
        );
    }
}

/// 模型登记仍必须读 GGUF 元数据——非 GGUF 只能作文件管理。
///
/// 这是当前阶段的**真实边界**，不能假装支持：资源评估依赖
/// `block_count` / `embedding_length` 等字段，safetensors 没有这些。
/// 如实标注比「假装能部署」重要。
#[test]
fn model_registration_still_requires_gguf_metadata() {
    let src = crate_sources("mangosteen-core")
        .into_iter()
        .find(|(p, _)| p.file_name().map(|f| f == "models.rs").unwrap_or(false))
        .map(|(_, s)| s)
        .expect("models.rs 必须存在");
    let code = strip_comments_and_strings(&src);
    assert!(
        code.contains("gguf::") || code.contains("extract_info"),
        "模型登记必须解析 GGUF 元数据（资源评估依赖它）"
    );
}

#[test]
fn comment_stripper_works() {
    // 元测试：确保 C2/C3 的判定基础可靠
    let src = r#"
// 这里提到 vllm 只是注释，不应被判定
let a = "字符串里的 vllm 也不应命中";
/* 块注释 vllm */
let b = 1;
"#;
    let stripped = strip_comments_and_strings(src);
    assert!(
        !stripped.contains("vllm"),
        "剥离器失效，会把注释内容当代码：{stripped}"
    );
    assert!(stripped.contains("let b = 1;"));
}

/// 军规二强化（2026-12-12）：引擎元数据自述，框架零散弹修改。
///
/// 守护两类约束：
/// 1. `InferenceEngine` 必须是开放 `EngineId` 的类型别名，不得恢复成 enum；
/// 2. core / provider / orchestration / gateway 生产源码不得出现按引擎 ID 的
///    元数据 `match` / `if`（展示名 / 能力 / 格式 / 二进制名等只查 catalog）。
#[test]
fn c3_engine_metadata_is_self_described_no_scatter() {
    // (1) config.rs 不得重新声明 InferenceEngine 枚举
    let config_src = crate_sources("mangosteen-core")
        .into_iter()
        .find(|(p, _)| p.file_name().map(|f| f == "config.rs").unwrap_or(false))
        .map(|(_, s)| s)
        .expect("config.rs 必须存在");
    let code = strip_comments_and_strings(&config_src);
    assert!(
        !code.contains("pub enum InferenceEngine"),
        "InferenceEngine 必须是 EngineId 类型别名，禁止恢复成封闭枚举（军规二）"
    );
    assert!(
        code.contains("EngineId as InferenceEngine"),
        "config.rs 必须把 EngineId 导出为 InferenceEngine 类型别名"
    );

    // (2) 框架层不得出现按引擎变量的元数据 match/if 分支
    for crate_name in [
        "mangosteen-core",
        "mangosteen-provider",
        "mangosteen-orchestration",
        "mangosteen-gateway",
    ] {
        for (path, src) in crate_sources(crate_name) {
            let code = strip_comments_and_strings(&src);
            // 采样：元数据查询必须走 catalog/descriptor，不得 match 引擎标识
            for forbidden in [
                "match engine {",
                "match engine.engine {",
                "if engine == EngineId",
                "if engine == InferenceEngine",
                "match local.engine {",
                "match cfg.local.engine {",
            ] {
                assert!(
                    !code.contains(forbidden),
                    "{} 出现引擎元数据散弹分支 `{}`，元数据必须从 engine_catalog 查询（军规二）",
                    path.display(),
                    forbidden
                );
            }
        }
    }
}

/// 军规二强化（2026-12-12）：媒体生成平台化，网关框架不锁定任何后端。
///
/// handler / router 不得出现具体后端（ComfyUI）字面量；网关唯一收口 +
/// provider 抽象保证新增视频后端不改网关框架代码。
#[test]
fn c3_media_handlers_are_provider_agnostic() {
    let media_handler = crate_sources("mangosteen-gateway")
        .into_iter()
        .find(|(p, _)| p.file_name().map(|f| f == "media.rs").unwrap_or(false))
        .map(|(_, s)| s)
        .expect("handlers/media.rs 必须存在");
    let code = strip_comments_and_strings(&media_handler);
    for backend_literal in ["ComfyUI", "comfyui", "/prompt", "/history", "/view"] {
        assert!(
            !code.contains(backend_literal),
            "媒体 handler 出现后端专属字面量 `{backend_literal}`，违反平台化（军规二）"
        );
    }
    assert!(
        code.contains("provider_for") || code.contains("MediaProvider"),
        "媒体 handler 必须经 MediaProvider 抽象分发"
    );
}

/// 军规二强化（2026-12-12）：引擎标识唯一真相源 = descriptor。
///
/// 守护：每个 `impl EnginePlugin` 必须实现 `descriptor()`，且不得再手写
/// `fn engine()` / 不得在 `EngineRegistration` 里声明 `engine:` 字段。
/// 任一引擎出现重复声明，就会与 catalog / 插件派生值漂移，属散弹式隐患。
#[test]
fn c3_engine_id_has_single_source_of_truth() {
    let engine_sources = crate_sources("mangosteen-engine");

    // (1) EngineRegistration 不得再声明 engine 字段（只保留 descriptor + factory）。
    for (path, src) in &engine_sources {
        let code = strip_comments_and_strings(src);
        if code.contains("pub struct EngineRegistration") {
            assert!(
                !code.contains("pub engine:"),
                "{} 的 EngineRegistration 出现 `engine:` 字段，引擎标识必须从 descriptor 派生（军规二）",
                path.display()
            );
            assert!(
                code.contains("pub descriptor:"),
                "{} 的 EngineRegistration 必须持有 `&EngineDescriptor` 引用",
                path.display()
            );
        }
    }

    // (2) 每个 impl EnginePlugin 必须实现 descriptor()，且不得手写 engine()。
    // 逐 impl 块检查（不能全局计数：trait 定义里也有一条 descriptor() 声明）。
    let mut impl_count = 0usize;
    for (path, src) in &engine_sources {
        let code = strip_comments_and_strings(src);
        let mut rest = code.as_str();
        while let Some(pos) = rest.find("impl EnginePlugin for") {
            impl_count += 1;
            let block = &rest[pos..];
            let block_end = block.find("\n}").map(|i| i + 2).unwrap_or(block.len());
            let impl_block = &block[..block_end];
            assert!(
                impl_block.contains("fn descriptor(&self)"),
                "{} 的 EnginePlugin impl 缺少 descriptor()，引擎标识必须单一声明（军规二）",
                path.display()
            );
            assert!(
                !impl_block.contains("fn engine(&self)"),
                "{} 的 EnginePlugin impl 手写 `fn engine()`，必须从 descriptor 派生（军规二）",
                path.display()
            );
            rest = &block[block_end..];
        }
    }
    assert!(impl_count >= 4, "应至少有 4 个引擎插件实现");
}
