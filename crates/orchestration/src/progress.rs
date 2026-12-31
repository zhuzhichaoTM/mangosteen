//! 部署阶段与进度上报。
//!
//! ## 为什么单独成一个模块
//!
//! 「部署到了哪一步」是**编排层的领域概念**，不属于下载任务表
//! （[`crate::pulljobs`]），也不属于 HTTP 层。放在这里让两边都能引用：
//!
//! - [`crate::gateway::Gateway::deploy_with_progress`] 在关键节点上报
//! - [`crate::pulljobs::PullJob`] 持有「当前阶段 + 轨迹」供前端轮询
//! - [`crate::server`] 把它序列化成 JSON
//!
//! ## 阶段顺序
//!
//! ```text
//! 模型评估 → 设备选择 → 设备配置 → 模型下载 → 启动模型
//! ```
//!
//! **下载排在设备选择与配置之后**，这是刻意的产品决策：
//!
//! 用户点「部署」后先看到的是「这台机器跑不跑得动、要占多少内存、
//! 用哪个设备、什么参数」，确认无误后才花时间下载几 GB。
//! 反过来（先下再评估）会让用户白等几个小时才发现跑不动。
//!
//! ## 评估如何在下载前拿到真实参数
//!
//! GGUF 的架构参数（层数 / KV 头数 / 隐藏维度）只在文件里。为了在下载前
//! 就能**准确**评估，部署链路用 HTTP `Range: bytes=0-N` 只取文件头部
//! （元数据段通常远小于张量数据，实测 2~3 秒），走
//! [`mangosteen_core::gguf::parse_stream`] 解析。
//!
//! 若源不支持 Range 或网络抖动，**降级为按文件大小估算**并在该阶段
//! 明确标注「估算值」——不能让预取失败阻断整个部署，但也不能假装
//! 那是精确结果。
//!
//! ## 量化能力边界
//!
//! 模型量化属于独立的可选工具能力，不属于部署主链路；部署使用已经准备好的
//! GGUF 文件，因此部署阶段列表不再包含“模型量化”。

use mangosteen_core::MnError;
use std::cell::RefCell;

/// 阶段顺序闸门：按 [`DeployStage::STEPS`] 单调推进，拒绝阶段回退与重复 Done。
///
/// 背景：阶段事件分散在 provision_core / provision_download / provision_commit
/// 多个模块上报，历史上出现「Configuring 完成后又补发 Selecting Done」以及
/// 「Installing 先于 Configuring Done」等时序倒退，导致 UI 步骤条与终端日志
/// 与既定工序不一致。闸门作为最后一道防线，只放行符合工序的事件。
#[derive(Debug, Default)]
pub struct StageOrderGuard {
    /// 已到达的最高阶段序号（允许同阶段多次 Running 进度更新）。
    current: Option<usize>,
    /// 已完成阶段，Done 后不允许再次进入或重复完成。
    done: [bool; DeployStage::STEPS.len()],
}

impl StageOrderGuard {
    /// 判断一条阶段事件是否符合工序，符合时更新内部状态。
    pub fn allow(&mut self, stage: DeployStage, outcome: StageOutcome) -> bool {
        // Ready / Failed 是终态，不占步骤位。
        let Some(idx) = DeployStage::STEPS.iter().position(|s| *s == stage) else {
            return true;
        };
        if self.done[idx] {
            return false;
        }
        if matches!(
            outcome,
            StageOutcome::Done | StageOutcome::Skipped | StageOutcome::Failed
        ) {
            // 终态只能关闭当前阶段，不允许跳跃完成（如跳过 Configuring 直接 Done Installing）。
            if let Some(cur) = self.current {
                if cur != idx {
                    return false;
                }
            }
            self.current = Some(idx);
            self.done[idx] = true;
            return true;
        }
        if let Some(cur) = self.current {
            if idx < cur {
                return false;
            }
        }
        self.current = Some(idx);
        true
    }
}

thread_local! {
    static STAGE_GUARD: RefCell<StageOrderGuard> = const {
        RefCell::new(StageOrderGuard {
            current: None,
            done: [false; DeployStage::STEPS.len()],
        })
    };
}

/// 新一轮部署开始时重置当前线程的阶段闸门。
pub fn reset_stage_order() {
    STAGE_GUARD.with(|g| *g.borrow_mut() = StageOrderGuard::default());
}

fn stage_event_allowed(stage: DeployStage, outcome: StageOutcome) -> bool {
    STAGE_GUARD.with(|g| g.borrow_mut().allow(stage, outcome))
}

/// 部署阶段。
///
/// 顺序即 [`DeployStage::STEPS`] 的顺序；`Ready` / `Failed` 是终态，
/// 不占步骤位。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeployStage {
    /// 模型评估：解析规格、估算资源需求、判断本地是否可承载
    Assessing,
    /// 云端搜索：调本地已配置云厂商驱动查可用 GPU 规格，按价格升序输出。
    Searching,
    /// 设备选择：本地还是云端，具体哪个设备
    Selecting,
    /// 节点启动：创建/启动云侧节点，确保节点可用、访问可达。
    Starting,
    /// 节点配置：远端依赖安装、工作目录准备。
    Configuring,
    /// 引擎安装：推理引擎前置依赖下载、引擎下载、可执行性确认。
    Installing,
    /// 模型下载：含 SHA 校验与台账登记
    Downloading,
    /// 启动模型：拉起引擎进程并等待健康检查
    Launching,
    /// 建立本地网关到远端模型的 SSH 隧道
    Tunneling,
    /// 模型会话测试：响应质量评估，初步判断模型是否可用。
    Validating,
    /// 已就绪
    Ready,
    /// 失败
    Failed,
}

impl DeployStage {
    /// 正常流程的全部步骤（不含终态）。
    ///
    /// 前端按这个数组渲染步骤条，所以**顺序即 UI 顺序**。
    pub const STEPS: &'static [DeployStage] = &[
        DeployStage::Assessing,
        DeployStage::Searching,
        DeployStage::Selecting,
        DeployStage::Starting,
        DeployStage::Configuring,
        DeployStage::Installing,
        DeployStage::Downloading,
        DeployStage::Launching,
        DeployStage::Tunneling,
        DeployStage::Validating,
    ];

    /// 稳定标识（JSON 字段值，前端按它匹配样式）。
    ///
    /// 刻意不用中文：前端要按 id 查颜色/图标，中文做键易出错。
    pub fn id(&self) -> &'static str {
        match self {
            DeployStage::Assessing => "assessing",
            DeployStage::Searching => "searching",
            DeployStage::Downloading => "downloading",
            DeployStage::Selecting => "selecting",
            DeployStage::Starting => "starting",
            DeployStage::Configuring => "configuring",
            DeployStage::Installing => "installing",
            DeployStage::Launching => "launching",
            DeployStage::Tunneling => "tunneling",
            DeployStage::Validating => "validating",
            DeployStage::Ready => "ready",
            DeployStage::Failed => "failed",
        }
    }

    /// 中文名（UI 展示）。
    pub fn label(&self) -> &'static str {
        match self {
            DeployStage::Assessing => "模型评估",
            DeployStage::Searching => "云端搜索",
            DeployStage::Downloading => "模型下载",
            DeployStage::Selecting => "设备选择",
            DeployStage::Starting => "节点启动",
            DeployStage::Configuring => "节点配置",
            DeployStage::Installing => "引擎安装",
            DeployStage::Launching => "启动模型",
            DeployStage::Tunneling => "建立隧道",
            DeployStage::Validating => "模型会话测试",
            DeployStage::Ready => "已就绪",
            DeployStage::Failed => "失败",
        }
    }

    /// 步骤序号（1 起）。终态返回 `STEPS.len() + 1`，方便前端算「第 N 步」。
    pub fn index(&self) -> usize {
        match self {
            DeployStage::Ready | DeployStage::Failed => Self::STEPS.len() + 1,
            s => Self::STEPS
                .iter()
                .position(|x| x == s)
                .map(|i| i + 1)
                .unwrap_or(1),
        }
    }

    /// 总步数。
    pub fn total() -> usize {
        Self::STEPS.len()
    }

    /// 从 id 还原（供反序列化与测试）。
    pub fn from_id(id: &str) -> Option<Self> {
        Self::STEPS
            .iter()
            .copied()
            .chain([DeployStage::Ready, DeployStage::Failed])
            .find(|s| s.id() == id)
    }
}

/// 单条阶段事件的结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StageOutcome {
    /// 进行中
    Running,
    /// 已完成
    Done,
    /// 已跳过（附原因，如「无需量化」）
    Skipped,
    /// 失败
    Failed,
}

impl StageOutcome {
    pub fn as_str(&self) -> &'static str {
        match self {
            StageOutcome::Running => "running",
            StageOutcome::Done => "done",
            StageOutcome::Skipped => "skipped",
            StageOutcome::Failed => "failed",
        }
    }
}

/// 一条阶段记录。
///
/// 追加式：同一阶段可能有多条（如「模型评估」先预检后资源评估），
/// 前端取**最后一条**作为该步的当前状态，历史保留供展开查看。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StageEvent {
    /// 阶段标识
    pub stage: &'static str,
    /// 阶段中文名（冗余存一份，前端不必再查表）
    pub label: &'static str,
    /// 结果
    pub outcome: StageOutcome,
    /// 细节说明（如「本地 · 4 线程 · 上下文 8192」）
    pub detail: String,
    /// 时间（Unix 毫秒）
    pub at_ms: u64,
}

impl StageEvent {
    /// 构造一条事件，时间取当前。
    pub fn now(stage: DeployStage, outcome: StageOutcome, detail: impl Into<String>) -> Self {
        Self {
            stage: stage.id(),
            label: stage.label(),
            outcome,
            detail: detail.into(),
            at_ms: mangosteen_core::time::now_unix_millis() as u64,
        }
    }
}

/// 进度上报回调。
///
/// 用 `dyn Fn` 而不是泛型：`Gateway` 的方法签名不该被回调类型参数化，
/// 否则每个调用点都会实例化一份单态代码（且 `&mut self` 上的泛型方法
/// 会污染整个 impl 的可用性）。
///
/// `detail` 取 `String` 而非 `&str`：事件最终要存进轨迹（`Vec<StageEvent>`），
/// 传 `&str` 会让每次上报都多一次 clone，且调用点的 `&format!(..)`
/// 临时值生命周期很别扭。
pub type ProgressSink<'a> = &'a (dyn Fn(DeployStage, StageOutcome, String) + Send + Sync);

/// 空实现（CLI 等不需要进度的调用方用）。
pub fn noop_sink(_stage: DeployStage, _outcome: StageOutcome, _detail: String) {}

/// 上报「进入阶段」，自动带 `[stage:<id>] enter` 关键词，并同时输出终端日志。
/// 乱序事件（阶段回退 / 已完成阶段再次进入）会被闸门拦截，不污染 UI 与日志。
pub fn stage_enter(sink: ProgressSink<'_>, stage: DeployStage, detail: impl Into<String>) {
    let d = detail.into();
    if !stage_event_allowed(stage, StageOutcome::Running) {
        return;
    }
    sink(stage, StageOutcome::Running, d.clone());
    eprintln!("[stage:{}] enter {}", stage.id(), d);
}

/// 上报「阶段完成」，自动带 `[stage:<id>] done` 关键词，并同时输出终端日志。
pub fn stage_done(sink: ProgressSink<'_>, stage: DeployStage, detail: impl Into<String>) {
    let d = detail.into();
    if !stage_event_allowed(stage, StageOutcome::Done) {
        return;
    }
    sink(stage, StageOutcome::Done, d.clone());
    eprintln!("[stage:{}] done {}", stage.id(), d);
}

/// 上报「阶段完成但带警告」，自动带 `[stage:<id>] done` 关键词（详情中包含 warning 标识）。
/// 用于 Validating 会话测试未通过但部署仍标 Ready 的场景。
pub fn stage_done_warn(sink: ProgressSink<'_>, stage: DeployStage, detail: impl Into<String>) {
    let d = format!("warning：{}", detail.into());
    if !stage_event_allowed(stage, StageOutcome::Done) {
        return;
    }
    sink(stage, StageOutcome::Done, d.clone());
    eprintln!("[stage:{}] done {}", stage.id(), d);
}

/// 上报「阶段失败」，自动带 `[stage:<id>] fail` 关键词，并返回 Err（供 `?` 链式用）。
pub fn stage_fail(
    sink: ProgressSink<'_>,
    stage: DeployStage,
    detail: impl Into<String>,
) -> MnError {
    let d = detail.into();
    if stage_event_allowed(stage, StageOutcome::Failed) {
        sink(stage, StageOutcome::Failed, d.clone());
        eprintln!("[stage:{}] fail {}", stage.id(), d);
    }
    MnError::bad_request(format!("阶段 {} 失败：{}", stage.id(), d))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_cover_all_non_terminal_stages() {
        // 除 Ready/Failed 外，每个阶段都必须在 STEPS 里，
        // 否则前端步骤条会漏掉一步。
        for s in [
            DeployStage::Assessing,
            DeployStage::Searching,
            DeployStage::Selecting,
            DeployStage::Starting,
            DeployStage::Configuring,
            DeployStage::Installing,
            DeployStage::Downloading,
            DeployStage::Launching,
            DeployStage::Tunneling,
            DeployStage::Validating,
        ] {
            assert!(DeployStage::STEPS.contains(&s), "{} 不在 STEPS 里", s.id());
        }
    }

    #[test]
    fn index_is_one_based_and_monotonic() {
        let mut prev = 0;
        for s in DeployStage::STEPS {
            let i = s.index();
            assert!(i > prev, "{} 的序号必须递增", s.id());
            assert!(i >= 1 && i <= DeployStage::total());
            prev = i;
        }
        assert_eq!(DeployStage::Ready.index(), DeployStage::total() + 1);
        assert_eq!(DeployStage::Failed.index(), DeployStage::total() + 1);
    }

    #[test]
    fn id_roundtrip() {
        for s in DeployStage::STEPS
            .iter()
            .copied()
            .chain([DeployStage::Ready, DeployStage::Failed])
        {
            assert_eq!(DeployStage::from_id(s.id()), Some(s));
        }
        assert_eq!(DeployStage::from_id("nope"), None);
    }

    #[test]
    fn ids_are_unique() {
        let mut seen = Vec::new();
        for s in DeployStage::STEPS
            .iter()
            .copied()
            .chain([DeployStage::Ready, DeployStage::Failed])
        {
            assert!(!seen.contains(&s.id()), "id 重复：{}", s.id());
            seen.push(s.id());
        }
    }

    #[test]
    fn stage_order_guard_enforces_monotonic_progression() {
        let mut g = StageOrderGuard::default();
        assert!(g.allow(DeployStage::Assessing, StageOutcome::Running));
        assert!(g.allow(DeployStage::Assessing, StageOutcome::Done));
        // 重复 Done 与已完成阶段再次进入都必须拒绝
        assert!(!g.allow(DeployStage::Assessing, StageOutcome::Done));
        assert!(!g.allow(DeployStage::Assessing, StageOutcome::Running));
        // 同阶段允许多次 Running 进度更新
        assert!(g.allow(DeployStage::Selecting, StageOutcome::Running));
        assert!(g.allow(DeployStage::Selecting, StageOutcome::Running));
        assert!(g.allow(DeployStage::Selecting, StageOutcome::Done));
        // 阶段回退（在 Configuring 之后补发 Selecting Done）必须拒绝
        assert!(g.allow(DeployStage::Configuring, StageOutcome::Running));
        assert!(!g.allow(DeployStage::Selecting, StageOutcome::Done));
        assert!(g.allow(DeployStage::Configuring, StageOutcome::Running));
        assert!(g.allow(DeployStage::Configuring, StageOutcome::Done));
        assert!(g.allow(DeployStage::Installing, StageOutcome::Running));
        assert!(g.allow(DeployStage::Installing, StageOutcome::Done));
        // 不允许跳跃完成（跳过 Installing 直接 Done Downloading）
        assert!(!g.allow(DeployStage::Downloading, StageOutcome::Done));
        assert!(g.allow(DeployStage::Downloading, StageOutcome::Running));
        assert!(g.allow(DeployStage::Downloading, StageOutcome::Done));
        // 显式重置（新一轮部署）后重新从 Assessing 开始
        g = StageOrderGuard::default();
        assert!(g.allow(DeployStage::Assessing, StageOutcome::Running));
        assert!(g.allow(DeployStage::Assessing, StageOutcome::Done));
    }

    #[test]
    fn event_carries_label_and_timestamp() {
        let e = StageEvent::now(DeployStage::Selecting, StageOutcome::Done, "本地 CPU");
        assert_eq!(e.stage, "selecting");
        assert_eq!(e.label, "设备选择");
        assert_eq!(e.outcome, StageOutcome::Done);
        assert!(e.at_ms > 0);
    }
}
