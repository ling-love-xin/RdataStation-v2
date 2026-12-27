//! 列浏览器表格 delegate。
//!
//! 行顺序恒等于主结果集的数据列序；隐藏列仍保留在表中，只用置灰表达状态。
//! 列浏览器自身的“列”（列名 / 类型 / 注释 / 可见性）可以拖动、调宽，这是
//! 元数据表的视图顺序，不改变主结果集的数据列顺序。

use gpui_kit::assets::IconName;
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::table::{Column, TableDelegate, TableState};
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::*;

use crate::grid::{self as result_grid, ResultGridDelegate};
use crate::ports::{ResultActionQueue, ResultRequest};

/// 列浏览器自身的元数据列。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BrowserColumn {
    Name,
    Type,
    Comment,
    Visibility,
}

impl BrowserColumn {
    fn all() -> [Self; 4] {
        [Self::Name, Self::Type, Self::Comment, Self::Visibility]
    }

    fn key(self) -> &'static str {
        match self {
            Self::Name => "name",
            Self::Type => "type",
            Self::Comment => "comment",
            Self::Visibility => "visibility",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Name => "列名",
            Self::Type => "类型",
            Self::Comment => "注释",
            Self::Visibility => "",
        }
    }

    fn width(self) -> Pixels {
        match self {
            Self::Name => px(112.),
            Self::Type => px(72.),
            Self::Comment => px(132.),
            Self::Visibility => px(34.),
        }
    }

    fn min_width(self) -> Pixels {
        match self {
            Self::Name => px(56.),
            Self::Type => px(48.),
            Self::Comment => px(56.),
            Self::Visibility => px(34.),
        }
    }
}

/// 列浏览器表格 delegate：一份纯投影（列名 / 类型名 / 隐藏集合 / 注释 / 搜索词）。
pub struct ColumnBrowserDelegate {
    columns: Vec<String>,
    type_names: Vec<String>,
    hidden_columns: Vec<bool>,
    comments: Vec<Option<String>>,
    query: String,
    selected_set: Vec<usize>,
    column_order: Vec<BrowserColumn>,
    context_column: Option<usize>,
    external_sync_depth: usize,
    queue: ResultActionQueue,
    grid: Entity<TableState<ResultGridDelegate>>,
}

impl ColumnBrowserDelegate {
    pub fn new(queue: ResultActionQueue, grid: Entity<TableState<ResultGridDelegate>>) -> Self {
        Self {
            columns: Vec::new(),
            type_names: Vec::new(),
            hidden_columns: Vec::new(),
            comments: Vec::new(),
            query: String::new(),
            selected_set: Vec::new(),
            column_order: BrowserColumn::all().to_vec(),
            context_column: None,
            external_sync_depth: 0,
            queue,
            grid,
        }
    }

    /// 灌入列投影。投影无实质变化时保留搜索、多选和表格滚动状态。
    pub fn set_data(
        &mut self,
        columns: Vec<String>,
        type_names: Vec<String>,
        hidden_columns: Vec<bool>,
        comments: Vec<Option<String>>,
    ) {
        let unchanged = self.columns == columns
            && self.type_names == type_names
            && self.hidden_columns == hidden_columns
            && self.comments == comments;
        if unchanged {
            return;
        }
        self.columns = columns;
        self.type_names = type_names;
        self.hidden_columns = hidden_columns;
        self.comments = comments;
        self.context_column = None;
        self.selected_set.clear();
    }

    pub fn selected_columns(&self) -> &[usize] {
        &self.selected_set
    }

    pub fn set_selected_columns(&mut self, columns: Vec<usize>) {
        if self.selected_set == columns {
            return;
        }
        self.selected_set = columns;
    }

    pub fn set_grid(&mut self, grid: Entity<TableState<ResultGridDelegate>>) {
        self.grid = grid;
    }

    pub fn set_query(&mut self, query: &str) {
        self.query = query.trim().to_string();
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    /// 过滤后的视图行 -> 数据列序。
    pub(crate) fn matched(&self) -> Vec<usize> {
        filter_browser_columns(&self.columns, &self.type_names, &self.comments, &self.query)
    }

    pub(crate) fn view_rows_for_data(&self, data_columns: &[usize]) -> Vec<usize> {
        let matched = self.matched();
        data_columns
            .iter()
            .filter_map(|data_col| matched.iter().position(|c| c == data_col))
            .collect()
    }

    /// 面板用表格自身选择态反推多选集合。
    pub(crate) fn data_columns_for_view_rows(&self, rows: &[usize]) -> Vec<usize> {
        let matched = self.matched();
        let mut columns: Vec<usize> = rows
            .iter()
            .filter_map(|row| matched.get(*row).copied())
            .collect();
        columns.sort_unstable();
        columns.dedup();
        columns
    }

    /// 外部同步表格选中行时，屏蔽由 `set_selected_row(s)` 同步发出的事件，
    /// 避免“网格选中 -> 浏览器选中 -> 再次下发 SelectColumn”的回声。
    pub(crate) fn begin_external_sync(&mut self) {
        self.external_sync_depth = self.external_sync_depth.saturating_add(1);
    }

    pub(crate) fn end_external_sync(&mut self) {
        self.external_sync_depth = self.external_sync_depth.saturating_sub(1);
    }

    pub(crate) fn is_external_sync(&self) -> bool {
        self.external_sync_depth > 0
    }

    fn context_target(
        &self,
        data_col: usize,
        name: &str,
        grid_delegate: &ResultGridDelegate,
    ) -> result_grid::ContextTarget {
        result_grid::ContextTarget {
            value: String::new(),
            column_name: name.to_string(),
            column: data_col,
            row: 0,
            rows: grid_delegate.view_len(),
            frozen: grid_delegate.is_frozen(data_col),
            freeze_label: grid_delegate.freeze_menu_label(data_col, name),
            right_frozen: grid_delegate.is_right_frozen(data_col),
            freeze_prefix_allowed: grid_delegate.can_freeze_through(data_col),
            hidden_columns: grid_delegate.hidden_count(),
            insight: false,
            analyze: false,
            enter_engine: false,
            table: None,
            column_filter_active: false,
            column_values: Vec::new(),
            sort_active: grid_delegate
                .sort_state()
                .is_some_and(|(sort_col, _)| sort_col == data_col),
            row_ref: crate::rowset::RowRef::default(),
            editable: false,
            is_deleted: false,
            cell_changed: false,
            selection_stat_rows: false,
            selection_stat_columns: false,
            selection_stat_cells: false,
            presentation: grid_delegate.presentation_view(),
            record_mode: grid_delegate.transposed,
            show_filter_panel: grid_delegate.show_filter_panel(),
        }
    }

    fn execute_action(&mut self, action: result_grid::ContextAction, app: &mut App) {
        use result_grid::ContextAction;

        match action {
            ContextAction::CopyColumnNames => {
                let Some(clicked) = self.context_column else {
                    return;
                };
                let names = {
                    let grid = self.grid.read(app);
                    column_names_for_copy(grid.delegate().columns(), &self.selected_set, clicked)
                };
                if !names.is_empty() {
                    self.queue
                        .request(ResultRequest::CopyColumnNames { names }, app);
                }
            }
            ContextAction::CopyColumn(_) => {
                let Some(column) = self.context_column else {
                    return;
                };
                let text = self.grid.read(app).delegate().column_text(column);
                app.write_to_clipboard(ClipboardItem::new_string(text));
            }
            ContextAction::ToggleFreeze(column) => {
                self.grid.update(app, |state, cx| {
                    state.delegate_mut().toggle_freeze(column);
                    state.refresh(cx);
                });
                self.queue.request(ResultRequest::ColumnLayoutChanged, app);
            }
            ContextAction::PinColumnLeft(column) | ContextAction::PinColumnRight(column) => {
                let right = matches!(action, ContextAction::PinColumnRight(_));
                self.grid.update(app, |state, cx| {
                    state.delegate_mut().pin_column_to_edge(column, right);
                    state.refresh(cx);
                });
                self.queue.request(ResultRequest::ColumnLayoutChanged, app);
            }
            ContextAction::UnfreezeRightColumns => {
                self.grid.update(app, |state, cx| {
                    state.delegate_mut().unfreeze_right_columns();
                    state.refresh(cx);
                });
                self.queue.request(ResultRequest::ColumnLayoutChanged, app);
            }
            hide_action @ (ContextAction::HideColumn(_)
            | ContextAction::HideColumnsLeftThrough(_)
            | ContextAction::HideColumnsRightThrough(_)) => {
                let (column, edge) = match hide_action {
                    ContextAction::HideColumn(column) => (column, None),
                    ContextAction::HideColumnsLeftThrough(column) => (column, Some(true)),
                    ContextAction::HideColumnsRightThrough(column) => (column, Some(false)),
                    _ => return,
                };
                self.grid.update(app, |state, cx| match edge {
                    None => {
                        state.delegate_mut().hide_column(column);
                        state.refresh(cx);
                    }
                    Some(from_left) => {
                        if state.delegate_mut().hide_columns_to_edge(column, from_left) {
                            state.refresh(cx);
                        }
                    }
                });
                self.queue.request(ResultRequest::ColumnLayoutChanged, app);
            }
            ContextAction::ShowAllColumns => {
                self.grid.update(app, |state, cx| {
                    state.delegate_mut().show_all_columns();
                    state.refresh(cx);
                });
                self.queue.request(ResultRequest::ColumnLayoutChanged, app);
            }
            ContextAction::ColumnStats { column } => {
                let payload = self.grid.read(app).delegate().column_stats_payload(column);
                if let Some((hook, name, text)) = payload {
                    hook(name, text, app);
                }
            }
            ContextAction::ClearSort => {
                self.grid.update(app, |state, cx| {
                    state.delegate_mut().clear_sort();
                    state.refresh(cx);
                });
            }
            _ => {}
        }
    }

    fn execute_batch_action(&mut self, action: ColumnBatchAction, app: &mut App) {
        let columns = self.selected_set.clone();
        match action {
            ColumnBatchAction::HideSelected => {
                self.queue.request(
                    ResultRequest::SetColumnsHidden {
                        columns,
                        hidden: true,
                    },
                    app,
                );
            }
            ColumnBatchAction::ShowSelected => {
                self.queue.request(
                    ResultRequest::SetColumnsHidden {
                        columns,
                        hidden: false,
                    },
                    app,
                );
            }
            ColumnBatchAction::ClearSelection => {
                self.queue.request(ResultRequest::ClearColumnSelection, app);
            }
        }
    }
}

impl TableDelegate for ColumnBrowserDelegate {
    fn columns_count(&self, _cx: &App) -> usize {
        self.column_order.len()
    }

    fn rows_count(&self, _cx: &App) -> usize {
        self.matched().len()
    }

    fn column(&self, col_ix: usize, _cx: &App) -> Column {
        let key = self
            .column_order
            .get(col_ix)
            .copied()
            .unwrap_or(BrowserColumn::Name);
        Column::new(key.key(), key.label())
            .width(key.width())
            .min_width(key.min_width())
            .resizable(true)
            .movable(true)
            .selectable(key != BrowserColumn::Visibility)
    }

    fn move_column(
        &mut self,
        col_ix: usize,
        to_ix: usize,
        _window: &mut Window,
        _cx: &mut Context<TableState<Self>>,
    ) {
        if col_ix >= self.column_order.len() || to_ix >= self.column_order.len() {
            return;
        }
        let column = self.column_order.remove(col_ix);
        self.column_order.insert(to_ix, column);
    }

    fn render_td(
        &mut self,
        row_ix: usize,
        col_ix: usize,
        _window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let Some(data_col) = self.matched().get(row_ix).copied() else {
            return div().into_any_element();
        };
        let key = self
            .column_order
            .get(col_ix)
            .copied()
            .unwrap_or(BrowserColumn::Name);
        let name = self
            .columns
            .get(data_col)
            .cloned()
            .unwrap_or_else(|| format!("列 {}", data_col + 1));
        let type_name = self.type_names.get(data_col).cloned().unwrap_or_default();
        let comment = browser_comment_text(self.comments.get(data_col).unwrap_or(&None));
        let hidden = self.hidden_columns.get(data_col).copied().unwrap_or(false);
        let muted = cx.theme().muted_foreground;

        let mut cell = div()
            .h_full()
            .w_full()
            .px_2()
            .flex()
            .items_center()
            .min_w_0()
            .text_xs();
        if hidden {
            cell = cell.text_color(muted).italic();
        }

        match key {
            BrowserColumn::Name => cell
                .debug_selector(|| "editor-result-col-browser-name".to_string())
                .child(div().min_w_0().truncate().child(SharedString::from(name)))
                .into_any_element(),
            BrowserColumn::Type => cell
                .debug_selector(|| "editor-result-col-browser-type".to_string())
                .text_color(muted)
                .child(div().min_w_0().truncate().child(SharedString::from(
                    if type_name.is_empty() {
                        "—".to_string()
                    } else {
                        type_name
                    },
                )))
                .into_any_element(),
            BrowserColumn::Comment => cell
                .debug_selector(|| "editor-result-col-browser-comment".to_string())
                .text_color(muted)
                .child(div().min_w_0().truncate().child(SharedString::from(
                    comment.unwrap_or_else(|| "—".to_string()),
                )))
                .into_any_element(),
            BrowserColumn::Visibility => {
                let queue = self.queue.clone();
                let eye = Button::new(("editor-result-col-browser-eye", data_col))
                    .ghost()
                    .xsmall()
                    .icon(if hidden {
                        IconName::EyeOff
                    } else {
                        IconName::Eye
                    })
                    .tooltip(if hidden {
                        "显示此列"
                    } else {
                        "隐藏此列"
                    })
                    .on_click(move |_, _window, app| {
                        app.stop_propagation();
                        queue.request(ResultRequest::ToggleColumnVisibility(data_col), app);
                    });
                cell.justify_center().child(eye).into_any_element()
            }
        }
    }

    fn context_menu(
        &mut self,
        row_ix: usize,
        menu: PopupMenu,
        _window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> PopupMenu {
        let Some(data_col) = self.matched().get(row_ix).copied() else {
            return menu;
        };
        self.context_column = Some(data_col);

        let grid = self.grid.read(cx);
        let grid_delegate = grid.delegate();
        let name = self
            .columns
            .get(data_col)
            .cloned()
            .unwrap_or_else(|| format!("列 {}", data_col + 1));
        let target = self.context_target(data_col, &name, grid_delegate);
        let items = result_grid::column_browser_menu_items(&target);
        let batch = batch_menu_items(&self.selected_set, data_col);
        let table = cx.entity();

        let mut menu = menu;
        for item in items {
            if item.separator_before {
                menu = menu.separator();
            }
            let action = item.action.clone();
            let table = table.clone();
            menu = menu.item(
                PopupMenuItem::new(item.label)
                    .disabled(item.disabled)
                    .on_click(move |_, _window, app| {
                        table.update(app, |state, cx| {
                            state.delegate_mut().execute_action(action.clone(), cx);
                        });
                    }),
            );
        }

        if !batch.is_empty() {
            menu = menu.separator();
        }
        for (action, label) in batch {
            let table = table.clone();
            menu = menu.item(PopupMenuItem::new(label).on_click(move |_, _window, app| {
                table.update(app, |state, cx| {
                    state.delegate_mut().execute_batch_action(action, cx);
                });
            }));
        }
        menu
    }

    fn render_empty(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        div()
            .size_full()
            .v_flex()
            .items_center()
            .justify_center()
            .px_2()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child("无匹配列")
            .into_any_element()
    }
}

/// 多选批量动作。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ColumnBatchAction {
    HideSelected,
    ShowSelected,
    ClearSelection,
}

/// 列浏览器行右键菜单里的批量项；只有右键列位于多选集合内时出现。
pub(crate) fn batch_menu_items(
    selected: &[usize],
    clicked: usize,
) -> Vec<(ColumnBatchAction, String)> {
    if selected.is_empty() || !selected.contains(&clicked) {
        return Vec::new();
    }
    let n = selected.len();
    vec![
        (
            ColumnBatchAction::HideSelected,
            format!("隐藏所选（{n} 列）"),
        ),
        (
            ColumnBatchAction::ShowSelected,
            format!("显示所选（{n} 列）"),
        ),
        (
            ColumnBatchAction::ClearSelection,
            format!("清空选择（{n} 列）"),
        ),
    ]
}

/// 空注释不占额外信息；表格中由调用方显示占位符。
pub(crate) fn browser_comment_text(comment: &Option<String>) -> Option<String> {
    comment
        .as_ref()
        .map(|comment| comment.trim())
        .filter(|comment| !comment.is_empty())
        .map(|comment| comment.to_string())
}

/// 右键复制列名时，根据右键列是否在多选集合中决定复制范围。
pub(crate) fn column_names_for_copy(
    columns: &[String],
    selected: &[usize],
    clicked: usize,
) -> Vec<String> {
    if selected.contains(&clicked) {
        selected
            .iter()
            .filter_map(|column| columns.get(*column))
            .cloned()
            .collect()
    } else {
        columns.get(clicked).cloned().into_iter().collect()
    }
}

/// 列浏览器搜索：匹配列名、类型和注释；隐藏列不被过滤掉。
pub(crate) fn filter_browser_columns(
    names: &[String],
    type_names: &[String],
    comments: &[Option<String>],
    needle: &str,
) -> Vec<usize> {
    let needle = needle.trim().to_lowercase();
    (0..names.len())
        .filter(|&i| {
            if needle.is_empty() {
                return true;
            }
            names[i].to_lowercase().contains(&needle)
                || type_names
                    .get(i)
                    .map(|t| t.to_lowercase().contains(&needle))
                    .unwrap_or(false)
                || comments
                    .get(i)
                    .and_then(|c| c.as_ref())
                    .map(|c| c.to_lowercase().contains(&needle))
                    .unwrap_or(false)
        })
        .collect()
}
