//! Unix（macOS / Linux）文件系统权限与磁盘空间实现。
//!
//! 由 `os/macos/fs.rs` 与 `os/linux/fs.rs` 共同复用；`#[cfg(unix)]`
//! 保证非 Unix target 不编译本文件。

use std::ffi::CString;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use crate::error::{MnError, MnResult};

/// 收紧目录权限为 0700。
pub fn set_private_dir(path: &Path) -> MnResult<()> {
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))
        .map_err(|e| MnError::io(format!("设置目录权限 {}", path.display()), &e))
}

/// 按给定 mode 设置权限位（chmod）。
///
/// 证书（0o644）、known_hosts（0o600）等场景由调用方传 mode。
pub fn set_permissions_mode(path: &Path, mode: u32) -> MnResult<()> {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).map_err(|e| MnError::Io {
        context: format!("设置 {} 权限 {mode:#o}", path.display()),
        reason: e.to_string(),
    })
}

/// 把文件权限收紧为 0600；askpass 脚本需可执行，用 0700。
pub fn set_private_permissions(path: &Path) -> MnResult<()> {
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
        .map_err(|e| MnError::io(format!("设置权限 {}", path.display()), &e))
}

/// 确保私密目录存在并收紧权限 0700。
pub fn ensure_private_dir(path: &Path) -> MnResult<()> {
    fs::create_dir_all(path)
        .map_err(|e| MnError::io(format!("创建目录 {}", path.display()), &e))?;
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o700));
    Ok(())
}

/// 写入私密文件并收紧权限 0600。
pub fn write_private_file(path: &Path, content: &str) -> MnResult<()> {
    fs::write(path, content).map_err(|e| MnError::io(format!("写入 {}", path.display()), &e))?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))
        .map_err(|e| MnError::io(format!("收紧 {} 权限", path.display()), &e))
}

/// 查询目录所在分区可用空间（statvfs）。
///
/// 目录不存在时退回其最近的已存在父目录——首次使用时模型库目录还没建，
/// 此时父分区的剩余空间才是真实可用的。
pub fn available_space(path: &Path) -> MnResult<u64> {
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
