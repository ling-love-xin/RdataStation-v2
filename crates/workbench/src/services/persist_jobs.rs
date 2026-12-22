//! 项目分析库（`{项目}/.RSmeta/analytics.duckdb`）的**写连接**与「归档为表资产」通道。
//!
//! 这里只保留两件事：
//!
//! 1. [`with_project_write_connection`]：跑一段同步工作前把「开 manager → 取写连接 →
//!    acquire → lock → 取 slot」收在一处。项目库同一时刻只允许一个写连接，顺序与重试
//!    窗口必须一致，调用方（「进入分析引擎」窗口的持久档）不许各抄一遍。
//! 2. 归档通道：把项目分析库里**已经存在**的普通表冻结成表资产（worker 线程 + 单槽 +
//!    UI 泵取，回执在状态栏）。
//!
//! # 已退役（2026-12-23）
//!
//! - 「结果集持久化为项目表」的异步通道（`submit` / `PersistRequest` / 结果槽 / UI 泵）：
//!   入口已统一为「进入分析引擎」窗口，落库是**用户当场确认**的一步，同步做完即可，
//!   不再有后台队列；
//! - `res_<描述>_<时间戳>` 命名：表层给什么名字就落什么名字，没有前缀。

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Sender};
use std::sync::{Mutex, OnceLock};

use engine::persistence::project_db::ProjectDatabaseManager;

/// 在项目分析库的**写连接**上跑一段同步工作（不要从 UI / async 上下文调）。
///
/// 项目库是单连接句柄：先源后项目、撞上就短重试，这两条口径只能有一处实现。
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
// ---------------------------------------------------------------------------

/// 一次「归档为表资产」请求
#[derive(Debug, Clone)]
pub struct ArchiveTableJobRequest {
    pub project_root: PathBuf,
    /// 显示名（不带前缀；同名活跃资产会追加版本）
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
