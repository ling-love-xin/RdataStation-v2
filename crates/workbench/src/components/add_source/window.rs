//! 「加源」独立窗口：向导本体。
//!
//! 为什么从 `Dialog` 换成真实窗口（2026-12-20 用户拍板）：加源是设计器不是确认框——
//! 三栏（表 / 列映射 / 读入参数）+ 列映射表 + SQL 预览，塞进 900/1180px 的对话框里
//! 只能靠「宽度写死 + 高度 = 视口 × 0.7 + 三栏内部各自滚动」硬撑，用户要的「默认尺寸
//! 可自己拉」在 Dialog 上做不到（gpui-kit 的 `Dialog` 只暴露 `w / max_w / margin_top`）。
//! 换成系统窗口后：拖边框改大小是原生行为，内容用 `size_full()` 填满，三栏跟着变宽。
//!
//! 结构（对应原型 `#stepMap` 的行序）：
//!
//! ```text
//! TitleBar（标题 + 副标，兼当拖动区）
//! 步骤条
//! 当前步内容（映射步填满剩余高度，内部三栏各自滚动；其余步整页滚动）
//! 底栏（左：改 SQL / 映射 SQL 预览与编辑 + 一句说明；右：上一步 / 取消 / 下一步）
//! ```
//!
//! 状态：`Wizard` 仍在 `Rc<RefCell<_>>` 里（与各步渲染函数共用），本视图只持句柄。
//! 重绘桥：`Shared::notify_host` 原本打给主窗口，窗口里换成「通知本视图」——各步的
//! 动作代码因此一行都不用改；关窗时再用原宿主那份把主窗口刷一次（数据面板要跟着变）。

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::base::{Disableable as _, StyledExt as _};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{InputState, Textarea, TextareaState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{Root, Sizable as _, Theme};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use shared::i18n::{tr, tr_dyn};
use workbench_shell::window_title::WindowTitleBar;

use super::dialog::{
    MapInputs, advance_wizard, check_step, db_step, ensure_map_inputs, file_step, kind_step,
    mapping_step, name_of, placeholder_step, run_step, step_bar, taken_schemas,
};
use super::registry_host;
use super::registry_model::{RegTab, RegistryModel};
use super::registry_view::{RegistryActions, registry_page};
use super::state::{SourceKind, Step, Wizard};
use crate::panels::Shared;

/// 窗口的两态：默认落在**向导首屏（选类型）**——点「加源」就是加源，
/// 不是先看一张登记表；登记表仍从首屏的「返回登记」进（那里能直接改行）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Screen {
    Registry,
    Wizard,
}

/// 默认窗口尺寸：够摆下 190 + 主栏 + 250 三栏，且列映射表不用横向挤。
const DEFAULT_WIDTH: f32 = 1180.0;
const DEFAULT_HEIGHT: f32 = 840.0;
/// 再窄三栏就摆不开了（左 190 + 右 250 + 中间至少 420）。
const MIN_WIDTH: f32 = 960.0;
const MIN_HEIGHT: f32 = 620.0;

/// 同一时刻只留一个加源窗口：它承载的是一份草稿，开两份会互相看不见对方扫出来的结果。
type WindowSlot = Rc<RefCell<Option<(AnyWindowHandle, WeakEntity<AddSourceWindow>)>>>;

thread_local! {
    static OPEN: WindowSlot = Rc::new(RefCell::new(None));
}

/// 打开「加源」窗口（唯一入口：数据对象面板工具栏）。
///
/// `_window` 只为了和其它「打开面板」的签名一致：新窗口由 `cx.open_window` 自己开，
/// 不寄生在当前窗口上（这正是它与旧 Dialog 版的区别）。
pub fn open_add_source(shared: Shared, _window: &mut Window, cx: &mut App) {
    // 已有活窗口就只把它提到前面，不重开（同「能力扩展」窗口的口径）
    let existing = OPEN.with(|slot| slot.borrow().clone());
    if let Some((handle, view)) = existing {
        let alive = view.upgrade().is_some()
            && handle
                .update(cx, |_, window, _| window.activate_window())
                .is_ok();
        if alive {
            return;
        }
        OPEN.with(|slot| *slot.borrow_mut() = None);
    }

    // 窗口名与窗口内标题同源（都吃「添加数据源」这一个 key），见
    // `workbench_shell::window_title`：自绘标题栏时 `TitleBar::window_options()` 不带 OS 标题，
    // 任务栏 / Alt+Tab 会是空白（2026-12-21 用户实机指出「用了那么多真实窗口为什么没名字」）。
    let mut options = workbench_shell::window_title::window_options(tr("添加数据源"));
    options.window_bounds = Some(WindowBounds::Windowed(Bounds::centered(
        None,
        size(px(DEFAULT_WIDTH), px(DEFAULT_HEIGHT)),
        cx,
    )));
    options.window_min_size = Some(size(px(MIN_WIDTH), px(MIN_HEIGHT)));

    let view_slot: Rc<RefCell<Option<Entity<AddSourceWindow>>>> = Rc::new(RefCell::new(None));
    let view_slot_in = view_slot.clone();
    let origin = shared.clone();
    let open = cx.open_window(options, move |window, cx| {
        let view = cx.new(|cx| AddSourceWindow::new(origin.clone(), window, cx));
        // 独立窗口也是应用窗口：材质跟用户设置走
        settings::SettingsService::apply_window_material(window, cx);
        *view_slot_in.borrow_mut() = Some(view.clone());
        cx.new(|cx| Root::new(view, window, cx))
    });

    cx.spawn(async move |_cx| match open.await {
        Ok(handle) => {
            let view = view_slot.borrow_mut().take();
            if let Some(view) = view {
                OPEN.with(|slot| *slot.borrow_mut() = Some((handle.into(), view.downgrade())));
            }
        }
        Err(err) => {
            eprintln!("[add-source] 打开「加源」窗口失败: {err}");
        }
    })
    .detach();

    // 打开动作本身要让主窗口知道（面板上的按钮态）；真正的刷新在关窗那次
    shared.notify_host(cx);
}

/// 加源窗口本体：只做「把当前步画出来 + 收动作」，状态全在 `Wizard` 里。
pub struct AddSourceWindow {
    /// 自己的弱引用：按钮回调是 `Fn`，关窗要现取（回调里不能再借 `self`）
    view: WeakEntity<AddSourceWindow>,
    wizard: Rc<RefCell<Wizard>>,
    name_input: Entity<InputState>,
    alias_input: Entity<InputState>,
    schemas_input: Entity<InputState>,
    exclude_input: Entity<InputState>,
    sql_editor: Entity<TextareaState>,
    map_inputs: MapInputs,
    /// 一份把 `host_redraw` 换成「通知本窗口」的 `Shared`：各步动作仍调 `notify_host`
    shared: Shared,
    /// 原宿主共享态（关窗时用它把主窗口 / 数据面板刷一次）
    origin: Shared,
    /// 登记页 / 向导
    screen: Rc<Cell<Screen>>,
    /// 登记页的两个 tab（库里的行 + 状态 + 消息区）
    registry: Rc<RefCell<RegistryModel>>,
}

impl AddSourceWindow {
    fn new(origin: Shared, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let taken = taken_schemas(&origin);
        let name_input = cx.new(|cx| InputState::new(window, cx).placeholder(tr("源名（可中文）")));
        let alias_input =
            cx.new(|cx| InputState::new(window, cx).placeholder(tr("catalog 名（ascii）")));
        let schemas_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(tr("留空 = 自动（文件源按源名派生 schema）"))
        });
        // 预检步的 SQL 编辑器（多行）。值以编辑器为准，动作发生时再收进 `Wizard.sql`
        let sql_editor = cx.new(|cx| TextareaState::new(window, cx).rows(14));
        // 排除规则的追加框（原型第 2B 节的 chips）
        let exclude_input = cx.new(|cx| InputState::new(window, cx).placeholder(tr("排除名")));

        // 重绘桥：本窗口自己就是宿主，`notify_host` 改成通知本视图
        let mut shared = origin.clone();
        let view = cx.entity().downgrade();
        let weak = view.clone();
        shared.host_redraw = Rc::new(RefCell::new(Some(Rc::new(move |cx: &mut App| {
            let _ = weak.update(cx, |_, cx| cx.notify());
        }))));

        Self {
            view,
            wizard: Rc::new(RefCell::new(Wizard::new(taken))),
            name_input,
            alias_input,
            schemas_input,
            exclude_input,
            sql_editor,
            map_inputs: Rc::new(RefCell::new(std::collections::HashMap::new())),
            shared,
            origin,
            screen: Rc::new(Cell::new(Screen::Wizard)),
            registry: Rc::new(RefCell::new(RegistryModel::new())),
        }
    }

    /// 进登记页：从项目库整体重读三个面（源 / 凭据 / 现状）。
    fn reload_registry(&self, _cx: &App) {
        registry_host::load(&self.origin, &self.registry);
    }

    /// 登记页的动作集合（回主线程后再刷自己一次）。
    fn registry_actions(&self, _cx: &App) -> RegistryActions {
        let view = self.view.clone();
        let notify = {
            let view = view.clone();
            move |cx: &mut App| {
                let _ = view.update(cx, |_, cx| cx.notify());
            }
        };
        let shared = self.origin.clone();
        let model = self.registry.clone();
        let shared_open = shared.clone();
        let rebind = Rc::new(move |cx: &mut App| {
            let _ = view.update(cx, |this, cx| {
                this.reload_registry(cx);
                cx.notify();
            });
        });

        let on_tab = {
            let model = model.clone();
            let notify = notify.clone();
            Rc::new(move |tab: RegTab, _window: &mut Window, cx: &mut App| {
                model.borrow_mut().set_tab(tab);
                notify(cx);
            })
        };
        let on_add_source = {
            let shared = shared_open.clone();
            let model = model.clone();
            let rebind = rebind.clone();
            Rc::new(move |window: &mut Window, cx: &mut App| {
                // 「增加源」= 一张登记表单（用户口径：这块就是表单，不是长向导）
                registry_host::open_source_form(window, cx, shared.clone(), model.clone());
                rebind(cx);
            })
        };
        let on_add_cred = {
            let shared = shared.clone();
            let model = model.clone();
            let rebind = rebind.clone();
            Rc::new(move |window: &mut Window, cx: &mut App| {
                registry_host::open_cred_picker(window, cx, shared.clone(), model.clone());
                rebind(cx);
            })
        };
        let on_edit_source = {
            let shared = shared.clone();
            let model = model.clone();
            let rebind = rebind.clone();
            Rc::new(move |id: &str, window: &mut Window, cx: &mut App| {
                registry_host::open_source_edit(window, cx, shared.clone(), model.clone(), id);
                rebind(cx);
            })
        };
        let on_toggle_source = {
            let shared = shared.clone();
            let model = model.clone();
            let rebind = rebind.clone();
            Rc::new(
                move |id: &str, enabled: bool, _window: &mut Window, cx: &mut App| {
                    registry_host::set_enabled(&shared, &model, id, enabled);
                    rebind(cx);
                },
            )
        };
        let on_delete_source = {
            let shared = shared.clone();
            let model = model.clone();
            let rebind = rebind.clone();
            Rc::new(move |id: &str, _window: &mut Window, cx: &mut App| {
                registry_host::delete_source(&shared, &model, id);
                rebind(cx);
            })
        };
        let on_mount_source = {
            let shared = shared.clone();
            let model = model.clone();
            let rebind = rebind.clone();
            Rc::new(move |id: &str, _window: &mut Window, cx: &mut App| {
                let _ = registry_host::mount(&shared, &model, id).map_err(|reason| {
                    model.borrow_mut().note(reason);
                });
                // 挂上之后面板要能看见新 catalog
                shared.notify_host(cx);
                rebind(cx);
            })
        };
        let on_unmount_source = {
            let shared = shared.clone();
            let model = model.clone();
            let rebind = rebind.clone();
            Rc::new(move |id: &str, _window: &mut Window, cx: &mut App| {
                registry_host::unmount(&shared, &model, id);
                shared.notify_host(cx);
                rebind(cx);
            })
        };
        let on_add_file = {
            let shared = shared.clone();
            let model = model.clone();
            let rebind = rebind.clone();
            Rc::new(move |window: &mut Window, cx: &mut App| {
                super::file_form_window::open_file_form(
                    shared.clone(),
                    model.clone(),
                    None,
                    window,
                    cx,
                );
                rebind(cx);
            })
        };
        let on_edit_file = {
            let shared = shared.clone();
            let model = model.clone();
            let rebind = rebind.clone();
            Rc::new(move |id: &str, window: &mut Window, cx: &mut App| {
                super::file_form_window::open_file_form(
                    shared.clone(),
                    model.clone(),
                    Some(id.to_string()),
                    window,
                    cx,
                );
                rebind(cx);
            })
        };
        let on_delete_file = {
            let shared = shared.clone();
            let model = model.clone();
            let rebind = rebind.clone();
            Rc::new(move |id: &str, _window: &mut Window, cx: &mut App| {
                if let Err(reason) = registry_host::delete_file(&shared, &model, id) {
                    model.borrow_mut().note(reason);
                }
                rebind(cx);
            })
        };
        let on_edit_cred = {
            let shared = shared.clone();
            let model = model.clone();
            let rebind = rebind.clone();
            Rc::new(move |id: &str, window: &mut Window, cx: &mut App| {
                let hit = model.borrow().cred(id).cloned();
                match hit {
                    Some(cred) => {
                        let kind = cred.secret_type.clone();
                        // 表单是**独立小窗**（与「密钥」窗口同一入口）
                        crate::components::cred_manager::open_cred_form_window(
                            shared.clone(),
                            model.clone(),
                            &kind,
                            Some(cred),
                            window,
                            cx,
                        );
                    }
                    None => model.borrow_mut().note("这条凭据已经不在了"),
                }
                rebind(cx);
            })
        };
        let on_delete_cred = {
            let shared = shared.clone();
            let model = model.clone();
            let rebind = rebind.clone();
            Rc::new(move |id: &str, _window: &mut Window, cx: &mut App| {
                registry_host::delete_cred(&shared, &model, id);
                rebind(cx);
            })
        };

        // 表源三个动作：本窗口（加源向导 + 登记页）也会画到「表」tab，接成与设置窗口同一份实现
        let on_reload_table = {
            let shared = shared.clone();
            Rc::new(move |name: &str, _window: &mut Window, cx: &mut App| {
                crate::components::data_objects_load::reload_table_source(&shared, name, cx);
            })
        };
        let on_rename_table = {
            let shared = shared.clone();
            Rc::new(move |name: &str, window: &mut Window, cx: &mut App| {
                crate::components::data_objects_load::open_rename_temp_dialog(
                    &shared, name, window, cx,
                );
            })
        };
        let on_delete_table = {
            let shared = shared.clone();
            Rc::new(move |name: &str, _window: &mut Window, cx: &mut App| {
                crate::components::data_objects_load::drop_temp_source(&shared, name, cx);
            })
        };

        RegistryActions {
            on_tab,
            on_add_source,
            on_add_file,
            on_add_cred,
            on_edit_source,
            on_toggle_source,
            on_delete_source,
            on_mount_source,
            on_unmount_source,
            on_edit_file,
            on_delete_file,
            on_edit_cred,
            on_delete_cred,
            on_reload_table,
            on_rename_table,
            on_delete_table,
        }
    }

    /// 关窗：先让主窗口重画（数据面板的源段 / 文件层要跟着变），再移除本窗口。
    fn close(&self, window: &mut Window, cx: &mut App) {
        self.origin.notify_host(cx);
        window.remove_window();
    }

    /// 底栏：左端入口 + 右侧步进按钮（原型 `.dlg-f` 的排布）。
    fn footer(&self, theme: &Theme, cx: &App) -> impl IntoElement {
        let name = name_of(&self.name_input, cx);
        let alias = name_of(&self.alias_input, cx);
        let sql_now = self.sql_editor.read(cx).value().to_string();
        let wizard = self.wizard.borrow();
        let shared = self.shared.clone();
        let state = self.wizard.clone();

        let foot_note = match wizard.step {
            Step::Kind => tr("选类型 · 下一步才是配置"),
            Step::Configure if wizard.kind == Some(SourceKind::Database) => {
                tr("挂载就是 ATTACH；凭据勾了才落盘")
            }
            Step::Configure => tr("扫描不建任何对象；先看清单，再决定列怎么落"),
            Step::Mapping => tr("映射只改生成的 SQL；确认后可去预检"),
            Step::Scan => tr("预检通过才执行；失败整源回滚"),
            Step::Run => tr(""),
        };

        let mut left = div().flex_1().h_flex().items_center().gap_3();
        // 配置步给「改 SQL」→ 进预检页那支编辑器；映射步给「映射 SQL 预览与编辑」→ 弹窗编辑器
        if wizard.step == Step::Mapping {
            let can = wizard.can_advance_with_sql(&name, &alias, &sql_now);
            let seed = if wizard.sql_edited {
                wizard.sql_text().to_string()
            } else {
                engine::duckdb::file_source::plan(&wizard.draft)
            };
            let editor_popup = self.sql_editor.clone();
            let state_popup = state.clone();
            let shared_popup = shared.clone();
            left = left.child(
                Button::new("add-source-sql-popup")
                    .ghost()
                    .small()
                    .label(tr("映射 SQL 预览与编辑"))
                    .disabled(!can)
                    .on_click(move |_, window, cx| {
                        let seed = seed.clone();
                        editor_popup.update(cx, |editor, cx| editor.set_value(seed, window, cx));
                        open_sql_popup(
                            window,
                            cx,
                            state_popup.clone(),
                            shared_popup.clone(),
                            editor_popup.clone(),
                        );
                    }),
            );
        }
        let jump_label = match wizard.step {
            Step::Configure => Some(tr("改 SQL（配置映射）")),
            _ => None,
        };
        if let Some(label) = jump_label {
            let can = wizard.can_advance_with_sql(&name, &alias, &sql_now);
            let shared_jump = shared.clone();
            let state_jump = state.clone();
            let input_jump = self.name_input.clone();
            let alias_jump = self.alias_input.clone();
            let schemas_jump = self.schemas_input.clone();
            let editor_jump = self.sql_editor.clone();
            left = left.child(
                Button::new(SharedString::from(format!(
                    "add-source-jump-{}",
                    wizard.step as u8
                )))
                .ghost()
                .small()
                .label(SharedString::from(label))
                .disabled(!can)
                .on_click(move |_, window, cx| {
                    advance_wizard(
                        &state_jump,
                        &shared_jump,
                        &input_jump,
                        &alias_jump,
                        &schemas_jump,
                        &editor_jump,
                        window,
                        cx,
                    );
                }),
            );
        }
        left = left.child(
            div()
                .text_size(px(10.5))
                .text_color(theme.colors.muted_foreground)
                .child(foot_note),
        );

        let mut right = div().h_flex().items_center().gap_2();
        if wizard.step.prev().is_some() {
            let shared_back = shared.clone();
            let state_back = state.clone();
            right = right.child(
                Button::new("add-source-back")
                    .ghost()
                    .label(tr("上一步"))
                    .on_click(move |_, _window, cx| {
                        if state_back.borrow_mut().back() {
                            shared_back.notify_host(cx);
                        }
                    }),
            );
        } else {
            // 第一步的"上一步"就是回登记页
            let view_back = self.view.clone();
            let screen_back = self.screen.clone();
            right = right.child(
                Button::new("add-source-back-registry")
                    .ghost()
                    .label(tr("返回登记"))
                    .on_click(move |_, _window, cx| {
                        screen_back.set(Screen::Registry);
                        let _ = view_back.update(cx, |this, cx| {
                            this.reload_registry(cx);
                            cx.notify();
                        });
                    }),
            );
        }
        let close_self = self.weak_close(cx);
        right = right.child(
            Button::new("add-source-cancel")
                .secondary()
                .label(tr("取消"))
                .on_click(move |_, window, cx| close_self(window, cx)),
        );

        if wizard.step != Step::Run {
            let can = wizard.can_advance_with_sql(&name, &alias, &sql_now);
            // 主按钮文案随步变：配置=扫描并映射/挂载，映射=确认映射，预检=去执行
            let next_label = match wizard.step {
                Step::Configure if wizard.kind == Some(SourceKind::Database) => "挂载",
                Step::Configure => "扫描并映射",
                Step::Mapping => "确认映射",
                Step::Scan => "去执行",
                _ => "下一步",
            };
            let shared_next = shared.clone();
            let state_next = state.clone();
            let input_next = self.name_input.clone();
            let alias_next = self.alias_input.clone();
            let schemas_next = self.schemas_input.clone();
            let editor_next = self.sql_editor.clone();
            right = right.child(
                Button::new("add-source-next")
                    .primary()
                    .label(tr_dyn(next_label))
                    .disabled(!can)
                    .on_click(move |_, window, cx| {
                        advance_wizard(
                            &state_next,
                            &shared_next,
                            &input_next,
                            &alias_next,
                            &schemas_next,
                            &editor_next,
                            window,
                            cx,
                        );
                    }),
            );
        } else if wizard.run.as_ref().is_some_and(|run| run.ok) {
            let close_self = self.weak_close(cx);
            right = right.child(
                Button::new("add-source-finish")
                    .primary()
                    .label(tr("完成"))
                    .on_click(move |_, window, cx| close_self(window, cx)),
            );
        }

        div()
            .h_flex()
            .w_full()
            .items_center()
            .gap_2()
            .px_4()
            .py_2()
            .border_t_1()
            .border_color(theme.colors.border)
            .child(left)
            .child(right)
    }

    /// 关窗闭包：按钮回调是 `Fn`，每次点都现取一份（`Rc` 里的状态是共享的）
    fn weak_close(&self, _cx: &App) -> impl Fn(&mut Window, &mut App) + use<> {
        let view = self.view.clone();
        move |window, cx| {
            if let Some(view) = view.upgrade() {
                view.update(cx, |this, cx| this.close(window, cx));
            }
        }
    }
}

impl Render for AddSourceWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // 进窗口那次先把库里的行读进来（之后每次动作后由 `rebind` 重读）
        if self.registry.borrow().rows().is_empty() && self.registry.borrow().creds().is_empty() {
            self.reload_registry(cx);
        }
        // 映射步要现建输入框实体（`cx.new` 要 &mut App），必须排在取 theme 之前
        if self.wizard.borrow().step == Step::Mapping {
            ensure_map_inputs(&self.wizard, &self.map_inputs, window, cx);
        }
        let theme = cx.theme().clone();

        // ── 登记页：两 tab + 表 + 消息区（默认落这里） ──
        if self.screen.get() == Screen::Registry {
            let actions = self.registry_actions(cx);
            let model = self.registry.borrow().clone();
            // 标题栏：窗口名恒为「添加数据源」，副标题标当前页（登记 / 向导）。
            let header = WindowTitleBar::new(tr("添加数据源"))
                .icon(IconName::Plus)
                .subtitle(tr("一行 = 一条 ATTACH：先登记，下次开会话自动挂上"))
                .right({
                    // 向导（数据库 / 文件都从这里进）：首屏选类型，与面板「加源」同一个落点
                    let screen = self.screen.clone();
                    let view = self.view.clone();
                    let wizard_ref = self.wizard.clone();
                    let origin = self.origin.clone();
                    Button::new("reg-goto-wizard")
                        .ghost()
                        .small()
                        .label(tr("加源向导"))
                        .on_click(move |_, _window, cx| {
                            let taken = taken_schemas(&origin);
                            *wizard_ref.borrow_mut() = Wizard::new(taken);
                            screen.set(Screen::Wizard);
                            let _ = view.update(cx, |_, cx| cx.notify());
                        })
                });
            return div()
                .size_full()
                .v_flex()
                .bg(theme.colors.background)
                .text_color(theme.colors.foreground)
                .child(header)
                .child(
                    div()
                        .v_flex()
                        .flex_1()
                        .min_h(px(0.0))
                        .px_4()
                        .py_2()
                        .child(registry_page(&model, &theme, actions)),
                )
                .child(
                    div()
                        .h_flex()
                        .w_full()
                        .justify_end()
                        .gap_2()
                        .px_4()
                        .py_2()
                        .border_t_1()
                        .border_color(theme.colors.border)
                        .child(
                            Button::new("reg-close")
                                .small()
                                .label(tr("关闭"))
                                .on_click({
                                    let close = self.weak_close(cx);
                                    move |_, window, cx| close(window, cx)
                                }),
                        ),
                )
                .into_any_element();
        }

        let name = name_of(&self.name_input, cx);
        let wizard = self.wizard.borrow();
        let shared = self.shared.clone();
        let state = self.wizard.clone();

        let header = WindowTitleBar::new(tr("添加数据源"))
            .icon(IconName::Plus)
            .subtitle(tr("把外部数据挂进这个项目的分析实例"));

        let mapping = wizard.step == Step::Mapping;
        // 映射步的内容要吃满剩余高度（三栏等高的前提）：基础容器在有确定高度时才生效
        let content = div()
            .v_flex()
            .w_full()
            .gap_3()
            .when(mapping, |this| this.h_full());
        let content = match (wizard.step, wizard.kind) {
            (Step::Kind, _) => {
                content.child(kind_step(&wizard, &theme, shared.clone(), state.clone()))
            }
            (Step::Configure, Some(SourceKind::File)) => content.child(file_step(
                &wizard,
                &theme,
                shared.clone(),
                state.clone(),
                self.name_input.clone(),
                self.schemas_input.clone(),
                self.exclude_input.clone(),
                &name,
            )),
            (Step::Configure, Some(SourceKind::Database)) => content.child(db_step(
                &wizard,
                &theme,
                shared.clone(),
                state.clone(),
                self.alias_input.clone(),
                self.schemas_input.clone(),
            )),
            (Step::Mapping, Some(SourceKind::File)) => content.child(mapping_step(
                &wizard,
                &theme,
                shared.clone(),
                state.clone(),
                &self.map_inputs,
            )),
            (Step::Scan, _) => content.child(check_step(
                &wizard,
                &theme,
                &self.sql_editor,
                shared.clone(),
                state.clone(),
                cx,
            )),
            (Step::Run, _) => content.child(run_step(
                &wizard,
                &theme,
                &self.sql_editor,
                shared.clone(),
                state.clone(),
            )),
            // 类型还没选时不该走到后面几步；真到了也只说清"还没选类型"
            (step, _) => content.child(placeholder_step(step, &theme)),
        };
        drop(wizard);
        // 映射步自己填满剩余高度（三栏内部各自滚动）；其余步整页滚动，窗口不再被内容撑高
        let body = div()
            .v_flex()
            .w_full()
            .flex_1()
            .min_h(px(0.0))
            .child(step_bar(&self.wizard.borrow(), &theme))
            .child(if mapping {
                div()
                    .v_flex()
                    .w_full()
                    .flex_1()
                    .min_h(px(0.0))
                    // 映射步的内容自己吃满这段剩余高度（根上是 `h_full`）
                    .child(content)
                    .into_any_element()
            } else {
                div()
                    .v_flex()
                    .w_full()
                    .flex_1()
                    .min_h(px(0.0))
                    .overflow_y_scrollbar()
                    .child(content)
                    .into_any_element()
            });

        div()
            .size_full()
            .v_flex()
            .bg(theme.colors.background)
            .text_color(theme.colors.foreground)
            .child(header)
            // 必须 `v_flex`：裸 `div()` 不是 flex 容器，`flex_1` 在这层失效，
            // 结果是内层全部退成内容高度（映射三栏各按自身内容高、被 `h_flex` 垂直居中）。
            .child(
                div()
                    .v_flex()
                    .flex_1()
                    .min_h(px(0.0))
                    .px_4()
                    .py_2()
                    .child(body),
            )
            .child(self.footer(&theme, cx))
            .into_any_element()
    }
}

/// 映射 SQL 的弹窗编辑器（映射步底栏按钮进来的那枚）。
///
/// 口径：「应用」= 这段就是最终要执行的（`sql_edited = true`）；「取消」不动状态；
/// 「从配置重新生成」丢掉手改、回到 `plan()`——弹窗自己盖在窗口上，不跳步。
fn open_sql_popup(
    window: &mut Window,
    cx: &mut App,
    state: Rc<RefCell<Wizard>>,
    shared: Shared,
    editor: Entity<TextareaState>,
) {
    use gpui_kit::component::dialog::DialogFooter;

    window.open_dialog(cx, move |dialog, _window, _cx| {
        let body_editor = editor.clone();
        let apply_editor = editor.clone();
        let state_apply = state.clone();
        let shared_apply = shared.clone();
        let regen_editor = editor.clone();
        let state_regen = state.clone();
        let shared_regen = shared.clone();

        let footer = DialogFooter::new()
            .child(
                Button::new("add-source-sql-regen")
                    .secondary()
                    .small()
                    .label(tr("从配置重新生成"))
                    .on_click(move |_, window, cx| {
                        let sql = {
                            let mut wizard = state_regen.borrow_mut();
                            wizard.regenerate_sql();
                            wizard.sql_text().to_string()
                        };
                        regen_editor.update(cx, |editor, cx| editor.set_value(sql, window, cx));
                        shared_regen.notify_host(cx);
                    }),
            )
            .child(
                Button::new("add-source-sql-cancel")
                    .ghost()
                    .small()
                    .label(tr("取消"))
                    .on_click(|_, window, cx| window.close_dialog(cx)),
            )
            .child(
                Button::new("add-source-sql-apply")
                    .primary()
                    .small()
                    .label(tr("应用"))
                    .on_click(move |_, window, cx| {
                        let sql = apply_editor.read(cx).value().to_string();
                        state_apply.borrow_mut().set_sql(sql);
                        shared_apply.notify_host(cx);
                        window.close_dialog(cx);
                    }),
            );

        dialog
            .title(tr("映射 SQL"))
            .w(px(880.0))
            .child(Textarea::new(&body_editor).h(rems(24.0)))
            .footer(footer)
            .overlay_closable(false)
    });
}
