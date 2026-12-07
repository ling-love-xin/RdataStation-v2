use super::*;

/// 底部动作条的两种语义（用户 2026-12-08 口径）。
///
/// - `Create`：新建态。保存 = 暂存草稿箱（可连续填多条），保存并退出 = 批量提交。
/// - `Edit`：编辑态。**没有草稿概念**，只针对当前这一条连接，按钮只有
///   测试连接 / 取消 / 应用；取消即放弃本次修改，应用即写库。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FooterMode {
    Create,
    Edit,
}

/// 底部动作条所需输入。
///
/// 三个动作回调都是 `Rc<dyn Fn>`（按钮与快捷键共用同一份闭包），这里只借用、不持有。
pub(crate) struct Footer<'a, H: 'static> {
    /// 在途操作：按钮的 loading / 置灰判据。
    pub(crate) busy: BusyOp,
    /// 当前语义（决定有哪几个按钮）。
    pub(crate) mode: FooterMode,
    /// 测试连接。
    pub(crate) do_test: &'a Rc<dyn Fn(&mut Window, &mut App)>,
    /// 保存（仅暂存草稿箱；只在 `Create` 下出现）。
    pub(crate) do_stage: &'a Rc<dyn Fn(&mut Window, &mut App)>,
    /// 提交：`Create` = 批量提交暂存栏；`Edit` = 只写这一条连接（同一个闭包，内部按态分流）。
    pub(crate) do_commit: &'a Rc<dyn Fn(&mut Window, &mut App)>,
    /// 取消时要写回草稿（只在 `Create` 下做）。
    pub(crate) state: &'a Rc<ConnectionDialogState<H>>,
    /// 取消后要请宿主重绘（层才会从元素树移除）。
    pub(crate) shared: &'a Rc<dyn ConnectionDialogHost>,
    /// 主题（提示条底色 / 描边一律取 token，不写字面色）。
    pub(crate) theme: &'a Theme,
}

/// 底部动作条。
///
/// 动作本身不在这里实现——`do_test` / `do_stage` / `do_commit` 由调用方构建并传入，
/// 本函数只负责按钮语义（loading / disabled / tooltip + 快捷键提示）与排列。
///
/// 刀 9b 多出一条横贯的**重连确认条**（`reconnect_prompt` 有值时才出现）：确认条在场时
/// 提交按钮置灰——此刻的下一步只能是二选一，不能让用户再点一次把状态搞乱。
pub(crate) fn footer_ui<H: 'static>(p: Footer<'_, H>) -> Div {
    let Footer {
        busy,
        mode,
        do_test,
        do_stage,
        do_commit,
        state,
        shared,
        theme,
    } = p;
    let do_test = Rc::clone(do_test);
    let do_stage = Rc::clone(do_stage);
    let do_commit = Rc::clone(do_commit);
    let state = Rc::clone(state);
    let shared = Rc::clone(shared);

    // 刀 9b：待确认的重连（`None` = 不显示确认条，按钮行为与以前完全一致）。
    let prompt = state.reconnect_prompt.borrow().clone();
    let prompting = prompt.is_some();
    // 编辑态的动作名换一套词：这里描述的是「把这一条改成新配置」，不是「保存草稿」。
    let (later_label, later_tip, now_label, now_tip) = if mode == FooterMode::Edit {
        (
            tr("只应用，稍后手动重连"),
            tr("本次只写库，不动正在运行的连接"),
            tr("应用并重连"),
            tr("写库后断开并按新配置重新建连（后台执行）"),
        )
    } else {
        (
            tr("只保存，稍后手动重连"),
            tr("本次只写库，不动正在运行的连接"),
            tr("保存并重连"),
            tr("写库后断开并按新配置重新建连（后台执行）"),
        )
    };

    let mut root = div().v_flex().gap_2().w_full();

    if let Some((_, conn_name)) = prompt {
        // 两个按钮的回调**各写一遍**而不是抽成工厂函数：闭包返回闭包时，gpui 的
        // 高生命周期签名（`Fn(&mut Window, &mut App)`）过不了 `Fn` 的类型推断
        // （实测报 "implementation of `Fn` is not general enough"）。
        root = root.child(
            div()
                .v_flex()
                .gap_1()
                .w_full()
                .px_3()
                .py_2()
                .rounded_md()
                .bg(theme.colors.list_hover)
                .border_1()
                .border_color(theme.colors.border)
                .child(
                    div()
                        .text_sm()
                        .text_color(theme.colors.foreground)
                        .child(format!(
                            "{}「{}」{}",
                            tr("连接"),
                            conn_name,
                            tr("正在进行中：保存会改掉它的地址 / 账号 / 网络通道，已打开的会话不受影响，但需要重连才会按新配置工作。")
                        )),
                )
                .child(
                    div()
                        .h_flex()
                        .items_center()
                        .justify_end()
                        .gap_2()
                        .child(
                            Button::new("reconnect-later")
                                .label(later_label)
                                .tooltip(later_tip)
                                .on_click({
                                    let state = state.clone();
                                    let shared = shared.clone();
                                    let commit = do_commit.clone();
                                    move |_, window: &mut Window, app: &mut App| {
                                        // 先记作答、收起确认条，再走原来那条提交路径：
                                        // `do_commit` 见到作答已是 `Some(..)` 就直接放行，不会二次追问。
                                        *state.reconnect_decision.borrow_mut() = Some(false);
                                        *state.reconnect_prompt.borrow_mut() = None;
                                        shared.dialog_redraw(app);
                                        commit(window, app);
                                    }
                                }),
                        )
                        .child(
                            Button::new("reconnect-now")
                                .primary()
                                .label(now_label)
                                .tooltip(now_tip)
                                .on_click({
                                    let state = state.clone();
                                    let shared = shared.clone();
                                    let commit = do_commit.clone();
                                    move |_, window: &mut Window, app: &mut App| {
                                        *state.reconnect_decision.borrow_mut() = Some(true);
                                        *state.reconnect_prompt.borrow_mut() = None;
                                        shared.dialog_redraw(app);
                                        commit(window, app);
                                    }
                                }),
                        ),
                ),
        );
    }

    // 右侧动作：新建态 = 取消 / 保存 / 保存并退出；编辑态 = 取消 / 应用。
    let mut actions = div()
        .h_flex()
        .items_center()
        .gap_2()
        .child(
            Button::new("cancel-connection")
                .label(tr("取消"))
                .tooltip(if mode == FooterMode::Edit {
                    tr("关闭对话框（Esc）：本次修改不保存")
                } else {
                    tr("关闭对话框（Esc）：草稿会保留")
                })
                .on_click({
                    let shared = shared.clone();
                    let state = state.clone();
                    move |_, window, app| {
                        // 新建态关闭前写回当前草稿（暂存列表不丢失，原型设计 §2.2 规则 5）；
                        // 编辑态没有草稿概念，直接关（`capture_draft` 在编辑态本来就是 no-op，
                        // 这里显式跳过是为了让语义写在代码里，而不是靠另一处守卫兜住）。
                        if mode == FooterMode::Create {
                            state.staging_flush(app);
                        }
                        window.close_dialog(app);
                        // 宿主重绘：层才会从元素树移除（Root 的 notify 到不了子视图）
                        shared.dialog_redraw(app);
                    }
                }),
        );

    if mode == FooterMode::Create {
        actions = actions.child(
            Button::new("save-connection")
                .primary()
                .icon(lucide("icons/save.svg"))
                .label(tr("保存"))
                .loading(busy == BusyOp::Save)
                .disabled(busy != BusyOp::None || prompting)
                .tooltip_with_action(
                    tr("保存（仅暂存草稿箱，不写入数据库；保存并退出时统一提交）"),
                    &SaveConnection,
                    Some("connection-dialog"),
                )
                .on_click({
                    let do_stage = do_stage.clone();
                    move |_, window, app| {
                        do_stage(window, app);
                    }
                }),
        );
    }

    // 编辑态：这是本对话框唯一的正动作 → primary；
    // 新建态：primary 归「保存」（暂存一条并继续填），「保存并退出」保持次级。
    let commit_button = Button::new("commit-connection")
        .icon(lucide("icons/check.svg"))
        .label(if mode == FooterMode::Edit {
            tr("应用")
        } else {
            tr("保存并退出")
        })
        .when(mode == FooterMode::Edit, |b| b.primary());
    actions = actions.child(
        commit_button
            .loading(busy == BusyOp::Save)
            .disabled(busy != BusyOp::None || prompting)
            .tooltip_with_action(
                if mode == FooterMode::Edit {
                    tr("应用（只写入这一条连接，不动暂存草稿箱）")
                } else {
                    tr("批量提交暂存栏全部条目到数据库并清空草稿箱，然后关闭")
                },
                &SaveConnection,
                Some("connection-dialog"),
            )
            .on_click({
                let do_commit = do_commit.clone();
                move |_, window, app| {
                    do_commit(window, app);
                }
            }),
    );

    root.child(
        div()
            .h_flex()
            .justify_between()
            .items_center()
            .gap_2()
            .w_full()
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .child(
                        Button::new("test-connection")
                            .secondary()
                            .label(tr("测试连接"))
                            .loading(busy == BusyOp::Test)
                            .disabled(busy != BusyOp::None || prompting)
                            .tooltip_with_action(
                                tr("测试连接（不改动已保存的配置）"),
                                &TestConnection,
                                Some("connection-dialog"),
                            )
                            .on_click({
                                let do_test = do_test.clone();
                                move |_, window, app| {
                                    do_test(window, app);
                                }
                            }),
                    )
            )
            .child(actions),
    )
}