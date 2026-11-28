// 责任: app 侧结果存储宿主——把新栈回执（`Envelope`）落进按文档分槽的 `ResultStore`，
//       并如实报告"落了什么、落在第几槽"；非表格回执另留一份输出快照（3-4a 卡片的数据源）。
//       不碰 UI、不碰执行。
//
// 边界：
//   - 表格与失败进结果槽（与 `editor_result::entry_of` 同一形态口径）；
//     失败即使落在非 SQL 文档也只占一格，由宿主画成错误卡；
//   - 流 / 富输出 / 提示 / 取消不占结果标签条，留成 `Captured`（宿主画一张卡）。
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
use editor_model::result::{Envelope, Outcome, ResultKind};
use result_panel::store::{ResultEntry, ResultStore};

use crate::editor_result::{entry_of, placement_of};

/// 一次回执的落库结果（调用方据此决定刷新哪块界面，不靠"没报错就算成功"）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Recorded {
    /// 表格入槽（含写语句：影响行数走 `affected_rows`，网格为空）
    Table { sets: usize, active: usize },
    /// 失败入槽（失败也占一份结果，标签条标红、正文是错误卡）
    Failure { sets: usize, active: usize },
    /// 留成一张输出快照（流 / 富输出 / 提示 / 取消）：不占结果标签条，等宿主画卡片
    Output { kind: ResultKind },
    /// 什么都没留下（取段失败被保留分支拦下）
    Skipped,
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
    /// 表格 / 失败进了结果槽：网格（或错误卡）才是当前样子
    Table,
    /// 流 / 富输出 / 提示 / 取消：卡片才是当前样子
    Card,
}

/// 结果存储宿主：一份 `ResultStore` + 回执写入口径
#[derive(Debug, Default)]
pub struct EditorResultStore {
    store: ResultStore,
    /// 非表格回执，按文档一份（最后一次回执决定卡片内容）
    outputs: HashMap<DocumentId, Captured>,
    /// 最后一次回执的样子（网格与卡片的先后由它定，不靠时间戳猜）
    last: HashMap<DocumentId, Latest>,
}

impl EditorResultStore {
    pub fn new() -> Self {
        Self {
            store: ResultStore::new(),
            outputs: HashMap::new(),
            last: HashMap::new(),
        }
    }

    /// 收下一次执行的回执
    pub fn record(&mut self, envelope: &Envelope) -> Recorded {
        let document = envelope.document().clone();
        // 非表格形态：留卡片。**不清结果槽**——同一份 SQL 文档的提示（"影响 0 行"）不该
        // 顺手抹掉上一次的网格；"该看谁"由 `latest()` 回答，由宿主自己选。
        if !matches!(envelope.outcome(), Outcome::Table(_) | Outcome::Error(_)) {
            let kind = envelope.outcome().kind();
            self.outputs.insert(
                document.clone(),
                Captured {
                    outcome: envelope.outcome().clone(),
                    elapsed_ms: envelope.elapsed_ms(),
                },
            );
            self.last.insert(document, Latest::Card);
            return Recorded::Output { kind };
        }
        let Some(entry) = entry_of(envelope) else {
            return Recorded::Skipped;
        };
        let document = entry.document.clone();
        let placement = placement_of(envelope.meta().placement);
        // 取段失败不进槽（`ResultStore` 也会 skip，但这里要先报对，不能落进 Failure 分支）
        if entry.failed() && placement == result_panel::store::ResultPlacement::Append {
            return Recorded::Skipped;
        }
        let failed = entry.failed();
        self.store.push(entry, placement, None);
        let Some(active) = self.store.active_index(&document) else {
            return Recorded::Skipped;
        };
        // 落槽成功才算"最新是表格"：跳过的那条不该抢走当前样子
        self.outputs.remove(&document);
        self.last.insert(document.clone(), Latest::Table);
        let sets = self.store.set_count(&document);
        if failed {
            Recorded::Failure { sets, active }
        } else {
            Recorded::Table { sets, active }
        }
    }

    /// 文档关闭时丢弃它的全部结果（结果不跟着已关闭的文档留着）
    pub fn clear(&mut self, document: &DocumentId) {
        self.store.clear(document);
        self.outputs.remove(document);
        self.last.remove(document);
    }

    /// 某文档最近一次非表格回执（卡片数据源；没有则 `None`）
    pub fn output(&self, document: &DocumentId) -> Option<&Captured> {
        self.outputs.get(document)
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
