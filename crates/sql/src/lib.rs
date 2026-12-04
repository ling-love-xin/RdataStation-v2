//! SQL 璇█鏈嶅姟 crate锛坮ds-sql锛?
//!
//! 鑷?engine 鎶藉彇锛?026-10-29锛岃 `docs/architecture/layout/crate-slimming-engine.md` 绗竴鍒€锛夛細
//! 鏈?crate 鏄?sqlglot-rust 鍦?RdataStation 涓殑鍞竴鎺ュ叆鐐广€?
//! 鎵€鏈夊搴曞眰 SQL 瑙ｆ瀽銆佺敓鎴愩€佹瀯寤恒€佷紭鍖栥€佹柟瑷€杞崲鑳藉姏鐨勮皟鐢紝
//! 鍧囬€氳繃鏈?crate 闂存帴杩涜銆備笟鍔℃ā鍧椾笉鐩存帴渚濊禆 sqlglot-rust 鐨?API銆?
//!
//! # 瀛愭ā鍧?
//!
//! - `engine` 鈥?SqlEngine 缁撴瀯浣撳畾涔変笌鍏紑鏂规硶
//! - `parser` 鈥?SQL 瑙ｆ瀽涓庣壒寰佹娴嬶紙parse_and_route锛?
//! - `split` 鈥?璇嶆硶绾ц鍙ュ垏鍒嗭紙鎵ц褰撳墠璇彞 / 鎵归噺鎵ц / 璇彞鏁扮殑鍩虹锛屼笉渚濊禆瑙ｆ瀽鍣級
//! - `highlight` 鈥?璇嶆硶楂樹寒鍖洪棿锛坱okenizer 椹卞姩锛岃鍥惧眰鍙礋璐ｄ笂鑹诧級
//! - `builder` 鈥?Expression Builder 灏佽锛圖DL/DML 鐢熸垚锛?
//! - `formatter` 鈥?SQL 鏍煎紡鍖?
//! - `transpiler` 鈥?鏂硅█杞崲
//! - `explain` 鈥?鎵ц璁″垝锛圗XPLAIN锛夌殑鏂硅█鍓嶇紑
//! - `rewrite` 鈥?鑴氭湰绾ф敼鍐欓鏋讹紙鍒囧垎 鈫?閫愭潯鏀瑰啓 鈫?鍘熶綅鍥炲～锛屾牸寮忓寲涓庤浆璇戝叡鐢紱
//!   鍘?`sql::script`锛屽洜涓庤剼鏈瘝娉曞櫒妯″潡 `script` 鍚屽悕鑰屾敼鍚嶏級
//! - `filter` 鈥?涓嬪彂婧愬簱鐨勭瓫閫夋敼鍐欙紙鍖呬竴灞傚瓙鏌ヨ + WHERE + ORDER BY 鎻愬埌澶栧眰锛?
//! - `bind` 鈥?鍙傛暟缁戝畾锛圖Beaver 寮?`:name` 鎵弿涓庡瓧闈㈡浛鎹級
//! - `script` 鈥?鑴氭湰璇█璇嶆硶楂樹寒锛圥ython / R / Rust / Markdown / JSON / Log锛?
//!   鑷?engine `script` 妯″潡闅忚縼锛屼骇鍑轰笌 SQL 鍚屾瀯鐨?`HighlightSpan`锛?

mod analysis;
mod bind;
mod builder;
mod engine;
mod expand;
mod explain;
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
pub use explain::explain_sql;
pub use filter::{
    PagedWindow, Rewrite, WINDOW_ALIAS, WINDOW_PREFIX, has_top_level_limit, rewrite_as_count,
    rewrite_as_window, rewrite_with_column_filter, rewrite_with_filter, rewrite_with_grouping,
    rewrite_with_order, rewrite_with_where, rewrite_with_where_order,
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
