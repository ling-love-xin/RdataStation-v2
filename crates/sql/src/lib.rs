//! SQL 语言服务 crate（rds-sql）
//!
//! 自 engine 抽取（2026-10-29，见 `docs/architecture/layout/crate-slimming-engine.md` 第一刀）：
//! 本 crate 是 sqlglot-rust 在 RdataStation 中的唯一接入点。
//! 所有对底层 SQL 解析、生成、构建、优化、方言转换能力的调用，
//! 均通过本 crate 间接进行。业务模块不直接依赖 sqlglot-rust 的 API。
//!
//! # 子模块
//!
//! - `engine` — SqlEngine 结构体定义与公开方法
//! - `parser` — SQL 解析与特征检测（parse_and_route）
//! - `split` — 词法级语句切分（执行当前语句 / 批量执行 / 语句数的基础，不依赖解析器）
//! - `highlight` — 词法高亮区间（tokenizer 驱动，视图层只负责上色）
//! - `builder` — Expression Builder 封装（DDL/DML 生成）
//! - `formatter` — SQL 格式化
//! - `transpiler` — 方言转换
//! - `explain` — 执行计划（EXPLAIN）的方言前缀
//! - `rewrite` — 脚本级改写骨架（切分 → 逐条改写 → 原位回填，格式化与转译共用；
//!   原 `sql::script`，因与脚本词法器模块 `script` 同名而改名）
//! - `filter` — 下发源库的筛选改写（包一层子查询 + WHERE + ORDER BY 提到外层）
//! - `bind` — 参数绑定（DBeaver 式 `:name` 扫描与字面替换）
//! - `script` — 脚本语言词法高亮（Python / R / Rust / Markdown / JSON / Log，
//!   自 engine `script` 模块随迁，产出与 SQL 同构的 `HighlightSpan`）

mod analysis;
mod bind;
mod builder;
mod engine;
mod expand;
pub mod explain;
mod filter;
mod formatter;
mod function_manual;
mod functions;
pub mod guard;
mod highlight;
mod hover;
mod jump;
mod parser;
mod refs;
mod rewrite;
pub mod script;
mod semantic;
mod split;
mod table_lineage;
mod tables;
mod transpiler;

pub use analysis::{
    AnalysisPrefs, ChangeSummary, ColumnEdge, ColumnLineage, ColumnNode, ColumnNodeKind,
    LineageDiagram, LineageStep, PlanGraph, PlanStep, PlanSummary, ScopeReport, ScopeSource,
    TableCatalog, TypedColumn, TypedTable, column_lineage, column_lineage_with, column_types,
    column_types_with, data_type_label, diff_summaries, lineage_diagram, lineage_diagram_with,
    lineage_of_column, lineage_of_column_with, normalize_type_name, optimize_sql, plan_graph,
    plan_summary, prefs, pushdown_sql, scope_report, set_prefs, translate_time_format,
    unsupported_for_target,
};
pub use bind::{param_names, substitute_params};
pub use builder::QualifiedTable;
pub use engine::{AlterOperation, ColumnDefInfo, DdlInfo, SqlDialect, SqlEngine, SqlStatementType};
pub use expand::{expand_stars, expand_stars_with};
pub use explain::{
    ActualFacts, MetricInfo, PlanLayer, PlanNode, PlanOrigin, PlanSet, PlanTree, ProfileRun,
    RESET_EXPLAIN_OUTPUT, SET_EXPLAIN_ALL, SourceScanFacts, explain_sql, is_federated_operator,
};
pub use filter::{
    PagedWindow, Rewrite, WINDOW_ALIAS, WINDOW_PREFIX, has_top_level_limit, has_top_level_order,
    rewrite_as_count, rewrite_as_window, rewrite_with_column_filter, rewrite_with_filter,
    rewrite_with_grouping, rewrite_with_order, rewrite_with_where, rewrite_with_where_order,
};
pub use formatter::{
    ClauseStyle, CommaStyle, FormatOptions, FormatReport, IndentChar, KeywordCase, NewLineKind,
};
pub use function_manual::{MANUAL, ManualCategory, ManualEntry, search_manual};
pub use functions::{
    FunctionSignature, ParamInfo, builtin_signatures, catalog_query, parameter_query,
    parse_catalog_rows,
};
pub use highlight::{ContextKind, HighlightSpan, TokenClass, context_kind_at, highlight_spans};
pub use hover::{HoverInfo, HoverKind, hover_at};
pub use jump::{JumpKind, JumpTarget, jump_at};
pub use parser::ProjectionSource;
pub use rewrite::{RewriteSegment, ScriptRewrite};
pub use semantic::{CatalogTable, SemanticIssue, diagnose};
pub use split::{SqlStatement, split_statements};
pub use table_lineage::{
    RESULT_SET, StatementBrief, StatementKind, TableEdge, TableLineage, TableNode, TableNodeKind,
    statement_briefs, table_lineage,
};
pub use tables::{TablePath, cte_columns, cte_names, table_paths};
pub use transpiler::{
    StepState, TraceStatus, TranspileReport, TranslateStatement, TranslateStep, statement_patch,
    translate_trace, transpile_with_report,
};

pub use parser::output_columns;
