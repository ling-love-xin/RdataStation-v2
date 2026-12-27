//! 四个弹窗（外部引用 / 导入 / 替换预览 / 标签）的渲染。
//
//! 由 `chrome.rs` 拆分而来（W5）：纯搬迁，行为与职责边界未变。
//! 2026-12-10（刀56）：四个入口由 `&mut self` 收成 `&self` —— 函数体只读状态、
//! 变更一律经 `entity.update(...)` 回到事件路径，为 `ScratchpadChrome` 纯渲染边界铺路。

use super::*;
use shared::i18n::tr;

use gpui_kit::component::Sizable;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::dialog::{Dialog, DialogButtonProps, DialogContent};
use gpui_kit::component::label::Label;

impl<'a> ScratchpadChrome<'a> {
    /// 添加外部引用弹窗（2026-10-12 原型「弹窗输入路径+别名」对齐）：
    /// gpui-kit Dialog + 路径/别名两个 TextField，确认后创建引用（on_ok 返回 true 关闭）。
    pub(super) fn render_ref_dialog(
        &self,
        _window: &mut Window,
        cx: &mut Context<ScratchpadView>,
    ) -> AnyElement {
        let entity = cx.entity();
        let path_input = self.scratchpad.borrow().ref_path_input.clone();
        let alias_input = self.scratchpad.borrow().ref_alias_input.clone();
        let close = {
            let entity = entity.clone();
            move |_: &gpui_kit::ClickEvent, _: &mut gpui_kit::Window, app: &mut App| {
                entity.update(app, |this, cx| {
                    this.scratchpad.borrow_mut().ref_dialog_open = false;
                    cx.notify();
                });
            }
        };
        let confirm = {
            let entity = entity.clone();
            move |_: &gpui_kit::ClickEvent, window: &mut gpui_kit::Window, app: &mut App| -> bool {
                entity.update(app, |this, cx| this.confirm_ref_dialog(window, cx))
            }
        };
        Dialog::new(cx)
            .title(div().child(tr("添加外部引用")))
            .content({
                let path_input = path_input.clone();
                let alias_input = alias_input.clone();
                move |content: DialogContent, window: &mut Window, cx: &mut App| {
                    let _ = (window, cx);
                    let mut body = div().v_flex().w_full().gap_1().px_3().py_1();
                    if let Some(input) = &path_input {
                        body = body
                            .child(Label::new("路径（文件或目录）"))
                            .child(Input::new(input).w_full());
                    }
                    if let Some(input) = &alias_input {
                        body = body
                            .child(Label::new("别名（默认取名称）"))
                            .child(Input::new(input).w_full());
                    }
                    content.child(body)
                }
            })
            .button_props(
                DialogButtonProps::default()
                    .show_cancel(true)
                    .ok_text("添加")
                    .on_ok(confirm),
            )
            .on_close(close)
            .into_any_element()
    }

    /// 导入外部文件弹窗（2026-11-28 用户拍板：改用**应用内** Dialog，与「添加外部引用」
    /// 同形态；系统文件选择器退为弹窗里的「浏览…」，把选中路径回填进清单）。
    ///
    /// 内容 = 路径输入 +「加入」/「浏览…」+ 待导入清单（每行 ✕ 移除）；
    /// 确认走 `confirm_scratchpad_imports`（过滤不存在的路径 → 入队复制 → 关窗）。
    pub(super) fn render_import_dialog(
        &self,
        _window: &mut Window,
        cx: &mut Context<ScratchpadView>,
    ) -> AnyElement {
        let entity = cx.entity();
        let input = self.scratchpad.borrow().import_path_input.clone();
        let paths = self.scratchpad.borrow().import_paths.clone();
        let close = {
            let entity = entity.clone();
            move |_: &gpui_kit::ClickEvent, _: &mut gpui_kit::Window, app: &mut App| {
                entity.update(app, |this, cx| this.close_scratchpad_import_dialog(cx));
            }
        };
        let confirm = {
            let entity = entity.clone();
            move |_: &gpui_kit::ClickEvent, _: &mut gpui_kit::Window, app: &mut App| -> bool {
                entity.update(app, |this, cx| this.confirm_scratchpad_imports(cx))
            }
        };
        Dialog::new(cx)
            .title(div().child(tr("导入外部文件")))
            .content({
                let entity = entity.clone();
                let input = input.clone();
                let paths = paths.clone();
                move |content: DialogContent, _window: &mut Window, cx: &mut App| {
                    let theme = cx.theme();
                    let muted = theme.colors.muted_foreground;
                    let mut body = div().v_flex().w_full().gap_2().px_3().py_1();
                    // 输入行：路径 +「加入」+「浏览…」
                    if let Some(input) = &input {
                        let add_entity = entity.clone();
                        let add = move |_: &gpui_kit::ClickEvent,
                                        _: &mut gpui_kit::Window,
                                        app: &mut App| {
                            add_entity.update(app, |this, cx| this.add_scratchpad_import_paths(cx));
                        };
                        let browse_entity = entity.clone();
                        let browse = move |_: &gpui_kit::ClickEvent,
                                           window: &mut gpui_kit::Window,
                                           app: &mut App| {
                            browse_entity
                                .update(app, |this, cx| this.browse_scratchpad_imports(window, cx));
                        };
                        body = body.child(
                            div()
                                .h_flex()
                                .items_center()
                                .gap_1()
                                .w_full()
                                .child(div().flex_1().min_w_0().child(Input::new(input).w_full()))
                                .child(
                                    Button::new("sp-import-add")
                                        .small()
                                        .label(tr("加入"))
                                        .on_click(add),
                                )
                                .child(
                                    Button::new("sp-import-browse")
                                        .small()
                                        .label(tr("浏览…"))
                                        .on_click(browse),
                                ),
                        );
                    }
                    // 待导入清单：空态给一句话指路，非空逐行（路径 + ✕）。
                    if paths.is_empty() {
                        body = body.child(div().px_2().py_1().text_xs().text_color(muted).child(
                            tr("尚未添加路径：可粘贴路径后点「加入」，或点「浏览…」选择文件"),
                        ));
                    } else {
                        let mut list = div().v_flex().w_full().gap_1();
                        for path in &paths {
                            let remove_entity = entity.clone();
                            let remove_path = path.clone();
                            let remove =
                                move |_: &gpui_kit::ClickEvent,
                                      _: &mut gpui_kit::Window,
                                      app: &mut App| {
                                    remove_entity.update(app, |this, cx| {
                                        this.remove_scratchpad_import_path(&remove_path, cx)
                                    });
                                };
                            list = list.child(
                                div()
                                    .id(SharedString::from(format!("sp-import-row-{path}")))
                                    .h_flex()
                                    .items_center()
                                    .gap_2()
                                    .w_full()
                                    .px_2()
                                    .py_1()
                                    .rounded_sm()
                                    .hover(|s| s.bg(theme.colors.list_hover))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .text_xs()
                                            .text_ellipsis()
                                            .text_color(theme.colors.foreground)
                                            .child(path.clone()),
                                    )
                                    .child(
                                        Button::new(SharedString::from(format!(
                                            "sp-import-del-{path}"
                                        )))
                                        .ghost()
                                        .small()
                                        .label("✕")
                                        .on_click(remove),
                                    ),
                            );
                        }
                        body = body.child(list);
                    }
                    content.child(body)
                }
            })
            .button_props(
                DialogButtonProps::default()
                    .show_cancel(true)
                    .ok_text("导入")
                    .on_ok(confirm),
            )
            .on_close(close)
            .into_any_element()
    }

    /// 批量替换的预览弹窗（2026-12-10 W1「替换两阶段」）。
    ///
    /// 内容 = 汇总行（多少处 / 多少文件 / 跳过多少）+ 每个文件的命中数与行级对照
    /// （红=替换前、绿=替换后）。点「替换」走 `confirm_replace_all`（按预览里的指纹
    /// 执行，计划后被改过的文件会被跳过）；取消不改任何文件。
    pub(super) fn render_replace_dialog(
        &self,
        _window: &mut Window,
        cx: &mut Context<ScratchpadView>,
    ) -> AnyElement {
        let entity = cx.entity();
        let review = self.scratchpad.borrow().replace_review.clone();
        let close = {
            let entity = entity.clone();
            move |_: &gpui_kit::ClickEvent, _: &mut gpui_kit::Window, app: &mut App| {
                entity.update(app, |this, cx| this.cancel_replace_all(cx));
            }
        };
        let confirm = {
            let entity = entity.clone();
            move |_: &gpui_kit::ClickEvent, _: &mut gpui_kit::Window, app: &mut App| -> bool {
                entity.update(app, |this, cx| this.confirm_replace_all(cx))
            }
        };
        Dialog::new(cx)
            .title(div().child(tr("替换预览")))
            .content(
                move |content: DialogContent, _window: &mut Window, cx: &mut App| {
                    let theme = cx.theme();
                    let muted = theme.colors.muted_foreground;
                    let border = theme.colors.border;
                    let danger = theme.colors.danger;
                    let success = theme.colors.success;
                    let foreground = theme.colors.foreground;
                    let mut body = div().v_flex().w_full().gap_2().px_3().py_1();
                    let Some(review) = review.clone() else {
                        return content.child(body);
                    };
                    let Some(plan) = review.plan.clone() else {
                        return content.child(
                            body.child(
                                div()
                                    .px_2()
                                    .py_1()
                                    .text_xs()
                                    .text_color(muted)
                                    .child(tr("正在统计命中…")),
                            ),
                        );
                    };

                    // 汇总：替换多少处、涉及多少文件、跳过多少（跳过的原因必须在明面上）。
                    let mut summary = format!(
                        "将替换 {} 处，涉及 {} 个文件",
                        plan.total_hits, plan.total_files
                    );
                    if plan.skipped > 0 {
                        summary.push_str(&format!("；{} 个文件无法读取，已跳过", plan.skipped));
                    }
                    body = body.child(
                        div()
                            .v_flex()
                            .gap_1()
                            .child(div().text_sm().text_color(foreground).child(summary))
                            .child(div().text_xs().text_color(muted).text_ellipsis().child(
                                format!(
                                    "\"{}\" → \"{}\"",
                                    review.request.query, review.request.replacement
                                ),
                            )),
                    );
                    if plan.truncated {
                        body = body.child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .child(tr("文件较多：下面只列出前一部分，替换仍会覆盖全部命中")),
                        );
                    }

                    let mut list = div().v_flex().w_full().gap_1();
                    for file in &plan.files {
                        let mut card = div()
                            .v_flex()
                            .gap_0p5()
                            .w_full()
                            .px_2()
                            .py_1()
                            .rounded_sm()
                            .border_1()
                            .border_color(border);
                        card = card.child(
                            div()
                                .h_flex()
                                .items_center()
                                .gap_2()
                                .w_full()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_xs()
                                        .text_ellipsis()
                                        .text_color(foreground)
                                        .child(file.file.clone()),
                                )
                                .child(
                                    div()
                                        .flex_none()
                                        .text_xs()
                                        .text_color(muted)
                                        .child(format!("{} 处", file.hits)),
                                ),
                        );
                        for hunk in &file.hunks {
                            if !hunk.before.is_empty() {
                                card = card.child(
                                    div()
                                        .h_flex()
                                        .gap_2()
                                        .w_full()
                                        .text_xs()
                                        .child(
                                            div()
                                                .flex_none()
                                                .w(rems(3.2))
                                                .text_color(muted)
                                                .child(format!("{}", hunk.line)),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .text_ellipsis()
                                                .text_color(danger)
                                                .child(format!("- {}", hunk.before)),
                                        ),
                                );
                            }
                            if !hunk.after.is_empty() {
                                card = card.child(
                                    div()
                                        .h_flex()
                                        .gap_2()
                                        .w_full()
                                        .text_xs()
                                        .child(
                                            div()
                                                .flex_none()
                                                .w(rems(3.2))
                                                .text_color(muted)
                                                .child(format!("{}", hunk.line)),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .text_ellipsis()
                                                .text_color(success)
                                                .child(format!("+ {}", hunk.after)),
                                        ),
                                );
                            }
                        }
                        if file.truncated {
                            card = card.child(
                                div()
                                    .text_xs()
                                    .text_color(muted)
                                    .child(tr("… 该文件还有更多行未列出")),
                            );
                        }
                        list = list.child(card);
                    }
                    content.child(
                        body.child(div().max_h(rems(26.)).overflow_y_scrollbar().child(list)),
                    )
                },
            )
            .button_props(
                DialogButtonProps::default()
                    .show_cancel(true)
                    .ok_text("替换")
                    .on_ok(confirm),
            )
            .on_close(close)
            .into_any_element()
    }

    /// 标签编辑弹窗（统一规格 §7.3）：右键「标签…」打开，勾选打标 / 新建标签。
    ///
    /// 内容每帧从 `scratchpad` 状态重读（勾选态随 toggle 更新）；勾选 / 新建走事件路径
    /// （`toggle_entry_tag` / `create_entry_tag`），本方法只装配。
    pub(super) fn render_tag_dialog(
        &self,
        _window: &mut Window,
        cx: &mut Context<ScratchpadView>,
    ) -> AnyElement {
        let entity = cx.entity();
        let scratchpad = self.scratchpad.clone();
        let new_input = self.scratchpad.borrow().tag_new_input.clone();
        let close = {
            let entity = entity.clone();
            move |_: &gpui_kit::ClickEvent, _: &mut gpui_kit::Window, app: &mut App| {
                entity.update(app, |this, cx| this.close_tag_dialog(cx));
            }
        };
        let done = {
            let entity = entity.clone();
            move |_: &gpui_kit::ClickEvent, _: &mut gpui_kit::Window, app: &mut App| -> bool {
                entity.update(app, |this, cx| this.close_tag_dialog(cx));
                true
            }
        };
        Dialog::new(cx)
            .title(div().child(tr("标签")))
            .content({
                let entity = entity.clone();
                let scratchpad = scratchpad.clone();
                let new_input = new_input.clone();
                move |content: DialogContent, _window: &mut Window, cx: &mut App| {
                    let theme = cx.theme();
                    let (rel_path, tags, entry) = {
                        let view = scratchpad.borrow();
                        let Some(rel) = view.tag_dialog.clone() else {
                            return content.child(div());
                        };
                        let tags = view.project_tags.clone();
                        let entry = view.entry_tags.get(&rel).cloned().unwrap_or_default();
                        (rel, tags, entry)
                    };
                    let mut body = div().v_flex().w_full().gap_1().px_3().py_1();
                    if tags.is_empty() {
                        body = body.child(
                            div()
                                .w_full()
                                .py_1()
                                .text_xs()
                                .text_color(theme.colors.muted_foreground)
                                .child(tr("还没有标签——在下面输入一个名字即可新建")),
                        );
                    }
                    for tag in &tags {
                        let checked = entry.iter().any(|t| t.id == tag.id);
                        let toggle_entity = entity.clone();
                        let toggle_id = tag.id.clone();
                        let toggle_rel = rel_path.clone();
                        let toggle =
                            move |_checked: &bool, _: &mut gpui_kit::Window, app: &mut App| {
                                toggle_entity.update(app, |this, cx| {
                                    this.toggle_entry_tag(&toggle_rel, &toggle_id, cx)
                                });
                            };
                        body = body.child(
                            div()
                                .id(format!("sp-tag-{}", tag.id))
                                .h_flex()
                                .items_center()
                                .gap_2()
                                .w_full()
                                .px_2()
                                .py_1()
                                .rounded_sm()
                                .when(checked, |row| row.bg(theme.colors.list_active))
                                .hover(|s| s.bg(theme.colors.list_hover))
                                .child(
                                    Checkbox::new(SharedString::from(format!(
                                        "sp-tag-check-{}",
                                        tag.id
                                    )))
                                    .checked(checked)
                                    .on_click(toggle),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_xs()
                                        .text_ellipsis()
                                        .text_color(theme.colors.foreground)
                                        .child(tag.name.clone()),
                                ),
                        );
                    }
                    if let Some(input) = &new_input {
                        let add_entity = entity.clone();
                        let add_rel = rel_path.clone();
                        let add = move |_: &gpui_kit::ClickEvent,
                                        _: &mut gpui_kit::Window,
                                        app: &mut App| {
                            add_entity.update(app, |this, cx| this.create_entry_tag(&add_rel, cx));
                        };
                        body = body.child(
                            div()
                                .h_flex()
                                .items_center()
                                .gap_1()
                                .w_full()
                                .pt_1()
                                .child(div().flex_1().min_w_0().child(Input::new(input).w_full()))
                                .child(
                                    Button::new("sp-tag-add")
                                        .small()
                                        .label(tr("添加"))
                                        .on_click(add),
                                ),
                        );
                    }
                    content.child(body)
                }
            })
            .button_props(
                DialogButtonProps::default()
                    .show_cancel(false)
                    .ok_text("完成")
                    .on_ok(done),
            )
            .on_close(close)
            .into_any_element()
    }
}
