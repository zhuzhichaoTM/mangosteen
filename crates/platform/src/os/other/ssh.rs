//! 其他平台 SSH 适配兜底实现（沿用 POSIX 脚本形态）。

pub use crate::os::unix::ssh::{
    askpass_script, null_device_path, scp_binary_name, ssh_binary_name,
};
