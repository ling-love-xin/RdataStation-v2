//! 内置文件源（`project` / `global`）的**资产清单 → 挂载**。
//!
//! 与用户文件源（[`super::file_source_jobs`]）的分工：
//! - 用户源：用户选了哪些文件/目录 → `Draft`；本模块不管；
//! - 内置源：资产是**项目/全局资产登记册**里的结构化资产，用户没得选，
//!   只有「挂 / 不挂」和「视图范围」（最新版 / 全部版本 / 合并一张）。
//!
//! 口径（`add-source-spec.md` §4.1，v4）：
//! - 对象建在会话实例 `memory` 的 `project` / `global` schema，退出即失；
//! - 只出视图（内置源不物化）：`P_` / `G_` + 资产文件名 stem；
//! - 默认一个资产一张视图、只取最新版；
//! - 表型资产（`cas:<sha>` 的 parquet 快照）也算「文件」：全局侧一并读快照，
//!   项目侧的表资产是项目分析库里的表，不进文件层（在「分析库」节点下）。
//!
//! 顺序固定「先 DuckDB 后登记」不适用：内置源不写 `analysis_file_sources`
//! （它们的 schema 是保留字，登记行只服务用户源），所以这里只有引擎一步。

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use engine::duckdb::file_source::{
    BuiltinAsset, BuiltinFile, BuiltinPlanItem, BuiltinScope, GroupKind, merge_same_name,
    plan_builtin,
};

/// 项目内置源的 schema（保留字，不可移除）。
pub const PROJECT_SCHEMA: &str = "project";
/// 全局内置源的 schema（保留字，不可移除）。
pub const GLOBAL_SCHEMA: &str = "global";

/// 面板「上次挂载 M 张」用的回执。
static NEXT_JOB: AtomicU64 = AtomicU64::new(1);
static OUTCOMES: Mutex<Vec<(u64, String, bool)>> = Mutex::new(Vec::new());

/// 提交一次「挂载内置源」。
///
/// scope = None 表示「按上次挂载用的范围」：读登记行里的 scope 偏好，
/// 没登记过就回默认（只取最新版）。右键菜单选档时传 Some(..)，那是显式覆盖。
pub fn submit_mount(
    schema: String,
    project_root: Option<PathBuf>,
    scope: Option<BuiltinScope>,
    display: Option<String>,
) -> u64 {
    let scope = scope.unwrap_or_else(|| match project_root.as_deref() {
        Some(root) => saved_scope(root, &schema),
        None => BuiltinScope::default(),
    });
    let job = NEXT_JOB.fetch_add(1, Ordering::Relaxed);
    let schema_for_worker = schema.clone();
    std::thread::Builder::new()
        .name(format!("rds-builtin-source-{schema}"))
        .stack_size(16 * 1024 * 1024)
        .spawn(move || {
            let outcome = mount(
                &schema_for_worker,
                project_root.as_deref(),
                scope,
                display.as_deref(),
            );
            let (note, ok) = match outcome {
                Ok(note) => (note, true),
                Err(reason) => (
                    crate::services::source_errors::explain(
                        &format!("挂载 `{schema_for_worker}` 失败"),
                        &reason,
                    ),
                    false,
                ),
            };
            push(job, note, ok);
        })
        .ok();
    job
}

/// 提交一次「卸载内置源」。
pub fn submit_unmount(schema: String) -> u64 {
    let job = NEXT_JOB.fetch_add(1, Ordering::Relaxed);
    let schema_for_worker = schema.clone();
    std::thread::Builder::new()
        .name(format!("rds-builtin-source-drop-{schema}"))
        .stack_size(16 * 1024 * 1024)
        .spawn(move || {
            let (note, ok) = match unmount(&schema_for_worker) {
                Ok(note) => (note, true),
                Err(reason) => (
                    crate::services::source_errors::explain(
                        &format!("卸载 `{schema_for_worker}` 失败"),
                        &reason,
                    ),
                    false,
                ),
            };
            push(job, note, ok);
        })
        .ok();
    job
}

/// 取走某个任务号的回执（取走即出队）。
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

/// 内置源上次挂载用的范围（存在登记行 `options_json` 的 `scope` 键里）。
///
/// 没登记 / 没这个键 / JSON 坏了 → 默认（只取最新版）。范围是偏好不是真相：
/// 读不懂就回默认，不让挂载因为偏好坏了而失败。
pub fn saved_scope(project_root: &Path, schema: &str) -> BuiltinScope {
    use engine::persistence::analysis_file_sources as registry;
    let Some(row) = registry::open_in_project(project_root)
        .ok()
        .and_then(|db| registry::find_by_schema(&db, schema).ok().flatten())
    else {
        return BuiltinScope::default();
    };
    serde_json::from_str::<serde_json::Value>(&row.options_json)
        .ok()
        .and_then(|value| {
            value
                .get("scope")
                .and_then(|scope| scope.as_str())
                .map(BuiltinScope::from_str)
        })
        .unwrap_or_default()
}

/// 记住这次挂载用的范围；内置源不写登记的规矩**只让位给"偏好"**这一件事。
///
/// `display` 是面板此刻显示的名字：首次落行时用它，避免写死另一份默认名口径。
pub fn remember_scope(
    project_root: &Path,
    schema: &str,
    scope: BuiltinScope,
    display: Option<&str>,
) -> Result<(), String> {
    use engine::persistence::analysis_file_sources as registry;
    let db = registry::open_in_project(project_root).map_err(|error| error.to_string())?;
    let options = format!("{{\"scope\":\"{}\"}}", scope.as_str());
    match registry::find_by_schema(&db, schema).map_err(|error| error.to_string())? {
        Some(row) => {
            registry::update(&db, &row.id, None, Some(&options), None)
                .map_err(|error| error.to_string())?;
        }
        None => {
            let name = display
                .map(str::to_string)
                .unwrap_or_else(|| default_display(schema));
            let mut row = registry::FileSourceRow::new(&name, schema, Vec::new(), &options);
            row.table_count = 0;
            registry::insert(&db, &row).map_err(|error| error.to_string())?;
        }
    }
    Ok(())
}

/// 没有面板名可借时的兜底显示名（内置源首落行且调用方没给名字）。
fn default_display(schema: &str) -> String {
    match schema {
        PROJECT_SCHEMA => "项目文件".to_string(),
        _ => "全局资产".to_string(),
    }
}
/// 挂载：清单 → 计划 → 执行（`replace = true`：内置源按定义重建）。
pub fn mount(
    schema: &str,
    project_root: Option<&Path>,
    scope: BuiltinScope,
    display: Option<&str>,
) -> Result<String, String> {
    let (sql, items) = plan(schema, project_root, scope)?;
    let objects = engine::duckdb::file_source::run_sql(schema, &sql, true)?;
    let views = objects.iter().filter(|object| object.is_view()).count();
    // 记住这次用的范围（与用户文件源「源定义持久」一致：下次挂载按上次的来）。
    // 写登记失败不算挂载失败——视图已经建好了，这里只记一条 warn。
    if let Some(root) = project_root
        && let Err(reason) = remember_scope(root, schema, scope, display)
    {
        tracing::warn!("记住内置源范围失败（挂载本身已成功）：{reason}");
    }
    Ok(format!(
        "已挂载到会话库 `memory`：`{schema}` 下 {} 张视图（{} 个资产，退出即失）：{}",
        views,
        items.len(),
        items
            .iter()
            .map(|item| item.table.as_str())
            .take(6)
            .collect::<Vec<_>>()
            .join("、")
    ))
}

/// 卸载：删 schema（内置源不写登记，所以只有引擎一步）。
pub fn unmount(schema: &str) -> Result<String, String> {
    engine::duckdb::file_source::uninstall(schema)?;
    Ok(format!(
        "已卸载 `{schema}`（会话库里的视图删了，资产本体没动）"
    ))
}

/// 改内置源的**显示名**（`project` / `global`）。
///
/// 内置源平常不写登记（schema 是保留字，资产来自登记册 / 全局库），但"改名字"需要一个
/// 落脚处，所以第一次改名时**现建一条登记行**（`roots` 空、`sql_text` 空——它不代表
/// "能加源"，只是名字的家）；之后面板 `collect` 有登记就用登记的名字。
///
/// 只改显示名，不动 `schema_name`：schema 是 SQL 引用名（`project.P_x`），改名要连带
/// `ALTER`/重建视图，不在这件事的范围内。
pub fn rename(project_root: &Path, schema: &str, display: &str) -> Result<String, String> {
    use engine::persistence::analysis_file_sources as registry;

    let wanted = display.trim();
    if wanted.is_empty() {
        return Err("名字不能为空".to_string());
    }
    if !matches!(schema, PROJECT_SCHEMA | GLOBAL_SCHEMA) {
        return Err(format!("内置源只有 `project` / `global`，收到 `{schema}`"));
    }
    let db = registry::open_in_project(project_root).map_err(|error| error.to_string())?;
    match registry::find_by_schema(&db, schema).map_err(|error| error.to_string())? {
        Some(row) => {
            if row.display_name == wanted {
                return Ok(wanted.to_string());
            }
            registry::update(&db, &row.id, Some(wanted), None, None)
                .map_err(|error| error.to_string())?;
        }
        None => {
            let mut row = registry::FileSourceRow::new(
                wanted,
                schema,
                Vec::new(),
                &format!("{{\"scope\":\"{}\"}}", BuiltinScope::default().as_str()),
            );
            row.table_count = 0;
            registry::insert(&db, &row).map_err(|error| error.to_string())?;
        }
    }
    Ok(wanted.to_string())
}
/// 清单 + 计划（纯计算 + 只读登记册，可单测）。
pub fn plan(
    schema: &str,
    project_root: Option<&Path>,
    scope: BuiltinScope,
) -> Result<(String, Vec<BuiltinPlanItem>), String> {
    let assets = match schema {
        PROJECT_SCHEMA => {
            let root =
                project_root.ok_or_else(|| "没有打开项目：`project` 源要用项目根".to_string())?;
            project_assets(root, scope)?
        }
        GLOBAL_SCHEMA => global_assets(scope)?,
        other => return Err(format!("内置源只有 `project` / `global`，收到 `{other}`")),
    };
    plan_builtin(schema, &merge_same_name(assets), scope)
}

fn runtime() -> Result<&'static tokio::runtime::Runtime, String> {
    crate::services::nav_runtime::bridge_runtime().map_err(|error| error.to_string())
}

/// 项目资产 → 待建视图。结构化文件资产按 `resources/<副本>` 读；
/// 引用型（`payload_mode = reference`）按源路径读；表型资产不进文件层。
fn project_assets(root: &Path, scope: BuiltinScope) -> Result<Vec<BuiltinAsset>, String> {
    let db = ProjectPaths::new(root).project_db();
    let rt = runtime()?;
    let resources = rt
        .block_on(async move {
            let pool = ProjectSqlitePool::new(db, 1).await?;
            let store = AnalyticsResourceStore::new(std::sync::Arc::new(pool));
            store.list_alive_resources().await
        })
        .map_err(|error| format!("读项目登记册失败：{error}"))?;

    let mut out: Vec<BuiltinAsset> = Vec::new();
    for row in &resources {
        if row.analytics_table.is_some() {
            // 项目表资产的本体是分析库里的表（不是文件），文件层不给第二份身份
            continue;
        }
        if row.structured == Some(0) {
            continue;
        }
        let Some(path) = project_payload_path(root, row) else {
            continue;
        };
        let form = engine::duckdb::file_source::classify(std::path::Path::new(&path));
        if !is_file_form(form) {
            continue;
        }
        let mut files = vec![BuiltinFile {
            path,
            version: row.version,
        }];
        if scope == BuiltinScope::AllVersions {
            // 历史版本按需物化（只读）：`version_file` 命中不了就跳过这一版
            if let Ok(Some(copy)) = rt.block_on(analytics_resource::version_file(
                root.to_path_buf(),
                &row.id,
                row.version,
            )) && let Some(text) = copy.to_str()
                && text != files[0].path
            {
                files.insert(
                    0,
                    BuiltinFile {
                        path: text.to_string(),
                        version: row.version,
                    },
                );
            }
        }
        out.push(BuiltinAsset {
            name: row.name.clone(),
            form,
            files,
        });
    }
    Ok(out)
}

/// 全局资产 → 待建视图：文件资产读 `system/resources/<rel>`，
/// 表型资产读 CAS 里的 parquet 快照（都是「最新版」）。
fn global_assets(scope: BuiltinScope) -> Result<Vec<BuiltinAsset>, String> {
    let rt = runtime()?;
    let resources = rt
        .block_on(async move {
            let store = analytics_resource::global::GlobalInstanceStore::production().await?;
            analytics_resource::global::list_global_resources(&store)
        })
        .map_err(|error| format!("读全局登记册失败：{error}"))?;

    let system = engine::migration::get_system_dir().map_err(|error| error.to_string())?;
    let mut out: Vec<BuiltinAsset> = Vec::new();
    for row in &resources {
        if let Some(table) = row.analytics_table.as_deref() {
            // 表型资产：parquet 快照在 CAS，`read_expr` 就是 `read_parquet('<blob>')`
            if let Some(expr) = table_asset_expr(table) {
                out.push(BuiltinAsset {
                    name: row.name.clone(),
                    form: GroupKind::Parquet,
                    files: vec![BuiltinFile {
                        path: expr,
                        version: row.version,
                    }],
                });
            }
            continue;
        }
        if row.structured == Some(0) {
            continue;
        }
        let Some(rel) = row.file_rel_path.as_deref() else {
            continue;
        };
        let path = system
            .join("resources")
            .join(rel)
            .to_string_lossy()
            .to_string();
        let form = engine::duckdb::file_source::classify(std::path::Path::new(&path));
        if !is_file_form(form) {
            continue;
        }
        // 全局侧历史版本不在此列（全局版本要经 manifest 取回，属版本对话框的事）
        let _ = scope;
        out.push(BuiltinAsset {
            name: row.name.clone(),
            form,
            files: vec![BuiltinFile {
                path,
                version: row.version,
            }],
        });
    }
    Ok(out)
}

/// 表型资产的 parquet 读表达式（CAS 缺 blob 时 `None`，这一个资产就跳过）。
fn table_asset_expr(analytics_table: &str) -> Option<String> {
    let sha = analytics_resource::table_asset::analytics_table_ref_sha256(analytics_table)?;
    let cas = analytics_resource::table_asset::parquet::system_table_cas().ok()?;
    if !cas.has(sha) {
        return None;
    }
    cas.read_expr(sha).ok()
}

/// 项目资产的实际可读路径：有副本读副本，引用型读源位置，都没有就 `None`。
fn project_payload_path(
    root: &Path,
    row: &analytics_resource::AnalyticsResource,
) -> Option<String> {
    if let Some(rel) = row.file_rel_path.as_deref() {
        let copy = ProjectPaths::new(root).resources_dir().join(rel);
        if copy.is_file() {
            return Some(copy.to_string_lossy().to_string());
        }
    }
    row.source_path.clone()
}

/// 只有结构化数据文件才进内置源（文本 / 非数据不认：内置源是「能查的资产」）。
fn is_file_form(form: GroupKind) -> bool {
    matches!(
        form,
        GroupKind::Csv | GroupKind::Parquet | GroupKind::Excel | GroupKind::Json
    )
}

use analytics_resource::AnalyticsResourceStore;
use engine::persistence::project_db::ProjectSqlitePool;
use paths::ProjectPaths;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_plan_needs_builtin_schema() {
        let error = plan("src_x", None, BuiltinScope::Latest).expect_err("用户源不走内置");
        assert!(error.contains("project"), "{error}");
    }

    #[test]
    fn project_source_needs_a_project_root() {
        let error = plan(PROJECT_SCHEMA, None, BuiltinScope::Latest).expect_err("缺项目根");
        assert!(error.contains("没有打开项目"), "{error}");
    }

    #[test]
    fn scope_preference_round_trips_through_registry() {
        let root = std::env::temp_dir().join(format!(
            "rds-builtin-scope-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        // 没登记过 = 默认（只取最新版）
        assert_eq!(saved_scope(&root, PROJECT_SCHEMA), BuiltinScope::default());
        remember_scope(
            &root,
            PROJECT_SCHEMA,
            BuiltinScope::AllVersions,
            Some("项目文件"),
        )
        .expect("首次落行应成功");
        assert_eq!(
            saved_scope(&root, PROJECT_SCHEMA),
            BuiltinScope::AllVersions
        );
        // 第二次只更新偏好，不新落一行
        remember_scope(&root, PROJECT_SCHEMA, BuiltinScope::MergeAll, None).expect("更新应成功");
        assert_eq!(saved_scope(&root, PROJECT_SCHEMA), BuiltinScope::MergeAll);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn receipts_are_claimed_once() {
        {
            let mut outcomes = OUTCOMES.lock().unwrap_or_else(|e| e.into_inner());
            outcomes.clear();
            outcomes.push((11, "已挂载".to_string(), true));
        }
        assert!(take_for(11).is_some());
        assert!(take_for(11).is_none(), "回执只播一次");
    }
}
