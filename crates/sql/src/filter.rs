//! 下发源库的筛选改写（B14）
//!
//! 「下发源库」= 把本地筛选词翻译成一条 **WHERE 重查**：好处是能看见未抓取的行与最新数据，
//! 代价是重跑一次查询、并产生**新结果集**（原型 §5.5 的两档口径）。
//!
//! ## 生成的形状
//!
//! ```sql
//! SELECT * FROM (
//!   <原查询，去掉顶层 LIMIT>
//! ) AS rds_filtered
//! WHERE (CAST(col_a AS TEXT) LIKE '%词%' ESCAPE '!')
//!    OR (CAST(col_b AS TEXT) LIKE '%词%' ESCAPE '!')
//! ORDER BY <原查询的顶层 ORDER BY，若有>
//! ```
//!
//! ## 取舍（都写进测试盯住）
//!
//! - **包一层子查询**：筛选命中的是**结果集的列**（原查询的输出列），只有包起来才引用得到；
//! - **去掉 LIMIT**：留着的话“筛选”只在被截断的那几行里找，那就不叫下发了；去掉这件事要在
//!   界面上说明（返回 [`Rewrite::dropped_limit`]，场景 34）；
//! - **ORDER BY 提到外层**：子查询里的 ORDER BY 在外层**不保证顺序**，提到外层才是真的有序；
//! - **CAST 成字符串**再 `LIKE`：数字 / 日期列也要能按文本筛（与本地筛选同语义）；
//!   目标类型由调用方按方言给（MySQL 没有 `TEXT` 这个 CAST 目标，用 `CHAR`）；
//! - **`ESCAPE '!'`**：`%` / `_` 要能被当普通字符搜（用户输入的 `100%` 不该变成通配符），
//!   而转义符用 `!` 是为了避开 MySQL 字符串里反斜杠的语义（`'\\'` 在那边不是标准写法）。
//!
//! ## 排序下发（`rewrite_with_order`）
//!
//! 同一条路子：`SELECT * FROM (<原查询去掉顶层 LIMIT 与 ORDER BY>) AS rds_sorted
//! ORDER BY <列> [DESC]`。**不 CAST**：让源库按它自己的列类型排（数字列自然按数值，比我们
//! 猜类型靠谱）。原 ORDER BY 要去掉——用户点的那一列才是他要的顺序。
//!
//! ## 条件口径（`rewrite_with_where`）
//!
//! 「按条件重查」（筛选框的运行按钮）与「关键词下发」是**同一套拼装**，只有条件来源不同：
//!
//! - [`rewrite_with_where`]：条件文本原样进 `WHERE`（DBeaver 口径——它筛选条里的文本
//!   就是一条 WHERE 条件，`ResultSetFilterPanel.setCustomDataFilter()` `:618-648`）；
//! - [`rewrite_with_filter`]：关键词展开成「每列 `CAST(x AS TEXT) LIKE '%词%'`」。
//!
//! 顶层子句的定位走 sqlglot 的 **tokenizer**（与语法高亮同一个入口）：字符串字面量或注释里的
//! `limit` / `order by` 不算子句——词法扫描最容易错的正是这件事。

use sqlglot_rust::tokens::{TokenType, Tokenizer};

/// 改写结果（筛选下发与排序下发共用）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rewrite {
    /// 能直接发给源库的 SQL
    pub sql: String,
    /// 被去掉的 LIMIT 原文（`Some` 时界面要提示“将去掉 LIMIT”）
    pub dropped_limit: Option<String>,
}

/// 把「结果集的原查询 + 用户给出的 WHERE 条件」拼成一条重查语句
///
/// 与 [`rewrite_with_filter`] **同形**（包一层 `rds_filtered`、去掉顶层 `LIMIT`、
/// `ORDER BY` 提到外层），区别只在条件的来源：这里是**原样使用的 WHERE 条件文本**，
/// 不是把关键词展开成「每列 LIKE」。
///
/// 为什么要有这一版（对齐 DBeaver）：DBeaver 筛选条里的文本就是**一条 WHERE 条件**——
/// `setCustomDataFilter()` 把 `filtersText.getText()` 直接塞进
/// `DBDDataFilter.setWhere(condition)`（`ResultSetFilterPanel.java:618-648`），
/// 没有"关键词 → LIKE"这层翻译。本仓「运行」按钮走的是同一语义（重查替换当前结果集），
/// 因此也应当用这一版拼装，而不是各写一份 `select * from (...) as _q where ...`。
pub fn rewrite_with_where(original: &str, condition: &str) -> Result<Rewrite, String> {
    rewrite_with_where_order(original, condition, None)
}

/// 把「原查询 + WHERE 条件 + 可选自定义 ORDER BY」拼成一条重查语句
///
/// 与 [`rewrite_with_where`] 同形，多一个**自定义排序**：DBeaver 的筛选设置对话框
/// （`FilterSettingsDialog.Custom` 页签）就是 `whereText` + `orderText` 两个自由文本框，
/// 应用时 `setWhere` / `setOrder`（`FilterSettingsDialog.java:435/493-500`）。
/// `order_by` 给 `None` 或空白 = 沿用原查询的顶层 `ORDER BY`（原样搬到外层）；
/// 给了文本 = **替换**它——用户写的顺序才是他要的顺序，原 `ORDER BY` 不再叠一层。
///
/// `order_by` 文本按用户原文拼在后面（`ORDER BY <原文>`），本函数不解析它：
/// 这是「自定义排序」入口，语法由用户负责（与 DBeaver 的 orderText 同一口径）。
pub fn rewrite_with_where_order(
    original: &str,
    condition: &str,
    order_by: Option<&str>,
) -> Result<Rewrite, String> {
    let condition = condition.trim();
    if original.trim().is_empty() {
        return Err("没有可重查的查询".to_string());
    }
    if condition.is_empty() {
        return Err("筛选条件为空，没什么可重查的".to_string());
    }
    let custom_order = order_by.map(str::trim).filter(|order| !order.is_empty());

    let clauses = top_level_clauses(original);
    let body_end = clauses.body_end(original.len());
    let body = original[..body_end].trim_end();
    // 自定义排序给了就不搬原 ORDER BY（否则外层会出现两句 ORDER BY）
    let order_text = match custom_order {
        Some(order) => Some(format!("ORDER BY {order}")),
        None => clauses.order_text(original),
    };
    let dropped_limit = clauses.limit_text(original);

    let mut sql = format!("SELECT * FROM (\n{body}\n) AS rds_filtered\nWHERE {condition}");
    if let Some(order) = order_text {
        sql.push('\n');
        sql.push_str(&order);
    }

    Ok(Rewrite { sql, dropped_limit })
}

/// 分页窗口：一条查询的第 `[offset, offset+limit)` 行
///
/// 与 [`Rewrite`] 分开，因为续取要的比"一条能发的 SQL"多两样：
///
/// - `body`：原句在 `sql` 里的字节区间——驱动报的错位是相对**发出去的文本**的，
///   要还原成用户原句坐标就得知道原句落在哪（`engine::sql_service::unwrap_segment_error`）；
/// - `prefix` / `tail`：我们加的前后缀原文——驱动把出错点附近的原文贴进消息时要能摘掉。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PagedWindow {
    /// 真正发给驱动的文本
    pub sql: String,
    /// 原句（已裁首尾空白与尾分号）在 `sql` 里的字节区间
    pub body: std::ops::Range<usize>,
    /// 加在**前面**的原文
    pub prefix: &'static str,
    /// 加在**后面**的原文（单行：驱动回显被截断时也要能整段匹配）
    pub tail: String,
    /// 被提到外层的顶层 `ORDER BY` 原文（含 `ORDER BY`；`None` = 原句没有顶层排序）
    pub order: Option<String>,
}

/// 窗口包装的前缀
pub const WINDOW_PREFIX: &str = "SELECT * FROM (\n";
/// 窗口包装的子查询别名（MySQL 这类要求子查询有名字的方言用得上）
pub const WINDOW_ALIAS: &str = "rds_segment";

/// 把一条查询套成**分页窗口**：`SELECT * FROM (原句) AS rds_segment [ORDER BY …] LIMIT n OFFSET m`
///
/// ## 为什么必须外提 `ORDER BY`
///
/// 内层子查询的 `ORDER BY` 在标准层面**不被外层保留**——"第 3 页是哪 500 行"因此不成立
/// （同一句 SQL 两次执行可以给出不同的第 501 行）。所以这里把顶层 `ORDER BY` 从原句里
/// **摘出来放到外层**，让"取哪一段"和"怎么排"落在同一层：
///
/// ```sql
/// SELECT * FROM (
///   SELECT … FROM … WHERE …          -- 原句，已摘掉顶层 ORDER BY
/// ) AS rds_segment ORDER BY x LIMIT 500 OFFSET 1000
/// ```
///
/// ## 原句自带顶层 `LIMIT` 时**不套窗口**（返回 `None`）
///
/// 套窗口就得把用户的 `LIMIT` 摘掉（否则窗口套窗口），摘掉等于把"最多 10 行"放大成
/// "500 行"——这是**改结果集**，不是分页。正确做法是原句整取：它有界，代价本来就小，
/// 且顺序天然是用户写的那句。上层据此走"整取"分支。
///
/// 同理，`LIMIT` 不是简单数字（`LIMIT ALL` / `LIMIT 10, 20` / `FETCH FIRST`）时也返回
/// `None`——不猜语法，交给整取。
///
/// `limit == 0` 或空句返回 `None`（没有"第 0 行的窗口"这种取数）。
pub fn rewrite_as_window(original: &str, limit: usize, offset: usize) -> Option<PagedWindow> {
    if limit == 0 {
        return None;
    }
    let trimmed = original.trim().trim_end_matches(';').trim_end();
    if trimmed.is_empty() {
        return None;
    }

    let clauses = top_level_clauses(trimmed);
    // 用户自己限了行数：整取更忠实，也不存在"跨页顺序"问题（一页就取完）。
    if clauses.limit_at.is_some() {
        return None;
    }

    let body = trimmed[..clauses.body_end(trimmed.len())].trim_end();
    if body.is_empty() {
        return None;
    }

    let mut tail = String::from("\n) AS ");
    tail.push_str(WINDOW_ALIAS);
    let order = clauses.order_text(trimmed);
    if let Some(order) = &order {
        tail.push(' ');
        tail.push_str(order);
    }
    tail.push_str(&format!(" LIMIT {limit} OFFSET {offset}"));

    let prefix = WINDOW_PREFIX;
    let start = prefix.len();
    Some(PagedWindow {
        sql: format!("{prefix}{body}{tail}"),
        body: start..start + body.len(),
        prefix,
        tail,
        order,
    })
}

/// 顶层是否已有 `LIMIT`（续取据此判断"这条查询要不要套窗口"）
pub fn has_top_level_limit(sql: &str) -> bool {
    top_level_clauses(sql.trim().trim_end_matches(';').trim_end())
        .limit_at
        .is_some()
}

/// 顶层是否已有 `ORDER BY`（续取据此判断"要不要补一个稳定序"）
///
/// 只认**顶层**：子查询里的 `ORDER BY` 不影响外层行序，不能拿来当"已经有稳定序"。
pub fn has_top_level_order(sql: &str) -> bool {
    top_level_clauses(sql.trim().trim_end_matches(';').trim_end())
        .order_at
        .is_some()
}

/// 列级「按值筛选」下发：只对**一列**拼 `CAST(列 AS cast) LIKE '%值%' ESCAPE '!'`
///
/// 与 [`rewrite_with_filter`] 是同一套形状（包 `rds_filtered`、去顶层 LIMIT、ORDER BY 外提），
/// 差别只在条件收敛到一列——DBeaver 的「Filter by value」也是往 custom filter 里加一条
/// 单列条件再应用（`ResultSetFilter`），不是把整份结果在客户端滤一遍。
pub fn rewrite_with_column_filter(
    original: &str,
    column: &str,
    value: &str,
    cast_type: &str,
) -> Result<Rewrite, String> {
    if column.trim().is_empty() {
        return Err("没有可筛选的列".to_string());
    }
    rewrite_with_filter(original, &[column.trim().to_string()], value, cast_type)
}

/// 把「结果集的列 + 筛选词」拼成一条重查语句（关键词口径：每列 `LIKE '%词%'`）
///
/// `cast_type` 是 CAST 的目标类型（通常 `TEXT`；MySQL 用 `CHAR`）。
/// 拼装形状与 [`rewrite_with_where`] 一致（别名 / 去 LIMIT / ORDER BY 外提）；
/// 真正的差别只在条件生成：这里把**关键词**展开成「每列 LIKE」，那边原样使用条件文本。
pub fn rewrite_with_filter(
    original: &str,
    columns: &[String],
    needle: &str,
    cast_type: &str,
) -> Result<Rewrite, String> {
    let needle = needle.trim();
    if original.trim().is_empty() {
        return Err("没有可下发的查询".to_string());
    }
    if needle.is_empty() {
        return Err("筛选词为空，没什么可下发的".to_string());
    }
    if columns.is_empty() {
        return Err("这份结果没有列，无法拼下发条件".to_string());
    }

    let clauses = top_level_clauses(original);
    let body_end = clauses.body_end(original.len());
    let body = original[..body_end].trim_end();
    let order_text = clauses.order_text(original);
    let dropped_limit = clauses.limit_text(original);

    let pattern = like_literal(needle);
    let condition = columns
        .iter()
        .map(|column| {
            format!(
                "(CAST({} AS {}) LIKE {pattern} ESCAPE '!')",
                quote_ident(column),
                cast_type
            )
        })
        .collect::<Vec<_>>()
        .join(" OR ");

    let mut sql = format!("SELECT * FROM (\n{body}\n) AS rds_filtered\nWHERE {condition}");
    if let Some(order) = order_text {
        sql.push('\n');
        sql.push_str(&order);
    }

    Ok(Rewrite { sql, dropped_limit })
}

/// 排序下发：把「按某一列排序」拼成一条重查语句
///
/// 返回的 SQL 形状见模块文档；`column` 是**结果集的列名**（原查询的输出列），
/// `dropped_limit` 与筛选下发同口径（去掉的 LIMIT 要在界面上说明）。
pub fn rewrite_with_order(
    original: &str,
    column: &str,
    descending: bool,
) -> Result<Rewrite, String> {
    if original.trim().is_empty() {
        return Err("没有可下发的查询".to_string());
    }
    if column.trim().is_empty() {
        return Err("没有可排序的列".to_string());
    }

    let clauses = top_level_clauses(original);
    let body_end = clauses.body_end(original.len());
    let body = original[..body_end].trim_end();
    let dropped_limit = clauses.limit_text(original);

    let direction = if descending { " DESC" } else { "" };
    let sql = format!(
        "SELECT * FROM (\n{body}\n) AS rds_sorted\nORDER BY {}{direction}",
        quote_ident(column)
    );

    Ok(Rewrite { sql, dropped_limit })
}

/// 分组页的重查改写（对齐 DBeaver `SQLGroupingQueryGenerator.generateGroupingQuery`）
///
/// DBeaver 在「容器不是实体 + 方言支持子查询」时走包一层子查询的分支
/// （`SQLGroupingQueryGenerator.java:113-131`），再由 `:166-172` 追加 `GROUP BY`、
/// `:174-184` 追加 `HAVING`，形状是：
///
/// ```sql
/// SELECT <分组列…>, COUNT(*) as count FROM (
/// <原查询>
/// ) src
/// GROUP BY <分组列…>
/// [HAVING count > 1]
/// ```
///
/// 本仓的两处取舍（都写在测试里）：
/// - **`HAVING` 用 `COUNT(*) > 1`，不写列别名**：DBeaver 只在 `dialect.supportsAliasInHaving()`
///   为真时才用别名（`:177-183`），本层不知道目标方言；`COUNT(*) > 1` 在所有方言里都合法，
///   语义完全相同。
/// - **函数集固定 `COUNT(*)`**：DBeaver 的分组函数集可由用户编辑
///   （`GroupingColumnsContainer`），本仓这一页只有计数（`COUNT(*)`，与 D14 前本地分组
///   页「一列计数」同口径）。函数列别名按 DBeaver 的 `makeGroupFunctionAlias("COUNT(*)")` 规则取
///   ——去括号符号、转小写（`:189-222`）→ `count`。
///
/// 顶层 `LIMIT` / `ORDER BY` 与其它下发一致：`LIMIT` 必须去掉（否则分组只统计被截断的那几行）；
/// 顶层 `ORDER BY` 对分组结果没有意义（顺序由 `GROUP BY` 自己的语义决定），一并留在子查询外。
pub fn rewrite_with_grouping(
    original: &str,
    columns: &[String],
    duplicates_only: bool,
) -> Result<Rewrite, String> {
    if original.trim().is_empty() {
        return Err("没有可重查的查询".to_string());
    }
    if columns.is_empty() {
        return Err("没有分组列，无从分组".to_string());
    }

    let clauses = top_level_clauses(original);
    let body_end = clauses.body_end(original.len());
    let body = original[..body_end].trim_end();
    let dropped_limit = clauses.limit_text(original);

    // 分组键在 SELECT 列表与 GROUP BY 里出现两次，必须用同一份文本（引号口径一致）
    let keys = columns
        .iter()
        .map(|column| quote_ident(column))
        .collect::<Vec<_>>()
        .join(", ");

    let mut sql =
        format!("SELECT {keys}, COUNT(*) AS count\nFROM (\n{body}\n) AS src\nGROUP BY {keys}");
    if duplicates_only {
        sql.push_str("\nHAVING COUNT(*) > 1");
    }

    Ok(Rewrite { sql, dropped_limit })
}

/// 把「结果集的原查询」包成一条**计数**语句（结果区「统计行数」用）
///
/// ```sql
/// SELECT COUNT(*) FROM (
///   <原查询，去掉顶层 LIMIT 与 ORDER BY>
/// ) rds_count
/// ```
///
/// 口径与其它下发一致，但有两条必须写明的取舍：
///
/// - **去掉顶层 `LIMIT`**：否则数的是被上限截断的那几行，用户问「一共多少行」得到的却是
///   `1,000` 这种上限值——比不数更糟（错得像个真值）。被去掉的原文照旧回给界面提示；
/// - **去掉顶层 `ORDER BY`**：排序对计数没有意义，留着只是让源库白排一遍全表。
///
/// 别名用**裸的** `rds_count`（不带 `AS`）：Oracle 不接受给子查询加 `AS` 别名，而裸别名在
/// MySQL / PG / DuckDB / SQLite / Oracle 五边都合法。既有 `rds_filtered` 用 `AS` 是因为它
/// 只走 `LIKE` 下发，这里多改一处就少一个方言坑。
pub fn rewrite_as_count(original: &str) -> Result<Rewrite, String> {
    if original.trim().is_empty() {
        return Err("没有可计数的查询".to_string());
    }
    let clauses = top_level_clauses(original);
    let body_end = clauses.body_end(original.len());
    let body = original[..body_end].trim_end();
    if body.trim().is_empty() {
        return Err("没有可计数的查询".to_string());
    }
    let dropped_limit = clauses.limit_text(original);
    let sql = format!("SELECT COUNT(*) FROM (\n{body}\n) rds_count");
    Ok(Rewrite { sql, dropped_limit })
}

/// 顶层（括号外）子句的位置
struct TopLevelClauses {
    /// 顶层 ORDER BY 起点（字节）
    order_at: Option<usize>,
    /// 顶层 LIMIT 起点（字节）
    limit_at: Option<usize>,
}

impl TopLevelClauses {
    /// 子查询正文的结束位置（ORDER BY / LIMIT 之前）
    fn body_end(&self, sql_len: usize) -> usize {
        [self.order_at, self.limit_at]
            .into_iter()
            .flatten()
            .min()
            .unwrap_or(sql_len)
    }

    /// 顶层 ORDER BY 的原文（原样搬到外层）
    fn order_text(&self, sql: &str) -> Option<String> {
        let start = self.order_at?;
        let end = self
            .limit_at
            .filter(|limit| *limit > start)
            .unwrap_or(sql.len());
        let text = sql[start..end].trim();
        (!text.is_empty()).then(|| text.to_string())
    }

    /// 被去掉的 LIMIT 原文
    fn limit_text(&self, sql: &str) -> Option<String> {
        let start = self.limit_at?;
        let text = sql[start..].trim();
        (!text.is_empty()).then(|| text.to_string())
    }
}

/// 扫一遍 token，只认**括号外**的 `ORDER BY` 与 `LIMIT`
fn top_level_clauses(sql: &str) -> TopLevelClauses {
    let mut depth = 0usize;
    let mut order_at = None;
    let mut limit_at = None;
    let mut pending_order: Option<usize> = None;

    let tokens = match Tokenizer::new(sql).tokenize() {
        Ok(tokens) => tokens,
        // 词法都扫不动（截断的 SQL 之类）：当作没有顶层子句，让包一层那步自己去面对
        Err(_) => {
            return TopLevelClauses {
                order_at: None,
                limit_at: None,
            };
        }
    };

    for token in &tokens {
        if matches!(
            token.token_type,
            TokenType::Whitespace
                | TokenType::Eof
                | TokenType::LineComment
                | TokenType::BlockComment
        ) {
            continue;
        }
        let value = token.value.as_str();
        match value {
            "(" | "[" => {
                depth += 1;
                continue;
            }
            ")" | "]" => {
                depth = depth.saturating_sub(1);
                continue;
            }
            _ => {}
        }
        if depth > 0 {
            continue;
        }
        let at = byte_offset_of(sql, token.position);
        match value.to_ascii_uppercase().as_str() {
            "ORDER" => pending_order = Some(at),
            // `ORDER` 后面紧跟的不是 `BY`（比如 `ORDER` 当列名）时不算子句
            "BY" => {
                if let Some(start) = pending_order.take() {
                    order_at = order_at.or(Some(start));
                }
            }
            "LIMIT" => limit_at = limit_at.or(Some(at)),
            _ => pending_order = None,
        }
    }

    TopLevelClauses { order_at, limit_at }
}

/// tokenizer 给的是**字符**位置，这里换算成字节偏移（视图层的切片按字节走）
fn byte_offset_of(sql: &str, char_index: usize) -> usize {
    sql.char_indices()
        .nth(char_index)
        .map(|(byte, _)| byte)
        .unwrap_or(sql.len())
}

/// LIKE 的模式串：`%词%`，并把词里的 `!` `%` `_` 转义（配合 `ESCAPE '!'`）
fn like_literal(needle: &str) -> String {
    let mut escaped = String::with_capacity(needle.len() + 2);
    escaped.push('%');
    for ch in needle.chars() {
        match ch {
            '!' | '%' | '_' => {
                escaped.push('!');
                escaped.push(ch);
            }
            // SQL 字符串里的单引号双写
            '\'' => escaped.push_str("''"),
            ch => escaped.push(ch),
        }
    }
    escaped.push('%');
    format!("'{escaped}'")
}

/// 标识符：简单名字原样，其余用双引号包裹（与导出那边的口径一致）
fn quote_ident(name: &str) -> String {
    let simple = !name.is_empty()
        && name.chars().enumerate().all(|(ix, ch)| {
            ch == '_' || (ch.is_ascii_alphanumeric() && !(ix == 0 && ch.is_ascii_digit()))
        });
    if simple {
        name.to_string()
    } else {
        format!("\"{}\"", name.replace('"', "\"\""))
    }
}

#[cfg(test)]
mod tests {
    use super::{
        has_top_level_limit, has_top_level_order, rewrite_as_count, rewrite_as_window,
        rewrite_with_filter, rewrite_with_grouping, rewrite_with_order, rewrite_with_where,
        rewrite_with_where_order, top_level_clauses,
    };

    fn columns() -> Vec<String> {
        vec!["id".to_string(), "name".to_string()]
    }

    #[test]
    fn count_wraps_the_body_and_drops_limit_and_order_by() {
        let rewritten =
            rewrite_as_count("SELECT * FROM orders ORDER BY id LIMIT 100").expect("能改写");
        assert_eq!(
            rewritten.sql,
            "SELECT COUNT(*) FROM (\nSELECT * FROM orders\n) rds_count",
            "{}",
            rewritten.sql
        );
        assert_eq!(rewritten.dropped_limit.as_deref(), Some("LIMIT 100"));
    }

    #[test]
    fn count_refuses_an_empty_query() {
        assert!(rewrite_as_count("   ").is_err());
    }

    #[test]
    fn top_level_order_is_seen_only_at_the_outer_layer() {
        assert!(has_top_level_order("SELECT * FROM t ORDER BY ALL"));
        assert!(
            has_top_level_order("SELECT * FROM t ORDER BY 1 DESC;"),
            "尾分号不该影响判断"
        );
        assert!(
            !has_top_level_order("SELECT * FROM (SELECT * FROM t ORDER BY id) x"),
            "子查询里的排序不构成外层稳定序"
        );
        assert!(!has_top_level_order("SELECT * FROM t"));
        // `ORDER` 当普通标识符时不算子句
        assert!(!has_top_level_order("SELECT order FROM t"));
    }

    #[test]
    fn count_keeps_a_limit_that_is_inside_a_subquery() {
        // 括号里的 LIMIT 是原查询自己的一部分：只去顶层的那个，里面的原样留着
        let rewritten =
            rewrite_as_count("SELECT * FROM (SELECT * FROM t LIMIT 10) x LIMIT 5").expect("能改写");
        assert_eq!(rewritten.dropped_limit.as_deref(), Some("LIMIT 5"));
        assert!(
            rewritten.sql.contains("SELECT * FROM t LIMIT 10"),
            "内层 LIMIT 不该被动：{}",
            rewritten.sql
        );
    }

    #[test]
    fn a_plain_query_gets_a_wrapped_where() {
        let rewritten =
            rewrite_with_filter("SELECT * FROM orders", &columns(), "ab", "TEXT").expect("能改写");
        assert_eq!(
            rewritten.sql,
            "SELECT * FROM (\nSELECT * FROM orders\n) AS rds_filtered\n\
             WHERE (CAST(id AS TEXT) LIKE '%ab%' ESCAPE '!') OR (CAST(name AS TEXT) LIKE '%ab%' ESCAPE '!')"
        );
        assert_eq!(rewritten.dropped_limit, None);
    }

    #[test]
    fn order_by_moves_outside_the_subquery() {
        // 子查询里的 ORDER BY 在外层不保证顺序：要搬到外面（场景 34）
        let rewritten = rewrite_with_filter(
            "SELECT * FROM t ORDER BY created_at DESC",
            &columns(),
            "x",
            "TEXT",
        )
        .expect("能改写");
        assert!(
            rewritten
                .sql
                .starts_with("SELECT * FROM (\nSELECT * FROM t\n) AS rds_filtered"),
            "{}",
            rewritten.sql
        );
        assert!(
            rewritten.sql.ends_with("ORDER BY created_at DESC"),
            "ORDER BY 要提到外层：{}",
            rewritten.sql
        );
        assert_eq!(
            rewritten.sql.matches("ORDER BY").count(),
            1,
            "子查询里不该再留一份：{}",
            rewritten.sql
        );
    }

    #[test]
    fn limit_is_dropped_and_reported() {
        let rewritten =
            rewrite_with_filter("SELECT * FROM t LIMIT 10 OFFSET 5", &columns(), "x", "TEXT")
                .expect("能改写");
        assert!(
            !rewritten.sql.contains("LIMIT"),
            "去掉 LIMIT 才叫下发：{}",
            rewritten.sql
        );
        assert_eq!(
            rewritten.dropped_limit.as_deref(),
            Some("LIMIT 10 OFFSET 5")
        );
    }

    #[test]
    fn comments_and_strings_do_not_look_like_clauses() {
        // 字符串与注释里的 limit / order by 不是子句（词法扫描最容易错的地方）
        let sql = "SELECT 'limit 5' AS a, 1 AS b /* order by x */ FROM t";
        let rewritten = rewrite_with_filter(sql, &columns(), "x", "TEXT").expect("能改写");
        assert_eq!(rewritten.dropped_limit, None, "{}", rewritten.sql);
        assert!(rewritten.sql.contains("'limit 5'"), "{}", rewritten.sql);

        let sql = "SELECT * FROM t -- order by id\nWHERE a = 1";
        let clauses = top_level_clauses(sql);
        assert!(clauses.order_at.is_none(), "行注释里的不算");
    }

    #[test]
    fn grouping_and_subqueries_are_not_confused_with_clauses() {
        // 子查询里的 ORDER BY / LIMIT 属于内层，不能搬到外层
        let sql = "SELECT * FROM (SELECT * FROM t LIMIT 3) AS inner_q";
        let rewritten = rewrite_with_filter(sql, &columns(), "x", "TEXT").expect("能改写");
        assert!(
            rewritten.sql.contains("LIMIT 3"),
            "内层的 LIMIT 要留着（它属于子查询）：{}",
            rewritten.sql
        );
        assert_eq!(rewritten.dropped_limit, None);
    }

    #[test]
    fn the_needle_is_escaped_for_like() {
        let rewritten =
            rewrite_with_filter("SELECT * FROM t", &["a%b".to_string()], "100%_!", "TEXT")
                .expect("能改写");
        assert!(
            rewritten.sql.contains("LIKE '%100!%!_!!%' ESCAPE '!'"),
            "`%` `_` `!` 都要转义：{}",
            rewritten.sql
        );
        assert!(
            rewritten.sql.contains("CAST(\"a%b\" AS TEXT)"),
            "特殊列名要引号：{}",
            rewritten.sql
        );
    }

    #[test]
    fn single_quotes_in_the_needle_do_not_break_the_string() {
        let rewritten =
            rewrite_with_filter("SELECT * FROM t", &columns(), "o'brien", "TEXT").expect("能改写");
        assert!(
            rewritten.sql.contains("LIKE '%o''brien%'"),
            "单引号要双写：{}",
            rewritten.sql
        );
    }

    #[test]
    fn ordering_replaces_the_original_order_by() {
        // 用户点的那一列才是他要的顺序：原 ORDER BY 不留
        let rewritten = rewrite_with_order("SELECT n, tag FROM t ORDER BY n LIMIT 5", "tag", true)
            .expect("能改写");
        assert!(
            rewritten.sql.contains("ORDER BY tag DESC"),
            "按点的列降序：{}",
            rewritten.sql
        );
        assert_eq!(
            rewritten.sql.matches("ORDER BY").count(),
            1,
            "原 ORDER BY 要替换掉，不是叠一层：{}",
            rewritten.sql
        );
        assert!(!rewritten.sql.contains("LIMIT"), "{}", rewritten.sql);
        assert_eq!(rewritten.dropped_limit.as_deref(), Some("LIMIT 5"));
    }

    #[test]
    fn ordering_works_without_an_existing_order_by() {
        let rewritten = rewrite_with_order("SELECT n FROM t", "n", false).expect("能改写");
        assert!(
            rewritten.sql.ends_with("ORDER BY n"),
            "升序不带 DESC：{}",
            rewritten.sql
        );
        assert_eq!(rewritten.dropped_limit, None);
    }

    #[test]
    fn ordering_quotes_awkward_columns() {
        let rewritten = rewrite_with_order("SELECT 1 AS x", "weird name", false).expect("能改写");
        assert!(
            rewritten.sql.ends_with("ORDER BY \"weird name\""),
            "{}",
            rewritten.sql
        );
    }

    #[test]
    fn a_grouping_query_wraps_the_source_and_counts() {
        // 对齐 `SQLGroupingQueryGenerator.java:113-131` + `:166-172`
        let rewritten = rewrite_with_grouping(
            "SELECT id, tag FROM t",
            &["tag".to_string(), "id".to_string()],
            false,
        )
        .expect("能改写");
        assert_eq!(
            rewritten.sql,
            "SELECT tag, id, COUNT(*) AS count\nFROM (\nSELECT id, tag FROM t\n) AS src\n\
             GROUP BY tag, id"
        );
        assert_eq!(rewritten.dropped_limit, None);
    }

    #[test]
    fn grouping_duplicates_only_adds_the_having() {
        // `:174-184`：仅重复 = `HAVING … > 1`；本仓用 `COUNT(*)`（方言无关，见函数注释）
        let rewritten =
            rewrite_with_grouping("SELECT * FROM t", &["tag".to_string()], true).expect("能改写");
        assert!(
            rewritten.sql.ends_with("GROUP BY tag\nHAVING COUNT(*) > 1"),
            "{}",
            rewritten.sql
        );
        let plain =
            rewrite_with_grouping("SELECT * FROM t", &["tag".to_string()], false).expect("能改写");
        assert!(
            !plain.sql.contains("HAVING"),
            "不带仅重复时不该有 HAVING：{}",
            plain.sql
        );
    }

    #[test]
    fn grouping_drops_the_top_level_limit_and_order_by() {
        let rewritten = rewrite_with_grouping(
            "SELECT * FROM t ORDER BY created_at DESC LIMIT 20",
            &["tag".to_string()],
            false,
        )
        .expect("能改写");
        assert!(
            !rewritten.sql.contains("LIMIT"),
            "分组不能只统计被截断的行：{}",
            rewritten.sql
        );
        assert!(
            !rewritten.sql.contains("ORDER BY"),
            "分组顺序由 GROUP BY 语义决定，原 ORDER BY 不搬进来：{}",
            rewritten.sql
        );
        assert_eq!(rewritten.dropped_limit.as_deref(), Some("LIMIT 20"));
    }

    #[test]
    fn grouping_quotes_awkward_columns_and_refuses_empty_inputs() {
        let rewritten =
            rewrite_with_grouping("SELECT 1 AS x", &["weird name".to_string()], false)
                .expect("能改写");
        assert!(
            rewritten
                .sql
                .starts_with("SELECT \"weird name\", COUNT(*) AS count"),
            "{}",
            rewritten.sql
        );
        assert!(
            rewritten.sql.ends_with("GROUP BY \"weird name\""),
            "SELECT 与 GROUP BY 要同一份引号口径：{}",
            rewritten.sql
        );

        assert!(rewrite_with_grouping("", &["a".to_string()], false).is_err());
        assert!(rewrite_with_grouping("SELECT 1", &[], false).is_err());
    }

    #[test]
    fn empty_inputs_are_refused_with_a_reason() {
        assert!(rewrite_with_filter("", &columns(), "x", "TEXT").is_err());
        assert!(rewrite_with_filter("SELECT 1", &columns(), "   ", "TEXT").is_err());
        assert!(rewrite_with_filter("SELECT 1", &[], "x", "TEXT").is_err());
    }

    #[test]
    fn a_where_condition_is_used_verbatim() {
        // 「按条件重查」：条件原样进 WHERE，不做关键词展开（DBeaver 口径）
        let rewritten = rewrite_with_where("SELECT * FROM orders", "price > 10 and name like 'A%'")
            .expect("能改写");
        assert_eq!(
            rewritten.sql,
            "SELECT * FROM (\nSELECT * FROM orders\n) AS rds_filtered\n\
             WHERE price > 10 and name like 'A%'"
        );
        assert_eq!(rewritten.dropped_limit, None);
    }

    #[test]
    fn where_rewrite_drops_limit_and_hoists_order_by() {
        // 与关键词下发同形：LIMIT 要去掉（否则"筛选"只在被截断的行里找），ORDER BY 提到外层
        let rewritten = rewrite_with_where(
            "SELECT * FROM t ORDER BY created_at DESC LIMIT 10",
            "id > 5",
        )
        .expect("能改写");
        assert!(!rewritten.sql.contains("LIMIT"), "{}", rewritten.sql);
        assert!(
            rewritten.sql.ends_with("ORDER BY created_at DESC"),
            "ORDER BY 要提到外层：{}",
            rewritten.sql
        );
        assert_eq!(rewritten.dropped_limit.as_deref(), Some("LIMIT 10"));
    }

    #[test]
    fn empty_where_condition_is_refused() {
        assert!(rewrite_with_where("", "id > 1").is_err());
        assert!(rewrite_with_where("SELECT 1", "   ").is_err());
    }

    #[test]
    fn a_custom_order_by_replaces_the_original_one() {
        // 筛选设置里的「自定义排序」：用户写的顺序才是他要的顺序，原 ORDER BY 不叠一层
        let rewritten = rewrite_with_where_order(
            "SELECT * FROM t ORDER BY id LIMIT 5",
            "price > 10",
            Some("name DESC, id"),
        )
        .expect("能改写");
        assert_eq!(
            rewritten.sql,
            "SELECT * FROM (\nSELECT * FROM t\n) AS rds_filtered\n\
             WHERE price > 10\nORDER BY name DESC, id"
        );
        assert_eq!(
            rewritten.sql.matches("ORDER BY").count(),
            1,
            "只能有一句 ORDER BY：{}",
            rewritten.sql
        );
        assert_eq!(rewritten.dropped_limit.as_deref(), Some("LIMIT 5"));
    }

    #[test]
    fn a_blank_custom_order_falls_back_to_the_original_order_by() {
        for order in [None, Some(""), Some("   ")] {
            let rewritten =
                rewrite_with_where_order("SELECT * FROM t ORDER BY id", "id > 1", order)
                    .expect("能改写");
            assert!(
                rewritten.sql.ends_with("ORDER BY id"),
                "空白自定义排序要沿用原 ORDER BY：{}",
                rewritten.sql
            );
        }
    }

    #[test]
    fn where_and_filter_paths_agree_on_the_wrapping_shape() {
        // 两条路只差条件生成：别名 / 子查询 / 去 LIMIT 都要一致
        let by_where = rewrite_with_where("SELECT * FROM t LIMIT 3", "id = 1").expect("能改写");
        let by_filter = rewrite_with_filter("SELECT * FROM t LIMIT 3", &columns(), "x", "TEXT")
            .expect("能改写");
        assert_eq!(by_where.dropped_limit, by_filter.dropped_limit);
        assert!(
            by_where
                .sql
                .starts_with("SELECT * FROM (\nSELECT * FROM t\n) AS rds_filtered")
        );
        assert!(
            by_filter
                .sql
                .starts_with("SELECT * FROM (\nSELECT * FROM t\n) AS rds_filtered")
        );
        assert!(by_where.sql.contains("WHERE id = 1"), "{}", by_where.sql);
        assert!(!by_filter.sql.contains("WHERE id = 1"), "{}", by_filter.sql);
    }

    /// 【K3】分页窗口：顶层 `ORDER BY` 提到外层，原句自带 `LIMIT` 时不套窗口。
    #[test]
    fn window_hoists_order_and_refuses_a_user_limit() {
        let window =
            rewrite_as_window(" SELECT n FROM t ORDER BY n DESC ; ", 500, 1000).expect("能套窗口");
        assert_eq!(
            window.sql,
            "SELECT * FROM (\nSELECT n FROM t\n) AS rds_segment \
             ORDER BY n DESC LIMIT 500 OFFSET 1000",
            "ORDER BY 必须在外层，与 LIMIT 同一行（驱动回显被截断时也要能整段匹配）"
        );
        assert_eq!(window.order.as_deref(), Some("ORDER BY n DESC"));
        assert_eq!(
            &window.sql[window.body.clone()],
            "SELECT n FROM t",
            "body 必须正好圈住原句，续取报错才能还原坐标"
        );

        // 原句自带顶层 LIMIT：不套窗口（削掉它等于放大结果集）
        assert!(rewrite_as_window("SELECT n FROM t LIMIT 10", 500, 0).is_none());
        assert!(has_top_level_limit("SELECT n FROM t LIMIT 10"));
        // 括号内的 LIMIT 不是顶层
        assert!(!has_top_level_limit("SELECT * FROM (SELECT n FROM t LIMIT 3) x"));
        assert!(!has_top_level_limit("SELECT n FROM t ORDER BY n"));

        // 没有"第 0 行起的 0 行"这种窗口
        assert!(rewrite_as_window("SELECT 1", 0, 0).is_none());
    }
}
