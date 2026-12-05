// 责任: 导出参数弹窗（K5d-2b：CSV / Parquet / JSON / XLSX 四档页签）。
//
// 边界：
//   - 参数规则（依赖禁用 / 校验 / 预览 / 四档草稿）在 `result_panel::export::ExportDialog`，
//     这里只把草稿接到控件上，不重复判断；
//   - 路径不在这里选：确认后交回宿主，由 `EditorResultHost::export_result` 走既有的
//     保存对话框（`ExportPathPort`）。目录形态（分区 / 多文件）要另一个端口，登记在 K5d-3；
//   - 四档的输入框在开窗时一次建好（切页签只换「渲染哪一组」），草稿各存一份，
//     用户在 JSON 页改的值切到 CSV 再回来仍在。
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

use result_panel::export::{
    CollisionPolicy, DIALOG_FORMATS, ExportDialog, ExportFormat, ExportSettings, ParquetCompression,
    ParquetVersion, TextCompression, UtcAdjust, format_keyword,
};

/// 确认后交回宿主的动作（取走即执行一次）
pub type ConfirmHandler = Box<dyn FnOnce(ExportSettings, &mut Window, &mut App)>;

/// 文本类参数的标识（布尔 / 枚举控件直接改草稿，不走这张表）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FieldId {
    // CSV
    CsvDelimiter,
    CsvQuote,
    CsvEscape,
    CsvNullString,
    CsvDateFormat,
    CsvTimestampFormat,
    CsvNewLine,
    CsvPrefix,
    CsvSuffix,
    // JSON
    JsonDateFormat,
    JsonTimestampFormat,
    // Parquet
    ParquetLevel,
    ParquetRowGroupBytes,
    ParquetRowGroupRows,
    ParquetRowGroupsPerFile,
    ParquetDataPageSize,
    ParquetDictionarySize,
    ParquetFieldIds,
    ParquetKvMetadata,
    ParquetBloomRatio,
    // 输出形态（四档共用）
    CommonFileSize,
    CommonFilenamePattern,
    CommonPartitionPath,
    CommonOrderBy,
    CommonFileExtension,
}

/// 文本压缩按钮往哪一档草稿写
#[derive(Debug, Clone, Copy)]
enum CompressionTarget {
    Csv,
    Json,
}

impl CompressionTarget {
    /// 按钮 id 前缀（同屏两份分段按钮不能撞 id）
    fn key(self) -> &'static str {
        match self {
            Self::Csv => "csv",
            Self::Json => "json",
        }
    }
}

/// 导出参数弹窗的视图
pub struct ExportDialogView {
    dialog: ExportDialog,
    /// 结果集表头：分区列的候选项（`PARTITION_BY` 只能写真实列名）
    columns: Vec<String>,
    /// 文本参数的输入状态（四档全建，渲染只用当前格式那一组）
    inputs: Vec<(FieldId, Entity<InputState>)>,
    /// 确认动作：`take` 之后为空，避免同一份草稿被执行两次
    on_confirm: Option<ConfirmHandler>,
    /// 参数不合法时的内联提示（不是通知：它指向弹窗里某个字段）
    error: Option<String>,
    /// 输入订阅：`Subscription` 一 drop 就断，必须随视图持有
    _subs: Vec<Subscription>,
}

impl ExportDialogView {
    /// 打开参数弹窗（`format` 不在 [`DIALOG_FORMATS`] 时由规则层退回 CSV）
    ///
    /// `columns` 是结果集表头，只用来给「分区列」出候选按钮；空表头也能开窗（手填路径即可）。
    pub fn open(
        format: ExportFormat,
        columns: Vec<String>,
        on_confirm: ConfirmHandler,
        window: &mut Window,
        cx: &mut App,
    ) {
        let dialog = ExportDialog::new(format);
        let inputs = build_inputs(&dialog, window, cx);
        let view = cx.new(|_cx| Self {
            dialog,
            columns,
            inputs,
            on_confirm: Some(on_confirm),
            error: None,
            _subs: Vec::new(),
        });
        view.update(cx, |view, cx| view.wire(window, cx));
        window.open_dialog(cx, move |dialog, _window, cx| {
            let title = format!("导出 {} 参数", view.read(cx).dialog.format().label());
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
            dialog.title(title).child(body).footer(footer)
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
        match id {
            FieldId::CsvDelimiter => self.dialog.csv_mut().delimiter = text,
            FieldId::CsvQuote => self.dialog.csv_mut().quote = text,
            FieldId::CsvEscape => self.dialog.csv_mut().escape = text,
            FieldId::CsvNullString => self.dialog.csv_mut().null_string = text,
            FieldId::CsvDateFormat => self.dialog.csv_mut().date_format = some_if_present(text),
            FieldId::CsvTimestampFormat => {
                self.dialog.csv_mut().timestamp_format = some_if_present(text)
            }
            FieldId::CsvNewLine => self.dialog.csv_mut().new_line = some_if_present(text),
            FieldId::CsvPrefix => self.dialog.csv_mut().prefix = some_if_present(text),
            FieldId::CsvSuffix => self.dialog.csv_mut().suffix = some_if_present(text),
            FieldId::JsonDateFormat => self.dialog.json_mut().date_format = some_if_present(text),
            FieldId::JsonTimestampFormat => {
                self.dialog.json_mut().timestamp_format = some_if_present(text)
            }
            FieldId::ParquetLevel => {
                self.dialog.parquet_mut().compression_level = text.trim().parse::<u8>().ok()
            }
            FieldId::ParquetRowGroupBytes => {
                self.dialog.parquet_mut().row_group_size_bytes = some_if_present(text)
            }
            FieldId::ParquetRowGroupRows => {
                self.dialog.parquet_mut().row_group_size = text.trim().parse::<u64>().ok()
            }
            FieldId::ParquetRowGroupsPerFile => {
                self.dialog.parquet_mut().row_groups_per_file = text.trim().parse::<u64>().ok()
            }
            FieldId::ParquetDataPageSize => {
                self.dialog.parquet_mut().data_page_size_limit = text.trim().parse::<u64>().ok()
            }
            FieldId::ParquetDictionarySize => {
                self.dialog.parquet_mut().dictionary_size_limit = text.trim().parse::<u64>().ok()
            }
            // 这两个是表达式级参数（`{i: 42}` / `{'k': 'v'}`），原样拼进选项表，不做二次解析
            FieldId::ParquetFieldIds => {
                self.dialog.parquet_mut().field_ids = some_if_present(text)
            }
            FieldId::ParquetKvMetadata => {
                self.dialog.parquet_mut().kv_metadata = some_if_present(text)
            }
            FieldId::ParquetBloomRatio => {
                self.dialog.parquet_mut().bloom_filter_false_positive_ratio =
                    text.trim().parse::<f64>().ok()
            }
            FieldId::CommonFileSize => {
                self.dialog.common_mut().file_size_bytes = some_if_present(text)
            }
            FieldId::CommonFilenamePattern => {
                self.dialog.common_mut().filename_pattern = some_if_present(text)
            }
            FieldId::CommonPartitionPath => {
                self.dialog.common_mut().partition_path = some_if_present(text)
            }
            FieldId::CommonOrderBy => self.dialog.common_mut().order_by = some_if_present(text),
            FieldId::CommonFileExtension => {
                self.dialog.common_mut().file_extension = some_if_present(text)
            }
        }
    }

    /// 字段的当前值（回填输入框用）
    fn field_value(&self, id: FieldId) -> String {
        match id {
            FieldId::CsvDelimiter => self.dialog.csv().delimiter.clone(),
            FieldId::CsvQuote => self.dialog.csv().quote.clone(),
            FieldId::CsvEscape => self.dialog.csv().escape.clone(),
            FieldId::CsvNullString => self.dialog.csv().null_string.clone(),
            FieldId::CsvDateFormat => self.dialog.csv().date_format.clone().unwrap_or_default(),
            FieldId::CsvTimestampFormat => self
                .dialog
                .csv()
                .timestamp_format
                .clone()
                .unwrap_or_default(),
            FieldId::CsvNewLine => self.dialog.csv().new_line.clone().unwrap_or_default(),
            FieldId::CsvPrefix => self.dialog.csv().prefix.clone().unwrap_or_default(),
            FieldId::CsvSuffix => self.dialog.csv().suffix.clone().unwrap_or_default(),
            FieldId::JsonDateFormat => self.dialog.json().date_format.clone().unwrap_or_default(),
            FieldId::JsonTimestampFormat => self
                .dialog
                .json()
                .timestamp_format
                .clone()
                .unwrap_or_default(),
            FieldId::ParquetLevel => self
                .dialog
                .parquet()
                .compression_level
                .map(|level| level.to_string())
                .unwrap_or_default(),
            FieldId::ParquetRowGroupBytes => self
                .dialog
                .parquet()
                .row_group_size_bytes
                .clone()
                .unwrap_or_default(),
            FieldId::ParquetRowGroupRows => self
                .dialog
                .parquet()
                .row_group_size
                .map(|value| value.to_string())
                .unwrap_or_default(),
            FieldId::ParquetRowGroupsPerFile => self
                .dialog
                .parquet()
                .row_groups_per_file
                .map(|value| value.to_string())
                .unwrap_or_default(),
            FieldId::ParquetDataPageSize => self
                .dialog
                .parquet()
                .data_page_size_limit
                .map(|value| value.to_string())
                .unwrap_or_default(),
            FieldId::ParquetDictionarySize => self
                .dialog
                .parquet()
                .dictionary_size_limit
                .map(|value| value.to_string())
                .unwrap_or_default(),
            FieldId::ParquetFieldIds => self
                .dialog
                .parquet()
                .field_ids
                .clone()
                .unwrap_or_default(),
            FieldId::ParquetKvMetadata => self
                .dialog
                .parquet()
                .kv_metadata
                .clone()
                .unwrap_or_default(),
            FieldId::ParquetBloomRatio => self
                .dialog
                .parquet()
                .bloom_filter_false_positive_ratio
                .map(|ratio| ratio.to_string())
                .unwrap_or_default(),
            FieldId::CommonFileSize => self
                .dialog
                .common()
                .file_size_bytes
                .clone()
                .unwrap_or_default(),
            FieldId::CommonFilenamePattern => self
                .dialog
                .common()
                .filename_pattern
                .clone()
                .unwrap_or_default(),
            FieldId::CommonPartitionPath => self
                .dialog
                .common()
                .partition_path
                .clone()
                .unwrap_or_default(),
            FieldId::CommonOrderBy => {
                self.dialog.common().order_by.clone().unwrap_or_default()
            }
            FieldId::CommonFileExtension => self
                .dialog
                .common()
                .file_extension
                .clone()
                .unwrap_or_default(),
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

    /// 恢复默认：当前档草稿回默认值，对应输入框同步回填（程序化写不发 `Change`）
    fn reset_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dialog.reset_current();
        for (id, input) in &self.inputs {
            let value = self.field_value(*id);
            input.update(cx, |state, cx| state.set_value(value, window, cx));
        }
        self.error = None;
        cx.notify();
    }

    /// 切页签：只换「渲染哪一组」，四档草稿与输入框都留着
    fn switch_format(&mut self, format: ExportFormat, cx: &mut Context<Self>) {
        if self.dialog.set_format(format) {
            self.error = None;
            cx.notify();
        }
    }

    /// 一行「标签 + 控件」
    fn row(label: &'static str, control: impl IntoElement, theme: &Theme) -> impl IntoElement {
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

    /// 格式页签
    fn tabs(&self, cx: &mut Context<Self>) -> AnyElement {
        let current = self.dialog.format();
        div()
            .h_flex()
            .gap_1()
            .children(DIALOG_FORMATS.into_iter().map(|format| {
                Button::new(SharedString::from(format!(
                    "export-tab-{}",
                    format_keyword(format)
                )))
                .with_variant(if format == current {
                    ButtonVariant::Primary
                } else {
                    ButtonVariant::Ghost
                })
                .small()
                .label(format.label())
                .on_click({
                    let view = cx.entity();
                    move |_, _window, cx| {
                        view.update(cx, |view, cx| view.switch_format(format, cx));
                    }
                })
            }))
            .into_any_element()
    }

    /// 「更多参数」开关（四档共用，展开状态存在规则层，切页签不丢）
    fn more_button(&self, cx: &mut Context<Self>) -> AnyElement {
        let open = self.dialog.show_more();
        Button::new("export-more")
            .with_variant(ButtonVariant::Ghost)
            .small()
            .label(if open { "收起更多参数" } else { "更多参数" })
            .on_click({
                let view = cx.entity();
                move |_, _window, cx| {
                    view.update(cx, |view, cx| {
                        view.dialog.set_show_more(!open);
                        cx.notify();
                    });
                }
            })
            .into_any_element()
    }

    /// 文本压缩三档：值少，用分段按钮比下拉省一次点开
    fn text_compression(
        target: CompressionTarget,
        current: TextCompression,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div().h_flex().gap_1().children(
            [TextCompression::None, TextCompression::Gzip, TextCompression::Zstd]
                .into_iter()
                .map(|value| {
                    let view = cx.entity();
                    Button::new(SharedString::from(format!(
                        "export-compression-{}-{}",
                        target.key(),
                        value.as_sql()
                    )))
                    .with_variant(if current == value {
                        ButtonVariant::Primary
                    } else {
                        ButtonVariant::Ghost
                    })
                    .small()
                    .label(value.label())
                    .on_click(move |_, _window, cx| {
                        view.update(cx, |view, cx| {
                            match target {
                                CompressionTarget::Csv => {
                                    view.dialog.csv_mut().compression = value
                                }
                                CompressionTarget::Json => {
                                    view.dialog.json_mut().compression = value
                                }
                            }
                            cx.notify();
                        });
                    })
                }),
        )
        .into_any_element()
    }

    /// 三态开关（不传 / 是 / 否）
    ///
    /// `None` 与 `Some(false)` 在 DuckDB 里是两件事：前者不写这个参数、跟随配置项，
    /// 后者明确传 `false`。所以不能做成勾选框，必须有第三档。
    fn tri_state<F>(
        prefix: &'static str,
        current: Option<bool>,
        cx: &mut Context<Self>,
        apply: F,
    ) -> AnyElement
    where
        F: Fn(&mut ExportDialog, Option<bool>) + Clone + 'static,
    {
        let entries: [(Option<bool>, &'static str, &'static str); 3] = [
            (None, "auto", "跟随配置"),
            (Some(true), "on", "是"),
            (Some(false), "off", "否"),
        ];
        div()
            .h_flex()
            .gap_1()
            .children(entries.into_iter().map(|(value, key, label)| {
                let view = cx.entity();
                let apply = apply.clone();
                Button::new(SharedString::from(format!("{prefix}-{key}")))
                    .with_variant(if current == value {
                        ButtonVariant::Primary
                    } else {
                        ButtonVariant::Ghost
                    })
                    .small()
                    .label(label)
                    .on_click(move |_, _window, cx| {
                        view.update(cx, |view, cx| {
                            apply(&mut view.dialog, value);
                            cx.notify();
                        });
                    })
                    .into_any_element()
            }))
            .into_any_element()
    }

    /// 输出形态：分区 / 多文件（K5d-3c）
    ///
    /// 跨档共用，CSV / JSON / Parquet 各自挂在「更多参数」里；XLSX 的 `COPY` 不带这组，
    /// 所以那边不挂。**这里的每一项都为真都会让导出走目录**——规则层
    /// `writes_multiple_files()` 汇总，宿主据此换成文件夹选择框。
    fn multi_file_group(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let common = self.dialog.common().clone();

        // 分区列：结果集表头就是候选，点一下进出 `PARTITION_BY`（写错列名 DuckDB 直接报错）
        let chips: Vec<AnyElement> = self
            .columns
            .iter()
            .enumerate()
            .map(|(index, column)| {
                let picked = common.partition_by.iter().any(|name| name == column);
                let column = column.clone();
                let view = cx.entity();
                Button::new(SharedString::from(format!("export-partition-col-{index}")))
                    .with_variant(if picked {
                        ButtonVariant::Primary
                    } else {
                        ButtonVariant::Ghost
                    })
                    .small()
                    .label(SharedString::from(column.clone()))
                    .on_click(move |_, _window, cx| {
                        view.update(cx, |view, cx| {
                            let list = &mut view.dialog.common_mut().partition_by;
                            match list.iter().position(|name| *name == column) {
                                Some(pos) => {
                                    list.remove(pos);
                                }
                                None => list.push(column.clone()),
                            }
                            cx.notify();
                        });
                    })
                    .into_any_element()
            })
            .collect();
        let partition_control = if chips.is_empty() {
            div()
                .text_xs()
                .text_color(theme.colors.muted_foreground)
                .child("结果集还没有表头，分区无法指定")
                .into_any_element()
        } else {
            div()
                .h_flex()
                .flex_wrap()
                .gap_1()
                .children(chips)
                .into_any_element()
        };

        let per_thread = Checkbox::new("export-per-thread")
            .label("每个线程一个文件")
            .checked(common.per_thread_output)
            .on_click({
                let view = cx.entity();
                move |checked: &bool, _window, cx| {
                    let checked = *checked;
                    view.update(cx, |view, cx| {
                        view.dialog.common_mut().per_thread_output = checked;
                        cx.notify();
                    });
                }
            });

        let write_partition_columns = Checkbox::new("export-write-partition-cols")
            .label("分区列也写进文件")
            .checked(common.write_partition_columns)
            .on_click({
                let view = cx.entity();
                move |checked: &bool, _window, cx| {
                    let checked = *checked;
                    view.update(cx, |view, cx| {
                        view.dialog.common_mut().write_partition_columns = checked;
                        cx.notify();
                    });
                }
            });

        let collision = div().h_flex().gap_1().children(
            [
                CollisionPolicy::Default,
                CollisionPolicy::OverwriteOrIgnore,
                CollisionPolicy::Append,
                CollisionPolicy::OverwriteAll,
            ]
            .into_iter()
            .map(|policy| {
                let view = cx.entity();
                Button::new(SharedString::from(format!(
                    "export-collision-{}",
                    match policy {
                        CollisionPolicy::Default => "default",
                        CollisionPolicy::OverwriteOrIgnore => "overwrite-or-ignore",
                        CollisionPolicy::OverwriteAll => "overwrite-all",
                        CollisionPolicy::Append => "append",
                    }
                )))
                .with_variant(if common.collision == policy {
                    ButtonVariant::Primary
                } else {
                    ButtonVariant::Ghost
                })
                .small()
                .label(policy.label())
                .on_click(move |_, _window, cx| {
                    view.update(cx, |view, cx| {
                        view.dialog.common_mut().collision = policy;
                        cx.notify();
                    });
                })
            }),
        );

        let hint = if self.dialog.writes_multiple_files() {
            "按当前参数产出目录（多文件）：确认后先选目录，再写盘"
        } else {
            "都不填 / 不勾 = 单个文件；填任意一项即产出目录"
        };

        let preserve_order = Self::tri_state(
            "export-preserve-order",
            common.preserve_order,
            cx,
            |dialog, value| dialog.common_mut().preserve_order = value,
        );
        let use_tmp_file = Self::tri_state(
            "export-use-tmp-file",
            common.use_tmp_file,
            cx,
            |dialog, value| dialog.common_mut().use_tmp_file = value,
        );

        div()
            .v_flex()
            .gap_2()
            .child(Self::row("分区列", partition_control, &theme))
            .child(Self::row("每线程一文件", per_thread, &theme))
            .child(Self::row(
                "每文件上限",
                Input::new(self.input_of(FieldId::CommonFileSize)),
                &theme,
            ))
            .child(Self::row(
                "命名模式",
                Input::new(self.input_of(FieldId::CommonFilenamePattern)),
                &theme,
            ))
            .child(Self::row(
                "扩展名",
                Input::new(self.input_of(FieldId::CommonFileExtension)),
                &theme,
            ))
            .child(Self::row(
                "分区路径",
                Input::new(self.input_of(FieldId::CommonPartitionPath)),
                &theme,
            ))
            .child(Self::row("分区列落盘", write_partition_columns, &theme))
            .child(Self::row("已存在文件", collision, &theme))
            .child(Self::row(
                "写前排序",
                Input::new(self.input_of(FieldId::CommonOrderBy)),
                &theme,
            ))
            .child(Self::row("保留顺序", preserve_order, &theme))
            .child(Self::row("写临时文件", use_tmp_file, &theme))
            .child(
                div()
                    .text_xs()
                    .text_color(theme.colors.muted_foreground)
                    .child(hint),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(theme.colors.muted_foreground)
                    .child("行组大小只在「保留顺序 = 否」时生效（DuckDB 限制）"),
            )
            .into_any_element()
    }

    /// CSV：分隔符 / 表头 / 引号 / NULL 文本 / 压缩 + 更多（转义、日期、行分隔符、首尾缀）
    fn csv_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let csv = self.dialog.csv().clone();
        let prefix_enabled = self.dialog.csv_prefix_enabled();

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

        let compression = Self::text_compression(CompressionTarget::Csv, csv.compression, cx);

        let normal = div()
            .v_flex()
            .gap_2()
            .child(Self::row(
                "分隔符",
                Input::new(self.input_of(FieldId::CsvDelimiter)),
                &theme,
            ))
            .child(Self::row("表头", header_toggle, &theme))
            .child(Self::row(
                "引号",
                Input::new(self.input_of(FieldId::CsvQuote)),
                &theme,
            ))
            .child(Self::row(
                "NULL 文本",
                Input::new(self.input_of(FieldId::CsvNullString)),
                &theme,
            ))
            .child(Self::row("压缩", compression, &theme));

        // —— 更多：长尾，但一个都不删 ——
        let more = div()
            .v_flex()
            .gap_2()
            .child(Self::row(
                "转义符",
                Input::new(self.input_of(FieldId::CsvEscape)),
                &theme,
            ))
            .child(Self::row(
                "日期格式",
                Input::new(self.input_of(FieldId::CsvDateFormat)),
                &theme,
            ))
            .child(Self::row(
                "时间戳格式",
                Input::new(self.input_of(FieldId::CsvTimestampFormat)),
                &theme,
            ))
            .child(Self::row(
                "行分隔符",
                Input::new(self.input_of(FieldId::CsvNewLine)),
                &theme,
            ))
            .child(Self::row(
                "首缀",
                Input::new(self.input_of(FieldId::CsvPrefix)).disabled(!prefix_enabled),
                &theme,
            ))
            .child(Self::row(
                "尾缀",
                Input::new(self.input_of(FieldId::CsvSuffix)).disabled(!prefix_enabled),
                &theme,
            ))
            .child(self.multi_file_group(cx));

        let hint = if prefix_enabled {
            "首缀 / 尾缀只在无表头时生效（DuckDB 要求）"
        } else {
            "关掉表头后可给首缀 / 尾缀"
        };

        div()
            .v_flex()
            .gap_2()
            .child(normal)
            .child(self.more_button(cx))
            .children(self.dialog.show_more().then_some(more))
            .child(
                div()
                    .text_xs()
                    .text_color(theme.colors.muted_foreground)
                    .child(hint),
            )
            .into_any_element()
    }

    /// JSON：数组形态 / 压缩 + 更多（日期、时间戳格式）
    fn json_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let json = self.dialog.json().clone();

        let array_toggle = Checkbox::new("export-json-array")
            .label("输出为 JSON 数组（关闭则每行一条）")
            .checked(json.array)
            .on_click({
                let view = cx.entity();
                move |checked: &bool, _window, cx| {
                    let checked = *checked;
                    view.update(cx, |view, cx| {
                        view.dialog.json_mut().array = checked;
                        cx.notify();
                    });
                }
            });

        let compression = Self::text_compression(CompressionTarget::Json, json.compression, cx);

        let normal = div()
            .v_flex()
            .gap_2()
            .child(Self::row("形态", array_toggle, &theme))
            .child(Self::row("压缩", compression, &theme));

        let more = div()
            .v_flex()
            .gap_2()
            .child(Self::row(
                "日期格式",
                Input::new(self.input_of(FieldId::JsonDateFormat)),
                &theme,
            ))
            .child(Self::row(
                "时间戳格式",
                Input::new(self.input_of(FieldId::JsonTimestampFormat)),
                &theme,
            ))
            .child(self.multi_file_group(cx));

        div()
            .v_flex()
            .gap_2()
            .child(normal)
            .child(self.more_button(cx))
            .children(self.dialog.show_more().then_some(more))
            .child(
                div()
                    .text_xs()
                    .text_color(theme.colors.muted_foreground)
                    .child("关闭数组 = 每行一条 JSON（NDJSON）"),
            )
            .into_any_element()
    }

    /// Parquet：压缩 / 行组字节 / 版本 / 布隆过滤器 + 更多（级别、误判率）
    fn parquet_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let pq = self.dialog.parquet().clone();
        let level_enabled = self.dialog.compression_level_enabled();
        let bloom_enabled = self.dialog.bloom_ratio_enabled();

        let compression = div().h_flex().gap_1().children(
            [
                ParquetCompression::Uncompressed,
                ParquetCompression::Snappy,
                ParquetCompression::Gzip,
                ParquetCompression::Zstd,
                ParquetCompression::Brotli,
                ParquetCompression::Lz4,
                ParquetCompression::Lz4Raw,
            ]
            .into_iter()
            .map(|value| {
                let view = cx.entity();
                Button::new(SharedString::from(format!(
                    "export-pq-compression-{}",
                    value.as_sql()
                )))
                .with_variant(if pq.compression == value {
                    ButtonVariant::Primary
                } else {
                    ButtonVariant::Ghost
                })
                .small()
                .label(value.as_sql())
                .on_click(move |_, _window, cx| {
                    view.update(cx, |view, cx| {
                        view.dialog.parquet_mut().compression = value;
                        cx.notify();
                    });
                })
            }),
        );

        let version = div().h_flex().gap_1().children(
            [ParquetVersion::V1, ParquetVersion::V2]
                .into_iter()
                .map(|value| {
                    let view = cx.entity();
                    Button::new(SharedString::from(format!(
                        "export-pq-version-{}",
                        value.as_sql()
                    )))
                    .with_variant(if pq.version == value {
                        ButtonVariant::Primary
                    } else {
                        ButtonVariant::Ghost
                    })
                    .small()
                    .label(value.label())
                    .on_click(move |_, _window, cx| {
                        view.update(cx, |view, cx| {
                            view.dialog.parquet_mut().version = value;
                            cx.notify();
                        });
                    })
                }),
        );

        let bloom_toggle = Checkbox::new("export-pq-bloom")
            .label("写布隆过滤器")
            .checked(pq.write_bloom_filter.unwrap_or(false))
            .on_click({
                let view = cx.entity();
                move |checked: &bool, _window, cx| {
                    let checked = *checked;
                    view.update(cx, |view, cx| {
                        view.dialog.parquet_mut().write_bloom_filter = Some(checked);
                        cx.notify();
                    });
                }
            });

        let normal = div()
            .v_flex()
            .gap_2()
            .child(Self::row("压缩", compression, &theme))
            .child(Self::row(
                "行组大小",
                Input::new(self.input_of(FieldId::ParquetRowGroupBytes)),
                &theme,
            ))
            .child(Self::row("版本", version, &theme))
            .child(Self::row("布隆过滤器", bloom_toggle, &theme));

        // 时间戳写旧版 INT96（老 Hive / Spark 读取器只认它）
        let int96_toggle = Checkbox::new("export-pq-int96")
            .label("时间戳写 INT96")
            .checked(pq.write_timestamp_as_int96)
            .on_click({
                let view = cx.entity();
                move |checked: &bool, _window, cx| {
                    let checked = *checked;
                    view.update(cx, |view, cx| {
                        view.dialog.parquet_mut().write_timestamp_as_int96 = checked;
                        cx.notify();
                    });
                }
            });

        // isAdjustedToUTC 三档：AUTO 等于不传，交给 DuckDB
        let utc_adjust = div().h_flex().gap_1().children(
            [UtcAdjust::Auto, UtcAdjust::True, UtcAdjust::False]
                .into_iter()
                .map(|value| {
                    let view = cx.entity();
                    Button::new(SharedString::from(format!(
                        "export-pq-utc-{}",
                        value.as_sql()
                    )))
                    .with_variant(if pq.timestamp_is_adjusted_to_utc == Some(value) {
                        ButtonVariant::Primary
                    } else {
                        ButtonVariant::Ghost
                    })
                    .small()
                    .label(value.label())
                    .on_click(move |_, _window, cx| {
                        view.update(cx, |view, cx| {
                            // AUTO 写回 `None`：不传这个参数，而不是传 `'AUTO'`
                            view.dialog.parquet_mut().timestamp_is_adjusted_to_utc =
                                (value != UtcAdjust::Auto).then_some(value);
                            cx.notify();
                        });
                    })
                }),
        );

        let more = div()
            .v_flex()
            .gap_2()
            .child(Self::row(
                "压缩级别",
                Input::new(self.input_of(FieldId::ParquetLevel)).disabled(!level_enabled),
                &theme,
            ))
            .child(Self::row(
                "布隆误判率",
                Input::new(self.input_of(FieldId::ParquetBloomRatio)).disabled(!bloom_enabled),
                &theme,
            ))
            .child(Self::row(
                "行组行数",
                Input::new(self.input_of(FieldId::ParquetRowGroupRows)),
                &theme,
            ))
            .child(Self::row(
                "每文件行组数",
                Input::new(self.input_of(FieldId::ParquetRowGroupsPerFile)),
                &theme,
            ))
            .child(Self::row(
                "数据页大小",
                Input::new(self.input_of(FieldId::ParquetDataPageSize)),
                &theme,
            ))
            .child(Self::row(
                "字典上限",
                Input::new(self.input_of(FieldId::ParquetDictionarySize)),
                &theme,
            ))
            .child(Self::row(
                "列 field_id",
                Input::new(self.input_of(FieldId::ParquetFieldIds)),
                &theme,
            ))
            .child(Self::row(
                "脚注键值",
                Input::new(self.input_of(FieldId::ParquetKvMetadata)),
                &theme,
            ))
            .child(Self::row("INT96 时间戳", int96_toggle, &theme))
            .child(Self::row("UTC 标志", utc_adjust, &theme))
            .child(self.multi_file_group(cx));

        div()
            .v_flex()
            .gap_2()
            .child(normal)
            .child(self.more_button(cx))
            .children(self.dialog.show_more().then_some(more))
            .child(
                div()
                    .text_xs()
                    .text_color(theme.colors.muted_foreground)
                    .child("压缩级别只对 zstd 生效；行组大小留空 = DuckDB 默认"),
            )
            .into_any_element()
    }

    /// XLSX：只有表头（版式细化按用户决定暂缓）
    fn xlsx_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let header = self.dialog.xlsx().header;
        let header_toggle = Checkbox::new("export-xlsx-header")
            .label("写表头行")
            .checked(header)
            .on_click({
                let view = cx.entity();
                move |checked: &bool, _window, cx| {
                    let checked = *checked;
                    view.update(cx, |view, cx| {
                        view.dialog.xlsx_mut().header = checked;
                        cx.notify();
                    });
                }
            });

        div()
            .v_flex()
            .gap_2()
            .child(Self::row("表头", header_toggle, &theme))
            .child(
                div()
                    .text_xs()
                    .text_color(theme.colors.muted_foreground)
                    .child("Excel 版式（列宽 / 样式 / 多 sheet）暂未开放"),
            )
            .into_any_element()
    }
}

impl Render for ExportDialogView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tabs = self.tabs(cx);
        let panel: AnyElement = match self.dialog.format() {
            ExportFormat::Json => self.json_panel(cx),
            ExportFormat::Parquet => self.parquet_panel(cx),
            ExportFormat::Xlsx => self.xlsx_panel(cx),
            // CSV 与所有非文件档（规则层已把它们挡在弹窗之外）
            _ => self.csv_panel(cx),
        };
        let preview = self.dialog.preview("结果集");
        let theme = cx.theme();

        let preview_block = div()
            .v_flex()
            .gap_1()
            .child(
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
            .child(tabs)
            .child(panel)
            .children(error_block)
            .child(preview_block)
    }
}

/// 空串 → `None`（这些参数「不写」与「写空串」是两件事）
fn some_if_present(text: String) -> Option<String> {
    (!text.is_empty()).then_some(text)
}

/// 建好四档的文本输入框（初值就是各档草稿里的当前值）
fn build_inputs(
    dialog: &ExportDialog,
    window: &mut Window,
    cx: &mut App,
) -> Vec<(FieldId, Entity<InputState>)> {
    let csv = dialog.csv();
    let json = dialog.json();
    let parquet = dialog.parquet();
    let common = dialog.common();
    let specs: Vec<(FieldId, String, &'static str)> = vec![
        (FieldId::CsvDelimiter, csv.delimiter.clone(), "如 , 或 ;"),
        (FieldId::CsvQuote, csv.quote.clone(), "如 \""),
        (FieldId::CsvEscape, csv.escape.clone(), "如 \""),
        (
            FieldId::CsvNullString,
            csv.null_string.clone(),
            "空 = NULL 写裸空字段",
        ),
        (
            FieldId::CsvDateFormat,
            csv.date_format.clone().unwrap_or_default(),
            "%Y-%m-%d",
        ),
        (
            FieldId::CsvTimestampFormat,
            csv.timestamp_format.clone().unwrap_or_default(),
            "%Y-%m-%d %H:%M:%S",
        ),
        (
            FieldId::CsvNewLine,
            csv.new_line.clone().unwrap_or_default(),
            "如 \\x1e（默认 \\n）",
        ),
        (
            FieldId::CsvPrefix,
            csv.prefix.clone().unwrap_or_default(),
            "需与尾缀成对、且无表头",
        ),
        (
            FieldId::CsvSuffix,
            csv.suffix.clone().unwrap_or_default(),
            "需与首缀成对、且无表头",
        ),
        (
            FieldId::JsonDateFormat,
            json.date_format.clone().unwrap_or_default(),
            "%Y-%m-%d",
        ),
        (
            FieldId::JsonTimestampFormat,
            json.timestamp_format.clone().unwrap_or_default(),
            "%Y-%m-%d %H:%M:%S",
        ),
        (
            FieldId::ParquetLevel,
            parquet
                .compression_level
                .map(|level| level.to_string())
                .unwrap_or_default(),
            "1–22（仅 zstd）",
        ),
        (
            FieldId::ParquetRowGroupBytes,
            parquet.row_group_size_bytes.clone().unwrap_or_default(),
            "如 128MB（留空 = 默认）",
        ),
        (
            FieldId::ParquetBloomRatio,
            parquet
                .bloom_filter_false_positive_ratio
                .map(|ratio| ratio.to_string())
                .unwrap_or_default(),
            "如 0.01",
        ),
        (
            FieldId::ParquetRowGroupRows,
            parquet
                .row_group_size
                .map(|value| value.to_string())
                .unwrap_or_default(),
            "行数（留空 = 122880）",
        ),
        (
            FieldId::ParquetRowGroupsPerFile,
            parquet
                .row_groups_per_file
                .map(|value| value.to_string())
                .unwrap_or_default(),
            "到量换文件",
        ),
        (
            FieldId::ParquetDataPageSize,
            parquet
                .data_page_size_limit
                .map(|value| value.to_string())
                .unwrap_or_default(),
            "字节（留空 = 默认）",
        ),
        (
            FieldId::ParquetDictionarySize,
            parquet
                .dictionary_size_limit
                .map(|value| value.to_string())
                .unwrap_or_default(),
            "0 = 关闭字典编码",
        ),
        (
            FieldId::ParquetFieldIds,
            parquet.field_ids.clone().unwrap_or_default(),
            "auto 或 {i: 42}（原样拼入）",
        ),
        (
            FieldId::ParquetKvMetadata,
            parquet.kv_metadata.clone().unwrap_or_default(),
            "如 {'k': 'v'}（原样拼入）",
        ),
        (
            FieldId::CommonFileSize,
            common.file_size_bytes.clone().unwrap_or_default(),
            "如 100MB（超了就换文件）",
        ),
        (
            FieldId::CommonFilenamePattern,
            common.filename_pattern.clone().unwrap_or_default(),
            "如 data_{i}（支持 {i} / {uuid}）",
        ),
        (
            FieldId::CommonPartitionPath,
            common.partition_path.clone().unwrap_or_default(),
            "如 year={i}（留空 = col=value）",
        ),
        (
            FieldId::CommonOrderBy,
            common.order_by.clone().unwrap_or_default(),
            "如 id DESC",
        ),
        (
            FieldId::CommonFileExtension,
            common.file_extension.clone().unwrap_or_default(),
            "如 parquet（留空 = 跟随路径）",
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
