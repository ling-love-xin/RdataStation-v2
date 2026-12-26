// 责任: 编辑面板工具栏整条装配——最左模式控件（唯一不参与自定义的按钮位）、可横向滚动的段区
// （溢出时两端浮出箭头）、右对齐簇与 `···` 定制入口，按 `ToolbarModel` 摆成一条工具栏。
//
// 边界: 只摆放，不决定内容——段 / 格 / 开关态来自 `chrome::toolbar::ToolbarModel`，右簇来自
// `chrome::toolbar_right::RightCluster`；命令点击仍回 `EditorView::command_button` 的同一条
// `handle`（工具栏与键位层不各走一条路径）。
// 拆出本文件只为给 `panel::view` 的 `render()` 让出规模上限（门禁 ⑦：>1200 行硬拦），职责不变。
// 不拆理由: 段区 / 右簇 / 定制入口读的是同一帧的同一份 `EditorPanel`（布局 + 会话 + 只读态），
// 再拆成三四个文件只会把 `view` 在主文件与子文件之间借来借去；块级可复用的两处已经出去了
// （模板选择器在 `chrome/template_picker.rs`，右簇内容在 `chrome/toolbar_right.rs`），
// 这里留的是"把它们摆成一条"的装配代码，拆开就没有独立语义了。

use gpui_kit::base::Disableable as _;
use gpui_kit::base::StyledExt as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _, DropdownButton};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::toolbar::{Toolbar, ToolbarGroup};
use gpui_kit::component::{Sizable as _, Theme};
use gpui_kit::*;

use super::EditorView;
use crate::chrome::{CHROME_BORDER, mode_picker, template_picker, toolbar, toolbar_right};
use crate::dialogs;
use editor_model::toolbar::{GroupRender, ToolbarItemId};

impl EditorView {
    /// 一整条工具栏（不含状态栏）：前置固定区 + 可滚段区 + 右簇 + 定制入口
    pub(crate) fn toolbar_frame(
        &self,
        model: &toolbar::ToolbarModel,
        cluster: &toolbar_right::RightCluster,
        customize: AnyElement,
        cx: &App,
        theme: &Theme,
        entity: Entity<Self>,
        scroll_handle: ScrollHandle,
    ) -> AnyElement {
        let mut toolbar = Toolbar::new("editor-toolbar");
        for section in model.sections().iter() {
            // 段边界就是视觉分隔（布局的组界已折算成段）
            //
            // ElementId 用**组 id**，不用段序号：序号会随移动 / 切组 / 合并变化，而菜单与
            // Popover 的开关态都按 ElementId 记账——id 一漂，状态就串到别的段上（项目规范：
            // 重复元素的 id 用业务键，不用下标）。组 id 只保证进程内稳定（`decode` 时重编），
            // 对"同一次会话内重排"已经够用。
            let group = section.group;
            let mut row = ToolbarGroup::new(format!("editor-toolbar-section-{group}"));
            let entries = &section.entries;
            // 段怎么画由布局的 `render` 决定，不由"可见几件"猜（用户可在 `···` 面板逐组切换）：
            // - `Split`：左半首项键 + 右半 ▾ 菜单（默认形态）
            // - `Flat`：每件各自一格，全部露在工具栏上
            // - `HeadOnly`：只画首项，其余不露（成员仍在布局里，可在面板里改回来）
            match section.render {
                GroupRender::Split if entries.len() >= 2 => {
                    // 组 = 左半第一件（自己的图标 / 提示 / 点击）+ 右半 ▾（其余件）
                    let head = Self::command_button(&entries[0], entity.clone());
                    let rest: Vec<toolbar::Entry> = entries[1..].to_vec();
                    let menu_entity = entity.clone();
                    row = row.child(
                        DropdownButton::new(format!("editor-toolbar-group-{group}"))
                            .small()
                            .button(head)
                            .menu_accessibility_label(section.title)
                            .dropdown_menu(move |menu, _window, _cx| {
                                let mut menu = menu;
                                for entry in rest.iter() {
                                    let action = entry.action;
                                    let entry_entity = menu_entity.clone();
                                    menu = menu.item(
                                        PopupMenuItem::new(entry.title)
                                            .disabled(!entry.enabled)
                                            .on_click(move |_, window, cx| {
                                                entry_entity.update(cx, |this, this_cx| {
                                                    this.handle(action, window, this_cx);
                                                });
                                            }),
                                    );
                                }
                                menu
                            }),
                    );
                }
                // 只有一件的组：▾ 里空了没意义，退化成单键（与形态无关）
                _ if entries.len() == 1 => {
                    row = row.content(entry_slot(self, &entries[0], entity.clone()));
                }
                GroupRender::HeadOnly => {
                    row = row.content(entry_slot(self, &entries[0], entity.clone()));
                }
                // `Flat`（`Split` 多件已在上面的分支收口）
                _ => {
                    for entry in entries {
                        row = row.content(entry_slot(self, entry, entity.clone()));
                    }
                }
            }
            toolbar = toolbar.child(row);
        }

        // 最左的模式控件（唯一不参与自定义的按钮位）：它是控件不是命令，布局里没有对应项。
        // 放在可滚区之外：窄窗口挤的是命令按钮区，模式入口不会被横滚推走。
        let prefix = div()
            .id("editor-toolbar-prefix")
            .test_support()
            .debug_selector(|| "editor-toolbar-prefix".into())
            .h_flex()
            .flex_shrink_0()
            .items_center()
            .gap_1()
            .child(mode_picker::render(self.mode(), entity.clone(), cx))
            .child(
                div()
                    .mx_1()
                    .h_full()
                    // 前置簇与段区之间的发丝分隔线：与工具栏下界同一条线的粗细（`chrome::CHROME_BORDER`）
                    .w(CHROME_BORDER)
                    .bg(theme.colors.border),
            );

        // 工具栏：左边是可横向滚动的按钮区（溢出时两端浮出箭头），右边是固定右对齐簇，
        // 最右是 `···` 定制入口。滚区独占弹性宽度：窄窗口先挤按钮区，不动右簇。
        let offset_x = scroll_handle.offset().x;
        let max_off = scroll_handle.max_offset().x;
        // 内容宽于视口时 `max_offset` 为负（与 offset 同向，与旧栈同一判据）
        let has_overflow = max_off < Pixels::from(0.);
        let show_left = has_overflow && offset_x < Pixels::from(0.);
        let show_right = has_overflow && offset_x > max_off;
        // 单步约五个小图标按钮宽（工具栏 small 档按钮 ≈32px）
        let arrow_step = Pixels::from(160.);
        let mut viewport_box = div()
            .id("editor-toolbar-viewport-box")
            .relative()
            .h_full()
            .flex_1()
            .min_w_0()
            .child(
                div()
                    .id("editor-toolbar-viewport")
                    .test_support()
                    .flex_1()
                    .min_w_0()
                    // 原生横向滚动而不是 kit `Scrollable`：后者把内层元素 id 换成 `(id,"content")`，
                    // `editor-toolbar-customize` 等会脱离测试观测（旧栈实测结论，行为与 TabBar 同构）
                    .overflow_x_scroll()
                    .track_scroll(&scroll_handle)
                    .child(toolbar),
            );
        if show_left {
            let handle = scroll_handle.clone();
            viewport_box = viewport_box.child(
                div()
                    .absolute()
                    .left(Pixels::from(0.))
                    .top(Pixels::from(2.))
                    .bottom(Pixels::from(2.))
                    .v_flex()
                    .items_center()
                    .justify_center()
                    .child(
                        Button::new("editor-toolbar-scroll-left")
                            .ghost()
                            .small()
                            .icon(IconName::ChevronLeft)
                            .tooltip("向左滚动工具栏")
                            .bg(theme.colors.background.opacity(0.9))
                            .on_click(move |_, _, _| {
                                // 回看左侧：offset 趋近 0，最左即 0
                                let cur = handle.offset().x;
                                let next = (cur + arrow_step).min(Pixels::from(0.));
                                handle.set_offset(point(next, Pixels::from(0.)));
                            }),
                    ),
            );
        }
        if show_right {
            let handle = scroll_handle.clone();
            viewport_box = viewport_box.child(
                div()
                    .absolute()
                    .right(Pixels::from(0.))
                    .top(Pixels::from(2.))
                    .bottom(Pixels::from(2.))
                    .v_flex()
                    .items_center()
                    .justify_center()
                    .child(
                        Button::new("editor-toolbar-scroll-right")
                            .ghost()
                            .small()
                            .icon(IconName::ChevronRight)
                            .tooltip("向右滚动工具栏")
                            .bg(theme.colors.background.opacity(0.9))
                            .on_click(move |_, _, _| {
                                // 看右侧：offset 减小（更负），最右 clamp 到 max_offset
                                let cur = handle.offset().x;
                                let next = (cur - arrow_step).max(max_off);
                                handle.set_offset(point(next, Pixels::from(0.)));
                            }),
                    ),
            );
        }

        // 右对齐簇：通道 / 连接 / schema / 只读开关。
        //
        // 形态（用户裁决 2026-12-08，对齐 DBeaver 的 split button）：连接格与数据库格是
        // `DropdownButton` 的**两半**——左半是动作（点开「选择」弹窗：把候选摊成带副行的表），
        // 右半 `▾` 才是候选下拉菜单（同一份候选，激活的排前面）。此前三格被做成一整颗
        // `Button + dropdown_menu`，左半的动作与右半的菜单挤在同一个热区里。
        // 通道格只有一个动作（换执行通道），保持整颗点开菜单。
        //
        // 可选项全由宿主推来：可用性判断在 services 一处，ui 只摆（打勾 = 当前、置灰 = 不可选）。
        let mut right = div()
            .id("editor-toolbar-right")
            .test_support()
            .h_flex()
            .flex_shrink_0()
            .items_center()
            .gap_1();
        // 「在哪跑 / 跑在哪条连接 / 哪个库」三格合成一个框（用户裁决）：三颗按钮各自 ghost
        // 透明，靠外层这一圈凹槽底色区分「这是一组」——它们说的是同一件事（执行落点），
        // 与右侧的只读锁、最右的 `···` 不是同类。底色取 `muted`（`toolbar.background` 只比它
        // 深一档，单靠底色看不出框），再补 1px `border.variant` 让边界成立；圆角与内距都走
        // 主题 token，不写裸值。
        let mut exec_group = div()
            .id("editor-toolbar-exec-group")
            .test_support()
            .debug_selector(|| "editor-toolbar-exec-group".to_string())
            .h_flex()
            .flex_shrink_0()
            .items_center()
            .gap_0()
            .p_0p5()
            .rounded(theme.radius)
            .bg(theme.colors.muted)
            .border_1()
            .border_color(theme.colors.border_variant);
        if let Some(slot) = cluster.channel() {
            // 通道格内、文字左侧常驻一颗 `ⓘ`（用户裁决 2026-12-22）：三档各自的坑写进
            // 悬停文案（源库写回 / 加速只认本库 / 联邦要全限定），和文字同一个热区。
            let head = match cluster.channel_tooltip() {
                Some(tooltip) => cell_head("editor-toolbar-channel", slot)
                    .icon(IconName::Info)
                    .tooltip(tooltip),
                None => cell_head("editor-toolbar-channel", slot),
            };
            // 全是置灰项时退回"纯显示"：点了弹一个只有灰条的菜单，比不弹更糟
            if cluster.channel_switchable() {
                let current = self.panel.session().channel();
                let options = cluster.channel_menu().to_vec();
                let menu_entity = entity.clone();
                exec_group = exec_group.child(head.dropdown_menu(move |menu, _window, _cx| {
                    let mut menu = menu;
                    for option in options.iter() {
                        let channel = option.channel;
                        let item = PopupMenuItem::new(option.label.clone())
                            .disabled(!option.available)
                            .checked(channel == current);
                        // 不可用项不挂点击：置灰只是外观，真点了也不该发命令
                        let item_entity = menu_entity.clone();
                        menu = menu.item(if option.available {
                            item.on_click(move |_, window, cx| {
                                item_entity.update(cx, |this, this_cx| {
                                    this.request_channel(channel, window, this_cx);
                                });
                            })
                        } else {
                            item
                        });
                    }
                    menu
                }));
            } else {
                exec_group = exec_group.child(head.disabled(true));
            }
        }
        // 连接格**恒在**：它是这份文档"就地换/选执行器"的唯一入口。绑定时只写连接名
        // （schema / 库已独立成格），未绑定时写「选择连接」——启动那份空白 SQL、未选连接的
        // 新建查询、直接打开的 .sql 都靠它选第一条连接。
        let head = cell_action_head("editor-toolbar-connection", cluster.connection());
        // 只要**有得选**就做下拉：离线连接同样能点（选中即由宿主建连），所以不再靠 `available`
        // 决定能不能弹菜单——"文件元数据里没有连接信息"时，这一格就是打开连接的入口。
        // 只剩当前这一条绑定时才退回纯显示（点了没有别的落点）。
        if cluster.connection_switchable() {
            let rows = cluster
                .executor()
                .map(|model| model.rows().to_vec())
                .unwrap_or_default();
            let menu_rows = rows.clone();
            let note = cluster.connection_note();
            let menu_entity = entity.clone();
            // 左半动作：把同一份候选摊成弹窗（带 `已连线 / 未连线` 副行）。
            let pick_rows: Vec<dialogs::exec_target::Row> = rows
                .iter()
                .map(|row| match row.id.as_deref() {
                    Some(id) => dialogs::exec_target::Row::pick(
                        id.to_string(),
                        row.label.clone(),
                        Some(if row.available {
                            "已连线".to_string()
                        } else {
                            "未连线（选中即建连）".to_string()
                        }),
                        row.bound,
                    ),
                    None => dialogs::exec_target::Row::disabled(
                        row.label.clone(),
                        row.label.clone(),
                        Some("没有稳定连接 id，无法绑定".to_string()),
                    ),
                })
                .collect();
            let dlg_entity = entity.clone();
            let head = head.on_click(move |_, window, cx| {
                let entity = dlg_entity.clone();
                let rows = pick_rows.clone();
                dialogs::exec_target::open(
                    window,
                    cx,
                    "选择连接",
                    "还没有可选连接——先在数据导航栏新建一条",
                    rows,
                    move |chosen, window, cx| {
                        let Some(conn_id) = chosen else {
                            return;
                        };
                        entity.update(cx, |this, this_cx| {
                            this.request_bind(conn_id, window, this_cx);
                        });
                    },
                );
            });
            exec_group = exec_group.child(
                DropdownButton::new("editor-toolbar-connection")
                    .small()
                    .button(head)
                    // 右半 ▾：同一份候选的轻量菜单（激活的排前面，由 `executor_picker` 排好）
                    .dropdown_menu(move |menu, _window, _cx| {
                        let mut menu = menu;
                        // 补充说明（没有连接 / 只摆了前几行）：做成不可点的一行
                        if let Some(note) = note.as_deref() {
                            menu = menu.item(PopupMenuItem::new(note.to_string()).disabled(true));
                        }
                        for row in menu_rows.iter() {
                            let item = PopupMenuItem::new(row.label.clone()).checked(row.bound);
                            // 没有 id 的行不挂点击——绑定要的是连接 id，拿 label 去绑只会绑错库
                            let conn_id = row.id.clone();
                            let item_entity = menu_entity.clone();
                            menu = menu.item(match conn_id {
                                Some(conn_id) => item.on_click(move |_, window, cx| {
                                    let conn_id = conn_id.clone();
                                    item_entity.update(cx, |this, this_cx| {
                                        this.request_bind(conn_id, window, this_cx);
                                    });
                                }),
                                None => item.disabled(true),
                            });
                        }
                        menu
                    }),
            );
        } else {
            // 无可切换目标（只剩当前这一条，或宿主没推候选）：纯显示
            exec_group = exec_group.child(head.disabled(true));
        }
        // schema 格**恒在**：`public@business_db`（只有库或只有 schema 时单独显示），未绑连接
        // 时写「选择数据库」并置灰。候选取宿主导航缓存里的列表，选中后由宿主按方言下发
        // `SET search_path` / `USE`（SQLite·DuckDB 不改会话，只改文档绑定）。
        //
        // 「能点开」只看**有没有绑定连接**（用户裁决 2026-12-08）：路径/库名这一格点名字就该
        // 出弹窗，候选清单为空不是理由——弹窗里明说「先去导航展开这条连接」，右侧 ▾ 仍给
        // 「用连接默认」这条唯一落点比一颗死灰按钮有用。
        let head = cell_action_head("editor-toolbar-schema", cluster.schema());
        if cluster.connection_bound() {
            let options = cluster.schema_options().to_vec();
            let current = self.panel.session().schema().map(|name| name.to_string());
            let menu_entity = entity.clone();
            let menu_options = options.clone();
            let menu_current = current.clone();
            // 左半动作：同一份候选摊成弹窗（schema 格多一条「用连接默认」）。
            let mut pick_rows: Vec<dialogs::exec_target::Row> = options
                .iter()
                .map(|name| {
                    dialogs::exec_target::Row::pick(
                        name.clone(),
                        name.clone(),
                        None,
                        current.as_deref() == Some(name.as_str()),
                    )
                })
                .collect();
            if pick_rows.is_empty() {
                pick_rows.push(dialogs::exec_target::Row::disabled(
                    "还没有候选清单".to_string(),
                    "还没有候选清单".to_string(),
                    Some("先在数据导航栏展开这条连接，schema / 数据库才进得了这一格".to_string()),
                ));
            }
            pick_rows.push(dialogs::exec_target::Row::reset(
                "用连接默认",
                Some("跟连接自己的 search_path / 当前库走".to_string()),
                current.is_none(),
            ));
            let dlg_entity = entity.clone();
            let head = head.on_click(move |_, window, cx| {
                let entity = dlg_entity.clone();
                let rows = pick_rows.clone();
                dialogs::exec_target::open(
                    window,
                    cx,
                    "选择数据库",
                    "这条连接下还没有 database / schema 清单",
                    rows,
                    move |chosen, window, cx| {
                        entity.update(cx, |this, this_cx| {
                            this.request_schema(chosen, window, this_cx);
                        });
                    },
                );
            });
            exec_group = exec_group.child(
                DropdownButton::new("editor-toolbar-schema")
                    .small()
                    .button(head)
                    // 右半 ▾：数据库 / schema 候选（末位固定「用连接默认」）
                    .dropdown_menu(move |menu, _window, _cx| {
                        let mut menu = menu;
                        if menu_options.is_empty() {
                            menu = menu.item(
                                PopupMenuItem::new("还没有候选清单——先在导航展开这条连接")
                                    .disabled(true),
                            );
                        }
                        for name in menu_options.iter() {
                            let picked = name.clone();
                            let item_entity = menu_entity.clone();
                            menu = menu.item(
                                PopupMenuItem::new(name.clone())
                                    .checked(menu_current.as_deref() == Some(name.as_str()))
                                    .on_click(move |_, window, cx| {
                                        let picked = picked.clone();
                                        item_entity.update(cx, |this, this_cx| {
                                            this.request_schema(Some(picked), window, this_cx);
                                        });
                                    }),
                            );
                        }
                        // 「用连接默认」：schema 回 `None`（连接自己的默认 search_path / 当前库）
                        let reset = menu_current.is_none();
                        let reset_entity = menu_entity.clone();
                        menu.item(
                            PopupMenuItem::new("用连接默认")
                                .checked(reset)
                                .on_click(move |_, window, cx| {
                                    reset_entity.update(cx, |this, this_cx| {
                                        this.request_schema(None, window, this_cx);
                                    });
                                }),
                        )
                    }),
            );
        } else {
            exec_group = exec_group.child(head.disabled(true));
        }
        right = right.child(exec_group);
        let lock_entity = entity.clone();
        let lock_tooltip = cluster.lock_tooltip();
        let lock_clickable = cluster.lock_clickable();
        right = right.child(
            Button::new("editor-ro-lock")
                .ghost()
                .small()
                .icon(IconName::Lock)
                // 按下态 = 任一维锁着（不只是 user）：锁的开关状态就是"这份文件能不能编辑"
                .toggled(cluster.locked())
                .tooltip(lock_tooltip)
                .debug_selector(|| "editor-ro-lock".to_string())
                .disabled(!lock_clickable)
                .on_click(move |_, _window, cx| {
                    lock_entity.update(cx, |this, cx| this.toggle_user_lock(cx));
                }),
        );

        // 容器口径与面板头一致（不手写常量）：高 36、左右内距 8、`toolbar.background` 底色、
        // `border.variant` 弱分隔线。此前这里只有 `h_flex + px_2 + border_b_1`——高度随内容
        // 漂移、底色继承正文，和左 dock / 结果面板的头行对不齐。
        div()
            .id("editor-toolbar-frame")
            .test_support()
            .h_flex()
            .items_center()
            .h(rems(crate::chrome::TOOLBAR_HEIGHT))
            .px(rems(crate::chrome::TOOLBAR_PADDING))
            .bg(theme.colors.toolbar_background)
            .border_b(crate::chrome::CHROME_BORDER)
            .border_color(theme.colors.border_variant)
            .child(prefix)
            .child(viewport_box)
            .child(right)
            .child(customize)
            .into_any_element()
    }

    /// 本帧右对齐簇（通道 / 连接 / 只读开关的文案与按下态）
    ///
    /// 三格的事实来源全是会话绑定与锁快照：本层不查连接池、不问存储。
    /// `···` 不在这里——它是视图偏好入口，渲染上固定在最右、不随簇移动。
    pub fn right_cluster(&self) -> toolbar_right::RightCluster {
        let session = self.panel.session();
        // 绑定的比较键：连接用 id（改名不丢勾选），其余执行器退回 `label()`
        let bound_key = session.exec().map(|target| match target {
            editor_model::session::ExecTarget::Connection(conn) => conn.as_str().to_string(),
            other => other.label(),
        });
        // 通用文档 / 分析单元外壳不使用 SQL 三通道；SQL 模式下通道是执行意图，
        // 未绑定连接也常驻，避免新 SQL 或丢失绑定的文档无法切回源库。
        let channel = (self.mode() == editor_model::spec::mode::Mode::Sql)
            .then(|| session.channel());
        toolbar_right::build(
            session.exec(),
            channel,
            session.schema(),
            // 库名进 schema 格（`public@业务库`），不再串在连接格文案里
            session.database(),
            // 整个锁快照：按下态 = 任一维锁着（用户裁决：锁的开关状态就是"能不能编辑"）
            self.panel.lock(),
            // 下拉可选项：可用性由宿主（services 的 `menu_items`）判定后推进来
            session.channel_options().to_vec(),
        )
        // 连接下拉候选：与通道同一口径（宿主判定清单与在线态，ui 只摆）
        .with_executor(session.executor_candidates(), bound_key.as_deref())
        // schema 候选：宿主按导航缓存推来（空 = 这一格只显示，不可切）
        .with_schema_options(session.schema_candidates())
        // 联邦档：连接格 / schema 格换成「分析引擎」+「<主源> + 内存」（主源由宿主推来）
        .with_federated(session.federated_primary())
    }
}

/// 工具栏上的一格：普通命令走 `command_button`，「插入模板」是弹层入口、换成选择器
///
/// 统一用 `ToolbarGroup::content` 摆：弹层入口不是 `Sizable` 控件，`child` 摆不进去；
/// 两类内容都当"非尺寸内容"落格后，同一段里能不能混摆就不再取决于形态。
fn entry_slot(view: &EditorView, entry: &toolbar::Entry, entity: Entity<EditorView>) -> AnyElement {
    // 模板表随宿主注入变化，`Entry` 是单命令格带不了下拉，所以这一格换成选择器。
    // 用目录反查（`item_of`）而不是比命令串：命令改名时这里跟着 `command_of` 一起走。
    if toolbar::item_of(entry.id) == Some(ToolbarItemId::Template) {
        return template_picker::render(view, entity);
    }
    EditorView::command_button(entry, entity).into_any_element()
}

/// 右簇一格的头：与最左模式控件**同一个形态**（ghost 静止透明、`small` 尺寸、整颗可点、
/// 带 ▾）——用户裁决：通道 / 连接 / schema 三格样式与文档模式一致，且"单击名字"就要弹菜单。
///
/// 菜单由调用方按可切换与否挂上去：无可选项时这只是一个置灰的显示格，不留 ▾ 的假承诺
/// （▾ 仍在，但整颗 `disabled`，点击无落点）。
fn cell_head(id: &'static str, slot: &toolbar_right::Slot) -> Button {
    Button::new(format!("{id}-head"))
        .ghost()
        .small()
        .label(slot.text().to_string())
        .tooltip(slot.tooltip().to_string())
        .dropdown_caret(true)
        .debug_selector(move || id.to_string())
}

/// 右簇里「左半是动作」那类格的左半按钮（连接格 / 数据库格，`DropdownButton` 的内层按钮）。
///
/// 与 [`cell_head`] 的唯一差别：**不带 ▾**——split 形态的 `▾` 由 `DropdownButton` 右半渲染，
/// 内层再画一个会在一格里出现两个箭头。工具提示补一句"点这里开选择弹窗"，把左半的语义
/// 说清楚（左半 ≠ 下拉，左半是摊开的候选表；右半 `▾` 才是下拉）。
fn cell_action_head(id: &'static str, slot: &toolbar_right::Slot) -> Button {
    Button::new(format!("{id}-head"))
        .ghost()
        .small()
        .label(slot.text().to_string())
        .tooltip(format!(
            "{}\n点名字开「选择」弹窗，点右侧 ▾ 开候选菜单",
            slot.tooltip()
        ))
        .debug_selector(move || id.to_string())
}
