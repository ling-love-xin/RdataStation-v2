// 责任: PanelState——每个面板自己的视图状态（滚动位置 / 折叠集合 / 书签集合 + 书签说明 / 结果区高度 /
// 最近一次执行的审计徽标）。只存"看得见但不算文档"的东西：文档内容与撤销栈归内核 `EditorState`，
// 元数据归 `DocumentStore`，执行状态归 `SessionStore`（设计 §4 状态所有权表）。
//
// 审计徽标（C6e）为什么在这里：它是「最近一次回填的回执」的**展示快照**，由宿主在回执到达时推过来
// （权威在回执信封的 `ExecMeta::audit`，本层只负责摆进状态栏）；不落盘、不参与任何执行判据。

use std::collections::{BTreeMap, BTreeSet};

/// 结果区分栏的默认高度（像素）
pub const DEFAULT_RESULT_HEIGHT: f32 = 220.0;
/// 结果区分栏的最低高度（像素）：再小就连表头都放不下
pub const MIN_RESULT_HEIGHT: f32 = 96.0;

/// 一个面板的视图状态（全部私有字段，只能经方法访问）
#[derive(Debug, Clone, PartialEq)]
pub struct PanelState {
    scroll_top: f32,
    folds: BTreeSet<usize>,
    bookmarks: BTreeSet<usize>,
    /// 书签说明（行号 0 起 → 说明文本；没有说明的书签只存行号）
    notes: BTreeMap<usize, String>,
    result_height: f32,
    /// 最近一次执行的审计留痕徽标（成品文案，如 `已记入审计 · prod`；`None` = 没写审计 / 失败回执）
    audit: Option<String>,
}

impl Default for PanelState {
    fn default() -> Self {
        Self {
            scroll_top: 0.0,
            folds: BTreeSet::new(),
            bookmarks: BTreeSet::new(),
            notes: BTreeMap::new(),
            result_height: DEFAULT_RESULT_HEIGHT,
            audit: None,
        }
    }
}

impl PanelState {
    pub fn new() -> Self {
        Self::default()
    }

    // ---------------------------------------------------------------- 滚动

    pub fn scroll_top(&self) -> f32 {
        self.scroll_top
    }

    /// 记滚动位置。非有限值（NaN / inf）忽略，负数落到 0：滚动越界是输入问题，不是面板状态
    pub fn scroll_to(&mut self, top: f32) {
        if !top.is_finite() {
            return;
        }
        self.scroll_top = top.max(0.0);
    }

    // ---------------------------------------------------------------- 折叠

    /// 切换一行的折叠态，返回切换后是否处于折叠（`true` = 刚折上）
    pub fn toggle_fold(&mut self, line: usize) -> bool {
        if self.folds.remove(&line) {
            false
        } else {
            self.folds.insert(line);
            true
        }
    }

    pub fn is_folded(&self, line: usize) -> bool {
        self.folds.contains(&line)
    }

    /// 当前折叠起点（升序；折叠区间的语义归 `model::fold`，这里只记"折了哪几行"）
    pub fn folded(&self) -> &BTreeSet<usize> {
        &self.folds
    }

    // ---------------------------------------------------------------- 书签

    /// 切换书签，返回切换后是否带书签（`true` = 刚打上）
    ///
    /// 行号口径：**0 起**，与内核 `cursor_position` / `EditorView::reveal` 一致（视图态不需要
    /// 与 sidecar 的 1 起行号对齐，落盘时的换算是持久化层的事）。
    pub fn toggle_bookmark(&mut self, line: usize) -> bool {
        if self.bookmarks.remove(&line) {
            // 摘掉书签的同时摘掉它的说明：说明是书签的附属物，留着就成了看不见的死数据
            self.notes.remove(&line);
            false
        } else {
            self.bookmarks.insert(line);
            true
        }
    }

    pub fn has_bookmark(&self, line: usize) -> bool {
        self.bookmarks.contains(&line)
    }

    pub fn bookmarks(&self) -> &BTreeSet<usize> {
        &self.bookmarks
    }

    /// 该行（**0 起**）的书签说明；没有说明的书签与不是书签的行都返回 `None`
    pub fn bookmark_note(&self, line: usize) -> Option<&str> {
        self.notes.get(&line).map(|note| note.as_str())
    }

    /// 落/改/清一条书签说明（行号 **0 起**）。
    ///
    /// 口径（对齐旧 `bookmark::set_label` 的「写说明即落书签」）：
    /// - 给了非空说明 → 记下来，且该行**顺带**成为书签（说明不能挂在不存在的书签上）；
    /// - 给了空串或 `None` → 只清说明，**不摘书签**（书签还在，只是退回成没有说明的标记）。
    ///
    /// 尾部空白在这里去掉（校验与截断归 `dialogs::bookmark_note::Note`，到这一步已经是定稿文本）。
    pub fn set_bookmark_note(&mut self, line: usize, note: Option<String>) {
        let trimmed = note.map(|note| note.trim_end().to_string()).filter(|note| !note.is_empty());
        match trimmed {
            Some(note) => {
                self.notes.insert(line, note);
                self.bookmarks.insert(line);
            }
            None => {
                self.notes.remove(&line);
            }
        }
    }

    /// 下一个书签（严格大于 `line`），没有就绕回第一个
    pub fn next_bookmark(&self, line: usize) -> Option<usize> {
        self.bookmarks
            .range((std::ops::Bound::Excluded(line), std::ops::Bound::Unbounded))
            .next()
            .copied()
            .or_else(|| self.bookmarks.iter().next().copied())
    }

    /// 上一个书签（严格小于 `line`），没有就绕回最后一个
    pub fn prev_bookmark(&self, line: usize) -> Option<usize> {
        self.bookmarks
            .range((std::ops::Bound::Unbounded, std::ops::Bound::Excluded(line)))
            .next_back()
            .copied()
            .or_else(|| self.bookmarks.iter().next_back().copied())
    }

    /// 用一批「行号（0 起）+ 说明」整体替换书签集合（打开文档时灌入持久层的书签）
    ///
    /// 与 [`Self::toggle_bookmark`] 的分工：那个是用户动作（单行翻转，摘书签连带摘说明），
    /// 这个是**加载**——进来的这批就是权威，先清空再落。说明只挂在确实成为书签的行上
    /// （与 [`Self::set_bookmark_note`] 同一口径：说明不能挂在不存在的书签上）。
    pub fn replace_bookmarks(
        &mut self,
        items: impl IntoIterator<Item = (usize, Option<String>)>,
    ) {
        self.bookmarks.clear();
        self.notes.clear();
        for (line, note) in items {
            self.bookmarks.insert(line);
            if let Some(note) = note
                .map(|note| note.trim().to_string())
                .filter(|note| !note.is_empty())
            {
                self.notes.insert(line, note);
            }
        }
    }

    /// 书签快照（行号 0 起升序 + 说明）：宿主落盘与测试读口
    pub fn bookmark_entries(&self) -> Vec<(usize, Option<String>)> {
        self.bookmarks
            .iter()
            .map(|line| (*line, self.notes.get(line).cloned()))
            .collect()
    }

    /// 摘掉某行书签（连同说明）；返回是否真的摘掉了
    ///
    /// 与 [`Self::toggle_bookmark`] 的分工：那个是用户动作（翻转，没有就加），
    /// 这个是管理器里的「删除」——那一行没有书签时**不许**顺手加一枚。
    pub fn remove_bookmark(&mut self, line: usize) -> bool {
        let removed = self.bookmarks.remove(&line);
        self.notes.remove(&line);
        removed
    }

    // ---------------------------------------------------------------- 尺寸

    pub fn result_height(&self) -> f32 {
        self.result_height
    }

    /// 记结果区高度：非有限值忽略，低于下限抬到下限（拖拽可以越界，状态不可以）
    pub fn set_result_height(&mut self, height: f32) {
        if !height.is_finite() {
            return;
        }
        self.result_height = height.max(MIN_RESULT_HEIGHT);
    }

    // ---------------------------------------------------------------- 审计徽标（C6e）

    /// 最近一次执行的审计徽标（`None` = 这次没写审计，状态栏不摆——不把「已记入审计」凭空说出口）
    pub fn audit(&self) -> Option<&str> {
        self.audit.as_deref()
    }

    /// 回写审计徽标（宿主在回执到达时推过来；空白文案按 `None` 处理）；返回是否真的变了
    pub fn set_audit(&mut self, audit: Option<String>) -> bool {
        let next = audit.filter(|text| !text.trim().is_empty());
        if self.audit == next {
            return false;
        }
        self.audit = next;
        true
    }

    // ---------------------------------------------------------------- 重置

    /// 文档被外部重建（`rev` 前进）后清掉与文本行号绑定的视图状态。
    ///
    /// 只清滚动与折叠——它们直接引用行号，内容变了就失效；书签与书签说明同样是行号，但用户打的
    /// 标记不该因为一次外部保存被静默抹掉，保留给 `rev` 之后的重新定位。
    pub fn reset_view(&mut self) {
        self.scroll_top = 0.0;
        self.folds.clear();
    }
}
