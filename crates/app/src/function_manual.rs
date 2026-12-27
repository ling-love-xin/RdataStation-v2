// 责任: 函数手册弹层——把 `rds_sql::function_manual::MANUAL` 翻成 gpui-kit 命令面板的条目，
// 确认后把「名字()」插到触发那份文档的光标处。
//
// 边界: 函数目录只认 `rds-sql` 那一份（本层不改写名字 / 说明 / 分类）；筛选与键盘导航
// 交给 `command::{Command, CommandState}`（不自绘搜索框与列表）；插入动作回
// `EditorView::insert_function_call`（只读拦截在视图层，本层不另判一遍）。
//
// 为什么是宿主的活：`rds-sql` 不在 editor/ui 的允许依赖里（门禁 ②），目录必须由宿主注入；
// 这条命令（`help.function-manual`）本来就在 `edit_commands::route` 里归 Host。

use editor_ui::panel::EditorView;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::command::{Command, CommandItem, CommandState};
use gpui_kit::*;

use rds_sql::{MANUAL, ManualEntry};

/// 打开函数手册，并把它绑在 `view` 这份文档上（确认后插进这份文档）
pub fn open(window: &mut Window, cx: &mut App, view: Entity<EditorView>) {
    // 面板状态在开窗前建：`open_dialog` 的 builder 每帧重跑，里面 `cx.new` 会一帧造一个实体
    let state = cx.new(|cx| CommandState::new(window, cx));
    let palette = state.clone();
    let target = view.clone();

    window.open_dialog(cx, move |dialog, _window, _cx| {
        // builder 每帧重跑：句柄每帧克隆一次（Entity 是引用计数，不搬视图）
        let target = target.clone();
        let palette = Command::new(&palette)
            .placeholder("搜索函数：名称 / 中文 / 分类")
            .max_h(rems(26.))
            .items(MANUAL.iter().map(command_item))
            .on_confirm(move |path, window, cx| {
                let Some(entry) = MANUAL.get(path.row) else {
                    return;
                };
                let name = entry.name;
                window.close_dialog(cx);
                target.update(cx, |view, view_cx| {
                    view.insert_function_call(name, window, view_cx);
                });
            });
        dialog.title("函数手册").child(palette)
    });

    // 打开即聚焦搜索框：这扇窗只有一个输入点，不该让用户先 Tab 一下
    state.update(cx, |state, cx| state.focus(window, cx));
}

/// 一条函数 → 一条命令面板条目
///
/// `label` 只放函数名（面板会按它高亮命中）；中文描述、分类与别名都进 `keywords`，
/// 这样"拼接""窗口"这类中文输入也能搜到（目录本身已按这个口径写过关键词）。
fn command_item(entry: &ManualEntry) -> CommandItem {
    CommandItem::new()
        .label(entry.name)
        .keywords(keywords_for(entry))
}

/// 检索关键词（从目录条目现算，纯函数便于钉口径）
fn keywords_for(entry: &ManualEntry) -> Vec<SharedString> {
    std::iter::once(entry.category.label())
        .chain(std::iter::once(entry.zh))
        .chain(entry.keywords.iter().copied())
        .map(SharedString::from)
        .collect()
}

#[cfg(test)]
mod tests {
    // 安全模式：显式列举（`use super::*` 会把 gpui-kit 的测试宏一起拉进来）
    use super::keywords_for;
    use rds_sql::MANUAL;

    #[test]
    fn keywords_carry_category_description_and_aliases() {
        // 直接拿目录里的 SUBSTR：中文描述是"从指定位置截取子串"，别名含"子串"
        let entry = MANUAL
            .iter()
            .find(|entry| entry.name == "SUBSTR")
            .expect("目录里必须有 SUBSTR（搜索样例）");
        let keywords = keywords_for(entry);
        assert!(
            keywords.iter().any(|word| word.as_ref() == entry.zh),
            "中文描述必须进关键词，否则中文搜索搜不到：{keywords:?}"
        );
        assert!(
            keywords
                .iter()
                .any(|word| word.as_ref() == entry.category.label()),
            "分类名必须进关键词：{keywords:?}"
        );
        assert!(
            entry
                .keywords
                .iter()
                .all(|alias| keywords.iter().any(|word| word.as_ref() == *alias)),
            "目录里的别名一个都不能丢：{keywords:?}"
        );
    }
}
