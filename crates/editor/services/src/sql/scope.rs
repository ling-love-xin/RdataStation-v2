// 责任: 执行入口的「执行哪一段」定位（M6a-3-5-2）——主执行按「选区优先 → 光标所在语句」，
//       执行全部 / 脚本取整篇，批量执行取「整篇逐条」（各条单独提交）；切分是词法级的
//       （`rds_sql::split_statements`），不是按 `;` 硬切。
//
// 口径（照旧实现 `exec::target::resolve_target` / `all_target`，行为合同不另立）：
//   - 选区非空（`trim` 后）就只跑选区，哪怕光标在别处——用户的明确动作优先；
//   - 光标落在语句之间的空白 / 注释里时取**其后最近的一条**（在空行上按执行跑下面那条），
//     其后没有才回退到之前最近的一条；
//   - "全部"同样要求至少切出一条语句：空文档 / 只有注释时不该拿一段注释去 prepare，
//     那会得到与用户意图无关的错误。
//
// 边界：
//   - 纯函数，不碰窗口、不碰执行通道：识别"哪一段"与"怎么跑"是两件事（后者在 app 适配器）；
//   - 本层不决定落位（Replace / NewSet）——那是请求的属性，在 `ExecRequest::placement`；
//   - 脚本通道（`run.script`）与"执行全部"共用整篇文本：两者差在执行器（外部解释器 vs 连接），
//     不差在"取哪一段"；
//   - 批量执行（`statements`）只做"切成几条"，不决定怎么跑：逐条提交、失败不中断的语义
//     在网关与回执泵（`app::editor_gateway::Entry` / `app::editor_exec_pump`），本层仍是纯函数。

use std::ops::Range;

use rds_sql::split_statements;

/// 这次执行取的是哪一段（结果标签的来源文案 / 日志都读它）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunScope {
    /// 用户显式选中的一段
    Selection,
    /// 光标所在的那条语句
    Statement,
    /// 整篇
    All,
    /// 整篇按语句逐条（批量执行：一条一个结果集）
    Batch,
    /// 单元序列里的一格（分析模式：光标所在格整格）
    ///
    /// 格不是"语句"：切分按 `# %%` 分隔行（`editor_model::cell_scan`），不按词法；
    /// 两者口径不同，所以不能借用 `Statement`。
    Cell,
    /// 单元序列的全部可执行格（按文档顺序逐格）
    Cells,
}

impl RunScope {
    pub fn label(self) -> &'static str {
        match self {
            Self::Selection => "选区",
            Self::Statement => "当前语句",
            Self::All => "全部",
            Self::Batch => "批量",
            Self::Cell => "本格",
            Self::Cells => "全部格",
        }
    }
}

/// 一次执行要提交的文本与它的来源
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunTarget {
    pub scope: RunScope,
    /// 已去掉首尾空白（空串不会出现在这里：没有可执行内容一律 `None`）
    pub code: String,
}

/// 主执行（`Ctrl+Enter` / 工具栏「执行」）：选区优先，否则光标所在语句
///
/// 没有可执行内容（空文档 / 只有注释与空白）返回 `None`，调用方据此提示而不是提交。
pub fn target_at(text: &str, selection: Range<usize>, cursor: usize) -> Option<RunTarget> {
    let selected = slice(text, &selection);
    if let Some(code) = trimmed(selected) {
        return Some(RunTarget {
            scope: RunScope::Selection,
            code: code.to_string(),
        });
    }
    statement_at(text, cursor).map(|code| RunTarget {
        scope: RunScope::Statement,
        code,
    })
}

/// 只看光标所在语句（忽略选区）：显式「执行当前语句」用它
pub fn statement_only(text: &str, cursor: usize) -> Option<RunTarget> {
    statement_at(text, cursor).map(|code| RunTarget {
        scope: RunScope::Statement,
        code,
    })
}

/// 只跑选区：显式「执行选区」用它
///
/// 与 [`target_at`] 的差别只在**不回退**：选区为空（或只有空白）时返回 `None`，
/// 调用方据此提示"先选一段"——显式命令不该悄悄改成跑光标那句。
pub fn selection_only(text: &str, selection: Range<usize>) -> Option<RunTarget> {
    trimmed(slice(text, &selection)).map(|code| RunTarget {
        scope: RunScope::Selection,
        code: code.to_string(),
    })
}

/// 光标所在语句的字节区间（`None` = 切不出语句）
///
/// 口径与 [`statement_at`] 完全一致：落在语句内就取它；落在语句之间的空白 / 注释里取
/// **其后最近的一条**；其后没有才回退到之前最近的一条。执行段定位与语义提示共用这一份，
/// 免得"执行跑了 A、悬停说的是 B"。
pub fn statement_span(text: &str, cursor: usize) -> Option<Range<usize>> {
    let cursor = cursor.min(text.len());
    let spans = split_statements(text);
    let span = spans
        .iter()
        .find(|span| span.start <= cursor && cursor <= span.end)
        .or_else(|| spans.iter().find(|span| span.start >= cursor))
        .or_else(|| spans.last())?;
    Some(span.start..span.end)
}

/// 光标所在语句的原文（不带来源标签；`None` = 切不出语句）
pub fn statement_at(text: &str, cursor: usize) -> Option<String> {
    let span = statement_span(text, cursor)?;
    trimmed(&text[span]).map(str::to_string)
}

/// 光标所在语句的原文 + 光标在这段原文内的**字符**偏移（`cursor` 是整篇**字节**偏移）
///
/// 给"按光标分析当前语句"的静态分析用（血缘先吃这一口）：上游 `lineage_sql` 只吃单条语句，
/// 把整篇正文塞进去，脚本里第二句的 `SELECT` 就是语法错。
///
/// 偏移换算必须在这里收口：`split_statements` 是**字节**口径，光标来自内核也是字节，
/// 但 `identifier_at` 那类词法判断是**字符**口径——两边混用在中文 / emoji 注释上必错位。
/// 返回值已 `trim`，偏移按 trim 后的文本重算（落在尾部空白里的光标收敛到句末）。
pub fn statement_and_cursor(text: &str, cursor: usize) -> Option<(String, usize)> {
    let span = statement_span(text, cursor)?;
    let raw = slice(text, &span);
    let code = trimmed(raw)?;
    let lead = raw.len() - raw.trim_start().len();
    // 光标 → code 内字节（落在前导空白里就在 0，落在尾部空白里收敛到句末）
    let inside = cursor
        .max(span.start)
        .saturating_sub(span.start + lead)
        .min(code.len());
    let inside = floor_char_boundary(code, inside);
    Some((code.to_string(), code[..inside].chars().count()))
}

/// 执行全部 / 脚本：整篇（至少一条语句才算有内容）
pub fn all(text: &str) -> Option<RunTarget> {
    if split_statements(text).is_empty() {
        return None;
    }
    trimmed(text).map(|code| RunTarget {
        scope: RunScope::All,
        code: code.to_string(),
    })
}

/// 批量执行：整篇按词法切分成**逐条语句**（一条一个结果集，各自提交）
///
/// 与 [`all`] 的差别只在"切不切"：`all` 把整篇原样交给引擎（一次执行一段文本），
/// 批量执行要的正是"分开提交"——每条语句独立成败（P4 口径：逐条独立，失败不中断，
/// 与 DBeaver 的 Execute script 一致）。
///
/// 切分仍走 [`split_statements`]（不做第二次按 `;` 的硬切）；纯注释 / 空白不单独成条，
/// 但**前导注释会并进其后那条语句的 span**（切分器的既有行为）：注释是合法的 SQL 前缀，
/// 提交出去不改语义，也不该被拆成"另一条空语句"。只有空文档 / 只有注释时返回空 vec
/// （调用方据此拒绝并提示，而不是提交空串）。
pub fn statements(text: &str) -> Vec<RunTarget> {
    split_statements(text)
        .into_iter()
        .filter_map(|statement| {
            let range = statement.start..statement.end;
            trimmed(slice(text, &range)).map(str::to_string)
        })
        .map(|code| RunTarget {
            scope: RunScope::Batch,
            code,
        })
        .collect()
}

/// 按字节区间取原文（越界或落在多字节字符中间时向前收敛，不 panic）
fn slice<'a>(text: &'a str, range: &Range<usize>) -> &'a str {
    let start = floor_char_boundary(text, range.start);
    let end = floor_char_boundary(text, range.end).max(start);
    &text[start..end]
}

fn floor_char_boundary(text: &str, index: usize) -> usize {
    let mut index = index.min(text.len());
    while index > 0 && !text.is_char_boundary(index) {
        index -= 1;
    }
    index
}

fn trimmed(text: &str) -> Option<&str> {
    let trimmed = text.trim();
    (!trimmed.is_empty()).then_some(trimmed)
}
