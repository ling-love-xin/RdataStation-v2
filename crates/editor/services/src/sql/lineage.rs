// 责任: 列血缘面板——从光标所在列出发追一条 `LineageStep` 链，并附 mermaid 源码。
//
// 边界：
//   - **静态分析**：不读连接、不读目录。纯表达式列（`amount * 2 AS doubled`）不靠目录也能追结构；
//     要穿透到**源表列**才需要表目录，本版按空目录调用，失败时给成品句子（不是静默空面板）。
//   - **只分析光标所在那一条语句**：`sqlglot` 的 `lineage_sql` 只吃单条语句，整篇正文塞进去，
//     脚本里第二句的 `SELECT` 就是语法错（切句与偏移换算在 `sql::scope::statement_and_cursor`）。
//   - 光标定位按**字符偏移**（内核 `cursor_offsets` 的口径，与 `insert_template` 同一套）。
//   - 只产出 `SqlPanelState`：渲染在 ui、对话框在 app。

use editor_model::sql_panel::{
    LineageEdgeView, LineageGraphView, LineageKind, LineageNodeView, PanelRow, SqlPanelKind,
    SqlPanelState,
};
use rds_sql::{ColumnNodeKind, SqlDialect, TableCatalog, column_lineage_with, scope_report};

use super::scope;

/// 超过这个规模就不画图：血缘弹窗是"看一眼就关"，几十个节点的图在对话框里读不动
const MAX_GRAPH_NODES: usize = 24;

/// 没有会话目录时的空目录（未绑连接 / 目录还没载）
///
/// 空目录不是错误：纯表达式列（`amount * 2`）照样能追出结构，只有穿透基表列才需要它。
struct NoCatalog;

impl TableCatalog for NoCatalog {
    fn columns_of(&self, _table: &str) -> Option<Vec<(String, String)>> {
        None
    }
}

/// 光标处标识符 → 血缘面板（无目录版；`offset` 是**整篇**字符偏移）
pub fn lineage_panel(sql: &str, offset: usize, dialect: SqlDialect) -> SqlPanelState {
    lineage_panel_with(sql, offset, dialect, &NoCatalog)
}

/// 光标处标识符 → 血缘面板（带会话目录：能穿透基表列、给限定名、展开 `SELECT *`）
pub fn lineage_panel_with(
    sql: &str,
    offset: usize,
    dialect: SqlDialect,
    catalog: &dyn TableCatalog,
) -> SqlPanelState {
    let byte = byte_of_char(sql, offset);
    let Some((statement, cursor)) = scope::statement_and_cursor(sql, byte) else {
        return SqlPanelState::new(SqlPanelKind::Lineage, "光标不在语句内")
            .with_problem("把光标放到一条 SQL 里——空文档、只有注释、或光标不在任何语句范围内时没有可分析的语句");
    };
    if at_star(&statement, cursor) {
        return SqlPanelState::new(SqlPanelKind::Lineage, "光标在 * 上").with_problem(
            "星号没有单列血缘：把光标放到某个输出列上。`SELECT *` 本身不展开——要看成列，先写明列名",
        );
    }
    let Some(column) = identifier_at(&statement, cursor) else {
        return SqlPanelState::new(SqlPanelKind::Lineage, "光标不在标识符上")
            .with_problem("把光标放到一个列名或列别名上，再点「血缘」");
    };

    // 只算一次：图就是唯一事实源（逐跳清单、节点数、源头数、mermaid 全从它出）。
    // 早先这里各调一次 `lineage_of_column_with` 与 `column_lineage_with`，等于同一句解析两遍。
    match column_lineage_with(&statement, dialect, &column, catalog) {
        Ok(lineage) => {
            let hops = lineage.nodes.len().saturating_sub(1);
            let sources = lineage
                .nodes
                .iter()
                .filter(|node| node.kind == ColumnNodeKind::Source)
                .count();
            // 摘要直接对上原型那行 meta：「N 跳 · M 个源头」，读的人一眼知道这条链多大
            let mut state = SqlPanelState::new(
                SqlPanelKind::Lineage,
                format!("{column} ← {hops} 跳 · {sources} 个源头"),
            );
            for node in &lineage.nodes {
                let label = if node.depth == 0 {
                    "输出列".to_string()
                } else {
                    format!("第 {} 跳", node.depth)
                };
                let value = match &node.source {
                    Some(source) => format!("{}（{}）", node.name, source),
                    None => node.name.clone(),
                };
                state.rows.push(PanelRow::new(label, value));
            }
            // 源码档与图同源（标签都是归一后的名字），不从另一条链路另生成一份
            state.detail = Some(lineage.to_mermaid());
            if lineage.nodes.len() <= MAX_GRAPH_NODES {
                state.graph = Some(graph_view(&lineage));
            } else {
                state.problem = Some(format!(
                    "这条链有 {} 个节点，超过 {MAX_GRAPH_NODES} 个不画图；下面的源码档是完整链路",
                    lineage.nodes.len()
                ));
            }
            if lineage.nodes.len() <= 1 && state.problem.is_none() {
                // 不再一律说"缺表目录"：常量列 / 窗口序号本来就无上游，那是另一种原因
                state.problem = Some(
                    "只追到输出列本身：这一列可能是常量或窗口序号（本来就没有上游列），也可能上游是基表列、而会话目录里没有这张表（未连库 / 列还没加载完）"
                        .to_string(),
                );
            }
            state
        }
        Err(error) => {
            // 追失败才需要区分"点错了"与"缺目录"：先看这个标识符是否真的出现在列引用里
            if !scope_mentions(&statement, dialect, &column) {
                return SqlPanelState::new(
                    SqlPanelKind::Lineage,
                    format!("未找到列「{column}」"),
                )
                .with_problem(format!(
                    "这条语句的列引用里没有「{column}」——确认光标是不是落在表名 / 别名上"
                ));
            }
            SqlPanelState::new(SqlPanelKind::Lineage, format!("追不到「{column}」")).with_problem(
                format!("静态追不到「{column}」的来源（穿透基表列需要会话目录里这张表的列）：{error}"),
            )
        }
    }
}

/// 语义图 → 面板视图（类型转换在这一层：`editor-model` 不依赖 `rds-sql`）
fn graph_view(lineage: &rds_sql::ColumnLineage) -> LineageGraphView {
    LineageGraphView {
        nodes: lineage
            .nodes
            .iter()
            .map(|node| LineageNodeView {
                label: node.name.clone(),
                note: match node.kind {
                    ColumnNodeKind::Output => "输出列".to_string(),
                    ColumnNodeKind::Expression => "表达式".to_string(),
                    // `derived` 的 source 是 CTE / 子查询名，不能标成「基表」
                    ColumnNodeKind::Source => match (&node.source, node.derived) {
                        (Some(source), true) => format!("CTE / 子查询 · {source}"),
                        (Some(source), false) => format!("基表 · {source}"),
                        (None, _) => "基表列".to_string(),
                    },
                },
                kind: match node.kind {
                    ColumnNodeKind::Output => LineageKind::Output,
                    ColumnNodeKind::Expression => LineageKind::Expression,
                    ColumnNodeKind::Source => LineageKind::Source,
                },
            })
            .collect(),
        edges: lineage
            .edges
            .iter()
            .map(|edge| LineageEdgeView {
                from: edge.from,
                to: edge.to,
            })
            .collect(),
    }
}

/// 整篇**字符**偏移 → **字节**偏移（内核给字符，`split_statements` 是字节口径）
fn byte_of_char(text: &str, offset: usize) -> usize {
    text.char_indices()
        .nth(offset)
        .map(|(byte, _)| byte)
        .unwrap_or(text.len())
}

/// 光标是否压在星号上（`identifier_at` 只认词字符，`*` 到不了那里）
fn at_star(text: &str, offset: usize) -> bool {
    let chars: Vec<char> = text.chars().collect();
    let at = |index: usize| chars.get(index) == Some(&'*');
    at(offset) || (offset > 0 && at(offset - 1))
}

/// 这条语句的列引用里是否有该标识符（末段比较：`o.amount` 视为 `amount`）
fn scope_mentions(sql: &str, dialect: SqlDialect, column: &str) -> bool {
    scope_report(sql, dialect)
        .map(|scope| {
            scope
                .columns
                .iter()
                .any(|known| last_segment(known) == column)
        })
        .unwrap_or(false)
}

/// 光标处的标识符（字符偏移；光标停在限定符上时自动往右取列名）
///
/// 识别规则与词法器一致的最小子集：字母 / 数字 / `_` / `$`。`o|.amount` 这种停在别名上的
/// 位置会顺手取到 `amount`——用户想看的显然不是别名本身。
fn identifier_at(text: &str, offset: usize) -> Option<String> {
    let chars: Vec<char> = text.chars().collect();
    if offset > chars.len() {
        return None;
    }
    let is_word = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    let mut probe = None;
    if offset < chars.len() && is_word(chars[offset]) {
        probe = Some(offset);
    } else if offset > 0 && is_word(chars[offset - 1]) {
        probe = Some(offset - 1);
    }
    let mut start = probe?;
    while start > 0 && is_word(chars[start - 1]) {
        start -= 1;
    }
    let mut end = probe?;
    while end < chars.len() && is_word(chars[end]) {
        end += 1;
    }
    // 停在限定符上（`o.amount` 的 `o`）：跳过点号取后一段
    if end < chars.len() && chars[end] == '.' && end + 1 < chars.len() && is_word(chars[end + 1]) {
        let mut next_end = end + 1;
        while next_end < chars.len() && is_word(chars[next_end]) {
            next_end += 1;
        }
        return Some(chars[end + 1..next_end].iter().collect());
    }
    Some(chars[start..end].iter().collect())
}

/// 列引用的末段（`o.amount` → `amount`；裸名原样）
fn last_segment(column: &str) -> &str {
    column.rsplit('.').next().unwrap_or(column)
}

#[cfg(test)]
mod tests {
    use super::{identifier_at, last_segment, lineage_panel, lineage_panel_with};
    use crate::sql::metadata::{CatalogBuilder, ColumnMeta, TableMeta};
    use editor_model::sql_panel::{LineageKind, SqlPanelKind};
    use rds_sql::SqlDialect;

    /// 一条带 `shop.orders(amount, qty)` 的会话目录
    fn shop_catalog() -> crate::sql::metadata::Catalog {
        let mut builder = CatalogBuilder::new();
        let table = TableMeta::new(Some("shop"), "orders");
        builder.push_column(&table, ColumnMeta::new("amount", "decimal(12,2)"));
        builder.push_column(&table, ColumnMeta::new("qty", "int"));
        builder.push_table(table);
        builder.finish()
    }

    #[test]
    fn identifier_at_reads_the_word_under_the_cursor() {
        let text = "SELECT o.amount FROM orders o";
        // `amount` 占第 9..15 个字符（a 在 9）
        assert_eq!(identifier_at(text, 9), Some("amount".to_string()));
        assert_eq!(identifier_at(text, 12), Some("amount".to_string()), "词内任意位置");
        // 停在词尾后的空格（15）也取前一个词
        assert_eq!(identifier_at(text, 15), Some("amount".to_string()));
        // 停在限定符 o（7）上 → 自动往右取列名
        assert_eq!(identifier_at(text, 7), Some("amount".to_string()));
        // 标点处（`(` 两侧都不是词字符）
        assert_eq!(identifier_at("SELECT (1)", 7), None);
    }

    #[test]
    fn last_segment_strips_the_qualifier() {
        assert_eq!(last_segment("o.amount"), "amount");
        assert_eq!(last_segment("amount"), "amount");
    }

    #[test]
    fn a_column_on_its_own_line_reports_the_output_column() {
        let text = "SELECT amount * 2 AS doubled FROM orders o";
        // 光标放在输出列 `doubled` 上（字节 = 字符偏移，文本全 ASCII）
        let Some(at) = text.find("doubled") else {
            panic!("文本里有 doubled")
        };
        let offset = at + "doubled".chars().count() / 2;
        let state = lineage_panel(text, offset, SqlDialect::Duckdb);
        assert_eq!(state.kind, SqlPanelKind::Lineage);
        assert!(state.summary.contains("doubled"), "摘要带上列名：{}", state.summary);
        if state.is_empty() {
            // 无目录时穿透不到基表列：必须给成品句子，不能是空面板
            assert!(state.problem.is_some(), "空态要说原因");
        } else {
            assert_eq!(state.rows[0].label, "输出列");
        }
    }

    #[test]
    fn a_lineage_panel_carries_a_drawable_graph() {
        let text = "SELECT SUM(o.amount * o.qty) AS total FROM orders o";
        let Some(at) = text.find("total") else {
            panic!("文本里有 total")
        };
        let state = lineage_panel(text, at + 2, SqlDialect::Duckdb);
        let Some(graph) = state.graph else {
            panic!(
                "有上游就必须给图（现清单 {} 行，problem={:?}）",
                state.rows.len(),
                state.problem
            )
        };
        assert_eq!(graph.nodes[0].kind, LineageKind::Output, "根是输出列");
        assert!(
            graph.nodes.len() >= 2,
            "SUM(amount * qty) 至少两个上游，实际 {} 个节点",
            graph.nodes.len()
        );
        assert_eq!(
            graph.edges.len(),
            graph.nodes.len() - 1,
            "树形：边 = 节点 - 1"
        );
        // 汇合：两条边从同一个父节点出发（扁平清单里这两跳只是顺序两行）
        let mut children = std::collections::BTreeMap::new();
        for edge in &graph.edges {
            *children.entry(edge.from).or_insert(0_usize) += 1;
        }
        assert_eq!(
            children.get(&0),
            Some(&2),
            "根应有两个孩子：{:?}",
            graph.edges
        );
        // 空目录（无表结构）也必须有图：否则弹窗只剩两列清单，用户看不到汇合
        assert!(graph.nodes.iter().any(|node| node.kind != LineageKind::Output));
    }

    #[test]
    fn an_unknown_identifier_says_it_was_not_found() {
        let state = lineage_panel("SELECT 1 AS one", 7, SqlDialect::Duckdb);
        assert!(state.is_empty());
        let Some(problem) = state.problem else {
            panic!("要说明原因")
        };
        assert!(problem.contains("没有"), "问题句：{problem}");
    }

    #[test]
    fn a_cursor_off_a_word_asks_for_a_column() {
        // 空文档：切不出语句，文案要说"放到一条 SQL 里"而不是"放到列名上"
        let state = lineage_panel("   ", 0, SqlDialect::Duckdb);
        assert!(state.is_empty());
        let Some(problem) = state.problem else {
            panic!("要说明原因")
        };
        assert!(problem.contains("SQL"), "问题句：{problem}");
    }

    /// 脚本里两条 SQL：光标在第二条上，只分析第二条（整篇喂给 lineage_sql 必报语法错）
    #[test]
    fn only_the_statement_under_the_cursor_is_analyzed() {
        let text = "SELECT 1 AS a;\nSELECT SUM(o.amount) AS total FROM shop.orders o;";
        let at = text.find("total").expect("文本里有 total") + 2;
        let state = lineage_panel(text, at, SqlDialect::Postgres);
        assert_eq!(state.kind, SqlPanelKind::Lineage);
        assert!(
            state.summary.contains("total"),
            "摘要要认到第二句的列：{} / {:?}",
            state.summary,
            state.problem
        );
        assert!(
            state.graph.is_some(),
            "第二句要能出图（现清单 {} 行，problem={:?}）",
            state.rows.len(),
            state.problem
        );
    }

    /// 光标在星号上：明确说星号没有单列血缘，不是"光标不在标识符上"
    #[test]
    fn a_cursor_on_the_star_explains_why_it_cannot_be_traced() {
        let text = "SELECT * FROM shop.orders";
        let at = text.find('*').expect("文本里有星号");
        let state = lineage_panel(text, at, SqlDialect::Postgres);
        assert!(state.graph.is_none());
        let Some(problem) = state.problem else {
            panic!("要说明原因")
        };
        assert!(problem.contains("星号"), "问题句：{problem}");
    }

    /// 多字节注释在前：整篇字符偏移与句内偏移的换算不能错位
    #[test]
    fn multibyte_text_before_the_cursor_keeps_the_offset_aligned() {
        let text = "-- 统计订单合计\nSELECT SUM(amount) AS total FROM orders";
        // `find` 给的是**字节**下标，接口要的是**字符**偏移——这里必须换算
        let byte = text.find("total").expect("文本里有 total") + 2;
        let offset = text[..byte].chars().count();
        let state = lineage_panel(text, offset, SqlDialect::Duckdb);
        assert!(
            state.summary.contains("total"),
            "字符→字节换算错位会取到别的词：{} / {:?}",
            state.summary,
            state.problem
        );
    }

    /// 接了会话目录：基表列显形，来源用限定名（不再是别名 `o`）
    #[test]
    fn a_session_catalog_turns_the_alias_into_a_qualified_table() {
        let text = "SELECT SUM(o.amount) AS total FROM shop.orders o";
        let at = text.find("total").expect("文本里有 total") + 2;
        let catalog = shop_catalog();
        let state = lineage_panel_with(text, at, SqlDialect::Duckdb, &catalog);

        let graph = state.graph.expect("有目录就一定能画图");
        assert!(
            graph
                .nodes
                .iter()
                .any(|node| node.label == "amount" && node.note.contains("shop.orders")),
            "基表列要标成 shop.orders：{:?}",
            graph.nodes
        );
        assert!(
            graph.nodes.iter().all(|node| !node.note.contains("· o")),
            "别名不该漏到界面上：{:?}",
            graph.nodes
        );
        assert!(
            state.rows.iter().any(|row| row.value.contains("shop.orders")),
            "逐跳清单与图同源：{:?}",
            state.rows
        );
        assert!(
            state.summary.contains("个源头"),
            "摘要要给「N 跳 · M 个源头」：{}",
            state.summary
        );
    }

    /// 目录里有表但列还没加载完：当"缺目录"，不能当"这张表没有列"
    #[test]
    fn a_catalog_without_columns_is_treated_as_missing_not_empty() {
        use rds_sql::TableCatalog;
        let mut builder = CatalogBuilder::new();
        builder.push_table(TableMeta::new(Some("shop"), "orders"));
        let catalog = builder.finish();
        let columns = |table: &str| TableCatalog::columns_of(&catalog, table);
        assert!(columns("orders").is_none(), "空列清单 = 还没加载");
        assert!(columns("shop.orders").is_none(), "限定名同一口径");
        assert_eq!(
            TableCatalog::qualified_name_of(&catalog, "orders").as_deref(),
            Some("shop.orders"),
            "裸名唯一匹配时给限定名"
        );
    }
}
