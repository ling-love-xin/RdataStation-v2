//! 结果与单元格的形状换算：引擎 QueryResult → 编辑器 QueryData。

use super::*;

/// 网格里的一个字符串 → JSON 值（桥接给 DuckDB 用）
///
/// **NULL 由调用方给定**（validity 位图 / 真值决定）。字符串 `'NULL'` 桥接进 DuckDB
/// 必须是 `"NULL"` 字符串；否则本地分析 / 排序 / Parquet 导出的临时表里会多出一批
/// 「凭空 NULL」，count / distinct / 排序全部失真。
pub(crate) fn cell_json_with(cell: &str, is_null: bool) -> serde_json::Value {
    if is_null {
        serde_json::Value::Null
    } else {
        serde_json::Value::String(cell.to_string())
    }
}

/// DuckDB 回来的一个 JSON 值 → 网格里的字符串（与 `NULL` 字面量口径一致）
pub(crate) fn json_cell_text(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::Null => "NULL".to_string(),
        serde_json::Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

/// 引擎结果 → 编辑器数据（列 + 字符串化行；不读 `rows` 字段）
///
/// 【A3】同时构造事实帧候选（方案跳 1）：`batches` 非空才挂 `fact`；空批 / 形状不一致
/// → `None` 走显示矩阵降级档。渲染第一期不读 `fact`，分析 / 带类型导出在 A 阶段后消费。
pub(crate) fn to_data(result: &QueryResult, elapsed_ms: u64, truncated: bool) -> QueryData {
    let fact = FactFrame::from_query_result(result).map(Arc::new);
    QueryData {
        columns: column_names(result),
        // 【Q6】列类型：`QueryResult` 已由驱动/Arrow schema 填好（空 = 报不出，界面按无类型档渲染）
        column_types: result.column_types(),
        rows: result
            .to_rows()
            .iter()
            .map(|row| row.iter().map(cell_text).collect())
            .collect(),
        elapsed_ms,
        truncated,
        // B5：写语句的影响行数由驱动报（拿不到就是 `None`，不编造 0）
        affected_rows: result.affected_rows,
        // 非分段路径没有“下一段”可言；分段抓取由调用方按“拿没拿满”标
        has_more: false,
        // 【B14】下发筛选的“已去掉 LIMIT”之类提示由调用方另设
        notice: None,
        fact,
        // 【B4】源库直取回执不是分析产物：不带物化回执信号
        source_fact_table: None,
        source_fact_release: false,
        source_fact_set: 0,
        // 【C6e】审计徽标由真执行路径（拿到 `SqlExecuteResult` 的那些）另设；
        // 加速 / 联邦 / 跨进程往返不回源写审计 → 这里恒 `None`，不伪装成已记
        audit: None,
    }
}

/// 引擎结果 → 编辑器数据，附带**审计留痕徽标**（C6e）
///
/// 徽标文案只能来自引擎 `AuditMark::badge()`：这里只搬运，不判断口径
/// （"该不该有审计"是引擎的事，编辑器读数就是了）。
pub(crate) fn to_data_with_audit(
    result: &QueryResult,
    elapsed_ms: u64,
    truncated: bool,
    audit: Option<String>,
) -> QueryData {
    let mut data = to_data(result, elapsed_ms, truncated);
    data.audit = audit;
    data
}

/// 列名：优先驱动填的 `columns`，否则从 Arrow schema 取
///
/// 驱动并不保证填 `columns`（架构 §12 #22），所以这里要有兜底，否则网格会出现无名列。
pub(crate) fn column_names(result: &QueryResult) -> Vec<String> {
    if !result.columns.is_empty() {
        return result.columns.clone();
    }
    result
        .batches
        .first()
        .map(|batch| {
            batch
                .schema()
                .fields()
                .iter()
                .map(|field| field.name().to_string())
                .collect()
        })
        .unwrap_or_default()
}

/// 单元格文案
///
/// 直接走 `Value` 的 `Display`（`NULL` / 数字 / 文本都已定义好）。将来若要按类型区分
/// “NULL”与字符串 “NULL”（1b 的类型化网格），改这里一处并补测试。
pub(crate) fn cell_text(value: &Value) -> String {
    value.to_string()
}

/// 这份结果的逐格 NULL 真值（`QueryData` 的字符串矩阵已经把 NULL 与字符串 "NULL" 压成
/// 同一个文本，真值只剩驱动回执的 `batches` 里有）
///
/// 没有事实档（JSON 往返 / 手工构造）→ `Unknown`：那一路只能按文本判据，**不假装知道**。
pub(crate) fn null_bits_of(fact: Option<&FactFrame>) -> ::shared::NullBits {
    match fact {
        Some(fact) => fact.null_bits(),
        None => ::shared::NullBits::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::cell_json_with;
    use serde_json::json;

    /// 桥接判空只看真值：同样的文本 `NULL`，位图说不是空就必须是字符串
    #[test]
    fn cell_json_with_takes_null_from_the_truth_not_the_text() {
        assert_eq!(
            cell_json_with(::shared::NULL_TEXT, false),
            json!("NULL"),
            "字符串 'NULL' 桥接过去必须是文本，否则 DuckDB 里凭空多一个空值"
        );
        assert_eq!(cell_json_with(::shared::NULL_TEXT, true), json!(null));
        assert_eq!(cell_json_with("1", false), json!("1"));
        assert_eq!(cell_json_with("", false), json!(""), "空串也不是 NULL");
    }
}
