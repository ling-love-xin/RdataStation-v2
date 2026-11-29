//! 列统计域（`grid/` 第六块）：`ColumnStats` 口径（矩阵 / 原生列式两路）+ 分组计数
//! + 统计文本行。2026-10-29 拆分时自 [`crate::grid`] 顶层迁入。

use ::shared::FactColumnStats;
/// 【P2-3】一列的统计结果（数值字段只在列里有可解析的数值样本时才填）
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ColumnStats {
    /// 非 NULL 的行数
    pub count: usize,
    /// `NULL` 的行数（与渲染同一判定）
    pub nulls: usize,
    /// 数值样本的最小值
    pub min: Option<f64>,
    /// 数值样本的最大值
    pub max: Option<f64>,
    /// 数值样本之和
    pub sum: Option<f64>,
    /// 数值样本均值
    pub avg: Option<f64>,
}

/// 【P2-3】整列统计：遍历该列一次，`NULL`（与渲染同款判定）计空值，
/// 其余值能按 f64 解析的参与数值统计；文本 / 日期 / BLOB 只计非空数。
/// 纯函数（输入只有 rows），方便单测。
///
/// 【C8d2】**文本判据档**：拿不到真值时用。真值档见 [`column_stats_with`]。
pub fn column_stats(rows: &[Vec<String>], column: usize) -> ColumnStats {
    let values: Vec<String> = rows
        .iter()
        .map(|row| row.get(column).cloned().unwrap_or_default())
        .collect();
    column_stats_from_values(&values)
}

/// 【C8d2】整列统计（**真值档**）：`null_flags[index]` 给第 `index` 行该格是不是 NULL
/// （validity 位图）。字符串 `"NULL"` 在真值档里是一个值，计进 `count`、参与数值 / 文本比较。
pub fn column_stats_with(rows: &[Vec<String>], column: usize, null_flags: &[bool]) -> ColumnStats {
    let values: Vec<String> = rows
        .iter()
        .map(|row| row.get(column).cloned().unwrap_or_default())
        .collect();
    column_stats_from_values_with(&values, Some(null_flags))
}

/// 【P2-3】列级统计内核：输入已经是「一列取值」，不必再套二维矩阵。
/// delegate 的列级访问器（`column_stats_for`）与矩阵版 `column_stats` 共用这份口径。
pub fn column_stats_from_values(values: &[String]) -> ColumnStats {
    column_stats_from_values_with(values, None)
}

/// 【C8d2】列级统计内核（真值档）：`null_flags` 缺省 / 越界时退回文本判据
/// （[`shared::nulls::NullBits::is_null`] 同款回落：不知道就当旧口径）。
pub fn column_stats_from_values_with(
    values: &[String],
    null_flags: Option<&[bool]>,
) -> ColumnStats {
    let mut stats = ColumnStats::default();
    let mut min = f64::INFINITY;
    let mut max = f64::NEG_INFINITY;
    let mut sum = 0.0;
    let mut numeric = 0usize;
    for (index, cell) in values.iter().enumerate() {
        if is_null_at(null_flags, index, cell) {
            stats.nulls += 1;
            continue;
        }
        stats.count += 1;
        if let Ok(value) = cell.parse::<f64>() {
            min = min.min(value);
            max = max.max(value);
            sum += value;
            numeric += 1;
        }
    }
    stats.min = (numeric > 0).then_some(min);
    stats.max = (numeric > 0).then_some(max);
    stats.sum = (numeric > 0).then_some(sum);
    stats.avg = (numeric > 0).then_some(sum / numeric as f64);
    stats
}

/// 【C8d2】一格是不是 NULL：真值位图优先，没有 / 越界退回文本判据（`NULL_TEXT`）
fn is_null_at(null_flags: Option<&[bool]>, index: usize, cell: &str) -> bool {
    null_flags
        .and_then(|flags| flags.get(index).copied())
        .unwrap_or_else(|| cell == ::shared::NULL_TEXT)
}

/// 【B5】事实档列式统计 → 网格展示统计（字段一一对应；shared 不反向依赖本 crate，
/// 故在此做一次窄映射，不把 `FactColumnStats` 泄漏到渲染层）。
pub fn stats_from_fact(stats: FactColumnStats) -> ColumnStats {
    ColumnStats {
        count: stats.count,
        nulls: stats.nulls,
        min: stats.min,
        max: stats.max,
        sum: stats.sum,
        avg: stats.avg,
    }
}

/// 【分组】列级计数内核：输入已经是「一列取值」；保留首现顺序，`NULL` 独立成组。
pub fn group_by_values(values: &[String]) -> Vec<(String, usize)> {
    let mut groups: Vec<(String, usize)> = Vec::new();
    for value in values {
        if let Some((_, count)) = groups.iter_mut().find(|(v, _)| *v == *value) {
            *count += 1;
        } else {
            groups.push((value.clone(), 1));
        }
    }
    groups
}

/// 【R3 分组页】多列分组内核：一个键 = 各列取值的有序元组（`NULL` 独立成组，同
/// [`group_by_values`]）。保留首现顺序，排序由调用方决定（见 `panel/tabs.rs::arrange_groups`）。
pub fn group_by_tuples(rows: &[Vec<String>]) -> Vec<(Vec<String>, usize)> {
    let mut groups: Vec<(Vec<String>, usize)> = Vec::new();
    for key in rows {
        if let Some((_, count)) = groups.iter_mut().find(|(k, _)| *k == *key) {
            *count += 1;
        } else {
            groups.push((key.clone(), 1));
        }
    }
    groups
}

/// 【B5】数值分组键归一化：有限整数写成整数字面量（`2.0` → `"2"`），避免与 `2` 被拆成两组；
/// 非整数 / 超大整数用标准浮点文本。`NaN` / `Infinity` 不进入本路径（事实帧数值族不含它们）。
pub(crate) fn number_group_key(value: f64) -> String {
    if value.is_finite() && value.fract() == 0.0 && value.abs() < 9.0e18 {
        (value as i64).to_string()
    } else {
        value.to_string()
    }
}

/// 【P2-3】统计的展示行（一行一个键值；数值有则给，没有就不摆那一行）
pub fn stats_lines(stats: &ColumnStats) -> Vec<String> {
    let mut lines = vec![
        format!("值 {} 个", stats.count),
        format!("NULL {} 个", stats.nulls),
    ];
    let mut push_num = |label: &str, value: f64| {
        lines.push(format!("{label} {}", fmt_stat_num(value)));
    };
    if let Some(min) = stats.min {
        push_num("最小", min);
    }
    if let Some(max) = stats.max {
        push_num("最大", max);
    }
    if let Some(avg) = stats.avg {
        push_num("均值", avg);
    }
    if let Some(sum) = stats.sum {
        push_num("合计", sum);
    }
    lines
}

/// 统计数字的人读格式：固定 6 位小数截尾，去尾零（`1.500000` → `1.5`）
pub(crate) fn fmt_stat_num(value: f64) -> String {
    let mut text = format!("{value:.6}");
    while text.ends_with('0') {
        text.pop();
    }
    if text.ends_with('.') {
        text.pop();
    }
    text
}

/// 【R2 计算页】千分位格式化（对齐 DBeaver Calc 的 `DOUBLE_FORMAT` =
/// `###,###,###,###,###,##0.###`，见 `AggregateColumnsPanel.java:65-66`）：
/// 整数部分每 3 位插一个逗号，小数部分沿用 [`fmt_stat_num`] 的去尾零口径。
/// 纯字符串处理，超大值不溢出（不做浮点截断）。
pub fn fmt_grouped(value: f64) -> String {
    if !value.is_finite() {
        // NaN / ±Inf：DBeaver 走 `Object.toString()`，本仓沿用原样文本
        return fmt_stat_num(value);
    }
    let text = fmt_stat_num(value);
    let (sign, body) = match text.strip_prefix('-') {
        Some(rest) => ("-", rest.to_string()),
        None => ("", text),
    };
    let (int_part, frac) = match body.split_once('.') {
        Some((int, frac)) => (int.to_string(), Some(frac.to_string())),
        None => (body, None),
    };
    let mut grouped = String::with_capacity(int_part.len() + int_part.len() / 3);
    for (ix, ch) in int_part.chars().enumerate() {
        if ix > 0 && (int_part.chars().count() - ix) % 3 == 0 {
            grouped.push(',');
        }
        grouped.push(ch);
    }
    match frac {
        Some(frac) => format!("{sign}{grouped}.{frac}"),
        None => format!("{sign}{grouped}"),
    }
}

/// 【R2 计算页】字符串口径的极值：排除 `NULL` 后按**字典序**取最小 / 最大，
/// 供文本列在字符串口径下给出「最小值 / 最大值」（对齐 DBeaver
/// `aggregateAsStrings` 让 MIN/MAX 走字符串比较的语义）。
/// 纯函数（输入只有一列取值），与 [`column_stats_from_values`] 同一输入形态。
pub fn text_minmax(values: &[String]) -> (Option<String>, Option<String>) {
    text_minmax_with(values, None)
}

/// 【C8d2】文本极值（真值档）：字符串 `"NULL"` 是值，参与字典序比较；
/// 真 NULL 才排除（`null_flags` 缺省时退回文本判据）。
pub fn text_minmax_with(
    values: &[String],
    null_flags: Option<&[bool]>,
) -> (Option<String>, Option<String>) {
    let mut min: Option<&String> = None;
    let mut max: Option<&String> = None;
    for (index, cell) in values.iter().enumerate() {
        if is_null_at(null_flags, index, cell) {
            continue;
        }
        if min.map_or(true, |current| cell < current) {
            min = Some(cell);
        }
        if max.map_or(true, |current| cell > current) {
            max = Some(cell);
        }
    }
    (min.cloned(), max.cloned())
}

/// 【计算页·去重计数】非空值里**不同取值**的个数（DBeaver `FunctionCountDistinct`）。
///
/// 口径：`NULL` 不计入（与 COUNT 的非空口径一致，`COUNT(DISTINCT x)` 也不计 NULL）；
/// 按值文本判定相等——本仓拿到的已经是展示文本，`1` 与 `1.0` 会被当成两个值，
/// 这与「按文本去重」的字符串语义一致，登记在文档里。
pub fn distinct_count(values: &[String]) -> usize {
    distinct_count_with(values, None)
}

/// 【C8d2】去重计数（真值档）：`COUNT(DISTINCT x)` 只跳过真 NULL——
/// 字符串 `"NULL"` 是一个不同值（旧文本判据会把它算成空值，DISTINCT 少 1）。
pub fn distinct_count_with(values: &[String], null_flags: Option<&[bool]>) -> usize {
    let mut seen: Vec<&String> = Vec::new();
    for (index, cell) in values.iter().enumerate() {
        if is_null_at(null_flags, index, cell) {
            continue;
        }
        if !seen.iter().any(|existing| *existing == cell) {
            seen.push(cell);
        }
    }
    seen.len()
}

/// 【计算页·中位数】把可解析为 f64 的样本排序后取中间值（偶数个取中间两个的均值）；
/// 没有数值样本（或只有 `NULL`）→ `None`（界面显示 `—`，与 Avg/Sum 同款缺省）。
///
/// 与 [`column_stats_from_values`] 的数值判定**同一份解析**（`str::parse::<f64>`），
/// 避免两处对「什么算数字」给出不同答案。
pub fn median_of(values: &[String]) -> Option<f64> {
    median_of_with(values, None)
}

/// 【C8d2】中位数（真值档）：只跳过真 NULL；字符串 `"NULL"` 解析不成数字，
/// 本来也不进数值样本（区别只在 nulls 计数，不在 median）。
pub fn median_of_with(values: &[String], null_flags: Option<&[bool]>) -> Option<f64> {
    let mut numbers: Vec<f64> = values
        .iter()
        .enumerate()
        .filter(|(index, cell)| !is_null_at(null_flags, *index, cell))
        .filter_map(|(_, cell)| cell.parse::<f64>().ok())
        .collect();
    if numbers.is_empty() {
        return None;
    }
    numbers.sort_by(|left, right| left.partial_cmp(right).unwrap_or(std::cmp::Ordering::Equal));
    let len = numbers.len();
    Some(if len % 2 == 1 {
        numbers[len / 2]
    } else {
        (numbers[len / 2 - 1] + numbers[len / 2]) / 2.0
    })
}

/// 【计算页·众数】出现次数最多的非空值（DBeaver `FunctionMode`）。
///
/// 并列时取**首现更早**的那个（本仓拿到的行序即结果集顺序，天然稳定；
/// DBeaver 的 `FunctionMode` 实现未在本仓快照里，无法逐行对照，故取确定性口径）。
/// 全为 `NULL` → `None`（显示 `—`）。
pub fn mode_of(values: &[String]) -> Option<String> {
    mode_of_with(values, None)
}

/// 【C8d2】众数（真值档）：真 NULL 不是候选值；字符串 `"NULL"` 可以作为众数
/// （旧文本判据会把「一列全是 'NULL' 字符串」判成没有众数）。
///
/// 【C8g】按**逐行真值**计数，不再「先按文本分组、再拿该文本的首行猜整组是不是空」。
/// 旧写法 `values.iter().position(|cell| *cell == value)` 取首行当代表：一列里同时
/// 有真 NULL 与字符串 `'NULL'` 时二者互相冒充——
/// 首行是真 NULL → 字符串 `'NULL'` 被整体丢掉；首行是字符串 → 真 NULL 的计数被
/// 并进字符串组（`mode` 的 count 与 tie-break 都会跟着错）。逐行判空后按文本计数
/// 才是「同一个值」的准确口径，`None` 档仍回退文本判据（`"NULL"` 视为空）。
pub fn mode_of_with(values: &[String], null_flags: Option<&[bool]>) -> Option<String> {
    let mut counts: Vec<(String, usize)> = Vec::new();
    for (index, value) in values.iter().enumerate() {
        if is_null_at(null_flags, index, value) {
            continue;
        }
        match counts.iter_mut().find(|(seen, _)| seen == value) {
            Some((_, count)) => *count += 1,
            None => counts.push((value.clone(), 1)),
        }
    }
    // 严格大于才替换：并列时保留首现更早的那个（确定性口径）
    let mut best: Option<(String, usize)> = None;
    for (value, count) in counts {
        if best.as_ref().map_or(true, |(_, best_count)| count > *best_count) {
            best = Some((value, count));
        }
    }
    best.map(|(value, _)| value)
}
