//! 面板头 / 分组头 / 书签分区：只读状态的渲染片段。
//
//! 由 `chrome.rs` 拆分而来（W5）：纯搬迁，行为与职责边界未变。

use shared::i18n::tr;
use super::*;

use gpui_kit::component::Icon;
use gpui_kit::component::Sizable;
use gpui_kit::component::collapsible::Collapsible;
use workbench_shell::tree::GroupHeader;

use crate::scratchpad_view::scratchpad_toolbar;

/// 自定义工具栏面板的 id 前缀（面板 / 各行 / 行内控件的 ElementId 由它拼出）
const SP_TOOLBAR_CUSTOMIZE_PREFIX: &str = "scratchpad-toolbar-customize";
/// 面板宽（rem：两行式列表，比编辑器面板宽一点）
const SP_TOOLBAR_CUSTOMIZE_WIDTH: f32 = 22.0;
/// 面板最大高（rem）：草稿箱两槽 + 二级行比编辑器更长，封顶后由列表自己滚
const SP_TOOLBAR_CUSTOMIZE_MAX_HEIGHT: f32 = 24.0;

impl<'a> ScratchpadChrome<'a> {
    /// 分组标题行（「草稿(N)」/「外部引用(N)」共用：紧凑高度 + 弱文字 + 计数）。
    /// 注：分组标题当前由行渲染内联实现，本方法暂无调用方 → 预留。
    #[allow(dead_code)]
    pub(super) fn scratchpad_group_header(&self, label: &str, count: usize, cx: &mut Context<ScratchpadView>) -> Div {
        let muted = cx.theme().colors.muted_foreground;
        div()
            .h_flex()
            .items_center()
            .gap_1()
            .w_full()
            .h(rems(ui::ROW_HEIGHT_COMPACT))
            .px_1p5()
            .text_xs()
            .font_weight(FontWeight::MEDIUM)
            .text_color(muted)
            .child(label.to_string())
            .child(div().flex_1())
            .child(count.to_string())
    }

    /// 「书签」分区（2026-11-25 用户拍板：跨文件书签管理面放草稿箱）。
    ///
    /// 数据 = 草稿目录各文件的**文件旁 sidecar** 书签（含便签 `label`，与编辑器
    /// 同一数据源）；展开时惰性入队扫描（jobs 工作线程），收起不扫、空结果不重扫。
    /// 行点击 = 打开该草稿并跳到书签行（复用搜索命中的跳行端口，span 置 `None`
    /// 只落光标不选区）。单文件书签操作在编辑器（`Ctrl+Shift+B` / `F8`）；归档侧
    /// 是只读引用查看，不走这条链路。
    pub(super) fn render_scratchpad_bookmarks_section(&self, cx: &mut Context<ScratchpadView>) -> Div {
        let theme = cx.theme();
        let muted = theme.colors.muted_foreground;
        let hover_bg = theme.colors.list_hover;
        let entity = cx.entity();
        let (expanded, loading, rows) = {
            let view = self.scratchpad.borrow();
            (view.bookmarks_expanded, view.bookmarks_loading, view.bookmarks.clone())
        };
        // 展开即触发惰性扫描（与根加载同款「只入队 + 起轮询」；render 纯读约束下
        // 的既有例外——入队本身无 I/O）。
        if expanded {
            self.ensure_bookmarks_loaded(cx);
        }

        let toggle = {
            let entity = entity.clone();
            move |_: &gpui_kit::ClickEvent, _: &mut gpui_kit::Window, app: &mut App| {
                entity.update(app, |this, cx| this.toggle_bookmarks_section(cx));
            }
        };
        let bookmarks_head = GroupHeader::new("sp-bookmarks-head", tr("书签"))
            .debug_selector("sp-bookmarks-head")
            .expanded(expanded)
            .label_icon(Icon::new(gpui_kit::assets::IconName::Bookmark).size(rems(ui::ICON_SIZE_SM)))
            // 计数是**纯文本紧跟组名**（2026-11-25 用户口径：不要胶囊 / 徽标组件）。
            .count(rows.len(), muted)
            .on_click(toggle);

        // 内容行：文件 · 行号 · 便签（muted 截断）；点击跳到书签行。
        let mut list = div().v_flex().w_full().gap_1();
        if loading {
            list = list.child(
                div()
                    .px_1p5()
                    .py_1()
                    .text_xs()
                    .text_color(muted)
                    .child(tr("扫描书签中…")),
            );
        } else if rows.is_empty() {
            list = list.child(
                div()
                    .px_1p5()
                    .py_1()
                    .text_xs()
                    .text_color(muted)
                    .child(tr(
                        "暂无书签（编辑器 Ctrl+Shift+B 添加；草稿箱与项目文件的书签都列在这里）",
                    )),
            );
        } else {
            for row in &rows {
                let host = self.host.clone();
                // 跳行端口吃「文件」字符串：草稿箱行是模块内相对路径（宿主再拼草稿目录），
                // 项目行（书签在项目库里的普通文件）在这里先还原成绝对路径——否则宿主会把它
                // 拼到 `scratchpad/` 下，跳到一个不存在的文件。
                let file = row.hit_file(host.project_root().as_deref());
                let target = ScratchpadSearchHitTarget {
                    file,
                    line: row.line,
                    span: None,
                };
                let label = row.label.clone();
                let name_line = format!("{}:{}", row.name, row.line);
                let row_id = format!(
                    "sp-bm-{}-{}-{}",
                    match row.scope {
                        crate::BookmarkScope::Scratchpad => "sp",
                        crate::BookmarkScope::Project => "pj",
                    },
                    row.relative_path.replace('/', "-"),
                    row.line
                );
                list = list.child(
                    div()
                        .id(row_id)
                        .h_flex()
                        .items_center()
                        .gap_1()
                        .w_full()
                        .h(rems(ui::ROW_HEIGHT_COMPACT))
                        .px_1p5()
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover_bg))
                        .child(
                            div()
                                .flex_none()
                                .text_xs()
                                .child(name_line),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_xs()
                                .text_ellipsis()
                                .text_color(muted)
                                .when(!label.is_empty(), |s| s.child(label.clone())),
                        )
                        .on_click(move |_, _, _| {
                            // 与搜索命中同一跳行端口：宿主覆盖为打开 + 落光标/选区。
                            host.open_search_hit(target.clone());
                        }),
                );
            }
        }

        div()
            .v_flex()
            .w_full()
            .min_h_0()
            .when(expanded, |s| s.flex_1())
            .when(!expanded, |s| s.flex_none())
            .child(bookmarks_head)
            .child(
                Collapsible::new()
                    .open(expanded)
                    .h_full()
                    .content(
                        div()
                            .w_full()
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scrollbar()
                            .px_1()
                            .pb_1()
                            .child(list),
                    ),
            )
    }

    /// 面板头与工具栏：新建 / 新建文件夹 / 导入 / 引用 / 排序 / 刷新 + 选中时的剪贴板行，
    /// 以及 C-4 的冲突条（同一份草稿在编辑器里有未保存修改、磁盘上又被外部改了）。
    ///
    /// 为什么单独成方法：`render_scratchpad` 是面板唯一主视图——把「一行按钮怎么摆」这类
    /// 局部细节搬出来，主视图只剩装配顺序（行为不变：同一元素树，只换了落点）。
    pub(super) fn render_scratchpad_header(&self, cx: &mut Context<ScratchpadView>) -> Div {
        let theme = cx.theme();
        let warning = theme.colors.warning;
        let danger = theme.colors.danger;

        let entity = cx.entity();
        let view_handle = self.scratchpad.clone();
        let conflicts = {
            let view = self.scratchpad.borrow();
            view.conflicts
                .iter()
                .map(|c| (c.relative.clone(), c.absolute.clone(), c.diff.is_some()))
                .collect::<Vec<_>>()
        };

        // ── 工具栏（新建文件 / 新建文件夹 / 刷新）──
        let start_new_file = {
            let entity = entity.clone();
            move |_: &gpui_kit::ClickEvent, window: &mut gpui_kit::Window, app: &mut App| {
                entity.update(app, |this, cx| {
                    this.start_scratchpad_edit(ScratchpadEdit::NewFile, window, cx)
                });
            }
        };
        let start_new_folder = {
            let entity = entity.clone();
            move |_: &gpui_kit::ClickEvent, window: &mut gpui_kit::Window, app: &mut App| {
                entity.update(app, |this, cx| {
                    this.start_scratchpad_edit(ScratchpadEdit::NewFolder, window, cx)
                });
            }
        };
        let refresh = {
            let view = view_handle.clone();
            let entity = entity.clone();
            move |_: &gpui_kit::ClickEvent, _: &mut gpui_kit::Window, app: &mut App| {
                view.borrow_mut().loaded = false;
                entity.update(app, |_, cx| cx.notify());
            }
        };
        // 内容搜索入口（VSCode 对齐，2026-10-11 用户点名）：进入搜索态时侧栏整体切换
        // 为搜索面板（隐藏工具栏/撤销栏/底部区隐藏）；与草稿图「搜文件」输入区分。
        let open_search_panel = {
            let view = view_handle.clone();
            let entity = entity.clone();
            move |_: &gpui_kit::ClickEvent, _: &mut gpui_kit::Window, app: &mut App| {
                {
                    let mut v = view.borrow_mut();
                    v.search_panel_open = true;
                    v.search_mode = ScratchpadSearchMode::Content;
                }
                entity.update(app, |_, cx| cx.notify());
            }
        };
        let cycle_sort = {
            let view = view_handle.clone();
            let entity = entity.clone();
            move |_: &gpui_kit::ClickEvent, _: &mut gpui_kit::Window, app: &mut App| {
                {
                    let mut v = view.borrow_mut();
                    let (mut next_sort, mut next_desc) = (v.sort, v.sort_desc);
                    scratchpad_cycle_sort(&mut next_sort, &mut next_desc);
                    v.sort = next_sort;
                    v.sort_desc = next_desc;
                }
                entity.update(app, |_, cx| cx.notify());
            }
        };

        let import_files = {
            let entity = entity.clone();
            move |_: &gpui_kit::ClickEvent, window: &mut gpui_kit::Window, app: &mut App| {
                entity.update(app, |this, cx| this.pick_scratchpad_imports(window, cx));
            }
        };
        // 打开文件（原地打开，不复制）：与「导入」并列但语义不同——这里选中的路径
        // 直接交给宿主在编辑器里打开，草稿箱目录不新增副本。
        let open_file = {
            let entity = entity.clone();
            move |_: &gpui_kit::ClickEvent, window: &mut gpui_kit::Window, app: &mut App| {
                entity.update(app, |this, cx| this.pick_scratchpad_open_file(window, cx));
            }
        };
        let add_reference = {
            let entity_template = entity.clone();
            move |_: &gpui_kit::ClickEvent, window: &mut gpui_kit::Window, app: &mut App| {
                let entity = entity_template.clone();
                // 2026-10-12 对齐原型「弹窗输入路径+别名」：改弹应用内 Dialog 输入。
                entity.update(app, |this, cx| this.open_ref_dialog(window, cx));
            }
        };

        // K9：工具栏图标按钮由自绘 div 换成 gpui-kit `Button`（ghost 变体透明底）＋
        // hover 出背景；与原 24×24 按钮样式同尺寸；`small` = 24px 与 `w_6 h_6` 对齐）。
        let tool_icon_btn = |id: &'static str,
                             tip: &'static str,
                             icon: IconName,
                             handler: Box<
            dyn Fn(&gpui_kit::ClickEvent, &mut gpui_kit::Window, &mut App) + 'static,
        >| {
            Button::new(id)
                .ghost()
                .small()
                .icon(icon)
                .tooltip(tip)
                .on_click(move |ev, window, app| handler(ev, window, app))
        };
        // path 版图标按钮（assets 全量 SVG 不经 106 子集枚举）：如引用图标换用 link.svg。
        let tool_path_btn = |id: &'static str,
                             tip: &'static str,
                             icon_path: &'static str,
                             handler: Box<
            dyn Fn(&gpui_kit::ClickEvent, &mut gpui_kit::Window, &mut App) + 'static,
        >| {
            Button::new(id)
                .ghost()
                .small()
                .icon(Icon::empty().path(icon_path))
                .tooltip(tip)
                .on_click(move |ev, window, app| handler(ev, window, app))
        };

        let mut toolbar = div().v_flex().w_full();
        // ── 自定义工具栏（2026-12-09 二次改版 + 同日形态回退）
        // 面板内容 = 布局投影出的「组 / 项」两级行，行上的眼睛 / 换区 / ⋯ 折成 `ToolbarOp`
        // 回 `apply_toolbar_op`：本文件不再自己摆开关与移动按钮。
        // 面板形态：贴在 `sp-more-trigger` 下方的浮层（不是右侧抽屉），高度封顶后列表自己滚。
        // 入口 id 与 selector 仍是 `sp-more-trigger`（元素级对齐测试与自动化按它定位）。
        let more_btn = {
            let entity = entity.clone();
            let rows = {
                let entity = entity.clone();
                move |cx: &App| {
                    let layout = entity.read(cx).scratchpad.borrow().toolbar.clone();
                    toolbar_ui::project_rows(&layout, true, toolbar_ui::foldable_when_multiple)
                }
            };
            let on_op = move |op: ScratchpadToolbarOp, window: &mut Window, cx: &mut App| {
                entity.update(cx, |this, cx| this.apply_toolbar_op(op, window, cx));
            };
            toolbar_ui::customize_button(
                toolbar_ui::CustomizeConfig {
                    id_prefix: SP_TOOLBAR_CUSTOMIZE_PREFIX,
                    entry_selector: "sp-more-trigger",
                    entry_tooltip: "自定义工具栏（显示/隐藏、左右位置、顺序）",
                    // 视觉与统一之前一致：竖排三点
                    entry_icon: Some("icons/ellipsis-vertical.svg"),
                    width_rems: SP_TOOLBAR_CUSTOMIZE_WIDTH,
                    max_height_rems: SP_TOOLBAR_CUSTOMIZE_MAX_HEIGHT,
                    // 草稿箱没有"全局默认"这回事：重置 = 回出厂（左 6 右 2）
                    save_default_label: None,
                    // 草稿箱工具栏把按钮平铺在左右两组里、不读 `render`：
                    // 摆画法开关只会点了没反应
                    group_render: false,
                },
                rows,
                scratchpad_toolbar::icon_of_item,
                on_op,
            )
        };

        // 两槽的可见按钮（布局是唯一真相：顺序 / 显隐 / 归槽都由它说；渲染是纯读路径）
        let (left_ids, right_ids) = {
            let layout = self.scratchpad.borrow().toolbar.clone();
            let collect = |side: toolbar_layout::Side| {
                layout
                    .groups(side)
                    .into_iter()
                    .flat_map(|group| group.visible_items())
                    .collect::<Vec<ToolbarButtonKey>>()
            };
            (
                collect(toolbar_layout::Side::Primary),
                collect(toolbar_layout::Side::Secondary),
            )
        };

        // 按钮池：先按目录造一遍（图标 / 提示 / 回调与统一之前逐字相同），再按布局顺序取用。
        // 顺序必须由布局决定——目录序只是"没有自定义时的出厂序"，不是渲染序。
        let (hdr_sort, hdr_sort_desc) = {
            let v = self.scratchpad.borrow();
            (v.sort, v.sort_desc)
        };
        let mut pool: Vec<(ToolbarButtonKey, Button)> = vec![
            (
                ToolbarButtonKey::Search,
                tool_icon_btn(
                    "sp-content-search",
                    "内容搜索（全文查找/替换）",
                    IconName::Search,
                    Box::new(open_search_panel),
                ),
            ),
            (
                ToolbarButtonKey::NewFile,
                tool_icon_btn(
                    "sp-new-file",
                    "新建文件",
                    IconName::Plus,
                    Box::new(start_new_file),
                ),
            ),
            (
                ToolbarButtonKey::NewFolder,
                tool_icon_btn(
                    "sp-new-folder",
                    "新建目录",
                    IconName::Folder,
                    Box::new(start_new_folder),
                ),
            ),
            (
                ToolbarButtonKey::Import,
                tool_icon_btn(
                    "sp-import",
                    "导入文件（复制到草稿箱）",
                    IconName::Inbox,
                    Box::new(import_files),
                ),
            ),
            (
                ToolbarButtonKey::Open,
                tool_path_btn(
                    "sp-open-file",
                    "打开文件（在编辑器中打开原文件，不复制）",
                    "icons/folder-open.svg",
                    Box::new(open_file),
                ),
            ),
            (
                ToolbarButtonKey::Reference,
                tool_path_btn(
                    "sp-add-ref",
                    "添加外部引用（软连接）",
                    "icons/link.svg",
                    Box::new(add_reference),
                ),
            ),
            (
                ToolbarButtonKey::Sort,
                tool_icon_btn(
                    "sp-sort",
                    scratchpad_sort_label(hdr_sort, hdr_sort_desc),
                    if hdr_sort_desc {
                        IconName::SortDescending
                    } else {
                        IconName::SortAscending
                    },
                    Box::new(cycle_sort),
                ),
            ),
            (
                ToolbarButtonKey::Refresh,
                tool_icon_btn(
                    "sp-refresh",
                    "刷新草稿箱",
                    IconName::RefreshCw,
                    Box::new(refresh),
                ),
            ),
        ];
        let mut take = |id: ToolbarButtonKey| -> Option<Button> {
            pool.iter()
                .position(|(key, _)| *key == id)
                .map(|index| pool.remove(index).1)
        };
        let mut left_btns: Vec<Button> = Vec::new();
        for id in &left_ids {
            if let Some(btn) = take(*id) {
                left_btns.push(btn);
            }
        }
        let mut right_btns: Vec<Button> = Vec::new();
        for id in &right_ids {
            if let Some(btn) = take(*id) {
                right_btns.push(btn);
            }
        }

        toolbar = toolbar.child(
            // 统一容器（`PanelToolbar`）：36 高 / 左缘 12 / 1px 下边界；
            // 左槽 = 主槽按钮组，右槽 = 副槽按钮组 + ⋯ 入口。中间弹簧由左槽的
            // `flex_1` 提供——两组才能分居两端（「放在左/右」随之可见）。
            // 此前把 Toolbar 包进 h_flex 行：flex 子元素按内容收缩不铺满，弹簧恒 0 宽，
            // 左右两组永远贴在一起（2026-11-24 用户目视反馈①）。
            PanelToolbar::new("sp-toolbar")
                .left(
                    div()
                        .h_flex()
                        .items_center()
                        .gap_1()
                        .debug_selector(|| "sp-toolbar-left".into())
                        .child(ToolbarGroup::new("sp-toolbar-left-group").children(left_btns)),
                )
                .right(
                    div()
                        .h_flex()
                        .items_center()
                        .gap_1()
                        .debug_selector(|| "sp-toolbar-right".into())
                        .child(ToolbarGroup::new("sp-toolbar-right-group").children(right_btns)),
                )
                .right(more_btn),
        );

        // ── 冲突条（C-4）：同一份草稿在编辑器里有未保存修改，磁盘上又被外部改了 ──
        for (relative, absolute, diff_ready) in conflicts {
            let show_diff = {
                let entity = entity.clone();
                let relative = relative.clone();
                move |_: &gpui_kit::ClickEvent, _: &mut gpui_kit::Window, app: &mut App| {
                    entity.update(app, |this, cx| {
                        this.show_scratchpad_conflict_diff(relative.clone(), cx)
                    });
                }
            };
            let reload = {
                let entity = entity.clone();
                let absolute = absolute.clone();
                move |_: &gpui_kit::ClickEvent, window: &mut gpui_kit::Window, app: &mut App| {
                    entity.update(app, |this, cx| {
                        this.reload_scratchpad_conflict(absolute.clone(), window, cx)
                    });
                }
            };
            let ignore = {
                let entity = entity.clone();
                let relative = relative.clone();
                move |_: &gpui_kit::ClickEvent, _: &mut gpui_kit::Window, app: &mut App| {
                    entity.update(app, |this, cx| {
                        this.ignore_scratchpad_conflict(relative.clone(), cx)
                    });
                }
            };
            toolbar = toolbar.child(
                div()
                    .v_flex()
                    .w_full()
                    .gap_1()
                    .p_1()
                    .rounded_sm()
                    .border_1()
                    .border_color(warning)
                    .child(
                        div()
                            .h_flex()
                            .items_center()
                            .gap_1()
                            .w_full()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_xs()
                                    .text_color(danger)
                                    .child(format!("冲突：{relative}")),
                            )
                            .child(
                                Button::new(format!("sp-conflict-diff-{relative}"))
                                    .small()
                                    .label(if diff_ready {
                                        "查看差异"
                                    } else {
                                        "计算中…"
                                    })
                                    .disabled(!diff_ready)
                                    .on_click(show_diff),
                            )
                            .child(
                                Button::new(format!("sp-conflict-reload-{relative}"))
                                    .small()
                                    .label(tr("重载"))
                                    .on_click(reload),
                            )
                            .child(
                                Button::new(format!("sp-conflict-ignore-{relative}"))
                                    .small()
                                    .ghost()
                                    .label(tr("忽略"))
                                    .on_click(ignore),
                            ),
                    ),
            );
        }

        toolbar
    }
}
