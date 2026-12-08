//! Windows 文件系统权限与磁盘空间实现。
//!
//! Windows 无 POSIX 权限位：私密文件依赖 `%APPDATA%` 目录的 ACL 继承，
//! 权限收紧函数保留接口但为空操作；磁盘空间用 `GetDiskFreeSpaceExW`。

use std::os::windows::ffi::OsStrExt;
use std::path::Path;

use crate::error::{MnError, MnResult};

pub fn set_private_dir(_path: &Path) -> MnResult<()> {
    Ok(())
}

pub fn set_permissions_mode(_path: &Path, _mode: u32) -> MnResult<()> {
    Ok(())
}

pub fn set_private_permissions(_path: &Path) -> MnResult<()> {
    Ok(())
}

pub fn ensure_private_dir(path: &Path) -> MnResult<()> {
    std::fs::create_dir_all(path)
        .map_err(|e| MnError::io(format!("创建目录 {}", path.display()), &e))
}

pub fn write_private_file(path: &Path, content: &str) -> MnResult<()> {
    std::fs::write(path, content).map_err(|e| MnError::io(format!("写入 {}", path.display()), &e))
}

pub fn available_space(path: &Path) -> MnResult<u64> {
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
    Err(MnError::Io {
        context: format!("查询磁盘空间 {}", path.display()),
        reason: "GetDiskFreeSpaceExW 失败".to_string(),
    })
}
