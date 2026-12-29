//! 每格「是不是 NULL」的真值（与显示文本分开携带）
//!
//! ## 为什么需要它
//!
//! 结果集的显示矩阵是 `Vec<Vec<String>>`（`QueryData.rows` / `ResultEntry.rows`），
//! NULL 在里面的形态就是字符串 [`NULL_TEXT`] = `"NULL"`。而驱动边界上的真值其实是
//! [`Value::Null`] 与 [`Value::Text("NULL")`] **两个不同的值**——`Value` 的 `Display`
//! 把它们都写成 `"NULL"`，于是下游只能靠「文本等于 "NULL"」去猜：
//!
//! - 渲染：`grid/cell.rs` 把 `text == "NULL"` 画成灰斜体的 NULL 占位；
//! - 导出：`export/encode.rs` 把 `text == "NULL"` 写成裸 `NULL` 关键字；
//! - 桥接 DuckDB：`editor/src/ports/editor_exec/convert.rs::cell_json` 把 `text == "NULL"`
//!   转成 JSON `null`。
//!
//! 于是库里真存着文本 `'NULL'` 时，三处全部给错：显示成 NULL、导出成 SQL 关键字
//! （重放会变成函数式 NULL 而不是字符串）、进 DuckDB 变成真 null。
//!
//! ## 两种档位（对应有没有真值来源）
//!
//! | 档位 | 来源 | `is_null` 的判据 |
//! |---|---|---|
//! | [`NullBits::Exact`] | 驱动回执的 Arrow `batches`（`FactFrame`） | 只读这一格的 validity 位 |
//! | [`NullBits::Unknown`] | JSON 往返 / 测试构造 / 插件回包（没有 validity 可读） | **退回**「文本 == `NULL`」，即今天的行为 |
//!
//! `Unknown` 是**退化档，不是"全是 NULL"也不是"都不是 NULL"**：它明确说"我不知道"，
//! 调用方因此拿到的是历史判据而不是编造出来的答案。
//!
//! ## 形状不变式
//!
//! `Exact` 的位图是**扁平的 `row * cols + col`**（不用 `Vec<Vec<bool>>`：一万行就会有
//! 一万个 `Vec` 头，白占内存）。行数 / 列数由位图长度与 `cols` 推出，**不与 `rows` 绑定**：
//! `is_null` 越界时**退回文本判据**（`rows` 被裁剪过、结果被追加过都能自洽），
//! 绝不 panic、也不猜成 true。

use std::sync::Arc;

use arrow::array::Array;

use crate::models::Value;

/// 显示矩阵里 NULL 的文本形态（**唯一**常量：渲染 / 导出 / 桥接都从这里取，别各写各的）
pub const NULL_TEXT: &str = "NULL";

/// 每格 NULL 真值
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum NullBits {
    /// 没有真值来源 → 退回「文本 == [`NULL_TEXT`]」（历史行为）
    #[default]
    Unknown,
    /// 逐格 validity 位（扁平、只读）
    Exact {
        /// 每行多少列（`bits.len()` 必须等于「行数 * cols」）
        cols: usize,
        /// `row * cols + col` 位置的位
        bits: Arc<[bool]>,
    },
}

impl NullBits {
    /// 从驱动回执的 Arrow 批次取真值
    ///
    /// 空批次列表 → [`NullBits::Unknown`]（没有可读的东西，别声称"都不是 NULL"）。
    /// 各批次的列数按**第一批**为准（与 `QueryResult::to_rows` 的行序/列序完全对齐：
    /// 那里也是按批次顺序、批次内列顺序展开）。
    pub fn from_batches(batches: &[arrow::array::RecordBatch]) -> Self {
        let Some(first) = batches.first() else {
            return Self::Unknown;
        };
        let cols = first.num_columns();
        let rows: usize = batches.iter().map(|batch| batch.num_rows()).sum();
        let mut bits = Vec::with_capacity(rows.saturating_mul(cols));
        for batch in batches {
            // 批次列数与第一批不一致时按第一批的列数截断 / 补（形状以第一批为准，
            // 与 `QueryResult::new` 的强制同 schema 一致；这里只防御，不制造新语义）
            for row in 0..batch.num_rows() {
                for col in 0..cols {
                    let is_null = batch
                        .columns()
                        .get(col)
                        .map(|column| column.is_null(row))
                        .unwrap_or(true);
                    bits.push(is_null);
                }
            }
        }
        Self::Exact {
            cols,
            bits: Arc::from(bits),
        }
    }

    /// 从值矩阵取真值（有 `Vec<Vec<Value>>` 的地方用它；与 `from_batches` 同口径）
    pub fn from_values(rows: &[Vec<Value>]) -> Self {
        let first = rows.first().map_or(0, |row| row.len());
        if rows.is_empty() {
            return Self::Unknown;
        }
        let mut bits = Vec::with_capacity(rows.len().saturating_mul(first));
        for row in rows {
            for col in 0..first {
                bits.push(matches!(row.get(col), Some(Value::Null)));
            }
        }
        Self::Exact {
            cols: first,
            bits: Arc::from(bits),
        }
    }

    /// 有没有真值（`false` = 退化档，判据回落到文本）
    pub fn is_exact(&self) -> bool {
        matches!(self, Self::Exact { .. })
    }

    /// 形状（`None` = 退化档；`Some((rows, cols))`）
    pub fn shape(&self) -> Option<(usize, usize)> {
        match self {
            Self::Unknown => None,
            Self::Exact { cols, bits } => {
                if *cols == 0 {
                    Some((0, 0))
                } else {
                    Some((bits.len() / cols, *cols))
                }
            }
        }
    }

    /// 列序置换：`perm[i]` = 新第 `i` 列原来在第几列（与 `rows` 同一套置换）
    ///
    /// 结果网格支持持久化列序（用户拖列序，存的是列名序，应用时把 `columns` / `rows`
    /// 一起重排）。位图的列维必须跟着重排，否则第 2 列的 NULL 会算到第 1 列头上。
    ///
    /// - `Unknown` → 原样 `Unknown`（没有真值就没有要搬的位）；
    /// - 置换长度与形状不符 / 下标越界 → `Unknown`（宁可退回文本判据，也不给一份错位的位图）；
    /// - 越界格子按「不是 NULL」补（行比列短的历史口径，这些格子的真值本来就不存在）。
    pub fn permute_columns(&self, perm: &[usize]) -> Self {
        let Self::Exact { cols, bits } = self else {
            return Self::Unknown;
        };
        if *cols == 0 || perm.len() != *cols {
            return Self::Unknown;
        }
        if perm.iter().any(|at| *at >= *cols) {
            return Self::Unknown;
        }
        let rows = bits.len() / cols;
        let mut out = Vec::with_capacity(bits.len());
        for row in 0..rows {
            let base = row * *cols;
            for at in perm {
                out.push(bits.get(base + *at).copied().unwrap_or(false));
            }
        }
        Self::Exact {
            cols: *cols,
            bits: Arc::from(out),
        }
    }

    /// 【C8e】按**行下标子集**重排位图：`row_ixs[i]` = 新第 `i` 行对应旧第几行
    /// （导出 / 桥接的行序常是筛选 / 删行后的子集，位图仍按整份结果行号索引）。
    ///
    /// - `Unknown` → `Unknown`；
    /// - 任一下标越界 → `Unknown`（宁退回文本判据，也不给一份错行位的位图）；
    /// - 空子集 → `Exact`（0 行）。
    pub fn gather_rows(&self, row_ixs: &[usize]) -> Self {
        let Self::Exact { cols, bits } = self else {
            return Self::Unknown;
        };
        if *cols == 0 {
            return if row_ixs.is_empty() {
                Self::Exact {
                    cols: 0,
                    bits: Arc::from(Vec::new()),
                }
            } else {
                Self::Unknown
            };
        }
        let rows = bits.len() / cols;
        let mut out = Vec::with_capacity(row_ixs.len() * *cols);
        for row in row_ixs {
            if *row >= rows {
                return Self::Unknown;
            }
            let base = *row * *cols;
            for col in 0..*cols {
                out.push(bits.get(base + col).copied().unwrap_or(false));
            }
        }
        Self::Exact {
            cols: *cols,
            bits: Arc::from(out),
        }
    }

    /// 第 `row` 行第 `col` 列是不是 NULL
    ///
    /// - `Exact` 且在形状内 → validity 位；
    /// - `Exact` 但越界 → 退回文本判据（裁剪 / 追加后仍自洽，且不 panic）；
    /// - `Unknown` → 文本判据（历史行为）。
    pub fn is_null(&self, row: usize, col: usize, text: &str) -> bool {
        let fallen_back = || text == NULL_TEXT;
        match self {
            Self::Unknown => fallen_back(),
            Self::Exact { cols, bits } => {
                if *cols == 0 || col >= *cols {
                    return fallen_back();
                }
                let index = row.saturating_mul(*cols).saturating_add(col);
                bits.get(index).copied().unwrap_or_else(fallen_back)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(value: &str) -> Value {
        Value::Text(value.to_string())
    }

    #[test]
    fn exact_bits_tell_a_real_null_apart_from_the_literal_text_null() {
        // 驱动里两格都是 NULL 文本形态，但一格是真 NULL、一格是字符串 "NULL"
        let rows = vec![vec![Value::Null, text(NULL_TEXT), Value::Int(1)]];
        let bits = NullBits::from_values(&rows);
        assert!(bits.is_exact(), "有值矩阵就要出真值档");
        assert_eq!(bits.shape(), Some((1, 3)));
        assert!(bits.is_null(0, 0, NULL_TEXT), "真 NULL");
        assert!(
            !bits.is_null(0, 1, NULL_TEXT),
            "字符串 \"NULL\" 不是 NULL——这正是靠文本判据会错的那一格"
        );
        assert!(!bits.is_null(0, 2, "1"));
    }

    #[test]
    fn unknown_falls_back_to_the_text_rule_instead_of_inventing_an_answer() {
        let bits = NullBits::Unknown;
        assert!(!bits.is_exact());
        assert_eq!(bits.shape(), None);
        // 退化档只能按历史判据：文本是 NULL 就当 NULL（这一步不伪装成真值）
        assert!(bits.is_null(0, 0, NULL_TEXT));
        assert!(!bits.is_null(0, 0, "abc"));
    }

    #[test]
    fn out_of_shape_lookups_fall_back_and_never_panic() {
        let bits = NullBits::from_values(&[vec![Value::Null, text("a")]]);
        // 行越界：位图里没有这一行 → 回文本，不越界取值、不 panic
        assert!(bits.is_null(9, 0, NULL_TEXT));
        assert!(!bits.is_null(9, 0, "abc"));
        // 列越界：同上
        assert!(bits.is_null(0, 7, NULL_TEXT));
        // 恰好落在形状内：读位（第 1 列是文本 a，不是 NULL）
        assert!(!bits.is_null(0, 1, NULL_TEXT));
    }

    #[test]
    fn batches_are_flattened_in_row_major_order_across_batches() {
        use arrow::array::StringArray;
        use arrow::datatypes::{DataType, Field, Schema};
        use std::sync::Arc as StdArc;

        let schema = StdArc::new(Schema::new(vec![
            Field::new("a", DataType::Utf8, true),
            Field::new("b", DataType::Utf8, true),
        ]));
        let batch1 = arrow::array::RecordBatch::try_new(
            schema.clone(),
            vec![
                StdArc::new(StringArray::from(vec![None, Some(NULL_TEXT)])),
                StdArc::new(StringArray::from(vec![Some("x"), Some("y")])),
            ],
        )
        .unwrap();
        let batch2 = arrow::array::RecordBatch::try_new(
            schema,
            vec![
                StdArc::new(StringArray::from(vec![Some("z")])),
                StdArc::new(StringArray::from(vec![None::<&str>])),
            ],
        )
        .unwrap();

        let bits = NullBits::from_batches(&[batch1, batch2]);
        assert_eq!(bits.shape(), Some((3, 2)));
        assert!(bits.is_null(0, 0, NULL_TEXT), "第 1 批第 1 行：Arrow null");
        assert!(
            !bits.is_null(1, 0, NULL_TEXT),
            "第 1 批第 2 行：字符串 \"NULL\"（Arrow 里有效位为 true）"
        );
        assert!(!bits.is_null(2, 0, "z"));
        assert!(bits.is_null(2, 1, NULL_TEXT), "第 2 批：Arrow null");
    }

    #[test]
    fn permute_columns_moves_the_bits_with_the_column_reorder() {
        // 两行三列：真 NULL 在 (0,0) 与 (1,2)
        let rows = vec![
            vec![Value::Null, text("a"), text("b")],
            vec![text("c"), text("d"), Value::Null],
        ];
        let bits = NullBits::from_values(&rows);
        // 把第 1、2 列换到前面（perm = 列名序应用后的新列 ← 旧列）
        let permuted = bits.permute_columns(&[1, 2, 0]);
        assert_eq!(permuted.shape(), Some((2, 3)));
        assert!(
            !permuted.is_null(0, 1, NULL_TEXT),
            "旧的第 2 列（文本 b）搬到新第 2 列，不是 NULL"
        );
        assert!(
            permuted.is_null(0, 2, NULL_TEXT),
            "旧的第 1 列（真 NULL）搬到新第 3 列"
        );
        // perm = [1,2,0]：新 0 ← 旧 1、新 1 ← 旧 2、新 2 ← 旧 0，所以第 2 行的 NULL 在新第 2 列
        assert!(
            permuted.is_null(1, 1, NULL_TEXT),
            "第 2 行的真 NULL 搬到新第 2 列"
        );
    }

    #[test]
    fn permute_refuses_bad_shapes_and_keeps_unknown_unknown() {
        let bits = NullBits::from_values(&[vec![Value::Null, text("a")]]);
        // 长度不符（少一列）/ 下标越界：一律 Unknown，不给错位的位图
        assert!(
            !bits.permute_columns(&[0]).is_exact(),
            "置换长度必须等于列数"
        );
        assert!(
            !bits.permute_columns(&[0, 5]).is_exact(),
            "下标越界就是坏置换"
        );
        // 退化档不会凭空变出真值
        assert!(!NullBits::Unknown.permute_columns(&[0, 1]).is_exact());
        // 恒等置换：真值原样
        let same = bits.permute_columns(&[0, 1]);
        assert!(same.is_exact());
        assert!(same.is_null(0, 0, NULL_TEXT));
        assert!(!same.is_null(0, 1, NULL_TEXT));
    }

    #[test]
    fn gather_rows_picks_the_subset_bits_by_row_index() {
        // 三行两列，真 NULL 在 (0,1) 与 (2,0)
        let rows = vec![
            vec![text("a"), Value::Null],
            vec![text("b"), text("c")],
            vec![Value::Null, text("d")],
        ];
        let bits = NullBits::from_values(&rows);
        // 导出序列只取第 3、1 行（筛选 / 排序后的子集，位序≠原行号）
        let picked = bits.gather_rows(&[2, 0]);
        assert_eq!(picked.shape(), Some((2, 2)));
        assert!(
            picked.is_null(0, 0, NULL_TEXT),
            "新第 1 行 = 旧第 3 行，第 1 列是 NULL"
        );
        assert!(!picked.is_null(0, 1, NULL_TEXT), "旧第 3 行第 2 列是文本 d");
        assert!(!picked.is_null(1, 0, NULL_TEXT), "旧第 1 行第 1 列是文本 a");
        assert!(picked.is_null(1, 1, NULL_TEXT), "旧第 1 行第 2 列是真 NULL");
        // 越界 / 退化档：不猜，退回文本判据
        assert!(!bits.gather_rows(&[0, 9]).is_exact(), "下标越界就是坏子集");
        assert!(!NullBits::Unknown.gather_rows(&[0]).is_exact());
        assert!(NullBits::Unknown.gather_rows(&[0]).is_null(0, 0, NULL_TEXT));
    }
}
