// 责任: `HistoryPort` 的工作台实现——读写 SQL 历史（`engine::persistence::sql_history_store`）。
//
// 口径（作用域收敛后）：
//   - 历史按**执行器连接的归属**各记各的：`P_` 连接 → 项目库
//     `{项目}/.RSmeta/project.db`；`G_` / `conn-` 连接 → 全局库 `global.db`（带 `project_id`
//     记来源）。旧的 `sql_history.json` 单文件不再读写（旧数据按约定丢弃，不做迁移）；
//   - 面板看到的是**当前项目视野**：项目库全部 + 全局库里本项目跑过的行，合并后按时间倒序
//     统一分页（`ScopedHistory`），所以"我在这项目里跑过什么"不取决于当时挂的是哪条连接；
//   - `recent()` 把记录**投影**成编辑器要的三件事（标题 / 原文 / 毫秒时间戳），
//     标题用 `editor_runtime::history::title_of`——与"记一条"时的标题是同一份规则，不另写一套；
//   - `page()` 服务于历史面板：条件 → `HistoryFilter` → 合并视图查询，
//     记录再经 `item_from` 投影成 `HistoryItem`（文案口径在 `editor_model::history`，这里不拼字符串）；
//   - **时区相关的相对时间（"3 分钟前"）是本层算的**：model 层零依赖、拿不到本地时区，
//     而这层已经有 `chrono`（属性面板也在用它）；
//   - 只在历史面板打开时调用（事件路径）；渲染路径不该每帧读盘，面板侧可自行缓存。
//
// 已知缺口（写进模块头，不假装）：
//   - `record()` 只带标题 / 原文 / 时间，**没有耗时与成败**；落库按 `0ms + 成功`，
//     历史面板会显示"耗时 0 ms"。这是编辑器主动"记一条"的口径（旧实现同类调用也来自编辑动作）；
//     执行路径要真实指标时由执行侧写（`SqlService::record_history`，那本来就是执行的写口）；
//   - 去重只在写入前按原文扫一遍最近的记录，**不删**旧记录；
//     同一段代码重复记录不会在列表里堆两条，但数据库里仍留着最早那条的统计。
//
// 测试：`with_hooks` 注入假读写；投影 `project()` / `item_from()` 是纯函数，单独断言。

use std::sync::Arc;

use chrono::{DateTime, Local, Utc};
use editor_model::contract::ContractError;
use editor_model::contract::svc::{HistoryEntry, HistoryPort};
use editor_model::history::{
    HistoryItem, HistoryQuery, driver_text, duration_text, preview_text, rows_text, source_text,
    sources_text,
};
use engine::persistence::history_store::{self, SqlHistoryEntry, SqlHistoryRecord};
use engine::persistence::sql_history_store::ScopedHistory;

/// 读最近 N 条（返回空 = 读失败/没有历史，面板如实显示空）
pub type RecentFn = Arc<dyn Fn(usize) -> Vec<HistoryEntry> + 'static>;
/// 记一条
pub type RecordFn = Arc<dyn Fn(&HistoryEntry) -> Result<(), ContractError> + 'static>;
/// 按条件分页
pub type PageFn =
    Arc<dyn Fn(&HistoryQuery, usize, usize) -> Result<Vec<HistoryItem>, ContractError> + 'static>;
/// 删除一条
pub type RemoveFn = Arc<dyn Fn(&str) -> Result<(), ContractError> + 'static>;
/// 清空全部
pub type ClearFn = Arc<dyn Fn() -> Result<(), ContractError> + 'static>;
/// 改收藏态
pub type FavoriteFn = Arc<dyn Fn(&str, bool) -> Result<(), ContractError> + 'static>;

pub struct WorkbenchHistory {
    recent: RecentFn,
    record: RecordFn,
    page: PageFn,
    remove: RemoveFn,
    clear: ClearFn,
    favorite: FavoriteFn,
}

impl WorkbenchHistory {
    /// 生产装配：读写引擎历史（当前项目视野：项目库 + 全局库本项目行）
    ///
    /// 三个**写口**（记一条 / 删除 / 清空）成功后 `bump()` 版本号——历史面板靠它知道
    /// "别处写进来了新记录"；失败不 bump（没变化，重载只是白读盘）。
    pub fn engine() -> Self {
        Self {
            recent: Arc::new(|limit| {
                scope()
                    .and_then(|history| history.recent(limit))
                    .map(|records| records.iter().map(project).collect())
                    .unwrap_or_default()
            }),
            record: Arc::new(|entry| {
                let result = record_scoped(entry);
                if result.is_ok() {
                    editor_model::history::bump();
                }
                result
            }),
            page: Arc::new(page_scoped),
            remove: Arc::new(|id| {
                let result = scope()
                    .and_then(|history| history.remove(id))
                    .map(|_| ())
                    .map_err(|error| ContractError::new(format!("删除失败：{error}")));
                if result.is_ok() {
                    editor_model::history::bump();
                }
                result
            }),
            clear: Arc::new(|| {
                let result = scope()
                    .and_then(|history| history.clear())
                    .map_err(|error| ContractError::new(format!("清空失败：{error}")));
                if result.is_ok() {
                    editor_model::history::bump();
                }
                result
            }),
            favorite: Arc::new(|id, on| {
                scope()
                    .and_then(|history| history.set_favorite(id, on))
                    .map_err(|error| ContractError::new(format!("改收藏失败：{error}")))
                    .and_then(|updated| {
                        if updated {
                            Ok(())
                        } else {
                            Err(ContractError::new("这条记录不在当前项目视野里"))
                        }
                    })
            }),
        }
    }

    /// 测试装配：读写换成给定闭包（不碰用户真实历史文件）
    ///
    /// 面板三方法默认给"空页 + 成功"——测试用 `with_hooks` 时绝不该顺手读到真历史文件。
    pub fn with_hooks(recent: RecentFn, record: RecordFn) -> Self {
        Self {
            recent,
            record,
            page: Arc::new(|_, _, _| Ok(Vec::new())),
            remove: Arc::new(|_| Ok(())),
            clear: Arc::new(|| Ok(())),
            // 测试替身不假装支持收藏：真调到这条口才失败（面板会显示原因）
            favorite: Arc::new(|_, _| Err(ContractError::new("测试替身未接收藏"))),
        }
    }

    /// 再换掉面板三方法（只给需要断言筛选 / 删除 / 清空的用例用）
    pub fn with_panel_hooks(mut self, page: PageFn, remove: RemoveFn, clear: ClearFn) -> Self {
        self.page = page;
        self.remove = remove;
        self.clear = clear;
        self
    }

    /// 再换掉收藏写口（只给需要断言收藏的用例用）
    pub fn with_favorite_hook(mut self, favorite: FavoriteFn) -> Self {
        self.favorite = favorite;
        self
    }
}

impl HistoryPort for WorkbenchHistory {
    fn recent(&self, limit: usize) -> Vec<HistoryEntry> {
        (self.recent)(limit)
    }

    fn record(&self, entry: HistoryEntry) {
        let _ = (self.record)(&entry);
    }

    fn page(
        &self,
        query: &HistoryQuery,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<HistoryItem>, ContractError> {
        (self.page)(query, limit, offset)
    }

    fn remove(&self, id: &str) -> Result<(), ContractError> {
        (self.remove)(id)
    }

    fn clear(&self) -> Result<(), ContractError> {
        (self.clear)()
    }

    fn set_favorite(&self, id: &str, on: bool) -> Result<(), ContractError> {
        (self.favorite)(id, on)
    }
}

/// 一条引擎记录 → 编辑器历史项（纯函数；`now` 从外面给，便于断言相对时间）
pub fn project(record: &SqlHistoryRecord) -> HistoryEntry {
    HistoryEntry {
        title: editor_runtime::history::title_of(&record.sql),
        code: record.sql.clone(),
        at_ms: record.executed_at.timestamp_millis(),
    }
}

/// 引擎记录 → 面板列表项（**纯函数**：`now` 从外面给）
pub fn item_from(record: &SqlHistoryRecord, now: DateTime<Utc>) -> HistoryItem {
    HistoryItem {
        id: record.id.clone(),
        sql: record.sql.clone(),
        preview: preview_text(&record.sql),
        time_text: time_text(now, record.executed_at),
        duration_text: duration_text(record.duration_ms.unwrap_or(0)),
        rows_text: rows_text(record.rows_returned, record.rows_affected),
        source_text: source_text(record.db_type.as_deref(), record.channel.as_deref()),
        driver_text: driver_text(record.driver_id.as_deref()),
        sources_text: sources_text(record.channel.as_deref(), record.sources.as_deref()),
        lineage_text: record.lineage.clone(),
        db_type: record.db_type.clone(),
        driver_id: record.driver_id.clone(),
        error: record.error_message.clone(),
        conn_id: record.conn_id.clone(),
        is_favorite: record.is_favorite,
    }
}

/// 时间文案：一分钟内说"刚刚"，一天内说"N 分钟/小时前"，再久给本地日期时间
///
/// 相对时间对"刚才跑的那句"最有信息量；隔天的记录谁也不会去算差了几小时。
pub fn time_text(now: DateTime<Utc>, at: DateTime<Utc>) -> String {
    let seconds = (now - at).num_seconds();
    if seconds < 0 {
        // 时钟回拨 / 记录来自"未来"：不编造相对时间，直接给日期
        return at.with_timezone(&Local).format("%m-%d %H:%M").to_string();
    }
    if seconds < 60 {
        return "刚刚".to_string();
    }
    let minutes = seconds / 60;
    if minutes < 60 {
        return format!("{minutes} 分钟前");
    }
    let hours = minutes / 60;
    if hours < 24 {
        return format!("{hours} 小时前");
    }
    at.with_timezone(&Local).format("%m-%d %H:%M").to_string()
}

/// 真分页：条件原样交给存储（它已有 `with_db_type` / `with_driver_id` / 成败 / 关键词）
fn page_scoped(
    query: &HistoryQuery,
    limit: usize,
    offset: usize,
) -> Result<Vec<HistoryItem>, ContractError> {
    let now = Utc::now();
    let mut filter = history_store::HistoryFilter::new();
    if let Some(keyword) = &query.keyword {
        filter = filter.with_keyword(keyword.clone());
    }
    if let Some(db_type) = &query.db_type {
        filter = filter.with_db_type(db_type.clone());
    }
    if let Some(driver_id) = &query.driver_id {
        filter = filter.with_driver_id(driver_id.clone());
    }
    match query.success {
        Some(true) => filter = filter.success_only(),
        Some(false) => filter = filter.failed_only(),
        None => {}
    }
    if query.favorites_only {
        filter = filter.favorites_only();
    }
    scope()
        .and_then(|history| history.query(&filter, limit, offset))
        .map(|records| {
            records
                .iter()
                .map(|record| item_from(record, now))
                .collect()
        })
        .map_err(|error| ContractError::new(format!("读取历史失败：{error}")))
}

/// 真写入：同原文已在视野里就不重复记（扫最近的记录，不删旧条）
///
/// 落点仍由连接归属决定（编辑器这条写口没有连接信息 → 记全局、来源是本项目）。
fn record_scoped(entry: &HistoryEntry) -> Result<(), ContractError> {
    let history =
        scope().map_err(|error| ContractError::new(format!("打开历史库失败：{error}")))?;
    let existing = history
        .recent(200)
        .map_err(|error| ContractError::new(format!("读历史失败：{error}")))?;
    if existing.iter().any(|record| record.sql == entry.code) {
        return Ok(());
    }
    history
        .record(
            &entry.code,
            &SqlHistoryEntry {
                success: true,
                elapsed_ms: 0,
                ..SqlHistoryEntry::default()
            },
        )
        .map_err(|error| ContractError::new(format!("写历史失败：{error}")))
}

/// 当前项目视野的历史视图（每次调用按进程级"当前项目"重新解析，切项目后自然换库）
fn scope() -> Result<ScopedHistory, shared::error::CoreError> {
    ScopedHistory::open_current()
}

#[cfg(test)]
mod tests {
    use super::{item_from, time_text};
    use chrono::{Duration, TimeZone as _, Utc};
    use engine::persistence::history_store::SqlHistoryRecord;

    fn record(sql: &str) -> SqlHistoryRecord {
        SqlHistoryRecord {
            id: "rec-1".to_string(),
            sql: sql.to_string(),
            conn_id: Some("conn-1".to_string()),
            db_type: Some("mysql".to_string()),
            channel: None,
            sources: None,
            lineage: None,
            driver_id: None,
            executed_at: Utc.with_ymd_and_hms(2026, 9, 17, 6, 0, 0).unwrap(),
            duration_ms: Some(12),
            success: Some(true),
            error_message: None,
            rows_affected: None,
            rows_returned: Some(1204),
            is_favorite: false,
        }
    }

    #[test]
    fn time_text_switches_from_relative_to_a_date() {
        let now = Utc.with_ymd_and_hms(2026, 9, 17, 12, 0, 0).unwrap();
        assert_eq!(time_text(now, now - Duration::seconds(5)), "刚刚");
        assert_eq!(time_text(now, now - Duration::minutes(3)), "3 分钟前");
        assert_eq!(time_text(now, now - Duration::hours(5)), "5 小时前");
        let old = now - Duration::days(3);
        assert_eq!(
            time_text(now, old),
            old.with_timezone(&chrono::Local)
                .format("%m-%d %H:%M")
                .to_string(),
            "一天以上给日期（相对时间在这儿没有信息量）"
        );
        // 时钟回拨：记录比"现在"还新，也不编造相对时间
        assert_eq!(
            time_text(now, now + Duration::minutes(5)),
            (now + Duration::minutes(5))
                .with_timezone(&chrono::Local)
                .format("%m-%d %H:%M")
                .to_string()
        );
    }

    #[test]
    fn a_record_becomes_a_list_item() {
        let now = Utc.with_ymd_and_hms(2026, 9, 17, 6, 0, 30).unwrap();
        let item = item_from(&record("SELECT 1\nFROM t"), now);
        assert_eq!(item.id, "rec-1");
        assert_eq!(item.sql, "SELECT 1\nFROM t", "原文原样留着（重放要用）");
        assert_eq!(item.preview, "SELECT 1 FROM t");
        assert_eq!(item.time_text, "刚刚");
        assert_eq!(item.duration_text, "12 ms");
        assert_eq!(item.rows_text.as_deref(), Some("返回 1,204 行"));
        assert_eq!(item.source_text.as_deref(), Some("MYSQL"));
        assert_eq!(item.conn_id.as_deref(), Some("conn-1"));
        assert!(!item.failed());
    }

    #[test]
    fn a_failed_record_keeps_its_reason() {
        let mut failed = record("SELECT nope");
        failed.success = Some(false);
        failed.error_message = Some("no such column: nope".to_string());
        failed.rows_returned = None;
        let item = item_from(&failed, failed.executed_at);
        assert!(item.failed(), "失败要能被列表标出来");
        assert_eq!(item.error.as_deref(), Some("no such column: nope"));
        assert_eq!(item.rows_text, None);
    }

    /// 驱动实现要能出现在行上、也要能作为筛选键
    #[test]
    fn driver_implementation_reaches_the_list_item() {
        let mut native = record("SELECT 1");
        native.driver_id = Some("mysql_native".to_string());
        let item = item_from(&native, native.executed_at);
        assert_eq!(item.driver_id.as_deref(), Some("mysql_native"));
        assert_eq!(item.driver_text.as_deref(), Some("驱动 mysql_native"));

        // 老记录没有 driver_id：不给驱动文案，也不给筛选键（不编一个出来）
        let mut legacy = record("SELECT 1");
        legacy.driver_id = None;
        let item = item_from(&legacy, legacy.executed_at);
        assert_eq!(item.driver_id, None);
        assert_eq!(item.driver_text, None);
    }
}
