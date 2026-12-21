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
    /// 「小」的阈值与大表采样行数在引擎侧判定（`persistence::AUTO_FULL_MAX_ROWS` /
    /// `AUTO_SAMPLE_ROWS`）：取数落库后引擎已知道真实行数，判定不花额外代价。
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
        }
    }

    /// 本次取数实际用的传输预算（MB）：单次覆盖优先，其次 `fallback_mb`（来自设置）。
    pub fn effective_fetch_budget_mb(&self, fallback_mb: i64) -> i64 {
        self.fetch_budget_mb.unwrap_or(fallback_mb).max(1)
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
