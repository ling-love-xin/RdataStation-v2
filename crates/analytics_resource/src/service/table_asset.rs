//! 表资产快照闭环：显式归档、版本恢复、checkout 到工作表、再归档。
//!
//! 分工：
//! - 本模块负责 DuckDB 物理动作（DESCRIBE / 指纹 / CTAS / DROP）与编排；
//! - 元数据落库走 [`AnalyticsResourceStore`] 的 `table_asset` 方法；
//! - 调用方必须传入**项目写连接**（`ProjectDuckdbConnection`），不在这里另开文件连接。
//!
//! 旧「活表指针」路径不参与本闭环：一版一张 `arc_<snapshot>` 只读快照（落在项目库
//! 的 `rds_archive` schema 里，跟着项目文件走），编辑一律 checkout 到 `rds_work` 工作表。
//!
//! 存储形态的边界：**项目侧只写表形态**；`parquet` 形态只属于全局库
//! （`global::promote` 往 CAS 写的那一份），读取面才需要按
//! `table_snapshots.storage` 分派。

use std::sync::Arc;

use engine::persistence::ProjectDatabaseManager;
use engine::persistence::project_db::ProjectDuckdbConnection;
use shared::error::{CommonError, CoreError, StorageError};

use crate::model::{ArchiveBinding, ArchiveKind, NewArchiveInput, PayloadMode, TimelineEventKind};
use crate::store::AnalyticsResourceStore;
use crate::store::table_asset::{
    NewTableSnapshot, NewTableVersion, SnapshotInstance, SnapshotState, TableCheckoutLease,
    TableSnapshot,
};
use crate::table_asset::manifest::{
    DataFingerprint, TableColumn, TableManifest, TableSchema, snapshot_table_name, work_table_name,
};
use crate::table_asset::parquet::system_table_cas;

/// 归档一个项目 `analytics` 里的普通表。
#[derive(Debug, Clone)]
pub struct ArchiveTableRequest {
    /// 资产显示名（空 = 对已有资产沿用原名；新资产必须给）。
    pub name: String,
    /// 源表 schema；普通分析表一般是 `main`。
    pub source_schema: String,
    /// 源表名。
    pub source_table: String,
    /// 追加到已有资产；`None` 只允许新建资产，**不会按显示名自动接链**。
    ///
    /// 同名存活资产必须显式传 `asset_id` 才能追加版本：显示名不是资产身份，
    /// 单凭名字接链会把不同源表静默写进同一条版本链。
    pub asset_id: Option<String>,
    /// 默认 `true`：显式归档消费源表（T8）。
    pub consume_source: bool,
}

/// 归档结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveTableOutcome {
    pub resource_id: String,
    pub name: String,
    pub version: i32,
    pub snapshot_id: String,
    pub manifest_id: String,
    pub created_new_version: bool,
    /// 源表是否已被消费（`false` 可能是幂等复用快照，或 DROP 失败）。
    pub source_consumed: bool,
}

/// checkout 到可写工作表的結果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableCheckoutOutcome {
    pub resource_id: String,
    pub base_version: i32,
    pub lease_id: String,
    pub work_schema: String,
    pub work_table: String,
}

/// 再归档结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableConsumeOutcome {
    pub resource_id: String,
    pub version: i32,
    pub snapshot_id: String,
    pub manifest_id: String,
    pub created_new_version: bool,
    pub work_dropped: bool,
}

/// 显式归档：把普通表冻结成不可变快照，默认消费源表。
pub async fn archive_table(
    store: &AnalyticsResourceStore,
    duckdb: &Arc<ProjectDuckdbConnection>,
    request: &ArchiveTableRequest,
) -> Result<ArchiveTableOutcome, CoreError> {
    let source_schema = if request.source_schema.trim().is_empty() {
        "main".to_string()
    } else {
        request.source_schema.trim().to_string()
    };
    let source_table = request.source_table.trim().to_string();
    if source_table.is_empty() {
        return Err(user_err("归档表需要源表名"));
    }

    let existing = match request.asset_id.as_deref() {
        Some(id) => Some(store.get_resource_by_id(id).await?),
        None if !request.name.trim().is_empty() => {
            let mut matches = store.alive_by_name(request.name.trim()).await?;
            if matches.len() > 1 {
                return Err(user_err(&format!(
                    "显示名「{}」对应多个存活资产，无法判断接续哪一条版本链；请用资产 id 指定",
                    request.name.trim()
                )));
            }
            if let Some(holder) = matches.pop() {
                return Err(user_err(&format!(
                    "显示名「{}」已被资产（id={}）占用；要追加到该资产请显式指定 asset_id，新建请换一个名字",
                    request.name.trim(),
                    holder.id
                )));
            }
            None
        }
        None => None,
    };
    if let Some(row) = &existing {
        if row.deleted_at.is_some() {
            return Err(user_err("资产已删除，不能继续追加版本"));
        }
        if ArchiveKind::resolve(&row.kind, row.analytics_table.as_deref())
            != ArchiveKind::AnalyticsTable
        {
            return Err(user_err("目标资产不是表资产，不能写入表快照"));
        }
    }

    // 1) 读结构 + 数据指纹，并判断是否需要新快照。
    let (manifest, snapshot, created_physical) = {
        let handle = duckdb.acquire().await?;
        let guard = handle.lock().await;
        let conn = guard
            .as_ref()
            .ok_or_else(|| user_err("项目 DuckDB 写连接未就绪"))?;
        if !table_exists(conn, &source_schema, &source_table) {
            return Err(user_err(&format!(
                "源表 {source_schema}.{source_table} 不存在"
            )));
        }
        let manifest = manifest_for_table(conn, &source_schema, &source_table)?;
        let reusable = match store
            .table_snapshot_for_manifest(&manifest.manifest_id, SnapshotInstance::Project)
            .await
        {
            Ok(Some(snapshot)) => {
                if snapshot_present(conn, &snapshot)? {
                    Some(snapshot)
                } else {
                    None
                }
            }
            Ok(None) | Err(_) => None,
        };
        let created = reusable.is_none();
        let snapshot = match reusable {
            Some(snapshot) => snapshot_draft(snapshot),
            None => {
                let snapshot_id = new_snapshot_id();
                // 冻结 = 在项目库里建一张 `rds_archive.arc_<snapshot>` 只读快照：
                // 本体跟着项目文件走，拷走项目目录就能带走资产（不依赖系统 CAS）。
                let physical_table = snapshot_table_name(&snapshot_id);
                copy_table(
                    conn,
                    &source_schema,
                    &source_table,
                    "rds_archive",
                    &physical_table,
                )?;
                NewTableSnapshot::physical(
                    snapshot_id,
                    SnapshotInstance::Project,
                    "rds_archive",
                    physical_table,
                )
            }
        };
        // 只清“本次新建”的那张物理表：复用已有快照时，物理表不是本次写出来的，
        // 元数据失败也不能删别人的数据。
        let created_physical = created.then(|| snapshot.physical_table.clone());
        (manifest, snapshot, created_physical)
    };

    // 2) 写元数据：首次建行 + v1，或追加新版本。
    // 消费守卫要比的是“这次快照的落点”，parquet 形态下它是 sha256，永远不会等于源表名。
    let snapshot_ref = snapshot.physical_table.clone();
    let outcome = async {
        match existing {
            Some(current) => {
                let head = store
                    .table_asset_version(&current.id, current.version)
                    .await?;
                let same_as_head = head
                    .as_ref()
                    .map(|version| version.manifest_id == manifest.manifest_id)
                    .unwrap_or(false);
                if same_as_head
                    && current.analytics_table.as_deref()
                        == Some(snapshot.analytics_table_ref().as_str())
                {
                    // 这条路径提前返回，不会走到函数尾部的消费；源表的消费在这里就地做，
                    // 守卫传**快照落点**（表形态 `arc_<snapshot>`、parquet 形态 sha256），
                    // 别把快照标识当成表名比。
                    let consumed = consume_source_if_needed(
                        duckdb,
                        request.consume_source,
                        &source_schema,
                        &source_table,
                        &snapshot_ref,
                    )
                    .await;
                    return Ok(ArchiveTableOutcome {
                        resource_id: current.id,
                        name: current.name,
                        version: current.version,
                        snapshot_id: snapshot.snapshot_id,
                        manifest_id: manifest.manifest_id,
                        created_new_version: false,
                        source_consumed: consumed,
                    });
                }
                let new_version = current.version + 1;
                let detail = format!("归档普通表 {source_schema}.{source_table} 为 v{new_version}");
                let version_input = NewTableVersion {
                    asset_id: current.id.clone(),
                    version: new_version,
                    parent_version: Some(current.version),
                    manifest: manifest.clone(),
                    snapshot: snapshot.clone(),
                };
                let updated = store
                    .commit_table_version_to_head(
                        &version_input,
                        TimelineEventKind::Updated,
                        Some(&detail),
                        None,
                    )
                    .await?;
                Ok(ArchiveTableOutcome {
                    resource_id: updated.id,
                    name: updated.name,
                    version: updated.version,
                    snapshot_id: snapshot.snapshot_id,
                    manifest_id: manifest.manifest_id,
                    created_new_version: true,
                    source_consumed: false,
                })
            }
            None => {
                if request.name.trim().is_empty() {
                    return Err(user_err("新表资产需要显示名"));
                }
                let detail = format!("归档普通表 {source_schema}.{source_table}");
                let input = NewArchiveInput {
                    resource_type: "analysis".to_string(),
                    name: request.name.trim().to_string(),
                    alias: None,
                    kind: ArchiveKind::AnalyticsTable,
                    content_hash: manifest.manifest_id.clone(),
                    definition_sql: None,
                    row_count: Some(clamp_i32(manifest.row_count)),
                    column_count: Some(clamp_i32(manifest.column_count)),
                    file_rel_path: String::new(),
                    payload_mode: PayloadMode::Copy,
                    source_path: None,
                    file_size: None,
                    structured: true,
                    binding: ArchiveBinding {
                        promoted_from: None,
                        source_connection_id: None,
                        source_table: Some(format!("{source_schema}.{source_table}")),
                    },
                    scope: "project".to_string(),
                };
                let created = store
                    .insert_table_asset_with_version(
                        input,
                        &snapshot.analytics_table_ref(),
                        &manifest,
                        &snapshot,
                        Some(&detail),
                    )
                    .await?;
                Ok(ArchiveTableOutcome {
                    resource_id: created.id,
                    name: created.name,
                    version: created.version,
                    snapshot_id: snapshot.snapshot_id,
                    manifest_id: manifest.manifest_id,
                    created_new_version: true,
                    source_consumed: false,
                })
            }
        }
    }
    .await;
    let outcome = match outcome {
        Ok(outcome) => outcome,
        Err(error) => {
            // 表形态的物理快照先于元数据落库：元数据事务失败时，这张表不会被
            // `table_snapshots` 引用，GC 也看不到它。只清本次新建的那张，复用快照不受影响。
            // parquet 形态的 blob 是内容寻址的，天然去重、由 CAS mark-sweep 收孤儿，
            // 这里没有可补偿的表名。
            if let Some(table) = created_physical {
                drop_table_best_effort(duckdb, "rds_archive", &table).await;
            }
            return Err(error);
        }
    };

    // 源表是否要消费，靠“源表 == 快照落点”守卫判断“别删自己”。
    // 这里传**快照落点**（表形态 `arc_<snapshot>`、parquet 形态 sha256），不能传
    // `tsnap_<uuid>` 这个快照标识：传错会让守卫永远成立，把同一张表 DROP 两次，
    // 也让 `source_consumed` 失真。
    let consumed = consume_source_if_needed(
        duckdb,
        request.consume_source,
        &source_schema,
        &source_table,
        &snapshot_ref,
    )
    .await;
    Ok(ArchiveTableOutcome {
        source_consumed: consumed,
        ..outcome
    })
}

/// 宿主入口：按项目根打开项目库（带短重试）后归档。
///
/// 仅给后台 worker 用；UI 线程已有项目写连接时不要走这里，避免再开文件连接。
pub async fn archive_table_at(
    project_root: &std::path::Path,
    request: &ArchiveTableRequest,
) -> Result<ArchiveTableOutcome, CoreError> {
    const ATTEMPTS: usize = 3;
    let mut last = String::new();
    for attempt in 0..ATTEMPTS {
        match ProjectDatabaseManager::open(project_root, 4).await {
            Ok(manager) => {
                let store = AnalyticsResourceStore::new(manager.sqlite_pool());
                let duckdb = manager
                    .duckdb_conn()
                    .ok_or_else(|| user_err("项目 DuckDB 写连接未就绪"))?;
                return archive_table(&store, &duckdb, request).await;
            }
            Err(error) => {
                let text = error.to_string();
                let busy =
                    text.contains("另一个程序正在使用此文件") || text.contains("already open");
                last = if busy {
                    format!("项目分析库正被别的操作占用（{text}）")
                } else {
                    format!("打开项目库失败：{text}")
                };
                if !busy {
                    return Err(user_err(&last));
                }
                if attempt + 1 < ATTEMPTS {
                    tokio::time::sleep(std::time::Duration::from_millis(150)).await;
                }
            }
        }
    }
    Err(user_err(&format!("{last}；请稍后重试")))
}

/// 统一快照可用性校验：物理表在 → `live`；不在 → 先落 `missing` 再明确报错。
///
/// 设计口径（`table-asset-snapshot-design.md` §3.1-4 / §7.6）：任何读取快照的入口都不能
/// 静默回退。物理缺失有两种来历——被 GC 裁掉、被人为/崩溃删掉——无论哪种，只要版本行还
/// 指着它，就必须把 `state` 落成 `missing`，下一次读才会明确拒绝而不是拿空表凑数。
///
/// 状态只在**发生变化**时写库：正常读取不产生额外写，`verified_at` 记录的是最后一次
/// 状态翻转的核对时刻。
pub async fn ensure_snapshot_usable(
    store: &AnalyticsResourceStore,
    duckdb: &Arc<ProjectDuckdbConnection>,
    snapshot: &TableSnapshot,
) -> Result<(), CoreError> {
    let live = {
        let handle = duckdb.acquire().await?;
        let guard = handle.lock().await;
        let conn = guard
            .as_ref()
            .ok_or_else(|| user_err("项目 DuckDB 写连接未就绪"))?;
        // 表形态查 catalog、parquet 形态查 CAS blob，判据在这一处收口。
        snapshot_present(conn, snapshot)?
    };
    if live {
        if snapshot.state != SnapshotState::Live {
            store
                .set_snapshot_state(&snapshot.snapshot_id, SnapshotState::Live)
                .await?;
        }
        return Ok(());
    }
    if snapshot.state != SnapshotState::Missing {
        store
            .set_snapshot_state(&snapshot.snapshot_id, SnapshotState::Missing)
            .await?;
    }
    Err(user_err(&format!(
        "该版本快照已缺失/被裁剪（{}），无法读取",
        snapshot_label(snapshot)
    )))
}

/// 只有 `store` 的可用性校验（恢复路径用）：`state` 不是 `live` 就拒绝。
///
/// 为什么恢复不做物理核对：恢复不搬数据，只是把 head 指回旧快照，而这条件跑在
/// 后台作业里（`jobs::version` 现开 service，手上没有项目 DuckDB 写连接），现开
/// 第二个写连接会和主连接抢同一分析库的文件锁。代价是一个窄窗口：`state` 仍为
/// `live` 但物理表已被删时，恢复会成功——**下一次真正读**（检出 / 分析 / 对比）
/// 会走 `ensure_snapshot_usable`，那时落 `missing` 并明确拒绝。宁可恢复先成功、
/// 读取时明确报缺，也不在这里凭状态猜。
fn ensure_snapshot_not_missing(snapshot: &TableSnapshot) -> Result<(), CoreError> {
    if snapshot.state == SnapshotState::Live {
        return Ok(());
    }
    Err(user_err(&format!(
        "该版本快照已缺失/被裁剪（{}），无法恢复",
        snapshot_label(snapshot)
    )))
}

/// 恢复历史版本：**新生成一版指向旧快照**，零复制，不改写历史版本号。
pub async fn restore_table_asset_version(
    store: &AnalyticsResourceStore,
    asset_id: &str,
    version: i32,
) -> Result<ArchiveTableOutcome, CoreError> {
    let current = store.get_resource_by_id(asset_id).await?;
    if current.deleted_at.is_some() {
        return Err(user_err("资产已删除，不能恢复"));
    }
    if ArchiveKind::resolve(&current.kind, current.analytics_table.as_deref())
        != ArchiveKind::AnalyticsTable
    {
        return Err(user_err("该资产不是表资产，不能用表快照恢复"));
    }
    if current.version == version {
        return Ok(ArchiveTableOutcome {
            resource_id: current.id,
            name: current.name,
            version: current.version,
            snapshot_id: current.analytics_table.clone().unwrap_or_default(),
            manifest_id: current.content_hash.clone().unwrap_or_default(),
            created_new_version: false,
            source_consumed: false,
        });
    }
    let target = store
        .table_asset_version(asset_id, version)
        .await?
        .ok_or_else(|| user_err(&format!("资产 {asset_id} 没有 v{version} 快照")))?;
    let manifest = store
        .table_manifest(&target.manifest_id)
        .await?
        .ok_or_else(|| user_err(&format!("v{version} 的 manifest 不存在")))?;
    let snapshot = store
        .table_snapshot(&target.snapshot_id)
        .await?
        .ok_or_else(|| user_err(&format!("v{version} 的快照不存在")))?;
    // 校验必须在这里、提交之前：回退是"把 head 指回旧快照"，快照没了就没有可指的实体。
    // 与检出 / 分析 / 对比同一口径：缺表时明确拒绝，不再拿空表凑数。
    ensure_snapshot_not_missing(&snapshot)?;
    let new_version = current.version + 1;
    let detail = format!("恢复 v{version} 的冻结快照为 v{new_version}");
    let input = NewTableVersion {
        asset_id: current.id.clone(),
        version: new_version,
        parent_version: Some(current.version),
        manifest,
        snapshot: snapshot_draft(snapshot),
    };
    let updated = store
        .commit_table_version_to_head(&input, TimelineEventKind::Restored, Some(&detail), None)
        .await?;
    Ok(ArchiveTableOutcome {
        resource_id: updated.id,
        name: updated.name,
        version: updated.version,
        snapshot_id: input.snapshot.snapshot_id,
        manifest_id: input.manifest.manifest_id,
        created_new_version: true,
        source_consumed: false,
    })
}

/// 把当前版本的不可变快照复制到 `rds_work` 工作表，并写 active 租约。
pub async fn checkout_table_asset(
    store: &AnalyticsResourceStore,
    duckdb: &Arc<ProjectDuckdbConnection>,
    asset_id: &str,
) -> Result<TableCheckoutOutcome, CoreError> {
    let current = store.get_resource_by_id(asset_id).await?;
    if current.deleted_at.is_some() {
        return Err(user_err("资产已删除，不能检出"));
    }
    if ArchiveKind::resolve(&current.kind, current.analytics_table.as_deref())
        != ArchiveKind::AnalyticsTable
    {
        return Err(user_err("该资产不是表资产，不能检出工作表"));
    }
    if let Some(lease) = store.active_table_lease(asset_id).await? {
        return Err(user_err(&format!(
            "该资产已有活跃工作表 {}.{}（租约 {}）",
            lease.work_schema, lease.work_table, lease.lease_id
        )));
    }
    let version = store
        .table_asset_version(asset_id, current.version)
        .await?
        .ok_or_else(|| user_err("当前版本没有快照索引"))?;
    let snapshot = store
        .table_snapshot(&version.snapshot_id)
        .await?
        .ok_or_else(|| user_err("当前版本的快照不存在"))?;
    // 与回退同一口径：缺表先落 missing 再拒绝，不把"打不开"留到 CTAS 里变成模糊的 DuckDB 报错。
    ensure_snapshot_usable(store, duckdb, &snapshot).await?;

    let token = uuid::Uuid::new_v4().simple().to_string();
    let work_schema = "rds_work".to_string();
    let work_table = work_table_name(asset_id, &token);
    {
        let handle = duckdb.acquire().await?;
        let guard = handle.lock().await;
        let conn = guard
            .as_ref()
            .ok_or_else(|| user_err("项目 DuckDB 写连接未就绪"))?;
        if !snapshot_present(conn, &snapshot)? {
            return Err(user_err("快照数据不在本机，无法检出"));
        }
        copy_snapshot_to(conn, &snapshot, &work_schema, &work_table)?;
    }

    let lease = match store
        .create_table_lease(asset_id, current.version, &work_schema, &work_table)
        .await
    {
        Ok(lease) => lease,
        Err(error) => {
            drop_table_best_effort(duckdb, &work_schema, &work_table).await;
            return Err(error);
        }
    };
    Ok(TableCheckoutOutcome {
        resource_id: current.id,
        base_version: current.version,
        lease_id: lease.lease_id,
        work_schema,
        work_table,
    })
}

/// 再归档：把工作表冻结成新快照，消费租约并删除工作表。
pub async fn consume_table_checkout(
    store: &AnalyticsResourceStore,
    duckdb: &Arc<ProjectDuckdbConnection>,
    asset_id: &str,
) -> Result<TableConsumeOutcome, CoreError> {
    let current = store.get_resource_by_id(asset_id).await?;
    let lease: TableCheckoutLease = store
        .active_table_lease(asset_id)
        .await?
        .ok_or_else(|| user_err("该资产没有活跃工作表，不能再归档"))?;
    if current.version != lease.base_version {
        return Err(user_err(&format!(
            "资产当前是 v{}，与工作表基准 v{} 不一致；请重新检出",
            current.version, lease.base_version
        )));
    }

    let (manifest, snapshot, unchanged, created_physical) = {
        let handle = duckdb.acquire().await?;
        let guard = handle.lock().await;
        let conn = guard
            .as_ref()
            .ok_or_else(|| user_err("项目 DuckDB 写连接未就绪"))?;
        if !table_exists(conn, &lease.work_schema, &lease.work_table) {
            return Err(user_err("工作表不存在，无法再归档"));
        }
        let manifest = manifest_for_table(conn, &lease.work_schema, &lease.work_table)?;
        let base = store
            .table_asset_version(asset_id, lease.base_version)
            .await?
            .ok_or_else(|| user_err("工作表基准版本没有快照索引"))?;
        if base.manifest_id == manifest.manifest_id {
            (manifest, None, true, None)
        } else {
            let reusable = match store
                .table_snapshot_for_manifest(&manifest.manifest_id, SnapshotInstance::Project)
                .await
            {
                Ok(Some(snapshot)) => {
                    if snapshot_present(conn, &snapshot)? {
                        Some(snapshot)
                    } else {
                        None
                    }
                }
                Ok(None) | Err(_) => None,
            };
            let created = reusable.is_none();
            let snapshot = match reusable {
                Some(snapshot) => snapshot_draft(snapshot),
                None => {
                    let snapshot_id = new_snapshot_id();
                    let physical_table = snapshot_table_name(&snapshot_id);
                    copy_table(
                        conn,
                        &lease.work_schema,
                        &lease.work_table,
                        "rds_archive",
                        &physical_table,
                    )?;
                    NewTableSnapshot::physical(
                        snapshot_id,
                        SnapshotInstance::Project,
                        "rds_archive",
                        physical_table,
                    )
                }
            };
            // 只清“本次新建”的那张物理表：复用已有快照时，这张表是别的版本/资产还在用的，
            // 提交失败也不能删（archive_table 的同一口径）。
            let created_physical = created.then(|| snapshot.physical_table.clone());
            (manifest, Some(snapshot), false, created_physical)
        }
    };

    if unchanged {
        store
            .consume_table_lease(&lease.lease_id, current.version)
            .await?;
        let work_dropped = drop_table(duckdb, &lease.work_schema, &lease.work_table)
            .await
            .is_ok();
        return Ok(TableConsumeOutcome {
            resource_id: current.id,
            version: current.version,
            snapshot_id: store
                .table_asset_version(asset_id, current.version)
                .await?
                .map(|version| version.snapshot_id)
                .unwrap_or_default(),
            manifest_id: manifest.manifest_id,
            created_new_version: false,
            work_dropped,
        });
    }

    let snapshot = snapshot.expect("变化时必须生成快照");
    let new_version = current.version + 1;
    let detail = format!("再归档工作表 {} 为 v{new_version}", lease.work_table);
    let input = NewTableVersion {
        asset_id: current.id.clone(),
        version: new_version,
        parent_version: Some(current.version),
        manifest: manifest.clone(),
        snapshot: snapshot.clone(),
    };
    let updated = match store
        .commit_table_version_to_head(
            &input,
            TimelineEventKind::Updated,
            Some(&detail),
            Some(&lease.lease_id),
        )
        .await
    {
        Ok(updated) => updated,
        Err(error) => {
            // 复用快照（`created_physical == None`）时的物理表不属于本次调用，
            // 删掉会把其它版本一起打成“指向不存在的表”。只补偿本次新建的那张。
            if let Some(table) = created_physical.as_deref() {
                drop_table_best_effort(duckdb, "rds_archive", table).await;
            }
            return Err(error);
        }
    };
    let work_dropped = drop_table(duckdb, &lease.work_schema, &lease.work_table)
        .await
        .is_ok();
    Ok(TableConsumeOutcome {
        resource_id: updated.id,
        version: updated.version,
        snapshot_id: snapshot.snapshot_id,
        manifest_id: manifest.manifest_id,
        created_new_version: true,
        work_dropped,
    })
}

/// 放弃 checkout：租约标 abandoned，工作表删除。
pub async fn abandon_table_checkout(
    store: &AnalyticsResourceStore,
    duckdb: &Arc<ProjectDuckdbConnection>,
    asset_id: &str,
) -> Result<TableCheckoutLease, CoreError> {
    let lease = store
        .active_table_lease(asset_id)
        .await?
        .ok_or_else(|| user_err("该资产没有活跃工作表"))?;
    store.abandon_table_lease(&lease.lease_id).await?;
    let _ = drop_table(duckdb, &lease.work_schema, &lease.work_table).await;
    Ok(lease)
}

/// 表结构 + 数据指纹 → manifest。
pub fn manifest_for_table(
    conn: &duckdb::Connection,
    schema: &str,
    table: &str,
) -> Result<TableManifest, CoreError> {
    manifest_for_source(conn, &qualified_name(schema, table))
}

/// 对任意“可 FROM 的源”算 manifest：物理表、`read_parquet('<路径>')`、
/// `read_csv(...)` 都算。文件型升级（源本身不是表）必须走这条。
pub fn manifest_for_source(
    conn: &duckdb::Connection,
    source: &str,
) -> Result<TableManifest, CoreError> {
    // `DESCRIBE read_csv(...)` 是语法错误，表函数必须写成 `DESCRIBE SELECT * FROM ...`。
    let mut stmt = conn
        .prepare(&format!("DESCRIBE SELECT * FROM {source}"))
        .map_err(|error| db_err("describe", error))?;
    let rows = stmt
        .query_map([], |row| {
            Ok(TableColumn::new(
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?.eq_ignore_ascii_case("YES"),
                row.get::<_, Option<String>>(4)?,
                0,
            ))
        })
        .map_err(|error| db_err("describe_rows", error))?;
    let mut columns = Vec::new();
    for (ordinal, row) in rows.enumerate() {
        let mut column = row.map_err(|error| db_err("describe_row", error))?;
        column.ordinal = i32::try_from(ordinal).unwrap_or(i32::MAX);
        columns.push(column);
    }
    let schema_model = TableSchema::new(columns)?;

    let hash_args = schema_model
        .columns
        .iter()
        .map(|column| quote_ident(&column.name))
        .collect::<Vec<_>>()
        .join(", ");
    let fingerprint_sql = format!(
        "SELECT count(*) AS rows, \
         CAST(COALESCE(sum(hash({hash_args})),0) AS VARCHAR) AS sum_hash, \
         CAST(COALESCE(bit_xor(hash({hash_args})),0) AS VARCHAR) AS xor_hash, \
         CAST(min(hash({hash_args})) AS VARCHAR) AS min_hash, \
         CAST(max(hash({hash_args})) AS VARCHAR) AS max_hash \
         FROM {source}"
    );
    let (row_count, sum_hash, xor_hash, min_hash, max_hash) = conn
        .query_row(&fingerprint_sql, [], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, Option<String>>(4)?,
            ))
        })
        .map_err(|error| db_err("fingerprint", error))?;
    let data = DataFingerprint::new(
        row_count,
        i64::try_from(schema_model.columns.len()).unwrap_or(i64::MAX),
        sum_hash,
        xor_hash,
        min_hash,
        max_hash,
    );
    TableManifest::build(&schema_model, &data)
}

/// 物理表是否存在（当前 catalog 内）。
pub fn table_exists(conn: &duckdb::Connection, schema: &str, table: &str) -> bool {
    conn.prepare(&format!(
        "SELECT * FROM {} LIMIT 0",
        qualified_name(schema, table)
    ))
    .is_ok()
}

/// 快照在**本机**是否真有数据：表形态查 catalog，parquet 形态查 CAS blob。
///
/// 两种形态的“存在”完全不在一个地方——表在项目库里，blob 在系统 CAS 里，
/// 所以任何“这个版本还能不能读”的判断都必须走这里，不能各自 `table_exists`。
pub fn snapshot_present(
    conn: &duckdb::Connection,
    snapshot: &TableSnapshot,
) -> Result<bool, CoreError> {
    match snapshot.parquet_sha256() {
        Some(sha256) => Ok(system_table_cas()?.has(sha256)),
        None => Ok(table_exists(
            conn,
            &snapshot.physical_schema,
            &snapshot.physical_table,
        )),
    }
}

/// 把快照物化成目标 schema 下的一张表（检出 / 复用 / 恢复走的同一条路）。
///
/// parquet 形态用 `read_parquet` 做 CTAS，路径在打开时才由本机 CAS 根拼出来，
/// 库里只留 sha256 —— 这样项目跨机器打开时不会带着别人的绝对路径。
fn copy_snapshot_to(
    conn: &duckdb::Connection,
    snapshot: &TableSnapshot,
    dest_schema: &str,
    dest_table: &str,
) -> Result<(), CoreError> {
    let source = match snapshot.parquet_sha256() {
        Some(sha256) => system_table_cas()?.read_expr(sha256)?,
        None => qualified_name(&snapshot.physical_schema, &snapshot.physical_table),
    };
    conn.execute_batch(&format!(
        "CREATE SCHEMA IF NOT EXISTS {};\nCREATE TABLE {} AS SELECT * FROM {};",
        quote_ident(dest_schema),
        qualified_name(dest_schema, dest_table),
        source,
    ))
    .map_err(|error| db_err("copy_snapshot", error))
}

/// 报错文案里的快照定位：表形态给 `schema.table`，parquet 形态给 blob 前缀。
fn snapshot_label(snapshot: &TableSnapshot) -> String {
    match snapshot.parquet_sha256() {
        Some(sha256) => format!("parquet {}", &sha256[..sha256.len().min(12)]),
        None => qualified_name(&snapshot.physical_schema, &snapshot.physical_table),
    }
}

/// 项目侧的冻结动作：把源表复制成 `rds_archive` 下的一张只读快照表。
fn copy_table(
    conn: &duckdb::Connection,
    source_schema: &str,
    source_table: &str,
    dest_schema: &str,
    dest_table: &str,
) -> Result<(), CoreError> {
    conn.execute_batch(&format!(
        "CREATE SCHEMA IF NOT EXISTS {};\nCREATE TABLE {} AS SELECT * FROM {};",
        quote_ident(dest_schema),
        qualified_name(dest_schema, dest_table),
        qualified_name(source_schema, source_table),
    ))
    .map_err(|error| db_err("copy_table", error))
}

async fn drop_table(
    duckdb: &Arc<ProjectDuckdbConnection>,
    schema: &str,
    table: &str,
) -> Result<(), CoreError> {
    let handle = duckdb.acquire().await?;
    let guard = handle.lock().await;
    let conn = guard
        .as_ref()
        .ok_or_else(|| user_err("项目 DuckDB 写连接未就绪"))?;
    conn.execute_batch(&format!(
        "DROP TABLE IF EXISTS {}",
        qualified_name(schema, table)
    ))
    .map_err(|error| db_err("drop_table", error))
}

async fn drop_table_best_effort(duckdb: &Arc<ProjectDuckdbConnection>, schema: &str, table: &str) {
    if let Err(error) = drop_table(duckdb, schema, table).await {
        tracing::warn!(schema, table, error = %error, "清理物理表失败");
    }
}

async fn consume_source_if_needed(
    duckdb: &Arc<ProjectDuckdbConnection>,
    consume_source: bool,
    source_schema: &str,
    source_table: &str,
    snapshot_table: &str,
) -> bool {
    if !consume_source || source_schema == "rds_archive" || source_table == snapshot_table {
        return false;
    }
    match drop_table(duckdb, source_schema, source_table).await {
        Ok(()) => true,
        Err(error) => {
            tracing::warn!(
                schema = source_schema,
                table = source_table,
                error = %error,
                "归档已提交，但消费源表失败"
            );
            false
        }
    }
}

fn new_snapshot_id() -> String {
    format!("tsnap_{}", uuid::Uuid::new_v4().simple())
}

fn snapshot_draft(snapshot: crate::store::table_asset::TableSnapshot) -> NewTableSnapshot {
    NewTableSnapshot {
        snapshot_id: snapshot.snapshot_id,
        instance: snapshot.instance,
        storage: snapshot.storage,
        physical_schema: snapshot.physical_schema,
        physical_table: snapshot.physical_table,
    }
}

fn qualified_name(schema: &str, table: &str) -> String {
    let schema_ref = schema
        .split('.')
        .map(quote_ident)
        .collect::<Vec<_>>()
        .join(".");
    format!("{schema_ref}.{}", quote_ident(table))
}

fn quote_ident(text: &str) -> String {
    format!("\"{}\"", text.replace('"', "\"\""))
}

fn clamp_i32(value: i64) -> i32 {
    i32::try_from(value).unwrap_or(i32::MAX)
}

fn user_err(reason: &str) -> CoreError {
    CoreError::common(CommonError::General(reason.to_string()))
}

fn db_err(operation: &str, reason: impl std::fmt::Display) -> CoreError {
    CoreError::storage(StorageError::Persistence {
        store: "table_asset_snapshots".to_string(),
        operation: operation.to_string(),
        reason: reason.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::table_asset::SnapshotStorage;
    use engine::persistence::ProjectDatabaseManager;

    struct Env {
        dir: std::path::PathBuf,
        manager: ProjectDatabaseManager,
        store: AnalyticsResourceStore,
        duckdb: Arc<ProjectDuckdbConnection>,
    }

    async fn env(tag: &str) -> Env {
        let dir = crate::tests::temp_project_dir(tag);
        let manager = ProjectDatabaseManager::open(&dir, 2)
            .await
            .expect("open project");
        let store = AnalyticsResourceStore::new(manager.sqlite_pool());
        let duckdb = manager.duckdb_conn().expect("write handle");
        Env {
            dir,
            manager,
            store,
            duckdb,
        }
    }

    fn cleanup(env: Env) {
        let Env {
            dir,
            manager,
            store,
            duckdb,
        } = env;
        drop(store);
        drop(duckdb);
        drop(manager);
        let _ = std::fs::remove_dir_all(dir);
    }

    async fn exec(duckdb: &Arc<ProjectDuckdbConnection>, sql: &str) {
        let handle = duckdb.acquire().await.expect("acquire");
        let guard = handle.lock().await;
        guard
            .as_ref()
            .expect("conn")
            .execute_batch(sql)
            .expect("exec");
    }

    async fn query_count(duckdb: &Arc<ProjectDuckdbConnection>, sql: &str) -> i64 {
        let handle = duckdb.acquire().await.expect("acquire");
        let guard = handle.lock().await;
        guard
            .as_ref()
            .expect("conn")
            .query_row(sql, [], |row| row.get(0))
            .expect("count")
    }

    async fn exists(duckdb: &Arc<ProjectDuckdbConnection>, schema: &str, table: &str) -> bool {
        let handle = duckdb.acquire().await.expect("acquire");
        let guard = handle.lock().await;
        table_exists(guard.as_ref().expect("conn"), schema, table)
    }

    /// 删掉某个快照在项目库里的物理表，模拟“快照被裁剪 / 表已不在”。
    async fn drop_snapshot_table(env: &Env, snapshot_id: &str) {
        exec(
            &env.duckdb,
            &format!(
                "DROP TABLE rds_archive.{};",
                quote_ident(&snapshot_table_name(snapshot_id))
            ),
        )
        .await;
    }

    fn archive_request(name: &str, table: &str) -> ArchiveTableRequest {
        ArchiveTableRequest {
            name: name.to_string(),
            source_schema: "main".to_string(),
            source_table: table.to_string(),
            asset_id: None,
            consume_source: true,
        }
    }

    #[tokio::test]
    async fn same_name_without_asset_id_refuses_to_append_a_different_source() {
        let env = env("ta_identity").await;
        exec(
            &env.duckdb,
            "CREATE TABLE main.orders AS SELECT 1::BIGINT AS id, 'a'::VARCHAR AS side;",
        )
        .await;
        let first = archive_table(&env.store, &env.duckdb, &archive_request("订单", "orders"))
            .await
            .expect("first archive");

        exec(
            &env.duckdb,
            "CREATE TABLE main.orders_v2 AS SELECT 1::BIGINT AS id, 'b'::VARCHAR AS side;",
        )
        .await;
        let error = archive_table(
            &env.store,
            &env.duckdb,
            &archive_request("订单", "orders_v2"),
        )
        .await
        .expect_err("同名但未指定 asset_id 必须拒绝");
        assert!(
            error.to_string().contains("asset_id"),
            "错误要告诉调用方显式指定资产 id，实际：{error}"
        );
        assert!(
            env.store
                .table_asset_version(&first.resource_id, 2)
                .await
                .expect("read versions")
                .is_none(),
            "不得把不同源表静默接成 v2"
        );
        cleanup(env);
    }

    /// 元数据事务失败时的补偿：物理快照（`rds_archive.arc_*`）先于元数据落库，
    /// 事务失败后这张表不会被任何行引用，必须由本次调用自己删掉。
    #[tokio::test]
    async fn metadata_failure_drops_the_physical_snapshot_created_by_this_call() {
        let env = env("ta_physics_rollback").await;
        exec(
            &env.duckdb,
            "CREATE TABLE main.orders AS SELECT 1::BIGINT AS id, 'a'::VARCHAR AS side;",
        )
        .await;
        let first = archive_table(
            &env.store,
            &env.duckdb,
            &archive_request("回滚表", "orders"),
        )
        .await
        .expect("archive v1");

        // 换一份内容（manifest 不同），再让版本行 v2 提前存在：下一次归档算出的
        // v2 会撞唯一约束，元数据事务失败，但物理快照在这之前已经建好了。
        exec(
            &env.duckdb,
            "CREATE TABLE main.orders AS SELECT 2::BIGINT AS id, 'b'::VARCHAR AS side;",
        )
        .await;
        {
            let conn = env
                .manager
                .sqlite_pool()
                .acquire()
                .await
                .expect("sqlite conn");
            conn.inner()
                .expect("sqlite inner")
                .execute(
                    "INSERT INTO table_asset_versions \
                     (asset_id, version, snapshot_id, manifest_id, parent_version, created_at) \
                     VALUES (?1, 2, ?2, ?3, 1, '2026-11-27T00:00:00Z')",
                    rusqlite::params![&first.resource_id, &first.snapshot_id, &first.manifest_id,],
                )
                .expect("seed conflicting v2 row");
        }
        let before = query_count(
            &env.duckdb,
            "SELECT count(*) FROM information_schema.tables WHERE table_schema = 'rds_archive'",
        )
        .await;
        assert_eq!(before, 1, "首次归档后应恰有一张 rds_archive 快照表");

        let request = ArchiveTableRequest {
            name: "回滚表".to_string(),
            source_schema: "main".to_string(),
            source_table: "orders".to_string(),
            asset_id: Some(first.resource_id.clone()),
            consume_source: false,
        };
        let error = archive_table(&env.store, &env.duckdb, &request)
            .await
            .expect_err("预占 v2 必须让元数据提交失败");
        assert!(
            error.to_string().contains("版本 2") || error.to_string().contains("重复提交"),
            "失败要指向版本冲突：{error}"
        );
        assert_eq!(
            query_count(
                &env.duckdb,
                "SELECT count(*) FROM information_schema.tables WHERE table_schema = 'rds_archive'",
            )
            .await,
            before,
            "本次新建的物理快照必须被补偿删除"
        );
        cleanup(env);
    }

    /// 内容与 head 完全相同时走 `same_as_head` 早退分支：源表**仍然**必须被消费，
    /// 且 `source_consumed` 不能谎报 false（否则调用方会以为表还在，重复归档同一张表）。
    #[tokio::test]
    async fn rearchiving_identical_content_still_consumes_the_source() {
        let env = env("ta_same_head_consume").await;
        exec(
            &env.duckdb,
            "CREATE TABLE main.orders AS SELECT 1::BIGINT AS id;",
        )
        .await;
        let v1 = archive_table(
            &env.store,
            &env.duckdb,
            &archive_request("同内容再归档", "orders"),
        )
        .await
        .expect("archive v1");
        assert!(v1.source_consumed, "首次归档必须消费源表");
        assert!(
            !exists(&env.duckdb, "main", "orders").await,
            "首次归档后源表不应存在"
        );

        exec(
            &env.duckdb,
            "CREATE TABLE main.orders AS SELECT 1::BIGINT AS id;",
        )
        .await;
        let again = archive_table(
            &env.store,
            &env.duckdb,
            &ArchiveTableRequest {
                name: String::new(),
                source_schema: "main".to_string(),
                source_table: "orders".to_string(),
                asset_id: Some(v1.resource_id.clone()),
                consume_source: true,
            },
        )
        .await
        .expect("同内容再归档");
        assert!(!again.created_new_version, "同内容不应产生新版本");
        assert_eq!(again.version, 1);
        assert!(again.source_consumed, "同内容再归档也必须消费源表");
        assert!(
            !exists(&env.duckdb, "main", "orders").await,
            "同内容再归档后源表同样不应存在"
        );
        cleanup(env);
    }

    #[tokio::test]
    async fn restore_refuses_when_the_snapshot_is_marked_missing() {
        let env = env("ta_restore_missing").await;
        exec(
            &env.duckdb,
            "CREATE TABLE main.orders AS SELECT 1::BIGINT AS id;",
        )
        .await;
        let v1 = archive_table(
            &env.store,
            &env.duckdb,
            &archive_request("缺表回退", "orders"),
        )
        .await
        .expect("archive v1");
        exec(
            &env.duckdb,
            "CREATE TABLE main.orders AS SELECT 2::BIGINT AS id;",
        )
        .await;
        let v2 = archive_table(
            &env.store,
            &env.duckdb,
            &ArchiveTableRequest {
                name: String::new(),
                source_schema: "main".to_string(),
                source_table: "orders".to_string(),
                asset_id: Some(v1.resource_id.clone()),
                consume_source: true,
            },
        )
        .await
        .expect("archive v2");
        assert_eq!(v2.version, 2);

        // 快照被裁掉后由 GC / 读取路径落 missing（恢复本身不做物理核对，见
        // `ensure_snapshot_not_missing` 的注释）。
        env.store
            .set_snapshot_state(&v1.snapshot_id, SnapshotState::Missing)
            .await
            .expect("mark missing");

        let error = restore_table_asset_version(&env.store, &v1.resource_id, 1)
            .await
            .expect_err("快照落 missing 后回退必须明确拒绝");
        assert!(
            error.to_string().contains("缺失"),
            "错误要说明快照缺失，实际：{error}"
        );
        assert_eq!(
            env.store
                .get_resource_by_id(&v1.resource_id)
                .await
                .expect("row")
                .version,
            2,
            "回退失败不得改动 head"
        );
        cleanup(env);
    }

    /// 边界（诚实记录）：`state` 仍为 live 但物理快照已被删时，恢复会成功——
    /// 它不搬数据、后台作业也拿不到写连接。真正的兜底在**下一次读**：检出会落
    /// missing 并拒绝，不会拿空表凑数。
    #[tokio::test]
    async fn restore_of_a_live_but_vanished_snapshot_fails_at_the_next_read() {
        let env = env("ta_restore_vanished").await;
        exec(
            &env.duckdb,
            "CREATE TABLE main.orders AS SELECT 1::BIGINT AS id;",
        )
        .await;
        let v1 = archive_table(
            &env.store,
            &env.duckdb,
            &archive_request("缺表回退2", "orders"),
        )
        .await
        .expect("archive v1");
        exec(
            &env.duckdb,
            "CREATE TABLE main.orders AS SELECT 2::BIGINT AS id;",
        )
        .await;
        archive_table(
            &env.store,
            &env.duckdb,
            &ArchiveTableRequest {
                name: String::new(),
                source_schema: "main".to_string(),
                source_table: "orders".to_string(),
                asset_id: Some(v1.resource_id.clone()),
                consume_source: true,
            },
        )
        .await
        .expect("archive v2");
        drop_snapshot_table(&env, &v1.snapshot_id).await;

        let restored = restore_table_asset_version(&env.store, &v1.resource_id, 1)
            .await
            .expect("state 仍为 live 时恢复本身放行（只改指向，不搬数据）");
        assert_eq!(restored.version, 3);

        let error = checkout_table_asset(&env.store, &env.duckdb, &v1.resource_id)
            .await
            .expect_err("指向缺失快照的版本在读取时必须明确拒绝");
        assert!(
            error.to_string().contains("缺失"),
            "错误要说明快照缺失，实际：{error}"
        );
        assert_eq!(
            env.store
                .table_snapshot(&v1.snapshot_id)
                .await
                .expect("read snapshot")
                .expect("snapshot row")
                .state,
            SnapshotState::Missing,
            "读取时发现物理缺失必须落 missing"
        );
        cleanup(env);
    }

    #[tokio::test]
    async fn checkout_refuses_and_marks_missing_when_the_physical_snapshot_is_gone() {
        let env = env("ta_checkout_missing").await;
        exec(
            &env.duckdb,
            "CREATE TABLE main.orders AS SELECT 1::BIGINT AS id;",
        )
        .await;
        let archived = archive_table(
            &env.store,
            &env.duckdb,
            &archive_request("缺表检出", "orders"),
        )
        .await
        .expect("archive");
        drop_snapshot_table(&env, &archived.snapshot_id).await;

        let error = checkout_table_asset(&env.store, &env.duckdb, &archived.resource_id)
            .await
            .expect_err("物理快照被删后检出必须明确拒绝");
        assert!(
            error.to_string().contains("缺失"),
            "错误要说明快照缺失，实际：{error}"
        );
        let snapshot = env
            .store
            .table_snapshot(&archived.snapshot_id)
            .await
            .expect("read snapshot")
            .expect("snapshot row");
        assert_eq!(snapshot.state, SnapshotState::Missing);
        cleanup(env);
    }

    #[tokio::test]
    async fn archive_freezes_an_immutable_snapshot_and_consumes_source() {
        let env = env("ta_archive").await;
        exec(
            &env.duckdb,
            "CREATE TABLE main.orders AS SELECT 1::BIGINT AS id, 'a'::VARCHAR AS side \
             UNION ALL SELECT 2, 'b';",
        )
        .await;

        let outcome = archive_table(
            &env.store,
            &env.duckdb,
            &archive_request("订单快照", "orders"),
        )
        .await
        .expect("archive");

        assert_eq!(outcome.version, 1);
        assert!(outcome.source_consumed, "显式归档消费源表");
        let row = env
            .store
            .get_resource_by_id(&outcome.resource_id)
            .await
            .expect("row");
        assert_eq!(
            ArchiveKind::resolve(&row.kind, row.analytics_table.as_deref()),
            ArchiveKind::AnalyticsTable
        );
        let snapshot = env
            .store
            .table_snapshot(&outcome.snapshot_id)
            .await
            .expect("read snapshot")
            .expect("snapshot row");
        let snapshot_table = snapshot_table_name(&outcome.snapshot_id);
        assert_eq!(snapshot.storage, SnapshotStorage::Table);
        assert_eq!(
            row.analytics_table.as_deref(),
            Some(snapshot_table.as_str()),
            "项目侧登记列写物理快照表名，不写 cas: 前缀"
        );
        assert!(!exists(&env.duckdb, "main", "orders").await, "源表已被消费");
        assert_eq!(
            query_count(
                &env.duckdb,
                &format!(
                    "SELECT count(*) FROM {}",
                    qualified_name("rds_archive", &snapshot_table)
                )
            )
            .await,
            2,
            "快照表里必须是那两行"
        );
        let version = env
            .store
            .table_asset_version(&outcome.resource_id, 1)
            .await
            .expect("version")
            .expect("version row");
        let manifest = env
            .store
            .table_manifest(&version.manifest_id)
            .await
            .expect("manifest")
            .expect("manifest row");
        assert_eq!(manifest.row_count, 2);
        cleanup(env);
    }

    #[tokio::test]
    async fn checkout_consume_and_restore_keep_snapshots() {
        let env = env("ta_flow").await;
        exec(
            &env.duckdb,
            "CREATE TABLE main.orders AS SELECT 1::BIGINT AS id, 10::DOUBLE AS amount;",
        )
        .await;
        let archived = archive_table(&env.store, &env.duckdb, &archive_request("订单", "orders"))
            .await
            .expect("archive");

        let checkout = checkout_table_asset(&env.store, &env.duckdb, &archived.resource_id)
            .await
            .expect("checkout");
        assert_eq!(checkout.base_version, 1);
        assert_eq!(
            query_count(
                &env.duckdb,
                &format!(
                    "SELECT count(*) FROM {}.{}",
                    quote_ident(&checkout.work_schema),
                    quote_ident(&checkout.work_table)
                )
            )
            .await,
            1
        );
        exec(
            &env.duckdb,
            &format!(
                "INSERT INTO {}.{} VALUES (2, 20.0)",
                quote_ident(&checkout.work_schema),
                quote_ident(&checkout.work_table)
            ),
        )
        .await;

        let consumed = consume_table_checkout(&env.store, &env.duckdb, &archived.resource_id)
            .await
            .expect("consume");
        assert_eq!(consumed.version, 2);
        assert!(consumed.created_new_version);
        assert!(consumed.work_dropped);
        assert!(
            env.store
                .active_table_lease(&archived.resource_id)
                .await
                .expect("lease")
                .is_none()
        );

        let abandoned = checkout_table_asset(&env.store, &env.duckdb, &archived.resource_id)
            .await
            .expect("checkout again");
        abandon_table_checkout(&env.store, &env.duckdb, &archived.resource_id)
            .await
            .expect("abandon");
        assert!(!exists(&env.duckdb, &abandoned.work_schema, &abandoned.work_table).await);

        let restored = restore_table_asset_version(&env.store, &archived.resource_id, 1)
            .await
            .expect("restore");
        assert_eq!(restored.version, 3);
        assert!(restored.created_new_version);
        let row = env
            .store
            .get_resource_by_id(&archived.resource_id)
            .await
            .expect("row");
        let restored_ref = env
            .store
            .table_snapshot(&archived.snapshot_id)
            .await
            .expect("snapshot")
            .expect("snapshot row")
            .analytics_table_ref();
        assert_eq!(row.analytics_table.as_deref(), Some(restored_ref.as_str()));
        let versions = env
            .store
            .table_asset_versions(&archived.resource_id)
            .await
            .expect("versions");
        assert_eq!(versions.len(), 3, "v1/v2/v3 都保留");
        assert_eq!(
            versions[2].manifest_id, versions[0].manifest_id,
            "恢复共享 v1 manifest"
        );
        cleanup(env);
    }

    /// 把 v1 的冻结快照导出成 CAS blob，再提交一版 `storage = 'parquet'` 的 v2。
    ///
    /// 这是刀 2 要验的核心路径：读取面必须按 `storage` 分派，而不是去 `rds_archive`
    /// 里找 `cas.<sha>` 这种根本不存在的表。
    async fn commit_parquet_version(env: &Env, asset_id: &str, sha256: &str) -> i32 {
        let current = env.store.get_resource_by_id(asset_id).await.expect("row");
        let head = env
            .store
            .table_asset_version(asset_id, current.version)
            .await
            .expect("head version")
            .expect("head version row");
        let manifest = env
            .store
            .table_manifest(&head.manifest_id)
            .await
            .expect("manifest")
            .expect("manifest row");
        let input = NewTableVersion {
            asset_id: asset_id.to_string(),
            version: current.version + 1,
            parent_version: Some(current.version),
            manifest,
            snapshot: NewTableSnapshot::parquet(
                new_snapshot_id(),
                SnapshotInstance::Project,
                sha256,
            ),
        };
        env.store
            .commit_table_version_to_head(&input, TimelineEventKind::Archived, None, None)
            .await
            .expect("commit parquet version");
        current.version + 1
    }

    /// 项目侧归档写的是表形态；`parquet` 形态的快照由全局库产生，但读取面
    /// （检出物化 / `read_parquet`）是共用的，这里手工提交一版 parquet 来验它。
    #[tokio::test]
    async fn checkout_materializes_a_parquet_snapshot() {
        let env = env("ta_parquet_checkout").await;
        exec(
            &env.duckdb,
            "CREATE TABLE main.orders AS SELECT 1::BIGINT AS id, 'a'::VARCHAR AS side \
             UNION ALL SELECT 2, 'b';",
        )
        .await;
        let archived = archive_table(&env.store, &env.duckdb, &archive_request("订单", "orders"))
            .await
            .expect("archive");

        // 把 v1 的冻结快照原样导出成 parquet，内容相同 → 复用同一份 manifest。
        let cas = system_table_cas().expect("cas root");
        let physical = snapshot_table_name(&archived.snapshot_id);
        let blob = {
            let handle = env.duckdb.acquire().await.expect("acquire");
            let guard = handle.lock().await;
            let conn = guard.as_ref().expect("conn");
            cas.export(conn, "rds_archive", &physical).expect("export")
        };
        let version = commit_parquet_version(&env, &archived.resource_id, &blob.sha256).await;

        let current = env
            .store
            .get_resource_by_id(&archived.resource_id)
            .await
            .expect("row");
        let head = env
            .store
            .table_asset_version(&archived.resource_id, version)
            .await
            .expect("version")
            .expect("version row");
        let snapshot = env
            .store
            .table_snapshot(&head.snapshot_id)
            .await
            .expect("snapshot")
            .expect("snapshot row");
        assert_eq!(current.version, version);
        assert_eq!(snapshot.storage, SnapshotStorage::Parquet);
        assert_eq!(snapshot.parquet_sha256(), Some(blob.sha256.as_str()));
        assert_eq!(
            snapshot.physical_schema,
            SnapshotStorage::PARQUET_SCHEMA,
            "parquet 形态的 physical_schema 只是占位，不是可查询 schema"
        );

        let checkout = checkout_table_asset(&env.store, &env.duckdb, &archived.resource_id)
            .await
            .expect("checkout parquet snapshot");
        assert_eq!(checkout.base_version, version);
        assert_eq!(
            query_count(
                &env.duckdb,
                &format!(
                    "SELECT count(*) FROM {}.{}",
                    quote_ident(&checkout.work_schema),
                    quote_ident(&checkout.work_table)
                )
            )
            .await,
            2,
            "parquet 快照必须被物化成工作表，行数与导出前一致"
        );
        assert!(
            !exists(&env.duckdb, SnapshotStorage::PARQUET_SCHEMA, &blob.sha256).await,
            "parquet 的快照不该在 DuckDB 里存在同名表"
        );

        abandon_table_checkout(&env.store, &env.duckdb, &archived.resource_id)
            .await
            .expect("abandon");
        if let Ok(path) = cas.blob_path(&blob.sha256) {
            let _ = std::fs::remove_file(path);
        }
        cleanup(env);
    }

    #[tokio::test]
    async fn checkout_marks_a_parquet_snapshot_missing_when_the_blob_is_gone() {
        let env = env("ta_parquet_missing").await;
        exec(
            &env.duckdb,
            "CREATE TABLE main.orders AS SELECT 1::BIGINT AS id;",
        )
        .await;
        let archived = archive_table(&env.store, &env.duckdb, &archive_request("订单", "orders"))
            .await
            .expect("archive");

        let ghost = "a".repeat(64);
        let version = commit_parquet_version(&env, &archived.resource_id, &ghost).await;
        let error = checkout_table_asset(&env.store, &env.duckdb, &archived.resource_id)
            .await
            .expect_err("blob 不在本机必须拒绝");
        assert!(
            error.to_string().contains("parquet"),
            "报错要指出是 parquet blob 缺了，实际：{error}"
        );

        let head = env
            .store
            .table_asset_version(&archived.resource_id, version)
            .await
            .expect("version")
            .expect("version row");
        let snapshot = env
            .store
            .table_snapshot(&head.snapshot_id)
            .await
            .expect("snapshot")
            .expect("snapshot row");
        assert_eq!(
            snapshot.state,
            SnapshotState::Missing,
            "缺 blob 要落 missing"
        );
        cleanup(env);
    }
}
