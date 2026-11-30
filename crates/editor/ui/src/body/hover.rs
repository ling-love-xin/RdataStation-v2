// 责任: hover 卡片的内容模型——把 model 的 `HoverInfo` 的 Markdown 拆成可渲染的段落与代码块，
// 并给出摘要与总量上限。**只产出数据**：卡片容器、定位与延迟由宿主负责（M4-6 只到内容层，
// 真正的浮层挂在 M4-12 的有窗口组）。
//
// 为什么不直接把 Markdown 原样交给渲染器：两处都要用同一份内容（悬浮卡片与状态栏摘要），
// 摘要只能取"第一条有内容的行"，而代码围栏必须去掉围栏行本身；在渲染期临时切字符串会把
// 同一件事算四遍。

/// 卡片内容总量上限（字节）。超限截断并标记，避免一个大 hover 把弹层撑到不可读。
///
/// 名字带 `HOVER_` 前缀：与折叠计算的 `editor_model::fold::MAX_BYTES`（1 MB）不是一回事，
/// 裸名 `MAX_BYTES` 在 `ui_guard` 的跨 crate 同名常量守门里撞成"分叉"。
pub const HOVER_MAX_BYTES: usize = 4096;

/// 卡片里的一段
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Block {
    /// 普通文本（保留 Markdown 原文里的行内标记，渲染器自己处理）
    Text(String),
    /// 代码块（`lang` 可能为空：围栏后没写语言）
    Code { lang: Option<String>, body: String },
}

impl Block {
    pub fn is_empty(&self) -> bool {
        match self {
            Self::Text(text) => text.trim().is_empty(),
            Self::Code { body, .. } => body.trim().is_empty(),
        }
    }
}

/// 一张 hover 卡片的内容
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HoverContent {
    blocks: Vec<Block>,
    truncated: bool,
}

impl HoverContent {
    pub fn is_empty(&self) -> bool {
        self.blocks.iter().all(Block::is_empty)
    }

    pub fn blocks(&self) -> &[Block] {
        &self.blocks
    }

    /// 内容被截断过（状态栏要能说"内容过长，已截断"）
    pub fn truncated(&self) -> bool {
        self.truncated
    }

    /// 单行摘要：第一段有内容的文本行；没有文本时取第一段代码的第一行
    ///
    /// 摘要按字符截 80 个，超出加省略号——状态栏只有一行。
    pub fn summary(&self) -> Option<String> {
        for block in &self.blocks {
            match block {
                Block::Text(text) => {
                    if let Some(line) = text.lines().find(|line| !line.trim().is_empty()) {
                        return Some(clip(line.trim(), 80));
                    }
                }
                Block::Code { body, .. } => {
                    if let Some(line) = body.lines().find(|line| !line.trim().is_empty()) {
                        return Some(clip(line.trim(), 80));
                    }
                }
            }
        }
        None
    }
}

/// 由 Markdown 构造卡片内容
///
/// 解析规则刻意只有两条：
/// - 以 ```` ``` ```` 开头的行翻代码块，围栏后的第一个词当语言；
/// - 其它行累积成文本段（空行归入同一段，保持段内换行）。
///
/// 没有围栏闭合时把剩余行都算进代码块（原文末尾被截断是常态，不该丢掉内容）。
pub fn from_markdown(markdown: &str) -> HoverContent {
    let mut blocks: Vec<Block> = Vec::new();
    let mut text = String::new();
    let mut code: Option<(Option<String>, String)> = None;
    let mut consumed = 0usize;
    let mut truncated = false;

    for line in markdown.lines() {
        if consumed >= HOVER_MAX_BYTES {
            truncated = true;
            break;
        }
        // 单行也可能自己就超限（服务端把整段塞成一行）：这一行只吃进还装得下的部分
        let room = HOVER_MAX_BYTES - consumed;
        let line = if line.len() > room {
            truncated = true;
            clip_to_bytes(line, room)
        } else {
            line
        };
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") {
            match code.take() {
                Some((lang, body)) => {
                    if !body.trim().is_empty() {
                        blocks.push(Block::Code { lang, body });
                    }
                }
                None => {
                    flush_text(&mut blocks, &mut text);
                    let lang = trimmed.trim_start_matches('`').trim();
                    let lang = if lang.is_empty() { None } else { Some(lang.to_string()) };
                    code = Some((lang, String::new()));
                }
            }
            consumed += line.len() + 1;
            continue;
        }
        consumed += line.len() + 1;
        match code.as_mut() {
            Some((_, body)) => {
                body.push_str(line);
                body.push('\n');
            }
            None => {
                text.push_str(line);
                text.push('\n');
            }
        }
        if truncated {
            break;
        }
    }
    if let Some((lang, body)) = code {
        if !body.trim().is_empty() {
            blocks.push(Block::Code { lang, body: body.trim_end().to_string() });
        }
    }
    flush_text(&mut blocks, &mut text);

    HoverContent {
        blocks,
        truncated,
    }
}

fn flush_text(blocks: &mut Vec<Block>, text: &mut String) {    let trimmed = text.trim_end();
    if !trimmed.trim().is_empty() {
        blocks.push(Block::Text(trimmed.to_string()));
    }
    text.clear();
}

/// 按字符截断（中文按字符算，不按字节）
fn clip(text: &str, max_chars: usize) -> String {
    let mut out: String = text.chars().take(max_chars).collect();
    if text.chars().count() > max_chars {
        out.push('…');
    }
    out
}

/// 按字节截断但不切断字符（`room` 必须 ≤ `text.len()`）
fn clip_to_bytes(text: &str, room: usize) -> &str {
    let mut end = room.min(text.len());
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}
