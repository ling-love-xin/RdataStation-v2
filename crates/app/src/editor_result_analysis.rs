//! 结果集按需物化到 DuckDB 表的应用层执行器。
//!
//! 本模块只负责把已确认的结果数据写入分析库，或从源库分段续取后写入；不负责命名弹窗、
//! 任务调度、结果页落位和 UI 状态。临时表与持久表的命名、注释、登记和重名策略由上层
//! 对话框及表源登记模块决定。

use result_panel::analysis::AnalysisRequest;

/// 临时 staging 表名；用户确认命名后由对话框/登记链路完成最终提升或重命名。
pub fn staging_table_name(label: &str) -> String {
    engine::duckdb::generate_unique_name(
        engine::duckdb::TempTableSource::Query,
        if label.trim().is_empty() {
            "结果集"
        } else {
            label
        },
    )
}

/// 把当前内存结果行写入指定表。
///
/// 列类型使用驱动声明类型；无法承载实际值时由引擎按既有规则退回文本，避免静默截断。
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

/// 已在结果落表档中的完整数据，用 CTAS 复制成目标表，避免整表读回 Rust 堆。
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
    let select = format!("SELECT * FROM {}", engine_quote_ident(source_table));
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

/// 桥接行 → typed `CellValue`（Arrow 直灌的输入，类型保真）。
///
/// 位图说空才是 NULL；位图缺格时由 `NullBits::is_null` 按既有文本判据处理，
/// 与结果面板显示口径保持一致。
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

fn message(error: impl std::fmt::Display) -> String {
    error.to_string()
}

#[cfg(test)]
mod tests {
    use super::typed_rows;
    use cell::CellValue;
    use result_panel::analysis::AnalysisRequest;
    use shared::NullBits;

    fn request(rows: Vec<Vec<&str>>, nulls: NullBits) -> AnalysisRequest {
        AnalysisRequest {
            columns: vec!["v".to_string()],
            column_types: vec![None],
            rows: {
                let cells: Vec<Vec<String>> = rows
                    .into_iter()
                    .map(|row| row.into_iter().map(|v| v.to_string()).collect())
                    .collect();
                cells.into()
            },
            nulls,
        }
    }

    /// 位图说空才是 NULL；字符串 `"NULL"` 在位图说「不空」时必须原样进库。
    #[test]
    fn the_bridge_takes_the_null_bitmap_not_the_literal_text() {
        let nulls = NullBits::Exact {
            cols: 1,
            bits: std::sync::Arc::from(vec![false, true]),
        };
        let rows = typed_rows(&request(vec![vec!["NULL"], vec!["x"]], nulls));
        assert_eq!(
            rows[0][0],
            CellValue::Text("NULL".to_string()),
            "第 1 行是字符串 'NULL'，不是空值"
        );
        assert_eq!(rows[1][0], CellValue::Null, "第 2 行才是真 NULL");
    }

    /// 位图 `Unknown` 时退回文本判据：文本 `"NULL"` 算空（历史行为，`NullBits` 常量口径）。
    #[test]
    fn unknown_bits_judge_by_the_text() {
        let rows = typed_rows(&request(vec![vec!["NULL"]], NullBits::Unknown));
        assert_eq!(rows[0][0], CellValue::Null);
    }

    /// 行宽与列宽一致；这里只钉「不做意外截断」。
    #[test]
    fn every_row_is_bridged_whole() {
        let rows = typed_rows(&request(
            vec![vec!["1"], vec!["2"], vec!["3"]],
            NullBits::Unknown,
        ));
        assert_eq!(rows.len(), 3);
        assert!(rows.iter().all(|row| row.len() == 1));
    }
}
