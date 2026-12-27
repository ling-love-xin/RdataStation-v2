// 责任: 历史面板的**渲染**——搜索行、筛选行（含「只看收藏」）、列表（星标 / 删除）、加载更多、空态。
//
// 边界：只读 `HistoryPanel` 的访问器，所有点击回跳到 `HistoryPanel` 的方法
// （副作用全在 mod.rs 的事件路径里，这里不读盘、不改状态）。
// 控件一律用 `gpui_kit::component`（Input / TabBar / Button / ListItem / Empty / Alert），
// 颜色一律取主题；结构尺寸用 `rems(常量)`。

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Icon;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::alert::Alert;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::empty::{Empty, EmptyDescription, EmptyHeader, EmptyTitle};
use gpui_kit::component::input::Input;
use gpui_kit::component::list::ListItem;
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::{HistoryPanel, PANEL_PADDING};

/// 收藏星标（全量图标集在 `gpui_kit::assets`，组件兼容子集里没有 `Star`）
fn star_icon() -> Icon {
    Icon::new(gpui_kit::assets::IconName::Star)
}

/// 历史面板整块：顶栏（搜索 + 筛选）固定，下面是列表或空态
pub(super) fn panel(
    this: &HistoryPanel,
    _window: &mut Window,
    cx: &mut Context<HistoryPanel>,
) -> Div {
    let theme = cx.theme();
    let muted = theme.colors.muted_foreground;
    let danger = theme.colors.danger;
    let foreground = theme.colors.foreground;
    let border = theme.colors.border;

    let search = search_row(this, cx);
    let filter_row = filter_row(this, cx);

    let mut list = div()
        .v_flex()
        .flex_1()
        .min_h_0()
        .w_full()
        .overflow_y_scrollbar()
        .debug_selector(|| "history-list".to_string());
    for (index, item) in this.items().iter().enumerate() {
        let entity = cx.entity();
        // 单击/双击闭包独占一份（`on_mouse_down` 是 move 捕获，用了原 entity
        // 会让后面的 `context_menu` 拿不到它——两个闭包各 clone 一份）
        let mouse_entity = entity.clone();
        let suffix_entity = cx.entity();
        let item_id = item.id.clone();
        let sql = item.sql.clone();
        let is_selected = this.is_selected(&item.id);
        let is_favorite = item.is_favorite;
        let meta = item.meta();
        let preview_color = if item.failed() { danger } else { foreground };
        list = list.child(
            ListItem::new(SharedString::from(format!("history-item-{}", item.id)))
                .selected(is_selected)
                .suffix(move |_window, _cx| {
                    // `suffix` 是 `Fn`（会被反复调用）：每次 clone 一份实体再拿下一次点击
                    let star_entity = suffix_entity.clone();
                    let remove_entity = suffix_entity.clone();
                    div()
                        .h_flex()
                        .items_center()
                        .gap_0p5()
                        .child(
                            Button::new(SharedString::from(format!("history-favorite-{index}")))
                                .ghost()
                                .small()
                                .icon(star_icon())
                                .toggled(is_favorite)
                                .tooltip(if is_favorite {
                                    "取消收藏"
                                } else {
                                    "收藏"
                                })
                                .on_click(move |_, _window, app| {
                                    star_entity.update(app, |view, cx| {
                                        view.toggle_favorite(index, cx);
                                    });
                                }),
                        )
                        .child(
                            Button::new(SharedString::from(format!("history-remove-{index}")))
                                .ghost()
                                .small()
                                .label("删除")
                                .on_click(move |_, _window, app| {
                                    remove_entity.update(app, |view, cx| {
                                        view.remove_at(index, cx);
                                    });
                                }),
                        )
                        .into_any_element()
                })
                // 单击勾选 / 双击重放：gpui 的 `MouseDownEvent.click_count` 区分两次
                .on_mouse_down(MouseButton::Left, move |event, _window, app| {
                    if event.click_count >= 2 {
                        mouse_entity.update(app, |view, cx| view.replay_at(index, cx));
                    } else {
                        mouse_entity.update(app, |view, cx| {
                            view.toggle_select(item_id.clone(), cx);
                        });
                    }
                })
                .context_menu(move |menu, _, _| {
                    menu.item(PopupMenuItem::new("复制 SQL").on_click({
                        let sql = sql.clone();
                        // 0.8.0 起写剪贴板在 `App` 上（`Window::write_to_clipboard` 已移除）
                        move |_, _window, app| {
                            app.write_to_clipboard(ClipboardItem::new_string(sql.clone()));
                        }
                    }))
                    .item(PopupMenuItem::new("删除该条").on_click({
                        let entity = entity.clone();
                        move |_, _window, app| {
                            entity.update(app, |view, cx| view.remove_at(index, cx));
                        }
                    }))
                    .item(
                        PopupMenuItem::new(if is_favorite {
                            "取消收藏"
                        } else {
                            "收藏"
                        })
                        .on_click({
                            let entity = entity.clone();
                            move |_, _window, app| {
                                entity.update(app, |view, cx| view.toggle_favorite(index, cx));
                            }
                        }),
                    )
                })
                .child(
                    div()
                        .v_flex()
                        .w_full()
                        .min_w_0()
                        .gap_0p5()
                        .child(
                            div()
                                .text_xs()
                                .text_color(preview_color)
                                .text_ellipsis()
                                .child(SharedString::from(item.preview.clone())),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .text_ellipsis()
                                .child(SharedString::from(meta)),
                        ),
                ),
        );
    }

    // 「加载更多」：上一页满页说明后面还有，出按钮继续取
    let load_more = {
        let entity = cx.entity();
        Button::new("history-load-more")
            .ghost()
            .small()
            .label("加载更多")
            .on_click(move |_, _window, app| {
                entity.update(app, |view, cx| view.load_more(cx));
            })
    };

    div()
        .v_flex()
        .size_full()
        .min_h_0()
        .debug_selector(|| "history-panel".to_string())
        .child(
            div()
                .v_flex()
                .w_full()
                .flex_none()
                .border_b_1()
                .border_color(border)
                .child(search)
                .child(filter_row),
        )
        .when(this.items().is_empty(), |panel| {
            panel.child(empty_state(this))
        })
        .when(!this.items().is_empty(), |panel| {
            panel.child(list).when(this.has_more(), |panel| {
                panel.child(
                    div()
                        .w_full()
                        .h_flex()
                        .justify_center()
                        .py_1()
                        .child(load_more),
                )
            })
        })
}

/// 搜索行：输入框 + 「清空」（清空是破坏性动作，用 danger 让分量看得见）
fn search_row(this: &HistoryPanel, cx: &mut Context<HistoryPanel>) -> Div {
    let entity = cx.entity();
    div()
        .h_flex()
        .items_center()
        .gap_1()
        .px(rems(PANEL_PADDING))
        .py_1()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(Input::new(this.query_input())),
        )
        .child(
            Button::new("history-clear")
                .ghost()
                .small()
                .label("清空")
                .on_click(move |_, _window, app| {
                    entity.update(app, |view, cx| view.clear_all(cx));
                }),
        )
}

/// 筛选行：成败三档 + 库类型下拉 + 驱动实现下拉 +「删除选中 (N)」（勾选非空才出现）
fn filter_row(this: &HistoryPanel, cx: &mut Context<HistoryPanel>) -> Div {
    let success_ix = match this.success_filter() {
        None => 0,
        Some(true) => 1,
        Some(false) => 2,
    };
    let success_bar = {
        let entity = cx.entity();
        TabBar::new("history-success-filter")
            .segmented()
            .child(Tab::new().label("全部"))
            .child(Tab::new().label("成功"))
            .child(Tab::new().label("失败"))
            .selected_index(success_ix)
            .on_click(move |ix, _, app| {
                let filter = match ix {
                    1 => Some(true),
                    2 => Some(false),
                    _ => None,
                };
                entity.update(app, |view, cx| view.set_success_filter(filter, cx));
            })
    };

    let db_label = this
        .db_filter()
        .map(|db| format!("库：{db}"))
        .unwrap_or_else(|| "库：全部".to_string());
    let db_button = {
        let entity = cx.entity();
        Button::new("history-db-filter")
            .ghost()
            .small()
            .label(db_label)
            .dropdown_menu(move |menu, _, _| {
                let mut menu = menu.item(PopupMenuItem::new("全部库").on_click({
                    let entity = entity.clone();
                    move |_, _, app| {
                        entity.update(app, |view, cx| view.set_db_filter(None, cx));
                    }
                }));
                for db in ["sqlite", "mysql", "postgres", "duckdb", "oracle", "mssql"] {
                    let entity = entity.clone();
                    menu = menu.item(PopupMenuItem::new(db).on_click(move |_, _, app| {
                        entity.update(app, |view, cx| {
                            view.set_db_filter(Some(db.to_string()), cx);
                        });
                    }));
                }
                menu
            })
    };

    // 驱动实现筛选：同一族可能同时有原生与插件两条驱动，库类型分不出来。
    // 候选来自「已载入的行」——插件驱动是用户自己装的，硬编码清单必然过期。
    let driver_label = this
        .driver_filter()
        .map(|driver| format!("驱动：{driver}"))
        .unwrap_or_else(|| "驱动：全部".to_string());
    let driver_candidates = this.driver_candidates();
    let driver_button = {
        let entity = cx.entity();
        Button::new("history-driver-filter")
            .ghost()
            .small()
            .label(driver_label)
            .dropdown_menu(move |menu, _, _| {
                let mut menu = menu.item(PopupMenuItem::new("全部驱动").on_click({
                    let entity = entity.clone();
                    move |_, _, app| {
                        entity.update(app, |view, cx| view.set_driver_filter(None, cx));
                    }
                }));
                for driver in &driver_candidates {
                    let entity = entity.clone();
                    let id = driver.clone();
                    menu = menu.item(PopupMenuItem::new(driver.clone()).on_click(
                        move |_, _, app| {
                            entity.update(app, |view, cx| {
                                view.set_driver_filter(Some(id.clone()), cx);
                            });
                        },
                    ));
                }
                menu
            })
    };

    let remove_selected = {
        let entity = cx.entity();
        let n = this.selected_count();
        Button::new("history-remove-selected")
            .ghost()
            .small()
            .label(format!("删除选中 ({n})"))
            .on_click(move |_, _window, app| {
                entity.update(app, |view, cx| view.remove_selected(cx));
            })
    };

    // 「只看收藏」：收藏行可能不在已载页里，筛选必须交给端口（不是面板端 filter）
    let favorite_only = {
        let entity = cx.entity();
        let on = this.favorites_only();
        Button::new("history-favorite-filter")
            .ghost()
            .small()
            .icon(star_icon())
            .toggled(on)
            .tooltip(if on { "显示全部" } else { "只看收藏" })
            .on_click(move |_, _window, app| {
                entity.update(app, |view, cx| view.set_favorites_only(!on, cx));
            })
    };

    div()
        .h_flex()
        .items_center()
        .gap_1()
        .px(rems(PANEL_PADDING))
        .py_0p5()
        .child(success_bar)
        .child(favorite_only)
        .child(db_button)
        .child(driver_button)
        .when(this.selected_count() > 0, |row| row.child(remove_selected))
}

/// 空位：加载失败给 `Alert`（这是失败、不是"没有数据"）；真没有历史给 `Empty`
fn empty_state(this: &HistoryPanel) -> AnyElement {
    if let Some(error) = this.error() {
        return div()
            .px_2()
            .py_2()
            .debug_selector(|| "history-empty".to_string())
            .child(Alert::error("history-error", error.to_string()).banner())
            .into_any_element();
    }
    div()
        .px_2()
        .py_2()
        .debug_selector(|| "history-empty".to_string())
        .child(
            Empty::new()
                .header(
                    EmptyHeader::new()
                        .title(EmptyTitle::new().child(this.empty_text()))
                        .description(
                            EmptyDescription::new()
                                .child("搜索框与成败 / 库类型 / 驱动筛选都在上面这一行"),
                        ),
                )
                .into_any_element(),
        )
        .into_any_element()
}
