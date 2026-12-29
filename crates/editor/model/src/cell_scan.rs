// 责任: 分析模式（`Shape::Cells`）的**文本分格**——把一篇文本按 `# %%` 标记切成若干格，
// 只产出字节区间与标题 / 语言提示，不持有内容、不改文本。
//
// 口径（用户 2026-12-04 裁决「整篇文本按 `# %%` 切分」）：一份 `Shape::Cells` 文档就是
// **一篇普通文本** + 若干 `# %%` 分隔行；格不是独立存储单元，`cell.rs` 那套 `.rdsnote`
// 结构化单元（`Cell` / `CellSpec` / 落盘 JSON）与本模块无关，两者不互相转换。
//
// 边界: 本模块只做行扫描——不解析语言、不查注册表、不判能不能执行。`# %% [markdown]`
// 里的语言提示原样小写交出去，解析成 `LangId` 是调用方的事。

use std::ops::Range;

/// 分隔行的判据尾（`#` + 可选空白 + 这个）
const TAIL: &str = "%%";

/// 一格
///
/// `body` 不含分隔行本身：格的正文从分隔行**之后**开始，到下一个分隔行**之前**结束
/// （末格到文本末尾）。第一格允许没有分隔行（`marker: None`，正文从 0 起）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CellSpan {
    /// 分隔行（含行尾换行）；首格无头时为 `None`
    pub marker: Option<Range<usize>>,
    /// 正文区间（字节）
    pub body: Range<usize>,
    /// `# %% 标题` 里的标题（`# %% [markdown] 说明` 取括号之后那段）
    pub title: Option<String>,
    /// `# %% [markdown]` 里的语言提示（小写原文；没有括号则 `None`）
    pub lang: Option<String>,
}

impl CellSpan {
    /// 这一格在文本里的起点（有分隔行取分隔行起点，否则取正文起点）
    ///
    /// 光标落在分隔行上时"当前格"是**它下面那一格**——分隔行属于下一格的头部，
    /// 与 VSCode 一致（在 `# %%` 行按"运行本格"跑的是下面那格）。
    pub fn start(&self) -> usize {
        self.marker
            .as_ref()
            .map(|marker| marker.start)
            .unwrap_or(self.body.start)
    }
}

/// 整篇切分（顺序即文档顺序）
///
/// 空白的前导区不产格（打开一份以空行开头的笔记不该多出一个空格子）；分隔行之后即使
/// 什么都没有也算一格（用户敲下 `# %%` 就是要开新格，哪怕还没写内容）。
pub fn scan(text: &str) -> Vec<CellSpan> {
    // 先收全部分隔行（位置 + 标题 + 语言提示）
    let mut markers: Vec<(Range<usize>, Option<String>, Option<String>)> = Vec::new();
    let mut position = 0usize;
    for line in text.split_inclusive('\n') {
        let end = position + line.len();
        // 行尾的 `\r` / `\n` 不参与判据，但位置区间保留（`marker` 要吃掉整行）
        let content_end = position + line.trim_end_matches(['\r', '\n']).len();
        if let Some((title, lang)) = marker_of(&text[position..content_end]) {
            markers.push((position..end, title, lang));
        }
        position = end;
    }

    let mut spans = Vec::new();
    let first = markers
        .first()
        .map(|(marker, _, _)| marker.start)
        .unwrap_or(text.len());
    if !text[..first].trim().is_empty() {
        spans.push(CellSpan {
            marker: None,
            body: 0..first,
            title: None,
            lang: None,
        });
    }
    for (index, (marker, title, lang)) in markers.iter().enumerate() {
        let body = marker.end
            ..markers
                .get(index + 1)
                .map(|(next, _, _)| next.start)
                .unwrap_or(text.len());
        spans.push(CellSpan {
            marker: Some(marker.clone()),
            body,
            title: title.clone(),
            lang: lang.clone(),
        });
    }
    spans
}

/// 光标（字节偏移）落在第几格（0 基；越界取末格；空篇 `None`）
pub fn index_at(spans: &[CellSpan], offset: usize) -> Option<usize> {
    if spans.is_empty() {
        return None;
    }
    // 从后往前找第一个"起点不晚于光标"的格：分隔行属于它下面那一格
    spans
        .iter()
        .rposition(|span| span.start() <= offset)
        .or(Some(0))
}

/// 识别一行是不是分隔行；是则返回（标题, 语言提示）
///
/// 认 `# %%` / `#%%` / `  # %% 标题` / `# %% [markdown] 说明`；不认 `# %%%`（多一个百分号
/// 是别的写法，不是我们要的分隔）。`#` 之后允许空白，但 `%%` 之后不能再紧跟 `%`。
fn marker_of(line: &str) -> Option<(Option<String>, Option<String>)> {
    let rest = line.trim_start().strip_prefix('#')?;
    let rest = rest.trim_start().strip_prefix(TAIL)?;
    if rest.starts_with('%') {
        return None;
    }
    let rest = rest.trim();
    if rest.is_empty() {
        return Some((None, None));
    }
    // `[markdown]` / `[sql] 标题`：方括号里是语言提示，之后是标题
    if let Some(inner) = rest.strip_prefix('[')
        && let Some(close) = inner.find(']')
    {
        let lang = inner[..close].trim().to_lowercase();
        let title = inner[close + 1..].trim();
        return Some((
            (!title.is_empty()).then(|| title.to_string()),
            (!lang.is_empty()).then_some(lang),
        ));
    }
    Some((Some(rest.to_string()), None))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(text: &str, spans: &[CellSpan]) -> Vec<String> {
        spans
            .iter()
            .map(|span| text[span.body.clone()].to_string())
            .collect()
    }

    #[test]
    fn empty_text_has_no_cells() {
        assert!(scan("").is_empty());
        assert!(scan("  \n\n").is_empty(), "只有空白不产格");
    }

    #[test]
    fn text_without_marker_is_one_cell_without_head() {
        let text = "print(1)\nprint(2)\n";
        let spans = scan(text);
        assert_eq!(spans.len(), 1);
        assert_eq!(spans[0].marker, None);
        assert_eq!(spans[0].body, 0..text.len());
        assert_eq!(spans[0].title, None);
    }

    #[test]
    fn markers_split_the_text_and_keep_their_own_line() {
        let text = "# %%\na = 1\n# %%\nb = 2\n";
        let spans = scan(text);
        assert_eq!(spans.len(), 2);
        assert_eq!(texts(text, &spans), vec!["a = 1\n", "b = 2\n"]);
        assert_eq!(
            spans[0].marker.as_ref().map(|m| &text[m.clone()]),
            Some("# %%\n")
        );
        assert_eq!(
            spans[1].marker.as_ref().map(|m| &text[m.clone()]),
            Some("# %%\n")
        );
    }

    #[test]
    fn leading_blank_preamble_is_not_a_cell() {
        let text = "\n\n# %%\na = 1\n";
        let spans = scan(text);
        assert_eq!(spans.len(), 1, "空的前导区不产格");
        assert_eq!(texts(text, &spans), vec!["a = 1\n"]);
    }

    #[test]
    fn content_before_the_first_marker_stays_as_the_first_cell() {
        let text = "a = 1\n# %%\nb = 2\n";
        let spans = scan(text);
        assert_eq!(spans.len(), 2);
        assert_eq!(spans[0].marker, None, "首格没有分隔行");
        assert_eq!(texts(text, &spans), vec!["a = 1\n", "b = 2\n"]);
    }

    #[test]
    fn title_and_language_hint_are_read_from_the_marker() {
        let text = "# %% 第一格\n[a]\n# %% [markdown] 说明\n文字\n# %% [SQL]\nselect 1;\n";
        let spans = scan(text);
        assert_eq!(spans[0].title.as_deref(), Some("第一格"));
        assert_eq!(spans[0].lang, None);
        assert_eq!(spans[1].title.as_deref(), Some("说明"));
        assert_eq!(spans[1].lang.as_deref(), Some("markdown"));
        assert_eq!(spans[2].title, None);
        assert_eq!(spans[2].lang.as_deref(), Some("sql"), "语言提示统一小写");
    }

    #[test]
    fn marker_spellings_and_near_misses() {
        let text = "#%%\na\n  # %%\nb\n# %%%\nc\n";
        let spans = scan(text);
        // `#%%` 与带前导空白的 `# %%` 都认；`# %%%` 不认 → 第三个 `#` 行留在第二格正文里
        assert_eq!(spans.len(), 2);
        assert_eq!(texts(text, &spans), vec!["a\n", "b\n# %%%\nc\n"]);
    }

    #[test]
    fn empty_trailing_cell_still_counts() {
        let text = "# %%\na\n# %%\n";
        let spans = scan(text);
        assert_eq!(spans.len(), 2);
        assert_eq!(
            spans[1].body,
            text.len()..text.len(),
            "敲了分隔行就是开了一格"
        );
    }

    #[test]
    fn crlf_keeps_offsets_on_char_boundaries() {
        let text = "# %%\r\na = 1\r\n# %%\r\nb = 2\r\n";
        let spans = scan(text);
        assert_eq!(spans.len(), 2);
        assert_eq!(texts(text, &spans), vec!["a = 1\r\n", "b = 2\r\n"]);
        assert_eq!(
            spans[0].marker.as_ref().map(|m| &text[m.clone()]),
            Some("# %%\r\n")
        );
    }

    #[test]
    fn spans_cover_the_whole_text_in_order() {
        // 不变式：把每格的（分隔行 + 正文）依序拼起来，必须一字不差地还原整篇，
        // 且区间互不重叠（否则"送光标到格首"会落进别的格）
        let text = "前言\n# %% 一\na\n# %%\n\n# %% [markdown] 三\nc\n";
        let spans = scan(text);
        let mut rebuilt = String::new();
        let mut cursor = 0usize;
        for span in &spans {
            if let Some(marker) = span.marker.as_ref() {
                assert_eq!(marker.start, cursor, "分隔行必须首尾相接");
                rebuilt.push_str(&text[marker.clone()]);
                cursor = marker.end;
            }
            assert_eq!(span.body.start, cursor, "正文必须紧跟分隔行");
            rebuilt.push_str(&text[span.body.clone()]);
            cursor = span.body.end;
        }
        assert_eq!(cursor, text.len(), "拼回去要覆盖到文本末尾");
        assert_eq!(rebuilt, text);
    }

    #[test]
    fn index_at_prefers_the_cell_below_a_marker_line() {
        let text = "# %%\na = 1\n# %%\nb = 2\n";
        let spans = scan(text);
        let second_marker = spans[1].marker.as_ref().unwrap().start;
        assert_eq!(index_at(&spans, 0), Some(0), "首格自己的分隔行属于首格");
        assert_eq!(index_at(&spans, spans[0].body.start), Some(0));
        assert_eq!(
            index_at(&spans, second_marker),
            Some(1),
            "后面的分隔行算它下面那一格（在 `# %%` 行触发的动作跑下面那格）"
        );
        assert_eq!(index_at(&spans, text.len()), Some(1), "末尾落在末格");
        assert_eq!(index_at(&[], 3), None);
    }
}
