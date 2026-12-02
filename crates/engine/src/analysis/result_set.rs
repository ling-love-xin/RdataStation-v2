//! 分析内核 · 结果集（`tmp_q_`）取数面。
//!
//! 结果集二次分析的入口是「表已经在库里了，我拿它再分析一次」。所以它**不需要挂载**
//! 任何源——结果集就是进程单例里的 `tmp_q_` 临时表（`DuckDbService::create_duckdb_temp_table`
//! 建表即登记）。把这条也收进内核的意义不在于开会话，而在于**把「结果集在哪」说死一处**：
//! 它不在导航树连的源上，不在加速会话里，就在那个进程级内存单例里。
//!
//! 由此得出两条口径，也解释了两个历史疑问：
//!
//! 1. **通道 = `ProcessDuckDb`**：不是 `Accelerated`——加速会话是另一条连接，看不到
//!    单例里的 `tmp_q_`（表不存在），把它当加速档处理是反的；
//! 2. **列表来源 = 库本身**：走 `TempTableManager::list_by_source(conn, Query)`，
//!    它按前缀查 `information_schema`，并以库里实际表为准（注册表只在「新建时」写，
//!    直接读注册表会漏掉旧版本建的、上一次清理漏掉的表）。

use shared::error::{CommonError, CoreError};

use crate::duckdb::temp_table::{TempTableManager, TempTableSource};
use crate::services::duckdb_service::DuckDbService;

use super::channel::AnalysisChannel;
use super::kernel::{self, PreparedMounts, SessionHandle};
use super::mount::plan_for;

/// 列出当前可做二次分析的结果集表（`tmp_q_` 前缀，按名排序）。
///
/// 返回空列表是**正常态**（还没跑过查询），不是错误；真正的错误只有「连不上内存库」。
pub fn list_result_sets() -> Result<Vec<String>, CoreError> {
    let conn = DuckDbService::get_or_create_duckdb()?;
    let guard = conn
        .lock()
        .map_err(|e| invalid(format!("DuckDB 单例锁中毒: {e}")))?;
    TempTableManager::list_by_source(&guard, TempTableSource::Query)
}

/// 列出洞察产出的临时表（`tmp_i_` 前缀，按名排序）：样本分析的**再分析入口**。
///
/// 与 [`list_result_sets`] 同一个取数面（进程单例 + 按前缀查 `information_schema`），
/// 区别只在来源前缀：`tmp_q_` 是查询结果、`tmp_i_` 是洞察样本（联邦取样搬回来的也在
/// 这一档）。把这条列出来的意义：**二次产物还能再分析**——样本表不是终点。
///
/// Mock（`tmp_m_`）与插件（`tmp_p_`）产物**不在这里列**（2026-11-18 口径）：mock 的
/// 下游是草稿箱 / 外部目录 / 资产归档，插件产物归插件——它们不是分析链路的输入对象。
/// 需要列时用 `DuckDBManager::in_memory_temp_tables(Mock | Plugin)`（原语已在）。
pub fn list_insight_samples() -> Result<Vec<String>, CoreError> {
    let conn = DuckDbService::get_or_create_duckdb()?;
    let guard = conn
        .lock()
        .map_err(|e| invalid(format!("DuckDB 单例锁中毒: {e}")))?;
    TempTableManager::list_by_source(&guard, TempTableSource::Insight)
}

/// 列出「载入内存」的源表副本（`tmp_l_` 前缀，按名排序）。
///
/// 与 [`list_result_sets`] 同一个取数面（进程单例 + 按前缀查 `information_schema`），
/// 只差来源档：`tmp_l_` 是数据对象面板「载入内存…」落下的**源表副本**（铁律第 35 条）。
pub fn list_loaded_tables() -> Result<Vec<String>, CoreError> {
    let conn = DuckDbService::get_or_create_duckdb()?;
    let guard = conn
        .lock()
        .map_err(|e| invalid(format!("DuckDB 单例锁中毒: {e}")))?;
    TempTableManager::list_by_source(&guard, TempTableSource::Load)
}

/// 结果集二次分析的会话：进程单例句柄（在它上面直接读 `tmp_q_` 表）。
///
/// `label` 只用于计划的展示名（历史面板 / 日志），不参与执行。
pub fn open_for_result_set(label: &str) -> Result<SessionHandle, CoreError> {
    let plan = plan_for(&AnalysisChannel::ProcessDuckDb, &[], None, label)?;
    kernel::open(&plan, &PreparedMounts::none())
}

/// **默认物化口径**：结果集的行 → 进程单例里的 `tmp_q_` 临时表（建表即登记）。
///
/// 为什么默认是临时表（用户口径「默认临时、可直接物化成持久表、后续可能进归档」）：
/// - 结果集是**过程产物**，多数看过就丢；临时表带 TTL / 上限 / 按来源清理，
///   不占项目库、不产生「项目里冒出几十张分析表」的债务；
/// - 持久化是**显式升级**：用户选择「存到项目分析库」才落盘，落盘后才会进入
///   资产库归档的视野（归档针对的是持久物，不是会话内存）。
///
/// 这一层只做临时档；持久档（`{项目}/.RSmeta/analytics.duckdb` 建表 + 追加）需要
/// 一条引擎侧的「临时表 → 文件库」写入原语，`mock` crate 里现有一份
/// （`MockEngine::write_temp_table_to_database`），但方向不能反（engine 不依赖 mock），
/// 所以那份逻辑要下沉成引擎原语后才能接，见 `federation-kernel-design.md` §9。
pub fn materialize_rows(
    columns: &[String],
    rows: &[Vec<serde_json::Value>],
    owner: &str,
) -> Result<String, CoreError> {
    DuckDbService::create_duckdb_temp_table(columns, rows, owner)
}

fn invalid(message: String) -> CoreError {
    CoreError::common(CommonError::General(message))
}

/// **结果集落表**（D 档原语）：一份结果写进 `tmp_q_` 临时表，之后按 `rowid` 窗口读。
///
/// 与 [`materialize_rows`] 的差别是**增量**：建表、逐批追加、按窗口取，不必先把
/// 全量行攒在内存里交给引擎。Rust 侧因此可以只留可见窗口，而不是整份结果。
///
/// 为什么窗口读钉 `rowid` 而不是 `LIMIT/OFFSET`：`OFFSET` 在无 `ORDER BY` 时会从表头
/// 扫到偏移处，50 万 × 20 的表尾部一页已到 13.9 ms（容量探针），贴死一帧预算；
/// `rowid` 区间只取目标块（同探针 5–7 ms）。`rowid` 不保证业务行序，但结果集是
/// **只追加、不删除**的，插入序就是 `rowid` 序。
///
/// 回收责任在建表方：结果集被替换 / 丢弃时 [`Self::drop_table`]，项目切换 / 关闭时
/// 走管理器清场（前缀 `tmp_q_` 已登记，TTL / 上限照旧生效）。
#[derive(Debug, Clone)]
pub struct ResultSpill {
    /// 裸表名（带 `tmp_q_` 前缀，面板展示 / 登记用）
    table: String,
    /// 限定名（`rds_tmp."…"`，插入 / 查询用）
    target: String,
    columns: usize,
}

impl ResultSpill {
    /// 建一张空表；列类型由调用方给（空 / 缺省落 `VARCHAR`，不猜）。
    pub fn create(
        columns: &[String],
        types: &[String],
        description: &str,
        owner: &str,
    ) -> Result<Self, CoreError> {
        let duckdb = DuckDbService::get_or_create_duckdb()?;
        let mut conn = duckdb
            .lock()
            .map_err(|e| invalid(format!("DuckDB 单例锁中毒: {e}")))?;
        let table = DuckDbService::create_temp_table_shell(
            &mut conn, columns, types, description, owner,
        )?;
        let target = crate::duckdb::temp_table::qualified(&table);
        Ok(Self {
            table,
            target,
            columns: columns.len(),
        })
    }

    /// 裸表名（`tmp_q_…`）
    pub fn table(&self) -> &str {
        &self.table
    }

    /// 追加一批行（空批直接返回，不打断流）
    pub fn append(&self, rows: &[Vec<serde_json::Value>]) -> Result<(), CoreError> {
        if rows.is_empty() {
            return Ok(());
        }
        let duckdb = DuckDbService::get_or_create_duckdb()?;
        let mut conn = duckdb
            .lock()
            .map_err(|e| invalid(format!("DuckDB 单例锁中毒: {e}")))?;
        DuckDbService::insert_json_rows(&mut conn, &self.target, self.columns, rows)
    }

    /// 当前总行数（落表后是真值来源，调用方不必自己计数）
    pub fn row_count(&self) -> Result<usize, CoreError> {
        let duckdb = DuckDbService::get_or_create_duckdb()?;
        let mut conn = duckdb
            .lock()
            .map_err(|e| invalid(format!("DuckDB 单例锁中毒: {e}")))?;
        let (_, rows) = DuckDbService::query_duckdb(
            &mut conn,
            &format!("SELECT count(*) FROM {}", self.target),
        )?;
        rows.first()
            .and_then(|row| row.first())
            .and_then(serde_json::Value::as_u64)
            .map(|count| count as usize)
            .ok_or_else(|| invalid(format!("count(*) 不是整数: {rows:?}")))
    }

    /// 按行号窗口取 `len` 行（`start` 越过末尾就返回空，不报错）
    pub fn window(&self, start: usize, len: usize) -> Result<Vec<Vec<serde_json::Value>>, CoreError> {
        if len == 0 {
            return Ok(Vec::new());
        }
        let end = start.saturating_add(len);
        let duckdb = DuckDbService::get_or_create_duckdb()?;
        let mut conn = duckdb
            .lock()
            .map_err(|e| invalid(format!("DuckDB 单例锁中毒: {e}")))?;
        let (_, rows) = DuckDbService::query_duckdb(
            &mut conn,
            &format!(
                "SELECT * FROM {} WHERE rowid >= {start} AND rowid < {end} ORDER BY rowid",
                self.target
            ),
        )?;
        Ok(rows)
    }

    /// 同 [`Self::window`]，但每格是 typed `CellValue`（回填结果集必须走这条）。
    ///
    /// JSON 窗口只能"内容不丢"：BLOB 会变 `0x…` 文本、`NaN` 会变 `NULL`。这条走
    /// [`DuckDbService::query_duckdb_typed`]，保住类型语义，供面板的窗口读使用。
    pub fn window_typed(
        &self,
        start: usize,
        len: usize,
    ) -> Result<Vec<Vec<cell::CellValue>>, CoreError> {
        if len == 0 {
            return Ok(Vec::new());
        }
        let end = start.saturating_add(len);
        let duckdb = DuckDbService::get_or_create_duckdb()?;
        let mut conn = duckdb
            .lock()
            .map_err(|e| invalid(format!("DuckDB 单例锁中毒: {e}")))?;
        let (_, rows) = DuckDbService::query_duckdb_typed(
            &mut conn,
            &format!(
                "SELECT * FROM {} WHERE rowid >= {start} AND rowid < {end} ORDER BY rowid",
                self.target
            ),
        )?;
        Ok(rows)
    }

    /// 定向回收（幂等；前缀守卫在 `drop_temp_table` 里）
    pub fn drop_table(self) -> Result<(), CoreError> {
        let duckdb = DuckDbService::get_or_create_duckdb()?;
        let conn = duckdb
            .lock()
            .map_err(|e| invalid(format!("DuckDB 单例锁中毒: {e}")))?;
        crate::duckdb::temp_table::drop_temp_table(&conn, TempTableSource::Query, &self.table)
    }
}


#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::services::duckdb_service::DuckDbService;

    use super::{
        list_insight_samples, list_result_sets, materialize_rows, open_for_result_set, ResultSpill,
    };

    /// 落表原语：增量追加、`rowid` 窗口读、NULL 保真、定向回收。
    #[test]
    fn spill_appends_incrementally_and_windows_by_rowid() {
        let columns: Vec<String> = ["id", "name", "score", "active"]
            .iter()
            .map(|name| (*name).to_string())
            .collect();
        let types: Vec<String> = ["BIGINT", "VARCHAR", "DOUBLE", "BOOLEAN"]
            .iter()
            .map(|ty| (*ty).to_string())
            .collect();
        let spill = ResultSpill::create(&columns, &types, "spill", "test").expect("建落表");
        assert!(spill.table().starts_with("tmp_q_"), "实际 {}", spill.table());
        assert_eq!(spill.row_count().expect("空表计数"), 0);

        spill
            .append(&[
                vec![json!(1), json!("a"), json!(1.5), json!(true)],
                vec![json!(2), json!(null), json!(2.5), json!(false)],
            ])
            .expect("第一批");
        spill
            .append(&[vec![json!(3), json!("c"), json!(3.5), json!(true)]])
            .expect("第二批");
        assert_eq!(spill.row_count().expect("追加后计数"), 3);

        // 窗口跨批边界：插入序 = rowid 序
        let first = spill.window(0, 2).expect("首页");
        assert_eq!(first.len(), 2);
        assert_eq!(first[1][0], json!(2));
        assert_eq!(first[1][1], json!(null), "NULL 落表后仍是 NULL");
        let tail = spill.window(2, 2).expect("末页");
        assert_eq!(tail.len(), 1);
        assert_eq!(tail[0][0], json!(3));
        assert!(spill.window(10, 5).expect("越界窗口").is_empty(), "越过末尾 = 空");

        spill.drop_table().expect("回收");
        assert!(
            !list_result_sets().expect("列表").iter().any(|name| name.starts_with("tmp_q_spill")),
            "回收后不该还在结果集列表里"
        );
    }

    /// typed 窗口：BLOB 回读必须还是真字节，`NaN` 不能落成 NULL。
    #[test]
    fn typed_window_keeps_blob_bytes_and_non_finite_floats() {
        let columns: Vec<String> = ["id", "score", "payload"]
            .iter()
            .map(|name| (*name).to_string())
            .collect();
        let types: Vec<String> = ["BIGINT", "DOUBLE", "BLOB"]
            .iter()
            .map(|ty| (*ty).to_string())
            .collect();
        let spill = ResultSpill::create(&columns, &types, "spill-typed", "test").expect("建落表");
        spill
            .append(&[vec![
                json!(1),
                json!(1.5),
                json!({"$rds_blob_hex": "0x616263"}),
            ]])
            .expect("追加带 BLOB 的行");

        let typed = spill.window_typed(0, 1).expect("typed 窗口");
        assert_eq!(typed.len(), 1);
        assert_eq!(typed[0][0], cell::CellValue::Int(1));
        assert_eq!(typed[0][1], cell::CellValue::Float(1.5));
        let cell::CellValue::Bytes(blob) = &typed[0][2] else {
            panic!("BLOB 必须回读成 Bytes，实际 {:?}", typed[0][2]);
        };
        assert_eq!(blob.inline(), Some(&b"abc"[..]), "真字节要保住");
        spill.drop_table().expect("回收");

        // NaN 不能走 JSON 回读（会变 NULL），必须用 typed 通道
        let duckdb = DuckDbService::get_or_create_duckdb().expect("内存库");
        let mut conn = duckdb.lock().expect("锁");
        let (_, rows) = DuckDbService::query_duckdb_typed(
            &mut conn,
            "SELECT 'NaN'::DOUBLE AS f, 'abc'::BLOB AS b, NULL::VARCHAR AS n",
        )
        .expect("typed 查询");
        let cell::CellValue::Float(value) = rows[0][0] else {
            panic!("NaN 必须是 Float，实际 {:?}", rows[0][0]);
        };
        assert!(value.is_nan(), "NaN 要保留，不能落 NULL");
        assert_eq!(
            rows[0][2],
            cell::CellValue::Null,
            "SQL NULL 才是 Null"
        );
    }

    #[test]
    fn materialized_result_set_is_a_registered_tmp_q_table() {
        let columns = vec!["a".to_string(), "b".to_string()];
        let rows = vec![
            vec![serde_json::json!(1), serde_json::json!("x")],
            vec![serde_json::json!(2), serde_json::json!("y")],
        ];
        let table = materialize_rows(&columns, &rows, "test").expect("默认物化为临时表");
        assert!(table.starts_with("tmp_q_"), "实际 {table}");
        // 物化完就在列表里可见（选择器的数据来源就是这张表清单）
        assert!(list_result_sets().expect("列表").contains(&table));
        // 真读：行数对得上
        let handle = open_for_result_set("结果集").expect("句柄");
        let result = handle
            .run(&format!("SELECT count(*) FROM {table}"))
            .expect("查询");
        assert_eq!(result.total_rows(), 1);
        // 收尾（单例是进程级的，别留给别的用例）
        handle
            .run(&format!("DROP TABLE IF EXISTS {table}"))
            .expect("删表");
    }

    #[test]
    fn result_set_channel_is_the_process_singleton() {
        let handle = open_for_result_set("结果集").expect("拿句柄");
        // 这条断言是口径本身：结果集不在加速/联邦会话里，就在进程单例上
        assert_eq!(handle.channel_label(), "process");
        assert!(handle.has_session());
    }

    #[test]
    fn listing_never_panics_without_any_result_set() {
        // 空列表是正常态（还没跑过查询）；这里只钉「不报错、不 panic」
        assert!(list_result_sets().is_ok());
    }

    #[test]
    fn a_query_temp_table_shows_up_in_the_list() {
        let handle = open_for_result_set("结果集").expect("拿句柄");
        let table = crate::duckdb::generate_unique_name(crate::duckdb::TempTableSource::Query, "rs");
        handle
            .run(&format!("CREATE TABLE {table} AS SELECT 1 AS a"))
            .expect("建结果集表");
        let listed = list_result_sets().expect("列表");
        assert!(listed.contains(&table), "列表应含 {table}，实际 {listed:?}");
        // 收尾：别把表留给别的用例（单例是进程级的）
        handle
            .run(&format!("DROP TABLE IF EXISTS {table}"))
            .expect("删表");
    }

    /// 洞察产物（`tmp_i_`）要能在「再分析」入口列出来；而且两个列表**互不串**：
    /// 结果集列表里不该出现样本表，样本列表里也不该出现结果集。
    #[test]
    fn insight_samples_and_result_sets_are_two_separate_lists() {
        let handle = open_for_result_set("洞察产物").expect("拿句柄");
        let sample =
            crate::duckdb::generate_unique_name(crate::duckdb::TempTableSource::Insight, "样本");
        let query = crate::duckdb::generate_unique_name(crate::duckdb::TempTableSource::Query, "rs");
        handle
            .run(&format!("CREATE TABLE {sample} AS SELECT 1 AS a"))
            .expect("建样本表");
        handle
            .run(&format!("CREATE TABLE {query} AS SELECT 2 AS b"))
            .expect("建结果集表");

        let samples = list_insight_samples().expect("样本列表");
        assert!(samples.contains(&sample), "样本列表应含 {sample}");
        assert!(!samples.contains(&query), "结果集不该混进样本列表");
        assert!(samples.iter().all(|t| t.starts_with("tmp_i_")));

        let result_sets = list_result_sets().expect("结果集列表");
        assert!(result_sets.contains(&query));
        assert!(!result_sets.contains(&sample), "样本不该混进结果集列表");

        handle
            .run(&format!("DROP TABLE IF EXISTS {sample}"))
            .expect("删样本表");
        handle
            .run(&format!("DROP TABLE IF EXISTS {query}"))
            .expect("删结果集表");
    }
}
