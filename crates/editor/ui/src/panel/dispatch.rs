// 责任: 命令分发——把面板状态装配成谓词输入 `UiState`，按位置给出"哪些命令、能不能点"，
// 并把命令 id 换成处理器标签。
//
// 命令表唯一来源是 `editor_model::command::COMMANDS`；本文件不新增命令、不改标题、不复制文案，
// 只做三件事：① 装配谓词输入；② 过滤位置与排序；③ 声明 ui 侧真正接线的动作标签，
// 好让"命令表里每条动作都有人接"成为一条可断言的事实（`tests/panel.rs` 全覆盖断言）。

use editor_model::command::{self, CommandSpec, Place, UiState};
use editor_model::ids::CommandId;

use super::EditorPanel;

/// 工具栏 / 菜单 / 命令面板的一条渲染项
#[derive(Debug, Clone, Copy)]
pub struct Entry {
    /// 命令表里的那条（标题、谓词、动作标签都以它为准）
    pub spec: &'static CommandSpec,
    /// 当前状态下的可点性（`spec.when` 的求值结果，只算一次）
    pub enabled: bool,
}

/// 装配谓词输入：面板的视图状态 + 只读快照 → `UiState`
///
/// `UiState` 不是面板状态的副本（设计 §4）：每次渲染前现算，权威始终在 `PanelState` /
/// `SessionView` / `DocumentStore`。
pub fn ui_state(panel: &EditorPanel) -> UiState {
    UiState {
        read_only: panel.doc().read_only(),
        dirty: panel.doc().dirty(),
        has_selection: panel.has_selection(),
        has_result: panel.has_result(),
        exec: panel.session().backend(),
        lsp_ready: panel.lsp_active(),
        // 内置引擎 / 无服务都不摆「语言服务」开关（按了没反应比没有更糟）
        lsp_switchable: panel.lsp_switchable(),
        in_transaction: panel.session().in_transaction(),
        stop_on_error: panel.stop_on_error(),
    }
}

/// 某个位置上的命令项（顺序 = 命令表顺序，不做二次排序）
pub fn entries(panel: &EditorPanel, place: Place) -> Vec<Entry> {
    let ui = ui_state(panel);
    let spec = panel.spec();
    command::placed(place)
        .map(|item| Entry {
            spec: item,
            enabled: item.enabled(&spec, &ui),
        })
        .collect()
}

/// 命令 id → 处理器标签（`None` = id 拼写错误，不静默兜底）
pub fn action_of(id: CommandId) -> Option<&'static str> {
    command::by_id(id).map(|spec| spec.action.tag())
}

/// ui 侧真接线的动作标签（顺序无关，只用于覆盖断言）
///
/// 这里是"命令表 → 处理器"的唯一清单：表里少一条或多一条都会在 `tests/panel.rs` 的覆盖断言里失败。
pub const HANDLED: &[&str] = &[
    "doc.save",
    "doc.save-as",
    "doc.open",
    "panel.close",
    "edit.toggle-comment",
    "edit.format",
    "run.execute",
    "run.execute-current",
    "run.execute-selection",
    "run.execute-new-set",
    "run.execute-batch",
    "run.explain",
    "edit.insert-template",
    "run.execute-all",
    "run.script",
    "run.cancel",
    "run.toggle-stop-on-error",
    "view.history",
    "edit.complete",
    "lsp.signature-help",
    "help.function-manual",
    "nav.toggle-bookmark",
    "nav.next-bookmark",
    "nav.prev-bookmark",
    "nav.bookmark-note",
    "nav.bookmark-manager",
    "nav.next-cell",
    "nav.prev-cell",
    "view.fold-toggle",
    "view.fold-unfold",
    "view.fold-all",
    "view.unfold-all",
    "result.export",
    "sql.lineage",
    "sql.resources",
    "sql.explain",
    "sql.translate",
    "sql.tx",
    "lsp.toggle",
];

/// 这条动作标签有没有处理器
pub fn handled_action(tag: &str) -> bool {
    HANDLED.contains(&tag)
}
