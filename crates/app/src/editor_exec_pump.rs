// 责任: 执行回执泵（M6a-3-5-1 / 3-4a 扩）——把 `ExecService` 事件队列里的终态信封落进结果存储，
//       再把"哪份文档有了新结果"通知给该文档的宿主（SQL 结果区 / 非 SQL 输出区）；轮询排在下一帧继续。
//
// 边界：
//   - 只搬运，不重判：派发 / 排队 / 取消 / 超时全在 `ExecRuntime`，这里不重复任何一条规则；
//   - `Started` / `Chunk` 只计数（流式输出落卡片属 M6a-3-4a），不落库、不通知；
//   - 一条 `Finished` 只落一次库：`drain` 交出的就是"自上次以来"的新事件，泵不再去重；
//   - 宿主用 `WeakEntity` 挂：泵与宿主共享同一份存储，强引用会成环（存储 → 宿主 → 存储）；
//   - 泵不判断"该不该刷新"：只要某文档有新终态就通知它，宿主自己决定投影成什么；
//   - 登记表**按文档只留一个宿主**：同一份文档要么走 SQL 结果区（完整档）、要么走输出区（基础档），
//     两种类型都登记会让一条回执被两个宿主各画一遍；
//   - **失败回流**（N5-3）：失败回执除了入槽（结果区自己画错误卡），还要被宿主拿去弹一次全局通知。
//     泵只把"哪份文档失败了、失败原因是什么"交出去，弹不弹、怎么弹是宿主的事——旧
//     `EditorHostEvent::ExecutionFailed` 的对应物，但去掉了"必须由面板发事件"这一层；
//   - **审计回流**（C6e）：终态信封带的审计徽标（`ExecMeta::audit`，成品文案）交回去写进该文档的
//     状态栏。泵不判断"算不算记入审计"（判据在引擎），只搬运；失败回执徽标是 `None`，照样交。

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use editor_model::contract::exec::{ExecEvent, ExecService};
use editor_model::ids::DocumentId;
use editor_model::result::{Outcome, ResultKind};
use gpui_kit::{App, WeakEntity, Window};
use result_panel::ports::ResultRequest;

use crate::editor_cell_outputs::CellOutputs;
use crate::editor_output_view::EditorOutputHost;
use crate::editor_result_store::{EditorResultStore, Recorded};
use crate::editor_result_view::EditorResultHost;

/// 一条失败回执（全局通知的原料）
///
/// 与结果槽里的错误卡不是二选一：槽里必须留（用户回看历史时要能看到这一条），通知只是
/// 让"当下这一次"在窗口右上角显形。取消与提示不算失败，不进这里。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    /// 哪份文档失败了（宿主据此定位标题与上下文）
    pub document: DocumentId,
    /// 失败原因（驱动 / 引擎原文，不加工）
    pub reason: String,
}

/// 一份文档的宿主：SQL 完整档或非 SQL 基础档
#[derive(Clone)]
pub enum HostRef {
    Sql(WeakEntity<EditorResultHost>),
    /// 非 SQL 文档的执行输出区（3-4a）
    Plain(WeakEntity<EditorOutputHost>),
}

/// 一轮取事件的结果（调用方据此写日志或断言，不靠"没报错就算成功"）
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Pumped {
    /// 受理并开跑
    pub started: usize,
    /// 途中输出段（尚未消费）
    pub chunks: usize,
    /// 终态信封
    pub finished: usize,
    /// 落进结果集（表格 / 失败）
    pub recorded: usize,
    /// 留成卡片（流 / 富输出 / 提示 / 取消）
    pub captured: usize,
    /// 什么都没留下（取段失败被保留分支拦下）
    pub skipped: usize,
    /// 写回语句的回执（不落槽，只回投变更集标记）
    pub committed: usize,
    /// 「统计行数」的回执（不落槽，只登记到那份结果上）
    pub counted: usize,
    /// 被通知的宿主个数
    pub notified: usize,
    /// 「分组」重查的回执（不落槽，写进面板分组页的内嵌网格；成功 / 失败都计一次）
    pub grouped: usize,
    /// 本轮出现的失败回执（给宿主做全局通知用；不入槽的形态不会出现在这里）
    pub failures: Vec<Failure>,
    /// 本轮**成功**执行过的文档（去重；草稿元数据回写用，与 `failures` 互斥）
    pub succeeded: Vec<DocumentId>,
    /// 写进格账的次数（`Started` / `Chunk` / `Finished` 三路各计一次；只有 `cell-` 句柄算）
    pub cells: usize,
}

impl Pumped {
    /// 本轮取到过任何事件
    pub fn touched(&self) -> bool {
        self.started + self.chunks + self.finished > 0
    }
}

/// 回执泵：一条执行通道 + 一份结果存储 + 若干宿主登记
pub struct ExecPump {
    service: Arc<dyn ExecService>,
    store: Rc<RefCell<EditorResultStore>>,
    /// 逐格输出账（刀 D-3）：按执行句柄记 Running / 流式文本 / 终态；与 `store` 并行不替代
    /// （`store` 是"这份文档现在摆什么"，格账是"哪一格跑到哪了"，单文档执行不进格账）
    cells: Rc<RefCell<CellOutputs>>,
    hosts: Vec<(DocumentId, HostRef)>,
    /// 失败回流口（装配点设一次；`None` = 只入槽、不弹全局通知）
    failure_sink: Option<Rc<dyn Fn(&[Failure], &mut App)>>,
    /// 成功回流口（装配点设一次；`None` = 成功回执不出本泵，草稿元数据不更新）
    success_sink: Option<Rc<dyn Fn(&[DocumentId], &mut App)>>,
    /// 审计回流口（C6e；`None` = 徽标不出本泵，状态栏不摆审计段）
    audit_sink: Option<Rc<dyn Fn(&DocumentId, Option<&str>, &mut App)>>,
    /// 批量执行续跑口（`None` = 没有批通道可推）：每条终态信封到账后问一次"这条文档还有下一条吗"
    ///
    /// 交出去的是**这一条**的三样事实（句柄 / 种类 / 失败原文）：续跑口要靠它们分辨"是不是
    /// 我正在等的那一格"（`cell-3-17` 的第二段是格号），以及"这一格算成功还是失败"。
    /// 不交信封本体：信封随后被 `store.record` 消费，借不出去。
    advance_sink: Option<Rc<dyn Fn(&DocumentId, &str, ResultKind, &str)>>,
}

impl ExecPump {
    pub fn new(service: Arc<dyn ExecService>, store: Rc<RefCell<EditorResultStore>>) -> Self {
        Self {
            service,
            store,
            cells: Rc::new(RefCell::new(CellOutputs::new())),
            hosts: Vec::new(),
            failure_sink: None,
            success_sink: None,
            audit_sink: None,
            advance_sink: None,
        }
    }

    /// 设失败回流口（装配点调用；重复设置以后设的为准）
    pub fn set_failure_sink(&mut self, sink: Rc<dyn Fn(&[Failure], &mut App)>) {
        self.failure_sink = Some(sink);
    }

    /// 设成功回流口（装配点调用；重复设置以后设的为准）
    ///
    /// 为什么成功也要一个口：草稿箱元数据（「上次用的连接 / 上次执行时间」）只在
    /// **这一份文档真跑成功**时才该动；这是旧 `ExecReceipt.succeeded` 的承接位。
    pub fn set_success_sink(&mut self, sink: Rc<dyn Fn(&[DocumentId], &mut App)>) {
        self.success_sink = Some(sink);
    }

    /// 设审计回流口（装配点调用；重复设置以后设的为准）
    ///
    /// 每条终态信封交一次 `(文档, 徽标文案)`；`None` 也是事实（这次没写审计），照交——
    /// 状态栏据此把上一条的「已记入审计」摘掉。
    pub fn set_audit_sink(&mut self, sink: Rc<dyn Fn(&DocumentId, Option<&str>, &mut App)>) {
        self.audit_sink = Some(sink);
    }

    /// 设批量执行续跑口（装配点调用；重复设置以后设的为准）
    ///
    /// 每条终态信封（成功或失败都算）到账后调一次：批执行的口径是"逐条独立、失败不中断"，
    /// 所以**失败也要接着发下一条**——泵不在这里判成败，只负责把"该发下一条了"这件事交出去。
    /// 逐格「全部运行」的续跑走同一个口：它靠句柄里的格号认领"这是我等的那一格"。
    pub fn set_advance_sink(&mut self, sink: Rc<dyn Fn(&DocumentId, &str, ResultKind, &str)>) {
        self.advance_sink = Some(sink);
    }

    /// 登记一份文档的 SQL 结果区宿主；同一份文档重复登记只保留最后一个（同文档只有一个结果区）
    pub fn register(&mut self, document: DocumentId, host: WeakEntity<EditorResultHost>) {
        self.put(document, HostRef::Sql(host));
    }

    /// 登记一份文档的非 SQL 输出区宿主（3-4a 基础档）
    pub fn register_plain(&mut self, document: DocumentId, host: WeakEntity<EditorOutputHost>) {
        self.put(document, HostRef::Plain(host));
    }

    fn put(&mut self, document: DocumentId, host: HostRef) {
        self.hosts.retain(|(known, _)| known != &document);
        self.hosts.push((document, host));
    }

    /// 已登记的文档（测试与诊断用；顺序 = 登记顺序）
    pub fn documents(&self) -> Vec<DocumentId> {
        self.hosts.iter().map(|(document, _)| document.clone()).collect()
    }

    /// 结果存储（与宿主共享的那一份）
    pub fn store(&self) -> &Rc<RefCell<EditorResultStore>> {
        &self.store
    }

    /// 逐格输出账（与卡片栈宿主共享的那一份；刀 D-3）
    pub fn cells(&self) -> &Rc<RefCell<CellOutputs>> {
        &self.cells
    }

    /// 有活没干完（状态栏"执行中"的判据仍以通道为准，这里只转发）
    pub fn is_busy(&self) -> bool {
        self.service.is_busy()
    }

    /// 请求中断一条（刀 D-6）：返回"后端是否受理"
    ///
    /// 泵只转交，**不改口径**：排队中的直接撤出、在跑的交给后端，受理与否由
    /// `ExecRuntime` 如实回答（见 `exec::dispatch::cancel`）。不受理就是真停不下来
    /// （Windows 内核只能重启、本地加速 / 联邦 DuckDB 没有取消入口），由调用方照实说，
    /// 这里不编一个 `true` 出来。
    pub fn cancel(&self, document: &DocumentId, handle: &str) -> bool {
        self.service
            .cancel(&editor_model::contract::exec::ExecHandle::new(document.clone(), handle))
    }

    /// 取一轮事件：终态落库，再通知对应宿主；返回本轮计数
    pub fn pump(&mut self, cx: &mut App) -> Pumped {
        let events = self.service.drain();
        let mut pumped = Pumped::default();
        let mut touched_documents: Vec<DocumentId> = Vec::new();
        // 有流式进展的文档（`Started` / `Chunk`）：跑着也要重绘——否则卡片正文要等终态才露面
        let mut streamed_documents: Vec<DocumentId> = Vec::new();

        for event in events {
            match event {
                // 逐格输出（刀 D-3）：受理与流式文本进格账，不再只数个数
                ExecEvent::Started { document, handle } => {
                    pumped.started += 1;
                    if self.cells.borrow_mut().started(&document, &handle) {
                        pumped.cells += 1;
                        if !streamed_documents.contains(&document) {
                            streamed_documents.push(document);
                        }
                    }
                }
                ExecEvent::Chunk {
                    document,
                    handle,
                    chunk,
                } => {
                    pumped.chunks += 1;
                    if self.cells.borrow_mut().chunk(&document, &handle, &chunk) {
                        pumped.cells += 1;
                        if !streamed_documents.contains(&document) {
                            streamed_documents.push(document);
                        }
                    }
                }
                ExecEvent::Finished { envelope } => {
                    pumped.finished += 1;
                    // 格账先记（信封下面 move 进结果存储）：`cell-` 句柄才进账，单文档执行不进
                    if self.cells.borrow_mut().finish(&envelope) {
                        pumped.cells += 1;
                    }
                    // 审计徽标先于落库交出去：它说的是「这一次执行」的留痕，与结果落成什么形态无关
                    if let Some(sink) = &self.audit_sink {
                        sink(envelope.document(), envelope.meta().audit.as_deref(), cx);
                    }
                    let document = envelope.document().clone();
                    // 失败原因先取：record 消费信封后不可再借（一条短文本，非全量复制）
                    let failure_reason = match envelope.outcome() {
                        Outcome::Error(reason) => Some(reason.clone()),
                        _ => None,
                    };
                    // 续跑口要的三样事实也在消费之前取好（句柄认"哪一格"、两类终态认"算不算失败"）
                    let advance_handle = envelope.handle().to_string();
                    let advance_kind = envelope.outcome().kind();
                    // 失败原文另存一份：`failure_reason` 下面要 move 进失败回执
                    let advance_reason = failure_reason.clone().unwrap_or_default();
                    // 消费式落库：信封 move 进存储；分组回执例外，由 record 原样退回
                    let (recorded, grouped) = self.store.borrow_mut().record(envelope);
                    // 成功判据：落表 / 写回一定成功；输出类看终态是不是错误或取消
                    // （`kind` 是回执自带的，不再借信封）；「取段失败保留分支」（`Skipped`）
                    // 不是成功——旧 `ExecReceipt` 也不含它。
                    let succeeded = match &recorded {
                        Recorded::Table { .. } | Recorded::Commit { .. } => true,
                        // 分组回执：查成功才算成功（失败已由面板在原处分摆原因）
                        Recorded::Grouped { ok } => *ok,
                        // 计数回执：数成功才算成功（失败原因已经记到那份结果上）
                        Recorded::Count { rows, .. } => rows.is_some(),
                        Recorded::Output { kind } => {
                            !matches!(kind, ResultKind::Error | ResultKind::Cancelled)
                        }
                        Recorded::Failure { .. } | Recorded::Skipped => false,
                    };
                    let mut refresh_after_commit = false;
                    match recorded {
                        Recorded::Skipped => pumped.skipped += 1,
                        Recorded::Output { .. } => pumped.captured += 1,
                        Recorded::Table { .. } => pumped.recorded += 1,
                        Recorded::Failure { .. } => {
                            pumped.recorded += 1;
                            // 失败原因取自信封本体（结果区那张错误卡也用同一段原文）：
                            // 泵不重写文案，也不把"取段失败"之类的保留分支算进失败。
                            if let Some(reason) = failure_reason {
                                pumped.failures.push(Failure {
                                    document: document.clone(),
                                    reason,
                                });
                            }
                        }
                        Recorded::Commit { ok, marked } => {
                            pumped.committed += 1;
                            // 【K9】写成功且标记真的落下了才回读：`marked == false` 说明
                            // 变更集已经不在（结果被替换 / 文档关了），再拉一份只是多刷一次屏
                            refresh_after_commit = ok && marked;
                        }
                        Recorded::Count { .. } => pumped.counted += 1,
                        Recorded::Grouped { .. } => pumped.grouped += 1,
                    }
                    // 【K9】写回成功 → 让宿主按原句回读一次：格子要显示库内真值
                    // （触发器 / 默认值 / 类型转换都可能把用户敲的值改掉）。
                    // 走 `ResultRequest` 而不是直接造 SQL：重查要经过与「取消排序」同一条
                    // 规划路径（`origin_sql` + offset 归零），不能在这里另拼一份。
                    if refresh_after_commit {
                        for (known, host) in &self.hosts {
                            if known != &document {
                                continue;
                            }
                            if let HostRef::Sql(weak) = host
                                && let Some(host) = weak.upgrade()
                            {
                                host.update(cx, |host, cx| {
                                    host.request(ResultRequest::RefreshAfterCommit, cx)
                                });
                            }
                        }
                    }
                    // 分组回执不走「投影重算」：它的目标是面板分组页的内嵌网格，
                    // 主结果集与标签条都不该动（动了用户会以为又跑出一份结果）。
                    // 信封由 record 原样退回，这里整体交给宿主（消费式）。
                    let mut grouped = grouped;
                    for (known, host) in &self.hosts {
                        if known != &document {
                            continue;
                        }
                        if let HostRef::Sql(weak) = host
                            && let Some(host) = weak.upgrade()
                                && let Some(envelope) = grouped.take() {
                                    host.update(cx, |host, cx| {
                                        host.apply_group_reply(envelope, cx)
                                    });
                                }
                    }
                    if succeeded && !pumped.succeeded.contains(&document) {
                        pumped.succeeded.push(document.clone());
                    }
                    // 批执行续跑（M7-F-4 `ExecBatch`）：这条终态到账了，把该文档队列里的
                    // 下一条交出去。成功与失败都推进——批的口径是"逐条独立、失败不中断"。
                    // 逐格「全部运行」共用这个口：它按句柄里的格号认领自己那一格。
                    if let Some(sink) = &self.advance_sink {
                        sink(
                            &document,
                            &advance_handle,
                            advance_kind,
                            &advance_reason,
                        );
                    }
                    if !touched_documents.contains(&document) {
                        touched_documents.push(document);
                    }
                }
            }
        }

        // 流式进展也要通知：卡片正文边跑边长，不能只在终态刷新一次
        for document in streamed_documents {
            if !touched_documents.contains(&document) {
                touched_documents.push(document);
            }
        }

        for document in &touched_documents {
            for (known, host) in &self.hosts {
                if known != document {
                    continue;
                }
                match host {
                    HostRef::Sql(weak) => {
                        let Some(host) = weak.upgrade() else {
                            continue;
                        };
                        // 【取数在途】走 `on_envelope` 而不是裸 `resync`：它先把本宿主的
                        // 「在途」清掉再投影，否则两钮在回执落地后仍保持置灰。
                        host.update(cx, |host, cx| host.on_envelope(&touched_documents, cx));
                        pumped.notified += 1;
                    }
                    HostRef::Plain(weak) => {
                        let Some(host) = weak.upgrade() else {
                            continue;
                        };
                        host.update(cx, |host, cx| host.resync(cx));
                        pumped.notified += 1;
                    }
                }
            }
        }

        pumped
    }

    /// 把一批失败交给回流口；返回交出去几条
    ///
    /// 与 [`ExecPump::pump`] 分开：泵只负责"收集"，什么时候弹通知是帧的事。没设回流口就是 0 条
    /// （只入槽、不弹全局通知），不是错误。
    pub fn report(&self, failures: &[Failure], cx: &mut App) -> usize {
        let Some(sink) = &self.failure_sink else {
            return 0;
        };
        if failures.is_empty() {
            return 0;
        }
        sink(failures, cx);
        failures.len()
    }

    /// 把一批成功交出去；返回交出去几份文档。没设回流口就是 0（不报错）
    pub fn report_successes(&self, succeeded: &[DocumentId], cx: &mut App) -> usize {
        let Some(sink) = &self.success_sink else {
            return 0;
        };
        if succeeded.is_empty() {
            return 0;
        }
        sink(succeeded, cx);
        succeeded.len()
    }

    /// 排到下一帧再取一轮；通道还忙或本轮取到事件就继续排（空闲时立即停，不空转）
    ///
    /// 用 `Rc` 而不是 `Entity`：装配点（`editor_install`）在 `&Shared` 上下文里没有 `cx`，
    /// 泵也不参与实体树——它的生命周期由登记表与执行入口持有，窗口只借一帧。
    pub fn schedule(pump: Rc<RefCell<ExecPump>>, window: &mut Window) {
        window.on_next_frame(move |window, cx| {
            let (pumped, busy) = {
                let mut pump = pump.borrow_mut();
                (pump.pump(cx), pump.is_busy())
            };
            if !pumped.failures.is_empty() {
                // 先回流再排下一帧：通知要在这帧末尾可见，不能等下一次轮询。
                // 借用泵时调外部闭包：回流闭包只碰通知中心、不回头碰泵（装配点保证）。
                pump.borrow().report(&pumped.failures, cx);
            }
            if !pumped.succeeded.is_empty() {
                // 同理：成功回执要在这一帧交出去，草稿元数据下一拍就能看到。
                pump.borrow().report_successes(&pumped.succeeded, cx);
            }
            if busy || pumped.touched() {
                Self::schedule(Rc::clone(&pump), window);
            }
        });
    }
}
