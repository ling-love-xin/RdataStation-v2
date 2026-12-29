// 责任: 方言转译预览的数据契约（只读预览的分段文本 + 统计 + 拒绝原因）。
//   ui 只依赖本 crate，解析与转译在 `editor_services`，弹窗由 app 开。
// 不拆理由: 单一 DTO 文件（Struct + builder + 内联测试），拆成多文件只会把同一条口径撕开。
//
// 「哪几条没翻」是这一层的核心事实：`TranspileReport` 只给计数，界面要标红就必须能
// 逐条定位——所以预览按「段」表达（成功段 / 原样保留段），而不是一整块字符串。

/// 预览里的一段正文
///
/// `converted == false` 表示这一段是**转译不了的语句**（原文逐字保留），界面据此标红。
/// 语句之间的注释 / 空行也是段，但一定 `converted == true`（它们没被动过，不该报警）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranslateBlock {
    pub text: String,
    pub converted: bool,
}

impl TranslateBlock {
    pub fn new(text: impl Into<String>, converted: bool) -> Self {
        Self {
            text: text.into(),
            converted,
        }
    }
}

/// 转译预览的完整状态（源 / 目标各一个标签 + 分段正文 + 两条计数 + 可选拒绝原因）
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TranslatePanelState {
    /// 源方言的显示名（`SqlDialect::label()`，例如「MySQL」）
    pub source: String,
    /// 目标方言的显示名
    pub target: String,
    /// 预览正文，按语句切段（覆盖全文，可按顺序拼接回 `text`）
    pub blocks: Vec<TranslateBlock>,
    /// 成功转译的语句数
    pub transpiled: usize,
    /// 解析 / 转译失败、原样保留的语句数
    pub kept_verbatim: usize,
    /// 拒绝原因（空文档 / 源目标相同 / 全篇没翻）；`None` = 可以替换
    pub problem: Option<String>,
}

impl TranslatePanelState {
    pub fn new(source: impl Into<String>, target: impl Into<String>) -> Self {
        Self {
            source: source.into(),
            target: target.into(),
            ..Self::default()
        }
    }

    pub fn block(mut self, text: impl Into<String>, converted: bool) -> Self {
        self.blocks.push(TranslateBlock::new(text, converted));
        self
    }

    pub fn with_problem(mut self, problem: impl Into<String>) -> Self {
        self.problem = Some(problem.into());
        self
    }

    /// 预览全文（按段顺序拼回去；这就是确认后写回正文的那份文本）
    pub fn text(&self) -> String {
        self.blocks
            .iter()
            .map(|block| block.text.as_str())
            .collect()
    }

    /// 有没有内容可预览
    pub fn is_empty(&self) -> bool {
        self.blocks.is_empty()
    }

    /// 一行统计（状态栏 / 弹窗顶部共用同一句，避免两处口径）
    pub fn summary(&self) -> String {
        format!(
            "{} → {}：{} 条已转译，{} 条原样保留",
            self.source, self.target, self.transpiled, self.kept_verbatim
        )
    }

    /// 能不能落正文：有内容、没有拒绝原因
    pub fn can_apply(&self) -> bool {
        !self.is_empty() && self.problem.is_none()
    }
}

#[cfg(test)]
mod tests {
    use super::TranslatePanelState;

    #[test]
    fn text_joins_blocks_in_order() {
        let state = TranslatePanelState::new("MySQL", "Postgres")
            .block("-- 头\n", true)
            .block("select 1\n", true)
            .block("select (", false);
        assert_eq!(state.text(), "-- 头\nselect 1\nselect (");
        assert!(state.can_apply());
    }

    #[test]
    fn summary_counts_both_sides() {
        let mut state = TranslatePanelState::new("MySQL", "Postgres");
        state.transpiled = 2;
        state.kept_verbatim = 1;
        assert_eq!(
            state.summary(),
            "MySQL → Postgres：2 条已转译，1 条原样保留"
        );
    }

    #[test]
    fn a_refused_preview_cannot_be_applied() {
        let state = TranslatePanelState::new("MySQL", "MySQL").with_problem("源与目标是同一个方言");
        assert!(!state.can_apply());
        assert!(state.is_empty());
    }
}
