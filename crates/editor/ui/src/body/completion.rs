// 责任: 补全弹层的内容模型——把 model 的 `CompletionList` 按当前输入的前缀过滤、排序、去重、
// 截断，并维护选中项。**只产出数据**，绘制由宿主（M5 `app/editor_adapter`）交给内核的补全菜单。
//
// 为什么 UI 不直接喂内核：内核 `CompletionProvider` 的返回值是 `lsp_types::CompletionItem`，
// 而 ui 依赖白名单只有 `editor_model` + `gpui-kit`（门禁 ②），拿不到 lsp-types。这条接缝的
// 适配器必须落在同时依赖两者的 `app` 层；本文件是它与 UI 之间的纯数据形态。

use editor_model::contract::lsp::{CompletionItem as ModelItem, CompletionKind};

/// 一屏最多显示的候选（超出按得分截断，`is_incomplete` 另行透出）
///
/// 与 `app` 层向候选目录请求的上限（`rds_app::sql_completion::CANDIDATE_LIMIT` = 60）
/// 不是同一个量：那边是取数，这边是显示。刻意不共名。
pub const MAX_VISIBLE: usize = 12;

/// 匹配质量（越小越靠前）
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Match {
    /// 与输入完全相同
    Exact,
    /// 以输入开头
    Prefix,
    /// 包含输入
    Substring,
    /// 字符按序出现但不连续（驼峰 / 缩写习惯）
    Scatter,
}

impl Match {
    pub fn rank(self) -> u8 {
        match self {
            Self::Exact => 0,
            Self::Prefix => 1,
            Self::Substring => 2,
            Self::Scatter => 3,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Exact => "完全相同",
            Self::Prefix => "前缀",
            Self::Substring => "包含",
            Self::Scatter => "散落",
        }
    }
}

/// 一条补全项（带匹配质量，`label` 与真正插入的文本分开）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub label: String,
    pub detail: String,
    pub insert_text: String,
    pub kind: CompletionKind,
    pub matched: Match,
}

impl Item {
    pub fn has_detail(&self) -> bool {
        !self.detail.is_empty()
    }
}

/// 弹层内容（选中项恒指向 `items` 内；空列表时 `selected` 为 0 且 `current()` 返回 `None`）
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CompletionView {
    items: Vec<Item>,
    selected: usize,
    is_incomplete: bool,
}

impl CompletionView {
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn items(&self) -> &[Item] {
        &self.items
    }

    pub fn selected(&self) -> usize {
        self.selected
    }

    pub fn current(&self) -> Option<&Item> {
        self.items.get(self.selected)
    }

    /// 真正插入的文本（没选中项时返回 `None`，调用方不落任何字符）
    pub fn insert_text(&self) -> Option<&str> {
        self.current().map(|item| item.insert_text.as_str())
    }

    /// 服务端说"还有更多"（截断与数据源不完全要分开呈现）
    pub fn is_incomplete(&self) -> bool {
        self.is_incomplete
    }

    /// 下一个（绕回）
    pub fn next(&mut self) {
        if !self.items.is_empty() {
            self.selected = (self.selected + 1) % self.items.len();
        }
    }

    /// 上一个（绕回）
    pub fn prev(&mut self) {
        if !self.items.is_empty() {
            self.selected = (self.selected + self.items.len() - 1) % self.items.len();
        }
    }

    /// 按序号选中（越界夹到两端，弹层永远有选中项）
    pub fn select(&mut self, index: usize) {
        if self.items.is_empty() {
            self.selected = 0;
            return;
        }
        self.selected = index.min(self.items.len() - 1);
    }
}

/// 由服务端结果构造弹层内容：按输入过滤 → 排序 → 去重 → 截断
///
/// `typed` 是光标左侧当前正在输入的片段（可为空 = 不过滤）。空输入时按种类权重排，
/// 仍然执行去重与截断，因为服务端经常把同一列名按不同大小写报两遍。
pub fn build(items: &[ModelItem], typed: &str) -> CompletionView {
    let trimmed = typed.trim();
    let mut kept: Vec<(u8, u8, String, Item)> = Vec::new();
    for item in items {
        if item.label.is_empty() || item.insert_text.is_empty() {
            // 没有可插入文本的候选点了也插不进东西，直接不出现在弹层
            continue;
        }
        let matched = if trimmed.is_empty() {
            Match::Prefix
        } else {
            match score(&item.label, trimmed) {
                Some(matched) => matched,
                None => continue,
            }
        };
        // 去重键：标签 + 插入文本（同列名不同库前缀要保留）
        let key = format!("{}\u{1f}{}", item.label, item.insert_text);
        let entry = Item {
            label: item.label.clone(),
            detail: item.detail.clone(),
            insert_text: item.insert_text.clone(),
            kind: item.kind,
            matched,
        };
        kept.push((matched.rank(), kind_rank(item.kind), key, entry));
    }

    let mut seen = std::collections::HashSet::new();
    kept.retain(|(_, _, key, _)| seen.insert(key.clone()));
    // 排序：匹配质量 → 种类 → 标签（大小写不敏感，稳定可测）
    kept.sort_by(|left, right| {
        left.0
            .cmp(&right.0)
            .then(left.1.cmp(&right.1))
            .then_with(|| {
                left.3
                    .label
                    .to_lowercase()
                    .cmp(&right.3.label.to_lowercase())
            })
    });
    let is_incomplete = items.len() > MAX_VISIBLE;
    let mut view = CompletionView {
        items: kept
            .into_iter()
            .take(MAX_VISIBLE)
            .map(|(_, _, _, item)| item)
            .collect(),
        selected: 0,
        is_incomplete,
    };
    view.select(0);
    view
}

/// 种类权重（列名最常用，其次表名、函数、关键字、片段）
fn kind_rank(kind: CompletionKind) -> u8 {
    match kind {
        CompletionKind::Column => 0,
        CompletionKind::Table => 1,
        CompletionKind::Function => 2,
        CompletionKind::Keyword => 3,
        CompletionKind::Snippet => 4,
        CompletionKind::Other => 5,
    }
}

/// 匹配质量（大小写不敏感；不做拼音 / 模糊音，避免"看着能匹配但用户没打那个字"）
fn score(label: &str, typed: &str) -> Option<Match> {
    let label_lower = label.to_lowercase();
    let typed_lower = typed.to_lowercase();
    if label_lower == typed_lower {
        return Some(Match::Exact);
    }
    if label_lower.starts_with(&typed_lower) {
        return Some(Match::Prefix);
    }
    if label_lower.contains(&typed_lower) {
        return Some(Match::Substring);
    }
    let mut chars = typed_lower.chars();
    let mut next = chars.next()?;
    for ch in label_lower.chars() {
        if ch == next {
            match chars.next() {
                Some(following) => next = following,
                None => return Some(Match::Scatter),
            }
        }
    }
    None
}
