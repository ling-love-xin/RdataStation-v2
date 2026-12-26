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
    /// 不可用原因（不进菜单行；当前档不可用时拼进通道格 tooltip）
    pub reason: Option<String>,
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

/// 三档通道的常驻说明（`ⓘ` 悬停文案；用户裁决 2026-12-22：常驻信息位，不弹窗提醒）
///
/// 为什么放工具栏而不是"切通道时弹一次"：切换是高频动作，弹窗打断且点掉即忘；
/// 三档的坑（源库写回 / 加速只认本库 / 联邦要全限定）恰恰是**写语句时**才要想起来的。
pub const SOURCE_HINT: &str =
    "源库：语句直发该连接，跑在源数据库引擎上；DDL/DML 写回源库，新建表即时可见。";
pub const ACCEL_HINT: &str =
    "加速：只允许查询本库对象（挂载后的 catalog）；文件源 / 结果集 / 其它源可能解析失败。";
pub const FEDERATED_HINT: &str = "联邦：跨源查询尽量写全限定 catalog.schema.table；结果集在 memory.rds_tmp，文件源在 memory.<schema>。";

/// 联邦档的两格替身（连接格 / schema 格在联邦下没有文档绑定可言）
///
/// 联邦**只受数据对象面板控制**（主源 + 登记表），文档绑定顶多是进档时的默认值来源；
/// 所以这两格不再摆"连接 + 库/schema"，改摆"分析引擎"与"主源 + 内存"。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FederatedProjection {
    /// 第二格：`分析引擎`（联邦会话跑在项目分析库实例里）
    pub engine: Slot,
    /// 第三格：`mysql_src + 内存`（无主源时只有 `内存`）
    pub sources: Slot,
}

impl FederatedProjection {
    pub fn engine(&self) -> &Slot {
        &self.engine
    }

    pub fn sources(&self) -> &Slot {
        &self.sources
    }
}

/// 右对齐簇快照（通道格可缺：没有执行器时"在哪跑"无从谈起；连接格**恒在**——它是就地绑定的
/// 唯一入口，未绑定时写「选择连接」，藏了它用户就没有入口去选；schema 格同样恒在，
/// 未绑定时写「选择数据库」并置灰）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RightCluster {
    channel: Option<Slot>,
    /// 当前通道（`build` 判空后保留；`None` = 没有通道格）
    channel_kind: Option<ExecChannel>,
    /// 联邦档的两格替身（`None` = 非联邦档）
    federated: Option<FederatedProjection>,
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

    /// 当前通道的常驻说明（`ⓘ` 悬停；`None` = 没有通道格）
    pub fn channel_hint(&self) -> Option<&'static str> {
        Some(match self.channel_kind? {
            ExecChannel::Source => SOURCE_HINT,
            ExecChannel::Accelerated => ACCEL_HINT,
            ExecChannel::Federated => FEDERATED_HINT,
        })
    }

    /// 当前通道被宿主判定为不可用时的具体原因。
    ///
    /// 菜单行按用户裁决不挂长说明；但当前档可能是文档恢复出来的旧档位，此时通道格仍要常驻，
    /// 原因通过 tooltip 暴露，避免只看到一个置灰标签却不知道怎么恢复。
    pub fn channel_unavailable_reason(&self) -> Option<&str> {
        let kind = self.channel_kind?;
        let option = self
            .channel_menu
            .iter()
            .find(|option| option.channel == kind)?;
        if option.available {
            None
        } else {
            option.reason.as_deref()
        }
    }

    /// 通道格 tooltip：常驻口径后追加当前档不可用原因。
    pub fn channel_tooltip(&self) -> Option<String> {
        let hint = self.channel_hint()?;
        Some(match self.channel_unavailable_reason() {
            Some(reason) => format!("{hint}\n当前通道暂不可用：{reason}"),
            None => hint.to_string(),
        })
    }

    /// 联邦档的两格替身（`None` = 非联邦档，按文档绑定显示连接 / schema）
    pub fn federated(&self) -> Option<&FederatedProjection> {
        self.federated.as_ref()
    }

    /// 把联邦档的两格算出来（非联邦档不动：调用方无条件挂也无副作用）
    ///
    /// `primary_alias` = 分析引擎里当前的主源别名（宿主从 `primary_alias_cached()` 推来；
    /// `None` = 没设主源，联邦只有内存）。第三格按用户裁决写成 `<主源> + 内存`，
    /// 无主源时只有 `内存`。
    pub fn with_federated(mut self, primary_alias: Option<&str>) -> Self {
        if self.channel_kind != Some(ExecChannel::Federated) {
            return self;
        }
        let primary = primary_alias.map(str::trim).filter(|a| !a.is_empty());
        let sources_text = match primary {
            Some(alias) => format!("{alias} + 内存"),
            None => "内存".to_string(),
        };
        let sources_tooltip = match primary {
            Some(alias) => format!(
                "主源：{alias}（+ 内存 memory）；跨源查询请写全限定 catalog.schema.table"
            ),
            None => "未设主源：联邦只有内存库（结果集 memory.rds_tmp / 文件源 memory.<schema>）"
                .to_string(),
        };
        self.federated = Some(FederatedProjection {
            engine: Slot::new(
                "分析引擎".to_string(),
                "联邦在分析引擎实例里跑：项目分析库 analytics + 内存 memory".to_string(),
            ),
            sources: Slot::new(sources_text, sources_tooltip),
        });
        // 两格改摆联邦事实：联邦档没有「文档绑定的连接 / schema」可言——
        // 第二格固定「分析引擎」，第三格「<主源> + 内存」，两格都只显示、不可切
        // （连接下拉 / schema 下拉都是文档绑定的操作，在联邦档下会撒谎）。
        let fed = self.federated.as_ref().expect("刚写入");
        self.connection = fed.engine.clone();
        self.connection_bound = false;
        self.executor = None;
        self.schema = fed.sources.clone();
        self.schema_options = Vec::new();
        self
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
        if self.connection_bound
            && let Some(name) = model.bound().map(|row| row.label.clone())
        {
            self.connection = Slot::new(name.clone(), format!("当前连接：{name}"));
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
/// - `exec`：当前绑定的执行目标（`None` = 未绑定：连接格仍占位写「选择连接」，
///   schema 格写「选择数据库」）；
/// - `channel`：执行通道（只要会话给出当前档就常驻；未绑定连接时源库档仍可展示和切回）；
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
    // 通道是执行意图，不是已建连状态：未选择连接时也要常驻，用户才能在新 SQL / 丢失绑定的
    // 文档上先切档位，再通过连接格补绑定。源库档的实际建连错误留到执行时回报。
    let channel_slot = channel.map(|channel| {
        Slot::new(
            channel.label().to_string(),
            format!("执行通道：{}", channel.label()),
        )
    });
    let (channel_kind, channel_menu) = match channel_slot {
        Some(_) => (channel, channel_menu),
        None => (None, Vec::new()),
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
        channel_kind,
        federated: None,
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
    path.rsplit(['/', '\\']).next().unwrap_or(path)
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

#[cfg(test)]
mod tests {
    use super::*;

    fn cluster(channel: ExecChannel) -> RightCluster {
        build(None, Some(channel), None, None, ReadOnly::NONE, Vec::new())
    }

    /// 源库 / 加速两档要求"有执行器"才摆通道格（没有执行器时在哪跑无从谈起），
    /// 所以这两个档的用例都带一条绑定连接。
    fn bound_cluster(channel: ExecChannel) -> RightCluster {
        let exec = ExecTarget::Connection(editor_model::ids::ConnRef::new("conn-1"));
        build(
            Some(&exec),
            Some(channel),
            None,
            None,
            ReadOnly::NONE,
            Vec::new(),
        )
    }

    /// 联邦档：连接格 / schema 格换成「分析引擎」+「<主源> + 内存」，且两格不可切
    /// （联邦只受数据对象面板控制，摆一个连接下拉只会撒谎）。
    #[test]
    fn federated_projection_replaces_binding_cells() {
        let c = cluster(ExecChannel::Federated).with_federated(Some("mysql_src"));
        let fed = c.federated().expect("联邦档要有替身两格");
        assert_eq!(fed.engine().text(), "分析引擎");
        assert_eq!(fed.sources().text(), "mysql_src + 内存");
        assert_eq!(c.connection().text(), "分析引擎", "第二格改摆引擎");
        assert_eq!(c.schema().text(), "mysql_src + 内存", "第三格改摆主源");
        assert!(!c.connection_bound(), "联邦档没有文档绑定的连接");
        assert!(!c.connection_switchable(), "联邦档不摆连接下拉");
        assert!(!c.schema_switchable(), "联邦档不摆 schema 下拉");
        // 通道格仍在（能从联邦切回源库 / 加速）
        assert_eq!(c.channel().map(|slot| slot.text()), Some("联邦"));
        assert_eq!(c.channel_hint(), Some(FEDERATED_HINT));
    }

    /// 没设主源时只有内存；非联邦档不受调用影响（builder 无条件挂也无副作用）
    #[test]
    fn federated_projection_without_primary_and_other_channels_untouched() {
        let no_primary = cluster(ExecChannel::Federated).with_federated(None);
        assert_eq!(
            no_primary.schema().text(),
            "内存",
            "没有主源时联邦只有内存"
        );

        for channel in [ExecChannel::Source, ExecChannel::Accelerated] {
            let c = bound_cluster(channel).with_federated(Some("mysql_src"));
            assert!(c.federated().is_none(), "{channel:?} 档不该有联邦替身");
            assert_eq!(
                c.connection().text(),
                "连接 conn-1",
                "{channel:?} 档连接格照旧"
            );
            assert_eq!(c.schema().text(), "默认库", "{channel:?} 档 schema 格照旧");
        }
    }

    /// 三档的常驻说明各一份（`ⓘ` 悬停文案）；未绑定连接时通道格仍常驻
    #[test]
    fn channel_hint_covers_three_channels() {
        assert_eq!(
            cluster(ExecChannel::Source).channel_hint(),
            Some(SOURCE_HINT)
        );
        assert_eq!(
            bound_cluster(ExecChannel::Source).channel_hint(),
            Some(SOURCE_HINT)
        );
        assert_eq!(
            bound_cluster(ExecChannel::Accelerated).channel_hint(),
            Some(ACCEL_HINT)
        );
        assert!(FEDERATED_HINT.contains("catalog.schema.table"));
    }
}
