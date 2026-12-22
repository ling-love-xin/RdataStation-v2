//! 右栏第四区：历史——最近的生成运行（定高、可滚、可折叠）。
//!
//! 一条历史 = 一次生成运行（表名 / 场景名 · 行数 · 耗时 · 时间），行尾两件事：重放 / 删除。
//! 重放只填 `seed` / `locale`——列配置在库里另存，不靠历史恢复。

use shared::i18n::tr;
use super::*;

impl MockPanel {
    /// 第四区渲染。
    pub(crate) fn render_history(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme().clone();
        let entity = cx.entity();
        let open = self.fold_open;
        let count = self.runs.len();

        let toggle_entity = entity.clone();
        let head = div()
            .id("mock-history-head")
            .h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .cursor_pointer()
            .on_click(move |_, _, app| {
                let toggle_entity = toggle_entity.clone();
                toggle_entity.update(app, |panel, cx| {
                    panel.fold_open = !panel.fold_open;
                    cx.notify();
                });
            })
            .child(div().h_flex().items_center().gap_1().child(
                Icon::new(if open {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                })
                .xsmall()
                .text_color(text_hint(&theme)),
            ))
            .child(div().child(section(&theme, tr("历史"))))
            .child(card_note(&theme, format!("{count}")));

        let mut body = div().v_flex().gap_2().w_full().child(head);
        if !open {
            return body;
        }

        if let Some(error) = self.history_error.clone() {
            body = body.child(error_line(&theme, error));
        } else if count == 0 {
            body = body.child(
                div()
                    .w_full()
                    .text_xs()
                    .text_color(text_hint(&theme))
                    .child(if self.history_loading {
                        tr("正在读取…").to_string()
                    } else {
                        tr("还没有生成记录").to_string()
                    }),
            );
        } else {
            let rows: Vec<HistoryRow> = self.runs.iter().map(HistoryRow::of).collect();

            let mut list = div().v_flex().gap_1().w_full();
            for row in rows {
                let replay_entity = entity.clone();
                let delete_entity = entity.clone();
                let replay_id = row.id.clone();
                let delete_id = row.id.clone();
                list = list.child(
                    row_card(&theme)
                        .id(format!("mock-history-row-{}", row.id))
                        .h_flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_xs()
                                .text_ellipsis()
                                .child(row.name),
                        )
                        .child(card_note(&theme, row.note))
                        .child(
                            icon_button(
                                format!("mock-history-replay-{}", row.id),
                                IconName::RefreshCw,
                                "重放：把这条的种子与语言填回当前表 / 同名场景（列配置不动）",
                            )
                            .on_click(move |_, _window, app| {
                                let replay_entity = replay_entity.clone();
                                let replay_id = replay_id.clone();
                                replay_entity.update(app, |panel, cx| {
                                    panel.replay_history(&replay_id, cx);
                                });
                            }),
                        )
                        .child(
                            danger_icon_button(
                                format!("mock-history-delete-{}", row.id),
                                IconName::Delete,
                                "删除这条记录（不影响已经生成的数据）",
                                &theme,
                            )
                            .on_click(move |_, _window, app| {
                                let delete_entity = delete_entity.clone();
                                let delete_id = delete_id.clone();
                                delete_entity.update(app, |panel, cx| {
                                    panel.delete_history(delete_id, cx);
                                });
                            }),
                        ),
                );
            }
            body = body.child(list);
        }
        body
    }
}

/// 一行历史要显示的东西（渲染前算好，避免在 `child` 闭包里再读面板）。
struct HistoryRow {
    id: String,
    /// 单表运行显示表名；场景运行显示 `场景：<名>`
    name: String,
    /// `1,000 行 · 320 ms · 12-22 18:30`，失败时是 `失败 · 原因`
    note: String,
}

impl HistoryRow {
    fn of(run: &MockRunLog) -> Self {
        let name = match (&run.scene_name, &run.table_name) {
            (Some(scene), _) => format!("场景：{scene}"),
            (None, Some(table)) if !table.trim().is_empty() => table.clone(),
            _ => tr("（未命名表）").to_string(),
        };
        let note = match run.status.as_str() {
            "success" => {
                let rows = run.generated_rows.unwrap_or(run.row_count);
                let mut note = format!("{} 行", with_thousands(rows.max(0) as u64));
                if let Some(ms) = run.elapsed_ms {
                    note.push_str(&format!(" · {ms} ms"));
                }
                if let Some(at) = run.created_at.as_deref() {
                    note.push_str(&format!(" · {}", crate::history::time_label(at)));
                }
                note
            }
            _ => {
                let reason = run
                    .error_message
                    .clone()
                    .unwrap_or_else(|| tr("失败").to_string());
                format!("失败 · {reason}")
            }
        };
        Self {
            id: run.id.clone(),
            name,
            note,
        }
    }
}
