// 责任: 文档输出页的累积日志纯模型——分级条目、单调序号、环形容量与“错误自动聚焦”决策；
//       不渲染、不持久化、不依赖 GPUI，供输出页适配器投影与单测验证。
//
// 边界：
//   - 方案甲：主查询失败、非表格回执（影响行数 / 提示 / 取消）、续取错误等都追加进同一份日志，
//     不设独立错误 Tab；旧成功结果页由槽模型保留，不在本文件删除；
//   - 环形缓冲只保留最近 [`DEFAULT_OUTPUT_CAPACITY`] 条，可清空；日志是 Tab 存活期内存态。

use std::collections::VecDeque;
use std::time::SystemTime;

use super::slot::SlotId;

/// 输出日志默认环形上限（条）；只做内存保护，设置化另议。
pub const DEFAULT_OUTPUT_CAPACITY: usize = 500;

/// 输出条目级别；错误级别会触发输出页自动激活并定位最新一条。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputLevel {
    Info,
    Success,
    Warn,
    Error,
}

impl OutputLevel {
    /// 是否需要把输出页切到前台并定位：仅错误自动聚焦（警告不抢焦点）。
    pub fn needs_focus(self) -> bool {
        matches!(self, OutputLevel::Error)
    }
}

/// 一条输出日志（时间由写入时取系统时钟，纯模型不负责格式化显示）。
#[derive(Debug, Clone)]
pub struct OutputEntry {
    /// 单调递增序号，可用于定位“最新一条错误”。
    pub seq: u64,
    pub time: SystemTime,
    pub level: OutputLevel,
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
        text: impl Into<String>,
        source_slot: Option<SlotId>,
    ) -> u64 {
        let seq = self.next_seq;
        self.next_seq += 1;
        self.entries.push_back(OutputEntry {
            seq,
            time: SystemTime::now(),
            level,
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

    /// 最新一条错误的序号（没有错误时 `None`），供输出页自动滚动定位。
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
        let s1 = log.push(OutputLevel::Info, "hello", None);
        let source = SlotId::from_raw(42);
        let s2 = log.push(OutputLevel::Error, "boom", Some(source));
        assert_eq!(s1, 1);
        assert_eq!(s2, 2);
        assert_eq!(log.len(), 2);
        let last = log.iter().last().expect("刚写入必有条目");
        assert_eq!(last.text, "boom");
        assert_eq!(last.source_slot, Some(source));
    }

    #[test]
    fn ring_buffer_evicts_oldest() {
        let mut log = OutputLog::with_capacity(3);
        for i in 1..=5 {
            log.push(OutputLevel::Info, format!("m{i}"), None);
        }
        assert_eq!(log.len(), 3);
        let texts: Vec<&str> = log.iter().map(|e| e.text.as_str()).collect();
        assert_eq!(texts, vec!["m3", "m4", "m5"]);
        assert_eq!(log.capacity(), 3);
    }

    #[test]
    fn clear_empties_but_seq_keeps_growing() {
        let mut log = OutputLog::new();
        log.push(OutputLevel::Info, "a", None);
        log.clear();
        assert!(log.is_empty());
        let seq = log.push(OutputLevel::Info, "b", None);
        assert_eq!(seq, 2);
        assert_eq!(log.len(), 1);
    }

    #[test]
    fn only_error_needs_focus_and_latest_error_seq() {
        assert!(!OutputLevel::Info.needs_focus());
        assert!(!OutputLevel::Success.needs_focus());
        assert!(!OutputLevel::Warn.needs_focus());
        assert!(OutputLevel::Error.needs_focus());

        let mut log = OutputLog::new();
        assert_eq!(log.last_error_seq(), None);
        log.push(OutputLevel::Error, "e1", None);
        log.push(OutputLevel::Info, "ok", None);
        log.push(OutputLevel::Error, "e2", None);
        assert_eq!(log.last_error_seq(), Some(3));
    }
}
