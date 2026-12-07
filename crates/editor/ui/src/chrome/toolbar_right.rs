// 责任: 工具栏右对齐簇的内容模型——把「执行通道 / 连接槽 / 只读开关」三格的文案与提示算出来，
// 不持有视图状态、不碰 `Button`、不派发动作。
//
// 边界：通道与连接是 `SessionView` 的只读事实（`channel()` / `exec()` / `schema()`），本层只负责
// 拼成一格文字加一句 tooltip；点击语义留给视图层（roLock 翻 `user` 一维，见 `EditorView::toggle_user_lock`）。
//
// 通道格现在是**真下拉**：可选项由宿主推进来（`ChannelOption`，来自
// `editor_services::sql::channel::menu_items`——可用性判断只在 services 一处），本层只做展示：
// 打勾 = 当前通道、不可用 = 置灰且原因在行尾。切通道的执行语义回写走 `sql.channel` 命令，
// 由宿主改执行器的通道开关；ui 不自己改 `SessionView.channel`。

use editor_model::channel::ExecChannel;
use editor_model::readonly::ReadOnly;
use editor_model::session::ExecTarget;

use crate::chrome::executor_picker::{self, Candidate, PickerModel};

/// 通道下拉的一项（宿主推来的展示态）
///
/// 为什么带 `label` 而不是让 ui 自己 `channel.label()`：services 的 `menu_items` 会把
/// 不可用原因缀在行尾（"本地加速（尚未接入）"），文案口径只在那一处，ui 不二次拼接。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelOption {
    pub label: String,
    pub channel: ExecChannel,
    /// 这一档现在能不能切过去（后端没注册就是 `false`，点击被忽略而不是假装切了）
    pub available: bool,
}


/// 右对齐簇里的一格（文字 + 悬停提示）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Slot {
    text: String,
    tooltip: String,
}

impl Slot {
    fn new(text: String, tooltip: String) -> Self {
        Self { text, tooltip }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn tooltip(&self) -> &str {
        &self.tooltip
    }
}

/// 右对齐簇快照（通道格可缺：没有执行器时"在哪跑"无从谈起；连接格**恒在**——它是就地绑定的
/// 唯一入口，未绑定时写「选择连接」，藏了它用户就没有入口去选）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RightCluster {
    channel: Option<Slot>,
    /// 通道下拉的可选项（空 = 宿主没推可用性，退回"只显示不可切"的老形态）
    channel_menu: Vec<ChannelOption>,
    connection: Slot,
    /// 这一格现在说的是真实绑定（`false` = 未绑定，文案是「选择连接」）
    connection_bound: bool,
    /// 只读锁四维快照（按下态 = 任一维锁着）
    lock: ReadOnly,
    /// 锁按钮能不能点：只有"全部放行"或"仅 user 一维"时可点；
    /// 项目 / 过大 / 查看态 / 连接任一维锁着时点它不会解锁，按钮置灰
    lock_clickable: bool,
    /// 连接下拉的候选（宿主推来；`None` = 没推，连接格退回纯显示）
    executor: Option<PickerModel>,
}

impl RightCluster {
    pub fn channel(&self) -> Option<&Slot> {
        self.channel.as_ref()
    }

    /// 通道下拉的可选项（按 `ExecChannel::ALL` 顺序；空 = 只显示）
    pub fn channel_menu(&self) -> &[ChannelOption] {
        &self.channel_menu
    }

    /// 这一格现在能不能点开（有一项以上可切才算数：全是置灰项的菜单等于空壳）
    pub fn channel_switchable(&self) -> bool {
        self.channel_menu.iter().any(|option| option.available)
    }

    pub fn connection(&self) -> &Slot {
        &self.connection
    }

    /// 连接格说的是真实绑定（`false` = 未绑定，文案「选择连接」）
    pub fn connection_bound(&self) -> bool {
        self.connection_bound
    }

    /// 连接下拉的候选（`None` = 宿主没推，连接格只显示）
    pub fn executor(&self) -> Option<&PickerModel> {
        self.executor.as_ref()
    }

    /// 连接格现在能不能点开：要有一条**可切换**的候选
    /// （全是置灰项，或只剩当前这一条时，点了也没有可落地的选项）
    ///
    /// 未绑定时所有候选都是"可切换"的（没有 `bound` 行），所以只要有一条可用连接就能点开——
    /// 这一格就是未绑定文档就地绑定的入口。
    pub fn connection_switchable(&self) -> bool {
        self.executor
            .as_ref()
            .map(|model| model.rows().iter().any(|row| row.available && !row.bound))
            .unwrap_or(false)
    }

    /// 带上连接候选（宿主推来；与 [`build`] 分开是为了老调用点不用多传一个空 vec）
    ///
    /// `bound_key` 是当前绑定的比较键：有连接 id 传 id，没有就传 `ExecTarget::label()`。
    pub fn with_executor(mut self, candidates: &[Candidate], bound_key: Option<&str>) -> Self {
        self.executor = Some(executor_picker::build(candidates, bound_key));
        self
    }

    /// 锁的按下态（用户手动只读这一维）
    pub fn user_lock(&self) -> bool {
        self.lock.user
    }

    /// 锁的按下态（任一维锁着 → 按下、图标闭合；全部放行才抬起）
    pub fn locked(&self) -> bool {
        !self.lock.can_edit()
    }

    pub fn lock_clickable(&self) -> bool {
        self.lock_clickable
    }

    /// 只读开关的悬停提示：不可点时给原因（用户裁决不需要状态栏重复原因，原因放这里），
    /// 可点时说明点击后果
    pub fn lock_tooltip(&self) -> String {
        if !self.lock_clickable {
            return match self.lock.status_text() {
                Some(reason) => format!("{reason}（由文档状态锁定，无法切换）"),
                None => "只读（无法切换）".to_string(),
            };
        }
        if self.locked() {
            "只读（点击切回编辑）".to_string()
        } else {
            "编辑（点击切换为只读）".to_string()
        }
    }
}

/// 从会话快照算右对齐簇
///
/// - `exec`：当前绑定的执行目标（`None` = 未绑定：连接格仍占位写「选择连接」，通道格不摆）；
/// - `channel`：执行通道（与 `exec` 同时在场才显示——没有执行器时"在哪跑"无从谈起）；
/// - `schema`：文档绑定的 schema（`None` = 用连接默认，此时不拼进连接格）；
/// - `lock`：只读锁四维快照（按钮按下态与能否点都由它决定）；
/// - `channel_menu`：通道下拉的可选项（宿主推来；空 = 只显示不可切）。
pub fn build(
    exec: Option<&ExecTarget>,
    channel: Option<ExecChannel>,
    schema: Option<&str>,
    lock: ReadOnly,
    channel_menu: Vec<ChannelOption>,
) -> RightCluster {
    // 空白串当没绑：免得拼出 `连接 conn-1 · ` 这种尾巴。上游 `SessionView::with_schema`
    // 已做归一，这里是纯函数自护——模型层不该依赖调用方守规矩。
    let schema = schema.map(str::trim).filter(|s| !s.is_empty());
    let channel_slot = match (exec, channel) {
        (Some(_), Some(channel)) => Some(Slot::new(
            channel.label().to_string(),
            format!("执行通道：{}", channel.label()),
        )),
        _ => None,
    };
    // 没有执行器就不摆通道格，菜单也一并丢掉（免得留一串点了没落点的项）
    let channel_menu = if channel_slot.is_some() {
        channel_menu
    } else {
        Vec::new()
    };
    let (connection_slot, connection_bound) = match exec {
        Some(target) => {
            let text = match schema {
                // schema 决定未限定名解析到哪；没有绑定时不写"默认"——那会把"没有库"和"用默认库"
                // 混成一件事（与状态栏同一口径）
                Some(schema) => format!("{} · {schema}", target.label()),
                None => target.label(),
            };
            (Slot::new(text.clone(), format!("当前连接：{text}")), true)
        }
        // 未绑定也要占位：这一格是"就地绑定"的唯一入口，藏了它用户就没法在这份文档上选连接
        // （启动期那份空白 SQL、未选中连接的新建查询、直接打开的 .sql 都属于这一档）
        None => (
            Slot::new(
                "选择连接".to_string(),
                "未绑定执行器：点这里选一条连接".to_string(),
            ),
            false,
        ),
    };
    // 可点条件：除 user 外四维全放行（否则点它解不了锁，只会误导）
    let lock_clickable = !(lock.project || lock.too_large || lock.view_only || lock.connection);
    RightCluster {
        channel: channel_slot,
        channel_menu,
        connection: connection_slot,
        connection_bound,
        lock,
        lock_clickable,
        executor: None,
    }
}
