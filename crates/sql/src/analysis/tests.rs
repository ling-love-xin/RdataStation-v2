//! 能力出口的单测：六项能力各一条，口径按上游实测行为锁定。

use super::*;

fn users() -> Vec<(String, String)> {
    vec![
        ("id".to_string(), "int".to_string()),
        ("amount".to_string(), "decimal(12,2)".to_string()),
        ("name".to_string(), "varchar".to_string()),
    ]
}

#[test]
fn scope_report_lists_sources_and_qualifies_columns() {
    let report = scope_report(
        "SELECT o.id, t.total FROM orders o JOIN totals t ON o.id = t.id",
        SqlDialect::Ansi,
    )
    .expect("解析应成功");

    let aliases: Vec<&str> = report.sources.iter().map(|s| s.alias.as_str()).collect();
    assert!(aliases.contains(&"o"), "别名 o 应在来源列表里：{aliases:?}");
    assert!(aliases.contains(&"t"), "别名 t 应在来源列表里：{aliases:?}");
    let tables: Vec<&str> = report.sources.iter().map(|s| s.table.as_str()).collect();
    assert!(tables.contains(&"orders"), "真实表名应保留：{tables:?}");
    assert!(
        report.columns.iter().any(|c| c == "o.id"),
        "限定列应保留限定符：{:?}",
        report.columns
    );
}

#[test]
fn scope_report_does_not_need_catalog() {
    // 单表 FROM：裸列会被上游归位到唯一来源，所以这里只钉「不报错、能给出列」
    let report = scope_report("SELECT id FROM orders", SqlDialect::Ansi).expect("解析应成功");
    assert_eq!(report.sources.len(), 1, "单表 FROM 只有一个来源");
    assert!(
        report.columns.iter().any(|c| c == "id" || c == "orders.id"),
        "列引用应被记录：{:?}",
        report.columns
    );
}

#[test]
fn column_types_annotates_expression_result() {
    let tables = [TypedTable {
        qualified_name: "users".to_string(),
        columns: users(),
    }];
    let typed = column_types(
        "SELECT id, amount * 2 AS doubled FROM users",
        SqlDialect::Ansi,
        &tables,
    )
    .expect("标注应成功");

    assert_eq!(typed.len(), 2, "两列都应有类型：{typed:?}");
    assert_eq!(typed[0].data_type, "INT", "id 是 INT：{typed:?}");
    assert!(
        typed[1].data_type.starts_with("DECIMAL"),
        "decimal 乘 2 仍是 DECIMAL：{typed:?}"
    );
}

#[test]
fn column_types_returns_empty_without_catalog() {
    let typed = column_types("SELECT id FROM users", SqlDialect::Ansi, &[]).expect("空目录不报错");
    assert!(typed.is_empty(), "没有元数据就不标类型");
}

#[test]
fn lineage_traces_output_column_to_base_column() {
    let tables = [TypedTable {
        qualified_name: "orders".to_string(),
        columns: vec![
            ("amount".to_string(), "decimal".to_string()),
            ("id".to_string(), "int".to_string()),
        ],
    }];
    let steps = lineage_of_column(
        "SELECT SUM(amount) AS total FROM orders",
        SqlDialect::Ansi,
        "total",
        &tables,
    )
    .expect("血缘应可算");

    assert!(!steps.is_empty(), "应有血缘节点");
    assert_eq!(steps[0].name, "total", "第一跳是输出列：{steps:?}");
    assert!(
        steps.iter().any(|s| s.name.contains("amount")),
        "应追到基列 amount：{steps:?}"
    );
}

#[test]
fn diff_reports_structural_changes() {
    let changes = diff_summaries(
        "SELECT id FROM t",
        "SELECT id, name FROM t",
        SqlDialect::Ansi,
    )
    .expect("差异应可算");

    assert!(!changes.is_empty(), "应至少有一处变化");
    assert!(
        changes.iter().any(|c| c.structural),
        "新增投影列应被标为结构性改动：{changes:?}"
    );
    assert!(
        changes
            .iter()
            .filter(|c| c.structural)
            .any(|c| c.detail.contains("name")),
        "差异文本应提到新增的列：{changes:?}"
    );
}

#[test]
fn pushdown_moves_predicate_into_derived_table() {
    let sql = pushdown_sql(
        "SELECT * FROM (SELECT id, a FROM t) s WHERE s.a = 1",
        SqlDialect::Ansi,
    )
    .expect("改写应成功");
    assert!(
        sql.to_uppercase().contains("SELECT"),
        "应仍是可执行 SQL：{sql}"
    );
}

#[test]
fn plan_summary_reports_steps() {
    let plan = plan_summary("SELECT * FROM t WHERE a = 1", SqlDialect::Ansi).expect("计划应可算");
    assert!(plan.step_count >= 1, "至少一个算子：{plan:?}");
    assert!(!plan.mermaid.is_empty(), "算子图应有内容");
}

#[test]
fn plan_rejects_ddl() {
    let error =
        plan_summary("CREATE TABLE t (id INT)", SqlDialect::Ansi).expect_err("DDL 上游明确不支持");
    assert!(
        error.contains("Planner") || error.contains("not support"),
        "错误应透传上游口径：{error}"
    );
}

/// 面板要画树，光有 mermaid 不够：结构必须能被读出来，且依赖永远指向更早的算子
#[test]
fn a_plan_graph_exposes_steps_and_backward_dependencies() {
    let graph = plan_graph(
        "SELECT a, SUM(b) AS s FROM t WHERE a > 1 GROUP BY a ORDER BY s DESC",
        SqlDialect::Ansi,
    )
    .expect("计划应可算");
    assert!(
        graph.steps.len() >= 3,
        "至少 Scan / Aggregate / Sort：{graph:?}"
    );
    assert_eq!(
        graph.root,
        graph.steps.len() - 1,
        "根算子就是拓扑序最后一个"
    );
    for step in &graph.steps {
        assert_eq!(
            step.id,
            graph.steps.iter().position(|s| s.id == step.id).unwrap()
        );
        assert!(!step.kind.is_empty(), "算子类型不能空");
        for dep in &step.dependencies {
            assert!(*dep < step.id, "依赖只能指向更早的算子：{step:?}");
        }
    }
    // Scan 的标签带表名，且谓词下推后会标出来
    let scan = graph
        .steps
        .iter()
        .find(|step| step.kind == "Scan")
        .expect("聚合查询里应有一个 Scan");
    assert!(scan.label.contains('t'), "标签要带表名：{}", scan.label);
    assert!(!graph.mermaid.is_empty(), "mermaid 与结构同源，不能空");
}

#[test]
fn a_plan_graph_rejects_ddl_too() {
    let error =
        plan_graph("CREATE TABLE t (id INT)", SqlDialect::Ansi).expect_err("DDL 没有算子图");
    assert!(!error.is_empty(), "错误信息要能贴给用户看");
}

#[test]
fn time_format_converts_between_dialects() {
    let converted = translate_time_format("%Y-%m-%d", SqlDialect::Mysql, SqlDialect::Postgres);
    assert_eq!(converted, "YYYY-MM-DD", "MySQL → Postgres 格式串应转换");
    let same = translate_time_format("YYYY-MM-DD", SqlDialect::Postgres, SqlDialect::Postgres);
    assert_eq!(same, "YYYY-MM-DD", "同方言原样返回");
}

#[test]
fn prefs_default_on_and_round_trip() {
    let defaults = AnalysisPrefs::default();
    assert!(defaults.semantic_diagnostics);
    assert!(defaults.predicate_pushdown);
    assert!(defaults.hover_scope);

    set_prefs(AnalysisPrefs {
        semantic_diagnostics: false,
        predicate_pushdown: true,
        hover_scope: false,
    });
    let current = prefs();
    assert!(!current.semantic_diagnostics);
    assert!(current.predicate_pushdown);
    assert!(!current.hover_scope);

    // 复位，避免污染同进程里的其它用例（语言服务读的是同一份偏好）
    set_prefs(AnalysisPrefs::default());
}

// ===========================================================================
// 刀 5a：四项能力释放（类型串解析 / 目录按需 / 血缘图 / 优化管线）
// ===========================================================================

#[test]
fn normalize_type_name_uses_upstream_parser() {
    // 长度/精度不再被丢：旧手写实现会把 varchar(255) 变成 VARCHAR
    assert_eq!(
        normalize_type_name("varchar(255)", SqlDialect::Ansi),
        "VARCHAR(255)"
    );
    assert_eq!(
        normalize_type_name("decimal(12,2)", SqlDialect::Ansi),
        "DECIMAL(12,2)"
    );
    // 自定义域类型不再被错标成 TEXT
    let domain = normalize_type_name("my_domain", SqlDialect::Ansi);
    assert_eq!(domain, "MY_DOMAIN", "未知类型应保留名字：{domain}");
}

/// 只问 SQL 里出现的表（目录按需拉取的判据）
struct CountingCatalog {
    rows: Vec<(String, Vec<(String, String)>)>,
    asked: std::cell::Cell<usize>,
}

impl TableCatalog for CountingCatalog {
    fn columns_of(&self, table: &str) -> Option<Vec<(String, String)>> {
        self.asked.set(self.asked.get() + 1);
        self.rows
            .iter()
            .find(|(name, _)| name == table || name.rsplit('.').next() == Some(table))
            .map(|(_, columns)| columns.clone())
    }
}

#[test]
fn catalog_is_asked_only_for_tables_in_the_sql() {
    let rows: Vec<(String, Vec<(String, String)>)> =
        ["orders", "customers", "products", "unused_a", "unused_b"]
            .into_iter()
            .map(|name| (name.to_string(), users()))
            .collect();
    let catalog = CountingCatalog {
        rows,
        asked: std::cell::Cell::new(0),
    };

    let typed = column_types_with(
        "SELECT id, amount * 2 AS doubled FROM orders",
        SqlDialect::Ansi,
        &catalog,
    )
    .expect("标注应成功");
    assert_eq!(typed.len(), 2, "两列都应有类型：{typed:?}");

    // 一张表最多问两次（原文形状 + 末段），全量灌入才会问到 5 张
    let asked = catalog.asked.get();
    assert!(asked <= 2, "只应问 SQL 里出现的表，实际问了 {asked} 次");
}

#[test]
fn lineage_diagram_exports_mermaid_and_sources() {
    let tables = [TypedTable {
        qualified_name: "orders".to_string(),
        columns: users(),
    }];
    let diagram = lineage_diagram(
        "SELECT SUM(amount) AS total FROM orders",
        SqlDialect::Ansi,
        "total",
        &tables,
    )
    .expect("血缘图应可算");

    assert!(
        diagram.mermaid.contains("total"),
        "mermaid 图里应有输出列：{}",
        diagram.mermaid
    );
    assert!(!diagram.dot.is_empty(), "应有 dot 图");
    assert!(
        diagram.tables.iter().any(|t| t.contains("orders")),
        "应追到源表：{:?}",
        diagram.tables
    );
    assert!(
        diagram.columns.iter().any(|c| c.contains("amount")),
        "应追到源列：{:?}",
        diagram.columns
    );
}

#[test]
fn lineage_works_without_catalog_for_expression_columns() {
    // 纯表达式列（不穿透源表）不需要目录：旧口径"没目录就返回空"会把这类场景一并吞掉
    let diagram = lineage_diagram(
        "SELECT amount * 2 AS doubled FROM orders",
        SqlDialect::Ansi,
        "doubled",
        &[],
    )
    .expect("纯表达式列不靠目录也应能出图");
    assert!(!diagram.mermaid.is_empty(), "应有 mermaid 图");
}

#[test]
fn column_lineage_keeps_the_merge_instead_of_flattening_it() {
    let lineage = column_lineage(
        "SELECT SUM(amount * qty) AS total FROM orders",
        SqlDialect::Ansi,
        "total",
        &[],
    )
    .expect("SUM 有两个上游，结构应可算");

    assert_eq!(lineage.column, "total");
    assert_eq!(
        lineage.nodes[0].kind,
        ColumnNodeKind::Output,
        "根永远是输出列：{:?}",
        lineage.nodes
    );
    assert_eq!(
        lineage.nodes.len(),
        lineage.edges.len() + 1,
        "树形：边 = 节点 - 1（有共享节点说明拍平了）"
    );
    // 汇合关系是扁平出口（`LineageStep` 逐行列表）一定会丢的那部分：
    // `total` 同时吃 `amount` 与 `qty`，两条边都从根出发
    let mut children = std::collections::BTreeMap::new();
    for edge in &lineage.edges {
        *children.entry(edge.from).or_insert(0) += 1;
    }
    assert_eq!(
        children.get(&0),
        Some(&2),
        "SUM(amount * qty) 应分叉成两条边：{:?}",
        lineage.edges
    );
}

#[test]
fn optimize_runs_whole_pipeline() {
    let sql = optimize_sql(
        "SELECT 1 + 2 AS n, id FROM (SELECT id FROM orders WHERE 1 = 1) t",
        SqlDialect::Ansi,
    )
    .expect("优化应成功");

    // 改写结果必须仍可解析（不能产出坏 SQL）
    parse(&sql, to_inner_dialect(SqlDialect::Ansi)).expect("优化结果应可再解析");
    // 常量折叠是 optimize 的第一段：`1 + 2` 应被折成 `3`
    assert!(sql.contains('3'), "常量折叠应生效：{sql}");
}

// ===========================================================================
// 刀：来源归一（别名 → 限定表名 / 派生来源打标记）
// ===========================================================================

/// 上游 `source_name` 给的是别名 `o`：有目录时必须换成 `shop.orders`
#[test]
fn a_source_alias_is_normalized_to_the_qualified_table() {
    let tables = [TypedTable {
        qualified_name: "shop.orders".to_string(),
        columns: vec![
            ("id".to_string(), "int".to_string()),
            ("amount".to_string(), "numeric".to_string()),
        ],
    }];
    let lineage = column_lineage(
        "SELECT o.amount * 2 AS doubled FROM shop.orders o",
        SqlDialect::Ansi,
        "doubled",
        &tables,
    )
    .expect("表达式列应可算");

    let leaf = lineage
        .nodes
        .iter()
        .find(|node| node.kind == ColumnNodeKind::Source)
        .expect("应有一个源列叶子");
    assert_eq!(
        leaf.source.as_deref(),
        Some("shop.orders"),
        "别名要归一成限定名，不能留 `o`：{:?}",
        lineage.nodes
    );
    assert!(!leaf.derived, "真实表不是派生来源");

    let mermaid = lineage.to_mermaid();
    assert!(
        mermaid.contains("shop.orders.amount"),
        "mermaid 标签要与图同源（限定名）：{mermaid}"
    );
}

/// 没有目录也能把别名换成**语句里写明的**限定名（`scope_report` 来自 AST，不查元数据）
#[test]
fn an_alias_is_normalized_from_the_statement_itself() {
    let lineage = column_lineage(
        "SELECT o.amount * 2 AS doubled FROM shop.orders o",
        SqlDialect::Ansi,
        "doubled",
        &[],
    )
    .expect("表达式列应可算");
    let leaf = lineage
        .nodes
        .iter()
        .find(|node| node.kind == ColumnNodeKind::Source)
        .expect("应有一个源列叶子");
    assert_eq!(
        leaf.source.as_deref(),
        Some("shop.orders"),
        "别名换成语句里写的表名，不需要目录：{:?}",
        lineage.nodes
    );
}

/// 语句只写裸表名、又没有目录：保持裸名，不编造 schema
#[test]
fn a_bare_table_name_stays_bare_without_a_catalog() {
    let lineage = column_lineage(
        "SELECT o.amount * 2 AS doubled FROM orders o",
        SqlDialect::Ansi,
        "doubled",
        &[],
    )
    .expect("表达式列应可算");
    let leaf = lineage
        .nodes
        .iter()
        .find(|node| node.kind == ColumnNodeKind::Source)
        .expect("应有一个源列叶子");
    assert_eq!(
        leaf.source.as_deref(),
        Some("orders"),
        "没有目录就不知道该在哪个 schema，不能编：{:?}",
        lineage.nodes
    );
}

/// CTE 穿透：链要接回 CTE 体那一层，不能停在「来自 cs」
#[test]
fn a_cte_chain_reaches_the_real_table() {
    let sql = "WITH cs AS (SELECT c.id, s.amount FROM customers c JOIN sales s ON c.id = s.customer_id) \
               SELECT amount FROM cs";
    let lineage = column_lineage(sql, SqlDialect::Duckdb, "amount", &[]).expect("应可解析");

    assert!(
        lineage
            .nodes
            .iter()
            .any(|node| node.source.as_deref() == Some("sales")),
        "穿到真实表 sales 才算接上：{:?}",
        lineage
            .nodes
            .iter()
            .map(|node| (&node.name, &node.source, node.derived))
            .collect::<Vec<_>>()
    );
    assert!(
        !lineage
            .nodes
            .iter()
            .any(|node| node.source.as_deref() == Some("s")),
        "别名 s 要归一成 sales，不能留裸别名"
    );
}

/// 窗口表达式：CTE 体里那一步要留在链上（界面靠它说明「这个字段怎么算出来的」）
#[test]
fn a_window_expression_in_the_cte_body_stays_on_the_chain() {
    let sql = "WITH customer_sales AS ( \
                   SELECT c.customer_id, s.amount, \
                          SUM(s.amount) OVER (PARTITION BY c.customer_id ORDER BY s.order_date) AS month_accum \
                   FROM customers c JOIN sales s ON c.customer_id = s.customer_id) \
               SELECT CASE WHEN cs.month_accum > 10000 THEN 'high' ELSE 'low' END AS sales_level \
               FROM customer_sales cs";
    let lineage = column_lineage(sql, SqlDialect::Duckdb, "sales_level", &[]).expect("应可解析");

    assert!(
        lineage.nodes.iter().any(|node| node
            .expression
            .as_deref()
            .map(|expression| expression.contains("SUM(s.amount) OVER"))
            .unwrap_or(false)),
        "CTE 体里的窗口表达式要出现在链上：{:?}",
        lineage
            .nodes
            .iter()
            .map(|node| (&node.name, &node.expression))
            .collect::<Vec<_>>()
    );
    assert!(
        lineage
            .nodes
            .iter()
            .any(|node| node.source.as_deref() == Some("sales")),
        "最终要落到 sales.amount"
    );
}

/// 两层 CTE：中间那层要作为「CTE 列」留在链上，别名要换成 CTE 名
#[test]
fn two_cte_chain_keeps_the_cte_column_and_renames_the_source() {
    let sql = "WITH customer_sales AS ( \
                   SELECT c.customer_id, c.region, s.amount, \
                          SUM(s.amount) OVER (PARTITION BY c.customer_id) AS month_accum \
                   FROM customers c JOIN sales s ON c.customer_id = s.customer_id), \
               region_rank AS (SELECT region, SUM(amount) AS total_sales, \
                                      RANK() OVER (ORDER BY SUM(amount) DESC) AS region_rank \
                               FROM customer_sales GROUP BY region) \
               SELECT rr.region_rank FROM customer_sales cs \
               LEFT JOIN region_rank rr ON cs.region = rr.region";
    let lineage = column_lineage(sql, SqlDialect::Duckdb, "region_rank", &[]).expect("应可解析");

    assert!(
        lineage
            .nodes
            .iter()
            .any(|node| node.source.as_deref() == Some("region_rank") && node.derived),
        "region_rank 这一跳要以 CTE 列的身份留着：{:?}",
        lineage
            .nodes
            .iter()
            .map(|node| (&node.name, &node.source, node.derived))
            .collect::<Vec<_>>()
    );
    assert!(
        lineage.nodes.iter().any(|node| node
            .expression
            .as_deref()
            .map(|expression| expression.contains("RANK() OVER"))
            .unwrap_or(false)),
        "RANK() 那一步不能被吞掉"
    );
}

/// 递归 CTE 引用自己：不能无限展开
#[test]
fn a_recursive_cte_does_not_expand_forever() {
    let sql = "WITH RECURSIVE t(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM t WHERE n < 5) \
               SELECT n FROM t";
    let lineage = column_lineage(sql, SqlDialect::Duckdb, "n", &[]).expect("应可解析");
    assert!(
        lineage.nodes.len() < 8,
        "递归 CTE 要停住，实际 {} 个节点：{:?}",
        lineage.nodes.len(),
        lineage.nodes
    );
}

/// 投影表达式与别名：上游 `LineageNode::expression` 一直有，之前在这一层被丢掉
///
/// 界面靠它显示「这个字段是怎么算出来的」（原型里的字段行第二列）。
#[test]
fn the_output_node_keeps_its_projection_expression() {
    let lineage = column_lineage(
        "SELECT CASE WHEN a > 1 THEN 'hi' ELSE 'lo' END AS band FROM t",
        SqlDialect::Duckdb,
        "band",
        &[],
    )
    .expect("应可解析");

    let root = &lineage.nodes[0];
    assert_eq!(root.kind, ColumnNodeKind::Output);
    assert_eq!(root.alias.as_deref(), Some("band"), "别名要留下");
    let expression = root.expression.as_deref().expect("输出列应带表达式文本");
    assert!(expression.starts_with("CASE WHEN"), "实际: {expression}");
    assert!(expression.ends_with("END"), "实际: {expression}");
}

/// 没有 `AS` 的投影不带别名，别把列名当别名复制一份
#[test]
fn a_plain_column_projection_has_no_alias() {
    let lineage =
        column_lineage("SELECT t.a FROM t", SqlDialect::Duckdb, "a", &[]).expect("应可解析");
    let root = &lineage.nodes[0];
    assert_eq!(root.name, "a");
    assert!(root.alias.is_none(), "没有 AS 就没有别名");
    assert_eq!(
        root.expression.as_deref(),
        Some("t.a"),
        "裸列也要留表达式文本"
    );
}

/// CTE / 子查询来源只打 `derived` 标记，绝不冒充基表名
#[test]
fn a_derived_source_is_marked_instead_of_renamed() {
    let mut lineage = ColumnLineage {
        column: "x".to_string(),
        nodes: vec![
            ColumnNode {
                name: "x".to_string(),
                source: None,
                derived: false,
                depth: 0,
                kind: ColumnNodeKind::Output,
                expression: None,
                alias: None,
            },
            ColumnNode {
                name: "v".to_string(),
                source: Some("t".to_string()),
                derived: false,
                depth: 1,
                kind: ColumnNodeKind::Source,
                expression: None,
                alias: None,
            },
        ],
        edges: vec![ColumnEdge { from: 0, to: 1 }],
    };
    let scope = ScopeReport {
        sources: vec![ScopeSource {
            alias: "t".to_string(),
            table: String::new(),
            derived: true,
        }],
        ..ScopeReport::default()
    };

    normalize_sources(&mut lineage, &scope, &SliceCatalog(&[]));

    assert_eq!(
        lineage.nodes[1].source.as_deref(),
        Some("t"),
        "名字保持 CTE 名"
    );
    assert!(lineage.nodes[1].derived, "必须标成派生来源");
    let mermaid = lineage.to_mermaid();
    assert!(
        mermaid.contains("t · v"),
        "派生来源的标签要说明是 CTE 而不是表：{mermaid}"
    );
}

/// 会话目录（`TableCatalog`）能给出限定名，血缘就该按限定名标来源
struct QualifiedCatalog;

impl TableCatalog for QualifiedCatalog {
    fn columns_of(&self, table: &str) -> Option<Vec<(String, String)>> {
        (table == "orders").then(users)
    }

    fn qualified_name_of(&self, table: &str) -> Option<String> {
        (table == "orders").then(|| "shop.orders".to_string())
    }
}

#[test]
fn lineage_with_catalog_penetrates_to_the_base_column() {
    let steps = lineage_of_column_with(
        "SELECT SUM(o.amount) AS total FROM orders o",
        SqlDialect::Ansi,
        "total",
        &QualifiedCatalog,
    )
    .expect("有目录时应该能穿透到基表列");

    assert_eq!(steps[0].depth, 0, "第一跳是输出列本身");
    assert_eq!(steps[0].name, "total", "根节点是输出列：{steps:?}");
    let base = steps
        .iter()
        .find(|step| step.name == "amount")
        .unwrap_or_else(|| panic!("要追到基表列 amount：{steps:?}"));
    assert_eq!(
        base.source, "shop.orders",
        "来源要用目录给的限定名，而不是 SQL 里写的裸名：{steps:?}"
    );
}
