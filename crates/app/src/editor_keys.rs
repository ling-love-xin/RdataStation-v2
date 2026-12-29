//! 责任: 编辑器与结果面板的**全部键位映射**（唯一落点）。
//!
//! 之前这 44 条散在 `main.rs` 那个 365 行 `cx.bind_keys([...])` 数组里，与工作台 /
//! 导航树 / 草稿箱 / 设置页的键位混在一起，改一条要点开几百行。这里把它们提出来
//! 成一张表，`main.rs` 只留一行 `cx.bind_keys(editor_keys::bindings())`。
//!
//! 为什么是"表 + 生成器"而不是直接摆 44 个 `KeyBinding::new`：表行同时带着
//! `(键, context)` 两个字符串，`pairs()` 可以把它们读出来做**重复绑定自检**
//! （gpui 同一 context 下重复绑同一个键是静默覆盖，最后一条赢，这种错不会报）；
//! 摆 44 个 `KeyBinding::new` 就读不回来，只能靠肉眼。
//!
//! 边界：只收 `editor` / `result_panel::grid::RESULT_GRID_CONTEXT` /
//! `result_panel::panel::RESULT_PANEL_CONTEXT` 三个 context。工作台、导航树、草稿箱、
//! 设置页、连接对话框、洞察、Mock 的键位仍在 `main.rs`（它们不属于编辑器栈，
//! M6 删旧 crate 时也不会跟着改动作类型）。

use gpui_kit::KeyBinding;

/// 表的一行：序列、所属 `key_context`、以及"怎么造出绑定"。
struct Row {
    keys: &'static str,
    context: &'static str,
    make: fn() -> KeyBinding,
}

/// 一行声明——键、context、动作写一次，`keys` / `context` 同时喂给生成器和 `pairs()`。
///
/// 动作用 `$action:path`（都是 unit struct），闭包不捕获任何环境量，所以能当
/// `fn() -> KeyBinding` 用。
macro_rules! row {
    ($keys:literal, $ctx:expr, $action:path) => {
        Row {
            keys: $keys,
            context: $ctx,
            make: || KeyBinding::new($keys, $action, Some($ctx)),
        }
    };
}

/// `editor` context：面板根元素 `key_context("editor")`（`ui/src/panel/view.rs`）。
const EDITOR: &str = "editor";

fn rows() -> Vec<Row> {
    // 文档级：绑新栈（`editor` context 由 `editor_ui` 的面板根元素声明，
    // 动作类型必须与面板 `on_action` 的类型同源，否则键能绑上、事件落不下来）。
    use editor_ui::commands::{
        BookmarkManager, CloseDocument, ExecuteAll, ExecuteSql, FoldAll, FoldToggle, FoldUnfold,
        FormatDocument, FunctionManual, NextBookmark, NextCell, OpenDocument, PrevBookmark,
        PrevCell, SaveDocument, SaveDocumentAs, SignatureHelp, StopExecution, ToggleBookmark,
        ToggleComment, TriggerCompletion, UnfoldAll,
    };
    // 结果集：动作与 context 本来就定义在 `result_panel`（2026-10-23 随结果面板下移），
    // 旧 crate 只是重导出。M6-1b 起直接从 `result_panel` 引，不再经旧 `editor::commands`。
    // `CopyGridSelection` / `UndoResultEdit` / `RedoResultEdit` 三条的动作声明同刀搬进
    // `result_panel::grid`（它们原先声明在旧 crate、处理在旧 `EditorHostPanel`——处理链
    // 随结果集切片接，键位表先不断链）。
    use result_panel::grid::{
        CommitResultChanges, CopyColumnNames, CopyGridSelection, CopyRowValuesFromAbove,
        CopyRowValuesFromBelow, CycleResultPresentation, DeleteResultRow, DuplicateResultRow,
        EnterCellEdit, FetchAllData, FetchNextSegment, FocusRowJump, GotoColumn, HideCurrentColumn,
        InsertResultRow, OpenFilterSettings, RESULT_GRID_CONTEXT, RedoResultEdit,
        RejectPendingChanges, SelectCurrentColumn, SelectCurrentRow, ShowHiddenColumns,
        SwitchFilterFocus, ToggleBrowserPanel, ToggleGroupPanel, TogglePanels,
        ToggleReferencePanel, ToggleStatsPanel, ToggleValuePanel, UndoResultEdit,
    };
    use result_panel::panel::RESULT_PANEL_CONTEXT;

    vec![
        // ── editor：文档级 ────────────────────────────────────────────────
        // A10 保存 / 行注释开关 / 关闭当前文档。
        // `Ctrl+F` 不在其中：内核（Input context）已绑 `input::Search`，键位先由内核拿到。
        row!("ctrl-s", EDITOR, SaveDocument),
        row!("ctrl-/", EDITOR, ToggleComment),
        row!("ctrl-w", EDITOR, CloseDocument),
        // A9 文档级：打开文件 / 另存为（都弹系统文件对话框，由 `WorkbenchView` 处理）。
        // 两键内核都没占用（已核对 `input/base/state.rs`）。
        row!("ctrl-o", EDITOR, OpenDocument),
        row!("ctrl-shift-s", EDITOR, SaveDocumentAs),
        // A14 执行：`Ctrl+Enter` = 选区优先 / 否则当前语句；`Ctrl+Shift+Enter` = 全部。
        row!("ctrl-enter", EDITOR, ExecuteSql),
        row!("ctrl-shift-enter", EDITOR, ExecuteAll),
        // 【刀 D-6】停止执行：与上面两条同一簇，"跑"的键换 Alt 就是"停"。
        // 键位取证：输入内核只绑了 `enter` / `shift-enter` / `ctrl-enter` / `cmd-enter`
        // （`vendor/gpui-base/src/input/base/state.rs:252-271`），`ctrl-alt-enter` 全仓无人占用。
        row!("ctrl-alt-enter", EDITOR, StopExecution),
        // B10 格式化（A10 表里预留给它的键，已核对内核未占用）。
        row!("ctrl-shift-f", EDITOR, FormatDocument),
        // 【#54-C5】函数手册。
        row!("ctrl-shift-m", EDITOR, FunctionManual),
        // 【#54-C4】签名帮助（内核无 `ctrl-shift-space`，`ctrl-space` 已被补全占用）。
        row!("ctrl-shift-space", EDITOR, SignatureHelp),
        // 【B9 切片二】手动补全：内核没占用，打字触发那条路由内核自己管。
        row!("ctrl-space", EDITOR, TriggerCompletion),
        // 【书签】不改文本，只读文档也可用。
        row!("ctrl-shift-b", EDITOR, ToggleBookmark),
        row!("f8", EDITOR, NextBookmark),
        row!("shift-f8", EDITOR, PrevBookmark),
        // 管理器：与 `ctrl-shift-b` 成对（B = Bookmark + Alt 弹出表）。
        // 键位取证：`ctrl-alt-b` 在内核（`input/base/state.rs` 键位表）、结果网格、
        // 本表里都无人占用；`ctrl-shift-m` 已是函数手册，不能复用。
        row!("ctrl-alt-b", EDITOR, BookmarkManager),
        // 【C4】单元格跳格（只在分析模式有格；单文档 / 分屏时是无声空操作）。
        // 键位取证：`ctrl-pageup/down` 与 `ctrl-alt-pageup/down` 在输入内核
        // （`vendor/gpui-base/src/input/base/state.rs` 的键位表）、结果网格、本表里都无人占用；
        // 不能用 `ctrl-alt-up/down`（内核 `AddCursorAbove/Below`）、`ctrl-alt-n`（网格取下一段）。
        // "跳一格"是页级移动，用翻页键比用左右键更不容易和文本导航混淆。
        row!("ctrl-alt-pagedown", EDITOR, NextCell),
        row!("ctrl-alt-pageup", EDITOR, PrevCell),
        // 【刀 D-10】折叠：`Ctrl+Shift+[` / `]` 与 VSCode 同键。
        // 键位取证：输入内核只绑了 `ctrl-[` / `ctrl-]`（内核缩进/反缩进，见
        // `vendor/gpui-base/src/input/base/state.rs:291/295`），带 shift 的两条全仓无人占用；
        // 键名写物理键 `[` / `]`（与 `ctrl-shift-=` 同一口径：gpui 比的是规范化键名 + 修饰位）。
        row!("ctrl-shift-[", EDITOR, FoldToggle),
        row!("ctrl-shift-]", EDITOR, FoldUnfold),
        // 全部折叠 / 全部展开：VSCode 是 `Ctrl+K Ctrl+0/J` 和弦，本表是平表（没有和弦），
        // 改成同族键 + Alt（`Ctrl+Alt+Shift+[` / `]`）。两条在核内、结果网格、本表里都无人占用。
        row!("ctrl-alt-shift-[", EDITOR, FoldAll),
        row!("ctrl-alt-shift-]", EDITOR, UnfoldAll),
        // ── 结果网格（context 更深，焦点在网格时先命中）────────────────────
        // 【B14】`Ctrl+C` = 复制选中的一格 / 一整行。编辑区里按 `Ctrl+C` 仍是内核的
        // 文本复制 —— 两个 context 互不覆盖。
        row!("ctrl-c", RESULT_GRID_CONTEXT, CopyGridSelection),
        // 【撤销/重做】网格里的 `Ctrl+Z` / `Ctrl+Shift+Z` = 撤销 / 重做单元格编辑。
        // 编辑框内由输入内核先处理，只有焦点在网格（非编辑框）时才走到这里。
        row!("ctrl-z", RESULT_GRID_CONTEXT, UndoResultEdit),
        row!("ctrl-shift-z", RESULT_GRID_CONTEXT, RedoResultEdit),
        // 【第 59 批】`ENTER` 进入行内编辑 / `Ctrl+反引号` 切换表示
        // （对齐 DBeaver `CMD_ROW_EDIT_INLINE` / `CMD_SWITCH_PRESENTATION`）。
        row!("enter", RESULT_GRID_CONTEXT, EnterCellEdit),
        row!("ctrl-`", RESULT_GRID_CONTEXT, CycleResultPresentation),
        // 【第 68 批】`Ctrl+S` = 提交待提交变更（DBeaver `CMD_APPLY_CHANGES`）。
        // 同一个键在 `editor` context 是「保存文档」：网格这层更深，焦点在网格时先命中。
        row!("ctrl-s", RESULT_GRID_CONTEXT, CommitResultChanges),
        // 【第 69 批】行级键位组（DBeaver `plugin.xml:1073/1075/1079/1077/1078`）。
        // 只读 / 无当前行 / 已删行 / 越界时由宿主留状态栏提示，不静默吞键。
        row!("alt-insert", RESULT_GRID_CONTEXT, InsertResultRow),
        row!("ctrl-alt-insert", RESULT_GRID_CONTEXT, DuplicateResultRow),
        row!("alt-delete", RESULT_GRID_CONTEXT, DeleteResultRow),
        row!("ctrl-d", RESULT_GRID_CONTEXT, CopyRowValuesFromAbove),
        row!("ctrl-alt-d", RESULT_GRID_CONTEXT, CopyRowValuesFromBelow),
        // 【第 70 批】取数与跳转（`CMD_FETCH_PAGE` → 取下一段；`CMD_GO_TO_ROW` → 状态栏行号框）。
        row!("ctrl-alt-n", RESULT_GRID_CONTEXT, FetchNextSegment),
        row!("ctrl-g", RESULT_GRID_CONTEXT, FocusRowJump),
        // 【第 72 批】`CTRL+SHIFT+=` = `CMD_FETCH_ALL`。键名写物理键 `=`（shift 下打出 `+`，
        // gpui 的 `Keystroke` 比的是规范化键名 + 修饰位）。点下去先弹确认浮层再真取。
        row!("ctrl-shift-=", RESULT_GRID_CONTEXT, FetchAllData),
        // 【第 74 批】`CTRL+R` = `CMD_REJECT_CHANGES`。回滚不写源库，所以不绑 `editable` 前置。
        row!("ctrl-r", RESULT_GRID_CONTEXT, RejectPendingChanges),
        // 【第 75 批】`CTRL+SHIFT+G` = `CMD_GO_TO_COLUMN`，与 `CTRL+G` 的跳行成对。
        row!("ctrl-shift-g", RESULT_GRID_CONTEXT, GotoColumn),
        // 【第 76 批】`CTRL+ALT+C` / `CTRL+ALT+R` = 选当前整列 / 整行。
        row!("ctrl-alt-c", RESULT_GRID_CONTEXT, SelectCurrentColumn),
        row!("ctrl-alt-r", RESULT_GRID_CONTEXT, SelectCurrentRow),
        // ── 结果面板（挂整块面板，焦点在网格或筛选框里都按得到）─────────────
        // 【第 77 批】`CTRL+ALT+SHIFT+T` = 筛选框与呈现的双向切换。挂面板层是因为
        // 焦点已经在筛选框里时也要能命中（否则「切回来」那一半按不到）。
        row!("ctrl-alt-shift-t", RESULT_PANEL_CONTEXT, SwitchFilterFocus),
        // 【第 78 批】`ALT+SHIFT+H` / `ALT+SHIFT+T` = 隐藏当前列 / 显示被隐藏的列。
        row!("alt-shift-h", RESULT_PANEL_CONTEXT, HideCurrentColumn),
        row!("alt-shift-t", RESULT_PANEL_CONTEXT, ShowHiddenColumns),
        // 【第 79 批】`ALT+SHIFT+C` = 复制列名。
        row!("alt-shift-c", RESULT_PANEL_CONTEXT, CopyColumnNames),
        // 【第 80 批】`ALT+SHIFT+F` = 筛选设置。
        row!("alt-shift-f", RESULT_PANEL_CONTEXT, OpenFilterSettings),
        // 【第 82 批】`F7` / `CTRL+7` = 显示/隐藏面板组（两条同动作，不同键）。
        row!("f7", RESULT_PANEL_CONTEXT, TogglePanels),
        row!("ctrl-7", RESULT_PANEL_CONTEXT, TogglePanels),
        // 【第 83 批】`CTRL+ALT+F2..F6` = 切换单个面板（值详情 / 引用 / 列浏览器 / 分组 / 计算）。
        // 五条都是同一命令加不同 `panelId`；gpui 侧改成五条零参 action。
        row!("ctrl-alt-f2", RESULT_PANEL_CONTEXT, ToggleValuePanel),
        row!("ctrl-alt-f3", RESULT_PANEL_CONTEXT, ToggleReferencePanel),
        row!("ctrl-alt-f4", RESULT_PANEL_CONTEXT, ToggleBrowserPanel),
        row!("ctrl-alt-f5", RESULT_PANEL_CONTEXT, ToggleGroupPanel),
        row!("ctrl-alt-f6", RESULT_PANEL_CONTEXT, ToggleStatsPanel),
        // 【第 60 批】同一条 `Ctrl+反引号` 再绑到面板层：文本态下网格整块不渲染、
        // 网格 context 不在焦点路径上，焦点落在面板根时靠这条命中（两层同时匹配时
        // gpui 按 context 深度取更深的网格那条，不会切两次）。
        row!("ctrl-`", RESULT_PANEL_CONTEXT, CycleResultPresentation),
    ]
}

/// 造出全部绑定（`main.rs` 启动时一次 `cx.bind_keys(...)`）。
pub fn bindings() -> Vec<KeyBinding> {
    rows().into_iter().map(|row| (row.make)()).collect()
}

/// 表里的 `(键, context)` 清单（重复绑定自检用；`main` 不调用）。
pub fn pairs() -> Vec<(&'static str, &'static str)> {
    rows()
        .into_iter()
        .map(|row| (row.keys, row.context))
        .collect()
}
