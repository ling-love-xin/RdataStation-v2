// ==================== 配置面板（右 Dock） ====================

// 继承父模块（mock_view）的全部 use 绑定
use super::*;
use crate::history as core_history;
use shared::i18n::tr;

// 任务计时（ETA）：墙钟只在视图侧读，见 `MockJobWatch::started_at`
use std::time::{Duration, Instant};

// 右栏四区渲染子模块（工具栏 / 工作集 / 场景集 / 历史；impl Render for MockPanel）
mod view;
// 列操作子模块（impl MockPanel 的列增删改 / 生成器选择方法）
mod columns;
mod dialogs;
// 任务/Job 子模块（impl MockPanel 的后台任务启动 / 轮询 / 收尾方法）
mod jobs;
// 场景集子模块（impl MockPanel 的场景增删改 / 表加入移除 / 关系方法）
mod scenes;
// 历史子模块（impl MockPanel 的运行日志读取 / 删除 / 记录）
mod history;
// 存储子模块（impl MockPanel 的工作集加载与静默落盘）
mod store;
// 窗口测试直接喂后台回填（`accept_store` 的参数类型在测试里要能构造）
#[cfg(test)]
pub(crate) use store::StoreReply;
// 出口/辅助子模块（impl MockPanel 的持久化/导出/状态提示等辅助方法）
mod sinks;
// 预览/取样子模块（impl MockPanel 的预览/排序/取样刷新方法）
mod preview;
// 动作子模块（impl MockPanel 的生成/详情/落库等动作方法）
mod actions;
// 表单行的共用助手（中央四段 / 对话框 / tests 都调用，经本层再导出到 mock_view）
pub(crate) use view::{complex_form_line, form_line};

/// 一份表配置的三只输入框（懒创建：`InputState` 要 window）。
///
/// 按配置 id 分开存：两个配置 tab 并存时，输入态必须各自同源到自己那份配置，
/// 否则「切到另一张 tab，表名框里还是上一张的名字」。
pub(crate) struct ConfigInputs {
    pub(crate) table: Entity<InputState>,
    pub(crate) rows: Entity<InputState>,
    pub(crate) seed: Entity<InputState>,
    /// 表注释（落库时写成 `COMMENT ON TABLE`；其余出口不带）
    pub(crate) comment: Entity<InputState>,
    /// 待写入表名的值（事件路径置位，下一帧渲染时落地）
    pending_table: Option<String>,
    /// 输入框写回订阅（必须持有，丢了就退订）
    _subs: Vec<Subscription>,
}

/// 工作集里的一张表——**唯一的设计单元**。
///
/// 表不属于任何场景：列定义、行数、种子、语言都在表自己身上。场景只是
/// 「引用哪些表」的分组（类比 schema），删场景不动表，同一张表可以同时被多个场景引用。
pub(crate) struct MockTable {
    /// 稳定 id（tab 键 / 输入框键 / 勾选 / 出口定位都用它——改表名不换身份）
    pub(crate) id: u64,
    /// 表配置（表名 + 列 + 行数 / 种子 / 语言）
    pub(crate) config: MockTableConfig,
    /// 最近一次**成功**生成的结果（`None` = 还没生成）
    pub(crate) run: Option<MockGenInfo>,
    /// 最近一次生成失败的说明（成功一次就清）
    pub(crate) error: Option<String>,
}

/// 场景 = 表的分组（类比 schema）：只持有**引用**，不复制表、不持有数据。
pub(crate) struct MockScene {
    /// 稳定 id
    pub(crate) id: u64,
    /// 场景名（同时是落库的 schema 名）
    pub(crate) name: String,
    /// 引用了工作集里的哪些表（表 id，按加入顺序）
    pub(crate) tables: Vec<u64>,
    /// 默认场景：永远存在、不可删（可改名、可加表）
    pub(crate) is_default: bool,
    /// 场景级种子（表级 `seed` 为 `None` 时兜底）
    pub(crate) seed: Option<u32>,
    /// 场景级语言（表级 `locale` 为 `None` 时兜底）
    pub(crate) locale: Locale,
    /// 场景注释（空串 = 没写）。
    ///
    /// 只存设计态：DuckDB 2.0.1 的 `COMMENT ON SCHEMA` 未实现，落库时不写；
    /// 它的用处是让「这个场景装什么业务」在项目库和面板里都看得见。
    pub(crate) comment: String,
}

/// Mock 配置面板（右 Dock 17.5rem 起步，可拖宽）。
///
/// 三个域各就各位，互不越界：
/// **工作集**（唯一，全部设计的表）—**场景集**（表的分组 / 落库 schema）—**历史**（运行记录）。
pub struct MockPanel {
    host: Rc<dyn MockHost>,

    // ==================== 工作集（有且只有一个） ====================
    /// 全部设计的表（顺序 = 创建顺序，清单按它画）
    pub(crate) tables: Vec<MockTable>,
    /// 当前在中央编辑的表 id（`None` = 工作集为空，中央显示空态）
    pub(crate) current: Option<u64>,
    /// 表 id 计数器
    next_table_id: u64,
    /// 列 id 计数器（全局唯一，跨表不冲突——列键只在表内用，但统一发号省得算)
    pub(crate) next_id: u64,
    /// 「＋ 表」的表名序号（mock_table_1 → mock_table_2 → …）
    draft_seq: u32,
    /// 工作集为空时 [`MockPanel::draft`] 的兜底（读路径不 panic；写路径先自动建表）
    blank: MockTableConfig,

    // ==================== 场景集 ====================
    /// 全部场景（永远至少一个默认场景）
    pub(crate) scenes: Vec<MockScene>,
    /// 场景 id 计数器
    next_scene_id: u64,
    /// 单选中的场景（`None` = 不过滤，工作集显示全部表）
    ///
    /// 与 [`Self::picked_scenes`] 是**两件事**：这里是「工作集现在看谁的表」（作用域），
    /// 那里是「批量出口对谁生效」（对象）。点场景行改前者，勾选框改后者。
    pub(crate) focused_scene: Option<u64>,
    /// 勾选中的表（多选出口条的数据来源）
    pub(crate) picked_tables: Vec<u64>,
    /// 勾选中的场景（段头批量出口的作用对象；不影响工作集过滤）
    pub(crate) picked_scenes: Vec<u64>,
    /// 搜索范围：表（表名 / 列名 / 生成器）
    pub(crate) search_tables: bool,
    /// 搜索范围：场景（场景名）
    pub(crate) search_scenes: bool,
    /// 场景编辑对话框正在改哪个场景（`None` = 没开）

    // ==================== 输入框（按 id 索引，懒创建） ====================
    /// 每张表一组输入（表名 / 行数 / 种子）；键 = **表 id**
    pub(crate) config_inputs: std::collections::HashMap<u64, ConfigInputs>,
    /// 每张表的列搜索框；键 = **表 id**
    column_filters: HashMap<u64, Entity<InputState>>,
    /// 列搜索框变化时重画字段区的订阅（必须持有：丢了就自动退订）
    repaint_subs: Vec<Subscription>,
    /// 每个场景一只种子输入框；键 = **场景 id**（存的是 UI 文本，落地值在 `MockScene::seed`）
    pub(crate) scene_seed_inputs: std::collections::HashMap<u64, Entity<InputState>>,
    /// 场景种子输入框的写回订阅（必须持有：丢了就自动退订）
    scene_seed_subs: Vec<Subscription>,
    /// 场景编辑对话框的名称输入
    pub(crate) scene_name_input: Option<Entity<InputState>>,
    /// 场景编辑对话框的注释输入（只存设计态：DuckDB 未实现 `COMMENT ON SCHEMA`）
    pub(crate) scene_comment_input: Option<Entity<InputState>>,
    /// 工具栏搜索框（筛表名 / 列名 / 生成器）
    search_input: Option<Entity<InputState>>,

    // ==================== 预览 ====================
    /// 预览的**重查取样**（排序 / 多要几行；每张表最多一份）
    pub(crate) preview_cache: Option<PreviewCache>,
    /// 预览要显示多少行
    preview_limit: usize,
    /// 中央预览区初始高度（rem；拖拽后回写，跨 tab 沿用）
    pub(crate) detail_preview_rem: f32,
    /// 列编辑对话框左栏宽度（px；拖拽后回写）
    pub(crate) column_list_px: f32,

    // ==================== 生成与出口的现场 ====================
    /// 当前结果来自哪套场景（`None` = 单表生成）
    scenario_source: Option<String>,
    /// 最近一次成功落库的表名（出口反馈用）
    landed: Option<String>,
    /// 本会话里已落库的表（切项目时清空——那是另一个库）
    landed_tables: Vec<String>,
    pub(crate) outcome: Option<String>,
    pub(crate) error: Option<String>,
    /// 可导入结构的连接（事件路径加载）
    sources: Vec<SchemaSource>,
    /// 内置场景模板清单（构造时算一次；「从模板新建场景」用）
    scenario_templates: Vec<ScenarioChoice>,
    /// 最近一次**集合生成**用的关系快照（结果还在，关系就还得说得出）
    last_relations: Vec<ScenarioRelation>,
    /// 「落库撞名」确认对话框的状态（`None` = 没开）
    pub(crate) land_pick: Rc<RefCell<Option<LandPick>>>,
    /// 场景落库时被跳过的空场景（回执里要说明「选了却没落」的原因，落完即清）
    pub(crate) scene_skip_note: Option<String>,
    /// 场景编辑对话框上一次保存被挡下的原因（对话框里红字显示）
    pub(crate) scene_name_error: Option<String>,
    /// 导入结构对话框：选中的连接（`None` = 未选）
    import_conn: Rc<RefCell<Option<String>>>,
    import_catalog: Option<Entity<InputState>>,
    import_schema: Option<Entity<InputState>>,
    import_table: Option<Entity<InputState>>,

    // ==================== 后台任务 / 运行日志 ====================
    /// 进行中的后台任务（`None` = 空闲；生成与出口共用）
    job: Option<MockJobWatch>,
    /// 当前任务**提交时**的项目根（出口类任务的写入点也是那一刻快照的）
    job_project: Option<PathBuf>,
    /// 运行日志（最近 [`core_history::HISTORY_LIMIT`] 条，时间倒序）
    pub(crate) runs: Vec<MockRunLog>,
    /// 运行日志是否读到过（区分「还没读」与「读完了是空的」）
    pub(crate) history_loaded: bool,
    /// 运行日志读写在途（后台）
    pub(crate) history_loading: bool,
    /// 运行日志读写失败的原因（成功一次就清掉）
    pub(crate) history_error: Option<String>,

    // ==================== 设计态的加载与落盘 ====================
    /// 工作集是否已从库里读回来（`false` = 读的过程中，此时不建表、不落盘）
    pub(crate) workset_loaded: bool,
    /// 工作集读写失败的原因（落盘失败要能看见，不然「改了没存」没人知道）
    pub(crate) store_error: Option<String>,
    /// 上次成功落盘的指纹（只在节拍里比对，不同才写）
    saved_fingerprint: Option<u64>,
    /// 落盘任务在途（同一时刻只投一次，避免连点堆任务）
    save_inflight: bool,
    /// 落盘节拍泵（面板销毁时随之停止；加载完成才起，故是 `Option`）
    _pump: Option<Task<()>>,

    /// 本会话点过的生成器（目录名，最近在前）
    recent_generators: Vec<(String, bool)>,
    /// 自定义生成器（分组「＋」精调层创建；随工作集落库）
    pub(crate) user_generators: Vec<UserGenerator>,
    /// 三段分组的收起态（默认：工作集与场景集展开、历史收起）。
    ///
    /// 三段是**独立折叠的分组容器**（与「数据对象」「草稿箱」同一形态）：展开段吃满
    /// 剩余高度、段体自己滚；收起段塌成一行头、跟着沉到底。此前是「整页一个滚动条 +
    /// 三段顺序堆叠」——历史一长就把工作集顶出视野，且三段的头会跟着内容滚走。
    pub(crate) workset_collapsed: bool,
    pub(crate) scenes_collapsed: bool,
    pub(crate) history_collapsed: bool,
    /// 上次清空结果是不是切项目造成的
    project_switched: bool,
}

/// 进行中任务的视图侧状态（进度镜像 + 轮询泵句柄 + 计时）。
struct MockJobWatch {
    /// 任务种类（收尾时据此分派结果）
    kind: MockJobKind,
    /// 最近一次拉到的进度
    progress: MockJobProgress,
    /// 已请求取消（按钮转「正在取消…」）
    cancel_requested: bool,
    /// 任务提交时刻（ETA 的分母）。
    ///
    /// **记在视图侧而不是让宿主上报**：宿主那边的时间基准（轮询周期 / 线程调度）与
    /// 视图侧看到的不一定同步，两处时间相减会算出负数。这里只信自己的墙钟。
    started_at: Instant,
    /// 平滑后的「每单位（批 / 张表）耗时」（毫秒）；`None` = 第一个单位还没完成
    unit_ms: Option<f64>,
    /// 上一次前进（或刚起步）的时刻：算出「已经卡了多久」
    last_sample_at: Instant,
    /// 上次唤醒 UI 用的 ETA 秒数（变了才唤醒，不然每 120ms 都要重排一次面板）
    eta_shown: Option<u64>,
    /// 轮询泵（持句柄即存活；任务结束或面板销毁时自动停）
    _pump: Task<()>,
}

impl MockJobWatch {
    /// 剩余时间：均速推算 + 已经卡住的时间。
    ///
    /// 只算均速那一项会让卡住的任务一直报它卡住前的那句（「剩 12 秒」卡了 30 秒还在说 12 秒），
    /// 而 ETA 的意义正是「还要等多久」——卡住也要算进去。
    fn eta(&self) -> Option<Duration> {
        let base = eta_from_unit_ms(
            self.unit_ms,
            self.progress.batches_done,
            self.progress.batches_total,
        )?;
        Some(base + self.last_sample_at.elapsed())
    }
}

/// 交给后台执行器的一件事（运行日志的读与写共用一条路径）。
///
/// `pub(crate)` 而不用私有：`spawn_history` 声明成 `pub(crate)` 却收私有类型会触发
/// `private_interfaces` 警告（`panel/history.rs` 的入参面）。
#[derive(Clone)]
pub(crate) enum HistoryTask {
    /// 读最近若干条
    List,
    /// 删一条后读回
    Delete(String),
    /// 记一次运行后读回
    Record(core_history::RunRecord),
}

/// 后台读的回填形态（与 [`HistoryTask`] 一一对应：三种任务都回一份列表）。
pub(crate) enum HistoryReply {
    /// 运行日志已刷新
    Listed(Vec<MockRunLog>),
}

/// 内置场景模板的条目（面板菜单用）：只留名字与规模，模板本体在生成时按 id 重取。
///
/// 缓存的原因：[`crate::templates::get_builtin_templates`] 会现场构造整套列定义
/// （数百个 `ColumnDef`），每帧重建不划算——「渲染期零 I/O」同样包含「零重活」。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScenarioChoice {
    /// 模板 id（提交任务用）
    pub id: String,
    /// 模板名（菜单与来源文案用）
    pub name: String,
    /// 模板里的表数
    pub table_count: usize,
    /// 模板里的总行数（菜单预览用）
    pub total_rows: u32,
}

impl ScenarioChoice {
    /// 菜单条目文案：`零售电商（5 张表 · 12,000 行）`。
    pub fn menu_label(&self) -> String {
        format!(
            "{}（{} 张表 · {} 行）",
            self.name,
            self.table_count,
            with_thousands(self.total_rows as u64)
        )
    }
}

/// 场景态里的一条表间关系（渲染与测试用的**派生视图**：真身在列的 `dependency` 上）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScenarioRelation {
    /// 子表（持有外键列的表）
    pub child_table: String,
    /// 子列（外键列）
    pub child_column: String,
    /// 父表（被引用的表）
    pub parent_table: String,
    /// 父列（被引用的列，目前只支持自增主键）
    pub parent_column: String,
}

impl ScenarioRelation {
    /// 文案：`orders.user_id → users.id`。
    pub fn label(&self) -> String {
        format!(
            "{}.{} → {}.{}",
            self.child_table, self.child_column, self.parent_table, self.parent_column
        )
    }
}

/// 进度行画在哪一处（D38 的「状态单点」）：单表任务在中央那张表的表头，
/// 集合任务（场景 N 张表 / 批量落库）在右 Dock 的场景清单下——同一时刻只有一处。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobRowScope {
    /// 单表任务（生成 / 三个出口）
    Single,
    /// 集合任务（场景模板 / 批量落库）
    Collection,
}

/// 清单行的状态点：三种落库状态 + 三种生成状态（两者不是一回事——生成的是临时表，
/// 落库的才是项目库里的）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TableStatus {
    /// 已落库（本会话落过）
    Persisted,
    /// 有结果但还没落库
    NotPersisted,
    /// 它引用的父表还没落库（孩子那条路会落空）
    DanglingParent,
    /// 生成中（带百分比）
    Generating,
    /// 生成失败
    Failed,
    /// 还没生成
    Idle,
}

/// 「落库撞名」确认框的现场：整批落点 + 每一处撞名的处理。
///
/// 撞名不能由程序替用户决定——「覆盖」会丢既有表的数据，「改名」会影响下游怎么引用它。
/// 所以先把整批摊开给用户看（每行一个改名输入框 + 一个「覆盖」开关），确定后再一次性提交任务。
///
/// 输入框在**首次渲染**时才建（`InputState` 要 `&mut Window`，而冲突探测发生在点击处理里），
/// 所以这里用 `RefCell<Vec<Option<..>>>` 惰性填：下标与 `conflicts` 一一对应。
pub(crate) struct LandPick {
    /// 待落库的落点（顺序即执行顺序；确定后原样提交，只改被撞名那几条的名字 / 方式）
    pub(crate) items: Vec<LandItem>,
    /// 撞名行（空 = 整批没有冲突，不该开这个框）
    pub(crate) conflicts: Vec<LandConflict>,
    /// 每处撞名的「新表名」输入框（渲染时按需创建）
    pub(crate) inputs: RefCell<Vec<Option<Entity<InputState>>>>,
    /// 每处撞名是否「覆盖」（勾了就用原名整表重建，不看输入框）
    pub(crate) replace: Rc<RefCell<Vec<bool>>>,
    /// 上一次「确定」被挡下的原因（对话框里红字显示；空 = 没有错误）
    pub(crate) error: RefCell<Option<String>>,
}

impl LandPick {
    pub(crate) fn new(items: Vec<LandItem>, conflicts: Vec<LandConflict>) -> Self {
        let count = conflicts.len();
        Self {
            items,
            conflicts,
            inputs: RefCell::new((0..count).map(|_| None).collect()),
            replace: Rc::new(RefCell::new(vec![false; count])),
            error: RefCell::new(None),
        }
    }
}

/// 一处撞名：`schema.原名` → 覆盖，或按用户填的新名新建。
pub(crate) struct LandConflict {
    /// 对应 [`LandPick::items`] 的下标
    pub(crate) index: usize,
    /// 目标 schema（展示 `schema.原名` 用）
    pub(crate) schema: String,
    /// 库里已有的那个表名（= 本次要落的名字）
    pub(crate) original: String,
}

/// 内置场景模板的轻量清单（构造面板时取一次）。
pub(crate) fn builtin_scenario_choices() -> Vec<ScenarioChoice> {
    crate::templates::get_builtin_templates()
        .into_iter()
        .map(|template| ScenarioChoice {
            table_count: template.tables.len(),
            total_rows: template.tables.iter().map(|t| t.row_count).sum(),
            id: template.id,
            name: template.name,
        })
        .collect()
}

impl MockPanel {
    /// 创建面板（宿主在 `cx.new` 中调用；构造不做 I/O）。
    ///
    /// 工作集**空着**开（原型：先有表再有场景，第一张表由用户「＋ 表」建）；
    /// 场景集里放一个**默认场景**——它永远存在，是「还没想过分组的表」的归属地。
    pub fn new(host: Rc<dyn MockHost>, cx: &mut Context<Self>) -> Self {
        let mut panel = Self {
            host,
            tables: Vec::new(),
            current: None,
            next_table_id: 1,
            next_id: 1,
            draft_seq: 0,
            blank: MockTableConfig::default(),
            scenes: Vec::new(),
            next_scene_id: 1,
            focused_scene: None,
            picked_tables: Vec::new(),
            picked_scenes: Vec::new(),
            search_tables: true,
            search_scenes: true,
            config_inputs: std::collections::HashMap::new(),
            column_filters: HashMap::new(),
            repaint_subs: Vec::new(),
            scene_seed_inputs: std::collections::HashMap::new(),
            scene_seed_subs: Vec::new(),
            scene_name_input: None,
            scene_comment_input: None,
            search_input: None,
            preview_cache: None,
            preview_limit: PREVIEW_ROWS,
            detail_preview_rem: 20.0,
            column_list_px: f32::from(ui::COLUMN_GENERATOR_LIST_WIDTH),
            scenario_source: None,
            landed: None,
            landed_tables: Vec::new(),
            outcome: None,
            error: None,
            sources: Vec::new(),
            scenario_templates: builtin_scenario_choices(),
            last_relations: Vec::new(),
            land_pick: Rc::new(RefCell::new(None)),
            scene_skip_note: None,
            scene_name_error: None,
            import_conn: Rc::new(RefCell::new(None)),
            import_catalog: None,
            import_schema: None,
            import_table: None,
            job: None,
            job_project: None,
            runs: Vec::new(),
            history_loaded: false,
            history_loading: false,
            history_error: None,
            workset_loaded: false,
            store_error: None,
            saved_fingerprint: None,
            save_inflight: false,
            _pump: None,
            recent_generators: Vec::new(),
            user_generators: Vec::new(),
            workset_collapsed: false,
            scenes_collapsed: false,
            history_collapsed: true,
            project_switched: false,
        };
        // 设计态在项目库里：读回来之前**不建表**——空内存态会把库里的真数据整体对账掉。
        // 加载完成的回调里才补默认场景与那张待设计的空表（`store::apply_snapshot`）。
        panel.spawn_workset_load(cx);
        panel
    }

    // ==================== 只读访问器（宿主 / 详情 tab / 测试） ====================

    /// 工作集里的全部表（清单按这个顺序画）
    #[cfg(test)]
    pub(crate) fn table_list(&self) -> &[MockTable] {
        &self.tables
    }

    /// 按 id 找表
    pub(crate) fn table(&self, id: u64) -> Option<&MockTable> {
        self.tables.iter().find(|t| t.id == id)
    }

    /// 按 id 找表（可写）
    pub(crate) fn table_mut(&mut self, id: u64) -> Option<&mut MockTable> {
        self.tables.iter_mut().find(|t| t.id == id)
    }

    /// 按**表名**找表（历史重放 / 场景引用校验 / 关系对话框用；表名在项目内唯一）
    pub(crate) fn table_by_name(&self, name: &str) -> Option<&MockTable> {
        self.tables.iter().find(|t| t.config.table_name == name)
    }

    /// 跨表引用的**父表候选**：`(父表名, 该表的自增列名清单)`。
    ///
    /// 只出自增列——引用取值域由父列的 `AutoIncrement { start, step }` 与父表行数**算出**，
    /// 非自增父列算不出域（引擎在生成前直接拒绝），列进候选只会让用户选完再被拦。
    /// 没有自增列的表整张不列。**不排除自己**：同一张表的 `manager_id → id` 是合法自引用
    ///（域由本表行数算出，与「前向引用」同理）。
    pub(crate) fn reference_targets(&self) -> Vec<(String, Vec<String>)> {
        self.tables
            .iter()
            .filter_map(|table| {
                let columns: Vec<String> = table
                    .config
                    .columns
                    .iter()
                    .filter(|c| matches!(c.def.generator, GeneratorConfig::AutoIncrement { .. }))
                    .map(|c| c.def.name.clone())
                    .filter(|name| !name.is_empty())
                    .collect();
                if columns.is_empty() {
                    None
                } else {
                    Some((table.config.table_name.clone(), columns))
                }
            })
            .collect()
    }

    /// 当前在中央编辑的那张表
    pub(crate) fn current_table(&self) -> Option<&MockTable> {
        self.current.and_then(|id| self.table(id))
    }

    /// 当前表配置（中央 / 字段区 / 出口都读它）。
    ///
    /// 工作集为空时给兜底那份——读路径永不 panic；要写请用 [`Self::draft_mut`]。
    pub fn draft(&self) -> &MockTableConfig {
        self.current_table()
            .map(|t| &t.config)
            .unwrap_or(&self.blank)
    }

    /// 当前表配置的可写引用。
    ///
    /// 工作集为空时**先建一张表**再给引用：在空工作集上做列操作，语义上就是
    /// 「隐含新建一张表」，比让调用方各自判断空态要简单，也不会写出幽灵配置。
    pub(crate) fn draft_mut(&mut self) -> &mut MockTableConfig {
        let id = self.ensure_current_table();
        &mut self
            .table_mut(id)
            .expect("ensure_current_table 刚建过这张表")
            .config
    }

    /// 当前表的 id（中央 tab 身份 / 出口定位）；工作集为空时 `None`。
    pub fn config_id(&self) -> Option<u64> {
        self.current
    }

    /// 按 id 读某张表的配置：找不到（tab 指向的表已被删）时给兜底那份，渲染不出错也不 panic。
    pub(crate) fn config_for(&self, id: u64) -> &MockTableConfig {
        self.table(id).map(|t| &t.config).unwrap_or(&self.blank)
    }

    /// 按 id 取配置的可写引用：表不存在时写进兜底那份（不建幽灵表）。
    pub(crate) fn config_mut(&mut self, id: u64) -> &mut MockTableConfig {
        if self.table(id).is_none() {
            return &mut self.blank;
        }
        &mut self.table_mut(id).expect("上面刚判过存在").config
    }

    /// 面板里**全部**表的轻量快照（测试断言「工作集有几张表 · 各自叫什么」用）。
    ///
    /// 返回 `(表 id, 表名, 列数, 行数)`，按创建顺序。
    #[cfg(test)]
    pub(crate) fn config_rows(&self) -> Vec<(u64, String, usize, u64)> {
        self.tables
            .iter()
            .map(|t| {
                (
                    t.id,
                    t.config.table_name.clone(),
                    t.config.columns.len(),
                    u64::from(t.config.options.rows),
                )
            })
            .collect()
    }

    /// 把中央切到某张表（点清单一行 / 打开它）。
    ///
    /// 调用点：① Dock 真正激活某张表的 tab；② 「写」路径的动作（点按钮 / 打字回写 / 生成 / 出口）。
    /// **渲染期不调**：未激活 tab 也会渲染，在 render 里切换会互相抢。
    pub(crate) fn focus_config(&mut self, id: u64) {
        if self.current == Some(id) || self.table(id).is_none() {
            return;
        }
        self.current = Some(id);
        // 结果与提示是上一次生成留下的现场，换表后不再适用
        self.outcome = None;
        self.error = None;
    }

    /// 事件路径置位「下一帧把表名框写成这个值」（导入结构改名用）。
    ///
    /// 输入框还没建时置位会丢，这没关系：`ensure_inputs_for` 建的时候直接取配置里的表名。
    fn set_table_pending(&mut self, id: u64, value: String) {
        if let Some(inputs) = self.config_inputs.get_mut(&id) {
            inputs.pending_table = Some(value);
        }
    }

    /// 行数输入框（当前表的那只；渲染与测试用）
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn rows_input(&self) -> Option<&Entity<InputState>> {
        self.current
            .and_then(|id| self.config_inputs.get(&id))
            .map(|i| &i.rows)
    }

    /// 当前表最近一次生成的结果
    pub fn gen_info(&self) -> Option<&MockGenInfo> {
        self.current_table().and_then(|t| t.run.as_ref())
    }

    /// 当前表生成结果的可写引用（模拟「取样被换掉 / 切项目清结果」用）。
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn current_run_mut(&mut self) -> Option<&mut MockGenInfo> {
        let id = self.current?;
        self.table_mut(id)?.run.as_mut()
    }

    /// 全部有结果的轻量快照（测试断言「每张表各认自己那份结果」用）。
    #[cfg(test)]
    pub(crate) fn results(&self) -> Vec<MockGenInfo> {
        self.generated().map(|(_, run)| run.clone()).collect()
    }

    /// 某张表的「目标表名」输入框（测试用真实输入路径打字的入口）。
    ///
    /// 返回 `Entity`（引用计数克隆，不是快照）：测试在它上面 `set_value`，
    /// 由 `ensure_inputs_for` 挂的订阅写回配置，与用户手打完全同一条路径。
    #[cfg(test)]
    pub(crate) fn table_input_of(&self, id: u64) -> Option<Entity<InputState>> {
        self.config_inputs
            .get(&id)
            .map(|inputs| inputs.table.clone())
    }

    /// 全部有结果的表（测试断言「每张表各认自己那份结果」用）
    #[cfg(test)]
    pub(crate) fn generated(&self) -> impl Iterator<Item = (&MockTable, &MockGenInfo)> {
        self.tables
            .iter()
            .filter_map(|t| t.run.as_ref().map(|run| (t, run)))
    }

    /// 当前结果来自哪套场景（`None` = 单表生成）
    pub fn scenario_source(&self) -> Option<&str> {
        self.scenario_source.as_deref()
    }

    /// 可用的内置场景模板（「从模板新建场景」菜单；构造时算好，渲染期零重活）
    pub fn scenario_templates(&self) -> &[ScenarioChoice] {
        &self.scenario_templates
    }

    /// 最近一次成功文案
    pub fn outcome(&self) -> Option<&str> {
        self.outcome.as_deref()
    }

    /// 最近一次失败原因
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// 最近一次成功落库的表名
    pub fn landed(&self) -> Option<&str> {
        self.landed.as_deref()
    }

    /// 可导入结构的连接
    pub fn sources(&self) -> &[SchemaSource] {
        &self.sources
    }

    /// 是否正在跑后台任务（生成 / 落库 / 导出 / 草稿箱）
    pub fn is_running(&self) -> bool {
        self.job.is_some()
    }

    /// 进行中的任务是否**含生成阶段**（决定「生成中…」文案与取消按钮）
    pub fn is_generating(&self) -> bool {
        self.job.as_ref().is_some_and(|job| job.kind.generates())
    }

    /// 进行中任务的种类（无任务时为 `None`）；面板与测试据此区分量纲（批次 / 张表）。
    pub fn job_kind(&self) -> Option<&MockJobKind> {
        self.job.as_ref().map(|job| &job.kind)
    }

    /// 进行中任务的进度（无任务时为 `None`）
    pub fn job_progress(&self) -> Option<MockJobProgress> {
        self.job.as_ref().map(|job| job.progress)
    }

    /// 进行中任务的剩余时间（ETA）；样本不足 / 不足 1 秒时为 `None`。
    ///
    /// 视图侧只做**读数**：采样在 `poll_job` 里做（那才有「每单位耗时」的样本），
    /// 渲染期不碰时钟，也不让渲染结果依赖渲染那一刻的时间。
    pub fn job_eta(&self) -> Option<Duration> {
        self.job.as_ref()?.eta()
    }

    /// 任务快照（状态栏读它：文案 / 百分比 / ETA / 能不能取消一次拿全）。
    pub fn job_status(&self) -> Option<MockJobStatus> {
        let job = self.job.as_ref()?;
        Some(MockJobStatus {
            progress: job.progress,
            eta: self.job_eta(),
            cancellable: job.kind.generates(),
            cancel_requested: job.cancel_requested,
        })
    }

    /// 清单行的进度形态（工作集表名那一行下缘那条线的数据来源）。
    ///
    /// `index` = 这一行在**集合**里的位置（集合任务按张推进；单表任务不看它）。
    /// 判定本身是纯函数 [`row_progress_of`]，这里只负责把「是不是任务目标」算出来。
    pub fn row_progress(&self, table: &str, index: usize) -> Option<RowProgress> {
        let job = self.job.as_ref()?;
        let is_target = self.current_table().map(|t| t.config.table_name.as_str()) == Some(table);
        row_progress_of(job.kind.by_table(), job.progress, index, is_target)
    }

    /// 已请求取消（按钮文案转「正在取消…」）
    pub fn cancel_requested(&self) -> bool {
        self.job.as_ref().is_some_and(|job| job.cancel_requested)
    }

    // ==================== 事件路径入口 ====================

    // 项目已切换：作废与旧项目绑定的生成结果与出口反馈（`cleared` = 宿主刚清掉的临时表数）。
    //
    // 为什么必须作废：宿主在切项目时删掉了本进程的 mock 临时表（内存库是进程级单例，
    // 不切项目就会一直在），`gen_info` 里的临时表名已经指向不存在的表——留着它，
    // 用户下一次点「导出 / 落库」只会拿到一个难懂的「表不存在」。
    //

    pub(crate) fn ensure_inputs_for(
        &mut self,
        id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.config_inputs.contains_key(&id) {
            let config = self.config_for(id);
            let initial_name = config.table_name.clone();
            let initial_rows = config.options.rows.to_string();
            let initial_seed = config
                .options
                .seed
                .map(|seed| seed.to_string())
                .unwrap_or_default();

            let table = cx.new(|cx| InputState::new(window, cx).placeholder(tr("目标表名")));
            table.update(cx, |s, cx| s.set_value(initial_name, window, cx));
            let rows = cx.new(|cx| InputState::new(window, cx).placeholder(tr("行数")));
            rows.update(cx, |s, cx| s.set_value(initial_rows, window, cx));
            let seed = cx.new(|cx| InputState::new(window, cx).placeholder(tr("随机种子")));
            seed.update(cx, |s, cx| s.set_value(initial_seed, window, cx));
            let comment =
                cx.new(|cx| InputState::new(window, cx).placeholder(tr("落库时写入表注释")));
            comment.update(cx, |s, cx| {
                s.set_value(config.table_comment.clone(), window, cx)
            });

            let mut subs = Vec::new();
            // 打字即写回**这一份**配置：闭包带配置 id，配置被换出活动位也不会串到别的表。
            // 右 Dock 清单行与中央 tab 标题都读 `draft`（不是输入框），不订阅就会出现
            // 「从按下第一个键到点生成之前，用户眼里的表名与刚打的名字是两个值」。
            subs.push(
                cx.subscribe(&table, move |panel, emitter, ev: &InputEvent, cx| {
                    if !matches!(ev, InputEvent::Change) {
                        return;
                    }
                    // 软校验：打到一半的非法值（空串 / 含空格）不写回、也不报错——
                    // 报错留给「生成」那一刻（`sync_inputs`），打字途中刷红字只会干扰输入
                    if let Ok(name) = validate_table_name(&emitter.read(cx).value()) {
                        let old = panel.config_for(id).table_name.clone();
                        if old != name {
                            panel.config_mut(id).table_name = name.clone();
                            // 引用按表名存：改名要跟着改，否则关系静默断掉
                            panel.retarget_references(&old, &name);
                            cx.notify();
                        }
                    }
                }),
            );
            subs.push(
                cx.subscribe(&rows, move |panel, emitter, ev: &InputEvent, cx| {
                    if !matches!(ev, InputEvent::Change) {
                        return;
                    }
                    if let Ok(value) = parse_rows(&emitter.read(cx).value()) {
                        let target = panel.config_mut(id);
                        if target.options.rows != value {
                            target.options.rows = value;
                            cx.notify();
                        }
                    }
                }),
            );
            subs.push(
                cx.subscribe(&seed, move |panel, emitter, ev: &InputEvent, cx| {
                    if !matches!(ev, InputEvent::Change) {
                        return;
                    }
                    if let Ok(value) = parse_seed(&emitter.read(cx).value()) {
                        let target = panel.config_mut(id);
                        if target.options.seed != value {
                            target.options.seed = value;
                            cx.notify();
                        }
                    }
                }),
            );
            // 注释没有校验：它就是一段自由文本（空串 = 没写），落库时空的自动跳过
            subs.push(
                cx.subscribe(&comment, move |panel, emitter, ev: &InputEvent, cx| {
                    if !matches!(ev, InputEvent::Change) {
                        return;
                    }
                    let value = emitter.read(cx).value().to_string();
                    let target = panel.config_mut(id);
                    if target.table_comment != value {
                        target.table_comment = value;
                        cx.notify();
                    }
                }),
            );

            self.config_inputs.insert(
                id,
                ConfigInputs {
                    table,
                    rows,
                    seed,
                    comment,
                    pending_table: None,
                    _subs: subs,
                },
            );
        }
        let pending = self
            .config_inputs
            .get_mut(&id)
            .and_then(|inputs| inputs.pending_table.take());
        if let (Some(value), Some(input)) = (
            pending,
            self.config_inputs
                .get(&id)
                .map(|inputs| inputs.table.clone()),
        ) {
            // `set_value` 不发 Change 事件：这里的回填不会回头触发上面的写回（无回环）
            input.update(cx, |s, cx| s.set_value(value, window, cx));
        }
        // 场景集的种子输入框（每个场景一只；懒创建，初值取场景自己的 seed）
        let live_scenes: Vec<u64> = self.scenes.iter().map(|scene| scene.id).collect();
        self.scene_seed_inputs
            .retain(|id, _| live_scenes.contains(id));
        let scene_seeds: Vec<(u64, String)> = self
            .scenes
            .iter()
            .map(|scene| {
                (
                    scene.id,
                    scene.seed.map(|seed| seed.to_string()).unwrap_or_default(),
                )
            })
            .collect();
        for (scene_id, initial) in scene_seeds {
            if self.scene_seed_inputs.contains_key(&scene_id) {
                continue;
            }
            let state = cx.new(|cx| InputState::new(window, cx).placeholder(tr("场景种子")));
            state.update(cx, |s, cx| s.set_value(initial, window, cx));
            // 打字即写回这个场景自己的 seed（闭包带场景 id，切场景不会串）
            let sub = cx.subscribe(&state, move |panel, emitter, ev: &InputEvent, cx| {
                if !matches!(ev, InputEvent::Change) {
                    return;
                }
                let Ok(value) = parse_seed(&emitter.read(cx).value()) else {
                    return;
                };
                if let Some(scene) = panel.scenes.iter_mut().find(|s| s.id == scene_id)
                    && scene.seed != value
                {
                    scene.seed = value;
                    cx.notify();
                }
            });
            self.scene_seed_subs.push(sub);
            self.scene_seed_inputs.insert(scene_id, state);
        }
        if !self.column_filters.contains_key(&id) {
            let state =
                cx.new(|cx| InputState::new(window, cx).placeholder(tr("筛选列（列名 / 生成器）")));
            // 搜索词一变就重画：输入框自己会重绘，但列卡片是面板画的
            let sub = cx.subscribe(&state, |_panel, _input, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    cx.notify();
                }
            });
            self.repaint_subs.push(sub);
            self.column_filters.insert(id, state);
        }
        // 清单搜索框（工具栏下方 / 清单顶部；搜索词一变就重画，与 `column_filter` 同一订阅模式）
        if self.search_input.is_none() {
            let state = cx.new(|cx| InputState::new(window, cx).placeholder(tr("搜索表名")));
            self.search_input = Some(state);
        }
    }
}
