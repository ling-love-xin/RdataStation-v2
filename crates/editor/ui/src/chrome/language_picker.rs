// 责任: 状态栏语言段的交互入口——一个按钮 + 以该按钮为锚的菜单，列表取语言注册表，
// 点击回 `EditorView::set_language`（换档案、换着色、换缩进）。
//
// 边界: 本层不持久化、不写 `DocMeta`、不碰 store——"语言落盘"是宿主的事（宿主订阅视图事件
// 后写便携层元数据）。这里只回答"点哪一项 = 切到哪个语言"。
//
// 口径（同 VSCode 的语言选择）：列表 = 注册表全部档案（注册表每加一档就自动出现在这里），
// `纯文本` 固定第一、`自动（按扩展名）` 固定第二（"还没决定"的两档挨着），其余按展示名不区分
// 大小写排序。`自动` 不是"内容嗅探"哨兵：它按**文件名/扩展名**去 syntect 的语法集里查
// （见 `body/syntect_highlight.rs`），查不到就只剩渲染；显式选具体语言仍然是最高优先级。
//
// 与 tree-sitter 的关系: `gpui-kit` 的 `Language::all()` 是**编译期特性**决定的语法全集
// （本构建 = text / json / sql / python / rust / markdown + markdown_inline，见 `Cargo.toml`
// 的 `gpui-kit` features），而注册表是产品侧的档案全集。两者必须同口径——
// `missing_tree_sitter_profiles()` 就是这条不变式的探针，谁打开一个新 grammar 而忘了加档案，
// `tests/status_menu.rs` 会红。

use editor_model::ids::LangId;
use editor_model::lang::registry::{self, LangRegistry};
use gpui_kit::*;

use crate::chrome::status_popup;
use crate::panel::EditorView;

/// 语言段的展示顺序：纯文本固定第一、自动固定第二（VSCode 的 "Plain Text" / "Auto Detect"
/// 同样挨在最前），其余按展示名排序。
pub fn language_entries() -> Vec<&'static editor_model::lang::LangProfile> {
    let mut entries: Vec<&'static editor_model::lang::LangProfile> =
        LangRegistry::new().all().iter().collect();
    entries.sort_by(|left, right| {
        rank(left.id)
            .cmp(&rank(right.id))
            .then_with(|| left.label.to_lowercase().cmp(&right.label.to_lowercase()))
    });
    entries
}

/// 排序档位：纯文本 0、自动 1、其余 2（同一档内再按展示名排）
fn rank(id: LangId) -> u8 {
    if id == registry::PLAIN {
        0
    } else if id == registry::AUTO {
        1
    } else {
        2
    }
}

/// 本构建能解析、但注册表里还没有档案的 tree-sitter 语法名（空 = 语言列表已覆盖全部语法）。
///
/// 两处例外，都不是"漏了档案"，是语法本身不构成一门可选的文档语言：
///   - `text`：它本来就是"不着色"的那一档，对应注册表里的 `纯文本`；
///   - `markdown_inline`：`tree-sitter-markdown` 特性一并带进来的子语法（`markdown` 的行内
///     元素：代码 / 强调 / 链接），由 markdown 档案内部消费，不能单独当语言选。
pub fn missing_tree_sitter_profiles() -> Vec<&'static str> {
    use gpui_kit::component::highlighter::Language;

    let registry = LangRegistry::new();
    Language::all()
        .map(|language| language.name())
        .filter(|name| *name != "text" && *name != "markdown_inline" && registry.resolve(name).is_none())
        .collect()
}

/// 语言段入口：`当前语言名` 按钮 → 档案菜单（当前项打勾），菜单锚在这个按钮上向上开。
pub fn render(current: LangId, entity: Entity<EditorView>) -> AnyElement {
    let registry = LangRegistry::new();
    // 标签取当前档案的展示名；查不到（档案被摘）退回 id 原文——不编别名
    let label = registry
        .get(current)
        .map(|profile| profile.label.to_string())
        .unwrap_or_else(|| current.as_str().to_string());
    status_popup::trigger("editor-language", label, "切换语言", move |menu, _window, _cx| {
        let mut menu = menu.label("语言");
        for profile in language_entries() {
            let id = profile.id;
            let target = entity.clone();
            menu = menu.item(status_popup::item(
                profile.label,
                id == current,
                move |_, _window, cx| {
                    target.update(cx, |view, view_cx| {
                        view.set_language(id, view_cx);
                    });
                },
            ));
        }
        menu
    })
}
