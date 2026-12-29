// 责任: 编辑器的工具栏**目录**（`ToolbarItemId`）以及它对接通用布局模型（`rds-toolbar`）的实现。
// 布局的形状 / 组投影 / 移动 / 编码串都在 `rds-toolbar`：本模块只回答"编辑器工具栏上有哪些项、
// 出厂分几组、默认谁可见"，并把通用类型以本模块的名字（`ToolbarLayout` / `ToolbarGroup`）
// 别名出去，调用点保持原样。
//
// 不拆理由: 目录枚举与它的 `ToolbarItem` 实现必须同一文件——改了枚举而不补 trait 分支就编译不过，
// 这是"目录不漏项"的第一道闸；下面的用例也全部围绕这份目录的语义（默认序 / 默认可见性 /
// 旧编码串补缺），拆开就要跨文件对同一张表。
//
// 目录口径（2026-12-08 扩到全量）：**工具栏上除了最左的模式控件，凡是一颗命令按钮都在目录里**
// ——执行簇、静态分析、视图动作，以及此前不进自定义范围的「书签 / 函数手册（原固定前置）」与
// 「保存 / 另存为 / 打开 / 注释 / 运行脚本 / 解释计划 / 导出结果 / 语言服务（原固定段）」。
// 也就是说，用户在 `···` 面板里能排、能藏的就是他眼睛看到的全部命令按钮；只有模式控件
// （`chrome::mode_picker`，是控件不是命令）和右对齐簇（通道 / 连接 / 只读锁，是会话状态显示）
// 仍不参与本模型。

pub use toolbar_layout::{
    Edge, Group, GroupId, GroupRender, Item, Layout, Node, NodeRef, Side, Step, ToolbarItem,
    catalog_is_complete,
};

/// 编辑器工具栏的布局（只用主槽；副槽留给草稿箱那类左右分槽的面板）
pub type ToolbarLayout = Layout<ToolbarItemId>;
/// 编辑器工具栏投影出的一个组
pub type ToolbarGroup = Group<ToolbarItemId>;

/// 工具栏项的唯一业务键（ElementId 用键不用下标）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ToolbarItemId {
    /// 执行（主按钮：选区优先 → 当前语句；不可隐藏）
    ExecRun,
    /// 全部运行
    ExecAll,
    /// 执行当前语句（默认隐藏）
    ExecCurrent,
    /// 执行选区（默认隐藏）
    ExecSelection,
    /// 批量执行（默认隐藏）
    ExecBatch,
    /// 新开标签执行：目标同主按钮，结果落**新结果集**
    ExecNewSet,
    /// 执行计划（EXPLAIN）
    Explain,
    /// 方言转换（目标方言列表；源方言已知时排除自身）
    Translate,
    /// 模板 / 代码片段（无模板时置灰）
    Template,
    /// 列血缘（光标所在列的来源链；静态分析）
    Lineage,
    /// SQL 资源预览（语句引用的表 / CTE / 列；静态分析）
    Resources,
    /// 事务提交方式（自动 ⇄ 手动）
    TxAutoCommit,
    /// 格式化（文档级）
    Format,
    /// 历史（文档级）
    History,
    /// 保存（脏且可编辑时可点）
    Save,
    /// 另存为
    SaveAs,
    /// 打开文件
    Open,
    /// 切换注释（行 / 块按语言档案）
    ToggleComment,
    /// 运行脚本（整篇当作一份脚本提交）
    RunScript,
    /// 解释计划（本地逻辑算子图，纯解析、不碰源库）
    Plan,
    /// 导出结果
    ExportResult,
    /// 语言服务开关（外部服务那档才有）
    ToggleLsp,
    /// 切换书签（光标所在行；按下态 = 该行已有书签）
    ToggleBookmark,
    /// 函数手册
    FunctionManual,
}

impl ToolbarItemId {
    /// 目录（渲染与断言共用一份；顺序与布局无关，布局顺序看 [`ToolbarLayout`]）
    ///
    /// 顺序只影响两处：`decode` 给旧布局补缺项时的追加顺序，以及「目录完整性」用例的遍历序。
    pub const ALL: &'static [Self] = &[
        Self::ExecRun,
        Self::ExecAll,
        Self::ExecCurrent,
        Self::ExecSelection,
        Self::ExecBatch,
        Self::ExecNewSet,
        Self::Explain,
        Self::Translate,
        Self::Template,
        Self::Lineage,
        Self::Resources,
        Self::TxAutoCommit,
        Self::Format,
        Self::History,
        Self::Save,
        Self::SaveAs,
        Self::Open,
        Self::ToggleComment,
        Self::RunScript,
        Self::Plan,
        Self::ExportResult,
        Self::ToggleLsp,
        Self::ToggleBookmark,
        Self::FunctionManual,
    ];
}

impl ToolbarItem for ToolbarItemId {
    fn all() -> &'static [Self] {
        Self::ALL
    }

    /// 编码串里的稳定名字（`Debug` 名；`decode` 按同一规则反查，改名字等于改协议）
    fn code(self) -> &'static str {
        match self {
            Self::ExecRun => "ExecRun",
            Self::ExecAll => "ExecAll",
            Self::ExecCurrent => "ExecCurrent",
            Self::ExecSelection => "ExecSelection",
            Self::ExecBatch => "ExecBatch",
            Self::ExecNewSet => "ExecNewSet",
            Self::Explain => "Explain",
            Self::Translate => "Translate",
            Self::Template => "Template",
            Self::Lineage => "Lineage",
            Self::Resources => "Resources",
            Self::TxAutoCommit => "TxAutoCommit",
            Self::Format => "Format",
            Self::History => "History",
            Self::Save => "Save",
            Self::SaveAs => "SaveAs",
            Self::Open => "Open",
            Self::ToggleComment => "ToggleComment",
            Self::RunScript => "RunScript",
            Self::Plan => "Plan",
            Self::ExportResult => "ExportResult",
            Self::ToggleLsp => "ToggleLsp",
            Self::ToggleBookmark => "ToggleBookmark",
            Self::FunctionManual => "FunctionManual",
        }
    }

    /// 从编码串里的名字反查（未知名字 → `None`）
    fn from_code(name: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|item| item.code() == name)
    }

    /// 面板里的显示名（与工具栏按钮文案一致）
    fn label(self) -> &'static str {
        match self {
            Self::ExecRun => "执行",
            Self::ExecAll => "全部运行",
            Self::ExecCurrent => "执行当前语句",
            Self::ExecSelection => "执行选区",
            Self::ExecBatch => "批量执行",
            Self::ExecNewSet => "在新结果标签中执行",
            Self::Explain => "执行计划",
            Self::Translate => "方言转换",
            Self::Template => "模板",
            Self::Lineage => "血缘",
            Self::Resources => "资源",
            Self::TxAutoCommit => "事务",
            Self::Format => "格式化",
            Self::History => "历史",
            Self::Save => "保存",
            Self::SaveAs => "另存为",
            Self::Open => "打开文件",
            Self::ToggleComment => "切换注释",
            Self::RunScript => "运行脚本",
            Self::Plan => "解释计划",
            Self::ExportResult => "导出结果",
            Self::ToggleLsp => "语言服务",
            Self::ToggleBookmark => "切换书签",
            Self::FunctionManual => "函数手册",
        }
    }

    /// 默认可见性：执行簇默认只显示「执行 + 全部运行 + 新结果集」；其余常驻——密度靠自定义面板
    /// 调节，不靠默认隐藏
    ///
    /// 事务开关（`TxAutoCommit`）显示名是「事务」而不是旧栈的「自动提交」：刀 9 落成的是
    /// **手动事务**（点一下 BEGIN、再点 COMMIT），不是 `SET autocommit` 的开关，沿用旧名会误导。
    fn visible_by_default(self) -> bool {
        matches!(
            self,
            Self::ExecRun
                | Self::ExecAll
                | Self::ExecNewSet
                | Self::Explain
                | Self::Translate
                | Self::Template
                | Self::Lineage
                | Self::Resources
                | Self::TxAutoCommit
                | Self::Format
                | Self::History
                | Self::Save
                | Self::SaveAs
                | Self::Open
                | Self::ToggleComment
                | Self::RunScript
                | Self::Plan
                | Self::ExportResult
                | Self::ToggleLsp
                | Self::ToggleBookmark
                | Self::FunctionManual
        )
    }

    /// 是否**不可隐藏**（执行主按钮永远在；其余全可藏）
    fn fixed_visible(self) -> bool {
        matches!(self, Self::ExecRun)
    }

    /// 「插入模板」是弹层入口（模板表由宿主注入，不是一条命令），必须独占一格：
    /// 它摆不进 `DropdownButton` 的左半，含它的组出厂就是平铺组
    fn needs_own_slot(self) -> bool {
        matches!(self, Self::Template)
    }

    /// 出厂九组（保持本刀之前的**视觉顺序**，只是把原先不参与自定义的两簇收进布局）
    ///
    /// `[书签, 函数手册] │ [执行, 全部运行, 执行当前语句, 执行选区, 批量执行, 新结果集] │
    /// [执行计划, 方言转换, 模板, 血缘, 资源] │ [事务, 格式化, 历史] │ [保存, 另存为, 打开] │
    /// [切换注释] │ [运行脚本, 解释计划] │ [导出结果] │ [语言服务]`
    ///
    /// 段数 = 9 → 分隔符 8 条（每条分隔符切出一段，面板与工具栏共用这份投影）。
    fn default_groups() -> &'static [&'static [Self]] {
        &[
            &[Self::ToggleBookmark, Self::FunctionManual],
            &[
                Self::ExecRun,
                Self::ExecAll,
                Self::ExecCurrent,
                Self::ExecSelection,
                Self::ExecBatch,
                Self::ExecNewSet,
            ],
            &[
                Self::Explain,
                Self::Translate,
                Self::Template,
                Self::Lineage,
                Self::Resources,
            ],
            &[Self::TxAutoCommit, Self::Format, Self::History],
            &[Self::Save, Self::SaveAs, Self::Open],
            &[Self::ToggleComment],
            &[Self::RunScript, Self::Plan],
            &[Self::ExportResult],
            &[Self::ToggleLsp],
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 主槽第 `index` 组的项（按布局顺序，含隐藏）
    fn group_items(layout: &ToolbarLayout, index: usize) -> Vec<ToolbarItemId> {
        layout.groups(Side::Primary)[index]
            .items
            .iter()
            .map(|item| item.id)
            .collect()
    }

    #[test]
    fn default_layout_keeps_the_pre_existing_visual_order() {
        let layout = ToolbarLayout::default_layout();
        for id in ToolbarItemId::ALL.iter().copied() {
            assert_eq!(
                layout.is_visible(id),
                id.visible_by_default(),
                "{id:?} 的默认可见性必须与目录声明一致"
            );
        }
        // 每组首项即视觉顺序：原固定前置（书签 / 函数手册）在最前，随后是原三段，
        // 再往后是原固定段的五组（文件 / 注释 / 脚本 / 导出 / 语言服务）
        let heads: Vec<ToolbarItemId> = layout
            .groups(Side::Primary)
            .iter()
            .map(|group| group.items[0].id)
            .collect();
        assert_eq!(
            heads,
            vec![
                ToolbarItemId::ToggleBookmark,
                ToolbarItemId::ExecRun,
                ToolbarItemId::Explain,
                ToolbarItemId::TxAutoCommit,
                ToolbarItemId::Save,
                ToolbarItemId::ToggleComment,
                ToolbarItemId::RunScript,
                ToolbarItemId::ExportResult,
                ToolbarItemId::ToggleLsp,
            ],
            "默认九组 = 原固定前置 + 原布局三段 + 原固定段五组"
        );
        assert_eq!(layout.group_count(), 9, "九组，八条竖线由渲染层自动画");
        assert!(catalog_is_complete(&layout), "目录 24 项全部落位");
    }

    #[test]
    fn default_layout_round_trips_through_its_code() {
        let layout = ToolbarLayout::default_layout();
        let code = layout.encode();
        // `rds-toolbar-layout` 的 `encode()` 已升到 `v3:`（`lib.rs:684/686`：`^` 表示面板收拢、
        // 形态标记照旧），这里原本钉的是 `v2:`，在升 v3 时漏改，属存量失败（main 上同样红）。
        assert!(code.starts_with("v3:"), "新格式带版本前缀: {code}");
        assert_eq!(
            ToolbarLayout::decode(&code).as_ref(),
            Some(&layout),
            "往返必须完全一致"
        );
    }

    #[test]
    fn a_customized_layout_round_trips_through_its_code() {
        let mut layout = ToolbarLayout::default_layout();
        assert!(layout.set_visible(ToolbarItemId::ExecBatch, true));
        let exec = layout
            .group_of_item(ToolbarItemId::ExecBatch)
            .expect("执行批量在执行组")
            .0;
        assert!(layout.move_item(exec, ToolbarItemId::ExecBatch, Step::Prev));
        let analyze = layout.groups(Side::Primary)[2].id;
        assert!(layout.move_node(NodeRef::Group(analyze), Step::Prev));
        assert_eq!(layout.toggle_collapsed(exec), Some(true));
        let code = layout.encode();
        let Some(decoded) = ToolbarLayout::decode(&code) else {
            panic!("自定义布局必须能解码")
        };
        // 组 id 是运行时标识（ElementId 用），不持久化；decode 按出现顺序重排 0..n，
        // 所以往返只保证形状一致 —— 用编码串对齐，别拿 `==` 比，否则永远不等。
        assert_eq!(decoded.encode(), code, "顺序 / 可见性 / 折叠全都要往返");
        assert!(catalog_is_complete(&decoded));
    }

    #[test]
    fn decode_rejects_bad_data() {
        assert_eq!(ToolbarLayout::decode(""), None, "空串");
        assert_eq!(ToolbarLayout::decode("ExecRun,ExecRun|"), None, "重复项");
        assert_eq!(ToolbarLayout::decode("NotAnItem,ExecAll"), None, "未知名字");
        assert_eq!(ToolbarLayout::decode("v2:"), None, "v2 全空");
        assert_eq!(
            ToolbarLayout::decode("v2:ExecRun|{ExecRun}"),
            None,
            "跨节点重复"
        );
    }

    #[test]
    fn decode_pads_a_layout_that_predates_the_wider_catalog() {
        // 目录从 14 项扩到 24 项之前落的编码串（旧格式，无 v2: 前缀）：
        // 认得的项原样保留，缺的按目录顺序补在主槽最后一个组
        let old = concat!(
            "ExecRun,ExecAll,~ExecCurrent,~ExecSelection,~ExecBatch,ExecNewSet,|,",
            "Explain,Translate,Template,Lineage,Resources,|,",
            "TxAutoCommit,Format,History",
        );
        let Some(decoded) = ToolbarLayout::decode(old) else {
            panic!("旧布局（缺项）必须能解，否则升级会把用户排布抹成出厂序")
        };
        assert!(catalog_is_complete(&decoded), "缺项必须补齐");
        let groups = decoded.groups(Side::Primary);
        assert_eq!(groups.len(), 3, "旧两条竖线切三段");
        assert_eq!(
            groups[0].items[0].id,
            ToolbarItemId::ExecRun,
            "用户排过的组首项不动"
        );
        assert_eq!(
            groups[2].items.len(),
            3 + 10,
            "补进来的十项跟在旧末组之后（不新开组）"
        );
        assert!(
            decoded.is_visible(ToolbarItemId::Save),
            "补的项按默认可见性落位"
        );
        assert!(
            !decoded.is_visible(ToolbarItemId::ExecCurrent),
            "旧隐藏态原样保留（不得被默认值翻成可见）"
        );
    }

    #[test]
    fn legacy_folded_key_must_be_a_group_head() {
        // 旧格式折叠段记的是组首项：`ExecAll` 不是任何组的首项，必须被丢弃
        let old = "ExecRun,ExecAll,|,Explain;ExecAll";
        let Some(decoded) = ToolbarLayout::decode(old) else {
            panic!("槽位合法就能解码")
        };
        let first = decoded.groups(Side::Primary)[0].id;
        assert!(!decoded.is_collapsed(first), "非组首键不得产生折叠");
    }

    #[test]
    fn exec_run_cannot_be_hidden() {
        let mut layout = ToolbarLayout::default_layout();
        assert!(
            !layout.set_visible(ToolbarItemId::ExecRun, false),
            "主按钮不可隐藏"
        );
        assert!(layout.is_visible(ToolbarItemId::ExecRun), "拒绝之后仍可见");
        assert!(
            layout.set_visible(ToolbarItemId::ExecAll, false),
            "其它项可隐藏"
        );
        assert!(!layout.is_visible(ToolbarItemId::ExecAll));
    }

    #[test]
    fn hidden_items_stay_in_the_group() {
        let mut layout = ToolbarLayout::default_layout();
        assert!(layout.set_visible(ToolbarItemId::ExecAll, false));
        let Some((exec, _)) = layout.group_of_item(ToolbarItemId::ExecRun) else {
            panic!("执行组必在")
        };
        let group = layout.group_by_id(exec).expect("执行组必在");
        assert_eq!(group.items.len(), 6, "隐藏项仍在组里（只是不渲染）");
        assert_eq!(
            group.visible_items(),
            vec![ToolbarItemId::ExecRun, ToolbarItemId::ExecNewSet]
        );
    }

    #[test]
    fn moving_an_item_stays_inside_its_group() {
        let mut layout = ToolbarLayout::default_layout();
        let Some((exec, _)) = layout.group_of_item(ToolbarItemId::ExecBatch) else {
            panic!("执行批量在执行组")
        };
        // 执行组：[ExecRun, ExecAll, ExecCurrent, ExecSelection, ExecBatch, ExecNewSet]
        assert!(layout.move_item(exec, ToolbarItemId::ExecBatch, Step::Prev));
        assert!(layout.move_item(exec, ToolbarItemId::ExecBatch, Step::Prev));
        let group = layout.group_by_id(exec).expect("执行组必在");
        assert_eq!(group.items.len(), 6, "组内移动不改变成员数");
        assert_eq!(group.index_of(ToolbarItemId::ExecBatch), Some(2));
        // 组数不变：项不会跨组
        assert_eq!(layout.group_count(), 9);
    }

    #[test]
    fn moving_a_group_swaps_with_its_neighbor() {
        let mut layout = ToolbarLayout::default_layout();
        let analyze = layout.groups(Side::Primary)[2].id;
        assert!(layout.move_node(NodeRef::Group(analyze), Step::Prev));
        assert_eq!(
            layout.groups(Side::Primary)[1].id,
            analyze,
            "分析组换到第二位（书签组仍在最前）"
        );
        // 再往前一次到最前，之后拒绝
        assert!(layout.move_node(NodeRef::Group(analyze), Step::Prev));
        assert_eq!(
            layout.groups(Side::Primary)[0].id,
            analyze,
            "分析组换到最前"
        );
        assert!(
            !layout.move_node(NodeRef::Group(analyze), Step::Prev),
            "已在最前，再往前必失败"
        );
    }

    #[test]
    fn moving_off_the_edge_is_refused() {
        let mut layout = ToolbarLayout::default_layout();
        let Some((exec, _)) = layout.group_of_item(ToolbarItemId::ExecRun) else {
            panic!("执行组必在")
        };
        assert!(
            !layout.move_item(exec, ToolbarItemId::ExecRun, Step::Prev),
            "组内首项不能往前"
        );
        assert!(
            layout.move_item(exec, ToolbarItemId::ExecRun, Step::Next),
            "中间态可以移动"
        );
        let last = layout.groups(Side::Primary)[8].id;
        assert!(
            !layout.move_node_to(NodeRef::Group(last), Edge::Last),
            "已在末位"
        );
    }

    #[test]
    fn collapse_is_keyed_by_group_id() {
        let mut layout = ToolbarLayout::default_layout();
        let exec = layout.groups(Side::Primary)[1].id;
        assert_eq!(layout.toggle_collapsed(exec), Some(true), "折叠上");
        assert!(layout.is_collapsed(exec));
        assert_eq!(
            layout.group_by_id(exec).map(|group| group.items.len()),
            Some(6)
        );
        assert_eq!(layout.toggle_collapsed(exec), Some(false), "再切一次是展开");
        assert!(!layout.is_collapsed(exec));
        assert_eq!(
            layout.group_by_id(exec).map(|group| group.items.len()),
            Some(6),
            "展开不改变组内成员数（折叠只是显示形态）"
        );
        assert_eq!(layout.toggle_collapsed(999), None, "不存在的组");
    }

    #[test]
    fn moving_a_group_keeps_its_members_and_visibility() {
        let mut layout = ToolbarLayout::default_layout();
        let tx = layout.groups(Side::Primary)[3].id;
        assert!(layout.move_node(NodeRef::Group(tx), Step::Prev));
        assert_eq!(layout.group_count(), 9, "换位不得把两组并成一个");
        assert_eq!(
            group_items(&layout, 2),
            vec![
                ToolbarItemId::TxAutoCommit,
                ToolbarItemId::Format,
                ToolbarItemId::History
            ]
        );
        assert_eq!(
            group_items(&layout, 3)[0],
            ToolbarItemId::Explain,
            "被换到后面的是分析组"
        );
        // 换回去即回到默认序（换位可逆）
        assert!(layout.move_node(NodeRef::Group(tx), Step::Next));
        assert_eq!(layout, ToolbarLayout::default_layout());

        // 可见性跟着项走：隐藏项不因换组被翻成可见
        let mut hidden = ToolbarLayout::default_layout();
        let exec = hidden.groups(Side::Primary)[1].id;
        assert!(hidden.move_node(NodeRef::Group(exec), Step::Next));
        assert!(
            !hidden.is_visible(ToolbarItemId::ExecCurrent),
            "隐藏项随组搬到新位置，仍是隐藏"
        );
        assert_eq!(hidden.group_count(), 9, "组数不变");
    }

    #[test]
    fn split_and_merge_reshape_groups() {
        let mut layout = ToolbarLayout::default_layout();
        let exec = layout.groups(Side::Primary)[1].id;
        // 在「执行选中」之后切一刀：执行组前四项留下，后两项成新组
        let new_group = layout
            .split_group_after(exec, ToolbarItemId::ExecSelection)
            .expect("后两项应当能切出来");
        assert_eq!(layout.group_count(), 10);
        assert_eq!(
            group_items(&layout, 1),
            vec![
                ToolbarItemId::ExecRun,
                ToolbarItemId::ExecAll,
                ToolbarItemId::ExecCurrent,
                ToolbarItemId::ExecSelection,
            ]
        );
        assert_eq!(
            group_items(&layout, 2),
            vec![ToolbarItemId::ExecBatch, ToolbarItemId::ExecNewSet],
            "新组紧跟原组"
        );
        assert_eq!(layout.groups(Side::Primary)[2].id, new_group);
        // 再合并回去：成员与顺序都要复原
        assert!(layout.merge_with_next(exec));
        assert_eq!(layout.group_count(), 9);
        assert_eq!(group_items(&layout, 1).len(), 6);
        // 末组不能合并
        let last = layout.groups(Side::Primary)[8].id;
        assert!(!layout.merge_with_next(last), "没有下一个节点");
        // 最后一项后面切不出新组
        assert_eq!(
            layout.split_group_after(last, ToolbarItemId::ToggleLsp),
            None
        );
    }

    #[test]
    fn flip_side_moves_the_whole_node() {
        let mut layout = ToolbarLayout::default_layout();
        let save = layout.groups(Side::Primary)[4].id;
        assert!(layout.flip_side(NodeRef::Group(save)));
        assert_eq!(layout.nodes(Side::Primary).len(), 8);
        assert_eq!(layout.nodes(Side::Secondary).len(), 1);
        assert_eq!(
            layout.side_of(ToolbarItemId::SaveAs),
            Some(Side::Secondary),
            "组内项跟着组换区"
        );
        assert_eq!(
            layout.group_by_id(save).map(|group| group.items.len()),
            Some(3),
            "组 id 与成员不变"
        );
    }

    #[test]
    fn reset_restores_the_factory_layout() {
        let mut layout = ToolbarLayout::default_layout();
        let first = layout.groups(Side::Primary)[0].id;
        layout.flip_side(NodeRef::Group(first));
        layout.set_visible(ToolbarItemId::ExecAll, false);
        let save = layout.groups(Side::Primary)[3].id;
        layout.toggle_collapsed(save);
        layout.reset();
        assert_eq!(
            layout,
            ToolbarLayout::default_layout(),
            "重置必须回到出厂布局"
        );
        assert!(layout.nodes(Side::Secondary).is_empty(), "副槽清空");
    }

    #[test]
    fn catalog_covers_every_item_exactly_once() {
        let layout = ToolbarLayout::default_layout();
        assert!(catalog_is_complete(&layout));
        // 目录完整性只看"每一项都在布局里"，与可见性无关；不可隐藏项拒绝隐藏也不改变它
        let mut changed = ToolbarLayout::default_layout();
        assert!(
            !changed.set_visible(ToolbarItemId::ExecRun, false),
            "主按钮拒绝隐藏"
        );
        assert!(catalog_is_complete(&changed));
    }

    #[test]
    fn the_editor_only_uses_the_primary_slot() {
        // 副槽为空时不写第二段
        let code = ToolbarLayout::default_layout().encode();
        assert_eq!(code.matches(';').count(), 0, "无副槽：{code}");
        assert!(
            ToolbarLayout::default_layout()
                .nodes(Side::Secondary)
                .is_empty(),
            "编辑器工具栏没有右区"
        );
    }
}
