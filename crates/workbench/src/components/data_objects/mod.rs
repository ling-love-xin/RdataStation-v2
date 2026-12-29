//! 数据对象清单：所有可参与分析的对象，归一成一份可排序、可分组的行模型。
//!
//! 面板（右侧 Dock）与对话框（`source_picker`）读**同一份取数**，只是呈现不同：
//! 面板常驻、行上带「通道 + 状态」，对话框是一次性的模态树。这里只做**归一**，
//! 不做 I/O 之外的判断，也不碰渲染——渲染分支写在各视图里。
//!
//! ## 为什么单独成模块
//!
//! 现状是「每种来源各自在对话框里拼行」，面板要复用时只能抄一遍取数与身份规则，
//! 两份一旦漂移就会出现「对话框里有、面板里没有」这种最难解释的差异。所以先抽
//! 出与视图无关的一层：**对象 = 身份 + 名字 + 通道 + 寿命 + 状态**，谁渲染都读它。
//!
//! ## 与资产模块的边界
//!
//! 资产是**受管成果**（有版本、只读、名字不带前缀），它也可以参与分析，但只取
//! **最新版本**；要用旧版本数据得先在资产管理里回退。所以资产行**不给版本选择**
//! 控件，只在行上标 `v{n}`，让用户知道自己读的是哪一版。

use std::collections::{BTreeMap, BTreeSet, HashMap};

use crate::panels::Shared;

/// 分组按**对象形态**排（三段：源 / 表 / 文件）：段是目录树的固定锚点，
/// 段内递归展开 catalog → schema → 表。业务身份（资产 / 未登记 / 结果集…）只写进行内小标，
/// 不再叠可用性判定、选用态或「参与分析 / 可加入」子段。
///
/// 合并路径（取代 2026-11-18 的六段口径）：
/// 已挂载的源 + 源库表 → 源；未登记 + 表（资产）+ 临时表 → 表；文件 → 文件。
/// 段内次序按名字 + 身份键稳定排序（`sort_key`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Group {
    /// 源：实例本体 `analytics` 与外部 ATTACH catalog（网络库 / 库文件），
    /// 含已挂载节点与未挂载候选（登记连接 / 登记库文件）。层级 catalog → schema → 表。
    Source,
    /// 表：`memory.rds_tmp` 下的临时表（结果集 / 载入副本）。层级 schema → 表。
    Table,
    /// 文件：文件源 schema 下的视图 / 物化表，以及无 catalog 的文件型资产（快照）。
    File,
    /// 云：远端 / 云上数据源接入位；当前仅占位，后期支持。
    Cloud,
}

impl Group {
    /// 段的固定顺序（**唯一权威**）。
    ///
    /// 此前顺序有三份：枚举声明（`Ord` 派生）、`order()` 的 match、视图里手写的
    /// chips 数组——加一段时只要漏改一处，排序与筛选就会各说各话。现在只留这一份：
    /// 排序直接用派生 `Ord`（声明顺序 = 段顺序），chips 遍历本常量，
    /// `groups_list_all_in_ord_order` 用例保证「常量顺序 = `Ord` 顺序」不被写歪。
    pub const ALL: [Self; 4] = [Self::Source, Self::Table, Self::File, Self::Cloud];

    pub fn title(self) -> &'static str {
        match self {
            Self::Source => "源",
            Self::Table => "表",
            Self::File => "文件",
            Self::Cloud => "云",
        }
    }
}

/// 面板目录树里的一个节点（也用于搜索与工作集，故带稳定身份）。
///
/// 这是实例目录事实的分离投影：不再携带可用性判定、选用态或状态文案；
/// 挂载与否只作为节点事实（`mounted`）供树画法与动作位使用。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Object {
    /// 稳定身份（业务键）：同名不同来源必须能区分
    pub key: String,
    pub name: String,
    /// 副标题（驱动 / 表数 / 路径 / 版本说明）
    pub note: String,
    pub group: Group,
    /// 是否为普通视图（DuckDB `VIEW`）：驱动图标 / 计数等行为。
    /// 物化视图、基表、文件源行均为 `false`——行内不再用文字小标区分身份。
    pub view: bool,
    /// 这个源 catalog 是否已挂进分析实例（未挂载候选为 `false`）。
    /// 表 / 文件叶子恒为 `true`。
    pub mounted: bool,
    /// 这一行在 SQL 里怎么引用（**带双引号的实际标识符**，铁律 G 第 30 条）。
    ///
    /// 只给"已经在分析实例里可见"的对象（`rds_tmp` 临时表 / `analytics.main` 表 / `f_*`）；
    /// 源库表、联邦源要带连接上下文才拼得出，这里给 `None`——宁可空着，也不给一个
    /// 抄下去就跑不通的引用名。
    pub sql_ref: Option<String>,
}

/// 目录树节点的形态：与导航栏 `NavNodeKind` 同构，描述「这一层在树里是什么」。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeKind {
    /// 三段段标题（源 / 表 / 文件）：固定锚点，段内递归展开。
    Section,
    /// 源 catalog（实例本体 `analytics`、外部 ATTACH catalog、网络 / 文件库连接）。
    Source,
    /// Catalog（数据库名，连接行下面那一层）。
    Catalog,
    /// Schema（源库 / 分析库的 schema 分段）。
    Schema,
    /// 类别文件夹（`表` / `视图`，对齐导航栏 `NavFolder`）：schema 下一层、表叶子的父层。
    ///
    /// 空组不出行；组默认展开（首次展开 schema 时组已是打开态，点击次数不变）。
    Folder,
    /// 表 / 视图叶子。
    Table,
    /// 列叶子（表 / 视图下一层；只有**已加载**的对象才有）。
    Column,
    /// 文件源节点（`memory` 里的 `src_*` / 内置 `project` / `global` schema）。
    FileSource,
    /// 文件 / 资产叶子。
    File,
    /// 云段占位叶子（后期支持，非真实目录对象）。
    Cloud,
}

/// 对象在 DuckDB 元数据里的**原始事实**（属性窗逐条列用）。
///
/// 与 [`Node::stat`] 的分工：`stat` 是行内那一格拼好的**一串字**，`facts` 是**原始值**——
/// 属性窗要按字段分列（注释 / 估算行数 / 列数 / 定义 SQL），不能从拼好的字符串反解析。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ObjectFacts {
    /// `duckdb_tables()/duckdb_views()/duckdb_columns()` 上的 `comment`
    pub comment: Option<String>,
    /// `estimated_size`（DuckDB 的估算行数；视图没有）
    pub estimated_rows: Option<i64>,
    /// `column_count`（元数据里的列数；列行自身为 `None`）
    pub column_count: Option<i64>,
    /// 视图 / 表的定义 SQL（`duckdb_views().sql` 等）
    pub definition_sql: Option<String>,
    /// 表源码方的依赖清单（只有表段临时表有；来自 `analysis_table_sources.requires_json`）
    pub requires: Vec<engine::duckdb::temp_table::requires::RecipeDep>,
}

impl ObjectFacts {
    /// 从快照里的一条对象抄出事实（空串按「没有」处理，界面不显示空引号）。
    fn of(object: &engine::duckdb::catalog::CatalogObject) -> Self {
        Self {
            comment: object
                .comment
                .clone()
                .filter(|comment| !comment.trim().is_empty()),
            estimated_rows: object.estimated_size,
            column_count: Some(object.column_count),
            definition_sql: object.sql.clone().filter(|sql| !sql.trim().is_empty()),
            requires: Vec::new(),
        }
    }
}

/// 目录树节点（递归 `children`，对齐导航栏 `NavNode` 的形状）。
///
/// 全树在 `tree()` 里一次装成：子层一律取自[`Collected::catalog_objects`]
/// （`duckdb_tables()/duckdb_views()/duckdb_columns()` 的快照，含远端 ATTACH 的库），
/// 所以没有"待列举"的节点——**展开只翻本地这份数据，不触发任何远端往返**，
/// 也就没有回执回填、没有按源分派的列举任务。
///
/// - `loaded`：该行对应的对象在快照里是否存在（未挂载的源 / 未加载的表为 `false`，
///   展开后是空层，不编造行）；
/// - `error`：这一行为什么没有子层（未挂载 / 挂了但快照取失败），有值时展示可读原因。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Node {
    /// 稳定身份（与 [`Object::key`] 同一套业务键）。
    pub key: String,
    /// 节点展示名。
    pub name: String,
    /// 形态。
    pub kind: NodeKind,
    /// 段归属（源 / 表 / 文件）。
    pub group: Group,
    /// 节点挂载事实（源 catalog 是否已挂进实例；表 / 文件叶子恒真）。
    pub mounted: bool,
    /// 节点行数据；`Section` / `Catalog` / `Schema` 这类纯容器为 `None`。
    pub object: Option<Object>,
    /// 行内**最右**那一格：统计（catalog `N 个 schema`、schema `N 张表`、表 `N 行 · N 列`、
    /// 视图 `N 列`）或列的数据类型。行数等运行时统计取不到时留空；schema / 表数来自目录快照，`0` 是真实值。
    pub stat: String,
    /// 同一行的原始事实（属性窗用；`stat` 是给人看的一串字，这里是可逐条列的值）。
    pub facts: ObjectFacts,
    /// 子节点（递归）。
    pub children: Vec<Node>,
    /// 子层是否已加载（`false` = 源未挂载 / 表没进快照）。
    pub loaded: bool,
    /// 没有子层的原因（有值时展示错误占位）。
    pub error: Option<String>,
}

impl Node {
    /// 构造本地内联节点（`loaded = true`，无子节点）。
    pub fn leaf(object: Object, kind: NodeKind, children: Vec<Node>) -> Self {
        let mounted = object.mounted;
        let group = object.group;
        let key = object.key.clone();
        let name = object.name.clone();
        Self {
            key,
            name,
            kind,
            group,
            mounted,
            object: Some(object),
            stat: String::new(),
            facts: ObjectFacts::default(),
            children,
            loaded: true,
            error: None,
        }
    }

    /// 容器节点（段标题 / catalog / schema），不带行数据。
    pub fn container(
        key: String,
        name: String,
        kind: NodeKind,
        group: Group,
        children: Vec<Node>,
        mounted: bool,
    ) -> Self {
        Self {
            key,
            name,
            kind,
            group,
            mounted,
            object: None,
            stat: String::new(),
            facts: ObjectFacts::default(),
            children,
            loaded: true,
            error: None,
        }
    }

    /// 补上最右那一格（统计 / 列类型）。装配处链式调用，省去每处改构造签名。
    pub fn with_stat(mut self, stat: impl Into<String>) -> Self {
        self.stat = stat.into();
        self
    }

    /// 补上原始事实（属性窗用）。
    pub fn with_facts(mut self, facts: ObjectFacts) -> Self {
        self.facts = facts;
        self
    }

    /// 纯叶子（无子节点）。
    pub fn leaf_only(object: Object, kind: NodeKind) -> Self {
        Self::leaf(object, kind, Vec::new())
    }

    /// 当前是否真的有子节点。
    pub fn has_children(&self) -> bool {
        !self.children.is_empty()
    }

    /// 行首是否显示展开箭头。
    ///
    /// 已挂载的 catalog / schema / 文件源即使暂时没有子行，也仍是可展开容器（展开后显示空态）；
    /// 但未挂载的源 / 文件源根与导航栏里未连接的连接根一致，不提供对象树展开，避免伪造子层。
    /// 挂载失败原因由行副标题、状态色、tooltip 和右键操作承担。
    pub fn expandable(&self) -> bool {
        if matches!(
            self.kind,
            NodeKind::Source | NodeKind::Catalog | NodeKind::FileSource
        ) && !self.mounted
        {
            return false;
        }

        !self.children.is_empty()
            || matches!(
                self.kind,
                NodeKind::Source
                    | NodeKind::Catalog
                    | NodeKind::Schema
                    | NodeKind::FileSource
                    | NodeKind::Folder
            )
    }

    /// 按 key 递归找子节点（含自身），返回可变引用。
    pub fn find_mut(&mut self, key: &str) -> Option<&mut Node> {
        if self.key == key {
            return Some(self);
        }
        self.children
            .iter_mut()
            .find_map(|child| child.find_mut(key))
    }

    /// 递归清点整棵树里的叶子行（含自身；容器不计）。供计数 / 取样回查复用。
    pub fn collect_objects(&self, out: &mut Vec<Object>) {
        if let Some(object) = &self.object {
            out.push(object.clone());
        }
        for child in &self.children {
            child.collect_objects(out);
        }
    }
}

/// 在整棵树（数组根）里按 key 递归找可变节点，含根层。
pub fn find_mut_node<'a>(nodes: &'a mut [Node], key: &str) -> Option<&'a mut Node> {
    nodes.iter_mut().find_map(|node| node.find_mut(key))
}

impl Group {
    /// 行首图标：**段决定形状**——扫一眼就知道这是库、表还是文件，
    /// 不用去读通道文案（原型 07 的 14px 图标列）
    pub fn icon(self) -> gpui_kit::assets::IconName {
        use gpui_kit::assets::IconName;
        match self {
            Self::Source => IconName::Database,
            Self::Table => IconName::Table,
            Self::File => IconName::FileSpreadsheet,
            Self::Cloud => IconName::Cloud,
        }
    }
}

impl Object {
    /// 升序排序键：先分组、再名字（同名按身份兜底，保证稳定）。
    ///
    /// 分组维度直接用 [`Group`] 的派生 `Ord`（= 声明顺序）：不再经 `order() -> u8`
    /// 转一道，免得「枚举加在哪」与「数字写几」各自为政。
    pub fn sort_key(&self) -> (Group, String, String) {
        (self.group, self.name.clone(), self.key.clone())
    }

    /// 行首图标：段决定形状（库 / 表 / 文件）。
    pub fn icon(&self) -> gpui_kit::assets::IconName {
        self.group.icon()
    }

    /// 这一行是不是普通视图（`VIEW`）：物化表 / 基表返回 `false`。
    pub fn is_view(&self) -> bool {
        self.view
    }
}

/// 联邦会话里的一条源（面板「本次会话」段用）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionSource {
    /// 会话主人（文档 / 面板身份）：同一个别名可能在多个会话里同时存在，身份必须带它
    pub owner: String,
    pub alias: String,
    /// 这个源来自哪条连接（`mounted.source.conn_id`；加速档就是自己的 conn_id）。
    ///
    /// `None` = 说不出归属（只可能是老调用方），此时只能按会话单出一行。
    /// 有归属且该连接已在连接清单里 = 这条事实由**连接行**承载，会话行不再单出（K2）。
    pub conn_id: Option<String>,
    /// 挂上时的说明（表数量之类）
    pub note: String,
    /// 挂载失败的原话（引擎侧不翻译，界面也不改写）
    pub failed: Option<String>,
}

/// 源库连接（「源」段的一级行）。
///
/// 只带**展示信息**：表清单在 `catalog_objects` 快照里，归集时不该为每条连接多查一遍。
///
/// 收不收进面板由 `fed` 定（= 已注册成分析源，铁律 B 组第 4 条）：注册了但这一刻
/// 没连上的库也照样列（行上写「未连接」，不给展开）；没注册的一律不列——
/// 那是数据库导航栏的对象，不是分析源。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnRow {
    pub id: String,
    pub name: String,
    /// 驱动 · 主机（可空段略去）
    pub note: String,
    /// 运行时是否已连上（连不上就没有表可列，行不可展开）
    pub connected: bool,
    /// 驱动 id（判「文件库」用：sqlite / duckdb 的本体是一个文件，不是网络库）
    pub driver: String,
    /// 库名 / 文件路径（`database` 字段；文件库驱动时是裸路径）
    pub database: Option<String>,
    /// **有没有 ATTACH 能力**（= 这个驱动能不能被 DuckDB 挂进联邦库）。
    ///
    /// 两类源行靠它分流（铁律第 42 条）：能力者行尾给「挂载 / 卸载」一个动作位；
    /// 无能力且已登记的只给小标「已登记」，**不给挂载**（永远挂不上）。
    /// 判据统一走 `AccelKind::from_db_type`（2026-11-27 起这也是「能不能做源」的唯一判据，
    /// 连接记录上不再有 `use_duckdb_fed` 开关）。
    pub attach_capable: bool,
    /// 登记状态 = 项目库 `analysis_sources` 里有这一条（「项目级意图」）。
    ///
    /// **只认这一份**：能不能做源看驱动（[`Self::attach_capable`]），
    /// 要不要用它当源只看这里的登记行（2026-11-27 解耦后连接记录上没有开关字段）。
    /// 登记了但连接不在清单里的，走 `reg:<id>` 行。
    pub registered: bool,
    /// 这条连接现在**还缺什么才能挂**（`None` = 不缺）。两层分开说：
    ///
    /// - 能力层（本机有没有）：来自 `accel::extension_state`（上次挂载失败的引擎原话）；
    /// - 策略层（这个项目启没启用）：来自 `extensions::project_gate_by_extension`。
    ///
    /// 为什么在行上带：三层模型里「源层」要能回答"这条源为什么挂不上、该找谁"。
    /// 只在点挂载时才报错的话，用户对着一排「未挂载」看不出哪条是缺插件、哪条是没开开关。
    pub ability: Option<String>,
}

/// 资产清单里的一行（只读，只给最新版本）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssetRow {
    pub name: String,
    pub version: u32,
    /// 资产面板那行尾部字段（行数 / 大小之类），原样带过来，不在这里重算
    pub detail: String,
    /// 本体在 `resources/` 下的相对路径（`None` = 引用型 / 旧行没登记）
    pub payload_rel_path: Option<String>,
    /// 存档库里的行 id：升级到全局时写进 `origin_ref`，作为全局版本的「上游」。
    pub resource_id: String,
    /// 表型资产在项目 DuckDB 里的实际表名（`None` = 文件型）。
    pub analytics_table: Option<String>,
}

/// 分析库表清单的一项：`schema` + 表名（store 侧定义，面板只读）。
///
/// 清单必须带 schema：面板 `analytics` 子树按**真实 schema** 分层
/// （`main` / `rds_archive` / `mock` / `mock_场景名` …），只回裸表名就只能按形态猜。
pub type AnalysisTableRow = engine::persistence::project_db::AnalysisObject;

/// 一次取数的结果（面板与对话框共用）。
///
/// 连接行只带展示信息；表 / 视图 / 列一律来自 [`Self::catalog_objects`]（DuckDB 元数据快照）。
pub struct Collected {
    /// 已连接的源库连接（`connected` 为真的那些）
    pub connections: Vec<ConnRow>,
    /// 当前项目的分析库表清单（**带 schema**，来源 `ProjectDatabaseManager::list_analysis_objects`）。
    ///
    /// ⚠️ 只有 [`Self::project_open`] 为真时这份清单才是**权威全集**：没开项目时它必然是
    /// 空的（没有库可查），此时不能拿它判「某张表不在了」——否则每个表型资产都会被误标失效。
    pub analysis_tables: Vec<AnalysisTableRow>,
    /// 读表清单失败的原因（`None` = 读到了，或本来就没项目）。
    ///
    /// 单独留一份而不是把错误塞进空的 `analysis_tables`：空清单有两种含义
    /// （库里真没表 / 没读到），拿同一个空 `Vec` 表达会让用户对着"空库"找半天。
    pub tables_error: Option<String>,
    /// 有没有打开项目（决定 `analysis_tables` 能不能当「表在不在」的判据）
    pub project_open: bool,
    /// 进程单例里加载进来的文件（视图与库文件都算）：`(别名, 原路径)`。
    /// 来源是 engine 的文件索引（不是面板自记的一份）；视图不物化，所以只记名字与出处。
    pub loaded_files: Vec<(String, String)>,
    /// 资产清单（由资产面板的已载行填；空 = 资产面板还没载过）
    pub assets: Vec<AssetRow>,
    /// 联邦会话里已挂上的源
    pub session_sources: Vec<SessionSource>,
    /// 本地加速会话已挂上的源（`owner` = 源连接 id；`alias` 已翻译成连接显示名）
    pub accel_sources: Vec<SessionSource>,
    /// 项目库 `analysis_sources` 的登记行（源段的「意图侧」）。
    ///
    /// 只存**项目级**意图；会话级加源不写库（切项目即清，写进去只会留假记录）。
    /// 登记行是「要不要用它当源」的唯一持久状态（2026-11-27 起不再有连接开关兜底）。
    pub registered_sources: Vec<engine::persistence::analysis_sources::AnalysisSourceRow>,
    /// 项目库 `analysis_file_sources` 的登记行（文件源，一源一个 `src_*` schema）。
    ///
    /// 与 [`Self::registered_sources`] 分开两份：数据库源挂的是连接（`analysis_sources`），
    /// 文件源挂的是项目分析库里的 schema（`analysis_file_sources`），生命周期与动作不同。
    pub file_sources: Vec<engine::persistence::analysis_file_sources::FileSourceRow>,
    /// 项目分析库里 `src` / `src_*` schema 的**实际产物**（`information_schema` 真相源）。
    ///
    /// 登记行说「应该有什么」，这份说「现在真有什么」：按 `schema` 分组后与登记对账，
    /// 差一个就是「登记还在、schema 没了」（重建 / 移除两条路）。
    pub file_source_objects: Vec<engine::duckdb::file_source::InstalledObject>,
    /// 清点文件源失败的原因（`None` = 读到了，或本来就没项目）。
    pub file_source_error: Option<String>,
    /// 此刻实例上**真挂着**的 catalog 别名（`duckdb_databases()` 事实）。
    ///
    /// 源层图标亮不亮只认这一份：亮 = 这个别名现在能查；不亮 = 登记了但没挂。
    /// 不看 `analysis_mount_state`——那是"上次尝试的结果"，不是当下事实。
    pub attached_aliases: Vec<String>,
    /// 每个 catalog 的 `schema → 表 / 视图（含列）`（一次全量读）：源 / 表 / 文件三段
    /// 的子树直接内联，**列跟着对象一起下来**（`duckdb_columns()` 同一次 collect 读完）。
    pub catalog_objects: BTreeMap<String, Vec<engine::duckdb::catalog::CatalogObject>>,
    /// 每个 catalog 的 schema 名单（含空 schema）；与 [`Self::catalog_objects`] 分开，
    /// 避免没有表的 schema 在树上失去展开位。
    pub catalog_schemas: BTreeMap<String, Vec<String>>,
    /// 表段的**记录驱动**名单（`analysis_table_sources`）：一行一张临时表的配方。
    ///
    /// 「表在不在」由 `catalog_objects`（`memory.rds_tmp`）判，不在这一份里——两份各管一件事：
    /// 名单归登记、三态归实例事实。
    pub table_sources: Vec<engine::persistence::analysis_table_sources::TableSourceRow>,
    /// 上次挂载失败的原话（登记行 id → 原因）：源层图标第三态（红）用它。
    pub mount_failures: Vec<(String, String)>,
}

impl Collected {
    /// 只填连接数的小构造（测试与「只想知道有几条连接」的调用方用）。
    pub fn empty() -> Self {
        Self {
            connections: Vec::new(),
            analysis_tables: Vec::new(),
            tables_error: None,
            // 没开项目：`analysis_tables` 不是权威全集，别拿它判失效
            project_open: false,
            table_sources: Vec::new(),
            loaded_files: Vec::new(),
            assets: Vec::new(),
            session_sources: Vec::new(),
            accel_sources: Vec::new(),
            registered_sources: Vec::new(),
            file_sources: Vec::new(),
            file_source_objects: Vec::new(),
            file_source_error: None,
            attached_aliases: Vec::new(),
            catalog_objects: BTreeMap::new(),
            catalog_schemas: BTreeMap::new(),
            mount_failures: Vec::new(),
        }
    }
}

/// 原始清单 → 行模型（纯函数：不读盘、不查库，便于钉住身份与分组规则）。
pub fn objects(collected: &Collected) -> Vec<Object> {
    let mut out = Vec::new();

    // 源层 = **登记表逐行**（`analysis_attach_sources`：一行一个节点，2026-12-20 拍板）。
    //
    // 为什么不再按"连接 / 会话 / 加速档"分四种行摆：一条登记行就是一条 `ATTACH` 的完整参数，
    // 挂不挂是运行态事实，不该靠"行从哪来"表达。别名是身份、显示名是正文旁的副标题，
    // 图标三态由 `mounted` + 上次失败原话决定（`Node.error` 那一侧）。
    //
    // 未挂载的登记行**必须留在面板**：它就是要被点亮的那个空槽，右键挂载即可；
    // 停用（`enabled = 0`）也照列（图标不亮、可挂），不然"停用"等于从视野里删掉。
    //
    // 分析库底座（`analytics`）排最前：常驻、不可卸载，右键只有"打开"。
    for base in engine::duckdb::federation::session::bases() {
        let is_project = base.alias == engine::duckdb::federation::session::PROJECT_BASE_ALIAS;
        out.push(Object {
            key: format!("base:{}", base.alias),
            // 行面与登记行同一条规则：主文本 = catalog 别名，副文本 = 人话名。
            // 库文件路径不进行面（一长串路径会把别名挤成 0 宽，实机反馈 2026-12-21），
            // 要看路径走右键 / 洞察——行上只留「这是什么」。
            name: base.alias.clone(),
            note: if is_project {
                "项目分析库".to_string()
            } else {
                // 除项目分析库外的底座（将来可能出现）：按「底座」称呼它，不编一个野中文名
                "分析库底座".to_string()
            },
            group: Group::Source,
            view: false,
            mounted: true,
            sql_ref: None,
        });
    }

    for row in &collected.registered_sources {
        let mounted = collected
            .attached_aliases
            .iter()
            .any(|alias| alias == &row.alias);
        out.push(Object {
            key: reg_source_key(&row.alias),
            name: row.alias.clone(),
            note: row.name.clone(),
            group: Group::Source,
            view: false,
            mounted,
            // 别名不是引用名：叶子（表）才拼 `<别名>.<schema>.<表>`
            sql_ref: None,
        });
    }

    // 文件源（`analysis_file_sources` 登记行 + 内置 `project` / `global` → 会话库 `memory` 里的 schema）。
    //
    // v4 起归文件层：它也是一个「可以展开出表的位置」，只是表不在源库、
    // 而在会话库 memory 里（读文件建出来的视图 / 物化表，退出即失）。判「能不能展开」不看连接，
    // 看 schema 这一刻在不在：登记还在、schema 没了 → 行留着说原因（重建 / 移除两条路）。
    for row in &collected.file_sources {
        let objects: Vec<&engine::duckdb::file_source::InstalledObject> = collected
            .file_source_objects
            .iter()
            .filter(|object| object.schema == row.schema_name)
            .collect();
        let installed = !objects.is_empty();
        let reason: Option<String> = match (&collected.file_source_error, installed) {
            // 清点失败 ≠ 源没了：说清是"没读到"，别让用户去删一个其实还在的源
            (Some(error), _) => Some(format!("会话库读不到：{error}")),
            // 未挂载：登记行里有**上次挂成几张**（`table_count`，挂载成功后写的），
            // 比只说"没有 schema"有用——用户能分清"从未挂过"和"挂过但对象没了"。
            (None, false) if row.table_count > 0 => Some(format!(
                "未挂载 · 上次挂成 {} 张 · 需重新挂载",
                row.table_count
            )),
            (None, false) => Some(format!(
                "会话库里没有 schema `{}` · 重新挂载这个源",
                row.schema_name
            )),
            (None, true) => None,
        };
        let views = objects.iter().filter(|object| object.is_view()).count();
        let note = match &reason {
            Some(reason) => reason.clone(),
            None => format!(
                "文件源 · {} 个根 · {} 表（{} 视图 / {} 物化）· {}",
                row.roots.len(),
                objects.len(),
                views,
                objects.len() - views,
                row.schema_name
            ),
        };
        out.push(Object {
            key: file_source_key(&row.schema_name),
            name: row.display_name.clone(),
            note,
            group: Group::File,
            view: false,
            mounted: installed,
            // 行本身是 schema（一个源一棵子树），引用名留给叶子
            sql_ref: None,
        });
    }

    // 分析库里的表**不再进这份清单**（铁律 C 组第 8 条，2026-12-18）：它们是 `analytics`
    // 这个 catalog 的内容，由源段 `analytics` 节点按「数据库 → schema → 表」展开，
    // 行身份与表型资产合并（[`analytics_children`]）。表段只剩 `memory.rds_tmp` 的临时表。
    //
    // **资产行不再进文件段**（2026-12-23 用户口径）：`cas:<sha>` 的 parquet 快照与
    // 「按需型」资产在本仓**不存在**这一档——凡是要进面板的文件，一律先登记成文件源
    // （`analysis_file_sources`），由上面那个循环出行。文件段多一类"没有源、直接读路径"
    // 的行，等于给同一份文件开第二条入口（引用名 / 生命周期 / 权限各一套）。
    // 表型资产仍在源段 `analytics` 节点下与库表行合并，不受这条影响。

    // 表段：**一条登记一行**，表在不在决定三态（与源段同一套图标三态口径）。
    //
    // `mounted` 用「`memory.rds_tmp` 里此刻有没有这张表」——它决定①图标亮不亮、
    // ②拖拽 / 引用类动作开不开放（表都不在，插进 SQL 也跑不通）。记录还在、表没了是
    // **合法状态**（重启即如此），行上写明"未加载"，右键「重新加载」按配方重跑。
    let present = |name: &str| {
        collected
            .catalog_objects
            .get(engine::analysis::materialize::MATERIALIZE_CATALOG)
            .is_some_and(|objects| {
                objects.iter().any(|object| {
                    object.schema == engine::duckdb::temp_table::temp_schema::SHARED_TEMP_SCHEMA
                        && object.name == name
                })
            })
    };
    for row in &collected.table_sources {
        let loaded = present(&row.table_name);
        let prefix = match row.kind {
            engine::persistence::analysis_table_sources::TableSourceKind::Result => "result",
            engine::persistence::analysis_table_sources::TableSourceKind::Load => "load",
        };
        let note = if !loaded {
            // 未加载优先说"怎么回来"，不再展示注释——注释是对的，但用户现在更想知道表去哪了
            match &row.last_error {
                Some(reason) => format!("加载失败 · {reason}"),
                None => "未加载 · 右键重新加载".to_string(),
            }
        } else if row.comment.trim().is_empty() {
            match row.kind {
                engine::persistence::analysis_table_sources::TableSourceKind::Result => {
                    "结果集临时表".to_string()
                }
                engine::persistence::analysis_table_sources::TableSourceKind::Load => {
                    "源表副本 · 载入内存".to_string()
                }
            }
        } else {
            row.comment.clone()
        };
        out.push(Object {
            key: format!("{prefix}:{}", row.table_name),
            name: row.table_name.clone(),
            note,
            group: Group::Table,
            view: false,
            mounted: loaded,
            sql_ref: Some(sql_ident(&row.table_name)),
        });
    }

    // Mock（`tmp_m_`）与插件（`tmp_p_`）产物**不进面板**（2026-11-18 用户口径）：
    // mock 的下游是草稿箱 / 外部目录 / 资产归档，插件产物归插件——它们是各模块的
    // 生成物，不是分析链路的输入对象；与 `tmp_i_`（洞察样本）同一条纪律。

    // 洞察产物（`tmp_i_`）**不进面板**：它是抽取的样，不是全量；生命周期属于洞察
    // 会话。要留就由用户在洞察里「保留到项目库」，落成持久表后再从这里看。

    // 注册成分析源的文件库连接的本体路径：下面判「catalog 行要不要让位给连接行」用它。
    // 一次算出来（而不是每行遍历一遍连接清单）：路径比较还带斜杠/大小写归一。
    let fed_file_paths: Vec<String> = collected
        .connections
        .iter()
        .filter_map(file_source_path)
        .collect();

    // 已加载进进程单例的文件，按**加载形态**分派（2026-11-18 拍板：库文件走 ATTACH）：
    // - 数据文件（csv / parquet / excel…）是 `f_` 视图 → 文件段，视图名即 SQL 里
    //   能直接用的名字，路径放 note；
    // - 数据库文件（.duckdb / .sqlite）ATTACH 成了 catalog → 「已挂载的源」段
    //   （与网络源同一段：都是挂进来的库），行可展开列其表 / 视图（复用源行叶子）。
    //   按路径扩展判定——加载那一刻是什么形态，这里就是什么形态
    for (alias, path) in &collected.loaded_files {
        let is_database = engine::duckdb::file_view::is_database_file(path);
        // v4/v2-5：**数据文件不再进文件层**。文件层的身份只有文件源（`filesrc:`），
        // 数据文件的入口是「加源 → 文件源」（会话对象，可选视图 / 物化）。
        // 库文件（ATTACH 成 catalog）仍在这里，它进的是源段。
        if !is_database {
            continue;
        }
        // 文件库既是连接又是 catalog：注册成分析源的连接已经占了源段那一行（挂载后
        // conn 行就能展开选表），这里不要再给同一路径单出一行「文件库」——
        // 两行同名同源，用户分不清该点哪个。没有对应连接的（加源直接挑的文件库）照出。
        let owned_by_connection = is_database
            && fed_file_paths
                .iter()
                .any(|registered| same_file(registered, path));
        if owned_by_connection {
            continue;
        }
        out.push(Object {
            key: format!("fileview:{alias}"),
            name: alias.clone(),
            // 加源进来的文件是 `f_*` 视图、**不物化**：文件改了下次查询跟着变，
            // 所以标「按需」（铁律 D 组第 16 条）。想固定就归档成快照。
            note: format!("按需 · {path}"),
            group: if is_database {
                Group::Source
            } else {
                Group::File
            },
            view: false,
            mounted: true,
            // 文件视图是 `f_*` 裸名；库文件是 catalog，引用要 `别名.schema.表`，不在这里编
            sql_ref: (!is_database).then(|| sql_ident(alias)),
        });
    }

    out.sort_by_key(|o| o.sort_key());
    out
}

/// 把归集后的扁平行装配成三段递归目录树。
///
/// 与导航栏 `NavNode` 同一形状：每一层都在这里一次装成——子树取自 `catalog_objects`
/// 快照（[`assemble_catalog_node`]）、文件源产物取自 `file_source_objects`、
/// `analytics` 本体取自项目库清单。没有待加载的节点，展开不触发任何查询。
///
/// 段标题（`NodeKind::Section`）是固定锚点，段内按上面的递归结构展开。
pub fn tree(collected: &Collected) -> Vec<Node> {
    let rows = objects(collected);

    // 按段归集：段内仍按 `objects()` 已排好的稳定顺序。
    let mut by_group: HashMap<Group, Vec<Object>> = HashMap::new();
    for row in rows {
        by_group.entry(row.group).or_default().push(row);
    }

    let mut sections: Vec<Node> = Vec::new();
    for group in Group::ALL {
        let rows = by_group.remove(&group).unwrap_or_default();
        let children = match group {
            Group::File => assemble_file_children(rows, collected),
            // 云段暂无真实对象：只挂一条「后期支持」占位，不接菜单 / 不可展开。
            Group::Cloud => vec![Node::container(
                "cloud:coming-soon".to_string(),
                "后期支持".to_string(),
                NodeKind::Cloud,
                Group::Cloud,
                Vec::new(),
                false,
            )],
            _ => rows
                .into_iter()
                .map(|row| assemble_node(row, collected))
                .collect(),
        };
        sections.push(Node::container(
            format!("section:{:?}", group),
            group.title().to_string(),
            NodeKind::Section,
            group,
            children,
            true,
        ));
    }
    sections
}

/// 文件段装配：**一个文件源一棵子树**（内置 `project` / `global` 与用户 `src_*` 同一套），
/// 下一层直接是表 / 视图、再下一层是列——都取自会话实例的 `information_schema`，
/// 未挂载时只出节点、不展开。
///
/// 文件型资产**不再挂这里**（2026-12-23 口径）：凡是要在面板里用的文件，都先登记成
/// 文件源，产物落到 `memory.<schema>`；资产行（`asset:`）只保留表型，且归源段
/// `analytics` 节点。少一条"没有源、直接读路径"的行，也就少一套引用名与生命周期。
fn assemble_file_children(rows: Vec<Object>, collected: &Collected) -> Vec<Node> {
    rows.into_iter()
        .filter(|row| is_file_source_row(&row.key))
        .map(|row| assemble_node(row, collected))
        .collect()
}

/// 表 / 视图行的最右统计：表 = `N 行 · M 列`（行数取 DuckDB 的估算行数，缺就不写行），
/// 视图 = `M 列`（视图没有行数可估）。两个数都是元数据原值，不做任何推算。
fn relation_stat(object: &engine::duckdb::catalog::CatalogObject) -> String {
    let columns = object.column_count;
    match object.kind {
        engine::duckdb::catalog::CatalogObjectKind::View => format!("{columns} 列"),
        engine::duckdb::catalog::CatalogObjectKind::Table => match object.estimated_size {
            Some(rows) => format!("{rows} 行 · {columns} 列"),
            None => format!("{columns} 列"),
        },
    }
}

/// 面板可见的用户 schema：系统目录与框架内部 schema 不占对象树节点。
fn visible_schema_name(schema: &str) -> bool {
    !matches!(schema, "information_schema" | "pg_catalog" | "rds_internal")
        && !schema.starts_with("pg_temp")
}

/// schema 行的最右统计：`N 张表`（只数基表；有视图时再带 `M 个视图`）。
///
/// schema 名单来自 `duckdb_schemas()`，所以 0 是真实清点结果；空 schema 也显示 `0 张表`，
/// 同时保留展开箭头。视图不混进表数。
fn schema_stat(tables: usize, views: usize) -> String {
    match (tables, views) {
        (0, 0) => "0 张表".to_string(),
        (0, views) => format!("0 张表 · {views} 个视图"),
        (tables, 0) => format!("{tables} 张表"),
        (tables, views) => format!("{tables} 张表 · {views} 个视图"),
    }
}

/// 某个对象下的**列**叶子（`catalog.schema.table` 三段定位，`columns` 已是声明序）。
///
/// 三段的列都走这一处：源层（`alias` = 登记别名）、analytics 节点（`alias` = 项目分析库
/// 别名）、文件层与表层（`alias` = `memory`）。找不到对象就返回空——**没加载的表不出列**，
/// 加载完成（对象出现在 `duckdb_tables()/duckdb_views()` 里）后下一次 collect 自然带出列。
fn column_nodes(
    alias: &str,
    schema: &str,
    names: &[&str],
    parent_key: &str,
    group: Group,
    mounted: bool,
    collected: &Collected,
) -> Vec<Node> {
    let Some(object) = catalog_object(collected, alias, schema, names) else {
        return Vec::new();
    };
    object
        .columns
        .iter()
        .map(|column| {
            Node::leaf_only(
                Object {
                    key: format!("{parent_key}|col:{}", column.name),
                    name: column.name.clone(),
                    // 中间格是注释；没有注释就空着（不拿类型重复占位）
                    note: column.comment.clone().unwrap_or_default(),
                    group,
                    view: false,
                    mounted,
                    sql_ref: Some(engine::duckdb::file_source::quote_ident(&column.name)),
                },
                NodeKind::Column,
            )
            // 最右格是类型：列没有统计，类型就是它唯一的元数据
            .with_stat(column.data_type.clone())
        })
        .collect()
}

/// 单行 → 节点：子层一律取自 [`Collected::catalog_objects`]（DuckDB 元数据快照），
/// 未挂载 / 不在快照里的行就是叶子。
fn assemble_node(object: Object, collected: &Collected) -> Node {
    // 实例本体 `analytics`：行身份由 [`analytics_children`] 拼（含资产身份），单独一处。
    if object.key == analytics_key() {
        return assemble_analytics_node(object, collected);
    }
    // 登记行 `reg:<别名>`：挂进来的 catalog，子层是 `schema → 表 / 视图 → 列`。
    if let Some(alias) = reg_alias(&object.key).map(str::to_string) {
        return assemble_catalog_node(object, alias, collected);
    }
    // ATTACH 进实例的库文件行 `fileview:<别名>`：也是 catalog，与登记行同一套子层。
    if let Some(alias) = fileview_alias(&object.key).map(str::to_string) {
        return assemble_catalog_node(object, alias, collected);
    }
    // 文件源节点：子层是它落在 `memory` 里的表 / 视图，不走这里。
    if is_file_source_row(&object.key) {
        return assemble_file_source_node(object, collected);
    }
    let kind = leaf_kind(&object);
    // 表段由 `analysis_table_sources` 登记驱动：未落表的查询产物不进这一段；
    // 已登记但重启后尚未重载的行仍会出现，只是 `mounted=false`，列快照也为空。
    if object.group == Group::Table {
        let name = object.name.clone();
        let mounted = object.mounted;
        let columns = column_nodes(
            engine::analysis::materialize::MATERIALIZE_CATALOG,
            engine::duckdb::temp_table::temp_schema::SHARED_TEMP_SCHEMA,
            &[name.as_str()],
            &object.key,
            Group::Table,
            mounted,
            collected,
        );
        // 最右格取实例元数据（表不在 / 没开项目就留空）；属性窗的原始事实同一处取
        let meta = catalog_object(
            collected,
            engine::analysis::materialize::MATERIALIZE_CATALOG,
            engine::duckdb::temp_table::temp_schema::SHARED_TEMP_SCHEMA,
            &[name.as_str()],
        );
        let stat = meta.map(relation_stat).unwrap_or_default();
        let mut facts = meta.map(ObjectFacts::of).unwrap_or_default();
        let source_row = collected
            .table_sources
            .iter()
            .find(|row| row.table_name == name);
        // 配方依赖（重载前按它把源挂回去 / 改名删除前反查）：只有表段能从登记行拿到
        facts.requires = source_row
            .map(|row| engine::duckdb::temp_table::requires::parse(&row.requires_json))
            .unwrap_or_default();
        let mut node = Node::leaf(object, kind, columns)
            .with_stat(stat)
            .with_facts(facts);
        // 未加载是中性态；只有配方执行失败才给错误色。
        node.loaded = mounted;
        if !mounted
            && let Some(error) = source_row
                .and_then(|row| row.last_error.as_ref())
                .filter(|text| !text.trim().is_empty())
        {
            node.error = Some(format!("加载失败：{error}"));
        }
        return node;
    }
    // 其余（资产叶子、文件源外的文件行、未挂载候选）：叶子，没有下一层。
    Node::leaf_only(object, kind)
}

/// 一个挂进实例的 catalog 的子树：`schema → 表 / 视图 → 列`，全部内联。
///
/// 子层来源唯一：`collect` 已把 `duckdb_tables()/duckdb_views()/duckdb_columns()` 一次读全
/// （含远端 ATTACH 的库），这里只做「按 schema 分桶 + 拼引用名」，没有任何查询。
///
/// **未挂载**时只留一行，并把上次失败的亲口原话带在 `error` 上（图标第三态）。
/// 失败原话按登记行 id 存（`analysis_mount_state`），这里由别名反查；`fileview:` 行没有
/// 登记行，自然查不到——它是「加源时直接挑的库文件」，失败发生在挂载之前，不给它编原因。
fn assemble_catalog_node(object: Object, alias: String, collected: &Collected) -> Node {
    let mounted = object.mounted;
    let parent_key = object.key.clone();
    let mut node = Node::leaf_only(object, NodeKind::Source);
    if !mounted {
        node.loaded = false;
        node.error = collected
            .mount_failures
            .iter()
            .find(|(id, _)| {
                collected
                    .registered_sources
                    .iter()
                    .any(|row| &row.id == id && row.alias == alias)
            })
            .map(|(_, reason)| reason.clone());
        return node;
    }
    let rows = collected
        .catalog_objects
        .get(&alias)
        .cloned()
        .unwrap_or_default();
    let mut buckets: HashMap<String, Vec<(engine::duckdb::catalog::CatalogObject, Object)>> =
        HashMap::new();
    for catalog_object in rows {
        let schema = catalog_object.schema.clone();
        let table = catalog_object.name.clone();
        let sql_ref = format!(
            "{}.{}.{}",
            engine::duckdb::file_source::quote_ident(&alias),
            engine::duckdb::file_source::quote_ident(&schema),
            engine::duckdb::file_source::quote_ident(&table),
        );
        let row = Object {
            key: format!("{parent_key}|{schema}|{table}"),
            name: table,
            // 中间格是对象注释（DuckDB `COMMENT ON TABLE/VIEW`）；没有就空着
            note: catalog_object.comment.clone().unwrap_or_default(),
            group: Group::Source,
            // 表 / 视图的差别只保留为行为事实（图标 / 计数），不再出文字小标
            view: matches!(
                catalog_object.kind,
                engine::duckdb::catalog::CatalogObjectKind::View
            ),
            mounted: true,
            sql_ref: Some(sql_ref),
        };
        buckets
            .entry(schema)
            .or_default()
            .push((catalog_object, row));
    }
    // 空 schema 没有表 / 视图行，但仍要保留 schema 节点和展开箭头：
    // 名单以 duckdb_schemas() 为准，再并入对象快照里出现过的 schema（兼容元数据竞态）。
    let schema_names: BTreeSet<String> = collected
        .catalog_schemas
        .get(&alias)
        .into_iter()
        .flatten()
        .filter(|schema| visible_schema_name(schema))
        .cloned()
        .chain(buckets.keys().cloned())
        .collect();
    let mut children: Vec<Node> = schema_names
        .into_iter()
        .map(|schema| {
            let rows = buckets.remove(&schema).unwrap_or_default();
            // schema 行的最右格：按桶里的实数清点（表 / 视图分开报）
            let views = rows
                .iter()
                .filter(|(catalog_object, _)| {
                    matches!(
                        catalog_object.kind,
                        engine::duckdb::catalog::CatalogObjectKind::View
                    )
                })
                .count();
            let schema_stat = schema_stat(rows.len() - views, views);
            let leaves = rows
                .into_iter()
                .map(|(catalog_object, row)| {
                    let columns = column_nodes(
                        &alias,
                        &catalog_object.schema,
                        &[catalog_object.name.as_str()],
                        &row.key,
                        Group::Source,
                        true,
                        collected,
                    );
                    let is_view = matches!(
                        catalog_object.kind,
                        engine::duckdb::catalog::CatalogObjectKind::View
                    );
                    let stat = relation_stat(&catalog_object);
                    (
                        is_view,
                        Node::leaf(row, NodeKind::Table, columns)
                            .with_stat(stat)
                            .with_facts(ObjectFacts::of(&catalog_object)),
                    )
                })
                .collect();
            let schema_key = format!("{parent_key}|{schema}");
            Node::container(
                schema_key.clone(),
                schema.clone(),
                NodeKind::Schema,
                Group::Source,
                folder_nodes(&schema_key, Group::Source, leaves),
                true,
            )
            .with_stat(schema_stat)
        })
        .collect();
    children.sort_by(|a, b| a.name.cmp(&b.name));
    node.stat = format!("{} 个 schema", children.len());
    node.children = children;
    node.loaded = true;
    node
}

/// 按段与 key 前缀判定节点形态（叶子 / 容器用）。
fn leaf_kind(object: &Object) -> NodeKind {
    match object.group {
        Group::Source => NodeKind::Source,
        Group::Table => NodeKind::Table,
        Group::File => NodeKind::File,
        Group::Cloud => NodeKind::Cloud,
    }
}

/// 在 catalog 快照里找一个对象：`(catalog 别名, schema, 候选名)` 三段定位。
///
/// 候选名可能有多个（行名被装饰过时，raw 名与展示名都要试）。找到才给列 / 形态，
/// 找不到就什么都不编造——未挂载、未加载的对象在快照里本来就没有。
fn catalog_object<'a>(
    collected: &'a Collected,
    alias: &str,
    schema: &str,
    names: &[&str],
) -> Option<&'a engine::duckdb::catalog::CatalogObject> {
    collected.catalog_objects.get(alias).and_then(|objects| {
        objects
            .iter()
            .find(|object| object.schema == schema && names.iter().any(|name| object.name == *name))
    })
}

/// 把叶子按 `表 / 视图` 收成两层文件夹（对齐导航栏 `NavFolder::Tables / Views`）。
///
/// - **空组不出行**：一个 schema 下只有表就只画「表」一行（不会留一个永远空的「视图」）；
/// - **组默认展开**：树形状不随内容跳动，组行只是多一层归位，不增加点击次数；
/// - 组 key = `{schema key}|/tables` / `|/views`（与导航 `NavFolder::key()` 同一后缀），
///   叶子 key 不变——引用名 / 右键动作 / 取样回查全都还按叶子 key 走。
fn folder_nodes(parent_key: &str, group: Group, leaves: Vec<(bool, Node)>) -> Vec<Node> {
    let mut buckets: [Vec<Node>; 2] = [Vec::new(), Vec::new()];
    for (is_view, node) in leaves {
        buckets[usize::from(is_view)].push(node);
    }
    let mut out = Vec::new();
    for (index, folder) in [
        database::model::NavFolder::Tables,
        database::model::NavFolder::Views,
    ]
    .into_iter()
    .enumerate()
    {
        let mut rows = std::mem::take(&mut buckets[index]);
        if rows.is_empty() {
            continue;
        }
        rows.sort_by(|a, b| a.name.cmp(&b.name));
        out.push(Node::container(
            format!("{parent_key}|/{}", folder.key()),
            folder.label().to_string(),
            NodeKind::Folder,
            group,
            rows,
            true,
        ));
    }
    out
}

/// `analytics` 本体节点：下一层 schema，再下一层「表 / 视图」两组，表下一层列。
///
/// 列与形态按 `catalog.schema.table` 三段到实例元数据里取（`alias` = 项目分析库别名）。
/// 行名可能被装饰过，所以候选名既取 `Object.name`，也取 key 里 `:` 后面那段 raw 表名。
fn assemble_analytics_node(object: Object, collected: &Collected) -> Node {
    let alias = engine::duckdb::federation::session::PROJECT_BASE_ALIAS;
    let kids = analytics_children(collected);
    let mut schemas: HashMap<String, Vec<Object>> = HashMap::new();
    for (schema, row) in kids {
        schemas.entry(schema).or_default().push(row);
    }
    let schema_names: BTreeSet<String> = collected
        .catalog_schemas
        .get(alias)
        .into_iter()
        .flatten()
        .filter(|schema| visible_schema_name(schema))
        .cloned()
        .chain(schemas.keys().cloned())
        .collect();
    let mut children: Vec<Node> = schema_names
        .into_iter()
        .map(|schema| {
            let rows = schemas.remove(&schema).unwrap_or_default();
            let leaves = rows
                .into_iter()
                .map(|mut row| {
                    let raw = row
                        .key
                        .split_once(':')
                        .map(|(_, rest)| rest.to_string())
                        .unwrap_or_else(|| row.name.clone());
                    let display = row.name.clone();
                    let names = [display.as_str(), raw.as_str()];
                    // 库里有这个对象才有注释 / 统计；没开项目时快照空着，两格都留白
                    let meta = catalog_object(collected, alias, &schema, &names);
                    if let Some(comment) = meta
                        .and_then(|object| object.comment.clone())
                        .filter(|comment| !comment.trim().is_empty())
                    {
                        // 中间格是对象注释；没有注释时保留行自带说明（资产行的「只读 · 最新 vN」）
                        row.note = comment;
                    }
                    let columns = column_nodes(
                        alias,
                        &schema,
                        &names,
                        &row.key,
                        Group::Source,
                        true,
                        collected,
                    );
                    // 项目库里也可能有视图（用户自己在分析引擎里建的）：形态认快照，
                    // 快照里没有这张表（资产本体不在 / 没开项目）就按表处理。
                    let is_view = meta.is_some_and(|object| {
                        matches!(
                            object.kind,
                            engine::duckdb::catalog::CatalogObjectKind::View
                        )
                    });
                    let stat = meta.map(relation_stat).unwrap_or_default();
                    let facts = meta.map(ObjectFacts::of).unwrap_or_default();
                    (
                        is_view,
                        Node::leaf(row, NodeKind::Table, columns)
                            .with_stat(stat)
                            .with_facts(facts),
                    )
                })
                .collect::<Vec<_>>();
            let views = leaves.iter().filter(|(is_view, _)| *is_view).count();
            let schema_stat = schema_stat(leaves.len() - views, views);
            let schema_key = format!("{}/{}", object.key, schema);
            Node::container(
                schema_key.clone(),
                schema.clone(),
                NodeKind::Schema,
                Group::Source,
                folder_nodes(&schema_key, Group::Source, leaves),
                true,
            )
            .with_stat(schema_stat)
        })
        .collect();
    children.sort_by(|a, b| a.name.cmp(&b.name));
    let schema_count = children.len();
    let mut node = Node::leaf(object, NodeKind::Source, children)
        .with_stat(format!("{schema_count} 个 schema"));
    // 项目库读取失败时不能伪装成“空分析库”：保留错误并让根节点仍可展开看到原因。
    if let Some(error) = collected.tables_error.as_ref() {
        node.loaded = false;
        node.error = Some(format!("项目分析库清单读取失败：{error}"));
    }
    node
}

/// 文件源节点：下一层直接是「表 / 视图」两组（复用 `file_source_children`，**不垫 schema 层**——
/// 文件源行本身就是 schema），表再下一层列（产物都落在 `memory` 里，schema 就是建源时定的那个）。
fn assemble_file_source_node(object: Object, collected: &Collected) -> Node {
    let kids = file_source_children(collected);
    let leaves = kids
        .get(&object.key)
        .map(|rows| {
            rows.iter()
                .cloned()
                .map(|mut row| {
                    // key = `filesrctable:{schema}|{table}`：两段都要回来定位列
                    let rest = row.key.strip_prefix("filesrctable:").unwrap_or("");
                    let (schema, table) = rest.split_once('|').unwrap_or(("", ""));
                    // 产物就在 `memory` 里：注释 / 统计按同一个三段定位去快照里取
                    let meta = catalog_object(
                        collected,
                        engine::analysis::materialize::MATERIALIZE_CATALOG,
                        schema,
                        &[table],
                    );
                    if let Some(comment) = meta
                        .and_then(|object| object.comment.clone())
                        .filter(|comment| !comment.trim().is_empty())
                    {
                        // 有注释就用注释；没有时保留行上的形态说明（物化表 / 实时读，见 §7）
                        row.note = comment;
                    }
                    let columns = column_nodes(
                        engine::analysis::materialize::MATERIALIZE_CATALOG,
                        schema,
                        &[table],
                        &row.key,
                        Group::File,
                        true,
                        collected,
                    );
                    let is_view = row.is_view();
                    let stat = meta.map(relation_stat).unwrap_or_default();
                    let facts = meta.map(ObjectFacts::of).unwrap_or_default();
                    (
                        is_view,
                        Node::leaf(row, NodeKind::Table, columns)
                            .with_stat(stat)
                            .with_facts(facts),
                    )
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    // 文件源行本身就是 schema：最右格清点它下面的表 / 视图
    let views = leaves.iter().filter(|(is_view, _)| *is_view).count();
    let stat = schema_stat(leaves.len() - views, views);
    let mut node = Node::leaf(
        object.clone(),
        NodeKind::FileSource,
        folder_nodes(&object.key, Group::File, leaves),
    )
    .with_stat(stat);
    // 清点文件源登记本身失败（区别于「schema 还没挂载」）：图标第三态走红，
    // 展开后的空层也给同一句原因。普通未挂载不标 error，只按 muted 处理。
    if !object.mounted {
        node.loaded = false;
        if let Some(error) = &collected.file_source_error {
            node.error = Some(format!("会话库读不到：{error}"));
        }
    }
    node
}

/// 项目分析库的 catalog 别名（源段那个常驻节点的行身份：`base:analytics`）。
pub fn analytics_key() -> String {
    format!(
        "base:{}",
        engine::duckdb::federation::session::PROJECT_BASE_ALIAS
    )
}

/// `analytics` 节点下的表（铁律 C 组第 8/9 条，2026-12-18 合并身份）。
///
/// 返回 `(schema, 行)`：schema 是折进树里的那一层（`main` / `rds_archive`），
/// **不塞进 `Object`**——`Object` 是「平铺行」的形态，多一个只在这一处有意义的字段，
/// 四十多个构造点都要跟着写一遍默认值。
///
/// 一行一身份（第 8 条）：同一张表只出一行，资产身份与库表身份合并——
/// 命中资产的行用 `asset:<resource_id>`（版本进小标 / 属性），其余用
/// `project:` 加「未登记」小标。**不搬行**：归档成资产后同一行小标就变。
///
/// schema 归属（2026-12-22 起）：直接取 `analysis_tables` 里的**真实 schema**，
/// 不再按形态猜。资产行若在清单里找不到同名表（库还没挂 / 项目没开）才退回
/// `rds_archive`（表型资产的本体口径，与 [`asset_sql_ref`] 的引用名一致）。
///
/// 2026-12-23 起不再按表名前缀分「结果集落库 / 项目自建」：落表由用户在「进入分析引擎」
/// 窗口自己命名，库里没有前缀可依，硬分只会把用户起的名字当成机器名来解析。
pub fn analytics_children(collected: &Collected) -> Vec<(String, Object)> {
    let mut rows: Vec<(String, Object)> = Vec::new();
    // 资产·表型的本体也在这个库里：先按表名索引，下面的库表清单据此合并身份
    let mut asset_of_table: HashMap<&str, &AssetRow> = HashMap::new();
    for asset in &collected.assets {
        if let Some(table) = asset.analytics_table.as_deref()
            && !is_parquet_ref(table)
        {
            asset_of_table.insert(table, asset);
        }
    }
    for table in &collected.analysis_tables {
        // 身份被资产占用的行不重复出（同一张表只一行）
        if asset_of_table.contains_key(table.name.as_str()) {
            continue;
        }
        // 引用名先算：`name` 会在结构体里被 move 掉（裸名在分析库会话里可见）
        let sql_ref = Some(sql_ident(&table.name));
        rows.push((
            table.schema.clone(),
            Object {
                key: format!("project:{}", table.name),
                name: table.name.clone(),
                // 注释 / 统计在装配时从实例元数据补（`assemble_analytics_node`）；这里不写占位文案
                note: String::new(),
                group: Group::Source,
                view: false,
                mounted: true,
                sql_ref,
            },
        ));
    }
    for asset in asset_of_table.values() {
        let Some(table) = asset.analytics_table.as_deref() else {
            continue;
        };
        // 「在不在」只认项目开着时的表清单：没开项目时这份清单必然空，不能拿它判失效
        let present = collected
            .analysis_tables
            .iter()
            .find(|row| row.name == table)
            .map(|row| row.schema.as_str());
        let gone = collected.project_open && present.is_none();
        rows.push((
            present.unwrap_or("rds_archive").to_string(),
            Object {
                key: format!("asset:{}", asset.resource_id),
                name: asset.name.clone(),
                // 只读 + 最新版本写进副标题；版本号与存档 id 等细节在右键「属性…」里看
                note: match asset.detail.is_empty() {
                    true => format!("只读 · 最新 v{}", asset.version),
                    false => format!("只读 · 最新 v{} · {}", asset.version, asset.detail),
                },
                mounted: !gone,
                group: Group::Source,
                view: false,
                sql_ref: asset_sql_ref(table),
            },
        ));
    }
    rows.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.name.cmp(&b.1.name)));
    rows
}

/// 字节数转人读串：面板头部显示 DuckDB 内存占用用，一位小数够说明量级。
pub fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    match unit {
        0 => format!("{bytes} B"),
        _ => format!("{value:.1} {}", UNITS[unit]),
    }
}

/// 面板行 key 反推临时表来源：去前缀档（Query/Load）不再看表名前缀，分档身份由面板行
/// `key` 段（`result:` / `load:`）承担。
///
/// 洞察 / Mock / 插件产物不进面板，这里一律返回 `None`；传纯表名（无段）也返回 `None`。
pub fn temp_source_for(key: &str) -> Option<engine::duckdb::temp_table::TempTableSource> {
    use engine::duckdb::temp_table::TempTableSource;
    match () {
        _ if key.starts_with("result:") => Some(TempTableSource::Query),
        _ if key.starts_with("load:") => Some(TempTableSource::Load),
        _ => None,
    }
}

/// 文件源行（`filesrc:{schema}`）的身份键。
///
/// 用 schema 而不是登记行 id 作身份：schema 就是产物所在的位置，判断「这个源还在不在」
/// 只需要它；登记行 id 留给删除路径按 schema 反查（一个 schema 只能登记一次）。
pub fn file_source_key(schema: &str) -> String {
    format!("filesrc:{schema}")
}

/// 反解 [`file_source_key`]：`None` = 不是文件源行。
pub fn file_source_schema(key: &str) -> Option<&str> {
    key.strip_prefix("filesrc:")
        .filter(|schema| !schema.is_empty())
}

/// 是不是文件源那一行（`filesrc:<schema>`）。文件层与源段都按它分段。
pub fn is_file_source_row(key: &str) -> bool {
    file_source_schema(key).is_some()
}

/// 登记行（`analysis_attach_sources` 的一行）的身份键：`reg:<别名>`。
///
/// 用**别名**而不是登记行 id 当身份：别名就是 `ATTACH ... AS <别名>` 里的那个名字，
/// 也是用户在这行上看到的名字、表引用 `<别名>.<schema>.<表>` 的第一段。
/// 行 id 只用于写库（改登记 / 读上次失败原话）。
pub fn reg_source_key(alias: &str) -> String {
    format!("reg:{alias}")
}

/// 反解 [`reg_source_key`]：`None` = 不是登记行。
///
/// 只认「不含 `|`」的那种键：叶子（`reg:<别名>|<schema>|<表>`）不是行。
pub fn reg_alias(key: &str) -> Option<&str> {
    key.strip_prefix("reg:")
        .filter(|alias| !alias.is_empty() && !alias.contains('|'))
}

/// 文件源行的下一层：**直接是表 / 视图**（规格 §7：一源一 schema，不再垫 schema 层）。
///
/// 纯函数（只读 [`Collected`]）：命中的产物来自 `information_schema`，装配期一次算完，
/// 与 `analytics` 节点同一做法。
pub fn file_source_children(collected: &Collected) -> HashMap<String, Vec<Object>> {
    let mut out: HashMap<String, Vec<Object>> = HashMap::new();
    for row in &collected.file_sources {
        let mut leaves: Vec<Object> = collected
            .file_source_objects
            .iter()
            .filter(|object| object.schema == row.schema_name)
            .map(|object| {
                let view = object.is_view();
                Object {
                    // 身份带 schema：两个源里可能各有一张同名表
                    key: format!("filesrctable:{}|{}", object.schema, object.name),
                    name: object.name.clone(),
                    // 视图 / 物化表的差别写在行上：一个是实时读、一个是快照（规格 §7）
                    note: if view {
                        "视图 · 实时读文件".to_string()
                    } else {
                        "物化表 · 建源时的快照".to_string()
                    },
                    group: Group::File,
                    view,
                    mounted: true,
                    // 叶子才是能写进 SQL 的对象：`"src_x"."t"`
                    sql_ref: Some(format!(
                        "{}.{}",
                        engine::duckdb::file_source::quote_ident(&object.schema),
                        engine::duckdb::file_source::quote_ident(&object.name)
                    )),
                }
            })
            .collect();
        // 名字稳定排序：`information_schema` 的 ORDER BY 已经排过，这里只防调用方换来源
        leaves.sort_by(|left, right| left.name.cmp(&right.name));
        out.insert(file_source_key(&row.schema_name), leaves);
    }
    out
}

/// `fileview:` 行背后的视图别名（用来回查它的绝对路径）。
pub fn fileview_alias(key: &str) -> Option<&str> {
    key.strip_prefix("fileview:")
}

/// 文件库连接（sqlite / duckdb）的本体路径：`None` = 网络库，或没填 `database`。
pub fn file_source_path(conn: &ConnRow) -> Option<String> {
    if !connection_dialog::services::data_source_service::is_file_db_driver(&conn.driver) {
        return None;
    }
    let database = conn.database.as_deref()?.trim();
    if database.is_empty() {
        return None;
    }
    Some(
        connection_dialog::services::data_source_service::normalize_file_db_path(
            &conn.driver,
            database,
        ),
    )
}

/// 两条路径是不是同一个文件（Windows 上盘符 / 大小写不同也算同一个）。
fn same_file(left: &str, right: &str) -> bool {
    left.replace('\\', "/")
        .eq_ignore_ascii_case(&right.replace('\\', "/"))
}

/// 源清单里「注册成分析源、但**还没挂进分析实例**」的文件库行：`(行 key, 本体路径)`。
///
/// 挂没挂的判据只有一条：这个路径在不在文件索引里（engine 的 global 入口单点记账）。
/// 没挂的源不可展开（铁律 B 组第 4 条）——面板据此把 chevron 换空位、只给「挂载」。
pub fn unmounted_file_sources(collected: &Collected) -> Vec<(String, String)> {
    file_source_rows(collected, false)
}

/// 登记在项目库、但这一刻**连行都没能出**的源（规格 §7 的 `I \ F` 那一格）。
///
/// 为什么不跟 `ConnRow` 一起出：这些登记指向的连接可能已经不在清单里
/// （连接被删、切了项目、文件库路径改了名），`Collected` 里根本没有它的连接行。
/// 只靠事实侧成行，登记侧就永远看不见——用户重启后会发现源"蒸发"了，
/// 那正是铁律第 4 / 42 条要防的事。
///
/// 已经被事实行代表的登记不回在这里（按别名认，挂载三态由此对得上）：
/// - 别名在分析实例的加速档里 → 那条连接自己会出行，写着「已挂载 · 项目级」；
/// - 别名在没失败的联邦会话里 → `session:` 行同理；
/// - 连接本身在 `connections` 里 → `conn:` 行会自己说「未挂载 · 项目级」。
pub fn unmounted_registrations(
    collected: &Collected,
) -> Vec<&engine::persistence::analysis_sources::AnalysisSourceRow> {
    collected
        .registered_sources
        .iter()
        .filter(|row| {
            let alias = row.alias.as_str();
            if collected
                .accel_sources
                .iter()
                .any(|source| source.alias == alias)
            {
                return false;
            }
            if collected
                .session_sources
                .iter()
                .any(|source| source.alias == alias && source.failed.is_none())
            {
                return false;
            }
            match (row.connection_id.as_deref(), row.path.as_deref()) {
                // 连接登记：连接还在清单里就不归这里管（conn 行自己会说未挂载）
                (Some(id), _) => !collected.connections.iter().any(|conn| conn.id == id),
                // 文件库登记：本体路径还挂着某条连接就不归这里管
                (None, Some(path)) => !collected.connections.iter().any(|conn| {
                    file_source_path(conn)
                        .map(|seen| same_file(&seen, path))
                        .unwrap_or(false)
                }),
                (None, None) => true,
            }
        })
        .collect()
}

fn file_source_rows(collected: &Collected, want_mounted: bool) -> Vec<(String, String)> {
    collected
        .connections
        .iter()
        .filter_map(|conn| {
            let path = file_source_path(conn)?;
            let mounted = collected
                .loaded_files
                .iter()
                .any(|(_, seen)| same_file(seen, &path));
            (mounted == want_mounted).then(|| (format!("conn:{}", conn.id), path))
        })
        .collect()
}

/// 连接行 key（`conn:{id}`）解出 conn_id：连接行右键重命名用。
pub fn conn_id_of(key: &str) -> Option<&str> {
    key.strip_prefix("conn:").filter(|id| !id.is_empty())
}

/// SQL 标识符的转义口径（与 `result_set_actions::select_sql_for_table` 同一规则：
/// 表名可能带引号，`tmp_i_` 的描述段来自用户；`schema.table` 逐段加引号）。
pub fn sql_ident(name: &str) -> String {
    name.split('.')
        .map(|part| format!("\"{}\"", part.replace('"', "\"\"")))
        .collect::<Vec<_>>()
        .join(".")
}

/// 表资产登记值 → 面板上的 SQL 引用名。
///
/// 登记值有两种形态（判据同 `table_snapshots.storage`）：
/// - `cas:<sha256>`：**parquet 快照**。分析库里没有这张表，引用名只能是读它的表函数
///   `read_parquet('<本机 CAS 路径>')`；blob 不在本机时返回 `None`（行会标成失效）。
/// - 其它：物理表名，快照在 `rds_archive` 下，引用名带 schema。
///
/// 为什么不在这里建视图：视图要把绝对路径物化进 SQL，换机器即失效；按需读 blob 的
/// 表函数没有这个问题（方案 §3.6：绝对路径不落 SQL，只在用它的那一刻解析）。
/// 表型资产的引用名：本体就在分析库的 `rds_archive` 下，带 schema 裸名可见。
///
/// 历史上还有一档 `cas:<sha256>` 的 parquet 快照（引用名是 `read_parquet('<本机路径>')`），
/// 已随「资产一律经文件源进面板」的口径退场（2026-12-23）：那种登记值的资产
/// 不再产出任何行（见 [`is_parquet_ref`] 的用法）。
pub fn asset_sql_ref(analytics_table: &str) -> Option<String> {
    Some(sql_ident(&format!("rds_archive.{analytics_table}")))
}

/// 表资产的登记值是不是历史那档 parquet 快照（`cas:<sha256>`）。
///
/// 产品里**已经没有**这种资产：它没有 catalog 归属，也就没有地方展开列、没有
/// 稳定的引用名。面板据此把它们从 `analytics` 节点的合并名单里剔掉（资产本体不在
/// 分析库里，硬合并进库表清单只会得到一行点不开的东西）。
pub fn is_parquet_ref(analytics_table: &str) -> bool {
    analytics_resource::table_asset::analytics_table_ref_sha256(analytics_table).is_some()
}

/// 现取一次（面板打开 / 刷新时调）。
///
/// 资产清单由调用方填：资产面板实体启动即构造并预载快照（`build_resources_panel` 尾部
/// `refresh_resources`），项目切换与资产增删都会推新——面板 refresh 时从它的 `view_rows`
/// 翻译即可，取数只有这一份（这里不另开连接查库，避免两套真相）。
/// 这条连接要挂成源，**还缺什么**（`None` = 能力与开关都不缺）。
///
/// 两层分开说，因为要去找的地方不同：
/// - **能力层**：`accel::extension_state` 是内存账本（上次挂载失败的引擎原话），
///   没有就说明没试过或试通了——这里不去 `INSTALL`、不碰网络；
/// - **策略层**：`project_gate_by_extension` 读项目 policy（一次文件读，`collect`
///   本来就在做 I/O，render 不许调它）。
///
/// 只在 `collect` 里调用：`objects()` 是纯函数（单测靠这一点）。
pub(crate) fn ability_block(project: Option<&std::path::Path>, driver: &str) -> Option<String> {
    use engine::duckdb::accel::AccelKind;

    let kind = AccelKind::from_db_type(driver).ok()?;
    // DuckDB 文件源没有对应扩展（内核自带），就没有"能力/开关"可问
    let (extension, label) = AccelKind::federable_ability_of(driver)?;
    if let Err(reason) = engine::duckdb::accel::extension_state(kind) {
        return Some(format!("能力不可用：{reason}"));
    }
    match engine::duckdb::extensions::project_gate_by_extension(project, extension, label) {
        Ok(()) => None,
        Err(_) => Some(format!("项目未启用「{label}」· 挂载时可一键启用")),
    }
}

pub fn collect(shared: &Shared) -> Collected {
    let project = shared.project.borrow().clone();
    let project_open = project.is_some();
    // 源段的**意图侧**：项目库 `analysis_sources` 的登记行（规格 §3）。
    // 读路径只开一次 SQLite、不建库、不造项目骨架（见 `list_in_project`）；
    // 读失败就当没有——登记是可选信息，不该把整个面板拖垮。
    //
    // 顺带发布两张进程级快照（连接 → 别名 / 主源）：执行侧（工作线程）拿不到项目根，
    // 只认这两份；每次都整体换掉，切项目后不许留上个项目的键。
    let registered_sources = project
        .as_ref()
        .and_then(|p| engine::persistence::analysis_sources::publish_project(&p.root).ok())
        .unwrap_or_default();
    if project.is_none() {
        // 没有项目：把上一次项目的别名 / 主源 / 项目根一起清掉
        engine::persistence::analysis_sources::clear_project();
    }
    // 底座也跟着清单同步一次：切项目不重启时，`analytics` 的路径必须跟着换
    // （会话指纹含底座，下一次开联邦会话就会重建）
    crate::services::analysis_bases::sync(project.as_ref().map(|p| p.root.as_path()));
    // C7c：面板每次按当前项目重算清单时，把插件隧道的项目路径同步上是同一时机
    // （切项目不重启时，插件隧道必须用新项目的网络档案解析）
    crate::services::plugin_tunnel::sync_active_project_root(
        project.as_ref().map(|p| p.root.as_path()),
    );
    let registered_conn_ids: Vec<&str> = registered_sources
        .iter()
        .filter_map(|row| row.connection_id.as_deref())
        .collect();

    // 源段收两类连接（铁律第 42 条末段 / 2026-11-27 解耦后）：
    // 1. 驱动有 ATTACH 能力（`AccelKind::from_db_type` 认得出）→ **必须出**（能挂就给挂载位）；
    // 2. 没有 ATTACH 能力但**已进项目分析源表** → 也出（小标「已登记」，不给挂载，
    //    只在导航里是活连接时可展开选表）。
    // 其余一律不进：源段不做探索搜查（"可挂但没挂也没登记"的走「增源」进来）。
    let connections: Vec<ConnRow> = shared
        .connections
        .borrow()
        .iter()
        // 出行按「能力 ∪ 登记」：能力是驱动给的，登记是项目意图给的，两处都不看连接开关
        .filter(|item| {
            engine::duckdb::accel::AccelKind::from_db_type(&item.driver).is_ok()
                || registered_conn_ids.iter().any(|id| *id == item.id)
        })
        .map(|item| ConnRow {
            id: item.id.clone(),
            name: item.name.clone(),
            note: match item.host.as_deref().filter(|host| !host.is_empty()) {
                Some(host) => format!("{} · {}", item.driver, host),
                None => item.driver.clone(),
            },
            connected: item.connected,
            driver: item.driver.clone(),
            database: item.database.clone(),
            // 能力判据只走引擎那一份（`AccelKind::from_db_type`），UI 不另判一套；
            // 这里手上有的是驱动 id（`mysql_native` / `postgres` / `sqlite` / `duckdb` / `oracle`），
            // 它按前缀认驱动，与 `db_type` 同一套规则
            attach_capable: engine::duckdb::accel::AccelKind::from_db_type(&item.driver).is_ok(),
            // 登记只认项目库那一行——这是「要不要拿它当源」的唯一持久判据
            registered: registered_conn_ids.iter().any(|id| *id == item.id),
            ability: ability_block(project.as_ref().map(|p| p.root.as_path()), &item.driver),
        })
        .collect();
    // 项目分析库的表清单：走**项目库会话句柄**（`ProjectDatabaseManager`），
    // 不自己 open 一条——文件由进程根连接独占，第二条连接（哪怕只读）必报
    // 「另一个程序正在使用此文件」，而失败会被当成「库里没表」，把表段和
    // 每个表型资产一起判死（2026-12-10 实测）。读不到就把原因带上去，别装空库。
    let (analysis_tables, tables_error) = match project.as_ref() {
        Some(p) => {
            match engine::persistence::project_db::ProjectDatabaseManager::list_analysis_objects(
                &p.root,
            ) {
                Ok(tables) => (tables, None),
                Err(error) => (Vec::new(), Some(error)),
            }
        }
        None => (Vec::new(), None),
    };
    // 文件源：登记行（意图）× 会话实例 `information_schema`（事实），两侧都读、不做取舍。
    //
    // 登记表在项目库（`project.db`），产物在**会话实例 `memory`**（v4：不落盘、退出即失）；
    // 读失败把原话带上去——"读不到"不能装成"源没了"。
    let mut file_sources = project
        .as_ref()
        .and_then(|p| {
            engine::persistence::analysis_file_sources::list_in_project(&p.root)
                .map_err(|error| error.to_string())
                .ok()
        })
        .unwrap_or_default();
    // 内置文件源（`project` / `global`）：schema 是保留字，**没登记也要出现在文件层**
    // （v4：内置源默认卸载，行上给「挂载」）。用户改过的显示名 / 视图范围落在
    // `analysis_file_sources` 里，有登记就用登记的名字，没有就用默认名。
    if let Some(p) = project.as_ref() {
        let defaults = [
            (
                crate::services::builtin_sources::PROJECT_SCHEMA,
                format!("{} · 文件", p.name),
            ),
            (
                crate::services::builtin_sources::GLOBAL_SCHEMA,
                "全局资产".to_string(),
            ),
        ];
        for (schema, default_name) in defaults {
            if file_sources.iter().any(|row| row.schema_name == schema) {
                continue;
            }
            let mut row = engine::persistence::analysis_file_sources::FileSourceRow::new(
                &default_name,
                schema,
                Vec::new(),
                &format!(
                    "{{\"scope\":\"{}\"}}",
                    engine::duckdb::file_source::BuiltinScope::default().as_str()
                ),
            );
            row.table_count = 0;
            file_sources.push(row);
        }
    }
    let (file_source_objects, file_source_error) =
        match engine::duckdb::file_source::list_source_objects() {
            Ok(objects) => (objects, None),
            Err(error) => (Vec::new(), Some(error)),
        };
    // 表段 = **记录驱动**（`analysis_table_sources`：一行一张临时表的配方，2026-12-23 拍板）。
    //
    // 为什么不再用 `list_result_sets()` / `list_loaded_tables()` 当名单：
    // 那两个函数只认"库里有这个名字"，于是①手写 SQL 跑出的匿名产物也会混进表层；
    // ②重启后表没了，名单跟着空，用户连"我这张表是怎么来的"都看不到。记录驱动正好反过来：
    // 名单由登记决定，**表在不在**只用于三态（已加载 / 未加载 / 上次失败），
    // 未加载的行右键「重新加载」就能按配方重跑。
    let table_sources = project
        .as_ref()
        .map(|p| {
            engine::persistence::analysis_table_sources::list_in_project(&p.root)
                .unwrap_or_default()
        })
        .unwrap_or_default();
    // 联邦源：直接读**分析实例上的会话**（2026-11-26 单实例收口）。
    //
    // 以前读 `federation::session::owners()` 那份门面缓存，但它已经没有生产写入通道
    // （`kernel::open` 只开实例会话 + `mount_sources`），面板因此永远看不到挂上的源。
    // 现在按**会话挂着的源**认会话（不是 label：同 owner 的会话被「全局分析」先建过、
    // 之后被联邦复用，label 不会改），逐会话取挂载快照；主源来自 `use_catalog` 的记录。
    let session_sources = engine::duckdb::instance::current()
        .map(|instance| {
            let mut rows = Vec::new();
            for info in instance.sessions() {
                let Some(session) = instance.session(&info.id) else {
                    continue;
                };
                if !engine::duckdb::instance::AnalysisInstance::is_analysis_session(&info, &session)
                {
                    continue;
                }
                let primary = session.primary_alias();
                for mounted in session.mounted_sources() {
                    let alias = mounted.alias().to_string();
                    let (note, failed) = match &mounted.state {
                        engine::duckdb::federation::registry::MountState::Ready {
                            tables,
                            note,
                        } => {
                            let role = if primary.as_deref() == Some(alias.as_str()) {
                                "主源"
                            } else {
                                "已挂载"
                            };
                            // 降级说明（客户端库参数回退）必须露出来：参数悄悄不生效
                            // 比直接挂不上更难查
                            match note {
                                Some(extra) => {
                                    (format!("{} 张表 · {} · {}", tables, role, extra), None)
                                }
                                None => (format!("{} 张表 · {}", tables, role), None),
                            }
                        }
                        engine::duckdb::federation::registry::MountState::Failed(reason) => {
                            (String::new(), Some(reason.clone()))
                        }
                    };
                    rows.push(SessionSource {
                        owner: info.owner.clone(),
                        alias,
                        conn_id: Some(mounted.source.conn_id.clone()),
                        note,
                        failed,
                    });
                }
            }
            rows
        })
        .unwrap_or_default();

    // 挂在分析实例上的源连接：树根写**实际别名**（冲突已被拒绝，不会再有 `_2` 后缀），
    // 连接名进 note。用户要认「这是哪条连接」，但树根必须与 `duckdb_databases()`
    // 里那个 catalog 名一致，否则展开出来的「数据库」层就跟事实对不上。
    let accel_sources = {
        let connections = shared.connections.borrow();
        engine::duckdb::instance::current()
            .map(|instance| instance.mounted_conns())
            .unwrap_or_default()
            .into_iter()
            .map(|(conn_id, alias, kind)| {
                let conn_name = connections
                    .iter()
                    .find(|item| item.id == conn_id)
                    .map(|item| item.name.clone())
                    .unwrap_or_else(|| conn_id.clone());
                SessionSource {
                    owner: conn_id.clone(),
                    alias,
                    conn_id: Some(conn_id),
                    note: format!("{conn_name} · {} · 分析实例挂载", kind.label()),
                    failed: None,
                }
            })
            .collect()
    };

    // 源层的事实两处取齐（`objects()` 只用这两份）：
    // ① 实例上此刻真挂着的 catalog 别名 + 每个 catalog 的 schema → 表 / 视图（含列，
    //    DuckDB 自己的元数据）；
    // ② 上次挂载失败的原话（`analysis_mount_state`，按登记行 id 存）。
    // 都读不到就给空——空表示"一个都没挂上"，不会被误当成"挂好了"。
    let attached_aliases = engine::duckdb::catalog::attached_aliases();
    let catalog_objects = engine::duckdb::catalog::objects_by_schema();
    let catalog_schemas = engine::duckdb::catalog::schema_names_by_database();
    let mount_failures = project
        .as_ref()
        .and_then(|p| engine::persistence::analysis_sources::open_in_project(&p.root).ok())
        .and_then(|conn| engine::persistence::mount_state::list(&conn).ok())
        .unwrap_or_default()
        .into_iter()
        .filter_map(|row| row.last_error.map(|reason| (row.owner_id, reason)))
        .collect();

    Collected {
        connections,
        analysis_tables,
        tables_error,
        project_open,
        table_sources,
        loaded_files: engine::duckdb::file_view::file_entries(),
        assets: Vec::new(),
        session_sources,
        accel_sources,
        registered_sources,
        file_sources,
        file_source_objects,
        file_source_error,
        attached_aliases,
        catalog_objects,
        catalog_schemas,
        mount_failures,
    }
}

#[cfg(test)]
mod tests {
    // 刻意不用 `use super::*`：会把 gpui 的 `test` 属性宏带进作用域。
    use super::{
        AnalysisTableRow, AssetRow, Collected, ConnRow, Group, Object, SessionSource,
        analytics_children, analytics_key, assemble_analytics_node, assemble_file_source_node,
        assemble_node, file_source_children, file_source_schema, objects, reg_alias,
    };
    use super::{asset_sql_ref, is_parquet_ref};
    use engine::persistence::analysis_sources::{AnalysisSourceKind, AnalysisSourceRow};

    /// 分析库表清单项（测试构造用；产品侧由 `list_analysis_objects` 产出）。
    fn at(schema: &str, name: &str) -> AnalysisTableRow {
        AnalysisTableRow {
            schema: schema.to_string(),
            name: name.to_string(),
        }
    }

    /// 表资产的引用名：本体在分析库 `rds_archive` 下，带 schema 裸名可见。
    /// 历史那档 `cas:<sha>`（parquet 快照）只用于识别剔除，不再给引用名。
    #[test]
    fn asset_reference_follows_registration_form() {
        assert_eq!(
            asset_sql_ref("arc_1").as_deref(),
            Some("\"rds_archive\".\"arc_1\"")
        );
        assert!(!is_parquet_ref("arc_1"));
        assert!(
            is_parquet_ref(&format!("cas:{}", "f".repeat(64))),
            "历史 cas: 登记值仍要能被认出来（用来剔除）"
        );
    }

    /// 文件源行：一个源一棵子树，叶子是表 / 视图（不再垫 schema 层）；
    /// 视图与物化表的差别写在行上，叶子带可直接抄的限定名。
    #[test]
    fn file_source_rows_expand_straight_to_tables() {
        let collected = sample();
        let rows = objects(&collected);
        let row = rows
            .iter()
            .find(|row| row.key == "filesrc:src_sales")
            .expect("文件源行");
        assert_eq!(row.name, "销售文件");
        // v4：文件源归文件层（源段只剩连接 / 底座 / 会话源）
        assert_eq!(row.group, Group::File);
        assert!(!row.is_view(), "文件源根不是表/视图叶子");
        assert!(row.note.contains("2 表"), "{}", row.note);
        assert!(row.mounted, "登记行的产物在，即为已挂载");

        let kids = file_source_children(&collected);
        let leaves = kids.get("filesrc:src_sales").expect("src_sales 的产物");
        assert_eq!(leaves.len(), 2);
        let view = leaves
            .iter()
            .find(|leaf| leaf.name == "orders_2026")
            .expect("视图行");
        assert!(view.is_view(), "orders_2026 是普通视图");
        assert!(view.note.contains("实时"), "{}", view.note);
        assert_eq!(
            view.sql_ref.as_deref(),
            Some("\"src_sales\".\"orders_2026\"")
        );
        let table = leaves
            .iter()
            .find(|leaf| leaf.name == "customers")
            .expect("物化表行");
        assert!(!table.is_view(), "customers 是物化表，不算普通视图");
        assert!(table.note.contains("快照"), "{}", table.note);
    }

    /// 登记还在、schema 没了：行留在文件层说原因（重建 / 移除），挂载事实记为未挂载。
    #[test]
    fn file_source_without_its_schema_stays_as_a_reason_row() {
        let mut collected = sample();
        collected.file_source_objects.clear();
        let rows = objects(&collected);
        let row = rows
            .iter()
            .find(|row| row.key == "filesrc:src_sales")
            .expect("文件源行");
        assert!(!row.mounted, "产物没了 = 未挂载");
        // 登记行里记着上次挂成几张（`table_count`）：行上说这个数，比只说"没有 schema"有用
        assert!(
            row.note.contains("上次挂成 2 张") && row.note.contains("需重新挂载"),
            "{}",
            row.note
        );
        // 从来没挂成过（`table_count == 0`）：只能老实说会话库里没有这个 schema
        let mut never = sample();
        never.file_source_objects.clear();
        for row in &mut never.file_sources {
            row.table_count = 0;
        }
        let rows = objects(&never);
        let row = rows
            .iter()
            .find(|row| row.key == "filesrc:src_sales")
            .expect("文件源行");
        assert!(!row.mounted, "从未挂成过 = 未挂载");
        assert!(row.note.contains("没有 schema"), "{}", row.note);
        let never_node = assemble_file_source_node(row.clone(), &never);
        assert!(
            never_node.error.is_none(),
            "只是没挂 / 待重新挂载不算失败，图标走未挂载态"
        );
        assert!(!never_node.expandable(), "未挂载文件源不展开空对象树");
        // 清点失败也不许说成"源没了"：原因原样带出来
        let mut broken = sample();
        broken.file_source_error = Some("另一个程序正在使用此文件".to_string());
        let rows = objects(&broken);
        let row = rows
            .iter()
            .find(|row| row.key == "filesrc:src_sales")
            .expect("文件源行");
        // 清点失败 ≠ 源没了：错误原话原样落副标题；产物仍在则挂载事实照旧
        assert!(
            row.note.contains("另一个程序正在使用此文件"),
            "{}",
            row.note
        );
        // 生产路径里清点失败时快照为空（行未挂载）：节点要带 error 走红态
        let mut unreadable = sample();
        unreadable.file_source_objects.clear();
        unreadable.file_source_error = Some("另一个程序正在使用此文件".to_string());
        let unreadable_row = objects(&unreadable)
            .into_iter()
            .find(|row| row.key == "filesrc:src_sales")
            .expect("文件源行");
        let unreadable_node = assemble_file_source_node(unreadable_row, &unreadable);
        assert!(
            unreadable_node
                .error
                .as_deref()
                .is_some_and(|error| error.contains("另一个程序正在使用此文件")),
            "清点失败要成为文件源节点的第三态错误：{:?}",
            unreadable_node.error
        );
        assert!(
            !unreadable_node.expandable(),
            "失败且未挂载时不展开，原因留在行上"
        );
        assert_eq!(file_source_schema("filesrc:src_sales"), Some("src_sales"));
        assert_eq!(file_source_schema("conn:C_1"), None);
    }

    /// 表段一条登记（测试构造用；产品侧由 `analysis_table_sources::list` 产出）。
    fn table_source_row(
        name: &str,
        kind: engine::persistence::analysis_table_sources::TableSourceKind,
        sql: &str,
    ) -> engine::persistence::analysis_table_sources::TableSourceRow {
        engine::persistence::analysis_table_sources::TableSourceRow::new(name, "", kind, sql)
    }

    fn registered_row(id: &str, name: &str, conn: Option<&str>, alias: &str) -> AnalysisSourceRow {
        AnalysisSourceRow {
            id: id.to_string(),
            name: name.to_string(),
            kind: AnalysisSourceKind::Conn,
            connection_id: conn.map(str::to_string),
            path: None,
            alias: alias.to_string(),
            created_at: String::new(),
            updated_at: String::new(),
        }
    }

    /// 按名字递归找节点（穿过 schema / 文件夹层）：断言只关心对象本身，不关心中间垫了几层。
    fn find_named<'a>(node: &'a super::Node, name: &str) -> Option<&'a super::Node> {
        if node.name == name {
            return Some(node);
        }
        node.children
            .iter()
            .find_map(|child| find_named(child, name))
    }

    fn sample() -> Collected {
        Collected {
            connections: vec![ConnRow {
                id: "C_mysql_9".into(),
                name: "订单库".into(),
                note: "MySQL · 10.0.0.8".into(),
                connected: true,
                driver: "mysql".into(),
                database: Some("orders".into()),
                attach_capable: true,
                registered: true,
                ability: None,
            }],
            analysis_tables: vec![
                at("main", "res_订单明细_20261115103000"),
                at("main", "数据修复"),
                at("mock_场景A", "mock_用户画像"),
            ],
            tables_error: None,
            // sample 代表「项目开着」的常态：`analysis_tables` 是权威全集
            project_open: true,
            table_sources: vec![
                table_source_row(
                    "tmp_q_结果_3",
                    engine::persistence::analysis_table_sources::TableSourceKind::Result,
                    "SELECT * FROM shop.orders",
                ),
                table_source_row(
                    "tmp_l_orders_shop_20261124120000_ab12cd34",
                    engine::persistence::analysis_table_sources::TableSourceKind::Load,
                    "SELECT * FROM shop.orders",
                ),
            ],
            loaded_files: vec![
                ("f_sales".into(), "D:/数据/sales_2026q1.csv".into()),
                ("f_warehouse".into(), "D:/数据/warehouse.duckdb".into()),
            ],
            assets: vec![AssetRow {
                name: "月度经营快照".into(),
                version: 3,
                detail: "1,204 行 · 18.2 MB".into(),
                payload_rel_path: Some("assets/月度经营快照.parquet".into()),
                resource_id: "arp_demo".into(),
                // 文件型资产：没有表名，`promote_target` 会拒（本项目只接表型）
                analytics_table: None,
            }],
            session_sources: vec![
                SessionSource {
                    owner: "编辑器 · 分析.sql".into(),
                    alias: "mysql_src".into(),
                    conn_id: Some("C_mysql_9".into()),
                    note: "42 张表 · 主源".into(),
                    failed: None,
                },
                SessionSource {
                    owner: "编辑器 · 分析.sql".into(),
                    alias: "oracle_src".into(),
                    conn_id: Some("C_oracle_1".into()),
                    note: String::new(),
                    failed: Some("扩展未安装".into()),
                },
            ],
            accel_sources: vec![SessionSource {
                owner: "C_mysql_9".into(),
                // 加速档的 catalog 名固定是 `rds_src`；连接名进 note（见 `collect`）
                alias: "rds_src".into(),
                conn_id: Some("C_mysql_9".into()),
                note: "订单库 · MySQL · 本地加速会话".into(),
                failed: None,
            }],
            // 一条项目级登记：订单库以 `mysql_src` 挂进联邦会话（sample 的会话行里有它）
            registered_sources: vec![registered_row(
                "src_1",
                "订单库",
                Some("C_mysql_9"),
                "mysql_src",
            )],
            // 一个用户文件源 + 两个内置源（`project` / `global`，与 `collect()` 一样：
            // 保留字 schema 没登记也要出行，默认未挂载）
            file_sources: vec![
                engine::persistence::analysis_file_sources::FileSourceRow {
                    id: "fsrc_demo".into(),
                    display_name: "销售文件".into(),
                    schema_name: "src_sales".into(),
                    roots: vec!["D:/数据/销售".into()],
                    options_json: "{}".into(),
                    sql_text: String::new(),
                    table_count: 2,
                    created_at: String::new(),
                    updated_at: String::new(),
                },
                engine::persistence::analysis_file_sources::FileSourceRow {
                    id: "fsrc_project".into(),
                    display_name: "演示项目 · 文件".into(),
                    schema_name: crate::services::builtin_sources::PROJECT_SCHEMA.into(),
                    roots: Vec::new(),
                    options_json: "{\"scope\":\"latest\"}".into(),
                    sql_text: String::new(),
                    table_count: 0,
                    created_at: String::new(),
                    updated_at: String::new(),
                },
                engine::persistence::analysis_file_sources::FileSourceRow {
                    id: "fsrc_global".into(),
                    display_name: "全局资产".into(),
                    schema_name: crate::services::builtin_sources::GLOBAL_SCHEMA.into(),
                    roots: Vec::new(),
                    options_json: "{\"scope\":\"latest\"}".into(),
                    sql_text: String::new(),
                    table_count: 0,
                    created_at: String::new(),
                    updated_at: String::new(),
                },
            ],
            file_source_objects: vec![
                engine::duckdb::file_source::InstalledObject {
                    schema: "src_sales".into(),
                    name: "orders_2026".into(),
                    table_type: "VIEW".into(),
                },
                engine::duckdb::file_source::InstalledObject {
                    schema: "src_sales".into(),
                    name: "customers".into(),
                    table_type: "BASE TABLE".into(),
                },
            ],
            file_source_error: None,
            // 源层事实：`mysql_src` 此刻挂着（登记行 + 会话事实同一份），表清单内联一棵子树
            attached_aliases: vec!["mysql_src".into(), "analytics".into()],
            catalog_objects: std::collections::BTreeMap::from([
                (
                    "mysql_src".to_string(),
                    vec![
                        engine::duckdb::catalog::CatalogObject {
                            schema: "shop".into(),
                            name: "orders".into(),
                            kind: engine::duckdb::catalog::CatalogObjectKind::Table,
                            comment: None,
                            estimated_size: None,
                            column_count: 2,
                            sql: None,
                            temporary: false,
                            columns: vec![
                                engine::duckdb::catalog::CatalogColumn {
                                    name: "id".into(),
                                    data_type: "INTEGER".into(),
                                    nullable: false,
                                    default: None,
                                    comment: None,
                                },
                                engine::duckdb::catalog::CatalogColumn {
                                    name: "amount".into(),
                                    data_type: "DECIMAL(12,2)".into(),
                                    nullable: true,
                                    default: None,
                                    comment: None,
                                },
                            ],
                        },
                        engine::duckdb::catalog::CatalogObject {
                            schema: "shop".into(),
                            name: "customers".into(),
                            kind: engine::duckdb::catalog::CatalogObjectKind::Table,
                            comment: None,
                            estimated_size: None,
                            column_count: 0,
                            sql: None,
                            temporary: false,
                            columns: Vec::new(),
                        },
                    ],
                ),
                // 表段的两张临时表此刻都真在 `memory.rds_tmp` 里（三态里的"已加载"）
                (
                    engine::analysis::materialize::MATERIALIZE_CATALOG.to_string(),
                    vec![
                        engine::duckdb::catalog::CatalogObject {
                            schema: engine::duckdb::temp_table::temp_schema::SHARED_TEMP_SCHEMA
                                .into(),
                            name: "tmp_q_结果_3".into(),
                            kind: engine::duckdb::catalog::CatalogObjectKind::Table,
                            comment: None,
                            estimated_size: None,
                            column_count: 0,
                            sql: None,
                            temporary: true,
                            columns: Vec::new(),
                        },
                        engine::duckdb::catalog::CatalogObject {
                            schema: engine::duckdb::temp_table::temp_schema::SHARED_TEMP_SCHEMA
                                .into(),
                            name: "tmp_l_orders_shop_20261124120000_ab12cd34".into(),
                            kind: engine::duckdb::catalog::CatalogObjectKind::Table,
                            comment: None,
                            estimated_size: None,
                            column_count: 0,
                            sql: None,
                            temporary: true,
                            columns: Vec::new(),
                        },
                    ],
                ),
            ]),
            catalog_schemas: std::collections::BTreeMap::from([
                ("mysql_src".to_string(), vec!["shop".to_string()]),
                (
                    "analytics".to_string(),
                    vec!["main".to_string(), "mock_场景A".to_string()],
                ),
                ("memory".to_string(), vec!["rds_tmp".to_string()]),
            ]),
            mount_failures: Vec::new(),
        }
    }

    /// 洞察隐藏表即使物理存在于 `memory.rds_tmp`，只要没有 `analysis_table_sources`
    /// 业务登记，就不能靠目录扫描混进数据对象面板的表段。
    #[test]
    fn unregistered_insight_temp_table_is_not_a_table_group_row() {
        let mut collected = Collected::empty();
        collected.catalog_objects.insert(
            engine::analysis::materialize::MATERIALIZE_CATALOG.to_string(),
            vec![engine::duckdb::catalog::CatalogObject {
                schema: engine::duckdb::temp_table::temp_schema::SHARED_TEMP_SCHEMA.into(),
                name: "tmp_i_hidden_sample".into(),
                kind: engine::duckdb::catalog::CatalogObjectKind::Table,
                comment: None,
                estimated_size: None,
                column_count: 1,
                sql: None,
                temporary: true,
                columns: Vec::new(),
            }],
        );

        let rows = objects(&collected);

        assert!(
            !rows
                .iter()
                .any(|row| row.name == "tmp_i_hidden_sample"),
            "未登记的洞察物理表不能成为数据对象行"
        );
        assert!(
            !rows.iter().any(|row| row.group == Group::Table),
            "没有表源登记时不应生成表段行"
        );
    }

    /// 分组顺序是「越靠上越正在用」：源在最前，文件在最后。
    #[test]
    fn groups_follow_the_declared_order() {
        let rows = objects(&sample());
        let groups: Vec<Group> = rows.iter().map(|o| o.group).collect();
        let mut sorted = groups.clone();
        sorted.sort();
        assert_eq!(groups, sorted, "行必须按分组顺序连续排列");
        // 源段在最前：会话挂载、连接、文件库都在这里
        assert_eq!(rows.first().map(|o| o.group), Some(Group::Source));
        // 文件段在最后
        assert_eq!(rows.last().map(|o| o.group), Some(Group::File));
        // 三个真实段都要真出现过（云段是占位，只在树里、不进平铺行清单）
        for group in Group::ALL {
            if group == Group::Cloud {
                continue;
            }
            assert!(
                rows.iter().any(|o| o.group == group),
                "{} 段没有行，这条断言失去意义",
                group.title()
            );
        }
    }

    /// 段顺序的唯一权威 = `Group::ALL`，它必须与派生 `Ord`（声明顺序）完全一致。
    ///
    /// 视图的筛选 chips 直接遍历这个常量；一旦有人把新段插在声明中间却忘了改常量
    /// （或反过来），排序（`Ord`）与筛选（`ALL`）就会各说各话——这条测试当场拦住。
    #[test]
    fn groups_list_all_in_ord_order() {
        let all = Group::ALL;
        // 一段不漏
        for group in all {
            assert_eq!(
                Group::ALL.iter().filter(|item| **item == group).count(),
                1,
                "{} 在 ALL 里重复了",
                group.title()
            );
        }
        // 顺序与 Ord 一致（严格递增）
        for pair in all.windows(2) {
            assert!(
                pair[0] < pair[1],
                "{} 与 {} 的顺序与声明相反",
                pair[0].title(),
                pair[1].title()
            );
        }
    }

    /// 分析库的表（落库 / 自建 / 资产）同为 `analytics` 节点下的表，随底座归源层，靠小标区分身份。
    #[test]
    fn analytics_children_follow_the_base_source_group_and_keep_bare_sql_ref() {
        // 2026-12-18：分析库的表不再进平铺清单（第 8 条），它们在 `analytics` 节点下；
        // 归层口径：底座 catalog 的内容随源段，平铺表段只剩 `memory.rds_tmp` 临时表。
        let rows = analytics_children(&sample());
        // 2026-12-23：落表不再带 `res_` 前缀，库里名字就是用户给的名字，不再解析成可读名
        let own = rows
            .iter()
            .map(|(_, row)| row)
            .find(|o| o.key == "project:数据修复")
            .unwrap();
        assert_eq!(own.name, "数据修复");
        // 中间格只放注释：库里没写 COMMENT 就空着（装配时从元数据补，不写占位文案）
        assert_eq!(own.note, "");
        assert_eq!(own.group, Group::Source);
        assert!(!own.is_view(), "普通表不是视图");
        assert_eq!(
            own.sql_ref.as_deref(),
            Some("\"数据修复\""),
            "引用名是裸表名（分析库会话里 main 可见）"
        );
        // 表段只剩临时表：结果集 / 载入，分析库的表一张都不在平铺清单里
        let flat = objects(&sample());
        assert!(
            !flat.iter().any(|o| o.key.starts_with("project:")),
            "分析库的表不该出现在平铺清单里"
        );
    }

    /// 资产·表型只从资产行进：`information_schema` 会把它与自建表一起列出，
    /// 不排除的话同一张表出两行、其中一行错标「项目自建」——SQL 解析上它确实
    /// 不冲突（同名靠 catalog 区分），但**面板清单**上两行会让人以为有两份数据。
    #[test]
    fn asset_backed_tables_appear_only_as_asset_rows() {
        let mut c = sample();
        c.analysis_tables = vec![at("main", "数据修复"), at("rds_archive", "arp_客户画像_v2")];
        c.assets.push(AssetRow {
            name: "客户画像".into(),
            version: 2,
            detail: String::new(),
            payload_rel_path: None,
            resource_id: "arp_2".into(),
            analytics_table: Some("arp_客户画像_v2".into()),
        });
        // 合并后的行都在 `analytics` 节点下（第 8/9 条）
        let rows: Vec<Object> = analytics_children(&c)
            .into_iter()
            .map(|(_, row)| row)
            .collect();
        // 表名只出现一次：资产行（不在「项目自建」里再列一遍）
        let hits: Vec<&Object> = rows
            .iter()
            .filter(|o| o.name == "arp_客户画像_v2" || o.key == "asset:arp_2")
            .collect();
        assert_eq!(hits.len(), 1, "同一张表只该有一行：{hits:?}");
        assert!(
            hits[0].key.starts_with("asset:"),
            "归属由资产登记说了算，行键是 asset:：{hits:?}"
        );
        // 自建表不受影响
        assert!(rows.iter().any(|o| o.key == "project:数据修复"));
    }

    /// `analytics` 节点下的表：schema 分桶 + 合并身份 + 表段收窄（第 8/9 条，2026-12-18）。
    #[test]
    fn analytics_node_lists_its_tables_with_merged_identity() {
        let mut c = sample();
        c.analysis_tables = vec![
            at("main", "orders"),
            at("main", "res_订单明细_20261115103000"),
            at("rds_archive", "arp_客户画像_v2"),
        ];
        c.table_sources = vec![table_source_row(
            "tmp_q_1",
            engine::persistence::analysis_table_sources::TableSourceKind::Result,
            "SELECT 1",
        )];
        c.assets.push(AssetRow {
            name: "客户画像".into(),
            version: 2,
            detail: String::new(),
            payload_rel_path: None,
            resource_id: "arp_2".into(),
            analytics_table: Some("arp_客户画像_v2".into()),
        });
        let children = analytics_children(&c);
        // schema 两层：项目侧表（自建 + 落库结果集）在 `main`，资产本体在 `rds_archive`
        let mut schemas: Vec<&str> = children.iter().map(|(schema, _)| schema.as_str()).collect();
        schemas.sort();
        schemas.dedup();
        assert_eq!(schemas, vec!["main", "rds_archive"], "{children:?}");
        // 一行一身份：资产本体不再单出一行「未登记」
        assert!(
            !children
                .iter()
                .any(|(_, row)| row.key == "project:arp_客户画像_v2"),
            "资产本体不该再出一行未登记"
        );
        let asset = children
            .iter()
            .map(|(_, row)| row)
            .find(|row| row.key == "asset:arp_2")
            .expect("资产行要在 analytics 节点下");
        assert!(asset.key.starts_with("asset:"), "资产行键：{}", asset.key);
        assert!(
            asset.note.contains("只读"),
            "只读写在副标题：{}",
            asset.note
        );
        // 表段只剩会话级临时表：分析库的表一张都不在平铺清单里
        let flat = objects(&c);
        assert!(
            flat.iter()
                .filter(|o| o.group == Group::Table)
                .all(|o| o.key.starts_with("result:") || o.key.starts_with("load:")),
            "表段只该有结果集 / 载入：{flat:?}"
        );
    }

    /// 空 schema 也必须保留展开位：schema 名单来自 `duckdb_schemas()`，不能只从非空表桶反推。
    #[test]
    fn empty_analytics_schema_remains_expandable() {
        let mut c = Collected::empty();
        c.project_open = true;
        c.attached_aliases.push("analytics".to_string());
        c.catalog_schemas.insert(
            "analytics".to_string(),
            vec![
                "main".to_string(),
                "rds_internal".to_string(),
                "information_schema".to_string(),
            ],
        );

        let root = Object {
            key: analytics_key(),
            name: "analytics".to_string(),
            note: String::new(),
            group: Group::Source,
            view: false,
            mounted: true,
            sql_ref: None,
        };
        let analytics = assemble_analytics_node(root, &c);
        assert_eq!(analytics.stat, "1 个 schema");
        assert_eq!(analytics.children.len(), 1, "框架 / 系统 schema 不进面板");
        let main = &analytics.children[0];
        assert_eq!(main.name, "main");
        assert!(main.expandable(), "空 schema 仍保留箭头与展开层");
        assert_eq!(main.stat, "0 张表");
    }

    /// 表源未加载且有上次执行错误时，错误要传到树节点，供行图标走红态。
    #[test]
    fn failed_table_source_carries_node_error() {
        let mut c = Collected::empty();
        c.project_open = true;
        let mut row = table_source_row(
            "broken_result",
            engine::persistence::analysis_table_sources::TableSourceKind::Result,
            "SELECT * FROM missing_source.orders",
        );
        row.last_error = Some("源没挂上".to_string());
        c.table_sources = vec![row];

        let object = objects(&c)
            .into_iter()
            .find(|row| row.key == "result:broken_result")
            .expect("表层登记行");
        let node = assemble_node(object, &c);
        assert!(!node.mounted);
        assert_eq!(node.error.as_deref(), Some("加载失败：源没挂上"));
    }

    /// 资产身份用 `resource_id`，不用名字。
    ///
    /// 名字可改、可重名：拿名字当 key 时两份同名资产会合成一个身份（选中一份等于
    /// 两份都选中），取样还可能读到另一份的本体；改名则让「已选」凭空消失。
    #[test]
    fn asset_identity_is_the_resource_id_not_the_name() {
        let mut c = sample();
        // 进面板的资产只剩表型（文件型一律经文件源，不再单独出行）
        c.assets = vec![
            AssetRow {
                name: "月度经营".into(),
                version: 2,
                detail: String::new(),
                payload_rel_path: None,
                resource_id: "arp_a".into(),
                analytics_table: Some("res_月度经营_2".into()),
            },
            AssetRow {
                name: "月度经营".into(),
                version: 5,
                detail: String::new(),
                payload_rel_path: None,
                resource_id: "arp_b".into(),
                analytics_table: Some("res_月度经营_5".into()),
            },
        ];
        let assets: Vec<Object> = analytics_children(&c)
            .into_iter()
            .map(|(_, row)| row)
            .filter(|o| o.key.starts_with("asset:"))
            .collect();
        assert_eq!(assets.len(), 2, "同名两份资产必须各占一行：{assets:?}");
        assert!(assets.iter().any(|o| o.key == "asset:arp_a"));
        assert!(assets.iter().any(|o| o.key == "asset:arp_b"));
    }

    /// 资产行的口径：标「只读 · 最新 vN」，不给版本选择（模型层没有这个字段）；
    /// 表型资产在源段 `analytics` 节点下，随本体 catalog 归源层。
    #[test]
    fn asset_rows_carry_latest_version_and_are_read_only() {
        let mut c = sample();
        c.assets.push(AssetRow {
            name: "客户画像".into(),
            version: 2,
            detail: String::new(),
            payload_rel_path: None,
            resource_id: "arp_2".into(),
            analytics_table: Some("arp_客户画像_v2".into()),
        });
        // 表型不进平铺清单，在 `analytics` 节点下（第 8 条）
        assert!(
            objects(&c).iter().all(|o| o.key != "asset:arp_2"),
            "表型资产不该出现在平铺清单里"
        );
        let asset = analytics_children(&c)
            .into_iter()
            .map(|(_, row)| row)
            .find(|o| o.key == "asset:arp_2")
            .unwrap();
        assert_eq!(asset.group, Group::Source, "表型资产随底座 catalog 归源层");
        assert!(asset.note.contains("只读"));
        assert!(asset.note.contains("最新 v2"));
        // 本体是库里的物理表，没有「快照 / 按需」这种文件模式
        assert!(
            !asset.note.contains("快照") && !asset.note.contains("按需"),
            "表型资产不该带文件模式：{}",
            asset.note
        );
        // 本体表不在项目库清单里 + 项目开着 → 清单是权威全集，判「本体不在了」
        assert!(!asset.mounted, "本体表已不在清单里，应标未挂载");
    }

    /// 2026-12-23 口径：文件型资产（有副本 / 引用型 / 非结构化）**一律不进面板**。
    /// 面板里的文件只有一个来路——登记成文件源；多开一条「直接读路径」的行，等于给
    /// 同一份文件两套引用名与生命周期。
    #[test]
    fn file_type_assets_never_enter_the_panel() {
        let mut c = sample();
        c.assets.push(AssetRow {
            name: "分析.sql".into(),
            version: 1,
            detail: String::new(),
            payload_rel_path: Some("assets/分析.sql".into()),
            resource_id: "arp_sql".into(),
            analytics_table: None,
        });
        c.assets.push(AssetRow {
            name: "外链.csv".into(),
            version: 1,
            detail: String::new(),
            payload_rel_path: None,
            resource_id: "arp_ref".into(),
            analytics_table: None,
        });
        let mut keys: Vec<String> = objects(&c).into_iter().map(|o| o.key).collect();
        keys.extend(analytics_children(&c).into_iter().map(|(_, row)| row.key));
        for gone in ["asset:arp_demo", "asset:arp_sql", "asset:arp_ref"] {
            assert!(
                !keys.contains(&gone.to_string()),
                "文件型资产已退出面板：{gone}"
            );
        }
    }

    /// v2-5：数据文件不再出 `f_*` 行（文件层只剩文件源），所以也不再有「归档为快照」入口；
    /// 库文件在源段（catalog），同样不给。
    #[test]
    fn data_files_leave_no_row_and_no_snapshot_entry() {
        let mut c = sample();
        c.loaded_files = vec![
            ("f_orders".into(), "D:/data/orders.csv".into()),
            ("f_warehouse".into(), "D:/data/warehouse.duckdb".into()),
        ];
        let rows = objects(&c);
        assert!(
            rows.iter().all(|o| o.key != "fileview:f_orders"),
            "数据文件已改走加源 → 文件源，不再单独出行"
        );
        let database = rows
            .iter()
            .find(|o| o.key == "fileview:f_warehouse")
            .unwrap();
        assert_eq!(database.group, Group::Source);
    }

    /// 行身份不靠文字小标：表 / 视图差别只保留为 `view` 事实，其余由 key 前缀与段承载。
    #[test]
    fn row_identity_is_carried_by_key_group_and_view_fact() {
        // 源段的叶子：数据还在源库，选它 = 从源库取样
        let leaf = Object {
            key: "reg:mysql_src|shop|orders".into(),
            name: "orders".into(),
            note: "mysql_src.shop".into(),
            group: Group::Source,
            view: false,
            mounted: true,
            sql_ref: None,
        };
        assert!(!leaf.is_view(), "基表不是视图");
        // 源段的视图：`view` 事实必须为真（旧口径曾按组把形态盖掉）
        let view = Object {
            view: true,
            ..leaf.clone()
        };
        assert!(view.is_view());
        // 源段一级行的身份在 key 前缀与段
        let conn = Object {
            key: "reg:mysql_src".into(),
            ..leaf.clone()
        };
        assert!(reg_alias(&conn.key).is_some());
        // 表段：同样叫 orders 的资产行靠 `asset:` 前缀与段区分
        let asset = Object {
            key: "asset:arp_1".into(),
            name: "orders".into(),
            group: Group::Table,
            ..leaf.clone()
        };
        assert!(asset.key.starts_with("asset:"));
        // 文件段只换段，身份键不变
        let file_asset = Object {
            group: Group::File,
            ..asset.clone()
        };
        assert_eq!(file_asset.group, Group::File);
        assert!(file_asset.key.starts_with("asset:"));
    }

    /// 行上的 `sql_ref` 只在「分析实例里裸名可见」的对象上给值：
    /// 结果集 / 项目分析库表 / 表型资产 / `f_*` 视图有；源库表、联邦源、加速源、
    /// 文件库（catalog）没有（要带连接上下文才拼得出，宁可空着也不给错的）。
    #[test]
    fn sql_references_only_cover_bare_name_objects() {
        let mut c = sample();
        c.loaded_files = vec![
            ("f_orders".into(), "D:/data/orders.csv".into()),
            ("f_warehouse".into(), "D:/data/warehouse.duckdb".into()),
        ];
        c.assets.push(AssetRow {
            name: "客户画像".into(),
            version: 1,
            detail: String::new(),
            payload_rel_path: None,
            resource_id: "arp_2".into(),
            analytics_table: Some("res_客户画像_1".into()),
        });
        let rows = objects(&c);
        let by = |key: &str| rows.iter().find(|o| o.key == key).unwrap();
        let by_analytics = |key: &str| {
            analytics_children(&c)
                .into_iter()
                .map(|(_, row)| row)
                .find(|o| o.key == key)
                .unwrap()
        };
        assert!(
            !rows.iter().any(|o| o.key == "fileview:f_orders"),
            "数据文件不出行（v2-5）"
        );
        // 文件型资产不进面板（2026-12-23 口径）：文件只能经文件源登记进来，
        // 所以 `sample()` 里那份 `arp_demo` 一行都不该出现
        assert!(
            rows.iter().all(|o| o.key != "asset:arp_demo"),
            "文件型资产已退出文件段"
        );
        // 表型资产在 `analytics` 节点下：本体是库里的物理表，引用名带 `rds_archive`
        assert!(
            by_analytics("asset:arp_2")
                .sql_ref
                .as_deref()
                .is_some_and(|s| s.starts_with('"')),
            "表型资产应当有裸名引用名"
        );
        // 库文件是 catalog：`别名.schema.表` 才查得到，行上不给
        assert_eq!(by("fileview:f_warehouse").sql_ref, None);
        // 源库连接行、结果集都按各自口径
        assert_eq!(
            by("reg:mysql_src").sql_ref,
            None,
            "源行只给别名：叶子才拼 <别名>.<schema>.<表>"
        );
        assert!(
            by("result:tmp_q_结果_3")
                .sql_ref
                .as_deref()
                .is_some_and(|s| s.starts_with('"'))
        );
    }

    /// 临时结果集是会话级对象：落在表段，挂载事实为真。
    #[test]
    fn session_objects_are_session_lived_and_rows_carry_mounted_fact() {
        let rows = objects(&sample());
        let result = rows.iter().find(|o| o.key.starts_with("result:")).unwrap();
        assert_eq!(result.group, Group::Table, "临时表落在表段，不单独成段");
        assert!(
            result.key.starts_with("result:"),
            "结果集身份在 key：{}",
            result.key
        );
        assert!(result.mounted, "进程单例里的表是已挂载事实");
    }

    /// 挂载失败的登记行**留在源段**（它就是要被点亮的那个空槽）：
    /// 图标第三态（红）由 `node.error` 承载，不用文字小标。
    #[test]
    fn unmounted_registration_stays_in_source_with_failure_reason() {
        let mut c = sample();
        // `oracle_src` 登记了但没挂上：别名不在 `attached_aliases`，上次失败原话在 mount_state
        c.registered_sources
            .push(registered_row("src_2", "库存库", None, "oracle_src"));
        c.mount_failures
            .push(("src_2".to_string(), "扩展未安装".to_string()));

        let row = objects(&c)
            .into_iter()
            .find(|o| o.key == "reg:oracle_src")
            .expect("未挂载的登记行必须留在源段");
        assert_eq!(row.group, Group::Source);
        assert!(!row.mounted, "没挂上就是没挂上（图标暗）");
        assert_eq!(row.note, "库存库", "副标题是显示名");

        // 失败原话落在节点上 → 图标第三态（红）
        let node = super::assemble_node(row, &c);
        assert_eq!(node.error.as_deref(), Some("扩展未安装"));
        assert!(node.children.is_empty(), "未挂载不给展开");
        assert!(
            !node.expandable(),
            "未挂载源与未连接连接根一致，不显示展开箭头"
        );
    }

    /// 同一个别名被两条文档会话各挂一次 → 面板仍只有**一行**（行身份是别名，不是会话）。
    #[test]
    fn same_alias_mounted_by_two_sessions_is_one_row() {
        let mut c = sample();
        c.session_sources = vec![
            SessionSource {
                owner: "编辑器 · a.sql".into(),
                alias: "mysql_src".into(),
                conn_id: Some("C_mysql_9".into()),
                note: "42 张表 · 主源".into(),
                failed: None,
            },
            SessionSource {
                owner: "编辑器 · b.sql".into(),
                alias: "mysql_src".into(),
                conn_id: Some("C_mysql_9".into()),
                note: "18 张表 · 已挂载".into(),
                failed: None,
            },
        ];
        let rows = objects(&c);
        assert!(
            !rows.iter().any(|o| o.key.starts_with("session:")),
            "会话行不再单出：{:?}",
            rows.iter().map(|o| o.key.as_str()).collect::<Vec<_>>()
        );
        assert_eq!(
            rows.iter().filter(|o| o.key == "reg:mysql_src").count(),
            1,
            "一条源只能一行"
        );
        let row = rows.iter().find(|o| o.key == "reg:mysql_src").unwrap();
        assert!(row.mounted, "别名在实例里挂着就是已挂载");
    }

    /// 两条登记行各出一行，身份是 `reg:<别名>`：别名不同就不许并成一行。
    #[test]
    fn two_registrations_keep_separate_identities() {
        let mut c = sample();
        c.registered_sources
            .push(registered_row("src_2", "库存库", None, "warehouse_src"));
        c.attached_aliases.push("warehouse_src".into());

        let rows = objects(&c);
        let a = rows
            .iter()
            .find(|o| o.key == "reg:mysql_src")
            .expect("第一条登记");
        let b = rows
            .iter()
            .find(|o| o.key == "reg:warehouse_src")
            .expect("第二条登记");
        assert_ne!(a.key, b.key);
        assert_eq!(a.name, "mysql_src", "正文是别名");
        assert_eq!(a.note, "订单库", "副标题是显示名");
        assert!(a.mounted && b.mounted);
    }

    /// 同名对象在不同来源里必须能区分（身份带前缀），否则工作集里会互相顶掉。
    #[test]
    fn identities_are_unique_across_sources() {
        let mut c = sample();
        c.analysis_tables = vec![at("main", "orders")];
        c.assets = vec![AssetRow {
            name: "orders".into(),
            version: 1,
            detail: String::new(),
            payload_rel_path: None,
            resource_id: "arp_orders".into(),
            analytics_table: None,
        }];
        c.table_sources = vec![table_source_row(
            "orders",
            engine::persistence::analysis_table_sources::TableSourceKind::Result,
            "SELECT * FROM shop.orders",
        )];
        let rows = objects(&c);
        let mut keys: Vec<&str> = rows.iter().map(|o| o.key.as_str()).collect();
        // 同名分析库表在 `analytics` 节点下（平铺清单里只剩结果集）；两处合起来也不许撞身份
        let analytics = analytics_children(&c);
        keys.extend(analytics.iter().map(|(_, row)| row.key.as_str()));
        assert!(keys.contains(&"project:orders"));
        assert!(keys.contains(&"result:orders"));
        // 文件型资产不再进文件段（2026-12-23 口径）：它没有 `analytics_table`，
        // 也就不该在任何一段出现
        assert!(
            !keys.contains(&"asset:arp_orders"),
            "文件型资产已退出面板：文件只能经文件源进来"
        );
        let unique: std::collections::BTreeSet<&str> = keys.iter().copied().collect();
        assert_eq!(unique.len(), keys.len(), "身份必须全局唯一");
    }

    /// 表段三态：表在 → 亮；表不在 → 未加载（暗）；上次失败 → 副标题带原话。
    /// 记录驱动之后"重启就空"是常态，三态必须让用户一眼看出"表没了、配方还在"。
    #[test]
    fn table_sources_show_three_states() {
        let mut c = sample();
        c.table_sources = vec![
            table_source_row(
                "tmp_q_在",
                engine::persistence::analysis_table_sources::TableSourceKind::Result,
                "SELECT 1",
            ),
            table_source_row(
                "tmp_q_不在",
                engine::persistence::analysis_table_sources::TableSourceKind::Result,
                "SELECT 2",
            ),
            table_source_row(
                "tmp_q_失败",
                engine::persistence::analysis_table_sources::TableSourceKind::Load,
                "SELECT 3",
            ),
        ];
        c.catalog_objects.insert(
            engine::analysis::materialize::MATERIALIZE_CATALOG.to_string(),
            vec![engine::duckdb::catalog::CatalogObject {
                schema: engine::duckdb::temp_table::temp_schema::SHARED_TEMP_SCHEMA.into(),
                name: "tmp_q_在".into(),
                kind: engine::duckdb::catalog::CatalogObjectKind::Table,
                comment: None,
                estimated_size: None,
                column_count: 0,
                sql: None,
                temporary: true,
                columns: Vec::new(),
            }],
        );
        c.table_sources[2].last_error = Some("配方里的源没挂上".to_string());

        let rows = objects(&c);
        let by = |name: &str| {
            rows.iter()
                .find(|row| {
                    row.key == format!("result:{name}") || row.key == format!("load:{name}")
                })
                .cloned()
                .expect("表段行")
        };

        let loaded = by("tmp_q_在");
        assert!(loaded.mounted, "表在 `memory.rds_tmp` 里就是亮的");
        assert!(
            loaded.key.starts_with("result:"),
            "结果集身份在 key：{}",
            loaded.key
        );

        let missing = by("tmp_q_不在");
        assert!(!missing.mounted, "表不在：图标暗、引用类动作不开放");
        assert!(
            missing.note.contains("未加载") && missing.note.contains("重新加载"),
            "副标题要告诉用户怎么回来：{}",
            missing.note
        );

        let failed = by("tmp_q_失败");
        assert!(!failed.mounted);
        assert!(
            failed.note.contains("加载失败") && failed.note.contains("配方里的源没挂上"),
            "失败要带原话：{}",
            failed.note
        );
    }

    /// 「载入内存」的表进表段：会话级、**不给升级为资产**（铁律第 11/35 条）。
    #[test]
    fn loaded_tables_are_session_rows_without_upgrade() {
        let c = sample();
        let rows = objects(&c);
        let loaded = rows
            .iter()
            .find(|row| row.key.starts_with("load:"))
            .expect("载入表要进表段");
        assert_eq!(loaded.group, Group::Table);
        assert!(loaded.sql_ref.is_some(), "进程单例里的表裸名可见");
    }

    /// 历史 `cas:<sha>` 表型资产（parquet 快照）**不出任何行**：它没有 catalog 归属，
    /// 既不进源段 `analytics` 节点、也不进文件段——这类资产在本仓已不存在，
    /// 留着登记值最多把它从库表清单里剔掉。
    #[test]
    fn parquet_snapshot_assets_produce_no_rows() {
        let mut c = sample();
        let table = format!("cas:{}", "ab".repeat(32));
        c.assets.push(AssetRow {
            name: "历史快照".into(),
            version: 1,
            detail: String::new(),
            payload_rel_path: None,
            resource_id: "arp_cas".into(),
            analytics_table: Some(table.clone()),
        });
        assert!(super::is_parquet_ref(&table));
        let mut keys: Vec<String> = objects(&c).into_iter().map(|o| o.key).collect();
        keys.extend(analytics_children(&c).into_iter().map(|(_, row)| row.key));
        assert!(
            !keys.iter().any(|key| key == "asset:arp_cas"),
            "parquet 快照资产不该出行：{keys:?}"
        );
    }

    /// 已加载文件按形态分派：库文件（ATTACH 成 catalog）进「已挂载的源」段，
    /// 子层与登记行同一套（`fileview_alias` 认它）；数据文件（`f_sales` 这类 `f_*` 视图）
    /// v2-5 起不再出行。
    #[test]
    fn only_database_files_get_a_row() {
        let rows = objects(&sample());
        let db_file = rows
            .iter()
            .find(|o| o.key == "fileview:f_warehouse")
            .expect("库文件要有行");
        assert_eq!(db_file.group, Group::Source, "ATTACH 的库是源");
        assert!(db_file.mounted, "加源随手挂的库文件：已挂载");
        assert_eq!(
            super::fileview_alias(&db_file.key),
            Some("f_warehouse"),
            "库文件行按 catalog 别名装配子层"
        );
        assert!(
            rows.iter().all(|o| o.key != "fileview:f_sales"),
            "数据文件不再进文件层（入口是加源 → 文件源）"
        );
    }

    /// 本地加速会话**不产生源段行**（第 42 条末段）：加速一次一个库，只在执行面存在。
    #[test]
    fn accel_sessions_do_not_produce_source_rows() {
        let rows = objects(&sample());
        assert!(
            rows.iter().all(|o| !o.key.starts_with("accel:")),
            "加速度会话不该出现在数据对象面板"
        );
    }

    /// 连接记录不在了：登记行照样在（源不许"蒸发"），只是图标不亮。
    #[test]
    fn registration_survives_missing_connection_row() {
        let mut c = sample();
        c.connections.clear();
        c.accel_sources.clear();
        c.session_sources.clear();
        c.attached_aliases.clear();

        let row = objects(&c)
            .into_iter()
            .find(|o| o.key == "reg:mysql_src")
            .expect("登记行要在");
        assert_eq!(row.group, Group::Source);
        assert!(!row.mounted, "实例里没有这个别名 = 未挂载");
        assert_eq!(row.note, "订单库", "副标题是显示名");
    }

    /// 源层：登记行零 I/O 进清单，**已挂载**时把实例里的 `schema → 表` 内联；
    /// 叶子身份用 `|` 分段（父行 key + schema + 表），叶子不再反解成展开目标。
    #[test]
    fn registered_rows_are_listed_and_table_keys_round_trip() {
        let c = sample();
        let rows = objects(&c);
        let row = rows
            .iter()
            .find(|o| o.key == "reg:mysql_src")
            .expect("登记行要有一行");
        assert_eq!(row.group, Group::Source);
        assert_eq!(row.name, "mysql_src", "正文是别名");
        assert_eq!(row.note, "订单库", "副标题是显示名");
        assert!(row.mounted, "别名在实例里挂着");

        // 已挂载行：子树取自实例（一个 schema 一个容器，其下「表 / 视图」两组；
        // sample 的两张都是表，所以只有「表」一组、没有空的「视图」行）
        let node = super::assemble_node(row.clone(), &c);
        assert!(node.error.is_none());
        assert_eq!(node.children.len(), 1, "sample 里只有一个 schema");
        let schema = &node.children[0];
        assert_eq!(schema.name, "shop");
        assert_eq!(schema.children.len(), 1, "只有表组");
        assert_eq!(schema.children[0].name, "表");
        assert_eq!(schema.children[0].kind, super::NodeKind::Folder);
        assert_eq!(schema.children[0].children.len(), 2);
        let leaf = schema.children[0]
            .children
            .iter()
            .find(|n| n.name == "customers")
            .expect("customers 叶子");
        assert_eq!(
            leaf.object.as_ref().and_then(|o| o.sql_ref.as_deref()),
            Some("\"mysql_src\".\"shop\".\"customers\"")
        );
        assert_eq!(super::reg_alias(&leaf.key), None, "叶子不是源行");
        assert!(
            leaf.object.as_ref().is_some_and(|o| !o.is_view()),
            "customers 是基表（视图另有 view 事实）"
        );
    }

    /// 表型资产的本体表从分析库里消失 = `mounted = false`；没开项目时清单不是权威全集，
    /// 不能拿它判「表不在」。
    #[test]
    fn table_assets_go_unmounted_when_their_backing_table_disappears() {
        let mut c = sample();
        c.analysis_tables.push(at("rds_archive", "arp_客户画像_v2"));
        c.assets.push(AssetRow {
            name: "客户画像".into(),
            version: 2,
            detail: String::new(),
            payload_rel_path: None,
            resource_id: "arp_2".into(),
            analytics_table: Some("arp_客户画像_v2".into()),
        });
        // 表型资产在 `analytics` 节点下（第 8 条），挂载事实也在那一份清单里
        let analytics_asset = |c: &Collected| {
            analytics_children(c)
                .into_iter()
                .map(|(_, row)| row)
                .find(|o| o.key == "asset:arp_2")
                .unwrap()
        };
        let asset = analytics_asset(&c);
        assert!(asset.mounted, "本体表在，挂载事实为真");

        // 表没了（被删 / 换了项目）：行留着、挂载事实记为未挂载
        c.analysis_tables
            .retain(|row| row.name != "arp_客户画像_v2");
        let stale = analytics_asset(&c);
        assert!(!stale.mounted, "本体表不在了 = 未挂载");

        // 没开项目时分析库清单必然为空、不是权威全集：不能拿它判「表不在」
        c.project_open = false;
        let asset = analytics_asset(&c);
        assert!(asset.mounted, "没项目就无从判断，不该误标未挂载");
    }

    /// `tree()` 装配：固定四段标题（源 / 表 / 文件 / 云）；每一层都在装配时装好
    /// （子层取自 DuckDB 元数据快照，没有待加载节点）；资产叶子不再进文件段。
    #[test]
    fn tree_assembles_sections_and_nested_children() {
        // 本体行来自进程全局底座清单（宿主开项目时 `set_bases`）；测试内注入一条保证确定性。
        engine::duckdb::federation::session::set_bases(vec![
            engine::duckdb::federation::session::BaseMount {
                alias: super::analytics_key()
                    .trim_start_matches("base:")
                    .to_string(),
                path: "D:/data/project.duckdb".into(),
            },
        ]);
        let mut collected = sample();
        // 库文件行的子层与登记行同一份快照：给它一条 catalog 好验证"内联、可展开"。
        collected.catalog_objects.insert(
            "f_warehouse".to_string(),
            vec![engine::duckdb::catalog::CatalogObject {
                schema: "main".into(),
                name: "daily".into(),
                kind: engine::duckdb::catalog::CatalogObjectKind::Table,
                comment: None,
                estimated_size: None,
                column_count: 0,
                sql: None,
                temporary: false,
                columns: Vec::new(),
            }],
        );
        let sections = super::tree(&collected);

        // 四段齐全，顺序 = Group::ALL
        assert_eq!(sections.len(), 4);
        let kinds: Vec<Group> = sections.iter().map(|n| n.group).collect();
        assert_eq!(kinds, Group::ALL.to_vec());
        assert!(sections.iter().all(|n| n.kind == super::NodeKind::Section));

        // 源段：analytics 本体内联 schema→表；库文件行同样内联（快照里有什么就有什么）。
        let source = &sections[0];
        let analytics = source
            .children
            .iter()
            .find(|n| n.key == super::analytics_key())
            .expect("analytics 本体节点要在源段");
        assert!(analytics.loaded, "本地产物内联即视为已加载");
        assert!(
            analytics
                .children
                .iter()
                .all(|n| n.kind == super::NodeKind::Schema),
            "analytics 下一层是 schema 容器"
        );
        // 库文件行：子层来自 `catalog_objects`，装配完就是 loaded，展开不再请求任何人。
        let db_file = source
            .children
            .iter()
            .find(|n| n.key == "fileview:f_warehouse")
            .expect("库文件行要在源段");
        assert!(db_file.loaded, "快照里有这个 catalog = 已加载");
        assert_eq!(db_file.children.len(), 1, "一个 schema");
        assert_eq!(db_file.children[0].name, "main");
        let folder = &db_file.children[0].children[0];
        assert_eq!(
            folder.kind,
            super::NodeKind::Folder,
            "schema 下先是类别文件夹"
        );
        assert_eq!(folder.name, "表");
        assert_eq!(folder.children[0].name, "daily");

        // 文件段：内置 project / global 与用户 src_* 都是「一源一棵子树」——
        // 资产行不再进文件段（文件只能经文件源来）。
        let file = &sections[2];
        for builtin in [
            crate::services::builtin_sources::PROJECT_SCHEMA,
            crate::services::builtin_sources::GLOBAL_SCHEMA,
        ] {
            let node = file
                .children
                .iter()
                .find(|n| n.key == super::file_source_key(builtin))
                .unwrap_or_else(|| panic!("内置 {builtin} 源节点要在文件段"));
            assert!(!node.mounted, "内置源默认未挂载：图标不亮、不展开");
            assert!(node.children.is_empty(), "未挂载不该有表叶子");
        }
        let file_source = file
            .children
            .iter()
            .find(|n| n.key == super::file_source_key("src_sales"))
            .expect("文件源登记行要在文件段");
        assert_eq!(file_source.children.len(), 2, "两件产物各一行");
    }

    /// 三段「加载到字段」：源登记行的表叶、文件源的表叶、表段（`rds_tmp`）的行，
    /// 只要实例元数据里有这个对象，就要挂出**列叶子**（`NodeKind::Column`，引用名是带引号的列名）。
    #[test]
    fn loaded_objects_carry_column_leaves() {
        let mut c = sample();
        // 源层：`mysql_src` 登记行 → `shop` schema 容器 → `orders` 表（sample 里给了 2 列）
        let registered = objects(&c)
            .into_iter()
            .find(|o| o.key == "reg:mysql_src")
            .expect("登记行本身");
        let node = super::assemble_node(registered, &c);
        let orders = find_named(&node, "orders").expect("表叶 orders");
        assert_eq!(
            orders
                .children
                .iter()
                .map(|child| (child.kind, child.name.as_str()))
                .collect::<Vec<_>>(),
            vec![
                (super::NodeKind::Column, "id"),
                (super::NodeKind::Column, "amount"),
            ],
            "列按声明序挂出，种类是 Column"
        );
        assert_eq!(
            orders.children[0]
                .object
                .as_ref()
                .and_then(|o| o.sql_ref.clone()),
            Some("\"id\"".to_string()),
            "列节点的引用名是带引号的列名（拖拽插入 / 复制引用名都用它）"
        );

        // 表段：`rds_tmp` 里的结果集（`memory` 库）同样挂列
        c.table_sources = vec![table_source_row(
            "tmp_q_7",
            engine::persistence::analysis_table_sources::TableSourceKind::Result,
            "SELECT 7",
        )];
        c.catalog_objects.insert(
            engine::analysis::materialize::MATERIALIZE_CATALOG.to_string(),
            vec![engine::duckdb::catalog::CatalogObject {
                schema: engine::duckdb::temp_table::temp_schema::SHARED_TEMP_SCHEMA.into(),
                name: "tmp_q_7".into(),
                kind: engine::duckdb::catalog::CatalogObjectKind::Table,
                comment: None,
                estimated_size: None,
                column_count: 1,
                sql: None,
                temporary: true,
                columns: vec![engine::duckdb::catalog::CatalogColumn {
                    name: "总金额".into(),
                    data_type: "DECIMAL(18,2)".into(),
                    nullable: true,
                    default: None,
                    comment: None,
                }],
            }],
        );
        let result = objects(&c)
            .into_iter()
            .find(|o| o.key == "result:tmp_q_7")
            .expect("表段的结果集行");
        let node = super::assemble_node(result, &c);
        assert_eq!(node.children.len(), 1);
        assert_eq!(node.children[0].name, "总金额");
        assert_eq!(
            node.children[0].stat, "DECIMAL(18,2)",
            "列行的最右格是数据类型"
        );
        assert_eq!(
            node.children[0].object.as_ref().map(|o| o.note.as_str()),
            Some(""),
            "中间格只放列注释（没有就空着）"
        );
        assert_eq!(node.stat, "1 列", "表段行最右格是「N 行 · N 列」/「N 列」");
    }

    /// 行内三格口径（2026-12-23 拍板）：名字靠左、注释紧随名字、统计 / 类型在最右。
    /// 统计一律取元数据原值，取不到就空着（不写 0 / —）。
    #[test]
    fn rows_carry_comment_in_the_middle_and_stats_on_the_right() {
        let mut c = sample();
        // 给 `orders` 写一条注释、给一个估算行数；再补一张视图
        {
            let rows = c.catalog_objects.get_mut("mysql_src").unwrap();
            let orders = rows.iter_mut().find(|o| o.name == "orders").unwrap();
            orders.comment = Some("订单主表".into());
            orders.estimated_size = Some(1_234);
            rows.push(engine::duckdb::catalog::CatalogObject {
                schema: "shop".into(),
                name: "big_orders".into(),
                kind: engine::duckdb::catalog::CatalogObjectKind::View,
                comment: Some("大额订单".into()),
                estimated_size: None,
                column_count: 3,
                sql: Some("SELECT * FROM orders".into()),
                temporary: false,
                columns: Vec::new(),
            });
        }
        let row = objects(&c)
            .into_iter()
            .find(|o| o.key == "reg:mysql_src")
            .expect("登记行");
        let node = super::assemble_node(row, &c);

        // catalog 行：最右是 schema 个数
        assert_eq!(node.stat, "1 个 schema");
        let shop = &node.children[0];
        // schema 行：最右是表 / 视图清点（分开报）
        assert_eq!(shop.stat, "2 张表 · 1 个视图");
        let orders = find_named(shop, "orders").expect("orders 叶子");
        // 表行：中间注释、最右「N 行 · N 列」
        assert_eq!(
            orders.object.as_ref().map(|o| o.note.as_str()),
            Some("订单主表")
        );
        assert_eq!(orders.stat, "1234 行 · 2 列");
        let view = find_named(shop, "big_orders").expect("视图叶子");
        assert_eq!(
            view.object.as_ref().map(|o| o.note.as_str()),
            Some("大额订单")
        );
        // 视图没有行数可估：只报列
        assert_eq!(view.stat, "3 列");

        // 没写注释的表：中间格空着，不拿引用名 / 类型充数
        let customers = find_named(shop, "customers").expect("customers 叶子");
        assert_eq!(customers.object.as_ref().map(|o| o.note.as_str()), Some(""));
        // 估算行数缺失时不写行，只报列
        assert_eq!(customers.stat, "0 列");
    }

    /// schema 下一层是「表 / 视图」两组（对齐导航栏 `NavFolder`）：空组不出行、组 key 带
    /// `/tables` `/views` 后缀、叶子 key 不变；视图行的小标是「视图」（不是「库表」）。
    #[test]
    fn folders_group_tables_and_views_without_empty_groups() {
        let mut c = sample();
        // 给 `shop` 加一张视图：`duckdb_views()` 在快照里是同一个列表，`kind` 区分
        c.catalog_objects.get_mut("mysql_src").unwrap().push(
            engine::duckdb::catalog::CatalogObject {
                schema: "shop".into(),
                name: "big_orders".into(),
                kind: engine::duckdb::catalog::CatalogObjectKind::View,
                comment: None,
                estimated_size: None,
                column_count: 0,
                sql: Some("SELECT * FROM orders".into()),
                temporary: false,
                columns: Vec::new(),
            },
        );
        let row = objects(&c)
            .into_iter()
            .find(|o| o.key == "reg:mysql_src")
            .expect("登记行");
        let node = super::assemble_node(row, &c);
        let shop = node
            .children
            .iter()
            .find(|child| child.name == "shop")
            .expect("schema 容器");
        let folders: Vec<(&str, super::NodeKind, &str)> = shop
            .children
            .iter()
            .map(|child| (child.name.as_str(), child.kind, child.key.as_str()))
            .collect();
        assert_eq!(
            folders,
            vec![
                ("表", super::NodeKind::Folder, "reg:mysql_src|shop|/tables"),
                ("视图", super::NodeKind::Folder, "reg:mysql_src|shop|/views"),
            ],
            "两组固定顺序（表 → 视图），组 key 带 NavFolder 后缀"
        );
        let views = &shop.children[1];
        assert_eq!(
            views
                .children
                .iter()
                .map(|child| (child.name.as_str(), child.kind))
                .collect::<Vec<_>>(),
            vec![("big_orders", super::NodeKind::Table)]
        );
        assert!(
            views.children[0]
                .object
                .as_ref()
                .is_some_and(|obj| obj.is_view()),
            "视图行必须带 view 事实（图标 / 计数用）"
        );
        // 叶子 key 不带组段：引用名 / 右键动作 / 取样回查仍按叶子 key 走
        assert_eq!(views.children[0].key, "reg:mysql_src|shop|big_orders");
    }

    /// 没加载的对象不出列（`catalog_objects` 里没有它）：叶子就是叶子。
    #[test]
    fn unloaded_object_has_no_column_leaves() {
        let c = sample();
        let registered = objects(&c)
            .into_iter()
            .find(|o| o.key == "reg:mysql_src")
            .expect("登记行本身");
        let node = super::assemble_node(registered, &c);
        let customers = find_named(&node, "customers").expect("表叶 customers");
        assert!(
            customers.children.is_empty(),
            "元数据里没有列就是没有列，不编造"
        );
        assert!(!customers.has_children(), "无列的叶子不可展开");
    }
}

#[cfg(test)]
mod temp_source_tests {
    use super::temp_source_for;

    #[test]
    fn maps_key_segments_to_sources() {
        assert_eq!(
            temp_source_for("result:orders"),
            Some(engine::duckdb::temp_table::TempTableSource::Query)
        );
        assert_eq!(
            temp_source_for("load:orders"),
            Some(engine::duckdb::temp_table::TempTableSource::Load)
        );
        // 洞察 / Mock / 插件不进面板，纯表名也反解不出来源
        assert_eq!(temp_source_for("tmp_i_eda"), None);
        assert_eq!(temp_source_for("orders"), None);
    }

    /// 源行的"为什么挂不上"要分两层说：能力（本机有没有）/ 开关（项目启没启用）。
    ///
    /// 纯文件读，不建库、不联网：`extension_state` 是内存账本（没试过 = 不拦），
    /// 策略门读项目 `engine_extensions.policy`。DuckDB 文件源没有扩展，两层都不适用。
    #[test]
    fn ability_block_separates_project_switch_from_missing_capability() {
        let dir = std::env::temp_dir().join(format!(
            "rds-ability-block-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|value| value.as_nanos())
                .unwrap_or(0)
        ));
        let policy_dir = dir.join(".RSmeta").join("duckdb");
        std::fs::create_dir_all(&policy_dir).expect("建 .RSmeta/duckdb");
        let policy = policy_dir.join("engine_extensions.policy");

        // 默认白名单里的能力：不缺
        assert_eq!(super::ability_block(Some(&dir), "postgres"), None);
        // 社区扩展默认不放开：原因必须说清是**项目没启用**（不是本机没装）
        let blocked = super::ability_block(Some(&dir), "oracle").expect("默认不放开要给原因");
        assert!(
            blocked.contains("项目未启用") && blocked.contains("一键启用"),
            "文案要指向挂载时的一键启用：{blocked}"
        );
        // DuckDB 文件源是内核自带能力：不适用
        assert_eq!(super::ability_block(Some(&dir), "duckdb"), None);
        // 认不出的驱动本来也进不了源段：不硬给一个"缺能力"
        assert_eq!(super::ability_block(Some(&dir), "redis"), None);

        // 项目显式启用之后 → 不缺
        std::fs::write(&policy, "allow = [\"oracle_scanner\"]\n").expect("写 policy");
        assert_eq!(super::ability_block(Some(&dir), "oracle"), None);

        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod memory_format_tests {
    use super::format_bytes;

    #[test]
    fn formats_bytes_by_magnitude() {
        assert_eq!(format_bytes(0), "0 B");
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(1536), "1.5 KB");
        assert_eq!(format_bytes(2 * 1024 * 1024 * 1024), "2.0 GB");
    }
}
