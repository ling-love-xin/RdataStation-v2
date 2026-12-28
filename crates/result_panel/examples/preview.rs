//! 结果集面板的**独立预览窗口**（不依赖 workbench / editor / settings）。
//!
//! 为什么要它：结果集 UI（筛选条 · 结果工具条 · 网格 · 状态栏 · 右侧辅助栏）的调校
//! 主要靠肉眼比对 DBeaver，而整台工作台启动慢、还要过解锁窗与设置装配。这个 example
//! 只装一块面板 + 一份造出来的结果，`cargo run` 直接出窗口，改完重编即可。
//!
//! 装配路径与 `src/panel/tests.rs::panel_harness` 同源（生产入口，不是另造一套）：
//! `ResultPanel::new` → `set_grids` → `sync`（宿主投影入口）→ `render`。
//!
//! 运行（target 名带 crate 前缀：三个 crate 的预览文件同名，cargo 只按 target 名出文件）：
//! ```powershell
//! cargo run -p rds-result-panel --example result-panel-preview
//! ```
//!
//! 宿主职责的占位：真实宿主会把 [`ResultActionQueue`] 里的动作分派给执行引擎（重查 /
//! 取段 / 导出 / 打开设置…）。预览没有执行引擎，这类请求只打到 stderr；纯面板视图状态
//! （右栏页签、侧栏开合、布局方向、最大化/还原）则在本文件直接落地，保证肉眼验收链路可用。

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Root;
use gpui_kit::component::table::TableState;
// 与 lib 内同范式：glob 引入 `div` / 尺寸助手 / `AnyView` 等（非测试模块，不会与
// `#[gpui_kit::test]` 的宏冲突）
use gpui_kit::*;
use rds_result_panel::grid::{ResultGridDelegate, ResultStatus, ResultToolbar, SelectionStatPrefs};
use rds_result_panel::panel::{ExportCtx, GridPayload, ResultPanel, ResultSyncInput};
use rds_result_panel::ports::{ResultActionQueue, ResultRequest};
use rds_result_panel::store::ColumnType;
use rds_result_panel::store::RowSource;
use workbench_shell::window_title::{WindowTitleBar, window_options};

const PREVIEW_TITLE: &str = "RdataStation · 结果集预览";

/// 预览窗口的宿主：只做两件事——把面板渲染出来、把面板发出的动作从队列里取走。
struct PreviewHost {
    panel: Entity<ResultPanel>,
    queue: ResultActionQueue,
    /// 面板动作订阅（`observe` 的守卫：掉了就解订，动作不再被消费）
    _actions_sub: Option<Subscription>,
}

impl PreviewHost {
    fn new(
        panel: Entity<ResultPanel>,
        queue: ResultActionQueue,
        cx: &mut gpui_kit::Context<Self>,
    ) -> Self {
        // 真实宿主在同一处 drain + 分派；预览里只对「纯 UI 态」的请求做本地落地。
        //
        // 分工（2026-11-25 调整）：
        // - `observe` 只负责「有动作了 → 请求重绘」。不能在回调里直接 `panel.update`：
        //   面板 notify → 宿主 notify → 重渲染 会滚成同一 effect cycle 的同步递归（实测爆栈）。
        // - 真正的 drain + 分派放到 `render`：那里才有 `&mut Window`，而「自定义...」配置对话框
        //   要 `open_auto_refresh_config(window, cx)`（回填输入框 + 交焦点）。
        let actions_sub = cx.observe(&panel, |host, _, cx| {
            if !host.queue.is_empty() {
                cx.notify();
            }
        });
        Self {
            panel,
            queue,
            _actions_sub: Some(actions_sub),
        }
    }
}

impl Render for PreviewHost {
    fn render(
        &mut self,
        window: &mut Window,
        cx: &mut gpui_kit::Context<Self>,
    ) -> impl IntoElement {
        // drain + 分派（见 `Self::new` 的分工注释）
        let actions = self.queue.drain();
        for action in &actions {
            match action {
                // 自动刷新菜单：只改面板态（真机里定时重跑在面板侧，执行是宿主的事）
                ResultRequest::SetAutoRefresh {
                    enabled,
                    interval_secs,
                } => {
                    let (enabled, secs) = (*enabled, *interval_secs);
                    self.panel
                        .update(cx, |p, cx| p.set_auto_refresh(enabled, secs, cx));
                }
                // 「自定义...」：面板内配置浮层（真值 `AutoRefreshConfigDialog`）
                ResultRequest::ConfigureAutoRefresh => {
                    self.panel
                        .update(cx, |p, cx| p.open_auto_refresh_config(window, cx));
                }
                ResultRequest::SetAutoRefreshStopOnError(on) => {
                    let on = *on;
                    self.panel
                        .update(cx, |p, cx| p.set_auto_refresh_stop_on_error(on, cx));
                }
                ResultRequest::ApplyAutoRefreshSettings => {
                    self.panel
                        .update(cx, |p, cx| p.apply_auto_refresh_settings(window, cx));
                }
                ResultRequest::CloseAutoRefreshConfig => {
                    self.panel
                        .update(cx, |p, cx| p.close_auto_refresh_config(window, cx));
                }
                // 【复制列名】清单多选集合 + 「选项」浮层两出口（真值 `CopyConfigDialog`）
                ResultRequest::CopyColumnNames { names } => {
                    let names = names.clone();
                    let _ = self
                        .panel
                        .update(cx, |p, cx| p.copy_column_names_from_list(names, window, cx));
                }
                ResultRequest::ApplyCopyNamesOptions => {
                    self.panel
                        .update(cx, |p, cx| p.apply_copy_names_options(window, cx));
                }
                ResultRequest::CloseCopyNamesOptions => {
                    self.panel
                        .update(cx, |p, cx| p.close_copy_names_options(window, cx));
                }
                ResultRequest::SetRightTab(tab) => {
                    self.panel.update(cx, |p, cx| p.set_right_tab(*tab, cx));
                }
                ResultRequest::ToggleRightTab(tab) => {
                    self.panel.update(cx, |p, cx| p.toggle_right_tab(*tab, cx));
                }
                ResultRequest::CloseRightTab(tab) => {
                    self.panel.update(cx, |p, cx| p.close_right_tab(*tab, cx));
                }
                ResultRequest::MoveRightTab { from, to } => {
                    self.panel
                        .update(cx, |p, cx| p.move_right_tab(*from, *to, cx));
                }
                ResultRequest::OpenRightTab(tab) => {
                    self.panel.update(cx, |p, cx| p.open_right_tab(*tab, cx));
                }
                ResultRequest::ToggleValueSidebar => {
                    self.panel.update(cx, |p, cx| p.toggle_value_sidebar(cx));
                }
                ResultRequest::SetPanelsVisible(visible) => {
                    self.panel
                        .update(cx, |p, cx| p.set_panels_visible(*visible, cx));
                }
                ResultRequest::ToggleLeftSidebar => {
                    self.panel.update(cx, |p, cx| p.toggle_left_sidebar(cx));
                }
                ResultRequest::ResizeRightSidebar(delta) => {
                    self.panel
                        .update(cx, |p, cx| p.resize_right_sidebar(*delta as f32, cx));
                }
                ResultRequest::EndResizeRightSidebar => {
                    // 预览不接设置持久化；只需结束拖拽态并触发重绘。
                    self.panel
                        .update(cx, |p, cx| p.end_right_sidebar_resize(cx));
                }
                ResultRequest::ToggleVerticalLayout => {
                    self.panel.update(cx, |p, cx| p.toggle_vertical_layout(cx));
                }
                ResultRequest::TogglePanelMaximize => {
                    self.panel.update(cx, |p, cx| p.toggle_panel_maximize(cx));
                }
                ResultRequest::ToggleTranspose => {
                    self.panel.update(cx, |p, cx| p.toggle_transpose(cx));
                }
                ResultRequest::ToggleFilterExpand => {
                    self.panel.update(cx, |p, cx| p.toggle_filter_expand(cx));
                }
                ResultRequest::EnterEngine => {
                    self.panel.update(cx, |p, cx| {
                        p.set_notice(
                            Some(
                                "预览未接项目分析库；生产环境会打开命名表与注释对话框。"
                                    .to_string(),
                            ),
                            cx,
                        );
                    });
                }
                ResultRequest::RequestInsightResultSet => {
                    self.panel.update(cx, |p, cx| {
                        p.set_notice(
                            Some(
                                "预览未接洞察工作台；生产环境会先写入 rds_tmp 取样表再打开洞察。"
                                    .to_string(),
                            ),
                            cx,
                        );
                    });
                }
                ResultRequest::CompareComingSoon => {
                    self.panel.update(cx, |p, cx| {
                        p.set_notice(
                            Some(
                                "集合对比窗口将在后续版本提供；当前不进入旧双栏模式。".to_string(),
                            ),
                            cx,
                        );
                    });
                }
                ResultRequest::OpenSqlInEditor => {
                    self.panel.update(cx, |p, cx| {
                        p.set_sql_popup(false, cx);
                        p.set_notice(
                            Some(
                                "预览未接编辑器 Tab；生产环境会新建查询并预填 SQL（不自动执行）。"
                                    .to_string(),
                            ),
                            cx,
                        );
                    });
                }
                ResultRequest::ApplyFilter(value) => {
                    let value = value.clone();
                    self.panel.update(cx, |p, cx| {
                        p.apply_filter_from_history(&value, window, cx);
                    });
                }
                ResultRequest::RunFilterAsQuery => {
                    self.panel.update(cx, |p, cx| {
                        p.mark_filter_submitted();
                        p.set_notice(
                            Some(
                                "预览未接数据库连接；生产环境会基于原始 SQL 重查源库。".to_string(),
                            ),
                            cx,
                        );
                    });
                }
                ResultRequest::ClearFilterAndOrdering => {
                    self.panel.update(cx, |p, cx| {
                        p.clear_filter_and_ordering(window, cx);
                        p.set_notice(
                            Some(
                                "预览只清空面板筛选状态；生产环境会用原始 SQL 重新查询。"
                                    .to_string(),
                            ),
                            cx,
                        );
                    });
                }
                _ => {}
            }
        }
        if !actions.is_empty() {
            eprintln!("[preview] 宿主收到 {} 个动作：{actions:?}", actions.len());
        }
        let background = cx.theme().colors.background;
        // `ResultPanel` 没有标准 `Render`（自定义 `render(&self, cx)`，宿主手动调）。
        // 预览根仍要挂真实窗口标题栏：`TitleBar` 负责拖拽、双击缩放和 Windows 窗口按钮，
        // 否则 `TitleBar::window_options()` 隐藏系统标题栏后窗口会没有可管理的标题区域。
        let panel = self.panel.read(cx).render(cx);
        div()
            .size_full()
            .v_flex()
            .bg(background)
            .child(WindowTitleBar::new(PREVIEW_TITLE))
            .child(div().flex_1().min_h_0().child(panel))
    }
}

/// 造一份结果：8 行 8 列，覆盖数字 / 文本 / NULL / 时间 / 数组 / JSON 几种渲染档
fn demo_payload() -> GridPayload {
    // 【2026-11-26 用户诉求】加数组 / 嵌套 JSON / 顶层数组三列，用来验「值查看器能不能展开」：
    // - `tags text[]`：Postgres 数组字面量（`{vip,trial}` / `{}` / `{vip,trial,churn-risk}`）——
    //   刀1 起 `text[]` 落 `ColumnKind::Array`：网格里收起态是 `▶ 首值 [+N-1]`、点三角
    //   展开成子行（`1.1` / `1.2` …），值查看器走 PG 解析器建集合树；
    // - `attrs jsonb`：对象套对象 + 数组 + 布尔 + null + 浮点（三层，树展开才有意义）；
    // - `events jsonb`：**顶层数组**（元素是对象，部分元素里还有嵌套数组）。
    let columns = vec![
        "id".to_string(),
        "customer".to_string(),
        "amount".to_string(),
        "created_at".to_string(),
        "tags".to_string(),
        "attrs".to_string(),
        "events".to_string(),
        "payload".to_string(),
    ];
    let rows: Vec<Vec<String>> = vec![
        vec!["1".into(), "张三".into(), "1234.50".into(), "2026-11-25 09:12:03".into(), "{vip,trial}".into(), r#"{"level":3,"prefs":{"theme":"dark","lang":"zh-CN"},"tags":["a","b"],"flags":{"beta":true,"rate":0.42}}"#.into(), r#"[{"type":"view","ts":"2026-11-25 09:10:00"},{"type":"buy","items":[{"sku":"A1","qty":2},{"sku":"B7","qty":1}],"total":148.6}]"#.into(), r#"{"k":"v"}"#.into()],
        vec!["2".into(), "李四".into(), "NULL".into(), "2026-11-24 18:40:11".into(), "{}".into(), r#"{"level":1,"prefs":{},"tags":[],"flags":{"beta":false,"rate":null}}"#.into(), "[]".into(), "{}".into()],
        vec!["3".into(), "王五".into(), "99.00".into(), "2026-11-24 11:02:55".into(), "{vip}".into(), r#"{"level":2,"prefs":{"theme":"light","lang":"en-US","timezone":"Asia/Shanghai"},"tags":["vip","long-term"],"flags":{"beta":true,"rate":1.25}}"#.into(), r#"[{"type":"login"}]"#.into(), "NULL".into()],
        vec!["4".into(), "赵六".into(), "0.00".into(), "2026-11-23 22:31:07".into(), "{trial}".into(), r#"{"level":0,"prefs":{"theme":"system"},"tags":["new"],"flags":{"beta":false,"rate":0}}"#.into(), r#"[{"type":"signup","source":{"channel":"web","utm":"spring"}}]"#.into(), r#"{"a":[1,2,3]}"#.into()],
        vec!["5".into(), "孙七".into(), "-12.30".into(), "2026-11-23 08:15:42".into(), "{vip,trial,churn-risk}".into(), r#"{"level":4,"prefs":{"theme":"dark","lang":"zh-CN","density":"compact"},"tags":["a","b","c"],"flags":{"beta":true,"rate":0.98}}"#.into(), r#"[{"type":"refund","reason":"破损"},{"type":"view"}]"#.into(), "{}".into()],
        vec!["6".into(), "周八".into(), "88888.88".into(), "2026-11-22 14:09:30".into(), "{vip}".into(), r#"{"level":5,"prefs":{"theme":"light"},"tags":[],"flags":{"beta":true,"rate":1}}"#.into(), r#"[{"type":"view"},{"type":"view"},{"type":"buy","total":88888.88}]"#.into(), "NULL".into()],
        vec!["7".into(), "吴九".into(), "12.00".into(), "2026-11-21 16:55:18".into(), "{}".into(), r#"{"level":1,"prefs":{"lang":"zh-CN"},"tags":["short"],"flags":{"beta":false,"rate":0.1}}"#.into(), "[]".into(), r#"{"k":"长文本"}"#.into()],
        vec!["8".into(), "郑十".into(), "3.14".into(), "2026-11-20 07:03:59".into(), "{vip,beta}".into(), r#"{"level":2,"prefs":{"theme":"dark"},"tags":["pi"],"flags":{"beta":true,"rate":3.14}}"#.into(), r#"[{"type":"refund","reason":"尺码不合适"}]"#.into(), "{}".into()],
    ];
    GridPayload {
        columns,
        source: RowSource::memory(rows.into()),
        // 演示数据里没有真值来源：网格按文本判据画 NULL
        nulls: ::shared::NullBits::Unknown,
        column_types: vec![
            Some(ColumnType::parse("bigint")),
            Some(ColumnType::parse("text")),
            Some(ColumnType::parse("numeric(10,2)")),
            Some(ColumnType::parse("timestamp")),
            Some(ColumnType::parse("text[]")),
            Some(ColumnType::parse("jsonb")),
            Some(ColumnType::parse("jsonb")),
            Some(ColumnType::parse("jsonb")),
        ],
        table: Some("public.orders".to_string()),
        annotations: vec![None; 8],
        server_sort: Some(("id".to_string(), false)),
        // 事实帧 / 本地叠加层属可选加速档，预览不摆
        fact: None,
        local: None,
    }
}

/// 造一份宿主投影（真值：生产里由 editor 的 sync 路径算好后交进来）
fn demo_input() -> ResultSyncInput {
    let sql = "select id, customer, amount, created_at, tags, attrs, events, payload from public.orders order by id".to_string();
    ResultSyncInput {
        active: 0,
        notice: Some("预览窗口：数据是造的，动作用不到执行引擎（只打印到控制台）".to_string()),
        toolbar: Some(ResultToolbar {
            rows: Some(8),
            // 演示「数过总行数」的截断态：状态栏会摆成 `行数 8 / 共 12,345`
            actual_rows: Some(12345),
            affected_rows: None,
            failed: false,
            elapsed_ms: Some(1200),
            connection: Some("●P·orders".to_string()),
            lineage: Some("原查询".to_string()),
            filtered: None,
            fact_tier: None,
            fact_bytes: 0,
            sql: Some(sql.clone()),
        }),
        status: Some(ResultStatus {
            total_rows: 8,
            selected_row: Some(3),
            selected_cell: Some("李四".to_string()),
            truncated_hint: None,
            spill_hint: None,
            // 「还有下一段」：状态栏摆「取下一段 / 取全部」，总数显示成 `8+`
            has_more: true,
            selected_rows: 1,
            selected_columns: 1,
            selected_cells: 1,
        }),
        grid: Some(demo_payload()),
        empty: String::new(),
        error_card: None,
        script_card: None,
        sql: Some(sql.clone()),
        origin_sql: Some(sql.clone()),
        can_copy: true,
        is_analysis: false,
        channel: Default::default(),
        editable: false,
        dirty: Vec::new(),
        edits: Vec::new(),
        conflict: Vec::new(),
        stale: Vec::new(),
        has_more: true,
        loading_more: false,
        insight_available: true,
        pending_changes: 0,
        committing: false,
        can_undo: false,
        can_redo: false,
        analysis_items: Vec::new(),
        export_ctx: Some(ExportCtx {
            connection: Some("P·orders".to_string()),
            entry_sql: Some((sql, 0)),
            rows_text: "已抓取 8 行".to_string(),
            has_more: true,
            key: None,
        }),
    }
}

/// 分段开关（爆栈诊断 / 浮层目视用，正常跑不需要设）：`1` = 空窗口，`2` = 只渲染面板（不订阅），
/// `4` = 完整宿主 + 自动打开「自动刷新配置」浮层（验浮层渲染链 / render 期 drain，
/// 不会自动弹，只在这个变量下弹），`5` = 完整宿主 + 直接走一次「复制列名」命令
/// （无焦点格 → 全部 8 个可见列 → 多列 → 弹「选项」对话框），其余 = 完整宿主。
/// 一次编译、多次运行即可判「问题在框架层还是面板层」。
fn stage() -> u8 {
    std::env::var("PREVIEW_STAGE")
        .ok()
        .and_then(|v| v.parse::<u8>().ok())
        .unwrap_or(3)
}

/// 空窗口：只验 `application + Root + TitleBar` 这条框架链
struct Blank;

impl Render for Blank {
    fn render(
        &mut self,
        _window: &mut Window,
        _cx: &mut gpui_kit::Context<Self>,
    ) -> impl IntoElement {
        gpui_kit::div().size_full().child("blank")
    }
}

/// 只转发面板渲染、**不**订阅面板：验「面板自身渲染」是否可收敛
struct PanelOnly {
    panel: Entity<ResultPanel>,
}

impl Render for PanelOnly {
    fn render(
        &mut self,
        _window: &mut Window,
        cx: &mut gpui_kit::Context<Self>,
    ) -> impl IntoElement {
        self.panel.read(cx).render(cx)
    }
}

fn main() {
    // Windows 主线程默认 1 MiB 栈，而这条渲染链在 debug 构建下递归很深（与 app 的
    // 现象完全一致，见 `crates/app/src/main.rs:109-125` 的同类注释）：直接在主线程
    // 跑会以 `thread 'main' has overflowed its stack` 崩掉。照 app 的做法把 UI 主循环
    // 放到专用大栈线程；`RDS_UI_STACK_MB` 可覆盖（诊断用）。
    let stack_mb = std::env::var("RDS_UI_STACK_MB")
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|mb| *mb >= 16)
        .unwrap_or(64);
    let handle = std::thread::Builder::new()
        .name("rds-preview-main".to_string())
        .stack_size(stack_mb * 1024 * 1024)
        .spawn(run_preview)
        .expect("failed to spawn preview main thread");
    if let Err(e) = handle.join() {
        eprintln!("[preview] 主线程异常退出: {e:?}");
        std::process::exit(1);
    }
}

fn run_preview() {
    gpui_kit::application()
        // 图标 / 字体资产：组件库内置全量（Lucide 图标 + 默认字体）
        .with_assets(gpui_kit::assets::AllAssets)
        .run(|cx| {
            gpui_kit::init(cx);
            // 语言：与工作台同一套（`shared::i18n` 默认即 Zh，`tr()` 直出中文原文）。
            // 组件库自带文案（Empty / Dialog / Select 占位…）走另一套 rust-i18n，
            // 不设会一直停在 fallback `en`，中文界面里蹦出 "No data"，故一并同步。
            shared::i18n::set_locale(shared::i18n::Locale::Zh);
            gpui_kit::component::set_locale(shared::i18n::Locale::Zh.component_code());
            // 主题：`gpui_kit::init` 已装默认主题；明暗跟随系统外观（预览不接设置服务）。
            // 初始尺寸给足结果集四行骨架；最小尺寸防止标题栏/筛选条被压到不可操作。
            let mut options = window_options(PREVIEW_TITLE);
            options.window_bounds = Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(1280.), px(820.)),
                cx,
            )));
            options.window_min_size = Some(size(px(960.), px(600.)));
            let stage = stage();
            eprintln!("[preview] stage={stage}");
            // 0.13：`open_window` 返回 `Task<Result<WindowHandle>>`，预览窗不持句柄，
            // detach 即可；失败记日志（原先 `expect` 会 panic）。
            let opened = cx.open_window(options, move |window, cx| {
                let view: gpui_kit::AnyView = if stage == 1 {
                    cx.new(|_| Blank).into()
                } else {
                    let queue = ResultActionQueue::new();
                    let panel = cx.new(|cx| ResultPanel::new(window, cx, queue.clone()));
                    // 网格与分组页网格：生产里由编辑器构造期建好交进来（面板只持有渲染 / 投影）
                    let grid: Entity<TableState<ResultGridDelegate>> =
                        cx.new(|cx| TableState::new(ResultGridDelegate::default(), window, cx));
                    let group_grid: Entity<TableState<ResultGridDelegate>> = cx.new(|cx| {
                        TableState::new(ResultGridDelegate::empty("尚未分组重查"), window, cx)
                    });
                    // 宿主投影：走生产入口 `sync`（不是逐个字段塞），保证预览与真机同一条路径
                    let input = demo_input();
                    // 自检：把投影里的列 / 行数打到 stderr，肉眼比对前先确认数据真的进来了
                    // （8 列：id / customer / amount / created_at / tags / attrs / events / payload）
                    if let Some(grid) = input.grid.as_ref() {
                        eprintln!(
                            "[preview] demo columns={} rows={}",
                            grid.columns.len(),
                            grid.source.len()
                        );
                    }
                    panel.update(cx, |p, cx| {
                        p.set_grids(grid.clone(), Some(group_grid), window, cx);
                        grid.update(cx, |state, _cx| {
                            state.delegate_mut().set_enter_engine_ready(true);
                        });
                        p.sync(cx, input);
                        // 选中统计三项出厂全关（DBeaver 默认），预览打开「行数 + 单元格数」
                        // 以便看到状态栏那一段的排布
                        p.set_selection_stat_prefs(
                            SelectionStatPrefs {
                                rows: true,
                                columns: false,
                                cells: true,
                            },
                            cx,
                        );
                    });
                    // 队列的宿主侧：拿到面板弱引用，按钮 notify 才能传到宿主
                    panel.read(cx).queue().set_panel(panel.downgrade());
                    // stage 4：自动打开「自动刷新配置」浮层（验证浮层渲染链 + render 期 drain
                    // 不死循环；默认不弹，只在设了 `PREVIEW_STAGE=4` 时弹）
                    if stage == 4 {
                        panel.update(cx, |p, cx| p.open_auto_refresh_config(window, cx));
                    }
                    // stage 5：直接走一次「复制列名」（真值 `CMD_COPY_COLUMN_NAMES`）。
                    // 预览出厂没有当前格 → 拿全部 8 个可见列 → 多列 → 打开「选项」浮层
                    // （单列不弹；想验单列可在网格里点一格再用键位）。
                    if stage == 5 {
                        let outcome = panel.update(cx, |p, cx| p.copy_column_names(window, cx));
                        eprintln!("[preview] copy_column_names -> {outcome:?}");
                    }
                    if stage == 2 {
                        cx.new(|_| PanelOnly {
                            panel: panel.clone(),
                        })
                        .into()
                    } else {
                        let host = cx.new(|cx| PreviewHost::new(panel, queue, cx));
                        host.into()
                    }
                };
                // 窗口第一层必须是 Root（`Root::new` 的第 3 参是 `Context<Root>`，故再包一层 `cx.new`）
                cx.new(|cx| Root::new(view, window, cx))
            });
            cx.spawn(async move |_cx| {
                if let Err(err) = opened.await {
                    eprintln!("[preview] 预览窗口创建失败: {err}");
                }
            })
            .detach();
        });
}
