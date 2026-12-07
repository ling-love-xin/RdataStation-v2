use super::*;

/// 底部动作条所需输入。
///
/// 三个动作回调都是 `Rc<dyn Fn>`（按钮与快捷键共用同一份闭包），这里只借用、不持有。
pub(crate) struct Footer<'a, H: 'static> {
    /// 在途操作：按钮的 loading / 置灰判据。
    pub(crate) busy: BusyOp,
    /// 测试连接。
    pub(crate) do_test: &'a Rc<dyn Fn(&mut Window, &mut App)>,
    /// 保存（仅暂存草稿箱）。
    pub(crate) do_stage: &'a Rc<dyn Fn(&mut Window, &mut App)>,
    /// 保存并退出（批量提交暂存栏）。
    pub(crate) do_batch_commit: &'a Rc<dyn Fn(&mut Window, &mut App)>,
    /// 取消时要写回草稿。
    pub(crate) state: &'a Rc<ConnectionDialogState<H>>,
    /// 取消后要请宿主重绘（层才会从元素树移除）。
    pub(crate) shared: &'a Rc<dyn ConnectionDialogHost>,
    /// 主题（提示条底色 / 描边一律取 token，不写字面色）。
    pub(crate) theme: &'a Theme,
}

/// 底部动作条：测试连接 · 取消 / 保存 / 保存并退出。
///
/// 动作本身不在这里实现——`do_test` / `do_stage` / `do_batch_commit` 由调用方构建并传入，
/// 本函数只负责按钮语义（loading / disabled / tooltip + 快捷键提示）与排列。
///
/// 刀 9b 多出一条横贯的**重连确认条**（`reconnect_prompt` 有值时才出现）：确认条在场时
/// 「保存」「保存并退出」置灰——此刻的下一步只能是二选一，不能让用户再点一次把状态搞乱。
pub(crate) fn footer_ui<H: 'static>(p: Footer<'_, H>) -> Div {
    let Footer {
        busy,
        do_test,
        do_stage,
        do_batch_commit,
        state,
        shared,
        theme,
    } = p;
    let do_test = Rc::clone(do_test);
    let do_stage = Rc::clone(do_stage);
    let do_batch_commit = Rc::clone(do_batch_commit);
    let state = Rc::clone(state);
    let shared = Rc::clone(shared);

    // 刀 9b：待确认的重连（`None` = 不显示确认条，按钮行为与以前完全一致）。
    let prompt = state.reconnect_prompt.borrow().clone();
    let prompting = prompt.is_some();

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
                                .label(tr("只保存，稍后手动重连"))
                                .tooltip(tr("本次只写库，不动正在运行的连接"))
                                .on_click({
                                    let state = state.clone();
                                    let shared = shared.clone();
                                    let commit = do_batch_commit.clone();
                                    move |_, window: &mut Window, app: &mut App| {
                                        // 先记作答、收起确认条，再走原来那条提交路径：
                                        // `do_batch_commit` 见到作答已是 `Some(..)` 就直接放行，不会二次追问。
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
                                .label(tr("保存并重连"))
                                .tooltip(tr("写库后断开并按新配置重新建连（后台执行）"))
                                .on_click({
                                    let state = state.clone();
                                    let shared = shared.clone();
                                    let commit = do_batch_commit.clone();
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

    root = root.child(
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
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .child(
                        Button::new("cancel-connection")
                            .label(tr("取消"))
                            .tooltip(tr("关闭对话框（Esc）：草稿会保留"))
                            .on_click({
                                let shared = shared.clone();
                                let state = state.clone();
                                move |_, window, app| {
                                    // 关闭前写回当前草稿（暂存列表不丢失，原型设计 §2.2 规则 5）
                                    state.staging_flush(app);
                                    window.close_dialog(app);
                                    // 宿主重绘：层才会从元素树移除（Root 的 notify 到不了子视图）
                                    shared.dialog_redraw(app);
                                }
                            }),
                    )
                    .child(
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
                    )
                    .child(
                        Button::new("save-close-connection")
                            .label(tr("保存并退出"))
                            .disabled(busy != BusyOp::None || prompting)
                            .tooltip(tr("批量提交暂存栏全部条目到数据库并清空草稿箱，然后关闭"))
                            .on_click({
                                let do_batch_commit = do_batch_commit.clone();
                                move |_, window, app| {
                                    do_batch_commit(window, app);
                                }
                            }),
                    ),
            ),
    );

    root
}

