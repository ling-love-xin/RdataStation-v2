// 责任: 折叠换算与虚文本装配的 L3 断言——「模型真实末行 → 内核只留首行」的 +1 口径、
// 各层折叠来源（括号组 / 块关键字 / 缩进）的收口，以及 inlay 提示的排序 / 去重 / 零宽装配 /
// 层序拒绝。
//
// 断言口径: 不猜模型内部的行号细节，只钉**下发给内核的区间**（`start_line < end_line`、
// 该起点落在哪一行）与**装饰层的层与宽度**。

use editor_model::fold::FoldPlan;
use editor_model::lang::registry::{LangRegistry, PLAIN, SQL};
use rds_editor_ui::body::decorations::{Decoration, Decorations, DiagnosticLevel, Kind, Layer};
use rds_editor_ui::body::fold::{ranges, ranges_for_lang};
use rds_editor_ui::body::inlay::{InlayHint, InlayKind, apply, normalize, visible_in};

// ---------------------------------------------------------------- 折叠

#[test]
fn sql_bracket_group_only_leaves_the_first_line_visible() {
    let text = "SELECT (\n    1,\n    2\n);";
    let ranges = ranges_for_lang(text, SQL);
    assert!(
        ranges.iter().all(|range| range.start_line < range.end_line),
        "内核区间必须跨行: {:?}",
        ranges
    );
    // `(` 在第 0 行、`)` 在第 3 行 → 模型 end_line=3 → 内核 4（只留首行）
    assert!(
        ranges
            .iter()
            .any(|range| range.start_line == 0 && range.end_line == 4),
        "括号组应收成 0..4: {:?}",
        ranges
    );
    // 一个起始行只发一条
    let mut starts: Vec<usize> = ranges.iter().map(|range| range.start_line).collect();
    starts.dedup();
    assert_eq!(starts.len(), ranges.len(), "起始行不得重复: {:?}", ranges);
}

#[test]
fn sql_block_keyword_fold_covers_begin_to_end() {
    let text = "BEGIN\n    SELECT 1;\nEND";
    let ranges = ranges_for_lang(text, SQL);
    assert!(
        ranges
            .iter()
            .any(|range| range.start_line == 0 && range.end_line == 3),
        "BEGIN…END 应折成 0..3: {:?}",
        ranges
    );
}

#[test]
fn same_line_brackets_and_single_line_text_are_not_folded() {
    let ranges = ranges_for_lang("SELECT (1);", SQL);
    assert!(ranges.is_empty(), "同行括号不产生折叠: {:?}", ranges);
}

#[test]
fn plain_text_profile_never_folds() {
    assert!(ranges_for_lang("a\nb\nc", PLAIN).is_empty(), "纯文本不折叠");
    assert!(
        ranges("a\nb\nc", FoldPlan::NONE).is_empty(),
        "FoldPlan::NONE 不折叠"
    );
}

#[test]
fn unterminated_string_does_not_become_a_fold_to_eof() {
    let ranges = ranges_for_lang("'abc\nSELECT 1", SQL);
    assert!(ranges.is_empty(), "未闭合字符串不该折到文末: {:?}", ranges);
}

#[test]
fn oversized_text_is_not_folded() {
    let mut text = String::new();
    while text.len() <= editor_model::fold::MAX_BYTES {
        text.push_str("SELECT (\n 1\n);\n");
    }
    assert!(
        ranges_for_lang(&text, SQL).is_empty(),
        "超过阈值不折叠（大文件不每键全扫）"
    );
}

#[test]
fn fold_ranges_stay_inside_text_line_count() {
    // 末行本身就是文档最后一行时，+1 也不能超过"行数 +1"（内核 rebuild 有兜底，但这里先钉住来源）
    let text = "BEGIN\n  SELECT 1;\nEND";
    let line_count = text.lines().count();
    let ranges = ranges_for_lang(text, SQL);
    assert!(
        ranges.iter().all(|range| range.end_line <= line_count + 1),
        "区间不得离谱越界: {:?}（行数 {}）",
        ranges,
        line_count
    );
}

#[test]
fn fold_plan_comes_from_the_language_profile() {
    // 同一段文本，换语言换策略：SQL 折叠、纯文本不折叠
    let text = "BEGIN\n  SELECT 1;\nEND";
    let sql = ranges_for_lang(text, SQL);
    let plain = ranges_for_lang(text, PLAIN);
    assert!(!sql.is_empty());
    assert!(plain.is_empty());
    assert_eq!(
        ranges(
            text,
            LangRegistry::new()
                .get(SQL)
                .expect("SQL 在内置注册表里")
                .fold
        ),
        sql,
        "按语言查到的 FoldPlan 与直接传 plan 结果一致"
    );
}

// ---------------------------------------------------------------- 虚文本

#[test]
fn normalize_sorts_by_offset_then_kind_rank_and_dedups() {
    let hints = vec![
        InlayHint::new(10, "  ", InlayKind::Type), // 空白文本被丢弃
        InlayHint::new(10, ": int", InlayKind::Type),
        InlayHint::new(4, "count", InlayKind::Parameter),
        InlayHint::new(10, ": int", InlayKind::Type), // 同位置同文本 → 去重
        InlayHint::new(10, "→ int", InlayKind::Return),
    ];
    let hints = normalize(hints);
    assert_eq!(hints.len(), 3, "去空 + 去重后剩 3 条: {:?}", hints);
    assert_eq!(hints[0].offset, 4, "按位置升序");
    assert_eq!(hints[1].offset, 10);
    assert_eq!(hints[2].offset, 10);
    // 同位置：Type(0) 在 Return(1) 之前
    assert_eq!(hints[1].kind, InlayKind::Type);
    assert_eq!(hints[2].kind, InlayKind::Return);
}

#[test]
fn apply_puts_zero_width_hints_on_the_inlay_layer() {
    let mut decorations = Decorations::new();
    let hints = normalize(vec![
        InlayHint::new(9, ": int", InlayKind::Type),
        InlayHint::new(3, "count", InlayKind::Parameter),
    ]);
    apply(&mut decorations, &hints).expect("Inlay 是当前最上层，应能追加");

    let items = decorations.compose();
    assert_eq!(items.len(), 2);
    for item in items {
        assert_eq!(item.layer, Layer::Inlay, "必须落在 Inlay 层");
        assert_eq!(item.start, item.end, "虚文本是零宽");
        assert!(matches!(item.kind, Kind::Inlay { .. }));
    }
    assert_eq!(items[0].start, 3, "装配顺序 = 位置升序");
    assert_eq!(items[1].start, 9);
    assert!(
        decorations.check().is_ok(),
        "装配后不变量仍成立: {:?}",
        decorations.check()
    );
}

#[test]
fn apply_is_rejected_once_a_higher_layer_is_present() {
    let mut decorations = Decorations::new();
    decorations
        .push(Decoration {
            layer: Layer::Diagnostics,
            start: 0,
            end: 4,
            kind: Kind::Diagnostic {
                level: DiagnosticLevel::Error,
                message: "x".into(),
            },
        })
        .expect("诊断");
    let error = apply(
        &mut decorations,
        &[InlayHint::new(2, ": int", InlayKind::Type)],
    )
    .expect_err("Inlay 压在诊断之下，必须被拒");
    assert_eq!(error.last, Layer::Diagnostics);
    assert_eq!(error.pushed, Layer::Inlay);
    assert_eq!(decorations.len(), 1, "被拒的提示不得入集");
}

#[test]
fn apply_after_fold_layer_keeps_the_fixed_order() {
    let mut decorations = Decorations::new();
    decorations
        .push(Decoration {
            layer: Layer::Fold,
            start: 8,
            end: 40,
            kind: Kind::Fold { text: "…".into() },
        })
        .expect("折叠在虚文本之下");
    apply(
        &mut decorations,
        &[InlayHint::new(12, ": str", InlayKind::Type)],
    )
    .expect("Fold 之后允许 Inlay");
    assert_eq!(
        decorations.layers_present(),
        vec![Layer::Fold, Layer::Inlay]
    );
    assert!(decorations.check().is_ok());
}

#[test]
fn empty_hint_list_applies_nothing() {
    let mut decorations = Decorations::new();
    apply(&mut decorations, &[]).expect("空集合必须成功");
    assert!(decorations.is_empty());
}

#[test]
fn visible_in_filters_by_window_and_keeps_order() {
    let hints = normalize(vec![
        InlayHint::new(2, "a", InlayKind::Other),
        InlayHint::new(5, "b", InlayKind::Other),
        InlayHint::new(9, "c", InlayKind::Other),
    ]);
    let window = visible_in(&hints, 4, 9);
    assert_eq!(window.len(), 2, "窗口 4..9 内 5 与 9 可见（9 是零宽落点）");
    assert_eq!(window[0].text, "b");
    assert_eq!(window[1].text, "c");
}

#[test]
fn inlay_kind_labels_and_rank_are_distinct() {
    let kinds = [
        InlayKind::Type,
        InlayKind::Return,
        InlayKind::Parameter,
        InlayKind::Other,
    ];
    let mut ranks: Vec<u8> = kinds.iter().map(|kind| kind.rank()).collect();
    ranks.dedup();
    assert_eq!(ranks.len(), 4, "优先级必须两两不同（否则同位置排序不稳定）");
    for kind in kinds {
        assert!(!kind.label().is_empty(), "{:?} 缺标签", kind);
    }
    let hint = InlayHint::new(0, "x", InlayKind::Parameter).without_padding();
    assert!(!hint.padding, "without_padding 要关掉留白");
    assert!(InlayHint::new(0, "y", InlayKind::Type).padding, "默认留白");
}
