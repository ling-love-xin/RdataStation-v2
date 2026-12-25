//! 数据源连接服务（Phase A：DataSourceService）
//!
//! 组合层服务：类型/驱动/认证/网络/环境元数据查询 + 测试连接 + 保存/更新/删除。
//! 持久化走 `GlobalDatabaseManager`（engine persistence），测试走
//! `engine::services::connection_probe`（独立会话，不污染正式连接状态）。
//!
//! ## 落点说明
//! dev-plan 原落点 `crates/connection/src/service.rs` 因依赖方向
//! （engine → connection，connection 不得反向依赖 engine）调整至 workbench，
//! 与遗留 `connection_service.rs`（v1 迁移）同层；领域模型仍在 connection crate。
//!
//! ## 作用域（二选一）
//! - `ConnectionScope::Global`：全局（G_xxx），所有项目可见 / 可引用
//! - `ConnectionScope::Project`：仅项目（P_xxx）
//!
//! 历史 `GP_` 快照已退役：全局连接就是「所有项目可引用」，不再往项目库复制第二份。
//!
//! 写入前做项目路径预检与同名检查（见 `save`），避免半成品落库与静默覆盖。

use connection::model::{
    ConnectionScope, DataSource, DataSourceSaveInput, DeleteResult, TestResult,
};
use engine::persistence::auth_store::AuthConfig;
use engine::persistence::connection_org_store::ConnectionGroup;
use engine::persistence::driver_store::{DataSourceType, Driver};
use engine::persistence::env_store::{Environment, EnvironmentPolicy};
use engine::persistence::global_db::{
    GlobalConnectionSaveInput, GlobalConnectionUpdateInput, GlobalDatabaseManager,
};
use engine::persistence::id_prefix;
use engine::persistence::network_store::NetworkConfig;
use engine::persistence::project_connection_store::{ProjectConnection, ProjectConnectionStore};
use engine::persistence::project_db::ProjectDatabaseManager;
use shared::error::{CoreError, invalid_arg};
use std::sync::Arc;

use super::connection_service::{ConnectionService, ProbeConfigInput};
use super::driver_service::DriverService;

/// 可被连接引用的元数据种类（删除前的引用检查用）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReferenceField {
    AuthConfig,
    NetworkConfig,
    Environment,
}

impl ReferenceField {
    /// 中文名（错误消息用；与 UI 下拉标题一致）。
    fn label(self) -> &'static str {
        match self {
            Self::AuthConfig => "认证配置",
            Self::NetworkConfig => "网络配置",
            Self::Environment => "环境",
        }
    }
}

/// 引用统计（按存储位置拆分，便于错误消息说清范围）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReferenceCount {
    /// 全局库连接（G_ 定义与遗留 conn-）
    pub global: usize,
    /// 当前打开项目的 P_ 连接
    pub project: usize,
    /// 其它已登记项目里命中该元数据的**项目名**（去重；#33：不再漏掉未打开的项目）
    pub other: Vec<String>,
}

impl ReferenceCount {
    pub fn total(&self) -> usize {
        self.global + self.project + self.other.len()
    }
    /// 其它项目数（便捷读法）。
    pub fn other_projects(&self) -> usize {
        self.other.len()
    }
}

/// `network_refs` JSON → 被引用的节点 id（保序；坏 JSON 视为无引用，不阻断删除守卫）。
///
/// **不过滤 `enabled=false`**：与执行侧 [`crate::services::connection_service::parse_network_refs`]
/// 的口径不同——停用行不参与建链，但删除档案仍会改变该连接的行为（重新启用即失效），
/// 所以删除守卫必须看见它们。
fn network_nodes_of(refs_json: Option<&str>) -> Vec<String> {
    use crate::services::connection_service::NetworkRef;
    let Some(raw) = refs_json else {
        return Vec::new();
    };
    if raw.trim().is_empty() {
        return Vec::new();
    }
    serde_json::from_str::<Vec<NetworkRef>>(raw)
        .map(|rows| {
            rows.into_iter()
                .filter(|r| !r.node_id.trim().is_empty())
                .map(|r| r.node_id)
                .collect()
        })
        .unwrap_or_default()
}

/// 两层资源的 `kind` → UI 展示用的网络类型键（管理器类型选项：ssh / proxy / ssl / chain）。
///
/// `socks` 归到 `proxy`：表单里 socks 与 http 共用 `ProxyConfig` 字段组（见 `network_field_specs`）。
fn network_type_of_kind(kind: &str) -> &'static str {
    match kind.trim().to_ascii_lowercase().as_str() {
        "ssh" => "ssh",
        "ssl" => "ssl",
        "http" | "socks" => "proxy",
        "chain" => "chain",
        _ => "proxy",
    }
}

/// 数据源连接服务（无状态组合，持全局库单例）。
pub struct DataSourceService {
    global_db: &'static GlobalDatabaseManager,
    drivers: DriverService,
    /// Secret 落盘目录；`None` = 按连接归属决定（项目 → `{项目}/.RSmeta/secrets/engine`，
    /// 无项目 + `G_` → `{system}/secrets`；引擎读的同一处，测试可注入）。
    secret_dir: Option<std::path::PathBuf>,
}

impl DataSourceService {
    /// 创建服务实例（`global_db` 取自全局初始化单例）。
    pub fn new(global_db: &'static GlobalDatabaseManager) -> Self {
        Self {
            global_db,
            drivers: DriverService::new(global_db),
            secret_dir: None,
        }
    }

    /// 全局单例便捷构造（应用启动后调用）。
    pub fn global() -> Result<Self, CoreError> {
        let db = engine::migration::global_init::get_global_db_manager().ok_or_else(|| {
            CoreError::common(shared::error::CommonError::General(
                "Global database manager not initialized".to_string(),
            ))
        })?;
        Ok(Self::new(db))
    }

    /// 指定 Secret 落盘目录（测试 / 多环境注入；不设则用 `{system}/secrets`）。
    ///
    /// 产品路径**不应**设置：分析引擎的 `secret_directory` 全进程一个值，
    /// 写到处别的目录引擎读不到（注册成功、挂载说找不到凭据）。
    pub fn with_secret_dir(mut self, dir: impl Into<std::path::PathBuf>) -> Self {
        self.secret_dir = Some(dir.into());
        self
    }

    /// Secret 注册（能力门控）：有注入目录走注入目录，否则走作用域目录。
    fn register_secret(
        &self,
        scope: Option<super::secret_integration::SecretScope>,
        conn_id: &str,
        db_type: &str,
        url: &str,
    ) {
        match self.secret_dir.as_deref() {
            Some(dir) => super::secret_integration::ensure_secret_registered_gated_in_dir(
                dir, conn_id, db_type, url,
            ),
            None => super::secret_integration::ensure_secret_registered_gated(
                scope, conn_id, db_type, url,
            ),
        }
    }

    /// Secret 注销：有注入目录走注入目录，否则走作用域目录。
    fn unregister_secret(
        &self,
        scope: Option<super::secret_integration::SecretScope>,
        conn_id: &str,
    ) -> bool {
        match self.secret_dir.as_deref() {
            Some(dir) => {
                super::secret_integration::remove_connection_secret_in_dir(dir, conn_id)
            }
            None => super::secret_integration::remove_connection_secret_at(scope, conn_id),
        }
    }

    // ==================== 元数据查询 ====================

    /// 数据源类型目录（关系型/文件型/NoSQL…）
    pub async fn list_data_source_types(&self) -> Result<Vec<DataSourceType>, CoreError> {
        self.drivers.get_data_source_types().await
    }

    /// 全部驱动定义
    pub async fn list_drivers(&self) -> Result<Vec<Driver>, CoreError> {
        self.drivers.get_available_drivers().await
    }

    /// 驱动「来源 + 最近同步」（D8d / A-8 的前置数据）
    ///
    /// 来源不另建表：`driver_operations` 里 `action=declare_sync` 的行就记着
    /// 「这条驱动声明是谁写的、什么时候写的」——`plugin_id` 为空 = 内核内置，
    /// 有值 = 该插件贡献。取每个驱动**最新**一条（表里按时间倒序）。
    ///
    /// 读不到（表还没建 / global.db 起不来）就返回空表：界面上说「未同步」，
    /// 比编一个来源出来诚实。
    pub async fn driver_sources(
        &self,
    ) -> Result<Vec<engine::persistence::driver_operation_store::DriverOperationRow>, CoreError>
    {
        const DECLARE_ROWS: usize = 300;
        use engine::persistence::driver_operation_store::{list_operations, DriverOperationFilter};

        let conn = self.global_db.sqlite_pool().acquire().await?;
        let conn_ref = conn.inner()?;
        list_operations(
            conn_ref,
            &DriverOperationFilter {
                action: Some("declare_sync".to_string()),
                limit: Some(DECLARE_ROWS),
                ..Default::default()
            },
        )
    }

    /// 按类型列出驱动
    pub async fn list_drivers_by_type(&self, type_id: &str) -> Result<Vec<Driver>, CoreError> {
        self.global_db.get_drivers_by_type(type_id).await
    }

    /// 认证配置列表（**UI 列表专用**：`auth_data` 一律置空）。
    ///
    /// 存储层 `list_auth_configs` 会解密后返回明文（供内部凭据注入用），但列表
    /// ——下拉选项 / 管理器行——只需要 id / name / auth_type；把明文带进 UI 内存
    /// 属于无谓的凭据暴露面（原型 §3.6「列表脱敏」）。需回填字段时走
    /// [`Self::auth_config_detail_by_name`]（单条、显式、仅在编辑时）。
    pub async fn list_auth_configs(&self) -> Result<Vec<AuthConfig>, CoreError> {
        let mut list = self.global_db.list_auth_configs(None).await?;
        for a in &mut list {
            a.auth_data.clear();
        }
        Ok(list)
    }

    /// 按名称读取认证配置的**解密后** `auth_data`（管理器编辑回填用）。
    ///
    /// 列表接口在服务层已把凭据置空，回填必须走这里：
    /// 按名称查 ID → `get_auth_config` → `decrypt_auth_data`。
    ///
    /// 返回 `(auth_type, auth_data JSON)`；档案不存在 → `Ok(None)`，解密失败 → `Err`。
    pub async fn auth_config_detail_by_name(
        &self,
        name: &str,
    ) -> Result<Option<(String, String)>, CoreError> {
        let items = self.global_db.list_auth_configs(None).await?;
        let Some(id) = items
            .iter()
            .find(|a| a.name.as_deref() == Some(name))
            .map(|a| a.id.clone())
        else {
            return Ok(None);
        };
        let Some(cfg) = self.global_db.get_auth_config(&id).await? else {
            return Ok(None);
        };
        let data = engine::persistence::auth_store::decrypt_auth_data(&cfg.auth_data)?;
        Ok(Some((cfg.auth_type, data)))
    }

    /// 网络配置列表（**UI 列表 / 下拉专用**：`config` 一律置空）。
    ///
    /// 存储层读路径会解密 `config`（连接解析需要明文），但列表消费方（下拉选项 /
    /// 管理器行 / 名称匹配）只需要 id / name / type——明文凭据不进 UI 内存（原型 §3.6）。
    /// 需回填字段时走 [`Self::network_config_detail_by_name`]。
    pub async fn list_network_configs(&self) -> Result<Vec<NetworkConfig>, CoreError> {
        // 两层模型优先：资源 / 链与旧表**同 id** 时只保留两层那条（迁移是 1:1 沿用 id，
        // 展示两份等于同一个档案出现两次）。
        let mut nodes: Vec<NetworkConfig> = Vec::new();
        if let Ok(pool_conn) = self.global_db.sqlite_pool().acquire().await
            && let Ok(conn) = pool_conn.inner() {
                use engine::persistence::network_two_layer as tl;
                if let Ok(resources) = tl::list_resources(conn, None) {
                    for r in resources {
                        nodes.push(NetworkConfig {
                            id: r.id,
                            name: Some(r.name),
                            network_type: network_type_of_kind(&r.kind).to_string(),
                            config: String::new(),
                            auth_config_id: r.auth_config_id,
                            origin: r.origin,
                            source_id: r.source_id,
                            snapshot_at: r.snapshot_at,
                            created_at: r.created_at,
                            updated_at: r.updated_at,
                        });
                    }
                }
                if let Ok(chains) = tl::list_chains(conn) {
                    for c in chains {
                        nodes.push(NetworkConfig {
                            id: c.id,
                            name: Some(c.name),
                            network_type: "chain".to_string(),
                            config: String::new(),
                            auth_config_id: None,
                            origin: c.origin,
                            source_id: c.source_id,
                            snapshot_at: c.snapshot_at,
                            created_at: c.created_at,
                            updated_at: c.updated_at,
                        });
                    }
                }
            }
        let node_ids: Vec<String> = nodes.iter().map(|n| n.id.clone()).collect();
        let mut list = self.global_db.list_network_configs(None).await?;
        list.retain(|n| !node_ids.contains(&n.id));
        list.append(&mut nodes);
        for n in &mut list {
            n.config.clear();
        }
        Ok(list)
    }

    /// 网络资源候选（UI 选跳用）：只带展示字段，**不带 `props`**（里面有凭据）。
    ///
    /// 返回 `(id, name, kind, host, port)`，按名称排序。
    pub async fn list_net_resource_summaries(
        &self,
    ) -> Result<Vec<(String, String, String, String, i64)>, CoreError> {
        let pool_conn = self.global_db.sqlite_pool().acquire().await?;
        let conn = pool_conn.inner()?;
        use engine::persistence::network_two_layer as tl;
        let mut list: Vec<(String, String, String, String, i64)> = tl::list_resources(conn, None)?
            .into_iter()
            .map(|r| (r.id, r.name, r.kind, r.host, r.port))
            .collect();
        list.sort_by(|a, b| a.1.cmp(&b.1));
        Ok(list)
    }

    /// 链的**有序跳 id**（设计上 `chains.hops` 就是有序 id 数组）。
    pub async fn chain_hop_ids(&self, chain_id: &str) -> Result<Vec<String>, CoreError> {
        let pool_conn = self.global_db.sqlite_pool().acquire().await?;
        let conn = pool_conn.inner()?;
        use engine::persistence::network_two_layer as tl;
        Ok(tl::get_chain(conn, chain_id)?
            .map(|c| tl::chain_hop_ids(&c))
            .unwrap_or_default())
    }

    /// 改写链的跳（顺序 = 数组顺序）。只改 `hops`，名称 / 归属 / 超时原样保留。
    pub async fn set_chain_hops(&self, chain_id: &str, hops: &[String]) -> Result<(), CoreError> {
        let pool_conn = self.global_db.sqlite_pool().acquire().await?;
        let conn = pool_conn.inner()?;
        use engine::persistence::network_two_layer as tl;
        let Some(mut chain) = tl::get_chain(conn, chain_id)? else {
            return Err(CoreError::from(format!("链「{chain_id}」不存在")));
        };
        chain.hops = serde_json::to_string(hops)
            .map_err(|e| CoreError::from(format!("序列化链跳失败: {e}")))?;
        tl::update_chain(conn, &chain)
    }

    /// 按名称读取网络档案的**解密后** `config`（管理器编辑回填用）。
    ///
    /// 与 `auth_config_detail_by_name` 同款：列表接口在服务层已脱敏（`config` 置空），
    /// 回填必须走这里。返回 `(network_type, config JSON)`；不存在 → `Ok(None)`。
    ///
    /// 两层模型优先：链 → `("chain", 展开后的 hop 数组)`；资源 → `(展示类型, props)`；
    /// 都未命中才回落旧 `network_configs`。
    pub async fn network_config_detail_by_name(
        &self,
        name: &str,
    ) -> Result<Option<(String, String)>, CoreError> {
        if let Ok(pool_conn) = self.global_db.sqlite_pool().acquire().await
            && let Ok(conn) = pool_conn.inner() {
                use engine::persistence::network_two_layer as tl;
                if let Ok(Some(chain)) = tl::chain_by_name(conn, name) {
                    let cfg = tl::expand_chain_config(conn, &chain.id)?
                        .unwrap_or_else(|| "[]".to_string());
                    return Ok(Some(("chain".to_string(), cfg)));
                }
                if let Ok(Some(r)) = tl::resource_by_name(conn, name) {
                    return Ok(Some((network_type_of_kind(&r.kind).to_string(), r.props)));
                }
            }
        let items = self.global_db.list_network_configs(None).await?;
        let Some(id) = items
            .iter()
            .find(|n| n.name.as_deref() == Some(name))
            .map(|n| n.id.clone())
        else {
            return Ok(None);
        };
        // 单条读路径同样解密（存储层保证）
        let Some(cfg) = self.global_db.get_network_config(&id).await? else {
            return Ok(None);
        };
        Ok(Some((cfg.network_type, cfg.config)))
    }

    /// 按名称找两层节点的 id（删除守卫要 id；资源 / 链 / 旧表同名行都查）。
    pub async fn network_node_id_by_name(&self, name: &str) -> Result<Option<String>, CoreError> {
        if let Ok(pool_conn) = self.global_db.sqlite_pool().acquire().await
            && let Ok(conn) = pool_conn.inner() {
                use engine::persistence::network_two_layer as tl;
                if let Ok(Some(chain)) = tl::chain_by_name(conn, name) {
                    return Ok(Some(chain.id));
                }
                if let Ok(Some(r)) = tl::resource_by_name(conn, name) {
                    return Ok(Some(r.id));
                }
            }
        Ok(self
            .global_db
            .list_network_configs(None)
            .await?
            .iter()
            .find(|n| n.name.as_deref() == Some(name))
            .map(|n| n.id.clone()))
    }

    /// 保存网络节点到两层模型（链 → `chains`；单跳 → `net_resources`）。
    ///
    /// 编辑时按 `existing_name` 找既有节点，**沿用其 id**（连接上的引用不变）；
    /// 旧表里的同名档案也会被「接管」（资源沿用旧 id），避免出现两条同义记录。
    /// 返回最终节点 id。
    pub async fn save_network_node(
        &self,
        existing_name: Option<&str>,
        name: &str,
        type_key: &str,
        config: &str,
    ) -> Result<String, CoreError> {
        // C5e：写库前跑一遍层序硬约束（代理在隧道外 / 同类至多一个 / 转发在注入前 /
        // host 非空）。此前只在字段层校验，写反的链能存进库，要到建连时才炸——
        // 失败点离用户拖动字段的位置太远。
        crate::services::network_layers::validate_network_node_layers(type_key, config)
            .map_err(|msg| invalid_arg("network_layers", msg))?;
        use engine::persistence::network_two_layer as tl;
        let pool_conn = self
            .global_db
            .sqlite_pool()
            .acquire()
            .await
            .map_err(|e| invalid_arg("network_pool", format!("全局库连接不可用: {e}")))?;
        let conn = pool_conn
            .inner()
            .map_err(|e| invalid_arg("network_pool", format!("全局库连接不可用: {e}")))?;
        let lookup = existing_name.unwrap_or(name);
        let t = type_key.trim().to_ascii_lowercase();
        if t == "chain" {
            let existing_id = tl::chain_by_name(conn, lookup)?.map(|c| c.id);
            return tl::upsert_chain_from_config(conn, existing_id.as_deref(), name, config);
        }
        let Some(kind) = tl::legacy_kind_of(&t) else {
            return Err(invalid_arg(
                "network_type",
                format!("无法识别的网络类型「{type_key}」"),
            ));
        };
        let existing_meta = tl::resource_by_name(conn, lookup)?.map(|r| (r.id, r.kind));
        let mut existing_id = existing_meta.as_ref().map(|(id, _)| id.clone());
        // 展示类型把 http 与 socks 都归到 `proxy`（表单共用 ProxyConfig 字段），
        // 编辑既有 socks 资源时**沿用它的 kind**，否则一次编辑会把它悄悄改成 http。
        let kind = match existing_meta.as_ref().map(|(_, k)| k.as_str()) {
            Some(k) if k == "socks" || k == "ssh" || k == "ssl" || k == "http" => k,
            _ => kind,
        };
        if existing_id.is_none() {
            // 旧表同名行：接管其 id（该 id 可能已被连接引用，换 id 会断开引用）
            existing_id = self
                .global_db
                .list_network_configs(None)
                .await?
                .iter()
                .find(|n| n.name.as_deref() == Some(lookup))
                .map(|n| n.id.clone());
        }
        tl::upsert_resource_from_config(conn, existing_id.as_deref(), name, kind, config)
    }

    /// 按名称删除网络节点（两层与旧表同名行一并删；返回是否删到了东西）。
    pub async fn delete_network_node(&self, name: &str) -> Result<bool, CoreError> {
        use engine::persistence::network_two_layer as tl;
        let mut deleted = false;
        {
            let pool_conn = self
                .global_db
                .sqlite_pool()
                .acquire()
                .await
                .map_err(|e| invalid_arg("network_pool", format!("全局库连接不可用: {e}")))?;
            let conn = pool_conn
                .inner()
                .map_err(|e| invalid_arg("network_pool", format!("全局库连接不可用: {e}")))?;
            if let Some(chain) = tl::chain_by_name(conn, name)? {
                tl::delete_chain(conn, &chain.id)?;
                deleted = true;
            }
            if let Some(r) = tl::resource_by_name(conn, name)? {
                tl::delete_resource(conn, &r.id)?;
                deleted = true;
            }
        }
        // 旧表同名行（连接可能仍指向它，但同名即同义，一并清掉）
        if let Some(id) = self
            .global_db
            .list_network_configs(None)
            .await?
            .iter()
            .find(|n| n.name.as_deref() == Some(name))
            .map(|n| n.id.clone())
        {
            self.global_db.delete_network_config(&id).await?;
            deleted = true;
        }
        Ok(deleted)
    }

    /// 环境列表
    pub async fn list_environments(&self) -> Result<Vec<Environment>, CoreError> {
        self.global_db.list_environments().await
    }

    /// 按环境名列出其策略（数据源：`environment_policies`；环境不存在 → 空列表）。
    ///
    /// 供高级 Tab「策略覆盖」勾选与连接对话框的降级展示——**UI 不自造策略清单**。
    pub async fn list_environment_policies_by_name(
        &self,
        env_name: &str,
    ) -> Result<Vec<EnvironmentPolicy>, CoreError> {
        let envs = self.global_db.list_environments().await?;
        let Some(env) = envs.into_iter().find(|e| e.name == env_name) else {
            return Ok(Vec::new());
        };
        self.global_db.list_environment_policies(&env.id).await
    }

    // ==================== 元数据引用计数（删除守卫） ====================

    /// 统计引用某一元数据的连接数（批量；批量查询避免逐条扫库）。
    ///
    /// 范围：全局库全部连接 + 当前打开项目 + **名册里的其它项目**（#33：删除守卫不再漏掉
    /// 已关闭的项目；每个项目库打开一次，项目数通常个位数）。每条档案只被计入
    /// 「其它项目」一次（记项目名，不重复），便于错误消息直接列出项目。
    /// 读路径全程 `is_project_root` 过滤，不会建目录。
    pub async fn count_references_batch(
        &self,
        field: ReferenceField,
        ids: &[String],
        project_path: Option<&str>,
    ) -> std::collections::HashMap<String, ReferenceCount> {
        let mut map: std::collections::HashMap<String, ReferenceCount> = ids
            .iter()
            .filter(|id| !id.trim().is_empty())
            .map(|id| (id.clone(), ReferenceCount::default()))
            .collect();
        if map.is_empty() {
            return map;
        }

        if let Ok(list) = self.global_db.get_global_connections(None, None).await {
            for c in &list {
                match field {
                    ReferenceField::AuthConfig => {
                        if let Some(id) = c.auth_config_id.as_deref()
                            && let Some(entry) = map.get_mut(id) {
                                entry.global += 1;
                            }
                    }
                    // 决策 #136：只认有序 `network_refs`（旧单值列不再参与建链，也不再计数）。
                    ReferenceField::NetworkConfig => {
                        for node in network_nodes_of(c.network_refs.as_deref()) {
                            if let Some(entry) = map.get_mut(&node) {
                                entry.global += 1;
                            }
                        }
                    }
                    ReferenceField::Environment => {
                        if let Some(id) = c.environment_id.as_deref()
                            && let Some(entry) = map.get_mut(id) {
                                entry.global += 1;
                            }
                    }
                }
            }
        }

        // 两层模型：资源被**链**的 hop 引用（删除守卫必须看见，否则删掉后整条链失效）。
        if matches!(field, ReferenceField::NetworkConfig) {
            use engine::persistence::network_two_layer as tl;
            if let Ok(pool_conn) = self.global_db.sqlite_pool().acquire().await
                && let Ok(conn) = pool_conn.inner()
                    && let Ok(chains) = tl::list_chains(conn) {
                        for c in chains {
                            for hop in tl::chain_hop_ids(&c) {
                                if let Some(entry) = map.get_mut(&hop) {
                                    entry.global += 1;
                                }
                            }
                        }
                    }
        }

        // 项目侧：当前打开项目 + **名册里的其它项目**（#33：删除守卫不再漏掉已关闭项目；
        // 路径逐一 `is_project_root` 过，读路径不建目录）
        let mut roots: Vec<(String, String, bool)> = Vec::new(); // (root, 显示名, 是否当前项目)
        if let Some(path) = project_path.filter(|p| !p.trim().is_empty() && is_project_root(p)) {
            roots.push((path.to_string(), project_display_name(path), true));
        }
        if let Ok(projects) = self.global_db.get_all_projects().await {
            for p in projects {
                let path = p.path.trim().to_string();
                if path.is_empty() || roots.iter().any(|(r, _, _)| r == &path) {
                    continue;
                }
                if !is_project_root(&path) {
                    continue;
                }
                let name = if p.name.trim().is_empty() {
                    project_display_name(&path)
                } else {
                    p.name.clone()
                };
                roots.push((path, name, false));
            }
        }

        for (root, name, is_current) in roots {
            let Ok(store) = open_project_store(&root).await else {
                continue;
            };
            let Ok(rows) = store.get_all_connections().await else {
                continue;
            };
            // 本库命中的元数据 id（先收集再改 map，避免借用冲突）
            let mut hit_ids: Vec<String> = Vec::new();
            for c in &rows {
                match field {
                    ReferenceField::AuthConfig => {
                        if let Some(id) = c.auth_config_id.as_deref()
                            && map.contains_key(id) {
                                hit_ids.push(id.to_string());
                            }
                    }
                    // 决策 #136：一条连接可引用多个节点，逐行计数（停用行也计数——
                    // 删除档案仍会改变该连接的行为）。
                    ReferenceField::NetworkConfig => {
                        for node in network_nodes_of(c.network_refs.as_deref()) {
                            if map.contains_key(&node) {
                                hit_ids.push(node);
                            }
                        }
                    }
                    ReferenceField::Environment => {
                        if let Some(id) = c.environment_id.as_deref()
                            && map.contains_key(id) {
                                hit_ids.push(id.to_string());
                            }
                    }
                }
            }
            for id in hit_ids {
                if let Some(entry) = map.get_mut(&id) {
                    if is_current {
                        entry.project += 1;
                    } else if !entry.other.iter().any(|n| n == &name) {
                        entry.other.push(name.clone());
                    }
                }
            }
        }

        map
    }

    /// 单个元数据的引用计数（单条便捷入口）。
    pub async fn count_references(
        &self,
        field: ReferenceField,
        id: &str,
        project_path: Option<&str>,
    ) -> ReferenceCount {
        self.count_references_batch(field, &[id.to_string()], project_path)
            .await
            .remove(id)
            .unwrap_or_default()
    }

    /// 删除前的引用守卫（原型 §3.6：「被引用的配置不可删除」）。
    ///
    /// 返回 `Err` 时消息已包含「引用数 + 范围（全局 / 当前项目 / 其它项目名）」，UI 直接展示即可。
    pub async fn ensure_no_references(
        &self,
        field: ReferenceField,
        id: &str,
        display_name: &str,
        project_path: Option<&str>,
    ) -> Result<(), CoreError> {
        let count = self.count_references(field, id, project_path).await;
        if count.total() == 0 {
            return Ok(());
        }
        let mut parts: Vec<String> = Vec::new();
        if count.global > 0 {
            parts.push(format!("全局 {} 条", count.global));
        }
        if count.project > 0 {
            parts.push(format!("当前项目 {} 条", count.project));
        }
        if !count.other.is_empty() {
            let names = if count.other.len() > 3 {
                format!(
                    "{} 等 {} 个项目",
                    count.other[..3].join("、"),
                    count.other.len()
                )
            } else {
                count.other.join("、")
            };
            parts.push(format!("其它项目 {} 条（{}）", count.other.len(), names));
        }
        Err(CoreError::common(shared::error::CommonError::General(
            format!(
                "{}{}正被 {} 连接引用，不能删除；请先修改或删除这些连接（统计范围：全局库 + 已登记项目库）",
                field.label(),
                if display_name.trim().is_empty() {
                    String::new()
                } else {
                    format!("「{}」", display_name.trim())
                },
                parts.join("、")
            ),
        )))
    }

    // ==================== 组织元数据（标签 / 分组） ====================

    /// 项目可见分组（项目级能力；未打开项目返回空列表）。
    pub fn list_groups(&self, project_path: Option<&str>) -> Vec<ConnectionGroup> {
        open_org_store(self.global_db, project_path)
            .map(|store| store.list_groups())
            .unwrap_or_default()
    }

    /// 本项目已有标签名（按使用次数降序；供 Header 标签加号的「选择已有标签」列表）。
    ///
    /// 与新建数据源/连接保存写的是同一张 `connection_tags`，所以这里列出的就是导航侧
    /// 检索用的那批标签——不是另立一份字典。
    pub fn list_tag_names(&self, project_path: Option<&str>) -> Vec<String> {
        open_org_store(self.global_db, project_path)
            .map(|store| {
                store
                    .list_all_tags()
                    .into_iter()
                    .map(|(name, _)| name)
                    .collect()
            })
            .unwrap_or_default()
    }

    /// 新建分组（项目级；未打开项目 → Err，分组只存在于项目库）。
    ///
    /// 与导航侧分组管理同一存储（`ConnectionOrgStore`）：对话框内新建的分组
    /// 导航栏立即可见（#7 闭环）。返回新分组 id，目录刷新由调用方负责。
    pub fn create_group(
        &self,
        name: &str,
        description: &str,
        project_path: Option<&str>,
    ) -> Result<String, CoreError> {
        let store = open_org_store(self.global_db, project_path)?;
        let id = id_prefix::generate_pid("grp");
        store.create_group(&id, name, (!description.is_empty()).then_some(description))?;
        Ok(id)
    }

    /// 某连接所属分组 id（项目级；未打开项目返回空）。
    pub fn groups_of(&self, conn_id: &str, project_path: Option<&str>) -> Vec<String> {
        open_org_store(self.global_db, project_path)
            .map(|store| store.list_groups_for_connection(conn_id))
            .unwrap_or_default()
    }

    /// 同步连接分组（**替换语义**：以 UI 勾选为准；分组为项目级能力，全局库 / 未打开项目时为 no-op）。
    ///
    /// 与标签同步（`sync_connection_tags`）同策略：失败不阻断连接保存。区别是**不再静默**——
    /// 返回 `Err` 让调用方把结果行降级为 warning 级说明（#28）：“已保存，但分组未同步”。
    pub fn set_connection_groups(
        &self,
        conn_id: &str,
        group_ids: &[String],
        project_path: Option<&str>,
    ) -> Result<(), CoreError> {
        let result = open_org_store(self.global_db, project_path)
            .and_then(|store| store.set_connection_groups(conn_id, group_ids));
        match &result {
            Ok(()) => tracing::debug!(
                target: "data_source_service",
                conn_id,
                count = group_ids.len(),
                "连接分组已同步"
            ),
            Err(e) => tracing::warn!(
                target: "data_source_service",
                conn_id,
                error = %e,
                "连接分组同步失败（不影响连接保存，已由调用方告知用户）"
            ),
        }
        result
    }

    // ==================== 连接 CRUD ====================

    /// 列出全部数据源（global_connections 回读 → 领域模型）。
    pub async fn list(&self) -> Result<Vec<DataSource>, CoreError> {
        let infos = self.global_db.get_global_connections(None, None).await?;
        let mut items: Vec<DataSource> = infos.into_iter().map(map_info_to_data_source).collect();
        // #31：标签读取**只认权威表**（行内 JSON 不再作为来源，见 `overlay_authoritative_tags`）。
        self.overlay_authoritative_tags(&mut items, None);
        Ok(items)
    }

    /// 标签读取叠加（#31）：**`connection_tags` 是唯一权威**。
    ///
    /// 语义：表里有该连接的记录 → 用表；表里没有 → 该连接**没有标签**（含“被清空”）。
    /// 行内 `tags` JSON 只作写入侧的**兼容投影**（v1 数据形态 / 导出），读取不再回退到它——
    /// 存量数据由启动时的回填迁移（`connection_org_store::backfill_{all,project}_connection_tags`，
    /// 决策 #89）保证进表。仅当权威表**根本打不开**（库缺 / 文件损坏）时，降级保留投影并告警。
    fn overlay_authoritative_tags(&self, items: &mut [DataSource], project_path: Option<&str>) {
        let store = match open_org_store(self.global_db, project_path) {
            Ok(store) => store,
            Err(e) => {
                tracing::warn!(
                    target: "data_source_service",
                    error = %e,
                    "标签权威表不可用：本次读取使用连接行 JSON 投影（降级）"
                );
                return;
            }
        };
        let mut by_conn: std::collections::HashMap<String, Vec<String>> =
            std::collections::HashMap::new();
        for (conn_id, tag) in store.list_tag_pairs() {
            by_conn.entry(conn_id).or_default().push(tag);
        }
        for ds in items.iter_mut() {
            // 表里无记录 = 无标签（**不**回退行内 JSON）：清空过的连接不会被旧投影复活。
            ds.tags = by_conn
                .get(&ds.id)
                .and_then(|tags| serde_json::to_string(tags).ok());
        }
    }

    /// 按 ID 读取**全局侧**数据源（只查 `global_connections`）。
    ///
    /// 项目侧连接（`P_`）请用 [`Self::get_with_project`]；重命名为 `get_global` 是
    /// 为了在调用点就能看出“只查全局库”这个前提（历史上有两处因此踩坑：对话框编辑回读、
    /// 导航树「连接」入口）。
    pub async fn get_global(&self, conn_id: &str) -> Result<Option<DataSource>, CoreError> {
        Ok(self.list().await?.into_iter().find(|ds| ds.id == conn_id))
    }

    /// 按 ID 读取数据源（按 ID 前缀路由到全局库 / 项目库）。
    ///
    /// 项目侧连接（`P_` 快照）只存在项目库里，`get` 查不到；编辑回读 / 详情
    /// 必须走本方法并带项目根，否则表现为“点编辑后字段全空”。未打开项目（无项目根）
    /// 时项目侧返回 `None`（不报错，由 UI 降级）。
    pub async fn get_with_project(
        &self,
        conn_id: &str,
        project_path: Option<&str>,
    ) -> Result<Option<DataSource>, CoreError> {
        if id_prefix::uses_project_storage(conn_id) {
            let Some(path) = project_path.filter(|p| !p.trim().is_empty()) else {
                return Ok(None);
            };
            // 读路径也预检：不合法（非项目根）时直接降级为空，**绝不建目录**。
            if !is_project_root(path) {
                tracing::warn!(
                    target: "data_source_service",
                    conn_id = %conn_id,
                    project_path = %path,
                    "项目路径不是项目根（缺 .RSmeta）：项目侧回读降级为空"
                );
                return Ok(None);
            }
            let store = open_project_store(path).await?;
            let row = store.get_connection(conn_id).await?;
            let mut items: Vec<DataSource> = row
                .into_iter()
                .map(map_project_connection_to_data_source)
                .collect();
            // #31：项目侧标签同样以项目库的 `connection_tags` 为准。
            self.overlay_authoritative_tags(&mut items, Some(path));
            return Ok(items.pop());
        }
        self.get_global(conn_id).await
    }

    /// 保存新连接（全局：G_ 前缀；凭据由 engine 侧 AES-256-GCM 加密落库）。
    ///
    /// 返回生成的连接 ID。保存成功后联动注册 DuckDB Secret（联邦加速，失败仅告警）。
    ///
    /// 作用域落库：Global → global_connections（G_，所有项目可见）；Project → 项目库（P_）。
    /// `project_path` 在项目作用域下必需（项目根目录，内含 .RSmeta/project.db）。
    pub async fn save(
        &self,
        input: &DataSourceSaveInput,
        project_path: Option<&str>,
    ) -> Result<String, CoreError> {
        let url = build_effective_url(input);
        let global_side = input.scope.includes_global();
        let project_side = input.scope.includes_project();

        // 项目侧预检：路径无效时提前失败，避免“全局已写入、项目失败”的半成品，
        // 也避免 `open` 顺手 `create_dir_all(.RSmeta)` 造出假的“项目骨架”。
        let project_store = if project_side {
            let Some(path) = project_path.filter(|p| !p.trim().is_empty()) else {
                return Err(CoreError::common(shared::error::CommonError::General(
                    "未打开项目：项目作用域需要项目路径（.RSmeta）".to_string(),
                )));
            };
            ensure_project_root(path)?;
            Some((path.to_string(), open_project_store(path).await?))
        } else {
            None
        };

        // 全局侧：同名检查 + 落库（G_ 为确定性 ID，同名会静默覆盖）。
        let global_id = if global_side {
            self.ensure_name_available(&input.name, None).await?;
            let conn_id = id_prefix::generate_gid("conn", &input.name);
            self.global_db
                .save_global_connection(GlobalConnectionSaveInput {
                    conn_id: &conn_id,
                    name: &input.name,
                    db_type: &input.db_type,
                    url: &url,
                    username: input.username.as_deref(),
                    password: input.password.as_deref(),
                    tags: input.tags.as_deref(),
                    server_version: None,
                    description: input.description.as_deref(),
                    driver_id: input.driver_id.as_deref(),
                    environment_id: input.environment_id.as_deref(),
                    auth_config_id: input.auth_config_id.as_deref(),
                    auth_method: input.auth_method.as_deref(),
                    network_config_id: input.network_config_id.as_deref(),
                    network_refs: input.network_refs.as_deref(),
                    options: input.options.as_deref(),
                    driver_properties: input.driver_properties.as_deref(),
                    advanced_options: input.advanced_options.as_deref(),
                    metadata_path: input.metadata_path.as_deref(),
                    schema_name: input.schema_name.as_deref(),
                    save_password: input.save_password.unwrap_or(true),
                })
                .await?;
            // Secret 联动：门控注册（2026-11-27 起只按能力：有对应 DuckDB 扩展就注册；
            // 全局连接无项目归属 → 系统作用域；失败仅告警，不影响连接）。
            self.register_secret(
                Some(super::secret_integration::SecretScope::System),
                &conn_id,
                &input.db_type,
                &url,
            );
            // 标签同步到连接组织存储（connection_tags 为权威检索源；JSON 字段保留兼容）。
            sync_connection_tags(self.global_db, &conn_id, input.tags.as_deref(), None);
            // 指纹接线：登记身份指纹（同一物理库多连接域内共享缓存）。
            register_identity_fp(
                &conn_id,
                &input.db_type,
                &url,
                input.username.as_deref(),
                input.schema_name.as_deref(),
            );
            Some(conn_id)
        } else {
            None
        };

        // 项目侧：P_ 本地连接（GP_ 快照已退役，项目侧不再保存全局副本）。
        if let Some((path, store)) = project_store {
            let pid = id_prefix::generate_pid("conn");
            let proj = project_connection_from_input(
                &pid,
                input,
                &url,
                std::path::Path::new(&path),
            )?;
            store.create_connection(&proj).await?;
            sync_connection_tags(self.global_db, &pid, input.tags.as_deref(), Some(&path));
            // Secret 联动（项目侧补齐）：只按能力门控——有对应扩展才注册，
            // 作用域为**项目**（目录 `{项目}/.RSmeta/secrets/engine`）。
            let scope = super::secret_integration::secret_scope_for(&pid, Some(&path));
            self.register_secret(scope, &pid, &input.db_type, &url);
            // 指纹接线：项目域登记。
            register_identity_fp(
                &pid,
                &input.db_type,
                &url,
                input.username.as_deref(),
                input.schema_name.as_deref(),
            );
            tracing::info!(target: "data_source_service", conn_id = %pid, name = %input.name, "数据源已保存（项目侧）");
            return Ok(pid);
        }

        let conn_id = global_id.ok_or_else(|| {
            CoreError::common(shared::error::CommonError::General(
                "作用域未包含任何落库侧（内部错误）".to_string(),
            ))
        })?;
        tracing::info!(target: "data_source_service", conn_id = %conn_id, name = %input.name, "数据源已保存（仅全局）");
        Ok(conn_id)
    }

    /// 更新连接（密码为空时保留现有密文，见 engine update_global_connection）。
    ///
    /// host/port/database 从 `input.url` 解析；driver/认证/网络/环境/策略等字段直接透传。
    pub async fn update(
        &self,
        conn_id: &str,
        input: &DataSourceSaveInput,
        project_path: Option<&str>,
    ) -> Result<(), CoreError> {
        let url = build_effective_url(input);
        let (host, port, database) = parse_url_host_port_db(&input.db_type, &url);

        if id_prefix::uses_project_storage(conn_id) {
            let Some(path) = project_path.filter(|p| !p.trim().is_empty()) else {
                return Err(CoreError::common(shared::error::CommonError::General(
                    "未打开项目：项目作用域连接更新需要项目路径（.RSmeta）".to_string(),
                )));
            };
            ensure_project_root(path)?;
            let store = open_project_store(path).await?;
            let proj = project_connection_from_input(
                conn_id,
                input,
                &url,
                std::path::Path::new(path),
            )?;
            store.update_connection(&proj).await?;
            sync_connection_tags(self.global_db, conn_id, input.tags.as_deref(), Some(path));
            // Secret 联动（项目侧）：只按能力门控——有对应扩展就注册；作用域为项目。
            // 2026-11-27 起不再有「开关关掉就移除」分支：Secret 只在删除连接时清理。
            let scope = super::secret_integration::secret_scope_for(conn_id, Some(path));
            self.register_secret(scope, conn_id, &input.db_type, &url);
            // 指纹接线：更新后重新登记（地址 / 主体变化 → 指纹变化 → 新缓存文件）。
            register_identity_fp(
                conn_id,
                &input.db_type,
                &url,
                input.username.as_deref(),
                input.schema_name.as_deref(),
            );
            return Ok(());
        }

        // 同名检查（排除自身）。
        self.ensure_name_available(&input.name, Some(conn_id))
            .await?;

        self.global_db
            .update_global_connection(GlobalConnectionUpdateInput {
                conn_id: conn_id.to_string(),
                name: input.name.clone(),
                driver: Some(input.db_type.clone()),
                host,
                port,
                database,
                schema_name: input.schema_name.clone(),
                username: input.username.clone(),
                password: input.password.clone(),
                tags: input.tags.clone(),
                server_version: None,
                description: input.description.clone(),
                driver_id: input.driver_id.clone(),
                environment_id: input.environment_id.clone(),
                auth_config_id: input.auth_config_id.clone(),
                auth_method: input.auth_method.clone(),
                network_config_id: input.network_config_id.clone(),
                network_refs: input.network_refs.clone(),
                options: input.options.clone(),
                driver_properties: input.driver_properties.clone(),
                advanced_options: input.advanced_options.clone(),
                metadata_path: input.metadata_path.clone(),
            })
            .await?;

        // Secret 联动（全局侧）：只按能力门控——有对应扩展就注册；删连接时才清理。
        // 全局连接无项目归属 → 系统作用域。
        super::secret_integration::ensure_secret_registered_gated(
            Some(super::secret_integration::SecretScope::System),
            conn_id,
            &input.db_type,
            &url,
        );
        // 标签同步（更新路径同样以连接组织存储为权威检索源）。
        sync_connection_tags(self.global_db, conn_id, input.tags.as_deref(), None);
        // 指纹接线：更新后重新登记（地址 / 主体变化 → 指纹变化 → 新缓存文件）。
        register_identity_fp(
            conn_id,
            &input.db_type,
            &url,
            input.username.as_deref(),
            input.schema_name.as_deref(),
        );
        Ok(())
    }

    /// 删除连接（物理删除 + 清理分析库中的 DuckDB Secret）。
    pub async fn delete(
        &self,
        conn_id: &str,
        project_path: Option<&str>,
    ) -> Result<DeleteResult, CoreError> {
        if id_prefix::uses_project_storage(conn_id) {
            let Some(path) = project_path.filter(|p| !p.trim().is_empty()) else {
                return Err(CoreError::common(shared::error::CommonError::General(
                    "未打开项目：项目作用域连接删除需要项目路径（.RSmeta）".to_string(),
                )));
            };
            ensure_project_root(path)?;
            let store = open_project_store(path).await?;
            store.delete_connection(conn_id).await?;
            // 一致性清理：标签 + 分组成员（避免孤儿数据）。
            cleanup_connection_org(self.global_db, conn_id, Some(path));
            // Secret 清理（项目侧补齐，2026-10-03）：作用域为项目；未注册过不算失败。
            let removed_secret = self.unregister_secret(
                super::secret_integration::secret_scope_for(conn_id, Some(path)),
                conn_id,
            );
            // 指纹接线：注销身份登记（已落盘缓存文件不受影响，由「缓存管理」清理）。
            engine::persistence::unregister_identity(conn_id);
            return Ok(DeleteResult {
                conn_id: conn_id.to_string(),
                removed_secret,
                message: if removed_secret {
                    "项目连接已删除，DuckDB Secret 已清理".to_string()
                } else {
                    "项目连接已删除".to_string()
                },
            });
        }

        self.global_db.delete_global_connection(conn_id).await?;

        // Secret 清理（分析库持久 Secret；未注册过不算失败）。
        // 全局连接无项目归属 → 系统作用域。
        let removed_secret = self.unregister_secret(
            Some(super::secret_integration::SecretScope::System),
            conn_id,
        );
        // 一致性清理：全局库侧（标签 + 会员）。
        cleanup_connection_org(self.global_db, conn_id, None);
        // 「全局连接加入项目分组」是合法配置（成员关系存项目库），删除时一并清理项目侧，
        // 否则 B3 分组视图会出现幻影成员；项目根不合法时跳过（避免误清全局库）。
        if let Some(path) = project_path.filter(|p| !p.trim().is_empty() && is_project_root(p)) {
            cleanup_connection_org(self.global_db, conn_id, Some(path));
        }
        // 指纹接线：注销身份登记（已落盘缓存文件不受影响，由「缓存管理」清理）。
        engine::persistence::unregister_identity(conn_id);

        tracing::info!(target: "data_source_service", conn_id, "数据源已删除");
        Ok(DeleteResult {
            conn_id: conn_id.to_string(),
            removed_secret,
            message: if removed_secret {
                "连接已删除，DuckDB Secret 已清理".to_string()
            } else {
                "连接已删除".to_string()
            },
        })
    }

    // ==================== 复制模板 / 共享 ====================

    /// 同名检查（**全局库 + 当前项目**可见集合，大小写不敏感）。
    ///
    /// `save` 只在全局侧做同名拦截；项目侧（`P_`）此前无拦截，复制/新建时会静默出现两条同名。
    async fn ensure_name_available_scoped(
        &self,
        name: &str,
        project_path: Option<&str>,
        exclude_id: Option<&str>,
    ) -> Result<(), CoreError> {
        let wanted = name.trim().to_lowercase();
        let mut taken: Vec<String> = self
            .global_db
            .get_global_connections(None, None)
            .await?
            .into_iter()
            .filter(|c| Some(c.id.as_str()) != exclude_id)
            .map(|c| c.name)
            .collect();
        if let Some(path) = project_path.filter(|p| !p.trim().is_empty() && is_project_root(p)) {
            let store = open_project_store(path).await?;
            for c in store.get_all_connections().await? {
                if Some(c.id.as_str()) != exclude_id {
                    taken.push(c.name);
                }
            }
        }
        if taken.iter().any(|n| n.trim().to_lowercase() == wanted) {
            return Err(CoreError::common(shared::error::CommonError::General(
                format!("连接名称「{}」已存在，请更换名称", name.trim()),
            )));
        }
        Ok(())
    }

    /// 复制为「模板」连接：拷贝配置字段与**引用关系**，但**不带明文凭据**（密码丢弃）。
    ///
    /// - 全局源（`G_`）→ 新建全局连接；项目源（`P_`）→ 新建项目连接；
    /// - 新名与全局 / 当前项目任一可见连接同名直接报错。
    pub async fn duplicate_as_template(
        &self,
        conn_id: &str,
        project_path: Option<&str>,
        new_name: &str,
    ) -> Result<String, CoreError> {
        let new_name = new_name.trim();
        if new_name.is_empty() {
            return Err(CoreError::common(shared::error::CommonError::General(
                "连接名称不能为空".to_string(),
            )));
        }
        let ds = self
            .get_with_project(conn_id, project_path)
            .await?
            .ok_or_else(|| {
                CoreError::common(shared::error::CommonError::General(format!(
                    "连接不存在：{conn_id}"
                )))
            })?;
        self.ensure_name_available_scoped(new_name, project_path, None)
            .await?;

        // `build_connection_url` 会**解密并内联密码**（供真实连接用）。模板必须去掉凭据：
        // 先清空密文再组装 URL，否则保存时又会从 URL 里把密码解析回去（实测踩到）。
        let mut ds_no_pwd = ds.clone();
        ds_no_pwd.password_encrypted = None;
        let url = connection::url::build_connection_url(&ds_no_pwd)
            .map_err(|e| CoreError::common(shared::error::CommonError::General(e)))?;
        let scope = if id_prefix::is_global(conn_id) {
            ConnectionScope::Global
        } else {
            ConnectionScope::Project
        };
        let input = DataSourceSaveInput {
            name: new_name.to_string(),
            db_type: ds.db_type.clone(),
            url,
            // 保留登录名（非秘密、已在 URL 中可读），只丢弃密码：模板可安全外传。
            username: ds.username.clone(),
            password: None,
            scope,
            description: ds.description.clone(),
            driver_id: ds.driver_id.clone(),
            environment_id: ds.environment_id.clone(),
            auth_config_id: ds.auth_config_id.clone(),
            auth_method: ds.auth_method.clone(),
            network_config_id: ds.network_config_id.clone(),
            network_refs: ds.network_refs.clone(),
            driver_properties: ds.driver_properties.clone(),
            advanced_options: ds.advanced_options.clone(),
            options: ds.options.clone(),
            tags: ds.tags.clone(),
            schema_name: ds.schema_name.clone(),
            metadata_path: ds.metadata_path.clone(),
            save_password: None,
        };
        let new_id = self.save(&input, project_path).await?;
        tracing::info!(
            target: "data_source_service",
            from = %conn_id,
            to = %new_id,
            "已复制为模板连接"
        );
        Ok(new_id)
    }

    // ==================== 测试连接 ====================

    /// 测试连接（独立会话：构建 DriverConnectionConfig → engine connection_probe）。
    ///
    /// 与真实连接**同源**：认证档案凭据、网络档案隧道（探测期间建立、结束即释放）、
    /// 驱动属性与高级选项均走 `ConnectionService::build_probe_config`，与 `connect`
    /// 同一套规则；不注册连接池 / 管理器，不写库。
    ///
    /// `project_path` 用于解析 P_ 前缀的档案（项目根，含 `.RSmeta`）。
    pub async fn test(
        &self,
        input: &DataSourceSaveInput,
        project_path: Option<&str>,
    ) -> TestResult {
        // 凭据预检（2026-12-08）：口令认证 + 密码为空时，服务器必然拒绝；
        // 而 tokio-postgres 在密码缺失时只回一句 "invalid configuration"
        // （`Error::config("password missing")` 的 Display 不含原因，见驱动层
        // `connect_error_text`）。在这里先给出能直接照做的结论，不把不可诊断的
        // 驱动原文丢给用户。
        if let Some(hint) = missing_password_hint(input) {
            return TestResult::err(hint);
        }
        let url = build_effective_url(input);
        let (config, guards, notes) = match ConnectionService::build_probe_config(
            Some(self.global_db),
            ProbeConfigInput {
                db_type: &input.db_type,
                url: &url,
                name: &input.name,
                username: input.username.as_deref(),
                password: input.password.as_deref(),
                auth_config_id: input.auth_config_id.as_deref(),
                auth_method: input.auth_method.as_deref(),
                network_config_id: input.network_config_id.as_deref(),
                network_refs: input.network_refs.as_deref(),
                project_path,
                driver_properties: input.driver_properties.as_deref(),
                advanced_options: input.advanced_options.as_deref(),
            },
        )
        .await
        {
            Ok(v) => v,
            // 网络档案建不起隧道：真实连接同样会失败，直接把原因作为测试结果
            Err(e) => return TestResult::err(test_failure_message(&e)),
        };

        let mut result = match engine::services::connection_probe::test_connection(config).await {
            Ok(r) => r,
            // P1（2026-10-24）：失败时按 `ConnectionError` 分类附「常见原因」，
            // 对齐 DBeaver ConnectionTestJob 的错误明细 + 原因提示（明细在下、原因在上）。
            Err(e) => return TestResult::err(test_failure_message(&e)),
        };
        // 探测结束：立即释放隧道（守卫 drop 关闭本地端口与后台任务）
        drop(guards);
        if !notes.is_empty() {
            result.message = format!("{} · {}", result.message, notes.join("；"));
        }
        result
    }

    /// 测试连接失败的可读消息：错误明细 + 常见原因提示（P1，2026-10-24）。
    ///
    /// 按 `ConnectionError` 变体分类给排查方向；非连接域错误只保留明细。
    /// 测试**已保存**连接（导航侧入口）：回读记录 → 组装 `DataSourceSaveInput` → 走
    /// [`Self::test`]（同一套凭据注入 / 隧道 / 驱动属性规则，不注册连接池、不写库）。
    ///
    /// 密码从记录的密文列解密（仅测试用，不回显）；`project_path` 用于解析 P_ 档案。
    pub async fn test_saved(
        &self,
        conn_id: &str,
        project_path: Option<&str>,
    ) -> Result<TestResult, CoreError> {
        let Some(input) = self.saved_input(conn_id, project_path).await? else {
            return Err(CoreError::common(shared::error::CommonError::General(
                format!("连接不存在：{conn_id}"),
            )));
        };
        Ok(self.test(&input, project_path).await)
    }

    /// 已保存连接的**有效 URL**（含凭据），给"不依赖活连接"的消费方用。
    ///
    /// 为什么要这一条：联邦挂源在冷启动后从 `ConnectionManager` 里读不到运行时配置，
    /// 而持久化记录里的 URL 是**脱敏**的（`******`），拿去 ATTACH 必失败。这里回读记录、
    /// 解出密文口令、按与真实连接同一套规则（`build_effective_url`）拼回可用地址。
    ///
    /// 返回 `(db_type, url)`；记录不存在返回 `Ok(None)`（调用方自己决定怎么说）。
    pub async fn effective_url(
        &self,
        conn_id: &str,
        project_path: Option<&str>,
    ) -> Result<Option<(String, String)>, CoreError> {
        let Some(input) = self.saved_input(conn_id, project_path).await? else {
            return Ok(None);
        };
        let db_type = input.db_type.clone();
        let url = build_effective_url(&input);
        Ok(Some((db_type, url)))
    }

    /// 已保存连接 → 组装 `DataSourceSaveInput`（回读记录 + 解密码 + 拼 URL）。
    ///
    /// 凭据解密**只在这一处**：`test_saved` 与 `effective_url` 共用，别处（尤其界面）
    /// 不许自己碰 `password_encrypted`。
    async fn saved_input(
        &self,
        conn_id: &str,
        project_path: Option<&str>,
    ) -> Result<Option<DataSourceSaveInput>, CoreError> {
        let Some(ds) = self.get_with_project(conn_id, project_path).await? else {
            return Ok(None);
        };
        // P_ 连接用项目 DEK（回退旧全局钥）；G_/遗留连接走全局钥。
        let secret_root = if id_prefix::uses_project_storage(conn_id) {
            project_path
                .filter(|p| !p.trim().is_empty())
                .map(std::path::Path::new)
        } else {
            None
        };
        let url = connection::url::build_connection_url_scoped(&ds, secret_root)
            .map_err(|e| CoreError::common(shared::error::CommonError::General(e)))?;
        let password = match ds.password_encrypted.as_deref() {
            Some(enc) if !enc.is_empty() => Some(match secret_root {
                Some(root) => {
                    shared::project_vault::decrypt_for_project(root, enc)?.plaintext
                }
                None => shared::crypto::decrypt_password(enc)?,
            }),
            _ => None,
        };
        Ok(Some(DataSourceSaveInput {
            name: ds.name.clone(),
            db_type: ds.db_type.clone(),
            url,
            username: ds.username.clone(),
            password,
            scope: ds.scope,
            description: ds.description.clone(),
            driver_id: ds.driver_id.clone(),
            environment_id: ds.environment_id.clone(),
            auth_config_id: ds.auth_config_id.clone(),
            auth_method: ds.auth_method.clone(),
            network_config_id: ds.network_config_id.clone(),
            network_refs: ds.network_refs.clone(),
            driver_properties: ds.driver_properties.clone(),
            advanced_options: ds.advanced_options.clone(),
            options: ds.options.clone(),
            tags: ds.tags.clone(),
            schema_name: ds.schema_name.clone(),
            metadata_path: ds.metadata_path.clone(),
            save_password: None,
        }))
    }

    // ==================== 私有校验 ====================

    /// 同名连接检查（大小写不敏感）。
    ///
    /// `generate_gid("conn", name)` 是确定性 ID，同名新建会经 `INSERT OR REPLACE`
    /// 静默覆盖已有连接；此处提前拦截。`exclude_id` 用于更新场景排除自身。
    async fn ensure_name_available(
        &self,
        name: &str,
        exclude_id: Option<&str>,
    ) -> Result<(), CoreError> {
        let wanted = name.trim().to_lowercase();
        let existing = self.global_db.get_global_connections(None, None).await?;
        if existing
            .iter()
            .any(|c| c.name.trim().to_lowercase() == wanted && Some(c.id.as_str()) != exclude_id)
        {
            return Err(CoreError::common(shared::error::CommonError::General(
                // #32 B 案：提示词不出现连接 ID（内部标识），只给可操作的信息。
                format!("连接名称「{}」已存在，请更换名称", name.trim()),
            )));
        }
        Ok(())
    }
}

// ==================== 私有工具 ====================

/// 测试连接失败的可读消息：错误明细 + 常见原因提示（P1，2026-10-24）。
///
/// 按 `ConnectionError` 变体分类给排查方向；非连接域错误只保留明细。
fn test_failure_message(e: &CoreError) -> String {
    let hint = match e {
        CoreError::Connection(c) => match c {
            shared::error::ConnectionError::Refused { .. } => {
                "确认目标服务已启动、主机端口正确；远程库检查防火墙 / 安全组是否放行"
            }
            shared::error::ConnectionError::Timeout { .. } => {
                "网络不可达或服务响应过慢：确认主机可达，或到高级选项调大连接超时"
            }
            shared::error::ConnectionError::AuthenticationFailed { .. } => {
                "用户名 / 密码不正确，或认证方式与库端不匹配：核对账号、认证方法（密码 / SSL）与库内授权"
            }
            shared::error::ConnectionError::Network { .. } => {
                "网络链路异常：检查本机网络、代理设置与网络档案（隧道）状态"
            }
            shared::error::ConnectionError::HostNotFound { .. } => {
                "主机名无法解析：检查主机地址拼写与 DNS；文件型库检查文件路径是否存在"
            }
            shared::error::ConnectionError::PortUnreachable { .. } => {
                "端口不可达：确认服务监听该端口，且防火墙 / 安全组未拦截"
            }
            shared::error::ConnectionError::Tls { .. } => {
                "SSL/TLS 握手失败：核对 SSL 模式与证书配置（CA / 证书 / 私钥），确认服务端支持的 TLS 版本"
            }
            shared::error::ConnectionError::NotFound(_) => {
                "连接不存在：该连接可能已被删除，请刷新导航树后重试"
            }
            shared::error::ConnectionError::DriverNotFound { driver } => {
                // D4（2026-11-12）：`mysql` / `postgres` 的实现已剥离为 sidecar 插件，
                // 内核只带 sqlite / duckdb / mysql_native / postgres_native。这里给出
                // **能操作**的去向，而不是让人对着「驱动未注册」猜。
                if matches!(driver.as_str(), "mysql" | "postgres") {
                    "该驱动由插件 rds.driver.sqlx 提供（内核不再内置）：到「插件管理」安装并启用\
                     「MySQL / PostgreSQL (sqlx) Drivers」；不想装插件就改选同族的官方实现\
                     （MySQL (Official) / PostgreSQL (Official)）"
                } else {
                    "驱动未安装或未注册：到「插件管理」检查该驱动所属插件是否已安装并启用"
                }
            }
            shared::error::ConnectionError::NoActiveConnection => {
                "没有活动连接：请先连接目标数据源"
            }
            shared::error::ConnectionError::PoolError { .. } => {
                "连接池异常：稍后重试；持续失败可重启应用释放连接池"
            }
            shared::error::ConnectionError::PoolExhausted { .. } => {
                "连接池已满：稍后重试，或关闭未使用的连接"
            }
            shared::error::ConnectionError::PoolClosed => "连接池已关闭：重新连接后再试",
            shared::error::ConnectionError::Io { .. } => {
                "I/O 错误：检查文件 / 目录是否可读（文件型库）及磁盘状态"
            }
            shared::error::ConnectionError::InvalidConfig { .. } => {
                "连接配置无效：核对连接 URL、驱动属性与高级选项"
            }
            shared::error::ConnectionError::NotSupported(_) => {
                "当前驱动不支持该操作：确认驱动版本与能力"
            }
            shared::error::ConnectionError::Other { .. } => {
                "未知连接错误：查看下方明细，或检查服务端日志"
            }
        },
        _ => return e.to_string(),
    };
    format!("{e}\n\n常见原因：{hint}")
}

/// 解析 tags JSON 数组（非法 / None → 空集）。
fn parse_tags_json(tags: Option<&str>) -> Vec<String> {
    tags.and_then(|t| serde_json::from_str::<Vec<String>>(t).ok())
        .unwrap_or_default()
}

/// 连接组织元数据存储（项目路径为空 → 全局库；路径取自单例自身，保证同库）。
///
/// 项目路径**不是项目根**时回退全局库：`open_project` 会 `create_dir_all(.RSmeta)`，
/// 让一次读操作在磁盘上造出假的“项目骨架”（脏数据）。
fn open_org_store(
    global_db: &GlobalDatabaseManager,
    project_path: Option<&str>,
) -> Result<engine::persistence::ConnectionOrgStore, CoreError> {
    match project_path.filter(|p| !p.trim().is_empty() && is_project_root(p)) {
        Some(path) => {
            engine::persistence::ConnectionOrgStore::open_project(std::path::Path::new(path))
        }
        None => {
            let db_path = global_db.sqlite_pool().path().clone();
            engine::persistence::ConnectionOrgStore::open_at(db_path, false)
        }
    }
}

/// 项目显示名：路径最后一段（名册里取不到名字时的回退）。
fn project_display_name(path: &str) -> String {
    std::path::Path::new(path.trim())
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| path.trim().to_string())
}

/// 同步连接标签到权威检索表（`connection_tags`）。
///
/// 连接的 `tags` JSON 字段保留作为**兼容投影**（v1 数据形态 / 导出）；读取侧
/// （`overlay_authoritative_tags`）**只读本表**，行内 JSON 不再是标签来源
/// （存量数据由启动时的回填迁移导入，决策 #89）。
/// 检索（`tag:x`）与导航消费统一读连接组织存储。同步失败仅告警，不阻断连接保存。
fn sync_connection_tags(
    global_db: &GlobalDatabaseManager,
    conn_id: &str,
    tags: Option<&str>,
    project_path: Option<&str>,
) {
    let parsed = parse_tags_json(tags);
    match open_org_store(global_db, project_path).and_then(|store| store.set_tags(conn_id, &parsed))
    {
        Ok(()) => {
            tracing::debug!(target: "data_source_service", conn_id, count = parsed.len(), "连接标签已同步")
        }
        Err(e) => {
            tracing::warn!(target: "data_source_service", conn_id, error = %e, "连接标签同步失败（不影响连接保存）")
        }
    }
}

/// 删除连接时清理其组织关系（标签 + 分组成员）。
fn cleanup_connection_org(
    global_db: &GlobalDatabaseManager,
    conn_id: &str,
    project_path: Option<&str>,
) {
    match open_org_store(global_db, project_path).and_then(|store| store.remove_connection(conn_id))
    {
        Ok(()) => tracing::debug!(target: "data_source_service", conn_id, "连接组织关系已清理"),
        Err(e) => {
            tracing::warn!(target: "data_source_service", conn_id, error = %e, "连接组织关系清理失败")
        }
    }
}

/// 「测试连接」等入口的凭据预检（与 `connection::credential::credentials_complete`
/// 同一份规则）。
///
/// 规则不能在这边另写一套：导航侧用 `missing_password_reason` 拦截，对话框这边若
/// 用不同判定，就会出现「导航拦下了、测试连接却放过去并报驱动错误」的分叉。
fn missing_password_hint(input: &DataSourceSaveInput) -> Option<String> {
    // URL 内联凭据算「已填」：落库路径（`GlobalDatabaseManager::save_global_connection`）
    // 在 `input.password` 为空时会回退取 URL userinfo 里的口令（`input.password.or(url_password)`）。
    // 两边口径必须一致，否则「URL 里写了口令」的连接能存进库、也连得上，却在这一步
    // 被判成缺密码——用户看到要补密码，补完才发现原来那条 URL 本来就能连。
    let has_password = input.password.as_deref().is_some_and(|p| !p.is_empty())
        || connection::url::extract_credentials_from_url(&input.url)
            .1
            .is_some_and(|p| !p.is_empty());
    if connection::credential::credentials_complete(
        &input.db_type,
        has_password,
        input.auth_config_id.as_deref(),
        input.auth_method.as_deref(),
    ) {
        return None;
    }
    Some(format!(
        "「{}」还没有填写密码：这条连接按口令认证，密码为空时服务器必然拒绝，所以不会真的发起连接。请在「密码」处填写后再测试。",
        input.name
    ))
}

/// 构建有效 URL：URL 无凭据但单独提供 username / password 时注入 userinfo
/// （经 RFC 3986 转义，密码含 `@` / `:` / `/` 不会破坏 URL 结构）。
///
/// 文件型（SQLite/DuckDB）没有凭据语义：地址就是本地路径，原样返回（只规范化前缀）。
fn build_effective_url(input: &DataSourceSaveInput) -> String {
    if is_file_db_driver(&input.db_type) {
        return normalize_file_db_path(&input.db_type, &input.url);
    }
    connection::url_params::merge_credentials(
        &input.url,
        input.username.as_deref().unwrap_or(""),
        input.password.as_deref().unwrap_or(""),
    )
}

/// 用「主机 / 端口 / 数据库」字段重建 URL（对话框字段 → URI 方向）。
///
/// 规则（与渲染层的双向同步对齐）：
/// - 文件型驱动：地址就是路径，不由这三个字段重建（原样返回）；
/// - 字段与 URL 解析结果一致 → 原样返回（幂等，避免无意义改写）；
/// - 主机为空 → 原样返回（不因半成品输入产生非法 URL）；
/// - 端口空 → 用驱动声明的默认端口，否则保持 URL 原端口；
/// - 数据库空 → 去掉路径段。
pub fn rebuild_url_from_fields(
    driver_id: &str,
    url: &str,
    host: &str,
    port: &str,
    database: &str,
    default_port: Option<i32>,
) -> String {
    if is_file_db_driver(driver_id) {
        return url.to_string();
    }
    let (cur_host, cur_port, cur_db) = parse_url_host_port_db(driver_id, url);
    let port_num: Option<u16> = port.trim().parse().ok();
    let changed = host.trim() != cur_host.as_deref().unwrap_or("")
        || port_num.map(|p| p as i32) != cur_port
        || database.trim() != cur_db.as_deref().unwrap_or("");
    if !changed || host.trim().is_empty() {
        return url.to_string();
    }
    let port_final = port_num
        .or_else(|| default_port.map(|p| p as u16))
        .or_else(|| cur_port.map(|p| p as u16));
    connection::url_params::rewrite_url_authority(
        url,
        Some(host.trim()),
        port_final,
        Some(database.trim()),
    )
}

/// 项目根预检：必须是**已存在且含 `.RSmeta`** 的目录（比较忽略大小写）。
///
/// 为何必须：`ProjectDatabaseManager::open` / `ConnectionOrgStore::open_project` 都会
/// `create_dir_all(.RSmeta)`——传入任意目录会静默创建一套项目骨架（磁盘脏数据）。
/// 写路径调用它并报错；读路径调用它并降级为空（不建目录）。
fn is_project_root(path: &str) -> bool {
    crate::services::workspace_loader::is_project_root(std::path::Path::new(path.trim()))
}

/// 写路径的项目根预检（不合法 → 明确的用户可见错误）。
fn ensure_project_root(project_path: &str) -> Result<(), CoreError> {
    if is_project_root(project_path) {
        return Ok(());
    }
    Err(CoreError::common(shared::error::CommonError::General(
        format!(
            "项目路径无效：{} 不是项目根（缺少 .RSmeta，或目录不存在）",
            project_path.trim()
        ),
    )))
}

/// 打开项目持久化存储（ProjectDatabaseManager::open → ProjectConnectionStore）。
async fn open_project_store(project_path: &str) -> Result<ProjectConnectionStore, CoreError> {
    let db = ProjectDatabaseManager::open(std::path::Path::new(project_path), 4).await?;
    Ok(ProjectConnectionStore::new(Arc::new(db)))
}

/// 内置文件型驱动 id（与种子目录的 `drivers.is_file = 1` 一致）。
///
/// 插件驱动落地后此判定应改为读驱动目录（`drivers.is_file`）；当前只有内置四种驱动，
/// 且服务层纯函数拿不到目录快照，故先用 id 字典（注释即约束，改动点只此一处）。
pub fn is_file_db_driver(driver_id: &str) -> bool {
    matches!(driver_id, "sqlite" | "duckdb")
}

/// 文件型地址规范化：用户输入可能是裸路径 / `sqlite://path` / `sqlite:///C:/x.db`，
/// 库内 `database` 统一存**裸路径**（引擎按 `{driver}://{path}` 还原连接 URL）。
///
/// `sqlite:///C:/x.db` 会留下盘符前的多余前导斜杠（Windows 上会被当成相对/错误路径），
/// 这里去掉它；Unix 绝对路径（`/data/x.db`）保持原样。
pub fn normalize_file_db_path(driver_id: &str, url: &str) -> String {
    let trimmed = url.trim();
    let body = trimmed
        .strip_prefix(&format!("{driver_id}://"))
        .or_else(|| trimmed.split_once("://").map(|(_, rest)| rest))
        .unwrap_or(trimmed);
    let bytes = body.as_bytes();
    if bytes.first() == Some(&b'/')
        && bytes.len() > 2
        && bytes[1].is_ascii_alphabetic()
        && bytes[2] == b':'
    {
        return body[1..].to_string();
    }
    body.to_string()
}

/// 从连接 URL 解析（主机 / 端口 / 数据库）。
///
/// `db_type` 传**驱动 id**（引擎 registry key）：文件型驱动（SQLite/DuckDB）返回
/// `(None, None, Some(裸路径))`——路径必须落到 `database`，否则项目侧连接回读时地址丢失
/// （引擎 `build_connection_url` 也只认 `database`/`host`）。
///
/// 供对话框（常规 Tab 摘要）与服务层共用，保证展示与落库同源。
pub fn parse_url_host_port_db(
    db_type: &str,
    url: &str,
) -> (Option<String>, Option<i32>, Option<String>) {
    if is_file_db_driver(db_type) {
        let path = normalize_file_db_path(db_type, url);
        return (None, None, if path.is_empty() { None } else { Some(path) });
    }
    let rest = url.split("://").nth(1).unwrap_or(url);
    let (authority, database) = match rest.find('/') {
        Some(i) => (&rest[..i], rest[i + 1..].trim_end_matches('/').to_string()),
        None => (rest, String::new()),
    };
    let hostport = authority.rsplit('@').next().unwrap_or(authority);
    let (host, port) = match hostport.rfind(':') {
        Some(i) => (
            Some(hostport[..i].to_string()),
            hostport[i + 1..].parse::<i32>().ok(),
        ),
        None => (Some(hostport.to_string()), None),
    };
    (host, port, Some(database))
}

/// 指纹接线（2026-10-02）：登记 `conn_id → 身份指纹`，使指向同一物理库的多条连接
/// 在**作用域域内**共享同一份 L2 元数据缓存（`<fp>.sqlite`）。
///
/// principal 优先显式用户名，回退 URL 内凭据；schema 参与指纹（可见对象集合）。
/// 不可共享（内存库 / 地址空 / 驱动族未知）→ 静默跳过（缓存路径回退 conn_id 分文件）。
/// 域隔离由缓存目录保证（全局域 / 项目域分离，互不互通）。
fn register_identity_fp(
    conn_id: &str,
    db_type: &str,
    url: &str,
    username: Option<&str>,
    schema_name: Option<&str>,
) {
    let principal = username
        .map(|s| s.to_string())
        .or_else(|| connection::url::extract_credentials_from_url(url).0);
    let default_port = engine::driver::registry::DriverRegistry::get(db_type)
        .and_then(|f| f.descriptor().default_port);
    if let Some(identity) = engine::persistence::identity_from_url(
        db_type,
        url,
        principal.as_deref(),
        schema_name,
        default_port,
    ) {
        engine::persistence::register_identity(conn_id, &identity);
    }
}

/// 由 SaveInput 构造项目连接（密码经**项目 DEK** AES-256-GCM 加密；G_ 定义共享引用）。
///
/// `project_root` 为已校验的项目根（`.RSmeta` 所在目录）；项目钥匙缺失时在此写路径生成。
fn project_connection_from_input(
    id: &str,
    input: &DataSourceSaveInput,
    url: &str,
    project_root: &std::path::Path,
) -> Result<ProjectConnection, CoreError> {
    let (host, port, database) = parse_url_host_port_db(&input.db_type, url);
    // P0-4（2026-10-24）：`save_password=false` 时凭据不落库（对齐 DBeaver
    // `setSavePassword(false)`；URL 内凭据属用户显式放入，不在此剥离）。
    let password_encrypted = if input.save_password.unwrap_or(true) {
        match &input.password {
            Some(p) if !p.is_empty() => {
                Some(shared::project_vault::encrypt_for_project(project_root, p)?)
            }
            _ => None,
        }
    } else {
        None
    };
    Ok(ProjectConnection {
        id: id.to_string(),
        name: input.name.clone(),
        driver: input.db_type.clone(),
        host,
        port,
        database,
        schema_name: input.schema_name.clone(),
        username: input.username.clone(),
        password_encrypted,
        options: input.options.clone(),
        tags: input.tags.clone(),
        metadata_path: input.metadata_path.clone(),
        is_active: true,
        server_version: None,
        description: input.description.clone(),
        driver_id: input.driver_id.clone(),
        environment_id: input.environment_id.clone(),
        auth_config_id: input.auth_config_id.clone(),
        auth_method: input.auth_method.clone(),
        network_config_id: input.network_config_id.clone(),
        network_refs: input.network_refs.clone(),
        driver_properties: input.driver_properties.clone(),
        advanced_options: input.advanced_options.clone(),
        created_at: String::new(),
        updated_at: String::new(),
    })
}

/// GlobalConnectionInfo → DataSource（作用域按 ID 前缀推导，遗留 `conn-` 视为全局）。
///
/// 历史 `GP_` 行（已退役的项目内全局快照）按项目侧读出，不再产生第四种语义。
fn map_info_to_data_source(
    info: engine::persistence::global_db::GlobalConnectionInfo,
) -> DataSource {
    let scope = if id_prefix::is_global_connection(&info.id) {
        ConnectionScope::Global
    } else {
        ConnectionScope::Project
    };

    DataSource {
        id: info.id,
        name: info.name,
        db_type: info.driver,
        host: info.host,
        port: info.port.map(|p| p as u16),
        database: info.database,
        schema_name: info.schema_name,
        username: info.username,
        password_encrypted: info.password_encrypted,
        description: info.description,
        driver_id: info.driver_id,
        environment_id: info.environment_id,
        auth_config_id: info.auth_config_id,
        auth_method: info.auth_method,
        network_config_id: info.network_config_id,
        network_refs: info.network_refs,
        driver_properties: info.driver_properties,
        advanced_options: info.advanced_options,
        options: info.options,
        tags: info.tags,
        metadata_path: info.metadata_path,
        server_version: info.server_version,
        scope,
        is_active: info.is_active,
        created_at: info.created_at,
        updated_at: info.updated_at,
    }
}

/// ProjectConnection → DataSource（项目库里的行一律按「仅项目」读出；`GP_` 快照已退役）。
///
/// 项目库不存 URL（只有 host/port/database），回读时由对话框用 `reconstruct_url` 重拼。
fn map_project_connection_to_data_source(row: ProjectConnection) -> DataSource {
    let scope = ConnectionScope::Project;
    DataSource {
        id: row.id,
        name: row.name,
        db_type: row.driver,
        host: row.host,
        port: row.port.map(|p| p as u16),
        database: row.database,
        schema_name: row.schema_name,
        username: row.username,
        password_encrypted: row.password_encrypted,
        description: row.description,
        driver_id: row.driver_id,
        environment_id: row.environment_id,
        auth_config_id: row.auth_config_id,
        auth_method: row.auth_method,
        network_config_id: row.network_config_id,
        network_refs: row.network_refs,
        driver_properties: row.driver_properties,
        advanced_options: row.advanced_options,
        options: row.options,
        tags: row.tags,
        metadata_path: row.metadata_path,
        server_version: row.server_version,
        scope,
        is_active: row.is_active,
        created_at: row.created_at,
        updated_at: row.updated_at,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 刀 6c（决策 #136）：自建链就地增删跳 = 改写 `chains.hops` 数组顺序；
    /// 读回必须保序，且链不存在时报错（不许静默新建一条空链）。
    #[tokio::test]
    async fn set_chain_hops_rewrites_order_and_reads_back() {
        use engine::persistence::global_db::GlobalDatabaseManager;
        use engine::persistence::network_two_layer as tl;

        let dir = std::env::temp_dir().join(format!(
            "rds_chain_hops_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).expect("mkdir temp");
        let manager: &'static GlobalDatabaseManager = Box::leak(Box::new(
            GlobalDatabaseManager::new(dir.join("global.db"), 2)
                .await
                .expect("init global db"),
        ));
        let service = DataSourceService::new(manager);

        {
            let pool = manager.sqlite_pool().acquire().await.expect("conn");
            let conn = pool.inner().expect("inner");
            for (id, name) in [("NR_hop_a", "跳 A"), ("NR_hop_b", "跳 B")] {
                tl::create_resource(
                    conn,
                    &tl::NetResource {
                        id: id.to_string(),
                        name: name.to_string(),
                        kind: "ssh".to_string(),
                        host: "127.0.0.1".to_string(),
                        port: 22,
                        auth_config_id: None,
                        props: "{}".to_string(),
                        origin: None,
                        source_id: None,
                        snapshot_at: None,
                        created_at: String::new(),
                        updated_at: String::new(),
                    },
                )
                .expect("create resource");
            }
            tl::create_chain(
                conn,
                &tl::NetChain {
                    id: "C_hop_order".to_string(),
                    name: "顺序测试链".to_string(),
                    hops: r#"["NR_hop_a","NR_hop_b"]"#.to_string(),
                    timeout_s: None,
                    origin: None,
                    source_id: None,
                    snapshot_at: None,
                    created_at: String::new(),
                    updated_at: String::new(),
                },
            )
            .expect("create chain");
        }

        let before = service.chain_hop_ids("C_hop_order").await.expect("read");
        assert_eq!(
            before,
            vec!["NR_hop_a".to_string(), "NR_hop_b".to_string()]
        );

        service
            .set_chain_hops(
                "C_hop_order",
                &["NR_hop_b".to_string(), "NR_hop_a".to_string()],
            )
            .await
            .expect("set hops");
        let after = service.chain_hop_ids("C_hop_order").await.expect("read");
        assert_eq!(after, vec!["NR_hop_b".to_string(), "NR_hop_a".to_string()]);

        // 链不存在 → Err，不新建。
        assert!(service
            .set_chain_hops("C_missing_hop", &["NR_hop_a".to_string()])
            .await
            .is_err());
    }

    /// 刀 4（决策 #136）：删除守卫只认有序 `network_refs`——每行各计 1，
    /// 停用行也计（删除档案仍会改变该连接的行为），旧单值列不参与。
    #[tokio::test]
    async fn count_references_counts_ordered_network_refs() {
        use engine::persistence::global_db::{GlobalConnectionSaveInput, GlobalDatabaseManager};

        let dir = std::env::temp_dir().join(format!(
            "rds_refs_count_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).expect("mkdir temp");
        let manager: &'static GlobalDatabaseManager =
            Box::leak(Box::new(
                GlobalDatabaseManager::new(dir.join("global.db"), 2)
                    .await
                    .expect("init global db"),
            ));
        let service = DataSourceService::new(manager);

        const NODE: &str = "C_refs_count_node";
        const OTHER: &str = "NR_refs_count_other";
        let refs_a = format!(r#"[{{"node_id":"{NODE}","enabled":true}}]"#);
        let refs_b = format!(
            r#"[{{"node_id":"{NODE}","enabled":false}},{{"node_id":"{OTHER}","enabled":true}}]"#
        );
        for (i, refs) in [refs_a.as_str(), refs_b.as_str()].iter().enumerate() {
            let conn_id = format!("G_refs_count_{i}");
            let name = format!("refs count test {i}");
            manager
                .save_global_connection(GlobalConnectionSaveInput {
                    conn_id: &conn_id,
                    name: &name,
                    db_type: "postgres",
                    url: "postgres://u:p@127.0.0.1:5432/db",
                    username: None,
                    password: None,
                    tags: None,
                    server_version: None,
                    description: None,
                    driver_id: None,
                    environment_id: None,
                    auth_config_id: None,
                    auth_method: None,
                    network_config_id: None,
                    network_refs: Some(refs),
                    options: None,
                    driver_properties: None,
                    advanced_options: None,
                    metadata_path: None,
                    schema_name: None,
                    save_password: true,
                })
                .await
                .expect("save global connection");
        }

        let counts = service
            .count_references_batch(
                ReferenceField::NetworkConfig,
                &[NODE.to_string(), OTHER.to_string()],
                None,
            )
            .await;
        assert_eq!(
            counts[NODE].global, 2,
            "两处连接各引用一次（第二处为停用行）应计 2"
        );
        assert_eq!(counts[OTHER].global, 1, "只被一处引用");
        // 删除守卫：非零即拒绝删除。
        assert!(
            service
                .ensure_no_references(ReferenceField::NetworkConfig, NODE, "节点", None)
                .await
                .is_err(),
            "被引用时必须拒绝删除"
        );
    }

    /// P1（2026-10-24）：测试连接失败按 `ConnectionError` 变体附「常见原因」。
    #[test]
    fn test_failure_message_classifies_connection_errors() {
        use shared::error::{CommonError, ConnectionError};

        // 连接域：分类 hint 必现，且明细保留。
        let refused = CoreError::Connection(ConnectionError::refused("g_x", "Connection refused"));
        let msg = test_failure_message(&refused);
        assert!(msg.contains("Connection refused"), "明细保留: {msg}");
        assert!(msg.contains("常见原因"), "{msg}");
        assert!(msg.contains("防火墙"), "{msg}");

        let auth = CoreError::Connection(ConnectionError::auth_failed("g_x", "root"));
        let msg = test_failure_message(&auth);
        assert!(msg.contains("常见原因") && msg.contains("认证"), "{msg}");

        let tls = CoreError::Connection(ConnectionError::Tls {
            conn_id: "g_x".into(),
            reason: "handshake".into(),
        });
        let msg = test_failure_message(&tls);
        assert!(msg.contains("SSL/TLS"), "{msg}");

        let drv = CoreError::Connection(ConnectionError::DriverNotFound {
            driver: "no_such".into(),
        });
        let msg = test_failure_message(&drv);
        assert!(msg.contains("插件管理"), "{msg}");

        // D4：`mysql` / `postgres` 的实现已剥离到 sidecar 插件 —— 提示要点明**插件**与
        // 同族官方实现这条退路，而不是只说「驱动未注册」。
        let retired = CoreError::Connection(ConnectionError::DriverNotFound {
            driver: "mysql".into(),
        });
        let msg = test_failure_message(&retired);
        assert!(msg.contains("rds.driver.sqlx"), "{msg}");
        assert!(msg.contains("MySQL (Official)"), "{msg}");

        // 非连接域：只保留明细（CoreError Display 带错误码前缀），不硬套 hint。
        let common = CoreError::Common(CommonError::General("generic boom".into()));
        let msg = test_failure_message(&common);
        assert!(msg.contains("generic boom"), "明细保留: {msg}");
        assert!(!msg.contains("常见原因"), "非连接域不套 hint: {msg}");
    }

    #[test]
    fn test_build_effective_url_file_db_stays_bare_path() {
        // 文件型：不注入凭据（用户名/密码对文件库无意义），只规范化前缀。
        let mut input = DataSourceSaveInput::new("a", "sqlite", "sqlite:///C:/data/app.db");
        input.username = Some("root".into());
        input.password = Some("pwd".into());
        assert_eq!(build_effective_url(&input), "C:/data/app.db");
        let input = DataSourceSaveInput::new("a", "duckdb", ":memory:");
        assert_eq!(build_effective_url(&input), ":memory:");
    }

    #[test]
    fn test_normalize_file_db_path_variants() {
        // 裸路径 / 带 scheme / 三斜杠（Windows 盘符）/ Unix 绝对路径。
        for raw in [
            "C:/data/a.db",
            "sqlite://C:/data/a.db",
            "sqlite:///C:/data/a.db",
        ] {
            assert_eq!(
                normalize_file_db_path("sqlite", raw),
                "C:/data/a.db",
                "raw={raw}"
            );
        }
        assert_eq!(
            normalize_file_db_path("sqlite", "sqlite:///tmp/a.db"),
            "/tmp/a.db"
        );
        assert_eq!(normalize_file_db_path("sqlite", "  "), "");
    }

    #[test]
    fn test_build_effective_url_inject() {
        let mut input = DataSourceSaveInput::new("a", "mysql", "mysql://10.0.0.1:3306/db");
        input.username = Some("root".into());
        input.password = Some("pwd".into());
        assert_eq!(
            build_effective_url(&input),
            "mysql://root:pwd@10.0.0.1:3306/db"
        );
    }

    #[test]
    fn test_missing_password_hint_accepts_url_credentials() {
        // URL 内联口令 = 已填（与落库回退同口径）：不该再提示「还没有填写密码」。
        let inline = DataSourceSaveInput::new("a", "mysql", "mysql://u:p@h:3306/db");
        assert_eq!(missing_password_hint(&inline), None);

        // 只有用户名、没有口令 → 仍然拦（这是真的缺口令）。
        let user_only = DataSourceSaveInput::new("a", "mysql", "mysql://u@h:3306/db");
        assert!(
            missing_password_hint(&user_only).is_some(),
            "只有用户名不算填了口令"
        );

        // 显式口令字段：仍然放行。
        let mut field = DataSourceSaveInput::new("a", "mysql", "mysql://h:3306/db");
        field.password = Some("pwd".into());
        assert_eq!(missing_password_hint(&field), None);

        // 文件型本来就没有凭据语义。
        let file = DataSourceSaveInput::new("a", "sqlite", "sqlite:///C:/data/a.db");
        assert_eq!(missing_password_hint(&file), None);
    }

    #[test]
    fn test_build_effective_url_keeps_existing() {
        let input = DataSourceSaveInput::new("a", "mysql", "mysql://u:p@h:3306/db");
        assert_eq!(build_effective_url(&input), "mysql://u:p@h:3306/db");
    }

    #[test]
    fn test_rebuild_url_from_fields() {
        // 改主机 + 端口 + 数据库（凭据保持）
        assert_eq!(
            rebuild_url_from_fields(
                "mysql",
                "mysql://root:pw@h:3306/old",
                "127.0.0.1",
                "3307",
                "newdb",
                Some(3306),
            ),
            "mysql://root:pw@127.0.0.1:3307/newdb"
        );
        // 幂等：字段与 URL 一致 → 不改写
        assert_eq!(
            rebuild_url_from_fields("mysql", "mysql://h:3306/db", "h", "3306", "db", Some(3306)),
            "mysql://h:3306/db"
        );
        // 端口字段为空 → 用驱动默认端口
        assert_eq!(
            rebuild_url_from_fields(
                "postgres",
                "postgres://u@h:5432/db",
                "h",
                "",
                "db",
                Some(5433)
            ),
            "postgres://u@h:5433/db"
        );
        // 主机为空 → 不重建（不产生非法 URL）
        assert_eq!(
            rebuild_url_from_fields("mysql", "mysql://h:3306/db", "", "3306", "db", None),
            "mysql://h:3306/db"
        );
        // 数据库字段清空 → 去掉路径段
        assert_eq!(
            rebuild_url_from_fields("mysql", "mysql://h:3306/db", "h", "3306", "", None),
            "mysql://h:3306"
        );
        // 文件型：不被三字段重建（地址就是路径）
        assert_eq!(
            rebuild_url_from_fields("sqlite", "C:/data/a.db", "h", "1", "x", None),
            "C:/data/a.db"
        );
    }

    #[test]
    fn test_parse_url_host_port_db() {
        let (h, p, d) = parse_url_host_port_db("postgres", "postgres://u:p@h:5432/mydb");
        assert_eq!(h.as_deref(), Some("h"));
        assert_eq!(p, Some(5432));
        assert_eq!(d.as_deref(), Some("mydb"));

        // 文件型：路径必须落到 database（否则项目侧连接回读时地址丢失）。
        let (h, p, d) = parse_url_host_port_db("sqlite", "C:/data/app.db");
        assert_eq!(h, None);
        assert_eq!(p, None);
        assert_eq!(d.as_deref(), Some("C:/data/app.db"));
        let (_, _, d) = parse_url_host_port_db("sqlite", "sqlite:///C:/data/app.db");
        assert_eq!(
            d.as_deref(),
            Some("C:/data/app.db"),
            "盘符前的多余斜杠应去除"
        );
        let (_, _, d) = parse_url_host_port_db("duckdb", "duckdb:///data/a.duckdb");
        assert_eq!(
            d.as_deref(),
            Some("/data/a.duckdb"),
            "Unix 绝对路径保持原样"
        );
        let (_, _, d) = parse_url_host_port_db("duckdb", "  ");
        assert_eq!(d, None, "空地址不造空 database");
    }

    #[test]
    fn test_scope_mapping() {
        assert_eq!(
            map_info_to_data_source(info_with_id("G_conn_demo")).scope,
            ConnectionScope::Global
        );
        assert_eq!(
            map_info_to_data_source(info_with_id("P_conn_x")).scope,
            ConnectionScope::Project
        );
        // 历史 GP_ 行（已退役）按项目侧读出，不再有第四种作用域。
        assert_eq!(
            map_info_to_data_source(info_with_id("GP_conn_demo_20260910")).scope,
            ConnectionScope::Project
        );
    }

    fn info_with_id(id: &str) -> engine::persistence::global_db::GlobalConnectionInfo {
        engine::persistence::global_db::GlobalConnectionInfo {
            id: id.to_string(),
            name: "demo".to_string(),
            driver: "mysql".to_string(),
            host: None,
            port: None,
            database: None,
            schema_name: None,
            username: None,
            password_encrypted: None,
            options: None,
            tags: None,
            metadata_path: None,
            is_active: true,
            created_at: String::new(),
            updated_at: String::new(),
            server_version: None,
            description: None,
            driver_id: None,
            environment_id: None,
            auth_config_id: None,
            auth_method: None,
            network_config_id: None,
            network_refs: None,
            driver_properties: None,
            advanced_options: None,
        }
    }
}
