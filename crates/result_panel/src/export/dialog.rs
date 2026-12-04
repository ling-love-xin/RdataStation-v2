//! 导出参数弹窗的**规则层**：参数归属、依赖禁用、校验、语句预览。
//!
//! 为什么单独一层：弹窗最容易错的三件事都不在「画控件」上——
//! 1. 切页签时**另一档已经改过的值不能丢**（用户会在 CSV 与 Parquet 之间来回比参数）；
//! 2. 一组参数**只在满足前提时才有意义**（`COMPRESSION_LEVEL` 只跟 zstd、
//!    `PREFIX`/`SUFFIX` 要求无表头、`PARTITION_*` 要求先给分区列）；
//! 3. 确认前要能**回绝明显写不出东西的组合**（没路径、扩展名与格式不符、分隔符为空）。
//!
//! 这三件事写成纯逻辑就能逐条断言；UI 只负责把
//! [`ExportDialog::compression_level_enabled`] 这类判定接到控件的 `disabled` 上。
//!
//! 与 [`ExportSettings`] 的分工：那个结构是**一次导出的事实**（提交给写盘链路的东西），
//! 本模块是**编辑过程中的草稿**——四档格式各留一份，切换页签只换「当前看哪一份」。

use std::fmt;
use std::path::{Path, PathBuf};

use super::formats::ExportFormat;
use super::options::{
    CommonOptions, CsvOptions, ExportOptions, ExportSettings, JsonOptions, ParquetCompression,
    ParquetOptions, XlsxOptions,
};

/// 弹窗里能出现的格式：有文件参数的那四档（SQL 语句类没有 `COPY` 选项，不弹参数窗）
pub const DIALOG_FORMATS: [ExportFormat; 4] = [
    ExportFormat::Csv,
    ExportFormat::Parquet,
    ExportFormat::Json,
    ExportFormat::Xlsx,
];

/// 目标路径要按「文件」还是「目录」来选
///
/// 与 [`ExportSettings::writes_multiple_files`] 是同一个判断：一旦会写出一批文件
/// （分区 / 每线程一个 / 按大小切 / 指定命名模式 / 行组上限分文件），保存对话框就得选目录。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathKind {
    File,
    Directory,
}

/// 确认前拦下的问题（每条都能直接说给用户听）
#[derive(Debug, Clone, PartialEq)]
pub enum ExportDialogError {
    /// 还没选保存位置
    NoPath,
    /// 路径扩展名与当前格式对不上（目录形态不查这一条）
    ExtensionMismatch { expected: &'static str, found: String },
    /// 列分隔符为空：`DELIMITER ''` 在 DuckDB 里直接报错
    EmptyDelimiter,
    /// 分区列里混进了空列名
    EmptyPartitionColumn,
}

impl ExportDialogError {
    /// 通知条 / 对话框内联提示用的文案
    pub fn message(&self) -> String {
        match self {
            Self::NoPath => "还没选保存位置".to_string(),
            Self::ExtensionMismatch { expected, found } => format!(
                "文件扩展名与格式不符：当前是 {expected}，路径是 .{found}（换格式页签或改文件名）"
            ),
            Self::EmptyDelimiter => "列分隔符不能为空".to_string(),
            Self::EmptyPartitionColumn => "分区列里有空列名".to_string(),
        }
    }
}

impl fmt::Display for ExportDialogError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message())
    }
}

/// 一次导出编辑的完整草稿
///
/// 四档格式各存一份：切页签不重置、不互相污染；`common` 是跨格式共用的那一组，
/// 切页签时原样保留（用户设的分区列不该因为换了个格式就没了）。
#[derive(Debug, Clone, PartialEq)]
pub struct ExportDialog {
    format: ExportFormat,
    csv: CsvOptions,
    parquet: ParquetOptions,
    json: JsonOptions,
    xlsx: XlsxOptions,
    common: CommonOptions,
    /// 「更多参数」是否展开（纯 UI 状态，放这里是为了切页签时保持展开）
    show_more: bool,
    path: Option<PathBuf>,
}

impl ExportDialog {
    /// 以某档格式的默认参数开局
    ///
    /// 只接受 [`DIALOG_FORMATS`]；传 SQL 语句档说明调用方判断错了（那几档没有文件参数），
    /// 这里退回 CSV 而不是 panic——弹窗被误调起来时用户还能正常导出。
    pub fn new(format: ExportFormat) -> Self {
        let format = if DIALOG_FORMATS.contains(&format) {
            format
        } else {
            ExportFormat::Csv
        };
        Self {
            format,
            csv: CsvOptions::default(),
            parquet: ParquetOptions::default(),
            json: JsonOptions::default(),
            xlsx: XlsxOptions::default(),
            common: CommonOptions::default(),
            show_more: false,
            path: None,
        }
    }

    pub fn format(&self) -> ExportFormat {
        self.format
    }

    /// 切页签：只换「当前看哪一份」，四档的草稿都留着
    ///
    /// 返回 `false` = 这一档没有文件参数，页签不该出现（调用方据此不切）。
    pub fn set_format(&mut self, format: ExportFormat) -> bool {
        if !DIALOG_FORMATS.contains(&format) {
            return false;
        }
        self.format = format;
        true
    }

    pub fn show_more(&self) -> bool {
        self.show_more
    }

    pub fn set_show_more(&mut self, show_more: bool) {
        self.show_more = show_more;
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    pub fn set_path(&mut self, path: Option<PathBuf>) {
        self.path = path;
    }

    /// 当前格式的选项（装配用；UI 渲染请直接用 `csv()` / `parquet()` 这些借用访问器，
    /// 不必每帧 clone 一份）
    pub fn current(&self) -> ExportOptions {
        match self.format {
            ExportFormat::Csv => ExportOptions::Csv(self.csv.clone()),
            ExportFormat::Parquet => ExportOptions::Parquet(self.parquet.clone()),
            ExportFormat::Json => ExportOptions::Json(self.json.clone()),
            ExportFormat::Xlsx => ExportOptions::Xlsx(self.xlsx.clone()),
            // `new` / `set_format` 已挡住这几档
            ExportFormat::Insert | ExportFormat::SqlUpdates | ExportFormat::WhereClause => {
                ExportOptions::None
            }
        }
    }

    // —— 各档的可变访问：UI 控件直接改草稿 ——

    pub fn csv_mut(&mut self) -> &mut CsvOptions {
        &mut self.csv
    }

    pub fn parquet_mut(&mut self) -> &mut ParquetOptions {
        &mut self.parquet
    }

    pub fn json_mut(&mut self) -> &mut JsonOptions {
        &mut self.json
    }

    pub fn xlsx_mut(&mut self) -> &mut XlsxOptions {
        &mut self.xlsx
    }

    pub fn common_mut(&mut self) -> &mut CommonOptions {
        &mut self.common
    }

    pub fn csv(&self) -> &CsvOptions {
        &self.csv
    }

    pub fn parquet(&self) -> &ParquetOptions {
        &self.parquet
    }

    pub fn json(&self) -> &JsonOptions {
        &self.json
    }

    pub fn xlsx(&self) -> &XlsxOptions {
        &self.xlsx
    }

    pub fn common(&self) -> &CommonOptions {
        &self.common
    }

    // —— 依赖关系：UI 据此置灰，规则只在这一处 ——

    /// `COMPRESSION_LEVEL` 只有 zstd 吃（别的算法传了也被 DuckDB 忽略）
    pub fn compression_level_enabled(&self) -> bool {
        matches!(self.format, ExportFormat::Parquet)
            && self.parquet.compression == ParquetCompression::Zstd
    }

    /// 首缀 / 尾缀：CSV 专属，且 DuckDB 要求无表头才生效
    pub fn csv_prefix_enabled(&self) -> bool {
        matches!(self.format, ExportFormat::Csv) && !self.csv.header
    }

    /// 布隆过滤器误报率只在「开布隆过滤器」时可调（显式关掉就不该再让用户调它）
    pub fn bloom_ratio_enabled(&self) -> bool {
        matches!(self.format, ExportFormat::Parquet)
            && self.parquet.write_bloom_filter != Some(false)
    }

    /// 分区目录表达式要求先给了分区列
    pub fn partition_path_enabled(&self) -> bool {
        !self.common.partition_by.is_empty()
    }

    /// 「目标已存在怎么办」只在会写出一批文件时有意义（单文件由保存对话框自己处理覆盖确认）
    pub fn collision_enabled(&self) -> bool {
        self.writes_multiple_files()
    }

    // —— 形态与装配 ——

    /// 是否会写出一批文件（口径与 [`ExportSettings::writes_multiple_files`] 一致）
    ///
    /// 单独写一遍是为了让 render 路径不必 clone 整个草稿；两处口径由本模块测试对齐。
    pub fn writes_multiple_files(&self) -> bool {
        self.common.writes_multiple_files()
            || (matches!(self.format, ExportFormat::Parquet)
                && self.parquet.row_groups_per_file.is_some())
    }

    pub fn path_kind(&self) -> PathKind {
        if self.writes_multiple_files() {
            PathKind::Directory
        } else {
            PathKind::File
        }
    }

    /// 装配成提交给写盘链路的参数（路径不在这里：保存对话框才定得下来）
    pub fn settings(&self) -> ExportSettings {
        ExportSettings {
            format: self.current(),
            common: self.common.clone(),
        }
    }

    /// 恢复当前页签的默认参数（「恢复默认」只影响看得见的这一档；通用组不动）
    pub fn reset_current(&mut self) {
        match self.format {
            ExportFormat::Csv => self.csv = CsvOptions::default(),
            ExportFormat::Parquet => self.parquet = ParquetOptions::default(),
            ExportFormat::Json => self.json = JsonOptions::default(),
            ExportFormat::Xlsx => self.xlsx = XlsxOptions::default(),
            // `new` 已经挡住这几档；走到这里说明状态被外部改坏了，什么都不做
            ExportFormat::Insert | ExportFormat::SqlUpdates | ExportFormat::WhereClause => {}
        }
    }

    /// 当前页签 + 通用组是否都是默认值
    pub fn is_default(&self) -> bool {
        let own = match self.format {
            ExportFormat::Csv => self.csv.is_default(),
            ExportFormat::Parquet => self.parquet.is_default(),
            ExportFormat::Json => self.json.is_default(),
            ExportFormat::Xlsx => self.xlsx.is_default(),
            // 这几档进不来（见 `new`）
            ExportFormat::Insert | ExportFormat::SqlUpdates | ExportFormat::WhereClause => true,
        };
        own && self.common.is_default()
    }

    /// 只校验参数本身（弹窗确认时用：那一刻还没选保存位置）
    pub fn validate_options(&self) -> Result<(), ExportDialogError> {
        if matches!(self.format, ExportFormat::Csv) && self.csv.delimiter.is_empty() {
            return Err(ExportDialogError::EmptyDelimiter);
        }
        if self
            .common
            .partition_by
            .iter()
            .any(|column| column.trim().is_empty())
        {
            return Err(ExportDialogError::EmptyPartitionColumn);
        }
        Ok(())
    }

    /// 确认前校验（路径、扩展名、分隔符、分区列）
    pub fn validate(&self) -> Result<(), ExportDialogError> {
        let Some(path) = self.path.as_deref() else {
            return Err(ExportDialogError::NoPath);
        };
        // 目录形态没有「文件扩展名」这回事
        if self.path_kind() == PathKind::File {
            if let Some(found) = path.extension().and_then(|extension| extension.to_str()) {
                let expected = self.format.extension();
                if !found.eq_ignore_ascii_case(expected) {
                    return Err(ExportDialogError::ExtensionMismatch {
                        expected,
                        found: found.to_string(),
                    });
                }
            }
        }
        self.validate_options()
    }

    /// 将执行的语句（弹窗底部预览）
    ///
    /// `source` 是读取侧的来源描述（表名或「结果集」），只影响可读性、不影响参数。
    /// 生成顺序与 [`ExportSettings::copy_fragment`] 完全一致：通用组在前、格式组在后。
    pub fn preview(&self, source: &str) -> String {
        let target = match self.path.as_deref() {
            Some(path) => format!("'{}'", path.display().to_string().replace('\'', "''")),
            None => "'…'".to_string(),
        };
        let mut options = vec![format!("FORMAT {}", format_keyword(self.format))];
        options.extend(self.settings().copy_fragment());
        format!(
            "COPY ({source}) TO {target} WITH (\n    {}\n);",
            options.join(",\n    ")
        )
    }
}

/// `COPY` 里的格式关键字（与 `DuckDbExportFormat::name()` 同值，小写）
pub fn format_keyword(format: ExportFormat) -> &'static str {
    match format {
        ExportFormat::Csv => "csv",
        ExportFormat::Json => "json",
        ExportFormat::Parquet => "parquet",
        ExportFormat::Xlsx => "xlsx",
        // SQL 文本档不走 COPY；预览只对四档文件格式生成
        ExportFormat::Insert | ExportFormat::SqlUpdates | ExportFormat::WhereClause => "csv",
    }
}

#[cfg(test)]
mod tests {
    // 安全模式：显式列举（避免与 gpui-kit 测试宏冲突）
    use super::{
        DIALOG_FORMATS, ExportDialog, ExportDialogError, PathKind, format_keyword,
    };
    use crate::export::ExportFormat;
    use crate::export::options::{
        CollisionPolicy, ParquetCompression, ParquetVersion, TextCompression,
    };

    /// 切页签不丢值：CSV 改过的分隔符在来回切换后还在，且没污染 Parquet
    #[test]
    fn switching_tabs_keeps_each_format_draft() {
        let mut dialog = ExportDialog::new(ExportFormat::Csv);
        dialog.csv_mut().delimiter = ";".to_string();
        dialog.csv_mut().header = false;
        dialog.parquet_mut().compression = ParquetCompression::Zstd;

        assert!(dialog.set_format(ExportFormat::Parquet));
        assert_eq!(dialog.format(), ExportFormat::Parquet);
        assert_eq!(
            dialog.parquet().compression,
            ParquetCompression::Zstd,
            "Parquet 自己的草稿要留着"
        );

        assert!(dialog.set_format(ExportFormat::Csv));
        assert_eq!(dialog.csv().delimiter, ";", "切回来不能重置");
        assert!(!dialog.csv().header);
        assert_eq!(
            dialog.parquet().compression,
            ParquetCompression::Zstd,
            "切走也不能把 Parquet 的草稿冲掉"
        );
    }

    /// SQL 语句档没有文件参数：切不过去，开局也退回 CSV
    #[test]
    fn sql_text_formats_are_not_dialog_formats() {
        let mut dialog = ExportDialog::new(ExportFormat::Insert);
        assert_eq!(
            dialog.format(),
            ExportFormat::Csv,
            "误调起来时退回 CSV，而不是让弹窗停在没参数的格式上"
        );
        for format in [
            ExportFormat::Insert,
            ExportFormat::SqlUpdates,
            ExportFormat::WhereClause,
        ] {
            assert!(!dialog.set_format(format), "{} 不该有参数页签", format.label());
        }
        assert_eq!(DIALOG_FORMATS.len(), 4);
    }

    /// 依赖关系：级别只跟 zstd、首尾缀只跟无表头、误报率跟随布隆开关
    #[test]
    fn dependent_fields_follow_their_switch() {
        let mut dialog = ExportDialog::new(ExportFormat::Parquet);
        assert!(!dialog.compression_level_enabled(), "snappy 默认不该开级别");
        dialog.parquet_mut().compression = ParquetCompression::Zstd;
        assert!(dialog.compression_level_enabled());

        // 切到 CSV：级别那项根本不属于这一档
        dialog.set_format(ExportFormat::Csv);
        assert!(
            !dialog.compression_level_enabled(),
            "格式组之间不能串线（CSV 没有压缩级别）"
        );
        assert!(!dialog.csv_prefix_enabled(), "默认有表头，首尾缀不可用");
        dialog.csv_mut().header = false;
        assert!(dialog.csv_prefix_enabled());

        dialog.set_format(ExportFormat::Parquet);
        assert!(dialog.bloom_ratio_enabled(), "没显式关布隆时可调");
        dialog.parquet_mut().write_bloom_filter = Some(false);
        assert!(!dialog.bloom_ratio_enabled());
    }

    /// 分区列是切目录的总闸：没列时表达式与冲突策略都不可用
    #[test]
    fn partition_switches_drive_directory_shape() {
        let mut dialog = ExportDialog::new(ExportFormat::Parquet);
        assert_eq!(dialog.path_kind(), PathKind::File);
        assert!(!dialog.partition_path_enabled());
        assert!(!dialog.collision_enabled(), "单文件覆盖交给保存对话框");

        dialog.common_mut().partition_by = vec!["year".to_string()];
        assert!(dialog.partition_path_enabled());
        assert_eq!(dialog.path_kind(), PathKind::Directory);
        assert!(dialog.collision_enabled(), "写一批文件时才需要冲突策略");
    }

    /// Parquet 的行组上限也会分文件：路径要按目录选（与 `ExportSettings` 同口径）
    #[test]
    fn row_groups_per_file_also_switches_to_directory() {
        let mut dialog = ExportDialog::new(ExportFormat::Parquet);
        assert_eq!(dialog.path_kind(), PathKind::File);
        dialog.parquet_mut().row_groups_per_file = Some(4);
        assert_eq!(dialog.path_kind(), PathKind::Directory);
        assert!(
            dialog.settings().writes_multiple_files(),
            "草稿的判定必须与提交后的判定一致"
        );
    }

    /// 校验：没路径 / 扩展名不符 / 目录形态跳过扩展名 / 空分隔符 / 空分区列
    #[test]
    fn validation_catches_unusable_combinations() {
        let mut dialog = ExportDialog::new(ExportFormat::Csv);
        assert_eq!(dialog.validate(), Err(ExportDialogError::NoPath));

        dialog.set_path(Some(std::path::PathBuf::from("out.parquet")));
        assert_eq!(
            dialog.validate(),
            Err(ExportDialogError::ExtensionMismatch {
                expected: "csv",
                found: "parquet".to_string()
            })
        );

        // 目录形态没有扩展名这回事
        dialog.common_mut().partition_by = vec!["year".to_string()];
        dialog.set_path(Some(std::path::PathBuf::from("out")));
        assert!(
            dialog.validate().is_ok(),
            "分区导出是目录，不该按扩展名拦"
        );

        // 单文件：分隔符为空要拦（DELIMITER '' 必报错）
        let mut csv = ExportDialog::new(ExportFormat::Csv);
        csv.set_path(Some(std::path::PathBuf::from("out.csv")));
        csv.csv_mut().delimiter = String::new();
        assert_eq!(csv.validate(), Err(ExportDialogError::EmptyDelimiter));

        // 分区列里的空白项
        csv.csv_mut().delimiter = ",".to_string();
        csv.common_mut().partition_by = vec!["year".to_string(), "  ".to_string()];
        assert_eq!(csv.validate(), Err(ExportDialogError::EmptyPartitionColumn));
    }

    /// 扩展名大小写不敏感（Windows 上 `OUT.CSV` 与 `out.csv` 是同一个文件）
    #[test]
    fn extension_check_ignores_case_and_missing_extension() {
        let mut dialog = ExportDialog::new(ExportFormat::Parquet);
        dialog.set_path(Some(std::path::PathBuf::from("OUT.PARQUET")));
        assert!(dialog.validate().is_ok());
        // 没写扩展名：保存对话框会补，不拦
        dialog.set_path(Some(std::path::PathBuf::from("out")));
        assert!(dialog.validate().is_ok());
    }

    /// 预览：FORMAT 打头、通用组在前、路径转义、未选路径时用省略号占位
    #[test]
    fn preview_puts_common_before_format_and_quotes_the_path() {
        let mut dialog = ExportDialog::new(ExportFormat::Csv);
        let preview = dialog.preview("result_set");
        assert!(preview.starts_with("COPY (result_set) TO '…' WITH ("));
        assert!(preview.contains("FORMAT csv"));
        assert!(
            preview.find("FORMAT csv").unwrap() < preview.find("DELIMITER").unwrap(),
            "FORMAT 必须在附加参数之前：{preview}"
        );

        dialog.set_path(Some(std::path::PathBuf::from("D:/O'Brien/out.csv")));
        dialog.common_mut().per_thread_output = true;
        let preview = dialog.preview("result_set");
        assert!(preview.contains("'D:/O''Brien/out.csv'"), "单引号要双写");
        assert!(
            preview.find("PER_THREAD_OUTPUT").unwrap() < preview.find("HEADER").unwrap(),
            "通用组在格式组之前（与 copy_fragment 同序）：{preview}"
        );
    }

    /// 装配：settings 只带当前页签的格式组 + 通用组
    #[test]
    fn settings_carry_only_the_active_format() {
        let mut dialog = ExportDialog::new(ExportFormat::Json);
        dialog.json_mut().array = false;
        dialog.json_mut().compression = TextCompression::Gzip;
        dialog.common_mut().collision = CollisionPolicy::Append;

        let settings = dialog.settings();
        let fragment = settings.copy_fragment();
        assert!(fragment.contains(&"ARRAY false".to_string()));
        assert!(fragment.contains(&"COMPRESSION 'gzip'".to_string()));
        assert!(fragment.contains(&"APPEND true".to_string()));
        assert!(
            !fragment.iter().any(|part| part.starts_with("DELIMITER")),
            "CSV 的选项不该混进 JSON 的导出：{fragment:?}"
        );
    }

    /// 恢复默认只动当前页签；通用组与别的页签不受影响
    #[test]
    fn reset_current_leaves_other_drafts_and_common_alone() {
        let mut dialog = ExportDialog::new(ExportFormat::Parquet);
        dialog.parquet_mut().version = ParquetVersion::V2;
        dialog.csv_mut().delimiter = ";".to_string();
        dialog.common_mut().partition_by = vec!["year".to_string()];
        assert!(!dialog.is_default());

        dialog.reset_current();
        assert_eq!(
            dialog.parquet().version,
            ParquetVersion::V1,
            "当前页签回到默认"
        );
        assert_eq!(dialog.csv().delimiter, ";", "别的页签不动");
        assert_eq!(
            dialog.common().partition_by,
            vec!["year".to_string()],
            "通用组不动（它是跨格式的）"
        );
        assert!(!dialog.is_default(), "通用组还在，所以整体仍非默认");
    }

    /// 格式关键字与 `DuckDbExportFormat::name()` 同值
    #[test]
    fn format_keywords_are_lowercase_duckdb_names() {
        assert_eq!(format_keyword(ExportFormat::Csv), "csv");
        assert_eq!(format_keyword(ExportFormat::Parquet), "parquet");
        assert_eq!(format_keyword(ExportFormat::Json), "json");
        assert_eq!(format_keyword(ExportFormat::Xlsx), "xlsx");
    }
}
