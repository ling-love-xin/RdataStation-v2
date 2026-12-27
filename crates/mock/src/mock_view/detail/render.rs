//! 中央编辑区：一张表的五段（表身份 / 表级参数 / 列构造 / 数据预览 / 出口）。
//!
//! 一条 tab = 一张表（[`DetailTarget::Table`]），没有「结果表 tab」这一种东西：
//! 生成结果挂在表自己身上（`MockTable::run`），所以一段表只需要一套渲染路径。
//!
//! 段内内容大多归面板（[`MockPanel::render_identity`] / [`MockPanel::render_column_tools`] /
//! [`MockPanel::render_sink_bar`]），因为那些块要读写面板状态；这里只负责**骨架**：
//! 三段可拖分栏 + 每段自己的滚动 + 底部固定的出口栏 + 焦点与快捷键落点。
//!
//! 分栏顺序固定，不随状态变化——「表身份 / 列 / 预览」在空表、生成中、生成后三种状态下
//! 位置一致，用户不必重新找。出口栏不进分栏：它是这张表的**动作**，不该被拖窄。

use super::*;
use shared::i18n::tr;

impl Render for MockDetailView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let more = theme.colors.muted_foreground;
        let id = self.target.table_id();
        let tab_key = self.target.key();

        // 一次读齐（读租约不能跨到面板的 `update`：那要独占面板）
        let (generated, sort_label, shown_rows, dropped) = {
            let panel = self.panel.read(cx);
            let table = panel.config_for(id).table_name.clone();
            let generated = panel.table(id).and_then(|t| t.run.clone());
            let shown = panel.preview_for(&table);
            (
                generated,
                shown.and_then(|(_, sort)| sort).map(|sort| sort.label()),
                shown.map_or(0, |(preview, _)| preview.rows.len()),
                panel.results_dropped_by_project_switch(),
            )
        };

        // 段 ① 表名 + 段 ② 表级参数
        let identity = self.panel.update(cx, |panel, cx| {
            panel.render_identity(id, &tab_key, window, cx)
        });
        let head_block = div()
            .v_flex()
            .gap_2()
            .w_full()
            .pb_2()
            .border_b_1()
            .border_color(theme.colors.border)
            .child(identity);

        // 段 ③ 列构造：工具条 + 列清单（清单本体在 `detail/fields.rs`）
        let tools = self.panel.update(cx, |panel, cx| {
            panel.render_column_tools(id, &tab_key, window, cx)
        });
        let has_any = !self.panel.read(cx).config_for(id).columns.is_empty();
        let mut columns_block = div().v_flex().gap_2().w_full().child(tools);
        if has_any {
            columns_block = columns_block.child(self.render_fields(window, cx));
        } else {
            // 空清单只留一句「下一步」：按钮全在工具条里（位置固定），这里不画卡不塞按钮
            columns_block = columns_block.child(card_note(
                &theme,
                tr("还没有列：用「预设」一键起手，或「导入结构」从既有表拷列，或「＋ 列」逐列搭"),
            ));
        }

        // 段 ④ 预览
        let mut preview_block = div().v_flex().gap_2().w_full().flex_1().min_h_0();
        if let Some(info) = generated.as_ref() {
            let title = match &sort_label {
                Some(label) => format!(
                    "预览（{label} · 前 {shown_rows} 行 · 共 {} 行）",
                    with_thousands(u64::from(info.row_count))
                ),
                None => format!(
                    "预览（前 {shown_rows} 行 · 共 {} 行）",
                    with_thousands(u64::from(info.row_count))
                ),
            };
            let temp_table = info.temp_table_name.clone();
            let elapsed_ms = info.elapsed_ms;
            let sort_note = sort_label.as_ref().map(|label| {
                format!(
                    "「{label}」是重查临时表得来的全局前 {shown_rows} 行，不是生成顺序的前几行；\
                     点表头右端的箭头可换向 / 取消，右键同一套。"
                )
            });
            // 临时表名 / 耗时是技术细节：低频解释进悬停，不占常驻高度
            let title_hover = HoverCard::new(ElementId::Name(SharedString::from(format!(
                "mock-preview-tech-{tab_key}"
            ))))
            .trigger(
                div()
                    .h_flex()
                    .items_center()
                    .gap_1()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .text_color(more)
                            .text_ellipsis()
                            .child(title),
                    )
                    .child(info_hint_icon(&theme)),
            )
            .content(move |_, _, _cx| {
                let mut card = div()
                    .v_flex()
                    .gap_1()
                    .p_2()
                    .text_xs()
                    .child(format!("临时表 {temp_table} · 生成耗时 {elapsed_ms} ms"));
                if let Some(note) = sort_note.clone() {
                    card = card.child(div().max_w(ui::STATUS_TOOLTIP_MAX_WIDTH).child(note));
                }
                card
            });
            preview_block = preview_block.child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .w_full()
                    .child(title_hover)
                    .child(self.panel.update(cx, |panel, cx| {
                        panel.render_preview_limit_menu(&tab_key, cx)
                    })),
            );
        }

        if generated.is_some() && shown_rows > 0 {
            self.ensure_preview_table(window, cx);
            if let Some(table) = self.preview_table.clone() {
                preview_block = preview_block.child(
                    div()
                        .size_full()
                        .flex_1()
                        .min_h_0()
                        .min_w_0()
                        .debug_selector(|| "mock-preview-table".to_string())
                        // 行高 / 斑马纹与结果集网格同档：并排对照时观感不能歪
                        .child(
                            DataTable::new(&table)
                                .stripe(true)
                                .with_size(ui::PREVIEW_TABLE_SIZE),
                        ),
                );
            }
        } else {
            // 空态：原因 + 下一步（不是一行灰字，预览段是三段里最大的一块）
            let (title, desc): (&'static str, SharedString) = if generated.is_some() {
                (
                    tr("预览为空"),
                    SharedString::from(tr("这张表没有可显示的行")),
                )
            } else if dropped {
                (
                    tr("结果已随项目切换作废"),
                    SharedString::from(tr("切项目会清空 mock 结果；表设计还在，重新生成后再看")),
                )
            } else {
                let columns_note = {
                    let panel = self.panel.read(cx);
                    let columns = panel.config_for(id).columns.clone();
                    let mut names: Vec<String> = columns
                        .iter()
                        .take(6)
                        .map(|column| column.def.name.clone())
                        .collect();
                    if columns.len() > names.len() {
                        names.push(format!("…共 {} 列", columns.len()));
                    }
                    names.join(" · ")
                };
                let desc: SharedString = if columns_note.is_empty() {
                    SharedString::from(tr("还没有列（先加列再生成）"))
                } else {
                    SharedString::from(format!(
                        "{columns_note}——点「生成」在内存临时表里产出数据，预览跟着来"
                    ))
                };
                (tr("还没有生成结果"), desc)
            };
            let panel_entity = self.panel.clone();
            let running = self.panel.read(cx).is_running();
            let sel_key = tab_key.clone();
            preview_block = preview_block.child(
                Empty::new()
                    .header(
                        EmptyHeader::new()
                            .media(
                                EmptyMedia::new()
                                    .with_variant(EmptyMediaVariant::Icon)
                                    .child(
                                        Icon::new(IconName::Inbox).size(rems(ui::PANEL_ICON_SIZE)),
                                    ),
                            )
                            .title(EmptyTitle::new().child(title))
                            .description(EmptyDescription::new().child(desc)),
                    )
                    // 只有「还没生成」才给生成按钮：有结果但空行时再给一个「生成」会像是能强迫出数据
                    .when(!dropped && generated.is_none(), |this| {
                        this.content(
                            EmptyContent::new().child(
                                div()
                                    .debug_selector(move || {
                                        format!("mock-preview-generate-{sel_key}")
                                    })
                                    .child(
                                        button(
                                            format!("mock-preview-generate-{tab_key}"),
                                            tr("生成"),
                                            ActionKind::Main,
                                        )
                                        .disabled(running)
                                        .on_click(
                                            move |_, _window, app| {
                                                panel_entity.update(app, |panel, cx| {
                                                    panel.focus_config(id);
                                                    panel.run_generate(cx);
                                                });
                                            },
                                        ),
                                    ),
                            ),
                        )
                    })
                    .min_h(rems(ui::PREVIEW_MIN_HEIGHT)),
            );
        }

        // 段 ⑤ 出口栏（固定底部，不进分栏）
        let sink_block = self
            .panel
            .update(cx, |panel, cx| panel.render_sink_bar(id, &tab_key, cx));

        // 三段可拖分栏：表身份 / 列 / 预览，各自独立滚动（列多、预览虚拟化，各滚各的）。
        // 拖到哪记到哪：第 3 段是预览（`sizes()[2]`），换算回 rem 存面板字段，跨 tab 沿用。
        let font_size = cx.theme().font_size;
        let preview_max = (self.panel.read(cx).detail_preview_rem * font_size)
            .max(ui::DETAIL_PREVIEW_MIN_HEIGHT)
            .min(ui::DETAIL_PREVIEW_MAX_HEIGHT);
        let split_panel = self.panel.clone();
        let split = v_resizable(format!("mock-detail-split-{tab_key}"))
            .child(
                resizable_panel()
                    .size(ui::DETAIL_HEADER_HEIGHT)
                    // 下界必须小于初始高度，否则往下拖一碰到 `min_h` 就停住（「拖不动」）
                    .size_range(ui::DETAIL_HEADER_MIN_HEIGHT..ui::DETAIL_HEADER_MAX_HEIGHT)
                    .child(
                        div()
                            .size_full()
                            .min_h_0()
                            .p_3()
                            .overflow_y_scrollbar()
                            .child(head_block),
                    ),
            )
            .child(
                resizable_panel()
                    .size_range(ui::DETAIL_COLUMNS_MIN_HEIGHT..ui::DETAIL_COLUMNS_MAX_HEIGHT)
                    // basis 0：高度完全由 flex 分配（默认 basis=auto 会让列一多就把预览段推出视口）
                    .flex_basis(ui::FLEX_BASIS_ZERO)
                    .child(
                        div().size_full().min_h_0().overflow_hidden().child(
                            div()
                                .size_full()
                                .min_h_0()
                                .p_3()
                                .overflow_y_scrollbar()
                                .child(columns_block),
                        ),
                    ),
            )
            .child(
                resizable_panel()
                    .size(preview_max)
                    .size_range(ui::DETAIL_PREVIEW_MIN_HEIGHT..ui::DETAIL_PREVIEW_MAX_HEIGHT)
                    .child(
                        div()
                            .size_full()
                            .min_h_0()
                            .p_3()
                            .flex()
                            .flex_col()
                            .child(preview_block),
                    ),
            )
            .on_resize(move |state, _window, app| {
                if let Some(h) = state.read(app).sizes().get(2).copied() {
                    let ratio = h / font_size;
                    split_panel.update(app, |panel, cx| {
                        panel.detail_preview_rem = ratio;
                        cx.notify();
                    });
                }
            });

        let mut body = div()
            .id(format!("mock-detail-{tab_key}"))
            .role(gpui::Role::Group)
            .v_flex()
            .size_full()
            .min_h_0()
            .gap_2()
            .p_3()
            .child(div().flex_1().min_h_0().child(split))
            .child(
                div()
                    .flex_none()
                    .border_t_1()
                    .border_color(theme.colors.border)
                    .child(sink_block),
            );

        body = body
            .track_focus(&self.focus_handle)
            .key_context("mock-detail")
            .on_action(cx.listener(Self::on_generate_key));

        body
    }
}

/// 推给预览表的那一份快照：表名 + 列名 + 行 + 生效中的排序（`None` = 按生成顺序）。
///
/// 三个字段要一起换：只换行不换列会让右键记下的位置错位，只换排序不重建表头会让箭头与数据不一致。
pub(crate) struct PreviewSnapshot {
    /// 哪张表的结果（右键排序时按它去找临时表）
    pub(crate) table: String,
    /// 数据列名（不含行号槽）
    pub(crate) columns: Vec<String>,
    /// 取样行（引擎已渲染成文本；每行长度 == `columns.len()`）
    pub(crate) rows: Vec<Vec<String>>,
    /// 生效中的排序（列名 + 是否降序），`None` = 生成顺序
    pub(crate) sort: Option<(String, bool)>,
}
