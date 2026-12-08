//! Windows SSH 适配实现（.cmd askpass / NUL 设备 / .exe 后缀）。

use std::path::PathBuf;

pub const fn ssh_binary_name() -> &'static str {
    "ssh.exe"
}

pub const fn scp_binary_name() -> &'static str {
    "scp.exe"
}

pub const fn null_device_path() -> &'static str {
    "NUL"
}

/// 生成 askpass 脚本：Windows 没有 `/bin/sh`，必须用 `.cmd` 批处理。
pub fn askpass_script(tag: &str, pw: &str) -> (PathBuf, String) {
    let path = std::env::temp_dir().join(format!("mn-askpass-{tag}.cmd"));
    // Windows：密码作为 echo 参数嵌入批处理。
    (
        path,
        format!("@echo off\r\necho {}\r\n", pw.replace('"', "\"\"")),
    )
}
