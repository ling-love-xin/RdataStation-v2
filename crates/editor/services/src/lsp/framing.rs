// 责任: LSP 传输层的 `Content-Length` 头帧编解码（纯函数：字节 ↔ 消息，不碰进程与 I/O）。
//
// 与插件分帧的区别（别混）：插件 D5 分帧是"4B 大端整帧长 + 1B 种类 + 内容"（面向数据库驱动）；
// LSP 分帧是 HTTP 风格头 + 空行 + JSON 正文（行业标准）。
//
// 纪律：
// - 不猜测长度：头里声明多少就等多少；头畸形（缺 `Content-Length`、非数字、负数、前导零）
//   直接报错，**不试图修复**——对端是外部程序，协议畸形宁可报错也不猜。
// - 一次可能读回**多条**消息，也可能只读到**半条**；两种都由调用方把剩余缓冲续喂。
// - 正文长度有上限（防御恶意 / 损坏的巨型帧导致无界分配）。

use std::fmt;

/// 一条 LSP 消息 = 头之后那段 JSON 正文（**字节**，未解析；解析归 `client`）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    /// 头里声明的正文长度（字节）
    pub content_length: usize,
    /// 正文（JSON，未解析）
    pub body: Vec<u8>,
}

/// 帧解析错误（对端协议畸形时给可读原因）
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FrameError {
    /// 头里没有 `Content-Length`
    MissingHeader,
    /// `Content-Length` 不是合法的非负十进制整数（含前导零、空串、带符号）
    InvalidLength(String),
    /// 头声明长度超出上限
    LengthTooLarge { declared: usize, limit: usize },
}

impl fmt::Display for FrameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingHeader => write!(f, "LSP 头缺少 Content-Length"),
            Self::InvalidLength(raw) => write!(f, "Content-Length 不是合法数字：{raw:?}"),
            Self::LengthTooLarge { declared, limit } => {
                write!(f, "Content-Length {declared} 超过上限 {limit}")
            }
        }
    }
}

impl std::error::Error for FrameError {}

/// 单条正文的字节数上限（正常诊断 / 补全远小于此）
pub const MAX_BODY_BYTES: usize = 32 * 1024 * 1024;

/// 把一条正文编码成完整帧（`Content-Length: N\r\n\r\n{body}`）
pub fn encode(body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(32 + body.len());
    out.extend_from_slice(format!("Content-Length: {}\r\n\r\n", body.len()).as_bytes());
    out.extend_from_slice(body);
    out
}

/// 从缓冲里解析**尽可能多**的完整帧；返回（帧列表，剩余缓冲）。
///
/// - 缓冲不足一个头 / 头完整但正文没到齐 → `Ok(([], buf))`（继续等）
/// - 头畸形 / 长度越界 → `Err(FrameError)`（不丢缓冲，由调用方决定断开）
pub fn parse(mut buf: &[u8], limit: usize) -> Result<(Vec<Frame>, &[u8]), FrameError> {
    let mut frames = Vec::new();
    loop {
        let header_end = match find_header_end(buf) {
            Some(pos) => pos,
            None => return Ok((frames, buf)),
        };
        let content_length = parse_length(&buf[..header_end])?;
        if content_length > limit {
            return Err(FrameError::LengthTooLarge {
                declared: content_length,
                limit,
            });
        }
        let body_start = header_end + 4;
        let body_end = body_start + content_length;
        if body_end > buf.len() {
            // 正文没到齐：整条留下，等更多字节
            return Ok((frames, buf));
        }
        frames.push(Frame {
            content_length,
            body: buf[body_start..body_end].to_vec(),
        });
        buf = &buf[body_end..];
    }
}

/// 找 `\r\n\r\n` 的位置（返回它**起始**处的下标）
fn find_header_end(buf: &[u8]) -> Option<usize> {
    if buf.len() < 4 {
        return None;
    }
    buf.windows(4).position(|window| window == b"\r\n\r\n")
}

/// 从头文本里解析 `Content-Length: N`（头名大小写不敏感，其余头忽略）
fn parse_length(header: &[u8]) -> Result<usize, FrameError> {
    let text = String::from_utf8_lossy(header);
    let raw = text
        .lines()
        .find_map(|line| {
            let line = line.trim();
            line.to_ascii_lowercase()
                .strip_prefix("content-length:")
                .map(|rest| rest.trim().to_owned())
        })
        .ok_or(FrameError::MissingHeader)?;
    // 只认十进制非负整数；`12abc` / `-1` / 空串 / 前导零一律拒绝
    let digits_ok = !raw.is_empty()
        && raw.chars().all(|ch| ch.is_ascii_digit())
        && !(raw.len() > 1 && raw.starts_with('0'));
    if !digits_ok {
        return Err(FrameError::InvalidLength(raw));
    }
    raw.parse::<usize>()
        .map_err(|_| FrameError::InvalidLength(raw))
}
