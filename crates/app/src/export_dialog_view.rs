// 责任: 导出参数弹窗（K5d-2：先只对 CSV 开放）。
//
// 边界：
//   - 参数规则（依赖禁用 / 校验 / 预览 / 四档草稿）在 `result_panel::export::ExportDialog`，
//     这里只把草稿接到控件上，不重复判断；
//   - 路径不在这里选：确认后交回宿主，由 `EditorResultHost::export_result` 走既有的
//     保存对话框（`ExportPathPort`）。目录形态（分区 / 多文件）要另一个端口，登记在 K5d-3；
//   - 只对 CSV 弹窗：CSV 是默认档、参数最全；Parquet / JSON / XLSX 仍按默认参数直接导出，
//     等同一框架铺开（K5d-2b），半成品页签不摆出来。
//
// 为什么输入框实时回写：底部要显示「将执行的语句」，逐字跟着改才有用；回写走
// `InputEvent::Change`（用户敲键才发，程序化 `set_value` 不发，正好不自我循环）。

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, Theme, WindowExt as _};
use gpui_kit::*;

use result_panel::export::{ExportDialog, ExportFormat, ExportSettings, TextCompression};

/// 确认后交回宿主的动作（取走即执行一次）
pub type ConfirmHandler = Box<dyn FnOnce(ExportSettings, &mut Window, &mut App)>;

/// 文本类参数的标识（布尔 / 枚举控件直接改草稿，不走这张表）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FieldId {
    Delimiter,
    Quote,
    Escape,
    NullString,
    DateFormat,
    TimestampFormat,
    NewLine,
    Prefix,
    Suffix,
}

/// 导出参数弹窗的视图
pub struct ExportDialogView {
    dialog: ExportDialog,
    /// 文本参数的输入状态（顺序即渲染顺序，与 `FieldId` 一一对应）
    inputs: Vec<(FieldId, Entity<InputState>)>,
    /// 确认动作：`take` 之后为空，避免同一份草稿被执行两次
    on_confirm: Option<ConfirmHandler>,
    /// 参数不合法时的内联提示（不是通知：它指向弹窗里某个字段）
    error: Option<String>,
    /// 输入订阅：`Subscription` 一 drop 就断，必须随视图持有
    _subs: Vec<Subscription>,
}

impl ExportDialogView {
    /// 打开 CSV 参数弹窗
    pub fn open_csv(
        on_confirm: ConfirmHandler,
        window: &mut Window,
        cx: &mut App,
    ) {
        let dialog = ExportDialog::new(ExportFormat::Csv);
        let inputs = build_inputs(&dialog, window, cx);
        let view = cx.new(|_cx| Self {
            dialog,
            inputs,
            on_confirm: Some(on_confirm),
            error: None,
            _subs: Vec::new(),
        });
        view.update(cx, |view, cx| view.wire(window, cx));
        window.open_dialog(cx, move |dialog, _window, _cx| {
            let body = view.clone();
            let reset = view.clone();
            let confirm = view.clone();
            let footer = DialogFooter::new()
                .child(
                    Button::new("export-reset")
                        .with_variant(ButtonVariant::Ghost)
                        .small()
                        .label("恢复默认")
                        .on_click(move |_, window, cx| {
                            reset.update(cx, |view, cx| view.reset_inputs(window, cx));
                        }),
                )
                .child(
                    Button::new("export-cancel")
                        .with_variant(ButtonVariant::Ghost)
                        .small()
                        .label("取消")
                        .on_click(|_, window, cx| window.close_dialog(cx)),
                )
                .child(
                    Button::new("export-confirm")
                        .with_variant(ButtonVariant::Primary)
                        .small()
                        .label("导出")
                        .on_click(move |_, window, cx| {
                            let taken = confirm.update(cx, |view, cx| view.take_confirm(cx));
                            let Some((settings, on_confirm)) = taken else {
                                // 校验没过：视图已经写了内联提示并重绘
                                return;
                            };
                            window.close_dialog(cx);
                            on_confirm(settings, window, cx);
                        }),
                );
            dialog.title("导出 CSV 参数").child(body).footer(footer)
        });
    }

    /// 订阅每个输入框：用户敲键 → 写回草稿 → 重绘（预览随之更新）
    fn wire(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for (id, input) in &self.inputs {
            let id = *id;
            let subscription = cx.subscribe_in(
                input,
                window,
                move |this: &mut Self, input, event: &InputEvent, _window, cx| {
                    if !matches!(event, InputEvent::Change) {
                        return;
                    }
                    let text = input.read(cx).value().to_string();
                    this.write_field(id, text);
                    cx.notify();
                },
            );
            self._subs.push(subscription);
        }
    }

    /// 单个字段写回草稿（`Option` 字段空串 = 不传该参数）
    fn write_field(&mut self, id: FieldId, text: String) {
        let csv = self.dialog.csv_mut();
        match id {
            FieldId::Delimiter => csv.delimiter = text,
            FieldId::Quote => csv.quote = text,
            FieldId::Escape => csv.escape = text,
            FieldId::NullString => csv.null_string = text,
            FieldId::DateFormat => csv.date_format = some_if_present(text),
            FieldId::TimestampFormat => csv.timestamp_format = some_if_present(text),
            FieldId::NewLine => csv.new_line = some_if_present(text),
            FieldId::Prefix => csv.prefix = some_if_present(text),
            FieldId::Suffix => csv.suffix = some_if_present(text),
        }
    }

    /// 字段的当前值（回填输入框用）
    fn field_value(&self, id: FieldId) -> String {
        let csv = self.dialog.csv();
        match id {
            FieldId::Delimiter => csv.delimiter.clone(),
            FieldId::Quote => csv.quote.clone(),
            FieldId::Escape => csv.escape.clone(),
            FieldId::NullString => csv.null_string.clone(),
            FieldId::DateFormat => csv.date_format.clone().unwrap_or_default(),
            FieldId::TimestampFormat => csv.timestamp_format.clone().unwrap_or_default(),
            FieldId::NewLine => csv.new_line.clone().unwrap_or_default(),
            FieldId::Prefix => csv.prefix.clone().unwrap_or_default(),
            FieldId::Suffix => csv.suffix.clone().unwrap_or_default(),
        }
    }

    /// 把输入框里的现值整体收一遍
    ///
    /// 订阅已经在敲键时写回，这里是确认前的兜底：程序化写入（如恢复默认）不发 `Change`，
    /// 万一某条路径漏了订阅，也不会拿旧值去导出。
    fn collect_all(&mut self, cx: &App) {
        let values: Vec<(FieldId, String)> = self
            .inputs
            .iter()
            .map(|(id, input)| (*id, input.read(cx).value().to_string()))
            .collect();
        for (id, text) in values {
            self.write_field(id, text);
        }
    }

    /// 确认：收回输入 → 校验参数 → 取走执行动作
    ///
    /// 返回 `None` = 校验没过（内联提示已写好、已重绘）。
    fn take_confirm(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<(ExportSettings, ConfirmHandler)> {
        self.collect_all(cx);
        if let Err(error) = self.dialog.validate_options() {
            self.error = Some(error.message());
            cx.notify();
            return None;
        }
        self.error = None;
        let settings = self.dialog.settings();
        let on_confirm = self.on_confirm.take()?;
        Some((settings, on_confirm))
    }

    /// 恢复默认：草稿回默认值，输入框同步回填（程序化写不发 `Change`，所以手动同步）
    fn reset_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dialog.reset_current();
        for (id, input) in &self.inputs {
            let value = self.field_value(*id);
            input.update(cx, |state, cx| state.set_value(value, window, cx));
        }
        self.error = None;
        cx.notify();
    }

    /// 一行「标签 + 控件」
    fn row(
        label: &'static str,
        control: impl IntoElement,
        theme: &Theme,
    ) -> impl IntoElement {
        div()
            .h_flex()
            .gap_2()
            .items_start()
            .child(
                div()
                    .w(rems(7.))
                    .flex_none()
                    .text_xs()
                    .text_color(theme.colors.muted_foreground)
                    .child(label),
            )
            .child(div().flex_1().min_w_0().child(control))
    }

    /// 取某个字段的输入框
    fn input_of(&self, id: FieldId) -> &Entity<InputState> {
        self.inputs
            .iter()
            .find(|(field, _)| *field == id)
            .map(|(_, input)| input)
            .expect("每个文本字段都有输入框")
    }
}

/// 空串 → `None`（这些参数「不写」与「写空串」是两件事）
fn some_if_present(text: String) -> Option<String> {
    (!text.is_empty()).then_some(text)
}

/// 建好全部文本输入框（初值就是草稿里的当前值）
fn build_inputs(
    dialog: &ExportDialog,
    window: &mut Window,
    cx: &mut App,
) -> Vec<(FieldId, Entity<InputState>)> {
    let csv = dialog.csv();
    let specs: [(FieldId, String, &'static str); 9] = [
        (FieldId::Delimiter, csv.delimiter.clone(), "如 , 或 ;"),
        (FieldId::Quote, csv.quote.clone(), "如 \""),
        (FieldId::Escape, csv.escape.clone(), "如 \""),
        (FieldId::NullString, csv.null_string.clone(), "空 = NULL 写裸空字段"),
        (FieldId::DateFormat, csv.date_format.clone().unwrap_or_default(), "%Y-%m-%d"),
        (
            FieldId::TimestampFormat,
            csv.timestamp_format.clone().unwrap_or_default(),
            "%Y-%m-%d %H:%M:%S",
        ),
        (
            FieldId::NewLine,
            csv.new_line.clone().unwrap_or_default(),
            "如 \\x1e（默认 \\n）",
        ),
        (
            FieldId::Prefix,
            csv.prefix.clone().unwrap_or_default(),
            "需与尾缀成对、且无表头",
        ),
        (
            FieldId::Suffix,
            csv.suffix.clone().unwrap_or_default(),
            "需与首缀成对、且无表头",
        ),
    ];
    specs
        .into_iter()
        .map(|(id, value, placeholder)| {
            let input = cx.new(|cx| {
                let mut state = InputState::new(window, cx).placeholder(placeholder);
                state.set_value(value.clone(), window, cx);
                state
            });
            (id, input)
        })
        .collect()
}

impl Render for ExportDialogView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let csv = self.dialog.csv().clone();
        let preview = self.dialog.preview("结果集");
        let prefix_enabled = self.dialog.csv_prefix_enabled();

        // —— 常规：最常改的五项 ——
        let header_toggle = Checkbox::new("export-header")
            .label("写表头行")
            .checked(csv.header)
            .on_click({
                let view = cx.entity();
                move |checked: &bool, _window, cx| {
                    let checked = *checked;
                    view.update(cx, |view, cx| {
                        view.dialog.csv_mut().header = checked;
                        cx.notify();
                    });
                }
            });

        // 压缩三档：值少，用分段按钮比下拉省一次点开
        let compression = div().h_flex().gap_1().children(
            [
                (TextCompression::None, "不压缩"),
                (TextCompression::Gzip, "gzip"),
                (TextCompression::Zstd, "zstd"),
            ]
            .into_iter()
            .map(|(value, label)| {
                Button::new(SharedString::from(format!(
                    "export-compression-{}",
                    value.as_sql()
                )))
                .with_variant(if csv.compression == value {
                    ButtonVariant::Primary
                } else {
                    ButtonVariant::Ghost
                })
                .small()
                .label(label)
                .on_click({
                    let view = cx.entity();
                    move |_, _window, cx| {
                        view.update(cx, |view, cx| {
                            view.dialog.csv_mut().compression = value;
                            cx.notify();
                        });
                    }
                })
            }),
        );

        let normal = div()
            .v_flex()
            .gap_2()
            .child(Self::row(
                "分隔符",
                Input::new(self.input_of(FieldId::Delimiter)),
                theme,
            ))
            .child(Self::row("表头", header_toggle, theme))
            .child(Self::row(
                "引号",
                Input::new(self.input_of(FieldId::Quote)),
                theme,
            ))
            .child(Self::row(
                "NULL 文本",
                Input::new(self.input_of(FieldId::NullString)),
                theme,
            ))
            .child(Self::row("压缩", compression, theme));

        // —— 更多：长尾，但一个都不删 ——
        let more = div()
            .v_flex()
            .gap_2()
            .child(Self::row(
                "转义符",
                Input::new(self.input_of(FieldId::Escape)),
                theme,
            ))
            .child(Self::row(
                "日期格式",
                Input::new(self.input_of(FieldId::DateFormat)),
                theme,
            ))
            .child(Self::row(
                "时间戳格式",
                Input::new(self.input_of(FieldId::TimestampFormat)),
                theme,
            ))
            .child(Self::row(
                "行分隔符",
                Input::new(self.input_of(FieldId::NewLine)),
                theme,
            ))
            .child(Self::row(
                "首缀",
                Input::new(self.input_of(FieldId::Prefix)).disabled(!prefix_enabled),
                theme,
            ))
            .child(Self::row(
                "尾缀",
                Input::new(self.input_of(FieldId::Suffix)).disabled(!prefix_enabled),
                theme,
            ));

        let more_section = div().v_flex().gap_2().child(
            Button::new("export-more")
                .with_variant(ButtonVariant::Ghost)
                .small()
                .label(if self.dialog.show_more() {
                    "收起更多参数"
                } else {
                    "更多参数"
                })
                .on_click({
                    let view = cx.entity();
                    move |_, _window, cx| {
                        view.update(cx, |view, cx| {
                            let open = !view.dialog.show_more();
                            view.dialog.set_show_more(open);
                            cx.notify();
                        });
                    }
                }),
        );
        let more_section = if self.dialog.show_more() {
            more_section.child(more)
        } else {
            more_section
        };

        let hint = if prefix_enabled {
            "首缀 / 尾缀只在无表头时生效（DuckDB 要求）"
        } else {
            "关掉表头后可给首缀 / 尾缀"
        };

        let preview_block = div().v_flex().gap_1().child(
            div()
                .p_2()
                .rounded_md()
                .bg(theme.colors.list)
                .text_xs()
                .font_family(theme.mono_font_family.clone())
                .text_color(theme.colors.muted_foreground)
                .child(SharedString::from(preview)),
        );

        let error_block = self.error.as_ref().map(|error| {
            div()
                .text_xs()
                .text_color(theme.colors.danger)
                .child(SharedString::from(error.clone()))
        });

        div()
            .v_flex()
            .gap_3()
            .p_4()
            .child(normal)
            .child(more_section)
            .child(
                div()
                    .text_xs()
                    .text_color(theme.colors.muted_foreground)
                    .child(hint),
            )
            .children(error_block)
            .child(preview_block)
    }
}
