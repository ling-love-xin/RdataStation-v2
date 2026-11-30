// 责任: 编辑器「执行入口」的纯逻辑（M6a-3-5-2 / M7-F-4a / M7-F-4-Explain）——`run.*` 七条 Host
//       命令各自取哪一段文本、落位给什么、执行计划该加什么前缀，以及提交结果该怎样对外表达；
//       提交本身与登记进回执泵由网关完成。
//
// 边界：
//   - 不碰执行通道、不碰适配器：这里只回答"要跑什么"，"能不能跑 / 怎么提交"在 `EditorAdapter`；
//   - 不碰结果区：登记宿主与排泵在命令出口（`editor_gateway` 的 `Entry::run_command`）；
//   - 七条命令的取段口径统一走 `editor_services::sql::scope`，本模块不另立切分规则。

use editor_model::result::Placement;
use editor_services::sql::scope::{self, RunTarget};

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
            "run.execute-all" => Some(Self::ExecuteAll),
            "run.explain" => Some(Self::Explain),
            "run.script" => Some(Self::Script),
            _ => None,
        }
    }

    /// 这份结论落进结果区的哪一档
    ///
    /// 执行类命令一律 `NewSet`：每次执行看的是新结果（旧实现 2026-10-27 口径），
    /// 不覆盖上一条的历史——用户要比对两条 SQL 才看得见差别。
    ///
    /// 注意 `ExecuteNewSet` 在这里**不是多余的**：它是工具栏目录里的独立一项
    /// （`ToolbarItemId::ExecNewSet`），取段口径与主执行一致；本仓执行类已固定新结果集，
    /// 所以两项行为相同——差别要等到主执行改回「覆盖当前结果」才出现，那是另一个决定。
    ///
    /// `Explain` 同样落新结果集：「执行计划」摆出来是给人看估算值（代价 / 行数 / 访问路径），
    /// 与上一条普通结果并排比对才有用，覆盖掉它反而更难读。
    pub fn placement(self) -> Placement {
        match self {
            Self::Execute
            | Self::ExecuteCurrent
            | Self::ExecuteSelection
            | Self::ExecuteNewSet
            | Self::ExecuteAll
            | Self::Explain
            | Self::Script => Placement::NewSet,
        }
    }

    pub fn tag(self) -> &'static str {
        match self {
            Self::Execute => "run.execute",
            Self::ExecuteCurrent => "run.execute-current",
            Self::ExecuteSelection => "run.execute-selection",
            Self::ExecuteNewSet => "run.execute-new-set",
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
    Submitted { scope: scope::RunScope, notified: bool },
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
    }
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

/// 方言 → EXPLAIN 前缀（`None` = 本刀不支持这个方言）
///
/// `dialect` 取 `Ports.connection.dialect(conn)` 的口径：`postgres` / `mysql` / `sqlite` /
/// `duckdb`（另有可能出现 `mssql` / `oracle` / `ansi`，一律 `None`）。
pub fn explain_prefix(dialect: &str) -> Option<&'static str> {
    match dialect {
        "postgres" | "mysql" | "duckdb" => Some("EXPLAIN "),
        "sqlite" => Some("EXPLAIN QUERY PLAN "),
        _ => None,
    }
}

/// 把取好的一段语句包成执行计划语句（`None` = 方言不可得或不支持）
///
/// 前缀直接粘在 `code` 前：`code` 已由 `scope` 去掉首尾空白，不会出现 `EXPLAIN  SELECT`
/// 这种多空格；语句本身的换行保持原样（网关按整段提交，不做二次切分）。
pub fn explain_code(dialect: Option<&str>, code: &str) -> Option<String> {
    let prefix = explain_prefix(dialect?)?;
    Some(format!("{prefix}{code}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SQL: &str = "SELECT 1;\nSELECT 2 FROM t;";

    #[test]
    fn explain_prefix_covers_the_four_dialects() {
        assert_eq!(explain_prefix("postgres"), Some("EXPLAIN "));
        assert_eq!(explain_prefix("mysql"), Some("EXPLAIN "));
        assert_eq!(explain_prefix("duckdb"), Some("EXPLAIN "));
        // SQLite 的裸 EXPLAIN 吐的是 VDBE 字节码，只有 QUERY PLAN 才是计划
        assert_eq!(explain_prefix("sqlite"), Some("EXPLAIN QUERY PLAN "));
    }

    #[test]
    fn explain_prefix_refuses_dialects_out_of_scope() {
        for dialect in ["mssql", "oracle", "ansi", "", "PostgreSQL"] {
            assert_eq!(
                explain_prefix(dialect),
                None,
                "{dialect} 不在本刀范围内，必须明确拒绝而不是硬拼前缀"
            );
        }
    }

    #[test]
    fn explain_code_needs_a_known_dialect() {
        let code = "SELECT 1";
        assert_eq!(
            explain_code(Some("mysql"), code).as_deref(),
            Some("EXPLAIN SELECT 1")
        );
        assert_eq!(
            explain_code(Some("sqlite"), code).as_deref(),
            Some("EXPLAIN QUERY PLAN SELECT 1")
        );
        assert_eq!(explain_code(Some("mssql"), code), None);
        // 方言不可得（未绑定连接 / 认不出）与不支持同样拒绝
        assert_eq!(explain_code(None, code), None);
    }

    #[test]
    fn explain_tags_round_trip() {
        assert_eq!(RunCommand::parse("run.explain"), Some(RunCommand::Explain));
        assert_eq!(RunCommand::Explain.tag(), "run.explain");
        assert_eq!(RunCommand::Explain.placement(), Placement::NewSet);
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
}
