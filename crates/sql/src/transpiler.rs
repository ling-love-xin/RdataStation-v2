//! 方言转译
//!
//! ## 为什么不能直接调 sqlglot 的 `transpile`
//!
//! **实测（架构 §12 #19）**：`transpile("SELECT 1; SELECT 2;")` 返回 `Ok("SELECT 1")` ——
//! 第二条及以后的语句**静默消失**，调用方连 `Err` 都收不到。生产路径
//! `SqlEngine::transpile` 同样如此（`crates/engine/tests/sqlglot_capabilities.rs` 的
//! 第 8 组探针把它钉在报告里）。
//!
//! 所以脚本转译走 [`super::script::rewrite_statements`]：**先按词法切分，再逐条转译**，
//! 回填原位。这同时解决了另外两件事：一条解析不了不影响其它条；语句外的注释与空行原样保留。
//! 面向单条的旧接口 [`transpile`] 保留（`SqlEngine::transpile` 的唯一落点，现仅测试消费；
//! 编辑器侧走 [`transpile_with_report`]）。
//!
//! ## 判定“解析不了”的结果
//!
//! 逐条转译失败的语句**逐字保留**并计数（`kept_verbatim`）——界面必须能说清
//! “有几条没动”，否则同一个功能在用户眼里就是“按了没反应”。
//!
//! ## 注释
//!
//! 单条用 `transpile_with_comments`（不是 `transpile`）：实测不带注释的实现会把
//! **语句开头的前导注释吃掉**（`"-- 头注释\nSELECT 1"` → `"SELECT 1"`），
//! 静默吃注释比“不转译”严重得多。行内 / 尾随注释仍会让该条解析失败 → **原样保留**
//! （与格式化同口径）。

use sqlglot_rust::{
    ChangeAction, Dialect, diff_ast, generate, generate_pretty, parse,
    transpile as sqlglot_transpile, transpile_with_comments, validate_dialect_support,
};

use super::analysis::{ChangeSummary, node_text};
use super::engine::SqlDialect;
use super::refs::to_inner_dialect;
use super::rewrite::rewrite_statements;
use super::split::split_statements;

/// 转译的结果（给界面用：**翻了几条 / 哪几条没动**都要说得清）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranspileReport {
    /// 转译后的整篇文本（转译不了的语句**逐字保留**）
    pub text: String,
    /// 成功转译的语句数
    pub transpiled: usize,
    /// 解析 / 转译失败、逐字保留的语句数（0 = 全篇都翻了）
    pub kept_verbatim: usize,
    /// 逐条语句在 `text` 里的区间（`rewritten == false` 即"没翻、原样保留"那几条）
    pub segments: Vec<super::rewrite::RewriteSegment>,
}

/// 脚本级方言转译（**先切分再逐条转译**，脚本一条都不丢）
pub fn transpile_with_report(sql: &str, source: SqlDialect, target: SqlDialect) -> TranspileReport {
    let src = to_inner_dialect(source);
    let tgt = to_inner_dialect(target);
    let rewritten = rewrite_statements(sql, |body| transpile_single(body, src, tgt));
    TranspileReport {
        text: rewritten.text,
        transpiled: rewritten.rewritten,
        kept_verbatim: rewritten.kept_verbatim,
        segments: rewritten.segments,
    }
}

/// 转译一条语句（失败返回 `None`：调用方逐字保留）
///
/// 用 `transpile_with_comments`：**前导注释要跟着语句一起过去**（实测不带注释的
/// `transpile` 会把 `-- 头注释\nSELECT 1` 里的注释吃掉）。
fn transpile_single(body: &str, source: Dialect, target: Dialect) -> Option<String> {
    let out = transpile_with_comments(body, source, target).ok()?;
    // 生成器是否带尾分号未在文档中承诺：统一裁掉（分隔符由脚本骨架补 `;\n\n`）
    let text = out.trim().trim_end_matches(';').trim().to_string();
    if text.is_empty() {
        return None;
    }
    Some(text)
}

/// 转译单条 SQL（**旧接口，只吃单条**）
///
/// 多语句脚本请用 [`SqlEngine::transpile_report`]（脚本走整篇接口会静默丢语句）。
pub fn transpile(sql: &str, source: SqlDialect, target: SqlDialect) -> Result<String, String> {
    let src = to_inner_dialect(source);
    let tgt = to_inner_dialect(target);

    sqlglot_transpile(sql, src, tgt).map_err(|e| e.to_string())
}

/// 五步回执里的单步状态
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepState {
    /// 这一步做了事、没有改变内容
    Ok,
    /// 这一步改了内容
    Changed,
    /// 这一步失败（语句被拦下）
    Error,
    /// 前面已经失败 / 被拒绝，这一步没有执行
    Skipped,
}

impl StepState {
    /// 是否算“通过”（界面用它决定要不要往下走）
    pub fn is_ok(self) -> bool {
        matches!(self, Self::Ok | Self::Changed)
    }
}

/// 管线里的一步（`parse` / `transform` / `validate` / `generate` / `diff`）
///
/// `call` 与 `outcome` 是**事实**（真实调用的函数、真实的计数 / 错误），
/// 不含任何界面文案——说明文字由视图层按状态拼，避免把 UI 口径沉到 SQL crate。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranslateStep {
    /// 阶段名（`parse` 等，界面直接显示）
    pub phase: &'static str,
    pub state: StepState,
    /// 调用的引擎 API（带方言参数）
    pub call: String,
    /// 这一步的产物摘要（解析成功 / 改写 N 处 / 具体错误原文 / 字节数与行数）
    pub outcome: String,
}

/// 一条语句在整条管线里的最终去向
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TraceStatus {
    /// 转译成功且有改写
    Rewritten,
    /// 转译成功但 AST 无变化（输出可能与原文逐字一致）
    Unchanged,
    /// `validate_dialect_support` 拒绝（目标方言没有等价物）
    Rejected,
    /// `parse` 失败（语法不完整等）
    Unparsed,
}

impl TraceStatus {
    pub fn is_rejected(self) -> bool {
        matches!(self, Self::Rejected | Self::Unparsed)
    }
}

/// 一条语句的完整回执（原文 / 结果 / 五步 / AST 变更明细）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranslateStatement {
    /// 原文里的起始行号（1-based）
    pub line: usize,
    /// 语句原文（已去首尾空白，不含分隔分号）
    pub text: String,
    /// 结果文本（被拒绝 / 解析失败时等于原文）
    pub result: String,
    pub status: TraceStatus,
    pub steps: Vec<TranslateStep>,
    /// AST 级差异（含“保留”，调用方自筛）
    pub changes: Vec<ChangeSummary>,
    /// 失败原因原文（`Rejected` / `Unparsed` 才有）
    pub error: Option<String>,
}

impl TranslateStatement {
    /// 结构性改动条数（不含“保留”）
    pub fn structural_changes(&self) -> usize {
        self.changes.iter().filter(|c| c.structural).count()
    }

    /// 某一动作的条数（`插入` / `删除` / `移动` / `替换` / `保留`）
    pub fn count_action(&self, action: &str) -> usize {
        self.changes.iter().filter(|c| c.action == action).count()
    }
}

/// 变更动作 → 台账行（与 `diff_summaries` 同一口径，区别是不再重新解析目标文本）
fn summarize_change(change: ChangeAction) -> ChangeSummary {
    match change {
        ChangeAction::Insert(node) => ChangeSummary {
            action: "插入",
            detail: node_text(&node),
            structural: true,
        },
        ChangeAction::Remove(node) => ChangeSummary {
            action: "删除",
            detail: node_text(&node),
            structural: true,
        },
        ChangeAction::Move(before, after) => ChangeSummary {
            action: "移动",
            detail: format!("{} → {}", node_text(&before), node_text(&after)),
            structural: true,
        },
        ChangeAction::Update(before, after) => ChangeSummary {
            action: "替换",
            detail: format!("{} → {}", node_text(&before), node_text(&after)),
            structural: true,
        },
        ChangeAction::Keep(before, _) => ChangeSummary {
            action: "保留",
            detail: node_text(&before),
            structural: false,
        },
    }
}

fn step(phase: &'static str, state: StepState, call: String, outcome: String) -> TranslateStep {
    TranslateStep {
        phase,
        state,
        call,
        outcome,
    }
}

/// 逐语句跑完整条管线，返回每条语句的五步回执（界面唯一数据源）
///
/// 与 [`transpile_with_report`] 的分工：
///   - `transpile_with_report` 负责**整篇文本**（保留注释与空行，确认后写回用）；
///   - 本函数负责**看得见的过程**（哪一步改了什么、为什么被拒绝），逐条独立，
///     一条失败不影响其它条。
///
/// `pretty` 决定 `generate` 用紧凑还是美化接口——两个接口只在空白上不同。
pub fn translate_trace(
    sql: &str,
    source: SqlDialect,
    target: SqlDialect,
    pretty: bool,
) -> Vec<TranslateStatement> {
    let src = to_inner_dialect(source);
    let tgt = to_inner_dialect(target);
    let generate_call = if pretty {
        "generate_pretty(&ast, target)"
    } else {
        "generate(&ast, target)"
    };

    split_statements(sql)
        .into_iter()
        .map(|statement| {
            let text = statement.text(sql).to_string();
            let mut steps = Vec::with_capacity(5);
            let parse_call = format!("parse(sql, {src:?})");

            // 1) parse
            let parsed = match parse(&text, src) {
                Ok(ast) => {
                    steps.push(step(
                        "parse",
                        StepState::Ok,
                        parse_call,
                        "1 条语句 · 解析成功".to_string(),
                    ));
                    ast
                }
                Err(error) => {
                    let message = error.to_string();
                    steps.push(step("parse", StepState::Error, parse_call, message.clone()));
                    for phase in ["transform", "validate", "generate", "diff"] {
                        steps.push(step(
                            phase,
                            StepState::Skipped,
                            String::new(),
                            "未执行".into(),
                        ));
                    }
                    return TranslateStatement {
                        line: statement.line,
                        text: text.clone(),
                        result: text,
                        status: TraceStatus::Unparsed,
                        steps,
                        changes: Vec::new(),
                        error: Some(message),
                    };
                }
            };

            // 2) transform
            let transformed = sqlglot_rust::dialects::transform(&parsed, src, tgt);
            let generated_raw = if pretty {
                generate_pretty(&transformed, tgt)
            } else {
                generate(&transformed, tgt)
            };
            let generated = generated_raw
                .trim()
                .trim_end_matches(';')
                .trim()
                .to_string();
            let transformed_differs = generated.trim() != text.trim();

            // 3) validate（与 `transpile` 同一口径：校验的是源 AST，不是生成结果）
            let validated = validate_dialect_support(&parsed, tgt);

            let changes: Vec<ChangeSummary> = diff_ast(&parsed, &transformed)
                .into_iter()
                .map(summarize_change)
                .collect();
            let structural = changes.iter().filter(|c| c.structural).count();
            let kept = changes.iter().filter(|c| !c.structural).count();

            steps.push(step(
                "transform",
                if transformed_differs {
                    StepState::Changed
                } else {
                    StepState::Ok
                },
                format!("transform(&ast, {src:?}, {tgt:?})"),
                if structural > 0 {
                    format!("改写 {structural} 处 · 保持 {kept}")
                } else {
                    format!("无改写 · 保持 {kept}")
                },
            ));

            match validated {
                Err(error) => {
                    let message = error.to_string();
                    steps.push(step(
                        "validate",
                        StepState::Error,
                        "validate_dialect_support(&ast, target)".into(),
                        message.clone(),
                    ));
                    steps.push(step(
                        "generate",
                        StepState::Skipped,
                        generate_call.into(),
                        "已生成 · 未采用（校验拒绝）".into(),
                    ));
                    steps.push(step(
                        "diff",
                        StepState::Ok,
                        "diff_ast(&src_ast, &out_ast)".into(),
                        format!("保持 {kept} · 结构改动 {structural}"),
                    ));
                    TranslateStatement {
                        line: statement.line,
                        text: text.clone(),
                        result: text,
                        status: TraceStatus::Rejected,
                        steps,
                        changes,
                        error: Some(message),
                    }
                }
                Ok(()) => {
                    steps.push(step(
                        "validate",
                        StepState::Ok,
                        "validate_dialect_support(&ast, target)".into(),
                        "未命中 · 覆盖面 2 类".into(),
                    ));
                    steps.push(step(
                        "generate",
                        StepState::Ok,
                        generate_call.into(),
                        format!(
                            "{} B · {} 行",
                            generated.len(),
                            generated.lines().count().max(1)
                        ),
                    ));
                    steps.push(step(
                        "diff",
                        StepState::Ok,
                        "diff_ast(&src_ast, &out_ast)".into(),
                        format!("保持 {kept} · 结构改动 {structural}"),
                    ));
                    let status = if structural > 0 {
                        TraceStatus::Rewritten
                    } else {
                        TraceStatus::Unchanged
                    };
                    TranslateStatement {
                        line: statement.line,
                        text,
                        result: generated,
                        status,
                        steps,
                        changes,
                        error: None,
                    }
                }
            }
        })
        .collect()
}

/// 单条语句的「原文对比」补丁（unified diff，喂 `DiffFile::parse`）
///
/// 为什么补丁在数据层生成：UI 只认 patch 文本（`diff::DiffFile::parse`），
/// 而「哪两条文本配成一对」是转译回执的口径，不该在视图里重新拼。
/// 两侧完全一致时返回 `None`——没有差异就不该弹一个空 diff。
pub fn statement_patch(label: &str, before: &str, after: &str) -> Option<String> {
    if before == after {
        return None;
    }
    let diff = similar::TextDiff::from_lines(before, after);
    let patch = diff
        .unified_diff()
        .context_radius(3)
        .header(&format!("a/{label}"), &format!("b/{label}"))
        .to_string();
    if patch.trim().is_empty() {
        None
    } else {
        Some(patch)
    }
}

#[cfg(test)]
mod tests {
    // 安全模式：**不通配导入**
    use super::{statement_patch, transpile, transpile_with_report};
    use crate::{SqlDialect, split_statements};

    /// **硬约束回归（架构 §12 #19）**：脚本转译**一条都不能丢**
    #[test]
    fn a_script_never_loses_statements() {
        let script = "SELECT 1; SELECT 2; SELECT 3;";
        let report = transpile_with_report(script, SqlDialect::Ansi, SqlDialect::Postgres);
        assert_eq!(report.transpiled, 3, "三条都该转译：{}", report.text);
        assert_eq!(report.kept_verbatim, 0);
        // 条数是**切分回去数的**——不是数关键字（那会自证）
        assert_eq!(
            split_statements(&report.text).len(),
            3,
            "转译后的脚本必须还是三条：{:?}",
            report.text
        );
        for needle in ["1", "2", "3"] {
            assert!(
                report.text.contains(needle),
                "{needle} 丢了：{}",
                report.text
            );
        }
    }

    /// 对照：**单条接口对脚本必须报错**——0.10.33 起上游不再静默截断（旧缺陷已修复），
    /// 明确报解析错误；项目转译一律走 [`transpile_with_report`]（先切分再逐条），不碰单条接口。
    /// 若哪天它又「宽恕」脚本了，这段注释与架构 §12 #19 都该再更新。
    #[test]
    fn the_single_statement_api_rejects_a_script() {
        let error = transpile(
            "SELECT 1; SELECT 2;",
            SqlDialect::Ansi,
            SqlDialect::Postgres,
        )
        .expect_err("单条接口对脚本必须报错（不再静默截断）");
        assert!(error.contains("Unexpected token"), "报错要可读：{error}");
    }

    /// 真的翻了东西：MySQL 的反引号标识符在 PostgreSQL 下换成双引号
    #[test]
    fn identifiers_get_requoted_for_the_target_dialect() {
        let report = transpile_with_report(
            "SELECT `a` FROM `t` LIMIT 1",
            SqlDialect::Mysql,
            SqlDialect::Postgres,
        );
        assert_eq!(report.transpiled, 1);
        assert!(
            report.text.contains("\"a\"") && report.text.contains("\"t\""),
            "PG 目标该用双引号：{}",
            report.text
        );
        assert!(
            !report.text.contains('`'),
            "反引号不该留在 PG 文本里：{}",
            report.text
        );
    }

    /// 解析不了的语句逐字保留并计数（不静默丢、不报成成功）
    #[test]
    fn unparseable_statements_are_kept_and_counted() {
        let report = transpile_with_report(
            "SELECT 1;\nSELECT (\nSELECT 3;",
            SqlDialect::Ansi,
            SqlDialect::Postgres,
        );
        assert_eq!(report.transpiled, 1);
        assert_eq!(report.kept_verbatim, 1);
        assert!(
            report.text.contains("SELECT (\nSELECT 3"),
            "没写完的那条必须逐字在里面：{}",
            report.text
        );
    }

    /// 语句外的注释与空行原样保留（注释归用户）
    #[test]
    fn comments_and_blank_lines_survive() {
        let report = transpile_with_report(
            "-- 头注释\nSELECT `a` FROM `t`;\n\n-- 尾注释\n",
            SqlDialect::Mysql,
            SqlDialect::Postgres,
        );
        assert!(report.text.contains("-- 头注释"), "{}", report.text);
        assert!(report.text.contains("-- 尾注释"), "{}", report.text);
        assert!(report.text.contains("\"a\""), "{}", report.text);
    }

    #[test]
    fn empty_input_comes_back_unchanged() {
        let report = transpile_with_report("", SqlDialect::Ansi, SqlDialect::Postgres);
        assert_eq!(report.text, "");
        assert_eq!(report.transpiled, 0);
        assert_eq!(report.kept_verbatim, 0);
    }

    #[test]
    fn same_dialect_transpile_keeps_the_text_readable() {
        // 同方言不必“不变”，但必须仍是能解析的 SQL、且语句不丢
        let report = transpile_with_report(
            "SELECT a, b FROM t WHERE x = 1;",
            SqlDialect::Postgres,
            SqlDialect::Postgres,
        );
        assert_eq!(report.kept_verbatim, 0, "{}", report.text);
        assert!(report.text.contains("SELECT"), "{}", report.text);
    }

    #[test]
    fn test_transpile_mysql_to_postgres() {
        let result = transpile("SELECT NOW()", SqlDialect::Mysql, SqlDialect::Postgres);
        assert!(result.is_ok());
    }

    #[test]
    fn test_transpile_same_dialect() {
        let result = transpile("SELECT 1", SqlDialect::Ansi, SqlDialect::Ansi);
        assert!(result.is_ok());
    }

    // ---- 五步回执（translate_trace） -------------------------------------

    use super::{StepState, TraceStatus, translate_trace};

    /// 每条语句都有自己的五步，且顺序固定（界面按这个顺序渲染管线）
    #[test]
    fn every_statement_gets_the_five_phases_in_order() {
        let traces = translate_trace(
            "SELECT 1; SELECT 2; SELECT 3;",
            SqlDialect::Ansi,
            SqlDialect::Postgres,
            false,
        );
        assert_eq!(traces.len(), 3, "三条语句三条回执");
        for trace in &traces {
            let phases: Vec<_> = trace.steps.iter().map(|step| step.phase).collect();
            assert_eq!(
                phases,
                vec!["parse", "transform", "validate", "generate", "diff"],
                "阶段顺序固定"
            );
            assert!(
                !trace.status.is_rejected(),
                "三条都能过校验：{} / {}",
                trace.text,
                trace.error.clone().unwrap_or_default()
            );
        }
    }

    /// 真被改写：反引号换成双引号，回执里 transform 必须是 Changed 且给了结构化条数
    #[test]
    fn a_rewritten_statement_reports_transform_changes() {
        let traces = translate_trace(
            "SELECT `a` FROM `t`",
            SqlDialect::Mysql,
            SqlDialect::Postgres,
            false,
        );
        let trace = &traces[0];
        assert!(trace.result.contains("\"a\""), "{}", trace.result);
        assert_eq!(trace.status, TraceStatus::Rewritten);
        let transform = trace
            .steps
            .iter()
            .find(|step| step.phase == "transform")
            .expect("transform 步必须在");
        assert_eq!(transform.state, StepState::Changed);
        assert!(
            trace.structural_changes() > 0,
            "台账要能列出改了什么：{:?}",
            trace.changes
        );
    }

    /// 目标方言没有等价物：validate 报错、后续步骤标跳过、结果退回原文
    #[test]
    fn an_unsupported_construct_is_rejected_and_keeps_the_original() {
        let sql = "SELECT * FROM orders FOR SYSTEM_TIME AS OF '2025-01-01'";
        let traces = translate_trace(sql, SqlDialect::Postgres, SqlDialect::Mysql, false);
        let trace = &traces[0];
        assert_eq!(trace.status, TraceStatus::Rejected);
        assert_eq!(trace.result, sql, "拒绝时逐字保留");
        let validate = trace
            .steps
            .iter()
            .find(|step| step.phase == "validate")
            .expect("validate 步必须在");
        assert_eq!(validate.state, StepState::Error);
        assert!(
            validate.outcome.contains("Unsupported feature"),
            "错误原文要透出：{}",
            validate.outcome
        );
        let generate = trace
            .steps
            .iter()
            .find(|step| step.phase == "generate")
            .expect("generate 步必须在");
        assert_eq!(generate.state, StepState::Skipped, "被拒绝时不采用生成结果");
    }

    /// 语法不完整：parse 失败，其余四步全部标跳过（不假装跑过）
    #[test]
    fn an_unparsable_statement_stops_at_parse() {
        let traces = translate_trace("SELECT (", SqlDialect::Ansi, SqlDialect::Postgres, false);
        let trace = &traces[0];
        assert_eq!(trace.status, TraceStatus::Unparsed);
        assert_eq!(trace.result, "SELECT (");
        assert_eq!(trace.steps[0].state, StepState::Error);
        assert!(
            trace.steps[1..]
                .iter()
                .all(|step| step.state == StepState::Skipped),
            "解析失败后不该继续跑"
        );
        assert!(trace.error.is_some());
    }

    /// 原文对比的补丁：两侧一致 → 不给（不弹空 diff）；有差异 → 带 a/ b/ 头，能喂 DiffFile
    #[test]
    fn patch_only_exists_when_the_two_sides_differ() {
        assert!(statement_patch("语句 1", "SELECT 1", "SELECT 1").is_none());

        let patch = statement_patch("语句 1", "SELECT `a` FROM `t`", "SELECT \"a\" FROM \"t\"")
            .expect("两侧不同就该有补丁");
        assert!(patch.starts_with("--- a/语句 1"), "补丁头要对得上：{patch}");
        assert!(patch.contains("+++ b/语句 1"), "补丁头要对得上：{patch}");
        assert!(patch.contains("-SELECT `a` FROM `t`"), "删行要在：{patch}");
        assert!(
            patch.contains("+SELECT \"a\" FROM \"t\""),
            "增行要在：{patch}"
        );
    }

    /// 美化只影响空白：行数变多、但结构化改写条数不变
    #[test]
    fn pretty_output_only_changes_whitespace() {
        let sql = "SELECT a, b FROM t WHERE a = 1";
        let compact = translate_trace(sql, SqlDialect::Postgres, SqlDialect::Mysql, false);
        let pretty = translate_trace(sql, SqlDialect::Postgres, SqlDialect::Mysql, true);
        assert_eq!(compact.len(), 1);
        assert!(
            pretty[0].result.lines().count() > compact[0].result.lines().count(),
            "美化版应当多行：{}",
            pretty[0].result
        );
        assert_eq!(
            pretty[0].structural_changes(),
            compact[0].structural_changes(),
            "美化不该改变改写内容"
        );
    }
}
