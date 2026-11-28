// 责任: 书签说明对话框的内容模型——一行书签的说明草稿、长度上限、改动判定与"保存后是什么"。
// 不落盘、不弹窗：`apply()` 只回答宿主该拿什么（`None` = 没有改动，不必写）。
//
// 边界：空草稿合法（= 清空说明，书签退化为纯行号标记）；超长只报错不改写（不静默截断，
// 否则用户看到的是"保存了"但内容被吞）。

/// 说明长度上限（按字符计）
pub const MAX_CHARS: usize = 120;

/// 校验问题
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Problem {
    /// 超出 [`MAX_CHARS`]
    TooLong,
}

impl Problem {
    pub fn label(self) -> &'static str {
        match self {
            Problem::TooLong => "说明过长",
        }
    }
}

/// 对话框快照
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    line: usize,
    initial: String,
    draft: String,
}

impl Note {
    /// `initial` = 该行现有说明（没有说明时合法化为行号文本，由宿主决定传什么）
    pub fn new(line: usize, initial: impl Into<String>) -> Self {
        let initial = initial.into();
        Self {
            line,
            draft: initial.clone(),
            initial,
        }
    }

    pub fn line(&self) -> usize {
        self.line
    }

    pub fn draft(&self) -> &str {
        &self.draft
    }

    /// 标题（`书签说明 · 第 N 行`）
    pub fn title(&self) -> String {
        format!("书签说明 · 第 {} 行", self.line)
    }

    pub fn set_draft(&mut self, text: impl Into<String>) {
        self.draft = text.into();
    }

    pub fn problem(&self) -> Option<Problem> {
        if self.draft.chars().count() > MAX_CHARS {
            Some(Problem::TooLong)
        } else {
            None
        }
    }

    pub fn can_save(&self) -> bool {
        self.problem().is_none()
    }

    /// 有没有实际改动（只比首尾空白之外的原文）
    pub fn is_changed(&self) -> bool {
        self.draft.trim() != self.initial.trim()
    }

    /// 保存时的返回值：`None` = 无改动（宿主不必写盘）；`Some` = 去尾空白后的说明（可能为空串 = 清空）
    pub fn apply(&self) -> Option<String> {
        if !self.can_save() || !self.is_changed() {
            return None;
        }
        Some(self.draft.trim_end().to_string())
    }
}
