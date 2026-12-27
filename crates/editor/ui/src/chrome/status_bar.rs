// 责任: 面板状态栏的内容模型——左（文档）中（执行器 / 语言服务 / 审计徽标）右（光标 / 选区 / 语言 / 诊断）三段文案，
// 每段带语义色调；渲染侧只用 `status_bar::StatusBar` 摆位，本层不碰组件。
//
// 边界：文案全部由入参现算（标题、脏点、只读、文档形状、执行器种类、语言服务标签、审计徽标、光标、
// 选区数、语言名、诊断摘要），本层不持有面板状态、不读 store、不查注册表——换来状态栏可在单测里
// 逐条钉文案，且"同一状态只出一种文案"。
//
// 不拆理由: 三段（左 / 中 / 右）共享同一套 `Slot` / `Tone` / `Segment` 原语与同一份 `Input`；
// 拆文件就要么把这三个原语提成第三处公共模块（多一层 import），要么让两半各自重导出类型，
// 都是为行数而拆、不为责任而拆。真正"按屏"的切分已经在外面：摆位在 `panel/view/status.rs`，
// 弹层在 `chrome/status_popup.rs`。

use editor_model::channel::ExecChannel;
use editor_model::doc::FileFormat;
use editor_model::hidden::{HiddenKind, HiddenSet};
use editor_model::indent::IndentRules;
use editor_model::limits::FileTier;
use editor_model::readonly::ReadOnly;
use editor_model::session::BackendKind;
use editor_model::spec::Shape;
use gpui_kit::assets::IconName;

use crate::body::diagnostics::Summary as DiagSummary;

/// 状态栏三段
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slot {
    Left,
    Center,
    Right,
}

/// 语义色调（渲染侧映射到主题色：`Normal` → foreground，`Muted` → muted_foreground，
/// `Success` → success，`Warning` → warning，`Danger` → danger）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Normal,
    Muted,
    Success,
    Warning,
    Danger,
    /// 进行中的事实（"第 N 格执行中"）：不是结果、不是错误，也不该淡成 mute
    Info,
}

/// 一段文案
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Segment {
    pub slot: Slot,
    pub text: String,
    pub tone: Tone,
    /// 这一段是不是**可点**的入口（`None` = 纯文案）
    ///
    /// 模型只说"这里是哪种交互"，不持有实体也不画控件：点击落到哪里由视图层决定
    /// （语言段 → 语言选择器），文案层仍然可以逐条钉字符串单测。
    pub action: Option<SegmentAction>,
    /// 徽标图标（`None` = 纯文字数据徽标）
    ///
    /// 旧栈 `right_badges` 的口径：语义徽标（只读 / 连接只读）带图标，数据徽标
    /// （定位 / 缩进 / 大小）纯文字。模型只给图标名，不碰组件。
    pub icon: Option<IconName>,
    /// 要不要画成 chip（危险色底块；旧栈左段的 `PROD` 标记）
    pub chip: bool,
}

/// 段上的交互种类（渲染侧按它换控件，模型层不关心控件长什么样）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SegmentAction {
    /// 语言段：点开语言选择器（切当前文档的解读语言）
    PickLanguage,
    /// 方言段：点开方言选择器（A2：切 `sql` 语言下的写法）
    PickDialect,
    /// 缩进段：点开缩进选择器（空格宽度 / 制表符）
    PickIndent,
    /// 编码段：点开编码菜单（`Reopen with Encoding` / `Save with Encoding`）
    PickEncoding,
    /// 行尾段：点开行尾选择器（LF / CRLF）
    PickNewline,
    /// 文件大小段：点开「文件信息」详情（磁盘大小 / 字节数 / 总行数）
    FileInfo,
    /// 行列段：点开「转到行列」输入框（VSCode 同形态）
    GotoPosition,
    /// 选中统计段：点开选区详情（起止行列 + 行数 / 字符数）
    SelectionStat,
    /// 光标数段：点开多光标动作（上下加光标 / 只留一个）
    CursorStat,
    /// 不可见字符段：点开显隐配置面板
    PickWhitespace,
    /// 对齐段：点开「对齐」浮层（选中多行，按分隔符把值推到同一列）
    AlignSelection,
    /// 分格段：跳到下一格（分析模式按 `# %%` 切出来的格，末格绕回首格）
    NextCell,
}

impl Segment {
    pub fn new(slot: Slot, text: impl Into<String>, tone: Tone) -> Self {
        Self {
            slot,
            text: text.into(),
            tone,
            action: None,
            icon: None,
            chip: false,
        }
    }

    /// 标成可点段（与文案同格：文字仍是模型给的，控件只换承载方式）
    pub fn with_action(mut self, action: SegmentAction) -> Self {
        self.action = Some(action);
        self
    }

    /// 带图标（语义徽标；数据徽标不调这个）
    pub fn with_icon(mut self, icon: IconName) -> Self {
        self.icon = Some(icon);
        self
    }

    /// 画成 chip（危险色底块）
    pub fn with_chip(mut self) -> Self {
        self.chip = true;
        self
    }
}

/// 光标位置（1 基行列，与编辑器界面习惯一致）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CursorSpot {
    pub line: u32,
    pub column: u32,
}

/// 选中区域的统计（状态栏一格 + 点击弹窗同一份数据）
///
/// 口径（用户裁决）：无选区时整段不出现；`lines` 是覆盖的行数，
/// `longest_line_chars` 是选区内**最长一行**的字符数（单行选区即选区字符数），
/// `chars` 是选区字符数（含区间内换行）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SelectionStat {
    /// 起点（1 基行列；编辑器方向的起点，不是文档方向）
    pub start: CursorSpot,
    /// 终点（1 基行列）
    pub end: CursorSpot,
    pub lines: u32,
    pub longest_line_chars: u32,
    pub chars: u64,
}

/// 右段"数据徽标"的入参（全 `Option`，缺项不摆）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Badges<'a> {
    /// 文档缩进规则（旧栈 `Tab` / `Spaces: N`；`None` = 内核还没给，不摆）
    pub indent: Option<IndentRules>,
    /// 磁盘字节数（外层只显示它；详情弹窗另算内存字节数与总行数）
    pub disk_bytes: Option<u64>,
    /// 生产环境标记（旧栈左段的危险色 chip；新栈还没有连接环境概念，`None` 不摆）
    pub prod: Option<&'a str>,
}

/// 分格计数（分析模式 `Shape::Cells` 才有；1 基当前格 + 总数）
///
/// 文案只出 `当前/总数`：格是"这一篇文本按 `# %%` 切出来的第几段"，
/// 不在这里拼"单元格 2/7"——形状段已经说了"单元格"，重复两遍是噪声。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CellCount {
    pub index: usize,
    pub total: usize,
    /// 正在跑的那一格（1 基；`None` = 本文件此刻没有格在跑）
    ///
    /// 与 `index` 是两件事：用户可以一边等结果一边把光标挪走，所以"执行中"必须
    /// 按**格号**如实报，不能挂在 `2/7` 上冒充光标所在格。
    pub running: Option<usize>,
    /// 「全部运行」的进度（`None` = 没在跑、也没刚停下的一批）
    pub run: Option<CellRun>,
}

/// 一批「全部运行」跑到哪了（数字由宿主格账给，本层只拼字）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CellRun {
    /// 已收终态的格数（失败也算跑过）
    pub done: usize,
    /// 这一批排了多少格
    pub total: usize,
    /// 提前收尾（失败 / 取消）
    pub stopped: bool,
}

/// 一次渲染的入参（只读，全部由调用方从自家状态搬来）
#[derive(Debug, Clone)]
pub struct Input<'a> {
    /// 文档标题（空串按"未命名"显示）
    pub title: &'a str,
    pub dirty: bool,
    /// 只读锁（四维判据；徽标文案由 `ReadOnly::status_text()` 给，本层不自己拼原因）
    pub lock: ReadOnly,
    /// 文件档位（`Normal` 不显示；大文件 / 超大文件要在状态栏说出来）
    pub tier: FileTier,
    pub shape: Shape,
    /// 分析模式的分格计数（`None` = 非 `Cells` 形态 / 一篇里还没有格，整段不摆）
    pub cells: Option<CellCount>,
    /// 会话绑定的执行器种类（`None` = 未绑定）
    pub exec: Option<BackendKind>,
    /// 执行通道（源库 / 本地加速 / 联邦；`None` = 未绑定执行器，不提通道）
    pub channel: Option<ExecChannel>,
    /// 文档绑定的 schema（`None` = 用连接默认，此时不显示）
    pub schema: Option<&'a str>,
    /// 语言服务状态标签（`None` = 语言服务关闭）
    pub lsp: Option<&'a str>,
    /// 语言服务是否就绪（决定语言服务标签的色调）
    pub lsp_ready: bool,
    /// 审计留痕徽标（`已记入审计` / `已记入审计 · prod`；`None` = 这次执行没写审计）
    ///
    /// 文案是引擎给的成品（C6e）：是否写审计、绑定哪个环境，判据都在引擎侧，本层不另算。
    pub audit: Option<&'a str>,
    pub cursor: Option<CursorSpot>,
    /// 选区/光标个数（多光标 > 1）
    pub selections: usize,
    /// 文档语言在状态栏的展示名（`LangProfile::label` 原文，如 `SQL` / `Python` / `纯文本`）
    ///
    /// 放右段：右段是"这份文档此刻以什么身份被解读"的区（语言 / 诊断），
    /// 与左段的文档身份、中段的执行事实分开；`None` = 语言没注册过，不摆。
    pub language: Option<&'a str>,
    /// 文档方言的展示名（如 `PostgreSQL` / `标准 SQL`；仅 SQL 文档有）
    ///
    /// 放**左段**：它与档位 / 形状同属"这份文档是什么"，与右段的语言是两个轴——
    /// 语言 `sql` 是集合，方言是这个集合下的写法（A2 裁决，共识 §2.3 / §12.6）。
    /// 只有一份可读文案，控件形态由视图层换（`SegmentAction::PickDialect`）。
    pub dialect: Option<&'a str>,
    /// 连接自己的方言展示名（如 `MySQL`；`None` = 没绑连接 / 认不出）
    ///
    /// 与 `dialect`（文档方言）比对用：两者都存在且不同才出一段 `连接 {…}`，
    /// 一致时不占位——一致是常态，常态不该在状态栏里抢位置（共识 §12.3 第 3 项）。
    pub connection_dialect: Option<&'a str>,
    /// 绑定连接是否在事务里（`true` = 已 `BEGIN` 未 `COMMIT`；`false` 不占位）
    ///
    /// 真相在宿主（`ConnectionPort::in_transaction`）；本层只出文案，不判"该不该提"。
    /// 旧栈此段带秒（`TX 已开启 3.4s`），本刀不带秒：秒级刷新要定时 repaint，未接。
    pub in_transaction: bool,
    pub diagnostics: Option<&'a DiagSummary>,
    /// 磁盘文本格式（编码 + 换行）；`None` = 未命名草稿（两格都不摆）
    pub format: Option<FileFormat>,
    /// 选中区域统计；`None` = 无选区（整段不摆，VSCode 同口径）
    pub selection: Option<SelectionStat>,
    /// 右段数据徽标（缩进 / 磁盘大小 / 生产标记；见 [`Badges`]）
    pub badges: Badges<'a>,
    /// 不可见字符显示状态（空白字符 / 九档字符类两类开关）
    ///
    /// 这些开关都是**视图态**（旧栈裁决：不随会话持久化）——所以这里只报"现在开着什么"，
    /// 入口是右段那枚 ¶ 图标（点开是逐行开关的面板），判据在 `body::EditorBody`。
    pub invisibles: Invisibles,
}

/// 不可见字符的显示开关：一行「空格 / 制表符」（内核）+ 九档字符类（换行符 + 八档隐藏字符）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Invisibles {
    /// 显示空白字符（空格 `•` / 制表符 `→`；内核一个布尔管两者）
    pub whitespace: bool,
    /// 标哪几档（换行符 / 零宽 / 特殊空格 / 双向控制 / 控制字符…）
    pub hidden: HiddenSet,
}

impl Invisibles {
    /// 状态栏文案（¶ 图标入口下只做 a11y / tooltip / 测试读口）：关写 `不可见`，开着说出开到哪一步
    pub fn label(self) -> String {
        let hidden = self.hidden.count();
        let all = HiddenKind::COUNT;
        match (self.whitespace, hidden) {
            (false, 0) => "不可见".to_string(),
            (true, 0) => "不可见 · 空白".to_string(),
            (false, n) if n == all => "不可见 · 全部".to_string(),
            (true, n) if n == all => "不可见 · 空白 + 全部".to_string(),
            (false, n) => format!("不可见 · 已标 {n}/{all}"),
            (true, n) => format!("不可见 · 空白 + 已标 {n}/{all}"),
        }
    }

    /// 是否至少开了一项（决定图标与色调：开着用正常色、关着用 muted）
    pub fn any(self) -> bool {
        self.whitespace || self.hidden.any()
    }

    /// 开了几档隐藏字符（图标 tooltip 与面板标题用）
    pub fn hidden_count(self) -> usize {
        self.hidden.count()
    }
}

/// 状态栏快照
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusBarModel {
    segments: Vec<Segment>,
}

impl StatusBarModel {
    pub fn segments(&self) -> &[Segment] {
        &self.segments
    }

    /// 某一段的合并文案（段内用 " · " 连接；该段无内容时返回 `None`）
    pub fn text_for(&self, slot: Slot) -> Option<String> {
        let parts: Vec<&str> = self
            .segments
            .iter()
            .filter(|segment| segment.slot == slot)
            .map(|segment| segment.text.as_str())
            .collect();
        if parts.is_empty() {
            None
        } else {
            Some(parts.join(" · "))
        }
    }

    /// 该段里最重的色调（渲染侧按它给整段取色，避免一段内三种颜色）
    pub fn tone_for(&self, slot: Slot) -> Tone {
        let mut heaviest = Tone::Muted;
        for segment in self.segments.iter().filter(|segment| segment.slot == slot) {
            if weight(segment.tone) > weight(heaviest) {
                heaviest = segment.tone;
            }
        }
        heaviest
    }
}

/// 从左到右算状态栏
pub fn build(input: &Input) -> StatusBarModel {
    let mut segments = Vec::new();
    let locked = !input.lock.can_edit();

    // 左：文档身份与改动状态
    let title = if input.title.trim().is_empty() {
        "未命名"
    } else {
        input.title.trim()
    };
    segments.push(Segment::new(
        Slot::Left,
        title.to_string(),
        if locked { Tone::Muted } else { Tone::Normal },
    ));
    if input.dirty {
        // 脏点是内容事实，不随权限变色（只读通常也脏不了，真脏了更要看见）
        segments.push(Segment::new(Slot::Left, "未保存", Tone::Warning));
    }
    // 只读改在**右段**摆徽标（旧栈口径：锁是"此刻状态"，不是文档身份），见下方右段
    if input.tier != FileTier::Normal {
        // 档位是"为什么有些能力不在"的原因：超大文件连内容都没加载，比只读更重
        segments.push(Segment::new(
            Slot::Left,
            input.tier.label().to_string(),
            if input.tier.read_only() {
                Tone::Warning
            } else {
                Tone::Muted
            },
        ));
    }
    segments.push(Segment::new(
        Slot::Left,
        shape_label(input.shape).to_string(),
        Tone::Muted,
    ));
    if let Some(cells) = input.cells {
        // 形状之后的 `2/7`：点一下跳到下一格（末格绕回）。格数是一篇文本按 `# %%`
        // 现切出来的，不是存储事实，所以只报数字、不加"共"字
        segments.push(
            Segment::new(
                Slot::Left,
                format!("{}/{}", cells.index, cells.total),
                Tone::Muted,
            )
            .with_action(SegmentAction::NextCell),
        );
        if let Some(running) = cells.running {
            // 进行中如实点名是哪一格（光标可能在别处）：不写"执行中…"糊过去
            segments.push(Segment::new(
                Slot::Left,
                format!("第 {running} 格执行中"),
                Tone::Info,
            ));
        }
        if let Some(run) = cells.run {
            // 「全部运行」的进度：`done/total` 只数**排进去的格**（说明格不排，不能算进总数），
            // 所以它与前面那个"光标在第几格 / 全篇共几格"是两套数，各摆一段、不合并
            let text = if run.stopped {
                // 停下时把"停"写在同一个段里：两个字跟在数字后，读起来是"跑到这就不跑了"
                format!("已跑 {}/{} · 已停止", run.done, run.total)
            } else {
                format!("已跑 {}/{}", run.done, run.total)
            };
            segments.push(Segment::new(
                Slot::Left,
                text,
                if run.stopped {
                    Tone::Warning
                } else {
                    Tone::Info
                },
            ));
        }
    }
    if let Some(dialect) = input.dialect {
        // 方言紧跟文档形状：它也是"这份东西是什么"，不是"此刻怎么执行"。
        // 可点（切写法），但只改解析口径，不改中段的执行事实
        segments.push(
            Segment::new(Slot::Left, dialect.to_string(), Tone::Muted)
                .with_action(SegmentAction::PickDialect),
        );
    }
    if let Some(prod) = input.badges.prod {
        // 生产环境标记：旧栈是紧跟方言的危险色 chip（「这个引擎 + 这是生产库」连起来读）
        segments.push(Segment::new(Slot::Left, prod.to_string(), Tone::Danger).with_chip());
    }
    if let (Some(document), Some(connection)) = (input.dialect, input.connection_dialect) {
        // 文档写法与连接方言不一致：执行仍按连接方言（方言切换只改解析口径，不改执行），
        // 所以这里只报事实、写成"连接 X"而不是"应为 X"——不提议、不自动改
        if document != connection {
            segments.push(Segment::new(
                Slot::Left,
                format!("连接 {connection}"),
                Tone::Warning,
            ));
        }
    }
    if input.in_transaction {
        // 事务未提交是执行事实里的风险态：紧跟连接段（旧栈 TX 段同位置），用警告色——
        // 它不只是一条信息，还提醒"这些改动还没落盘"。提交后由宿主回写为 `false`，段自然消失。
        segments.push(Segment::new(Slot::Left, "TX 已开启", Tone::Warning));
    }

    // 中：执行器 + 语言服务
    match input.exec {
        None => segments.push(Segment::new(Slot::Center, "未绑定执行器", Tone::Muted)),
        Some(kind) => segments.push(Segment::new(
            Slot::Center,
            backend_label(kind).to_string(),
            Tone::Normal,
        )),
    }
    if let Some(channel) = input.channel {
        // 通道与执行器并列显示：同一句话里"在哪跑"和"跑什么引擎"是两件事；
        // 网格写回 / 事务能力随通道不同（`allows_grid_commit`），不能只藏在菜单里
        segments.push(Segment::new(
            Slot::Center,
            channel.label().to_string(),
            Tone::Normal,
        ));
    }
    if let Some(schema) = input.schema {
        // schema 决定未限定名解析到哪、补全看哪份目录；`None` = 用连接默认，此时不显示
        // （显示"连接默认"会把"没有库"和"用默认库"混成一件事）
        segments.push(Segment::new(
            Slot::Center,
            format!("schema {schema}"),
            Tone::Muted,
        ));
    }
    if let Some(label) = input.lsp {
        segments.push(Segment::new(
            Slot::Center,
            label.to_string(),
            if input.lsp_ready {
                Tone::Normal
            } else {
                Tone::Muted
            },
        ));
    }
    if let Some(badge) = input.audit {
        // 跟在执行器 / 通道之后：它说的是「刚才那一次」在哪留了痕，不是文档属性
        segments.push(Segment::new(Slot::Center, badge.to_string(), Tone::Success));
    }

    // 右：数据徽标（纯文字，VSCode 同序）——行列 → 选中 → 对齐 → 缩进 → 编码 → 行尾 → 大小 → 光标数 → 语言 → 诊断
    //
    // 只读不再在状态栏出徽标：用户裁决「锁放工具栏右侧，用锁的开关状态表达」，
    // 状态栏不重复同一个事实（两处都写会让"到底谁说了算"变模糊）。
    if let Some(spot) = input.cursor {
        // VSCode 式 `Ln N, Col N`：可点，点开转到行列输入框
        segments.push(
            Segment::new(
                Slot::Right,
                format!("Ln {}, Col {}", spot.line, spot.column),
                Tone::Muted,
            )
            .with_action(SegmentAction::GotoPosition),
        );
    }
    if let Some(selection) = input.selection {
        // 无选区不摆（`None`）；文案 = 行数 · 列数 · 字符数，点击弹起止行列
        segments.push(
            Segment::new(
                Slot::Right,
                format!(
                    "{} 行 · {} 列 · {} 字符",
                    selection.lines, selection.longest_line_chars, selection.chars
                ),
                Tone::Muted,
            )
            .with_action(SegmentAction::SelectionStat),
        );
    }
    if input
        .selection
        .is_some_and(|selection| selection.lines >= 2)
        && !locked
    {
        // 选中 ≥2 行才摆：对齐的对象是"多行"，单行 / 无选区时没有可对齐的东西
        // （与「N 光标」只在多光标时出现同口径）。锁住时不摆——点了也只会被拒，
        // 摆一个永远灰的入口是把"能不能用"变成猜。
        segments.push(
            Segment::new(Slot::Right, "对齐", Tone::Muted)
                .with_action(SegmentAction::AlignSelection),
        );
    }
    if let Some(indent) = input.badges.indent {
        // 旧栈口径：硬制表符写 `Tab`，空格写 `Spaces: N`；可点换缩进
        let text = if indent.hard_tabs() {
            "Tab".to_string()
        } else {
            format!("Spaces: {}", indent.tab_size())
        };
        segments.push(
            Segment::new(Slot::Right, text, Tone::Muted).with_action(SegmentAction::PickIndent),
        );
    }
    if let Some(format) = input.format {
        // 编码与行尾各占一格、都可点（VSCode 同位置：缩进之后、语言之前）
        segments.push(
            Segment::new(Slot::Right, format.encoding.label(), Tone::Muted)
                .with_action(SegmentAction::PickEncoding),
        );
        segments.push(
            Segment::new(Slot::Right, format.newline.label(), Tone::Muted)
                .with_action(SegmentAction::PickNewline),
        );
    }
    if let Some(disk) = input.badges.disk_bytes {
        // 外层只显示磁盘大小；点开详情（磁盘大小 / 内存字节数 / 总行数）
        segments.push(
            Segment::new(Slot::Right, human_size(disk), Tone::Muted)
                .with_action(SegmentAction::FileInfo),
        );
    }
    if input.selections > 1 {
        // 多光标徽标：真实光标数，单光标不占位。可点（VSCode 的列选择/多光标没有状态栏入口，
        // 我们这一格是唯一能看见"现在有几个光标"的地方，所以让它顺带当入口）
        segments.push(
            Segment::new(
                Slot::Right,
                format!("{} 光标", input.selections),
                Tone::Muted,
            )
            .with_action(SegmentAction::CursorStat),
        );
    }
    if let Some(language) = input.language {
        // 语言是"这份文档按什么规则上色 / 折叠 / 补全"，放最右与 VSCode 同位置；
        // 它不随只读变色——只读锁说的是能不能改，不是怎么读。
        // 这一段可点（刀 3）：点开 = 换语言，文案仍是档案的 label，不在模型层拼"切换"之类动词
        segments.push(
            Segment::new(Slot::Right, language.to_string(), Tone::Muted)
                .with_action(SegmentAction::PickLanguage),
        );
    }
    if let Some(summary) = input.diagnostics
        && let Some(label) = summary.label()
    {
        let tone = if summary.errors > 0 {
            Tone::Danger
        } else if summary.warnings > 0 {
            Tone::Warning
        } else {
            Tone::Muted
        };
        segments.push(Segment::new(Slot::Right, label, tone));
    }
    // 不可见字符：常驻一格（没有它就没入口——旧栈把这个开关藏在「重置」下拉里，
    // 新栈没有那个下拉）。文案只有「关 / 空白 / 已标 n/9 / 全部」几种，判据在 `Invisibles::label`；
    // 表面是一枚 ¶ 图标（`Pilcrow`），文案只给 a11y / tooltip / 测试。
    // 放在诊断之后：诊断是"这份文档有没有错"，最右；不可见是显示偏好，先让位。
    segments.push(
        Segment::new(
            Slot::Right,
            input.invisibles.label(),
            if input.invisibles.any() {
                Tone::Normal
            } else {
                Tone::Muted
            },
        )
        .with_action(SegmentAction::PickWhitespace),
    );

    StatusBarModel { segments }
}

/// 字节数的人读徽标（`512B` / `1.2K` / `3.4M` / `1.0G`；与旧栈 `human_size` 同口径）
pub fn human_size(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes}B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1}K", bytes as f32 / 1024.0)
    } else if bytes < 1024 * 1024 * 1024 {
        format!("{:.1}M", bytes as f32 / (1024.0 * 1024.0))
    } else {
        format!("{:.1}G", bytes as f32 / (1024.0 * 1024.0 * 1024.0))
    }
}

/// 文档形状在状态栏的展示名
pub fn shape_label(shape: Shape) -> &'static str {
    match shape {
        Shape::Single => "单文档",
        Shape::Cells => "单元格",
    }
}

/// 执行器种类在状态栏的展示名（`None` 不在这里出现：未绑定由调用方走 "未绑定执行器" 文案）
pub fn backend_label(kind: BackendKind) -> &'static str {
    match kind {
        BackendKind::None => "未绑定执行器",
        BackendKind::Connection => "SQL 连接",
        BackendKind::Kernel => "内核",
        BackendKind::Process => "进程",
    }
}

/// 色调轻重（`Danger` > `Warning` > `Success`/`Normal` > `Muted`）
fn weight(tone: Tone) -> u8 {
    match tone {
        Tone::Muted => 0,
        Tone::Normal | Tone::Success => 1,
        Tone::Info => 2,
        Tone::Warning => 3,
        Tone::Danger => 4,
    }
}
