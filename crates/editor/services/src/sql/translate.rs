// 责任: 方言转译的服务层（SQL 正文 + 源/目标方言 → 预览态：分段正文 + 统计 + 拒绝原因）。
//   解析与转译一律落到 `rds_sql::transpile_with_report`（先切分再逐条转译，脚本一条不丢）。
// 不拆理由: 只有两个纯函数（目标目录 + 预览态），拆开会让"哪几条没翻"的口径分家。
//
// 「未转译标红」的实现前提在这里：`TranspileReport.segments` 给出每条语句在输出文本里的
// 字节区间（`rewritten == false` = 原样保留），本层把它连同语句之间的注释 / 空行一起切成
// 可顺序拼接的段——界面照段渲染，只把失败段画成错误色。

use editor_model::translate_panel::{TranslateBlock, TranslatePanelState};
use rds_sql::{SqlDialect, transpile_with_report};

/// 可作目标的方言（全目录排除源方言自己——同方言是格式化的活，不是转译）
pub fn target_dialects(source: SqlDialect) -> Vec<SqlDialect> {
    SqlDialect::ALL
        .iter()
        .copied()
        .filter(|candidate| *candidate != source)
        .collect()
}

/// 算一份转译预览
///
/// 拒绝（`problem`）只有三种：文档为空、源与目标同一个方言、整篇一条都没翻成。
/// 部分失败不算拒绝——成功的照常可落，失败的在预览里标出来（`kept_verbatim`）。
pub fn translate_panel(sql: &str, source: SqlDialect, target: SqlDialect) -> TranslatePanelState {
    let mut state = TranslatePanelState::new(source.label(), target.label());
    if sql.trim().is_empty() {
        return state.with_problem("没有可转译的语句：文档是空的");
    }
    if source == target {
        return state.with_problem(format!(
            "源与目标是同一个方言（{}），没有可转的",
            source.label()
        ));
    }

    let report = transpile_with_report(sql, source, target);
    state.transpiled = report.transpiled;
    state.kept_verbatim = report.kept_verbatim;

    // 语句之间的注释 / 空行不在任何 segment 里：按 cursor 补齐，保证段能顺序拼回全文
    let text = report.text.as_str();
    let mut cursor = 0usize;
    for segment in &report.segments {
        if segment.start < cursor || segment.end > text.len() {
            continue; // 防御：区间不合法就跳过（上游已保证递增，不该发生）
        }
        if segment.start > cursor {
            state
                .blocks
                .push(TranslateBlock::new(&text[cursor..segment.start], true));
        }
        state.blocks.push(TranslateBlock::new(
            &text[segment.start..segment.end],
            segment.rewritten,
        ));
        cursor = segment.end;
    }
    if cursor < text.len() {
        state
            .blocks
            .push(TranslateBlock::new(&text[cursor..], true));
    }

    if report.transpiled == 0 {
        state.problem = Some(format!(
            "{} 条语句全部转译失败，正文没有变化",
            report.kept_verbatim
        ));
    }
    state
}

#[cfg(test)]
mod tests {
    use super::{target_dialects, translate_panel};
    use rds_sql::SqlDialect;

    #[test]
    fn targets_exclude_the_source_dialect() {
        let targets = target_dialects(SqlDialect::Mysql);
        assert_eq!(targets.len(), SqlDialect::ALL.len() - 1);
        assert!(!targets.contains(&SqlDialect::Mysql));
        assert!(targets.contains(&SqlDialect::Postgres));
    }

    #[test]
    fn blocks_cover_the_whole_preview_and_flag_the_ones_left_alone() {
        let state = translate_panel(
            "-- 头注释\nselect `a` from t; select (",
            SqlDialect::Mysql,
            SqlDialect::Postgres,
        );
        assert_eq!(state.transpiled, 1, "{}", state.summary());
        assert_eq!(state.kept_verbatim, 1);
        let joined: String = state.blocks.iter().map(|b| b.text.as_str()).collect();
        assert!(joined.contains("-- 头注释"), "注释要在预览里：{joined}");
        let kept: Vec<&str> = state
            .blocks
            .iter()
            .filter(|b| !b.converted)
            .map(|b| b.text.as_str())
            .collect();
        assert_eq!(kept, vec!["select ("], "失败段要单独成段才标得红");
        assert!(state.can_apply(), "部分失败不拦用户落正文");
    }

    #[test]
    fn a_same_dialect_pair_is_refused() {
        let state = translate_panel("select 1", SqlDialect::Mysql, SqlDialect::Mysql);
        assert!(!state.can_apply());
        assert!(state.problem.is_some());
        assert!(state.is_empty());
    }

    #[test]
    fn an_empty_document_is_refused() {
        let state = translate_panel("   \n", SqlDialect::Mysql, SqlDialect::Postgres);
        assert!(!state.can_apply());
    }

    #[test]
    fn an_untranslatable_script_is_refused_as_a_whole() {
        let state = translate_panel("select (", SqlDialect::Mysql, SqlDialect::Postgres);
        assert_eq!(state.transpiled, 0);
        assert_eq!(state.kept_verbatim, 1);
        assert!(!state.can_apply(), "一条都没翻成时不该让用户白替换一次");
        assert!(state.problem.is_some());
    }
}
