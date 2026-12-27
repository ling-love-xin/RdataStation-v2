// 责任: `sql/scope` 的行为合同——主执行取「选区 → 光标所在语句」、执行全部取整篇；
// 边界情形（空文档、只有注释、光标落在语句之间的空白、光标越界、多字节字符中间）都不 panic。
//
// 口径来源：旧 `exec::target::{resolve_target, statement_target, all_target}`（不新增取段规则）。

use std::ops::Range;

use rds_editor_services::sql::scope::{
    RunScope, all, selection_only, statement_at, statement_only, statements, target_at,
};
use rds_sql::split_statements;

const TWO: &str = "select 1;\nselect 2;\n";

fn spans(text: &str) -> Vec<(usize, usize)> {
    split_statements(text)
        .iter()
        .map(|span| (span.start, span.end))
        .collect()
}

#[test]
fn a_selection_wins_even_when_the_cursor_is_elsewhere() {
    // 选第二句（偏移 10..18），光标留在文首：跑的是选区，不是光标那句
    let target = target_at(TWO, 10..18, 0).expect("选区非空就得有目标");
    assert_eq!(target.scope, RunScope::Selection);
    assert_eq!(target.code, "select 2");
}

#[test]
fn a_blank_selection_falls_back_to_the_statement_under_the_cursor() {
    let target = target_at(TWO, 0..0, 0).expect("光标在第一条语句里");
    assert_eq!(target.scope, RunScope::Statement);
    assert_eq!(target.code, "select 1");

    // 光标挪到第二条语句内部（`select 2` 的中间）
    let target = target_at(TWO, 15..15, 15).expect("光标在第二条语句里");
    assert_eq!(target.code, "select 2", "跟着光标走，不跟着第一句走");
}

#[test]
fn a_cursor_in_the_gap_takes_the_next_statement() {
    // 光标落在两条语句之间的换行上：取它后面那条（在空行上按执行 = 跑下面那句）
    let gap = TWO.find('\n').expect("有换行") + 1;
    let target = target_at(TWO, gap..gap, gap).expect("其后有语句");
    assert_eq!(target.code, "select 2", "空白处按下执行跑下面那条");
}

#[test]
fn a_cursor_past_the_last_statement_takes_the_last_one() {
    let end = TWO.len();
    let target = target_at(TWO, end..end, end).expect("至少有一条语句");
    assert_eq!(
        target.code, "select 2",
        "在文末回车键之后按下执行，跑最后一条"
    );
}

#[test]
fn statement_selection_ignores_the_selection_on_purpose() {
    // 显式「执行当前语句」不吃选区：同一段文本 + 同一光标，结果与选区无关
    let with_selection = statement_at(TWO, 0).expect("有语句");
    let without = target_at(TWO, 0..0, 0).expect("有语句");
    assert_eq!(with_selection, without.code);
    assert_eq!(with_selection, "select 1");
}

#[test]
fn statement_only_reports_statement_scope_and_ignores_a_selection() {
    // 光标在第二句、选区在外面（覆盖第一句）：显式「执行当前语句」只跑光标那句
    let target = statement_only(TWO, 10).expect("光标在第二条语句里");
    assert_eq!(target.scope, RunScope::Statement, "来源标签是「当前语句」");
    assert_eq!(target.code, "select 2", "选中的第一句不参与");

    // 与 `target_at` 同一段文本、同一光标但**带选区**的结果对比：两者必须不同
    let via_main = target_at(TWO, 0..8, 10).expect("选区优先");
    assert_eq!(via_main.scope, RunScope::Selection);
    assert_eq!(via_main.code, "select 1");
}

#[test]
fn a_blank_selection_has_no_target_for_the_explicit_selection_command() {
    // 空选区 / 只有空白：不回退到光标语句，直接 `None`（调用方提示"先选一段"）
    assert!(selection_only(TWO, 0..0).is_none(), "空选区");
    assert!(
        selection_only(TWO, 9..10).is_none(),
        "选中的是换行：trim 后为空"
    );
    assert!(selection_only("", 0..0).is_none(), "空文档");

    let target = selection_only(TWO, 10..18).expect("选中第二句");
    assert_eq!(target.scope, RunScope::Selection);
    assert_eq!(target.code, "select 2");
}

#[test]
fn all_takes_the_whole_text_and_keeps_both_statements() {
    let target = all(TWO).expect("两句都在");
    assert_eq!(target.scope, RunScope::All);
    assert_eq!(target.code, "select 1;\nselect 2;", "执行全部不丢任何一条");

    // 整篇的代码是 trim 过的：首尾空白不该进提交文本
    let padded = "\n\nselect 1;\n\n";
    assert_eq!(all(padded).expect("有语句").code, "select 1;");
}

#[test]
fn nothing_to_run_is_none_rather_than_empty_text() {
    for text in ["", "   ", "\n\n"] {
        assert!(all(text).is_none(), "空白不该被当成可执行内容：{text:?}");
        assert!(target_at(text, 0..0, 0).is_none());
    }

    // 只有注释：切不出语句就真的没有内容（拿注释去 prepare 会得到与意图无关的错误）
    let comment_only = "-- 只是备注\n/* 还是备注 */";
    assert!(
        split_statements(comment_only).is_empty(),
        "词法切分把纯注释算作没有语句（若这条失败，`all` 的口径要重判）"
    );
    assert!(all(comment_only).is_none());
    assert!(statement_at(comment_only, 0).is_none());
}

#[test]
fn out_of_range_offsets_are_clamped_not_panicking() {
    let len = TWO.len();
    // 越界光标：钳到最后（回退到末条语句）
    assert_eq!(statement_at(TWO, len + 100).expect("有语句"), "select 2");
    // 越界选区：钳到文末，trim 后非空 → 仍算选区
    let target = target_at(TWO, 0..len + 100, 0).expect("钳制后非空");
    assert_eq!(target.scope, RunScope::Selection);
    assert_eq!(target.code, "select 1;\nselect 2;");
}

#[test]
fn a_selection_cut_inside_a_multibyte_character_does_not_panic() {
    let text = "select '中文';";
    let index = text.find('中').expect("有中文字") + 1; // 落在字符中间
    let target = target_at(text, index..index, index);
    // 只要不 panic；落在字符中间按向前收敛取整句，内容仍是这条语句
    let target = target.expect("收敛后仍非空");
    assert!(target.code.starts_with("select"), "实际: {:?}", target.code);
}

#[test]
fn the_scope_label_is_the_one_the_ui_prints() {
    assert_eq!(RunScope::Selection.label(), "选区");
    assert_eq!(RunScope::Statement.label(), "当前语句");
    assert_eq!(RunScope::All.label(), "全部");
    assert_eq!(RunScope::Batch.label(), "批量");
}

#[test]
fn a_batch_is_every_statement_split_and_trimmed() {
    // 批执行的口径：一条语句一个目标，不与"整篇"混（后者的 code 是整段原文）。
    // 前导注释会并进**其后那条语句**的 span（`split_statements` 的既有行为，刀 6 亦已记录）：
    // 注释是合法的 SQL 前缀，提交出去不改变语义，也不该被丢成"另一条空语句"。
    let targets = statements("-- 备注\nselect 1;\n\nselect 2;  \nselect 3");
    assert_eq!(targets.len(), 3, "三条语句各自一份：{targets:?}");
    assert_eq!(
        targets.iter().map(|t| t.code.as_str()).collect::<Vec<_>>(),
        vec!["-- 备注\nselect 1", "select 2", "select 3"],
        "首尾空白被削掉，注释跟着它后面的语句走"
    );
    assert!(
        targets.iter().all(|t| t.scope == RunScope::Batch),
        "来源标签必须是批量，不能借用「全部」"
    );

    // 与 `all` 对照：同一条文本，`all` 给整篇，`statements` 给逐条
    assert_eq!(
        all("select 1;\nselect 2;").map(|t| t.code).as_deref(),
        Some("select 1;\nselect 2;")
    );
}

#[test]
fn an_empty_batch_is_an_empty_vec_not_a_blank_statement() {
    for text in ["", "   ", "\n\n", "-- 只有注释\n/* 还是注释 */"] {
        assert!(
            statements(text).is_empty(),
            "没有可执行内容时不能凑出一条空语句：{text:?}"
        );
    }
}

#[test]
fn spans_are_disjoint_and_ordered() {
    // 取段的正确性依赖切分结果本身（这条是前提检查，不是实现细节）
    let got = spans(TWO);
    assert_eq!(got.len(), 2, "两条语句：{got:?}");
    assert!(got[0].1 <= got[1].0, "span 不重叠：{got:?}");
    let first = &TWO[got[0].0..got[0].1];
    assert!(
        first.trim_start().starts_with("select 1"),
        "实际: {first:?}"
    );
}

#[test]
fn a_selection_is_only_trimmed_never_rewritten() {
    // 选区里保留内部换行与缩进（用户选的就是它），只削首尾空白
    let text = "select 1;\n\n  select 2;\n";
    let start = text.find("select 2").expect("有第二条");
    let end = start + "select 2".len();
    let target = target_at(text, start..end, 0).expect("选区非空");
    assert_eq!(target.code, "select 2");

    let wide: Range<usize> = 0..text.len();
    let target = target_at(text, wide, 0).expect("整篇被选中");
    assert_eq!(target.code, "select 1;\n\n  select 2;", "内部格式原样保留");
}
