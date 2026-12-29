//! 健康度面板的四块版式（§2 信息架构）。
//!
//! 只做版式：数据来自 `EngineHealthView` 的快照，判断来自 `format`，动作来自 `view`。
//! 颜色一律取主题 token（`danger` / `warning` / `success` / `muted_foreground`），
//! 间距走 4px 网格，字号 14 / 12 / 11。

use engine::duckdb::health::EngineSnapshot;
use gpui_kit::assets::IconName as CatalogIcon;
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::badge::Badge;
use gpui_kit::component::input::Input;
use gpui_kit::component::popover::PopoverState;
use gpui_kit::component::progress::Progress;
use gpui_kit::component::separator::Separator;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, Size, Theme};
use gpui_kit::*;

use super::format::{self, HealthLevel, TASK_SQL_CHARS};
use super::ui;
use super::view::{self, EngineHealthView};
use crate::view::WorkbenchView;

/// 面板主体：提示条 → 健康度 → 资源限制 → 内存去向 → 任务 → 库与临时存储。
pub(super) fn body(
    view: &EngineHealthView,
    entity: &Entity<EngineHealthView>,
    cx: &mut Context<EngineHealthView>,
) -> Div {
    let theme = cx.theme().clone();
    let mut body = div().v_flex().w_full().gap_4();
    if let Some(error) = &view.error {
        body = body.child(error_banner(&theme, error, view));
    }
    match &view.snapshot {
        None => body.child(not_started(&theme, entity, view)),
        Some(snapshot) => body
            .child(health_block(&theme, snapshot))
            .child(limits_block(&theme, snapshot, view, entity, cx))
            .child(memory_tags_block(&theme, snapshot))
            .child(tasks_block(&theme, snapshot, view, entity))
            .child(storage_block(&theme, snapshot))
            .child(note_line(&theme, view)),
    }
}

/// 页脚：上次刷新 + 刷新 + 打开设置（跳「洞察」页）。
///
/// `cx` 只要 `&App`：本段只读快照与主题，写操作都在按钮回调里拿 `&mut App`
/// （`Popover::content` 每帧重跑，能给的只有 `&App` 这一档）。
/// `popover` 是承载本面板的 `PopoverState`——「打开设置」要先把自己收起来，
/// 否则设置对话框会压在这个浮层上面（原 Sheet 版本对应 `window.close_sheet`）。
pub(super) fn footer(
    view: &Entity<EngineHealthView>,
    workbench: WeakEntity<WorkbenchView>,
    popover: Entity<PopoverState>,
    cx: &App,
) -> Div {
    let theme = cx.theme().clone();
    let refresh = view.clone();
    let settings_view = view.clone();
    let extensions_workbench = workbench.clone();
    let extensions_popover = popover.clone();
    let last_refresh = view::clock_of(settings_view.read(cx));
    div()
        .h_flex()
        .w_full()
        .items_center()
        .justify_between()
        .gap_2()
        .text_xs()
        .text_color(theme.colors.muted_foreground)
        .child(
            div()
                .h_flex()
                .items_center()
                .gap_2()
                .child(format!("上次刷新 {last_refresh}"))
                .child(
                    view::panel_button("engine-health-refresh", "刷新").on_click(
                        move |_, _, app| {
                            refresh.update(app, |view, cx| view.refresh_now(cx));
                        },
                    ),
                ),
        )
        .child(
            div()
                .h_flex()
                .items_center()
                .gap_2()
                // 能力扩展入口：DuckDB 扩展是「引擎能力」的扩容面，开在独立窗口里（不塞进本浮层）。
                // 打开后先收起自己 —— 浮层贴着状态栏，留一层压在窗口下面没有意义。
                .child(
                    view::panel_button("engine-health-open-extensions", "能力扩展").on_click(
                        move |_, window, app| {
                            extensions_popover.update(app, |state, cx| state.dismiss(window, cx));
                            if let Some(workbench) = extensions_workbench.clone().upgrade() {
                                workbench.update(app, |this, cx| {
                                    this.shared.show_engine_extensions(window, cx);
                                });
                            }
                        },
                    ),
                )
                .child(
                    view::panel_button("engine-health-open-settings", "打开设置 · 洞察").on_click(
                        move |_, window, app| {
                            popover.update(app, |state, cx| state.dismiss(window, cx));
                            if let Some(workbench) = workbench.clone().upgrade() {
                                workbench.update(app, |this, cx| {
                                    this.open_settings_at(Some("insight"), window, cx);
                                });
                            }
                        },
                    ),
                ),
        )
}

/// 读数失败：保留上一份快照 + 说明数据停在几点（§5）。
fn error_banner(theme: &Theme, error: &str, view: &EngineHealthView) -> Div {
    let stopped = view
        .snapshot
        .as_ref()
        .map(|snapshot| format!("（数据停在 {}）", format::clock_text(snapshot.taken_at_ms)))
        .unwrap_or_default();
    div()
        .w_full()
        .px_3()
        .py_2()
        .rounded_md()
        .bg(theme.colors.danger.alpha(0.10))
        .text_color(theme.colors.danger)
        .text_xs()
        .child(format!("读数失败：{error}{stopped}"))
}

/// 引擎未启动：空态 + 「现在启动」（§5）。
fn not_started(theme: &Theme, entity: &Entity<EngineHealthView>, view: &EngineHealthView) -> Div {
    let start = entity.clone();
    let mut block = div()
        .v_flex()
        .w_full()
        .items_center()
        .gap_3()
        .py_6()
        .child(view::small_icon(
            CatalogIcon::Database,
            theme.colors.muted_foreground,
        ))
        .child(
            div()
                .text_sm()
                .text_color(theme.colors.foreground)
                .child("分析引擎还没启动"),
        )
        .child(
            div()
                .text_xs()
                .text_color(theme.colors.muted_foreground)
                .child("它会在第一次查询时自动拉起；也可以现在启动，先看清内存与临时目录。"),
        )
        .child(
            view::panel_button("engine-health-start", "现在启动")
                .on_click(move |_, _, app| view::start_engine(start.clone(), app)),
        );
    if view.note.is_some() {
        block = block.child(note_line(theme, view));
    }
    block
}

/// 健康度（§2.1）：状态灯 + 内存一句话 + 进度条 + 溢写 / 临时表 / 会话。
fn health_block(theme: &Theme, snapshot: &EngineSnapshot) -> Div {
    let ratio = snapshot.memory_ratio();
    let level = format::health_level(true, ratio, snapshot.spill_bytes());
    let color = level_color(level, theme);
    div()
        .v_flex()
        .w_full()
        .gap_2()
        .child(
            div()
                .h_flex()
                .w_full()
                .items_center()
                .gap_2()
                .child(Badge::new().dot().color(color))
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(color)
                        .child(level.label()),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(theme.colors.foreground)
                        .child(format!("内存 {}", view::memory_sentence(snapshot))),
                ),
        )
        .child(
            div().w_full().child(
                Progress::new("engine-health-memory-bar")
                    .value(ratio.unwrap_or(0.0) * 100.0)
                    .color(color)
                    .with_size(Size::Small),
            ),
        )
        .child(
            div()
                .h_flex()
                .items_center()
                .gap_2()
                .text_xs()
                .text_color(theme.colors.muted_foreground)
                .child(
                    div()
                        .text_color(if snapshot.spill_bytes() > 0 {
                            theme.colors.warning
                        } else {
                            theme.colors.muted_foreground
                        })
                        .child(format!(
                            "溢写 {}",
                            format::human_bytes(snapshot.spill_bytes())
                        )),
                )
                .child(Separator::vertical())
                .child(format!("临时表 {} 个", snapshot.memory.table_count))
                .child(Separator::vertical())
                .child(format!(
                    "会话 {}（{} 在跑）",
                    snapshot.sessions.len(),
                    snapshot.running_sessions()
                )),
        )
}

/// 资源限制（§2.2）：三行预设 + 两行自定义 + 线程只读 + 那句必须写的提醒。
fn limits_block(
    theme: &Theme,
    snapshot: &EngineSnapshot,
    view: &EngineHealthView,
    entity: &Entity<EngineHealthView>,
    cx: &mut Context<EngineHealthView>,
) -> Div {
    let mem_now = settings::SettingsService::memory_limit_mb(cx);
    let timeout_now = settings::SettingsService::statement_timeout_ms(cx);
    let temp_now = settings::SettingsService::max_temp_size_gb(cx);

    let mut block = div()
        .v_flex()
        .w_full()
        .gap_2()
        .child(section_title(theme, "资源限制（改动立即生效）"));

    // 内存上限：预设 + 自定义 MB
    let mut mem_row = div().h_flex().flex_wrap().items_center().gap_1();
    for mb in view::MEMORY_PRESETS_MB {
        let preset = entity.clone();
        let value = *mb;
        mem_row = mem_row.child(chip(
            theme,
            format!("memory-{value}"),
            view::memory_label(value),
            mem_now == value,
            move |app| view::set_memory_mb(preset.clone(), value, app),
        ));
    }
    let mem_apply = entity.clone();
    mem_row = mem_row
        .child(
            div()
                .w(rems(ui::MEMORY_INPUT_WIDTH))
                .child(Input::new(view.mem_input()).small()),
        )
        .child(
            view::panel_button("memory-custom-apply", "应用")
                .on_click(move |_, _, app| view::apply_custom_memory(mem_apply.clone(), app)),
        );
    block = block.child(limit_row(theme, "内存上限", mem_row));

    // 语句超时
    let mut timeout_row = div().h_flex().flex_wrap().items_center().gap_1();
    for ms in view::TIMEOUT_PRESETS_MS {
        let preset = entity.clone();
        let value = *ms;
        timeout_row = timeout_row.child(chip(
            theme,
            format!("timeout-{value}"),
            view::timeout_label(value),
            timeout_now == value,
            move |app| view::set_timeout_ms(preset.clone(), value, app),
        ));
    }
    block = block.child(limit_row(theme, "语句超时", timeout_row));

    // 溢写上限
    let mut temp_row = div().h_flex().flex_wrap().items_center().gap_1();
    for gb in view::TEMP_PRESETS_GB {
        let preset = entity.clone();
        let value = *gb;
        temp_row = temp_row.child(chip(
            theme,
            format!("temp-{value}"),
            view::temp_label(value),
            temp_now == value,
            move |app| view::set_temp_gb(preset.clone(), value, app),
        ));
    }
    let temp_apply = entity.clone();
    temp_row = temp_row
        .child(
            div()
                .w(rems(ui::TEMP_INPUT_WIDTH))
                .child(Input::new(view.temp_input()).small()),
        )
        .child(
            view::panel_button("temp-custom-apply", "应用")
                .on_click(move |_, _, app| view::apply_custom_temp(temp_apply.clone(), app)),
        );
    block = block.child(limit_row(theme, "溢写上限", temp_row));

    // 线程只读；设置值与引擎生效值对不上时补一句说明（不藏矛盾）
    let engine_limit = snapshot.settings.memory_limit_bytes / (1024 * 1024);
    let mut threads = div()
        .v_flex()
        .gap_1()
        .text_xs()
        .text_color(theme.colors.muted_foreground)
        .child(format!(
            "{}（跟随 CPU 核数，只读）",
            snapshot.settings.threads
        ));
    if engine_limit as i64 != mem_now {
        threads = threads.child(format!(
            "引擎生效 {}（设置 {}）",
            format::human_bytes(snapshot.settings.memory_limit_bytes),
            view::memory_label(mem_now)
        ));
    }
    block = block.child(limit_row(theme, "线程", threads)).child(
        div()
            .text_xs()
            .text_color(theme.colors.muted_foreground)
            .child("改小不会释放已占用的内存，只会让新内存分配更早溢写到磁盘。"),
    );
    block
}

fn limit_row(theme: &Theme, label: &str, content: impl IntoElement) -> Div {
    div()
        .h_flex()
        .w_full()
        .items_start()
        .gap_2()
        .child(
            div()
                .w(rems(ui::LIMIT_LABEL_WIDTH))
                .flex_none()
                .text_xs()
                .text_color(theme.colors.muted_foreground)
                .child(label.to_string()),
        )
        .child(div().flex_1().min_w(rems(0.)).child(content))
}

/// 内存去向（§2.3）：只列非零 tag；超过 4 个合并成「其它」。
fn memory_tags_block(theme: &Theme, snapshot: &EngineSnapshot) -> Div {
    let block = div()
        .v_flex()
        .w_full()
        .gap_2()
        .child(section_title(theme, "内存去向（按 tag，只列非零）"));
    let used = snapshot.memory.database_bytes.unwrap_or(0);
    let nonzero: Vec<_> = snapshot.tags.iter().filter(|tag| tag.bytes > 0).collect();
    if nonzero.is_empty() {
        return block.child(
            div()
                .text_xs()
                .text_color(theme.colors.muted_foreground)
                .child("还没有非零的 tag：内存里暂时没东西。"),
        );
    }
    let mut rows = div().v_flex().w_full().gap_1();
    for (index, tag) in nonzero.iter().take(4).enumerate() {
        rows = rows.child(tag_row(
            theme,
            index,
            format::tag_label(&tag.tag),
            tag.bytes,
            used,
        ));
    }
    if nonzero.len() > 4 {
        let rest: u64 = nonzero.iter().skip(4).map(|tag| tag.bytes).sum();
        rows = rows.child(tag_row(theme, 9, "其它", rest, used));
    }
    block.child(rows)
}

fn tag_row(theme: &Theme, index: usize, label: &str, bytes: u64, used: u64) -> Div {
    let ratio = if used == 0 {
        0.0
    } else {
        (bytes as f32 / used as f32).clamp(0.0, 1.0)
    };
    div()
        .h_flex()
        .w_full()
        .items_center()
        .gap_2()
        .text_xs()
        .child(
            div()
                .w(rems(ui::TAG_LABEL_WIDTH))
                .flex_none()
                .text_color(theme.colors.foreground)
                .child(format!("{label} {}", format::human_bytes(bytes))),
        )
        .child(
            div().flex_1().min_w(rems(0.)).child(
                Progress::new(format!("engine-health-tag-{index}"))
                    .value(ratio * 100.0)
                    .color(theme.colors.primary)
                    .with_size(Size::Small),
            ),
        )
}

/// 任务（§2.4）：每条会话两行——状态/名称/角色/查询数/最近使用，需要时再一行当前语句 + 处置。
fn tasks_block(
    theme: &Theme,
    snapshot: &EngineSnapshot,
    view: &EngineHealthView,
    entity: &Entity<EngineHealthView>,
) -> Div {
    let now = snapshot.taken_at_ms;
    let block = div()
        .v_flex()
        .w_full()
        .gap_2()
        .child(section_title(theme, "任务（会话 / 语句）"));
    if snapshot.sessions.is_empty() {
        return block.child(
            div()
                .text_xs()
                .text_color(theme.colors.muted_foreground)
                .child("没有任何会话——查询一次就会自动建一条。"),
        );
    }
    let mut list = div().v_flex().w_full().gap_1();
    for session in &snapshot.sessions {
        let running = session.running;
        let confirm = view.confirm_close.as_deref() == Some(session.id.as_str());

        let mut row = div()
            .v_flex()
            .w_full()
            .gap_1()
            .px_2()
            .py_1()
            .rounded_sm()
            .child(
                div()
                    .h_flex()
                    .w_full()
                    .items_center()
                    .gap_2()
                    .child(Badge::new().dot().color(if running {
                        theme.colors.warning
                    } else {
                        theme.colors.muted_foreground
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w(rems(0.))
                            .text_xs()
                            .text_color(theme.colors.foreground)
                            .child(format::sql_head(&session.label, 28)),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.colors.muted_foreground)
                            .child(format::role_label(session.role)),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(if running {
                                theme.colors.warning
                            } else {
                                theme.colors.muted_foreground
                            })
                            .child(if running { "运行中" } else { "空闲" }),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.colors.muted_foreground)
                            .child(format!("查询 {}", session.queries)),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.colors.muted_foreground)
                            .child(format::relative_time(now, session.last_used_ms)),
                    ),
            );
        if let Some(sql) = &session.current_sql {
            row = row.child(
                div()
                    .text_xs()
                    .text_color(theme.colors.muted_foreground)
                    .child(format!(
                        "当前语句：{}",
                        format::sql_head(sql, TASK_SQL_CHARS)
                    )),
            );
        }
        // 处置：取消只出现在运行中的行；关闭一律二次确认。
        let mut actions = div().h_flex().items_center().justify_end().gap_1();
        if running {
            let cancel = entity.clone();
            let id = session.id.clone();
            actions = actions.child(
                view::panel_button(format!("engine-cancel-{}", session.id), "取消").on_click(
                    move |_, _, app| view::cancel_running(cancel.clone(), id.clone(), app),
                ),
            );
        }
        let close = entity.clone();
        let id = session.id.clone();
        actions = actions.child(
            view::panel_button(format!("engine-close-{}", session.id), "关闭").on_click(
                move |_, _, app| view::request_close_session(close.clone(), id.clone(), app),
            ),
        );
        row = row.child(actions);

        if confirm {
            let yes = entity.clone();
            let no = entity.clone();
            row = row.child(confirm_bar(
                theme,
                "关闭会话会连带清理它的临时表，编辑器里的结果集会失效。",
                "关闭",
                move |app| view::confirm_close_session(yes.clone(), app),
                move |app| view::cancel_confirm_close(no.clone(), app),
            ));
        }
        list = list.child(row);
    }

    let tail = if view.confirm_close.as_deref() == Some(view::ALL_SESSIONS) {
        let yes = entity.clone();
        let no = entity.clone();
        confirm_bar(
            theme,
            "全部关闭会让编辑器里的结果集全部失效（系统会话保留）。",
            "全部关闭",
            move |app| view::confirm_close_all(yes.clone(), app),
            move |app| view::cancel_confirm_close(no.clone(), app),
        )
    } else {
        let ask_all = entity.clone();
        div().h_flex().w_full().justify_end().child(
            view::panel_button("engine-close-all", "全部关闭")
                .on_click(move |_, _, app| view::request_close_all(ask_all.clone(), app)),
        )
    };
    block.child(list).child(tail)
}

/// 二次确认条：说清后果 + 确认 / 不了。
fn confirm_bar(
    theme: &Theme,
    warning: &str,
    confirm_label: &str,
    on_confirm: impl Fn(&mut App) + 'static,
    on_cancel: impl Fn(&mut App) + 'static,
) -> Div {
    div()
        .v_flex()
        .w_full()
        .gap_2()
        .px_2()
        .py_1()
        .rounded_sm()
        .bg(theme.colors.warning.alpha(0.10))
        .text_xs()
        .text_color(theme.colors.warning)
        .child(warning.to_string())
        .child(
            div()
                .h_flex()
                .justify_end()
                .gap_1()
                .child(
                    view::panel_button("engine-confirm-yes", confirm_label)
                        .on_click(move |_, _, app| on_confirm(app)),
                )
                .child(
                    view::panel_button("engine-confirm-no", "不了")
                        .on_click(move |_, _, app| on_cancel(app)),
                ),
        )
}

/// 库与临时存储（§2.5）：每库体积 + 溢写文件 + 临时目录 + 上限。
fn storage_block(theme: &Theme, snapshot: &EngineSnapshot) -> Div {
    let mut rows = div().v_flex().w_full().gap_1();
    for database in &snapshot.databases {
        rows = rows.child(
            div()
                .h_flex()
                .w_full()
                .items_center()
                .gap_2()
                .text_xs()
                .child(
                    div()
                        .w(rems(ui::STORAGE_LABEL_WIDTH))
                        .flex_none()
                        .text_color(theme.colors.foreground)
                        .child(format::database_label(&database.name)),
                )
                .child(
                    div()
                        .flex_1()
                        .text_color(theme.colors.muted_foreground)
                        .child(format!(
                            "{} · 块 {}/{} · wal {}",
                            database.name,
                            database.used_blocks,
                            database.total_blocks,
                            format::human_bytes(database.wal_bytes)
                        )),
                )
                .child(
                    div()
                        .flex_none()
                        .text_color(theme.colors.foreground)
                        .child(format::human_bytes(database.bytes)),
                ),
        );
    }
    div()
        .v_flex()
        .w_full()
        .gap_2()
        .child(section_title(theme, "库与临时存储"))
        .child(rows)
        .child(
            div()
                .v_flex()
                .gap_1()
                .text_xs()
                .text_color(theme.colors.muted_foreground)
                .child(format!(
                    "溢写文件 {} 个 · {}",
                    snapshot.temp_files.len(),
                    format::human_bytes(snapshot.temp_file_bytes())
                ))
                .child(format!("临时目录 {}", snapshot.settings.temp_directory))
                .child(format!("溢写上限 {}", snapshot.settings.max_temp_text)),
        )
}

/// 行内提示（§5）：成功 / 被拦一句话，不弹 toast。
fn note_line(theme: &Theme, view: &EngineHealthView) -> Div {
    let Some(note) = &view.note else {
        return div().h(rems(0.));
    };
    let color = if note.contains("只读") || note.contains("失败") || note.contains("接受") {
        theme.colors.warning
    } else {
        theme.colors.success
    };
    div()
        .w_full()
        .text_xs()
        .text_color(color)
        .child(note.clone())
}

fn section_title(theme: &Theme, text: &str) -> Div {
    div()
        .w_full()
        .text_xs()
        .text_color(theme.colors.muted_foreground)
        .child(text.to_string())
}

fn level_color(level: HealthLevel, theme: &Theme) -> Hsla {
    match level {
        HealthLevel::Danger => theme.colors.danger,
        HealthLevel::High => theme.colors.warning,
        HealthLevel::Normal => theme.colors.success,
        HealthLevel::NotStarted => theme.colors.muted_foreground,
    }
}

/// 预设 chip：选中态用主色，未选中用次级底色；点击写设置。
fn chip(
    theme: &Theme,
    id: impl Into<ElementId>,
    label: String,
    active: bool,
    on_click: impl Fn(&mut App) + 'static,
) -> impl IntoElement {
    let (bg, fg, hover) = if active {
        (
            theme.colors.primary,
            theme.colors.primary_foreground,
            theme.colors.primary_active,
        )
    } else {
        (
            theme.colors.secondary,
            theme.colors.secondary_foreground,
            theme.colors.secondary_hover,
        )
    };
    div()
        .id(id.into())
        .h_flex()
        .items_center()
        .px_2()
        .py_1()
        .rounded_sm()
        .cursor_pointer()
        .text_xs()
        .bg(bg)
        .text_color(fg)
        .hover(move |style| style.bg(hover))
        .child(label)
        .on_click(move |_, _, app| on_click(app))
}
