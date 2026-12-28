//! 分析用临时表的**生命周期**（洞察 / 表画像这类「取样本 → 算 → 扔掉」的中间产物）。
//!
//! # 为什么单独一个模块
//!
//! 临时表的机制（命名 / 登记 / TTL / 上限 / 按来源清理）都在 [`super::temp_table`] 与
//! [`super::manager`] 里，但「建表时怎么起名、用完什么时候扔掉」过去散在调用点 ——
//! 结果是建出来的表叫 `rs_<uuid>`，**不属于任何来源前缀**：
//! 按来源的清理（`list_by_source` / `drop_by_source` / 惰性 TTL）全都看不见它，
//! 而 `register` 触发的惰性清理也只认 `tmp_i_`。于是进程内的表只增不减（架构 K16）。
//!
//! 本模块把这条路收敛成三个入口，并统一落在 [`ANALYSIS_TABLE_PREFIX`] 这个前缀下：
//!
//! | 入口 | 什么时候用 |
//! | --- | --- |
//! | [`with_analysis_temp_table`] | **默认姿势**：建 → 用 → 无论成败都收掉 |
//! | [`create_analysis_temp_table`] / [`drop_analysis_temp_table`] | 跨函数持有 / 与其他资源交织 |
//! | [`cleanup_analysis_temp_tables`] | 惰性清理：过期的表**真正 DROP** |
//!
//! 与 `mock` 的分工可对照：mock 的表走 `temp_mock_*` / `tmp_m_*`（与
//! [`TempTableSource::Mock`] 的前缀对齐），所以宿主的「项目切换时清掉」对它有效；
//! 本模块做的就是让**洞察**也回到同一套前缀口径。

use arrow::record_batch::RecordBatch;
use duckdb::Connection;
use serde_json::Value;
use shared::error::{CommonError, CoreError};

// 目录化后本文件位于 `duckdb/temp_table/` 下，`super` 指向 temp_table 目录；
// manager 仍在 duckdb 根，改用 crate 绝对路径。
use super::temp_table::TempTableSource;
use crate::duckdb::manager::DuckDBManager;

/// 分析用临时表的前缀（与 [`TempTableSource::Insight`] 的前缀**必须一致**）。
///
/// 这个前缀不是装饰：TTL / 上限 / 按来源清理都靠它识别。写一个别的名字（如 `rs_`），
/// 那些机制就全成摆设——K16 就是这么来的。
pub const ANALYSIS_TABLE_PREFIX: &str = "tmp_i_";

/// 建一张分析用的临时表，并**登记进临时表管理器**。
///
/// 建表前会先做一次惰性清理（TTL + 上限），避免长会话越积越多。
///
/// 中途失败（插入出错等）会把已经建出来的表收掉再返回错误——不留半成品。
pub fn create_analysis_temp_table(
    conn: &Connection,
    columns: &[String],
    rows: &[Vec<Value>],
    description: &str,
) -> Result<String, CoreError> {
    // 落点先备好（`rds_tmp` + `search_path`）：跨会话共享是这一层的唯一用意
    super::temp_schema::ensure_shared_schema(conn).map_err(internal)?;
    // 惰性清理放在建表前：让 TTL / 上限在「下一次建表」这个廉价时机生效
    if let Err(e) = cleanup_analysis_temp_tables(conn) {
        // 清理失败不该挡住建表（表还等着用），但要在日志里留痕
        tracing::warn!("[analysis] 惰性清理洞察中间表失败: {e}");
    }

    let table = generate_table_name_for(TempTableSource::Insight, description);
    let target = super::temp_schema::qualified(&table);
    let col_defs: Vec<String> = columns
        .iter()
        .enumerate()
        .map(|(i, col)| {
            let dtype = if rows.is_empty() {
                "VARCHAR"
            } else {
                crate::services::duckdb_service::infer_type(rows, i)
            };
            format!("\"{}\" {}", col, dtype)
        })
        .collect();

    conn.execute_batch(&format!("CREATE TABLE {}({})", target, col_defs.join(", ")))
        .map_err(|e| {
            CoreError::common(CommonError::General(format!(
                "建分析临时表 {} 失败: {e}",
                table
            )))
        })?;

    if let Err(e) = insert_rows(conn, &table, columns.len(), rows) {
        // 半成品不能留：建成功但灌数据失败时，表已在库里且已占内存
        let _ = drop_analysis_temp_table(conn, &table);
        return Err(e);
    }

    DuckDBManager::register_temp_table(&table, TempTableSource::Insight.default_owner());
    warn_if_near_capacity();
    Ok(table)
}

/// 从 **Arrow 批**建一张分析临时表并登记（P1-8b 第一步，2026-11-06）。
///
/// 与 JSON 打型版（[`create_analysis_temp_table`]）的区别：类型从 Arrow schema
/// 直接映射（Timestamp/Date/Time 保真），数据走 duckdb crate 的
/// **appender-arrow**（`append_record_batch`，批内 C++ 侧灌入）——不过 Rust 值
/// 序列化，时间列不再变 VARCHAR。
///
/// 类型映射见 [`arrow_type_to_ddl`]；失败（建表 / 灌数据）会把半成品收掉。
pub fn create_analysis_temp_table_arrow(
    conn: &Connection,
    batch: &RecordBatch,
    description: &str,
) -> Result<String, CoreError> {
    super::temp_schema::ensure_shared_schema(conn).map_err(internal)?;
    if let Err(e) = cleanup_analysis_temp_tables(conn) {
        tracing::warn!("[analysis] 惰性清理洞察中间表失败: {e}");
    }

    let table = generate_table_name_for(TempTableSource::Insight, description);
    let target = super::temp_schema::qualified(&table);
    let col_defs: Vec<String> = batch
        .schema()
        .fields()
        .iter()
        .map(|f| {
            format!(
                "{} {}",
                quote_ident(f.name()),
                arrow_type_to_ddl(f.data_type())
            )
        })
        .collect();
    conn.execute_batch(&format!("CREATE TABLE {}({})", target, col_defs.join(", ")))
        .map_err(|e| {
            CoreError::common(CommonError::General(format!(
                "建分析临时表 {table} 失败（Arrow 直灌，来源：{description}）: {e}"
            )))
        })?;

    // 灌数据（0 行批跳过——表结构已就位）；失败收半成品
    let appender_result = (|| -> Result<(), CoreError> {
        if batch.num_rows() == 0 {
            return Ok(());
        }
        // appender 不走 `search_path`（它认默认 schema），所以显式指定 schema
        let mut app = conn
            .appender_to_db(&table, super::temp_schema::SHARED_TEMP_SCHEMA)
            .map_err(|e| {
                CoreError::common(CommonError::General(format!("建 appender 失败: {e}")))
            })?;
        app.append_record_batch(batch.clone()).map_err(|e| {
            CoreError::common(CommonError::General(format!("Arrow 批灌入失败: {e}")))
        })?;
        app.flush().map_err(|e| {
            CoreError::common(CommonError::General(format!("appender flush 失败: {e}")))
        })?;
        Ok(())
    })();
    if let Err(e) = appender_result {
        let _ = drop_analysis_temp_table(conn, &table);
        return Err(e);
    }

    DuckDBManager::register_temp_table(&table, TempTableSource::Insight.default_owner());
    warn_if_near_capacity();
    Ok(table)
}

/// Arrow DataType → DuckDB DDL 类型（直灌建表用；保守映射，未列出一律 VARCHAR）。
fn arrow_type_to_ddl(data_type: &arrow::datatypes::DataType) -> String {
    use arrow::datatypes::DataType as D;
    match data_type {
        D::Int8 | D::Int16 | D::Int32 | D::Int64 => "BIGINT".into(),
        D::UInt8 | D::UInt16 | D::UInt32 | D::UInt64 => "BIGINT".into(),
        D::Float16 | D::Float32 | D::Float64 => "DOUBLE".into(),
        D::Boolean => "BOOLEAN".into(),
        D::Utf8 | D::LargeUtf8 => "VARCHAR".into(),
        D::Binary | D::LargeBinary | D::FixedSizeBinary(_) => "BLOB".into(),
        D::Timestamp(_, _) => "TIMESTAMP".into(),
        D::Date32 | D::Date64 => "DATE".into(),
        D::Time32(_) | D::Time64(_) => "TIME".into(),
        // DECIMAL 精度保真（2026-11-06 第二步）：驱动直取 Decimal128(p,s) 原样落 DDL
        D::Decimal128(p, s) => format!("DECIMAL({p},{s})"),
        D::Decimal256(_, _) => "DOUBLE".into(),
        _ => "VARCHAR".into(),
    }
}

/// 直接以一条 `SELECT` **建**一张分析临时表（`CREATE TABLE … AS`），并登记。
///
/// 与 [`create_analysis_temp_table`] 的区别：数据**不过 Rust**——文件类数据源
/// （CSV / Parquet / Excel 这类靠 DuckDB 扩展读的）在库里直接落表，
/// 既省一次序列化往返，类型也由 DuckDB 自己定（比 JSON 打型准）。
///
/// `select_sql` 由调用方给（应当已带 `LIMIT`）；失败会把半成品收掉再返回错误。
pub fn create_analysis_temp_table_as(
    conn: &Connection,
    select_sql: &str,
    description: &str,
) -> Result<String, CoreError> {
    create_analysis_temp_table_as_for(conn, select_sql, description, TempTableSource::Insight)
}

/// 同 [`create_analysis_temp_table_as`]，但**临时表来源档由调用方给**（前缀随之而定）。
///
/// 用途：数据对象面板「载入内存…」落 `tmp_l_`（`TempTableSource::Load`）。前缀不是装饰——
/// TTL / 上限 / 按来源清理 / 关项目清场全靠它识别（铁律第 12/35 条）。
pub fn create_analysis_temp_table_as_for(
    conn: &Connection,
    select_sql: &str,
    description: &str,
    source: TempTableSource,
) -> Result<String, CoreError> {
    super::temp_schema::ensure_shared_schema(conn).map_err(internal)?;
    // 惰性清理放在建表前：让 TTL / 上限在「下一次建表」这个廉价时机生效
    if let Err(e) = cleanup_analysis_temp_tables(conn) {
        tracing::warn!("[analysis] 惰性清理洞察中间表失败: {e}");
    }

    let table = generate_table_name_for(source, description);
    let target = super::temp_schema::qualified(&table);
    conn.execute_batch(&format!("CREATE TABLE {} AS {}", target, select_sql))
        .map_err(|e| {
            // 建表失败时可能已经留了半成品（DuckDB 的 CTAS 是原子的，但不同版本行为
            // 不一）——幂等地收一下，代价是一次不存在的 DROP
            let _ = conn.execute_batch(&format!("DROP TABLE IF EXISTS {}", target));
            CoreError::common(CommonError::General(format!(
                "建分析临时表 {table} 失败（来源：{description}）: {e}"
            )))
        })?;

    DuckDBManager::register_temp_table(&table, source.default_owner());
    warn_if_near_capacity();
    Ok(table)
}

/// 把结果集续取 sink 的 `Query` 档表零搬运改名为洞察基础关系，并切到 `Insight` 登记口径。
///
/// 这是阶段 A 的物理落点：源库分段写入已经完成，不能再 CTAS 复制一份全量数据。
/// 改名后全局 owner 与实例登记都以洞察表前缀 / `Insight` owner 为准，使其进入洞察
/// TTL 与清理口径，而不是继续被当成结果面板的 `Query` spill。
pub fn rename_query_spill_to_insight_base(
    conn: &Connection,
    old_table: &str,
    description: &str,
) -> Result<String, CoreError> {
    super::temp_schema::ensure_shared_schema(conn).map_err(internal)?;
    if let Err(error) = cleanup_analysis_temp_tables(conn) {
        tracing::warn!("[analysis] 惰性清理洞察基础表失败: {error}");
    }

    let new_table = generate_table_name_for(TempTableSource::Insight, description);
    let old_target = super::temp_schema::qualified(old_table);
    conn.execute_batch(&format!(
        "ALTER TABLE {old_target} RENAME TO {}",
        quote_ident(&new_table)
    ))
    .map_err(|error| {
        CoreError::common(CommonError::General(format!(
            "洞察基础表改名 {old_table} → {new_table} 失败: {error}"
        )))
    })?;

    // 先同步旧名 -> 新名（含实例登记），再用 Insight owner 覆盖全局登记；
    // `register_temp_table` 会 upsert 实例册，避免留下旧名展示项。
    DuckDBManager::rename_temp_table(old_table, &new_table);
    DuckDBManager::register_temp_table(
        &new_table,
        TempTableSource::Insight.default_owner(),
    );
    warn_if_near_capacity();
    Ok(new_table)
}

/// 登记数接近上限时给一条**可见信号**（K16 ④）。
///
/// 登记表只增不减是 K16 的病症，而它没有任何外部表现（表在内存库里，界面看不到）。
/// 正常路径下 `create` 会先惰性清理，计数应该远低于上限；一旦持续贴着上限，
/// 说明清理没跟上（或 TTL 被改了）——这条日志是提前发现「内存库在长大」的唯一入口。
fn warn_if_near_capacity() {
    let Some(max) = super::temp_table::TempTableConfig::insight().max_count else {
        return;
    };
    let count = DuckDBManager::temp_table_manager().count_by_prefix(ANALYSIS_TABLE_PREFIX);
    // 80% 开始提醒：留出「还能跑一阵，但该查了」的余量
    if count * 5 >= max * 4 {
        tracing::warn!(
            "[analysis] 洞察中间表登记数 {count}/{max} 接近上限——检查创建与回收是否成对（K16）"
        );
    }
}

/// 删掉一张分析临时表（并同步登记表）。幂等：表不在也返回成功。
///
/// **只接受** [`ANALYSIS_TABLE_PREFIX`] 开头的名字：这个函数会被规则 / 宿主侧的代码
/// 调用，放开前缀就等于给了一把「传什么名字就删什么表」的刀。
pub fn drop_analysis_temp_table(conn: &Connection, table: &str) -> Result<(), CoreError> {
    if !table.starts_with(ANALYSIS_TABLE_PREFIX) {
        return Err(CoreError::common(CommonError::General(format!(
            "拒绝删除非分析临时表：{table}（只允许 {ANALYSIS_TABLE_PREFIX} 开头的表）"
        ))));
    }

    super::temp_table::drop_temp_table(conn, TempTableSource::Insight, table)
}

/// 删掉一张结果集（Query 档）临时表并同步登记表。幂等：表不在也返回成功。
///
/// 结果集去前缀，守卫按登记表 owner（`process`）判定；与洞察 / 载入分开，避免清场口径混档。
pub fn drop_query_temp_table(conn: &Connection, table: &str) -> Result<(), CoreError> {
    super::temp_table::drop_temp_table(conn, TempTableSource::Query, table)
}

/// 删掉一张「载入内存」的副本表并同步登记表。幂等：表不在也返回成功。
///
/// 与 [`drop_analysis_temp_table`] 分开，是因为**来源识别**不能共用：一份守卫认两档，
/// 等于把「洞察取样」与「载入副本」的清场口径混在一起（铁律第 12/35 条：两者寿命不同，
/// 清理时机也不同）。载入档去前缀，守卫按登记表 owner（`data_objects`）判定。
pub fn drop_loaded_temp_table(conn: &Connection, table: &str) -> Result<(), CoreError> {
    super::temp_table::drop_temp_table(conn, TempTableSource::Load, table)
}

/// 建 → 用 → **无论如何都收掉**（纯中间产物的默认姿势）。
///
/// `body` 收到的是建好的表名。返回值优先给 `body` 的错误：收表的失败只写日志——
/// 主流程的错误比「临时表没删掉」重要得多，不能被它盖掉。
pub fn with_analysis_temp_table<R>(
    conn: &Connection,
    columns: &[String],
    rows: &[Vec<Value>],
    description: &str,
    body: impl FnOnce(&str) -> Result<R, CoreError>,
) -> Result<R, CoreError> {
    let table = create_analysis_temp_table(conn, columns, rows, description)?;
    let outcome = body(&table);
    if let Err(e) = drop_analysis_temp_table(conn, &table) {
        tracing::warn!("[analysis] 收掉临时表 {table} 失败: {e}");
    }
    outcome
}

/// 惰性清理：把**超时与超上限**的洞察中间表真正 DROP 掉，返回被清掉的名字。
///
/// 管理器的 `lazy_cleanup_insight_tables` 只把名字从登记表里摘掉（它拿不到连接，
/// 没法执行 DDL）——所以真正的 DROP 必须在有连接的地方补上，也就是这里。
/// 不补的话，「超上限淘汰」会**把登记丢掉而表还在库里**，下一轮清理再也找不到它。
pub fn cleanup_analysis_temp_tables(conn: &Connection) -> Result<Vec<String>, CoreError> {
    let evicted = DuckDBManager::temp_table_manager().lazy_cleanup_insight_tables();
    let mut dropped = Vec::new();
    for name in evicted {
        // 登记表已经由管理器摘掉了，这里只负责把表删掉（落点钉死 `rds_tmp`，不走 search_path）
        let sql = format!(
            "DROP TABLE IF EXISTS {}",
            super::temp_schema::qualified(&name)
        );
        match conn.execute_batch(&sql) {
            Ok(_) => dropped.push(name),
            Err(e) => tracing::warn!("[analysis] 清理洞察中间表 {name} 失败: {e}"),
        }
    }
    if !dropped.is_empty() {
        tracing::info!("[analysis] 清理 {} 张过期分析临时表", dropped.len());
    }
    Ok(dropped)
}

/// 分析临时表在库里的名字（诊断 / 测试用；**权威来源是库本身**，不是登记表）。
pub fn analysis_temp_tables(conn: &Connection) -> Result<Vec<String>, CoreError> {
    let mut names: Vec<String> =
        super::temp_table::TempTableManager::list_by_source(conn, TempTableSource::Insight)?;
    names.sort();
    Ok(names)
}

// ==================== 内部 ====================

/// 表名：`tmp_{缩写}_<描述>_<紧凑时间戳>_<短随机>`。
///
/// 末尾那截随机不是好看：管理器的 `generate_name` 只到**秒**，同一秒建两张同描述的表
/// 会撞名（`CREATE TABLE` 直接失败）。分析路径一秒内建多张完全可能（多列分析逐列）。
fn generate_table_name_for(source: TempTableSource, description: &str) -> String {
    // 命名口径与查询结果表 / mock 共用一份实现（前缀由来源决定，随机尾巴防同秒撞名）
    super::temp_table::generate_unique_name(source, description)
}

/// 标识符引号（名字由本模块生成 / 校验过，这里只做最小必要的包裹）
fn quote_ident(name: &str) -> String {
    super::temp_table::quote_ident(name)
}

/// 共享临时区准备失败 → 统一错误
fn internal(message: String) -> CoreError {
    CoreError::common(CommonError::General(message))
}

/// 灌数据（参数化插入；值的转换与结果集那条路径共用一份实现）
fn insert_rows(
    conn: &Connection,
    table: &str,
    column_count: usize,
    rows: &[Vec<Value>],
) -> Result<(), CoreError> {
    if rows.is_empty() {
        return Ok(());
    }
    let placeholders: Vec<String> = (0..column_count).map(|_| "?".to_string()).collect();
    let insert_sql = format!(
        "INSERT INTO {} VALUES ({})",
        quote_ident(table),
        placeholders.join(", ")
    );
    let mut stmt = conn
        .prepare(&insert_sql)
        .map_err(|e| CoreError::common(CommonError::General(format!("准备插入失败: {e}"))))?;
    for row in rows {
        let params: Vec<duckdb::types::Value> = row
            .iter()
            .map(crate::services::duckdb_service::json_to_duckdb_value)
            .collect();
        let params_refs: Vec<&dyn duckdb::types::ToSql> = params
            .iter()
            .map(|p| p as &dyn duckdb::types::ToSql)
            .collect();
        stmt.execute(&params_refs[..])
            .map_err(|e| CoreError::common(CommonError::General(format!("插入行失败: {e}"))))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> (Vec<String>, Vec<Vec<Value>>) {
        (
            vec!["id".into(), "amount".into(), "note".into()],
            vec![
                vec![Value::from(1), Value::from(1.5), Value::from("a")],
                vec![Value::from(2), Value::Null, Value::Null],
            ],
        )
    }

    fn table_exists(conn: &Connection, name: &str) -> bool {
        conn.query_row(
            "SELECT COUNT(*) FROM information_schema.tables
             WHERE table_catalog = 'memory'
               AND table_schema IN ('main', 'rds_tmp')
               AND table_name = ?",
            duckdb::params![name],
            |row| row.get::<_, i64>(0),
        )
        .map(|n| n > 0)
        .unwrap_or(false)
    }

    /// 表具体落在哪个 schema（第 3b 项之后应一律是 `rds_tmp`）
    fn schema_of(conn: &Connection, name: &str) -> Option<String> {
        conn.query_row(
            "SELECT table_schema FROM information_schema.tables
             WHERE table_catalog = 'memory' AND table_name = ?",
            duckdb::params![name],
            |row| row.get::<_, String>(0),
        )
        .ok()
    }

    /// 名字必须落在洞察前缀下，并且登记进管理器（否则 TTL / 上限 / 按来源清理都看不见它）
    #[test]
    fn create_uses_the_insight_prefix_and_registers() {
        let conn = Connection::open_in_memory().expect("内存连接");
        let (cols, rows) = sample();
        let table = create_analysis_temp_table(&conn, &cols, &rows, "col_sample").expect("建表");

        assert!(
            table.starts_with("tmp_i_col_sample_"),
            "表名必须带洞察前缀与描述（K16 的根因就是前缀不匹配）：{table}"
        );
        assert!(table_exists(&conn, &table));
        assert_eq!(
            schema_of(&conn, &table).as_deref(),
            Some(crate::duckdb::temp_table::temp_schema::SHARED_TEMP_SCHEMA),
            "第 3b 项：洞察中间表要落在 rds_tmp（跨会话共享的唯一去处）"
        );
        assert!(
            analysis_temp_tables(&conn).expect("查库").contains(&table),
            "按来源查库应当能看见它（这正是按前缀清理的依据）"
        );

        drop_analysis_temp_table(&conn, &table).expect("收掉");
        assert!(!table_exists(&conn, &table));
    }

    /// 同一秒建多张同描述的表不能撞名（多列分析会逐列建）：末尾那截随机就是为这个
    #[test]
    fn names_stay_unique_within_the_same_second() {
        let conn = Connection::open_in_memory().expect("内存连接");
        let (cols, rows) = sample();
        let a = create_analysis_temp_table(&conn, &cols, &rows, "dup").expect("第一张");
        let b = create_analysis_temp_table(&conn, &cols, &rows, "dup").expect("第二张");
        assert_ne!(a, b, "同秒同描述不得撞名");
        assert!(table_exists(&conn, &a) && table_exists(&conn, &b));

        drop_analysis_temp_table(&conn, &a).expect("收 a");
        drop_analysis_temp_table(&conn, &b).expect("收 b");
    }

    /// 描述会被清洗成可安全内联的片段（表名要拼进 SQL）
    ///
    /// 清洗与命名现在都在 `temp_table`（与查询结果表 / mock 共用一份实现），
    /// 所以这里断言生成出来的**名字**，而不是那个已经不是本模块内部的函数。
    #[test]
    fn description_is_sanitized() {
        let name =
            super::super::temp_table::generate_unique_name(TempTableSource::Insight, "a b-c");
        assert!(
            name.starts_with("tmp_i_a_b_c_"),
            "清洗后应只留下划线：{name}"
        );

        let fallback =
            super::super::temp_table::generate_unique_name(TempTableSource::Insight, "列画像 样本");
        assert!(
            fallback.starts_with("tmp_i_tmp_"),
            "全是非 ASCII 时给个兜底，不留空片段：{fallback}"
        );
    }

    /// `CREATE TABLE … AS`：文件类数据源（CSV / Parquet / Excel）走这条，数据不过 Rust。
    #[test]
    fn create_as_builds_and_registers_a_prefixed_table() {
        let conn = Connection::open_in_memory().expect("内存连接");
        let table = create_analysis_temp_table_as(
            &conn,
            "SELECT 1 AS id, 'x' AS name LIMIT 10",
            "file_sample",
        )
        .expect("建成");
        assert!(
            table.starts_with(ANALYSIS_TABLE_PREFIX),
            "前缀要能被回收机制认出来: {table}"
        );
        assert!(table_exists(&conn, &table));
        assert_eq!(
            DuckDBManager::temp_table_manager().count_by_prefix(&table),
            1,
            "建完应当被登记"
        );
        let n: i64 = conn
            .query_row(&format!("SELECT COUNT(*) FROM \"{table}\""), [], |r| {
                r.get(0)
            })
            .expect("计数");
        assert_eq!(n, 1, "数据应当真的落进去了");

        drop_analysis_temp_table(&conn, &table).expect("收掉");
    }

    /// Query spill 改名为洞察基础表后，物理表、前缀和 owner 登记必须一起切换。
    #[test]
    fn query_spill_can_promote_to_insight_base() {
        let conn = Connection::open_in_memory().expect("内存连接");
        crate::duckdb::temp_table::temp_schema::ensure_shared_schema(&conn)
            .expect("共享 schema");

        let old_table = "tmp_q_promote_source";
        conn.execute_batch(&format!(
            "CREATE TABLE {} AS SELECT 7 AS id",
            crate::duckdb::temp_table::temp_schema::qualified(old_table)
        ))
        .expect("创建 Query sink");
        DuckDBManager::register_temp_table(
            old_table,
            TempTableSource::Query.default_owner(),
        );

        let new_table =
            rename_query_spill_to_insight_base(&conn, old_table, "insight_base")
                .expect("提升为洞察基础表");

        assert!(new_table.starts_with(ANALYSIS_TABLE_PREFIX));
        assert!(!table_exists(&conn, old_table), "旧名应已消失");
        assert!(table_exists(&conn, &new_table), "新名应存在");

        let count: i64 = conn
            .query_row(
                &format!(
                    "SELECT COUNT(*) FROM {}",
                    crate::duckdb::temp_table::temp_schema::qualified(&new_table)
                ),
                [],
                |row| row.get(0),
            )
            .expect("计数");
        assert_eq!(count, 1);

        let manager = DuckDBManager::temp_table_manager();
        assert_eq!(manager.owner_of(&new_table).as_deref(), Some("insight"));
        assert_eq!(manager.owner_of(old_table), None);

        drop_analysis_temp_table(&conn, &new_table).expect("按洞察表清理");
    }

    /// 建表失败时不留半成品（名字已经生成，不能只靠“反正没登记”）。
    #[test]
    fn create_as_leaves_nothing_behind_on_failure() {
        let conn = Connection::open_in_memory().expect("内存连接");
        assert!(
            create_analysis_temp_table_as(&conn, "SELECT * FROM no_such_table", "bad").is_err()
        );
        let listed = analysis_temp_tables(&conn).expect("列出");
        assert!(listed.is_empty(), "失败不该留下表: {listed:?}");
    }

    /// 默认姿势：用完就收，body 失败也收
    #[test]
    fn with_scope_drops_the_table_even_when_the_body_fails() {
        let conn = Connection::open_in_memory().expect("内存连接");
        let (cols, rows) = sample();

        let seen = with_analysis_temp_table(&conn, &cols, &rows, "col_sample", |table| {
            assert!(table_exists(&conn, table), "body 里表应当在");
            Ok(table.to_string())
        })
        .expect("正常路径");
        assert!(!table_exists(&conn, &seen), "出来就该没了");

        let err = with_analysis_temp_table(&conn, &cols, &rows, "col_sample", |table| {
            Err::<(), CoreError>(CoreError::common(CommonError::General(
                "算到一半炸了".into(),
            )))
            .map(|_| {
                let _ = table;
            })
        })
        .expect_err("body 的错误要原样返回");
        assert!(err.to_string().contains("算到一半炸了"));
        assert!(
            analysis_temp_tables(&conn).expect("查库").is_empty(),
            "body 失败也不能把表留下"
        );
    }

    /// 只允许删自己前缀的表：这个函数会被规则 / 宿主侧调用，放开前缀等于给了一把乱删的刀
    #[test]
    fn drop_refuses_foreign_names() {
        let conn = Connection::open_in_memory().expect("内存连接");
        conn.execute_batch("CREATE TABLE rs_not_ours (a INTEGER)")
            .expect("先造一张别人的表");

        let err = drop_analysis_temp_table(&conn, "rs_not_ours").expect_err("应拒绝");
        assert!(err.to_string().contains("拒绝删除"), "{err}");
        assert!(table_exists(&conn, "rs_not_ours"), "别人的表必须还在");
    }

    /// 清理不得误伤**刚建的 / 正在用**的表：只有超时与超上限的才在淘汰名单里
    #[test]
    fn cleanup_keeps_fresh_tables() {
        let conn = Connection::open_in_memory().expect("内存连接");
        let (cols, rows) = sample();
        let fresh = create_analysis_temp_table(&conn, &cols, &rows, "fresh").expect("建表");

        let dropped = cleanup_analysis_temp_tables(&conn).expect("清理");
        assert!(dropped.is_empty(), "没有过期的就该无事发生：{dropped:?}");
        assert!(table_exists(&conn, &fresh), "刚建的表不能被清掉");

        drop_analysis_temp_table(&conn, &fresh).expect("收尾");
    }
}

#[cfg(test)]
mod arrow_tests {
    use super::*;

    /// Arrow 直灌端到端（P1-8b 第一步）：带 Timestamp/Date32/Utf8/Int64 列的
    /// batch → 建表 → DESCRIBE 验证 **DuckDB 侧类型保真**（时间列不再 VARCHAR），
    /// SELECT 验证行数与值。
    #[test]
    fn arrow_direct_load_preserves_time_types() -> Result<(), CoreError> {
        use arrow::array::{Date32Array, Int64Array, StringArray, TimestampMicrosecondArray};
        use arrow::datatypes::{DataType, Field, Schema, TimeUnit};
        use arrow::record_batch::RecordBatch;
        use std::sync::Arc;

        let conn = Connection::open_in_memory()
            .map_err(|e| CoreError::common(CommonError::General(e.to_string())))?;
        let schema = Arc::new(Schema::new(vec![
            Field::new("id", DataType::Int64, false),
            Field::new(
                "created",
                DataType::Timestamp(TimeUnit::Microsecond, None),
                true,
            ),
            Field::new("day", DataType::Date32, true),
            Field::new("note", DataType::Utf8, true),
        ]));
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(Int64Array::from(vec![1, 2])),
                Arc::new(TimestampMicrosecondArray::from(vec![
                    Some(1_735_689_600_000_000), // 2025-01-01 04:00:00 UTC
                    None,
                ])),
                Arc::new(Date32Array::from(vec![Some(19_723), Some(19_724)])), // 2024-01-01/02
                Arc::new(StringArray::from(vec![Some("a"), Some("b")])),
            ],
        )
        .map_err(|e| CoreError::common(CommonError::General(e.to_string())))?;

        let table = create_analysis_temp_table_arrow(&conn, &batch, "arrow_probe")?;
        assert!(table.starts_with(ANALYSIS_TABLE_PREFIX));

        // 类型保真：DESCRIBE 的列类型就是 DuckDB 原生时间类型
        let mut stmt = conn
            .prepare(&format!("DESCRIBE {}", quote_ident(&table)))
            .map_err(|e| CoreError::common(CommonError::General(e.to_string())))?;
        let mut rows = stmt
            .query([])
            .map_err(|e| CoreError::common(CommonError::General(e.to_string())))?;
        let mut types = Vec::new();
        while let Some(row) = rows
            .next()
            .map_err(|e| CoreError::common(CommonError::General(e.to_string())))?
        {
            let name: String = row
                .get(0)
                .map_err(|e| CoreError::common(CommonError::General(e.to_string())))?;
            let ty: String = row
                .get(1)
                .map_err(|e| CoreError::common(CommonError::General(e.to_string())))?;
            types.push(format!("{name}={ty}"));
        }
        assert!(
            types.iter().any(|t| t.starts_with("created=TIMESTAMP")),
            "时间列应为 TIMESTAMP：{types:?}"
        );
        assert!(types.iter().any(|t| t.starts_with("day=DATE")), "{types:?}");

        // 行数与值
        let count: i64 = conn
            .query_row(
                &format!("SELECT COUNT(*) FROM {}", quote_ident(&table)),
                [],
                |r| r.get(0),
            )
            .map_err(|e| CoreError::common(CommonError::General(e.to_string())))?;
        assert_eq!(count, 2);

        // 收尾（表名守卫内）
        drop_analysis_temp_table(&conn, &table)?;
        Ok(())
    }
}
