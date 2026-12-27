//! 结果集行数据的**来源抽象**（D1a-2 接线口）：内存分页档 / 落表窗口档。
//!
//! 为什么要有这一层：`Rows` 的读口是**借用**语义（`row() -> &[CellValue]`、`text_cow`），
//! 落表档给不出借用——行在 DuckDB 里。所以两者必须共用一个"拥有值窗口"的形状，
//! 由 [`WindowCache`] 在 `&mut` 上换页、在 `&self` 上借出。
//!
//! 三条不变式（与设计稿 §10 D1a-2a-2 口径一致）：
//!
//! 1. **同一时刻 Rust 只持有一份行数据**：内存档是全部 `Rows` 页；落表档只有窗口那 500 行。
//!    窗口是"唯一的那一份副本"，不是全量之外的增量。
//! 2. **窗口里只存 `CellValue`**，不另存 `String` / `grid_text` 副本；渲染一律借出
//!    （`CellValue::grid_text_cow`）。
//! 3. **换页只发生在 `&mut` 上**：`ensure` 要 `&mut self`，因此 `&self` 期间借出的
//!    `&[CellValue]` 不会被换掉（借用检查器天然挡住"边读边换页"）。

use cell::CellValue;
use engine::analysis::result_set::ResultSpill;
use shared::error::CoreError;

use super::rows::{PAGE_ROWS, Row, Rows};

/// 一个窗口持有多少行（与分页粒度同值：500 行 × 20 列 ≈ 0.3 MB）
pub const WINDOW_ROWS: usize = PAGE_ROWS;

/// 结果集行数据的来源（D1a-2）。
#[derive(Debug, Clone)]
pub enum RowSource {
    /// 内存档：整份 `Rows`（`Arc` 页共享，克隆只加引用计数）
    Memory(Rows),
    /// 落表档：行在本地结果集表里（`rds_tmp`，无前缀），Rust 侧不持有全量
    Spill {
        /// 结果表句柄（回收责任在最后持有者）
        spill: ResultSpill,
        /// 表里的总行数（建表后只增不减，缓存下来省一次 count 查询）
        len: usize,
        /// 内容修订号（与 `Rows::revision` 同口径，`set_data` 的门控用）
        revision: u64,
    },
}

impl RowSource {
    pub fn memory(rows: Rows) -> Self {
        Self::Memory(rows)
    }

    pub fn spilled(spill: ResultSpill, len: usize, revision: u64) -> Self {
        Self::Spill {
            spill,
            len,
            revision,
        }
    }

    /// 单格 typed 估算字节（`CellValue` 结构体 32 B；文本 / 内联二进制的**堆字节另计**）
    ///
    /// 常量本体在 [`super::rows::CELL_ESTIMATE_BYTES`]（估算由 `Rows` 就地累加维护，
    /// 见 [`Rows::estimated_bytes`]）；这里保留同名入口是外部测试与导出侧的历史读法。
    pub const CELL_ESTIMATE_BYTES: usize = super::rows::CELL_ESTIMATE_BYTES;

    /// 落表切换阈值：**已抓行的 typed 估算字节** 96 MiB（按字节切，不按行数）
    pub const SPILL_THRESHOLD_BYTES: usize = 96 * 1024 * 1024;

    /// 灌表批大小（与导出侧 10000 同量级）
    const SPILL_APPEND_BATCH: usize = 10_000;

    /// **生产构造**：估算超过阈值就落表，失败回退内存并回一条降级原因。
    ///
    /// 返回 `(来源, 降级原因)`：`None` = 正常（要么没超阈值、要么落表成功）；
    /// `Some(原因)` = 想落表但失败了——结果集仍然可用，调用方只需在状态栏提示。
    ///
    /// 口径（设计稿 §10 D1a-2 策略 1/2，S5 起修正估算）：
    /// - 估算 = `格数 × 32 B` + 文本 / 内联二进制的堆长度（[`Rows::estimated_bytes`]，
    ///   由 `Rows` 就地增量维护；旧口径只有 `行×列×32`，含文本的结果会低报数倍）；
    /// - 落表是**优化手段**而不是正确性前提：磁盘满 / 扩展缺失都回退内存，不把结果集变成错误。
    pub fn for_entry(
        rows: Rows,
        columns: &[String],
        types: &[String],
        owner: &str,
    ) -> (Self, Option<String>) {
        Self::for_entry_with_limit(rows, columns, types, owner, Self::SPILL_THRESHOLD_BYTES)
    }

    /// 阈值可注入口（测试用：不真的造 96 MiB 数据）
    pub(crate) fn for_entry_with_limit(
        rows: Rows,
        columns: &[String],
        types: &[String],
        owner: &str,
        limit: usize,
    ) -> (Self, Option<String>) {
        let estimate = rows.estimated_bytes();
        if estimate <= limit {
            return (Self::Memory(rows), None);
        }
        // 没有列 / 类型没补齐：不建表（没有列名就建不出表，空类型会退成全 VARCHAR）
        if columns.is_empty() || columns.len() != types.len() {
            return (Self::Memory(rows), None);
        }
        let revision = rows.revision();
        match Self::spill_rows(&rows, columns, types, owner) {
            Ok(spill) => (Self::spilled(spill, rows.len(), revision), None),
            Err(reason) => (Self::Memory(rows), Some(reason)),
        }
    }

    /// 把整份 `Rows` 分批灌进本地结果集表；中途失败就把半成品表丢掉（不留脏表）
    fn spill_rows(
        rows: &Rows,
        columns: &[String],
        types: &[String],
        owner: &str,
    ) -> Result<ResultSpill, String> {
        if columns.is_empty() {
            return Err("大结果未落盘：没有列可建表".to_string());
        }
        // 裸 `numeric` / `decimal` 没有精度声明（PG 的 `numeric` 连 typmod 都不报），
        // 建表时不带 `(p,s)` 就等于让 DuckDB 自己挑精度——那是静默舍入。这里按**实际取值**
        // 探出 `(p,s)`（行本来就在内存里，顺带一遍）；日期时间族同理逐值预检（S8b）。
        let refined = refine_types(types, rows);
        let spill = ResultSpill::create(columns, &refined, "大结果集", owner)
            .map_err(|e| format!("大结果未落盘：建表失败（{e}）"))?;
        let mut start = 0usize;
        while start < rows.len() {
            let take = Self::SPILL_APPEND_BATCH.min(rows.len() - start);
            let window = rows.window(start, take);
            if let Err(e) = spill.append_row_cells(&window) {
                let _ = spill.drop_table();
                return Err(format!("大结果未落盘：灌数失败（{e}）"));
            }
            start += take;
        }
        Ok(spill)
    }
}

/// 落表前的类型收尾（**S8b**）：四族接实际取值预检，其余原样交给 `create_temp_table_shell` 翻译。
///
/// 为什么不能只靠元数据：
/// - PG 的 `numeric` 连 typmod 都不报、MySQL 的 `decimal` 也只有名字——`DECIMAL` 不带 `(p,s)`
///   等于让 DuckDB 自己挑（默认 `DECIMAL(18,3)`），`12.3456` 会被静默舍成 `12.346`；
/// - `DATE` / `TIME` / `TIMESTAMP` 的**声明与文本形态不是一一对应**：一格 `2026-13-01` /
///   `unknown` 存不进 `DATE`，会让整份 append 失败（有回退兜底，但白丢一次落表）。
///
/// 处理口径（每次落表顺带一遍，行本来就在内存里）：
/// - 十进制：量不出整数位 / 小数位（`1e5`、非数字）→ 整列退 `VARCHAR`；
/// - 日期时间：逐值 ISO 校验，一格不过 → 整列退 `VARCHAR`（值原文照存，不截不猜）；
/// - 其余族（BIGINT / DOUBLE / VARCHAR / BLOB…）：声明与文本一一对应，不预检。
///
/// 判据单点在 `engine::duckdb::temp_table::types`（[`needs_value_probe`] / [`text_column_decl`]），
/// 与桥接侧（`materialize_cells`）同一套，不另写一份日期规则。
fn refine_types(types: &[String], rows: &Rows) -> Vec<String> {
    use engine::duckdb::temp_table::types::{needs_value_probe, text_column_decl};

    let mut refined: Vec<String> = types.to_vec();
    for (index, driver_type) in types.iter().enumerate() {
        if !needs_value_probe(driver_type) {
            continue;
        }
        // NULL 不算值（本就是缺值，不该让整列退文本）；其余按文本口径量
        let texts: Vec<String> = rows
            .iter()
            .filter_map(|row| row.get(index))
            .filter(|cell| !matches!(cell, CellValue::Null))
            .map(CellValue::as_text)
            .collect();
        match text_column_decl(driver_type, texts.iter().map(String::as_str)) {
            Some(decl) => refined[index] = decl,
            // 预检不过（脏值 / 探不出精度 / 整列 NULL）：退文本，宁可少一个 SUM，不许算错
            None => refined[index] = "VARCHAR".to_string(),
        }
    }
    refined
}

impl RowSource {
    pub fn len(&self) -> usize {
        match self {
            Self::Memory(rows) => rows.len(),
            Self::Spill { len, .. } => *len,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn revision(&self) -> u64 {
        match self {
            Self::Memory(rows) => rows.revision(),
            Self::Spill { revision, .. } => *revision,
        }
    }

    /// 是否落表档（`true` = 渲染必须走窗口缓存，内存里没有全量行）
    pub fn is_spilled(&self) -> bool {
        matches!(self, Self::Spill { .. })
    }

    /// 落表档的**现成表名**（导出直接 `COPY` 这张表，零搬运）；内存档返回 `None`。
    ///
    /// 导出不该把表再读回 Rust 堆：`COPY (SELECT * FROM <表>) TO …` 由 DuckDB 边扫边写，
    /// 内存与结果集总量无关。表归结果集生命周期管，这里只借名，不 `DROP`。
    pub fn spill_table(&self) -> Option<&str> {
        match self {
            Self::Spill { spill, .. } => Some(spill.table()),
            Self::Memory(_) => None,
        }
    }

    /// 内存档的整份行；落表档返回 `None`（调用方必须走 [`WindowCache`]）
    pub fn memory_rows(&self) -> Option<&Rows> {
        match self {
            Self::Memory(rows) => Some(rows),
            Self::Spill { .. } => None,
        }
    }

    /// 取 `[start, start+len)` 的**拥有副本**（越界自动截断）
    pub fn window(&self, start: usize, len: usize) -> Result<Vec<Row>, CoreError> {
        if len == 0 || start >= self.len() {
            return Ok(Vec::new());
        }
        let take = len.min(self.len() - start);
        match self {
            Self::Memory(rows) => Ok(rows.window(start, take)),
            Self::Spill { spill, .. } => Ok(spill.window_typed(start, take)?.into_iter().collect()),
        }
    }

    /// 把整份来源读成一个 [`Rows`]（**边界物化**：导出 / 剪贴板 / 洞察这类一次性动作）。
    ///
    /// 内存档是 `clone`（`Arc` 页共享，不搬字节）；落表档按窗口顺序读回、拼成一份新容器。
    /// 这条口子只给边界用——渲染 / 分页读不要调它（那等于把落表的好处又还回去）。
    pub fn materialize(&self) -> Result<Rows, CoreError> {
        match self {
            Self::Memory(rows) => Ok(rows.clone()),
            Self::Spill { .. } => {
                let total = self.len();
                let mut pages: Vec<Row> = Vec::with_capacity(total);
                let mut start = 0usize;
                while start < total {
                    let take = WINDOW_ROWS.min(total - start);
                    pages.extend(self.window(start, take)?);
                    start += take;
                }
                Ok(Rows::from_matrix(pages))
            }
        }
    }

    /// 追加一段（「取下一段」的落点）：内存档推新页，落表档灌表。
    ///
    /// 【K10a 惰性切档】内存档在追加后**就地判预算**：越过 [`Self::SPILL_THRESHOLD_BYTES`]
    /// 就把整份灌进本地表并切成落表档。为什么必须在这里判：续取是「500 行一段」累起来的，
    /// 首屏可能只有几十 KiB，续取几百段后早已过阈值，而收尾口（[`Self::for_entry`] 与
    /// 执行侧的 `spill_if_large`）每次执行只跑一次——旧实现在续取这条路线上永远不切档，
    /// 结果集会把内存一路撑到全量。
    ///
    /// `columns` / `types` / `owner` 只在**切档那一刻**用到（建表要列与归属）；落表档的追加
    /// 不用它们（表早已建好）。`types` 与 `columns` 不等长时**不切档**：那是列类型还没补齐
    /// （文本回执的历史形态），按空类型建表会把整份写成 VARCHAR——等下一段再判。
    ///
    /// 失败时**不接半段**：落表档中途失败会留下一部分已灌的行，这里先把 `len` 推进到
    /// 已成功灌入的行数再返回错误，调用方据 `len` 与 `has_more` 决定是否重试。
    ///
    /// 返回值：`Ok(None)` = 正常；`Ok(Some(原因))` = 想切档但失败（内存档照旧可用，
    /// 调用方把它挂到状态栏）；`Err` = 落表档追加失败。
    pub fn append(
        &mut self,
        rows: Rows,
        columns: &[String],
        types: &[String],
        owner: &str,
    ) -> Result<Option<String>, CoreError> {
        self.append_with_limit(rows, columns, types, owner, Self::SPILL_THRESHOLD_BYTES)
    }

    /// 阈值可注入版（测试：不造 96 MiB 数据也能走到切档分支）
    pub(crate) fn append_with_limit(
        &mut self,
        rows: Rows,
        columns: &[String],
        types: &[String],
        owner: &str,
        limit: usize,
    ) -> Result<Option<String>, CoreError> {
        match self {
            Self::Memory(existing) => {
                existing.append_rows(rows);
                if existing.estimated_bytes() <= limit {
                    return Ok(None);
                }
                // 没有列 / 类型没补齐：这一段的形状还不允许建表，等下一段再判
                if columns.is_empty() || columns.len() != types.len() {
                    return Ok(None);
                }
                let len = existing.len();
                let revision = existing.revision();
                match Self::spill_rows(existing, columns, types, owner) {
                    Ok(spill) => {
                        *self = Self::spilled(spill, len, revision);
                        Ok(None)
                    }
                    // 失败保持内存档：行还在，结果集照旧可读；原因如实回给调用方
                    Err(reason) => Ok(Some(reason)),
                }
            }
            Self::Spill {
                spill,
                len,
                revision,
            } => {
                let added = rows.len();
                let mut start = 0usize;
                while start < added {
                    let take = Self::SPILL_APPEND_BATCH.min(added - start);
                    let batch = rows.window(start, take);
                    if let Err(error) = spill.append_row_cells(&batch) {
                        // 已灌入的行计数对齐真实表内容，避免读到不存在的行
                        *len += start;
                        *revision = revision.wrapping_add(1);
                        return Err(error);
                    }
                    start += take;
                }
                *len += added;
                *revision = revision.wrapping_add(1);
                Ok(None)
            }
        }
    }

    /// 表句柄（落表档才有；TTL 清理 / 回收用）
    pub fn spill(&self) -> Option<&ResultSpill> {
        match self {
            Self::Spill { spill, .. } => Some(spill),
            Self::Memory(_) => None,
        }
    }

    /// 按**任意数据行号列表**取行（sorted / filtered 视图的窗口）：按入参顺序回填，缺失位 `None`。
    ///
    /// 排序 / 筛选只回 rowid 后，可见窗口是离散行号，[`Self::window`] 的连续区间覆盖不了。
    pub fn rows_at(&self, ids: &[usize]) -> Result<Vec<Option<Row>>, CoreError> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        match self {
            Self::Memory(rows) => Ok(ids
                .iter()
                .map(|id| rows.row(*id).map(<[CellValue]>::to_vec))
                .collect()),
            Self::Spill { spill, .. } => Ok(spill.rows_at_typed(ids)?.into_iter().collect()),
        }
    }
}

/// 相等性：`ResultEntry` 派生 `PartialEq`，来源必须能比。
///
/// 内存档按内容比（`Rows` 的页共享 + 逐页比较）；落表档按「同一张表 + 同长度 + 同修订号」比，
/// 不去把两边的表都读回来——那是一次数十万行的 I/O，只为回答"两个条目是否相等"。
impl PartialEq for RowSource {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Memory(left), Self::Memory(right)) => left == right,
            (
                Self::Spill {
                    spill: left,
                    len: left_len,
                    revision: left_revision,
                },
                Self::Spill {
                    spill: right,
                    len: right_len,
                    revision: right_revision,
                },
            ) => {
                left.table() == right.table()
                    && left_len == right_len
                    && left_revision == right_revision
            }
            _ => false,
        }
    }
}

/// **可见窗口缓存**：落表档渲染的唯一数据源。
///
/// 只在落表档使用；内存档直接读 `Rows`（再缓存一份就是把单份数据变双份）。
#[derive(Debug, Default)]
pub struct WindowCache {
    /// 当前窗口的首行（`row(0)` = `start`）
    start: usize,
    /// 窗口里的行（只存 `CellValue`，不存字符串表示）
    rows: Vec<Row>,
    /// 加载次数（测试断言"没跨边界就不重载"；也可作为性能指标）
    loads: usize,
}

impl WindowCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// 窗口首行（无内容时 `0`）
    pub fn start(&self) -> usize {
        self.start
    }

    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    pub fn loads(&self) -> usize {
        self.loads
    }

    /// 调试断言用：窗口末行（不含）
    pub fn end(&self) -> usize {
        self.start + self.rows.len()
    }

    /// 窗口里是否已覆盖 `[start, start+len)`（空窗口永远不算覆盖）
    fn covers(&self, start: usize, len: usize) -> bool {
        !self.rows.is_empty() && start >= self.start && start.saturating_add(len) <= self.end()
    }

    /// 保证 `[start, start+len)` 在窗口里；跨出当前窗口就**整窗重载**。
    ///
    /// 整窗重载而非拼接：滚动是顺序的，跨页时把新页对齐到 `WINDOW_ROWS` 边界取一次，
    /// 后续若干页都在同一个窗口内，命中率远高于按需补一段。
    ///
    /// 内存档是空操作（`debug_assert` 兜住误用）：它没有"换页"这回事。
    pub fn ensure(
        &mut self,
        source: &RowSource,
        start: usize,
        len: usize,
    ) -> Result<(), CoreError> {
        if !source.is_spilled() {
            debug_assert!(
                self.rows.is_empty(),
                "内存档不该走窗口缓存：直接读 Rows，别再存第二份"
            );
            return Ok(());
        }
        if len == 0 || start >= source.len() {
            return Ok(());
        }
        if self.covers(start, len) {
            return Ok(());
        }
        let take = WINDOW_ROWS.min(source.len() - start);
        self.rows = source.window(start, take)?;
        self.start = start;
        self.loads += 1;
        Ok(())
    }

    /// 按**数据行号**取一格（`&self`，借出，不换页）
    pub fn cell(&self, data_ix: usize, column: usize) -> Option<&CellValue> {
        self.rows.get(data_ix.checked_sub(self.start)?)?.get(column)
    }

    /// 按数据行号取一行切片（`&self`）
    pub fn row(&self, data_ix: usize) -> Option<&[CellValue]> {
        self.rows
            .get(data_ix.checked_sub(self.start)?)
            .map(Vec::as_slice)
    }

    /// 数据换代 / 结果集被替换时清空
    pub fn invalidate(&mut self) {
        self.rows.clear();
        self.start = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn rows_of(total: usize) -> Rows {
        let matrix: Vec<Row> = (0..total)
            .map(|ix| {
                vec![
                    CellValue::Int(ix as i64),
                    CellValue::Text(format!("row-{ix}")),
                    if ix % 7 == 0 {
                        CellValue::Null
                    } else {
                        CellValue::Float((ix as f64) / 2.0)
                    },
                ]
            })
            .collect();
        Rows::from_matrix(matrix)
    }

    fn spill_of(total: usize, revision: u64) -> RowSource {
        let columns: Vec<String> = ["id", "name", "half"]
            .iter()
            .map(|name| (*name).to_string())
            .collect();
        let types: Vec<String> = ["BIGINT", "VARCHAR", "DOUBLE"]
            .iter()
            .map(|ty| (*ty).to_string())
            .collect();
        let spill =
            ResultSpill::create(&columns, &types, "row-source-test", "test").expect("建落表");
        let chunk: Vec<Vec<serde_json::Value>> = (0..total)
            .map(|ix| {
                vec![
                    json!(ix as i64),
                    json!(format!("row-{ix}")),
                    if ix % 7 == 0 {
                        serde_json::Value::Null
                    } else {
                        json!(ix as f64 / 2.0)
                    },
                ]
            })
            .collect();
        spill.append(&chunk).expect("追加");
        RowSource::spilled(spill, total, revision)
    }

    /// 落表档的窗口内容必须与内存档逐格一致（含 NULL 与浮点）
    #[test]
    fn spill_window_matches_memory_rows() {
        let memory = RowSource::memory(rows_of(1200));
        let source = spill_of(1200, 7);

        for start in [0usize, 500, 700] {
            let len = WINDOW_ROWS.min(1200 - start);
            let rows = source.window(start, len).expect("窗口读");
            let expected = memory.window(start, len).expect("内存窗口");
            assert_eq!(rows.len(), expected.len(), "start={start} 行数不一致");
            for (offset, (got, want)) in rows.iter().zip(expected.iter()).enumerate() {
                assert_eq!(got, want, "start={start} 第 {offset} 行不一致");
            }
        }

        // 越界窗口是空，不报错
        assert!(source.window(1200, 500).expect("越界").is_empty());
        assert_eq!(source.revision(), 7);
        assert!(source.is_spilled());
        assert!(source.memory_rows().is_none());
    }

    /// 窗口缓存：同一窗口内不重载，跨出才整窗重载；`&self` 读到的是同一份字节
    #[test]
    fn window_cache_reloads_only_across_boundaries() {
        let source = spill_of(1200, 3);
        let mut cache = WindowCache::new();

        cache.ensure(&source, 0, 500).expect("首窗");
        assert_eq!(cache.loads(), 1);
        assert_eq!(cache.start(), 0);

        // 完全落在窗口内：不重载
        cache.ensure(&source, 100, 50).expect("窗口内");
        assert_eq!(cache.loads(), 1);

        // 跨出窗口尾：重载一次
        cache.ensure(&source, 900, 200).expect("跨窗");
        assert_eq!(cache.loads(), 2);
        assert_eq!(cache.start(), 900);

        // 取到的是对应数据行（不是窗口相对行号）
        assert_eq!(cache.row(901).map(|r| &r[0]), Some(&CellValue::Int(901)));
        assert!(cache.cell(900, 0).is_some());
        assert!(cache.cell(899, 0).is_none(), "窗口外必须落在 None");
        // NULL 保真
        assert_eq!(cache.cell(903, 2), Some(&CellValue::Null));

        cache.invalidate();
        assert_eq!(cache.loads(), 2, "清空不重置统计");
        assert!(cache.rows().is_empty());
        assert!(cache.row(0).is_none());
    }

    /// 任意行号列表（sorted 视图）：两档逐格一致，越界位 `None`
    #[test]
    fn rows_at_matches_memory_for_arbitrary_order() {
        let memory = RowSource::memory(rows_of(600));
        let source = spill_of(600, 1);
        let ids = [599usize, 0, 300, 601];

        assert_eq!(
            source.rows_at(&ids).expect("落表按 id 取"),
            memory.rows_at(&ids).expect("内存按 id 取")
        );
        let spilled = source.rows_at(&ids).expect("落表按 id 取");
        assert_eq!(
            spilled[0].as_ref().map(|r| &r[0]),
            Some(&CellValue::Int(599))
        );
        assert!(spilled[3].is_none(), "越界 id 必须是 None");
    }

    /// 内存档不走窗口缓存（debug 断言兜误用，行为上保持空操作）
    #[test]
    fn memory_source_is_not_cached() {
        let source = RowSource::memory(rows_of(10));
        let mut cache = WindowCache::new();
        cache.ensure(&source, 0, 5).expect("内存档空操作");
        assert_eq!(cache.loads(), 0);
        assert!(cache.rows().is_empty());
        assert!(!source.is_spilled());
        assert_eq!(source.memory_rows().map(Rows::len), Some(10));
    }

    /// 阈值以内不落表；超过就落表，Rust 侧不再持有全量，窗口内容与内存逐格一致
    #[test]
    fn for_entry_switches_to_spill_only_over_threshold() {
        let columns: Vec<String> = ["id", "name", "half"]
            .iter()
            .map(|name| (*name).to_string())
            .collect();
        let types: Vec<String> = ["BIGINT", "VARCHAR", "DOUBLE"]
            .iter()
            .map(|ty| (*ty).to_string())
            .collect();

        // 120 行 × 3 列 × 32 B = 11520 B；阈值给 1 MiB → 内存档
        let (source, reason) =
            RowSource::for_entry_with_limit(rows_of(120), &columns, &types, "test", 1024 * 1024);
        assert!(!source.is_spilled());
        assert_eq!(reason, None);
        assert_eq!(source.memory_rows().map(Rows::len), Some(120));

        // 阈值给 100 B → 必须落表；内容仍与内存档一致（含 NULL / 浮点）
        let memory = RowSource::memory(rows_of(120));
        let (source, reason) =
            RowSource::for_entry_with_limit(rows_of(120), &columns, &types, "test", 100);
        assert!(source.is_spilled(), "超阈值必须落表");
        assert_eq!(reason, None);
        assert!(source.memory_rows().is_none(), "落表后 Rust 侧不留全量");
        assert_eq!(source.len(), 120);
        for start in [0usize, 50] {
            let len = WINDOW_ROWS.min(120 - start);
            assert_eq!(
                source.window(start, len).expect("窗口读"),
                memory.window(start, len).expect("内存窗口"),
                "start={start} 逐格不一致"
            );
        }

        // 估算为 0（没有列）时永远不落表：宁可内存，也不建一张无名表
        let (source, reason) = RowSource::for_entry_with_limit(rows_of(5), &[], &[], "test", 0);
        assert_eq!(source.len(), 5);
        assert_eq!(reason, None);
        assert!(!source.is_spilled());

        // 落表失败必须回退并带回降级原因（空列名建表本就会失败：没有列可建）
        let error = RowSource::spill_rows(&rows_of(5), &[], &[], "test").expect_err("空列失败");
        assert!(
            error.contains("未落盘"),
            "降级文案要能被状态栏直接用：{error}"
        );
        assert_eq!(error, "大结果未落盘：没有列可建表");
    }

    /// 【S5】估算必须含**文本堆字节**：同样行数，长文本该落表、短文本不该
    ///
    /// 旧口径 `行 × 列 × 32` 下两条都在阈内（320 B），长文本那份 620 B 的真实占用被低报近一半；
    /// 列少时更夸张（一格 4 KB 文本按 32 B 算）。
    #[test]
    fn text_heap_bytes_decide_the_spill_threshold() {
        let columns = vec!["v".to_string()];
        let types = vec!["TEXT".to_string()];
        let short: Rows = (0..10)
            .map(|_| vec![CellValue::Text("a".to_string())])
            .collect::<Vec<_>>()
            .into();
        let long: Rows = (0..10)
            .map(|_| vec![CellValue::Text("长".repeat(100))])
            .collect::<Vec<_>>()
            .into();
        // 10 格 × 32 = 320 B 底座；短文本堆 10 B → 330；长文本堆 300 B → 620
        let limit = 500;
        let (source, reason) =
            RowSource::for_entry_with_limit(short, &columns, &types, "test", limit);
        assert!(!source.is_spilled(), "短文本没到阈值");
        assert_eq!(reason, None);
        let (source, reason) =
            RowSource::for_entry_with_limit(long, &columns, &types, "test", limit);
        assert!(
            source.is_spilled(),
            "长文本的超额堆字节必须计入（旧口径只有 320 B，会判成没超）"
        );
        assert_eq!(reason, None);
    }

    /// 【K10a】内存档越预算**就地切档**：追加后整份进表，Rust 侧只剩窗口
    #[test]
    fn append_crossing_the_limit_switches_to_spill() {
        let columns: Vec<String> = ["id", "name", "half"]
            .iter()
            .map(|name| (*name).to_string())
            .collect();
        let types: Vec<String> = ["BIGINT", "VARCHAR", "DOUBLE"]
            .iter()
            .map(|ty| (*ty).to_string())
            .collect();
        let mut source = RowSource::memory(rows_of(600));
        // 阈值给 1 B：第一次追加就必超
        let reason = source
            .append_with_limit(rows_of(100), &columns, &types, "test", 1)
            .expect("追加不该失败");
        assert_eq!(reason, None, "切档成功就没有降级原因");
        assert!(source.is_spilled(), "越预算必须切档（旧实现续取永远不切）");
        assert!(source.memory_rows().is_none(), "切档后 Rust 侧不留全量");
        assert_eq!(source.len(), 700);

        // 跨段边界的内容连续（前段 600 行 + 后段 100 行）
        let window = source.window(0, source.len()).expect("整段窗口");
        assert_eq!(window.len(), 700, "切档后整份都在表里");
        assert_eq!(window[0][0], CellValue::Int(0));
        assert_eq!(window[599][0], CellValue::Int(599), "段边界内容不丢不错");
        assert_eq!(window[699][0], CellValue::Int(99), "后段按原序接在后面");
    }

    /// 【K10a】列类型没补齐（只有文本行回执的历史形态）时**不急着建表**：
    /// 按空类型建表会把 DECIMAL / 时间 / BLOB 永久写成文本；等类型到了下一次追加再切
    #[test]
    fn append_without_types_keeps_memory_until_types_arrive() {
        let columns: Vec<String> = ["id", "name", "half"]
            .iter()
            .map(|name| (*name).to_string())
            .collect();
        let mut source = RowSource::memory(rows_of(10));
        let reason = source
            .append_with_limit(rows_of(10), &columns, &[], "test", 1)
            .expect("追加不该失败");
        assert_eq!(reason, None);
        assert!(!source.is_spilled(), "没有列类型就不建表");
        assert_eq!(source.len(), 20);

        // 类型补齐后（下一次追加）就切档
        let types: Vec<String> = ["BIGINT", "VARCHAR", "DOUBLE"]
            .iter()
            .map(|ty| (*ty).to_string())
            .collect();
        let reason = source
            .append_with_limit(Rows::empty(), &columns, &types, "test", 1)
            .expect("追加不该失败");
        assert_eq!(reason, None);
        assert!(source.is_spilled(), "类型齐了、估算仍超 → 这次必须切");
        assert_eq!(source.len(), 20, "空段不改变行数");
    }

    /// K5b：**裸 `numeric` 的精度由实际取值定**，落表后是 `DECIMAL(p,s)` 而不是 `VARCHAR`。
    ///
    /// 这条钉的是"数据不失真"：`DECIMAL` 没带 `(p,s)` 时 DuckDB 默认 `DECIMAL(18,3)`，
    /// `12.3456789` 会被静默舍成 `12.346`——正是本轮要消灭的那类失真。
    #[test]
    fn bare_numeric_spills_as_decimal_sized_from_values() {
        let columns = vec!["amount".to_string()];
        let types = vec!["numeric".to_string()];
        let matrix: Vec<Row> = ["12.3456789", "0.0000001", "100"]
            .iter()
            .map(|text| vec![CellValue::Text((*text).to_string())])
            .collect();

        let spill = RowSource::spill_rows(&Rows::from_matrix(matrix), &columns, &types, "test")
            .expect("落表");

        let conn = engine::services::duckdb_service::DuckDbService::get_or_create_duckdb()
            .expect("内存 DuckDB");
        let guard = conn.lock().expect("锁 DuckDB");

        // 列类型：整数位 3（`100`）+ 小数位 7 → `DECIMAL(10,7)`；不是默认的 (18,3)
        let data_type: String = guard
            .query_row(
                "SELECT data_type FROM duckdb_columns() WHERE table_name = ?",
                [spill.table()],
                |row| row.get(0),
            )
            .expect("读列类型");
        assert_eq!(
            data_type, "DECIMAL(10,7)",
            "精度必须由值定，不许用默认 (18,3)"
        );

        // 值：七位小数一位不丢（默认 (18,3) 时这里会变成 12.346）
        let total: String = guard
            .query_row(
                &format!(
                    "SELECT CAST(sum(\"amount\") AS VARCHAR) FROM \"{}\"",
                    spill.table()
                ),
                [],
                |row| row.get(0),
            )
            .expect("求和");
        assert_eq!(total, "112.3456790", "小数位被舍入就是失真");

        drop(guard);
        spill.drop_table().ok();
    }

    /// 反例：总宽超过 DuckDB 的 38 位（`1e40` 级的整数）→ 退 `VARCHAR` 存原文，
    /// **不许**截断成 38 位（截断就是改值）。
    #[test]
    fn decimal_wider_than_38_digits_falls_back_to_text_not_truncation() {
        let columns = vec!["huge".to_string()];
        let types = vec!["numeric".to_string()];
        let wide = "12345678901234567890123456789012345678901234567890";
        let matrix: Vec<Row> = vec![vec![CellValue::Text(wide.to_string())]];

        let spill = RowSource::spill_rows(&Rows::from_matrix(matrix), &columns, &types, "test")
            .expect("落表");

        let conn = engine::services::duckdb_service::DuckDbService::get_or_create_duckdb()
            .expect("内存 DuckDB");
        let guard = conn.lock().expect("锁 DuckDB");
        let data_type: String = guard
            .query_row(
                "SELECT data_type FROM duckdb_columns() WHERE table_name = ?",
                [spill.table()],
                |row| row.get(0),
            )
            .expect("读列类型");
        assert_eq!(data_type, "VARCHAR", "装不下就存文本，值一个字都不能少");

        let back: String = guard
            .query_row(
                &format!("SELECT \"huge\" FROM \"{}\"", spill.table()),
                [],
                |row| row.get(0),
            )
            .expect("读回");
        assert_eq!(back, wide, "50 位整数必须原样回来");

        drop(guard);
        spill.drop_table().ok();
    }

    /// 【S8b】日期列里一格脏文本：整列退文本、**落表照常成功**、值原文不丢
    ///
    /// 旧实现在这里会让 `append` 失败（`DATE` 收到 `2026-13-01` 直接报错），整份退回内存——
    /// 一次落表白丢，用户下一次取段又要重来一遍。
    #[test]
    fn dirty_date_value_falls_back_to_text_instead_of_failing_the_spill() {
        let columns = vec!["d".to_string()];
        let types = vec!["date".to_string()];
        let matrix: Vec<Row> = ["2026-12-22", "2026-13-01"]
            .iter()
            .map(|text| vec![CellValue::Text((*text).to_string())])
            .collect();

        let spill = RowSource::spill_rows(&Rows::from_matrix(matrix), &columns, &types, "test")
            .expect("脏值不该让落表失败");

        let conn = engine::services::duckdb_service::DuckDbService::get_or_create_duckdb()
            .expect("内存 DuckDB");
        let guard = conn.lock().expect("锁 DuckDB");
        let data_type: String = guard
            .query_row(
                "SELECT data_type FROM duckdb_columns() WHERE table_name = ?",
                [spill.table()],
                |row| row.get(0),
            )
            .expect("读列类型");
        assert_eq!(data_type, "VARCHAR", "有一格解析不了就整列退文本，不猜日期");

        let second: String = guard
            .query_row(
                &format!(
                    "SELECT \"d\" FROM \"{}\" ORDER BY rowid LIMIT 1 OFFSET 1",
                    spill.table()
                ),
                [],
                |row| row.get(0),
            )
            .expect("读第二行");
        assert_eq!(second, "2026-13-01", "脏值原文照存（不改值、不丢行）");

        drop(guard);
        spill.drop_table().ok();
    }

    /// 【S8b】干净值仍按声明落真类型：`date` → `DATE`，`timestamptz` → `TIMESTAMP WITH TIME ZONE`
    ///
    /// 预检只该在「有脏值」时降级，不能把正常结果的类型也一起退成文本——那会白丢 `max(date)`。
    #[test]
    fn clean_date_and_timestamp_values_keep_real_types() {
        let columns = vec!["d".to_string(), "ts".to_string()];
        let types = vec!["date".to_string(), "timestamptz".to_string()];
        let matrix: Vec<Row> = vec![
            vec![
                CellValue::Text("2026-12-22".to_string()),
                CellValue::Text("2026-12-22 02:00:00+00".to_string()),
            ],
            // NULL 不参与预检（缺值本来就不该让整列退文本）
            vec![CellValue::Null, CellValue::Null],
        ];

        let spill = RowSource::spill_rows(&Rows::from_matrix(matrix), &columns, &types, "test")
            .expect("落表");

        let conn = engine::services::duckdb_service::DuckDbService::get_or_create_duckdb()
            .expect("内存 DuckDB");
        let guard = conn.lock().expect("锁 DuckDB");
        for (column, expected) in [("d", "DATE"), ("ts", "TIMESTAMP WITH TIME ZONE")] {
            let data_type: String = guard
                .query_row(
                    "SELECT data_type FROM duckdb_columns() WHERE table_name = ? AND column_name = ?",
                    [spill.table(), column],
                    |row| row.get(0),
                )
                .expect("读列类型");
            assert_eq!(data_type, expected, "{column} 列必须是声明的真类型");
        }

        drop(guard);
        spill.drop_table().ok();
    }
}
