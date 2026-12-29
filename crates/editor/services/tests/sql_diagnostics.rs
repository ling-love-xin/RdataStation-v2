// 责任: `sql/diagnostics` 的行为合同——词法三族（括号 / 美元引用 / 未闭合构造）与语义两族
// （未知表 / 未知列）各自在什么输入上报、什么输入上不报，以及「宁缺毋滥」的两条退化
// （目录空跳过语义、超过 1MB 不扫）不被后续改动悄悄放宽。
//
// 口径来源：旧 `editor::language_service::face_diag::diagnostics`（逐条对照，不新增判据）。

use rds_editor_services::sql::diagnostics::{
    DiagLevel, SCAN_MAX_BYTES, SqlDiag, diagnose_catalog, diagnose_text,
};
use rds_editor_services::sql::metadata::{Catalog, CatalogBuilder, ColumnMeta, TableMeta};
use rds_sql::{CatalogTable, SqlDialect};

fn codes(diags: &[SqlDiag]) -> Vec<&'static str> {
    diags.iter().map(|d| d.code).collect()
}

/// 表目录：限定名 + 列（借用调用方自己的容器）
fn table<'a>(name: &'a str, columns: Vec<&'a str>) -> CatalogTable<'a> {
    CatalogTable {
        qualified_name: name,
        columns,
    }
}

#[test]
fn an_unmatched_paren_is_reported_once_per_statement() {
    let diags = diagnose_text("select (1;\nselect 2);\n", SqlDialect::Postgres, &[], false);
    assert_eq!(
        codes(&diags),
        vec!["unbalanced-paren", "stray-close-paren"],
        "按语句判：第一句的未闭合左括号与第二句的游离右括号各一处（输出按偏移排序）"
    );
    // 偏移回到文档坐标系：第一句的 `(` 在第 7 个字节（`select ` 之后）
    let unbalanced = diags
        .iter()
        .find(|d| d.code == "unbalanced-paren")
        .expect("有未闭合的左括号");
    assert_eq!((unbalanced.start, unbalanced.end), (7, 8));
    assert_eq!(
        &"select (1;\nselect 2);\n"[unbalanced.start..unbalanced.end],
        "("
    );
}

#[test]
fn parens_inside_literals_and_comments_are_not_counted() {
    // 字符串里的 `(` 与注释里的 `)` 在词法层已经是别的类，不参与配对
    let diags = diagnose_text("select '((' -- ))\n", SqlDialect::Postgres, &[], false);
    assert!(
        diags.is_empty(),
        "字面量与注释里的括号不算括号，实际：{diags:?}"
    );
}

#[test]
fn an_unterminated_string_points_at_its_opening_quote() {
    let text = "select 'abc\n";
    let diags = diagnose_text(text, SqlDialect::Postgres, &[], false);
    assert_eq!(codes(&diags), vec!["unterminated-string"]);
    assert_eq!(diags[0].start, 7, "指向开头的引号，不是文末");
    assert_eq!(&text[diags[0].start..diags[0].end], "'");
}

#[test]
fn an_unterminated_block_comment_covers_both_characters() {
    let text = "select 1 /* never closed\n";
    let diags = diagnose_text(text, SqlDialect::Postgres, &[], false);
    assert_eq!(codes(&diags), vec!["unterminated-comment"]);
    assert_eq!(
        (diags[0].start, diags[0].end),
        (9, 11),
        "范围是两个字符 `/*`"
    );
}

#[test]
fn a_closed_construct_reports_nothing() {
    for text in [
        "select 'abc';\n",
        "select 1 /* closed */;\n",
        "select $$abc$$;\n",
        "select 1;\n",
        "",
        "   \n",
    ] {
        let diags = diagnose_text(text, SqlDialect::Postgres, &[], false);
        assert!(diags.is_empty(), "{text:?} 不该有诊断，实际 {diags:?}");
    }
}

#[test]
fn a_dollar_parameter_is_not_an_unterminated_quote() {
    // `$1` 没有第二个 `$`，不是美元引用开头
    let diags = diagnose_text("select $1;\n", SqlDialect::Postgres, &[], false);
    assert!(diags.is_empty(), "`$1` 不该报美元引用，实际 {diags:?}");
}

#[test]
fn an_unterminated_dollar_quote_is_caught_at_token_level() {
    // 词法层把 `$$abc` 接成一个字符串 token（不是扫不动），只能靠 token 内容判
    let text = "select $$abc\n";
    let diags = diagnose_text(text, SqlDialect::Postgres, &[], false);
    assert_eq!(codes(&diags), vec!["unterminated-dollar-quote"]);
    assert_eq!(
        (diags[0].start, diags[0].end),
        (7, 9),
        "范围是开头标签 `$$`"
    );
}

#[test]
fn semantic_layer_reports_unknown_table_only_when_a_catalog_exists() {
    let tables = [table("public.users", vec!["id", "name"])];
    let with = diagnose_text(
        "select * from public.orders;\n",
        SqlDialect::Postgres,
        &tables,
        true,
    );
    assert!(
        codes(&with).contains(&"unknown_table"),
        "目录里有别的表 → `public.orders` 是未知表，实际 {with:?}"
    );

    // 同一个输入、同一份目录，但语义开关关掉：只剩词法层（这里是空的）
    let without = diagnose_text(
        "select * from public.orders;\n",
        SqlDialect::Postgres,
        &tables,
        false,
    );
    assert!(
        without.is_empty(),
        "语义开关关掉后不该有诊断，实际 {without:?}"
    );
}

#[test]
fn an_empty_catalog_silently_skips_the_semantic_layer() {
    // 目录空 = 调用方没有元数据（未绑定连接 / 缓存未载）：不做「全表未知」的误报
    let diags = diagnose_text(
        "select * from public.orders;\n",
        SqlDialect::Postgres,
        &[],
        true,
    );
    assert!(diags.is_empty(), "空目录不该产语义诊断，实际 {diags:?}");
}

#[test]
fn an_unknown_column_points_at_its_name() {
    let tables = [table("public.users", vec!["id", "name"])];
    // 不带裸 `*`：裸 `*` 会展开成无法与「真查不到来源」区分的列，语义层按口径跳过裸列诊断
    let text = "select id from public.users where nickname = 1;\n";
    let diags = diagnose_text(text, SqlDialect::Postgres, &tables, true);
    let hit = diags
        .iter()
        .find(|d| d.code == "unqualified_column")
        .expect("目录里没有 nickname → 未限定列");
    assert_eq!(&text[hit.start..hit.end], "nickname");
}

#[test]
fn a_known_query_reports_nothing_even_with_a_catalog() {
    let tables = [table("public.users", vec!["id", "name"])];
    let diags = diagnose_text(
        "select id from public.users;\n",
        SqlDialect::Postgres,
        &tables,
        true,
    );
    assert!(
        diags.is_empty(),
        "目录能解析的查询不该有诊断，实际 {diags:?}"
    );
}

#[test]
fn oversized_text_is_not_scanned() {
    let huge = "select 'x';\n".repeat(SCAN_MAX_BYTES / 10 + 2);
    assert!(huge.len() > SCAN_MAX_BYTES);
    let broken = format!("{huge}select (((;\n");
    let diags = diagnose_text(&broken, SqlDialect::Postgres, &[], false);
    assert!(diags.is_empty(), "超过门槛整篇不扫（不报半篇的错）");
}

#[test]
fn output_is_sorted_by_offset() {
    // 两句各一处：未闭合的左括号、游离的右括号；输入顺序与偏移顺序相反
    let diags = diagnose_text("select 1);\nselect (2;\n", SqlDialect::Postgres, &[], false);
    assert_eq!(codes(&diags), vec!["stray-close-paren", "unbalanced-paren"]);
    assert!(
        diags.windows(2).all(|pair| pair[0].start <= pair[1].start),
        "按 (start, end, code) 升序，实际 {diags:?}"
    );
}

#[test]
fn level_hint_keeps_lexical_errors_and_downgrades_semantic_ones() {
    let lexical = diagnose_text("select (1;\n", SqlDialect::Postgres, &[], false);
    assert!(
        lexical.iter().all(|d| d.level_hint() == DiagLevel::Error),
        "词法类是确定的错，直接 Error：{lexical:?}"
    );

    let tables = [table("public.users", vec!["id"])];
    let semantic = diagnose_text(
        "select * from public.orders;\n",
        SqlDialect::Postgres,
        &tables,
        true,
    );
    assert!(!semantic.is_empty(), "这一幕要有语义诊断");
    assert!(
        semantic
            .iter()
            .all(|d| d.level_hint() == DiagLevel::Warning),
        "目录可能被截断，语义类降一档：{semantic:?}"
    );
}

/// 目录快照（走 `CatalogBuilder`，与端口装目录同一条路径）
fn catalog_of(tables: &[(&str, &[&str])]) -> Catalog {
    let mut builder = CatalogBuilder::new();
    for (name, columns) in tables {
        let table = TableMeta::new(None, *name);
        for column in columns.iter() {
            builder.push_column(&table, ColumnMeta::new(*column, "text"));
        }
        builder.push_table(table);
    }
    builder.finish()
}

#[test]
fn diagnose_catalog_without_catalog_runs_only_the_lexical_layer() {
    // 未绑连接 / 目录未载：不该冒出「未知表」这类断言（那是没有目录时的假阳性）
    let diags = diagnose_catalog(
        "select * from public.orders;\nselect (1;\n",
        Some("postgres"),
        None,
        true,
    );
    assert_eq!(
        codes(&diags),
        vec!["unbalanced-paren"],
        "只留词法层，实际 {diags:?}"
    );
}

#[test]
fn diagnose_catalog_reads_the_owned_snapshot_and_reports_unknown_tables() {
    let catalog = catalog_of(&[("public.users", &["id", "name"])]);
    // 已知表 + 已知列：无诊断
    let ok = diagnose_catalog(
        "select id from public.users;\n",
        Some("postgres"),
        Some(&catalog),
        true,
    );
    assert!(ok.is_empty(), "目录能解析的查询不该有诊断，实际 {ok:?}");
    // 未知表：报 unknown_table（借用容器活到调用之后没问题）
    let missing = diagnose_catalog(
        "select * from public.orders;\n",
        Some("postgres"),
        Some(&catalog),
        true,
    );
    assert_eq!(codes(&missing), vec!["unknown_table"], "实际 {missing:?}");
}

#[test]
fn diagnose_catalog_falls_back_to_ansi_for_an_unknown_driver() {
    let catalog = catalog_of(&[("public.users", &["id"])]);
    // 认不出的驱动名不猜方言：按 Ansi 解析，照样能报未知表，且不 panic
    let missing = diagnose_catalog(
        "select * from public.orders;\n",
        Some("not-a-driver"),
        Some(&catalog),
        true,
    );
    assert_eq!(codes(&missing), vec!["unknown_table"], "实际 {missing:?}");
}
