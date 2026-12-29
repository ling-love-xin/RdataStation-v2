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
//! - **CTE 是中间节点**：`WITH a AS (SELECT … FROM t) SELECT … FROM a` 画成
//!   `t → a → 目标`，CTE 不当真实表、也不被折叠掉——它一旦聚合或改名，用户看到的列
//!   与源表就对不上，这一层正是解释差异的地方。派生表别名仍然不是节点。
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
use super::tables::{cte_defs_in, main_reads_in};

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

/// 节点种类：真实表 / CTE（中间集合，不落库）/ 虚拟结果集
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TableNodeKind {
    Table,
    /// `WITH` 声明的中间集合：读它的表在左边，它再往右喂给下游
    Cte,
    ResultSet,
}

/// 图里的一个表节点
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableNode {
    /// 限定名（`schema.table` 已拼好）；CTE 用声明的名字；虚拟结果集用 [`RESULT_SET`]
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
    /// 真实来源表个数（不含目标、不含 CTE）
    pub fn source_count(&self) -> usize {
        self.nodes
            .iter()
            .enumerate()
            .filter(|(index, node)| *index != self.target && node.kind == TableNodeKind::Table)
            .count()
    }

    /// CTE 中间节点个数
    pub fn cte_count(&self) -> usize {
        self.nodes
            .iter()
            .filter(|node| node.kind == TableNodeKind::Cte)
            .count()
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
    /// 进结果集虚线 `-.->`——虚线是"这不是一张表"的唯一硬标记，颜色是可选的第二层。
    /// CTE 用六边形节点：形状本身就说明它是中间集合，不靠颜色。
    pub fn to_mermaid(&self) -> String {
        let mut out = String::from("flowchart BT\n");
        for (index, node) in self.nodes.iter().enumerate() {
            match node.kind {
                TableNodeKind::Table => {
                    out.push_str(&format!("  n{index}[\"{}\"]\n", node.name));
                }
                TableNodeKind::Cte => {
                    out.push_str(&format!("  n{index}{{{{\"{}\"}}}}\n", node.name));
                }
                // 圆角节点：一眼区分"虚拟结果集"与真实表
                TableNodeKind::ResultSet => {
                    out.push_str(&format!("  n{index}(\"{}\")\n", node.name));
                }
            }
        }
        for edge in &self.edges {
            let dashed = self
                .nodes
                .get(edge.to)
                .is_some_and(|node| node.kind == TableNodeKind::ResultSet);
            let arrow = if dashed { "-.->" } else { "-->" };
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
    let defs = cte_defs_in(statement);
    let main = main_reads_in(statement);

    let mut nodes: Vec<TableNode> = Vec::new();
    let mut edges: Vec<TableEdge> = Vec::new();

    // CTE 名：小写 → 声明时的写法（边指向 CTE 时取节点名用）
    let declared: Vec<(String, String)> = defs
        .iter()
        .map(|def| (def.name.to_lowercase(), def.name.clone()))
        .collect();

    // 第一层：CTE 定义。上游表 → CTE，CTE → CTE（前向引用已声明的）
    for def in &defs {
        let to = node_index(&mut nodes, &def.name, TableNodeKind::Cte);
        for table in &def.reads.tables {
            let from = node_index(&mut nodes, &table.qualified(), TableNodeKind::Table);
            push_edge(&mut edges, from, to, false);
        }
        for name in &def.reads.ctes {
            let Some((_, written)) = declared.iter().find(|(lower, _)| lower == name) else {
                continue;
            };
            let from = node_index(&mut nodes, written, TableNodeKind::Cte);
            // 递归 CTE 读到自己是正常写法，不画自环
            if from != to {
                push_edge(&mut edges, from, to, false);
            }
        }
    }

    // 第二层：主体读的东西 → 目标
    let mut sources: Vec<usize> = Vec::new();
    for table in &main.tables {
        let name = table.qualified();
        if target
            .as_deref()
            .is_some_and(|target| target.eq_ignore_ascii_case(&name))
        {
            continue;
        }
        sources.push(node_index(&mut nodes, &name, TableNodeKind::Table));
    }
    for name in &main.ctes {
        if let Some((_, written)) = declared.iter().find(|(lower, _)| lower == name) {
            // 同一张表/同一个 CTE 被主体引用多次，只画一条边
            let index = node_index(&mut nodes, written, TableNodeKind::Cte);
            if !sources.contains(&index) {
                sources.push(index);
            }
        }
    }

    let (target_index, written) = match target {
        Some(name) => {
            // 目标与某个来源同名时（少见）复用那张卡，不造一个同名节点
            let index = node_index(&mut nodes, &name, TableNodeKind::Table);
            (index, true)
        }
        None => {
            nodes.push(TableNode {
                name: RESULT_SET.to_string(),
                kind: TableNodeKind::ResultSet,
            });
            (nodes.len() - 1, false)
        }
    };
    for from in sources {
        push_edge(&mut edges, from, target_index, written);
    }

    TableLineage {
        kind,
        nodes,
        edges,
        target: target_index,
        note: dropped_cte_note(statement, kind, text),
    }
}

/// 按名字取节点下标，没有就追加（同一种 kind 才算同一个节点）
fn node_index(nodes: &mut Vec<TableNode>, name: &str, kind: TableNodeKind) -> usize {
    if let Some(index) = nodes
        .iter()
        .position(|node| node.kind == kind && node.name.eq_ignore_ascii_case(name))
    {
        return index;
    }
    nodes.push(TableNode {
        name: name.to_string(),
        kind,
    });
    nodes.len() - 1
}

/// 加一条边；重复的（同 from / 同 to）只留一条
fn push_edge(edges: &mut Vec<TableEdge>, from: usize, to: usize, written: bool) {
    if edges.iter().any(|edge| edge.from == from && edge.to == to) {
        return;
    }
    edges.push(TableEdge { from, to, written });
}

/// `WITH … INSERT/UPDATE/DELETE/MERGE`：上游把 CTE 定义丢了，图只是近似，必须说出来
fn dropped_cte_note(
    statement: &Statement,
    kind: StatementKind,
    text: Option<&str>,
) -> Option<String> {
    let text = text?;
    if !starts_with_with(text) {
        return None;
    }
    // 目标语句本身不带 CTE（`Select` 的 ctes 才是解析到的那一份）
    if !kind.writes() || kind == StatementKind::CreateView || kind == StatementKind::CreateTableAs {
        return None;
    }
    // 目标语句自己带着 CTE：说明这一版解析器保住了定义，不用提示
    if let Statement::Insert(insert) = statement
        && let sqlglot_rust::ast::InsertSource::Query(query) = &insert.source
        && let Statement::Select(select) = query.as_ref()
        && !select.ctes.is_empty()
    {
        return None;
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
                while index < bytes.len()
                    && !(bytes[index] == b'*' && bytes.get(index + 1) == Some(&b'/'))
                {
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
        Statement::CreateTable(create) if create.as_select.is_some() => {
            StatementKind::CreateTableAs
        }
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
    let first = text
        .lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("");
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

    /// 边按 `from -> to` 的名字列出（排序后比较，画法不依赖节点顺序）
    fn edge_names(lineage: &TableLineage) -> Vec<String> {
        let mut out: Vec<String> = lineage
            .edges
            .iter()
            .map(|edge| {
                format!(
                    "{} -> {}",
                    lineage.nodes[edge.from].name, lineage.nodes[edge.to].name
                )
            })
            .collect();
        out.sort();
        out
    }

    #[test]
    fn insert_select_has_a_solid_edge_to_the_target() {
        let lineage = graph("INSERT INTO dw.fact SELECT * FROM shop.orders");
        assert_eq!(names(&lineage), vec!["shop.orders", "dw.fact"]);
        assert_eq!(lineage.kind, StatementKind::Insert);
        assert!(
            lineage.edges.iter().all(|edge| edge.written),
            "真实写入走实线"
        );
        assert_eq!(lineage.source_count(), 1);
        let mermaid = lineage.to_mermaid();
        assert!(mermaid.contains("--> "), "实线箭头：{mermaid}");
        assert!(
            !mermaid.contains("-.->"),
            "有真实目标时不该出现虚线：{mermaid}"
        );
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
    fn ctes_are_intermediate_nodes_not_sources() {
        let lineage = graph("WITH c AS (SELECT id FROM orders) SELECT * FROM c");
        assert_eq!(names(&lineage), vec!["c", "orders", RESULT_SET]);
        assert_eq!(lineage.nodes[0].kind, TableNodeKind::Cte);
        assert_eq!(lineage.cte_count(), 1);
        assert_eq!(lineage.source_count(), 1, "只有 orders 是真实来源表");
        assert_eq!(
            edge_names(&lineage),
            vec!["c -> 结果集", "orders -> c"],
            "orders 先到 CTE，CTE 再到结果集：CTE 体里的表不是主体的直接来源"
        );
    }

    /// 用户拿来验证的那条 SQL（窗口、CASE、UNNEST、JSON_EXTRACT、标量子查询都在）
    #[test]
    fn the_users_real_query_keeps_both_ctes() {
        let sql = "WITH customer_sales AS (
    SELECT
        c.customer_id,
        c.name AS customer_name,
        c.region,
        s.order_date,
        s.amount,
        s.tags,
        SUM(s.amount) OVER (PARTITION BY c.customer_id, DATE_TRUNC('month', s.order_date) ORDER BY s.order_date ROWS BETWEEN UNBOUNDED PRECEDING AND CURRENT ROW) AS month_accum,
        ROW_NUMBER() OVER (PARTITION BY c.customer_id ORDER BY s.order_date DESC) AS rn
    FROM customers c
    INNER JOIN sales s ON c.customer_id = s.customer_id
    WHERE c.is_active = true AND s.amount > 0 AND s.order_date >= '2025-01-01'
),
region_rank AS (
    SELECT
        region,
        SUM(amount) AS total_sales,
        RANK() OVER (ORDER BY SUM(amount) DESC) AS region_rank
    FROM customer_sales
    GROUP BY region
)
SELECT
    cs.customer_id,
    cs.customer_name,
    cs.region,
    rr.region_rank,
    cs.order_date AT TIME ZONE 'Asia/Shanghai' AS order_dt,
    CASE
        WHEN cs.month_accum > 10000 THEN 'high'
        WHEN cs.month_accum BETWEEN 1000 AND 10000 THEN 'medium'
        ELSE 'low'
    END AS sales_level,
    UNNEST(cs.tags) AS tag_item,
    JSON_EXTRACT(cs.meta, '$.channel') AS channel,
    (SELECT MAX(sub.amount) FROM sales sub WHERE sub.customer_id = cs.customer_id) AS max_single_order
FROM customer_sales cs
LEFT JOIN region_rank rr ON cs.region = rr.region
WHERE cs.rn = 1";
        let lineage = graph(sql);
        assert_eq!(lineage.cte_count(), 2);
        assert_eq!(lineage.source_count(), 2);
        assert_eq!(
            edge_names(&lineage),
            vec![
                "customer_sales -> region_rank",
                "customer_sales -> 结果集",
                "customers -> customer_sales",
                "region_rank -> 结果集",
                // 最后一条是 SELECT 清单里的标量子查询：它确实直接读了 sales
                "sales -> customer_sales",
                "sales -> 结果集",
            ]
        );
    }

    /// 用户实测的那条 SQL：`WITH … , … SELECT … LEFT JOIN …`
    #[test]
    fn a_two_cte_query_lays_out_source_to_cte_to_result_set() {
        let lineage = graph(
            "WITH customer_sales AS (\n\
             SELECT c.customer_id, s.amount\n\
             FROM customers c INNER JOIN sales s ON c.customer_id = s.customer_id\n\
             ), region_rank AS (\n\
             SELECT region, SUM(amount) AS total_sales FROM customer_sales GROUP BY region\n\
             )\n\
             SELECT cs.customer_id, rr.region_rank\n\
             FROM customer_sales cs LEFT JOIN region_rank rr ON cs.region = rr.region",
        );
        assert_eq!(lineage.cte_count(), 2);
        assert_eq!(lineage.source_count(), 2, "customers / sales 才是来源表");
        assert_eq!(lineage.nodes[lineage.target].kind, TableNodeKind::ResultSet);
        assert_eq!(
            edge_names(&lineage),
            vec![
                "customer_sales -> region_rank",
                "customer_sales -> 结果集",
                "customers -> customer_sales",
                "region_rank -> 结果集",
                "sales -> customer_sales",
            ]
        );
        let mermaid = lineage.to_mermaid();
        assert!(
            mermaid.contains("{{\"customer_sales\"}}"),
            "CTE 用六边形：{mermaid}"
        );
        assert!(
            mermaid.contains("n1 --> n0"),
            "customers → CTE 实线：{mermaid}"
        );
        assert!(mermaid.contains("n0 --> n3"), "CTE 之间实线：{mermaid}");
        assert_eq!(
            mermaid.matches("-.->").count(),
            2,
            "只有进结果集的两条是虚线：{mermaid}"
        );
    }

    /// 主体里的标量子查询照实画：它确实直接读了 sales
    #[test]
    fn a_scalar_subquery_in_the_body_is_a_direct_source() {
        let lineage = graph(
            "WITH c AS (SELECT id FROM orders) \
             SELECT (SELECT MAX(x) FROM other) FROM c",
        );
        assert_eq!(
            edge_names(&lineage),
            vec!["c -> 结果集", "orders -> c", "other -> 结果集"]
        );
    }

    #[test]
    fn a_recursive_cte_does_not_draw_a_self_edge() {
        let lineage = graph(
            "WITH RECURSIVE t AS (SELECT 1 AS n UNION ALL SELECT n + 1 FROM t WHERE n < 5) SELECT * FROM t",
        );
        assert!(
            lineage.edges.iter().all(|edge| edge.from != edge.to),
            "自环不画：{:?}",
            edge_names(&lineage)
        );
    }

    #[test]
    fn with_insert_loses_the_cte_bodies_and_says_so() {
        // 上游实测：`WITH … INSERT` 的 WITH 块在解析时被整段丢弃（`InsertStatement` 没有
        // `ctes` 字段），所以 `c` 会被当成真实表、`shop.orders` 收不到
        let lineage = graph("WITH c AS (SELECT id FROM orders) INSERT INTO t SELECT * FROM c");
        assert_eq!(
            names(&lineage),
            vec!["c", "t"],
            "c 被当成真实表（不该假装追到了 orders）"
        );
        assert!(
            lineage
                .note
                .as_deref()
                .is_some_and(|note| note.contains("CTE")),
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
        assert_eq!(
            names(&lineage),
            vec![RESULT_SET],
            "没有数据来源，只剩结果集"
        );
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
        assert_eq!(
            names(&lineage),
            vec!["orders", RESULT_SET],
            "同名表只画一个节点"
        );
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
