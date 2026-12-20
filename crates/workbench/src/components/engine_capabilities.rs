//! 「能力扩展」独立窗口：DuckDB 引擎扩展的唯一管理面。
//!
//! 落点裁决见 `docs/architecture/plugin/engine-extensions.md` §16（改判 §14）：原来「状态栏 chip
//! → 贴按钮 Popover」「分析引擎浮层页脚 → 跳插件页」两条入口，都在一个小容器里塞了 32 项清单 +
//! 详情 + 策略 + 连接策略——用户 2026-12-18 明确「弹窗太小、看不全」，因此改成**独立窗口**：
//!
//! ```text
//! 标题栏
//! 工具行（过滤 / 搜索 / 刷新）
//! [清单（默认 60%，可拖 40%~78%） | 详情（路径 / 指纹 / 偏差 / 动作）]
//! 状态栏（清单摘要 · 本项目策略摘要 · 用户连接自动加载）
//! ```
//!
//! 为什么和插件管理页那份 `render_extensions_body` 不共用一套行渲染：那一份是**治理视角**
//! （一次把所有能力、策略、连接都摊开），这一份是**选择视角**（先选一项，再看它）。同一份数据、
//! 两种信息密度，硬塞成一套只会让两边都别扭。数据模型仍然只有 `ExtensionBoard` 一份，本窗口
//! **只读**它，动作一律回调 `PluginManagerPanel` 的方法——不复制第二套状态。
//!
//! 单实例：窗口句柄 + 视图弱引用存 `Shared` 的槽位里（调用方持有），再次点入口只激活已有窗口。

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use engine::duckdb::extensions::{
    AbilityPolicyRow, ConnectionPolicyView, ExtensionActivity, ExtensionDrift, ExtensionEntry,
    ExtensionState, recent_activity,
};
use gpui_kit::base::Disableable as _;
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::description_list::DescriptionList;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::resizable::{h_resizable, resizable_panel};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::separator::Separator;
use gpui_kit::component::status_bar::StatusBar;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{ActiveTheme as _, IconName, Root, Sizable as _, Size, Theme, TitleBar};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use shared::i18n::{tr, tr_fmt};

use crate::panels::extensions::{
    ability_of, drift_tone, format_size, source_label, DriftTone,
};
use crate::panels::EngineExtensionSummary;
use crate::panels::PluginManagerPanel;
use crate::ui;

/// 状态栏 chip 的四态文案（纯函数：只有它进单测，render 只负责摆放）。
///
/// 四态见 `docs/architecture/plugin/engine-extensions.md` §14：
/// 没取到 → `能力 ?`；有偏差 → `能力 · N 处偏差`（偏差优先，先看会坏的那几个）；
/// 否则 → `能力 {ready}/{abilities}`。
///
/// 为什么叫「能力」不是「扩展」：`duckdb_extensions()` 会把官方目录 32 项全列出来，
/// 「扩展 5/5」会被误读成「32 个里只装了 5 个」；RDS 真正在乎的是 5 项能力能不能用。
pub(crate) fn chip_text(summary: EngineExtensionSummary) -> String {
    if !summary.probed {
        tr("能力 ?").to_string()
    } else if summary.drift > 0 {
        // 带插值的句子必须走 `tr_fmt`（模板进词表），`format!` 之后再翻译永远查不到表。
        tr_fmt("能力 · {} 处偏差", &[&summary.drift])
    } else {
        tr_fmt("能力 {}/{}", &[&summary.ready, &summary.abilities])
    }
}


/// 窗口初始尺寸：左清单 600 + 右详情 400，够把「路径 + 指纹 + 动作」一行放平。
const WINDOW_WIDTH: f32 = 1000.0;
const WINDOW_HEIGHT: f32 = 620.0;
/// 最小尺寸：再窄左清单就摆不下「名字 + 状态 + 动作」三列。
const WINDOW_MIN_WIDTH: f32 = 860.0;
const WINDOW_MIN_HEIGHT: f32 = 520.0;
/// 左清单默认占宽（用户口径：五分之三），拖动范围 40%~78%。
const LIST_SHARE: f32 = 0.60;
const LIST_SHARE_MIN: f32 = 0.40;
const LIST_SHARE_MAX: f32 = 0.78;
/// 详情栏标签列宽（rem）：`签名指纹` 四个字要放得下。
const DETAIL_LABEL_WIDTH: f32 = 7.5;
/// 搜索框宽度（rem）：够看清 `postgres_scanner`，又不至于把工具行挤走。
const SEARCH_WIDTH: f32 = 15.0;
/// 详情栏的下方动作区高度上限（rem）：确认条出现时不把信息挤没。
const ACTION_AREA_MAX_HEIGHT: f32 = 9.0;
/// 详情里「最近活动」默认展示几条：够看出「刚装的 / 上次校验失败」就停。
const ACTIVITY_ROWS: usize = 6;
/// 「查看全部」一次取多少条（与 `recent_activity` 的上限一致）。
///
/// 刻意用「同一栏展开」而不是分页 / 新窗口：留痕要回答的是「刚刚那次成没成」，
/// 翻页会把这个问题变成一次操作。200 条封顶，再多也不该塞进一条详情栏。
const ACTIVITY_ALL: usize = 200;

/// 窗口槽位：`(窗口句柄, 视图弱引用)`；`None` = 没开过或已关。
pub(crate) type CapabilitiesWindowSlot =
    Rc<RefCell<Option<(AnyWindowHandle, WeakEntity<EngineCapabilitiesWindow>)>>>;

/// 新建一个空槽（`Shared` 初始化处调用）。
pub(crate) fn new_slot() -> CapabilitiesWindowSlot {
    Rc::new(RefCell::new(None))
}

/// 打开（或前置）「能力扩展」窗口。
///
/// 单实例：槽位里有活窗口就只激活、不重开——它承载的是同一份项目策略，开两份会互相看不见
/// 对方的写入结果。
pub(crate) fn open(
    manager: Entity<PluginManagerPanel>,
    slot: &CapabilitiesWindowSlot,
    _window: &mut Window,
    cx: &mut App,
) {
    if let Some((handle, view)) = slot.borrow().clone() {
        let alive = view.upgrade().is_some()
            && handle
                .update(cx, |_, window, _| window.activate_window())
                .is_ok();
        if alive {
            return;
        }
        *slot.borrow_mut() = None;
    }

    let mut options = TitleBar::window_options();
    // 居中 + 显式尺寸：用户对「很小很小的页面」明确不满（§16.1）。
    options.window_bounds = Some(WindowBounds::Windowed(Bounds::centered(
        None,
        size(px(WINDOW_WIDTH), px(WINDOW_HEIGHT)),
        cx,
    )));
    options.window_min_size = Some(size(px(WINDOW_MIN_WIDTH), px(WINDOW_MIN_HEIGHT)));
    if let Some(titlebar) = options.titlebar.as_mut() {
        titlebar.title = Some(gpui_kit::SharedString::from(shared::i18n::tr("引擎能力")));
    }

    let view_slot: Rc<RefCell<Option<Entity<EngineCapabilitiesWindow>>>> =
        Rc::new(RefCell::new(None));
    let view_slot_in = view_slot.clone();
    let open = cx.open_window(options, move |window, cx| {
        let view = cx.new(|cx| EngineCapabilitiesWindow::new(manager.clone(), window, cx));
        // 独立窗口同样是应用窗口：材质跟用户设置走，不开后门。
        settings::SettingsService::apply_window_material(window, cx);
        *view_slot_in.borrow_mut() = Some(view.clone());
        cx.new(|cx| Root::new(view, window, cx))
    });
    let slot_out = slot.clone();
    cx.spawn(async move |_cx| match open.await {
        Ok(handle) => {
            let view = view_slot.borrow_mut().take();
            if let Some(view) = view {
                *slot_out.borrow_mut() = Some((handle.into(), view.downgrade()));
            }
        }
        Err(err) => {
            // 与设置窗 / 解锁窗同口径：开窗失败只记日志（此刻没有可承载通知的窗口）。
            eprintln!("[capabilities] 打开「能力扩展」窗口失败: {err}");
        }
    })
    .detach();
}

/// 清单过滤档（四档＝状态的四种，`全部` 只是不做筛选）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CapFilter {
    All,
    Installed,
    Drift,
    Missing,
}

impl CapFilter {
    const ALL: [CapFilter; 4] = [
        CapFilter::All,
        CapFilter::Installed,
        CapFilter::Drift,
        CapFilter::Missing,
    ];

    fn index(self) -> usize {
        match self {
            CapFilter::All => 0,
            CapFilter::Installed => 1,
            CapFilter::Drift => 2,
            CapFilter::Missing => 3,
        }
    }

    fn from_index(index: usize) -> Self {
        Self::ALL.get(index).copied().unwrap_or(CapFilter::All)
    }

    fn label(self) -> &'static str {
        match self {
            CapFilter::All => tr("全部"),
            CapFilter::Installed => tr("已安装"),
            CapFilter::Drift => tr("有偏差"),
            CapFilter::Missing => tr("未安装"),
        }
    }

    /// 该档的计数（`全部` 不重复算一遍 `entries.len()` 以外的东西）
    fn count(self, entries: &[ExtensionEntry]) -> usize {
        entries.iter().filter(|entry| self.matches(entry)).count()
    }

    fn matches(self, entry: &ExtensionEntry) -> bool {
        match self {
            CapFilter::All => true,
            CapFilter::Installed => entry.state() == ExtensionState::Installed,
            CapFilter::Drift => entry.drift.is_some(),
            CapFilter::Missing => entry.state() == ExtensionState::NotInstalled,
        }
    }
}

/// 四态文案（纯函数：只有它进单测）
fn state_label(state: ExtensionState) -> &'static str {
    match state {
        ExtensionState::BuiltIn => tr("内置"),
        ExtensionState::Installed => tr("已安装"),
        ExtensionState::Drift => tr("有偏差"),
        ExtensionState::NotInstalled => tr("未安装"),
    }
}

/// 留痕动作的中文说法（纯函数）
///
/// 未知动作**原样返回**而不是折成「其它」：这张表将来加动作时，界面至少能看见
/// 动作本名，而不是一排「其它」把差异抹平。
fn activity_action_label(action: &str) -> &str {
    match action {
        "install" => tr("安装"),
        "load" => tr("加载"),
        "verify" => tr("校验"),
        "import" => tr("认领"),
        "remove" => tr("移出"),
        // 只删登记行、不动磁盘：与「移出」必须分开叫，否则用户会以为删了文件
        "forget" => tr("注销登记"),
        "missing" => tr("文件缺失"),
        "policy_on" => tr("项目启用"),
        "policy_off" => tr("项目停用"),
        other => other,
    }
}

/// 留痕时间戳压到 `MM-DD HH:MM`（`YYYY-MM-DD HH:MM:SS` → 去掉年份与秒）
///
/// 详情栏一行只有一条命：19 个字符的时间会把「原因」挤没。跨年场景靠「排序 + 顺序
/// 倒序」仍能判断先后，且完整时间在 `extension_operations` 表里。
fn short_time(at: &str) -> &str {
    if at.len() >= 16 && at.is_char_boundary(16) && at.as_bytes().get(10) == Some(&b' ') {
        &at[5..16]
    } else {
        at
    }
}

/// 截到 `limit` 条，并回答「是否还可能更早的」（取满即可能还有）
///
/// 单独抽出来是为了能断言：`rows.len() == limit` 时按钮必须出现，
/// 否则 6 条恰好是全部也会显示「查看全部」，点下去什么都没变。
fn clip_activity(rows: &mut Vec<ExtensionActivity>, limit: usize) -> bool {
    // 严格大于：调用方多取一条只为回答「还有没有更早的」。用 `>=` 会把「恰好只有 6 条」
    // 也判成「还有」，用户点下去页面一点不变——空按钮比没有按钮更糟。
    let more = rows.len() > limit && limit < ACTIVITY_ALL;
    rows.truncate(limit);
    more
}

/// 是否命中搜索词（名字 + 官方描述 + 能力文案，大小写不敏感）
fn passes(entry: &ExtensionEntry, filter: CapFilter, needle: &str) -> bool {
    if !filter.matches(entry) {
        return false;
    }
    let needle = needle.trim().to_lowercase();
    if needle.is_empty() {
        return true;
    }
    if entry.name.to_lowercase().contains(&needle) {
        return true;
    }
    if let Some(description) = entry.description.as_ref()
        && description.to_lowercase().contains(&needle)
    {
        return true;
    }
    ability_of(&entry.name)
        .map(|ability| ability.label().to_lowercase().contains(&needle))
        .unwrap_or(false)
}

/// 左清单初始宽度（视口的 60%）
fn list_width(viewport_width: Pixels) -> Pixels {
    viewport_width * LIST_SHARE
}

/// 左清单拖动范围（40%~78% 视口宽）
fn list_range(viewport_width: Pixels) -> std::ops::Range<Pixels> {
    (viewport_width * LIST_SHARE_MIN)..(viewport_width * LIST_SHARE_MAX)
}

/// 窗口本体：只做「取数 → 选一项 → 给动作」，写状态全在插件管理页实体上。
pub(crate) struct EngineCapabilitiesWindow {
    manager: Entity<PluginManagerPanel>,
    /// 面板 `cx.notify()` → 本窗口重绘（持有即生效，drop 即退订）
    _observe: Subscription,
    /// 窗口重新激活 → 留痕重读（同上，持有即生效）
    _activation: Subscription,
    query: Entity<InputState>,
    _query_sub: Subscription,
    filter: CapFilter,
    /// 当前选中的扩展名（`None` = 还没选，自动落到清单第一项）
    selected: Option<String>,
    /// 等第二次确认的「移出」目标（窗口自己的确认态，不与插件页的 `pending_discard` 串）
    pending_discard: Option<String>,
    /// 选中扩展的最近活动（`extension_operations` 的投影；和选中项一起换）
    activity: Vec<ExtensionActivity>,
    activity_error: Option<String>,
    activity_busy: bool,
    /// `activity` 属于哪个扩展（`None` = 还没选中，或刚换选中项还没读回来）
    activity_for: Option<String>,
    /// 读到的是清单第几次重读的留痕（`ExtensionBoard::ops_version`）
    activity_ops: u64,
    /// 这一项要读几条（点过「查看全部」后变成 [`ACTIVITY_ALL`]，换选中项就回到默认）
    activity_limit: usize,
    /// `activity` 是按几条读回来的（与 `activity_ops`、`activity_for` 一起做去重键）
    activity_asked: usize,
    /// 取的条数已取满 = 可能还有更早的（决定「查看全部」出不出现）
    activity_more: bool,
}

impl EngineCapabilitiesWindow {
    fn new(
        manager: Entity<PluginManagerPanel>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let query = cx.new(|cx| {
            InputState::new(window, cx).placeholder(tr("搜索扩展名或用途…"))
        });
        let _query_sub = cx.subscribe_in(
            &query,
            window,
            |this, _, event: &InputEvent, _window, cx| {
                if matches!(event, InputEvent::Change) {
                    // 搜索会把当前选中项过滤掉 → 详情落到第一项，留痕要跟上
                    this.sync_activity(cx);
                    cx.notify();
                }
            },
        );
        // 面板每次 `cx.notify()` 都看一眼：清单重读过了就同步留痕（换选中项也走这条路）。
        let _observe = cx.observe(&manager, |this, _, cx| {
            this.sync_activity(cx);
            cx.notify();
        });
        // 窗口重新获得焦点就把清单与留痕一起重读：`duckdb_extensions` / `extension_operations`
        // 都会被别的路径改（引擎运行期建连 LOAD、另一次会话装/校验）。只刷留痕不刷清单会出现
        // 「留痕说刚装上、左栏还写未安装」的自相矛盾——两个面要一起回到同一个瞬间。
        // 重读清单会 +1 `ops_version`，留痕由下面那个 observer 自动跟上。
        let _activation = cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                let manager = this.manager.clone();
                manager.update(cx, |panel, cx| panel.load_extensions(cx));
            }
        });
        // 打开即取数：窗口是管理面，进来不该先看到「没有扩展」。
        manager.update(cx, |panel, cx| panel.load_extensions(cx));
        Self {
            manager,
            _observe,
            _activation,
            query,
            _query_sub,
            filter: CapFilter::All,
            selected: None,
            pending_discard: None,
            activity: Vec::new(),
            activity_error: None,
            activity_busy: false,
            activity_for: None,
            activity_ops: u64::MAX,
            activity_limit: ACTIVITY_ROWS,
            activity_asked: 0,
            activity_more: false,
        }
    }

    /// 把「当前选中项」的留痕读进来（后台读库、回主线程写状态）
    ///
    /// 触发源只有两个，都是事件而不是 render：选中项变了、清单重读过（`ops_version` 变了）。
    /// 每个动作结尾都会 `load_extensions`，所以装 / 移 / 认领 / 策略开关做完这里自动跟上。
    fn sync_activity(&mut self, cx: &mut Context<Self>) {
        // 与 render 的选中判定一字不差：选中的那项被过滤掉了就落到第一项（否则详情和留痕
        // 会一个显示 A、一个读 B）
        let (name, ops) = {
            let panel = self.manager.read(cx);
            let snapshot = Snapshot::read(panel);
            let ops = panel.extension_board().ops_version;
            let needle = self.query.read(cx).value().to_string();
            let visible = snapshot.visible(self.filter, &needle);
            let name = self
                .selected
                .as_ref()
                .filter(|name| visible.iter().any(|entry| &entry.name == *name))
                .cloned()
                .or_else(|| visible.first().map(|entry| entry.name.clone()));
            (name, ops)
        };
        if name != self.activity_for {
            // 换了一项：「查看全部」是那一项的临时展开，不带走
            self.activity_limit = ACTIVITY_ROWS;
            self.activity_more = false;
        }
        if name == self.activity_for
            && ops == self.activity_ops
            && self.activity_limit == self.activity_asked
        {
            return;
        }
        self.activity_for = name.clone();
        self.activity_ops = ops;
        self.activity_asked = self.activity_limit;
        self.activity.clear();
        self.activity_error = None;
        self.activity_more = false;
        let Some(name) = name else {
            self.activity_busy = false;
            return;
        };
        self.activity_busy = true;
        let limit = self.activity_limit;
        // 多要一条只为判断「还有更早的」：`recent_activity` 自己会按 ask 截断，
        // 只要 6 条的话从条数上分不清「刚好 6 条」和「还有第 7 条」。
        let ask = (limit + 1).min(ACTIVITY_ALL);
        cx.spawn(async move |this, cx| {
            let read_name = name.clone();
            let loaded = cx
                .background_executor()
                .spawn(async move { recent_activity(&read_name, ask) })
                .await;
            let _ = this.update(cx, |this, cx| {
                // 期间又换了选中项（或换了条数）：这份结果已经过期，丢掉（否则会串到别项上）
                if this.activity_for.as_deref() != Some(name.as_str())
                    || this.activity_asked != limit
                {
                    return;
                }
                this.activity_busy = false;
                match loaded {
                    Ok(mut rows) => {
                        this.activity_more = clip_activity(&mut rows, limit);
                        this.activity = rows;
                        this.activity_error = None;
                    }
                    Err(error) => {
                        this.activity.clear();
                        this.activity_error = Some(error);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 「查看全部」：把这一项的留痕一次放宽到 [`ACTIVITY_ALL`] 条（同一栏展开，不开新窗）
    fn show_all_activity(&mut self, cx: &mut Context<Self>) {
        if self.activity_limit >= ACTIVITY_ALL {
            return;
        }
        self.activity_limit = ACTIVITY_ALL;
        self.sync_activity(cx);
        cx.notify();
    }
}

/// 一次 render 需要的数据快照。
///
/// 为什么要克隆而不是握着 `Ref`：下面要调 `cx.listener(...)`（`&mut Context`），而握着的
/// `ExtensionBoard` 借用来自 `cx`，两者不能同时活着（E0502）。
struct Snapshot {
    entries: Vec<ExtensionEntry>,
    loading: bool,
    /// 正在装 / 移的扩展名（一次只放行一个）
    busy: Option<String>,
    error: Option<String>,
    notice: Option<(bool, String)>,
    policy: Vec<AbilityPolicyRow>,
    policy_error: Option<String>,
    policy_busy: Option<&'static str>,
    /// 本项目策略文件路径（`<项目>/.RSmeta/duckdb/engine_extensions.policy`；没打开项目为 `None`）
    policy_path: Option<PathBuf>,
    /// 策略写入结果（`true` = 成功）；失败原文要显示，不能吞
    policy_notice: Option<(bool, String)>,
    connection: Option<ConnectionPolicyView>,
    connection_busy: bool,
    connection_error: Option<String>,
    notes: Vec<String>,
}

impl Snapshot {
    fn read(panel: &PluginManagerPanel) -> Self {
        let board = panel.extension_board();
        Self {
            entries: board.inventory.entries.clone(),
            loading: board.loading,
            busy: board.busy.clone(),
            error: board.error.clone(),
            notice: board.notice.clone(),
            policy: board.policy.clone(),
            policy_error: board.policy_error.clone(),
            policy_busy: board.policy_busy,
            // 策略文件路径按「当前项目」现算：板子只记解析结果，不记路径。
            policy_path: shared::duckdb_root::current_project()
                .map(|root| paths::ProjectPaths::new(&root).engine_extensions_policy()),
            policy_notice: board.policy_notice.clone(),
            connection: board.connection.clone(),
            connection_busy: board.connection_busy,
            connection_error: board.connection_error.clone(),
            notes: board.inventory.notes.clone(),
        }
    }

    fn entry(&self, name: &str) -> Option<&ExtensionEntry> {
        self.entries.iter().find(|entry| entry.name == name)
    }

    fn policy_of(&self, extension: &str) -> Option<&AbilityPolicyRow> {
        self.policy
            .iter()
            .find(|row| row.extension == extension)
    }

    /// 当前过滤条件下能看见的清单（render 与留痕取数共用一套判定，两处不许各写一份）
    fn visible(&self, filter: CapFilter, needle: &str) -> Vec<&ExtensionEntry> {
        self.entries
            .iter()
            .filter(|entry| passes(entry, filter, needle))
            .collect()
    }

    /// 本项目允许了几项能力（状态栏左半句）
    fn allowed_abilities(&self) -> (usize, usize) {
        (
            self.policy.iter().filter(|row| row.allowed).count(),
            self.policy.len(),
        )
    }
}

impl Render for EngineCapabilitiesWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let snapshot = Snapshot::read(self.manager.read(cx));
        let needle = self.query.read(cx).value().to_string();

        // 选中项：用户点过就用它，没有（或那一项被过滤掉了）就落到可见清单第一项。
        let visible: Vec<&ExtensionEntry> = snapshot.visible(self.filter, &needle);
        let selected_name = self
            .selected
            .as_ref()
            .filter(|name| visible.iter().any(|entry| &entry.name == *name))
            .cloned()
            .or_else(|| visible.first().map(|entry| entry.name.clone()));

        let header = TitleBar::new().child(
            div()
                .h_flex()
                .items_center()
                .gap_2()
                .px_3()
                .child(div().text_sm().child(tr("能力扩展")))
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.colors.muted_foreground)
                        .child(tr("DuckDB 引擎扩展 · 官方目录")),
                ),
        );

        // 工具行：四档过滤 + 搜索 + 刷新
        let mut tabs = TabBar::new("capabilities-filter")
            .segmented()
            .selected_index(self.filter.index())
            .on_click(cx.listener(|this, index: &usize, _window, cx| {
                this.filter = CapFilter::from_index(*index);
                // 过滤会把选中项筛出去 → 详情落到第一项，留痕要跟上
                this.sync_activity(cx);
                cx.notify();
            }));
        for filter in CapFilter::ALL {
            let count = filter.count(&snapshot.entries);
            tabs = tabs.child(Tab::new().label(SharedString::from(format!(
                "{} {count}",
                filter.label()
            ))));
        }
        let refresh_manager = self.manager.clone();
        let toolbar = div()
            .h_flex()
            .items_center()
            .gap_2()
            .px_3()
            .py_2()
            .border_b(ui::HAIRLINE)
            .border_color(theme.colors.border)
            .child(tabs)
            .child(div().flex_1())
            .child(
                div()
                    .w(rems(SEARCH_WIDTH))
                    .child(Input::new(&self.query)),
            )
            .child(
                Button::new("capabilities-refresh")
                    .ghost()
                    .icon(IconName::RefreshCw)
                    .with_size(Size::XSmall)
                    .tooltip(tr("重新读一遍扩展清单与策略"))
                    .on_click(move |_, _, app| {
                        refresh_manager.update(app, |panel, cx| panel.load_extensions(cx));
                    }),
            );

        // 左清单：一行一项（名字 / 状态 / 来源），点一行换右边详情。
        let mut list = div()
            .id("capabilities-list")
            .size_full()
            .overflow_y_scrollbar()
            .v_flex()
            .py_1();
        if snapshot.entries.is_empty() && snapshot.loading {
            list = list.child(
                div()
                    .px_3()
                    .py_2()
                    .text_xs()
                    .text_color(theme.colors.muted_foreground)
                    .child(tr("读取扩展清单…")),
            );
        } else if visible.is_empty() {
            list = list.child(
                div()
                    .px_3()
                    .py_2()
                    .text_xs()
                    .text_color(theme.colors.muted_foreground)
                    .child(tr("没有匹配的扩展")),
            );
        }
        for entry in &visible {
            let is_selected = selected_name.as_deref() == Some(entry.name.as_str());
            list = list.child(self.render_list_row(entry, is_selected, &theme, cx));
        }

        // 右详情：信息 + 动作。
        let detail = match selected_name
            .as_deref()
            .and_then(|name| snapshot.entry(name).map(|entry| (name, entry)))
        {
            Some((name, entry)) => self.render_detail(name, entry, &snapshot, &theme, cx),
            None => div()
                .size_full()
                .p_4()
                .text_xs()
                .text_color(theme.colors.muted_foreground)
                .child(tr("左侧选一项，查看它在这台机器与本项目里的真实状态。"))
                .into_any_element(),
        };

        let viewport_width = window.viewport_size().width;
        let body = div().flex_1().min_h_0().child(
            h_resizable("capabilities-split")
                .child(
                    resizable_panel()
                        .size(list_width(viewport_width))
                        .size_range(list_range(viewport_width))
                        .child(list),
                )
                .child(resizable_panel().child(detail)),
        );

        // ③ 项目策略层（用户点名的第三行）：只解释这份策略从哪来、解析成什么，
        // 逐项开关留在 ② 的详情里，这里不重复放一排开关（§16.2）。
        let policy_band = self.render_policy_band(&snapshot, &theme);

        // 状态栏：清单摘要（左） / 用户连接开关（右）
        let mut status = StatusBar::new()
            .left(
                div()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .child(tr_fmt(
                        "本机已装 {} / 目录 {} 项",
                        &[
                            &snapshot.entries.iter().filter(|e| e.is_installed()).count(),
                            &snapshot.entries.len(),
                        ],
                    ))
                    .when(snapshot.loading, |this| {
                        this.child(
                            div()
                                .text_color(theme.colors.muted_foreground)
                                .child(tr("读取中…")),
                        )
                    }),
            )
            .right(self.render_connection_switch(&snapshot, &theme, cx));
        if snapshot.error.is_some() || snapshot.connection_error.is_some() {
            status = status.right(
                div()
                    .text_color(theme.colors.danger)
                    .child(tr("有读取失败的项目（见详情）")),
            );
        }

        div()
            .size_full()
            .v_flex()
            .bg(theme.colors.background)
            .text_color(theme.colors.foreground)
            .child(header)
            .child(toolbar)
            .when_some(snapshot.error.clone(), |this, error| {
                this.child(
                    div()
                        .px_3()
                        .py_2()
                        .text_xs()
                        .text_color(theme.colors.danger)
                        .child(SharedString::from(error)),
                )
            })
            .when_some(snapshot.notice.clone(), |this, (ok, text)| {
                this.child(
                    div()
                        .px_3()
                        .py_2()
                        .text_xs()
                        .text_color(if ok {
                            theme.colors.success
                        } else {
                            theme.colors.danger
                        })
                        .child(SharedString::from(text)),
                )
            })
            .child(body)
            .children(snapshot.notes.iter().map(|note| {
                div()
                    .px_3()
                    .py_1()
                    .text_xs()
                    .text_color(theme.colors.warning)
                    .child(SharedString::from(note.clone()))
            }))
            .child(policy_band)
            .child(status)
    }
}

impl EngineCapabilitiesWindow {
    /// 清单一行：名字 + 状态 + 来源（`来源` 只在不是官方时显示，避免每行同质）
    fn render_list_row(
        &self,
        entry: &ExtensionEntry,
        selected: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let state = entry.state();
        let tone = match state {
            ExtensionState::Drift => theme.colors.danger,
            ExtensionState::Installed | ExtensionState::BuiltIn => theme.colors.success,
            ExtensionState::NotInstalled => theme.colors.muted_foreground,
        };
        let name = entry.name.clone();
        let mut row = div()
            .id(SharedString::from(format!("cap-row-{}", entry.name)))
            .h_flex()
            .items_center()
            .gap_2()
            .px_3()
            .py_1()
            .cursor_pointer()
            .hover(|this| this.bg(theme.colors.secondary))
            .when(selected, |this| this.bg(theme.colors.secondary))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_ellipsis()
                    .child(SharedString::from(entry.name.clone())),
            )
            .when(entry.source != "official" && !entry.built_in, |this| {
                this.child(
                    div()
                        .flex_none()
                        .text_xs()
                        .text_color(theme.colors.muted_foreground)
                        .child(SharedString::from(source_label(&entry.source))),
                )
            })
            .child(
                div()
                    .flex_none()
                    .w(rems(4.5))
                    .text_right()
                    .text_xs()
                    .text_color(tone)
                    .child(state_label(state)),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.selected = Some(name.clone());
                // 换选中项要把上一项的确认态丢掉：确认条只对当前这一项有意义。
                this.pending_discard = None;
                // 留痕跟着选中项走（首次点开也在这里取，不等清单重读）
                this.sync_activity(cx);
                cx.notify();
            }));
        // 偏差一句话只在选中的那一行提示（每行都挂 tooltip 会把列表变成噪声）
        if selected
            && let Some(drift) = entry.drift.as_ref()
        {
            row = row.child(
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(tone)
                    .child(SharedString::from(drift.label())),
            );
        }
        row.into_any_element()
    }

    /// 右详情：名称 / 状态 / 事实清单 / 偏差 / 动作 / 确认条
    fn render_detail(
        &self,
        name: &str,
        entry: &ExtensionEntry,
        snapshot: &Snapshot,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let ability = ability_of(name);
        let policy = ability.and_then(|ability| snapshot.policy_of(ability.extension()));

        let mut facts = DescriptionList::vertical()
            .label_width(rems(DETAIL_LABEL_WIDTH))
            .bordered(false);
        facts = facts.item(tr("状态"), state_label(entry.state()), 1);
        if let Some(description) = entry.description.clone() {
            facts = facts.item(tr("用途"), description, 1);
        }
        facts = facts.item(tr("来源"), source_label(&entry.source).to_string(), 1);
        facts = facts.item(tr("内核版本"), entry.kernel_version.clone(), 1);
        facts = facts.item(tr("平台"), entry.platform.clone(), 1);
        if let Some(version) = entry.extension_version.clone() {
            facts = facts.item(tr("扩展版本"), version, 1);
        }
        if let Some(mode) = entry.install_mode.clone() {
            facts = facts.item(tr("安装方式"), mode, 1);
        }
        if let Some(from) = entry.installed_from.clone() {
            facts = facts.item(tr("安装来源"), from, 1);
        }
        facts = facts.item(tr("大小"), format_size(entry.size_bytes), 1);
        facts = facts.item(
            tr("路径"),
            entry
                .install_path
                .clone()
                .unwrap_or_else(|| "—".to_string()),
            1,
        );
        // `sha256` 与「签名公钥指纹」不是一回事：前者是这份字节，后者是签名者身份。
        if let Some(sha256) = entry.sha256.clone() {
            facts = facts.item(tr("文件校验和"), sha256, 1);
        }
        if let Some(fingerprint) = entry.signature_key_fingerprint.clone() {
            facts = facts.item(tr("签名公钥指纹"), fingerprint, 1);
        }

        let mut info = div().v_flex().gap_2().child(facts);
        if let Some(drift) = entry.drift.as_ref() {
            let tone = match drift_tone(drift) {
                DriftTone::Danger => theme.colors.danger,
                DriftTone::Warning => theme.colors.warning,
            };
            info = info.child(
                div()
                    .text_xs()
                    .text_color(tone)
                    .child(SharedString::from(drift.label())),
            );
        }
        if let Some(error) = entry.last_error.clone() {
            info = info.child(
                div()
                    .text_xs()
                    .text_color(theme.colors.danger)
                    .child(SharedString::from(error)),
            );
        }
        if let Some(error) = snapshot.policy_error.clone() {
            info = info.child(
                div()
                    .text_xs()
                    .text_color(theme.colors.danger)
                    .child(SharedString::from(error)),
            );
        }

        // ④ 留痕：这张表（`extension_operations`）一直有数据，但此前没有任何界面读它。
        // 只读最近几条——回答说「刚刚这次装/移/校验成了没、为什么失败」。
        if self.activity_for.as_deref() == Some(name) {
            info = info
                .child(Separator::horizontal())
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.colors.muted_foreground)
                        .child(tr("最近活动")),
                );
            if self.activity_busy {
                info = info.child(
                    div()
                        .text_xs()
                        .text_color(theme.colors.muted_foreground)
                        .child(tr("读取留痕…")),
                );
            } else if let Some(error) = self.activity_error.clone() {
                info = info.child(
                    div()
                        .text_xs()
                        .text_color(theme.colors.danger)
                        .child(SharedString::from(error)),
                );
            } else if self.activity.is_empty() {
                info = info.child(
                    div()
                        .text_xs()
                        .text_color(theme.colors.muted_foreground)
                        .child(tr("还没有留痕（安装 / 建连加载 / 校验 / 认领 / 移出 / 项目开关都会记一行）")),
                );
            } else {
                for row in &self.activity {
                    let result_tone = if row.is_failure() {
                        theme.colors.danger
                    } else {
                        theme.colors.muted_foreground
                    };
                    info = info.child(
                        div()
                            .h_flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .flex_none()
                                    .w(rems(5.5))
                                    .text_xs()
                                    .text_color(theme.colors.muted_foreground)
                                    .child(SharedString::from(short_time(&row.at).to_string())),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .w(rems(3.5))
                                    .text_xs()
                                    .child(SharedString::from(
                                        activity_action_label(&row.action).to_string(),
                                    )),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .w(rems(2.0))
                                    .text_xs()
                                    .text_color(result_tone)
                                    .child(if row.is_failure() {
                                        tr("失败")
                                    } else {
                                        tr("成功")
                                    }),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_ellipsis()
                                    .text_xs()
                                    .text_color(result_tone)
                                    .child(SharedString::from(
                                        row.reason
                                            .clone()
                                            .unwrap_or_else(|| row.actor.clone()),
                                    )),
                            ),
                    );
                }
                // 取满 6 条才提示「还有更早的」：恰好 6 条时不摆一个点下去没变化的按钮
                if self.activity_more {
                    info = info.child(
                        Button::new("capabilities-activity-all")
                            .ghost()
                            .label(SharedString::from(tr_fmt(
                                "查看全部（最近 {} 条）",
                                &[&ACTIVITY_ALL.to_string()],
                            )))
                            .with_size(Size::XSmall)
                            .on_click(cx.listener(|this, _, _, cx| this.show_all_activity(cx))),
                    );
                }
            }
        }

        // 动作行（钉在详情底部，和上面的事实区各滚各的）
        let mut actions = div().h_flex().flex_wrap().items_center().gap_2();
        let mut has_actions = false;
        let busy = snapshot.loading || snapshot.busy.as_deref() == Some(name);
        if let Some(ability) = ability {
            has_actions = true;
            let ext = ability.extension();
            let label = if entry.is_installed() {
                tr("重新安装")
            } else {
                tr("安装")
            };
            let reinstall = entry.is_installed();
            let install_manager = self.manager.clone();
            actions = actions.child(
                Button::new("capabilities-install")
                    .primary()
                    .label(SharedString::from(label))
                    .with_size(Size::XSmall)
                    .disabled(entry.built_in || busy)
                    .tooltip(tr("从 DuckDB 官方扩展仓库装到本项目的扩展目录"))
                    .on_click(move |_, _, app| {
                        install_manager.update(app, |panel, cx| {
                            panel.install_ability(ext, reinstall, cx)
                        });
                    }),
            );
        }
        // 校验：重算这份文件的指纹并与登记值比对（不联网）。只对「已登记且在盘上」开放——
        // 没登记的该走认领，文件不在的没东西可算（engine 侧会拒，这里先把不可点的先灰掉）。
        if entry.registered {
            has_actions = true;
            let verify_name = entry.name.clone();
            let verify_manager = self.manager.clone();
            actions = actions.child(
                Button::new("capabilities-verify")
                    .label(SharedString::from(tr("校验")))
                    .with_size(Size::XSmall)
                    .disabled(busy || !entry.on_disk)
                    .tooltip(if entry.on_disk {
                        tr("重算文件指纹并与登记值比对（不联网）；变更会记进留痕")
                    } else {
                        tr("文件不在磁盘上，没有可校验的内容")
                    })
                    .on_click(move |_, _, app| {
                        verify_manager.update(app, |panel, cx| {
                            panel.verify_extension(verify_name.clone(), cx)
                        });
                    }),
            );
        }
        // 注销登记：只对「登记在册、文件已经不在磁盘」开放。它是这一行的唯一出口——
        // 不能装（非能力项过不了策略门）、不能校验（没文件）、不能移出（on_disk = false）、
        // 不能认领（偏差种类不符）。删的是那行登记，磁盘一点都不动。
        if matches!(entry.drift, Some(ExtensionDrift::RegisteredMissingOnDisk)) {
            has_actions = true;
            let forget_manager = self.manager.clone();
            let forget_name = entry.name.clone();
            actions = actions.child(
                Button::new("capabilities-forget")
                    .ghost()
                    .label(SharedString::from(tr("注销登记")))
                    .with_size(Size::XSmall)
                    .disabled(busy)
                    .tooltip(tr(
                        "这条登记指向的文件已不在磁盘：只删这条登记，不动磁盘上的任何文件；下次安装或建连加载会重新登记",
                    ))
                    .on_click(move |_, _, app| {
                        forget_manager.update(app, |panel, cx| {
                            panel.forget_extension(forget_name.clone(), cx)
                        });
                    }),
            );
        }
        if matches!(entry.drift, Some(ExtensionDrift::UnregisteredOnDisk)) {
            has_actions = true;
            let adopt_manager = self.manager.clone();
            let adopt_name = entry.name.clone();
            actions = actions.child(
                Button::new("capabilities-adopt")
                    .label(SharedString::from(tr("登记为已装")))
                    .with_size(Size::XSmall)
                    .disabled(busy)
                    .tooltip(tr("把磁盘上这个文件登记进清单，来源记「本地文件」"))
                    .on_click(move |_, _, app| {
                        adopt_manager.update(app, |panel, cx| {
                            panel.adopt_extension(adopt_name.clone(), cx)
                        });
                    }),
            );
        }
        if entry.on_disk && !entry.built_in {
            has_actions = true;
            let discard_name = entry.name.clone();
            actions = actions.child(
                Button::new("capabilities-discard")
                    .danger()
                    .label(SharedString::from(tr("移出")))
                    .with_size(Size::XSmall)
                    .disabled(busy)
                    .tooltip(tr("删除扩展目录里的这个文件（要二次确认）"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        // 第一次点只亮确认条，**不动文件**（§14.4 四要素先说清）。
                        this.pending_discard = Some(discard_name.clone());
                        cx.notify();
                    })),
            );
        }
        if let Some(policy) = policy {
            has_actions = true;
            let ext = policy.extension;
            let allowed = policy.allowed;
            let policy_busy = snapshot.policy_busy == Some(ext);
            let switch = Switch::new(SharedString::from("capability-apply-project"))
                .checked(allowed)
                .with_size(Size::XSmall)
                .disabled(policy_busy);
            let switch = if policy_busy {
                switch
            } else {
                let manager = self.manager.clone();
                switch.on_click(move |on, _, app| {
                    let wanted = *on;
                    manager.update(app, |panel, cx| panel.set_ability(ext, wanted, cx));
                })
            };
            actions = actions.child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.colors.muted_foreground)
                            .child(tr("应用与项目")),
                    )
                    .child(switch),
            );
        }
        // 移出确认条：四要素（路径 / 不可逆 / 失效时机 / 恢复代价）一次说清（§14.4）
        let mut confirm: Option<AnyElement> = None;
        if self.pending_discard.as_deref() == Some(name) {
            let path = entry
                .install_path
                .clone()
                .unwrap_or_else(|| tr("（清单里没有记路径）").to_string());
            let confirm_name = entry.name.clone();
            confirm = Some(
                div()
                    .v_flex()
                    .gap_1()
                    .p_2()
                    .border_1()
                    .border_color(theme.colors.danger)
                    .rounded_md()
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.colors.danger)
                            .child(tr_fmt("确认移出 {}？", &[&name])),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.colors.muted_foreground)
                            .child(tr_fmt("① 删除的文件：{}", &[&path])),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.colors.muted_foreground)
                            .child(tr("② 不可逆：文件直接删除，不进回收站")),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.colors.muted_foreground)
                            .child(tr("③ 失效时机：已在跑的连接不受影响，下一次 LOAD 或建连才失效")),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.colors.muted_foreground)
                            .child(tr("④ 恢复代价：要重新从官方仓库下载并登记指纹")),
                    )
                    .child(
                        div()
                            .h_flex()
                            .gap_2()
                            .child(
                                Button::new("capabilities-discard-confirm")
                                    .danger()
                                    .label(SharedString::from(tr("确认移出")))
                                    .with_size(Size::XSmall)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.pending_discard = None;
                                        let manager = this.manager.clone();
                                        let name = confirm_name.clone();
                                        manager.update(cx, |panel, cx| {
                                            panel.confirm_discard(name, cx)
                                        });
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("capabilities-discard-cancel")
                                    .ghost()
                                    .label(SharedString::from(tr("取消")))
                                    .with_size(Size::XSmall)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.pending_discard = None;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .into_any_element(),
            );
        }

        // 底部动作区：动作行 + 确认条。钉在详情底部，超过 9rem 自己滚——
        // 不能把整块信息一起塞进这条 144px 的滚动条里（否则 620px 高的窗口里
        // 事实清单只剩一条缝可见）。
        let has_footer = has_actions || confirm.is_some();
        let footer = div()
            .v_flex()
            .gap_2()
            .when_some(confirm, |this, confirm| this.child(confirm))
            .when(has_actions, |this| this.child(actions));

        div()
            .id("capabilities-detail")
            .size_full()
            .v_flex()
            .gap_2()
            .p_3()
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .child(div().text_sm().child(SharedString::from(name.to_string())))
                    .when_some(ability, |this, ability| {
                        this.child(
                            div()
                                .text_xs()
                                .text_color(theme.colors.muted_foreground)
                                .child(SharedString::from(ability.label())),
                        )
                    }),
            )
            .child(Separator::horizontal())
            // 事实区：占满剩余高度，自己滚（12 行信息放不进一条缝）
            .child(
                div()
                    .id("capabilities-detail-facts")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .child(info),
            )
            .when(has_footer, |this| {
                this.child(
                    div()
                        .id("capabilities-detail-actions")
                        .flex_none()
                        .max_h(rems(ACTION_AREA_MAX_HEIGHT))
                        .overflow_y_scrollbar()
                        .child(footer),
                )
            })
            .into_any_element()
    }

    /// ③ 项目策略层：解释这份策略从哪来、解析成什么。
    ///
    /// 只读——逐项开关在 ② 的详情里（同一件事只留一个操作面）。这里回答三个问题：
    /// 允许了几项、文件在哪、最近一次写入是成了还是失败了。
    fn render_policy_band(&self, snapshot: &Snapshot, theme: &Theme) -> AnyElement {
        let (allowed, abilities) = snapshot.allowed_abilities();
        let mut band = div()
            .h_flex()
            .items_center()
            .gap_2()
            .px_3()
            .py_1()
            .border_t(ui::HAIRLINE)
            .border_color(theme.colors.border)
            .child(div().text_xs().child(tr("项目策略")))
            .child(
                div()
                    .text_xs()
                    .text_color(theme.colors.muted_foreground)
                    .child(tr_fmt("本项目允许 {}/{}", &[&allowed, &abilities])),
            );
        band = match snapshot.policy_path.as_ref() {
            Some(path) => band.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_xs()
                    .text_ellipsis()
                    .text_color(theme.colors.muted_foreground)
                    .child(tr_fmt("策略文件：{}", &[&path.display().to_string()])),
            ),
            None => band.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_xs()
                    .text_ellipsis()
                    .text_color(theme.colors.muted_foreground)
                    .child(tr("没有打开项目：项目策略跟着项目走")),
            ),
        };
        // 读取失败与写入失败都要露出来：读失败时清单按「全禁」显示，不说清会像功能坏了。
        if let Some(error) = snapshot.policy_error.clone() {
            band = band.child(
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(theme.colors.danger)
                    .child(SharedString::from(error)),
            );
        } else if let Some((ok, text)) = snapshot.policy_notice.clone() {
            band = band.child(
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(if ok {
                        theme.colors.success
                    } else {
                        theme.colors.danger
                    })
                    .child(SharedString::from(text)),
            );
        }
        band.into_any_element()
    }

    /// 状态栏右端：用户连接「建连时自动加载扩展」开关（说明收进 tooltip，不占版面）
    fn render_connection_switch(
        &self,
        snapshot: &Snapshot,
        theme: &Theme,
        _cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(view) = snapshot.connection.as_ref() else {
            let text = snapshot
                .connection_error
                .clone()
                .unwrap_or_else(|| tr("没有打开项目：连接侧策略属于项目").to_string());
            return div()
                .text_xs()
                .text_color(if snapshot.connection_error.is_some() {
                    theme.colors.danger
                } else {
                    theme.colors.muted_foreground
                })
                .child(SharedString::from(text))
                .into_any_element();
        };
        let busy = snapshot.connection_busy;
        let switch = Switch::new(SharedString::from("capabilities-connection-auto-load"))
            .checked(view.auto_load)
            .with_size(Size::XSmall)
            .disabled(busy);
        let switch = if busy {
            switch
        } else {
            let manager = self.manager.clone();
            switch.on_click(move |on, _, app| {
                let wanted = *on;
                manager.update(app, |panel, cx| panel.set_connection_auto_load(wanted, cx));
            })
        };
        let state_text = if busy {
            tr("写入中…")
        } else if view.auto_load {
            tr("用户连接：已开启")
        } else {
            tr("用户连接：已关闭")
        };
        let tooltip: SharedString = format!(
            "{}\n{}",
            tr("建连时自动加载扩展：只加载本项目白名单内、且指纹已登记的扩展。"),
            tr_fmt(
                "白名单：{}",
                &[&if view.allow.is_empty() {
                    tr("（空）").to_string()
                } else {
                    view.allow.join("、")
                }]
            )
        )
        .into();
        div()
            .h_flex()
            .items_center()
            .gap_1()
            .child(
                div()
                    .text_xs()
                    .text_color(if view.auto_load {
                        theme.colors.success
                    } else {
                        theme.colors.muted_foreground
                    })
                    .child(state_text),
            )
            .child(switch.tooltip(tooltip))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    // 不用 `use super::*`：外层把 `gpui_kit::*` 引进来了，其中也有一个 `test`
    // 属性宏，glob 过来会把标准 `#[test]` 遮住。
    use super::{
        ACTIVITY_ALL, ACTIVITY_ROWS, CapFilter, activity_action_label, chip_text, clip_activity,
        list_range, list_width, passes, short_time, state_label,
    };
    use crate::panels::EngineExtensionSummary;
    use engine::duckdb::extensions::{ExtensionActivity, ExtensionEntry, ExtensionState};
    use gpui_kit::px;
    use shared::i18n::{tr, tr_fmt};

    fn summary(
        abilities: usize,
        ready: usize,
        drift: usize,
        probed: bool,
    ) -> EngineExtensionSummary {
        EngineExtensionSummary {
            abilities,
            ready,
            drift,
            probed,
        }
    }

    #[test]
    fn chip_shows_question_mark_when_not_probed() {
        // 取数失败 / 还没跑：不能显示 0/5，那是在假装「一个都没装」。
        assert_eq!(chip_text(summary(5, 0, 0, false)), tr("能力 ?"));
    }

    #[test]
    fn chip_puts_drift_before_ready_count() {
        // 有偏差时先看会坏的那几个：即使 5 个都装着，也不能只显示 5/5
        assert_eq!(
            chip_text(summary(5, 5, 2, true)),
            tr_fmt("能力 · {} 处偏差", &[&2])
        );
    }

    #[test]
    fn chip_shows_counts_when_clean() {
        assert_eq!(
            chip_text(summary(5, 5, 0, true)),
            tr_fmt("能力 {}/{}", &[&5, &5])
        );
        assert_eq!(
            chip_text(summary(5, 4, 0, true)),
            tr_fmt("能力 {}/{}", &[&4, &5])
        );
    }

    fn entry(name: &str, reported: bool, built_in: bool) -> ExtensionEntry {
        ExtensionEntry {
            name: name.to_string(),
            description: Some("联邦扫描".to_string()),
            kernel_version: "v2.0.1".to_string(),
            platform: "windows_amd64".to_string(),
            source: "official".to_string(),
            install_path: Some("(BUILT-IN)".to_string()),
            size_bytes: Some(1024),
            sha256: None,
            registered: reported,
            reported,
            on_disk: reported,
            built_in,
            install_mode: None,
            installed_from: None,
            extension_version: None,
            signature_key_fingerprint: None,
            drift: None,
            last_error: None,
        }
    }

    #[test]
    fn filters_follow_the_four_states() {
        let installed = entry("httpfs", true, false);
        let built_in = entry("json", true, true);
        let missing = entry("postgres_scanner", false, false);
        let entries = vec![installed, built_in, missing];

        assert_eq!(CapFilter::All.count(&entries), 3);
        // 内置不算「已安装」档：它没有文件可重装，混在一起会误导
        assert_eq!(CapFilter::Installed.count(&entries), 1);
        assert_eq!(CapFilter::Drift.count(&entries), 0);
        assert_eq!(CapFilter::Missing.count(&entries), 1);
    }

    #[test]
    fn search_hits_name_and_ignores_case() {
        let mut item = entry("postgres_scanner", false, false);
        item.description = Some("PostgreSQL 联邦扫描".to_string());
        assert!(passes(&item, CapFilter::All, "POSTGRES"));
        assert!(passes(&item, CapFilter::All, "联邦"));
        assert!(!passes(&item, CapFilter::All, "mysql"));
        // 空白搜索词 = 不筛
        assert!(passes(&item, CapFilter::All, "   "));
        // 过滤档与搜索词是「与」关系
        assert!(!passes(&item, CapFilter::Installed, ""));
    }

    #[test]
    fn list_starts_at_sixty_percent_and_drags_within_bounds() {
        let viewport = px(1000.0);
        assert_eq!(f32::from(list_width(viewport)), 600.0);
        let range = list_range(viewport);
        assert_eq!(f32::from(range.start), 400.0);
        assert_eq!(f32::from(range.end), 780.0);
    }

    #[test]
    fn state_labels_are_translated() {
        // 期望值同样走 `tr`：`LOCALE` 是进程级全局，切到英文时字面量会偶发红。
        assert_eq!(state_label(ExtensionState::BuiltIn), tr("内置"));
        assert_eq!(state_label(ExtensionState::Installed), tr("已安装"));
        assert_eq!(state_label(ExtensionState::Drift), tr("有偏差"));
        assert_eq!(state_label(ExtensionState::NotInstalled), tr("未安装"));
    }

    #[test]
    fn activity_actions_have_readable_labels() {
        // 期望值走 `tr`：切英文时字面量会偶发红（同 state_label）
        assert_eq!(activity_action_label("install"), tr("安装"));
        assert_eq!(activity_action_label("load"), tr("加载"));
        assert_eq!(activity_action_label("verify"), tr("校验"));
        assert_eq!(activity_action_label("import"), tr("认领"));
        assert_eq!(activity_action_label("remove"), tr("移出"));
        assert_eq!(activity_action_label("policy_on"), tr("项目启用"));
        assert_eq!(activity_action_label("policy_off"), tr("项目停用"));
        // 未知动作原样露出：折成「其它」会把将来新增的动作抹平
        assert_eq!(activity_action_label("compact"), "compact");
    }

    #[test]
    fn activity_time_drops_year_and_seconds_but_stays_readable() {
        assert_eq!(short_time("2026-12-19 03:04:05"), "12-19 03:04");
        // 不是落库形状（手写 / 测试夹具）就原样返回，不截出半个字符
        assert_eq!(short_time("2026-12-19T03:04:05Z"), "2026-12-19T03:04:05Z");
        assert_eq!(short_time(""), "");
        assert_eq!(short_time("12-19"), "12-19");
    }

    fn activity_row(at: &str) -> ExtensionActivity {
        ExtensionActivity {
            at: at.to_string(),
            action: "install".to_string(),
            actor: "ui".to_string(),
            result: "ok".to_string(),
            reason: None,
        }
    }

    /// 「查看全部」只在「取满」时出现：恰好 6 条是全部时不该摆一个点下去没变化的按钮
    #[test]
    fn activity_more_only_when_there_is_one_more_row() {
        // 恰好一页：**不提示**。多取的那一条才是「还有更早的」的证据，
        // 用条数等于上限来判断会造出一个点下去没变化的按钮。
        let mut exact = (0..ACTIVITY_ROWS)
            .map(|index| activity_row(&format!("{index:02}")))
            .collect::<Vec<_>>();
        assert!(
            !clip_activity(&mut exact, ACTIVITY_ROWS),
            "正好取满一页不等于还有更早的"
        );
        assert_eq!(exact.len(), ACTIVITY_ROWS);

        let mut short = vec![activity_row("00"), activity_row("01")];
        assert!(!clip_activity(&mut short, ACTIVITY_ROWS), "没取满就是全部");
        assert_eq!(short.len(), 2);

        let mut extra = (0..ACTIVITY_ROWS + 1)
            .map(|index| activity_row(&format!("{index:02}")))
            .collect::<Vec<_>>();
        assert!(clip_activity(&mut extra, ACTIVITY_ROWS), "多出一条才提示");
        assert_eq!(extra.len(), ACTIVITY_ROWS, "多取的要多截掉");

        // 已经全量了就不再提示（`clip_activity` 只在 limit < ACTIVITY_ALL 时认「还有」）
        let mut all = (0..ACTIVITY_ALL)
            .map(|index| activity_row(&format!("{index:03}")))
            .collect::<Vec<_>>();
        assert!(!clip_activity(&mut all, ACTIVITY_ALL));
        assert_eq!(all.len(), ACTIVITY_ALL);
    }
}
