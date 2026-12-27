// 责任: 缩进规则 `IndentRules` 与三个纯文本操作（从内容检测缩进方式 / 转换缩进形式 / 裁剪行尾空白）。
//
// 边界（设计 §10.2）：
//   - 这里**只算文本**，不写回、不标脏：写回由宿主走 `runtime` 的编辑入口（转换与裁剪会改文本，
//     属于"一次可撤销的编辑"；检测只改规则本身，不产编辑）。
//   - 自动缩进（回车/粘贴时的层级推断）由 ui 在编辑动作里调用本规则，不在这里猜触发点：
//     触发点跟语言、选区、括号上下文都有关，塞进 model 只会变成第二个"模式分叉"。

/// 缩进规则（状态栏"缩进"入口读写的对象，也是语言默认值）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct IndentRules {
    /// 一个缩进层级等于多少个空格宽
    tab_size: usize,
    /// 是否用制表符缩进（true = hard tabs）
    hard_tabs: bool,
}

impl IndentRules {
    /// 一层的宽度下限是 1：0 会让"整除/取余"退化，也会让转换产出空缩进
    pub const fn new(tab_size: usize, hard_tabs: bool) -> Self {
        Self {
            // `usize::max` 不是 const 函数，这里手写
            tab_size: if tab_size == 0 { 1 } else { tab_size },
            hard_tabs,
        }
    }

    /// 默认：空格缩进、2 列（与旧实现一致）
    pub const fn spaces_2() -> Self {
        Self {
            tab_size: 2,
            hard_tabs: false,
        }
    }

    pub const fn tabs() -> Self {
        Self {
            tab_size: 2,
            hard_tabs: true,
        }
    }

    pub const fn tab_size(&self) -> usize {
        self.tab_size
    }

    pub const fn hard_tabs(&self) -> bool {
        self.hard_tabs
    }

    /// 一层的缩进串（状态栏与"缩进层级"提示直接显示它）
    pub fn unit(&self) -> String {
        if self.hard_tabs {
            "\t".to_string()
        } else {
            " ".repeat(self.tab_size)
        }
    }

    /// 从内容推断缩进方式（VSCode 同款启发式）
    ///
    /// 找**第一个含前导空白**的非空行：以制表符开头 → 制表符缩进；否则用该行的前导空格数做宽度；
    /// 全文件都没有缩进 → 默认空格 2。
    pub fn detect(text: &str) -> Self {
        for line in text.lines() {
            if line.is_empty() {
                continue;
            }
            let lead = line.len() - line.trim_start_matches([' ', '\t']).len();
            if lead == 0 {
                continue;
            }
            if line.as_bytes().first() == Some(&b'\t') {
                return Self::tabs();
            }
            return Self::new(lead, false);
        }
        Self::spaces_2()
    }

    /// 把每行前导缩进重写成本规则的形式
    ///
    /// - `hard_tabs` 为真：按 `tab_size` 整除成制表符，余数补空格；
    /// - 为假：全部展开成空格（按视觉宽度）。
    ///   正文与换行符原样保留（行尾 `\r` 属于行尾，不参与缩进）。
    pub fn convert(&self, text: &str) -> String {
        let tab_size = self.tab_size;
        let mut out = String::with_capacity(text.len());
        for line in text.split_inclusive('\n') {
            let has_newline = line.ends_with('\n');
            let body = if has_newline {
                &line[..line.len() - 1]
            } else {
                line
            };
            let indent_end = body
                .find(|c: char| c != ' ' && c != '\t')
                .unwrap_or(body.len());
            let (indent, rest) = body.split_at(indent_end);
            let width = indent
                .chars()
                .map(|c| if c == '\t' { tab_size } else { 1 })
                .sum::<usize>();
            if self.hard_tabs {
                let tabs = width / tab_size;
                let spaces = width % tab_size;
                out.push_str(&"\t".repeat(tabs));
                out.push_str(&" ".repeat(spaces));
            } else {
                out.push_str(&" ".repeat(width));
            }
            out.push_str(rest);
            if has_newline {
                out.push('\n');
            }
        }
        out
    }
}

/// 去掉每行行尾的空白（空格 / 制表符），保留换行符（含 CRLF 的 `\r` 与末尾空行的换行）
pub fn trim_trailing_whitespace(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        let has_newline = line.ends_with('\n');
        // 先剥 `\n`；`\r` 不是空白，会被 trim 挡住，所以单独拎出来
        let content = if has_newline {
            &line[..line.len() - 1]
        } else {
            line
        };
        let (trimmed, carriage) = match content.strip_suffix('\r') {
            Some(stripped) => (stripped, "\r"),
            None => (content, ""),
        };
        out.push_str(trimmed.trim_end_matches([' ', '\t']));
        out.push_str(carriage);
        if has_newline {
            out.push('\n');
        }
    }
    out
}
