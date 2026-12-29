// 责任: 状态栏"选项型"五段的装配断言——语言表要覆盖本构建的 tree-sitter 语法全集、
//       缩进段要真能检测/转换、五个入口都必须真摆成可点触发器（不是回落成纯文字）。
//!
//! 为什么单独一个文件: `status_panels.rs` 管三段"详情/输入"（同一锚的受控浮层），本文件管五段
//! "就地选一项"（同一锚的菜单）；两者的失效方式不同（前者查开合状态是否翻过去，后者查触发器是否
//! 存在），混在一起会让失败原因说不清。形态只有一种：都从原按钮向上弹（`STATUS_POPUP_ANCHOR`）。

use std::cell::RefCell;
use std::rc::Rc;

use editor_model::command::SpecView;
use editor_model::doc::{Encoding, FileFormat, Newline};
use editor_model::ids::DocumentId;
use editor_model::lang::registry::{self, PLAIN_PROFILE, SQL, SQL_PROFILE};
use editor_model::session::BackendKind;
use editor_model::spec::Shape;
use gpui_kit::TestAppContext;
use rds_editor_ui::panel::{DocView, EditorPanel, EditorView, SessionView};

fn draw(cx: &mut gpui_kit::VisualTestContext) {
    cx.update(|window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
    });
}

/// 语言列表 = 本构建能解析的全部语法（注册表与编译期特性必须同口径）
#[test]
fn language_menu_covers_every_tree_sitter_grammar_in_this_build() {
    use rds_editor_ui::chrome::language_picker::{language_entries, missing_tree_sitter_profiles};

    // 谁打开了新 grammar 却没加档案，这里立刻红（`Language::all()` 由 feature 决定）
    let missing = missing_tree_sitter_profiles();
    assert_eq!(
        missing,
        Vec::<&'static str>::new(),
        "tree-sitter 支持但注册表没有档案的语法：{missing:?}"
    );

    let entries = language_entries();
    assert_eq!(
        entries.len(),
        registry::BUILTINS.len(),
        "列表必须覆盖全部档案"
    );
    assert_eq!(entries[0].id, registry::PLAIN, "纯文本固定第一");
    assert_eq!(
        entries[1].id,
        registry::AUTO,
        "自动固定第二（与纯文本这两档挨着）"
    );
    // 后面的按展示名不区分大小写排序（这就是 VSCode 的列表口径），逐个核对排序不变式
    let order: Vec<&str> = entries[2..].iter().map(|profile| profile.label).collect();
    let mut sorted = order.clone();
    sorted.sort_by_key(|label| label.to_lowercase());
    assert_eq!(order, sorted, "展示名必须按小写排序");
    // 长尾语言真的在列表里（2026-12-04 扩表：31 档 syntect 档案）
    for label in [
        "YAML",
        "TOML",
        "XML",
        "HTML",
        "JavaScript",
        "Go",
        "Java",
        "Shell",
    ] {
        assert!(
            order.contains(&label),
            "{label} 应在语言列表里，实际 {order:?}"
        );
    }

    // `.json` 不再落进纯文本：本构建编进了 `tree-sitter-json`，它有自己的档案
    let json = registry::LangRegistry::new()
        .resolve("json")
        .expect("json 必须有档案");
    assert_eq!(json.id, registry::JSON);
    assert_eq!(
        json.highlight,
        editor_model::lang::HighlightPlan::TreeSitter { lang: "json" }
    );
    assert_eq!(
        registry::LangRegistry::new()
            .by_extension("json")
            .map(|p| p.id),
        Some(registry::JSON),
        "打开 .json 走 JSON 档案，不再当纯文本"
    );
    // 有语法的配置格式各有一档（2026-12-04 起不再只靠自动档猜）
    assert_eq!(
        registry::LangRegistry::new()
            .by_extension("toml")
            .map(|p| p.id),
        Some(registry::TOML),
        ".toml 走 TOML 档案（着色仍是 syntect，但显示名与显式选择是真的）"
    );
    assert_eq!(
        registry::LangRegistry::new()
            .by_extension("txt")
            .map(|p| p.id),
        Some(registry::PLAIN)
    );
}

/// 缩进段的两条"转换"动作走真视图：检测只改规则、转换改正文并标脏（一次可撤销编辑）
#[gpui_kit::test]
fn indent_detection_and_conversion_use_the_real_document(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        let panel = EditorPanel::new(
            DocumentId::new("doc-indent"),
            SpecView::new(Shape::Single, registry::PLAIN),
            DocView::new("notes.txt", 1),
            SessionView::new(BackendKind::Connection, "本地 DuckDB"),
        );
        EditorView::new(
            panel,
            &PLAIN_PROFILE,
            "fn a() {\n\treturn 1;\n}\n",
            window,
            cx,
        )
    });
    draw(cx);

    // 检测：首个有前导空白的行以制表符开头 → 制表符缩进（宽度沿用默认 2）
    let detected = cx.update(|_window, cx| view.update(cx, |view, cx| view.detect_indent(cx)));
    assert!(detected.hard_tabs(), "Tab 缩进的文本必须被识别成 hard tabs");
    let before = cx.update(|_window, cx| view.read(cx).text(cx));
    assert_eq!(before, "fn a() {\n\treturn 1;\n}\n", "检测不得动正文一个字");

    // 转换成空格：`\t` 展开成 tab_size 个空格，正文变脏
    let converted =
        cx.update(|window, cx| view.update(cx, |view, cx| view.convert_indent(false, window, cx)));
    assert!(converted, "可写文档必须转换成功");
    let after = cx.update(|_window, cx| view.read(cx).text(cx));
    assert_eq!(
        after, "fn a() {\n  return 1;\n}\n",
        "2 列制表符展开成 2 空格"
    );
    let dirty = cx.update(|_window, cx| view.read(cx).panel().dirty());
    assert!(dirty, "转换改正文 = 一次真编辑，必须标脏");
}

/// 五个"就地选一项"的入口必须都是可点触发器（不是回落成纯文字）
///
/// 这一条挡的是"刀 12 之前的形态"：编码 / 不可见字符两段曾按纯文字摆，点了没反应。
#[gpui_kit::test]
fn every_option_segment_renders_a_clickable_trigger(cx: &mut TestAppContext) {
    use gpui_kit::component::Root;
    use gpui_kit::{AppContext as _, Entity};

    cx.update(gpui_kit::init);
    cx.update(gpui_kit::component::init);
    let slot: Rc<RefCell<Option<Entity<EditorView>>>> = Rc::new(RefCell::new(None));
    let slot_in = slot.clone();
    let (_root, cx) = cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| {
            let panel = EditorPanel::new(
                DocumentId::new("doc-options"),
                SpecView::new(Shape::Single, SQL),
                DocView::new("query.sql", 1)
                    .with_format(FileFormat::new(Encoding::Utf8, Newline::Lf))
                    .with_disk_bytes(Some(1024)),
                SessionView::new(BackendKind::Connection, "本地 DuckDB"),
            );
            EditorView::new(panel, &SQL_PROFILE, "SELECT a;\n", window, cx)
                // 方言段只在 `self.dialect` 有值时才摆（无值为 None = 不占位），
                // 这里给一个"标准 SQL"让它真出现
                .with_dialect(
                    Some(rds_editor_ui::chrome::DialectChoice {
                        slug: "generic".to_string(),
                        label: "标准 SQL".to_string(),
                        selectable: true,
                    }),
                    cx,
                )
        });
        *slot_in.borrow_mut() = Some(view.clone());
        Root::new(view, window, cx)
    });
    draw(cx);
    draw(cx);
    let _ = slot.borrow().clone();

    for id in [
        "editor-language",
        "editor-dialect",
        "editor-indent",
        "editor-newline",
        "editor-encoding",
    ] {
        let bounds = cx
            .debug_bounds(id)
            .unwrap_or_else(|| panic!("{id} 必须是真触发器（状态栏上找不到这块可点区域）"));
        assert!(
            bounds.size.width > gpui_kit::px(0.),
            "{id} 触发器要有宽，不能是零宽占位"
        );
    }
}
