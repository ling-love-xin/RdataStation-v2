// 责任: 宿主侧的血缘弹窗——一个**有状态**的对话框实体：顶部两个 tab（表级 / 列级）、
// 多语句选择器、列 chip，切换后原地重算，不关窗、不重开。
//
// 边界：
//   - 分析在 `editor-services`（`sql::lineage`），渲染在 `editor-ui`（`sql_panel::body` 与
//     `sql_lineage_graph`），本文件只做「状态 + 交互 + 装配」；
//   - 作用域只有**选区 / 文档**：没有选区 = 整篇文档；多语句先让用户选一条（不串联）；
//   - 选区不是完整语句时面板会明确告知，不静默退回整句（services 的口径，这里不兜底）；
//   - 不读连接、不执行 SQL：目录是打开那一刻的快照（`Catalog` 是只读的值），没有就纯静态跑。

use std::ops::Range;

use editor_model::sql_panel::{SqlPanelKind, SqlPanelState};
use editor_services::sql::{lineage, metadata::Catalog};
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, Size, WindowExt as _};
use gpui_kit::*;
use rds_sql::SqlDialect;

/// 打开血缘弹窗
///
/// `selection` 是**字符**区间（与 `linage` 服务口径一致；宿主负责从内核字节偏移换算）。
/// `catalog` 是会话目录快照：`None` = 未连库 / 目录没载，照样能看结构与表达式列。
pub fn open_lineage(
    window: &mut Window,
    cx: &mut App,
    text: String,
    selection: Option<Range<usize>>,
    dialect: SqlDialect,
    catalog: Option<Catalog>,
) {
    let dialog = LineageDialog::new(text, selection, dialect, catalog);
    let entity = cx.new(|_cx| dialog);
    window.open_dialog(cx, move |dialog, _window, _cx| {
        dialog.title("血缘").child(entity.clone())
    });
}

/// 弹窗状态：输入（作用域 / 语句 / 列 / 目录）+ 当前快照
struct LineageDialog {
    text: String,
    /// 字符区间；`None` = 整篇文档
    selection: Option<Range<usize>>,
    /// 文档里有多条语句时选中的那条（0-based）
    statement: Option<usize>,
    dialect: SqlDialect,
    catalog: Option<Catalog>,
    /// 列级 tab 选中的列；`None` = 表级 tab
    column: Option<String>,
    state: SqlPanelState,
}

impl LineageDialog {
    fn new(
        text: String,
        selection: Option<Range<usize>>,
        dialect: SqlDialect,
        catalog: Option<Catalog>,
    ) -> Self {
        let mut dialog = Self {
            text,
            selection,
            statement: None,
            dialect,
            catalog,
            column: None,
            state: SqlPanelState::new(SqlPanelKind::Lineage, ""),
        };
        dialog.state = dialog.compute();
        dialog
    }

    /// 当前输入 → 快照（目录有无走两条入口，口径完全一致）
    fn compute(&self) -> SqlPanelState {
        match (&self.column, &self.catalog) {
            (Some(column), Some(catalog)) => lineage::lineage_column_panel_with(
                &self.text,
                self.selection.clone(),
                self.statement,
                self.dialect,
                catalog,
                column,
            ),
            (Some(column), None) => lineage::lineage_column_panel(
                &self.text,
                self.selection.clone(),
                self.statement,
                self.dialect,
                column,
            ),
            (None, Some(catalog)) => lineage::lineage_panel_with(
                &self.text,
                self.selection.clone(),
                self.statement,
                self.dialect,
                catalog,
            ),
            (None, None) => lineage::lineage_panel(
                &self.text,
                self.selection.clone(),
                self.statement,
                self.dialect,
            ),        }
    }

    /// 可选列（表级 tab 的快照里也带着，切到列级时直接用）
    fn columns(&self) -> Vec<String> {
        self.state
            .lineage
            .as_ref()
            .map(|lineage| lineage.columns.clone())
            .unwrap_or_default()
    }

    fn switch_tab(&mut self, index: usize) {
        match index {
            0 => self.column = None,
            _ => {
                if self.column.is_none() {
                    // 进列级 tab 默认追第一列：空着面板什么都没有，用户还得再点一次
                    self.column = self.columns().first().cloned();
                }
            }
        }
        self.refresh();
    }

    fn pick_statement(&mut self, index: usize) {
        self.statement = Some(index);
        // 换语句后旧的列选择未必还在，回到表级 tab 从总览看起
        self.column = None;
        self.refresh();
    }

    fn pick_column(&mut self, column: String) {
        self.column = Some(column);
        self.refresh();
    }

    fn refresh(&mut self) {
        self.state = self.compute();
    }
}

impl Render for LineageDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().colors.muted_foreground;
        let tab = usize::from(self.column.is_some());

        let tabs = TabBar::new("sql-lineage-tabs")
            .segmented()
            .with_size(Size::Small)
            .selected_index(tab)
            .children([Tab::new().label("表级"), Tab::new().label("列级")])
            .on_click(cx.listener(|this, index: &usize, _window, cx| {
                this.switch_tab(*index);
                cx.notify();
            }));

        let mut content = div()
            .v_flex()
            .w_full()
            .min_w(rems(40.0))
            .gap_2()
            .child(tabs);

        // 多语句：先让用户选一条（不做跨语句串联）
        if !self.state.picker.is_empty() {
            let mut rows = div().v_flex().w_full().gap_1();
            for choice in self.state.picker.clone() {
                let target = choice
                    .target
                    .clone()
                    .unwrap_or_else(|| "结果集".to_string());
                let label = format!(
                    "第 {} 行 · {} · {} → {}",
                    choice.line, choice.kind, choice.preview, target
                );
                rows = rows.child(
                    Button::new(SharedString::from(format!("lineage-stmt-{}", choice.index)))
                        .with_variant(ButtonVariant::Ghost)
                        .small()
                        .w_full()
                        .label(SharedString::from(label))
                        .on_click(cx.listener(move |this, _, _window, cx| {
                            this.pick_statement(choice.index);
                            cx.notify();
                        })),
                );
            }
            content = content.child(rows);
        } else {
            // 列级 tab：列 chip（选一列追上游）；表级 tab 不显示
            if tab == 1 {
                let columns = self.columns();
                if columns.is_empty() {
                    content = content.child(
                        div().text_xs().text_color(muted).child(SharedString::from(
                            "这条语句没有可追的输出列（`SELECT *` 不展开：先写明列名）",
                        )),
                    );
                } else {
                    let mut chips = div().h_flex().w_full().flex_wrap().gap_1();
                    for column in columns {
                        let active = self.column.as_deref() == Some(column.as_str());
                        let picked = column.clone();
                        chips = chips.child(
                            Button::new(SharedString::from(format!("lineage-col-{column}")))
                                .with_variant(ButtonVariant::Secondary)
                                .small()
                                .toggled(active)
                                .label(SharedString::from(column.clone()))
                                .on_click(cx.listener(move |this, _, _window, cx| {
                                    this.pick_column(picked.clone());
                                    cx.notify();
                                })),
                        );
                    }
                    content = content.child(chips);
                }
            }

            content = content.child(
                div()
                    .max_h(rems(24.0))
                    .overflow_y_scrollbar()
                    .child(editor_ui::chrome::sql_panel::body(&self.state, cx)),
            );
        }

        let close = Button::new("sql-lineage-close")
            .with_variant(ButtonVariant::Ghost)
            .small()
            .label("关闭")
            .on_click(|_, window, cx| window.close_dialog(cx));

        let mut footer = DialogFooter::new();
        if let Some(source) = self.state.detail.clone() {
            footer = footer.child(
                Button::new("sql-lineage-copy")
                    .with_variant(ButtonVariant::Secondary)
                    .small()
                    .label("复制 Mermaid")
                    .on_click(move |_, window, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(source.clone()));
                        window.push_notification(
                            gpui_kit::component::notification::Notification::success(
                                "已复制 Mermaid 源码",
                            ),
                            cx,
                        );
                    }),
            );
        }

        div().v_flex().w_full().gap_2().child(content).child(footer.child(close))
    }
}
