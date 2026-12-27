//! 文件源「加源 → 文件源」的后台通道（worker 线程 + 按任务号认领的回执）。
//!
//! 为什么不在 UI 线程做：一步里有两件重活——会话实例上的 DDL（物化档是 CTAS，
//! 大文件会深递归进 DuckDB 算子栈）+ 项目 SQLite 的登记写入；摆在点击回调里会卡窗。
//!
//! 形态与 [`super::export_jobs`] 同一套路：worker 线程干活，
//! 结果进静态队列，面板一侧自己开一枚一次性小泵把回执取回来（说完 / 标脏就结束）。
//!
//! 对象建在会话实例 memory（退出即失），登记只存「源定义 + sql_text」。顺序固定「先 DuckDB 后登记」：
//! 1. 装 schema（事务内，失败整源回滚）→ 2. 写 `analysis_file_sources`。
//!    第 2 步失败时，**新建**的源会把 schema 删掉（不留"库里有、登记没有"的半截）；
//!    重建的源保留 schema（旧登记还在，下次重建覆盖即可），只把原因交回面板。
//!
//! 移除相反：`DROP SCHEMA` 成功才删登记行（schema 删失败就不动登记，见 spec §8）。

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use engine::duckdb::file_source::Draft;
use engine::persistence::analysis_file_sources::{self, FileSourceRow};

/// 一次性任务号：面板用它认领**自己那次**加源的回执。
static NEXT_JOB: AtomicU64 = AtomicU64::new(1);

/// 未取走的回执：`(任务号, 回执文案, 是否成功)`。
static OUTCOMES: Mutex<Vec<(u64, String, bool)>> = Mutex::new(Vec::new());

/// 提交一次「装文件源」。返回任务号（面板的泵按它认领回执）。
///
/// `existing_id`：重建时传登记行 id（新建传 `None`；同 schema 已有登记时也会自动认领）。
pub fn submit_install(
    project_root: PathBuf,
    draft: Draft,
    replace: bool,
    existing_id: Option<String>,
) -> u64 {
    let job = NEXT_JOB.fetch_add(1, Ordering::Relaxed);
    let job_for_worker = job;
    let label = display_label(&draft);
    std::thread::Builder::new()
        .name("rds-file-source-install".to_string())
        // 物化档 CTAS 与载入 / 归档同档：大文件会深递归
        .stack_size(16 * 1024 * 1024)
        .spawn(move || {
            let outcome = install(&project_root, &draft, replace, existing_id.as_deref());
            let (note, ok) = match outcome {
                Ok(note) => (note, true),
                Err(reason) => (
                    crate::services::source_errors::explain(
                        &format!("加源失败（{label}）"),
                        &reason,
                    ),
                    false,
                ),
            };
            push(job_for_worker, note, ok);
        })
        .ok();
    job
}

/// 提交一次「按编辑器里的 SQL 装文件源」（第 3 步手改过之后走这条）。
///
/// 与 [`submit_install`] 的区别只在引擎侧：执行的是用户眼前那段 SQL，
/// 产物清单以执行后 `information_schema` 的真实枚举为准。
pub fn submit_install_sql(
    project_root: PathBuf,
    draft: Draft,
    sql: String,
    replace: bool,
    existing_id: Option<String>,
) -> u64 {
    let job = NEXT_JOB.fetch_add(1, Ordering::Relaxed);
    let job_for_worker = job;
    let label = display_label(&draft);
    std::thread::Builder::new()
        .name("rds-file-source-install-sql".to_string())
        .stack_size(16 * 1024 * 1024)
        .spawn(move || {
            let outcome = install_sql(&project_root, &draft, &sql, replace, existing_id.as_deref());
            let (note, ok) = match outcome {
                Ok(note) => (note, true),
                Err(reason) => (
                    crate::services::source_errors::explain(
                        &format!("加源失败（{label}）"),
                        &reason,
                    ),
                    false,
                ),
            };
            push(job_for_worker, note, ok);
        })
        .ok();
    job
}

/// 提交一次「移除文件源」。
pub fn submit_remove(
    project_root: PathBuf,
    id: String,
    schema: String,
    display_name: String,
) -> u64 {
    let job = NEXT_JOB.fetch_add(1, Ordering::Relaxed);
    let job_for_worker = job;
    let label = display_name.clone();
    std::thread::Builder::new()
        .name("rds-file-source-remove".to_string())
        .stack_size(16 * 1024 * 1024)
        .spawn(move || {
            let outcome = remove(&project_root, &id, &schema);
            let (note, ok) = match outcome {
                Ok(note) => (note, true),
                Err(reason) => (
                    crate::services::source_errors::explain(
                        &format!("移除文件源「{label}」失败"),
                        &reason,
                    ),
                    false,
                ),
            };
            push(job_for_worker, note, ok);
        })
        .ok();
    job
}

/// 取走某个任务号的回执（没有就 `None`）。取走即出队：回执只播一次。
pub fn take_for(job: u64) -> Option<(String, bool)> {
    let mut outcomes = OUTCOMES
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let index = outcomes.iter().position(|(id, _, _)| *id == job)?;
    let (_, note, ok) = outcomes.remove(index);
    Some((note, ok))
}

fn push(job: u64, note: String, ok: bool) {
    let mut outcomes = OUTCOMES
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    outcomes.push((job, note, ok));
}

fn display_label(draft: &Draft) -> String {
    if draft.name.trim().is_empty() {
        draft.schema.clone()
    } else {
        draft.name.clone()
    }
}

/// 真活儿：装 schema → 写登记。返回给人看的回执。
pub fn install(
    project_root: &Path,
    draft: &Draft,
    replace: bool,
    existing_id: Option<&str>,
) -> Result<String, String> {
    let objects = engine::duckdb::file_source::install(draft, replace)?;
    let sql = engine::duckdb::file_source::plan(draft);
    finish(project_root, draft, &sql, objects, replace, existing_id)
}

/// 真活儿（手改 SQL 版）：按编辑器里的 SQL 装 → 写登记。
pub fn install_sql(
    project_root: &Path,
    draft: &Draft,
    sql: &str,
    replace: bool,
    existing_id: Option<&str>,
) -> Result<String, String> {
    let objects = engine::duckdb::file_source::run_sql(&draft.schema, sql, replace)?;
    finish(project_root, draft, sql, objects, replace, existing_id)
}

/// 两条装入口共用的收尾：登记 → 回执；登记失败时按新建 / 重建分别处置。
fn finish(
    project_root: &Path,
    draft: &Draft,
    sql: &str,
    objects: Vec<engine::duckdb::file_source::InstalledObject>,
    replace: bool,
    existing_id: Option<&str>,
) -> Result<String, String> {
    let options_json =
        serde_json::to_string(draft).map_err(|error| format!("选项序列化失败：{error}"))?;
    let table_count = objects.len() as i64;
    let label = display_label(draft);

    let registered = register(
        project_root,
        draft,
        &options_json,
        sql,
        table_count,
        existing_id,
    );
    let note = match registered {
        Ok(()) => format!(
            "已挂载到会话库 `{}`：{table_count} 张对象（{} 个文件，退出即失）",
            draft.schema,
            draft
                .effective_groups()
                .map(|group| group.selected_count())
                .sum::<usize>()
        ),
        Err(reason) => {
            // 新建源：登记失败就把刚建的 schema 删掉，别留"库里有、面板没有"的半截
            if !replace {
                let _ = engine::duckdb::file_source::uninstall(&draft.schema);
                return Err(format!("{reason}；已回滚 schema `{}`", draft.schema));
            }
            return Err(format!(
                "{reason}；schema `{}` 已按计划重建，但登记没更新（旧登记仍在），请重试",
                draft.schema
            ));
        }
    };
    Ok(format!("{note}：{label}"))
}

fn register(
    project_root: &Path,
    draft: &Draft,
    options_json: &str,
    sql: &str,
    table_count: i64,
    existing_id: Option<&str>,
) -> Result<(), String> {
    let conn = analysis_file_sources::open_in_project(project_root)
        .map_err(|error| format!("打开项目库失败：{error}"))?;
    let row = existing_id
        .map(|id| analysis_file_sources::find(&conn, id))
        .transpose()
        .map_err(|error| error.to_string())?
        .flatten()
        .or_else(|| {
            analysis_file_sources::find_by_schema(&conn, &draft.schema)
                .ok()
                .flatten()
        });

    match row {
        Some(existing) => {
            analysis_file_sources::update(
                &conn,
                &existing.id,
                Some(draft.name.as_str()),
                Some(options_json),
                Some(table_count),
            )
            .map_err(|error| error.to_string())
            .and_then(|hit| {
                if hit {
                    Ok(())
                } else {
                    Err("登记行在更新前被删掉了".to_string())
                }
            })?;
            analysis_file_sources::set_sql(&conn, &existing.id, sql)
                .map_err(|error| error.to_string())?;
            Ok(())
        }
        None => {
            let mut new_row = FileSourceRow::new(
                &draft.name,
                &draft.schema,
                draft.roots.clone(),
                options_json,
            );
            new_row.table_count = table_count;
            new_row.sql_text = sql.to_string();
            analysis_file_sources::insert(&conn, &new_row).map_err(|error| error.to_string())
        }
    }
}

/// 真活儿：先删 schema，成功再删登记（失败不删行）。
pub fn remove(project_root: &Path, id: &str, schema: &str) -> Result<String, String> {
    // 先清点：`uninstall` 是 `DROP SCHEMA … CASCADE`，里面可能还有用户手建的视图 / 表。
    // 删之前把数量取出来，回执里写清"删了几个"（拿不到清单不算失败，照删）。
    let doomed = engine::duckdb::file_source::list_objects(schema)
        .map(|objects| objects.len())
        .unwrap_or(0);
    engine::duckdb::file_source::uninstall(schema)?;
    let conn = analysis_file_sources::open_in_project(project_root)
        .map_err(|error| format!("分析库已删，但打开项目库失败：{error}"))?;
    match analysis_file_sources::delete(&conn, id) {
        Ok(true) => Ok(format!(
            "已移除文件源 `{schema}`：删掉 {doomed} 个对象（源文件没动）"
        )),
        // 行已经不在：schema 也删干净了，按成功算（幂等）
        Ok(false) => Ok(format!(
            "schema `{schema}` 已删（{doomed} 个对象；登记行此前已不在）"
        )),
        Err(error) => Err(format!("schema 已删，但登记行删除失败：{error}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine::duckdb::file_source::{Draft, GroupDraft, GroupKind, SourceFile};

    #[test]
    fn outcomes_are_claimed_by_job_once() {
        {
            let mut outcomes = OUTCOMES.lock().unwrap_or_else(|e| e.into_inner());
            outcomes.clear();
            outcomes.push((1, "已写入分析库".to_string(), true));
            outcomes.push((2, "加源失败".to_string(), false));
        }
        let first = take_for(1).expect("1 号回执应当还在");
        assert!(first.1);
        assert!(take_for(1).is_none(), "回执只播一次");
        let second = take_for(2).expect("2 号回执应当还在");
        assert!(!second.1);
        assert!(take_for(3).is_none(), "没提交过的任务号不该有回执");
    }

    #[test]
    fn label_falls_back_to_schema() {
        let mut draft = Draft::empty();
        draft.schema = "src_demo".to_string();
        assert_eq!(display_label(&draft), "src_demo");
        draft.name = "销售月报".to_string();
        assert_eq!(display_label(&draft), "销售月报");
    }

    #[test]
    fn label_and_counts_come_from_the_draft_not_the_scan() {
        let mut draft = Draft::empty();
        draft.name = "日志".to_string();
        draft.schema = "src_logs".to_string();
        draft.groups = vec![GroupDraft::new(
            GroupKind::Text,
            vec![SourceFile {
                path: r"D:\logs\a.log".to_string(),
                size: 10,
            }],
        )];
        assert_eq!(display_label(&draft), "日志");
        assert_eq!(draft.effective_groups().count(), 1);
    }
}
