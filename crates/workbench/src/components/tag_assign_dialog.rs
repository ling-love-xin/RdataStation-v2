//! 打标签对话框（对象级勾选）。
//!
//! 右键连接行 →「打标签…」→ 模态 Dialog：
//! - 列出全部标签定义（checkbox 勾选当前连接已有标签）
//! - 确认后覆盖式 set_tags
//!
//! 形态（2026-12-11 用户裁决）：与「管理分组 / 管理标签」一致改用 Dialog——
//! 这层同样是「勾选 + 确认写库」，底部按钮与标题都该固定在框内，而不是贴边抽屉。

use shared::i18n::tr;
use std::cell::RefCell;
use std::collections::BTreeSet;
use std::rc::Rc;

use gpui_kit::base::StyledExt;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme, Sizable as _, WindowExt as _};
use gpui_kit::*;
use tag::TagDefinitions;

use workbench_shell::ui;

use crate::panels::Shared;

use super::dialog_helpers::standard_dialog_body;

/// 采集全部标签名（global + project 两域合并去重）。
fn collect_tag_names(project_root: Option<&std::path::Path>) -> Vec<String> {
    let mut names: BTreeSet<String> = BTreeSet::new();
    if let Ok(store) = tag::TagTable::open_global()
        && let Ok(tags) = store.list_tags()
    {
        for t in tags {
            names.insert(t.name);
        }
    }
    if let Some(root) = project_root
        && let Ok(store) = tag::TagTable::open_project(root)
        && let Ok(tags) = store.list_tags()
    {
        for t in tags {
            names.insert(t.name);
        }
    }
    names.into_iter().collect()
}

pub fn open_tag_assign_dialog(window: &mut Window, cx: &mut App, shared: &Shared, conn_id: &str) {
    let root = shared.project_root();
    let root_path = root.as_deref();
    let all_tags = collect_tag_names(root_path);
    let current: Vec<String> = database::nav_store::list_tags(conn_id, root_path);

    // 勾选状态：与 all_tags 一一对应
    let checked: Rc<RefCell<Vec<bool>>> = Rc::new(RefCell::new(
        all_tags.iter().map(|t| current.contains(t)).collect(),
    ));
    let conn_id = conn_id.to_string();

    window.open_dialog(cx, move |dialog, _window, cx| {
        let theme = cx.theme();
        let tags = all_tags.clone();
        let checked = checked.clone();

        let head = div()
            .text_xs()
            .text_color(theme.colors.muted_foreground)
            .child(tr("为连接勾选标签："));

        let mut body = div()
            .v_flex()
            .w_full()
            .gap_0p5()
            .max_h(rems(ui::DIALOG_MANAGER_LIST_MAX_H))
            .overflow_y_scrollbar();

        if tags.is_empty() {
            body = body.child(
                div()
                    .py_1()
                    .text_xs()
                    .text_color(theme.colors.muted_foreground)
                    .child(tr("暂无标签定义。可在连接行 / 资源 / 草稿上新建。")),
            );
        } else {
            for (i, name) in tags.iter().enumerate() {
                let is_checked = checked.borrow()[i];
                let name_clone = name.clone();
                let checked_clone = checked.clone();
                body = body.child(
                    div()
                        .h_flex()
                        .items_center()
                        .gap_2()
                        .py_1()
                        .child(
                            Button::new(ElementId::Name(SharedString::from(format!(
                                "tag-assign-{i}"
                            ))))
                            .ghost()
                            .small()
                            .label(if is_checked { "☑" } else { "☐" })
                            .on_click(move |_, _, app| {
                                {
                                    let mut c = checked_clone.borrow_mut();
                                    c[i] = !c[i];
                                }
                                // 勾选是本地状态：必须刷窗口，否则框内字符不变（对话框层由宿主重建）。
                                app.refresh_windows();
                            }),
                        )
                        .child(div().text_xs().child(name_clone)),
                );
            }
        }

        let confirm_tags = tags.clone();
        let confirm_checked = checked.clone();
        let confirm_conn = conn_id.clone();
        let confirm_root = root.clone();

        dialog
            .title(tr("打标签"))
            .w(px(ui::DIALOG_MANAGER_WIDTH * ui::BASE_FONT_SIZE))
            .child(head)
            .child(standard_dialog_body(body))
            .footer(
                DialogFooter::new()
                    .child(
                        Button::new("tag-assign-cancel")
                            .label(tr("取消"))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new(ElementId::Name("tag-assign-confirm".into()))
                            .label(tr("确认"))
                            .on_click({
                                let tags = confirm_tags;
                                let checked = confirm_checked;
                                let conn_id = confirm_conn;
                                let root = confirm_root;
                                move |_, window, app| {
                                    let final_tags: Vec<String> = {
                                        let c = checked.borrow();
                                        tags.iter()
                                            .enumerate()
                                            .filter(|(i, _)| c[*i])
                                            .map(|(_, t)| t.clone())
                                            .collect()
                                    };
                                    let root_ref = root.as_deref();
                                    if let Err(e) = database::nav_store::set_tags(
                                        &conn_id,
                                        root_ref,
                                        &final_tags,
                                    ) {
                                        // 治理（2026-10-30）：标签保存失败进日志（此前只走 stderr，日志三层查不到）。
                                        tracing::error!(error = %e, "保存标签失败");
                                    }
                                    window.close_dialog(app);
                                }
                            }),
                    ),
            )
    });

    // 入口在导航面板右键菜单里，宿主面板不会因对话框打开而标脏——不主动刷窗口就是「点了没反应」。
    cx.refresh_windows();
}
