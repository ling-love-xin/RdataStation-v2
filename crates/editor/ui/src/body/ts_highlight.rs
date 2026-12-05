// 责任: 非 SQL 语言的 tree-sitter 着色接缝——把 gpui-kit 公开的 `SyntaxHighlighter`
// 包成编辑器内核认的 `InputHighlighter`；SQL 不走这里（见 `highlight.rs` 的自研词法器）。
//
// 为什么自建：上游的 `TreeSitterInputHighlighter` 与 `input_highlighter_factory()` 都是
// `pub(crate)`（`gpui-component 0.10.0 src/highlighter/mod.rs:14`），外部只拿得到
// `SyntaxHighlighter`（`highlighter.rs:378`）与 `LanguageRegistry` 的查表口。
//
// 与上游适配器的差异（口径，台账 R2 已登记）：
//   - 上游：≤256 KB 同步 parse（2 ms 预算）、超限 `edit_tree` + 后台 debounce 150 ms 重解析。
//     后台那条链要 `parse_input_bytes` / `apply_background_tree`（`pub(crate)`），外部不可用；
//     这里退回**只限时同步 parse**：超时保留旧树（着色停在上次成功结果），绝不阻塞输入。
//   - 增量 edit 要 `tree_sitter::InputEdit`（与 base 的 `InputEdit` 是两个类型，ui 不直接
//     依赖 tree-sitter），所以 `update` 传 `None`（整篇重解析，由 2 ms 预算兜住）。
//   - 折叠候选仍由 `fold`（model 层纯文本启发）给；tree-sitter 的 fold 未接（见台账）。
//
// 不 panic 的保证：语言没有 grammar 时 `SyntaxHighlighter::new` 内部回退 `text`
// （`build_for_language` 失败 → warn → `"text"`），`has_parser` 为 false 时走 `build_inert`
// （不解析、不出样式）。两条路都只是"不亮"，不会让编辑器挂。

use std::ops::Range;
use std::time::Duration;

use editor_model::fold::FoldPlan;
use gpui_kit::base::input::{FoldRange, HighlightStyleResolver, InputEdit, InputHighlighter};
use gpui_kit::component::highlighter::SyntaxHighlighter;
use gpui_kit::component::input::{EditorState, Rope};
use gpui_kit::*;

use super::FoldSpec;

/// 同步 parse 预算（与上游 `SYNC_PARSE_TIMEOUT` 同档：2 ms）
pub const SYNC_PARSE_TIMEOUT: Duration = Duration::from_millis(2);

/// tree-sitter 着色器（一个文档一个，随正文实体存活）
pub struct TreeSitterHighlighter {
    inner: SyntaxHighlighter,
    lang: SharedString,
    /// 折叠口径（档案能力 + 宿主设置的运行期覆盖，见 `body::fold::FoldSpec`）
    fold: FoldSpec,
    /// 最近一次 parse 是否在预算内完成（false = 树是旧的，样式沿用上次）
    fresh: bool,
}

impl TreeSitterHighlighter {
    pub fn new(lang: &'static str) -> Self {
        Self::with_fold(lang, FoldPlan::NONE)
    }

    pub fn with_fold(lang: &'static str, fold: impl Into<FoldSpec>) -> Self {
        Self {
            inner: SyntaxHighlighter::new(lang),
            lang: lang.into(),
            fold: fold.into(),
            fresh: false,
        }
    }

    /// 文本同步（纯逻辑：`InputHighlighter::update` 只是把它接上内核事件）
    ///
    /// 返回是否在预算内 parse 完（false = 树是旧的，样式沿用上次结果）
    pub fn sync_text(&mut self, text: &Rope) -> bool {
        self.fresh = self.inner.update(None, text, Some(SYNC_PARSE_TIMEOUT));
        self.fresh
    }

    /// 最近一次 parse 是否在预算内完成（测试用：证明大文本不会把主线程拖住）
    pub fn is_fresh(&self) -> bool {
        self.fresh
    }
}

impl InputHighlighter for TreeSitterHighlighter {
    fn language(&self) -> SharedString {
        self.lang.clone()
    }

    fn update(
        &mut self,
        _edit: Option<InputEdit>,
        text: &Rope,
        _folding: bool,
        _window: &mut Window,
        _cx: &mut Context<EditorState>,
    ) {
        self.sync_text(text);
    }

    fn styles(
        &self,
        range: &Range<usize>,
        resolver: &dyn HighlightStyleResolver,
    ) -> Vec<(Range<usize>, HighlightStyle)> {
        fill_runs(self.inner.styles(range, resolver), range)
    }

    fn fold_ranges(&self, text: &Rope) -> Vec<FoldRange> {
        self.fold.ranges(&text.to_string())
    }

    /// 候选由文本算出：空结果 = 真的没有可折的块
    fn fold_candidates_are_authoritative(&self) -> bool {
        true
    }
}

/// 把着色区间整理成内核要的形状：有序、不重叠、完整覆盖 `range`（空洞补默认样式）
///
/// 上游 `unique_styles` 会裁重叠，但不保证两头贴边；内核契约要求"完整覆盖"（无样式处给
/// `HighlightStyle::default()`），所以在 ui 侧统一收口，避免每种语言各补一次。
pub fn fill_runs(
    mut runs: Vec<(Range<usize>, HighlightStyle)>,
    range: &Range<usize>,
) -> Vec<(Range<usize>, HighlightStyle)> {
    if range.start >= range.end {
        return Vec::new();
    }
    runs.retain(|(span, _)| span.start < span.end);
    runs.sort_by_key(|(span, _)| (span.start, span.end));

    let mut covered: Vec<(Range<usize>, HighlightStyle)> = Vec::with_capacity(runs.len() + 2);
    let mut cursor = range.start;
    for (span, style) in runs {
        let from = span.start.max(range.start);
        let to = span.end.min(range.end);
        if from >= to {
            continue;
        }
        if from > cursor {
            covered.push((cursor..from, HighlightStyle::default()));
        }
        // 重叠时后者让位：前一段已经占住的位置不再重复写（内核要求不重叠）
        let start = from.max(cursor);
        if start < to {
            covered.push((start..to, style));
            cursor = to;
        }
    }
    if cursor < range.end {
        covered.push((cursor..range.end, HighlightStyle::default()));
    }
    covered
}
