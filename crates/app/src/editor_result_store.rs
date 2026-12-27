// 责任: app 侧结果存储宿主——把新栈回执（`Envelope`）落进按文档分槽的 `ResultStore`，
//       并如实报告"落了什么、落在第几槽"；非表格 / 失败 / 写回回执同时追加进按文档的累积
//       `OutputLog`（刀 4）。迁移期另留一份旧覆盖卡 `Captured`（仅旧 `EditorOutputHost` 读，
//       刀 4c 随两套 Host 合一删除）。不碰 UI、不碰执行。
//
// 边界：
//   - 只有成功表格进结果槽（与 `editor_result::entry_of` 同一形态口径）；
//   - 主查询失败不占结果标签条，与流 / 富输出 / 提示 / 取消一样留成 `Captured` 消息卡，
//     上一次成功网格保留为标签（续取失败与 K9b 重读失败另有保留分支，见 `record`）；
//     两种样子各自留存、都不覆盖对方：`latest()` 记「最后一次回执是网格还是卡片」，
//     由宿主按它选——同一份 SQL 文档的提示不该顺手抹掉上一次的网格；
//   - 事实档本切片统一落 `None`：`editor_model` 是零依赖层、信封里没有 arrow 帧，
//     回执事实帧随执行通道的 `QueryData` 迁移后再接（M6a-3-5 起）；
//   - **取段失败（`Append` + 失败）不入槽**：`ResultStore` 同口径跳过，这里如实报 `Skipped`，
//     旧结果原样保留——不能因为"再抓失败"清掉用户已经拿到的行；
//   - 落位不重判：`Replace` / `NewSet` / `Append` 直接读 `ExecMeta::placement`，
//     宿主不替执行端猜"这条该替换还是新开"；
//   - 投影到面板（`ResultSyncInput` / `ResultPanel::sync`）在 `editor_result_view::sync_input`，
//     由 `EditorResultHost` 在事件路径调用；本文件只管"落库"，不碰 UI。

use std::collections::HashMap;

use editor_model::ids::DocumentId;
use editor_model::result::{Envelope, Outcome, Placement, ResultKind};
use result_panel::store::{CountState, ResultEntry, ResultStore};

use crate::editor_result::{entry_of, placement_of};
use crate::editor_workspace::{LogSource, OutputLevel, OutputLog, SlotId};

/// 一次回执的落库结果（调用方据此决定刷新哪块界面，不靠"没报错就算成功"）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Recorded {
    /// 表格入槽（含写语句：影响行数走 `affected_rows`，网格为空）
    Table { sets: usize, active: usize },
    /// 留成一张消息快照（流 / 富输出 / 提示 / 取消 / 主查询失败）：不占结果标签条，等宿主画卡片
    Output { kind: ResultKind },
    /// 什么都没留下（取段失败被保留分支拦下）
    Skipped,
    /// 【K9b】写回后的重读失败：结果槽**没被覆盖**（旧结果与叠加层原样保留），
    /// 该结果集里 `stale` 条已提交的格被转成「可能已过期」。调用方据此提示并让用户手动重跑。
    RefreshStale { stale: usize },
    /// 写回语句的回执（`Placement::NoSet`，**不落槽**）
    ///
    /// `ok` = 这批写成功（失败回执一律按 conflict 回投）；`marked` = 变更集真的在、
    /// 标记已落（没在途登记 / 变更集已被替换掉时为 `false`，调用方据此只显示提示）。
    Commit { ok: bool, marked: bool },
    /// 「统计行数」的回执（`Placement::Count`，**不落槽**）
    ///
    /// `rows` = 计出来的总行数；`None` = 没计出来（原因已经记在槽位的 `CountState::Failed`
    /// 上，投影时由 `sync_input` 读出进状态提示），或回执到时那份结果已经没了。
    /// 只放一个 `Option<u64>` 是为了保住本枚举的 `Copy`——失败原文不该在这里再存一份。
    Count { rows: Option<u64> },
    /// 「分组」重查的回执（`Placement::Grouping`，**不落槽**）
    ///
    /// `ok` = 分组查成功了（表格走面板的 `set_group_projection`，失败走 `clear_group_projection`）。
    /// 存储层只报结局：分组投影是面板态，不在这里留副本——留着就会出现「两个分组视图谁对」。
    Grouped { ok: bool },
}

/// 非表格回执的留存：卡片要的全部（正文 + 耗时）
///
/// 只存 `Outcome` 与耗时，不存 `Envelope`：信封里的 handle / 伴随信息是执行期属性，
/// 卡片只回答"这次跑出了什么、花了多久"。
#[derive(Debug, Clone, PartialEq)]
pub struct Captured {
    pub outcome: Outcome,
    /// 跑完花了多久（驱动给不出就 `None`，不编 0）
    pub elapsed_ms: Option<u64>,
}

impl Captured {
    /// 形态（卡片顶栏的标签取它）
    pub fn kind(&self) -> ResultKind {
        self.outcome.kind()
    }

    /// 状态行：`Outcome::summary` + 耗时（没有耗时就不带"0 ms"）
    pub fn note(&self) -> String {
        match self.elapsed_ms {
            Some(ms) => format!("{} · {} ms", self.outcome.summary(), ms),
            None => self.outcome.summary(),
        }
    }
}

/// 某文档「最后一次回执」的样子（宿主据此决定画网格还是卡片）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Latest {
    /// 成功表格进了结果槽：网格才是当前样子
    Table,
    /// 流 / 富输出 / 提示 / 取消：卡片才是当前样子
    Card,
}

/// 一次写回提交的在途登记（提交已发出、回执还没回来）
///
/// 为什么由存储层持而不是网关持：回执由 [`EditorResultStore::record`] 收，回投标记要在
/// 同一把锁里完成（否则「回执到了、变更集被另一次执行替换掉」的窗口里会标错槽）。
/// 旧实现把同一份信息放在宿主 `commit_in_flight`（`editor_body.rs:312-317`），只是那时
/// 回执走的是另一条队列（`drain_commit_notes`）；新栈回执与查询回执同源，只能由存储认领。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitInFlight {
    /// 哪份文档（回执按文档认领，别的文档的回执不动它）
    pub document: DocumentId,
    /// 提交的是第几份结果集（回投标记要落回同一槽）
    pub set_index: usize,
    /// 每条 `UPDATE` 对应的 `(数据行号, 变更列)`——逐格回投的依据
    pub per_line: Vec<(usize, Vec<usize>)>,
    /// 每条 `INSERT` 对应的**本地行 id**（M7-2：写成功后凭它把本地行从叠加层摘掉，
    /// 不按行号——行号会随插入移位，且本地行本来就没有库里的行号）
    pub inserts: Vec<u64>,
    /// 每条 `DELETE` 对应的**数据行号**（M7-2：写成功后删除标记保留——它表达的正是
    /// 「库里这行没了」，清掉会让被删的行重新出现）
    pub deletes: Vec<usize>,
    /// 因键值 NULL / 整行为空被跳过的行数（提交了但没写；状态栏据此提示）
    pub skipped: usize,
}

/// 结果存储宿主：一份 `ResultStore` + 回执写入口径
#[derive(Debug, Default)]
pub struct EditorResultStore {
    store: ResultStore,
    /// 非表格回执，按文档一份（最后一次回执决定卡片内容）
    ///
    /// 【刀 4 迁移期】旧覆盖卡，仅 `EditorOutputHost` 单卡档与旧测试读取；累积事实已改由
    /// [`Self::logs`] 承担，待输出页合表（刀 4c）随 `last` 一并删除，不做长期双轨。
    outputs: HashMap<DocumentId, Captured>,
    /// 最后一次回执的样子（网格与卡片的先后由它定，不靠时间戳猜）
    ///
    /// 【刀 4 迁移期】随旧覆盖卡一并在刀 4c 删除；活动页权威将归 `WorkspaceSlots`。
    last: HashMap<DocumentId, Latest>,
    /// 累积输出日志（方案甲，刀 4）：失败 / 非表格回执 / 续取错误 / 重读失败按序追加，
    /// 环形上限与清空语义见 [`OutputLog`]；Tab 存活期内存态，不持久化。
    logs: HashMap<DocumentId, OutputLog>,
    /// 在途写回提交（同一时刻只允许一条：并发提交会让「哪批标了 committed」说不清）
    commit: Option<CommitInFlight>,
}

impl EditorResultStore {
    pub fn new() -> Self {
        Self {
            store: ResultStore::new(),
            outputs: HashMap::new(),
            last: HashMap::new(),
            logs: HashMap::new(),
            commit: None,
        }
    }

    /// 收下一次执行的回执（消费式：信封整体 move 进存储 / 条目，不再整集克隆）
    ///
    /// 返回 `(落库结果, 未消费的信封)`：唯一退回信封的是分组回执——它不落槽，
    /// 表格要交给面板的分组页（见 `editor_result_view::apply_group_reply`），
    /// 存储不能既消费它又把它交出去。
    pub fn record(&mut self, envelope: Envelope) -> (Recorded, Option<Envelope>) {
        // 「分组」重查的回执（`Grouping`）：不落槽，表格由宿主交给面板的分组页
        if envelope.meta().placement == Placement::Grouping {
            let ok = !matches!(envelope.outcome(), Outcome::Error(_));
            return (Recorded::Grouped { ok }, Some(envelope));
        }
        // 「统计行数」的回执（`Count`）：不落槽，只把首格数字记到那份结果上
        if envelope.meta().placement == Placement::Count {
            return (self.record_count(&envelope), None);
        }
        // 写回语句的回执（`NoSet`）：不落任何结果槽，只回投变更集标记（3-6-4）；
        // 写回成败同样累积进输出日志（网格写回不产结果网格，否则日志里没有它的痕迹）。
        if envelope.meta().placement == Placement::NoSet {
            let recorded = self.record_commit(&envelope);
            self.push_write_receipt_log(&envelope);
            return (recorded, None);
        }
        // placement 是 Copy，下面多处错误分流都要先看它（消费信封前取出）
        let placement = envelope.meta().placement;
        let is_error = matches!(envelope.outcome(), Outcome::Error(_));

        // 非表格、非错误形态（提示 / 流 / 富输出 / 取消）：留消息卡（消费式：`outcome`
        // 整个 move 进快照）。**不清结果槽**——同一份 SQL 文档的提示（"影响 0 行"）不该
        // 顺手抹掉上一次的网格；"该看谁"由 `latest()` 回答，由宿主自己选。
        if !is_error && !matches!(envelope.outcome(), Outcome::Table(_)) {
            let (document, elapsed_ms, outcome, _) = envelope.into_parts();
            let (level, text) = Self::log_entry_for_outcome(&outcome);
            self.push_log(&document, level, LogSource::ExecReceipt, text, None);
            let kind = outcome.kind();
            self.outputs
                .insert(document.clone(), Captured { outcome, elapsed_ms });
            self.last.insert(document, Latest::Card);
            return (Recorded::Output { kind }, None);
        }

        // 续取（Append）失败：已取回的段与旧网格原样保留，不进消息卡、不覆盖槽位，
        // 沿用 `Skipped` 口径（续取错误由分页/续取链路自己提示）。
        if is_error && placement == Placement::Append {
            // 续取失败不覆盖已取回的段与旧网格，只在输出日志记一条警告（Warn 不抢焦点）。
            let document = envelope.document().clone();
            let text = match envelope.outcome() {
                Outcome::Error(reason) => reason.clone(),
                other => other.summary(),
            };
            self.push_log(
                &document,
                OutputLevel::Warn,
                LogSource::ExecReceipt,
                format!("续取失败，已保留当前结果：{text}"),
                None,
            );
            return (Recorded::Skipped, None);
        }

        // 【K9b】写回后的重读失败（`Replace` + 错误）：这份结果里还有「已写回、等着重读确认」
        // 的格时**不拿错误卡覆盖**——覆盖会把用户刚写成功的成果连同变更集一起清掉。
        // 只把那些格转成「可能已过期」，由泵推一句提示，让用户手动重跑确认。
        if is_error && placement == Placement::Replace {
            let document = envelope.document().clone();
            if let Some(index) = self.store.active_index(&document) {
                let stale = self
                    .store
                    .change_set(&document, index)
                    .map(|set| set.committed_count())
                    .unwrap_or(0);
                if stale > 0 {
                    self.store.mutate_change_set(&document, index, |set| {
                        set.mark_committed_stale();
                    });
                    self.push_log(
                        &document,
                        OutputLevel::Warn,
                        LogSource::ExecReceipt,
                        "写回后重读失败，相关单元格可能已过期，请手动重跑确认".to_string(),
                        None,
                    );
                    return (Recorded::RefreshStale { stale }, None);
                }
            }
        }

        // 主查询失败（NewSet / Replace / Analysis，且无 K9b 存量）：**不新增、不覆盖结果集
        // 标签**，错误只落消息卡；上一次成功的网格仍保留为结果标签，用户可切回。
        // 对齐 DBeaver：失败不占结果集槽，只在消息/输出区给原因。
        if is_error {
            let (document, elapsed_ms, outcome, _) = envelope.into_parts();
            let (level, text) = Self::log_entry_for_outcome(&outcome);
            self.push_log(&document, level, LogSource::ExecReceipt, text, None);
            let kind = outcome.kind();
            self.outputs
                .insert(document.clone(), Captured { outcome, elapsed_ms });
            self.last.insert(document, Latest::Card);
            return (Recorded::Output { kind }, None);
        }

        // 表格回执进槽；entry_of 会吃掉信封
        let Some(entry) = entry_of(envelope) else {
            return (Recorded::Skipped, None);
        };
        let document = entry.document.clone();
        let Some(placement) = placement_of(placement) else {
            return (Recorded::Skipped, None);
        };
        self.store.push(entry, placement, None);
        let Some(active) = self.store.active_index(&document) else {
            return (Recorded::Skipped, None);
        };
        // 落槽成功才算"最新是表格"：消息卡该让位给新网格
        self.outputs.remove(&document);
        self.last.insert(document.clone(), Latest::Table);
        let sets = self.store.set_count(&document);
        (Recorded::Table { sets, active }, None)
    }

    /// 「统计行数」的回执：不落槽，只把 `COUNT(*)` 的首格记到**当前选中**的那份结果上
    ///
    /// 为什么认领选中项而不是按 SQL 反查：用户点的就是当时选中那份的「统计行数」。
    /// 回执到时结果已被替换 / 文档已关 → 直接丢弃——把 A 的行数标到 B 头上，
    /// 比什么都不显示更糟。
    fn record_count(&mut self, envelope: &Envelope) -> Recorded {
        let document = envelope.document().clone();
        let Some(index) = self.store.active_index(&document) else {
            return Recorded::Count { rows: None };
        };
        let state = match envelope.outcome() {
            Outcome::Table(table) => {
                let first = table
                    .rows()
                    .first()
                    .and_then(|row| row.first())
                    .and_then(|cell| cell.as_text().trim().parse::<u64>().ok());
                match first {
                    Some(rows) => CountState::Known(rows),
                    None => CountState::Failed("计数回执里读不到一个整数".to_string()),
                }
            }
            Outcome::Error(text) => CountState::Failed(text.clone()),
            other => CountState::Failed(format!("没拿到计数回执（{}）", other.summary())),
        };
        let rows = match &state {
            CountState::Known(rows) => Some(*rows),
            CountState::Failed(_) => None,
        };
        self.store.set_count_state(&document, index, state);
        Recorded::Count { rows }
    }

    /// 登记一次在途写回提交（提交请求**已成功发出**之后调用；发不出去不要登记）
    ///
    /// 同一时刻只允许一条：旧实现在第二道防线就拒（「已有提交在进行中」），新栈在
    /// 宿主侧同样先看 `commit_in_flight()`，这里再覆盖一次是防两处竞态都漏。
    pub fn begin_commit(&mut self, in_flight: CommitInFlight) {
        self.commit = Some(in_flight);
    }

    /// 当前在途提交（没有则 `None`；宿主据此把「提交变更」置灰）
    pub fn commit_in_flight(&self) -> Option<&CommitInFlight> {
        self.commit.as_ref()
    }

    /// 写回语句的回执：**不落槽**，按 `per_line` 把变更集逐格回投成 committed / conflict
    ///
    /// 判定口径：整批一条回执——`Outcome::Error(_)` 视作整批失败（旧实现按
    /// `CommitNote.result` 的 `Err` 处理），其余（表格 / 行数 / 提示）都视作写成功。
    ///
    /// 没有匹配的在途登记（用户没发过提交 / 回执迟到于下一次提交 / 别的文档的回执）时
    /// **不动任何变更集**：拿一个来路不明的回执去标别人的格子，比不处理更糟。
    fn record_commit(&mut self, envelope: &Envelope) -> Recorded {
        let document = envelope.document().clone();
        let Some(in_flight) = self
            .commit
            .as_ref()
            .filter(|in_flight| in_flight.document == document)
            .cloned()
        else {
            return Recorded::Commit {
                ok: false,
                marked: false,
            };
        };
        let ok = !matches!(envelope.outcome(), Outcome::Error(_));
        let mut marked = self
            .store
            .mutate_change_set(&document, in_flight.set_index, |changes| {
                for (row, columns) in &in_flight.per_line {
                    for column in columns {
                        if ok {
                            changes.mark_committed(*row, *column);
                        } else {
                            changes.mark_conflict(*row, *column);
                        }
                    }
                }
            });
        // 变更集不在（结果被替换 / 关闭）时标记落不下：如实报 `marked = false`
        if marked {
            marked = self.store.change_set(&document, in_flight.set_index).is_some();
        }
        // 新增行（M7-2）：写进库了就从叠加层摘掉——留在叠加层会在**下次提交时再插一遍**，
        // 而库里那一行要等重查才会以数据行回来（摘掉后短暂"少一行"，比重复插入安全）。
        if ok && !in_flight.inserts.is_empty() {
            self.store
                .mutate_local_rows(&document, in_flight.set_index, |set| {
                    for id in &in_flight.inserts {
                        set.remove_local(*id);
                    }
                });
        }
        // 删除行：删除标记**保留**（它表达的正是「库里这行没了」；清掉会让被删的行在重查前
        // 重新出现）。但它是「已提交」而不是「待提交」了：搬进 `committed` 集合，
        // 待提交计数清零（状态栏不再显脏），拼 DELETE 时也不会重复写（K9b 的兄弟缺口）。
        if ok && !in_flight.deletes.is_empty() {
            let deletes = in_flight.deletes.clone();
            self.store
                .mutate_local_rows(&document, in_flight.set_index, |set| {
                    set.mark_deleted_committed(&deletes);
                });
        }
        self.commit = None;
        Recorded::Commit { ok, marked }
    }

    /// 文档关闭时丢弃它的全部结果（结果不跟着已关闭的文档留着）
    pub fn clear(&mut self, document: &DocumentId) {
        self.store.clear(document);
        self.outputs.remove(document);
        self.last.remove(document);
        self.logs.remove(document);
        // 在途提交跟着文档一起丢：文档都关了，它的回执再回来也不该改任何变更集
        if self
            .commit
            .as_ref()
            .is_some_and(|in_flight| &in_flight.document == document)
        {
            self.commit = None;
        }
    }

    /// 某文档最近一次非表格回执（卡片数据源；没有则 `None`）
    ///
    /// 【刀 4 迁移期】旧覆盖卡读口，随 `outputs` 字段在刀 4c 删除；新代码读 [`Self::output_log`]。
    pub fn output(&self, document: &DocumentId) -> Option<&Captured> {
        self.outputs.get(document)
    }

    /// 某文档的累积输出日志（方案甲；没有任何输出时 `None`）。
    pub fn output_log(&self, document: &DocumentId) -> Option<&OutputLog> {
        self.logs.get(document)
    }

    /// 某文档的可变输出日志（输出页清空 / 4b 投影操作）；不存在时返回 `None`。
    pub fn output_log_mut(&mut self, document: &DocumentId) -> Option<&mut OutputLog> {
        self.logs.get_mut(document)
    }

    /// 追加一条输出日志（懒建该文档的环形缓冲），返回单调序号。
    fn push_log(
        &mut self,
        document: &DocumentId,
        level: OutputLevel,
        source: LogSource,
        text: String,
        source_slot: Option<SlotId>,
    ) -> u64 {
        self.logs
            .entry(document.clone())
            .or_default()
            .push(level, source, text, source_slot)
    }

    /// 写回类语句（`Placement::NoSet`：网格编辑提交 / 写语句）的日志：
    /// 成功给影响行数摘要（Success），失败保留原文（Error）；不依赖在途变更集是否匹配。
    fn push_write_receipt_log(&mut self, envelope: &Envelope) {
        let document = envelope.document().clone();
        let (level, text) = match envelope.outcome() {
            Outcome::Error(reason) => (OutputLevel::Error, format!("写回失败：{reason}")),
            _ => {
                let text = match envelope.meta().affected_rows {
                    Some(rows) => format!("写操作已提交，影响 {rows} 行"),
                    None => "写操作已提交".to_string(),
                };
                (OutputLevel::Success, text)
            }
        };
        self.push_log(&document, level, LogSource::ExecReceipt, text, None);
    }

    /// 把一次非表格 / 失败回执折成日志级别与正文：错误保留原文（告警级），取消记警告，
    /// 成功类消息（影响行数 / 完成提示）记 Success，流 / 富输出记 Info；错误正文即原文。
    fn log_entry_for_outcome(outcome: &Outcome) -> (OutputLevel, String) {
        match outcome {
            Outcome::Error(text) => (OutputLevel::Error, text.clone()),
            Outcome::Cancelled => (OutputLevel::Warn, outcome.summary()),
            Outcome::Message(text) => (OutputLevel::Success, text.clone()),
            other => (OutputLevel::Info, other.summary()),
        }
    }

    /// 某文档最后一次回执的样子（没跑过则 `None`）
    pub fn latest(&self, document: &DocumentId) -> Option<Latest> {
        self.last.get(document).copied()
    }

    /// 只读视图（面板投影 / 导出读它）
    pub fn store(&self) -> &ResultStore {
        &self.store
    }

    /// 可变视图（格级编辑、标签切换、对比等在 M6a-3-4 起走这里）
    pub fn store_mut(&mut self) -> &mut ResultStore {
        &mut self.store
    }

    /// 某文档当前选中的结果（没有则 `None`）
    pub fn active(&self, document: &DocumentId) -> Option<&ResultEntry> {
        self.store.active(document)
    }

    /// 某文档的结果集条数
    pub fn set_count(&self, document: &DocumentId) -> usize {
        self.store.set_count(document)
    }
}
