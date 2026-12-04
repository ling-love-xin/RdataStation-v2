//! 键位桥（`panel/` 第五块）：把 `crates/app/src/editor_keys.rs` 给结果集绑的
//! 29 条 `result_panel::grid::*` action 接到面板入口上。
//!
//! ## 为什么需要这一层
//!
//! `grid/mod.rs` 的 `actions!` 只有**声明**，键位表（`editor_keys.rs:120-155`）只有
//! **绑定**：旧宿主 `EditorHostPanel` 的处理链在结果集切片时被删，键位表按「先不断链」
//! 保留（见 `editor_keys.rs:53-55` 与 `grid/mod.rs:231-240` 的自述）。于是 29 条键
//! 全仓没有 `.on_action`，按下去什么都不发生。
//!
//! ## 为什么挂在根元素上、却不能用 `cx.listener`
//!
//! 面板的 `render(&self, cx: &App)` 是纯读路径（没有 `&mut Context`），拿不到
//! `cx.listener`。所以回调写成 `Fn(&A, &mut Window, &mut App)`，靠构造期存下的
//! [`ResultPanel::weak_self`] 升回实体再 `update`——与 `events.rs` 里
//! `cx.entity().downgrade()` + `WeakEntity::update` 同一套路。
//!
//! 挂载点：`render` 根 div（`.key_context(RESULT_PANEL_CONTEXT)` + `track_focus`）。
//! 网格（`RESULT_GRID_CONTEXT`）是它的后代，action 从网格冒泡到根，两条 context
//! 上的绑定都能命中。
//!
//! ## 每条都走「已有入口」
//!
//! 不新开第二条实现：纯入队落 [`ResultRequest`]（与工具栏 / 右键菜单 / 状态栏同一批
//! 请求），需要焦点 / 浮层 / 输入框的落面板既有方法（第 70–79 批那批入口，此前
//! 只有单元测试在调）。键位没有「置灰」这一态（第 69 批口径），不可用时统一写一句
//! `notice`，而不是静默。

use gpui_kit::*;
use gpui_kit::WeakEntity;

use super::data::ResultPanel;
use crate::grid::{
    CommitResultChanges, CopyColumnNames, CopyGridSelection, CopyRowValuesFromAbove,
    CopyRowValuesFromBelow, CycleResultPresentation, DeleteResultRow, DuplicateResultRow,
    EnterCellEdit, FetchAllData, FetchNextSegment, FocusRowJump, GotoColumn, HideCurrentColumn,
    InsertResultRow, OpenFilterSettings, RedoResultEdit, RejectPendingChanges, SelectCurrentColumn,
    SelectCurrentRow, ShowHiddenColumns, SwitchFilterFocus, ToggleBrowserPanel, ToggleGroupPanel,
    TogglePanels, ToggleReferencePanel, ToggleStatsPanel, ToggleValuePanel, UndoResultEdit,
};
use crate::ports::{ResultRequest, RightTab};

/// 逐条接线的样板：升回实体 → 在 `update` 里执行 `$body`。
///
/// 两臂：只用队列 / 面板状态的写 `|this, cx|`；需要 `&mut Window` 的（跳转聚焦 /
/// 开浮层 / 改隐藏列）写 `|this, window, cx|`——`window` 走 metavariable 才能被
/// `$body` 里的同名 token 引用（宏卫生性：宏内新绑定的标识符对调用点不可见）。
macro_rules! wire_action {
    ($el:expr, $weak:expr, $action:ty, |$this:ident, $cx:ident| $body:block) => {{
        let weak = $weak.clone();
        $el.on_action(move |_: &$action, _window: &mut Window, app: &mut App| {
            let Some(entity) = weak.upgrade() else {
                return;
            };
            entity.update(app, |$this, $cx| $body);
        })
    }};
    ($el:expr, $weak:expr, $action:ty, |$this:ident, $win:ident, $cx:ident| $body:block) => {{
        let weak = $weak.clone();
        $el.on_action(move |_: &$action, $win: &mut Window, app: &mut App| {
            let Some(entity) = weak.upgrade() else {
                return;
            };
            entity.update(app, |$this, $cx| $body);
        })
    }};
}

/// 把 29 条结果集 action 挂到面板根元素上（`render` 调一次）。
///
/// 顺序与 `grid/mod.rs` 的 `actions!` 声明序一致，便于两处对读。
pub(crate) fn wire(mut el: Div, weak: &WeakEntity<ResultPanel>) -> Div {
    // 1. `ENTER` —— 进当前格的行内编辑（与双击单元格同一条 `BeginEditCell` 入队）
    el = wire_action!(el, weak, EnterCellEdit, |this, cx| {
        this.queue.request(ResultRequest::BeginEditCell, cx);
    });

    // 2. `CTRL+反引号` —— 网格 ⇄ 文本
    el = wire_action!(el, weak, CycleResultPresentation, |this, cx| {
        this.queue.request(ResultRequest::CyclePresentation, cx);
    });

    // 3. `CTRL+S` —— 提交待提交变更（工具栏「提交」同一条）
    el = wire_action!(el, weak, CommitResultChanges, |this, cx| {
        if this.pending_changes == 0 {
            this.set_notice(Some("没有待提交的修改".to_string()), cx);
        } else {
            this.queue.request(ResultRequest::CommitPending, cx);
        }
    });

    // 4. `ALT+INSERT` —— 在选中行之后新增空行（无选中行 = 追加到末尾区段）
    el = wire_action!(el, weak, InsertResultRow, |this, cx| {
        let row = this.row_target_state(cx).row;
        this.queue.request(ResultRequest::InsertRowBelow(row), cx);
    });

    // 5. `CTRL+ALT+INSERT` —— 复制选中行为一条新行
    el = wire_action!(el, weak, DuplicateResultRow, |this, cx| {
        match this.row_target_state(cx).row {
            Some(row) => this.queue.request(ResultRequest::DuplicateRow(row), cx),
            None => this.set_notice(Some("先在网格里选中一行再复制".to_string()), cx),
        }
    });

    // 6. `ALT+DELETE` —— 删除选中行
    el = wire_action!(el, weak, DeleteResultRow, |this, cx| {
        match this.row_target_state(cx).row {
            Some(row) => this.queue.request(ResultRequest::DeleteRow(row), cx),
            None => this.set_notice(Some("先在网格里选中一行再删除".to_string()), cx),
        }
    });

    // 7. `CTRL+D` —— 把上一行的值填进当前行
    el = wire_action!(el, weak, CopyRowValuesFromAbove, |this, cx| {
        match this.row_target_state(cx).row {
            Some(row) => {
                this.queue
                    .request(ResultRequest::CopyRowValuesFrom { row, above: true }, cx)
            }
            None => this.set_notice(Some("先在网格里选中一行".to_string()), cx),
        }
    });

    // 8. `CTRL+ALT+D` —— 把下一行的值填进当前行
    el = wire_action!(el, weak, CopyRowValuesFromBelow, |this, cx| {
        match this.row_target_state(cx).row {
            Some(row) => {
                this.queue
                    .request(ResultRequest::CopyRowValuesFrom { row, above: false }, cx)
            }
            None => this.set_notice(Some("先在网格里选中一行".to_string()), cx),
        }
    });

    // 9. `CTRL+ALT+N` —— 取下一段（与状态栏「获取数据」钮同一条 `FetchMore`）
    el = wire_action!(el, weak, FetchNextSegment, |this, cx| {
        if this.status.as_ref().is_some_and(|status| status.has_more) {
            this.queue.request(ResultRequest::FetchMore, cx);
        } else {
            this.set_notice(Some("没有更多数据了".to_string()), cx);
        }
    });

    // 10. `CTRL+G` —— 行号跳转：把状态栏那口常驻输入框准备好并聚焦
    el = wire_action!(el, weak, FocusRowJump, |this, window, cx| {
        match this.row_jump_focus(window, cx) {
            Some(handle) => window.focus(&handle, cx),
            None => this.set_notice(Some("还没有可跳转的行：先执行一条查询".to_string()), cx),
        }
    });

    // 11. `CTRL+SHIFT+=` —— 取全部（先确认；判定与真执行都在宿主）
    el = wire_action!(el, weak, FetchAllData, |this, cx| {
        this.queue.request(ResultRequest::AskFetchAll, cx);
    });

    // 12. `CTRL+R` —— 撤销全部未提交变更（工具栏「回滚」同一条）
    el = wire_action!(el, weak, RejectPendingChanges, |this, cx| {
        if this.pending_changes == 0 {
            this.set_notice(Some("没有待撤销的修改".to_string()), cx);
        } else {
            this.queue.request(ResultRequest::RollbackPending, cx);
        }
    });

    // 13. `CTRL+SHIFT+G` —— 跳转到列（面板内浮层）
    el = wire_action!(el, weak, GotoColumn, |this, window, cx| {
        if !this.open_goto_column(window, cx) {
            this.set_notice(Some("还没有列可跳转".to_string()), cx);
        }
    });

    // 14. `CTRL+ALT+C` —— 选中当前格所在的整列
    el = wire_action!(el, weak, SelectCurrentColumn, |this, cx| {
        if !this.select_current_column(cx) {
            this.set_notice(Some("先在网格里选中一个数据格".to_string()), cx);
        }
    });

    // 15. `CTRL+ALT+R` —— 选中当前格所在的整行
    el = wire_action!(el, weak, SelectCurrentRow, |this, cx| {
        if !this.select_current_row(cx) {
            this.set_notice(Some("先在网格里选中一个数据格".to_string()), cx);
        }
    });

    // 16. `CTRL+ALT+SHIFT+T` —— 筛选框 / 结果呈现 焦点来回
    el = wire_action!(el, weak, SwitchFilterFocus, |this, window, cx| {
        if !this.switch_filter_focus(window, cx) {
            this.set_notice(Some("筛选条没显示：先打开筛选条".to_string()), cx);
        }
    });

    // 17. `ALT+SHIFT+H` —— 隐藏当前格所在的列
    el = wire_action!(el, weak, HideCurrentColumn, |this, window, cx| {
        if let Err(reason) = this.hide_current_column(window, cx) {
            this.set_notice(Some(reason), cx);
        }
    });

    // 18. `ALT+SHIFT+T` —— 把所有隐藏列显示回来
    el = wire_action!(el, weak, ShowHiddenColumns, |this, window, cx| {
        if !this.show_hidden_columns(window, cx) {
            this.set_notice(Some("没有隐藏的列".to_string()), cx);
        }
    });

    // 19. `ALT+SHIFT+C` —— 复制列名（多列先进「选项」浮层，单列直拷）
    el = wire_action!(el, weak, CopyColumnNames, |this, window, cx| {
        if let Err(reason) = this.copy_column_names(window, cx) {
            this.set_notice(Some(reason), cx);
        }
    });

    // 20. `ALT+SHIFT+F` —— 筛选设置
    el = wire_action!(el, weak, OpenFilterSettings, |this, window, cx| {
        this.open_filter_settings(window, cx);
    });

    // 21. `F7` / `CTRL+7` —— 右栏整组收起 / 展开（与竖条顶部总开关同一份状态）
    el = wire_action!(el, weak, TogglePanels, |this, cx| {
        let visible = this.panels_visible();
        this.set_panels_visible(!visible, cx);
    });

    // 22. `CTRL+ALT+F2` —— 显示 / 隐藏「值详情」页
    el = wire_action!(el, weak, ToggleValuePanel, |this, cx| {
        this.toggle_right_tab(RightTab::Value, cx);
    });

    // 23. `CTRL+ALT+F3` —— 显示 / 隐藏「引用」页
    el = wire_action!(el, weak, ToggleReferencePanel, |this, cx| {
        this.toggle_right_tab(RightTab::Reference, cx);
    });

    // 24. `CTRL+ALT+F4` —— 显示 / 隐藏「列浏览器」页（上游叫 metadata）
    el = wire_action!(el, weak, ToggleBrowserPanel, |this, cx| {
        this.toggle_right_tab(RightTab::Browser, cx);
    });

    // 25. `CTRL+ALT+F5` —— 显示 / 隐藏「分组」页
    el = wire_action!(el, weak, ToggleGroupPanel, |this, cx| {
        this.toggle_right_tab(RightTab::Group, cx);
    });

    // 26. `CTRL+ALT+F6` —— 显示 / 隐藏「计算」页（上游叫 column-aggregate）
    el = wire_action!(el, weak, ToggleStatsPanel, |this, cx| {
        this.toggle_right_tab(RightTab::Stats, cx);
    });

    // 27. `CTRL+C` —— 复制选区（TSV，与工具栏「复制」同一条）
    el = wire_action!(el, weak, CopyGridSelection, |this, cx| {
        this.queue.request(ResultRequest::CopyTsv, cx);
    });

    // 28. `CTRL+Z` —— 撤销最近一次编辑（组合栈：格级优先，空走行级）
    el = wire_action!(el, weak, UndoResultEdit, |this, cx| {
        if this.can_undo {
            this.queue.request(ResultRequest::UndoAction, cx);
        } else {
            this.set_notice(Some("没有可撤销的编辑".to_string()), cx);
        }
    });

    // 29. `CTRL+SHIFT+Z` —— 恢复最近一次撤销
    el = wire_action!(el, weak, RedoResultEdit, |this, cx| {
        if this.can_redo {
            this.queue.request(ResultRequest::RedoAction, cx);
        } else {
            this.set_notice(Some("没有可重做的编辑".to_string()), cx);
        }
    });

    el
}