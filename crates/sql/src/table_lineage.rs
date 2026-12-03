//! 表级血缘：一条语句「读了哪些表 → 写到哪张表」。
//!
//! 与列级血缘（[`crate::column_lineage`]）的分工：那一份回答「这一列从哪来」，
//! 本模块回答「这张表由哪些表产出」。两个粒度共用同一份 AST，不读目录、不执行 SQL。
//!
//! # 口径
//!
//! - **只吃单条语句**。多语句由上层（`editor-services`）切分并让用户选一条，
//!   本模块不做跨语句串联：`CREATE TABLE t AS …` 里的 `t` 在这条语句内就是目标表。
//! - **目标三种来源**：`INSERT INTO` / `UPDATE` / `DELETE` / `MERGE INTO` /
//!   `CREATE TABLE … AS SELECT` / `CREATE VIEW` 的目标是**真实表**（实线）；
//!   纯 `SELECT` / `UNION` 没有写入目标，固定挂一个虚拟节点 [`RESULT_SET`]（虚线）。
//! - **`UPDATE` / `DELETE` / `MERGE` 的目标不算来源**：遍历会把它们当读表收进来
//!   （它们确实被读），但表级血缘里「`t` 读自己再写自己」是噪音，所以按名字剔除。
//! - **CTE 与派生表别名不是表**：沿用 [`crate::tables`] 的判定。
//! - 表函数（`read_csv(…)`）不是表，不收集。
//!
//! # 与「SQL 资源」面板的分工
//!
//! 资源面板给清单与用量（用到哪些表/列、各出现几处）；本模块只给流向，不重复列清单。

use sqlglot_rust::ast::{Statement, TableRef};
use sqlglot_rust::parse;

use super::engine::SqlDialect;
use super::refs::to_inner_dialect;
use super::split::split_statements;
use super::tables::tables_in;

/// 纯查询的固定虚拟目标：不是库里的表，UI 用虚线 / 异色标明
pub const RESULT_SET: &str = "结果集";

/// 一条语句的种类（表级血缘的图注与语句选择器都用它）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatementKind {
    Select,
    Insert,
    Update,
    Delete,
    Merge,
    CreateTableAs,
    CreateView,
    /// DDL / 事务 / 命令 / 解析失败：没有表级血缘可言
    Other,
}

impl StatementKind {
    /// 图注与选择器里的短标签（全大写，和 SQL 关键字同一套说法）
    pub fn label(self) -> &'static str {
        match self {
            StatementKind::Select => "SELECT",
            StatementKind::Insert => "INSERT",
            StatementKind::Update => "UPDATE",
            StatementKind::Delete => "DELETE",
            StatementKind::Merge => "MERGE",
            StatementKind::CreateTableAs => "CTAS",
            StatementKind::CreateView => "CREATE VIEW",
            StatementKind::Other => "其他",
        }
    }

    /// 这条语句是否真的有写入目标（决定图注措辞，不决定画法）
    pub fn writes(self) -> bool {
        matches!(
            self,
            StatementKind::Insert
                | StatementKind::Update
                | StatementKind::Delete
                | StatementKind::Merge
                | StatementKind::CreateTableAs
                | StatementKind::CreateView
        )
    }
}

/// 节点种类：真实表 / 虚拟结果集
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TableNodeKind {
    Table,
    ResultSet,
}

/// 图里的一个表节点
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableNode {
    /// 限定名（`schema.table` 已拼好）；虚拟结果集用 [`RESULT_SET`]
    pub name: String,
    pub kind: TableNodeKind,
}

/// 一条边：`from`（来源表）→ `to`（目标）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TableEdge {
    pub from: usize,
    pub to: usize,
    /// `true` = 真实写入（实线）；`false` = 只进结果集（虚线）
    pub written: bool,
}

/// 表级血缘图
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableLineage {
    pub kind: StatementKind,
    pub nodes: Vec<TableNode>,
    pub edges: Vec<TableEdge>,
    /// 目标在 `nodes` 里的下标（永远是最后一个）
    pub target: usize,
    /// 口径缺口（面板必须原样显示，不许静默补齐）
    ///
    /// 目前只有一个来源：`WITH … INSERT/UPDATE/DELETE/MERGE`。上游 0.11.2 的
    /// `InsertStatement` **没有 `ctes` 字段**，WITH 块在解析时整段丢弃
    /// （实测：`table_paths` 只剩 CTE 名、`cte_names` 为空），于是 CTE 名被当成真实表、
    /// CTE 体里的表收不到。
    pub note: Option<String>,
}

impl TableLineage {
    /// 来源表个数（不含目标）
    pub fn source_count(&self) -> usize {
        self.nodes.len().saturating_sub(1)
    }

    /// 目标是虚拟结果集（纯查询）
    pub fn into_result_set(&self) -> bool {
        self.nodes
            .get(self.target)
            .is_some_and(|node| node.kind == TableNodeKind::ResultSet)
    }

    /// Mermaid 流程图（导出 / 面板源码档用）
    ///
    /// 与列级血缘同方向（`flowchart BT`：目标在上、来源在下）。写入实线 `-->`，
    /// 结果集虚线 `-.->`——虚线是"这不是一张表"的唯一硬标记，颜色是可选的第二层。
    pub fn to_mermaid(&self) -> String {
        let mut out = String::from("flowchart BT\n");
        for (index, node) in self.nodes.iter().enumerate() {
            match node.kind {
                TableNodeKind::Table => {
                    out.push_str(&format!("  n{index}[\"{}\"]\n", node.name));
                }
                // 圆角节点：一眼区分"虚拟结果集"与真实表
                TableNodeKind::ResultSet => {
                    out.push_str(&format!("  n{index}(\"{}\")\n", node.name));
                }
            }
        }
        for edge in &self.edges {
            let arrow = if edge.written { "-->" } else { "-.->" };
            out.push_str(&format!("  n{} {arrow} n{}\n", edge.from, edge.to));
        }
        out
    }
}

/// 单条语句的表级血缘
pub fn table_lineage(sql: &str, dialect: SqlDialect) -> Result<TableLineage, String> {
    let statement = parse(sql, to_inner_dialect(dialect)).map_err(|error| error.to_string())?;
    Ok(graph_of(&statement, Some(sql)))
}

/// 已解析语句 → 图（`parse` 只调一次，JSON 侧要复用时可绕过字符串入口）
///
/// `text` 只用来判断"这条语句是不是以 WITH 开头"——那是 CTE 定义被上游丢掉的唯一信号；
/// 传 `None` 表示调用方没有原文，这时不做这项判断（也不会出 note）。
fn graph_of(statement: &Statement, text: Option<&str>) -> TableLineage {
    let kind = kind_of(statement);
    let target = target_of(statement);

    // 来源：整棵树的表引用，去掉目标自身、按名字去重（大小写不敏感）
    let mut sources: Vec<String> = Vec::new();
    for path in tables_in(statement) {
        let name = path.qualified();
        if target
            .as_deref()
            .is_some_and(|target| target.eq_ignore_ascii_case(&name))
        {
            continue;
        }
        if !sources.iter().any(|seen| seen.eq_ignore_ascii_case(&name)) {
            sources.push(name);
        }
    }

    let mut nodes: Vec<TableNode> = sources
        .iter()
        .map(|name| TableNode {
            name: name.clone(),
            kind: TableNodeKind::Table,
        })
        .collect();
    let (target_index, written) = match target {
        Some(name) => {
            nodes.push(TableNode {
                name,
                kind: TableNodeKind::Table,
            });
            (nodes.len() - 1, true)
        }
        None => {
            nodes.push(TableNode {
                name: RESULT_SET.to_string(),
                kind: TableNodeKind::ResultSet,
            });
            (nodes.len() - 1, false)
        }
    };
    let edges = (0..sources.len())
        .map(|from| TableEdge {
            from,
            to: target_index,
            written,
        })
        .collect();
    TableLineage {
        kind,
        nodes,
        edges,
        target: target_index,
        note: dropped_cte_note(statement, kind, text),
    }
}

/// `WITH … INSERT/UPDATE/DELETE/MERGE`：上游把 CTE 定义丢了，图只是近似，必须说出来
fn dropped_cte_note(
    statement: &Statement,
    kind: StatementKind,
    text: Option<&str>,
) -> Option<String> {
    let Some(text) = text else { return None };
    if !starts_with_with(text) {
        return None;
    }
    // 目标语句本身不带 CTE（`Select` 的 ctes 才是解析到的那一份）
    if !kind.writes() || kind == StatementKind::CreateView || kind == StatementKind::CreateTableAs {
        return None;
    }
    // 目标语句自己带着 CTE：说明这一版解析器保住了定义，不用提示
    if let Statement::Insert(insert) = statement {
        if let sqlglot_rust::ast::InsertSource::Query(query) = &insert.source {
            if let Statement::Select(select) = query.as_ref() {
                if !select.ctes.is_empty() {
                    return None;
                }
            }
        }
    }
    Some(
        "这条语句以 WITH 开头，但上游解析器不保留 INSERT/UPDATE/DELETE/MERGE 上的 CTE 定义：\
         CTE 名可能被当成真实表、CTE 体里的表收不到。要完整结果，请把 CTE 展开成子查询"
            .to_string(),
    )
}

/// 原文（跳过空白与注释）是否以 `WITH` 开头
fn starts_with_with(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut index = 0usize;
    while index < bytes.len() {
        match bytes[index] {
            byte if byte.is_ascii_whitespace() => index += 1,
            b'-' if bytes.get(index + 1) == Some(&b'-') => {
                while index < bytes.len() && bytes[index] != b'\n' {
                    index += 1;
                }
            }
            b'/' if bytes.get(index + 1) == Some(&b'*') => {
                index += 2;
                while index < bytes.len() && !(bytes[index] == b'*' && bytes.get(index + 1) == Some(&b'/')) {
                    index += 1;
                }
                index = (index + 2).min(bytes.len());
            }
            _ => break,
        }
    }
    text[index..]
        .get(..4)
        .is_some_and(|head| head.eq_ignore_ascii_case("with"))
}

/// 语句种类
fn kind_of(statement: &Statement) -> StatementKind {
    match statement {
        Statement::Select(_) | Statement::SetOperation(_) => StatementKind::Select,
        Statement::Insert(_) => StatementKind::Insert,
        Statement::Update(_) => StatementKind::Update,
        Statement::Delete(_) => StatementKind::Delete,
        Statement::Merge(_) => StatementKind::Merge,
        // 没有 AS SELECT 的 CREATE TABLE 只是建表，没有数据来源
        Statement::CreateTable(create) if create.as_select.is_some() => StatementKind::CreateTableAs,
        Statement::CreateView(_) => StatementKind::CreateView,
        _ => StatementKind::Other,
    }
}

/// 写入目标（限定名）；纯查询与 DDL 为 `None`
fn target_of(statement: &Statement) -> Option<String> {
    match statement {
        Statement::Insert(insert) => Some(table_name(&insert.table)),
        Statement::Update(update) => Some(table_name(&update.table)),
        Statement::Delete(delete) => Some(table_name(&delete.table)),
        Statement::Merge(merge) => Some(table_name(&merge.target)),
        Statement::CreateTable(create) if create.as_select.is_some() => {
            Some(table_name(&create.table))
        }
        Statement::CreateView(view) => Some(table_name(&view.name)),
        _ => None,
    }
}

/// `TableRef` → 限定名（与 `tables::TablePath::qualified` 同一拼法）
fn table_name(table: &TableRef) -> String {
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

/// 语句选择器的一行：用户要挑「看哪条 SQL」时看到的东西
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatementBrief {
    /// 0-based 序号（面板上显示时 +1）
    pub index: usize,
    /// 起始行（1-based）
    pub line: usize,
    /// 原文里的字节区间（下半段「按范围重算」直接用）
    pub start: usize,
    pub end: usize,
    pub kind: StatementKind,
    /// 首行预览（截到 60 字，够认出来是哪条）
    pub preview: String,
    /// 写入目标（没有就是 `None`，纯查询在面板上显示「→ 结果集」）
    pub target: Option<String>,
}

/// 语句清单（多语句文档的选择器数据；解析失败的语句 `kind = Other`，仍然列出来）
pub fn statement_briefs(sql: &str, dialect: SqlDialect) -> Vec<StatementBrief> {
    split_statements(sql)
        .into_iter()
        .enumerate()
        .map(|(index, statement)| {
            let text = statement.text(sql);
            match parse(text, to_inner_dialect(dialect)) {
                Ok(parsed) => StatementBrief {
                    index,
                    line: statement.line,
                    start: statement.start,
                    end: statement.end,
                    kind: kind_of(&parsed),
                    preview: preview_of(text),
                    target: target_of(&parsed),
                },
                Err(_) => StatementBrief {
                    index,
                    line: statement.line,
                    start: statement.start,
                    end: statement.end,
                    kind: StatementKind::Other,
                    preview: preview_of(text),
                    target: None,
                },
            }
        })
        .collect()
}

/// 首行预览：按字符截断（不按字节，避免切坏中文）
fn preview_of(text: &str) -> String {
    const LIMIT: usize = 60;
    let first = text.lines().find(|line| !line.trim().is_empty()).unwrap_or("");
    let trimmed = first.trim();
    if trimmed.chars().count() <= LIMIT {
        return trimmed.to_string();
    }
    let head: String = trimmed.chars().take(LIMIT).collect();
    format!("{head}…")
}

#[cfg(test)]
mod tests {
    use super::{
        RESULT_SET, StatementKind, TableLineage, TableNodeKind, statement_briefs, table_lineage,
    };
    use crate::SqlDialect;

    fn graph(sql: &str) -> TableLineage {
        table_lineage(sql, SqlDialect::Duckdb).expect("应当能解析")
    }

    fn names(lineage: &TableLineage) -> Vec<String> {
        lineage.nodes.iter().map(|node| node.name.clone()).collect()
    }

    #[test]
    fn insert_select_has_a_solid_edge_to_the_target() {
        let lineage = graph("INSERT INTO dw.fact SELECT * FROM shop.orders");
        assert_eq!(names(&lineage), vec!["shop.orders", "dw.fact"]);
        assert_eq!(lineage.kind, StatementKind::Insert);
        assert!(lineage.edges.iter().all(|edge| edge.written), "真实写入走实线");
        assert_eq!(lineage.source_count(), 1);
        let mermaid = lineage.to_mermaid();
        assert!(mermaid.contains("--> "), "实线箭头：{mermaid}");
        assert!(!mermaid.contains("-.->"), "有真实目标时不该出现虚线：{mermaid}");
    }

    #[test]
    fn a_plain_select_lands_on_the_result_set() {
        let lineage = graph("SELECT * FROM a JOIN b ON a.id = b.id");
        assert_eq!(names(&lineage), vec!["a", "b", RESULT_SET]);
        assert!(lineage.into_result_set());
        assert_eq!(lineage.nodes[lineage.target].kind, TableNodeKind::ResultSet);
        assert!(lineage.edges.iter().all(|edge| !edge.written));
        assert!(
            lineage.to_mermaid().contains("-.-> "),
            "结果集走虚线：{}",
            lineage.to_mermaid()
        );
    }

    #[test]
    fn update_target_is_not_a_source() {
        let lineage = graph("UPDATE t SET x = 1 FROM other o WHERE t.id = o.id");
        assert_eq!(names(&lineage), vec!["other", "t"], "目标只出现一次");
        assert_eq!(lineage.nodes[lineage.target].name, "t");
        assert!(lineage.edges.iter().all(|edge| edge.written));
    }

    #[test]
    fn with_select_keeps_cte_names_out_of_the_graph() {
        let lineage = graph("WITH c AS (SELECT id FROM orders) SELECT * FROM c");
        assert_eq!(names(&lineage), vec!["orders", RESULT_SET]);
    }

    #[test]
    fn with_insert_loses_the_cte_bodies_and_says_so() {
        // 上游实测：`WITH … INSERT` 的 WITH 块在解析时被整段丢弃（`InsertStatement` 没有
        // `ctes` 字段），所以 `c` 会被当成真实表、`shop.orders` 收不到
        let lineage = graph("WITH c AS (SELECT id FROM orders) INSERT INTO t SELECT * FROM c");
        assert_eq!(names(&lineage), vec!["c", "t"], "c 被当成真实表（不该假装追到了 orders）");
        assert!(
            lineage.note.as_deref().is_some_and(|note| note.contains("CTE")),
            "必须在图上说明 CTE 体没解析到"
        );
    }

    #[test]
    fn a_normal_insert_carries_no_note() {
        let lineage = graph("INSERT INTO t SELECT * FROM a");
        assert!(lineage.note.is_none());
    }

    #[test]
    fn create_table_as_select_writes_the_new_table() {
        let lineage = graph("CREATE TABLE t AS SELECT * FROM src");
        assert_eq!(lineage.kind, StatementKind::CreateTableAs);
        assert_eq!(names(&lineage), vec!["src", "t"]);
        assert!(lineage.edges.iter().all(|edge| edge.written));
    }

    #[test]
    fn plain_create_table_has_no_flow() {
        let lineage = graph("CREATE TABLE t (id INT)");
        assert_eq!(lineage.kind, StatementKind::Other);
        assert_eq!(names(&lineage), vec![RESULT_SET], "没有数据来源，只剩结果集");
        assert!(lineage.edges.is_empty());
    }

    #[test]
    fn delete_using_keeps_the_using_tables() {
        let lineage = graph("DELETE FROM t USING o WHERE t.id = o.id");
        assert_eq!(lineage.kind, StatementKind::Delete);
        assert_eq!(names(&lineage), vec!["o", "t"]);
    }

    #[test]
    fn duplicate_sources_collapse() {
        let lineage = graph(
            "SELECT * FROM orders o JOIN orders o2 ON o.id = o2.id WHERE o.id IN (SELECT id FROM orders)",
        );
        assert_eq!(names(&lineage), vec!["orders", RESULT_SET], "同名表只画一个节点");
    }

    #[test]
    fn briefs_list_every_statement_with_kind_and_target() {
        let sql = "INSERT INTO t SELECT * FROM a;\n\nSELECT * FROM b;";
        let briefs = statement_briefs(sql, SqlDialect::Duckdb);
        assert_eq!(briefs.len(), 2);
        assert_eq!(briefs[0].kind, StatementKind::Insert);
        assert_eq!(briefs[0].target.as_deref(), Some("t"));
        assert_eq!(briefs[0].line, 1);
        assert!(briefs[0].preview.starts_with("INSERT INTO t"));
        assert_eq!(briefs[1].kind, StatementKind::Select);
        assert_eq!(briefs[1].target, None);
        assert_eq!(briefs[1].line, 3);
        // 区间能切回原文，下半段按范围重算时直接用
        assert_eq!(&sql[briefs[1].start..briefs[1].end], "SELECT * FROM b");
    }

    #[test]
    fn a_broken_statement_still_gets_a_row() {
        let briefs = statement_briefs("SELECT FROM;", SqlDialect::Duckdb);
        assert_eq!(briefs.len(), 1);
        assert_eq!(briefs[0].kind, StatementKind::Other);
        assert!(briefs[0].preview.starts_with("SELECT FROM"));
    }
}
