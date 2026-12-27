// 责任: 编辑落点表的断言——命令表 22 条全部有落点、四类分类正确、只读态只拦改文本的动作、
// 行注释的纯计算与语言能力一致。
//
// 断言口径: 只测表与纯函数。真正由内核执行的部分（`input::*` 动作、`replace` 落回）需要有窗口的
// L3 才能验，与 M4-12 一起；`KernelAction::name()` 与 `input::` 类型名逐字一致由编译器保证。

use std::ops::Range;

use editor_model::command::{COMMANDS, by_id};
use editor_model::edit::toggle_line_comment;
use editor_model::ids::CommandId;
use editor_model::lang::registry::{PLAIN_PROFILE, SQL_PROFILE};
use gpui_kit::Action as _;
use rds_editor_ui::body::edit_commands::{
    KernelAction, Refusal, Route, TextAction, allowed, comment_plan, route, route_of,
    unrouted_commands,
};
use rds_editor_ui::{commands, panel::HANDLED};

#[test]
fn every_command_has_a_route() {
    assert!(unrouted_commands().is_empty(), "命令表里有标签没落点");
    for spec in COMMANDS {
        let tagged = route(spec.action.tag());
        assert!(tagged.is_some(), "标签未分类: {}", spec.action.tag());
        assert!(
            route_of(spec.id).is_some(),
            "按 id 查不到落点: {}",
            spec.id.as_str()
        );
    }
}

#[test]
fn routes_land_where_they_should() {
    assert_eq!(
        route("edit.complete"),
        Some(Route::Kernel(KernelAction::Complete)),
        "补全是内核动作"
    );
    assert_eq!(
        route("edit.toggle-comment"),
        Some(Route::Text(TextAction::ToggleComment)),
        "行注释由本地算"
    );
    for tag in [
        "nav.toggle-bookmark",
        "nav.next-bookmark",
        "nav.prev-bookmark",
        "nav.bookmark-note",
        "nav.bookmark-manager",
    ] {
        assert_eq!(route(tag), Some(Route::Panel), "书签只动面板状态: {tag}");
    }
    for tag in [
        "doc.save",
        "doc.save-as",
        "doc.open",
        "panel.close",
        "edit.format",
        "run.execute",
        "run.execute-all",
        "run.script",
        // 停止执行（刀 D-6）：中断请求交宿主发，UI 不改文本
        "run.cancel",
        // 遇错即停（刀 D-8）：开关位在宿主，UI 只发标签
        "run.toggle-stop-on-error",
        "lsp.signature-help",
        "help.function-manual",
        "result.export",
        "lsp.toggle",
    ] {
        assert_eq!(route(tag), Some(Route::Host), "宿主接管: {tag}");
    }
}

#[test]
fn unknown_tag_has_no_route() {
    assert_eq!(route("edit.nope"), None, "表外标签必须返回 None");
    assert_eq!(route(""), None);
    assert_eq!(route("Edit.Format"), None, "标签区分大小写");
    assert_eq!(
        route_of(CommandId::new("editor.nope")),
        None,
        "命令表里查不到就没有落点"
    );
    assert_eq!(
        by_id(CommandId::new("editor.execute")).map(|s| s.action.tag()),
        Some("run.execute")
    );
}

#[test]
fn only_text_changing_actions_are_mutating() {
    for action in [
        KernelAction::Undo,
        KernelAction::Redo,
        KernelAction::Indent,
        KernelAction::Outdent,
        KernelAction::Backspace,
        KernelAction::Delete,
        KernelAction::Cut,
        KernelAction::Paste,
        KernelAction::Complete,
    ] {
        assert!(action.mutates_text(), "{:?} 会改文本", action);
    }
    for action in [
        KernelAction::SelectAll,
        KernelAction::Copy,
        KernelAction::AddCursorAbove,
        KernelAction::AddCursorBelow,
        KernelAction::GoToDefinition,
        KernelAction::ToggleCodeActions,
    ] {
        assert!(!action.mutates_text(), "{:?} 不改文本", action);
    }
}

#[test]
fn read_only_refuses_mutating_routes_only() {
    assert_eq!(
        allowed(Route::Kernel(KernelAction::Indent), true),
        Err(Refusal::ReadOnly)
    );
    assert_eq!(
        allowed(Route::Text(TextAction::ToggleComment), true),
        Err(Refusal::ReadOnly)
    );
    assert_eq!(allowed(Route::Kernel(KernelAction::Copy), true), Ok(()));
    assert_eq!(
        allowed(Route::Kernel(KernelAction::SelectAll), true),
        Ok(())
    );
    assert_eq!(allowed(Route::Panel, true), Ok(()), "书签在只读态也能用");
    assert_eq!(
        allowed(Route::Host, true),
        Ok(()),
        "宿主动作的可用性由谓词管，本表不拦"
    );
}

#[test]
fn toggle_comment_rules_are_borrowed_from_the_model() {
    let text = "SELECT 1;\nSELECT 2;\n";
    let plan = comment_plan(&SQL_PROFILE, text, 0..text.len()).expect("SQL 有行注释语法");
    assert!(plan.commented, "整块未注释 → 加注释");
    assert!(
        !comment_plan(&SQL_PROFILE, &plan.text, plan.selection.clone())
            .expect("回推可再算")
            .commented,
        "再按一次回到未注释"
    );
    assert!(
        plan.text.contains("-- SELECT 1;"),
        "注释加在行首缩进之后: {}",
        plan.text
    );
    assert_eq!(
        comment_plan(&PLAIN_PROFILE, text, 0..text.len()),
        None,
        "纯文本语言没有行注释语法"
    );
    assert_eq!(
        toggle_line_comment(PLAIN_PROFILE.comment, text, 0..text.len()),
        None,
        "同一判据在模型侧一致"
    );
}

#[test]
fn comment_plan_marks_the_whole_block_for_the_caller() {
    let text = "a\nb";
    let plan = comment_plan(&SQL_PROFILE, text, 0..1).expect("单行也能注释");
    assert_eq!(plan.replaced, 0..1, "只替换光标所在的那一行");
    assert_eq!(plan.selection, 0..plan.block.len(), "落回选区=被改的块");
    assert_eq!(plan.block, "-- a", "前缀加空格，保持缩进");
    let cursor_only: Range<usize> = 0..0;
    assert!(
        comment_plan(&SQL_PROFILE, text, cursor_only).is_some(),
        "零宽选区按行处理"
    );
}

#[test]
fn doc_actions_close_over_the_handler_table_both_ways() {
    // ① 每个声明的动作，标签必须有人接、且有落点
    for tag in commands::ALL {
        assert!(HANDLED.contains(tag), "动作声明的标签没有处理器: {tag}");
        assert!(route(tag).is_some(), "动作声明的标签没有落点: {tag}");
    }
    // 33 = 原有 17 条 + F-4a 补的四条（执行当前语句 / 执行选区 / 新结果集 / 历史）
    //      + 执行计划（第九刀）+ 插入模板（第十一刀）+ 血缘 / 资源（刀 7）+ 方言转译（刀 6）
    //      + 分批执行（刀 8 `ExecBatch`）+ 事务开关（刀 9 `TxAutoCommit`）
    //      + 解释计划（本地逻辑算子图）
    //      + 跳格（C4：下一个 / 上一个单元）
    //      + 书签管理器（书签回归刀 2）
    //      + 停止执行（刀 D-6）
    //      + 遇错即停（刀 D-8）
    //      + 折叠 / 展开 / 全部折叠 / 全部展开（刀 D-10）
    assert_eq!(commands::ALL.len(), 38, "编辑器面板文档命令是 38 条");
    let mut unique = commands::ALL.to_vec();
    unique.sort_unstable();
    unique.dedup();
    assert_eq!(unique.len(), commands::ALL.len(), "同一条标签声明了两次");

    // ② 反方向：处理器表里除结果集专属那条，每条都得有动作类型
    // （否则键位层按得下、新栈却没装这个动作）
    for tag in HANDLED {
        if *tag == "result.export" {
            continue;
        }
        assert!(
            commands::ALL.contains(tag),
            "处理器表里有标签没动作类型: {tag}"
        );
    }
}

#[test]
fn action_names_are_namespaced_apart_from_the_legacy_crate() {
    // 旧 crate 的动作名是 `editor::*`；同一份键位表绑两套会一个键触发两次，
    // 所以新命名空间必须是别的名字（这里是 `editor_ui::*`）
    assert_eq!(commands::ToggleBookmark.name(), "editor_ui::ToggleBookmark");
    assert_eq!(commands::BookmarkNote.name(), "editor_ui::BookmarkNote");
    for tag in commands::ALL {
        assert!(!tag.starts_with("editor:"), "标签不得带命名空间前缀: {tag}");
    }
}
