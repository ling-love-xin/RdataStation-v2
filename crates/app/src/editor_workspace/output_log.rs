// 责任: 文档输出页的累积日志纯模型——分级条目、来源分类、单调序号、环形容量与“错误告警”级别；
//       不渲染、不持久化、不依赖 GPUI，供输出页适配器投影与单测验证。
//
// 边界：
//   - 方案甲：主查询失败、非表格回执（影响行数 / 提示 / 取消）、续取错误等都追加进同一份日志，
//     不设独立错误 Tab；旧成功结果页由槽模型保留，不在本文件删除；
//   - 环形缓冲只保留最近 [`DEFAULT_OUTPUT_CAPACITY`] 条，可清空；日志是 Tab 存活期内存态；
//   - [`OutputLevel::is_alert`] 只表达“错误级未读告警”，**不决定是否自动切页**：折中口径下
//     是否抢切由宿主结合“当前是否有可见结果页”的策略决定（见刀 4b Host）；
//   - [`LogSource`] 先做分类预留：当前只有执行回执真正写入，服务器 NOTICE / cells 事件后续接入。

use std::collections::VecDeque;
use std::time::SystemTime;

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

    /// 追加一条日志，返回其单调序号；超容量时淘汰最旧条目。
    pub fn push(
        &mut self,
        level: OutputLevel,
        source: LogSource,
        text: impl Into<String>,
        source_slot: Option<SlotId>,
    ) -> u64 {
        let seq = self.next_seq;
        self.next_seq += 1;
        self.entries.push_back(OutputEntry {
            seq,
            time: SystemTime::now(),
            level,
            source,
            text: text.into(),
            source_slot,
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
}
