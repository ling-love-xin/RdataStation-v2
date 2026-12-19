//! 文件源的数据模型（纯数据，无 IO）。
//!
//! 口径见 `docs/architecture/layout/add-source-spec.md`：
//! 一个文件源 = 项目分析库里的**一个 schema**，里面按"类型组"落成若干视图 / 物化表。
//! 本模块只描述"用户选了什么"，怎么落成 SQL 在 [`super::sql`]，怎么执行在 `install`。

use serde::{Deserialize, Serialize};

/// 类型组（按 DuckDB reader 分，跨组不合并）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GroupKind {
    Csv,
    Parquet,
    Excel,
    Json,
    /// 文本 / 日志（`read_text` + 按行展开）。
    Text,
    /// 非数据（默认不读；勾选后按整文件读）。
    NonData,
}

impl GroupKind {
    pub const ALL: [Self; 6] = [
        Self::Csv,
        Self::Parquet,
        Self::Excel,
        Self::Json,
        Self::Text,
        Self::NonData,
    ];

    /// 落库键（`options_json` 里用；也是面板/测试里的稳定标识）。
    pub fn key(self) -> &'static str {
        match self {
            Self::Csv => "csv",
            Self::Parquet => "parquet",
            Self::Excel => "excel",
            Self::Json => "json",
            Self::Text => "text",
            Self::NonData => "non_data",
        }
    }

    pub fn from_key(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.key() == value)
    }

    /// 给人看的组名。
    pub fn label(self) -> &'static str {
        match self {
            Self::Csv => "csv / tsv",
            Self::Parquet => "parquet",
            Self::Excel => "excel",
            Self::Json => "json",
            Self::Text => "文本 / 日志",
            Self::NonData => "非数据",
        }
    }

    /// 该组的读取函数（只作展示；具体语句由 `sql` 生成）。
    pub fn reader(self) -> &'static str {
        match self {
            Self::Csv => "read_csv_auto",
            Self::Parquet => "read_parquet",
            // 与 `federation::session::file_view_sql` 一致：excel 扩展暴露的是 `read_excel`
            // （`probe::file_reader` 里那个 `read_excel_auto` 是旧口径，另行清理，不在这里跟随）。
            Self::Excel => "read_excel",
            Self::Json => "read_json_auto",
            Self::Text | Self::NonData => "read_text",
        }
    }

    /// 该组能不能合并成一表（reader 与语义都允许时才行）。
    pub fn can_union(self) -> bool {
        matches!(self, Self::Csv | Self::Parquet | Self::Json)
    }
}

/// 组形态（一个组内怎么摊成表）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Shape {
    /// 合并成一表（`union_by_name` + `filename`）。
    Union,
    /// 每文件一表。
    PerFile,
    /// 自定义编排：`units` 是权威清单，一个单元一张表。
    Units,
    /// 文本按行展开。
    Lines,
    /// 文本整文件一行。
    Whole,
}

impl Shape {
    pub fn key(self) -> &'static str {
        match self {
            Self::Union => "union",
            Self::PerFile => "per_file",
            Self::Units => "units",
            Self::Lines => "lines",
            Self::Whole => "whole",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Union => "合并成一表",
            Self::PerFile => "每文件一表",
            Self::Units => "自定义编排",
            Self::Lines => "按行展开",
            Self::Whole => "整文件一行",
        }
    }

    /// 该形态下产出的对象数。
    pub fn object_count(self, group: &GroupDraft) -> usize {
        match self {
            Self::Union => {
                if group.files.is_empty() { 0 } else { 1 }
            }
            Self::PerFile | Self::Lines | Self::Whole => group.files.len(),
            // 编排 = 单元（一单元一张）+ 「其他」池（每文件一张，或全并一张）
            Self::Units => group.units_with_files().count() + group.pool_count(),
        }
    }
}

/// 「其他」池（没被编进任何单元的文件）怎么处置，只对 `Shape::Units` 有意义。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PoolMode {
    /// 每文件一表（保持"选中即全读"的默认，不加隐藏损失）
    #[default]
    PerFile,
    /// 全部合成一表（`union_by_name` + `filename`）
    Union,
}

impl PoolMode {
    pub fn key(self) -> &'static str {
        match self {
            Self::PerFile => "per_file",
            Self::Union => "union",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::PerFile => "每文件一表",
            Self::Union => "全部合成一表",
        }
    }
}

/// 数据形态：视图（实时）还是物化表（快照）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DataForm {
    View,
    Materialized,
}

impl DataForm {
    pub fn key(self) -> &'static str {
        match self {
            Self::View => "view",
            Self::Materialized => "materialized",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::View => "视图 · 实时",
            Self::Materialized => "物化表 · 快照",
        }
    }

    /// `CREATE` 语句里的对象关键字。
    pub fn object_keyword(self) -> &'static str {
        match self {
            Self::View => "VIEW",
            Self::Materialized => "TABLE",
        }
    }
}

/// 扫描到的一个文件。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceFile {
    /// 绝对路径（原样保存；视图里直接引用它）。
    pub path: String,
    /// 字节数（估算物化体积用）。
    pub size: u64,
}

/// 自定义编排里的一个单元（一个单元 = 一张表）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Unit {
    /// 用户起的名字（落 SQL 前会过 `slug`）。
    pub name: String,
    pub files: Vec<String>,
}

/// 一个类型组的选择。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupDraft {
    pub kind: GroupKind,
    pub form: DataForm,
    pub shape: Shape,
    pub files: Vec<SourceFile>,
    /// 仅 `Shape::Units` 有意义，且是**权威清单**：单元里出现的文件按单元建表，
    /// 其余文件进「其他」池，按 `pool_mode` 落地（一张都不许丢）。
    pub units: Vec<Unit>,
    /// 仅 `Shape::Units` 有意义：「其他」池的处置（默认每文件一表）。
    #[serde(default)]
    pub pool_mode: PoolMode,
}

impl GroupDraft {
    pub fn new(kind: GroupKind, files: Vec<SourceFile>) -> Self {
        // 默认形态对齐原型（第 2B 节表格）：csv / json 一表；parquet / excel 每文件一表；
        // 文本按行展开；非数据整文件一行。
        let shape = match kind {
            GroupKind::Csv | GroupKind::Json => Shape::Union,
            GroupKind::Parquet | GroupKind::Excel => Shape::PerFile,
            GroupKind::Text => Shape::Lines,
            GroupKind::NonData => Shape::Whole,
        };
        Self {
            kind,
            form: DataForm::View,
            shape,
            files,
            units: Vec::new(),
            pool_mode: PoolMode::default(),
        }
    }

    /// 编进单元的文件（非空单元才算）。
    pub fn units_with_files(&self) -> impl Iterator<Item = &Unit> {
        self.units.iter().filter(|unit| !unit.files.is_empty())
    }

    /// 「其他」池：组里没被任何单元收走的文件（保持扫描顺序）。
    pub fn pool(&self) -> Vec<&SourceFile> {
        if !matches!(self.shape, Shape::Units) {
            return Vec::new();
        }
        self.files
            .iter()
            .filter(|file| {
                !self
                    .units
                    .iter()
                    .any(|unit| unit.files.iter().any(|path| path == &file.path))
            })
            .collect()
    }

    /// 「其他」池会产出几张对象。
    pub fn pool_count(&self) -> usize {
        let pool = self.pool().len();
        match self.pool_mode {
            PoolMode::PerFile => pool,
            PoolMode::Union => usize::from(pool > 0),
        }
    }

    /// 该组会产出几张对象（"结果"列直接用这个）。
    pub fn object_count(&self) -> usize {
        self.shape.object_count(self)
    }
}

/// 一次"加源"的完整草稿（也是 `options_json` 的主体）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Draft {
    /// 显示名（可中文）。
    pub name: String,
    /// 目标 schema（`src_<slug>`）。
    pub schema: String,
    /// 选中的目录 / 文件绝对路径。
    pub roots: Vec<String>,
    /// 目录是否递归。
    pub recurse: bool,
    /// 目录名排除（大小写不敏感的"包含即跳过"，如 `.git` / `node_modules`）。
    pub excludes: Vec<String>,
    /// 非数据组是否读取（默认 false）。
    pub read_non_data: bool,
    pub groups: Vec<GroupDraft>,
}

impl Draft {
    pub fn empty() -> Self {
        Self {
            name: String::new(),
            schema: String::new(),
            roots: Vec::new(),
            recurse: true,
            excludes: vec![".git".to_string(), "node_modules".to_string(), "target".to_string()],
            read_non_data: false,
            groups: Vec::new(),
        }
    }

    pub fn group(&self, kind: GroupKind) -> Option<&GroupDraft> {
        self.groups.iter().find(|group| group.kind == kind)
    }

    pub fn group_mut(&mut self, kind: GroupKind) -> Option<&mut GroupDraft> {
        self.groups.iter_mut().find(|group| group.kind == kind)
    }

    /// 生效的组（有文件、且非"非数据未勾选"）。
    pub fn effective_groups(&self) -> impl Iterator<Item = &GroupDraft> {
        self.groups.iter().filter(move |group| {
            !group.files.is_empty() && (group.kind != GroupKind::NonData || self.read_non_data)
        })
    }

    /// 全部产物数（"预计 53 张"）。
    pub fn object_count(&self) -> usize {
        self.effective_groups().map(GroupDraft::object_count).sum()
    }
}

/// 计划里的一件产物（预览与"发现"对账都用它）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedObject {
    pub schema: String,
    pub name: String,
    pub group: GroupKind,
    pub form: DataForm,
}

/// 已经落在实例里的一件产物（`install::list_objects` 的返回值）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledObject {
    pub schema: String,
    pub name: String,
    /// `BASE TABLE` / `VIEW`（`information_schema.tables.table_type` 原样）。
    pub table_type: String,
}

impl InstalledObject {
    pub fn is_view(&self) -> bool {
        self.table_type.eq_ignore_ascii_case("VIEW")
    }
}

/// 扫描 / 校验里的一条问题。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IssueLevel {
    Info,
    Warn,
    Error,
}

/// 一条问题（面板 / 解析预览逐行渲染）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Issue {
    pub level: IssueLevel,
    pub message: String,
}

impl Issue {
    pub fn info(message: impl Into<String>) -> Self {
        Self { level: IssueLevel::Info, message: message.into() }
    }

    pub fn warn(message: impl Into<String>) -> Self {
        Self { level: IssueLevel::Warn, message: message.into() }
    }

    pub fn error(message: impl Into<String>) -> Self {
        Self { level: IssueLevel::Error, message: message.into() }
    }
}

/// 扫描结果（刀 3 填；这里先定形状，UI 与服务层据此落结构）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ScanReport {
    pub groups: Vec<GroupDraft>,
    /// excel 扩展现在能不能用：excel 组的形态据此门控（原型第 2B 节）。
    /// default 是给老登记 / 测试构造用的——缺这个键就当没装，宁可置灰也不让建了才炸。
    #[serde(default)]
    pub excel_ready: bool,
    /// 被跳过的文件（非 UTF-8、超过上限、读不了……）。
    pub skipped: Vec<SkippedFile>,
    pub issues: Vec<Issue>,
}

impl ScanReport {
    /// 会进组的文件数（"N 文件"用这个；被跳过的不算）。
    pub fn file_count(&self) -> usize {
        self.groups.iter().map(|group| group.files.len()).sum()
    }

    /// 会进组的文件总字节（物化体积估算的下界）。
    pub fn total_bytes(&self) -> u64 {
        self.groups
            .iter()
            .flat_map(|group| group.files.iter())
            .map(|file| file.size)
            .sum()
    }

    /// 有没有阻断级问题（"下一步"按钮据此置灰）。
    pub fn has_error(&self) -> bool {
        self.issues.iter().any(|issue| issue.level == IssueLevel::Error)
    }
}

/// 被跳过的文件及原因。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkippedFile {
    pub path: String,
    pub reason: String,
}
