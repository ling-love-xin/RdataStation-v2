//! 源库查询 → DuckDB 分段续取落表内核。
//!
//! 与 [`super::source_fetch`] 的区别：旧路径服务于“取一段到内存并询问是否继续”，
//! 会把各段 `absorb` 成一份 [`QueryResult`]；本模块只服务用户已确认的主动全量物化
//! （分析 / 洞察），每一段写入 [`ResultSpill`] 后立即释放，不设产品行数上限，也不弹
//! “是否继续”的传输预算问答。
//!
//! 内部仍使用有限字节段作为驱动分页 / 内存释放边界；这不是产品上限，只是避免单段
//! Arrow 缓冲无限增长。生产入口在取消、源库错误、写入错误或无法确认取完时删除半成品表；
//! 通用 writer 的调用方也可通过 [`SegmentTableWriter::abort`] 显式清理。任何提前停止
//! 都按失败返回，不把截断数据冒充全量成功。

use std::future::Future;

use shared::task::TaskHandle;

use crate::analysis::result_set::ResultSpill;
use crate::driver::fetch::{Exhausted, StopReason};
use crate::get_connection_manager;
use crate::services::fetch_exec::FetchAllBudget;
use crate::services::sql_service::SqlService;
use crate::{CommonError, CoreError};

/// 单个续取段的字节预算。
///
/// 到达该软预算后，SQL 执行层在页边界返回 `ByteBudget`；本模块立即把该段写入 DuckDB，
/// 再以已落表行数作为 offset 续取下一段。它不是用户可见的“传输上限”。
const SEGMENT_BYTE_BUDGET: u64 = 64 * 1024 * 1024;

/// 一次成功的全量源库物化。
pub struct FullSourceMaterialization {
    /// DuckDB `rds_tmp` 中的裸表名（成功后可 rename / promote）。
    pub table: String,
    /// 实际写入行数。
    pub rows: u64,
    /// 落表句柄；调用方持有其生命周期并负责后续 rename、提升或删除。
    pub spill: ResultSpill,
}

/// 分段写入器：首段建表，后续段追加。
pub struct SegmentTableWriter {
    spill: Option<ResultSpill>,
    rows: u64,
    description: String,
}

impl SegmentTableWriter {
    pub fn new(description: impl Into<String>) -> Self {
        Self {
            spill: None,
            rows: 0,
            description: description.into(),
        }
    }

    pub fn rows(&self) -> u64 {
        self.rows
    }

    /// 写入一个续取段；第一段的列名和驱动类型用于建表。
    pub fn push(&mut self, result: &shared::QueryResult) -> Result<u64, CoreError> {
        if result.columns.is_empty() {
            return Err(CoreError::common(CommonError::General(
                "源库物化失败：查询结果没有列定义，不能建表".to_string(),
            )));
        }

        if self.spill.is_none() {
            let types = if result.column_types.len() == result.columns.len() {
                result.column_types.clone()
            } else {
                Vec::new()
            };
            self.spill = Some(ResultSpill::create(
                &result.columns,
                &types,
                &self.description,
                "analysis-task",
            )?);
        }

        let Some(spill) = self.spill.as_ref() else {
            unreachable!("上一分支已确保 spill 存在");
        };
        let written = spill.append_query_result(result)?;
        self.rows += written;
        Ok(written)
    }

    /// 成功收尾，交出落表句柄。
    pub fn finish(mut self) -> Result<ResultSpill, CoreError> {
        self.spill.take().ok_or_else(|| {
            CoreError::common(CommonError::General("源库物化没有产生结果表".to_string()))
        })
    }

    /// 失败 / 取消时删除半成品；表不存在或已被清理均视为可接受。
    pub fn abort(mut self) {
        if let Some(spill) = self.spill.take() {
            let _ = spill.drop_table();
        }
    }
}

/// 执行层返回的一个续取段及其分页事实。
pub struct SourcePage {
    pub result: shared::QueryResult,
    pub exhausted: Exhausted,
    pub stop: StopReason,
}

fn cancelled_error(label: &str, rows: u64) -> CoreError {
    CoreError::common(CommonError::General(format!(
        "源库全量取数已取消（{label}，已写入 {rows} 行）"
    )))
}

/// 按 offset 持续拉取并写入 sink，直到驱动明确报告耗尽。
///
/// `ByteBudget` 在这里只表示“当前内存段到达内部写入边界”，会自动续取；其他非耗尽
/// 停止原因（例如环境策略行数闸门、驱动能力限制）一律按失败返回，避免把截断结果
/// 当全量表交给分析或洞察。
pub async fn drain_source_pages<F, Fut>(
    label: &str,
    task: Option<&TaskHandle>,
    mut fetch_page: F,
    writer: &mut SegmentTableWriter,
) -> Result<u64, CoreError>
where
    F: FnMut(u64) -> Fut,
    Fut: Future<Output = Result<SourcePage, CoreError>>,
{
    let mut start = 0u64;

    loop {
        if let Some(task) = task {
            if task.is_cancelled() {
                return Err(cancelled_error(label, start));
            }
            task.set_running(
                shared::task::TaskProgress::new("全量取数并落表")
                    .with_note(format!("{label}：已写入 {start} 行")),
            );
        }

        let page = fetch_page(start).await?;
        let written = writer.push(&page.result)?;
        start += written;

        if page.exhausted == Exhausted::Yes {
            return Ok(start);
        }

        if written == 0 {
            return Err(CoreError::common(CommonError::General(format!(
                "源库全量取数在 {start} 行处既未报告结束也没有继续返回数据，已停止以避免空转"
            ))));
        }

        if page.stop == StopReason::ByteBudget {
            continue;
        }

        return Err(CoreError::common(CommonError::General(format!(
            "源库全量取数在 {start} 行处提前停止（stop={:?}, exhausted={:?}）；\
             主动分析/洞察不接受静默截断，请调整源库限制或缩小查询范围后重试",
            page.stop, page.exhausted
        ))));
    }
}

/// 主动全量物化请求。
pub struct SourceMaterializeRequest<'a> {
    pub conn_id: &'a str,
    pub sql: &'a str,
    pub label: &'a str,
    /// 编辑器文档会话；与产生当前结果集的执行使用同一条物理连接。
    pub session_id: Option<&'a str>,
    /// 文档绑定 schema；每段执行前重新应用，避免连接池 / 会话复用后的 search_path 漂移。
    pub schema: Option<&'a str>,
    pub task: Option<&'a TaskHandle>,
}

/// 通过编辑器会话 / 指定源连接，把一条 SELECT 的完整结果分段写入 DuckDB。
///
/// `session_id` 为 `Some` 时必须走该编辑器会话，保证与当前结果页共享连接和会话状态；
/// `None` 时走连接管理器的共享连接。取消检查发生在段边界；正在执行的那一段受驱动
/// 自身取消 / 超时能力约束，本函数不声称已经杀掉服务端查询。
pub async fn materialize_source_query(
    request: SourceMaterializeRequest<'_>,
) -> Result<FullSourceMaterialization, CoreError> {
    let SourceMaterializeRequest {
        conn_id,
        sql,
        label,
        session_id,
        schema,
        task,
    } = request;
    let service = SqlService::new(get_connection_manager().clone());
    let mut writer = SegmentTableWriter::new("source-full");

    let drain = drain_source_pages(
        label,
        task,
        |start: u64| {
            let options = source_segment_options(start, session_id, schema);
            async {
                let executed = service
                    .execute(Some(conn_id.to_string()), sql, options)
                    .await?;
                let exhausted = executed
                    .applied
                    .map(|applied| applied.exhausted)
                    .unwrap_or(Exhausted::Unknown);
                let stop = executed
                    .applied
                    .map(|applied| applied.stop)
                    .unwrap_or(StopReason::Unstated);
                Ok(SourcePage {
                    result: executed.result,
                    exhausted,
                    stop,
                })
            }
        },
        &mut writer,
    )
    .await;

    if let Err(error) = drain {
        writer.abort();
        return Err(error);
    }

    let rows = writer.rows();
    let spill = writer.finish()?;
    let table = spill.table().to_string();
    Ok(FullSourceMaterialization { table, rows, spill })
}

fn source_segment_options(
    start: u64,
    session_id: Option<&str>,
    schema: Option<&str>,
) -> crate::services::sql_service::SqlExecuteOptions {
    let mut options = crate::services::sql_service::SqlExecuteOptions::default();
    options.record_history = false;
    options.use_transaction = false;
    // 不额外施加首屏超时；环境策略仍可对单段执行设置超时。
    options.timeout_ms = None;
    options.use_cache = false;
    options.schema = schema.map(str::to_string);
    options.dml_confirmed = false;
    options.fetch_all = true;
    options.after_row = None;
    options.session_id = session_id.map(str::to_string);
    options.fetch_budget = Some(FetchAllBudget {
        rows: u64::MAX,
        bytes: SEGMENT_BYTE_BUDGET,
    });
    options.fetch_resume_at = Some(start);
    options.params = None;
    options
}

#[cfg(test)]
mod tests {
    use super::*;
    use shared::models::{QueryPayload, QueryResult, Value};
    use std::sync::Arc;

    fn row_page(rows: Vec<Vec<Value>>, exhausted: Exhausted, stop: StopReason) -> SourcePage {
        SourcePage {
            result: QueryResult {
                columns: vec!["n".to_string()],
                column_types: vec!["BIGINT".to_string()],
                payload: QueryPayload::Rows(rows),
                affected_rows: None,
                is_read_only: Some(true),
            },
            exhausted,
            stop,
        }
    }

    #[tokio::test]
    async fn byte_budget_segments_resume_until_exhausted_and_append_once() {
        let mut writer = SegmentTableWriter::new("source-drain-test");
        let starts = Arc::new(std::sync::Mutex::new(Vec::<u64>::new()));
        let starts_for_fetch = starts.clone();

        let rows = drain_source_pages(
            "test",
            None,
            move |start| {
                starts_for_fetch.lock().unwrap().push(start);
                async move {
                    match start {
                        0 => Ok(row_page(
                            vec![vec![Value::Int(1)], vec![Value::Int(2)]],
                            Exhausted::No,
                            StopReason::ByteBudget,
                        )),
                        2 => Ok(row_page(
                            vec![vec![Value::Int(3)]],
                            Exhausted::Yes,
                            StopReason::Exhausted,
                        )),
                        other => panic!("unexpected resume offset {other}"),
                    }
                }
            },
            &mut writer,
        )
        .await
        .expect("分段续取成功");

        assert_eq!(rows, 3);
        assert_eq!(*starts.lock().unwrap(), vec![0, 2]);
        let spill = writer.finish().expect("结果表");
        assert_eq!(spill.row_count().expect("DuckDB count"), 3);
        spill.drop_table().expect("清理");
    }

    #[tokio::test]
    async fn non_budget_early_stop_fails_and_caller_can_abort_table() {
        let mut writer = SegmentTableWriter::new("source-drain-stop-test");

        let error = drain_source_pages(
            "test",
            None,
            |_start| async {
                Ok(row_page(
                    vec![vec![Value::Int(1)]],
                    Exhausted::No,
                    StopReason::Cap,
                ))
            },
            &mut writer,
        )
        .await
        .expect_err("环境行数闸门不能被当成全量成功");

        assert!(error.to_string().contains("提前停止"));
        assert!(writer.spill.is_some(), "失败时保留句柄以便调用方决定清理");
        writer.abort();
    }

    #[test]
    fn segment_options_use_unbounded_rows_and_resume_offset() {
        let options = source_segment_options(12_345, Some("doc-session"), Some("analytics"));

        assert!(options.fetch_all);
        assert_eq!(options.fetch_resume_at, Some(12_345));
        assert_eq!(options.session_id.as_deref(), Some("doc-session"));
        assert_eq!(options.schema.as_deref(), Some("analytics"));
        assert_eq!(options.timeout_ms, None);

        let budget = options.fetch_budget.expect("内部字节段预算");
        assert_eq!(
            budget.rows,
            u64::MAX,
            "主动全量物化不能保留 100 万行产品上限"
        );
        assert_eq!(budget.bytes, SEGMENT_BYTE_BUDGET);
    }

    #[tokio::test]
    async fn cancelled_task_does_not_fetch_next_segment() {
        let task = TaskHandle::new();
        task.cancel();
        let mut writer = SegmentTableWriter::new("source-drain-cancel-test");

        let error = drain_source_pages(
            "test",
            Some(&task),
            |_start| async {
                panic!("取消后不应发起下一段取数");
                #[allow(unreachable_code)]
                Ok(row_page(vec![], Exhausted::Yes, StopReason::Exhausted))
            },
            &mut writer,
        )
        .await
        .expect_err("必须返回取消错误");

        assert!(error.to_string().contains("已取消"));
        writer.abort();
    }
}
