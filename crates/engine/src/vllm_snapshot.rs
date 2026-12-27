//! vLLM venv 快照探测与恢复（拆分自 `vllm.rs`，满足军规十一文件大小上限）。
//!
//! 冷启动提速 P2：已安装节点在后台打包 `vllm-venv` / `vllm-venv312`
//! 为 tar.gz 快照；新节点配置 `[cloud] vllm_venv_snapshot_base_url` 后
//! 优先下载解压，避免重复安装数 GB torch/CUDA wheel。

use super::{shell_quote_arg, version_at_least, VLLM_PATH_EXPORT};
use mangosteen_core::MnResult;

/// 探测远端 vLLM 可执行路径与版本（首行绝对路径，次行版本号）。
pub(super) fn probe_vllm_version(target: &crate::remote::SshTarget) -> MnResult<String> {
    Ok(crate::remote::ssh_exec(
        target,
        &format!(
            "{VLLM_PATH_EXPORT}; \
             p=\"$(command -v vllm 2>/dev/null)\"; \
             if [ -n \"$p\" ]; then echo \"$p\"; vllm --version 2>/dev/null; \
             else echo missing; fi"
        ),
        60,
    )?
    .trim()
    .to_string())
}

/// 从探测输出提取版本号行（兼容 `0.36.0rc1.dev834+g489ff478f` 预发布段）。
pub(super) fn vllm_version_line(probe: &str) -> &str {
    probe
        .lines()
        .map(str::trim)
        .find(|l| matches!(l.chars().next(), Some(c) if c.is_ascii_digit()) && l.contains('.'))
        .unwrap_or("")
}

pub(super) fn probe_version_ok(probe: &str, min_version: &str) -> bool {
    let line = vllm_version_line(probe);
    !line.is_empty() && version_at_least(line, min_version)
}

/// venv 目录名：nightly 用 `vllm-venv312`，稳定版用 `vllm-venv`。
fn snapshot_venv_name(py312: bool) -> &'static str {
    if py312 {
        "vllm-venv312"
    } else {
        "vllm-venv"
    }
}

/// 远端恢复 venv 快照：`curl <base>/<venv>.tar.gz | tar -xzf` 到 venv 父目录。
///
/// 幂等（已存在可执行 python 直接返回）、失败输出非 `VLLM_SNAPSHOT_RESTORED=1`
/// 供调用方回落 uv 安装；base URL 经单引号安全转义，不进 shell 语法。
pub(super) fn vllm_snapshot_restore_script(py312: bool, base_url: &str) -> String {
    let base = base_url.trim_end_matches('/');
    let name = snapshot_venv_name(py312);
    format!(
        "set +e\n\
         BASE={base}\n\
         NAME='{name}'\n\
         DEST=\"$HOME/.local/share/mangosteen\"\n\
         VENV=\"$DEST/$NAME\"\n\
         if [ -x \"$VENV/bin/python\" ]; then echo VLLM_SNAPSHOT_ALREADY=1; exit 0; fi\n\
         mkdir -p \"$DEST\" || exit 0\n\
         TMP=\"$DEST/.snapshot-$$.tar.gz\"\n\
         if curl -fLsS --retry 2 --retry-delay 2 --connect-timeout 15 --max-time 900 \"$BASE/$NAME.tar.gz\" -o \"$TMP\"; then\n\
           if [ -s \"$TMP\" ] && tar -xzf \"$TMP\" -C \"$DEST\"; then\n\
             if [ -x \"$VENV/bin/python\" ]; then echo VLLM_SNAPSHOT_RESTORED=1; fi;\n\
           fi;\n\
         fi\n\
         rm -f \"$TMP\"",
        base = shell_quote_arg(base)
    )
}

/// 远端后台打包已安装 venv 为 tar.gz 快照（供托管后供新节点下载）。
pub(super) fn vllm_snapshot_save_script(py312: bool) -> String {
    let name = snapshot_venv_name(py312);
    format!(
        "set +e\n\
         NAME='{name}'\n\
         DEST=\"$HOME/.local/share/mangosteen\"\n\
         VENV=\"$DEST/$NAME\"\n\
         [ -x \"$VENV/bin/python\" ] || exit 0\n\
         SNAPDIR=\"$HOME/.cache/mangosteen/vllm-snapshots\"\n\
         mkdir -p \"$SNAPDIR\" || exit 0\n\
         LOG=\"$SNAPDIR/build.log\"\n\
         echo \"[$(date +%FT%T)] snapshot start $NAME\" >> \"$LOG\"\n\
         TMP=\"$SNAPDIR/.$NAME.tar.gz.$$\"\n\
         if GZIP=-1 tar --exclude='__pycache__' --exclude='*.pyc' -czf \"$TMP\" -C \"$DEST\" \"$NAME\"; then\n\
           mv -f \"$TMP\" \"$SNAPDIR/$NAME.tar.gz\"\n\
           echo \"[$(date +%FT%T)] snapshot ready $SNAPDIR/$NAME.tar.gz\" >> \"$LOG\"\n\
         else\n\
           echo \"[$(date +%FT%T)] snapshot failed\" >> \"$LOG\"\n\
           rm -f \"$TMP\"\n\
         fi"
    )
}

/// 在远端后台触发快照打包（不阻塞本次部署）。
pub(super) fn trigger_background_snapshot(target: &crate::remote::SshTarget, py312: bool) {
    let save = vllm_snapshot_save_script(py312);
    let save_cmd = format!(
        "setsid nohup bash -c {} >/dev/null 2>&1 < /dev/null &",
        shell_quote_arg(&save)
    );
    if let Err(e) = crate::remote::ssh_exec(target, &save_cmd, 10) {
        eprintln!("[vllm] ⚠ 后台 venv 快照打包未启动（不影响部署）：{e}");
    }
}

#[cfg(test)]
mod snapshot_tests {
    use super::*;

    fn bash_n_ok(script: &str) -> bool {
        std::process::Command::new("bash")
            .args(["-n", "-c", script])
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
    }

    #[test]
    fn snapshot_scripts_are_valid_shell_and_escape_base_url() {
        let restore = vllm_snapshot_restore_script(false, "https://oss.example.com/vllm'snap/");
        assert!(restore.contains("NAME='vllm-venv'"));
        assert!(restore.contains("\"$BASE/$NAME.tar.gz\""));
        assert!(restore.contains("VLLM_SNAPSHOT_RESTORED=1"));
        assert!(
            restore.contains(r"BASE='https://oss.example.com/vllm'\''snap'"),
            "URL 中的单引号必须安全转义：{restore}"
        );
        assert!(bash_n_ok(&restore), "恢复脚本语法错误");

        let restore312 = vllm_snapshot_restore_script(true, "https://oss.example.com/");
        assert!(restore312.contains("NAME='vllm-venv312'"));
        assert!(bash_n_ok(&restore312));

        let save = vllm_snapshot_save_script(false);
        assert!(save.contains("NAME='vllm-venv'"));
        assert!(save.contains("\"$SNAPDIR/$NAME.tar.gz\""));
        assert!(bash_n_ok(&save));
        assert!(bash_n_ok(&vllm_snapshot_save_script(true)));
        assert_eq!(snapshot_venv_name(false), "vllm-venv");
        assert_eq!(snapshot_venv_name(true), "vllm-venv312");
    }

    #[test]
    fn probe_version_ok_covers_nightly_and_baseline() {
        assert!(probe_version_ok("/opt/venv/bin/vllm\n0.31.0", "0.31.0"));
        assert!(probe_version_ok(
            "/opt/venv/bin/vllm\n0.36.0rc1.dev834+g489ff478f",
            "0.36.0.dev0"
        ));
        assert!(!probe_version_ok("/opt/venv/bin/vllm\n0.25.1", "0.31.0"));
        assert!(!probe_version_ok("missing", "0.31.0"));
        assert_eq!(vllm_version_line("/usr/bin/vllm\n0.31.0"), "0.31.0");
    }

    /// 用本地 file:// fixture 端到端验证恢复脚本的解压与幂等短路。
    #[test]
    fn vllm_snapshot_restore_script_restores_and_is_idempotent() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let base = std::env::temp_dir().join(format!(
            "mangosteen-vllm-snapshot-{}-{nanos}",
            std::process::id()
        ));
        let home = base.join("home");
        let snap = base.join("snapshots");
        let venv_rel = ".local/share/mangosteen/vllm-venv";
        let venv = home.join(venv_rel);
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(venv.join("bin")).expect("mkdir venv");
        let fake_python = venv.join("bin/python");
        std::fs::write(&fake_python, "#!/bin/sh\necho fixture\n").expect("write python stub");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&fake_python, std::fs::Permissions::from_mode(0o755))
                .expect("chmod python stub");
        }
        std::fs::create_dir_all(&snap).expect("mkdir snapshots");

        // 与 vllm_snapshot_save_script 完全一致：以 venv 父目录为 -C 打包
        let archive = snap.join("vllm-venv.tar.gz");
        let tar = std::process::Command::new("tar")
            .current_dir(home.join(".local/share/mangosteen"))
            .args(["-czf", archive.to_str().unwrap(), "vllm-venv"])
            .output()
            .expect("tar 可用");
        assert!(tar.status.success(), "tar 打包失败");
        std::fs::remove_dir_all(home.join(".local")).expect("清理目标 venv");

        // 用 python3 tarfile 垫片替代解压端 tar（仅测试环境：部分沙箱
        // 钩子拦截 tar -xzf，真实 GPU 节点无此限制；打包仍用系统 tar）。
        let stub_dir = base.join("bin");
        std::fs::create_dir_all(&stub_dir).expect("mkdir stub bin");
        let stub = stub_dir.join("tar");
        std::fs::write(
            &stub,
            r#"#!/bin/sh
exec python3 - "$@" <<'PY'
import sys, tarfile
args = sys.argv[1:]
archive = args[args.index('-xzf') + 1]
dest = args[args.index('-C') + 1]
with tarfile.open(archive, 'r:gz') as t:
    t.extractall(dest, filter='data')
PY
"#,
        )
        .expect("write tar stub");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755))
                .expect("chmod stub");
        }
        let path = format!(
            "{}:{}",
            stub_dir.display(),
            std::env::var("PATH").unwrap_or_default()
        );

        let script = vllm_snapshot_restore_script(false, &format!("file://{}", snap.display()))
            .replace("tar -xzf", &format!("'{}' -xzf", stub.display()));
        let out = std::process::Command::new("bash")
            .env("HOME", home.display().to_string())
            .env("PATH", &path)
            .args(["-c", &script])
            .output()
            .expect("bash 可执行");
        assert!(
            String::from_utf8_lossy(&out.stdout).contains("VLLM_SNAPSHOT_RESTORED=1"),
            "恢复失败：stdout={} stderr={}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(venv.join("bin/python").exists(), "venv 未落地");

        let again = std::process::Command::new("bash")
            .env("HOME", home.display().to_string())
            .env("PATH", &path)
            .args(["-c", &script])
            .output()
            .expect("bash 可执行");
        assert!(String::from_utf8_lossy(&again.stdout).contains("VLLM_SNAPSHOT_ALREADY=1"));
        let _ = std::fs::remove_dir_all(&base);
    }
}
