//! 部署性能统计：记录每个阶段的开始/结束时间与耗时。
//!
//! 归属：第三层 · 编排调度核心。
//!
//! ## 目的
//!
//! 部署链路横跨云厂商 API、SSH 远程操作、模型下载、进程启动等多个耗时环节，
//! 用户反馈「卡在某一步不知道在干什么」时，需要精确的耗时数据来定位瓶颈。
//!
//! ## 设计
//!
//! - 所有日志输出到 stderr（`[perf]` 前缀），与服务日志一起落盘；
//! - `StageTimer` 记录单阶段耗时，Drop 时自动输出；
//! - `DeployPerfTrace` 记录整个部署的全程分段时间线，结束时输出汇总表。
//!
//! ## 日志格式
//!
//! ```text
//! [perf] ▶ 开始 节点创建 (dep-xxx-qwen25-05b)
//! [perf] ✓ 完成 节点创建 耗时 42.3s (dep-xxx-qwen25-05b)
//! [perf] ✗ 失败 模型下载 耗时 5.1s: <错误> (dep-xxx-qwen25-05b)
//! [perf] ═══ 部署耗时汇总 ═══
//! [perf]   模型评估        0.1s
//! [perf]   节点创建       42.3s  ████
//! [perf]   节点配置       18.7s  ██
//! [perf]   模型下载       65.2s  ██████
//! [perf]   启动模型       12.4s  █
//! [perf]   总计           138.7s
//! ```

use std::sync::OnceLock;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

/// 进程级统一起点：CLI deploy 与网关编排库处于同一进程，但历史上存在
/// 两个独立的 `DeployPerfTrace` 实例，导致阶段汇总与墙钟时间出现大段盲区。
/// 所有 perf 日志统一打「相对进程起点的秒数」，跨实例即可直接对齐。
static PROCESS_START: OnceLock<Instant> = OnceLock::new();

fn process_start() -> Instant {
    *PROCESS_START.get_or_init(Instant::now)
}

fn elapsed_tag() -> String {
    format!("+{:.1}s", process_start().elapsed().as_secs_f64())
}

fn epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// 在 perf 时间线上打一个绝对时间戳标记（用于 CLI 入口、阶段切换、收尾等
/// 不在 `DeployPerfTrace` 阶段内的动作），便于精确对齐墙钟与阶段汇总。
pub fn wall_marker(msg: &str) {
    eprintln!(
        "[perf] {} [mark] {} (epoch={})",
        elapsed_tag(),
        msg,
        epoch_secs()
    );
}

/// 单个阶段的计时器：创建时开始计时，Drop 时输出耗时日志。
pub struct StageTimer {
    label: &'static str,
    deploy_id: String,
    start: Instant,
    /// 是否已成功结束（显式调用 finish 后不再在 Drop 时输出）。
    finished: bool,
}

impl StageTimer {
    /// 开始计时一个阶段。
    pub fn start(label: &'static str, deploy_id: &str) -> Self {
        eprintln!("[perf] {} ▶ 开始 {label} ({deploy_id})", elapsed_tag());
        Self {
            label,
            deploy_id: deploy_id.to_string(),
            start: Instant::now(),
            finished: false,
        }
    }

    /// 阶段成功结束，输出耗时。
    pub fn finish(mut self) {
        let secs = self.start.elapsed().as_secs_f64();
        eprintln!(
            "[perf] {} ✓ 完成 {} 耗时 {:.1}s ({})",
            elapsed_tag(),
            self.label,
            secs,
            self.deploy_id
        );
        self.finished = true;
    }

    /// 阶段失败，输出耗时与错误。
    pub fn fail(mut self, err: &str) {
        let secs = self.start.elapsed().as_secs_f64();
        eprintln!(
            "[perf] {} ✗ 失败 {} 耗时 {:.1}s: {err} ({})",
            elapsed_tag(),
            self.label,
            secs,
            self.deploy_id
        );
        // fail 消费 self 但不置 finished——Drop 里不再重复输出
        self.finished = true;
    }
}

impl Drop for StageTimer {
    fn drop(&mut self) {
        if !self.finished {
            let secs = self.start.elapsed().as_secs_f64();
            eprintln!(
                "[perf] {} ✗ 中断 {} 已耗时 {:.1}s（未显式结束，可能提前返回）({})",
                elapsed_tag(),
                self.label,
                secs,
                self.deploy_id
            );
        }
    }
}

/// 部署全程的分段计时器：记录每个阶段名与耗时，结束时输出汇总表。
pub struct DeployPerfTrace {
    deploy_id: String,
    /// `(阶段名, 耗时秒)` 序列
    stages: Vec<(&'static str, f64)>,
    /// 当前正在计时的阶段
    current: Option<(&'static str, Instant)>,
    /// 是否已显式 finish（防止 Drop 重复输出汇总）
    finished: bool,
}

impl DeployPerfTrace {
    /// 创建全程计时器。
    pub fn new(deploy_id: &str) -> Self {
        eprintln!(
            "[perf] {} ══ 部署开始 ({deploy_id}, epoch={}) ══",
            elapsed_tag(),
            epoch_secs()
        );
        Self {
            deploy_id: deploy_id.to_string(),
            stages: Vec::new(),
            current: None,
            finished: false,
        }
    }

    /// 进入一个新阶段（自动结束上一个阶段）。
    pub fn enter(&mut self, label: impl Into<String>) {
        self.leave_current();
        let label = label.into();
        eprintln!(
            "[perf] {} ▶ 阶段 {} ({})",
            elapsed_tag(),
            label,
            self.deploy_id
        );
        self.current = Some((Box::leak(label.into_boxed_str()), Instant::now()));
    }

    /// 结束当前阶段并输出描述。
    pub fn leave(&mut self, msg: &str) {
        self.leave_current();
        eprintln!("[perf] {}   · {msg} ({})", elapsed_tag(), self.deploy_id);
    }

    fn leave_current(&mut self) {
        if let Some((label, start)) = self.current.take() {
            let secs = start.elapsed().as_secs_f64();
            self.stages.push((label, secs));
            eprintln!(
                "[perf] {} ✓ 阶段 {} 耗时 {:.1}s ({})",
                elapsed_tag(),
                label,
                secs,
                self.deploy_id
            );
        }
    }

    /// 记录阶段内的子步骤说明（不打断计时）。
    pub fn note(&self, msg: &str) {
        let elapsed = self
            .current
            .as_ref()
            .map(|(_, t)| t.elapsed().as_secs_f64())
            .unwrap_or(0.0);
        eprintln!(
            "[perf] {}   · {} (阶段内已耗时 {:.1}s) ({})",
            elapsed_tag(),
            msg,
            elapsed,
            self.deploy_id
        );
    }

    /// 部署结束（成功或失败），输出全程汇总。
    pub fn finish(&mut self, ok: bool) {
        self.leave_current();
        self.print_summary(ok);
        self.finished = true;
    }

    fn print_summary(&self, ok: bool) {
        // 以进程统一起点计算墙钟总计，确保与 CLI 端到端时间一致；
        // 未覆盖 = 墙钟 - 本 trace 已记录阶段，直接暴露计时盲区。
        let total = process_start().elapsed().as_secs_f64();
        let covered: f64 = self.stages.iter().map(|(_, s)| *s).sum();
        let uncovered = (total - covered).max(0.0);
        eprintln!(
            "[perf] {} ═══ 部署耗时汇总 ({}) {} ═══",
            elapsed_tag(),
            self.deploy_id,
            if ok { "成功" } else { "失败" }
        );
        // 柱状图宽度基准：最长的阶段占 40 字符
        let max = self
            .stages
            .iter()
            .map(|(_, s)| *s)
            .fold(uncovered, f64::max)
            .max(0.001);
        for (label, secs) in &self.stages {
            let bar_len = ((secs / max) * 40.0).round() as usize;
            let bar = "█".repeat(bar_len);
            eprintln!("[perf] {label:<10} {:>8.1}s  {bar}", secs);
        }
        if uncovered > 0.5 {
            let bar_len = ((uncovered / max) * 40.0).round() as usize;
            eprintln!(
                "[perf] {:<10} {:>8.1}s  {}",
                "未覆盖",
                uncovered,
                "█".repeat(bar_len)
            );
        }
        eprintln!("[perf] {注:<10} {:>8.1}s", total, 注 = "总计");
        eprintln!("[perf] ════════════════════════════");
    }
}

impl Drop for DeployPerfTrace {
    /// 兜底：若调用方在 finish 前提前 return（错误路径），
    /// Drop 时自动结算当前阶段并输出失败汇总，避免部署日志缺失耗时统计。
    fn drop(&mut self) {
        if self.finished {
            return;
        }
        eprintln!(
            "[perf] {} ⚠ 部署未显式 finish，Drop 兜底输出失败汇总 ({})",
            elapsed_tag(),
            self.deploy_id
        );
        self.leave_current();
        self.print_summary(false);
        self.finished = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stage_timer_reports_elapsed() {
        let t = StageTimer::start("测试阶段", "dep-test");
        std::thread::sleep(std::time::Duration::from_millis(30));
        t.finish();
    }

    #[test]
    fn perf_trace_records_stages() {
        let mut trace = DeployPerfTrace::new("dep-test");
        trace.enter("阶段A");
        std::thread::sleep(std::time::Duration::from_millis(20));
        trace.enter("阶段B");
        std::thread::sleep(std::time::Duration::from_millis(20));
        trace.finish(true);
        assert_eq!(trace.stages.len(), 2);
        assert!(trace.stages[0].1 >= 0.02);
        assert!(trace.stages[1].1 >= 0.02);
    }
}
