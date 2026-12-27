// 责任: L3 面板断言——结构 / 生命周期 / 视图状态 / 命令分发四组，全部走公开方法，不启动 GPUI。
//! L3（无窗口）面板断言：结构、生命周期、视图状态、命令分发。
//!
//! 这里不启动 GPUI：M4-1 的面板只有判据与方法，渲染在 M4-2 之后接上。本文件用外部 crate 视角
//! 构造 `EditorPanel`——只能经 `new` 与方法读写。`panel/mod.rs` 的字段全私有，因此"不经方法
//! 也能改状态"在 crate 外不成立；本文件只走方法，也就同时证明了这一点可行。

use editor_model::command::{self, Place, SpecView};
use editor_model::ids::{CommandId, DocumentId};
use editor_model::lang::registry::{PLAIN, PYTHON};
use editor_model::session::BackendKind;
use editor_model::spec::Shape;
use rds_editor_ui::panel::{
    DEFAULT_RESULT_HEIGHT, DocView, EditorPanel, HANDLED, MIN_RESULT_HEIGHT, Phase, RevTrace,
    SessionView, action_of, entries, handled_action,
};

// ---------------------------------------------------------------- 夹具

fn single_plain() -> SpecView {
    SpecView {
        shape: Shape::Single,
        lang: PLAIN,
        can_line_comment: true,
        has_runnable: false,
        can_fold: false,
    }
}

fn single_python() -> SpecView {
    SpecView {
        shape: Shape::Single,
        lang: PYTHON,
        can_line_comment: true,
        has_runnable: true,
        can_fold: true,
    }
}

fn panel_with(spec: SpecView, doc: DocView, session: SessionView) -> EditorPanel {
    EditorPanel::new(DocumentId::new("doc-1"), spec, doc, session)
}

fn editable_panel() -> EditorPanel {
    panel_with(
        single_plain(),
        DocView::new("查询文本.txt", 4),
        SessionView::new(BackendKind::Process, "进程"),
    )
}

fn find_enabled(panel: &EditorPanel, place: Place, id: &str) -> bool {
    entries(panel, place)
        .iter()
        .find(|entry| entry.spec.id.as_str() == id)
        .unwrap_or_else(|| panic!("命令 {id} 不在 {place:?} 位置"))
        .enabled
}

// ---------------------------------------------------------------- 结构

#[test]
fn 新建面板即打开并激活() {
    let panel = editable_panel();
    assert_eq!(panel.phase(), Phase::Active);
    assert_eq!(panel.document_id().as_str(), "doc-1");
    assert_eq!(panel.title(), "查询文本.txt");
    assert_eq!(panel.rev(), 4);
    assert!(!panel.dirty());
    assert!(!panel.read_only());
    // 语言服务策略默认 `Off`：面板本身不知道语言，策略由 `EditorView::new` 按档案装上（C5）
    assert_eq!(panel.lsp_policy(), editor_model::lang::LspPolicy::Off);
    assert!(!panel.lsp_enabled(), "没装策略前不能自称开着语言服务");
    assert!(!panel.lsp_switchable(), "没有策略就没有开关");
    assert!(!panel.lsp_ready());
    assert!(!panel.lsp_active());
}

#[test]
fn 面板只读快照与面板状态互不串写() {
    let panel = editable_panel();
    // 会话快照是只读视图：读出来的是当前绑定，不是一份可变副本
    assert_eq!(panel.session().backend(), Some(BackendKind::Process));
    assert_eq!(panel.session().label(), "进程");
    // 面板视图状态从默认值起步
    assert_eq!(panel.state().scroll_top(), 0.0);
    assert_eq!(panel.state().result_height(), DEFAULT_RESULT_HEIGHT);
}

// ---------------------------------------------------------------- 生命周期

#[test]
fn 生命周期四步与重复调用都幂等() {
    let mut panel = editable_panel();
    panel.deactivate();
    assert_eq!(panel.phase(), Phase::Background);
    panel.activate();
    assert_eq!(panel.phase(), Phase::Active);
    panel.close();
    assert_eq!(panel.phase(), Phase::Closed);
    // 关闭状态下失焦是空动作
    panel.deactivate();
    assert_eq!(panel.phase(), Phase::Closed);
    panel.reopen();
    assert_eq!(panel.phase(), Phase::Active);
    // 已经开着的面板再 reopen 不改阶段
    panel.reopen();
    assert_eq!(panel.phase(), Phase::Active);
}

#[test]
fn 关闭后重开保留文档身份() {
    let mut panel = editable_panel();
    panel.close();
    panel.reopen();
    assert_eq!(panel.document_id().as_str(), "doc-1");
    assert_eq!(panel.rev(), 4);
}

// ---------------------------------------------------------------- rev 重载

#[test]
fn rev_前进触发重建并清滚动() {
    let mut panel = editable_panel();
    panel.state_mut().scroll_to(120.0);
    assert!(panel.state_mut().toggle_bookmark(9));

    let trace = panel.sync_doc(DocView::new("查询文本.txt", 5).with_dirty(true));
    assert_eq!(trace, RevTrace::Reload { from: 4, to: 5 });
    assert_eq!(panel.rev(), 5);
    assert!(panel.dirty());
    // 滚动跟行号绑定：清掉（折叠态归内核，由它按新文本重建候选）
    assert_eq!(panel.state().scroll_top(), 0.0);
    // 书签是用户标记：保留
    assert!(panel.state().has_bookmark(9));
}

#[test]
fn rev_未变与倒流的不同结论() {
    let mut panel = editable_panel();
    let same = panel.sync_doc(DocView::new("改了标题", 4).with_dirty(false));
    assert_eq!(same, RevTrace::Same);
    // 同 rev 也更新显示用的元数据
    assert_eq!(panel.title(), "改了标题");

    panel.state_mut().scroll_to(60.0);
    let stale = panel.sync_doc(DocView::new("旧快照", 3));
    assert_eq!(stale, RevTrace::Stale);
    // 乱序事件不许把面板倒回去：标题、rev、滚动都保持
    assert_eq!(panel.title(), "改了标题");
    assert_eq!(panel.rev(), 4);
    assert_eq!(panel.state().scroll_top(), 60.0);
}

// ---------------------------------------------------------------- 切执行器

#[test]
fn 切执行器只换绑定不动文档与视图状态() {
    let mut panel = editable_panel();
    panel.state_mut().scroll_to(88.0);
    panel.state_mut().set_result_height(300.0);
    panel.set_has_result(true);
    panel.sync_doc(DocView::new("有改动的文本", 4).with_dirty(true));

    panel.bind_session(SessionView::read_only());
    assert_eq!(panel.session().backend(), None);
    assert_eq!(panel.session().label(), "只读");
    assert_eq!(panel.title(), "有改动的文本");
    assert_eq!(panel.rev(), 4);
    assert!(panel.dirty());
    assert_eq!(panel.state().scroll_top(), 88.0);
    assert_eq!(panel.state().result_height(), 300.0);
    assert!(panel.has_result());
}

// ---------------------------------------------------------------- 视图状态

#[test]
fn 滚动位置拒绝非有限值并夹到零() {
    let mut panel = editable_panel();
    panel.state_mut().scroll_to(-12.0);
    assert_eq!(panel.state().scroll_top(), 0.0);
    panel.state_mut().scroll_to(f32::NAN);
    panel.state_mut().scroll_to(f32::INFINITY);
    assert_eq!(panel.state().scroll_top(), 0.0);
    panel.state_mut().scroll_to(33.5);
    assert_eq!(panel.state().scroll_top(), 33.5);
}

#[test]
fn 结果区高度有下限() {
    let mut panel = editable_panel();
    panel.state_mut().set_result_height(10.0);
    assert_eq!(panel.state().result_height(), MIN_RESULT_HEIGHT);
    panel.state_mut().set_result_height(f32::NAN);
    assert_eq!(panel.state().result_height(), MIN_RESULT_HEIGHT);
    panel.state_mut().set_result_height(400.0);
    assert_eq!(panel.state().result_height(), 400.0);
}

#[test]
fn 书签切换与前后跳转都会绕回() {
    let mut panel = editable_panel();
    assert!(panel.state_mut().toggle_bookmark(3));
    assert!(panel.state_mut().toggle_bookmark(11));
    // 另一行打上再取消：集合仍是 {3, 11}
    assert!(panel.state_mut().toggle_bookmark(5));
    assert!(!panel.state_mut().toggle_bookmark(5));

    assert_eq!(panel.state().next_bookmark(4), Some(11));
    assert_eq!(panel.state().next_bookmark(11), Some(3));
    assert_eq!(panel.state().prev_bookmark(11), Some(3));
    assert_eq!(panel.state().prev_bookmark(0), Some(11));
    assert_eq!(panel.state().next_bookmark(0), Some(3));

    let empty = editable_panel();
    assert_eq!(empty.state().next_bookmark(0), None);
    assert_eq!(empty.state().prev_bookmark(0), None);
}

// ---------------------------------------------------------------- 命令分发

#[test]
fn 工具栏顺序等于命令表工具栏顺序() {
    // 本用例钉的是 `panel.entries`（命令表口径的通用出口）；**真正的工具栏顺序来自
    // `ToolbarLayout`**（M7-F-4 主体，见 `tests/chrome.rs` 的布局口径用例），这里只管
    // "按位置过滤时顺序仍取命令表顺序、不二次排序"。
    let panel = editable_panel();
    let expected: Vec<&str> = command::placed(Place::Toolbar)
        .map(|s| s.id.as_str())
        .collect();
    let got: Vec<&str> = panel
        .entries(Place::Toolbar)
        .iter()
        .map(|e| e.spec.id.as_str())
        .collect();
    assert_eq!(got, expected);
    assert_eq!(panel.entry_count(Place::Toolbar), expected.len());
    // 三个位置共用同一张表：菜单是全集，另外两个位置都含在它里面
    assert!(panel.entry_count(Place::Toolbar) <= panel.entry_count(Place::Menu));
    assert!(panel.entry_count(Place::Palette) <= panel.entry_count(Place::Menu));
}

#[test]
fn 可编辑未改动时有执行器的位面() {
    let panel = editable_panel();
    // 没有改动：保存灰；另存为亮（可编辑）
    assert!(!find_enabled(&panel, Place::Toolbar, "editor.save"));
    assert!(find_enabled(&panel, Place::Toolbar, "editor.save-as"));
    assert!(find_enabled(&panel, Place::Toolbar, "editor.open"));
    // 有执行器 + 可编辑：执行亮
    assert!(find_enabled(&panel, Place::Toolbar, "editor.execute"));
    // 该语言不能按进程跑：运行脚本灰
    assert!(!find_enabled(&panel, Place::Toolbar, "editor.run-script"));
    // 没有结果：导出灰
    assert!(!find_enabled(
        &panel,
        Place::Toolbar,
        "editor.export-result"
    ));
}

#[test]
fn 脏与非脏只影响保存() {
    let mut panel = editable_panel();
    panel.sync_doc(DocView::new("查询文本.txt", 4).with_dirty(true));
    assert!(find_enabled(&panel, Place::Toolbar, "editor.save"));
    panel.sync_doc(DocView::new("查询文本.txt", 4).with_dirty(false));
    assert!(!find_enabled(&panel, Place::Toolbar, "editor.save"));
}

#[test]
fn 只读把编辑与执行类命令全部熄掉() {
    let read_only = panel_with(
        single_python(),
        DocView::new("只读文本", 1)
            .with_read_only(true)
            .with_dirty(true),
        SessionView::read_only(),
    );
    assert!(!find_enabled(&read_only, Place::Toolbar, "editor.save"));
    assert!(!find_enabled(&read_only, Place::Toolbar, "editor.save-as"));
    assert!(!find_enabled(
        &read_only,
        Place::Toolbar,
        "editor.toggle-comment"
    ));
    assert!(!find_enabled(&read_only, Place::Toolbar, "editor.format"));
    assert!(!find_enabled(&read_only, Place::Toolbar, "editor.execute"));
    assert!(!find_enabled(
        &read_only,
        Place::Toolbar,
        "editor.run-script"
    ));
    // 打开 / 关闭不依赖文档状态
    assert!(find_enabled(&read_only, Place::Toolbar, "editor.open"));
    assert!(find_enabled(&read_only, Place::Menu, "editor.close"));
}

#[test]
fn 有执行器但只读仍不能执行() {
    let panel = panel_with(
        single_python(),
        DocView::new("只读文本", 1).with_read_only(true),
        SessionView::new(BackendKind::Connection, "连接"),
    );
    assert!(!find_enabled(&panel, Place::Toolbar, "editor.execute"));
}

#[test]
fn 语言服务开关与就绪位共同决定签名帮助() {
    use editor_model::lang::LspPolicy;
    use editor_model::lang::registry::{JEDI, SQL_PROFILE};

    let mut panel = editable_panel();
    // 外部服务那一档才谈得上"开关"：Python 档案暂为 `Off`（外部驱动未落），这里直接摆一条
    // 外部策略——断的是面板的开关语义，不是某门语言的档案取值
    panel.set_lsp_policy(LspPolicy::On {
        launch: JEDI,
        autostart: true,
    });
    assert!(panel.lsp_switchable());
    assert!(!find_enabled(
        &panel,
        Place::Palette,
        "editor.signature-help"
    ));
    panel.set_lsp_ready(true);
    assert!(panel.lsp_active());
    assert!(find_enabled(
        &panel,
        Place::Palette,
        "editor.signature-help"
    ));
    // 用户关掉之后：就绪位还在，但命令必须消失
    assert!(!panel.toggle_lsp());
    assert!(!panel.lsp_active());
    assert!(panel.lsp_ready());
    assert!(!find_enabled(
        &panel,
        Place::Palette,
        "editor.signature-help"
    ));

    // 内置引擎（SQL）：语言服务恒在、没有开关，签名帮助也不该出现（内置引擎不给签名）
    let mut builtin = editable_panel();
    builtin.set_lsp_policy(SQL_PROFILE.lsp);
    assert_eq!(builtin.lsp_policy(), LspPolicy::Builtin);
    assert!(builtin.lsp_enabled(), "内置引擎算开着");
    assert!(!builtin.lsp_switchable(), "内置引擎没有开关");
    assert!(builtin.toggle_lsp(), "切不动：仍是开着的");
    assert!(!builtin.lsp_active(), "内置引擎没有外部服务的就绪态");
    assert!(!find_enabled(
        &builtin,
        Place::Palette,
        "editor.signature-help"
    ));
    assert!(!find_enabled(&builtin, Place::Toolbar, "editor.toggle-lsp"));

    // 没有语言服务（Off）：状态栏不摆那一格，也不摆开关
    let mut none = editable_panel();
    none.set_lsp_policy(LspPolicy::Off);
    assert!(!none.lsp_enabled());
    assert_eq!(none.lsp_label(), None);
}

#[test]
fn 语言服务的状态栏文案按策略分三档() {
    use editor_model::lang::LspPolicy;
    use editor_model::lang::registry::{JEDI, SQL_PROFILE};

    let mut panel = editable_panel();
    assert_eq!(panel.lsp_label(), None, "默认没装策略：不摆这一格");
    panel.set_lsp_policy(SQL_PROFILE.lsp);
    assert_eq!(panel.lsp_label(), Some("内置引擎"), "SQL 说内置引擎");
    // 外部服务一档：Python 档案暂为 `Off`，这里直接摆一条外部策略（同上一条用例的理由）
    panel.set_lsp_policy(LspPolicy::On {
        launch: JEDI,
        autostart: true,
    });
    assert_eq!(panel.lsp_label(), Some("语言服务"), "外部服务说语言服务");
    panel.toggle_lsp();
    assert_eq!(panel.lsp_label(), None, "用户关掉就不摆");
    panel.set_lsp_policy(LspPolicy::Off);
    assert_eq!(panel.lsp_label(), None, "Off 也不摆（不是「关着」）");
}

#[test]
fn 有结果才能导出() {
    let mut panel = editable_panel();
    panel.set_has_result(true);
    assert!(find_enabled(&panel, Place::Toolbar, "editor.export-result"));
}

#[test]
fn 命令表里每条动作都有处理器且没有多余标签() {
    for spec in command::COMMANDS {
        assert!(
            handled_action(spec.action.tag()),
            "命令 {} 的动作 {} 在 ui 侧没有处理器",
            spec.id.as_str(),
            spec.action.tag()
        );
        assert_eq!(action_of(spec.id), Some(spec.action.tag()));
    }
    // 反向：HANDLED 里不许有命令表之外的标签（避免"声明了但没人问"的死条目）
    for tag in HANDLED {
        assert!(
            command::COMMANDS
                .iter()
                .any(|spec| spec.action.tag() == *tag),
            "ui 声明了动作 {tag}，命令表里却没有对应命令"
        );
    }
}

#[test]
fn 非法命令_id_返回_none() {
    assert_eq!(action_of(CommandId::new("editor.不存在")), None);
    assert!(!handled_action("editor.不存在"));
}
