//! 数据源导航运行时（M4）：连接 / 断开入口。
//!
//! 复用 `ConnectionService` + 全局 `ConnectionManager`；依据设计
//! `docs/architecture/database/database-navigator-prototype-design.md`：
//! - 连接：URL 组装走 `connection::url::build_connection_url`（C3 收敛：百分号编码已统一），
//!   建立运行时连接；
//! - 断开：关闭运行时连接，**保留**元数据缓存（缓存只在显式「缓存管理」中清理）。
//!
//! 这里只留**需要宿主服务**的部分（连接生命周期必须走 `ConnectionService` /
//! `DataSourceService`）。连接的组织元数据（标签 / 分组 / 排序）与导航视图状态的读写已移至
//! [`database::nav_store`]——它们只依赖 `engine`，不需要宿主参与。

use std::sync::OnceLock;

use connection::model::DataSource;
use engine::connection_manager::ConnectionType;

use crate::services::connection_service::{
    ConnectRequest, ConnectionService, resolve_network_method_from_refs,
};
use crate::services::data_source_service::DataSourceService;

/// 进程级桥接运行时：`nav_runtime` 的同步入口用它把异步调用落地。
///
/// **必须进程级共享**：sqlx / 原生驱动的连接池建立在首次 `connect` 的那个运行时上，
/// 池的后台任务（连接 I/O、`min_connections` 维持、生命周期回收）随该运行时存活。
/// 若每次调用都 `Runtime::new()` 再丢弃，池会随运行时空转而**永久不可用**——
/// 表现为「点连接看似成功，但对象树 / 预热全部挂起（无法连接）」。
static BRIDGE_RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();

/// 取（或首次创建）进程级桥接运行时。
///
/// 公开给同 crate 的其他装配层（`services::mock_generator` 的内省 / 生成同样需要
/// 一个稳定运行时；各自 `Runtime::new()` 会让连接池的后台任务失去存活宿主）。
pub(crate) fn bridge_runtime() -> Result<&'static tokio::runtime::Runtime, String> {
    if let Some(rt) = BRIDGE_RUNTIME.get() {
        return Ok(rt);
    }
    let rt = tokio::runtime::Runtime::new().map_err(|e| format!("运行时错误: {e}"))?;
    let _ = BRIDGE_RUNTIME.set(rt);
    BRIDGE_RUNTIME
        .get()
        .ok_or_else(|| "运行时初始化失败".to_string())
}

/// 解析导航树入口的连接记录（项目侧 `P_` 只存项目库，必须带项目根）。
pub fn load_entry(conn_id: &str, project_path: Option<&str>) -> Result<DataSource, String> {
    let service = DataSourceService::global().map_err(|e| e.to_string())?;
    load_entry_with(&service, conn_id, project_path)
}

/// 同 [`load_entry`]，但显式注入服务（测试用，避免依赖全局单例）。
///
/// 与对话框编辑回读同源：走 `get_with_project`，不走只查全局库的 `get`。
pub fn load_entry_with(
    service: &DataSourceService,
    conn_id: &str,
    project_path: Option<&str>,
) -> Result<DataSource, String> {
    let rt = bridge_runtime()?;
    rt.block_on(service.get_with_project(conn_id, project_path))
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "数据源不存在".to_string())
}

/// 挂源需要的「驱动 + 可用 URL」：**活连接优先，冷启动回落到已保存记录**。
///
/// 为什么不能只用 `ConnectionInfo.url`：持久化记录里的地址是**脱敏**的（`******`），
/// 冷启动后拿它去 ATTACH 必然认证失败——这正是"联邦路线不通"的入口那处。
/// 活连接那一路取的是运行时配置（`to_url()`：含凭据、含隧道本地端口），
/// 没有活连接时回读记录并解出密文口令（`DataSourceService::effective_url`）。
///
/// 两级都落空才报错，错误文案要说清"为什么需要先保存/先连一次"。
pub fn resolve_source_target(
    conn_id: &str,
    project_path: Option<&str>,
) -> Result<(String, String), String> {
    let rt = bridge_runtime()?;
    let manager = engine::connection_manager::get_connection_manager();
    let (db_type, url) =
        if let Some(config) = rt.block_on(manager.get_connection_config(&conn_id.to_string())) {
            let url = config
                .to_url()
                .map_err(|e| format!("组装连接地址失败：{e}"))?;
            (config.driver.clone(), url)
        } else {
            let service = DataSourceService::global().map_err(|e| e.to_string())?;
            let resolved = rt
                .block_on(service.effective_url(conn_id, project_path))
                .map_err(|e| format!("读连接记录失败：{e}"))?;
            resolved.ok_or_else(|| {
                format!("连接 {conn_id} 既没有连上、也没有保存记录：先在连接对话框里保存一次再挂载")
            })?
        };
    // 保底：脱敏地址（`******`）拿去 ATTACH 只会得到一句"认证失败"，把根因提前说清。
    // 正常路径不该走到这里——它是"有人又把显示用地址当连接地址"的报警器。
    if looks_masked(&url) {
        return Err(format!(
            "连接 {conn_id} 的地址是脱敏串（`******`），不能用于挂载：先连一次，或在对话框里重新保存凭据"
        ));
    }
    Ok((db_type, url))
}

/// 脱敏地址识别（`connection::url::mask_password_in_url` 的产物）。
fn looks_masked(url: &str) -> bool {
    url.contains("******")
}

/// 连接一条已保存数据源（按记录字段组装 URL；`project_path` 项目连接需提供）。
///
/// **调度式（2026-10-03，修复 UI 卡死）**：真正的建连（含不可达主机的超时重试）改在
/// **后台线程**执行，本入口只做组装 + 派发后立即返回 `Ok(())`；结果经
/// [`database::nav_jobs::submit_connect_outcome`] 回传导航视图（成功 → 标记已连接并触发预热，
/// 失败 → 提示 + 回滚乐观标记）。此前在 UI 主线程 `block_on` 建连：mysql / PG 不可达时
/// 15s 超时 × 重试一次 = 30s+ 主线程冻结 → 窗口“无响应”。
///
/// 后台线程复用进程级 [`bridge_runtime`]：连接池 / 隧道后台任务仍落在稳定运行时上，
/// 不受线程切换影响。
pub fn connect_entry(conn_id: &str, project_path: Option<&str>) -> Result<(), String> {
    // 硬门：无项目不许打开数据库连接。
    //
    // 为什么放在最前面：分组 / 标签 / SQL 历史 / 书签都是项目作用域，没有项目连上去
    // 既写不出归属、也没有落点，等于把会话数据丢进一个不存在的容器。放在取单例之前，
    // 连"服务未就绪"这种偶发错误都不会掩盖这条规则。
    let Some(project_path) = project_path else {
        return Err("未打开项目，禁止打开数据库连接".to_string());
    };
    let project_path = Some(project_path);
    tracing::info!(conn_id = %conn_id, project = ?project_path, "【探针】connect_entry 进入");
    let service = DataSourceService::global().map_err(|e| e.to_string())?;

    let ds = match load_entry_with(&service, conn_id, project_path) {
        Ok(ds) => ds,
        Err(e) => {
            tracing::error!(conn_id = %conn_id, error = %e, "【探针】load_entry_with 失败");
            return Err(e);
        }
    };
    tracing::info!(conn_id = %conn_id, ds_id = %ds.id, "【探针】load_entry_with 成功");

    let rt = bridge_runtime()?;
    // 引用的网络配置档案（协议链 / SSH / 代理 / SSL）→ `ConnectionMethod`。
    // 此前恒为 None：对话框里配好的跳板机 / 代理在连接时被静默忽略（审计 #20）。
    // 这里是纯本地 sqlite 解析（快），可留在主线程。
    let network_method = rt
        .block_on(resolve_network_method_from_refs(
            ds.network_refs.as_deref(),
            project_path,
        ))
        .map_err(|e| e.to_string())?;

    let req = build_connect_request(&ds, project_path, network_method)?;
    let conn_id = conn_id.to_string();
    // 【C1 余项】项目根随建连线程进预热（`warm_after_connect` 收 owned String）
    let warm_project_root = project_path.map(str::to_string);
    // 在途计数：导航轮询泵据此保持存活，等本线程的结果回填（见 nav_jobs 文档）。
    database::nav_jobs::connect_pending_inc();
    let spawned = std::thread::Builder::new()
        .name(format!("nav-connect-{conn_id}"))
        .spawn(move || {
            tracing::info!(conn_id = %conn_id, "【探针】建连线程启动");
            let rt = match bridge_runtime() {
                Ok(rt) => rt,
                Err(e) => {
                    database::nav_jobs::connect_pending_dec();
                    database::nav_jobs::submit_connect_outcome(&conn_id, false, &e);
                    tracing::error!(conn_id = %conn_id, error = %e, "【探针】桥接运行时失败");
                    return;
                }
            };
            let outcome = rt.block_on(
                ConnectionService::new(engine::get_connection_manager().clone())
                    .connect_with_type(req),
            );
            database::nav_jobs::connect_pending_dec();
            match outcome {
                Ok(_) => {
                    tracing::info!(conn_id = %conn_id, "【探针】建连成功");
                    // 【C1 余项】建连成功即提交 schema 预热（此前是死代码无调用方）：
                    // 延迟 3s 后台队列跑，让位语义保证不抢用户首次浏览；失败静默
                    //（预热本就 best-effort，导航展开时自然回填）。
                    database::nav_jobs::warm_after_connect(&conn_id, warm_project_root.as_deref());
                    database::nav_jobs::submit_connect_outcome(&conn_id, true, "已连接")
                }
                // 探针建连失败属环境 / 数据性状态（离线、内网不可达、网络档案缺失），
                // 失败结果已经 `submit_connect_outcome` 回填导航面板，不是进程缺陷 → WARN；
                // 上方「桥接运行时失败」才是本进程缺陷，保留 ERROR。
                Err(e) => {
                    tracing::warn!(conn_id = %conn_id, error = %e, "【探针】建连失败");
                    database::nav_jobs::submit_connect_outcome(&conn_id, false, &e.to_string())
                }
            }
        });
    match spawned {
        Ok(_) => Ok(()),
        Err(e) => {
            // 线程没起来：撤掉在途计数，避免导航轮询泵永远等不到结果。
            database::nav_jobs::connect_pending_dec();
            Err(format!("连接线程启动失败: {e}"))
        }
    }
}

/// 组装连接请求（**纯函数，可测**）：作用域路由 + 字段透传；网络方式由 [`connect_entry`] 解析后传入。
pub fn build_connect_request(
    ds: &DataSource,
    project_path: Option<&str>,
    network_method: Option<connection::config::ConnectionMethod>,
) -> Result<ConnectRequest, String> {
    // 存于项目库（P_）→ Project；其余（G_ 与遗留 conn-）→ Global。
    // 与 `DataSourceService` 同一判定（`id_prefix::uses_project_storage`），
    // 不再各自实现前缀推导（遗留 ID 曾在此被误归项目）。
    let is_project = engine::persistence::id_prefix::uses_project_storage(&ds.id);
    // 项目连接用项目 DEK（回退旧全局钥）解密；全局连接不传 root，仍走全局钥。
    let project_secret_root = if is_project {
        project_path
            .filter(|p| !p.trim().is_empty())
            .map(std::path::Path::new)
    } else {
        None
    };
    let url = connection::url::build_connection_url_scoped(ds, project_secret_root)?;
    let connection_type = if is_project {
        ConnectionType::Project
    } else {
        ConnectionType::Global
    };

    Ok(ConnectRequest {
        conn_id: Some(ds.id.clone()),
        db_type: ds.db_type.clone(),
        url,
        name: Some(ds.name.clone()),
        connection_type,
        project_path: project_path.map(|s| s.to_string()),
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
        metadata_path: ds.metadata_path.clone(),
        schema_name: ds.schema_name.clone(),
        password: None,
        skip_persistence: Some(true),
        network_method,
    })
}

/// 断开运行时连接（保留元数据缓存）。
pub fn disconnect_entry(conn_id: &str) -> Result<(), String> {
    let rt = bridge_runtime()?;
    let conn_service = ConnectionService::new(engine::get_connection_manager().clone());
    rt.block_on(conn_service.close_connection(conn_id))
        .map_err(|e| e.to_string())?;
    // 回收 per-conn 信号量条目：重连后 entry 新建全新信号量，不复用残留令牌；
    // 在途任务持有的 Arc 克隆不受影响。断开失败不回收（连接仍可能在途使用）。
    database::nav_jobs::drop_conn_sem(conn_id);
    Ok(())
}

/// 测试一条已保存数据源（导航右键「测试连接」）。
///
/// 独立会话：建连探测后立即释放隧道，**不注册连接池、不写库**（与对话框「测试连接」同源）。
/// 成功返回可直接展示的文案；失败以 `Err` 给出原因。
///
/// 注：走进程级 `BRIDGE_RUNTIME`（与 `connect_entry` 同一运行时），即便从导航工作线程
/// 调用也能保证隧道后台任务落在稳定运行时上。
pub fn test_entry(conn_id: &str, project_path: Option<&str>) -> Result<String, String> {
    let service = DataSourceService::global().map_err(|e| e.to_string())?;
    let rt = bridge_runtime()?;
    let result = rt
        .block_on(service.test_saved(conn_id, project_path))
        .map_err(|e| e.to_string())?;
    if !result.success {
        return Err(format!("连接失败：{}", result.message));
    }
    // 成功：沿用服务层文案（含耗时与隧道 / TLS 备注），有版本时补在最前面。
    Ok(match result.version.as_deref() {
        Some(v) if !v.is_empty() => format!("{}（版本 {}）", result.message, v),
        _ => result.message,
    })
}

/// 运行时是否已连接。
pub fn is_connected(conn_id: &str) -> bool {
    let Ok(rt) = bridge_runtime() else {
        return false;
    };
    rt.block_on(engine::get_connection_manager().has_connection(&conn_id.to_string()))
}

#[cfg(test)]
mod tests {
    use super::{connect_entry, looks_masked};

    /// 无项目 = 不许打开连接：必须先于任何服务/运行时初始化就拒绝。
    ///
    /// 为什么能这样断言：硬门是函数第一条语句，跑到它就不会碰全局单例——即使
    /// 测试机没初始化数据源服务，这里的错误文案也只会是项目缺失那一条。
    #[test]
    fn connecting_without_a_project_is_refused_before_anything_else() {
        let error = connect_entry("P_1", None).expect_err("无项目必须拒绝");
        assert!(
            error.contains("未打开项目"),
            "报错要说清是被项目边界挡住，实际：{error}"
        );
    }

    /// 挂载取值不许用显示串：`******` 是界面地址的标记，拿去 ATTACH 只会得到
    /// 一句无法诊断的"认证失败"，所以这一层要先认出来。
    #[test]
    fn masked_urls_are_recognized_before_attach() {
        assert!(looks_masked("mysql://root:******@10.0.0.5:3306/demo"));
        assert!(looks_masked(
            "postgres://u:******@h:5432/db?sslmode=require"
        ));
        assert!(
            !looks_masked("mysql://root:realpw@10.0.0.5:3306/demo"),
            "带真凭据的地址不能被误判"
        );
    }
}
