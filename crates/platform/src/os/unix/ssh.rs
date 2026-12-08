//! Unix 共享 SSH 适配实现（macOS / Linux）。

use std::path::PathBuf;

pub const fn ssh_binary_name() -> &'static str {
    "ssh"
}

pub const fn scp_binary_name() -> &'static str {
    "scp"
}

pub const fn null_device_path() -> &'static str {
    "/dev/null"
}

/// 生成 askpass 脚本：`#!/bin/sh` + 单引号转义的密码。
pub fn askpass_script(tag: &str, pw: &str) -> (PathBuf, String) {
    let path = std::env::temp_dir().join(format!("mn-askpass-{tag}.sh"));
    let quoted = crate::ssh::shell_single_quote(pw);
    (path, format!("#!/bin/sh\nprintf '%s\\n' {quoted}\n"))
}
