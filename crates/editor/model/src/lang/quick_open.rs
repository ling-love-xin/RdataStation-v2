// 责任: Quick Open 的匹配纯逻辑——查询解析、命中档位、排序与高亮区间（不取数据、不画界面）。
//
// 口径（从现状 `quick_open/model` 687 行里提炼，只留可单测的部分）：
// - **匹配面可以比展示面宽**（命令有英文别名、文件有相对路径），但高亮只按 `title` 算：
//   不把用户看不到的词标黄。
// - 档位四档：`Exact > Prefix > WordStart > Substring`；同档比命中更短、再比命中更靠前、
//   再比标题更短、最后按标题字典序——**排序是全序**，同一份输入两次搜索结果必须一致。
// - 元数据全文档搜索要 FTS 索引，属宿主；本层不认识索引，只做名称匹配与排序。
// - 空词 = 全部命中（打开面板先看到清单）；词长不够时由调用方（ui）决定要不要发远端搜索。

/// 搜索档（由输入首字符决定，与 VSCode 的 Quick Open 同构）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum QuickMode {
    /// 默认：文档 + 命令 + 最近项
    All,
    /// `>`：只搜命令
    Command,
}

impl QuickMode {
    pub const fn label(self) -> &'static str {
        match self {
            Self::All => "全部",
            Self::Command => "命令",
        }
    }

    /// 这一档要不要远端搜索（命令是本地的，All 档才可能问索引）
    pub const fn needs_backend_search(self) -> bool {
        matches!(self, Self::All)
    }
}

/// 名称档最小词长（单字符会命中几乎所有条目）
pub const MIN_NEEDLE_LEN: usize = 1;

/// 补充匹配面（别名 / 相对路径）的最小词长：单字符搜别名是纯噪声
/// （凡是别名里含 `s` 的命令都会命中），而展示名照旧支持单字符搜。
const MIN_ALIAS_LEN: usize = 2;

/// 解析后的查询
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Query {
    mode: QuickMode,
    /// 去掉前缀与首尾空白后的词（保留大小写：高亮要按原文定位）
    needle: String,
}

impl Query {
    pub fn parse(raw: &str) -> Self {
        // 只认半角 `>`：全角 `＞` 当普通词，避免输入法误触发
        let trimmed = raw.trim_start();
        match trimmed.strip_prefix('>') {
            Some(rest) => Self {
                mode: QuickMode::Command,
                needle: rest.trim().to_string(),
            },
            None => Self {
                mode: QuickMode::All,
                needle: trimmed.trim().to_string(),
            },
        }
    }

    pub fn mode(&self) -> QuickMode {
        self.mode
    }

    pub fn needle(&self) -> &str {
        &self.needle
    }

    pub fn is_empty(&self) -> bool {
        self.needle.is_empty()
    }

    /// 词长够不够（空词够：显示清单；只是"没输入"）
    pub fn is_active(&self) -> bool {
        self.needle.chars().count() >= MIN_NEEDLE_LEN
    }
}

/// 命中档（越小越优先）
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Tier {
    /// 完全相同（判等时不分大小写）
    Exact,
    /// 从第一个字符开始
    Prefix,
    /// 落在分段首（`order_items` 的 `items`、`orderItems` 的 `Items`）
    WordStart,
    /// 任意位置的子串
    Substring,
}

/// 一次命中：档位 + 高亮区间（字节范围，按 `title` 定位）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rank {
    tier: Tier,
    span: (usize, usize),
}

impl Rank {
    pub fn tier(&self) -> Tier {
        self.tier
    }

    /// 高亮区间（字节）
    pub fn span(&self) -> (usize, usize) {
        self.span
    }

    /// 命中长度（同档内短者优先）
    fn span_len(&self) -> usize {
        self.span.1.saturating_sub(self.span.0)
    }
}

/// 一条候选（展示面 + 匹配面 + 归组，全是纯文本）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    /// 业务键（跨重算跟随选中；**不用下标**）
    key: String,
    /// 主文本（高亮按它算）
    title: String,
    /// 额外匹配面（命令别名 / 相对路径）；可为空
    match_text: String,
    /// 右侧次级信息（驱动名 / 快捷键 / 目录）
    secondary: String,
    /// 组标题（渲染为 section 头）
    group: &'static str,
    /// 类型短标签（"表" / "命令" / "文件"）
    kind_label: &'static str,
    /// 排序权重相同的次级键（0 = 不参与，负数 = 更靠前）
    weight: i32,
}

impl Candidate {
    pub fn new(
        key: impl Into<String>,
        title: impl Into<String>,
        group: &'static str,
        kind: &'static str,
    ) -> Self {
        Self {
            key: key.into(),
            title: title.into(),
            match_text: String::new(),
            secondary: String::new(),
            group,
            kind_label: kind,
            weight: 0,
        }
    }

    pub fn with_match_text(mut self, text: impl Into<String>) -> Self {
        self.match_text = text.into();
        self
    }

    pub fn with_secondary(mut self, text: impl Into<String>) -> Self {
        self.secondary = text.into();
        self
    }

    /// 置顶权重：最近打开 / 当前文档这类"应该排前面"的项
    pub fn with_weight(mut self, weight: i32) -> Self {
        self.weight = weight;
        self
    }

    pub fn key(&self) -> &str {
        &self.key
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn match_text(&self) -> &str {
        &self.match_text
    }

    pub fn secondary(&self) -> &str {
        &self.secondary
    }

    pub fn group(&self) -> &'static str {
        self.group
    }

    pub fn kind_label(&self) -> &'static str {
        self.kind_label
    }

    pub fn weight(&self) -> i32 {
        self.weight
    }
}

/// 排序后的一条结果
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    candidate: Candidate,
    rank: Rank,
}
impl Hit {
    pub fn candidate(&self) -> &Candidate {
        &self.candidate
    }

    pub fn rank(&self) -> Rank {
        self.rank
    }

    pub fn key(&self) -> &str {
        self.candidate.key()
    }

    /// 高亮区间（字节；空词返回 `(0, 0)`）
    pub fn span(&self) -> (usize, usize) {
        self.rank.span()
    }

    pub fn tier(&self) -> Tier {
        self.rank.tier()
    }
}

/// 一屏结果
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Results {
    hits: Vec<Hit>,
    /// 被上限截掉的条数（组尾要显示"还有 N 条"）
    hidden: usize,
}

impl Results {
    pub fn hits(&self) -> &[Hit] {
        &self.hits
    }

    pub fn hidden(&self) -> usize {
        self.hidden
    }

    pub fn is_empty(&self) -> bool {
        self.hits.is_empty()
    }

    pub fn len(&self) -> usize {
        self.hits.len()
    }
}

/// 命中区间（字节范围）；空词返回 `(0, 0)` = 整条可搜但不高亮
///
/// 大小写折叠只按 ASCII 生效；折叠后长度变了（罕见 Unicode）就放弃精确定位，
/// 退化成"整串可搜、不高亮"，不让高亮区间错位割坏字符。
pub fn match_span(title: &str, needle: &str) -> Option<(usize, usize)> {
    if needle.is_empty() {
        return Some((0, 0));
    }
    let hay = title.to_lowercase();
    let ndl = needle.to_lowercase();
    if hay.len() != title.len() || ndl.len() != needle.len() {
        return if title.contains(needle) {
            Some((0, 0))
        } else {
            None
        };
    }
    hay.find(&ndl).map(|pos| (pos, pos + ndl.len()))
}

/// 单条候选的排序信息；`needle` 为空时所有候选都命中（Substring 档）
pub fn rank_candidate(candidate: &Candidate, needle: &str) -> Option<Rank> {
    let by_title = rank(&candidate.title, needle);
    // 补充匹配面要够长才算数：单字符对英文别名是噪声（凡是别名含 `s` 的命令都会命中）
    if needle.chars().count() < MIN_ALIAS_LEN {
        return by_title;
    }
    [by_title, rank(&candidate.match_text, needle)]
        .into_iter()
        .flatten()
        .min_by_key(|rank| (rank.tier, rank.span_len(), rank.span.0))
}

fn rank(title: &str, needle: &str) -> Option<Rank> {
    let span = match_span(title, needle)?;
    let tier = if needle.is_empty() {
        Tier::Substring
    } else if title.eq_ignore_ascii_case(needle) {
        Tier::Exact
    } else if span.0 == 0 {
        Tier::Prefix
    } else if is_word_start(title, span.0) {
        Tier::WordStart
    } else {
        Tier::Substring
    };
    Some(Rank { tier, span })
}

/// 命中位置是否落在分段首（`_` `-` 空格 `.` 之后，或小写→大写的小驼峰边界）
fn is_word_start(title: &str, pos: usize) -> bool {
    if pos == 0 {
        return true;
    }
    let prev = title[..pos].chars().next_back();
    let cur = title[pos..].chars().next();
    match (prev, cur) {
        (Some(prev), Some(cur)) => {
            matches!(prev, '_' | '-' | ' ' | '.') || (prev.is_lowercase() && cur.is_uppercase())
        }
        _ => false,
    }
}

/// 过滤 + 排序 + 截断（`limit = 0` 表示不限）
pub fn rank_candidates(candidates: &[Candidate], query: &Query, limit: usize) -> Results {
    let mut hits: Vec<Hit> = candidates
        .iter()
        .filter_map(|candidate| {
            rank_candidate(candidate, query.needle()).map(|rank| Hit {
                candidate: candidate.clone(),
                rank,
            })
        })
        .collect();

    hits.sort_by(|left, right| {
        left.candidate
            .weight()
            .cmp(&right.candidate.weight())
            .then(left.rank.tier.cmp(&right.rank.tier))
            .then(left.rank.span_len().cmp(&right.rank.span_len()))
            .then(left.rank.span.0.cmp(&right.rank.span.0))
            .then(
                left.candidate
                    .title()
                    .len()
                    .cmp(&right.candidate.title().len()),
            )
            .then(left.candidate.title().cmp(right.candidate.title()))
            .then(left.candidate.key().cmp(right.candidate.key()))
    });

    let hidden = if limit == 0 || hits.len() <= limit {
        0
    } else {
        hits.len() - limit
    };
    if hidden > 0 {
        hits.truncate(limit);
    }
    Results { hits, hidden }
}

/// 命令档过滤：`Query::mode == Command` 时只看该组的候选
pub fn apply_mode(candidates: &[Candidate], query: &Query, command_group: &str) -> Vec<Candidate> {
    if query.mode() == QuickMode::Command {
        candidates
            .iter()
            .filter(|candidate| candidate.group() == command_group)
            .cloned()
            .collect()
    } else {
        candidates.to_vec()
    }
}
