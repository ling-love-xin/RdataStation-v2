// 责任: Process 后端的适配层——把 `ExecRequest` 的 `RunSpec` 交给 `process::run_streaming`
//       真跑，把运行结果翻成 `Envelope`，并把"取消"接到本请求自己的停止标志上。
//
// 边界：
//   - 启动 / 收流 / 解码 / 树杀全在 `process/mod.rs`，这里不复制任何一条；
//   - 一次 `run` 只认自己那条句柄的停止标志（同一后端并发跑两条时不会互相误杀）；
//   - 结果形态：有输出 → `Outcome::Stream`；空输出 → `Outcome::Message(一句话)`；
//     非零退出 / 超时 / 写码失败 → `Outcome::Error`，原因取 stderr 尾部（没有就报退出码）。

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use editor_model::contract::exec::{ChunkSink, ExecBackend, ExecHandle, ExecRequest};
use editor_model::contract::{BoxFuture, ContractError};
use editor_model::result::{Envelope, Outcome, Stream, StreamChunk};
use editor_model::session::{BackendKind, ExecTarget};

use crate::process::{self, CancelProbe, run_streaming};

/// 错误消息里最多带多少字的 stderr（长堆栈截尾，保留最有用的最后几行）
const STDERR_TAIL: usize = 400;

pub struct ProcessBackend {
    /// 单次运行的硬超时（毫秒）。**运行期可变**：设置页 `editor.env_timeout_ms` 是立即生效档，
    /// 改完下一次执行就该用新值，所以这里存的是共享单元而不是拷贝进来的数字。
    /// 0 视为由调用方另有时限，实际仍给 1ms 下限
    timeout_ms: Arc<AtomicU64>,
    /// 在跑的请求：`handle` → 停止标志。`cancel` 只翻自己那条
    stops: Mutex<BTreeMap<String, Arc<AtomicBool>>>,
}

impl ProcessBackend {
    pub fn new(timeout_ms: u64) -> Self {
        Self::with_live_timeout(Arc::new(AtomicU64::new(timeout_ms)))
    }

    /// 用外部持有的超时单元建后端：设置变更侧改单元，下一次 `run` 就吃新值
    pub fn with_live_timeout(timeout_ms: Arc<AtomicU64>) -> Self {
        Self {
            timeout_ms,
            stops: Mutex::new(BTreeMap::new()),
        }
    }

    /// 当前生效的超时（毫秒）。读口给装配侧与用例确认"设置真的传到后端了"
    pub fn timeout_ms(&self) -> u64 {
        self.timeout_ms.load(Ordering::Relaxed)
    }

    fn stop_for(&self, handle: &str) -> Arc<AtomicBool> {
        let mut map = self
            .stops
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Arc::clone(map.entry(handle.to_string()).or_default())
    }

    fn forget(&self, handle: &str) {
        self.stops
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(handle);
    }

    fn spec_of(request: &ExecRequest) -> Result<&editor_model::session::RunSpec, ContractError> {
        match request.target() {
            ExecTarget::Process(spec) => Ok(spec),
            _ => Err(ContractError::new("进程后端收到的不是进程目标")),
        }
    }
}

/// 非零退出 / 失败时给用户看的原因：优先 stderr 尾部（有内容才截），否则用 `summary`
fn failure_reason(outcome: &process::ProcessOutcome) -> String {
    let tail = outcome.stderr.trim_end();
    if tail.is_empty() {
        return outcome.summary();
    }
    let chars: Vec<char> = tail.chars().collect();
    if chars.len() <= STDERR_TAIL {
        tail.to_string()
    } else {
        let start: String = chars[chars.len() - STDERR_TAIL..].iter().collect();
        format!("…{start}")
    }
}

fn envelope_of(request: &ExecRequest, outcome: process::ProcessOutcome) -> Envelope {
    let elapsed = Some(outcome.duration_ms);
    let result = if outcome.cancelled {
        Outcome::Cancelled
    } else if outcome.timed_out {
        Outcome::Error(format!("执行超时已终止：{}", outcome.summary()))
    } else if !outcome.succeeded() {
        Outcome::Error(failure_reason(&outcome))
    } else if outcome.stdout.is_empty() && outcome.stderr.is_empty() {
        Outcome::Message(outcome.summary())
    } else {
        let mut chunks = Vec::new();
        if !outcome.stdout.is_empty() {
            chunks.push(StreamChunk::new(Stream::Stdout, outcome.stdout));
        }
        if !outcome.stderr.is_empty() {
            chunks.push(StreamChunk::new(Stream::Stderr, outcome.stderr));
        }
        Outcome::Stream(chunks)
    };
    Envelope::new(
        request.document().as_str(),
        request.handle(),
        elapsed,
        result,
    )
}

impl ExecBackend for ProcessBackend {
    fn kind(&self) -> BackendKind {
        BackendKind::Process
    }

    fn available(&self) -> bool {
        // 程序存不存在由一次真实启动给出结论（`ContractError` 带原因），不在这里预判
        true
    }

    fn run<'a>(
        &'a self,
        request: ExecRequest,
        sink: ChunkSink,
    ) -> BoxFuture<'a, Result<Envelope, ContractError>> {
        Box::pin(async move {
            // 不做"空代码就拒绝"：进程的脚本常常是空的（程序与参数在 RunSpec 里，代码走 stdin
            // 可留空，例如 `cmd /C echo hi`），在这里拦会误杀合法的进程目标
            let spec = Self::spec_of(&request)?.clone();
            let handle = request.handle().to_string();
            let stop = self.stop_for(&handle);
            let probe: CancelProbe = {
                let stop = Arc::clone(&stop);
                Arc::new(move || stop.load(Ordering::SeqCst))
            };

            let started = Instant::now();
            // 超时在开跑这一刻取：设置改完，下一次执行（而不是下一次重启）就用新值
            let timeout_ms = self.timeout_ms();
            let outcome =
                run_streaming(&spec, request.code(), timeout_ms, Some(probe), Some(sink)).await;
            self.forget(&handle);

            let mut outcome = outcome?;
            // 进程侧没记时长时（写码失败早退）用编排侧耗时补齐
            if outcome.duration_ms == 0 {
                outcome.duration_ms = started.elapsed().as_millis() as u64;
            }
            Ok(envelope_of(&request, outcome))
        })
    }

    fn cancel(&self, handle: &ExecHandle) -> bool {
        // 只翻"已经在跑"的那条：还没开跑（排队中 / 从未提交）时这里没有标志，
        // 照实返回 false，让上层去走"撤出队列"这条路，而不是伪造一个受理
        let stop = self
            .stops
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(handle.key())
            .cloned();
        match stop {
            Some(stop) => {
                stop.store(true, Ordering::SeqCst);
                true
            }
            None => false,
        }
    }
}
