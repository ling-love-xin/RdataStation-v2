// 责任: 解释计划面板——把本地逻辑计划（sqlglot 自建算子图）压成一棵可读的树，并附 mermaid 源码。
//
// 边界：
//   - **静态分析**：不执行 SQL、不发 EXPLAIN、不连库。源库自己的计划走执行通道
//     （`editor.explain` → 结果集里那份），两者互不替代：这份回答「这句会被拆成哪些算子」，
//     那份回答「数据库打算怎么跑」。
//   - 只算**光标所在那一条语句**（与血缘同口径）：整篇脚本塞给 planner 只会得到语法错。
//   - 深度 = 距根算子的最长路径（上游 `dependencies` 恒指向更早的算子，一次逆序扫描即可）。
//   - 只产出 `SqlPanelState`：渲染在 ui、对话框在 app。

use editor_model::sql_panel::{PlanStepView, PlanView, SqlPanelKind, SqlPanelState};
use rds_sql::{SqlDialect, plan_graph};

use super::scope;

/// 光标处语句 → 解释计划面板（`offset` 是**整篇**字符偏移）
pub fn plan_panel(sql: &str, offset: usize, dialect: SqlDialect) -> SqlPanelState {
    let byte = byte_of_char(sql, offset);
    let Some((statement, _cursor)) = scope::statement_and_cursor(sql, byte) else {
        return SqlPanelState::new(SqlPanelKind::Explain, "光标不在语句内").with_problem(
            "把光标放到一条查询语句里——空文档、只有注释、或光标不在任何语句范围内时没有算子图",
        );
    };

    match plan_graph(&statement, dialect) {
        Ok(graph) => {
            let steps = tree_view(&graph);
            let summary = format!(
                "{} 个算子 · 本地逻辑计划（未下发源库）",
                graph.steps.len()
            );
            SqlPanelState::new(SqlPanelKind::Explain, summary)
                .with_plan(PlanView { steps })
                .with_detail(graph.mermaid)
        }
        Err(error) => SqlPanelState::new(SqlPanelKind::Explain, "这句算不出本地计划").with_problem(
            format!(
                "sqlglot 只为查询语句建算子图（DDL / 事务语句没有）：{error}。要看数据库自己的计划，用工具栏的「执行计划」"
            ),
        ),
    }
}

/// 计划 → 展示顺序的行（根在前、父在子前）
///
/// 稳定序：先按深度升序，同深度按算子下标**降序**——上游是拓扑序，根恒在最后，
/// 所以这样排出来的第一行一定是根，同层里也保持「后生成的在上面」的读法。
fn tree_view(graph: &rds_sql::PlanGraph) -> Vec<PlanStepView> {
    let depths = depths_from_root(graph);
    let mut order: Vec<usize> = (0..graph.steps.len()).collect();
    order.sort_by_key(|index| (depths[*index], std::cmp::Reverse(*index)));
    order
        .into_iter()
        .map(|index| {
            let step = &graph.steps[index];
            PlanStepView {
                label: step.label.clone(),
                kind: step.kind.clone(),
                depth: depths[index],
            }
        })
        .collect()
}

/// 每个算子距根的层数（根 = 0）
///
/// 上游保证依赖下标恒小于自身，所以从最后一个算子往前扫一遍就能定完：
/// `depth[dep] = max(depth[dep], depth[step] + 1)`。汇合点取最长路径——那是它真正被读到的时机。
fn depths_from_root(graph: &rds_sql::PlanGraph) -> Vec<usize> {
    let mut depths = vec![0usize; graph.steps.len()];
    for index in (0..graph.steps.len()).rev() {
        let here = depths[index];
        for dep in &graph.steps[index].dependencies {
            if let Some(slot) = depths.get_mut(*dep) {
                *slot = (*slot).max(here + 1);
            }
        }
    }
    depths
}

/// 整篇字符偏移 → 字节偏移（与 `lineage.rs` 同一换算口径；超界收敛到文末）
fn byte_of_char(text: &str, offset: usize) -> usize {
    text.char_indices()
        .nth(offset)
        .map(|(byte, _)| byte)
        .unwrap_or(text.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn analyze(sql: &str) -> SqlPanelState {
        plan_panel(sql, 0, SqlDialect::Ansi)
    }

    #[test]
    fn a_query_becomes_a_tree_rooted_at_the_last_operator() {
        let state = analyze("SELECT a, SUM(b) AS s FROM t WHERE a > 1 GROUP BY a ORDER BY s DESC");
        assert_eq!(state.kind, SqlPanelKind::Explain);
        assert!(
            state.problem.is_none(),
            "简单查询不该降级：{:?}",
            state.problem
        );
        let plan = state.plan.expect("应有计划树");
        assert!(plan.steps.len() >= 3, "至少 Scan / Aggregate / Sort");
        assert_eq!(plan.steps[0].depth, 0, "根算子排第一行");
        assert!(
            state
                .detail
                .as_deref()
                .is_some_and(|m| m.starts_with("graph TD")),
            "源码档与树同源，要能复制"
        );
        assert!(state.summary.contains("个算子"));
    }

    #[test]
    fn a_ddl_statement_explains_why_there_is_no_plan() {
        let state = analyze("CREATE TABLE t (id INT)");
        assert!(state.is_empty(), "没有算子就没有可摆的东西");
        let problem = state.problem.expect("空态必须给原因");
        assert!(
            problem.contains("查询语句"),
            "要说清为什么不支持：{problem}"
        );
        assert!(
            problem.contains("执行计划"),
            "要指向真实计划的那条路：{problem}"
        );
    }

    #[test]
    fn only_the_statement_under_the_cursor_is_planned() {
        let sql = "SELECT 1;\nSELECT a FROM t WHERE b = 1;";
        let offset = sql.find("SELECT a").expect("第二句在文末");
        let state = plan_panel(sql, offset, SqlDialect::Ansi);
        let plan = state.plan.expect("第二句应能建计划");
        assert!(
            plan.steps.iter().any(|step| step.label.contains('t')),
            "计划要来自第二句：{plan:?}"
        );
    }

    #[test]
    fn depths_follow_the_longest_path_into_a_merge() {
        let graph = plan_graph(
            "SELECT a FROM x JOIN y ON x.id = y.id WHERE a > 1",
            SqlDialect::Ansi,
        )
        .expect("计划应可算");
        let depths = depths_from_root(&graph);
        assert_eq!(depths[graph.root], 0);
        assert!(
            depths.iter().all(|depth| *depth <= graph.steps.len()),
            "深度不可能超过算子数：{depths:?}"
        );
        // 两个 Scan 一定比根的层数深
        let scans: Vec<usize> = graph
            .steps
            .iter()
            .filter(|step| step.kind == "Scan")
            .map(|step| depths[step.id])
            .collect();
        assert_eq!(scans.len(), 2, "JOIN 两侧各一个 Scan");
        assert!(
            scans.iter().all(|depth| *depth >= 1),
            "Scan 是叶子：{scans:?}"
        );
    }
}
