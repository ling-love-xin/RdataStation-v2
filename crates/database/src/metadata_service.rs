use std::sync::Arc;

use engine::connection_manager::ConnectionManager;
use engine::driver::traits::{
    ColumnDetail, ConstraintDetail, DynDatabase, IndexDetail, NodeInfo, SchemaObjectKind,
    SchemaObjects, TableFacts,
};
use shared::error::{ConnectionError, CoreError};

pub struct MetadataService {
    manager: Arc<ConnectionManager>,
}

/// 空 schema 一律当「没有 schema 层」。
///
/// 面板 / 导航给无 schema 层的驱动（MySQL、SQLite、DuckDB 的单库场景）传的 `schema`
/// 是空串，而不是 `None`。驱动侧若把 `Some("")` 原样拿去拼 `TABLE_SCHEMA = ?` /
/// `schema_name = ?`，会**静默返回 0 行**——面板显示「索引 (0)」「没有列」而不是报错。
/// 这是本仓真机踩过两次的坑（`crates/database/tests/mysql_property_panel.rs`），
/// 所以在唯一入口收口：空白一律转 `None`，由各驱动按自己的缺省（catalog / `main`）兜底。
fn schema_arg(schema: &str) -> Option<&str> {
    let trimmed = schema.trim();
    (!trimmed.is_empty()).then_some(trimmed)
}

impl MetadataService {
    pub fn new(manager: Arc<ConnectionManager>) -> Self {
        Self { manager }
    }

    /// 连接管理器（属性面板 counts 取连接元信息用：版本 / URL 等）。
    pub fn manager(&self) -> &Arc<ConnectionManager> {
        &self.manager
    }

    async fn get_database(&self, conn_id: &str) -> Result<DynDatabase, CoreError> {
        self.manager
            .get_connection(&conn_id.to_string())
            .await
            .ok_or_else(|| CoreError::connection(ConnectionError::not_found(conn_id)))
    }

    /// 取「能访问该 catalog 的连接」。
    ///
    /// 两种情况：
    /// * **一条连接覆盖全部 catalog 的驱动**（MySQL：catalog = database；SQLite / DuckDB：单库）
    ///   → 直接用主连接（`catalog_is_connection_scoped()` 为假，这里什么都不做）；
    /// * **PostgreSQL**：一条连接只绑一个库 → 展开别的库时向管理器要一条**连到那个库**的连接
    ///   （按需建、按 `(conn_id, 库名)` 缓存复用、主连接断开时一起关掉）。
    ///
    /// 「是不是自己那个库」由驱动给的 `current_catalog()` 判断（每个连接只查一次，结果缓存在
    /// 管理器里）—— 是自己的库就用主连接，省掉一条连接。
    ///
    /// 为什么不让数据库自行切换（`SET search_path` / `CONNECT` 之类）：PG 的跨库是**连接级**
    /// 的（一条连接只能在一个库里查），换库只能另开连接；而 `dblink` / `postgres_fdw` 那类
    /// 要服务端装扩展，不是默认能力 —— 不引。
    async fn database_for(&self, conn_id: &str, catalog: &str) -> Result<DynDatabase, CoreError> {
        let db = self.get_database(conn_id).await?;
        if catalog.is_empty() {
            return Ok(db);
        }
        let Some(browser) = db.as_metadata_browser() else {
            // 没有浏览器（桥接驱动）的对象内省本来就走 list_* 回退，不涉及跨库
            return Ok(db);
        };
        if !browser.catalog_is_connection_scoped() {
            return Ok(db);
        }

        let key = conn_id.to_string();
        let current = match self.manager.cached_current_catalog(&key).await {
            Some(known) => Some(known),
            None => {
                let probed = browser.current_catalog().await;
                if let Some(name) = probed.as_deref() {
                    self.manager.remember_current_catalog(&key, name).await;
                }
                probed
            }
        };
        if current.as_deref() == Some(catalog) {
            return Ok(db);
        }
        self.manager.get_scoped_connection(&key, catalog).await
    }

    pub async fn list_catalogs(&self, conn_id: &str) -> Result<Vec<String>, CoreError> {
        let db = self.get_database(conn_id).await?;
        if let Some(browser) = db.as_metadata_browser() {
            let nodes = browser.get_catalogs().await?;
            return Ok(nodes.into_iter().map(|n| n.name).collect());
        }
        db.list_catalogs().await
    }

    /// 该连接是否存在独立的 Schema 层级（供导航树决定是否跳过 Schema 层）。
    ///
    /// 未知驱动保底返回 `true`。
    pub async fn has_schema_level(&self, conn_id: &str) -> Result<bool, CoreError> {
        let db = self.get_database(conn_id).await?;
        Ok(db
            .as_metadata_browser()
            .map(|b| b.has_schema_level())
            .unwrap_or(true))
    }

    /// S5-A① 对象类别能力位：驱动是否支持该类别的内省。
    ///
    /// 未知驱动保底返回 `true`（不藏对象）；导航据此**短路内省**（省一次无谓查询），
    /// 文件夹仍固定显示（用户决策 2026-10-08），点开空类别显示空态。
    pub async fn supports_object_folder(
        &self,
        conn_id: &str,
        folder: crate::model::NavFolder,
    ) -> Result<bool, CoreError> {
        let db = self.get_database(conn_id).await?;
        let Some(browser) = db.as_metadata_browser() else {
            return Ok(true);
        };
        let supported = match folder {
            crate::model::NavFolder::Tables | crate::model::NavFolder::Views => {
                browser.supports_views() || matches!(folder, crate::model::NavFolder::Tables)
            }
            crate::model::NavFolder::Routines => browser.supports_routines(),
            crate::model::NavFolder::Sequences => browser.supports_sequences(),
            crate::model::NavFolder::Triggers => browser.supports_triggers(),
        };
        Ok(supported)
    }

    /// 该连接所属驱动**声明**的能力键（`drivers.capabilities` 的同源值）。
    ///
    /// 属性面板据此区分「驱动给不出」（置灰）与「这张表真的没有」（`(0)`）。
    ///
    /// 解析顺序：
    /// 1. 内置声明——`engine::driver::registry::get_driver(driver_id)` 的
    ///    `capability_keys()`（与 `declaration.rs` 落库的那份是同一个来源）；
    /// 2. 插件 / 桥接驱动——全局库 `drivers.capabilities`（`plugin/src/driver_decl.rs` 落库）；
    /// 3. 都取不到 → `None`（调用方退回族默认，不误灰）。
    pub async fn declared_capabilities(&self, conn_id: &str) -> Option<Vec<String>> {
        let driver_id = self
            .manager
            .get_connection_info(&conn_id.to_string())
            .await?
            .driver_id?;
        if let Some(d) = engine::driver::registry::get_driver(&driver_id) {
            return Some(d.capability_keys());
        }
        let global = engine::migration::global_init::get_global_db_manager()?;
        let row = global.get_driver(&driver_id).await.ok().flatten()?;
        let text = row.capabilities?;
        // 列里存的是 JSON 字符串数组（`declaration.rs::json_string_array`）；解析失败
        // 说明数据坏了——返回 `None`（退回族默认），不把坏数据当成"什么都不支持"。
        serde_json::from_str(&text).ok()
    }

    pub async fn list_schemas(
        &self,
        conn_id: &str,
        catalog: &str,
    ) -> Result<Vec<String>, CoreError> {
        let db = self.database_for(conn_id, catalog).await?;
        let names = if let Some(browser) = db.as_metadata_browser() {
            let nodes = browser.get_schemas(catalog).await?;
            nodes.into_iter().map(|n| n.name).collect::<Vec<_>>()
        } else {
            db.list_schemas(catalog).await?
        };
        // 环境策略的 schema 白/黑名单在此生效（原型 ⑨ Tab2）：导航树看不到被隐藏的 schema，
        // 也就不会再去列表 / 抓手（比「列出后再隐藏」更省连接与查询）。
        let policies = self.policies_for(conn_id).await;
        Ok(names
            .into_iter()
            .filter(|name| policies.schema_visible(name))
            .collect())
    }

    /// 当前连接的解算后策略（连接级 `policy_overrides` 优先于环境；未绑定环境 = 全放行）。
    async fn policies_for(
        &self,
        conn_id: &str,
    ) -> engine::services::policy_guard::ResolvedPolicies {
        let info = self.manager.get_connection_info(&conn_id.to_string()).await;
        engine::services::policy_guard::resolve_for_connection(
            info.as_ref().and_then(|i| i.environment_id.as_deref()),
            info.as_ref().and_then(|i| i.advanced_options.as_deref()),
        )
        .await
    }

    /// 在能访问该 catalog 的连接上执行一条只读查询（表数据预览用）。
    ///
    /// 与 `database_for` 同一套 catalog 展开逻辑：PostgreSQL 跨库会换到目标库的连接，
    /// SQLite / DuckDB 直接用主连接。调用方负责 SQL 生成（标识符引号转义见
    /// [`crate::nav::dialect_of`] 的 `quote_ident`）。
    pub async fn execute_query(
        &self,
        conn_id: &str,
        catalog: &str,
        sql: &str,
    ) -> Result<shared::models::QueryResult, CoreError> {
        let db = self.database_for(conn_id, catalog).await?;
        db.query(sql).await
    }

    /// 列举表 / 视图。
    ///
    /// 浏览器与回退返回**同一套结构对象**（`NodeInfo`），所以这里是纯转发——
    /// 2026-09-19 之前两边各一套类型，中间要写一遍丢掉字段的映射。
    pub async fn list_tables(
        &self,
        conn_id: &str,
        catalog: &str,
        schema: &str,
    ) -> Result<Vec<NodeInfo>, CoreError> {
        let db = self.database_for(conn_id, catalog).await?;
        if let Some(browser) = db.as_metadata_browser() {
            return browser.get_tables(catalog, schema).await;
        }
        db.list_tables(catalog, schema_arg(schema)).await
    }

    pub async fn list_columns(
        &self,
        conn_id: &str,
        catalog: &str,
        schema: &str,
        table: &str,
    ) -> Result<Vec<ColumnDetail>, CoreError> {
        let db = self.database_for(conn_id, catalog).await?;
        if let Some(browser) = db.as_metadata_browser() {
            let detail = browser.get_table_detail(catalog, schema, table).await?;
            return Ok(detail.columns);
        }
        db.list_columns(catalog, schema_arg(schema), table).await
    }

    /// 批量列（列预热全量化）：网络驱动（sqlx PG/MySQL）复用常驻连接循环列 SQL，
    /// 本地驱动默认实现循环 `list_columns`（无建连成本）。返回按传入表序分组。
    pub async fn list_columns_batch(
        &self,
        conn_id: &str,
        catalog: &str,
        schema: &str,
        tables: &[String],
    ) -> Result<Vec<(String, Vec<ColumnDetail>)>, CoreError> {
        if tables.is_empty() {
            return Ok(vec![]);
        }
        let db = self.database_for(conn_id, catalog).await?;
        db.list_columns_batch(catalog, schema_arg(schema), tables)
            .await
    }

    pub async fn list_indexes(
        &self,
        conn_id: &str,
        catalog: &str,
        schema: &str,
        table: &str,
    ) -> Result<Vec<IndexDetail>, CoreError> {
        let db = self.database_for(conn_id, catalog).await?;
        if let Some(browser) = db.as_metadata_browser() {
            return browser.get_indexes(catalog, schema, table).await;
        }
        db.list_indexes(catalog, schema_arg(schema), table).await
    }

    pub async fn list_constraints(
        &self,
        conn_id: &str,
        catalog: &str,
        schema: &str,
        table: &str,
    ) -> Result<Vec<ConstraintDetail>, CoreError> {
        let db = self.database_for(conn_id, catalog).await?;
        if let Some(browser) = db.as_metadata_browser() {
            return browser.get_constraints(catalog, schema, table).await;
        }
        db.list_constraints(catalog, schema_arg(schema), table)
            .await
    }

    /// 表汇总（索引个数 / 行数估计）。驱动没这条通道时返回 `None`，调用方回退明细计数。
    pub async fn table_facts(
        &self,
        conn_id: &str,
        catalog: &str,
        schema: &str,
        table: &str,
    ) -> Result<Option<TableFacts>, CoreError> {
        let db = self.database_for(conn_id, catalog).await?;
        db.table_facts(catalog, schema_arg(schema), table).await
    }

    pub async fn list_procedures(
        &self,
        conn_id: &str,
        catalog: &str,
        schema: &str,
    ) -> Result<Vec<NodeInfo>, CoreError> {
        let db = self.database_for(conn_id, catalog).await?;
        db.list_procedures(catalog, schema_arg(schema)).await
    }

    pub async fn list_functions(
        &self,
        conn_id: &str,
        catalog: &str,
        schema: &str,
    ) -> Result<Vec<NodeInfo>, CoreError> {
        let db = self.database_for(conn_id, catalog).await?;
        db.list_functions(catalog, schema_arg(schema)).await
    }

    pub async fn list_sequences(
        &self,
        conn_id: &str,
        catalog: &str,
        schema: &str,
    ) -> Result<Vec<NodeInfo>, CoreError> {
        let db = self.database_for(conn_id, catalog).await?;
        if let Some(browser) = db.as_metadata_browser() {
            let nodes = browser.get_sequences(catalog, schema).await?;
            if !nodes.is_empty() {
                return Ok(nodes);
            }
            // 浏览器层返回空：可能是 trait 默认实现（未支持）而非真的没有序列。
            // 回退 `Database::list_sequences`——否则驱动的真实实现会被默认空实现遮蔽
            // （PostgreSQL 即如此，「序列」文件夹永不出现）。
        }
        db.list_sequences(catalog, schema_arg(schema)).await
    }

    pub async fn list_triggers(
        &self,
        conn_id: &str,
        catalog: &str,
        schema: &str,
    ) -> Result<Vec<NodeInfo>, CoreError> {
        let db = self.database_for(conn_id, catalog).await?;
        if let Some(browser) = db.as_metadata_browser() {
            let nodes = browser.get_triggers(catalog, schema).await?;
            if !nodes.is_empty() {
                return Ok(nodes);
            }
            // 同上：回退 `Database::list_triggers`（PostgreSQL 有真实实现，曾被遮蔽）。
        }
        db.list_triggers(catalog, schema_arg(schema)).await
    }

    /// **一次建连批量内省**（DBeaver 会话语义，2026-10-08 根治 prepared 复用挂起）：
    /// 驱动实现用一条**新**连接 + 每类对象各执行一次不同 SQL，用完即弃——对比逐类别
    /// `list_*`（每次 `database_for` + 每次查询建连 + 缓存 scoped 连接上的同 SQL 二次
    /// 执行挂起），一次展开只建一条连接、无任何重复 prepared。
    pub async fn introspect_schema_objects(
        &self,
        conn_id: &str,
        catalog: &str,
        schema: &str,
    ) -> Result<SchemaObjects, CoreError> {
        let db = self.database_for(conn_id, catalog).await?;
        db.introspect_schema_objects(catalog, schema).await
    }

    pub async fn get_routine_source(
        &self,
        conn_id: &str,
        catalog: &str,
        schema: &str,
        name: &str,
        kind: SchemaObjectKind,
    ) -> Result<Option<String>, CoreError> {
        let db = self.database_for(conn_id, catalog).await?;
        db.get_routine_source(catalog, schema_arg(schema), name, kind)
            .await
    }

    /// 取**源版** DDL（该库保存的原文）。
    ///
    /// `None` = 该库给不出来（PostgreSQL 没有 `SHOW CREATE TABLE` 的等价物）——
    /// 由调用方退化成合成（`sql_gen::create_table_ddl`），见 `Database::get_table_ddl`。
    pub async fn get_table_ddl(
        &self,
        conn_id: &str,
        catalog: &str,
        schema: &str,
        table: &str,
    ) -> Result<Option<String>, CoreError> {
        let db = self.database_for(conn_id, catalog).await?;
        db.get_table_ddl(catalog, schema_arg(schema), table).await
    }
}

#[cfg(test)]
mod schema_arg_tests {
    use super::schema_arg;

    /// 空 / 纯空白一律当「没有 schema 层」，否则驱动会把 `` 当字面量去匹配
    /// `TABLE_SCHEMA` → 静默 0 行（真机故障见 `mysql_property_panel.rs`）。
    #[test]
    fn blank_is_none_and_names_pass_through() {
        assert_eq!(schema_arg(""), None);
        assert_eq!(schema_arg("   "), None);
        assert_eq!(schema_arg("postgres"), Some("postgres"));
        assert_eq!(schema_arg(" main "), Some("main"), "保留语义但去掉两侧空白");
    }
}
