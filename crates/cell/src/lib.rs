//! 单元格值的**唯一类型定义**（`CellValue`）。
//!
//! 为什么单独成一个 crate：这个类型两侧都要用，而两侧的依赖方向是硬约束——
//!
//! - `editor_model`（编辑器契约层）**零依赖**，不能引 `shared`（`shared` 拖着 duckdb / rusqlite / aes-gcm）；
//! - `result_panel`（结果域）**不得反向依赖编辑器**（`Cargo.toml` 头注释写死）。
//!
//! 之前它只住在 `editor_model`，结果面板要拿同一份数据只能先降成 `String`，于是同一格的
//! 显示口径被抄成两份（还各自演化）。放进这个只依赖 `serde` 的小 crate 后，两边共用**同一个**
//! 枚举与**同一套**格式化规则；`editor_model::result::CellValue` 继续以 `pub use` 暴露，公开面不变。
//!
//! 口径（与 `shared::NULL_TEXT` 一致，但这里不引 `shared`）：NULL 的显示文本是字面 `NULL`，
//! 与「内容就是 NULL 四个字母的字符串」在类型上是两个变体，永远分得开。

use std::fmt::Write as _;

use serde::{Deserialize, Serialize};

/// 一个单元格的显示值
///
/// 保留变体而不是统一成 `String`：网格靠变体决定对齐、NULL 的灰显与"这一列是不是数字"，
/// 导出（CSV / 剪贴板）靠变体决定要不要加引号。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum CellValue {
    /// 数据库 NULL（**与空串不同**：导出时是空字段，网格里是灰字）
    Null,
    /// 整数
    Int(i64),
    /// 浮点
    Float(f64),
    /// 布尔
    Bool(bool),
    /// 文本
    Text(String),
    /// 二进制（只记长度，内容留在驱动侧；网格显示 `(N 字节)`）
    Bytes(usize),
}

/// NULL 的显示文本（与 `shared::NULL_TEXT` 同值；本 crate 不引 `shared`，故本地定义一份常量）
pub const NULL_TEXT: &str = "NULL";

impl CellValue {
    /// 复制 / 导出口径的文本（**NULL 是空串**：CSV 的空字段、剪贴板里不写字面 NULL）
    ///
    /// 这条是既有公开契约（`result_envelope` / `public_surface` 两条测试逐字钉着），
    /// 不要为了「顺手统一」把它改成字面 `NULL` —— 网格要的是另一套口径，见 [`Self::as_grid_text`]。
    pub fn as_text(&self) -> String {
        match self {
            Self::Null => String::new(),
            Self::Int(value) => value.to_string(),
            Self::Float(value) => format_float(*value),
            Self::Bool(value) => {
                if *value {
                    "true".to_string()
                } else {
                    "false".to_string()
                }
            }
            Self::Text(text) => text.clone(),
            Self::Bytes(len) => {
                let mut out = String::with_capacity(16);
                let _ = write!(out, "({len} 字节)");
                out
            }
        }
    }

    /// 网格 / 结果条目口径的文本（**NULL 落字面 `NULL`**：网格把它灰显，`is_null` 才是真值）
    ///
    /// 与 [`Self::as_text`] 的差别只有 NULL 一格；两个口径各自有名字，调用方选错会立刻看出来。
    pub fn as_grid_text(&self) -> String {
        match self {
            Self::Null => NULL_TEXT.to_string(),
            other => other.as_text(),
        }
    }

    /// 数值（网格右对齐的依据）：NULL 与文本都返回 `None`
    pub fn is_numeric(&self) -> bool {
        matches!(self, Self::Int(_) | Self::Float(_))
    }

    pub fn is_null(&self) -> bool {
        matches!(self, Self::Null)
    }

    /// 编辑框里的初值：NULL 返回 `None`（**空串是 `Some("")`**，两者不能同形），其余走显示口径
    pub fn as_edit_value(&self) -> Option<String> {
        match self {
            Self::Null => None,
            other => Some(other.as_text()),
        }
    }
}

/// 浮点显示：`1.0` 不该显示成 `1`（与数据库客户端一致），`NaN` / `inf` 原样
fn format_float(value: f64) -> String {
    if value.is_finite() && value.fract() == 0.0 && value.abs() < 1e15 {
        format!("{value:.1}")
    } else {
        value.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// NULL 与「内容就是 NULL」的文本必须是两个变体、两个编辑初值，且两套文本口径各自正确。
    #[test]
    fn null_and_the_literal_null_text_are_different_cells() {
        // 复制/导出口径：NULL 是空字段，字面 "NULL" 原样输出
        assert_eq!(CellValue::Null.as_text(), "");
        assert_eq!(CellValue::Text("NULL".into()).as_text(), "NULL");
        // 网格口径：NULL 落字面（灰显靠 `is_null`，不靠文本）
        assert_eq!(CellValue::Null.as_grid_text(), NULL_TEXT);
        assert_eq!(CellValue::Text("NULL".into()).as_grid_text(), "NULL");
        // 编辑初值：NULL 是 None，空串是 Some("")
        assert_eq!(CellValue::Null.as_edit_value(), None);
        assert_eq!(
            CellValue::Text("NULL".into()).as_edit_value().as_deref(),
            Some("NULL")
        );
        assert_eq!(CellValue::Text(String::new()).as_edit_value().as_deref(), Some(""));
    }

    /// 浮点整值带 `.0`（`1.0` 不显示成 `1`），非整值原样。
    #[test]
    fn float_display_keeps_the_decimal_point() {
        assert_eq!(CellValue::Float(1.0).as_text(), "1.0");
        assert_eq!(CellValue::Float(1.25).as_text(), "1.25");
        assert_eq!(CellValue::Float(f64::INFINITY).as_text(), "inf");
    }

    /// 二进制只报长度（内容在驱动侧），数值判定不含布尔与文本。
    #[test]
    fn bytes_report_length_and_numeric_excludes_text() {
        assert_eq!(CellValue::Bytes(2048).as_text(), "(2048 字节)");
        assert!(CellValue::Int(1).is_numeric());
        assert!(!CellValue::Bool(true).is_numeric());
        assert!(!CellValue::Text("1".into()).is_numeric());
    }
}
