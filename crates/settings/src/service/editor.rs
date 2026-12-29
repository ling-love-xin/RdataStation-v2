//! 编辑器设置项的写入处理（`apply_slot`，由 `SettingsService::apply_by_key` 分发）与读写访问器。
use gpui_kit::App;

use crate::SettingsService;
use crate::model::Settings;
use crate::persistence::persist;
use crate::registry::{SettingValue, Slot};

/// 本域 slot 的标量写入处理；返回 `false` 表示拒绝（值形态不符 / 复合值 / 无法解析）。
pub(crate) fn apply_slot(
    slot: Slot,
    value: SettingValue,
    _window: Option<&mut gpui_kit::Window>,
    cx: &mut App,
) -> bool {
    match slot {
        Slot::EditorShowLineNumbers => {
            let Some(on) = value.as_bool() else {
                return false;
            };
            SettingsService::set_show_line_numbers(on, cx);
        }
        Slot::EditorBookmarkHoverNote => {
            let Some(on) = value.as_bool() else {
                return false;
            };
            SettingsService::set_bookmark_hover_note(on, cx);
        }
        Slot::EditorBookmarkColumn => {
            let Some(on) = value.as_bool() else {
                return false;
            };
            SettingsService::set_bookmark_column(on, cx);
        }
        Slot::EditorShowFolds => {
            let Some(on) = value.as_bool() else {
                return false;
            };
            SettingsService::set_show_folds(on, cx);
        }
        Slot::EditorIndentFolds => {
            let Some(on) = value.as_bool() else {
                return false;
            };
            SettingsService::set_indent_folding(on, cx);
        }
        Slot::EditorShowFoldingControls => {
            let Some(v) = value.as_text() else {
                return false;
            };
            // 只认三档（与登记表同一套值域；手改坏时拒绝，不猜）。
            if !(v == "always" || v == "mouseover" || v == "never") {
                return false;
            }
            SettingsService::set_show_folding_controls(v, cx);
        }
        Slot::EditorFoldOpenKeywords => {
            let Some(keywords) = value.as_text() else {
                return false;
            };
            SettingsService::set_fold_open_keywords(keywords.to_string(), cx);
        }
        Slot::EditorFoldCloseKeywords => {
            let Some(keywords) = value.as_text() else {
                return false;
            };
            SettingsService::set_fold_close_keywords(keywords.to_string(), cx);
        }
        Slot::EditorSoftWrap => {
            let Some(on) = value.as_bool() else {
                return false;
            };
            SettingsService::set_soft_wrap(on, cx);
        }
        Slot::EditorAutoClose => {
            let Some(on) = value.as_bool() else {
                return false;
            };
            SettingsService::set_auto_close(on, cx);
        }
        Slot::EditorSmartIndent => {
            let Some(on) = value.as_bool() else {
                return false;
            };
            SettingsService::set_smart_indent(on, cx);
        }
        Slot::EditorInlineCompletion => {
            let Some(on) = value.as_bool() else {
                return false;
            };
            SettingsService::set_inline_completion(on, cx);
        }
        Slot::EditorDefaultTabSize => {
            let Some(n) = value.as_number() else {
                return false;
            };
            if !(1.0..=16.0).contains(&n) {
                return false;
            }
            SettingsService::set_default_tab_size(n as i64, cx);
        }
        Slot::EditorDefaultHardTabs => {
            let Some(on) = value.as_bool() else {
                return false;
            };
            SettingsService::set_default_hard_tabs(on, cx);
        }
        Slot::EditorDefaultLineEnding => {
            let Some(v) = value.as_text() else {
                return false;
            };
            // 只认 LF / CRLF（与「重设 ▾」同一套换行档；手改坏时拒绝，不猜）。
            if !(v == "LF" || v == "CRLF") {
                return false;
            }
            SettingsService::set_default_line_ending(v, cx);
        }
        Slot::EditorDefaultEncoding => {
            let Some(v) = value.as_text() else {
                return false;
            };
            // 只认编码五档（与「重设 ▾」同一套档；手改坏时拒绝，不猜）。
            if !(v == "UTF-8"
                || v == "UTF-8-BOM"
                || v == "GBK"
                || v == "UTF-16LE"
                || v == "UTF-16BE")
            {
                return false;
            }
            SettingsService::set_default_encoding(v, cx);
        }
        Slot::EditorEnvTimeoutMs => {
            let Some(n) = value.as_number() else {
                return false;
            };
            // 1 秒 – 1 小时：低于 1 秒会把正常启动的脚本误杀，高于 1 小时等于没超时。
            if !(1_000.0..=3_600_000.0).contains(&n) {
                return false;
            }
            SettingsService::set_env_timeout_ms(n as i64, cx);
        }
        Slot::EditorToolbarDefault => {
            let Some(v) = value.as_text() else {
                return false;
            };
            // 空串 = 清除默认（回出厂）；非空原样存。编码串的合法性由消费方
            // `rds-editor-model::toolbar::decode` 兜底（解不开就走出厂序，不在这里复制一份语法）。
            let trimmed = v.trim();
            SettingsService::set_editor_toolbar_default(
                (!trimmed.is_empty()).then(|| trimmed.to_string()),
                cx,
            );
        }
        _ => return false,
    }
    true
}

impl SettingsService {
    /// 读取当前主题模式。
    /// 当前「显示行号」开关（`EditorHostPanel::render` 渲染同步点读取）。
    pub fn show_line_numbers(cx: &App) -> bool {
        cx.global::<Settings>().editor.show_line_numbers
    }
    /// 编辑器默认值快照（新建文档 / 无会话文档应用；已开文档走「重设 ▾」）。
    pub fn editor_defaults(cx: &App) -> crate::model::Editor {
        cx.global::<Settings>().editor.clone()
    }
    /// 行号开关：更新 global → 持久化 → 立即重绘所有窗口。
    ///
    /// 即时生效靠 `refresh_windows`：下一帧 `EditorHostPanel::render` 读到新值，
    /// 与面板内缓存比较后同步到内核 `set_line_number`（值相同不通知，无重绘循环）。
    pub fn set_show_line_numbers(on: bool, cx: &mut App) {
        {
            let settings = cx.global_mut::<Settings>();
            settings.editor.show_line_numbers = on;
        }
        persist(&cx.global::<Settings>().clone());
        cx.refresh_windows();
    }
    /// 读取「书签悬停说明」开关（`EditorHostPanel::render` 渲染权威同步点读取）。
    ///
    /// 没有全局 `Settings` 时退到模型默认值：headless 用例（编辑器网关 / 面板）不装
    /// 设置服务，而开文档路径会读这一项——读不到就 panic 会把整批用例带红。
    pub fn bookmark_hover_note(cx: &App) -> bool {
        match cx.try_global::<Settings>() {
            Some(settings) => settings.editor.bookmark_hover_note,
            None => crate::model::Editor::default().bookmark_hover_note,
        }
    }
    /// 书签悬停说明开关：更新 global → 持久化 → 立即重绘所有窗口。
    ///
    /// 即时生效靠 `refresh_windows`：下一帧 `EditorHostPanel::render` 读到新值，
    /// 与面板内缓存比较后重新投影 gutter 标记（关掉时不再下发说明文本）。
    pub fn set_bookmark_hover_note(on: bool, cx: &mut App) {
        {
            let settings = cx.global_mut::<Settings>();
            settings.editor.bookmark_hover_note = on;
        }
        persist(&cx.global::<Settings>().clone());
        cx.refresh_windows();
    }
    /// 读取「常显书签列」开关（`EditorHostPanel::render` 渲染权威同步点读取）。
    ///
    /// 同 [`Self::bookmark_hover_note`]：无全局 `Settings` 时退到模型默认值。
    pub fn bookmark_column(cx: &App) -> bool {
        match cx.try_global::<Settings>() {
            Some(settings) => settings.editor.bookmark_column,
            None => crate::model::Editor::default().bookmark_column,
        }
    }
    /// 常显书签列开关：更新 global → 持久化 → 立即重绘所有窗口。
    ///
    /// 即时生效靠 `refresh_windows`：下一帧 `EditorHostPanel::render` 读到新值，
    /// 与面板内缓存比较后同步内核 `set_gutter_marker_column`（关掉后零书签不留宽）。
    pub fn set_bookmark_column(on: bool, cx: &mut App) {
        {
            let settings = cx.global_mut::<Settings>();
            settings.editor.bookmark_column = on;
        }
        persist(&cx.global::<Settings>().clone());
        cx.refresh_windows();
    }
    /// 读取「代码折叠」开关（设在设置页；折叠接线刀起由新栈 `EditorBody` 的渲染同步点读取，
    /// 落内核 `set_folding`）。
    ///
    /// 与书签两档同一条纪律：未注册 `Settings` 全局（集成测试 / 极早期）时退到出厂默认。
    pub fn show_folds(cx: &App) -> bool {
        match cx.try_global::<Settings>() {
            Some(settings) => settings.editor.show_folds,
            None => crate::model::Editor::default().show_folds,
        }
    }
    /// 折叠开关：更新 global → 持久化 → 立即重绘所有窗口。
    ///
    /// 即时生效靠 `refresh_windows`：下一帧 `EditorHostPanel::render` 读到新值，与
    /// `shared.show_folds` 比较后重跑 `sync_fold`（install / set_folding(false)）。
    pub fn set_show_folds(on: bool, cx: &mut App) {
        {
            let settings = cx.global_mut::<Settings>();
            settings.editor.show_folds = on;
        }
        persist(&cx.global::<Settings>().clone());
        cx.refresh_windows();
    }
    /// 读取「基于缩进的折叠」开关（设在设置页；新栈由 `EditorBody` 收到后重装折叠口径）。
    ///
    /// 未注册 `Settings` 全局时退到出厂默认（同书签两档）。
    pub fn indent_folding(cx: &App) -> bool {
        match cx.try_global::<Settings>() {
            Some(settings) => settings.editor.indent_folding,
            None => crate::model::Editor::default().indent_folding,
        }
    }
    /// 基于缩进的折叠开关：更新 global → 持久化 → 立即重绘所有窗口。
    ///
    /// 即时生效靠 `refresh_windows`：下一帧 `EditorHostPanel::render` 读到新值，
    /// 重新计算折叠候选。
    pub fn set_indent_folding(on: bool, cx: &mut App) {
        {
            let settings = cx.global_mut::<Settings>();
            settings.editor.indent_folding = on;
        }
        persist(&cx.global::<Settings>().clone());
        cx.refresh_windows();
    }
    /// 读取「折叠箭头显示时机」（`always` / `mouseover` / `never`；`EditorHostPanel::render`
    /// 渲染权威同步点读取 → 与面板缓存比较后同步内核 `set_fold_controls`）。
    ///
    /// 未注册 `Settings` 全局时退到出厂默认（同书签两档），返回静态串避免每帧分配。
    pub fn show_folding_controls(cx: &App) -> &'static str {
        let value = match cx.try_global::<Settings>() {
            Some(settings) => settings.editor.show_folding_controls.as_str(),
            None => return "mouseover",
        };
        match value {
            "always" => "always",
            "never" => "never",
            _ => "mouseover",
        }
    }
    /// 折叠箭头显示时机：更新 global → 持久化 → 立即重绘所有窗口。
    ///
    /// 即时生效靠 `refresh_windows`：下一帧 `EditorHostPanel::render` 读到新值，
    /// 与面板缓存比较后落内核 `set_fold_controls`（值相同不通知，无重绘循环）。
    pub fn set_show_folding_controls(value: &str, cx: &mut App) {
        {
            let settings = cx.global_mut::<Settings>();
            settings.editor.show_folding_controls = value.to_string();
        }
        persist(&cx.global::<Settings>().clone());
        cx.refresh_windows();
    }
    /// 读取自定义开块关键字列表（折叠用；逗号分隔）。未注册全局时退到出厂默认。
    pub fn fold_open_keywords(cx: &App) -> String {
        match cx.try_global::<Settings>() {
            Some(settings) => settings.editor.fold_open_keywords.clone(),
            None => crate::model::Editor::default().fold_open_keywords,
        }
    }
    /// 自定义开块关键字列表：更新 global → 持久化 → 立即重绘所有窗口。
    pub fn set_fold_open_keywords(keywords: String, cx: &mut App) {
        {
            let settings = cx.global_mut::<Settings>();
            settings.editor.fold_open_keywords = keywords;
        }
        persist(&cx.global::<Settings>().clone());
        cx.refresh_windows();
    }
    /// 读取自定义闭块关键字列表（折叠用；逗号分隔）。未注册全局时退到出厂默认。
    pub fn fold_close_keywords(cx: &App) -> String {
        match cx.try_global::<Settings>() {
            Some(settings) => settings.editor.fold_close_keywords.clone(),
            None => crate::model::Editor::default().fold_close_keywords,
        }
    }
    /// 自定义闭块关键字列表：更新 global → 持久化 → 立即重绘所有窗口。
    pub fn set_fold_close_keywords(keywords: String, cx: &mut App) {
        {
            let settings = cx.global_mut::<Settings>();
            settings.editor.fold_close_keywords = keywords;
        }
        persist(&cx.global::<Settings>().clone());
        cx.refresh_windows();
    }
    /// 读取「自动换行」开关（设在设置页；`EditorHostPanel::render` 渲染权威同步点
    /// 读取 → 与面板缓存比较后同步内核 `set_soft_wrap`）。
    /// 未注册 `Settings` 全局（集成测试 / 极早期）时回落到出厂默认，与书签两档同口径。
    pub fn soft_wrap(cx: &App) -> bool {
        match cx.try_global::<Settings>() {
            Some(settings) => settings.editor.soft_wrap,
            None => crate::model::Editor::default().soft_wrap,
        }
    }
    /// 自动换行开关：更新 global → 持久化 → 立即重绘所有窗口。
    ///
    /// 即时生效靠 `refresh_windows`：下一帧 `EditorHostPanel::render` 读到新值，
    /// 与面板缓存比较后同步内核 `set_soft_wrap`（值相同不通知，无重绘循环）。
    pub fn set_soft_wrap(on: bool, cx: &mut App) {
        {
            let settings = cx.global_mut::<Settings>();
            settings.editor.soft_wrap = on;
        }
        persist(&cx.global::<Settings>().clone());
        cx.refresh_windows();
    }
    /// 读取「自动闭合括号」开关（设在设置页；`EditorHostPanel::render` 渲染权威同步点
    /// 读取 → 与面板缓存比较后同步内核 `set_auto_close`）。
    /// 未注册 `Settings` 全局时回落到出厂默认（同 `soft_wrap`）。
    pub fn auto_close(cx: &App) -> bool {
        match cx.try_global::<Settings>() {
            Some(settings) => settings.editor.auto_close,
            None => crate::model::Editor::default().auto_close,
        }
    }
    /// 自动闭合括号开关：更新 global → 持久化 → 立即重绘所有窗口。
    ///
    /// 即时生效靠 `refresh_windows`：下一帧 `EditorHostPanel::render` 读到新值，
    /// 与面板缓存比较后同步内核 `set_auto_close`（值相同不通知，无重绘循环）。
    pub fn set_auto_close(on: bool, cx: &mut App) {
        {
            let settings = cx.global_mut::<Settings>();
            settings.editor.auto_close = on;
        }
        persist(&cx.global::<Settings>().clone());
        cx.refresh_windows();
    }
    /// 读取「智能缩进」开关（设在设置页；`EditorHostPanel::render` 渲染权威同步点
    /// 读取 → 与面板缓存比较后同步内核 `set_smart_indent`）。
    /// 未注册 `Settings` 全局时回落到出厂默认（同 `soft_wrap`）。
    pub fn smart_indent(cx: &App) -> bool {
        match cx.try_global::<Settings>() {
            Some(settings) => settings.editor.smart_indent,
            None => crate::model::Editor::default().smart_indent,
        }
    }
    /// 智能缩进开关：更新 global → 持久化 → 立即重绘所有窗口。
    ///
    /// 即时生效靠 `refresh_windows`：下一帧 `EditorHostPanel::render` 读到新值，
    /// 与面板缓存比较后同步内核 `set_smart_indent`（值相同不通知，无重绘循环）。
    pub fn set_smart_indent(on: bool, cx: &mut App) {
        {
            let settings = cx.global_mut::<Settings>();
            settings.editor.smart_indent = on;
        }
        persist(&cx.global::<Settings>().clone());
        cx.refresh_windows();
    }
    /// 读取「AI 补全」开关（**当前版本置灰**：设置页禁用，值恒为默认关；
    /// 未来放开 registry disabled 后由编辑器 render 同步到 AI 源）。
    pub fn inline_completion(cx: &App) -> bool {
        cx.global::<Settings>().editor.inline_completion
    }
    /// AI 补全开关：仅持久化（置灰期不接内核——内核 inline_completion 槽位
    /// 未挂 AI 源；放开 disabled 后此写入路径复用，无需改设置侧）。
    pub fn set_inline_completion(on: bool, cx: &mut App) {
        {
            let settings = cx.global_mut::<Settings>();
            settings.editor.inline_completion = on;
        }
        persist(&cx.global::<Settings>().clone());
    }
    /// 新文档默认缩进宽度（1–16；仅影响新建文档，已开文档不动）。
    pub fn set_default_tab_size(n: i64, cx: &mut App) {
        {
            let settings = cx.global_mut::<Settings>();
            settings.editor.default_tab_size = n.clamp(1, 16);
        }
        persist(&cx.global::<Settings>().clone());
    }
    /// 新文档默认是否用制表符缩进。
    pub fn set_default_hard_tabs(on: bool, cx: &mut App) {
        {
            let settings = cx.global_mut::<Settings>();
            settings.editor.default_hard_tabs = on;
        }
        persist(&cx.global::<Settings>().clone());
    }
    /// 新文档默认换行（`"LF"` / `"CRLF"`）。
    pub fn set_default_line_ending(v: &str, cx: &mut App) {
        {
            let settings = cx.global_mut::<Settings>();
            settings.editor.default_line_ending = v.to_string();
        }
        persist(&cx.global::<Settings>().clone());
    }
    /// 新文档默认编码（`"UTF-8"` / `"UTF-8-BOM"` / `"GBK"` / `"UTF-16LE"` / `"UTF-16BE"`）。
    pub fn set_default_encoding(v: &str, cx: &mut App) {
        {
            let settings = cx.global_mut::<Settings>();
            settings.editor.default_encoding = v.to_string();
        }
        persist(&cx.global::<Settings>().clone());
    }
    /// 脚本执行超时（毫秒）：宿主在构造 `ScriptRequest` 时读出来随请求进执行线程。
    ///
    /// 执行线程**不读**全局设置（后台线程不该碰 `App`）；所以这里是唯一权威来源，
    /// 每次执行现读，改完下一次执行即用（不需要 `refresh_windows`——不牵渲染）。
    pub fn env_timeout_ms(cx: &App) -> u64 {
        cx.global::<Settings>().editor.env_timeout_ms.max(1) as u64
    }
    /// 脚本执行超时写入（1 秒 – 1 小时；范围校验在 `apply_slot`，这里再夹一次防越界）。
    pub fn set_env_timeout_ms(ms: i64, cx: &mut App) {
        {
            let settings = cx.global_mut::<Settings>();
            settings.editor.env_timeout_ms = ms.clamp(1_000, 3_600_000);
        }
        persist(&cx.global::<Settings>().clone());
    }
    /// 全局默认工具栏布局（编码串；`None` = 没人存过默认）。
    ///
    /// 读点有两处：`materialize` 建面板时当新文档的出生布局、「设为默认」广播时回灌已开视图。
    /// 落盘形态是空串（设置库不带可选形态），对外仍按 `Option` 给：调用方不必自己判空串。
    pub fn editor_toolbar_default(cx: &App) -> Option<String> {
        let code = cx.global::<Settings>().editor.toolbar_default.trim();
        (!code.is_empty()).then(|| code.to_string())
    }
    /// 写入全局默认工具栏布局（`None` = 清除默认，之后「重置」回出厂序）。
    ///
    /// 不校验编码串语法：布局格式归 `rds-editor-model::toolbar`，本 crate 不认它的含义
    /// （同 `default_line_ending` 只存 `"LF"` / `"CRLF"` 的口径——值域由消费方解释，
    /// 解不开时消费方按"保留现状 / 回出厂"处理，而不是在这里复制一份语法）。
    pub fn set_editor_toolbar_default(code: Option<String>, cx: &mut App) {
        {
            let settings = cx.global_mut::<Settings>();
            settings.editor.toolbar_default = code.unwrap_or_default();
        }
        persist(&cx.global::<Settings>().clone());
    }
}
