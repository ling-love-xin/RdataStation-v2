// 责任: 工具栏布局的纯数据模型——「槽 → 节点（独立项 / 组）→ 组内项」三层序列、可见性、折叠、
// 节点与项的移动、换区、组的切分与合并，以及落盘用的稳定编码串（`encode` / `decode`）。
// 本模块只回答"这块布局现在长什么样、改成什么样子"：不依赖图标与主题（那是 ui 的事），
// 不碰渲染与点击，也不读存储。
//
// 不拆理由: 移动（节点 / 项 / 换区 / 切分 / 合并）与编解码互为约束——编码必须与解码严格互逆、
// 移动必须保持组 id 稳定、切分必须让新组 id 唯一；拆成两个文件会让"什么算合法布局"有两套校验。
// 文件规模由行为合同撑起（每个改动方法都配一条反向用例）。
//
// 三层结构（2026-12-09 改版，取代「Slot = Item | Separator」旧模型）：
// - 槽（`Side::Primary` / `Side::Secondary`）承载**节点**序列；
// - 节点 = 独立项 或 组，两者平级，一起排左右顺序；
// - 组内只有项的序列，没有槽——一个组渲染成一个 `DropdownButton`，跨区就没法画。
//
// **竖线不是对象**：组与组之间由渲染层自动画分隔线。这里没有 `Separator` 类型，
// 也就没有"插入 / 移动 / 删除分隔符"这些动作。旧模型的 `Separator` 同时兼任竖线、
// 组边界、折叠锚点三职责，组要变成 `DropdownButton`（必须有独立身份）之后撑不住：
// 第一项可以被移走、可以被隐藏，拿它当折叠键会漂。
//
// 组 id 是内存期稳定键（移动、换区都不改 id，折叠状态挂在组上而不是"组内第一项"上）；
// **id 不进编码串**——解码时按出现顺序重编，避免重排后 id 与字符串里的位置不一致。
//
// 编码串（人可读、可手改，不依赖 serde）：
// `v2:主槽;副槽`，槽内节点用 `|` 连接；组写 `{a,b}`（折叠写 `!{a,b}`），裸名是独立项；
// 隐藏项写 `~name`。副槽为空时不写第二段。
// 旧串（无 `v2:` 前缀）按旧三段 `主槽;折叠组头;副槽` 解析，槽内每个 `|` 切点正好切出一个组，
// 因此迁移是无损的：老用户"用竖线分出来的段"正式变成组，顺序与可见性一条不丢。

use std::fmt::Debug;

/// 一个工具栏项目录项：业务键 + 稳定编码名 + 默认态 + 出厂分组。
///
/// 目录（[`Self::ALL`]）是唯一真相：布局只负责"排布与可见性"，面板里能排能藏的就是目录里的项。
pub trait ToolbarItem: Copy + PartialEq + Eq + Debug + 'static {
    /// 目录（渲染与断言共用一份；顺序与布局无关，布局顺序看 [`Layout`]）
    ///
    /// 顺序只影响两处：`decode` 给旧布局补缺项时的追加顺序，以及「目录完整性」用例的遍历序。
    fn all() -> &'static [Self];

    /// 编码串里的稳定名字（`decode` 按同一规则反查，改名字等于改协议）
    fn code(self) -> &'static str;

    /// 从编码串里的名字反查（未知名字 → `None`）
    fn from_code(name: &str) -> Option<Self>;

    /// 面板里的显示名（与工具栏按钮文案一致）
    fn label(self) -> &'static str;

    /// 默认可见性
    fn visible_by_default(self) -> bool;

    /// 是否**不可隐藏**（面板里开关置灰）
    fn fixed_visible(self) -> bool;

    /// 是否需要在工具栏上占**自己的格子**
    ///
    /// 进 ▾ 菜单的项只会派发命令，承载不了弹层 / 输入这类控件（如「插入模板」）。
    /// 出厂分组里含这类项的组默认平铺（[`GroupRender::Flat`]），否则入口会被塞进菜单里点不开。
    fn needs_own_slot(self) -> bool {
        false
    }

    /// 出厂分组（组 × 成员）：默认布局按它生成；组与组之间由渲染层自动画竖线。
    ///
    /// 声明式而不是在 `default_layout` 里写死序列——各面板只描述"分几组、每组有谁"，
    /// 生成与解码补缺共用同一份声明。
    fn default_groups() -> &'static [&'static [Self]];
}

/// 组在工具栏上的**绘制方式**（面板里三态可切，v3 编码串里带）
///
/// 这是"这一组怎么画"的唯一权威：渲染层不再按"成员几件"或"首项是不是控件"猜形态
/// （旧实现那两条隐式规则，正是模板入口被塞进 ▾ 菜单、点开开不出弹层的根因）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GroupRender {
    /// 左半首项 + 右半 ▾ 装其余（默认；只剩 1 件时等价单按钮）
    #[default]
    Split,
    /// 每件各占一格，全部平铺
    Flat,
    /// 只画首项，其余不显示
    HeadOnly,
}

impl GroupRender {
    /// 面板里的显示名
    pub fn label(self) -> &'static str {
        match self {
            Self::Split => "下拉组",
            Self::Flat => "平铺组",
            Self::HeadOnly => "只显首项",
        }
    }

    /// 编码串里的开 / 闭标记（组体外面那一对）
    fn wire(self) -> (&'static str, &'static str) {
        match self {
            Self::Split => ("{", "}"),
            Self::Flat => ("[", "]"),
            Self::HeadOnly => ("!{", "}"),
        }
    }
}

/// 组标识：布局内唯一、内存期稳定（移动与换区都不改它），v3 编码串仍不写它
pub type GroupId = u32;

/// 组内的一项：目录项 + 可见性
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Item<I> {
    pub id: I,
    pub visible: bool,
}

/// 一个组：工具栏上的一个视觉单元（形态由 [`Group::render`] 决定）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group<I> {
    pub id: GroupId,
    /// 组内全部项（含隐藏，按布局顺序）
    pub items: Vec<Item<I>>,
    /// 面板里是否把成员行收起来（**只管面板**：工具栏形态看 [`Self::render`]）
    pub collapsed: bool,
    /// 工具栏上怎么画：下拉组 / 平铺 / 只显首项
    pub render: GroupRender,
}

impl<I: ToolbarItem> Group<I> {
    /// 组内**可见**的项（工具栏渲染与下拉菜单都按它来）
    pub fn visible_items(&self) -> Vec<I> {
        self.items
            .iter()
            .filter(|item| item.visible)
            .map(|item| item.id)
            .collect()
    }

    /// 组内第一个可见项（`DropdownButton` 左半显示它；全隐藏 → `None`，整组不渲染）
    pub fn first_visible(&self) -> Option<I> {
        self.items
            .iter()
            .find(|item| item.visible)
            .map(|item| item.id)
    }

    /// 组内可见项数量（1 = 退化成普通按钮，0 = 整组不渲染）
    pub fn visible_count(&self) -> usize {
        self.items.iter().filter(|item| item.visible).count()
    }

    /// 某项在组内的下标
    pub fn index_of(&self, id: I) -> Option<usize> {
        self.items.iter().position(|item| item.id == id)
    }

    /// 组里是否有"必须自己占格"的项（弹层入口这类控件）
    ///
    /// 判据只看成员，不看可见性：形态不随某一项临时隐藏而抖动，恢复显示时也不会突然非法。
    pub fn holds_own_slot(&self) -> bool {
        self.items.iter().any(|item| item.id.needs_own_slot())
    }
}

/// 槽里的一个节点：独立项 或 组（两者平级，一起排左右顺序）
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Node<I> {
    Item(Item<I>),
    Group(Group<I>),
}

impl<I: ToolbarItem> Node<I> {
    /// 节点的稳定引用（移动 / 换区的入参）
    pub fn node_ref(&self) -> NodeRef<I> {
        match self {
            Node::Item(item) => NodeRef::Item(item.id),
            Node::Group(group) => NodeRef::Group(group.id),
        }
    }

    /// 本节点当前可见的项数（独立项 = 0 或 1；组 = 组内可见数）
    pub fn visible_count(&self) -> usize {
        match self {
            Node::Item(item) => usize::from(item.visible),
            Node::Group(group) => group.visible_count(),
        }
    }
}

/// 布局的两条序列（工具栏左区 / 右区）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    /// 主槽：工具栏主体（左对齐区）
    Primary,
    /// 副槽：右对齐区（编辑器恒空）
    Secondary,
}

impl Side {
    /// 另一侧的槽（换区动作用）
    pub fn other(self) -> Side {
        match self {
            Side::Primary => Side::Secondary,
            Side::Secondary => Side::Primary,
        }
    }
}

/// 序列内的一步（面板文案：往前 / 往后）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Prev,
    Next,
}

/// 序列的一端（面板文案：移到最前 / 移到最后）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    First,
    Last,
}

/// 移动与换区的对象引用：独立项 或 组
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeRef<I> {
    Item(I),
    Group(GroupId),
}

/// 工具栏布局（权威状态；渲染是纯读路径，改动走事件路径）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout<I: ToolbarItem> {
    /// 主槽节点序列（左对齐区）
    primary: Vec<Node<I>>,
    /// 副槽节点序列（右对齐区；为空 = 没有右区）
    secondary: Vec<Node<I>>,
}

impl<I: ToolbarItem> Default for Layout<I> {
    fn default() -> Self {
        Self::default_layout()
    }
}

impl<I: ToolbarItem> Layout<I> {
    /// 出厂布局：按 [`ToolbarItem::default_groups`] 生成，每组一个节点
    pub fn default_layout() -> Self {
        let groups = I::default_groups();
        let primary = groups
            .iter()
            .enumerate()
            .filter(|(_, members)| !members.is_empty())
            .map(|(index, members)| {
                Node::Group(Group {
                    id: index as GroupId,
                    items: members
                        .iter()
                        .map(|id| Item {
                            id: *id,
                            visible: id.visible_by_default(),
                        })
                        .collect(),
                    collapsed: false,
                    // 组里有"必须占自己格子"的项（如模板选择器）就整组平铺：进 ▾ 只派发命令，
                    // 弹层入口在菜单里点不开（旧实现的 `head_is_picker` 特判就是为这个补的洞）
                    render: default_render(members),
                })
            })
            .collect();
        Self {
            primary,
            secondary: Vec::new(),
        }
    }

    /// 某槽的节点序列（渲染与面板都按它遍历）
    pub fn nodes(&self, side: Side) -> &[Node<I>] {
        match side {
            Side::Primary => &self.primary,
            Side::Secondary => &self.secondary,
        }
    }

    fn nodes_mut(&mut self, side: Side) -> &mut Vec<Node<I>> {
        match side {
            Side::Primary => &mut self.primary,
            Side::Secondary => &mut self.secondary,
        }
    }

    /// 某槽的组（按序列顺序，跳过独立项）
    pub fn groups(&self, side: Side) -> Vec<&Group<I>> {
        self.nodes(side)
            .iter()
            .filter_map(|node| match node {
                Node::Group(group) => Some(group),
                Node::Item(_) => None,
            })
            .collect()
    }

    /// 组总数（两槽合计）
    pub fn group_count(&self) -> usize {
        self.primary
            .iter()
            .chain(self.secondary.iter())
            .filter(|node| matches!(node, Node::Group(_)))
            .count()
    }

    /// 按 id 取组
    pub fn group_by_id(&self, group: GroupId) -> Option<&Group<I>> {
        self.primary
            .iter()
            .chain(self.secondary.iter())
            .find_map(|node| match node {
                Node::Group(found) if found.id == group => Some(found),
                _ => None,
            })
    }

    fn group_mut(&mut self, group: GroupId) -> Option<&mut Group<I>> {
        let (side, pos) = self.find_group(group)?;
        match &mut self.nodes_mut(side)[pos] {
            Node::Group(found) => Some(found),
            Node::Item(_) => None,
        }
    }

    /// 组在哪一槽、槽内第几个节点
    pub fn find_group(&self, group: GroupId) -> Option<(Side, usize)> {
        for side in [Side::Primary, Side::Secondary] {
            if let Some(pos) = self.nodes(side).iter().position(|node| match node {
                Node::Group(found) => found.id == group,
                Node::Item(_) => false,
            }) {
                return Some((side, pos));
            }
        }
        None
    }

    /// 某项所在的组与组内下标（独立项 → `None`）
    pub fn group_of_item(&self, id: I) -> Option<(GroupId, usize)> {
        for side in [Side::Primary, Side::Secondary] {
            for node in self.nodes(side) {
                if let Node::Group(group) = node
                    && let Some(index) = group.index_of(id)
                {
                    return Some((group.id, index));
                }
            }
        }
        None
    }

    /// 某项对应的节点（组内项 → 它所在的组；独立项 → 自己）
    pub fn node_of_item(&self, id: I) -> Option<NodeRef<I>> {
        if let Some((group, _)) = self.group_of_item(id) {
            return Some(NodeRef::Group(group));
        }
        for side in [Side::Primary, Side::Secondary] {
            for node in self.nodes(side) {
                if let Node::Item(item) = node
                    && item.id == id
                {
                    return Some(NodeRef::Item(id));
                }
            }
        }
        None
    }

    /// 某项当前在哪一槽（不在布局里 → `None`）
    pub fn side_of(&self, id: I) -> Option<Side> {
        for side in [Side::Primary, Side::Secondary] {
            let found = self.nodes(side).iter().any(|node| match node {
                Node::Item(item) => item.id == id,
                Node::Group(group) => group.items.iter().any(|item| item.id == id),
            });
            if found {
                return Some(side);
            }
        }
        None
    }

    /// 某项当前是否可见（隐藏项不渲染，但仍在原来的组里、可在面板重开）
    ///
    /// 不在布局里的项按"可见"处理：目录是唯一真相，布局只是排布。
    pub fn is_visible(&self, id: I) -> bool {
        for side in [Side::Primary, Side::Secondary] {
            for node in self.nodes(side) {
                match node {
                    Node::Item(item) if item.id == id => return item.visible,
                    Node::Group(group) => {
                        for item in &group.items {
                            if item.id == id {
                                return item.visible;
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        true
    }

    /// 设置某项可见性；返回是否真的变了（`false` = 该项不可隐藏 / 本就不在该状态）
    pub fn set_visible(&mut self, id: I, on: bool) -> bool {
        if id.fixed_visible() && !on {
            return false;
        }
        for side in [Side::Primary, Side::Secondary] {
            for node in self.nodes_mut(side) {
                match node {
                    Node::Item(item) if item.id == id => {
                        if item.visible == on {
                            return false;
                        }
                        item.visible = on;
                        return true;
                    }
                    Node::Group(group) => {
                        for item in &mut group.items {
                            if item.id == id {
                                if item.visible == on {
                                    return false;
                                }
                                item.visible = on;
                                return true;
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        false
    }

    /// 某组当前是否折叠
    pub fn is_collapsed(&self, group: GroupId) -> bool {
        self.group_by_id(group)
            .map(|found| found.collapsed)
            .unwrap_or(false)
    }

    /// 切换折叠；返回折叠后的状态（组不存在 → `None`）
    pub fn toggle_collapsed(&mut self, group: GroupId) -> Option<bool> {
        let found = self.group_mut(group)?;
        found.collapsed = !found.collapsed;
        Some(found.collapsed)
    }

    /// 改某组的绘制方式（下拉组 / 平铺 / 只显首项）；返回是否真的变了
    ///
    /// 与 `collapsed` 正交：收拢只动面板成员行，这里只动工具栏形态。
    /// **含必须自己占格的项的组拒绝 `Split`**：▾ 菜单项只能派发一次命令，
    /// 装不下模板选择器这类控件，切过去就等于把入口变成点不开的死项。
    pub fn set_group_render(&mut self, group: GroupId, render: GroupRender) -> bool {
        match self.group_mut(group) {
            Some(found)
                if found.render != render
                    && !(render == GroupRender::Split && found.holds_own_slot()) =>
            {
                found.render = render;
                true
            }
            _ => false,
        }
    }

    /// 把"下拉组装不下的组"纠正为平铺
    ///
    /// 不变量：含 [`ToolbarItem::needs_own_slot`] 项的组不能是 `Split`。切组 / 合并 / 补缺项
    /// 这三条路径都会在事后造出这种组合（例：Split 组吞并了含模板的组），所以每次结构改完
    /// 都过一遍；`set_group_render` 已在前门挡掉手动设置。
    fn normalize_render(&mut self) {
        for nodes in [&mut self.primary, &mut self.secondary] {
            for node in nodes.iter_mut() {
                if let Node::Group(group) = node
                    && group.render == GroupRender::Split
                    && group.holds_own_slot()
                {
                    group.render = GroupRender::Flat;
                }
            }
        }
    }

    /// 组内移动一项（一格）；返回是否真的移动了
    pub fn move_item(&mut self, group: GroupId, id: I, step: Step) -> bool {
        let Some(found) = self.group_mut(group) else {
            return false;
        };
        let Some(pos) = found.index_of(id) else {
            return false;
        };
        let target = match step {
            Step::Prev if pos > 0 => pos - 1,
            Step::Next if pos + 1 < found.items.len() => pos + 1,
            _ => return false,
        };
        found.items.swap(pos, target);
        true
    }

    /// 组内把一项移到序列一端
    pub fn move_item_to(&mut self, group: GroupId, id: I, edge: Edge) -> bool {
        let Some(found) = self.group_mut(group) else {
            return false;
        };
        let Some(pos) = found.index_of(id) else {
            return false;
        };
        let target = match edge {
            Edge::First => 0,
            Edge::Last => found.items.len() - 1,
        };
        if pos == target {
            return false;
        }
        let item = found.items.remove(pos);
        found.items.insert(target, item);
        true
    }

    /// 节点在某槽里的下标（独立项必须在顶层序列里，组内项不算）
    fn node_index(&self, node: NodeRef<I>) -> Option<(Side, usize)> {
        for side in [Side::Primary, Side::Secondary] {
            let pos = self
                .nodes(side)
                .iter()
                .position(|current| match (current, node) {
                    (Node::Item(item), NodeRef::Item(id)) => item.id == id,
                    (Node::Group(group), NodeRef::Group(group_id)) => group.id == group_id,
                    _ => false,
                });
            if let Some(pos) = pos {
                return Some((side, pos));
            }
        }
        None
    }

    /// 顶层移动一个节点（一格）：整组连同内部项与顺序一起走
    pub fn move_node(&mut self, node: NodeRef<I>, step: Step) -> bool {
        let Some((side, pos)) = self.node_index(node) else {
            return false;
        };
        let nodes = self.nodes_mut(side);
        let target = match step {
            Step::Prev if pos > 0 => pos - 1,
            Step::Next if pos + 1 < nodes.len() => pos + 1,
            _ => return false,
        };
        nodes.swap(pos, target);
        true
    }

    /// 顶层把一个节点移到序列一端
    pub fn move_node_to(&mut self, node: NodeRef<I>, edge: Edge) -> bool {
        let Some((side, pos)) = self.node_index(node) else {
            return false;
        };
        let nodes = self.nodes_mut(side);
        let target = match edge {
            Edge::First => 0,
            Edge::Last => nodes.len() - 1,
        };
        if pos == target {
            return false;
        }
        let moved = nodes.remove(pos);
        nodes.insert(target, moved);
        true
    }

    /// 换区：把节点整体搬到另一槽末尾（组 id 与内部顺序都不变）
    pub fn flip_side(&mut self, node: NodeRef<I>) -> bool {
        let Some((side, pos)) = self.node_index(node) else {
            return false;
        };
        let moved = self.nodes_mut(side).remove(pos);
        self.nodes_mut(side.other()).push(moved);
        true
    }

    /// 在某项之后另起一组：把该项后面的成员整段切给新组，新组紧跟原组
    ///
    /// 返回新组 id；`false` 情形（该项是组内最后一项 / 组或项不存在）回 `None`。
    pub fn split_group_after(&mut self, group: GroupId, id: I) -> Option<GroupId> {
        let (side, pos) = self.find_group(group)?;
        let new_id = self.next_group_id();
        let nodes = self.nodes_mut(side);
        let Node::Group(found) = &mut nodes[pos] else {
            return None;
        };
        let index = found.index_of(id)?;
        if index + 1 >= found.items.len() {
            return None;
        }
        let tail = found.items.split_off(index + 1);
        // 切出来的尾巴若含"必须占自己格子"的项，新组直接平铺，别让入口落进 ▾
        let render = if tail.iter().any(|item| item.id.needs_own_slot()) {
            GroupRender::Flat
        } else {
            GroupRender::Split
        };
        nodes.insert(
            pos + 1,
            Node::Group(Group {
                id: new_id,
                items: tail,
                collapsed: false,
                render,
            }),
        );
        self.normalize_render();
        Some(new_id)
    }

    /// 与下一个节点合并：下一节点是组就整段并入，是独立项就并成组内末项
    pub fn merge_with_next(&mut self, group: GroupId) -> bool {
        let Some((side, pos)) = self.find_group(group) else {
            return false;
        };
        let nodes = self.nodes_mut(side);
        if pos + 1 >= nodes.len() {
            return false;
        }
        let next = nodes.remove(pos + 1);
        let extra: Vec<Item<I>> = match next {
            Node::Group(found) => found.items,
            Node::Item(item) => vec![item],
        };
        let merged = match &mut nodes[pos] {
            Node::Group(found) => {
                found.items.extend(extra);
                true
            }
            Node::Item(_) => false,
        };
        if merged {
            // 合并可能把"必须占自己格子"的项吞进一个下拉组：合并完立刻纠正形态
            self.normalize_render();
        }
        merged
    }

    /// 重置为出厂布局：清折叠、可见性回默认、清副槽
    pub fn reset(&mut self) {
        *self = Self::default_layout();
    }

    /// 布局里当前最大的组 id + 1（新组用）
    fn next_group_id(&self) -> GroupId {
        self.primary
            .iter()
            .chain(self.secondary.iter())
            .filter_map(|node| match node {
                Node::Group(group) => Some(group.id),
                Node::Item(_) => None,
            })
            .max()
            .map(|max| max + 1)
            .unwrap_or(0)
    }

    /// 补缺项：目录扩过项之后的老编码串，缺的那些按目录顺序追加到主槽最后一个组
    /// （主槽没有组就新建一个），可见性取 `visible_by_default`。
    ///
    /// 这样升级只让新按钮出现在末尾，用户原先排过的顺序 / 可见性 / 分组一条都不丢。
    fn fill_missing(&mut self, seen: &mut Vec<I>) {
        let missing: Vec<I> = I::all()
            .iter()
            .copied()
            .filter(|id| !seen.contains(id))
            .collect();
        if missing.is_empty() {
            return;
        }
        for id in &missing {
            seen.push(*id);
        }
        let items: Vec<Item<I>> = missing
            .iter()
            .map(|id| Item {
                id: *id,
                visible: id.visible_by_default(),
            })
            .collect();
        let last_group = self
            .primary
            .iter()
            .rposition(|node| matches!(node, Node::Group(_)));
        match last_group {
            Some(pos) => {
                if let Node::Group(group) = &mut self.primary[pos] {
                    group.items.extend(items);
                }
            }
            None => {
                let id = self.next_group_id();
                let render = default_render(&missing);
                self.primary.push(Node::Group(Group {
                    id,
                    items,
                    collapsed: false,
                    render,
                }));
            }
        }
    }

    /// 编码为稳定字符串（设置持久化用）
    ///
    /// 格式 `v3:主槽;副槽`：槽内节点用 `|` 连接；组按绘制方式写 ——
    /// `{a,b}`（下拉组）/ `[a,b]`（平铺）/ `!{a,b}`（只显首项），面板收拢写 `^{a,b}`；
    /// 裸名是独立项，隐藏项写 `~name`；副槽为空**不写第二段**。
    /// `v2:` 与无前缀的旧串仍能读（[`Self::decode`] 按前缀分派），旧 `!{}` 读作"面板收拢"。
    pub fn encode(&self) -> String {
        let primary = encode_nodes(&self.primary);
        let secondary = encode_nodes(&self.secondary);
        if secondary.is_empty() {
            format!("v3:{primary}")
        } else {
            format!("v3:{primary};{secondary}")
        }
    }

    /// 从 [`Self::encode`] 的字符串解码；未知名字 / 重复项 / 全空一律回 `None`（调用方保持默认）
    ///
    /// 兼容旧串：`v2:`（组写 `{a,b}` / `!{a,b}`，后者读作面板收拢）与无前缀的 v1
    /// （`主槽;折叠组头;副槽`，槽内每个 `|` 切点切出一个组）。旧会话没这列 → 调用方传 `None`。
    pub fn decode(code: &str) -> Option<Self> {
        if let Some(rest) = code.strip_prefix("v3:") {
            Self::decode_wire(rest, Wire::V3)
        } else if let Some(rest) = code.strip_prefix("v2:") {
            Self::decode_wire(rest, Wire::V2)
        } else {
            Self::decode_v1(code)
        }
    }

    fn decode_wire(body: &str, wire: Wire) -> Option<Self> {
        let mut parts = body.splitn(2, ';');
        let primary_part = parts.next().unwrap_or("");
        let secondary_part = parts.next().unwrap_or("");

        let mut seen: Vec<I> = Vec::new();
        // 组 id 必须**全布局唯一**（跨两槽共用一个计数器）：`flip_side` / `move_node` 都按
        // `GroupId` 定位节点，两槽各自从 0 编号会让「副槽第 0 组」与「主槽第 0 组」撞号，
        // 换区就搬错组。
        let mut next_id: GroupId = 0;
        let primary = decode_nodes(primary_part, &mut seen, &mut next_id, wire)?;
        let secondary = decode_nodes(secondary_part, &mut seen, &mut next_id, wire)?;
        if primary.is_empty() && secondary.is_empty() {
            return None;
        }
        let mut layout = Self { primary, secondary };
        layout.fill_missing(&mut seen);
        // 手改串 / 旧串里的 `{…}` 若含必须占格的项，按平铺读 —— 不留点不开的菜单项
        layout.normalize_render();
        Some(layout)
    }

    /// 旧格式解析：`主槽;折叠组头;副槽`
    fn decode_v1(code: &str) -> Option<Self> {
        let mut parts = code.splitn(3, ';');
        let primary_part = parts.next().unwrap_or("");
        if primary_part.is_empty() {
            return None;
        }
        let folded_part = parts.next();
        let secondary_part = parts.next();

        let mut seen: Vec<I> = Vec::new();
        // 同 `decode_v2`：v1 的两个槽也要共用组 id 计数器，否则换区搬错组
        let mut next_id: GroupId = 0;
        let primary = decode_legacy_slots(primary_part, &mut seen, &mut next_id)?;
        let secondary = match secondary_part {
            Some(part) if !part.is_empty() => decode_legacy_slots(part, &mut seen, &mut next_id)?,
            _ => Vec::new(),
        };
        let mut layout = Self { primary, secondary };

        // 旧折叠段记的是"组头"（组内第一项）：只有命中某组首项才标折叠。
        // 按"任意成员"命中会把移过项的组误折叠，脏键一律丢弃。
        if let Some(part) = folded_part {
            let heads: Vec<I> = part
                .split(',')
                .filter(|token| !token.is_empty())
                .filter_map(I::from_code)
                .collect();
            for head in heads {
                if let Some((group, index)) = layout.group_of_item(head)
                    && index == 0
                    && let Some(found) = layout.group_mut(group)
                {
                    found.collapsed = true;
                }
            }
        }

        layout.fill_missing(&mut seen);
        // 同 `decode_wire`：旧格式没有形态信息，补完缺项后按不变量纠正
        layout.normalize_render();
        if layout.primary.is_empty() && layout.secondary.is_empty() {
            return None;
        }
        Some(layout)
    }
}

/// 目录完整性：目录里每一项都在布局里（缺项 = 布局不是从这份目录来的）
pub fn catalog_is_complete<I: ToolbarItem>(layout: &Layout<I>) -> bool {
    I::all().iter().all(|id| layout.node_of_item(*id).is_some())
}

/// 出厂绘制方式：组里有"必须占自己格子"的项就平铺，否则下拉
fn default_render<I: ToolbarItem>(members: &[I]) -> GroupRender {
    if members.iter().any(|id| id.needs_own_slot()) {
        GroupRender::Flat
    } else {
        GroupRender::Split
    }
}

/// 节点序列 → 编码片段
fn encode_nodes<I: ToolbarItem>(nodes: &[Node<I>]) -> String {
    nodes
        .iter()
        .map(|node| match node {
            Node::Item(item) => encode_item(item),
            Node::Group(group) => encode_group(group),
        })
        .collect::<Vec<_>>()
        .join("|")
}

/// 一个组 → 编码片段：`^` 表示面板收拢，形态标记照旧（两者正交）
fn encode_group<I: ToolbarItem>(group: &Group<I>) -> String {
    let body: Vec<String> = group.items.iter().map(encode_item).collect();
    let body = body.join(",");
    let caret = if group.collapsed { "^" } else { "" };
    let (open, close) = group.render.wire();
    format!("{caret}{open}{body}{close}")
}

fn encode_item<I: ToolbarItem>(item: &Item<I>) -> String {
    if item.visible {
        item.id.code().to_string()
    } else {
        format!("~{}", item.id.code())
    }
}

/// 编码串的代数：决定组标记怎么读（v2 的 `!{}` 是面板收拢，v3 是"只显首项"）
#[derive(Clone, Copy)]
enum Wire {
    V2,
    V3,
}

/// 组的标记 → (面板收拢, 绘制方式, 组体)；不是组 token 回 `None`（调用方按独立项处理）
fn split_group_token(token: &str, wire: Wire) -> Option<(bool, GroupRender, &str)> {
    // `^` 前缀只管"面板收拢"，与绘制方式正交，因此先摘掉再读形态标记
    let (caret, rest) = match token.strip_prefix('^') {
        Some(rest) => (true, rest),
        None => (false, token),
    };
    match wire {
        // v2 没有形态信息：`!{}` 与 `{}` 都是下拉组，`!{}` 表示面板收拢
        Wire::V2 => {
            if let Some(body) = rest
                .strip_prefix("!{")
                .and_then(|rest| rest.strip_suffix('}'))
            {
                return Some((true, GroupRender::Split, body));
            }
            let body = rest
                .strip_prefix('{')
                .and_then(|rest| rest.strip_suffix('}'))?;
            Some((caret, GroupRender::Split, body))
        }
        Wire::V3 => {
            if let Some(body) = rest
                .strip_prefix("!{")
                .and_then(|rest| rest.strip_suffix('}'))
            {
                Some((caret, GroupRender::HeadOnly, body))
            } else if let Some(body) = rest
                .strip_prefix('[')
                .and_then(|rest| rest.strip_suffix(']'))
            {
                Some((caret, GroupRender::Flat, body))
            } else {
                let body = rest
                    .strip_prefix('{')
                    .and_then(|rest| rest.strip_suffix('}'))?;
                Some((caret, GroupRender::Split, body))
            }
        }
    }
}

/// 编码片段 → 节点序列；组 id 按出现顺序重编（`next_id` 跨槽共享，保证全布局唯一）
fn decode_nodes<I: ToolbarItem>(
    part: &str,
    seen: &mut Vec<I>,
    next_id: &mut GroupId,
    wire: Wire,
) -> Option<Vec<Node<I>>> {
    let mut nodes: Vec<Node<I>> = Vec::new();
    for token in part.split('|').filter(|token| !token.is_empty()) {
        let Some((collapsed, render, body)) = split_group_token(token, wire) else {
            nodes.push(Node::Item(decode_item(token, seen)?));
            continue;
        };
        let mut items: Vec<Item<I>> = Vec::new();
        for piece in body.split(',').filter(|piece| !piece.is_empty()) {
            items.push(decode_item(piece, seen)?);
        }
        // 空组不产生节点（`{}` 是坏数据里的无害噪声，不改变布局）
        if items.is_empty() {
            continue;
        }
        nodes.push(Node::Group(Group {
            id: *next_id,
            items,
            collapsed,
            render,
        }));
        *next_id += 1;
    }
    Some(nodes)
}

/// 一项的编码片段 → 项（`~` 前缀 = 隐藏；重复项直接判坏）
fn decode_item<I: ToolbarItem>(token: &str, seen: &mut Vec<I>) -> Option<Item<I>> {
    let (hidden, name) = match token.strip_prefix('~') {
        Some(rest) => (true, rest),
        None => (false, token),
    };
    let id = I::from_code(name)?;
    if seen.contains(&id) {
        return None; // 重复项
    }
    seen.push(id);
    Some(Item {
        id,
        visible: !hidden,
    })
}

/// 旧格式槽位片段 → 节点序列（每个 `|` 切出一个组；`next_id` 跨槽共享）
fn decode_legacy_slots<I: ToolbarItem>(
    part: &str,
    seen: &mut Vec<I>,
    next_id: &mut GroupId,
) -> Option<Vec<Node<I>>> {
    let mut nodes: Vec<Node<I>> = Vec::new();
    let mut current: Vec<Item<I>> = Vec::new();
    for token in part.split(',').filter(|token| !token.is_empty()) {
        if token == "|" {
            if !current.is_empty() {
                let render = if current.iter().any(|item| item.id.needs_own_slot()) {
                    GroupRender::Flat
                } else {
                    GroupRender::Split
                };
                nodes.push(Node::Group(Group {
                    id: *next_id,
                    items: std::mem::take(&mut current),
                    collapsed: false,
                    render,
                }));
                *next_id += 1;
            }
            continue;
        }
        current.push(decode_item(token, seen)?);
    }
    if !current.is_empty() {
        let render = if current.iter().any(|item| item.id.needs_own_slot()) {
            GroupRender::Flat
        } else {
            GroupRender::Split
        };
        nodes.push(Node::Group(Group {
            id: *next_id,
            items: current,
            collapsed: false,
            render,
        }));
        *next_id += 1;
    }
    Some(nodes)
}

#[cfg(test)]
mod tests {
    use super::{
        Edge, GroupRender, Layout, Node, NodeRef, Side, Step, ToolbarItem, catalog_is_complete,
    };

    // 不用 `use super::*`：测试模块只显式列举依赖，避免把宏带进作用域。
    /// 通用夹具：三项一组 / 两项一组 / 一项一组；`C` 默认隐藏，`A` 不可隐藏。
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum TestItem {
        A,
        B,
        C,
        D,
        E,
        F,
    }

    impl ToolbarItem for TestItem {
        fn all() -> &'static [Self] {
            &[Self::A, Self::B, Self::C, Self::D, Self::E, Self::F]
        }

        fn code(self) -> &'static str {
            match self {
                Self::A => "A",
                Self::B => "B",
                Self::C => "C",
                Self::D => "D",
                Self::E => "E",
                Self::F => "F",
            }
        }

        fn from_code(name: &str) -> Option<Self> {
            match name {
                "A" => Some(Self::A),
                "B" => Some(Self::B),
                "C" => Some(Self::C),
                "D" => Some(Self::D),
                "E" => Some(Self::E),
                "F" => Some(Self::F),
                _ => None,
            }
        }

        fn label(self) -> &'static str {
            self.code()
        }

        fn visible_by_default(self) -> bool {
            !matches!(self, Self::C)
        }

        fn fixed_visible(self) -> bool {
            matches!(self, Self::A)
        }

        /// F 当"必须占自己格子"的项（对应真实目录里的模板选择器）：它单独成组 → 出厂平铺
        fn needs_own_slot(self) -> bool {
            matches!(self, Self::F)
        }

        fn default_groups() -> &'static [&'static [Self]] {
            &[
                &[Self::A, Self::B, Self::C],
                &[Self::D, Self::E],
                &[Self::F],
            ]
        }
    }

    /// 主槽第一组、第二组、第三组的 id
    fn group_ids(layout: &Layout<TestItem>) -> Vec<u32> {
        layout
            .groups(Side::Primary)
            .iter()
            .map(|group| group.id)
            .collect()
    }

    #[test]
    fn default_layout_has_declared_groups() {
        let layout = Layout::<TestItem>::default_layout();
        assert_eq!(layout.group_count(), 3);
        assert_eq!(group_ids(&layout), vec![0, 1, 2]);
        // 第三组只有 F 一项
        let groups = layout.groups(Side::Primary);
        assert_eq!(groups[2].items.len(), 1);
        // C 默认隐藏
        assert!(!layout.is_visible(TestItem::C));
        assert!(layout.is_visible(TestItem::A));
    }

    #[test]
    fn encode_decode_round_trip() {
        let layout = Layout::<TestItem>::default_layout();
        let code = layout.encode();
        assert!(code.starts_with("v3:"), "编码代数已到 v3: {code}");
        let decoded = Layout::<TestItem>::decode(&code).expect("应当能解回");
        assert_eq!(decoded.encode(), code);
        assert_eq!(decoded, layout);
    }

    #[test]
    fn encode_keeps_hidden_and_collapsed() {
        let mut layout = Layout::<TestItem>::default_layout();
        layout.set_visible(TestItem::B, false);
        let first = group_ids(&layout)[0];
        layout.toggle_collapsed(first);
        let code = layout.encode();
        assert!(code.contains("~B"), "隐藏项要带 ~ 前缀: {code}");
        assert!(
            code.contains("^{"),
            "收拢组要带 ^ 前缀（形态与收拢正交）: {code}"
        );
        let decoded = Layout::<TestItem>::decode(&code).expect("应当能解回");
        assert!(!decoded.is_visible(TestItem::B));
        assert!(decoded.is_collapsed(decoded.groups(Side::Primary)[0].id));
    }

    #[test]
    fn group_render_survives_round_trip() {
        let mut layout = Layout::<TestItem>::default_layout();
        let ids = group_ids(&layout);
        assert!(layout.set_group_render(ids[0], GroupRender::Flat));
        assert!(layout.set_group_render(ids[1], GroupRender::HeadOnly));
        assert!(
            !layout.set_group_render(ids[1], GroupRender::HeadOnly),
            "同值再设不算变"
        );
        let code = layout.encode();
        assert!(code.contains('['), "平铺组要带 [ ]: {code}");
        assert!(code.contains("!{"), "只显首项要带 !{{}}: {code}");
        let decoded = Layout::<TestItem>::decode(&code).expect("应当能解回");
        let groups = decoded.groups(Side::Primary);
        assert_eq!(groups[0].render, GroupRender::Flat);
        assert_eq!(groups[1].render, GroupRender::HeadOnly);
        assert_eq!(decoded.encode(), code);

        // 收拢与形态正交：`^[ … ]` 要能解回"平铺 + 面板收拢"
        let mut both = Layout::<TestItem>::default_layout();
        let id = group_ids(&both)[0];
        both.set_group_render(id, GroupRender::Flat);
        both.toggle_collapsed(id);
        let code = both.encode();
        assert!(code.contains("^["), "收拢 + 平铺要写 ^[: {code}");
        let back = Layout::<TestItem>::decode(&code).expect("应当能解回");
        assert_eq!(back.groups(Side::Primary)[0].render, GroupRender::Flat);
        assert!(back.is_collapsed(group_ids(&back)[0]));
    }

    #[test]
    fn v2_collapsed_marker_still_reads_as_panel_collapse() {
        // v2 的 `!{}` 是"面板收拢"，没有形态信息 → 读成 collapsed + 下拉组
        let decoded = Layout::<TestItem>::decode("v2:!{A,B}|{C,D}").expect("v2 旧串要能解");
        let groups = decoded.groups(Side::Primary);
        assert!(groups[0].collapsed, "v2 的 !{{}} 读作面板收拢");
        assert_eq!(groups[0].render, GroupRender::Split, "v2 不带形态，恒下拉");
    }

    #[test]
    fn needs_own_slot_makes_the_group_flat_by_default() {
        // F 声明了"要自己的格子" → 出厂那一组直接平铺，入口不会落进 ▾
        let layout = Layout::<TestItem>::default_layout();
        let flat = layout
            .groups(Side::Primary)
            .into_iter()
            .find(|group| group.render == GroupRender::Flat)
            .expect("含 F 的组应当出厂就平铺");
        assert!(flat.items.iter().any(|item| item.id == TestItem::F));
    }

    #[test]
    fn split_is_refused_when_the_group_holds_a_control() {
        // 含 F（必须自己占格）的组不能选下拉组：▾ 装不下控件，切过去就是点不开的死项
        let mut layout = Layout::<TestItem>::default_layout();
        let flat = layout
            .groups(Side::Primary)
            .into_iter()
            .find(|group| group.render == GroupRender::Flat)
            .expect("含 F 的组出厂平铺")
            .id;
        assert!(
            !layout.set_group_render(flat, GroupRender::Split),
            "含控件的组必须拒绝下拉"
        );
        assert_eq!(
            layout.group_by_id(flat).map(|group| group.render),
            Some(GroupRender::Flat)
        );
        // 反向：不含控件的组照旧能切
        assert!(layout.set_group_render(group_ids(&layout)[0], GroupRender::Flat));
    }

    #[test]
    fn merging_a_control_into_a_split_group_falls_back_to_flat() {
        let mut layout = Layout::<TestItem>::default_layout();
        let ids = group_ids(&layout);
        assert_eq!(
            layout.group_by_id(ids[1]).map(|group| group.render),
            Some(GroupRender::Split),
            "第二组（D,E）出厂是下拉"
        );
        // 第二组吞并第三组（F）：合并后含控件，形态必须落到平铺
        assert!(layout.merge_with_next(ids[1]));
        assert_eq!(
            layout.group_by_id(ids[1]).map(|group| group.render),
            Some(GroupRender::Flat),
            "并进控件后不能还是下拉组"
        );
    }

    #[test]
    fn a_v3_split_token_that_holds_a_control_decodes_as_flat() {
        // 手改串 / 上游写坏的串：`{…,F}` 按平铺读，菜单里不留点不开的项
        let decoded = Layout::<TestItem>::decode("v3:{A,B,F}|{D,E}").expect("要能解");
        assert_eq!(
            decoded.groups(Side::Primary)[0].render,
            GroupRender::Flat,
            "含控件的下拉组按平铺解码"
        );
        let code = decoded.encode();
        assert!(code.contains("[A,B,F]"), "重编码也要落到平铺: {code}");
    }

    #[test]
    fn secondary_slot_round_trip() {
        let mut layout = Layout::<TestItem>::default_layout();
        let ids = group_ids(&layout);
        assert!(layout.flip_side(NodeRef::Group(ids[1])));
        let code = layout.encode();
        assert!(code.contains(';'), "副槽非空要写第二段: {code}");
        let decoded = Layout::<TestItem>::decode(&code).expect("应当能解回");
        assert_eq!(decoded.encode(), code);
        assert_eq!(decoded.nodes(Side::Primary).len(), 2);
        assert_eq!(decoded.nodes(Side::Secondary).len(), 1);
    }

    /// 跨槽的组 id 必须唯一：`flip_side` / `move_node` 都按 `GroupId` 定位，两槽各自从 0
    /// 编号会让「副槽第 0 组」与「主槽第 0 组」撞号，换区搬错组（草稿箱左 6 右 2 的实战翻车点）。
    #[test]
    fn group_ids_are_unique_across_both_slots() {
        // 主槽那组含 F（必须自占一格），所以写平铺：本用例只查跨槽编号，别让形态纠正掺进来
        let decoded = Layout::<TestItem>::decode("v3:[A,B,E,F];{C,D}").expect("两槽各一组应当能解");
        let primary = decoded.groups(Side::Primary)[0].id;
        let secondary = decoded.groups(Side::Secondary)[0].id;
        assert_ne!(primary, secondary, "跨槽不得重号");

        // 换区搬的是副槽那一组，主槽那组原地不动
        let mut layout = decoded;
        assert!(layout.flip_side(NodeRef::Group(secondary)));
        assert_eq!(layout.nodes(Side::Primary).len(), 2, "主槽变两组");
        assert!(layout.nodes(Side::Secondary).is_empty(), "副槽搬空");
        assert_eq!(
            layout.group_by_id(primary).map(|group| group.items.len()),
            Some(4),
            "主槽原组内容不受影响"
        );
        assert_eq!(
            layout.group_by_id(secondary).map(|group| group.items.len()),
            Some(2),
            "搬过去的组内容不变"
        );
        assert_eq!(layout.encode(), "v3:[A,B,E,F]|{C,D}");
    }

    #[test]
    fn legacy_code_migrates_each_pipe_segment_to_a_group() {
        // 旧格式：A,B 一组 | C,D 一组；E,F 无竖线 → 同一组
        let decoded = Layout::<TestItem>::decode("A,B,|,~C,D,|,E,F").expect("旧串要能解");
        assert_eq!(decoded.group_count(), 3);
        let groups = decoded.groups(Side::Primary);
        assert_eq!(groups[0].items.len(), 2);
        assert!(!decoded.is_visible(TestItem::C));
        // 编码回 v3
        assert!(decoded.encode().starts_with("v3:"));
    }

    #[test]
    fn legacy_folded_heads_migrate_to_group_collapsed() {
        // 旧格式：主槽 A,B | C,D；折叠段记的是组内第一项（A）
        let decoded = Layout::<TestItem>::decode("A,B,|,C,D;A;").expect("旧串要能解");
        let groups = decoded.groups(Side::Primary);
        assert!(groups[0].collapsed, "组首 A 所在组应折叠");
        assert!(!groups[1].collapsed);
    }

    #[test]
    fn legacy_folded_key_that_is_not_a_head_is_dropped() {
        // B 是组内第二项，不是组首：按"任意成员"命中会把整组误折叠
        let decoded = Layout::<TestItem>::decode("A,B,|,C,D;B;").expect("旧串要能解");
        assert!(!decoded.groups(Side::Primary)[0].collapsed);
    }

    #[test]
    fn legacy_missing_items_are_appended_to_last_group() {
        // 只写了 A、B，其余按目录补到主槽最后一个组
        let decoded = Layout::<TestItem>::decode("A,B").expect("缺项串要能解");
        assert!(catalog_is_complete(&decoded));
    }

    #[test]
    fn decode_rejects_bad_input() {
        assert!(Layout::<TestItem>::decode("").is_none());
        assert!(Layout::<TestItem>::decode("v2:").is_none());
        assert!(Layout::<TestItem>::decode("v2:Z").is_none(), "未知名字");
        assert!(
            Layout::<TestItem>::decode("v2:A|{A,B}").is_none(),
            "同一项不得出现在两处"
        );
    }

    #[test]
    fn set_visible_rejects_fixed_items() {
        let mut layout = Layout::<TestItem>::default_layout();
        assert!(!layout.set_visible(TestItem::A, false), "A 不可隐藏");
        assert!(layout.set_visible(TestItem::B, false));
        assert!(
            !layout.set_visible(TestItem::B, false),
            "状态没变返回 false"
        );
    }

    #[test]
    fn move_item_stops_at_edges() {
        let mut layout = Layout::<TestItem>::default_layout();
        let first = group_ids(&layout)[0];
        assert!(layout.move_item(first, TestItem::C, Step::Prev));
        assert_eq!(layout.group_by_id(first).unwrap().items[1].id, TestItem::C);
        assert!(
            !layout.move_item(first, TestItem::A, Step::Prev),
            "已在首位"
        );
        assert!(layout.move_item(first, TestItem::A, Step::Next));
        assert!(
            !layout.move_item(first, TestItem::B, Step::Next),
            "已在末位"
        );
    }

    #[test]
    fn move_item_to_edge() {
        let mut layout = Layout::<TestItem>::default_layout();
        let first = group_ids(&layout)[0];
        assert!(layout.move_item_to(first, TestItem::C, Edge::First));
        assert_eq!(layout.group_by_id(first).unwrap().items[0].id, TestItem::C);
        assert!(
            !layout.move_item_to(first, TestItem::C, Edge::First),
            "已在首位"
        );
        assert!(layout.move_item_to(first, TestItem::A, Edge::Last));
        assert_eq!(layout.group_by_id(first).unwrap().items[2].id, TestItem::A);
    }

    #[test]
    fn move_node_moves_group_with_members() {
        let mut layout = Layout::<TestItem>::default_layout();
        let ids = group_ids(&layout);
        // 第三组（F）往前一格
        assert!(layout.move_node(NodeRef::Group(ids[2]), Step::Prev));
        assert_eq!(group_ids(&layout), vec![0, 2, 1]);
        // 整组成员还在
        assert_eq!(layout.group_by_id(2).unwrap().items.len(), 1);
        assert!(!layout.move_node(NodeRef::Group(0), Step::Prev), "已在首位");
    }

    #[test]
    fn move_node_to_first_and_last() {
        let mut layout = Layout::<TestItem>::default_layout();
        let ids = group_ids(&layout);
        assert!(layout.move_node_to(NodeRef::Group(ids[2]), Edge::First));
        assert_eq!(group_ids(&layout), vec![2, 0, 1]);
        assert!(layout.move_node_to(NodeRef::Group(ids[2]), Edge::Last));
        assert_eq!(group_ids(&layout), vec![0, 1, 2]);
        assert!(!layout.move_node_to(NodeRef::Group(ids[2]), Edge::Last));
    }

    #[test]
    fn flip_side_moves_whole_group() {
        let mut layout = Layout::<TestItem>::default_layout();
        let ids = group_ids(&layout);
        assert!(layout.flip_side(NodeRef::Group(ids[1])));
        assert_eq!(layout.nodes(Side::Primary).len(), 2);
        assert_eq!(layout.nodes(Side::Secondary).len(), 1);
        // 组 id 不变、成员顺序不变
        let moved = layout.group_by_id(ids[1]).unwrap();
        assert_eq!(moved.items.len(), 2);
        assert_eq!(layout.side_of(TestItem::D), Some(Side::Secondary));
    }

    #[test]
    fn split_group_after_creates_new_group() {
        let mut layout = Layout::<TestItem>::default_layout();
        let first = group_ids(&layout)[0];
        let new_id = layout
            .split_group_after(first, TestItem::B)
            .expect("B 后面还有 C，应当能切");
        assert_eq!(layout.group_by_id(first).unwrap().items.len(), 2);
        assert_eq!(layout.group_by_id(new_id).unwrap().items.len(), 1);
        // 新组紧跟原组
        assert_eq!(group_ids(&layout), vec![first, new_id, 1, 2]);
        // 最后一项之后不能再切
        let last = layout.group_by_id(new_id).unwrap().items[0].id;
        assert!(layout.split_group_after(new_id, last).is_none());
    }

    #[test]
    fn merge_with_next_absorbs_group_and_item() {
        let mut layout = Layout::<TestItem>::default_layout();
        let ids = group_ids(&layout);
        assert!(layout.merge_with_next(ids[0]));
        assert_eq!(layout.group_count(), 2);
        assert_eq!(layout.group_by_id(ids[0]).unwrap().items.len(), 5);
        // 末组不能合并
        let last = group_ids(&layout)[1];
        assert!(!layout.merge_with_next(last));
    }

    #[test]
    fn merge_with_next_absorbs_standalone_item() {
        let mut layout = Layout::<TestItem>::default_layout();
        let ids = group_ids(&layout);
        // 把 F 从组里拆出来当独立项：先切分再搬
        let new_id = layout.split_group_after(ids[2], TestItem::F);
        assert!(new_id.is_none(), "F 是末组唯一项，切不出新组");
        // 造一个独立项：把 F 从组里移除后插到顶层（用编码构造更直接）
        let rebuilt = Layout::<TestItem>::decode("v2:{A,B,C}|F|{D,E}").expect("手工串");
        let mut rebuilt = rebuilt;
        let first = rebuilt.groups(Side::Primary)[0].id;
        assert!(rebuilt.merge_with_next(first));
        assert_eq!(rebuilt.group_by_id(first).unwrap().items.len(), 4);
        assert_eq!(
            rebuilt.group_by_id(first).unwrap().items.last().unwrap().id,
            TestItem::F
        );
    }

    #[test]
    fn toggle_collapsed_reports_state() {
        let mut layout = Layout::<TestItem>::default_layout();
        let first = group_ids(&layout)[0];
        assert_eq!(layout.toggle_collapsed(first), Some(true));
        assert!(layout.is_collapsed(first));
        assert_eq!(layout.toggle_collapsed(first), Some(false));
        assert!(!layout.is_collapsed(first));
        assert_eq!(layout.toggle_collapsed(99), None);
    }

    #[test]
    fn reset_restores_factory_layout() {
        let mut layout = Layout::<TestItem>::default_layout();
        let ids = group_ids(&layout);
        layout.flip_side(NodeRef::Group(ids[0]));
        layout.set_visible(TestItem::B, false);
        layout.reset();
        assert!(layout.nodes(Side::Secondary).is_empty());
        assert!(layout.is_visible(TestItem::B));
        assert_eq!(layout.group_count(), 3);
    }

    #[test]
    fn catalog_is_complete_after_decode() {
        let decoded = Layout::<TestItem>::decode("v2:A|{B,C}").expect("应当能解");
        assert!(catalog_is_complete(&decoded));
    }

    #[test]
    fn visible_helpers_follow_item_visibility() {
        let mut layout = Layout::<TestItem>::default_layout();
        let first = group_ids(&layout)[0];
        let group = layout.group_by_id(first).unwrap();
        assert_eq!(group.visible_count(), 2); // A、B（C 默认隐藏）
        assert_eq!(group.first_visible(), Some(TestItem::A));
        // 隐藏 B、C → 只剩不可隐藏的 A
        layout.set_visible(TestItem::B, false);
        layout.set_visible(TestItem::C, false);
        let group = layout.group_by_id(first).unwrap();
        assert_eq!(group.visible_count(), 1);
        assert_eq!(group.first_visible(), Some(TestItem::A));
    }

    #[test]
    fn node_ref_of_item_resolves_group() {
        let layout = Layout::<TestItem>::default_layout();
        let first = group_ids(&layout)[0];
        assert_eq!(
            layout.node_of_item(TestItem::B),
            Some(NodeRef::Group(first))
        );
        assert_eq!(layout.group_of_item(TestItem::B), Some((first, 1)));
    }

    #[test]
    fn standalone_item_is_a_node() {
        let layout = Layout::<TestItem>::decode("v2:A|{B,C,D,E,F}").expect("手工串");
        assert!(matches!(layout.nodes(Side::Primary)[0], Node::Item(_)));
        assert_eq!(
            layout.node_of_item(TestItem::A),
            Some(NodeRef::Item(TestItem::A))
        );
        assert!(layout.group_of_item(TestItem::A).is_none());
    }
}
