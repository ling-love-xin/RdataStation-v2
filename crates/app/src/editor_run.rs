// 责任: 编辑器「执行入口」的纯逻辑（M6a-3-5-2 / M7-F-4a / M7-F-4-Explain）——`run.*` 七条 Host
//       命令各自取哪一段文本、落位给什么、执行计划该加什么前缀，以及提交结果该怎样对外表达；
//       提交本身与登记进回执泵由网关完成。
//
// 边界：
//   - 不碰执行通道、不碰适配器：这里只回答"要跑什么"，"能不能跑 / 怎么提交"在 `EditorAdapter`；
//   - 不碰结果区：登记宿主与排泵在命令出口（`editor_gateway` 的 `Entry::run_command`）；
//   - 七条命令的取段口径统一走 `editor_services::sql::scope`，本模块不另立切分规则。

use editor_model::cell_scan::{self, CellSpan};
use editor_model::ids::LangId;
use editor_model::lang::registry;
use editor_model::result::Placement;
use editor_services::sql::scope::{self, RunTarget};
use engine::sql::{SqlDialect, explain_sql};

use crate::editor_adapter::RunError;

/// `run.*` 七条 Host 命令的语义
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunCommand {
    /// 选区优先 → 光标所在语句（主执行）
    Execute,
    /// 只看光标所在语句，**忽略选区**（显式「执行当前语句」）
    ExecuteCurrent,
    /// 只跑选区，空选区就拒绝（显式「执行选区」）
    ExecuteSelection,
    /// 取段同主执行，结果落**新结果集**（显式「在新结果标签中执行」）
    ExecuteNewSet,
    /// 整篇按语句切开、逐条提交（每条各占一个结果集；失败不中断）
    ExecuteBatch,
    /// 整篇（连到连接上执行）
    ExecuteAll,
    /// 执行计划：取段同主执行，**下发前按绑定连接的方言加前缀**（见 [`explain_code`]）
    Explain,
    /// 整篇（交外部解释器执行，通道由会话绑定决定）
    Script,
}

impl RunCommand {
    pub fn parse(tag: &str) -> Option<Self> {
        match tag {
            "run.execute" => Some(Self::Execute),
            "run.execute-current" => Some(Self::ExecuteCurrent),
            "run.execute-selection" => Some(Self::ExecuteSelection),
            "run.execute-new-set" => Some(Self::ExecuteNewSet),
            "run.execute-batch" => Some(Self::ExecuteBatch),
            "run.execute-all" => Some(Self::ExecuteAll),
            "run.explain" => Some(Self::Explain),
            "run.script" => Some(Self::Script),
            _ => None,
        }
    }

    /// 发起边界的最终落位（刀 3b-2b-4，口径 A，对齐 DBeaver 重跑语义）。
    ///
    /// 普通运行（[`Self::Execute`] / [`Self::ExecuteCurrent`] / [`Self::ExecuteSelection`] /
    /// [`Self::ExecuteAll`]）默认 `Replace` 复用当前结果页（`SetId` 不变、内容 reset；
    /// 0 页空态时 store 在空槽列表上自建第一份）；仅当活动结果页被钉住时自动 `NewSet`，
    /// 避免覆盖用户刻意保留的那份结果。
    ///
    /// 显式 / 派生新页命令恒为 `NewSet`，不看钉住态：
    /// - [`Self::ExecuteNewSet`]：工具栏 / 右键「追加结果页」，用户明确要新页；
    /// - [`Self::Explain`]：执行计划要与上一条普通结果并排比对，覆盖反而难读；
    /// - [`Self::ExecuteBatch`]：整篇切句逐条提交，每条各占一个结果集（批通道内固定）；
    /// - [`Self::Script`]：外部解释器通道，保留独立结果。
    ///
    /// `active_pinned` 由网关经结果宿主读 `ResultStore` 活动份的钉住态；无结果宿主
    /// （headless 测试 / 首跑前面板尚未挂载 / 0 页空态）时传 `false`，按默认替换处理。
    pub fn resolve_placement(self, active_pinned: bool) -> Placement {
        match self {
            Self::ExecuteNewSet | Self::Explain | Self::ExecuteBatch | Self::Script => {
                Placement::NewSet
            }
            Self::Execute
            | Self::ExecuteCurrent
            | Self::ExecuteSelection
            | Self::ExecuteAll => {
                if active_pinned {
                    Placement::NewSet
                } else {
                    Placement::Replace
                }
            }
        }
    }

    pub fn tag(self) -> &'static str {
        match self {
            Self::Execute => "run.execute",
            Self::ExecuteCurrent => "run.execute-current",
            Self::ExecuteSelection => "run.execute-selection",
            Self::ExecuteNewSet => "run.execute-new-set",
            Self::ExecuteBatch => "run.execute-batch",
            Self::ExecuteAll => "run.execute-all",
            Self::Explain => "run.explain",
            Self::Script => "run.script",
        }
    }
}

/// 命令出口的落地结果（`Debug` 给 trace 用；测试拿它断言"到底提交了没有"）
#[derive(Debug, Clone, PartialEq)]
pub enum Ran {
    /// 已把请求交给执行通道；`notified` = 文档有结果区宿主且回执泵已装（结果会露面）
    Submitted {
        scope: scope::RunScope,
        notified: bool,
    },
    /// 没有可执行内容（空文档 / 只有注释）：提示，不提交
    Refused,
    /// 适配器拒绝（未绑定 / 只读 / 未连接 / 单元文档 …）
    Failed(RunError),
    /// 这份文档还没建模（视图未挂）
    NoDocument,
    /// 已转交给工作台的文档命令口（`doc.open` / `doc.save` / `doc.save-as` / `panel.close`）
    Delegated,
    /// 不是执行类命令、也没有文档命令口可转交（未装配 / 无人接）
    Unrouted,
}

/// 按命令取这一段：`Execute` / `ExecuteNewSet` / `Explain` 走选区优先 / 光标所在语句，
/// `ExecuteCurrent` 只看光标语句，`ExecuteSelection` 只吃选区，另两条取整篇
///
/// 素材由面板在按下那一刻取好（`HostCommand`）：`offsets` 是内核的**游标偏移表**
/// （每个 selection 一个游标，**不含锚点**），`selection` 才是真正的选区（字节 `[start, end)`）。
/// 判"选了哪一段"只认 `selection`；`offsets` 只用来定光标落点。
pub fn target_for(
    command: RunCommand,
    text: &str,
    offsets: &[usize],
    selection: Option<(usize, usize)>,
) -> Option<RunTarget> {
    let cursor = offsets.first().copied().unwrap_or(0);
    let selection = match selection {
        Some((start, end)) => start.min(end)..start.max(end),
        None => cursor..cursor,
    };
    match command {
        RunCommand::Execute | RunCommand::ExecuteNewSet | RunCommand::Explain => {
            scope::target_at(text, selection, cursor)
        }
        RunCommand::ExecuteCurrent => scope::statement_only(text, cursor),
        RunCommand::ExecuteSelection => scope::selection_only(text, selection),
        RunCommand::ExecuteAll | RunCommand::Script => scope::all(text),
        // 批量执行不是"取一段"：它要整篇切成的**多条**（`scope::statements`），
        // 由网关自己的批通道取（`Entry::start_batch`），这里不返回单一目标。
        RunCommand::ExecuteBatch => None,
    }
}

// ---------------------------------------------------------------- 分析模式（按格）
//
// 取格与取语句是两套切分：语句靠词法（`editor_services::sql::scope`），格靠 `# %%` 分隔行
// （`editor_model::cell_scan`，刀 17 落地）。用户 12-04 已裁定"整篇文本按 `# %%` 切分"，
// 所以这里**不**复用 `scope::*`，也不新写切分——只把 `cell_scan` 的两个函数接在一起。

/// 游标（字节偏移）落在第几格：`(格号, 这一格的区间)`
///
/// 游标来自 `HostCommand.offsets`（内核给的游标偏移表），与 `target_for` 同源；
/// 分隔行算它**下面**那一格（在 `# %%` 行按"运行本格"跑的是下面那格，与 VSCode 一致）。
pub fn cell_at(text: &str, cursor: usize) -> Option<(usize, CellSpan)> {
    let spans = cell_scan::scan(text);
    let index = cell_scan::index_at(&spans, cursor)?;
    spans.get(index).cloned().map(|span| (index, span))
}

/// 格语言提示 → 语言档（全仓唯一的翻译点）
///
/// `hint` 是分隔行 `# %% [python]` 括号里的小写原文（`cell_scan` 已统一小写）；
/// 没有提示就跟文档语言走（分析模式的文档语言就是"默认内核语言"）。
///
/// 只收用户在笔记本里真会写的别名（`py` / `md` / `jl` 这类）；认不出的提示返回 `None`，
/// 由调用方明确拒绝并报出提示原文——**不猜**一个语言去跑。`markdown` 等说明格也在这里
/// 归到 `MARKDOWN`，由"能不能执行"那一步统一拒（理由写成"说明格"比"认不出"更准）。
pub fn cell_lang(hint: Option<&str>, doc_lang: LangId) -> Option<LangId> {
    let Some(hint) = hint else {
        return Some(doc_lang);
    };
    match hint {
        "sql" => Some(registry::SQL),
        "python" | "py" | "ipython" => Some(registry::PYTHON),
        "r" => Some(LangId::new("r")),
        "julia" | "jl" => Some(LangId::new("julia")),
        "markdown" | "md" => Some(registry::MARKDOWN),
        _ => None,
    }
}

/// 「全部运行」的格清单：按 `# %%` 切格，**只留跑得了的格**
///
/// 判据与提交侧同一套（[`cell_lang`] + 适配器 `cell_target`）：认不出的语言提示、说明格
/// （`markdown`）、空格子都不进清单——排程器把这些交出去只会换回一串「被拒」，而"全部运行"
/// 里有一格不可跑不代表后面的也不跑，正确做法是压根不排它（Jupyter 的 markdown 格就不是
/// 执行单位）。
///
/// 返回 `(格号, 语言)`，格号是 `cell_scan` 的**原序**：提交时按格号回切同一份文本，不重新
/// 编号（重编号会让卡片上的格号与正文里的第几格对不上）。
pub fn executable_cells(text: &str, doc_lang: LangId) -> Vec<(usize, LangId)> {
    cell_scan::scan(text)
        .iter()
        .enumerate()
        // 空格子不排：适配器会以 `CellEmpty` 拒掉，排进去只是让"全部运行"在第 1 格就停
        .filter(|(_, span)| !text[span.body.clone()].trim().is_empty())
        .filter_map(|(index, span)| {
            cell_lang(span.lang.as_deref(), doc_lang).map(|lang| (index, lang))
        })
        // 说明格与"不是执行语言的档"在这里统一滤掉（`sql` 走连接，其余要真内核）
        .filter(|(_, lang)| {
            *lang == registry::SQL || editor_services::kernel::kernel_language_of(*lang).is_some()
        })
        .collect()
}

/// 排程器里的格标识（`cell-3`）
///
/// 与执行句柄 `cell-3-17` 同一个前缀但不是同一样东西：句柄带提交序号（一次执行一个），
/// 标识只说"第几格"（排程器问的是格，不是某一次提交）。
pub fn cell_run_id(index: usize) -> String {
    format!("cell-{index}")
}

/// 反解 [`cell_run_id`]（`None` = 不是本层造的标识）
pub fn cell_run_index(id: &str) -> Option<usize> {
    id.strip_prefix("cell-")?.parse().ok()
}

// ---------------------------------------------------------------- 执行计划（EXPLAIN）
//
// 口径来源：四家方言的 EXPLAIN 语法各自不同，**前缀是方言的函数**，别拿一条 SQL 通吃：
//   - PostgreSQL / DuckDB：`EXPLAIN <stmt>`（可选 ANALYZE，本刀不下发——那会真跑一遍）
//   - MySQL：`EXPLAIN <stmt>`（8.0 亦有 `EXPLAIN ANALYZE`，同上不选）
//   - SQLite：`EXPLAIN QUERY PLAN <stmt>`（裸 `EXPLAIN` 返回的是 VDBE 字节码而非查询计划）
//
// 本刀**不含** MSSQL / Oracle：MSSQL 要 `SET SHOWPLAN_ALL ON` + 语句 + `SET SHOWPLAN_ALL OFF`
// 三条下发（SHOWPLAN 是会话级开关，单条拼前缀会得到语法错误），Oracle 要 `EXPLAIN PLAN FOR`
// 再读 `PLAN_TABLE`；两者都超出"前缀 + 语句"的形态，另起一刀连同专用计划面板一起做。
// 所以这两个方言返回 `None` —— 网关据此明确拒绝并说明原因，而不是硬拼一条必然报错的 SQL。

/// 把取好的一段语句包成执行计划语句（`None` = 方言不可得或该方言不支持）
///
/// 前缀与「哪些方言能靠前缀表达」的口径**不在本模块**：统一走 `rds_sql::explain_sql`
/// （`crates/sql/src/explain.rs`）——那里有 SQLite 的 `EXPLAIN QUERY PLAN`，也有
/// MSSQL（`SET SHOWPLAN_ALL`）/ Oracle（`EXPLAIN PLAN FOR` + 查视图）这类"多步、不是前缀"
/// 的明确拒绝，并顺带裁掉尾部多余分号（`EXPLAIN SELECT 1;;` 是语法错误）。
///
/// 本模块只回答一件事：`Ports.connection.dialect(conn)` 给的方言名（`postgres` / `mysql` /
/// `sqlite` / `duckdb` …）怎么变成枚举——这一步同样归 `SqlDialect::from_name`，不在这里再写
/// 一份 match。
pub fn explain_code(dialect: Option<&str>, code: &str) -> Option<String> {
    explain_sql(SqlDialect::from_name(dialect?)?, code)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SQL: &str = "SELECT 1;\nSELECT 2 FROM t;";

    #[test]
    fn explain_code_wraps_the_four_dialects() {
        let code = "SELECT 1";
        assert_eq!(
            explain_code(Some("postgres"), code).as_deref(),
            Some("EXPLAIN SELECT 1")
        );
        assert_eq!(
            explain_code(Some("mysql"), code).as_deref(),
            Some("EXPLAIN SELECT 1")
        );
        assert_eq!(
            explain_code(Some("duckdb"), code).as_deref(),
            Some("EXPLAIN SELECT 1")
        );
        // SQLite 的裸 EXPLAIN 吐的是 VDBE 字节码，只有 QUERY PLAN 才是计划
        assert_eq!(
            explain_code(Some("sqlite"), code).as_deref(),
            Some("EXPLAIN QUERY PLAN SELECT 1")
        );
    }

    #[test]
    fn explain_code_refuses_dialects_out_of_scope() {
        let code = "SELECT 1";
        for dialect in [
            Some("mssql"),
            Some("oracle"),
            Some("ansi"),
            Some(""),
            Some("PostgreSQL"),
            None,
        ] {
            assert_eq!(
                explain_code(dialect, code),
                None,
                "{dialect:?} 必须明确拒绝（多步或认不出），不能硬拼前缀"
            );
        }
    }

    #[test]
    fn trailing_semicolons_are_trimmed_before_the_prefix() {
        // `EXPLAIN SELECT 1;;` 的第二个分号会变成空语句 → 语法错误，必须裁掉
        assert_eq!(
            explain_code(Some("mysql"), "SELECT 1;").as_deref(),
            Some("EXPLAIN SELECT 1")
        );
        assert_eq!(
            explain_code(Some("mysql"), "SELECT 1;;").as_deref(),
            Some("EXPLAIN SELECT 1")
        );
    }

    #[test]
    fn explain_tags_round_trip() {
        assert_eq!(RunCommand::parse("run.explain"), Some(RunCommand::Explain));
        assert_eq!(RunCommand::Explain.tag(), "run.explain");
        // EXPLAIN 是派生新页命令，无论活动页是否钉住都新开（与普通运行的替换默认不同）。
        assert_eq!(
            RunCommand::Explain.resolve_placement(false),
            Placement::NewSet
        );
        assert_eq!(
            RunCommand::Explain.resolve_placement(true),
            Placement::NewSet
        );
    }

    #[test]
    fn run_placement_follows_replace_default_and_pin_or_explicit_new_set() {
        // 普通运行：未钉住替换当前页；活动页钉住时重跑自动新开，保护保留结果。
        for command in [
            RunCommand::Execute,
            RunCommand::ExecuteCurrent,
            RunCommand::ExecuteSelection,
            RunCommand::ExecuteAll,
        ] {
            assert_eq!(
                command.resolve_placement(false),
                Placement::Replace,
                "{command:?} 未钉住时默认替换"
            );
            assert_eq!(
                command.resolve_placement(true),
                Placement::NewSet,
                "{command:?} 钉住时新开"
            );
        }
        // 显式追加 / 计划 / 批处理 / 脚本：恒新开，不看钉住态。
        for command in [
            RunCommand::ExecuteNewSet,
            RunCommand::Explain,
            RunCommand::ExecuteBatch,
            RunCommand::Script,
        ] {
            assert_eq!(
                command.resolve_placement(false),
                Placement::NewSet,
                "{command:?} 固定新页"
            );
            assert_eq!(
                command.resolve_placement(true),
                Placement::NewSet,
                "{command:?} 钉住不改变固定新页"
            );
        }
    }

    #[test]
    fn explain_takes_the_same_segment_as_execute() {
        // 光标落在第二条语句上：与主执行取到同一段
        let cursor = SQL.find("SELECT 2").unwrap();
        let execute = target_for(RunCommand::Execute, SQL, &[cursor], None).unwrap();
        let explain = target_for(RunCommand::Explain, SQL, &[cursor], None).unwrap();
        assert_eq!(execute.scope, explain.scope);
        assert_eq!(execute.code, explain.code);
        assert!(explain.code.contains("SELECT 2"));
    }

    #[test]
    fn explain_prefers_the_selection_like_execute() {
        let start = SQL.find("SELECT 2").unwrap();
        let end = start + "SELECT 2 FROM t".len();
        let target = target_for(RunCommand::Explain, SQL, &[0], Some((start, end))).unwrap();
        assert_eq!(target.scope, scope::RunScope::Selection);
        assert_eq!(target.code, "SELECT 2 FROM t");
    }

    // ---- 分析模式：取格 ----------------------------------------------------------------

    const NOTE: &str = "# %% [sql] 取数\nSELECT 1;\n# %% [python]\nprint(2)\n";

    #[test]
    fn cell_at_takes_the_cell_under_the_cursor() {
        let sql_cursor = NOTE.find("SELECT 1").unwrap();
        let (index, span) = cell_at(NOTE, sql_cursor).expect("落在第一格");
        assert_eq!(index, 0);
        assert_eq!(span.lang.as_deref(), Some("sql"));
        assert_eq!(&NOTE[span.body.clone()], "SELECT 1;\n");

        let py_cursor = NOTE.find("print(2)").unwrap();
        let (index, span) = cell_at(NOTE, py_cursor).expect("落在第二格");
        assert_eq!(index, 1);
        assert_eq!(&NOTE[span.body.clone()], "print(2)\n");
    }

    #[test]
    fn cell_at_treats_a_marker_line_as_the_cell_below_it() {
        let marker = NOTE.find("# %% [python]").unwrap();
        let (index, _) = cell_at(NOTE, marker).expect("分隔行算下面那格");
        assert_eq!(
            index, 1,
            "在 `# %%` 行按运行，跑的是下面那格（VSCode 同口径）"
        );
        assert_eq!(cell_at(NOTE, NOTE.len()).map(|(index, _)| index), Some(1));
    }

    #[test]
    fn cell_at_is_none_for_an_empty_note() {
        assert_eq!(cell_at("", 0), None);
        assert_eq!(cell_at("   \n\n", 3), None, "只有空白不产格");
    }

    #[test]
    fn cell_lang_translates_hints_and_falls_back_to_the_document_language() {
        assert_eq!(
            cell_lang(Some("sql"), registry::PYTHON),
            Some(registry::SQL)
        );
        assert_eq!(cell_lang(Some("py"), registry::SQL), Some(registry::PYTHON));
        assert_eq!(
            cell_lang(Some("jl"), registry::SQL).map(LangId::as_str),
            Some("julia")
        );
        assert_eq!(
            cell_lang(None, registry::PYTHON),
            Some(registry::PYTHON),
            "没有提示跟文档语言"
        );
        assert_eq!(
            cell_lang(Some("markdown"), registry::PYTHON),
            Some(registry::MARKDOWN),
            "说明格归 MARKDOWN，由「不是可执行语言」那一步统一拒"
        );
        assert_eq!(
            cell_lang(Some("bash"), registry::PYTHON),
            None,
            "认不出的提示必须拒绝"
        );
    }

    /// 「全部运行」的清单只留跑得了的格，且格号必须是**原序**（重编号会让卡片对错格）
    #[test]
    fn executable_cells_keep_the_original_indices_and_drop_the_unrunnable() {
        let note = "\
# %% 第一格
print(1)
# %% [markdown] 说明
这里不是代码
# %% 空格

# %% [python]
print(2)
";
        let cells = executable_cells(note, registry::PYTHON);
        assert_eq!(
            cells.iter().map(|(index, _)| *index).collect::<Vec<_>>(),
            vec![0, 3],
            "说明格与空格不排；留下来的格号是原序（第 4 格仍是 3）"
        );
        assert_eq!(cells[0].1, registry::PYTHON);
    }

    /// SQL 格不算"内核语言"，但它可执行——判据是"有连接就交给连接"，不能把 SQL 一起滤掉
    #[test]
    fn executable_cells_keep_sql_cells() {
        let note = "# %%\nselect 1;\n# %%\nselect 2;\n";
        let cells = executable_cells(note, registry::SQL);
        assert_eq!(cells.len(), 2);
        assert!(cells.iter().all(|(_, lang)| *lang == registry::SQL));
    }

    /// 文档语言不是执行语言（例如纯文本笔记）：整份没有可执行的格
    #[test]
    fn executable_cells_is_empty_for_a_note_of_prose() {
        assert!(executable_cells("# %%\n一句话\n", registry::MARKDOWN).is_empty());
    }

    #[test]
    fn cell_run_ids_round_trip() {
        assert_eq!(cell_run_id(12), "cell-12");
        assert_eq!(cell_run_index("cell-12"), Some(12));
        assert_eq!(
            cell_run_index("cell-12-3"),
            None,
            "带序号的是执行句柄，不是排程标识"
        );
        assert_eq!(cell_run_index("run-7"), None);
    }
}
