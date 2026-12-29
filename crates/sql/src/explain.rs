//! 执行计划（EXPLAIN）：方言前缀 + **计划的中性模型**。
//!
//! ## 为什么是“按方言生成”而不是一律加 `EXPLAIN`
//!
//! 各家语法不同：SQLite 要 `EXPLAIN QUERY PLAN`（裸 `EXPLAIN` 给的是**虚拟机指令流**，
//! 不是计划树）；SQL Server 要先 `SET SHOWPLAN_ALL ON` 之类的**会话开关**；Oracle 是
//! `EXPLAIN PLAN FOR …` 之后再查 `DBMS_XPLAN` 视图的**两步**动作。后两者都不是“加个前缀”
//! 能表达的，所以这里**如实返回 `None`**（调用方给一句“暂不支持”），而不是硬拼一条跑不通的语句。
//!
//! ## 中性模型为什么在这里
//!
//! 生产者是 `rds-engine`（跑 EXPLAIN 并解析），消费者是 UI（`rds-app` / `rds-editor-ui`）。
//! 依赖方向是 `engine → rds-sql`，所以模型放这里，UI 不必为了一个纯数据类型去依赖 engine。
//! 字段沿用既有语义（`operator` / `description` / `estimated_rows` / `extra_info` / `children`），
//! 运行期事实另挂 `Option<ActualFacts>`，**不**为剖析另起一套节点类型。
//!
//! ## 权威来源
//!
//! 计划一律来自**源库自己的 EXPLAIN**（或加速 / 联邦档下 **DuckDB 的 EXPLAIN**）——
//! 本地 sqlglot 的 `plan`（`planner` 模块）只是它自建的离线计划，**不等于**数据库真实计划，
//! 只在没有连接时作为降级展示（见架构 §12 #20，档位统一叫「静态计划（本地推导）」）。

use std::collections::BTreeMap;

use super::engine::SqlDialect;

/// 把一条语句包成“取执行计划”的语句；该方言不支持时返回 `None`
///
/// 输入里的首尾空白与**尾分号**会被裁掉（`EXPLAIN SELECT 1;;` 是语法错误）。
pub fn explain_sql(dialect: SqlDialect, sql: &str) -> Option<String> {
    let body = sql.trim().trim_end_matches(';').trim();
    if body.is_empty() {
        return None;
    }
    match dialect {
        SqlDialect::Mysql | SqlDialect::Postgres | SqlDialect::Duckdb => {
            Some(format!("EXPLAIN {body}"))
        }
        // SQLite 的计划树要 QUERY PLAN；裸 EXPLAIN 是 VM 指令（对用户没有意义）
        SqlDialect::Sqlite => Some(format!("EXPLAIN QUERY PLAN {body}")),
        // SQL Server（SHOWPLAN 会话开关）与 Oracle（EXPLAIN PLAN FOR + 查视图）都是多步动作，
        // 先不假装能做
        _ => None,
    }
}

// ---------------------------------------------------------------- 计划模型

/// 一次取三层计划前把 `explain_output` 打开（DuckDB 2.0.1 实测：一次 EXPLAIN 回三行）
pub const SET_EXPLAIN_ALL: &str = "SET explain_output='all'";
/// 用完复位（不 RESET 会让同一连接上后续的 EXPLAIN 一直多回两行）
pub const RESET_EXPLAIN_OUTPUT: &str = "RESET explain_output";

/// 计划来自哪一侧：只有两枚徽标，没有第三档
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlanOrigin {
    /// 引擎自己的 EXPLAIN
    Real,
    /// sqlglot 按 AST 推的（本地推导）
    Static,
}

impl PlanOrigin {
    pub fn label(self) -> &'static str {
        match self {
            PlanOrigin::Real => "真实计划",
            PlanOrigin::Static => "静态计划",
        }
    }

    /// 档位副标（真实 = T1 结构化；静态 = 本地推导，不叫 T2/T3）
    pub fn tier(self) -> &'static str {
        match self {
            PlanOrigin::Real => "T1 结构化",
            PlanOrigin::Static => "本地推导",
        }
    }
}

/// 三层计划里的一层（`explain_key` 就是它的身份，不另造 ID）
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum PlanLayer {
    /// `physical_plan`：物理计划（带估算行数）
    Physical,
    /// `logical_opt`：优化**后**的逻辑计划
    Optimized,
    /// `logical_plan`：优化**前**的逻辑计划
    PreOptimized,
}

impl PlanLayer {
    /// DuckDB `EXPLAIN` 回执里的 key
    pub fn key(self) -> &'static str {
        match self {
            PlanLayer::Physical => "physical_plan",
            PlanLayer::Optimized => "logical_opt",
            PlanLayer::PreOptimized => "logical_plan",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        match key {
            "physical_plan" => Some(PlanLayer::Physical),
            "logical_opt" => Some(PlanLayer::Optimized),
            "logical_plan" => Some(PlanLayer::PreOptimized),
            _ => None,
        }
    }

    /// 界面上叫什么（三段分片标题）
    pub fn label(self) -> &'static str {
        match self {
            PlanLayer::Physical => "计划",
            PlanLayer::Optimized => "优化后",
            PlanLayer::PreOptimized => "优化前",
        }
    }

    /// 逻辑层用 `Expressions`，物理层用 `Projections`（同一语义两个键，实测 §5.5 第 3 条）
    pub fn is_logical(self) -> bool {
        matches!(self, PlanLayer::Optimized | PlanLayer::PreOptimized)
    }
}

/// 运行期事实（只有剖析文件 / `EXPLAIN ANALYZE` 才有）
///
/// `timing` 是**累计挂钟时间**（秒），不是本算子独占：并行下各算子相加可以大于总耗时，
/// 所以上层**不求和、不算占比**，总耗时只认剖析文件的 `query.total_time`。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ActualFacts {
    /// 引擎的 `type`（`TABLE_SCAN` 这类）：与 `name` 不是一回事，扫描节点两者都有
    pub type_name: Option<String>,
    /// 累计挂钟秒数
    pub timing: Option<f64>,
    pub intermediate_rows: Option<u64>,
    pub intermediate_bytes: Option<u64>,
    pub rows_scanned: Option<u64>,
    pub row_groups_scanned: Option<u64>,
    pub row_groups_total: Option<u64>,
}

impl ActualFacts {
    pub fn is_empty(&self) -> bool {
        self.type_name.is_none()
            && self.timing.is_none()
            && self.intermediate_rows.is_none()
            && self.intermediate_bytes.is_none()
            && self.rows_scanned.is_none()
            && self.row_groups_scanned.is_none()
            && self.row_groups_total.is_none()
    }
}

/// 查询计划节点
#[derive(Debug, Clone, Default)]
pub struct PlanNode {
    /// 引擎原始 operator 名（`SEQ_SCAN` / `MYSQL_QUERY` / `PROJECTION` …）
    pub operator: String,
    /// 可读描述（operator + 关键 `extra_info`），给日志与纯文本输出用
    pub description: String,
    /// 预估成本（DuckDB 的 JSON 计划不提供成本，恒 `None`）
    pub estimated_cost: Option<f64>,
    /// 预估行数（取自 `extra_info["Estimated Cardinality"]`）
    pub estimated_rows: Option<u64>,
    /// 原样保留的 `extra_info`（多值已拼成 `a, b`，值不截断）
    pub extra_info: BTreeMap<String, String>,
    /// 运行期事实（剖析 / ANALYZE 才有）
    pub actual: Option<ActualFacts>,
    pub children: Vec<PlanNode>,
}

impl PlanNode {
    pub fn new(operator: impl Into<String>) -> Self {
        let operator = operator.into();
        PlanNode {
            description: operator.clone(),
            operator,
            ..Default::default()
        }
    }

    /// 递归节点数（含自身）
    pub fn node_count(&self) -> usize {
        1 + self
            .children
            .iter()
            .map(PlanNode::node_count)
            .sum::<usize>()
    }

    /// 最大深度（根算 1 层）
    pub fn max_depth(&self) -> usize {
        1 + self
            .children
            .iter()
            .map(PlanNode::max_depth)
            .max()
            .unwrap_or(0)
    }

    /// 自顶向下遍历（路径是**子节点下标**序列，选中/折叠态以它为键）
    pub fn walk(&self, f: &mut impl FnMut(&[u32], &PlanNode)) {
        fn go(node: &PlanNode, path: &mut Vec<u32>, f: &mut impl FnMut(&[u32], &PlanNode)) {
            f(path, node);
            for (index, child) in node.children.iter().enumerate() {
                path.push(index as u32);
                go(child, path, f);
                path.pop();
            }
        }
        go(self, &mut Vec::new(), f);
    }

    /// 取一个 `extra_info` 键；**空串按没有处理**（`Filters: ""` 在优化前的扫描节点上很常见）
    pub fn extra(&self, key: &str) -> Option<&str> {
        self.extra_info
            .get(key)
            .map(String::as_str)
            .filter(|value| !value.trim().is_empty())
    }

    /// 是不是**纯 cast 投影**（只改类型不改数据）——这类节点压成一行「类型适配」，不隐藏
    ///
    /// 物理层键是 `Projections`，两个逻辑层是 `Expressions`，两个都认（§5.5 第 3 条）。
    /// `__internal_compress_string_uinteger(#1)` 不是纯 cast（真投影），不能折叠。
    pub fn is_type_adaptation(&self) -> bool {
        if self.operator != "PROJECTION" {
            return false;
        }
        let Some(list) = self
            .extra("Projections")
            .or_else(|| self.extra("Expressions"))
        else {
            return false;
        };
        let items: Vec<&str> = list.split(", ").collect();
        !items.is_empty() && items.iter().all(|item| is_passthrough_expr(item))
    }

    /// 树上显示的名字：纯 cast 投影写「类型适配」，其余照抄引擎算子名（不翻译）
    pub fn label(&self) -> &str {
        if self.is_type_adaptation() {
            "类型适配"
        } else {
            &self.operator
        }
    }

    /// 第二行摘要（没有就**不占行**）：`Table` 优先，其次 `Filters`，再次 `Order By`
    pub fn secondary(&self) -> Option<String> {
        self.extra("Table")
            .or_else(|| self.extra("Filters"))
            .or_else(|| self.extra("Order By"))
            .map(str::to_string)
    }

    /// 剖析行尾：`999 行 · 1.49 ms · ×5`（`×N` 是**估算 vs 实际行数**，与时间不同列）
    ///
    /// 只有拿到运行期事实时才给；时间是秒 → 毫秒显示，保留两位。
    pub fn actual_summary(&self) -> Option<String> {
        let actual = self.actual.as_ref()?;
        let mut parts = Vec::new();
        if let Some(rows) = actual.intermediate_rows {
            parts.push(format!("{} 行", rows));
        }
        if let Some(seconds) = actual.timing {
            parts.push(format!("{:.2} ms", seconds * 1000.0));
        }
        if let (Some(estimated), Some(real)) = (self.estimated_rows, actual.intermediate_rows)
            && estimated > 0
        {
            parts.push(format!("×{:.1}", real as f64 / estimated as f64));
        }
        if parts.is_empty() {
            None
        } else {
            Some(parts.join(" · "))
        }
    }
}

/// `CAST(#n AS T)` / `#n` / 裸列名 —— 只换类型或原样透传，不产新值
fn is_passthrough_expr(item: &str) -> bool {
    let item = item.trim();
    if item.is_empty() {
        return false;
    }
    if let Some(rest) = item.strip_prefix("CAST(") {
        let inner = rest.trim_end_matches(')').trim();
        let Some((value, ty)) = inner.split_once(" AS ") else {
            return false;
        };
        return value.trim().starts_with('#') && !ty.trim().is_empty();
    }
    // 裸列引用：`#0` / `a` / `t.a` / `"a"`（出现括号、运算符或函数就不是纯透传）
    !item.contains('(')
        && item
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '.' | '#' | '"'))
}

/// 一次外部源扫描在计划中的事实（联邦 / 加速档的下推标注）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceScanFacts {
    /// DuckDB operator 名（`MYSQL_QUERY` / `POSTGRES_SCAN` / `ORACLE_ATTACHED_SCAN` …）
    pub operator: String,
    /// `extra_info["Table"]`（`_SCAN` 形态通常带表名；`_QUERY` 形态没有）
    pub table: Option<String>,
    /// 列投影是否下推（扫描节点自身带非空 `Projections`）
    pub projections_pushed: bool,
    /// 谓词是否已下推进扫描（扫描节点自身带非空 `Filters`）
    pub filters_inside_scan: bool,
    /// 扫描节点之上有 `FILTER`（谓词停在扫描之上，未下推）
    pub filter_above_scan: bool,
    /// 整句下推（表函数形态 `*_QUERY`）：投影 / 过滤细节本地不可见
    pub whole_statement: bool,
}

impl SourceScanFacts {
    /// 一句话结论（树第二行 / 详情都用它，不另写文案）
    pub fn summary(&self) -> String {
        // 整句下推时再说「投影未推 / 无过滤」是编造：本地压根没拿到这两项事实
        if self.whole_statement {
            return "整句下推 · 源端执行".to_string();
        }
        let projection = if self.projections_pushed {
            "投影已推"
        } else {
            "投影未推"
        };
        let filter = if self.filters_inside_scan {
            "过滤已推"
        } else if self.filter_above_scan {
            "过滤未推"
        } else {
            "无过滤"
        };
        format!("{} · {}", projection, filter)
    }
}

/// 是否代表外部源（联邦 / 加速源）的读取
///
/// 本地算子（`SEQ_SCAN` / `INDEX_SCAN`）之外有两族：`*_SCAN`（带表/投影/过滤，可判下推）与
/// `*_QUERY`（整句下推，细节不可见；MySQL 的所有外部源查询都是这一族）。
pub fn is_federated_operator(operator: &str) -> bool {
    const LOCAL_OPERATORS: &[&str] = &["SEQ_SCAN", "INDEX_SCAN"];
    if LOCAL_OPERATORS.contains(&operator) {
        return false;
    }
    operator.ends_with("_SCAN") || operator.ends_with("_QUERY") || operator.starts_with("ORACLE_")
}

/// 一层计划：树 + 这一层的原文
///
/// `root == None` 且 `parse_error` 有值 = **拿到了计划但没解析**（仍是真实计划，绝不臆造树）。
#[derive(Debug, Clone)]
pub struct PlanTree {
    pub layer: PlanLayer,
    pub root: Option<PlanNode>,
    /// 引擎原样吐的文本（JSON 或框线图），给「原始输出」那一块用
    pub raw: String,
    pub parse_error: Option<String>,
}

impl PlanTree {
    /// 解析失败的一层（原文照留）
    pub fn unparsed(layer: PlanLayer, raw: impl Into<String>, error: impl Into<String>) -> Self {
        PlanTree {
            layer,
            root: None,
            raw: raw.into(),
            parse_error: Some(error.into()),
        }
    }

    pub fn ok(&self) -> bool {
        self.root.is_some()
    }

    pub fn node_count(&self) -> usize {
        self.root.as_ref().map(PlanNode::node_count).unwrap_or(0)
    }

    pub fn depth(&self) -> usize {
        self.root.as_ref().map(PlanNode::max_depth).unwrap_or(0)
    }

    /// 树里所有外部源扫描 + 它们的路径（联邦下推标注按路径挂回节点）
    ///
    /// 判据只看计划结构：投影 = 扫描节点带非空 `Projections`；过滤 = 扫描节点自己带
    /// 非空 `Filters`（已推）或路径上有 `FILTER`（未推）。
    pub fn source_scans(&self) -> Vec<(Vec<u32>, SourceScanFacts)> {
        let Some(root) = self.root.as_ref() else {
            return Vec::new();
        };
        let mut out = Vec::new();
        fn go(
            node: &PlanNode,
            path: &mut Vec<u32>,
            filter_on_path: bool,
            out: &mut Vec<(Vec<u32>, SourceScanFacts)>,
        ) {
            if is_federated_operator(&node.operator) {
                let whole_statement = node.operator.ends_with("_QUERY");
                out.push((
                    path.clone(),
                    SourceScanFacts {
                        operator: node.operator.clone(),
                        table: node.extra("Table").map(str::to_string),
                        projections_pushed: !whole_statement && node.extra("Projections").is_some(),
                        filters_inside_scan: !whole_statement && node.extra("Filters").is_some(),
                        filter_above_scan: filter_on_path,
                        whole_statement,
                    },
                ));
            }
            let filter_here = filter_on_path || node.operator == "FILTER";
            for (index, child) in node.children.iter().enumerate() {
                path.push(index as u32);
                go(child, path, filter_here, out);
                path.pop();
            }
        }
        go(root, &mut Vec::new(), false, &mut out);
        out
    }
}

/// 一次「取计划」的完整结果：同一句话的三层树（拿到几层算几层）+ 优化后 SQL
#[derive(Debug, Clone)]
pub struct PlanSet {
    /// 下发的原句（状态行照抄，不加前缀）
    pub statement: String,
    pub origin: PlanOrigin,
    /// 按 `PlanLayer` 的次序排好（只有拿到的层）
    pub trees: Vec<PlanTree>,
    /// `EXPLAIN (SQL)` 的文本（按需触发，未取就是 `None`）
    pub optimized_sql: Option<String>,
}

impl PlanSet {
    pub fn tree(&self, layer: PlanLayer) -> Option<&PlanTree> {
        self.trees.iter().find(|tree| tree.layer == layer)
    }

    pub fn physical(&self) -> Option<&PlanTree> {
        self.tree(PlanLayer::Physical)
    }

    /// 没拿到的层（界面据此禁用分段，而不是画一棵空树）
    pub fn missing(&self) -> Vec<PlanLayer> {
        [
            PlanLayer::Physical,
            PlanLayer::Optimized,
            PlanLayer::PreOptimized,
        ]
        .into_iter()
        .filter(|layer| self.tree(*layer).is_none())
        .collect()
    }
}

// ---------------------------------------------------------------- 剖析模型

/// 指标目录的一项（引擎 `duckdb_available_metrics()` 的 `metric_name/type/description/unit`）
///
/// 详情面板的「全局」组**只按目录解释**：名字、类型、单位一律取自目录，取不到就明示降级，
/// 不在代码里写死 95 项（引擎增删指标时界面自动跟上）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MetricInfo {
    /// 全名，如 `query.total_time`
    pub name: String,
    /// 引擎给的类型（`double` / `uint64` / `string`）
    pub type_name: String,
    pub description: String,
    /// 单位（`seconds` / `bytes` / `rows` / `row_groups`；字符串型为空）
    pub unit: String,
}

impl MetricInfo {
    /// 命名空间（`query` / `system` / `io` / `optimizer` …），详情分组就用它
    pub fn namespace(&self) -> &str {
        self.name.split('.').next().unwrap_or(&self.name)
    }
}

/// 一次「实档」（剖析）的结果：全局指标 + 带运行期事实的物理树 + 原文
///
/// 为什么是剖析文件而不是 `EXPLAIN ANALYZE`：后者只给一棵树，拿不到 95 项全局指标；
/// 剖析文件两者都有，而且跑的是**真查询**（`EXPLAIN ANALYZE` 不吃 `explain_output`）。
/// `values` 的键保留引擎原名（`query.total_time`），界面用 [`MetricInfo`] 解释。
#[derive(Debug, Clone, Default)]
pub struct ProfileRun {
    /// 下发的原句
    pub statement: String,
    /// 全局块打平：`query.*` / `system.*` / `io.*` / `optimizer.*`（值已转文本，原样不截断）
    pub values: BTreeMap<String, String>,
    /// 剖析树根（已经剥掉 `RESULT_COLLECTOR → EXECUTE → EXPLAIN_ANALYZE`）
    pub root: Option<PlanNode>,
    /// 剖析文件原文（证据层）
    pub raw: String,
    /// 解析失败时的原因（`root` 为空但原文还在）
    pub parse_error: Option<String>,
    /// 指标目录（取不到时为空 → 界面明示「目录不可用」，不回退到硬编码）
    pub catalog: Vec<MetricInfo>,
}

impl ProfileRun {
    /// 取一项全局指标（原始文本）
    pub fn value(&self, key: &str) -> Option<&str> {
        self.values.get(key).map(String::as_str)
    }

    /// 总耗时（毫秒）：只认 `query.total_time`，**不**对各算子 `timing` 求和
    pub fn total_ms(&self) -> Option<f64> {
        self.values
            .get("query.total_time")
            .and_then(|v| v.parse::<f64>().ok())
            .map(|seconds| seconds * 1000.0)
    }

    /// 目录里这一项的说明（键不存在或目录缺失就是 `None`）
    pub fn metric(&self, key: &str) -> Option<&MetricInfo> {
        self.catalog.iter().find(|metric| metric.name == key)
    }

    /// 按命名空间分组（顺序固定：query → system → io → storage → 解析/计划 → optimizer → 其余）
    ///
    /// 界面「全局」组就是它的直接渲染，不做二次编排。
    pub fn groups(&self) -> Vec<(String, Vec<(&str, &str)>)> {
        const ORDER: &[&str] = &[
            "query",
            "system",
            "io",
            "storage",
            "parser",
            "planner",
            "physical_planner",
            "optimizer",
        ];
        let mut names: Vec<String> = Vec::new();
        for key in self.values.keys() {
            let namespace = key.split('.').next().unwrap_or(key).to_string();
            if !names.contains(&namespace) {
                names.push(namespace);
            }
        }
        names.sort_by_key(|name| {
            ORDER
                .iter()
                .position(|known| known == name)
                .unwrap_or(ORDER.len())
        });
        names
            .into_iter()
            .map(|namespace| {
                let items: Vec<(&str, &str)> = self
                    .values
                    .iter()
                    .filter(|(key, _)| key.split('.').next() == Some(namespace.as_str()))
                    .map(|(key, value)| (key.as_str(), value.as_str()))
                    .collect();
                (namespace, items)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    // 安全模式：**不通配导入**
    use super::{
        PlanLayer, PlanNode, PlanOrigin, PlanSet, PlanTree, SourceScanFacts, explain_sql,
        is_federated_operator,
    };
    use crate::SqlDialect;

    #[test]
    fn the_prefix_follows_the_dialect() {
        assert_eq!(
            explain_sql(SqlDialect::Mysql, "SELECT 1").as_deref(),
            Some("EXPLAIN SELECT 1")
        );
        assert_eq!(
            explain_sql(SqlDialect::Postgres, "SELECT 1").as_deref(),
            Some("EXPLAIN SELECT 1")
        );
        assert_eq!(
            explain_sql(SqlDialect::Duckdb, "SELECT 1").as_deref(),
            Some("EXPLAIN SELECT 1")
        );
        // SQLite 的计划树要 QUERY PLAN
        assert_eq!(
            explain_sql(SqlDialect::Sqlite, "SELECT 1").as_deref(),
            Some("EXPLAIN QUERY PLAN SELECT 1")
        );
    }

    #[test]
    fn dialects_that_need_more_than_a_prefix_are_refused() {
        for dialect in [SqlDialect::MsSQL, SqlDialect::Oracle, SqlDialect::Ansi] {
            assert!(
                explain_sql(dialect, "SELECT 1").is_none(),
                "{dialect:?} 不是加个前缀能表达的，不该硬拼"
            );
        }
    }

    #[test]
    fn trailing_semicolons_and_whitespace_are_trimmed() {
        assert_eq!(
            explain_sql(SqlDialect::Mysql, "  SELECT 1;  ").as_deref(),
            Some("EXPLAIN SELECT 1")
        );
        assert_eq!(
            explain_sql(SqlDialect::Mysql, "SELECT 1;;").as_deref(),
            Some("EXPLAIN SELECT 1"),
            "尾分号全裁掉（`EXPLAIN SELECT 1;;` 是语法错误）"
        );
    }

    #[test]
    fn nothing_to_explain_returns_none() {
        assert!(explain_sql(SqlDialect::Mysql, "").is_none());
        assert!(explain_sql(SqlDialect::Mysql, "  ; ").is_none());
    }

    // ---- 模型 ------------------------------------------------------------------

    fn leaf(operator: &str) -> PlanNode {
        PlanNode::new(operator)
    }

    /// 物理层是 `Projections`、逻辑层是 `Expressions`：两个键都要认，否则优化后视图一层都压不下去
    #[test]
    fn type_adaptation_recognizes_both_key_spellings() {
        let mut physical = leaf("PROJECTION");
        physical
            .extra_info
            .insert("Projections".into(), "CAST(#0 AS INTEGER)".into());
        assert!(physical.is_type_adaptation());
        assert_eq!(physical.label(), "类型适配");

        let mut logical = leaf("PROJECTION");
        logical.extra_info.insert("Expressions".into(), "a".into());
        assert!(logical.is_type_adaptation(), "裸列透传也算纯 cast");

        let mut real = leaf("PROJECTION");
        real.extra_info.insert(
            "Projections".into(),
            "__internal_compress_string_uinteger(#1)".into(),
        );
        assert!(!real.is_type_adaptation(), "压缩函数是真投影，不能折叠");
        assert_eq!(real.label(), "PROJECTION");
    }

    #[test]
    fn non_projection_nodes_are_never_type_adaptation() {
        let mut order = leaf("ORDER_BY");
        order
            .extra_info
            .insert("Expressions".into(), "CAST(#0 AS INTEGER)".into());
        assert!(!order.is_type_adaptation());
    }

    /// 空串的 `Filters`（优化前的扫描节点就是这样）按「没有」处理，不能当成已下推
    #[test]
    fn empty_extra_values_count_as_absent() {
        let mut scan = leaf("SEQ_SCAN");
        scan.extra_info.insert("Filters".into(), String::new());
        assert_eq!(scan.extra("Filters"), None);
        assert_eq!(scan.secondary(), None, "没有摘要就不占第二行");
    }

    #[test]
    fn the_second_line_prefers_table_then_filters() {
        let mut scan = leaf("SEQ_SCAN");
        scan.extra_info
            .insert("Table".into(), "memory.main.t".into());
        scan.extra_info.insert("Filters".into(), "(a > 0)".into());
        assert_eq!(scan.secondary().as_deref(), Some("memory.main.t"));
    }

    /// 剖析行尾：行数 / 累计耗时 / 基数比三样，缺一不硬造
    #[test]
    fn actual_summary_never_invents_missing_numbers() {
        let mut node = leaf("SEQ_SCAN");
        node.estimated_rows = Some(200);
        assert_eq!(node.actual_summary(), None, "没有剖析事实就不给行尾");

        node.actual = Some(super::ActualFacts {
            intermediate_rows: Some(999),
            timing: Some(0.001_487),
            ..Default::default()
        });
        assert_eq!(
            node.actual_summary().as_deref(),
            Some("999 行 · 1.49 ms · ×5.0")
        );
    }

    /// 整句下推不能报「投影未推」——那两项事实本地不存在
    #[test]
    fn whole_statement_pushdown_speaks_only_about_itself() {
        let facts = SourceScanFacts {
            operator: "MYSQL_QUERY".into(),
            table: None,
            projections_pushed: false,
            filters_inside_scan: false,
            filter_above_scan: false,
            whole_statement: true,
        };
        assert_eq!(facts.summary(), "整句下推 · 源端执行");
    }

    #[test]
    fn federated_operators_are_recognized_but_local_scans_are_not() {
        for op in [
            "MYSQL_SCAN",
            "POSTGRES_SCAN",
            "SQLITE_SCAN",
            "ORACLE_ATTACHED_SCAN",
            "ORACLE_QUERY",
            "MYSQL_QUERY",
            "POSTGRES_QUERY",
        ] {
            assert!(is_federated_operator(op), "{op} 应判为外部源");
        }
        for op in ["SEQ_SCAN", "INDEX_SCAN", "READ_CSV", "PROJECTION", "FILTER"] {
            assert!(!is_federated_operator(op), "{op} 不应判为外部源");
        }
    }

    /// 路径 = 子节点下标序列；联邦事实按路径挂回节点（跨源 join 时分辨哪一侧被整句推了）
    #[test]
    fn source_scans_carry_their_paths_and_pushdown_facts() {
        let mut filter = leaf("FILTER");
        let mut scan = leaf("ORACLE_ATTACHED_SCAN");
        scan.extra_info
            .insert("Projections".into(), "ID, AMOUNT".into());
        filter.children.push(scan);
        let mut root = leaf("PROJECTION");
        root.children.push(filter);
        let mut tree = PlanTree {
            layer: PlanLayer::Physical,
            root: Some(root),
            raw: String::new(),
            parse_error: None,
        };

        let facts = tree.source_scans();
        assert_eq!(facts.len(), 1);
        assert_eq!(facts[0].0, vec![0, 0], "扫描在 root→FILTER→scan");
        assert!(facts[0].1.projections_pushed);
        assert!(facts[0].1.filter_above_scan, "FILTER 在扫描之上 → 过滤未推");
        assert_eq!(facts[0].1.summary(), "投影已推 · 过滤未推");

        // 解析失败的一层：`root` 为空，不产出任何事实（也不 panic）
        tree.root = None;
        assert!(tree.source_scans().is_empty());
    }

    #[test]
    fn layers_map_to_their_explain_keys() {
        for (layer, key, is_logical) in [
            (PlanLayer::Physical, "physical_plan", false),
            (PlanLayer::Optimized, "logical_opt", true),
            (PlanLayer::PreOptimized, "logical_plan", true),
        ] {
            assert_eq!(layer.key(), key);
            assert_eq!(PlanLayer::from_key(key), Some(layer));
            assert_eq!(layer.is_logical(), is_logical);
        }
        assert_eq!(PlanLayer::from_key("analyzed_plan"), None, "剖析不是这一族");
    }

    /// 「没拿到的层」由 data 决定，不是写死的三段
    #[test]
    fn a_plan_set_reports_the_layers_it_is_missing() {
        let tree = PlanTree {
            layer: PlanLayer::Physical,
            root: Some(leaf("SEQ_SCAN")),
            raw: "[]".into(),
            parse_error: None,
        };
        let set = PlanSet {
            statement: "SELECT 1".into(),
            origin: PlanOrigin::Real,
            trees: vec![tree],
            optimized_sql: None,
        };
        assert!(set.physical().is_some());
        assert_eq!(
            set.missing(),
            vec![PlanLayer::Optimized, PlanLayer::PreOptimized]
        );
        assert_eq!(PlanOrigin::Real.label(), "真实计划");
        assert_eq!(PlanOrigin::Static.tier(), "本地推导");
    }

    // ---- 剖析模型 ---------------------------------------------------------------

    fn profile_with(values: &[(&str, &str)]) -> super::ProfileRun {
        super::ProfileRun {
            statement: "SELECT a FROM t".into(),
            values: values
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
            ..Default::default()
        }
    }

    /// 总耗时只认 `query.total_time`（秒），**不**对算子 `timing` 求和
    #[test]
    fn profile_total_time_comes_from_one_key_only() {
        let run = profile_with(&[
            ("query.total_time", "0.0035397"),
            ("system.peak_buffer_memory", "298960"),
        ]);
        let ms = run.total_ms().expect("总耗时");
        assert!((ms - 3.5397).abs() < 1e-6, "实际 {ms} ms");
        assert_eq!(run.value("query.total_time"), Some("0.0035397"));
        assert_eq!(run.total_ms().map(|v| v.is_nan()), Some(false));
    }

    /// 分组按固定命名空间顺序，组内保持字典序（两个 optimizer pass 不会跑到 io 前面）
    #[test]
    fn profile_groups_follow_the_namespace_order() {
        let run = profile_with(&[
            ("optimizer.type_pushdown", "0.0001"),
            ("query.total_time", "0.0035"),
            ("io.total_bytes_read", "0"),
            ("system.peak_buffer_memory", "298960"),
        ]);
        let groups = run.groups();
        let names: Vec<&str> = groups.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, vec!["query", "system", "io", "optimizer"]);
        assert_eq!(groups[3].1.len(), 1);
        assert_eq!(groups[3].1[0].0, "optimizer.type_pushdown");
    }

    /// 目录缺失时不回退硬编码：`metric()` 给 `None`，界面据此明示降级
    #[test]
    fn missing_catalog_means_no_metric_descriptions() {
        let run = profile_with(&[("query.total_time", "0.0035")]);
        assert!(run.metric("query.total_time").is_none(), "目录为空就没说明");
        assert_eq!(
            super::MetricInfo {
                name: "query.total_time".into(),
                type_name: "double".into(),
                description: "Total time spent on the query".into(),
                unit: "seconds".into(),
            }
            .namespace(),
            "query"
        );
    }
}
