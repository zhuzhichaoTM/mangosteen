//! 部署超时看门狗：`provisioning` 累计超时未就绪 → 标记 failed + 回收节点。
//!
//! 归属：**API 网关层**（与 `runprobe` 同级的后台维护线程）。
//!
//! ## 为什么单独成线程而不是塞进 runprobe
//!
//! 两者职责不同：
//!
//! | | runprobe | deploywatch |
//! |---|---|---|
//! | 对象 | `ready`/`failed` 的运行态 | `provisioning` 的超时 |
//! | 动作 | 只读探测 + 更新 run_status | **写台账 + 停实例 + 关隧道** |
//! | 频率 | 5s | 30s（超时粒度是分钟级，没必要更密） |
//!
//! 合并会让 runprobe 的「只读探测」语义被破坏，也让失败回滚的重活
//! （SSH / 厂商 API）拖慢本来毫秒级的健康检查循环。
//!
//! ## 幂等性
//!
//! 看门狗每轮都重扫台账；`reap_timed_out_provisioning` 内部对每条记录
//! 先读状态再决定，已被部署线程自己标 `failed` 的记录不会重复处理。
//! 即使看门狗与部署线程并发踩到同一条记录，`rollback_failed_cloud`
//! 的「停进程 / 关隧道 / 关机 / 标 failed」都是幂等或容忍失败的。

use std::sync::Arc;
use std::time::Duration;

use crate::gateway::Gateway;

/// 看门狗扫描间隔。
///
/// 超时阈值是 600s（10 分钟），30s 的扫描粒度足够——最坏情况是
/// 部署在 10:00 卡住、10:30 才被回收，多等半分钟对用户无感，
/// 但能把空转的台账扫描开销降到 1/6。
const SCAN_INTERVAL: Duration = Duration::from_secs(30);

/// 启动部署超时看门狗线程。
///
/// 返回 `JoinHandle` 仅为测试可控；生产路径丢弃即可（与
/// `spawn_runtime_probe` 一致，随进程退出）。
pub fn spawn_deploy_watchdog(gateway: Arc<Gateway>) -> std::thread::JoinHandle<()> {
    std::thread::Builder::new()
        .name("mn-deploy-watchdog".to_string())
        .spawn(move || {
            loop {
                // 网关可能在关闭流程中被 drop；Arc 仍持有说明可以安全读台账。
                let gw = gateway.as_ref();
                match gw.reap_timed_out_provisioning() {
                    reaped if !reaped.is_empty() => {
                        eprintln!(
                            "[deploy-watchdog] 本轮回收 {} 个超时部署：{:?}",
                            reaped.len(),
                            reaped
                        );
                    }
                    _ => {}
                }
                std::thread::sleep(SCAN_INTERVAL);
            }
        })
        .unwrap_or_else(|e| {
            // 线程起不来（极端资源耗尽）不能让网关启动失败：
            // 退化为「没有看门狗」，部署超时只能靠用户手动 stop。
            eprintln!("[deploy-watchdog] 启动失败，超时回收不可用：{e}");
            std::thread::spawn(|| {})
        })
}
