// 责任: 工具栏自定义布局的纯数据模型——有序槽位（项 / 竖线分隔符）、组投影、可见性、折叠、
// 单项与整组移动、分隔符增删移动，以及会话落盘用的稳定编码串（`encode` / `decode`）。
// 本模块只回答"这块布局现在长什么样、改成什么样子"：不依赖图标与主题（那是 ui 的事），
// 不碰渲染与点击，也不读存储。
//
// 不拆理由: 编码/解码、组投影、移动三条规则互为约束——解码必须按组投影校验折叠键、移动必须按
// 槽位区间整段搬运、编码必须与解码严格互逆；拆成两个文件会让校验规则各写一份、还多一层
// 可见性。文件规模由行为合同撑起（每个改动方法都配一条反向用例）。
//
// 组 = 分隔符界定的连续段（原 `support/toolbar` 的口径）：连续的 `Item` 段构成一个组，
// 分隔符归前一段尾、在自定义面板里显示为「┃ 竖线分隔符」行。
//
// 目录口径（2026-12-08 扩到全量）：**工具栏上除了最左的模式控件，凡是一颗命令按钮都在目录里**
// ——执行簇、静态分析、视图动作，以及此前不进自定义范围的「书签 / 函数手册（原固定前置）」与
// 「保存 / 另存为 / 打开 / 注释 / 运行脚本 / 解释计划 / 导出结果 / 语言服务（原固定段）」。
// 也就是说，用户在 `···` 面板里能排、能藏的就是他眼睛看到的全部命令按钮；只有模式控件
// （`chrome::mode_picker`，是控件不是命令）和右对齐簇（通道 / 连接 / 只读锁，是会话状态显示）
// 仍不参与本模型。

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

    /// 面板里的显示名（与工具栏按钮文案一致）
    pub fn label(self) -> &'static str {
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

    /// 默认可见性：执行簇默认只显示「执行 + 全部运行」；其余常驻——密度靠自定义面板调节，
    /// 不靠默认隐藏
    ///
    /// 事务开关（`TxAutoCommit`）显示名是「事务」而不是旧栈的「自动提交」：刀 9 落成的是
    /// **手动事务**（点一下 BEGIN、再点 COMMIT），不是 `SET autocommit` 的开关，沿用旧名会误导。
    pub fn visible_by_default(self) -> bool {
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
    pub fn fixed_visible(self) -> bool {
        matches!(self, Self::ExecRun)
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
}

/// 布局槽位：一项 或 一条竖线分隔符
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolbarSlot {
    Item { id: ToolbarItemId, visible: bool },
    Separator,
}

/// 投影出的一个组（= 分隔符界定的连续段）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolbarGroup {
    /// 组头（组内第一个项；折叠状态的键）
    pub head: ToolbarItemId,
    /// 组内全部项（含隐藏，按布局顺序）
    pub items: Vec<ToolbarItemId>,
    /// 本段尾部是否有竖线分隔符（有则面板显示「┃ 竖线分隔符」行）
    pub tail_separator: bool,
}

impl ToolbarGroup {
    /// 组内**可见**的项（工具栏渲染与折叠 ▾ 菜单都按它来）
    pub fn visible_items(&self, layout: &ToolbarLayout) -> Vec<ToolbarItemId> {
        self.items
            .iter()
            .copied()
            .filter(|id| layout.is_visible(*id))
            .collect()
    }
}

/// 移动方向（面板 ↑ = 左移 / 上移，↓ = 右移 / 下移）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoveDir {
    Left,
    Right,
}

/// 工具栏布局（权威状态；渲染是纯读路径，改动走事件路径）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolbarLayout {
    /// 左区有序槽位（可排序 / 可折叠；右对齐簇不在此）
    left: Vec<ToolbarSlot>,
    /// 折叠的组：按组头项记
    folded: Vec<ToolbarItemId>,
}

impl Default for ToolbarLayout {
    fn default() -> Self {
        Self::default_layout()
    }
}

impl ToolbarLayout {
    /// 默认布局（保持本刀之前的**视觉顺序与可见性**，只是把原先不参与自定义的两簇收进布局）
    ///
    /// `[书签, 函数手册] │ [执行, 全部运行, 执行当前语句, 执行选区, 批量执行, 新结果集] │
    /// [执行计划, 方言转换, 模板, 血缘, 资源] │ [事务, 格式化, 历史] │ [保存, 另存为, 打开] │
    /// [切换注释] │ [运行脚本, 解释计划] │ [导出结果] │ [语言服务]`
    ///
    /// 执行簇默认只显示「执行 + 全部运行 + 新结果集」，中三格隐藏；其余全部常驻。
    /// 段数 = 9 → 分隔符 8 条（每条分隔符切出一段，面板与工具栏共用这份投影）。
    pub fn default_layout() -> Self {
        let item = |id, visible| ToolbarSlot::Item { id, visible };
        Self {
            left: vec![
                item(ToolbarItemId::ToggleBookmark, true),
                item(ToolbarItemId::FunctionManual, true),
                ToolbarSlot::Separator,
                item(ToolbarItemId::ExecRun, true),
                item(ToolbarItemId::ExecAll, true),
                item(ToolbarItemId::ExecCurrent, false),
                item(ToolbarItemId::ExecSelection, false),
                item(ToolbarItemId::ExecBatch, false),
                item(ToolbarItemId::ExecNewSet, true),
                ToolbarSlot::Separator,
                item(ToolbarItemId::Explain, true),
                item(ToolbarItemId::Translate, true),
                item(ToolbarItemId::Template, true),
                item(ToolbarItemId::Lineage, true),
                item(ToolbarItemId::Resources, true),
                ToolbarSlot::Separator,
                item(ToolbarItemId::TxAutoCommit, true),
                item(ToolbarItemId::Format, true),
                item(ToolbarItemId::History, true),
                ToolbarSlot::Separator,
                item(ToolbarItemId::Save, true),
                item(ToolbarItemId::SaveAs, true),
                item(ToolbarItemId::Open, true),
                ToolbarSlot::Separator,
                item(ToolbarItemId::ToggleComment, true),
                ToolbarSlot::Separator,
                item(ToolbarItemId::RunScript, true),
                item(ToolbarItemId::Plan, true),
                ToolbarSlot::Separator,
                item(ToolbarItemId::ExportResult, true),
                ToolbarSlot::Separator,
                item(ToolbarItemId::ToggleLsp, true),
            ],
            folded: Vec::new(),
        }
    }

    /// 默认布局里竖线分隔符的条数（`has_extra_separator` 的基线，随默认布局一起变）
    pub fn default_separator_count() -> usize {
        Self::default_layout()
            .separator_positions()
            .len()
    }

    /// 投影组列表（组 = 连续项段；分隔符归前一段尾；前导 / 连续分隔符不产生空组）
    ///
    /// 纯函数：渲染与自定义面板共用同一份投影。
    pub fn groups(&self) -> Vec<ToolbarGroup> {
        let mut groups: Vec<ToolbarGroup> = Vec::new();
        let mut current: Vec<ToolbarItemId> = Vec::new();
        for slot in &self.left {
            match slot {
                ToolbarSlot::Item { id, .. } => current.push(*id),
                ToolbarSlot::Separator => {
                    if !current.is_empty() {
                        groups.push(ToolbarGroup {
                            head: current[0],
                            items: std::mem::take(&mut current),
                            tail_separator: true,
                        });
                    }
                }
            }
        }
        if !current.is_empty() {
            groups.push(ToolbarGroup {
                head: current[0],
                items: current,
                tail_separator: false,
            });
        }
        groups
    }

    /// 某组头对应的组（面板与折叠操作按组头定位）
    pub fn group_of(&self, head: ToolbarItemId) -> Option<ToolbarGroup> {
        self.groups().into_iter().find(|group| group.head == head)
    }

    /// 某项当前是否可见（隐藏项不渲染，但仍在组里、可在面板重开）
    ///
    /// 不在布局里的项按"可见"处理：目录是唯一真相，布局只是排布。
    pub fn is_visible(&self, id: ToolbarItemId) -> bool {
        self.left
            .iter()
            .find_map(|slot| match slot {
                ToolbarSlot::Item {
                    id: slot_id,
                    visible,
                } if *slot_id == id => Some(*visible),
                _ => None,
            })
            .unwrap_or(true)
    }

    /// 某组当前是否折叠（折叠 = 只显示首组件 + ▾）
    pub fn is_collapsed(&self, head: ToolbarItemId) -> bool {
        self.folded.contains(&head)
    }

    /// 切换可见性；返回是否真的变了（`false` = 该项不可隐藏 / 本就不在该状态）
    pub fn set_visible(&mut self, id: ToolbarItemId, on: bool) -> bool {
        if id.fixed_visible() && !on {
            return false;
        }
        let mut changed = false;
        for slot in &mut self.left {
            if let ToolbarSlot::Item {
                id: slot_id,
                visible,
            } = slot
                && *slot_id == id && *visible != on {
                    *visible = on;
                    changed = true;
                }
        }
        changed
    }

    /// 切换折叠状态；返回折叠后是否为「折叠」（`true` = 刚折叠上）
    pub fn toggle_collapsed(&mut self, head: ToolbarItemId) -> bool {
        if let Some(pos) = self.folded.iter().position(|key| *key == head) {
            self.folded.remove(pos);
            false
        } else {
            self.folded.push(head);
            true
        }
    }

    /// 组内成员数量（折叠 ▾ 菜单只在成员 ≥ 2 时有意义）
    pub fn group_member_count(&self, head: ToolbarItemId) -> usize {
        self.group_of(head).map(|group| group.items.len()).unwrap_or(0)
    }

    /// 移动单个项（可跨组：跨过分隔符后自然形成新组）
    ///
    /// 返回是否真的移动了（`false` = 已在边缘）。
    pub fn move_item(&mut self, id: ToolbarItemId, dir: MoveDir) -> bool {
        let Some(pos) = self.position_of(id) else {
            return false;
        };
        let (a, b) = match dir {
            MoveDir::Left if pos > 0 => (pos - 1, pos),
            MoveDir::Right if pos + 1 < self.left.len() => (pos, pos + 1),
            _ => return false,
        };
        self.left.swap(a, b);
        true
    }

    /// 整体移动一个组（与相邻组整体交换）
    ///
    /// 两组的**内容整体换位**（`Item` 连同各自的可见性一起搬），组边界仍由一条分隔符界定。
    /// 两组项数不等时不能按槽位逐格对调：短组会被多出的邻居项挤满（末组左移后 5 项的中间组
    /// 只剩 3 项位，另 2 项原地留下 → 组头变了但成员是两组的拼盘）。故按「新顺序整段重填」：
    /// 向左 = 本组、分隔符、邻组；向右 = 邻组、分隔符、本组。分隔符随新的前段长度落位，
    /// 而不是跟着组一起搬——跟组搬会让两条分隔符相邻、两组并成一个（面板上表现为「组消失」）。
    pub fn move_group(&mut self, head: ToolbarItemId, dir: MoveDir) -> bool {
        let groups = self.groups();
        let Some(index) = groups.iter().position(|group| group.head == head) else {
            return false;
        };
        let neighbor = match dir {
            MoveDir::Left if index > 0 => index - 1,
            MoveDir::Right if index + 1 < groups.len() => index + 1,
            _ => return false,
        };
        let mine_pos: Vec<usize> = groups[index]
            .items
            .iter()
            .filter_map(|id| self.position_of(*id))
            .collect();
        let theirs_pos: Vec<usize> = groups[neighbor]
            .items
            .iter()
            .filter_map(|id| self.position_of(*id))
            .collect();
        if mine_pos.len() != groups[index].items.len()
            || theirs_pos.len() != groups[neighbor].items.len()
        {
            return false;
        }
        let mut lo = usize::MAX;
        let mut hi = 0usize;
        for pos in mine_pos.iter().chain(theirs_pos.iter()) {
            lo = lo.min(*pos);
            hi = hi.max(*pos);
        }
        if lo == usize::MAX {
            return false;
        }
        // 两组区间里必须恰好一条分隔符（多了说明用户在别处加了线，逐段重填会错位）
        let separators: Vec<usize> = (lo..=hi)
            .filter(|pos| matches!(self.left[*pos], ToolbarSlot::Separator))
            .collect();
        let [sep_pos] = separators.as_slice() else {
            return false;
        };
        let sep_pos = *sep_pos;
        let mine: Vec<ToolbarSlot> = mine_pos.iter().map(|pos| self.left[*pos].clone()).collect();
        let theirs: Vec<ToolbarSlot> =
            theirs_pos.iter().map(|pos| self.left[*pos].clone()).collect();
        let (before, after) = match dir {
            MoveDir::Left => (mine, theirs),
            MoveDir::Right => (theirs, mine),
        };
        let mut slots: Vec<ToolbarSlot> = Vec::with_capacity(hi - lo + 1);
        slots.extend(before);
        slots.push(self.left[sep_pos].clone());
        slots.extend(after);
        for (offset, slot) in slots.into_iter().enumerate() {
            self.left[lo + offset] = slot;
        }
        true
    }

    /// 是否有「新增」的竖线分隔符（默认布局之外、由用户在自定义面板加的）
    pub fn has_extra_separator(&self) -> bool {
        self.separator_positions().len() > Self::default_separator_count()
    }

    /// 在左区末尾加一条竖线分隔符（之后用 [`Self::move_separator`] 移到想切开的位置）
    pub fn insert_separator(&mut self) {
        self.left.push(ToolbarSlot::Separator);
    }

    /// 移动一条竖线分隔符（与相邻槽位交换，跨过一项即改变组边界）
    ///
    /// `index` 是它在槽位表里的下标（来自 [`Self::separator_positions`]）。
    pub fn move_separator(&mut self, index: usize, dir: MoveDir) -> bool {
        if index >= self.left.len() || !matches!(self.left[index], ToolbarSlot::Separator) {
            return false;
        }
        let (a, b) = match dir {
            MoveDir::Left if index > 0 => (index - 1, index),
            MoveDir::Right if index + 1 < self.left.len() => (index, index + 1),
            _ => return false,
        };
        self.left.swap(a, b);
        true
    }

    /// 移除某条竖线分隔符；返回是否真的移除了
    pub fn remove_separator(&mut self, index: usize) -> bool {
        if index >= self.left.len() {
            return false;
        }
        if matches!(self.left[index], ToolbarSlot::Separator) {
            self.left.remove(index);
            true
        } else {
            false
        }
    }

    /// 全部竖线分隔符的位置（自定义面板的「┃ 竖线分隔符」行定位用）
    pub fn separator_positions(&self) -> Vec<usize> {
        self.left
            .iter()
            .enumerate()
            .filter_map(|(index, slot)| {
                matches!(slot, ToolbarSlot::Separator).then_some(index)
            })
            .collect()
    }

    /// 重置默认：清折叠、可见性回默认、删掉新增的分隔符
    pub fn reset(&mut self) {
        *self = Self::default_layout();
    }

    /// 编码为稳定字符串（会话持久化用：存进 `editor_contexts` 的 TEXT 列）
    ///
    /// 格式（人可读、可手改）：槽位用 `,` 连接——可见项写名字、隐藏项写 `~名字`、分隔符写 `|`；
    /// 有折叠时追加 `;` + 逗号连接的组头名字。不依赖 serde，往返见 [`Self::decode`]。
    pub fn encode(&self) -> String {
        let mut out: Vec<String> = Vec::new();
        for slot in &self.left {
            match slot {
                ToolbarSlot::Item { id, visible } => {
                    let tag = if *visible { "" } else { "~" };
                    out.push(format!("{tag}{}", id.code()));
                }
                ToolbarSlot::Separator => out.push("|".to_string()),
            }
        }
        if self.folded.is_empty() {
            return out.join(",");
        }
        // 折叠段直接拼接（不能当槽位 join，否则 `,;` 会在解码的槽位段尾留下空 token）
        let heads: Vec<&str> = self.folded.iter().map(|id| id.code()).collect();
        format!("{};{}", out.join(","), heads.join(","))
    }

    /// 从 [`Self::encode`] 的字符串解码；未知名字 / 重复项 / 空串一律回 `None`（调用方保持默认）
    ///
    /// 校验：未知名字 / 空串 / 重复项 = 坏数据。分隔符位置宽松（前导 / 尾部 / 连续都接受，与
    /// [`Self::groups`] 忽略空段的投影一致）；旧会话没这列 → 调用方传 `None`，不覆盖默认。
    ///
    /// **缺项按旧版本布局处理**（`ToolbarItemId::ALL` 扩过项之后的老编码串）：缺的那些项按目录
    /// 顺序补在末尾、可见性取 `visible_by_default`。这样升级只让新按钮出现在尾部，用户原先排过的
    /// 顺序 / 可见性 / 分组一条都不丢——早先"缺项即整份作废、静默退回出厂序"会把用户排布抹掉。
    pub fn decode(code: &str) -> Option<Self> {
        let (slots_part, folded_part) = match code.split_once(';') {
            Some((left, right)) => (left, Some(right)),
            None => (code, None),
        };
        if slots_part.is_empty() {
            return None;
        }

        let mut left: Vec<ToolbarSlot> = Vec::new();
        let mut seen: Vec<ToolbarItemId> = Vec::new();
        for token in slots_part.split(',') {
            if token == "|" {
                left.push(ToolbarSlot::Separator);
                continue;
            }
            let (hidden, name) = match token.strip_prefix('~') {
                Some(rest) => (true, rest),
                None => (false, token),
            };
            let id = ToolbarItemId::from_code(name)?;
            if seen.contains(&id) {
                return None; // 重复项
            }
            seen.push(id);
            left.push(ToolbarSlot::Item {
                id,
                visible: !hidden,
            });
        }
        // 缺项 = 目录扩过项之后的旧编码串：按目录顺序补在末尾（分组由末尾是否已有分隔符自然决定）
        for id in ToolbarItemId::ALL {
            if !seen.contains(id) {
                seen.push(*id);
                left.push(ToolbarSlot::Item {
                    id: *id,
                    visible: id.visible_by_default(),
                });
            }
        }

        let mut folded: Vec<ToolbarItemId> = Vec::new();
        if let Some(part) = folded_part {
            // 折叠键是组头：先按已解码的布局投影组，只收真实组头（脏键不产生布局差异）
            let projection = Self {
                left: left.clone(),
                folded: Vec::new(),
            };
            let heads: Vec<ToolbarItemId> =
                projection.groups().into_iter().map(|group| group.head).collect();
            for name in part.split(',').filter(|part| !part.is_empty()) {
                let id = ToolbarItemId::from_code(name)?;
                if heads.contains(&id) && !folded.contains(&id) {
                    folded.push(id);
                }
            }
        }

        Some(Self { left, folded })
    }

    /// 某项在槽位表里的下标
    fn position_of(&self, id: ToolbarItemId) -> Option<usize> {
        self.left.iter().position(|slot| match slot {
            ToolbarSlot::Item { id: slot_id, .. } => *slot_id == id,
            ToolbarSlot::Separator => false,
        })
    }
}

/// 目录完整性：目录里每一项都在布局里（缺项 = 布局不是从这份目录来的）
pub fn catalog_is_complete(layout: &ToolbarLayout) -> bool {
    ToolbarItemId::ALL
        .iter()
        .all(|id| layout.position_of(*id).is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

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
        // 组头即视觉顺序：原固定前置（书签 / 函数手册）在最前，随后是原三段，
        // 再往后是原固定段的五组（文件 / 注释 / 脚本 / 导出 / 语言服务）
        let heads: Vec<ToolbarItemId> = layout.groups().iter().map(|group| group.head).collect();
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
            "默认九段 = 原固定前置 + 原布局三段 + 原固定段五组"
        );
        assert_eq!(
            layout.separator_positions(),
            vec![2, 9, 15, 19, 23, 25, 28, 30],
            "九段之间八条分隔符"
        );
        assert!(!layout.has_extra_separator(), "默认没有新增分隔符");
        assert!(catalog_is_complete(&layout), "目录 24 项全部落位");
    }

    #[test]
    fn default_layout_round_trips_through_its_code() {
        let layout = ToolbarLayout::default_layout();
        let code = layout.encode();
        assert_eq!(ToolbarLayout::decode(&code).as_ref(), Some(&layout), "往返必须完全一致");
    }

    #[test]
    fn a_customized_layout_round_trips_through_its_code() {
        let mut layout = ToolbarLayout::default_layout();
        assert!(layout.set_visible(ToolbarItemId::ExecBatch, true));
        assert!(layout.move_item(ToolbarItemId::ExecBatch, MoveDir::Left));
        assert!(layout.move_group(ToolbarItemId::Explain, MoveDir::Left));
        assert!(layout.toggle_collapsed(ToolbarItemId::ExecRun));
        let code = layout.encode();
        let Some(decoded) = ToolbarLayout::decode(&code) else {
            panic!("自定义布局必须能解码")
        };
        assert_eq!(decoded, layout, "顺序 / 可见性 / 折叠全都要往返");
    }

    #[test]
    fn decode_rejects_bad_data() {
        assert_eq!(ToolbarLayout::decode(""), None, "空串");
        assert_eq!(
            ToolbarLayout::decode("ExecRun,ExecRun|"), None,
            "重复项"
        );
        assert_eq!(
            ToolbarLayout::decode("NotAnItem,ExecAll"), None,
            "未知名字"
        );
    }

    #[test]
    fn decode_pads_a_layout_that_predates_the_wider_catalog() {
        // 目录从 14 项扩到 24 项之前落的编码串：认得的项原样保留，缺的按目录顺序补在末尾
        // 槽位用 `,` 连接、分隔符自己占一个 token（`|`），所以竖线两侧都带逗号
        let old = concat!(
            "ExecRun,ExecAll,~ExecCurrent,~ExecSelection,~ExecBatch,ExecNewSet,|,",
            "Explain,Translate,Template,Lineage,Resources,|,",
            "TxAutoCommit,Format,History",
        );
        let Some(decoded) = ToolbarLayout::decode(old) else {
            panic!("旧布局（缺项）必须能解，否则升级会把用户排布抹成出厂序")
        };
        assert!(catalog_is_complete(&decoded), "缺项必须补齐");
        let groups = decoded.groups();
        assert_eq!(groups.len(), 3, "旧两条分隔符切三段，补的项落在末段之后");
        assert_eq!(groups[0].head, ToolbarItemId::ExecRun, "用户排过的组头不动");
        assert_eq!(
            groups[2].items.len(),
            3 + 10,
            "补进来的十项跟在旧末组之后（不新开分隔符）"
        );
        assert!(decoded.is_visible(ToolbarItemId::Save), "补的项按默认可见性落位");
        assert!(
            !decoded.is_visible(ToolbarItemId::ExecCurrent),
            "旧隐藏态原样保留（不得被默认值翻成可见）"
        );
    }

    #[test]
    fn decode_drops_folded_keys_that_are_not_group_heads() {
        // `ExecAll` 不是组头（组头是 `ExecRun`），脏键不该产生折叠状态
        let code = format!("{};ExecAll", ToolbarLayout::default_layout().encode());
        let Some(decoded) = ToolbarLayout::decode(&code) else {
            panic!("槽位合法就能解码")
        };
        assert!(!decoded.is_collapsed(ToolbarItemId::ExecAll), "非组头键必须丢弃");
        assert!(!decoded.is_collapsed(ToolbarItemId::ExecRun), "没给组头就不折叠");
    }

    #[test]
    fn exec_run_cannot_be_hidden() {
        let mut layout = ToolbarLayout::default_layout();
        assert!(!layout.set_visible(ToolbarItemId::ExecRun, false), "主按钮不可隐藏");
        assert!(layout.is_visible(ToolbarItemId::ExecRun), "拒绝之后仍可见");
        assert!(layout.set_visible(ToolbarItemId::ExecAll, false), "其它项可隐藏");
        assert!(!layout.is_visible(ToolbarItemId::ExecAll));
    }

    #[test]
    fn hidden_items_stay_in_the_group() {
        let mut layout = ToolbarLayout::default_layout();
        assert!(layout.set_visible(ToolbarItemId::ExecAll, false));
        let Some(group) = layout.group_of(ToolbarItemId::ExecRun) else {
            panic!("执行组必在")
        };
        assert_eq!(group.items.len(), 6, "隐藏项仍在组里（只是不渲染）");
        assert_eq!(group.visible_items(&layout), vec![ToolbarItemId::ExecRun, ToolbarItemId::ExecNewSet]);
    }

    #[test]
    fn moving_an_item_across_a_separator_reshapes_groups() {
        let mut layout = ToolbarLayout::default_layout();
        // 执行批量连推三次：越过「新结果集」一项、再跨过分隔符，落到分析组里
        for _ in 0..3 {
            assert!(layout.move_item(ToolbarItemId::ExecBatch, MoveDir::Right));
        }
        let groups = layout.groups();
        assert_eq!(groups.len(), 9, "分隔符数量没变，组数就不变");
        assert_eq!(groups[1].items.len(), 5, "执行组少一项（执行批量已跨过分隔符）");
        assert_eq!(groups[2].items.len(), 6, "分析组多一项（原五项，接过执行批量）");
        assert!(groups[2].items.contains(&ToolbarItemId::ExecBatch), "跨组后归属分析组");
    }

    #[test]
    fn moving_a_group_swaps_with_its_neighbor() {
        let mut layout = ToolbarLayout::default_layout();
        assert!(layout.move_group(ToolbarItemId::Explain, MoveDir::Left));
        let groups = layout.groups();
        assert_eq!(groups[1].head, ToolbarItemId::Explain, "分析组换到第二位（书签组仍在最前）");
        assert_eq!(groups[2].head, ToolbarItemId::ExecRun, "执行组退到第三");
        // 还能再左移一次挤掉书签组；到了最前才拒绝
        assert!(layout.move_group(ToolbarItemId::Explain, MoveDir::Left));
        assert_eq!(layout.groups()[0].head, ToolbarItemId::Explain, "分析组换到最前");
        assert!(!layout.move_group(ToolbarItemId::Explain, MoveDir::Left), "已在最左，再左移必失败");
    }

    #[test]
    fn moving_off_the_edge_is_refused() {
        let mut layout = ToolbarLayout::default_layout();
        assert!(!layout.move_item(ToolbarItemId::ToggleBookmark, MoveDir::Left), "首项不能左移");
        assert!(!layout.move_item(ToolbarItemId::ToggleLsp, MoveDir::Right), "末项不能右移");
        assert!(
            layout.move_item(ToolbarItemId::ExecRun, MoveDir::Right),
            "中间态可以移动"
        );
    }

    #[test]
    fn collapse_is_keyed_by_group_head() {
        let mut layout = ToolbarLayout::default_layout();
        assert!(layout.toggle_collapsed(ToolbarItemId::ExecRun), "折叠上");
        assert!(layout.is_collapsed(ToolbarItemId::ExecRun));
        assert_eq!(layout.group_member_count(ToolbarItemId::ExecRun), 6);
        assert!(!layout.toggle_collapsed(ToolbarItemId::ExecRun), "再切一次是展开");
        assert!(!layout.is_collapsed(ToolbarItemId::ExecRun));
        assert_eq!(
            layout.group_member_count(ToolbarItemId::ExecRun),
            6,
            "展开不改变组内成员数（折叠只是显示形态）"
        );
    }

    #[test]
    fn moving_a_group_swaps_items_and_keeps_both_boundaries() {
        let mut layout = ToolbarLayout::default_layout();
        assert!(layout.move_group(ToolbarItemId::TxAutoCommit, MoveDir::Left));
        let groups = layout.groups();
        assert_eq!(groups.len(), 9, "换位不得把两组并成一个");
        assert_eq!(groups[2].head, ToolbarItemId::TxAutoCommit);
        assert_eq!(
            groups[2].items,
            vec![
                ToolbarItemId::TxAutoCommit,
                ToolbarItemId::Format,
                ToolbarItemId::History
            ]
        );
        assert!(groups[2].tail_separator, "分隔符留在原处，仍是这一组的尾");
        assert_eq!(groups[3].head, ToolbarItemId::Explain);
        assert_eq!(
            groups[3].items,
            vec![
                ToolbarItemId::Explain,
                ToolbarItemId::Translate,
                ToolbarItemId::Template,
                ToolbarItemId::Lineage,
                ToolbarItemId::Resources
            ]
        );
        // 右移回来即回到默认序（换位可逆）
        assert!(layout.move_group(ToolbarItemId::TxAutoCommit, MoveDir::Right));
        assert_eq!(layout, ToolbarLayout::default_layout());

        // 可见性跟着项走：隐藏项不因换组被翻成可见
        let mut hidden = ToolbarLayout::default_layout();
        assert!(hidden.move_group(ToolbarItemId::ExecRun, MoveDir::Right));
        assert!(
            !hidden.is_visible(ToolbarItemId::ExecCurrent),
            "隐藏项随项搬到新组，仍是隐藏"
        );
        assert_eq!(hidden.groups().len(), 9, "组数不变");
    }

    #[test]
    fn separators_can_be_added_removed_and_reset() {
        let mut layout = ToolbarLayout::default_layout();
        let default_count = ToolbarLayout::default_separator_count();
        assert_eq!(default_count, 8, "默认九段八线");
        layout.insert_separator();
        assert!(layout.has_extra_separator(), "新增一条后比默认多一条");
        let positions = layout.separator_positions();
        assert_eq!(positions.len(), default_count + 1);
        let Some(&last) = positions.last() else {
            panic!("至少一条")
        };
        assert!(layout.move_separator(last, MoveDir::Left), "末尾分隔符可以左移");
        assert!(layout.remove_separator(last - 1), "移位后原位置就是分隔符");
        assert!(!layout.has_extra_separator(), "删掉后回到默认条数");
        layout.insert_separator();
        layout.toggle_collapsed(ToolbarItemId::ExecRun);
        layout.reset();
        assert_eq!(layout, ToolbarLayout::default_layout(), "重置必须回到出厂布局");
    }

    #[test]
    fn moving_a_separator_changes_the_group_boundaries() {
        let mut layout = ToolbarLayout::default_layout();
        let Some(&index) = layout.separator_positions().last() else {
            panic!("至少一条")
        };
        // 末线原来卡在「导出结果」与「语言服务」之间；左移一格后两项并进同一段
        assert!(layout.move_separator(index, MoveDir::Left), "分隔符可以左移");
        let groups = layout.groups();
        assert_eq!(groups.len(), 8, "两条单项目段并成一段");
        let Some(last) = groups.last() else {
            panic!("至少一段")
        };
        assert_eq!(
            last.items,
            vec![ToolbarItemId::ExportResult, ToolbarItemId::ToggleLsp],
            "导出结果与语言服务现在同段"
        );

    }

    #[test]
    fn catalog_covers_every_item_exactly_once() {
        let layout = ToolbarLayout::default_layout();
        assert!(catalog_is_complete(&layout));
        // 目录完整性只看"每一项都在布局里"，与可见性无关；不可隐藏项拒绝隐藏也不改变它
        let mut changed = ToolbarLayout::default_layout();
        assert!(!changed.set_visible(ToolbarItemId::ExecRun, false), "主按钮拒绝隐藏");
        assert!(catalog_is_complete(&changed));
    }
}
