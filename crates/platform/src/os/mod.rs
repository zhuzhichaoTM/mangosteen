//! OS 差异实现目录（按操作系统隔离）。
//!
//! 每个平台的能力差异实现放在 `macos/` / `linux/` / `windows/` / `other/`，
//! 通过 `#[cfg(target_os)]` 在本文件统一选择平台模块。
//!
//! ## 为什么用目录隔离
//!
//! 生产入口（如 `docconv` / `fs` / `hardware`）保持平台无关的公共签名，
//! 内部差异逻辑下沉到本目录——散落在主逻辑里的 `cfg` 分支收敛为
//! 「一处选择 + 四套实现」，新增平台只加一个目录。
//!
//! 本模块**只在 platform crate 内可见**（`pub(crate)`），上层通过
//! `mangosteen_platform::*` 的公共 API 访问，感知不到 OS 差异。

#[cfg(target_os = "linux")]
pub(crate) mod linux;
#[cfg(target_os = "macos")]
pub(crate) mod macos;
#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
pub(crate) mod other;
#[cfg(target_os = "windows")]
pub(crate) mod windows;

// macOS / Linux 无差异的 Unix 能力共享实现（仅 Unix target 编译）。
#[cfg(unix)]
pub(crate) mod unix;

// 当前平台的 docconv 实现别名：公共入口统一转发到这里。
#[cfg(target_os = "linux")]
pub(crate) use linux::docconv as docconv_impl;
#[cfg(target_os = "macos")]
pub(crate) use macos::docconv as docconv_impl;
#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
pub(crate) use other::docconv as docconv_impl;
#[cfg(target_os = "windows")]
pub(crate) use windows::docconv as docconv_impl;

// 当前平台的实时资源采样实现别名：公共入口统一转发到这里。
#[cfg(target_os = "linux")]
pub(crate) use linux::resmon as resmon_impl;
#[cfg(target_os = "macos")]
pub(crate) use macos::resmon as resmon_impl;
#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
pub(crate) use other::resmon as resmon_impl;
#[cfg(target_os = "windows")]
pub(crate) use windows::resmon as resmon_impl;

// 当前平台的文件系统权限/磁盘空间实现别名。
#[cfg(target_os = "linux")]
pub(crate) use linux::fs as fs_impl;
#[cfg(target_os = "macos")]
pub(crate) use macos::fs as fs_impl;
#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
pub(crate) use other::fs as fs_impl;
#[cfg(target_os = "windows")]
pub(crate) use windows::fs as fs_impl;

// 当前平台的硬件画像采集实现别名。
#[cfg(target_os = "linux")]
pub(crate) use linux::hardware as hardware_impl;
#[cfg(target_os = "macos")]
pub(crate) use macos::hardware as hardware_impl;
#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
pub(crate) use other::hardware as hardware_impl;
#[cfg(target_os = "windows")]
pub(crate) use windows::hardware as hardware_impl;

// 当前平台的进程管理实现别名。
#[cfg(target_os = "linux")]
pub(crate) use linux::process as process_impl;
#[cfg(target_os = "macos")]
pub(crate) use macos::process as process_impl;
#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
pub(crate) use other::process as process_impl;
#[cfg(target_os = "windows")]
pub(crate) use windows::process as process_impl;

// 当前平台的标识常量（OS 名 / 架构 / 引擎可执行文件后缀）实现别名。
#[cfg(target_os = "linux")]
pub(crate) use linux as platform_impl;
#[cfg(target_os = "macos")]
pub(crate) use macos as platform_impl;
#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
pub(crate) use other as platform_impl;
#[cfg(target_os = "windows")]
pub(crate) use windows as platform_impl;

// 当前平台的路径约定实现别名。
#[cfg(target_os = "linux")]
pub(crate) use linux::paths as paths_impl;
#[cfg(target_os = "macos")]
pub(crate) use macos::paths as paths_impl;
#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
pub(crate) use other::paths as paths_impl;
#[cfg(target_os = "windows")]
pub(crate) use windows::paths as paths_impl;

// 当前平台的 SSH 适配实现别名。
#[cfg(target_os = "linux")]
pub(crate) use linux::ssh as ssh_impl;
#[cfg(target_os = "macos")]
pub(crate) use macos::ssh as ssh_impl;
#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
pub(crate) use other::ssh as ssh_impl;
#[cfg(target_os = "windows")]
pub(crate) use windows::ssh as ssh_impl;
