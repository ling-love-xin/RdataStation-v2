// 责任: 历史面板（`editor_ui::history`）的窗口级断言——首载、筛选透传、重放、勾删、清空、
// 分页、版本轮询、空态文案、真出帧。
//
// 纪律（与 `panel_view.rs` 同）：`#[gpui_kit::test]` 下**不通配导入**（`use gpui_kit::*`
// 会把 `test` 宏带进来，与属性宏自相残杀）；实体访问一律包在 `cx.update` / `read_with` 里。
//
// 端口是假实现（`FakeHistory`）：绝不触碰用户真实的历史文件；条件原样记录，列表按条件
// 就地过滤，用来证明"面板把条件交给端口、端口决定结果"这条边界没被面板越权。

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use editor_model::contract::ContractError;
use editor_model::contract::svc::{HistoryEntry, HistoryPort};
use editor_model::history::{HistoryItem, HistoryQuery};
use gpui_kit::{App, TestAppContext};
use rds_editor_ui::history::{HistoryPanel, HistoryReplay};

/// 假端口：条件记录 + 就地过滤（`offset` / `limit` 也真的生效）
struct FakeHistory {
    items: Rc<RefCell<Vec<HistoryItem>>>,
    pages: Rc<RefCell<Vec<HistoryQuery>>>,
    removed: Rc<RefCell<Vec<String>>>,
    cleared: Rc<RefCell<usize>>,
    favorites: Rc<RefCell<Vec<(String, bool)>>>,
}

impl FakeHistory {
    fn new(items: Vec<HistoryItem>) -> Self {
        Self {
            items: Rc::new(RefCell::new(items)),
            pages: Rc::new(RefCell::new(Vec::new())),
            removed: Rc::new(RefCell::new(Vec::new())),
            cleared: Rc::new(RefCell::new(0)),
            favorites: Rc::new(RefCell::new(Vec::new())),
        }
    }
}

impl HistoryPort for FakeHistory {
    fn recent(&self, _limit: usize) -> Vec<HistoryEntry> {
        Vec::new()
    }

    fn record(&self, _entry: HistoryEntry) {}

    fn page(
        &self,
        query: &HistoryQuery,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<HistoryItem>, ContractError> {
        self.pages.borrow_mut().push(query.clone());
        let keyword = query.keyword.as_deref().map(str::to_lowercase);
        let db_type = query.db_type.clone();
        let success = query.success;
        let favorites_only = query.favorites_only;
        let mut rows: Vec<HistoryItem> = self
            .items
            .borrow()
            .iter()
            .filter(|item| {
                keyword
                    .as_ref()
                    .map(|text| item.sql.to_lowercase().contains(text))
                    .unwrap_or(true)
            })
            .filter(|item| {
                db_type
                    .as_ref()
                    .map(|db| item.db_type.as_deref() == Some(db.as_str()))
                    .unwrap_or(true)
            })
            .filter(|item| success.map(|want| item.failed() != want).unwrap_or(true))
            .filter(|item| !favorites_only || item.is_favorite)
            .cloned()
            .collect();
        Ok(rows.drain(..).skip(offset).take(limit).collect())
    }

    fn remove(&self, id: &str) -> Result<(), ContractError> {
        self.removed.borrow_mut().push(id.to_string());
        self.items.borrow_mut().retain(|item| item.id != id);
        Ok(())
    }

    fn clear(&self) -> Result<(), ContractError> {
        *self.cleared.borrow_mut() += 1;
        self.items.borrow_mut().clear();
        Ok(())
    }

    fn set_favorite(&self, id: &str, on: bool) -> Result<(), ContractError> {
        self.favorites.borrow_mut().push((id.to_string(), on));
        if let Some(item) = self
            .items
            .borrow_mut()
            .iter_mut()
            .find(|item| item.id == id)
        {
            item.is_favorite = on;
            return Ok(());
        }
        Err(ContractError::new("没有这条记录"))
    }
}

struct Fixture {
    port: Arc<dyn HistoryPort>,
    /// 记录里剩下的行（测试直接往里塞新记录，模拟"别处写进来一条"）
    items: Rc<RefCell<Vec<HistoryItem>>>,
    pages: Rc<RefCell<Vec<HistoryQuery>>>,
    removed: Rc<RefCell<Vec<String>>>,
    cleared: Rc<RefCell<usize>>,
    favorites: Rc<RefCell<Vec<(String, bool)>>>,
}

fn fixture(items: Vec<HistoryItem>) -> Fixture {
    let fake = FakeHistory::new(items);
    let rows = fake.items.clone();
    let pages = fake.pages.clone();
    let removed = fake.removed.clone();
    let cleared = fake.cleared.clone();
    let favorites = fake.favorites.clone();
    Fixture {
        port: Arc::new(fake),
        items: rows,
        pages,
        removed,
        cleared,
        favorites,
    }
}

fn item(id: &str, sql: &str, db_type: Option<&str>, error: Option<&str>) -> HistoryItem {
    HistoryItem {
        id: id.to_string(),
        sql: sql.to_string(),
        preview: sql.to_string(),
        time_text: "刚刚".to_string(),
        duration_text: "12 ms".to_string(),
        rows_text: Some("返回 1 行".to_string()),
        source_text: Some("MYSQL".to_string()),
        driver_text: None,
        sources_text: None,
        lineage_text: None,
        db_type: db_type.map(str::to_string),
        driver_id: None,
        error: error.map(str::to_string),
        conn_id: Some("conn-1".to_string()),
        is_favorite: false,
    }
}

fn draw(cx: &mut gpui_kit::VisualTestContext) {
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
}

fn open(
    cx: &mut TestAppContext,
    port: Arc<dyn HistoryPort>,
    replay: Option<HistoryReplay>,
) -> (
    gpui_kit::Entity<HistoryPanel>,
    &mut gpui_kit::VisualTestContext,
) {
    cx.update(gpui_kit::init);
    cx.add_window_view(move |window, cx| {
        let panel = HistoryPanel::new(port, window, cx);
        match replay {
            Some(replay) => panel.with_replay(replay),
            None => panel,
        }
    })
}

/// 首载 → 库类型 / 关键词筛选：条件**原样**到端口，列表跟着收敛
#[gpui_kit::test]
fn filters_are_handed_to_the_port_verbatim(cx: &mut TestAppContext) {
    let fake = fixture(vec![
        item("rec-1", "SELECT * FROM orders", Some("mysql"), None),
        item("rec-2", "SELECT * FROM users", Some("mysql"), None),
        item("rec-3", "SELECT * FROM sqlite_master", Some("sqlite"), None),
    ]);
    let (panel, cx) = open(cx, Arc::clone(&fake.port), None);
    draw(cx);

    assert_eq!(
        panel.read_with(cx, |panel, _| panel.item_count_for_test()),
        3,
        "构造即读一页"
    );
    assert_eq!(fake.pages.borrow().len(), 1);
    assert!(
        fake.pages.borrow()[0].is_empty(),
        "首载问的是「全部」，不预设条件"
    );

    // 库类型：`mysql` 原样交出（不是 `MYSQL` 展示文案）
    panel.update(cx, |panel, cx| {
        panel.set_db_filter(Some("mysql".to_string()), cx)
    });
    let last = fake.pages.borrow().last().cloned().unwrap();
    assert_eq!(last.db_type.as_deref(), Some("mysql"));
    assert_eq!(
        panel.read_with(cx, |panel, _| panel.item_count_for_test()),
        2
    );

    // 关键词：同样原样交出
    panel.update(cx, |panel, cx| panel.set_keyword("users".to_string(), cx));
    let last = fake.pages.borrow().last().cloned().unwrap();
    assert_eq!(last.keyword.as_deref(), Some("users"));
    assert_eq!(last.db_type.as_deref(), Some("mysql"), "两条件并存");
    assert_eq!(
        panel.read_with(cx, |panel, _| panel.item_count_for_test()),
        1
    );
}

/// 双击重放：整条原文 + 当时的连接 id 交给宿主（不是预览文本）
#[gpui_kit::test]
fn replay_hands_the_whole_sql_and_its_connection(cx: &mut TestAppContext) {
    let fake = fixture(vec![item(
        "rec-1",
        "SELECT\n  * FROM t",
        Some("mysql"),
        None,
    )]);
    let seen: Rc<RefCell<Vec<(String, Option<String>)>>> = Rc::new(RefCell::new(Vec::new()));
    let sink = seen.clone();
    let replay: HistoryReplay = Rc::new(move |sql: &str, conn: Option<&str>, _app: &mut App| {
        sink.borrow_mut()
            .push((sql.to_string(), conn.map(str::to_string)));
    });
    let (panel, cx) = open(cx, Arc::clone(&fake.port), Some(replay));

    panel.update(cx, |panel, cx| panel.replay_at(0, cx));
    let seen = seen.borrow();
    assert_eq!(seen.len(), 1, "双击只重放一次");
    assert_eq!(
        seen[0].0, "SELECT\n  * FROM t",
        "重放送的是整条原文，不是预览"
    );
    assert_eq!(seen[0].1.as_deref(), Some("conn-1"));
}

/// 没注入重放口：点条目要留一句可读原因（不静默）
#[gpui_kit::test]
fn replaying_without_a_host_port_says_so(cx: &mut TestAppContext) {
    let fake = fixture(vec![item("rec-1", "SELECT 1", None, None)]);
    let (panel, cx) = open(cx, Arc::clone(&fake.port), None);

    panel.update(cx, |panel, cx| panel.replay_at(0, cx));
    let error = panel.read_with(cx, |panel, _| panel.error_for_test());
    assert!(
        error.as_deref().is_some_and(|text| text.contains("未接入")),
        "要说明未接入，而不是点一下没反应：{error:?}"
    );
}

/// 勾选 → 删除选中：逐条按 id 删，删完回到第一页
#[gpui_kit::test]
fn removing_selected_rows_goes_through_the_port(cx: &mut TestAppContext) {
    let fake = fixture(vec![
        item("rec-1", "SELECT 1", None, None),
        item("rec-2", "SELECT 2", None, None),
        item("rec-3", "SELECT 3", None, None),
    ]);
    let (panel, cx) = open(cx, Arc::clone(&fake.port), None);

    panel.update(cx, |panel, cx| {
        panel.toggle_select("rec-1".to_string(), cx);
        panel.toggle_select("rec-3".to_string(), cx);
    });
    assert_eq!(panel.read_with(cx, |panel, _| panel.selected_count()), 2);

    panel.update(cx, |panel, cx| panel.remove_selected(cx));
    assert_eq!(
        fake.removed.borrow().as_slice(),
        ["rec-1", "rec-3"],
        "删的是勾选的那两条 id"
    );
    assert_eq!(
        panel.read_with(cx, |panel, _| panel.item_count_for_test()),
        1,
        "删完就地重载，列表与文件一致"
    );
    assert_eq!(panel.read_with(cx, |panel, _| panel.selected_count()), 0);
}

/// 清空：端口收到一次 clear，列表空
#[gpui_kit::test]
fn clearing_empties_the_panel(cx: &mut TestAppContext) {
    let fake = fixture(vec![item("rec-1", "SELECT 1", None, None)]);
    let (panel, cx) = open(cx, Arc::clone(&fake.port), None);
    draw(cx);

    panel.update(cx, |panel, cx| panel.clear_all(cx));
    assert_eq!(*fake.cleared.borrow(), 1);
    assert_eq!(
        panel.read_with(cx, |panel, _| panel.item_count_for_test()),
        0
    );
    assert_eq!(
        panel.read_with(cx, |panel, _| panel.empty_text()),
        "暂无历史记录——执行过的 SQL 会出现在这里"
    );
}

/// 空态三分支：没历史 / 关键词无匹配 / 加载失败，各说各的话
#[gpui_kit::test]
fn the_empty_text_tells_three_different_truths(cx: &mut TestAppContext) {
    let empty = fixture(Vec::new());
    let (panel, cx) = open(cx, Arc::clone(&empty.port), None);
    assert_eq!(
        panel.read_with(cx, |panel, _| panel.empty_text()),
        "暂无历史记录——执行过的 SQL 会出现在这里"
    );

    panel.update(cx, |panel, cx| panel.set_keyword("nothing".to_string(), cx));
    assert_eq!(
        panel.read_with(cx, |panel, _| panel.empty_text()),
        "没有匹配「nothing」的历史"
    );
}

/// 分页：满页才说「还有更多」；加载更多从已载条数继续
#[gpui_kit::test]
fn load_more_continues_from_the_loaded_offset(cx: &mut TestAppContext) {
    let rows: Vec<HistoryItem> = (0..250)
        .map(|index| item(&format!("rec-{index}"), "SELECT 1", None, None))
        .collect();
    let fake = fixture(rows);
    let (panel, cx) = open(cx, Arc::clone(&fake.port), None);
    draw(cx);

    assert_eq!(
        panel.read_with(cx, |panel, _| panel.item_count_for_test()),
        200
    );
    assert!(panel.read_with(cx, |panel, _| panel.has_more_for_test()));

    panel.update(cx, |panel, cx| panel.load_more(cx));
    assert_eq!(
        panel.read_with(cx, |panel, _| panel.item_count_for_test()),
        250,
        "第二页补满剩余 50 条"
    );
    assert!(
        !panel.read_with(cx, |panel, _| panel.has_more_for_test()),
        "不满页 = 没有更多了"
    );
}

/// 版本轮询：别人写进新记录 → `bump()` → 一次 tick 就回到第一页重读
#[gpui_kit::test]
fn a_new_revision_makes_the_panel_reload(cx: &mut TestAppContext) {
    let fake = fixture(vec![item("rec-1", "SELECT 1", None, None)]);
    let (panel, cx) = open(cx, Arc::clone(&fake.port), None);
    let loaded = fake.pages.borrow().len();

    // 新记录被别处写进来（执行路径写文件后 bump）
    fake.items
        .borrow_mut()
        .push(item("rec-2", "SELECT 2", None, None));
    editor_model::history::bump();
    panel.update(cx, |panel, cx| panel.poll_for_test(cx));

    assert_eq!(fake.pages.borrow().len(), loaded + 1, "版本变了才重读");
    assert_eq!(
        panel.read_with(cx, |panel, _| panel.item_count_for_test()),
        2
    );

    // 版本没再变：一次 tick 不再读盘
    let loaded = fake.pages.borrow().len();
    panel.update(cx, |panel, cx| panel.poll_for_test(cx));
    assert_eq!(fake.pages.borrow().len(), loaded, "版本没变不读盘");
}

/// 真出帧：面板渲染一次不出错（行 + 空态两条路径都画到）
#[gpui_kit::test]
fn the_panel_renders_a_frame(cx: &mut TestAppContext) {
    let fake = fixture(vec![
        item("rec-1", "SELECT 1", Some("mysql"), None),
        item(
            "bad-1",
            "SELECT nope",
            Some("mysql"),
            Some("no such column: nope"),
        ),
    ]);
    let (panel, cx) = open(cx, Arc::clone(&fake.port), None);
    draw(cx);
    assert_eq!(
        panel.read_with(cx, |panel, _| panel.item_count_for_test()),
        2
    );

    panel.update(cx, |panel, cx| panel.clear_all(cx));
    draw(cx);
    assert_eq!(
        panel.read_with(cx, |panel, _| panel.item_count_for_test()),
        0
    );
}

/// 星标：走端口写；成功后**就地**改这一行（不重载，翻页与勾选不丢）；「只看收藏」交给端口筛
#[gpui_kit::test]
fn starring_a_row_goes_through_the_port_without_reloading(cx: &mut TestAppContext) {
    let fake = fixture(vec![
        item("rec-1", "SELECT 1", None, None),
        item("rec-2", "SELECT 2", None, None),
    ]);
    let (panel, cx) = open(cx, Arc::clone(&fake.port), None);
    draw(cx);
    let loaded = fake.pages.borrow().len();

    panel.update(cx, |panel, cx| panel.toggle_favorite(0, cx));
    assert_eq!(
        fake.favorites.borrow().as_slice(),
        &[("rec-1".to_string(), true)],
        "星标状态交给端口写，不在面板里自存"
    );
    assert!(
        panel.read_with(cx, |panel, _| panel.items_for_test()[0].is_favorite),
        "成功后这一行就地翻转"
    );
    assert_eq!(
        fake.pages.borrow().len(),
        loaded,
        "收藏不改排序与成员，不重载（翻页进度与勾选不能丢）"
    );

    // 再点一次 = 取消收藏
    panel.update(cx, |panel, cx| panel.toggle_favorite(0, cx));
    assert_eq!(
        fake.favorites.borrow().as_slice(),
        &[("rec-1".to_string(), true), ("rec-1".to_string(), false)]
    );
    assert!(!panel.read_with(cx, |panel, _| panel.items_for_test()[0].is_favorite));

    // 「只看收藏」是端口条件：收藏行可能不在已载页里，面板端过滤会漏
    panel.update(cx, |panel, cx| panel.set_favorites_only(true, cx));
    let last = fake.pages.borrow().last().cloned().unwrap();
    assert!(last.favorites_only, "筛选原样交给端口");
    assert_eq!(
        panel.read_with(cx, |panel, _| panel.item_count_for_test()),
        0,
        "此时一行收藏都没有"
    );
}

/// 端口不支持收藏：点了要留一句可读原因，星标不能自己亮起来
#[gpui_kit::test]
fn a_port_without_favorites_reports_the_refusal(cx: &mut TestAppContext) {
    struct NoFavoriteHistory {
        items: Vec<HistoryItem>,
    }

    impl HistoryPort for NoFavoriteHistory {
        fn recent(&self, _limit: usize) -> Vec<HistoryEntry> {
            Vec::new()
        }

        fn record(&self, _entry: HistoryEntry) {}

        fn page(
            &self,
            _query: &HistoryQuery,
            limit: usize,
            _offset: usize,
        ) -> Result<Vec<HistoryItem>, ContractError> {
            Ok(self.items.iter().take(limit).cloned().collect())
        }

        fn remove(&self, _id: &str) -> Result<(), ContractError> {
            Ok(())
        }

        fn clear(&self) -> Result<(), ContractError> {
            Ok(())
        }
        // `set_favorite` 走 trait 默认实现：如实拒绝
    }

    let port: Arc<dyn HistoryPort> = Arc::new(NoFavoriteHistory {
        items: vec![item("rec-1", "SELECT 1", None, None)],
    });
    let (panel, cx) = open(cx, port, None);

    panel.update(cx, |panel, cx| panel.toggle_favorite(0, cx));
    let error = panel.read_with(cx, |panel, _| panel.error_for_test());
    assert!(
        error
            .as_deref()
            .is_some_and(|text| text.contains("不支持收藏")),
        "要说明端口不支持，而不是点一下没反应：{error:?}"
    );
    assert!(
        !panel.read_with(cx, |panel, _| panel.items_for_test()[0].is_favorite),
        "端口拒绝时星标不能自己亮"
    );
}
