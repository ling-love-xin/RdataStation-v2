//! 视图行序域（`grid/` 第二块）：隐藏列 / 列换算 / 转置 / 冻结 + 筛选 / 排序 /
//! 视图行重建 + 行身份导航 + 类型标签。TSV 文本缓存（[`TextFingerprint`]）也在此。

use gpui_kit::*;

use super::delegate::{ColumnStatsHook, FindFilter, LoadMoreHook, ResultGridDelegate};
use super::stats::stats_lines;
use super::text::{FindMatcher, cell_matches};
use crate::ports::FindCriteria;
use crate::rowset::{LocalRow, RowRef};
use crate::store::{ColumnKind, ColumnType, RowSource};
use ::shared::string::tsv_cell;
use cell::CellValue;
use gpui_kit::component::table::ColumnSort;
use std::borrow::Cow;
use std::collections::HashSet;
use workbench_shell::model::ColumnAnnotation;
/// 【文本视图】TSV 文本指纹（缓存 key）：任何影响文本输出的状态变化都会改变指纹。
/// 指纹不依赖逐个方法标脏——排序 / 筛选 / 隐藏 / 数据行数变化都直接反映在上面；
/// 内容型变更（set_data / set_local_snapshot 替换）在入口显式清缓存兜底。
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct TextFingerprint {
    col_count: usize,
    view_len: usize,
    hidden: Vec<usize>,
    /// 列序缓存（显示序折算出的数据列下标序）：拖列 / 重置会改变文本视图的列序
    order: Vec<usize>,
    filter: String,
    column_filter: Option<(usize, String)>,
    sort: Option<(usize, bool)>,
}

/// 一行 TSV（借 `&str` 版）：与 `shared::string::tsv_row` 同口径（逐格转义、Tab 分隔），
/// 但不要求先把整行克隆成 `Vec<String>` —— 整份复制 / 文本视图都只是边界物化。
fn tsv_line(cells: &[Cow<'_, str>]) -> String {
    let mut line = String::new();
    for (index, cell) in cells.iter().enumerate() {
        if index > 0 {
            line.push('\t');
        }
        line.push_str(&tsv_cell(cell.as_ref()));
    }
    line
}

impl ResultGridDelegate {
    // ---------- 【P2】隐藏列：视图列序 ↔ 数据列序 ----------

    /// 这一数据列被隐藏了吗
    pub fn is_hidden_column(&self, column: usize) -> bool {
        self.hidden.contains(&column)
    }

    /// 当前可见的数据列数（总列数减隐藏；全藏没有意义，hide 会兜底留 1 列）
    pub fn visible_column_count(&self) -> usize {
        self.columns.len().saturating_sub(self.hidden.len())
    }

    /// 已隐藏的数据列数（列浏览器清单菜单「显示全部列」出现条件）
    pub fn hidden_count(&self) -> usize {
        self.hidden.len()
    }

    /// 隐藏此列（**数据列序**）。隐藏到只剩 1 列时拒绝——全藏了表格没有内容。
    pub fn hide_column(&mut self, column: usize) {
        if self.visible_column_count() <= 1 || self.is_hidden_column(column) {
            return;
        }
        self.hidden.push(column);
        self.hidden.sort_unstable();
    }

    /// 单列取消隐藏（**数据列序**；列头菜单「显示全部」是整批，侧栏眼睛要单列粒度）
    pub fn show_column(&mut self, column: usize) {
        self.hidden.retain(|c| *c != column);
    }

    /// 【列序】程序化移动一列（对齐 DBeaver `FilterSettingsDialog` 工具条的
    /// 移顶 / 上移 / 下移 / 移底，`:278-293` → `moveSelectedItems` / `moveColumns`）。
    ///
    /// `data` 是数据列下标，`target_view` 是目标**可见列位**（含隐藏列过滤后）；
    /// 越界自动夹取。写的是 `display_order`（列名序，持久化同源）。
    /// 调用方改完要 `TableState::refresh`（组件的 `col_groups` 在 refresh 里按新序重建）。
    pub fn move_display_column(&mut self, data: usize, target_view: usize) {
        let Some(name_from) = self.columns.get(data).cloned() else {
            return;
        };
        if self.is_hidden_column(data) {
            return; // 隐藏列不参与视觉列序移动
        }
        let Some(from) = self.view_column(data) else {
            return;
        };
        let to = target_view.min(self.visible_column_count().saturating_sub(1));
        if from == to {
            return;
        }
        // 先从 display_order 摘掉该列名，再算「当前第 `to` 个可见列」的位置插进去
        //（目标在末尾 = 追加到队尾，与 DBeaver 的「移底」同口径）
        self.display_order.retain(|name| name != &name_from);
        let insert_at = self
            .display_order
            .iter()
            .enumerate()
            .filter(|(_, name)| {
                self.columns
                    .iter()
                    .position(|c| c == *name)
                    .is_some_and(|index| !self.is_hidden_column(index))
            })
            .nth(to)
            .map(|(position, _)| position)
            .unwrap_or(self.display_order.len());
        self.display_order.insert(insert_at, name_from);
        self.rebuild_column_order();
    }

    /// 【列序】按列名算法序重排（对齐 DBeaver 工具条 `SORT` 的 `ALPHA_SORTER`，
    /// `FilterSettingsDialog.java:295-302`）。`zh-CN` 排序口径与 `String::cmp` 一致。
    pub fn sort_display_order_by_name(&mut self) {
        self.display_order.sort();
        self.rebuild_column_order();
    }

    /// 【列序】恢复数据序（重置列序；`display_order` 回到本份结果的列顺序）
    pub fn reset_display_order(&mut self) {
        self.display_order = self.columns.clone();
        self.rebuild_column_order();
    }

    /// 显示全部列（清空隐藏清单）
    pub fn show_all_columns(&mut self) {
        self.hidden.clear();
    }

    /// 【筛选设置】重置列布局：显示全部 + 取消全部冻结 + 列序回数据序（对齐 DBeaver
    /// `FilterSettingsDialog` 工具条「重置」`dataFilter.reset()` 的本地等价，
    /// `FilterSettingsDialog.java:318-325`）。列宽不动（它有独立持久化通道）。
    pub fn reset_column_layout(&mut self) {
        self.hidden.clear();
        self.frozen.clear();
        self.frozen_right.clear();
        self.reset_display_order();
    }

    /// 批量显隐（**数据列序**；列浏览器多选批量动作）。逐列复用单列接口——
    /// 隐藏时"至少留 1 列可见"的底线由 [`Self::hide_column`] 逐列把住，
    /// 因此整批隐藏一个只剩 1 列的宽表时，最后那一列会保留。
    pub fn set_columns_hidden(&mut self, columns: &[usize], hidden: bool) {
        for &column in columns {
            if hidden {
                self.hide_column(column);
            } else {
                self.show_column(column);
            }
        }
    }

    /// 区间隐藏：按当前显示序，从左缘隐藏到 `column`，或从 `column` 隐藏到右缘。
    ///
    /// 只改隐藏集合，不移动列序；区间内原本已隐藏的列保持隐藏。若该区间会吞掉最后
    /// 一个可见列，则整次动作拒绝，避免出现没有数据列的表格。
    pub fn hide_columns_to_edge(&mut self, column: usize, from_left: bool) -> bool {
        let Some(position) = self
            .order_cache
            .iter()
            .position(|data_col| *data_col == column)
        else {
            return false;
        };
        let range = if from_left {
            &self.order_cache[..=position]
        } else {
            &self.order_cache[position..]
        };
        let visible_outside = self
            .order_cache
            .iter()
            .filter(|data_col| !self.is_hidden_column(**data_col))
            .filter(|data_col| !range.contains(data_col))
            .count();
        if visible_outside == 0 {
            return false;
        }

        let mut changed = false;
        for data_col in range {
            if !self.is_hidden_column(*data_col) {
                self.hidden.push(*data_col);
                changed = true;
            }
        }
        if changed {
            self.hidden.sort_unstable();
        }
        changed
    }

    /// 列名（**数据列序**；侧栏列结构列表读它，借读不拷）
    pub fn columns(&self) -> &[String] {
        &self.columns
    }

    /// Ctrl/Cmd 点击列头时增删一个字段选择；返回点击后是否处于选中态。
    pub fn toggle_header_column(&mut self, data_col: usize) -> bool {
        if data_col >= self.columns.len() {
            return false;
        }
        match self.header_columns.binary_search(&data_col) {
            Ok(pos) => {
                self.header_columns.remove(pos);
                false
            }
            Err(pos) => {
                self.header_columns.insert(pos, data_col);
                true
            }
        }
    }

    /// 替换 Ctrl/Cmd 列头多选集合（测试 / 宿主状态同步用）。
    pub fn set_header_columns(&mut self, columns: Vec<usize>) {
        self.header_columns = columns;
        self.header_columns.retain(|col| *col < self.columns.len());
        self.header_columns.sort_unstable();
        self.header_columns.dedup();
    }

    /// 清空 Ctrl/Cmd 列头多选集合。
    pub fn clear_header_columns(&mut self) {
        self.header_columns.clear();
    }

    /// 当前 Ctrl/Cmd 选中的数据列（按数据列号升序）。
    pub fn header_columns(&self) -> &[usize] {
        &self.header_columns
    }

    /// 列头是否在 Ctrl/Cmd 多选集合中。
    pub fn is_header_column_selected(&self, data_col: usize) -> bool {
        self.header_columns.binary_search(&data_col).is_ok()
    }

    /// 复制字段名时的列选择优先级：Ctrl 多选集合 → 当前焦点列 → 全部可见列。
    ///
    /// 多选集合按当前显示序输出，并排除已隐藏列；隐藏是在选中后发生时不复制不可见字段。
    pub fn copy_name_columns(&self, current_data_col: Option<usize>) -> Vec<usize> {
        let visible = self.view_column_indices();
        if !self.header_columns.is_empty() {
            return visible
                .into_iter()
                .filter(|col| self.header_columns.binary_search(col).is_ok())
                .collect();
        }
        if let Some(col) = current_data_col
            && visible.contains(&col)
        {
            return vec![col];
        }
        visible
    }

    /// 同 [`Self::copy_name_columns`]，直接返回字段名。
    pub fn copy_column_names_for(&self, current_data_col: Option<usize>) -> Vec<String> {
        self.copy_name_columns(current_data_col)
            .into_iter()
            .filter_map(|col| self.columns.get(col).cloned())
            .collect()
    }

    /// 每列类型（与 [`Self::columns`] 同序；空 = 这份结果没带类型）
    pub fn column_types(&self) -> &[Option<ColumnType>] {
        &self.column_types
    }

    /// 列统计：网格本地算完转交宿主钩子开弹层（列头菜单与列浏览器清单共用同一条路）。
    /// 没接钩子 = 静默返回（与现有「没接钩子就不摆入口」口径一致；清单菜单上这一项
    /// 只在钩子存在时生成，见 [`crate::grid::column_browser_menu_items`] 的使用方）。
    pub fn fire_column_stats(&self, column: usize, app: &mut App) {
        let Some(hook) = self.on_column_stats.clone() else {
            return;
        };
        let name = self.columns.get(column).cloned().unwrap_or_default();
        let text = stats_lines(&self.column_stats_matrix(column)).join("\n");
        hook(name, text, app);
    }

    /// 列统计菜单载荷（列浏览器清单菜单构造期用）：钩子 + 列名 + 统计文本一次取好，
    /// 点击时直接 `hook(name, text, app)`——不经过 `grid_entity.update` 闭包，
    /// 避免闭包内二次可变借用 `app`（与列头菜单 L2241 同一条范式）。没接钩子 = `None`。
    pub fn column_stats_payload(&self, column: usize) -> Option<(ColumnStatsHook, String, String)> {
        let hook = self.on_column_stats.clone()?;
        let name = self.columns.get(column).cloned().unwrap_or_default();
        let text = stats_lines(&self.column_stats_matrix(column)).join("\n");
        Some((hook, name, text))
    }

    // ---------- 【P2-4】单行转置（只读视图，DBeaver 式） ----------

    /// 开 / 关转置视图。`row` 为要竖排的数据行（越界自动夹取）；
    /// 关掉后原网格原样回来（排序 / 冻结 / 隐藏都没动过）。
    ///
    /// `row` 是**视图行号**（含本地行区段）：内部折成行身份存下，后续筛选 / 排序改了
    /// 视图序列，转置锚定的仍是原来那一行（底层行号 / 本地行 id 不随序列滑移）。
    pub fn set_transposed(&mut self, transposed: bool, row: usize) {
        self.transposed = transposed;
        if transposed {
            self.transpose_row = self.resolve_transpose_ref(row);
        }
    }

    /// 转置行导航：切到另一行（按视图行号夹取到视图序列末位后折成身份）
    pub fn set_transpose_row(&mut self, row: usize) {
        self.transpose_row = self.resolve_transpose_ref(row);
    }

    /// 视图行号夹取到当前视图序列内并折成行身份；空序列兜底 `RowRef::Data(0)`。
    pub(crate) fn resolve_transpose_ref(&self, view_row: usize) -> RowRef {
        let clamped = view_row.min(self.view_len().saturating_sub(1));
        self.row_ref(clamped).unwrap_or(RowRef::Data(0))
    }

    /// 当前是否处于转置视图
    pub fn is_transposed(&self) -> bool {
        self.transposed
    }

    /// 当前转置锚定的行身份（导航 / 测试读它；底层行 / 本地行两类都可能）
    pub fn transpose_row(&self) -> RowRef {
        self.transpose_row
    }

    /// 转置投影的数据列（显示序 × 跳过隐藏列——转置也只投影用户看得见的列）
    pub(crate) fn transpose_columns(&self) -> Vec<usize> {
        self.view_column_indices()
    }

    /// 转置视图的单元格：第 1 列 = 原列名，第 2 列 = 锚定行该列的值
    /// （`#` 行号槽不是数据，返回 `None`）；锚定本地行时从本地快照取值。
    pub(crate) fn transpose_cell(&self, row_ix: usize, col_ix: usize) -> Option<Cow<'_, str>> {
        if Self::is_row_number(col_ix) {
            return None;
        }
        let data_col = *self.transpose_columns().get(row_ix)?;
        match col_ix {
            1 => self
                .columns
                .get(data_col)
                .map(|name| Cow::Borrowed(name.as_str())),
            _ => match self.transpose_row {
                RowRef::Data(data_ix) => {
                    // 被删底层行不进转置视图（#28-B1 排除矩阵：转置排除被删行）
                    if self
                        .local
                        .as_ref()
                        .is_some_and(|set| set.is_deleted(data_ix))
                    {
                        return None;
                    }
                    // 【所有权 C4】编辑 overlay 优先（转置只读、不能编辑；已改的值仍要显示新值）
                    if let Some(value) = self.edits.get(&(data_ix, data_col)) {
                        return Some(match value {
                            None => Cow::Borrowed(""),
                            Some(value) => Cow::Owned(value.as_text()),
                        });
                    }
                    self.data_text_cow(data_ix, data_col)
                }
                RowRef::Local(id) => self.local_cell(id, data_col).map(Cow::Borrowed),
                // 【刀3】转置视图的行是「字段」，数组子行在转置里没有位置
                RowRef::ArrayChild { .. } => None,
            },
        }
    }

    /// 列序缓存重建：把 `display_order`（列名序）折算成数据列下标序。
    ///
    /// `display_order` 里出现但本份结果没有的列名（上一份结果残留）跳过；
    /// 本份结果里没进 `display_order` 的列（新出现的列）按数据序补在末尾——
    /// 与拖拽 / 持久化恢复的「不猜」口径一致。
    pub(crate) fn rebuild_column_order(&mut self) {
        let mut cache: Vec<usize> = Vec::with_capacity(self.columns.len());
        let mut used = vec![false; self.columns.len()];
        for name in &self.display_order {
            if let Some(index) = self.columns.iter().position(|c| c == name)
                && !used[index]
            {
                used[index] = true;
                cache.push(index);
            }
        }
        for (index, taken) in used.iter().enumerate() {
            if !taken {
                cache.push(index);
            }
        }
        self.order_cache = cache;
    }

    /// 可见数据列序 → 数据列序（跳过隐藏列，**按列序缓存**走）。
    ///
    /// 组件给的下标是「用户看着的那一列」（不含 `#` 行号槽），而数据、类型、注释、
    /// 冻结都按**数据列**存——中间隔着隐藏列与用户拖出来的列序，换算必须过这里。
    /// 面板列浏览器联动（网格选中格 → 清单选中列）同样走它。
    pub fn data_column(&self, view_col: usize) -> usize {
        self.data_column_checked(view_col).unwrap_or(0)
    }

    /// 同 [`Self::data_column`]，但越界返回 `None`（表头类型标签这类要区分
    /// 「第 0 列」与「根本没有这一列」的路径走这里）
    pub fn data_column_checked(&self, view_col: usize) -> Option<usize> {
        self.order_cache
            .iter()
            .copied()
            .filter(|data| !self.is_hidden_column(*data))
            .nth(view_col)
    }

    /// 数据列序 → 可见数据列序（该列被隐藏 = `None`；清单双击定位网格用）
    pub fn view_column(&self, data_col: usize) -> Option<usize> {
        if self.is_hidden_column(data_col) {
            return None;
        }
        self.order_cache
            .iter()
            .copied()
            .enumerate()
            .filter(|(_, data)| !self.is_hidden_column(*data))
            .position(|(_, data)| data == data_col)
    }

    /// 可见列的数据列下标序：**用户显示序**（[`Self::order_cache`]）× 跳过隐藏列。
    ///
    /// 这是"用户看到的列序"的唯一来源：渲染走 `data_column` 逐格换算，复制 / 文本视图 /
    /// 列名清单走这里一次取全。数据永远按逻辑序存——列序只活在视图层。
    pub fn view_column_indices(&self) -> Vec<usize> {
        self.order_cache
            .iter()
            .copied()
            .filter(|data| !self.is_hidden_column(*data))
            .collect()
    }

    /// 【E】导出列序：**全部列按用户显示序**（隐藏列也在内，只调序不删列）。
    ///
    /// 与 [`Self::view_column_indices`] 的区别只在于是否跳过隐藏列：导出按产品口径
    /// "隐藏列仍导出"，所以这里直接给 `order_cache` 的全量顺序。
    pub fn ordered_column_indices(&self) -> Vec<usize> {
        self.order_cache.clone()
    }

    /// 设置显示序（列名序；空 = 数据序）。
    ///
    /// **只改视图映射**：`columns` / `rows` 一律不动。未知列名由
    /// [`Self::rebuild_column_order`] 跳过，`order` 里没提到的列按数据序补在末尾
    /// ——与拖拽、持久化恢复同一套「不猜」口径。
    pub fn set_display_order(&mut self, order: Vec<String>) {
        self.display_order = order;
        self.rebuild_column_order();
    }

    /// 把左、右固定集合收敛成当前完整显示序上的连续前缀和后缀（隐藏列仍计入完整列序）。
    pub(crate) fn normalize_frozen_sides(&mut self) {
        let left_len = self
            .order_cache
            .iter()
            .take_while(|data_col| self.frozen.contains(data_col))
            .count();
        self.frozen = self.order_cache[..left_len].to_vec();

        let available = self.order_cache.len().saturating_sub(left_len);
        let right_len = self
            .order_cache
            .iter()
            .rev()
            .take(available)
            .take_while(|data_col| self.frozen_right.contains(data_col))
            .count();
        let right_start = self.order_cache.len() - right_len;
        self.frozen_right = self.order_cache[right_start..].to_vec();
    }

    /// 列拖拽后按原左/右固定列数量保留几何组；固定是显示位置，不跟随被拖走的列身份。
    pub(crate) fn retain_frozen_counts(&mut self, left_count: usize, right_count: usize) {
        let total = self.order_cache.len();
        if total == 0 {
            self.frozen.clear();
            self.frozen_right.clear();
            return;
        }

        let left_count = left_count.min(total);
        self.frozen = self.order_cache[..left_count].to_vec();

        let right_count = right_count.min(total - left_count);
        let right_start = total - right_count;
        self.frozen_right = self.order_cache[right_start..].to_vec();
    }

    /// 可见列上的左固定前缀长度；gpui-kit 要求左固定列连续位于表格前部。
    pub fn frozen_visible_prefix_len(&self) -> usize {
        self.view_column_indices()
            .iter()
            .take_while(|data_col| self.frozen.contains(data_col))
            .count()
    }

    /// 可见列上的右固定后缀长度；gpui-kit 要求右固定列连续位于表格后部。
    pub fn frozen_visible_suffix_len(&self) -> usize {
        self.view_column_indices()
            .iter()
            .rev()
            .take_while(|data_col| self.frozen_right.contains(data_col))
            .count()
    }

    /// 组件视图列（不含行号槽）是否位于左固定前缀内。
    pub fn is_visible_frozen(&self, view_col: usize) -> bool {
        view_col < self.frozen_visible_prefix_len()
    }

    /// 组件视图列（不含行号槽）是否位于右固定后缀内。
    pub fn is_visible_frozen_right(&self, view_col: usize) -> bool {
        let visible_count = self.view_column_indices().len();
        let right_len = self.frozen_visible_suffix_len();
        right_len > 0 && view_col >= visible_count - right_len
    }

    /// 当前列是否属于右固定组。
    pub fn is_right_frozen(&self, column: usize) -> bool {
        self.frozen_right.contains(&column)
    }

    /// “冻结至此列”是否会与右固定后缀相交。相交时禁止静默改写用户已经摆好的右组。
    pub fn can_freeze_through(&self, column: usize) -> bool {
        let Some(position) = self
            .order_cache
            .iter()
            .position(|data_col| *data_col == column)
        else {
            return false;
        };
        if self.frozen_right.is_empty() {
            return true;
        }
        let right_len = self
            .order_cache
            .iter()
            .rev()
            .take_while(|data_col| self.frozen_right.contains(data_col))
            .count();
        position + 1 < self.order_cache.len() - right_len
    }

    /// 列头/列浏览器菜单中“冻结至此列”的文案；到达左前缀边界时给出取消动作。
    pub fn freeze_menu_label(&self, column: usize, column_name: &str) -> String {
        let Some(view_col) = self.view_column(column) else {
            return format!("冻结至「{column_name}」");
        };
        let prefix_len = self.frozen_visible_prefix_len();
        if prefix_len > 0 && view_col + 1 == prefix_len {
            "取消左侧冻结".to_string()
        } else {
            format!("冻结至「{column_name}」")
        }
    }

    /// 把当前列移动并加入左/右边缘固定组。取消固定时不恢复原位置：移动后的顺序就是用户布局。
    pub fn pin_column_to_edge(&mut self, column: usize, right: bool) -> bool {
        let Some(position) = self
            .order_cache
            .iter()
            .position(|data_col| *data_col == column)
        else {
            return false;
        };

        let mut order = self.order_cache.clone();
        order.remove(position);
        let group = if right {
            &self.frozen_right
        } else {
            &self.frozen
        };
        let anchor = order.iter().rposition(|data_col| group.contains(data_col));
        let insert_at = match anchor {
            Some(index) => index + 1,
            None if right => order.len(),
            None => 0,
        };
        order.insert(insert_at, column);

        self.order_cache = order;
        self.display_order = self
            .order_cache
            .iter()
            .filter_map(|data_col| self.columns.get(*data_col).cloned())
            .collect();

        self.frozen.retain(|data_col| *data_col != column);
        self.frozen_right.retain(|data_col| *data_col != column);
        if right {
            self.frozen_right.push(column);
        } else {
            self.frozen.push(column);
        }
        self.normalize_frozen_sides();
        true
    }

    /// 清空右固定组，但保留当前列序。
    pub fn unfreeze_right_columns(&mut self) -> bool {
        if self.frozen_right.is_empty() {
            return false;
        }
        self.frozen_right.clear();
        true
    }

    /// 列设置弹窗的勾选入口：右组是连续后缀，取消其中任意一列都按“取消右固定组”处理；
    /// 左前缀仍沿用“冻结至此列 / 边界取消”的语义。
    pub fn toggle_column_frozen(&mut self, column: usize) -> bool {
        if self.is_right_frozen(column) {
            self.unfreeze_right_columns();
            return false;
        }
        self.toggle_freeze(column)
    }

    /// 冻结到指定数据列在完整显示序中的位置；再次点击当前左前缀末列则取消左固定。
    ///
    /// 若目标前缀会覆盖右固定后缀，则不改动状态并返回 `false`；调用方应禁用该入口。
    pub fn toggle_freeze(&mut self, column: usize) -> bool {
        let Some(position) = self
            .order_cache
            .iter()
            .position(|data_col| *data_col == column)
        else {
            return false;
        };
        if !self.can_freeze_through(column) {
            return self.is_frozen(column);
        }

        let prefix_len = self
            .order_cache
            .iter()
            .take_while(|data_col| self.frozen.contains(data_col))
            .count();
        let is_prefix_end = self.frozen.contains(&column) && position + 1 == prefix_len;
        if is_prefix_end {
            self.frozen.clear();
            false
        } else {
            self.frozen = self.order_cache[..=position].to_vec();
            self.normalize_frozen_sides();
            true
        }
    }

    /// 当前顶部冻结行数。
    pub fn frozen_rows(&self) -> usize {
        self.frozen_rows
    }

    /// 设置顶部冻结行数（自动收敛到当前视图行数）。
    pub fn set_frozen_rows(&mut self, count: usize) {
        self.frozen_rows = count.min(self.view_len());
    }

    /// 冻结到第 `row + 1` 个视图行。
    pub fn freeze_rows_through(&mut self, row: usize) {
        self.set_frozen_rows(row.saturating_add(1));
    }

    /// 取消顶部行冻结。
    pub fn unfreeze_rows(&mut self) {
        self.frozen_rows = 0;
    }

    /// 【B15】设置本地筛选词（空 = 不筛）；只改视图行序，不重查
    pub fn set_filter(&mut self, filter: impl Into<String>) {
        self.filter = filter.into();
        self.rebuild_view_rows();
    }

    /// 【B15】当前筛选词（面板与导出要用同一份真值）
    pub fn filter(&self) -> &str {
        &self.filter
    }

    /// 【结果内查找】开关「只显示匹配行」：`Some(词)` + 口径开、`None` 关。
    ///
    /// 与 [`Self::set_filter`] 分开存的理由见 `find_filter` 字段注释——筛词是用户的，
    /// 这里只是查找栏的临时态。词只做 `trim`（**不小写化**：正则里 `[A-Z]` / `\D`
    /// 会失真），三个开关一起进比较：改口径也算「变了」，要重排视图行序。
    /// 只改视图行序，不重查；同词同口径再设不重建（开关反复点不炸）。
    pub fn set_find_filter(&mut self, needle: Option<String>, criteria: FindCriteria) {
        let next = needle
            .map(|needle| needle.trim().to_string())
            .filter(|needle| !needle.is_empty())
            .map(|needle| FindFilter { needle, criteria });
        if self.find_filter == next {
            return;
        }
        self.find_filter = next;
        self.rebuild_view_rows();
    }

    /// 【结果内查找】当前临时过滤词（`None` = 不过滤）
    pub fn find_filter(&self) -> Option<&str> {
        self.find_filter.as_ref().map(|find| find.needle.as_str())
    }

    /// 【B15】筛选后的行（导出跟随筛选：原型 §5.5 的口径）
    /// 文本视图序列：底层未删行 + 本地行（#28-B1 拍板 D2：文本视图纳入本地行、排除被删行）。
    /// 隐藏列投影在调用方（[`Self::text_presentation`]）。
    pub fn visible_rows(&self) -> Vec<Vec<String>> {
        (0..self.view_len())
            .filter_map(|view_ix| match self.row_ref(view_ix)? {
                RowRef::Data(data_ix) => {
                    if self
                        .local
                        .as_ref()
                        .is_some_and(|set| set.is_deleted(data_ix))
                    {
                        return None;
                    }
                    self.data_row_text(data_ix)
                }
                RowRef::Local(id) => self
                    .local
                    .as_ref()
                    .and_then(|set| set.local_row(id))
                    .map(|row| row.cells.clone()),
                // 【刀3】文本视图 / 整份 TSV 是「一行数据一条」，数组子行不铺进来
                // （子行只在网格里显示；对齐 DBeaver 的复制 / 导出只认数据行）
                RowRef::ArrayChild { .. } => None,
            })
            .collect()
    }

    /// 导出序列：只含底层未删行——本地行不进任何导出档、被删行排除（#28-B1 排除矩阵）。
    /// 与 [`Self::visible_rows`] 的差别只在本地行是否纳入。
    pub fn visible_rows_for_export(&self) -> Vec<Vec<String>> {
        (0..self.view_len())
            .filter_map(|view_ix| {
                let data_ix = self.data_row(view_ix)?;
                if self
                    .local
                    .as_ref()
                    .is_some_and(|set| set.is_deleted(data_ix))
                {
                    return None;
                }
                self.data_row_text(data_ix)
            })
            .collect()
    }

    /// 导出序列的底层行下标（与 [`Self::visible_rows_for_export`] 同序、同一条排除矩阵）
    ///
    /// 导出编码要拿它去查 NULL 真值位图（位图按**整份结果**的行号索引）：筛选 / 删行
    /// 之后导出的行序与结果行序不再相等，只给文本矩阵会让位图错位。
    pub fn export_row_indices(&self) -> Vec<usize> {
        (0..self.view_len())
            .filter_map(|view_ix| {
                let data_ix = self.data_row(view_ix)?;
                if self
                    .local
                    .as_ref()
                    .is_some_and(|set| set.is_deleted(data_ix))
                {
                    return None;
                }
                Some(data_ix)
            })
            .collect()
    }

    /// 【元数据】列注释访问器（与 `columns` 同序；空 = 这份结果没报注释）。
    /// 面板右栏「元数据」页用它画来源表 / 来源列 / 注释 / 类型 / 可空 / 默认值。
    pub fn column_annotations(&self) -> &[Option<ColumnAnnotation>] {
        &self.column_annotations
    }

    /// 【呈现】文本视图：当前结果拼成 TSV 纯文本（DBeaver「显示方式 → 文本」）。
    ///
    /// 列头 = 可见数据列名；行 = `visible_rows()`（已滤筛选 / 排序）按可见列取。
    /// 约定与导出一致：NULL 原样输出、Tab 分隔、行末不带 `\t`。隐藏列不参与。
    /// 文本视图的整份 TSV（可见列头 + 可见行；隐藏列不参与；行序随筛选 / 排序）。
    /// **缓存版**：指纹命中直接复用上次结果（bench：50k×8 一次拼 ~120ms，若每次
    /// 渲染都重拼，动画 / 滚动期间会卡住 UI——用户"点击文本半天才出来"即此）。
    /// 指纹变化（排序 / 筛选 / 隐藏 / 行数）自动失效；内容型变更（set_data /
    /// set_local_snapshot）在入口显式清缓存。
    pub fn text_presentation(&self) -> String {
        let fp = TextFingerprint {
            col_count: self.columns.len(),
            view_len: self.view_len(),
            hidden: self.hidden.clone(),
            order: self.order_cache.clone(),
            filter: self.filter.clone(),
            column_filter: self.column_filter.clone(),
            sort: self.sort,
        };
        if let Some((cached_fp, text)) = &*self.text_cache.borrow()
            && cached_fp == &fp
        {
            return text.clone();
        }
        let text = self.compute_text_presentation();
        *self.text_cache.borrow_mut() = Some((fp, text.clone()));
        text
    }

    /// 【文本视图】TSV 拼接本体（`text_presentation` 缓存未命中时调用）
    ///
    /// 列序 / 列名取 [`Self::view_column_indices`]（显示序 × 跳过隐藏列）；行按视图行序
    /// 逐行投影，**不整行克隆**（文本视图是边界物化，只物化输出串本身）。
    pub(crate) fn compute_text_presentation(&self) -> String {
        let visible = self.view_column_indices();
        let header: Vec<&str> = visible
            .iter()
            .map(|col| self.columns[*col].as_str())
            .collect();
        let mut lines = vec![header.join("\t")];
        for view_ix in 0..self.view_len() {
            let Some(reference) = self.row_ref(view_ix) else {
                continue;
            };
            let cells: Vec<Cow<'_, str>> = match reference {
                RowRef::Data(data_ix) => {
                    if self
                        .local
                        .as_ref()
                        .is_some_and(|set| set.is_deleted(data_ix))
                    {
                        continue;
                    }
                    visible
                        .iter()
                        .filter_map(|col| self.data_text_cow(data_ix, *col))
                        .collect()
                }
                RowRef::Local(id) => match self.local.as_ref().and_then(|set| set.local_row(id)) {
                    Some(row) => visible
                        .iter()
                        .filter_map(|col| row.cells.get(*col))
                        .map(|text| Cow::Borrowed(text.as_str()))
                        .collect(),
                    None => continue,
                },
                // 【刀3】文本视图 / 整份 TSV 是「一行数据一条」，数组子行不铺进来
                RowRef::ArrayChild { .. } => continue,
            };
            lines.push(cells.join("\t"));
        }
        lines.join("\n")
    }

    /// 工具栏整份复制（#28-B1 拍板 D7）：**全列**、底层未删行 + 本地行、排除被删行。
    ///
    /// 返回 `(TSV 文本, 数据行数)`，计数与文本同一口径；不再走 `entry.to_tsv()` 全量底层行
    /// （那条路既漏本地行、又把被删行拷走）。表头一行 + 数据行，Tab 分隔、行末不带 `\t`。
    /// 列序 = 用户显示序（[`Self::view_column_indices`]），与网格/文本视图同一份口径。
    pub fn active_result_tsv(&self) -> (String, usize) {
        let visible = self.view_column_indices();
        let header: Vec<&str> = visible
            .iter()
            .map(|col| self.columns[*col].as_str())
            .collect();
        let mut lines = vec![header.join("\t")];
        let mut count = 0usize;
        for view_ix in 0..self.view_len() {
            let Some(reference) = self.row_ref(view_ix) else {
                continue;
            };
            let cells: Vec<Cow<'_, str>> = match reference {
                RowRef::Data(data_ix) => {
                    if self
                        .local
                        .as_ref()
                        .is_some_and(|set| set.is_deleted(data_ix))
                    {
                        continue;
                    }
                    match self.data_cells(data_ix) {
                        Some(row) => visible
                            .iter()
                            .filter_map(|col| row.get(*col))
                            .map(|value| Cow::Owned(value.as_text()))
                            .collect(),
                        None => continue,
                    }
                }
                RowRef::Local(id) => match self.local.as_ref().and_then(|set| set.local_row(id)) {
                    Some(row) => visible
                        .iter()
                        .filter_map(|col| row.cells.get(*col))
                        .map(|text| Cow::Borrowed(text.as_str()))
                        .collect(),
                    None => continue,
                },
                // 【刀3】子行不参与整份复制
                RowRef::ArrayChild { .. } => continue,
            };
            lines.push(tsv_line(&cells));
            count += 1;
        }
        (lines.join("\n"), count)
    }

    /// 当前表头排序状态（数据列下标，是否降序）。
    ///
    /// 源库排序重查完成后优先返回服务端状态；否则回退到本地视图排序。
    pub fn sort_state(&self) -> Option<(usize, bool)> {
        self.server_sort.or(self.sort)
    }

    /// 按列名回填源库排序状态；列已不存在时清空，避免图标指到另一列。
    ///
    /// 这是纯展示态：行顺序已经由源库 `ORDER BY` 决定，这里不能再触发本地排序。
    pub fn apply_server_sort_name(&mut self, column: &str, descending: bool) {
        let index = self.columns.iter().position(|name| name == column);
        self.server_sort = index.map(|index| (index, descending));
    }

    /// 清空服务端排序展示态。
    pub fn clear_server_sort(&mut self) {
        self.server_sort = None;
    }

    /// 排序请求已发出：按数据列名暂存，等下一份结果替换时恢复图标。
    ///
    /// `sort = None` 表示取消排序；取消成功后 `set_data` 自身会清空旧状态，因此不需要暂存。
    pub fn arm_server_sort_request(&mut self, sort: Option<(usize, bool)>) {
        self.pending_server_sort = sort.and_then(|(index, descending)| {
            self.columns
                .get(index)
                .cloned()
                .map(|column| (column, descending))
        });
    }

    /// 【B15】应用本地排序（`None` = 回原顺序）；本地数据视图使用。
    pub fn apply_sort(&mut self, sort: Option<(usize, bool)>) {
        // 显式本地排序与服务端排序是两种互斥的数据顺序；本地重排时不能继续显示旧源库图标。
        self.server_sort = None;
        self.sort = sort;
        self.rebuild_view_rows();
    }

    /// 【排序】取消当前本地排序（对齐 DBeaver 排序 `NONE`；只回原顺序，不下发源库重查）
    pub fn clear_sort(&mut self) {
        self.apply_sort(None);
    }

    /// 【B15】重算视图行序（筛选 → 排序；数据不动）
    ///
    /// 行身份两类：`RowRef::Data` 底层未删行、`RowRef::Local` 本地行。
    /// - 全局词 / 列级筛选对两类行都生效（命中才出现）；
    /// - 列排序**只作用底层行**（#28-B1 拍板 D1）：本地行不参与比较，始终登记序追加在
    ///   底层区段末尾；
    /// - 被删底层行不在此排除——网格内保留灰显删除线可见（排除序列供统计 / 分组 / 导出 /
    ///   复制出口使用，那是另一套序列，见 B5 批次）。
    pub(crate) fn rebuild_view_rows(&mut self) {
        let filter = self.filter.trim().to_lowercase();
        // 既没筛选也没排序：视图行序就是基准序列——**不物化**那份映射（`None` 即恒等）。
        // 入库 / 切结果集时这一步占了整一轮逐行工作，而绝大多数时候根本用不上。
        if filter.is_empty()
            && self.column_filter.is_none()
            && self.sort.is_none()
            && self.find_filter.is_none()
            // 【刀3】有展开的数组就得物化：子行是插进视图序列的行，恒等映射表达不了
            && self.expanded_arrays.is_empty()
        {
            self.view_rows = None;
            return;
        }
        // 底层行：全局筛选词（所有列包含匹配）与列级筛选（单列包含匹配）**叠加取交集**：
        // 一个词卡所有列，一个值卡一列，同时生效时行要两个都过。被删底层行不进筛选 /
        // 排序序列（#28-B1 排除矩阵：筛选命中、列排序都排除被删行；网格内灰显删除线保留可见）。
        // 查找栏的「只显示匹配行」是**第三层**（`find_filter`），同样取交集。
        // 匹配器只建一次：正则模式下逐格编译会把整轮扫描拖垮。
        let find_matcher = self
            .find_filter
            .as_ref()
            .map(|find| FindMatcher::new(find.criteria, &find.needle));
        let mut data: Vec<usize> = match &self.source {
            // 【D1a-3d】落表档：筛选 / 排序下推到本地 spill 表，不把全量行搬回 Rust
            Some(source) if source.is_spilled() => {
                self.spill_view_data(&filter, find_matcher.as_ref())
            }
            _ => (0..self.data_len())
                .filter(|ix| {
                    !self.local.as_ref().is_some_and(|set| set.is_deleted(*ix))
                        && (filter.is_empty() || self.row_matches(*ix, &filter))
                        && self.column_filter_matches(*ix)
                        && find_matcher
                            .as_ref()
                            .is_none_or(|matcher| self.row_matches_find(*ix, matcher))
                })
                .collect(),
        };
        // 落表档的排序已在 SQL 侧完成（`row_ids_ordered`），这里不再比较
        if !self.source.as_ref().is_some_and(RowSource::is_spilled)
            && let Some((column, descending)) = self.sort
        {
            // 稳定排序：同值时按原顺序（用数据行号做 tie-break，与快排的不稳定性无关）
            data.sort_by(|left, right| {
                let ordering = self.compare_rows(*left, *right, column);
                let ordering = if descending {
                    ordering.reverse()
                } else {
                    ordering
                };
                ordering.then(left.cmp(right))
            });
        }
        let mut view: Vec<RowRef> = data.into_iter().map(RowRef::Data).collect();
        // 本地行：命中筛选才出现，不参与排序，按登记序追加在底层区段末尾
        if let Some(local) = &self.local {
            for row in local.local_rows() {
                if (filter.is_empty() || self.local_row_matches(row, &filter))
                    && self.local_column_filter_matches(row)
                    && find_matcher
                        .as_ref()
                        .is_none_or(|matcher| self.local_row_matches_find(row, matcher))
                {
                    view.push(RowRef::Local(row.id));
                }
            }
        }
        let view = self.with_array_children(view);
        self.view_rows = Some(view);
    }

    /// 【D1a-3d】落表档的视图行序：筛选 / 排序全部下推到本地 spill 表，只回 rowid。
    ///
    /// - 列级筛选 → `row_ids_matching`（单列包含）；全局筛选词 → `row_ids_matching_any`
    ///   （全列 OR 包含）；两者与内存档同口径（小写后子串、通配符按字面）。
    /// - 排序 → `row_ids_ordered`（DuckDB collation、NULL 恒置底），再与筛选集合取交——
    ///   顺序取自排序结果，成员资格取自筛选结果。
    /// - 「结果内查找」（正则 / 全词）**不下推**：它只在 SQL 筛出来的候选集上物化判定，
    ///   属于边界物化，不会为一次查找把整表搬回 Rust。
    /// - 本地删除照样排除（删除是本地状态，SQL 看不到）。
    fn spill_view_data(&self, filter: &str, find_matcher: Option<&FindMatcher>) -> Vec<usize> {
        let Some(source) = &self.source else {
            return Vec::new();
        };
        let Some(spill) = source.spill() else {
            return Vec::new();
        };
        let mut ids: Vec<usize> = if let Some((column, value)) = &self.column_filter {
            spill.row_ids_matching(*column, value).unwrap_or_default()
        } else if filter.is_empty() {
            // 没有筛选词：先给全量号（8 B/行，仍是元数据，不是行数据）
            (0..source.len()).collect()
        } else {
            spill.row_ids_matching_any(filter).unwrap_or_default()
        };
        if let Some(local) = &self.local {
            ids.retain(|ix| !local.is_deleted(*ix));
        }
        if let Some(matcher) = find_matcher {
            let rows = source.rows_at(&ids).unwrap_or_default();
            ids = ids
                .into_iter()
                .zip(rows)
                .filter(|(_, row)| {
                    row.as_ref()
                        .is_some_and(|cells| self.row_slice_matches_find(cells, matcher))
                })
                .map(|(ix, _)| ix)
                .collect();
        }
        if let Some((column, descending)) = self.sort {
            // 列号越界（如结果换了列）就放弃下推，至少不产出错序
            if column < spill.column_count() {
                let ordered = spill
                    .row_ids_ordered(column, descending)
                    .unwrap_or_default();
                let keep: HashSet<usize> = ids.into_iter().collect();
                ids = ordered.into_iter().filter(|ix| keep.contains(ix)).collect();
            }
        }
        ids
    }

    /// 【结果内查找】按一行的切片判匹配器（落表档候选集物化后判定）
    fn row_slice_matches_find(&self, cells: &[CellValue], matcher: &FindMatcher) -> bool {
        cells.iter().any(|cell| matcher.matches(&cell_text(cell)))
    }

    /// 把展开的数组元素铺成子行插进视图序列（**支持逐级嵌套**）
    ///
    /// 对齐 DBeaver `LightGrid.collectNestedRows:516-543`：父行之后铺它的子行，每个
    /// 子行**自己若又展开着**就紧接着递归铺它的子行（真值那边是 `level + 1` 的递归，
    /// `GridRowNested` 记父链）。本仓的层级在展开条目里（`ArrayExpansion.path`）。
    ///
    /// 铺平顺序：每个父底层行下，顶层条目按（列号, 元素下标）排；然后逐个元素铺行，
    /// 元素下挂着的深层条目紧跟其后递归铺。`sub_index` 只在**顶层子行**之间累加
    /// （行号 `1.1` / `1.2`；多列同时展开时继续累加，不会两列都从 `1.1` 起——沿用本仓
    /// 既有取舍，真值按纯路径拼会重复）。深层子行的行号挂在所属顶层子行之下
    /// （`1.1.1`），所以它们不占顶层编号。
    ///
    /// 本地行不产出子行（本地行的数组值不进解析口径，登记序追加在末尾的语义不变）。
    fn with_array_children(&mut self, view: Vec<RowRef>) -> Vec<RowRef> {
        if self.expanded_arrays.is_empty() {
            return view;
        }
        let mut out = Vec::with_capacity(view.len());
        for reference in view {
            out.push(reference);
            let RowRef::Data(row) = reference else {
                continue;
            };
            // 该行的顶层条目（`path` 为空），按（列号, 元素下标）排——多列同时展开时
            // 子行块按列序出现（真值 `collectNestedRows` 也是先整列再下一列）
            let mut tops: Vec<usize> = self
                .expanded_arrays
                .iter()
                .enumerate()
                .filter(|(_, expansion)| expansion.row == row && expansion.path.is_empty())
                .map(|(key, _)| key)
                .collect();
            tops.sort_by_key(|key| self.expanded_arrays[*key].column);
            let mut sub_index = 0usize;
            for key in tops {
                let count = self.expanded_arrays[key].values.len();
                for index in 0..count {
                    self.expanded_arrays[key].top_no = sub_index;
                    out.push(RowRef::ArrayChild {
                        key,
                        index,
                        sub_index,
                    });
                    sub_index += 1;
                    self.push_nested_children(&mut out, key, index);
                }
            }
        }
        out
    }

    /// 递归铺「某个子行自己又展开」的一层（真值 `collectNestedRows` 的 `level + 1`）
    fn push_nested_children(
        &mut self,
        out: &mut Vec<RowRef>,
        parent_key: usize,
        parent_index: usize,
    ) {
        let (row, column) = (
            self.expanded_arrays[parent_key].row,
            self.expanded_arrays[parent_key].column,
        );
        let mut parent_path = self.expanded_arrays[parent_key].path.clone();
        parent_path.push(parent_index);
        let Some(key) = self.expanded_arrays.iter().position(|expansion| {
            expansion.row == row && expansion.column == column && expansion.path == parent_path
        }) else {
            return;
        };
        let top_no = self.expanded_arrays[parent_key].top_no;
        self.expanded_arrays[key].top_no = top_no;
        let count = self.expanded_arrays[key].values.len();
        for index in 0..count {
            // 深层子行的 `sub_index` 是组内序号（行号不用它，行号走 path）；
            // 这里仍填 `index` 以便同一套结构在铺平链路里保持自洽
            out.push(RowRef::ArrayChild {
                key,
                index,
                sub_index: index,
            });
            self.push_nested_children(out, key, index);
        }
    }

    /// 行号槽的显示文本：数据行 / 本地行 = **数据行序号**（子行不占号）；数组子行 = `父序.子序`
    ///
    /// 口径对齐 DBeaver：展开出来的子行插在父行后，但父行与后续数据行的行号不变——
    /// 截图 2 里展开第 1 行后，紧跟的数据行仍然叫 `2`，子行才是 `1.1` / `1.2` / `1.3`
    /// （`GridRowNested.toString():64-70` 逐级 `parentRelativeIndex + "." + (relativeIndex+1)`）。
    ///
    /// 没有展开时行号就是视图序号（O(1)，与改动前完全一致）；有展开才数一遍前缀
    /// （每个父行下子行通常个位数，展开是人工动作，不会成为热路径）。
    pub(crate) fn row_label(&self, row_ix: usize) -> String {
        if self.expanded_arrays.is_empty() {
            return (row_ix + 1).to_string();
        }
        let Some(view) = self.view_rows.as_ref() else {
            return (row_ix + 1).to_string();
        };
        let Some(reference) = view.get(row_ix) else {
            return (row_ix + 1).to_string();
        };
        // 本行之前（不含）的非子行个数 = 本行的数据行序号（1 基）
        let before = view[..row_ix]
            .iter()
            .filter(|reference| !reference.is_array_child())
            .count();
        match reference {
            RowRef::ArrayChild {
                key,
                index,
                sub_index,
            } => {
                let Some(expansion) = self.expanded_arrays.get(*key) else {
                    return (before + 1).to_string();
                };
                if expansion.path.is_empty() {
                    // 顶层子行：父行号 + 组内铺平序号（多列同时展开继续累加，本仓既有取舍）
                    format!("{}.{}", before, sub_index + 1)
                } else {
                    // 更深一层：父行号 + 所属顶层子行的编号（`top_no`，跨列累加后与父行一致）
                    // + 本条目的下钻链 + 本行元素下标（真值 `GridRowNested.toString:64-70`）
                    let mut label = format!("{}.{}", before, expansion.top_no + 1);
                    for step in &expansion.path[1..] {
                        label.push('.');
                        label.push_str(&(step + 1).to_string());
                    }
                    label.push('.');
                    label.push_str(&(index + 1).to_string());
                    label
                }
            }
            _ => (before + 1).to_string(),
        }
    }

    /// 本地行是否命中全局筛选词（大小写不敏感子串，与底层行同一套口径）
    pub(crate) fn local_row_matches(&self, row: &LocalRow, needle: &str) -> bool {
        row.cells.iter().any(|cell| cell_matches(cell, needle))
    }

    /// 【筛选】本地行是否过列级筛选（单列包含匹配；没有列筛选 = 恒过）
    pub(crate) fn local_column_filter_matches(&self, row: &LocalRow) -> bool {
        match &self.column_filter {
            Some((column, value)) => row
                .cells
                .get(*column)
                .is_some_and(|cell| cell_matches(cell, value)),
            None => true,
        }
    }

    /// 【B5】两行在某列上的比较：内存档数值列取事实帧原生 `f64` 比较（避免 `"1"` 与
    /// `"1.0"` 字符串分裂、避免大整数被 parse 截断口径外的字符串误判）；任一格取不到原生
    /// 数值（NULL / 文本族 / 表档 / 无事实档）整对回退显示矩阵的 [`compare_cells`]，
    /// 不出现同一列两套排序口径混排。
    ///
    /// 【B4c】整数列先试 `column_i128`：f64 只有 53 位尾数，`2^53 + 1` 与 `2^53` 在那里
    /// 相等 —— 旧路径会把两行判成并列（顺序错，值不丢）。两侧都拿得到 i128 才按 i128 比，
    /// 否则按原 f64 / 文本口径逐级回退。
    pub(crate) fn compare_rows(
        &self,
        left: usize,
        right: usize,
        column: usize,
    ) -> std::cmp::Ordering {
        if let Some(frame) = self.fact.as_ref() {
            if let (Some(a), Some(b)) = (
                frame.column_i128(left, column),
                frame.column_i128(right, column),
            ) {
                return a.cmp(&b);
            }
            // 【S1】Decimal 列取原始 i128（同列 scale 一致，精确）；此前落 `Other`
            // 走文本序，`9.5` 会排在 `10.5` 之后。
            if let (Some(a), Some(b)) = (
                frame.column_decimal_i128(left, column),
                frame.column_decimal_i128(right, column),
            ) {
                return a.cmp(&b);
            }
            if let (Some(a), Some(b)) = (
                frame.column_number(left, column),
                frame.column_number(right, column),
            ) {
                return a.total_cmp(&b);
            }
        }
        compare_cells(self.data_cell(left, column), self.data_cell(right, column))
    }

    /// 这一行有没有单元格命中筛选词（大小写不敏感的子串，与 DBeaver 的本地筛选同类）
    pub(crate) fn row_matches(&self, row_ix: usize, needle: &str) -> bool {
        self.data_cells(row_ix)
            .is_some_and(|row| row.iter().any(|cell| cell_text_matches(cell, needle)))
    }

    /// 【筛选】这一行是否过列级筛选（单列包含匹配；没有列筛选 = 恒过）
    pub(crate) fn column_filter_matches(&self, row_ix: usize) -> bool {
        let Some((column, value)) = &self.column_filter else {
            return true;
        };
        self.data_cell(row_ix, *column)
            .is_some_and(|cell| cell_text_matches(cell, value))
    }

    /// 【结果内查找】底层行是否过给定匹配器（所有列、逐格判定）
    ///
    /// 不跳过空格：DBeaver 的判据就是 `pattern.matcher(cell).find()`，
    /// 能匹配空串的正则（如 `a*`）在空格上也应算命中。
    pub(crate) fn row_matches_find(&self, row_ix: usize, matcher: &FindMatcher) -> bool {
        self.data_cells(row_ix)
            .is_some_and(|row| row.iter().any(|cell| matcher.matches(&cell_text(cell))))
    }

    /// 【结果内查找】本地行是否过给定匹配器
    pub(crate) fn local_row_matches_find(&self, row: &LocalRow, matcher: &FindMatcher) -> bool {
        row.cells.iter().any(|cell| matcher.matches(cell))
    }

    /// 【B15】该数据列在表头上的排序标记
    ///
    /// `Default` = 可排但未排（组件库画的是“上下箭头”图标）；当前排序列才给升/降。
    pub(crate) fn sort_mark(&self, index: usize) -> ColumnSort {
        match self.sort_state() {
            Some((column, true)) if column == index => ColumnSort::Descending,
            Some((column, false)) if column == index => ColumnSort::Ascending,
            _ => ColumnSort::Default,
        }
    }

    /// 视图行号 → 行身份（`None` = 没有这一行）。
    ///
    /// 视图序列没物化时（既没筛选也没排序）走基准序列：底层行按原序排前、本地行按登记序
    /// 追加在后；越界按基准长度判，不能把行号当身份直接返回。
    pub(crate) fn row_ref(&self, row_ix: usize) -> Option<RowRef> {
        match &self.view_rows {
            Some(view) => view.get(row_ix).copied(),
            None => {
                if row_ix < self.data_len() {
                    Some(RowRef::Data(row_ix))
                } else {
                    let local = self.local.as_ref()?;
                    local
                        .local_rows()
                        .get(row_ix - self.data_len())
                        .map(|row| RowRef::Local(row.id))
                }
            }
        }
    }

    /// 视图行号 → 底层数据行号（本地行返回 `None`：脏格 / 冲突 / 提交批次只认底层行）
    pub(crate) fn data_row(&self, row_ix: usize) -> Option<usize> {
        self.row_ref(row_ix)
            .and_then(|reference| reference.data_index())
    }

    /// 视图行号 → 行身份（底层行 / 本地行；越界 `None`）。宿主分派行级动作时
    /// 经它把视图行号翻译成 `RowRef`，再决定落 `LocalRowSet` 的哪一条。
    pub fn reference_of(&self, row_ix: usize) -> Option<RowRef> {
        self.row_ref(row_ix)
    }

    /// 这一视图行是不是本地新增 / 复制行（渲染底色区分用；底层行 = `false`）
    pub fn row_is_local(&self, row_ix: usize) -> bool {
        self.row_ref(row_ix)
            .is_some_and(|reference| reference.is_local())
    }

    /// 这一视图行在数组展开树里的层级（真值 `GridRowRenderer` 的 `level`）
    ///
    /// 数据行 / 本地行 = **0**；数组子行 = **所属展开条目的 `path` 段数 + 1**
    /// （`path` 为空 → 顶层子行 → 1；再往下一层 `path=[i]` → 2）。真值用它把行头三角与
    /// 行号逐级右移 `LEVEL_SPACING`（`GridRowRenderer.java:40-41`、`:73-86`），
    /// 本仓的缩进量与槽宽（`ResultGridDelegate::row_number_width_for_text`）都吃这个值。
    pub fn row_level(&self, row_ix: usize) -> usize {
        let Some(RowRef::ArrayChild { key, .. }) = self.row_ref(row_ix) else {
            return 0;
        };
        self.expanded_arrays
            .get(key)
            .map(|expansion| expansion.path.len() + 1)
            .unwrap_or(0)
    }

    /// 这一视图行是不是被标记删除的底层行（本地行永不标记删除；渲染灰显 + 删除线用）
    pub fn is_deleted_row(&self, row_ix: usize) -> bool {
        let Some(RowRef::Data(data_ix)) = self.row_ref(row_ix) else {
            return false;
        };
        self.local
            .as_ref()
            .is_some_and(|set| set.is_deleted(data_ix))
    }

    /// 视图行数（没筛选 / 排序时 = 底层行数 + 本地行数）
    pub fn view_len(&self) -> usize {
        match &self.view_rows {
            Some(view) => view.len(),
            None => self.data_len() + self.local_count(),
        }
    }

    /// 这份结果还能不能取下一段（面板在结果变化时同步；`true` 才启用滚动到底加载）
    pub fn set_has_more(&mut self, has_more: bool) {
        self.has_more = has_more;
    }

    /// 正在取下一段（回填之前不该重复触发）
    pub fn set_loading_more(&mut self, loading_more: bool) {
        self.loading_more = loading_more;
    }

    /// 注入取下一段的回调（面板构造时一次）
    pub fn set_load_more_hook(&mut self, hook: LoadMoreHook) {
        self.on_load_more = Some(hook);
    }

    /// 能不能现在就取下一段（纯函数：面板与测试都是同一套判据）
    pub fn wants_more(&self) -> bool {
        self.has_more && !self.loading_more && self.on_load_more.is_some()
    }

    /// 测试用：右键菜单的两个钩子接上了吗（接线正确性；真点击在窗口里驱动）
    ///
    /// 2026-10-23 去 `#[cfg(test)]`：作为**依赖**编译时 cfg(test) 不生成，而 editor 的
    /// 窗口测试（`view/tests.rs`）也断言它——测试访问器成为本 crate 公开 API。
    pub fn has_filter_value_hook(&self) -> bool {
        self.on_filter_value.is_some()
    }

    /// 测试用：视图行序现在是**物化**的吗（`false` = 恒等，入库 / 切结果集时那份映射被省掉了）
    pub fn view_order_materialized_for_test(&self) -> bool {
        self.view_rows.is_some()
    }

    /// 测试用：见上
    pub fn has_sort_down_hook(&self) -> bool {
        self.on_sort_down.is_some()
    }

    /// 网格里的列名（供测试断言；不复制行数据）
    pub fn columns_for_test(&self) -> &[String] {
        &self.columns
    }

    /// 网格里的行数（供测试断言）
    pub fn row_count_for_test(&self) -> usize {
        self.data_len()
    }

    /// 筛选后能看见多少行（视图行数）
    pub fn visible_row_count(&self) -> usize {
        self.view_len()
    }

    /// 这份结果一共抓到多少行（数据行数，与筛选无关）
    pub fn data_row_count(&self) -> usize {
        self.data_len()
    }

    /// 第 `col_ix` 列是不是行号槽（首列；没有数据时不画它）
    pub(crate) fn is_row_number(col_ix: usize) -> bool {
        col_ix == 0
    }

    /// 第 `col_ix` 列（**含行号槽**）的语义类型：行号槽与没带类型的列都是 `Unknown`
    ///
    /// 渲染只读这一条（对齐 / 等宽），每格 O(1)：类型在 `set_column_types` 时就已经解析好了
    /// （每列一次，不是每格一次）。
    pub(crate) fn column_kind(&self, col_ix: usize) -> ColumnKind {
        // 【P2-4】转置视图的列是混合类型（每行对应一个不同的原列），列级类型不成立——
        // 单元格自己的类型由 `render_td` 按行取（那里能拿到原列）
        if self.transposed {
            return ColumnKind::Unknown;
        }
        if Self::is_row_number(col_ix) {
            return ColumnKind::Unknown;
        }
        self.data_column_checked(col_ix - 1)
            .and_then(|data| self.column_types.get(data))
            .and_then(Option::as_ref)
            .map_or(ColumnKind::Unknown, |column| column.kind)
    }

    /// 表头的类型小标签：驱动报的**原始名字**（行号槽 / 没带类型 = `None`，那就一个字也不摆）
    pub(crate) fn type_label(&self, col_ix: usize) -> Option<&str> {
        // 【P2-4】转置列是混合类型，不给列级标签
        if self.transposed {
            return None;
        }
        if Self::is_row_number(col_ix) {
            return None;
        }
        self.data_column_checked(col_ix - 1)
            .and_then(|data| self.column_types.get(data))
            .and_then(Option::as_ref)
            .map(|column| column.name.as_str())
    }

    /// 【A3】类型族 → 符号短码（列头 badge 内文；Unknown 不画 badge）。
    /// 比 A1 的 INT/FLT/TXT 短一半：数字=123 / 文本=Aa / 时间=◷ / 布尔=✓ / 二进制=01。
    pub(crate) fn type_kind_sym(kind: ColumnKind) -> Option<&'static str> {
        match kind {
            ColumnKind::Integer | ColumnKind::Float | ColumnKind::Decimal => Some("123"),
            ColumnKind::Boolean => Some("✓"),
            ColumnKind::Timestamp | ColumnKind::Date | ColumnKind::Time => Some("◷"),
            ColumnKind::Text | ColumnKind::Uuid | ColumnKind::Json => Some("Aa"),
            // 数组：`[]` 两字符（`grid/fit.rs` 按同一字符串量宽，与渲染一致）
            ColumnKind::Array => Some("[]"),
            ColumnKind::Binary => Some("01"),
            ColumnKind::Unknown => None,
        }
    }
}
/// 两个单元格比大小（本地排序用，2026-10-29 拆分时自 [crate::grid] 顶层迁入）
///
/// 两边都像数字就按**数值**比（`1, 2, 10` 不该排成 `1, 10, 2`——展示文本是字符串，
/// 但用户看的是数）；否则按字符串比。`None`（缺列）排在最后。
pub(crate) fn compare_cells(
    left: Option<&CellValue>,
    right: Option<&CellValue>,
) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    let (Some(left), Some(right)) = (left, right) else {
        return match (left.is_some(), right.is_some()) {
            (false, false) => Ordering::Equal,
            (false, true) => Ordering::Greater,
            (true, false) => Ordering::Less,
            (true, true) => Ordering::Equal,
        };
    };
    // typed：数值按数值比（`1, 2, 10` 不该排成 `1, 10, 2`）；文本里的纯数字串仍按数值比
    // （驱动给的 `Text` 兜底列也要保持旧口径）；NULL 排最前；跨族（数值 vs 文本）回落文本序。
    match (left, right) {
        (CellValue::Null, CellValue::Null) => Ordering::Equal,
        (CellValue::Null, _) => Ordering::Less,
        (_, CellValue::Null) => Ordering::Greater,
        (CellValue::Bool(a), CellValue::Bool(b)) => a.cmp(b),
        (CellValue::Text(a), CellValue::Text(b)) => compare_numeric_text(a, b),
        _ => match (cell_number(left), cell_number(right)) {
            (Some(a), Some(b)) => a.total_cmp(&b),
            _ => left.as_text().cmp(&right.as_text()),
        },
    }
}

/// 文本格的数值比较：**纯十进制文本按十进制精确比**，其余仍走旧的 `parse::<f64>` 口径。
///
/// 为什么不能统一 `parse::<f64>`：DECIMAL 列在驱动侧是文本（`numeric(38,10)`），
/// 超过 15 位有效数字后 f64 会把两个不同的数并成同一个，排序静默出错。
/// 纯十进制（可带正负号、小数点，无指数 / 千分位）能无损归一成
/// `符号 + 整数位 + 小数位` 三段，逐位比即可；`1.50` 与 `1.5`、`007` 与 `7` 视为相等。
fn compare_numeric_text(left: &str, right: &str) -> std::cmp::Ordering {
    match (decimal_view(left), decimal_view(right)) {
        (Some(left), Some(right)) => compare_decimal(left, right),
        _ => match (left.parse::<f64>(), right.parse::<f64>()) {
            (Ok(left), Ok(right)) => left.total_cmp(&right),
            _ => left.cmp(right),
        },
    }
}

/// 十进制文本的无损视图（切片借原串，不分配）：符号、去前导零的整数位、去尾随零的小数位。
#[derive(Debug, Clone, Copy)]
struct DecimalView<'a> {
    negative: bool,
    integer: &'a str,
    fraction: &'a str,
}

fn decimal_view(text: &str) -> Option<DecimalView<'_>> {
    let (negative, body) = match text.as_bytes().first() {
        Some(b'+') => (false, &text[1..]),
        Some(b'-') => (true, &text[1..]),
        _ => (false, text),
    };
    if body.is_empty() {
        return None;
    }
    let (integer, fraction) = match body.split_once('.') {
        Some((integer, fraction)) => (integer, fraction),
        None => (body, ""),
    };
    // 至少要有一个数字段（`.` 单独一个不算数）；每段只允许 ASCII 数字
    if integer.is_empty() && fraction.is_empty() {
        return None;
    }
    if !integer.bytes().all(|byte| byte.is_ascii_digit())
        || !fraction.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    let integer = integer.trim_start_matches('0');
    let fraction = fraction.trim_end_matches('0');
    // `-0` / `-0.00` 不是负数（排序上与 0 同位置）
    let negative = negative && !(integer.is_empty() && fraction.is_empty());
    Some(DecimalView {
        negative,
        integer,
        fraction,
    })
}

fn compare_decimal(left: DecimalView<'_>, right: DecimalView<'_>) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    match (left.negative, right.negative) {
        (true, false) => return Ordering::Less,
        (false, true) => return Ordering::Greater,
        _ => {}
    }
    let magnitude = left
        .integer
        .len()
        .cmp(&right.integer.len())
        .then_with(|| left.integer.cmp(right.integer))
        .then_with(|| compare_fraction(left.fraction, right.fraction));
    if left.negative {
        magnitude.reverse()
    } else {
        magnitude
    }
}

/// 小数位逐位比（右侧缺位按 `0` 补，所以 `1.5` 与 `1.50` 相等）
fn compare_fraction(left: &str, right: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    let length = left.len().max(right.len());
    for index in 0..length {
        let left = left.as_bytes().get(index).copied().unwrap_or(b'0');
        let right = right.as_bytes().get(index).copied().unwrap_or(b'0');
        match left.cmp(&right) {
            Ordering::Equal => continue,
            other => return other,
        }
    }
    Ordering::Equal
}

/// 格的数值视图（排序用）：`Int` / `Float` 原生，`Text` 按旧的 `parse::<f64>` 口径兜底
fn cell_number(value: &CellValue) -> Option<f64> {
    match value {
        CellValue::Int(value) => Some(*value as f64),
        CellValue::Float(value) => Some(*value),
        CellValue::Text(text) => text.parse::<f64>().ok(),
        _ => None,
    }
}

/// 格的复制口径文本（文本格借出、其它族现格式化）——筛选 / 查找走这条，不物化整行
fn cell_text(value: &CellValue) -> Cow<'_, str> {
    match value {
        CellValue::Text(text) => Cow::Borrowed(text.as_str()),
        other => Cow::Owned(other.as_text()),
    }
}

fn cell_text_matches(value: &CellValue, needle: &str) -> bool {
    cell_matches(&cell_text(value), needle)
}
