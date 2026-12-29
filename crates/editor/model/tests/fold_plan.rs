// 责任: editor-model 的 L1 单测（折叠候选：括号组 / 块关键字 / 字符串与注释 / 缩进块 / 内核换算）。

use rds_editor_model::fold::{FoldOverrides, FoldPlan, MAX_BYTES, parse_pairs, spans, spans_with};

/// SQL 的结构口径（关掉缩进折叠，只测词法结构；缩进折叠由 indent_* 用例单独开）
const SQL_BLOCKS: &[(&str, &str)] = &[
    ("CASE", "END"),
    ("BEGIN", "END"),
    ("IF", "END"),
    ("LOOP", "END"),
];

fn sql() -> FoldPlan {
    FoldPlan {
        indent: false,
        brackets: true,
        blocks: SQL_BLOCKS,
        regions: false,
    }
}

fn lines(text: &str, plan: &FoldPlan) -> Vec<(usize, usize)> {
    spans(text, plan)
        .into_iter()
        .map(|span| (span.start_line, span.end_line))
        .collect()
}

#[test]
fn a_parenthesis_group_over_lines_folds_from_open_to_close() {
    assert_eq!(lines("SELECT (\n  1\n) AS x", &sql()), [(0, 2)]);
}

#[test]
fn groups_closed_on_one_line_do_not_fold() {
    assert_eq!(lines("SELECT (1) AS x", &sql()), []);
    assert_eq!(
        lines("SELECT count(*) FROM t WHERE a IN (1, 2)", &sql()),
        []
    );
    assert_eq!(lines("SELECT CASE WHEN a THEN 1 END AS x", &sql()), []);
}

#[test]
fn nested_groups_and_blocks_keep_one_candidate_per_start_line() {
    // 外层括号 0→5、CASE 1→4、内层括号 1→3：第 1 行同时开了 CASE 与 `(`，
    // 内核按起始行只折一个，所以这里也只发一条——留范围更大的 CASE。
    let text = "SELECT (\n  CASE WHEN a THEN (\n    1\n  )\n  END\n) FROM t";
    assert_eq!(lines(text, &sql()), [(0, 5), (1, 4)]);
}

#[test]
fn case_block_folds_without_brackets() {
    let text = "SELECT CASE\n  WHEN a THEN 1\n  ELSE 2\nEND AS x";
    assert_eq!(lines(text, &sql()), [(0, 3)]);
}

#[test]
fn plsql_begin_and_end_if_pair_separately() {
    // BEGIN 0→4、IF 1→3：`END IF` 收 IF（后面的 IF 不再开新块），最后的 `END` 收 BEGIN
    let text = "BEGIN\n  IF a THEN\n    b := 1;\n  END IF;\nEND;";
    assert_eq!(lines(text, &sql()), [(0, 4), (1, 3)]);
}

#[test]
fn loop_blocks_fold_now_that_we_scan_our_own_words() {
    // 旧实现拿不到 LOOP（sqlglot 词法层把它当标识符）；自带的扫描器认得它，
    // 于是 PL/pgSQL 的 `LOOP … END LOOP` 现在能折——这是能力提升，不是口径放松。
    let text = "LOOP\n  x := x + 1;\nEND LOOP;";
    assert_eq!(lines(text, &sql()), [(0, 2)]);
}

#[test]
fn brackets_inside_strings_and_comments_do_not_pair() {
    // 字符串里的括号不是结构：既不产折叠点，也不去配对外面的括号
    assert_eq!(lines("SELECT '('\n  , ')' AS x\nFROM t", &sql()), []);
    assert_eq!(lines("SELECT 'it''s'\n, '(' FROM t", &sql()), []);
    assert_eq!(lines("SELECT 1 -- (\nFROM t", &sql()), []);
    assert_eq!(lines("SELECT `a(b`\nFROM t", &sql()), []);
}

#[test]
fn a_multiline_comment_folds_over_its_own_lines() {
    let text = "/* 说明： (\n   还是 (  */\nSELECT 1";
    assert_eq!(lines(text, &sql()), [(0, 1)]);
}

#[test]
fn a_multiline_string_folds_over_its_own_lines() {
    let text = "SELECT 'a\n  b'\nFROM t";
    assert_eq!(lines(text, &sql()), [(0, 1)]);
}

#[test]
fn unbalanced_structures_produce_nothing() {
    assert_eq!(lines("SELECT (\n  1", &sql()), []);
    assert_eq!(lines("SELECT 1\n) AS x", &sql()), []);
    assert_eq!(lines("BEGIN\n  x := 1;", &sql()), []);
}

#[test]
fn unterminated_quotes_produce_no_candidates() {
    // 未闭合字符串/注释：内容被吞掉，但**不**产一个"折到末行"的假候选
    assert_eq!(lines("SELECT 'a\n  b\nFROM t", &sql()), []);
    assert_eq!(lines("SELECT 1 /* (\n 还是注释", &sql()), []);
}

#[test]
fn opening_closer_kinds_do_not_cross_pair() {
    // 只有 `{` 开、却只有 `)` 闭：跨类配对只会在错的地方开折，所以这里什么都不折
    assert_eq!(lines("x = {\n  a: 1\n)", &sql()), []);
    // 两类分别配对时各折各的：`(` 收 `)`、(1→2)，`{` 收 `}`（1→2）
    assert_eq!(lines("SELECT (a\n  { b\n  ) }", &sql()), [(0, 2), (1, 2)]);
}

#[test]
fn line_numbers_do_not_depend_on_the_line_ending_style() {
    assert_eq!(lines("SELECT (\r\n  1\r\n) AS x\r\n", &sql()), [(0, 2)]);
}

#[test]
fn oversized_text_is_not_scanned() {
    let big = "SELECT (\n1\n);\n".repeat(MAX_BYTES / 14 + 4);
    assert!(big.len() > MAX_BYTES, "测试数据本身要超过门槛");
    assert_eq!(lines(&big, &sql()), []);
}

#[test]
fn candidates_are_unique_and_ordered() {
    // `(` 与 CASE 同行开、同行收 → 两个相同候选，收口后只留一条
    assert_eq!(
        lines("SELECT (CASE a\n  WHEN 1 THEN 2\nEND)", &sql()),
        [(0, 2)]
    );
    // 两组括号：0→2 与 2→4，按起始行升序
    assert_eq!(
        lines("SELECT (\n  1\n), (\n  2\n) FROM t", &sql()),
        [(0, 2), (2, 4)]
    );
}

#[test]
fn kernel_end_line_tucks_in_the_last_line() {
    let found = spans("SELECT (\n  1\n) AS x", &sql());
    assert_eq!(found.len(), 1);
    let span = found[0];
    assert_eq!(span.end_line, 2);
    assert_eq!(span.end_line_for_kernel(), 3);
    assert_eq!(span.hides_lines(), 2);
}

#[test]
fn the_widest_block_wins_when_two_kinds_start_on_one_line() {
    // CASE 行同时是关键字块（0→3）与缩进块（0→2）的起点：只发一条，留范围最大的
    let text = "CASE\n  WHEN a THEN 1\n  ELSE 2\nEND";
    let found = spans(
        text,
        &FoldPlan {
            indent: true,
            brackets: true,
            blocks: SQL_BLOCKS,
            regions: false,
        },
    );
    assert_eq!(found.len(), 1, "同起始行只发一条: {found:?}");
    assert_eq!(found[0].end_line, 3);
    assert_eq!(found[0].end_line_for_kernel(), 4);
}

#[test]
fn indent_folding_marks_a_block_opened_by_a_header_line() {
    let text = "SELECT\n  column1,\n  column2,\n  column3\nFROM t";
    assert_eq!(lines(text, &FoldPlan::INDENT), [(0, 3)]);
}

#[test]
fn indent_folding_nests() {
    let text = "SELECT *\nFROM t\nWHERE\n  a = 1\n  AND\n    b = 2\n  AND c = 3";
    assert_eq!(lines(text, &FoldPlan::INDENT), [(2, 6), (4, 5)]);
}

#[test]
fn indent_folding_skips_blank_and_comment_lines() {
    let text = "SELECT\n  column1,\n  -- 这是注释\n  column2\nFROM t";
    assert_eq!(lines(text, &FoldPlan::INDENT), [(0, 3)]);
}

#[test]
fn indent_folding_needs_two_columns_of_depth() {
    let text = "SELECT 1\nFROM t\nWHERE a = 1";
    assert_eq!(lines(text, &FoldPlan::INDENT), []);
    // 只深 1 列不算块（是对齐，不是层级）
    assert_eq!(lines("SELECT 1\n x", &FoldPlan::INDENT), []);
}

#[test]
fn indent_folding_does_not_double_fold_inside_a_bracket_group() {
    // 括号组已经覆盖该区域，内部的缩进块不再产（旧实现 2026-10-29 修过的重复候选）
    let plan = FoldPlan {
        indent: true,
        brackets: true,
        blocks: &[],
        regions: false,
    };
    let text = "SELECT (\n  1\n  + 2\n)";
    assert_eq!(lines(text, &plan), [(0, 3)]);
}

#[test]
fn python_docstrings_and_brace_blocks_fold() {
    let text = "def f():\n    \"\"\"doc\n    more\n    \"\"\"\n    return 1";
    assert_eq!(lines(text, &FoldPlan::CODE), [(0, 4), (1, 3)]);
    assert_eq!(lines("cfg = {\n    'a': 1,\n}", &FoldPlan::CODE), [(0, 2)]);
}

#[test]
fn none_plan_folds_nothing() {
    assert_eq!(lines("SELECT (\n  1\n) AS x", &FoldPlan::NONE), []);
    assert_eq!(lines("SELECT\n  a,\n  b", &FoldPlan::NONE), []);
}

#[test]
fn code_plan_does_not_guess_sql_keyword_blocks() {
    // 没有 blocks 的语言（Python/JS）不会把 CASE…END 当块；只剩缩进那一条
    let text = "CASE\n  WHEN 1\nEND";
    assert_eq!(lines(text, &FoldPlan::CODE), [(0, 1)]);
}

// ---------------------------------------------------------------- 手动标记（`-- region` / `# region`）

fn sql_regions() -> FoldPlan {
    FoldPlan {
        indent: false,
        brackets: true,
        blocks: SQL_BLOCKS,
        regions: true,
    }
}

#[test]
fn a_region_marker_pair_folds_the_lines_between_them() {
    let text = "-- region 取数\nSELECT 1;\nSELECT 2;\n-- endregion";
    assert_eq!(lines(text, &sql_regions()), [(0, 3)]);
    // 名字可以没有，也可以两边不一致（VS Code 也不校验）
    assert_eq!(
        lines("--region\nSELECT 1;\n-- endregion 别的名字", &sql_regions()),
        [(0, 2)]
    );
}

#[test]
fn regions_nest_and_pair_on_a_stack() {
    let text =
        "-- region 外\nSELECT 1;\n-- region 内\nSELECT 2;\n-- endregion\nSELECT 3;\n-- endregion";
    assert_eq!(lines(text, &sql_regions()), [(0, 6), (2, 4)]);
}

#[test]
fn half_a_region_produces_no_candidate() {
    // 只有开 / 只有闭都不产候选：折到文末是假块，凭空折一块也是假块
    assert_eq!(lines("-- region\nSELECT 1;", &sql_regions()), []);
    assert_eq!(lines("SELECT 1;\n-- endregion", &sql_regions()), []);
    // 一个 region 只吞一行也算（开 → 闭 = 相邻两行）
    assert_eq!(lines("-- region\n-- endregion", &sql_regions()), [(0, 1)]);
}

#[test]
fn region_markers_in_every_line_comment_style_are_recognised() {
    let sql_text = "  -- region\n  SELECT 1;\n  -- endregion";
    assert_eq!(
        lines(sql_text, &sql_regions()),
        [(0, 2)],
        "带缩进的标记也认"
    );
    let code_text = "# region\nx = 1\n# endregion";
    assert_eq!(lines(code_text, &FoldPlan::CODE), [(0, 2)]);
    let rust_text = "// region\nfn f() {}\n// endregion";
    assert_eq!(lines(rust_text, &FoldPlan::CODE), [(0, 2)]);
}

#[test]
fn markers_inside_a_multi_line_string_or_comment_do_not_count() {
    // Python docstring 里贴着一段示例：那两行不是标记
    let text = "doc = \"\"\"\n# region\nb\n# endregion\n\"\"\"";
    assert_eq!(
        lines(text, &FoldPlan::CODE),
        [(0, 4)],
        "只留 docstring 自身那条"
    );
    // SQL 里同样的情形（`'` 跨行字符串）
    let quoted = "x = '\n-- region\n-- endregion\n'";
    let found = lines(quoted, &sql_regions());
    assert!(
        found.iter().all(|(start, _)| *start == 0),
        "字符串内部的两行不许配对: {found:?}"
    );
}

#[test]
fn indentation_only_languages_do_not_treat_hash_headings_as_regions() {
    // Markdown 的 `# ` 是标题：`# region` 在那里是一个叫 region 的标题，不是折叠标记
    let text = "# region\n正文\n# endregion";
    assert_eq!(lines(text, &FoldPlan::INDENT), []);
}

// ---- 运行期覆盖（设置 `editor.indent_folding` / `fold_open_keywords` / `fold_close_keywords`）----

fn with(text: &str, plan: &FoldPlan, over: &FoldOverrides) -> Vec<(usize, usize)> {
    spans_with(text, plan, over)
        .into_iter()
        .map(|span| (span.start_line, span.end_line))
        .collect()
}

#[test]
fn turning_indent_off_kills_indent_blocks_but_keeps_structural_ones() {
    let text = "def f():\n    a = (1,\n        2)\n    return a";
    // 档案：缩进 + 括号都在
    assert_eq!(lines(text, &FoldPlan::CODE), [(0, 3), (1, 2)]);
    // 设置关掉缩进折叠：只剩括号组（第 0 行的缩进块消失，第 1 行的括号组还在）
    let over = FoldOverrides {
        indent: Some(false),
        blocks: Vec::new(),
    };
    assert_eq!(with(text, &FoldPlan::CODE, &over), [(1, 2)]);
    // `Some(true)` 不给档案之外的语言硬开缩进：纯文本仍是空
    let on = FoldOverrides {
        indent: Some(true),
        blocks: Vec::new(),
    };
    assert_eq!(with("# 标题\n正文", &FoldPlan::NONE, &on), []);
}

#[test]
fn custom_keyword_pairs_fold_in_a_plain_text_document() {
    // 纯文本档案（`FoldPlan::NONE`）+ 用户词对 = 能折（这是 `foldable_with` 存在的理由）
    let over = FoldOverrides {
        indent: None,
        blocks: parse_pairs("BEGIN,START", "END,STOP"),
    };
    assert!(
        FoldPlan::NONE.foldable_with(&over),
        "自定义词对让纯文本也变成可折语言"
    );
    let text = "START 章节\n正文\nSTOP";
    assert_eq!(with(text, &FoldPlan::NONE, &over), [(0, 2)]);
    // 没写的闭词不会猜：只给一句 END 不产候选
    assert_eq!(with("START\n正文\nEND", &FoldPlan::NONE, &over), []);
}

#[test]
fn custom_pairs_win_over_the_language_pair_for_the_same_opening_word() {
    // SQL 档案里 `CASE … END` 是一对；设置把 CASE 的闭词改成 `ESAC` 后，
    // 旧的 END 不再收它（用户口径优先），而档案里别的对（BEGIN…END）不受影响
    let over = FoldOverrides {
        indent: None,
        blocks: parse_pairs("CASE", "ESAC"),
    };
    let text = "SELECT CASE\n  WHEN a THEN 1\nEND AS x";
    assert_eq!(with(text, &sql(), &over), [], "END 不再收 CASE");
    let esc = "SELECT CASE\n  WHEN a THEN 1\nESAC AS x";
    assert_eq!(with(esc, &sql(), &over), [(0, 2)]);
}

#[test]
fn parse_pairs_splits_on_both_comma_styles_and_pairs_by_index() {
    assert_eq!(
        parse_pairs("CASE, BEGIN ，IF", "END,END"),
        vec![
            ("CASE".to_string(), "END".to_string()),
            ("BEGIN".to_string(), "END".to_string()),
        ],
        "全角逗号 / 空格 / 多出来的开词都不猜"
    );
    assert_eq!(parse_pairs("  ", "END"), Vec::<(String, String)>::new());
    assert_eq!(parse_pairs("BEGIN", ""), Vec::<(String, String)>::new());
}

#[test]
fn empty_overrides_change_nothing() {
    let text = "SELECT (\n  1\n) AS x";
    assert_eq!(
        with(text, &sql(), &FoldOverrides::EMPTY),
        lines(text, &sql()),
        "EMPTY 覆盖必须与不带覆盖一字不差"
    );
}
