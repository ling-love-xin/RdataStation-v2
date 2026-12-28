// 责任: 结果集二次分析的执行器（M7 台账 §2 `AnalysisCustom` 刀）——把一条 `AnalysisRequest`
//       变成一份可落进结果区的新表，不做落位、不碰 store、不碰 UI。
//
// 口径（与 `result_panel::analysis` 的模型层对齐）：
// - 数据来源是**当前结果已抓到的行**，不重跑源库：先物化成进程内 DuckDB 里的一张本地表
//   （`analysis::result_set::materialize_cells`，**Arrow 直灌**、建表即登记）；
//   `Query` 档**去前缀**命名，身份靠登记表 owner（`process`）——不要按 `tmp_q_` 找表。
// - `{table}` 是分析 SQL 里唯一占位符，由这里替换成实际表名——模型层给的是带占位符的
//   模板，替换只发生在引擎侧（不在界面拼字符串）；
// - 执行跑在进程单例（`analysis::result_set::open_for_result_set`），与源库连接无关；
// - 失败交给调用方一句可读原因；成功交 `TableData` + 耗时 + 桥接行数。
//
// 类型口径（2026-12-22 K10b 起）：桥接按 `CellValue` 的族推 Arrow 列类型（整列 Int → BIGINT、
// Int/Float 混 → DOUBLE、整列 Bool → BOOLEAN、其余 → VARCHAR），**并把驱动原话类型一起交给
// 建表**（`AnalysisRequest::column_types` → `materialize_cells` 的 `declared`）：
// `numeric(38,10)` / `date` / `timestamptz` 这类「Arrow 里只是 Utf8、语义却更窄」的列
// 会按声明类型建表；值预检不通过（放不下 / 解析不了）就退回 VARCHAR——值原文照存，
// 不 pretend 成那个类型，也不静默舍入。判据单点在
// `engine::duckdb::temp_table::types::text_column_decl`。
// 旧「按显示文本建表」那条（整列 VARCHAR）只服务提示文案的历史口径，已不再使用。
//
// 生命周期：`Query` 档**没有 TTL / 上限**，归属表层（数据对象面板）——用户在那儿删；
// 切项目由 `project_host::clear_result_temp_tables` 整档清场。
//
// 任务化（S9，2026-12-22）：执行带 `shared::task::TaskHandle`（既有任务层，D11 那套，
// 不另起一套）。两个阶段「桥接 / 执行」各写一次 `Running`，收尾写 `Done` / `Cancelled` /
// `Failed`。取消粒度是**阶段之间**：`materialize` 与 DuckDB `run` 都是不可中断的同步调用，
// 点取消后最坏等当前这一次建表 / 查询跑完再停，不会悄悄继续下一步。
// 取消时**不删**已桥接的表：它是 `Query` 档的合法中间结果（表层可删），删掉等于丢用户数据。

use editor_model::result::TableData;
use result_panel::analysis::AnalysisRequest;

/// 一次分析执行的结果（落位与 `analysis` 标记由宿主加，见 `editor_result::placement_of`）
#[derive(Debug)]
pub struct AnalysisOutcome {
    /// 分析出来的表（列 / 行 / 截断位全在 `TableData` 里）
    pub table: TableData,
    /// 桥接用的本地结果集表实际名（诊断 / 测试收尾用；界面不展示）
    pub table_name: String,
    /// 本次执行耗时（`None` = 没跑成，由调用方按错误处理，这里不带）
    pub elapsed_ms: u64,
    /// 桥接了多少行（结果提示文案用；与 `AnalysisRequest::bridged_rows` 同值，但这里按
    /// **实际参与建表的行数**给，防止将来加了截断后提示还说全量）
    pub bridged_rows: usize,
}

/// 【S9c】源库档「全量」分析请求：不基于已抓行，而是把源库那条 SQL 的**全部行**取回来灌表。
///
/// 与 [`AnalysisRequest`] 的分工：那条是「就地分析已抓到的行」（快，不重跑源库）；
/// 这条是用户明确要「全量」时才走（慢，可能几十秒到几分钟，全程有任务句柄）。
#[derive(Debug, Clone)]
pub struct SourceFullRequest {
    /// 源库连接 id（`ResultEntry::connection`）
    pub conn_id: String,
    /// 编辑器会话键（文档 id；K11 一个编辑器一个会话，取数走同一条物理连接）
    pub session_id: Option<String>,
    /// 源库那条 SQL（结果集实际执行的那条，含已下发的筛选 / 排序）
    pub source_sql: String,
    /// 展示用来源（进度文案里认得出是哪份结果）
    pub label: String,
    /// 分析 SQL（带 `{table}` 占位符）
    pub analysis_sql: String,
    /// 传输预算（字节）：撞到就问「继续拉完 / 就到这里 / 取消」
    pub budget_bytes: u64,
}

/// 【S9c】跑源库全量分析：分段取全量 → 灌本地表（Arrow 直灌优先）→ 跑分析 SQL。
///
/// 全异步：取数是真 IO（`SqlService::execute`），不能塞进同步后台块里。
/// 终态（`Done` / `Cancelled` / `Failed`）由 [`Self`] 一处决断，与 [`run`] 同口径。
pub async fn run_source_full(
    request: &SourceFullRequest,
    task: &shared::task::TaskHandle,
) -> Result<AnalysisOutcome, String> {
    let outcome = run_source_full_inner(request, task).await;
    if let Err(reason) = &outcome {
        if task.is_cancelled() {
            task.set_state(shared::task::TaskState::Cancelled);
        } else {
            task.fail(reason.clone());
        }
    }
    outcome
}

/// 在一条专用 runtime 上跑 [`run_source_full`]，调用线程同步等结果。
///
/// 为什么不用 `block_on`：调用线程可能已经在别的 tokio runtime 里（`block_on` 会 panic），
/// 这是仓库既有口径（见 `editor_ports/sql.rs` 头注释）。这里 spawn + channel：
/// 取数是真 IO（`SqlService::execute` 内部用 tokio 定时器），灌表 / DuckDB 是同步重活，
/// 两者都不该回 UI 线程，所以整条链都在 `rds-analysis-rt` 上跑。
pub fn run_source_full_blocking(
    request: SourceFullRequest,
    task: shared::task::TaskHandle,
) -> Result<AnalysisOutcome, String> {
    use std::sync::mpsc;

    static RUNTIME: std::sync::OnceLock<Result<tokio::runtime::Runtime, String>> =
        std::sync::OnceLock::new();
    let runtime = RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .thread_name("rds-analysis-rt")
            .build()
            .map_err(|error| format!("分析取数通道建不起来：{error}"))
    });
    let runtime = match runtime {
        Ok(runtime) => runtime,
        Err(reason) => return Err(reason.clone()),
    };
    let (sender, receiver) = mpsc::channel();
    runtime.spawn(async move {
        let outcome = run_source_full(&request, &task).await;
        let _ = sender.send(outcome);
    });
    receiver
        .recv()
        .unwrap_or_else(|_| Err("分析取数通道已关闭".to_string()))
}

/// 源库全量分析的执行体（阶段：取数 → 灌表 → 执行）。
async fn run_source_full_inner(
    request: &SourceFullRequest,
    task: &shared::task::TaskHandle,
) -> Result<AnalysisOutcome, String> {
    use shared::task::TaskProgress;

    if !result_panel::analysis::is_runnable(&request.analysis_sql) {
        return Err("没有可执行的分析 SQL（输入是空的）".to_string());
    }
    if task.is_cancelled() {
        return Err("已取消".to_string());
    }
    let started = std::time::Instant::now();

    // ① 取数：源库 SQL 原样跑（不注入 LIMIT / 采样 / COUNT(*)），逐段累计
    let fetched = engine::analysis::source_fetch::fetch_source_segments(
        &request.conn_id,
        &request.source_sql,
        &request.label,
        request.budget_bytes,
        request.session_id.as_deref(),
        Some(task),
    )
    .await
    .map_err(message)?;
    if task.is_cancelled() {
        return Err("已取消".to_string());
    }
    let bridged_rows = fetched.rows as usize;
    if fetched.truncated {
        // 如实说：这份「全量」其实没取全，分析结果只代表取到的那部分
        task.advance(|progress| {
            progress.note = Some(format!(
                "源库取到 {bridged_rows} 行后到达硬上限（未取全），按已取部分继续"
            ));
        });
    }

    // ② 灌表：Arrow 直灌（多批一起，类型保真）；行式载荷回退 JSON 打型
    task.set_running(TaskProgress::new("灌表").with_note(format!(
        "正在把 {bridged_rows} 行灌进本地分析库…"
    )));
    let table_name = bridge_result(&fetched.result)?;
    if task.is_cancelled() {
        return Err("已取消".to_string());
    }

    // ③ 执行分析 SQL（进程单例；与源库连接无关）
    let sql = sql_for(&request.analysis_sql, &table_name);
    task.set_running(TaskProgress::new("执行").with_note("正在本地分析库执行 SQL…".to_string()));
    let handle = engine::analysis::result_set::open_for_result_set("结果集全量分析")
        .map_err(message)?;
    let result = handle.run(&sql).map_err(message)?;
    if task.is_cancelled() {
        return Err("已取消".to_string());
    }
    let elapsed_ms = elapsed(started);
    let rows = result.total_rows();
    let table = crate::editor_ports::sql::table(result, false).map_err(message)?;
    task.finish(Some(format!(
        "全量分析完成：{rows} 行 · {elapsed_ms} ms（源库取 {bridged_rows} 行）"
    )));
    Ok(AnalysisOutcome {
        table,
        table_name,
        elapsed_ms,
        bridged_rows,
    })
}

/// 把取回来的源库结果灌成一张本地表（返回表名）。
///
/// 与 [`materialize`] 的区别：这条的数据源是**驱动的 Arrow 批次**（列式权威），
/// 整批直灌即可，不需要经过 `CellValue` 逐格转换；只有行式载荷（占位驱动 / JSON 往返）
/// 才退回 `create_analysis_temp_table` 的 JSON 打型路径。
fn bridge_result(result: &shared::models::QueryResult) -> Result<String, String> {
    use engine::services::duckdb_service::DuckDbService;
    use shared::models::QueryPayload;

    let duckdb = DuckDbService::get_or_create_duckdb().map_err(message)?;
    let mut conn = duckdb
        .lock()
        .map_err(|error| format!("DuckDB lock error: {error}"))?;
    match &result.payload {
        QueryPayload::Batches(batches) if !batches.is_empty() => {
            DuckDbService::create_temp_table_from_batches_typed(
                &mut conn,
                batches,
                &result.columns,
                &result.column_types,
                "editor-analysis",
            )
            .map_err(message)
        }
        _ => {
            let rows: Vec<Vec<serde_json::Value>> = result
                .to_rows()
                .into_iter()
                .map(|row| row.into_iter().map(shared::models::Value::to_json).collect())
                .collect();
            if result.columns.is_empty() {
                return Err("源库取数没有拿到列（这条 SQL 可能没有结果集）".to_string());
            }
            engine::duckdb::analysis::create_analysis_temp_table(
                &conn,
                &result.columns,
                &rows,
                "editor-analysis",
            )
            .map_err(message)
        }
    }
}

/// 跑一条分析请求：物化 → 替换 `{table}` → 在进程单例上执行。
///
/// 全程同步阻塞（DuckDB 调用本身是同步的）；调用方负责放到后台线程，别在 UI 线程直接调。
///
/// 【S9】`task` 是既有任务层（`shared::task`）的句柄：阶段进度与终态都由这里写，
/// 调用方只负责把句柄挂到界面（进度文案 / 取消入口）。取消只在阶段之间生效，见文件头。
pub fn run(
    request: &AnalysisRequest,
    task: &shared::task::TaskHandle,
) -> Result<AnalysisOutcome, String> {
    let outcome = run_inner(request, task);
    match &outcome {
        Ok(_) => {}
        Err(_) => {
            // 取消 = 用户自己叫停，不是失败（任务窗口的「已取消」与「失败」要分得清）
            if task.is_cancelled() {
                task.set_state(shared::task::TaskState::Cancelled);
            } else if let Err(reason) = &outcome {
                task.fail(reason.clone());
            }
        }
    }
    outcome
}

/// 真正的执行体：阶段进度就地推进，终态交给 [`run`] 决断（一处判取消 / 失败）。
fn run_inner(
    request: &AnalysisRequest,
    task: &shared::task::TaskHandle,
) -> Result<AnalysisOutcome, String> {
    use shared::task::TaskProgress;

    if !result_panel::analysis::is_runnable(&request.sql) {
        return Err("没有可执行的分析 SQL（输入是空的）".to_string());
    }
    if task.is_cancelled() {
        return Err("已取消".to_string());
    }
    let started = std::time::Instant::now();
    let bridged_rows = request.rows.len();
    task.set_running(
        TaskProgress::new("桥接").with_note(format!("正在把 {bridged_rows} 行灌进本地分析库…")),
    );
    let table_name = materialize(request)?;
    if task.is_cancelled() {
        return Err("已取消".to_string());
    }
    let sql = sql_for(&request.sql, &table_name);

    // 单条语句：`total` 留 `None`，界面按不定量渲染，不编假进度
    task.set_running(TaskProgress::new("执行").with_note("正在本地分析库执行 SQL…".to_string()));
    let handle = engine::analysis::result_set::open_for_result_set("结果集分析")
        .map_err(message)?;
    let result = handle.run(&sql).map_err(message)?;
    if task.is_cancelled() {
        // 回执已产出但用户不要了：不落结果集，表留着（`Query` 档，表层可删）
        return Err("已取消".to_string());
    }
    let elapsed_ms = elapsed(started);
    let rows = result.total_rows();
    let table = crate::editor_ports::sql::table(result, false).map_err(message)?;
    task.finish(Some(format!("分析完成：{rows} 行 · {elapsed_ms} ms")));
    Ok(AnalysisOutcome {
        table,
        table_name,
        elapsed_ms,
        bridged_rows,
    })
}

/// 把请求里的行物化成一张本地结果集表，返回实际表名。
///
/// 列类型走驱动声明（`request.column_types`）：这是桥接与源库类型事实对齐的唯一入口，
/// 别把这里退回只传 `columns`——那样 `numeric` / `date` 又全落 VARCHAR。
fn materialize(request: &AnalysisRequest) -> Result<String, String> {
    let rows = typed_rows(request);
    engine::analysis::result_set::materialize_cells(
        &request.columns,
        &request.column_types,
        &rows,
        "editor-analysis",
    )
    .map_err(message)
}

/// 【进入分析引擎】临时档的**前置建表**：把这份结果灌成一张系统命名的 `rds_tmp` 表。
///
/// 为什么先建一张系统命名的：用户在窗口里确认名字之前，表就已经落好了（Arrow 直灌），
/// 确认后只需 `ALTER TABLE … RENAME`（见 `engine_table_dialog`），不重搬一次数据。
///
/// 表名走引擎的 `Query` 档生成器（无前缀、带时间戳与随机尾）：它是**过渡名**，
/// 落地即换成用户那个名字，不该出现在面板上，也不该和用户表撞名。
pub fn staging_table_name(label: &str) -> String {
    engine::duckdb::generate_unique_name(
        engine::duckdb::TempTableSource::Query,
        if label.trim().is_empty() { "结果集" } else { label },
    )
}

/// 把请求里的行灌进 `rds_tmp.<name>`（用户命名；撞名覆盖）。
pub fn materialize_named(request: &AnalysisRequest, name: &str) -> Result<(), String> {
    let rows = typed_rows(request);
    engine::analysis::result_set::materialize_cells_named(
        &request.columns,
        &request.column_types,
        &rows,
        name,
        "editor-engine",
    )
    .map(|_| ())
    .map_err(message)
}

/// 已在结果落表档中的完整数据，用 CTAS 复制成命名 staging，避免整表读回 Rust 堆。
pub fn copy_result_table_named(source_table: &str, target: &str) -> Result<(), String> {
    let instance = engine::duckdb::instance::instance()
        .map_err(|reason| format!("分析实例起不来：{reason}"))?;
    let session = instance
        .ensure_session(
            engine::duckdb::federation::attach_mount::DATA_OBJECTS_OWNER,
            "进入分析引擎",
        )
        .map_err(|reason| format!("会话开不起来：{reason}"))?;
    let handle = engine::analysis::kernel::SessionHandle::Instance {
        session,
        label: "进入分析引擎",
    };
    let select = format!(
        "SELECT * FROM {}",
        engine_quote_ident(source_table)
    );
    engine::analysis::result_set::create_from_sql_named(&handle, &select, target)
        .map(|_| ())
        .map_err(|reason| format!("复制结果落表失败：{reason}"))
}

/// 源库全量续取任务的 owned 参数（跨后台线程 / runtime 传递）。
pub struct SourceMaterializeJob {
    pub conn_id: String,
    pub sql: String,
    pub label: String,
    pub session_id: Option<String>,
    pub schema: Option<String>,
}

/// 在专用 runtime 上执行源库全量续取并写入 DuckDB sink。
///
/// 取消只在续取段边界生效；正在执行的数据库段受驱动自身能力约束。
pub fn materialize_source_blocking(
    job: SourceMaterializeJob,
    task: &shared::task::TaskHandle,
) -> Result<(String, Option<u64>), String> {
    use std::sync::mpsc;

    static RUNTIME: std::sync::OnceLock<Result<tokio::runtime::Runtime, String>> =
        std::sync::OnceLock::new();
    let runtime = RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .thread_name("rds-engine-materialize-rt")
            .build()
            .map_err(|error| format!("分析物化取数通道建不起来：{error}"))
    });
    let runtime = match runtime {
        Ok(runtime) => runtime,
        Err(reason) => return Err(reason.clone()),
    };

    let task = task.clone();
    let (sender, receiver) = mpsc::channel();
    runtime.spawn(async move {
        let outcome = engine::analysis::source_materialize::materialize_source_query(
            engine::analysis::source_materialize::SourceMaterializeRequest {
                conn_id: &job.conn_id,
                sql: &job.sql,
                label: &job.label,
                session_id: job.session_id.as_deref(),
                schema: job.schema.as_deref(),
                task: Some(&task),
            },
        )
        .await
        .map(|materialized| (materialized.table, Some(materialized.rows)));
        let _ = sender.send(outcome.map_err(|error| error.to_string()));
    });
    receiver
        .recv()
        .map_err(|_| "分析物化取数通道已关闭".to_string())?
}

fn engine_quote_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// 桥接行 → typed `CellValue`（**Arrow 直灌的输入**，类型保真）。
///
/// 只做一件事：把「位图说空」的格换成 `CellValue::Null`。位图缺格（`Unknown` / 形状不齐）时由
/// `NullBits::is_null` 自己退回**文本判据**（文本 `== "NULL"` 才算空）——那是 `NullBits` 的既有
/// 口径，与结果面板 `entry.is_null(row, col)` 同一条判断，不另写一套。
///
/// 不转字符串：数值 / 布尔按族进 Arrow（`BIGINT` / `DOUBLE` / `BOOLEAN`），二次分析里
/// `sum()`、比较、排序才是真语义；转文本那条（`materialize_rows`）会让整列落 `VARCHAR`。
fn typed_rows(request: &AnalysisRequest) -> Vec<Vec<cell::CellValue>> {
    request
        .rows
        .iter()
        .enumerate()
        .map(|(row, values)| {
            values
                .iter()
                .enumerate()
                .map(|(col, cell)| {
                    let text = cell.grid_text_cow();
                    if cell.is_null() || request.nulls.is_null(row, col, text.as_ref()) {
                        cell::CellValue::Null
                    } else {
                        cell.clone()
                    }
                })
                .collect()
        })
        .collect()
}

/// 分析 SQL 的占位符替换（唯一一处；模型层只给带 `{table}` 的模板）
fn sql_for(sql: &str, table: &str) -> String {
    sql.replace("{table}", table)
}

fn elapsed(started: std::time::Instant) -> u64 {
    // 替身：`Instant` 在测试里也走同一路径；毫秒下限给 0，不编「未知」
    started.elapsed().as_millis() as u64
}

fn message(error: impl std::fmt::Display) -> String {
    error.to_string()
}

#[cfg(test)]
mod tests {
    // 安全模式：不通配导入
    use super::{sql_for, typed_rows};
    use cell::CellValue;
    use shared::NullBits;
    use shared::StoragePref;
    use result_panel::analysis::AnalysisRequest;

    fn request(rows: Vec<Vec<&str>>, nulls: NullBits) -> AnalysisRequest {
        AnalysisRequest {
            sql: "SELECT count(*) FROM {table}".to_string(),
            columns: vec!["v".to_string()],
            // 这三条夹具都不带驱动类型（`None` = 没声明），类型保真那条用例自己填
            column_types: vec![None],
            // `AnalysisRequest::rows` 是 typed 表（`store::Rows`），从 `Vec<Vec<String>>` 转入
            rows: {
                let cells: Vec<Vec<String>> = rows
                    .into_iter()
                    .map(|row| row.into_iter().map(|v| v.to_string()).collect())
                    .collect();
                cells.into()
            },
            nulls,
            dropped_rows: 0,
            fact: None,
            pref: StoragePref::Auto,
            source_set: 0,
        }
    }

    /// typed 行的夹具（真库端到端用：数值 / 布尔要按族进 Arrow，就走这里）
    fn typed_request(rows: Vec<Vec<CellValue>>, columns: Vec<&str>, nulls: NullBits) -> AnalysisRequest {
        AnalysisRequest {
            sql: "SELECT count(*) FROM {table}".to_string(),
            columns: columns.iter().map(|v| v.to_string()).collect(),
            column_types: columns.iter().map(|_| None).collect(),
            rows: result_panel::store::Rows::from_matrix(rows),
            nulls,
            dropped_rows: 0,
            fact: None,
            pref: StoragePref::Auto,
            source_set: 0,
        }
    }

    /// 【S9】任务句柄夹具：不关心进度的纯执行用例也要一个（签名强制）。
    fn task() -> shared::task::TaskHandle {
        shared::task::TaskHandle::new()
    }

    /// 占位符替换：模板里 `{table}` → 实际表名，其余原样
    #[test]
    fn the_placeholder_is_replaced_with_the_bridge_table() {
        let sql = sql_for(
            "SELECT count(*) AS \"行数\" FROM {table}",
            "tmp_q_result_1",
        );
        assert_eq!(sql, "SELECT count(*) AS \"行数\" FROM tmp_q_result_1");
    }

    /// 位图说空才是 NULL；字符串 `"NULL"` 在位图说「不空」时必须原样进库
    /// （否则 DuckDB 里凭空多出 NULL，count / distinct 全错）
    #[test]
    fn the_bridge_takes_the_null_bitmap_not_the_literal_text() {
        let nulls = NullBits::Exact {
            cols: 1,
            bits: std::sync::Arc::from(vec![false, true]),
        };
        let rows = typed_rows(&request(vec![vec!["NULL"], vec!["x"]], nulls));
        assert_eq!(rows[0][0], CellValue::Text("NULL".to_string()), "第 1 行是字符串 'NULL'，不是空值");
        assert_eq!(rows[1][0], CellValue::Null, "第 2 行才是真 NULL");
    }

    /// 位图 `Unknown` 时退回文本判据：文本 `"NULL"` 算空（历史行为，`NullBits` 常量口径）
    #[test]
    fn unknown_bits_judge_by_the_text() {
        let rows = typed_rows(&request(vec![vec!["NULL"]], NullBits::Unknown));
        assert_eq!(rows[0][0], CellValue::Null);
    }

    /// 行宽与列宽一致（模型层已校验过；这里只钉「不做意外截断」）
    #[test]
    fn every_row_is_bridged_whole() {
        let rows = typed_rows(&request(
            vec![vec!["1"], vec!["2"], vec!["3"]],
            NullBits::Unknown,
        ));
        assert_eq!(rows.len(), 3);
        assert!(rows.iter().all(|row| row.len() == 1));
    }

    /// 真库端到端：**驱动声明的类型要落到桥接表上**（K10b）。
    ///
    /// `numeric(10,2)` / `date` 在 Arrow 里都只是 `Utf8`（`CellValue::Text`），不传声明就
    /// 会建成 VARCHAR——`sum()` 与日期比较的语义跟源库不一致。这条钉：
    /// 声明进了 DDL（`sum(amount)` 出 `12.84`、`max(day)` 出日期），且值没有失真。
    #[test]
    fn the_bridge_keeps_the_declared_types_of_text_columns() {
        let mut request = typed_request(
            vec![
                vec![
                    CellValue::Text("12.34".to_string()),
                    CellValue::Text("2026-12-22".to_string()),
                ],
                vec![
                    CellValue::Text("0.50".to_string()),
                    CellValue::Text("2026-01-01".to_string()),
                ],
            ],
            vec!["amount", "day"],
            NullBits::Unknown,
        );
        request.column_types = vec![
            Some("numeric(10,2)".to_string()),
            Some("date".to_string()),
        ];
        request.sql =
            "SELECT sum(amount) AS \"合计\", max(day) AS \"最近\" FROM {table}".to_string();

        let outcome = super::run(&request, &task()).expect("分析真跑通");
        assert_eq!(outcome.table.rows()[0][0].as_text(), "12.84", "DECIMAL 列的 sum 是真数值");
        assert_eq!(
            outcome.table.rows()[0][1].as_text(),
            "2026-12-22",
            "DATE 列的比较是真日期"
        );

        let handle = engine::analysis::result_set::open_for_result_set("test-cleanup")
            .expect("句柄");
        handle
            .run(&format!("DROP TABLE IF EXISTS {}", outcome.table_name))
            .expect("删桥接表");
    }

    /// 声明放不下值 → 该列退回 `VARCHAR`：**值原文照存**，不失败也不舍入。
    ///
    /// `numeric(3,2)` 的整数位只容得下 1 位（`12.34` 是 2 位）；硬按 DECIMAL 建表会让
    /// DuckDB 在 append 时舍成 `12.34 → 溢出/舍入`，整份分析入口就不可用。
    #[test]
    fn the_bridge_falls_back_to_text_when_the_declaration_cannot_hold_the_values() {
        let mut request = typed_request(
            vec![vec![CellValue::Text("12.34".to_string())]],
            vec!["amount"],
            NullBits::Unknown,
        );
        request.column_types = vec![Some("numeric(3,2)".to_string())];
        request.sql = "SELECT typeof(amount) AS \"类型\", amount AS \"值\" FROM {table}".to_string();

        let outcome = super::run(&request, &task()).expect("分析真跑通");
        assert_eq!(outcome.table.rows()[0][0].as_text(), "VARCHAR", "放不下就退文本");
        assert_eq!(outcome.table.rows()[0][1].as_text(), "12.34", "值一位都不许丢");

        let handle = engine::analysis::result_set::open_for_result_set("test-cleanup")
            .expect("句柄");
        handle
            .run(&format!("DROP TABLE IF EXISTS {}", outcome.table_name))
            .expect("删桥接表");
    }

    /// 真库端到端：物化 → 替换占位符 → 在进程单例上执行 → 转 `TableData`。
    ///
    /// 这里同时钉**类型保真**：`id` 列是 typed `CellValue::Int`，Arrow 直灌进 `BIGINT`，
    /// 所以 `sum(id)` 能算；旧「按显示文本建表」（整列 VARCHAR）会在这里报 cast 错。
    ///
    /// 【S9】顺带钉任务的终态：跑通 = `Done`（带一句「分析完成：N 行 · X ms」）。
    ///
    /// 收尾要 DROP，别把表留给同进程的其它用例。
    #[test]
    fn the_count_analysis_runs_on_the_bridge_table() {
        // 位图（row-major、cols=2）：只有第 2 行的 `tag`（下标 3）是 NULL，`id` 三行都在
        let nulls = NullBits::Exact {
            cols: 2,
            bits: std::sync::Arc::from(vec![false, false, false, true, false, false]),
        };
        let mut request = typed_request(
            vec![
                vec![CellValue::Int(1), CellValue::Text("a".to_string())],
                vec![CellValue::Int(2), CellValue::Null],
                vec![CellValue::Int(3), CellValue::Text("c".to_string())],
            ],
            vec!["id", "tag"],
            nulls,
        );
        request.sql = "SELECT count(*) AS \"行数\", sum(id) AS \"合计\" FROM {table}".to_string();

        let task = task();
        let outcome = super::run(&request, &task).expect("分析真跑通");
        assert_eq!(outcome.bridged_rows, 3);
        assert!(
            matches!(task.state(), shared::task::TaskState::Done(Some(_))),
            "跑通就落 Done（带一句完成说明）：{:?}",
            task.state()
        );
        assert!(!outcome.table_name.starts_with("tmp_"), "结果集去前缀: {}", outcome.table_name);
        assert_eq!(outcome.table.row_count(), 1);
        assert_eq!(outcome.table.rows()[0][0].as_text(), "3");
        assert_eq!(outcome.table.rows()[0][1].as_text(), "6", "sum(id) 能算 = 数值列没被转成文本");

        // 收尾：进程单例是共享的
        let handle = engine::analysis::result_set::open_for_result_set("test-cleanup")
            .expect("句柄");
        handle
            .run(&format!("DROP TABLE IF EXISTS {}", outcome.table_name))
            .expect("删桥接表");
    }

    /// 【S9】取消先于执行：`run` 一眼就退，任务落 `Cancelled`（不是 `Failed`），
    /// 而且**不建表**——取消不该在分析库里留垃圾。
    #[test]
    fn a_cancelled_task_stops_before_bridging_and_ends_up_cancelled() {
        let request = typed_request(vec![vec![CellValue::Int(1)]], vec!["id"], NullBits::Unknown);
        let task = task();
        task.cancel();

        let outcome = super::run(&request, &task);
        assert_eq!(outcome.expect_err("取消要先于建表退出"), "已取消");
        assert!(
            matches!(task.state(), shared::task::TaskState::Cancelled),
            "取消是独立终态，不能算失败：{:?}",
            task.state()
        );
    }

    /// 【S9c】源库全量的入口不做白工：分析 SQL 空着就一眼退，任务落 `Failed`（不是取消，
    /// 也不是假装成功），而且**不连源库**——这条用例不需要任何真库。
    #[test]
    fn a_source_full_run_refuses_an_empty_analysis_sql() {
        let request = super::SourceFullRequest {
            conn_id: "never-touched".to_string(),
            session_id: None,
            source_sql: "SELECT 1".to_string(),
            label: "结果集 #1".to_string(),
            analysis_sql: "   ".to_string(),
            budget_bytes: u64::MAX,
        };
        let task = task();
        let outcome = super::run_source_full_blocking(request, task.clone());
        assert!(
            outcome.expect_err("空 SQL 不该白跑一趟取数").contains("没有可执行的分析 SQL"),
            "错误要说清是 SQL 空，不是取数失败"
        );
        assert!(
            matches!(task.state(), shared::task::TaskState::Failed(_)),
            "没跑成 = Failed（取消才是 Cancelled）：{:?}",
            task.state()
        );
    }

    /// 【S9c】源库结果是 Arrow 批时**整批直灌**（不逐格转文本）：数值列进 DuckDB 还是数值，
    /// `sum()` 能算、类型不塌。这条钉的是 `bridge_result` 的 Arrow 分支。
    #[test]
    fn the_source_bridge_keeps_arrow_types_instead_of_text() {
        use arrow::array::{Int64Array, StringArray};
        use arrow::datatypes::{DataType, Field, Schema};
        use arrow::record_batch::RecordBatch;
        use shared::models::{QueryPayload, QueryResult};
        use std::sync::Arc;

        let schema = Arc::new(Schema::new(vec![
            Field::new("id", DataType::Int64, false),
            Field::new("tag", DataType::Utf8, true),
        ]));
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(Int64Array::from(vec![1, 2, 3])),
                Arc::new(StringArray::from(vec![Some("a"), None, Some("c")])),
            ],
        )
        .expect("夹具批");
        let result = QueryResult {
            columns: vec!["id".to_string(), "tag".to_string()],
            column_types: vec!["BIGINT".to_string(), "VARCHAR".to_string()],
            payload: QueryPayload::Batches(vec![batch]),
            affected_rows: None,
            is_read_only: Some(true),
        };

        let table = super::bridge_result(&result).expect("Arrow 批直灌成表");
        assert!(!table.starts_with("tmp_"), "结果集去前缀: {table}");

        let handle =
            engine::analysis::result_set::open_for_result_set("test-source-bridge").expect("句柄");
        let checked = handle
            .run(&format!(
                "SELECT CAST(count(*) AS VARCHAR), CAST(sum(id) AS VARCHAR) FROM {table}"
            ))
            .expect("查桥接表");
        let rows = checked.to_rows();
        assert_eq!(rows[0][0].as_text().as_deref(), Some("3"));
        assert_eq!(
            rows[0][1].as_text().as_deref(),
            Some("6"),
            "sum(id) 能算 = 数值列没被转成文本"
        );
        handle
            .run(&format!("DROP TABLE IF EXISTS {table}"))
            .expect("删桥接表");
    }
}
