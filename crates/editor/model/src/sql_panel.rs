// 责任: SQL 分析面板的数据契约——「资源清单」「列血缘」「解释计划」的纯读快照。
//
// 边界：
//   - 只有形状（类别 / 摘要 / 两列行 / 附加文本 / 血缘图 / 计划树 / 降级说明），没有解析、没有渲染、没有 I/O。
//   - 解析在 `editor-services`（`sql/resources.rs` / `sql/lineage.rs` / `sql/plan.rs`），渲染在 `editor-ui`
//     （`chrome/sql_panel.rs`），装配与对话框由 `app` 完成——四方共用这一份类型，避免各抄一份。
//   - `problem` 是**给用户看的成品句子**（"为什么这份清单是空的"），不是错误码：静态分析的
//     降级（无连接目录、光标不在列上、DDL 没有算子图）都属于正常结果，不该当异常吞掉。

/// 三个面板（各一颗工具栏按钮 / 一条命令）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SqlPanelKind {
    /// 语句引用的表 / CTE / 列（静态，不需要连接）
    Resources,
    /// 光标所在列的来源链（静态，穿透基表需要目录）
    Lineage,
    /// 本地逻辑计划（sqlglot 自建算子图，**不是**源库 EXPLAIN）
    Explain,
}

impl SqlPanelKind {
    /// 面板标题（对话框标题与测试断言共用）
    pub fn title(self) -> &'static str {
        match self {
            Self::Resources => "SQL 资源",
            Self::Lineage => "列血缘",
            Self::Explain => "解释计划",
        }
    }

    /// 稳定 id（ElementId / 调试选择器用；不用下标）
    pub fn id(self) -> &'static str {
        match self {
            Self::Resources => "sql-resources",
            Self::Lineage => "sql-lineage",
            Self::Explain => "sql-explain",
        }
    }
}

/// 面板里的一行（两列：标签 + 值）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PanelRow {
    pub label: String,
    pub value: String,
}

impl PanelRow {
    pub fn new(label: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            value: value.into(),
        }
    }
}

/// 血缘节点的语义类别（对应 `rds-sql` 的 `ColumnNodeKind`；模型层不依赖 sql crate）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineageKind {
    /// 输出列（图的根）
    Output,
    /// 中间表达式 / 聚合
    Expression,
    /// 基表列（叶子）
    Source,
}

/// 血缘图节点：名字 + 一句说明 + 类别。**不含坐标**，布局是渲染层的职责
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineageNodeView {
    pub label: String,
    pub note: String,
    pub kind: LineageKind,
}

/// 一条有向边，`from` / `to` 是 [`LineageGraphView::nodes`] 的下标
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineageEdgeView {
    pub from: usize,
    pub to: usize,
}

/// 一张可画的血缘图（节点 + 边）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineageGraphView {
    pub nodes: Vec<LineageNodeView>,
    pub edges: Vec<LineageEdgeView>,
}

impl LineageGraphView {
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }
}

/// 计划树的一行（缩进由 `depth` 表达，坐标是渲染层的职责）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanStepView {
    /// 一行标签（`Scan(t + filter)` / `Aggregate(1 组 / 2 聚合)` …）
    pub label: String,
    /// 算子类型（`Scan` / `Filter` / …；与 `rds-sql` 的 `PlanStep::kind` 同值，不翻译）
    pub kind: String,
    /// 距根算子的层数（根 = 0）
    pub depth: usize,
}

/// 一份计划树：已是**展示顺序**（根在前、父在子前），不含任何图论
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanView {
    pub steps: Vec<PlanStepView>,
}

impl PlanView {
    pub fn is_empty(&self) -> bool {
        self.steps.is_empty()
    }
}

/// 一份面板快照
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SqlPanelState {
    pub kind: SqlPanelKind,
    /// 一句话概览（"3 张表 · 1 个 CTE · 5 个列引用" / "amount ← SUM(...)" / "6 个算子 · 本地逻辑计划"）
    pub summary: String,
    pub rows: Vec<PanelRow>,
    /// 追加的只读文本（血缘 / 计划的 mermaid 源码；资源清单不用）
    pub detail: Option<String>,
    /// 可选的图（血缘有结构时给；资源清单与计划不给）
    pub graph: Option<LineageGraphView>,
    /// 可选的计划树（解释计划给；其余不给）
    pub plan: Option<PlanView>,
    /// 空清单的原因（解析失败 / 需要目录 / 光标不在列上 / DDL 没有算子图）
    pub problem: Option<String>,
}

impl SqlPanelState {
    pub fn new(kind: SqlPanelKind, summary: impl Into<String>) -> Self {
        Self {
            kind,
            summary: summary.into(),
            rows: Vec::new(),
            detail: None,
            graph: None,
            plan: None,
            problem: None,
        }
    }

    pub fn row(mut self, label: impl Into<String>, value: impl Into<String>) -> Self {
        self.rows.push(PanelRow::new(label, value));
        self
    }

    pub fn with_detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    pub fn with_graph(mut self, graph: LineageGraphView) -> Self {
        self.graph = Some(graph);
        self
    }

    pub fn with_plan(mut self, plan: PlanView) -> Self {
        self.plan = Some(plan);
        self
    }

    pub fn with_problem(mut self, problem: impl Into<String>) -> Self {
        self.problem = Some(problem.into());
        self
    }

    /// 没有可摆的东西（此时看 `problem` 说明原因）
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
            && self.graph.is_none()
            && self.plan.as_ref().is_none_or(PlanView::is_empty)
    }
}

#[cfg(test)]
mod tests {
    use super::{SqlPanelKind, SqlPanelState};

    #[test]
    fn a_panel_carries_kind_summary_and_rows() {
        let state = SqlPanelState::new(SqlPanelKind::Resources, "2 张表 · 0 个 CTE")
            .row("表", "shop.orders")
            .row("列", "o.amount");
        assert_eq!(state.kind.title(), "SQL 资源");
        assert_eq!(state.summary, "2 张表 · 0 个 CTE");
        assert_eq!(state.rows.len(), 2);
        assert_eq!(state.rows[1].label, "列");
        assert!(!state.is_empty());
    }

    #[test]
    fn an_empty_panel_explains_itself() {
        let state =
            SqlPanelState::new(SqlPanelKind::Lineage, "无法追源").with_problem("该列来自基表，需要连接的表目录");
        assert!(state.is_empty(), "没有行时 is_empty 为真");
        assert!(state.problem.is_some(), "空态必须给原因");
        assert_eq!(state.detail, None);
    }

    #[test]
    fn a_graph_makes_the_panel_non_empty_without_rows() {
        let state = SqlPanelState::new(SqlPanelKind::Lineage, "amount ← SUM(amount)").with_graph(
            super::LineageGraphView {
                nodes: vec![
                    super::LineageNodeView {
                        label: "amount".into(),
                        note: "输出列".into(),
                        kind: super::LineageKind::Output,
                    },
                    super::LineageNodeView {
                        label: "amount".into(),
                        note: "基表 · orders".into(),
                        kind: super::LineageKind::Source,
                    },
                ],
                edges: vec![super::LineageEdgeView { from: 0, to: 1 }],
            },
        );
        assert!(state.rows.is_empty());
        assert!(!state.is_empty(), "有图就不算空");
        assert_eq!(state.graph.as_ref().map(|g| g.edges.len()), Some(1));
    }

    #[test]
    fn kind_ids_are_stable_business_keys() {
        assert_eq!(SqlPanelKind::Resources.id(), "sql-resources");
        assert_eq!(SqlPanelKind::Lineage.id(), "sql-lineage");
        assert_eq!(SqlPanelKind::Explain.id(), "sql-explain");
        assert_eq!(SqlPanelKind::Explain.title(), "解释计划");
    }

    /// 计划树进了快照就算"有东西可摆"——哪怕一行 rows 都没有
    #[test]
    fn a_plan_makes_the_panel_non_empty_without_rows() {
        let state = SqlPanelState::new(SqlPanelKind::Explain, "3 个算子 · 本地逻辑计划").with_plan(
            super::PlanView {
                steps: vec![
                    super::PlanStepView {
                        label: "Project(2 列)".into(),
                        kind: "Project".into(),
                        depth: 0,
                    },
                    super::PlanStepView {
                        label: "Scan(t)".into(),
                        kind: "Scan".into(),
                        depth: 1,
                    },
                ],
            },
        );
        assert!(state.rows.is_empty());
        assert!(!state.is_empty(), "有树就不算空");
        assert_eq!(state.plan.as_ref().map(|p| p.steps.len()), Some(2));
    }

    /// 空计划（`Some` 但零行）仍算空态，不能让界面摆一张空框
    #[test]
    fn an_empty_plan_still_counts_as_empty() {
        let state = SqlPanelState::new(SqlPanelKind::Explain, "0 个算子")
            .with_plan(super::PlanView { steps: Vec::new() })
            .with_problem("这句算不出本地计划");
        assert!(state.is_empty());
        assert!(state.problem.is_some());
    }
}
