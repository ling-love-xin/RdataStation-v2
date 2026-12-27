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
    /// 行分隔符（`NEW_LINE`，值按**转义串**给，如 `\x1e`；生成 `E'\x1e'`）。
    /// `None` = 交给 DuckDB（`\n`）
    pub new_line: Option<String>,
    /// 文件首缀（`PREFIX`）：DuckDB 要求与 `SUFFIX` 同时给且 `HEADER false`，
    /// 不满足时**不生成**（由弹窗侧把两项一起禁用，这里只做兜底）
    pub prefix: Option<String>,
    /// 文件尾缀（`SUFFIX`），约束同 `PREFIX`
    pub suffix: Option<String>,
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
            new_line: None,
            prefix: None,
            suffix: None,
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
        // NEW_LINE 要写成 DuckDB 的转义字符串字面量（`E'\x1e'`），普通 `'...'` 里的 `\x1e`
        // 会变成四个字符的字面文本
        if let Some(new_line) = &self.new_line {
            parts.push(format!("NEW_LINE E{}", sql_text(new_line)));
        }
        // PREFIX / SUFFIX：DuckDB 硬要求成对 + 无表头，缺一个就整对不写（写半个必报错）
        if !self.header
            && let (Some(prefix), Some(suffix)) = (&self.prefix, &self.suffix)
        {
            parts.push(format!("PREFIX {}", sql_text(prefix)));
            parts.push(format!("SUFFIX {}", sql_text(suffix)));
        }
        parts
    }

    /// 是否全是默认值（弹窗据此决定要不要给「恢复默认」加重）
    pub fn is_default(&self) -> bool {
        self == &Self::default()
    }
}

/// Parquet 压缩算法（DuckDB 认这些名字，`lz4_raw` 与 `lz4` 是两个不同编码）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ParquetCompression {
    Uncompressed,
    #[default]
    Snappy,
    Gzip,
    Zstd,
    Brotli,
    Lz4,
    Lz4Raw,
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
            Self::Lz4Raw => "lz4_raw",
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

/// Parquet 时间戳的 `isAdjustedToUTC` 标志（`AUTO` = 带时区列 true、其余 false）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UtcAdjust {
    Auto,
    True,
    False,
}

impl UtcAdjust {
    pub fn as_sql(self) -> &'static str {
        match self {
            Self::Auto => "AUTO",
            Self::True => "TRUE",
            Self::False => "FALSE",
        }
    }

    pub fn label(self) -> &'static str {
        self.as_sql()
    }
}

/// Parquet 参数
///
/// 不用 `Eq`：误报率是 `f64`（`f64` 没有 `Eq`），「是否默认」按 `PartialEq` 判就够。
#[derive(Debug, Clone, PartialEq)]
pub struct ParquetOptions {
    pub compression: ParquetCompression,
    /// zstd 压缩级别 1..=22（`COMPRESSION_LEVEL`）；别的算法不传
    pub compression_level: Option<u8>,
    /// 每行组目标行数（`ROW_GROUP_SIZE`）；`None` = DuckDB 默认（122880）
    pub row_group_size: Option<u64>,
    /// 每行组目标字节数（`ROW_GROUP_SIZE_BYTES`，人可读串如 `2MB`）；
    /// DuckDB 只在 `preserve_insertion_order=false` 时才采用
    pub row_group_size_bytes: Option<String>,
    /// 每个文件的行组数上限，到量换文件（`ROW_GROUPS_PER_FILE`）
    pub row_groups_per_file: Option<u64>,
    /// 数据页目标未压缩大小（`DATA_PAGE_SIZE_LIMIT`，字节）
    pub data_page_size_limit: Option<u64>,
    /// 字典编码的最大不同值数（`DICTIONARY_SIZE_LIMIT`；`0` = 关闭字典编码，是真选项）
    pub dictionary_size_limit: Option<u64>,
    /// 是否写布隆过滤器（`WRITE_BLOOM_FILTER`；`None` = 不传，DuckDB 默认 true）
    pub write_bloom_filter: Option<bool>,
    /// 布隆过滤器目标误报率（`BLOOM_FILTER_FALSE_POSITIVE_RATIO`，默认 0.01）
    pub bloom_filter_false_positive_ratio: Option<f64>,
    /// 每列 `field_id`（`FIELD_IDS`）：值可以是 `auto` 或 struct 字面量 `{i: 42}`，
    /// 属**表达式**级参数，原样拼进选项表（用户自己写的导出语句，不做二次解析）
    pub field_ids: Option<String>,
    /// 文件脚注里的自定义键值（`KV_METADATA`）：struct 字面量 `{k: 'v'}`
    pub kv_metadata: Option<String>,
    /// 时间戳写成旧版 `INT96`（`WRITE_TIMESTAMP_AS_INT96`）
    pub write_timestamp_as_int96: bool,
    /// `isAdjustedToUTC` 标志（`TIMESTAMP_IS_ADJUSTED_TO_UTC`；`None` = 不传 = AUTO）
    pub timestamp_is_adjusted_to_utc: Option<UtcAdjust>,
    pub version: ParquetVersion,
}

impl Default for ParquetOptions {
    fn default() -> Self {
        Self {
            compression: ParquetCompression::Snappy,
            compression_level: None,
            row_group_size: None,
            row_group_size_bytes: None,
            row_groups_per_file: None,
            data_page_size_limit: None,
            dictionary_size_limit: None,
            write_bloom_filter: None,
            bloom_filter_false_positive_ratio: None,
            field_ids: None,
            kv_metadata: None,
            write_timestamp_as_int96: false,
            timestamp_is_adjusted_to_utc: None,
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
        if let Some(rows) = self.row_group_size
            && rows > 0
        {
            parts.push(format!("ROW_GROUP_SIZE {rows}"));
        }
        if let Some(bytes) = &self.row_group_size_bytes {
            let bytes = bytes.trim();
            if !bytes.is_empty() {
                // 人可读串（`2MB`）要带引号，纯数字带引号也能被 DuckDB 接受
                parts.push(format!("ROW_GROUP_SIZE_BYTES {}", sql_text(bytes)));
            }
        }
        if let Some(files) = self.row_groups_per_file
            && files > 0
        {
            parts.push(format!("ROW_GROUPS_PER_FILE {files}"));
        }
        if let Some(limit) = self.data_page_size_limit
            && limit > 0
        {
            parts.push(format!("DATA_PAGE_SIZE_LIMIT {limit}"));
        }
        // 0 有意义（关掉字典编码），不按「非零才写」处理
        if let Some(limit) = self.dictionary_size_limit {
            parts.push(format!("DICTIONARY_SIZE_LIMIT {limit}"));
        }
        if let Some(write) = self.write_bloom_filter {
            parts.push(format!("WRITE_BLOOM_FILTER {write}"));
        }
        if let Some(ratio) = self.bloom_filter_false_positive_ratio {
            // 0 / 1 之外的误报率没有意义，夹到 (0, 1)
            let ratio = ratio.clamp(f64::MIN_POSITIVE, 1.0);
            parts.push(format!("BLOOM_FILTER_FALSE_POSITIVE_RATIO {ratio}"));
        }
        if let Some(ids) = &self.field_ids {
            let ids = ids.trim();
            if !ids.is_empty() {
                parts.push(format!("FIELD_IDS {ids}"));
            }
        }
        if let Some(metadata) = &self.kv_metadata {
            let metadata = metadata.trim();
            if !metadata.is_empty() {
                parts.push(format!("KV_METADATA {metadata}"));
            }
        }
        if self.write_timestamp_as_int96 {
            parts.push("WRITE_TIMESTAMP_AS_INT96 true".to_string());
        }
        if let Some(adjust) = self.timestamp_is_adjusted_to_utc {
            parts.push(format!(
                "TIMESTAMP_IS_ADJUSTED_TO_UTC {}",
                sql_text(adjust.as_sql())
            ));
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

/// 目标已存在时的处理策略
///
/// `OVERWRITE_OR_IGNORE` / `OVERWRITE` / `APPEND` 三个开关语义重叠（同时开会写出
/// 自相矛盾的语句），这里做成**互斥枚举**：一次只可能落一个参数。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CollisionPolicy {
    /// 不传参：DuckDB 默认行为（同名文件直接覆盖，写临时文件再替换）
    #[default]
    Default,
    /// 写多文件时允许覆盖已存在的文件（`OVERWRITE_OR_IGNORE`）
    OverwriteOrIgnore,
    /// 清空目标目录内的所有现有文件（`OVERWRITE`，远程文件系统不支持）
    OverwriteAll,
    /// 文件名冲突时重新生成路径，绝不覆盖（`APPEND`）
    Append,
}

impl CollisionPolicy {
    pub fn label(self) -> &'static str {
        match self {
            Self::Default => "默认（覆盖同名文件）",
            Self::OverwriteOrIgnore => "允许覆盖已有文件",
            Self::OverwriteAll => "清空目标目录",
            Self::Append => "追加（自动改名）",
        }
    }
}

/// 通用参数：`COPY … TO` 里与格式无关的那一组
///
/// 默认全部「不传」——交给 DuckDB 自己的默认值，保证用户不动弹窗时导出的东西与今天一致。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CommonOptions {
    /// 分区列（`PARTITION_BY`）：非空即**写目录**（Hive 布局 `col=value/`）
    pub partition_by: Vec<String>,
    /// 分区目录表达式（`PARTITION_PATH`）：替换默认 `col=value` 布局，需 `partition_by` 非空
    pub partition_path: Option<String>,
    /// 是否把分区列也写进文件（`WRITE_PARTITION_COLUMNS`）
    pub write_partition_columns: bool,
    /// 每个线程各写一个文件（`PER_THREAD_OUTPUT`），会**写目录**
    pub per_thread_output: bool,
    /// 单文件大小上限，超了就换新文件（`FILE_SIZE_BYTES`，如 `1GB`），会**写目录**
    pub file_size_bytes: Option<String>,
    /// 多文件命名模式（`FILENAME_PATTERN`，支持 `{i}` / `{uuid}`）
    pub filename_pattern: Option<String>,
    /// 已存在文件的处理策略（互斥）
    pub collision: CollisionPolicy,
    /// 写前排序（`ORDER_BY`，表达式列表原文，如 `id DESC, name ASC`）
    pub order_by: Option<String>,
    /// 是否保留输入顺序（`PRESERVE_ORDER`；`None` = 不传，跟随 DuckDB 配置项）
    pub preserve_order: Option<bool>,
    /// 先写临时文件再替换（`USE_TMP_FILE`；`None` = 不传，DuckDB 默认 auto）
    pub use_tmp_file: Option<bool>,
    /// 生成文件的扩展名（`FILE_EXTENSION`；`None` = 跟随目标路径）
    pub file_extension: Option<String>,
}

/// 标识符加引号（分区列名可能带空格 / 保留字；内嵌双引号双写）
fn ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

impl CommonOptions {
    /// 这一组配置会不会写出「一个目录下的一批文件」而不是单个文件
    ///
    /// 路径选择器据此切「选文件 / 选目录」，两处口径必须同源，否则用户选了文件却被写成目录。
    pub fn writes_multiple_files(&self) -> bool {
        !self.partition_by.is_empty()
            || self.per_thread_output
            || self.file_size_bytes.is_some()
            || self.filename_pattern.is_some()
    }

    pub fn copy_fragment(&self) -> Vec<String> {
        let mut parts = Vec::new();
        // 分区列 / 路径：只有给了列才有意义
        if !self.partition_by.is_empty() {
            let columns = self
                .partition_by
                .iter()
                .map(|column| ident(column))
                .collect::<Vec<_>>()
                .join(", ");
            parts.push(format!("PARTITION_BY ({columns})"));
            if let Some(path) = &self.partition_path {
                let path = path.trim();
                if !path.is_empty() {
                    parts.push(format!("PARTITION_PATH {path}"));
                }
            }
            if self.write_partition_columns {
                parts.push("WRITE_PARTITION_COLUMNS true".to_string());
            }
        }
        if self.per_thread_output {
            parts.push("PER_THREAD_OUTPUT true".to_string());
        }
        if let Some(size) = &self.file_size_bytes {
            let size = size.trim();
            if !size.is_empty() {
                parts.push(format!("FILE_SIZE_BYTES {}", sql_text(size)));
            }
        }
        if let Some(pattern) = &self.filename_pattern {
            let pattern = pattern.trim();
            if !pattern.is_empty() {
                parts.push(format!("FILENAME_PATTERN {}", sql_text(pattern)));
            }
        }
        match self.collision {
            CollisionPolicy::Default => {}
            CollisionPolicy::OverwriteOrIgnore => {
                parts.push("OVERWRITE_OR_IGNORE true".to_string())
            }
            CollisionPolicy::OverwriteAll => parts.push("OVERWRITE true".to_string()),
            CollisionPolicy::Append => parts.push("APPEND true".to_string()),
        }
        if let Some(order_by) = &self.order_by {
            let order_by = order_by.trim();
            if !order_by.is_empty() {
                parts.push(format!("ORDER_BY ({order_by})"));
            }
        }
        if let Some(preserve) = self.preserve_order {
            parts.push(format!("PRESERVE_ORDER {preserve}"));
        }
        if let Some(tmp) = self.use_tmp_file {
            parts.push(format!("USE_TMP_FILE {tmp}"));
        }
        if let Some(extension) = &self.file_extension {
            let extension = extension.trim().trim_start_matches('.');
            if !extension.is_empty() {
                parts.push(format!("FILE_EXTENSION {}", sql_text(extension)));
            }
        }
        parts
    }

    pub fn is_default(&self) -> bool {
        self == &Self::default()
    }
}

/// 一次导出的完整参数：通用组 + 该格式专属组
///
/// 分两层是因为 `COPY` 的参数面本来就分两层：通用选项对所有格式都认，格式选项只有
/// 对应格式认（把 CSV 的 `DELIMITER` 传给 Parquet 会被报未知参数）。
#[derive(Debug, Clone, PartialEq)]
pub struct ExportSettings {
    pub format: ExportOptions,
    pub common: CommonOptions,
}

impl ExportSettings {
    /// 该格式的默认参数（弹窗初值）
    pub fn for_format(format: ExportFormat) -> Self {
        Self {
            format: ExportOptions::for_format(format),
            common: CommonOptions::default(),
        }
    }

    /// 这一档有没有可调参数（SQL 语句类没有，弹窗不出现）
    pub fn accepts_options(&self) -> bool {
        self.format.accepts_options()
    }

    /// 合并后的附加选项串（不含 `FORMAT`）；顺序无关，通用在前
    pub fn copy_fragment(&self) -> Vec<String> {
        let mut parts = self.common.copy_fragment();
        parts.extend(self.format.copy_fragment());
        parts
    }

    /// 是否全是默认值（弹窗据此决定「恢复默认」要不要加重）
    pub fn is_default(&self) -> bool {
        self.common.is_default() && self.format.is_default()
    }

    /// 是否会产出目录（多文件）
    ///
    /// Parquet 的 `ROW_GROUPS_PER_FILE` 也会切文件，它住格式组里，这里一并看
    pub fn writes_multiple_files(&self) -> bool {
        if self.common.writes_multiple_files() {
            return true;
        }
        matches!(
            &self.format,
            ExportOptions::Parquet(options) if options.row_groups_per_file.is_some()
        )
    }
}

/// 一次导出的参数集
///
/// `None` = 这一档没有文件参数（SQL 语句类），调用方不必分支判断"要不要弹窗"——
/// 用 [`Self::accepts_options`] 问。
#[derive(Debug, Clone, PartialEq)]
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
            ExportFormat::Insert | ExportFormat::SqlUpdates | ExportFormat::WhereClause => {
                Self::None
            }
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
        CollisionPolicy, CommonOptions, CsvOptions, ExportOptions, ExportSettings, JsonOptions,
        ParquetCompression, ParquetOptions, ParquetVersion, TextCompression, UtcAdjust,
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
        assert!(
            fragment.contains(&"COMPRESSION_LEVEL 22".to_string()),
            "越界要夹住"
        );
        assert!(fragment.contains(&"PARQUET_VERSION 'V2'".to_string()));
        assert!(
            !fragment
                .iter()
                .any(|part| part.starts_with("ROW_GROUP_SIZE")),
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

    /// CSV 的行分隔符要写成 `E'…'`；首尾缀必须成对且无表头才生成
    #[test]
    fn csv_new_line_and_prefix_need_their_partners() {
        let base = CsvOptions {
            new_line: Some("\\x1e".to_string()),
            ..CsvOptions::default()
        };
        assert!(
            base.copy_fragment()
                .contains(&"NEW_LINE E'\\x1e'".to_string()),
            "NEW_LINE 必须是转义串：{:?}",
            base.copy_fragment()
        );

        // 只给 PREFIX 不给 SUFFIX：整对不写（写半个 DuckDB 直接报错）
        let half = CsvOptions {
            prefix: Some("[".to_string()),
            ..CsvOptions::default()
        };
        assert!(
            !half
                .copy_fragment()
                .iter()
                .any(|part| part.starts_with("PREFIX")),
            "缺 SUFFIX 时不能只写 PREFIX"
        );

        // 有表头时也不写（DuckDB 要求 HEADER false）
        let with_header = CsvOptions {
            prefix: Some("[".to_string()),
            suffix: Some("]".to_string()),
            ..CsvOptions::default()
        };
        assert!(
            !with_header
                .copy_fragment()
                .iter()
                .any(|part| part.starts_with("PREFIX")),
            "HEADER true 时 PREFIX 无效，不该写"
        );

        let both = CsvOptions {
            header: false,
            prefix: Some("[".to_string()),
            suffix: Some("]".to_string()),
            ..CsvOptions::default()
        };
        let fragment = both.copy_fragment();
        assert!(fragment.contains(&"PREFIX '['".to_string()));
        assert!(fragment.contains(&"SUFFIX ']'".to_string()));
    }

    /// Parquet 长尾参数：0 值的字典上限是「关掉字典」要照写，其余 0 = 不写
    #[test]
    fn parquet_long_tail_options_are_all_wired() {
        let options = ParquetOptions {
            compression: ParquetCompression::Lz4Raw,
            row_group_size_bytes: Some("2MB".to_string()),
            row_groups_per_file: Some(8),
            data_page_size_limit: Some(0),
            dictionary_size_limit: Some(0),
            write_bloom_filter: Some(false),
            bloom_filter_false_positive_ratio: Some(0.0),
            field_ids: Some("{i: 42}".to_string()),
            kv_metadata: Some("{'k': 'v'}".to_string()),
            write_timestamp_as_int96: true,
            timestamp_is_adjusted_to_utc: Some(UtcAdjust::False),
            ..ParquetOptions::default()
        };
        let fragment = options.copy_fragment();
        assert!(fragment.contains(&"COMPRESSION 'lz4_raw'".to_string()));
        assert!(fragment.contains(&"ROW_GROUP_SIZE_BYTES '2MB'".to_string()));
        assert!(fragment.contains(&"ROW_GROUPS_PER_FILE 8".to_string()));
        assert!(
            !fragment
                .iter()
                .any(|p| p.starts_with("DATA_PAGE_SIZE_LIMIT")),
            "0 字节的数据页没有意义，不写"
        );
        assert!(
            fragment.contains(&"DICTIONARY_SIZE_LIMIT 0".to_string()),
            "字典上限 0 = 关闭字典编码，是有效取值"
        );
        assert!(fragment.contains(&"WRITE_BLOOM_FILTER false".to_string()));
        assert!(
            fragment
                .iter()
                .any(|p| p.starts_with("BLOOM_FILTER_FALSE_POSITIVE_RATIO")),
            "0 要夹到正数再写：{fragment:?}"
        );
        assert!(fragment.contains(&"FIELD_IDS {i: 42}".to_string()));
        assert!(fragment.contains(&"KV_METADATA {'k': 'v'}".to_string()));
        assert!(fragment.contains(&"WRITE_TIMESTAMP_AS_INT96 true".to_string()));
        assert!(fragment.contains(&"TIMESTAMP_IS_ADJUSTED_TO_UTC 'FALSE'".to_string()));
        assert!(!options.is_default());
    }

    /// 通用组：默认一个参数都不传；开了多文件开关才算「写目录」
    #[test]
    fn common_options_split_files_only_when_asked() {
        let mut common = CommonOptions::default();
        assert!(!common.writes_multiple_files());
        assert!(common.copy_fragment().is_empty(), "默认不该往语句里塞东西");

        common.partition_by = vec!["year".to_string(), "month".to_string()];
        common.partition_path = Some("'y=' || year".to_string());
        common.write_partition_columns = true;
        common.collision = CollisionPolicy::OverwriteOrIgnore;
        let fragment = common.copy_fragment();
        assert!(
            fragment.contains(&"PARTITION_BY (\"year\", \"month\")".to_string()),
            "分区列要加引号：{fragment:?}"
        );
        assert!(fragment.contains(&"PARTITION_PATH 'y=' || year".to_string()));
        assert!(fragment.contains(&"WRITE_PARTITION_COLUMNS true".to_string()));
        assert!(fragment.contains(&"OVERWRITE_OR_IGNORE true".to_string()));
        assert!(common.writes_multiple_files());
    }

    /// 冲突策略互斥：一次只可能出现一个
    #[test]
    fn collision_policy_is_exclusive() {
        for (policy, expected) in [
            (
                CollisionPolicy::OverwriteOrIgnore,
                "OVERWRITE_OR_IGNORE true",
            ),
            (CollisionPolicy::OverwriteAll, "OVERWRITE true"),
            (CollisionPolicy::Append, "APPEND true"),
        ] {
            let common = CommonOptions {
                collision: policy,
                ..CommonOptions::default()
            };
            let fragment = common.copy_fragment();
            assert_eq!(
                fragment,
                vec![expected.to_string()],
                "{} 只能出一个开关",
                policy.label()
            );
        }
        assert!(CommonOptions::default().copy_fragment().is_empty());
    }

    /// 设置 = 通用组 + 格式组；Parquet 的行组上限也算「多文件」
    #[test]
    fn settings_merge_common_and_format_fragments() {
        let mut settings = ExportSettings::for_format(ExportFormat::Parquet);
        assert!(settings.is_default());

        settings.common.per_thread_output = true;
        if let ExportOptions::Parquet(options) = &mut settings.format {
            options.compression = ParquetCompression::Zstd;
        }
        let fragment = settings.copy_fragment();
        assert!(fragment.contains(&"PER_THREAD_OUTPUT true".to_string()));
        assert!(fragment.contains(&"COMPRESSION 'zstd'".to_string()));
        assert!(settings.writes_multiple_files());
        assert!(!settings.is_default());

        let mut grouped = ExportSettings::for_format(ExportFormat::Parquet);
        if let ExportOptions::Parquet(options) = &mut grouped.format {
            options.row_groups_per_file = Some(4);
        }
        assert!(
            grouped.writes_multiple_files(),
            "ROW_GROUPS_PER_FILE 住格式组里，也要算作写目录"
        );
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
            assert!(
                !options.accepts_options(),
                "{} 不该弹参数窗",
                format.label()
            );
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
