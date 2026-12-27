//! 行内编辑器（复制为模板）与「移动到分组…」弹窗的渲染与提交路径。
//!
//! 行内块**参与行高计算**（`NAV_EDITOR_COPY`，与 `rows.rs` / `nav_row_height` 成对）：改块高
//! 必须同步改行高估算，所以两者相邻放着更好找。
//!
//! 归组已不在行内（2026-12-11 用户要求）：右键「移动到分组…」开**弹窗**，点一个分组即
//! 改归属并关窗，不再在连接行下面撑开一块面板（行高随之减一档，`NAV_EDITOR_GROUP` 退场）。
//!
//! 标签编辑器也不在行内：2026-11-08 撤掉连接行尾 `+` / `✎` 后，行内标签面板失去入口，
//! 整条链路已删除；打标签走右键「打标签…」Popover（对象级勾选）。

use super::*;
use gpui_kit::component::dialog::DialogFooter;
use shared::i18n::tr;

impl NavView {
    /// 右键「移动到分组…」弹窗：分组清单（当前归属打勾）+「未分组」+「新建分组…」。
    ///
    /// 口径（用户裁决 2026-12-11）：**点一下即生效并关窗**——移动不是编辑态，
    /// 不需要「完成」按钮；再要改就再点一次右键。
    ///
    /// 归属仍是多对多（成员关系表就这么存的）：点已在组内的分组 = 移出该组，
    /// 点未在组内的 = 加入该组并顺手设为主组（主组决定它显示在哪个组头下）。
    pub(super) fn open_group_picker_dialog(
        &self,
        conn_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let entity = cx.entity();
        let host = self.host.clone();
        let root = self.host.project_root();
        let groups = self.nav.borrow().groups.clone();
        let membership: Vec<String> = self
            .nav
            .borrow()
            .membership
            .get(&conn_id)
            .cloned()
            .unwrap_or_default();
        let seed = GroupFormSeed::for_new(self.next_group_name());

        window.open_dialog(cx, move |dialog, _window, cx| {
            let theme = cx.theme();
            let fg = theme.colors.foreground;
            let muted = theme.colors.muted_foreground;
            let accent = theme.colors.primary;
            let hover = theme.colors.list_hover;

            let mut body = div().v_flex().w_full().gap_1();
            body = body.child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(tr("选择分组后立即移动并关闭。")),
            );

            if groups.is_empty() {
                body = body.child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .py_2()
                        .child(tr("暂无分组。可新建一个。")),
                );
            }

            for group in &groups {
                let gid = group.id.clone();
                let in_group = membership.iter().any(|g| g == &gid);
                let cid = conn_id.clone();
                let root_inner = root.clone();
                let e = entity.clone();
                body = body.child(
                    div()
                        .id(SharedString::from(format!("nav-group-pick-{}", gid)))
                        .h_flex()
                        .items_center()
                        .w_full()
                        .gap_2()
                        .px_2()
                        .py_1()
                        .rounded_sm()
                        .cursor_pointer()
                        .hover(move |this| this.bg(hover))
                        .child(
                            // 勾槽：选中 accent 勾，未选中留同宽空位（列不跳）。
                            div()
                                .w_4()
                                .flex_none()
                                .text_xs()
                                .text_color(if in_group { accent } else { muted })
                                .child(if in_group { "✓" } else { "" }),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_xs()
                                .text_color(fg)
                                .child(group.name.clone()),
                        )
                        .on_click(move |_, window, app| {
                            let gid = gid.clone();
                            let cid = cid.clone();
                            let root = root_inner.clone();
                            let in_group = in_group;
                            // 先落库（成功才关窗）：失败时把原因留在提示里，弹窗不假装成功。
                            let result = if in_group {
                                crate::nav_store::remove_from_group(root.as_deref(), &gid, &cid)
                            } else {
                                crate::nav_store::add_to_group(root.as_deref(), &gid, &cid)
                                    .and_then(|()| {
                                        crate::nav_store::set_primary_group(
                                            root.as_deref(),
                                            &cid,
                                            &gid,
                                        )
                                    })
                            };
                            match result {
                                Ok(()) => {
                                    let e = e.clone();
                                    e.update(app, |this, cx| {
                                        this.reload_nav_org();
                                        cx.notify();
                                    });
                                    window.close_dialog(app);
                                }
                                Err(err) => {
                                    let e = e.clone();
                                    e.update(app, |this, cx| {
                                        this.host.notice(format!("更新分组失败: {err}"), cx);
                                    });
                                }
                            }
                        }),
                );
            }

            // 「未分组」= 移出全部分组（含清主组）。只在确有归属时出现。
            if !membership.is_empty() {
                let cid = conn_id.clone();
                let root_inner = root.clone();
                let e = entity.clone();
                let groups_inner = groups.clone();
                body = body.child(
                    div()
                        .id("nav-group-pick-none")
                        .h_flex()
                        .items_center()
                        .w_full()
                        .gap_2()
                        .px_2()
                        .py_1()
                        .rounded_sm()
                        .cursor_pointer()
                        .hover(move |this| this.bg(hover))
                        .child(div().w_4().flex_none())
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_xs()
                                .text_color(muted)
                                .child(tr("未分组（移出所有分组）")),
                        )
                        .on_click(move |_, window, app| {
                            let cid = cid.clone();
                            let root = root_inner.clone();
                            let mut err: Option<String> = None;
                            for g in &groups_inner {
                                if let Err(e) = crate::nav_store::remove_from_group(
                                    root.as_deref(),
                                    &g.id,
                                    &cid,
                                ) {
                                    err = Some(e);
                                }
                            }
                            if let Err(e) =
                                crate::nav_store::clear_primary_group(root.as_deref(), &cid)
                            {
                                err = Some(e);
                            }
                            match err {
                                None => {
                                    let e = e.clone();
                                    e.update(app, |this, cx| {
                                        this.reload_nav_org();
                                        cx.notify();
                                    });
                                    window.close_dialog(app);
                                }
                                Some(err) => {
                                    let e = e.clone();
                                    e.update(app, |this, cx| {
                                        this.host.notice(format!("更新分组失败: {err}"), cx);
                                    });
                                }
                            }
                        }),
                );
            }

            // 新建分组：先关掉本弹窗再开分组表单（两张模态不叠加），建完直接把连接归进去。
            let cid_new = conn_id.clone();
            let host_new = host.clone();
            let e_new = entity.clone();
            // builder 是 `Fn`（会重跑），`seed` 每次现 clone 一份再交给点击闭包。
            let seed_new = seed.clone();
            let new_group = Button::new("nav-group-pick-new")
                .ghost()
                .xsmall()
                .icon(Icon::empty().path("icons/plus.svg").text_color(accent))
                .label(tr("新建分组…"))
                .text_color(accent)
                .on_click(move |_, window, app| {
                    let seed = seed_new.clone();
                    let host = host_new.clone();
                    let e = e_new.clone();
                    let cid = cid_new.clone();
                    window.close_dialog(app);
                    host.open_group_form(
                        seed,
                        window,
                        app,
                        Rc::new(move |gid, name, desc, app| {
                            let cid = cid.clone();
                            e.update(app, |this, cx| {
                                let Some(new_gid) = this.save_group_form(gid, name, desc, cx)
                                else {
                                    return;
                                };
                                let root = this.host.project_root();
                                if let Err(err) =
                                    crate::nav_store::add_to_group(root.as_deref(), &new_gid, &cid)
                                {
                                    this.host.notice(format!("归组失败: {err}"), cx);
                                }
                                this.reload_nav_org();
                                cx.notify();
                            });
                        }),
                    );
                });

            let cancel = Button::new("nav-group-pick-cancel")
                .ghost()
                .xsmall()
                .label(tr("取消"))
                .on_click(|_, window, cx| window.close_dialog(cx));

            dialog
                .title(tr("移动到分组"))
                .w(ui::NAV_GROUP_DIALOG_WIDTH)
                .child(body)
                .footer(
                    DialogFooter::new()
                        .child(new_group)
                        .child(div().flex_1().child(""))
                        .child(cancel),
                )
        });
    }

    /// 行内「复制为模板」编辑器（右键「复制连接（模板）…」打开）：输入新名，回车提交。
    pub(super) fn render_copy_editor(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let muted = cx.theme().colors.muted_foreground;
        let border = cx.theme().colors.border;
        let bg = cx.theme().colors.popover;
        let entity = cx.entity();
        let mut panel = div()
            .id("nav-copy-editor")
            .v_flex()
            .w_full()
            .h(rems(ui::NAV_EDITOR_COPY))
            .overflow_y_scroll()
            .ml_6()
            .mr_1()
            .mb_1()
            .p_2()
            .gap_1()
            .rounded_md()
            .border_1()
            .border_color(border)
            .bg(bg)
            .child(
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(muted)
                    .child(tr("复制为模板（不带密码；回车提交）")),
            );
        if let Some(input) = &self.nav_copy_input {
            panel = panel.child(Input::new(input));
        }
        panel.child(
            div().h_flex().justify_end().w_full().child(
                Button::new("nav-copy-cancel")
                    .ghost()
                    .small()
                    .label(tr("取消"))
                    .on_click(move |_, _, app| {
                        entity.update(app, |this, cx| this.cancel_copy_connection(cx));
                    }),
            ),
        )
    }

    /// 生成不与现有分组重名的默认分组名。
    pub(super) fn next_group_name(&self) -> String {
        let groups = self.nav.borrow().groups.clone();
        if !groups.iter().any(|g| g.name == "新建分组") {
            return "新建分组".to_string();
        }
        let mut n = 2;
        loop {
            let candidate = format!("新建分组 {n}");
            if !groups.iter().any(|g| g.name == candidate) {
                return candidate;
            }
            n += 1;
        }
    }

    /// 分组表单初值（编辑时需带上描述；分组头渲染只拿到名称）。
    pub(super) fn group_form_seed(&self, group_id: &str) -> GroupFormSeed {
        let view = self.nav.borrow();
        view.groups
            .iter()
            .find(|g| g.id == group_id)
            .map(|g| {
                GroupFormSeed::for_existing(g.id.clone(), g.name.clone(), g.description.clone())
            })
            .unwrap_or_else(|| GroupFormSeed::for_new(self.next_group_name()))
    }

    /// 提交分组表单（新建 / 编辑），成功时返回分组 ID。
    ///
    /// 名称唯一性不在这里拦：同名分组允许存在（排序 / 描述已经能区分），
    /// 但重名会让「移动到分组…」难以辨认，所以只在面板提示里点出来。
    pub(super) fn save_group_form(
        &mut self,
        group_id: Option<String>,
        name: String,
        description: Option<String>,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        let root = self.host.project_root();
        let result = match group_id {
            Some(id) => {
                crate::nav_store::update_group(root.as_deref(), &id, &name, description.as_deref())
                    .map(|()| id)
            }
            None => {
                crate::nav_store::create_group_with(root.as_deref(), &name, description.as_deref())
            }
        };
        let saved = match result {
            Ok(id) => {
                self.reload_nav_org();
                let duplicated = self
                    .nav
                    .borrow()
                    .groups
                    .iter()
                    .filter(|g| g.name == name)
                    .count()
                    > 1;
                self.host.notice(
                    if duplicated {
                        format!("已保存分组「{name}」（存在同名分组）")
                    } else {
                        format!("已保存分组「{name}」")
                    },
                    cx,
                );
                Some(id)
            }
            Err(e) => {
                self.host.notice(format!("保存分组失败: {e}"), cx);
                None
            }
        };
        cx.notify();
        saved
    }

    /// 删除分组（仅解除关系，不删成员连接与缓存）。
    pub(super) fn delete_group(&mut self, group_id: &str, cx: &mut Context<Self>) {
        let root = self.host.project_root();
        match crate::nav_store::delete_group(root.as_deref(), group_id) {
            Ok(()) => {
                self.reload_nav_org();
                self.host
                    .notice(tr("分组已删除（成员连接保留）").to_string(), cx);
            }
            Err(e) => self.host.notice(format!("删除分组失败: {e}"), cx),
        }
        cx.notify();
    }

    /// 提交行内「复制为模板」：成功后重载连接列表，并提示新名（不含密码）。
    pub(super) fn commit_copy_connection(&mut self, cx: &mut Context<Self>) {
        let Some(from_id) = self.nav.borrow().copy_for.clone() else {
            return;
        };
        let Some(input) = self.nav_copy_input.clone() else {
            return;
        };
        let new_name = input.read(cx).value().trim().to_string();
        if new_name.is_empty() {
            return;
        }
        let result = self.host.copy_connection(&from_id, &new_name);
        self.nav.borrow_mut().copy_for = None;
        match result {
            Ok(()) => {
                self.reload_connections(cx);
                self.host
                    .notice(format!("已复制为模板：「{new_name}」（不含密码）"), cx);
            }
            Err(e) => self.host.notice(format!("复制失败：{e}"), cx),
        }
        cx.notify();
    }

    /// 取消行内「复制为模板」。
    pub(super) fn cancel_copy_connection(&mut self, cx: &mut Context<Self>) {
        self.nav.borrow_mut().copy_for = None;
        cx.notify();
    }

    /// 提交分组内联重命名。
    pub(super) fn commit_group_rename(&mut self, cx: &mut Context<Self>) {
        let Some(group_id) = self.nav.borrow().group_rename_for.clone() else {
            return;
        };
        let Some(input) = self.nav_group_input.clone() else {
            return;
        };
        let name = input.read(cx).value().trim().to_string();
        if !name.is_empty() {
            let root = self.host.project_root();
            match crate::nav_store::rename_group(root.as_deref(), &group_id, &name) {
                Ok(()) => self.reload_nav_org(),
                Err(e) => self.host.notice(format!("重命名失败: {e}"), cx),
            }
        }
        self.nav.borrow_mut().group_rename_for = None;
        cx.notify();
    }

    /// 取消树对象内联重命名（重新选中其他行 / 关闭面板时一并清态）。
    pub(super) fn cancel_object_rename(&mut self, cx: &mut Context<Self>) {
        if self.nav.borrow().object_rename_for.is_some() {
            self.nav.borrow_mut().object_rename_for = None;
            self.nav_rename_input = None;
            self._nav_rename_sub = None;
            cx.notify();
        }
    }

    /// 进入行内重命名（`F2` 与右键「重命名…」共用同一处理器）。
    ///
    /// 前置：已连接（改名是 DDL，要活连接）；连接行不归这里（走编辑对话框，由调用方分派）。
    /// 不可重命名的类别（属性档案没有对应文件夹）直接不进入——不弹一个注定失败的框。
    pub(super) fn begin_object_rename(
        &mut self,
        key: String,
        conn_id: String,
        property: PropertyRef,
        driver: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.host.is_connected(&conn_id) {
            self.host.notice("对象重命名需要先建立连接".into(), cx);
            return;
        }
        let Some(folder) = family_profile::property_kind_to_folder(property.kind) else {
            return;
        };
        self.nav.borrow_mut().object_rename_for = Some(ObjectRenameCtx {
            key,
            conn_id,
            driver,
            folder,
            catalog: property.catalog.clone().unwrap_or_default(),
            schema: property.schema.clone().unwrap_or_default(),
            name: property.name.clone(),
            parent: property.parent.clone(),
        });
        self.focus_handle.focus(window, cx);
        cx.notify();
    }

    /// 提交树对象内联重命名（S4-④）：
    /// 生成 DDL → `background_executor` 执行（对齐 `property_panel::run_property_edit` 模式，
    /// 不阻塞 UI 线程）→ 成功刷新该连接树，失败提示。
    pub(super) fn commit_object_rename(&mut self, cx: &mut Context<Self>) {
        let Some(ctx) = self.nav.borrow().object_rename_for.clone() else {
            return;
        };
        let Some(input) = self.nav_rename_input.clone() else {
            return;
        };
        let new_name = input.read(cx).value().trim().to_string();
        tracing::info!(conn_id = %ctx.conn_id, old = %ctx.name, new = %new_name, "【探针】commit_object_rename 对象重命名提交");
        // 空串 / 未改动：静默关闭（不算失败，不打扰）。
        if new_name.is_empty() || new_name == ctx.name {
            self.cancel_object_rename(cx);
            return;
        }
        // DDL 生成失败（例程需签名、驱动不支持等）直接提示并关闭。
        let sql = match crate::sql_gen::rename_object_sql(
            &ctx.driver,
            ctx.folder,
            Some(&ctx.schema),
            &ctx.name,
            ctx.parent.as_deref(),
            &new_name,
        ) {
            Ok(s) => s,
            Err(e) => {
                self.host.notice(format!("重命名失败: {e}"), cx);
                self.cancel_object_rename(cx);
                return;
            }
        };

        // 先关编辑态（行立刻恢复正常渲染），结果异步回来再刷新树。
        self.cancel_object_rename(cx);
        let conn_id = ctx.conn_id.clone();
        let catalog = ctx.catalog.clone();
        let host = self.host.clone();
        let weak = cx.entity().downgrade();
        let executor = cx.background_executor().clone();
        let metadata =
            crate::metadata_service::MetadataService::new(engine::get_connection_manager().clone());
        cx.spawn(async move |_this, cx| {
            // 执行用的副本（`conn_id` 外层还要用：回 UI 线程刷新）。
            let exec_conn = conn_id.clone();
            let result = executor
                .spawn(async move {
                    metadata
                        .execute_query(&exec_conn, &catalog, &sql)
                        .await
                        .map(|_| ())
                })
                .await;
            let _ = weak.update(cx, |view, cx| match result {
                Ok(()) => {
                    host.notice(format!("已重命名为“{new_name}”"), cx);
                    view.refresh_connection_after_filter(&conn_id, cx);
                }
                Err(e) => {
                    host.notice(format!("重命名失败: {e}"), cx);
                }
            });
        })
        .detach();
    }
}
