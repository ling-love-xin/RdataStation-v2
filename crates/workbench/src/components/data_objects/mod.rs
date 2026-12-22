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

use std::collections::HashMap;

use crate::panels::Shared;
use crate::services::builtin_sources::{GLOBAL_SCHEMA, PROJECT_SCHEMA};

use super::source_picker::{persistent_table_label, split_persistent_tables};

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
    /// 身份小标（「资产」「结果集」「载入」「库表」「文件源」…）：只作行内标签，
    /// 不参与分组——分组按 DuckDB 容器（见 [`Group`]）。
    pub pill: &'static str,
    /// 这个源 catalog 是否已挂进分析实例（未挂载候选为 `false`）。
    /// 表 / 文件叶子恒为 `true`。
    pub mounted: bool,
    /// 这一行在 SQL 里怎么引用（**带双引号的实际标识符**，铁律 G 第 30 条）。
    ///
    /// 只给"已经在分析实例里可见"的对象（`tmp_q_` / `analytics.main` 表 / `f_*`）；
    /// 源库表、联邦源要带连接上下文才拼得出，这里给 `None`——宁可空着，也不给一个
    /// 抄下去就跑不通的引用名。
    pub sql_ref: Option<String>,
    /// 资产叶子归属的内置文件源 schema（仅文件段资产行有值）：
    /// `project` = 文件型资产，`global` = 全局表快照；其余行 `None`。
    pub asset_schema: Option<&'static str>,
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

/// 目录树节点（递归 `children`，对齐导航栏 `NavNode` 的懒加载口径）。
///
/// - 本地三层（`analytics` / 文件源 / 表段临时表）在 `collect` 时内联进 `children`，
///   `loaded = true`；
/// - 远端连接 / 联邦源的表清单走后台 worker 列举：节点先以 `loaded = false`、
///   `children = []` 进入树，展开时请求列举，回执回填 `children`（`loaded = true`）；
/// - `error` 承载可读失败原因（不静默吞噬），`expand_path` 记录展开时要加载谁。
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
    /// 子节点（递归）。
    pub children: Vec<Node>,
    /// 子节点是否已加载（`false` = 远端待列举 / 尚未展开）。
    pub loaded: bool,
    /// 加载失败原因（有值时展示错误占位 + 重试）。
    pub error: Option<String>,
    /// 展开该节点时要加载的身份描述（远端列举用；本地内联节点为 `None`）。
    pub source_ref: Option<SourceRef>,
    /// 连接行节点在分析实例里的 catalog 名（= 挂载别名）。回执带回来才填，
    /// 展开时作为「数据库」层显出来；其余节点为 `None`。
    pub catalog: Option<String>,
}

impl Node {
    /// 构造本地内联节点（`loaded = true`，无子节点）。
    pub fn leaf(
        object: Object,
        kind: NodeKind,
        children: Vec<Node>,
    ) -> Self {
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
            children,
            loaded: true,
            error: None,
            source_ref: None,
            catalog: None,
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
            children,
            loaded: true,
            error: None,
            source_ref: None,
            catalog: None,
        }
    }

    /// 远端待加载节点（已挂载但表清单未列举的源）：`loaded = false`、`children = []`，
    /// 展开时按 `source_ref` 走后台 worker 回执回填。
    pub fn remote(
        object: Object,
        kind: NodeKind,
        source_ref: SourceRef,
    ) -> Self {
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
            children: Vec::new(),
            loaded: false,
            error: None,
            source_ref: Some(source_ref),
            catalog: None,
        }
    }

    /// 纯叶子（无子节点）。
    pub fn leaf_only(object: Object, kind: NodeKind) -> Self {
        Self::leaf(object, kind, Vec::new())
    }

    /// 节点上是否有可展开的子节点（含待加载的远端源）。
    pub fn has_children(&self) -> bool {
        !self.children.is_empty() || !self.loaded
    }

    /// 按 key 递归找子节点（含自身），返回可变引用。
    pub fn find_mut(&mut self, key: &str) -> Option<&mut Node> {
        if self.key == key {
            return Some(self);
        }
        self.children.iter_mut().find_map(|child| child.find_mut(key))
    }

    /// 远端列举回执回插：填子节点、标记已加载、写 catalog 名（连接行），清错误。
    pub fn attach_children(&mut self, children: Vec<Node>, catalog: Option<String>, error: Option<String>) {
        self.children = children;
        self.loaded = error.is_none();
        self.catalog = catalog;
        self.error = error;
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

    /// 行内小标（铁律 G 第 30 条）。
    /// 源段的**叶子**（`srctable:`）才是「源库里的表」；源段的一级行是连接 /
    /// 挂载的库，它们本身不是数据对象，保持自己的身份。
    pub fn pill_text(&self) -> String {
        match self.group {
            Group::Source if self.key.starts_with("srctable:") => "库表".to_string(),
            _ => self.pill.to_string(),
        }
    }

    /// 这一行是不是视图（`VIEW`）：仅按身份小标区分，物化表 / 基表返回 `false`。
    pub fn is_view(&self) -> bool {
        matches!(self.pill, "视图")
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
/// 只带**展示信息**：表清单要逐层 introspect，属于面板展开时的懒加载，
/// 取数时不该顺手查一遍（打开面板就查所有连接 = 卡在 introspect 上）。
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
/// 连接行只带展示信息（表清单由面板展开时懒加载，见 [`ConnRow`]）。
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
    pub catalog_objects:
        std::collections::BTreeMap<String, Vec<engine::duckdb::catalog::CatalogObject>>,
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
            catalog_objects: std::collections::BTreeMap::new(),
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
                // 现在只有项目分析库这一个底座（全局 `rds_global` 已退役）；别的底座将来出现时
                // 就按"底座"称呼它，不编一个不存在的中文库名。
                "分析库底座".to_string()
            },
            group: Group::Source,
            pill: "",
            mounted: true,
            sql_ref: None,
            asset_schema: None,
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
            pill: "",
            mounted,
            // 别名不是引用名：叶子（表）才拼 `<别名>.<schema>.<表>`
            sql_ref: None,
            asset_schema: None,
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
        let builtin = engine::duckdb::file_source::is_builtin_schema(&row.schema_name);
        out.push(Object {
            key: file_source_key(&row.schema_name),
            name: row.display_name.clone(),
            note,
            group: Group::File,
            pill: if builtin { "内置文件源" } else { "文件源" },
            mounted: installed,
            // 行本身是 schema（一个源一棵子树），引用名留给叶子
            sql_ref: None,
            asset_schema: None,
        });
    }

    // 分析库里的表**不再进这份清单**（铁律 C 组第 8 条，2026-12-18）：它们是 `analytics`
    // 这个 catalog 的内容，由源段 `analytics` 节点按「数据库 → schema → 表」展开，
    // 行身份与表型资产合并（[`analytics_children`]）。表段只剩 `memory.rds_tmp` 的临时表。

    // 资产按**本体形态**分派（2026-11-18 口径：资产对象全部进面板）：
    // 文件型本体在 `resources/`、全局表快照在 CAS → 都归文件段（第 17 条②③）；
    // 项目侧物理表的资产行在源段 analytics 节点下（与库表行合并），这里不出。
    // pill 都是「资产」，行上标注只读 + 最新版本
    for asset in &collected.assets {
        // 铁律 D 组第 14 条：非结构化文件（sql / py / md…）不是数据，不进文件段。
        // 表型资产不受这条限制（本体是库里的表，不是文件）。
        if asset.analytics_table.is_none() && !file_asset_is_analytic(asset) {
            continue;
        }
        // 表型资产里**项目侧物理表**那一档不出在这里：它在 `analytics` 节点下与库表行合并
        // （第 8 条）；只有 `cas:<sha>` 全局快照没有 catalog，按本体形态归文件段。
        if let Some(table) = asset.analytics_table.as_deref()
            && !is_parquet_ref(table)
        {
            continue;
        }
        // 全局快照「在不在」只看本机 CAS（系统级资产，与项目开没开无关）
        let table_gone = match asset.analytics_table.as_deref() {
            Some(table) => !asset_blob_present(table),
            None => false,
        };
        out.push(Object {
            // 身份用存档库的行 id（`resource_id`），不用名字：名字可改、可重名，
            // 用它当身份会让两份同名资产在工作集里互相顶掉（选中一个等于选中两个），
            // 改个名也会让「已选」凭空消失
            key: format!("asset:{}", asset.resource_id),
            name: asset.name.clone(),
            // 只读 + 最新版本：两件事都写在副标题，避免用户以为能选旧版。
            // 文件型再补取数模式（铁律 D 组第 15 条）：有副本 = 快照，无副本 = 按需（读源位置）。
            note: {
                let mode = match asset.analytics_table.is_some() {
                    // 表型没有「文件模式」这回事
                    true => String::new(),
                    false if asset.payload_rel_path.is_some() => " · 快照".to_string(),
                    false => " · 按需".to_string(),
                };
                match asset.detail.is_empty() {
                    true => format!("只读 · 最新 v{}{mode}", asset.version),
                    false => format!("只读 · 最新 v{} · {}{mode}", asset.version, asset.detail),
                }
            },
            // 走到这里的表型资产只剩 `cas:<sha>`：没有 catalog，按本体形态归文件段（第 17 条③）
            group: Group::File,
            pill: "资产",
            mounted: !table_gone,
            // parquet 快照给 `read_parquet('<本机路径>')`（见 [`asset_sql_ref`]）
            sql_ref: asset.analytics_table.as_deref().and_then(asset_sql_ref),
            // 文件型归 project、全局快照归 global（物理表资产已在 analytics 节点下，不进这里）
            asset_schema: Some(match asset.analytics_table.as_deref() {
                Some(table) if is_parquet_ref(table) => GLOBAL_SCHEMA,
                _ => PROJECT_SCHEMA,
            }),
        });
    }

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
            pill: row.kind.pill(),
            mounted: loaded,
            sql_ref: Some(sql_ident(&row.table_name)),
            asset_schema: None,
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
            pill: if is_database { "已挂载" } else { "已加载" },
            mounted: true,
            // 文件视图是 `f_*` 裸名；库文件是 catalog，引用要 `别名.schema.表`，不在这里编
            sql_ref: (!is_database).then(|| sql_ident(alias)),
            asset_schema: None,
        });
    }

    out.sort_by_key(|o| o.sort_key());
    out
}

/// 把归集后的扁平行装配成三段递归目录树。
///
/// 与导航栏 `NavNode` 同一口径：本地三层（`analytics` 本体、文件源、表段临时表）
/// 在 `collect` 时内联进 `children`（`loaded = true`）；远端已挂载源（联邦 / 连接 /
/// 文件库）表清单要后台列举，节点先以 `loaded = false`、`children = []` 挂
/// `source_ref`，展开时由 worker 回执回填。未挂载候选 / 表 / 文件都是叶子。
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
            _ => rows.into_iter().map(|row| assemble_node(row, collected)).collect(),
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

/// 文件段装配：内置文件源节点（`project` / `global` / 用户 `src_*`）作容器，
/// 文件型资产挂 `project`、全局快照挂 `global`，都作叶子；未挂载只出节点、叶子不展开。
fn assemble_file_children(rows: Vec<Object>, collected: &Collected) -> Vec<Node> {
    // 内置源节点行：登记行（改过名 / 范围）在 `file_sources` 里，没登记的保留字源也要出。
    let builtin_schemas = [PROJECT_SCHEMA, GLOBAL_SCHEMA];
    let mut nodes: Vec<Node> = builtin_schemas
        .iter()
        .map(|schema| {
            let row = collected
                .file_sources
                .iter()
                .find(|row| row.schema_name == *schema);
            let name = row
                .map(|row| row.display_name.clone())
                .unwrap_or_else(|| match *schema {
                    PROJECT_SCHEMA => "项目文件".to_string(),
                    _ => "全局资产".to_string(),
                });
            let mounted = row.is_some()
                && collected
                    .file_source_objects
                    .iter()
                    .any(|object| object.schema == *schema);
            Node::container(
                file_source_key(schema),
                name,
                NodeKind::FileSource,
                Group::File,
                Vec::new(),
                mounted,
            )
        })
        .collect();

    // 非内置的用户文件源（`src_*`）直接作为文件段子节点。
    for row in rows.iter() {
        if is_file_source_row(&row.key)
            && !builtin_schemas.contains(&file_source_schema(&row.key).unwrap_or_default())
        {
            nodes.push(assemble_node(row.clone(), collected));
        }
    }

    // 资产叶子按归属挂到内置源节点下：
    // - 文件型（`analytics_table = None`）→ `project`；
    // - 全局快照（`cas:<sha>`）→ `global`；
    // - 项目侧物理表资产（`arc_*`）已在 `analytics` 节点下，不出现在文件段。
    for row in rows.iter() {
        let Some(schema) = row.asset_schema else {
            continue;
        };
        let Some(node) = nodes.iter_mut().find(|node| node.key == file_source_key(schema))
        else {
            continue;
        };
        node.children.push(Node::leaf_only(row.clone(), NodeKind::File));
    }

    nodes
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
    let Some(object) = collected
        .catalog_objects
        .get(alias)
        .and_then(|objects| {
            objects.iter().find(|object| {
                object.schema == schema && names.iter().any(|name| object.name == *name)
            })
        })
    else {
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
                    note: column.data_type.clone(),
                    group,
                    pill: "",
                    mounted,
                    sql_ref: Some(engine::duckdb::file_source::quote_ident(&column.name)),
                    asset_schema: None,
                },
                NodeKind::Column,
            )
        })
        .collect()
}

/// 单行 → 节点：本地已知子树内联，远端源挂待加载标记，其余作叶子。
fn assemble_node(object: Object, collected: &Collected) -> Node {
    // 实例本体 `analytics`：本地清单内联（schema → 表），不走后台列举。
    if object.key == analytics_key() {
        return assemble_analytics_node(object, collected);
    }
    // 登记行 `reg:<别名>`：子树取自实例事实（`duckdb_databases()` 里这个别名下的
    // schema → 表 / 视图），一次全量读，不走后台列举。
    if let Some(alias) = reg_alias(&object.key).map(str::to_string) {
        return assemble_registered_node(object, alias, collected);
    }
    // 文件源节点：本地清单内联（直接是表 / 视图），不走后台列举。
    if is_file_source_row(&object.key) {
        return assemble_file_source_node(object, collected);
    }
    // 远端已挂载源：表清单待后台列举；未挂载 / 登记候选 / 表 / 文件均为叶子。
    let kind = leaf_kind(&object);
    // 表段（`rds_tmp` 里的结果集 / 载入表）：列就在实例里，`memory.rds_tmp."名"` 定位。
    // 未落表的查询产物根本不进这一段，所以这里出现的对象一律是已加载的。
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
        return Node::leaf(object, kind, columns);
    }
    match source_ref(&object.key) {
        Some(source_ref) if object.mounted => match source_ref {
            // 连接行：远端叶子按「数据库（catalog 别名）→ schema → 表」分三层，
            // catalog 名由回执带回来填进节点（`Node::catalog`）。
            SourceRef::Connection { .. } => assemble_remote_conn_node(object, source_ref),
            // 联邦 / 文件库：源行本身就是 catalog，回执叶子按 schema 直挂一层。
            _ => Node::remote(object, kind, source_ref),
        },
        _ => Node::leaf_only(object, kind),
    }
}

/// 登记行节点：**已挂载**时把实例里该 catalog 的 `schema → 表 / 视图` 直接内联，
/// **未挂载**时只留一行，并把上次失败的亲口原话带在 `error` 上（图标第三态）。
///
/// 为什么内联而不是留给后台列举：表清单本来就在实例里（`duckdb_tables()/duckdb_views()`），
/// 一次 `collect` 就全读到了；再为每条登记行走一次远端列举只是白等。
fn assemble_registered_node(object: Object, alias: String, collected: &Collected) -> Node {
    let mounted = object.mounted;
    let mut node = Node::leaf_only(object, NodeKind::Source);
    if !mounted {
        // 失败原话按登记行 id 存（`analysis_mount_state`），这里由别名反查。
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
            key: format!("reg:{alias}|{schema}|{table}"),
            name: table,
            note: format!("{alias}.{schema}"),
            group: Group::Source,
            pill: "",
            mounted: true,
            sql_ref: Some(sql_ref),
            asset_schema: None,
        };
        buckets
            .entry(schema)
            .or_default()
            .push((catalog_object, row));
    }
    let mut children: Vec<Node> = buckets
        .into_iter()
        .map(|(schema, rows)| {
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
                    Node::leaf(row, NodeKind::Table, columns)
                })
                .collect();
            Node::container(
                format!("{}|{}", node.key, schema),
                schema.clone(),
                NodeKind::Schema,
                Group::Source,
                leaves,
                true,
            )
        })
        .collect();
    children.sort_by(|a, b| a.name.cmp(&b.name));
    node.children = children;
    node.loaded = true;
    node
}

/// 远端连接节点：先挂一个待加载的 catalog 容器，回执回插后在其下按 schema 分组。
fn assemble_remote_conn_node(object: Object, source_ref: SourceRef) -> Node {
    let key = object.key.clone();
    let name = object.name.clone();
    let group = object.group;
    let mounted = object.mounted;
    Node {
        key,
        name,
        kind: NodeKind::Source,
        group,
        mounted,
        object: Some(object),
        children: Vec::new(),
        loaded: false,
        error: None,
        source_ref: Some(source_ref),
        catalog: None,
    }
}

/// 回执回插：连接行先挂一个 catalog 容器（名字取回执 `catalog`），其下按 schema 分桶；
/// 联邦 / 文件库的叶子直接按 schema 挂到源行下。
pub fn attach_remote_leaves(
    node: &mut Node,
    leaves: Vec<Object>,
    catalog: Option<String>,
    error: Option<String>,
) {
    let nodes = schema_container_nodes(&node.key, &leaves, leaf_schema);
    let children = match catalog.clone() {
        Some(catalog) if node.source_ref.as_ref().is_some_and(|r| {
            matches!(r, SourceRef::Connection { .. })
        }) => {
            let catalog_node = Node::container(
                format!("{}/{}", node.key, catalog),
                catalog,
                NodeKind::Catalog,
                Group::Source,
                nodes,
                node.mounted,
            );
            vec![catalog_node]
        }
        _ => nodes,
    };
    node.attach_children(children, catalog, error);
}

/// 叶子行所在 schema：连接叶子 note 为 `catalog.schema` 或 `schema`；联邦 / 文件库叶子
/// 自带 `schema`。反解不出归 `main`。
fn leaf_schema(leaf: &Object) -> String {
    // 连接行叶子：`srctable:{conn}|{catalog}|{schema}|{table}`，按第 3 段反解。
    if let Some((_, _, schema, _)) = source_table_parts(&leaf.key) {
        return if schema.is_empty() { "main".to_string() } else { schema.to_string() };
    }
    // 联邦 / 文件库叶子：`{parent_key}|{schema}|{table}`，倒数第 2 段是 schema。
    let mut parts = leaf.key.rsplitn(3, '|');
    parts.next();
    parts
        .next()
        .filter(|schema| !schema.is_empty())
        .map(|schema| schema.to_string())
        .unwrap_or_else(|| "main".to_string())
}

/// 把远端回执叶子按 schema 收成容器节点（连接行挂在 catalog 容器下；联邦 / 文件库直挂源行下）。
fn schema_container_nodes(
    parent_key: &str,
    leaves: &[Object],
    schema_of: impl Fn(&Object) -> String,
) -> Vec<Node> {
    let mut buckets: HashMap<String, Vec<Object>> = HashMap::new();
    for leaf in leaves {
        buckets.entry(schema_of(leaf)).or_default().push(leaf.clone());
    }
    let mut nodes: Vec<Node> = buckets
        .into_iter()
        .map(|(schema, rows)| {
            let leaves = rows
                .into_iter()
                .map(|row| Node::leaf_only(row, NodeKind::Table))
                .collect();
            Node::container(
                format!("{parent_key}|{schema}"),
                schema.clone(),
                NodeKind::Schema,
                Group::Source,
                leaves,
                true,
            )
        })
        .collect();
    nodes.sort_by(|a, b| a.name.cmp(&b.name));
    nodes
}

/// 按段与 key 前缀判定节点形态（叶子 / 容器用）。
fn leaf_kind(object: &Object) -> NodeKind {
    match object.group {
        Group::Source => NodeKind::Source,
        Group::Table => NodeKind::Table,
        Group::File => NodeKind::File,
        Group::Cloud => NodeKind::Cloud,    }
}

/// `analytics` 本体节点：下一层 schema，再下一层表（复用 `analytics_children`），表下一层列。
///
/// 列按 `catalog.schema.table` 三段到实例元数据里取（`alias` = 项目分析库别名）。
/// 行名可能被装饰过（`persistent:` 会拼上时间），所以候选名既取 `Object.name`，也取
/// key 里 `:` 后面那段 raw 表名。
fn assemble_analytics_node(object: Object, collected: &Collected) -> Node {
    let alias = engine::duckdb::federation::session::PROJECT_BASE_ALIAS;
    let kids = analytics_children(collected);
    let mut schemas: HashMap<String, Vec<Object>> = HashMap::new();
    for (schema, row) in kids {
        schemas.entry(schema).or_default().push(row);
    }
    let mut children: Vec<Node> = schemas
        .into_iter()
        .map(|(schema, rows)| {
            let leaves = rows
                .into_iter()
                .map(|row| {
                    let raw = row
                        .key
                        .split_once(':')
                        .map(|(_, rest)| rest.to_string())
                        .unwrap_or_else(|| row.name.clone());
                    let display = row.name.clone();
                    let columns = column_nodes(
                        alias,
                        &schema,
                        &[display.as_str(), raw.as_str()],
                        &row.key,
                        Group::Source,
                        true,
                        collected,
                    );
                    Node::leaf(row, NodeKind::Table, columns)
                })
                .collect();
            Node::container(
                format!("{}/{}", object.key, schema),
                schema.clone(),
                NodeKind::Schema,
                Group::Source,
                leaves,
                true,
            )
        })
        .collect();
    children.sort_by(|a, b| a.name.cmp(&b.name));
    Node::leaf(object, NodeKind::Source, children)
}

/// 文件源节点：下一层直接是表 / 视图（复用 `file_source_children`，不垫 schema 层），
/// 表再下一层列（文件源的产物都落在 `memory` 里，schema 就是建源时定的那个）。
fn assemble_file_source_node(object: Object, collected: &Collected) -> Node {
    let kids = file_source_children(collected);
    let leaves = kids
        .get(&object.key)
        .map(|rows| {
            rows.iter()
                .cloned()
                .map(|row| {
                    // key = `filesrctable:{schema}|{table}`：两段都要回来定位列
                    let rest = row.key.strip_prefix("filesrctable:").unwrap_or("");
                    let (schema, table) = rest.split_once('|').unwrap_or(("", ""));
                    let columns = column_nodes(
                        engine::analysis::materialize::MATERIALIZE_CATALOG,
                        schema,
                        &[table],
                        &row.key,
                        Group::File,
                        true,
                        collected,
                    );
                    Node::leaf(row, NodeKind::Table, columns)
                })
                .collect()
        })
        .unwrap_or_default();
    Node::leaf(object, NodeKind::FileSource, leaves)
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
/// `project:` / `persistent:` 加「未登记」小标。**不搬行**：归档成资产后同一行小标就变。
///
/// schema 归属（2026-12-22 起）：直接取 `analysis_tables` 里的**真实 schema**，
/// 不再按形态猜。资产行若在清单里找不到同名表（库还没挂 / 项目没开）才退回
/// `rds_archive`（表型资产的本体口径，与 [`asset_sql_ref`] 的引用名一致）。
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
    // 分档仍按表名前缀（`res_` = 结果集落库），但 schema 用真实值
    let names: Vec<String> = collected
        .analysis_tables
        .iter()
        .map(|row| row.name.clone())
        .collect();
    let (_, persistent) = split_persistent_tables(&names);
    let persistent_set: std::collections::HashSet<&str> =
        persistent.iter().map(|name| name.as_str()).collect();
    for table in &collected.analysis_tables {
        // 身份被资产占用的行不重复出（同一张表只一行）
        if asset_of_table.contains_key(table.name.as_str()) {
            continue;
        }
        let is_persistent = persistent_set.contains(table.name.as_str());
        // 引用名先算：`name` 会在结构体里被 move 掉（裸名在分析库会话里可见）
        let sql_ref = Some(sql_ident(&table.name));
        rows.push((
            table.schema.clone(),
            Object {
                key: if is_persistent {
                    format!("persistent:{}", table.name)
                } else {
                    format!("project:{}", table.name)
                },
                name: if is_persistent {
                    // 显示名做成「订单明细 · 2026-11-15 10:30:00」，身份仍是 raw 名（key）
                    persistent_table_label(&table.name)
                } else {
                    table.name.clone()
                },
                note: if is_persistent {
                    "结果集落库 · 可删除释放空间".to_string()
                } else {
                    "项目自建 · 未登记".to_string()
                },
                group: Group::Source,
                pill: "未登记",
                mounted: true,
                sql_ref,
                asset_schema: None,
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
                pill: "资产",
                sql_ref: asset_sql_ref(table),
                asset_schema: None,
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

/// 源行展开时要去的连接（**纯函数**：面板据此分派「去哪列举表」）。
///
/// 可展开的源行只有三类：联邦源（`session:{owner}:{alias}`）、数据库文件（`fileview:{alias}`）、
/// 源库连接（`conn:{conn_id}`）；其它 key 一律 `None`——表 / 文件 / 资产行没有下一层。
///
/// 本地加速**没有**自己的源行：它是执行通道（登记成 `Accel` 时那条连接走加速），
/// 不占源段，所以也不需要 `accel:` 这种 key。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceRef {
    /// 联邦会话里的源（owner = 会话主人，alias = 挂载别名）
    Federated { owner: String, alias: String },
    /// ATTACH 进进程单例的数据库文件（alias = 挂载别名）
    FileView { alias: String },
    /// **还没进 DuckDB** 的源库连接：展开要逐层 introspect（catalog → schema → 表）
    Connection { conn_id: String },
}

/// 从行 key 解出 [`SourceRef`]（owner 里可能带冒号——文档名，按**最后一个**冒号切）。
pub fn source_ref(key: &str) -> Option<SourceRef> {
    if let Some(conn_id) = key.strip_prefix("conn:") {
        return (!conn_id.is_empty()).then(|| SourceRef::Connection {
            conn_id: conn_id.to_string(),
        });
    }
    if let Some(alias) = key.strip_prefix("fileview:") {
        // ATTACH 进单例的数据库文件：表清单走同一份列举实现
        return (!alias.is_empty()).then(|| SourceRef::FileView {
            alias: alias.to_string(),
        });
    }
    let rest = key.strip_prefix("session:")?;
    let (owner, alias) = rest.rsplit_once(':')?;
    (!owner.is_empty() && !alias.is_empty()).then(|| SourceRef::Federated {
        owner: owner.to_string(),
        alias: alias.to_string(),
    })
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
/// 纯函数（只读 [`Collected`]）：命中的产物来自 `information_schema`，没有远端往返，
/// 所以不进面板的后台列举，与 `analytics` 节点同一做法。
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
                    pill: if view { "视图" } else { "物化表" },
                    mounted: true,
                    // 叶子才是能写进 SQL 的对象：`"src_x"."t"`
                    sql_ref: Some(format!(
                        "{}.{}",
                        engine::duckdb::file_source::quote_ident(&object.schema),
                        engine::duckdb::file_source::quote_ident(&object.name)
                    )),
                    asset_schema: None,
                }
            })
            .collect();
        // 名字稳定排序：`information_schema` 的 ORDER BY 已经排过，这里只防调用方换来源
        leaves.sort_by(|left, right| left.name.cmp(&right.name));
        out.insert(file_source_key(&row.schema_name), leaves);
    }
    out
}

/// 源库表（连接里的表）的身份：`srctable:{conn}|{catalog}|{schema}|{table}`。
///
/// 为什么分隔符用 `|` 不用 `:`：`key.split_once(':')` 只有一处（前缀）、余下四段里
/// catalog / schema / table 都可能含冒号，用 `|` 让「段数」与「段内容」互不干扰。
pub fn source_table_key(conn: &str, catalog: &str, schema: &str, table: &str) -> String {
    format!("srctable:{conn}|{catalog}|{schema}|{table}")
}

/// 反解 [`source_table_key`]：`None` = 不是源库表身份（或缺段）。
pub fn source_table_parts(key: &str) -> Option<(&str, &str, &str, &str)> {
    let rest = key.strip_prefix("srctable:")?;
    let mut parts = rest.split('|');
    let conn = parts.next()?;
    let catalog = parts.next()?;
    let schema = parts.next()?;
    let table = parts.next()?;
    // 多出来的 `|` = 段数不对（表名里带 `|` 会走到这里）：宁可不认，也不猜
    if parts.next().is_some() || conn.is_empty() || table.is_empty() {
        return None;
    }
    Some((conn, catalog, schema, table))
}

/// 源库表叶子行（展开某个连接后按表清单逐条造）：`note` 写所在 catalog / schema。
pub fn source_table_object(conn: &str, catalog: &str, schema: &str, table: &str) -> Object {
    let scope = [catalog, schema]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(".");
    Object {
        key: source_table_key(conn, catalog, schema, table),
        name: table.to_string(),
        note: if scope.is_empty() {
            "源库表".to_string()
        } else {
            scope
        },
        group: Group::Source,
        pill: "库表",
        mounted: true,
        // 源库表要在这条连接上查（`SELECT … FROM <catalog>.<schema>.<表>`），
        // 引用名必须带连接上下文，不是这里能给的一句话
        sql_ref: None,
        asset_schema: None,
    }
}

/// 联邦 / 文件库挂载源的回执叶子（[`engine::duckdb::accel::MountedTable`]）翻成面板行。
///
/// 与连接行回执（[`source_table_object`]）同属源段叶子，但这两类源行本身就是
/// catalog（行名 = 别名），没有 `conn` 段：身份键沿用挂载源前缀，叶子身份里带
/// 源别名 + schema + 表，`source_ref` 由父行持有、不写进叶子。
///
/// `qualified` 是引擎按源种类给好的可直接粘进 SQL 的限定名（三段 / 两段），
/// 右键「复制限定名」直接用它；这里不另拼引用名。
pub fn mounted_table_object(
    parent_key: &str,
    table: &engine::duckdb::accel::MountedTable,
) -> Object {
    let schema = if table.schema.is_empty() {
        "main".to_string()
    } else {
        table.schema.clone()
    };
    let scope = [schema.as_str(), table.name.as_str()]
        .join(".");
    Object {
        key: format!("{parent_key}|{schema}|{}", table.name),
        name: table.name.clone(),
        note: scope,
        group: Group::Source,
        pill: if table.is_view { "视图" } else { "库表" },
        mounted: true,
        // 联邦 / 文件库的表在各自专用连接上，进程单例取样够不着，不给引用名
        sql_ref: None,
        asset_schema: None,
    }
}

/// 文件型资产能不能当文件参与分析（铁律 D 组第 14 条）。
///
/// 判据与归档侧的 `structured` **同源**：`engine::duckdb::file_reader_function`
/// （csv / parquet / excel / json 认得；sql / py / md 认不得）。有副本时按副本扩展名判；
/// 引用型资产拿不到本体路径（`payload_rel_path = None`），这里**不猜**——保留并标
/// 「按需」，让"读源位置"这条语义仍然可用，宁可多一行也不静默吞掉用户的东西。
pub fn file_asset_is_analytic(asset: &AssetRow) -> bool {
    match asset.payload_rel_path.as_deref() {
        Some(rel) => engine::duckdb::file_reader_function(rel).is_some(),
        None => true,
    }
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

/// 连接行 key（`conn:{id}`）反查本体文件路径：文件库 ATTACH 分支算别名用。
/// 非文件驱动（网络库）返回 `None`。
pub fn conn_file_path(collected: &Collected, key: &str) -> Option<String> {
    let conn_id = key.strip_prefix("conn:")?;
    collected
        .connections
        .iter()
        .find(|conn| conn.id == conn_id)
        .and_then(file_source_path)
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
pub fn asset_sql_ref(analytics_table: &str) -> Option<String> {
    match analytics_resource::table_asset::analytics_table_ref_sha256(analytics_table) {
        Some(sha256) => analytics_resource::table_asset::parquet::system_table_cas()
            .ok()?
            .read_expr(sha256)
            .ok(),
        None => Some(sql_ident(&format!("rds_archive.{analytics_table}"))),
    }
}

/// 表资产的登记值是不是 parquet 快照（`cas:<sha256>`）。
pub fn is_parquet_ref(analytics_table: &str) -> bool {
    analytics_resource::table_asset::analytics_table_ref_sha256(analytics_table).is_some()
}

/// 表资产的 parquet 快照是否还在本机 CAS 里（不在 = 资产不可读）。
///
/// 物理表形态不走这里：它与表清单同源，判据在调用方（`analysis_tables`）。
pub fn asset_blob_present(analytics_table: &str) -> bool {
    match analytics_resource::table_asset::analytics_table_ref_sha256(analytics_table) {
        Some(sha256) => analytics_resource::table_asset::parquet::system_table_cas()
            .map(|cas| cas.has(sha256))
            .unwrap_or(false),
        None => false,
    }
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
                if !engine::duckdb::instance::AnalysisInstance::is_analysis_session(&info, &session) {
                    continue;
                }
                let primary = session.primary_alias();
                for mounted in session.mounted_sources() {
                    let alias = mounted.alias().to_string();
                    let (note, failed) = match &mounted.state {
                        engine::duckdb::federation::registry::MountState::Ready { tables, note } => {
                            let role = if primary.as_deref() == Some(alias.as_str()) {
                                "主源"
                            } else {
                                "已挂载"
                            };
                            // 降级说明（客户端库参数回退）必须露出来：参数悄悄不生效
                            // 比直接挂不上更难查
                            match note {
                                Some(extra) => (
                                    format!("{} 张表 · {} · {}", tables, role, extra),
                                    None,
                                ),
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
        mount_failures,
    }
}

#[cfg(test)]
mod tests {
    // 刻意不用 `use super::*`：会把 gpui 的 `test` 属性宏带进作用域。
    use super::{
        analytics_children, file_source_children,
        file_source_schema, objects, AnalysisTableRow, AssetRow, Collected, ConnRow, Group,
        Object, SessionSource,
    };
    use super::{asset_blob_present, asset_sql_ref, is_parquet_ref};
    use engine::persistence::analysis_sources::{AnalysisSourceKind, AnalysisSourceRow};

    /// 分析库表清单项（测试构造用；产品侧由 `list_analysis_objects` 产出）。
    fn at(schema: &str, name: &str) -> AnalysisTableRow {
        AnalysisTableRow {
            schema: schema.to_string(),
            name: name.to_string(),
        }
    }

    /// 表资产的引用名按**登记形态**分派：物理表带 `rds_archive` schema；
    /// parquet 快照（`cas:<sha>`）缺 blob 时不给引用名——面板据此把行标成失效，
    /// 而不是给一个跑起来必报错的 `"rds_archive"."cas:…"`。
    #[test]
    fn asset_reference_follows_registration_form() {
        assert_eq!(
            asset_sql_ref("arc_1").as_deref(),
            Some("\"rds_archive\".\"arc_1\"")
        );
        assert!(!is_parquet_ref("arc_1"));
        assert!(!asset_blob_present("arc_1"), "物理表形态不走 CAS 判定");

        let missing = format!("cas:{}", "f".repeat(64));
        assert!(is_parquet_ref(&missing));
        assert!(!asset_blob_present(&missing), "这个 sha 本机不存在");
        assert_eq!(
            asset_sql_ref(&missing),
            None,
            "缺 blob 不许给一个会报错的引用名"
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
        assert_eq!(row.pill_text(), "文件源");
        assert!(row.note.contains("2 表"), "{}", row.note);
        assert!(row.mounted, "登记行的产物在，即为已挂载");

        let kids = file_source_children(&collected);
        let leaves = kids.get("filesrc:src_sales").expect("src_sales 的产物");
        assert_eq!(leaves.len(), 2);
        let view = leaves
            .iter()
            .find(|leaf| leaf.name == "orders_2026")
            .expect("视图行");
        assert_eq!(view.pill_text(), "视图");
        assert!(view.note.contains("实时"), "{}", view.note);
        assert_eq!(view.sql_ref.as_deref(), Some("\"src_sales\".\"orders_2026\""));
        let table = leaves
            .iter()
            .find(|leaf| leaf.name == "customers")
            .expect("物化表行");
        assert_eq!(table.pill_text(), "物化表");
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
        // 清点失败也不许说成"源没了"：原因原样带出来
        let mut broken = sample();
        broken.file_source_error = Some("另一个程序正在使用此文件".to_string());
        let rows = objects(&broken);
        let row = rows
            .iter()
            .find(|row| row.key == "filesrc:src_sales")
            .expect("文件源行");
        // 清点失败 ≠ 源没了：错误原话原样落副标题；产物仍在则挂载事实照旧
        assert!(row.note.contains("另一个程序正在使用此文件"), "{}", row.note);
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

    fn registered_row(id: &str, name: &str, conn: Option<&str>, alias: &str) -> AnalysisSourceRow {        AnalysisSourceRow {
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
            // 一个文件源：登记行 + 分析库里真建出来的两件产物（一视图一物化）
            file_sources: vec![engine::persistence::analysis_file_sources::FileSourceRow {
                id: "fsrc_demo".into(),
                display_name: "销售文件".into(),
                schema_name: "src_sales".into(),
                roots: vec!["D:/数据/销售".into()],
                options_json: "{}".into(),
                sql_text: String::new(),
                table_count: 2,
                created_at: String::new(),
                updated_at: String::new(),
            }],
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
            catalog_objects: std::collections::BTreeMap::from([(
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
                        schema: engine::duckdb::temp_table::temp_schema::SHARED_TEMP_SCHEMA.into(),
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
                        schema: engine::duckdb::temp_table::temp_schema::SHARED_TEMP_SCHEMA.into(),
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
            mount_failures: Vec::new(),
        }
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

    /// `res_` 表换可读名；落库 / 自建 / 资产同为 `analytics` 节点下的表，随底座归源层，靠小标区分身份。
    #[test]
    fn analytics_children_follow_the_base_source_group_and_carry_tags() {
        // 2026-12-18：分析库的表不再进平铺清单（第 8 条），它们在 `analytics` 节点下；
        // 归层口径：底座 catalog 的内容随源段，平铺表段只剩 `memory.rds_tmp` 临时表。
        let rows = analytics_children(&sample());
        let persistent = rows
            .iter()
            .map(|(_, row)| row)
            .find(|o| o.key.starts_with("persistent:"))
            .unwrap();
        assert_eq!(persistent.name, "订单明细 · 2026-11-15 10:30:00");
        // 身份仍是原名：面板上改了显示，删除 / 分析仍按原名定位
        assert_eq!(persistent.key, "persistent:res_订单明细_20261115103000");

        // 落库 / 自建同为底座 catalog 的内容，归源段，小标负责说清是哪一类
        assert_eq!(persistent.group, Group::Source);
        let own = rows
            .iter()
            .map(|(_, row)| row)
            .find(|o| o.key.starts_with("project:"))
            .unwrap();
        assert_eq!(own.group, Group::Source);
        assert_eq!(own.name, "数据修复");
        assert_eq!(own.pill, "未登记");
        assert_eq!(persistent.pill, "未登记");
        // 表段只剩临时表：结果集 / 载入，分析库的表一张都不在平铺清单里
        let flat = objects(&sample());
        assert!(
            !flat
                .iter()
                .any(|o| o.key.starts_with("project:") || o.key.starts_with("persistent:")),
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
        assert_eq!(hits[0].pill, "资产", "归属由 M6 登记说了算：{hits:?}");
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
        assert_eq!(asset.pill_text(), "资产", "身份小标");
        assert!(asset.note.contains("只读"), "只读写在副标题：{}", asset.note);
        // 表段只剩会话级临时表：分析库的表一张都不在平铺清单里
        let flat = objects(&c);
        assert!(
            flat.iter()
                .filter(|o| o.group == Group::Table)
                .all(|o| o.key.starts_with("result:") || o.key.starts_with("load:")),
            "表段只该有结果集 / 载入：{flat:?}"
        );
    }

    /// 资产身份用 `resource_id`，不用名字。
    ///
    /// 名字可改、可重名：拿名字当 key 时两份同名资产会合成一个身份（选中一份等于
    /// 两份都选中），取样还可能读到另一份的本体；改名则让「已选」凭空消失。
    #[test]
    fn asset_identity_is_the_resource_id_not_the_name() {
        let mut c = sample();
        c.assets = vec![
            AssetRow {
                name: "月度经营".into(),
                version: 2,
                detail: String::new(),
                payload_rel_path: Some("assets/a.parquet".into()),
                resource_id: "arp_a".into(),
                analytics_table: None,
            },
            AssetRow {
                name: "月度经营".into(),
                version: 5,
                detail: String::new(),
                payload_rel_path: Some("assets/b.parquet".into()),
                resource_id: "arp_b".into(),
                analytics_table: None,
            },
        ];
        let rows = objects(&c);
        let assets: Vec<&Object> = rows.iter().filter(|o| o.pill == "资产").collect();
        assert_eq!(assets.len(), 2, "同名两份资产必须各占一行：{assets:?}");
        assert_eq!(assets[0].key, "asset:arp_a");
        assert_eq!(assets[1].key, "asset:arp_b");
        assert_ne!(assets[0].key, assets[1].key);
    }

    /// 资产行必须标出「最新版本」且只读，并且不给版本选择（模型层没有这个字段）。
    /// 表型 / 文件型资产都进面板（2026-11-18 口径），按本体形态分派段。
    #[test]
    fn asset_rows_carry_latest_version_and_are_read_only() {
        let mut c = sample();
        // 表型资产（本体是项目分析库里的表）
        c.assets.push(AssetRow {
            name: "客户画像".into(),
            version: 2,
            detail: String::new(),
            payload_rel_path: None,
            resource_id: "arp_2".into(),
            analytics_table: Some("arp_客户画像_v2".into()),
        });
        let rows = objects(&c);
        let asset = rows.iter().find(|o| o.key == "asset:arp_demo").unwrap();
        // 文件型（本体在 resources/）→ 文件段
        assert_eq!(asset.group, Group::File, "文件型资产按本体进文件段");
        // 表型（本体在项目分析库的物理表）→ 不再进平铺清单，在 `analytics` 节点下（第 8 条）
        assert!(
            rows.iter().all(|o| o.key != "asset:arp_2"),
            "表型资产不该出现在平铺清单里"
        );
        let table_asset = analytics_children(&c)
            .into_iter()
            .map(|(_, row)| row)
            .find(|o| o.key == "asset:arp_2")
            .unwrap();
        assert_eq!(table_asset.group, Group::Source, "表型资产随底座 catalog 归源层");
        assert!(asset.note.contains("只读"));
        // 有副本（`payload_rel_path` 有值）= 快照；表型没有文件模式这一说
        assert!(
            asset.note.contains("快照"),
            "有副本的文件资产标快照：{}",
            asset.note
        );
        assert!(
            !table_asset.note.contains("快照") && !table_asset.note.contains("按需"),
            "表型资产不该带文件模式：{}",
            table_asset.note
        );
        // 文件型资产在本机 CAS 有副本，挂载事实为真
        assert!(asset.mounted);
    }

    /// 铁律 D 组第 14 条：非结构化文件不是数据，不进文件段；引用型不猜、标「按需」。
    #[test]
    fn non_structured_files_stay_out_of_the_files_group() {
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
        let rows = objects(&c);
        assert!(
            rows.iter().all(|o| o.key != "asset:arp_sql"),
            "sql 资产不该出现在文件段"
        );
        let reference = rows.iter().find(|o| o.key == "asset:arp_ref").unwrap();
        assert!(
            reference.note.contains("按需"),
            "引用型要标按需：{}",
            reference.note
        );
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

    /// 小标（铁律 G 第 30 条）：源段叶子写 `库表`，表段表型资产写 `资产 vN`，
    /// 其余沿用业务身份。这些区分是**同表两段出现、同段多种身份**时唯一不靠猜的依据。
    #[test]
    fn pills_distinguish_a_table_that_appears_in_both_groups() {
        // 源段的叶子：数据还在源库，选它 = 从源库取样
        let leaf = super::source_table_object("C_mysql_9", "orders_db", "public", "orders");
        assert_eq!(leaf.pill_text(), "库表");
        // 源段的一级行是连接，不是表：保持「源连接」身份
        let conn = Object {
            key: "conn:C_mysql_9".into(),
            pill: "源连接",
            ..leaf.clone()
        };
        assert_eq!(conn.pill_text(), "源连接");
        // 表段：同样叫 orders 的那条读的是资产的最新版本
        let asset = Object {
            key: "asset:arp_1".into(),
            name: "orders".into(),
            group: Group::Table,
            pill: "资产",
            ..leaf.clone()
        };
        assert_eq!(asset.pill_text(), "资产");
        // 文件段沿用业务身份
        let file_asset = Object {
            group: Group::File,
            ..asset.clone()
        };
        assert_eq!(file_asset.pill_text(), "资产");
    }

    /// 行上的 `sql_ref` 只在「分析实例里裸名可见」的对象上给值：
    /// 结果集 / 项目库表 / 全局库表 / 表型资产 / `f_*` 视图有；源库表、联邦源、加速源、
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
        // 文件型资产没有 SQL 引用（本体是 `resources/` 下的副本）
        assert_eq!(by("asset:arp_demo").sql_ref, None, "asset:arp_demo");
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
        assert_eq!(by("reg:mysql_src").sql_ref, None, "源行只给别名：叶子才拼 <别名>.<schema>.<表>");
        assert!(by("result:tmp_q_结果_3")
            .sql_ref
            .as_deref()
            .is_some_and(|s| s.starts_with('"')));
    }

    /// 临时结果集是会话级对象：落在表段，挂载事实为真。
    #[test]
    fn session_objects_are_session_lived_and_rows_carry_mounted_fact() {
        let rows = objects(&sample());
        let result = rows.iter().find(|o| o.key.starts_with("result:")).unwrap();
        assert_eq!(result.group, Group::Table, "临时表落在表段，不单独成段");
        assert_eq!(result.pill_text(), "结果集");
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
        assert_eq!(row.pill, "", "三态靠图标表达，不再用文字小标");
        assert_eq!(row.note, "库存库", "副标题是显示名");

        // 失败原话落在节点上 → 图标第三态（红）
        let node = super::assemble_node(row, &c);
        assert_eq!(node.error.as_deref(), Some("扩展未安装"));
        assert!(node.children.is_empty(), "未挂载不给展开");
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
        assert!(keys.contains(&"asset:arp_orders"));
        assert!(keys.contains(&"result:orders"));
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
                .find(|row| row.key == format!("result:{name}") || row.key == format!("load:{name}"))
                .cloned()
                .expect("表段行")
        };

        let loaded = by("tmp_q_在");
        assert!(loaded.mounted, "表在 `memory.rds_tmp` 里就是亮的");
        assert_eq!(loaded.pill_text(), "结果集");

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
        assert_eq!(failed.pill_text(), "载入");
    }

    /// 「载入内存」的表进表段：小标「载入」、会话级、**不给升级为资产**（铁律第 11/35 条）。
    #[test]
    fn loaded_tables_are_session_rows_without_upgrade() {
        let c = sample();
        let rows = objects(&c);
        let loaded = rows
            .iter()
            .find(|row| row.key.starts_with("load:"))
            .expect("载入表要进表段");
        assert_eq!(loaded.pill_text(), "载入");
        assert_eq!(loaded.group, Group::Table);
        assert!(loaded.sql_ref.is_some(), "进程单例里的表裸名可见");
    }

    /// 表型资产的 parquet 快照引用：`cas:<sha>` 给出 `read_parquet('<本机路径>')`；
    /// blob 在本机时可引用，blob 被移走（跨机器打开）时判为本机失效。
    #[test]
    fn table_assets_reference_parquet_cas_blob() {
        let cas = analytics_resource::table_asset::parquet::system_table_cas().expect("CAS");
        let sha = "ab".repeat(32);
        let blob = cas.blob_path(&sha).expect("blob 路径");
        std::fs::create_dir_all(blob.parent().expect("父目录")).expect("建 CAS 目录");
        std::fs::write(&blob, b"PAR1").expect("写占位 blob");

        let table = format!("cas:{sha}");
        assert!(super::is_parquet_ref(&table));
        assert!(super::asset_blob_present(&table));
        let expr = super::asset_sql_ref(&table).expect("blob 在本机应给引用名");
        assert!(expr.contains("read_parquet("), "{expr}");
        assert!(expr.contains(&sha), "引用里要带 sha：{expr}");

        // blob 被移走（跨机器打开）：本机判失效
        std::fs::remove_file(&blob).expect("删占位 blob");
        assert!(!super::asset_blob_present(&table));
    }

    /// 已加载文件按形态分派：库文件（ATTACH 成 catalog）进「已挂载的源」段、
    /// 可展开（source_ref 认它）；数据文件（`f_sales` 这类 `f_*` 视图）v2-5 起不再出行。
    #[test]
    fn only_database_files_get_a_row() {
        let rows = objects(&sample());
        let db_file = rows
            .iter()
            .find(|o| o.key == "fileview:f_warehouse")
            .expect("库文件要有行");
        assert_eq!(db_file.group, Group::Source, "ATTACH 的库是源");
        assert_eq!(db_file.pill, "已挂载", "加源随手挂的库文件：已挂载");
        assert!(
            super::source_ref(&db_file.key).is_some(),
            "库文件行可展开列表"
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
        assert_eq!(row.pill, "");
    }

    /// 源行 key → 展开目标：联邦源按最后一个冒号切（owner 可能带冒号）；
    /// 其它行没有下一层，`accel:` 已经不是源行的 key 了。
    #[test]
    fn source_ref_parses_source_kinds_and_rejects_flat_rows() {
        assert_eq!(
            super::source_ref("session:编辑器 · a.sql:mysql_src"),
            Some(super::SourceRef::Federated {
                owner: "编辑器 · a.sql".into(),
                alias: "mysql_src".into(),
            })
        );
        assert!(
            !objects(&sample())
                .iter()
                .any(|o| o.key.starts_with("accel:")),
            "加速档不占源段：不许再出 `accel:` 行"
        );
        assert_eq!(
            super::source_ref("accel:C_mysql_9"),
            None,
            "加速档没有自己的源行，`accel:` 前缀不再被认"
        );
        assert_eq!(
            super::source_ref("fileview:f_warehouse"),
            Some(super::SourceRef::FileView {
                alias: "f_warehouse".into()
            })
        );
        assert_eq!(
            super::source_ref("conn:C_mysql_9"),
            Some(super::SourceRef::Connection {
                conn_id: "C_mysql_9".into()
            }),
            "源库连接必须可展开（这一层是懒加载表的入口）"
        );
        assert_eq!(super::source_ref("conn:"), None, "空 id 不是连接");
        assert_eq!(super::source_ref("project:orders"), None);
        assert_eq!(super::source_ref("result:tmp_q_1"), None);
        assert_eq!(super::source_ref("accel:"), None, "空 id 不是源");
    }

    /// 源层：登记行零 I/O 进清单，**已挂载**时把实例里的 `schema → 表` 内联；
    /// 叶子身份用 `|` 分段，反解必须还原（叶子的取样 / 选用全靠这一对函数）。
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

        // 已挂载行：子树取自实例（一个 schema 一个容器，叶子带可直接抄的限定名）
        let node = super::assemble_node(row.clone(), &c);
        assert!(node.error.is_none());
        assert_eq!(node.children.len(), 1, "sample 里只有一个 schema");
        assert_eq!(node.children[0].name, "shop");
        assert_eq!(node.children[0].children.len(), 2);
        let leaf = node.children[0]
            .children
            .iter()
            .find(|n| n.name == "customers")
            .expect("customers 叶子");
        assert_eq!(
            leaf.object.as_ref().and_then(|o| o.sql_ref.as_deref()),
            Some("\"mysql_src\".\"shop\".\"customers\"")
        );
        assert_eq!(super::reg_alias(&leaf.key), None, "叶子不是源行");

        // 叶子：`note` 写所在 catalog / schema，身份能反解回四段
        let leaf = super::source_table_object("C_mysql_9", "shop", "sales", "orders");
        assert_eq!(leaf.group, Group::Source);
        assert_eq!(leaf.pill, "库表");
        assert_eq!(leaf.name, "orders");
        assert_eq!(leaf.note, "shop.sales");
        assert_eq!(
            super::source_table_parts(&leaf.key),
            Some(("C_mysql_9", "shop", "sales", "orders"))
        );
        // 段里带冒号也不影响反解（分隔符是 `|` 的理由）
        let odd = super::source_table_object("C_1", "db:main", "", "v:tmp");
        assert_eq!(
            super::source_table_parts(&odd.key),
            Some(("C_1", "db:main", "", "v:tmp")),
            "带冒号的表名必须能还原：{}",
            odd.key
        );
        // 缺段 / 段数不对一律不认（宁可跳过，也不猜一个别的表）
        assert_eq!(super::source_table_parts("srctable:C_1|shop"), None);
        assert_eq!(super::source_table_parts("srctable:C_1|a|b|c|d"), None);
        assert_eq!(super::source_table_parts("project:orders"), None);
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
        c.analysis_tables.retain(|row| row.name != "arp_客户画像_v2");
        let stale = analytics_asset(&c);
        assert!(!stale.mounted, "本体表不在了 = 未挂载");

        // 没开项目时分析库清单必然为空、不是权威全集：不能拿它判「表不在」
        c.project_open = false;
        let asset = analytics_asset(&c);
        assert!(asset.mounted, "没项目就无从判断，不该误标未挂载");
    }

    /// `tree()` 装配：固定四段标题（源 / 表 / 文件 / 云）；本地子树内联进 children，远端源待加载；
    /// 资产叶子按归属挂内置文件源节点下。
    #[test]
    fn tree_assembles_sections_and_nested_children() {
        // 本体行来自进程全局底座清单（宿主开项目时 `set_bases`）；测试内注入一条保证确定性。
        engine::duckdb::federation::session::set_bases(vec![
            engine::duckdb::federation::session::BaseMount {
                alias: super::analytics_key().trim_start_matches("base:").to_string(),
                path: "D:/data/project.duckdb".into(),
            },
        ]);
        let collected = sample();
        let sections = super::tree(&collected);

        // 四段齐全，顺序 = Group::ALL
        assert_eq!(sections.len(), 4);
        let kinds: Vec<Group> = sections.iter().map(|n| n.group).collect();
        assert_eq!(kinds, Group::ALL.to_vec());
        assert!(sections.iter().all(|n| n.kind == super::NodeKind::Section));

        // 源段：analytics 本体内联 schema→表；连接 / 联邦 / 文件库远端源待加载。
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
        // 待加载的远端源：loaded = false、children 空。
        let remote = source
            .children
            .iter()
            .find(|n| n.source_ref.is_some())
            .expect("至少一条远端源");
        assert!(!remote.loaded, "远端清单尚未列举");
        assert!(remote.children.is_empty());

        // 文件段：内置 project / global 源节点在，文件型资产挂 project 下。
        let file = &sections[2];
        let project = file
            .children
            .iter()
            .find(|n| n.key == super::file_source_key(super::PROJECT_SCHEMA))
            .expect("内置 project 源节点要在文件段");
        assert!(project
            .children
            .iter()
            .any(|n| n.object.as_ref().is_some_and(|o| o.asset_schema == Some(super::PROJECT_SCHEMA))));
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
        let shop = node
            .children
            .iter()
            .find(|child| child.name == "shop")
            .expect("schema 容器");
        let orders = shop
            .children
            .iter()
            .find(|child| child.name == "orders")
            .expect("表叶 orders");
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
            node.children[0].object.as_ref().map(|o| o.note.as_str()),
            Some("DECIMAL(18,2)"),
            "列行的副标题是类型"
        );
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
        let customers = node
            .children
            .iter()
            .find(|child| child.name == "shop")
            .and_then(|shop| shop.children.iter().find(|child| child.name == "customers"))
            .expect("表叶 customers");
        assert!(
            customers.children.is_empty(),
            "元数据里没有列就是没有列，不编造"
        );
        assert!(!customers.has_children(), "无列的叶子不可展开");
    }

    /// 回执回插：联邦 / 文件库 `MountedTable` 翻成叶子后按 schema 分桶挂回源行。
    #[test]
    fn mounted_tables_convert_to_objects_and_attach_by_schema() {
        use engine::duckdb::accel::MountedTable;
        let mounted = [
            MountedTable {
                schema: "main".into(),
                name: "orders".into(),
                is_view: false,
                qualified: "\"orders\"".into(),
            },
            MountedTable {
                schema: "main".into(),
                name: "users".into(),
                is_view: true,
                qualified: "\"users\"".into(),
            },
            MountedTable {
                schema: "sales".into(),
                name: "deals".into(),
                is_view: false,
                qualified: "\"sales\".\"deals\"".into(),
            },
        ];
        let parent_key = "fileview:f_warehouse";
        let leaves: Vec<Object> = mounted
            .iter()
            .map(|table| super::mounted_table_object(parent_key, table))
            .collect();
        assert_eq!(leaves.len(), 3);
        assert_eq!(super::leaf_schema(&leaves[0]), "main");
        assert_eq!(super::leaf_schema(&leaves[2]), "sales");

        let mut node = super::Node::remote(
            leaves[0].clone(),
            super::NodeKind::Source,
            super::SourceRef::FileView { alias: "f_warehouse".into() },
        );
        super::attach_remote_leaves(&mut node, leaves, None, None);
        assert!(node.loaded, "回执成功并标记已加载");
        let schemas: Vec<&str> = node.children.iter().map(|n| n.name.as_str()).collect();
        assert_eq!(schemas, vec!["main", "sales"], "{schemas:?}");
        let main = &node.children[0];
        let leaf_names: Vec<&str> = main.children.iter().map(|n| n.name.as_str()).collect();
        assert_eq!(leaf_names, vec!["orders", "users"]);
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
