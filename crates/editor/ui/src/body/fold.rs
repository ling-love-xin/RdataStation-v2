// 责任: 折叠候选到编辑内核 `FoldRange` 的换算——唯一一处做「模型行号 → 内核行号」的口径转换。
//
// 折叠**候选**由 `model::fold::spans` 算（纯函数，自带扫描器，不依赖 `engine`）；本文件只做两件事：
//   1. 取哪个 `FoldPlan`（按语言的 `LangProfile.fold` 查）；
//   2. 行号换算：模型给的是**真实末行**，内核的语义是"首行与末行都可见、只藏中间"，
//      所以要 `end_line + 1` 才能只留首行（对齐 VS Code 的 `SELECT (` 收起效果）。
//
// 不持有折叠状态：哪一块现在是收起的归 `panel::PanelState`（切文件后展开态由视图恢复）。

use editor_model::fold;
use editor_model::ids::LangId;
use editor_model::lang::registry::LangRegistry;
use gpui_kit::base::input::FoldRange;

/// 按折叠策略算内核行号区间
pub fn ranges(text: &str, plan: fold::FoldPlan) -> Vec<FoldRange> {
    fold::spans(text, &plan)
        .into_iter()
        .map(|span| FoldRange::new(span.start_line, span.end_line_for_kernel()))
        .collect()
}

/// 按语言查 `FoldPlan` 再算；语言不在注册表里（或该语言不折叠）返回空
pub fn ranges_for_lang(text: &str, lang: LangId) -> Vec<FoldRange> {
    match LangRegistry::new().get(lang) {
        Some(profile) if !profile.fold.is_none() => ranges(text, profile.fold),
        _ => Vec::new(),
    }
}
