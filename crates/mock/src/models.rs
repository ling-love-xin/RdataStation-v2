use serde::{Deserialize, Serialize};
use shared::models::QueryResult;
use specta::Type;

use crate::generator_catalog::GeneratorCategory;

// ==================== 核心配置 ====================

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct MockConfig {
    pub table_name: String,
    pub row_count: u32,
    pub seed: Option<u32>,
    pub locale: Locale,
    pub columns: Vec<ColumnDef>,
}

// ==================== 列定义 ====================

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ColumnDef {
    pub name: String,
    pub data_type: ColumnDataType,
    pub generator: GeneratorConfig,
    #[serde(default = "default_nullable_ratio")]
    pub nullable_ratio: f64,
    #[serde(default)]
    pub unique: bool,
    /// 列间依赖配置（可选）
    #[serde(default)]
    pub dependency: Option<ColumnDependency>,
}

fn default_nullable_ratio() -> f64 {
    0.0
}

// ==================== 列数据类型 ====================

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum ColumnDataType {
    Integer,
    BigInt,
    Float,
    Double,
    Decimal { precision: u8, scale: u8 },
    Boolean,
    Varchar { length: Option<u32> },
    Text,
    Date,
    DateTime,
    Timestamp,
    Uuid,
    Blob,
}

impl ColumnDataType {
    pub fn to_duckdb_type(&self) -> String {
        match self {
            ColumnDataType::Integer => "INTEGER".to_string(),
            ColumnDataType::BigInt => "BIGINT".to_string(),
            ColumnDataType::Float => "FLOAT".to_string(),
            ColumnDataType::Double => "DOUBLE".to_string(),
            ColumnDataType::Decimal { precision, scale } => {
                format!("DECIMAL({}, {})", precision, scale)
            }
            ColumnDataType::Boolean => "BOOLEAN".to_string(),
            ColumnDataType::Varchar { length } => {
                if let Some(len) = length {
                    format!("VARCHAR({})", len)
                } else {
                    "VARCHAR".to_string()
                }
            }
            ColumnDataType::Text => "VARCHAR".to_string(),
            ColumnDataType::Date => "DATE".to_string(),
            ColumnDataType::DateTime => "TIMESTAMP".to_string(),
            ColumnDataType::Timestamp => "TIMESTAMP".to_string(),
            ColumnDataType::Uuid => "VARCHAR".to_string(),
            ColumnDataType::Blob => "BLOB".to_string(),
        }
    }
}

// ==================== 生成器配置 ====================

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum GeneratorConfig {
    // 数值类
    AutoIncrement {
        start: i32,
        step: i32,
    },
    RandomInt {
        min: i32,
        max: i32,
    },
    RandomFloat {
        min: f64,
        max: f64,
        precision: u8,
    },
    RandomDecimal {
        min: f64,
        max: f64,
        scale: u8,
    },
    Digit,
    NumberWithFormat {
        fmt: String,
    },
    Normal {
        mean: f64,
        std_dev: f64,
    },
    LogNormal {
        median: f64,
        dispersion: f64,
    },
    RandomWalk {
        start: f64,
        step: f64,
        volatility: f64,
    },
    Boolean {
        ratio: u8,
    },
    Poisson {
        lambda: f64,
    },
    Exponential {
        lambda: f64,
    },
    Pareto {
        scale_value: f64,
        alpha: f64,
    },
    Beta {
        alpha: f64,
        beta: f64,
    },
    Binomial {
        trials: u32,
        probability: f64,
    },
    TimeSeries {
        start: f64,
        trend: f64,
        period: u32,
        amplitude: f64,
        noise: f64,
    },

    // 字符串/文本类
    Constant {
        value: String,
    },
    Words {
        min: u32,
        max: u32,
    },
    Sentence {
        min: u32,
        max: u32,
    },
    Sentences {
        min: u32,
        max: u32,
    },
    Paragraph {
        count: u32,
    },
    Paragraphs {
        count: u32,
    },
    Word,
    Regex {
        pattern: String,
    },
    Template {
        template: String,
    },

    // Markdown
    MarkdownItalicWord,
    MarkdownBoldWord,
    MarkdownLink,
    MarkdownBulletPoints,
    MarkdownListItems,
    MarkdownBlockQuoteSingle,
    MarkdownBlockQuoteMulti,
    MarkdownCode,

    // 个人信息
    Name,
    NameWithTitle,
    FirstName,
    LastName,
    Title,
    Suffix,
    Email,
    SafeEmail,
    FreeEmailProvider,
    DomainSuffix,
    FreeEmail,
    PhoneNumber,
    CellNumber,
    Username,
    Password {
        min: u32,
        max: u32,
    },

    // 地址类
    Country,
    CountryCode,
    CountryName,
    City,
    CityPrefix,
    CitySuffix,
    StateName,
    StateAbbr,
    StreetName,
    StreetSuffix,
    ZipCode,
    PostCode,
    BuildingNumber,
    SecondaryAddress,
    SecondaryAddressType,
    Latitude,
    Longitude,
    Geohash {
        precision: u8,
    },
    TimeZone,
    IpAddress,
    IPv4,
    IPv6,
    IP,
    MacAddress,

    // 日期时间类
    DateTime {
        min: String,
        max: String,
        /// 仅工作日：落在休息日就重抽（重抽不成时顺延到下一个工作日）
        workdays_only: bool,
        /// 仅工作时段：日内时刻落在下面的窗口里
        work_hours_only: bool,
        /// 工作时段起（`HH:MM`，默认 09:00）；起 > 止 时按**跨零点**（夜班）理解
        work_hour_start: String,
        /// 工作时段止（`HH:MM`，默认 18:00）
        work_hour_end: String,
        /// 工作周掩码：7 位（周一~周日），`1` 上班 / `0` 休息，如 `1111100`
        work_week: String,
        /// 跳过日期（节假日）：`YYYY-MM-DD` 一行一个
        skip_dates: Vec<String>,
        /// 上班日期（调休）：优先于工作周与跳过日期
        work_dates: Vec<String>,
    },
    DateTimeBefore {
        before: String,
        /// 仅工作日：落在休息日就重抽（重抽不成时顺延到下一个工作日）
        workdays_only: bool,
        /// 仅工作时段：日内时刻落在下面的窗口里
        work_hours_only: bool,
        /// 工作时段起（`HH:MM`，默认 09:00）；起 > 止 时按**跨零点**（夜班）理解
        work_hour_start: String,
        /// 工作时段止（`HH:MM`，默认 18:00）
        work_hour_end: String,
        /// 工作周掩码：7 位（周一~周日），`1` 上班 / `0` 休息，如 `1111100`
        work_week: String,
        /// 跳过日期（节假日）：`YYYY-MM-DD` 一行一个
        skip_dates: Vec<String>,
        /// 上班日期（调休）：优先于工作周与跳过日期
        work_dates: Vec<String>,
    },
    DateTimeAfter {
        after: String,
        /// 仅工作日：落在休息日就重抽（重抽不成时顺延到下一个工作日）
        workdays_only: bool,
        /// 仅工作时段：日内时刻落在下面的窗口里
        work_hours_only: bool,
        /// 工作时段起（`HH:MM`，默认 09:00）；起 > 止 时按**跨零点**（夜班）理解
        work_hour_start: String,
        /// 工作时段止（`HH:MM`，默认 18:00）
        work_hour_end: String,
        /// 工作周掩码：7 位（周一~周日），`1` 上班 / `0` 休息，如 `1111100`
        work_week: String,
        /// 跳过日期（节假日）：`YYYY-MM-DD` 一行一个
        skip_dates: Vec<String>,
        /// 上班日期（调休）：优先于工作周与跳过日期
        work_dates: Vec<String>,
    },
    DateTimeBetween {
        start: String,
        end: String,
        /// 仅工作日：落在休息日就重抽（重抽不成时顺延到下一个工作日）
        workdays_only: bool,
        /// 仅工作时段：日内时刻落在下面的窗口里
        work_hours_only: bool,
        /// 工作时段起（`HH:MM`，默认 09:00）；起 > 止 时按**跨零点**（夜班）理解
        work_hour_start: String,
        /// 工作时段止（`HH:MM`，默认 18:00）
        work_hour_end: String,
        /// 工作周掩码：7 位（周一~周日），`1` 上班 / `0` 休息，如 `1111100`
        work_week: String,
        /// 跳过日期（节假日）：`YYYY-MM-DD` 一行一个
        skip_dates: Vec<String>,
        /// 上班日期（调休）：优先于工作周与跳过日期
        work_dates: Vec<String>,
    },
    Date {
        min: String,
        max: String,
        /// 仅工作日：落在休息日就重抽（重抽不成时顺延到下一个工作日）
        workdays_only: bool,
        /// 工作周掩码：7 位（周一~周日），`1` 上班 / `0` 休息，如 `1111100`
        work_week: String,
        /// 跳过日期（节假日）：`YYYY-MM-DD` 一行一个
        skip_dates: Vec<String>,
        /// 上班日期（调休）：优先于工作周与跳过日期
        work_dates: Vec<String>,
    },
    Time,
    Duration,
    SequentialDate {
        start: String,
        step_seconds: i32,
        /// 仅工作日：按**工作日数**推进（步长须为整天），序列只落在工作日上
        workdays_only: bool,
        /// 工作周掩码：7 位（周一~周日），`1` 上班 / `0` 休息，如 `1111100`
        work_week: String,
        /// 跳过日期（节假日）：`YYYY-MM-DD` 一行一个
        skip_dates: Vec<String>,
        /// 上班日期（调休）：优先于工作周与跳过日期
        work_dates: Vec<String>,
    },
    SequentialDateWithGaps {
        start: String,
        step_seconds: i32,
        miss_probability: f64,
        /// 仅工作日：按**工作日数**推进（步长须为整天），序列只落在工作日上
        workdays_only: bool,
        /// 工作周掩码：7 位（周一~周日），`1` 上班 / `0` 休息，如 `1111100`
        work_week: String,
        /// 跳过日期（节假日）：`YYYY-MM-DD` 一行一个
        skip_dates: Vec<String>,
        /// 上班日期（调休）：优先于工作周与跳过日期
        work_dates: Vec<String>,
    },

    // 商业类
    CompanyName,
    CompanySuffix,
    JobTitle,
    Profession,
    Industry,
    Seniority,
    Field,
    Position,
    Buzzword,
    BuzzwordMiddle,
    BuzzwordTail,
    CatchPhrase,
    BsVerb,
    BsAdj,
    BsNoun,
    Bs,

    // 金融类
    CurrencyCode,
    CurrencyName,
    CurrencySymbol,
    Bic,
    Isin,
    CreditCardNumber,

    // 网络/技术类
    UuidV1,
    UuidV3,
    UuidV4,
    UuidV5,
    Url,
    UserAgent,
    MimeType,
    Semver,
    SemverStable,
    SemverUnstable,
    FilePath,
    FileName,
    FileExtension,
    DirPath,

    // Picsum 图片 URL
    ImageUrl {
        width: u32,
        height: u32,
    },
    ImageUrlWithSeed {
        width: u32,
        height: u32,
        seed: u32,
    },
    ImageUrlGrayscale {
        width: u32,
        height: u32,
    },
    ImageUrlBlur {
        width: u32,
        height: u32,
        blur_amount: u8,
    },
    ImageUrlCustom {
        width: u32,
        height: u32,
        grayscale: bool,
        blur_amount: Option<u8>,
        seed: Option<u32>,
    },

    // 颜色类
    HexColor,
    RgbColor,
    RgbaColor,
    HslColor,
    HslaColor,
    Color,

    // Ferroid ID 类
    FerroidULID,
    FerroidTwitterId,
    FerroidInstagramId,
    FerroidMastodonId,
    FerroidDiscordId,

    // 条形码与标准编码
    Isbn,
    Isbn10,
    Isbn13,
    RfcStatusCode,
    ValidStatusCode,

    // 汽车与行政
    LicencePlate,
    HealthInsuranceCode,

    // 约束类
    ValueSet {
        values: Vec<String>,
    },
    Sequence {
        values: Vec<String>,
        cycle: bool,
    },
    Weighted {
        choices: Vec<(String, f64)>,
    },
}

impl GeneratorConfig {
    /// 日期时间（区间随机）：**日历字段取「全关」默认值**。
    ///
    /// 日历（仅工作日 / 仅工作时段）是用户按列勾的能力，智能映射与内置模板
    /// 不该替用户打开它；列编辑对话框里的参数表单会把这个默认值原样展开展示。
    pub fn date_time(min: &str, max: &str) -> Self {
        Self::DateTime {
            min: min.to_string(),
            max: max.to_string(),
            workdays_only: false,
            work_hours_only: false,
            work_hour_start: "09:00".to_string(),
            work_hour_end: "18:00".to_string(),
            work_week: "1111100".to_string(),
            skip_dates: Vec::new(),
            work_dates: Vec::new(),
        }
    }

    /// 日期（区间随机，只到天）：日历字段取「全关」默认值（同上）。
    pub fn date(min: &str, max: &str) -> Self {
        Self::Date {
            min: min.to_string(),
            max: max.to_string(),
            workdays_only: false,
            work_week: "1111100".to_string(),
            skip_dates: Vec::new(),
            work_dates: Vec::new(),
        }
    }

    /// 日期时间（区间随机，跨列引用与场景模板用）：日历字段取「全关」默认值（同上）。
    pub fn date_time_between(start: &str, end: &str) -> Self {
        Self::DateTimeBetween {
            start: start.to_string(),
            end: end.to_string(),
            workdays_only: false,
            work_hours_only: false,
            work_hour_start: "09:00".to_string(),
            work_hour_end: "18:00".to_string(),
            work_week: "1111100".to_string(),
            skip_dates: Vec::new(),
            work_dates: Vec::new(),
        }
    }
}

// ==================== 语言/地区 ====================

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Locale {
    #[default]
    ZhCn,
    En,
    JaJp,
    ZhTw,
    FrFr,
    DeDe,
    ItIt,
    PtBr,
    PtPt,
    NlNl,
    ArSa,
    TrTr,
    FaIr,
}

impl Locale {
    /// 模板 / 场景里的**小写语言标签**（`zh_cn`、`en`、`ja_jp` …）→ 枚举。
    ///
    /// 与 [`crate::history`] 的 `locale_of` 不同：那个读的是入库值（serde 名 `ZH_CN`），
    /// 这个读的是模板字面量与场景级 `locale` 字段。认不出的回中文，不拦生成。
    pub fn from_tag(tag: &str) -> Self {
        match tag.trim().to_ascii_lowercase().replace('-', "_").as_str() {
            "zh_tw" | "tw" => Self::ZhTw,
            "zh_cn" | "cn" | "zh" => Self::ZhCn,
            "en" | "en_us" | "en_gb" => Self::En,
            "ja" | "ja_jp" => Self::JaJp,
            "fr" | "fr_fr" => Self::FrFr,
            "de" | "de_de" => Self::DeDe,
            "it" | "it_it" => Self::ItIt,
            "pt_br" => Self::PtBr,
            "pt" | "pt_pt" => Self::PtPt,
            "nl" | "nl_nl" => Self::NlNl,
            "ar" | "ar_sa" => Self::ArSa,
            "tr" | "tr_tr" => Self::TrTr,
            "fa" | "fa_ir" => Self::FaIr,
            _ => Self::ZhCn,
        }
    }
}

// ==================== 自定义生成器 ====================

/// 自定义生成器：已有生成器 + 参数 + 名称的**命名变体**（运行时由用户在分组「＋」精调层创建）。
///
/// 为什么不加进 [`GeneratorConfig`]：`spec_of` / `generate_cell` 是编译期穷尽 match（新增变体会
/// 编译失败强制补规格），运行时创造新算法不成立。自定义生成器只打包**已有变体的参数组合**，
/// 应用时把 `base` 解包写回列的 `def.generator`，生成链路零改动。
///
/// 双向挂组：`data_type` 是硬属性（技术视角必挂对应类型组）；`category` 可选（选了则业务视角
/// 同挂对应分类组）。`id` 即去重后的名称（`name` → `name_2` → …，保证唯一）。
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct UserGenerator {
    pub id: String,
    pub name: String,
    pub data_type: ColumnDataType,
    pub category: Option<GeneratorCategory>,
    pub base: GeneratorConfig,
}

// ==================== 生成结果 ====================

#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct MockGenerateResult {
    pub table_name: String,
    pub temp_table_name: String,
    pub row_count: u32,
    pub preview: QueryResult,
    pub columns: Vec<String>,
    pub elapsed_ms: u32,
}

// ==================== 导出格式 ====================

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum MockExportFormat {
    Csv,
    Parquet,
    Xlsx,
    Table,
    SqlInsert,
}

// ==================== 列映射响应 ====================

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ColumnMappingResponse {
    pub column_name: String,
    pub generator: GeneratorConfig,
    pub confidence: String,
    pub sample_value: String,
}

// ==================== 场景模板 ====================

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ScenarioTemplate {
    pub id: String,
    pub name: String,
    pub description: String,
    pub category: String,
    pub locale: String,
    pub tables: Vec<TemplateTable>,
    /// S5：场景级随机种子（`None` = 每次随机，不可复现）。
    ///
    /// 给定时整个场景**可复现**：每张表用「`seed` + 表下标」派生各自的种子，
    /// 保证表间不因同种子而产出相同数据，但整组数据在相同 seed 下稳定重现。
    #[serde(default)]
    pub seed: Option<u32>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct TemplateTable {
    pub name: String,
    pub row_count: u32,
    pub columns: Vec<ColumnDef>,
    /// 表级随机种子。`None` = 跟随场景级 [`ScenarioTemplate::seed`]（场景也没有就每次随机）。
    ///
    /// 2026-12-22 M1：参数归表。同一次场景生成里，表自己的种子优先，场景级种子只作批量默认。
    #[serde(default)]
    pub seed: Option<u32>,
    /// 表级语言/地区。`None` = 跟随场景级 [`ScenarioTemplate::locale`]。
    #[serde(default)]
    pub locale: Option<Locale>,
}

// ==================== 多表场景生成结果 ====================

#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct MockScenarioResult {
    pub template_id: String,
    pub template_name: String,
    /// S5：本次场景用的种子（`None` = 随机）；历史重放靠它复现同一组数据
    pub seed: Option<u32>,
    pub table_count: u32,
    pub total_rows: u32,
    pub total_elapsed_ms: u32,
    pub tables: Vec<MockScenarioTableResult>,
}

#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct MockScenarioTableResult {
    pub table_name: String,
    pub temp_table_name: String,
    pub row_count: u32,
    pub columns: Vec<String>,
    pub elapsed_ms: u32,
}

// ==================== 列依赖模型 ====================

/// 列间依赖：**跨表引用**（`orders.user_id → users.id`）。存在即引用。
///
/// 为什么不带 `dep_type` / 表达式字段：v1 的 `DependencyType`（Expression / Template /
/// Sequence / Weighted）两代都没被求值过，2026-09-18 连同一串空壳字段一起删除
/// （`mock-dev-plan.md` C3）——模型里留着「看着能用、实际没人读」的字段，只会误导下一个人。
/// 真要做模板 / 加权 / 算术求值，应当**带求值器一起进来**，而不是先把字段放回去。
///
/// 依赖的**取值域**由父列参数算出（父列自增 + 父表行数），不读任何已落地数据（架构 D29 / §9-I11）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ColumnDependency {
    /// 被引用的父表名
    pub ref_table: String,
    /// 被引用的父列名
    pub ref_column: String,
}

impl ColumnDependency {
    /// 跨表引用的**唯一构造点**。
    ///
    /// 内置模板、用户自定义关系、测试都走它，避免各处手写同一组字段
    /// （漏设一个字段就变成“看着像引用、实际没人读得懂”）。
    pub fn referenced(table: &str, column: &str) -> Self {
        Self {
            ref_table: table.to_string(),
            ref_column: column.to_string(),
        }
    }
}

// ==================== 表间引用（场景生成用） ====================

/// 一张表的某个主键列在**本次生成**中的取值域（供子表引用采样）。
///
/// 由父列的 `AutoIncrement { start, step }` 与父表行数**算出来**，因此：
///
/// - **不读任何已有数据**（不查库、不开文件）——父表与子表在同一次多表生成里产出；
/// - **O(1) 内存**：等差数列，不需要把十万量级的主键装进内存；
/// - 域是「本次生成会产出的值」的精确集合（自增列逐行 `+step`，不受唯一性重试影响）。
///
/// 父键不是自增（uuid / 随机）时**算不出域**——那种情形直接拒绝并给可读理由
/// （见 `MockEngine::resolve_reference_domains`），不猜、也不去读已落地的数据。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReferenceDomain {
    /// 父表名（模板里的表名）
    pub table: String,
    /// 被引用的父列名
    pub column: String,
    /// 域下界（`AutoIncrement.start`）
    pub first: i64,
    /// 步长（`AutoIncrement.step`）
    pub step: i64,
    /// 取值个数（= 父表行数）
    pub count: u32,
}

impl ReferenceDomain {
    /// 域内第 `index` 个值（调用方保证 `index < count`）。
    pub fn value_at(&self, index: u32) -> i64 {
        self.first + self.step * i64::from(index)
    }

    /// 域上界（`count` 为 0 时等于下界——空域，生成前会被拦下）。
    pub fn last(&self) -> i64 {
        match self.count.checked_sub(1) {
            Some(last) => self.value_at(last),
            None => self.first,
        }
    }

    /// 引用目标文案：`users.id（1..1000）`（面板展示关系时用）。
    pub fn label(&self) -> String {
        if self.step == 1 {
            format!(
                "{}.{}（{}..{}）",
                self.table,
                self.column,
                self.first,
                self.last()
            )
        } else {
            format!(
                "{}.{}（{}..{}，步长 {}）",
                self.table,
                self.column,
                self.first,
                self.last(),
                self.step
            )
        }
    }
}
