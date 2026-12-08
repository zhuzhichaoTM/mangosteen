//! 兼容 re-export：SSH / 远端执行底座已下沉至 `mangosteen_platform::remote`
//! （2026-12-07 provider/engine 职责归位——SSH 执行底座（`SshTarget` /
//! `ssh_exec` / 密钥 / known_hosts / 远端文件与 GPU 检查 / 远端 HTTP 探测 /
//! 断点续传下载脚本）是与推理引擎无关的纯平台能力，provider 与 engine
//! 平级共用，依平台适配层提供）。
//!
//! engine 内部 `crate::remote::*` 路径保持稳定，无需改动；
//! 上层新代码请直接使用 `mangosteen_platform::remote::*`。

pub use mangosteen_platform::remote::*;
