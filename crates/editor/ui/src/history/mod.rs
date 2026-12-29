// 责任: 右 Dock 历史面板的**状态与行为**——筛选条件、分页、勾选、收藏、删除、清空、重放、版本轮询。
//
// 边界（M7 F-8）：
//   - 数据只经 `editor_model::contract::svc::HistoryPort`（页面形状与文案口径在
//     `editor_model::history`，本层不拼字符串、不改口径）；
//   - 读盘只发生在**事件路径**（构造时首载、筛选变化、加载更多、删除后重载、轮询 tick）；
//     `render` 纯读 `self`，不碰端口（gpui-kit-dev「状态与副作用」）；
//   - 时区相关的相对时间由宿主算好（`HistoryItem::time_text` 是成品文案），本层只画；
//   - 重放只交 `(sql, 当时的连接 id)`——"怎么开文档"是宿主的事，本层不碰编辑器；
//   - 颜色全部取主题（门禁 ④），控件全部用 `gpui_kit::component`（禁手搓按钮行 / 空态）。
//
// 版本号：执行路径写完历史后 `editor_model::history::bump()`，本面板每秒读一次
// `revision()`（O(1)），变了才回到第一页重载——既不每帧读盘，也不会永远看不到新记录。

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use editor_model::contract::svc::HistoryPort;
use editor_model::history::{EXEC_HISTORY_PAGE_SIZE, HistoryItem, HistoryQuery, revision};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::*;

mod render;

/// 轮询节拍（只在版本变化时读盘）
pub const PUMP_INTERVAL_MS: u64 = 1000;

/// 面板内边距（与 `workbench_shell::ui::PANEL_PADDING` 同值，rem 倍率）
pub const PANEL_PADDING: f32 = 0.5;

/// 重放口：把一条历史开进编辑器（`(sql, 当时的连接 id)`；`None` = 跟随当前连接）
///
/// 只传两个字符串：宿主据此打开一份查询文档，编辑器侧不需要知道"历史项"长什么样。
pub type HistoryReplay = Rc<dyn Fn(&str, Option<&str>, &mut App)>;

/// 右 Dock 的历史面板
pub struct HistoryPanel {
    items: Vec<HistoryItem>,
    /// 加载失败的原因（显示在列表位置，不是一句"无数据"）
    error: Option<String>,
    /// 当前关键词（空 = 全部）
    keyword: String,
    /// 成败筛选（`None` = 全部；`Some(true)` = 成功；`Some(false)` = 失败）
    filter_success: Option<bool>,
    /// 库类型筛选（`None` = 全部）
    filter_db_type: Option<String>,
    /// 驱动实现筛选（`None` = 全部）
    filter_driver_id: Option<String>,
    /// 只看收藏（服务端口径：收藏行可能不在已载页里，不能在面板端过滤）
    filter_favorite: bool,
    /// 已加载到第几条（「加载更多」从此处继续）
    offset: usize,
    /// 上一页是否满页（满页 = 还有更多可加载）
    has_more: bool,
    /// 勾选的记录 id（批量删除用）
    selected: HashSet<String>,
    query: Entity<InputState>,
    port: Arc<dyn HistoryPort>,
    replay: Option<HistoryReplay>,
    /// 已经加载到哪个版本（面板据此决定要不要重新读盘）
    loaded_revision: u64,
    /// 已加载过一次（首次加载失败也要说原因，别假装"暂无历史"）
    loaded_once: bool,
    _query_sub: Subscription,
    _pump: RefCell<Option<Task<()>>>,
}

impl HistoryPanel {
    /// 建面板：首帧即读一页（构造发生在事件路径：用户点开历史 tab）
    pub fn new(port: Arc<dyn HistoryPort>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let query = cx.new(|cx| {
            let mut state = InputState::new(window, cx);
            state.set_placeholder("搜索历史…", window, cx);
            state
        });
        let sub = cx.subscribe_in(&query, window, |this, state, event: &InputEvent, _, cx| {
            if matches!(event, InputEvent::Change) {
                this.set_keyword(state.read(cx).value().to_string(), cx);
            }
        });

        let mut panel = Self {
            items: Vec::new(),
            error: None,
            keyword: String::new(),
            filter_success: None,
            filter_db_type: None,
            filter_driver_id: None,
            filter_favorite: false,
            offset: 0,
            has_more: false,
            selected: HashSet::new(),
            query,
            port,
            replay: None,
            loaded_revision: u64::MAX,
            loaded_once: false,
            _query_sub: sub,
            _pump: RefCell::new(None),
        };
        panel.reload(cx);
        panel.ensure_pump(cx);
        panel
    }

    /// 注入重放口（宿主调用；未注入时点条目会明确报"未接入"）
    pub fn with_replay(mut self, replay: HistoryReplay) -> Self {
        self.replay = Some(replay);
        self
    }

    /// 换一个重放口（宿主装配后才拿到时补装；不通知重绘——重放口不参与渲染）
    pub fn set_replay(&mut self, replay: HistoryReplay) {
        self.replay = Some(replay);
    }

    // ===== 筛选（变化即回到第一页） =====

    /// 设置关键词（搜索框变化时走这里；也是测试入口）
    pub fn set_keyword(&mut self, keyword: String, cx: &mut Context<Self>) {
        if self.keyword == keyword {
            return;
        }
        self.keyword = keyword;
        self.reset_paging(cx);
    }

    /// 设置成败筛选（全部 / 成功 / 失败）
    pub fn set_success_filter(&mut self, success: Option<bool>, cx: &mut Context<Self>) {
        if self.filter_success == success {
            return;
        }
        self.filter_success = success;
        self.reset_paging(cx);
    }

    /// 设置库类型筛选（`None` = 全部）
    pub fn set_db_filter(&mut self, db_type: Option<String>, cx: &mut Context<Self>) {
        if self.filter_db_type == db_type {
            return;
        }
        self.filter_db_type = db_type;
        self.reset_paging(cx);
    }

    /// 设置驱动实现筛选（`None` = 全部）
    pub fn set_driver_filter(&mut self, driver_id: Option<String>, cx: &mut Context<Self>) {
        if self.filter_driver_id == driver_id {
            return;
        }
        self.filter_driver_id = driver_id;
        self.reset_paging(cx);
    }

    /// 「只看收藏」开关（变化即回到第一页）
    pub fn set_favorites_only(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.filter_favorite == on {
            return;
        }
        self.filter_favorite = on;
        self.reset_paging(cx);
    }

    /// 条件变了：回到第一页并清空选择（列表整体已不是旧内容），再重载
    fn reset_paging(&mut self, cx: &mut Context<Self>) {
        self.offset = 0;
        self.selected.clear();
        self.reload(cx);
    }

    /// 当前可选的驱动实现（取自已载入的行）
    ///
    /// 历史是分页读取的，候选只能来自"已经看到的记录"——这比硬编码一份驱动清单诚实：
    /// 插件驱动是用户自己装的，谁也不知道装了哪些。
    pub fn driver_candidates(&self) -> Vec<String> {
        let mut ids: Vec<String> = self
            .items
            .iter()
            .filter_map(|item| item.driver_id.clone())
            .collect();
        ids.sort();
        ids.dedup();
        ids
    }

    // ===== 选择 / 删除 / 清空 =====

    /// 勾选 / 取消一条（批量删除的选择集）
    pub fn toggle_select(&mut self, id: String, cx: &mut Context<Self>) {
        if !self.selected.remove(&id) {
            self.selected.insert(id);
        }
        cx.notify();
    }

    /// 当前已勾选条数（「删除选中 (N)」按钮的 N）
    pub fn selected_count(&self) -> usize {
        self.selected.len()
    }

    /// 删除选中的全部（逐条走端口；删完回到第一页）
    ///
    /// 删除顺序按列表里的排列，不按 `HashSet` 的迭代顺序：`HashSet` 的哈希种子每进程
    /// 不同，同一个勾选集合两次运行会给出不同次序（全量测试里就翻过一次红）。远端按
    /// 顺序落删除时，用户看到的撤销次序不该随运行而变。翻页前勾上、此刻已滚出列表的
    /// 项排在最后补上，避免漏删。
    pub fn remove_selected(&mut self, cx: &mut Context<Self>) {
        if self.selected.is_empty() {
            return;
        }
        let mut ids: Vec<String> = self
            .items
            .iter()
            .filter(|item| self.selected.contains(&item.id))
            .map(|item| item.id.clone())
            .collect();
        for id in self.selected.iter() {
            if !ids.contains(id) {
                ids.push(id.clone());
            }
        }
        for id in ids {
            if let Err(error) = self.port.remove(&id) {
                self.error = Some(error.to_string());
            }
        }
        self.selected.clear();
        self.offset = 0;
        self.reload(cx);
    }

    /// 删除一条（删完就地重载，列表与文件一致）
    pub fn remove_at(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(id) = self.items.get(index).map(|item| item.id.clone()) else {
            return;
        };
        match self.port.remove(&id) {
            Ok(()) => self.reload(cx),
            Err(error) => {
                self.error = Some(error.to_string());
                cx.notify();
            }
        }
    }

    /// 清空全部（用户已经点过一次确认，这里不再问第二遍）
    pub fn clear_all(&mut self, cx: &mut Context<Self>) {
        match self.port.clear() {
            Ok(()) => self.reload(cx),
            Err(error) => {
                self.error = Some(error.to_string());
                cx.notify();
            }
        }
    }

    /// 收藏 / 取消收藏一条（事件路径：走端口写；成功后**就地**改这一行）
    ///
    /// 就地改而不是 `reload`：收藏不改排序、不改列表成员（除非正开着「只看收藏」），
    /// 重载会把「加载更多」的翻页进度和勾选集一起清掉。开着「只看收藏」时收藏态变化
    /// 会改变成员集合，那种情况才回到第一页重读。
    pub fn toggle_favorite(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some((id, on)) = self
            .items
            .get(index)
            .map(|item| (item.id.clone(), !item.is_favorite))
        else {
            return;
        };
        match self.port.set_favorite(&id, on) {
            Ok(()) => {
                self.error = None;
                if self.filter_favorite {
                    // 成员集合变了（收藏态就是筛选条件），只能回第一页重读
                    self.reset_paging(cx);
                } else if let Some(item) = self.items.get_mut(index) {
                    item.is_favorite = on;
                    cx.notify();
                }
            }
            Err(error) => {
                self.error = Some(error.to_string());
                cx.notify();
            }
        }
    }

    // ===== 分页 =====

    /// 「加载更多」：从当前 offset 继续取下一页，满页则还有更多
    pub fn load_more(&mut self, cx: &mut Context<Self>) {
        let query = self.query();
        match self.port.page(
            &query,
            EXEC_HISTORY_PAGE_SIZE,
            self.offset + EXEC_HISTORY_PAGE_SIZE,
        ) {
            Ok(items) => {
                self.has_more = items.len() == EXEC_HISTORY_PAGE_SIZE;
                self.offset += EXEC_HISTORY_PAGE_SIZE;
                self.items.extend(items);
                self.error = None;
            }
            Err(error) => {
                self.error = Some(error.to_string());
            }
        }
        cx.notify();
    }

    /// 重新加载（**事件路径**：会读盘）
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        let query = self.query();
        let result = self.port.page(&query, EXEC_HISTORY_PAGE_SIZE, self.offset);
        self.loaded_revision = revision();
        self.loaded_once = true;
        match result {
            Ok(items) => {
                self.has_more = items.len() == EXEC_HISTORY_PAGE_SIZE;
                self.items = items;
                self.error = None;
            }
            Err(error) => {
                self.items.clear();
                self.has_more = false;
                self.error = Some(error.to_string());
            }
        }
        cx.notify();
    }

    /// 当前筛选条件（关键词 + 库类型 + 驱动实现 + 成败 + 收藏 → 面板端查询条件）
    fn query(&self) -> HistoryQuery {
        HistoryQuery {
            keyword: (!self.keyword.trim().is_empty()).then(|| self.keyword.trim().to_string()),
            db_type: self.filter_db_type.clone(),
            driver_id: self.filter_driver_id.clone(),
            success: self.filter_success,
            favorites_only: self.filter_favorite,
        }
    }

    /// 版本变了就重新加载（轮询泵调用；版本没变什么都不做）
    ///
    /// 执行路径写进新记录后版本变化：回到第一页并清空选择（列表整体已不是旧内容）。
    fn refresh_if_stale(&mut self, cx: &mut Context<Self>) {
        if self.loaded_revision != revision() {
            self.offset = 0;
            self.selected.clear();
            self.reload(cx);
        }
    }

    /// 起轮询泵（构造时一次；面板还活着就一直转）
    fn ensure_pump(&self, cx: &mut Context<Self>) {
        let weak = cx.entity().downgrade();
        let executor = cx.background_executor().clone();
        let task = cx.spawn(async move |_this, cx| {
            loop {
                executor
                    .timer(Duration::from_millis(PUMP_INTERVAL_MS))
                    .await;
                let alive = weak
                    .update(cx, |this, cx| this.refresh_if_stale(cx))
                    .is_ok();
                if !alive {
                    return;
                }
            }
        });
        *self._pump.borrow_mut() = Some(task);
    }

    // ===== 重放 =====

    /// 重放：把这一条送进编辑器（端口未注入时说明原因，不静默）
    pub fn replay_at(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(item) = self.items.get(index) else {
            return;
        };
        let (sql, conn) = (item.sql.clone(), item.conn_id.clone());
        match self.replay.clone() {
            Some(replay) => replay(&sql, conn.as_deref(), cx),
            None => {
                self.error = Some("历史未接入编辑器（宿主未注入重放端口）".to_string());
                cx.notify();
            }
        }
    }

    // ===== 渲染读取口（render 只读这些） =====

    pub(crate) fn items(&self) -> &[HistoryItem] {
        &self.items
    }

    pub(crate) fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub(crate) fn success_filter(&self) -> Option<bool> {
        self.filter_success
    }

    pub(crate) fn db_filter(&self) -> Option<&str> {
        self.filter_db_type.as_deref()
    }

    pub(crate) fn driver_filter(&self) -> Option<&str> {
        self.filter_driver_id.as_deref()
    }

    /// 「只看收藏」开关态（渲染侧据此画 toggled）
    pub(crate) fn favorites_only(&self) -> bool {
        self.filter_favorite
    }

    pub(crate) fn has_more(&self) -> bool {
        self.has_more
    }

    pub(crate) fn is_selected(&self, id: &str) -> bool {
        self.selected.contains(id)
    }

    pub(crate) fn query_input(&self) -> &Entity<InputState> {
        &self.query
    }

    /// 空态文案：搜索无结果 / 加载失败 / 真没有历史，三者说三句不同的话
    pub fn empty_text(&self) -> String {
        if let Some(error) = &self.error {
            return error.clone();
        }
        if !self.loaded_once {
            return "正在读取历史…".to_string();
        }
        if !self.keyword.trim().is_empty() {
            return format!("没有匹配「{}」的历史", self.keyword.trim());
        }
        "暂无历史记录——执行过的 SQL 会出现在这里".to_string()
    }

    // ===== 测试访问器 =====

    pub fn items_for_test(&self) -> Vec<HistoryItem> {
        self.items.clone()
    }

    pub fn error_for_test(&self) -> Option<String> {
        self.error.clone()
    }

    pub fn item_count_for_test(&self) -> usize {
        self.items.len()
    }

    pub fn has_more_for_test(&self) -> bool {
        self.has_more
    }

    /// 轮询泵的一次 tick（测试直接驱动，不等 1 s 定时器）
    pub fn poll_for_test(&mut self, cx: &mut Context<Self>) {
        self.refresh_if_stale(cx);
    }
}

impl Render for HistoryPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        render::panel(self, window, cx)
    }
}
