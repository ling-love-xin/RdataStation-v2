// 责任: 工具栏右对齐簇的内容模型——把「执行通道 / 连接槽 / 只读开关」三格的文案与提示算出来，
// 不持有视图状态、不碰 `Button`、不派发动作。
//
// 边界：通道与连接是 `SessionView` 的只读事实（`channel()` / `exec()` / `schema()`），本层只负责
// 拼成一格文字加一句 tooltip；点击语义留给视图层（roLock 翻 `user` 一维，见 `EditorView::toggle_user_lock`）。
//
// 通道格现在是**真下拉**：可选项由宿主推进来（`ChannelOption`，来自
// `editor_services::sql::channel::menu_items`——可用性判断只在 services 一处），本层只做展示：
// 打勾 = 当前通道、不可用 = 置灰（原因不进菜单文案，用户裁决：不带括号说明）。切通道的执行
// 语义回写走 `sql.channel` 命令，由宿主改执行器的通道开关；ui 不自己改 `SessionView.channel`。

use editor_model::channel::ExecChannel;
use editor_model::readonly::ReadOnly;
use editor_model::session::ExecTarget;

use crate::chrome::executor_picker::{self, Candidate, PickerModel};

/// 通道下拉的一项（宿主推来的展示态）
///
/// 为什么带 `label` 而不是让 ui 自己 `channel.label()`：文案口径只在 services 一处；
/// 不可用的档靠 `available == false`（菜单里置灰）表达，**原因不进文案**——
/// 用户裁决：三档的括号说明不要摆在菜单上。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelOption {
    pub label: String,
    pub channel: ExecChannel,
    /// 这一档现在能不能切过去（后端没注册就是 `false`，点击被忽略而不是假装切了）
    pub available: bool,
}

/// 格子里文字最多占多少字（超出以「…」收尾，全文只留进 tooltip）
///
/// 用户裁决 2026-12-08：通道 / 连接 / 数据库三格**不允许占太多**工具栏宽度。
/// 截断放在内容模型里而不是视图里：视图层的 `Button` 不负责省略号，长文案会直接把
/// 右对齐簇撑爆；这里按字符截断，中文与 ASCII 混排都不劈开。
/// 20 这个上限是量出来的：正常口径 `public@business_db` 长 18、`示例 DuckDB（销售库）`
/// 长 14，都要原样可读；再长的名字才截。
const SLOT_TEXT_MAX: usize = 20;

/// 右对齐簇里的一格（文字 + 悬停提示）
///
/// `text` 是格内展示（已截断），`tooltip` 保留全文——看不全的名字靠悬停补。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Slot {
    text: String,
    tooltip: String,
}

impl Slot {
    fn new(text: String, tooltip: String) -> Self {
        Self {
            text: cap_text(&text, SLOT_TEXT_MAX),
            tooltip,
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn tooltip(&self) -> &str {
        &self.tooltip
    }
}

/// 右对齐簇快照（通道格可缺：没有执行器时"在哪跑"无从谈起；连接格**恒在**——它是就地绑定的
/// 唯一入口，未绑定时写「选择连接」，藏了它用户就没有入口去选；schema 格同样恒在，
/// 未绑定时写「选择数据库」并置灰）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RightCluster {
    channel: Option<Slot>,
    /// 通道下拉的可选项（空 = 宿主没推可用性，退回"只显示不可切"的老形态）
    channel_menu: Vec<ChannelOption>,
    connection: Slot,
    /// 这一格现在说的是真实绑定（`false` = 未绑定，文案是「选择连接」）
    connection_bound: bool,
    /// schema 格：`public@business_db` / 只有库或只有 schema 时单独显示
    schema: Slot,
    /// schema 下拉的候选（宿主按导航缓存推来；空 = 那一格只显示不可切）
    schema_options: Vec<String>,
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

    /// 连接格现在能不能点开
    ///
    /// 判据只有一条：**有没有可选项**。不再要求"可用"——离线连接照样能选，选中即由宿主
    /// 建连（`session.bind` → `ensure_connected`），这正是"文件元数据里没有连接信息"时
    /// 从工具栏打开连接的入口。只剩当前这一条绑定、或宿主根本没推候选时，才退回纯显示。
    pub fn connection_switchable(&self) -> bool {
        let Some(model) = self.executor.as_ref() else {
            return false;
        };
        // 0 行也要能点开：菜单里给一句"还没有连接"，比一颗点不动的灰按钮有用
        model.rows().is_empty() || model.rows().iter().any(|row| !row.bound)
    }

    /// 连接下拉的补充说明（要显示在菜单里）
    ///
    /// 两件事分开说：没有候选时告诉用户去哪建，溢出时说明只摆了前几行。
    pub fn connection_note(&self) -> Option<String> {
        let model = self.executor.as_ref()?;
        if model.is_empty() {
            return Some("还没有连接：先在导航里新建一条".to_string());
        }
        model.note().map(str::to_string)
    }

    /// 带上连接候选（宿主推来；与 [`build`] 分开是为了老调用点不用多传一个空 vec）
    ///
    /// `bound_key` 是当前绑定的比较键：有连接 id 传 id，没有就传 `ExecTarget::label()`。
    ///
    /// 顺带把连接格的文案改写成**连接名**：`ExecTarget::label()` 只有 `连接 <id>`，那是给
    /// 日志 / 状态栏看的短标识；工具栏这一格是用户唯一肉眼认连接的地方，摆 id 等于让他读
    /// `G_conn_sample_duckdb`。连接名只在这里有（候选由宿主从连接库读来），所以改写落在这里。
    /// 候选里找不到这条绑定（旧测试的 bare 形状 / 候选尚未推送）时保留原文案，不猜名字。
    pub fn with_executor(mut self, candidates: &[Candidate], bound_key: Option<&str>) -> Self {
        let model = executor_picker::build(candidates, bound_key);
        if self.connection_bound {
            if let Some(name) = model.bound().map(|row| row.label.clone()) {
                self.connection = Slot::new(name.clone(), format!("当前连接：{name}"));
            }
        }
        self.executor = Some(model);
        self
    }

    /// schema 格：格内文字 + 悬停提示
    pub fn schema(&self) -> &Slot {
        &self.schema
    }

    /// schema 下拉的候选（空 = 只显示不可切：宿主导航缓存里没有这条连接的 schema）
    pub fn schema_options(&self) -> &[String] {
        &self.schema_options
    }

    /// 这一格现在能不能点开：绑了连接且宿主播了候选
    pub fn schema_switchable(&self) -> bool {
        self.connection_bound && !self.schema_options.is_empty()
    }

    /// 带上 schema 候选（宿主按导航缓存推来）
    pub fn with_schema_options(mut self, options: &[String]) -> Self {
        self.schema_options = options.to_vec();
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
/// - `exec`：当前绑定的执行目标（`None` = 未绑定：连接格仍占位写「选择连接」，通道格不摆，
///   schema 格写「选择数据库」）；
/// - `channel`：执行通道（与 `exec` 同时在场才显示——没有执行器时"在哪跑"无从谈起）；
/// - `schema`：文档绑定的 schema（`None` = 用连接默认，此时格子里只写库名）；
/// - `database`：绑定连接的库名（`public@库` 的后半段；`None` = 连接没配库）；
/// - `lock`：只读锁四维快照（按钮按下态与能否点都由它决定）；
/// - `channel_menu`：通道下拉的可选项（宿主推来；空 = 只显示不可切）。
pub fn build(
    exec: Option<&ExecTarget>,
    channel: Option<ExecChannel>,
    schema: Option<&str>,
    database: Option<&str>,
    lock: ReadOnly,
    channel_menu: Vec<ChannelOption>,
) -> RightCluster {
    // 空白串当没绑：上游 `SessionView::with_schema` 已归一，这里是纯函数自护
    let schema = normalize(schema);
    let database = normalize(database);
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
    // 连接格只写绑的是谁：schema / 库已经独立成格，不再串在这格里（用户裁决）
    let (connection_slot, connection_bound) = match exec {
        Some(target) => (
            Slot::new(
                target.label().to_string(),
                format!("当前连接：{}", target.label()),
            ),
            true,
        ),
        // 未绑定也要占位：这一格是"就地绑定"的唯一入口，藏了它用户就没法在这份文档上选连接。
        // 提示点明离线连接也能选（选中即建连），否则用户看到灰字会以为要去导航里先连上。
        None => (
            Slot::new(
                "选择连接".to_string(),
                "未绑定执行器：点这里选一条连接（未连上的会先建连）".to_string(),
            ),
            false,
        ),
    };
    let schema_slot = schema_slot(exec, schema, database);
    // 可点条件：除 user 外四维全放行（否则点它解不了锁，只会误导）
    let lock_clickable = !(lock.project || lock.too_large || lock.view_only || lock.connection);
    RightCluster {
        channel: channel_slot,
        channel_menu,
        connection: connection_slot,
        connection_bound,
        schema: schema_slot,
        schema_options: Vec::new(),
        lock,
        lock_clickable,
        executor: None,
    }
}

/// 空白串 / 纯空白都算"没绑"
fn normalize(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|text| !text.is_empty())
}

/// 按字符截断：超出 `max` 时留 `max - 1` 个字再加「…」
fn cap_text(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// 这条"库名"其实是磁盘路径吗（SQLite / DuckDB 这类文件库，`database` 存的是文件路径）
///
/// 判据只看分隔符：真库名（`business` / `sales` / `postgres`）不会带 `/` 或 `\`。
fn looks_like_path(database: &str) -> bool {
    database.contains('/') || database.contains('\\')
}

/// 文件库的文件名（`…\示例项目\data\sample.duckdb` → `sample.duckdb`）
///
/// 只进 tooltip：格子里不摆地址（用户裁决），但"哪个库文件"这条事实不该丢。
fn file_name(path: &str) -> &str {
    path.rsplit(|c| c == '/' || c == '\\').next().unwrap_or(path)
}

/// schema 格的文案与提示
///
/// 口径（用户裁决）：`schema@db`；只有库或只有 schema 时单独显示；两边都没有时写「默认库」。
/// 未绑定执行器时写「选择数据库」——这格是宿主按连接算出来的，没有连接就没有可选的库。
///
/// **文件库不摆地址**（用户裁决 2026-12-08）：SQLite / DuckDB 这类库，宿主推来的
/// `database` 是磁盘路径（`…\示例项目\data\sample.duckdb`），那不是"库名"。这一格说的是
/// 数据库/schema，所以路径整段不进格子——有 schema 就只写 schema，没有就写「默认库」；
/// 文件名挪到 tooltip 里，需要知道是哪个库文件时悬停即可。
fn schema_slot(exec: Option<&ExecTarget>, schema: Option<&str>, database: Option<&str>) -> Slot {
    if exec.is_none() {
        return Slot::new(
            "选择数据库".to_string(),
            "未绑定执行器：先选连接，才能选库 / schema".to_string(),
        );
    }
    // 文件库：路径只留文件名进 tooltip，格子里的"库"视为不存在
    let (database, file_db) = match database {
        Some(path) if looks_like_path(path) => (None, Some(file_name(path))),
        other => (other, None),
    };
    let file_note = file_db
        .map(|name| format!("（库文件 {name}）"))
        .unwrap_or_default();
    match (schema, database) {
        // 只有 schema：写 schema（MySQL / SQLite 这类 schema == 库的库，两者会对上同一名字）
        (Some(schema), Some(database)) if schema == database => {
            Slot::new(schema.to_string(), format!("当前 schema：{schema}"))
        }
        (Some(schema), Some(database)) => Slot::new(
            format!("{schema}@{database}"),
            format!("当前 schema：{schema}（库 {database}）"),
        ),
        (Some(schema), None) => Slot::new(
            schema.to_string(),
            format!("当前 schema：{schema}{file_note}"),
        ),
        (None, Some(database)) => Slot::new(
            database.to_string(),
            format!("当前库：{database}（点这里选 schema）"),
        ),
        (None, None) => Slot::new(
            "默认库".to_string(),
            format!("按连接默认（点这里选 schema）{file_note}"),
        ),
    }
}
