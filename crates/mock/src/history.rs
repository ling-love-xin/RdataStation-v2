//! 运行日志与设计态（工作集 / 场景 / 生成器）的后台读写。
//!
//! # 两类数据，两个入口
//!
//! | 数据 | 入口 | 何时 |
//! | --- | --- | --- |
//! | 设计态：表 / 列 / 场景 / 自定义生成器 | [`load_workset`] · [`save_workset`] | 打开项目加载一次；编辑后静默落盘 |
//! | 运行日志：跑过什么、结果如何 | [`record`] · [`list`] · [`delete`] | 每次生成收尾追加一条 |
//!
//! 运行日志**不存列配置**：列的真身在 `mock_table_columns`，表在库里一直都在，
//! 不需要从日志里恢复一份配置（旧版「重放整份配置」的语义已废）。
//!
//! # 为什么在 mock crate 内
//!
//! 落点是 `{项目}/.RSmeta/project.db`（迁移 055，读写见 [`crate::persistence`]），
//! 而「项目根在哪」只有宿主知道。宿主因此只回答这一个问题（`MockHost::project_root`），
//! 取数、组装、写入全部在本 crate 内完成。
//!
//! # 线程边界
//!
//! 打开项目库（文件 I/O）与 SQLite 读写都在**后台线程**上跑：面板用
//! `cx.background_executor().spawn` 包住 [`drive`]，渲染期零 I/O。
//!
//! 为什么要自己进一次 tokio 运行时：项目库的打开与读写走 `tokio`，
//! 而 GPUI 后台线程没有 reactor，直接 `.await` 会在「没有 reactor」处 panic。

use std::path::Path;

use chrono::{DateTime, Utc};
use engine::persistence::project_db::ProjectDatabaseManager;
use serde_json::Value;
use uuid::Uuid;

use crate::mock_view::{MockJobDone, MockJobKind, MockTableConfig};
use crate::models::Locale;
use crate::persistence::{MockRunLog, MockStore, WorksetSnapshot};

/// 面板一次读多少条运行日志（时间倒序）。
pub const HISTORY_LIMIT: u32 = 20;

/// 库里最多留多少条运行日志（超出按时间裁掉最旧的）。
pub const RUN_LOG_KEEP: u32 = 200;

/// 打开项目库时的连接池大小（与 `data_source_service` / `workspace_loader` 同口径）。
const SQLITE_POOL_SIZE: usize = 4;

/// 一次运行属于哪一类（决定日志里是表名还是场景名）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunKind {
    /// 单表生成
    Table,
    /// 场景（多表）生成
    Scene,
}

impl RunKind {
    /// 库里存的值。
    pub fn as_str(self) -> &'static str {
        match self {
            RunKind::Table => "table",
            RunKind::Scene => "scene",
        }
    }
}

/// 一次生成运行的结局。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunOutcome {
    /// 成功：本次生成行数 + 耗时（毫秒）
    Succeeded { rows: u32, elapsed_ms: u32 },
    /// 失败：给用户看的原因（原样入库，历史行会显示它）
    Failed { reason: String },
}

/// 一次生成运行的记录请求（面板在任务收尾时组装）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunRecord {
    pub kind: RunKind,
    /// 单表运行：目标表名；场景运行：`None`
    pub table_name: Option<String>,
    /// 场景运行：场景名；单表运行：`None`
    pub scene_name: Option<String>,
    /// 计划行数（失败时历史行仍能显示「计划 N 行」）
    pub row_count: u32,
    pub outcome: RunOutcome,
    pub seed: Option<u32>,
    pub locale: String,
}

impl RunRecord {
    /// 从表配置、任务种类与结局组装；**没有产出的运行返回 `None`**：
    ///
    /// - 出口类（落库 / 导出 / 草稿箱）不产新配置，记了只是重复上一条；
    /// - 用户主动取消的运行没有数据，记下来只会把真记录挤掉。
    pub fn of(
        draft: &MockTableConfig,
        kind: &MockJobKind,
        result: &Result<MockJobDone, String>,
    ) -> Option<Self> {
        let (run_kind, table_name, scene_name, planned, seed, locale) = match kind {
            MockJobKind::Generate => (
                RunKind::Table,
                Some(draft.table_name.trim().to_string()),
                None,
                draft.options.rows,
                draft.options.seed,
                locale_token(&draft.options.locale),
            ),
            MockJobKind::Scenario(template) => (
                RunKind::Scene,
                None,
                Some(template.name.clone()),
                template.tables.iter().map(|table| table.row_count).sum(),
                template.seed,
                template.locale.clone(),
            ),
            _ => return None,
        };
        let outcome = match result {
            Ok(MockJobDone::Generated(info)) => RunOutcome::Succeeded {
                rows: info.row_count,
                elapsed_ms: info.elapsed_ms,
            },
            // 场景：行数 = 各表生成行数之和；耗时 = 各表生成耗时之和（无独立总耗时）
            Ok(MockJobDone::ScenarioGenerated { tables, .. }) => RunOutcome::Succeeded {
                rows: tables.iter().map(|table| table.row_count).sum(),
                elapsed_ms: tables.iter().map(|table| table.elapsed_ms).sum(),
            },
            Err(reason) if reason.contains("取消") => return None,
            Err(reason) => RunOutcome::Failed {
                reason: reason.clone(),
            },
            Ok(_) => return None,
        };
        Some(Self {
            kind: run_kind,
            table_name,
            scene_name,
            row_count: planned,
            outcome,
            seed,
            locale,
        })
    }
}

/// 记录请求 → 库里的一行（纯函数，单测锁住映射）。
pub fn run_log_of(record: &RunRecord, now: DateTime<Utc>) -> MockRunLog {
    let (status, error_message, generated_rows, elapsed_ms) = match &record.outcome {
        RunOutcome::Succeeded { rows, elapsed_ms } => (
            "success",
            None,
            Some(i64::from(*rows)),
            Some(i64::from(*elapsed_ms)),
        ),
        RunOutcome::Failed { reason } => ("failed", Some(reason.clone()), None, None),
    };
    MockRunLog {
        id: Uuid::new_v4().to_string(),
        kind: record.kind.as_str().to_string(),
        table_name: record.table_name.clone(),
        scene_name: record.scene_name.clone(),
        row_count: i64::from(record.row_count),
        generated_rows,
        elapsed_ms,
        status: status.to_string(),
        error_message,
        // seed 是 u32：按位存进 i64 列，读回时按位还原（u32::MAX 也不会丢）
        seed: record.seed.map(i64::from),
        locale: Some(record.locale.clone()),
        created_at: Some(now.to_rfc3339()),
    }
}

/// 追加一条运行日志，并返回**写之后**的日志列表。
pub async fn record(
    project_root: &Path,
    record: &RunRecord,
    limit: u32,
) -> Result<Vec<MockRunLog>, String> {
    let store = open_store(project_root).await?;
    let log = run_log_of(record, Utc::now());
    store
        .append_run(&log, RUN_LOG_KEEP)
        .await
        .map_err(|e| format!("写入运行日志失败：{e}"))?;
    read_runs(&store, limit).await
}

/// 只读日志列表（打开面板 / 切换项目时用）。
pub async fn list(project_root: &Path, limit: u32) -> Result<Vec<MockRunLog>, String> {
    let store = open_store(project_root).await?;
    read_runs(&store, limit).await
}

/// 删一条运行日志，并返回**删之后**的列表。
pub async fn delete(
    project_root: &Path,
    run_id: &str,
    limit: u32,
) -> Result<Vec<MockRunLog>, String> {
    let store = open_store(project_root).await?;
    store
        .delete_run(run_id)
        .await
        .map_err(|e| format!("删除运行日志失败：{e}"))?;
    read_runs(&store, limit).await
}

/// 读完整设计态（打开项目 / 切项目时用）。
pub async fn load_workset(project_root: &Path) -> Result<WorksetSnapshot, String> {
    let store = open_store(project_root).await?;
    store
        .load()
        .await
        .map_err(|e| format!("读取 Mock 工作集失败：{e}"))
}

/// 整体覆盖设计态（编辑后静默落盘）。
pub async fn save_workset(project_root: &Path, snapshot: WorksetSnapshot) -> Result<(), String> {
    let store = open_store(project_root).await?;
    store
        .save(&snapshot)
        .await
        .map_err(|e| format!("保存 Mock 工作集失败：{e}"))
}

async fn read_runs(store: &MockStore, limit: u32) -> Result<Vec<MockRunLog>, String> {
    store
        .list_runs(limit)
        .await
        .map_err(|e| format!("读取运行日志失败：{e}"))
}

async fn open_store(project_root: &Path) -> Result<MockStore, String> {
    let manager = ProjectDatabaseManager::open(project_root, SQLITE_POOL_SIZE)
        .await
        .map_err(|e| format!("打开项目库失败：{e}"))?;
    Ok(MockStore::new(manager.sqlite_pool()))
}

/// 在后台线程上把一件异步动作用跑完（自备 tokio 运行时，理由见模块文档）。
///
/// 调用方是**已落到后台的执行器**（面板用 `background_executor().spawn` 包住这里），
/// 因此 `block_on` 阻塞的是后台线程，不是 UI 线程。
pub fn drive<T>(future: impl std::future::Future<Output = Result<T, String>>) -> Result<T, String> {
    let runtime = tokio::runtime::Runtime::new().map_err(|e| format!("创建后台运行时失败：{e}"))?;
    runtime.block_on(future)
}

/// 语言 → 入库值（`ZH_CN` 这类 token，由 serde 的枚举值决定，不另维护一张表）。
pub fn locale_token(locale: &Locale) -> String {
    serde_json::to_value(locale)
        .ok()
        .and_then(|value| value.as_str().map(str::to_string))
        .unwrap_or_else(|| "ZH_CN".to_string())
}

/// 入库值 → 语言；认不出的（旧版本新增的语言）回 `None`，由调用方退默认。
pub fn locale_of(token: &str) -> Option<Locale> {
    serde_json::from_value(Value::String(token.to_string())).ok()
}

/// 历史行的时间标签（`12-22 18:30`）。
///
/// 历史行只有 280px 宽，完整时间戳会把表名挤没。
pub fn time_label(raw: &str) -> String {
    match DateTime::parse_from_rfc3339(raw) {
        Ok(stamp) => stamp.format("%m-%d %H:%M").to_string(),
        Err(_) => raw.to_string(),
    }
}
