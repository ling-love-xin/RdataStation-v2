//! 外部引用分区与回收站分区。
//
//! 由 `chrome.rs` 拆分而来（W5）：纯搬迁，行为与职责边界未变。

use shared::i18n::tr;
use super::*;

use gpui_kit::component::Icon;
use gpui_kit::component::Sizable;
use gpui_kit::component::collapsible::Collapsible;
use workbench_shell::tree::GroupHeader;

impl<'a> ScratchpadChrome<'a> {
    /// 「外部引用」+「回收站」两个分区。
    ///
    /// VSCode 资源管理器式（2026-11-25 用户拍板）：分区 = 常驻头行 + 展开内容，
    /// 展开内容 `flex_1` —— 多个分区展开时**均分**剩余高度、唯一展开的**占满**、
    /// 收起的分区塌成头行沉底（被别的展开区推下去）。与草稿分区
    /// （`render_scratchpad_tree` 的 drafts 容器）同一形态，三个分区平铺在面板
    /// v_flex 里；高度链也照抄草稿分区（容器 flex_1 → Collapsible h_full →
    /// 内容 flex_1 + 自滚），内容各自滚动、互不挤占。
    ///
    /// 为什么单独成方法：`render_scratchpad` 是面板唯一主视图，接近千行——把与「数据从哪来」
    /// 无关的两块搬出来，主视图只剩装配顺序。
    pub(super) fn render_scratchpad_refs_and_trash(
        &self,
        _window: &mut Window,
        cx: &mut Context<ScratchpadView>,
    ) -> (Div, Div) {
        let theme = cx.theme();
        let fg = theme.colors.foreground;
        let muted = theme.colors.muted_foreground;
        let _primary = theme.colors.primary;
        let hover_bg = theme.colors.list_hover;
        // 分组头底色由 `tree::GroupHeader` 统一决定（`group_box`，与搜索行同一档）。
        let ref_color = theme.colors.info;
        let _info = theme.colors.info;

        let entity = cx.entity();
        let (external_refs, trash, trash_expanded, refs_expanded, edit) = {
            let view = self.scratchpad.borrow();
            (
                view.external_refs.clone(),
                view.trash.clone(),
                view.trash_expanded,
                view.refs_expanded,
                view.edit.clone(),
            )
        };

        // ── 外部引用（原型 415-424 acc-item「引用」；2026-10-11 对齐：常驻可折叠
        // Accordion + 胶囊 badge；改名 / 打开 / 移除 / 重新引用操作保留）──
        let mut ref_rows = div().v_flex().w_full().gap_1();
        for r in &external_refs {
            // 本引用正在改名 → 行内输入（插在该引用行自己的位置，随 `ref_rows` 进分区）。
            if let Some(ScratchpadEdit::RenameReference { alias }) = &edit
                && alias == &r.alias {
                    ref_rows = ref_rows.child(self.render_scratchpad_edit_row(0, cx));
                    continue;
                }

            let rename_ref = {
                let entity = entity.clone();
                let alias = r.alias.clone();
                move |_: &gpui_kit::ClickEvent, window: &mut gpui_kit::Window, app: &mut App| {
                    entity.update(app, |this, cx| {
                        this.start_scratchpad_edit(
                            ScratchpadEdit::RenameReference {
                                alias: alias.clone(),
                            },
                            window,
                            cx,
                        )
                    });
                }
            };
            let open_ref = {
                let entity = entity.clone();
                let path = r.path.to_string_lossy().to_string();
                move |_: &gpui_kit::ClickEvent, _: &mut gpui_kit::Window, app: &mut App| {
                    entity.update(app, |this, cx| {
                        this.open_scratchpad_location(path.clone(), cx)
                    });
                }
            };
            let remove = {
                let entity = entity.clone();
                let alias = r.alias.clone();
                move |_: &gpui_kit::ClickEvent, _: &mut gpui_kit::Window, app: &mut App| {
                    entity.update(app, |this, cx| {
                        this.remove_scratchpad_reference(alias.clone(), cx)
                    });
                }
            };
            // 失效引用提供「重新引用」（选择新路径后只改路径）。
            let relink = {
                let entity = entity.clone();
                let alias = r.alias.clone();
                move |_: &gpui_kit::ClickEvent, window: &mut gpui_kit::Window, app: &mut App| {
                    entity.update(app, |this, cx| {
                        this.relink_scratchpad_reference(alias.clone(), window, cx)
                    });
                }
            };
            // W3 目录级展开（2026-12-10）：只有「存在且是目录」的引用带 chevron；
            // 展开内容缩进一级、只读浏览（点文件用系统默认程序打开）。
            let is_ref_dir = r.exists && r.is_dir;
            let ref_dir_expanded = {
                let v = self.scratchpad.borrow();
                is_ref_dir && v.ref_dirs_expanded.contains(&r.path)
            };
            let toggle_dir = {
                let entity = entity.clone();
                let dir = r.path.clone();
                move |_: &gpui_kit::ClickEvent, _: &mut gpui_kit::Window, app: &mut App| {
                    entity.update(app, |this, cx| {
                        this.toggle_scratchpad_ref_dir(dir.clone(), cx)
                    });
                }
            };
            // 刷新（只在目录引用的按钮组里出现）：丢掉这棵分支的缓存再读一层，
            // 解决「外部新增/删除的文件只能收起再展开才看见」（W3 余项，2026-12-11）。
            let refresh_dir = {
                let entity = entity.clone();
                let dir = r.path.clone();
                move |_: &gpui_kit::ClickEvent, _: &mut gpui_kit::Window, app: &mut App| {
                    entity.update(app, |this, cx| {
                        this.refresh_scratchpad_ref_dir(dir.clone(), cx)
                    });
                }
            };
            let mut ref_block = div().v_flex().w_full();
            ref_block = ref_block.child(
                div()
                    .id(format!("sp-ref-row-{}", r.alias))
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .w_full()
                    .h(rems(ui::ROW_HEIGHT_COMPACT))
                    .px_1p5()
                    .child(
                        // 展开槽：目录 = 可点 chevron，文件 = 同宽空槽（别名列因此对齐）。
                        div()
                            .id(format!("sp-ref-chev-{}", r.alias))
                            .when(is_ref_dir, |d| d.cursor_pointer().on_click(toggle_dir))
                            .children(
                                is_ref_dir
                                    .then(|| tree::disclosure_icon(ref_dir_expanded, muted)),
                            ),
                    )
                    .child(div().w_2().h_2().flex_none().rounded_sm().bg(ref_color))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .text_color(if r.exists { fg } else { muted })
                            .child(if r.exists {
                                r.alias.clone()
                            } else {
                                format!("{}（丢失）", r.alias)
                            }),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child(r.path.to_string_lossy().to_string()),
                    )
                    .child(
                        Button::new(format!("sp-ref-open-{}", r.alias))
                            .ghost()
                            .small()
                            .icon(IconName::ExternalLink)
                            .tooltip(tr("打开引用目标"))
                            .on_click(open_ref),
                    )
                    .when(is_ref_dir, |this| {
                        this.child(
                            Button::new(format!("sp-ref-refresh-{}", r.alias))
                                .ghost()
                                .small()
                                .icon(Icon::empty().path("icons/refresh-cw.svg"))
                                .tooltip(tr("刷新目录内容"))
                                .on_click(refresh_dir),
                        )
                    })
                    .child(
                        Button::new(format!("sp-ref-ren-{}", r.alias))
                            .ghost()
                            .small()
                            .icon(Icon::empty().path("icons/pencil.svg"))
                            .tooltip(tr("重命名引用"))
                            .on_click(rename_ref),
                    )
                    .when(!r.exists, |this| {
                        this.child(
                            Button::new(format!("sp-ref-relink-{}", r.alias))
                                .ghost()
                                .small()
                                .icon(Icon::empty().path("icons/rotate-ccw.svg"))
                                .tooltip(tr("重新链接引用（原路径失效）"))
                                .on_click(relink),
                        )
                    })
                    .child(
                        Button::new(format!("sp-ref-{}", r.alias))
                            .ghost()
                            .small()
                            .icon(IconName::Close)
                            .tooltip(tr("移除引用"))
                            .on_click(remove),
                    ),
            );
            if ref_dir_expanded {
                ref_block = ref_block.child(self.render_scratchpad_ref_children(&r.path, 1, cx));
            }
            ref_rows = ref_rows.child(ref_block);
        }
        // 引用区块 = Collapsible（2026-10-12 与草稿区统一：标题 chevron + badge + 点击折叠）
        let hdr_add_ref = {
            let entity = entity.clone();
            move |_: &gpui_kit::ClickEvent, window: &mut gpui_kit::Window, app: &mut App| {
                entity.update(app, |this, cx| this.open_ref_dialog(window, cx));
            }
        };
        let ref_count = external_refs.len();
        let toggle_refs = {
            let entity = entity.clone();
            move |_: &gpui_kit::ClickEvent, _: &mut gpui_kit::Window, app: &mut App| {
                entity.update(app, |this, cx| {
                    let mut v = this.scratchpad.borrow_mut();
                    v.refs_expanded = !v.refs_expanded;
                    cx.notify();
                });
            }
        };
        let ref_head = GroupHeader::new("sp-refs-head", tr("引用"))
            .debug_selector("sp-refs-head")
            .expanded(refs_expanded)
            // 计数纯文本紧跟组名（2026-11-25 用户口径）。
            .count(ref_count, muted)
            .hover_action(
                Button::new("sp-refs-head-add")
                    .ghost()
                    .small()
                    .icon(IconName::Plus)
                    .tooltip(tr("添加外部引用（软连接）"))
                    .on_click(hdr_add_ref),
            )
            .on_click(toggle_refs);
        let refs_section = div()
            .v_flex()
            .w_full()
            .min_h_0()
            .when(refs_expanded, |s| s.flex_1())
            .when(!refs_expanded, |s| s.flex_none())
            .child(ref_head)
            .child(
                Collapsible::new()
                    .open(refs_expanded)
                    .h_full()
                    .content(
                        div()
                            .w_full()
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scrollbar()
                            .px_1()
                            .pb_1()
                            .child(ref_rows),
                    ),
            );

        let trash_section;
        // ── 回收站（原型 425-432 acc-item「垃圾箱」；2026-10-11 对齐：可折叠 Accordion +
        // 胶囊 badge + 标题右侧清空按钮；还原不保留）──
        {
            // 回收站行（还原）── Accordion 面板内行；`trash_expanded` 记录初始展开态，
            // 折叠状态由 Accordion 管理（`on_toggle_click` 回写字段保状态一致）。
            let mut trash_rows = div().v_flex().w_full().gap_1();
            for t in &trash {
                let restore = {
                    let entity = entity.clone();
                    let id = t.manifest.id.clone();
                    move |_: &gpui_kit::ClickEvent, _: &mut gpui_kit::Window, app: &mut App| {
                        entity.update(app, |this, cx| {
                            this.restore_scratchpad_trash(id.clone(), cx)
                        });
                    }
                };
                trash_rows = trash_rows.child(
                    div()
                        .h_flex()
                        .items_center()
                        .gap_2()
                        .w_full()
                        .h(rems(ui::ROW_HEIGHT_COMPACT))
                        .pl(rems(1.125))
                        .pr_1p5()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_xs()
                                .text_color(muted)
                                .child(format!("{} · {}", t.manifest.name, t.manifest.origin)),
                        )
                        .child(
                            Button::new(format!("sp-trash-{}", t.manifest.id))
                                .ghost()
                                .small()
                                .label(tr("还原"))
                                .on_click(restore),
                        ),
                );
            }
            // 清空按钮（标题右侧；原型 431 acc-foot「清空垃圾箱」收敛到头内右侧；
            // 2026-10-11 对齐：垃圾桶非空才显示）。
            let empty_btn = {
                let entity = entity.clone();
                if trash.is_empty() {
                    None
                } else {
                    Some(
                        Button::new("sp-trash-empty")
                            .ghost()
                            .small()
                            .label(tr("清空"))
                            .on_click(
                            move |_: &gpui_kit::ClickEvent,
                                  _: &mut gpui_kit::Window,
                                  app: &mut App| {
                                entity.update(app, |this, cx| {
                                    this.empty_scratchpad_trash(cx)
                                });
                            },
                        ),
                    )
                }
            };
            let toggle_trash = {
                let entity = entity.clone();
                move |_: &gpui_kit::ClickEvent, _: &mut gpui_kit::Window, app: &mut App| {
                    entity.update(app, |this, cx| {
                        let mut v = this.scratchpad.borrow_mut();
                        v.trash_expanded = !v.trash_expanded;
                        cx.notify();
                    });
                }
            };
            let mut trash_head = GroupHeader::new("sp-trash-head", tr("回收站"))
                .debug_selector("sp-trash-head")
                .expanded(trash_expanded)
                // 计数纯文本紧跟组名（2026-11-25 用户口径）。
                .count(trash.len(), muted);
            // 清空按钮只在垃圾桶非空时存在，且 hover 才显（与草稿 / 引用两个头一致）。
            if let Some(btn) = empty_btn {
                trash_head = trash_head.hover_action(btn);
            }
            let trash_head = trash_head.on_click(toggle_trash);
            // 资产库条目也走这一个回收站：分区底部给一条入口，打开资产库的回收站对话框。
            // 资产库面板不再单独摆「回收站…」，这里是唯一入口。
            let asset_trash_row = self.host.can_open_asset_trash().then(|| {
                let host = self.host.clone();
                div()
                    .id("sp-trash-assets-entry")
                    .debug_selector(|| "sp-trash-assets-entry".to_string())
                    .h_flex()
                    .items_center()
                    .gap_1()
                    .w_full()
                    .h(rems(ui::ROW_HEIGHT_COMPACT))
                    .px_1p5()
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover_bg))
                    .child(
                        div()
                            .flex_none()
                            .text_xs()
                            .text_color(muted)
                            .child(tr("资产库归档…")),
                    )
                    .on_click(move |_, window, cx| host.open_asset_trash(window, cx))
            });
            trash_section = div()
                .v_flex()
                .w_full()
                .min_h_0()
                .when(trash_expanded, |s| s.flex_1())
                .when(!trash_expanded, |s| s.flex_none())
                .child(trash_head)
                .children(asset_trash_row)
                .child(
                    Collapsible::new()
                        .open(trash_expanded)
                        .h_full()
                        .content(
                            div()
                                .w_full()
                                .flex_1()
                                .min_h_0()
                                .overflow_y_scrollbar()
                                .px_1()
                                .pb_1()
                                .child(trash_rows),
                        ),
                );
        }
        (refs_section, trash_section)
    }

    /// 引用目录树的一层（W3，2026-12-10）。
    ///
    /// 只读浏览：目录继续下钻、文件点开（系统默认程序）。**没有任何写操作**——
    /// 不可拖、不可改名、不可删除，也不进草稿树的选中/多选体系。
    ///
    /// 展开态缺缓存时在这里补入队（与书签分区同款「render 只补任务、不读盘」）：
    /// 缓存的生命周期交给根加载收口，展开的分支在重载后不会空着。
    fn render_scratchpad_ref_children(
        &self,
        dir: &std::path::Path,
        depth: usize,
        cx: &mut Context<ScratchpadView>,
    ) -> Div {
        let theme = cx.theme();
        let fg = theme.colors.foreground;
        let muted = theme.colors.muted_foreground;
        let hover_bg = theme.colors.list_hover;

        self.ensure_scratchpad_ref_dir(dir.to_path_buf(), cx);

        let (payload, loading, error) = {
            let v = self.scratchpad.borrow();
            match v.ref_dir_nodes.get(dir) {
                Some(node) => (node.children.clone(), node.loading, node.error.clone()),
                None => (None, true, None),
            }
        };

        // 提示行（加载中 / 空目录 / 无法读取）共用同一缩进与槽宽，列表因此不跳行。
        let hint = |text: String| {
            div()
                .h_flex()
                .items_center()
                .gap_1()
                .w_full()
                .h(rems(ui::ROW_HEIGHT_COMPACT))
                .child(tree::indent_spacer(ui::TREE_INDENT, depth))
                .child(tree::disclosure_slot())
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_xs()
                        .text_color(muted)
                        .child(text),
                )
        };

        let mut col = div().v_flex().w_full();

        if let Some(err) = error {
            // 读不到是本机环境问题：只在这一支报错，不写全局 `error`（别盖掉草稿树）。
            let retry_dir = dir.to_path_buf();
            let entity = cx.entity();
            col = col.child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_1()
                    .w_full()
                    .h(rems(ui::ROW_HEIGHT_COMPACT))
                    .child(tree::indent_spacer(ui::TREE_INDENT, depth))
                    .child(tree::disclosure_slot())
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .text_color(muted)
                            .child(tr("无法读取"))
                    )
                    .child(
                        Button::new(format!("sp-ref-retry-{}", dir.display()))
                            .ghost()
                            .small()
                            .label(tr("重试"))
                            .tooltip(err)
                            .on_click(move |_, _window, app| {
                                entity.update(app, |this, cx| {
                                    this.retry_scratchpad_ref_dir(retry_dir.clone(), cx)
                                })
                            }),
                    ),
            );
            return col;
        }

        let Some(payload) = payload else {
            let _ = loading;
            return col.child(hint(tr("加载中…").to_string()));
        };

        if payload.children.is_empty() {
            col = col.child(hint(tr("（空目录）").to_string()));
        }

        for child in payload.children.iter() {
            let is_dir = child.is_dir;
            let expanded = is_dir && {
                let v = self.scratchpad.borrow();
                v.ref_dirs_expanded.contains(&child.path)
            };
            let entity = cx.entity();
            let toggle_path = child.path.clone();
            let open_path = child.path.to_string_lossy().to_string();
            let name = child.name.clone();
            let icon_path = if is_dir {
                "icons/folder.svg"
            } else {
                scratchpad_type_icon(&name)
            };
            col = col.child(
                div()
                    .id(format!("sp-ref-c-{}", child.path.display()))
                    .h_flex()
                    .items_center()
                    .gap_1()
                    .w_full()
                    .h(rems(ui::ROW_HEIGHT_COMPACT))
                    .rounded_sm()
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover_bg))
                    .child(tree::indent_spacer(ui::TREE_INDENT, depth))
                    .child(
                        tree::disclosure_slot()
                            .children(is_dir.then(|| tree::disclosure_icon(expanded, muted))),
                    )
                    .child(
                        Icon::empty()
                            .path(icon_path)
                            .size(rems(ui::ICON_SIZE_MD))
                            .flex_none()
                            .text_color(muted),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .text_color(fg)
                            // 元素断言锚点（`tests/refs.rs` 渲染用例用；`.id()` 不注册 debug_bounds）。
                            .debug_selector({
                                let n = name.clone();
                                move || format!("sp-ref-child-{n}")
                            })
                            .child(name),
                    )
                    .on_click(move |_, _window, app| {
                        let dir_path = toggle_path.clone();
                        let file_path = open_path.clone();
                        entity.update(app, |this, cx| {
                            if is_dir {
                                this.toggle_scratchpad_ref_dir(dir_path, cx)
                            } else {
                                this.open_scratchpad_location(file_path, cx)
                            }
                        });
                    }),
            );
            if expanded {
                col = col.child(self.render_scratchpad_ref_children(&child.path, depth + 1, cx));
            }
        }

        if payload.truncated {
            col = col.child(hint(format!(
                "仅显示前 {} 项",
                crate::jobs::REF_DIR_LIMIT
            )));
        }
        col
    }
}
