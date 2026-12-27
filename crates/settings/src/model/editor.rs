//! 编辑器设置 model（struct + 默认值 + 默认函数）。
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Editor {
    /// 编辑区是否显示行号（即时生效；内核 `LayoutMode::CodeEditor.line_number`）。
    #[serde(default = "default_show_line_numbers")]
    pub show_line_numbers: bool,
    /// 指针停在「有说明」的书签行时，是否显示说明文本（默认开）。
    /// 即时生效：编辑器 render 权威同步点重新投影 gutter 标记；关掉时不再把说明
    /// 文本下发给内核，只画图标不弹提示。
    #[serde(default = "default_bookmark_hover_note")]
    pub bookmark_hover_note: bool,
    /// 代码编辑器是否常显书签列（默认**关**，对齐 VS Code `editor.glyphMargin` 默认 false）。
    /// 开：即使零书签也留出一列（空行悬停出淡书签、点击即加）；关：回到「有书签才出列」，
    /// 零书签不留宽，已有书签照旧显示。即时生效：编辑器 render 权威同步点同步内核
    /// `set_gutter_marker_column`。
    #[serde(default = "default_bookmark_column")]
    pub bookmark_column: bool,
    /// 是否启用代码折叠（2026-10-27 起开关移到设置页；默认开）。
    /// 即时生效：编辑器 render 权威同步点把设置值同步到 `shared.show_folds` →
    /// `sync_fold` 重跑（install / set_folding(false)）。
    #[serde(default = "default_show_folds")]
    pub show_folds: bool,
    /// 是否启用基于缩进的折叠（VS Code 风格；默认开）。
    /// 开启后只要下一行缩进比当前行大，就会出现折叠按钮。
    /// 即时生效：编辑器 render 权威同步点重新计算折叠候选。
    #[serde(default = "default_indent_folding")]
    pub indent_folding: bool,
    /// 折叠箭头的显示时机（`"always"` / `"mouseover"` / `"never"`，默认 `"mouseover"`，
    /// 对齐 VS Code `editor.showFoldingControls` 的默认档）。
    /// 只决定箭头画不画：折叠列宽、折叠候选、折叠/展开动作都不受影响。
    /// 即时生效：编辑器 render 权威同步点同步内核 `set_fold_controls`。
    #[serde(default = "default_show_folding_controls")]
    pub show_folding_controls: String,
    /// 自定义开块关键字列表（折叠用；逗号分隔，大写匹配）。
    /// 默认：`CASE,BEGIN,IF,LOOP,WHILE,FOR,REPEAT`
    /// 即时生效：编辑器 render 权威同步点重新计算折叠候选。
    #[serde(default = "default_fold_open_keywords")]
    pub fold_open_keywords: String,
    /// 自定义闭块关键字列表（折叠用；逗号分隔，大写匹配）。
    /// 默认：`END`（含 `END IF` / `END CASE` 等复合词）
    /// 即时生效：编辑器 render 权威同步点重新计算折叠候选。
    #[serde(default = "default_fold_close_keywords")]
    pub fold_close_keywords: String,
    /// 是否软换行（默认开，与内核 `EditorState` 默认一致；关闭后长行横向滚动）。
    /// 即时生效：app 层建面板时灌（`AppEditorGateway`），设置变更经 `reapply_edit_prefs`
    /// 重推 → 正文 render 同步点写内核 `set_soft_wrap`（刀 D-14）。
    #[serde(default = "default_soft_wrap")]
    pub soft_wrap: bool,
    /// 是否自动闭合括号 / 引号（默认开，与内核一致；关闭后输入 `(` 不再补 `)`）。
    /// 即时生效：同 `soft_wrap` 一条通道，落内核 `set_auto_close`。
    #[serde(default = "default_auto_close")]
    pub auto_close: bool,
    /// 是否智能缩进（默认开；Enter 后按括号结构 / 语言规则选缩进）。
    /// 即时生效：同 `soft_wrap` 一条通道，落内核 `set_smart_indent`。
    #[serde(default = "default_smart_indent")]
    pub smart_indent: bool,
    /// AI 补全（Inline Completion）开关——**当前版本置灰**（registry 登记 disabled），
    /// 内核槽位 `CompletionProvider::inline_completion` 未挂任何 AI 源，恒不产出建议。
    /// 默认关；未来接入 AI 源后放开 disabled，此值立即生效。
    #[serde(default = "default_inline_completion")]
    pub inline_completion: bool,
    /// 新文档默认缩进宽度（空格数；文档级「重设 ▾」可改单个文档）。
    #[serde(default = "default_tab_size")]
    pub default_tab_size: i64,
    /// 新文档默认是否用制表符缩进（false = 空格）。
    #[serde(default = "default_hard_tabs")]
    pub default_hard_tabs: bool,
    /// 新文档默认换行（`"LF"` / `"CRLF"`；落盘值，消费方按文本解析）。
    #[serde(default = "default_line_ending")]
    pub default_line_ending: String,
    /// 新文档默认编码（`"UTF-8"` / `"UTF-8-BOM"` / `"GBK"` / `"UTF-16LE"` / `"UTF-16BE"`；
    /// 落盘值，消费方按文本解析）。
    #[serde(default = "default_encoding")]
    pub default_encoding: String,
    /// 脚本执行超时（毫秒，默认 60000）。到点杀**进程树**，结论带 `timed_out = true`。
    /// 只作用于通用模式的本地脚本（Python / R / Rustc）；数据库查询不受此项影响。
    /// 每次执行时由宿主读出来随 `ScriptRequest` 进执行线程（工作线程不碰全局设置）。
    #[serde(default = "default_env_timeout_ms")]
    pub env_timeout_ms: i64,
    /// 全局默认工具栏布局（编码串；**空串 = 没人存过默认**，新文档产出厂序、「重置」回出厂）。
    ///
    /// 为什么是 `String` 而不是 `Option<String>`：设置库的登记不变式要求"登记默认 == 模型默认 ==
    /// 声明形态"三者同形（`registry::tests::registered_defaults_match_the_model`），而
    /// `SettingValue` 没有可选形态——空串是这里唯一的零值，语义与 `default_line_ending`
    /// 那几项"落盘值由消费方解释"的口径一致。
    ///
    /// 写入口是编辑器自定义面板的「设为默认」（`EditorViewEvent::ToolbarDefaultRequested`
    /// → 宿主 `set_editor_toolbar_default`），新文档在 `materialize` 建面板时读出来当出生布局。
    #[serde(default = "default_toolbar_default")]
    pub toolbar_default: String,
}

impl Default for Editor {
    fn default() -> Self {
        Self {
            show_line_numbers: default_show_line_numbers(),
            bookmark_hover_note: default_bookmark_hover_note(),
            bookmark_column: default_bookmark_column(),
            show_folds: default_show_folds(),
            indent_folding: default_indent_folding(),
            show_folding_controls: default_show_folding_controls(),
            fold_open_keywords: default_fold_open_keywords(),
            fold_close_keywords: default_fold_close_keywords(),
            soft_wrap: default_soft_wrap(),
            auto_close: default_auto_close(),
            smart_indent: default_smart_indent(),
            inline_completion: default_inline_completion(),
            default_tab_size: default_tab_size(),
            default_hard_tabs: default_hard_tabs(),
            default_line_ending: default_line_ending(),
            default_encoding: default_encoding(),
            env_timeout_ms: default_env_timeout_ms(),
            toolbar_default: default_toolbar_default(),
        }
    }
}

/// 没有"用户默认工具栏"（空串；出厂序由 `rds-editor-model::toolbar` 自己给）
fn default_toolbar_default() -> String {
    String::new()
}

fn default_show_line_numbers() -> bool {
    true
}

/// 书签悬停说明默认开（用户原始要求：「鼠标位于当前行时显示信息」）
fn default_bookmark_hover_note() -> bool {
    true
}

/// 书签列常显默认关（对齐 VS Code 的 `editor.glyphMargin` 默认 false）
fn default_bookmark_column() -> bool {
    // 对齐 VS Code 的 `editor.glyphMargin` 默认（false）：零书签不留宽，有书签才出列。
    // 加/摘书签另有三条入口（工具栏 ToggleBookmark、快捷键、正文右键「切换书签」），
    // 不依赖这一列常显——VS Code 同样如此。
    false
}

/// 折叠默认开（2026-10-27：能力表置回 true 后，开关只控制是否显示，不关掉能力）
fn default_show_folds() -> bool {
    true
}

/// 基于缩进的折叠默认开（VS Code 风格，用户习惯）
fn default_indent_folding() -> bool {
    true
}

/// 折叠箭头默认「悬停或当前行才显示」（对齐 VS Code `editor.showFoldingControls: mouseover`）
fn default_show_folding_controls() -> String {
    "mouseover".to_string()
}

/// 折叠开块关键字默认列表（逗号分隔）
fn default_fold_open_keywords() -> String {
    "CASE,BEGIN,IF,LOOP,WHILE,FOR,REPEAT".to_string()
}

/// 折叠闭块关键字默认列表（逗号分隔）
fn default_fold_close_keywords() -> String {
    "END".to_string()
}

/// 软换行默认开（与内核 `EditorState::new` 的 `soft_wrap: true` 一致）
fn default_soft_wrap() -> bool {
    true
}

/// 自动闭合默认开（与内核 `LayoutMode::code_editor` 的 `auto_close: true` 一致）
fn default_auto_close() -> bool {
    true
}

/// 智能缩进默认开（与内核 `LayoutMode::code_editor` 的 `smart_indent: true` 一致）
fn default_smart_indent() -> bool {
    true
}

/// AI 补全默认关（当前版本置灰不可用；放开后接入 AI 源再改默认）
fn default_inline_completion() -> bool {
    false
}

fn default_tab_size() -> i64 {
    4
}

fn default_hard_tabs() -> bool {
    false
}

fn default_line_ending() -> String {
    "LF".to_string()
}

fn default_encoding() -> String {
    "UTF-8".to_string()
}

/// 脚本执行超时默认：60 秒（与 `ports/editor_env.rs::SCRIPT_TIMEOUT_MS` 同值——
/// 两处必须一起改，否则「用户没配过」时前后台口径又会分叉）
fn default_env_timeout_ms() -> i64 {
    60_000
}
