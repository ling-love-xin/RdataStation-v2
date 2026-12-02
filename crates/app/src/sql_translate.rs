// 责任: 宿主侧的方言转译预览窗——选目标方言 → 只读预览（未转译段标红）→ 确认后整篇替换。
//
// 边界：
//   - 转译在 `editor-services`（`sql::translate`），预览渲染在 `editor-ui`（`chrome::translate_panel`），
//     本文件只做"算 + 开窗 + 两个按钮"的装配；
//   - 命令出口（sink）发生在 `EditorView::handle` 的实体更新里，那里再 `view.update` 会重入借用；
//     `window.open_dialog` 不借实体，所以预览窗由宿主直接开（与刀 7 的两个静态分析窗同口径）；
//   - 写回落在 `EditorView::replace_text_keeping_undo`（内核 `replace_all`）：用户一次 `Ctrl+Z`
//     退回原状，不是两次撤销。

use editor_model::translate_panel::TranslatePanelState;
use editor_services::sql::translate::{target_dialects, translate_panel};
use editor_ui::panel::EditorView;
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::radio::{Radio, RadioGroup};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _};
use gpui_kit::*;
use rds_sql::SqlDialect;

/// 打开「方言转译」预览窗
///
/// `source` 是文档当前的解析方言；`target` 为空时默认取目录里第一个非源方言的目标
/// （用户没选过也可以用——按钮点开就该有东西看，而不是先逼人选）。
pub fn open_translate(
    window: &mut Window,
    cx: &mut App,
    editor: Entity<EditorView>,
    sql: String,
    source: SqlDialect,
    target: Option<SqlDialect>,
) {
    let target = match target {
        Some(target) => target,
        None => match target_dialects(source).first().copied() {
            Some(first) => first,
            None => return,
        },
    };
    let preview = translate_panel(&sql, source, target);
    let entity = cx.new(|_cx| TranslateDialog {
        editor,
        source,
        target,
        sql,
        preview,
    });
    window.open_dialog(cx, move |dialog, _window, _cx| {
        dialog.title("方言转译").child(entity.clone())
    });
}

/// 预览窗状态（目标方言 + 当前预览；切换目标就重算一次）
struct TranslateDialog {
    editor: Entity<EditorView>,
    source: SqlDialect,
    target: SqlDialect,
    sql: String,
    preview: TranslatePanelState,
}

impl Render for TranslateDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().colors.muted_foreground;
        let targets = target_dialects(self.source);
        let selected = targets.iter().position(|candidate| *candidate == self.target);

        // 切换目标：重算预览并通知本实体重画（对话框只是壳，内容订阅这里）
        let this = cx.entity();
        let candidates = targets.clone();
        let mut group = RadioGroup::vertical("sql-translate-targets")
            .selected_index(selected)
            .on_change(move |index, _, cx| {
                let picked = candidates.get(*index).copied();
                let Some(picked) = picked else { return };
                this.update(cx, |dialog, cx| {
                    if dialog.target == picked {
                        return;
                    }
                    dialog.target = picked;
                    dialog.preview = translate_panel(&dialog.sql, dialog.source, picked);
                    cx.notify();
                });
            });
        for candidate in &targets {
            group = group.child(Radio::new(candidate.label()).label(candidate.label()));
        }

        let cancel = Button::new("sql-translate-cancel")
            .with_variant(ButtonVariant::Ghost)
            .small()
            .label("取消")
            .on_click(|_, window, cx| window.close_dialog(cx));

        let apply = Button::new("sql-translate-apply")
            .with_variant(ButtonVariant::Primary)
            .small()
            .disabled(!self.preview.can_apply())
            .label("替换正文")
            .on_click({
                let editor = self.editor.clone();
                let text = self.preview.text();
                move |_, window, cx| {
                    // 先关窗再写回：写回会触发面板重绘，弹窗持着旧文本没有意义
                    window.close_dialog(cx);
                    let text = text.clone();
                    editor.update(cx, |view, view_cx| {
                        // 只读挡在 `replace_text_keeping_undo` 里（谓词只是第一道）
                        view.replace_text_keeping_undo(text, window, view_cx);
                    });
                }
            });

        div()
            .v_flex()
            .w_full()
            .min_w(rems(32.0))
            .gap_2()
            .child(
                div().text_xs().text_color(muted).child(SharedString::from(
                    format!("源方言 {}", self.source.label()),
                )),
            )
            .child(
                div()
                    .max_h(rems(9.0))
                    .overflow_y_scrollbar()
                    .child(group),
            )
            .child(
                // selector 挂在外层：`overflow_y_scrollbar` 会把内层元素的 id 改写成
                // `(caller, "content")`，挂里面就查不到了
                div()
                    .debug_selector(|| "sql-translate-body".to_string())
                    .child(
                        div()
                            .max_h(rems(20.0))
                            .overflow_y_scrollbar()
                            .child(editor_ui::chrome::translate_panel::preview(
                                &self.preview,
                                cx,
                            )),
                    ),
            )
            .child(div().h_flex().w_full().justify_end().gap_2().child(cancel).child(apply))
    }
}
