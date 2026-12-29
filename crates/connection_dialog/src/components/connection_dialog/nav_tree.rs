//! 编辑态左树导航（gpui-kit `list::List` + 委托）。
//!
//! 为什么用 `List` 而不是 `sidebar::Sidebar`（刀 1 的选型复核，2026-12-07）：
//! 1. `Sidebar` 的子项没有方向键处理（`vendor/gpui-component/src/sidebar/menu.rs` 全文无
//!    `on_action`），而用户明确要求键盘能走这条导航；`List` 自带 ↑↓ 选中、Enter 确认、
//!    Esc 取消（`list.rs::init` 绑定的 `List` key context），拿到就是免费的键盘可达性。
//! 2. `Sidebar` 的取色写死在 `sidebar` / `sidebar_accent` / `sidebar_border` 上，而本仓
//!    `gpui-kit-dev` 的对话框口径是「用 `list` / `list_hover` / `list_active`，不要拿
//!    `sidebar_accent`」——`ListItem` 的选中态正是 `list_active`（`list_item.rs`）。
//! 3. 形状也对：七行以内、不需要折叠动画，`Sidebar` 的图标折叠 / offcanvas 能力用不上。
//!
//! 行与节点的对应关系全部来自 `pages/mod.rs`（`nav_nodes` / `nav_label` / `network_nav_subtitle`），
//! 本文件只管画与转发。刀 3 起子节点（网络通道 / 驱动属性 / 会话初始化）内容缩进一级，
//! 且「网络通道」行右侧报启用跳数（`3 跳` / `直连` / `断链`）。

use super::*;
use gpui_kit::component::IndexPath;
use gpui_kit::component::list::{ListDelegate, ListItem, ListState};
use shared::i18n::tr;

/// 节点图标（`DriverProps` 沿用「高级」页的齿轮，拆页后再换）。
///
/// 名字只从组件的 `IconName` 子集里取（`gpui-kit-assets/default-icons.txt`，106 个）：
/// 全量 Lucide 里虽有 `Link`，但组件枚举没有该变体——写不存在的名字会直接编译失败。
fn node_icon(node: EditorNode) -> IconName {
    match node {
        EditorNode::Connection => IconName::Settings2,
        EditorNode::Network => IconName::Network,
        _ => IconName::Settings,
    }
}

/// 左树委托：行 = `nav_nodes(is_file_db)` 的顺序。
pub struct NavTreeDelegate<H: 'static> {
    /// 对话框状态：选中即写 `active_node`（页签壳下的 `active_tab` 不再参与）。
    dialog: Rc<ConnectionDialogState<H>>,
    /// 面板实体（对话框层挂在宿主 render 上，改完要通知它重绘）。
    entity: Entity<H>,
    shared: Rc<dyn ConnectionDialogHost>,
}

impl<H: 'static> NavTreeDelegate<H> {
    pub(crate) fn new(
        dialog: Rc<ConnectionDialogState<H>>,
        entity: Entity<H>,
        shared: Rc<dyn ConnectionDialogHost>,
    ) -> Self {
        Self {
            dialog,
            entity,
            shared,
        }
    }

    /// 是否是文件型库（决定有没有「网络通道」这一行）。
    ///
    /// 不在构造时快照：编辑态里用户改驱动时行集合要跟着变，读对话框里的每帧标记最省事。
    fn is_file_db(&self) -> bool {
        self.dialog.nav_is_file_db.get()
    }

    /// 行号 → 节点（越界给 None：类型切换后 `List` 可能带着旧行号请求一次）。
    fn node_at(&self, ix: IndexPath) -> Option<EditorNode> {
        nav_nodes(self.is_file_db()).get(ix.row).copied()
    }

    /// 行右侧的副标题（只有「有量可报」的节点才有）。
    ///
    /// 「网络通道」读的是 `state.network_rows` 这份**解析缓存**（与网络页同一来源），
    /// 左树不自己再解析一遍 `network_refs` 的 JSON。
    fn subtitle(&self, node: EditorNode, cx: &App) -> Option<String> {
        match node {
            EditorNode::Network => {
                let rows = self.dialog.network_rows.borrow();
                let (hops, _tls, broken) = net_rows_chain(&rows);
                Some(network_nav_subtitle(hops.len(), broken.is_some()))
            }
            // 驱动属性：数已填的键（`props` 就是该页读写的那份内存表，不另算一遍）。
            EditorNode::DriverProps => {
                let rows = self.dialog.props.borrow();
                Some(driver_props_nav_subtitle(rows.as_slice()))
            }
            // 会话初始化：只在设了默认 schema 时报它（保活留空是常态，报出来只会是噪音）。
            // 刀 13：没设 schema 但设了查询前 SQL 时报「查询前 SQL」——这一项不设是常态，
            // 设了就是个值得一眼看见的事实（它会在每条语句前跑）。
            EditorNode::SessionInit => {
                let schema = self
                    .dialog
                    .session_schema
                    .read(cx)
                    .value()
                    .trim()
                    .to_string();
                if !schema.is_empty() {
                    Some(schema)
                } else if !self
                    .dialog
                    .session_pre_query
                    .read(cx)
                    .value()
                    .trim()
                    .is_empty()
                {
                    Some(tr("查询前 SQL").to_string())
                } else {
                    None
                }
            }
            // 元数据（刀 7）：唯一的开项是「显示系统对象」，默认关（= 树里不含系统命名空间）。
            // 只在**开**的时候报——默认态人人都一样，写出来只是噪音。
            EditorNode::Metadata => {
                if self.dialog.show_system_objects.get() {
                    Some("含系统对象".to_string())
                } else {
                    None
                }
            }
            // 错误和超时（刀 8）：只在**覆盖**了建连超时时报值。继承全局是默认态，
            // 人人都一样，写出来只是噪音（与「元数据」只报开项同一口径）。
            EditorNode::Errors => {
                let ms = self
                    .dialog
                    .error_connect_ms
                    .read(cx)
                    .value()
                    .trim()
                    .to_string();
                if ms.is_empty() {
                    None
                } else {
                    Some(format!("{ms} ms"))
                }
            }
            _ => None,
        }
    }
}

impl<H: 'static> ListDelegate for NavTreeDelegate<H> {
    type Item = ListItem;

    fn sections_count(&self, _: &App) -> usize {
        1
    }

    fn items_count(&self, section: usize, _: &App) -> usize {
        if section == 0 {
            nav_nodes(self.is_file_db()).len()
        } else {
            0
        }
    }

    fn render_item(
        &mut self,
        ix: IndexPath,
        _: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) -> Option<ListItem> {
        let node = self.node_at(ix)?;
        let label = tr(nav_label(node));
        let subtitle = self.subtitle(node, cx);
        let theme = cx.theme();
        // 子节点内容缩进一级（选中/悬停底色仍占满整行，与 VSCode 设置树一致：
        // 是内容在层级里下沉，不是整行缩窄）。
        let indent = if node.is_subnode() {
            rems(2.0)
        } else {
            rems(0.0)
        };
        let mut row = div()
            .h_flex()
            .items_center()
            .gap_2()
            .pl(indent)
            .child(
                Icon::new(node_icon(node))
                    .size(rems(crate::ui::ICON_SIZE_SM))
                    .text_color(theme.colors.muted_foreground),
            )
            .child(div().flex_1().min_w_0().overflow_hidden().child(label));
        // 缺口标记（刀 9a）：保存/测试被拦过一次后，缺内容的节点上打 `!`。
        //
        // 只在 `blocked_hint` 之后出现：用户还在正常填写时不打扰（否则一进编辑态就满树红点，
        // 那时「没填」和「填错了」在他眼里没有区别）。
        if self.dialog.blocked_hint.get()
            && has_missing_at(self.dialog.missing_nodes.borrow().as_slice(), node)
        {
            row = row.child(
                div()
                    .flex_shrink_0()
                    .text_xs()
                    .text_color(theme.colors.danger)
                    .child("!"),
            );
        }
        if let Some(sub) = subtitle {
            row = row.child(
                div()
                    .flex_shrink_0()
                    .text_xs()
                    .text_color(theme.colors.muted_foreground)
                    .child(sub),
            );
        }
        Some(
            // ElementId 用业务键（节点），不用行号：类型切换后行号会挪位。
            ListItem::new(ElementId::Name(SharedString::from(format!(
                "conn-nav-{}",
                nav_key(node)
            ))))
            .h(rems(crate::ui::DIALOG_ROW_HEIGHT))
            .px_2()
            .rounded(theme.radius)
            // 行高与其它列表一致；字号跟随主题（`text_sm` = 主题的 14px 档）。
            .text_sm()
            .accessibility_label(label)
            .child(row),
        )
    }

    /// 选中即切页（VSCode 设置树口径）：点击与 ↑↓ 都先到这里，不必再按一次 Enter。
    fn set_selected_index(
        &mut self,
        ix: Option<IndexPath>,
        _: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) {
        let Some(node) = ix.and_then(|ix| self.node_at(ix)) else {
            return;
        };
        if self.dialog.active_node.get() == node {
            return;
        }
        self.dialog.active_node.set(node);
        self.entity.update(cx, |_, cx| cx.notify());
        self.shared.dialog_redraw(cx);
        cx.notify();
    }

    /// Enter：选中那一步已经切过页，这里无事可做（保留空实现是为了语义完整）。
    fn confirm(&mut self, _: bool, _: &mut Window, _: &mut Context<ListState<Self>>) {}
}
