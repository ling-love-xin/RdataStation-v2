//! 洞察模型 · 探查配置（确认窗口产物）。
//!
//! 探查配置贯穿整条链：**取数建表**（数据量形态 + 采样方式 + 过滤 + 种子）→
//! **自动评估**（探查列集合）→ **取样档**（查询级过滤的行/字段子集）。
//! 语义对齐 `docs/architecture/insight/insight-probe-config-decision.md`（C1–C7 / R 系列 / Q1–Q3）。

/// 采样方式：行数怎么取（UI 必须说明差异，R2）。
///
/// - [`Head`](ProbeSampleMode::Head)：前 N 行（`LIMIT`），确定、可预期；
/// - [`Reservoir`](ProbeSampleMode::Reservoir)：随机采样（DuckDB `USING SAMPLE … ROWS`），
///   均匀、有代表性，配 [`ProbeConfig::seed`] 可复现。
///
/// **作用域**：采样只发生在**引擎内**。源库侧只做列投影 + `WHERE` 过滤，不下推
/// `LIMIT` / `COUNT(*)` / 采样语法（`docs/architecture/insight/insight-fetch-budget-decision.md`
/// A7/A8）——所以 MySQL / PG 这些没有 `TABLESAMPLE` 的源，也能拿到真正的随机样本。
/// 百分比档只有「比例随机」一种稳定语义，`sample_mode` 只对行数档起作用。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind")]
pub enum ProbeSampleMode {
    Head,
    Reservoir,
}

/// 数据量形态（确认窗口「数据量」块，C1）。
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind")]
pub enum ProbeAmount {
    /// 自动（D6，默认档）：小表全量、大表按固定行数采样。
    ///
    /// 两个阈值跟着 `ProbeConfig::sample_limits` 走（设置页可调，默认 5 万 / 1 万），
    /// 在引擎侧判定（`persistence::plan_engine_sample`）：取数落库后引擎已知道真实
    /// 行数，判定不花额外代价。
    Auto,
    /// 全量：对**进入引擎的这份数据**不采样（不带 `LIMIT`）。
    ///
    /// 不等于「源表全部」：源库扫描受引擎 `FetchAllBudget`（100 万行 ∧ 256 MiB）兜底，
    /// 真被截断时如实上报 `truncated`（A8）。
    Full,
    /// 前 N 行
    RowCount(u32),
    /// 百分比（0.0..=100.0，reservoir 采样）
    Percent(f64),
}

/// 探查列集合（确认窗口「列」块，C1 / C4）。
///
/// [`Subset`](ProbeColumns::Subset) 之外的列在 EDA 上**不存在**（不渲染，非灰态）。
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind")]
pub enum ProbeColumns {
    /// 全部列
    All,
    /// 子集：只探查这些列
    Subset(Vec<String>),
}

/// 自动档的两个阈值（D6 拍板：默认 5 万行内算小表，超出取 1 万行）。
///
/// 它们是**产品口味**，所以进设置页（`insight.auto_full_max_rows` /
/// `insight.auto_sample_rows`），与 `insight.fetch_budget_mb` 同级、同样「下次取数
/// 生效」。百分比档的统计意义下限（100 行）不在这里——那是正确性下限，不是口味。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SampleLimits {
    /// 引擎内真实行数不超过它 → 全量
    pub full_max_rows: u64,
    /// 超出后取多少行
    pub sample_rows: u64,
}

impl Default for SampleLimits {
    fn default() -> Self {
        Self {
            full_max_rows: 50_000,
            sample_rows: 10_000,
        }
    }
}

impl SampleLimits {
    /// 把设置页读来的数夹到可用区间；坏值（0 / 负数）按默认档兜底，不把取数卡死。
    pub fn from_settings(full_max_rows: i64, sample_rows: i64) -> Self {
        let defaults = Self::default();
        let pick = |raw: i64, fallback: u64| if raw >= 1 { raw as u64 } else { fallback };
        Self {
            full_max_rows: pick(full_max_rows, defaults.full_max_rows),
            sample_rows: pick(sample_rows, defaults.sample_rows),
        }
    }
}

/// 探查配置：一次确认窗口的完整产物。
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ProbeConfig {
    /// 数据量形态
    pub amount: ProbeAmount,
    /// 采样方式
    pub sample_mode: ProbeSampleMode,
    /// 探查列集合
    pub columns: ProbeColumns,
    /// 可选过滤条件（`WHERE` 子句主体，不带 `WHERE` 关键字；`None`/空串 = 不过滤，R1）
    pub filter: Option<String>,
    /// 随机采样的种子（`Reservoir` 档与百分比档生效，可复现）
    pub seed: Option<u64>,
    /// 本次取数的传输预算（MB；`None` = 用设置里的 `insight.fetch_budget_mb`，默认 50）
    ///
    /// 只管「源库扫描累计到多少就先停下来问」——它不是能力上限：回答「继续拉完」
    /// 之后仍会取全（只受引擎的绝对硬上限约束）。取数页可单次覆盖。
    #[serde(default)]
    pub fetch_budget_mb: Option<i64>,
    /// D6：本次取数的自动档阈值（宿主从设置读到本机，随请求下发；`None` = 用默认档）。
    ///
    /// 为什么放在 config 而不是让判定点读全局：采样在 job 线程里发生，config 是那次
    /// 取数唯一的「意志载体」——跟着请求一起被记录，事后能复盘当时用的是哪一档阈值。
    #[serde(default)]
    pub sample_limits: SampleLimits,
}

impl Default for ProbeConfig {
    fn default() -> Self {
        Self::sample_default()
    }
}

impl ProbeConfig {
    /// 默认取样：自动（小表全量、大表按固定行数采样，D6）、全部列、不过滤。
    ///
    /// 默认档改成 `Auto` 的理由：用户点「洞察」时并不知道这张表多大，
    /// 「500 行」对 300 行的配置表是截断、对 500 万行的流水表是超出必要。
    pub fn sample_default() -> Self {
        Self {
            amount: ProbeAmount::Auto,
            sample_mode: ProbeSampleMode::Head,
            columns: ProbeColumns::All,
            filter: None,
            seed: None,
            fetch_budget_mb: None,
            sample_limits: SampleLimits::default(),
        }
    }

    /// 全量口径：不带 `LIMIT`、全部列（对应原 `full = true` 语义）。
    pub fn full() -> Self {
        Self {
            amount: ProbeAmount::Full,
            sample_mode: ProbeSampleMode::Head,
            columns: ProbeColumns::All,
            filter: None,
            seed: None,
            fetch_budget_mb: None,
            sample_limits: SampleLimits::default(),
        }
    }

    /// 本次取数实际用的传输预算（MB）：单次覆盖优先，其次 `fallback_mb`（来自设置）。
    pub fn effective_fetch_budget_mb(&self, fallback_mb: i64) -> i64 {
        self.fetch_budget_mb.unwrap_or(fallback_mb).max(1)
    }

    /// 盖上新阈值（宿主在发起取数前调用；`SampleLimits` 已做兜底夹取）。
    pub fn with_sample_limits(mut self, limits: SampleLimits) -> Self {
        self.sample_limits = limits;
        self
    }

    /// 是否全量（不带 `LIMIT`）。
    pub fn is_full(&self) -> bool {
        matches!(self.amount, ProbeAmount::Full)
    }

    /// 是否自动档（行数由引擎按真实行数判定，D6）。
    pub fn is_auto(&self) -> bool {
        matches!(self.amount, ProbeAmount::Auto)
    }

    /// 探查列集合里的列名（`All` 时为 `None`，表示「全部列」）。
    pub fn column_subset(&self) -> Option<&[String]> {
        match &self.columns {
            ProbeColumns::All => None,
            ProbeColumns::Subset(cols) => Some(cols),
        }
    }

    /// 过滤条件是否有效（非空）。
    pub fn has_filter(&self) -> bool {
        self.filter.as_deref().is_some_and(|f| !f.trim().is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_is_auto_all_columns() {
        let cfg = ProbeConfig::sample_default();
        assert_eq!(cfg.amount, ProbeAmount::Auto);
        assert!(cfg.is_auto());
        assert!(!cfg.is_full());
        assert_eq!(cfg.sample_mode, ProbeSampleMode::Head);
        assert_eq!(cfg.columns, ProbeColumns::All);
        assert_eq!(ProbeConfig::default(), cfg, "Default 与默认取样同义");
    }

    #[test]
    fn full_has_no_limit() {
        assert!(ProbeConfig::full().is_full());
        assert_eq!(ProbeConfig::full().amount, ProbeAmount::Full);
    }

    #[test]
    fn column_subset_and_filter_helpers() {
        let all = ProbeConfig::sample_default();
        assert!(all.column_subset().is_none());
        assert!(!all.has_filter());

        let subset = ProbeConfig {
            columns: ProbeColumns::Subset(vec!["a".into(), "b".into()]),
            ..all.clone()
        };
        assert_eq!(
            subset.column_subset(),
            Some(&["a".to_string(), "b".to_string()][..])
        );

        let filtered = ProbeConfig {
            filter: Some("  amount > 10  ".into()),
            ..all
        };
        assert!(filtered.has_filter());
        let blank = ProbeConfig {
            filter: Some("   ".into()),
            ..ProbeConfig::sample_default()
        };
        assert!(!blank.has_filter(), "空白过滤条件视为不过滤");
    }

    /// D6 进设置后：坏值按默认档兜底；正常值原样透传。
    #[test]
    fn sample_limits_fall_back_on_bad_values() {
        let d = SampleLimits::default();
        assert_eq!((d.full_max_rows, d.sample_rows), (50_000, 10_000));

        let custom = SampleLimits::from_settings(200_000, 20_000);
        assert_eq!(
            (custom.full_max_rows, custom.sample_rows),
            (200_000, 20_000)
        );

        let broken = SampleLimits::from_settings(0, -5);
        assert_eq!(broken, d, "0 / 负数按默认档兜底，不把取数卡死");

        let mut cfg = ProbeConfig::sample_default();
        cfg = cfg.with_sample_limits(custom);
        assert_eq!(cfg.sample_limits, custom);
    }

    /// D3：单次覆盖优先于设置默认；0 / 负数按 1 MB 兜底，不把取数卡死。
    #[test]
    fn fetch_budget_override_beats_fallback() {
        let mut cfg = ProbeConfig::sample_default();
        assert_eq!(cfg.effective_fetch_budget_mb(50), 50, "没覆盖就用设置值");

        cfg.fetch_budget_mb = Some(200);
        assert_eq!(cfg.effective_fetch_budget_mb(50), 200);

        cfg.fetch_budget_mb = Some(0);
        assert_eq!(cfg.effective_fetch_budget_mb(50), 1, "0 预算按 1 MB 兜底");
    }
}
