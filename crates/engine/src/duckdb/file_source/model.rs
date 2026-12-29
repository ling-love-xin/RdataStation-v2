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
    ///
    /// excel 的口径是**真机实测**的：DuckDB 2.0.1 的 excel 扩展只注册了 `read_xlsx`，
    /// `read_excel` / `read_excel_auto` 都不存在（调它会 `Catalog Error`）。
    pub fn reader(self) -> &'static str {
        match self {
            Self::Csv => "read_csv_auto",
            Self::Parquet => "read_parquet",
            Self::Excel => "read_xlsx",
            Self::Json => "read_json_auto",
            Self::Text | Self::NonData => "read_text",
        }
    }

    /// 该组读入参数的**白名单**（映射设计器右栏就按这张表渲染）。
    ///
    /// 依据是 2.0.1 内核逐个参数实测的结果，不是猜的：`duckdb_functions()` 对表函数不回
    /// 参数名，所以能力面只能写死在这里；生成 SQL 时也只放行这张表里的键（见 `sql`）。
    /// `read_text` / `read_blob` 只有 `allow_empty`，多写一个键就 `Binder Error`。
    pub fn param_specs(self) -> &'static [ParamSpec] {
        // 常量提升要写成具名 `const`：直接 `match` 返回 `&[...]` 会因临时值生命周期报 E0515。
        const CSV: &[ParamSpec] = &[
            ParamSpec::free("sample_size", "采样行数"),
            ParamSpec::free("delim", "分隔符"),
            ParamSpec::free("encoding", "编码"),
            ParamSpec::toggle("all_varchar", "全部按文本"),
            ParamSpec::toggle("ignore_errors", "跳过坏行"),
        ];
        const PARQUET: &[ParamSpec] = &[ParamSpec::toggle("binary_as_string", "二进制按文本")];
        const EXCEL: &[ParamSpec] = &[
            ParamSpec::free("sheet", "工作表"),
            ParamSpec::free("range", "区域"),
            ParamSpec::toggle("header", "表头"),
            ParamSpec::toggle("all_varchar", "全部按文本"),
            ParamSpec::toggle("stop_at_empty", "空行截止"),
            ParamSpec::toggle("empty_as_varchar", "空单元格当文本"),
            ParamSpec::toggle("ignore_errors", "跳过坏单元格"),
        ];
        const JSON: &[ParamSpec] = &[
            ParamSpec::choice(
                "format",
                "格式",
                "auto",
                &["auto", "array", "unstructured", "newline_delimited"],
            ),
            ParamSpec::toggle("records", "按行记录"),
            ParamSpec::free("maximum_depth", "最大深度"),
            ParamSpec::toggle("ignore_errors", "跳过坏行"),
        ];
        // read_text 只认 allow_empty：其它键（columns / filename / sample_size…）
        // 一律 `Invalid named parameter`，别在这里加。
        const TEXT: &[ParamSpec] = &[ParamSpec::toggle("allow_empty", "允许空文件")];

        match self {
            Self::Csv => CSV,
            Self::Parquet => PARQUET,
            Self::Excel => EXCEL,
            Self::Json => JSON,
            Self::Text | Self::NonData => TEXT,
        }
    }

    /// 该组能不能合并成一表（reader 与语义都允许时才行）。
    pub fn can_union(self) -> bool {
        matches!(self, Self::Csv | Self::Parquet | Self::Json)
    }
}

/// 一个读入参数的样子（映射设计器右栏按它渲染，生成 SQL 时按它放行）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParamSpec {
    pub key: &'static str,
    pub label: &'static str,
    /// 默认值（等于默认值时不写进 SQL：少写一个键就少一处和内核版本绑死的地方）。
    pub default: &'static str,
    /// 非空 = 只允许这几个值（下拉）；空 = 自由文本。
    pub options: &'static [&'static str],
}

impl ParamSpec {
    const fn free(key: &'static str, label: &'static str) -> Self {
        Self {
            key,
            label,
            default: "",
            options: &[],
        }
    }

    const fn toggle(key: &'static str, label: &'static str) -> Self {
        Self {
            key,
            label,
            default: "false",
            options: &["false", "true"],
        }
    }

    const fn choice(
        key: &'static str,
        label: &'static str,
        default: &'static str,
        options: &'static [&'static str],
    ) -> Self {
        Self {
            key,
            label,
            default,
            options,
        }
    }

    pub fn is_select(&self) -> bool {
        !self.options.is_empty()
    }

    /// 只有 `false / true` 两个值 → 面板用勾选框（比下拉省一次点击）。
    pub fn is_toggle(&self) -> bool {
        self.options == ["false", "true"]
    }
}

/// 一列的映射（**组级**：同组的所有对象共用同一套投影）。
///
/// 为什么是组级而不是"每张表一套"：同组文件来自同一次扫描、同一 reader，列通常一致；
/// 按组存一份既能把"改名 / 丢列 / 改类型"表达完整，又不会随每文件一表膨胀成几十份配置。
/// 真要逐表不同，走「带进编辑器改 SQL」那条路（自写 SQL 以编辑器为准）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ColumnMap {
    /// 源列名（探测结果里的原名）
    pub src: String,
    /// 目标列名（空 = 丢弃；执行前会过 `slug` 之外的合法性检查，见 `sql::check_mapping`）
    #[serde(default)]
    pub to: String,
    /// 目标类型（`None` = 原样；有值 = `TRY_CAST`，坏值变 NULL 而不是整源失败）
    #[serde(default)]
    pub ty: Option<String>,
    /// 保留（`false` = 不进 SELECT；源文件一个字节都不动）
    #[serde(default = "default_true")]
    pub keep: bool,
}

fn default_true() -> bool {
    true
}

impl ColumnMap {
    /// 探测出来的一列 → 默认映射（保留、原名、原类型）。
    pub fn from_probe(column: &ProbeColumn) -> Self {
        Self {
            src: column.name.clone(),
            to: column.name.clone(),
            ty: None,
            keep: true,
        }
    }
}

/// 探测到的一列。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProbeColumn {
    pub name: String,
    /// DuckDB 推出来的类型（`DESCRIBE` 的 `column_type` 原样）
    pub ty: String,
    /// 覆盖度：合并档是"抽样文件里几份有这一列"，单文件档是 `1/1`
    pub coverage: String,
    /// 抽样里类型不一致（合并后可能变 NULL 或被强转）
    pub warn: bool,
}

/// 一个映射目标（= 一个类型组）的探测结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProbeTarget {
    pub kind: GroupKind,
    /// 左栏标题：合并档是派生表名，每文件档是"首个表名 + …"
    pub label: String,
    /// 该组会产出几张对象
    pub object_count: usize,
    pub form: DataForm,
    pub columns: Vec<ProbeColumn>,
    /// 探测出来的冲突（类型不一致 / 缺列），映射步逐条列在表上方（原型 `.mapissues`）
    #[serde(default)]
    pub issues: Vec<String>,
    /// 探测失败的原因（扩展没装 / 文件读不了）；`None` = 探成了
    pub error: Option<String>,
}

/// 试查结果：前 N 行原样搬回面板（原型 `#tryOut` 那张小表）。
///
/// 只用于"看一眼映射落在真数据上对不对"，不做翻页、不进结果集面板。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TryReport {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<String>>,
    /// 「读到 N 行 · M 列（上限 K）」
    pub note: String,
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
                if group.selected_count() == 0 {
                    0
                } else {
                    1
                }
            }
            Self::PerFile | Self::Lines | Self::Whole => group.selected_count(),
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
    /// 用户从这一组里**排除**掉的文件（绝对路径）。
    ///
    /// 组只是分类，导入粒度在文件：扫描到的文件不必然都要读。存排除集而不是选中集，
    /// 重扫时新增的文件因此默认纳入（用户没表态过的新东西不该被静默丢掉）。
    #[serde(default)]
    pub excluded: Vec<String>,
    /// 仅 `Shape::Units` 有意义，且是**权威清单**：单元里出现的文件按单元建表，
    /// 其余文件进「其他」池，按 `pool_mode` 落地（一张都不许丢）。
    pub units: Vec<Unit>,
    /// 仅 `Shape::Units` 有意义：「其他」池的处置（默认每文件一表）。
    #[serde(default)]
    pub pool_mode: PoolMode,
    /// 列映射（空 = `SELECT *`，即原样）。只对表格组（csv / parquet / excel / json）生效；
    /// 文本组的投影由形态（按行 / 整文件）决定，见 `sql`。
    #[serde(default)]
    pub mapping: Vec<ColumnMap>,
    /// 读入参数（`key = value`，只放行 [`GroupKind::param_specs`] 里的键）。
    #[serde(default)]
    pub params: Vec<(String, String)>,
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
            excluded: Vec::new(),
            units: Vec::new(),
            pool_mode: PoolMode::default(),
            mapping: Vec::new(),
            params: Vec::new(),
        }
    }

    /// 这个文件会不会被读（扫描清单 − 排除集）。
    pub fn is_selected(&self, path: &str) -> bool {
        !self.excluded.iter().any(|excluded| excluded == path)
    }

    /// 真正要读的文件（保持扫描顺序）。`files` 只表示"扫到了什么"。
    pub fn selected(&self) -> impl Iterator<Item = &SourceFile> {
        self.files
            .iter()
            .filter(|file| self.is_selected(&file.path))
    }

    /// 真正要读的文件路径（SQL / probe / 安装都读这份）。
    pub fn selected_paths(&self) -> Vec<String> {
        self.selected().map(|file| file.path.clone()).collect()
    }

    /// 真正要读的文件数（组行"已选 / 扫到"的分子）。
    pub fn selected_count(&self) -> usize {
        self.selected().count()
    }

    /// 勾选 / 取消勾选一个文件。取消勾选同时把它从单元里移出——
    /// 单元里留着"不读的文件"等于两套事实，重建时必然打架。
    pub fn set_selected(&mut self, path: &str, on: bool) {
        if on {
            self.excluded.retain(|excluded| excluded != path);
            return;
        }
        if !self.excluded.iter().any(|excluded| excluded == path) {
            self.excluded.push(path.to_string());
        }
        for unit in &mut self.units {
            unit.files.retain(|file| file != path);
        }
    }

    /// 全选 / 全不选。
    pub fn select_all(&mut self) {
        self.excluded.clear();
    }
    pub fn select_none(&mut self) {
        self.excluded = self.files.iter().map(|file| file.path.clone()).collect();
        for unit in &mut self.units {
            unit.files.clear();
        }
    }

    /// 换一份扫描清单（重扫）：排除集里只留仍然存在的路径，新文件默认纳入。
    ///
    /// 返回**消失掉的已选文件数**（调用方据此报一条 issue：不能装作没发生过）。
    pub fn replace_files(&mut self, files: Vec<SourceFile>) -> usize {
        // 「刚才还选着、这次扫不到了」——只有这些值得报一条
        let gone = self
            .files
            .iter()
            .filter(|old| {
                self.is_selected(&old.path) && !files.iter().any(|file| file.path == old.path)
            })
            .count();
        self.excluded
            .retain(|path| files.iter().any(|file| &file.path == path));
        self.files = files;
        // 单元里指向已消失文件的条目一并清掉（否则单元名字还在、文件却没了）
        for unit in &mut self.units {
            unit.files
                .retain(|path| self.files.iter().any(|file| &file.path == path));
        }
        gone
    }

    /// 单元里真正要读的文件（排除集之外）。
    pub fn unit_files(&self, unit: &Unit) -> Vec<String> {
        unit.files
            .iter()
            .filter(|path| self.is_selected(path))
            .cloned()
            .collect()
    }

    /// 一个读入参数的生效值（没设过 → 该 spec 的默认值）。
    pub fn param(&self, spec: &ParamSpec) -> String {
        self.params
            .iter()
            .find(|(key, _)| key == spec.key)
            .map(|(_, value)| value.clone())
            .unwrap_or_else(|| spec.default.to_string())
    }

    /// 写一个读入参数。等于默认值就**删掉**这条（SQL 里不出现 = 跟内核默认走）。
    pub fn set_param(&mut self, key: &str, value: &str) {
        let default = self
            .kind
            .param_specs()
            .iter()
            .find(|spec| spec.key == key)
            .map(|spec| spec.default)
            .unwrap_or("");
        self.params.retain(|(known, _)| known != key);
        if value.trim() != default {
            self.params
                .push((key.to_string(), value.trim().to_string()));
        }
    }

    /// 这张组的产物在 SQL 里怎么投影（映射为空 → `SELECT *`）。
    pub fn mapping_active(&self) -> bool {
        self.mapping.iter().any(|map| map.keep)
            && matches!(
                self.kind,
                GroupKind::Csv | GroupKind::Parquet | GroupKind::Excel | GroupKind::Json
            )
    }
    /// 编进单元的文件（非空单元、且单元里还有被勾选的文件，才算）。
    pub fn units_with_files(&self) -> impl Iterator<Item = &Unit> {
        self.units
            .iter()
            .filter(|unit| unit.files.iter().any(|path| self.is_selected(path)))
    }

    /// 「其他」池：组里没被任何单元收走、且没被排除的文件（保持扫描顺序）。
    pub fn pool(&self) -> Vec<&SourceFile> {
        if !matches!(self.shape, Shape::Units) {
            return Vec::new();
        }
        self.selected()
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
            excludes: vec![
                ".git".to_string(),
                "node_modules".to_string(),
                "target".to_string(),
            ],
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

    /// 生效的组（**有被勾选的文件**、且非"非数据未勾选"）。
    pub fn effective_groups(&self) -> impl Iterator<Item = &GroupDraft> {
        self.groups.iter().filter(move |group| {
            group.selected_count() > 0 && (group.kind != GroupKind::NonData || self.read_non_data)
        })
    }

    /// 全部产物数（"预计 53 张"）。
    pub fn object_count(&self) -> usize {
        self.effective_groups().map(GroupDraft::object_count).sum()
    }

    /// 有没有哪一组显式写了 `encoding`。
    ///
    /// 内核只认 `encoding = 'xxx'` 这个参数名，真正的码表清单在 `encodings` 扩展里；
    /// 没装扩展时读 GBK 会报 `Unsupported encoding`。调用方据此决定要不要先 `ensure`。
    pub fn uses_encoding(&self) -> bool {
        self.groups.iter().any(|group| {
            group
                .params
                .iter()
                .any(|(key, value)| key == "encoding" && !value.trim().is_empty())
        })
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
        Self {
            level: IssueLevel::Info,
            message: message.into(),
        }
    }

    pub fn warn(message: impl Into<String>) -> Self {
        Self {
            level: IssueLevel::Warn,
            message: message.into(),
        }
    }

    pub fn error(message: impl Into<String>) -> Self {
        Self {
            level: IssueLevel::Error,
            message: message.into(),
        }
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

    /// 真正要读的文件总字节（物化体积估算的下界；排除掉的不算）。
    pub fn total_bytes(&self) -> u64 {
        self.groups
            .iter()
            .flat_map(|group| group.selected())
            .map(|file| file.size)
            .sum()
    }

    /// 真正要读的文件数（"已选 N"用这个）。
    pub fn selected_file_count(&self) -> usize {
        self.groups.iter().map(|group| group.selected_count()).sum()
    }

    /// 有没有阻断级问题（"下一步"按钮据此置灰）。
    pub fn has_error(&self) -> bool {
        self.issues
            .iter()
            .any(|issue| issue.level == IssueLevel::Error)
    }
}

/// 被跳过的文件及原因。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkippedFile {
    pub path: String,
    pub reason: String,
}
