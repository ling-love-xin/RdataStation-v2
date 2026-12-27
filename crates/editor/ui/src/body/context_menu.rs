// 责任: 编辑器正文右键菜单的内容模型——复刻内核内置的六项（跳转到定义 / 代码操作 / 剪切 /
// 复制 / 粘贴 / 全选），补一节书签（切换 / 写说明 / 管理器），再接一节「按分隔符对齐」；
// 文案与置灰判据都在这里算定，渲染只按行装配。
//
// 为什么必须复刻内置: 内核 `Editor::context_menu` 的自定义 builder 会**整体替换**内置菜单
// （`vendor/gpui-component/src/input/input.rs:630-678`：有 builder 就只走 builder，组件不会把
// 内置项拼回来），所以不摆一份就等于把剪切 / 复制 / 粘贴从右键里删掉。置灰判据取同一个
// `InputContextMenuCapabilities`（`vendor/gpui-base/src/input/base/state.rs:969` 的 pub 读口），
// 不自己从"有没有选区 / 是不是只读"重推一套，避免两套判据慢慢走偏。
//
// 为什么拆成 plan + render: 菜单结构（有几行、谁置灰）是可单测的纯函数，`NativeMenu` 的内部项
// 不对外暴露、窗口测试读不到（同 `chrome::menu` 口径）；把结构留在 `plan` 里，断言不必开窗口。
//
// 边界: 只出菜单内容；命中后一律派发 `crate::commands::*` 动作（与键位同一条派发路径），
// 不直接改文本、也不持有视图实体。

use gpui_kit::base::input::{
    Copy, Cut, GoToDefinition, InputContextMenuCapabilities, Paste, SelectAll, ToggleCodeActions,
};
use gpui_kit::component::native_menu::NativeMenu;

use crate::chrome::align_panel::PRESETS;
use crate::commands::{AlignCustom, AlignSelection, BookmarkManager, BookmarkNote, ToggleBookmark};

/// 内置项的文案（照 `vendor/gpui-component/locales/ui.yml` 的 `Input.*` 键取中 / 英两份）
///
/// 为什么在这里各写一份：内置菜单用 `rust_i18n::t!` 取文案，本 crate 没有那个依赖，
/// 而自定义 builder 又把内置项整体替换掉了——只能按组件当前 locale 选一份**同字面串**，
/// 保证右键里的「剪切」与别处按钮同词（中文取 yml 的 `zh-CN`，其余回落 `en`）。
struct Labels {
    go_to_definition: &'static str,
    code_actions: &'static str,
    cut: &'static str,
    copy: &'static str,
    paste: &'static str,
    select_all: &'static str,
}

fn labels() -> Labels {
    let locale = gpui_kit::component::locale();
    if locale.starts_with("zh") {
        Labels {
            go_to_definition: "跳转到定义",
            code_actions: "显示代码操作",
            cut: "剪切",
            copy: "复制",
            paste: "粘贴",
            select_all: "全选",
        }
    } else {
        Labels {
            go_to_definition: "Go to Definition",
            code_actions: "Show Code Actions",
            cut: "Cut",
            copy: "Copy",
            paste: "Paste",
            select_all: "Select All",
        }
    }
}

/// 一行菜单项要做的事（`Copy`：全是无载荷 / `&'static str` 的标签，测试里按值逐条比对）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    GoToDefinition,
    ToggleCodeActions,
    Cut,
    Copy,
    Paste,
    SelectAll,
    /// 切换光标行书签（`nav.toggle-bookmark` 同一条派发路径）
    ToggleBookmark,
    /// 给光标行写 / 改说明（`nav.bookmark-note`）
    BookmarkNote,
    /// 书签管理器（`nav.bookmark-manager`）
    BookmarkManager,
    /// 直接用这个分隔符对齐（`editor_model::align::align_lines` 的入参）
    Align(&'static str),
    /// 打开「对齐」浮层自己填分隔符（全仓只有状态栏那一种浮层形态）
    AlignCustom,
}

/// 一条菜单项
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub label: String,
    pub kind: Kind,
    pub enabled: bool,
}

/// 菜单结构的"行"（分隔线不是项，单独一档）
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Row {
    Separator,
    Item(Entry),
}

/// 算本帧菜单：`capabilities` 是内核给的当拍能力，`alignable` 是"正文此刻能对齐吗"
///
/// `alignable` 由调用方（`EditorBody::align_readiness`）算：可编辑 + 选区覆盖 ≥ 2 行。
/// 对齐三条**始终出现**（不可用时置灰而不是消失——菜单少一条就等于功能不可达，
/// 与 `chrome::menu` 同一口径），用户不选中也能从右键里看见这个能力。
pub fn plan(capabilities: &InputContextMenuCapabilities, alignable: bool) -> Vec<Row> {
    let labels = labels();
    let enabled = !capabilities.is_disabled();
    // 只读输入仍可导航（跳转 / 复制），只有"会改文本"的项才按可编辑置灰
    let editable = enabled && !capabilities.is_readonly();
    let mut rows = Vec::new();

    if capabilities.is_code_editor() {
        rows.push(item(
            labels.go_to_definition,
            Kind::GoToDefinition,
            enabled && capabilities.has_definition(),
        ));
        rows.push(item(
            labels.code_actions,
            Kind::ToggleCodeActions,
            editable && capabilities.has_code_actions(),
        ));
        rows.push(Row::Separator);
    }
    rows.push(item(
        labels.cut,
        Kind::Cut,
        editable && capabilities.is_copyable(),
    ));
    rows.push(item(labels.copy, Kind::Copy, capabilities.is_copyable()));
    rows.push(item(labels.paste, Kind::Paste, editable));
    rows.push(Row::Separator);
    rows.push(item(labels.select_all, Kind::SelectAll, enabled));
    // 书签一节：三项都只动面板状态（不碰文本），只读文档也放行——旧栈同样摆在正文右键里；
    // 不可编辑时它们仍可用（记位置 / 写说明 / 整理书签不改内容），所以判据是 `enabled` 而非
    // `editable`，与「对齐」那一节按选区置灰的方式不同。
    rows.push(Row::Separator);
    rows.push(item("切换书签", Kind::ToggleBookmark, enabled));
    rows.push(item("书签说明…", Kind::BookmarkNote, enabled));
    rows.push(item("书签管理器…", Kind::BookmarkManager, enabled));
    rows.push(Row::Separator);
    for preset in PRESETS {
        rows.push(item(
            format!("按「{preset}」对齐"),
            Kind::Align(preset),
            alignable,
        ));
    }
    rows.push(item(
        "自定义分隔符…".to_string(),
        Kind::AlignCustom,
        alignable,
    ));
    rows
}

fn item(label: impl Into<String>, kind: Kind, enabled: bool) -> Row {
    Row::Item(Entry {
        label: label.into(),
        kind,
        enabled,
    })
}

/// 把结构装进内核的原生菜单（菜单项的选中 → `window.dispatch_action`，与键位同一条路）
pub fn render(mut menu: NativeMenu, rows: Vec<Row>) -> NativeMenu {
    for row in rows {
        menu = match row {
            Row::Separator => menu.separator(),
            Row::Item(entry) => {
                let disabled = !entry.enabled;
                match entry.kind {
                    Kind::GoToDefinition => {
                        menu.menu_with_disabled(entry.label, disabled, Box::new(GoToDefinition))
                    }
                    Kind::ToggleCodeActions => {
                        menu.menu_with_disabled(entry.label, disabled, Box::new(ToggleCodeActions))
                    }
                    Kind::Cut => menu.menu_with_disabled(entry.label, disabled, Box::new(Cut)),
                    Kind::Copy => menu.menu_with_disabled(entry.label, disabled, Box::new(Copy)),
                    Kind::Paste => menu.menu_with_disabled(entry.label, disabled, Box::new(Paste)),
                    Kind::SelectAll => {
                        menu.menu_with_disabled(entry.label, disabled, Box::new(SelectAll))
                    }
                    Kind::ToggleBookmark => {
                        menu.menu_with_disabled(entry.label, disabled, Box::new(ToggleBookmark))
                    }
                    Kind::BookmarkNote => {
                        menu.menu_with_disabled(entry.label, disabled, Box::new(BookmarkNote))
                    }
                    Kind::BookmarkManager => {
                        menu.menu_with_disabled(entry.label, disabled, Box::new(BookmarkManager))
                    }
                    Kind::Align(separator) => menu.menu_with_disabled(
                        entry.label,
                        disabled,
                        Box::new(AlignSelection {
                            separator: separator.to_string(),
                        }),
                    ),
                    Kind::AlignCustom => {
                        menu.menu_with_disabled(entry.label, disabled, Box::new(AlignCustom))
                    }
                }
            }
        };
    }
    menu
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels_of(rows: &[Row]) -> Vec<&str> {
        rows.iter()
            .filter_map(|row| match row {
                Row::Item(entry) => Some(entry.label.as_str()),
                Row::Separator => None,
            })
            .collect()
    }

    /// 按**种类**取可点性（不按文案：内置项文案随 locale 变，断言不该跟着变）
    fn enabled_of(rows: &[Row], kind: Kind) -> Option<bool> {
        rows.iter().find_map(|row| match row {
            Row::Item(entry) if entry.kind == kind => Some(entry.enabled),
            _ => None,
        })
    }

    fn has_kind(rows: &[Row], kind: Kind) -> bool {
        rows.iter()
            .any(|row| matches!(row, Row::Item(entry) if entry.kind == kind))
    }

    #[test]
    fn code_editor_keeps_the_builtin_items() {
        let caps = InputContextMenuCapabilities::new()
            .code_editor(true)
            .selection(true);
        let rows = plan(&caps, false);
        // 内置六项一件不少（复刻的底线：替换菜单不等于删菜单），再加书签三项 + 对齐四条
        assert_eq!(labels_of(&rows).len(), 13);
        for kind in [
            Kind::GoToDefinition,
            Kind::ToggleCodeActions,
            Kind::Cut,
            Kind::Copy,
            Kind::Paste,
            Kind::SelectAll,
            Kind::ToggleBookmark,
            Kind::BookmarkNote,
            Kind::BookmarkManager,
        ] {
            assert!(has_kind(&rows, kind), "{kind:?} 不在菜单里");
        }
        // 分组不变：定义 / 代码操作 | 剪切 / 复制 / 粘贴 | 全选 | 书签 | 对齐
        let separators = rows.iter().filter(|row| **row == Row::Separator).count();
        assert_eq!(separators, 4);
    }

    #[test]
    fn bookmark_rows_survive_read_only_documents() {
        // 书签只动面板状态、不改文本：只读文档里三项也必须可点（与「剪切 / 粘贴」不同）
        let caps = InputContextMenuCapabilities::new()
            .code_editor(true)
            .readonly(true);
        let rows = plan(&caps, false);
        for kind in [
            Kind::ToggleBookmark,
            Kind::BookmarkNote,
            Kind::BookmarkManager,
        ] {
            assert_eq!(enabled_of(&rows, kind), Some(true), "{kind:?}");
        }
    }

    #[test]
    fn alignment_rows_are_present_but_disabled_without_a_selection() {
        let caps = InputContextMenuCapabilities::new().code_editor(true);
        let rows = plan(&caps, false);
        // 不可对齐时也必须在菜单里（置灰 ≠ 消失）
        for kind in [
            Kind::Align("="),
            Kind::Align("AS"),
            Kind::Align(","),
            Kind::AlignCustom,
        ] {
            assert_eq!(enabled_of(&rows, kind), Some(false), "{kind:?}");
        }
    }

    #[test]
    fn alignment_rows_turn_on_when_alignable() {
        let caps = InputContextMenuCapabilities::new()
            .code_editor(true)
            .selection(true);
        let rows = plan(&caps, true);
        for kind in [
            Kind::Align("="),
            Kind::Align("AS"),
            Kind::Align(","),
            Kind::AlignCustom,
        ] {
            assert_eq!(enabled_of(&rows, kind), Some(true), "{kind:?}");
        }
    }

    #[test]
    fn readonly_only_disables_the_items_that_write() {
        let caps = InputContextMenuCapabilities::new()
            .code_editor(true)
            .readonly(true)
            .selection(true);
        let rows = plan(&caps, false);
        assert_eq!(enabled_of(&rows, Kind::Cut), Some(false));
        assert_eq!(enabled_of(&rows, Kind::Paste), Some(false));
        // 复制 / 全选 / 跳转不写文本，只读也不该灰
        assert_eq!(enabled_of(&rows, Kind::Copy), Some(true));
        assert_eq!(enabled_of(&rows, Kind::SelectAll), Some(true));
    }

    #[test]
    fn non_code_editor_drops_definition_and_code_actions() {
        let caps = InputContextMenuCapabilities::new().selection(true);
        let rows = plan(&caps, false);
        assert!(!has_kind(&rows, Kind::GoToDefinition));
        assert!(!has_kind(&rows, Kind::ToggleCodeActions));
        assert_eq!(
            labels_of(&rows).len(),
            11,
            "非代码编辑器：六项里少两项 + 书签三项 + 对齐四项"
        );
    }

    #[test]
    fn alignment_labels_name_the_separator() {
        let caps = InputContextMenuCapabilities::new();
        let labels = labels_of(&plan(&caps, true))
            .iter()
            .map(|label| label.to_string())
            .collect::<Vec<_>>();
        assert!(labels.iter().any(|label| label == "按「=」对齐"));
        assert!(labels.iter().any(|label| label == "按「AS」对齐"));
        assert!(labels.iter().any(|label| label == "按「,」对齐"));
        assert!(labels.iter().any(|label| label == "自定义分隔符…"));
    }
}
