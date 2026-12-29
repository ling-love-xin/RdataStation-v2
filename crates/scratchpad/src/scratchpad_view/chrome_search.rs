//! 搜索行与搜索结果面板（虚拟列表 + 命中高亮）。
//
//! 由 `chrome.rs` 拆分而来（W5）：纯搬迁，行为与职责边界未变。

use super::*;
use shared::i18n::tr;

use gpui_kit::component::Sizable;

impl<'a> ScratchpadChrome<'a> {
    /// 搜索行：文件名过滤 / 内容搜索的模式 chip + 输入框 + 内容模式下的 `.*` 与 `Aa`。
    ///
    /// 搜索状态在点击回调里改（`view.search_mode` 等），这里只做投影与渲染。
    /// 搜索态完整面板（2026-10-11 VSCode 对齐；由草稿图工具栏 ⌕ 进入，← 返回退出）。
    /// 顶部工具栏（返回 / 刷新 / 清除 / 新建编辑器查询 / 展开折叠明细）→ 垂直表单
    /// （搜索 / 替换 / 包含 / 排除）→ 统一搜索结果树。
    pub(super) fn render_scratchpad_search_pane(
        &self,
        window: &mut Window,
        cx: &mut Context<ScratchpadView>,
    ) -> Div {
        let theme = cx.theme();
        let _hover_bg = theme.colors.list_hover;
        let _selected_bg = theme.colors.list_active;
        let fg = theme.colors.foreground;
        let muted = theme.colors.muted_foreground;

        let entity = cx.entity();
        let view_handle = self.scratchpad.clone();

        // ── 顶部工具栏（VSCode 搜索面板形态；原型 437-445）──
        let close_panel = {
            let view = view_handle.clone();
            let entity = entity.clone();
            move |_: &gpui_kit::ClickEvent, _: &mut gpui_kit::Window, app: &mut App| {
                {
                    let mut v = view.borrow_mut();
                    v.search_panel_open = false;
                }
                entity.update(app, |_, cx| cx.notify());
            }
        };
        let refresh_search = {
            let entity = entity.clone();
            move |_: &gpui_kit::ClickEvent, _: &mut gpui_kit::Window, app: &mut App| {
                entity.update(app, |this, cx| this.run_scratchpad_content_search(cx));
            }
        };
        let clear_search_box = {
            let view = view_handle.clone();
            let entity = entity.clone();
            move |_: &gpui_kit::ClickEvent, window: &mut gpui_kit::Window, app: &mut App| {
                // 用户点名（2026-10-14）：工具栏「清除」清的是**搜索框内容**而不是结果。
                // `InputState::set_value` 不发 `Change` 事件（程序化回填不触发副作用），
                // 所以结果要在这里同步清掉，界面不会残留旧结果。
                if let Some(input) = view.borrow().search_input.clone() {
                    input.update(app, |s, cx| s.set_value("", window, cx));
                }
                {
                    let mut v = view.borrow_mut();
                    v.search_view = None;
                    v.search_stats = None;
                    v.search_expanded.clear();
                }
                entity.update(app, |this, cx| {
                    this.host.show_search_results(None, cx);
                    this.host.notify_host(cx);
                    cx.notify();
                });
            }
        };
        let open_in_editor_tab = {
            let entity = entity.clone();
            move |_: &gpui_kit::ClickEvent, _: &mut gpui_kit::Window, app: &mut App| {
                entity.update(app, |this, cx| {
                    let view = this.scratchpad.borrow().search_view.clone();
                    this.host.show_search_results(view, cx);
                    this.host.notify_host(cx);
                });
            }
        };
        // ─ 展开/折叠下方匹配明细：点击切换「全部收起 / 全部展开」。
        let toggle_details = {
            let view = view_handle.clone();
            let entity = entity.clone();
            move |_: &gpui_kit::ClickEvent, _: &mut gpui_kit::Window, app: &mut App| {
                let mut v = view.borrow_mut();
                let has_hit_collapsed = v.search_expanded.iter().any(|k| k.starts_with("h:"));
                if !has_hit_collapsed {
                    // 全部收起：按当前结果收集命中 / 文件 key。
                    // 只收集命中明细键（h:{file}#{line}），目录/文件行折叠状态不受影响（2026-10-12）。
                    let mut keys: Vec<String> = Vec::new();
                    if let Some(sv) = &v.search_view {
                        for hit in &sv.hits {
                            keys.push(format!("h:{}#{}", hit.file, hit.line));
                        }
                    }
                    v.search_expanded.extend(keys);
                } else {
                    v.search_expanded.retain(|k| !k.starts_with("h:"));
                }
                drop(v);
                entity.update(app, |_, cx| cx.notify());
            }
        };
        // 展开/折叠明细按钮图标两态（2026-10-12）：h: 键存在（明细已收起）→ ChevronDown（点击展开）；
        // 无 h: 键（明细已展开）→ ChevronUp（点击收起）。
        let details_icon = if self
            .scratchpad
            .borrow()
            .search_expanded
            .iter()
            .any(|k| k.starts_with("h:"))
        {
            IconName::ChevronDown
        } else {
            IconName::ChevronUp
        };
        let toolbar = div()
            .h_flex()
            .items_center()
            .gap_1()
            .w_full()
            .px_1p5()
            .py_1()
            .border_b_1()
            .border_color(theme.colors.border)
            .child(
                Button::new("sp-search-back")
                    .ghost()
                    .small()
                    .icon(IconName::ArrowLeft)
                    .tooltip(tr("返回文件树（退出搜索状态）"))
                    .on_click(close_panel),
            )
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(fg)
                    .child(tr("搜索")),
            )
            .child(div().flex_1())
            .child(
                Button::new("sp-search-refresh")
                    .ghost()
                    .small()
                    .icon(IconName::RefreshCw)
                    .tooltip(tr("重新执行当前搜索"))
                    .on_click(refresh_search),
            )
            .child(
                Button::new("sp-search-clear")
                    .ghost()
                    .small()
                    .icon(IconName::Close)
                    .tooltip(tr("清除搜索内容"))
                    .on_click(clear_search_box),
            )
            .child(
                Button::new("sp-search-newtab")
                    .ghost()
                    .small()
                    .icon(IconName::Search)
                    .tooltip(tr("新建编辑器查询（打开「搜索 query」独立 Tab）"))
                    .on_click(open_in_editor_tab),
            )
            .child(
                // 原型 445 sp-details：「文件 ▸」（2026-10-11 对齐；展开/折叠下方匹配明细）。
                Button::new("sp-search-details")
                    .ghost()
                    .small()
                    .icon(details_icon)
                    .tooltip(tr("展开/折叠下方匹配明细"))
                    .on_click(toggle_details),
            );

        // ── 搜索（内容搜索；草稿图文件搜索入口已收敛为普通工具栏下方的过滤行）──
        let (search_regex, search_case) = {
            let v = self.scratchpad.borrow();
            (v.search_regex, v.search_case)
        };
        let toggle_regex = {
            let view = view_handle.clone();
            let entity = entity.clone();
            move |_: &gpui_kit::ClickEvent, _: &mut gpui_kit::Window, app: &mut App| {
                {
                    let mut v = view.borrow_mut();
                    v.search_regex = !v.search_regex;
                }
                entity.update(app, |_, cx| cx.notify());
            }
        };
        let toggle_case = {
            let view = view_handle.clone();
            let entity = entity.clone();
            move |_: &gpui_kit::ClickEvent, _: &mut gpui_kit::Window, app: &mut App| {
                {
                    let mut v = view.borrow_mut();
                    v.search_case = !v.search_case;
                }
                entity.update(app, |_, cx| cx.notify());
            }
        };
        let toggle_word = {
            let view = view_handle.clone();
            let entity = entity.clone();
            move |_: &gpui_kit::ClickEvent, _: &mut gpui_kit::Window, app: &mut App| {
                {
                    let mut v = view.borrow_mut();
                    v.search_word = !v.search_word;
                }
                entity.update(app, |_, cx| cx.notify());
            }
        };
        // ── 搜索行（VSCode 式，2026-10-11 用户点名）：Aa/ab/.* 嵌在输入框内右侧 ──
        // 运行方式：输入框 Enter 触发（`ensure_scratchpad_inputs` 的 PressEnter 订阅）；
        // 不再有模式 chip / 运行按钮（原型 449-460，用户拍板确认删除）。
        // 无边框输入框靠一层底显形（与普通视图搜索行、导航面板同一处理；2026-11-24 反馈②）。
        // 搜索 / 替换 / 包含 / 排除四行**同一档**（2026-11-25 反馈③）：四行都挂在
        // `search_block`（`px_1p5` = 6、`gap_1` = 4）下，本行不再自带内距与底色。
        // 此前本行多包了一层 `bg(group_box)` + `px_1p5` + `pb_1`：左缘比另三行多缩 6、
        // 与替换行之间多 4；而 `Input` 暗色底是 `input_background()` = `input` 混透明 30%
        // （`vendor/gpui-component/src/theme/mod.rs:503`），叠在 `group_box`(#171717) 上呈
        // #282828、叠在 `background`(#1F1F1F) 上呈 #2D2D2D —— 同一个控件同屏出现两种色。
        // 去掉这层容器后四个框同色同缘同为 4 间距。
        let mut search_row = div()
            .h_flex()
            .items_center()
            .gap_1()
            .w_full()
            // 元素级几何锚点：四行同左缘 / 同间距的回归测试用（与另三行同口径）。
            .debug_selector(|| "sp-search-row".to_string());
        if let Some(input) = self.scratchpad.borrow().content_search_input.clone() {
            let search_word = self.scratchpad.borrow().search_word;
            let word_btn = Button::new("sp-word")
                .ghost()
                .small()
                .label("ab")
                .toggled(search_word)
                .tooltip(tr("全字匹配（ab 开关：仅匹配完整单词）"))
                .on_click(toggle_word);
            let reg_btn = Button::new("sp-regex")
                .ghost()
                .small()
                .label(".*")
                .toggled(search_regex)
                .tooltip(tr("使用正则表达式（如 \\d+ 匹配数字；关掉则按纯文本匹配）"))
                .on_click(toggle_regex);
            let case_btn = Button::new("sp-case")
                .ghost()
                .small()
                .icon(IconName::CaseSensitive)
                .toggled(search_case)
                .tooltip(tr("区分大小写（Aa 开关）"))
                .on_click(toggle_case);
            search_row = search_row.child(
                div().flex_1().min_w_0().child(
                    Input::new(&input)
                        .bordered(false)
                        .focus_bordered(true)
                        .w_full()
                        .suffix(
                            div()
                                .h_flex()
                                .items_center()
                                .gap_0p5()
                                // 顺序对齐原型 450-452：Aa / ab / .*（2026-10-11 全面对齐：与中间 es-bar 一致）。
                                .child(case_btn)
                                .child(word_btn)
                                .child(reg_btn),
                        ),
                ),
            );
        }

        // ── VSCode 搜索面板形态（2026-10-10 对齐）：搜索框下方 = 替换行 + 高级选项 ──
        // 替换输入/包含/排除输入由 `ensure_scratchpad_inputs` 懒建；搜索态内恒为内容搜索。
        let mut search_block = div().v_flex().w_full().gap_1().px_1p5().pb_1();
        search_block = search_block.child(toolbar).child(search_row);
        // 替换行：`[输入(placeholder=替换, 内嵌 AB)] [⬇ 全部替换] [⋯ 高级选项开关]`
        // （2026-10-11 用户点名：搜索/替换输入框的提示已明；AB=保留大小写开关嵌框内；
        //    ⋯ 控制包含/排除文件 glob 的展开与收起，默认收起。）
        let replace_filled = self
            .scratchpad
            .borrow()
            .search_replace_input
            .as_ref()
            .map(|i| !i.read(cx).value().trim().is_empty())
            .unwrap_or(false);
        let replace_all = {
            let entity = entity.clone();
            move |_: &gpui_kit::ClickEvent, _: &mut gpui_kit::Window, app: &mut App| {
                entity.update(app, |this, cx| this.replace_scratchpad_all(cx));
            }
        };
        let advanced = self.scratchpad.borrow().search_advanced;
        let toggle_advanced = {
            let view = view_handle.clone();
            let entity = entity.clone();
            move |_: &gpui_kit::ClickEvent, _: &mut gpui_kit::Window, app: &mut App| {
                {
                    let mut v = view.borrow_mut();
                    v.search_advanced = !v.search_advanced;
                }
                entity.update(app, |_, cx| cx.notify());
            }
        };
        let toggle_replace_case = {
            let view = view_handle.clone();
            let entity = entity.clone();
            move |_: &gpui_kit::ClickEvent, _: &mut gpui_kit::Window, app: &mut App| {
                {
                    let mut v = view.borrow_mut();
                    v.search_replace_case = !v.search_replace_case;
                }
                entity.update(app, |_, cx| cx.notify());
            }
        };
        let replace_case = self.scratchpad.borrow().search_replace_case;
        let mut replace_row = div()
            .h_flex()
            .items_center()
            .gap_1()
            .w_full()
            .debug_selector(|| "sp-replace-row".to_string());
        if let Some(input) = self.scratchpad.borrow().search_replace_input.clone() {
            // AB 开关嵌在替换输入框内右侧（VSCode 式；与搜索行 Aa/.* 同形态）。
            let ab_btn = Button::new("sp-replace-case")
                    .ghost()
                    .small()
                    .label("AB")
                    .toggled(replace_case)
                    .tooltip(tr("保留大小写（已接入：替换时保持命中词的原有大小写格式，如全大写/首字母大写/全小写）"))
                    .on_click(toggle_replace_case);
            replace_row = replace_row.child(
                div().flex_1().min_w_0().child(
                    Input::new(&input)
                        .bordered(false)
                        .focus_bordered(true)
                        .w_full()
                        .suffix(div().h_flex().items_center().gap_0p5().child(ab_btn)),
                ),
            );
        } else {
            replace_row = replace_row.child(div().flex_1());
        }
        replace_row = replace_row.child(
            // 用户点名（2026-10-10）：查找/替换这类动作按钮用图标 + tooltip 做提示
            // （gpui-kit 组件；图标 `IconName::Replace`，语义与 VSCode 替换入口一致）。
            Button::new("sp-replace-all")
                .small()
                .icon(IconName::Replace)
                .tooltip(tr("全部替换（替换输入框内按 Enter 等效）"))
                .disabled(!replace_filled)
                .on_click(replace_all),
        );
        // 三个竖点：包含/排除文件 glob 的展开/收起开关（默认收起，2026-10-11 用户点名）。
        replace_row = replace_row.child(
            Button::new("sp-advanced-toggle")
                .small()
                .icon(IconName::Ellipsis)
                .tooltip(if advanced {
                    "收起高级选项（包含/排除文件）"
                } else {
                    "展开高级选项（包含/排除文件）"
                })
                .on_click(toggle_advanced),
        );
        search_block = search_block.child(replace_row);

        // 高级选项：`包含的文件 / 排除的文件`（VSCode glob；由替换行右侧 ⋯ 展开收起）。
        // 2026-10-11 用户点名对齐原型：**无显式 label**（placeholder 即提示）。
        // 行尾操作按钮（包含：编辑 / 👁 查看；排除：设置）。
        // 输入框聚焦时显示 glob 样例 hint。
        if advanced {
            let include_input = self.scratchpad.borrow().search_include_input.clone();
            let exclude_input = self.scratchpad.borrow().search_exclude_input.clone();
            let hint_include = {
                let view = view_handle.clone();
                let entity = entity.clone();
                move |_: &gpui_kit::ClickEvent, _: &mut gpui_kit::Window, app: &mut App| {
                    let mut v = view.borrow_mut();
                    v.show_include_hint = !v.show_include_hint;
                    drop(v);
                    entity.update(app, |_, cx| cx.notify());
                }
            };
            let hint_exclude = {
                let view = view_handle.clone();
                let entity = entity.clone();
                move |_: &gpui_kit::ClickEvent, _: &mut gpui_kit::Window, app: &mut App| {
                    let mut v = view.borrow_mut();
                    v.show_exclude_hint = !v.show_exclude_hint;
                    drop(v);
                    entity.update(app, |_, cx| cx.notify());
                }
            };
            let mut include_row = div()
                .h_flex()
                .w_full()
                .items_center()
                .gap_1()
                .debug_selector(|| "sp-include-row".to_string());
            if let Some(input) = include_input {
                include_row = include_row
                    .child(
                        div().flex_1().min_w_0().child(
                            Input::new(&input)
                                .bordered(false)
                                .focus_bordered(true)
                                .w_full(),
                        ),
                    )
                    .child(
                        Button::new("sp-glob-edit")
                            .ghost()
                            .small()
                            .icon(IconName::Settings2)
                            .tooltip(tr("编辑包含文件规则（glob）"))
                            .on_click(hint_include.clone()),
                    )
                    .child(
                        Button::new("sp-glob-view")
                            .ghost()
                            .small()
                            .icon(IconName::Eye)
                            .tooltip(tr("查看 glob 样例"))
                            .on_click(hint_include),
                    );
            }
            let mut exclude_row = div()
                .h_flex()
                .w_full()
                .items_center()
                .gap_1()
                .debug_selector(|| "sp-exclude-row".to_string());
            if let Some(input) = exclude_input {
                exclude_row = exclude_row
                    .child(
                        div().flex_1().min_w_0().child(
                            Input::new(&input)
                                .bordered(false)
                                .focus_bordered(true)
                                .w_full(),
                        ),
                    )
                    .child(
                        Button::new("sp-glob-settings")
                            .ghost()
                            .small()
                            .icon(IconName::Settings)
                            .tooltip(tr("设置排除文件规则（glob）"))
                            .on_click(hint_exclude),
                    );
            }
            search_block = search_block.child(include_row).child(exclude_row);

            // glob 样例 hint（2026-10-11 用户点名：点击输入框时给出包含/排除样例）：
            // 聚焦输入框或点操作按钮时显示，浅色小字 + 斜杠分隔。
            let (include_focused, exclude_focused) = {
                let v = self.scratchpad.borrow();
                (v.show_include_hint, v.show_exclude_hint)
            };
            let include_focused = include_focused
                || self
                    .scratchpad
                    .borrow()
                    .search_include_input
                    .as_ref()
                    .map(|i| i.read(cx).presentation().focus_handle().is_focused(window))
                    .unwrap_or(false);
            let exclude_focused = exclude_focused
                || self
                    .scratchpad
                    .borrow()
                    .search_exclude_input
                    .as_ref()
                    .map(|i| i.read(cx).presentation().focus_handle().is_focused(window))
                    .unwrap_or(false);
            if include_focused {
                search_block = search_block.child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .px_1()
                        .child(tr("样例：*.sql, src/**/include（留空搜索全部文件）")),
                );
            }
            if exclude_focused {
                search_block = search_block.child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .px_1()
                        .child(tr("样例：*.log, .git/, target/（留空不排除）")),
                );
            }
        }

        // 统计行（VSCode 搜索面板「N 文件中的 M 个结果」）：最近一次内容搜索的去重文件数、
        // 命中行数与扫描文件数；`search_stats = None`（未搜索 / 已清空）时不显示。
        // 右侧「在编辑器中打开」链接（原型 484，2026-10-11 用户点名新增）。
        if let Some((files, hits, scanned)) = self.scratchpad.borrow().search_stats {
            let stats_text = if hits == 0 {
                format!("无结果 · 已扫描 {scanned} 个文件")
            } else {
                format!("{files} 个文件中 {hits} 个结果 · 已扫描 {scanned} 个文件")
            };
            let open_in_editor = {
                let entity = entity.clone();
                move |_: &gpui_kit::ClickEvent, _: &mut gpui_kit::Window, app: &mut App| {
                    entity.update(app, |this, cx| {
                        let view = this.scratchpad.borrow().search_view.clone();
                        this.host.show_search_results(view, cx);
                        this.host.notify_host(cx);
                    });
                }
            };
            search_block = search_block.child(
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
                            .text_color(muted)
                            .child(stats_text),
                    )
                    .child(
                        Button::new("sp-stats-open")
                            .ghost()
                            .small()
                            .label(tr("在编辑器中打开"))
                            .on_click(open_in_editor),
                    ),
            );
        }

        // 侧栏搜索结果树（2026-10-11 用户点名：结构与草稿箱树一致，目录用 folder 图标、
        // 文件类型图标、层级缩进，命中明细缩进对齐文件节点名）。
        if let Some(search) = self.scratchpad.borrow().search_view.clone()
            && !search.hits.is_empty()
        {
            search_block = search_block.child(self.render_search_results_tree(&search, cx));
        }

        search_block
    }
}
