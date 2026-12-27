// 责任: 编辑器正文装配——把内核 `EditorState`（文本 / 光标 / 撤销栈的真相）、词法着色器
// 与装饰层收拢成一个可渲染的实体，并固定「谁先谁后」：内核先建、着色后装、装饰最后叠。
//
// 本文件不做业务判断（脏点 / 执行 / 弹层都不在这里）：那是 `panel`（状态与判据）与 `chrome`
// （命令入口）的事。`EditorBody` 只回答"正文怎么长出来"。
//
// 不拆理由: 着色器热换（`install_highlighter`）必须读同一份 `profile.highlight` / `profile.fold`
// 并在 `new()` 的装配次序里装好，换语言时又要与 `set_indent` 同步落在同一个 `EditorState` 上；
// 拆成子模块就得把 `&mut state` 在两处来回传，而装配次序的约束还是得写在一处。

pub mod colsel;
pub mod completion;
pub mod context_menu;
pub mod decorations;
pub mod diagnostics;
pub mod edit_commands;
pub mod edit_prefs;
pub mod fold;
pub mod highlight;
pub mod inlay;
pub mod line_numbers;
pub mod signature;
pub mod syntect_highlight;
pub mod ts_highlight;

pub use colsel::{BlockSelect, is_multi_line, normalize_offsets};
pub use completion::{
    CompletionView, Item as CompletionViewItem, Match, build as build_completion,
};
pub use decorations::{
    Decoration, Decorations, DiagnosticLevel, Kind as DecorationKind, Layer, ORDER, OutOfOrder,
};
pub use diagnostics::{Diag, Summary as DiagSummary, at as diag_at, normalize as normalize_diags};
pub use edit_commands::{
    KernelAction, Refusal, Route, TextAction, ViewAction, allowed, comment_plan,
};
pub use edit_prefs::EditPrefs;
pub use fold::{
    FoldOptions, FoldSpec, fold_controls_from_setting, ranges as fold_ranges,
    ranges_for_lang as fold_ranges_for_lang,
};
pub use highlight::{LexHighlighter, Span, SqlDialect, TokenClass, plan_spans, sql_spans};
pub use inlay::{InlayHint, InlayKind, normalize as normalize_inlay, visible_in as visible_inlay};
pub use signature::{ParamSegment, SignatureHelpView, SignatureView, from_help as signature_help};
pub use syntect_highlight::{SYNTECT_SYNC_MAX_BYTES, SyntectHighlighter};
pub use ts_highlight::{SYNC_PARSE_TIMEOUT, TreeSitterHighlighter, fill_runs};

use std::ops::Range;
use std::rc::Rc;

use editor_model::fold::FoldPlan;
use editor_model::hidden::{HiddenKind, HiddenSet};
use editor_model::indent::IndentRules;
use editor_model::lang::{HighlightPlan, LangProfile};
use gpui_kit::base::input::{
    Diagnostic, DiagnosticSeverity, FoldControls, FoldRange, GutterDecoration,
    GutterDecorationCollection, InputEdit, InputHighlighter, InputHighlighterFactory,
    RangeDecoration, RangeDecorationCollection, RangeDecorationStyle, RopeExt as _, TabSize,
};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::{Editor, EditorState, InputEvent, Position, Rope};
use gpui_kit::*;

/// 选区统计（0 基行列；状态栏与选区详情弹窗共用这一份，不各自再扫一遍）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SelectionSummary {
    pub start_line: usize,
    pub start_col: usize,
    pub end_line: usize,
    pub end_col: usize,
    /// 覆盖的行数
    pub lines: u32,
    /// 选区内最长一行与选区相交的字符数
    pub longest_line_chars: u32,
    /// 选区字符数（含区间内换行）
    pub chars: u64,
}

/// 正文高亮器：词法着色 + 折叠候选，两个内核接缝合成一个（内核只认一个 `InputHighlighter`）
///
/// SQL 不再按字节数降级（C2，2026-12-04）：词法器改成按可见窗口扫（`highlight.rs` 文件头），
/// 大文件与普通文件走同一条路——所以这里没有"第二档着色器"，方言也就不会被 tree-sitter-sql 顶掉。
struct BodyHighlighter {
    lex: LexHighlighter,
    fold: FoldSpec,
}

impl BodyHighlighter {
    fn new(plan: HighlightPlan, fold: impl Into<FoldSpec>) -> Self {
        Self {
            lex: LexHighlighter::new(plan),
            fold: fold.into(),
        }
    }
}

impl InputHighlighter for BodyHighlighter {
    fn language(&self) -> SharedString {
        self.lex.language()
    }

    fn update(
        &mut self,
        edit: Option<InputEdit>,
        text: &Rope,
        folding: bool,
        window: &mut Window,
        cx: &mut Context<EditorState>,
    ) {
        self.lex.update(edit, text, folding, window, cx);
    }

    fn styles(
        &self,
        range: &std::ops::Range<usize>,
        resolver: &dyn gpui_kit::base::input::HighlightStyleResolver,
    ) -> Vec<(std::ops::Range<usize>, HighlightStyle)> {
        self.lex.styles(range, resolver)
    }

    fn fold_ranges(&self, text: &Rope) -> Vec<FoldRange> {
        self.fold.ranges(&text.to_string())
    }

    /// 候选由正文文本算出：空结果 = 真的没有可折的块（设置关掉缩进折叠时要能清干净）
    fn fold_candidates_are_authoritative(&self) -> bool {
        true
    }
}

/// 正文对外事件（唯一出口：把内核的编辑信号转成一个不依赖内核类型的语义）
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BodyEvent {
    /// 用户改动过文本（撤销/重做/删除/替换都算）。
    ///
    /// **只有真实编辑会发**：内核 `set_value`（打开文件、追加 SQL、另存回填）内部关掉了
    /// 事件发射，所以程序化写入不会冒充"用户改了"。
    Changed,
    /// 行号栏（gutter）上的标记被单击（书签字形所在那一列）。
    ///
    /// 内核不解释语义（`InputEvent::GutterMarkerClick`），这里也只转手：切换书签还是开说明框，
    /// 由视图按 `shift` 决定（旧栈口径：单击翻转、Shift+单击写说明）。
    GutterMarkerClick { line: usize, shift: bool },
}

impl EventEmitter<BodyEvent> for EditorBody {}

/// 按档案装着色工厂：非 SQL 语言交给 tree-sitter；SQL 走自研词法（按可见窗口扫，无字节上限）；
/// `Syntect` 按**文档名**查语法，查不到就只剩折叠。
/// `new` 与 `set_profile` 共用这一份分派，换语言时不会有第二条"怎么上色"的判据。
///
/// `document_name` 只在 `Syntect` 这一档用得上（其余档的语言是编译期常量）：它让
/// "同一份自动档、不同文件"各查各的语法，换文件不用改档案。
fn highlighter_factory(
    plan: HighlightPlan,
    fold: FoldSpec,
    document_name: &str,
) -> InputHighlighterFactory {
    let document_name = document_name.to_owned();
    Rc::new(move |_language: &str| {
        let highlighter: Box<dyn InputHighlighter> = match plan {
            HighlightPlan::TreeSitter { lang } => {
                Box::new(TreeSitterHighlighter::with_fold(lang, fold.clone()))
            }
            HighlightPlan::Syntect { syntax } => {
                let built = match syntax {
                    // 显式语言：按档案写死的语法名查，与文件名无关
                    Some(syntax) => SyntectHighlighter::for_syntax(syntax, fold.clone()),
                    // `auto` 档：让文件名说（`config.toml` → TOML）
                    None => SyntectHighlighter::for_name(&document_name, fold.clone()),
                };
                match built {
                    Some(highlighter) => Box::new(highlighter),
                    // 语法集里也没有这门：不假装上色，但仍要折叠（自动档的折叠是 INDENT）
                    None => Box::new(BodyHighlighter::new(HighlightPlan::None, fold.clone())),
                }
            }
            _ => Box::new(BodyHighlighter::new(plan, fold.clone())),
        };
        Some(highlighter)
    })
}

/// 装 / 换着色器并立刻重解析。
///
/// `plan` 与 `fold` 都空时也要装一个"返回 `None` 的工厂"：内核允许重复设工厂并会清掉旧实例
/// （`vendor/gpui-base/src/input/base/mode.rs:359-369`），这是把上一档语言的着色**卸掉**的唯一路径
/// —— 换到纯文本时若什么都不做，旧 SQL 的色块会留在屏上。
///
/// `fold` 判"空"要按 [`FoldSpec::foldable`]：纯文本档案 + 用户自定义折叠关键字是能折的，
/// 用 `FoldPlan::is_none` 判会把这条设置吞掉。
fn install_highlighter(
    state: &mut EditorState,
    plan: HighlightPlan,
    fold: &FoldSpec,
    document_name: &str,
    cx: &mut Context<EditorState>,
) {
    let needs = !plan.is_none() || fold.foldable();
    let factory: InputHighlighterFactory = if needs {
        highlighter_factory(plan, fold.clone(), document_name)
    } else {
        Rc::new(|_: &str| None)
    };
    state.set_highlighter_factory(factory, cx);
    state.refresh(cx);
}

/// 正文：一个文档一个（与 `EditorPanel` 一一对应）
pub struct EditorBody {
    state: Entity<EditorState>,
    profile: &'static LangProfile,
    /// 生效的着色方案（= `profile.highlight`，但对 SQL 会被文档方言改写）
    ///
    /// 必须是字段而不是每次读 `profile.highlight`：方言是**文档**的属性（`DocMeta.dialect`），
    /// 档案只给默认值 `generic`；读档案就等于把"换方言"跌回 generic（本轮修的就是这个洞）。
    plan: HighlightPlan,
    /// 文档的 SQL 词法口径（默认 `Generic`；非 SQL 语言时只记着，不参与着色）
    sql_dialect: SqlDialect,
    /// 文档名（`config.toml`）：只有 `Syntect` 档用它查语法，其余档次之不用。
    /// 建正文时给一次，换档案（`set_profile`）时沿用它——文件没换，语法查找的输入就没变。
    document_name: String,
    inlay: Vec<InlayHint>,
    /// 书签 gutter 集合（内核实体的句柄；`set_bookmarks` 往里写，条带宽度在建正文时定）
    gutter: GutterDecorationCollection,
    /// 当前诊断（视图副本：装饰层与状态栏摘要都读这一份；内核 `DiagnosticSet` 是同一批数据的
    /// 渲染侧）。两份必须由 `set_diagnostics` 同时写，否则会出现"波浪线有、状态栏没有"。
    diagnostics: Vec<Diag>,
    /// 只读位（唯一权威：内核只在渲染时按它设值，见 `render`）
    read_only: bool,
    /// 缩进设置（视图态一份；内核 `state.mode.tab_size()` 才是生效的那份，`set_indent` 同步两者）
    indent: IndentRules,
    /// 显示空白字符（空格 `•` / 制表符 `→`）：**内核原生渲染**（`set_show_whitespaces`），
    /// 本层不另画字形；这里存一份是为了状态栏与开关回读（内核那个字段没有读口）
    show_whitespaces: bool,
    /// 隐藏字符标注集合（`hidden_set` 非空时懒创建；`None` = 一档都没标/未建）
    ///
    /// 句柄借的是内核实体：正文 drop 时随内核一起释放，无需手动清。
    /// 内核 `RangeDecorationStyle` 只有 `Fill`/`Frame`（无 replacement 字形），所以这里是
    /// **填充标注**而不是把字符替换成 `·`——那是内核能力边界，不是本层取舍。
    invisible: Option<RangeDecorationCollection>,
    /// 标哪几档隐藏字符（视图态一份；区间由它过滤，判据在 `editor_model::hidden`）
    hidden_set: HiddenSet,
    /// 内核 `InputEvent` 订阅（仅持有，随正文实体一起释放）
    _input_sub: Subscription,
    /// 编辑行为三开关的**期望值**（宿主推；设置 `editor.soft_wrap|auto_close|smart_indent`）
    edit_prefs: EditPrefs,
    /// 已落到内核的那一份（`render` 同步点写：三档的 setter 都要 `&mut Window`，
    /// 设置变更的回调口没有窗口，所以落值统一挪到渲染时做）
    edit_prefs_wall: EditPrefs,
    /// 折叠开关的**期望值**（宿主推；设置 `editor.show_folds|indent_folding|fold_*_keywords`）
    ///
    /// 覆盖层（缩进开关 / 自定义关键字）在收到时就重装高亮工厂——它决定候选，拖到渲染会晚一帧；
    /// 只有总开关 `show` 等 `render` 落内核。
    fold_options: FoldOptions,
    /// 已落到内核的总开关（内核 `LayoutMode::code_editor.folding` 没有读口，
    /// 所以这里记一份"我们写下去过什么"，避免每帧重复 `set_folding`）
    fold_show_wall: bool,
    /// 已落到内核的折叠箭头显示策略（设置 `editor.show_folding_controls`；
    /// 与 `fold_show_wall` 同一条纪律——内核没有读口，记一份写下去过什么）
    fold_controls_wall: FoldControls,
    /// 显示行号的**期望值**（宿主推；设置 `editor.show_line_numbers`）
    line_numbers: bool,
    /// 已落到内核的那一份（`render` 同步点写，理由同 `edit_prefs_wall`）
    line_numbers_wall: bool,
    /// 待恢复的折叠区间（本机层 `LocalDocState.view.folds`）：候选定下来之后才落内核，
    /// 所以先存着，`render` 同步点等到有候选再折（见 `body::fold::flush_pending_folds`）
    pending_folds: Vec<(usize, usize)>,
}

impl EditorBody {
    /// 建正文：内核先到位（文本 + 只读位），再装着色/折叠，最后刷一次（内核只在文本变更时
    /// 拉高亮，新文档没有变更事件，不刷就会一直不上色）
    ///
    /// `document_name` 是**文档名**（`config.toml` / `查询 1`）：只有 `Syntect` 档读它
    /// （按名字查语法），其余档读档案里的编译期语言名。档案换了但文件没换时沿用它。
    pub fn new(
        text: impl Into<String>,
        profile: &'static LangProfile,
        document_name: &str,
        read_only: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let text = text.into();
        let plan = profile.highlight;
        // 建正文时只有档案口径：宿主的折叠设置随后 `set_fold_options` 推一次
        let fold = FoldSpec::plan_only(profile.fold);
        let state = cx.new(|cx| {
            let mut state = EditorState::new(window, cx);
            state.set_value(text, window, cx);
            install_highlighter(&mut state, plan, &fold, document_name, cx);
            state
        });
        // 书签 gutter：条带宽度只能设在状态上（`Editor` 组件没有透传口），集合先建空的——
        // 条带在就预留，文字不会因为打/撤书签而横向跳动。
        // 缩进宽度同样只能设在状态上：内核 `input::Indent` 取的就是 `state.mode.tab_size()`，
        // 这里显式设一遍，不依赖内核默认值（两处默认值分别写在 `element.rs` 与 `state.rs`）。
        // 取档案的缩进而不是写死 2 空格：Python 是 4 空格（`PYTHON_PROFILE.indent`），
        // 写死会让"这份文档按什么语言解读"在缩进这一维上撒谎。
        let indent = profile.indent;
        let gutter = state.update(cx, |state, cx| {
            state.set_gutter_decorations_width(px(3.), cx);
            state.set_tab_size(
                TabSize {
                    tab_size: indent.tab_size(),
                    hard_tabs: indent.hard_tabs(),
                },
                cx,
            );
            state.create_gutter_decorations_collection(Vec::new(), cx)
        });
        // 内核只有 `InputEvent` 这一个变更信号（没有 revision 读口，也没有 is_dirty）：
        // 订阅它、只认 `Change`，其余（回车 / 焦点 / 行号栏点击）与脏标无关。
        // 隐藏字符标注的区间是**字节偏移**，文字一动就全失效——开着显示时必须同拍重算，
        // 否则标出来的还是上一版文本的位置（旧栈同一个坑，`f0ace9b9` host.rs）。
        let _input_sub = cx.subscribe(&state, |this, state, event: &InputEvent, cx| {
            match event {
                InputEvent::Change => {}
                // 书签列（glyph margin）点击：内核只报到行，语义在视图（切换 / 写说明）
                InputEvent::GutterMarkerClick { line, shift } => {
                    cx.emit(BodyEvent::GutterMarkerClick {
                        line: *line,
                        shift: *shift,
                    });
                    return;
                }
                _ => return,
            }
            if this.invisible.is_some() {
                let text = state.read(cx).value().to_string();
                this.refresh_invisible(&text, cx);
            }
            cx.emit(BodyEvent::Changed);
        });
        Self {
            state,
            profile,
            plan,
            sql_dialect: SqlDialect::default(),
            document_name: document_name.to_owned(),
            inlay: Vec::new(),
            gutter,
            read_only,
            indent,
            show_whitespaces: false,
            invisible: None,
            hidden_set: HiddenSet::EMPTY,
            _input_sub,
            diagnostics: Vec::new(),
            // 两处出厂值一致（内核 `code_editor` 默认与设置出厂值都是"全开"）：
            // 建正文时不推设置就和默认值一模一样，宿主随后 `set_edit_prefs` 再改
            edit_prefs: EditPrefs::default(),
            edit_prefs_wall: EditPrefs::default(),
            // 折叠两处出厂值也一致（设置 `default_show_folds = true`、内核 `folding: true`）
            fold_options: FoldOptions::default(),
            fold_show_wall: true,
            // 内核出厂 `MouseOver`（`input/base/state.rs` 构造处），与设置出厂值一致
            fold_controls_wall: FoldControls::MouseOver,
            // 行号两处出厂值一致（设置 `default_show_line_numbers = true`、内核默认也开）
            line_numbers: true,
            line_numbers_wall: true,
            pending_folds: Vec::new(),
        }
    }

    pub fn state(&self) -> &Entity<EditorState> {
        &self.state
    }

    pub fn plan(&self) -> HighlightPlan {
        self.plan
    }

    /// 当前 SQL 词法口径（非 SQL 语言时是"记着待用"的那一档，不参与着色）
    pub fn sql_dialect(&self) -> SqlDialect {
        self.sql_dialect
    }

    pub fn fold_plan(&self) -> FoldPlan {
        self.profile.fold
    }

    /// 当前语言档案（着色 / 折叠 / 缩进 / 行注释判据的唯一来源）
    pub fn profile(&self) -> &'static LangProfile {
        self.profile
    }

    /// 换语言档案：着色器重装 + 重解析，缩进跟随档案。
    ///
    /// 这是换语言的**唯一落点**（渲染层）：面板上的语言名、状态栏语言段、命令谓词
    /// （可不可以行注释 / 有没有运行方式）都由调用方按同一份档案各取所需，本层不另存一份。
    /// 同档案直接返回 `false`——重复点当前语言不该让整篇重排、丢失折叠状态。
    ///
    /// 文本、撤销栈、光标全在内核里，换档案不碰它们：语言只决定"怎么读"，不决定"读什么"。
    pub fn set_profile(&mut self, profile: &'static LangProfile, cx: &mut Context<Self>) -> bool {
        if self.profile.id == profile.id {
            return false;
        }
        self.profile = profile;
        // SQL 档要带上文档自己的词法方言：档案里的 `generic` 只是默认值，不是结论
        let plan = profile.highlight.with_sql_dialect(self.sql_dialect);
        self.plan = plan;
        // 折叠口径 = 新档案 + 现有设置覆盖：换语言不能把用户的缩进开关/自定义关键字丢掉
        let fold = self.fold_spec();
        let document_name = self.document_name.clone();
        self.state.update(cx, |state, inner| {
            install_highlighter(state, plan, &fold, &document_name, inner);
        });
        // 缩进随语言（Python 4 空格 / SQL·纯文本 2 空格）：与 `set_indent` 同一条落点，不另写一份
        self.set_indent(profile.indent, cx);
        cx.notify();
        true
    }

    /// 换文档的 SQL 词法方言（**文档属性**驱动着色，不是语言档案）。
    ///
    /// 只在当前档案是 SQL 档时重装着色器：非 SQL 文档（Markdown 里贴的一段 SQL）不因状态栏
    /// 换方言而整篇重解析——先把口径记下，等切回 SQL 档由 [`Self::set_profile`] 带上。
    /// 同值 → `false`（重复点当前方言不该让整篇重排、丢折叠状态）。
    pub fn set_sql_dialect(&mut self, dialect: SqlDialect, cx: &mut Context<Self>) -> bool {
        if self.sql_dialect == dialect {
            return false;
        }
        self.sql_dialect = dialect;
        if !matches!(self.profile.highlight, HighlightPlan::Sql { .. }) {
            return true;
        }
        let plan = HighlightPlan::Sql { dialect };
        self.plan = plan;
        let fold = self.fold_spec();
        let document_name = self.document_name.clone();
        self.state.update(cx, |state, inner| {
            install_highlighter(state, plan, &fold, &document_name, inner);
        });
        cx.notify();
        true
    }

    /// 当前文本（权威读口，供 panel 的脏点比较与执行取代码）
    pub fn text(&self, cx: &App) -> String {
        self.state.read(cx).value().to_string()
    }

    /// 当前文本的字节数（状态栏大小徽标用；**不克隆全文**）
    ///
    /// 状态栏每帧都要摆大小，`text()` 会整篇拷贝一遍——滚动 / 输入时白付一次 O(n)。
    /// 这里只读内核那句 `value().len()`。
    pub fn text_len(&self, cx: &App) -> usize {
        self.state.read(cx).value().len()
    }

    /// 程序化写入（与用户敲键区分：`set_value` 不发 `InputEvent::Change`，所以不会触发
    /// 「用户改了才做」的副作用）
    ///
    /// 文本整篇换掉后旧诊断一律作废（它们按旧文本的行列算）：视图副本与内核集合同时清，
    /// 由宿主算好新的一批再走 `set_diagnostics`——不清就会拿旧区间去画新文本的波浪线。
    ///
    /// **会清撤销栈**：这是"装载一份新文本"的口径（打开文件 / 换语言重载）。用户动作要能
    /// 一次撤销回来的整篇替换走 [`Self::replace_text`]。
    pub fn set_text(
        &mut self,
        text: impl Into<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = text.into();
        self.state
            .update(cx, |state, cx| state.set_value(text, window, cx));
        self.reset_diagnostics(cx);
        // 整篇换文本不走 `InputEvent::Change`，隐藏字符区间（字节偏移）必须在这里重算
        if self.invisible.is_some() {
            let text = self.state.read(cx).value().to_string();
            self.refresh_invisible(&text, cx);
        }
    }

    /// 整篇替换但**保留撤销历史**（转译确认 / 格式化这类用户动作：一次 `Ctrl+Z` 退回原状）
    ///
    /// 与 [`Self::set_text`] 的差别只有内核 API（`replace_all` 而不是 `set_value`）；诊断清理
    /// 同一处，避免两条路径对"旧波浪线还画不画"给出两种答案。
    pub fn replace_text(
        &mut self,
        text: impl Into<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = text.into();
        self.state
            .update(cx, |state, cx| state.replace_all(text, window, cx));
        self.reset_diagnostics(cx);
        // 同上：`replace_all` 也不发 `Change`，标注区间要跟着新文本走
        if self.invisible.is_some() {
            let text = self.state.read(cx).value().to_string();
            self.refresh_invisible(&text, cx);
        }
    }

    /// 替换一段**字节区间**但保留撤销历史（选区转译确认走这里）
    ///
    /// 走内核"先落选区、再按选区替换"那条路（`set_selected_range` + `replace`，与用户选中后
    /// 直接打字同一口径）：一次 `Ctrl+Z` 退回原状，光标停在新文本末尾，区间外的正文不动。
    /// 区间越界夹到文末、`end < start` 按交换处理——调用方不必先夹。
    /// 诊断与不可见字符区间跟 [`Self::replace_text`] 一样必须重算（区间全变了）。
    pub fn replace_range(
        &mut self,
        start: usize,
        end: usize,
        text: impl Into<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let len = self.state.read(cx).value().len();
        let (start, end) = (start.min(len), end.min(len));
        let (start, end) = if start <= end {
            (start, end)
        } else {
            (end, start)
        };
        let text = text.into();
        self.state.update(cx, |state, cx| {
            state.set_selected_range(start..end, cx);
            state.replace(text, window, cx);
        });
        self.reset_diagnostics(cx);
        if self.invisible.is_some() {
            let text = self.state.read(cx).value().to_string();
            self.refresh_invisible(&text, cx);
        }
        cx.notify();
    }

    /// 文本换掉之后清掉两处诊断副本（视图 + 内核集合）
    fn reset_diagnostics(&mut self, cx: &mut Context<Self>) {
        self.diagnostics.clear();
        self.state.update(cx, |state, _inner| {
            let rope = state.text().clone();
            if let Some(set) = state.diagnostics_mut() {
                set.reset(&rope);
            }
        });
    }

    /// 换一批诊断（**唯一落点**：内核 `DiagnosticSet` 与视图副本一起换）
    ///
    /// - 区间按字节，越界夹到文本长度内、`start > end` 按交换处理（判据在
    ///   `body::diagnostics::normalize`，与状态栏摘要同一份口径）；
    /// - 内核按 `Position`（行 / 字符列）索引且有文本快照，所以是**整批替换**（`reset` 后重新
    ///   push），不做增量——文本一改，旧的 Position 就指错地方；
    /// - 级别只决定波浪线颜色（Error 红 / Warning 黄 / Info / Hint），颜色由内核主题给。
    pub fn set_diagnostics(&mut self, diags: Vec<Diag>, cx: &mut Context<Self>) {
        let rope = self.state.read(cx).text().clone();
        let normalized = normalize_diags(diags, rope.bytes().len());
        self.state.update(cx, |state, inner| {
            if let Some(set) = state.diagnostics_mut() {
                set.reset(&rope);
                for diag in &normalized {
                    let start = rope.offset_to_position(diag.start);
                    let end = rope.offset_to_position(diag.end);
                    set.push(
                        Diagnostic::new(start..end, diag.message.clone())
                            .with_severity(severity(diag.level)),
                    );
                }
            }
            inner.notify();
        });
        self.diagnostics = normalized;
        cx.notify();
    }

    /// 当前诊断（宿主与测试的读口；顺序与装配时一致）
    pub fn diagnostics(&self) -> &[Diag] {
        &self.diagnostics
    }

    /// 状态栏摘要（与 `set_diagnostics` 同一份数据，不另算）
    pub fn diagnostic_summary(&self) -> DiagSummary {
        diagnostics::summary(&self.diagnostics)
    }

    pub fn set_read_only(&mut self, read_only: bool, cx: &mut Context<Self>) {
        if self.read_only == read_only {
            return;
        }
        self.read_only = read_only;
        cx.notify();
    }

    /// 显示空白字符（空格 `•` / 制表符 `→`）：**整体交给内核**，本层不画字形
    ///
    /// 内核 `InputBaseState::set_show_whitespaces` 在排版阶段自己插指示符
    /// （`vendor/gpui-base/src/input/base/element.rs layout_whitespace_indicators`，
    /// 色取 `editor_style.editor_invisible`，回退 `muted_foreground`），
    /// 所以这里只做一件事：把开关交给内核（内核字段无读口，本地存一份给状态栏回读）。
    pub fn set_show_whitespaces(
        &mut self,
        show: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.show_whitespaces == show {
            return;
        }
        self.show_whitespaces = show;
        self.state.update(cx, |state, inner| {
            state.set_show_whitespaces(show, window, inner);
        });
        cx.notify();
    }

    /// 当前是否显示空白字符（状态栏回读；内核那份没有 getter）
    pub fn show_whitespaces(&self) -> bool {
        self.show_whitespaces
    }

    /// 改「标哪几档隐藏字符」（面板逐档开关的唯一落点）
    ///
    /// 档位集非空：懒建 `RangeDecorationCollection` 并按当前正文刷一遍区间；
    /// 档位集清空：清掉集合并丢掉句柄（下次开再建，省一次无用的常驻集合）。
    /// 区间判据在 `editor_model::hidden`，本层只按 `set` 过滤。
    pub fn set_hidden_set(&mut self, set: HiddenSet, cx: &mut Context<Self>) {
        if set == self.hidden_set {
            return;
        }
        self.hidden_set = set;
        if set.is_empty() {
            if let Some(collection) = &self.invisible {
                collection.clear(cx);
            }
            self.invisible = None;
        } else {
            if self.invisible.is_none() {
                let collection = self.state.update(cx, |state, inner| {
                    state.create_range_decorations_collection(Vec::new(), inner)
                });
                self.invisible = Some(collection);
            }
            let text = self.state.read(cx).value().to_string();
            self.refresh_invisible(&text, cx);
        }
        cx.notify();
    }

    /// 当前标哪几档（状态栏与面板读这一份；空集 = 一个都没标）
    pub fn hidden_set(&self) -> HiddenSet {
        self.hidden_set
    }

    /// 当前**已开启档位**在正文里的命中数（状态栏与测试的读口；关着也照算，给"能标几处"看）
    pub fn invisible_count(&self, cx: &Context<Self>) -> usize {
        let text = self.state.read(cx).value().to_string();
        editor_model::hidden::ranges_of(&text, self.hidden_set).len()
    }

    /// 各档命中数（下标 = `HiddenKind::index`；面板每行的「本文 N 处」）
    ///
    /// 一次扫描出九个数：面板每行都要数，逐档各扫一遍就是九遍全文。
    pub fn hidden_counts(&self, cx: &App) -> [usize; HiddenKind::COUNT] {
        let text = self.state.read(cx).value().to_string();
        editor_model::hidden::counts(&text)
    }

    /// 当前**真落在内核集合里**的标注区间（按字节，升序；关着 = 空）
    ///
    /// 与 [`Self::invisible_count`] 的区别：那个是"正文里命中几处"（算出来的），这个是
    /// "内核现在真的会画几处"（`RangeDecorationCollection::get_ranges` 读回来的）。
    /// 测试用它钉住"区间不是只在本地算过、而是真交给了内核"。
    pub fn invisible_ranges(&self, cx: &App) -> Vec<Range<usize>> {
        self.invisible
            .as_ref()
            .map(|collection| collection.get_ranges(cx))
            .unwrap_or_default()
    }

    /// 把整篇文本重新扫一遍，刷进标注集合（`None` = 一档都没标，什么都不做）
    ///
    /// 填充色取 `warning` 30% 透明：与诊断波浪线区分，且明暗两套主题都够可见
    /// （与旧栈 `f0ace9b9` 同一口径）。这里不做"每帧重扫"——只在档位翻转与文本变更时算。
    fn refresh_invisible(&self, text: &str, cx: &mut Context<Self>) {
        let Some(collection) = &self.invisible else {
            return;
        };
        let color = cx.theme().colors.warning.opacity(0.3);
        let decorations = editor_model::hidden::ranges_of(text, self.hidden_set)
            .into_iter()
            .map(|range| {
                RangeDecoration::new(range)
                    .with_style(RangeDecorationStyle::Fill)
                    .with_color(color)
            })
            .collect::<Vec<_>>();
        collection.set(decorations, cx);
    }

    /// 改缩进宽度 / 制表符（**唯一落点**：内核 `state.mode.tab_size()` 只有本层会写）
    ///
    /// Tab 键、回车自动缩进、软制表符显示宽度全走内核，读的都是 `state.mode.tab_size()`——
    /// 也就是 `set_tab_size` 设下去的那份值。视图态字段只是"落盘要写什么"的权威，
    /// 与内核态必须由这同一个方法同步，不能只改字段。
    pub fn set_indent(&mut self, indent: IndentRules, cx: &mut Context<Self>) {
        if self.indent == indent {
            return;
        }
        self.indent = indent;
        self.state.update(cx, |state, inner| {
            state.set_tab_size(
                TabSize {
                    tab_size: indent.tab_size(),
                    hard_tabs: indent.hard_tabs(),
                },
                inner,
            );
        });
        cx.notify();
    }

    /// 当前缩进设置（会话落盘与状态栏都读这一份，不另记）
    pub fn indent(&self) -> IndentRules {
        self.indent
    }

    /// 直接设定选区（会话恢复用）：**字节区间**，两端由内核钳制
    ///
    /// 与 [`EditorBody::reveal`] 的分工：`reveal` 落光标并滚动，本方法只改选区。恢复时先落
    /// 光标再落选区（内核 `set_cursor_position` 会清掉选区，顺序反了选区就没了——旧
    /// `restore_session` 也是这个次序）。
    pub fn select_range(&mut self, start: usize, end: usize, cx: &mut Context<Self>) {
        self.state.update(cx, |state, inner| {
            state.set_selected_range(start..end, inner)
        });
        cx.notify();
    }

    /// 是否只读（`Render` 每帧按它设内核，测试也据此断言）
    pub fn read_only(&self) -> bool {
        self.read_only
    }

    /// 换一批虚文本提示（inlay 的内容来自 panel/services，本层只负责排序与装配）
    pub fn set_inlay(&mut self, hints: Vec<InlayHint>, cx: &mut Context<Self>) {
        self.inlay = inlay::normalize(hints);
        cx.notify();
    }

    pub fn inlay(&self) -> &[InlayHint] {
        &self.inlay
    }

    /// 换一批书签 gutter 记号（行号 **0 起**，与 `cursor_position` / `reveal` 同口径）
    ///
    /// 每条覆盖**整行**（行首到行尾），不是空区间：内核把空区间当"行边界"标记，只画一个
    /// `条带宽 × 8px` 的圆点（`vendor/gpui-base` `element.rs::GUTTER_BOUNDARY_MARK_HEIGHT`），
    /// 3px 宽的点落在行首几乎看不见 —— 打上书签像没打。整行区间走 `DecorationRows::Lines`
    /// 分支，画成"整行高 × 条带宽"的竖条，与 DBeaver / VSCode 的书签槽同形。
    /// 空行（含文末空行）也给一个非空区间，否则又退回边界点。
    /// 颜色由调用方给主题 Token（本层不造色）；行号越界时 `line_start_offset` 落到文末，
    /// 记号跟着停在那里，不 panic。
    pub fn set_bookmarks(&mut self, lines: &[usize], color: Hsla, cx: &mut Context<Self>) {
        let offsets: Vec<Range<usize>> = {
            let state = self.state.read(cx);
            let rope = state.text();
            lines
                .iter()
                .map(|line| {
                    let start = rope.line_start_offset(*line);
                    let end = rope.line_end_offset(*line);
                    // 空行：撑到 1 字节；末行无内容时夹到文末（此时确实没有可画的行高）
                    let end = if end > start {
                        end
                    } else {
                        (start + 1).min(rope.len())
                    };
                    start..end
                })
                .collect()
        };
        let marks: Vec<GutterDecoration> = offsets
            .into_iter()
            .map(|range| GutterDecoration::new(range).with_color(color))
            .collect();
        self.gutter.set(marks, cx);
    }

    /// 当前 gutter 记号的字节区间（装配与测试的读口；空 = 没有书签）
    pub fn gutter_marks(&self, cx: &App) -> Vec<Range<usize>> {
        self.gutter.get_ranges(cx)
    }

    /// 把书签投影成内核 gutter 标记（**字形 + 悬停说明**；行号 **0 起**）
    ///
    /// 与 [`Self::set_bookmarks`] 分工：那个是行级因编辑而移动的 tracked 条带
    /// （`reanchor_bookmarks` 反读的锚），这里给的是行号栏里的字形——无说明画书签字形，
    /// 有说明画带横线的变体（形状区分，不靠颜色），指针停在该行时内核弹说明。
    ///
    /// `hover_note = false`（设置「悬停显示书签说明」关掉）时说明下发空串：内核照画字形、
    /// 不弹提示；判据与旧栈 `push_gutter_markers` 同一条（关掉 ≠ 看不见书签）。
    pub fn set_bookmark_markers(
        &mut self,
        entries: &[(usize, Option<String>)],
        hover_note: bool,
        cx: &mut Context<Self>,
    ) {
        use gpui_kit::base::input::{GutterMarker, GutterMarkerKind};
        let markers: Vec<GutterMarker> = entries
            .iter()
            .map(|(line, note)| {
                let label = note
                    .as_deref()
                    .map(str::trim)
                    .filter(|label| !label.is_empty());
                GutterMarker {
                    line: *line,
                    kind: if label.is_some() {
                        GutterMarkerKind::BookmarkNote
                    } else {
                        GutterMarkerKind::Bookmark
                    },
                    note: if hover_note {
                        label.unwrap_or_default()
                    } else {
                        ""
                    }
                    .into(),
                }
            })
            .collect();
        self.state
            .update(cx, |state, cx| state.set_gutter_markers(markers, cx));
    }

    /// 是否常显书签列（设置「常显书签列」；关掉后零书签不留宽，已有书签照旧显示）
    pub fn set_bookmark_column(&mut self, show: bool, cx: &mut Context<Self>) {
        self.state
            .update(cx, |state, cx| state.set_gutter_marker_column(show, cx));
    }

    /// 把某行（**0 起**）的 gutter 说明钉住常显（`None` 清除）；指针一动内核就让位给 hover 说明
    ///
    /// 用途是"跳转落地后立刻看到这行写了什么"：书签管理器双击、`F8` / `Shift+F8` 都把
    /// 落点行钉上，用户不必再把鼠标移到行号栏。内核 `set_gutter_markers` 一变就自动作废
    /// pin（说明被改 / 被删时不会留下一条过期气泡）。
    pub fn set_gutter_note_pin(&mut self, line: Option<usize>, cx: &mut Context<Self>) {
        self.state
            .update(cx, |state, cx| state.set_gutter_note_pin(line, cx));
    }

    // ---------------------------------------------------------------- 折叠命令
    //
    // 折叠**候选**与**折叠态**都在内核里（`model::fold::spans` 算候选 → 内核 `fold_map`
    // 持有收/展）。此前唯一入口是行号栏那个箭头（鼠标），键盘与命令面板一条都没有；
    // 下面四条把它们补成"动作"，落点仍是内核——本层不缓存折叠态，读也回内核读。
    //
    // 内核没有公开的"按行折叠"接口（`display_map` 是 `pub(super)`），
    // 所以 `toggle_fold_at_row` / `set_all_folded` / `folded_count` / `fold_candidate_count`
    // 是本仓对 `vendor/gpui-base` 的私有 patch（`input/base/state.rs`，带 patch 注释）。

    /// 光标所在行的折叠 / 展开（`Ctrl+Shift+[`）
    ///
    /// 返回 `false` = 该行既没折起、也不是折叠候选（命令面板里点了不会假装折过）。
    pub fn toggle_fold_at_cursor(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(row) = self.cursor_row(cx) else {
            return false;
        };
        self.state
            .update(cx, |state, cx| state.toggle_fold_at_row(row, cx))
    }

    /// 展开光标所在的那一块（`Ctrl+Shift+]`）；`false` = 光标既不在折叠块首行、也不在其中
    ///
    /// 走内核的 `unfold_row`（先认首行手柄，再退化到"展开包住该行的块"）：折完那一刻光标
    /// 还停在块首行，只用 `unfold_at` 的话 `Ctrl+Shift+]` 会没反应。
    pub fn unfold_at_cursor(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(row) = self.cursor_row(cx) else {
            return false;
        };
        self.state.update(cx, |state, cx| state.unfold_row(row, cx))
    }

    /// 全部折叠 / 全部展开；返回按候选处理的块数（`0` = 这份文档没有可折的块）
    pub fn set_all_folded(&mut self, folded: bool, cx: &mut Context<Self>) -> usize {
        self.state
            .update(cx, |state, cx| state.set_all_folded(folded, cx))
    }

    /// 当前折起来的块数（测试读口与将来的状态栏段共用）
    pub fn folded_count(&self, cx: &App) -> usize {
        self.state.read(cx).folded_count()
    }

    /// 已登记的折叠候选块数（"能不能折"的判据：纯文本恒 0）
    pub fn fold_candidate_count(&self, cx: &App) -> usize {
        self.state.read(cx).fold_candidate_count()
    }

    /// 活动光标所在行（0 基；无光标时 `None`）
    fn cursor_row(&self, cx: &App) -> Option<usize> {
        let state = self.state.read(cx);
        let offset = state.cursor_offsets().first().copied()?;
        Some(state.text().offset_to_point(offset).row)
    }

    /// 按动作标签转手折叠命令（面板分发只认识标签，四条落点都在本层）
    ///
    /// 返回内核是否真的动了折叠态；调用方（`EditorView::handle`）不看返回值——
    /// 没有候选时"什么都没折"不是错误，命令照常算 Done。
    pub fn fold_by_tag(&mut self, tag: &str, cx: &mut Context<Self>) -> bool {
        match tag {
            "view.fold-toggle" => self.toggle_fold_at_cursor(cx),
            "view.fold-unfold" => self.unfold_at_cursor(cx),
            "view.fold-all" => self.set_all_folded(true, cx) > 0,
            _ => self.set_all_folded(false, cx) > 0,
        }
    }

    /// 当前装饰集合（按固定层序重算一遍；脏区层（`Layer::Dirty`）仍待接）
    pub fn decorations(&self) -> Decorations {
        let mut decorations = Decorations::new();
        // 层序从最底层开始：Inlay 在第 3 层，诊断紧随其后（`ORDER` 的第 4 层）；
        // 越界时 `to_decorations` 会报错，正常装配不会越（这里忽略返回值不隐藏问题：
        // 层序本身有 `ORDER` 的断言锁着）
        let _ = inlay::apply(&mut decorations, &self.inlay);
        let _ = diagnostics::to_decorations(&self.diagnostics, &mut decorations);
        decorations
    }

    /// 框选一块（列编辑入口；判据在 `colsel`，矩形换算在内核）
    pub fn select_block(
        &mut self,
        start: usize,
        end: usize,
        cx: &mut Context<Self>,
    ) -> BlockSelect {
        self.state
            .update(cx, |state, cx| colsel::select_block(state, start, end, cx))
    }

    /// 当前全部光标偏移（活动在前；宿主与 L3 断言用它核对框选真的落到内核）
    pub fn cursor_offsets(&self, cx: &App) -> Vec<usize> {
        self.state.read(cx).cursor_offsets()
    }

    /// 当前光标个数（多光标 / 块选区 > 1；状态栏「N 光标」一格的判据）
    pub fn cursor_count(&self, cx: &App) -> usize {
        self.state.read(cx).cursor_count()
    }

    /// 向上加一个同列光标（`Ctrl+Alt+↑` 的内核动作；同列保持由内核的
    /// `column_anchor` 负责，本层不算列宽）
    pub fn add_cursor_above(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use gpui_kit::base::input::AddCursorAbove;
        self.state.update(cx, |state, cx| {
            state.add_cursor_above(&AddCursorAbove, window, cx)
        });
        cx.notify();
    }

    /// 向下加一个同列光标（`Ctrl+Alt+↓`）
    pub fn add_cursor_below(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use gpui_kit::base::input::AddCursorBelow;
        self.state.update(cx, |state, cx| {
            state.add_cursor_below(&AddCursorBelow, window, cx)
        });
        cx.notify();
    }

    /// 只保留活动光标（`Esc` 的同一条内核路径：`selections.remove_all_but_active`）
    ///
    /// 与内核的差别只有一点：Esc 只在还有额外光标时才动手，这里无条件调用——
    /// 单光标时调用是空操作，不需要调用方先判。
    pub fn collapse_cursors(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.state
            .update(cx, |state, cx| state.collapse_cursors(window, cx));
        cx.notify();
    }

    /// 当前选区（**字节偏移** `[start, end)`；`None` = 只有光标、没有选区）
    ///
    /// 与 [`Self::select_range`] 成对：会话快照按这一对存/取选区。
    /// 光标在选区的哪一端不单独记——恢复时内核按 `reversed` 自行决定方向，
    /// 快照只需要"选了哪一段"。
    pub fn selection_offsets(&self, cx: &App) -> Option<(usize, usize)> {
        let range = self.state.read(cx).selected_range();
        (!range.is_empty()).then_some((range.start, range.end))
    }

    /// 选区统计（行列 + 行数 / 最长行字符数 / 字符数）；`None` = 无选区
    ///
    /// 口径（用户裁决）：列 = 选区内**最长一行**与选区相交的字符数（单行即选区字符数）；
    /// 行列 0 基，换算用内核的 `position_for_offset`，状态栏再 +1。
    pub fn selection_summary(&self, cx: &App) -> Option<SelectionSummary> {
        let range = self.selection_offsets(cx)?;
        self.summary_of(cx, range)
    }

    /// 指定字节区间 `[start, end)` 的选区统计（`None` = 区间为空 / 越界）
    ///
    /// 为什么要有这一条：状态栏的「对齐」浮层一开就把焦点交给分隔符输入框，内核的选区
    /// 随之收起——但"用户选的是哪几行"是打开那一刻的事实，浮层仍要照着它显示与执行。
    pub fn summary_of(&self, cx: &App, range: (usize, usize)) -> Option<SelectionSummary> {
        let (start, end) = range;
        if end <= start {
            return None;
        }
        let state = self.state.read(cx);
        let rope = state.text();
        if end > rope.len() {
            return None;
        }
        let positions = (
            state.position_for_offset(start),
            state.position_for_offset(end),
        );
        let (start_pos, end_pos) = positions;
        let start_line = start_pos.line as usize;
        let end_line = end_pos.line as usize;
        let start_col = start_pos.character as usize;
        let end_col = end_pos.character as usize;
        let lines = (end_line - start_line + 1) as u32;

        let mut longest = 0usize;
        for line in start_line..=end_line {
            // `slice_line` 已剥掉行尾 `\n`；CRLF 文档还会留下 `\r`，按 VSCode 口径不计入字符数
            let slice = rope.slice_line(line);
            let mut chars = 0usize;
            let mut last = '\0';
            for ch in slice.chars() {
                chars += 1;
                last = ch;
            }
            if chars > 0 && last == '\r' {
                chars -= 1;
            }
            let in_selection = if start_line == end_line {
                end_col.saturating_sub(start_col)
            } else if line == start_line {
                chars.saturating_sub(start_col)
            } else if line == end_line {
                end_col.min(chars)
            } else {
                chars
            };
            longest = longest.max(in_selection);
        }

        Some(SelectionSummary {
            start_line,
            start_col,
            end_line,
            end_col,
            lines,
            longest_line_chars: longest as u32,
            // 字符数不是字节数：用内核同一份 rope 数，避免 UTF-8 多字节把统计放大
            chars: rope.slice(start..end).len_chars() as u64,
        })
    }

    /// 全文总行数（「文件信息」详情弹窗用；不克隆正文）
    pub fn total_lines(&self, cx: &App) -> u64 {
        self.state.read(cx).text().lines_len() as u64
    }

    /// 当前光标所在的行列（**0 起**，软换行/折叠下由内核换算；状态栏与测试的读口）
    pub fn cursor_position(&self, cx: &App) -> Position {
        self.state.read(cx).cursor_position()
    }

    /// 内核是否已经出过一帧（有布局才有"滚到目标"；未出帧时只剩光标落点）
    pub fn has_layout(&self, cx: &App) -> bool {
        self.state.read(cx).visible_row_range().is_some()
    }

    /// 把光标落到第 `line` 行第 `column` 列（**0 起**）。
    ///
    /// "打开并跳到第 N 行"的全部实现都在这里交给内核：偏移换算、软换行/折叠下的行定位、
    /// 把目标滚进视口、光标闪烁与聚焦，全是 `InputBaseState::set_cursor_position` 的职责，
    /// 本层不自己算行高或滚动位置。
    ///
    /// 注意：首次出帧前内核还没有布局，滚动会落空（光标仍然落对）——延后一帧由
    /// [`crate::panel::EditorView::reveal`] 负责。
    pub fn reveal(
        &mut self,
        line: usize,
        column: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let position = Position {
            line: u32::try_from(line).unwrap_or(u32::MAX),
            character: u32::try_from(column).unwrap_or(u32::MAX),
        };
        self.state.update(cx, |state, cx| {
            state.set_cursor_position(position, window, cx)
        });
    }

    /// 行注释开关（`Ctrl+/`）：按落点表在本地算规则，再走内核 `replace` 保留撤销栈
    ///
    /// 顺序固定：选中被替换块 → `replace` → 选中整块。走 `replace` 而不是 `set_value`，
    /// 因为后者会清掉撤销栈（注释必须可撤销）。
    pub fn toggle_comment(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), Refusal> {
        if !self.state.read(cx).is_editable() {
            return Err(Refusal::ReadOnly);
        }
        let selection = self.state.read(cx).selected_range();
        let text = self.state.read(cx).text().to_string();
        let Some(edit) = edit_commands::comment_plan(self.profile, &text, selection) else {
            return Err(Refusal::NoCommentSyntax);
        };
        let replaced = edit.replaced;
        let block = edit.block;
        let after = edit.selection;
        self.state.update(cx, |state, inner| {
            state.set_selected_range(replaced, inner);
            state.replace(block, window, inner);
            state.set_selected_range(after, inner);
        });
        Ok(())
    }

    /// 选中行按分隔符对齐（右键菜单的预设 / 自定义、状态栏「对齐」浮层共用这一条）
    ///
    /// 规则在 `editor_model::align`（纯计算），这里只做三件事：判只读、把规则算出的整块
    /// 走内核 `replace`（保留撤销栈：一次 `Ctrl+Z` 退回原状）、把选区落回整块。
    /// 顺序与 [`Self::toggle_comment`] 完全一致，两处不许各写一套。
    ///
    /// `Err` 是给用户看的一句话（只读 / 分隔符为空 / 选中的行不够两行）；成功返回参与对齐的行数。
    pub fn align_selection(
        &mut self,
        separator: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<usize, String> {
        let selection = self.state.read(cx).selected_range();
        self.align_selection_range((selection.start, selection.end), separator, window, cx)
    }

    /// 按**指定**字节区间对齐（浮层用：焦点已经不在正文，内核选区不可靠）
    ///
    /// 口径与 [`Self::align_selection`] 完全一致，只是区间由调用方给；改写仍然先
    /// `set_selected_range(replaced)` 再 `replace`，撤销栈照旧是一步。
    pub fn align_selection_range(
        &mut self,
        selection: (usize, usize),
        separator: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<usize, String> {
        // 只读位以本对象的字段为准（内核那份每帧被 `Editor::render` 回写，见 render 的注释）
        if self.read_only || !self.state.read(cx).is_editable() {
            return Err("文档是只读的，不能对齐".to_string());
        }
        let text = self.state.read(cx).text().to_string();
        if selection.1 > text.len() {
            return Err("选区已经失效，请重新选中要对齐的行".to_string());
        }
        let tab_width = self.indent.tab_size();
        let edit =
            editor_model::align::align_lines(&text, selection.0..selection.1, separator, tab_width)
                .map_err(|problem| problem.message().to_string())?;
        let replaced = edit.replaced;
        let block = edit.block;
        let after = edit.selection;
        self.state.update(cx, |state, inner| {
            state.set_selected_range(replaced, inner);
            state.replace(block, window, inner);
            state.set_selected_range(after, inner);
        });
        cx.notify();
        Ok(edit.aligned)
    }

    /// 右键菜单用：此刻能不能对齐（可编辑 + 选区覆盖 ≥ 2 行）
    ///
    /// 与 [`Self::align_selection`] 同一条判据的前半段（只读 + 行数），但**不预演**分隔符
    /// ——菜单不知道用户会点哪一条，「选中的行里有没有这个分隔符」留给点下去那一刻报告。
    pub fn align_readiness(&self, cx: &App) -> bool {
        !self.read_only
            && self.state.read(cx).is_editable()
            && self
                .selection_summary(cx)
                .is_some_and(|summary| summary.lines >= 2)
    }

    /// 把内核动作投给焦点节点（只读态下改文本的动作先拦）
    pub fn perform(
        &self,
        action: KernelAction,
        window: &mut Window,
        cx: &mut App,
    ) -> Result<(), Refusal> {
        let read_only = !self.state.read(cx).is_editable();
        edit_commands::allowed(Route::Kernel(action), read_only)?;
        action.dispatch(window, cx);
        Ok(())
    }
}

impl Render for EditorBody {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // 编辑行为三开关的落值同步点：设置变更的回调口没有 `Window`，三个内核 setter 又都要，
        // 所以统一在渲染时落（期望值与已落值不同才写，见 `body::edit_prefs`）。
        self.flush_edit_prefs(window, cx);
        // 折叠总开关（`editor.show_folds`）的同一处同步点：`set_folding` 也要 `&mut Window`
        self.flush_fold_options(window, cx);
        // 显示行号（`editor.show_line_numbers`）：同一个理由——`set_line_number` 要窗口
        self.flush_line_numbers(window, cx);
        // 折叠态恢复（本机层 `LocalDocState.view.folds`）：候选齐了才折，落地不带窗口
        self.flush_pending_folds(cx);
        // 0.10.0 的 `Input::render` 每帧都会把 `state.set_readonly(元素上的值)` 写回内核
        // （`gpui-component/src/input/input.rs:628`），所以只读位的唯一权威是本对象的字段，
        // 只在内核上调 `set_readonly` 会被下一帧抹掉（M5-3a 实测）。
        //
        // 右键菜单：内核的自定义 builder 会**整体替换**内置菜单，所以交的是"内置六项 + 对齐"
        // 的完整清单（内容模型在 `body::context_menu`；这里只带当拍的判据进去）。
        let state = self.state.clone();
        let alignable = self.align_readiness(cx);
        div().size_full().min_h_0().child(
            Editor::new(&self.state)
                .appearance(false)
                .bordered(false)
                .readonly(self.read_only)
                .size_full()
                .context_menu(move |menu, _window, cx| {
                    let capabilities = state.read(cx).context_menu_capabilities();
                    let rows = context_menu::plan(&capabilities, alignable);
                    context_menu::render(menu, rows)
                }),
        )
    }
}

/// 装饰层级别 → 内核诊断级别（一一对应，不合并：内核按这四级取主题色）
fn severity(level: DiagnosticLevel) -> DiagnosticSeverity {
    match level {
        DiagnosticLevel::Error => DiagnosticSeverity::Error,
        DiagnosticLevel::Warning => DiagnosticSeverity::Warning,
        DiagnosticLevel::Info => DiagnosticSeverity::Info,
        DiagnosticLevel::Hint => DiagnosticSeverity::Hint,
    }
}
