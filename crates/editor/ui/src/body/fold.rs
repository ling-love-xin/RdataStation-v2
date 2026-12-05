// 责任: 折叠口径从「宿主设置」到「内核候选」的唯一通道——三件事：
//   1. `FoldSpec`：语言档案能力（`FoldPlan`）+ 宿主设置的运行期覆盖（`FoldOverrides`），
//      着色器按它算候选，换设置就重装一次工厂；
//   2. 行号换算：模型给的是**真实末行**，内核的语义是"首行与末行都可见、只藏中间"，
//      所以要 `end_line + 1` 才能只留首行（对齐 VS Code 的 `SELECT (` 收起效果）；
//   3. `editor.show_folds` 的落值同步点：内核 `set_folding` 要 `&mut Window`，设置变更的
//      回调口没有窗口，所以与编辑行为三开关同一条纪律——先记期望值、`render` 时落内核。
//
// 不持有折叠状态（哪一块现在是收起的）：那是内核 `display_map` 的账；D-12 已删掉
// `PanelState` 里那份重复副本，本层只算候选、只推开关。

use editor_model::fold;
use editor_model::ids::LangId;
use editor_model::lang::registry::LangRegistry;
use gpui_kit::base::input::FoldRange;
use gpui_kit::*;

use super::EditorBody;

/// 一次折叠口径的完整描述（语言档案 + 运行期覆盖）
///
/// 三个高亮器（自研词法 / tree-sitter / syntect）都按它算候选，所以它必须在装工厂时
/// 就定下来：设置一改，`EditorBody` 用新 `FoldSpec` 重装工厂并 `refresh` 一次，
/// 内核随即重算候选（`vendor/gpui-base/src/input/base/state.rs` 的 `update_fold_candidates`）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FoldSpec {
    /// 语言档案的折叠能力（`LangProfile.fold`）
    pub plan: fold::FoldPlan,
    /// 宿主设置的运行期覆盖（缩进开关、自定义关键字对）
    pub overrides: fold::FoldOverrides,
}

impl FoldSpec {
    /// 只带档案、不带覆盖（建正文时的出厂形态）
    pub fn plan_only(plan: fold::FoldPlan) -> Self {
        Self {
            plan,
            overrides: fold::FoldOverrides::EMPTY,
        }
    }

    /// 按这份口径算内核行号区间
    pub fn ranges(&self, text: &str) -> Vec<FoldRange> {
        fold::spans_with(text, &self.plan, &self.overrides)
            .into_iter()
            .map(|span| FoldRange::new(span.start_line, span.end_line_for_kernel()))
            .collect()
    }

    /// 叠加覆盖后还折不折（宿主判断"要不要装折叠工厂"用；纯文本 + 自定义关键字也算折）
    pub fn foldable(&self) -> bool {
        self.plan.foldable_with(&self.overrides)
    }
}

impl From<fold::FoldPlan> for FoldSpec {
    fn from(plan: fold::FoldPlan) -> Self {
        Self::plan_only(plan)
    }
}

impl Default for FoldSpec {
    fn default() -> Self {
        Self::plan_only(fold::FoldPlan::NONE)
    }
}

/// 宿主推来的折叠开关（设置组 `editor.*` 的四个键 + `indent_folding`）
///
/// 与 [`super::EditPrefs`] 同一套口径：正文只记期望值，落内核的动作在 `render` 的同步点；
/// 唯一的例外是覆盖层——它决定**候选**，必须在收到时就重装高亮工厂，不能拖到渲染。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FoldOptions {
    /// 代码折叠总开关（设置 `editor.show_folds` → 内核 `set_folding`；关掉时内核会清掉
    /// 已有折起态，行号栏的折叠标记也不再画）
    pub show: bool,
    /// 运行期覆盖（`editor.indent_folding` / `fold_open_keywords` / `fold_close_keywords`）
    pub overrides: fold::FoldOverrides,
}

impl Default for FoldOptions {
    fn default() -> Self {
        // 两处出厂值一致：设置 `default_show_folds = true`、内核 `LayoutMode::code_editor`
        // 的 `folding: true`（`vendor/gpui-base/src/input/base/mode.rs:89`）
        Self {
            show: true,
            overrides: fold::FoldOverrides::EMPTY,
        }
    }
}

impl EditorBody {
    /// 注入折叠开关（宿主建面板时推一次、设置变更时再推）
    ///
    /// 覆盖层变了要重装高亮工厂（候选由它算），总开关只记期望值——`set_folding` 要 `&mut Window`。
    /// 同值直接返回：重复推设置不该重解析整篇、更不该丢折叠状态。
    pub fn set_fold_options(&mut self, options: FoldOptions, cx: &mut Context<Self>) {
        if self.fold_options == options {
            return;
        }
        let rebind = self.fold_options.overrides != options.overrides;
        self.fold_options = options;
        if rebind {
            let plan = self.plan;
            let spec = self.fold_spec();
            let document_name = self.document_name.clone();
            self.state.update(cx, |state, inner| {
                super::install_highlighter(state, plan, &spec, &document_name, inner);
            });
        }
        cx.notify();
    }

    /// 期望值（宿主推的那一份；状态栏与诊断读它）
    pub fn fold_options(&self) -> &FoldOptions {
        &self.fold_options
    }

    /// 当前生效的折叠口径（档案 + 覆盖；诊断与测试回读用）
    pub fn fold_spec(&self) -> FoldSpec {
        FoldSpec {
            plan: self.profile.fold,
            overrides: self.fold_options.overrides.clone(),
        }
    }

    /// render 同步点：总开关与已落值不一致时才写内核（与 `flush_edit_prefs` 同一条纪律）
    pub(super) fn flush_fold_options(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let show = self.fold_options.show;
        if self.fold_show_wall == show {
            return;
        }
        let state = self.state.clone();
        state.update(cx, |state, state_cx| {
            state.set_folding(show, window, state_cx);
        });
        self.fold_show_wall = show;
    }
}

/// 按折叠策略算内核行号区间（不带运行期覆盖——只给"档案默认口径"的调用方与测试用；
/// 正文实际走 [`FoldSpec::ranges`]，那才是带设置的）
pub fn ranges(text: &str, plan: fold::FoldPlan) -> Vec<FoldRange> {
    FoldSpec::plan_only(plan).ranges(text)
}

/// 按语言查 `FoldPlan` 再算；语言不在注册表里（或该语言不折叠）返回空
pub fn ranges_for_lang(text: &str, lang: LangId) -> Vec<FoldRange> {
    match LangRegistry::new().get(lang) {
        Some(profile) if !profile.fold.is_none() => ranges(text, profile.fold),
        _ => Vec::new(),
    }
}
