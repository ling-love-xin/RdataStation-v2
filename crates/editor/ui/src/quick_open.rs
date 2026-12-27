// 责任: 快速打开（文件 / 命令 / 符号）的列表展示模型——把 `model::lang::quick_open` 的排序结果
// 摆成"按组切分、带高亮三段、带组尾计数"的行，并给出空结果文案。
//
// 边界：模糊匹配与排序归 model（`rank_candidates` / `apply_mode` 已定死档位与同名权重）；
// 本层只决定每行显示什么、怎么分组、怎么切高亮（按 `Hit::span()` 的字节区间，遇非字符边界回退成
// 不高亮，绝不切开汉字）。输入框与弹出列表本体归 M5。

use editor_model::lang::quick_open::{Hit, Query, Results};

/// 一行的展示
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub key: String,
    /// 标题的前段（高亮之前）
    pub head: String,
    /// 命中段（可能为空 = 不高亮）
    pub matched: String,
    /// 标题的后段
    pub tail: String,
    /// 副标题（路径 / 说明），空串则不显示
    pub secondary: String,
    pub kind: String,
}

impl Row {
    pub fn of(hit: &Hit) -> Self {
        let candidate = hit.candidate();
        let (head, matched, tail) = split_at(candidate.title(), hit.span());
        Self {
            key: candidate.key().to_string(),
            head,
            matched,
            tail,
            secondary: candidate.secondary().to_string(),
            kind: candidate.kind_label().to_string(),
        }
    }

    pub fn is_highlighted(&self) -> bool {
        !self.matched.is_empty()
    }
}

/// 按组切分的一段
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    pub name: String,
    pub rows: Vec<Row>,
}

/// 一屏
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Panel {
    pub groups: Vec<Group>,
    /// 被上限截掉的条数
    pub hidden: usize,
    /// 查询模式文案（`Query::mode().label()`）
    pub mode: String,
    /// 输入为空且没有候选
    pub empty: bool,
}

impl Panel {
    pub fn row_count(&self) -> usize {
        self.groups.iter().map(|group| group.rows.len()).sum()
    }

    /// 组尾 / 底部计数文案（无截断返回 `None`）
    pub fn footer(&self) -> Option<String> {
        if self.hidden == 0 {
            None
        } else {
            Some(format!("还有 {} 项未显示", self.hidden))
        }
    }

    /// 空结果文案（`None` = 有结果）
    pub fn empty_note(&self, query: &Query) -> Option<String> {
        if !self.empty {
            return None;
        }
        if query.is_empty() {
            Some("输入关键字以查找文件、命令或符号".to_string())
        } else {
            Some(format!("没有匹配「{}」的条目", query.needle()))
        }
    }
}

/// 把排序结果摆成面板；组按首次出现顺序（与排序档位一致，不重排）
pub fn build(results: &Results, query: &Query) -> Panel {
    let mut groups: Vec<Group> = Vec::new();
    for hit in results.hits() {
        let name = hit.candidate().group().to_string();
        let row = Row::of(hit);
        match groups.iter_mut().find(|group| group.name == name) {
            Some(group) => group.rows.push(row),
            None => groups.push(Group {
                name,
                rows: vec![row],
            }),
        }
    }
    Panel {
        groups,
        hidden: results.hidden(),
        mode: query.mode().label().to_string(),
        empty: results.is_empty(),
    }
}

/// 按字节区间切成三段；区间非字符边界 / 越界时整串进 `head`（不高亮，不切坏字符）
fn split_at(title: &str, span: (usize, usize)) -> (String, String, String) {
    let (start, end) = span;
    if start == end
        || end > title.len()
        || !title.is_char_boundary(start)
        || !title.is_char_boundary(end)
    {
        return (title.to_string(), String::new(), String::new());
    }
    (
        title[..start].to_string(),
        title[start..end].to_string(),
        title[end..].to_string(),
    )
}
