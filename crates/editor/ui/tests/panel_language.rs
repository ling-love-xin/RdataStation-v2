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
use editor_model::lang::HighlightPlan;
use editor_model::lang::registry::{
    AUTO_PROFILE, PLAIN, PLAIN_PROFILE, PYTHON, PYTHON_PROFILE, SQL, SQL_PROFILE,
};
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
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(
            panel(PYTHON, "main.py"),
            &PYTHON_PROFILE,
            "print(1)",
            window,
            cx,
        )
    });
    draw(cx);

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
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(
            panel(SQL, "query.sql"),
            &SQL_PROFILE,
            "select 1;",
            window,
            cx,
        )
    });
    draw(cx);

    cx.update(|_window, cx| {
        assert_eq!(
            view.read(cx).body().read(cx).indent().tab_size(),
            2,
            "SQL 默认 2 空格"
        );
        assert!(
            matches!(
                view.read(cx).body().read(cx).plan(),
                HighlightPlan::Sql { .. }
            ),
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
        let right = view
            .read(cx)
            .status(cx)
            .text_for(Slot::Right)
            .unwrap_or_default();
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
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(
            panel(SQL, "query.sql"),
            &SQL_PROFILE,
            "select 1;",
            window,
            cx,
        )
    });
    draw(cx);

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
        let right = view
            .read(cx)
            .status(cx)
            .text_for(Slot::Right)
            .unwrap_or_default();
        assert!(right.contains("纯文本"), "状态栏说出纯文本：{right}");
    });
}

/// C3：语言入口从「38 档平铺菜单」换成「搜索框 + 过滤清单」的受控浮层。
///
/// 这条只钉**接线**：点语言格 → 视图把 `StatusPopup::Language` 记为打开，再点 → 收起。
/// 为什么不断言清单：浮层内容挂在锚定层上，headless 拿不到内容元素的 `debug_bounds`
/// （同 `tests/status_panels.rs:116-124` 记录的限制）。
/// 过滤与回车选谁由 `chrome::language_panel` 里的纯函数单测钉住
/// （`filter_entries` / `first_hit`），那两条不依赖渲染。
#[gpui_kit::test]
fn the_language_segment_opens_and_closes_the_filterable_popup(cx: &mut TestAppContext) {
    use rds_editor_ui::chrome::status_popup::StatusPopup;

    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(
            panel(SQL, "query.sql"),
            &SQL_PROFILE,
            "select 1;",
            window,
            cx,
        )
    });
    draw(cx);

    let bounds = cx
        .debug_bounds("editor-language")
        .expect("语言格必须真画进状态栏");
    cx.simulate_click(bounds.center(), gpui_kit::Modifiers::default());
    draw(cx);
    assert_eq!(
        cx.update(|_window, cx| view.read(cx).status_popup()),
        Some(StatusPopup::Language),
        "点语言格必须开语言浮层（旧菜单形态删掉后不能什么都不开）"
    );

    // 再点同一格：自己收起，不叠第二层（同一时刻只允许一个浮层）
    cx.simulate_click(bounds.center(), gpui_kit::Modifiers::default());
    draw(cx);
    assert_eq!(
        cx.update(|_window, cx| view.read(cx).status_popup()),
        None,
        "再点语言格必须收起"
    );
}

///
/// 过滤纯函数：空查询原样、命中大小写不敏感、id 命中兜底中文名、未命中为空
///
/// 这四类不依赖渲染，因此放在窗口级测试之外（浮层内容 headless 摸不到，见上一条注释）。
mod language_filter {
    use rds_editor_ui::chrome::language_panel::{filter_entries, first_hit};
    use rds_editor_ui::chrome::language_picker::language_entries;

    fn ids(query: &str) -> Vec<&'static str> {
        filter_entries(language_entries(), query)
            .iter()
            .map(|profile| profile.id.as_str())
            .collect()
    }

    #[test]
    fn an_empty_query_keeps_every_entry_in_registry_order() {
        use editor_model::lang::registry::PLAIN;

        let all = language_entries();
        assert!(all.len() > 1, "注册表至少两档，否则这条测不到东西");
        let unfiltered = filter_entries(language_entries(), "");
        assert_eq!(unfiltered.len(), all.len());
        assert_eq!(
            unfiltered.first().map(|p| p.id),
            Some(PLAIN),
            "空查询不得重排（PLAIN 排第 0 位由 language_entries 定）"
        );
        // 全空白等同空查询（用户手滑敲个空格不该把清单清空）
        assert_eq!(filter_entries(language_entries(), "   ").len(), all.len());
    }

    #[test]
    fn a_label_hit_is_case_insensitive() {
        assert!(ids("yaml").contains(&"yaml"), "小写查询命中 YAML");
        assert!(ids("YAML").contains(&"yaml"), "大写查询同样命中");
    }

    /// 中文展示名（`纯文本`）打不出拉丁字母时，按 id（`plain`）也得找得到
    #[test]
    fn an_id_hit_works_even_when_the_label_is_chinese() {
        use editor_model::lang::registry::PLAIN;

        let profile = language_entries()
            .into_iter()
            .find(|profile| profile.id == PLAIN)
            .expect("注册表里有纯文本档");
        assert!(
            !profile.label.to_lowercase().contains("plain"),
            "前提：这一档只能靠 id 命中"
        );
        assert_eq!(ids("plain"), vec![PLAIN.as_str()]);
        assert_eq!(
            ids("纯文本"),
            vec![PLAIN.as_str()],
            "中文展示名照样打得出来"
        );
    }

    /// 未命中 = 空清单（回车不选任何东西），不是"回退成全量"
    #[test]
    fn a_miss_returns_nothing_and_enter_picks_the_first_hit() {
        use editor_model::lang::registry::{PLAIN, YAML};

        assert!(filter_entries(language_entries(), "zzzz-no-such-language").is_empty());
        assert_eq!(first_hit(""), Some(PLAIN), "空查询回车 = 选清单第一项");
        assert_eq!(first_hit("yaml"), Some(YAML));
        assert_eq!(first_hit("zzzz-no-such-language"), None, "未命中不许乱选");
    }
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
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(
            panel(AUTO, "notes.txt"),
            &AUTO_PROFILE,
            "name: demo\n",
            window,
            cx,
        )
    });
    draw(cx);

    cx.update(|_window, cx| {
        assert_eq!(
            view.read(cx).body().read(cx).plan(),
            HighlightPlan::Syntect { syntax: None },
            "自动档开局：按文件名查（`notes.txt` 查不到语法，但计划本身是合法的）"
        );
        assert!(view.update(cx, |view, cx| view.set_language(YAML, cx)));
        assert_eq!(
            view.read(cx).body().read(cx).plan(),
            HighlightPlan::Syntect {
                syntax: Some("YAML")
            },
            "选了 YAML，计划就必须写死 YAML，不能再靠文件名"
        );
        let right = view
            .read(cx)
            .status(cx)
            .text_for(Slot::Right)
            .unwrap_or_default();
        assert!(right.contains("YAML"), "状态栏说出 YAML：{right}");
    });
}
