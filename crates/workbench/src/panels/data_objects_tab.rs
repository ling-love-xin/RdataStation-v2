//! 「数据对象」右 dock tab：DuckDB 分析实例目录事实的递归画像，与左侧数据导航栏同一套
//! 目录树画法（段标题 → 容器 → 叶子，缩进分层，折叠 / 懒加载）。
//!
//! 取数在**事件路径**（构造 / 刷新）跑一次并写进 `Shared::data_objects`，渲染只读缓存——
//! `collect` 内含读盘与查库，放进 render 就是每帧 I/O（gpui-kit-dev 禁止）。
//! 本地递归树由 [`data_objects::tree`] 装配；`Shared::data_objects` 另留一份扁平清单供
//! 右栏 / 属性面板等既有消费方读取。
//!
//! 远端源的表清单**另有后台通道**（[`crate::services::source_kids_jobs`]）：逐层 introspect
//! 是网络往返，不占 UI 线程；回执由宿主泵取回，经 `find_mut_node` + `attach_remote_leaves`
//! 回填进树。
//!
//! 动作位全走右键：看 / 抄 / 改身份类（打开、洞察、导出、草稿、属性、复制引用名）；
//! 连接行的挂载 / 卸载对齐现有 ATTACH / DETACH 引擎路径，不另造挂载链路。

use gpui_kit::base::StyledExt;
use gpui_kit::component::ActiveTheme;
use gpui_kit::component::Icon;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::collapsible::Collapsible;
use gpui_kit::component::dock::PanelEvent as BasePanelEvent;
use gpui_kit::component::dock::{BasePanel, Panel as ComponentPanel, PanelControl};
use gpui_kit::component::empty::{
    Empty, EmptyDescription, EmptyHeader, EmptyMedia, EmptyTitle,
};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::tag::Tag;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use shared::i18n::tr;

use std::collections::HashSet;

use workbench_shell::panel_toolbar::PanelToolbar;
use workbench_shell::{tree, ui};

use crate::components::data_objects::{self, Group};
use crate::view::RightPanel;

use super::Shared;

/// 面板底部那一行提示：成功与失败不能一个颜色，否则失败的话会被当背景读过去
#[derive(Clone)]
struct PanelNote {
    text: String,
    is_error: bool,
}

impl PanelNote {
    fn error(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            is_error: true,
        }
    }
}

/// 展开后的叶子清单由 [`crate::services::source_kids_jobs`] 在 worker 线程取回
use crate::services::source_kids_jobs::{self, Kids};

pub struct DataObjectsTab {
    shared: Shared,
    focus_handle: FocusHandle,
    /// 上一次动作的结果；`None` = 没动作过或已恢复
    note: Option<PanelNote>,
    /// 上次刷新时的进程内存读数（字节, 临时表数）；`None` = 读不到
    memory: Option<(u64, usize)>,
    /// 收起的段：段头照画（带计数），行不画——空段也得让人知道它空着
    collapsed: Vec<Group>,
    /// 展开着的树节点（键 = 节点 key）：源行 / 容器层的展开态，跨刷新保留。
    expanded: HashSet<String>,
    /// 面板本地递归目录树（由 [`data_objects::tree`] 装配）。
    ///
    /// 与导航栏 `NavNode.children` 同构：本地三层内联进 `children`，远端源先挂待加载
    /// 标记，回执经 `Node::find_mut` + [`data_objects::attach_remote_leaves`] 回填。
    /// `Shared::data_objects` 仍留一份扁平清单，供右栏 / 属性面板等既有消费方读取。
    tree: Vec<data_objects::Node>,
    /// 正在后台列举的源（键 = 源行 key）：同一源不重复提交，展开时画「正在列举」
    loading_sources: HashSet<String>,
    /// 清单版本号（`Shared::data_objects_epoch`）上次同步到的值：变了就重取，
    /// 让面板跟上「连接变化 / 查询产出结果集 / 加源 / 切项目」
    seen_epoch: u64,
    /// 单选高亮的节点 key（属性等动作仍走右键，不做选中联动；与导航 `selected_key` 同口径）。
    selected_key: Option<String>,
}

impl DataObjectsTab {
    pub fn new(shared: Shared, cx: &mut Context<Self>) -> Self {
        let shared_epoch = shared.data_objects_epoch.get();
        let mut tab = Self {
            shared,
            focus_handle: cx.focus_handle(),
            note: None,
            memory: None,
            // 默认形态与草稿箱一致：**只有主段（源）展开**，其余三段收起沉底。
            // 四段全展开时各吃 1/4 高度，空段也占四分之一（实机反馈 2026-12-21：
            // 「表 0」占着一大块空白，源只露出一截）——展开谁由用户点。
            collapsed: vec![Group::Table, Group::File, Group::Cloud],
            expanded: HashSet::new(),
            tree: Vec::new(),
            loading_sources: HashSet::new(),
            // 初值故意落后于 Shared（`refresh` 里会同步成当前值）：构造那次刷新已经取过，
            // 不能让「首次 render 又发现 epoch 变了」再白重取一遍
            seen_epoch: shared_epoch,
            selected_key: None,
        };
        tab.refresh(cx);
        tab
    }

    /// 收起 / 展开一段（段头 caret 回调）
    fn toggle_group(&mut self, group: Group, cx: &mut Context<Self>) {
        if let Some(index) = self.collapsed.iter().position(|item| item == &group) {
            self.collapsed.remove(index);
        } else {
            self.collapsed.push(group);
        }
        cx.notify();
    }

    /// 直接指定「哪几段收起」（键盘 / 测试用；与点段头同一份状态）。
    ///
    /// 只设收起集、不动数据；传空数组 = 全展开。`tests/data_objects_sections.rs`
    /// 靠它把「源段收起 + 其余段收起」摆出来量高度。
    pub fn set_collapsed(&mut self, groups: Vec<Group>, cx: &mut Context<Self>) {
        self.collapsed = groups;
        cx.notify();
    }

    /// 重新取一次清单（事件路径）。
    ///
    /// 资产那段不走库查询：资产面板实体已经把存活行载在内存里（`view_rows`），
    /// 这里只做形状翻译。资产面板在侧栏构造期就建好并**预载一次**（`build_resources_panel`
    /// 尾部的 `refresh_resources`，注释点名就是为本面板预载的），项目切换与资产增删也都会
    /// 推新快照——所以这里**永远有行可读**，不需要自己开连接查库（那是两套真相）。
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        // 同步版本号：这次取的就是当前现实，下一次 render 不该再判「脏了」
        self.seen_epoch = self.shared.data_objects_epoch.get();
        let mut collected = data_objects::collect(&self.shared);
        // 内存读数在这里取：render 每帧跑，不能在里面查库。
        // `None` 不算失败——上限没设、pragma 不支持都是正常形态，界面显示「—」。
        self.memory = engine::duckdb::DuckDBManager::memory_stats()
            .ok()
            .and_then(|stats| stats.database_bytes.map(|bytes| (bytes, stats.table_count)));
        collected.assets = self.assets_from_panel(cx);
        // 资产行单独存一份：`Object` 只带名字与版本，构造来源还要本体路径
        *self.shared.data_object_assets.borrow_mut() = collected.assets.clone();
        *self.shared.data_objects.borrow_mut() = data_objects::objects(&collected);
        // 递归目录树：本地三层（分析库本体 / 文件源 / 表段临时表）内联进 children，
        // 远端连接 / 联邦源挂待加载标记，回执再回填（见 [`Self::apply_kids`]）。
        self.tree = data_objects::tree(&collected);
        // 展开着的源行：清单重取一遍（会话可能被重建，旧清单会骗人）。
        // 刷新是例行动作，失败不刷提示——真正的展开点击才把原因亮出来。
        // 取数在 worker 线程（`source_kids_jobs`），回执由宿主泵写回，这里只提交
        let expanded: Vec<String> = self.expanded.iter().cloned().collect();
        for key in expanded {
            self.request_source_children(&key, false);
        }
        cx.notify();
    }

    /// 展开 / 收起一个源行（联邦源与本地加速源可展开，其余行没有下一层）。
    ///
    /// 2026-12-19：「加源」整套入口下线（等重设计），原来那条"登记过但挂不进联邦的
    /// 连接 → 展开改成开选源器"的旁路一并摘掉：展开只剩会话内省一条路。
    fn toggle_source_expand(&mut self, key: &str, cx: &mut Context<Self>) {
        if self.expanded.contains(key) {
            self.expanded.remove(key);
            // 收起不清缓存：再展开立即可见，refresh 会让它跟上现实
        } else {
            self.expanded.insert(key.to_string());
            // 展开即提交后台列举：远端库逐层内省不占 UI 线程
            self.request_source_children(key, true);
        }
        cx.notify();
    }

    /// 提交一次源行列举到 worker（立即返回，**不阻塞 UI**）。
    ///
    /// `announce`：用户点击展开时失败要给提示（否则点了像没反应）；例行刷新的重取则静默，
    /// 避免每秒弹一遍旧错误。重绘由调用方负责（这里不 `notify`）。
    ///
    /// 同一源已在列举中就不重复提交：刷新是 1s 一次的，展开中的源会被扫到很多次，
    /// 每次都排队只会把 worker 压满、回执更晚。
    fn request_source_children(&mut self, key: &str, announce: bool) {
        if self.loading_sources.contains(key) {
            return;
        }
        // `analytics` 节点不走向后台列举：它底下的表就在本地清单里
        // （[`data_objects::analytics_children`]，`refresh` 时算好），没有远端往返可等
        if key == data_objects::analytics_key() {
            return;
        }
        // 文件源同理：产物在项目分析库的 `information_schema` 里，`refresh` 已算好
        // （[`data_objects::file_source_children`]），没有远端往返
        if data_objects::file_source_schema(key).is_some() {
            return;
        }
        let Some(source) = data_objects::source_ref(key) else {
            return;
        };
        // 连接行若挂的是文件库（`.duckdb` / `.sqlite`），叶子靠本体路径算 ATTACH 别名；
        // 网络连接没有本体路径，传 `None`。
        let mounted_file = data_objects::conn_file_path(&data_objects::collect(&self.shared), key);
        // 行上的名字：列举失败时用人名报错，不把 `conn:C_xxx` 甩给用户
        let display = self
            .shared
            .data_objects
            .borrow()
            .iter()
            .find(|object| object.key == key)
            .map(|object| object.name.clone())
            .unwrap_or_else(|| key.to_string());
        match source_kids_jobs::submit(key.to_string(), source, mounted_file, display, announce) {
            Ok(()) => {
                self.loading_sources.insert(key.to_string());
            }
            Err(reason) if announce => {
                self.note = Some(PanelNote::error(reason));
            }
            Err(_) => {}
        }
    }

    /// 「归档到分析库」回执的一次性小泵（第 35 条前半 / 第 25 条）。
    ///
    /// 归档成功 → 项目分析库多一张持久表、资产列表多一条，两处清单都过期：
    /// 除了标脏数据对象，还要让导航缓存失效（新表在导航的「项目分析库」下也要出现）。
    pub(crate) fn watch_archive(&mut self, job: u64, cx: &mut Context<Self>) {
        let executor = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            loop {
                executor.timer(std::time::Duration::from_millis(200)).await;
                let Some((note, ok)) = crate::services::archive_jobs::take_for(job) else {
                    continue;
                };
                let _ = this.update(cx, |tab, cx| {
                    if ok {
                        tab.shared.say(note, cx);
                        tab.shared.invalidate_nav_cache();
                        tab.shared.mark_data_objects_dirty(cx);
                    } else {
                        tab.shared.say_error(note, cx);
                    }
                });
                return;
            }
        })
        .detach();
    }

    /// 「移除文件源」回执的一次性小泵。
    ///
    /// 移除是两件事：`DROP SCHEMA`（分析库）+ 删登记行（项目库）。成功时两处清单都过期
    /// （源段少一行、导航的项目分析库也少一棵子树），所以除了标脏还要让导航缓存失效。
    pub(crate) fn watch_file_source(&mut self, job: u64, cx: &mut Context<Self>) {
        let executor = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            loop {
                executor.timer(std::time::Duration::from_millis(200)).await;
                let Some((note, ok)) = crate::services::file_source_jobs::take_for(job) else {
                    continue;
                };
                let _ = this.update(cx, |tab, cx| {
                    if ok {
                        tab.shared.say(note, cx);
                        tab.shared.invalidate_nav_cache();
                        tab.shared.mark_data_objects_dirty(cx);
                    } else {
                        tab.shared.say_error(note, cx);
                    }
                });
                return;
            }
        })
        .detach();
    }

    /// 确认并提交一次「移除文件源」。
    ///
    /// 破坏性动作（删 schema 里的全部产物 + 登记行），调用方负责先过确认框。
    /// id 按 schema 现场反查：行 key 只带 schema，登记行 id 不该抄进 UI 身份里。
    pub(crate) fn remove_file_source(
        &mut self,
        schema: String,
        display: String,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.shared.project.borrow().clone() else {
            self.note = Some(PanelNote::error("没有打开项目：文件源只在项目里"));
            cx.notify();
            return;
        };
        let id = engine::persistence::analysis_file_sources::list_in_project(&project.root)
            .unwrap_or_default()
            .into_iter()
            .find(|row| row.schema_name == schema)
            .map(|row| row.id);
        let Some(id) = id else {
            // 登记行已经不在（别的会话删过）：按幂等处理，让面板重新对齐现实
            self.shared
                .say_error(format!("登记里已经找不到 `{schema}`，正在重取清单"), cx);
            self.shared.mark_data_objects_dirty(cx);
            return;
        };
        let job = crate::services::file_source_jobs::submit_remove(
            project.root.clone(),
            id,
            schema,
            display,
        );
        self.watch_file_source(job, cx);
    }

    /// 回执写回树（宿主泵调用）。`key` 仍然展开着才写——用户可能已经收起了。
    pub(crate) fn apply_kids(
        &mut self,
        outcome: source_kids_jobs::Outcome,
        cx: &mut Context<Self>,
    ) {
        self.loading_sources.remove(&outcome.key);
        let error: Option<String> = match outcome.result {
            Ok(Kids::Mounted(tables)) => {
                let leaves: Vec<data_objects::Object> = tables
                    .iter()
                    .map(|table| data_objects::mounted_table_object(&outcome.key, table))
                    .collect();
                if let Some(node) = data_objects::find_mut_node(&mut self.tree, &outcome.key) {
                    data_objects::attach_remote_leaves(node, leaves, None, None);
                }
                None
            }
            Ok(Kids::Connection { catalog, leaves }) => {
                if let Some(node) = data_objects::find_mut_node(&mut self.tree, &outcome.key) {
                    data_objects::attach_remote_leaves(node, leaves, Some(catalog), None);
                }
                None
            }
            Err(reason) => {
                let error = if outcome.announce {
                    self.note = Some(PanelNote::error(reason.clone()));
                    Some(reason)
                } else {
                    Some(reason)
                };
                if let Some(node) = data_objects::find_mut_node(&mut self.tree, &outcome.key) {
                    node.attach_children(Vec::new(), None, error.clone());
                }
                return;
            }
        };
        let _ = error;
        cx.notify();
    }

    /// 从资产面板的已载行取资产（只读；不触发任何加载）
    fn assets_from_panel(&self, cx: &mut Context<Self>) -> Vec<data_objects::AssetRow> {
        let Some(weak) = self.shared.resources_panel.borrow().clone() else {
            return Vec::new();
        };
        let Some(panel) = weak.upgrade() else {
            return Vec::new();
        };
        let rows = panel.read(cx).view_rows().to_vec();
        rows.into_iter()
            .map(|row| data_objects::AssetRow {
                version: u32::try_from(row.version).unwrap_or(0),
                payload_rel_path: row.payload_rel_path,
                resource_id: row.id,
                // 表型才有表名（`kind` 已按表名判过，见 `ArchiveKind::resolve`）。
                // 行上不显示它，但「升级到全局」需要它——面板只拿得到行，拿不到详情。
                analytics_table: row.analytics_table,
                name: row.name,
                detail: row.tail,
            })
            .collect()
    }

    /// 递归铺开一组树节点（段内 / 容器子层共用）。
    fn render_tree_nodes(
        &self,
        nodes: &[data_objects::Node],
        depth: usize,
        list: Stateful<Div>,
        entity: &Entity<DataObjectsTab>,
        cx: &mut Context<Self>,
        query: &str,
    ) -> Stateful<Div> {
        let mut list = list;
        for node in nodes {
            if !Self::node_visible(node, query) {
                continue;
            }
            list = self.render_node(node, depth, list, entity, cx);
        }
        list
    }

    /// 搜索命中：名字命中，或任一后代命中（命中的祖先要保留展开上下文）。
    fn node_visible(node: &data_objects::Node, query: &str) -> bool {
        query.is_empty()
            || node.name.to_lowercase().contains(query)
            || node.children.iter().any(|child| Self::node_visible(child, query))
    }

    /// 画单个树节点：容器（本体 / catalog / schema / 文件源）带展开指示，叶子带身份小标。
    fn render_node(
        &self,
        node: &data_objects::Node,
        depth: usize,
        list: Stateful<Div>,
        entity: &Entity<DataObjectsTab>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let colors = cx.theme().colors;
        let object = node.object.clone();
        let is_container = node.has_children();
        let open = self.expanded.contains(&node.key);
        let selected = self.selected_key.as_deref() == Some(node.key.as_str());
        let muted = colors.muted_foreground;
        // 图标颜色 = 源行三态（2026-12-20 拍板）：亮 = 已挂载、暗 = 未挂载、红 = 上次挂载失败。
        // 「挂没挂」只认 DuckDB 事实（`collected.attached_aliases` → `node.object.mounted`），
        // 失败原话在 `node.error` 上（只有未挂载的行才带）。非源行维持"中性色，类别靠形状"。
        let source_row = matches!(node.kind, data_objects::NodeKind::Source);
        let mounted = object.as_ref().is_some_and(|obj| obj.mounted);
        let icon_color = if node.error.is_some() {
            colors.danger
        } else if source_row && mounted {
            colors.primary
        } else {
            muted
        };

        // 类别形状与导航一致：源/库=database，schema=folder-tree，文件源=folder，文件=file-spreadsheet，
        // 表=table，视图=eye；资产路径取自 gpui-kit-assets 全量 Lucide（与 `nav_icon` 同法）。
        let icon_path: &'static str = match node.kind {
            data_objects::NodeKind::Source | data_objects::NodeKind::Catalog => "icons/database.svg",
            data_objects::NodeKind::Schema => "icons/folder-tree.svg",
            data_objects::NodeKind::FileSource => {
                if open { "icons/folder-open.svg" } else { "icons/folder.svg" }
            }
            data_objects::NodeKind::File => "icons/file-spreadsheet.svg",
            data_objects::NodeKind::Cloud => "icons/cloud.svg",
            data_objects::NodeKind::Table => {
                if object.as_ref().is_some_and(|obj| obj.is_view()) {
                    "icons/eye.svg"
                } else {
                    "icons/table.svg"
                }
            }
            data_objects::NodeKind::Column => "icons/columns-3.svg",
            data_objects::NodeKind::Section => "icons/database.svg",
        };
        let icon = Icon::empty()
            .path(icon_path)
            .size(rems(ui::ICON_SIZE_SM))
            .flex_none()
            .text_color(icon_color);

        let key = node.key.clone();
        let name = node.name.clone();
        let note = object.as_ref().map(|obj| obj.note.clone()).unwrap_or_default();

        // 箭头自带点击热区：只切展开 / 折叠，`stop_propagation` 不冒泡到行本体（不改选中）。
        // 无子节点留同宽空位，保证同层行标题左边缘对齐（槽宽是缩进算式的一部分）。
        let disclosure = if is_container {
            let entity_c = entity.clone();
            let key_c = key.clone();
            tree::disclosure_slot()
                .h_full()
                .cursor_pointer()
                .id(SharedString::from(format!("data-object-exp-{key_c}")))
                .on_click(move |_ev, _window, app| {
                    entity_c.update(app, |tab, cx| {
                        tab.toggle_source_expand(&key_c, cx);
                        cx.notify();
                    });
                    app.stop_propagation();
                })
                .child(tree::disclosure_icon(open, muted))
                .into_any_element()
        } else {
            tree::disclosure_slot().into_any_element()
        };

        let row_entity = entity.clone();
        let row_key = key.clone();
        let focus = self.focus_handle.clone();
        let mut row = div()
            .id(SharedString::from(format!("data-object-row-{key}")))
            .debug_selector(|| format!("data-object-row-{key}"))
            .h_flex()
            .items_center()
            .w_full()
            .h(rems(ui::NAV_ROW_TREE))
            .pr_1()
            // 首层行与段头同一条左缘（12px = 0.75rem）：上一版首层是 22px（0.5 + 0.875×1），
            // 挂在 12px 的段头下面像被"缩进入口"了一档；第二层起每层 +14px（0.875rem）。
            .pl(rems(tree::indent_rem(
                0.75,
                ui::TREE_INDENT,
                depth.saturating_sub(1),
            )))
            .gap_1()
            .relative()
            .cursor_pointer()
            // 悬停不覆盖选中：选中锚点不能被 hover 抹掉（与导航同一口径）。
            .when(selected, |s| {
                s.bg(colors.list_active)
                    .child(tree::active_bar(colors.list_active_border))
            })
            .when(!selected, |s| s.hover(|s| s.bg(colors.list_hover)))
            .child(disclosure)
            .child(icon)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .text_ellipsis()
                    .text_xs()
                    .text_color(colors.foreground)
                    .child(name.clone()),
            )
            .when(!note.is_empty(), |el| {
                el.child(
                    div()
                        .flex_none()
                        .min_w_0()
                        .overflow_hidden()
                        .text_ellipsis()
                        .text_xs()
                        .text_color(muted)
                        .child(note),
                )
            })
            // 行本体单击只选中（展开归箭头）；不做双击行为（与导航拍板口径 B 一致）。
            .on_click(move |_, window, app| {
                focus.focus(window, app);
                row_entity.update(app, |tab, cx| {
                    tab.selected_key = Some(row_key.clone());
                    cx.notify();
                });
            });

        if let Some(obj) = &object
            && !obj.pill.is_empty()
        {
            row = row.child(
                Tag::secondary()
                    .rounded_full()
                    .flex_none()
                    .child(obj.pill_text()),
            );
        }

        // 列子节点（已加载对象的字段层）：菜单与「复制列清单」都按它们生成
        let is_column = node.kind == data_objects::NodeKind::Column;
        let column_names: Vec<String> = node
            .children
            .iter()
            .filter(|child| child.kind == data_objects::NodeKind::Column)
            .map(|child| child.name.clone())
            .collect();
        let row = row.context_menu(Self::build_menu(
            entity,
            &self.shared,
            object.clone(),
            &name,
            is_column,
            column_names,
        ));

        let mut list = list.child(row.into_any_element());

        if is_container && open {
            if !node.loaded {
                if self.loading_sources.contains(&node.key) {
                    list = list.child(self.node_notice(
                        depth,
                        "正在列举这个源里的表…",
                        colors.muted_foreground,
                    ));
                }
            } else if let Some(error) = &node.error {
                list = list.child(self.node_notice(depth, error, colors.danger));
            } else {
                list = self.render_tree_nodes(
                    &node.children,
                    depth + 1,
                    list,
                    entity,
                    cx,
                    "",
                );
            }
        }
        list
    }

    /// 行右键菜单：看 / 抄 / 改身份类动作；挂载 / 卸载对齐现有 ATTACH / DETACH 引擎路径。
    ///
    /// `is_column` / `column_names` 来自节点自身：列行只摆「复制引用名」（= 复制列名），
    /// 表行额外摆「复制列清单」（本表列名按声明序逗号拼接，与结果区「复制列名」同形）。
    fn build_menu(
        entity: &Entity<DataObjectsTab>,
        shared: &Shared,
        object: Option<data_objects::Object>,
        name: &str,
        is_column: bool,
        column_names: Vec<String>,
    ) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
        let entity = entity.clone();
        let shared = shared.clone();
        let obj = object.clone();
        let name = name.to_string();

        move |menu, _window, _cx| {
            let mut menu = menu;
            let Some(obj) = obj.clone() else {
                return menu;
            };
            let in_project_analytics = matches!(
                obj.key.split(':').next(),
                Some("persistent" | "project" | "asset")
            );

            // 源段的表叶：「进入分析引擎…」——副本进 `rds_tmp`（临时表）或项目分析库（持久表）。
            //
            // 判定不看前缀：表叶的键是 `…|schema|table`（两级管道），且带限定引用名；
            // 源行 / 数据库行 / schema 行都没有这种键形，不会被误摆。
            if !is_column
                && obj.group == data_objects::Group::Source
                && obj.mounted
                && obj.key.matches('|').count() >= 2
                && let Some(reference) = obj
                    .sql_ref
                    .clone()
                    .filter(|reference| !reference.trim().is_empty())
            {
                let s = shared.clone();
                let label = name.clone();
                let formula = format!("SELECT * FROM {reference}");
                menu = menu.item(PopupMenuItem::new(tr("进入分析引擎…")).on_click(
                    move |_, window, cx| {
                        crate::components::engine_table_dialog::open_engine_table_dialog(
                            &s,
                            crate::components::engine_table_dialog::EngineTableAsk {
                                label: label.clone(),
                                kind: engine::persistence::analysis_table_sources::TableSourceKind::Load,
                                formula: formula.clone(),
                                seed: crate::components::engine_table_dialog::EngineTableSeed::Select(
                                    formula.clone(),
                                ),
                            },
                            window,
                            cx,
                        );
                    },
                ));
            }

            // 有引用名且已挂载：编辑器打开 / 洞察 / Mock / 导出 / 草稿
            // （列行不摆这批：列不是能"打开 / 洞察 / 导出"的对象）
            if let Some(reference) = obj
                .sql_ref
                .clone()
                .filter(|r| !r.trim().is_empty() && obj.mounted && !is_column)
            {
                menu = with_reference_actions(menu, &shared, &name, &reference, in_project_analytics);
            }

            // 未登记表：归档为表资产（只写登记，不搬数据）
            if let (false, Some(table)) = (
                is_column,
                obj.key
                    .strip_prefix("persistent:")
                    .or_else(|| obj.key.strip_prefix("project:"))
                    .map(str::to_string),
            ) {
                let s = shared.clone();
                let label = name.clone();
                menu = menu.item(PopupMenuItem::new(tr("归档为表资产")).on_click(
                    move |_, _, cx| {
                        crate::components::result_set_actions::archive_table_asset(
                            &s, &table, &label, cx,
                        );
                    },
                ));
            }

            // 表层临时表（结果集 `result:` / 载入副本 `load:`）：删除走 `instance.drop_temp`，
            // 清空走 `instance.truncate_temp`，重命名走 `instance.rename_temp`（登记册同步换名）。
            //
            // 记录驱动之后：「重新加载」按登记里的配方重跑（表不在时的唯一出路）；
            // 清空 / 重命名只对**表真在**的行开放（表都不在，清什么、改什么）。
            if !is_column
                && let Some(table) = obj
                    .key
                    .strip_prefix("result:")
                    .or_else(|| obj.key.strip_prefix("load:"))
                    .map(str::to_string)
            {
                let s = shared.clone();
                let tname = table.clone();
                menu = menu.item(PopupMenuItem::new(tr("重新加载")).on_click(
                    move |_, _, cx| {
                        crate::components::data_objects_load::reload_table_source(
                            &s, &tname, cx,
                        );
                    },
                ));
            }
            if !is_column
                && obj.mounted
                && let Some(table) = obj
                    .key
                    .strip_prefix("result:")
                    .or_else(|| obj.key.strip_prefix("load:"))
                    .map(str::to_string)
            {
                let s = shared.clone();
                let tname = table.clone();
                menu = menu.item(PopupMenuItem::new(tr("重命名…")).on_click(
                    move |_, window, cx| {
                        crate::components::data_objects_load::open_rename_temp_dialog(
                            &s, &tname, window, cx,
                        );
                    },
                ));
                let s = shared.clone();
                let tname = table.clone();
                let display = name.clone();
                menu = menu.item(PopupMenuItem::new(tr("清空…")).on_click(
                    move |_, window, cx| {
                        let s = s.clone();
                        let tname = tname.clone();
                        let display = display.clone();
                        window.open_alert_dialog(cx, move |alert, _w, _cx| {
                            let s = s.clone();
                            let tname = tname.clone();
                            alert
                                .confirm()
                                .title(tr("清空临时表"))
                                .description(format!(
                                    "将删除 `{display}` 的全部数据行，表结构保留。此操作不可撤销。确定继续？"
                                ))
                                .on_ok(move |_w, _cx, cx| {
                                    crate::components::data_objects_load::truncate_temp_source(
                                        &s, &tname, cx,
                                    );
                                    true
                                })
                        });
                    },
                ));

                let s = shared.clone();
                let tname = table.clone();
                let display = name.clone();
                menu = menu.item(PopupMenuItem::new(tr("删除…")).on_click(
                    move |_, window, cx| {
                        let s = s.clone();
                        let tname = tname.clone();
                        let display = display.clone();
                        window.open_alert_dialog(cx, move |alert, _w, _cx| {
                            let s = s.clone();
                            let tname = tname.clone();
                            alert
                                .confirm()
                                .title(tr("删除临时表"))
                                .description(format!(
                                    "将从分析实例删除临时表 `{display}` 并同步摘掉登记。这是会话级产物，删除后不可恢复。确定继续？"
                                ))
                                .on_ok(move |_w, _cx, cx| {
                                    crate::components::data_objects_load::drop_temp_source(
                                        &s, &tname, cx,
                                    );
                                    true
                                })
                        });
                    },
                ));
            }

            // 库文件视图：存为快照
            if let Some(alias) = data_objects::fileview_alias(&obj.key) {
                let s = shared.clone();
                let alias = alias.to_string();
                menu = menu.item(PopupMenuItem::new("存为快照").on_click(move |_, _, cx| {
                    let path = engine::duckdb::file_view::file_entries()
                        .into_iter()
                        .find(|(seen, _)| seen == &alias)
                        .map(|(_, path)| path);
                    match path {
                        Some(path) => {
                            crate::components::file_actions::archive_file_as_snapshot(&s, &path, cx)
                        }
                        None => s.say_error(format!("存快照：找不到 {alias} 的路径"), cx),
                    }
                }));
            }

            // 文件源：重命名（内置 project / global）
            if let Some(schema) = data_objects::file_source_schema(&obj.key)
                .filter(|s| matches!(*s, "project" | "global"))
            {
                let s = shared.clone();
                let schema = schema.to_string();
                let current = name.clone();
                menu = menu.item(PopupMenuItem::new(tr("重命名…")).on_click(move |_, window, cx| {
                    crate::components::data_objects_load::open_rename_file_source_dialog(
                        &s, &schema, &current, window, cx,
                    );
                }));
            }

            // 文件源：移除（删 schema + 登记行），破坏性先确认
            if let Some(schema) = data_objects::file_source_schema(&obj.key) {
                let ent = entity.clone();
                let schema = schema.to_string();
                let display = name.clone();
                menu = menu.item(PopupMenuItem::new(tr("移除这个源…")).on_click(
                    move |_, window, cx| {
                        let ent = ent.clone();
                        let schema = schema.clone();
                        let display = display.clone();
                        window.open_alert_dialog(cx, move |alert, _w, _cx| {
                            let ent = ent.clone();
                            let schema = schema.clone();
                            let display = display.clone();
                            alert
                                .confirm()
                                .title(tr("移除文件源"))
                                .description(format!(
                                    "将删除会话库里的 schema `{schema}`（含里面的全部视图 / 物化表）以及 `{display}` 的登记行。源文件本身不动。确定继续？"
                                ))
                                .on_ok(move |_w, _cx, cx| {
                                    let ent = ent.clone();
                                    let schema = schema.clone();
                                    let display = display.clone();
                                    ent.update(cx, |tab, cx| tab.remove_file_source(schema, display, cx));
                                    true
                                })
                        });
                    },
                ));
            }

            // 登记行（`reg:<别名>`）：一条登记行 = 一次 ATTACH 的完整参数，
            // 所以行上只有「按这行挂 / 卸」和「改这行 / 删这行」，没有第二套语义。
            // 挂/卸只给与此刻相反的那个动作（图标已经是三态，不再用置灰表达状态）。
            if let Some(alias) = data_objects::reg_alias(&obj.key).map(str::to_string) {
                let s = shared.clone();
                let a = alias.clone();
                if obj.mounted {
                    menu = menu.item(PopupMenuItem::new(tr("卸载")).on_click(move |_, _, cx| {
                        crate::components::data_objects_load::unmount_attach_source(&s, &a, cx);
                    }));
                } else {
                    menu = menu.item(PopupMenuItem::new(tr("挂载")).on_click(move |_, _, cx| {
                        crate::components::data_objects_load::mount_attach_source(&s, &a, cx);
                    }));
                }

                // 改登记：开「加源」窗口的登记表页（行内可改，别名/参数/凭据都在那一页）
                let s = shared.clone();
                menu = menu.item(PopupMenuItem::new(tr("编辑登记…")).on_click(
                    move |_, window, cx| {
                        crate::components::add_source::open_add_source(s.clone(), window, cx);
                    },
                ));

                // 删登记：先卸再删（卸载失败就不删，避免"看得见摸不着"），破坏性先确认
                let s = shared.clone();
                let a = alias.clone();
                let display = name.clone();
                menu = menu.item(PopupMenuItem::new(tr("删除登记…")).on_click(
                    move |_, window, cx| {
                        let s = s.clone();
                        let a = a.clone();
                        let display = display.clone();
                        window.open_alert_dialog(cx, move |alert, _w, _cx| {
                            let s = s.clone();
                            let a = a.clone();
                            alert
                                .confirm()
                                .title(tr("删除登记"))
                                .description(format!(
                                    "将先卸下 `{display}`（若挂着），再从登记表删掉这一行。凭据与源库本身都不动。确定继续？"
                                ))
                                .on_ok(move |_w, _cx, cx| {
                                    crate::components::data_objects_load::deregister_attach_source(
                                        &s, &a, cx,
                                    );
                                    true
                                })
                        });
                    },
                ));
            }

            // 连接行：挂载（未登记候选）/ 卸载（已挂外部源），对齐 ATTACH / DETACH
            if let Some(conn_id) = data_objects::conn_id_of(&obj.key) {
                if obj.mounted {
                    let s = shared.clone();
                    let cid = conn_id.to_string();
                    menu = menu.item(PopupMenuItem::new(tr("卸载")).on_click(move |_, _, cx| {
                        crate::components::data_objects_load::unmount_network_source(&s, &cid, cx);
                    }));
                    // 已挂载连接：catalog 别名可改名
                    let s = shared.clone();
                    let cid = conn_id.to_string();
                    menu = menu.item(PopupMenuItem::new(tr("重命名…")).on_click(move |_, window, cx| {
                        crate::components::data_objects_load::open_rename_catalog_dialog(
                            &s, &cid, window, cx,
                        );
                    }));
                } else {
                    let s = shared.clone();
                    let cid = conn_id.to_string();
                    menu = menu.item(PopupMenuItem::new(tr("挂载")).on_click(move |_, window, cx| {
                        crate::components::data_objects_load::mount_network_source(&s, &cid, cx, window);
                    }));
                }

                // 源根「删除」：卸载并摘除登记行（拍板 B），连接记录本身保留；破坏性先确认。
                let s = shared.clone();
                let cid = conn_id.to_string();
                let display = name.clone();
                menu = menu.item(PopupMenuItem::new(tr("删除…")).on_click(
                    move |_, window, cx| {
                        let s = s.clone();
                        let cid = cid.clone();
                        let display = display.clone();
                        window.open_alert_dialog(cx, move |alert, _w, _cx| {
                            let s = s.clone();
                            let cid = cid.clone();
                            alert
                                .confirm()
                                .title(tr("删除源"))
                                .description(format!(
                                    "将从分析实例卸载 `{display}` 并摘除它的登记行；连接记录本身保留，凭据不动。确定继续？"
                                ))
                                .on_ok(move |_w, _cx, cx| {
                                    crate::components::data_objects_load::deregister_source(
                                        &s, &cid, cx,
                                    );
                                    true
                                })
                        });
                    },
                ));
            }

            // 资产行：版本历史
            if let Some(resource_id) = obj.key.strip_prefix("asset:").map(str::to_string) {
                let s = shared.clone();
                menu = menu.item(PopupMenuItem::new("版本…").on_click(move |_, _, cx| {
                    let panel = s
                        .sidebar_panel
                        .borrow()
                        .as_ref()
                        .and_then(|weak| weak.upgrade());
                    let Some(panel) = panel else {
                        s.say_error("资产库面板还没建好，稍后再试".to_string(), cx);
                        return;
                    };
                    panel.update(cx, |panel, cx| {
                        panel.request_repair_action(
                            analytics_resource::dialogs::index_repair::RepairAction::OpenVersions {
                                resource_id: resource_id.clone(),
                            },
                            cx,
                        );
                    });
                }));
            }

            // 属性（列行不摆：列没有「身份 / 来源 / 生命周期」可看，类型已写在行尾）
            if !is_column {
                let props = shared.clone();
                let props_obj = obj.clone();
                menu = menu.item(PopupMenuItem::new("属性…").on_click(move |_, window, cx| {
                    crate::components::object_props::open_object_props(
                        props.clone(), props_obj.clone(), window, cx,
                    );
                }));
            }

            // 复制引用名
            if let Some(reference) = obj.sql_ref.clone().filter(|r| !r.trim().is_empty()) {
                let s = shared.clone();
                menu = menu.item(PopupMenuItem::new("复制引用名").on_click(move |_, _, cx| {
                    cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(reference.clone()));
                    s.say(format!("已复制引用名：{reference}"), cx);
                }));
            }

            // 复制列清单：只给表 / 视图（列行的清单没有意义），按声明序逗号拼接。
            if !column_names.is_empty() {
                let s = shared.clone();
                let list = column_names.join(", ");
                menu = menu.item(
                    PopupMenuItem::new(format!("复制列清单（{} 列）", column_names.len()))
                        .on_click(move |_, _, cx| {
                            cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(
                                list.clone(),
                            ));
                            s.say("已复制列清单".to_string(), cx);
                        }),
                );
            }

            menu
        }
    }

    /// 远端列举 / 失败的占位行：缩进与叶子对齐，只说明状态。
    fn node_notice(&self, depth: usize, text: &str, color: Hsla) -> AnyElement {
        div()
            .h_flex()
            .items_center()
            .gap_1()
            .h(rems(ui::NAV_SUBLINE))
            .pr_1()
            .pl(rems(tree::indent_rem(
                0.75,
                ui::TREE_INDENT,
                depth.saturating_sub(1),
            )))
            .child(tree::disclosure_slot())
            .child(div().text_xs().text_color(color).child(text.to_string()))
            .into_any_element()
    }

    fn render_body(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        // 清单叶子总数：从本地递归树清点（远端源的表只在展开时回填进 children）。
        let mut total_objects: Vec<data_objects::Object> = Vec::new();
        for node in &self.tree {
            node.collect_objects(&mut total_objects);
        }
        let total = total_objects.len();
        // 搜索框：`InputState` 要窗口才能建，面板 `new` 没有窗口，所以按 key 在渲染时惰性建
        // （同一 id 每次拿到的是同一个实体，输入内容不会因重渲染丢）
        let search = window.use_keyed_state("data-objects-search", cx, |window, cx| {
            InputState::new(window, cx).placeholder(tr("输入表名 / 文件名，直接定位"))
        });
        let query = search.read(cx).value().trim().to_lowercase();

        let count_label = format!("{} 个", total);
        let memory_label = match self.memory {
            Some((bytes, tables)) => format!(
                "进程 DuckDB · {} · {} 张临时表",
                data_objects::format_bytes(bytes),
                tables
            ),
            None => "进程 DuckDB · —".to_string(),
        };
        let status_text = format!("{count_label} · {memory_label}");
        let colors = cx.theme().colors;
        let entity = cx.entity();

        // 统一容器（`PanelToolbar`）：36 高 / 左缘 12 / 1px 下边界 / 左槽可伸缩 + 右槽固定
        // 都由它决定。左缘 = 外层 `PANEL_TOOLBAR_PADDING`(8) + `Toolbar::p_1`(4) = 12，
        // 与下面的 chips / 状态栏 / 行 / 托盘同一条线。
        //
        // 这一行就是这个面板的头行（Dock 标题栏只做容器管理，没有面板内的第二行标题），
        // 所以取 `PANEL_HEADER_HEIGHT`（2.25rem = 36）。32 是「面板内第二行」的档
        // （资产库那条面板内工具条），夹在一排 36 的头行里横向一眼就差 4px。
        //
        // 这两个动作**不放 Dock 标题栏**：兄弟面板一律把动作留在面板自己的工具栏里
        // （`toolbar_buttons` 返回 None，标题栏只做容器管理），否则同一排标题栏里
        // 有的 tab 有按钮、有的没有，横向也对不齐。
        //
        // 全面板一条左缘（12）：工具栏 / chips / 状态栏 / 行 / 托盘都从这条线起。
        // 上一版是 4（工具栏、chips）、8（状态栏）、12（行）三条线并在一屏里。
        let toolbar = PanelToolbar::new("data-objects-toolbar")
            .left(
                // 搜索框占满除按钮之外的宽度（`min_w_0`：窄面板下允许被压缩）
                div()
                    .flex_1()
                    .min_w_0()
                    .debug_selector(|| "data-objects-search-slot".to_string())
                    // 单行 `Input` 的高度由 `Size` 档定（`sizing.rs::input_h`：Small = `h_6` = 24），
                    // 它的 `.h()` 只对多行输入生效（`input.rs` 里 `.when(is_multi_line)` 才用）。
                    // 上一版写 `CONTROL_HEIGHT_SM`（26）实际画出来是 32（Medium 档），
                    // 与 24 的按钮差 8px——这一行四个控件必须同高。
                    // 样式与左侧导航 / 草稿箱 / 资产库同一档：**无边框 + `input.background`
                    // 填充底**（`bordered(false)` 只去边框、保留底色；`appearance(false)` 才会连底一起去）。
                    // 聚焦时才出边框（`focus_bordered`）——实机反馈 2026-11-25 第 2 条：
                    // 左右两个搜索框一个是填充底、一个是 1px 亮边框，并排看着不是一套控件。
                    .child(
                        Input::new(&search)
                            .small()
                            .bordered(false)
                            .focus_bordered(true),
                    ),
            )
            .right(
                div()
                    .h_flex()
                    .items_center()
                    .flex_none()
                    .gap_1()
                    .debug_selector(|| "data-objects-scope-hint-slot".to_string())
                    .child({
                        // 「加源」：唯一新建入口（规格 §7）。动作只开向导，不在这里做挂载 / 建 schema。
                        // 纯图标（2026-12-21 拍板：工具栏三颗按钮都不带文字，靠 tooltip 说明）——
                        // 文字一长，窄面板里搜索框就被挤没。
                        let shared = self.shared.clone();
                        Button::new("data-objects-add-source")
                            .ghost()
                            .small()
                            .icon(gpui_kit::assets::IconName::Plus)
                            .tooltip(tr("加源：开加源向导（库文件 / 连接）"))
                            .on_click(move |_, window, cx| {
                                crate::components::add_source::open_add_source(
                                    shared.clone(),
                                    window,
                                    cx,
                                );
                            })
                    })
                    .child({
                        // 「密钥」：`analysis_credentials` 的增 / 删 / 概查，**独立窗口**
                        // （弹窗一关就没了，凭据表是要反复看、对着改的）
                        let shared = self.shared.clone();
                        Button::new("data-objects-credentials")
                            .ghost()
                            .small()
                            .icon(gpui_kit::assets::IconName::KeyRound)
                            .tooltip(tr("密钥：凭据表（口令只存密文，登记行只记引用）"))
                            .on_click(move |_, window, cx| {
                                crate::components::cred_manager::open_cred_manager(
                                    shared.clone(),
                                    window,
                                    cx,
                                );
                            })
                    })
                    .child({
                        // 「设置」：源 / 文件 / 云 / 秘密 四 tab 的登记行增删改查，真实窗口。
                        // 源层 / 文件层段头的「管理」也落到这里（带上是哪个 tab）。
                        let shared = self.shared.clone();
                        Button::new("data-objects-settings")
                            .ghost()
                            .small()
                            .icon(gpui_kit::assets::IconName::Settings)
                            .tooltip(tr("设置：源 / 文件 / 云 / 秘密 四张表"))
                            .on_click(move |_, window, cx| {
                                crate::components::registry_settings::open_registry_settings(
                                    shared.clone(),
                                    crate::components::add_source::RegTab::Sources,
                                    window,
                                    cx,
                                );
                            })
                    }),
            );

        // 三段 = 三个「草稿箱式」分组容器（2026-12-20 拍板，与 `scratchpad_view::chrome` 同一模型）：
        // 头行常驻；**展开的那段吃 `flex_1`**（多段展开按比例均分高度）并自己滚动；
        // **收起的那段 `flex_none` 沉底**；三段全收起时整体贴底，中间不留空洞。
        //
        // 上一版是单滚动区里平铺段头：收起一段，下面两段跟着往上挪，"段头会跑"是本轮实机反馈。
        let mut list = div()
            .v_flex()
            .flex_1()
            .min_h_0()
            .debug_selector(|| "data-objects-list".to_string())
            .id("data-objects-list");

        // 源段**永不沉底**（2026-12-21 拍板）：它钉在工具栏下面第一段，
        // 只有在"源段之后的段全都收起"时，才在源段**后面**放弹性占位，
        // 让表 / 文件 / 云一起沉到底部。上一版把占位放在所有段之前，
        // 源段跟着被推到底，收起态一屏里就剩几条线贴着下缘。
        let others_expanded = self
            .tree
            .iter()
            .any(|section| section.group != Group::Source && !self.collapsed.contains(&section.group));

        for section in &self.tree {
            let group = section.group;
            let collapsed = self.collapsed.contains(&group);
            let mut section_leaves: Vec<data_objects::Object> = Vec::new();
            section.collect_objects(&mut section_leaves);
            // 段头计数是「这段里有几个**行**」：源段 = 登记行 + 底座行（数叶子会把
            // 展开出来的 schema / 表也算进去——"源 7" 而实际只有一个源，实机反馈 2026-12-21）；
            // 表 / 文件段的行本体就是对象，叶子数才是用户心里那个数。
            let count = if group == Group::Source {
                section.children.len()
            } else {
                section_leaves.len()
            };

            let sec_entity = entity.clone();
            let mut header = tree::GroupHeader::new(
                SharedString::from(format!("data-objects-group-{}", group.title())),
                group.title(),
            )
            .debug_selector("data-objects-group-head")
            .expanded(!collapsed)
            .count(count, colors.muted_foreground)
            .hover_background(colors.list_hover)
            .on_click(move |_, _, cx| {
                sec_entity.update(cx, |tab, cx| tab.toggle_group(group, cx));
            });

            // 源层 / 文件层段头：hover 出「+」与「管理」（2026-12-21 拍板）。
            // `+` 开这一行登记表单（一行 = 一条登记）；「管理」跳设置窗口的对应 tab。
            if matches!(group, Group::Source | Group::File) {
                let add_shared = self.shared.clone();
                let add_leaf = match group {
                    Group::Source => "data-objects-group-add-source",
                    _ => "data-objects-group-add-file",
                };
                header = header.hover_action(
                    Button::new(add_leaf)
                        .ghost()
                        .xsmall()
                        .icon(gpui_kit::assets::IconName::Plus)
                        .tooltip(if group == Group::Source {
                            tr("新增一条源登记（一行 = 一条 ATTACH）")
                        } else {
                            tr("新增一条文件源登记（一个 src_<slug> schema）")
                        })
                        .on_click(move |_, window, cx| match group {
                            Group::Source => {
                                crate::components::add_source::source_form_window::open_source_form(
                                    add_shared.clone(),
                                    None,
                                    window,
                                    cx,
                                );
                            }
                            _ => {
                                crate::components::add_source::file_form_window::open_file_form_detached(
                                    add_shared.clone(),
                                    None,
                                    window,
                                    cx,
                                );
                            }
                        }),
                );
                let manage_shared = self.shared.clone();
                let tab = if group == Group::Source {
                    crate::components::add_source::RegTab::Sources
                } else {
                    crate::components::add_source::RegTab::Files
                };
                header = header.hover_action(
                    Button::new(if group == Group::Source {
                        "data-objects-group-manage-source"
                    } else {
                        "data-objects-group-manage-file"
                    })
                    .ghost()
                    .xsmall()
                    .icon(gpui_kit::assets::IconName::Settings2)
                    .tooltip(if group == Group::Source {
                        tr("管理：数据源设置 · 源")
                    } else {
                        tr("管理：数据源设置 · 文件")
                    })
                    .on_click(move |_, window, cx| {
                        crate::components::registry_settings::open_registry_settings(
                            manage_shared.clone(),
                            tab,
                            window,
                            cx,
                        );
                    }),
                );
            }

            // 表组 / 文件源组的常驻 `ⓘ`（用户裁决 2026-12-22）：这两段的表都在**内存库**
            // 里，而内存库在面板上不单独露面（表层看不到 schema），手写 SQL 时要靠这句
            // 提示才想得起来写全限定名。悬停常驻，不随通道变。
            if matches!(group, Group::Table | Group::File) {
                let (id, hint) = match group {
                    Group::Table => (
                        "data-objects-group-hint-table",
                        tr("结果集 / 载入的表都在内存库：写全限定名 memory.rds_tmp.<表>（复制 · 插入 · 拖拽已给全名）"),
                    ),
                    _ => (
                        "data-objects-group-hint-file",
                        tr("文件源的表在内存库的 src_<名> schema：写全限定名 memory.<schema>.<表>（复制 · 插入 · 拖拽已给全名）"),
                    ),
                };
                header = header.trailing(
                    Button::new(id)
                        .ghost()
                        .xsmall()
                        .icon(gpui_kit::assets::IconName::Info)
                        .tooltip(hint),
                );
            }

            let header = div()
                .flex_none()
                .pl_1p5()
                .bg(colors.group_box)
                .child(header);

            // 段内自己滚动：一段很长时不把另外两段挤出视野（用户已接受"三段各自滚动"）
            let mut body = div()
                .v_flex()
                .w_full()
                .min_h_0()
                .id(SharedString::from(format!(
                    "data-objects-section-{}",
                    group.title()
                )));
            if !collapsed {
                body = self.render_tree_nodes(&section.children, 1, body, &entity, cx, &query);
            }

            // 高度链照抄草稿箱分区（`scratchpad_view::chrome_header`）：
            // 容器 `flex_1`（收起 `flex_none`）→ `Collapsible` → content
            // `flex_1 min_h_0 overflow_y_scrollbar`。
            //
            // **垂直链每一环都必须显式 `.v_flex()`**：`div()` / `Collapsible` 的 base
            // 默认是**行**方向容器，里面的 `flex_1` 只长横向，纵向退化为内容高——
            // 段容器就"贴顶堆叠、收起不沉底"（2026-12-21 实机第二次打回）。
            // 无头布局测试 `tests/data_objects_sections.rs` 已把这条写成断言。
            let container = div()
                .v_flex()
                .w_full()
                .min_h_0()
                .when(!collapsed, |s| s.flex_1())
                .when(collapsed, |s| s.flex_none())
                // 每段一个唯一锚点：高度分配（谁吃满、谁沉底）是布局事实，
                // 只有能按段取值才测得出来（`tests/data_objects_sections.rs`）。
                .debug_selector({
                    let title = group.title();
                    move || format!("data-objects-section-box-{title}")
                })
                .child(header)
                .child(
                    div()
                        .v_flex()
                        .w_full()
                        .min_h_0()
                        .when(!collapsed, |s| s.flex_1())
                        .when(collapsed, |s| s.flex_none())
                        .debug_selector({
                            let title = group.title();
                            move || format!("data-objects-section-collapsible-{title}")
                        })
                        .child(
                            Collapsible::new().open(!collapsed).v_flex().w_full().min_h_0().when(
                                !collapsed,
                                |s| s.flex_1(),
                            ).when(collapsed, |s| s.flex_none()).content(
                                div()
                                    .w_full()
                                    .flex_1()
                                    .min_h_0()
                                    .debug_selector({
                                        let title = group.title();
                                        move || format!("data-objects-section-scroll-{title}")
                                    })
                                    .overflow_y_scrollbar()
                                    .child(body),
                            ),
                        ),
                );
            list = list.child(container);
            // 源段之后的段全收起、且源段自己也收起：在源段后面撑起弹性空隙，
            // 让其余段沉底（源段自己钉顶）。源段展开时它自己 `flex_1` 吃满，
            // 其余段自然被压到底，不需要这枚空隙。
            if group == Group::Source && collapsed && !others_expanded {
                list = list.child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .debug_selector(|| "data-objects-sink-spacer".to_string()),
                );
            }
        }

        // 空态按**行**判，不按叶子判：源没展开时叶子数是 0，但段里明明有一行
        // （2026-12-21 实机：四段贴在顶部、下面一大片空白——就是这个空态块挂在段后面
        // 把剩余高度全吃了）。`total` 只用来做状态栏的"几个对象"。
        let has_rows = self.tree.iter().any(|section| !section.children.is_empty());
        if !has_rows {
            list = list.child(
                Empty::new().header(
                    EmptyHeader::new()
                        .media(EmptyMedia::new())
                        .title(EmptyTitle::new().child(tr("还没有可用的数据对象")))
                        .description(EmptyDescription::new().child(
                            "先连一个数据源，或跑一次查询；产出与载入的表都会落在这里。",
                        )),
                ),
            );
        }

        // 外层不再滚动：滚动权已在各段 body 上（两层滚动会让滚轮"卡"在错误的那一层）。
        // 这里是垂直链的一环，必须 `.v_flex()`：裸 `div()` 是行容器，子级 `flex_1`
        // 纵向不生效（`list` 会塌成内容高，四段就全贴顶）。
        let list_frame = div()
            .v_flex()
            .w_full()
            .flex_1()
            .min_h_0()
            .debug_selector(|| "data-objects-list-frame".to_string())
            .child(list);
        // 状态栏（24px，与资产库面板同一档）：左边是状态口径，右边是「刷新」。
        //
        // 「几个对象 / 已选几个 / 占多少内存」是**状态**，不是工具栏内容：它挤在面板头部
        // 会占掉动作按钮的位置，也让每块面板的头部长得不一样。面板会变（连上/断开连接、
        // 临时表失效、资产改了版本），所以刷新钮跟状态放一起——状态旁边才是最想重取的地方。
        let status_bar = div()
            .flex_none()
            .h(rems(ui::ROW_HEIGHT))
            .h_flex()
            .items_center()
            .justify_between()
            .gap_2()
            // 与工具栏、chips、行同一条左缘（`px_3` = 12）：上一版这里单独是 8，
            // 同一面板里 4/8/12 三条线，横向扫一眼就是没对齐
            .px_3()
            .border_t(ui::HAIRLINE)
            .border_color(colors.border)
            .text_xs()
            .text_color(colors.muted_foreground)
            .debug_selector(|| "data-objects-status-bar".to_string())
            .child(
                // 窄面板里这行字允许被截（`min_w_0` + ellipsis）：宁可少几个数，
                // 也不能把刷新钮顶出去
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .text_ellipsis()
                    .debug_selector(|| "data-objects-status-text".to_string())
                    .child(status_text),
            )
            .child({
                let entity = entity.clone();
                Button::new("data-objects-refresh")
                    .ghost()
                    .xsmall()
                    .label(tr("刷新"))
                    .on_click(move |_, _, cx| {
                        entity.update(cx, |tab, cx| tab.refresh(cx));
                    })
            });

        // 面板根**零顶距**：工具栏紧贴 dock 标签条下缘（2026-11-25 反馈②）。
        // 此前这里 `.pt_2()`（8）——`inner_padding` 已覆写为 false，剩下的 8px 缝就是它。
        div()
            .v_flex()
            .size_full()
            .min_h_0()
            .child(toolbar)
            .child(list_frame)
            .when_some(self.note.clone(), |el, note| {
                el.child(
                    div()
                        .px_3()
                        .py_2()
                        .border_t_1()
                        .border_color(colors.border)
                        .text_xs()
                        .text_color(if note.is_error {
                            colors.danger
                        } else {
                            colors.muted_foreground
                        })
                        .child(note.text),
                )
            })
            .child(status_bar)
    }
}


/// 「在编辑器打开 / 洞察（看数据） / 作为 Mock 结构来源 / 导出… / 存到草稿…」。
///
/// 这五个动作只依赖**引用名**（`sql_ref`）：平铺行（结果集 / 文件 / 全局快照）与
/// `analytics` 节点下的表行是**同一批对象的不同位置**，动作不该有两套——写一次、
/// 两处都调；以后要加动作也只改这里。
///
/// `in_project_analytics`：只有项目分析库里的表能当 Mock 的结构来源
/// （临时结果集只活在内存，全局快照是另一个文件，都不在这条读列的路上）。
fn with_reference_actions(
    mut menu: PopupMenu,
    shared: &Shared,
    label: &str,
    reference: &str,
    in_project_analytics: bool,
) -> PopupMenu {
    use crate::components::file_actions::table_ref_name;
    let table = table_ref_name(reference);
    {
        let open = shared.clone();
        let open_ref = reference.to_string();
        menu = menu.item(
            PopupMenuItem::new(tr("在编辑器打开")).on_click(move |_, _, cx| {
                open.request_query(workbench_shell::model::QueryRequest {
                    conn_id: None,
                    sql: format!("SELECT * FROM {open_ref}"),
                    run: false,
                });
                open.notify_host(cx);
            }),
        );
    }
    // 洞察：看**数据**（取样 → 表探查），与结果集右键同一出口
    {
        let insight = shared.clone();
        let insight_table = table.clone();
        let insight_label = label.to_string();
        menu = menu.item(
            PopupMenuItem::new(tr("洞察（看数据）")).on_click(move |_, _, cx| {
                crate::components::result_set_actions::open_insight_table(
                    &insight,
                    &insight_table,
                    &insight_label,
                    cx,
                );
            }),
        );
    }
    // Mock：只出**结构**（铁律 E 组），不预览、不抽行
    if in_project_analytics {
        let mock = shared.clone();
        let mock_table = table;
        menu = menu.item(
            PopupMenuItem::new(tr("作为 Mock 结构来源")).on_click(move |_, _, cx| {
                crate::components::result_set_actions::open_mock_from_analytics(
                    &mock, &mock_table, cx,
                );
            }),
        );
    }
    // 导出 / 存草稿：同一张窗口，两个入口各带一档目的地
    {
        let export = shared.clone();
        let export_ref = reference.to_string();
        let export_label = label.to_string();
        menu = menu.item(PopupMenuItem::new("导出…").on_click(move |_, window, cx| {
            crate::components::export_dialog::open_export_dialog(
                export.clone(),
                export_label.clone(),
                export_ref.clone(),
                crate::components::export_dialog::ExportKind::Global,
                window,
                cx,
            );
        }));
    }
    {
        let draft = shared.clone();
        let draft_ref = reference.to_string();
        let draft_label = label.to_string();
        menu = menu.item(PopupMenuItem::new("存到草稿…").on_click(
            move |_, window, cx| {
                crate::components::export_dialog::open_export_dialog(
                    draft.clone(),
                    draft_label.clone(),
                    draft_ref.clone(),
                    crate::components::export_dialog::ExportKind::Scratchpad,
                    window,
                    cx,
                );
            },
        ));
    }
    menu
}


impl EventEmitter<BasePanelEvent> for DataObjectsTab {}

impl Focusable for DataObjectsTab {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for DataObjectsTab {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // 清单过期信号：render 只做**比对**（纯读一个计数），重取用 `defer_in` 排到帧后
        // （事件路径）。不能在这里直接 `refresh`：`collect` 有读盘与查库，渲染期做 I/O
        // 是 gpui-kit-dev 明令禁止的（`panels/editor.rs` 的连接详情卡就是登记的反例）。
        //
        // 先记下版本号再排刷新：这样「改了但这一帧没重取完」不会每帧重排一次。
        let epoch = self.shared.data_objects_epoch.get();
        if epoch != self.seen_epoch {
            self.seen_epoch = epoch;
            // 别的路径写了清单（加源、切项目）：缓存作废，这一帧就按新清单重建，
            // 不靠下一帧的 refresh 才跟上
            cx.defer_in(window, |tab, _window, cx| tab.refresh(cx));
        }
        self.render_body(window, cx)
    }
}

impl BasePanel for DataObjectsTab {
    fn panel_name(&self) -> &'static str {
        "data-objects"
    }

    fn closable(&self, _cx: &App) -> bool {
        // 右侧栏 tab 与中央标签一致（2026-11-24 用户验收）：悬停出 ✕、点击关掉这个 tab。
        true
    }

    fn set_active(&mut self, active: bool, _window: &mut Window, cx: &mut Context<Self>) {
        if active {
            let shared = self.shared.clone();
            shared.active_right.set(RightPanel::DataObjects);
            shared.notify_host(cx);
            // 切到本面板时重取一次：进入面板 = 用户要看「现在有什么」，
            // 停在构造时那份快照会给出过期结论（资产段尤其明显）。
            self.refresh(cx);
        }
    }
}

impl ComponentPanel for DataObjectsTab {
    fn tab_name(&self, _cx: &App) -> Option<SharedString> {
        // 与其它右 dock tab 一致：返回 None，用 title() 渲染图标 + 文字
        None
    }

    /// 【关闭前询问】右侧栏 tab 的 ✕：没有脏概念，撤登记后交还皮肤移除。
    fn request_close(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui_kit::component::dock::CloseRequest {
        self.shared.close_right_panel(RightPanel::DataObjects, cx);
        gpui_kit::component::dock::CloseRequest::Proceed
    }

    fn title(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .h_flex()
            .items_center()
            .gap_2()
            .child(RightPanel::DataObjects.icon())
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .child(RightPanel::DataObjects.label()),
            )
    }

    fn zoom_control(&self, _cx: &App) -> Option<PanelControl> {
        Some(PanelControl::Menu)
    }

    fn inner_padding(&self, _cx: &App) -> bool {
        false
    }

    fn toolbar_buttons(
        &mut self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Vec<Button>> {
        // 模块内部已有工具栏（`render_body` 的第一行：搜索框 + 加源 + 口径提示），
        // Dock 标题栏只做容器管理——与资产库 / 数据库导航面板同一口径。
        // 「加源」是面板唯一往外接数据的入口：四步向导（铁律 B 组第 5 / 6 条，
        // 规格 `add-source-spec.md`），这里只开向导，不在这里挂载 / 建 schema。
        None
    }

    fn dropdown_menu(
        &mut self,
        menu: PopupMenu,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> PopupMenu {
        menu
    }
}

