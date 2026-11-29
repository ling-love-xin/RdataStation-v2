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
use editor_model::ids::DocumentId;
use result_panel::changes::{row_copy_changes, CellChange};
use result_panel::export::{table_from_sql, RowKey};
use result_panel::rowset::{LocalRow, RowOp, RowRef};
use result_panel::store::ResultStore;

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

/// 【第 67 批】把指定格重置为**数据原值**（对齐 DBeaver `CMD_CELL_RESET`）：
/// `ResultSetViewer.fillEditMenu:3536` → `resetCellValue` → `ResultSetModel.resetCellValue:571-590`。
///
/// 口径照旧宿主 `crates/editor/src/view/host/exec/row_ops.rs:167-203`，两支：
/// - 底层行**已被标记删除** → 取消删除标记（行回到正常态）；
/// - 否则从变更集移除这一格 —— 网格显示自动回落到 `entry.rows` 里的原值。
///
/// 不碰撤销栈（旧实现同口径：DBeaver 的 `resetCellValue` 也直接改行状态 / 回写值，
/// 不走 undo context）。本地行格 / 数组子行没有「重置这一格」（它们不落变更集）→ 静默不动作。
///
/// `component_col` 是**组件列**（含行号槽，数据格从 1 起），与面板 `BeginEditCellAt` 同口径；
/// `reference` 是面板网格把视图行翻译回的 [`RowRef`]（排序 / 筛选后的视图行不能直接当数据行）。
pub fn reset_cell(
    store: &mut ResultStore,
    document: &DocumentId,
    reference: RowRef,
    component_col: usize,
) -> bool {
    // 行号槽不是数据格（与面板侧 `begin_edit_cell_at` 同一条门控）
    let Some(column) = component_col.checked_sub(1) else {
        return false;
    };
    let active = store.active_index(document).unwrap_or(0);
    match reference {
        RowRef::Data(ix) => {
            if store
                .local_rows(document, active)
                .is_some_and(|set| set.is_deleted(ix))
            {
                let mut unmarked = false;
                store.mutate_local_rows(document, active, |set| {
                    unmarked = set.unmark_deleted(ix);
                });
                return unmarked;
            }
            let mut reset = false;
            store.mutate_change_set(document, active, |changes| {
                reset = changes.remove(ix, column);
            });
            reset
        }
        RowRef::Local(_) => false,
        RowRef::ArrayChild { .. } => false,
    }
}

/// 【#28-B3】撤销一步：**组合语义**——格级 `EditHistory` 非空先走格级，栈空再走行级 `RowHistory`。
///
/// 口径照旧宿主 `crates/editor/src/view/host/exec/edit_cmds.rs:575-611`（格级）与
/// `row_ops.rs:328-376`（行级），两栈互不混栈：
/// - 格级：弹出栈顶一步 → 取该格**数据原值**（`entry.rows`，网格里就是原值）→
///   恢复值等于原值就从变更集移除（这条变更不存在了），否则把这条的 `edited` 改成恢复值；
/// - 行级：`RowOp` 四支各自的逆操作（新增 / 复制 → 移除本地行；删除底层行 → 取消标记；
///   删除本地行 → 凭快照恢复）。
///
/// 行 / 列越界（结果集被换过、数据没了）→ 不写回，返回 `false`。返回是否真的改了存储。
pub fn undo_edit(store: &mut ResultStore, document: &DocumentId) -> bool {
    let active = store.active_index(document).unwrap_or(0);
    let cell_can_undo = store
        .history(document, active)
        .is_some_and(|history| history.can_undo());
    if cell_can_undo {
        // 从历史栈弹出一步（在 `mutate_history` 闭包里取，避免跨闭包借用冲突）
        let mut step = None;
        store.mutate_history(document, active, |history| step = history.undo());
        let Some(change) = step else {
            return false;
        };
        let Some(original_value) = store
            .active(document)
            .and_then(|entry| entry.rows.get(change.row))
            .and_then(|row| row.get(change.column))
            .cloned()
        else {
            return false;
        };
        return store.mutate_change_set(document, active, |changes| {
            if change.original == original_value {
                changes.remove(change.row, change.column);
            } else {
                changes.upsert(CellChange::pending(
                    change.row,
                    change.column,
                    original_value,
                    change.original,
                ));
            }
        });
    }
    let mut op = None;
    store.mutate_row_history(document, active, |history| op = history.undo());
    let Some(op) = op else {
        return false;
    };
    match op {
        RowOp::InsertLocal { local_id, .. } | RowOp::DuplicateLocal { local_id, .. } => {            store.mutate_local_rows(document, active, |set| {
                set.remove_local(local_id);
            });
        }
        RowOp::DeleteData(ix) => {
            store.mutate_local_rows(document, active, |set| {
                set.unmark_deleted(ix);
            });
        }
        RowOp::RemoveLocal {
            local_id, cells, ..
        } => {
            store.mutate_local_rows(document, active, |set| {
                set.push_local(LocalRow::new(local_id, cells));
            });
        }
    }
    true
}

/// 【#28-B3】重做一步：与 [`undo_edit`] 对称（格级栈优先，空走行级栈）。
///
/// 口径照旧宿主 `edit_cmds.rs:614-648` / `row_ops.rs:379-428`。重做只恢复动作本身，
/// 不回格编辑状态（本地行格编辑不进栈，旧实现同口径）。
pub fn redo_edit(store: &mut ResultStore, document: &DocumentId) -> bool {
    let active = store.active_index(document).unwrap_or(0);
    let cell_can_redo = store
        .history(document, active)
        .is_some_and(|history| history.can_redo());
    if cell_can_redo {
        let mut step = None;
        store.mutate_history(document, active, |history| step = history.redo());
        let Some(change) = step else {
            return false;
        };
        let Some(original_value) = store
            .active(document)
            .and_then(|entry| entry.rows.get(change.row))
            .and_then(|row| row.get(change.column))
            .cloned()
        else {
            return false;
        };
        return store.mutate_change_set(document, active, |changes| {
            if change.edited == original_value {
                changes.remove(change.row, change.column);
            } else {
                changes.upsert(CellChange::pending(
                    change.row,
                    change.column,
                    original_value,
                    change.edited,
                ));
            }
        });
    }
    let mut op = None;
    store.mutate_row_history(document, active, |history| op = history.redo());
    let Some(op) = op else {
        return false;
    };
    match op {
        // 重做只恢复动作本身：新增行恢复成空行（格编辑不进栈）
        RowOp::InsertLocal { local_id, .. } => {
            store.mutate_local_rows(document, active, |set| {
                set.push_local(LocalRow::new(local_id, Vec::new()));
            });
        }
        RowOp::DuplicateLocal {
            local_id, snapshot, ..
        } => {
            store.mutate_local_rows(document, active, |set| {
                set.push_local(LocalRow::new(local_id, snapshot));
            });
        }
        RowOp::DeleteData(ix) => {
            store.mutate_local_rows(document, active, |set| {
                set.mark_deleted(ix);
            });
        }
        RowOp::RemoveLocal { local_id, .. } => {
            store.mutate_local_rows(document, active, |set| {
                set.remove_local(local_id);
            });
        }
    }
    true
}

/// 【第 68 批】新增一条本地空行（对齐旧 `row_ops.rs:15-50` 的 `insert_local_row`）。
///
/// 只落本地叠加层 + 行级历史，不下发 INSERT、不进格级变更集。
/// `anchor` 是选中行的身份——视图行必须先由宿主用 delegate `reference_of` 翻译，
/// 排序 / 筛选后的视图行不能当数据行。锚点只作为历史元信息留档：只有 `RowRef::Data(ix)`
/// 记 `Some(ix)`，本地行 / 数组子行 / 无选中一律 `None`（本期落点始终在末尾区段）。
/// 无活动结果集 → 不动作。
pub fn insert_row(store: &mut ResultStore, document: &DocumentId, anchor: Option<RowRef>) -> bool {
    let active = store.active_index(document).unwrap_or(0);
    let Some(columns) = store.active(document).map(|entry| entry.columns.len()) else {
        return false;
    };
    let anchor_data = match anchor {
        Some(RowRef::Data(ix)) => Some(ix),
        Some(RowRef::Local(_)) | Some(RowRef::ArrayChild { .. }) | None => None,
    };
    let mut local_id = 0u64;
    let pushed = store.mutate_local_rows(document, active, |set| {
        local_id = set.next_id();
        set.push_local(LocalRow::new(local_id, vec![String::new(); columns]));
    });
    if !pushed {
        return false;
    }
    store.mutate_row_history(document, active, |history| {
        history.push(RowOp::InsertLocal {
            local_id,
            anchor: anchor_data,
        });
    });
    true
}

/// 【第 68 批】把一条行复制成本地行（对齐旧 `row_ops.rs:52-101` 的 `duplicate_local_row`）。
///
/// 底层行取 `entry.rows` 全量快照，本地行取本地 cells 快照；数组子行是展示行、不是数据行
/// → 不动作（旧实现的早退门控）。返回是否真的新增。
pub fn duplicate_row(store: &mut ResultStore, document: &DocumentId, reference: RowRef) -> bool {
    if reference.is_array_child() {
        return false;
    }
    let active = store.active_index(document).unwrap_or(0);
    let snapshot: Vec<String> = match reference {
        RowRef::Data(ix) => store
            .active(document)
            .and_then(|entry| entry.rows.get(ix))
            .cloned()
            .unwrap_or_default(),
        RowRef::Local(id) => store
            .local_rows(document, active)
            .and_then(|set| set.local_row(id))
            .map(|row| row.cells.clone())
            .unwrap_or_default(),
        // 已在函数开头早退，这里只是穷举兜底
        RowRef::ArrayChild { .. } => Vec::new(),
    };
    let anchor = match reference {
        RowRef::Data(ix) => Some(ix),
        RowRef::Local(_) | RowRef::ArrayChild { .. } => None,
    };
    let mut local_id = 0u64;
    let pushed = store.mutate_local_rows(document, active, |set| {
        local_id = set.next_id();
        set.push_local(LocalRow::new(local_id, snapshot.clone()));
    });
    if !pushed {
        return false;
    }
    store.mutate_row_history(document, active, |history| {
        history.push(RowOp::DuplicateLocal {
            local_id,
            source: reference,
            snapshot,
            anchor,
        });
    });
    true
}

/// 【第 68 批】删除一条行（对齐旧 `row_ops.rs:103-150` 的 `delete_local_row`）。
///
/// 底层行只打删除标记（可撤销恢复）；已标删的行不重复入栈（撤销栈里不出现重复动作）；
/// 本地行直接移除、凭 cells 快照入栈（撤销时能原样恢复）；数组子行不可删（它不是数据行）。
pub fn delete_row(store: &mut ResultStore, document: &DocumentId, reference: RowRef) -> bool {
    let active = store.active_index(document).unwrap_or(0);
    match reference {
        RowRef::Data(ix) => {
            let already = store
                .local_rows(document, active)
                .is_some_and(|set| set.is_deleted(ix));
            if already {
                return false;
            }
            let marked = store.mutate_local_rows(document, active, |set| set.mark_deleted(ix));
            if !marked {
                return false;
            }
            store.mutate_row_history(document, active, |history| {
                history.push(RowOp::DeleteData(ix));
            });
            true
        }
        RowRef::Local(id) => {
            let mut removed: Option<LocalRow> = None;
            store.mutate_local_rows(document, active, |set| {
                removed = set.remove_local(id);
            });
            let Some(row) = removed else {
                return false;
            };
            store.mutate_row_history(document, active, |history| {
                history.push(RowOp::RemoveLocal {
                    local_id: id,
                    cells: row.cells.clone(),
                    anchor: None,
                });
            });
            true
        }
        RowRef::ArrayChild { .. } => false,
    }
}

/// 【第 68 批】把相邻行的值逐格复制到目标行（对齐旧 `row_ops.rs:205-324` 的
/// `copy_row_values_from_adjacent`，DBeaver `cmd_copyRowValues`）。
///
/// 与 [`duplicate_row`] 的区别：那条**新增**一条本地行；这条逐格**改写现有行**——
/// 底层行走变更集（原值取库里那一份，可撤销、可提交），本地行走快照（不进变更集 / 撤销栈）。
/// 「源行是哪一行」由宿主按视图行 ±1 算出并翻译成 `RowRef` 再传进来（本函数不认视图行）。
/// 门控：源行取不到值、目标行被标删、列数为 0 都静默不写（旧实现 `break` 同口径）。
/// 返回真正写进的格数。
pub fn copy_row_values(
    store: &mut ResultStore,
    document: &DocumentId,
    target: RowRef,
    source: RowRef,
) -> usize {
    let active = store.active_index(document).unwrap_or(0);
    let columns = store
        .active(document)
        .map(|entry| entry.columns.len())
        .unwrap_or(0);
    let source_cells: Vec<String> = match source {
        RowRef::Data(ix) => store
            .active(document)
            .and_then(|entry| entry.rows.get(ix))
            .cloned()
            .unwrap_or_default(),
        RowRef::Local(id) => store
            .local_rows(document, active)
            .and_then(|set| set.local_row(id))
            .map(|row| row.cells.clone())
            .unwrap_or_default(),
        RowRef::ArrayChild { .. } => Vec::new(),
    };
    if columns == 0 || source_cells.is_empty() {
        return 0;
    }
    match target {
        RowRef::Data(ix) => {
            // 被标记删除的底层行不再改值（撤销删除后才恢复，与行级动作同一门控）
            if store
                .local_rows(document, active)
                .is_some_and(|set| set.is_deleted(ix))
            {
                return 0;
            }
            let target_cells: Vec<String> = store
                .active(document)
                .and_then(|entry| entry.rows.get(ix))
                .cloned()
                .unwrap_or_default();
            // 写哪几格由纯函数算（`changes::row_copy_changes` 自带用例）：已改过的格展示值
            // 取集合里的 `edited`、原值仍取库里那份；值本来就一样的格不写。
            let writes: Vec<CellChange> = store
                .change_set(document, active)
                .map(|changes| row_copy_changes(ix, &target_cells, &source_cells, changes))
                .unwrap_or_default();
            if writes.is_empty() {
                return 0;
            }
            let count = writes.len();
            let applied = store.mutate_change_set(document, active, |changes| {
                for change in &writes {
                    changes.upsert(change.clone());
                }
            });
            if !applied {
                return 0;
            }
            store.mutate_history(document, active, |history| {
                for change in writes {
                    history.push(change);
                }
            });
            count
        }
        RowRef::Local(id) => {
            // 本地行：只写回快照，不进变更集 / 撤销栈（#28-B4 拍板口径）
            let mut count = 0;
            store.mutate_local_rows(document, active, |set| {
                let Some(row) = set.local_row_mut(id) else {
                    return;
                };
                for column in 0..columns.min(source_cells.len()) {
                    let Some(cell) = row.cells.get_mut(column) else {
                        continue;
                    };
                    let edited = source_cells[column].clone();
                    if *cell != edited {
                        *cell = edited;
                        count += 1;
                    }
                }
            });
            count
        }
        RowRef::ArrayChild { .. } => 0,
    }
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
