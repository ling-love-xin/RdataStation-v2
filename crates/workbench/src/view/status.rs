//! 状态栏纯函数部件（Mock 指示、侧栏开关、LSP 指示、隐藏态还原）。
//!
//! 自 `view.rs` 拆分（行为不变）。

use shared::i18n::tr;
use shared::task::TaskState;

use gpui_kit::component::button::{Button, ButtonCustomVariant, ButtonVariants};
use gpui_kit::component::list::ListItem;
use gpui_kit::component::popover::Popover;
use gpui_kit::component::progress::Progress;
use gpui_kit::component::scroll::ScrollableElement as _;

use crate::services::task_center::{TaskCenter, TaskSnapshot};

use super::*;

/// 状态栏的 Mock 任务指示（有任务在跑时才给）：`◐ Mock 生成中 40%`（出口类任务给阶段名）
/// 与一个可取消任务尾部的「取消」。
///
/// 为何放在状态栏、而不与 D38 的「状态单点」相冲：D38 管的是**读数放在哪**（进度详情仍在
/// 它自己的中央表头 / 右 Dock 清单下），而这里解决另一个问题——面板被切走、中央 tab 被关掉时
/// **任务还在跑却看不见也取消不了**。所以它只给「在跑 + 取消」，不重复进度条。
///
/// 状态取自面板实体（单一权威）而不是往 `Shared` 再存一份：读别的面板实体在宿主 render 里
/// 已有先例（右栏「存档详情」读资产库面板的选中项）。
pub(super) fn mock_status_chip(panel: Entity<MockPanel>, cx: &mut App) -> Div {
    // 颜色先取出来：`cx.theme()` 借了 cx，而下面读面板 / 挂回调还要用 cx
    let (fg, hover_bg) = {
        let theme = cx.theme();
        (theme.colors.primary_foreground, theme.colors.primary_active)
    };
    let (status, cancellable, cancel_requested) = {
        let view = panel.read(cx);
        // 文案 / 百分比 / ETA / 能不能取消一次拿全（口径都在 mock crate，宿主只摆位置）
        let Some(status) = view.job_status() else {
            return div();
        };
        (status, status.cancellable, status.cancel_requested)
    };

    let mut chip = div()
        .h_flex()
        .items_center()
        .gap_1()
        .px_1()
        .rounded_sm()
        .text_color(fg)
        .child(div().child(status.label()))
        // 迷你进度条：切走中央 tab / 整个 Mock 面板时，任务还在跑——
        // 状态栏是唯一一直在那儿的地方，走到哪了在这里看
        .child(
            div()
                .w(mock::ui::STATUS_BAR_BAR_WIDTH)
                .flex_none()
                .child(job_progress_bar(
                    "status-bar",
                    status.percent(),
                    status.indeterminate(),
                    JobBarSize::Mini,
                    // 状态栏是品牌珊瑚底：条取配对前景色（组件默认的强调色在珊瑚底上读不清）
                    Some(fg),
                    cx,
                )),
        );
    // 剩余时间：与百分比是同一件事的两头（走到哪了 / 还要多久）
    if let Some(text) = status.eta.and_then(eta_text_compact) {
        chip = chip.child(div().child(text));
    }
    if cancellable {
        // 出口类任务不可取消（DuckDB / 文件系统内没有中断点），所以那一档只给文字
        let mut cancel = div()
            .id("status-mock-cancel")
            .role(gpui::Role::Button)
            .px_1()
            .rounded_sm()
            .text_color(fg)
            .child(if cancel_requested {
                "正在取消…"
            } else {
                "取消"
            });
        if !cancel_requested {
            cancel = cancel
                .cursor_pointer()
                .hover(move |s| s.bg(hover_bg))
                .on_click(move |_, _, app| {
                    panel.update(app, |panel, cx| panel.cancel_job(cx));
                });
        }
        chip = chip.child(cancel);
    }
    chip
}

/// 状态栏开关按钮（自绘，对齐设计稿 .sb-btn）：图标 + 文字 + hover 高亮。
pub(super) fn sb_toggle(
    id: &'static str,
    icon: impl Into<Icon>,
    label: impl Into<SharedString>,
    fg: Hsla,
    hover_bg: Hsla,
    on_click: impl Fn(&mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .h_flex()
        .items_center()
        .gap_1()
        .px_1()
        .rounded_sm()
        .cursor_pointer()
        .text_color(fg)
        .hover(move |s| s.bg(hover_bg))
        .child(Icon::new(icon).size_3p5())
        .child(div().child(label.into()))
        .on_click(move |_, _, app| on_click(app))
}

/// 状态栏 LSP 指示的（图标，文案）（**纯函数，可单测**）
///
/// 状态优先级：**就绪 > 启动中 > 拦住（停止 / 启动失败 / 断开）> 未启用**。
/// 图标用完整 Lucide 目录（组件子集里没有 `server-*` 系列）。
///
/// `NotAvailable` 是当前唯一会出现在真机上的那一档：本版没有语言服务驱动（M7 F-5 的口径
/// ①「本版如实不提供」，见矩阵 §7.7）。其余四档保留，是因为状态栏这块**必须**能表达
/// "将来接上驱动后会出现的四种状态"——判据函数一旦被删，重建时又得从零写一遍。
pub fn lsp_status_chip(
    running: bool,
    initialized: bool,
    block: Option<&LspBlock>,
) -> (CatalogIcon, String) {
    if running && initialized {
        (CatalogIcon::Server, "语言服务：就绪".to_string())
    } else if running {
        (CatalogIcon::ServerCog, "语言服务：启动中".to_string())
    } else {
        match block {
            Some(LspBlock::Manual) => (CatalogIcon::ServerOff, "语言服务：已停止".to_string()),
            Some(LspBlock::StartFailed(reason)) => (
                CatalogIcon::ServerOff,
                format!("语言服务：未启动（{reason}）"),
            ),
            Some(LspBlock::Crashed(reason)) => (
                CatalogIcon::ServerCrash,
                format!("语言服务：已断开（{reason}）"),
            ),
            Some(LspBlock::NotAvailable) => {
                (CatalogIcon::ServerOff, "语言服务：本版未启用".to_string())
            }
            None => (CatalogIcon::ServerOff, "语言服务：未启动".to_string()),
        }
    }
}

/// 语言服务"为什么没在跑"（状态栏文案用；工作台自有类型，不依赖编辑器 crate）
///
/// 与旧 `editor::ports::editor_lsp::LspBlock` 同形，搬到本层的原因：状态栏是工作台的 UI，
/// 门禁 ② 不许它 import 编辑器 crate，而这块文案判据（哪个原因配哪个图标 / 前缀）是纯展示逻辑。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LspBlock {
    /// 用户手动停止
    Manual,
    /// 启动失败（环境 / spawn）
    StartFailed(String),
    /// 运行中断开
    Crashed(String),
    /// 本版没有语言服务驱动（M7 F-5 口径 ①；真机当前恒落这一档）
    NotAvailable,
}

/// LSP 管理器浮层内容：状态 + 本版口径说明（**无启停按钮**：没有驱动就没有可启停的对象）
///
/// 从 `entity` 现读面板数在旧实现里有意义（端口每次重绘都重读），本版没有端口，
/// 所以只给"状态 + 为什么没有"两件事——比摆两个永远 disabled 的按钮诚实。
pub(super) fn render_lsp_manager(cx: &mut App) -> AnyElement {
    let block = LspBlock::NotAvailable;
    let (icon, label) = lsp_status_chip(false, false, Some(&block));
    let muted = cx.theme().colors.muted_foreground;

    let mut body = div()
        .v_flex()
        .gap_2()
        .p_3()
        .w(rems(ui::STATUS_LSP_MANAGER_WIDTH));
    body = body.child(
        div()
            .h_flex()
            .items_center()
            .gap_2()
            .child(Icon::new(icon).size_3p5())
            .child(div().text_sm().child(tr("语言服务（LSP）"))),
    );
    body = body.child(div().text_sm().child(label));
    body = body.child(
        div()
            .text_xs()
            .text_color(muted)
            .child(tr("Python 语言服务（jedi-language-server）尚未接入本版编辑器面板。")),
    );
    body = body.child(
        div()
            .text_xs()
            .text_color(muted)
            .child(tr("SQL 模式不使用外部语言服务：诊断由本地目录判据承担，打字期实时。")),
    );
    body.into_any_element()
}

/// 状态栏最小任务中心入口：Popover 内展示进度、取消、终态和错误。
pub(super) fn task_center_item(
    center: TaskCenter,
    host: WeakEntity<WorkbenchView>,
    cx: &mut App,
) -> AnyElement {
    let active = center.active_count();
    let label = if active > 0 {
        format!("任务 {active}")
    } else {
        tr("任务").to_string()
    };
    let (fg, hover) = {
        let colors = &cx.theme().colors;
        (colors.primary_foreground, colors.primary_active)
    };

    let content_center = center.clone();
    let content_host = host.clone();

    Popover::new("status-task-center-popover")
        .anchor(gpui_kit::Anchor::BottomRight)
        .offset(crate::ui::STATUS_LSP_OFFSET)
        .trigger(
            Button::new("status-task-center")
                .custom(
                    ButtonCustomVariant::new(cx)
                        .color(cx.theme().transparent)
                        .foreground(fg)
                        .hover(hover),
                )
                .xsmall()
                .label(label)
                .tooltip(tr("后台任务")),
        )
        .content(move |_state, _window, cx| {
            render_task_center(&content_center, &content_host, cx)
        })
        .into_any_element()
}

fn render_task_center(
    center: &TaskCenter,
    host: &WeakEntity<WorkbenchView>,
    cx: &mut App,
) -> AnyElement {
    let snapshots = center.snapshots();
    let has_terminal = snapshots
        .iter()
        .any(|item| item.state.is_terminal());
    let muted = cx.theme().colors.muted_foreground;

    let header = div()
        .h_flex()
        .items_center()
        .justify_between()
        .gap_2()
        .child(div().text_sm().child(tr("任务中心")))
        .when(has_terminal, |row| {
            let center = center.clone();
            let host = host.clone();
            row.child(
                Button::new("task-center-clear-finished")
                    .ghost()
                    .xsmall()
                    .label(tr("清理已结束"))
                    .on_click(move |_, _, cx| {
                        center.clear_finished();
                        if let Some(view) = host.upgrade() {
                            view.update(cx, |_, cx| cx.notify());
                        }
                    }),
            )
        });

    let mut body = div()
        .v_flex()
        .gap_2()
        .p_3()
        .w(rems(23.0))
        .child(header);

    if snapshots.is_empty() {
        body = body.child(
            div()
                .py_5()
                .text_center()
                .text_xs()
                .text_color(muted)
                .child(tr("暂无后台任务")),
        );
        return body.into_any_element();
    }

    let mut list = div()
        .v_flex()
        .gap_1()
        .max_h(rems(20.0))
        .min_h_0()
        .overflow_y_scrollbar();

    for snapshot in snapshots {
        list = list.child(task_row(snapshot, center, host, cx));
    }

    body.child(list).into_any_element()
}

fn task_row(
    snapshot: TaskSnapshot,
    center: &TaskCenter,
    host: &WeakEntity<WorkbenchView>,
    cx: &mut App,
) -> AnyElement {
    let muted = cx.theme().colors.muted_foreground;
    let danger = cx.theme().colors.danger;
    let success = cx.theme().colors.success;
    let primary = cx.theme().colors.primary;

    let status_color = match &snapshot.state {
        TaskState::Failed(_) => danger,
        TaskState::Cancelled => muted,
        TaskState::Done(_) => success,
        _ => primary,
    };
    let detail_color = if snapshot.error().is_some() {
        danger
    } else {
        muted
    };

    let mut text = div()
        .v_flex()
        .flex_1()
        .min_w_0()
        .gap_1()
        .child(
            div()
                .h_flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_sm()
                        .text_ellipsis()
                        .child(snapshot.title.clone()),
                )
                .child(
                    div()
                        .flex_none()
                        .text_xs()
                        .text_color(status_color)
                        .child(snapshot.state.label()),
                ),
        );

    if let Some(detail) = snapshot.detail.as_ref() {
        text = text.child(
            div()
                .text_xs()
                .text_color(detail_color)
                .child(detail.clone()),
        );
    }

    if snapshot.progress.is_some() || snapshot.indeterminate {
        let progress = Progress::new(format!("task-progress-{}", snapshot.id))
            .loading(snapshot.indeterminate && snapshot.progress.is_none())
            .value(snapshot.progress.unwrap_or(0.0))
            .color(status_color)
            .small();
        text = text.child(div().w_full().child(progress));
    }

    let id = snapshot.id;
    let cancellable = snapshot.cancellable();
    let action_center = center.clone();
    let action_host = host.clone();

    ListItem::new(format!("task-row-{id}"))
        .px_2()
        .py_2()
        .suffix(move |_window, _cx| {
            if cancellable {
                let center = action_center.clone();
                let host = action_host.clone();
                Button::new(format!("task-cancel-{id}"))
                    .ghost()
                    .xsmall()
                    .label(tr("取消"))
                    .on_click(move |_, _, cx| {
                        center.request_cancel(id);
                        if let Some(view) = host.upgrade() {
                            view.update(cx, |_, cx| cx.notify());
                        }
                    })
            } else {
                let center = action_center.clone();
                let host = action_host.clone();
                Button::new(format!("task-dismiss-{id}"))
                    .ghost()
                    .xsmall()
                    .label(tr("移除"))
                    .on_click(move |_, _, cx| {
                        center.dismiss(id);
                        if let Some(view) = host.upgrade() {
                            view.update(cx, |_, cx| cx.notify());
                        }
                    })
            }
        })
        .child(text)
        .into_any_element()
}

/// 完全隐藏切换的纯状态转移：返回 `(新模式, 新快照)`。
///
/// - 非隐藏态 → 隐藏：记录当前模式到快照；
/// - 隐藏态 → 恢复：按快照还原（快照异常为 Hidden 时兜底展开）。
///
/// 纯函数，供状态栏开关与契约测试共用。
pub fn toggle_hidden_mode(mode: SidebarMode, snapshot: SidebarMode) -> (SidebarMode, SidebarMode) {
    if mode == SidebarMode::Hidden {
        (restore_snapshot(snapshot), snapshot)
    } else {
        (SidebarMode::Hidden, mode)
    }
}

/// 切换单侧「完全隐藏」：隐藏前记录当前模式快照，恢复时按快照还原，
/// 保证「收起」等状态在完全隐藏 / 恢复往返后不丢失。
pub(super) fn toggle_sidebar_hidden(
    shared: &Shared,
    entity: &Entity<WorkbenchView>,
    is_left: bool,
    app: &mut App,
) {
    let (mode, snapshot) = if is_left {
        (&shared.left_mode, &shared.left_mode_before_hidden)
    } else {
        (&shared.right_mode, &shared.right_mode_before_hidden)
    };
    let (next_mode, next_snapshot) = toggle_hidden_mode(mode.get(), snapshot.get());
    mode.set(next_mode);
    snapshot.set(next_snapshot);
    entity.update(app, |_, cx| cx.notify());
}

/// 还原快照模式；快照异常为 Hidden 时兜底为展开（防御性）。
pub(crate) fn restore_snapshot(mode: SidebarMode) -> SidebarMode {
    if mode == SidebarMode::Hidden {
        SidebarMode::Expanded
    } else {
        mode
    }
}
