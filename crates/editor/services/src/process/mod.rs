// 责任: 进程后端的数据面——按 RunSpec 启动、代码走 stdin、并发收 stdout/stderr、超时或取消时
//       终止进程树、把字节解成带「是否含非 UTF-8 字节」标记的文本、给出退出码与耗时。
//
// 不拆理由: 启动、收流、终止、解码共用同一个子进程句柄与同一条时间线；拆开就要在两处
// 各自持有半条生命周期（旧实现里"杀进程后补读残余输出"正是靠同一份句柄才能做对）。
//
// 编排（队列 / 取消令牌 / 事件归一）不在这里：那是 M3 runtime 的 `backend/process.rs`。

pub mod env;
pub mod job;

use std::sync::Arc;
use std::time::{Duration, Instant};

use editor_model::contract::ContractError;
use editor_model::result::Stream;
use editor_model::session::RunSpec;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;
use tokio::time::timeout;

/// 取消探针：调用方（运行期的取消令牌）只暴露"现在该不该停"，不把令牌类型漏进服务层
pub type CancelProbe = Arc<dyn Fn() -> bool + Send + Sync>;

/// 取消判定的轮询间隔：50ms 对人手操作足够快，又不至于把 CPU 烧在一个空转循环上
const CANCEL_POLL: Duration = Duration::from_millis(50);

/// 杀进程后收残余输出的宽限期（孙进程继承写端时，管道可能要等到它才 EOF）
const DRAIN_GRACE: Duration = Duration::from_millis(500);

/// 一次进程执行的结果
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessOutcome {
    /// 正常退出时的退出码；被超时 / 取消杀掉时为 `None`（杀出来的码不代表脚本结论）
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    /// 输出里有非 UTF-8 字节（已按替换字符显示）：UI 据此提示"编码可能不是 UTF-8"
    pub stdout_non_utf8: bool,
    pub stderr_non_utf8: bool,
    pub timed_out: bool,
    pub cancelled: bool,
    pub duration_ms: u64,
    /// 终止动作的结论（正常退出时为 `None`）
    pub kill: Option<job::KillReport>,
}

impl ProcessOutcome {
    /// 脚本自己成功退出了（0 且没有被杀）
    pub fn succeeded(&self) -> bool {
        !self.timed_out && !self.cancelled && self.exit_code == Some(0)
    }

    /// 结果卡 / 状态栏的一句话
    pub fn summary(&self) -> String {
        if self.cancelled {
            return format!("已取消（{} ms）", self.duration_ms);
        }
        if self.timed_out {
            return format!("超时已终止（{} ms）", self.duration_ms);
        }
        match self.exit_code {
            Some(0) => format!("完成（{} ms）", self.duration_ms),
            Some(code) => format!("退出码 {code}（{} ms）", self.duration_ms),
            None => format!("进程已结束但没有退出码（{} ms）", self.duration_ms),
        }
    }
}

/// 跑一次进程（`code` 原样写进 stdin，写完即关 → 子进程读到 EOF）
///
/// 为什么代码走 stdin 不走 `-c`：Windows 的引号规则 + 命令行长度上限会把长脚本直接炸掉
/// （旧实现踩过），stdin 没有这两个问题。
pub async fn run(
    spec: &RunSpec,
    code: &str,
    timeout_ms: u64,
    cancelled: Option<CancelProbe>,
) -> Result<ProcessOutcome, ContractError> {
    let mut command = Command::new(spec.program());
    command
        .args(spec.args())
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    if let Some(cwd) = spec.cwd() {
        command.current_dir(cwd);
    }
    for (key, value) in spec.env() {
        command.env(key, value);
    }

    let mut child = command
        .spawn()
        .map_err(|error| ContractError::new(format!("启动失败：{} —— {error}", spec.label())))?;
    let started = Instant::now();

    // 写完就 drop（关管道）：不关的话子进程永远等不到 EOF，表现为"假死到超时"
    if let Some(mut stdin) = child.stdin.take() {
        if !code.is_empty() {
            stdin
                .write_all(code.as_bytes())
                .await
                .map_err(|error| ContractError::new(format!("写入代码失败：{error}")))?;
        }
    }

    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| ContractError::new("无法获取子进程 stdout"))?;
    let mut stderr = child
        .stderr
        .take()
        .ok_or_else(|| ContractError::new("无法获取子进程 stderr"))?;
    let mut out_buf = Vec::new();
    let mut err_buf = Vec::new();

    // 并发收尽两路输出再等退出：只 `wait` 不收，管道会填满 → 子进程写不完 → 死等到超时
    let end = {
        let io = async {
            let _ = tokio::join!(
                tokio::io::copy(&mut stdout, &mut out_buf),
                tokio::io::copy(&mut stderr, &mut err_buf),
            );
            child.wait().await
        };
        tokio::select! {
            _ = wait_cancel(cancelled.clone()) => Terminal::Cancelled,
            result = timeout(Duration::from_millis(timeout_ms.max(1)), io) => match result {
                Ok(status) => Terminal::Finished(status),
                Err(_) => Terminal::TimedOut,
            },
        }
    };

    let mut kill = None;
    let (exit_code, timed_out, cancelled_flag) = match end {
        Terminal::Finished(status) => {
            let status = status
                .map_err(|error| ContractError::new(format!("等待子进程失败：{error}")))?;
            (status.code(), false, false)
        }
        Terminal::TimedOut => {
            kill = Some(
                terminate(
                    &mut child,
                    &mut stdout,
                    &mut stderr,
                    &mut out_buf,
                    &mut err_buf,
                )
                .await,
            );
            (None, true, false)
        }
        Terminal::Cancelled => {
            kill = Some(
                terminate(
                    &mut child,
                    &mut stdout,
                    &mut stderr,
                    &mut out_buf,
                    &mut err_buf,
                )
                .await,
            );
            (None, false, true)
        }
    };

    let (stdout_text, stdout_non_utf8) = decode(&out_buf);
    let (stderr_text, stderr_non_utf8) = decode(&err_buf);
    Ok(ProcessOutcome {
        exit_code,
        stdout: stdout_text,
        stderr: stderr_text,
        stdout_non_utf8,
        stderr_non_utf8,
        timed_out,
        cancelled: cancelled_flag,
        duration_ms: started.elapsed().as_millis() as u64,
        kill,
    })
}

/// 三种收尾（私有：特意不叫 `Outcome`，免得和 `result::Outcome` 撞名）
#[derive(Debug)]
enum Terminal {
    Finished(std::io::Result<std::process::ExitStatus>),
    TimedOut,
    Cancelled,
}

/// 超时 / 取消后的收尾：先杀树（Windows `taskkill /T`），再补杀直接子进程，最后收残余输出
///
/// 补杀直接子进程是必须的：taskkill 不在 PATH、或非 Windows 时"树"没有被杀，至少保证
/// 自己 spawn 的那个会退，不会留下一个永远读不到 EOF 的管道。
async fn terminate(
    child: &mut tokio::process::Child,
    stdout: &mut tokio::process::ChildStdout,
    stderr: &mut tokio::process::ChildStderr,
    out_buf: &mut Vec<u8>,
    err_buf: &mut Vec<u8>,
) -> job::KillReport {
    let report = job::kill_tree(child.id());
    let _ = child.start_kill();
    let _ = child.wait().await;
    // 残余输出只等一个宽限期：孙进程会继承 stdout 写端，树没杀干净时 `copy` 永远等不到 EOF。
    // 宽限期到就放弃这一路（已收到的字节仍保留），而不是把界面挂死在"清理输出"上。
    let _ = timeout(DRAIN_GRACE, async {
        let _ = tokio::join!(
            tokio::io::copy(stdout, out_buf),
            tokio::io::copy(stderr, err_buf),
        );
    })
    .await;
    report
}

/// 取消探针的等待：没有探针就永远挂起（`select!` 的另一支负责结束）
async fn wait_cancel(probe: Option<CancelProbe>) {
    match probe {
        None => std::future::pending::<()>().await,
        Some(probe) => loop {
            if probe() {
                return;
            }
            tokio::time::sleep(CANCEL_POLL).await;
        },
    }
}

/// 字节 → 文本，并如实报告"是否含非 UTF-8"
///
/// 不做编码猜测：Windows 上的 GBK 输出会被标成非 UTF-8（UI 提示一句），
/// 而不是悄悄按 UTF-8 解成乱码还宣称成功。
pub fn decode(bytes: &[u8]) -> (String, bool) {
    match std::str::from_utf8(bytes) {
        Ok(text) => (text.to_string(), false),
        Err(_) => (String::from_utf8_lossy(bytes).into_owned(), true),
    }
}

/// 按字节上限切块（只在字符边界切；超长单字符自己成块，不丢不裂）
///
/// 流式输出要按块追加（一次 `print` 一行 vs 一大段），但字节上限不能切断 UTF-8 字符，
/// 否则 UI 会在半个汉字处出现替换符。
pub fn split_chunks(text: &str, max_bytes: usize) -> Vec<&str> {
    let limit = max_bytes.max(1);
    let mut chunks = Vec::new();
    let mut start = 0;
    let mut size = 0;
    for (index, character) in text.char_indices() {
        let width = character.len_utf8();
        if size + width > limit && size > 0 {
            chunks.push(&text[start..index]);
            start = index;
            size = 0;
        }
        size += width;
    }
    if start < text.len() {
        chunks.push(&text[start..]);
    }
    chunks
}

/// 流式版：边读边把"到换行/或攒够一行的段落"推给 `sink`，返回值和 `run` 同形
///
/// 与 `run` 的差别只有交付时机：`run` 攒完整段再返回，本函数让界面先看到前几行。
/// **切块只切在换行处**——在字节上限处硬切会把 UTF-8 汉字切两半（`split_chunks` 的注释
/// 就是为这个写的）。代价：一条没有换行的超长输出（进度条）会攒到进程结束才显示。
pub async fn run_streaming(
    spec: &RunSpec,
    code: &str,
    timeout_ms: u64,
    cancelled: Option<CancelProbe>,
    sink: Option<editor_model::contract::exec::ChunkSink>,
) -> Result<ProcessOutcome, ContractError> {
    let mut command = Command::new(spec.program());
    command
        .args(spec.args())
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    if let Some(cwd) = spec.cwd() {
        command.current_dir(cwd);
    }
    for (key, value) in spec.env() {
        command.env(key, value);
    }

    let mut child = command
        .spawn()
        .map_err(|error| ContractError::new(format!("启动失败：{} —— {error}", spec.label())))?;
    let started = Instant::now();

    if let Some(mut stdin) = child.stdin.take() {
        if !code.is_empty() {
            stdin
                .write_all(code.as_bytes())
                .await
                .map_err(|error| ContractError::new(format!("写入代码失败：{error}")))?;
        }
    }

    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| ContractError::new("无法获取子进程 stdout"))?;
    let mut stderr = child
        .stderr
        .take()
        .ok_or_else(|| ContractError::new("无法获取子进程 stderr"))?;
    let mut pumps = (
        Pump::new(Stream::Stdout, sink.clone()),
        Pump::new(Stream::Stderr, sink),
    );

    let end = {
        let io = async {
            use tokio::io::AsyncReadExt as _;
            let mut out_buffer = vec![0u8; 8192];
            let mut err_buffer = vec![0u8; 8192];
            let mut closed = 0u8;
            while closed != 0b11 {
                tokio::select! {
                    read = stdout.read(&mut out_buffer), if closed & 0b01 == 0 => match read {
                        Ok(0) => closed |= 0b01,
                        Ok(count) => pumps.0.feed(&out_buffer[..count]),
                        Err(_) => closed |= 0b01,
                    },
                    read = stderr.read(&mut err_buffer), if closed & 0b10 == 0 => match read {
                        Ok(0) => closed |= 0b10,
                        Ok(count) => pumps.1.feed(&err_buffer[..count]),
                        Err(_) => closed |= 0b10,
                    },
                }
            }
            child.wait().await
        };
        tokio::select! {
            _ = wait_cancel(cancelled.clone()) => Terminal::Cancelled,
            result = timeout(Duration::from_millis(timeout_ms.max(1)), io) => match result {
                Ok(status) => Terminal::Finished(status),
                Err(_) => Terminal::TimedOut,
            },
        }
    };

    let mut kill = None;
    let (exit_code, timed_out, cancelled_flag) = match end {
        Terminal::Finished(status) => {
            let status = status
                .map_err(|error| ContractError::new(format!("等待子进程失败：{error}")))?;
            (status.code(), false, false)
        }
        Terminal::TimedOut => {
            kill = Some(
                terminate_pumps(&mut child, &mut stdout, &mut stderr, &mut pumps).await,
            );
            (None, true, false)
        }
        Terminal::Cancelled => {
            kill = Some(
                terminate_pumps(&mut child, &mut stdout, &mut stderr, &mut pumps).await,
            );
            (None, false, true)
        }
    };

    pumps.0.finish();
    pumps.1.finish();
    Ok(ProcessOutcome {
        exit_code,
        stdout: std::mem::take(&mut pumps.0.text),
        stderr: std::mem::take(&mut pumps.1.text),
        stdout_non_utf8: pumps.0.non_utf8,
        stderr_non_utf8: pumps.1.non_utf8,
        timed_out,
        cancelled: cancelled_flag,
        duration_ms: started.elapsed().as_millis() as u64,
        kill,
    })
}

/// 一路流的累积器：原文留一份（给 `ProcessOutcome`），到换行的段落推给 sink
struct Pump {
    stream: Stream,
    sink: Option<editor_model::contract::exec::ChunkSink>,
    text: String,
    pending: Vec<u8>,
    non_utf8: bool,
}

impl Pump {
    fn new(
        stream: Stream,
        sink: Option<editor_model::contract::exec::ChunkSink>,
    ) -> Self {
        Self {
            stream,
            sink,
            text: String::new(),
            pending: Vec::new(),
            non_utf8: false,
        }
    }

    fn feed(&mut self, bytes: &[u8]) {
        self.pending.extend_from_slice(bytes);
        loop {
            let cut = match self.pending.iter().position(|byte| *byte == b'\n') {
                Some(index) => index + 1,
                None if self.pending.len() >= 8192 => char_boundary_cut(&self.pending, 8192),
                None => break,
            };
            if cut == 0 {
                break;
            }
            let (part, bad) = decode(&self.pending[..cut]);
            self.text.push_str(&part);
            self.non_utf8 |= bad;
            if let Some(sink) = &self.sink {
                if !part.is_empty() {
                    sink(editor_model::result::StreamChunk::new(
                        self.stream,
                        part.clone(),
                    ));
                }
            }
            self.pending.drain(..cut);
        }
    }

    fn finish(&mut self) {
        if self.pending.is_empty() {
            return;
        }
        let (part, bad) = decode(&self.pending);
        self.text.push_str(&part);
        self.non_utf8 |= bad;
        if let Some(sink) = &self.sink {
            if !part.is_empty() {
                sink(editor_model::result::StreamChunk::new(
                    self.stream,
                    part.clone(),
                ));
            }
        }
        self.pending.clear();
    }
}

/// 无换行的长段落要在 `limit` 处切时，退到最近的字符边界；整段都不合法（GBK）就整段交付
fn char_boundary_cut(bytes: &[u8], limit: usize) -> usize {
    let end = limit.min(bytes.len());
    match std::str::from_utf8(&bytes[..end]) {
        Ok(_) => end,
        Err(error) => match error.valid_up_to() {
            0 => bytes.len(),
            valid => valid,
        },
    }
}

/// 流式路径的收尾：杀树 + 宽限期内把残余字节喂进 pump（不再重复解一遍）
async fn terminate_pumps(
    child: &mut tokio::process::Child,
    stdout: &mut tokio::process::ChildStdout,
    stderr: &mut tokio::process::ChildStderr,
    pumps: &mut (Pump, Pump),
) -> job::KillReport {
    let report = job::kill_tree(child.id());
    let _ = child.start_kill();
    let _ = child.wait().await;
    let _ = timeout(DRAIN_GRACE, async {
        use tokio::io::AsyncReadExt as _;
        let mut out_buffer = vec![0u8; 8192];
        let mut err_buffer = vec![0u8; 8192];
        let mut closed = 0u8;
        while closed != 0b11 {
            tokio::select! {
                read = stdout.read(&mut out_buffer), if closed & 0b01 == 0 => match read {
                    Ok(0) => closed |= 0b01,
                    Ok(count) => pumps.0.feed(&out_buffer[..count]),
                    Err(_) => closed |= 0b01,
                },
                read = stderr.read(&mut err_buffer), if closed & 0b10 == 0 => match read {
                    Ok(0) => closed |= 0b10,
                    Ok(count) => pumps.1.feed(&err_buffer[..count]),
                    Err(_) => closed |= 0b10,
                },
            }
        }
    })
    .await;
    report
}
