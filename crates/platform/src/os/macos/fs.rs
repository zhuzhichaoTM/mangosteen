//! macOS 文件系统权限与磁盘空间实现（复用 Unix 共享实现）。

pub use crate::os::unix::fs::{
    available_space, ensure_private_dir, set_permissions_mode, set_private_dir,
    set_private_permissions, write_private_file,
};
