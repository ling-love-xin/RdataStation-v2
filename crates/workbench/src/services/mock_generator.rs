//! Mock 数据生成装配层（M7）——把 mock crate 的面板意图翻译成真实读写。
//!
//! # 边界
//!
//! 本模块是 **M5 装配层**：`crates/mock/src/mock_view.rs` 的面板只认 mock crate 的类型
//! （[`MockHost`](mock::mock_view::MockHost) 注入的能力），「从哪张表读结构、往哪个库写」
//! 由本模块决定。列类型字符串解析的唯一权威是 `mock::parse_data_type`（不得在本层再写一份）。
//!
//! # 写入语义
//!
//! 所有写入都落在**项目分析库** `{项目}/.RSmeta/analytics.duckdb`（未打开项目 → 拒绝，
//! 原因里写清替代路径）；要长存成资产走 M6 资产库存档 / M5 草稿箱。
//!
//! | 动作 | 目标 | 语义 |
//! | --- | --- | --- |
//! | `generate_at_with_progress` | 内存临时表（DuckDB `temp_mock_*`） | **不写库**：只产数据 + 预览（按批回调进度）；`db_path` 为 `None` 也能跑（纯生成不碰库） |
//! | `generate_scenario_at` | 内存临时表（模板里的每张表一张） | **不写库**：按内置场景模板一次生成多张表，逐表补预览；进度按「张表」计 |
//! | `persist_table_at` | 项目分析库 | **新建**表；已存在则 `Err`（引导改用「追加」） |
//! | `append_table_at` | 项目分析库既有表 | 保留既有数据，新行接在后面；主键自增接续表内行数 |
//! | `export_file` | 调用方指定路径 | CSV / Parquet / Xlsx / SQL INSERT |
//! | `save_scratchpad` | `{项目}/scratchpad/mock/` | 时间戳命名；无项目报错（草稿箱只扫 scratchpad 树，必须落在它下面） |
//! | `preview_sample` | 内存临时表（`temp_mock_*`） | **只读重查**：前 N 行（可选按某列排序；不是就地重排取样窗口）；拿不到内存库锁则 `None` |
//!
//! 本层全是**同步**实现（阻塞当前线程）：生产入口是 `services::mock_jobs` 的任务种类，
//! 由它在工作线程上调用；`*_at` 变体接受显式路径——集成测试用，也是「任意项目根」的接入面
//! （生产路径由宿主桥从当前项目派生）。视图侧没有同步出口入口。
//!
//! # 已知取舍
//!
//! 落库走 **parquet 中转**（[`land_temp_table`]：临时表 `COPY` 出 parquet → 项目分析库会话
//! `CREATE TABLE AS read_parquet` / `INSERT … SELECT read_parquet` → 删中转）：
//! 项目分析库由进程根连接独占，mock 自己的内存实例没法再 `ATTACH` 同一个文件
//! （2026-12-10 实测「另一个程序正在使用此文件」）。数据仍全程在 DuckDB 内部流动，
//! 只是多落一次盘；写入方也从「另一个实例」变成「本来就持有文件的那条根会话」。
//! `insert_statements`（文本）保留给「导出 SQL 脚本」那个出口。

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use engine::persistence::project_db::ProjectDatabaseManager;
use engine::sql::SqlEngine;
use mock::mock_view::{
    MockColumnSpec, MockGenInfo, MockPreview, MockTableConfig, SchemaRequest, SchemaSource,
};
use mock::models::{ColumnDef, GeneratorConfig, MockConfig, MockExportFormat, ScenarioTemplate};
use mock::{
    MockEngine, SCENARIO_PREVIEW_ROWS, new_cancel_token, parse_data_type, sanitize_identifier,
};

use crate::services::nav_runtime;

/// 分析库（DuckDB）路径：**当前项目的项目库** `{项目}/.RSmeta/analytics.duckdb`。
///
/// # 为什么是项目级
///
/// mock 产出的是「这个项目造出来的测试数据」——它属于项目，不属于应用。
/// 早期实现恒取全局分析库（`{全局}/analytics.duckdb`），后果是：造的数据会掉进
/// 共享库并跨项目可见，既违背「窗口 = 项目」的隔离，也让「这份数据哪来的」无从追溯。
/// 要跨项目复用，走**资产库存档**（M6）或**草稿箱**（M5）的升级路径，
/// 而不是让 mock 直接写共享库。
///
/// 未打开项目时返回 `None`：此时落库 / 追加不可用（面板与任务层都给可读原因），
/// 但**生成仍然可用**（只写进程内内存临时表，与库无关）。
pub fn analysis_db_path(project_root: Option<&Path>) -> Option<PathBuf> {
    project_root.map(ProjectDatabaseManager::analysis_db_path)
}

/// 借项目分析库的**会话句柄**跑一段工作（`USE analytics` 已切好）。
///
/// **不得**再 `Connection::open(db_path)`：`.RSmeta/analytics.duckdb` 由进程根连接独占，
/// 同进程开第二条连接（`READ_ONLY` 也算）必报「另一个程序正在使用此文件」（2026-12-10 实测）。
/// 句柄的解析规则（含「根挂在别的项目 → 报错」）统一在
/// [`ProjectDatabaseManager::with_analysis_connection`](engine::persistence::project_db::ProjectDatabaseManager::with_analysis_connection)。
fn with_project_db<T>(
    db_path: &Path,
    work: impl FnOnce(&duckdb::Connection) -> Result<T, String>,
) -> Result<T, String> {
    ProjectDatabaseManager::with_analysis_connection(db_path, work)
}

/// DuckDB 标识符加引号（表名 / 列名都走这一份：名字里带空格、连字符、中文都能用）。
fn quoted(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// 分析库 `main` schema 下的表名（排序）。
fn analysis_tables(conn: &duckdb::Connection) -> Result<Vec<String>, String> {
    let sql = SqlEngine::build_select(
        "information_schema.tables",
        &["table_name", "table_schema"],
        None,
    );
    let mut stmt = conn
        .prepare(&sql)
        .map_err(|e| format!("读取表清单失败: {e}"))?;
    let mut names = Vec::new();
    {
        let mut rows = stmt.query([]).map_err(|e| format!("读取表清单失败: {e}"))?;
        while let Some(row) = rows.next().map_err(|e| format!("读取表清单失败: {e}"))? {
            let schema: String = row.get(1).unwrap_or_default();
            if schema == "main" {
                names.push(row.get::<usize, String>(0).unwrap_or_default());
            }
        }
    }
    names.sort();
    names.dedup();
    Ok(names)
}

/// 未打开项目时的统一理由（落库 / 追加 / 需要读既有表的生成都用它）。
///
/// 写全「替代路径」的原因：用户想把它长存下来时的正常做法是**存档升级**（M6），
/// 只说「请先打开项目」会让人以为功能被砍了。
const NO_PROJECT_DB: &str = "未打开项目：Mock 只写项目分析库（{项目}/.RSmeta/analytics.duckdb）\
——请先打开项目；要长存成资产，用资产库存档（M6）或草稿箱（M5）升级";

/// 分析库中可作追加目标的分析表（读取失败返回空清单：面板显示「暂无表」）。
///
/// 未打开项目时也是空清单——真正的拒绝理由在提交任务时给（此处只负责取候选）。
pub fn existing_tables(project_root: Option<&Path>) -> Vec<String> {
    match analysis_db_path(project_root) {
        Some(path) => existing_tables_at(&path),
        None => Vec::new(),
    }
}

/// [`existing_tables`] 的显式路径版本。
///
/// 文件不存在 → 空清单（**不建库**：面板打开就建库是副作用，第一次真正落库才建）。
pub fn existing_tables_at(path: &Path) -> Vec<String> {
    if !path.is_file() {
        return Vec::new();
    }
    with_project_db(path, analysis_tables).unwrap_or_default()
}

/// 目标表现有行数（表不存在时报错，由调用方转成提示）。
fn table_row_count(conn: &duckdb::Connection, table: &str) -> Result<i64, String> {
    let sql = SqlEngine::build_select(table, &["COUNT(*)"], None);
    conn.query_row(&sql, [], |row| row.get(0))
        .map_err(|_| format!("项目分析库没有表 {table}"))
}

/// 目标表列名（表不存在时报错）。
fn table_columns(conn: &duckdb::Connection, table: &str) -> Result<Vec<String>, String> {
    let sql = SqlEngine::build_select_all(table, Some(0));
    let mut stmt = conn
        .prepare(&sql)
        .map_err(|_| format!("项目分析库没有表 {table}"))?;
    let _rows = stmt
        .query([])
        .map_err(|e| format!("读取表 {table} 结构失败: {e}"))?;
    Ok(stmt.column_names().iter().map(|c| c.to_string()).collect())
}

/// 目标表指定列的 `MAX`（S3 自增接续用）。
///
/// 列不存在 / 表为空 → `Ok(None)`（调用方按「从 1 开始」处理）；
/// 目标表没有该列时**不报错**——v2 不建主键 DDL，追加目标可能是任意结构。
fn max_of_column(
    conn: &duckdb::Connection,
    table: &str,
    column: &str,
) -> Result<Option<i64>, String> {
    let target_columns = table_columns(conn, table)?;
    if !target_columns.iter().any(|c| c == column) {
        return Ok(None);
    }
    let sql = SqlEngine::build_select(table, &[&format!("MAX(\"{column}\")")], None);
    conn.query_row(&sql, [], |row| row.get(0))
        .map_err(|e| format!("读取 {table} 的 {column} 最大值失败: {e}"))
}

/// 追加目标表的现状快照（S3：对话框展示 + 自增起点接续都用它）。
///
/// `pk_column` / `max_pk`：**本次生成的隐含主键**（表配置里 `AutoIncrement` 生成器的列）
/// 对应到目标表同名列的最大值——v2 不建主键 DDL，但自增列就是语义上的主键，
/// 追加时按 `MAX(pk) + 1` 接续（而不是按行数 + 1，行数在目标表被删行后就会偏）。
#[derive(Debug, Clone)]
pub struct TableAppendStatus {
    /// 目标表现有行数
    pub row_count: i64,
    /// 自增（隐含主键）列名；目标表没有该列 / 表配置没有自增列时为 `None`
    pub pk_column: Option<String>,
    /// 自增列现有最大值（表空为 `None`）
    pub max_pk: Option<i64>,
}

/// 追加目标表现状（S3）：行数 + 自增列 MAX。
///
/// `pk_hint` 是**本次生成的自增列名**（表配置里 `AutoIncrement` 生成器的列）：
/// 它对应目标表的隐含主键。目标表没有该列时 `pk_column` 回落 `None`（自增起点按行数 + 1）。
pub fn table_append_status(
    db_path: &Path,
    table: &str,
    pk_hint: Option<&str>,
) -> Result<TableAppendStatus, String> {
    let (row_count, pk_column, max_pk) = with_project_db(db_path, |conn| {
        let row_count = table_row_count(conn, table)?;
        let (pk_column, max_pk) = match pk_hint {
            Some(pk) => {
                let safe = sanitize_identifier(pk);
                // `max_of_column` 已处理「列不存在 → Ok(None)」，目标表没有该列时回落 None
                let max = max_of_column(conn, table, &safe)?;
                let present = table_columns(conn, table)?.iter().any(|c| c == &safe);
                (present.then_some(safe), max)
            }
            None => (None, None),
        };
        Ok::<_, String>((row_count, pk_column, max_pk))
    })?;
    Ok(TableAppendStatus {
        row_count,
        pk_column,
        max_pk,
    })
}

// ==================== 生成 ====================

/// 生成到内存临时表（**不写库**）：`append_to` 给定时按目标表现有行数接续主键自增起点
/// （「追加到既有表」用，此时必须有项目分析库）。
///
/// `db_path` 是 `Option`：**纯生成不碰任何库**（内存临时表是进程级的，与项目无关），
/// 所以「未打开项目」也能生成预览；只有追加需要在生成期读目标表。
///
/// 落库 / 落盘是出口的职责（[`persist_table_at`] / [`append_table_at`] / [`export_file`]）。
pub fn generate_at(
    db_path: Option<&Path>,
    draft: &MockTableConfig,
    append_to: Option<&str>,
) -> Result<MockGenInfo, String> {
    generate_at_with_progress(db_path, draft, append_to, new_cancel_token(), |_, _| {})
}

/// [`generate_at`] 的带进度版本：`on_progress(已完成批次, 总批次)` 由引擎按批回调。
///
/// 回调在工作线程上执行（`Fn + Send + 'static`），只能写共享原子量 / 锁保护的状态，
/// 不得回到 UI 线程。
///
/// S4：`cancel` 是本任务的取消令牌，由任务层创建并持有一份，`cancel()` 置位后
/// 引擎在批次边界返回 `Err("生成已取消")`。
pub fn generate_at_with_progress<F>(
    db_path: Option<&Path>,
    draft: &MockTableConfig,
    append_to: Option<&str>,
    cancel: Arc<AtomicBool>,
    on_progress: F,
) -> Result<MockGenInfo, String>
where
    F: Fn(usize, usize) + Send + 'static,
{
    if draft.columns.is_empty() {
        return Err("没有可用的列定义：请先导入源库结构或手工加列".to_string());
    }

    let mut columns: Vec<ColumnDef> = draft.columns.iter().map(|c| c.def.clone()).collect();
    if let Some(table) = append_to {
        let Some(db_path) = db_path else {
            return Err(NO_PROJECT_DB.to_string());
        };
        let starts = with_project_db(db_path, |conn| {
            // 目标表不存在 → 这里就要报（不要生成完 10 万行才发现没表可追加）
            table_row_count(conn, table)?;
            for def in columns.iter_mut() {
                if let GeneratorConfig::AutoIncrement { step, .. } = def.generator {
                    // S3：自增起点 = 目标表同名列的 MAX + 1（隐含主键；MAX 为空表时从 1 开始）。
                    // 不能按行数 + 1：目标表被删过行后行数会偏，撞主键。
                    let safe = sanitize_identifier(&def.name);
                    let start = match max_of_column(conn, table, &safe)? {
                        Some(max) => max + 1,
                        None => 1,
                    };
                    def.generator = GeneratorConfig::AutoIncrement {
                        start: start.clamp(1, i32::MAX as i64) as i32,
                        step,
                    };
                }
            }
            Ok::<_, String>(())
        });
        starts?;
    }

    let config = MockConfig {
        table_name: draft.table_name.clone(),
        row_count: draft.options.rows,
        seed: draft.options.seed,
        locale: draft.options.locale.clone(),
        // 留一份给结果：出口（落库建表 / 目标列校对）要凭它，不能再去读表配置
        columns: columns.clone(),
    };

    let rt = nav_runtime::bridge_runtime()?;
    let result = rt
        .block_on(MockEngine::generate_with_progress(
            config,
            cancel,
            on_progress,
        ))
        .map_err(|e| format!("Mock 生成失败: {e}"))?;

    Ok(MockGenInfo {
        table_name: result.table_name,
        temp_table_name: result.temp_table_name,
        columns,
        row_count: result.row_count,
        elapsed_ms: result.elapsed_ms,
        preview: flatten_preview(&result.preview),
    })
}

/// 场景模板：一次生成模板里的**全部表**（同样**不写库**，逐表产出内存临时表）。
///
/// 与 [`generate_at`] 的两点不同：
///
/// 1. 目标表 / 列 / 行数全部来自模板——**表配置不参与**（用户的多表选择与表配置互不干扰）；
/// 2. 引擎只回表级摘要（`MockScenarioTableResult` 不带预览），所以这里**逐表**再取一次
///    预览（`MockEngine::preview` 读同一张内存临时表），让面板的通用结果区对每张表都成立。
///
/// 收的是**模板本身**而不是 id：面板允许在生成前改表间关系（关系挂在列上），
/// 按 id 重取会把编辑丢掉。
///
/// 进度回调按「张表」上报（`on_table_progress(已完成表数, 总表数)`），与单表生成的批次量纲不同。
pub fn generate_scenario_at<F>(
    template: &ScenarioTemplate,
    cancel: Arc<AtomicBool>,
    on_table_progress: F,
) -> Result<(String, Vec<MockGenInfo>), String>
where
    F: Fn(usize, usize) + Send + 'static,
{
    if template.tables.is_empty() {
        return Err(format!("场景模板「{}」没有可生成的表", template.name));
    }
    // 引用在生成前先校验：父表 / 父列不合适就报可读原因，不拖到生成中途
    MockEngine::resolve_reference_domains(template).map_err(|e| format!("表间关系有问题：{e}"))?;

    let rt = nav_runtime::bridge_runtime()?;
    let scenario = rt
        .block_on(MockEngine::generate_scenario(
            template,
            cancel,
            on_table_progress,
        ))
        .map_err(|e| format!("场景生成失败: {e}"))?;

    let mut tables = Vec::with_capacity(scenario.tables.len());
    for table in &scenario.tables {
        let preview = MockEngine::preview(&table.temp_table_name, SCENARIO_PREVIEW_ROWS)
            .map_err(|e| format!("读取 {} 的预览失败: {e}", table.table_name))?;
        // 列定义取模板里那张表的（与引擎拿去建临时表的是同一份）：出口据此建同名同列的表
        let columns = template
            .tables
            .iter()
            .find(|t| t.name == table.table_name)
            .map(|t| t.columns.clone())
            .ok_or_else(|| format!("模板里找不到表 {}", table.table_name))?;
        tables.push(MockGenInfo {
            table_name: table.table_name.clone(),
            temp_table_name: table.temp_table_name.clone(),
            columns,
            row_count: table.row_count,
            elapsed_ms: table.elapsed_ms,
            preview: flatten_preview(&preview),
        });
    }

    Ok((scenario.template_name, tables))
}

// ==================== 出口：落库 ====================

/// 落库方式（[`land_temp_table`] 的入参）。
enum LandMode<'a> {
    /// 新建：表已存在即报错（不覆盖别人的持久表）
    Create,
    /// 追加：`unique_columns` 先做冲突预检（S3：撞了就整批拒绝）
    Append { unique_columns: &'a [String] },
}

/// 中转 parquet 的路径（进程临时目录；成败都由本模块删）。
///
/// 用进程 id + 纳秒后缀就够了：同一进程内并发落库的两次调用也不会撞名。
fn landing_parquet_path() -> PathBuf {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    std::env::temp_dir().join(format!(
        "rds_mock_land_{}_{}.parquet",
        std::process::id(),
        stamp
    ))
}

/// 临时表落地：`COPY` 出 parquet → **项目分析库会话**里 `read_parquet` 建表 / 追加 → 删中转 → 收临时表。
///
/// 为什么不能再用 `MockEngine::write_temp_table_to_database`（原来的 ATTACH 直写）：
/// 项目分析库由进程根连接独家持有，mock 自己的内存实例 `ATTACH` 同一个文件必报
/// 「另一个程序正在使用此文件」（2026-12-10 实测）。改成 parquet 中转后，数据仍然全程在
/// DuckDB 内部流动（只是多落一次盘），而写入方变成**本来就持有文件的那条根会话**。
///
/// 语义保持：
/// - 建表失败（同名已存在）→ 报可读原因、不动既有表；
/// - 追加的列清单取自**临时表自身**（目标表多出的列走默认值）；缺列在写入前就报；
/// - 落地成功才收临时表；失败留着，重试还要它。
fn land_temp_table(
    db_path: &Path,
    temp_table: &str,
    target: &str,
    columns: &[String],
    mode: LandMode<'_>,
) -> Result<i64, String> {
    let parquet = landing_parquet_path();
    let result = (|| -> Result<i64, String> {
        MockEngine::export_temp_to_parquet(temp_table, &parquet)
            .map_err(|e| format!("把临时表导出成中转文件失败: {e}"))?;
        let literal = parquet
            .to_string_lossy()
            .replace('\\', "/")
            .replace('\'', "''");
        let source = format!("read_parquet('{literal}')");
        let target_sql = quoted(target);

        with_project_db(db_path, |conn| {
            match mode {
                LandMode::Create => {
                    let sql = format!("CREATE TABLE {target_sql} AS SELECT * FROM {source}");
                    if let Err(error) = conn.execute_batch(&sql) {
                        let text = error.to_string();
                        return Err(if text.contains("already exists") || text.contains("已存在") {
                            format!("项目分析库已存在表 {target}：请改用「追加到既有表」")
                        } else {
                            format!("在项目分析库建表 {target} 失败: {text}")
                        });
                    }
                }
                LandMode::Append { unique_columns } => {
                    let target_columns = table_columns(conn, target)?;
                    let missing: Vec<String> = columns
                        .iter()
                        .filter(|name| !target_columns.iter().any(|t| t == *name))
                        .cloned()
                        .collect();
                    if !missing.is_empty() {
                        return Err(format!(
                            "目标表 {target} 缺少列：{}（列结构需一致）",
                            missing.join("、")
                        ));
                    }
                    // S3：唯一列冲突预检——把「撞了哪个列」讲清楚，而不是把约束错误原样抛出去
                    for column in unique_columns {
                        let probe = format!(
                            "SELECT 1 FROM {target_sql} WHERE {} IN \
                             (SELECT {} FROM {source}) LIMIT 1",
                            quoted(column),
                            quoted(column)
                        );
                        let hit = conn
                            .query_row(&probe, [], |row| row.get::<_, i32>(0))
                            .map_err(|e| format!("追加冲突预检失败（{column}）：{e}"))?;
                        if hit == 1 {
                            return Err(format!(
                                "追加被拒绝：目标表已有 {column} 与本次生成相同的值（唯一列不能重复）\
                                 ——请调整列参数或删掉目标表里的冲突行"
                            ));
                        }
                    }
                    let col_list = columns
                        .iter()
                        .map(|name| quoted(name))
                        .collect::<Vec<_>>()
                        .join(", ");
                    let sql = format!(
                        "INSERT INTO {target_sql} ({col_list}) SELECT {col_list} FROM {source}"
                    );
                    conn.execute_batch(&sql)
                        .map_err(|e| format!("追加到 {target} 失败: {e}"))?;
                }
            }
            table_row_count(conn, target)
        })
    })();

    // 中转文件无论成败都不留（同 `materialize` 的口径）
    let _ = std::fs::remove_file(&parquet);
    if result.is_ok() {
        // 落地完成 = 这张临时表的用处在当下结束了（用户口径「落地完即关」）；
        // 失败路径不删，重试还要它。
        if let Err(error) = MockEngine::drop_temp_table(temp_table) {
            tracing::warn!("mock 落地后收临时表 {temp_table} 失败：{error}");
        }
    }
    result
}

/// 出口：在分析库**新建**表（已存在 → `Err`，面板据此引导改用「追加」）。
///
/// 目标表名与列定义都取自**结果自己**（[`MockGenInfo`]）：`info.table_name` 建表，
/// `info.columns` 定列清单——场景模板的多张表因此能各自落到自己的表名下。
///
/// 写入失败时不留下半成品空表：`CREATE TABLE AS` 是单条语句，失败即无表。
pub fn persist_table_at(db_path: &Path, info: &MockGenInfo) -> Result<i64, String> {
    let name = info.table_name.trim().to_string();
    if name.is_empty() {
        return Err("目标表名不能为空".to_string());
    }
    let columns: Vec<String> = info
        .columns
        .iter()
        .map(|def| sanitize_identifier(&def.name))
        .collect();
    // 同名预检放在导出**之前**：临时表落地成功即被收掉，第二次点「落库」时它已经不存在了，
    // 那时再报「临时表不存在」就完全盖住了真正的原因（表已存在，该改用「追加」）。
    if db_path.is_file() {
        let existing = with_project_db(db_path, analysis_tables)?;
        if existing.iter().any(|t| t == &name) {
            return Err(format!("项目分析库已存在表 {name}：请改用「追加到既有表」"));
        }
    }
    land_temp_table(
        db_path,
        &info.temp_table_name,
        &name,
        &columns,
        LandMode::Create,
    )
}

/// 出口：追加到分析库既有表（返回表内总行数）。
///
/// 列结构必须一致：缺失列直接报错，不让 DuckDB 的原始错误冒到界面上。
pub fn append_table_at(db_path: &Path, info: &MockGenInfo, table: &str) -> Result<i64, String> {
    let columns: Vec<String> = info
        .columns
        .iter()
        .map(|def| sanitize_identifier(&def.name))
        .collect();
    // S3：本批次要保全局唯一的列 = 临时表里 `unique: true` 的列
    let unique_columns: Vec<String> = info
        .columns
        .iter()
        .filter(|def| def.unique)
        .map(|def| sanitize_identifier(&def.name))
        .collect();
    land_temp_table(
        db_path,
        &info.temp_table_name,
        table,
        &columns,
        LandMode::Append {
            unique_columns: &unique_columns,
        },
    )
}

// ==================== 出口：落盘 ====================

/// 出口：导出文件（CSV / Parquet / Xlsx / SQL INSERT）。
///
/// 表名取自结果自己（`info.table_name`），不是表配置。它**只在 SQL INSERT 里出现**
/// （`INSERT INTO "<表名>"`）；CSV / Parquet / Xlsx 是表格数据，只有列头、没有表名。
pub fn export_file(
    info: &MockGenInfo,
    format: &MockExportFormat,
    path: &str,
) -> Result<String, String> {
    MockEngine::export(
        &info.temp_table_name,
        format,
        Some(path),
        Some(&info.table_name),
    )
    .map_err(|e| format!("导出失败: {e}"))
    .map(|_| format!("已导出：{path}"))
}

/// 出口：保存到草稿箱项目目录（`{项目}/scratchpad/mock/`）。
///
/// 必须落在 `scratchpad/` 下面：草稿箱面板只扫项目的 scratchpad 目录树，
/// 写到 `{项目}/mock/` 草稿箱根本列不出来（2026-10-18 用户指出）。
pub fn save_scratchpad(
    info: &MockGenInfo,
    format: &MockExportFormat,
    project_root: Option<&Path>,
) -> Result<String, String> {
    let root =
        project_root.ok_or_else(|| "未打开项目：草稿箱不可用（请先打开或新建项目）".to_string())?;
    let dir = root.join("scratchpad").join("mock");
    std::fs::create_dir_all(&dir).map_err(|e| format!("创建 {} 失败: {e}", dir.display()))?;
    let dir_text = dir.to_string_lossy().to_string();
    let path =
        MockEngine::save_to_scratchpad(&info.temp_table_name, &info.table_name, format, &dir_text)
            .map_err(|e| format!("保存到草稿箱失败: {e}"))?;
    Ok(format!("已保存到草稿箱：{path}"))
}

/// 项目切换 / 关闭时清掉本进程的 mock 临时表（返回被删表名）。
///
/// 临时表建在 engine 的**进程级内存库**里，不随项目切换释放；宿主在切项目时调它，
/// 并让 mock 面板作废旧预览（见 `components::project_host::clear_mock_temp_tables`）。
/// 失败（拿不到内存库）不报错：清理失败最多是多占一点内存，不影响主流程。
pub fn clear_temp_tables() -> Vec<String> {
    mock::MockEngine::clear_temp_tables().unwrap_or_default()
}

/// 非阻塞版：`None` = 内存库连接正忙（有任务在跑），留给调用方稍后重试。
pub fn try_clear_temp_tables() -> Option<Vec<String>> {
    mock::MockEngine::try_clear_temp_tables().ok().flatten()
}

/// 预览的**重查取样**：重查内存临时表，取前 `limit` 行（可选按某列排序）。
///
/// `Ok(None)` = 内存库连接正被别的任务占用（有任务在跑）：预览取样是随手动作，
/// 不值得为它等一个不可取消的出口任务，交由面板给出一句可读解释并保持现状。
pub fn preview_sample(
    temp_table: &str,
    order: Option<(&str, bool)>,
    limit: usize,
) -> Result<Option<MockPreview>, String> {
    let preview =
        mock::MockEngine::try_preview_sample(temp_table, order, limit).map_err(
            |e| match order {
                Some((column, _)) => format!("按「{column}」排序取样失败：{e}"),
                None => format!("取样失败：{e}"),
            },
        )?;
    Ok(preview.as_ref().map(flatten_preview))
}

/// 工具栏「刷新」：重读内存临时表的**当前行数**（测试中改过属性后同步清单）。
///
/// `Ok(None)` = 内存库连接正被别的任务占用：调用方保持现状（与 `preview_sample` 同一口径）。
pub fn temp_table_row_count(temp_table: &str) -> Result<Option<i64>, String> {
    mock::MockEngine::try_temp_table_row_count(temp_table)
        .map_err(|e| format!("重读临时表行数失败：{e}"))
}

/// 预览：载荷行值 → 字符串网格（视图层不依赖 Arrow）。
///
/// `read_preview` 只交付列式载荷，行值经 [`QueryResult::to_rows`] 统一取。
fn flatten_preview(preview: &shared::models::QueryResult) -> MockPreview {
    let rows = preview.to_rows();
    MockPreview {
        columns: preview.columns.clone(),
        rows: rows
            .iter()
            .map(|row| {
                row.iter()
                    .map(|value| match value {
                        shared::models::Value::Null => "NULL".to_string(),
                        other => other.to_string(),
                    })
                    .collect()
            })
            .collect(),
    }
}

// ==================== 来源与结构导入 ====================

/// 可导入结构的连接：来自工作台连接清单（`Shared::connections`）。
pub fn schema_sources(connections: &[crate::view::ConnectionItem]) -> Vec<SchemaSource> {
    connections
        .iter()
        .map(|c| SchemaSource {
            conn_id: c.id.clone(),
            label: c.name.clone(),
            catalog: c.database.clone().unwrap_or_default(),
            schema: c.schema.clone().unwrap_or_default(),
        })
        .collect()
}

/// 读源库某表的列结构 → mock 列规格（智能映射含置信度与示例值）。
///
/// cache-aside：**先查连接级 L2 缓存**（SQLite，同步、快），未命中再**实时内省**
/// （走 `MetadataService`，需要 tokio → 复用进程级桥接运行时），并尽力回写 L2。
pub fn import_columns(
    request: &SchemaRequest,
    project_root: Option<&str>,
) -> Result<Vec<MockColumnSpec>, String> {
    if request.conn_id.trim().is_empty() {
        return Err("请选择连接".to_string());
    }
    if request.table.trim().is_empty() {
        return Err("请填写表名".to_string());
    }
    let details = load_column_details(request, project_root)?;
    map_details(&details)
}

/// 读列详情（唯一实现）：L2 命中即返回，未命中实时内省并回写。
fn load_column_details(
    request: &SchemaRequest,
    project_root: Option<&str>,
) -> Result<Vec<engine::driver::traits::ColumnDetail>, String> {
    let schema = if request.schema.trim().is_empty() {
        "main"
    } else {
        request.schema.trim()
    };
    let catalog = request.catalog.trim();

    // 1) 连接级 L2 缓存（cache-aside 的读半边）
    let cache = database::cache::NavCache::open(&request.conn_id, project_root);
    let schema_id = cache.as_ref().and_then(|c| c.schema_id(catalog, schema));
    if let (Some(cache), Some(schema_id)) = (cache.as_ref(), schema_id)
        && let Some(columns) = cache.columns(schema_id, &request.table) {
            return Ok(columns);
        }

    // 2) 未命中：实时内省（驱动内省是 async，跑在进程级桥接运行时上）
    let rt = nav_runtime::bridge_runtime()?;
    let service =
        database::metadata_service::MetadataService::new(engine::get_connection_manager().clone());
    let columns = rt
        .block_on(service.list_columns(&request.conn_id, catalog, schema, &request.table))
        .map_err(|e| format!("读取源表结构失败: {e}"))?;
    if columns.is_empty() {
        return Err(format!(
            "源表 {catalog}.{schema}.{} 没有列信息（连接可能已断开，或表不存在）",
            request.table
        ));
    }

    // 3) 尽力回写 L2（写失败静默，不影响本次结果）
    if let (Some(cache), Some(schema_id)) = (cache.as_ref(), schema_id) {
        cache.put_columns(schema_id, &request.table, &columns);
    }
    Ok(columns)
}

/// 列详情 → mock 列规格（类型串唯一入口 + 智能映射）。
///
/// 类型串解析失败（如 `DECIMAL(4,10)` 标度大于精度）**整体报错**而不是悄悄落回默认列：
/// 坏类型不拦下来，生成期建表也会被 DuckDB 拒绝，届时错误就与「哪一列」对不上了。
fn map_details(
    details: &[engine::driver::traits::ColumnDetail],
) -> Result<Vec<MockColumnSpec>, String> {
    details
        .iter()
        .enumerate()
        .map(|(index, detail)| {
            map_column(
                index,
                &detail.name,
                &detail.data_type,
                detail.nullable,
                detail.is_primary_key,
            )
        })
        .collect()
}

/// 单列的「类型 → 生成器」映射（列结构映射的**唯一实现**）。
///
/// 抽出来的原因：列来源不止驱动内省一条——项目分析库里的表直接从
/// `information_schema.columns` 读（见 [`import_columns_from_analytics`]），
/// 两条路必须给出同一份 [`MockColumnSpec`]，否则同一个列会因入口不同而生成规则不同。
fn map_column(
    index: usize,
    name: &str,
    data_type: &str,
    nullable: bool,
    primary_key: bool,
) -> Result<MockColumnSpec, String> {
    let parsed = parse_data_type(data_type)
        .map_err(|e| format!("列「{name}」的类型「{data_type}」不合法：{e}"))?;
    let mapped = MockEngine::map_column(name, data_type).ok();
    let (generator, confidence, sample_value) = match mapped {
        Some(response) => (
            response.generator,
            response.confidence,
            response.sample_value,
        ),
        // 映射失败（理论上不会）：退到类型兜底，置信度标 low
        None => (
            GeneratorConfig::RandomInt { min: 0, max: 10000 },
            "low".to_string(),
            String::new(),
        ),
    };
    Ok(MockColumnSpec {
        id: index as u64 + 1,
        def: ColumnDef {
            name: name.to_string(),
            data_type: parsed,
            generator,
            nullable_ratio: if nullable { 0.1 } else { 0.0 },
            unique: primary_key,
            dependency: None,
        },
        confidence,
        sample_value,
        // 从库表推断出来的列没有「用户点中的自定义生成器」身份
        user_generator: None,
    })
}

/// 从**项目分析库**里的表读列结构（数据对象面板的「作为 Mock 结构来源」）。
///
/// 为什么不走 [`import_columns`]：那条路要 `conn_id`（它查的是**源库**的表）。
/// 数据对象面板里的表（项目自建 / 结果集落库 / 表型资产）是**本项目分析库**里的表，
/// 没有连接可填，只能就地读 `information_schema.columns`（与
/// `persist_jobs::count_columns` 同一张视图；`DESCRIBE` 在本仓拿不到结果集）。
///
/// 只读打开：仅取结构，不能因为看一眼 schema 就把库锁住或写脏。
pub fn import_columns_from_analytics(
    project_root: Option<&Path>,
    table: &str,
) -> Result<Vec<MockColumnSpec>, String> {
    if table.trim().is_empty() {
        return Err("表名为空".to_string());
    }
    let path = analysis_db_path(project_root).ok_or_else(|| {
        "未打开项目：这张表的列结构要读项目分析库（{项目}/.RSmeta/analytics.duckdb）".to_string()
    })?;
    let config = duckdb::Config::default()
        .access_mode(duckdb::AccessMode::ReadOnly)
        .map_err(|e| format!("打开分析库失败: {e}"))?;
    let conn = duckdb::Connection::open_with_flags(&path, config)
        .map_err(|e| format!("打开分析库失败: {e}（可能正被别的操作占用）"))?;
    analytics_columns(&conn, table)?
        .into_iter()
        .enumerate()
        .map(|(index, (name, data_type, nullable))| {
            map_column(index, &name, &data_type, nullable, false)
        })
        .collect()
}

/// 面板「属性」窗口用：项目分析库里某表的列结构（`(列名, 类型, 可空)`）。
///
/// 与 [`import_columns_from_analytics`] 同一条只读路径，但**不做** Generator 映射——
/// 属性窗口只回答"有哪些列"，不生成 Mock 结构。
pub fn table_columns_in_analytics(
    project_root: Option<&Path>,
    table: &str,
) -> Result<Vec<(String, String, bool)>, String> {
    if table.trim().is_empty() {
        return Err("表名为空".to_string());
    }
    let path = analysis_db_path(project_root).ok_or_else(|| {
        "未打开项目：列结构要读项目分析库（{项目}/.RSmeta/analytics.duckdb）".to_string()
    })?;
    let config = duckdb::Config::default()
        .access_mode(duckdb::AccessMode::ReadOnly)
        .map_err(|e| format!("打开分析库失败: {e}"))?;
    let conn = duckdb::Connection::open_with_flags(&path, config)
        .map_err(|e| format!("打开分析库失败: {e}（可能正被别的操作占用）"))?;
    analytics_columns(&conn, table)
}

/// 分析库里某表的列 `(列名, 类型, 可空)`，按 `ordinal_position` 排序。
///
/// 抽成 `pub(crate)` 是为了让测试能钉住「读出来的列序与类型就是库里那份」，
/// 不必启动整个面板。
pub(crate) fn analytics_columns(
    conn: &duckdb::Connection,
    table: &str,
) -> Result<Vec<(String, String, bool)>, String> {
    // `schema.table` 与裸表名都认：表型资产只存在于 `rds_archive`。
    let (schema, name) = table
        .rsplit_once('.')
        .map(|(schema, name)| (schema.trim_matches('"'), name.trim_matches('"')))
        .unwrap_or(("main", table.trim_matches('"')));
    let mut stmt = conn
        .prepare(
            "SELECT column_name, data_type, is_nullable \
             FROM information_schema.columns \
             WHERE table_name = ?1 AND table_schema = ?2 \
             ORDER BY ordinal_position",
        )
        .map_err(|e| format!("读取列结构失败: {e}"))?;
    let rows = stmt
        .query_map(duckdb::params![name, schema], |row| {
            let nullable: String = row.get(2)?;
            Ok((row.get(0)?, row.get(1)?, nullable.eq_ignore_ascii_case("YES")))
        })
        .map_err(|e| format!("读取列结构失败: {e}"))?;
    let columns: Vec<_> = rows.filter_map(Result::ok).collect();
    if columns.is_empty() {
        return Err(format!(
            "表「{table}」不在项目分析库里（临时结果集只存在于内存，表型资产要最新版本还在库里）"
        ));
    }
    Ok(columns)
}

/// 任意 **FROM 表达式**的列 `(列名, 类型, 可空)`，按 `DESCRIBE` 的原序。
///
/// 表资产的 parquet 快照走这条：分析库里没有这张表，`information_schema.columns`
/// 查不到任何东西（报"表不在项目分析库里"会误导），列结构只在 blob 自己的元数据里。
/// 单独开一条内存连接读元数据：不动项目分析库，也不占分析实例的锁。
pub fn columns_of_from_expr(from_expr: &str) -> Result<Vec<(String, String, bool)>, String> {
    let expr = from_expr.trim();
    if expr.is_empty() {
        return Err("取数表达式为空，读不到列结构".to_string());
    }
    let conn = duckdb::Connection::open_in_memory().map_err(|e| format!("打开 DuckDB 失败: {e}"))?;
    // `DESCRIBE <表函数>` 是语法错误，必须写成 `DESCRIBE SELECT * FROM …`
    let mut stmt = conn
        .prepare(&format!("DESCRIBE SELECT * FROM {expr}"))
        .map_err(|e| format!("读取列结构失败: {e}"))?;
    let rows = stmt
        .query_map([], |row| {
            let nullable: String = row.get(2)?;
            Ok((row.get(0)?, row.get(1)?, nullable.eq_ignore_ascii_case("YES")))
        })
        .map_err(|e| format!("读取列结构失败: {e}"))?;
    let columns: Vec<_> = rows.filter_map(Result::ok).collect();
    if columns.is_empty() {
        return Err(format!("这个来源读不出列结构：{expr}"));
    }
    Ok(columns)
}

#[cfg(test)]
mod tests {
    use super::{analytics_columns, columns_of_from_expr};

    /// 读列结构这条新路必须与「库里那份」一致：列序（`ordinal_position`）、类型、可空。
    /// 表不在库里时要有可读原因——不能静默给空列表（面板会拿空草稿当成功）。
    #[test]
    fn analytics_columns_read_order_types_and_nullability() {
        let dir = std::env::temp_dir().join(format!("rds-mock-schema-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("建临时目录");
        let path = dir.join("analytics.duckdb");
        let _ = std::fs::remove_file(&path);

        let conn = duckdb::Connection::open(&path).expect("建分析库");
        conn.execute_batch(
            "CREATE TABLE res_x (id INTEGER NOT NULL, name VARCHAR, price DOUBLE)",
        )
        .expect("建表");

        let columns = analytics_columns(&conn, "res_x").expect("读列结构");
        let names: Vec<&str> = columns.iter().map(|c| c.0.as_str()).collect();
        assert_eq!(names, vec!["id", "name", "price"]);
        assert_eq!(columns[1].1, "VARCHAR");
        // NOT NULL 的列不能被当成可空（否则 mock 会往里灌 NULL）
        assert!(!columns[0].2, "id 是 NOT NULL");
        assert!(columns[1].2, "name 可空");

        let missing = analytics_columns(&conn, "no_such_table");
        assert!(missing.is_err(), "不在库里的表必须报错，不能给空列表");

        drop(conn);
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// parquet 快照的列结构走 `DESCRIBE`：它不在 `information_schema` 里，
    /// 用表名那套查只会得到"表不在项目分析库里"。
    #[test]
    fn parquet_expression_columns_come_from_the_blob() {
        let dir = std::env::temp_dir().join(format!("rds-mock-parquet-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("建临时目录");
        let blob = dir.join("snap.parquet");
        let _ = std::fs::remove_file(&blob);

        let conn = duckdb::Connection::open_in_memory().expect("内存库");
        let literal = blob.display().to_string().replace('\\', "/").replace('\'', "''");
        conn.execute_batch(&format!(
            "COPY (SELECT 1 AS id, 'x' AS name) TO '{literal}' (FORMAT parquet)"
        ))
        .expect("写 parquet");
        drop(conn);

        let expr = format!("read_parquet('{literal}')");
        let columns = columns_of_from_expr(&expr).expect("读 blob 列结构");
        let names: Vec<&str> = columns.iter().map(|c| c.0.as_str()).collect();
        assert_eq!(names, vec!["id", "name"]);

        // 空表达式与读不到的来源都要给原因，不能静默给空列表
        assert!(columns_of_from_expr("  ").is_err());
        assert!(columns_of_from_expr("read_parquet('/no/such/file.parquet')").is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }
}

