//! DuckDB 执行计划解析。
//!
//! 只用 `EXPLAIN (FORMAT JSON)`：DuckDB 的默认 `EXPLAIN` 输出是**框线图**（`┌─┬─┐` 形状，
//! 节点间靠 `│` 列位表达层级），按行缩进解析必然失真；JSON 形态带 `children`，树是可靠的。
//! 2026-11-27 在 DuckDB 2.0.1 实测输出形状（内存表 `SELECT a FROM t WHERE a > 0 ORDER BY a`）：
//!
//! ```text
//! key=physical_plan, value=[{"name":"PROJECTION","children":[…],"extra_info":{"Projections":"…"}}]
//! ```
//!
//! 顶层是**数组**；节点键为 `name` / `children` / `extra_info`，`extra_info` 的值是字符串
//! **或字符串数组**（`Projections` 多值时是数组）。`EXPLAIN` 的结果集恒为两列：
//! 第 0 列 `explain_key`，第 1 列 `explain_value`。
//!
//! 2026-12-05 第三轮实测（本机 2.0.1）：`SET explain_output='all'` 后一条
//! `EXPLAIN (FORMAT JSON)` **一次回三行**（`logical_plan` / `logical_opt` / `physical_plan`），
//! 三棵树形状不同。所以「取计划」= 一次 SET + 一次 EXPLAIN + RESET，[`ExplainAnalyzer::plan_set`]。
//! 中性模型在 `rds_sql::explain`（本模块只负责“怎么问引擎、怎么把它变成模型”）。

use std::collections::BTreeMap;
use std::sync::OnceLock;

use duckdb::Connection;
use rds_sql::explain::{
    ActualFacts, MetricInfo, PlanLayer, PlanOrigin, PlanSet, PlanTree, ProfileRun,
    RESET_EXPLAIN_OUTPUT, SET_EXPLAIN_ALL,
};
// 这三个类型归 `rds-sql` 所有：engine 侧只做解析，导出只为兼容既有 `engine::duckdb::*` 路径
pub use rds_sql::explain::{PlanNode, SourceScanFacts, is_federated_operator};
use shared::error::{CommonError, CoreError};

/// 剖析 / ANALYZE 树外层固定套的包装层，一律剥掉（否则深度与算子数全错）
const WRAPPER_OPERATORS: &[&str] = &["RESULT_COLLECTOR", "EXECUTE", "EXPLAIN_ANALYZE"];

/// 指标目录的进程内缓存（95 项、连接无关；第一次取到就固定）
static METRIC_CACHE: OnceLock<Vec<MetricInfo>> = OnceLock::new();

/// 剖析文件名：时间戳 + 进程号，避免并行查询互相覆盖（剖析是**单文件**，同名会串）
fn profile_file_path() -> std::path::PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    std::env::temp_dir().join(format!("rds_profile_{}_{}.json", std::process::id(), nanos))
}

/// 剖析开关守卫：`enable_profiling` 成功才有 `active`，离开作用域一定 `disable_profiling`
struct ProfilingGuard<'a> {
    conn: &'a Connection,
    path: std::path::PathBuf,
    active: bool,
}

impl<'a> ProfilingGuard<'a> {
    fn enable(conn: &'a Connection, path: &std::path::Path) -> Result<Self, CoreError> {
        // 只有 `format := 'json'` 能落盘；路径里的反斜杠在 SQL 字符串里要换成 `/`
        let location = path.display().to_string().replace('\\', "/");
        conn.execute_batch(&format!(
            "CALL enable_profiling(format := 'json', save_location := '{location}');"
        ))
        .map_err(|e| {
            CoreError::common(CommonError::General(format!(
                "开启剖析失败（该连接可能不支持）: {}",
                e
            )))
        })?;
        Ok(ProfilingGuard {
            conn,
            path: path.to_path_buf(),
            active: true,
        })
    }

    fn disable(&mut self) {
        if self.active {
            let _ = self.conn.execute_batch("CALL disable_profiling();");
            self.active = false;
        }
    }
}

impl Drop for ProfilingGuard<'_> {
    fn drop(&mut self) {
        self.disable();
        // 失败路径不把剖析文件留在临时目录里
        let _ = std::fs::remove_file(&self.path);
    }
}

/// 查询计划分析器
///
/// 负责把 DuckDB 的 `EXPLAIN` 回执变成 [`PlanSet`] / [`PlanNode`]。
pub struct ExplainAnalyzer;

impl ExplainAnalyzer {
    /// 执行 EXPLAIN 查询并解析为**物理**计划树。
    ///
    /// # 参数
    /// - `conn`: DuckDB 连接
    /// - `query`: 要分析的查询 SQL（若自带 `EXPLAIN` 前缀会被剥离）
    pub fn analyze_query(conn: &Connection, query: &str) -> Result<PlanNode, CoreError> {
        let json = Self::explain_json(conn, query)?;
        Self::parse_json_plan(&json)
    }

    /// 跑 `EXPLAIN (FORMAT JSON) <query>`，返回 `explain_value` 列的计划 JSON。
    pub fn explain_json(conn: &Connection, query: &str) -> Result<String, CoreError> {
        let sql =
            Self::generate_explain_sql(Self::strip_explain_prefix(query), Some("FORMAT JSON"));
        tracing::info!("[ExplainAnalyzer] EXPLAIN SQL: {}", sql);
        let rows = Self::explain_rows(conn, &sql)?;
        let values: Vec<String> = rows.into_iter().map(|(_, value)| value).collect();
        if values.is_empty() {
            return Err(CoreError::common(CommonError::General(
                "EXPLAIN 未返回任何计划行".to_string(),
            )));
        }
        Ok(values.join("\n"))
    }

    /// 一次取三层计划：`SET explain_output='all'` → `EXPLAIN (FORMAT JSON)` → `EXPLAIN`（取原文）→ RESET
    ///
    /// 为什么要 `SET all`（2026-12-05 实测）：默认只回 `physical_plan`；`all` 才一次回三行，
    /// 三棵树**形状不同**（同一句 4 / 5 / 4 节点），不是同一棵树换键名。
    /// 文本形态那一条是给界面「原始输出」用的证据层，不参与解析。
    /// `explain_output` 的复位走 RAII，中途出错也不会把连接留在 `all` 上。
    pub fn plan_set(conn: &Connection, query: &str) -> Result<PlanSet, CoreError> {
        let body = Self::strip_explain_prefix(query).trim().to_string();
        let _guard = ExplainOutputGuard::open(conn);

        let json_rows = Self::explain_rows(conn, &format!("EXPLAIN (FORMAT JSON) {body}"))?;
        // 原文取不到不算失败：树才是主体，原文只是对账用
        let text_rows = Self::explain_rows(conn, &format!("EXPLAIN {body}")).unwrap_or_default();

        let mut trees = Vec::new();
        for (key, value) in &json_rows {
            let Some(layer) = PlanLayer::from_key(key) else {
                continue;
            };
            let tree = match Self::parse_json_plan(value) {
                Ok(root) => PlanTree {
                    layer,
                    root: Some(Self::strip_wrappers(root)),
                    raw: value.clone(),
                    parse_error: None,
                },
                Err(error) => PlanTree::unparsed(layer, value.clone(), error.to_string()),
            };
            trees.push(tree);
        }

        // 原文优先用框线文本（人看的那一版）；没有就留 JSON
        for tree in &mut trees {
            if let Some((_, text)) = text_rows.iter().find(|(key, _)| key == tree.layer.key()) {
                tree.raw = text.clone();
            }
        }

        trees.sort_by_key(|tree| tree.layer);
        Ok(PlanSet {
            statement: body,
            origin: PlanOrigin::Real,
            trees,
            optimized_sql: None,
        })
    }

    /// `EXPLAIN (SQL)`：优化后的**等价语句**（内部名、不可执行，不能与 `FORMAT` / `ANALYZE` 组合）
    /// 它是计划的**读法**而不是能跑的 SQL，所以只给界面「优化后 · SQL」那一栏展示与复制。
    pub fn optimized_sql(conn: &Connection, query: &str) -> Result<String, CoreError> {
        let body = Self::strip_explain_prefix(query).trim();
        let rows = Self::explain_rows(conn, &format!("EXPLAIN (SQL) {body}"))?;
        rows.into_iter()
            .map(|(_, value)| value)
            .find(|value| !value.trim().is_empty())
            .ok_or_else(|| {
                CoreError::common(CommonError::General(
                    "EXPLAIN (SQL) 没有返回文本".to_string(),
                ))
            })
    }

    /// 「实」档：开着剖析跑一遍真查询，拿全局指标 + 剖析树 + 文件原文
    ///
    /// 为什么不是 `EXPLAIN ANALYZE`（2026-12-05 实测）：它只回一棵树、**不吃** `explain_output`，
    /// 也拿不到 95 项全局指标；剖析文件两者都有。开关是连接级的，且**写单文件**，
    /// 所以这里用唯一文件名 + 读完即删，退出路径一律 `disable_profiling`（RAII）。
    /// 只有 `format := 'json'` 能落盘（`query_tree` 等只打到 stdout）。
    pub fn profile_query(conn: &Connection, query: &str) -> Result<ProfileRun, CoreError> {
        let body = Self::strip_explain_prefix(query).trim().to_string();
        let path = profile_file_path();
        let mut guard = ProfilingGuard::enable(conn, &path)?;

        let outcome = Self::run_and_drain(conn, &body);
        guard.disable();
        outcome?;

        let raw = std::fs::read_to_string(&path).map_err(|e| {
            let _ = std::fs::remove_file(&path);
            CoreError::common(CommonError::General(format!("读取剖析文件失败: {}", e)))
        })?;
        // 读完就删：剖析文件是连接级单文件，留着会串到下一次查询
        let _ = std::fs::remove_file(&path);

        let catalog = Self::metric_catalog(conn);
        let mut run = ProfileRun {
            statement: body,
            catalog,
            raw: raw.clone(),
            ..Default::default()
        };

        let value: serde_json::Value = match serde_json::from_str(&raw) {
            Ok(value) => value,
            Err(error) => {
                run.parse_error = Some(format!("剖析 JSON 解析失败: {}", error));
                return Ok(run);
            }
        };

        // 全局块：除 `operator` 外的顶层对象全部打平成 `ns.key`
        if let Some(object) = value.as_object() {
            for (namespace, block) in object {
                if namespace == "operator" {
                    continue;
                }
                if let Some(fields) = block.as_object() {
                    for (key, field) in fields {
                        run.values
                            .insert(format!("{namespace}.{key}"), Self::scalar_to_string(field));
                    }
                } else {
                    run.values
                        .insert(namespace.clone(), Self::scalar_to_string(block));
                }
            }
        }

        // 剖析树：`operator` 是根数组（多根取第一份），外面同样套 wrapper
        let root = value
            .get("operator")
            .and_then(|ops| ops.as_array())
            .and_then(|ops| ops.first())
            .and_then(Self::node_from_json);
        match root {
            Some(root) => run.root = Some(Self::strip_wrappers(root)),
            None => run.parse_error = Some("剖析文件里没有 operator 树".to_string()),
        }
        Ok(run)
    }

    /// 指标目录：`duckdb_available_metrics()`（进程内缓存；取不到就空，界面明示降级）
    ///
    /// 实测 2.0.1：95 行，列 `metric_name / metric_type / description / unit`。
    pub fn metric_catalog(conn: &Connection) -> Vec<MetricInfo> {
        if let Some(cached) = METRIC_CACHE.get() {
            return cached.clone();
        }
        let fetched = Self::fetch_metrics(conn).unwrap_or_default();
        if fetched.is_empty() {
            return Vec::new();
        }
        let _ = METRIC_CACHE.set(fetched.clone());
        fetched
    }

    fn fetch_metrics(conn: &Connection) -> Result<Vec<MetricInfo>, CoreError> {
        let mut stmt = conn
            .prepare(
                "SELECT metric_name, metric_type, description, unit \
                 FROM duckdb_available_metrics() ORDER BY metric_name",
            )
            .map_err(|e| {
                CoreError::common(CommonError::General(format!("指标目录不可用: {}", e)))
            })?;
        let mut rows = stmt.query([]).map_err(|e| {
            CoreError::common(CommonError::General(format!("指标目录查询失败: {}", e)))
        })?;
        let mut out = Vec::new();
        while let Some(row) = rows.next().map_err(|e| {
            CoreError::common(CommonError::General(format!("读取指标目录失败: {}", e)))
        })? {
            let text = |index: usize| -> String {
                row.get::<usize, Option<String>>(index)
                    .unwrap_or_default()
                    .unwrap_or_default()
            };
            out.push(MetricInfo {
                name: text(0),
                type_name: text(1),
                description: text(2),
                unit: text(3),
            });
        }
        Ok(out)
    }

    /// 跑一条语句并把结果抽干（剖析只认**真执行**；不取行就不产生运行期事实）
    fn run_and_drain(conn: &Connection, sql: &str) -> Result<(), CoreError> {
        let mut stmt = conn
            .prepare(sql)
            .map_err(|e| CoreError::common(CommonError::General(format!("准备语句失败: {}", e))))?;
        let mut rows = stmt
            .query([])
            .map_err(|e| CoreError::common(CommonError::General(format!("执行语句失败: {}", e))))?;
        while rows
            .next()
            .map_err(|e| CoreError::common(CommonError::General(format!("读取结果失败: {}", e))))?
            .is_some()
        {}
        Ok(())
    }

    /// 解析 `EXPLAIN (FORMAT JSON)` 的 JSON 文本为计划树。
    pub fn parse_json_plan(json: &str) -> Result<PlanNode, CoreError> {
        let value: serde_json::Value = serde_json::from_str(json).map_err(|e| {
            CoreError::common(CommonError::General(format!(
                "解析 EXPLAIN JSON 失败: {}",
                e
            )))
        })?;
        // `{"result":"error"}` 是**合法的**回执（`EXPLAIN (ANALYZE, FORMAT JSON)` 写错选项顺序时
        // 引擎就这么回），必须识别成错误态，不能渲染成一棵空树
        if let Some(message) = Self::error_payload(&value) {
            return Err(CoreError::common(CommonError::General(message)));
        }
        let root = match &value {
            // 顶层是数组（实测形状）；多份计划时取第一份
            serde_json::Value::Array(items) => items.first().ok_or_else(|| {
                CoreError::common(CommonError::General("EXPLAIN JSON 是空数组".to_string()))
            })?,
            other => other,
        };
        Self::node_from_json(root).ok_or_else(|| {
            CoreError::common(CommonError::General(
                "EXPLAIN JSON 节点缺少 name 字段".to_string(),
            ))
        })
    }

    /// `{"result":"error"}` / `{"error": "..."}` → 错误文案
    fn error_payload(value: &serde_json::Value) -> Option<String> {
        let object = value.as_object()?;
        let flag = object.get("result").and_then(|v| v.as_str());
        if flag != Some("error") && object.get("error").is_none() {
            return None;
        }
        let detail = object
            .get("error")
            .or_else(|| object.get("message"))
            .map(|v| v.to_string())
            .unwrap_or_else(|| value.to_string());
        Some(format!("引擎返回错误态: {detail}"))
    }

    fn node_from_json(value: &serde_json::Value) -> Option<PlanNode> {
        let operator = value.get("name")?.as_str()?.to_string();

        let mut extra_info = BTreeMap::new();
        if let Some(obj) = value.get("extra_info").and_then(|v| v.as_object()) {
            for (key, raw) in obj {
                extra_info.insert(key.clone(), Self::scalar_to_string(raw));
            }
        }

        let estimated_rows = extra_info.get("Estimated Cardinality").and_then(|v| {
            v.split('.')
                .next()
                .and_then(|s| s.trim().parse::<u64>().ok())
        });

        let description = if extra_info.is_empty() {
            operator.clone()
        } else {
            let details = extra_info
                .iter()
                .map(|(k, v)| format!("{}={}", k, v))
                .collect::<Vec<_>>()
                .join("; ");
            format!("{} ({})", operator, details)
        };

        let mut node = PlanNode::new(operator);
        node.description = description;
        node.estimated_rows = estimated_rows;
        node.extra_info = extra_info;
        node.actual = Self::actual_from_json(value);

        if let Some(children) = value.get("children").and_then(|c| c.as_array()) {
            for child in children {
                if let Some(node_child) = Self::node_from_json(child) {
                    node.children.push(node_child);
                }
            }
        }
        Some(node)
    }

    /// 运行期事实：`type` / `timing` / `intermediate_*` / 扫描三项（只有剖析与 ANALYZE 才有）
    ///
    /// `timing` 是**累计挂钟秒**，上层不求和、不算占比；`type` ≠ `name`（扫描节点两者都有）。
    fn actual_from_json(value: &serde_json::Value) -> Option<ActualFacts> {
        let facts = ActualFacts {
            type_name: value
                .get("type")
                .and_then(|v| v.as_str())
                .map(str::to_string),
            timing: value.get("timing").and_then(|v| v.as_f64()),
            intermediate_rows: value.get("intermediate_rows").and_then(|v| v.as_u64()),
            intermediate_bytes: value
                .get("intermediate_size_bytes")
                .and_then(|v| v.as_u64()),
            rows_scanned: value.get("rows_scanned").and_then(|v| v.as_u64()),
            row_groups_scanned: value.get("row_groups_scanned").and_then(|v| v.as_u64()),
            row_groups_total: value
                .get("total_row_groups_to_scan")
                .and_then(|v| v.as_u64()),
        };
        if facts.is_empty() { None } else { Some(facts) }
    }

    /// `extra_info` 的值是字符串或字符串数组（实测两种都出现），统一成逗号分隔文本。
    fn scalar_to_string(raw: &serde_json::Value) -> String {
        match raw {
            serde_json::Value::String(s) => s.clone(),
            serde_json::Value::Array(items) => items
                .iter()
                .map(|item| match item {
                    serde_json::Value::String(s) => s.clone(),
                    other => other.to_string(),
                })
                .collect::<Vec<_>>()
                .join(", "),
            other => other.to_string(),
        }
    }

    /// 剥掉剖析 / ANALYZE 树外面的包装层（`RESULT_COLLECTOR → EXECUTE → …`）
    fn strip_wrappers(mut node: PlanNode) -> PlanNode {
        while WRAPPER_OPERATORS.contains(&node.operator.as_str()) && node.children.len() == 1 {
            node = node.children.remove(0);
        }
        node
    }

    /// 去掉查询里自带的 `EXPLAIN` / `EXPLAIN ANALYZE` 前缀（可带括号选项）。
    fn strip_explain_prefix(query: &str) -> &str {
        let trimmed = query.trim_start();
        let Some(rest) = trimmed
            .get(..7)
            .filter(|p| p.eq_ignore_ascii_case("explain"))
            .map(|_| &trimmed[7..])
        else {
            return query;
        };
        let mut rest = rest.trim_start();
        // `(FORMAT JSON)` / `ANALYZE` 这类紧跟的修饰词一并剥掉
        if let Some(after_paren) = rest.strip_prefix('(') {
            if let Some(pos) = after_paren.find(')') {
                rest = after_paren[pos + 1..].trim_start();
            }
        } else if rest
            .get(..7)
            .is_some_and(|p| p.eq_ignore_ascii_case("analyze"))
        {
            rest = &rest[7..];
            rest = rest.trim_start();
        }
        if rest.is_empty() { query } else { rest }
    }

    /// 跑一条 `EXPLAIN`，把两列原样取回：`(explain_key, explain_value)`
    fn explain_rows(conn: &Connection, sql: &str) -> Result<Vec<(String, String)>, CoreError> {
        let mut stmt = conn.prepare(sql).map_err(|e| {
            CoreError::common(CommonError::General(format!(
                "准备 EXPLAIN 查询失败: {}",
                e
            )))
        })?;
        let mut rows = stmt.query([]).map_err(|e| {
            CoreError::common(CommonError::General(format!(
                "执行 EXPLAIN 查询失败: {}",
                e
            )))
        })?;
        let mut out = Vec::new();
        while let Some(row) = rows.next().map_err(|e| {
            CoreError::common(CommonError::General(format!(
                "获取 EXPLAIN 结果失败: {}",
                e
            )))
        })? {
            let key: String = row.get::<usize, String>(0).unwrap_or_default();
            let value: String = row.get::<usize, String>(1).map_err(|e| {
                CoreError::common(CommonError::General(format!(
                    "EXPLAIN 结果缺少 explain_value 列: {}",
                    e
                )))
            })?;
            out.push((key, value));
        }
        Ok(out)
    }

    /// 收集计划里所有外部源扫描的下推事实（兼容旧调用；需要路径请用 [`PlanTree::source_scans`]）
    pub fn collect_source_scans(plan: &PlanNode) -> Vec<SourceScanFacts> {
        let tree = PlanTree {
            layer: PlanLayer::Physical,
            root: Some(plan.clone()),
            raw: String::new(),
            parse_error: None,
        };
        tree.source_scans()
            .into_iter()
            .map(|(_, facts)| facts)
            .collect()
    }

    /// 获取查询计划的性能建议。
    pub fn get_performance_suggestions(plan: &PlanNode) -> Vec<String> {
        let mut suggestions = Vec::new();

        if Self::has_full_table_scan(plan) {
            suggestions.push("检测到全表扫描，建议添加索引优化查询".to_string());
        }

        if Self::has_nested_loop_join(plan) {
            suggestions.push("检测到嵌套循环连接，对于大数据集可能性能较差".to_string());
        }

        if plan.max_depth() > 5 {
            suggestions.push("查询计划较深，建议优化查询结构".to_string());
        }

        if let Some(cost) = plan.estimated_cost
            && cost > 1000000.0
        {
            suggestions.push("预估成本较高，建议优化查询或使用索引".to_string());
        }

        for scan in Self::collect_source_scans(plan) {
            if scan.filter_above_scan && !scan.filters_inside_scan {
                suggestions.push(format!(
                    "{} 的过滤条件未下推（谓词停在扫描之上），可考虑把条件写进源查询",
                    scan.operator
                ));
            }
        }

        suggestions
    }

    /// 生成 EXPLAIN 查询的 SQL 语句。
    pub fn generate_explain_sql(query: &str, format: Option<&str>) -> String {
        match format {
            Some(fmt) => format!("EXPLAIN ({}) {}", fmt, query),
            None => format!("EXPLAIN {}", query),
        }
    }

    /// 是否包含本地全表扫描（只认 `SEQ_SCAN`：外部源扫描另有下推事实，不混在一起）
    pub fn has_full_table_scan(plan: &PlanNode) -> bool {
        Self::find_operator(plan, "SEQ_SCAN")
    }

    /// 是否包含嵌套循环连接。
    pub fn has_nested_loop_join(plan: &PlanNode) -> bool {
        Self::find_operator(plan, "NESTED_LOOP_JOIN")
            || Self::find_operator(plan, "PIECEWISE_MERGE_JOIN")
    }

    fn find_operator(plan: &PlanNode, operator: &str) -> bool {
        let mut found = false;
        plan.walk(&mut |_, node| {
            if node.operator == operator {
                found = true;
            }
        });
        found
    }

    /// 格式化查询计划为可读文本。
    pub fn format_plan(plan: &PlanNode, indent: usize) -> String {
        let indent_str = "  ".repeat(indent);
        let mut output = format!("{}{}\n", indent_str, plan.description);

        for child in &plan.children {
            output.push_str(&Self::format_plan(child, indent + 1));
        }

        output
    }
}

/// `explain_output` 的复位守卫：离开作用域（含提前 return / panic）时一定 RESET
struct ExplainOutputGuard<'a> {
    conn: &'a Connection,
    active: bool,
}

impl<'a> ExplainOutputGuard<'a> {
    /// 开 `all`；引擎不认这个设置（老版本）就退化成“只取物理层”，不把它当失败
    fn open(conn: &'a Connection) -> Self {
        let active = conn.execute_batch(SET_EXPLAIN_ALL).is_ok();
        if !active {
            tracing::warn!("[ExplainAnalyzer] explain_output 不可设，退化只取物理计划");
        }
        ExplainOutputGuard { conn, active }
    }
}

impl Drop for ExplainOutputGuard<'_> {
    fn drop(&mut self) {
        if self.active {
            let _ = self.conn.execute_batch(RESET_EXPLAIN_OUTPUT);
        }
    }
}

// ========== 测试 ==========
#[cfg(test)]
mod tests {
    use super::*;

    /// 真实输出：2026-11-27 在 DuckDB 2.0.1 内存表
    /// `SELECT a FROM t WHERE a > 0 ORDER BY a` 上跑 `EXPLAIN (FORMAT JSON)` 的原样结果。
    const REAL_IN_MEMORY_PLAN: &str = r#"[
        {
            "name": "PROJECTION",
            "children": [
                {
                    "name": "ORDER_BY",
                    "children": [
                        {
                            "name": "PROJECTION",
                            "children": [
                                {
                                    "name": "SEQ_SCAN",
                                    "children": [],
                                    "extra_info": {
                                        "Table": "memory.main.t",
                                        "Type": "Sequential Scan",
                                        "Projections": "a",
                                        "Estimated Cardinality": "1"
                                    }
                                }
                            ],
                            "extra_info": {
                                "Projections": "CAST(#0 AS TINYINT)",
                                "Estimated Cardinality": "1"
                            }
                        }
                    ],
                    "extra_info": {
                        "Order By": "a ASC",
                        "Estimated Cardinality": "1"
                    }
                }
            ],
            "extra_info": {
                "Projections": "CAST(#0 AS INTEGER)",
                "Estimated Cardinality": "1"
            }
        }
    ]"#;

    #[test]
    fn test_generate_explain_sql() {
        let sql = ExplainAnalyzer::generate_explain_sql("SELECT * FROM users", None);
        assert_eq!(sql, "EXPLAIN SELECT * FROM users");

        let sql = ExplainAnalyzer::generate_explain_sql("SELECT * FROM users", Some("OPTIMIZED"));
        assert_eq!(sql, "EXPLAIN (OPTIMIZED) SELECT * FROM users");
    }

    /// 真实形状必须建出 4 层树（PROJECTION → ORDER_BY → PROJECTION → SEQ_SCAN），
    /// 而不是把子节点全部平铺进根。
    #[test]
    fn test_parse_real_json_builds_layered_tree() {
        let root = ExplainAnalyzer::parse_json_plan(REAL_IN_MEMORY_PLAN).expect("解析真实计划");

        assert_eq!(root.operator, "PROJECTION");
        assert_eq!(root.max_depth(), 4, "真实计划是 4 层");
        assert_eq!(root.node_count(), 4);
        assert_eq!(root.children.len(), 1);
        assert_eq!(root.children[0].operator, "ORDER_BY");

        let scan = root.children[0].children[0].children[0].clone();
        assert_eq!(scan.operator, "SEQ_SCAN");
        assert_eq!(scan.estimated_rows, Some(1));
        assert_eq!(scan.extra("Projections"), Some("a"));
        assert_eq!(scan.extra("Table"), Some("memory.main.t"));
        assert_eq!(root.estimated_rows, Some(1));
    }

    /// `Projections` 为数组时（实测 `[CAST(#0 AS INTEGER), #1]` 形态）要拼成可读文本。
    #[test]
    fn test_parse_json_array_valued_extra_info() {
        let json = r##"[
            {
                "name": "PROJECTION",
                "children": [],
                "extra_info": {
                    "Projections": ["CAST(#0 AS INTEGER)", "#1"],
                    "Estimated Cardinality": "1"
                }
            }
        ]"##;
        let root = ExplainAnalyzer::parse_json_plan(json).expect("解析");
        assert_eq!(
            root.extra_info.get("Projections").map(String::as_str),
            Some("CAST(#0 AS INTEGER), #1")
        );
    }

    /// `{"result":"error"}` 是合法回执但不是计划：必须报错并带原文，不能给空树
    #[test]
    fn test_error_payload_is_not_an_empty_plan() {
        let json = r#"{"result":"error"}"#;
        let error = ExplainAnalyzer::parse_json_plan(json).expect_err("错误态必须拒绝");
        assert!(error.to_string().contains("错误态"), "实际：{error}");
    }

    /// L1 台账形状：`MYSQL_SCAN` 带 `Projections`、路径上没有 `FILTER` → 投影已推、无过滤。
    #[test]
    fn test_mysql_scan_projection_pushed_without_filter() {
        let json = r#"[
            {
                "name": "PROJECTION",
                "children": [
                    {
                        "name": "MYSQL_SCAN",
                        "children": [],
                        "extra_info": {
                            "Table": "mysql_src.mysql.user",
                            "Projections": "id, name",
                            "Estimated Cardinality": "5"
                        }
                    }
                ],
                "extra_info": { "Projections": "id, name" }
            }
        ]"#;
        let root = ExplainAnalyzer::parse_json_plan(json).expect("解析");
        let facts = ExplainAnalyzer::collect_source_scans(&root);
        assert_eq!(facts.len(), 1);
        assert_eq!(facts[0].operator, "MYSQL_SCAN");
        assert_eq!(facts[0].table.as_deref(), Some("mysql_src.mysql.user"));
        assert!(facts[0].projections_pushed);
        assert!(!facts[0].filters_inside_scan);
        assert!(!facts[0].filter_above_scan, "路径上没有 FILTER");
        assert_eq!(facts[0].summary(), "投影已推 · 无过滤");
    }

    /// Oracle 台账结论（`FILTER` 在 `ORACLE_QUERY` / `ORACLE_ATTACHED_SCAN`
    /// **之上**；列投影会推、谓词不推）在 JSON 形态下的等价计划。
    #[test]
    fn test_oracle_filter_stays_above_scan() {
        let json = r#"[
            {
                "name": "PROJECTION",
                "children": [
                    {
                        "name": "FILTER",
                        "children": [
                            {
                                "name": "ORACLE_ATTACHED_SCAN",
                                "children": [],
                                "extra_info": {
                                    "Table": "ora.RDS_PROBE_ORDERS",
                                    "Projections": "ID, AMOUNT"
                                }
                            }
                        ],
                        "extra_info": { "Expressions": "(AMOUNT > 100)" }
                    }
                ],
                "extra_info": { "Projections": "ID, AMOUNT" }
            }
        ]"#;
        let root = ExplainAnalyzer::parse_json_plan(json).expect("解析");
        let facts = ExplainAnalyzer::collect_source_scans(&root);
        assert_eq!(facts.len(), 1);
        assert_eq!(facts[0].operator, "ORACLE_ATTACHED_SCAN");
        assert!(facts[0].projections_pushed, "列投影会推");
        assert!(!facts[0].filters_inside_scan, "谓词不在扫描内");
        assert!(facts[0].filter_above_scan, "FILTER 在扫描之上");
        assert_eq!(facts[0].summary(), "投影已推 · 过滤未推");
    }

    /// 谓词已下推进扫描（扫描节点自身带 `Filters`）→ 过滤已推。
    #[test]
    fn test_filters_inside_scan_counts_as_pushed() {
        let json = r#"[
            {
                "name": "MYSQL_SCAN",
                "children": [],
                "extra_info": {
                    "Table": "mysql_src.shop.orders",
                    "Projections": "id",
                    "Filters": "status='paid'",
                    "Estimated Cardinality": "3"
                }
            }
        ]"#;
        let root = ExplainAnalyzer::parse_json_plan(json).expect("解析");
        let facts = ExplainAnalyzer::collect_source_scans(&root);
        assert_eq!(facts.len(), 1);
        assert!(facts[0].filters_inside_scan);
        assert!(!facts[0].filter_above_scan);
        assert_eq!(facts[0].summary(), "投影已推 · 过滤已推");
    }

    /// 2026-11-27 真机（MySQL）实测的整句下推形态：只有一个 `MYSQL_QUERY` 节点。
    #[test]
    fn test_whole_statement_pushdown_is_not_a_missing_projection() {
        let json = r#"[
            {
                "name": "MYSQL_QUERY",
                "children": [],
                "extra_info": {
                    "Function": "MYSQL_QUERY",
                    "Estimated Cardinality": "1"
                }
            }
        ]"#;
        let root = ExplainAnalyzer::parse_json_plan(json).expect("解析");
        let facts = ExplainAnalyzer::collect_source_scans(&root);
        assert_eq!(facts.len(), 1, "整句下推节点也要被认出来");
        assert_eq!(facts[0].operator, "MYSQL_QUERY");
        assert_eq!(facts[0].table, None, "表函数形态拿不到表名");
        assert!(facts[0].whole_statement);
        assert_eq!(facts[0].summary(), "整句下推 · 源端执行");
    }

    /// 真实链路：连内存 DuckDB 跑 `EXPLAIN (FORMAT JSON)`，必须从第 1 列（explain_value）取计划。
    #[test]
    fn test_analyze_query_reads_value_column() {
        let conn = Connection::open_in_memory().expect("open");
        conn.execute("CREATE TABLE t(a INT, b VARCHAR)", [])
            .expect("create");
        conn.execute("INSERT INTO t VALUES (1, 'x')", [])
            .expect("insert");

        let plan =
            ExplainAnalyzer::analyze_query(&conn, "SELECT a FROM t ORDER BY a").expect("分析成功");
        assert_eq!(plan.operator, "PROJECTION");
        assert_eq!(plan.max_depth(), 4);
        assert!(
            ExplainAnalyzer::has_full_table_scan(&plan),
            "内存表扫描是 SEQ_SCAN"
        );
    }

    /// 查询自带 `EXPLAIN` 前缀时不能拼成 `EXPLAIN (FORMAT JSON) EXPLAIN …`。
    #[test]
    fn test_explain_prefix_is_stripped() {
        assert_eq!(
            ExplainAnalyzer::strip_explain_prefix("EXPLAIN SELECT 1"),
            "SELECT 1"
        );
        assert_eq!(
            ExplainAnalyzer::strip_explain_prefix("explain analyze SELECT 1"),
            "SELECT 1"
        );
        assert_eq!(
            ExplainAnalyzer::strip_explain_prefix("EXPLAIN (FORMAT JSON) SELECT 1"),
            "SELECT 1"
        );
        assert_eq!(
            ExplainAnalyzer::strip_explain_prefix("SELECT 1"),
            "SELECT 1"
        );
    }

    /// 外部源扫描不算「本地全表扫描」：Oracle 表函数不该触发「加索引」提示。
    #[test]
    fn test_federated_scan_is_not_local_full_table_scan() {
        let json = r#"[{"name":"ORACLE_QUERY","children":[],"extra_info":{}}]"#;
        let plan = ExplainAnalyzer::parse_json_plan(json).expect("解析");
        assert!(!ExplainAnalyzer::has_full_table_scan(&plan));
    }

    #[test]
    fn test_format_plan() {
        let mut root = PlanNode::new("PROJECTION");
        root.description = "PROJECTION".to_string();
        let mut child = PlanNode::new("SEQ_SCAN");
        child.description = "SEQ_SCAN".to_string();
        root.children.push(child);

        let formatted = ExplainAnalyzer::format_plan(&root, 0);
        assert!(formatted.contains("PROJECTION"));
        assert!(formatted.contains("SEQ_SCAN"));
        assert!(formatted.contains("  SEQ_SCAN"), "子节点要缩进一层");
    }

    /// E-1 验收：同一句一次取三层，节点数 4 / 5 / 4（与 `three-plans.json` 一致），
    /// 且用完 `explain_output` 复位（同连接后续 EXPLAIN 只回一行）。
    #[test]
    fn plan_set_returns_three_shaped_trees_and_resets_the_setting() {
        let conn = Connection::open_in_memory().expect("open");
        conn.execute_batch(
            "CREATE TABLE t(a INT, b VARCHAR); \
             INSERT INTO t SELECT i, 'x' FROM range(0, 1000) tbl(i);",
        )
        .expect("灌数据");

        let set = ExplainAnalyzer::plan_set(&conn, "SELECT a FROM t WHERE a > 0 ORDER BY a")
            .expect("三层");

        let physical = set.physical().expect("物理层");
        let optimized = set.tree(PlanLayer::Optimized).expect("优化后");
        let pre = set.tree(PlanLayer::PreOptimized).expect("优化前");

        assert_eq!(physical.node_count(), 4, "物理层 4 节点");
        assert_eq!(
            optimized.node_count(),
            5,
            "优化后 5 节点（多一层纯 cast 投影）"
        );
        assert_eq!(pre.node_count(), 4, "优化前 4 节点（独立 FILTER）");

        // 优化前才有独立 FILTER（优化后已下推进扫描）——按算子名对拍，不猜父子位置
        let has_operator = |node: &Option<PlanNode>, operator: &str| {
            let mut found = false;
            if let Some(node) = node {
                node.walk(&mut |_, node| {
                    if node.operator == operator {
                        found = true;
                    }
                });
            }
            found
        };
        assert!(
            has_operator(&pre.root, "FILTER"),
            "优化前应有独立 FILTER：{:?}",
            pre.root
        );
        assert!(
            !has_operator(&optimized.root, "FILTER"),
            "优化后 FILTER 应已下推"
        );

        // 三层的原文都拿到了（框线文本，不是 JSON）
        for tree in &set.trees {
            assert!(
                tree.raw.contains('╭') || tree.raw.contains('│'),
                "{} 的原文应是框线图文本，实际开头：{:.40}",
                tree.layer.key(),
                tree.raw
            );
            assert!(tree.parse_error.is_none(), "三层都应解析成功");
        }

        // RESET 生效：再跑一条裸 EXPLAIN 只回一行
        let rows =
            ExplainAnalyzer::explain_rows(&conn, "EXPLAIN SELECT a FROM t").expect("explain");
        assert_eq!(rows.len(), 1, "explain_output 必须复位，否则会一直回三行");
    }

    /// 同一层的键名不同：物理层 `Projections`、逻辑层 `Expressions`；纯 cast 投影两个键都要压
    #[test]
    fn plan_layers_use_different_projection_keys() {
        let conn = Connection::open_in_memory().expect("open");
        conn.execute_batch("CREATE TABLE t(a INT); INSERT INTO t VALUES (1), (2);")
            .expect("建表");

        let set = ExplainAnalyzer::plan_set(&conn, "SELECT a FROM t ORDER BY a").expect("三层");
        let physical = set.physical().expect("物理层");
        let root = physical.root.as_ref().expect("根");
        assert!(
            root.extra("Projections").is_some(),
            "物理层用 Projections：{:?}",
            root.extra_info
        );
        assert!(
            root.is_type_adaptation(),
            "CAST(#0 AS INTEGER) 是纯 cast → 类型适配"
        );

        let optimized = set.tree(PlanLayer::Optimized).expect("优化后");
        let root = optimized.root.as_ref().expect("根");
        assert!(
            root.extra("Expressions").is_some(),
            "逻辑层用 Expressions：{:?}",
            root.extra_info
        );
        assert!(
            root.is_type_adaptation(),
            "Expressions 里的纯 cast 同样要压"
        );
    }

    /// 剖析树的包装层要剥：`RESULT_COLLECTOR → EXECUTE → 真计划`
    #[test]
    fn wrappers_are_stripped_so_depths_match_the_plan() {
        let node = |operator: &str, children: Vec<PlanNode>| {
            let mut node = PlanNode::new(operator);
            node.children = children;
            node
        };
        let root = node(
            "RESULT_COLLECTOR",
            vec![node(
                "EXECUTE",
                vec![node("EXPLAIN_ANALYZE", vec![node("PROJECTION", vec![])])],
            )],
        );
        let stripped = ExplainAnalyzer::strip_wrappers(root);
        assert_eq!(stripped.operator, "PROJECTION");
        assert_eq!(stripped.max_depth(), 1);
    }

    /// 剖析节点多出的运行期事实：`type` ≠ `name`，`timing` 是累计秒
    #[test]
    fn actual_facts_are_parsed_from_an_analyzed_node() {
        let json = r#"[
            {
                "name": "SEQ_SCAN",
                "type": "TABLE_SCAN",
                "timing": 0.257,
                "intermediate_rows": 999,
                "intermediate_size_bytes": 3996,
                "rows_scanned": 1000,
                "row_groups_scanned": 1,
                "total_row_groups_to_scan": 1,
                "children": [],
                "extra_info": { "Table": "memory.main.t", "Estimated Cardinality": "200" }
            }
        ]"#;
        let plan = ExplainAnalyzer::parse_json_plan(json).expect("解析");
        let actual = plan.actual.as_ref().expect("运行期事实");
        assert_eq!(actual.type_name.as_deref(), Some("TABLE_SCAN"));
        assert_eq!(actual.rows_scanned, Some(1000));
        assert_eq!(actual.row_groups_scanned, Some(1));
        assert_eq!(
            plan.actual_summary().as_deref(),
            Some("999 行 · 257.00 ms · ×5.0")
        );
    }

    /// `EXPLAIN (SQL)` 是可用的（2.0 新增）：key=`sql`，文本里是优化后的等价语句
    #[test]
    fn optimized_sql_is_reachable_but_not_executable_sql() {
        let conn = Connection::open_in_memory().expect("open");
        conn.execute_batch("CREATE TABLE t(a INT); INSERT INTO t VALUES (1);")
            .expect("建表");
        let sql = ExplainAnalyzer::optimized_sql(&conn, "SELECT a FROM t WHERE a > 0")
            .expect("EXPLAIN (SQL)");
        assert!(sql.to_uppercase().contains("SELECT"), "实际：{sql}");
        assert!(
            sql.contains("memory.main.t") || sql.contains("column0"),
            "内部名形态：{sql}"
        );
    }

    /// 「实」档：剖析文件 → 全局指标 + 带运行期事实的树；文件读完即删；关掉后同连接照常跑
    #[test]
    fn profile_query_returns_actual_facts_and_cleans_up() {
        let conn = Connection::open_in_memory().expect("open");
        conn.execute_batch(
            "CREATE TABLE t(a INTEGER, b VARCHAR);
             INSERT INTO t SELECT i, 'k' || (i % 10) FROM range(0, 1000) tbl(i);",
        )
        .expect("建表");

        let run =
            ExplainAnalyzer::profile_query(&conn, "SELECT a FROM t WHERE a > 500").expect("剖析");

        assert!(run.parse_error.is_none(), "实际情况：{:?}", run.parse_error);
        assert_eq!(run.statement, "SELECT a FROM t WHERE a > 500");
        assert!(run.value("query.total_time").is_some(), "全局块有总耗时");
        assert!(
            run.value("query.total_rows_scanned").is_some(),
            "全局块有扫描行数：{:?}",
            run.values.keys().collect::<Vec<_>>()
        );
        assert!(run.raw.contains("operator"), "原文是剖析 JSON 本体");

        let ms = run.total_ms().expect("总耗时毫秒");
        assert!(ms > 0.0, "总耗时应为正：{ms}");

        let root = run.root.as_ref().expect("剖析树");
        let mut scanned = None;
        root.walk(&mut |_, node| {
            if node.operator == "SEQ_SCAN" {
                scanned = node.actual.clone();
            }
        });
        let scanned = scanned.expect("扫描节点带运行期事实");
        assert_eq!(scanned.rows_scanned, Some(1000), "全表扫了 1000 行");

        // 树上的算子合计 ≠ 总耗时（并列时算子相加会超过），所以总耗时只认全局块
        assert!(run.total_ms().unwrap() < 60_000.0);

        // 剖析文件不残留：临时目录里不该再有本次的文件
        let leftover: Vec<_> = std::fs::read_dir(std::env::temp_dir())
            .expect("读临时目录")
            .filter_map(|entry| entry.ok())
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(&format!("rds_profile_{}_", std::process::id()))
            })
            .collect();
        assert!(leftover.is_empty(), "剖析文件必须读完即删：{leftover:?}");

        // 关闭后同连接还能正常跑普通查询（开关真的复位了）
        let mut stmt = conn.prepare("SELECT count(*) FROM t").expect("prepare");
        let mut rows = stmt.query([]).expect("query");
        let row = rows.next().expect("row").expect("some");
        assert_eq!(row.get::<usize, i64>(0).unwrap(), 1000);
    }

    /// 指标目录：实测 95 项、四列；`query.total_time` 的单位是 seconds
    #[test]
    fn metric_catalog_comes_from_the_engine() {
        let conn = Connection::open_in_memory().expect("open");
        let catalog = ExplainAnalyzer::metric_catalog(&conn);
        assert_eq!(catalog.len(), 95, "2.0.1 的指标目录是 95 项");
        let total = catalog
            .iter()
            .find(|metric| metric.name == "query.total_time")
            .expect("有 query.total_time");
        assert_eq!(total.type_name, "double");
        assert_eq!(total.unit, "seconds");
        assert_eq!(total.namespace(), "query");
        assert!(!total.description.is_empty());
    }
}
