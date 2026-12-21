//! 洞察设置项的写入处理（`apply_slot`，由 `SettingsService::apply_by_key` 分发）与读写访问器。
use gpui_kit::App;

use crate::SettingsService;
use crate::model::Settings;
use crate::persistence::persist;
use crate::registry::{SettingValue, Slot};

use std::sync::RwLock;

/// 分析引擎内存上限变更的副作用出口（由装配层注册一次，见 `crates/app/src/main.rs`）。
static INSIGHT_MEMORY_LIMIT_SINK: RwLock<Option<fn(i64)>> = RwLock::new(None);
pub fn install_insight_memory_limit_sink(sink: fn(i64)) {
    if let Ok(mut guard) = INSIGHT_MEMORY_LIMIT_SINK.write() {
        *guard = Some(sink);
    }
}
fn notify_insight_memory_limit(mb: i64) {
    if let Some(sink) = INSIGHT_MEMORY_LIMIT_SINK
        .read()
        .ok()
        .and_then(|guard| *guard)
    {
        sink(mb);
    }
}

/// 分析引擎语句超时变更的副作用出口（装配层注册一次）。
static INSIGHT_STATEMENT_TIMEOUT_SINK: RwLock<Option<fn(i64)>> = RwLock::new(None);
pub fn install_insight_statement_timeout_sink(sink: fn(i64)) {
    if let Ok(mut guard) = INSIGHT_STATEMENT_TIMEOUT_SINK.write() {
        *guard = Some(sink);
    }
}
fn notify_insight_statement_timeout(ms: i64) {
    if let Some(sink) = INSIGHT_STATEMENT_TIMEOUT_SINK
        .read()
        .ok()
        .and_then(|guard| *guard)
    {
        sink(ms);
    }
}

/// 分析引擎临时目录溢写上限变更的副作用出口（装配层注册一次）。
static INSIGHT_MAX_TEMP_SIZE_SINK: RwLock<Option<fn(i64)>> = RwLock::new(None);
pub fn install_insight_max_temp_size_sink(sink: fn(i64)) {
    if let Ok(mut guard) = INSIGHT_MAX_TEMP_SIZE_SINK.write() {
        *guard = Some(sink);
    }
}
fn notify_insight_max_temp_size(gb: i64) {
    if let Some(sink) = INSIGHT_MAX_TEMP_SIZE_SINK
        .read()
        .ok()
        .and_then(|guard| *guard)
    {
        sink(gb);
    }
}

/// 本域 slot 的标量写入处理；返回 `false` 表示拒绝（值形态不符 / 复合值 / 无法解析）。
pub(crate) fn apply_slot(
    slot: Slot,
    value: SettingValue,
    _window: Option<&mut gpui_kit::Window>,
    cx: &mut App,
) -> bool {
    match slot {
        Slot::InsightMemoryLimitMb => {
            let Some(mb) = value.as_number() else {
                return false;
            };
            // 只认 256–16384 MB（页面只给预设档；设置文件被手改坏时拒绝，不猜）。
            if !(256.0..=16384.0).contains(&mb) {
                return false;
            }
            SettingsService::set_memory_limit_mb(mb.round() as i64, cx);
        }
        Slot::InsightFullScanConfirm => {
            let Some(on) = value.as_bool() else {
                return false;
            };
            SettingsService::set_full_scan_confirm(on, cx);
        }
        Slot::InsightWorkSetLimit => {
            let Some(n) = value.as_number() else {
                return false;
            };
            // 0 = 不提示；只认 0–200（页面只给预设档；手改坏时拒绝）。
            if !(0.0..=200.0).contains(&n) {
                return false;
            }
            SettingsService::set_work_set_limit(n.round() as i64, cx);
        }
        Slot::InsightStatusUsage => {
            let Some(on) = value.as_bool() else {
                return false;
            };
            SettingsService::set_status_usage(on, cx);
        }
        Slot::InsightStatementTimeoutMs => {
            let Some(ms) = value.as_number() else {
                return false;
            };
            // 1 秒 – 10 分钟，或 0 = 不限时（页面只给预设档；手改坏时拒绝，不猜）。
            if !(ms == 0.0 || (1000.0..=600_000.0).contains(&ms)) {
                return false;
            }
            SettingsService::set_statement_timeout_ms(ms.round() as i64, cx);
        }
        Slot::InsightMaxTempSizeGb => {
            let Some(gb) = value.as_number() else {
                return false;
            };
            // 0 = 跟随磁盘（DuckDB 默认「可用空间 90%」）；其余只认 1–64 GB
            // （页面只给预设档；手改坏时拒绝，不猜）。
            if !(gb == 0.0 || (1.0..=64.0).contains(&gb)) {
                return false;
            }
            SettingsService::set_max_temp_size_gb(gb.round() as i64, cx);
        }
        Slot::InsightFetchBudgetMb => {
            let Some(mb) = value.as_number() else {
                return false;
            };
            // 只认 1–4096 MB（页面只给预设档；设置文件被手改坏时拒绝，不猜）。
            if !(1.0..=4096.0).contains(&mb) {
                return false;
            }
            SettingsService::set_fetch_budget_mb(mb.round() as i64, cx);
        }
        Slot::InsightAutoFullMaxRows => {
            let Some(rows) = value.as_number() else {
                return false;
            };
            // 只认 1,000 – 10,000,000 行（页面只给预设档；手改坏时拒绝，不猜）。
            // 下限 1000：再小就不是「小表」而是逐条取，自动档失去意义。
            if !(1_000.0..=10_000_000.0).contains(&rows) {
                return false;
            }
            SettingsService::set_auto_full_max_rows(rows.round() as i64, cx);
        }
        Slot::InsightAutoSampleRows => {
            let Some(rows) = value.as_number() else {
                return false;
            };
            // 只认 100 – 1,000,000 行；100 与百分比下限（`PERCENT_MIN_ROWS`）对齐。
            if !(100.0..=1_000_000.0).contains(&rows) {
                return false;
            }
            SettingsService::set_auto_sample_rows(rows.round() as i64, cx);
        }
        _ => return false,
    }
    true
}

impl SettingsService {
    /// 分析引擎内存上限（MB，默认 2048 = 2GB）。
    pub fn memory_limit_mb(cx: &App) -> i64 {
        cx.global::<Settings>().insight.memory_limit_mb
    }
    /// 设置并持久化分析引擎内存上限，并通知引擎即时应用（`SET memory_limit`）。
    ///
    /// 通知走 [`install_insight_memory_limit_sink`] 注册的出口（装配层把
    /// `engine` 的 `DuckDBManager::set_memory_limit_mb` 接在那里）；没有出口时只落盘。
    pub fn set_memory_limit_mb(mb: i64, cx: &mut App) {
        {
            let settings = cx.global_mut::<Settings>();
            settings.insight.memory_limit_mb = mb;
        }
        let settings = cx.global::<Settings>().clone();
        persist(&settings);
        notify_insight_memory_limit(mb);
    }
    /// 全量统计前是否弹确认（默认开启）。
    pub fn full_scan_confirm(cx: &App) -> bool {
        cx.global::<Settings>().insight.full_scan_confirm
    }
    /// 设置并持久化全量确认开关（宿主在收到全量请求时读它决定弹窗）。
    pub fn set_full_scan_confirm(on: bool, cx: &mut App) {
        {
            let settings = cx.global_mut::<Settings>();
            settings.insight.full_scan_confirm = on;
        }
        persist(&cx.global::<Settings>().clone());
    }
    /// 洞察集合工作集提示阈值（表数超过该值提示先清理；0 = 不提示，默认 30）。
    pub fn work_set_limit(cx: &App) -> i64 {
        cx.global::<Settings>().insight.work_set_limit
    }
    /// 设置并持久化工作集提示阈值。
    pub fn set_work_set_limit(n: i64, cx: &mut App) {
        {
            let settings = cx.global_mut::<Settings>();
            settings.insight.work_set_limit = n;
        }
        persist(&cx.global::<Settings>().clone());
    }
    /// 洞察中间页工具栏是否显示分析引擎内存占用（默认开启）。
    pub fn status_usage(cx: &App) -> bool {
        cx.global::<Settings>().insight.status_usage
    }
    /// 设置并持久化内存占用显示开关。
    pub fn set_status_usage(on: bool, cx: &mut App) {
        {
            let settings = cx.global_mut::<Settings>();
            settings.insight.status_usage = on;
        }
        persist(&cx.global::<Settings>().clone());
    }
    /// 每句语句超时（毫秒；`0` = 不限时，默认 30000）。
    pub fn statement_timeout_ms(cx: &App) -> i64 {
        cx.global::<Settings>().insight.statement_timeout_ms
    }
    /// 设置并持久化语句超时，并通知分析引擎即时应用。
    ///
    /// 通知走 [`install_insight_statement_timeout_sink`] 注册的出口（装配层接
    /// `DuckDbService::apply_statement_timeout_ms`）；没有出口时只落盘。
    pub fn set_statement_timeout_ms(ms: i64, cx: &mut App) {
        {
            let settings = cx.global_mut::<Settings>();
            settings.insight.statement_timeout_ms = ms;
        }
        let settings = cx.global::<Settings>().clone();
        persist(&settings);
        notify_insight_statement_timeout(ms);
    }
    /// 临时目录溢写上限（GB；`0` = 跟随磁盘「可用空间 90%」，默认 0）。
    pub fn max_temp_size_gb(cx: &App) -> i64 {
        cx.global::<Settings>().insight.max_temp_size_gb
    }
    /// 设置并持久化溢写上限，并通知分析引擎即时应用（`SET/RESET max_temp_directory_size`）。
    ///
    /// 通知走 [`install_insight_max_temp_size_sink`] 注册的出口；没有出口时只落盘。
    pub fn set_max_temp_size_gb(gb: i64, cx: &mut App) {
        {
            let settings = cx.global_mut::<Settings>();
            settings.insight.max_temp_size_gb = gb;
        }
        let settings = cx.global::<Settings>().clone();
        persist(&settings);
        notify_insight_max_temp_size(gb);
    }
    /// 洞察取数传输预算（MB，默认 50）。
    pub fn fetch_budget_mb(cx: &App) -> i64 {
        cx.global::<Settings>().insight.fetch_budget_mb
    }
    /// 设置并持久化取数预算（下一次取数生效：取数页打开时读它作默认值）。
    pub fn set_fetch_budget_mb(mb: i64, cx: &mut App) {
        {
            let settings = cx.global_mut::<Settings>();
            settings.insight.fetch_budget_mb = mb;
        }
        persist(&cx.global::<Settings>().clone());
    }
    /// 自动档「小表」上限（行，默认 5 万）。
    pub fn auto_full_max_rows(cx: &App) -> i64 {
        cx.global::<Settings>().insight.auto_full_max_rows
    }
    /// 设置并持久化自动档小表上限（下一次取数生效：宿主在发起取数前读它）。
    pub fn set_auto_full_max_rows(rows: i64, cx: &mut App) {
        {
            let settings = cx.global_mut::<Settings>();
            settings.insight.auto_full_max_rows = rows;
        }
        persist(&cx.global::<Settings>().clone());
    }
    /// 自动档超出上限后取多少行（默认 1 万）。
    pub fn auto_sample_rows(cx: &App) -> i64 {
        cx.global::<Settings>().insight.auto_sample_rows
    }
    /// 设置并持久化自动档采样行数（下一次取数生效）。
    pub fn set_auto_sample_rows(rows: i64, cx: &mut App) {
        {
            let settings = cx.global_mut::<Settings>();
            settings.insight.auto_sample_rows = rows;
        }
        persist(&cx.global::<Settings>().clone());
    }
}
