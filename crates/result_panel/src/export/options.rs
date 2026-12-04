//! 导出参数：DuckDB `COPY … TO` 的选项面（每格式一组可调项 + 选项串生成）
//!
//! 为什么单独一层：`COPY` 的参数不是装饰（分隔符 / 表头 / NULL 文本 / 引号 / 压缩 /
//! 行组大小 / JSON 是否数组），导出必须让用户改而不是写死；但这些参数只对**文件格式**
//! 有意义——SQL 语句类（INSERT / UPDATE / WHERE）没有"文件参数"，那几档是
//! [`ExportOptions::None`]。
//!
//! 口径：本模块只生成**附加选项**（不含 `FORMAT …`），`FORMAT` 由引擎侧的
//! `DuckDbExportFormat` 给——两处都写会出现 `FORMAT csv, FORMAT csv` 这种自相矛盾。
//!
//! 参考：DuckDB 2.0 `COPY` 语句（CSV：`DELIMITER` / `HEADER` / `QUOTE` / `ESCAPE` /
//! `NULLSTR` / `COMPRESSION` / `DATEFORMAT` / `TIMESTAMPFORMAT`；Parquet：`COMPRESSION` /
//! `COMPRESSION_LEVEL` / `ROW_GROUP_SIZE` / `PARQUET_VERSION`；JSON：`ARRAY` / `COMPRESSION`）。

use super::ExportFormat;

/// SQL 字符串字面量（单引号双写；DuckDB 字面量里反斜杠不是转义符，不要自作聪明加 `\\`）
fn sql_text(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

/// CSV / JSON 的压缩档（这两种格式共用同一组名字：`none` / `gzip` / `zstd`）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TextCompression {
    #[default]
    None,
    Gzip,
    Zstd,
}

impl TextCompression {
    pub fn as_sql(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Gzip => "gzip",
            Self::Zstd => "zstd",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::None => "不压缩",
            Self::Gzip => "gzip",
            Self::Zstd => "zstd",
        }
    }
}

/// CSV 参数
///
/// 默认值取**网格与旧编码器的口径**（逗号 / 有表头 / 双引号包引号 / 真 NULL 写裸空字段），
/// 用户不动任何一项时导出的文件与今天逐字节一致。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CsvOptions {
    /// 列分隔符（`DELIMITER`）
    pub delimiter: String,
    /// 是否写表头行
    pub header: bool,
    /// 引号字符（`QUOTE`）
    pub quote: String,
    /// 引号内转义字符（`ESCAPE`）
    pub escape: String,
    /// NULL 写成什么（`NULLSTR`；空串 = 裸空字段，与 `NULL` 字面值区分得开）
    pub null_string: String,
    pub compression: TextCompression,
    /// 日期格式（`DATEFORMAT`；`None` = 交给 DuckDB 默认）
    pub date_format: Option<String>,
    /// 时间戳格式（`TIMESTAMPFORMAT`；`None` = 交给 DuckDB 默认）
    pub timestamp_format: Option<String>,
}

impl Default for CsvOptions {
    fn default() -> Self {
        Self {
            delimiter: ",".to_string(),
            header: true,
            quote: "\"".to_string(),
            escape: "\"".to_string(),
            // 空串 = 真 NULL 写裸空字段：这是「NULL / 空串 / 字面 NULL」三分清的前提
            null_string: String::new(),
            compression: TextCompression::None,
            date_format: None,
            timestamp_format: None,
        }
    }
}

impl CsvOptions {
    pub fn copy_fragment(&self) -> Vec<String> {
        let mut parts = vec![
            format!("HEADER {}", self.header),
            format!("DELIMITER {}", sql_text(&self.delimiter)),
            format!("QUOTE {}", sql_text(&self.quote)),
            format!("ESCAPE {}", sql_text(&self.escape)),
            format!("NULLSTR {}", sql_text(&self.null_string)),
        ];
        if self.compression != TextCompression::None {
            parts.push(format!(
                "COMPRESSION {}",
                sql_text(self.compression.as_sql())
            ));
        }
        if let Some(format) = &self.date_format {
            parts.push(format!("DATEFORMAT {}", sql_text(format)));
        }
        if let Some(format) = &self.timestamp_format {
            parts.push(format!("TIMESTAMPFORMAT {}", sql_text(format)));
        }
        parts
    }

    /// 是否全是默认值（弹窗据此决定要不要给「恢复默认」加重）
    pub fn is_default(&self) -> bool {
        self == &Self::default()
    }
}

/// Parquet 压缩算法（DuckDB 认这些名字）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ParquetCompression {
    Uncompressed,
    #[default]
    Snappy,
    Gzip,
    Zstd,
    Brotli,
    Lz4,
}

impl ParquetCompression {
    pub fn as_sql(self) -> &'static str {
        match self {
            Self::Uncompressed => "uncompressed",
            Self::Snappy => "snappy",
            Self::Gzip => "gzip",
            Self::Zstd => "zstd",
            Self::Brotli => "brotli",
            Self::Lz4 => "lz4",
        }
    }

    pub fn label(self) -> &'static str {
        self.as_sql()
    }

    /// 只有 zstd 吃 `COMPRESSION_LEVEL`（其余算法传了也被 DuckDB 忽略，不如不传）
    pub fn supports_level(self) -> bool {
        self == Self::Zstd
    }
}

/// Parquet 版本（`PARQUET_VERSION`）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ParquetVersion {
    #[default]
    V1,
    V2,
}

impl ParquetVersion {
    pub fn as_sql(self) -> &'static str {
        match self {
            Self::V1 => "V1",
            Self::V2 => "V2",
        }
    }

    pub fn label(self) -> &'static str {
        self.as_sql()
    }
}

/// Parquet 参数
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParquetOptions {
    pub compression: ParquetCompression,
    /// zstd 压缩级别 1..=22（`COMPRESSION_LEVEL`）；别的算法不传
    pub compression_level: Option<u8>,
    /// 每行组目标行数（`ROW_GROUP_SIZE`）；`None` = DuckDB 默认（122880）
    pub row_group_size: Option<u64>,
    pub version: ParquetVersion,
}

impl Default for ParquetOptions {
    fn default() -> Self {
        Self {
            compression: ParquetCompression::Snappy,
            compression_level: None,
            row_group_size: None,
            version: ParquetVersion::V1,
        }
    }
}

impl ParquetOptions {
    pub fn copy_fragment(&self) -> Vec<String> {
        let mut parts = vec![
            format!("COMPRESSION {}", sql_text(self.compression.as_sql())),
            format!("PARQUET_VERSION {}", sql_text(self.version.as_sql())),
        ];
        if self.compression.supports_level() {
            // 越界的级别直接夹住：DuckDB 对 0 或 23 会报错，用户不该为一个滑块看到红字
            if let Some(level) = self.compression_level {
                parts.push(format!("COMPRESSION_LEVEL {}", level.clamp(1, 22)));
            }
        }
        if let Some(rows) = self.row_group_size {
            if rows > 0 {
                parts.push(format!("ROW_GROUP_SIZE {rows}"));
            }
        }
        parts
    }

    pub fn is_default(&self) -> bool {
        self == &Self::default()
    }
}

/// JSON 参数
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JsonOptions {
    /// `true` = 写成一个对象数组（`[{"a":1},…]`）；`false` = JSON Lines（每行一条）
    pub array: bool,
    pub compression: TextCompression,
    pub date_format: Option<String>,
    pub timestamp_format: Option<String>,
}

impl Default for JsonOptions {
    fn default() -> Self {
        Self {
            // 默认对象数组：与本仓既有 JSON 导出（以及「一次导出就是一个文档」的直觉）一致
            array: true,
            compression: TextCompression::None,
            date_format: None,
            timestamp_format: None,
        }
    }
}

impl JsonOptions {
    pub fn copy_fragment(&self) -> Vec<String> {
        let mut parts = vec![format!("ARRAY {}", self.array)];
        if self.compression != TextCompression::None {
            parts.push(format!(
                "COMPRESSION {}",
                sql_text(self.compression.as_sql())
            ));
        }
        if let Some(format) = &self.date_format {
            parts.push(format!("DATEFORMAT {}", sql_text(format)));
        }
        if let Some(format) = &self.timestamp_format {
            parts.push(format!("TIMESTAMPFORMAT {}", sql_text(format)));
        }
        parts
    }

    pub fn is_default(&self) -> bool {
        self == &Self::default()
    }
}

/// XLSX 参数（`excel` 扩展的写入选项面很小：只有表头）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XlsxOptions {
    pub header: bool,
}

impl Default for XlsxOptions {
    fn default() -> Self {
        Self { header: true }
    }
}

impl XlsxOptions {
    pub fn copy_fragment(&self) -> Vec<String> {
        vec![format!("HEADER {}", self.header)]
    }

    pub fn is_default(&self) -> bool {
        self == &Self::default()
    }
}

/// 一次导出的参数集
///
/// `None` = 这一档没有文件参数（SQL 语句类），调用方不必分支判断"要不要弹窗"——
/// 用 [`Self::accepts_options`] 问。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExportOptions {
    Csv(CsvOptions),
    Parquet(ParquetOptions),
    Json(JsonOptions),
    Xlsx(XlsxOptions),
    None,
}

impl ExportOptions {
    /// 该格式的默认参数（弹窗初值 / 用户没改过时的口径）
    pub fn for_format(format: ExportFormat) -> Self {
        match format {
            ExportFormat::Csv => Self::Csv(CsvOptions::default()),
            ExportFormat::Parquet => Self::Parquet(ParquetOptions::default()),
            ExportFormat::Json => Self::Json(JsonOptions::default()),
            ExportFormat::Xlsx => Self::Xlsx(XlsxOptions::default()),
            // SQL 语句类：没有文件参数
            ExportFormat::Insert
            | ExportFormat::SqlUpdates
            | ExportFormat::WhereClause => Self::None,
        }
    }

    /// 这一档有没有可调参数（弹窗只对 `true` 的格式出现）
    pub fn accepts_options(&self) -> bool {
        !matches!(self, Self::None)
    }

    /// 附加选项串（不含 `FORMAT`）
    pub fn copy_fragment(&self) -> Vec<String> {
        match self {
            Self::Csv(options) => options.copy_fragment(),
            Self::Parquet(options) => options.copy_fragment(),
            Self::Json(options) => options.copy_fragment(),
            Self::Xlsx(options) => options.copy_fragment(),
            Self::None => Vec::new(),
        }
    }

    pub fn is_default(&self) -> bool {
        match self {
            Self::Csv(options) => options.is_default(),
            Self::Parquet(options) => options.is_default(),
            Self::Json(options) => options.is_default(),
            Self::Xlsx(options) => options.is_default(),
            Self::None => true,
        }
    }
}

#[cfg(test)]
mod tests {
    // 安全模式：显式列举（避免与 gpui-kit 测试宏冲突）
    use super::{
        CsvOptions, ExportOptions, JsonOptions, ParquetCompression, ParquetOptions, ParquetVersion,
        TextCompression,
    };
    use crate::export::ExportFormat;

    /// 默认 CSV 不改变今天的文件口径：`DELIMITER ','` + 表头 + 裸空 NULL
    #[test]
    fn csv_defaults_keep_the_current_wire_format() {
        let fragment = CsvOptions::default().copy_fragment();
        assert_eq!(
            fragment,
            vec![
                "HEADER true".to_string(),
                "DELIMITER ','".to_string(),
                "QUOTE '\"'".to_string(),
                "ESCAPE '\"'".to_string(),
                "NULLSTR ''".to_string(),
            ],
            "默认参数必须是「不动就等于今天」的那一组"
        );
        assert!(CsvOptions::default().is_default());
    }

    /// 分隔符 / NULL 文本里的单引号要按 SQL 字面量转义，不能把语句写坏
    #[test]
    fn csv_quotes_sql_string_literals() {
        let options = CsvOptions {
            delimiter: ";".to_string(),
            null_string: "O'Brien".to_string(),
            compression: TextCompression::Gzip,
            date_format: Some("%Y/%m/%d".to_string()),
            ..CsvOptions::default()
        };
        let fragment = options.copy_fragment();
        assert!(fragment.contains(&"DELIMITER ';'".to_string()));
        assert!(
            fragment.contains(&"NULLSTR 'O''Brien'".to_string()),
            "单引号必须双写：{fragment:?}"
        );
        assert!(fragment.contains(&"COMPRESSION 'gzip'".to_string()));
        assert!(fragment.contains(&"DATEFORMAT '%Y/%m/%d'".to_string()));
        assert!(!options.is_default());
    }

    /// Parquet：压缩级别只跟 zstd 走，越界夹到 1..=22
    #[test]
    fn parquet_level_only_travels_with_zstd_and_is_clamped() {
        let snappy = ParquetOptions {
            compression_level: Some(9),
            ..ParquetOptions::default()
        };
        assert!(
            !snappy
                .copy_fragment()
                .iter()
                .any(|part| part.starts_with("COMPRESSION_LEVEL")),
            "snappy 不吃级别，传了就是噪音"
        );

        let zstd = ParquetOptions {
            compression: ParquetCompression::Zstd,
            compression_level: Some(99),
            row_group_size: Some(0),
            version: ParquetVersion::V2,
            ..ParquetOptions::default()
        };
        let fragment = zstd.copy_fragment();
        assert!(fragment.contains(&"COMPRESSION 'zstd'".to_string()));
        assert!(fragment.contains(&"COMPRESSION_LEVEL 22".to_string()), "越界要夹住");
        assert!(fragment.contains(&"PARQUET_VERSION 'V2'".to_string()));
        assert!(
            !fragment.iter().any(|part| part.starts_with("ROW_GROUP_SIZE")),
            "0 行一组没有意义，不写"
        );
    }

    /// JSON 默认写对象数组（与既有导出口径一致），可切 JSON Lines + 压缩
    #[test]
    fn json_defaults_to_an_array_and_can_become_lines() {
        assert_eq!(
            JsonOptions::default().copy_fragment(),
            vec!["ARRAY true".to_string()]
        );
        let lines = JsonOptions {
            array: false,
            compression: TextCompression::Zstd,
            ..JsonOptions::default()
        };
        let fragment = lines.copy_fragment();
        assert!(fragment.contains(&"ARRAY false".to_string()));
        assert!(fragment.contains(&"COMPRESSION 'zstd'".to_string()));
        assert!(!lines.is_default());
    }

    /// SQL 语句类没有文件参数：弹窗不该出现，选项串为空
    #[test]
    fn sql_text_formats_carry_no_file_options() {
        for format in [
            ExportFormat::Insert,
            ExportFormat::SqlUpdates,
            ExportFormat::WhereClause,
        ] {
            let options = ExportOptions::for_format(format);
            assert!(!options.accepts_options(), "{} 不该弹参数窗", format.label());
            assert!(options.copy_fragment().is_empty());
        }
        for format in [
            ExportFormat::Csv,
            ExportFormat::Parquet,
            ExportFormat::Json,
            ExportFormat::Xlsx,
        ] {
            let options = ExportOptions::for_format(format);
            assert!(options.accepts_options(), "{} 要弹参数窗", format.label());
            assert!(options.is_default(), "{} 初值必须是默认", format.label());
        }
    }
}
