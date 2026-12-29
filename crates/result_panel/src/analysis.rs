//! 当前结果集进入分析引擎时的桥接数据模型。
//!
//! 这里只负责从结果条目提取写入本地 DuckDB 所需的列、类型、行和 NULL 位图；
//! 不负责全量续取、命名确认、任务调度或分析结果页落位。

use crate::store::ResultEntry;

/// 把当前已加载行写入命名分析表所需的数据。
#[derive(Debug, Clone)]
pub struct AnalysisRequest {
    /// 列名。
    pub columns: Vec<String>,
    /// 驱动上报的类型名；`None` 表示没有可用类型。
    pub column_types: Vec<Option<String>>,
    /// 与结果条目共享页的 typed 行集。
    pub rows: crate::store::Rows,
    /// 与 [`Self::rows`] 同形的 NULL 真值位图。
    pub nulls: shared::NullBits,
}

/// 从结果条目提取当前内存行的写入请求。
///
/// 源库仍有后续分段时，调用方应优先走全量续取内核；只有已经完整位于本地的结果
/// 才使用这里的内存行桥接。
pub fn request_for(entry: &ResultEntry) -> Result<AnalysisRequest, shared::error::CoreError> {
    Ok(AnalysisRequest {
        columns: entry.columns.clone(),
        column_types: entry
            .column_types
            .iter()
            .map(|ty| ty.as_ref().map(|ty| ty.name.clone()))
            .collect(),
        rows: entry.materialized_rows()?,
        nulls: entry.nulls.clone(),
    })
}

#[cfg(test)]
mod tests {
    use super::request_for;
    use crate::store::ResultEntry;
    use workbench_shell::model::DocumentId;

    fn entry(columns: &[&str], rows: &[&[&str]]) -> ResultEntry {
        ResultEntry::success(
            DocumentId::new("doc"),
            "select * from t".to_string(),
            12,
            false,
            columns.iter().map(|c| c.to_string()).collect(),
            rows.iter()
                .map(|row| row.iter().map(|v| v.to_string()).collect())
                .collect(),
        )
    }

    #[test]
    fn request_carries_the_null_bitmap_from_the_entry() {
        let entry = entry(&["v"], &[&["NULL"], &["NULL"]]).with_nulls(shared::NullBits::Exact {
            cols: 1,
            bits: std::sync::Arc::from(vec![false, true]),
        });

        let request = request_for(&entry).expect("内存档读行不会失败");

        assert_eq!(request.nulls.shape(), Some((2, 1)));
        assert_eq!(request.rows.len(), 2);
        assert_eq!(request.rows.revision(), entry.source().revision());
        assert!(!request.nulls.is_null(0, 0, "NULL"));
        assert!(request.nulls.is_null(1, 0, "NULL"));
    }

    #[test]
    fn request_carries_the_declared_column_types() {
        let entry = entry(&["amount", "day", "tag"], &[&["1", "2026-12-22", "a"]])
            .with_column_types(&[
                "numeric(38,10)".to_string(),
                "date".to_string(),
                String::new(),
            ]);

        let request = request_for(&entry).expect("内存档读行不会失败");

        assert_eq!(
            request.column_types,
            vec![
                Some("numeric(38,10)".to_string()),
                Some("date".to_string()),
                None
            ]
        );
    }

    #[test]
    fn request_keeps_all_loaded_rows() {
        let rows: Vec<Vec<String>> = (0..120_000).map(|i| vec![i.to_string()]).collect();
        let total = rows.len();
        let entry = ResultEntry::success(
            DocumentId::new("doc"),
            "select * from big".to_string(),
            1,
            false,
            vec!["id".to_string()],
            rows,
        );

        let request = request_for(&entry).expect("内存档读行不会失败");

        assert_eq!(request.rows.len(), total);
    }
}
