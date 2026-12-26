//! 渲染调用计数（**性能定位用，不属于产品行为**）
//!
//! 存在的唯一理由：`docs/architecture/release/perf-budget.md` §5 的滚动帧耗基准要回答
//! 「一帧里 delegate 到底被问了多少次」。10 万行的表格一帧 260 ms，光看代码分不清是
//! 「可见行渲染太重」还是「可见行被算成了全集」，计数一次就能定案。
//!
//! 三个静态量只做 `Relaxed` 自增（无锁、无分配），生产路径上的成本是每条指令一个
//! `lock xadd` 级别的原子加，量级在纳秒；不读它们就等于不付代价。
//!
//! 用法（基准侧）：
//!
//! ```ignore
//! let before = rds_result_panel::grid::calls::snapshot();
//! // ... 画一帧 ...
//! let after = rds_result_panel::grid::calls::snapshot();
//! ```
//!
//! 判读：`render_tr` 的增量应当 ≈ 可见行数（三十来行）。若它 ≈ 总行数，说明虚拟列表的
//! `visible_range` 已退化成全集，问题在表格状态而不是单元格渲染。

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

/// `TableDelegate::render_tr` 被调用次数（每可见行一次）。
pub(crate) static RENDER_TR: AtomicUsize = AtomicUsize::new(0);
/// `TableDelegate::render_td` 被调用次数（每可见行 × 每可见列一次）。
pub(crate) static RENDER_TD: AtomicUsize = AtomicUsize::new(0);
/// `TableDelegate::rows_count` 被调用次数（应当是个位数）。
pub(crate) static ROWS_COUNT: AtomicUsize = AtomicUsize::new(0);
/// `render_tr` 内部累计耗时（纳秒）：判断「行容器」本身占帧耗多少。
pub(crate) static RENDER_TR_NANOS: AtomicU64 = AtomicU64::new(0);
/// `render_td` 内部累计耗时（纳秒）：判断「单元格内容构造」占帧耗多少。
pub(crate) static RENDER_TD_NANOS: AtomicU64 = AtomicU64::new(0);

/// 三个计数的一次快照。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CallCounts {
    pub render_tr: usize,
    pub render_td: usize,
    pub rows_count: usize,
    /// `render_tr` 累计微秒。
    pub render_tr_micros: u64,
    /// `render_td` 累计微秒。
    pub render_td_micros: u64,
}

/// 读当前计数。
pub fn snapshot() -> CallCounts {
    CallCounts {
        render_tr: RENDER_TR.load(Ordering::Relaxed),
        render_td: RENDER_TD.load(Ordering::Relaxed),
        rows_count: ROWS_COUNT.load(Ordering::Relaxed),
        render_tr_micros: RENDER_TR_NANOS.load(Ordering::Relaxed) / 1_000,
        render_td_micros: RENDER_TD_NANOS.load(Ordering::Relaxed) / 1_000,
    }
}

/// 清零（基准每次测量前调用，免得跨帧累加掩盖单帧规模）。
pub fn reset() {
    RENDER_TR.store(0, Ordering::Relaxed);
    RENDER_TD.store(0, Ordering::Relaxed);
    ROWS_COUNT.store(0, Ordering::Relaxed);
    RENDER_TR_NANOS.store(0, Ordering::Relaxed);
    RENDER_TD_NANOS.store(0, Ordering::Relaxed);
}

impl CallCounts {
    /// 两次快照之差。
    pub fn since(self, earlier: Self) -> Self {
        Self {
            render_tr: self.render_tr.saturating_sub(earlier.render_tr),
            render_td: self.render_td.saturating_sub(earlier.render_td),
            rows_count: self.rows_count.saturating_sub(earlier.rows_count),
            render_tr_micros: self
                .render_tr_micros
                .saturating_sub(earlier.render_tr_micros),
            render_td_micros: self
                .render_td_micros
                .saturating_sub(earlier.render_td_micros),
        }
    }
}
