//! 面板外壳的**装配点**：`render_scratchpad` 把面板头 / 搜索行 / 草稿树 / 引用 / 回收站 /
//! 撤销栏 / 状态行拼成唯一主视图（虚拟列表装配也在这里，行本身在 `rows.rs`）。
//!
//! 2026-12-10（W5）按职责拆出四个只读渲染片段：`chrome_header.rs`（面板头 / 分组头 / 书签）、
//! `chrome_search.rs`（搜索行与结果面板）、`chrome_tree.rs`（树装配与空态）、
//! `chrome_refs_trash.rs`（引用 / 回收站）、`chrome_dialogs.rs`（四个弹窗）。
//! 同日（建议 4 / 刀57）这些片段与 `rows.rs` 的渲染一起挂到只读边界 [`ScratchpadChrome`]，
//! 本文件只留边界类型、装配与工具栏配置持久化。
//!
//! 渲染分两层：
//! - [`ScratchpadChrome`]（`&ScratchpadView`）—— 纯读，出元素、不碰 `&mut self`；
//! - `impl ScratchpadView` 的 `render_scratchpad`（`&mut self`）—— 唯一入口壳，先做两件
//!   render 期副作用（首帧触发加载、懒建输入框），再交给边界渲染。
use shared::i18n::tr;
use super::*;

use gpui_kit::component::Icon;
use gpui_kit::component::Sizable;
use gpui_kit::component::menu::DropdownMenu;

use crate::scratchpad_view::scratchpad_toolbar;

/// 只读渲染边界（建议 4 / 2026-12-10 刀57）。
///
/// 只持 `&ScratchpadView`：`render_*` 里因此**调不到任何 `&mut self` 的动作方法**，
/// 改状态必须走 `cx.listener(...)` 回到事件路径。这样「render 是纯读路径」由编译器
/// 兜住一半（另一半是 `render` 里不 `borrow_mut`，靠评审与用例守）。
///
/// 通过 `Deref` 拿视图的只读字段与 `&self` 工具方法，渲染函数体保持原样。
pub(crate) struct ScratchpadChrome<'a> {
    view: &'a ScratchpadView,
}

impl<'a> ScratchpadChrome<'a> {
    pub(super) fn new(view: &'a ScratchpadView) -> Self {
        Self { view }
    }
}

impl std::ops::Deref for ScratchpadChrome<'_> {
    type Target = ScratchpadView;

    fn deref(&self) -> &ScratchpadView {
        self.view
    }
}

impl<'a> ScratchpadChrome<'a> {
    /// 草稿箱面板（M5）：根 = `{project}/scratchpad/`。
    ///
    /// 闭环：新建（内联）/重命名/删除→回收站+撤销栏/回收站恢复与清空/文件名过滤/外部引用移除。
    pub(super) fn render_body(
        &self,
        window: &mut Window,
        cx: &mut Context<ScratchpadView>,
    ) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let hover_bg = theme.colors.list_hover;
        let fg = theme.colors.foreground;
        let muted = theme.colors.muted_foreground;
        let primary = theme.colors.primary;

        let entity = cx.entity();
        // ── 搜索态整体切换（2026-10-11 用户点名，VSCode 对齐）：面板打开时侧栏只显示
        // 搜索面板（普通工具栏 / 撤销栏 / 底部引用回收站整体消失）──
        if self.scratchpad.borrow().search_panel_open {
            return self
                .render_scratchpad_search_pane(window, cx)
                .id("scratchpad-search-pane")
                .role(gpui::Role::Group);
        }
        let (rows, error, external_refs, trash, sort, sort_desc, edit, undo, filter, loading) = {
            let view = self.scratchpad.borrow();
            let filter = view
                .search_input
                .as_ref()
                .map(|i| i.read(cx).value().trim().to_string())
                .unwrap_or_default();
            // 草稿图的文件搜索 = 恒文件名过滤（VSCode：普通搜索 = 搜文件，工具栏 = 搜内容）。
            let (search_mode, search_regex, search_case) = (
                ScratchpadSearchMode::Name,
                view.search_regex,
                view.search_case,
            );
            // 标签筛选（§7.3）：模块根换算相对路径；`tag_filter` 与文件名过滤可叠加。
            let module_root = self.host.project_root().map(|root| {
                crate::store::ScratchpadStore::new(root)
                    .scratchpad_dir()
                    .to_path_buf()
            });
            let tag_filter = view.tag_filter.clone();
            let entry_tags = view.entry_tags.clone();
            let mut flat = Vec::new();
            flatten_scratchpad(
                &view.entries,
                0,
                &view.expanded,
                &view.children,
                view.sort,
                view.sort_desc,
                &filter,
                search_mode,
                search_regex,
                search_case,
                module_root.as_deref(),
                tag_filter.as_deref(),
                &entry_tags,
                &mut flat,
            );
            (
                flat,
                view.error.clone(),
                view.external_refs.clone(),
                view.trash.clone(),
                view.sort,
                view.sort_desc,
                view.edit.clone(),
                view.undo.clone(),
                filter,
                view.loading,
            )
        };
        // OS 文件拖入状态（Phase C）：进入面板时置位并计数，drop / exit 复位。
        let drag_hint = {
            let view = self.scratchpad.borrow();
            (view.external_drag_over, view.external_drag_count)
        };

        let toolbar = self.render_scratchpad_header(cx);

        // ── 草稿图文件搜索行（VSCode 形态，2026-10-11 用户点名）：输入框 + 框内右侧 ⌕ ──
        // 作用：按文件名过滤树（实时）；⌕ = 聚焦输入框（Enter 等效，过滤实时无需额外执行）；
        // 内容搜索入口在普通工具栏 ⌕（`open_search_panel`），两处图标区分（搜文件 vs 搜内容）。
        let search_row = {
            // 搜索行整体给一层底（与数据导航面板头搜索行同一处理，nav #2「工具栏与
            // 内容分层」）：无边框输入框（`bordered(false)`）靠这层底显形，否则在面板
            // 背景上边界不可辨（2026-11-24 用户目视反馈②）。theme 取色后先释放借用再建行。
            let group_bg = cx.theme().colors.group_box;
            let filter_input = self.scratchpad.borrow().search_input.clone();
            let filter_input_for_btn = filter_input.clone();
            let run_file_filter =
                move |_: &gpui_kit::ClickEvent, window: &mut gpui_kit::Window, app: &mut App| {
                    // 点击 ⌕：聚焦输入框（实时过滤已生效；与 Enter 同语义）。
                    if let Some(input) = &filter_input_for_btn {
                        input
                            .read(app)
                            .presentation()
                            .focus_handle()
                            .focus(window, app);
                    }
                };
            let mut row = div()
                .h_flex()
                .items_center()
                .gap_1()
                .w_full()
                .px_2()
                .py_0p5()
                .bg(group_bg);
            if let Some(input) = filter_input {
                row = row
                    .child(
                        div().flex_1().min_w_0().child(
                            Input::new(&input)
                                .bordered(false)
                                .focus_bordered(true)
                                .w_full(),
                        ),
                    )
                    .child(
                        Button::new("sp-file-search-run")
                            .ghost()
                            .small()
                            .icon(IconName::Search)
                            .tooltip(tr("搜索文件（按文件名过滤目录树）"))
                            .on_click(run_file_filter),
                    );
            } else {
                row = row.child(div().flex_1());
            }
            // 标签筛选下拉（统一规格 §7.3）：选中 = 只显示打了该标签的文件（平铺），
            // 与文件名过滤可叠加；「全部」清除。菜单每次打开重建（checked 与最近渲染一致）。
            let tag_menu_entity = entity.clone();
            let tag_menu_tags = self.scratchpad.borrow().project_tags.clone();
            let tag_menu_current = self.scratchpad.borrow().tag_filter.clone();
            row = row.child(
                Button::new("sp-tag-filter")
                    .ghost()
                    .small()
                    .icon(Icon::empty().path("icons/tag.svg"))
                    .tooltip(tr("按标签筛选（可叠加文件名过滤）"))
                    .dropdown_menu(move |menu, _, _| {
                        let tags = tag_menu_tags.clone();
                        let current = tag_menu_current.clone();
                        let mut menu = menu;
                        let all_entity = tag_menu_entity.clone();
                        menu = menu.item(
                            PopupMenuItem::new(tr("全部"))
                                .checked(current.is_none())
                                .on_click(move |_, _, app| {
                                    all_entity.update(app, |this, cx| this.clear_tag_filter(cx))
                                }),
                        );
                        menu = menu.item(PopupMenuItem::separator());
                        for tag in &tags {
                            let tag_id = tag.id.clone();
                            let checked = current.as_deref() == Some(tag_id.as_str());
                            let entity = tag_menu_entity.clone();
                            menu = menu.item(
                                PopupMenuItem::new(tag.name.clone())
                                    .checked(checked)
                                    .on_click(move |_, _, app| {
                                        entity.update(app, |this, cx| {
                                            this.set_tag_filter(&tag_id, cx)
                                        })
                                    }),
                            );
                        }
                        menu
                    }),
            );
            row
        };

        let mut panel = div()
            .v_flex()
            .w_full()
            .h_full()
            .min_h_0()
            .child(toolbar)
            .child(search_row);

        // OS 文件拖入提示条（Phase C：进入面板即提示，松开落盘导入）。
        if drag_hint.0 {
            panel = panel.child(
                div()
                    .w_full()
                    .px_2()
                    .py_1()
                    .text_xs()
                    .text_color(primary)
                    .bg(hover_bg)
                    .child(format!("松开以{}个文件到草稿箱", drag_hint.1)),
            );
        }

        if let Some(err) = &error {
            return panel
                .child(
                    div()
                        .flex_1()
                        .w_full()
                        .px_2()
                        .py_3()
                        .text_xs()
                        .text_color(muted)
                        .child(err.clone()),
                )
                .id("scratchpad-panel")
                .role(gpui::Role::Group);
        }

        // 顶部内联新建（仅「新建引用」：文件/文件夹的内联行插在目标文件夹下）。
        if matches!(edit.as_ref(), Some(ScratchpadEdit::NewReference { .. })) {
            panel = panel.child(div().px_1().child(self.render_scratchpad_edit_row(0, cx)));
        }

        // ── 草稿树（面板唯一滚动区）── 本段在 `render_scratchpad_tree` 里。
        let row_count = rows.len();
        let file_count = rows
            .iter()
            .filter(|(_, e)| e.kind == ScratchpadEntryKind::File)
            .count();
        let folder_count = row_count - file_count;
        // 过滤三要素（mode/regex/case）与 flatten 同一来源，供树行命中数标用。
        // 草稿图恒为文件名过滤（Name；内容搜索只在搜索态面板，2026-10-11 对齐）。
        let (filter_mode, filter_regex, filter_case) = {
            let view = self.scratchpad.borrow();
            (
                ScratchpadSearchMode::Name,
                view.search_regex,
                view.search_case,
            )
        };
        let drafts = self.render_scratchpad_tree(
            rows,
            loading,
            &filter,
            filter_mode,
            filter_regex,
            filter_case,
            window,
            cx,
        );
        panel = panel.child(drafts);

        // ── 书签 / 引用 / 回收站分区（VSCode 资源管理器式，2026-11-25 用户拍板）──
        // 四个分区与草稿分区同一形态平铺在面板 v_flex 里：头行常驻（自带底色即分隔
        // 语言），展开内容 `flex_1` —— 多个分区展开时**均分**剩余高度、唯一展开的
        // **占满**、收起的分区塌成头行沉底。原「拖拽把手 + group_max_h 限高」（引用+
        // 回收站共享固定高度）随该模式移除：高度改由 flex 分配，不再需要限高把手。
        // 书签分区顺序按用户口径：草稿 → 书签 → 引用 → 回收站。
        let bookmarks_section = self.render_scratchpad_bookmarks_section(cx);
        let (refs_section, trash_section) = self.render_scratchpad_refs_and_trash(window, cx);
        panel = panel
            .child(bookmarks_section)
            .child(refs_section)
            .child(trash_section);

        // ── 撤销栏 ──
        if let Some(undo) = &undo {
            let undo_click = {
                let entity = entity.clone();
                move |_: &gpui_kit::ClickEvent, _: &mut gpui_kit::Window, app: &mut App| {
                    entity.update(app, |this, cx| this.undo_scratchpad_delete(cx));
                }
            };
            panel = panel.child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .w_full()
                    .px_2()
                    .py(rems(1.25))
                    .bg(hover_bg)
                    .rounded_sm()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .text_color(fg)
                            .child(format!("已删除 {}", undo.label)),
                    )
                    .child(
                        // K9：撤销动作按钮（自绘链路 → gpui-kit `Button` ghost）。
                        Button::new("sp-undo")
                            .ghost()
                            .small()
                            .label(tr("撤销"))
                            .on_click(undo_click),
                    ),
            );
        }

        // ── 底部状态 ──
        // 底部状态行（2026-10-12 图标化：文件/文件夹/引用/回收站 + 排序方向，无中文）。
        panel = panel.child(
            div()
                .w_full()
                .px_2()
                .py_1()
                .h_flex()
                .items_center()
                .gap_1()
                .text_xs()
                .text_color(muted)
                .child(if loading {
                    Icon::empty()
                        .text_color(fg)
                        .path("icons/loader.svg")
                        .size(rems(ui::ICON_SIZE_MD))
                        .flex_none()
                } else {
                    Icon::empty()
                        .text_color(fg)
                        .path("icons/file.svg")
                        .size(rems(ui::ICON_SIZE_MD))
                        .flex_none()
                })
                .child(file_count.to_string())
                .child(
                    Icon::empty()
                        .text_color(fg)
                        .path("icons/folder.svg")
                        .size(rems(ui::ICON_SIZE_MD))
                        .flex_none(),
                )
                .child(folder_count.to_string())
                .child(
                    Icon::empty()
                        .text_color(fg)
                        .path("icons/link.svg")
                        .size(rems(ui::ICON_SIZE_MD))
                        .flex_none(),
                )
                .child(external_refs.len().to_string())
                .child(
                    Icon::empty()
                        .text_color(fg)
                        .path("icons/delete.svg")
                        .size(rems(ui::ICON_SIZE_MD))
                        .flex_none(),
                )
                .child(trash.len().to_string())
                .child(div().flex_1())
                .child(
                    Icon::empty()
                        .text_color(fg)
                        .path(if sort_desc {
                            "icons/sort-descending.svg"
                        } else {
                            "icons/sort-ascending.svg"
                        })
                        .size(rems(ui::ICON_SIZE_MD))
                        .flex_none(),
                )
                .child(match sort {
                    ScratchpadSort::Name => div().flex_none().text_xs().child(tr("名称")),
                    ScratchpadSort::Size => div().flex_none().text_xs().child(tr("大小")),
                    ScratchpadSort::Modified => div().flex_none().text_xs().child(tr("时间")),
                }),
        );

        // 导入弹窗（2026-11-28 用户拍板「改用应用内的」）：与「添加外部引用」同形态。
        let import_dialog_el = if self.scratchpad.borrow().import_dialog_open {
            Some(self.render_import_dialog(window, cx))
        } else {
            None
        };

        // 文本替换预览弹窗（2026-12-10 W1「替换两阶段」）：Enter / 按钮先开这里。
        let replace_dialog_el = if self.scratchpad.borrow().replace_review.is_some() {
            Some(self.render_replace_dialog(window, cx))
        } else {
            None
        };

        // 添加外部引用弹窗（2026-10-12 原型「弹窗输入路径+别名」对齐）：打开时渲染 Dialog。
        let ref_dialog_el = if self.scratchpad.borrow().ref_dialog_open {
            Some(self.render_ref_dialog(window, cx))
        } else {
            None
        };

        // 标签编辑弹窗（统一规格 §7.3）：右键「标签…」打开，勾选打标 / 新建标签。
        let tag_dialog_el = if self.scratchpad.borrow().tag_dialog.is_some() {
            Some(self.render_tag_dialog(window, cx))
        } else {
            None
        };

        panel
            .key_context("scratchpad")
            .track_focus(&self.focus_handle)
            // 拖放残留兜底（工程坑，用户实测）：`on_file_drop_exit` 在元素
            // hover 时派发（gpui-pre `div.rs` 的 `is_hovered_ignoring_last_input`
            // 门控），鼠标拖出窗口后 hover 先丢，Exited 不再送达。鼠标移出面板
            // （移到窗口其它区域或移出窗口）都会触发 `MouseExited`，在这里统一复位。
            .on_mouse_exit({
                let entity = entity.clone();
                move |_: &gpui_kit::MouseExitEvent,
                      _window: &mut gpui_kit::Window,
                      app: &mut App| {
                    entity.update(app, |this, cx| {
                        let mut state = this.scratchpad.borrow_mut();
                        if state.external_drag_over {
                            state.external_drag_over = false;
                            state.external_drag_count = 0;
                            state.external_drag_since = None;
                            cx.notify();
                        }
                    });
                }
            })
            // M5 Phase C：OS 文件拖入面板 → 导入。平台把 `FileDropEvent::Entered` 转成
            // `active_drag(ExternalPaths)` + 鼠标移动，`Submit` 在 mouse-up 时 drop。
            .on_drag_move::<gpui_kit::ExternalPaths>({
                let entity = entity.clone();
                move |event: &gpui_kit::DragMoveEvent<gpui_kit::ExternalPaths>,
                      _window: &mut gpui_kit::Window,
                      app: &mut App| {
                    let count = event.drag(app).0.len();
                    entity.update(app, |this, cx| {
                        let mut state = this.scratchpad.borrow_mut();
                        state.external_drag_over = true;
                        state.external_drag_count = count;
                        // 记录拖入时刻：`on_file_drop_exit` 在鼠标拖出窗口时
                        // 鼠标先丢而不派发（见上面注释），用它做兜底。
                        state.external_drag_since = Some(std::time::Instant::now());
                        cx.notify();
                    });
                }
            })
            .on_drop::<gpui_kit::ExternalPaths>({
                let entity = entity.clone();
                move |paths: &gpui_kit::ExternalPaths,
                      _window: &mut gpui_kit::Window,
                      app: &mut App| {
                    let dropped: Vec<std::path::PathBuf> = paths.0.iter().cloned().collect();
                    entity.update(app, |this, cx| {
                        {
                            let mut state = this.scratchpad.borrow_mut();
                            state.external_drag_over = false;
                            state.external_drag_count = 0;
                            state.external_drag_since = None;
                        }
                        // 文件夹也认（2026-12-10：导入链支持目录后，拖入不再拒绝目录）。
                        if !dropped.is_empty() {
                            this.import_scratchpad_files(dropped, "", cx);
                        }
                        cx.notify();
                    });
                }
            })
            .on_file_drop_exit({
                let entity = entity.clone();
                move |_: &gpui_kit::FileDropEvent, _window: &mut gpui_kit::Window, app: &mut App| {
                    entity.update(app, |this, cx| {
                        let mut state = this.scratchpad.borrow_mut();
                        state.external_drag_over = false;
                        state.external_drag_count = 0;
                        state.external_drag_since = None;
                        cx.notify();
                    });
                }
            })
            .on_action({
                let entity = entity.clone();
                move |_: &ScratchpadSelectAll, _window, cx: &mut App| {
                    entity.update(cx, |this, cx| this.select_all_scratchpad(cx));
                }
            })
            .on_action({
                let entity = entity.clone();
                move |_: &ScratchpadRename, window: &mut gpui_kit::Window, cx: &mut App| {
                    entity.update(cx, |this, cx| this.rename_scratchpad_selection(window, cx));
                }
            })
            .on_action({
                let entity = entity.clone();
                move |_: &ScratchpadDelete, _window, cx: &mut App| {
                    entity.update(cx, |this, cx| this.delete_scratchpad_selection(cx));
                }
            })
            .on_action({
                let entity = entity.clone();
                move |_: &ScratchpadCancelEdit, _window, cx: &mut App| {
                    entity.update(cx, |this, cx| this.cancel_scratchpad_edit(cx));
                }
            })
            .on_action({
                let entity = entity.clone();
                move |_: &ScratchpadUp, _window, cx: &mut App| {
                    entity.update(cx, |this, cx| this.scratchpad_move(-1, cx));
                }
            })
            .on_action({
                let entity = entity.clone();
                move |_: &ScratchpadDown, _window, cx: &mut App| {
                    entity.update(cx, |this, cx| this.scratchpad_move(1, cx));
                }
            })
            .on_action({
                let entity = entity.clone();
                move |_: &ScratchpadOpen, _window, cx: &mut App| {
                    entity.update(cx, |this, cx| this.scratchpad_open_selection(cx));
                }
            })
            .on_action({
                let entity = entity.clone();
                move |_: &ScratchpadNewFile, window: &mut gpui_kit::Window, cx: &mut App| {
                    entity.update(cx, |this, cx| {
                        this.start_scratchpad_edit(ScratchpadEdit::NewFile, window, cx)
                    });
                }
            })
            // 粘贴（`ctrl-v` / 右键「粘贴」）：落点见 `scratchpad_paste_target`。
            .on_action({
                let entity = entity.clone();
                move |_: &ScratchpadPaste, _window, cx: &mut App| {
                    entity.update(cx, |this, cx| this.paste_scratchpad_clipboard(cx));
                }
            })
            .when_some(import_dialog_el, |this, el| this.child(el))
            .when_some(replace_dialog_el, |this, el| this.child(el))
            .when_some(ref_dialog_el, |this, el| this.child(el))
            .when_some(tag_dialog_el, |this, el| this.child(el))
            .id("scratchpad-panel")
            .role(gpui::Role::Group)
    }
}

impl ScratchpadView {

    /// 工具栏布局持久化（2026-12-08 改口径）：把当前布局编码成串写进
    /// `settings.scratchpad.toolbar_layout`；等于出厂布局时写空串（「空串 = 未定制」）。
    ///
    /// 旧键 `settings.scratchpad.toolbar` **一个字节都不动**：它只在新键为空时被读一次
    /// （迁移在 `ScratchpadView::new`），留着是为了回退到旧版本时用户的排布还在。
    pub(super) fn persist_toolbar_cfg(&self, cx: &mut Context<Self>) {
        let code = {
            let v = self.scratchpad.borrow();
            scratchpad_toolbar::code_of_layout(&v.toolbar)
        };
        if cx.has_global::<settings::model::Settings>() {
            settings::SettingsService::set_scratchpad_toolbar_layout(
                (!code.is_empty()).then_some(code),
                cx,
            );
        }
    }
}

/// 视图侧的渲染入口：只保留两处「render 期副作用」（首帧触发加载、懒建输入框），
/// 之后把整棵树的渲染交给只读边界 [`ScratchpadChrome`]，位置见 `chrome.rs` 顶部说明。
impl ScratchpadView {
    pub fn render_scratchpad(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        if !self.scratchpad.borrow().loaded {
            self.request_scratchpad_load(cx);
        }
        self.ensure_scratchpad_inputs(window, cx);
        ScratchpadChrome::new(self).render_body(window, cx)
    }
}
