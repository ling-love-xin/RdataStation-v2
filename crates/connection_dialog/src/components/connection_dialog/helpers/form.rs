use super::*;
use gpui_kit::component::form::{Field, Form};

/// 对话框表单容器：`Form::horizontal` + 单列网格。
///
/// 取代手拼的行原语（旧 `form_row` + `hint_line`）：标签列宽、标签与控件的间距、
/// 行与行之间的垂直节奏全部由组件网格给出，不再由每个调用点各算一遍
/// （同一份表单曾出现 4.25rem / 5.75rem / 12rem 三套标签列口径）。
///
/// - `Size::Small` → 行间距 6px（与 `GAP_SM` 同值）、标签与控件间距 4px；
/// - 标签列宽走 `DIALOG_LABEL_COLUMN_WIDTH × 主题字号`：`label_width` 只收 `Pixels`，
///   不能直接吃 rem 常量，按主题字号现算（同 `property_panel` 的既有做法）；
/// - 标签样式在 [`form_field`] 里用 `label_fn` 覆写：组件默认是 `text_sm + font_medium +
///   foreground`，与本对话框口径（`text_xs` + `muted_foreground`）不同。
pub(crate) fn dialog_form(theme: &Theme) -> Form {
    Form::horizontal()
        .with_size(Size::Small)
        .label_width(theme.font_size * crate::ui::DIALOG_LABEL_COLUMN_WIDTH)
        .columns(1)
}

/// 表单字段：标签列（`text_xs` / muted）+ 控件列。
///
/// `label_fn` 的闭包是 `Fn`（`Field` 内部按 `Rc` 存储、可多次调用），标签文案因此
/// 共享一份 `Rc` 再进闭包。
pub(crate) fn form_field(
    theme: &Theme,
    label: impl Into<SharedString>,
    control: impl IntoElement,
) -> Field {
    let text = Rc::new(label.into());
    let muted = theme.colors.muted_foreground;
    Field::new()
        .items_center()
        .label_fn(move |_, _| {
            div()
                .text_xs()
                .text_ellipsis()
                .text_color(muted)
                .child(text.to_string())
        })
        .child(control)
}

/// 说明行：缩进对齐控件列（`Field` 不设标签时的默认缩进）+ `text_xs` muted。
///
/// 对应旧 `hint_line`（靠 `pl(LABEL_COL_W + GAP_SM)` 手算缩进，列宽一变就错位）。
pub(crate) fn form_hint(theme: &Theme, text: impl Into<SharedString>) -> Field {
    let text = text.into();
    let muted = theme.colors.muted_foreground;
    Field::new().child(div().text_xs().text_color(muted).child(text.to_string()))
}

/// 通栏说明：贴左不缩进的自定义块（图标 + 小字这类原本就不对齐控件列的说明）。
pub(crate) fn form_note(note: impl IntoElement) -> Field {
    Field::new().label_indent(false).child(note)
}
