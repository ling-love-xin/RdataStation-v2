//! 分析引擎健康度面板：Bottom Sheet 的实体、轮询与全部写操作。
//!
//! 结构约定（`docs/architecture/ui/status-bar-analysis-engine.md` §4.2）：
//! - 本文件持快照 + 轮询 + 处置动作；版式在 `sections.rs`，纯判断在 `format.rs`。
//! - render 只读 `self.snapshot`（快照渲染），采样一律在后台 executor。
//! - 写限制走 `settings::SettingsService`（与设置页同一个真值），面板自己不发 SQL。
//!
//! 为什么动作都是 `&mut App` 的**自由函数**：0.10 的 `Context<Self>` 不 Deref 到
//! `App`，而设置服务要 `&mut App`；先改实体状态（`entity.update`）再写设置，
//! 两次借用互不重叠。

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use super::format::{chip_text, clock_text, human_bytes, percent_text};
use super::sections;
use super::ui;
use crate::view::WorkbenchView;
use engine::duckdb::health::EngineSnapshot;
use engine::duckdb::instance::SessionRole;
use gpui_kit::assets::IconName as CatalogIcon;
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::button::Button;
use gpui_kit::component::input::InputState;
use gpui_kit::component::popover::{Popover, PopoverState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::*;
use shared::i18n::tr;

/// 一次采样的结果（引擎没起 / 采到了 / 采样失败）。
pub(super) enum Probe {
    NotStarted,
    Ready(Box<EngineSnapshot>),
    Failed(String),
}

/// 后台采一次（`control` 连接上的短 SQL + 纯内存会话列表）。
async fn probe_once(executor: BackgroundExecutor) -> Probe {
    executor
        .spawn(async {
            match engine::duckdb::instance::current() {
                None => Probe::NotStarted,
                Some(instance) => match instance.snapshot() {
                    Ok(snapshot) => Probe::Ready(Box::new(snapshot)),
                    Err(error) => Probe::Failed(error.to_string()),
                },
            }
        })
        .await
}

/// 面板实体。
pub struct EngineHealthView {
    /// 最近一次成功快照（失败时保留上一份，界面标注数据停在几点）。
    pub(super) snapshot: Option<EngineSnapshot>,
    /// 最近一次失败原因（成功即清）。
    pub(super) error: Option<String>,
    /// 轮询是否已拉起（防重入；实体销毁时随 `Weak` 升级失败退出）。
    polling: bool,
    /// 只读项目：看得到全部读数，改设置被拦在入口。
    pub(super) read_only: bool,
    /// 等待二次确认的会话 id（关闭会话会让它的 TEMP 表一起消失）。
    pub(super) confirm_close: Option<String>,
    /// 行内提示（成功 / 被拦的说明），由用户动作写入，采样不清它。
    pub(super) note: Option<String>,
    /// 自定义内存上限（MB）。
    mem_input: Entity<InputState>,
    /// 自定义溢写上限（GB）。
    temp_input: Entity<InputState>,
}

impl EngineHealthView {
    fn new(window: &mut Window, cx: &mut Context<Self>, read_only: bool) -> Self {
        let mem_input = cx.new(|cx| InputState::new(window, cx).placeholder("256 – 16384"));
        let temp_input = cx.new(|cx| InputState::new(window, cx).placeholder("1 – 64"));
        Self {
            snapshot: None,
            error: None,
            polling: false,
            read_only,
            confirm_close: None,
            note: None,
            mem_input,
            temp_input,
        }
    }

    /// 起轮询：先采一次（打开即有数），此后每 2 秒一次。
    ///
    /// Sheet 关闭 → 实体释放 → `weak.update` 返回 `Err` → 循环退出；不额外存句柄。
    fn ensure_poll(&mut self, cx: &mut Context<Self>) {
        if self.polling {
            return;
        }
        self.polling = true;
        let weak = cx.entity().downgrade();
        let executor = cx.background_executor().clone();
        cx.spawn(async move |_this, cx| {
            loop {
                let probe = probe_once(executor.clone()).await;
                let keep = weak.update(cx, |view, cx| {
                    view.apply_probe(probe);
                    cx.notify();
                    true
                });
                if keep.is_err() {
                    break;
                }
                executor.timer(Duration::from_secs(2)).await;
            }
        })
        .detach();
    }

    /// 把采样结果写进状态（不清 `note`：那是用户刚操作完的回执）。
    fn apply_probe(&mut self, probe: Probe) {
        match probe {
            Probe::Ready(snapshot) => {
                self.snapshot = Some(*snapshot);
                self.error = None;
            }
            Probe::Failed(error) => self.error = Some(error),
            Probe::NotStarted => {
                self.snapshot = None;
                self.error = None;
            }
        }
    }

    /// 「刷新」：立刻补采一次（不打断 2 秒节拍）。
    pub(super) fn refresh_now(&mut self, cx: &mut Context<Self>) {
        if !self.polling {
            self.ensure_poll(cx);
            return;
        }
        let weak = cx.entity().downgrade();
        let executor = cx.background_executor().clone();
        cx.spawn(async move |_this, cx| {
            let probe = probe_once(executor).await;
            weak.update(cx, |view, cx| {
                view.apply_probe(probe);
                cx.notify();
            })
        })
        .detach();
    }

    pub(super) fn mem_input(&self) -> &Entity<InputState> {
        &self.mem_input
    }

    pub(super) fn temp_input(&self) -> &Entity<InputState> {
        &self.temp_input
    }
}

impl Render for EngineHealthView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity();
        sections::body(self, &entity, cx)
    }
}

/// 面板（底栏点击入口）：贴触发 chip **向上**开的浮层。
///
/// 为什么不是底部 `Sheet`（用户 2026-12-09：「区域不应该完全填充」「大小高低应该是合理的」）：
/// `Placement::Bottom` 的实现是 `bottom_0().left_0().right_0()`（`vendor/gpui-component/src/sheet.rs`），
/// 横向必然占满整窗、纵向自带 `flex_1 + overflow_y_scrollbar` 的满高滚动区 —— 一条状态栏
/// 上的读数面板不该吃掉整个底边。`Sheet` 也没有 anchor 能力（四种 placement 全是边缘贴边），
/// 所以「贴按钮开」只能走 `Popover`。
///
/// 实体按需建：打开时 `cx.new`（`on_open_change(true)`），关闭即丢引用 —— 轮询持的是
/// `Weak`（见 [`EngineHealthView::ensure_poll`]），升级失败自然退出，不常驻后台节拍。
///
/// 槽位必须**跨帧存活**：本函数每次渲染（状态栏一帧一次）都会被重新调用，若在这里
/// `Rc::new` 一个新槽位，`on_open_change` 写进的是**上一帧**那个 Rc，而内容闭包读的
/// 是本帧新建的空 Rc —— 面板就会渲染成 `p_3` 撑出来的一个 24px 空白方块（真机
/// 2026-12-11 反馈的「弹出很小很小的页面」）。故走 `window.use_keyed_state`，与
/// `Popover` 自己存 `PopoverState` 是同一套元素状态。
pub fn engine_popover(
    read_only: bool,
    workbench: WeakEntity<WorkbenchView>,
    trigger: Button,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let slot = window.use_keyed_state("engine-health-slot", cx, |_, _| {
        Rc::new(RefCell::new(None::<Entity<EngineHealthView>>))
    });
    let slot_open = slot.clone();
    let slot_content = slot.clone();
    Popover::new("engine-health-popover")
        // 触发容器不参与压缩：状态栏右区条目多，flex 收缩会把 chip 挤到看不见
        //（原来的手搓 chip 自带 `flex_none()`，换成 Popover 外壳后要补回来）。
        .flex_none()
        // 锚在状态栏 chip 上：向上开、与按钮左沿对齐（`Anchor::TopLeft` 是向下开，别抄错）
        .anchor(Anchor::BottomLeft)
        .overlay_closable(true)
        .on_open_change(move |open, window, cx| {
            if *open {
                let view = cx.new(|cx| EngineHealthView::new(window, cx, read_only));
                view.update(cx, |view, cx| view.ensure_poll(cx));
                *slot_open.read(cx).borrow_mut() = Some(view);
            } else {
                *slot_open.read(cx).borrow_mut() = None;
            }
        })
        .trigger(trigger)
        .content(move |_state, _window, cx| {
            // 内容闭包每帧重跑：只读槽位，不在这里建实体
            let entity = slot_content.read(cx).borrow().clone();
            let Some(entity) = entity else {
                return div().into_any_element();
            };
            panel(&entity, workbench.clone(), cx)
        })
        .into_any_element()
}

/// 浮层本体：标题（面板名 + 引擎版本）→ 可滚动的四块 → 页脚。
///
/// `cx` 由 `Popover::content` 给（`&mut Context<PopoverState>`），只当 `&App` 用：
/// 主体交给 `Render for EngineHealthView`（`sections::body`），页脚在这里拼。
fn panel(
    entity: &Entity<EngineHealthView>,
    workbench: WeakEntity<WorkbenchView>,
    cx: &mut Context<PopoverState>,
) -> AnyElement {
    let theme = cx.theme().clone();
    let version = entity
        .read(cx)
        .snapshot
        .as_ref()
        .map(|snapshot| snapshot.version.clone())
        .unwrap_or_else(|| "DuckDB".to_string());
    // 页脚要能收面板：「打开设置」先关浮层再跳页，否则设置对话框会压在浮层上面
    let popover = cx.entity();
    div()
        .id("engine-health-panel")
        .v_flex()
        .w(rems(ui::PANEL_WIDTH))
        .max_h(rems(ui::PANEL_MAX_HEIGHT))
        .gap_2()
        .child(
            div()
                .h_flex()
                .w_full()
                .items_center()
                .gap_2()
                .child(tr("分析引擎"))
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.colors.muted_foreground)
                        .child(format!("{version} · 单实例")),
                ),
        )
        .child(
            div()
                .id("engine-health-body")
                // 高度 auto + 封顶：不用 `flex_1`（auto 高度容器里会塌成 0 高，
                // 见 `ui::PANEL_BODY_MAX_HEIGHT` 的注释）
                .max_h(rems(ui::PANEL_BODY_MAX_HEIGHT))
                .overflow_y_scrollbar()
                .child(entity.clone()),
        )
        .child(sections::footer(entity, workbench, popover, cx))
        .into_any_element()
}

// ===== 写操作（自由函数：设置服务要 &mut App） =====

/// 内存上限预设（MB）：512 MB / 1 / 2 / 4 / 8 GB。
pub(super) const MEMORY_PRESETS_MB: &[i64] = &[512, 1024, 2048, 4096, 8192];
/// 语句超时预设（毫秒）：0 = 不限时。
pub(super) const TIMEOUT_PRESETS_MS: &[i64] = &[0, 5000, 10000, 30000, 60000, 120_000];
/// 溢写上限预设（GB）：0 = 跟随磁盘（DuckDB 默认「可用空间 90%」）。
pub(super) const TEMP_PRESETS_GB: &[i64] = &[0, 2, 4, 8, 16];

fn note(entity: &Entity<EngineHealthView>, text: impl Into<String>, app: &mut App) {
    let text = text.into();
    entity.update(app, |view, cx| {
        view.note = Some(text);
        cx.notify();
    });
}

pub(super) fn set_memory_mb(entity: Entity<EngineHealthView>, mb: i64, app: &mut App) {
    if entity.read(app).read_only {
        note(&entity, "只读项目不能改分析引擎设置", app);
        return;
    }
    if !(256..=16_384).contains(&mb) {
        note(
            &entity,
            format!("内存上限只接受 256–16384 MB（收到 {mb}）"),
            app,
        );
        return;
    }
    settings::SettingsService::set_memory_limit_mb(mb, app);
    note(
        &entity,
        format!("内存上限已改为 {}（下一次分配生效）", memory_label(mb)),
        app,
    );
}

pub(super) fn set_timeout_ms(entity: Entity<EngineHealthView>, ms: i64, app: &mut App) {
    if entity.read(app).read_only {
        note(&entity, "只读项目不能改分析引擎设置", app);
        return;
    }
    settings::SettingsService::set_statement_timeout_ms(ms, app);
    note(
        &entity,
        format!("语句超时已改为 {}", timeout_label(ms)),
        app,
    );
}

pub(super) fn set_temp_gb(entity: Entity<EngineHealthView>, gb: i64, app: &mut App) {
    if entity.read(app).read_only {
        note(&entity, "只读项目不能改分析引擎设置", app);
        return;
    }
    if !(gb == 0 || (1..=64).contains(&gb)) {
        note(
            &entity,
            format!("溢写上限只接受 0 或 1–64 GB（收到 {gb}）"),
            app,
        );
        return;
    }
    settings::SettingsService::set_max_temp_size_gb(gb, app);
    note(&entity, format!("溢写上限已改为 {}", temp_label(gb)), app);
}

/// 从自定义输入框读值并应用（解析失败只提示，不猜单位）。
pub(super) fn apply_custom_memory(entity: Entity<EngineHealthView>, app: &mut App) {
    let raw = entity.read(app).mem_input.read(app).value();
    match raw.trim().parse::<i64>() {
        Ok(mb) => set_memory_mb(entity, mb, app),
        Err(_) => note(
            &entity,
            format!("「{}」不是整数（单位 MB）", raw.trim()),
            app,
        ),
    }
}

pub(super) fn apply_custom_temp(entity: Entity<EngineHealthView>, app: &mut App) {
    let raw = entity.read(app).temp_input.read(app).value();
    match raw.trim().parse::<i64>() {
        Ok(gb) => set_temp_gb(entity, gb, app),
        Err(_) => note(
            &entity,
            format!("「{}」不是整数（单位 GB）", raw.trim()),
            app,
        ),
    }
}

/// 「取消」：只中断这一条语句，会话还能继续用。
pub(super) fn cancel_running(entity: Entity<EngineHealthView>, session_id: String, app: &mut App) {
    let Some(instance) = engine::duckdb::instance::current() else {
        note(&entity, "分析引擎没在跑，没有可取消的语句", app);
        return;
    };
    match instance.interrupt_conn(&session_id) {
        Ok(true) => note(&entity, "已请求中断这条语句；会话仍可用", app),
        Ok(false) => note(&entity, "这条会话当前没有在执行语句", app),
        Err(error) => note(&entity, format!("取消失败：{error}"), app),
    }
}

/// 「关闭」第一步：置确认态（关闭会话会让它的 TEMP 表一起消失）。
pub(super) fn request_close_session(
    entity: Entity<EngineHealthView>,
    session_id: String,
    app: &mut App,
) {
    entity.update(app, |view, cx| {
        view.confirm_close = Some(session_id);
        cx.notify();
    });
}

/// 「关闭」第二步：确认后真的关（`close_session` 幂等，已关则返回 false）。
pub(super) fn confirm_close_session(entity: Entity<EngineHealthView>, app: &mut App) {
    let Some(session_id) = entity.read(app).confirm_close.clone() else {
        return;
    };
    entity.update(app, |view, cx| {
        view.confirm_close = None;
        cx.notify();
    });
    let Some(instance) = engine::duckdb::instance::current() else {
        note(&entity, "分析引擎没在跑", app);
        return;
    };
    if instance.close_session(&session_id) {
        note(&entity, "已关闭会话（它的临时表已随之清理）", app);
    } else {
        note(&entity, "这条会话已经关掉了", app);
    }
}

/// 取消确认（点了「不了」）。
pub(super) fn cancel_confirm_close(entity: Entity<EngineHealthView>, app: &mut App) {
    entity.update(app, |view, cx| {
        view.confirm_close = None;
        cx.notify();
    });
}

/// 「全部关闭」：只关用户 / 进程会话，系统会话保留（全局迁移靠它）。
pub(super) fn request_close_all(entity: Entity<EngineHealthView>, app: &mut App) {
    entity.update(app, |view, cx| {
        view.confirm_close = Some(ALL_SESSIONS.into());
        cx.notify();
    });
}

/// 「全部关闭」确认后执行。
pub(super) fn confirm_close_all(entity: Entity<EngineHealthView>, app: &mut App) {
    entity.update(app, |view, cx| {
        view.confirm_close = None;
        cx.notify();
    });
    let Some(instance) = engine::duckdb::instance::current() else {
        note(&entity, "分析引擎没在跑", app);
        return;
    };
    let Some(snapshot) = entity.read(app).snapshot.clone() else {
        note(&entity, "还没有读数，稍后再试", app);
        return;
    };
    let mut closed = 0usize;
    for session in &snapshot.sessions {
        if session.role != SessionRole::System && instance.close_session(&session.id) {
            closed += 1;
        }
    }
    note(
        &entity,
        format!("已关闭 {closed} 条会话（系统会话保留）"),
        app,
    );
}

/// 「现在启动」：同步起引擎（本地 DuckDB 打开很快；与设置侧 sink 的取舍一致）。
pub(super) fn start_engine(entity: Entity<EngineHealthView>, app: &mut App) {
    match engine::duckdb::instance::instance() {
        Ok(_) => {
            note(&entity, "分析引擎已启动", app);
            entity.update(app, |view, cx| view.refresh_now(cx));
        }
        Err(error) => note(&entity, format!("启动失败：{error}"), app),
    }
}

/// 「全部关闭」用的哨兵 id（不会和真实会话 id 撞）。
pub(super) const ALL_SESSIONS: &str = "__all_sessions__";

// ===== 文案 =====

pub(super) fn memory_label(mb: i64) -> String {
    if mb % 1024 == 0 {
        format!("{} GB", mb / 1024)
    } else {
        format!("{mb} MB")
    }
}

pub(super) fn timeout_label(ms: i64) -> String {
    if ms == 0 {
        "不限时".to_string()
    } else {
        format!("{} 秒", ms / 1000)
    }
}

pub(super) fn temp_label(gb: i64) -> String {
    if gb == 0 {
        "跟随磁盘（90%）".to_string()
    } else {
        format!("{gb} GB")
    }
}

/// 底栏 chip 的文案（状态栏与面板共用同一口径）。
pub fn engine_chip_text() -> String {
    match engine::duckdb::instance::current() {
        None => chip_text(false, 0),
        Some(instance) => chip_text(
            true,
            instance.sessions().iter().filter(|s| s.running).count(),
        ),
    }
}

/// 快照时间（页脚「上次刷新」）；没采到过给 `—`。
pub(super) fn clock_of(view: &EngineHealthView) -> String {
    match &view.snapshot {
        Some(snapshot) => clock_text(snapshot.taken_at_ms),
        None => "—".to_string(),
    }
}

/// 内存一句话（面板与 chip 共用）：`1.8 GB / 4 GB · 45%`。
pub(super) fn memory_sentence(snapshot: &EngineSnapshot) -> String {
    let used = snapshot.memory.database_bytes.unwrap_or(0);
    format!(
        "{} / {} · {}",
        human_bytes(used),
        human_bytes(snapshot.memory.limit_bytes),
        percent_text(snapshot.memory_ratio())
    )
}

/// 面板里的小图标（统一尺寸；用资产目录里的 `CatalogIcon`，它有 `Database`）。
pub(super) fn small_icon(icon: CatalogIcon, color: Hsla) -> impl IntoElement {
    Icon::new(icon).size_3p5().text_color(color)
}

/// 面板处置按钮的统一构造（小号 = 28px 高）。
pub(super) fn panel_button(id: impl Into<SharedString>, label: impl Into<SharedString>) -> Button {
    Button::new(ElementId::Name(id.into())).small().label(label)
}
