// 责任: 血缘面板——一份快照里给出**一张画板**（卡片收起 = 表级、展开 = 字段）与**单列链条**。
//
// 不拆理由: 画板与链条共用同一套作用域解析（选区 / 文档 + 语句选择）、同一份表级/列级快照与
// 同一条「谁算得快 / 谁画得对」的分工；拆成两个文件只是把这段共用逻辑复制两份，
// 改一处口径（如选区必须完整）就要同步两处，正是容易走偏的地方。
//
// 边界：
//   - **作用域只有两种：选区 / 文档**。光标所在语句不参与——那条口径归编辑器悬浮提示
//     （`hover`），血缘不用它。没有选区 = 整篇文档。
//   - **多语句不串联**：文档里有 N 条语句时先给选择器（每条一行），选完只分析那一条；
//     `sqlglot` 只吃单条语句，跨语句串联（临时表当中间节点）本期不做。
//   - **选区必须是完整语句**：选区解析失败就明确告知，不静默退回整句（用户裁决）。
//   - **静态分析**：不读连接、不执行 SQL。纯表达式列（`amount * 2`）不靠目录也能追结构；
//     穿透到基表列才需要会话目录，缺目录时给成品句子（不是静默空面板）。
//   - **图规模不设上限**：几百个字段是真实业务场景，绘制层自己负责滚动，不在这里截断。
//   - 只产出 `SqlPanelState`：渲染在 ui、对话框在 app。

use std::collections::HashSet;
use std::ops::Range;

use editor_model::sql_panel::{
    ChainStepView, ColumnChainView, LineageCanvasView, LineageCardView, LineageEdgeView,
    LineageFieldView, LineageGraphView, LineageKind, LineageNodeView, LineageView, PanelRow,
    SqlPanelKind, SqlPanelState, StatementChoiceView, TableEdgeView, TableGraphView, TableNodeView,
};
use rds_sql::{
    ColumnLineage, ColumnNodeKind, SqlDialect, TableCatalog, column_lineage_with, cte_columns,
    expand_stars_with, output_columns, scope_report, split_statements, statement_briefs,
    table_lineage,
};

/// 结果集卡片里给每个字段算表达式（`sqlglot` 一列一次解析）的预算
///
/// 这不是图的规模上限（画板照画全部字段）：几百列时逐列解析会把打开弹窗拖到卡顿，
/// 超预算时卡片只显示字段名，点某个字段仍然单独算那一列的链条。
const EXPRESSION_BUDGET: usize = 60;

/// 没有会话目录时的空目录（未绑连接 / 目录还没载）
///
/// 空目录不是错误：纯表达式列（`amount * 2`）照样能追出结构，只有穿透基表列才需要它。
pub(crate) struct NoCatalog;

impl TableCatalog for NoCatalog {
    fn columns_of(&self, _table: &str) -> Option<Vec<(String, String)>> {
        None
    }
}

/// 作用域：选区 / 文档（`selection` 是**字符**区间，内核 `cursor_offsets` 的口径）
struct Scope<'a> {
    text: &'a str,
    label: &'static str,
}

fn scoped<'a>(text: &'a str, selection: Option<Range<usize>>) -> Scope<'a> {
    let Some(range) = selection else {
        return Scope {
            text,
            label: "文档",
        };
    };
    if range.end <= range.start {
        return Scope {
            text,
            label: "文档",
        };
    }
    let start = byte_of_char(text, range.start);
    let end = byte_of_char(text, range.end).max(start);
    Scope {
        text: &text[start..end],
        label: "选区",
    }
}

/// 作用域解析结果：一条可分析的语句 / 需要用户选 / 没东西可分析
enum Picked<'a> {
    One {
        sql: &'a str,
        /// `Some((第几条, 共几条))`——文档里有多条语句时摘要要标出来
        position: Option<(usize, usize)>,
    },
    Ready(SqlPanelState),
}

fn pick<'a>(scope: &Scope<'a>, statement: Option<usize>, dialect: SqlDialect) -> Picked<'a> {
    let statements = split_statements(scope.text);
    match statements.len() {
        0 => Picked::Ready(
            SqlPanelState::new(
                SqlPanelKind::Lineage,
                format!("{} · 没有可分析的语句", scope.label),
            )
            .with_problem(match scope.label {
                "选区" => "选区里没有 SQL 语句——空选区、只有注释，或者只选了一段空白",
                _ => "文档里没有 SQL 语句——空文档或只有注释时没有可分析的东西",
            }),
        ),
        1 => Picked::One {
            sql: statements[0].text(scope.text),
            position: None,
        },
        total => {
            match statement {
                Some(index) if index < total => Picked::One {
                    sql: statements[index].text(scope.text),
                    position: Some((index + 1, total)),
                },
                _ => {
                    let picker = statement_briefs(scope.text, dialect)
                        .into_iter()
                        .map(|brief| StatementChoiceView {
                            index: brief.index,
                            line: brief.line,
                            kind: brief.kind.label().to_string(),
                            preview: brief.preview,
                            target: brief.target,
                        })
                        .collect();
                    Picked::Ready(
                    SqlPanelState::new(
                        SqlPanelKind::Lineage,
                        format!("{} · 共 {total} 条语句 · 选一条看血缘", scope.label),
                    )
                    .with_picker(picker)
                    .with_problem("这份内容里有几条 SQL：先选一条，再看它的表级 / 列级血缘（不做跨语句串联）"),
                )
                }
            }
        }
    }
}

/// 摘要前缀：`文档 · 第 2/3 条 · …`
fn headline(scope: &str, position: Option<(usize, usize)>, tail: &str) -> String {
    match position {
        Some((index, total)) => format!("{scope} · 第 {index}/{total} 条 · {tail}"),
        None => format!("{scope} · {tail}"),
    }
}

/// 血缘面板（无目录版）
///
/// `selection` 为 `Some` 时只分析选区（必须是完整语句）；`None` = 整篇文档。
/// 文档里有多条语句且没指定 `statement` 时返回选择器。
pub fn lineage_panel(
    text: &str,
    selection: Option<Range<usize>>,
    statement: Option<usize>,
    dialect: SqlDialect,
) -> SqlPanelState {
    lineage_panel_with(text, selection, statement, dialect, &NoCatalog)
}

/// 血缘面板（带会话目录：能穿透基表列、给限定名）
pub fn lineage_panel_with(
    text: &str,
    selection: Option<Range<usize>>,
    statement: Option<usize>,
    dialect: SqlDialect,
    catalog: &dyn TableCatalog,
) -> SqlPanelState {
    let scope = scoped(text, selection);
    match pick(&scope, statement, dialect) {
        Picked::Ready(state) => state,
        Picked::One { sql, position } => table_state(sql, &scope, position, dialect, catalog, None),
    }
}

/// 列级 tab：选中某一列之后的血缘快照（无目录版）
pub fn lineage_column_panel(
    text: &str,
    selection: Option<Range<usize>>,
    statement: Option<usize>,
    dialect: SqlDialect,
    column: &str,
) -> SqlPanelState {
    lineage_column_panel_with(text, selection, statement, dialect, &NoCatalog, column)
}

/// 列级 tab：选中某一列之后的血缘快照
#[allow(clippy::too_many_arguments)]
pub fn lineage_column_panel_with(
    text: &str,
    selection: Option<Range<usize>>,
    statement: Option<usize>,
    dialect: SqlDialect,
    catalog: &dyn TableCatalog,
    column: &str,
) -> SqlPanelState {
    let scope = scoped(text, selection);
    match pick(&scope, statement, dialect) {
        Picked::Ready(state) => state,
        Picked::One { sql, position } => {
            table_state(sql, &scope, position, dialect, catalog, Some(column))
        }
    }
}

/// 一条语句 → 面板（`column` 为 `None` = 表级 tab；`Some` = 列级 tab 追这一列）
fn table_state(
    sql: &str,
    scope: &Scope<'_>,
    position: Option<(usize, usize)>,
    dialect: SqlDialect,
    catalog: &dyn TableCatalog,
    column: Option<&str>,
) -> SqlPanelState {
    let lineage = match table_lineage(sql, dialect) {
        Ok(lineage) => lineage,
        Err(error) => {
            let headline = headline(scope.label, position, "解析失败");
            let problem = match scope.label {
                "选区" => format!(
                    "选区不是一条完整、能解析的 SQL 语句：{error}。请选中整条语句，或清空选区改为分析整篇文档"
                ),
                _ => format!("这条语句解析失败：{error}"),
            };
            return SqlPanelState::new(SqlPanelKind::Lineage, headline).with_problem(problem);
        }
    };

    let table = table_graph_view(&lineage);
    let canvas = canvas_view(sql, dialect, catalog, &table);
    let target_name = lineage
        .nodes
        .get(lineage.target)
        .map(|node| node.name.clone())
        .unwrap_or_default();
    let mut notes: Vec<String> = lineage.note.clone().into_iter().collect();

    let all_columns = output_columns(sql, dialect).unwrap_or_default();
    let wildcards = all_columns.iter().any(|column| column.contains('*'));
    let columns: Vec<String> = all_columns
        .into_iter()
        .filter(|column| !column.contains('*'))
        .collect();
    if wildcards {
        notes.push(
            "`SELECT *` 不展开列清单：写明列名（或 `t.*` 的具体列）之后才能逐列追源".to_string(),
        );
    }

    match column {
        Some(column) => {
            let mut state = column_state(sql, scope, position, dialect, catalog, column);
            state.lineage = Some(LineageView {
                scope: scope.label.to_string(),
                table: Some(table),
                canvas: Some(canvas),
                columns,
                active_column: Some(column.to_string()),
                notes,
            });
            state
        }
        None => {
            let cte_count = lineage.cte_count();
            let source_part = if cte_count > 0 {
                format!("{} 张源表 + {cte_count} 个 CTE", lineage.source_count())
            } else {
                format!("{} 张源表", lineage.source_count())
            };
            let summary = headline(
                scope.label,
                position,
                &format!(
                    "{source_part} → {}{}",
                    target_name,
                    if lineage.into_result_set() {
                        "（不落库）"
                    } else {
                        ""
                    }
                ),
            );
            let mut state = SqlPanelState::new(SqlPanelKind::Lineage, summary);
            // 图不设规模上限：几百个字段也照画，滚动交给绘制层
            state.graph = Some(as_lineage_graph(&table));
            state.detail = Some(lineage.to_mermaid());
            state.lineage = Some(LineageView {
                scope: scope.label.to_string(),
                table: Some(table),
                canvas: Some(canvas),
                columns,
                active_column: None,
                notes,
            });
            state
        }
    }
}

/// 画板：表级骨架 → 卡片（每张带自己的字段清单）
///
/// 三类卡片的字段来源不同，但都是「已有的事实」，不猜：
///   - 真实表：会话目录里的列（`expression` 位放列类型）；目录里没有就退到
///     **这条语句引用到的列**（同样出自 `sqlglot` 的 `Source` 节点，不是猜的）；
///   - CTE：把 body 重新生成再取输出列（`rds_sql::cte_columns`）；
///   - 结果集：这条语句自己的输出列，`expression` 位放 `sqlglot` 给的原文表达式。
fn canvas_view(
    sql: &str,
    dialect: SqlDialect,
    catalog: &dyn TableCatalog,
    table: &TableGraphView,
) -> LineageCanvasView {
    // 星号先按会话目录展开（`qualify_columns`）：展开失败/无目录就按原文走，行为与今天一致
    let expanded = expand_stars_with(sql, dialect, catalog);
    let columns_sql = expanded.as_deref().unwrap_or(sql);
    let ctes: Vec<(String, Vec<String>)> = cte_columns(columns_sql, dialect);
    let projected = output_columns(columns_sql, dialect).unwrap_or_default();
    let original_had_star = output_columns(sql, dialect)
        .unwrap_or_default()
        .iter()
        .any(|column| column.contains('*'));
    let named: Vec<String> = projected
        .iter()
        .filter(|column| !column.contains('*'))
        .cloned()
        .collect();
    let scan = result_expressions(columns_sql, dialect, catalog, &named, &projected);
    let expressions = &scan.expressions;

    let cards: Vec<LineageCardView> = table
        .nodes
        .iter()
        .map(|node| {
            let mut card = LineageCardView {
                name: node.name.clone(),
                cte: node.cte,
                result_set: node.result_set,
                fields: Vec::new(),
                note: None,
            };
            if node.result_set {
                let star = projected.iter().any(|column| column.contains('*'));
                card.fields = named
                    .iter()
                    .map(|column| {
                        let (expression, stop) = expressions
                            .get(column)
                            .cloned()
                            .unwrap_or_default();
                        LineageFieldView {
                            name: column.clone(),
                            expression,
                            stop,
                        }
                    })
                    .collect();
                card.note = if star {
                    Some("`SELECT *` 不展开：卡片里只列写明的列".to_string())
                } else if expanded.is_some() && original_had_star {
                    Some("`SELECT *` 已按会话目录展开成真实列".to_string())
                } else if named.len() > EXPRESSION_BUDGET {
                    Some(format!(
                        "{} 个字段，超过 {EXPRESSION_BUDGET} 个不算表达式（点字段照样看链条）",
                        named.len()
                    ))
                } else {
                    None
                };
            } else if node.cte {
                let fields = ctes
                    .iter()
                    .find(|(name, _)| name.eq_ignore_ascii_case(&node.name))
                    .map(|(_, columns)| columns.clone())
                    .unwrap_or_default();
                card.fields = fields
                    .into_iter()
                    .map(|column| LineageFieldView {
                        name: column,
                        expression: String::new(),
                        stop: false,
                    })
                    .collect();
                card.note = Some(if expanded.is_some() && original_had_star {
                    "CTE · 中间集合（`*` 已按会话目录展开）".to_string()
                } else {
                    "CTE · 中间集合（字段取自它的 body）".to_string()
                });
            } else {
                match catalog.columns_of(&node.name) {
                    Some(columns) if !columns.is_empty() => {
                        card.fields = columns
                            .into_iter()
                            .map(|(name, kind)| LineageFieldView {
                                name,
                                expression: kind,
                                stop: false,
                            })
                            .collect();
                    }
                    _ => {
                        // 目录里没有这张表：退到「这条语句引用到的列」——同样是 sqlglot 给的
                        // 事实，只是范围是这句话里用到的列，不是整张表的结构。
                        let used = scan.referenced_columns(&node.name);
                        if used.is_empty() {
                            card.note = Some(
                                "会话目录里没有这张表，语句里也没有落到它的列：点结果集字段仍可追到这里"
                                    .to_string(),
                            );
                        } else {
                            card.fields = used
                                .into_iter()
                                .map(|name| LineageFieldView {
                                    name,
                                    expression: String::new(),
                                    stop: false,
                                })
                                .collect();
                            card.note = Some(
                                "会话目录里没有这张表：只列能追到的列（这条语句输出字段的上游）"
                                    .to_string(),
                            );
                        }
                    }
                }
            }
            card
        })
        .collect();

    LineageCanvasView {
        cards,
        edges: table.edges.clone(),
        target: table.target,
    }
}

/// 逐列扫描的产物：结果集第二行小字 + 每张表被这条语句引用到的列
///
/// `tables` 是「目录缺席时的兜底」：`sqlglot` 的 `Source` 节点本来就写着这一列落在哪张表，
/// 只是以前只拿去画链、没留给卡片。
struct ColumnScan {
    expressions: std::collections::HashMap<String, (String, bool)>,
    /// (表名, 列名)，按首次出现顺序；表名已归一（有目录时是限定名）
    sources: Vec<(String, String)>,
}

impl ColumnScan {
    /// 这张表被语句引用到的列（去重、保持出现顺序）
    fn referenced_columns(&self, table: &str) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for (source, column) in &self.sources {
            if source.eq_ignore_ascii_case(table) && !out.contains(column) {
                out.push(column.clone());
            }
        }
        out
    }
}

/// 结果集每个字段的第二行小字（表达式）+ 是否断在中途，顺带收集表 → 引用列
///
/// 一列一次解析：超过 [`EXPRESSION_BUDGET`] 就不算（卡片只显示字段名），
/// 免得打开弹窗变成几百次解析。
fn result_expressions(
    sql: &str,
    dialect: SqlDialect,
    catalog: &dyn TableCatalog,
    named: &[String],
    projected: &[String],
) -> ColumnScan {
    let mut scan = ColumnScan {
        expressions: std::collections::HashMap::new(),
        sources: Vec::new(),
    };
    if named.len() > EXPRESSION_BUDGET || projected.iter().any(|column| column.contains('*')) {
        return scan;
    }
    for column in named {
        if let Ok(lineage) = column_lineage_with(sql, dialect, column, catalog) {
            let expression = lineage
                .nodes
                .first()
                .and_then(|node| node.expression.clone())
                .unwrap_or_default();
            scan.expressions
                .insert(column.clone(), (expression, stops_at_expression(&lineage)));
            for node in &lineage.nodes {
                // 只要真表列：`derived` 是 CTE / 子查询那一层，不能当基表
                if node.kind != ColumnNodeKind::Source || node.derived {
                    continue;
                }
                let Some(source) = node.source.clone() else {
                    continue;
                };
                if !scan
                    .sources
                    .iter()
                    .any(|(table, name)| table == &source && name == &node.name)
                {
                    scan.sources.push((source, node.name.clone()));
                }
            }
        }
    }
    scan
}

/// 链是否断在「表达式」这一层（窗口套聚合、CTE 没投影该列）：卡片上用一个小标记提示
fn stops_at_expression(lineage: &ColumnLineage) -> bool {
    lineage.nodes.iter().enumerate().any(|(index, node)| {
        if index == 0 || lineage.edges.iter().any(|edge| edge.from == index) {
            return false;
        }
        match node.kind {
            ColumnNodeKind::Expression => node.expression.is_some(),
            ColumnNodeKind::Source => node.derived,
            ColumnNodeKind::Output => false,
        }
    })
}

/// 单列链条（无目录版）
pub fn column_chain(
    text: &str,
    selection: Option<Range<usize>>,
    statement: Option<usize>,
    dialect: SqlDialect,
    column: &str,
) -> Option<ColumnChainView> {
    column_chain_with(text, selection, statement, dialect, &NoCatalog, column)
}

/// 单列链条：点画板上的字段之后，右侧浮层显示的内容
///
/// `None` = 这次没算出链（语句要选 / 解析失败 / 这一列追不动）；原因在看板快照的
/// `problem` 里，调用方不要把 `None` 当成「没有上游」。
pub fn column_chain_with(
    text: &str,
    selection: Option<Range<usize>>,
    statement: Option<usize>,
    dialect: SqlDialect,
    catalog: &dyn TableCatalog,
    column: &str,
) -> Option<ColumnChainView> {
    let scope = scoped(text, selection);
    let Picked::One { sql, .. } = pick(&scope, statement, dialect) else {
        return None;
    };
    let lineage = column_lineage_with(sql, dialect, column, catalog).ok()?;
    let mut path: Vec<usize> = Vec::new();
    let root = chain_step(&lineage, 0, &mut path);
    let hops = depth_of(&root).saturating_sub(1);
    let mut notes = Vec::new();
    let ctes = lineage
        .nodes
        .iter()
        .filter(|node| node.derived)
        .map(|node| node.source.clone().unwrap_or_default())
        .filter(|name| !name.is_empty())
        .collect::<HashSet<String>>();
    if !ctes.is_empty() {
        notes.push(format!(
            "已穿透 {} 层 CTE：{}",
            ctes.len(),
            ctes.into_iter().collect::<Vec<_>>().join("、")
        ));
    }
    if hops == 0 {
        notes.push("这一列没有上游：常量 / 窗口序号，或目录里没有这张表".to_string());
    }
    Some(ColumnChainView {
        column: column.to_string(),
        root,
        hops,
        notes,
    })
}

/// 链条树的一节（`path` 是当前路径上的节点下标：防环，只防同一条路径）
fn chain_step(lineage: &ColumnLineage, index: usize, path: &mut Vec<usize>) -> ChainStepView {
    let node = &lineage.nodes[index];
    let note = match node.kind {
        ColumnNodeKind::Output => "输出列",
        ColumnNodeKind::Expression => "表达式",
        ColumnNodeKind::Source => {
            if node.derived {
                "CTE 列"
            } else {
                "基表列"
            }
        }
    };
    let card = match node.kind {
        ColumnNodeKind::Output => Some("结果集".to_string()),
        _ => node.source.clone(),
    };

    if path.contains(&index) || path.len() > 64 {
        return ChainStepView {
            label: node.name.clone(),
            card,
            note: Some(note.to_string()),
            expression: node.expression.clone(),
            stop: Some("链条在这里成环，已停止（递归 CTE / 自引用）".to_string()),
            children: Vec::new(),
        };
    }
    path.push(index);
    let children: Vec<ChainStepView> = lineage
        .edges
        .iter()
        .filter(|edge| edge.from == index && edge.to < lineage.nodes.len())
        .map(|edge| chain_step(lineage, edge.to, path))
        .collect();
    path.pop();

    let stop = if children.is_empty() && index != 0 {
        match node.kind {
            ColumnNodeKind::Expression if node.expression.is_some() => {
                Some("断在表达式：sqlglot 不再给更上游的列（窗口套聚合常见）".to_string())
            }
            ColumnNodeKind::Source if node.derived => {
                Some("断在 CTE 边界：上游 CTE 没有投影这一列（真引擎执行到这里会报错）".to_string())
            }
            _ => None,
        }
    } else {
        None
    };

    ChainStepView {
        label: node.name.clone(),
        card,
        note: Some(note.to_string()),
        expression: node.expression.clone(),
        stop,
        children,
    }
}

/// 树的层数（根算 1 层）
fn depth_of(step: &ChainStepView) -> usize {
    1 + step.children.iter().map(depth_of).max().unwrap_or(0)
}

/// 列级：某一列 → 上游链（`column` 来自列级 tab 的选择）
fn column_state(
    sql: &str,
    scope: &Scope<'_>,
    position: Option<(usize, usize)>,
    dialect: SqlDialect,
    catalog: &dyn TableCatalog,
    column: &str,
) -> SqlPanelState {
    if column.contains('*') {
        return SqlPanelState::new(
            SqlPanelKind::Lineage,
            headline(scope.label, position, "星号没有单列血缘"),
        )
        .with_problem("星号（`*`）没有单列血缘：先写明列名（或 `t.*` 里的具体列），再逐列追源");
    }
    // 只算一次：图就是唯一事实源（逐跳清单、节点数、源头数、mermaid 全从它出）
    match column_lineage_with(sql, dialect, column, catalog) {
        Ok(lineage) => {
            let hops = lineage.nodes.len().saturating_sub(1);
            let sources = lineage
                .nodes
                .iter()
                .filter(|node| node.kind == ColumnNodeKind::Source)
                .count();
            let mut state = SqlPanelState::new(
                SqlPanelKind::Lineage,
                headline(
                    scope.label,
                    position,
                    &format!("{column} ← {hops} 跳 · {sources} 个源头"),
                ),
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
            state.detail = Some(lineage.to_mermaid());
            // 不设规模上限：这条链多长就画多长（卡片收起的表级画板同样不截断）
            state.graph = Some(graph_view(&lineage));
            if lineage.nodes.len() <= 1 && state.problem.is_none() {
                // 不一律说"缺表目录"：常量列 / 窗口序号本来就无上游，那是另一种原因
                state.problem = Some(
                    "只追到输出列本身：这一列可能是常量或窗口序号（本来就没有上游列），也可能上游是基表列、而会话目录里没有这张表（未连库 / 列还没加载完）"
                        .to_string(),
                );
            }
            state
        }
        Err(error) => {
            if !scope_mentions(sql, dialect, column) {
                return SqlPanelState::new(
                    SqlPanelKind::Lineage,
                    headline(scope.label, position, &format!("未找到列「{column}」")),
                )
                .with_problem(format!(
                    "这条语句的列引用里没有「{column}」——确认它是不是输出列（表名 / 别名不在列级里追）"
                ));
            }
            SqlPanelState::new(
                SqlPanelKind::Lineage,
                headline(scope.label, position, &format!("追不到「{column}」")),
            )
            .with_problem(format!(
                "静态追不到「{column}」的来源（穿透基表列需要会话目录里这张表的列）：{error}"
            ))
        }
    }
}

/// 表级语义图 → 面板视图
fn table_graph_view(lineage: &rds_sql::TableLineage) -> TableGraphView {
    TableGraphView {
        nodes: lineage
            .nodes
            .iter()
            .enumerate()
            .map(|(index, node)| TableNodeView {
                name: node.name.clone(),
                result_set: index == lineage.target && lineage.into_result_set(),
                cte: node.kind == rds_sql::TableNodeKind::Cte,
            })
            .collect(),
        edges: lineage
            .edges
            .iter()
            .map(|edge| TableEdgeView {
                from: edge.from,
                to: edge.to,
                written: edge.written,
            })
            .collect(),
        target: lineage.target,
    }
}

/// 表级图 → 通用血缘图（复用同一套画布；结果集节点用 `LineageKind::ResultSet`）
///
/// **方向要翻**：画布的约定是「`nodes[0]` 是根、边从根指向来源」（列级图就是输出列在
/// index 0）。表级血缘的边是「来源 → 目标」，所以这里把目标排到 0、边反过来，
/// 得到与列级一致的读法：目标在最右，枝向往左铺开的来源。
fn as_lineage_graph(table: &TableGraphView) -> LineageGraphView {
    let mut order: Vec<usize> = vec![table.target];
    order.extend((0..table.nodes.len()).filter(|index| *index != table.target));
    let position = |old: usize| {
        order
            .iter()
            .position(|index| *index == old)
            .unwrap_or_default()
    };
    LineageGraphView {
        nodes: order
            .iter()
            .map(|index| {
                let node = &table.nodes[*index];
                LineageNodeView {
                    label: node.name.clone(),
                    note: if node.result_set {
                        "结果集（不落库）".to_string()
                    } else if node.cte {
                        "CTE · 中间集合".to_string()
                    } else if *index == table.target {
                        "写入目标".to_string()
                    } else {
                        "来源表".to_string()
                    },
                    kind: if node.result_set {
                        LineageKind::ResultSet
                    } else if node.cte {
                        LineageKind::Cte
                    } else if *index == table.target {
                        LineageKind::Output
                    } else {
                        LineageKind::Source
                    },
                }
            })
            .collect(),
        edges: table
            .edges
            .iter()
            .map(|edge| LineageEdgeView {
                from: position(edge.to),
                to: position(edge.from),
            })
            .collect(),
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

/// 列引用的末段（`o.amount` → `amount`；裸名原样）
fn last_segment(column: &str) -> &str {
    column.rsplit('.').next().unwrap_or(column)
}

#[cfg(test)]
mod tests {
    use super::{
        column_chain_with, last_segment, lineage_column_panel_with, lineage_panel,
        lineage_panel_with,
    };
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

    /// 字符区间：`needle` 在 `text` 里的**字符**起止（内核给字符偏移，不是字节）
    fn chars_of(text: &str, needle: &str) -> std::ops::Range<usize> {
        let byte = text
            .find(needle)
            .unwrap_or_else(|| panic!("文本里有 {needle}"));
        let start = text[..byte].chars().count();
        start..start + needle.chars().count()
    }

    #[test]
    fn a_single_select_draws_the_result_set() {
        let text = "SELECT o.amount, o.qty FROM shop.orders o";
        let state = lineage_panel(text, None, None, SqlDialect::Duckdb);
        assert_eq!(state.kind, SqlPanelKind::Lineage);
        assert!(
            state.summary.starts_with("文档 · "),
            "摘要：{}",
            state.summary
        );

        let graph = state.graph.clone().expect("纯查询也要出表级图");
        assert!(
            graph
                .nodes
                .iter()
                .any(|node| node.kind == LineageKind::ResultSet),
            "纯 SELECT 的目标是虚拟结果集：{:?}",
            graph.nodes
        );
        let table = state
            .lineage
            .as_ref()
            .and_then(|lineage| lineage.table.as_ref())
            .expect("表级视图要带 target（画布据此把目标摆在顶层）");
        assert!(table.nodes[table.target].result_set, "末尾节点是结果集");
        assert!(
            table.nodes.iter().any(|node| node.name == "shop.orders"),
            "来源表要进图：{:?}",
            table.nodes
        );
        assert!(
            table.edges.iter().all(|edge| !edge.written),
            "只进结果集的边不是真实写入"
        );
        // 虚线是「这不是一张表」的硬标记
        let detail = state.detail.expect("源码档");
        assert!(detail.contains("-.->"), "结果集用虚线：{detail}");
        assert!(detail.contains("结果集"));
    }

    #[test]
    fn an_insert_marks_the_written_target() {
        let text = "INSERT INTO shop.daily SELECT o.amount FROM shop.orders o";
        let state = lineage_panel(text, None, None, SqlDialect::Duckdb);
        let table = state
            .lineage
            .as_ref()
            .and_then(|lineage| lineage.table.as_ref())
            .expect("表级视图");
        assert!(
            table.nodes[table.target].name == "shop.daily" && !table.nodes[table.target].result_set,
            "目标是真实表：{:?}",
            table.nodes
        );
        assert!(
            table.edges.iter().all(|edge| edge.written),
            "真实写入用实线"
        );
        let detail = state.detail.expect("源码档");
        assert!(detail.contains("-->"), "真实写入用实线：{detail}");
        assert!(!detail.contains("-.->"));
    }

    #[test]
    fn a_document_with_two_statements_asks_which_one() {
        let text = "SELECT 1 AS a;\nSELECT o.amount FROM shop.orders o;";
        let state = lineage_panel(text, None, None, SqlDialect::Postgres);
        assert_eq!(state.picker.len(), 2, "两条语句就要给两条候选");
        assert_eq!(state.picker[1].line, 2);
        assert!(state.graph.is_none(), "没选之前不画图");
        assert!(
            state.summary.contains("共 2 条语句"),
            "摘要：{}",
            state.summary
        );
        // 选择器不是空面板：is_empty 要把 picker 算进去
        assert!(!state.is_empty());
        let problem = state.problem.as_deref().expect("要说明为什么没有图");
        assert!(problem.contains("选一条"), "问题句：{problem}");
    }

    #[test]
    fn the_chosen_statement_is_the_only_one_analyzed() {
        let text = "SELECT 1 AS a;\nINSERT INTO shop.daily SELECT SUM(o.amount) AS total FROM shop.orders o;";
        let state = lineage_panel_with(text, None, Some(1), SqlDialect::Postgres, &shop_catalog());
        assert!(
            state.summary.contains("第 2/2 条"),
            "摘要：{}",
            state.summary
        );
        let table = state
            .lineage
            .as_ref()
            .and_then(|lineage| lineage.table.as_ref())
            .expect("选中的那条要出表级视图");
        assert_eq!(table.nodes[table.target].name, "shop.daily");
        assert!(table.nodes.iter().any(|node| node.name == "shop.orders"));
        assert!(state.graph.is_some(), "选中的那条要出图");
    }

    #[test]
    fn a_selection_limits_the_scope() {
        let text = "SELECT 1 AS a;\nSELECT o.amount FROM shop.orders o;";
        let range = chars_of(text, "SELECT o.amount FROM shop.orders o");
        let state = lineage_panel(text, Some(range), None, SqlDialect::Postgres);
        assert!(
            state.summary.starts_with("选区 · "),
            "摘要：{}",
            state.summary
        );
        assert!(state.picker.is_empty(), "选区只有一条语句，不该再问");
        let graph = state.graph.expect("选区里的语句要出图");
        assert!(graph.nodes.iter().any(|node| node.label == "shop.orders"));
    }

    #[test]
    fn a_broken_selection_is_reported_not_downgraded() {
        let text = "SELECT o.amount, o.qty FROM shop.orders o";
        let range = chars_of(text, "o.amount");
        let state = lineage_panel(text, Some(range), None, SqlDialect::Duckdb);
        assert!(state.graph.is_none(), "不完整的选区不画图，不退回整句");
        let problem = state.problem.expect("要说明原因");
        assert!(problem.contains("选区"), "问题句：{problem}");
        assert!(problem.contains("完整"), "要点明要选整条语句：{problem}");
    }

    #[test]
    fn wildcards_are_kept_out_of_the_column_chips() {
        let text = "SELECT * FROM shop.orders";
        let state = lineage_panel(text, None, None, SqlDialect::Duckdb);
        let lineage = state.lineage.expect("表级 tab 也要带上列清单与说明");
        assert!(
            lineage.columns.is_empty(),
            "星号不进列 chip：{:?}",
            lineage.columns
        );
        assert!(
            lineage.notes.iter().any(|note| note.contains("不展开")),
            "要说明星号不展开：{:?}",
            lineage.notes
        );
        assert!(lineage.active_column.is_none(), "表级 tab 没有选中列");
    }

    #[test]
    fn named_columns_fill_the_column_chips() {
        let text = "SELECT o.amount AS amount, o.qty * 1 AS qty FROM shop.orders o";
        let state = lineage_panel(text, None, None, SqlDialect::Duckdb);
        let lineage = state.lineage.expect("lineage 快照");
        assert_eq!(
            lineage.columns,
            vec!["amount".to_string(), "qty".to_string()]
        );
        assert_eq!(lineage.scope, "文档");
    }

    #[test]
    fn a_chosen_column_draws_its_chain() {
        let text = "SELECT SUM(o.amount) AS total FROM shop.orders o";
        let catalog = shop_catalog();
        let state =
            lineage_column_panel_with(text, None, None, SqlDialect::Duckdb, &catalog, "total");
        assert!(state.summary.contains("total"), "摘要：{}", state.summary);
        assert!(state.summary.contains("个源头"), "摘要：{}", state.summary);
        let graph = state.graph.expect("有目录就一定能画图");
        assert_eq!(graph.nodes[0].kind, LineageKind::Output);
        assert!(
            graph
                .nodes
                .iter()
                .any(|node| node.label == "amount" && node.note.contains("shop.orders")),
            "基表列要标成 shop.orders：{:?}",
            graph.nodes
        );
        let lineage = state.lineage.expect("列级 tab 也要带 lineage 快照");
        assert_eq!(lineage.active_column.as_deref(), Some("total"));
        assert_eq!(lineage.columns, vec!["total".to_string()]);
        assert!(
            lineage.table.is_some(),
            "表级内容在同一个弹窗里，两个 tab 都有东西"
        );
    }

    #[test]
    fn a_star_column_is_refused() {
        let text = "SELECT * FROM shop.orders";
        let state =
            lineage_column_panel_with(text, None, None, SqlDialect::Duckdb, &super::NoCatalog, "*");
        assert!(state.graph.is_none());
        let problem = state.problem.expect("要说明原因");
        assert!(problem.contains("星号"), "问题句：{problem}");
    }

    #[test]
    fn an_empty_document_explains_itself() {
        let state = lineage_panel("   ", None, None, SqlDialect::Duckdb);
        assert!(state.is_empty());
        let problem = state.problem.expect("要说明原因");
        assert!(problem.contains("没有 SQL"), "问题句：{problem}");
        assert_eq!(state.summary, "文档 · 没有可分析的语句");
    }

    /// 多字节注释在前：字符偏移 → 字节的换算不能错位
    #[test]
    fn multibyte_text_before_the_selection_keeps_the_scope_aligned() {
        let text = "-- 统计订单合计\nSELECT o.amount FROM shop.orders o;";
        let range = chars_of(text, "SELECT o.amount FROM shop.orders o");
        let state = lineage_panel(text, Some(range), None, SqlDialect::Duckdb);
        assert!(
            state.summary.starts_with("选区 · "),
            "摘要：{}",
            state.summary
        );
        let graph = state.graph.expect("换算错位会解析失败，必须出图");
        assert!(graph.nodes.iter().any(|node| node.label == "shop.orders"));
    }

    #[test]
    fn last_segment_strips_the_qualifier() {
        assert_eq!(last_segment("o.amount"), "amount");
        assert_eq!(last_segment("amount"), "amount");
    }

    /// 画板：三类卡片都在，结果集与 CTE 的字段各自来自哪里要分开
    #[test]
    fn the_canvas_carries_each_card_fields() {
        let text =
            "WITH c AS (SELECT o.amount FROM shop.orders o) SELECT c.amount AS amount FROM c";
        let state = lineage_panel_with(text, None, None, SqlDialect::Duckdb, &shop_catalog());
        let canvas = state
            .lineage
            .as_ref()
            .and_then(|lineage| lineage.canvas.as_ref())
            .expect("画板要跟着快照一起出");

        let names: Vec<&str> = canvas.cards.iter().map(|card| card.name.as_str()).collect();
        assert!(names.contains(&"shop.orders"), "基表在画板里：{names:?}");
        assert!(
            names.iter().any(|name| name.eq_ignore_ascii_case("c")),
            "CTE 在画板里：{names:?}"
        );
        assert!(canvas.cards[canvas.target].result_set, "目标是虚拟结果集");

        let result = &canvas.cards[canvas.target];
        assert_eq!(result.fields.len(), 1);
        assert_eq!(result.fields[0].name, "amount");
        assert!(
            !result.fields[0].expression.is_empty(),
            "结果集字段要带表达式（卡片第二行）"
        );

        let cte = canvas.cards.iter().find(|card| card.cte).expect("CTE 卡片");
        assert_eq!(
            cte.fields.len(),
            1,
            "CTE 字段取自它的 body：{:?}",
            cte.fields
        );
        assert!(
            canvas.edges.iter().any(|edge| !edge.written),
            "纯查询的边是虚线"
        );
    }

    /// 目录里有表：字段行第二行放列类型（不猜、不空着）
    #[test]
    fn a_catalogued_table_shows_its_column_types() {
        let text = "SELECT SUM(o.amount) AS total FROM shop.orders o";
        let state = lineage_panel_with(text, None, None, SqlDialect::Duckdb, &shop_catalog());
        let canvas = state
            .lineage
            .and_then(|lineage| lineage.canvas)
            .expect("画板");
        let table = canvas
            .cards
            .iter()
            .find(|card| card.name == "shop.orders")
            .expect("基表卡片");
        assert!(
            table
                .fields
                .iter()
                .any(|field| field.name == "amount" && field.expression.contains("decimal")),
            "列类型当第二行：{:?}",
            table.fields
        );
    }

    /// 星号按会话目录展开：卡片里必须是真实列名，且口径说明要说清是"展开"来的
    ///
    /// 展开是 `qualify_columns` 的活（`rds_sql::expand_stars_with`）；这里钉的是
    /// **画板看到的字段清单**，不是 SQL 文本——展开结果绝不回写编辑器。
    #[test]
    fn a_star_cte_lists_real_columns_from_the_catalog() {
        let text = "WITH picked AS (SELECT * FROM shop.orders) SELECT * FROM picked";
        let state = lineage_panel_with(text, None, None, SqlDialect::Duckdb, &shop_catalog());
        assert_eq!(state.problem, None, "这条语句不该有问题句");
        let canvas = state
            .lineage
            .and_then(|lineage| lineage.canvas)
            .expect("画板");

        let cte = canvas.cards.iter().find(|card| card.cte).expect("CTE 卡片");
        let names: Vec<&str> = cte.fields.iter().map(|field| field.name.as_str()).collect();
        assert_eq!(names, vec!["amount", "qty"], "CTE 字段应是目录里的列");
        assert!(
            cte.note.as_deref().unwrap_or("").contains("展开"),
            "要说明字段是展开来的：{:?}",
            cte.note
        );

        let result = canvas
            .cards
            .iter()
            .find(|card| card.result_set)
            .expect("结果集卡片");
        assert_eq!(
            result
                .fields
                .iter()
                .map(|field| field.name.as_str())
                .collect::<Vec<_>>(),
            vec!["amount", "qty"],
            "结果集也不该再有星号"
        );
    }

    /// 点字段拿到的链条要穿透 CTE，并且 CTE 那一跳留在树上
    #[test]
    fn a_field_chain_climbs_through_the_cte() {
        let text = "WITH cs AS (SELECT o.amount FROM shop.orders o) \
                    SELECT SUM(cs.amount) AS total FROM cs";
        let chain = column_chain_with(
            text,
            None,
            None,
            SqlDialect::Duckdb,
            &shop_catalog(),
            "total",
        )
        .expect("这条列一定能追出链条");

        assert_eq!(chain.column, "total");
        assert_eq!(chain.root.label, "total");
        // 结果列 → CTE 列（`o.amount`）→ 基表列：中间那一跳就是 CTE 这一层
        assert_eq!(chain.hops, 2, "三节链：{:?}", chain.root);
        let middle = &chain.root.children[0];
        assert_eq!(middle.label, "amount", "CTE 列留在链上：{middle:?}");
        assert_eq!(middle.expression.as_deref(), Some("o.amount"));
        let deepest = middle.children.first().expect("基表列");
        assert_eq!(deepest.card.as_deref(), Some("shop.orders"), "{deepest:?}");
        assert_eq!(deepest.note.as_deref(), Some("基表列"));
    }

    /// 常量列没有上游：链条只有根，口径说明不冒充「缺目录」
    #[test]
    fn a_constant_column_chain_says_why_it_stops() {
        let chain = column_chain_with(
            "SELECT 1 AS one",
            None,
            None,
            SqlDialect::Duckdb,
            &shop_catalog(),
            "one",
        )
        .expect("常量列也能拿到链条（只有根）");
        assert_eq!(chain.hops, 0);
        assert!(chain.root.children.is_empty());
        assert!(
            chain.notes.iter().any(|note| note.contains("没有上游")),
            "要说清是本来就没有上游：{:?}",
            chain.notes
        );
    }

    /// 双 CTE 的真实文档：两张基表 + 两个 CTE + 结果集都要在画板上，边是 6 条
    ///
    /// 用户实测过这条语句「CTE 的临时结果集没画出来」——先钉住数据层：
    /// 卡片与边一个都不能少，缺的只可能是绘制/尺寸。
    #[test]
    fn the_two_cte_document_keeps_every_card_and_edge() {
        let text = "WITH customer_sales AS (
    SELECT
        c.customer_id,
        c.name AS customer_name,
        c.region,
        s.order_date,
        s.amount,
        s.tags,
        SUM(s.amount) OVER (PARTITION BY c.customer_id) AS month_accum,
        ROW_NUMBER() OVER (PARTITION BY c.customer_id ORDER BY s.order_date DESC) AS rn
    FROM customers c
    INNER JOIN sales s ON c.customer_id = s.customer_id
    WHERE c.is_active = true AND s.amount > 0
),
region_rank AS (
    SELECT region, SUM(amount) AS total_sales, RANK() OVER (ORDER BY SUM(amount) DESC) AS region_rank
    FROM customer_sales GROUP BY region
)
SELECT
    cs.customer_id,
    cs.customer_name,
    cs.region,
    rr.region_rank,
    cs.order_date AT TIME ZONE 'Asia/Shanghai' AS order_dt,
    CASE WHEN cs.month_accum > 10000 THEN 'high' ELSE 'low' END AS sales_level,
    UNNEST(cs.tags) AS tag_item,
    (SELECT MAX(sub.amount) FROM sales sub WHERE sub.customer_id = cs.customer_id) AS max_single_order
FROM customer_sales cs
LEFT JOIN region_rank rr ON cs.region = rr.region
WHERE cs.rn = 1";
        let state = lineage_panel(text, None, None, SqlDialect::Duckdb);
        assert_eq!(state.problem, None, "这条语句不该有问题句");
        let canvas = state
            .lineage
            .as_ref()
            .and_then(|lineage| lineage.canvas.clone())
            .expect("画板");

        let names: Vec<&str> = canvas.cards.iter().map(|card| card.name.as_str()).collect();
        for expected in [
            "customers",
            "sales",
            "customer_sales",
            "region_rank",
            "结果集",
        ] {
            assert!(
                names.contains(&expected),
                "卡片要在：{expected} / {names:?}"
            );
        }
        assert_eq!(canvas.cards.len(), 5, "{names:?}");
        assert_eq!(canvas.edges.len(), 6, "边：{:?}", canvas.edges);
        assert!(canvas.cards[canvas.target].result_set);

        let fields = |name: &str| -> Vec<String> {
            canvas
                .cards
                .iter()
                .find(|card| card.name == name)
                .map(|card| card.fields.iter().map(|f| f.name.clone()).collect())
                .unwrap_or_default()
        };
        // 两个 CTE 的字段来自各自的 body
        assert_eq!(
            fields("region_rank"),
            vec!["region", "total_sales", "region_rank"]
        );
        assert_eq!(
            fields("customer_sales").len(),
            8,
            "{:?}",
            fields("customer_sales")
        );
        // 没有目录的基表：退到「输出字段能追到的列」，不再是一片 0 字段
        assert_eq!(fields("customers"), vec!["customer_id", "name", "region"]);
        assert_eq!(fields("sales"), vec!["order_date", "amount", "tags"]);
        for name in ["customers", "sales"] {
            let note = canvas
                .cards
                .iter()
                .find(|card| card.name == name)
                .and_then(|card| card.note.clone())
                .unwrap_or_default();
            assert!(
                note.contains("会话目录里没有这张表"),
                "{name} 的说明：{note}"
            );
        }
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
