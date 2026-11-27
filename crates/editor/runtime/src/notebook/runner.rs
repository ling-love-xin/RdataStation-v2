// 责任: 笔记本"全部运行"的排程判据——一次只跑一格、按批量策略决定要不要下一格、
//       取消立刻停；执行序号的记账也在这里。
//
// 边界：**不提交、不取消、不碰执行器**。调用方拿 `next()` 去 `ExecService::submit`，
// 把结果种类回喂 `finished()`，把用户的"中断"回喂 `cancel()`。这样"跑不跑下一格"是一条
// 可复算的判据，不必先造出运行时才能测。
//
// 为什么单飞：同一文档一次只能跑一条（M3-2 的队列判据）；runner 若允许并发取格，
// 内核的 execution_count 与输出顺序都会乱。

use editor_model::ids::LangId;
use editor_model::result::ResultKind;

use crate::exec::policy::{BatchAction, BatchPolicy};

/// 参与"全部运行"的一格（只带排程需要的信息；代码在调用方）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunCell {
    id: String,
    lang: LangId,
}

impl RunCell {
    pub fn new(id: impl Into<String>, lang: LangId) -> Self {
        Self {
            id: id.into(),
            lang,
        }
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn lang(&self) -> LangId {
        self.lang
    }
}

/// 为什么停了（界面要据此说一句人话，而不是只显示"已停止"）
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stop {
    /// 用户点了中断
    Cancelled,
    /// 某一格失败且策略是"遇错即停"
    Failed {
        cell: String,
        reason: String,
    },
}

impl Stop {
    pub fn label(&self) -> String {
        match self {
            Stop::Cancelled => "已中断".to_string(),
            Stop::Failed { cell, reason } => {
                if reason.is_empty() {
                    format!("第 {cell} 格失败，已停止")
                } else {
                    format!("第 {cell} 格失败，已停止：{reason}")
                }
            }
        }
    }
}

pub struct NotebookRunner {
    policy: BatchPolicy,
    cells: Vec<RunCell>,
    /// 下一格的下标；`None` 表示不排了
    cursor: Option<usize>,
    /// 在跑的那一格（单飞：非 `None` 时 `next()` 不再给新格）
    in_flight: Option<usize>,
    /// 每格最近一次执行序号（0 = 从未执行，对齐 Jupyter 的 `In[n]`）
    executed: Vec<u32>,
    next_number: u32,
    stop: Option<Stop>,
}

impl NotebookRunner {
    pub fn new(policy: BatchPolicy, cells: Vec<RunCell>) -> Self {
        let len = cells.len();
        Self {
            policy,
            cells,
            cursor: if len == 0 { None } else { Some(0) },
            in_flight: None,
            executed: vec![0; len],
            next_number: 1,
            stop: None,
        }
    }

    pub fn policy(&self) -> BatchPolicy {
        self.policy
    }

    /// 取下一格（有在跑的格 / 已停 / 已跑完都返回 `None`）
    ///
    /// 取到即登记为"在跑"：不登记的话调用方连点两次会同时提交两格。
    pub fn next(&mut self) -> Option<&RunCell> {
        if self.in_flight.is_some() || self.stop.is_some() {
            return None;
        }
        let index = self.cursor?;
        self.in_flight = Some(index);
        self.cells.get(index)
    }

    /// 回喂一格的结果；返回值说明"下一格跑不跑"（与 `policy` 同一判据）
    pub fn finished(&mut self, kind: ResultKind, reason: &str) -> BatchAction {
        let Some(index) = self.in_flight.take() else {
            // 没在跑的格却收到结果：不认（避免迟到 / 抄错句柄把序号记歪）
            return BatchAction::Stop;
        };

        if kind != ResultKind::Cancelled {
            self.executed[index] = self.next_number;
            self.next_number += 1;
        }

        let action = self.policy.after(kind);
        match action {
            BatchAction::RunNext => {
                let following = index + 1;
                self.cursor = if following < self.cells.len() {
                    Some(following)
                } else {
                    None
                };
            }
            BatchAction::Stop => {
                self.cursor = None;
                self.stop = Some(match kind {
                    ResultKind::Cancelled => Stop::Cancelled,
                    _ => Stop::Failed {
                        cell: self.cells[index].id.clone(),
                        reason: reason.to_string(),
                    },
                });
            }
        }
        action
    }

    /// 用户中断：立刻停（在跑的格由调用方的取消路径收尾，这里只停"后续排程"）
    pub fn cancel(&mut self) {
        self.cursor = None;
        self.stop = Some(Stop::Cancelled);
    }

    pub fn stop(&self) -> Option<&Stop> {
        self.stop.as_ref()
    }

    /// 某一格最近一次执行序号（0 = 从未执行）
    pub fn executed(&self, cell: &str) -> u32 {
        self.cells
            .iter()
            .position(|candidate| candidate.id() == cell)
            .map(|index| self.executed[index])
            .unwrap_or(0)
    }

    /// 还没排出去的格数（在跑的那格不算）
    pub fn remaining(&self) -> usize {
        match (self.cursor, self.stop.is_some()) {
            (Some(index), false) => self.cells.len().saturating_sub(index),
            _ => 0,
        }
    }
}
