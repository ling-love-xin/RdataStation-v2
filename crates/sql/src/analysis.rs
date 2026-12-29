//! sqlglot 高级能力出口（0.11.1 能力释放，2026-11-08）
//!
//! 本模块把 sqlglot-rust 里**已验证可用但此前只有测试探针在用**的六项能力收成
//! 业务可调的公开 API，供编辑器 / 结果面板 / 设置项直接消费：
//!
//! | 能力 | 上游 API | 是否需要表目录 | 本模块出口 |
//! | --- | --- | --- | --- |
//! | 作用域分析 | `optimizer::scope_analysis::build_scope` | 否 | [`scope_report`] |
//! | 类型标注 | `optimizer::annotate_types::annotate_types` | 是（`MappingSchema`） | [`column_types`] |
//! | 列级血缘 | `optimizer::lineage::lineage_sql` | 是（`MappingSchema`） | [`lineage_of_column`] |
//! | AST 差异 | `diff::diff_sql` | 否 | [`diff_summaries`] |
//! | 谓词下推 | `optimizer::pushdown_predicates` | 否 | [`pushdown_sql`] |
//! | 本地计划 | `planner::plan` | 否 | [`plan_summary`] |
//! | 血缘图输出 | `LineageGraph::to_mermaid` / `to_dot` | 是 | [`lineage_diagram`] |
//! | 类型串解析 | `parser::parse_data_type_with_udt` | 否 | [`normalize_type_name`] |
//! | 目录按需查询 | 本模块 [`TableCatalog`]（按 SQL 实际表名要列） | 是 | [`column_types_with`] / [`lineage_diagram_with`] |
//! | 整条优化管线 | `optimizer::optimize` | 否 | [`optimize_sql`] |
//!
//! 另有两个轻量出口：方言时间格式串转换 [`translate_time_format`]（上游
//! `dialects::time::format_time_dialect`）与目标方言兼容性预检
//! [`unsupported_for_target`]（上游 `validate_dialect_support`，0.11.1 新增）。
//!
//! ## 目录按需查询为什么不是上游 `Schema` trait
//!
//! 上游的 `annotate_types` / `lineage` 签名要求**具体类型** `&MappingSchema`，不接受
//! `&dyn Schema`；`Schema` trait 只能拿来做注册（`add_table`），做不到"按需拉取"。
//! 所以对外给 [`TableCatalog`] 回调，内部只按 SQL 里实际出现的表去要列定义，再填进
//! `MappingSchema`——调用方不必先把整库灌成 `Vec<TypedTable>`。
//!
//! ## 口径（与上游/产品一致的边界）
//!
//! - **作用域不需要目录**：`build_scope` 只读 AST，别名映射是解析结果而不是元数据查询，
//!   所以编辑器在没有连接时也能用（补全排序、hover 补充行都走它）。
//! - **类型标注 / 血缘需要目录**：两者都以 `MappingSchema` 为输入，缺目录时上游会给
//!   `Unknown` / 空图——本模块把"目录为空"当作**调用方没元数据**直接返回空，宁缺毋滥
//!   （与 `semantic::diagnose` 的无目录退化同口径）。
//! - **本地计划 ≠ 源库 EXPLAIN**：`plan` 只产出 sqlglot 自建的算子图（`Scan/Filter/Join/...`），
//!   DDL 语句上游直接报不支持（`Planner does not support Discriminant(..)`），本模块如实透传错误。
//! - **谓词下推**只做"把 WHERE 推入派生表/子查询"的等价改写，不做 `unnest` 改写
//!   （后者 NULL 语义与原 SQL 不等价，见 `editor-prototype-design.md` §7.4）。
//!
//! ## 偏好开关
//!
//! 编辑器侧是否启用这些能力由设置项决定（[`AnalysisPrefs`]）。偏好存在进程内原子量里，
//! 由装配层在设置变更时推入（见 `crates/app/src/main.rs` 的 sink 安装），
//! 读侧只做一次 `Relaxed` 载入——语言服务在打字路径上，不引入锁。

use std::sync::atomic::{AtomicBool, Ordering};

use sqlglot_rust::ast::{DataType, SelectItem, Statement, TableRef, TableSource};
use sqlglot_rust::optimizer::scope_analysis::Source;
use sqlglot_rust::schema::MappingSchema;
use sqlglot_rust::{
    AstNode, ChangeAction, Dialect, LineageConfig, LineageNode, Scope, annotate_types, build_scope,
    diff_sql, format_time_dialect, generate, parse, plan, pushdown_predicates,
};

use super::engine::SqlDialect;
use super::refs::to_inner_dialect;

// ===========================================================================
// 偏好开关（设置项 → 原子量 → 语言服务读侧）
// ===========================================================================

/// 编辑器侧的能力开关（默认全开：能力已实测可用，默认给用户看到收益）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AnalysisPrefs {
    /// 打字期语义诊断（未知表 / 未知列）。关掉 = 只跑词法层诊断，省解析开销
    pub semantic_diagnostics: bool,
    /// 代码动作里的「谓词下推」改写
    pub predicate_pushdown: bool,
    /// hover 补一行「来源表」/「列类型」
    pub hover_scope: bool,
}

impl Default for AnalysisPrefs {
    fn default() -> Self {
        Self {
            semantic_diagnostics: true,
            predicate_pushdown: true,
            hover_scope: true,
        }
    }
}

static PREF_SEMANTIC_DIAGNOSTICS: AtomicBool = AtomicBool::new(true);
static PREF_PREDICATE_PUSHDOWN: AtomicBool = AtomicBool::new(true);
static PREF_HOVER_SCOPE: AtomicBool = AtomicBool::new(true);

/// 装配层推送偏好（设置变更时调用；可重复调用）
pub fn set_prefs(prefs: AnalysisPrefs) {
    PREF_SEMANTIC_DIAGNOSTICS.store(prefs.semantic_diagnostics, Ordering::Relaxed);
    PREF_PREDICATE_PUSHDOWN.store(prefs.predicate_pushdown, Ordering::Relaxed);
    PREF_HOVER_SCOPE.store(prefs.hover_scope, Ordering::Relaxed);
}

/// 读侧取当前偏好（打字路径：三次无锁原子读）
#[must_use]
pub fn prefs() -> AnalysisPrefs {
    AnalysisPrefs {
        semantic_diagnostics: PREF_SEMANTIC_DIAGNOSTICS.load(Ordering::Relaxed),
        predicate_pushdown: PREF_PREDICATE_PUSHDOWN.load(Ordering::Relaxed),
        hover_scope: PREF_HOVER_SCOPE.load(Ordering::Relaxed),
    }
}

// ===========================================================================
// 1. 作用域分析（不需要表目录）
// ===========================================================================

/// 一个来源（FROM / JOIN 里的一项）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScopeSource {
    /// 语句里使用的名字（别名优先，与 `Scope::sources` 的键一致）
    pub alias: String,
    /// 真实表名（`schema.table` / `catalog.schema.table` 已拼好）；派生表为空
    pub table: String,
    /// 是否派生来源（子查询 / CTE）
    pub derived: bool,
}

/// 一条语句顶层作用域的摘要
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScopeReport {
    pub sources: Vec<ScopeSource>,
    /// 出现过的列引用，限定列写成 `t.col`，裸列写成 `col`
    pub columns: Vec<String>,
    /// 解析不到任何来源的列（`ColumnRef.table == None`）——语义诊断的同一判据
    pub unqualified_columns: Vec<String>,
    /// 引用外层作用域的列（相关子查询）
    pub external_columns: Vec<String>,
    /// 是否有相关引用
    pub is_correlated: bool,
    /// 派生表 / CTE / 子查询作用域个数（只计数，不展开）
    pub nested_scopes: usize,
}

/// 作用域分析：解析 → `build_scope` → 摘要
///
/// 只读 AST，**不需要表目录**（别名映射来自解析结果）。
pub fn scope_report(sql: &str, dialect: SqlDialect) -> Result<ScopeReport, String> {
    let statement = parse(sql, to_inner_dialect(dialect)).map_err(|e| e.to_string())?;
    Ok(summarize_scope(&build_scope(&statement)))
}

fn summarize_scope(scope: &Scope) -> ScopeReport {
    let mut report = ScopeReport::default();
    for (alias, source) in &scope.sources {
        let (table, derived) = match source {
            Source::Table(table) => (table_path(table), false),
            Source::Scope(_) => (String::new(), true),
        };
        report.sources.push(ScopeSource {
            alias: alias.clone(),
            table,
            derived,
        });
    }
    report
        .sources
        .sort_by(|a, b| (a.derived, &a.alias).cmp(&(b.derived, &b.alias)));

    for column in &scope.columns {
        report.columns.push(match &column.table {
            Some(table) => format!("{table}.{}", column.name),
            None => column.name.clone(),
        });
        if column.table.is_none() {
            report.unqualified_columns.push(column.name.clone());
        }
    }
    for column in &scope.external_columns {
        report.external_columns.push(match &column.table {
            Some(table) => format!("{table}.{}", column.name),
            None => column.name.clone(),
        });
    }
    report.is_correlated = scope.is_correlated;
    report.nested_scopes = scope.derived_table_scopes.len()
        + scope.cte_scopes.len()
        + scope.subquery_scopes.len()
        + scope.union_scopes.len();
    report
}

/// `TableRef` → 限定表名（`catalog.schema.name` 已出现的段拼接，空段跳过）
fn table_path(table: &TableRef) -> String {
    let mut parts: Vec<&str> = Vec::new();
    if let Some(catalog) = &table.catalog {
        parts.push(catalog.as_str());
    }
    if let Some(schema) = &table.schema {
        parts.push(schema.as_str());
    }
    parts.push(table.name.as_str());
    parts.join(".")
}

// ===========================================================================
// 1.5 目录按需查询
// ===========================================================================

/// 目录回调：**按 SQL 里实际出现的表名**要列定义
///
/// 返回 `None` = 目录里没有这张表（与"这张表没有列"区分）；调用方可以走懒加载 / 查库，
/// 不必先把整库灌成 `Vec<TypedTable>`。上游 `Schema` trait 只做注册、且
/// `annotate_types` / `lineage` 只收 `&MappingSchema`，所以按需拉取只能在这一层做。
pub trait TableCatalog {
    /// 一张表的列定义：`(列名, 驱动报的类型名)`；`None` = 目录里没有
    fn columns_of(&self, table: &str) -> Option<Vec<(String, String)>>;

    /// 目录里的**限定名**（`schema.table` / `catalog.schema.table`）
    ///
    /// 血缘的 `source_name` 来自上游，只有表名不含 schema（裸名 `orders`、别名 `o` 都会被
    /// 归一成它）；要给出"这一列到底来自哪张表"就得问目录要限定名。
    /// 默认 `None`：实现方不提供限定名时，调用方保留原样，不编造。
    fn qualified_name_of(&self, _table: &str) -> Option<String> {
        None
    }
}

/// `&[TypedTable]` 的目录适配（旧入口仍走它，调用方不用改）
pub(crate) struct SliceCatalog<'a>(pub(crate) &'a [TypedTable]);

/// 快照式目录 → [`TableCatalog`]（新入口按老口径收 `&[TypedTable]` 时用它）
pub(crate) fn catalog_of(tables: &[TypedTable]) -> SliceCatalog<'_> {
    SliceCatalog(tables)
}

impl TableCatalog for SliceCatalog<'_> {
    fn columns_of(&self, table: &str) -> Option<Vec<(String, String)>> {
        let hit = self
            .0
            .iter()
            .find(|typed| typed.qualified_name == table)
            // SQL 写裸名 `t`、目录里是 `s.t`：按末段匹配
            .or_else(|| {
                self.0
                    .iter()
                    .find(|typed| typed.qualified_name.rsplit('.').next() == Some(table))
            })?;
        Some(hit.columns.clone())
    }

    fn qualified_name_of(&self, table: &str) -> Option<String> {
        let hit = self
            .0
            .iter()
            .find(|typed| typed.qualified_name == table)
            .or_else(|| {
                self.0
                    .iter()
                    .find(|typed| typed.qualified_name.rsplit('.').next() == Some(table))
            })?;
        Some(hit.qualified_name.clone())
    }
}

/// 只按 SQL 实际引用的表去要列定义，填成上游要的 `MappingSchema`
///
/// 目录里没有的表**跳过**（上游会当未知表，这正是"目录不全"该有的表现，不自己编列）。
fn schema_from_catalog(
    dialect: SqlDialect,
    sql: &str,
    catalog: &dyn TableCatalog,
) -> Result<MappingSchema, String> {
    schema_from_catalog_counted(dialect, sql, catalog).map(|(schema, _)| schema)
}

/// 同上，但顺带返回**真正注册进 schema 的表数**
///
/// 星号展开要判「目录一张表都没命中」：那种情况下上游会把 `*` 展成空投影
/// （实测 `SELECT * FROM unknown_table` → `SELECT  FROM unknown_table`），
/// 展开方必须先知道"有没有进过目录"，不能靠 `MappingSchema` 自己数。
pub(crate) fn schema_from_catalog_counted(
    dialect: SqlDialect,
    sql: &str,
    catalog: &dyn TableCatalog,
) -> Result<(MappingSchema, usize), String> {
    let inner = to_inner_dialect(dialect);
    let mut schema = MappingSchema::new(inner);
    let mut seen = std::collections::HashSet::new();
    let mut registered = 0_usize;
    for path in super::tables::table_paths(sql, dialect)? {
        let qualified = path.qualified();
        if !seen.insert(qualified.clone()) {
            continue;
        }
        let Some(columns) = catalog
            .columns_of(&qualified)
            .or_else(|| catalog.columns_of(path.last()))
        else {
            continue;
        };
        let parts: Vec<&str> = path.parts.iter().map(String::as_str).collect();
        let columns: Vec<(String, DataType)> = columns
            .iter()
            .map(|(name, ty)| (name.clone(), parse_type_name(ty, inner)))
            .collect();
        schema
            .replace_table(&parts, columns)
            .map_err(|e| format!("表目录组装失败（{qualified}）：{e}"))?;
        registered += 1;
    }
    Ok((schema, registered))
}

// ===========================================================================
// 2. 类型标注（需要表目录）
// ===========================================================================

/// 调用方给的一张表（列名 + 驱动报的类型名）
///
/// **owned**：调用方的目录快照常要跨线程送进后台任务（hover 就这条路径），
/// 借用式结构在那里活不过 `'static`，所以这里直接收字符串。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TypedTable {
    /// 限定表名（与语句里出现的形式一致即可：`t` / `s.t` / `c.s.t`）
    pub qualified_name: String,
    /// 列定义：`(列名, 类型名)`。类型名按 [`parse_type_name`] 归一
    pub columns: Vec<(String, String)>,
}

/// 一条投影列的实际类型（`annotate_types` 的结果）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypedColumn {
    /// 输出列名（别名优先，退化为表达式文本）
    pub name: String,
    /// 类型标签（见 [`data_type_label`]）
    pub data_type: String,
}

/// 解析 SELECT → 组装 `MappingSchema` → 标注类型 → 取投影列类型
///
/// `tables` 为空 = 调用方没有元数据 → 返回空（宁缺毋滥）。
pub fn column_types(
    sql: &str,
    dialect: SqlDialect,
    tables: &[TypedTable],
) -> Result<Vec<TypedColumn>, String> {
    if tables.is_empty() {
        return Ok(Vec::new());
    }
    column_types_with(sql, dialect, &SliceCatalog(tables))
}

/// 类型标注（目录按需拉取）：只问 SQL 里出现的表
///
/// 目录里查不到的表由上游当未知表处理；一张都没查到 → 结果为空，调用方据此判断
/// "没有元数据"（与旧 `column_types` 的空目录口径一致）。
pub fn column_types_with(
    sql: &str,
    dialect: SqlDialect,
    catalog: &dyn TableCatalog,
) -> Result<Vec<TypedColumn>, String> {
    let inner = to_inner_dialect(dialect);
    let statement = parse(sql, inner).map_err(|e| e.to_string())?;
    let Statement::Select(select) = &statement else {
        return Ok(Vec::new());
    };
    let schema = schema_from_catalog(dialect, sql, catalog)?;
    let annotations = annotate_types(&statement, &schema);

    Ok(select
        .columns
        .iter()
        .filter_map(|item| match item {
            SelectItem::Expr { expr, alias, .. } => {
                let data_type = annotations.get_type(expr)?;
                Some(TypedColumn {
                    // 没别名时用**表达式文本**（`amount` / `SUM(amount)`）：调用方拿它跟
                    // 悬停词 / 结果列名对得上；`{:?}` 是结构体调试串，用户看不懂也匹配不上
                    name: alias
                        .clone()
                        .unwrap_or_else(|| node_text(&AstNode::Expr(expr.clone()))),
                    data_type: data_type_label(data_type),
                })
            }
            // `*` / `t.*` 的展开要按目录，交给调用方（本模块只报表达式列）
            SelectItem::Wildcard | SelectItem::QualifiedWildcard { .. } => None,
        })
        .collect())
}

/// 类型串 → `ast::DataType`：交给上游解析器，而不是手写 match
///
/// 旧实现是 18 条 `match` + `Text` 兜底，两个真实缺陷：`varchar(255)` 的长度被丢掉、
/// 自定义域类型（`my_domain`）被错标成 TEXT。上游 `parse_data_type_with_udt` 认长度/精度，
/// 认不出的类型按 `UserDefined` **原样保留**（不再假装它是 TEXT）。
fn parse_type_name(name: &str, dialect: Dialect) -> DataType {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return DataType::Text;
    }
    sqlglot_rust::parse_data_type_with_udt(trimmed, dialect)
        .unwrap_or_else(|_| DataType::UserDefined(trimmed.to_string()))
}

/// 类型串规范化（对外出口）：驱动 / 目录报的类型名 → 展示用规范标签
///
/// 只出 `String`，不把上游 `DataType` 漏出 crate；口径与 [`data_type_label`] 一致。
#[must_use]
pub fn normalize_type_name(name: &str, dialect: SqlDialect) -> String {
    data_type_label(&parse_type_name(name, to_inner_dialect(dialect)))
}

/// 类型 → 展示标签（只覆盖驱动常见类型，其余退化为 Debug 文本）
#[must_use]
pub fn data_type_label(data_type: &DataType) -> String {
    match data_type {
        DataType::TinyInt => "TINYINT".to_string(),
        DataType::SmallInt => "SMALLINT".to_string(),
        DataType::Int => "INT".to_string(),
        DataType::BigInt => "BIGINT".to_string(),
        DataType::Float | DataType::Real => "FLOAT".to_string(),
        DataType::Double => "DOUBLE".to_string(),
        DataType::Decimal { precision, scale } => match (precision, scale) {
            (Some(p), Some(s)) => format!("DECIMAL({p},{s})"),
            (Some(p), None) => format!("DECIMAL({p})"),
            _ => "DECIMAL".to_string(),
        },
        DataType::Varchar(length) => match length {
            Some(n) => format!("VARCHAR({n})"),
            None => "VARCHAR".to_string(),
        },
        DataType::Char(length) => match length {
            Some(n) => format!("CHAR({n})"),
            None => "CHAR".to_string(),
        },
        DataType::Text | DataType::String => "TEXT".to_string(),
        DataType::Boolean => "BOOLEAN".to_string(),
        DataType::Date => "DATE".to_string(),
        DataType::DateTime => "DATETIME".to_string(),
        DataType::Time { .. } => "TIME".to_string(),
        DataType::Timestamp { with_tz, .. } => {
            if *with_tz {
                "TIMESTAMPTZ".to_string()
            } else {
                "TIMESTAMP".to_string()
            }
        }
        DataType::Blob => "BLOB".to_string(),
        // 自定义域 / 未知类型：保留名字本身。`format!("{other:?}")` 会输出
        // `UserDefined("my_domain")` 这种开发者串，用户看不懂，也不能拿去做匹配
        DataType::UserDefined(name) | DataType::Unknown(name) => name.to_uppercase(),
        other => format!("{other:?}"),
    }
}

// ===========================================================================
// 3. 列级血缘（需要表目录）
// ===========================================================================

/// 血缘图的一跳（从输出列往源头走）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineageStep {
    /// 节点名（`total` / `SUM(amount)` / `o.amount`）
    pub name: String,
    /// 所属来源（表名 / CTE 名；表达式节点为空）
    pub source: String,
    /// 深度（0 = 输出列本身）
    pub depth: usize,
}

/// 追一条输出列的列级血缘（`column` 是输出列名或别名）
///
/// 纯表达式列（`amount * 2 AS doubled`）不靠目录也能追出结构；要穿透到**源表列**
/// （`source_name` 非空）才需要目录。所以不再"没目录就返回空"。
pub fn lineage_of_column(
    sql: &str,
    dialect: SqlDialect,
    column: &str,
    tables: &[TypedTable],
) -> Result<Vec<LineageStep>, String> {
    lineage_of_column_with(sql, dialect, column, &SliceCatalog(tables))
}

/// 追一条输出列的列级血缘（目录按需拉取：只问 SQL 里出现的表）
///
/// 与 [`lineage_of_column`] 的差别只在目录来源：那个吃一份 `&[TypedTable]` 快照，
/// 这个吃 [`TableCatalog`]——会话目录（`Catalog`）直接实现它，能穿透到基表列、
/// 给出 `schema.table` 限定名，也才能展开 `SELECT *`。
pub fn lineage_of_column_with(
    sql: &str,
    dialect: SqlDialect,
    column: &str,
    catalog: &dyn TableCatalog,
) -> Result<Vec<LineageStep>, String> {
    // 扁平出口从**归一后的图**出：这里若直接走 `lineage_graph_with`，行里会残留别名
    // （`amount（o）`），与同一面板里图的标签（`shop.orders.amount`）对不上。
    let lineage = column_lineage_with(sql, dialect, column, catalog)?;
    Ok(lineage
        .nodes
        .iter()
        .map(|node| LineageStep {
            name: node.name.clone(),
            source: node.source.clone().unwrap_or_default(),
            depth: node.depth,
        })
        .collect())
}

// ===========================================================================
// 3.5 血缘图输出（mermaid / dot）
// ===========================================================================

/// 血缘图：**图**给界面（mermaid / dot），扁平 [`LineageStep`] 给逐行列表
///
/// 旧出口把上游的图拍平成 `Vec<LineageStep>`，把现成的 `to_mermaid` / `to_dot` 丢了；
/// 血缘面板要画图就得再用这层。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineageDiagram {
    /// mermaid 流程图（可直接贴进文档 / 面板 / Markdown 预览）
    pub mermaid: String,
    /// Graphviz dot（要离线出图或接 dot 渲染时用）
    pub dot: String,
    /// 这条链路上游到的表（去重后的全限定名）
    pub tables: Vec<String>,
    /// 这条链路上游到的列（节点名）
    pub columns: Vec<String>,
}

/// 列级血缘图（目录来自 `&[TypedTable]`，旧调用不用改签名）
pub fn lineage_diagram(
    sql: &str,
    dialect: SqlDialect,
    column: &str,
    tables: &[TypedTable],
) -> Result<LineageDiagram, String> {
    lineage_diagram_with(sql, dialect, column, &SliceCatalog(tables))
}

/// 列级血缘图（目录按需拉取：只问 SQL 里出现的表）
pub fn lineage_diagram_with(
    sql: &str,
    dialect: SqlDialect,
    column: &str,
    catalog: &dyn TableCatalog,
) -> Result<LineageDiagram, String> {
    let graph = lineage_graph_with(sql, dialect, column, catalog)?;
    Ok(LineageDiagram {
        mermaid: graph.to_mermaid(),
        dot: graph.to_dot(),
        tables: graph.source_tables(),
        columns: graph
            .source_columns()
            .into_iter()
            .map(|node| node.name.clone())
            .collect(),
    })
}

/// 上游血缘图（**私有**：`LineageGraph` 是外部类型，不出 crate）
fn lineage_graph_with(
    sql: &str,
    dialect: SqlDialect,
    column: &str,
    catalog: &dyn TableCatalog,
) -> Result<sqlglot_rust::LineageGraph, String> {
    let inner = to_inner_dialect(dialect);
    let schema = schema_from_catalog(dialect, sql, catalog)?;
    let config = LineageConfig {
        dialect: inner,
        trim_qualifiers: true,
        sources: Default::default(),
    };
    sqlglot_rust::lineage_sql(column, sql, &schema, &config).map_err(|e| e.to_string())
}

// ===========================================================================
// 3.6 结构化血缘图（给界面画图；只到"节点 + 边"，不含像素）
// ===========================================================================

/// 血缘节点的语义类别（界面按它分色；不含坐标）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColumnNodeKind {
    /// 输出列（图的根）
    Output,
    /// 中间表达式 / 聚合 / 子查询列
    Expression,
    /// 基表列（叶子；`source` 是它所在的表 / CTE）
    Source,
}

/// 血缘图的一个节点
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColumnNode {
    /// 节点名（`total` / `SUM(amount)` / `amount`）
    pub name: String,
    /// 所属来源（表 / CTE 名；表达式节点为空）
    ///
    /// 有目录时**已归一成限定表名**（`shop.orders`）；`derived = true` 时这里是 CTE / 派生表名，
    /// 不是真实表——界面不能把它标成「基表」。
    pub source: Option<String>,
    /// `source` 是否来自 CTE / 子查询（派生来源）而不是真实表
    pub derived: bool,
    /// 距离输出列几跳（0 = 输出列本身）
    pub depth: usize,
    pub kind: ColumnNodeKind,
    /// 该节点在 AST 里的原始表达式（生成 SQL 文本）。上游 `LineageNode::expression` 一直有，
    /// 之前在这一层被丢掉；界面拿它显示「这个字段是怎么算出来的」
    pub expression: Option<String>,
    /// 投影别名（`SUM(x) AS total` 的 `total`）；根节点的 `name` 通常就是别名
    pub alias: Option<String>,
}

/// 一条有向边：`from` 依赖 `to`（`from` 更靠近输出列，`to` 更靠近源头）
///
/// 用下标而不是节点名：同名节点可能出现在不同表上（`a.id` / `b.id`），
/// 按名字连边会把两条独立的链并成一条。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ColumnEdge {
    pub from: usize,
    pub to: usize,
}

/// 一条列血缘的**图**——保留上游的树形，不拍平
///
/// `lineage_of_column` 的扁平出口仍在（逐行列表要它），但画图必须用这份：
/// `SUM(amount * qty)` 有两个上游，拍平后两个源头会变成顺序两行、汇合关系丢失。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColumnLineage {
    /// 起点列名（点「血缘」时光标所在的那一列）
    pub column: String,
    pub nodes: Vec<ColumnNode>,
    pub edges: Vec<ColumnEdge>,
}

impl ColumnLineage {
    /// 源头所在的表 / CTE（去重，按出现顺序）
    pub fn sources(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for node in &self.nodes {
            if let Some(source) = &node.source
                && !out.contains(source)
            {
                out.push(source.clone());
            }
        }
        out
    }

    /// Mermaid 流程图（导出 / 面板源码档用）
    ///
    /// 与图**同源**：标签取归一后的 `source`（`shop.orders.amount`），不像上游 `to_mermaid`
    /// 那样只给 `o.amount`——面板里的图与贴出去的源码必须是同一份说法。
    /// 方向沿用上游：`flowchart BT`，源在下、输出在上，边从源指向输出。
    pub fn to_mermaid(&self) -> String {
        let mut out = String::from("flowchart BT\n");
        for (index, node) in self.nodes.iter().enumerate() {
            out.push_str(&format!("  n{index}[\"{}\"]\n", mermaid_label(node)));
        }
        for edge in &self.edges {
            // `from` 更靠近输出列：边写 `to --> from`
            out.push_str(&format!("  n{} --> n{}\n", edge.to, edge.from));
        }
        out
    }
}

/// 图节点标签：有真实来源就带上限定前缀
fn mermaid_label(node: &ColumnNode) -> String {
    match (&node.source, node.derived) {
        (Some(source), false) if node.kind == ColumnNodeKind::Source => {
            format!("{source}.{}", node.name)
        }
        // 派生来源（CTE / 子查询）标清楚，不冒充表名
        (Some(source), true) if node.kind == ColumnNodeKind::Source => {
            format!("{source} · {}", node.name)
        }
        _ => node.name.clone(),
    }
}

/// 列级血缘图（保留树形；目录来自 `&[TypedTable]`，旧调用不用改签名）
pub fn column_lineage(
    sql: &str,
    dialect: SqlDialect,
    column: &str,
    tables: &[TypedTable],
) -> Result<ColumnLineage, String> {
    column_lineage_with(sql, dialect, column, &SliceCatalog(tables))
}

/// 列级血缘图（目录按需拉取：只问 SQL 里出现的表）
///
/// 结构化图与 [`lineage_diagram_with`] 的区别：这里的**返回值**归调用方，节点已经做过
/// 来源归一（别名 `o` → `shop.orders`），界面照它画就行，不必再自己查作用域。
///
/// 另外会**穿透 CTE**：sqlglot 的 lineage 在「引用 CTE」处止步（节点是 `cs.amount`），
/// 这里拿 CTE 定义 SQL 再跑一次，把链接回 CTE 体里那一层（`sales.amount`）。
/// 接不上（CTE 体里没这一列 / 解析失败）就保持原样，绝不假装追到了。
pub fn column_lineage_with(
    sql: &str,
    dialect: SqlDialect,
    column: &str,
    catalog: &dyn TableCatalog,
) -> Result<ColumnLineage, String> {
    let mut seen: Vec<(String, String)> = Vec::new();
    let mut lineage = deep_column_lineage(
        sql,
        dialect,
        column,
        catalog,
        &CteBodies::default(),
        &mut seen,
    )?;
    // 一个节点可能来自 CTE 体、却带着那一层的别名（`s`）：穿透之后统一再归一一次，
    // 否则界面上会同时出现 `sales` 和 `s` 两张"表"
    requalify(&mut lineage, sql, dialect, catalog);
    Ok(lineage)
}

/// CTE 体 SQL：名字（小写）→ body 文本
type CteBodies = std::collections::HashMap<String, String>;

/// 穿透层数上限：两层 CTE 到真实表，留余量给嵌套；同时兜住递归 CTE
const MAX_CTE_DEPTH: usize = 8;

/// 一层语句的列血缘，然后把其中所有「引用 CTE」的节点接回 CTE 体
fn deep_column_lineage(
    sql: &str,
    dialect: SqlDialect,
    column: &str,
    catalog: &dyn TableCatalog,
    inherited: &CteBodies,
    seen: &mut Vec<(String, String)>,
) -> Result<ColumnLineage, String> {
    let mut lineage = base_column_lineage(sql, dialect, column, catalog)?;
    if seen.len() >= MAX_CTE_DEPTH {
        return Ok(lineage);
    }

    let inner = to_inner_dialect(dialect);
    let mut bodies = inherited.clone();
    for (name, body) in own_cte_bodies(sql, inner) {
        bodies.insert(name, body);
    }
    if bodies.is_empty() {
        return Ok(lineage);
    }
    let aliases = cte_aliases(sql, inner, &bodies);

    // 一轮只接一个节点：接完可能露出更深一层的 CTE 引用，循环直到没有可接的
    let mut done: Vec<usize> = Vec::new();
    loop {
        let next = lineage
            .nodes
            .iter()
            .enumerate()
            .position(|(index, node)| !done.contains(&index) && penetrable(node, &aliases));
        let Some(index) = next else { break };
        done.push(index);

        let source = lineage.nodes[index].source.clone().unwrap_or_default();
        let Some(cte_name) = aliases.get(&source.to_lowercase()).cloned() else {
            continue;
        };
        let Some(body) = bodies.get(&cte_name).cloned() else {
            continue;
        };
        let column_name = lineage.nodes[index].name.clone();
        let key = (cte_name.clone(), column_name.to_lowercase());
        if seen.contains(&key) {
            // 递归 CTE：这一层的上游就是它自己，不再展开
            continue;
        }

        seen.push(key);
        let result = deep_column_lineage(&body, dialect, &column_name, catalog, &bodies, seen);
        seen.pop();

        // 不管能不能往下接，名字都从别名换成 CTE 名：`cs` → `customer_sales`。
        // 接不上（CTE 体里没这一列 / 窗口套聚合解析不了）就留成 CTE 边界，界面照实说。
        if let Some(node) = lineage.nodes.get_mut(index) {
            node.source = Some(cte_name.clone());
        }
        if let Ok(upstream) = result {
            splice(&mut lineage, index, upstream);
        }
    }

    canonicalize(&mut lineage);
    Ok(lineage)
}

/// 一层语句的原始血缘（不经穿透）：解析一次、归一来源
fn base_column_lineage(
    sql: &str,
    dialect: SqlDialect,
    column: &str,
    catalog: &dyn TableCatalog,
) -> Result<ColumnLineage, String> {
    let graph = lineage_graph_with(sql, dialect, column, catalog)?;
    let mut lineage = structured_lineage(&graph.node, column, to_inner_dialect(dialect));
    // 归一失败不影响图本身：作用域分析挂了（语法半截）就保留上游给的裸名
    if let Ok(scope) = scope_report(sql, dialect) {
        normalize_sources(&mut lineage, &scope, catalog);
    }
    Ok(lineage)
}

/// 这个节点是不是一个「引用 CTE」的叶子
fn penetrable(node: &ColumnNode, aliases: &std::collections::HashMap<String, String>) -> bool {
    node.derived
        && node
            .source
            .as_deref()
            .map(|source| aliases.contains_key(&source.to_lowercase()))
            .unwrap_or(false)
}

/// 本条语句自己声明的 CTE：名字（小写）→ body SQL
fn own_cte_bodies(sql: &str, inner: Dialect) -> Vec<(String, String)> {
    let Ok(statement) = parse(sql, inner) else {
        return Vec::new();
    };
    let Some(select) = super::tables::select_of(&statement) else {
        return Vec::new();
    };
    select
        .ctes
        .iter()
        .map(|cte| (cte.name.to_lowercase(), generate(cte.query.as_ref(), inner)))
        .collect()
}

/// 本条语句里「别名 → CTE 名」的映射（`FROM customer_sales cs` → `cs` → `customer_sales`）
///
/// 只看主查询体的 FROM / JOIN：血缘节点上的 `source` 就是这两处的别名。
fn cte_aliases(
    sql: &str,
    inner: Dialect,
    bodies: &CteBodies,
) -> std::collections::HashMap<String, String> {
    let mut aliases = std::collections::HashMap::new();
    let Ok(statement) = parse(sql, inner) else {
        return aliases;
    };
    let Some(select) = super::tables::select_of(&statement) else {
        return aliases;
    };
    let mut refs: Vec<&TableRef> = Vec::new();
    if let Some(from) = &select.from {
        push_table_ref(&from.source, &mut refs);
    }
    for join in &select.joins {
        push_table_ref(&join.table, &mut refs);
    }
    for table in refs {
        let name = table.name.to_lowercase();
        if !bodies.contains_key(&name) {
            continue;
        }
        let alias = table.alias.as_deref().unwrap_or(&table.name).to_lowercase();
        aliases.insert(alias, name);
    }
    aliases
}

fn push_table_ref<'a>(source: &'a TableSource, out: &mut Vec<&'a TableRef>) {
    match source {
        TableSource::Table(table) => out.push(table),
        TableSource::Lateral { source }
        | TableSource::Pivot { source, .. }
        | TableSource::Unpivot { source, .. } => push_table_ref(source, out),
        TableSource::Subquery { .. }
        | TableSource::TableFunction { .. }
        | TableSource::Unnest { .. } => {}
    }
}

/// 把一段上游链接到 `at` 上
///
/// 上游的根就是「CTE 体里这一列」：它带表达式时留成一层（界面上就是
/// `customer_sales.month_accum` 之后那一步 `SUM(s.amount) OVER (...)`），
/// 没表达式就直接接上去，不添空壳节点。
fn splice(lineage: &mut ColumnLineage, at: usize, upstream: ColumnLineage) {
    if upstream.nodes.is_empty() {
        return;
    }
    let start = lineage.nodes.len();
    let keep_root = upstream.nodes[0].expression.is_some();
    let mut anchor = at;
    if keep_root {
        let mut root = upstream.nodes[0].clone();
        root.kind = ColumnNodeKind::Expression;
        lineage.nodes.push(root);
        lineage.edges.push(ColumnEdge {
            from: at,
            to: start,
        });
        anchor = start;
    }
    for node in upstream.nodes.iter().skip(1) {
        lineage.nodes.push(node.clone());
    }
    // 上游 index 0 要么落在 start（留根），要么被丢掉；index i 落在 base + i - 1
    let base = start + usize::from(keep_root);
    for edge in &upstream.edges {
        let to = base + edge.to.saturating_sub(1);
        let from = if edge.from == 0 {
            anchor
        } else {
            base + edge.from - 1
        };
        lineage.edges.push(ColumnEdge { from, to });
    }
}

/// 别名 → 真实表名：主语句与每个 CTE 体各取一遍（递归 CTE 由层数上限兜住）
fn alias_tables(
    sql: &str,
    dialect: SqlDialect,
    out: &mut std::collections::HashMap<String, String>,
    depth: usize,
) {
    if depth > MAX_CTE_DEPTH {
        return;
    }
    if let Ok(scope) = scope_report(sql, dialect) {
        for source in &scope.sources {
            if source.derived || source.table.is_empty() {
                continue;
            }
            let alias = source.alias.to_lowercase();
            if alias != source.table.to_lowercase() {
                out.insert(alias, source.table.clone());
            }
        }
    }
    for (_, body) in own_cte_bodies(sql, to_inner_dialect(dialect)) {
        alias_tables(&body, dialect, out, depth + 1);
    }
}

/// 穿透收尾：把还留着别名的节点换成真实表名
fn requalify(
    lineage: &mut ColumnLineage,
    sql: &str,
    dialect: SqlDialect,
    catalog: &dyn TableCatalog,
) {
    let mut aliases = std::collections::HashMap::new();
    alias_tables(sql, dialect, &mut aliases, 0);
    if aliases.is_empty() {
        return;
    }
    for node in &mut lineage.nodes {
        let Some(source) = node.source.as_deref() else {
            continue;
        };
        let Some(table) = aliases.get(&source.to_lowercase()).cloned() else {
            continue;
        };
        let qualified = catalog.qualified_name_of(&table).unwrap_or(table);
        node.source = Some(qualified);
    }
}

/// 收口：同名同源的节点合并、重复边去掉、深度按「从输出列往下几跳」重算
///
/// 合并不是可选项：`CASE` 里同一个列被引用两次、两条分支各自展开 CTE，都会让同一张表的
/// 同一列出现多份；不合并的话树面板会重复三遍同样的枝。
fn canonicalize(lineage: &mut ColumnLineage) {
    let mut merged: Vec<ColumnNode> = Vec::new();
    let mut mapping: Vec<usize> = Vec::with_capacity(lineage.nodes.len());
    for node in &lineage.nodes {
        let existing = merged.iter().position(|seen| {
            seen.kind == node.kind
                && seen.name.eq_ignore_ascii_case(&node.name)
                && seen.source == node.source
        });
        match existing {
            Some(index) => mapping.push(index),
            None => {
                mapping.push(merged.len());
                merged.push(node.clone());
            }
        }
    }
    lineage.nodes = merged;

    let mut edges: Vec<ColumnEdge> = Vec::new();
    for edge in &lineage.edges {
        let from = mapping[edge.from];
        let to = mapping[edge.to];
        if from == to {
            continue;
        }
        if !edges.iter().any(|seen| seen.from == from && seen.to == to) {
            edges.push(ColumnEdge { from, to });
        }
    }
    lineage.edges = edges;

    // 深度：从 0 号节点（输出列）往下逐层取最小跳数，环由轮数上限兜住
    let mut depths = vec![usize::MAX; lineage.nodes.len()];
    if depths.is_empty() {
        return;
    }
    depths[0] = 0;
    for _ in 0..lineage.nodes.len() {
        let mut changed = false;
        for edge in &lineage.edges {
            if depths[edge.from] == usize::MAX {
                continue;
            }
            let candidate = depths[edge.from] + 1;
            if candidate < depths[edge.to] {
                depths[edge.to] = candidate;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    for (node, depth) in lineage.nodes.iter_mut().zip(depths) {
        node.depth = if depth == usize::MAX { 0 } else { depth };
    }
}

fn structured_lineage(root: &LineageNode, column: &str, dialect: Dialect) -> ColumnLineage {
    let mut out = ColumnLineage {
        column: column.to_string(),
        nodes: Vec::new(),
        edges: Vec::new(),
    };
    walk_lineage(root, None, dialect, &mut out);
    out
}

fn walk_lineage(
    node: &LineageNode,
    parent: Option<usize>,
    dialect: Dialect,
    out: &mut ColumnLineage,
) {
    let index = out.nodes.len();
    let kind = match parent {
        // 根永远是输出列：它的 `source_name` 可能指向子查询，但语义仍是"被查的那一列"
        None => ColumnNodeKind::Output,
        // 叶子 + 有来源 = 真正落到表上的那一段；还有下游说明是 CTE / 子查询里的列
        Some(_) if node.downstream.is_empty() && node.source_name.is_some() => {
            ColumnNodeKind::Source
        }
        Some(_) => ColumnNodeKind::Expression,
    };
    out.nodes.push(ColumnNode {
        name: node.name.clone(),
        source: node.source_name.clone(),
        derived: false,
        depth: node.depth,
        kind,
        expression: node
            .expression
            .as_ref()
            .map(|expr| generate(&Statement::Expression(expr.clone()), dialect)),
        alias: node.alias.clone(),
    });
    if let Some(parent) = parent {
        out.edges.push(ColumnEdge {
            from: parent,
            to: index,
        });
    }
    for child in &node.downstream {
        walk_lineage(child, Some(index), dialect, out);
    }
}

/// 把上游的 `source_name`（别名 / 裸表名）换成"用户认得出来"的名字
///
/// 两种修法：
/// - 顶层来源命中作用域 → 别名换成限定表名；`derived` 的（CTE / 子查询）**只打标记不改名**，
///   界面据 `derived` 标成「CTE · t」而不是「基表 · t」；
/// - 没命中作用域（多半是 CTE 内层语句的裸表名）→ 问目录要限定名，问不到就保持原样。
fn normalize_sources(lineage: &mut ColumnLineage, scope: &ScopeReport, catalog: &dyn TableCatalog) {
    for node in &mut lineage.nodes {
        let Some(source) = node.source.clone() else {
            continue;
        };
        let scoped = scope.sources.iter().find(|known| known.alias == source);
        match scoped {
            Some(known) if known.derived => node.derived = true,
            Some(known) if !known.table.is_empty() => {
                let qualified = catalog
                    .qualified_name_of(&known.table)
                    .unwrap_or_else(|| known.table.clone());
                node.source = Some(qualified);
            }
            _ => {
                if let Some(qualified) = catalog.qualified_name_of(&source) {
                    node.source = Some(qualified);
                }
            }
        }
    }
}

// ===========================================================================
// 4. AST 差异
// ===========================================================================

/// 一处语句差异（只描述动作与位置，不丢 AST）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangeSummary {
    /// `插入` / `删除` / `移动` / `替换` / `保留`
    pub action: &'static str,
    /// 变动节点的文本（插入/删除/替换/移动给新文本，保留给原文）
    pub detail: String,
    /// 是否属于结构性改动（供调用方过滤噪音：`Keep` 一律 false）
    pub structural: bool,
}

/// 两条 SQL 的 AST 级差异（不含 `Keep` 之外的逐节点对比噪音：`Keep` 一并返回，调用方自筛）
pub fn diff_summaries(
    source_sql: &str,
    target_sql: &str,
    dialect: SqlDialect,
) -> Result<Vec<ChangeSummary>, String> {
    let changes =
        diff_sql(source_sql, target_sql, to_inner_dialect(dialect)).map_err(|e| e.to_string())?;
    Ok(changes
        .into_iter()
        .map(|change| match change {
            ChangeAction::Insert(node) => ChangeSummary {
                action: "插入",
                detail: node_text(&node),
                structural: true,
            },
            ChangeAction::Remove(node) => ChangeSummary {
                action: "删除",
                detail: node_text(&node),
                structural: true,
            },
            ChangeAction::Move(before, after) => ChangeSummary {
                action: "移动",
                detail: format!("{} → {}", node_text(&before), node_text(&after)),
                structural: true,
            },
            ChangeAction::Update(before, after) => ChangeSummary {
                action: "替换",
                detail: format!("{} → {}", node_text(&before), node_text(&after)),
                structural: true,
            },
            ChangeAction::Keep(before, _) => ChangeSummary {
                action: "保留",
                detail: node_text(&before),
                structural: false,
            },
        })
        .collect())
}

/// `AstNode` → 一行文本（表达式/投影项直接生成 SQL，语句整体生成）
///
/// 供转译回执复用：台账要显示“这一处到底改了什么”，只有 `AstNode` 的 `Debug` 不够。
pub(crate) fn node_text(node: &sqlglot_rust::AstNode) -> String {
    use sqlglot_rust::AstNode;
    match node {
        AstNode::Statement(statement) => generate(statement, Dialect::Ansi),
        AstNode::Expr(expr) => generate(&Statement::Expression(expr.clone()), Dialect::Ansi),
        AstNode::SelectItem(item) => match item {
            SelectItem::Expr { expr, alias, .. } => match alias {
                Some(alias) => format!(
                    "{} AS {alias}",
                    generate(&Statement::Expression(expr.clone()), Dialect::Ansi)
                ),
                None => generate(&Statement::Expression(expr.clone()), Dialect::Ansi),
            },
            SelectItem::Wildcard => "*".to_string(),
            SelectItem::QualifiedWildcard { table } => format!("{table}.*"),
        },
        other => format!("{other:?}"),
    }
}

// ===========================================================================
// 5. 谓词下推
// ===========================================================================

/// 把 WHERE 谓词下推进派生表/子查询，返回改写后的 SQL（原方言重新生成）
pub fn pushdown_sql(sql: &str, dialect: SqlDialect) -> Result<String, String> {
    let inner = to_inner_dialect(dialect);
    let statement = parse(sql, inner).map_err(|e| e.to_string())?;
    let rewritten: Statement = pushdown_predicates(statement);
    Ok(generate(&rewritten, inner))
}

// ===========================================================================
// 5.5 整条优化管线
// ===========================================================================

/// 跑上游 `optimize` 全管线，返回改写后的 SQL（原方言重新生成）
///
/// 与 [`pushdown_sql`] 的差别：那个只做谓词下推；这个连**常量折叠、布尔化简、
/// 子查询展开**一起做（上游 `optimizer::optimize` 的四段）。上游返回 `Err` 时原样透传，
/// 不自己吞掉——"改了但没告诉你"比"没改"更糟。
pub fn optimize_sql(sql: &str, dialect: SqlDialect) -> Result<String, String> {
    let inner = to_inner_dialect(dialect);
    let statement = parse(sql, inner).map_err(|e| e.to_string())?;
    let optimized = sqlglot_rust::optimizer::optimize(statement).map_err(|e| e.to_string())?;
    Ok(generate(&optimized, inner))
}

// ===========================================================================
// 6. 本地计划
// ===========================================================================

/// 本地计划摘要（**不是**源库 EXPLAIN）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanSummary {
    /// 算子个数
    pub step_count: usize,
    /// 算子图（mermaid，可直接贴进文档/UI）
    pub mermaid: String,
}

/// sqlglot 自建计划；DDL / 非查询语句上游直接报不支持，错误原样透传
pub fn plan_summary(sql: &str, dialect: SqlDialect) -> Result<PlanSummary, String> {
    let statement = parse(sql, to_inner_dialect(dialect)).map_err(|e| e.to_string())?;
    let plan = plan(&statement).map_err(|e| e.to_string())?;
    Ok(PlanSummary {
        step_count: plan.len(),
        mermaid: plan.to_mermaid(),
    })
}

/// 本地计划的一步（结构来自上游 `Plan`，标签在这里拼——上游的 `step_label` 是私有的）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanStep {
    /// 算子下标（= 上游拓扑序里的位置；依赖恒小于自己）
    pub id: usize,
    /// 算子类型原文（`Scan` / `Filter` / …，不翻译：它同时是筛选与断言的键）
    pub kind: String,
    /// 一行标签（表名 / 列数 / 连接类型，够画树用）
    pub label: String,
    /// 依赖的算子下标
    pub dependencies: Vec<usize>,
}

/// 本地计划图
///
/// **不是源库 EXPLAIN**：这是 sqlglot 在内存里按 AST 自建的算子图，不执行 SQL、不连库。
/// 想要数据库自己的计划，走执行通道的 `EXPLAIN`（结果集里的那份才是真的）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanGraph {
    pub steps: Vec<PlanStep>,
    /// 产出最终结果的算子下标
    pub root: usize,
    /// 同一张图的 mermaid（导出 / 贴文档用，与界面画的树同源）
    pub mermaid: String,
}

/// 本地计划图；与 [`plan_summary`] 同源，只是把结构也交出来（面板要画树，光有 mermaid 不够）
pub fn plan_graph(sql: &str, dialect: SqlDialect) -> Result<PlanGraph, String> {
    let statement = parse(sql, to_inner_dialect(dialect)).map_err(|e| e.to_string())?;
    let plan = plan(&statement).map_err(|e| e.to_string())?;
    let slice = plan.steps();
    // `StepId` 的内层下标是私有的，只有 `Display` 露出来。这里按**指针身份**反查下标，
    // 不去解析 `step_N` 这种展示串——改展示格式不该弄坏计划面板。
    let index_of = |id: sqlglot_rust::StepId| -> Option<usize> {
        let target = plan.get(id)?;
        slice.iter().position(|step| std::ptr::eq(step, target))
    };
    let mut steps = Vec::with_capacity(slice.len());
    for (index, step) in slice.iter().enumerate() {
        steps.push(PlanStep {
            id: index,
            kind: step.kind().to_string(),
            label: plan_step_label(step),
            dependencies: step
                .dependencies()
                .iter()
                .filter_map(|dep| index_of(*dep))
                .collect(),
        });
    }
    let root = index_of(plan.root()).ok_or_else(|| "计划里没有根算子".to_string())?;
    Ok(PlanGraph {
        steps,
        root,
        mermaid: plan.to_mermaid(),
    })
}

/// 一步算子的标签（对齐上游 `step_label` 的口径：Scan 带表名与下推谓词，其余带规模）
fn plan_step_label(step: &sqlglot_rust::Step) -> String {
    use sqlglot_rust::Step;
    match step {
        Step::Scan {
            table,
            alias,
            predicate,
            ..
        } => {
            let name = alias.as_deref().unwrap_or(table.as_str());
            if predicate.is_some() {
                format!("Scan({name} + filter)")
            } else {
                format!("Scan({name})")
            }
        }
        Step::Filter { .. } => "Filter".to_string(),
        Step::Project { projections, .. } => format!("Project({} 列)", projections.len()),
        Step::Aggregate {
            group_by,
            aggregations,
            ..
        } => format!(
            "Aggregate({} 组 / {} 聚合)",
            group_by.len(),
            aggregations.len()
        ),
        Step::Sort { order_by, .. } => format!("Sort({} 键)", order_by.len()),
        Step::Join { join_type, .. } => format!("Join({join_type:?})"),
        Step::Limit { .. } => "Limit".to_string(),
        Step::SetOperation { op, all, .. } => {
            format!("SetOp({op:?}{})", if *all { " ALL" } else { "" })
        }
        Step::Distinct { .. } => "Distinct".to_string(),
    }
}

// ===========================================================================
// 7. 方言时间格式串转换 / 目标方言兼容性预检
// ===========================================================================

/// 时间格式串在两种方言之间转换（如 MySQL `%Y-%m-%d` → Postgres `YYYY-MM-DD`）
#[must_use]
pub fn translate_time_format(format: &str, from: SqlDialect, to: SqlDialect) -> String {
    format_time_dialect(format, to_inner_dialect(from), to_inner_dialect(to))
}

/// 目标方言不支持的结构（空 = 可安全转译）
///
/// 上游 `validate_dialect_support`（0.11.1 新增）：转译前先问一句，比事后给用户
/// 一个语义变了的 SQL 好。
pub fn unsupported_for_target(sql: &str, target: SqlDialect) -> Result<Vec<String>, String> {
    let statement = parse(sql, to_inner_dialect(target)).map_err(|e| e.to_string())?;
    match sqlglot_rust::validate_dialect_support(&statement, to_inner_dialect(target)) {
        Ok(()) => Ok(Vec::new()),
        Err(error) => Ok(vec![error.to_string()]),
    }
}

#[cfg(test)]
mod tests;
