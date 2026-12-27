use std::sync::Arc;

use shared::error::{CoreError, DatabaseError};
use shared::models::{QueryResult, Value};

use crate::fetch::{
    Applied, Consistency, Exhausted, FetchPlan, LimitImpl, Page, PageRows, PageSink,
};

// 数据库对象元数据 DTO 已下沉 `shared::meta`（engine 瘦身第二刀前置小手术）：
// persistence::metadata_cache 与 driver 两侧共用，此处重导出保持路径不变。
pub use shared::meta::{
    ColumnDetail, ConstraintDetail, ForeignKeyRef, IndexDetail, NodeDetail, NodeInfo,
    SchemaObjectKind, SchemaObjects, TableFacts,
};

/// 元数据浏览器 trait
///
/// 提供统一的对象树导航能力，适用于所有数据库类型（关系型、NoSQL、图等）。
/// 与 Database trait 分离，支持按需实现。
///
/// ## 树层级（SQL 标准）
/// Server（连接本身）→ Catalog → Schema → Table/View/Procedure/Function
#[async_trait::async_trait]
pub trait MetadataBrowser: Send + Sync {
    /// 获取 Catalog 列表（SQL 标准顶层容器）
    ///
    /// PostgreSQL 返回真实 Catalog（数据库级别），MySQL 返回 Schema 列表
    /// （MySQL 的 database = schema），SQLite/DuckDB 返回固定值。
    async fn get_catalogs(&self) -> Result<Vec<NodeInfo>, CoreError>;

    /// 该数据源是否存在独立的 Schema 层级。
    ///
    /// 返回 `false` 时导航树跳过 Schema 层，Catalog 直接承载类别文件夹
    /// （MySQL 的 database 即 schema；SQLite / DuckDB 单库场景）。
    /// 默认 `true`，未知驱动保底保留 Schema 层。
    fn has_schema_level(&self) -> bool {
        true
    }

    /// 获取 Schema 列表
    ///
    /// 仅当 [`Self::has_schema_level`] 为 `true` 时才有意义；无 Schema 层的
    /// 驱动应返回空列表（而非回退为 Catalog 列表，否则导航树会出现同名重复层）。
    async fn get_schemas(&self, catalog: &str) -> Result<Vec<NodeInfo>, CoreError>;

    /// 获取表/视图/集合列表
    async fn get_tables(&self, catalog: &str, schema: &str) -> Result<Vec<NodeInfo>, CoreError>;

    /// 获取表/视图详情（含列信息）
    async fn get_table_detail(
        &self,
        catalog: &str,
        schema: &str,
        table: &str,
    ) -> Result<NodeDetail, CoreError>;

    /// 获取表的索引列表
    async fn get_indexes(
        &self,
        catalog: &str,
        schema: &str,
        table: &str,
    ) -> Result<Vec<IndexDetail>, CoreError> {
        let _ = (catalog, schema, table);
        Ok(vec![])
    }

    /// 获取表的约束列表（主键/外键/唯一约束等）
    async fn get_constraints(
        &self,
        catalog: &str,
        schema: &str,
        table: &str,
    ) -> Result<Vec<ConstraintDetail>, CoreError> {
        let _ = (catalog, schema, table);
        Ok(vec![])
    }

    /// 获取 Schema 的序列列表
    async fn get_sequences(
        &self,
        _catalog: &str,
        _schema: &str,
    ) -> Result<Vec<NodeInfo>, CoreError> {
        Ok(vec![])
    }

    /// 获取 Schema 的触发器列表
    async fn get_triggers(
        &self,
        _catalog: &str,
        _schema: &str,
    ) -> Result<Vec<NodeInfo>, CoreError> {
        Ok(vec![])
    }

    // ---- S5-A① 对象类别能力位（导航据此短路内省，免一次无谓查询）----
    //
    // 默认全 `true`（A② 能力降级模式：未知驱动保底保留全部类别，不藏对象）；
    // 明确不支持的驱动覆写为 `false`。文件夹在树上**仍然固定显示**（用户决策
    // 2026-10-08：所有类别固定显示，点击空类别显示空态）——能力位只省查询，
    // 不做显隐。
    //
    // 为什么落在 `MetadataBrowser` 而不是 `DataSourceMeta`：导航消费的是「这个
    // 连接跑起来的内省能力」，与驱动静态 meta 分开（连接可用性 / 指纹影响前者）。

    /// 是否支持视图内省（`get_tables` 已含视图时可忽略本位，默认 `true`）。
    fn supports_views(&self) -> bool {
        true
    }

    /// 是否支持存储过程 / 函数内省（`get_routines`）。
    fn supports_routines(&self) -> bool {
        true
    }

    /// 是否支持序列内省（`get_sequences`）。
    fn supports_sequences(&self) -> bool {
        true
    }

    /// 是否支持触发器内省（`get_triggers`）。
    fn supports_triggers(&self) -> bool {
        true
    }

    /// 这条连接是否**只覆盖一个 catalog**。
    ///
    /// `true` 的驱动（PostgreSQL：一条连接绑定一个数据库，`information_schema` 只看得到当前库）：
    /// 展开服务器上**别的库**时，上层要另开一条连到那个库的连接 —— 见
    /// `ConnectionManager::get_scoped_connection`。
    ///
    /// `false`（默认）的驱动一条连接就能看全所有 catalog：MySQL（catalog = database，
    /// `information_schema` 跨库可见）、SQLite / DuckDB（单库）。它们不会走跨库那条路。
    fn catalog_is_connection_scoped(&self) -> bool {
        false
    }

    /// 这条连接**当前绑的库**（只有 [`catalog_is_connection_scoped`] 为真时有意义）。
    ///
    /// 用途：区分「展开的是不是自己这个库」—— 是就用主连接，不是才另开（少一条连接）。
    /// 默认 `None` = 不适用。
    ///
    /// [`catalog_is_connection_scoped`]: MetadataBrowser::catalog_is_connection_scoped
    async fn current_catalog(&self) -> Option<String> {
        None
    }
}

/// 数据源能力描述
///
/// 描述数据库支持的特性，用于运行时能力检测。
///
/// **按驱动实现给，不按数据库族给**：同一个库的 sqlx 版与官方版是两套客户端库，
/// 能力/参数/限制都可能不同（已知实例：TLS 参数词汇与证书格式，见
/// `docs/architecture/driver-capability-matrix.md` §2.1）。
/// 因此下面每个构造器对应**一个驱动 id**，各驱动的 `meta()` 只用自己的那一份。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataSourceMeta {
    /// 数据库服务器版本
    pub server_version: Option<String>,
    /// 是否支持事务
    pub supports_transaction: bool,
    /// 客户端库**具备**流式取数接口（不等于我们实现了流式交付）。
    ///
    /// B1 起不再映射界面能力位（`capability::MetaBit` 已移除 `Streaming`）：取数侧
    /// 「是否真流式」由 [`crate::fetch::Transport::streaming`] 逐驱动声明、绑客户端库版本。
    /// 本字段保留给插件通道（sidecar 把插件的 `streaming` 声明写进来，C7 接线时从这里
    /// 派生 FetchCaps），删了就是静默丢信息。
    pub supports_streaming: bool,
    /// 是否支持 Arrow 格式（用于插件通信）
    pub supports_arrow: bool,
    /// 是否支持联邦查询（跨库查询）
    pub supports_federated: bool,
    /// 是否支持并发写入
    pub supports_concurrent_write: bool,
    /// 是否为内存数据库
    pub is_in_memory: bool,
}

impl DataSourceMeta {
    /// MySQL（sqlx 实现）
    pub fn mysql() -> Self {
        Self {
            server_version: None,
            supports_transaction: true,
            supports_streaming: true,
            supports_arrow: false,
            supports_federated: false,
            supports_concurrent_write: true,
            is_in_memory: false,
        }
    }

    /// MySQL（官方实现 mysql_async）
    ///
    /// 目前与 sqlx 版同值（真机上两者的事务/取消/取数都已跑通）；
    /// **单独一份是为了让差异可表达**：将来哪一项只在一边成立，改这里 + 加用例即可，
    /// 不需要再去拆“族”的概念（能力键与运行时位的对应见 `driver::capability`）。
    pub fn mysql_native() -> Self {
        Self::mysql()
    }

    /// PostgreSQL 元数据
    pub fn postgres() -> Self {
        Self {
            server_version: None,
            supports_transaction: true,
            supports_streaming: true,
            supports_arrow: false,
            supports_federated: false,
            supports_concurrent_write: true,
            is_in_memory: false,
        }
    }

    /// PostgreSQL（官方实现 tokio-postgres）
    ///
    /// 同 MySQL 两版：目前与 sqlx 版同值，单列一份以便表达差异。
    pub fn postgres_native() -> Self {
        Self::postgres()
    }

    /// SQLite 元数据
    pub fn sqlite() -> Self {
        Self {
            server_version: None,
            supports_transaction: true,
            supports_streaming: false,
            supports_arrow: false,
            supports_federated: false,
            supports_concurrent_write: false,
            is_in_memory: false,
        }
    }

    /// DuckDB 元数据
    pub fn duckdb() -> Self {
        Self {
            server_version: None,
            supports_transaction: true,
            supports_streaming: true,
            supports_arrow: true,
            supports_federated: true,
            supports_concurrent_write: true,
            is_in_memory: false,
        }
    }
}

/// 数据库事务
#[async_trait::async_trait]
pub trait Transaction: Send + Sync {
    /// 执行查询
    async fn query(&mut self, sql: &str) -> Result<QueryResult, CoreError>;

    /// 带参数的查询（K8a：写回事务里的参数绑定）
    ///
    /// 与 [`Database::query_with_params`] 同一条口径：语句里写占位符，值走参数通道，
    /// 不做文本拼接。四个内置驱动的事务对象都覆写它（都是真 prepared / bind）。
    ///
    /// 默认实现**拒绝非空参数**，不退化成「忽略参数跑原句」：忽略参数等于把每个占位
    /// 符的位置丢掉值，写进库的会是 NULL 或语法错——比直接报「这个端口不支持」危险
    /// 得多。空参数时与 [`Self::query`] 完全等价，无参数的老调用方不受影响。
    async fn query_with_params(
        &mut self,
        sql: &str,
        params: Vec<Value>,
    ) -> Result<QueryResult, CoreError> {
        if !params.is_empty() {
            return Err(CoreError::database(DatabaseError::Driver {
                db_type: "transaction".to_string(),
                operation: "query_with_params".to_string(),
                source: "这个驱动的事务对象不支持参数绑定（值会丢），拒绝执行".to_string(),
            }));
        }
        self.query(sql).await
    }

    /// 提交事务
    async fn commit(&mut self) -> Result<(), CoreError>;

    /// 回滚事务
    async fn rollback(&mut self) -> Result<(), CoreError>;
}

/// 参数占位符的写法（K8a）
///
/// 为什么需要它：DBeaver 靠 **JDBC 规范**把 `?` 定成所有驱动都认的通用占位符，所以它
/// 写模板不用管方言；我们是四个各自独立的客户端，`tokio_postgres` 只认 `$1`，其余三个
/// 认 `?`。模板因此**统一写 `?`**（与 JDBC 同一心智），执行前按这个能力位翻译一次
/// （[`crate::placeholder::bind_positional`]），翻译只发生在引擎那一层，上层与写回的
/// 语句模板都不出现方言分支。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PlaceholderStyle {
    /// `?` 按出现顺序依次绑定（MySQL / SQLite / DuckDB，以及 JDBC 系）
    #[default]
    Question,
    /// `$1` / `$2` …（PostgreSQL 原生协议）
    Numbered,
}

/// 客户端取消查询时写进错误正文的**诚实措辞**（A2）。
///
/// 当前四个 native 驱动的取消都只是 `select!` 放弃等待：返回后那条语句在服务端/阻塞线程里
/// **可能仍在执行**（见 `docs/architecture/db-tool-remediation-plan.md` A2/A3）。
/// 所以文案不能写"已取消"——那是 A3（按驱动真取消：PG `CancelToken`、MySQL `KILL QUERY`、
/// SQLite `InterruptHandle`、DuckDB `interrupt()`）落地之后才有资格说的话。
pub const CANCELLED_BY_CLIENT_REASON: &str = "已放弃等待（服务端可能仍在执行该语句）";

/// 数据库抽象接口
#[async_trait::async_trait]
pub trait Database: Send + Sync {
    /* ===== 核心查询能力 ===== */

    /// 执行查询
    async fn query(&self, sql: &str) -> Result<QueryResult, CoreError>;

    /// 执行参数化查询（防止 SQL 注入）
    ///
    /// 所有原生驱动均已实现真正的 prepared statement：
    /// - MySQL: sqlx::query(sql).bind(param)
    /// - PostgreSQL: sqlx::query(sql).bind(param) ($1/$2 占位符)
    /// - SQLite: conn.prepare(sql).query(params)
    /// - DuckDB: conn.prepare(sql).query(params)
    ///
    /// 默认实现回退到普通查询，仅用于 stub/WASM/JDBC 驱动
    async fn query_with_params(
        &self,
        sql: &str,
        _params: Vec<Value>,
    ) -> Result<QueryResult, CoreError> {
        // 子类应覆盖此方法以支持真正的参数化查询
        self.query(sql).await
    }

    /// 该驱动的参数占位符写法（K8a）
    ///
    /// 模板统一写 `?`（与 JDBC 同一心智），执行前用 [`crate::placeholder::bind_positional`]
    /// 按这里报的风格翻译一次。默认 `Question`：不认识这条能力位的方言（插件 / stub /
    /// JDBC）本来就吃 `?`，PG 覆写成 [`PlaceholderStyle::Numbered`]。
    fn placeholder_style(&self) -> PlaceholderStyle {
        PlaceholderStyle::Question
    }

    /// 执行可取消的查询
    async fn query_with_cancel(
        &self,
        sql: &str,
        cancel_token: tokio_util::sync::CancellationToken,
    ) -> Result<QueryResult, CoreError>;

    /* ===== 取数通道（B2） ===== */

    /// 按取数计划**推送**结果页。默认实现 = 现状行为：一次取完、推一页。
    ///
    /// 为什么先摆这个默认实现（而不是等三档上限一起接）：消费方（结果面板 / 导出 /
    /// 洞察）从第一天就走同一条交付路径，「取完再截」与「分页推送」的差异只体现在
    /// 驱动覆写，不在调用方分叉——否则每条消费路径都要写两套。
    ///
    /// 默认实现**用不上 `plan.limits`**：`Database` 上没有上限参数（四个内置驱动的
    /// `FetchCaps.limit` 均为 `LimitImpl::None`），所以它全取之后只推一页，并在
    /// `Applied` 里如实报 `limit: None`；真正的服务端上限由驱动覆写逐个接。
    /// `plan` 留在签名里是为了覆写时不动调用方。
    async fn execute_paged(
        &self,
        sql: &str,
        plan: &FetchPlan,
        sink: &mut dyn PageSink,
    ) -> Result<Applied, CoreError> {
        let _ = plan;
        // 一页都还没取就已经被叫停（关 tab / 用户取消）：什么都不做，也不要报「取到 0 行」
        // ——那是「查了但没结果」，与「没查」是两件事。
        if sink.should_stop() {
            return Ok(Applied {
                limit: LimitImpl::None,
                truncated: false,
                exhausted: Exhausted::Unknown,
                scanned_hint: None,
                // 未取数：后续若续取，仍是重跑语句，按可能漂移记。
                consistency: Consistency::Moving,
                // 一页都没取：没有「为什么停」这件事，如实留白。
                stop: crate::fetch::StopReason::Unstated,
            });
        }
        let result = self.query(sql).await?;
        let shared::models::QueryResult {
            columns,
            column_types,
            payload,
            ..
        } = result;
        let (rows, page_rows) = match payload {
            shared::models::QueryPayload::Rows(rows) => (rows.len() as u64, PageRows::Values(rows)),
            shared::models::QueryPayload::Batches(batches) => (
                batches.iter().map(|b| b.num_rows() as u64).sum::<u64>(),
                PageRows::Arrow(batches),
            ),
        };
        let applied = Applied::complete(rows);
        // `Flow::Stop` 在这里只是「消费方不要了」：数据已经取完，不是被上限截断，
        // 所以 applied 仍报 exhausted = Yes（事实如此），不伪装成 truncated。
        let _flow = sink.push(Page {
            columns,
            // 默认实现没有方言级的类型知识，把 `query()` 已有的类型原样带过去（没有再反推）
            column_types,
            rows: page_rows,
            applied,
        });
        Ok(applied)
    }

    /// 开始事务
    async fn begin_transaction(&self) -> Result<Box<dyn Transaction>, CoreError>;

    /// 获取数据源元数据
    fn meta(&self) -> DataSourceMeta;

    /// 本驱动的方言是否原生支持引擎的**窗口包装**
    /// （`SELECT * FROM (Q) rds_segment LIMIT n OFFSET m`，见 `engine::window_sql`）。
    ///
    /// 默认 `true`：四个内置驱动（PG / MySQL / SQLite / DuckDB）的方言都认
    /// `LIMIT/OFFSET`，续取一页是服务端只算一页。
    ///
    /// 不认的驱动**必须覆盖为 `false`**——已知反例是 SQL Server（`LIMIT` 是语法错误，
    /// 正解是 `OFFSET … FETCH NEXT` 或 `TOP`）。引擎见到 `false` 会退回
    /// **客户端跳行**：取 `offset + page` 行，再由引擎切掉前 `offset` 行
    /// （与 DBeaver 的 `setMaxRows(offset+limit)` + 跳行同一机制）。代价写明：
    /// 跳过的行**客户端要收、服务端要算**，只是不会拼出语法错误，也不会把
    /// 「语法错误」误报成「续取失败」。
    ///
    /// 为什么不按数据库族给：同 `DataSourceMeta` 的原则——按驱动实现给，不按族给。
    fn supports_offset_fetch(&self) -> bool {
        true
    }

    /// 连接健康检查（ping）
    ///
    /// 执行轻量级查询验证连接是否存活。
    /// 默认返回 Ok(())，驱动可覆盖实现真正的 ping。
    async fn ping(&self) -> Result<(), CoreError> {
        Ok(())
    }

    /// 尝试将 self 转型为 MetadataBrowser，用于统一元数据浏览路径
    ///
    /// 默认返回 None（不支持 MetadataBrowser 的驱动）。
    /// 实现了 MetadataBrowser 的驱动（MySQL/PostgreSQL/DuckDB/SQLite）应覆盖此方法返回 Some(self)。
    fn as_metadata_browser(&self) -> Option<&dyn MetadataBrowser> {
        None
    }

    /// 试图取 DuckDB 原生连接（只有支持「结构化执行计划」的驱动才实现）
    ///
    /// 为什么需要它：`EXPLAIN (FORMAT JSON)` / `SET explain_output` / 剖析开关都是引擎私有语法，
    /// 必须落在那条**真实连接**上，走 `query()` 会被取数通道（限流、落表、分页）包一层，
    /// 拿不到 `explain_key / explain_value` 两列原文。计划解析在 `rds-engine`（本 crate 之上），
    /// 所以这里只交出连接句柄，不把计划模型引进驱动层。默认 `None` = 该方言只能给静态计划。
    fn as_duckdb(&self) -> Option<&crate::native::duckdb::DuckDbDatabase> {
        None
    }

    /// 获取连接池状态（仅池化数据库支持）
    ///
    /// 返回连接池的运行时指标。非池化数据库（如 SQLite/DuckDB 单连接）返回 None。
    async fn pool_status(&self) -> Option<PoolStatus> {
        None
    }

    /* ===== 对象树能力（Schema 浏览） ===== */

    /// 列举 Catalog（SQL 标准顶层容器）
    async fn list_catalogs(&self) -> Result<Vec<String>, CoreError> {
        Ok(vec![])
    }

    /// 列举 schema（SQLite 可返回空）
    async fn list_schemas(&self, _catalog: &str) -> Result<Vec<String>, CoreError> {
        Ok(vec![])
    }

    /// 列举表 / 视图
    ///
    /// 与 [`MetadataBrowser::get_tables`] 返回同一类型：实现了浏览器的驱动直接转发，
    /// 只实现本方法的驱动（自定义 / 桥接驱动）也不必再降级成另一套结构。
    async fn list_tables(
        &self,
        _catalog: &str,
        _schema: Option<&str>,
    ) -> Result<Vec<NodeInfo>, CoreError> {
        Ok(vec![])
    }

    /// 列举列
    async fn list_columns(
        &self,
        _catalog: &str,
        _schema: Option<&str>,
        _table: &str,
    ) -> Result<Vec<ColumnDetail>, CoreError> {
        Ok(vec![])
    }

    /// 批量列举列（2026-10-09，列预热全量化）。
    ///
    /// 默认实现循环 `list_columns`（本地驱动无建连成本，直接可用）；
    /// 网络驱动（sqlx PG/MySQL）覆盖为**复用常驻连接 + 循环列 SQL**
    /// （`lock_pg_conn`/`lock_mysql_conn` 内置 100ms 快速探活，健康复用、
    /// 冻结即弃重建）——大 schema（如 public 24 表）一次建连全部列，
    /// 不再每表新建连接（24 次建连 = 7s+ 不可接受）。
    async fn list_columns_batch(
        &self,
        catalog: &str,
        schema: Option<&str>,
        tables: &[String],
    ) -> Result<Vec<(String, Vec<ColumnDetail>)>, CoreError> {
        let mut out = Vec::with_capacity(tables.len());
        for t in tables {
            let cols = self.list_columns(catalog, schema, t).await?;
            out.push((t.clone(), cols));
        }
        Ok(out)
    }

    /// 列举索引
    async fn list_indexes(
        &self,
        _catalog: &str,
        _schema: Option<&str>,
        _table: &str,
    ) -> Result<Vec<IndexDetail>, CoreError> {
        Ok(vec![])
    }

    /// 列举约束
    async fn list_constraints(
        &self,
        _catalog: &str,
        _schema: Option<&str>,
        _table: &str,
    ) -> Result<Vec<ConstraintDetail>, CoreError> {
        Ok(vec![])
    }

    /// 表的**汇总事实**：索引个数与行数估计。
    ///
    /// 只有能一次给出这些数的驱动才实现（sidecar 的 `meta.object_detail` 就是这种）；
    /// 原生驱动继续用 `list_indexes` 的明细长度。默认 `None` = 该驱动没有这条通道，
    /// 上层回退到明细计数，不把「不知道」当成 0。
    async fn table_facts(
        &self,
        _catalog: &str,
        _schema: Option<&str>,
        _table: &str,
    ) -> Result<Option<TableFacts>, CoreError> {
        Ok(None)
    }

    /// 列举存储过程
    async fn list_procedures(
        &self,
        _catalog: &str,
        _schema: Option<&str>,
    ) -> Result<Vec<NodeInfo>, CoreError> {
        Ok(vec![])
    }

    /// 列举函数
    async fn list_functions(
        &self,
        _catalog: &str,
        _schema: Option<&str>,
    ) -> Result<Vec<NodeInfo>, CoreError> {
        Ok(vec![])
    }

    /// 列举序列
    async fn list_sequences(
        &self,
        _catalog: &str,
        _schema: Option<&str>,
    ) -> Result<Vec<NodeInfo>, CoreError> {
        Ok(vec![])
    }

    /// 列举触发器
    async fn list_triggers(
        &self,
        _catalog: &str,
        _schema: Option<&str>,
    ) -> Result<Vec<NodeInfo>, CoreError> {
        Ok(vec![])
    }

    /// **一次建连批量内省 schema 全部对象类别**（DBeaver 会话语义：连接生命周期 =
    /// 一次展开，用完即弃）。
    ///
    /// 2026-10-08 真机铁证：同连接上「同 SQL 的 prepared statement 二次执行」会挂起
    /// （biz_483 展开成功 3ms 后 biz_477 同连接 tables 查询挂 15s；app_run63 每次
    /// 新建连接=每次新 prepared 无红字，探针每次新建 10-82ms 全快）。批量方法 = 一条
    /// 新连接 + 每类对象各执行一次不同 SQL（无重复 prepared），展开结束连接即弃。
    ///
    /// 默认实现逐类别调用（无连接数优化，安全但慢）。
    ///
    /// **实测事实（2026-11-29 审计）**：目前**没有任何驱动覆写本方法**，PG / MySQL 也一样
    /// —— 展开一个 schema 会走 5 次查询。此前的注释写「PG/MySQL 覆盖为单连接批量」，
    /// 那是文档失真（grep `introspect_schema_objects` 全仓只有本处定义）。
    async fn introspect_schema_objects(
        &self,
        catalog: &str,
        schema: &str,
    ) -> Result<SchemaObjects, CoreError> {
        // 无 schema 层的驱动（MySQL / SQLite / DuckDB 单库）调用方传的是空串。
        // 这里**原样**包成 `Some(schema)`：空串 → 缺省的兜底在各驱动内部
        // （`mysql_native` 回落 catalog、`duckdb` 回落 `main`，均已带用例），
        // 不在 trait 层重复写一遍（写了也只是第三层冗余，反向验证时拆掉仍全绿）。
        let schema = Some(schema);
        let tables = self.list_tables(catalog, schema).await?;
        let procedures = self.list_procedures(catalog, schema).await?;
        let functions = self.list_functions(catalog, schema).await?;
        let sequences = self.list_sequences(catalog, schema).await?;
        let triggers = self.list_triggers(catalog, schema).await?;
        Ok(SchemaObjects {
            tables,
            procedures,
            functions,
            sequences,
            triggers,
        })
    }

    /// 获取过程/函数的 DDL 源码
    ///
    /// 返回完整的 CREATE PROCEDURE/FUNCTION 语句。
    /// 不支持或不存在的 routine 返回 None。
    async fn get_routine_source(
        &self,
        _catalog: &str,
        _schema: Option<&str>,
        _name: &str,
        _kind: SchemaObjectKind, // Procedure 或 Function
    ) -> Result<Option<String>, CoreError> {
        Ok(None) // 默认：不支持
    }

    /// 取**源版** DDL：该库自己保存的那一份 `CREATE` 原文。
    ///
    /// `None` = **该库给不出来**（没有等价语句），**不是**「对象不存在」——
    /// 后者是 `Err`。上层据此决定要不要退化成合成（`rds_database::sql_gen`）。
    ///
    /// 谁能给（2026-09-21 真机确认）：
    /// * MySQL / MySQL(Official)：`SHOW CREATE TABLE`（对**视图**同样有效，返回
    ///   `Create View` 列 —— 不必再分一套 `SHOW CREATE VIEW`）；
    /// * SQLite：`sqlite_master.sql`（表与视图都是用户写下的原文）；
    /// * DuckDB：`duckdb_tables()` / `duckdb_views()` 的 `sql` 列。
    ///
    /// 谁给不出来：**PostgreSQL**（没有 `SHOW CREATE TABLE` 的等价物，要拿原文得走
    /// `pg_get_*def` 拼装 —— 那已经算「合成」，不如交给上层那份统一的合成器）。
    ///
    /// 为什么源版更值钱：合成器吃不下的东西（存储引擎 / 字符集与排序规则 / 分区 /
    /// 表级选项 / `CHECK` 表达式 / 视图定义）在原文里**本来就有**。
    async fn get_table_ddl(
        &self,
        _catalog: &str,
        _schema: Option<&str>,
        _table: &str,
    ) -> Result<Option<String>, CoreError> {
        Ok(None) // 默认：该库没有源版
    }

    /* ===== 联邦查询能力 ===== */

    /// 注册外部数据库连接
    async fn register_external_database(
        &self,
        _name: &str,
        _driver: &str,
        _connection_string: &str,
    ) -> Result<(), CoreError> {
        Err(CoreError::database(DatabaseError::Driver {
            db_type: "generic".to_string(),
            operation: "register_external_database".to_string(),
            source: "Not supported".to_string(),
        }))
    }

    /// 创建外部表
    async fn create_external_table(
        &self,
        _external_db_name: &str,
        _schema_name: &str,
        _table_name: &str,
        _external_table_name: &str,
    ) -> Result<(), CoreError> {
        Err(CoreError::database(DatabaseError::Driver {
            db_type: "generic".to_string(),
            operation: "create_external_table".to_string(),
            source: "Not supported".to_string(),
        }))
    }
}

/// 动态数据库类型
pub type DynDatabase = Arc<dyn Database + Send + Sync>;

/// 数据库连接池抽象接口
///
/// 统一不同数据库驱动的连接池管理，支持：
/// - sqlx (MySQL/PostgreSQL)
/// - rusqlite (SQLite)
/// - duckdb (DuckDB)
/// - 未来: JDBC/ODBC 桥接
#[async_trait::async_trait]
pub trait DbPool: Send + Sync {
    /// 从连接池获取一个数据库连接
    ///
    /// # Returns
    ///
    /// 返回一个实现了 Database trait 的连接
    async fn acquire(&self) -> Result<Box<dyn Database + Send + Sync>, CoreError>;

    /// 关闭连接池，释放所有资源
    async fn close(&self) -> Result<(), CoreError>;

    /// 检查连接池是否已关闭
    fn is_closed(&self) -> bool;

    /// 获取连接池状态信息
    fn status(&self) -> PoolStatus;
}

/// 连接池状态
#[derive(Debug, Clone)]
pub struct PoolStatus {
    /// 连接池大小
    pub size: usize,
    /// 空闲连接数
    pub idle: usize,
    /// 活跃连接数
    pub active: usize,
    /// 等待获取连接的请求数
    pub waiting: usize,
    /// 最大连接数
    pub max_connections: usize,
    /// 最小连接数
    pub min_connections: usize,
}

impl PoolStatus {
    /// 创建未知状态（用于不支持状态查询的驱动）
    pub fn unknown() -> Self {
        Self {
            size: 0,
            idle: 0,
            active: 0,
            waiting: 0,
            max_connections: 10,
            min_connections: 2,
        }
    }
}

#[cfg(test)]
mod execute_paged_default_tests {
    //! B2：`Database::execute_paged` 的默认实现（一次取完、推一页）。
    //!
    //! 默认实现是**所有驱动**的起点：四个内置驱动这一刀都不覆写，所以它报的
    //! `Applied` 就是产品里真实发生的事。断言盯三件：
    //! 推了几次（必须恰好一次）、有没有谎报上限（必须 `None`）、
    //! 「没查」与「查了 0 行」是否被分开（`Unknown` vs `Yes`）。

    use std::sync::Arc;

    use arrow::array::Int64Array;
    use arrow::datatypes::{DataType, Field, Schema};
    use arrow::record_batch::RecordBatch;
    use shared::models::QueryResult;

    use super::*;
    use crate::fetch::{
        Applied, Exhausted, FetchLimits, FetchMode, FetchOp, FetchPlan, Flow, LimitImpl, Page,
        PageRows, PageSink,
    };

    struct StubDb {
        result: QueryResult,
    }

    #[async_trait::async_trait]
    impl Database for StubDb {
        async fn query(&self, _sql: &str) -> Result<QueryResult, CoreError> {
            Ok(self.result.clone())
        }

        async fn query_with_cancel(
            &self,
            sql: &str,
            _cancel_token: tokio_util::sync::CancellationToken,
        ) -> Result<QueryResult, CoreError> {
            self.query(sql).await
        }

        async fn begin_transaction(&self) -> Result<Box<dyn Transaction>, CoreError> {
            Err(shared::error::not_supported("stub 不支持事务"))
        }

        fn meta(&self) -> DataSourceMeta {
            DataSourceMeta::sqlite()
        }
    }

    struct RecordingSink {
        stop: bool,
        reply: Flow,
        pushes: Vec<(usize, Applied)>,
    }

    impl RecordingSink {
        fn continuing() -> Self {
            Self {
                stop: false,
                reply: Flow::Continue,
                pushes: Vec::new(),
            }
        }
    }

    impl PageSink for RecordingSink {
        fn push(&mut self, page: Page) -> Flow {
            let rows = match page.rows {
                PageRows::Arrow(batches) => batches.iter().map(|b| b.num_rows()).sum(),
                PageRows::Values(rows) => rows.len(),
            };
            self.pushes.push((rows, page.applied));
            self.reply
        }

        fn should_stop(&self) -> bool {
            self.stop
        }
    }

    fn plan() -> FetchPlan {
        FetchPlan {
            limits: FetchLimits::default(),
            mode: FetchMode::Auto,
            op: FetchOp::First,
        }
    }

    fn typed_result(rows: usize) -> QueryResult {
        let schema = Arc::new(Schema::new(vec![Field::new("n", DataType::Int64, false)]));
        let values = Arc::new(Int64Array::from((0..rows as i64).collect::<Vec<i64>>()));
        let batch = RecordBatch::try_new(schema, vec![values]).expect("构造批次");
        QueryResult::from_batches(vec!["n".to_string()], vec![batch])
    }

    /// 一次取完 → 恰好推一页，且报「自然到底」。
    #[tokio::test]
    async fn default_implementation_pushes_one_page_and_reports_completion() {
        let db = StubDb {
            result: typed_result(3),
        };
        let mut sink = RecordingSink::continuing();
        let applied = db
            .execute_paged("SELECT n FROM t", &plan(), &mut sink)
            .await
            .expect("默认实现不应失败");

        assert_eq!(sink.pushes.len(), 1, "一次取完只该推一页");
        assert_eq!(sink.pushes[0].0, 3, "页里应带 3 行");
        assert_eq!(applied.exhausted, Exhausted::Yes, "取完了就是取完了");
        assert!(!applied.truncated, "没有上限通道，谈何截断");
        assert_eq!(applied.scanned_hint, Some(3), "能拿到的行数如实报");
    }

    /// 取数**开始前**就被叫停：一页都不推，且报 `Unknown`（不能报「0 行、已到底」）。
    #[tokio::test]
    async fn a_stop_before_reading_returns_unknown_without_pushing() {
        let db = StubDb {
            result: typed_result(3),
        };
        let mut sink = RecordingSink {
            stop: true,
            ..RecordingSink::continuing()
        };
        let applied = db
            .execute_paged("SELECT n FROM t", &plan(), &mut sink)
            .await
            .expect("默认实现不应失败");

        assert!(sink.pushes.is_empty(), "被叫停就不该推");
        assert_eq!(
            applied.exhausted,
            Exhausted::Unknown,
            "没查 = 不知道有没有更多"
        );
        assert_eq!(applied.scanned_hint, None, "没扫就不能编一个数");
    }

    /// 只有 `rows` 的降级源（无 Arrow batches）：行数要按 `rows.len()` 报，不能报 0。
    #[tokio::test]
    async fn values_only_result_keeps_its_row_count() {
        let result = QueryResult {
            payload: shared::models::QueryPayload::Rows(vec![
                vec![Value::Int(1)],
                vec![Value::Int(2)],
            ]),
            ..Default::default()
        };
        let db = StubDb { result };
        let mut sink = RecordingSink::continuing();
        let applied = db
            .execute_paged("SELECT n FROM t", &plan(), &mut sink)
            .await
            .expect("默认实现不应失败");

        assert_eq!(sink.pushes.len(), 1);
        assert_eq!(sink.pushes[0].0, 2, "降级源的行数来自 rows");
        assert_eq!(applied.scanned_hint, Some(2));
    }

    /// 默认实现没有上限通道，**不许**报 `ServerSide`/`ClientSideStop`：
    /// 消费方要靠 `applied.limit` 决定状态栏文案，编一个值就是给用户看假话。
    #[tokio::test]
    async fn default_implementation_never_claims_a_limit_it_does_not_have() {
        let db = StubDb {
            result: typed_result(1),
        };
        let mut sink = RecordingSink::continuing();
        let applied = db
            .execute_paged("SELECT n FROM t", &plan(), &mut sink)
            .await
            .expect("默认实现不应失败");
        assert_eq!(applied.limit, LimitImpl::None);
    }
}

#[cfg(test)]
mod metadata_browser_capability_tests {
    //! S5-A①/A②：能力位默认值（保底全开）+ 覆写路径。
    //!
    //! 新驱动接入时只覆写「明确不支持」的类别；不覆写 = 全部支持（保底，不藏对象）。

    use super::*;
    use crate::NodeInfo;

    struct DummyBrowser;

    #[async_trait::async_trait]
    impl MetadataBrowser for DummyBrowser {
        async fn get_catalogs(&self) -> Result<Vec<NodeInfo>, CoreError> {
            Ok(vec![])
        }
        async fn get_schemas(&self, _catalog: &str) -> Result<Vec<NodeInfo>, CoreError> {
            Ok(vec![])
        }
        async fn get_tables(
            &self,
            _catalog: &str,
            _schema: &str,
        ) -> Result<Vec<NodeInfo>, CoreError> {
            Ok(vec![])
        }
        async fn get_table_detail(
            &self,
            _catalog: &str,
            _schema: &str,
            _table: &str,
        ) -> Result<NodeDetail, CoreError> {
            Ok(NodeDetail {
                node: NodeInfo::new(_table, SchemaObjectKind::Table),
                columns: vec![],
                index_count: None,
                row_count_estimate: None,
            })
        }
    }

    #[test]
    fn default_capabilities_are_all_true() {
        let b = DummyBrowser;
        assert!(b.supports_views(), "保底不藏对象：视图默认支持");
        assert!(b.supports_routines(), "保底不藏对象：例程默认支持");
        assert!(b.supports_sequences(), "保底不藏对象：序列默认支持");
        assert!(b.supports_triggers(), "保底不藏对象：触发器默认支持");
    }
}
