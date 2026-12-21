//! 洞察设置 model（struct + 默认值 + 默认函数）。
use serde::{Deserialize, Serialize};

/// - `status_usage`：中间页工具栏是否显示分析引擎内存占用（「内存 X MB / 上限」）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Insight {
    #[serde(default = "default_insight_memory_limit_mb")]
    pub memory_limit_mb: i64,
    #[serde(default = "default_insight_full_scan_confirm")]
    pub full_scan_confirm: bool,
    #[serde(default = "default_insight_work_set_limit")]
    pub work_set_limit: i64,
    #[serde(default = "default_insight_status_usage")]
    pub status_usage: bool,
    /// 每句语句超时（毫秒；`0` = 不限时）。
    #[serde(default = "default_insight_statement_timeout_ms")]
    pub statement_timeout_ms: i64,
    /// 临时目录溢写上限（GB；`0` = 跟随磁盘「可用空间 90%」）。
    #[serde(default = "default_insight_max_temp_size_gb")]
    pub max_temp_size_gb: i64,
    /// 洞察取数传输预算（MB；默认 50）：源库扫描边拉边累计，超过它在取数任务里
    /// 停下问用户（继续拉完 / 就到这里 / 取消）。是**体验阈值**，不是能力上限
    /// （DuckDB 会溢写）；取数页可单次覆盖。
    #[serde(default = "default_insight_fetch_budget_mb")]
    pub fetch_budget_mb: i64,
    /// 自动档「小表」上限（行；默认 5 万）：引擎内真实行数不超过它就不采样。
    ///
    /// 与 `fetch_budget_mb` 的分工：那个管「源库拉多少就先停下来问」（传输），
    /// 这个管「进引擎之后还要不要采样」（取样）。两个都不改「能不能取」。
    #[serde(default = "default_insight_auto_full_max_rows")]
    pub auto_full_max_rows: i64,
    /// 自动档超出上限后取多少行（默认 1 万）；下限见 `PERCENT_MIN_ROWS`（常量）。
    #[serde(default = "default_insight_auto_sample_rows")]
    pub auto_sample_rows: i64,
}

impl Default for Insight {
    fn default() -> Self {
        Self {
            memory_limit_mb: default_insight_memory_limit_mb(),
            full_scan_confirm: default_insight_full_scan_confirm(),
            work_set_limit: default_insight_work_set_limit(),
            status_usage: default_insight_status_usage(),
            statement_timeout_ms: default_insight_statement_timeout_ms(),
            max_temp_size_gb: default_insight_max_temp_size_gb(),
            fetch_budget_mb: default_insight_fetch_budget_mb(),
            auto_full_max_rows: default_insight_auto_full_max_rows(),
            auto_sample_rows: default_insight_auto_sample_rows(),
        }
    }
}

/// 分析引擎内存上限（MB）：默认 2GB，与 `DuckDBManager::DEFAULT_MEMORY_LIMIT` 一致。
fn default_insight_memory_limit_mb() -> i64 {
    2048
}

/// 全量统计前确认：默认开启（大表全量是慢操作，值得一道确认）。
fn default_insight_full_scan_confirm() -> bool {
    true
}

/// 洞察集合提示阈值：默认 30 张（工作集超过 30 张提示先清理）。
fn default_insight_work_set_limit() -> i64 {
    30
}

/// 工具栏内存占用显示：默认开启。
fn default_insight_status_usage() -> bool {
    true
}

/// 每句语句超时：默认 30 秒（与 `AnalysisInstance::DEFAULT_STATEMENT_TIMEOUT_MS` 一致）。
fn default_insight_statement_timeout_ms() -> i64 {
    30_000
}

/// 临时目录溢写上限：默认 0 = 跟随磁盘（DuckDB 自身的「可用空间 90%」口径）。
fn default_insight_max_temp_size_gb() -> i64 {
    0
}

/// 洞察取数传输预算：默认 50 MB（用户拍板；超阈值停下问，不硬拒）。
fn default_insight_fetch_budget_mb() -> i64 {
    50
}

/// 自动档「小表」上限：默认 5 万行（D6 拍板值；此前是常量，现按用户要求进设置）。
fn default_insight_auto_full_max_rows() -> i64 {
    50_000
}

/// 自动档超出上限后取多少行：默认 1 万行（与 `AUTO_FULL_MAX_ROWS` 同批拍板）。
fn default_insight_auto_sample_rows() -> i64 {
    10_000
}

#[cfg(test)]
mod tests {
    use super::*;

    /// D3：取数预算默认 50 MB；旧配置没有这个键时回退默认，不报错。
    #[test]
    fn fetch_budget_defaults_to_50_mb() {
        assert_eq!(Insight::default().fetch_budget_mb, 50);
        let legacy: Insight = serde_json::from_str("{}").expect("旧配置应可解析");
        assert_eq!(legacy.fetch_budget_mb, 50);
    }

    /// D6 的两个阈值进设置后：默认仍是 5 万 / 1 万；旧配置缺键时回退，不报错。
    #[test]
    fn auto_sample_thresholds_default_and_fall_back() {
        let fresh = Insight::default();
        assert_eq!(fresh.auto_full_max_rows, 50_000);
        assert_eq!(fresh.auto_sample_rows, 10_000);

        let legacy: Insight = serde_json::from_str("{}").expect("旧配置应可解析");
        assert_eq!(legacy.auto_full_max_rows, 50_000);
        assert_eq!(legacy.auto_sample_rows, 10_000);

        // 只写了一个键：另一个仍回退默认，不互相牵连
        let partial: Insight =
            serde_json::from_str(r#"{"auto_sample_rows": 2000}"#).expect("部分键应可解析");
        assert_eq!(partial.auto_sample_rows, 2_000);
        assert_eq!(partial.auto_full_max_rows, 50_000);
    }
}
