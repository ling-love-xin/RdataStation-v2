// 责任: SQL 结果区的编辑判据与行定位探测（M6a-3-6-2 判据 / M6a-3-6-3 主键探测）——
//       旧 `editor::exec::editability` 的判据搬到新栈，但只搬**输入已经可得**的闸；
//       输入不可得的闸不伪造、如实留到写库切片一起接。
//
// 归属（2026-11-29 复核，纠正「行编辑归 M7-6」的过宽归类）：
//   - 编辑的表现层与状态层**都在结果集模块自己**（`result_panel`）：
//     `grid/edit.rs`（双击进编辑 / 类型校验 / `can_edit_cell`）、
//     `changes.rs`（`ChangeSet` / `EditHistory` / `commit_updates_rows` 生成 UPDATE 文本 /
//     `CommitUpdates.per_line` 逐条影响行号映射 / 冲突标记）、
//     `store::ResultStore` 的 `changes` / `history` / `locals` 槽（变更集 / 撤销栈 / 本地行）；
//     面板连 `ResultSyncInput` 的 `editable` / `dirty` / `pending_changes` / `can_undo` 都定义好了。
//   - 宿主（本 crate）只负责三件事，一件都不能省：
//     1. 给出「能不能编辑」的判据输入（通道 / 项目锁 / 文档只读 / 行定位依据）——本模块；
//     2. 把网格提交钩子接到存储的变更集（纯内存，不写库）——`editor_result_view` 的装配；
//     3. 点「提交」时把 UPDATE 发出去并回投逐条影响行数（M6a-3-6-4，未做）。
//
// 为什么判据必须由宿主给：面板手里没有通道 / 项目锁 / 文档只读这三件事的权威值，
// 它只有表格状态；判据分散写两份就是界面行为分叉（旧模块头注释的原话）。

use editor_model::channel::ExecChannel;
use result_panel::export::{table_from_sql, RowKey};

/// 判据输入（宿主每次投影前重算；都是渲染路径上现成的快照，不做 I/O）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EditInputs {
    /// 这份结果是在哪一档通道上跑出来的
    pub channel: ExecChannel,
    /// 项目只读锁（工作台标题栏的锁）
    pub project_read_only: bool,
    /// 文档只读（查看历史快照 / 分析资源锁定 / 大文件预览这类查看态）
    pub editor_read_only: bool,
    /// 连接只读（连接策略 / 项目锁——旧实现 `ReadOnly{editor,connection}` 的第二维）
    ///
    /// 与 [`Self::project_read_only`] 分开保留而不是合并：旧 `core/model.rs:130-143`
    /// 明确写了「两维不可合并」（编辑器维可单独放开、连接维不行），合并会把
    /// 「连接只读但编辑器可写」这种合法组合变成写库事故。
    pub connection_read_only: bool,
}

impl Default for EditInputs {
    fn default() -> Self {
        Self {
            channel: ExecChannel::default(),
            project_read_only: false,
            editor_read_only: false,
            connection_read_only: false,
        }
    }
}

impl EditInputs {
    pub fn new(channel: ExecChannel) -> Self {
        Self {
            channel,
            ..Default::default()
        }
    }

    pub fn project_read_only(mut self, yes: bool) -> Self {
        self.project_read_only = yes;
        self
    }

    pub fn editor_read_only(mut self, yes: bool) -> Self {
        self.editor_read_only = yes;
        self
    }

    pub fn connection_read_only(mut self, yes: bool) -> Self {
        self.connection_read_only = yes;
        self
    }
}

/// 编辑被拦的原因（只报第一条；文案给界面展示）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditGate {
    /// 当前执行通道不允许写源库（加速 / 联邦档是只读挂载）
    ChannelReadOnly,
    /// 项目为只读模式（标题栏的锁）
    ProjectReadOnly,
    /// 文档为只读（查看态）
    EditorReadOnly,
    /// 连接为只读（连接策略 / 项目锁）：写回会把变更写进只读库
    ConnectionReadOnly,
    /// 这份结果没有行定位依据（主键 / 唯一键）：写回会定位不到行、甚至改错行
    NoRowKey,
    /// 列越界
    ColumnMissing,
}

impl EditGate {
    /// 界面文案（工具栏 / 双击后的提示都读它）
    pub fn reason(self) -> &'static str {
        match self {
            Self::ChannelReadOnly => "当前通道为只读副本，写回需切回源库通道",
            Self::ProjectReadOnly => "项目为只读模式，不能写回数据库",
            Self::EditorReadOnly => "当前文档为只读（查看态），不能编辑结果",
            Self::ConnectionReadOnly => "连接为只读，不能写回数据库",
            Self::NoRowKey => "这份结果没有主键/唯一键，无法定位要更新的行",
            Self::ColumnMissing => "列不存在",
        }
    }
}

/// 单元格编辑判据：`Ok(())` 或第一条过不去的 `Err(EditGate)`
///
/// 参数是宿主手里现成的快照（渲染路径可调，不做 I/O）：
/// - `inputs`：通道 / 项目锁 / 文档只读 / 连接只读四档
/// - `key`：这份结果的行定位依据（[`RowKey`] 由 `ResultEntry::row_key` 算：
///   主键列里**结果集真选中的那几列**，一列都没选中也是 `None` → 整表只读）
/// - `columns_len`：结果列数（判列越界）
/// - `column`：目标列下标（0 = 第一数据列）
///
/// 口径与旧 `editability.rs:72/102` 一致，闸序照旧 `submit_pending_changes` 的复核顺序：
/// 通道 → 项目只读 → 编辑器只读 → **连接只读** → 无定位键 → 列越界。
///
/// `connection_read_only` 的输入源（2026-11-29 实证，纠正 3-6-2 的「缺一闸」判断）：
/// 旧栈里这一维的真实写入点在生产代码中**不存在**——`ReadOnly::both()` 只出现在定义与
/// 测试，`connection: true` 只在 `status_bar.rs` 的示例里；`read_only_flags`
/// （`editor_body.rs:187-196`）把它算成 `document.connection || project_read_only`，
/// 而 `document.connection` 恒 `false`，故**旧行为里连接只读 = 项目只读**。
/// 新栈装配照此填（`connection_read_only = project_read_only`），语义位仍独立保留：
/// 将来连接策略位落地时只改装配、不动判据。
pub fn cell_editable(
    inputs: &EditInputs,
    key: Option<&RowKey>,
    columns_len: usize,
    column: usize,
) -> Result<(), EditGate> {
    if !inputs.channel.allows_source_writes() {
        return Err(EditGate::ChannelReadOnly);
    }
    if inputs.project_read_only {
        return Err(EditGate::ProjectReadOnly);
    }
    if inputs.editor_read_only {
        return Err(EditGate::EditorReadOnly);
    }
    if inputs.connection_read_only {
        return Err(EditGate::ConnectionReadOnly);
    }
    if key.is_none() {
        return Err(EditGate::NoRowKey);
    }
    if columns_len == 0 || column >= columns_len {
        return Err(EditGate::ColumnMissing);
    }
    Ok(())
}

/// 入口级判据：这份结果**整体**能不能编辑（工具栏 / 双击入口看它）
///
/// 与 [`cell_editable`] 同源，只是不针对某一列：列数为 0（失败 / 无网格）也算不能编辑。
pub fn result_editable(inputs: &EditInputs, key: Option<&RowKey>, columns_len: usize) -> bool {
    cell_editable(inputs, key, columns_len, 0).is_ok()
}

/// 主键探测（M6a-3-6-3）：从结果 SQL 回推来源表，问端口要这张表的主键列。
///
/// `probe` 的参数是 `(连接 id, 裸表名)`，返回该表的主键列名（复合键按定义顺序）；
/// 端口实现那边过滤 `ColumnInfo::primary_key`——**没有主键就返回 `None`，不拿唯一索引猜**。
///
/// 三级前置任一不满足就 `None`，每级都是「不猜」而不是「尽量凑」：
/// 1. `table_from_sql` 抽得出表名（词法级 `FROM`；`SELECT 1` / 多表 JOIN 抽不出 → 不探）；
/// 2. 条目录了来源连接（没连过库的结果没有可问的连接 → 不探）；
/// 3. 端口给的列里至少有一列标了主键（否则没有行定位依据）。
///
/// 探测本身不做 I/O：`MetadataPort::columns` 读的是导航缓存快照，未命中返回空
/// （加载是后台的事，下一次事件路径再探），所以这里没有「等加载」的分支。
pub fn probe_key_columns(
    sql: &str,
    connection: Option<&str>,
    probe: &dyn Fn(&str, &str) -> Option<Vec<String>>,
) -> Option<Vec<String>> {
    let table = table_from_sql(sql)?;
    let connection = connection?;
    probe(connection, &table)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key() -> RowKey {
        RowKey::single("id")
    }

    #[test]
    fn source_channel_with_a_row_key_is_editable() {
        let inputs = EditInputs::new(ExecChannel::Source);
        assert_eq!(cell_editable(&inputs, Some(&key()), 3, 2), Ok(()));
        assert!(result_editable(&inputs, Some(&key()), 3));
    }

    #[test]
    fn accelerated_and_federated_channels_are_read_only() {
        for channel in [ExecChannel::Accelerated, ExecChannel::Federated] {
            let inputs = EditInputs::new(channel);
            assert_eq!(
                cell_editable(&inputs, Some(&key()), 3, 0),
                Err(EditGate::ChannelReadOnly)
            );
        }
    }

    #[test]
    fn project_lock_and_document_read_only_both_block_editing() {
        let locked = EditInputs::new(ExecChannel::Source).project_read_only(true);
        assert_eq!(
            cell_editable(&locked, Some(&key()), 3, 0),
            Err(EditGate::ProjectReadOnly)
        );

        let viewing = EditInputs::new(ExecChannel::Source).editor_read_only(true);
        assert_eq!(
            cell_editable(&viewing, Some(&key()), 3, 0),
            Err(EditGate::EditorReadOnly)
        );
    }

    #[test]
    fn a_result_without_a_row_key_is_read_only() {
        let inputs = EditInputs::new(ExecChannel::Source);
        assert_eq!(cell_editable(&inputs, None, 3, 0), Err(EditGate::NoRowKey));
        assert!(!result_editable(&inputs, None, 3));
    }

    #[test]
    fn the_column_must_exist() {
        let inputs = EditInputs::new(ExecChannel::Source);
        assert_eq!(
            cell_editable(&inputs, Some(&key()), 3, 3),
            Err(EditGate::ColumnMissing)
        );
        assert_eq!(result_editable(&inputs, Some(&key()), 0), false);
    }

    #[test]
    fn the_first_failing_gate_is_reported() {
        // 通道只读 + 项目锁 + 无主键：只报第一条（用户改掉最上面那条就够）
        let inputs = EditInputs::new(ExecChannel::Federated)
            .project_read_only(true)
            .editor_read_only(true);
        assert_eq!(
            cell_editable(&inputs, None, 0, 5),
            Err(EditGate::ChannelReadOnly)
        );
    }

    // ---- 主键探测（3-6-3）----

    fn probe_returning(keys: Option<Vec<String>>) -> impl Fn(&str, &str) -> Option<Vec<String>> {
        move |_conn: &str, _table: &str| keys.clone()
    }

    #[test]
    fn a_single_table_select_on_a_connection_gets_its_primary_key() {
        let got = probe_key_columns(
            "SELECT id, name FROM orders",
            Some("c-orders"),
            &probe_returning(Some(vec!["id".to_string()])),
        );
        assert_eq!(got, Some(vec!["id".to_string()]));
    }

    #[test]
    fn a_select_without_a_source_table_is_not_probed() {
        // `SELECT 1` 没有 FROM：抽不出表就不探（连端口都不该被问到）
        let calls = std::cell::Cell::new(0);
        let probe = |_conn: &str, _table: &str| {
            calls.set(calls.get() + 1);
            Some(vec!["id".to_string()])
        };
        assert_eq!(probe_key_columns("SELECT 1", Some("c"), &probe), None);
        assert_eq!(calls.get(), 0);
    }

    #[test]
    fn a_result_without_a_connection_is_not_probed() {
        // 结果没记来源连接（没连库跑出来 / 手工造的结果）：没有可问的连接
        let calls = std::cell::Cell::new(0);
        let probe = |_conn: &str, _table: &str| {
            calls.set(calls.get() + 1);
            Some(vec!["id".to_string()])
        };
        assert_eq!(
            probe_key_columns("SELECT id FROM orders", None, &probe),
            None
        );
        assert_eq!(calls.get(), 0);
    }

    #[test]
    fn a_table_without_a_primary_key_stays_read_only() {
        // 表存在但没有主键：端口给 `None`，探测如实返回空（不拿唯一索引 / 全列凑）
        let got = probe_key_columns("SELECT id FROM orders", Some("c"), &probe_returning(None));
        assert_eq!(got, None);
    }
}
