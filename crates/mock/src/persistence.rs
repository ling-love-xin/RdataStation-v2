//! Mock 设计态的持久化：工作集（表 / 列）、场景、场景引用、自定义生成器、运行日志。
//!
//! 落点是**项目库** `{项目}/.RSmeta/project.db`（迁移 055），不碰全局库、不碰分析库；
//! 分析库只承接出口（落库），与这里无关。
//!
//! # 写入口径：全量对账
//!
//! 面板持有完整内存快照（`tables` / `scenes` / `user_generators`），落盘时在一个事务里
//! 「删掉快照里没有的行 + upsert 其余」。不写差量：差量要维护「哪条脏了」，
//! 而 mock 的工作集最多几十张表、几百列，全量对账既简单、也不可能写出半对半错的状态。
//!
//! # id 形态
//!
//! 运行时 id 是 `u64`，库里存它的十进制字符串。两套 id 会让「切表 / 勾选 / 输入框」
//! 的键在加载后全换一遍（脏输入框、丢勾选），所以坚持同一个值。
//!
//! # 运行日志
//!
//! [`MockRunLog`] 是「跑过什么、结果如何」的流水，**不存列配置**——列的真身在
//! [`StoredTableColumn`]，表在库里一直都在，不需要从日志里恢复一份配置。

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use specta::Type;

use engine::persistence::project_db::{ProjectSqlitePool, SqlitePoolConnection};
use shared::error::{CoreError, StorageError};

// ==================== 存下来的形态 ====================

/// 工作集里的一张表（= 设计单元）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct StoredTable {
    /// 稳定 id（运行时 `MockTable.id` 的十进制字符串）
    pub id: String,
    pub table_name: String,
    pub row_count: i64,
    /// `None` = 随机（每次生成不同）
    pub seed: Option<i64>,
    pub locale: String,
    /// 表注释：落库时写成 `COMMENT ON TABLE`，其余出口不带
    pub comment: Option<String>,
    pub sort_order: i64,
    pub columns: Vec<StoredTableColumn>,
}

/// 表的一列：构造器 + 参数 + 引用 + 智能映射的标注。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct StoredTableColumn {
    /// 稳定 id（运行时 `MockColumnSpec.id` 的十进制字符串）
    pub id: String,
    pub table_id: String,
    pub column_name: String,
    /// 建表类型串（`DECIMAL(10, 2)` / `VARCHAR(64)`），读回靠 `parse_data_type`
    pub column_type: String,
    /// 生成器目录名（`GeneratorConfig` 变体名）
    pub generator: String,
    /// 生成器参数 JSON（单元变体 / 无载荷为 `None`）
    pub generator_params: Option<String>,
    /// 选中的自定义生成器 id（内建生成器为 `None`）
    pub user_generator: Option<String>,
    pub null_ratio: f64,
    pub is_unique: bool,
    /// 跨表引用：父表名（逻辑关系，不是库内外键）
    pub ref_table: Option<String>,
    /// 跨表引用：父列名
    pub ref_column: Option<String>,
    /// 智能映射置信度：`high` / `low` / `manual`
    pub confidence: Option<String>,
    /// 智能映射示例值
    pub sample_value: Option<String>,
    /// 列注释：落库时写成 `COMMENT ON COLUMN`，其余出口不带
    pub comment: Option<String>,
    pub sort_order: i64,
}

/// 场景：表的容器（类比 schema），只持有引用。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct StoredScene {
    pub id: String,
    /// 场景名同时是落库时的 schema 名（库里 UNIQUE）
    pub name: String,
    /// 默认场景：永远存在、不可删
    pub is_default: bool,
    /// 场景级种子（表级为 `None` 时兜底）
    pub seed: Option<i64>,
    /// 场景级语言（表级为 `None` 时兜底）
    pub locale: String,
    /// 场景注释：**只存设计态**——DuckDB 未实现 `COMMENT ON SCHEMA`，落库时不写
    pub comment: Option<String>,
    pub sort_order: i64,
    /// 引用了工作集里的哪些表（按加入顺序）
    pub tables: Vec<String>,
}

/// 自定义生成器（内建生成器不落库）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct StoredGenerator {
    pub id: String,
    pub name: String,
    /// 产出的列类型串（同 `ColumnDataType` 的建表类型）
    pub data_type: String,
    /// 业务分组（`GeneratorCategory`；只挂技术组时为 `None`）
    pub category: Option<String>,
    /// 基础生成器目录名
    pub base: String,
    /// 基础生成器参数 JSON
    pub base_params: Option<String>,
    pub sort_order: i64,
}

/// 一次读到的完整设计态。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct WorksetSnapshot {
    /// 工作集里的表（按 `sort_order`）
    pub tables: Vec<StoredTable>,
    /// 场景（按 `sort_order`；至少一个默认场景）
    pub scenes: Vec<StoredScene>,
    /// 自定义生成器（按 `sort_order`）
    pub generators: Vec<StoredGenerator>,
}

/// 运行日志的一行。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct MockRunLog {
    pub id: String,
    /// `table` / `scene`
    pub kind: String,
    /// 单表运行：表名；场景运行：`None`
    pub table_name: Option<String>,
    /// 场景运行：场景名（快照，场景删了日志仍可读）
    pub scene_name: Option<String>,
    pub row_count: i64,
    pub generated_rows: Option<i64>,
    pub elapsed_ms: Option<i64>,
    /// `success` / `failed`
    pub status: String,
    pub error_message: Option<String>,
    pub seed: Option<i64>,
    pub locale: Option<String>,
    pub created_at: Option<String>,
}

fn storage_err(store: &str, operation: &str, reason: String) -> CoreError {
    CoreError::storage(StorageError::Persistence {
        store: store.to_string(),
        operation: operation.to_string(),
        reason,
    })
}

/// 项目库里的 mock 存储（连接池由 `ProjectDatabaseManager` 持有）。
pub struct MockStore {
    pool: Arc<ProjectSqlitePool>,
}

impl MockStore {
    pub fn new(pool: Arc<ProjectSqlitePool>) -> Self {
        Self { pool }
    }

    async fn get_conn(&self) -> Result<SqlitePoolConnection, CoreError> {
        self.pool.acquire().await
    }

    // ==================== 读 ====================

    /// 读完整设计态（表 / 列 / 场景 / 生成器）。
    pub async fn load(&self) -> Result<WorksetSnapshot, CoreError> {
        let conn = self.get_conn().await?;
        let inner = conn.inner()?;

        let mut table_stmt = inner
            .prepare(
                "SELECT id, table_name, row_count, seed, locale, comment, sort_order \
                 FROM mock_tables ORDER BY sort_order, id",
            )
            .map_err(|e| storage_err("mock_tables", "prepare", e.to_string()))?;
        let rows = table_stmt
            .query_map([], |row| {
                Ok(StoredTable {
                    id: row.get("id")?,
                    table_name: row.get("table_name")?,
                    row_count: row.get("row_count")?,
                    seed: row.get("seed")?,
                    locale: row.get("locale")?,
                    comment: row.get("comment")?,
                    sort_order: row.get("sort_order")?,
                    columns: Vec::new(),
                })
            })
            .map_err(|e| storage_err("mock_tables", "query", e.to_string()))?;
        let mut tables = Vec::new();
        for row in rows {
            tables.push(row.map_err(|e| storage_err("mock_tables", "row", e.to_string()))?);
        }

        let mut column_stmt = inner
            .prepare(
                "SELECT id, table_id, column_name, column_type, generator, generator_params, \
                        user_generator, null_ratio, is_unique, ref_table, ref_column, \
                        confidence, sample_value, comment, sort_order \
                 FROM mock_table_columns ORDER BY table_id, sort_order",
            )
            .map_err(|e| storage_err("mock_table_columns", "prepare", e.to_string()))?;
        let rows = column_stmt
            .query_map([], |row| {
                Ok(StoredTableColumn {
                    id: row.get("id")?,
                    table_id: row.get("table_id")?,
                    column_name: row.get("column_name")?,
                    column_type: row.get("column_type")?,
                    generator: row.get("generator")?,
                    generator_params: row.get("generator_params")?,
                    user_generator: row.get("user_generator")?,
                    null_ratio: row.get("null_ratio")?,
                    is_unique: row.get::<_, i64>("is_unique")? != 0,
                    ref_table: row.get("ref_table")?,
                    ref_column: row.get("ref_column")?,
                    confidence: row.get("confidence")?,
                    sample_value: row.get("sample_value")?,
                    comment: row.get("comment")?,
                    sort_order: row.get("sort_order")?,
                })
            })
            .map_err(|e| storage_err("mock_table_columns", "query", e.to_string()))?;
        for row in rows {
            let column =
                row.map_err(|e| storage_err("mock_table_columns", "row", e.to_string()))?;
            if let Some(table) = tables.iter_mut().find(|t| t.id == column.table_id) {
                table.columns.push(column);
            }
        }

        let mut scene_stmt = inner
            .prepare(
                "SELECT id, name, is_default, seed, locale, comment, sort_order \
                 FROM mock_scenes ORDER BY sort_order, id",
            )
            .map_err(|e| storage_err("mock_scenes", "prepare", e.to_string()))?;
        let rows = scene_stmt
            .query_map([], |row| {
                Ok(StoredScene {
                    id: row.get("id")?,
                    name: row.get("name")?,
                    is_default: row.get::<_, i64>("is_default")? != 0,
                    seed: row.get("seed")?,
                    locale: row.get("locale")?,
                    comment: row.get("comment")?,
                    sort_order: row.get("sort_order")?,
                    tables: Vec::new(),
                })
            })
            .map_err(|e| storage_err("mock_scenes", "query", e.to_string()))?;
        let mut scenes = Vec::new();
        for row in rows {
            scenes.push(row.map_err(|e| storage_err("mock_scenes", "row", e.to_string()))?);
        }

        let mut link_stmt = inner
            .prepare("SELECT scene_id, table_id FROM mock_scene_tables ORDER BY rowid")
            .map_err(|e| storage_err("mock_scene_tables", "prepare", e.to_string()))?;
        let rows = link_stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>("scene_id")?,
                    row.get::<_, String>("table_id")?,
                ))
            })
            .map_err(|e| storage_err("mock_scene_tables", "query", e.to_string()))?;
        for row in rows {
            let (scene_id, table_id) =
                row.map_err(|e| storage_err("mock_scene_tables", "row", e.to_string()))?;
            if let Some(scene) = scenes.iter_mut().find(|s| s.id == scene_id) {
                scene.tables.push(table_id);
            }
        }

        let mut generator_stmt = inner
            .prepare(
                "SELECT id, name, data_type, category, base, base_params, sort_order \
                 FROM mock_generators ORDER BY sort_order, id",
            )
            .map_err(|e| storage_err("mock_generators", "prepare", e.to_string()))?;
        let rows = generator_stmt
            .query_map([], |row| {
                Ok(StoredGenerator {
                    id: row.get("id")?,
                    name: row.get("name")?,
                    data_type: row.get("data_type")?,
                    category: row.get("category")?,
                    base: row.get("base")?,
                    base_params: row.get("base_params")?,
                    sort_order: row.get("sort_order")?,
                })
            })
            .map_err(|e| storage_err("mock_generators", "query", e.to_string()))?;
        let mut generators = Vec::new();
        for row in rows {
            generators.push(row.map_err(|e| storage_err("mock_generators", "row", e.to_string()))?);
        }

        Ok(WorksetSnapshot {
            tables,
            scenes,
            generators,
        })
    }

    // ==================== 写：全量对账 ====================

    /// 用内存快照整体覆盖库里的设计态（一个事务；快照里没有的行会被删掉）。
    ///
    /// 事务的原因与旧历史写入一致：父行与子行分多次写，中途失败会留下
    /// 「有表没列 / 有场景没引用」的半份数据，那种状态下次加载就是个跑不起来的配置。
    pub async fn save(&self, snapshot: &WorksetSnapshot) -> Result<(), CoreError> {
        let conn = self.get_conn().await?;
        let inner = conn.inner()?;
        let tx = inner
            .unchecked_transaction()
            .map_err(|e| storage_err("mock_workset", "begin", e.to_string()))?;

        // ---- 列：先删不在快照里的（父行还没动，删子行没有外键风险） ----
        let column_ids: Vec<String> = snapshot
            .tables
            .iter()
            .flat_map(|table| table.columns.iter().map(|c| c.id.clone()))
            .collect();
        prune(&tx, "mock_table_columns", &column_ids)?;

        // ---- 表：删掉快照里没有的，再 upsert（父行必须先落，列有外键） ----
        let table_ids: Vec<String> = snapshot.tables.iter().map(|t| t.id.clone()).collect();
        prune(&tx, "mock_tables", &table_ids)?;
        for (index, table) in snapshot.tables.iter().enumerate() {
            tx.execute(
                r#"INSERT INTO mock_tables (
                    id, table_name, row_count, seed, locale, comment, sort_order, updated_at
                ) VALUES (?, ?, ?, ?, ?, ?, ?, CURRENT_TIMESTAMP)
                ON CONFLICT(id) DO UPDATE SET
                    table_name = excluded.table_name,
                    row_count = excluded.row_count,
                    seed = excluded.seed,
                    locale = excluded.locale,
                    comment = excluded.comment,
                    sort_order = excluded.sort_order,
                    updated_at = CURRENT_TIMESTAMP"#,
                rusqlite::params![
                    &table.id,
                    &table.table_name,
                    table.row_count,
                    table.seed,
                    &table.locale,
                    &table.comment,
                    index as i64,
                ],
            )
            .map_err(|e| storage_err("mock_tables", "upsert", e.to_string()))?;
        }

        // ---- 列：upsert ----
        for table in &snapshot.tables {
            for (index, column) in table.columns.iter().enumerate() {
                tx.execute(
                    r#"INSERT INTO mock_table_columns (
                        id, table_id, column_name, column_type, generator, generator_params,
                        user_generator, null_ratio, is_unique, ref_table, ref_column,
                        confidence, sample_value, comment, sort_order
                    ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                    ON CONFLICT(id) DO UPDATE SET
                        table_id = excluded.table_id,
                        column_name = excluded.column_name,
                        column_type = excluded.column_type,
                        generator = excluded.generator,
                        generator_params = excluded.generator_params,
                        user_generator = excluded.user_generator,
                        null_ratio = excluded.null_ratio,
                        is_unique = excluded.is_unique,
                        ref_table = excluded.ref_table,
                        ref_column = excluded.ref_column,
                        confidence = excluded.confidence,
                        sample_value = excluded.sample_value,
                        comment = excluded.comment,
                        sort_order = excluded.sort_order"#,
                    rusqlite::params![
                        &column.id,
                        &table.id,
                        &column.column_name,
                        &column.column_type,
                        &column.generator,
                        &column.generator_params,
                        &column.user_generator,
                        column.null_ratio,
                        column.is_unique as i64,
                        &column.ref_table,
                        &column.ref_column,
                        &column.confidence,
                        &column.sample_value,
                        &column.comment,
                        index as i64,
                    ],
                )
                .map_err(|e| storage_err("mock_table_columns", "upsert", e.to_string()))?;
            }
        }

        // ---- 场景：删掉快照里没有的，再 upsert ----
        // 引用表先清空：删场景会级联带走引用，剩下的旧引用也要按快照重写
        tx.execute("DELETE FROM mock_scene_tables", [])
            .map_err(|e| storage_err("mock_scene_tables", "clear", e.to_string()))?;
        let scene_ids: Vec<String> = snapshot.scenes.iter().map(|s| s.id.clone()).collect();
        prune(&tx, "mock_scenes", &scene_ids)?;
        // 默认场景有部分唯一索引：先把旧的标记清掉，再按快照写，任何时候最多一个
        tx.execute("UPDATE mock_scenes SET is_default = 0", [])
            .map_err(|e| storage_err("mock_scenes", "reset_default", e.to_string()))?;
        for (index, scene) in snapshot.scenes.iter().enumerate() {
            tx.execute(
                r#"INSERT INTO mock_scenes (
                    id, name, is_default, seed, locale, comment, sort_order, updated_at
                ) VALUES (?, ?, ?, ?, ?, ?, ?, CURRENT_TIMESTAMP)
                ON CONFLICT(id) DO UPDATE SET
                    name = excluded.name,
                    is_default = excluded.is_default,
                    seed = excluded.seed,
                    locale = excluded.locale,
                    comment = excluded.comment,
                    sort_order = excluded.sort_order,
                    updated_at = CURRENT_TIMESTAMP"#,
                rusqlite::params![
                    &scene.id,
                    &scene.name,
                    scene.is_default as i64,
                    scene.seed,
                    &scene.locale,
                    &scene.comment,
                    index as i64,
                ],
            )
            .map_err(|e| storage_err("mock_scenes", "upsert", e.to_string()))?;
        }

        // ---- 场景引用：整表重写（场景行已落，外键才成立） ----
        for scene in &snapshot.scenes {
            for table_id in &scene.tables {
                tx.execute(
                    "INSERT OR IGNORE INTO mock_scene_tables (scene_id, table_id) VALUES (?, ?)",
                    rusqlite::params![&scene.id, table_id],
                )
                .map_err(|e| storage_err("mock_scene_tables", "insert", e.to_string()))?;
            }
        }

        // ---- 自定义生成器 ----
        let generator_ids: Vec<String> = snapshot.generators.iter().map(|g| g.id.clone()).collect();
        prune(&tx, "mock_generators", &generator_ids)?;
        for (index, generator) in snapshot.generators.iter().enumerate() {
            tx.execute(
                r#"INSERT INTO mock_generators (
                    id, name, data_type, category, base, base_params, sort_order
                ) VALUES (?, ?, ?, ?, ?, ?, ?)
                ON CONFLICT(id) DO UPDATE SET
                    name = excluded.name,
                    data_type = excluded.data_type,
                    category = excluded.category,
                    base = excluded.base,
                    base_params = excluded.base_params,
                    sort_order = excluded.sort_order"#,
                rusqlite::params![
                    &generator.id,
                    &generator.name,
                    &generator.data_type,
                    &generator.category,
                    &generator.base,
                    &generator.base_params,
                    index as i64,
                ],
            )
            .map_err(|e| storage_err("mock_generators", "upsert", e.to_string()))?;
        }

        tx.commit()
            .map_err(|e| storage_err("mock_workset", "commit", e.to_string()))?;
        Ok(())
    }

    // ==================== 运行日志 ====================

    /// 追加一条运行日志，并把超出 `keep` 的旧行裁掉（日志不该无限涨）。
    pub async fn append_run(&self, run: &MockRunLog, keep: u32) -> Result<(), CoreError> {
        let conn = self.get_conn().await?;
        let inner = conn.inner()?;
        let tx = inner
            .unchecked_transaction()
            .map_err(|e| storage_err("mock_run_log", "begin", e.to_string()))?;
        tx.execute(
            r#"INSERT INTO mock_run_log (
                id, kind, table_name, scene_name, row_count, generated_rows,
                elapsed_ms, status, error_message, seed, locale, created_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, COALESCE(?, CURRENT_TIMESTAMP))"#,
            rusqlite::params![
                &run.id,
                &run.kind,
                &run.table_name,
                &run.scene_name,
                run.row_count,
                run.generated_rows,
                run.elapsed_ms,
                &run.status,
                &run.error_message,
                run.seed,
                &run.locale,
                run.created_at.as_deref(),
            ],
        )
        .map_err(|e| storage_err("mock_run_log", "insert", e.to_string()))?;
        if keep > 0 {
            tx.execute(
                "DELETE FROM mock_run_log WHERE id NOT IN \
                 (SELECT id FROM mock_run_log ORDER BY created_at DESC, rowid DESC LIMIT ?1)",
                rusqlite::params![keep],
            )
            .map_err(|e| storage_err("mock_run_log", "trim", e.to_string()))?;
        }
        tx.commit()
            .map_err(|e| storage_err("mock_run_log", "commit", e.to_string()))?;
        Ok(())
    }

    /// 最近的运行日志（时间倒序）。
    pub async fn list_runs(&self, limit: u32) -> Result<Vec<MockRunLog>, CoreError> {
        let conn = self.get_conn().await?;
        let inner = conn.inner()?;
        let mut stmt = inner
            .prepare(
                "SELECT id, kind, table_name, scene_name, row_count, generated_rows, \
                        elapsed_ms, status, error_message, seed, locale, created_at \
                 FROM mock_run_log ORDER BY created_at DESC, rowid DESC LIMIT ?1",
            )
            .map_err(|e| storage_err("mock_run_log", "prepare", e.to_string()))?;
        let rows = stmt
            .query_map(rusqlite::params![limit], |row| {
                Ok(MockRunLog {
                    id: row.get("id")?,
                    kind: row.get("kind")?,
                    table_name: row.get("table_name")?,
                    scene_name: row.get("scene_name")?,
                    row_count: row.get("row_count")?,
                    generated_rows: row.get("generated_rows")?,
                    elapsed_ms: row.get("elapsed_ms")?,
                    status: row.get("status")?,
                    error_message: row.get("error_message")?,
                    seed: row.get("seed")?,
                    locale: row.get("locale")?,
                    created_at: row.get("created_at")?,
                })
            })
            .map_err(|e| storage_err("mock_run_log", "query", e.to_string()))?;
        let mut logs = Vec::new();
        for row in rows {
            logs.push(row.map_err(|e| storage_err("mock_run_log", "row", e.to_string()))?);
        }
        Ok(logs)
    }

    /// 删一条运行日志。
    pub async fn delete_run(&self, id: &str) -> Result<(), CoreError> {
        let conn = self.get_conn().await?;
        let inner = conn.inner()?;
        inner
            .execute(
                "DELETE FROM mock_run_log WHERE id = ?1",
                rusqlite::params![id],
            )
            .map_err(|e| storage_err("mock_run_log", "delete", e.to_string()))?;
        Ok(())
    }
}

/// 删掉 `table` 里 id 不在 `ids` 中的行（`ids` 为空 = 整表清空）。
fn prune(tx: &rusqlite::Transaction<'_>, table: &str, ids: &[String]) -> Result<(), CoreError> {
    if ids.is_empty() {
        tx.execute(&format!("DELETE FROM {table}"), [])
            .map_err(|e| storage_err(table, "prune_all", e.to_string()))?;
        return Ok(());
    }
    let placeholders = vec!["?"; ids.len()].join(",");
    let sql = format!("DELETE FROM {table} WHERE id NOT IN ({placeholders})");
    let params: Vec<&dyn rusqlite::ToSql> =
        ids.iter().map(|id| id as &dyn rusqlite::ToSql).collect();
    tx.execute(&sql, params.as_slice())
        .map_err(|e| storage_err(table, "prune", e.to_string()))?;
    Ok(())
}
