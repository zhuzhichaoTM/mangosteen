//! 云端实例内的**推理服务就绪**：等 HTTP 起来、把模型加载进远端引擎。
//!
//! ## 为什么需要这一层
//!
//! 建实例 + 建 SSH 隧道只解决了「网络能通」，不等于「能推理」：
//! 镜像里的推理服务需要几秒到几十秒才监听端口，模型也要先落到远端
//! 引擎自己的存储里。少了这一步，台账会标 `Ready` 而 `/v1/chat/completions`
//! 直接 502——用户看到的是「部署成功但对话报错」，最难排查的一类症状。
//!
//! ## 为什么走隧道而不是 SSH
//!
//! 隧道由上层（provider 的 TunnelManager）管理，而 SSH 命令执行
//! 需要处理密码/密钥分发、`BatchMode`、`StrictHostKeyChecking` 等一堆
//! 与业务无关的细节。Ollama 镜像本身就带 HTTP 管理接口（`/api/pull`
//! 等），从隧道过去就能把模型装好——**不引入 SSH 依赖**。
//!
//! ## 为什么用 curl 而不是 HTTP 客户端库
//!
//! 工作区的依赖极简约束：HTTP 一律走系统 `curl`。这里沿用同一约定，
//! 顺带复用用户的代理配置（`--noproxy` 显式关闭，因为目标是 127.0.0.1）。

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::privacy::redact_error;
use crate::{MnError, MnResult};

/// 远端 Ollama 的默认监听端口。
///
#[path = "remote_http.rs"]
mod remote_http;
pub use remote_http::*;
#[path = "remote_ssh.rs"]
mod remote_ssh;
pub use remote_ssh::*;
#[path = "remote_download.rs"]
mod remote_download;
pub use remote_download::*;

#[cfg(test)]
#[path = "remote_c_tests.rs"]
mod download_retry_tests;
#[cfg(test)]
#[path = "remote_a_tests.rs"]
mod ssh_e2e_tests;
#[cfg(test)]
#[path = "remote_b_tests.rs"]
mod ssh_failure_tests;
// `remote_d_tests.rs` / `remote_http_tests.rs` 已由 `remote_download`、
// `remote_http` 子模块各自加载（`use super::*` 需指向被测子模块），
// 此处不得重复声明——否则 clippy::duplicate_mod 报错。
