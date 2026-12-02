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
use std::sync::Arc;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// BLOB 内联上限（1 MiB/格，与 DBeaver 的 LOB 惰性口径一致）
///
/// 小于等于这个值的字节留在 `CellValue` 里（复制 / 另存 / 将来导出都能拿到真内容）；
/// 超过它只记长度，字节在驱动边界释放——避免一份结果集把几百 MiB 的 LOB 全驻在堆上。
pub const BLOB_INLINE_LIMIT: usize = 1024 * 1024;

/// 一个二进制单元格的引用：长度 +（可选）内联字节
///
/// 序列化仍按**长度**（与旧 `CellValue::Bytes(usize)` 的 wire 形态一致）：单元格过 IPC / JSON
/// 时不搬运最多 1 MiB 的字节，读回来的 `data` 是 `None`，但 `len` 对得上。
#[derive(Debug, Clone, PartialEq)]
pub struct BlobRef {
    len: usize,
    data: Option<Arc<[u8]>>,
}

impl BlobRef {
    /// 从驱动给的字节造一个：≤ [`BLOB_INLINE_LIMIT`] 保留内容，超出只记长度
    pub fn new(bytes: Vec<u8>) -> Self {
        let len = bytes.len();
        let data = if len <= BLOB_INLINE_LIMIT {
            Some(Arc::from(bytes))
        } else {
            None
        };
        Self { len, data }
    }

    /// 只有长度、没有内容（反序列化 / 测试夹具）
    pub fn from_len(len: usize) -> Self {
        Self { len, data: None }
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// 内联字节（有内容才返回；超出阈值的格是 `None`）
    pub fn inline(&self) -> Option<&[u8]> {
        self.data.as_deref()
    }

    /// 是不是"只记了长度、内容已丢"的那一档
    pub fn is_len_only(&self) -> bool {
        self.data.is_none()
    }

    /// 内联字节的十六进制文本（值查看器 hex 转储用；超阈值没有内容，返回空串）
    pub fn to_hex(&self) -> String {
        let Some(bytes) = self.inline() else {
            return String::new();
        };
        let mut text = String::with_capacity(bytes.len() * 2);
        for byte in bytes {
            use std::fmt::Write as _;
            let _ = write!(text, "{byte:02x}");
        }
        text
    }
}

impl Serialize for BlobRef {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_u64(self.len as u64)
    }
}

impl<'de> Deserialize<'de> for BlobRef {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        Ok(Self::from_len(usize::deserialize(deserializer)?))
    }
}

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
    /// 二进制（≤1 MiB 保留内容，超出只记长度；网格显示 `(N 字节)`）
    Bytes(BlobRef),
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
            Self::Bytes(blob) => {
                let len = blob.len();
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

    /// 二进制只报长度（网格显示口径），数值判定不含布尔与文本。
    #[test]
    fn bytes_report_length_and_numeric_excludes_text() {
        assert_eq!(CellValue::Bytes(BlobRef::from_len(2048)).as_text(), "(2048 字节)");
        assert!(CellValue::Int(1).is_numeric());
        assert!(!CellValue::Bool(true).is_numeric());
        assert!(!CellValue::Text("1".into()).is_numeric());
    }

    /// ≤1 MiB 保留真实字节，超过阈值只记长度；序列化只走长度（旧 wire 形态不变）。
    #[test]
    fn blob_ref_keeps_small_bytes_and_drops_large_ones() {
        let small = BlobRef::new(vec![1, 2, 3]);
        assert_eq!(small.len(), 3);
        assert_eq!(small.inline(), Some([1u8, 2, 3].as_slice()));
        assert_eq!(small.to_hex(), "010203");
        assert!(!small.is_len_only());

        let large = BlobRef::new(vec![7u8; BLOB_INLINE_LIMIT + 1]);
        assert_eq!(large.len(), BLOB_INLINE_LIMIT + 1);
        assert_eq!(large.inline(), None);
        assert!(large.is_len_only());
        assert_eq!(large.to_hex(), "", "没有内容就没有 hex 可显示");

        // wire 形态仍是长度数字，读回来只有长度
        let wire = serde_json::to_string(&CellValue::Bytes(small)).expect("序列化");
        assert_eq!(wire, r#"{"type":"bytes","value":3}"#);
        let back: CellValue = serde_json::from_str(&wire).expect("反序列化");
        assert_eq!(back, CellValue::Bytes(BlobRef::from_len(3)));
    }
}
