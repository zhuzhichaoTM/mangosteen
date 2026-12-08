//! 文件系统工具：原子写、权限、路径校验。
//!
//! 归属：**平台适配层**（同时服务基础能力层·文件访问控制模块）。
//!
//! ## 关键能力
//!
//! * **原子写**：先写临时文件再 `rename`，避免断电/崩溃导致配置或台账半截损坏。
//! * **权限收敛**：存放密钥的配置文件按 `0600` 权限创建（Windows 用 ACL 继承）。
//! * **路径规范化**：在真实路径上解析符号链接后再做白名单判断，防止绕过。

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::error::{MnError, MnResult};

/// 原子写文件。
///
/// 步骤：同目录写隐藏临时文件 → `fsync` → `rename` 覆盖 → 回读校验。
/// 同目录保证 `rename` 是同一文件系统内的原子操作。
///
/// ## 临时文件名必须每次唯一
///
/// 早期实现用固定的 `.<name>.tmp`，同一目录下的并发写入（网关启动补全
/// 内置模板 + 用户保存配置可能同时发生）会落到**同一个**临时文件上：
/// 一个写入者 `create` 会截断另一个已写的内容，两者各按自己的偏移继续写，
/// 最终 rename 出去的就是两份内容的混合体——实测在 `config.toml` 末尾
/// 留下过半截 UTF-8 字符（`...分配"""` 后面跟一个孤立的 `\x86\xe9\x85\x8d"""`），
/// 整个配置因此无法解析，升级/重启后表现为「设置莫名丢失」。
///
/// 现在临时名带 pid + 进程内自增序号 + 纳秒时间戳，任何并发写入都互不干扰。
pub fn atomic_write(path: &Path, contents: &[u8]) -> MnResult<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)
        .map_err(|e| MnError::io(format!("创建目录 {}", parent.display()), &e))?;

    let file_name = path
        .file_name()
        .ok_or_else(|| MnError::bad_request(format!("非法路径：{}", path.display())))?;

    // 唯一临时名：同目录并发写不会互相踩，残留的 .tmp 也不会被误用。
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp = parent.join(format!(
        ".{}.{}.{}.{}.tmp",
        file_name.to_string_lossy(),
        std::process::id(),
        seq,
        nanos
    ));

    {
        let mut f = fs::File::create(&tmp)
            .map_err(|e| MnError::io(format!("创建临时文件 {}", tmp.display()), &e))?;
        f.write_all(contents)
            .map_err(|e| MnError::io(format!("写入临时文件 {}", tmp.display()), &e))?;
        // 落盘后再 rename，否则崩溃可能留下空文件
        f.sync_all()
            .map_err(|e| MnError::io(format!("fsync {}", tmp.display()), &e))?;
    }

    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        MnError::io(
            format!("原子替换 {} → {}", tmp.display(), path.display()),
            &e,
        )
    })?;

    // 回读校验：磁盘内容必须与预期完全一致。
    //
    // 只做「写入 + rename」不足以证明落盘正确——并发写入、磁盘满、
    // 文件系统异常都可能让内容悄悄变形（例如截断在多字节字符中间）。
    // 配置文件与台账一旦损坏，症状会延后到下次启动才暴露，排查成本极高。
    // 这里多读一次（KB 级开销）换取确定性。
    let actual =
        fs::read(path).map_err(|e| MnError::io(format!("回读 {} 校验", path.display()), &e))?;
    if actual != contents {
        return Err(MnError::io(
            format!("写入校验失败 {}", path.display()),
            &std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!(
                    "期望 {} 字节，实际 {} 字节（写入被截断或并发覆盖）",
                    contents.len(),
                    actual.len()
                ),
            ),
        ));
    }
    Ok(())
}

/// 原子写文本。
pub fn atomic_write_str(path: &Path, contents: &str) -> MnResult<()> {
    atomic_write(path, contents.as_bytes())
}

/// 读取文本文件，路径不存在时返回 `None`（区别于其它 IO 错误）。
pub fn read_to_string_opt(path: &Path) -> MnResult<Option<String>> {
    match fs::read_to_string(path) {
        Ok(s) => Ok(Some(s)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(MnError::io(format!("读取 {}", path.display()), &e)),
    }
}

/// 以「仅属主可读写」权限写文件。用于持久化密钥类内容。
pub fn atomic_write_private(path: &Path, contents: &[u8]) -> MnResult<()> {
    atomic_write(path, contents)?;
    set_private_permissions(path)
}

/// 把文件权限收紧为 `0600`。
///
/// Windows 无 POSIX 权限位，改为依赖 `%APPDATA%` 目录本身的 ACL 继承，
/// 此处为无操作（但保留接口，便于未来加 ACL 调用）。
/// P1-3 关键安全事件双写（2026-11-19）：deploy/stop/加密/密钥轮换等
/// 高危事件除正常日志外，追加一行到 `{config_dir}/audit-critical.log`
///（600）——本地主审计日志被 truncate 时，这份独立第二记录可用于事后
/// 取证。追加写（append），不轮转（关键事件频率极低）。
pub fn audit_critical(event: &str) {
    use std::io::Write as _;
    let dir = crate::paths::config_dir(&crate::paths::real_env);
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("audit-critical.log");
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        let _ = writeln!(f, "{ts} {event}");
        let _ = set_private_permissions(&path);
    }
}

/// 收紧目录权限为 0700（Unix；非 Unix 平台忽略）。
///
/// P1 日志目录（audit）等含敏感内容的目录用——gateway 层禁止直接
/// `cfg(unix)`（平台差异必须走本 crate）。
pub fn set_private_dir(path: &Path) -> MnResult<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))
            .map_err(|e| MnError::io(format!("设置目录权限 {}", path.display()), &e))?;
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
    Ok(())
}

/// 按给定 mode 设置文件权限位（unix：chmod；windows：当前为空操作）。
///
/// 2026-12-07 provider/engine 职责归位：为收敛生产代码里的
/// `std::os::unix::fs::PermissionsExt` 直接引用（军规四）而设——
/// 证书（0o644）、known_hosts（0o600）等场景由调用方传 mode。
pub fn set_permissions_mode(path: &Path, mode: u32) -> MnResult<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).map_err(|e| {
            MnError::Io {
                context: format!("设置 {} 权限 {mode:#o}", path.display()),
                reason: e.to_string(),
            }
        })
    }
    #[cfg(not(unix))]
    {
        let _ = (path, mode);
        Ok(())
    }
}

pub fn set_private_permissions(path: &Path) -> MnResult<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // 配置/askpass 文件可能含 API Key 或 SSH 密码，
        // 脚本必须可执行且仅属主可访问，否则 ssh 会报
        // `ssh_askpass: exec(...) Permission denied`。
        let mode = if path
            .file_name()
            .and_then(|n| n.to_str())
            .map(|n| n.contains("askpass"))
            .unwrap_or(false)
        {
            0o700
        } else {
            0o600
        };
        fs::set_permissions(path, fs::Permissions::from_mode(mode))
            .map_err(|e| MnError::io(format!("设置权限 {}", path.display()), &e))?;
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
    Ok(())
}

/// 解析真实路径（跟随符号链接）。
///
/// 用于访问控制判断：若不做这一步，攻击者可在允许目录里放一个指向
/// `/etc/passwd` 的符号链接绕过白名单。
pub fn canonicalize_for_access(path: &Path) -> PathBuf {
    // 目标不存在时（如准备写入新文件）退化为规范化父目录 + 文件名
    if let Ok(c) = fs::canonicalize(path) {
        return c;
    }
    if let (Some(parent), Some(name)) = (path.parent(), path.file_name()) {
        if let Ok(cp) = fs::canonicalize(parent) {
            return cp.join(name);
        }
    }
    lexical_normalize(path)
}

/// 检查 `path` 的真实路径是否位于 `allowed_roots` 之下（任一即可）。
pub fn is_within_any(path: &Path, allowed_roots: &[&Path]) -> bool {
    let real = canonicalize_for_access(path);
    allowed_roots.iter().any(|root| {
        let r = canonicalize_for_access(root);
        real.starts_with(&r)
    })
}

/// 确保目录存在。
pub fn ensure_dir(path: &Path) -> MnResult<()> {
    fs::create_dir_all(path).map_err(|e| MnError::io(format!("创建目录 {}", path.display()), &e))
}

/// 确保私密目录存在并收紧权限（Unix 0700）。
///
/// 用于存放厂商密钥的 `secrets/` 目录：目录本身不能让同机其它用户
/// 列目录，否则即使文件 0600 也能被探测到文件名。
pub fn ensure_private_dir(path: &Path) -> MnResult<()> {
    ensure_dir(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o700));
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

/// 写入私密文件（厂商密钥等）：内容落盘并收紧权限（Unix 0600）。
///
/// 为什么在 platform：文件权限是平台差异，按基线必须收敛到本层，
/// 上层（gateway/orchestration）不允许出现 `cfg(unix)`。
pub fn write_private_file(path: &Path, content: &str) -> MnResult<()> {
    fs::write(path, content).map_err(|e| MnError::io(format!("写入 {}", path.display()), &e))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))
            .map_err(|e| MnError::io(format!("收紧 {} 权限", path.display()), &e))?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

/// 查询目录所在分区可用空间（字节）。
///
/// 下载前预检要用：模型动辄几 GiB，等写到一半发现磁盘满，比提前拒绝糟得多
/// （`.part` 会占着空间，用户还得手工清）。
///
/// 目录不存在时退回其最近的已存在父目录——首次使用时模型库目录还没建，
/// 此时父分区的剩余空间才是真实可用的。
pub fn available_space(path: &Path) -> MnResult<u64> {
    #[cfg(unix)]
    {
        use std::ffi::CString;

        let mut probe = if path.exists() {
            Some(path.to_path_buf())
        } else {
            path.ancestors().nth(1).map(|p| p.to_path_buf())
        };
        // 往上找到第一个真实存在的目录
        while let Some(p) = probe.clone() {
            if p.exists() {
                break;
            }
            probe = p.parent().map(|x| x.to_path_buf());
        }
        let Some(p) = probe else {
            return Err(MnError::io(
                format!("查询磁盘空间 {}", path.display()),
                &std::io::Error::from(std::io::ErrorKind::NotFound),
            ));
        };

        let c = CString::new(p.to_string_lossy().as_bytes()).map_err(|_| {
            MnError::io(
                format!("查询磁盘空间 {}", p.display()),
                &std::io::Error::from(std::io::ErrorKind::InvalidInput),
            )
        })?;
        // SAFETY: statvfs 只写本函数提供的栈上缓冲区；指针在调用期间有效。
        unsafe {
            let mut st: libc::statvfs = std::mem::zeroed();
            if libc::statvfs(c.as_ptr(), &mut st) == 0 {
                return Ok(st.f_bavail as u64 * st.f_frsize);
            }
        }
        Err(MnError::Io {
            context: format!("查询磁盘空间 {}", p.display()),
            reason: "statvfs 调用失败".to_string(),
        })
    }
    #[cfg(not(unix))]
    {
        // Windows 无 statvfs；用 GetDiskFreeSpaceExW
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::ffi::OsStrExt;
            let mut buf: Vec<u16> = path.as_os_str().encode_wide().collect();
            buf.push(0);
            let mut free: u64 = 0;
            // SAFETY: 传入以 NUL 结尾的宽字符串与三个可写 u64
            let ok = unsafe {
                windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(
                    buf.as_ptr(),
                    &mut free as *mut u64 as *mut _,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                )
            };
            if ok != 0 {
                return Ok(free);
            }
            return Err(MnError::Io {
                context: format!("查询磁盘空间 {}", path.display()),
                reason: "GetDiskFreeSpaceExW 失败".to_string(),
            });
        }
        #[allow(unreachable_code)]
        Err(MnError::Io {
            context: format!("查询磁盘空间 {}", path.display()),
            reason: "当前平台不支持查询可用空间".to_string(),
        })
    }
}

/// 人类可读字节数。
pub fn human_bytes(bytes: u64) -> String {
    const UNITS: [&str; 6] = ["B", "KiB", "MiB", "GiB", "TiB", "PiB"];
    if bytes == 0 {
        return "0 B".to_string();
    }
    let mut val = bytes as f64;
    let mut idx = 0;
    while val >= 1024.0 && idx < UNITS.len() - 1 {
        val /= 1024.0;
        idx += 1;
    }
    if idx == 0 {
        format!("{bytes} B")
    } else {
        format!("{:.2} {}", val, UNITS[idx])
    }
}

/// 纯词法归一化：消解 `.` 与 `..`，不触碰文件系统。
///
/// 2026-12-07 core/base 语义归位：自 `core::config` 迁入——
/// 路径归约是与业务无关的基础能力，且 `canonicalize_for_access`
/// 的兜底路径依赖它，必须与 fs 同处一层。
pub fn lexical_normalize(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                // 无法再上溯时保留 `..`（相对路径场景）
                if !out.pop() {
                    out.push("..");
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    if out.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmpdir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("mn-fs-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn atomic_write_creates_and_overwrites() {
        let d = tmpdir("atomic");
        let p = d.join("a.txt");
        atomic_write_str(&p, "one").unwrap();
        assert_eq!(fs::read_to_string(&p).unwrap(), "one");
        atomic_write_str(&p, "two").unwrap();
        assert_eq!(fs::read_to_string(&p).unwrap(), "two");
        // 不应残留临时文件
        let leftovers: Vec<_> = fs::read_dir(&d)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "残留临时文件：{leftovers:?}");
        fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn atomic_write_creates_missing_parents() {
        let d = tmpdir("atomic-nested");
        let p = d.join("x").join("y").join("z.toml");
        atomic_write_str(&p, "v").unwrap();
        assert!(p.is_file());
        fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn private_file_and_dir_get_restricted_permissions() {
        let d = tmpdir("private");
        let dir = d.join("secrets");
        ensure_private_dir(&dir).unwrap();
        assert!(dir.is_dir());
        let file = dir.join("compshare_private_key");
        write_private_file(&file, "secret-content\n").unwrap();
        // 内容原样落盘（不追加/不改写），由读取方 resolve 负责去空白
        assert_eq!(fs::read_to_string(&file).unwrap(), "secret-content\n");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&dir), 0o700, "secrets 目录必须是 0700");
            assert_eq!(mode(&file), 0o600, "密钥文件必须是 0600");
            // 幂等：重复写入仍保持收紧后的权限
            write_private_file(&file, "rotated").unwrap();
            assert_eq!(mode(&file), 0o600);
        }
        fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn read_optional_distinguishes_missing() {
        let d = tmpdir("readopt");
        let p = d.join("nope.txt");
        assert_eq!(read_to_string_opt(&p).unwrap(), None);
        fs::write(&p, "hi").unwrap();
        assert_eq!(read_to_string_opt(&p).unwrap().as_deref(), Some("hi"));
        fs::remove_dir_all(&d).ok();
    }

    #[cfg(unix)]
    #[test]
    fn private_write_sets_0600() {
        use std::os::unix::fs::PermissionsExt;
        let d = tmpdir("perm");
        let p = d.join("secret.toml");
        atomic_write_private(&p, b"token=abc").unwrap();
        let mode = fs::metadata(&p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "密钥文件权限必须是 0600，实际 {mode:o}");
        fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn within_any_allows_subpaths() {
        let d = tmpdir("within");
        let sub = d.join("models");
        fs::create_dir_all(&sub).unwrap();
        let f = sub.join("m.gguf");
        fs::write(&f, "x").unwrap();

        assert!(is_within_any(&f, &[d.as_path()]));
        assert!(is_within_any(&f, &[sub.as_path()]));
        assert!(!is_within_any(&f, &[Path::new("/etc")]));
        fs::remove_dir_all(&d).ok();
    }

    #[cfg(unix)]
    #[test]
    fn within_any_blocks_symlink_escape() {
        let d = tmpdir("symlink");
        let allowed = d.join("allowed");
        fs::create_dir_all(&allowed).unwrap();
        let outside = d.join("outside.txt");
        fs::write(&outside, "secret").unwrap();
        let link = allowed.join("link.gguf");
        std::os::unix::fs::symlink(&outside, &link).unwrap();

        // 词法看 link 在 allowed 内，但真实路径在外 → 必须拒绝
        assert!(
            !is_within_any(&link, &[allowed.as_path()]),
            "符号链接逃逸未被拦截"
        );
        fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn canonicalize_nonexistent_uses_parent() {
        let d = tmpdir("canon");
        let p = d.join("will-be-created.txt");
        let c = canonicalize_for_access(&p);
        assert!(c.starts_with(fs::canonicalize(&d).unwrap()));
        assert!(c.ends_with("will-be-created.txt"));
        fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn ensure_dir_is_idempotent() {
        let d = tmpdir("ensure");
        let p = d.join("a/b/c");
        ensure_dir(&p).unwrap();
        ensure_dir(&p).unwrap();
        assert!(p.is_dir());
        fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn human_bytes_formatting() {
        assert_eq!(human_bytes(0), "0 B");
        assert_eq!(human_bytes(512), "512 B");
        assert_eq!(human_bytes(1024), "1.00 KiB");
        assert_eq!(human_bytes(1536), "1.50 KiB");
        assert_eq!(human_bytes(1 << 30), "1.00 GiB");
        assert_eq!(human_bytes(24 << 30), "24.00 GiB");
        assert_eq!(human_bytes(1 << 40), "1.00 TiB");
    }

    #[test]
    fn atomic_write_rejects_empty_relative_name() {
        // 根路径没有文件名 → 明确报参数错误而非 panic
        let e = atomic_write(Path::new("/"), b"x").unwrap_err();
        assert!(matches!(e, MnError::BadRequest { .. }));
    }

    #[test]
    fn lexical_normalize_handles_dot_segments() {
        use std::path::Path;
        assert_eq!(
            lexical_normalize(Path::new("/a/b/../c/./d")),
            PathBuf::from("/a/c/d")
        );
        assert_eq!(lexical_normalize(Path::new("")), PathBuf::from("."));
        assert_eq!(lexical_normalize(Path::new("/a/b/..")), PathBuf::from("/a"));
    }
}
