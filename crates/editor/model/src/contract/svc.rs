// 责任: 外部能力端口（连接 / 元数据 / 文件 / 环境 / 内核 / 历史 / 项目）与它们的 DTO。
//
// 口径（为什么这七个合成一组）：
// - 它们的共同点是**都是"问宿主现在什么情况"**，不产出结果、不做代码语义；
// - 实现点只有一个（`services` 或 `app` 装配层），model 只吃 trait 对象；
// - **渲染路径只读**：`list` / `root` / `read_only` 这类必须返回内存快照（vec 里现算的也必须是纯计算），
//   会落盘或连库的方法（`ensure_connected` / `read` / `write` / `restart`）只允许在事件路径调用。
// - 路径一律用 `String`：跨平台分隔符由实现方归一（model 不做路径解析，也不碰 `Path`）。

use crate::contract::ContractError;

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

/// 文件端口（打开 / 保存 / 另存 / 只读判定）
pub trait FilePort {
    fn read(&self, path: &str) -> Result<String, ContractError>;

    fn write(&self, path: &str, text: &str) -> Result<(), ContractError>;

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
pub trait HistoryPort {
    fn recent(&self, limit: usize) -> Vec<HistoryEntry>;

    /// 记一条（事件路径；重复内容由实现方去重）
    fn record(&self, entry: HistoryEntry);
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
