//! macOS SSH 适配实现（复用 Unix 共享实现）。

pub use crate::os::unix::ssh::{
    askpass_script, null_device_path, scp_binary_name, ssh_binary_name,
};
