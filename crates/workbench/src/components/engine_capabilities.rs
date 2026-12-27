//! 「能力扩展」独立窗口：DuckDB 引擎扩展的唯一管理面。
//!
//! 落点裁决见 `docs/architecture/plugin/engine-extensions.md` §16（改判 §14）：原来「状态栏 chip
//! → 贴按钮 Popover」「分析引擎浮层页脚 → 跳插件页」两条入口，都在一个小容器里塞了 32 项清单 +
//! 详情 + 策略 + 连接策略——用户 2026-12-18 明确「弹窗太小、看不全」，因此改成**独立窗口**：
//!
//! ```text
//! 标题栏
//! 工具行（来源 Tab / 过滤 / 搜索 / 刷新）
//! [左栏：清单（默认 46%，可拖 36%~62%）+ 选中项操作条（文件动作 / 策略开关 / 卸载确认）+ 项目策略 |
//!  右栏：只读详情（概览 / 文件与校验 / 最近活动，空值折叠）]
//! 状态栏（清单摘要 · 用户连接自动加载）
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
    ConnectionPolicyView, ExtensionAbility, ExtensionActivity, ExtensionDrift, ExtensionEntry,
    ExtensionState, recent_activity,
};
use gpui_kit::base::Disableable as _;
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::description_list::DescriptionList;
use gpui_kit::component::group_box::{GroupBox, GroupBoxVariants as _};
use gpui_kit::component::input::{
    Input, InputEvent, InputState, Textarea, TextareaState,
};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::resizable::{h_resizable, resizable_panel};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::status_bar::StatusBar;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::tag::Tag;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Root, Sizable as _, Size, Theme};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use shared::i18n::{tr, tr_fmt};
use workbench_shell::window_title::WindowTitleBar;

use crate::panels::extensions::{
    ability_of, drift_tone, format_size, source_label, DriftTone,
};
use crate::panels::EngineExtensionSummary;
use crate::panels::PluginManagerPanel;
use crate::panels::Shared;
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


/// 窗口标题：任务栏（HWND 名）与窗口内标题**共用这一个 key**，见
/// `workbench_shell::window_title`。改名时只改这里。
const TITLE: &str = "能力扩展";

/// 窗口初始尺寸：左栏（清单 + 选中项操作 + 项目策略）与右栏纯详情都要放得下。
const WINDOW_WIDTH: f32 = 1120.0;
const WINDOW_HEIGHT: f32 = 740.0;
/// 最小尺寸：再窄左栏的「清单 + 操作条 + 策略」会互相挤压。
const WINDOW_MIN_WIDTH: f32 = 920.0;
const WINDOW_MIN_HEIGHT: f32 = 600.0;
/// 左清单默认占宽（2026-12-26 布局改版：操作与策略收进左栏，清单让到约 46%），拖动范围 36%~62%。
const LIST_SHARE: f32 = 0.46;
const LIST_SHARE_MIN: f32 = 0.36;
const LIST_SHARE_MAX: f32 = 0.62;
/// 详情栏标签列宽（rem）：`签名公钥指纹` 六个字要放得下。
const DETAIL_LABEL_WIDTH: f32 = 7.5;
/// 搜索框宽度（rem）：够看清 `postgres_scanner`，又不至于把工具行挤走。
const SEARCH_WIDTH: f32 = 15.0;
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
    shared: Shared,
    main_window: AnyWindowHandle,
    slot: &CapabilitiesWindowSlot,
    _window: &mut Window,
    cx: &mut App,
) {
    // 先把槽位内容取成 owned 值再进 `if let`：若直接把 `slot.borrow().clone()` 写在 scrutinee 里，
    // `borrow()` 产生的 `Ref` 临时借用会被延长到整个 `if let` 块结束，块内清理分支再 `borrow_mut()`
    // 就会运行时 panic「RefCell already borrowed」。关窗后重开时视图已 drop、探活失败，必走该清理
    // 分支，panic 又落在窗口事件的 cannot-unwind 边界上导致进程 abort（表现为「点能力按钮卡死」）。
    // 与 `cred_manager::open_cred_manager` 的先 `let existing` 写法保持一致。
    let existing = slot.borrow().clone();
    if let Some((handle, view)) = existing {
        let alive = view.upgrade().is_some()
            && handle
                .update(cx, |_, window, _| window.activate_window())
                .is_ok();
        if alive {
            return;
        }
        *slot.borrow_mut() = None;
    }

    // 窗口名与窗口内标题同源（都吃这一个 key），见 `workbench_shell::window_title`。
    let mut options = workbench_shell::window_title::window_options(TITLE);
    // 居中 + 显式尺寸：用户对「很小很小的页面」明确不满（§16.1）。
    options.window_bounds = Some(WindowBounds::Windowed(Bounds::centered(
        None,
        size(px(WINDOW_WIDTH), px(WINDOW_HEIGHT)),
        cx,
    )));
    options.window_min_size = Some(size(px(WINDOW_MIN_WIDTH), px(WINDOW_MIN_HEIGHT)));

    let view_slot: Rc<RefCell<Option<Entity<EngineCapabilitiesWindow>>>> =
        Rc::new(RefCell::new(None));
    let view_slot_in = view_slot.clone();
    let open = cx.open_window(options, move |window, cx| {
        let view = cx.new(|cx| {
            EngineCapabilitiesWindow::new(
                manager.clone(),
                shared.clone(),
                main_window.clone(),
                window,
                cx,
            )
        });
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

/// 清单过滤档（五档＝状态的五种，`全部` 只是不做筛选）。
///
/// 「内置」单独成档：它随引擎自带、没有文件可装可卸，混在「已安装」里会让计数
/// 与底部「本机已装（含内置）」对不上（2026-12-26 截图反馈）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CapFilter {
    All,
    BuiltIn,
    Installed,
    Drift,
    Missing,
}

impl CapFilter {
    const ALL: [CapFilter; 5] = [
        CapFilter::All,
        CapFilter::BuiltIn,
        CapFilter::Installed,
        CapFilter::Drift,
        CapFilter::Missing,
    ];

    fn index(self) -> usize {
        match self {
            CapFilter::All => 0,
            CapFilter::BuiltIn => 1,
            CapFilter::Installed => 2,
            CapFilter::Drift => 3,
            CapFilter::Missing => 4,
        }
    }

    fn from_index(index: usize) -> Self {
        Self::ALL.get(index).copied().unwrap_or(CapFilter::All)
    }

    fn label(self) -> &'static str {
        match self {
            CapFilter::All => tr("全部"),
            CapFilter::BuiltIn => tr("内置"),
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
            CapFilter::BuiltIn => entry.state() == ExtensionState::BuiltIn,
            CapFilter::Installed => entry.state() == ExtensionState::Installed,
            CapFilter::Drift => entry.drift.is_some(),
            CapFilter::Missing => entry.state() == ExtensionState::NotInstalled,
        }
    }
}

/// 来源主 Tab：官方目录（`duckdb_extensions()` 实测 32 项）/ 社区（只给入口与已知项）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SourceTab {
    Official,
    Community,
}

impl SourceTab {
    const ALL: [SourceTab; 2] = [SourceTab::Official, SourceTab::Community];

    fn index(self) -> usize {
        self as usize
    }

    fn from_index(index: usize) -> Self {
        if index == 1 {
            SourceTab::Community
        } else {
            SourceTab::Official
        }
    }

    fn label(self) -> &'static str {
        match self {
            SourceTab::Official => tr("官方"),
            SourceTab::Community => tr("社区"),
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
/// SQL 入口面板的本地反馈（原型阶段不接执行通道，仅做空输入校验与接线提示）。
#[derive(Clone)]
enum SqlNotice {
    Info(String),
    Error(String),
}

/// 标题栏 SQL 入口「应用」的分流结果（纯词法识别；入口本身绝不裸送 SQL 到分析引擎）。
#[derive(Debug, Clone, PartialEq, Eq)]
enum SqlEntryAction {
    /// `INSTALL <name> [FROM community]`：映射到图形化安装（仅能力清单内的扩展）。
    Install { name: String },
    /// `LOAD` / `UNLOAD <name>`：写项目策略白名单（`allowed` = true/false）。
    SetPolicy { name: String, allowed: bool },
    /// 其余 SQL（SELECT / PRAGMA / 多语句 / 无法识别的管理语句）：预填进 SQL 编辑器，由用户在那里运行。
    OpenInEditor,
}

/// 去掉扩展名标识符外层的引号 / 反引号与首尾空白（`"postgres_scanner"` → `postgres_scanner`）。
fn normalize_extension_name(raw: &str) -> String {
    raw.trim()
        .trim_matches(|c| c == '"' || c == '`' || c == '\'')
        .trim()
        .to_string()
}

/// 只按首关键字做零依赖分类：管理类（INSTALL/LOAD/UNLOAD）提取扩展名映射图形动作，
/// 其余一律转 SQL 编辑器。刻意不做完整 SQL 解析——这里只决定「走哪个已有动作」，不执行。
fn classify_sql_entry(sql: &str) -> SqlEntryAction {
    let trimmed = sql.trim();
    if trimmed.is_empty() {
        return SqlEntryAction::OpenInEditor;
    }
    // 多语句不做首条映射：忽略后续语句会静默丢操作，统一交给编辑器。
    let statement_count = trimmed.split(';').filter(|s| !s.trim().is_empty()).count();
    if statement_count > 1 {
        return SqlEntryAction::OpenInEditor;
    }
    let first_statement = trimmed.split(';').next().unwrap_or(trimmed);
    let mut tokens = first_statement.split_whitespace();
    let Some(keyword) = tokens.next() else {
        return SqlEntryAction::OpenInEditor;
    };
    match keyword.to_ascii_uppercase().as_str() {
        "INSTALL" => {
            // 语法：INSTALL [IF NOT EXISTS] <name> [FROM <repository>]。
            let mut name: Option<String> = None;
            for token in tokens {
                let upper = token.to_ascii_uppercase();
                if upper == "FROM" {
                    break;
                }
                if matches!(upper.as_str(), "IF" | "NOT" | "EXISTS") {
                    continue;
                }
                name = Some(normalize_extension_name(token));
                break;
            }
            match name.filter(|n| !n.is_empty()) {
                Some(name) => SqlEntryAction::Install { name },
                None => SqlEntryAction::OpenInEditor,
            }
        }
        "LOAD" => match tokens
            .next()
            .map(normalize_extension_name)
            .filter(|n| !n.is_empty())
        {
            Some(name) => SqlEntryAction::SetPolicy { name, allowed: true },
            None => SqlEntryAction::OpenInEditor,
        },
        "UNLOAD" => match tokens
            .next()
            .map(normalize_extension_name)
            .filter(|n| !n.is_empty())
        {
            Some(name) => SqlEntryAction::SetPolicy {
                name,
                allowed: false,
            },
            None => SqlEntryAction::OpenInEditor,
        },
        _ => SqlEntryAction::OpenInEditor,
    }
}

pub(crate) struct EngineCapabilitiesWindow {
    manager: Entity<PluginManagerPanel>,
    /// 共享状态：取编辑器网关（SQL 跳转）与当前选中连接（跳转绑定）。
    shared: Shared,
    /// 主窗口句柄：编辑器 Dock 挂在主窗，能力窗是独立窗口，SQL 跳转必须投递回主窗执行。
    main_window: AnyWindowHandle,
    /// 面板 `cx.notify()` → 本窗口重绘（持有即生效，drop 即退订）
    _observe: Subscription,
    /// 窗口重新激活 → 留痕重读（同上，持有即生效）
    _activation: Subscription,
    query: Entity<InputState>,
    _query_sub: Subscription,
    filter: CapFilter,
    /// 来源主 Tab（官方目录 / 社区入口）
    source_tab: SourceTab,
    /// 底部策略标签区「+ 添加」Popover 里的搜索框
    add_query: Entity<InputState>,
    _add_query_sub: Subscription,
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
    /// 标题栏「SQL 入口」面板里的多行 SQL（原型阶段仅本地持有，不接执行）
    sql_query: Entity<TextareaState>,
    /// SQL 入口面板的内联反馈（接线前的占位提示 / 空输入校验）
    sql_notice: Option<SqlNotice>,
}

impl EngineCapabilitiesWindow {
    fn new(
        manager: Entity<PluginManagerPanel>,
        shared: Shared,
        main_window: AnyWindowHandle,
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
        // 策略添加器的搜索词：只过滤 Popover 候选，不影响主清单与选中项
        let add_query = cx.new(|cx| {
            InputState::new(window, cx).placeholder(tr("搜索要加入项目策略的扩展…"))
        });
        let _add_query_sub = cx.subscribe_in(
            &add_query,
            window,
            |_this, _, event: &InputEvent, _window, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            },
        );
        // 标题栏 SQL 入口：多行输入，预填一段管理 SQL 示例（点「应用」按 A 方案分流，不裸送引擎）。
        let sql_query = cx.new(|cx| {
            TextareaState::new(window, cx).default_value(
                "-- 扩展管理 SQL：INSTALL 映射为安装，LOAD / UNLOAD 写入项目策略；其余 SQL 转到 SQL 编辑器。\nSELECT * FROM duckdb_extensions();",
            )
        });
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
            shared,
            main_window,
            _observe,
            _activation,
            query,
            _query_sub,
            filter: CapFilter::All,
            source_tab: SourceTab::Official,
            add_query,
            _add_query_sub,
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
            sql_query,
            sql_notice: None,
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
    /// 完整生效 allow（标签区数据源；含非能力枚举名与失效名）
    policy_allow: Vec<String>,
    /// 策略文件是否已落盘（false = 默认白名单尚未写入）
    policy_persisted: bool,
    policy_error: Option<String>,
    policy_busy: Option<String>,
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
            policy_allow: board.policy_allow.clone(),
            policy_persisted: board.policy_persisted,
            policy_error: board.policy_error.clone(),
            policy_busy: board.policy_busy.clone(),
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

    /// 当前过滤条件下能看见的清单（render 与留痕取数共用一套判定，两处不许各写一份）
    fn visible(&self, filter: CapFilter, needle: &str) -> Vec<&ExtensionEntry> {
        self.entries
            .iter()
            .filter(|entry| passes(entry, filter, needle))
            .collect()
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

        // 标题栏走统一形态（图标 + 标题 + 副标题 + 项目标题栏高度），与窗口名同源。
        let header = WindowTitleBar::new(TITLE)
            .icon(IconName::Boxes)
            .subtitle(tr("DuckDB 引擎扩展 · 官方目录"))
            .right(self.render_sql_entry(cx));

        // 第二行（仅官方）：五档状态筛选，带各档计数
        let mut filter_tabs = TabBar::new("capabilities-filter")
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
            filter_tabs = filter_tabs.child(Tab::new().label(SharedString::from(format!(
                "{} {count}",
                filter.label()
            ))));
        }
        let filter_row = div()
            .h_flex()
            .items_center()
            .gap_2()
            .child(filter_tabs);

        // 第一行：来源主 Tab（官方 / 社区）+ 搜索 + 刷新（后两者只对官方目录有意义）
        let mut source_tabs = TabBar::new("capabilities-source")
            .segmented()
            .selected_index(self.source_tab.index())
            .on_click(cx.listener(|this, index: &usize, _window, cx| {
                this.source_tab = SourceTab::from_index(*index);
                cx.notify();
            }));
        for tab in SourceTab::ALL {
            let label = match tab {
                SourceTab::Official => format!("{} {}", tab.label(), snapshot.entries.len()),
                SourceTab::Community => tab.label().to_string(),
            };
            source_tabs = source_tabs.child(Tab::new().label(SharedString::from(label)));
        }
        let refresh_manager = self.manager.clone();
        let is_official = self.source_tab == SourceTab::Official;
        let toolbar = div()
            .v_flex()
            .gap_1()
            .px_3()
            .py_2()
            .border_b(ui::HAIRLINE)
            .border_color(theme.colors.border)
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .child(source_tabs)
                    .child(div().flex_1())
                    .when(is_official, |this| {
                        this.child(
                            div()
                                .w(rems(SEARCH_WIDTH))
                                .child(Input::new(&self.query)),
                        )
                    })
                    .when(is_official, |this| {
                        this.child(
                            Button::new("capabilities-refresh")
                                .ghost()
                                .icon(IconName::RefreshCw)
                                .with_size(Size::XSmall)
                                .tooltip(tr("重新读一遍扩展清单与策略"))
                                .on_click(move |_, _, app| {
                                    refresh_manager.update(app, |panel, cx| {
                                        panel.load_extensions(cx)
                                    });
                                }),
                        )
                    }),
            )
            .when(is_official, |this| this.child(filter_row));

        // 左清单：一行一项（名字 / 状态 / 来源），点一行换右边详情。
        let mut list = div()
            .id("capabilities-list")
            .flex_1()
            .min_h_0()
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
            list = list.child(self.render_list_row(entry, is_selected, &snapshot, &theme, cx));
        }

        // 右详情：纯只读信息（安装 / 卸载 / 策略等动作收进左侧选中行内展开区）。
        let selected_entry: Option<(&str, &ExtensionEntry)> = selected_name
            .as_deref()
            .and_then(|name| snapshot.entry(name).map(|entry| (name, entry)));
        let detail = match selected_entry {
            Some((name, entry)) => self.render_detail(name, entry, &snapshot, &theme, cx),
            None => div()
                .size_full()
                .p_4()
                .text_xs()
                .text_color(theme.colors.muted_foreground)
                .child(tr("左侧选一项，查看它在这台机器与本项目里的真实状态。"))
                .into_any_element(),
        };

        // ③ 项目策略层：chip 流（× 删除）+「+ 添加」Popover；固定在左栏底部。
        let policy_band = self.render_policy_chips(&snapshot, &theme);

        // 左栏 = 清单（选中行内展开动作）+ 底部项目策略区，两块纵向排布。
        let left_pane = div()
            .size_full()
            .min_h_0()
            .v_flex()
            .child(list)
            .child(policy_band);

        let viewport_width = window.viewport_size().width;
        let body: AnyElement = if is_official {
            div()
                .flex_1()
                .min_h_0()
                .child(
                    h_resizable("capabilities-split")
                        .child(
                            resizable_panel()
                                .size(list_width(viewport_width))
                                .size_range(list_range(viewport_width))
                                .child(left_pane),
                        )
                        .child(resizable_panel().child(detail)),
                )
                .into_any_element()
        } else {
            div()
                .flex_1()
                .min_h_0()
                .child(self.render_community_view(&snapshot, &theme, cx))
                .into_any_element()
        };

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
            .child(status)
    }
}

impl EngineCapabilitiesWindow {
    /// 清单一行：主行（名字 + 来源 + 状态徽标）；选中且有偏差时，偏差在第二行展示，不再与名称挤同一行。
    fn render_list_row(
        &self,
        entry: &ExtensionEntry,
        selected: bool,
        snapshot: &Snapshot,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let state = entry.state();
        let name = entry.name.clone();
        // 状态徽标统一走 `state_badge`（gpui-kit Tag，组件优先）。
        let state_tag = Self::state_badge(state);
        let drift_line = if selected {
            entry.drift.as_ref().map(|drift| {
                div()
                    .mt_1()
                    .text_xs()
                    .text_color(theme.colors.danger)
                    .text_ellipsis()
                    .child(SharedString::from(drift.label()))
            })
        } else {
            None
        };

        // 外层只负责整行底色与纵向布局，**不绑点击**；选中回调只挂在主行上。
        // 这样选中行内展开的动作按钮是主行的兄弟节点而非子节点，点击不会冒泡到
        // “重新选中并清空 pending_discard”，卸载二次确认条不会刚展开就被清掉。
        let mut row = div()
            .id(SharedString::from(format!("cap-row-{}", entry.name)))
            .v_flex()
            .px_3()
            .py_1()
            .hover(|this| this.bg(theme.colors.secondary))
            .when(selected, |this| this.bg(theme.colors.secondary));

        row = row.child(
            div()
                .id(SharedString::from(format!("cap-row-main-{}", entry.name)))
                .h_flex()
                .items_center()
                .gap_2()
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.selected = Some(name.clone());
                    // 换选中项要把上一项的确认态丢掉：确认条只对当前这一项有意义。
                    this.pending_discard = None;
                    // 留痕跟着选中项走（首次点开也在这里取，不等清单重读）
                    this.sync_activity(cx);
                    cx.notify();
                }))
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
                .child(state_tag),
        );

        if let Some(line) = drift_line {
            row = row.child(line);
        }

        // 选中项在本行内展开动作区（文件动作 + 项目策略开关 + 卸载确认），
        // 不再在左栏底部另占一条固定操作条，把高度还给清单。
        if selected {
            row = row.child(self.render_inline_actions(entry, snapshot, theme, cx));
        }

        row.into_any_element()
    }

    /// 状态徽标：四态到 gpui-kit Tag 变体的唯一映射点（列表行 / 操作条 / 详情头共用）。
    fn state_badge(state: ExtensionState) -> Tag {
        let tag = match state {
            ExtensionState::Drift => Tag::danger().small().rounded_full(),
            ExtensionState::Installed => Tag::success().small().rounded_full(),
            ExtensionState::BuiltIn => Tag::info().small().rounded_full(),
            ExtensionState::NotInstalled => Tag::secondary().small().rounded_full(),
        };
        tag.child(SharedString::from(state_label(state)))
    }

    /// 选中行内展开的动作区：「扩展文件」动作 + 「项目策略」开关 + 卸载二次确认。
    ///
    /// 2026-12-26 二次改版：动作从左栏底部固定操作条移入清单选中行内（见
    /// `render_list_row`），左栏底部只留项目策略标签区，把高度还给清单；右栏纯只读。
    /// 动作语义仍分两层——① 动磁盘扩展目录；② 只改本项目 allow 清单，不碰文件。
    fn render_inline_actions(
        &self,
        entry: &ExtensionEntry,
        snapshot: &Snapshot,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let name = entry.name.as_str();
        let ability = ability_of(name);
        let ext_name = name.to_string();
        let busy = snapshot.loading || snapshot.busy.as_deref() == Some(name);

        // 行内容器：与主行之间一条细分隔线，随清单一起滚动，不做固定高度裁切。
        let mut bar = div()
            .id("capabilities-action-bar")
            .v_flex()
            .gap_1()
            .mt_1()
            .pt_1()
            .border_t(ui::HAIRLINE)
            .border_color(theme.colors.border);

        // ── 第一层：扩展文件 ─────────────────────────────────────────────
        let mut file_row = div().h_flex().flex_wrap().items_center().gap_2();
        let mut has_file_actions = false;

        // 安装 / 重装：图形化安装通道目前只覆盖内置能力枚举（6 项，走
        // `install_to_extensions_dir`）；其余官方目录项（avro、json 等）请走
        // SQL 编辑器 `INSTALL <名>`，UI 不假装支持（避免点了才报「不在能力清单」）。
        if let Some(ability) = ability {
            if !entry.built_in {
                has_file_actions = true;
                let ext = ability.extension();
                let reinstall = entry.on_disk;
                let label = if reinstall {
                    tr("重新安装")
                } else {
                    tr("安装")
                };
                let install_manager = self.manager.clone();
                file_row = file_row.child(
                    Button::new("capabilities-install")
                        .primary()
                        .label(SharedString::from(label))
                        .with_size(Size::XSmall)
                        .disabled(busy)
                        .tooltip(tr("从 DuckDB 官方扩展仓库装到本项目的扩展目录"))
                        .on_click(move |_, _, app| {
                            install_manager.update(app, |panel, cx| {
                                panel.install_ability(ext, reinstall, cx)
                            });
                        }),
                );
            }
        } else if !entry.built_in && !entry.on_disk {
            // 非能力枚举且盘上没有：保留一个灰按钮说明缺口，而不是让用户以为漏了入口
            has_file_actions = true;
            file_row = file_row.child(
                Button::new("capabilities-install-unsupported")
                    .ghost()
                    .label(SharedString::from(tr("图形化安装暂不支持")))
                    .with_size(Size::XSmall)
                    .disabled(true)
                    .tooltip(tr("该目录项暂未接入图形化安装；可在 SQL 编辑器执行 INSTALL <扩展名> 后刷新")),
            );
        }
        // 校验：重算这份文件的指纹并与登记值比对（不联网）。只对「已登记且在盘上」开放——
        // 没登记的该走认领，文件不在的没东西可算（engine 侧会拒，这里先把不可点的先灰掉）。
        if entry.registered {
            has_file_actions = true;
            let verify_name = entry.name.clone();
            let verify_manager = self.manager.clone();
            file_row = file_row.child(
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
            has_file_actions = true;
            let forget_manager = self.manager.clone();
            let forget_name = entry.name.clone();
            file_row = file_row.child(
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
            has_file_actions = true;
            let adopt_manager = self.manager.clone();
            let adopt_name = entry.name.clone();
            file_row = file_row.child(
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
            has_file_actions = true;
            let discard_name = entry.name.clone();
            file_row = file_row.child(
                Button::new("capabilities-discard")
                    .danger()
                    .label(SharedString::from(tr("卸载")))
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
        if has_file_actions {
            bar = bar.child(file_row);
        }

        // ── 第二层：项目策略（Switch 应用 / 关闭），数据源是完整 allow，不限 6 个能力项 ──
        let policy_applied = snapshot
            .policy_allow
            .iter()
            .any(|allowed| allowed == &ext_name);
        let policy_busy = snapshot.policy_busy.as_deref() == Some(ext_name.as_str());
        let (policy_status, policy_tone) = if policy_busy {
            (tr("处理中…"), theme.colors.muted_foreground)
        } else if policy_applied {
            (tr("已应用"), theme.colors.success)
        } else {
            (tr("未启用"), theme.colors.muted_foreground)
        };
        let policy_manager = self.manager.clone();
        let policy_ext = ext_name.clone();
        let policy_switch = Switch::new(SharedString::from("capabilities-policy-switch"))
            .checked(policy_applied)
            .with_size(Size::XSmall)
            .disabled(policy_busy)
            .on_click(move |on, _, app| {
                let wanted = *on;
                let manager = policy_manager.clone();
                let ext = policy_ext.clone();
                manager.update(app, |panel, cx| panel.set_ability(ext, wanted, cx));
            });
        bar = bar.child(
            div()
                .h_flex()
                .items_center()
                .gap_2()
                .child(policy_switch)
                .child(div().text_xs().child(tr("应用到项目")))
                .child(div().flex_1())
                .child(
                    div()
                        .h_flex()
                        .items_center()
                        .gap_1()
                        .child(div().size_2().rounded_full().bg(policy_tone))
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.colors.foreground)
                                .child(policy_status),
                        ),
                ),
        );

        // 卸载确认条：四要素（路径 / 不可逆 / 失效时机 / 恢复代价）一次说清（§14.4）。
        if self.pending_discard.as_deref() == Some(name) {
            let path = entry
                .install_path
                .clone()
                .unwrap_or_else(|| tr("（清单里没有记路径）").to_string());
            let confirm_name = entry.name.clone();
            bar = bar.child(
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
                    ),
            );
        }

        bar.into_any_element()
    }

    /// 右详情（只读）：头部 + 概览 / 文件与校验 / 最近活动三张分组卡片；写操作在左栏操作条。
    fn render_detail(
        &self,
        name: &str,
        entry: &ExtensionEntry,
        snapshot: &Snapshot,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let ability = ability_of(name);
        let state = entry.state();

        // ── 头部：名称 + 能力标签 + 状态徽标 ────────────────────────────
        let header = div()
            .flex_none()
            .h_flex()
            .items_center()
            .gap_2()
            .px_3()
            .pt_3()
            .pb_2()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_sm()
                    .text_ellipsis()
                    .child(SharedString::from(name.to_string())),
            )
            .when_some(ability, |this, ability| {
                this.child(
                    div()
                        .flex_none()
                        .text_xs()
                        .text_color(theme.colors.muted_foreground)
                        .child(SharedString::from(ability.label())),
                )
            })
            .child(Self::state_badge(state));

        // ── 概览：空值折叠，未安装项不再占一排「—」 ───────────────────
        // 单列横排键值行（label 固定宽、value 占整行）：长用途在整行宽度内换行，
        // 不用默认三列网格，避免长文本被压进 1/3 窄列互相挤压。
        let mut overview = DescriptionList::horizontal()
            .columns(1)
            .label_width(rems(DETAIL_LABEL_WIDTH))
            .bordered(false);
        overview = overview.item(tr("状态"), state_label(state), 1);
        overview = overview.item(tr("来源"), source_label(&entry.source).to_string(), 1);
        if let Some(description) = entry.description.as_ref().filter(|s| !s.is_empty()) {
            overview = overview.item(tr("用途"), description.clone(), 1);
        }
        if !entry.kernel_version.is_empty() {
            overview = overview.item(tr("内核版本"), entry.kernel_version.clone(), 1);
        }
        if !entry.platform.is_empty() {
            overview = overview.item(tr("平台"), entry.platform.clone(), 1);
        }
        if let Some(version) = entry.extension_version.as_ref().filter(|s| !s.is_empty()) {
            overview = overview.item(tr("扩展版本"), version.clone(), 1);
        }
        if let Some(mode) = entry.install_mode.as_ref().filter(|s| !s.is_empty()) {
            overview = overview.item(tr("安装方式"), mode.clone(), 1);
        }
        if let Some(from) = entry.installed_from.as_ref().filter(|s| !s.is_empty()) {
            overview = overview.item(tr("安装来源"), from.clone(), 1);
        }
        let overview_card = GroupBox::new()
            .outline()
            .title(SharedString::from(tr("概览")))
            .child(overview);

        // ── 文件与校验：全部为空时给一句说明，而不是一排「—」 ──────────
        // 同样单列整行：安装路径 / sha256 / 指纹都是长串，必须给足整行宽度。
        let mut file_facts = DescriptionList::horizontal()
            .columns(1)
            .label_width(rems(DETAIL_LABEL_WIDTH))
            .bordered(false);
        let mut has_file_facts = false;
        if let Some(bytes) = entry.size_bytes.filter(|b| *b > 0) {
            file_facts = file_facts.item(tr("大小"), format_size(Some(bytes)), 1);
            has_file_facts = true;
        }
        if let Some(path) = entry.install_path.as_ref().filter(|s| !s.is_empty()) {
            file_facts = file_facts.item(tr("路径"), path.clone(), 1);
            has_file_facts = true;
        }
        if let Some(sha256) = entry.sha256.as_ref().filter(|s| !s.is_empty()) {
            // `sha256` 与「签名公钥指纹」不是一回事：前者是这份字节，后者是签名者身份。
            file_facts = file_facts.item(tr("文件校验和"), sha256.clone(), 1);
            has_file_facts = true;
        }
        if let Some(fingerprint) = entry
            .signature_key_fingerprint
            .as_ref()
            .filter(|s| !s.is_empty())
        {
            file_facts = file_facts.item(tr("签名公钥指纹"), fingerprint.clone(), 1);
            has_file_facts = true;
        }
        let file_card = GroupBox::new()
            .outline()
            .title(SharedString::from(tr("文件与校验")))
            .child(if has_file_facts {
                file_facts.into_any_element()
            } else {
                div()
                    .text_xs()
                    .text_color(theme.colors.muted_foreground)
                    .child(tr("尚未在本机落盘，没有文件、大小与校验信息。"))
                    .into_any_element()
            });

        // ── 偏差 / 错误告警条：语义色只给描边与圆点，正文用前景色 ────────
        let mut banners = div().v_flex().gap_2();
        let mut has_banner = false;
        if let Some(drift) = entry.drift.as_ref() {
            let tone = match drift_tone(drift) {
                DriftTone::Danger => theme.colors.danger,
                DriftTone::Warning => theme.colors.warning,
            };
            banners = banners.child(
                div()
                    .h_flex()
                    .items_start()
                    .gap_2()
                    .rounded_md()
                    .border_1()
                    .border_color(tone)
                    .px_2()
                    .py_1()
                    .child(div().flex_none().mt_1().size_2().rounded_full().bg(tone))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .text_color(theme.colors.foreground)
                            .child(SharedString::from(drift.label())),
                    ),
            );
            has_banner = true;
        }
        if let Some(error) = entry.last_error.as_ref() {
            banners = banners.child(
                div()
                    .h_flex()
                    .items_start()
                    .gap_2()
                    .rounded_md()
                    .border_1()
                    .border_color(theme.colors.danger)
                    .px_2()
                    .py_1()
                    .child(
                        div()
                            .flex_none()
                            .mt_1()
                            .size_2()
                            .rounded_full()
                            .bg(theme.colors.danger),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .text_color(theme.colors.foreground)
                            .child(SharedString::from(error.clone())),
                    ),
            );
            has_banner = true;
        }
        if let Some(error) = snapshot.policy_error.as_ref() {
            banners = banners.child(
                div()
                    .h_flex()
                    .items_start()
                    .gap_2()
                    .rounded_md()
                    .border_1()
                    .border_color(theme.colors.danger)
                    .px_2()
                    .py_1()
                    .child(
                        div()
                            .flex_none()
                            .mt_1()
                            .size_2()
                            .rounded_full()
                            .bg(theme.colors.danger),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .text_color(theme.colors.foreground)
                            .child(SharedString::from(error.clone())),
                    ),
            );
            has_banner = true;
        }

        // ── 最近活动：这张表（`extension_operations`）一直有数据，回答「刚刚那次成没成」 ──
        let mut activity_body = div().v_flex().gap_1();
        if self.activity_for.as_deref() != Some(name) {
            activity_body = activity_body.child(
                div()
                    .text_xs()
                    .text_color(theme.colors.muted_foreground)
                    .child(tr("读取留痕…")),
            );
        } else if self.activity_busy {
            activity_body = activity_body.child(
                div()
                    .text_xs()
                    .text_color(theme.colors.muted_foreground)
                    .child(tr("读取留痕…")),
            );
        } else if let Some(error) = self.activity_error.as_ref() {
            activity_body = activity_body.child(
                div()
                    .text_xs()
                    .text_color(theme.colors.danger)
                    .child(SharedString::from(error.clone())),
            );
        } else if self.activity.is_empty() {
            activity_body = activity_body.child(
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
                activity_body = activity_body.child(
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
                activity_body = activity_body.child(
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
        let activity_card = GroupBox::new()
            .outline()
            .title(SharedString::from(tr("最近活动")))
            .child(activity_body);

        let scroll = div()
            .id("capabilities-detail-facts")
            .flex_1()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(
                div()
                    .v_flex()
                    .gap_3()
                    .p_3()
                    .pt_0()
                    .when(has_banner, |this| this.child(banners))
                    .child(overview_card)
                    .child(file_card)
                    .child(activity_card),
            );

        div()
            .id("capabilities-detail")
            .size_full()
            .v_flex()
            .child(header)
            .child(scroll)
            .into_any_element()
    }

    /// ③ 项目策略层：chip 流（× 删除）+「+ 添加」Popover；路径/落盘状态收在右侧小字。
    ///
    /// 数据源是 `snapshot.policy_allow`（完整生效清单，含非能力枚举名与失效名）；
    /// chip 删除与 Popover 添加都走 `PluginManagerPanel::set_ability`，与详情第二层同一写入口。
    fn render_policy_chips(
        &self,
        snapshot: &Snapshot,
        theme: &Theme,
    ) -> AnyElement {
        let mut chips = div().h_flex().flex_wrap().items_center().gap_1();
        if snapshot.policy_allow.is_empty() {
            chips = chips.child(
                div()
                    .text_xs()
                    .text_color(theme.colors.muted_foreground)
                    .child(tr("尚未加入任何扩展；点右侧「添加」从官方目录选择")),
            );
        } else {
            for name in &snapshot.policy_allow {
                let remove_manager = self.manager.clone();
                let chip_name = name.clone();
                let busy = snapshot.policy_busy.as_deref() == Some(name.as_str());
                chips = chips.child(
                    div()
                        .h_flex()
                        .items_center()
                        .gap_1()
                        .px_1p5()
                        .py_0p5()
                        .rounded_md()
                        .bg(theme.colors.muted)
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.colors.foreground)
                                .child(SharedString::from(name.clone())),
                        )
                        .child(
                            Button::new(format!(
                                "policy-chip-remove-{name}"
                            ))
                            .ghost()
                            .icon(IconName::X)
                            .with_size(Size::XSmall)
                            .disabled(busy)
                            .tooltip(tr("从项目策略移除（不删除扩展文件）"))
                            .on_click(move |_, _, app| {
                                let ext = chip_name.clone();
                                remove_manager.update(app, |panel, cx| {
                                    panel.set_ability(ext, false, cx)
                                });
                            }),
                        ),
                );
            }
        }

        // Popover 需要 owned 数据进 content 闭包（闭包每帧重跑、不能借用 &Snapshot）
        let add_popover = self.render_add_policy_popover(
            snapshot.entries.clone(),
            snapshot.policy_allow.clone(),
        );

        // 路径单独占一行（左栏窄，同行会把文件名挤掉）：只放路径，落盘状态放标题行右侧短标签。
        let meta = match snapshot.policy_path.as_ref() {
            Some(path) => path.display().to_string(),
            None => tr("没有打开项目：项目策略跟着项目走").to_string(),
        };

        let mut band = div()
            .flex_none()
            .v_flex()
            .gap_1()
            .px_3()
            .py_2()
            .border_t(ui::HAIRLINE)
            .border_color(theme.colors.border)
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .child(div().text_xs().child(tr("项目策略")))
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.colors.muted_foreground)
                            .child(tr_fmt(
                                "{} 项",
                                &[&snapshot.policy_allow.len().to_string()],
                            )),
                    )
                    .child(div().flex_1())
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.colors.muted_foreground)
                            .child(if snapshot.policy_persisted {
                                tr("已落盘")
                            } else {
                                tr("默认白名单")
                            }),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .text_xs()
                    .text_ellipsis()
                    .text_color(theme.colors.muted_foreground)
                    .child(SharedString::from(meta)),
            )
            .child(
                div()
                    .h_flex()
                    .items_start()
                    .gap_1()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .max_h(rems(5.5))
                            .overflow_y_scrollbar()
                            .child(chips),
                    )
                    .child(add_popover),
            );

        if let Some(error) = snapshot.policy_error.clone() {
            band = band.child(
                div()
                    .text_xs()
                    .text_color(theme.colors.danger)
                    .child(SharedString::from(error)),
            );
        } else if let Some((ok, text)) = snapshot.policy_notice.clone() {
            band = band.child(
                div()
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

    /// 「+ 添加」Popover：搜索官方目录 → 点选加入策略（可连续添加；已在 allow 中的不重复出现）。
    ///
    /// 候选与搜索词都在 `content` 闭包内每帧重算：Popover 内容由组件自身状态驱动重渲染，
    /// 不在这里建第二份候选状态。
    fn render_add_policy_popover(
        &self,
        entries: Vec<ExtensionEntry>,
        allow: Vec<String>,
    ) -> AnyElement {
        let add_query = self.add_query.clone();
        let manager = self.manager.clone();
        Popover::new("capabilities-add-policy-popover")
            // 底部条上的触发器：弹层向上开（BottomLeft 锚在触发器上方，见 engine_health 注释）
            .anchor(Anchor::BottomLeft)
            .overlay_closable(true)
            .trigger(
                Button::new("capabilities-policy-add")
                    .ghost()
                    .icon(IconName::Plus)
                    .label(SharedString::from(tr("添加")))
                    .with_size(Size::XSmall),
            )
            .content(move |_state, _window, cx| {
                let theme = cx.theme().clone();
                let needle = add_query.read(cx).value().to_string();
                let needle = needle.trim().to_lowercase();
                let mut candidates: Vec<&ExtensionEntry> = entries
                    .iter()
                    .filter(|entry| !allow.iter().any(|name| name == &entry.name))
                    .filter(|entry| {
                        needle.is_empty()
                            || entry.name.to_lowercase().contains(&needle)
                            || entry
                                .description
                                .as_deref()
                                .map(|desc| desc.to_lowercase().contains(&needle))
                                .unwrap_or(false)
                    })
                    .collect();
                candidates.sort_by(|a, b| a.name.cmp(&b.name));

                let mut list = div()
                    .v_flex()
                    .gap_0p5()
                    .max_h(rems(16.0))
                    .overflow_y_scrollbar();
                if candidates.is_empty() {
                    list = list.child(
                        div()
                            .px_2()
                            .py_2()
                            .text_xs()
                            .text_color(theme.colors.muted_foreground)
                            .child(if needle.is_empty() {
                                tr("目录中的扩展都已加入")
                            } else {
                                tr("没有匹配的扩展")
                            }),
                    );
                } else {
                    for entry in candidates {
                        let add_manager = manager.clone();
                        let name = entry.name.clone();
                        let tooltip = entry
                            .description
                            .clone()
                            .unwrap_or_else(|| tr("加入项目策略（不安装扩展文件）").to_string());
                        list = list.child(
                            Button::new(format!(
                                "policy-add-{}",
                                entry.name
                            ))
                            .ghost()
                            .with_size(Size::XSmall)
                            .w_full()
                            .label(SharedString::from(entry.name.clone()))
                            .tooltip(tooltip)
                            .on_click(move |_, _, app| {
                                let ext = name.clone();
                                add_manager.update(app, |panel, cx| {
                                    panel.set_ability(ext, true, cx)
                                });
                            }),
                        );
                    }
                }

                div()
                    .id("capabilities-add-policy-panel")
                    .w(rems(20.0))
                    .v_flex()
                    .gap_2()
                    .p_2()
                    .child(Input::new(&add_query))
                    .child(list)
                    .into_any_element()
            })
            .into_any_element()
    }

    /// 社区主 Tab：不抓社区目录（没有权威的离线全量清单），只给已核实的外链 +
    /// 官方目录里 `source = community` 的已知项（如 oracle_scanner）。
    ///
    /// 外链 2026-12-26 联网核实：仓库 `github.com/duckdb/community-extensions`、
    /// 清单 `duckdb.org/community_extensions/list_of_extensions`；社区扩展安装语法
    /// `INSTALL <名> FROM community`。DuckDB 2.0 的「Deprecated」仅指 Intel Mac
    /// （osx_amd64）平台社区构建降级，不是机制下线，文案不得写成「2.0 已废弃」。
    fn render_community_view(
        &self,
        snapshot: &Snapshot,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut body = div()
            .v_flex()
            .gap_3()
            .p_4()
            .overflow_y_scrollbar()
            .child(
                div()
                    .v_flex()
                    .gap_1()
                    .child(div().text_sm().child(tr("社区扩展")))
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.colors.muted_foreground)
                            .child(tr(
                                "社区扩展由社区成员贡献、经集中仓库构建与签名，不由 DuckLabs 维护，且与 DuckDB 同权限运行；仅在信任作者与来源时安装。可在 SQL 编辑器用 INSTALL <扩展名> FROM community 安装，安装后在「官方」Tab 刷新查看状态。",
                            )),
                    ),
            );

        let links: [(&str, &str, &str); 2] = [
            (
                "capabilities-community-list",
                "社区扩展清单（官网）",
                "https://www.duckdb.org/community_extensions/list_of_extensions",
            ),
            (
                "capabilities-community-repo",
                "社区扩展仓库（GitHub）",
                "https://github.com/duckdb/community-extensions",
            ),
        ];
        let mut link_row = div().h_flex().flex_wrap().gap_2();
        for (id, label, url) in links {
            link_row = link_row.child(
                Button::new(id)
                    .with_size(Size::XSmall)
                    .label(SharedString::from(tr(label)))
                    .on_click(move |_, _, app| {
                        app.open_url(url);
                    }),
            );
        }
        body = body.child(link_row);

        let community_entries: Vec<&ExtensionEntry> = snapshot
            .entries
            .iter()
            .filter(|entry| entry.source == "community")
            .collect();
        if community_entries.is_empty() {
            body = body.child(
                div()
                    .text_xs()
                    .text_color(theme.colors.muted_foreground)
                    .child(tr("当前官方目录快照中没有标记为社区来源的扩展；可通过上方链接浏览社区清单。")),
            );
        } else {
            body = body.child(
                div()
                    .text_xs()
                    .text_color(theme.colors.muted_foreground)
                    .child(tr("本目录中标记为社区来源的扩展")),
            );
            for entry in community_entries {
                let name = entry.name.clone();
                let state_label = state_label(entry.state()).to_string();
                let description = entry
                    .description
                    .clone()
                    .unwrap_or_else(|| tr("（无用途说明）").to_string());
                body = body.child(
                    div()
                        .v_flex()
                        .gap_1()
                        .p_2()
                        .rounded_md()
                        .border_1()
                        .border_color(theme.colors.border)
                        .child(
                            div()
                                .h_flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .text_sm()
                                        .child(SharedString::from(entry.name.clone())),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme.colors.muted_foreground)
                                        .child(SharedString::from(state_label)),
                                )
                                .child(div().flex_1())
                                .child(
                                    Button::new(format!(
                                        "capabilities-community-reveal-{}",
                                        entry.name
                                    ))
                                    .ghost()
                                    .with_size(Size::XSmall)
                                    .label(SharedString::from(tr("在官方目录中查看")))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.reveal_in_official(name.clone(), cx);
                                    })),
                                ),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.colors.muted_foreground)
                                .child(SharedString::from(description)),
                        ),
                );
            }
        }

        body.into_any_element()
    }

    /// 社区卡片「在官方目录中查看」：切回官方 Tab、清筛选并选中该项（搜索词保留，
    /// 详情栏仍会按选中名渲染，左清单若被搜索过滤可手动清空）。
    fn reveal_in_official(&mut self, name: String, cx: &mut Context<Self>) {
        self.source_tab = SourceTab::Official;
        self.filter = CapFilter::All;
        self.selected = Some(name);
        self.sync_activity(cx);
        cx.notify();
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

    /// 标题栏右侧「SQL 入口」：贴按钮下方的紧凑执行面板（UI 原型，后端尚未接线）。
    ///
    /// 布局只有两段：上方多行 SQL，底部「应用 / 用 SQL 编辑器打开」。
    /// 既定 A 方案：`INSTALL/LOAD` 先解析成扩展名，再走 `install_ability` /
    /// 项目 policy（不裸送分析写闸门）；`SELECT * FROM duckdb_extensions()` 等
    /// 只读语句走普通执行通道。原型阶段两个动作只写本地反馈，不碰执行链路，
    /// 以免与 SQL 执行链路的在途改动耦合。
    fn render_sql_entry(&self, cx: &mut Context<Self>) -> AnyElement {
        let sql_query = self.sql_query.clone();
        let entity = cx.entity();
        let notice = self.sql_notice.clone();

        Popover::new("capabilities-sql-popover")
            .anchor(Anchor::TopRight)
            .overlay_closable(true)
            .trigger(
                Button::new("capabilities-sql-entry")
                    .ghost()
                    .with_size(Size::XSmall)
                    .label(SharedString::from(tr("SQL 入口")))
                    .tooltip(tr("用 SQL 管理扩展：安装、加载或查询扩展能力")),
            )
            .content(move |_state, _window, cx| {
                let theme = cx.theme().clone();
                let notice = notice.clone();
                let sql_query = sql_query.clone();
                let entity = entity.clone();

                let apply_entity = entity.clone();
                let open_entity = entity.clone();

                div()
                    .id("capabilities-sql-panel")
                    .w(rems(34.0))
                    .v_flex()
                    .gap_2()
                    .p_3()
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.colors.muted_foreground)
                            .child(tr(
                                "INSTALL 映射为扩展安装；LOAD / UNLOAD 写入项目策略白名单；其余 SQL 预填到 SQL 编辑器，不在此直接执行。",
                            )),
                    )
                    .child(Textarea::new(&sql_query).h(rems(9.0)))
                    .when_some(notice, |this, notice| {
                        let color = match &notice {
                            SqlNotice::Info(_) => theme.colors.info,
                            SqlNotice::Error(_) => theme.colors.danger,
                        };
                        let text = match &notice {
                            SqlNotice::Info(text) | SqlNotice::Error(text) => text.as_str(),
                        };
                        this.child(
                            div()
                                .text_xs()
                                .text_color(color)
                                .child(SharedString::from(text.to_string())),
                        )
                    })
                    .child(
                        div()
                            .h_flex()
                            .items_center()
                            .gap_2()
                            .child(
                                Button::new("capabilities-sql-apply")
                                    .primary()
                                    .with_size(Size::XSmall)
                                    .label(SharedString::from(tr("应用")))
                                    .on_click(move |_event, _window, app| {
                                        let target = apply_entity.clone();
                                        // 先在窗口实体内取 SQL、完成分类并克隆出副作用所需数据；
                                        // manager 更新 / 开编辑器放到 update 闭包外——open_query 要
                                        // `&mut Window`，且不能在同一实体的 update 闭包内重入。
                                        let prepared = target.update(app, |this, cx| {
                                            let sql = this
                                                .sql_query
                                                .read(cx)
                                                .value()
                                                .trim()
                                                .to_string();
                                            if sql.is_empty() {
                                                this.sql_notice = Some(SqlNotice::Error(tr(
                                                    "请先输入要执行的 SQL",
                                                )
                                                .to_string()));
                                                cx.notify();
                                                return None;
                                            }
                                            let action = classify_sql_entry(&sql);
                                            let conn =
                                                this.shared.selected_connection().map(|item| item.id);
                                            Some((
                                                sql,
                                                action,
                                                conn,
                                                this.shared.clone(),
                                                this.manager.clone(),
                                                this.main_window.clone(),
                                            ))
                                        });
                                        let Some((
                                            sql,
                                            action,
                                            conn,
                                            shared,
                                            manager,
                                            main_window,
                                        )) = prepared
                                        else {
                                            return;
                                        };
                                        match action {
                                            SqlEntryAction::Install { name } => {
                                                // 只有能力清单内的 6 项有图形化安装通道；其余引导去编辑器。
                                                let known = ExtensionAbility::ALL
                                                    .iter()
                                                    .copied()
                                                    .find(|ability| ability.extension() == name);
                                                match known {
                                                    Some(ability) => {
                                                        manager.update(app, |panel, cx| {
                                                            panel.install_ability(
                                                                ability.extension(),
                                                                false,
                                                                cx,
                                                            );
                                                        });
                                                        write_sql_notice(
                                                            &target,
                                                            app,
                                                            SqlNotice::Info(tr_fmt(
                                                                "已提交安装：{}。进度与结果见下方清单与通知。",
                                                                &[&name],
                                                            )),
                                                        );
                                                    }
                                                    None => write_sql_notice(
                                                        &target,
                                                        app,
                                                        SqlNotice::Error(tr_fmt(
                                                            "「{}」不在图形化能力清单（当前支持 6 项）。请用「用 SQL 编辑器打开」在编辑器中执行 INSTALL。",
                                                            &[&name],
                                                        )),
                                                    ),
                                                }
                                            }
                                            SqlEntryAction::SetPolicy { name, allowed } => {
                                                manager.update(app, |panel, cx| {
                                                    panel.set_ability(name.clone(), allowed, cx);
                                                });
                                                let message = if allowed {
                                                    tr_fmt(
                                                        "已提交项目策略：允许 {}。白名单用于建连自动加载，不等于当前会话立即 LOAD；如需立即生效请在 SQL 编辑器执行 LOAD。",
                                                        &[&name],
                                                    )
                                                } else {
                                                    tr_fmt(
                                                        "已提交项目策略：停用 {}。这会把它移出项目白名单，不会卸载已安装文件，也不会断开当前会话。",
                                                        &[&name],
                                                    )
                                                };
                                                write_sql_notice(
                                                    &target,
                                                    app,
                                                    SqlNotice::Info(message),
                                                );
                                            }
                                            SqlEntryAction::OpenInEditor => {
                                                open_sql_in_editor(
                                                    &shared,
                                                    &main_window,
                                                    &sql,
                                                    conn.as_deref(),
                                                    &target,
                                                    app,
                                                );
                                            }
                                        }
                                    }),
                            )
                            .child(div().flex_1())
                            .child(
                                Button::new("capabilities-sql-open-editor")
                                    .ghost()
                                    .with_size(Size::XSmall)
                                    .label(SharedString::from(tr("用 SQL 编辑器打开")))
                                    .on_click(move |_event, _window, app| {
                                        let target = open_entity.clone();
                                        let prepared = target.update(app, |this, cx| {
                                            let sql = this
                                                .sql_query
                                                .read(cx)
                                                .value()
                                                .trim()
                                                .to_string();
                                            if sql.is_empty() {
                                                this.sql_notice = Some(SqlNotice::Error(tr(
                                                    "请先输入要执行的 SQL",
                                                )
                                                .to_string()));
                                                cx.notify();
                                                return None;
                                            }
                                            let conn =
                                                this.shared.selected_connection().map(|item| item.id);
                                            Some((
                                                sql,
                                                conn,
                                                this.shared.clone(),
                                                this.main_window.clone(),
                                            ))
                                        });
                                        if let Some((sql, conn, shared, main_window)) = prepared {
                                            open_sql_in_editor(
                                                &shared,
                                                &main_window,
                                                &sql,
                                                conn.as_deref(),
                                                &target,
                                                app,
                                            );
                                        }
                                    }),
                            ),
                    )
                    .into_any_element()
            })
            .into_any_element()
    }
}

/// 写回 SQL 入口内联提示并请求重绘。
///
/// 供按钮回调在 `target.update` 闭包外调用，避免在同一实体更新过程中重入。
fn write_sql_notice(
    target: &Entity<EngineCapabilitiesWindow>,
    app: &mut App,
    notice: SqlNotice,
) {
    target.update(app, |this, cx| {
        this.sql_notice = Some(notice);
        cx.notify();
    });
}

/// 把一条 SQL 预填进主 SQL 编辑器（`run = false`，不自动执行），并把结果写回本窗提示。
///
/// 编辑器 Dock 与编辑器内核都挂在**主窗口**，而能力窗是独立窗口，因此必须经 `main_window`
/// 句柄把 `open_query` 投递回主窗执行（与 `view/workspace.rs::wire_project_home` 同一跨窗模式），
/// 不能把能力窗的 `&mut Window` 传给主窗 Dock。`conn = None` 时 `open_query` 会开一份未绑定
/// 连接的只读文档，这里同步告知用户。
fn open_sql_in_editor(
    shared: &Shared,
    main_window: &AnyWindowHandle,
    sql: &str,
    conn: Option<&str>,
    target: &Entity<EngineCapabilitiesWindow>,
    app: &mut App,
) {
    let Some(gateway) = shared.editor_gateway() else {
        write_sql_notice(
            target,
            app,
            SqlNotice::Error(tr("SQL 编辑器尚未装配，请先从主界面打开 SQL 编辑器后重试。").to_string()),
        );
        return;
    };
    let outcome = main_window.update(app, |_root, main_window, cx| {
        gateway.open_query(sql, false, conn, main_window, cx)
    });
    match outcome {
        Ok(Ok(_doc)) => {
            let message = if conn.is_some() {
                tr("已在 SQL 编辑器打开（仅预填，未自动执行），可在编辑器中运行。")
            } else {
                tr("已在 SQL 编辑器打开；当前未选中连接，文档为只读，请在编辑器中选择连接后再运行。")
            };
            write_sql_notice(target, app, SqlNotice::Info(message.to_string()));
        }
        Ok(Err(error)) => write_sql_notice(
            target,
            app,
            SqlNotice::Error(tr_fmt("打开 SQL 编辑器失败：{}", &[&error])),
        ),
        Err(window_error) => {
            let detail = window_error.to_string();
            write_sql_notice(
                target,
                app,
                SqlNotice::Error(tr_fmt(
                    "主窗口不可用，无法打开 SQL 编辑器：{}",
                    &[&detail],
                )),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    // 不用 `use super::*`：外层把 `gpui_kit::*` 引进来了，其中也有一个 `test`
    // 属性宏，glob 过来会把标准 `#[test]` 遮住。
    use super::{
        ACTIVITY_ALL, ACTIVITY_ROWS, CapFilter, SqlEntryAction, activity_action_label,
        chip_text, classify_sql_entry, clip_activity, list_range, list_width,
        normalize_extension_name, passes, short_time, state_label,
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
    fn filters_follow_the_five_states() {
        let installed = entry("httpfs", true, false);
        let built_in = entry("json", true, true);
        let missing = entry("postgres_scanner", false, false);
        let entries = vec![installed, built_in, missing];

        assert_eq!(CapFilter::All.count(&entries), 3);
        // 内置单独成档：它随引擎自带、没有文件可重装，混在「已安装」里会让计数对不上
        assert_eq!(CapFilter::BuiltIn.count(&entries), 1);
        // 「已安装」档只认 Installed 态，不含 BuiltIn
        assert_eq!(CapFilter::Installed.count(&entries), 1);
        assert_eq!(CapFilter::Drift.count(&entries), 0);
        assert_eq!(CapFilter::Missing.count(&entries), 1);
        // 档位下标与 TabBar 选中态一一对应（五档）
        assert_eq!(CapFilter::BuiltIn.index(), 1);
        assert_eq!(CapFilter::from_index(4), CapFilter::Missing);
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
    fn list_starts_at_46_percent_and_drags_within_bounds() {
        let viewport = px(1000.0);
        assert_eq!(f32::from(list_width(viewport)), 460.0);
        let range = list_range(viewport);
        assert_eq!(f32::from(range.start), 360.0);
        assert_eq!(f32::from(range.end), 620.0);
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

    #[test]
    fn sql_entry_classifies_management_keywords() {
        // INSTALL：跳过 IF NOT EXISTS、提取名字、忽略 FROM community 仓库子句与尾分号
        assert_eq!(
            classify_sql_entry("INSTALL postgres_scanner;"),
            SqlEntryAction::Install {
                name: "postgres_scanner".to_string()
            }
        );
        assert_eq!(
            classify_sql_entry("install if not exists oracle_scanner from community"),
            SqlEntryAction::Install {
                name: "oracle_scanner".to_string()
            }
        );
        assert_eq!(
            classify_sql_entry("INSTALL \"excel\""),
            SqlEntryAction::Install {
                name: "excel".to_string()
            }
        );
        // LOAD / UNLOAD 映射项目策略开 / 关
        assert_eq!(
            classify_sql_entry("LOAD excel"),
            SqlEntryAction::SetPolicy {
                name: "excel".to_string(),
                allowed: true
            }
        );
        assert_eq!(
            classify_sql_entry("UNLOAD mysql_scanner;"),
            SqlEntryAction::SetPolicy {
                name: "mysql_scanner".to_string(),
                allowed: false
            }
        );
    }

    #[test]
    fn sql_entry_routes_other_sql_to_editor() {
        // 只读查询 / PRAGMA / 空串 / 多语句 / 缺扩展名的 INSTALL 都不在小面板执行，统一转编辑器。
        for sql in [
            "SELECT * FROM duckdb_extensions();",
            "PRAGMA database_list;",
            "WITH x AS (SELECT 1) SELECT * FROM x",
            "",
            "SELECT 1; SELECT 2;",
            "INSTALL",
        ] {
            assert_eq!(
                classify_sql_entry(sql),
                SqlEntryAction::OpenInEditor,
                "应转编辑器：{sql:?}"
            );
        }
    }

    #[test]
    fn extension_name_is_trimmed_of_quotes_and_space() {
        assert_eq!(
            normalize_extension_name("  `postgres_scanner` "),
            "postgres_scanner"
        );
        assert_eq!(normalize_extension_name("'excel'"), "excel");
    }
}
