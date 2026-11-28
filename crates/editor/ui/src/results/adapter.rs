// 责任: 结果集翻译——把宿主的 `QueryData`（字符串化行 + 驱动类型名）翻成 `model::result::TableData`，
// 并把耗时 / 影响行数 / 分段 / 提示这句"状态说明"单独拎出来。
//
// 边界：
//   - 只做形态翻译，不裁剪行数（截断由驱动给 `truncated`，本层如实转达）；
//   - `QueryData` 的 `NULL` 是字符串 "NULL" → 翻成 `CellValue::Null`（与空串区分）；
//   - 数字只在**往返一致**时转成 `Int`/`Float`（`"007"`、`"1.50"` 保持文本，避免显示被改写）；
//   - 行宽与列数不符属于上游 bug，返回错误而不是留给网格对齐。

use editor_model::result::{CellValue, Column, TableData, TableShapeError};

/// 宿主侧结果集（与旧 `crates/editor/src/exec/runner.rs` 的 `QueryData` 字段同口径）
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct QueryData {
    pub columns: Vec<String>,
    /// 驱动原始类型名；空向量 = 驱动报不出类型（无类型档）
    pub column_types: Vec<String>,
    /// 已字符串化；`NULL` 写作字面 "NULL"
    pub rows: Vec<Vec<String>>,
    pub elapsed_ms: u64,
    pub truncated: bool,
    pub affected_rows: Option<u32>,
    /// 这一段拿满了（可能还有下一段）
    pub has_more: bool,
    pub notice: Option<String>,
}

/// 翻译失败的原因
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdapterError {
    /// 一行宽与列数不符
    Shape(TableShapeError),
    /// 有行没列（空 `columns` 但 `rows` 非空）
    NoColumns { rows: usize },
}

impl AdapterError {
    pub fn message(&self) -> String {
        match self {
            AdapterError::Shape(err) => format!(
                "第 {} 行有 {} 列，表头是 {} 列",
                err.row + 1,
                err.got,
                err.expected
            ),
            AdapterError::NoColumns { rows } => format!("有 {rows} 行数据但没有列定义"),
        }
    }
}

/// 翻译结果：表 + 状态说明
#[derive(Debug, Clone, PartialEq)]
pub struct Adapted {
    pub data: TableData,
    pub elapsed_ms: u64,
    pub affected_rows: Option<u32>,
    pub has_more: bool,
    pub notice: Option<String>,
    /// 驱动报了类型（否则按无类型档渲染）
    pub types_known: bool,
}

impl Adapted {
    /// 状态栏一句话（`None` = 没什么要说的）
    pub fn note(&self) -> Option<String> {
        let mut parts: Vec<String> = Vec::new();
        if self.elapsed_ms > 0 {
            parts.push(format!("{} ms", self.elapsed_ms));
        }
        if let Some(rows) = self.affected_rows {
            parts.push(format!("影响 {rows} 行"));
        }
        if self.data.truncated() {
            parts.push("结果已截断".to_string());
        }
        if self.has_more {
            parts.push("还有下一段".to_string());
        }
        if let Some(notice) = &self.notice {
            let notice = notice.trim();
            if !notice.is_empty() {
                parts.push(notice.to_string());
            }
        }
        if parts.is_empty() {
            None
        } else {
            Some(parts.join(" · "))
        }
    }
}

/// 翻译
pub fn adapt(query: &QueryData) -> Result<Adapted, AdapterError> {
    if query.columns.is_empty() && !query.rows.is_empty() {
        return Err(AdapterError::NoColumns {
            rows: query.rows.len(),
        });
    }
    let types_known = !query.column_types.is_empty();
    let columns: Vec<Column> = query
        .columns
        .iter()
        .enumerate()
        .map(|(index, name)| {
            let type_name = query
                .column_types
                .get(index)
                .map(|value| value.as_str())
                .unwrap_or("");
            Column::new(name.clone(), type_name)
        })
        .collect();
    let rows: Vec<Vec<CellValue>> = query
        .rows
        .iter()
        .map(|row| row.iter().map(|text| value_of(text)).collect())
        .collect();
    let data = TableData::new(columns, rows, query.truncated).map_err(AdapterError::Shape)?;
    Ok(Adapted {
        data,
        elapsed_ms: query.elapsed_ms,
        affected_rows: query.affected_rows,
        has_more: query.has_more,
        notice: query.notice.clone(),
        types_known,
    })
}

/// 单个单元格：NULL 字面量 → `Null`；可往返的数字 → 数值；其余原样文本
pub fn value_of(text: &str) -> CellValue {
    if text == "NULL" {
        return CellValue::Null;
    }
    if let Ok(int) = text.parse::<i64>() {
        if int.to_string() == text {
            return CellValue::Int(int);
        }
    }
    if let Ok(float) = text.parse::<f64>() {
        if float.to_string() == text {
            return CellValue::Float(float);
        }
    }
    CellValue::Text(text.to_string())
}
