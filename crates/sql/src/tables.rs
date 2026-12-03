//! 语句级表引用抽取（发往 DuckDB 前的预检输入侧）。
//!
//! 与 [`super::refs::collect_table_refs`] 的分工：那一份是**编辑器打字期**的顶层原语
//! （只给悬停 / 跳转用，CTE 与子查询不深入）；这一份是**执行前**用的，必须覆盖整棵树：
//!
//! - 顶层 FROM / JOIN，`LATERAL` 内层；
//! - 派生表（`FROM (SELECT …) x`）——递归进去，**别名本身不算表**；
//! - CTE：名字进作用域（含继承自外层的），body 递归收集；引用 CTE 的地方跳过；
//! - `UNION` / `INSERT … SELECT` / `UPDATE … FROM` / `DELETE … USING` / `CTAS` / `CREATE VIEW`；
//! - 表达式里的标量子查询与 `EXISTS`。
//!
//! 表函数（`read_csv(…)` / `range(…)`）不是表，不收集——它们没有别名可校验。
//!
//! 只抽「引用了哪些名字」，判定（存在性 / 歧义 / 候选）归调用方：
//! 语言层不该知道 catalog 的事。

use sqlglot_rust::ast::{
    Expr, InsertSource, SelectItem, SelectStatement, Statement, TableRef, TableSource,
};
use sqlglot_rust::parse;

use super::engine::SqlDialect;
use super::refs::to_inner_dialect;

/// 一条表引用：`parts` 就是原文写了几段（`t` / `schema.t` / `catalog.schema.t`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TablePath {
    pub parts: Vec<String>,
}

impl TablePath {
    /// 末段（表名本身）
    pub fn last(&self) -> &str {
        self.parts.last().map(String::as_str).unwrap_or("")
    }

    /// 原文写了几段（1 = 裸名，≥2 = 带了前缀）
    pub fn depth(&self) -> usize {
        self.parts.len()
    }

    /// 按原样拼回去（报错文案里给用户看的形状）
    pub fn qualified(&self) -> String {
        self.parts.join(".")
    }
}

/// 抽出语句里所有真实表引用（CTE 名 / 派生别名 / 表函数已排除）。
///
/// 解析失败直接把解析器原话返回：预检的错误出口就在这里（执行期的错误留给执行）。
pub fn table_paths(sql: &str, dialect: SqlDialect) -> Result<Vec<TablePath>, String> {
    let statement = parse(sql, to_inner_dialect(dialect)).map_err(|error| error.to_string())?;
    Ok(tables_in(&statement))
}

/// 已解析语句 → 整棵树的表引用（`table_paths` 的解析后入口）
///
/// 表级血缘要同时拿到「读了哪些表」与「写到哪张表」，而目标在 `Statement` 的变体字段上、
/// 不在遍历结果里（`INSERT` 的目标甚至被有意跳过）。所以把遍历本身交出去，让调用方
/// 用同一份 AST 取两边，避免再解析一遍。
pub(crate) fn tables_in(statement: &Statement) -> Vec<TablePath> {
    let mut out = Vec::new();
    collect_statement(statement, &[], &mut out, &mut |_| {});
    out
}

/// 抽出语句里声明的 CTE 名（小写、按出现顺序、去重）。
///
/// 与 [`table_paths`] 共用同一趟整树遍历：CTE 名在 `table_paths` 里只用于建立作用域、
/// 本身不会进结果，这里借同一个 `on_cte` 回调把它交出来。嵌套在派生表 / 子查询 / `UNION`
/// 某一侧的 CTE 也会收集（它们同样是"这条语句的中间资源"）。
pub fn cte_names(sql: &str, dialect: SqlDialect) -> Result<Vec<String>, String> {
    let statement = parse(sql, to_inner_dialect(dialect)).map_err(|error| error.to_string())?;
    let mut names: Vec<String> = Vec::new();
    let mut paths: Vec<TablePath> = Vec::new();
    // `paths` 这里只是遍历的副产品（CTE 名的收集不需要它），不对外
    collect_statement(&statement, &[], &mut paths, &mut |name| push_cte(name, &mut names));
    Ok(names)
}

/// 每个 CTE 声明的输出列（声明顺序；名字保留原文大小写）
///
/// 口径：把 body 重新生成成 SQL，再用 [`super::parser::output_columns`] 取列清单——
/// 与「这条语句的输出列」同一个函数，不另立一套列解析。`SELECT *` 的 CTE 会带 `*`，
/// 调用方自己决定要不要显示（这里不猜、不展开）。
///
/// 解析失败返回空：宁可卡片里没字段，也不编。
pub fn cte_columns(sql: &str, dialect: SqlDialect) -> Vec<(String, Vec<String>)> {
    let inner = to_inner_dialect(dialect);
    let Ok(statement) = parse(sql, inner) else {
        return Vec::new();
    };
    let Some(select) = select_of(&statement) else {
        return Vec::new();
    };
    select
        .ctes
        .iter()
        .map(|cte| {
            let body = sqlglot_rust::generate(cte.query.as_ref(), inner);
            let columns = super::parser::output_columns(&body, dialect).unwrap_or_default();
            (cte.name.clone(), columns)
        })
        .collect()
}

/// CTE 名归一化：小写 + 去重（SQL 标识符大小写不敏感；同名重复声明是语法错，去重只为稳）
fn push_cte(name: &str, out: &mut Vec<String>) {
    let lower = name.to_lowercase();
    if !out.iter().any(|seen| seen == &lower) {
        out.push(lower);
    }
}

/// CTE 名作用域：本层声明的 + 从外层继承的（子查询里引用外层 CTE 是合法写法）
///
/// `on_cte` 是只读旁听口：每遇到一个声明（含嵌套层的）就叫一次，`table_paths` 传空闭包、
/// `cte_names` 用它收集。除了这一处回调，其余行为与"只抽表引用"完全一致。
fn collect_statement(
    statement: &Statement,
    inherited: &[String],
    out: &mut Vec<TablePath>,
    on_cte: &mut dyn FnMut(&str),
) {
    match statement {
        Statement::Select(select) => {
            let mut scope: Vec<String> = inherited.to_vec();
            for cte in &select.ctes {
                on_cte(&cte.name);
                scope.push(cte.name.to_lowercase());
                collect_statement(&cte.query, &scope, out, &mut *on_cte);
            }
            if let Some(from) = &select.from {
                collect_source(&from.source, &scope, out, &mut *on_cte);
            }
            for join in &select.joins {
                collect_source(&join.table, &scope, out, &mut *on_cte);
                if let Some(on) = &join.on {
                    collect_expr(on, &scope, out, &mut *on_cte);
                }
            }
            for item in &select.columns {
                if let SelectItem::Expr { expr, .. } = item {
                    collect_expr(expr, &scope, out, &mut *on_cte);
                }
            }
            if let Some(expr) = &select.where_clause {
                collect_expr(expr, &scope, out, &mut *on_cte);
            }
            for expr in &select.group_by {
                collect_expr(expr, &scope, out, &mut *on_cte);
            }
            if let Some(expr) = &select.having {
                collect_expr(expr, &scope, out, &mut *on_cte);
            }
            for item in &select.order_by {
                collect_expr(&item.expr, &scope, out, &mut *on_cte);
            }
            if let Some(expr) = &select.qualify {
                collect_expr(expr, &scope, out, &mut *on_cte);
            }
            if let Some(expr) = &select.top {
                collect_expr(expr, &scope, out, &mut *on_cte);
            }
            for expr in select.limit.iter().chain(select.offset.iter()) {
                collect_expr(expr, &scope, out, &mut *on_cte);
            }
        }
        Statement::SetOperation(set) => {
            collect_statement(&set.left, inherited, out, &mut *on_cte);
            collect_statement(&set.right, inherited, out, &mut *on_cte);
            for item in &set.order_by {
                collect_expr(&item.expr, inherited, out, &mut *on_cte);
            }
        }
        Statement::Insert(insert) => {
            if let InsertSource::Query(query) = &insert.source {
                collect_statement(query, inherited, out, &mut *on_cte);
            }
        }
        Statement::Update(update) => {
            push_table(&update.table, inherited, out);
            if let Some(from) = &update.from {
                collect_source(&from.source, inherited, out, &mut *on_cte);
            }
            for join in &update.joins {
                collect_source(&join.table, inherited, out, &mut *on_cte);
            }
            for (_, expr) in &update.assignments {
                collect_expr(expr, inherited, out, &mut *on_cte);
            }
            if let Some(expr) = &update.where_clause {
                collect_expr(expr, inherited, out, &mut *on_cte);
            }
        }
        Statement::Delete(delete) => {
            push_table(&delete.table, inherited, out);
            if let Some(using) = &delete.using {
                collect_source(&using.source, inherited, out, &mut *on_cte);
            }
            if let Some(expr) = &delete.where_clause {
                collect_expr(expr, inherited, out, &mut *on_cte);
            }
        }
        Statement::CreateTable(create) => {
            if let Some(query) = &create.as_select {
                collect_statement(query, inherited, out, &mut *on_cte);
            }
        }
        Statement::CreateView(view) => collect_statement(&view.query, inherited, out, &mut *on_cte),
        Statement::Merge(merge) => {
            push_table(&merge.target, inherited, out);
            collect_source(&merge.source, inherited, out, &mut *on_cte);
            collect_expr(&merge.on, inherited, out, &mut *on_cte);
        }
        Statement::Expression(expr) => collect_expr(expr, inherited, out, &mut *on_cte),
        // DDL / 事务 / USE / 命令：没有可校验的表引用
        _ => {}
    }
}

fn collect_source(
    source: &TableSource,
    scope: &[String],
    out: &mut Vec<TablePath>,
    on_cte: &mut dyn FnMut(&str),
) {
    match source {
        TableSource::Table(table) => push_table(table, scope, out),
        TableSource::Subquery { query, .. } => collect_statement(query, scope, out, &mut *on_cte),
        TableSource::Lateral { source } => collect_source(source, scope, out, &mut *on_cte),
        TableSource::Pivot { source, .. } | TableSource::Unpivot { source, .. } => {
            collect_source(source, scope, out, &mut *on_cte)
        }
        TableSource::TableFunction { .. } | TableSource::Unnest { .. } => {}
    }
}

/// 表达式里的标量子查询 / `EXISTS`：递归进嵌套语句，表达式本身不产出表引用。
///
/// `Expr::walk` 只走 `Expr` 树、不进 `Statement`，所以这里不会重复收集。
fn collect_expr(
    expr: &Expr,
    scope: &[String],
    out: &mut Vec<TablePath>,
    on_cte: &mut dyn FnMut(&str),
) {
    expr.walk(&mut |node| {
        match node {
            Expr::Subquery(statement) => collect_statement(statement, scope, out, &mut *on_cte),
            Expr::Exists { subquery, .. } => collect_statement(subquery, scope, out, &mut *on_cte),
            _ => {}
        }
        true
    });
}

/// 一段 `TableRef` → 表引用；裸名且在本层 CTE 作用域里 = 派生表，跳过。
fn push_table(table: &TableRef, scope: &[String], out: &mut Vec<TablePath>) {
    let mut parts: Vec<String> = Vec::new();
    if let Some(catalog) = &table.catalog {
        parts.push(catalog.clone());
    }
    if let Some(schema) = &table.schema {
        parts.push(schema.clone());
    }
    parts.push(table.name.clone());
    if parts.len() == 1 && scope.iter().any(|name| name == &parts[0].to_lowercase()) {
        return;
    }
    out.push(TablePath { parts });
}

/// 一段查询体读了什么：真实表 + 被引用的 CTE 名
///
/// CTE 名单独留在 `ctes` 里：它在血缘图上是「中间集合」节点，与真实表不是同一种东西。
/// 合成进 `tables` 就再也分不出该画哪一层。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Reads {
    pub tables: Vec<TablePath>,
    /// 被引用的 CTE 名（小写、去重、出现顺序）
    pub ctes: Vec<String>,
}

/// 一个 CTE 定义：名字 + 它读的东西
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CteDef {
    pub name: String,
    pub reads: Reads,
}

/// 顶层查询体上的 CTE 定义（声明顺序）
///
/// `WITH … INSERT` 这种写法上游会整段丢掉 WITH 块（`InsertStatement` 没有 `ctes` 字段），
/// 这里自然返回空，由 [`crate::table_lineage`] 出提示——不假装追到了。
pub(crate) fn cte_defs_in(statement: &Statement) -> Vec<CteDef> {
    let Some(select) = select_of(statement) else {
        return Vec::new();
    };
    let mut defs: Vec<CteDef> = Vec::new();
    let mut declared: Vec<String> = Vec::new();
    for cte in &select.ctes {
        // 递归 CTE 会引用自己：把自身也算进可见名，才不会把它当成真实表
        let mut visible = declared.clone();
        visible.push(cte.name.to_lowercase());
        defs.push(CteDef {
            name: cte.name.clone(),
            reads: reads_of(&cte.query, &visible),
        });
        declared.push(cte.name.to_lowercase());
    }
    defs
}

/// 语句「主体」读的东西——CTE 体不算（它们各自算在 [`CteDef`] 里）
///
/// 主体只读 CTE 名时，`tables` 为空、`ctes` 有值：这正是 `WITH c AS (…) SELECT … FROM c`
/// 该有的形状，CTE 体里的表不能算成主体的直接来源。
pub(crate) fn main_reads_in(statement: &Statement) -> Reads {
    match statement {
        Statement::Select(select) => reads_of_body(select),
        Statement::SetOperation(set) => {
            // UNION 两侧各是一段查询体，各自带自己的 CTE 定义
            let mut reads = main_reads_in(&set.left);
            merge_reads(&mut reads, main_reads_in(&set.right));
            reads
        }
        Statement::Insert(_) | Statement::CreateTable(_) | Statement::CreateView(_) => select_of(statement)
            .map(reads_of_body)
            .unwrap_or_default(),
        // UPDATE / DELETE / MERGE：没有可还原的 CTE，整棵树都是读（写入目标由调用方剔除）
        _ => {
            let mut reads = Reads::default();
            for path in tables_in(statement) {
                push_path(&mut reads.tables, path);
            }
            reads
        }
    }
}

/// 去掉 CTE 定义之后的查询体读了什么
fn reads_of_body(select: &SelectStatement) -> Reads {
    let declared: Vec<String> = select
        .ctes
        .iter()
        .map(|cte| cte.name.to_lowercase())
        .collect();
    let mut body = select.clone();
    body.ctes.clear();
    reads_of(&Statement::Select(body), &declared)
}

/// 语句 → 查询体（写入语句往里剥一层；`VALUES` 没有查询体）
pub(crate) fn select_of(statement: &Statement) -> Option<&SelectStatement> {
    match statement {
        Statement::Select(select) => Some(select),
        Statement::Insert(insert) => match &insert.source {
            InsertSource::Query(query) => match query.as_ref() {
                Statement::Select(select) => Some(select),
                _ => None,
            },
            InsertSource::Values(_) | InsertSource::Default => None,
        },
        Statement::CreateTable(create) => match create.as_select.as_deref() {
            Some(Statement::Select(select)) => Some(select),
            _ => None,
        },
        Statement::CreateView(view) => match view.query.as_ref() {
            Statement::Select(select) => Some(select),
            _ => None,
        },
        _ => None,
    }
}

/// 遍历一段语句体：名字落在 `declared` 里的裸名是 CTE 引用，其余是真实表
fn reads_of(query: &Statement, declared: &[String]) -> Reads {
    let mut reads = Reads::default();
    for path in tables_in(query) {
        if path.depth() == 1 {
            let lower = path.last().to_lowercase();
            if declared.iter().any(|name| *name == lower) {
                if !reads.ctes.contains(&lower) {
                    reads.ctes.push(lower);
                }
                continue;
            }
        }
        push_path(&mut reads.tables, path);
    }
    reads
}

/// 同名表只留一份（标识符大小写不敏感）
fn push_path(out: &mut Vec<TablePath>, path: TablePath) {
    let name = path.qualified();
    if !out
        .iter()
        .any(|seen| seen.qualified().eq_ignore_ascii_case(&name))
    {
        out.push(path);
    }
}

fn merge_reads(into: &mut Reads, other: Reads) {
    for path in other.tables {
        push_path(&mut into.tables, path);
    }
    for name in other.ctes {
        if !into.ctes.contains(&name) {
            into.ctes.push(name);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{cte_names, table_paths, TablePath};
    use crate::SqlDialect;

    fn shapes(sql: &str) -> Vec<String> {
        table_paths(sql, SqlDialect::Duckdb)
            .expect("应当能解析")
            .into_iter()
            .map(|path| path.qualified())
            .collect()
    }

    #[test]
    fn plain_from_and_join() {
        assert_eq!(
            shapes("SELECT * FROM orders o JOIN public.customers c ON o.id = c.id"),
            vec!["orders", "public.customers"]
        );
    }

    #[test]
    fn cte_reference_is_not_a_table() {
        assert_eq!(
            shapes("WITH c AS (SELECT id FROM orders) SELECT * FROM c"),
            vec!["orders"],
            "CTE 名不是表；body 里的 orders 才是"
        );
    }

    #[test]
    fn derived_table_alias_is_not_a_table() {
        assert_eq!(
            shapes("SELECT * FROM (SELECT id FROM orders) x JOIN erp.stock s ON x.id = s.id"),
            vec!["orders", "erp.stock"]
        );
    }

    #[test]
    fn set_operation_collects_both_sides() {
        assert_eq!(
            shapes("SELECT * FROM a.orders UNION ALL SELECT * FROM b.orders"),
            vec!["a.orders", "b.orders"]
        );
    }

    #[test]
    fn insert_select_and_update_from() {
        assert_eq!(
            shapes("INSERT INTO t SELECT * FROM src"),
            vec!["src"],
            "写入目标不校验（预检只管读到的表）"
        );
        assert_eq!(
            shapes("UPDATE t SET x = 1 FROM other o WHERE t.id = o.id"),
            vec!["t", "other"]
        );
    }

    #[test]
    fn scalar_subquery_and_exists_are_collected() {
        // 顺序 = 关系层（FROM / JOIN）在前、表达式层（列 / WHERE）在后；预检不看顺序
        assert_eq!(
            shapes("SELECT (SELECT max(x) FROM a) FROM b WHERE EXISTS (SELECT 1 FROM c)"),
            vec!["b", "a", "c"]
        );
    }

    #[test]
    fn table_function_is_skipped() {
        assert_eq!(shapes("SELECT * FROM read_csv('a.csv')"), Vec::<String>::new());
    }

    #[test]
    fn parse_error_is_reported_verbatim() {
        assert!(table_paths("SELECT FROM", SqlDialect::Duckdb).is_err());
    }

    #[test]
    fn path_keeps_the_original_shape() {
        let paths = table_paths("SELECT * FROM shop.main.orders", SqlDialect::Duckdb).unwrap();
        assert_eq!(
            paths,
            vec![TablePath {
                parts: vec![
                    "shop".to_string(),
                    "main".to_string(),
                    "orders".to_string()
                ]
            }]
        );
        assert_eq!(paths[0].depth(), 3);
        assert_eq!(paths[0].last(), "orders");
    }

    #[test]
    fn cte_names_keep_declaration_order() {
        let names = cte_names(
            "WITH Totals AS (SELECT 1), second AS (SELECT * FROM totals) SELECT * FROM second",
            SqlDialect::Duckdb,
        )
        .expect("应当能解析");
        assert_eq!(names, vec!["totals", "second"], "小写 + 声明顺序");
    }

    #[test]
    fn cte_names_reach_nested_scopes() {
        // 派生表里的 CTE 同样是这条语句的中间资源，不能因为不在顶层就丢掉
        // （`inner` 是保留字，这里用 `nested` 避免与 INNER JOIN 撞）
        let names = cte_names(
            "SELECT * FROM (WITH nested AS (SELECT 1) SELECT * FROM nested) x",
            SqlDialect::Duckdb,
        )
        .expect("应当能解析");
        assert_eq!(names, vec!["nested"]);
    }

    #[test]
    fn cte_names_are_empty_without_ctes() {
        assert_eq!(
            cte_names("SELECT * FROM orders", SqlDialect::Duckdb).unwrap(),
            Vec::<String>::new()
        );
    }
}
