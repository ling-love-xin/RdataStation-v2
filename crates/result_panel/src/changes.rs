//! 结果集单元格变更集（T2a-3）：脏单元格的收集、撤销与批量提交的 UPDATE 生成
//!
//! M7-2 起同一模块也出**新增行 / 删除行**的提交文本（[`commit_inserts_rows`] /
//! [`commit_deletes_rows`]）——三类语句共用一套标识符引用与字面量规则，避免写回文本
//! 在「改一格」与「加一行」两处各长一套引号逻辑。
//!
//! 变更集是面板持有的**唯一权威**：网格只画（`grid` 的脏格标记由它投影），
//! 批量提交只从这里取数，回执只改这里的状态。
//!
//! 与 `export::encode_updates`（导出档，整行快照 SET 全部非键列）不同：
//! 提交只 `SET` **变更过的列**——用户改了一格，不该把整行重写成结果里的样子
//! （那是导出语义，写回语义是"只改你改的那一格"，与 DBeaver 一致）。

use std::collections::{BTreeMap, BTreeSet};

use cell::{BoundStatement, CellValue};

use crate::export::{RowKey, cell_literal, is_null_cell, quote_ident};
use crate::rowset::LocalRow;
use crate::store::ColumnType;

/// 绑定的**方言口径**（K8b）：决定占位符要不要带 cast
///
/// 为什么只有 PG 需要：PG 的 prepared 参数是强类型的，把文本绑到 `numeric` / `date` /
/// `timestamp` 列会被服务端按类型不符拒掉（实测 `error serializing parameter`）。
/// 模板里写成 `?::text::<声明类型>` 后参数以 text 落地、再由服务端按目标类型解析。
/// MySQL / SQLite / DuckDB 实测可直接绑文本，不加 cast（加了反而可能撞方言语法）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum CastStyle {
    /// 不加 cast：占位符就是 `?`
    #[default]
    None,
    /// PG：`?::text::<声明类型>`（声明类型缺 / 不像类型名时不加，退回 `?`）
    PgText,
}

/// 写回语句里**标识符**的引用口径（K8d）
///
/// 为什么要按方言分开：MySQL 默认不把双引号当标识符引号（除非 `ANSI_QUOTES`），
/// 双引号在那里是**字符串字面量**——`SET "order" = ?` 直接是语法错；反过来 MySQL 的
/// 反引号在 PG / SQLite / DuckDB 上又不是标识符引号。旧实现只有"简单名裸写、其余双引号"
/// 一套，落在 MySQL 上就有两类真实失败：
///
/// 1. 保留字列名（`order` / `select` / `key`）被当简单名裸写 → `SET order = ?` 语法错；
/// 2. 含空格 / 大小写以外的怪字符列名走双引号 → MySQL 把它当字符串。
///
/// 执行模板因此**一律加引号**（对齐 DBeaver 的 `quoteIdentifier`：写回 SQL 是给驱动执行的
/// 真值，不看可读性）。人读文本（`CommitUpdates::sql` 等）仍走 [`quote_ident`] 的轻量口径。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum QuoteStyle {
    /// PG / SQLite / DuckDB / 未知方言：`"列"`（内部 `"` 双写）
    #[default]
    Double,
    /// MySQL：`` `列` ``（内部反引号双写）
    Backtick,
}

impl QuoteStyle {
    /// 按本方言引用一个标识符（**总是**加引号，内部引号字符双写）
    pub fn quote(self, name: &str) -> String {
        match self {
            QuoteStyle::Double => format!("\"{}\"", name.replace('"', "\"\"")),
            QuoteStyle::Backtick => format!("`{}`", name.replace('`', "``")),
        }
    }
}

/// 绑定语句所需的**列级**信息（K8b）
///
/// 为什么按列给：cast 要用**这一列**的声明类型（`numeric(12,3)` / `timestamp`），而写回
/// 语句里改哪几列是变更集决定的——只有生成器知道"这个 `?` 对应哪一列"。
#[derive(Debug, Clone, Copy)]
pub struct BindColumns<'a> {
    /// 与结果集 `columns` 同序的列类型（`None` = 驱动没报这一列的类型）
    pub types: &'a [Option<ColumnType>],
    /// 占位符要不要带 cast
    pub style: CastStyle,
    /// 执行模板里标识符的引用口径（K8d）
    pub quote: QuoteStyle,
}

impl<'a> BindColumns<'a> {
    /// 「不加 cast」的缺省口径（非 PG 连接 / 不知道方言时）
    pub fn plain() -> Self {
        BindColumns {
            types: &[],
            style: CastStyle::None,
            quote: QuoteStyle::Double,
        }
    }

    /// 带上列类型与方言口径
    pub fn with_types(types: &'a [Option<ColumnType>], style: CastStyle) -> Self {
        BindColumns {
            types,
            style,
            quote: QuoteStyle::Double,
        }
    }

    /// 换标识符引用口径（K8d：MySQL 传 [`QuoteStyle::Backtick`]）
    pub fn with_quote(mut self, quote: QuoteStyle) -> Self {
        self.quote = quote;
        self
    }

    /// 这一列的占位符：`?`，或 PG 档的 `?::text::<声明类型>`
    fn placeholder(&self, column: usize) -> String {
        let declared = match self.style {
            CastStyle::None => return "?".to_string(),
            CastStyle::PgText => self
                .types
                .get(column)
                .and_then(|entry| entry.as_ref())
                .map(|entry| entry.name.trim()),
        };
        match declared.filter(|name| is_plain_type_name(name)) {
            Some(name) => format!("?::text::{name}"),
            // 类型名不像个类型名（含引号 / 特殊字符）就不加 cast：宁可让服务端按原样
            // 报类型错，也不拼一段可能被解释成别的东西的 SQL
            None => "?".to_string(),
        }
    }
}

/// 类型名能不能直接跟在 `::` 后面（只放行"字母/数字/下划线/空格/括号/逗号"这种形状）
fn is_plain_type_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .next()
            .is_some_and(|ch| ch.is_ascii_alphabetic() || ch == '_')
        && name
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | ' ' | '(' | ')' | ','))
}

/// 一格 → （展示字面量, 模板占位符, 绑定值）
///
/// 展示字面量仍走 [`cell_literal`]（导出档与历史回显共用同一套规则，见 `export` 模块），
/// 绑定值则一律按文本 / NULL 走 —— **不再按"像不像数字 / 像不像布尔"猜类型**，那正是旧路径
/// 三处失真的来源（字符串 `"true"`、`"123"` 与 MySQL 的 `\`）。
fn bound_cell(
    text: Option<&str>,
    is_null: bool,
    column: usize,
    bind: &BindColumns<'_>,
) -> (String, String, CellValue) {
    let placeholder = bind.placeholder(column);
    if is_null {
        return ("NULL".to_string(), placeholder, CellValue::Null);
    }
    (
        cell_literal(text, false),
        placeholder,
        CellValue::Text(text.unwrap_or_default().to_string()),
    )
}

/// 一个单元格的变更
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CellChange {
    /// 数据行号（`ResultEntry.rows` 的下标，不是视图行号——排序/筛选后的视图行要先还原）
    pub row: usize,
    /// 数据列下标（0 = 第一数据列；不含行号槽）
    pub column: usize,
    /// 原值（进入编辑那一刻的展示文本；撤销 / 冲突提示用）
    pub original: String,
    /// 改后的值
    pub edited: String,
    /// 【N1】改后的值是不是**真 NULL**（写回 SQL 的 `SET` 字面量读这个，不再按文本猜）
    ///
    /// 现状：`pending()` 按历史口径派生（输入文本 `NULL` = 置空意图）。N2 会把「字面文本」
    /// 与「置空」拆成两个入口（右键「置为 NULL」走 [`Self::pending_null`]），届时文本
    /// `NULL` 不再自动解释成 NULL。
    pub edited_null: bool,
    /// 状态（Pending → Committed / Conflict）
    pub status: CellChangeStatus,
}

/// 变更状态
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CellChangeStatus {
    /// 待提交（用户已改、还没批量提交）
    Pending,
    /// 已提交成功（回执后本地面应用，从"待提交"集合里消失）
    Committed,
    /// 提交冲突（影响行数 0：源库里的这一行已被别人改过）
    Conflict,
    /// 【K9b】已写回成功，但随后的**重读失败**——这一格显示的值可能已经不是库里的真值。
    ///
    /// 与 [`Self::Conflict`] 的区别：冲突是「没写进去，源库里的值被改过」；
    /// 过期是「写进去了，但没能读回来核对」。两者的处置也不同：冲突要用户决定，
    /// 过期只要手动重跑一次就能消掉。
    Stale,
}

impl CellChange {
    /// 新建一条待提交变更（原值/新值都不为空——空原值也该能改）
    ///
    /// 【N2】语义拆成两路：
    /// - **空输入 = 置空意图**（`edited_null = true`，写回 SQL 即 `col = NULL`）——
    ///   保住「清掉这一格」的键盘路径（选中内容 → Delete → Enter）；
    /// - **其余文本按字面**（含 `NULL` → 字符串 `'NULL'`）。
    ///
    /// 为什么要拆：旧口径把文本 `NULL` 当置空，于是文本列**永远写不进**字面 `'NULL'`；
    /// 两件事（"写一个叫 NULL 的字符串" / "把这一格置为空"）不能共用一条判据。
    /// 显式置空入口见 [`Self::pending_null`]（右键「置为 NULL」）。
    pub fn pending(
        row: usize,
        column: usize,
        original: impl Into<String>,
        edited: impl Into<String>,
    ) -> Self {
        let edited = edited.into();
        let (edited, edited_null) = if edited.is_empty() {
            (shared::nulls::NULL_TEXT.to_string(), true)
        } else {
            (edited, false)
        };
        Self {
            row,
            column,
            original: original.into(),
            edited,
            edited_null,
            status: CellChangeStatus::Pending,
        }
    }

    /// 【N1】新建一条「把这一格置为真 NULL」的待提交变更
    ///
    /// 与 [`Self::pending`] 的区别只在一处：`edited_null` 恒真，写回 SQL 即 `col = NULL`，
    /// 不再依赖「编辑文本恰好是 NULL 这个词」。N2 的右键入口会用它。
    pub fn pending_null(row: usize, column: usize, original: impl Into<String>) -> Self {
        Self {
            row,
            column,
            original: original.into(),
            edited: shared::nulls::NULL_TEXT.to_string(),
            edited_null: true,
            status: CellChangeStatus::Pending,
        }
    }

    /// 编辑值有没有真的变（变了才入变更集；原值 == 新值是无效变更）
    pub fn is_dirty(&self) -> bool {
        self.original != self.edited
    }
}

/// 一份结果集的变更集合（同一份结果集一份；随结果集切换清空）
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChangeSet {
    cells: Vec<CellChange>,
}

impl ChangeSet {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        self.cells.is_empty()
    }

    /// 待提交（Pending）的条数——工具栏「提交 N 处」的数字
    pub fn pending_count(&self) -> usize {
        self.cells
            .iter()
            .filter(|change| change.status == CellChangeStatus::Pending)
            .count()
    }

    /// 插入 / 更新一个变更（同一格重复编辑只留最新一条）；返回是否新增
    pub fn upsert(&mut self, change: CellChange) -> bool {
        let is_new = !self
            .cells
            .iter()
            .any(|existing| existing.row == change.row && existing.column == change.column);
        self.remove(change.row, change.column);
        self.cells.push(change);
        is_new
    }

    /// 某格当前在集合里的那一条（`None` = 这格没改过）
    ///
    /// 【第 55 批】「从上一行 / 下一行复制」要判断「这一格现在显示的是什么」再决定
    /// 要不要写：集合里有这条时展示值是 `edited`，否则是库里原值。同一格只留最新一条，
    /// 所以最多命中一项。
    pub fn peek(&self, row: usize, column: usize) -> Option<&CellChange> {
        self.cells
            .iter()
            .find(|change| change.row == row && change.column == column)
    }

    /// 移除一格（撤销未提交的编辑）；返回是否真的移除了
    pub fn remove(&mut self, row: usize, column: usize) -> bool {
        let before = self.cells.len();
        self.cells
            .retain(|change| !(change.row == row && change.column == column));
        self.cells.len() != before
    }

    /// 清除已提交的（提交回执后调用：Committed 已落库，Conflict 保留给用户看）
    ///
    /// **不清 [`CellChangeStatus::Stale`]**：过期说的是「写进去了但没读回来核对」，
    /// 证据还在，清掉就等于假装核对过了。
    pub fn clear_committed(&mut self) {
        self.cells
            .retain(|change| change.status != CellChangeStatus::Committed);
    }

    /// 【T2a-7】丢弃全部**待提交**变更（回滚：用户放弃未落库的编辑）
    ///
    /// 与 [`Self::clear_committed`] 互补：Committed 已落库不可回滚（保留成事实），
    /// Conflict 是源库旧值被改过的证据（保留给用户看），只清 Pending。
    pub fn discard_pending(&mut self) {
        self.cells
            .retain(|change| change.status != CellChangeStatus::Pending);
    }

    /// 全部待提交变更（提交时取数）
    pub fn pending(&self) -> Vec<&CellChange> {
        self.cells
            .iter()
            .filter(|change| change.status == CellChangeStatus::Pending)
            .collect()
    }

    /// 【所有权 C4】编辑 overlay 投影：**所有状态**的变更（Pending / Committed / Conflict / Stale）
    /// 各自的「改后的值」，交给网格按"overlay 优先、否则基座"显示。
    ///
    /// 为什么包含 Committed：提交成功只代表库里写进去了，本仓的基座（`ResultEntry.rows`）
    /// 不动、等重查刷新——不把已提交的值继续摆在 overlay 上，格子会在提交瞬间"弹回旧值"。
    /// 为什么包含 Stale：写回是成功的（库里的值确实被改成了这个），只是没读回来核对；
    /// 撤掉 overlay 就等于把用户写成功的值换成一份没核实的旧读数。
    /// `None` = 这一格被置为真 NULL（`edited_null`），显示走 null 占位，不是字面 `NULL`。
    pub fn overlay(&self) -> Vec<(usize, usize, Option<CellValue>)> {
        self.cells
            .iter()
            .map(|change| {
                let value = if change.edited_null {
                    None
                } else {
                    Some(CellValue::Text(change.edited.clone()))
                };
                (change.row, change.column, value)
            })
            .collect()
    }

    /// 待提交变更按行分组（每行一个 UPDATE 的前提；BTreeMap 保证行序）
    pub fn pending_by_row(&self) -> BTreeMap<usize, Vec<&CellChange>> {
        let mut by_row: BTreeMap<usize, Vec<&CellChange>> = BTreeMap::new();
        for change in self.pending() {
            by_row.entry(change.row).or_default().push(change);
        }
        by_row
    }

    /// 把一行提交成功的变更标为 Committed（本地应用后由面板调用）
    pub fn mark_committed(&mut self, row: usize, column: usize) {
        if let Some(change) = self
            .cells
            .iter_mut()
            .find(|change| change.row == row && change.column == column)
        {
            change.status = CellChangeStatus::Committed;
        }
    }

    /// 把一行提交冲突的变更标为 Conflict（回执带冲突时由面板调用）
    pub fn mark_conflict(&mut self, row: usize, column: usize) {
        if let Some(change) = self
            .cells
            .iter_mut()
            .find(|change| change.row == row && change.column == column)
        {
            change.status = CellChangeStatus::Conflict;
        }
    }

    /// 有冲突变更吗（结果工具栏据此标「有冲突，需处理」）
    pub fn has_conflicts(&self) -> bool {
        self.cells
            .iter()
            .any(|change| change.status == CellChangeStatus::Conflict)
    }

    /// 冲突明细（`(行, 列)`，提示条 / 状态栏消息用）
    pub fn conflicts(&self) -> Vec<(usize, usize)> {
        self.cells
            .iter()
            .filter(|change| change.status == CellChangeStatus::Conflict)
            .map(|change| (change.row, change.column))
            .collect()
    }

    /// 仍是 Committed 的条数（【K9b】「写回过、还没重读确认」的存量）
    ///
    /// 生产代码里没有 `clear_committed` 的调用点——写回成功后 Committed 会一直留到结果被
    /// 重读替换掉。所以这个数字 > 0 恰好等价于「刚写过、正在等一次成功的重读」，重读失败
    /// 时正好拿它当「要不要保住这次结果」的判据。
    pub fn committed_count(&self) -> usize {
        self.cells
            .iter()
            .filter(|change| change.status == CellChangeStatus::Committed)
            .count()
    }

    /// 【K9b】写回成功但重读失败：已提交的格转「可能已过期」，返回转了多少条
    ///
    /// 只动 Committed：Pending 仍等着下一次提交、Conflict 仍等着用户决定，
    /// 都不该被这次重读失败牵连。
    pub fn mark_committed_stale(&mut self) -> usize {
        let mut marked = 0;
        for change in &mut self.cells {
            if change.status == CellChangeStatus::Committed {
                change.status = CellChangeStatus::Stale;
                marked += 1;
            }
        }
        marked
    }

    /// 「可能已过期」的格子（`(行, 列)`，视图高亮用）
    pub fn stales(&self) -> Vec<(usize, usize)> {
        self.cells
            .iter()
            .filter(|change| change.status == CellChangeStatus::Stale)
            .map(|change| (change.row, change.column))
            .collect()
    }
}

/// 【第 55 批】「从上一行 / 下一行复制」：算出把 `source_cells` 的值写进 `target_row` 要动哪几格
///
/// 对齐 DBeaver `ResultSetViewer.copyRowValues:5062-5156`（逐属性 `updateValue`）：
/// - `changes` 里已有的格：**展示值**是那条 `edited`（已改过的格再复制一次，不能把中间值
///   当成库里原值），而要写的 `original` 仍取 `target_cells[column]`；
/// - 展示值本来就等于源行值的格**不写**（写进去也是同一条无意义变更）；
/// - 两边列数不等时按短的那边算（缺列 / 缺行由驱动给出，形状不可全信）。
pub fn row_copy_changes(
    target_row: usize,
    target_cells: &[String],
    source_cells: &[String],
    changes: &ChangeSet,
) -> Vec<CellChange> {
    let columns = target_cells.len().min(source_cells.len());
    let mut writes = Vec::new();
    for column in 0..columns {
        let original = target_cells[column].clone();
        let shown = changes
            .peek(target_row, column)
            .map(|change| change.edited.clone())
            .unwrap_or_else(|| original.clone());
        let edited = source_cells[column].clone();
        if edited == shown {
            continue;
        }
        writes.push(CellChange::pending(target_row, column, original, edited));
    }
    writes
}

/// 编辑历史（撤销 / 重做栈）：记录每一步单元格编辑（DBeaver 粒度 = 每格一次编辑一步）
///
/// 与 [`ChangeSet`] 的区别：`ChangeSet` 是「当前待提交的变更」（同格只留最新一条），
/// `EditHistory` 是「这格改过的每一步」（A→B→C 记三步，撤销 C 回到 B、撤销 B 回到 A）。
/// 新编辑入栈时清空重做栈（标准撤销语义）；撤销 / 重做返回要应用的那条变更，由调用方
/// （编辑器宿主）负责把它写回变更集并刷新网格。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EditHistory {
    undo: Vec<CellChange>,
    redo: Vec<CellChange>,
}

impl EditHistory {
    pub fn new() -> Self {
        Self::default()
    }

    /// 一次编辑提交入栈（`original` = 上一步的值；新编辑清空重做栈）
    pub fn push(&mut self, change: CellChange) {
        self.undo.push(change);
        self.redo.clear();
    }

    /// 撤销一步：弹出并返回「要把格子恢复成的那条变更」（`None` = 没得撤）。
    /// 返回的变更 `original` 是上一步的值：调用方把它写回变更集（edited→original）并刷新网格。
    pub fn undo(&mut self) -> Option<CellChange> {
        let change = self.undo.pop()?;
        self.redo.push(change.clone());
        Some(change)
    }

    /// 重做一步：重新应用最近撤销的那条（`None` = 没得重做）
    pub fn redo(&mut self) -> Option<CellChange> {
        let change = self.redo.pop()?;
        self.undo.push(change.clone());
        Some(change)
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// 撤销栈深度（工具栏 / 状态行指示用）
    pub fn undo_len(&self) -> usize {
        self.undo.len()
    }

    pub fn redo_len(&self) -> usize {
        self.redo.len()
    }

    /// 结果集切换 / 刷新时清空：撤销历史属于「这次抓到的数据」，数据换了历史就该丢
    pub fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
    }
}

// 批量提交生成的 UPDATE 文本（**每行一条**，只 SET 变更列）

/// `commit_updates_rows` 的产物：UPDATE 文本 + 与语句顺序一一对应的行/列索引
///
/// `per_line` 为什么存在：执行器逐条跑完后回报**每条**的影响行数（`CommitReport::per_statement`），
/// 但执行器不知道每条对应结果集的哪一行哪一列——那个映射只有在这里生成时才有。
/// 面板拿两份对起来，才能把「影响行数 0 = 冲突」标到具体的格子（T2a-6）。
#[derive(Debug, Clone, PartialEq)]
pub struct CommitUpdates {
    /// 多条 UPDATE 拼接（空行分隔）——**人读文本**：历史 / 回显 / 日志用；
    /// 执行请用 [`Self::statements`]（值走绑定，不经过这段文本）
    pub sql: String,
    /// 执行真值（K8b）：每条 UPDATE 一个模板 + 一组绑定值，顺序与 `per_line` 一致
    pub statements: Vec<BoundStatement>,
    /// 键值 NULL / 无赋值而跳过的行数（键值 NULL 的行宁可跳过，也不生成改不到行的 UPDATE）
    pub skipped: usize,
    /// 每条 UPDATE 对应的 `(数据行号, 该行 UPDATE 涉及的变更列)`（与 `sql` 里语句顺序一一对应）
    pub per_line: Vec<(usize, Vec<usize>)>,
}

/// 批量提交生成的 UPDATE 文本（**每行一条**，只 SET 变更列）
///
/// `rows` = 结果集的**数据行**（`ResultEntry.rows`）：键列原值从它取（变更集不存键列，
/// 键列也不可改）。行号必须与 `pending_by_row` 的键对应（`pending` 里的 `row` 就是 rows 下标）。
///
/// ## 语义（口径定在这里，调用方不用再猜）
///
/// - 一行一条 `UPDATE <表> SET 变更列 = 新值, … WHERE 键列 = 原键值;`
///   ——键列是**定位依据**，不进 `SET`；多列键按 [`RowKey`] 顺序 `AND` 串。
/// - 值字面量走 [`cell_literal`]（与导出三档同一套启发式，见 `export` 模块）。
/// - 键值 `NULL` 的行**跳过**（`WHERE k = NULL` 永远不成立）：宁可少改一行并如实报告，
///   也不生成一条"看着对、跑起来改不到"的 UPDATE。
/// - 键列不在结果列里 → 整份回绝（`Err`）：键都定位不到，改任何一格都是改错行的风险。
///
/// ## 返回
///
/// [`CommitUpdates`]：`sql` 是多条 UPDATE 拼接（空行分隔），`skipped` 是键值为
/// NULL 而跳过的行数，`per_line` 是每条 UPDATE 对应的 `(数据行号, 变更列)`——
/// 面板组装冲突回执（T2a-6）靠它与执行器的逐条影响行数对起来。
/// `Err(说明)`：整份无法生成（键列缺失 / 没有变更 / 没有可 SET 的列）。
pub fn commit_updates_rows(
    table: &str,
    key: &RowKey,
    columns: &[String],
    rows: &[Vec<String>],
    nulls: Option<&::shared::NullBits>,
    pending_by_row: &BTreeMap<usize, Vec<&CellChange>>,
) -> Result<CommitUpdates, String> {
    // 兼容入口（测试 / 手工矩阵）：转成 typed 容器再走同一份生成逻辑。
    // 生产侧请直接用 [`commit_updates_cells`]，别为了几条 UPDATE 先把整份行字符串化。
    let buffer = crate::store::Rows::from_text(rows.to_vec());
    commit_updates_cells(
        table,
        key,
        columns,
        &buffer,
        nulls,
        pending_by_row,
        &BindColumns::plain(),
    )
}

/// 与 [`commit_updates_rows`] 同一条，但直接读 typed `Rows`（**只取待改那几行的键值**）。
///
/// 为什么要有这一条：写回只需要 `pending_by_row` 里那几行，旧入口却要求调用方先把
/// **整份结果** `matrix_text()` 一份——1M 行 × 20 列就是几百 MB，只为读几十个键值。
pub fn commit_updates_cells(
    table: &str,
    key: &RowKey,
    columns: &[String],
    rows: &crate::store::Rows,
    nulls: Option<&::shared::NullBits>,
    pending_by_row: &BTreeMap<usize, Vec<&CellChange>>,
    bind: &BindColumns<'_>,
) -> Result<CommitUpdates, String> {
    if pending_by_row.is_empty() {
        return Err("没有待提交的变更".to_string());
    }
    let key_ix = key.indices(columns).ok_or_else(|| {
        format!(
            "键列 {} 不在结果列里（列名要按结果集里的原样给）",
            key.columns().join(", ")
        )
    })?;

    let target = quote_ident(table);
    // 【K8d】执行模板的表名按方言严格引用（MySQL 反引号 / 其余双引号）：
    // 保留字表名（`order` / `key`）裸写在源库上直接语法错
    let exec_target = bind.quote.quote(table);
    // 【C8c】这一格是不是 NULL：typed 载体先认 `CellValue::Null`；文本 / 位图档再按位图判
    // （`Unknown` 退回文本判据）。缺格（`None`）一律按 NULL：那一格确实没有值可写。
    let is_null_at = |row: usize, ix: usize, cell: Option<&str>| -> bool {
        if matches!(rows.cell(row, ix), Some(CellValue::Null)) {
            return true;
        }
        match (nulls, cell) {
            (_, None) => true,
            (None, Some(text)) => is_null_cell(Some(text)),
            (Some(bits), Some(text)) => bits.is_null(row, ix, text),
        }
    };
    let mut lines = Vec::with_capacity(pending_by_row.len());
    let mut statements: Vec<BoundStatement> = Vec::with_capacity(pending_by_row.len());
    let mut per_line = Vec::with_capacity(pending_by_row.len());
    let mut skipped = 0usize;
    for (row, changes) in pending_by_row {
        // 键列原值：从数据行取（键列下标在结果列里；行比列短 / 缺格按 NULL 处理）
        let key_missing = key_ix
            .iter()
            .any(|ix| is_null_at(*row, *ix, rows.grid_text_cow(*row, *ix).as_deref()));
        if key_missing {
            skipped += 1;
            continue;
        }
        // 只 SET 变更列（键列即使出现在变更集里也忽略——键不可改，改了等于换行）
        //
        // 每一格同时产出一条**旧值守卫**（K8 乐观锁）：`WHERE` 既要定位到这一行，也要确认
        // 这一格还是我看到的那个值。少了守卫，两个人同时改同一格就是后写静默覆盖先写；
        // 有了守卫，影响行数 0 会被面板标成冲突（"该行已被他人修改"），谁都没被悄悄吃掉。
        //
        // 【K8b】三份并行产出：展示字面量（`assignments` / `guards`，进 `sql` 给人看）、
        // 执行模板（`templates` / `guard_templates`，占位符进 `statements`）、绑定值
        // （`set_params` → 键值 `key_params` → 守卫 `guard_params`，与模板里 `?` 顺序一致）。
        let mut assignments = Vec::new();
        let mut templates = Vec::new();
        let mut set_params: Vec<CellValue> = Vec::new();
        let mut guards = Vec::new();
        let mut guard_templates: Vec<String> = Vec::new();
        let mut guard_params: Vec<CellValue> = Vec::new();
        for change in changes
            .iter()
            .filter(|change| !key_ix.contains(&change.column))
        {
            let column = quote_ident(&columns[change.column]);
            // 【K8d】执行模板用方言严格引用；人读文本仍用轻量口径
            let exec_column = bind.quote.quote(&columns[change.column]);
            let (literal, placeholder, value) = bound_cell(
                Some(change.edited.as_str()),
                change.edited_null,
                change.column,
                bind,
            );
            assignments.push(format!("{column} = {literal}"));
            templates.push(format!("{exec_column} = {placeholder}"));
            set_params.push(value);
            // 旧值以**行数据 + NULL 位图**为准（`change.original` 只是编辑那一刻的展示文本）
            let original = rows.grid_text_cow(*row, change.column);
            let original = original.as_deref();
            if is_null_at(*row, change.column, original) {
                // `NULL = NULL` 永远不成立，必须写成 IS NULL，否则这一格永远改不动
                guards.push(format!("{column} IS NULL"));
                guard_templates.push(format!("{exec_column} IS NULL"));
            } else {
                let (literal, placeholder, value) =
                    bound_cell(original, false, change.column, bind);
                guards.push(format!("{column} = {literal}"));
                guard_templates.push(format!("{exec_column} = {placeholder}"));
                guard_params.push(value);
            }
        }
        let assignments = assignments.join(", ");
        if assignments.is_empty() {
            skipped += 1;
            continue;
        }
        let templates = templates.join(", ");
        let mut predicate = String::new();
        let mut predicate_template = String::new();
        let mut key_params: Vec<CellValue> = Vec::new();
        for (position, ix) in key_ix.iter().enumerate() {
            if position > 0 {
                predicate.push_str(" AND ");
                predicate_template.push_str(" AND ");
            }
            let text = rows.grid_text_cow(*row, *ix);
            let value = text.as_deref();
            let (literal, placeholder, bound) =
                bound_cell(value, is_null_at(*row, *ix, value), *ix, bind);
            let column = quote_ident(&columns[*ix]);
            let exec_column = bind.quote.quote(&columns[*ix]);
            predicate.push_str(&format!("{column} = {literal}"));
            predicate_template.push_str(&format!("{exec_column} = {placeholder}"));
            key_params.push(bound);
        }
        // 守卫接在键条件后面：`WHERE id = 7 AND name = 'old' AND qty = 12`
        if !guards.is_empty() {
            predicate.push_str(" AND ");
            predicate.push_str(&guards.join(" AND "));
            predicate_template.push_str(" AND ");
            predicate_template.push_str(&guard_templates.join(" AND "));
        }
        lines.push(format!(
            "UPDATE {target} SET {assignments} WHERE {predicate};"
        ));
        let mut params = set_params;
        params.extend(key_params);
        params.extend(guard_params);
        statements.push(BoundStatement {
            sql: format!("UPDATE {exec_target} SET {templates} WHERE {predicate_template}"),
            params,
        });
        // 与 lines 同步收集：这一条 UPDATE 对应结果集的哪一行、涉及哪些变更列（跳过的不进）
        per_line.push((*row, changes.iter().map(|c| c.column).collect()));
    }

    if lines.is_empty() {
        let reason = if skipped > 0 {
            format!("{skipped} 行的键值是 NULL（定位不到一行），已全部跳过")
        } else {
            "没有可生成 UPDATE 的变更（变更列全是键列？）".to_string()
        };
        return Err(reason);
    }
    Ok(CommitUpdates {
        sql: format!("{}\n", lines.join("\n")),
        statements,
        skipped,
        per_line,
    })
}

/// 新增行批量提交的产物（M7-2 增删行写回，与 [`CommitUpdates`] 同构）
#[derive(Debug, Clone, PartialEq)]
pub struct CommitInserts {
    /// 多条 `INSERT` 拼接（空行分隔）——**人读文本**：历史 / 回显 / 日志用；
    /// 执行请用 [`Self::statements`]
    pub sql: String,
    /// 执行真值（K8b）：每条 `INSERT` 一个模板 + 一组绑定值，顺序与 `per_line` 一致
    pub statements: Vec<BoundStatement>,
    /// 整行没有可写列而跳过的行数（新增行还一格没填）
    pub skipped: usize,
    /// 每条 `INSERT` 对应的本地行 `id`（与 `sql` 里语句顺序一一对应；回执凭它摘本地行）
    pub per_line: Vec<u64>,
}

/// 新增行批量提交生成的 `INSERT` 文本（**每行一条**）
///
/// ## 语义（与 [`commit_updates_rows`] 同一套字面量规则，调用方不用再猜）
///
/// - 一行一条 `INSERT INTO <表> (<填过的列>) VALUES (<字面量>);`
/// - **只带用户填过的列**（格值非空才进列表）：空串格留给数据库的默认值 / `NULL`，
///   与 DBeaver「新增行先空着、填了哪格写哪格」同口径。全空的行不生成语句（计入
///   [`CommitInserts::skipped`]）——`INSERT INTO t () VALUES ()` 不是能跑的语法。
/// - 值字面量走 [`cell_literal`]（与 UPDATE 同一套启发式）。
/// - 新增行 id 与语句顺序一一对应地记进 [`CommitInserts::per_line`]：回执回来时，
///   面板凭它把「已写进库」的本地行从叠加层摘掉（不是按行号——行号会随插入移位）。
///
/// ## 返回
///
/// `Err(说明)`：没有本地行 / 所有行都一格没填。**不 Err 而是跳过**那些空行：
/// 一次插入十行、只填了三行时，拒掉整批比跳过更让人难受。
pub fn commit_inserts_rows(
    table: &str,
    columns: &[String],
    locals: &[LocalRow],
    bind: &BindColumns<'_>,
) -> Result<CommitInserts, String> {
    if locals.is_empty() {
        return Err("没有待插入的本地行".to_string());
    }
    let target = quote_ident(table);
    let exec_target = bind.quote.quote(table);
    let mut lines = Vec::with_capacity(locals.len());
    let mut statements: Vec<BoundStatement> = Vec::with_capacity(locals.len());
    let mut per_line = Vec::with_capacity(locals.len());
    let mut skipped = 0usize;
    for row in locals {
        let filled: Vec<usize> = (0..columns.len())
            .filter(|ix| {
                row.cells
                    .get(*ix)
                    .is_some_and(|cell| !cell.trim().is_empty())
            })
            .collect();
        if filled.is_empty() {
            skipped += 1;
            continue;
        }
        let names = filled
            .iter()
            .map(|ix| quote_ident(&columns[*ix]))
            .collect::<Vec<_>>()
            .join(", ");
        // 【K8d】执行模板的列名同样按方言严格引用（保留字列 / 大小写列都靠它）
        let exec_names = filled
            .iter()
            .map(|ix| bind.quote.quote(&columns[*ix]))
            .collect::<Vec<_>>()
            .join(", ");
        let values = filled
            .iter()
            // 新增行填过的格一律按**字面**写：空串已在上面跳过，剩下的都不是「置空」意图
            // （`false` 是 main 侧 C8c 加的第二参：真 NULL 只认显式路径，不由文本猜）
            .map(|ix| cell_literal(Some(row.cells[*ix].as_str()), false))
            .collect::<Vec<_>>()
            .join(", ");
        lines.push(format!("INSERT INTO {target} ({names}) VALUES ({values});"));
        // 【K8b】执行模板 + 绑定值：值同样不猜类型，一律文本
        let placeholders = filled
            .iter()
            .map(|ix| bind.placeholder(*ix))
            .collect::<Vec<_>>()
            .join(", ");
        let params = filled
            .iter()
            .map(|ix| CellValue::Text(row.cells[*ix].clone()))
            .collect();
        statements.push(BoundStatement {
            sql: format!("INSERT INTO {exec_target} ({exec_names}) VALUES ({placeholders})"),
            params,
        });
        per_line.push(row.id);
    }
    if lines.is_empty() {
        return Err(format!(
            "{skipped} 行的格全是空的，没有可插入的列（先填至少一格再提交）"
        ));
    }
    Ok(CommitInserts {
        sql: format!("{}\n", lines.join("\n")),
        statements,
        skipped,
        per_line,
    })
}

/// 删除行批量提交的产物（M7-2 增删行写回）
#[derive(Debug, Clone, PartialEq)]
pub struct CommitDeletes {
    /// 多条 `DELETE` 拼接（空行分隔）——**人读文本**：历史 / 回显 / 日志用；
    /// 执行请用 [`Self::statements`]
    pub sql: String,
    /// 执行真值（K8b）：每条 `DELETE` 一个模板 + 一组绑定值，顺序与 `per_line` 一致
    pub statements: Vec<BoundStatement>,
    /// 键值是 `NULL` 而跳过的行数（定位不到唯一一行）
    pub skipped: usize,
    /// 每条 `DELETE` 对应的**数据行号**（与 `sql` 里语句顺序一一对应）
    pub per_line: Vec<usize>,
}

/// 删除行批量提交生成的 `DELETE` 文本（**每行一条**，按定位键 `WHERE`）
///
/// ## 语义（与 [`commit_updates_rows`] 同一套定位口径）
///
/// - 一行一条 `DELETE FROM <表> WHERE <键列> = <原键值>;`——键值**从 `rows` 取**
///   （本地行与底层行号都在 `rows` 里；行号顺序稳定，不会因删除而滑移）。
/// - 多列键按 [`RowKey`] 顺序 `AND` 串。
/// - 键值 `NULL`（或缺格）的行**跳过**：`WHERE k = NULL` 永远不成立，而 `IS NULL`
///   删的不止一行——宁可少删一行并如实报告。
/// - 键列不在结果列里 → 整份回绝（`Err`）：定位不到就删，是删错表的风险。
pub fn commit_deletes_rows(
    table: &str,
    key: &RowKey,
    columns: &[String],
    rows: &[Vec<String>],
    deleted: &BTreeSet<usize>,
) -> Result<CommitDeletes, String> {
    // 兼容入口（测试 / 手工矩阵）：转 typed 后走同一份生成逻辑
    let buffer = crate::store::Rows::from_text(rows.to_vec());
    commit_deletes_cells(
        table,
        key,
        columns,
        &buffer,
        None,
        deleted,
        &BindColumns::plain(),
    )
}

/// 与 [`commit_deletes_rows`] 同一条，但直接读 typed `Rows`（**只取待删那几行的键值**）。
///
/// 写回的删除路径原先要求调用方先 `matrix_grid_text()` 整份网格——删几十行也要把
/// 整份结果物化一遍；这里按行号现读现判，不再有那一份。
pub fn commit_deletes_cells(
    table: &str,
    key: &RowKey,
    columns: &[String],
    rows: &crate::store::Rows,
    nulls: Option<&::shared::NullBits>,
    deleted: &BTreeSet<usize>,
    bind: &BindColumns<'_>,
) -> Result<CommitDeletes, String> {
    if deleted.is_empty() {
        return Err("没有待删除的行".to_string());
    }
    let key_ix = key.indices(columns).ok_or_else(|| {
        format!(
            "键列 {} 不在结果列里（列名要按结果集里的原样给）",
            key.columns().join(", ")
        )
    })?;
    let target = quote_ident(table);
    let exec_target = bind.quote.quote(table);
    let mut lines = Vec::with_capacity(deleted.len());
    let mut statements: Vec<BoundStatement> = Vec::with_capacity(deleted.len());
    let mut per_line = Vec::with_capacity(deleted.len());
    let mut skipped = 0usize;
    for row in deleted {
        if rows.row(*row).is_none() {
            skipped += 1;
            continue;
        }
        // 这一格是不是 NULL：typed 先认 `CellValue::Null`，文本 / 位图档再按位图判
        let is_null_at = |ix: usize| -> bool {
            match rows.cell(*row, ix) {
                None | Some(CellValue::Null) => true,
                Some(_) => {
                    let text = rows.grid_text_cow(*row, ix);
                    match (nulls, text.as_deref()) {
                        (None, Some(text)) => is_null_cell(Some(text)),
                        (None, None) => true,
                        (Some(bits), Some(text)) => bits.is_null(*row, ix, text),
                        (Some(_), None) => true,
                    }
                }
            }
        };
        let key_missing = key_ix.iter().any(|ix| is_null_at(*ix));
        if key_missing {
            skipped += 1;
            continue;
        }
        let predicate = key_ix
            .iter()
            .map(|ix| {
                let text = rows.grid_text_cow(*row, *ix);
                format!(
                    "{} = {}",
                    quote_ident(&columns[*ix]),
                    // 键值 NULL 上面已整行跳过，走到这里的都是字面值
                    cell_literal(text.as_deref(), false)
                )
            })
            .collect::<Vec<_>>()
            .join(" AND ");
        // 【K8b】执行模板 + 绑定值（键值 NULL 的行上面已整行跳过，这里一律真实值）
        let mut template_parts = Vec::with_capacity(key_ix.len());
        let mut params: Vec<CellValue> = Vec::with_capacity(key_ix.len());
        for ix in key_ix.iter() {
            let text = rows.grid_text_cow(*row, *ix);
            template_parts.push(format!(
                "{} = {}",
                bind.quote.quote(&columns[*ix]),
                bind.placeholder(*ix)
            ));
            params.push(CellValue::Text(text.unwrap_or_default().into_owned()));
        }
        lines.push(format!("DELETE FROM {target} WHERE {predicate};"));
        statements.push(BoundStatement {
            sql: format!(
                "DELETE FROM {exec_target} WHERE {}",
                template_parts.join(" AND ")
            ),
            params,
        });
        per_line.push(*row);
    }
    if lines.is_empty() {
        return Err(format!(
            "{skipped} 行的键值是 NULL（定位不到一行），已全部跳过"
        ));
    }
    Ok(CommitDeletes {
        sql: format!("{}\n", lines.join("\n")),
        statements,
        skipped,
        per_line,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(row: usize, col: usize, original: &str, edited: &str) -> CellChange {
        CellChange::pending(row, col, original, edited)
    }

    #[test]
    fn upsert_keeps_only_latest_per_cell() {
        let mut set = ChangeSet::new();
        assert!(set.upsert(change(0, 1, "a", "b")));
        assert!(!set.upsert(change(0, 1, "b", "c"))); // 同一格重复编辑 → 不是新增
        assert_eq!(set.pending_count(), 1);
        let pending = set.pending();
        assert_eq!(pending[0].edited, "c");
        assert_eq!(pending[0].original, "b"); // 原值 = 上一次编辑后的值
    }

    #[test]
    fn remove_undoes_a_pending_edit() {
        let mut set = ChangeSet::new();
        set.upsert(change(0, 1, "a", "b"));
        set.upsert(change(1, 2, "x", "y"));
        assert!(set.remove(0, 1));
        assert!(!set.remove(0, 1)); // 已移除
        assert_eq!(set.pending_count(), 1);
    }

    #[test]
    fn pending_by_row_groups_and_sorts() {
        let mut set = ChangeSet::new();
        set.upsert(change(2, 0, "a", "b"));
        set.upsert(change(0, 1, "c", "d"));
        set.upsert(change(2, 2, "e", "f"));
        set.upsert(change(0, 0, "g", "h"));
        let by_row = set.pending_by_row();
        let keys: Vec<usize> = by_row.keys().copied().collect();
        assert_eq!(keys, vec![0, 2]); // BTreeMap 行序
        assert_eq!(by_row[&0].len(), 2);
        assert_eq!(by_row[&2].len(), 2);
    }

    #[test]
    fn committed_cleared_conflicts_kept() {
        let mut set = ChangeSet::new();
        set.upsert(change(0, 0, "a", "b"));
        set.upsert(change(1, 0, "c", "d"));
        set.mark_committed(0, 0);
        set.mark_conflict(1, 0);
        set.clear_committed();
        // Committed 被清走；Conflict 既不算待提交也不算已提交——它留着给用户看
        assert_eq!(set.pending_count(), 0);
        assert!(set.has_conflicts());
        assert_eq!(set.conflicts(), vec![(1, 0)]);
    }

    /// 【K9b】写回成功、重读失败：已提交的格转「可能已过期」，Pending / Conflict 不受牵连。
    #[test]
    fn a_failed_reread_turns_committed_cells_stale() {
        let mut set = ChangeSet::new();
        set.upsert(change(0, 0, "a", "b"));
        set.upsert(change(1, 0, "c", "d"));
        set.upsert(change(2, 0, "e", "f"));
        set.mark_committed(0, 0);
        set.mark_committed(1, 0);
        set.mark_conflict(2, 0);
        assert_eq!(set.committed_count(), 2);

        assert_eq!(set.mark_committed_stale(), 2, "两条已提交的都转走");
        assert_eq!(set.committed_count(), 0);
        assert_eq!(set.stales(), vec![(0, 0), (1, 0)]);
        // 冲突留着（证据还在），待提交数量不受影响
        assert_eq!(set.conflicts(), vec![(2, 0)]);
        // 再转一次没有可转的，返回 0（幂等）
        assert_eq!(set.mark_committed_stale(), 0);
        // 过期不算待提交：不会因为"没读回来核对"被再提交一遍
        assert_eq!(set.pending_count(), 0);
        // overlay 仍含它们：值确实写进库了，只是没核实
        assert_eq!(set.overlay().len(), 3);
    }

    #[test]
    fn dirty_requires_actual_change() {
        assert!(!change(0, 0, "a", "a").is_dirty());
        assert!(change(0, 0, "a", "b").is_dirty());
    }

    #[test]
    fn commit_updates_rows_emits_one_update_per_row() {
        let key = RowKey::single("id");
        let columns = vec!["id".to_string(), "name".to_string(), "price".to_string()];
        let rows = vec![
            vec!["1".to_string(), "苹果".to_string(), "3.5".to_string()],
            vec!["2".to_string(), "香蕉".to_string(), "2.0".to_string()],
        ];
        let mut set = ChangeSet::new();
        set.upsert(change(0, 1, "苹果", "苹果(特价)"));
        set.upsert(change(0, 2, "3.5", "3.0"));
        set.upsert(change(1, 2, "2.0", "1.8"));
        let by_row = set.pending_by_row();
        let updates = commit_updates_rows("fruit", &key, &columns, &rows, None, &by_row).unwrap();
        assert_eq!(updates.skipped, 0);
        assert!(
            updates
                .sql
                .contains("UPDATE fruit SET name = '苹果(特价)', price = 3.0 WHERE id = 1 AND name = '苹果' AND price = 3.5;"),
            "键 + 每格旧值都要进 WHERE（乐观锁）：{}",
            updates.sql
        );
        assert!(
            updates
                .sql
                .contains("UPDATE fruit SET price = 1.8 WHERE id = 2 AND price = 2.0;")
        );
        // 键列（id）不进 SET
        assert!(!updates.sql.contains("SET id"));
        // 语句 ↔ 行/列索引：第一条对应数据行 0（变更列 name/price），第二条对应行 1（列 price）
        assert_eq!(
            updates.per_line,
            vec![(0, vec![1, 2]), (1, vec![2])],
            "per_line 与 sql 语句顺序一一对应（面板组装冲突回执的原料）"
        );
    }

    /// K8 乐观锁：WHERE 除了键，还要带**每一格的旧值**；旧值为真 NULL 时必须写 IS NULL
    ///
    /// 这是"数据不失真"在写回上的落点：两个人同时改同一格时，后写的那条因为守卫不成立
    /// 影响 0 行，面板据此标冲突，而不是静默覆盖别人刚写进去的值。
    #[test]
    fn commit_updates_guards_every_edited_cell_with_its_old_value() {
        use ::shared::Value;
        let key = RowKey::single("id");
        let columns = vec!["id".to_string(), "name".to_string(), "note".to_string()];
        // note 列的展示文本是 "NULL"，但位图说它是真 NULL
        let rows = vec![vec![
            "1".to_string(),
            "苹果".to_string(),
            "NULL".to_string(),
        ]];
        let nulls = ::shared::NullBits::from_values(&[vec![
            Value::Int(1),
            Value::Text("苹果".to_string()),
            Value::Null,
        ]]);
        let mut set = ChangeSet::new();
        set.upsert(change(0, 1, "苹果", "苹果(特价)"));
        set.upsert(change(0, 2, "NULL", "备注"));
        let by_row = set.pending_by_row();
        let updates =
            commit_updates_rows("fruit", &key, &columns, &rows, Some(&nulls), &by_row).unwrap();
        assert!(
            updates.sql.contains("AND name = '苹果'"),
            "非 NULL 旧值用等值守卫：{}",
            updates.sql
        );
        assert!(
            updates.sql.contains("AND note IS NULL"),
            "NULL 旧值必须写 IS NULL（`= NULL` 永远不成立，那一格就再也改不动）：{}",
            updates.sql
        );
        assert!(
            !updates.sql.contains("note = NULL"),
            "不许把 NULL 写成裸等值：{}",
            updates.sql
        );
    }

    /// typed 入口：键值直接从 `Rows` 取（不再整份 `matrix_text()`），
    /// `CellValue::Null` 即使没有位图也按 NULL 跳过。
    #[test]
    fn commit_updates_cells_reads_keys_from_typed_rows() {
        let key = RowKey::single("id");
        let columns = vec!["id".to_string(), "name".to_string(), "price".to_string()];
        let rows = crate::store::Rows::from_matrix(vec![
            vec![
                CellValue::Int(1),
                CellValue::Text("苹果".to_string()),
                CellValue::Float(3.5),
            ],
            vec![
                CellValue::Null,
                CellValue::Text("香蕉".to_string()),
                CellValue::Float(2.0),
            ],
        ]);
        let mut set = ChangeSet::new();
        set.upsert(change(0, 2, "3.5", "3.0"));
        set.upsert(change(1, 1, "香蕉", "香蕉(特价)"));
        let by_row = set.pending_by_row();
        let updates = commit_updates_cells(
            "fruit",
            &key,
            &columns,
            &rows,
            None,
            &by_row,
            &BindColumns::plain(),
        )
        .unwrap();
        assert!(
            updates
                .sql
                .contains("UPDATE fruit SET price = 3.0 WHERE id = 1 AND price = 3.5;"),
            "typed Int 键要写成无引号字面量，守卫同样无引号：{}",
            updates.sql
        );
        // 第二行键是 CellValue::Null：没有位图也认 NULL，整行跳过
        assert_eq!(updates.skipped, 1);
        assert_eq!(updates.per_line, vec![(0, vec![2])]);
    }

    /// 【C8c】键值是**字符串** `'NULL'`（位图说不是 NULL）时：照常生成 UPDATE，
    /// 不能按旧文本判据当成 NULL 跳过 / 写 `IS NULL`
    #[test]
    fn commit_updates_rows_trusts_the_bitmap_over_the_text() {
        use ::shared::Value;
        let key = RowKey::single("id");
        let columns = vec!["id".to_string(), "name".to_string()];
        // 两行展示文本完全一样：第 1 行键是真 NULL，第 2 行键是字符串 "NULL"
        let rows = vec![
            vec!["NULL".to_string(), "甲".to_string()],
            vec!["NULL".to_string(), "乙".to_string()],
        ];
        let nulls = ::shared::NullBits::from_values(&[
            vec![Value::Null, Value::Text("甲".to_string())],
            vec![
                Value::Text("NULL".to_string()),
                Value::Text("乙".to_string()),
            ],
        ]);
        let mut set = ChangeSet::new();
        set.upsert(change(0, 1, "甲", "甲2"));
        set.upsert(change(1, 1, "乙", "乙2"));
        let by_row = set.pending_by_row();
        let updates =
            commit_updates_rows("t", &key, &columns, &rows, Some(&nulls), &by_row).unwrap();
        assert_eq!(updates.skipped, 1, "只有真 NULL 的键被跳过");
        assert!(
            updates.sql.contains("WHERE id = 'NULL' AND name = '乙';"),
            "字符串 'NULL' 作为键值要带引号：{}",
            updates.sql
        );
        assert!(
            !updates.sql.contains("id = NULL"),
            "不许把字符串写成裸关键字"
        );
        assert_eq!(updates.per_line, vec![(1, vec![1])], "只剩第 2 行");
    }

    /// 【N2】置空与字面文本拆成两路：
    /// - 空输入 / `pending_null` → `col = NULL`
    /// - 文本 `NULL`（以及任何非空文本）→ 字面 `col = 'NULL'`
    #[test]
    fn pending_separates_the_null_intent_from_the_literal_text() {
        let key = RowKey::single("id");
        let columns = vec!["id".to_string(), "name".to_string()];
        let rows = vec![vec!["1".to_string(), "a".to_string()]];

        // ① 空输入 = 置空意图
        let mut empty = ChangeSet::new();
        empty.upsert(change(0, 1, "a", ""));
        let by_row = empty.pending_by_row();
        let updates = commit_updates_rows("t", &key, &columns, &rows, None, &by_row).unwrap();
        assert!(
            updates.sql.contains("name = NULL"),
            "空输入要写成裸 NULL：{}",
            updates.sql
        );

        // ② 文本 NULL = 字面字符串（带引号）
        let mut literal = ChangeSet::new();
        literal.upsert(change(0, 1, "a", "NULL"));
        let by_row = literal.pending_by_row();
        let updates = commit_updates_rows("t", &key, &columns, &rows, None, &by_row).unwrap();
        assert!(
            updates.sql.contains("name = 'NULL'"),
            "文本 NULL 按字面写：{}",
            updates.sql
        );
        assert!(
            !literal.peek(0, 1).unwrap().edited_null,
            "文本 NULL 不是置空"
        );

        // ③ 显式置空入口同样写裸 NULL
        let mut explicit = ChangeSet::new();
        explicit.upsert(CellChange::pending_null(0, 1, "a"));
        let by_row = explicit.pending_by_row();
        let updates = commit_updates_rows("t", &key, &columns, &rows, None, &by_row).unwrap();
        assert!(updates.sql.contains("name = NULL"), "{}", updates.sql);
        assert!(explicit.peek(0, 1).unwrap().edited_null);
    }

    #[test]
    fn commit_updates_rows_skips_null_key() {
        let key = RowKey::single("id");
        let columns = vec!["id".to_string(), "name".to_string()];
        let rows = vec![
            vec!["NULL".to_string(), "无名".to_string()],
            vec!["2".to_string(), "有号".to_string()],
        ];
        let mut set = ChangeSet::new();
        set.upsert(change(0, 1, "无名", "改名"));
        set.upsert(change(1, 1, "有号", "改名2"));
        let by_row = set.pending_by_row();
        let updates = commit_updates_rows("t", &key, &columns, &rows, None, &by_row).unwrap();
        assert_eq!(updates.skipped, 1);
        assert!(!updates.sql.contains("id = NULL"));
        assert!(updates.sql.contains("WHERE id = 2"));
        // 键值 NULL 的那行（数据行 0）被跳过：per_line 里只剩行 1
        assert_eq!(updates.per_line, vec![(1, vec![1])]);
    }

    #[test]
    fn commit_updates_rows_refuses_when_key_column_missing() {
        let key = RowKey::single("id");
        let columns = vec!["name".to_string()]; // 结果里没有 id
        let rows = vec![vec!["无名".to_string()]];
        let mut set = ChangeSet::new();
        set.upsert(change(0, 0, "无名", "改名"));
        let by_row = set.pending_by_row();
        let err = commit_updates_rows("t", &key, &columns, &rows, None, &by_row).unwrap_err();
        assert!(err.contains("键列 id 不在结果列里"));
    }

    #[test]
    fn commit_updates_rows_refuses_when_nothing_pending() {
        let key = RowKey::single("id");
        let columns = vec!["id".to_string(), "name".to_string()];
        let rows = vec![vec!["1".to_string(), "a".to_string()]];
        let by_row = BTreeMap::new();
        let err = commit_updates_rows("t", &key, &columns, &rows, None, &by_row).unwrap_err();
        assert!(err.contains("没有待提交的变更"));
    }

    #[test]
    fn change_set_peek_reports_the_latest_edit_of_one_cell() {
        let mut set = ChangeSet::new();
        assert!(set.peek(0, 1).is_none(), "没改过的格 peek 为空");
        set.upsert(change(0, 1, "a", "b"));
        assert_eq!(set.peek(0, 1).map(|c| c.edited.as_str()), Some("b"));
        // 同格再改只留最新一条：peek 读到的也是最新
        set.upsert(change(0, 1, "a", "c"));
        assert_eq!(set.peek(0, 1).map(|c| c.edited.as_str()), Some("c"));
        assert_eq!(
            set.peek(0, 1).map(|c| c.original.as_str()),
            Some("a"),
            "原值仍是库里那一份（改两次不会把中间值当原值）"
        );
        assert!(set.peek(0, 2).is_none(), "别的格不受影响");
        set.remove(0, 1);
        assert!(set.peek(0, 1).is_none(), "撤销这一格后 peek 归空");
    }

    /// 【第 55 批】「从上一行 / 下一行复制」的落点：已改过的格保留库里原值、
    /// 值本来就一样的格不写；两边列数不等时按短的算。
    #[test]
    fn row_copy_changes_skips_equal_cells_and_keeps_db_originals() {
        let target = vec!["1".to_string(), "王".to_string(), "10".to_string()];
        let source = vec!["2".to_string(), "王".to_string(), "20".to_string()];
        // 第一格已经改过：库里 1 → 展示 5
        let mut set = ChangeSet::new();
        set.upsert(change(0, 0, "1", "5"));
        let writes = row_copy_changes(0, &target, &source, &set);
        assert_eq!(writes.len(), 2, "第 2 格 王==王 不写");
        assert_eq!(
            (
                writes[0].column,
                writes[0].original.as_str(),
                writes[0].edited.as_str()
            ),
            (0, "1", "2"),
            "已改过的格：展示值是 5，但原值仍是库里那份 1"
        );
        assert_eq!(
            (
                writes[1].column,
                writes[1].original.as_str(),
                writes[1].edited.as_str()
            ),
            (2, "10", "20")
        );
    }

    #[test]
    fn row_copy_changes_uses_the_shorter_row() {
        let target = vec!["a".to_string()];
        let source = vec!["b".to_string(), "c".to_string()];
        let writes = row_copy_changes(0, &target, &source, &ChangeSet::new());
        assert_eq!(writes.len(), 1, "列数不齐时只写两边都有的那一格");
        assert_eq!(writes[0].edited, "b");
    }

    #[test]
    fn history_undo_redo_round_trips_step_by_step() {
        let mut h = EditHistory::new();
        // A→B→C 三步（DBeaver 粒度：每格编辑一步）
        h.push(change(0, 1, "a", "b"));
        h.push(change(0, 1, "b", "c"));
        assert_eq!(h.undo_len(), 2);
        assert!(!h.can_redo());

        // 撤销 C：恢复 b
        let step = h.undo().unwrap();
        assert_eq!((step.original.as_str(), step.edited.as_str()), ("b", "c"));
        assert!(h.can_redo());
        // 撤销 B：恢复 a
        let step = h.undo().unwrap();
        assert_eq!((step.original.as_str(), step.edited.as_str()), ("a", "b"));
        assert!(!h.can_undo());

        // 重做 B → 重做 C（顺序复原）
        let step = h.redo().unwrap();
        assert_eq!(step.edited, "b");
        let step = h.redo().unwrap();
        assert_eq!(step.edited, "c");
        assert!(!h.can_redo());
    }

    #[test]
    fn a_new_edit_clears_the_redo_stack() {
        let mut h = EditHistory::new();
        h.push(change(0, 1, "a", "b"));
        let _ = h.undo();
        assert!(h.can_redo());
        // 撤销后又改了一格：重做栈作废（标准撤销语义）
        h.push(change(1, 2, "x", "y"));
        assert!(!h.can_redo());
        assert_eq!(h.undo_len(), 1);
    }

    #[test]
    fn history_clear_drops_both_stacks() {
        let mut h = EditHistory::new();
        h.push(change(0, 1, "a", "b"));
        h.push(change(1, 2, "x", "y"));
        let _ = h.undo();
        h.clear();
        assert!(!h.can_undo());
        assert!(!h.can_redo());
        assert_eq!(h.undo_len(), 0);
    }

    // ---------- M7-2：新增行 / 删除行的提交文本 ----------

    #[test]
    fn commit_inserts_rows_writes_only_filled_columns() {
        let columns = vec!["id".to_string(), "name".to_string(), "price".to_string()];
        let locals = vec![
            LocalRow::new(1, vec![String::new(), "梨".to_string(), String::new()]),
            LocalRow::new(
                2,
                vec!["9".to_string(), "O'Brien".to_string(), "4.5".to_string()],
            ),
        ];
        let inserts =
            commit_inserts_rows("fruit", &columns, &locals, &BindColumns::plain()).unwrap();
        assert_eq!(inserts.skipped, 0);
        // 只带填过的列：空串格留给数据库的默认值
        assert!(
            inserts
                .sql
                .contains("INSERT INTO fruit (name) VALUES ('梨');")
        );
        // 单引号双写；数字原样
        assert!(
            inserts
                .sql
                .contains("INSERT INTO fruit (id, name, price) VALUES (9, 'O''Brien', 4.5);")
        );
        assert_eq!(inserts.per_line, vec![1, 2], "按本地行 id 记，不按行号");
    }

    #[test]
    fn commit_inserts_rows_skips_rows_with_no_filled_cell() {
        let columns = vec!["id".to_string(), "name".to_string()];
        let locals = vec![
            LocalRow::new(3, vec![String::new(), String::new()]),
            LocalRow::new(4, vec!["  ".to_string(), "x".to_string()]),
        ];
        let inserts = commit_inserts_rows("t", &columns, &locals, &BindColumns::plain()).unwrap();
        assert_eq!(inserts.skipped, 1, "全空格的行不算填过");
        assert_eq!(inserts.per_line, vec![4]);
        assert!(inserts.sql.contains("INSERT INTO t (name) VALUES ('x');"));

        let err = commit_inserts_rows(
            "t",
            &columns,
            &[LocalRow::new(5, vec![String::new(); 2])],
            &BindColumns::plain(),
        )
        .unwrap_err();
        assert!(err.contains("全是空的"));
    }

    #[test]
    fn commit_inserts_rows_refuses_without_local_rows() {
        let err =
            commit_inserts_rows("t", &["id".to_string()], &[], &BindColumns::plain()).unwrap_err();
        assert!(err.contains("没有待插入的本地行"));
    }

    #[test]
    fn commit_deletes_rows_emits_one_delete_per_row() {
        let key = RowKey::new(["a", "b"]).unwrap();
        let columns = vec!["a".to_string(), "b".to_string(), "c".to_string()];
        let rows = vec![
            vec!["1".to_string(), "x".to_string(), "旧".to_string()],
            vec!["2".to_string(), "y".to_string(), "旧2".to_string()],
        ];
        let deleted = BTreeSet::from([0usize, 1usize]);
        let deletes = commit_deletes_rows("t", &key, &columns, &rows, &deleted).unwrap();
        assert_eq!(deletes.skipped, 0);
        assert!(
            deletes
                .sql
                .contains("DELETE FROM t WHERE a = 1 AND b = 'x';")
        );
        assert!(
            deletes
                .sql
                .contains("DELETE FROM t WHERE a = 2 AND b = 'y';")
        );
        assert_eq!(deletes.per_line, vec![0, 1]);
    }

    #[test]
    fn commit_deletes_rows_skips_null_key() {
        let key = RowKey::single("id");
        let columns = vec!["id".to_string(), "name".to_string()];
        let rows = vec![
            vec!["NULL".to_string(), "无名".to_string()],
            vec!["2".to_string(), "有号".to_string()],
        ];
        let deleted = BTreeSet::from([0usize, 1usize]);
        let deletes = commit_deletes_rows("t", &key, &columns, &rows, &deleted).unwrap();
        assert_eq!(deletes.skipped, 1);
        assert!(!deletes.sql.contains("id = NULL"));
        assert_eq!(deletes.per_line, vec![1]);
    }

    /// typed 入口：删行只按行号现读键值，不再整份 `matrix_grid_text()`；
    /// typed `CellValue::Null` 即使没有位图也跳过。
    #[test]
    fn commit_deletes_cells_reads_keys_from_typed_rows() {
        let key = RowKey::single("id");
        let columns = vec!["id".to_string(), "name".to_string()];
        let rows = crate::store::Rows::from_matrix(vec![
            vec![CellValue::Int(1), CellValue::Text("甲".to_string())],
            vec![CellValue::Null, CellValue::Text("乙".to_string())],
            vec![
                CellValue::Text("NULL".to_string()),
                CellValue::Text("丙".to_string()),
            ],
        ]);
        let deleted = BTreeSet::from([0usize, 1usize, 2usize]);
        // 第 2 行键是真 NULL；第 3 行键是字面字符串 "NULL"（位图说不是 NULL）
        let nulls = ::shared::NullBits::Exact {
            cols: 2,
            bits: std::sync::Arc::from(vec![false, false, true, false, false, false]),
        };
        let deletes = commit_deletes_cells(
            "t",
            &key,
            &columns,
            &rows,
            Some(&nulls),
            &deleted,
            &BindColumns::plain(),
        )
        .unwrap();
        assert!(
            deletes.sql.contains("DELETE FROM t WHERE id = 1;"),
            "typed Int 键无引号：{}",
            deletes.sql
        );
        assert_eq!(deletes.skipped, 1, "只有真 NULL 行定位不到，整行跳过");
        assert!(
            deletes.sql.contains("DELETE FROM t WHERE id = 'NULL';"),
            "字面字符串 NULL 要照常生成语句（位图优先于文本判据）：{}",
            deletes.sql
        );
        assert_eq!(deletes.per_line, vec![0, 2]);
    }

    #[test]
    fn commit_deletes_rows_refuses_when_key_column_missing() {
        let key = RowKey::single("id");
        let columns = vec!["name".to_string()];
        let rows = vec![vec!["无名".to_string()]];
        let deleted = BTreeSet::from([0usize]);
        let err = commit_deletes_rows("t", &key, &columns, &rows, &deleted).unwrap_err();
        assert!(err.contains("键列 id 不在结果列里"));

        let err = commit_deletes_rows("t", &key, &columns, &rows, &BTreeSet::new()).unwrap_err();
        assert!(err.contains("没有待删除的行"));
    }

    /// 【K8b】值不进模板：`UPDATE` 的执行文本只留 `?`，用户填的 `"true"` 作为**文本**
    /// 参数出去——旧的拼文本路径会把它写成 `TRUE`，MySQL 又把 `\` 当转义吃掉。
    #[test]
    fn commit_updates_statements_bind_values_instead_of_inlining_them() {
        let key = RowKey::single("id");
        let columns = vec!["id".to_string(), "flag".to_string()];
        let rows = crate::store::Rows::from_text(vec![vec!["1".to_string(), "false".to_string()]]);
        let mut set = ChangeSet::new();
        set.upsert(change(0, 1, "false", "true"));
        let by_row = set.pending_by_row();
        let out = commit_updates_cells(
            "t",
            &key,
            &columns,
            &rows,
            None,
            &by_row,
            &BindColumns::plain(),
        )
        .unwrap();

        let statement = &out.statements[0];
        assert!(
            // 【K8d】执行模板的标识符一律加引号（这里缺省是 PG/SQLite/DuckDB 的双引号口径）
            statement.sql.contains("SET \"flag\" = ?"),
            "执行模板只留占位符：{}",
            statement.sql
        );
        assert!(
            !statement.sql.contains("'true'") && !statement.sql.contains("TRUE"),
            "值不得进模板：{}",
            statement.sql
        );
        assert_eq!(
            statement.params,
            vec![
                CellValue::Text("true".to_string()),
                CellValue::Text("1".to_string()),
                CellValue::Text("false".to_string()),
            ],
            "参数顺序 = SET → 键 → 旧值守卫"
        );
        // 人读文本照旧走 `cell_literal` 的启发式——`"true"` 在这里会变成 `TRUE`（**这正是
        // 旧路径的失真本身**：那个布尔是猜出来的）。回显 / 历史里它只是给人看的，执行不再用它。
        assert!(
            out.sql.contains("SET flag = TRUE"),
            "人读文本按既有口径渲染：{}",
            out.sql
        );
        assert_eq!(
            statement.params[0],
            CellValue::Text("true".to_string()),
            "执行参数是真文本，不是布尔"
        );
    }

    /// 【K8b】PG 档：占位符按**列声明类型**补 `::text::<类型>`（服务端按目标类型解析），
    /// 类型名不像类型名时不补；展示文本永远不带 cast。
    #[test]
    fn commit_updates_pg_style_casts_placeholders_by_declared_type() {
        let key = RowKey::single("id");
        let columns = vec!["id".to_string(), "price".to_string()];
        let rows = crate::store::Rows::from_text(vec![vec!["1".to_string(), "1.500".to_string()]]);
        let mut set = ChangeSet::new();
        set.upsert(change(0, 1, "1.500", "2.500"));
        let by_row = set.pending_by_row();
        let types = vec![
            Some(ColumnType::parse("int4")),
            Some(ColumnType::parse("numeric(12,3)")),
        ];
        let bind = BindColumns::with_types(&types, CastStyle::PgText);
        let out = commit_updates_cells("t", &key, &columns, &rows, None, &by_row, &bind).unwrap();

        let statement = &out.statements[0];
        assert!(
            statement
                .sql
                .contains("SET \"price\" = ?::text::numeric(12,3)"),
            "{}",
            statement.sql
        );
        assert!(
            statement.sql.contains("WHERE \"id\" = ?::text::int4"),
            "{}",
            statement.sql
        );
        assert!(
            out.sql.contains("SET price = 2.500") && !out.sql.contains("::text::"),
            "展示文本不带 cast：{}",
            out.sql
        );

        // 没报类型 / 类型名不像类型名 → 退回裸 `?`
        let unknown = vec![None];
        let bind = BindColumns::with_types(&unknown, CastStyle::PgText);
        assert_eq!(bind.placeholder(0), "?");
        let odd = vec![Some(ColumnType::parse("\"weird type\""))];
        let bind = BindColumns::with_types(&odd, CastStyle::PgText);
        assert_eq!(bind.placeholder(0), "?");
    }

    /// 【K8b】新增行与删行同样走绑定：`INSERT` 的列顺序 = 填过的列顺序，值一律文本。
    #[test]
    fn commit_inserts_and_deletes_also_emit_bound_statements() {
        let columns = vec!["id".to_string(), "name".to_string()];
        let locals = vec![LocalRow::new(7, vec!["8".to_string(), "丁".to_string()])];
        let inserts = commit_inserts_rows("t", &columns, &locals, &BindColumns::plain()).unwrap();
        let statement = &inserts.statements[0];
        assert!(
            statement
                .sql
                .starts_with("INSERT INTO \"t\" (\"id\", \"name\") VALUES (?, ?)"),
            "{}",
            statement.sql
        );
        assert_eq!(
            statement.params,
            vec![
                CellValue::Text("8".to_string()),
                CellValue::Text("丁".to_string()),
            ]
        );

        let key = RowKey::single("id");
        let rows = crate::store::Rows::from_text(vec![vec!["1".to_string(), "甲".to_string()]]);
        let deleted = BTreeSet::from([0usize]);
        let deletes = commit_deletes_cells(
            "t",
            &key,
            &columns,
            &rows,
            None,
            &deleted,
            &BindColumns::plain(),
        )
        .unwrap();
        assert_eq!(
            deletes.statements[0].sql,
            "DELETE FROM \"t\" WHERE \"id\" = ?"
        );
        assert_eq!(
            deletes.statements[0].params,
            vec![CellValue::Text("1".to_string())]
        );
    }

    /// 【K8d】执行模板的标识符**按方言**引用：MySQL 反引号（保留字列名也安全），
    /// 其余双引号（大小写混合列名不再被 PG 折叠）。人读文本仍走轻量口径（裸名）。
    #[test]
    fn commit_exec_templates_quote_identifiers_by_dialect() {
        let key = RowKey::single("id");
        let rows = crate::store::Rows::from_text(vec![vec!["1".to_string(), "old".to_string()]]);

        // ① MySQL 档：表名与列名全用反引号——`order` 是保留字，裸写在 MySQL 上直接语法错
        let columns = vec!["id".to_string(), "order".to_string()];
        let mut set = ChangeSet::new();
        set.upsert(change(0, 1, "old", "new"));
        let by_row = set.pending_by_row();
        let bind = BindColumns::plain().with_quote(QuoteStyle::Backtick);
        let out =
            commit_updates_cells("order", &key, &columns, &rows, None, &by_row, &bind).unwrap();
        assert_eq!(
            out.statements[0].sql,
            "UPDATE `order` SET `order` = ? WHERE `id` = ? AND `order` = ?"
        );
        // 人读文本不变：保留字裸名在展示里只是不够严谨，不影响执行
        assert!(
            out.sql.contains("UPDATE order SET order = 'new'"),
            "人读文本应保持轻量口径：{}",
            out.sql
        );

        // ② PG / SQLite / DuckDB 档：双引号——`MyCol` 裸写会被 PG 折叠成 `mycol`，列就找不到了
        let columns = vec!["id".to_string(), "MyCol".to_string()];
        let mut set = ChangeSet::new();
        set.upsert(change(0, 1, "old", "new"));
        let by_row = set.pending_by_row();
        let out = commit_updates_cells(
            "t",
            &key,
            &columns,
            &rows,
            None,
            &by_row,
            &BindColumns::plain(),
        )
        .unwrap();
        assert_eq!(
            out.statements[0].sql,
            "UPDATE \"t\" SET \"MyCol\" = ? WHERE \"id\" = ? AND \"MyCol\" = ?"
        );

        // ③ 内部引号字符双写（名字本身带引号时不会被提前闭合）
        assert_eq!(QuoteStyle::Double.quote("a\"b"), "\"a\"\"b\"");
        assert_eq!(QuoteStyle::Backtick.quote("a`b"), "`a``b`");

        // ④ 新增行 / 删行同一条口径
        let columns = vec!["id".to_string(), "select".to_string()];
        let locals = vec![LocalRow::new(3, vec!["9".to_string(), "x".to_string()])];
        let inserts = commit_inserts_rows(
            "t",
            &columns,
            &locals,
            &BindColumns::plain().with_quote(QuoteStyle::Backtick),
        )
        .unwrap();
        assert_eq!(
            inserts.statements[0].sql,
            "INSERT INTO `t` (`id`, `select`) VALUES (?, ?)"
        );
        let rows2 = crate::store::Rows::from_text(vec![vec!["9".to_string(), "x".to_string()]]);
        let deletes = commit_deletes_cells(
            "t",
            &key,
            &columns,
            &rows2,
            None,
            &BTreeSet::from([0usize]),
            &BindColumns::plain().with_quote(QuoteStyle::Backtick),
        )
        .unwrap();
        assert_eq!(deletes.statements[0].sql, "DELETE FROM `t` WHERE `id` = ?");
    }
}
