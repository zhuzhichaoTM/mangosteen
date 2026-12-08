//! 其他平台文件系统能力兜底实现。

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
    Err(MnError::Io {
        context: format!("查询磁盘空间 {}", path.display()),
        reason: "当前平台不支持查询可用空间".to_string(),
    })
}
