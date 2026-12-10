//! 草稿树的装配（虚拟列表、空态、回收站分区入口）。
//
//! 由 `chrome.rs` 拆分而来（W5）：纯搬迁，行为与职责边界未变。

use shared::i18n::tr;
use super::*;

use gpui_kit::component::Sizable;
use gpui_kit::component::collapsible::Collapsible;
use workbench_shell::tree::GroupHeader;

impl<'a> ScratchpadChrome<'a> {
    /// 草稿树：内联新建行的落点、行高表、虚拟列表与空态（面板唯一滚动区）。
    ///
    /// 为什么单独成方法：这是面板的主体，`render_scratchpad` 里它最长的一段脚手架；
    /// 搬出来之后主视图只剩「状态投影 + 装配顺序」（行为不变：同一元素树，只换了落点）。
    pub(super) fn render_scratchpad_tree(
        &self,
        rows: Vec<(usize, ScratchpadEntry)>,
        loading: bool,
        filter: &str,
        mode: ScratchpadSearchMode,
        regex: bool,
        case_sensitive: bool,
        window: &mut Window,
        cx: &mut Context<ScratchpadView>,
    ) -> Div {
        let theme = cx.theme();
        let hover_bg = theme.colors.list_hover;
        let selected_bg = theme.colors.list_active;
        let fg = theme.colors.foreground;
        let muted = theme.colors.muted_foreground;
        let folder_color = theme.colors.warning;
        let primary = theme.colors.primary;
        let info = theme.colors.info;
        let success = theme.colors.success;
        let active_border = theme.colors.list_active_border;

        let entity = cx.entity();
        let row_count = rows.len();
        let (selected, expanded, loaded_children, edit) = {
            let view = self.scratchpad.borrow();
            (
                view.selected.clone(),
                view.expanded.clone(),
                view.children.clone(),
                view.edit.clone(),
            )
        };

        // 内联新建的文件/文件夹行定位：在目标文件夹下一行（未选中文件夹则列表首行）。
        let new_target = self.scratchpad.borrow().new_target.clone();
        let edit_insert: Option<(usize, usize)> = match edit.as_ref() {
            Some(ScratchpadEdit::NewFile) | Some(ScratchpadEdit::NewFolder) => {
                if new_target.is_empty() {
                    Some((0, 0))
                } else {
                    rows.iter()
                        .position(|(_, e)| e.path.to_string_lossy() == new_target)
                        .map(|i| (i + 1, rows[i].0 + 1))
                        .or(Some((0, 0)))
                }
            }
            _ => None,
        };
        let display_count = row_count + usize::from(edit_insert.is_some());
        let row_ctx = ScratchpadRowCtx {
            keys: Rc::new(
                rows.iter()
                    .map(|(_, e)| e.path.to_string_lossy().to_string())
                    .collect(),
            ),
            rows: Rc::new(rows),
            dirty: self.dirty_seen.borrow().clone(),
            edit: edit.clone(),
            edit_insert,
            selected: selected.clone(),
            expanded: expanded.clone(),
            loaded: loaded_children.clone(),
            colors: ScratchpadRowColors {
                hover_bg,
                selected_bg,
                fg,
                muted,
                folder_color,
                primary,
                info,
                success,
                active_border,
            },
            filter: Rc::new(filter.to_string()),
            mode,
            regex,
            case_sensitive,
        };

        // 分组头自己带 `px_1p5`（与书签 / 引用 / 回收站同一档）；这里不再套 `px_1`，
        // 否则「草稿」头的左缘会比其余三个多 4px（实机反馈 2026-11-25）。
        let mut drafts = div().v_flex().flex_1().min_h_0().w_full().gap_1();
        if display_count == 0 {
            // 加载中不显示空态引导，避免「草稿箱是空的」闪现。
            if loading {
                drafts = drafts.child(
                    div()
                        .v_flex()
                        .items_center()
                        .w_full()
                        .pt_6()
                        .px_2()
                        .text_xs()
                        .text_color(muted)
                        .child(tr("加载中…")),
                );
            } else {
                drafts = drafts.child(self.render_scratchpad_empty_state(&entity, filter, cx));
            }
        } else {
            let sizes: Rc<Vec<Size<Pixels>>> =
                tree::row_sizes(display_count, window.rem_size(), |i| {
                    Self::scratchpad_row_height(&row_ctx, i)
                });
            let list_ctx = row_ctx.clone();
            let scroll = self.scratchpad.borrow().list_scroll.clone();
            let list = v_virtual_list(
                entity.clone(),
                "sp-drafts",
                sizes,
                move |this, range: std::ops::Range<usize>, _window, cx| {
                    range
                        .map(|i| ScratchpadChrome::new(this).scratchpad_row(i, &list_ctx, cx))
                        .collect::<Vec<AnyElement>>()
                },
            )
            .track_scroll(scroll.handle());
            // 原型 387-411（2026-10-11 用户点名「主体 Tree 也用 Accordion，显示
            // 项目·草稿 或 草稿」）：主体草稿区块 = 单个折叠容器，默认展开。
            // 标题 = 「草稿」，右侧圆形胶囊 badge（条数），折叠头自带 chevron。
            // 2026-10-12 用户方向：Accordion 内嵌虚拟列表高度测量异常（树空白），
            // 改用 Collapsible（gpui_base 揭盖容器，content 收起时不渲染）承载草稿主体。
            let drafts_expanded = self.scratchpad.borrow().drafts_expanded;
            let hdr_new_file = {
                let entity = entity.clone();
                move |_: &gpui_kit::ClickEvent, window: &mut gpui_kit::Window, app: &mut App| {
                    entity.update(app, |this, cx| {
                        this.start_scratchpad_edit(ScratchpadEdit::NewFile, window, cx)
                    });
                }
            };
            let hdr_new_folder = {
                let entity = entity.clone();
                move |_: &gpui_kit::ClickEvent, window: &mut gpui_kit::Window, app: &mut App| {
                    entity.update(app, |this, cx| {
                        this.start_scratchpad_edit(ScratchpadEdit::NewFolder, window, cx)
                    });
                }
            };
            let hdr_refresh = {
                let entity = entity.clone();
                move |_: &gpui_kit::ClickEvent, _: &mut gpui_kit::Window, app: &mut App| {
                    entity.update(app, |this, cx| {
                        this.scratchpad.borrow_mut().loaded = false;
                        cx.notify();
                    });
                }
            };
            let toggle_drafts = {
                let entity = entity.clone();
                move |_: &gpui_kit::ClickEvent, _: &mut gpui_kit::Window, app: &mut App| {
                    entity.update(app, |this, cx| {
                        let mut v = this.scratchpad.borrow_mut();
                        v.drafts_expanded = !v.drafts_expanded;
                        cx.notify();
                    });
                }
            };
            let drafts_head = GroupHeader::new("sp-drafts-head", tr("草稿"))
                .debug_selector("sp-drafts-head")
                .expanded(drafts_expanded)
                // 计数纯文本紧跟组名（2026-11-25 用户口径）。
                .count(row_count, muted)
                .hover_action(
                    Button::new("sp-drafts-head-new-file")
                        .ghost()
                        .small()
                        .icon(IconName::Plus)
                        .tooltip(tr("新建文件"))
                        .on_click(hdr_new_file),
                )
                .hover_action(
                    Button::new("sp-drafts-head-new-folder")
                        .ghost()
                        .small()
                        .icon(IconName::Folder)
                        .tooltip(tr("新建目录"))
                        .on_click(hdr_new_folder),
                )
                .hover_action(
                    Button::new("sp-drafts-head-refresh")
                        .ghost()
                        .small()
                        .icon(IconName::RefreshCw)
                        .tooltip(tr("刷新草稿箱"))
                        .on_click(hdr_refresh),
                )
                .on_click(toggle_drafts);
            drafts = drafts.child(
                div()
                    .v_flex()
                    .w_full()
                    .min_h_0()
                    .when(drafts_expanded, |s| s.flex_1())
                    .when(!drafts_expanded, |s| s.flex_none())
                    .child(drafts_head)
                    .child(
                        Collapsible::new()
                            .open(drafts_expanded)
                            .h_full()
                            .content(div().flex_1().min_h_0().w_full().px_1().child(list)),
                    ),
            );
        }

        drafts
    }

}
