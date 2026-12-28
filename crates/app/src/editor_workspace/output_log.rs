// 责任: 文档输出页的累积日志纯模型——分级条目、来源分类、单调序号、环形容量与“错误告警”级别；
//       不渲染、不持久化、不依赖 GPUI，供输出页适配器投影与单测验证。
//
// 边界：
//   - 方案甲：主查询失败、非表格回执（影响行数 / 提示 / 取消）、续取错误等都追加进同一份日志，
//     不设独立错误 Tab；旧成功结果页由槽模型保留，不在本文件删除；
//   - 环形缓冲只保留最近 [`DEFAULT_OUTPUT_CAPACITY`] 条，可清空；日志是 Tab 存活期内存态；
//   - [`OutputLevel::is_alert`] 只表达“错误级未读告警”，**不决定是否自动切页**：折中口径下
//     是否抢切由宿主结合“当前是否有可见结果页”的策略决定（见刀 4b Host）；
//   - [`LogSource`] 先做分类预留：当前只有执行回执真正写入，服务器 NOTICE / cells 事件后续接入；
//   - 每条回执条目带 [`OutputEntry::kind`]（最近一次回执形态）与可选
//     [`StructuredReceipt`]（非表格 / 失败的完整 `Outcome` + 耗时）：二者共同取代旧的
//     `Captured` / `Latest` 双轨，是「单元输出」页决定画网格还是卡片的唯一真相；日志页只渲染
//     [`OutputEntry::text`]，不解释 `receipt`。表格成功也留一条 `kind = Table` 的摘要（无 receipt，
//     表格数据仍在 `ResultStore`，不重复进日志），用于让“先提示后出表 / 先出表后提示”正确让位。

use std::collections::VecDeque;
use std::time::SystemTime;

use editor_model::result::{Outcome, ResultKind};

use super::slot::SlotId;

/// 输出日志默认环形上限（条）；只做内存保护，设置化另议。
pub const DEFAULT_OUTPUT_CAPACITY: usize = 500;

/// 输出条目级别；错误级别会在输出页签上产生未读 / 告警提示（是否抢切页由宿主决定）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputLevel {
    Info,
    Success,
    Warn,
    Error,
}

impl OutputLevel {
    /// 是否为需要在输出页签上提示未读 / 告警的级别（仅错误）。
    ///
    /// 注意：这**不代表强制聚焦或自动切换页签**；折中口径下自动切页由宿主结合
    /// “当前是否存在可见结果页”的纯策略判定，本模型只表达级别本身。
    pub fn is_alert(self) -> bool {
        matches!(self, OutputLevel::Error)
    }
}

/// 日志条目来源（预留分类；当前只有 [`LogSource::ExecReceipt`] 有生产写入）。
///
/// 先把来源维度固定下来，避免将来接入服务器消息 / cells 事件时再改条目结构；
/// 暂不为此抽 trait 或独立 crate（唯一消费者是文档结果工作区）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogSource {
    /// 一次 SQL / 单元格执行回执（失败、影响行数、提示、取消、续取错误等）。
    ExecReceipt,
    /// 数据库服务器主动输出（PG NOTICE / MySQL warning 等）；驱动统一读取端口未建，本刀不写入。
    ServerOutput,
    /// 分析笔记本单元格（cells）输出；cells 卡片栈仍是独立模型，这里仅预留事件来源。
    Cell,
    /// 工作区 / 生命周期系统消息（清空、策略提示等）。
    System,
}

/// 一条非表格 / 失败回执的结构化留存（「单元输出」页卡片数据源）。
///
/// 只存 [`Outcome`] 与耗时，不存 `Envelope`：信封里的 handle / 伴随信息是执行期属性，
/// 卡片只回答“这次跑出了什么、花了多久”。随日志条目一起进环形缓冲，淘汰即消失。
#[derive(Debug, Clone)]
pub struct StructuredReceipt {
    pub outcome: Outcome,
    /// 跑完花了多久（驱动给不出就 `None`，不编 0）。
    pub elapsed_ms: Option<u64>,
}

impl StructuredReceipt {
    /// 形态（卡片顶栏标签取它）。
    pub fn kind(&self) -> ResultKind {
        self.outcome.kind()
    }

    /// 状态行：`Outcome::summary` + 耗时（没有耗时就不带“0 ms”）。
    pub fn note(&self) -> String {
        match self.elapsed_ms {
            Some(ms) => format!("{} · {} ms", self.outcome.summary(), ms),
            None => self.outcome.summary(),
        }
    }
}

/// 一条输出日志（时间由写入时取系统时钟，纯模型不负责格式化显示）。
#[derive(Debug, Clone)]
pub struct OutputEntry {
    /// 单调递增序号，可用于定位“最新一条错误”。
    pub seq: u64,
    pub time: SystemTime,
    pub level: OutputLevel,
    /// 来源分类，见 [`LogSource`]。
    pub source: LogSource,
    pub text: String,
    /// 来源结果槽（如某次查询失败）；纯消息可为 `None`。
    pub source_slot: Option<SlotId>,
    /// 该条目对应的回执形态；`None` 表示非回执的系统 / 续取日志，不参与“最近回执形态”判定。
    pub kind: Option<ResultKind>,
    /// 可选的结构化回执；纯文本日志（续取警告 / 写回回执 / 表格摘要等）为 `None`。
    pub receipt: Option<StructuredReceipt>,
}

/// 单文档输出页日志（环形缓冲）。
#[derive(Debug)]
pub struct OutputLog {
    entries: VecDeque<OutputEntry>,
    next_seq: u64,
    capacity: usize,
}

impl Default for OutputLog {
    fn default() -> Self {
        Self::new()
    }
}

impl OutputLog {
    /// 使用默认容量 [`DEFAULT_OUTPUT_CAPACITY`]。
    pub fn new() -> Self {
        Self::with_capacity(DEFAULT_OUTPUT_CAPACITY)
    }

    /// 指定容量（测试用小容量验证淘汰）；`capacity` 为 0 时按 1 处理。
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            entries: VecDeque::with_capacity(capacity.max(1)),
            next_seq: 1,
            capacity: capacity.max(1),
        }
    }

    /// 追加一条纯文本系统日志（不携带回执形态），返回其单调序号；超容量时淘汰最旧条目。
    pub fn push(
        &mut self,
        level: OutputLevel,
        source: LogSource,
        text: impl Into<String>,
        source_slot: Option<SlotId>,
    ) -> u64 {
        self.push_inner(level, source, text.into(), source_slot, None, None)
    }

    /// 追加一条回执形态摘要（如成功表格的“N 行 × M 列”），不携带结构化回执。
    pub fn push_kind(
        &mut self,
        level: OutputLevel,
        source: LogSource,
        text: impl Into<String>,
        source_slot: Option<SlotId>,
        kind: ResultKind,
    ) -> u64 {
        self.push_inner(level, source, text.into(), source_slot, Some(kind), None)
    }

    /// 追加一条带结构化回执的日志（「单元输出」页据此渲染卡片）；形态取自回执。
    pub fn push_receipt(
        &mut self,
        level: OutputLevel,
        source: LogSource,
        text: impl Into<String>,
        source_slot: Option<SlotId>,
        receipt: StructuredReceipt,
    ) -> u64 {
        let kind = receipt.kind();
        self.push_inner(
            level,
            source,
            text.into(),
            source_slot,
            Some(kind),
            Some(receipt),
        )
    }

    fn push_inner(
        &mut self,
        level: OutputLevel,
        source: LogSource,
        text: String,
        source_slot: Option<SlotId>,
        kind: Option<ResultKind>,
        receipt: Option<StructuredReceipt>,
    ) -> u64 {
        let seq = self.next_seq;
        self.next_seq += 1;
        self.entries.push_back(OutputEntry {
            seq,
            time: SystemTime::now(),
            level,
            source,
            text,
            source_slot,
            kind,
            receipt,
        });
        while self.entries.len() > self.capacity {
            self.entries.pop_front();
        }
        seq
    }

    /// 清空全部条目（序号继续递增，避免与已删除条目身份混淆）。
    pub fn clear(&mut self) {
        self.entries.clear();
    }

    pub fn iter(&self) -> impl Iterator<Item = &OutputEntry> {
        self.entries.iter()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// 最新一条错误的序号（没有错误时 `None`），供输出页自动滚动定位与未读比较。
    pub fn last_error_seq(&self) -> Option<u64> {
        self.entries
            .iter()
            .rev()
            .find(|e| e.level == OutputLevel::Error)
            .map(|e| e.seq)
    }

    /// 最新一条带回执形态的条目（「单元输出」页据此决定画网格还是卡片）；没有则 `None`。
    ///
    /// 纯系统日志（[`OutputEntry::kind`] 为 `None`）不改变“最近一次回执”，故倒查跳过它们。
    pub fn latest_entry_with_kind(&self) -> Option<&OutputEntry> {
        self.entries.iter().rev().find(|e| e.kind.is_some())
    }

    /// 最新一条带结构化回执的条目（卡片数据源）；没有则 `None`。
    pub fn latest_receipt(&self) -> Option<&StructuredReceipt> {
        self.entries.iter().rev().find_map(|e| e.receipt.as_ref())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seq_increases_and_entry_keeps_source() {
        let mut log = OutputLog::new();
        let s1 = log.push(OutputLevel::Info, LogSource::ExecReceipt, "hello", None);
        let source = SlotId::from_raw(42);
        let s2 = log.push(
            OutputLevel::Error,
            LogSource::ExecReceipt,
            "boom",
            Some(source),
        );
        assert_eq!(s1, 1);
        assert_eq!(s2, 2);
        assert_eq!(log.len(), 2);
        let last = log.iter().last().expect("刚写入必有条目");
        assert_eq!(last.text, "boom");
        assert_eq!(last.source, LogSource::ExecReceipt);
        assert_eq!(last.source_slot, Some(source));
        assert!(last.kind.is_none(), "纯文本写入不带回执形态");
        assert!(last.receipt.is_none(), "纯文本写入不带结构化回执");
    }

    #[test]
    fn ring_buffer_evicts_oldest() {
        let mut log = OutputLog::with_capacity(3);
        for i in 1..=5 {
            log.push(
                OutputLevel::Info,
                LogSource::System,
                format!("m{i}"),
                None,
            );
        }
        assert_eq!(log.len(), 3);
        let texts: Vec<&str> = log.iter().map(|e| e.text.as_str()).collect();
        assert_eq!(texts, vec!["m3", "m4", "m5"]);
        assert_eq!(log.capacity(), 3);
    }

    #[test]
    fn clear_empties_but_seq_keeps_growing() {
        let mut log = OutputLog::new();
        log.push(OutputLevel::Info, LogSource::System, "a", None);
        log.clear();
        assert!(log.is_empty());
        let seq = log.push(OutputLevel::Info, LogSource::System, "b", None);
        assert_eq!(seq, 2);
        assert_eq!(log.len(), 1);
    }

    #[test]
    fn only_error_is_alert_and_latest_error_seq() {
        assert!(!OutputLevel::Info.is_alert());
        assert!(!OutputLevel::Success.is_alert());
        assert!(!OutputLevel::Warn.is_alert());
        assert!(OutputLevel::Error.is_alert());

        let mut log = OutputLog::new();
        assert_eq!(log.last_error_seq(), None);
        log.push(OutputLevel::Error, LogSource::ExecReceipt, "e1", None);
        log.push(OutputLevel::Info, LogSource::ExecReceipt, "ok", None);
        log.push(OutputLevel::Error, LogSource::ExecReceipt, "e2", None);
        assert_eq!(log.last_error_seq(), Some(3));
    }

    #[test]
    fn receipt_carries_kind_and_latest_entry_wins_over_plain_logs() {
        let mut log = OutputLog::new();
        assert!(log.latest_entry_with_kind().is_none());
        assert!(log.latest_receipt().is_none());

        log.push(OutputLevel::Info, LogSource::ExecReceipt, "plain", None);
        assert!(log.latest_entry_with_kind().is_none(), "纯系统日志不算回执");

        let receipt = StructuredReceipt {
            outcome: Outcome::Message("done".to_string()),
            elapsed_ms: Some(12),
        };
        log.push_receipt(
            OutputLevel::Success,
            LogSource::ExecReceipt,
            "done",
            None,
            receipt,
        );
        let entry = log.latest_entry_with_kind().expect("刚写入回执条目");
        assert_eq!(entry.kind, Some(ResultKind::Message));
        let latest = log.latest_receipt().expect("刚写入回执");
        assert_eq!(latest.elapsed_ms, Some(12));
        assert!(matches!(latest.outcome, Outcome::Message(_)));

        // 之后再追加纯文本日志，不改变“最近回执形态”，也不覆盖最新回执。
        log.push(OutputLevel::Info, LogSource::ExecReceipt, "later", None);
        assert_eq!(
            log.latest_entry_with_kind().and_then(|e| e.kind),
            Some(ResultKind::Message)
        );
        assert!(log.latest_receipt().is_some());
    }

    #[test]
    fn table_summary_entry_marks_latest_kind_without_receipt() {
        let mut log = OutputLog::new();
        log.push_kind(
            OutputLevel::Success,
            LogSource::ExecReceipt,
            "查询完成：3 行 × 2 列",
            None,
            ResultKind::Table,
        );
        let entry = log.latest_entry_with_kind().expect("表格摘要");
        assert_eq!(entry.kind, Some(ResultKind::Table));
        assert!(entry.receipt.is_none(), "表格数据在 ResultStore，不重复存回执");
        assert!(log.latest_receipt().is_none());
    }
}
