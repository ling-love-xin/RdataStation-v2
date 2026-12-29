//! 工作台 UI 布局契约测试。
//!
//! 目的：把关键布局不变式固化成测试，防止后续改动**静默破坏**尺寸约束
//! （参考 navop 的布局契约测试实践）。
//!
//! 覆盖四类契约：
//! 1. **尺寸常量契约**：`ui.rs` 倍率与设计文档数值一致；
//! 2. **源码契约**：视图层不出现裸 `px(N.)` 与裸色值构造；
//! 3. **状态机契约**：边栏「完全隐藏 / 恢复」不丢失隐藏前模式；
//! 4. **主题词汇契约**：编辑器高亮图例里的每个 token 名都在主题资产里有对应项
//!    （内核按**名字**解析颜色，查不到就静默跳过该 token）。
//!
//! 数值来源：`docs/architecture/ui/ui-design-spec.md` §2.1。

use rds_workbench::SidebarMode;
use rds_workbench::view::toggle_hidden_mode;

/// 契约 5：LSP 状态指示的图标 / 文案映射（状态栏 LSP 管理器）。
///
/// 状态优先级固定：就绪 > 启动中 > 拦住（停止 / 启动失败 / 断开）> 未启用。
///
/// 本版真机恒落「未启用」（M7 F-5 口径 ①，矩阵 §7.7）：没有语言服务驱动。前四档仍被
/// 断言覆盖，是因为它们定义了"将来接上驱动后"的文案口径——这块判据先冻结，重建时不用重写。
#[test]
fn lsp_status_chip_reflects_port_state() {
    use gpui_kit::assets::IconName as Catalog;
    use rds_workbench::view::LspBlock;
    use rds_workbench::view::lsp_status_chip;

    // 就绪：server 图标 + 「就绪」
    let (icon, text) = lsp_status_chip(true, true, None);
    assert_eq!(icon, Catalog::Server);
    assert!(text.contains("就绪"), "文案：{text}");

    // 启动中：握手未完成
    let (icon, text) = lsp_status_chip(true, false, None);
    assert_eq!(icon, Catalog::ServerCog);
    assert!(text.contains("启动中"), "文案：{text}");

    // 手动停止 / 未启动：off（未拦住也当未启动）
    assert_eq!(
        lsp_status_chip(false, false, Some(&LspBlock::Manual)).0,
        Catalog::ServerOff
    );
    assert_eq!(lsp_status_chip(false, false, None).0, Catalog::ServerOff);

    // 本版未启用：off + 如实口径（真机当前唯一会落到的一档）
    let (icon, text) = lsp_status_chip(false, false, Some(&LspBlock::NotAvailable));
    assert_eq!(icon, Catalog::ServerOff);
    assert!(text.contains("本版未启用"), "文案：{text}");

    // 启动失败：off + 原因
    let (icon, text) = lsp_status_chip(
        false,
        false,
        Some(&LspBlock::StartFailed("没有 Python".into())),
    );
    assert_eq!(icon, Catalog::ServerOff);
    assert!(text.contains("没有 Python"), "文案：{text}");

    // 崩溃：crash 图标 + 原因
    let (icon, text) = lsp_status_chip(false, false, Some(&LspBlock::Crashed("对端已关".into())));
    assert_eq!(icon, Catalog::ServerCrash);
    assert!(text.contains("对端已关"), "文案：{text}");
}

/// 契约 1：结构尺寸倍率 × 16 必须等于设计值。
#[test]
fn ui_size_constants_match_design() {
    use rds_workbench::ui::*;

    let cases: &[(f32, f32, &str)] = &[
        (TITLE_BAR_HEIGHT, 44.0, "标题栏高度"),
        (ACTIVITY_BAR_WIDTH, 48.0, "活动栏宽度"),
        (ACTIVITY_ICON_SIZE, 28.0, "活动栏图标"),
        (ACTIVITY_ITEM_WIDTH, 44.0, "活动栏单项宽"),
        (ACTIVITY_ITEM_HEIGHT, 40.0, "活动栏单项高"),
        (LEFT_DOCK_WIDTH, 320.0, "左侧边栏起步宽"),
        (LEFT_DOCK_MIN, 256.0, "左侧边栏最小宽"),
        (LEFT_DOCK_MAX, 512.0, "左侧边栏最大宽"),
        (RIGHT_DOCK_WIDTH, 352.0, "右侧边栏起步宽"),
        (RIGHT_DOCK_MIN, 256.0, "右侧边栏最小宽"),
        (RIGHT_DOCK_MAX, 608.0, "右侧边栏最大宽"),
        (TITLE_LOGO_SIZE, 20.0, "标题栏图标"),
        (TITLE_SLOT_HEIGHT, 28.0, "挖空项目槽高"),
        (TITLE_SLOT_PADDING_X, 14.0, "挖空项目槽内距"),
        (QUICK_OPEN_ENTRY_WIDTH, 320.0, "Quick Open 入口宽"),
        (QUICK_OPEN_ENTRY_HEIGHT, 28.0, "Quick Open 入口高"),
        (QUICK_OPEN_PANEL_WIDTH, 560.0, "Quick Open 弹层宽"),
        (QUICK_OPEN_LIST_MAX_HEIGHT, 340.0, "Quick Open 结果区最大高"),
        (QUICK_OPEN_GROUP_HEADER_HEIGHT, 18.0, "Quick Open 分组头高"),
        (QUICK_OPEN_HINT_HEIGHT, 24.0, "Quick Open 提示行高"),
        (
            QUICK_OPEN_ROW_HEIGHT_FULLTEXT,
            44.0,
            "Quick Open 内容档行高",
        ),
        (ROW_HEIGHT, 24.0, "列表/树行高"),
        (
            ROW_HEIGHT_COMPACT,
            22.0,
            "紧凑行高（草稿箱分组头 / 引用 / 回收站）",
        ),
        (SCRATCHPAD_ROW_CHIPS, 26.0, "草稿箱内联新建行的模板 chip 块"),
        (TREE_INDENT, 14.0, "树缩进步长"),
        (NAV_NAME_MIN_W, 80.0, "导航行名称槽最小宽"),
        (NAV_NAME_MAX_W, 384.0, "导航行名称槽最大宽"),
        (NAV_TREE_CANVAS_W, 288.0, "导航树横向画布宽下界"),
        (PANEL_HEADER_HEIGHT, 36.0, "面板头高度"),
        (CONTROL_HEIGHT_MD, 32.0, "标准控件高"),
        (CONTROL_HEIGHT_SM, 26.0, "小控件高"),
        (
            ROW_ACTION_SIZE,
            20.0,
            "行内动作按钮最小命中区（ui-constraints §8.3）",
        ),
        (ICON_SIZE_XS, 12.0, "内联图标"),
        (ICON_SIZE_SM, 14.0, "小图标"),
        (ICON_SIZE_MD, 16.0, "标准图标"),
        // 设置页（应用级）——数值来源：settings-prototype-design §7
        (SETTINGS_PAGE_WIDTH, 980.0, "设置页弹层宽"),
        (SETTINGS_PAGE_HEIGHT, 560.0, "设置页弹层高"),
        (SETTINGS_NAV_WIDTH, 200.0, "设置页分节导航宽"),
        (SETTINGS_LABEL_WIDTH, 240.0, "设置页行标签列宽"),
        (SETTINGS_ROW_MIN_HEIGHT, 40.0, "设置页行最小高"),
        (SETTINGS_SECTION_HEAD_HEIGHT, 28.0, "设置页节标题行高"),
        (SETTINGS_CARD_RADIUS, 6.0, "设置页分组卡圆角"),
        (SETTINGS_CARD_PADDING, 12.0, "设置页分组卡内边距"),
        // 状态栏 LSP 管理器浮层
        (STATUS_LSP_MANAGER_WIDTH, 240.0, "LSP 管理器浮层宽"),
    ];

    for (ratio, expected_px, label) in cases {
        assert_eq!(
            ratio * BASE_FONT_SIZE,
            *expected_px,
            "{label} 常量 {ratio}rem 偏离设计值 {expected_px}px（见 ui-design-spec §2.1）"
        );
    }
}

/// 契约 2a：视图层不得出现裸尺寸字面量。
///
/// 尺寸：结构尺寸走 `ui.rs` 常量（`rems(ui::…)` / `theme.font_size * ui::…`），
/// 局部间距走 Tailwind 尺度方法（`gap_1` / `px_2`）；裸 `px(N.)` 一律视为回归。
/// 注意：`h_px()` / `w_px()` 也会命中 `contains("px(")`（含 `px(` 子串），
/// 1px 细线请用 `ui::HAIRLINE`（本文件已不允许 `h_px()`）；同理 `.px(rems(…))` 也要改写成
/// `px_1()` / `px_2()` / `px_3()`（尺寸契约 #14 已把连接对话框模块纳入扫描）。
#[test]
fn view_layer_has_no_raw_size_literals() {
    let sources: &[(&str, &str)] = &[
        ("view/mod.rs", include_str!("../src/view/mod.rs")),
        (
            "view/lifecycle.rs",
            include_str!("../src/view/lifecycle.rs"),
        ),
        (
            "view/workspace.rs",
            include_str!("../src/view/workspace.rs"),
        ),
        ("view/dock.rs", include_str!("../src/view/dock.rs")),
        ("view/actions.rs", include_str!("../src/view/actions.rs")),
        ("view/status.rs", include_str!("../src/view/status.rs")),
        ("view/render.rs", include_str!("../src/view/render.rs")),
        ("panels/mod.rs", include_str!("../src/panels/mod.rs")),
        (
            "panels/dashboard.rs",
            include_str!("../src/panels/dashboard.rs"),
        ),
        (
            "panels/project_picker.rs",
            include_str!("../src/panels/project_picker.rs"),
        ),
        ("panels/shared.rs", include_str!("../src/panels/shared.rs")),
        // 导航视图已下沉到 `database` crate（A'3）：清单里换成 crate 内路径。
        (
            "database/nav_view.rs",
            include_str!("../../database/src/nav_view.rs"),
        ),
        (
            "panels/resources.rs",
            include_str!("../src/panels/resources.rs"),
        ),
        (
            "scratchpad/scratchpad_view.rs",
            include_str!("../../scratchpad/src/scratchpad_view.rs"),
        ),
        // 拆分后的子模块（2026-09-20）逐个登记：拆分不得让契约漏扫。
        (
            "scratchpad/scratchpad_view/primitives.rs",
            include_str!("../../scratchpad/src/scratchpad_view/primitives.rs"),
        ),
        (
            "scratchpad/scratchpad_view/search.rs",
            include_str!("../../scratchpad/src/scratchpad_view/search.rs"),
        ),
        (
            "scratchpad/scratchpad_view/rows.rs",
            include_str!("../../scratchpad/src/scratchpad_view/rows.rs"),
        ),
        (
            "scratchpad/scratchpad_view/chrome.rs",
            include_str!("../../scratchpad/src/scratchpad_view/chrome.rs"),
        ),
        (
            "scratchpad/scratchpad_view/actions.rs",
            include_str!("../../scratchpad/src/scratchpad_view/actions.rs"),
        ),
        (
            "scratchpad/scratchpad_view/dnd.rs",
            include_str!("../../scratchpad/src/scratchpad_view/dnd.rs"),
        ),
        (
            "database/nav_view/primitives.rs",
            include_str!("../../database/src/nav_view/primitives.rs"),
        ),
        (
            "database/nav_view/rows.rs",
            include_str!("../../database/src/nav_view/rows.rs"),
        ),
        (
            "database/nav_view/chrome.rs",
            include_str!("../../database/src/nav_view/chrome.rs"),
        ),
        (
            "database/nav_view/editors.rs",
            include_str!("../../database/src/nav_view/editors.rs"),
        ),
        (
            "database/nav_view/actions.rs",
            include_str!("../../database/src/nav_view/actions.rs"),
        ),
        (
            "database/nav_view/dnd.rs",
            include_str!("../../database/src/nav_view/dnd.rs"),
        ),
        (
            "panels/left_tabs/mod.rs",
            include_str!("../src/panels/left_tabs/mod.rs"),
        ),
        (
            "panels/left_tabs/database_nav.rs",
            include_str!("../src/panels/left_tabs/database_nav.rs"),
        ),
        (
            "panels/left_tabs/scratch.rs",
            include_str!("../src/panels/left_tabs/scratch.rs"),
        ),
        (
            "panels/left_tabs/resources.rs",
            include_str!("../src/panels/left_tabs/resources.rs"),
        ),
        (
            "panels/left_tabs/plugin_tab/mod.rs",
            include_str!("../src/panels/left_tabs/plugin_tab/mod.rs"),
        ),
        (
            "panels/left_tabs/plugin_tab/delegate.rs",
            include_str!("../src/panels/left_tabs/plugin_tab/delegate.rs"),
        ),
        (
            "panels/left_tabs/plugin_tab/panel.rs",
            include_str!("../src/panels/left_tabs/plugin_tab/panel.rs"),
        ),
        (
            "panels/left_tabs/plugin_tab/pure.rs",
            include_str!("../src/panels/left_tabs/plugin_tab/pure.rs"),
        ),
        (
            "panels/left_tabs/plugin_tab/render.rs",
            include_str!("../src/panels/left_tabs/plugin_tab/render.rs"),
        ),
        (
            "panels/left_tabs/tests.rs",
            include_str!("../src/panels/left_tabs/tests.rs"),
        ),
        (
            "panels/plugin_manager/mod.rs",
            include_str!("../src/panels/plugin_manager/mod.rs"),
        ),
        (
            "panels/plugin_manager/render.rs",
            include_str!("../src/panels/plugin_manager/render.rs"),
        ),
        (
            "panels/plugin_manager/cards.rs",
            include_str!("../src/panels/plugin_manager/cards.rs"),
        ),
        (
            "panels/plugin_manager/detail.rs",
            include_str!("../src/panels/plugin_manager/detail.rs"),
        ),
        (
            "panels/plugin_manager/widgets.rs",
            include_str!("../src/panels/plugin_manager/widgets.rs"),
        ),
        (
            "panels/plugin_manager/audit.rs",
            include_str!("../src/panels/plugin_manager/audit.rs"),
        ),
        (
            "panels/plugin_manager/tests.rs",
            include_str!("../src/panels/plugin_manager/tests.rs"),
        ),
        // audit.rs 在 2026-11 加进来时漏了这两份清单（扫描是静态 include_str!，
        // 漏登等于对该文件静默失效），2026-11-14 补登。
        (
            "panels/plugin_manager/audit.rs",
            include_str!("../src/panels/plugin_manager/audit.rs"),
        ),
        (
            "panels/plugin_manager/extensions.rs",
            include_str!("../src/panels/plugin_manager/extensions.rs"),
        ),
        (
            "panels/right_tabs.rs",
            include_str!("../src/panels/right_tabs.rs"),
        ),
        ("panels/editor.rs", include_str!("../src/panels/editor.rs")),
        (
            "panels/metadata_search.rs",
            include_str!("../src/panels/metadata_search.rs"),
        ),
        (
            "panels/property_panel/mod.rs",
            include_str!("../src/panels/property_panel/mod.rs"),
        ),
        (
            "panels/property_panel/render.rs",
            include_str!("../src/panels/property_panel/render.rs"),
        ),
        (
            "panels/property_panel/sections.rs",
            include_str!("../src/panels/property_panel/sections.rs"),
        ),
        (
            "panels/property_panel/data_page.rs",
            include_str!("../src/panels/property_panel/data_page.rs"),
        ),
        (
            "panels/property_panel/cells.rs",
            include_str!("../src/panels/property_panel/cells.rs"),
        ),
        (
            "panels/search_results.rs",
            include_str!("../src/panels/search_results.rs"),
        ),
        ("panels/right.rs", include_str!("../src/panels/right.rs")),
        // 审计视图（C6f，2026-11-28 由 main 带进来时漏了这两份清单）：补登记，
        // 否则它对尺寸 / 颜色契约静默失效（本文件的契约 2c 会直接判红）
        (
            "panels/audit_view/mod.rs",
            include_str!("../src/panels/audit_view/mod.rs"),
        ),
        (
            "panels/audit_view/pure.rs",
            include_str!("../src/panels/audit_view/pure.rs"),
        ),
        // 数据对象面板（2026-11-16 补登记）：一直在盘却没进两份契约清单，
        // 之前它写什么尺寸/颜色都不会被扫到（漏登 = 契约对该文件静默失效）。
        (
            "panels/data_objects_tab.rs",
            include_str!("../src/panels/data_objects_tab.rs"),
        ),
        // 工作台概览卡片（2026-11-08）：尺寸与颜色同受这两份契约约束
        (
            "panels/overview.rs",
            include_str!("../src/panels/overview.rs"),
        ),
        // 配置中心页（2026-11-20 补登记）：三刀落下时没同步登记，扫不到就等于
        // 这两份契约对它静默失效
        (
            "panels/config_center.rs",
            include_str!("../src/panels/config_center.rs"),
        ),
        // Quick Open（Phase 0：结果区换成 List 组件；后续改动不得回退）
        // 2026-11-09 重构 S0–S5：单文件 → 目录（palette / delegate / host）。
        // 登记按目录**逐文件**列出（include_str 漏一个就静默放过那个文件的裸值）。
        (
            "quick_open/delegate/mod.rs",
            include_str!("../src/quick_open/delegate/mod.rs"),
        ),
        (
            "quick_open/delegate/chrome.rs",
            include_str!("../src/quick_open/delegate/chrome.rs"),
        ),
        (
            "quick_open/delegate/row.rs",
            include_str!("../src/quick_open/delegate/row.rs"),
        ),
        (
            "quick_open/host.rs",
            include_str!("../src/quick_open/host.rs"),
        ),
        (
            "quick_open/palette/mod.rs",
            include_str!("../src/quick_open/palette/mod.rs"),
        ),
        (
            "quick_open/palette/files.rs",
            include_str!("../src/quick_open/palette/files.rs"),
        ),
        (
            "quick_open/palette/query.rs",
            include_str!("../src/quick_open/palette/query.rs"),
        ),
        (
            "quick_open/palette/render.rs",
            include_str!("../src/quick_open/palette/render.rs"),
        ),
        (
            "quick_open/palette/search.rs",
            include_str!("../src/quick_open/palette/search.rs"),
        ),
        (
            "quick_open/palette/selection.rs",
            include_str!("../src/quick_open/palette/selection.rs"),
        ),
        // 连接对话框模块（M3，#14 已清零；后续改动不得回退）
        // connection_dialog 2026-10-15 下沉为独立 crate：扫描路径指向新位置
        // （`crates/connection_dialog/src/components/connection_dialog/`）。
        (
            "connection_dialog/render.rs",
            include_str!("../../connection_dialog/src/components/connection_dialog/render.rs"),
        ),
        (
            "connection_dialog/helpers.rs",
            include_str!("../../connection_dialog/src/components/connection_dialog/helpers/mod.rs"),
        ),
        (
            "connection_dialog/project_picker.rs",
            include_str!(
                "../../connection_dialog/src/components/connection_dialog/project_picker.rs"
            ),
        ),
        (
            "connection_dialog/managers.rs",
            include_str!("../../connection_dialog/src/components/connection_dialog/managers.rs"),
        ),
        (
            "connection_dialog/staging.rs",
            include_str!("../../connection_dialog/src/components/connection_dialog/staging.rs"),
        ),
        (
            "connection_dialog/type_tree.rs",
            include_str!("../../connection_dialog/src/components/connection_dialog/type_tree.rs"),
        ),
        (
            "connection_dialog/draft_list.rs",
            include_str!("../../connection_dialog/src/components/connection_dialog/draft_list.rs"),
        ),
        (
            "connection_dialog/mod.rs",
            include_str!("../../connection_dialog/src/components/connection_dialog/mod.rs"),
        ),
        // 编辑器 crate（A15 纳入扫描；UI 尺寸/颜色契约同样适用）
        // host.rs 已按能力域拆为 view/host/ 目录（2026-10-29 Step 3）：mod.rs + 9 个子模块全部纳入扫描
        // Step 5 拆分（2026-10-29）：host/mod.rs 尾部迁出 render/ops/panel_traits 三个子模块
        // 2026-11-08 二次拆分：view/dialogs.rs → view/dialogs/ 目录（九个文件里 `picker_tests.rs`
        // 是测试代码，不入扫描）。同 split 纪律：拆出来的每一块都要登记，否则契约会漏扫。
        // 设置页（应用级；P1.6 后旧 `settings_view.rs` 已退役）
        (
            "settings/settings_page.rs",
            include_str!("../../settings/src/settings_page.rs"),
        ),
        // Mock 面板与详情 tab（M7；随能力同 crate，2026-09-20 纳入扫描；mock_view/ 已按职责拆分）
        (
            "mock/mock_view/mod.rs",
            include_str!("../../mock/src/mock_view/mod.rs"),
        ),
        (
            "mock/mock_view/contract.rs",
            include_str!("../../mock/src/mock_view/contract.rs"),
        ),
        (
            "mock/mock_view/detail/column_dialog.rs",
            include_str!("../../mock/src/mock_view/detail/column_dialog.rs"),
        ),
        (
            "mock/mock_view/detail/column_edit.rs",
            include_str!("../../mock/src/mock_view/detail/column_edit.rs"),
        ),
        (
            "mock/mock_view/detail/fields.rs",
            include_str!("../../mock/src/mock_view/detail/fields.rs"),
        ),
        (
            "mock/mock_view/detail/mod.rs",
            include_str!("../../mock/src/mock_view/detail/mod.rs"),
        ),
        (
            "mock/mock_view/detail/params.rs",
            include_str!("../../mock/src/mock_view/detail/params.rs"),
        ),
        (
            "mock/mock_view/detail/preview_table.rs",
            include_str!("../../mock/src/mock_view/detail/preview_table.rs"),
        ),
        (
            "mock/mock_view/detail/render.rs",
            include_str!("../../mock/src/mock_view/detail/render.rs"),
        ),
        (
            "mock/mock_view/generator_search.rs",
            include_str!("../../mock/src/mock_view/generator_search.rs"),
        ),
        (
            "mock/mock_view/job.rs",
            include_str!("../../mock/src/mock_view/job.rs"),
        ),
        (
            "mock/mock_view/pure.rs",
            include_str!("../../mock/src/mock_view/pure.rs"),
        ),
        // 面板渲染 2026-12 改版：原 `panel/render/`（12 个文件）已平铺回 `panel/`
        // 并把四区渲染收进 `panel/view/`。清单按新结构逐个点名——
        // 旧的 `panel/render/*` 路径会让 `include_str!` 直接编不过，漏登新文件又会让契约静默失效。
        (
            "mock/mock_view/panel/mod.rs",
            include_str!("../../mock/src/mock_view/panel/mod.rs"),
        ),
        (
            "mock/mock_view/panel/actions.rs",
            include_str!("../../mock/src/mock_view/panel/actions.rs"),
        ),
        (
            "mock/mock_view/panel/columns.rs",
            include_str!("../../mock/src/mock_view/panel/columns.rs"),
        ),
        (
            "mock/mock_view/panel/dialogs.rs",
            include_str!("../../mock/src/mock_view/panel/dialogs.rs"),
        ),
        (
            "mock/mock_view/panel/history.rs",
            include_str!("../../mock/src/mock_view/panel/history.rs"),
        ),
        (
            "mock/mock_view/panel/jobs.rs",
            include_str!("../../mock/src/mock_view/panel/jobs.rs"),
        ),
        (
            "mock/mock_view/panel/preview.rs",
            include_str!("../../mock/src/mock_view/panel/preview.rs"),
        ),
        (
            "mock/mock_view/panel/scenes.rs",
            include_str!("../../mock/src/mock_view/panel/scenes.rs"),
        ),
        (
            "mock/mock_view/panel/sinks.rs",
            include_str!("../../mock/src/mock_view/panel/sinks.rs"),
        ),
        (
            "mock/mock_view/panel/store.rs",
            include_str!("../../mock/src/mock_view/panel/store.rs"),
        ),
        (
            "mock/mock_view/panel/view/central.rs",
            include_str!("../../mock/src/mock_view/panel/view/central.rs"),
        ),
        (
            "mock/mock_view/panel/view/form.rs",
            include_str!("../../mock/src/mock_view/panel/view/form.rs"),
        ),
        (
            "mock/mock_view/panel/view/history.rs",
            include_str!("../../mock/src/mock_view/panel/view/history.rs"),
        ),
        (
            "mock/mock_view/panel/view/mod.rs",
            include_str!("../../mock/src/mock_view/panel/view/mod.rs"),
        ),
        (
            "mock/mock_view/panel/view/scenes.rs",
            include_str!("../../mock/src/mock_view/panel/view/scenes.rs"),
        ),
        (
            "mock/mock_view/panel/view/toolbar.rs",
            include_str!("../../mock/src/mock_view/panel/view/toolbar.rs"),
        ),
        (
            "mock/mock_view/panel/view/workset.rs",
            include_str!("../../mock/src/mock_view/panel/view/workset.rs"),
        ),
    ];

    for (name, src) in sources {
        // 只拦截 `px(<数字>)` 裸尺寸字面量；`py_px()` / `px_3()` 等命名方法是
        // 合法的 Tailwind 尺度 API，不误伤（原 `px(` 子串会把 `py_px()` 也扫出来）。
        assert!(
            !has_literal_px(src),
            "{name} 出现裸 `px(...)` 尺寸字面量；结构尺寸请用 ui.rs 常量，局部间距用 Tailwind 尺度方法"
        );
    }
}

/// 是否存在 `px(<数字>` 形式的裸尺寸字面量（`px(` 后直接跟数字；
/// `py_px()` 后跟 `)`、`px_3()` 是下划线，都不算）。
fn has_literal_px(src: &str) -> bool {
    src.lines().any(|line| {
        line.find("px(")
            .map(|i| line.as_bytes().get(i + 3).is_some_and(u8::is_ascii_digit))
            .unwrap_or(false)
    })
}

/// 契约 2b：UI 源码不得直接构造颜色，一律走主题 token（`cx.theme().colors.*`）。
///
/// 覆盖范围比尺寸契约宽（含对话框、项目视图、设置面板）：色值是硬约束，三者都已清零；
/// 存量欠债只有尺寸字面量（见 `connection_dialog-architecture.md` §14 #14）。
#[test]
fn ui_sources_have_no_raw_color_literals() {
    let sources: &[(&str, &str)] = &[
        ("workbench/view/mod.rs", include_str!("../src/view/mod.rs")),
        (
            "workbench/view/lifecycle.rs",
            include_str!("../src/view/lifecycle.rs"),
        ),
        (
            "workbench/view/workspace.rs",
            include_str!("../src/view/workspace.rs"),
        ),
        (
            "workbench/view/dock.rs",
            include_str!("../src/view/dock.rs"),
        ),
        (
            "workbench/view/actions.rs",
            include_str!("../src/view/actions.rs"),
        ),
        (
            "workbench/view/status.rs",
            include_str!("../src/view/status.rs"),
        ),
        (
            "workbench/view/render.rs",
            include_str!("../src/view/render.rs"),
        ),
        ("panels/mod.rs", include_str!("../src/panels/mod.rs")),
        (
            "panels/dashboard.rs",
            include_str!("../src/panels/dashboard.rs"),
        ),
        (
            "panels/project_picker.rs",
            include_str!("../src/panels/project_picker.rs"),
        ),
        ("panels/shared.rs", include_str!("../src/panels/shared.rs")),
        // 导航视图已下沉到 `database` crate（A'3）：清单里换成 crate 内路径。
        (
            "database/nav_view.rs",
            include_str!("../../database/src/nav_view.rs"),
        ),
        (
            "panels/resources.rs",
            include_str!("../src/panels/resources.rs"),
        ),
        (
            "scratchpad/scratchpad_view.rs",
            include_str!("../../scratchpad/src/scratchpad_view.rs"),
        ),
        // 拆分后的子模块（2026-09-20）逐个登记：拆分不得让契约漏扫。
        (
            "scratchpad/scratchpad_view/primitives.rs",
            include_str!("../../scratchpad/src/scratchpad_view/primitives.rs"),
        ),
        (
            "scratchpad/scratchpad_view/search.rs",
            include_str!("../../scratchpad/src/scratchpad_view/search.rs"),
        ),
        (
            "scratchpad/scratchpad_view/rows.rs",
            include_str!("../../scratchpad/src/scratchpad_view/rows.rs"),
        ),
        (
            "scratchpad/scratchpad_view/chrome.rs",
            include_str!("../../scratchpad/src/scratchpad_view/chrome.rs"),
        ),
        (
            "scratchpad/scratchpad_view/actions.rs",
            include_str!("../../scratchpad/src/scratchpad_view/actions.rs"),
        ),
        (
            "scratchpad/scratchpad_view/dnd.rs",
            include_str!("../../scratchpad/src/scratchpad_view/dnd.rs"),
        ),
        (
            "database/nav_view/primitives.rs",
            include_str!("../../database/src/nav_view/primitives.rs"),
        ),
        (
            "database/nav_view/rows.rs",
            include_str!("../../database/src/nav_view/rows.rs"),
        ),
        (
            "database/nav_view/chrome.rs",
            include_str!("../../database/src/nav_view/chrome.rs"),
        ),
        (
            "database/nav_view/editors.rs",
            include_str!("../../database/src/nav_view/editors.rs"),
        ),
        (
            "database/nav_view/actions.rs",
            include_str!("../../database/src/nav_view/actions.rs"),
        ),
        (
            "database/nav_view/dnd.rs",
            include_str!("../../database/src/nav_view/dnd.rs"),
        ),
        (
            "panels/left_tabs/mod.rs",
            include_str!("../src/panels/left_tabs/mod.rs"),
        ),
        (
            "panels/left_tabs/database_nav.rs",
            include_str!("../src/panels/left_tabs/database_nav.rs"),
        ),
        (
            "panels/left_tabs/scratch.rs",
            include_str!("../src/panels/left_tabs/scratch.rs"),
        ),
        (
            "panels/left_tabs/resources.rs",
            include_str!("../src/panels/left_tabs/resources.rs"),
        ),
        (
            "panels/left_tabs/plugin_tab/mod.rs",
            include_str!("../src/panels/left_tabs/plugin_tab/mod.rs"),
        ),
        (
            "panels/left_tabs/plugin_tab/delegate.rs",
            include_str!("../src/panels/left_tabs/plugin_tab/delegate.rs"),
        ),
        (
            "panels/left_tabs/plugin_tab/panel.rs",
            include_str!("../src/panels/left_tabs/plugin_tab/panel.rs"),
        ),
        (
            "panels/left_tabs/plugin_tab/pure.rs",
            include_str!("../src/panels/left_tabs/plugin_tab/pure.rs"),
        ),
        (
            "panels/left_tabs/plugin_tab/render.rs",
            include_str!("../src/panels/left_tabs/plugin_tab/render.rs"),
        ),
        (
            "panels/left_tabs/tests.rs",
            include_str!("../src/panels/left_tabs/tests.rs"),
        ),
        (
            "panels/plugin_manager/mod.rs",
            include_str!("../src/panels/plugin_manager/mod.rs"),
        ),
        (
            "panels/plugin_manager/render.rs",
            include_str!("../src/panels/plugin_manager/render.rs"),
        ),
        (
            "panels/plugin_manager/cards.rs",
            include_str!("../src/panels/plugin_manager/cards.rs"),
        ),
        (
            "panels/plugin_manager/detail.rs",
            include_str!("../src/panels/plugin_manager/detail.rs"),
        ),
        (
            "panels/plugin_manager/widgets.rs",
            include_str!("../src/panels/plugin_manager/widgets.rs"),
        ),
        (
            "panels/plugin_manager/audit.rs",
            include_str!("../src/panels/plugin_manager/audit.rs"),
        ),
        (
            "panels/plugin_manager/tests.rs",
            include_str!("../src/panels/plugin_manager/tests.rs"),
        ),
        // audit.rs 在 2026-11 加进来时漏了这两份清单（扫描是静态 include_str!，
        // 漏登等于对该文件静默失效），2026-11-14 补登。
        (
            "panels/plugin_manager/audit.rs",
            include_str!("../src/panels/plugin_manager/audit.rs"),
        ),
        (
            "panels/plugin_manager/extensions.rs",
            include_str!("../src/panels/plugin_manager/extensions.rs"),
        ),
        (
            "panels/right_tabs.rs",
            include_str!("../src/panels/right_tabs.rs"),
        ),
        ("panels/editor.rs", include_str!("../src/panels/editor.rs")),
        (
            "panels/metadata_search.rs",
            include_str!("../src/panels/metadata_search.rs"),
        ),
        (
            "panels/property_panel/mod.rs",
            include_str!("../src/panels/property_panel/mod.rs"),
        ),
        (
            "panels/property_panel/render.rs",
            include_str!("../src/panels/property_panel/render.rs"),
        ),
        (
            "panels/property_panel/sections.rs",
            include_str!("../src/panels/property_panel/sections.rs"),
        ),
        (
            "panels/property_panel/data_page.rs",
            include_str!("../src/panels/property_panel/data_page.rs"),
        ),
        (
            "panels/property_panel/cells.rs",
            include_str!("../src/panels/property_panel/cells.rs"),
        ),
        (
            "panels/search_results.rs",
            include_str!("../src/panels/search_results.rs"),
        ),
        ("panels/right.rs", include_str!("../src/panels/right.rs")),
        // 审计视图（C6f，2026-11-28 由 main 带进来时漏了这两份清单）：补登记，
        // 否则它对尺寸 / 颜色契约静默失效（本文件的契约 2c 会直接判红）
        (
            "panels/audit_view/mod.rs",
            include_str!("../src/panels/audit_view/mod.rs"),
        ),
        (
            "panels/audit_view/pure.rs",
            include_str!("../src/panels/audit_view/pure.rs"),
        ),
        // 数据对象面板（2026-11-16 补登记）：一直在盘却没进两份契约清单，
        // 之前它写什么尺寸/颜色都不会被扫到（漏登 = 契约对该文件静默失效）。
        (
            "panels/data_objects_tab.rs",
            include_str!("../src/panels/data_objects_tab.rs"),
        ),
        // 工作台概览卡片（2026-11-08）：尺寸与颜色同受这两份契约约束
        (
            "panels/overview.rs",
            include_str!("../src/panels/overview.rs"),
        ),
        // 配置中心页（2026-11-20 补登记）：三刀落下时没同步登记，扫不到就等于
        // 这两份契约对它静默失效
        (
            "panels/config_center.rs",
            include_str!("../src/panels/config_center.rs"),
        ),
        (
            "quick_open/delegate/mod.rs",
            include_str!("../src/quick_open/delegate/mod.rs"),
        ),
        (
            "quick_open/delegate/chrome.rs",
            include_str!("../src/quick_open/delegate/chrome.rs"),
        ),
        (
            "quick_open/delegate/row.rs",
            include_str!("../src/quick_open/delegate/row.rs"),
        ),
        (
            "quick_open/host.rs",
            include_str!("../src/quick_open/host.rs"),
        ),
        (
            "quick_open/palette/mod.rs",
            include_str!("../src/quick_open/palette/mod.rs"),
        ),
        (
            "quick_open/palette/files.rs",
            include_str!("../src/quick_open/palette/files.rs"),
        ),
        (
            "quick_open/palette/query.rs",
            include_str!("../src/quick_open/palette/query.rs"),
        ),
        (
            "quick_open/palette/render.rs",
            include_str!("../src/quick_open/palette/render.rs"),
        ),
        (
            "quick_open/palette/search.rs",
            include_str!("../src/quick_open/palette/search.rs"),
        ),
        (
            "quick_open/palette/selection.rs",
            include_str!("../src/quick_open/palette/selection.rs"),
        ),
        // connection_dialog 2026-10-15 下沉为独立 crate：扫描路径指向新位置
        // （`crates/connection_dialog/src/components/connection_dialog/`）。
        (
            "connection_dialog/render.rs",
            include_str!("../../connection_dialog/src/components/connection_dialog/render.rs"),
        ),
        (
            "connection_dialog/helpers.rs",
            include_str!("../../connection_dialog/src/components/connection_dialog/helpers/mod.rs"),
        ),
        (
            "connection_dialog/project_picker.rs",
            include_str!(
                "../../connection_dialog/src/components/connection_dialog/project_picker.rs"
            ),
        ),
        (
            "connection_dialog/managers.rs",
            include_str!("../../connection_dialog/src/components/connection_dialog/managers.rs"),
        ),
        (
            "connection_dialog/staging.rs",
            include_str!("../../connection_dialog/src/components/connection_dialog/staging.rs"),
        ),
        (
            "connection_dialog/type_tree.rs",
            include_str!("../../connection_dialog/src/components/connection_dialog/type_tree.rs"),
        ),
        (
            "connection_dialog/draft_list.rs",
            include_str!("../../connection_dialog/src/components/connection_dialog/draft_list.rs"),
        ),
        (
            "connection_dialog/mod.rs",
            include_str!("../../connection_dialog/src/components/connection_dialog/mod.rs"),
        ),
        ("project/ui.rs", include_str!("../../project/src/ui.rs")),
        (
            "settings/settings_page.rs",
            include_str!("../../settings/src/settings_page.rs"),
        ),
        // 编辑器 crate（A15 纳入扫描）
        // host.rs 已按能力域拆为 view/host/ 目录（2026-10-29 Step 3）：mod.rs + 9 个子模块全部纳入扫描
        // Step 5 拆分（2026-10-29）：host/mod.rs 尾部迁出 render/ops/panel_traits 三个子模块
        // 2026-11-08 二次拆分：view/dialogs.rs → view/dialogs/ 目录（九个文件里 `picker_tests.rs`
        // 是测试代码，不入扫描）。同 split 纪律：拆出来的每一块都要登记，否则契约会漏扫。
        // Mock 面板与详情 tab（M7；随能力同 crate，2026-09-20 纳入扫描；mock_view/ 已按职责拆分）
        (
            "mock/mock_view/mod.rs",
            include_str!("../../mock/src/mock_view/mod.rs"),
        ),
        (
            "mock/mock_view/contract.rs",
            include_str!("../../mock/src/mock_view/contract.rs"),
        ),
        (
            "mock/mock_view/detail/column_dialog.rs",
            include_str!("../../mock/src/mock_view/detail/column_dialog.rs"),
        ),
        (
            "mock/mock_view/detail/column_edit.rs",
            include_str!("../../mock/src/mock_view/detail/column_edit.rs"),
        ),
        (
            "mock/mock_view/detail/fields.rs",
            include_str!("../../mock/src/mock_view/detail/fields.rs"),
        ),
        (
            "mock/mock_view/detail/mod.rs",
            include_str!("../../mock/src/mock_view/detail/mod.rs"),
        ),
        (
            "mock/mock_view/detail/params.rs",
            include_str!("../../mock/src/mock_view/detail/params.rs"),
        ),
        (
            "mock/mock_view/detail/preview_table.rs",
            include_str!("../../mock/src/mock_view/detail/preview_table.rs"),
        ),
        (
            "mock/mock_view/detail/render.rs",
            include_str!("../../mock/src/mock_view/detail/render.rs"),
        ),
        (
            "mock/mock_view/generator_search.rs",
            include_str!("../../mock/src/mock_view/generator_search.rs"),
        ),
        (
            "mock/mock_view/job.rs",
            include_str!("../../mock/src/mock_view/job.rs"),
        ),
        (
            "mock/mock_view/pure.rs",
            include_str!("../../mock/src/mock_view/pure.rs"),
        ),
        // 面板渲染 2026-12 改版：原 `panel/render/`（12 个文件）已平铺回 `panel/`
        // 并把四区渲染收进 `panel/view/`。清单按新结构逐个点名——
        // 旧的 `panel/render/*` 路径会让 `include_str!` 直接编不过，漏登新文件又会让契约静默失效。
        (
            "mock/mock_view/panel/mod.rs",
            include_str!("../../mock/src/mock_view/panel/mod.rs"),
        ),
        (
            "mock/mock_view/panel/actions.rs",
            include_str!("../../mock/src/mock_view/panel/actions.rs"),
        ),
        (
            "mock/mock_view/panel/columns.rs",
            include_str!("../../mock/src/mock_view/panel/columns.rs"),
        ),
        (
            "mock/mock_view/panel/dialogs.rs",
            include_str!("../../mock/src/mock_view/panel/dialogs.rs"),
        ),
        (
            "mock/mock_view/panel/history.rs",
            include_str!("../../mock/src/mock_view/panel/history.rs"),
        ),
        (
            "mock/mock_view/panel/jobs.rs",
            include_str!("../../mock/src/mock_view/panel/jobs.rs"),
        ),
        (
            "mock/mock_view/panel/preview.rs",
            include_str!("../../mock/src/mock_view/panel/preview.rs"),
        ),
        (
            "mock/mock_view/panel/scenes.rs",
            include_str!("../../mock/src/mock_view/panel/scenes.rs"),
        ),
        (
            "mock/mock_view/panel/sinks.rs",
            include_str!("../../mock/src/mock_view/panel/sinks.rs"),
        ),
        (
            "mock/mock_view/panel/store.rs",
            include_str!("../../mock/src/mock_view/panel/store.rs"),
        ),
        (
            "mock/mock_view/panel/view/central.rs",
            include_str!("../../mock/src/mock_view/panel/view/central.rs"),
        ),
        (
            "mock/mock_view/panel/view/form.rs",
            include_str!("../../mock/src/mock_view/panel/view/form.rs"),
        ),
        (
            "mock/mock_view/panel/view/history.rs",
            include_str!("../../mock/src/mock_view/panel/view/history.rs"),
        ),
        (
            "mock/mock_view/panel/view/mod.rs",
            include_str!("../../mock/src/mock_view/panel/view/mod.rs"),
        ),
        (
            "mock/mock_view/panel/view/scenes.rs",
            include_str!("../../mock/src/mock_view/panel/view/scenes.rs"),
        ),
        (
            "mock/mock_view/panel/view/toolbar.rs",
            include_str!("../../mock/src/mock_view/panel/view/toolbar.rs"),
        ),
        (
            "mock/mock_view/panel/view/workset.rs",
            include_str!("../../mock/src/mock_view/panel/view/workset.rs"),
        ),
    ];

    for (name, src) in sources {
        assert!(
            !src.contains("rgb(") && !src.contains("hsla(") && !src.contains("Hsla::"),
            "{name} 出现裸色值构造；请从 `cx.theme().colors` 取色（透明用 transparent_black()）"
        );
    }
}

/// 契约 3：完全隐藏 / 恢复往返必须还原隐藏前模式（不丢失「收起」）。
#[test]
fn hidden_toggle_preserves_prior_mode() {
    // 收起 → 完全隐藏：记录快照为「收起」。
    let (mode, snapshot) = toggle_hidden_mode(SidebarMode::Collapsed, SidebarMode::Expanded);
    assert_eq!(mode, SidebarMode::Hidden, "首次切换应进入完全隐藏");
    assert_eq!(snapshot, SidebarMode::Collapsed, "快照应记录隐藏前模式");

    // 恢复：回到「收起」而非「展开」。
    let (mode, snapshot) = toggle_hidden_mode(mode, snapshot);
    assert_eq!(mode, SidebarMode::Collapsed, "恢复应还原隐藏前的收起状态");
    assert_eq!(snapshot, SidebarMode::Collapsed, "恢复后快照保持不变");

    // 展开 → 隐藏 → 恢复。
    let (mode, snapshot) = toggle_hidden_mode(SidebarMode::Expanded, SidebarMode::Collapsed);
    assert_eq!(mode, SidebarMode::Hidden);
    let (mode, _) = toggle_hidden_mode(mode, snapshot);
    assert_eq!(mode, SidebarMode::Expanded);
}

/// 契约 3（防御分支）：快照异常为 Hidden 时兜底展开，不把边栏再次藏起来。
#[test]
fn hidden_toggle_falls_back_to_expanded_on_bad_snapshot() {
    let (mode, _) = toggle_hidden_mode(SidebarMode::Hidden, SidebarMode::Hidden);
    assert_eq!(mode, SidebarMode::Expanded);
}

/// 契约 2c：`src/panels/` 下的子模块不得脱离扫描清单。
///
/// 契约 2a / 2b 依赖 `include_str!` 的**显式清单**——拆分后视图从「一个文件」变成
/// 「一个目录」，漏登记的新模块会让尺寸 / 颜色契约**静默失效**（扫不到就永不报错）。
/// 清单是编译期字面量、无法在运行期反射，故这里用本文件自身的源文本做覆盖校验：
/// 每个在盘的 `panels/*.rs` 都必须以带引号的名字出现**两次**（尺寸清单 + 颜色清单各一次）。
///
/// 目录清单暂只含 `panels`；`src/components/` 尚有未纳入扫描的存量文件
/// （`cache_dialog` / `group_form_dialog` / `mock_host` / `project_host` / `mod.rs`），
/// 待清零后再把 `components` 加进这份清单。
#[test]
fn every_panel_module_is_registered_in_the_manifests() {
    let manifest = include_str!("ui_contract.rs");
    for rel in scan_rs_sources("panels") {
        let quoted = format!("\"{rel}\"");
        assert!(
            manifest.matches(quoted.as_str()).count() >= 2,
            "src/{rel} 未同时登记进尺寸与颜色契约清单；漏登会让这两份契约对该文件静默失效"
        );
    }

    // 视图下沉到特性 crate 后，受契约约束的视图文件不再住在 `src/panels/` 下，
    // 目录遍历发现不了它们——故在这里显式点名（新增下沉视图时同步加一行）。
    for rel in [
        "database/nav_view.rs",
        "scratchpad/scratchpad_view.rs",
        "mock/mock_view/mod.rs",
        "mock/mock_view/contract.rs",
        // 详情 tab 已拆分为 detail/ 目录（7 个文件），逐个点名。
        "mock/mock_view/detail/column_dialog.rs",
        "mock/mock_view/detail/column_edit.rs",
        "mock/mock_view/detail/fields.rs",
        "mock/mock_view/detail/mod.rs",
        "mock/mock_view/detail/params.rs",
        "mock/mock_view/detail/preview_table.rs",
        "mock/mock_view/detail/render.rs",
        "mock/mock_view/generator_search.rs",
        "mock/mock_view/job.rs",
        "mock/mock_view/pure.rs",
        "mock/mock_view/panel/mod.rs",
        // 面板渲染 2026-12 改版：平铺回 `panel/`（9 个职责模块）+ 四区渲染 `panel/view/`（7 个），逐个点名。
        "mock/mock_view/panel/actions.rs",
        "mock/mock_view/panel/columns.rs",
        "mock/mock_view/panel/dialogs.rs",
        "mock/mock_view/panel/history.rs",
        "mock/mock_view/panel/jobs.rs",
        "mock/mock_view/panel/preview.rs",
        "mock/mock_view/panel/scenes.rs",
        "mock/mock_view/panel/sinks.rs",
        "mock/mock_view/panel/store.rs",
        "mock/mock_view/panel/view/central.rs",
        "mock/mock_view/panel/view/form.rs",
        "mock/mock_view/panel/view/history.rs",
        "mock/mock_view/panel/view/mod.rs",
        "mock/mock_view/panel/view/scenes.rs",
        "mock/mock_view/panel/view/toolbar.rs",
        "mock/mock_view/panel/view/workset.rs",
    ] {
        let quoted = format!("\"{rel}\"");
        assert!(
            manifest.matches(quoted.as_str()).count() >= 2,
            "{rel}（视图已下沉到特性 crate）未同时登记进尺寸与颜色契约清单"
        );
    }
}

/// 契约 4：`Shared` 的字段白名单（防共享可变状态回潮）。
///
/// 端口化之后 `Shared` 只应承载**宿主级状态 + 命名端口**：新增字段必须显式登记，
/// 并同步 `docs/architecture/layout/panels-modules.md` §3 的耦合表。
#[test]
fn shared_fields_are_whitelisted() {
    let src = include_str!("../src/panels/shared.rs");
    let body = src
        .split("pub struct Shared {")
        .nth(1)
        .expect("应能定位 `pub struct Shared`");
    let body = body.split("\n}").next().expect("应能定位字段块结尾");
    let mut found: Vec<String> = body
        .lines()
        .filter_map(|l| l.strip_prefix("    pub "))
        .filter_map(|l| l.split(':').next())
        .map(|s| s.to_string())
        .collect();
    found.sort();

    let expected: Vec<&str> = vec![
        "active_left",
        "active_right",
        // 编辑器书签 gutter 两档的重应用口（2026-12-04，与 `result_style_slot` 同构）：
        // 设置页改「悬停说明 / 常显书签列」后由工作台的 `on_settings_changed` 调它，
        // 让已打开的文档立刻换档；由 `rds-app` 装配期放入（只有它持有编辑器宿主），
        // 工作台只转请求不持状态。
        "bookmark_options_slot",
        "conflict_dialog",
        "connections",
        // 统计看板（2026-11-25）：中央 Dock 单例面板弱句柄。
        "dashboard_panel",
        // 数据对象面板（2026-11-16）：清单缓存 + 资产行，属面板 ↔ 宿主的命名槽位，
        // 不跨特性 crate（宿主只把它们转成 `SampleSource` 交给洞察）。
        "data_object_assets",
        "data_objects",
        // 数据对象清单过期信号（2026-11-22）：面板自己持缓存，宿主只发「脏了」的版本号。
        "data_objects_epoch",
        "detail_version",
        // 文档命令槽（M7 B-2f 起）：宿主把「另存为 / 保存 / 关闭」等文档级命令收成一个
        // 可插槽位，由 app 侧网关填实——工作台只转发请求，不持文档状态本体。
        "doc_command_slot",
        // 文档元信息检查口（M7 B-2 系列）：标题 / 未保存星号 / 只读徽标的读口，
        // 数据源是接缝 `DocumentFace`，这里只存「谁问」（不缓存内容）。
        "doc_meta",
        // Dock 文档标签 ✕ 的带 key 关闭口（刀5 缺口修复，2026-12-29）：vendor 点 ✕
        // 只问面板 `request_close`，面板经网关读此槽转到工作台完整关闭闸门
        // （执行中 / 事务 / 脏文档）；与 `doc_command_slot` 同属命名端口插座，
        // 工作台首帧注入、`rds-app` 按需读取，工作台不持文档状态本体。
        "document_close_slot",
        "driver_catalog",
        "editor_bridge",
        // 编辑器网关插口（M7 F-6c / B-2 系列）：`Rc<dyn EditorGateway>` 的宿主级插座，
        // 工作台经它读面板 / 发送信号，**不 import 任何编辑器 crate**（门禁 ②）。
        "editor_gateway",
        // 引擎扩展摘要（2026-12-11）：状态栏 chip 的只读缓存 + 首帧取数标志。
        // render 不 I/O（`inventory()` 要开内存连接 + 扫磁盘），取数走后台任务，
        // 写完 `notify_host` 让状态栏重画。
        "engine_extensions",
        // 结果区「进入分析引擎」口（2026-12-22，结果集右键 → 临时表 / 持久表）：
        // 与 `reveal_object_slot` / `export_*_slot` 同构——工作台装配期放入、`rds-app`
        // 结果区按需取用，工作台只持句柄，不持表与配方。
        "engine_table_slot",
        // 结果区导出选目录口（K5d-3，2026-12-05）：分区 / 多文件导出写一整个目录，
        // 系统对话框是 `pick_folder`；同样只转发「问用户」。
        "export_dir_slot",
        // 结果区导出选路径口（2026-12-01）：导出要弹系统文件对话框，工作台装配、`rds-app`
        // 结果区按需取用；只转发「问用户」，不持结果数据。
        "export_path_slot",
        // 历史面板插座（M7 F-8 系列）：编辑器历史迁到新栈后，右栏那块面板由 app 侧安装工厂、
        // 工作台只在自己的 dock 里渲染它——与 `editor_gateway` 同属「宿主装配、工作台只转请求」。
        "history_panel",
        "host_redraw",
        "insight_panel",
        // 结果集整表洞察口：本地完整结果传 ReadyTable，未抓完的源查询传 SourceQuery，
        // 由工作台打开既有探查窗并在确认参数后按需续取落表；形状与 `engine_table_slot`
        // 同构（`Option<InsightResultSetPort>`），由 `rds-app` 装配期放入。
        "insight_result_set_slot",
        "insight_workspace_panel",
        "layout_locked",
        "left_mode",
        "left_mode_before_hidden",
        "left_open_panels",
        "metadata_search",
        "metadata_search_dismissed",
        "metadata_search_panel",
        "mock_details",
        "mock_panel",
        "nav_cache_epoch",
        "nav_panel",
        "notice",
        // 配置中心（2026-11-20）：宿主级开关（谁都能「打开配置中心」），不携带状态本体。
        "open_config_center",
        // 配置中心深链（2026-12-01）：连接对话框「编辑此档案」要落域 + 定位到某条档案。
        // 与上一条拆两路——定位要带档案名，「管理」按钮只落域。
        "open_config_center_at",
        // 统计看板唤起请求标志（2026-11-25）：状态栏 chip 置位，render defer 建 / 聚焦面板。
        "open_dashboard_request",
        // 引擎扩展管理面（2026-12-11）：宿主命令，打开「能力扩展」独立窗口
        // （2026-12-18 由贴按钮 Popover 改判为独立窗口）。
        // 与 `open_plugin_manager` 拆两路——那个只呈 tab，本入口要直接给管理面。
        "open_engine_extensions",
        "open_mock_detail",
        "open_plugin_manager",
        "open_property",
        "pending_insight_compare",
        "pending_insight_target",
        "pending_temp_cleanup",
        "prev_left_sidebar_width",
        "prev_right_sidebar_width",
        "project",
        "project_new_request",
        "project_open_request",
        "project_ui",
        "property_panel",
        "quick_open",
        "reference_stale",
        "repair_dialog",
        "resources_bridge",
        "resources_panel",
        // 结果集样式重应用口（2026-12-01，M7 F-1）：设置页改结果集偏好后由工作台调它，
        // 让已上屏的结果面板立刻换样式；实现方在 `rds-app`（它持结果区宿主）。
        "result_style_slot",
        // 结果区导航定位口（2026-12-01）：引用页「打开目标对象」把引擎对象定位到导航树，
        // 形状是 `Fn(ObjectRef)`，不破门禁 ②。
        "reveal_object_slot",
        "right_mode",
        "right_mode_before_hidden",
        "right_open_panels",
        "scratchpad_bridge",
        // 草稿冲突 Diff 状态（2026-11-25，2b 上移 Shared）：Diff 内容/可见性归宿主级，面板不自持。
        "scratchpad_diff",
        "scratchpad_file_info",
        "scratchpad_search",
        "search_results_dismissed",
        "search_results_panel",
        "selected",
        // 侧栏面板的弱句柄（2026-11-24）：数据对象面板据它开资产版本历史
        // （版本对话框的取数与轮询泵都在侧栏面板手里）。只转发请求，不持状态。
        "sidebar_panel",
        // 陈旧发布确认流（2026-11-28，资源发布守卫）：待确认的恢复请求由面板写入、
        // 宿主 render 消费（`panels::ensure_stale_publish_dialog`），属宿主级共享状态。
        "stale_publish_dialog",
        "tag_dialog",
        // 工作台后台任务集合（2026-12-29）：状态栏 Popover 的唯一任务注册表，
        // 复用 shared::task 状态机；不是完整调度平台。
        "task_center",
        "trash_dialog",
        "version_dialog",
        "version_diff_dialog",
        // 欢迎页「回家」强制显隐（2026-11-25）：标题栏 Home 入口在有项目时强制唤回欢迎 tab。
        "welcome_forced",
    ];
    assert_eq!(
        found, expected,
        "Shared 字段集变化：新增字段请先判定归属（宿主级 / 命名端口），\n\
         并把白名单与 panels-modules.md §3 耦合表一起更新"
    );
}

// 契约 5（编辑器高亮图例 ↔ 主题资产）已迁至 `crates/ui_guard/tests/workspace_ui_contract.rs`
// 的 `editor_highlight_vocabulary_names_exist_in_the_theme_asset`（2026-11-30，随旧 `rds-editor`
// crate 退役：新栈图例是 `editor_ui::body::highlight::TokenClass::theme_name()`，门禁 ② 不许
// workbench 依赖 `editor_ui`，所以在 `ui_guard` 用源码扫描核）。

/// Quick Open 结构预算门禁（重构 S5，见 quick-open-structure-redesign.md §8）：
/// 生产文件 ≤ 300 行、测试文件 ≤ 400 行。
///
/// 防止单文件再长回 700 行——新增文件先想清楚职责；超预算时拆文件而不是调阈值。
#[test]
fn quick_open_files_stay_within_size_budget() {
    let production: &[(&str, &str)] = &[
        ("mod.rs", include_str!("../src/quick_open/mod.rs")),
        ("host.rs", include_str!("../src/quick_open/host.rs")),
        (
            "delegate/mod.rs",
            include_str!("../src/quick_open/delegate/mod.rs"),
        ),
        (
            "delegate/chrome.rs",
            include_str!("../src/quick_open/delegate/chrome.rs"),
        ),
        (
            "delegate/row.rs",
            include_str!("../src/quick_open/delegate/row.rs"),
        ),
        (
            "palette/mod.rs",
            include_str!("../src/quick_open/palette/mod.rs"),
        ),
        (
            "palette/files.rs",
            include_str!("../src/quick_open/palette/files.rs"),
        ),
        (
            "palette/query.rs",
            include_str!("../src/quick_open/palette/query.rs"),
        ),
        (
            "palette/render.rs",
            include_str!("../src/quick_open/palette/render.rs"),
        ),
        (
            "palette/search.rs",
            include_str!("../src/quick_open/palette/search.rs"),
        ),
        (
            "palette/selection.rs",
            include_str!("../src/quick_open/palette/selection.rs"),
        ),
    ];
    for (name, src) in production {
        let lines = src.lines().count();
        assert!(
            lines <= 300,
            "quick_open/{name} 有 {lines} 行，超生产预算 300——按职责拆文件"
        );
    }
    let tests: &[(&str, &str)] = &[
        (
            "tests/mod.rs",
            include_str!("../src/quick_open/tests/mod.rs"),
        ),
        (
            "tests/palette.rs",
            include_str!("../src/quick_open/tests/palette.rs"),
        ),
        (
            "tests/search.rs",
            include_str!("../src/quick_open/tests/search.rs"),
        ),
        (
            "tests/goto.rs",
            include_str!("../src/quick_open/tests/goto.rs"),
        ),
        (
            "tests/host.rs",
            include_str!("../src/quick_open/tests/host.rs"),
        ),
    ];
    for (name, src) in tests {
        let lines = src.lines().count();
        assert!(
            lines <= 400,
            "quick_open/{name} 有 {lines} 行，超测试预算 400——按档位拆用例文件"
        );
    }
}

/// 契约 16：布局锁定必须真的落到 `DockArea`，不能只改 Shared / 存档。
///
/// 2026-10 那次"分割线不能拖动"的排查把 render 里的同步整块注释掉了，
/// 于是状态栏锁按钮与设置页「锁定布局」都变成只改图标和设置值——Dock 从没锁过。
/// 而 `DockArea::set_locked` 自己同值早退、文档写明"Resizing stays available"，
/// 根本不是拖不动的原因。这条契约守住那一行别再被注释回去。
#[test]
fn layout_lock_is_applied_to_the_dock_not_only_stored() {
    let src = include_str!("../src/view/render.rs");
    let applied = src.lines().any(|line| {
        let code = line.trim_start();
        !code.starts_with("//") && code.contains("set_locked(settings_locked")
    });
    assert!(
        applied,
        "render 里必须保留未注释的 `DockArea::set_locked(settings_locked, …)`：\
         否则锁按钮与设置项都只改状态不落 Dock（2026-10 的旧病）"
    );
}

/// 递归收集 `src/<rel>` 下的全部 `.rs` 文件（返回相对 `src/` 的路径，`/` 分隔）。
fn scan_rs_sources(rel: &str) -> Vec<String> {
    fn walk(dir: &std::path::Path, base: &std::path::Path, out: &mut Vec<String>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, base, out);
            } else if path.extension().and_then(|ext| ext.to_str()) == Some("rs") {
                let rel = path.strip_prefix(base).expect("已在 base 前缀约束下");
                out.push(rel.to_string_lossy().replace('\\', "/"));
            }
        }
    }

    let base = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut out = Vec::new();
    walk(&base.join(rel), &base, &mut out);
    out.sort();
    out
}
