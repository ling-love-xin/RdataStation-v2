//! 结果集「持久化为项目表」的落库通道（worker 线程 + 单槽 + UI 泵取）。
//!
//! 为什么要有这一层，而不是在点击回调里直接写库：
//! - 项目分析库 `{项目}/.RSmeta/analytics.duckdb` 的写连接由 `ProjectDatabaseManager` 按次开关
//!   （`ProjectDatabaseManager::open` 是 async，运行期谁也不能把一条连接挂很久）；
//! - DuckDB 写是**阻塞**的，写在事件路径上会卡住 UI（gpui 规范 §状态与副作用）。
//!
//! 为什么不用中转文件：`tmp_q_` 在根连接的 `rds_tmp` schema，项目库是同一根连接上的
//! `analytics`——2026-11-26 所有权收口后两边同源，直接在项目会话上
//! `CREATE TABLE analytics.<目标> AS SELECT * FROM rds_tmp.<源>` 即可。
//!
//! 口径：目标表名 = [`persistent_table_name`]（`res_<描述>_<时间戳>`），已存在则**报错**不覆盖
//! （覆盖别人的持久表不是「顺手做对」的事，要显式再来一次）。

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Sender};
use std::sync::{Mutex, OnceLock};

use engine::duckdb::temp_table::promote::{
    persistent_table_name, write_shared_temp_to_project, PromoteMode,
};
use engine::persistence::project_db::ProjectDatabaseManager;
use shared::task::{TaskHandle, TaskProgress};

/// 一次落库请求
#[derive(Debug, Clone)]
pub struct PersistRequest {
    /// 项目根（目标 = `{root}/.RSmeta/analytics.duckdb`）
    pub project_root: PathBuf,
    /// 源表（进程内存单例里的 `tmp_q_…`）
    pub source_table: String,
    /// 展示用来源（状态栏提示里认得出是哪份结果）
    pub label: String,
    /// 表名描述（拼进 `res_<描述>_<时间戳>`）
    pub description: String,
}

/// 落库结果（UI 泵取走后提示）
#[derive(Debug, Clone)]
pub enum PersistOutcome {
    Done {
        table: String,
        rows: u64,
        columns: Option<i32>,
        label: String,
    },
    Failed {
        label: String,
        reason: String,
    },
    /// 刚物化出临时表（不写库）：让 UI 刷新一次清单并留一句痕
    Materialized {
        table: String,
        rows: u64,
        label: String,
    },
}

/// 队列项：请求 + 它自己的任务句柄（句柄也回给调用方，两边看的是同一个任务）。
struct PersistJob {
    request: PersistRequest,
    handle: TaskHandle,
}

/// 保留多少条最近任务（落库是低频用户动作，16 条足够回溯，不无限长）。
const RECENT_TASKS: usize = 16;

struct Shared {
    tx: Sender<PersistJob>,
    /// 已提交、尚未取走结果的条数（0 = 空闲）
    pending: Mutex<usize>,
    /// 结果槽：一次只放一条（落库是用户动作，不做批量）
    outcome: Mutex<Option<PersistOutcome>>,
    /// 最近的任务句柄（新的在前）。任务窗口落地前，这是「这个动作到哪了」的可查入口；
    /// 与 `outcome` 并存不冲突：`outcome` 供状态栏提示，句柄供进度/取消。
    recent: Mutex<Vec<TaskHandle>>,
}

static JOBS: OnceLock<Shared> = OnceLock::new();

fn shared() -> &'static Shared {
    JOBS.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<PersistJob>();
        std::thread::Builder::new()
            .name("rds-persist-jobs".to_string())
            // DuckDB 的写入 + tokio runtime 初始化都不浅，给足栈
            .stack_size(16 * 1024 * 1024)
            .spawn(move || {
                for job in rx {
                    let PersistJob { request, handle } = job;
                    // 进度：CTAS 是一条语句，DuckDB 内部不分批，所以只有「开始 / 完成」
                    // 两拍，`total` 留 `None`（界面按不定量渲染，不编假总数）。
                    handle.set_running(
                        TaskProgress::new("落表")
                            .with_note(format!("正在写入项目分析库（{}）…", request.label)),
                    );
                    let outcome = match persist_result_table(
                        &request.project_root,
                        &request.source_table,
                        &request.description,
                    ) {
                        Ok((table, rows, columns)) => {
                            handle.finish(Some(format!("已写入 {table}（{rows} 行）")));
                            // 只落普通表：资产由用户在数据对象面板显式「归档」时创建
                            //（T8：存为表 ≠ 归档，存为表不再自动登记）。
                            PersistOutcome::Done {
                                table,
                                rows,
                                columns,
                                label: request.label.clone(),
                            }
                        }
                        Err(reason) => {
                            handle.fail(reason.clone());
                            PersistOutcome::Failed {
                                label: request.label.clone(),
                                reason,
                            }
                        }
                    };
                    if let Ok(mut slot) = shared().outcome.lock() {
                        *slot = Some(outcome);
                    }
                    if let Ok(mut pending) = shared().pending.lock() {
                        *pending = pending.saturating_sub(1);
                    }
                }
            })
            .expect("failed to spawn persist jobs worker");
        Shared {
            tx,
            pending: Mutex::new(0),
            outcome: Mutex::new(None),
            recent: Mutex::new(Vec::new()),
        }
    })
}

/// 记一条最近任务（新的在前，超出上限丢最旧的）。
fn remember(handle: TaskHandle) {
    if let Ok(mut recent) = shared().recent.lock() {
        recent.insert(0, handle);
        recent.truncate(RECENT_TASKS);
    }
}

/// 最近提交的落库任务（新的在前）：任务窗口 / 状态栏读取入口。
pub fn recent_tasks() -> Vec<TaskHandle> {
    shared()
        .recent
        .lock()
        .map(|recent| recent.clone())
        .unwrap_or_default()
}

/// 提交一次落库（立即返回任务句柄；结果仍由 UI 泵取 [`take_outcome`] 取走）
pub fn submit(request: PersistRequest) -> Result<TaskHandle, String> {
    if request.source_table.trim().is_empty() {
        return Err("源表名为空：这份结果还没有物化成临时表".to_string());
    }
    let handle = TaskHandle::new();
    if let Ok(mut pending) = shared().pending.lock() {
        *pending += 1;
    }
    if let Err(error) = shared().tx.send(PersistJob {
        request,
        handle: handle.clone(),
    }) {
        // 入队失败要把 pending 退回去，否则泵会永远以为「还有在跑」
        if let Ok(mut pending) = shared().pending.lock() {
            *pending = pending.saturating_sub(1);
        }
        handle.fail(format!("落库任务入队失败: {error}"));
        return Err(format!("落库任务入队失败: {error}"));
    }
    remember(handle.clone());
    Ok(handle)
}

/// 记一条「已物化（未落库）」回执：不进 worker 队列，直接写结果槽（泵下一拍取走）。
pub fn note_materialized(table: String, rows: u64, label: String) {
    if let Ok(mut slot) = shared().outcome.lock() {
        *slot = Some(PersistOutcome::Materialized { table, rows, label });
    }
}

/// UI 泵取结果（取走即清空）
pub fn take_outcome() -> Option<PersistOutcome> {
    shared()
        .outcome
        .lock()
        .ok()
        .and_then(|mut slot| slot.take())
}

/// 还有没有在跑的落库（泵据此决定要不要继续轮询）
pub fn has_pending() -> bool {
    shared()
        .pending
        .lock()
        .map(|pending| *pending > 0)
        .unwrap_or(false)
}

/// 同步落库（worker 与用例共用）：源表 → 项目分析库的持久表，返回（表名，行数）。
///
/// **边界：调用方不得在 async 上下文中调它**——本函数自建 tokio runtime 并 `block_on`
/// （tokio 会直接 panic `Cannot start a runtime from within a runtime`，实测于 2026-11-15）。
/// 生产调用点是本模块的 worker 线程（普通 std 线程），天然满足；用例必须用 `#[test]` 而非
/// `#[tokio::test]`。
///
/// 失败原因一律**可读**：撞名 → 引导改名；锁冲突 → 提示稍后重试。
pub fn persist_result_table(
    project_root: &Path,
    source_table: &str,
    description: &str,
) -> Result<(String, u64, Option<i32>), String> {
    let table = persistent_table_name(description);
    let runtime = tokio::runtime::Runtime::new().map_err(|e| format!("无法启动异步运行时: {e}"))?;
    let manager = open_project_manager(&runtime, project_root)?;
    let project_conn = manager
        .duckdb_conn()
        .ok_or_else(|| "项目库读模式打开（无写连接）：请重新打开项目后重试".to_string())?;
    let guard = runtime
        .block_on(project_conn.acquire())
        .map_err(|e| format!("取项目写连接失败: {e}"))?;
    let mut slot = runtime.block_on(guard.lock());
    let dest = slot
        .as_mut()
        .ok_or_else(|| "项目写连接已关闭：请重新打开项目后重试".to_string())?;

    // 源在根连接的 `rds_tmp`，目标在本会话的 `analytics`：一次 CTAS，不落中转文件。
    let result = write_shared_temp_to_project(dest, source_table, &table, PromoteMode::Create)
        .map_err(|e| {
            let text = e.to_string();
            if text.contains("already exists") || text.contains("已存在") {
                format!("项目分析库已存在表 {table}：换一个结果名（再分析一次）或先删掉旧表")
            } else {
                format!("写入项目分析库失败: {text}")
            }
        })?;

    // 列数就地量一次：此刻项目写连接还在手里，另开一次纯属浪费。
    // 量不到就给 `None`（详情宁可不显示列数，也不显示猜的数）。
    let columns = count_columns(dest, &table);

    drop(slot);
    drop(guard);
    drop(manager);
    Ok((table, result, columns))
}

/// 在项目分析库的**写连接**上跑一段同步工作（worker 线程专用；不要从 UI / async 上下文调）。
///
/// 把「开 manager → 取写连接 → acquire → lock → 取 slot」这套动作收在一处：
/// 项目库同一时刻只允许一个写连接，顺序（先源后项目）与重试窗口都必须一致，
/// 两个模块各抄一遍迟早抄出两条不一样的顺序。
pub(crate) fn with_project_write_connection<T>(
    project_root: &Path,
    work: impl FnOnce(&duckdb::Connection) -> Result<T, String>,
) -> Result<T, String> {
    let runtime = tokio::runtime::Runtime::new().map_err(|e| format!("无法启动异步运行时: {e}"))?;
    let manager = open_project_manager(&runtime, project_root)?;
    let project_conn = manager
        .duckdb_conn()
        .ok_or_else(|| "项目库读模式打开（无写连接）：请重新打开项目后重试".to_string())?;
    let guard = runtime
        .block_on(project_conn.acquire())
        .map_err(|e| format!("取项目写连接失败: {e}"))?;
    let mut slot = runtime.block_on(guard.lock());
    let dest = slot
        .as_mut()
        .ok_or_else(|| "项目写连接已关闭：请重新打开项目后重试".to_string())?;
    work(dest)
}

/// 列数：走 `information_schema.columns`（`DESCRIBE` 在本仓实测拿不到结果集，
/// 见 `a_result_table_lands_in_the_project_analytics_db` 的核对段也走同一张视图）。
pub(crate) fn count_columns(conn: &duckdb::Connection, table: &str) -> Option<i32> {
    let count: i64 = conn
        .query_row(
            "SELECT count(*) FROM information_schema.columns \
             WHERE table_name = ?1 AND table_schema = 'main'",
            duckdb::params![table],
            |row| row.get(0),
        )
        .ok()?;
    i32::try_from(count).ok().filter(|count| *count > 0)
}

/// 打开项目库，**对并发窗口做短重试**。
///
/// 依据（实测）：项目分析库是单连接句柄，运行期每一次项目库操作（连接保存 / 洞察索引 /
/// 资产动作）都会短暂持有它；恰好撞上时 `ProjectDatabaseManager::open` 会报
/// 「另一个程序正在使用此文件」。这类冲突是**毫秒级**的，重试两三次即可过去；
/// 仍失败才把可读原因交给用户（而不是把 DuckDB 原文抛出去）。
fn open_project_manager(
    runtime: &tokio::runtime::Runtime,
    project_root: &Path,
) -> Result<ProjectDatabaseManager, String> {
    const ATTEMPTS: usize = 3;
    let mut last = String::new();
    for attempt in 0..ATTEMPTS {
        match runtime.block_on(ProjectDatabaseManager::open(project_root, 4)) {
            Ok(manager) => return Ok(manager),
            Err(error) => {
                let text = error.to_string();
                let busy =
                    text.contains("另一个程序正在使用此文件") || text.contains("already open");
                last = if busy {
                    format!("项目分析库正被别的操作占用（{text}）")
                } else {
                    format!("打开项目库失败: {text}")
                };
                if !busy {
                    return Err(last);
                }
                if attempt + 1 < ATTEMPTS {
                    std::thread::sleep(std::time::Duration::from_millis(150));
                }
            }
        }
    }
    Err(format!(
        "{last}；请稍后重试（同一时间只允许一个项目库写连接）"
    ))
}
// ---------------------------------------------------------------------------
// 「归档为表资产」通道（数据对象面板：把项目分析库里已有的普通表冻结成快照）
//
// 与落库通道分开排一条队列：落库只写普通表，本通道显式归档并消费源表，语义不同。
// 共用同一套形态（worker 线程 + 单槽 + UI 泵取），回执仍在状态栏。
// ---------------------------------------------------------------------------

/// 一次「归档为表资产」请求
#[derive(Debug, Clone)]
pub struct ArchiveTableJobRequest {
    pub project_root: PathBuf,
    /// 显示名（不带 `res_` 前缀；同名活跃资产会追加版本）
    pub label: String,
    /// 源表名（项目分析库 `main` 里那张普通表）
    pub table: String,
}

#[derive(Debug, Clone)]
pub enum ArchiveTableOutcome {
    Done { notice: String },
    Failed { label: String, reason: String },
}

struct ArchiveTableShared {
    tx: Sender<ArchiveTableJobRequest>,
    outcome: Mutex<Option<ArchiveTableOutcome>>,
}

static ARCHIVE_TABLE_JOBS: OnceLock<ArchiveTableShared> = OnceLock::new();

fn archive_table_shared() -> &'static ArchiveTableShared {
    ARCHIVE_TABLE_JOBS.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<ArchiveTableJobRequest>();
        std::thread::Builder::new()
            .name("rds-archive-table".to_string())
            .stack_size(8 * 1024 * 1024)
            .spawn(move || {
                for request in rx {
                    let outcome = match archive_existing_table(&request) {
                        Ok(notice) => ArchiveTableOutcome::Done { notice },
                        Err(reason) => ArchiveTableOutcome::Failed {
                            label: request.label.clone(),
                            reason,
                        },
                    };
                    if let Ok(mut slot) = archive_table_shared().outcome.lock() {
                        *slot = Some(outcome);
                    }
                }
            })
            .expect("failed to spawn archive-table worker");
        ArchiveTableShared {
            tx,
            outcome: Mutex::new(None),
        }
    })
}

/// 提交一次显式归档（立即返回；结果由 UI 泵取 [`take_archive_table_outcome`] 取走）
pub fn submit_archive_table(request: ArchiveTableJobRequest) -> Result<(), String> {
    if request.table.trim().is_empty() {
        return Err("归档为表资产需要源表名".to_string());
    }
    archive_table_shared()
        .tx
        .send(request)
        .map_err(|e| format!("归档任务入队失败: {e}"))
}

pub fn take_archive_table_outcome() -> Option<ArchiveTableOutcome> {
    archive_table_shared()
        .outcome
        .lock()
        .ok()
        .and_then(|mut slot| slot.take())
}

/// 同步归档（worker 与用例共用）：显式把项目分析库里的普通表冻结成表资产。
fn archive_existing_table(request: &ArchiveTableJobRequest) -> Result<String, String> {
    let runtime = tokio::runtime::Runtime::new().map_err(|e| format!("无法启动异步运行时: {e}"))?;
    let archive = analytics_resource::table_asset::ArchiveTableRequest {
        name: request.label.clone(),
        source_schema: "main".to_string(),
        source_table: request.table.clone(),
        asset_id: None,
        consume_source: true,
    };
    let outcome = runtime
        .block_on(analytics_resource::table_asset::archive_table_at(
            &request.project_root,
            &archive,
        ))
        .map_err(|error| error.to_string())?;
    Ok(format!(
        "已归档为资产「{}」v{}（源表{}）",
        outcome.name,
        outcome.version,
        if outcome.source_consumed {
            "已消费"
        } else {
            "保留"
        }
    ))
}

#[cfg(test)]
mod tests {
    use super::PersistRequest;

    #[test]
    fn empty_source_table_is_rejected_before_queueing() {
        let request = PersistRequest {
            project_root: std::path::PathBuf::from("."),
            source_table: "   ".to_string(),
            label: "结果 1".to_string(),
            description: "x".to_string(),
        };
        let before = super::recent_tasks().len();
        assert!(super::submit(request).is_err());
        assert_eq!(
            super::recent_tasks().len(),
            before,
            "被拒的提交不得留下任务句柄（否则任务窗口会列出没发生过的任务）"
        );
    }
}
