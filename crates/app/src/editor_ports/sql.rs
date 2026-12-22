// 责任: `SqlGateway` 的生产实现——把引擎的 SQL 执行（`engine::services::sql_service`）翻译成编辑器契约的 `TableData`。
//
// 为什么这里要自己开一个 tokio runtime：`SqlGateway::query` 是**同步**接口（`ConnectionExecutor`
// 在 `run` 的 future 里同步调用它），而引擎的 `SqlService::execute` 是 async。用 `Runtime::spawn`
// 把任务丢到本网关独有的 2 线程 runtime（与旧 `EngineQueryRunner` 同手法：worker_threads=2、
// 线程名 `rds-editor-sql-rt`），调用线程用 std channel 等结果——**不 `block_on`**，因为调用线程
// 本身可能就在另一个 tokio runtime 里（在那个 runtime 里 `block_on` 会 panic）。
//
// 已知缺口（写进头注释，不假装）：
//   - `TableData` 只有 列 / 行 / 截断 三项；表之外的两项执行事实（C6e：写语句影响行数 / 审计徽标）
//     由 [`SqlGateway::query_with_meta`] 随表一起带回（落在回执的 `ExecMeta` 上），不往 `TableData`
//     上偷偷加字段；引擎返回的 `total_rows` 仍无承载位；
//   - 不设 `schema` 上下文（`SqlExecuteOptions::schema = None`）：绑定 schema 的口径在 A 类
//     `EditorShared` 落地后再接，否则这里只能猜；
//   - DML 确认（`dml_confirmed`）恒 `false`：引擎会兜底拒绝写生产库 —— 这正是当前期望的行为，
//     确认弹窗接线属于后续 UI 工作；
//   - `cancel` 走 `ConnectionManager::cancel_query`，引擎不支持取消的驱动照旧返回 `false`。
//
// 测试：`table()` / `outcome()` 投影是纯函数（用 `SqlExecuteResult` 直接断言）；`query` 走真引擎，
// 只在集成环境里验（本套不连真库）。

use std::sync::mpsc;

use editor_model::contract::ContractError;
use editor_model::result::{CellValue, Column, SpillRef, TableData};
use editor_model::contract::exec::FetchDirective;
use editor_services::sql::executor::{QueryOutcome, SqlGateway};
use engine::services::sql_service::{SqlExecuteOptions, SqlExecuteResult, SqlService};
use shared::models::{QueryPayload, QueryResult, Value};

pub struct WorkbenchSqlGateway {
    runtime: tokio::runtime::Runtime,
}

/// 事务三连（M7-2 写回提交用）
#[derive(Clone, Copy)]
enum TxStep {
    Begin,
    Commit,
    Rollback,
}

impl WorkbenchSqlGateway {
    /// 建一条专用 runtime（失败 = 没有执行通道，调用方据此在启动日志里写清楚）
    pub fn new() -> Result<Self, ContractError> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .thread_name("rds-editor-sql-rt")
            .build()
            .map_err(|error| ContractError::new(format!("执行通道建不起来：{error}")))?;
        Ok(Self { runtime })
    }

    /// 事务三连：与 [`SqlGateway::query`] 同一条 spawn + recv 通道，engine 侧换事务入口。
    ///
    /// 为什么要走引擎的 `begin/commit/rollback_transaction` 而不是拼 `BEGIN;` 文本：
    /// 引擎这边事务是**连接上的活动句柄**（`ConnectionManager` 的 `transactions`），
    /// 事务内的语句自动走这个句柄；拼文本的话失败后没有可靠的回滚入口。
    ///
    /// K11c：`owner` 非空（写回带文档归属）→ 走**会话事务**入口，事务开在会话那条连接上、
    /// 记在 `s:<文档>` 名下——否则写回会开在共享连接的 `c:<conn>` 上，而执行侧按会话键
    /// 查不到事务，整批语句就跑在事务之外，`commit` 只是提交了个空事务。
    fn tx(&self, conn_id: &str, owner: &str, step: TxStep) -> Result<(), ContractError> {
        let conn = conn_id.to_string();
        let owner = owner.to_string();
        let (sender, receiver) = mpsc::channel();
        self.runtime.spawn(async move {
            let manager = engine::connection_manager::get_connection_manager().clone();
            let service = SqlService::new(manager);
            let outcome = if owner.is_empty() {
                match step {
                    TxStep::Begin => service.begin_transaction(Some(conn)).await,
                    TxStep::Commit => service.commit_transaction(Some(conn)).await,
                    TxStep::Rollback => service.rollback_transaction(Some(conn)).await,
                }
            } else {
                match step {
                    TxStep::Begin => service.begin_session_transaction(Some(conn), &owner).await,
                    TxStep::Commit => service.commit_session_transaction(Some(conn), &owner).await,
                    TxStep::Rollback => {
                        service.rollback_session_transaction(Some(conn), &owner).await
                    }
                }
            };
            let _ = sender.send(outcome.map(|_| ()).map_err(|error| error.to_string()));
        });
        match receiver.recv() {
            Ok(Ok(())) => Ok(()),
            Ok(Err(reason)) => Err(ContractError::new(reason)),
            Err(_) => Err(ContractError::new("执行通道没有返回（后台任务被丢弃）")),
        }
    }
}

impl SqlGateway for WorkbenchSqlGateway {
    fn query(&self, conn_id: &str, sql: &str) -> Result<TableData, ContractError> {
        self.query_with_meta(conn_id, sql).map(|executed| executed.table)
    }

    /// 带**取数指令**的一次执行（刀 1b）：`after_row` / `all` 直通引擎
    /// `SqlExecuteOptions`——跳行在引擎侧落成 `LIMIT/OFFSET` 窗口，取全部落成 `cap=None`。
    /// 缺省指令与 [`Self::query_with_meta`] 完全同一条路（首屏一页 / 设置勾了「取全部」）。
    fn query_directed(
        &self,
        conn_id: &str,
        sql: &str,
        fetch: FetchDirective,
        owner: &str,
    ) -> Result<QueryOutcome, ContractError> {
        self.spawn_engine(conn_id, sql, fetch, owner, None, None)
    }

    /// 带 **schema 绑定**的一次执行（T2c-1）：`schema` 直通 `SqlExecuteOptions::schema`，
    /// 由引擎在同一连接上、执行用户语句前应用方言映射（PG `SET search_path` /
    /// MySQL `USE` / DuckDB `USE`；SQLite 无此概念）。`None` = 连接默认（从前绑过才恢复）。
    ///
    /// 为什么不由这里先发一条 `SET`：那条语句会被环境策略（只读档）拦下，
    /// 而"选 schema"与读写无关；引擎这条管道不进历史、不记缓存、不受策略门控。
    fn query_in_schema(
        &self,
        conn_id: &str,
        sql: &str,
        fetch: FetchDirective,
        owner: &str,
        schema: Option<&str>,
    ) -> Result<QueryOutcome, ContractError> {
        self.spawn_engine(conn_id, sql, fetch, owner, schema.map(str::to_string), None)
    }

    /// 一次执行把表与两项伴随事实一起带回（C6e）：影响行数取 `QueryResult::affected_rows`
    /// （驱动没报就是 `None`，界面不编 0），审计徽标取引擎 `AuditMark::badge()` 的成品文案。
    fn query_with_meta(&self, conn_id: &str, sql: &str) -> Result<QueryOutcome, ContractError> {
        let (sender, receiver) = mpsc::channel();
        let conn = conn_id.to_string();
        let code = sql.to_string();
        // `spawn` 而不是 `block_on`：调用线程可能已经在别的 runtime 里
        self.runtime.spawn(async move {
            let outcome =
                run_engine(conn, code, FetchDirective::default(), String::new(), None, None).await;
            let _ = sender.send(outcome);
        });
        receiver
            .recv()
            .map_err(|_| ContractError::new("执行通道没有返回（后台任务被丢弃）"))?
    }

    fn cancel(&self, conn_id: &str) -> bool {
        let manager = engine::connection_manager::get_connection_manager().clone();
        let conn = conn_id.to_string();
        let (sender, receiver) = mpsc::channel();
        self.runtime.spawn(async move {
            let cancelled = manager.cancel_query(&conn).await;
            let _ = sender.send(cancelled);
        });
        // 引擎侧改成「返回被取消的请求数」（main 侧单连接可并发多条）；接缝只要
        // "有没有受理"这一位，因此 0 → 没取消到任何在跑的请求，如实回 false
        receiver.recv().unwrap_or(0) > 0
    }

    fn begin(&self, conn_id: &str, owner: &str) -> Result<(), ContractError> {
        self.tx(conn_id, owner, TxStep::Begin)
    }

    fn commit(&self, conn_id: &str, owner: &str) -> Result<(), ContractError> {
        self.tx(conn_id, owner, TxStep::Commit)
    }

    fn rollback(&self, conn_id: &str, owner: &str) -> Result<(), ContractError> {
        self.tx(conn_id, owner, TxStep::Rollback)
    }

    /// 在**已开的事务**里执行一条带参数的语句（K8a / K8b-2：写回的值走绑定，不进 SQL 文本）
    ///
    /// 为什么不复用 `query_in_schema`：那条路只收整段文本，把值拼进文本正是本刀要消掉的
    /// 三处失真（字符串 `"true"` 被写成布尔、字符串 `"123"` 与数字混淆、MySQL 把 `\`
    /// 当转义符）。这里把值原样交给引擎的事务通道，占位符由驱动按自己连的库翻译
    /// （PG `$1/$2`，MySQL / SQLite / DuckDB `?`）。
    ///
    /// 值类型是面板的 `CellValue`（K8b-2 起，生成侧也用它）：只在这一层折成引擎的 `Value`，
    /// 两者变体一一对应，`Bytes` 取内联内容（超限没收内容的写回不了，见 `cell_to_value`）。
    fn execute_bound(
        &self,
        conn_id: &str,
        sql: &str,
        params: Vec<CellValue>,
        owner: &str,
    ) -> Result<QueryOutcome, ContractError> {
        let (sender, receiver) = mpsc::channel();
        let conn = conn_id.to_string();
        let code = sql.to_string();
        let owner = owner.to_string();
        let params: Vec<Value> = params.into_iter().map(cell_to_value).collect();
        self.runtime.spawn(async move {
            let manager = engine::connection_manager::get_connection_manager().clone();
            let service = SqlService::new(manager);
            let outcome = match service
                .execute_in_transaction_with_params(Some(conn), &owner, &code, params)
                .await
            {
                Ok(result) => {
                    // DML 没有结果列：表是空的，影响行数照报（驱动没报就是 `None`，不编 0）
                    let affected_rows = result.affected_rows;
                    table(result, false).map(|table| QueryOutcome {
                        table,
                        affected_rows,
                        audit: None,
                        spill: None,
                    })
                }
                Err(error) => Err(ContractError::new(error.to_string())),
            };
            let _ = sender.send(outcome);
        });
        receiver
            .recv()
            .map_err(|_| ContractError::new("执行通道没有返回（后台任务被丢弃）"))?
    }
}

impl WorkbenchSqlGateway {
    /// 把一次执行搬进本端口的 runtime，等结果回传（`spawn` + `recv` 是既有手法：
    /// 调用线程可能已经在别的 runtime 里，`block_on` 会炸）
    fn spawn_engine(
        &self,
        conn_id: &str,
        sql: &str,
        fetch: FetchDirective,
        owner: &str,
        schema: Option<String>,
        params: Option<Vec<Value>>,
    ) -> Result<QueryOutcome, ContractError> {
        let (sender, receiver) = mpsc::channel();
        let conn = conn_id.to_string();
        let code = sql.to_string();
        let owner = owner.to_string();
        self.runtime.spawn(async move {
            let outcome = run_engine(conn, code, fetch, owner, schema, params).await;
            let _ = sender.send(outcome);
        });
        receiver
            .recv()
            .map_err(|_| ContractError::new("执行通道没有返回（后台任务被丢弃）"))?
    }
}

/// 真执行：引擎一侧的 async 入口（刀 1b 起带取数指令；K5 起带结果主人；T2c-1 起带 schema）
async fn run_engine(
    conn: String,
    sql: String,
    fetch: FetchDirective,
    owner: String,
    schema: Option<String>,
    params: Option<Vec<Value>>,
) -> Result<QueryOutcome, ContractError> {
    let manager = engine::connection_manager::get_connection_manager().clone();
    let service = SqlService::new(manager);
    let mut executed = service
        .execute(
            Some(conn),
            &sql,
            SqlExecuteOptions {
                // 历史由执行路径记（这里不知道通道 / 血缘），本桥不重复写
                record_history: false,
                // 「直接获取所有结果集」（`result_panel.fetch_all`）：读设置镜像，
                // 改成 true → 引擎侧 `cap = None`，一直取到结果集到底。
                // 镜像由 `settings::persistence` 单点同步（这里在 tokio 线程，没有 `App`）。
                // 「请求自己说要全部」（刀 1b 的取全部按钮）与它同效：两个来源取或。
                fetch_all: fetch.all || settings::model::result_panel::fetch_all_now(),
                // 【续取】从已加载行之后继续：跳行与截断都在引擎侧落
                // （`window_sql` 的取舍见那边的注释），本桥只透传意图
                after_row: fetch.after_row,
                // 【T2c-1】文档绑定的 schema：引擎在同一连接上、执行用户语句前应用方言映射，
                // 该语句是管道不是用户意图（不进历史、不记缓存、不受环境策略门控）
                schema,
                // 【K11b-1】会话归属：`owner` 非空就代表「这是某个编辑器的执行」，
                // 引擎据此走该**会话独占**的物理连接（一条连接只服务一个 tab）。
                // 空主人 = 无归属（元数据 / 探针 / 内部工具），走数据源共享连接。
                // 键就是文档 id——与 `open_session` 登记时的键同一个（lifecycle 传文档 key）。
                session_id: (!owner.is_empty()).then(|| owner.clone()),
                // 【K8a】写回的绑定值：非空时引擎把它交给驱动的 `query_with_params`
                // （占位符按方言翻译），值不进 SQL 文本
                params,
                ..Default::default()
            },
        )
        .await
        .map_err(|error| ContractError::new(error.to_string()))?;
    // 【K5】大结果落表：按 Arrow 载荷估算字节，过阈值就原地落本地表，
    // 回执只带"表在哪、多少行"——行不再进内存矩阵（这是"取数百万行"能给出结果的唯一走法）
    let spill = spill_if_large(
        &mut executed,
        &owner,
        engine::analysis::result_set::RESULT_SPILL_THRESHOLD_BYTES,
    )?;
    outcome(executed, spill)
}

/// 大结果落表判定 + 执行（K5）
///
/// 口径：
/// - **没有主人不落表**（`owner` 为空 = 调用方没给归属）：落表要登记临时表，登记了没人清
///   就是泄漏，宁可不落；
/// - 只对**列式载荷**（`QueryPayload::Batches`）判：那是驱动交付的原样，字节可以按 Arrow
///   内存实测算；行式载荷本来就已经在内存里了，再落一遍是白搬；
/// - 判据取**两个口径的较大者**：Arrow 实测字节（下界）与面板侧 `行数 × 列数 × 32 B`
///   （上界）。用下界单判会让「Arrow 没到阈值、typed 估算过了阈值」那一档漏到 UI 线程上
///   同步灌表，见函数体内注释；
/// - 落表成功就把载荷清空并带上真实行数（`TableData::reported_rows`），**不 materialize**。
pub fn spill_if_large(
    executed: &mut SqlExecuteResult,
    owner: &str,
    limit: usize,
) -> Result<Option<SpillRef>, ContractError> {
    if owner.is_empty() {
        return Ok(None);
    }
    let result = &mut executed.result;
    let QueryPayload::Batches(batches) = &result.payload else {
        return Ok(None);
    };
    if batches.is_empty() {
        return Ok(None);
    }
    let rows: usize = batches.iter().map(|batch| batch.num_rows()).sum();
    let bytes: usize = batches
        .iter()
        .map(|batch| batch.get_array_memory_size())
        .sum();
    // **两个口径取大再判**：Arrow 实测字节（`i64` 8 B/格 + 有效位图）；面板侧结构估算
    // `行数 × 列数 × 32 B`（`RowSource::CELL_ESTIMATE_BYTES`，**不含**文本堆字节，是保守下界；
    // 面板真正用的 `Rows::estimated_bytes` 还会叠上 Text / 内联 BLOB 的实际长度）。
    // 取大是为了不漏掉「Arrow 40 MiB / 结构估算 160 MiB」这一档：那种结果不在这里落表，
    // 就留给 UI 线程上的 `ResultEntry::try_spill` → `RowSource::append` 同步灌 DuckDB
    // （`spill_rows` 里 `refine_types` 逐列走一遍 + 每 1 万行一次 append）——取全量落地时的那一下卡顿正是它。
    // 在这里落表只是换个线程做同一件事，面板侧从此只剩「认领表名」（`meta.spill`）。
    let typed_bytes = rows
        .saturating_mul(result.columns.len())
        .saturating_mul(result_panel::store::RowSource::CELL_ESTIMATE_BYTES);
    if bytes.max(typed_bytes) <= limit {
        return Ok(None);
    }
    let spill = engine::analysis::result_set::ResultSpill::create_from_batches(
        &result.columns,
        &result.column_types,
        batches,
        owner,
    )
    .map_err(|error| ContractError::new(format!("大结果落表失败：{error}")))?;
    let table = spill.table().to_string();
    // 行已经在表里了：清空载荷，别让同一份数据在内存里再活一遍
    result.payload = QueryPayload::Batches(Vec::new());
    Ok(Some(SpillRef { table, rows }))
}

/// 引擎执行产出 → 编辑器回执（纯函数，逐条可断言）
///
/// 两项伴随事实只做搬运：审计徽标问引擎 `AuditMark::badge()`（写没写、绑定哪个环境的判据在引擎），
/// 影响行数照抄驱动报的数——没报就 `None`，不编 0。
///
/// **消费式**：`SqlExecuteResult` / `QueryResult` 的行值以所有权 move 进 `TableData`，
/// 不再逐格 clone。这是「一份成本」的 S0a-1 刀，消除 `db-core-design.md` 台账 #2
/// 所记的第一处 borrow + clone 峰值双份。调用方若要复用原结果，须自行 clone。
pub fn outcome(
    executed: SqlExecuteResult,
    spill: Option<SpillRef>,
) -> Result<QueryOutcome, ContractError> {
    // `fetch_facts()` 借 `&self`，须在解构前取出；`applied` 的事实不随数据走
    let fetch = executed.fetch_facts();
    let SqlExecuteResult {
        result,
        truncated,
        audit,
        ..
    } = executed;
    let affected_rows = result.affected_rows;
    Ok(QueryOutcome {
        // 取数事实挂在表上（表是"这份数据"的载体），随 `TableData` 一路到状态栏
        // 落表档的行数由 `reported_rows` 说（载荷已清空，`rows` 是空的）
        table: {
            let table = table(result, truncated)?.with_fetch(fetch);
            match &spill {
                Some(spill) => table.with_reported_rows(spill.rows),
                None => table,
            }
        },
        affected_rows,
        audit: audit.badge(),
        spill,
    })
}

/// 面板值 → 引擎参数值（K8b-2：写回绑定的最后一跳）
///
/// 变体一一对应，不做任何"猜类型"：`CellValue` 是什么就绑什么。唯一的损失面是
/// `Bytes`——超过 `BLOB_INLINE_LIMIT` 的格只留了长度（`is_len_only`），内容已经丢了，
/// 写回去只能是空字节；那种格本来也就不该出现在写回里（结果区对它只显示 `(N 字节)`）。
fn cell_to_value(cell: CellValue) -> Value {
    match cell {
        CellValue::Null => Value::Null,
        CellValue::Int(value) => Value::Int(value),
        CellValue::Float(value) => Value::Float(value),
        CellValue::Bool(value) => Value::Bool(value),
        CellValue::Text(value) => Value::Text(value),
        CellValue::Bytes(blob) => Value::Bytes(blob.inline().map(<[u8]>::to_vec).unwrap_or_default()),
    }
}

/// 引擎结果 → 编辑器表（纯函数，逐条可断言）
///
/// 消费式：列名、列类型、行值全部 move，不产生第二份矩阵。
/// 列式载荷（驱动 Arrow 交付）在 [`QueryResult::into_parts`] 内按需物化成行值——
/// 全链路只此一次物化，行式载荷则零克隆直接移交（S0a-2：载荷唯一权威）。
pub fn table(result: QueryResult, truncated: bool) -> Result<TableData, ContractError> {
    let (columns, column_types, rows) = result.into_parts();
    let mut types = column_types.into_iter();
    let columns: Vec<Column> = columns
        .into_iter()
        .map(|name| Column::new(name, types.next().unwrap_or_default()))
        .collect();
    let rows: Vec<Vec<CellValue>> = rows
        .into_iter()
        .map(|row| row.into_iter().map(cell).collect())
        .collect();
    TableData::new(columns, rows, truncated)
        .map_err(|shape| ContractError::new(shape.to_string()))
}

/// **分析档零搬运**的回执 → 编辑器表（K10c）
///
/// 分析通道的 SQL 已经在 DuckDB 里跑完了：行留在库里，这里只搬列 / 类型 / 行数，
/// `TableData` 的载荷为空、行数由 `reported_rows` 说。与落表档（`spill_if_large`）的区别
/// 只在**谁建的表**——那张表是面板侧 Arrow 直灌的，这张是引擎侧 `CREATE TABLE AS` 的；
/// 消费侧认领路径完全相同（`meta.spill` → `RowSource::Spill`）。
pub fn spilled_table(
    columns: Vec<String>,
    column_types: Vec<String>,
    rows: usize,
) -> Result<TableData, ContractError> {
    let mut types = column_types.into_iter();
    let columns: Vec<Column> = columns
        .into_iter()
        .map(|name| Column::new(name, types.next().unwrap_or_default()))
        .collect();
    TableData::new(columns, Vec::new(), false)
        .map(|table| table.with_reported_rows(rows))
        .map_err(|shape| ContractError::new(shape.to_string()))
}

/// 一个引擎值 → 一个网格值（NULL 与空串必须分得开）
///
/// 消费式：`Text(String)` 的堆缓冲直接 move，零 clone、零 memcpy。
pub fn cell(value: Value) -> CellValue {
    match value {
        Value::Null => CellValue::Null,
        Value::Bool(inner) => CellValue::Bool(inner),
        Value::Int(inner) => CellValue::Int(inner),
        Value::Float(inner) => CellValue::Float(inner),
        Value::Text(inner) => CellValue::Text(inner),
        // ≤1 MiB 保留真实字节（复制 / 另存拿得到内容），超出只记长度
        Value::Bytes(inner) => CellValue::Bytes(cell::BlobRef::new(inner)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// K10c：分析档回执（列 + 类型 + 行数，行在库里）→ 表格，行数照报、载荷为空
    #[test]
    fn spilled_table_reports_rows_without_payload() {
        let table = spilled_table(
            vec!["n".to_string(), "label".to_string()],
            vec!["BIGINT".to_string(), "VARCHAR".to_string()],
            5,
        )
        .expect("列与类型对齐");
        assert_eq!(table.row_count(), 5, "行数由 reported_rows 说，不能显示 0");
        assert!(table.rows().is_empty(), "行留在库里，回执不搬行");
        assert_eq!(table.column_count(), 2);
        assert_eq!(table.columns()[0].name(), "n");
        assert_eq!(table.columns()[1].type_name(), "VARCHAR");
        assert!(!table.truncated(), "分析档一次取全，不存在截断");
    }

    /// 列与类型数量对不齐时按空类型补齐（驱动少报类型不该让整份结果不可用）
    #[test]
    fn spilled_table_tolerates_missing_types() {
        let table = spilled_table(vec!["a".to_string(), "b".to_string()], vec![], 2)
            .expect("缺类型不该失败");
        assert_eq!(table.column_count(), 2);
        assert_eq!(table.columns()[0].type_name(), "");
        assert_eq!(table.row_count(), 2);
    }
}
