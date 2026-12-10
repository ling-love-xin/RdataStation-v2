// 责任: 分析通道执行面（本地加速 / 联邦）的宿主实现——取源记录、拼计划、开 DuckDB 会话、跑语句，
//        把引擎结果翻成编辑器要的 `QueryOutcome`。
//
// 边界（与 `docs/architecture/federation/federation-kernel-design.md` §4.1/§4.6 同一口径）：
//   - **凭据只在这里出现**：连接 id → 运行时连接串走两级事实来源（活连接
//     `ConnectionManager::get_connection_config` + `to_url()`；没有活连接就回读
//     `DataSourceService` 保存记录并解密口令）；引擎不解密、不读连接库。拼好的源交给
//     `kernel::open`，本文件不 ATTACH。
//   - **不开第二套规则**：联邦源清单与别名全部复用 `editor_services::sql::federation`
//     （登记过的 ∪ 本文档绑定、别名唯一化、主源是请求不是结论），加速档复用
//     `editor_services::sql::analysis::accel_plan`。
//   - **失败就是失败**：任何一步（取连接串 / 拼计划 / 开会话 / 执行）都回明确原因，
//     **不回落源库档**——回落会让"切了通道还在源库上跑"变成没人发现的事实。
//   - 线程口径：`AnalysisGateway::run` 是同步契约，内部开专用 runtime 并阻塞等结果
//     （与 `WorkbenchSqlGateway` 同一种范式）；这条 runtime 只服务分析通道，不与执行 runtime 抢 worker。

use std::sync::mpsc;
use std::sync::Arc;

use editor_model::channel::ExecChannel;
use editor_model::contract::ContractError;
use editor_services::sql::analysis::{accel_plan, AnalysisGateway, AnalysisRequest};
use editor_services::sql::executor::QueryOutcome;
use editor_services::sql::federation::{
    apply_registered_primary, explain_federation_error, plan_from_records, FedSourceRecord,
    FederatedPlan,
};
use engine::analysis::channel::AnalysisChannel;
use engine::analysis::kernel::{
    open_with_owner, PreparedMounts, SessionHandle,
};
use engine::analysis::mount::{plan_for, MountSpec};
use engine::duckdb::accel::AccelKind;
use engine::duckdb::federation::registry::FederatedSource;
use engine::persistence::analysis_sources::{self, AnalysisSourceKind};

/// 分析通道执行面（进程内一份；宿主装配期建一次）
pub struct WorkbenchAnalysis {
    /// 保活：`spawn` 拿的是这条 runtime 的 `Handle`，drop 之后任务会静默丢
    _runtime: Arc<tokio::runtime::Runtime>,
}

impl WorkbenchAnalysis {
    pub fn new() -> Result<Self, ContractError> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            // 2 个 worker：一条在等引擎、另一条还能接下一格（`ExecRuntime` 的并行额是 4，
            // 但分析会话本身在引擎侧串行排队，多开线程只是让等的人不互相堵）
            .worker_threads(2)
            .enable_all()
            .thread_name("rds-editor-analysis-rt")
            .build()
            .map_err(|error| {
                ContractError::new(format!("分析通道 runtime 建不起来：{error}"))
            })?;
        Ok(Self {
            _runtime: Arc::new(runtime),
        })
    }
}

impl AnalysisGateway for WorkbenchAnalysis {
    fn run(&self, request: AnalysisRequest<'_>) -> Result<QueryOutcome, ContractError> {
        // 分析会话一次给全部结果（`SessionHandle::run` 没有按行窗口）：
        // 续取请求如实拒绝，不假装"翻了一页"（面板会以为还有下一页，一直点一直一样）
        if let Some(loaded) = request.fetch.after_row
            && loaded > 0 && !request.fetch.all {
                return Err(ContractError::new(
                    "分析通道不支持续取：DuckDB 会话一次取回全部结果，请用「取全部」重跑",
                ));
            }
        let channel = request.channel;
        let conn = request.connection.to_string();
        let owner = request.owner.to_string();
        let sql = request.sql.to_string();

        let (sender, receiver) = mpsc::channel();
        self._runtime.spawn(async move {
            // 接收端可能已经走了（窗口关了 / 请求被丢弃）：发不出去就算了，panic 没有意义
            let _ = sender.send(execute(channel, &conn, &owner, &sql).await);
        });
        receiver
            .recv()
            .map_err(|_| ContractError::new("分析通道的执行线程没有回来（宿主已退出？）"))?
    }
}

/// 一次分析通道执行：按档开会话 → 跑语句 → 翻结果
async fn execute(
    channel: ExecChannel,
    conn: &str,
    owner: &str,
    sql: &str,
) -> Result<QueryOutcome, ContractError> {
    let handle = match channel {
        ExecChannel::Accelerated => open_accelerated(conn, owner).await?,
        ExecChannel::Federated => open_federated(conn, owner).await?,
        ExecChannel::Source => {
            // 不该到：源库档在执行器里已分流给驱动端口
            return Err(ContractError::new(
                "源库档不走分析通道（执行器分流失效了，请报缺陷）",
            ));
        }
    };
    let result = handle.run(sql).map_err(|error| {
        let text = error.to_string();
        // 联邦档的最后一公里：DuckDB 只会说 `Catalog "shop" does not exist`（它不知道
        // 那是我们没挂上的源）。把该源的挂载失败原话缀上去——否则用户会去查表名，
        // 而真因在挂载（缺库名 / 参数被拒 / 源库连不上）。
        //
        // 只在联邦档做：源库档没有 DuckDB 会话（`snapshot()` 为 None），加速档单源、
        // 挂载失败在开会话时就已报错，走不到这里。
        let text = match handle.snapshot() {
            Some(snapshot) if channel == ExecChannel::Federated => {
                explain_federation_error(&snapshot, text)
            }
            _ => text,
        };
        ContractError::new(format!("{}通道执行失败：{text}", channel.label()))
    })?;
    // 分析档没有 `after_row`：结果一定是"全部"，`truncated` 恒 false
    let table = super::sql::table(result, false)?;
    Ok(QueryOutcome {
        table,
        // DuckDB 的 DDL/DML 在分析档已被门控拒掉（`statement_allowed`），
        // 走不到这里；真到了也如实体检：不编影响行数与审计
        affected_rows: None,
        audit: None,
        // 分析档不走"落本地表"这一跳：DuckDB 结果本来就在引擎里，再落一张等于多搬一份
        spill: None,
    })
}

/// 本地加速档：一条连接 → 一个 `AccelSource` → 实例上按**文档**取会话（D17）
async fn open_accelerated(conn: &str, owner: &str) -> Result<SessionHandle, ContractError> {
    let (name, driver, url) = runtime_connection(conn).await?;
    let built = accel_plan(conn, &name, &driver, &url).map_err(ContractError::new)?;
    let prepared = PreparedMounts::accelerated(built.mount, built.source);
    open_with_owner(&built.plan, &prepared, Some(owner)).map_err(|error| {
        ContractError::new(format!("本地加速会话开不起来：{error}"))
    })
}

/// 联邦档：登记过的连接 ∪ 本文档绑定 → 计划 → 实例上按**文档**取联邦会话
async fn open_federated(conn: &str, owner: &str) -> Result<SessionHandle, ContractError> {
    let (records, notes) = federated_records(conn).await;
    let mut plan: FederatedPlan = plan_from_records(&records, &notes, conn, owner)
        .map_err(ContractError::new)?;
    // 项目登记的主源是**请求**：在清单里就用它，不在就保留原主源并留说明（不悄悄换）
    apply_registered_primary(&mut plan, analysis_sources::primary_alias_cached().as_deref());

    let mounts: Vec<MountSpec> = plan
        .sources()
        .iter()
        .map(|source| {
            if source.conn_id.starts_with(FILE_SOURCE_PREFIX) {
                // 文件源：挂载键是文件本身 + 登记别名。`.duckdb` 内核原生；`.sqlite` 走
                // `TYPE sqlite`（扩展的授权 / 安装由引擎侧 `ensure_extension` 负责）。
                // 路径已在 `FederatedSource::new` 里归一化成裸路径，这里用同一份，不重新拼。
                match source.kind {
                    AccelKind::Sqlite => MountSpec::sqlite_file_as(
                        source.connection_string.as_str(),
                        source.alias.clone(),
                    ),
                    _ => MountSpec::duckdb_file_as(
                        source.connection_string.as_str(),
                        source.alias.clone(),
                    ),
                }
            } else {
                MountSpec::sql_connection_as(source.conn_id.clone(), source.alias.clone())
            }
        })
        .collect();
    let session_plan = plan_for(
        &AnalysisChannel::Federated {
            owner: owner.to_string(),
        },
        &mounts,
        plan.primary(),
        "编辑器联邦会话",
    )
    .map_err(|error| ContractError::new(format!("联邦计划拼不起来：{error}")))?
    // 组装时的实话（哪条连接没参与 / 只有一条源）随计划进日志与结果区小字
    .with_notes(plan.notes().to_vec());

    let entries: Vec<(MountSpec, FederatedSource)> = mounts
        .into_iter()
        .zip(plan.sources().iter().cloned())
        .collect();
    let prepared = PreparedMounts::federated(entries);
    open_with_owner(&session_plan, &prepared, None).map_err(|error| {
        ContractError::new(format!("联邦会话开不起来：{error}"))
    })
}

/// 取联邦源记录：项目登记过的连接 ∪ 本文档绑定的连接（去重、顺序稳定）
///
/// 取不到运行时连接串的连接**跳过并点名**（`notes`），不拖垮整份清单：
/// 一条连接没连上，不该让其余源一起用不了。
async fn federated_records(doc_conn: &str) -> (Vec<FedSourceRecord>, Vec<String>) {
    let mut order: Vec<String> = analysis_sources::registered_connections()
        .into_iter()
        .map(|(conn_id, _, _)| conn_id)
        .collect();
    if !doc_conn.is_empty() {
        order.push(doc_conn.to_string());
    }

    let mut records: Vec<FedSourceRecord> = Vec::with_capacity(order.len());
    let mut notes: Vec<String> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for conn_id in order {
        if seen.iter().any(|known| known == &conn_id) {
            continue;
        }
        seen.push(conn_id.clone());
        match runtime_connection(&conn_id).await {
            Ok((name, driver, url)) => {
                let record = FedSourceRecord::new(&conn_id, name, driver, url);
                records.push(match analysis_sources::alias_for_connection(&conn_id) {
                    Some(alias) => record.with_alias(alias),
                    None => record,
                });
            }
            Err(reason) => notes.push(format!("连接 {conn_id} 没参与：{reason}")),
        }
    }
    // 文件型登记源（`.duckdb`）：它们没有连接 id，走不了 `registered_connections` 那份快照，
    // 所以直接读项目登记表。挂载键是 `MountSpec::duckdb_file`（DuckDB 文件是内核原生能力，
    // 不需要扩展、不需要凭据），别名沿用登记里的，与面板 / SQL 三处同名。
    let (file_records, file_notes) = file_source_records();
    records.extend(file_records);
    notes.extend(file_notes);
    (records, notes)
}

/// 文件源在源记录里的 conn_id 前缀。
///
/// 为什么要前缀：`conn_id` 在整条链路上是**身份**（面板对账、别名额、主源判定都按它去重），
/// 而文件行的主键是 `analysis_sources.id`，和连接 id 是两套编号空间。加前缀既避免撞号，
/// 也让执行侧（组装 `MountSpec` 时）一眼看出"这是文件，不是连接"。
const FILE_SOURCE_PREFIX: &str = "file:";

/// 项目登记里的**文件型**源 → 源记录
///
/// 收两种，挂法不同：
/// - `.duckdb`：内核自带能力，裸 `ATTACH … (READ_ONLY)`，不需要扩展、不需要凭据；
/// - `.sqlite` / `.sqlite3` / `.db`：`ATTACH … (TYPE sqlite, READ_ONLY)`，**要过 sqlite 扩展**
///   的策略门与能力层（引擎侧 `ensure_extension` 会处理，被拦时源状态写「项目未启用」）。
///
/// 其余扩展名不猜：既不 `.duckdb` 也不像 SQLite 的行点名跳过，而不是硬塞给某个 scanner。
fn file_source_records() -> (Vec<FedSourceRecord>, Vec<String>) {
    let Some(root) = analysis_sources::current_project_root() else {
        return (Vec::new(), Vec::new());
    };
    let rows = match analysis_sources::list_in_project(&root) {
        Ok(rows) => rows,
        Err(error) => {
            // 读不出来就说出来：静默跳过会让用户以为"文件源本来就不进联邦"
            return (
                Vec::new(),
                vec![format!("文件型源登记表读不出来，本次没挂它们：{error}")],
            );
        }
    };
    let mut records: Vec<FedSourceRecord> = Vec::new();
    let mut notes: Vec<String> = Vec::new();
    for row in rows.iter().filter(|row| row.kind == AnalysisSourceKind::DbFile) {
        let Some(path) = row.path.as_deref().map(str::trim).filter(|p| !p.is_empty()) else {
            notes.push(format!("文件源 {} 没参与：登记里没有路径", row.name));
            continue;
        };
        let Some(db_type) = file_db_type(path) else {
            notes.push(format!(
                "文件源 {} 没参与：认不出库类型（按扩展名判，只认 .duckdb / .sqlite / .sqlite3 / .db）",
                row.name
            ));
            continue;
        };
        records.push(
            FedSourceRecord::new(
                format!("{FILE_SOURCE_PREFIX}{}", row.id),
                &row.name,
                db_type,
                path,
            )
            .with_alias(&row.alias),
        );
    }
    (records, notes)
}

/// 按扩展名判库类型（与 `file_view::load_database_as` 同一口径：
/// `.sqlite` / `.sqlite3` / `.db` 归 SQLite，`.duckdb` 归 DuckDB，其余不猜）
fn file_db_type(path: &str) -> Option<&'static str> {
    let ext = std::path::Path::new(path)
        .extension()
        .and_then(|ext| ext.to_str())?;
    if ext.eq_ignore_ascii_case("duckdb") {
        Some("duckdb")
    } else if ext.eq_ignore_ascii_case("sqlite")
        || ext.eq_ignore_ascii_case("sqlite3")
        || ext.eq_ignore_ascii_case("db")
    {
        Some("sqlite")
    } else {
        None
    }
}

/// 连接 id → （展示名, 驱动, 带凭据的运行时连接串）
///
/// **两级事实来源**，两级都落空才报错：
/// 1. 活连接：`get_connection_config` 读的是连接管理器的运行期配置（含凭据 / 隧道本地端口）；
/// 2. 保存记录：没有活连接时回读 `datasource`、解密口令、按字段拼回可用地址。
///
/// 第 2 级是必须的：联邦执行**不该要求每个源都先手动点一次连接**。重启后直接跑一条
/// 联邦 SQL，行为应该和分析引擎挂源一致（同一条两级规则，见
/// `workbench::services::nav_runtime::resolve_source_target`）；否则用户看到的是
/// 「源都登记着，但每条都提示没参与」，这是路线断在对的地方。
async fn runtime_connection(conn_id: &str) -> Result<(String, String, String), String> {
    let id = conn_id.to_string();
    let manager = engine::connection_manager::get_connection_manager();
    if let Some(config) = manager.get_connection_config(&id).await {
        let url = config
            .to_url()
            .map_err(|error| format!("运行期连接串取不到：{error}"))?;
        // 名字只用于联邦别名回退 / 提示（`Name` 缺失时退回连接 id，不编一个假名）
        let name = config.name.clone().unwrap_or_else(|| id.clone());
        return Ok((name, config.driver.clone(), url));
    }

    let project_root = analysis_sources::current_project_root();
    let project = project_root.map(|path| path.to_string_lossy().into_owned());
    let service = workbench::services::data_source_service::DataSourceService::global()
        .map_err(|error| format!("连接记录服务起不来：{error}"))?;
    let Some(record) = service
        .get_with_project(&id, project.as_deref())
        .await
        .map_err(|error| format!("读连接记录失败：{error}"))?
    else {
        return Err("既没有连上、也没有保存记录：先在连接对话框里保存一次".to_string());
    };
    let (driver, url) = service
        .effective_url(&id, project.as_deref())
        .await
        .map_err(|error| format!("读连接记录失败：{error}"))?
        .ok_or_else(|| {
            "保存记录里拼不出可用地址（缺主机 / 库名）：在连接对话框里补全后再跑".to_string()
        })?;
    Ok((record.name, driver, url))
}
