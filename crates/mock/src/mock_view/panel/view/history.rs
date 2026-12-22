//! 右栏第四区：历史——最近的生成运行（定高、可滚、可折叠）。
//!
//! 一条历史 = 一次生成运行（表名 · 行数 · 耗时 · 时间），行尾两件事：重放 / 删除。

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
        let count = self.history.len();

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
            let rows: Vec<(String, String, i32, Option<i32>, Option<String>)> = self
                .history
                .iter()
                .map(|task| {
                    (
                        task.id.clone(),
                        task.table_name.clone(),
                        task.generated_rows.or(Some(task.row_count)).unwrap_or(0),
                        task.generation_time_ms,
                        task.created_at.clone(),
                    )
                })
                .collect();

            let mut list = div().v_flex().gap_1().w_full();
            for (id, name, rows, ms, at) in rows {
                let replay_entity = entity.clone();
                let delete_entity = entity.clone();
                let replay_id = id.clone();
                let delete_id = id.clone();                let when = at
                    .as_deref()
                    .and_then(|text| text.split(' ').nth(1))
                    .map(|time| time.chars().take(5).collect::<String>())
                    .unwrap_or_default();
                let mut note = format!("{} 行", with_thousands(u64::from(rows.max(0) as u32)));
                if let Some(ms) = ms {
                    note.push_str(&format!(" · {} ms", ms));
                }
                if !when.is_empty() {
                    note.push_str(&format!(" · {when}"));
                }
                list = list.child(
                    row_card(&theme)
                        .id(format!("mock-history-row-{id}"))
                        .h_flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_xs()
                                .text_ellipsis()
                                .child(name),
                        )
                        .child(card_note(&theme, note))
                        .child(
                            icon_button(
                                format!("mock-history-replay-{id}"),
                                IconName::RefreshCw,
                                "重放：把这条的表结构装回工作集（撞名会追加序号）",
                            )
                            .on_click(move |_, _window, app| {
                                let replay_entity = replay_entity.clone();
                                let replay_id = replay_id.clone();
                                replay_entity.update(app, |panel, cx| {
                                    panel.replay_history(replay_id, cx);
                                });
                            }),
                        )
                        .child(
                            danger_icon_button(
                                format!("mock-history-delete-{id}"),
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
