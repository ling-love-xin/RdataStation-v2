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
            Self::Lineage => "血缘",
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
    /// CTE 中间集合（表级图专用：`WITH` 声明的那一层，不落库）
    Cte,
    /// 虚拟结果集（表级图专用：纯查询的落点，不是库里的表 → 渲染成虚线框）
    ResultSet,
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

/// 表级血缘的节点：真实表，或纯查询时的虚拟「结果集」
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableNodeView {
    /// 限定名；结果集节点用「结果集」
    pub name: String,
    /// 虚拟节点（不落库），渲染层用虚线框 / 异色区分
    pub result_set: bool,
    /// `WITH` 声明的中间集合：既不是真实表，也不是落点
    pub cte: bool,
}

/// 表级血缘的一条边
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TableEdgeView {
    pub from: usize,
    pub to: usize,
    /// 真实写入（实线）；`false` 只进结果集（虚线）
    pub written: bool,
}

/// 表级血缘图（节点顺序即来源在前、目标在末尾）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableGraphView {
    pub nodes: Vec<TableNodeView>,
    pub edges: Vec<TableEdgeView>,
    /// 目标在下标里的位置（画布把它摆在顶层）
    pub target: usize,
}

impl TableGraphView {
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }
}

/// 多语句文档的选择器一行（点一条再看它的血缘）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatementChoiceView {
    /// 0-based；显示时 +1
    pub index: usize,
    /// 起始行（1-based）
    pub line: usize,
    /// `SELECT` / `INSERT` / `CTAS` …
    pub kind: String,
    /// 首行预览
    pub preview: String,
    /// 写入目标；纯查询为 `None`（面板显示「→ 结果集」）
    pub target: Option<String>,
}

/// 血缘面板的作用域与内容
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineageView {
    /// 「选区」/「文档」——作用域永远写在面板上，不让用户猜
    pub scope: String,
    /// 表级骨架（来源 → 目标；画布按它分列）
    pub table: Option<TableGraphView>,
    /// 画板：每张表 / CTE / 结果集是一张可展开的卡片
    pub canvas: Option<LineageCanvasView>,
    /// 可选的输出列（来自 `rds-sql::output_columns`；星号不在里面）
    pub columns: Vec<String>,
    /// 当前选中的列（`None` = 还没选）
    pub active_column: Option<String>,
    /// 口径说明（上游 CTE 丢失、`SELECT *` 不展开等）
    pub notes: Vec<String>,
}

/// 画板卡片里的一个字段行（最多两行：字段名 + 表达式）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineageFieldView {
    /// 字段名（行内不再写它属于哪张卡片——卡片头已经写了）
    pub name: String,
    /// 第二行小字：表达式 / 列类型；**空串 = 只有一行**
    pub expression: String,
    /// 这一跳停在中途（CTE 没投影这列、窗口套聚合上游给不出…）：行尾一个小标记
    pub stop: bool,
}

/// 画板里的一张卡片：真实表 / CTE / 虚拟结果集
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineageCardView {
    /// 限定名；结果集卡片用「结果集」
    pub name: String,
    pub cte: bool,
    pub result_set: bool,
    /// 收起时完全不画；展开时按顺序排
    pub fields: Vec<LineageFieldView>,
    /// 字段清单之外的说明（`SELECT *` 不展开 / 目录里没有这张表的列）
    pub note: Option<String>,
}

/// 画板：卡片 + 卡片之间的表级边（单画布，靠展开/收起切换粒度）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineageCanvasView {
    pub cards: Vec<LineageCardView>,
    pub edges: Vec<TableEdgeView>,
    /// 目标卡片下标（结果集 / 写入表）；画布把它摆在最右
    pub target: usize,
}

/// 链条树上的一节（根 = 结果列；子节点 = 上游）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChainStepView {
    /// 节点名（列名 / 表达式 / 结果集列）
    pub label: String,
    /// 这一步落在哪张卡片上（表 / CTE / 结果集）；点它能回画板高亮
    pub card: Option<String>,
    /// 类别说明（输出列 / 表达式 / 基表列 / CTE 列）
    pub note: Option<String>,
    /// 这一步的表达式（sqlglot 给出的原文，按行折开太长的交给 UI）
    pub expression: Option<String>,
    /// 断在这里的原因（链到此为止时才有）
    pub stop: Option<String>,
    pub children: Vec<ChainStepView>,
}

impl ChainStepView {
    /// 这一棵树有多少节（含根）
    pub fn steps(&self) -> usize {
        1 + self
            .children
            .iter()
            .map(ChainStepView::steps)
            .sum::<usize>()
    }
}

/// 一列的完整上游链条（点某个字段之后右侧面板的内容）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColumnChainView {
    /// 起点字段名
    pub column: String,
    pub root: ChainStepView,
    /// 跳数（根到最远的叶子）
    pub hops: usize,
    /// 口径说明（穿透了几层 CTE、断在哪一类节点）
    pub notes: Vec<String>,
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
    /// 血缘的作用域 / tab 内容（只有血缘面板给）
    pub lineage: Option<LineageView>,
    /// 多语句文档的语句选择器（非空时面板先让用户挑一条）
    pub picker: Vec<StatementChoiceView>,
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
            lineage: None,
            picker: Vec::new(),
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

    pub fn with_lineage(mut self, lineage: LineageView) -> Self {
        self.lineage = Some(lineage);
        self
    }

    pub fn with_picker(mut self, picker: Vec<StatementChoiceView>) -> Self {
        self.picker = picker;
        self
    }

    /// 没有可摆的东西（此时看 `problem` 说明原因）
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
            && self.graph.is_none()
            && self.plan.as_ref().is_none_or(PlanView::is_empty)
            && self.picker.is_empty()
            && self
                .lineage
                .as_ref()
                .is_none_or(|lineage| lineage.table.is_none() && lineage.columns.is_empty())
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
        let state = SqlPanelState::new(SqlPanelKind::Lineage, "无法追源")
            .with_problem("该列来自基表，需要连接的表目录");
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
