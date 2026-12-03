// 责任: 缩进的两条"转换"动作——从内容检测（VSCode「Detect Indentation」）、
//       把现有缩进换成空格 / 换成制表符（VSCode「Convert Indentation to Spaces / Tabs」）。
//
// 边界: 算法全在 model（`IndentRules::{detect, convert}`，纯文本函数、零依赖）；
//       本层只负责"读正文 → 调算法 → 落内核"，不改磁盘格式、不碰宿主通道。
//
// 为什么单拆一个文件: 刀 13 把状态栏缩进段从"四选一固定表"换成 VSCode 那套四件事，
// 主文件 `panel/view/mod.rs` 因此触到 1200 行硬拦（门禁 ⑦）；这两个动作与 `set_indent`
// 同一条口，天然成组。
//
// 落点口径（与 `set_indent` / `replace_text_keeping_undo` 一致）:
//   - 检测只改规则，**不动一个字**（所以不进撤销栈、不标脏）；
//   - 转换改正文 = 一次真编辑（`replace_text_keeping_undo` 保留撤销历史、`BodyEvent::Changed`
//     会把面板标脏）；只读面板直接拒绝。

use editor_model::indent::IndentRules;
use gpui_kit::*;

use super::EditorView;

impl EditorView {
    /// 从正文检测缩进方式：只改规则，不动一个字。
    ///
    /// 返回检测结果，方便状态栏/测试回读；规则落在与 `set_indent` 同一条口。
    pub fn detect_indent(&mut self, cx: &mut Context<Self>) -> IndentRules {
        let rules = IndentRules::detect(&self.text(cx));
        self.set_indent(rules, cx);
        rules
    }

    /// 把现有缩进转成目标形式（`hard_tabs = false` = 空格，`true` = 制表符）。
    ///
    /// 宽度沿用当前规则（`IndentRules::convert` 按 `tab_size` 整除 / 展开）。
    /// 只读面板拒绝并返回 `false`（调用方据此报"只读"而不是静默丢弃）。
    /// 正文本来就符合目标形式时不产编辑（不制造空撤销步）。
    pub fn convert_indent(
        &mut self,
        hard_tabs: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let current = self.indent(cx);
        let rules = IndentRules::new(current.tab_size(), hard_tabs);
        let text = self.text(cx);
        let converted = rules.convert(&text);
        if converted != text {
            if !self.replace_text_keeping_undo(converted, window, cx) {
                return false;
            }
        }
        self.set_indent(rules, cx);
        true
    }
}
