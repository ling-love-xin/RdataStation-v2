// 责任: 列血缘面板——从光标所在列出发追一条 `LineageStep` 链，并附 mermaid 源码。
//
// 边界：
//   - **静态分析**：不读连接、不读目录。纯表达式列（`amount * 2 AS doubled`）不靠目录也能追结构；
//     要穿透到**源表列**才需要表目录，本版按空目录调用，失败时给成品句子（不是静默空面板）。
//   - 光标定位按**字符偏移**（内核 `cursor_offsets` 的口径，与 `insert_template` 同一套）。
//   - 只产出 `SqlPanelState`：渲染在 ui、对话框在 app。

use editor_model::sql_panel::{
    LineageEdgeView, LineageGraphView, LineageKind, LineageNodeView, PanelRow, SqlPanelKind,
    SqlPanelState,
};
use rds_sql::{
    ColumnNodeKind, SqlDialect, column_lineage, lineage_diagram, lineage_of_column, scope_report,
};

/// 超过这个规模就不画图：血缘弹窗是"看一眼就关"，几十个节点的图在对话框里读不动
const MAX_GRAPH_NODES: usize = 24;

/// 光标处标识符 → 血缘面板（`offset` 是字符偏移）
pub fn lineage_panel(sql: &str, offset: usize, dialect: SqlDialect) -> SqlPanelState {
    let Some(column) = identifier_at(sql, offset) else {
        return SqlPanelState::new(SqlPanelKind::Lineage, "光标不在标识符上")
            .with_problem("把光标放到一个列名或列别名上，再点「血缘」");
    };

    match lineage_of_column(sql, dialect, &column, &[]) {
        Ok(steps) => {
            let hops = steps.len().saturating_sub(1);
            let mut state =
                SqlPanelState::new(SqlPanelKind::Lineage, format!("{column} ← 共 {hops} 跳"));
            for step in &steps {
                let label = if step.depth == 0 {
                    "输出列".to_string()
                } else {
                    format!("第 {} 跳", step.depth)
                };
                let value = if step.source.is_empty() {
                    step.name.clone()
                } else {
                    format!("{}（{}）", step.name, step.source)
                };
                state.rows.push(PanelRow::new(label, value));
            }
            if steps.len() == 1 {
                state.problem = Some(
                    "只追到输出列本身：纯表达式 / 别名的上游仍是基表，穿透需要该连接的表目录".to_string(),
                );
            }
            // mermaid 源码：同一份图另一次调用（图表要给人贴走，所以附原文而不是只画行）
            if let Ok(diagram) = lineage_diagram(sql, dialect, &column, &[]) {
                state.detail = Some(diagram.mermaid);
            }
            // 结构化图：清单是扁平出口，画图要保留汇合（SUM(amount * qty) 有两个上游）
            if let Ok(lineage) = column_lineage(sql, dialect, &column, &[]) {
                if lineage.nodes.len() <= MAX_GRAPH_NODES {
                    state.graph = Some(graph_view(&lineage));
                }
            }
            state
        }
        Err(error) => {
            // 追失败才需要区分"点错了"与"缺目录"：先看这个标识符是否真的出现在列引用里
            if !scope_mentions(sql, dialect, &column) {
                return SqlPanelState::new(
                    SqlPanelKind::Lineage,
                    format!("未找到列「{column}」"),
                )
                .with_problem(format!(
                    "这条语句的列引用里没有「{column}」——确认光标是不是落在表名 / 别名上"
                ));
            }
            SqlPanelState::new(SqlPanelKind::Lineage, format!("追不到「{column}」")).with_problem(
                format!("静态追不到「{column}」的来源（穿透基表列需要该连接的表目录）：{error}"),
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
                    ColumnNodeKind::Source => match &node.source {
                        Some(source) => format!("基表 · {source}"),
                        None => "基表列".to_string(),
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
    use super::{identifier_at, last_segment, lineage_panel};
    use editor_model::sql_panel::{LineageKind, SqlPanelKind};
    use rds_sql::SqlDialect;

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
        let state = lineage_panel("   ", 0, SqlDialect::Duckdb);
        assert!(state.is_empty());
        let Some(problem) = state.problem else {
            panic!("要说明原因")
        };
        assert!(problem.contains("列名"));
    }
}
