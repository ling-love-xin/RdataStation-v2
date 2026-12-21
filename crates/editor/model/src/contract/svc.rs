// 责任: 外部能力端口（连接 / 元数据 / 文件 / 环境 / 内核 / 历史 / 项目）与它们的 DTO。
//
// 口径（为什么这七个合成一组）：
// - 它们的共同点是**都是"问宿主现在什么情况"**，不产出结果、不做代码语义；
// - 实现点只有一个（`services` 或 `app` 装配层），model 只吃 trait 对象；
// - **渲染路径只读**：`list` / `root` / `read_only` 这类必须返回内存快照（vec 里现算的也必须是纯计算），
//   会落盘或连库的方法（`ensure_connected` / `read` / `write` / `restart`）只允许在事件路径调用。
// - 路径一律用 `String`：跨平台分隔符由实现方归一（model 不做路径解析，也不碰 `Path`）。

use crate::contract::ContractError;
use crate::doc::{Encoding, FileFormat};
use crate::history::{HistoryItem, HistoryQuery};
use crate::ids::{KernelRef, LangId};
use crate::meta::types::{ConnIdentity, DocMeta, LocalDocState};
use crate::session::ExecTarget;

/// 一条连接（渲染路径可读的快照）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectionInfo {
    pub id: String,
    pub name: String,
    pub driver: String,
    pub connected: bool,
}

/// 连接端口
///
/// **不带 `Send + Sync`（M1 冻结面追认偏离第 7 条）**：七个端口都是 UI 线程对象
/// （`services` 侧本来就以 `Rc<dyn EnvPort>` 持有；宿主侧是 `workbench::panels::Shared`，
/// 全是 `Rc`/`RefCell`）。原先给 `ConnectionPort` 加 `Send + Sync` 是因为
/// `sql::executor::ConnectionExecutor` 把它带进了异步后端；该门控已上移到提交侧
/// （`app::editor_adapter::run_all`），异步后端不再持端口，故一并去掉。
pub trait ConnectionPort {
    /// 当前作用域可见的连接（全局 + 项目）
    fn list(&self) -> Vec<ConnectionInfo>;

    fn is_connected(&self, id: &str) -> bool;

    /// 建立运行时连接（事件路径；连接串组装在宿主侧，模型不碰密码）
    fn ensure_connected(&self, id: &str) -> Result<(), ContractError>;

    /// 方言名（`postgres` / `mysql` / `duckdb` …）；未知连接返回 `None`
    fn dialect(&self, id: &str) -> Option<String>;

    /// 连接身份（指纹解析用）：**事件路径**，打开文档时算一次，不进渲染循环。
    ///
    /// 默认实现返回 `None`：端口实现没接时，绑定解析退化为"只认 id"，不会把文件绑到错误库。
    /// 实现方要给出方言与端点摘要（不返回明文 host / 密码）。
    fn identity(&self, _id: &str) -> Option<ConnIdentity> {
        None
    }

    /// 这个**会话**现在在不在事务里（工具栏「事务」开关态与状态栏 TX 段的输入）。
    ///
    /// `session` 是**会话键**（编辑器 = 文档 id，K11c 起事务按会话记账）：一个编辑器一个
    /// 事务域，同库的另一个 tab 有自己的事务状态，不能拿连接 id 互相串。
    ///
    /// **渲染路径可读**：实现必须是内存快照（一次 `HashSet` 查询），不得 `block_on` /
    /// 连库——状态栏每帧都可能问它（与 `is_connected` 同一条约束）。
    /// 默认 `false`：端口没接事务时不假装有事务。
    fn in_transaction(&self, _session: &str) -> bool {
        false
    }

    /// 开事务（`BEGIN`）：**事件路径**，点击「事务」按钮时才调。
    ///
    /// `session` 是会话键、`conn` 是绑定连接 id：引擎要拿这两样去取**会话独占**的那条
    /// 物理连接（`ensure_session_connection`），事务开在那里、记在会话名下。
    ///
    /// 默认拒绝：端口实现没接事务时，按钮点了只会得到一条明确的失败，不静默留下假事务。
    fn begin_transaction(&self, _session: &str, _conn: &str) -> Result<(), ContractError> {
        Err(ContractError::new("这个连接端口不支持事务"))
    }

    /// 提交事务（`COMMIT`）：与 [`Self::begin_transaction`] 同一条约束（事件路径）。
    fn commit_transaction(&self, _session: &str, _conn: &str) -> Result<(), ContractError> {
        Err(ContractError::new("这个连接端口不支持事务"))
    }

    /// 这条连接现有的 schema 名（工具栏 schema 下拉的候选）。
    ///
    /// **渲染路径可读**：实现必须是内存 / 本地缓存快照（导航侧已有 L2 索引），不得连库——
    /// 下拉每帧都可能问它。默认空表：端口没接时下拉只有当前那一项（退化成纯显示），
    /// 不假装"这条连接没有 schema"。
    fn schemas(&self, _id: &str, _database: Option<&str>) -> Vec<String> {
        Vec::new()
    }
}

/// 一张表（`schema` 缺省表示"默认 schema 里的表"）
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TableInfo {
    pub schema: Option<String>,
    pub name: String,
}

impl TableInfo {
    pub fn new(schema: Option<String>, name: impl Into<String>) -> Self {
        Self {
            schema,
            name: name.into(),
        }
    }

    /// 展示名：有 schema 就 `schema.name`
    pub fn qualified(&self) -> String {
        match &self.schema {
            Some(schema) if !schema.is_empty() => format!("{schema}.{}", self.name),
            _ => self.name.clone(),
        }
    }
}

/// 一列（补全、列注释、结果集列头都用这一份）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColumnInfo {
    pub name: String,
    pub type_name: String,
    pub nullable: bool,
    pub primary_key: bool,
}

/// 元数据端口（补全与列注释的数据源）
pub trait MetadataPort {
    /// 某个连接下的表清单（`schema = None` = 默认 schema）
    fn tables(&self, conn_id: &str, schema: Option<&str>) -> Vec<TableInfo>;

    /// 一张表的列（未加载过返回空 vec，**不阻塞**：加载是宿主后台的事）
    fn columns(&self, conn_id: &str, table: &TableInfo) -> Vec<ColumnInfo>;
}

/// 一次读盘的结果：解码后的正文，以及识别到的磁盘格式
///
/// 格式必须随正文一起回来 —— 编码与换行是"文件属性"，只在读盘这一刻能确定；
/// 事后靠猜（比如看有没有 `\r\n`）会把 GBK 与 UTF-8 的差别抹掉。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedText {
    pub text: String,
    pub format: FileFormat,
}

/// 文件端口（打开 / 保存 / 另存 / 只读判定）
///
/// 读写都带格式：`read` 返回识别到的编码与换行，`write` 按调用方给的格式落盘。
/// 实现方负责两件事：`read` 的解码与格式识别、`write` 的转码与换行归一；
/// 调用方（`app::editor_adapter`）只负责把 `Doc::format()` 传下来。
pub trait FilePort {
    /// 读文件：正文 + 识别到的格式（超大文件由调用方决定是否调用，本方法不设阈值）
    fn read(&self, path: &str) -> Result<LoadedText, ContractError>;

    /// 写文件：按 `format` 的换行与编码落盘
    fn write(&self, path: &str, text: &str, format: FileFormat) -> Result<(), ContractError>;

    /// 按指定编码重读（`Reopen with Encoding`）：默认实现忽略编码，只把格式标签换成传入值
    /// （测试替身够用；真实实现必须覆盖成"强制按这个编码解码"）
    fn read_with(&self, path: &str, encoding: Encoding) -> Result<LoadedText, ContractError> {
        let mut loaded = self.read(path)?;
        loaded.format.encoding = encoding;
        Ok(loaded)
    }

    /// 只读判定 + 档位（`limits::FileTier::for_size`）都吃这个
    fn size(&self, path: &str) -> Result<u64, ContractError>;

    fn exists(&self, path: &str) -> bool;
}

/// 一个可执行环境（Python / R / Julia 解释器）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnvInfo {
    pub id: String,
    pub label: String,
    /// `python` / `r` / `julia` / `node` …
    pub kind: String,
    pub command: String,
    /// 命令可达（缺解释器就是"运行按钮不亮"的真实原因）
    pub installed: bool,
}

/// 环境端口
pub trait EnvPort {
    fn list(&self) -> Vec<EnvInfo>;

    /// 按 id 找（找不到 `None`，不兜底到第一个）
    fn get(&self, id: &str) -> Option<EnvInfo> {
        self.list().into_iter().find(|env| env.id == id)
    }
}

/// 一个内核（Jupyter kernelspec）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KernelInfo {
    pub id: String,
    pub label: String,
    /// 内核语言（决定哪些 cell 能用它）
    pub language: String,
}

/// 内核端口
pub trait KernelPort {
    fn list(&self) -> Vec<KernelInfo>;

    /// 重启（事件路径；没在跑时返回错误而不是静默成功）
    fn restart(&self, kernel_id: &str) -> Result<(), ContractError>;

    /// 解析一格该用哪个内核（分析模式「运行本格」；`source` = 会话当前绑定）
    ///
    /// 为什么解析在端口上而不是在提交侧：要读**探测快照**（每个内核的语言 / `ready` /
    /// 注册表顺序），那是宿主侧的事实；提交侧只该拿到一个 `KernelRef`，不该认识
    /// `KernelSpec` 的形状。实现方必须复用 `editor_services::kernel::resolve_kernel`，
    /// 不得自拟一套优先级——内核菜单（`list`）与执行（`resolve`）必须看同一份快照、
    /// 同一套"显式 id → 会话默认 → 注册表第一个可用"的次序。
    ///
    /// 默认实现如实拒绝：老装配 / 测试替身没有注册表，不让它假装解析出一个内核。
    fn resolve(
        &self,
        _source: Option<&ExecTarget>,
        _lang: LangId,
    ) -> Result<KernelRef, ContractError> {
        Err(ContractError::new(
            "这个内核端口还不能解析执行目标（宿主未接内核注册表）",
        ))
    }
}

/// 一条历史记录（编辑器"历史"面板）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryEntry {
    pub title: String,
    pub code: String,
    /// 毫秒时间戳（展示层自己格式化）
    pub at_ms: i64,
}

/// 历史端口
///
/// 两套读法各自服务一类读者，不要合成一个：
/// - `recent` / `record` 是**执行路径**用的窄接口（刚跑完一句，记一条、看最近几条）；
/// - `page` / `remove` / `clear` 是**历史面板**用的宽接口（筛选、翻页、删单条、清空）。
///
/// 形状（`HistoryItem` / `HistoryQuery`）定义在 `crate::history`，实现方只做映射，
/// 不得自造第二份列表项（文案口径一旦分叉，面板和日志就会各说一种）。
pub trait HistoryPort {
    fn recent(&self, limit: usize) -> Vec<HistoryEntry>;

    /// 记一条（事件路径；重复内容由实现方去重）
    fn record(&self, entry: HistoryEntry);

    /// 按条件分页（事件路径；最新在前，`offset` 供「加载更多」翻页）
    fn page(
        &self,
        query: &HistoryQuery,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<HistoryItem>, ContractError>;

    /// 删除一条（事件路径）
    fn remove(&self, id: &str) -> Result<(), ContractError>;

    /// 清空全部（事件路径）
    fn clear(&self) -> Result<(), ContractError>;

    /// 改一条的收藏态（事件路径）。
    ///
    /// 默认拒绝：端口实现没接收藏时，星标点了会得到一条明确失败，不静默留下假星标。
    fn set_favorite(&self, _id: &str, _on: bool) -> Result<(), ContractError> {
        Err(ContractError::new("这个历史端口不支持收藏"))
    }
}

/// 项目端口（项目根与只读锁）
///
/// 与草稿箱 / 资产库 / 连接对话框共用同一判据：`read_only` 为真时，所有写操作都要拒绝。
pub trait ProjectPort {
    /// 项目根（未打开项目为 `None`）
    fn root(&self) -> Option<String>;

    fn is_open(&self) -> bool {
        self.root().is_some()
    }

    fn read_only(&self) -> bool;
}

/// 一份文件的两层元数据快照（打开文档时读一次）
#[derive(Debug, Clone, PartialEq)]
pub struct DocSnapshot {
    /// 便携层（随文件走：书签、编码/换行/缩进、绑定意图）
    pub portable: DocMeta,
    /// 本机层（不随文件走：上次实际连接、光标、视图偏好、结果布局）
    pub local: LocalDocState,
}

impl DocSnapshot {
    /// 两层都空 = 这份文件没有任何元数据（面板只显示文件系统信息）
    pub fn is_empty(&self) -> bool {
        self.portable.is_empty() && self.local.is_empty()
    }
}

/// 文档元数据端口（读 / 写两层；sidecar 与集中缓存放哪由宿主决定）
///
/// 口径：
/// - 读取是**事件路径**（打开文档、右键属性），不是渲染路径；面板每帧只读内存里的快照；
/// - 写入必须原子（临时文件 + rename），失败保留旧文件——半份 JSON 会让"书签全丢"；
/// - 便携层为空时**不建文件**（空 sidecar 会污染目录，也会让归档多出一份无意义元数据）。
pub trait MetaPort {
    /// 读两层快照（文件不存在返回默认，不报错）
    fn snapshot(&self, path: &str) -> Result<DocSnapshot, ContractError>;

    /// 写便携层（`meta.is_empty()` 时清除本文件的便携段，不删整个 sidecar）
    fn save_doc(&self, path: &str, meta: &DocMeta) -> Result<(), ContractError>;

    /// 写本机层（`state.is_empty()` 时删除本机缓存文件）
    fn save_local(&self, path: &str, state: &LocalDocState) -> Result<(), ContractError>;

    /// 便携层是否写在**集中元数据目录**（会被跨文件管理面扫到的那一份）
    ///
    /// 宿主用它决定"书签落盘后要不要通知管理面刷新"：草稿箱文件的 sidecar 在
    /// `.RSmeta/scratchpad/meta/`，草稿箱的「书签」分组扫的就是它；文件旁 sidecar
    /// 没有跨文件管理面，改了也无人需要知道。
    ///
    /// 默认 `false`：未知载体（含测试假体）一律当"无管理面"，不产生通知。
    fn portable_is_shared(&self, _path: &str) -> bool {
        false
    }

    /// 这份文件的书签是否出现在**跨文件管理面**（草稿箱「书签」分组）
    ///
    /// 与 `portable_is_shared` 分开是因为两者载体不同但去向相同：草稿箱文件的集中 sidecar，
    /// 以及项目内普通文件的项目库 `file_bookmarks`（2026-12-05 起分组两处都列）。
    /// 宿主据它决定书签落盘后要不要叫管理面重扫；只写在文件旁 sidecar 的文件（项目外）
    /// 无管理面，不必通知。
    ///
    /// 默认 `false`：未知载体一律当"无管理面"。
    fn bookmarks_are_listed(&self, _path: &str) -> bool {
        false
    }
}
