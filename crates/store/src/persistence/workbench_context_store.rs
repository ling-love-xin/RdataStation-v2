//! 工作台上下文持久化模块
//!
//! 负责工作台布局、面板状态、编辑器内容等上下文信息的持久化

use std::sync::Arc;

use rusqlite::{Connection, OptionalExtension, params};

use crate::persistence::global_db::GlobalSqlitePool;
use shared::error::{CoreError, StorageError};

/// 工作台面板类型
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PanelType {
    Navigator,
    Editor,
    Result,
    Output,
    Properties,
}

impl std::fmt::Display for PanelType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PanelType::Navigator => write!(f, "navigator"),
            PanelType::Editor => write!(f, "editor"),
            PanelType::Result => write!(f, "result"),
            PanelType::Output => write!(f, "output"),
            PanelType::Properties => write!(f, "properties"),
        }
    }
}

impl std::str::FromStr for PanelType {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "navigator" => Ok(PanelType::Navigator),
            "editor" => Ok(PanelType::Editor),
            "result" => Ok(PanelType::Result),
            "output" => Ok(PanelType::Output),
            "properties" => Ok(PanelType::Properties),
            _ => Err(format!("Unknown panel type: {}", s)),
        }
    }
}

/// 工作台布局状态
#[derive(Debug, Clone)]
pub struct WorkbenchLayout {
    /// 布局 ID
    pub id: String,
    /// 连接 ID
    pub connection_id: String,
    /// 面板布局配置（JSON）
    pub panel_config: String,
    /// 活动面板
    pub active_panel: String,
    /// 侧边栏是否可见
    pub sidebar_visible: bool,
    /// 底栏是否可见
    pub bottom_bar_visible: bool,
    /// 更新时间
    pub updated_at_ms: u64,
}

/// 编辑器上下文
///
/// 注意：含 `f32`（结果区高度）→ 只派 `PartialEq`，不派 `Eq`。
#[derive(Debug, Clone, PartialEq)]
pub struct EditorContext {
    /// 编辑器 ID（有路径的文档用路径键，见 `editor::persist::session_id_for_path`）
    pub id: String,
    /// 连接 ID
    pub connection_id: String,
    /// 编辑器模式（`text` / `sql` / `analysis`；旧库补列时默认 `sql`）
    ///
    /// 模式是**文档属性**（见编辑器架构 §2），重启后要不丢，就得和光标一起落库。
    pub mode: String,
    /// 【B13】执行通道（`source` / `accelerated` / `federated`；旧库补列时默认 `source`）
    ///
    /// 与模式同属**文档属性**：它决定“这条 SQL 在哪儿跑”（源库 / 本地加速副本 / 联邦），
    /// 重启后不能静静回退到源库——那会让用户以为自己还在看加速副本。
    pub channel: String,
    /// 编辑器内容
    pub content: String,
    /// 光标位置
    pub cursor_position: usize,
    /// 选中范围
    pub selection_start: Option<usize>,
    pub selection_end: Option<usize>,
    /// 【T2c-6】工具栏自定义布局（[`editor::toolbar::ToolbarLayout::encode`] 的编码串；
    /// 空串 = 未存过 → 恢复用默认布局）
    pub toolbar: String,
    /// 【T2c-1 余项】绑定的 schema（空串 = 未选 → 连接默认 schema）
    pub schema: String,
    /// 【T2c-4 余项】文档缩进宽度（默认 2）
    pub tab_size: usize,
    /// 【T2c-4 余项】缩进是否制表符（默认 false）
    pub hard_tabs: bool,
    /// 【遗留 #5】结果区分栏高度（rem；默认 18 = `editor::ui::RESULT_PANE_HEIGHT`）。
    /// 重启后结果区不该回到默认高度——用户拖出来的比例是**布局的一部分**。
    pub result_height: f32,
    /// 【结果集 #296】结果集列序（列名逗号串；空串 = 默认序）。
    /// 用户拖过列序后同文档重跑保持——按列名记（与列宽同口径，见 result_panel 的
    /// column_widths）。结果面板自持运行时序，重启恢复走这里。
    pub result_column_order: String,
    /// 【P1-3】结果集列宽（`列名=宽度` 逗号串；空串 = 没拖过 → 用默认档）。
    ///
    /// 与 `result_column_order` 同口径按**列名**记（隐藏列 / 列序变化后回填仍对得上）。
    /// 已知限制：列名本身若含 `,` 或 `=` 会与分隔符冲突——真遇到就整串忽略（宁可用
    /// 默认宽，也不半残地恢复出一组错宽度），与列序串的既有取舍一致。
    pub result_column_widths: String,
    /// 【列布局落盘】被隐藏的列（列名逗号串；空串 = 没隐藏过）。
    ///
    /// 与列宽 / 列序同口径按**列名**记；恢复时按名字对，对不上的列名跳过。
    pub result_column_hidden: String,
    /// 【列布局落盘】被冻结的列（列名逗号串；空串 = 没冻结过）
    pub result_column_frozen: String,
    /// 更新时间
    pub updated_at_ms: u64,
    /// 【筛选存档落盘】「保存过滤器设置」存下的那一份筛选（JSON 串；空串 = 没存过）。
    ///
    /// 为什么不跟列布局一样用逗号串：这一份带 SQL 原文（`select a, b from t`）与筛选词
    /// （用户可能写 `id in (1,2)`），逗号串必然拆错。列放在**最末**（建表与 `ensure_column`
    /// 的追加位一致），`updated_at_ms` 的列位因此不动——三处 SELECT 的既有下标不用平移。
    pub result_saved_filter: String,
}

/// 工作台上下文存储服务
///
/// 持有连接池引用，每次操作时从池中获取连接，操作完成后归还
pub struct WorkbenchContextStore {
    pool: Arc<GlobalSqlitePool>,
}

impl WorkbenchContextStore {
    /// 创建新的工作台上下文存储服务
    pub fn new(pool: Arc<GlobalSqlitePool>) -> Result<Self, CoreError> {
        let store = Self { pool };
        store.init_tables()?;
        Ok(store)
    }

    /// 获取连接（操作完成后会自动归还）
    fn with_connection<T, F: FnOnce(&Connection) -> Result<T, CoreError>>(
        &self,
        f: F,
    ) -> Result<T, CoreError> {
        let conn = self.pool.acquire_sync()?;
        f(conn.inner()?)
    }

    /// 初始化表
    fn init_tables(&self) -> Result<(), CoreError> {
        self.with_connection(|conn| {
            conn.execute(
                "CREATE TABLE IF NOT EXISTS workbench_layouts (
                    id TEXT PRIMARY KEY,
                    connection_id TEXT NOT NULL,
                    panel_config TEXT NOT NULL,
                    active_panel TEXT NOT NULL,
                    sidebar_visible INTEGER NOT NULL DEFAULT 1,
                    bottom_bar_visible INTEGER NOT NULL DEFAULT 1,
                    updated_at_ms INTEGER NOT NULL
                )",
                [],
            )
            .map_err(|e| {
                CoreError::storage(StorageError::Persistence {
                    store: "sqlite".to_string(),
                    operation: "init_workbench_layouts_table".to_string(),
                    reason: e.to_string(),
                })
            })?;

            // 【作用域收敛 2026-12-04】会话表带上 `project_id`，主键从 `id` 改为
            // `(project_id, id)`：同一个外部文件在两个项目里打开，不再互相覆盖。
            // SQLite 改不了主键，只能整表让位；旧行按用户决定丢弃（会话是便利数据，
            // 按"猜一个项目"迁移比丢弃更糟），旧表改名保留一版便于回滚。
            migrate_editor_contexts_scope(conn)?;

            conn.execute(
                "CREATE TABLE IF NOT EXISTS editor_contexts (
                    project_id TEXT NOT NULL DEFAULT '',
                    id TEXT NOT NULL,
                    connection_id TEXT NOT NULL,
                    mode TEXT NOT NULL DEFAULT 'sql',
                    channel TEXT NOT NULL DEFAULT 'source',
                    content TEXT NOT NULL,
                    cursor_position INTEGER NOT NULL DEFAULT 0,
                    selection_start INTEGER,
                    selection_end INTEGER,
                    toolbar TEXT NOT NULL DEFAULT '',
                    schema TEXT NOT NULL DEFAULT '',
                    tab_size INTEGER NOT NULL DEFAULT 2,
                    hard_tabs INTEGER NOT NULL DEFAULT 0,
                    result_height REAL NOT NULL DEFAULT 18,
                    result_column_order TEXT NOT NULL DEFAULT '',
                    result_column_widths TEXT NOT NULL DEFAULT '',
                    result_column_hidden TEXT NOT NULL DEFAULT '',
                    result_column_frozen TEXT NOT NULL DEFAULT '',
                    updated_at_ms INTEGER NOT NULL,
                    result_saved_filter TEXT NOT NULL DEFAULT '',
                    PRIMARY KEY (project_id, id)
                )",
                [],
            )
            .map_err(|e| {
                CoreError::storage(StorageError::Persistence {
                    store: "sqlite".to_string(),
                    operation: "init_editor_contexts_table".to_string(),
                    reason: e.to_string(),
                })
            })?;

            // `CREATE TABLE IF NOT EXISTS` 不会给**老库**补列，这里幂等补上（同
            // `connection_org_store::ensure_member_primary_column` 的办法：先 PRAGMA 再决定）。
            ensure_column(
                conn,
                "editor_contexts",
                "mode",
                "TEXT NOT NULL DEFAULT 'sql'",
            )?;
            // 【B13】老库也要能恢复通道（默认源库档：认不出就是源库，不冒充别的）
            ensure_column(
                conn,
                "editor_contexts",
                "channel",
                "TEXT NOT NULL DEFAULT 'source'",
            )?;
            // 【T2c-6】老库也要能存工具栏布局 / schema / 缩进（空串 = 未存过 → 恢复用默认）
            ensure_column(
                conn,
                "editor_contexts",
                "toolbar",
                "TEXT NOT NULL DEFAULT ''",
            )?;
            ensure_column(
                conn,
                "editor_contexts",
                "schema",
                "TEXT NOT NULL DEFAULT ''",
            )?;
            ensure_column(
                conn,
                "editor_contexts",
                "tab_size",
                "INTEGER NOT NULL DEFAULT 2",
            )?;
            ensure_column(
                conn,
                "editor_contexts",
                "hard_tabs",
                "INTEGER NOT NULL DEFAULT 0",
            )?;
            // 【遗留 #5】老库也要能存结果区分栏高度（默认 18rem 与 editor 默认一致）
            ensure_column(
                conn,
                "editor_contexts",
                "result_height",
                "REAL NOT NULL DEFAULT 18",
            )?;
            // 【结果集 #296】老库也要能存结果集列序（空串 = 默认序）
            ensure_column(
                conn,
                "editor_contexts",
                "result_column_order",
                "TEXT NOT NULL DEFAULT ''",
            )?;
            // 【P1-3】老库也要能存结果集列宽（空串 = 没拖过 → 用默认档）
            ensure_column(
                conn,
                "editor_contexts",
                "result_column_widths",
                "TEXT NOT NULL DEFAULT ''",
            )?;
            // 【列布局落盘】老库也要能存隐藏 / 冻结列（空串 = 没改过）
            ensure_column(
                conn,
                "editor_contexts",
                "result_column_hidden",
                "TEXT NOT NULL DEFAULT ''",
            )?;
            ensure_column(
                conn,
                "editor_contexts",
                "result_column_frozen",
                "TEXT NOT NULL DEFAULT ''",
            )?;
            // 【筛选存档落盘】老库也要能存筛选存档（空串 = 没存过）
            ensure_column(
                conn,
                "editor_contexts",
                "result_saved_filter",
                "TEXT NOT NULL DEFAULT ''",
            )?;

            Ok(())
        })
    }

    /// 保存工作台布局
    pub fn save_layout(&self, layout: &WorkbenchLayout) -> Result<(), CoreError> {
        self.with_connection(|conn| {
            conn.execute(
                "INSERT OR REPLACE INTO workbench_layouts
                 (id, connection_id, panel_config, active_panel, sidebar_visible, bottom_bar_visible, updated_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    layout.id,
                    layout.connection_id,
                    layout.panel_config,
                    layout.active_panel,
                    layout.sidebar_visible as i32,
                    layout.bottom_bar_visible as i32,
                    layout.updated_at_ms as i64,
                ],
            ).map_err(|e| CoreError::storage(StorageError::Persistence {
                store: "sqlite".to_string(),
                operation: "save_workbench_layout".to_string(),
                reason: e.to_string(),
            }))?;

            Ok(())
        })
    }

    /// 加载工作台布局
    pub fn load_layout(&self, connection_id: &str) -> Result<Option<WorkbenchLayout>, CoreError> {
        self.with_connection(|conn| {
            let mut stmt = conn.prepare(
                "SELECT id, connection_id, panel_config, active_panel, sidebar_visible, bottom_bar_visible, updated_at_ms
                 FROM workbench_layouts WHERE connection_id = ?1"
            ).map_err(|e| CoreError::storage(StorageError::Persistence {
                store: "sqlite".to_string(),
                operation: "prepare_load_workbench_layout".to_string(),
                reason: e.to_string(),
            }))?;

            let layout = stmt.query_row(params![connection_id], |row| {
                Ok(WorkbenchLayout {
                    id: row.get(0)?,
                    connection_id: row.get(1)?,
                    panel_config: row.get(2)?,
                    active_panel: row.get(3)?,
                    sidebar_visible: row.get::<_, i32>(4)? != 0,
                    bottom_bar_visible: row.get::<_, i32>(5)? != 0,
                    updated_at_ms: row.get::<_, i64>(6)? as u64,
                })
            }).optional().map_err(|e| CoreError::storage(StorageError::Persistence {
                store: "sqlite".to_string(),
                operation: "load_workbench_layout".to_string(),
                reason: e.to_string(),
            }))?;

            Ok(layout)
        })
    }

    /// 保存编辑器上下文
    ///
    /// `project_id` 是**作用域**（`""` = 未打开项目）：主键 `(project_id, id)` 让同一个
    /// 外部文件在两个项目里各存一行，互不覆盖。
    ///
    /// 用 upsert 而不是 `INSERT OR REPLACE`：`OR REPLACE` 会先删整行再插，把
    /// **结果集六列（`result_*`）** 一起写成新栈默认值（`LEGACY_RESULT_PANE_HEIGHT` +
    /// 空串），等于旧写者存在那里的布局/列宽/筛选被一次保存抹掉。新栈本来就不参与
    /// 结果集那一层，这里只更新自己拥有的列，`result_*` 交给仍然是它们主人的代码路径。
    pub fn save_editor_context(
        &self,
        project_id: &str,
        context: &EditorContext,
    ) -> Result<(), CoreError> {
        self.with_connection(|conn| {
            conn.execute(
                "INSERT INTO editor_contexts
                 (project_id, id, connection_id, mode, channel, content, cursor_position, selection_start, selection_end,
                  toolbar, schema, tab_size, hard_tabs, result_height, result_column_order, result_column_widths,
                  result_column_hidden, result_column_frozen, updated_at_ms, result_saved_filter)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20)
                 ON CONFLICT(project_id, id) DO UPDATE SET
                     connection_id   = excluded.connection_id,
                     mode            = excluded.mode,
                     channel         = excluded.channel,
                     content         = excluded.content,
                     cursor_position = excluded.cursor_position,
                     selection_start = excluded.selection_start,
                     selection_end   = excluded.selection_end,
                     toolbar         = excluded.toolbar,
                     schema          = excluded.schema,
                     tab_size        = excluded.tab_size,
                     hard_tabs       = excluded.hard_tabs,
                     updated_at_ms   = excluded.updated_at_ms",
                params![
                    project_id,
                    context.id,
                    context.connection_id,
                    context.mode,
                    context.channel,
                    context.content,
                    context.cursor_position as i64,
                    context.selection_start.map(|v| v as i64),
                    context.selection_end.map(|v| v as i64),
                    context.toolbar,
                    context.schema,
                    context.tab_size as i64,
                    context.hard_tabs as i64,
                    context.result_height,
                    context.result_column_order,
                    context.result_column_widths,
                    context.result_column_hidden,
                    context.result_column_frozen,
                    context.updated_at_ms as i64,
                    context.result_saved_filter,
                ],
            ).map_err(|e| CoreError::storage(StorageError::Persistence {
                store: "sqlite".to_string(),
                operation: "save_editor_context".to_string(),
                reason: e.to_string(),
            }))?;

            Ok(())
        })
    }

    /// 加载编辑器上下文（按作用域）
    pub fn load_editor_context(
        &self,
        project_id: &str,
        editor_id: &str,
    ) -> Result<Option<EditorContext>, CoreError> {
        self.with_connection(|conn| {
            let mut stmt = conn.prepare(
                "SELECT id, connection_id, mode, channel, content, cursor_position, selection_start, selection_end,
                        toolbar, schema, tab_size, hard_tabs, result_height, result_column_order, result_column_widths,
                        result_column_hidden, result_column_frozen, updated_at_ms, result_saved_filter
                 FROM editor_contexts WHERE project_id = ?1 AND id = ?2"
            ).map_err(|e| CoreError::storage(StorageError::Persistence {
                store: "sqlite".to_string(),
                operation: "prepare_load_editor_context".to_string(),
                reason: e.to_string(),
            }))?;

            let context = stmt.query_row(params![project_id, editor_id], |row| {
                Ok(EditorContext {
                    id: row.get(0)?,
                    connection_id: row.get(1)?,
                    mode: row.get(2)?,
                    channel: row.get(3)?,
                    content: row.get(4)?,
                    cursor_position: row.get::<_, i64>(5)? as usize,
                    selection_start: row.get::<_, Option<i64>>(6)?.map(|v| v as usize),
                    selection_end: row.get::<_, Option<i64>>(7)?.map(|v| v as usize),
                    toolbar: row.get(8)?,
                    schema: row.get(9)?,
                    tab_size: row.get::<_, i64>(10)? as usize,
                    hard_tabs: row.get::<_, i64>(11)? != 0,
                    result_height: row.get::<_, f64>(12)? as f32,
                    result_column_order: row.get(13)?,
                    result_column_widths: row.get(14)?,
                    result_column_hidden: row.get(15)?,
                    result_column_frozen: row.get(16)?,
                    updated_at_ms: row.get::<_, i64>(17)? as u64,
                    result_saved_filter: row.get(18)?,
                })
            }).optional().map_err(|e| CoreError::storage(StorageError::Persistence {
                store: "sqlite".to_string(),
                operation: "load_editor_context".to_string(),
                reason: e.to_string(),
            }))?;

            Ok(context)
        })
    }

    /// 加载**最近更新**的一份编辑器上下文（启动恢复用，按作用域）
    ///
    /// 只取一条：1a 的恢复范围是“上次编辑的那份文档”（多文档恢复要等 layout 表配合）。
    /// 没有记录时返回 `None`。
    pub fn load_latest_editor_context(
        &self,
        project_id: &str,
    ) -> Result<Option<EditorContext>, CoreError> {
        self.with_connection(|conn| {
            let mut stmt = conn
                .prepare(
                    "SELECT id, connection_id, mode, channel, content, cursor_position, selection_start, selection_end,
                            toolbar, schema, tab_size, hard_tabs, result_height, result_column_order, result_column_widths,
                            result_column_hidden, result_column_frozen, updated_at_ms, result_saved_filter
                     FROM editor_contexts WHERE project_id = ?1 ORDER BY updated_at_ms DESC LIMIT 1",
                )
                .map_err(|e| {
                    CoreError::storage(StorageError::Persistence {
                        store: "sqlite".to_string(),
                        operation: "prepare_load_latest_editor_context".to_string(),
                        reason: e.to_string(),
                    })
                })?;

            let context = stmt
                .query_row(params![project_id], |row| {
                    Ok(EditorContext {
                        id: row.get(0)?,
                        connection_id: row.get(1)?,
                        mode: row.get(2)?,
                        channel: row.get(3)?,
                        content: row.get(4)?,
                        cursor_position: row.get::<_, i64>(5)? as usize,
                        selection_start: row.get::<_, Option<i64>>(6)?.map(|v| v as usize),
                        selection_end: row.get::<_, Option<i64>>(7)?.map(|v| v as usize),
                        toolbar: row.get(8)?,
                        schema: row.get(9)?,
                        tab_size: row.get::<_, i64>(10)? as usize,
                        hard_tabs: row.get::<_, i64>(11)? != 0,
                        result_height: row.get::<_, f64>(12)? as f32,
                        result_column_order: row.get(13)?,
                        result_column_widths: row.get(14)?,
                        result_column_hidden: row.get(15)?,
                        result_column_frozen: row.get(16)?,
                        updated_at_ms: row.get::<_, i64>(17)? as u64,
                        result_saved_filter: row.get(18)?,
                    })
                })
                .optional()
                .map_err(|e| {
                    CoreError::storage(StorageError::Persistence {
                        store: "sqlite".to_string(),
                        operation: "load_latest_editor_context".to_string(),
                        reason: e.to_string(),
                    })
                })?;

            Ok(context)
        })
    }

    /// 加载**全部**编辑器上下文（启动多文档恢复用，按作用域）
    ///
    /// 按最近更新倒序返回，`LIMIT` 由调用方（workbench 恢复侧）决定是否需要上限；
    /// 未命名 / 空文档本就只存在内存、不落库，不会出现在这里。
    pub fn load_all_editor_contexts(
        &self,
        project_id: &str,
    ) -> Result<Vec<EditorContext>, CoreError> {
        self.with_connection(|conn| {
            let mut stmt = conn
                .prepare(
                    "SELECT id, connection_id, mode, channel, content, cursor_position, selection_start, selection_end,
                            toolbar, schema, tab_size, hard_tabs, result_height, result_column_order, result_column_widths,
                            result_column_hidden, result_column_frozen, updated_at_ms, result_saved_filter
                     FROM editor_contexts WHERE project_id = ?1 ORDER BY updated_at_ms DESC",
                )
                .map_err(|e| {
                    CoreError::storage(StorageError::Persistence {
                        store: "sqlite".to_string(),
                        operation: "prepare_load_all_editor_contexts".to_string(),
                        reason: e.to_string(),
                    })
                })?;

            let contexts = stmt
                .query_map(params![project_id], |row| {
                    Ok(EditorContext {
                        id: row.get(0)?,
                        connection_id: row.get(1)?,
                        mode: row.get(2)?,
                        channel: row.get(3)?,
                        content: row.get(4)?,
                        cursor_position: row.get::<_, i64>(5)? as usize,
                        selection_start: row.get::<_, Option<i64>>(6)?.map(|v| v as usize),
                        selection_end: row.get::<_, Option<i64>>(7)?.map(|v| v as usize),
                        toolbar: row.get(8)?,
                        schema: row.get(9)?,
                        tab_size: row.get::<_, i64>(10)? as usize,
                        hard_tabs: row.get::<_, i64>(11)? != 0,
                        result_height: row.get::<_, f64>(12)? as f32,
                        result_column_order: row.get(13)?,
                        result_column_widths: row.get(14)?,
                        result_column_hidden: row.get(15)?,
                        result_column_frozen: row.get(16)?,
                        updated_at_ms: row.get::<_, i64>(17)? as u64,
                        result_saved_filter: row.get(18)?,
                    })
                })
                .map_err(|e| {
                    CoreError::storage(StorageError::Persistence {
                        store: "sqlite".to_string(),
                        operation: "query_map_load_all_editor_contexts".to_string(),
                        reason: e.to_string(),
                    })
                })?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| {
                    CoreError::storage(StorageError::Persistence {
                        store: "sqlite".to_string(),
                        operation: "collect_load_all_editor_contexts".to_string(),
                        reason: e.to_string(),
                    })
                })?;

            Ok(contexts)
        })
    }

    /// 删除连接相关的所有上下文
    pub fn delete_connection_contexts(&self, connection_id: &str) -> Result<usize, CoreError> {
        self.with_connection(|conn| {
            let layout_deleted = conn
                .execute(
                    "DELETE FROM workbench_layouts WHERE connection_id = ?1",
                    params![connection_id],
                )
                .map_err(|e| {
                    CoreError::storage(StorageError::Persistence {
                        store: "sqlite".to_string(),
                        operation: "delete_workbench_layout".to_string(),
                        reason: e.to_string(),
                    })
                })?;

            let editor_deleted = conn
                .execute(
                    "DELETE FROM editor_contexts WHERE connection_id = ?1",
                    params![connection_id],
                )
                .map_err(|e| {
                    CoreError::storage(StorageError::Persistence {
                        store: "sqlite".to_string(),
                        operation: "delete_editor_context".to_string(),
                        reason: e.to_string(),
                    })
                })?;

            Ok(layout_deleted + editor_deleted)
        })
    }
}

/// 会话表旧版（无 `project_id`）改名后的表名。
///
/// 保留一版而不是 DROP：迁移出问题时还能从这张表把用户开过的文档捞回来。
/// 旧行不参与任何读取——按决定，旧会话等价丢弃。
const LEGACY_EDITOR_CONTEXTS_TABLE: &str = "editor_contexts_legacy_v1";

/// 把没有 `project_id` 的老 `editor_contexts` 整表让位（只做一次）。
///
/// SQLite 改不了主键，所以主键从 `id` 变成 `(project_id, id)` 只能新建表：
/// 旧表改名保留，新表由后面的 `CREATE TABLE IF NOT EXISTS` 建出来。
///
/// 若上次迁移在“改名完成、建新表之前”中断，会留下一张同名遗留表——此时当前这张
/// 旧表本就属于要丢弃的一批，直接删掉，避免 `RENAME` 撞名。
fn migrate_editor_contexts_scope(conn: &Connection) -> Result<(), CoreError> {
    if !table_present(conn, "editor_contexts")?
        || column_present(conn, "editor_contexts", "project_id")?
    {
        return Ok(());
    }

    let operation = "migrate_editor_contexts_scope";
    if table_present(conn, LEGACY_EDITOR_CONTEXTS_TABLE)? {
        conn.execute("DROP TABLE editor_contexts", [])
            .map_err(|e| {
                CoreError::storage(StorageError::Persistence {
                    store: "sqlite".to_string(),
                    operation: operation.to_string(),
                    reason: e.to_string(),
                })
            })?;
    } else {
        conn.execute(
            &format!("ALTER TABLE editor_contexts RENAME TO {LEGACY_EDITOR_CONTEXTS_TABLE}"),
            [],
        )
        .map_err(|e| {
            CoreError::storage(StorageError::Persistence {
                store: "sqlite".to_string(),
                operation: operation.to_string(),
                reason: e.to_string(),
            })
        })?;
    }
    Ok(())
}

/// 表是否存在（`sqlite_master` 精确匹配，不用 `LIKE`——表名里有下划线）。
fn table_present(conn: &Connection, table: &str) -> Result<bool, CoreError> {
    let count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
            [table],
            |row| row.get(0),
        )
        .map_err(|e| {
            CoreError::storage(StorageError::Persistence {
                store: "sqlite".to_string(),
                operation: format!("sqlite_master_{table}"),
                reason: e.to_string(),
            })
        })?;
    Ok(count > 0)
}

/// 某张表有没有这一列（`PRAGMA table_info`；表不存在时是空集 → `false`）。
fn column_present(conn: &Connection, table: &str, column: &str) -> Result<bool, CoreError> {
    let mut stmt = conn
        .prepare(&format!("PRAGMA table_info({table})"))
        .map_err(|e| {
            CoreError::storage(StorageError::Persistence {
                store: "sqlite".to_string(),
                operation: format!("pragma_{table}"),
                reason: e.to_string(),
            })
        })?;
    let names = stmt
        .query_map([], |row| row.get::<_, String>(1))
        .map_err(|e| {
            CoreError::storage(StorageError::Persistence {
                store: "sqlite".to_string(),
                operation: format!("pragma_{table}_rows"),
                reason: e.to_string(),
            })
        })?;
    Ok(names.filter_map(Result::ok).any(|name| name == column))
}

/// 幂等补列：`CREATE TABLE IF NOT EXISTS` 不会给老表加字段，SQLite 也没有
/// `ADD COLUMN IF NOT EXISTS`，所以先查 `PRAGMA table_info` 再决定。
///
/// 与 `connection_org_store::ensure_member_primary_column` 同一手法（项目里已有一处先例）。
fn ensure_column(
    conn: &Connection,
    table: &str,
    column: &str,
    definition: &str,
) -> Result<(), CoreError> {
    let present = column_present(conn, table, column)?;

    if !present {
        conn.execute(
            &format!("ALTER TABLE {table} ADD COLUMN {column} {definition}"),
            [],
        )
        .map_err(|e| {
            CoreError::storage(StorageError::Persistence {
                store: "sqlite".to_string(),
                operation: format!("alter_{table}_{column}"),
                reason: e.to_string(),
            })
        })?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    // 安全模式：**不通配导入**
    use std::path::PathBuf;
    use std::sync::Arc;

    use super::{EditorContext, WorkbenchContextStore};
    use crate::persistence::global_db::GlobalSqlitePool;

    fn temp_db(tag: &str) -> (PathBuf, PathBuf) {
        let dir = std::env::temp_dir().join(format!("rds_wb_context_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let db = dir.join("global.db");
        (dir, db)
    }

    /// 建池 + 开店（**建池在自建 runtime 里，开店在离开 async 上下文之后**）
    ///
    /// 存储层 API 是同步的（`acquire_sync` 自建 runtime），所以调用线程**不能**是某个
    /// runtime 的驱动线程：在 tokio 上下文里调它只会拿到一条可读错误。生产里的调用点
    /// 正是这样——GPUI 主线程（没有 runtime）。
    fn open_store(db: &std::path::Path) -> WorkbenchContextStore {
        let runtime = tokio::runtime::Runtime::new().expect("runtime");
        let pool = runtime.block_on(async {
            Arc::new(
                GlobalSqlitePool::new(db.to_path_buf(), 1)
                    .await
                    .expect("create pool"),
            )
        });
        drop(runtime);
        WorkbenchContextStore::new(pool).expect("open store")
    }

    fn context(id: &str, mode: &str) -> EditorContext {
        EditorContext {
            id: id.to_string(),
            connection_id: "conn-1".to_string(),
            mode: mode.to_string(),
            channel: "source".to_string(),
            content: "select 1;".to_string(),
            cursor_position: 4,
            selection_start: Some(1),
            selection_end: Some(3),
            toolbar: String::new(),
            schema: String::new(),
            tab_size: 2,
            hard_tabs: false,
            result_height: 18.0,
            result_column_order: String::new(),
            result_column_widths: String::new(),
            result_column_hidden: String::new(),
            result_column_frozen: String::new(),
            updated_at_ms: 1_700_000_000_000,
            result_saved_filter: String::new(),
        }
    }

    /// 【B13】通道与模式同类：必须一起落库（否则重启后“加速”会静静变回源库）
    #[test]
    fn editor_context_round_trips_with_its_channel() {
        let (dir, db) = temp_db("channel");
        let store = open_store(&db);

        let mut accelerated = context("doc.sql", "sql");
        accelerated.channel = "accelerated".to_string();
        store.save_editor_context("p1", &accelerated).expect("save");

        let loaded = store
            .load_editor_context("p1", "doc.sql")
            .expect("load")
            .expect("存在");
        assert_eq!(loaded.channel, "accelerated");
        assert_eq!(loaded.mode, "sql");

        let latest = store
            .load_latest_editor_context("p1")
            .expect("load")
            .expect("有记录");
        assert_eq!(latest.channel, "accelerated", "最近一份走同一条列映射");

        let _ = std::fs::remove_dir_all(dir);
    }

    /// 【列布局落盘】隐藏 / 冻结列与列序 / 列宽同表落库：三条 SELECT 路径
    /// （单份 / 最近一份 / 全部）都要读回同一套值（列位次错一位就会串到别的字段上）
    #[test]
    fn editor_context_round_trips_column_layout_strings() {
        let (dir, db) = temp_db("column-layout");
        let store = open_store(&db);

        let mut saved = context("doc.sql", "sql");
        saved.result_column_order = "id,name".to_string();
        saved.result_column_widths = "id=120".to_string();
        saved.result_column_hidden = "blob,name".to_string();
        saved.result_column_frozen = "id".to_string();
        store.save_editor_context("p1", &saved).expect("save");

        let loaded = store
            .load_editor_context("p1", "doc.sql")
            .expect("load")
            .expect("存在");
        assert_eq!(loaded.result_column_hidden, "blob,name");
        assert_eq!(loaded.result_column_frozen, "id");
        assert_eq!(loaded.result_column_order, "id,name", "位次没串位");
        assert_eq!(loaded.result_column_widths, "id=120");

        let latest = store
            .load_latest_editor_context("p1")
            .expect("load")
            .expect("有记录");
        assert_eq!(latest.result_column_hidden, "blob,name");

        let all = store.load_all_editor_contexts("p1").expect("load all");
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].result_column_frozen, "id");

        let _ = std::fs::remove_dir_all(dir);
    }

    /// 【筛选存档落盘】存档串是带逗号 / 引号的 JSON：三条 SELECT 路径原样读回，
    /// 且不与前面的列布局串串位（新列在 `updated_at_ms` 之后，既有下标不动）
    #[test]
    fn editor_context_round_trips_the_saved_filter_json() {
        let (dir, db) = temp_db("saved-filter");
        let store = open_store(&db);

        let raw = r#"{"sql":"select a, b from t","filter":"id in (1,2)","order":"","table":null}"#;
        let mut saved = context("doc.sql", "sql");
        saved.result_column_hidden = "blob".to_string();
        saved.result_saved_filter = raw.to_string();
        store.save_editor_context("p1", &saved).expect("save");

        let loaded = store
            .load_editor_context("p1", "doc.sql")
            .expect("load")
            .expect("存在");
        assert_eq!(loaded.result_saved_filter, raw, "JSON 串原样进原样出");
        assert_eq!(loaded.result_column_hidden, "blob", "邻列没串位");
        assert_eq!(loaded.updated_at_ms, 1_700_000_000_000);

        let latest = store
            .load_latest_editor_context("p1")
            .expect("load")
            .expect("有记录");
        assert_eq!(latest.result_saved_filter, raw);
        let all = store.load_all_editor_contexts("p1").expect("load all");
        assert_eq!(all[0].result_saved_filter, raw);

        // 没存过 → 空串（列 NOT NULL 的默认）
        store
            .save_editor_context("p1", &context("plain.sql", "sql"))
            .expect("save");
        let plain = store
            .load_editor_context("p1", "plain.sql")
            .expect("load")
            .expect("存在");
        assert_eq!(plain.result_saved_filter, "");

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn editor_context_round_trips_with_its_mode() {
        let (dir, db) = temp_db("roundtrip");
        let store = open_store(&db);

        store
            .save_editor_context("p1", &context("doc.sql", "analysis"))
            .expect("save");
        let loaded = store
            .load_editor_context("p1", "doc.sql")
            .expect("load")
            .expect("存在");

        assert_eq!(loaded.mode, "analysis", "模式必须一起持久化");
        assert_eq!(loaded.content, "select 1;");
        assert_eq!(loaded.cursor_position, 4);
        assert_eq!(loaded.selection_start, Some(1));
        assert_eq!(loaded.selection_end, Some(3));

        let _ = std::fs::remove_dir_all(dir);
    }

    /// 【B5 P-19】保存只能动自己拥有的列：旧写者留在 `result_*` 列里的东西不能被抹掉
    ///
    /// 触发路径：旧代码写过一行（结果集高度/列序/筛选都在），新栈打开同一文件再保存一次
    /// （`row_from_saved` 交来的是「没存过」的默认形）。`INSERT OR REPLACE` 会把整行换成
    /// 默认值——布局没了但界面看着正常，属静默数据丢失。
    #[test]
    fn saving_keeps_the_result_columns_an_old_writer_left_behind() {
        let (dir, db) = temp_db("legacy_result_cols");
        let store = open_store(&db);

        store
            .save_editor_context("p1", &context("doc.sql", "sql"))
            .expect("seed");
        // 扮演旧写者：直接把结果集六列改成真实值（新栈不碰这些列）。
        {
            let raw = rusqlite::Connection::open(&db).expect("raw conn");
            raw.execute(
                "UPDATE editor_contexts
                    SET result_height = 31.5,
                        result_column_order = '[\"b\",\"a\"]',
                        result_column_widths = '{\"a\":120}',
                        result_column_hidden = '[\"c\"]',
                        result_saved_filter = 'uid > 10',
                        result_column_frozen = '[\"a\"]'
                  WHERE id = 'doc.sql'",
                [],
            )
            .expect("seed legacy result columns");
        }

        // 新栈保存：这六列在 `context()` 里全是默认形（18.0 / 空串）。
        store
            .save_editor_context("p1", &context("doc.sql", "analysis"))
            .expect("save again");

        let loaded = store
            .load_editor_context("p1", "doc.sql")
            .expect("load")
            .expect("存在");
        assert_eq!(loaded.mode, "analysis", "自己拥有的列照常更新");
        assert_eq!(loaded.result_height, 31.5, "结果集高度不能被覆盖");
        assert_eq!(loaded.result_column_order, "[\"b\",\"a\"]");
        assert_eq!(loaded.result_column_widths, "{\"a\":120}");
        assert_eq!(loaded.result_column_hidden, "[\"c\"]");
        assert_eq!(loaded.result_saved_filter, "uid > 10");
        assert_eq!(loaded.result_column_frozen, "[\"a\"]");

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn saving_again_replaces_the_same_editor_row() {
        let (dir, db) = temp_db("replace");
        let store = open_store(&db);

        store
            .save_editor_context("p1", &context("doc.sql", "sql"))
            .expect("save");
        let mut updated = context("doc.sql", "text");
        updated.content = "select 2;".to_string();
        store.save_editor_context("p1", &updated).expect("save again");

        let loaded = store
            .load_editor_context("p1", "doc.sql")
            .expect("load")
            .expect("存在");
        assert_eq!(loaded.mode, "text");
        assert_eq!(loaded.content, "select 2;");
        assert_eq!(store.load_editor_context("p1", "nope.sql").expect("load"), None);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// 【E3 多文档恢复】全量加载：多份都回来，且按最近更新倒序
    #[test]
    fn load_all_editor_contexts_returns_every_row_newest_first() {
        let (dir, db) = temp_db("load_all");
        let store = open_store(&db);

        // 三份文档，更新时刻刻意乱序（保存顺序 ≠ 时间顺序）
        let mut newest = context("b.sql", "sql");
        newest.updated_at_ms = 3_000;
        let mut middle = context("a.sql", "text");
        middle.updated_at_ms = 2_000;
        let mut oldest = context("c.sql", "analysis");
        oldest.updated_at_ms = 1_000;
        store.save_editor_context("p1", &oldest).expect("save old");
        store.save_editor_context("p1", &newest).expect("save new");
        store.save_editor_context("p1", &middle).expect("save mid");

        let all = store.load_all_editor_contexts("p1").expect("load all");
        let ids: Vec<&str> = all.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(
            ids,
            vec!["b.sql", "a.sql", "c.sql"],
            "倒序按 updated_at_ms，与保存顺序无关"
        );
        assert!(
            all.iter().all(|c| c.channel == "source"),
            "行映射复用同一条列路径"
        );

        let _ = std::fs::remove_dir_all(dir);
    }

    /// 【T2c-6】工具栏布局 / schema / 缩进与模式通道同类：必须一起落库（否则重启全丢）
    #[test]
    fn editor_context_round_trips_with_toolbar_schema_and_indent() {
        let (dir, db) = temp_db("t2c6");
        let store = open_store(&db);

        let mut customized = context("doc.sql", "sql");
        customized.toolbar =
            "ExecRun,ExecAll,~ExecCurrent,~ExecSelection,~ExecBatch,|,Format,|,More;ExecRun"
                .to_string();
        customized.schema = "analytics".to_string();
        customized.tab_size = 4;
        customized.hard_tabs = true;
        store.save_editor_context("p1", &customized).expect("save");

        let loaded = store
            .load_editor_context("p1", "doc.sql")
            .expect("load")
            .expect("存在");
        assert_eq!(loaded.toolbar, customized.toolbar);
        assert_eq!(loaded.schema, "analytics");
        assert_eq!(loaded.tab_size, 4);
        assert!(loaded.hard_tabs);

        let latest = store
            .load_latest_editor_context("p1")
            .expect("load")
            .expect("有记录");
        assert_eq!(latest.toolbar, customized.toolbar, "最近一份走同一条列映射");
        assert_eq!(latest.schema, "analytics");

        // 没设过的字段落库是默认值（空串 / 2 / false），不掺入旧值
        let plain = context("plain.sql", "text");
        store.save_editor_context("p1", &plain).expect("save");
        let loaded_plain = store
            .load_editor_context("p1", "plain.sql")
            .expect("load")
            .expect("存在");
        assert_eq!(loaded_plain.toolbar, "");
        assert_eq!(loaded_plain.schema, "");
        assert_eq!(loaded_plain.tab_size, 2);
        assert!(!loaded_plain.hard_tabs);

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_latest_session_is_the_one_that_was_saved_last() {
        let (dir, db) = temp_db("latest");
        let store = open_store(&db);
        assert!(
            store.load_latest_editor_context("p1").expect("load").is_none(),
            "空库没有可恢复的会话"
        );

        let mut older = context("older.sql", "sql");
        older.updated_at_ms = 1_000;
        let mut newer = context("newer.sql", "text");
        newer.updated_at_ms = 2_000;
        store.save_editor_context("p1", &older).expect("save older");
        store.save_editor_context("p1", &newer).expect("save newer");

        let latest = store
            .load_latest_editor_context("p1")
            .expect("load")
            .expect("有记录");
        assert_eq!(latest.id, "newer.sql", "应当恢复最近更新的那份");
        assert_eq!(latest.mode, "text");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// 【作用域收敛】没有 `project_id` 的老表整表让位：旧行不参与读取（等价丢弃），
    /// 旧表改名保留一版；新表按 `(project_id, id)` 各记各的，重复打开幂等。
    #[test]
    fn an_old_scope_less_table_is_set_aside_and_its_rows_are_dropped() {
        let (dir, db) = temp_db("scope_upgrade");
        // 先造一张“老库”的 editor_contexts（没有 project_id，主键是 id）
        let runtime = tokio::runtime::Runtime::new().expect("runtime");
        let pool = runtime.block_on(async {
            let pool = Arc::new(
                GlobalSqlitePool::new(db.clone(), 1)
                    .await
                    .expect("create pool"),
            );
            {
                let conn = pool.acquire().await.expect("acquire");
                conn.inner()
                    .expect("inner")
                    .execute_batch(
                        "CREATE TABLE editor_contexts (
                            id TEXT PRIMARY KEY,
                            connection_id TEXT NOT NULL,
                            content TEXT NOT NULL,
                            cursor_position INTEGER NOT NULL DEFAULT 0,
                            selection_start INTEGER,
                            selection_end INTEGER,
                            updated_at_ms INTEGER NOT NULL
                        );
                        INSERT INTO editor_contexts (id, connection_id, content, cursor_position, updated_at_ms)
                        VALUES ('legacy.sql', 'conn-1', 'select 9;', 0, 1);",
                    )
                    .expect("seed legacy table");
            }
            pool
        });
        drop(runtime);

        let store = WorkbenchContextStore::new(pool).expect("open store");

        // 旧行读不到（按决定丢弃），但旧表还在，能回捞
        assert!(
            store
                .load_editor_context("p1", "legacy.sql")
                .expect("load")
                .is_none(),
            "旧行不带作用域，任何项目都读不到"
        );
        {
            let raw = rusqlite::Connection::open(&db).expect("raw conn");
            let kept: i64 = raw
                .query_row(
                    "SELECT COUNT(*) FROM editor_contexts_legacy_v1 WHERE id = 'legacy.sql'",
                    [],
                    |row| row.get(0),
                )
                .expect("legacy 表还在");
            assert_eq!(kept, 1, "旧表改名保留，不删用户数据");
        }

        // 新表按作用域各记各的：同一路径在两个项目各一行，互不覆盖
        store
            .save_editor_context("p1", &context("doc.sql", "sql"))
            .expect("save p1");
        store
            .save_editor_context("p2", &context("doc.sql", "text"))
            .expect("save p2");
        assert_eq!(
            store
                .load_editor_context("p1", "doc.sql")
                .expect("load")
                .expect("p1 有")
                .mode,
            "sql"
        );
        assert_eq!(
            store
                .load_editor_context("p2", "doc.sql")
                .expect("load")
                .expect("p2 有")
                .mode,
            "text"
        );

        // 再开一次：不再改名、新数据还在（幂等）
        let store_again = open_store(&db);
        assert_eq!(
            store_again
                .load_all_editor_contexts("p2")
                .expect("load all")
                .len(),
            1,
            "重复打开不会把新表又让位一次"
        );

        let _ = std::fs::remove_dir_all(dir);
    }
}
