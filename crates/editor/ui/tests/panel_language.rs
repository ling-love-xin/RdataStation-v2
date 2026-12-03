// 责任: 刀 3（语言切换）的窗口级断言——语言段是可点段、点开有选择器、
// 换语言后着色计划 / 缩进 / 状态栏三处同时跟上。
//
// 与 `tests/chrome.rs` 分工：那边钉纯模型（文案与色调），这边钉"落到视图之后"的效果——
// 一个只改了 `SpecView` 却没换 `EditorBody` 档案的实现，会让状态栏写着 Python、
// 正文还按 SQL 上色；这条就是要把它钉住。
//
// 纪律同 `panel_toolbar_chrome.rs`：`#[gpui_kit::test]` 下不通配导入，实体访问包在 `cx.update` 里。

use editor_model::command::SpecView;
use editor_model::ids::DocumentId;
use editor_model::lang::registry::{
    AUTO_PROFILE, PLAIN, PLAIN_PROFILE, PYTHON, PYTHON_PROFILE, SQL, SQL_PROFILE,
};
use editor_model::lang::HighlightPlan;
use editor_model::session::BackendKind;
use editor_model::spec::Shape;
use gpui_kit::TestAppContext;
use rds_editor_ui::chrome::status_bar::{SegmentAction, Slot};
use rds_editor_ui::panel::{DocView, EditorPanel, EditorView, SessionView};

fn draw(cx: &mut gpui_kit::VisualTestContext) {
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
}

/// 造一个指定语言的面板（标题只是展示用，语言由 `SpecView` 决定，不是路径推出来的）
fn panel(lang: editor_model::ids::LangId, title: &str) -> EditorPanel {
    EditorPanel::new(
        DocumentId::new("doc-language"),
        SpecView::new(Shape::Single, lang),
        DocView::new(title, 1),
        SessionView::new(BackendKind::Process, "进程"),
    )
}

#[gpui_kit::test]
fn the_language_segment_is_clickable_and_the_picker_is_drawn(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, mut cx) = cx.add_window_view(|window, cx| {
        EditorView::new(panel(PYTHON, "main.py"), &PYTHON_PROFILE, "print(1)", window, cx)
    });
    draw(&mut cx);

    cx.update(|_window, cx| {
        let model = view.read(cx).status(cx);
        let language = model
            .segments()
            .iter()
            .find(|segment| segment.slot == Slot::Right && segment.text.contains("Python"))
            .expect("右段必须有点名语言的那一段");
        assert_eq!(
            language.action,
            Some(SegmentAction::PickLanguage),
            "语言段必须标成可点（否则刀 3 的入口又退回成纯文字）"
        );
        // 反证：行列段只承载"转到行列"，不得被顺手说成换语言
        let cursor = model
            .segments()
            .iter()
            .find(|segment| segment.slot == Slot::Right && segment.text.starts_with("Ln "))
            .expect("光标段在右段第一位");
        assert_eq!(
            cursor.action,
            Some(SegmentAction::GotoPosition),
            "行列段只可点开转到行列，不是语言入口"
        );
    });

    assert!(
        cx.debug_bounds("editor-language").is_some(),
        "语言段的触发器必须真画进状态栏（`text_for` 有文案不等于有人画控件）"
    );
}

#[gpui_kit::test]
fn switching_language_re_installs_the_body_profile_and_indent(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, mut cx) = cx.add_window_view(|window, cx| {
        EditorView::new(panel(SQL, "query.sql"), &SQL_PROFILE, "select 1;", window, cx)
    });
    draw(&mut cx);

    cx.update(|_window, cx| {
        assert_eq!(view.read(cx).body().read(cx).indent().tab_size(), 2, "SQL 默认 2 空格");
        assert!(
            matches!(view.read(cx).body().read(cx).plan(), HighlightPlan::Sql { .. }),
            "开局按 SQL 上色"
        );
    });

    cx.update(|_window, cx| {
        assert!(
            view.update(cx, |view, cx| view.set_language(PYTHON, cx)),
            "换到另一门语言必须报告已换"
        );
        assert_eq!(view.read(cx).profile().id, PYTHON, "视图档案跟着换");
        assert_eq!(view.read(cx).language(), PYTHON, "面板规格跟着换");
        assert_eq!(
            view.read(cx).body().read(cx).indent().tab_size(),
            4,
            "缩进必须跟随语言（Python 4 空格），不能停在开局那份"
        );
        assert!(
            matches!(
                view.read(cx).body().read(cx).plan(),
                HighlightPlan::TreeSitter { lang } if lang == "python"
            ),
            "正文着色计划必须换成 Python 的 tree-sitter（只改状态栏不重装着色 = 假切换）"
        );
        let right = view.read(cx).status(cx).text_for(Slot::Right).unwrap_or_default();
        assert!(right.contains("Python"), "状态栏语言段跟着换：{right}");
        assert!(!right.contains("SQL"), "旧语言不得残留：{right}");
    });

    // 同语言重复点：不重排（折叠状态不该因为点了一下当前项就丢）
    cx.update(|_window, cx| {
        assert!(!view.update(cx, |view, cx| view.set_language(PYTHON, cx)));
        assert_eq!(view.read(cx).body().read(cx).indent().tab_size(), 4);
    });
}

#[gpui_kit::test]
fn switching_to_plain_text_uninstalls_the_highlighter(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, mut cx) = cx.add_window_view(|window, cx| {
        EditorView::new(panel(SQL, "query.sql"), &SQL_PROFILE, "select 1;", window, cx)
    });
    draw(&mut cx);

    cx.update(|_window, cx| {
        assert!(view.update(cx, |view, cx| view.set_language(PLAIN, cx)));
        assert!(
            view.read(cx).body().read(cx).plan().is_none(),
            "切到纯文本必须把着色卸掉（内核靠换一个返回 None 的工厂来清旧色块）"
        );
        assert_eq!(
            view.read(cx).profile().id,
            PLAIN_PROFILE.id,
            "档案换成纯文本那一份"
        );
        let right = view.read(cx).status(cx).text_for(Slot::Right).unwrap_or_default();
        assert!(right.contains("纯文本"), "状态栏说出纯文本：{right}");
    });
}

/// 显式选一门 syntect 语言时，着色计划必须**带上档案里的语法名**，不能只剩"按文件名查"。
///
/// 反例（本轮修的那个洞）：档案写着 YAML、计划里却是 `Syntect { syntax: None }`，
/// 于是 `notes.txt` 里选 YAML 仍然一片黑白——着色由文件名说了算，用户的选择等于没生效。
#[gpui_kit::test]
fn explicit_syntect_language_carries_its_syntax_name(cx: &mut TestAppContext) {
    use editor_model::lang::registry::{AUTO, YAML};

    cx.update(gpui_kit::init);
    // 文件名 `notes.txt`：语法集里是 Plain Text（等于不上色），只有显式语言能救
    let (view, mut cx) = cx.add_window_view(|window, cx| {
        EditorView::new(panel(AUTO, "notes.txt"), &AUTO_PROFILE, "name: demo\n", window, cx)
    });
    draw(&mut cx);

    cx.update(|_window, cx| {
        assert_eq!(
            view.read(cx).body().read(cx).plan(),
            HighlightPlan::Syntect { syntax: None },
            "自动档开局：按文件名查（`notes.txt` 查不到语法，但计划本身是合法的）"
        );
        assert!(view.update(cx, |view, cx| view.set_language(YAML, cx)));
        assert_eq!(
            view.read(cx).body().read(cx).plan(),
            HighlightPlan::Syntect { syntax: Some("YAML") },
            "选了 YAML，计划就必须写死 YAML，不能再靠文件名"
        );
        let right = view.read(cx).status(cx).text_for(Slot::Right).unwrap_or_default();
        assert!(right.contains("YAML"), "状态栏说出 YAML：{right}");
    });
}
