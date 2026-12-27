//! 设置服务骨架：加载、读取、修改（含主题即时切换）的**唯一读写入口**。
//!
//! - `value_by_key`（读臂）与 `apply_by_key`（写臂）是横切护栏：分发到各域
//!   `service/<域>.rs` 的 `apply_slot`（写），各域读写访问器（set_*/getter）在
//!   对应域文件的 `impl SettingsService` 块里。
//! - 新增一个域 = `service/<域>.rs` 提供 `apply_slot` + 访问器，再在骨架
//!   `apply_by_key` 的分发 match 里补一组 arm（登记点）。

use gpui_kit::App;
use gpui_kit::component::ThemeMode;

use crate::model::{AppearanceMode, Settings};
use crate::persistence::{load_settings, publish_connection_defaults};
use crate::registry::{SettingValue, Slot};

mod appearance;
mod connection;
mod editor;
mod insight;
mod layout;
mod logging;
mod navigator;
mod notifications;
mod projects;
mod resources;
mod result_panel;
mod scratchpad;
mod sql_analysis;
mod sql_format;
mod startup;

// 副作用出口 sink 的 re-export：lib.rs 据此保持 `settings::install_*` 公共路径不变。
pub use insight::install_insight_max_temp_size_sink;
pub use insight::install_insight_memory_limit_sink;
pub use insight::install_insight_statement_timeout_sink;
pub use logging::install_log_level_sink;
pub use sql_analysis::install_sql_analysis_sink;
// SQL 格式化设置页的实时预览出口（格式化计算由装配层注入，本 crate 不依赖 engine）。
pub use sql_format::install_sql_format_preview;
pub(crate) use sql_format::sql_format_preview;
// 主题方案（包）变更出口：装配层接“重装主题 + 产品 token”。
pub use appearance::install_theme_pack_sink;

/// 主题模式的文本形态（落盘值，与 `registry` 的枚举选项同源）。
pub(crate) fn theme_mode_text(mode: AppearanceMode) -> String {
    serde_json::to_value(mode)
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_default()
}

/// 文本 → 主题模式；未知文本返回 `None`（**不猜**，由调用方拒绝并提示）。
pub(crate) fn theme_mode_from_text(text: &str) -> Option<AppearanceMode> {
    serde_json::from_value(serde_json::Value::String(text.to_string())).ok()
}

/// 显式模式 → `ThemeMode`；`System` 返回 `None`（由调用方走系统外观解析，不静默落到一侧）。
pub(crate) fn explicit_theme_mode(mode: AppearanceMode) -> Option<ThemeMode> {
    match mode {
        AppearanceMode::Light => Some(ThemeMode::Light),
        AppearanceMode::Dark => Some(ThemeMode::Dark),
        AppearanceMode::System => None,
    }
}

/// 按 key 读当前值（页面渲染、「非默认值」判定与契约测试共用）。
///
/// 返回 `None`：key 未登记，或该项是复合值（标量类型表达不了）。
pub fn value_by_key(settings: &Settings, key: &str) -> Option<SettingValue> {
    let slot = crate::registry::slot_for(key)?;
    Some(match slot {
        Slot::AppearanceThemeMode => {
            SettingValue::Text(theme_mode_text(settings.appearance.theme_mode))
        }
        Slot::AppearanceFontSize => SettingValue::Number(settings.appearance.font_size as f64),
        Slot::AppearanceLocale => SettingValue::Text(settings.appearance.locale.clone()),
        Slot::AppearanceTabBarMaxWidth => {
            SettingValue::Number(settings.appearance.tab_bar_max_width as f64)
        }
        Slot::AppearanceTabBarVariant => {
            SettingValue::Text(settings.appearance.tab_bar_variant.clone())
        }
        Slot::AppearanceThemePack => SettingValue::Text(settings.appearance.theme_pack.clone()),
        Slot::AppearanceWindowMaterial => {
            SettingValue::Text(settings.appearance.window_material.clone())
        }
        Slot::EditorShowLineNumbers => SettingValue::Bool(settings.editor.show_line_numbers),
        Slot::EditorBookmarkHoverNote => SettingValue::Bool(settings.editor.bookmark_hover_note),
        Slot::EditorBookmarkColumn => SettingValue::Bool(settings.editor.bookmark_column),
        Slot::EditorShowFolds => SettingValue::Bool(settings.editor.show_folds),
        Slot::EditorIndentFolds => SettingValue::Bool(settings.editor.indent_folding),
        Slot::EditorShowFoldingControls => {
            SettingValue::Text(settings.editor.show_folding_controls.clone())
        }
        Slot::EditorFoldOpenKeywords => {
            SettingValue::Text(settings.editor.fold_open_keywords.clone())
        }
        Slot::EditorFoldCloseKeywords => {
            SettingValue::Text(settings.editor.fold_close_keywords.clone())
        }
        Slot::EditorSoftWrap => SettingValue::Bool(settings.editor.soft_wrap),
        Slot::EditorAutoClose => SettingValue::Bool(settings.editor.auto_close),
        Slot::EditorSmartIndent => SettingValue::Bool(settings.editor.smart_indent),
        Slot::EditorInlineCompletion => SettingValue::Bool(settings.editor.inline_completion),
        Slot::EditorDefaultTabSize => SettingValue::Number(settings.editor.default_tab_size as f64),
        Slot::EditorEnvTimeoutMs => SettingValue::Number(settings.editor.env_timeout_ms as f64),
        Slot::EditorDefaultHardTabs => SettingValue::Bool(settings.editor.default_hard_tabs),
        Slot::EditorDefaultLineEnding => {
            SettingValue::Text(settings.editor.default_line_ending.clone())
        }
        Slot::EditorDefaultEncoding => SettingValue::Text(settings.editor.default_encoding.clone()),
        // 空串 = 没有默认（与 `apply_slot` 的空串写入同一口径）
        Slot::EditorToolbarDefault => SettingValue::Text(settings.editor.toolbar_default.clone()),
        Slot::NavigatorSourceShortCode => SettingValue::Bool(settings.navigator.source_short_code),
        Slot::NavigatorShowTags => SettingValue::Bool(settings.navigator.show_tags),
        Slot::NavigatorShowScope => SettingValue::Bool(settings.navigator.show_scope),
        Slot::NavigatorShowNameTypeShort => {
            SettingValue::Bool(settings.navigator.show_name_type_short)
        }
        Slot::NavigatorRowEstimate => SettingValue::Bool(settings.navigator.row_estimate),
        Slot::NavigatorShowInlineStats => SettingValue::Bool(settings.navigator.show_inline_stats),
        Slot::NavigatorShowInlineComment => {
            SettingValue::Bool(settings.navigator.show_inline_comment)
        }
        Slot::NavigatorShowInlineSize => SettingValue::Bool(settings.navigator.show_inline_size),
        // 复合值（facet 筛选）没有标量形态：它的读写走导航面板自己的入口。
        Slot::NavigatorFilters => return None,
        // 复合值（已保存视图）：同上。
        Slot::NavigatorSavedViews => return None,
        // 复合值（可见库白名单，S3-①）：读写走 SettingsService。
        Slot::NavigatorVisibleDatabases => return None,
        // 复合值（全局对象名 mask，B-1）：读写走对象名过滤器对话框。
        Slot::NavigatorGlobalMask => return None,
        Slot::NavigatorShowChips => SettingValue::Bool(settings.navigator.show_chips),
        Slot::NavigatorShowSearch => SettingValue::Bool(settings.navigator.show_search),
        Slot::NavigatorAutoConnectStartup => {
            SettingValue::Bool(settings.navigator.auto_connect_on_startup)
        }
        Slot::NavigatorObjectDoubleClick => {
            SettingValue::Text(settings.navigator.object_double_click.clone())
        }
        Slot::NavigatorDefaultEditorPage => {
            SettingValue::Text(settings.navigator.default_editor_page.clone())
        }
        Slot::ResourcesKeepVersions => {
            SettingValue::Number(settings.resources.keep_versions as f64)
        }
        Slot::ResourcesDefaultSort => SettingValue::Text(settings.resources.default_sort.clone()),
        // 复合值（折叠状态）：读写走资产库面板自己的入口。
        Slot::ResourcesCollapsedGroups => return None,
        // 复合值（默认分组）：同上（入口在分组头右键）。
        Slot::ResourcesDefaultGroup => return None,
        Slot::ConnectTimeoutMs => {
            SettingValue::Number(settings.connection_defaults.connect_timeout_ms as f64)
        }
        Slot::LanDisableTls => SettingValue::Bool(settings.connection_defaults.lan_disable_tls),
        Slot::ProjectSortMode => SettingValue::Text(settings.projects.sort_mode.clone()),
        // 内部记忆（上次新建用的父目录）：空串表示「没记过」。
        Slot::ProjectLastCreateLocation => {
            SettingValue::Text(settings.projects.last_create_location.clone())
        }
        Slot::LogMinLevel => SettingValue::Text(settings.logging.min_level.as_str().to_string()),
        Slot::StartupDefaultLeftPanel => {
            SettingValue::Text(settings.startup.default_left_panel.clone())
        }
        Slot::StartupRestoreLastWorkspace => {
            SettingValue::Bool(settings.startup.restore_last_workspace)
        }
        // 复合值（工具栏按钮布局）：读写走草稿箱 ⋯ 菜单自己的入口。
        Slot::ScratchpadToolbar => return None,
        // 编码串（新口径）：空串 = 未定制。
        Slot::ScratchpadToolbarLayout => {
            SettingValue::Text(settings.scratchpad.toolbar_layout.clone())
        }
        Slot::InsightMemoryLimitMb => SettingValue::Number(settings.insight.memory_limit_mb as f64),
        Slot::InsightFullScanConfirm => SettingValue::Bool(settings.insight.full_scan_confirm),
        Slot::InsightWorkSetLimit => SettingValue::Number(settings.insight.work_set_limit as f64),
        Slot::InsightStatusUsage => SettingValue::Bool(settings.insight.status_usage),
        Slot::InsightStatementTimeoutMs => {
            SettingValue::Number(settings.insight.statement_timeout_ms as f64)
        }
        Slot::InsightMaxTempSizeGb => {
            SettingValue::Number(settings.insight.max_temp_size_gb as f64)
        }
        Slot::InsightFetchBudgetMb => SettingValue::Number(settings.insight.fetch_budget_mb as f64),
        Slot::InsightAutoFullMaxRows => {
            SettingValue::Number(settings.insight.auto_full_max_rows as f64)
        }
        Slot::InsightAutoSampleRows => {
            SettingValue::Number(settings.insight.auto_sample_rows as f64)
        }
        Slot::SqlAnalysisSemanticDiagnostics => {
            SettingValue::Bool(settings.sql_analysis.semantic_diagnostics)
        }
        Slot::SqlAnalysisPredicatePushdown => {
            SettingValue::Bool(settings.sql_analysis.predicate_pushdown)
        }
        Slot::SqlAnalysisHoverScope => SettingValue::Bool(settings.sql_analysis.hover_scope),
        Slot::SqlFormatKeywordCase => SettingValue::Text(settings.sql_format.keyword_case.clone()),
        Slot::SqlFormatIndentChar => SettingValue::Text(settings.sql_format.indent_char.clone()),
        Slot::SqlFormatIndentWidth => SettingValue::Number(settings.sql_format.indent_width as f64),
        Slot::SqlFormatCommaStyle => SettingValue::Text(settings.sql_format.comma_style.clone()),
        Slot::SqlFormatBlankLines => {
            SettingValue::Number(settings.sql_format.blank_lines_between as f64)
        }
        Slot::SqlFormatOnSave => SettingValue::Bool(settings.sql_format.format_on_save),
        Slot::SqlFormatLineWidth => SettingValue::Number(settings.sql_format.line_width as f64),
        Slot::SqlFormatClauseStyle => SettingValue::Text(settings.sql_format.clause_style.clone()),
        Slot::SqlFormatNewLineKind => SettingValue::Text(settings.sql_format.new_line_kind.clone()),
        Slot::SqlFormatIgnoreNodeText => {
            SettingValue::Text(settings.sql_format.ignore_node_comment_text.clone())
        }
        Slot::SqlFormatIgnoreFileText => {
            SettingValue::Text(settings.sql_format.ignore_file_comment_text.clone())
        }
        Slot::SqlFormatNormalizeOperators => {
            SettingValue::Bool(settings.sql_format.normalize_operators)
        }
        Slot::ResultPanelFactStorage => {
            SettingValue::Text(settings.result_panel.fact_storage.as_str().to_string())
        }
        Slot::ResultPanelColumnHeaderExtra => SettingValue::Text(
            settings
                .result_panel
                .column_header_extra
                .as_str()
                .to_string(),
        ),
        Slot::ResultPanelShowTypeBadge => SettingValue::Bool(settings.result_panel.show_type_badge),
        Slot::ResultPanelLoopSelection => SettingValue::Bool(settings.result_panel.loop_selection),
        Slot::ResultPanelSelectOnModifierClick => {
            SettingValue::Bool(settings.result_panel.select_on_modifier_click)
        }
        Slot::ResultPanelPersistColumnWidths => {
            SettingValue::Bool(settings.result_panel.persist_column_widths)
        }
        // 【视觉自研】网格斑马线 / 密度档
        Slot::ResultPanelGridZebra => SettingValue::Bool(settings.result_panel.grid_zebra),
        Slot::ResultPanelGridRules => SettingValue::Bool(settings.result_panel.grid_rules),
        Slot::ResultPanelGridDensity => {
            SettingValue::Text(settings.result_panel.grid_density.as_str().to_string())
        }
        // 【抽取统计】状态栏三项选中计数（DBeaver `resultset.show.selected.*`，出厂全关）
        Slot::ResultPanelSelectionStatRows => {
            SettingValue::Bool(settings.result_panel.selection_stat_rows)
        }
        Slot::ResultPanelSelectionStatColumns => {
            SettingValue::Bool(settings.result_panel.selection_stat_columns)
        }
        Slot::ResultPanelSelectionStatCells => {
            SettingValue::Bool(settings.result_panel.selection_stat_cells)
        }
        // 【筛选条显隐】DBeaver `resultset.show.filterPanel`（出厂开）
        Slot::ResultPanelShowFilterPanel => {
            SettingValue::Bool(settings.result_panel.show_filter_panel)
        }
        Slot::ResultPanelAllowEngineFeatures => {
            SettingValue::Bool(settings.result_panel.allow_engine_features)
        }
        // 【R5】结果集右栏宽度（px）
        Slot::ResultPanelSidebarWidth => {
            SettingValue::Number(settings.result_panel.sidebar_width as f64)
        }
        // 【结果区高度持久化】rem 数值
        Slot::ResultPanelHeight => SettingValue::Number(settings.result_panel.height_rem as f64),
        // 【R6】一段行数（对齐 DBeaver `resultSetSize` / `RESULT_SET_MAX_ROWS`）
        Slot::ResultPanelSegmentRows => {
            SettingValue::Number(settings.result_panel.segment_rows as f64)
        }
        // 【取数口径】直接获取所有结果集（默认关）
        Slot::ResultPanelFetchAll => SettingValue::Bool(settings.result_panel.fetch_all),
        // 【取全部确认】问 / 不问（默认问；浮层「不再询问」写它）
        Slot::ResultPanelConfirmFetchAll => {
            SettingValue::Bool(settings.result_panel.confirm_fetch_all)
        }
        // 【工具条配置】隐藏命令 id 列表（逗号分隔自由文本）
        Slot::ResultPanelHiddenStatusCommands => {
            SettingValue::Text(settings.result_panel.hidden_status_commands.clone())
        }
        // 【计算页持久化】启用统计项 id 列表（逗号分隔自由文本）
        Slot::ResultPanelStatsItems => {
            SettingValue::Text(settings.result_panel.stats_items.clone())
        }
        // 【分组页持久化】排序口径 id（`none` / `value` / `countdesc`）
        Slot::ResultPanelGroupSort => SettingValue::Text(settings.result_panel.group_sort.clone()),
        // 【分组页持久化】「仅重复」开关
        Slot::ResultPanelGroupDuplicatesOnly => {
            SettingValue::Bool(settings.result_panel.group_duplicates_only)
        }
        // 【右栏页签持久化】启用页 id 列表
        Slot::ResultPanelOpenTabs => SettingValue::Text(settings.result_panel.open_tabs.clone()),
        // 【类型样式】13 项枚举：落盘值 → 设置页显示
        Slot::ResultPanelNumberFormat => {
            SettingValue::Text(settings.result_panel.number_format.as_str().to_string())
        }
        Slot::ResultPanelNullPlaceholder => {
            SettingValue::Text(settings.result_panel.null_placeholder.as_str().to_string())
        }
        Slot::ResultPanelBoolDisplay => {
            SettingValue::Text(settings.result_panel.bool_display.as_str().to_string())
        }
        Slot::ResultPanelAlignNumeric => {
            SettingValue::Text(settings.result_panel.align_numeric.as_str().to_string())
        }
        Slot::ResultPanelAlignText => {
            SettingValue::Text(settings.result_panel.align_text.as_str().to_string())
        }
        Slot::ResultPanelAlignTemporal => {
            SettingValue::Text(settings.result_panel.align_temporal.as_str().to_string())
        }
        Slot::ResultPanelAlignBool => {
            SettingValue::Text(settings.result_panel.align_bool.as_str().to_string())
        }
        Slot::ResultPanelAlignBlob => {
            SettingValue::Text(settings.result_panel.align_blob.as_str().to_string())
        }
        Slot::ResultPanelColorNumeric => {
            SettingValue::Text(settings.result_panel.color_numeric.as_str().to_string())
        }
        Slot::ResultPanelColorText => {
            SettingValue::Text(settings.result_panel.color_text.as_str().to_string())
        }
        Slot::ResultPanelColorTemporal => {
            SettingValue::Text(settings.result_panel.color_temporal.as_str().to_string())
        }
        Slot::ResultPanelColorBool => {
            SettingValue::Text(settings.result_panel.color_bool.as_str().to_string())
        }
        Slot::ResultPanelColorBlob => {
            SettingValue::Text(settings.result_panel.color_blob.as_str().to_string())
        }
        Slot::ResultPanelBgNumeric => {
            SettingValue::Text(settings.result_panel.bg_numeric.as_str().to_string())
        }
        Slot::ResultPanelBgText => {
            SettingValue::Text(settings.result_panel.bg_text.as_str().to_string())
        }
        Slot::ResultPanelBgTemporal => {
            SettingValue::Text(settings.result_panel.bg_temporal.as_str().to_string())
        }
        Slot::ResultPanelBgBool => {
            SettingValue::Text(settings.result_panel.bg_bool.as_str().to_string())
        }
        Slot::ResultPanelBgBlob => {
            SettingValue::Text(settings.result_panel.bg_blob.as_str().to_string())
        }
        Slot::ResultPanelFontNumeric => {
            SettingValue::Text(settings.result_panel.font_numeric.as_str().to_string())
        }
        Slot::ResultPanelFontText => {
            SettingValue::Text(settings.result_panel.font_text.as_str().to_string())
        }
        Slot::ResultPanelFontTemporal => {
            SettingValue::Text(settings.result_panel.font_temporal.as_str().to_string())
        }
        Slot::ResultPanelFontBool => {
            SettingValue::Text(settings.result_panel.font_bool.as_str().to_string())
        }
        Slot::ResultPanelFontBlob => {
            SettingValue::Text(settings.result_panel.font_blob.as_str().to_string())
        }
        Slot::LayoutLocked => SettingValue::Bool(settings.layout.locked),
        Slot::LayoutDashboardEnabled => SettingValue::Bool(settings.layout.dashboard_enabled),
        Slot::LayoutLeftSidebarWidth => {
            SettingValue::Number(settings.layout.left_sidebar_width as f64)
        }
        Slot::LayoutRightSidebarWidth => {
            SettingValue::Number(settings.layout.right_sidebar_width as f64)
        }
        Slot::NotificationSuccessAutohideSecs => {
            SettingValue::Number(settings.notifications.success_autohide_secs as f64)
        }
        Slot::NotificationInfoAutohideSecs => {
            SettingValue::Number(settings.notifications.info_autohide_secs as f64)
        }
        Slot::NotificationWarningAutohideSecs => {
            SettingValue::Number(settings.notifications.warning_autohide_secs as f64)
        }
        Slot::NotificationErrorAutohideSecs => {
            SettingValue::Number(settings.notifications.error_autohide_secs as f64)
        }
        Slot::NotificationMergeWindowSecs => {
            SettingValue::Number(settings.notifications.merge_window_secs as f64)
        }
        Slot::NotificationErrorToSystem => {
            SettingValue::Bool(settings.notifications.error_to_system)
        }
        Slot::NotificationWarningToSystem => {
            SettingValue::Bool(settings.notifications.warning_to_system)
        }
        Slot::NotificationSuccessToSystem => {
            SettingValue::Bool(settings.notifications.success_to_system)
        }
        Slot::NotificationInfoToSystem => SettingValue::Bool(settings.notifications.info_to_system),
        Slot::NotificationSilentInApp => SettingValue::Bool(settings.notifications.silent_in_app),
        Slot::NotificationSilentSystem => SettingValue::Bool(settings.notifications.silent_system),
    })
}

/// 设置服务：加载、读取、修改（含主题即时切换）。
pub struct SettingsService;

impl SettingsService {
    /// 启动时调用：加载磁盘配置并注册为 global。
    pub fn init(cx: &mut App) {
        if !cx.has_global::<Settings>() {
            let settings = load_settings();
            publish_connection_defaults(&settings.connection_defaults);
            cx.set_global(settings);
        }
    }

    /// 读取当前设置。
    pub fn get(cx: &App) -> Settings {
        cx.global::<Settings>().clone()
    }

    /// 当前设置快照（与 [`Self::get`] 等价；供测试 / 异步路径取一份当前值落盘）。
    pub fn snapshot(cx: &App) -> Settings {
        cx.global::<Settings>().clone()
    }

    /// 按 key 写值（**唯一写入路径**）：改 global → 落盘 → 按生效方式通知。
    ///
    /// 分发靠 `registry::{slot_for, slot_kind}`（形态不符由契约测试提前拦住）。
    /// 各域写入逻辑在 `service/<域>.rs` 的 `apply_slot`；返回 `false` 表示拒绝
    /// （key 未登记 / 值形态不符 / 复合值 / 文本无法解析）——调用方（页面）据此提示，
    /// **不静默吞掉**。
    pub fn apply_by_key(
        key: &str,
        value: SettingValue,
        window: Option<&mut gpui_kit::Window>,
        cx: &mut App,
    ) -> bool {
        let Some(slot) = crate::registry::slot_for(key) else {
            return false;
        };
        match slot {
            Slot::AppearanceThemeMode
            | Slot::AppearanceFontSize
            | Slot::AppearanceLocale
            | Slot::AppearanceTabBarMaxWidth
            | Slot::AppearanceTabBarVariant
            | Slot::AppearanceThemePack => appearance::apply_slot(slot, value, window, cx),
            Slot::AppearanceWindowMaterial => appearance::apply_slot(slot, value, window, cx),
            Slot::EditorShowLineNumbers
            | Slot::EditorBookmarkHoverNote
            | Slot::EditorBookmarkColumn
            | Slot::EditorShowFolds
            | Slot::EditorIndentFolds
            | Slot::EditorShowFoldingControls
            | Slot::EditorFoldOpenKeywords
            | Slot::EditorFoldCloseKeywords
            | Slot::EditorSoftWrap
            | Slot::EditorAutoClose
            | Slot::EditorSmartIndent
            | Slot::EditorInlineCompletion
            | Slot::EditorDefaultTabSize
            | Slot::EditorDefaultHardTabs
            | Slot::EditorDefaultLineEnding
            | Slot::EditorDefaultEncoding
            | Slot::EditorToolbarDefault
            | Slot::EditorEnvTimeoutMs => editor::apply_slot(slot, value, window, cx),
            Slot::NavigatorSourceShortCode
            | Slot::NavigatorShowTags
            | Slot::NavigatorShowScope
            | Slot::NavigatorShowNameTypeShort
            | Slot::NavigatorRowEstimate
            | Slot::NavigatorShowInlineStats
            | Slot::NavigatorShowInlineComment
            | Slot::NavigatorShowInlineSize
            | Slot::NavigatorShowChips
            | Slot::NavigatorShowSearch
            | Slot::NavigatorAutoConnectStartup
            | Slot::NavigatorObjectDoubleClick
            | Slot::NavigatorDefaultEditorPage
            | Slot::NavigatorFilters
            | Slot::NavigatorSavedViews
            | Slot::NavigatorVisibleDatabases
            | Slot::NavigatorGlobalMask => navigator::apply_slot(slot, value, window, cx),
            Slot::ResourcesCollapsedGroups
            | Slot::ResourcesDefaultGroup
            | Slot::ResourcesKeepVersions
            | Slot::ResourcesDefaultSort => resources::apply_slot(slot, value, window, cx),
            Slot::ConnectTimeoutMs | Slot::LanDisableTls => {
                connection::apply_slot(slot, value, window, cx)
            }
            Slot::ProjectSortMode | Slot::ProjectLastCreateLocation => {
                projects::apply_slot(slot, value, window, cx)
            }
            Slot::LogMinLevel => logging::apply_slot(slot, value, window, cx),
            Slot::StartupDefaultLeftPanel | Slot::StartupRestoreLastWorkspace => {
                startup::apply_slot(slot, value, window, cx)
            }
            Slot::ScratchpadToolbar | Slot::ScratchpadToolbarLayout => {
                scratchpad::apply_slot(slot, value, window, cx)
            }
            Slot::InsightMemoryLimitMb
            | Slot::InsightFullScanConfirm
            | Slot::InsightWorkSetLimit
            | Slot::InsightStatusUsage
            | Slot::InsightStatementTimeoutMs
            | Slot::InsightMaxTempSizeGb
            | Slot::InsightFetchBudgetMb
            | Slot::InsightAutoFullMaxRows
            | Slot::InsightAutoSampleRows => insight::apply_slot(slot, value, window, cx),
            Slot::SqlAnalysisSemanticDiagnostics
            | Slot::SqlAnalysisPredicatePushdown
            | Slot::SqlAnalysisHoverScope => sql_analysis::apply_slot(slot, value, window, cx),
            Slot::SqlFormatKeywordCase
            | Slot::SqlFormatIndentChar
            | Slot::SqlFormatIndentWidth
            | Slot::SqlFormatCommaStyle
            | Slot::SqlFormatBlankLines
            | Slot::SqlFormatOnSave
            | Slot::SqlFormatLineWidth
            | Slot::SqlFormatClauseStyle
            | Slot::SqlFormatNewLineKind
            | Slot::SqlFormatIgnoreNodeText
            | Slot::SqlFormatIgnoreFileText
            | Slot::SqlFormatNormalizeOperators => sql_format::apply_slot(slot, value, window, cx),
            Slot::ResultPanelFactStorage
            | Slot::ResultPanelColumnHeaderExtra
            | Slot::ResultPanelShowTypeBadge
            | Slot::ResultPanelLoopSelection
            | Slot::ResultPanelSelectOnModifierClick
            | Slot::ResultPanelSidebarWidth
            | Slot::ResultPanelHeight
            | Slot::ResultPanelSegmentRows
            | Slot::ResultPanelFetchAll
            | Slot::ResultPanelHiddenStatusCommands
            | Slot::ResultPanelStatsItems
            | Slot::ResultPanelGroupSort
            | Slot::ResultPanelGroupDuplicatesOnly
            | Slot::ResultPanelOpenTabs
            | Slot::ResultPanelPersistColumnWidths
            | Slot::ResultPanelGridZebra
            | Slot::ResultPanelGridRules
            | Slot::ResultPanelGridDensity
            | Slot::ResultPanelSelectionStatRows
            | Slot::ResultPanelSelectionStatColumns
            | Slot::ResultPanelSelectionStatCells
            | Slot::ResultPanelNumberFormat
            | Slot::ResultPanelNullPlaceholder
            | Slot::ResultPanelBoolDisplay
            | Slot::ResultPanelAlignNumeric
            | Slot::ResultPanelAlignText
            | Slot::ResultPanelAlignTemporal
            | Slot::ResultPanelAlignBool
            | Slot::ResultPanelAlignBlob
            | Slot::ResultPanelColorNumeric
            | Slot::ResultPanelColorText
            | Slot::ResultPanelColorTemporal
            | Slot::ResultPanelColorBool
            | Slot::ResultPanelColorBlob
            | Slot::ResultPanelBgNumeric
            | Slot::ResultPanelBgText
            | Slot::ResultPanelBgTemporal
            | Slot::ResultPanelBgBool
            | Slot::ResultPanelBgBlob
            | Slot::ResultPanelFontNumeric
            | Slot::ResultPanelFontText
            | Slot::ResultPanelFontTemporal
            | Slot::ResultPanelFontBool
            | Slot::ResultPanelFontBlob
            | Slot::ResultPanelShowFilterPanel
            | Slot::ResultPanelAllowEngineFeatures
            | Slot::ResultPanelConfirmFetchAll => result_panel::apply_slot(slot, value, window, cx),
            Slot::LayoutLocked
            | Slot::LayoutDashboardEnabled
            | Slot::LayoutLeftSidebarWidth
            | Slot::LayoutRightSidebarWidth => layout::apply_slot(slot, value, window, cx),
            Slot::NotificationSuccessAutohideSecs
            | Slot::NotificationInfoAutohideSecs
            | Slot::NotificationWarningAutohideSecs
            | Slot::NotificationErrorAutohideSecs
            | Slot::NotificationMergeWindowSecs
            | Slot::NotificationErrorToSystem
            | Slot::NotificationWarningToSystem
            | Slot::NotificationSuccessToSystem
            | Slot::NotificationInfoToSystem
            | Slot::NotificationSilentInApp
            | Slot::NotificationSilentSystem => notifications::apply_slot(slot, value, window, cx),
        }
    }
}
