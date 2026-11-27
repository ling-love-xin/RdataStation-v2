// 责任: 测试用假后端——L2 矩阵的驱动件（可配可用性 / 结果 / 失败 / 取消受理 / 让出次数）。
//
// 为什么放在 lib 而不是 `#[cfg(test)]`：集成测试（`tests/*.rs`）看不到 cfg(test) 里的项，
// 而 M3-8 的矩阵要反复造不同形状的后端。它不是生产实现：没有 IO、不碰连接，只在测试与
// 装配冒烟里用；`kind` 由调用方指定，便于替换任意一种真实后端。

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use editor_model::contract::exec::{ExecBackend, ExecHandle, ExecRequest};
use editor_model::contract::{BoxFuture, ContractError};
use editor_model::result::{Envelope, Outcome};
use editor_model::session::BackendKind;

pub struct FakeBackend {
    kind: BackendKind,
    available: bool,
    outcome: Outcome,
    failure: Option<ContractError>,
    /// 产出前让出几次（0 = 第一次 poll 就返回）
    yields: usize,
    /// 一直等取消位（配合"取消后才返回 Cancelled"的用例）
    wait_for_cancel: bool,
    /// 取消是否受理（false = 模拟"停不下来的后端"）
    cancel_accepted: bool,
    cancelled: AtomicBool,
    runs: AtomicUsize,
    cancels: AtomicUsize,
}

impl FakeBackend {
    pub fn new(kind: BackendKind, outcome: Outcome) -> Self {
        Self {
            kind,
            available: true,
            outcome,
            failure: None,
            yields: 0,
            wait_for_cancel: false,
            cancel_accepted: true,
            cancelled: AtomicBool::new(false),
            runs: AtomicUsize::new(0),
            cancels: AtomicUsize::new(0),
        }
    }

    /// 返回 `Err`（编排侧应把它翻成 `Outcome::Error` 的信封）
    pub fn failing(kind: BackendKind, message: impl Into<String>) -> Self {
        let mut backend = Self::new(kind, Outcome::Message(String::new()));
        backend.failure = Some(ContractError::new(message));
        backend
    }

    /// 不可用（连接断开 / 解释器未装）：提交应被同步拒绝
    pub fn unavailable(kind: BackendKind) -> Self {
        let mut backend = Self::new(kind, Outcome::Message(String::new()));
        backend.available = false;
        backend
    }

    pub fn with_yields(mut self, yields: usize) -> Self {
        self.yields = yields;
        self
    }

    /// 跑起来就等取消：取消位为真才返回 `Cancelled`
    pub fn waiting_for_cancel(mut self, accepted: bool) -> Self {
        self.wait_for_cancel = true;
        self.cancel_accepted = accepted;
        self
    }

    pub fn runs(&self) -> usize {
        self.runs.load(Ordering::SeqCst)
    }

    pub fn cancels(&self) -> usize {
        self.cancels.load(Ordering::SeqCst)
    }

    pub fn was_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }
}

impl ExecBackend for FakeBackend {
    fn kind(&self) -> BackendKind {
        self.kind
    }

    fn available(&self) -> bool {
        self.available
    }

    fn run<'a>(&'a self, request: ExecRequest) -> BoxFuture<'a, Result<Envelope, ContractError>> {
        Box::pin(async move {
            self.runs.fetch_add(1, Ordering::SeqCst);
            for _ in 0..self.yields {
                tokio::task::yield_now().await;
            }
            if let Some(error) = &self.failure {
                return Err(error.clone());
            }
            if self.wait_for_cancel {
                // 上限只是防"取消永远没到"时测试挂死；正常用例在几次让出内就会返回
                for _ in 0..10_000 {
                    if self.cancelled.load(Ordering::SeqCst) {
                        return Ok(Envelope::new(
                            request.document().as_str(),
                            request.handle(),
                            None,
                            Outcome::Cancelled,
                        ));
                    }
                    tokio::task::yield_now().await;
                }
                return Ok(Envelope::new(
                    request.document().as_str(),
                    request.handle(),
                    None,
                    Outcome::Message("等待取消超时（假后端）".to_string()),
                ));
            }
            let outcome = if self.cancelled.load(Ordering::SeqCst) {
                Outcome::Cancelled
            } else {
                self.outcome.clone()
            };
            Ok(Envelope::new(
                request.document().as_str(),
                request.handle(),
                None,
                outcome,
            ))
        })
    }

    fn cancel(&self, _handle: &ExecHandle) -> bool {
        self.cancels.fetch_add(1, Ordering::SeqCst);
        if self.cancel_accepted {
            self.cancelled.store(true, Ordering::SeqCst);
        }
        self.cancel_accepted
    }
}
