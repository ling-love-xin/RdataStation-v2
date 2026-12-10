//! 弹窗域（`panel/` 第五块）：结果集六个浮层全部走窗口级 `Dialog`（`WindowExt::open_dialog`）。

use shared::i18n::tr;
use gpui_kit::assets::IconName;
use gpui_kit::base::Disableable as _;
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _, DropdownButton};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputState, Textarea};
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::separator::Separator;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::toolbar::Toolbar;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, WindowExt as _};
use gpui_kit::*;

// 【B5】事实帧只读句柄随网格投影进 delegate（列式统计 / 原生数值排序交互派生时读取）

use super::data::ResultPanel;
use crate::ports::{FilterSettingsTab, ResultRequest};
use crate::ui;

impl ResultPanel {
    /// 【2026-10-28 微调】SQL 全文本对话框（原始 SQL / 生成 DDL 共用一个呈现层）
    ///
    /// 对齐 DBeaver `ViewSQLDialog`（`ResultSetViewer.showSQLDialog` 家族：把当前结果的来源 SQL
    /// 放进只读文本区弹出来看）。本仓此前是面板内 absolute 遮罩卡片，现为窗口级 `Dialog`。
    ///
    /// 【弹层迁移刀 7】口径同前几刀：整窗覆盖、`.overlay_closable(false)`（关闭只走 ✕ / `ESC`）、
    /// `ESC` 交给层的 `keyboard`、宽度保原值 680px（`RESULT_SQL_DIALOG_WIDTH × 16.0`，组件默认 448px）。
    /// 正文只读 `Textarea` 高 360px（原值），超长内容由层的正文区滚动接管；
    /// 来源行（血缘 + 连接）挪到标题下方一行，选择器名沿用 `-lineage`。
    pub(crate) fn open_sql_preview_dialog(&self, window: &mut Window, cx: &mut Context<Self>) {
        let panel = cx.weak_entity();
        let on_close_panel = panel.clone();
        window.open_dialog(cx, move |dialog, _window, cx| {
            // builder 是 `Fn`（每帧重跑）：捕获的句柄必须在本帧重新 clone 出去
            let panel = panel.clone();
            let on_close_panel = on_close_panel.clone();
            let theme = cx.theme();
            let Some(panel) = panel.upgrade() else {
                // 面板已经没了：不再画内容（层随后会随窗口一起收）
                return dialog;
            };
            let (title, lineage, textarea) = {
                let read = panel.read(cx);
                // 标题：优先级 title（生成 DDL 时是自定文案）→ 「原始 SQL」
                let title: SharedString = read
                    .sql_dialog_title
                    .clone()
                    .unwrap_or_else(|| "原始 SQL".into());
                // 来源行：血缘 + 连接（工具栏投影；没有就整段缺席，不编）
                let lineage: Option<SharedString> = read.toolbar.as_ref().and_then(|toolbar| {
                    let lineage = toolbar.lineage.as_deref()?;
                    let connection = toolbar.connection.as_deref();
                    let text = match connection {
                        Some(connection) => format!("来自{lineage} · {connection}"),
                        None => format!("来自{lineage}"),
                    };
                    Some(SharedString::from(text))
                });
                (title, lineage, read.sql_textarea.clone())
            };
            dialog
                .title(
                    div()
                        .v_flex()
                        .gap_1()
                        .min_w_0()
                        .child(div().text_sm().child(title))
                        .children(lineage.map(|text| {
                            div()
                                .text_xs()
                                .text_color(theme.colors.muted_foreground)
                                .text_ellipsis()
                                .overflow_hidden()
                                .debug_selector(|| {
                                    "editor-result-sql-dialog-lineage".to_string()
                                })
                                .child(text)
                        })),
                )
                // 宽度保原值（680px）
                .w(px(ui::RESULT_SQL_DIALOG_WIDTH * 16.0))
                .overlay_closable(false)
                // ✕ / `ESC` 走组件 `on_close`（不经过面板出口），这里回收开关与标题
                .on_close(move |_, _window, cx| {
                    if let Some(panel) = on_close_panel.upgrade() {
                        panel.update(cx, |panel, cx| {
                            if panel.sql_dialog_open {
                                panel.sql_dialog_open = false;
                                panel.sql_dialog_title = None;
                                cx.notify();
                            }
                        });
                    }
                })
                .child(
                    div()
                        .min_h_0()
                        // 选择器沿用迁移前的名字：用例按 id 找这一段
                        .debug_selector(|| "editor-result-sql-dialog-card".to_string())
                        .child(textarea.map_or_else(
                            || {
                                div()
                                    .p_4()
                                    .text_color(theme.colors.muted_foreground)
                                    .child(tr("（无 SQL）"))
                                    .into_any_element()
                            },
                            |ta| {
                                Textarea::new(&ta)
                                    .readonly(true)
                                    .h(px(360.))
                                    .into_any_element()
                            },
                        )),
                )
        });
    }

    /// 【第 75 批】「跳转到列」对话框（DBeaver `CMD_GO_TO_COLUMN` → `askForColumnToGo`，
    /// `ResultSetHandlerMain:526-534 / 762-849`；标题文案取自 `bundle_zh.properties:252-253`
    /// 「跳转到列」）。
    ///
    /// **有意差异**（三处，都是为了本仓输入组件的能力边界）：
    /// 1. 上游是 `InputDialog`（模态窗口），本仓【弹层迁移刀 4】已对齐到窗口级 `Dialog`；
    /// 2. 上游预填当前属性名且默认全选，本仓把当前列名放 placeholder（`InputState`
    ///    没有 `select_all`，预填后敲字会拼成误值）；
    /// 3. 上游带后缀匹配的内容补全（`ContentAssistUtils.installContentProposal`，
    ///    `:836-845`），本仓 `InputState` 无补全通道——留待输入组件补齐。
    ///
    /// 提交路径与 Enter 同一条终点：这里只入队 `SubmitGotoColumn`，宿主拿 window 后调
    /// `ResultPanel::submit_goto_column`（解析 / 报错 / 焦点回收都在那边）。
    ///
    /// 【弹层迁移刀 4】口径同刀 1 / 刀 3：整窗覆盖、`.overlay_closable(false)`（取消 / Esc / ✕
    /// 三路同一出口）、`ESC` 交给层的 `keyboard`、宽度保原值 384px
    /// （原卡片 `RESULT_GOTO_COLUMN_WIDTH × 16.0`，组件默认 448px）。
    /// 输入框实体在面板构造期就存在（`data.rs:271`），builder 只每帧 clone 句柄、读实时
    /// 错误行与列数；关闭时由 `on_close` 回收开关与错误行，并把焦点还回网格
    /// （否则 ✕ 之后焦点留在已收起的输入框上，网格键位全部失效）。
    pub(crate) fn open_goto_column_dialog(&self, window: &mut Window, cx: &mut Context<Self>) {
        let panel = cx.weak_entity();
        let on_close_panel = panel.clone();
        let close_queue = self.queue.clone();
        let submit_queue = self.queue.clone();
        window.open_dialog(cx, move |dialog, _window, cx| {
            // builder 是 `Fn`（每帧重跑）：捕获的句柄必须在本帧重新 clone 出去
            let panel = panel.clone();
            let on_close_panel = on_close_panel.clone();
            let close_queue = close_queue.clone();
            let submit_queue = submit_queue.clone();
            let theme = cx.theme();
            let Some(panel) = panel.upgrade() else {
                // 面板已经没了：不再画内容（层随后会随窗口一起收）
                return dialog;
            };
            let (columns, error, input) = {
                let read = panel.read(cx);
                (
                    read.grid.read(cx).delegate().columns().len(),
                    read.goto_column_error.clone(),
                    read.goto_column_input.clone(),
                )
            };
            dialog
                .title(div().text_sm().child(tr("跳转到列")))
                // 宽度保原值（384px）
                .w(px(ui::RESULT_GOTO_COLUMN_WIDTH * 16.0))
                .overlay_closable(false)
                .child(
                    div()
                        .v_flex()
                        .gap_2()
                        // 选择器沿用迁移前的名字：用例按 id 找这一段
                        .debug_selector(|| "editor-result-goto-column-card".to_string())
                        // 正文：输入框 + 错误行 + 口径提示
                        .child(
                            div()
                                .v_flex()
                                .gap_2()
                                .debug_selector(|| "editor-result-goto-column-body".to_string())
                                .child(Input::new(&input).small())
                                .children(error.map(|error| {
                                    div()
                                        .text_xs()
                                        .text_color(theme.colors.danger)
                                        .debug_selector(|| {
                                            "editor-result-goto-column-error".to_string()
                                        })
                                        .child(error)
                                }))
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme.colors.muted_foreground)
                                        .child(SharedString::from(format!(
                                            "共 {columns} 列；列名不区分大小写，也可输入从 1 起的序号。"
                                        ))),
                                ),
                        )
                        // 页脚：口径提示 + 取消 / 跳转
                        .child(
                            div()
                                .h_flex()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_xs()
                                        .text_color(theme.colors.muted_foreground)
                                        .child(tr("跳转后保持当前行，只横向滚到该列。")),
                                )
                                .child(
                                    Button::new("editor-result-goto-column-cancel")
                                        .ghost()
                                        .small()
                                        .label(tr("取消"))
                                        .debug_selector(|| {
                                            "editor-result-goto-column-cancel".to_string()
                                        })
                                        .on_click(move |_, _window, app| {
                                            close_queue
                                                .request(ResultRequest::CloseGotoColumn, app);
                                        }),
                                )
                                .child(
                                    Button::new("editor-result-goto-column-go")
                                        .primary()
                                        .small()
                                        .label(tr("跳转"))
                                        .debug_selector(|| {
                                            "editor-result-goto-column-go".to_string()
                                        })
                                        .on_click(move |_, _window, app| {
                                            submit_queue
                                                .request(ResultRequest::SubmitGotoColumn, app);
                                        }),
                                ),
                        ),
                )
                .on_close(move |_, window, cx| {
                    if let Some(panel) = on_close_panel.upgrade() {
                        let handle = panel.update(cx, |panel, cx| {
                            if !panel.goto_column_open {
                                // 走的是面板自己的出口（`close_goto_column` / `submit_goto_column`）：
                                // 它们自己会回焦点，这里不重复
                                return None;
                            }
                            panel.goto_column_open = false;
                            panel.goto_column_error = None;
                            cx.notify();
                            Some(panel.grid.read(cx).focus_handle(cx))
                        });
                        if let Some(handle) = handle {
                            window.focus(&handle, cx);
                        }
                    }
                })
        });
    }

    /// 【第 72 批】「获取全部数据」确认浮层
    /// （DBeaver `CONFIRM_RS_FETCH_ALL`：`ConfirmationDialog.WARNING` + `QUESTION`，
    /// `ResultSetViewer.readAllData:4433-4440`）。
    ///
    /// 文案取自 `bundle_zh.properties:161-162`：
    /// - 标题「读取所有行」；
    /// - 正文「读取结果集中的所有行会会花费大量时间和内存。确定要获取所有行吗？」
    ///
    /// **有意差异**：中文包原文是「会**会**花费」（重复字，上游笔误），本仓写作
    /// 「会花费」。第二段另加一句本仓事实：当前已取多少行——DBeaver 只说「会花时间
    /// 和内存」，用户点下去前其实不知道规模；这里把已抓行数摆出来（0 行也有意义）。
    ///
    /// **落地面已迁移**（弹层迁移第 1 刀）：原「面板内 absolute 遮罩 + 自绘卡片」换成
    /// 组件的窗口级 `Dialog`（台账 §5.10 表一 ①、任务书 `result-panel-overlay-dialogs-taskbook.md`）。
    ///
    /// 逐条口径（与迁移前的差异都记在任务书 §3 / §6，不是随手改）：
    /// - 覆盖范围：面板内 → **整窗**（`open_dialog` 的层铺满窗口并拦背景输入）；
    /// - 背景**不压暗**：组件 `DialogProps::overlay_visible` 默认 `false` 且没有公开 setter，
    ///   遮罩只拦输入不上色（迁移前是 `bg(theme.colors.overlay)`，属已知视觉缺口）；
    /// - 背板点击**不关闭**（`.overlay_closable(false)`，与迁移前一致，避免误点丢确认）；
    /// - `ESC` 交给 `Dialog` 的 `keyboard(true)`（面板根的 interceptor 见活动 dialog 时让路，
    ///   避免两处同时收口）；
    /// - ✕ 用组件自带的 `close_button`（默认开），不再自绘；
    /// - 宽度用组件默认 448px（原自绘卡片也是 448px，数值不变；那条只服务卡片宽的常量已随刀 8 删除），
    ///   内距用组件默认 16px（原来卡片自带 12px 内距，此处按组件口径）。
    ///
    /// `fetch_all_confirm_open` 仍是「是否开着」的唯一权威：任何关闭路径（✕ / `ESC` /
    /// 外部 `close_dialog`）都经 `on_close` 回到这里回收标志。
    pub(crate) fn open_fetch_all_confirm_dialog(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let panel = cx.weak_entity();
        let on_close_panel = panel.clone();
        let cancel_queue = self.queue.clone();
        let go_queue = self.queue.clone();
        window.open_dialog(cx, move |dialog, _window, cx| {
            // builder 是 `Fn`（每次重渲染都会再跑一遍），捕获的句柄必须在本帧重新 clone 出去
            let panel = panel.clone();
            let on_close_panel = on_close_panel.clone();
            let cancel_queue = cancel_queue.clone();
            let go_queue = go_queue.clone();
            let theme = cx.theme();
            // 行数是实时读数：builder 每帧重建，不能把开窗那一刻的旧值搬进来
            let rows = panel
                .upgrade()
                .and_then(|panel| panel.read(cx).status.as_ref().map(|status| status.total_rows));
            dialog
                .title(
                    div()
                        .h_flex()
                        .items_center()
                        .gap_2()
                        .min_w_0()
                        .child(Icon::new(IconName::TriangleAlert).text_color(theme.colors.warning))
                        .child(div().text_sm().child(tr("读取所有行"))),
                )
                .overlay_closable(false)
                .child(
                    div()
                        .v_flex()
                        .gap_2()
                        // 选择器沿用迁移前的名字：用例按 id 找这一段，名字变了等于悄悄改断言
                        .debug_selector(|| "editor-result-fetch-all-confirm-card".to_string())
                        .child(
                            div()
                                .v_flex()
                                .gap_2()
                                .debug_selector(|| {
                                    "editor-result-fetch-all-confirm-body".to_string()
                                })
                                .child(div().text_sm().child(tr(
                                    "读取结果集中的所有行会花费大量时间和内存。",
                                )))
                                .child(div().text_sm().child(tr("确定要获取所有行吗？")))
                                .children(rows.map(|rows| {
                                    div()
                                        .text_xs()
                                        .text_color(theme.colors.muted_foreground)
                                        .debug_selector(|| {
                                            "editor-result-fetch-all-confirm-rows".to_string()
                                        })
                                        .child(SharedString::from(format!(
                                            "当前已取 {rows} 行，新抓到的行会接在后面。"
                                        )))
                                }))
                                // 【取全部确认】「不再询问」：对齐 DBeaver 的
                                // `ConfirmationDialog.toggleMessage`（勾上 + 确定 → 把
                                // `NEVER` 写进 `confirm.CONFIRM_RS_FETCH_ALL`，`:297-352`）。
                                // 只在本帧记账，写盘在「继续」那一下（取消 = 没勾过）。
                                .child({
                                    let panel = panel.clone();
                                    let ticked = panel
                                        .upgrade()
                                        .is_some_and(|panel| panel.read(cx).fetch_all_confirm_dont_ask);
                                    Checkbox::new(ElementId::Name(SharedString::from(
                                        "editor-result-fetch-all-confirm-dont-ask",
                                    )))
                                        .checked(ticked)
                                        .label(tr("以后不再询问"))
                                        .on_click(move |checked, _window, app| {
                                            if let Some(panel) = panel.upgrade() {
                                                let checked = *checked;
                                                panel.update(app, |panel, cx| {
                                                    panel.set_fetch_all_confirm_dont_ask(
                                                        checked, cx,
                                                    )
                                                });
                                            }
                                        })
                                }),
                        )
                        .child(
                            div()
                                .h_flex()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                // 页脚左提示 + 右两颗按钮：`DialogFooter` 是纯右对齐，装不下左侧提示，
                                // 所以这里用普通行交给 `.footer()` 槽
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_xs()
                                        .text_color(theme.colors.muted_foreground)
                                        .child(tr("取数期间切换结果集会取消这次取全部。")),
                                )
                                .child(
                                    Button::new("editor-result-fetch-all-cancel")
                                        .ghost()
                                        .small()
                                        .label(tr("取消"))
                                        .debug_selector(|| {
                                            "editor-result-fetch-all-cancel".to_string()
                                        })
                                        .on_click(move |_, _window, app| {
                                            cancel_queue.request(
                                                ResultRequest::CloseFetchAllConfirm,
                                                app,
                                            );
                                        }),
                                )
                                .child({
                                    // 勾了「不再询问」就先落一次设置，再发真取数：
                                    // 顺序与 DBeaver 一致（先记 `NEVER` 再 `runDataPump`）。
                                    let go_panel = panel.clone();
                                    Button::new("editor-result-fetch-all-go")
                                        .primary()
                                        .small()
                                        .label(tr("继续"))
                                        .debug_selector(|| "editor-result-fetch-all-go".to_string())
                                        .on_click(move |_, _window, app| {
                                            let dont_ask = go_panel
                                                .upgrade()
                                                .is_some_and(|panel| {
                                                    panel.read(app).fetch_all_confirm_dont_ask
                                                });
                                            if dont_ask {
                                                go_queue.request(
                                                    ResultRequest::SetFetchAllConfirm { ask: false },
                                                    app,
                                                );
                                            }
                                            // 「继续」= 确认并关框（DBeaver 按 `YES` 后对话框自行收）
                                            go_queue.request(
                                                ResultRequest::CloseFetchAllConfirm,
                                                app,
                                            );
                                            go_queue.request(ResultRequest::FetchAll, app);
                                        })
                                }),
                        ),
                )
                .on_close(move |_, _window, cx| {
                    if let Some(panel) = on_close_panel.upgrade() {
                        panel.update(cx, |panel, cx| {
                            if panel.fetch_all_confirm_open {
                                panel.fetch_all_confirm_open = false;
                                cx.notify();
                            }
                        });
                    }
                })
        });
    }

    /// 【自动刷新】「自定义...」配置对话框（`AutoRefreshConfigDialog.java:31-79`）。
    ///
    /// 真值是一个独立 `BaseDialog`（标题 `"Auto-refresh configuration"`，图标
    /// `UIIcon.CLOCK_START`），内容区 `createTitledComposite(..., "Settings", 2, FILL_BOTH)`
    /// 里两个控件：
    /// 1. `createLabelSpinner("Interval (sec)", "Auto-refresh interval in seconds", 当前, 1, MAX)`
    ///    —— 只能输正整数；
    /// 2. `createCheckbox("Stop on error", "Stop auto-refresh if error happens", 当前, 2)`。
    ///
    /// 本仓落法（有意差异登记在 `result-panel.md` §9.68）：
    /// - 普通输入框 + 解析兜底（`InputState` 没有 spinner 档；非法输入不覆盖已生效间隔）；
    /// - 标题不带图标（`IconName` 里没有对应 `CLOCK_START` 的项，不拿别的图标顶替）。
    ///
    /// 【弹层迁移刀 3】落地面从面板内浮层换成窗口级 `Dialog`，与刀 1 同一套口径
    /// （`overlay_closable(false)` / `ESC` 交给层 / 宽度保原值 420px / 背板不压暗是组件
    /// `overlay_visible` 无公开 setter 的已知缺口，见任务书 §3.1）。
    /// 输入框实体照旧**在开窗前**建好（`window_ext.rs:58-74` 明写不能在 builder 里建），
    /// builder 只每帧 clone 已有实体；焦点在 `open_auto_refresh_config` 里开完层再交。
    pub(crate) fn open_auto_refresh_config_dialog(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let panel = cx.weak_entity();
        let on_close_panel = panel.clone();
        let close_queue = self.queue.clone();
        let apply_queue = self.queue.clone();
        let toggle_queue = self.queue.clone();
        window.open_dialog(cx, move |dialog, _window, cx| {
            // builder 是 `Fn`：捕获的句柄每帧重新 clone
            let panel = panel.clone();
            let on_close_panel = on_close_panel.clone();
            let close_queue = close_queue.clone();
            let apply_queue = apply_queue.clone();
            let toggle_queue = toggle_queue.clone();
            let Some(panel) = panel.upgrade() else {
                // 面板已经没了：不再画内容（层随后会随窗口一起收）
                return dialog;
            };
            let theme = cx.theme();
            let (current_interval, stop_on_error, interval_input) = {
                let read = panel.read(cx);
                (
                    read.auto_refresh_interval_secs,
                    read.auto_refresh_stop_on_error,
                    read.auto_refresh_interval_input.clone(),
                )
            };
            dialog
                .title(
                    div()
                        .text_sm()
                        .child(crate::auto_refresh::AUTO_REFRESH_CONFIG_TITLE),
                )
                // 宽度保原值（原来是卡片 `w(px(420.))`，组件默认 448px）
                .w(px(420.))
                .overlay_closable(false)
                // 内容：带框「设置」分组（真值 `createTitledComposite`）
                // `-card` 选择器挂在正文块上：原卡片壳随迁移删除，用例仍按这个名字找这一段
                .child(
                    div()
                        .v_flex()
                        .gap_2()
                        .p_2()
                        .rounded_sm()
                        .border_1()
                        .border_color(theme.colors.border)
                        // 一个元素只能挂一个 debug_selector（后写覆盖前写），
                        // 所以这里只留 `-card`（用例按这个名字找整段正文）
                        .debug_selector(|| "editor-result-auto-refresh-config-card".to_string())
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.colors.muted_foreground)
                                .child(crate::auto_refresh::AUTO_REFRESH_CONFIG_GROUP),
                        )
                        // 间隔行：label + 输入框 + 说明
                        .child(
                            div()
                                .h_flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    div().w(rems(6.)).text_sm().child(
                                        crate::auto_refresh::AUTO_REFRESH_CONFIG_INTERVAL_LABEL,
                                    ),
                                )
                                .child(
                                    div()
                                        .w(rems(9.))
                                        .debug_selector(|| {
                                            "editor-result-auto-refresh-config-interval".to_string()
                                        })
                                        .child(Input::new(&interval_input).small()),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_xs()
                                        .text_color(theme.colors.muted_foreground)
                                        .child(
                                            crate::auto_refresh::AUTO_REFRESH_CONFIG_INTERVAL_HINT,
                                        ),
                                ),
                        )
                        // 勾选行：错误时停止（点即写）
                        .child(
                            div()
                                .h_flex()
                                .items_center()
                                .gap_2()
                                .debug_selector(|| {
                                    "editor-result-auto-refresh-config-stop-on-error".to_string()
                                })
                                .child(
                                    Checkbox::new(ElementId::Name(SharedString::from(
                                        "editor-result-auto-refresh-config-stop-on-error-box",
                                    )))
                                    .checked(stop_on_error)
                                    .accessibility_label(
                                        crate::auto_refresh::AUTO_REFRESH_CONFIG_STOP_ON_ERROR_LABEL
                                            .to_string(),
                                    )
                                    .on_click(move |_checked, _window, app| {
                                        toggle_queue.request(
                                            ResultRequest::SetAutoRefreshStopOnError(!stop_on_error),
                                            app,
                                        );
                                    }),
                                )
                                .child(
                                    div().text_sm().child(
                                        crate::auto_refresh::AUTO_REFRESH_CONFIG_STOP_ON_ERROR_LABEL,
                                    ),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_xs()
                                        .text_color(theme.colors.muted_foreground)
                                        .child(
                                            crate::auto_refresh::AUTO_REFRESH_CONFIG_STOP_ON_ERROR_HINT,
                                        ),
                                ),
                        ),
                )
                // 页脚：本仓事实（间隔判定口径）+ 取消 / 确定
                .child(
                    div()
                        .h_flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_xs()
                                .text_color(theme.colors.muted_foreground)
                                .child(SharedString::from(format!(
                                    "确定后按新间隔开启自动刷新；当前间隔 {}。",
                                    if current_interval > 0 {
                                        format!("{current_interval} 秒")
                                    } else {
                                        "未配置".to_string()
                                    }
                                ))),
                        )
                        .child(
                            Button::new("editor-result-auto-refresh-config-cancel")
                                .ghost()
                                .small()
                                .label(tr("取消"))
                                .debug_selector(|| {
                                    "editor-result-auto-refresh-config-cancel".to_string()
                                })
                                .on_click(move |_, _window, app| {
                                    close_queue.request(ResultRequest::CloseAutoRefreshConfig, app);
                                }),
                        )
                        .child(
                            Button::new("editor-result-auto-refresh-config-apply")
                                .primary()
                                .small()
                                .label(tr("确定"))
                                .debug_selector(|| {
                                    "editor-result-auto-refresh-config-apply".to_string()
                                })
                                .on_click(move |_, _window, app| {
                                    apply_queue.request(ResultRequest::ApplyAutoRefreshSettings, app);
                                }),
                        ),
                )
                .on_close(move |_, _window, cx| {
                    if let Some(panel) = on_close_panel.upgrade() {
                        panel.update(cx, |panel, cx| {
                            if panel.auto_refresh_dialog_open {
                                panel.auto_refresh_dialog_open = false;
                                cx.notify();
                            }
                        });
                    }
                })
        });
    }

    /// 【复制列名】「选项」对话框（真值 `ResultSetHandlerCopySpecial.CopyConfigDialog`，
    /// 实例化于 `ResultSetHandlerMain.java:352`，dialogId = `CopyGridNamesOptionsDialog`）
    ///
    /// 形态按截图 1:1：标题「选项」+ 三行（列分隔符 / 行分隔符 / 引号字符，**都是可编辑输入框**
    /// ——真值 `UIWidgets.createDelimiterCombo` 用的是 SWT `Combo(SWT.DROP_DOWN)`，可敲字，
    /// 也能从下拉候选里挑；输入框右侧那颗 caret 就是候选下拉）+ 提示行
    /// 「将来在此设置下可以使用快捷键：Ctrl+Alt+Shift+C」+ 取消 / 确定。
    ///
    /// 输入框里放的是**显示串**（`\t` / `\n` 两个字面字符，真值 `Combo` 同口径）：
    /// 「确定」时逐行 `unescape`（`CommonUtils.unescapeDisplayString`，`:178-180`）还原成
    /// 控制字符再拼文本。
    ///
    /// 【弹层迁移刀 5】落地面从面板内浮层换成窗口级 `Dialog`（口径同刀 1 / 3 / 4）：
    /// 宽度保原值 420px、`.overlay_closable(false)`（三行输入未提交时误点背板就丢）、
    /// `ESC` 交给层的 `keyboard`、自绘 ✕ 与 `close_queue2` 删除（取消钮复用 `close_queue`）。
    /// 三个输入框实体在构造期就存在（`copy_names_inputs`），builder 每帧只 clone 句柄 +
    /// 读实时显示串拼「将复制 N 个列名」预览；关闭时 `on_close` 收掉 `copy_names_dialog`
    /// 缓存（**取消不写剪贴板**这条语义因此只落在 `apply_copy_names_options` 里）。
    pub(crate) fn open_copy_names_options_dialog(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let panel = cx.weak_entity();
        let on_close_panel = panel.clone();
        let close_queue = self.queue.clone();
        let apply_queue = self.queue.clone();
        window.open_dialog(cx, move |dialog, _window, cx| {
            // builder 是 `Fn`（每帧重跑）：捕获的句柄必须在本帧重新 clone 出去
            let panel = panel.clone();
            let on_close_panel = on_close_panel.clone();
            let close_queue = close_queue.clone();
            let apply_queue = apply_queue.clone();
            let theme = cx.theme();
            let Some(panel) = panel.upgrade() else {
                // 面板已经没了：不再画内容（层随后会随窗口一起收）
                return dialog;
            };
            let read = panel.read(cx);
            let count = read
                .copy_names_dialog
                .as_ref()
                .map(|dialog| dialog.names.len())
                .unwrap_or(0);
            // 行尾预览：直接用第一行输入框里的显示串（空 = 无分隔符，会拼成一串）
            let delimiter_preview = read.copy_names_inputs
                [crate::copy_names::CopyNamesField::ColumnDelimiter.index()]
            .read(cx)
            .value()
            .to_string();
            let preview_note = if delimiter_preview.is_empty() {
                format!("将复制 {count} 个列名（无分隔符）")
            } else {
                format!("将复制 {count} 个列名（分隔符 {delimiter_preview}）")
            };
            dialog
                .title(div().text_sm().child(crate::copy_names::COPY_NAMES_OPTIONS_TITLE))
                // 宽度保原值（原卡片 420px，组件默认 448px）
                .w(px(crate::ui::RESULT_COPY_NAMES_WIDTH * 16.0))
                .overlay_closable(false)
                .child(
                    div()
                        .v_flex()
                        .gap_2()
                        // 选择器沿用迁移前的名字：用例按 id 找这一段
                        .debug_selector(|| "editor-result-copy-names-card".to_string())
                        .child(read.render_copy_names_row(
                            "column-delimiter",
                            crate::copy_names::COPY_NAMES_COLUMN_DELIMITER_LABEL,
                            crate::copy_names::CopyNamesField::ColumnDelimiter,
                            &crate::copy_names::COLUMN_DELIMITER_CANDIDATES,
                        ))
                        .child(read.render_copy_names_row(
                            "row-delimiter",
                            crate::copy_names::COPY_NAMES_ROW_DELIMITER_LABEL,
                            crate::copy_names::CopyNamesField::RowDelimiter,
                            &crate::copy_names::ROW_DELIMITER_CANDIDATES,
                        ))
                        .child(read.render_copy_names_row(
                            "quote",
                            crate::copy_names::COPY_NAMES_QUOTE_LABEL,
                            crate::copy_names::CopyNamesField::QuoteString,
                            &crate::copy_names::QUOTE_CANDIDATES,
                        ))
                        // 提示行：真值 `copy_special_hint_for_hotkey`（截图同一行文案）
                        .child(
                            div()
                                .pt_1()
                                .text_xs()
                                .text_color(theme.colors.muted_foreground)
                                .child(crate::copy_names::COPY_NAMES_HOTKEY_HINT),
                        )
                        // 页脚：预览 + 取消 / 确定（`DialogFooter` 是纯右对齐，左侧预览装不下，
                        // 所以这行用普通行交给正文）
                        .child(
                            div()
                                .h_flex()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_xs()
                                        .text_color(theme.colors.muted_foreground)
                                        .debug_selector(|| {
                                            "editor-result-copy-names-preview".to_string()
                                        })
                                        .child(SharedString::from(preview_note)),
                                )
                                .child(
                                    Button::new("editor-result-copy-names-cancel")
                                        .ghost()
                                        .small()
                                        .label(tr("取消"))
                                        .debug_selector(|| {
                                            "editor-result-copy-names-cancel".to_string()
                                        })
                                        .on_click(move |_, _window, app| {
                                            close_queue.request(
                                                ResultRequest::CloseCopyNamesOptions,
                                                app,
                                            );
                                        }),
                                )
                                .child(
                                    Button::new("editor-result-copy-names-apply")
                                        .primary()
                                        .small()
                                        .label(tr("确定"))
                                        .debug_selector(|| {
                                            "editor-result-copy-names-apply".to_string()
                                        })
                                        .on_click(move |_, _window, app| {
                                            apply_queue.request(
                                                ResultRequest::ApplyCopyNamesOptions,
                                                app,
                                            );
                                        }),
                                ),
                        ),
                )
                .on_close(move |_, _window, cx| {
                    if let Some(panel) = on_close_panel.upgrade() {
                        panel.update(cx, |panel, cx| {
                            if panel.copy_names_dialog.take().is_some() {
                                cx.notify();
                            }
                        });
                    }
                })
        });
    }

    /// 「选项」对话框的一行：label + **可编辑输入框** + 右侧候选下拉（只画 caret）。
    ///
    /// 真值三行都是 `Combo`（可输可选），所以这里不是「选择框」：文本由输入框持有，
    /// 候选只是「点一下帮你填进去」的快捷方式（`set_value` 写显示串）。
    fn render_copy_names_row(
        &self,
        id: &'static str,
        label: &'static str,
        field: crate::copy_names::CopyNamesField,
        candidates: &'static [&'static str],
    ) -> AnyElement {
        let input = self.copy_names_inputs[field.index()].clone();
        let menu_input = input.clone();
        div()
            .h_flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .w(rems(6.))
                    .flex_none()
                    .text_sm()
                    .child(label),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .debug_selector(move || format!("editor-result-copy-names-{id}"))
                    .child(Input::new(&input)),
            )
            .child(
                DropdownButton::new(ElementId::Name(SharedString::from(format!(
                    "editor-result-copy-names-candidates-{id}"
                ))))
                .small()
                .dropdown_menu(move |mut menu, _window, _cx| {
                    for candidate in candidates.iter() {
                        let shown = crate::copy_names::escape_display_string(candidate);
                        let input = menu_input.clone();
                        let value = shown.clone();
                        menu = menu.item(
                            PopupMenuItem::new(shown).on_click(move |_, window, app| {
                                let value = value.clone();
                                input.update(app, |state, cx| {
                                    state.set_value(value, window, cx)
                                });
                            }),
                        );
                    }
                    menu
                }),
            )
            .into_any_element()
    }

    /// 【筛选设置】列约束 / 自定义条件对话框
    ///
    /// 对齐 DBeaver `FilterSettingsDialog`（筛选条右列第一颗 `filtersCustomButton` 主点击打开，
    /// `ResultSetFilterPanel.java:330-338`）：两页签——列约束（名称 / 位置 / 可见 / 固定 …，
    /// `FilterSettingsDialog.java:129-243`）与自定义（`whereText` / `orderText`，`:425-451`，
    /// 应用时 `setWhere` / `setOrder`，`:493-500`）。
    ///
    /// 本仓口径差异（有意）：
    /// - WHERE 一栏**只读回显**当前筛选文本，不在对话框里放第二个输入源——筛选框本体就是它的
    ///   唯一编辑处（「同一个 `InputState` 只渲染一处」，见 gpui-kit-dev 规范）。
    /// - 列约束页的「可见 / 冻结」即时生效（改网格 delegate + `ColumnLayoutChanged` 落盘，
    ///   与列头菜单同一条路）；条件 / 排序只读投影，不摆假控件。
    ///
    /// 【弹层迁移刀 6】口径同前几刀：整窗覆盖、`.overlay_closable(false)`（取消 / Esc / ✕ 同一出口）、
    /// `ESC` 交给层的 `keyboard`、宽度保原值 560px（`RESULT_FILTER_SETTINGS_WIDTH × 16.0`，组件默认 448px）。
    /// 正文不再叠自己的 `px_3`：组件内容区已有 16px 内距（原卡片 12px，见任务书 §3.1 视觉缺口表），
    /// 再叠 12px 会变成 28px 的双内距。排序输入框实体在构造期就存在，开层前回填、交焦点；
    /// 关闭时由 `on_close` 回收开关（`✕` / `ESC` 不经过面板出口）。
    pub(crate) fn open_filter_settings_dialog(&self, window: &mut Window, cx: &mut Context<Self>) {
        let panel = cx.weak_entity();
        let on_close_panel = panel.clone();
        let close_queue = self.queue.clone();
        let apply_queue = self.queue.clone();
        let tabs_queue = self.queue.clone();
        window.open_dialog(cx, move |dialog, _window, cx| {
            // builder 是 `Fn`（每帧重跑）：捕获的句柄必须在本帧重新 clone 出去
            let panel = panel.clone();
            let on_close_panel = on_close_panel.clone();
            let close_queue = close_queue.clone();
            let apply_queue = apply_queue.clone();
            let tabs_queue = tabs_queue.clone();
            let theme = cx.theme();
            let Some(panel) = panel.upgrade() else {
                // 面板已经没了：不再画内容（层随后会随窗口一起收）
                return dialog;
            };
            let (tab, where_text, order) = {
                let read = panel.read(cx);
                // WHERE 摘要：当前筛选文本（空则提示去哪填）
                let where_text: SharedString = match read.filter_text.trim() {
                    "" => "（空）在筛选框里填条件".into(),
                    text => text.to_string().into(),
                };
                (
                    read.filter_settings_tab,
                    where_text,
                    read.filter_order_input.clone(),
                )
            };
            let selected = match tab {
                FilterSettingsTab::Columns => 0,
                FilterSettingsTab::Custom => 1,
            };
            dialog
                .title(div().text_sm().child(tr("筛选设置")))
                // 宽度保原值（560px）
                .w(px(ui::RESULT_FILTER_SETTINGS_WIDTH * 16.0))
                .overlay_closable(false)
                // ✕ / `ESC` 走组件 `on_close`（不经过面板出口），这里回收开关
                .on_close(move |_, _window, cx| {
                    if let Some(panel) = on_close_panel.upgrade() {
                        panel.update(cx, |panel, cx| {
                            if panel.filter_settings_open {
                                panel.filter_settings_open = false;
                                cx.notify();
                            }
                        });
                    }
                })
                .child(
                    div()
                        .v_flex()
                        // 选择器沿用迁移前的名字：用例按 id 找这一段
                        .debug_selector(|| "editor-result-filter-settings-card".to_string())
                        // 页签条：列约束 / 自定义（DBeaver 对话框的两页，默认列页）
                        .child(
                            div()
                                .debug_selector(|| "editor-result-filter-settings-tabs".to_string())
                                .child(
                                    TabBar::new("editor-result-filter-settings-tabbar")
                                        .segmented()
                                        .selected_index(selected)
                                        .children([
                                            {
                                                let queue = tabs_queue.clone();
                                                Tab::new().label(tr("列约束")).on_click(
                                                    move |_, _window, app| {
                                                        queue.request(
                                                            ResultRequest::SetFilterSettingsTab(
                                                                FilterSettingsTab::Columns,
                                                            ),
                                                            app,
                                                        );
                                                    },
                                                )
                                            },
                                            {
                                                let queue = tabs_queue.clone();
                                                Tab::new().label(tr("自定义条件")).on_click(
                                                    move |_, _window, app| {
                                                        queue.request(
                                                            ResultRequest::SetFilterSettingsTab(
                                                                FilterSettingsTab::Custom,
                                                            ),
                                                            app,
                                                        );
                                                    },
                                                )
                                            },
                                        ]),
                                ),
                        )
                        // 页内容：列约束 / 自定义
                        .child({
                            let read = panel.read(cx);
                            match tab {
                                FilterSettingsTab::Columns => {
                                    read.render_filter_settings_columns(cx)
                                }
                                FilterSettingsTab::Custom => {
                                    read.render_filter_settings_custom(cx, where_text, order)
                                }
                            }
                        })
                        // 页脚：提示 + 取消 / 应用（列约束页只在自定义页可「应用」）
                        .child(
                            div()
                                .h_flex()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .pt_3()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_xs()
                                        .text_color(theme.colors.muted_foreground)
                                        .child(match tab {
                                            FilterSettingsTab::Columns => {
                                                "列约束改完即时生效（与列头菜单同一通道落盘）"
                                            }
                                            FilterSettingsTab::Custom => {
                                                "应用后按条件重查源库，替换当前结果集"
                                            }
                                        }),
                                )
                                .child(
                                    Button::new("editor-result-filter-settings-cancel")
                                        .ghost()
                                        .small()
                                        .label(tr("取消"))
                                        .debug_selector(|| {
                                            "editor-result-filter-settings-cancel".to_string()
                                        })
                                        .on_click(move |_, _window, app| {
                                            close_queue.request(
                                                ResultRequest::CloseFilterSettings,
                                                app,
                                            );
                                        }),
                                )
                                .child(
                                    Button::new("editor-result-filter-settings-apply")
                                        .primary()
                                        .small()
                                        .label(tr("应用"))
                                        .disabled(tab != FilterSettingsTab::Custom)
                                        .debug_selector(|| {
                                            "editor-result-filter-settings-apply".to_string()
                                        })
                                        .on_click(move |_, _window, app| {
                                            apply_queue.request(
                                                ResultRequest::CommitFilterSettings,
                                                app,
                                            );
                                        }),
                                ),
                        ),
                )
        });
    }

    /// 【筛选设置 · 列约束】列清单（列名 / 可见 / 冻结 / 条件 / 排序 / 位置）+ 页内工具条。
    ///
    /// 对齐 DBeaver `FilterSettingsDialog` 的 Columns 页签：`addColumn`(名称, `:129`) /
    /// `addBooleanColumn`(可见 `:148`、固定 `:178`) / order(`:214`) / criteria(`:230`)，
    /// 以及页顶工具条（`:276-325`）。
    ///
    /// 本仓口径：
    /// - **可见与冻结可切**（改网格 delegate + `ColumnLayoutChanged` 落盘，与列头菜单同一条路）；
    /// - **条件 / 排序只读投影**：条件取列级筛选（`delegate.column_filter()`，从列头菜单来）、
    ///   排序取本地排序（`delegate.sort_state()`）；浮层里不摆假控件；
    /// - **工具条只接三颗有落点的**：全部显示 / 全部不显示 / 重置（列布局）。DBeaver 还有
    ///   移顶 / 上移 / 下移 / 移底 / 排序（列名 A→Z）——本仓列序改动只有拖拽一条通道
    ///   （组件侧列序接口未接 UI），故不摆（见 `result-panel.md §8.72`）。
    fn render_filter_settings_columns(&self, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let grid = self.grid.clone();
        let layout_queue = self.queue.clone();
        let rows = self.column_constraint_rows(cx);

        // 页内工具条：三颗（全部显示 / 全部不显示 / 重置）+ 四颗移动钮 + 排序，
        // 顺序与 DBeaver `FilterSettingsDialog.java:276-325` 一致。
        // 移动四钮作用在**当前选中列**（选中列不存在 / 已是首列或末列时置灰）。
        let show_all_queue = self.queue.clone();
        let hide_all_queue = self.queue.clone();
        let reset_queue = self.queue.clone();
        let move_state = self.selected_col.and_then(|data| {
            let delegate = self.grid.read(cx).delegate();
            delegate.view_column(data).map(|view| {
                let last = delegate.visible_column_count().saturating_sub(1);
                (view, last)
            })
        });
        let sort_queue = self.queue.clone();
        let move_button = |id: &'static str,
                           label: &'static str,
                           icon: IconName,
                           direction: crate::ports::ColumnMove,
                           enabled: bool| {
            let queue = self.queue.clone();
            Button::new(id)
                .ghost()
                .xsmall()
                .icon(icon)
                .tooltip(label.to_string())
                .disabled(!enabled)
                .debug_selector(move || id.to_string())
                .on_click(move |_, _window, app| {
                    queue.request(ResultRequest::MoveSelectedColumn(direction), app);
                })
        };
        let toolbar = Toolbar::new("editor-result-filter-settings-columns-toolbar")
            .xsmall()
            .p_0()
            .contents([
                move_button(
                    "editor-result-filter-settings-move-top",
                    "移到最前",
                    IconName::ArrowUpToLine,
                    crate::ports::ColumnMove::Top,
                    move_state.is_some_and(|(view, _)| view > 0),
                )
                .into_any_element(),
                move_button(
                    "editor-result-filter-settings-move-up",
                    "上移一列",
                    IconName::ArrowUp,
                    crate::ports::ColumnMove::Up,
                    move_state.is_some_and(|(view, _)| view > 0),
                )
                .into_any_element(),
                move_button(
                    "editor-result-filter-settings-move-down",
                    "下移一列",
                    IconName::ArrowDown,
                    crate::ports::ColumnMove::Down,
                    move_state.is_some_and(|(view, last)| view < last),
                )
                .into_any_element(),
                move_button(
                    "editor-result-filter-settings-move-bottom",
                    "移到最后",
                    IconName::ArrowDownToLine,
                    crate::ports::ColumnMove::Bottom,
                    move_state.is_some_and(|(view, last)| view < last),
                )
                .into_any_element(),
                Separator::vertical().into_any_element(),
                Button::new("editor-result-filter-settings-sort-name")
                    .ghost()
                    .xsmall()
                    .icon(IconName::ArrowUpAZ)
                    .tooltip(tr("按列名排序（A→Z）").to_string())
                    .debug_selector(|| "editor-result-filter-settings-sort-name".to_string())
                    .on_click(move |_, _window, app| {
                        sort_queue.request(ResultRequest::SortColumnsByName, app);
                    })
                    .into_any_element(),
                Separator::vertical().into_any_element(),
                Button::new("editor-result-filter-settings-show-all")
                    .ghost()
                    .xsmall()
                    .icon(IconName::Eye)
                    .tooltip(tr("全部显示").to_string())
                    .debug_selector(|| "editor-result-filter-settings-show-all".to_string())
                    .on_click(move |_, _window, app| {
                        show_all_queue.request(ResultRequest::ColumnsShowAll, app);
                    })
                    .into_any_element(),
                Button::new("editor-result-filter-settings-hide-all")
                    .ghost()
                    .xsmall()
                    .icon(IconName::EyeOff)
                    .tooltip(tr("全部不显示（至少保留一列可见）").to_string())
                    .debug_selector(|| "editor-result-filter-settings-hide-all".to_string())
                    .on_click(move |_, _window, app| {
                        hide_all_queue.request(ResultRequest::ColumnsHideAll, app);
                    })
                    .into_any_element(),
                Button::new("editor-result-filter-settings-reset")
                    .ghost()
                    .xsmall()
                    .icon(IconName::RotateCcw)
                    .tooltip(tr("重置列布局（列序 + 显示全部 + 取消全部冻结）").to_string())
                    .debug_selector(|| "editor-result-filter-settings-reset".to_string())
                    .on_click(move |_, _window, app| {
                        reset_queue.request(ResultRequest::ColumnsResetLayout, app);
                    })
                    .into_any_element(),
            ]);

        let header = |text: &'static str| {
            div()
                .text_xs()
                .text_color(theme.colors.muted_foreground)
                .child(text)
        };
        // 「条件 / 排序」两列固定窄宽，条件过长由 ellipsis 收口
        let criteria_width = rems(9.);
        let sort_width = rems(2.);

        let mut list = div().v_flex().gap_1().max_h(rems(18.)).overflow_y_scrollbar();
        for (index, row) in rows.iter().enumerate() {
            let name = row.name.clone();
            let visible = row.visible;
            let frozen = row.frozen;
            let criteria = row
                .criteria
                .clone()
                .unwrap_or_else(|| "—".to_string());
            let criteria_set = row.criteria.is_some();
            let sort_mark = match row.sort {
                Some(true) => "↓",
                Some(false) => "↑",
                None => "—",
            };

            // 可见：勾上 = 在网格里显示（隐藏列改 delegate，至少留 1 列可见由它兜底）
            let grid_vis = grid.clone();
            let queue_vis = layout_queue.clone();
            let vis_box = Checkbox::new(ElementId::Name(
                SharedString::from(format!("editor-result-filter-settings-vis-{index}")),
            ))
            .checked(visible)
            .accessibility_label(format!("{name} 可见"))
            .on_click(move |_checked, _window, app| {
                let show = !visible;
                grid_vis.update(app, |state, cx| {
                    state.delegate_mut().set_columns_hidden(&[index], !show);
                    state.refresh(cx);
                });
                queue_vis.request(ResultRequest::ColumnLayoutChanged, app);
            });

            // 固定：冻结列（集合语义，同列头菜单的 `ToggleFreeze`）
            let grid_pin = grid.clone();
            let queue_pin = layout_queue.clone();
            let pin_box = Checkbox::new(ElementId::Name(
                SharedString::from(format!("editor-result-filter-settings-pin-{index}")),
            ))
            .checked(frozen)
            .accessibility_label(format!("{name} 冻结"))
            .on_click(move |_checked, _window, app| {
                grid_pin.update(app, |state, cx| {
                    state.delegate_mut().toggle_freeze(index);
                    state.refresh(cx);
                });
                queue_pin.request(ResultRequest::ColumnLayoutChanged, app);
            });

            list = list.child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .debug_selector({
                        move || format!("editor-result-filter-settings-row-{index}")
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_sm()
                            .text_ellipsis()
                            .overflow_hidden()
                            .child(name.clone()),
                    )
                    // `#`：列位置（1 起）。**紧跟在列名之后**，与 DBeaver
                    // `FilterSettingsDialog.addColumn("#"):139-146` 的列序一致
                    .child(
                        div()
                            .w(rems(2.))
                            .text_xs()
                            .text_color(theme.colors.muted_foreground)
                            .debug_selector({
                                move || format!("editor-result-filter-settings-pos-{index}")
                            })
                            .child(format!("{}", index + 1)),
                    )
                    // 勾选框各包一层带 id 的 div：`Checkbox` 是 `RenderOnce`，
                    // 自身 id 进不了 `debug_bounds`（项目规范里的同类做法）
                    .child(
                        div()
                            .debug_selector({
                                move || format!("editor-result-filter-settings-vis-cell-{index}")
                            })
                            .child(vis_box),
                    )
                    .child(
                        div()
                            .debug_selector({
                                move || format!("editor-result-filter-settings-pin-cell-{index}")
                            })
                            .child(pin_box),
                    )
                    // 条件（只读投影；有值才用正文色，避免满屏都是「—」抢注意力）
                    .child(
                        div()
                            .w(criteria_width)
                            .min_w_0()
                            .text_xs()
                            .text_ellipsis()
                            .overflow_hidden()
                            .text_color(if criteria_set {
                                theme.colors.foreground
                            } else {
                                theme.colors.muted_foreground
                            })
                            .debug_selector({
                                move || format!("editor-result-filter-settings-criteria-{index}")
                            })
                            .child(criteria),
                    )
                    // 排序（只读投影：↑ 升序 / ↓ 降序）
                    .child(
                        div()
                            .w(sort_width)
                            .text_xs()
                            .text_center()
                            .text_color(theme.colors.muted_foreground)
                            .debug_selector({
                                move || format!("editor-result-filter-settings-sort-{index}")
                            })
                            .child(sort_mark),
                    ),
            );
        }

        div()
            .v_flex()
            .gap_1()
            .pt_3()
            .child(toolbar)
            // 表头：与行同布局（列名 / # / 可见 / 冻结 / 条件 / 排序）。
            // 列序照 DBeaver `FilterSettingsDialog.addColumn`：Name → `#`（`:139-146`）
            // → Visible（`:148-176`）→ Pinned（`:178-211`）→ Order（`:213+`）；
            // 「条件 / 排序」两列是本仓扩展（列头菜单里设置的东西在这里做只读投影）。
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .child(div().flex_1().min_w_0().child(header("列")))
                    .child(div().w(rems(2.)).child(header("#")))
                    .child(div().child(header("可见")))
                    .child(div().child(header("冻结")))
                    .child(div().w(criteria_width).child(header("条件")))
                    .child(div().w(sort_width).text_center().child(header("排序"))),
            )
            .child(list)
            .into_any_element()
    }

    /// 【筛选设置 · 自定义条件】WHERE 只读回显 + 自定义 ORDER BY 输入
    fn render_filter_settings_custom(
        &self,
        cx: &App,
        where_text: SharedString,
        order: Entity<InputState>,
    ) -> AnyElement {
        let theme = cx.theme();
        div()
            .v_flex()
            .gap_2()
            .pt_3()
            // 条件行（只读）
            .child(
                div()
                    .v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.colors.muted_foreground)
                            .child(tr("WHERE 条件（在筛选框里编辑）")),
                    )
                    .child(
                        div()
                            .px_2()
                            .py_1()
                            .rounded_sm()
                            .border_1()
                            .border_color(theme.colors.border)
                            .bg(theme.colors.muted)
                            .text_sm()
                            .text_ellipsis()
                            .overflow_hidden()
                            .debug_selector(|| "editor-result-filter-settings-where".to_string())
                            .child(where_text),
                    ),
            )
            // 排序行（唯一可编辑项）
            .child(
                div()
                    .v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.colors.muted_foreground)
                            .child(tr("自定义排序（留空 = 沿用原查询的 ORDER BY）")),
                    )
                    .child(
                        div()
                            .debug_selector(|| "editor-result-filter-settings-order".to_string())
                            .child(Input::new(&order).small()),
                    ),
            )
            .into_any_element()
    }
}
