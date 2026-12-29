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
//! **落库的目标是一个 schema，不是库根**：工作集落库进 `mock`（分析库初始化就建好的
//! 固定容器），场景落库进「场景名 = schema 名」那个容器。早期实现无前缀、一律落 `main`，
//! 造出来的表与项目分析表混在一层，既分不清来源也分不清责任。
//!
//! | 动作 | 目标 | 语义 |
//! | --- | --- | --- |
//! | `generate_at_with_progress` | 内存临时表（DuckDB `temp_mock_*`） | **不写库**：只产数据 + 预览（按批回调进度）；与库无关，未打开项目也能跑 |
//! | `generate_scenario_at` | 内存临时表（模板里的每张表一张） | **不写库**：按内置场景模板一次生成多张表，逐表补预览；进度按「张表」计 |
//! | `conflicting_tables_at` | 项目分析库（只读） | 落库前的撞名探测：返回目标 schema 里已存在的同名表，**不写任何东西** |
//! | `persist_table_at` | 项目分析库 `<schema>.<表名>` | `Create` 建新表（同名报错）/ `Replace` 覆盖同名表；**不做数据追加** |
//! | `export_file` | 调用方指定路径 | CSV / Parquet / Xlsx / SQL INSERT |
//! | `save_scratchpad` | `{项目}/scratchpad/mock/` | 时间戳命名；无项目报错（草稿箱只扫 scratchpad 树，必须落在它下面） |
//! | `preview_sample` | 内存临时表（`temp_mock_*`） | **只读重查**：前 N 行（可选按某列排序；不是就地重排取样窗口）；拿不到内存库锁则 `None` |
//!
//! **为什么没有「追加到既有表」**：表名与行数都是生成参数，同一张表再生成一遍是
//! 「另一份数据」而不是「接着往上写」；真要合在一起，落库后在工作区里 SQL 即可，
//! 不该由 Mock 出口替用户决定。撞名时的两条路只有「覆盖」与「换个名字新建」。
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
use mock::mock_view::{
    LandMode, MockColumnSpec, MockGenInfo, MockPreview, MockTableConfig, SchemaRequest,
    SchemaSource,
};
use mock::models::{ColumnDef, GeneratorConfig, MockConfig, MockExportFormat, ScenarioTemplate};
use mock::{MockEngine, SCENARIO_PREVIEW_ROWS, new_cancel_token, parse_data_type};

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
/// 未打开项目时返回 `None`：此时落库不可用（面板给可读原因、按钮禁用），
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

/// SQL 字符串字面量（单引号翻倍；注释里的换行 / 反斜杠原样保留，DuckDB 接受）。
fn literal(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

/// 去掉首尾空白；全空白视为「没写注释」。
fn non_blank(raw: &str) -> Option<&str> {
    let trimmed = raw.trim();
    (!trimmed.is_empty()).then_some(trimmed)
}

/// 指定 schema 下的表名（排序）。schema 不存在 → 空清单。
///
/// 用 `information_schema` 而不是 `duckdb_tables()`：前者在会话已 `USE analytics` 时
/// 只列本库，也不会把附着的其它库算进来。
fn tables_in_schema(conn: &duckdb::Connection, schema: &str) -> Result<Vec<String>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT table_name FROM information_schema.tables \
             WHERE table_catalog = current_database() AND table_schema = ?1 ORDER BY 1",
        )
        .map_err(|e| format!("读取 {schema} 的表清单失败: {e}"))?;
    let mut names = stmt
        .query_map([schema], |row| row.get::<_, String>(0))
        .map_err(|e| format!("读取 {schema} 的表清单失败: {e}"))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("读取 {schema} 的表清单失败: {e}"))?;
    names.dedup();
    Ok(names)
}

/// 落库前的撞名探测：`schema` 里已经存在的那些 `names`（保持 `names` 的顺序）。
///
/// 为什么先探测再落库：撞名之后「覆盖」还是「换个名字新建」只能由用户决定，
/// 任务跑起来之后再回头问就把已落的那几张悬在半空。探测是只读轻动作；
/// 探测与落库之间的竞态由 [`persist_table_at`] 的 `Create` 同名兜底负责（仍报错，不会覆盖）。
///
/// 未打开项目 / 库文件不存在 / 读失败 → 空清单（没有冲突可言，落库自己会给出原因）。
pub fn conflicting_tables(
    project_root: Option<&Path>,
    schema: &str,
    names: &[String],
) -> Vec<String> {
    match analysis_db_path(project_root) {
        Some(path) => conflicting_tables_at(&path, schema, names),
        None => Vec::new(),
    }
}

/// [`conflicting_tables`] 的显式路径版本（集成测试用；**不建库**）。
pub fn conflicting_tables_at(path: &Path, schema: &str, names: &[String]) -> Vec<String> {
    if !path.is_file() {
        return Vec::new();
    }
    let existing = with_project_db(path, |conn| tables_in_schema(conn, schema)).unwrap_or_default();
    names
        .iter()
        .filter(|name| existing.iter().any(|table| table == *name))
        .cloned()
        .collect()
}

/// 目标表现有行数（表不存在时报错，由调用方转成提示）。
fn table_row_count(conn: &duckdb::Connection, schema: &str, table: &str) -> Result<i64, String> {
    let sql = format!("SELECT COUNT(*) FROM {}.{}", quoted(schema), quoted(table));
    conn.query_row(&sql, [], |row| row.get(0))
        .map_err(|_| format!("{schema} 里没有表 {table}"))
}

// ==================== 生成 ====================

/// 生成到内存临时表（**不写库**）。
///
/// 纯内存动作：临时表建在进程级内存库上，与项目、与任何 `.duckdb` 文件都无关，
/// 所以未打开项目也能生成预览。落库 / 落盘是出口的职责（[`persist_table_at`] / [`export_file`]）。
pub fn generate_at(draft: &MockTableConfig) -> Result<MockGenInfo, String> {
    generate_at_with_progress(draft, new_cancel_token(), |_, _| {})
}

/// [`generate_at`] 的带进度版本：`on_progress(已完成批次, 总批次)` 由引擎按批回调。
///
/// 回调在工作线程上执行（`Fn + Send + 'static`），只能写共享原子量 / 锁保护的状态，
/// 不得回到 UI 线程。
///
/// S4：`cancel` 是本任务的取消令牌，由任务层创建并持有一份，`cancel()` 置位后
/// 引擎在批次边界返回 `Err("生成已取消")`。
pub fn generate_at_with_progress<F>(
    draft: &MockTableConfig,
    cancel: Arc<AtomicBool>,
    on_progress: F,
) -> Result<MockGenInfo, String>
where
    F: Fn(usize, usize) + Send + 'static,
{
    if draft.columns.is_empty() {
        return Err("没有可用的列定义：请先导入源库结构或手工加列".to_string());
    }

    let columns: Vec<ColumnDef> = draft.columns.iter().map(|c| c.def.clone()).collect();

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
        table_comment: draft.table_comment.clone(),
        column_comments: draft.columns.iter().map(|c| c.comment.clone()).collect(),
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
            // 场景模板（旧的多表路径）不带注释：注释是设计态资产，模板里没有这一层
            table_comment: String::new(),
            column_comments: Vec::new(),
            row_count: table.row_count,
            elapsed_ms: table.elapsed_ms,
            preview: flatten_preview(&preview),
        });
    }

    Ok((scenario.template_name, tables))
}

// ==================== 出口：落库 ====================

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

/// 临时表落地：`COPY` 出 parquet → **项目分析库会话**里写进 `<schema>.<表名>` → 删中转 → 收临时表。
///
/// 为什么不能再用 `MockEngine::write_temp_table_to_database`（原来的 ATTACH 直写）：
/// 项目分析库由进程根连接独家持有，mock 自己的内存实例 `ATTACH` 同一个文件必报
/// 「另一个程序正在使用此文件」（2026-12-10 实测）。改成 parquet 中转后，数据仍然全程在
/// DuckDB 内部流动（只是多落一次盘），而写入方变成**本来就持有文件的那条根会话**。
///
/// 语义：
/// - 目标一律是 `<schema>.<table>`，schema 不存在就地建（`mock` 由分析库初始化建好，
///   场景 schema 第一次落库时建——两条路径都靠这一句兜底）；
/// - `Create` 撞名 → 报可读原因、不动既有表；`Replace` → `CREATE OR REPLACE` 整表重建；
/// - **表 / 列注释在建表之后补**：CTAS 不带注释，`CREATE OR REPLACE` 还会把旧注释清空
///   （2026-12-22 用仓库自带 duckdb.dll 实测），所以每次落库都按设计态重写一遍；
///   注释为空则不发语句（NULL 与空串在观测上都不该出现）。
/// - 落地成功才收临时表；失败留着，重试还要它。
fn land_temp_table(
    db_path: &Path,
    info: &MockGenInfo,
    schema: &str,
    mode: LandMode,
) -> Result<i64, String> {
    let parquet = landing_parquet_path();
    let temp_table = &info.temp_table_name;
    let target = info.table_name.trim();
    let result = (|| -> Result<i64, String> {
        MockEngine::export_temp_to_parquet(temp_table, &parquet)
            .map_err(|e| format!("把临时表导出成中转文件失败: {e}"))?;
        let file = format!(
            "read_parquet({})",
            literal(&parquet.to_string_lossy().replace('\\', "/"))
        );
        let qualified = format!("{}.{}", quoted(schema), quoted(target));

        with_project_db(db_path, |conn| {
            conn.execute_batch(&format!("CREATE SCHEMA IF NOT EXISTS {}", quoted(schema)))
                .map_err(|e| format!("创建 schema {schema} 失败: {e}"))?;
            let sql = match mode {
                LandMode::Create => format!("CREATE TABLE {qualified} AS SELECT * FROM {file}"),
                LandMode::Replace => {
                    format!("CREATE OR REPLACE TABLE {qualified} AS SELECT * FROM {file}")
                }
            };
            if let Err(error) = conn.execute_batch(&sql) {
                let text = error.to_string();
                return Err(
                    if text.contains("already exists") || text.contains("已存在") {
                        format!("{schema} 里已有表 {target}：请选择覆盖，或换个表名再落库")
                    } else {
                        format!("在 {schema} 里建表 {target} 失败: {text}")
                    },
                );
            }
            write_comments(conn, schema, target, &qualified, info)
                .map_err(|e| format!("{schema}.{target} 已建好，但写注释失败: {e}"))?;
            table_row_count(conn, schema, target)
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

/// 把设计态的注释写成 `COMMENT ON TABLE / COLUMN`（空注释跳过）。
///
/// schema 注释不在这里：DuckDB 2.0.1 的 `COMMENT ON SCHEMA` 未实现
/// （实测 `Not implemented Error`，`duckdb_schemas().comment` 恒空）。
fn write_comments(
    conn: &duckdb::Connection,
    schema: &str,
    table: &str,
    qualified: &str,
    info: &MockGenInfo,
) -> Result<(), String> {
    let mut statements: Vec<String> = Vec::new();
    if let Some(comment) = non_blank(&info.table_comment) {
        statements.push(format!(
            "COMMENT ON TABLE {qualified} IS {}",
            literal(comment)
        ));
    }
    for (index, column) in info.columns.iter().enumerate() {
        let Some(comment) = info
            .column_comments
            .get(index)
            .and_then(|raw| non_blank(raw))
        else {
            continue;
        };
        statements.push(format!(
            "COMMENT ON COLUMN {qualified}.{} IS {}",
            quoted(&column.name),
            literal(comment)
        ));
    }
    if statements.is_empty() {
        return Ok(());
    }
    tracing::debug!(
        "mock 落库 {schema}.{table}：写入 {} 条注释",
        statements.len()
    );
    conn.execute_batch(&statements.join(";\n"))
        .map_err(|e| e.to_string())
}

/// 出口：把已生成结果落到 `<schema>.<结果表名>`（返回表内行数）。
///
/// 目标表名与列定义都取自**结果自己**（[`MockGenInfo`]）：`info.table_name` 建表，
/// `info.columns` 定列清单——场景模板的多张表因此能各自落到自己的表名下。
///
/// 撞名由调用方先探测（[`conflicting_tables_at`]）再决定 `mode` 与名字；
/// 这里保留 `Create` 的同名兜底（探测与落库之间仍可能被别的会话写入）。
///
/// 写入失败时不留下半成品空表：`CREATE TABLE AS` 是单条语句，失败即无表。
pub fn persist_table_at(
    db_path: &Path,
    info: &MockGenInfo,
    schema: &str,
    mode: LandMode,
) -> Result<i64, String> {
    let target_schema = schema.trim();
    if target_schema.is_empty() {
        return Err("目标 schema 不能为空".to_string());
    }
    let name = info.table_name.trim().to_string();
    if name.is_empty() {
        return Err("目标表名不能为空".to_string());
    }
    land_temp_table(db_path, info, target_schema, mode)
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
    // 文件名 = 表名 + 扩展名；撞名在落盘前追加 ` (2)`，绝不覆盖既有文件（用户口径）
    let path = mock::unique_export_path(path);
    MockEngine::export(
        &info.temp_table_name,
        format,
        Some(&path),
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
    save_scratchpad_in(info, format, project_root, None)
}

/// 同 [`save_scratchpad`]，但可以落到 `mock/` 下的**子目录**（场景集出口：`mock/<场景名>/`）。
///
/// 子目录名来自场景名，直接拼路径会被用户起的名字带偏（`../`、`/`），所以这里做一次
/// 文件系统安全的清洗：非法字符换成 `_`，空名回落到不分子目录。
pub fn save_scratchpad_in(
    info: &MockGenInfo,
    format: &MockExportFormat,
    project_root: Option<&Path>,
    subdir: Option<&str>,
) -> Result<String, String> {
    let root =
        project_root.ok_or_else(|| "未打开项目：草稿箱不可用（请先打开或新建项目）".to_string())?;
    let mut dir = root.join("scratchpad").join("mock");
    if let Some(sub) = subdir {
        let safe = sanitize_dir_name(sub);
        if !safe.is_empty() {
            dir = dir.join(safe);
        }
    }
    std::fs::create_dir_all(&dir).map_err(|e| format!("创建 {} 失败: {e}", dir.display()))?;
    let dir_text = dir.to_string_lossy().to_string();
    let path =
        MockEngine::save_to_scratchpad(&info.temp_table_name, &info.table_name, format, &dir_text)
            .map_err(|e| format!("保存到草稿箱失败: {e}"))?;
    Ok(format!("已保存到草稿箱：{path}"))
}

/// 目录名清洗：路径分隔符与 Windows 保留字符换成 `_`。
fn sanitize_dir_name(name: &str) -> String {
    let cleaned: String = name
        .trim()
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '\0' => '_',
            other => other,
        })
        .collect();
    cleaned.trim_end_matches('.').to_string()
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
        && let Some(columns) = cache.columns(schema_id, &request.table)
    {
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
        // 注释列（迁移 056）落地后新增：从库表推断这条路径不搬注释（源库注释留给后续接）
        comment: String::new(),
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
            Ok((
                row.get(0)?,
                row.get(1)?,
                nullable.eq_ignore_ascii_case("YES"),
            ))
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
    let conn =
        duckdb::Connection::open_in_memory().map_err(|e| format!("打开 DuckDB 失败: {e}"))?;
    // `DESCRIBE <表函数>` 是语法错误，必须写成 `DESCRIBE SELECT * FROM …`
    let mut stmt = conn
        .prepare(&format!("DESCRIBE SELECT * FROM {expr}"))
        .map_err(|e| format!("读取列结构失败: {e}"))?;
    let rows = stmt
        .query_map([], |row| {
            let nullable: String = row.get(2)?;
            Ok((
                row.get(0)?,
                row.get(1)?,
                nullable.eq_ignore_ascii_case("YES"),
            ))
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
        conn.execute_batch("CREATE TABLE res_x (id INTEGER NOT NULL, name VARCHAR, price DOUBLE)")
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
        let literal = blob
            .display()
            .to_string()
            .replace('\\', "/")
            .replace('\'', "''");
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
