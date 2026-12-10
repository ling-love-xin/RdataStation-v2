//! 回收站：移入、还原、清除与撤销归档。

use super::*;
use crate::model::*;
use shared::error::CommonError;

impl ArchiveService {
    /// 把一个或多个存档移入项目级回收站（原型 §4.7：`Delete` / 右键 / 后续的危险区）。
    ///
    /// 顺序与归档同构：**先本体、后索引**（本体 move 进 `.RSmeta/trash` → 登记行软删）；
    /// 索引失败把本体**从回收站搬回原位**。软删而不是删行：还原要恢复完整记录（别名 /
    /// 指纹 / 来源 / 标签），回收站 manifest 里没有这些——让行留在表里、只是不再出现在
    /// 任何查询里（所有列表都过滤 `deleted_at IS NULL`），比在磁盘上再存一份 JSON 快照
    /// 少一处可失同步的状态。
    ///
    /// 本体缺失的行没有可移的东西：拒绝并指向索引修复（它才是“本体不在”的正规出口）。
    ///
    /// 不做预回滚：中途失败时已移的条目**留在回收站里**（已成功的部分不回退）——
    /// 部分成功与部分回退相比，前者至少状态可读（哪些进了回收站就是哪些）。
    pub async fn move_to_trash(
        &self,
        resource_ids: &[String],
    ) -> Result<Vec<TrashArchiveEntry>, CoreError> {
        let mut out = Vec::with_capacity(resource_ids.len());
        for id in resource_ids {
            match self.trash_one(id).await {
                Ok(entry) => {
                    self.emit(ChangeReason::Trashed, Some(entry.resource_id.clone()));
                    out.push(entry);
                }
                // 第一条就失败：什么都没动，原样报。
                Err(error) if out.is_empty() => return Err(error),
                // 中途失败：已进回收站的**不回退**（见上文），但必须把“已移了几条”说清楚，
                // 否则用户只看到一句失败，列表却已经变了。
                Err(error) => {
                    return Err(service_err(
                        "trash",
                        &format!("{error}；本批已移入 {} 项，其余未处理", out.len()),
                    ));
                }
            }
        }
        Ok(out)
    }

    /// 单条移入回收站（批量的单元；守卫与顺序见 `move_to_trash`）。
    async fn trash_one(&self, id: &str) -> Result<TrashArchiveEntry, CoreError> {
        let resource = self.store.get_resource_by_id(id).await?;
        if resource.deleted_at.is_some() {
            return Err(service_err(
                "trash",
                &format!("「{}」已经在回收站里", resource.name),
            ));
        }
        let mode = PayloadMode::from_db_str(&resource.payload_mode);

        // 2026-11-27 文件 CAS：文件型资产不再强制“先解锁退回草稿箱”。删除 = 软删登记
        // + 本体进项目回收站；取回是独立动作（checkout），不借删除入口。

        // 表型：本体是项目分析库里的一张表，没有文件路径可搬。移入回收站 = 只软删
        // 资产登记（表留在分析库）——数据本身不跟着登记走，删错了还能用「登记为资产」
        // 找回身份。登记与版本元数据的永久删除走 registry-only 分支。
        if mode == PayloadMode::Copy && resource.file_rel_path.is_none() {
            self.store.soft_delete_archive(&resource.id).await?;
            self.record_timeline(
                &resource.id,
                Some(resource.version),
                TimelineEventKind::Trashed,
                Some("移入回收站（表型：仅软删登记，分析库表保留）"),
                resource.content_hash.as_deref(),
            )
            .await;
            return Ok(TrashArchiveEntry {
                resource_id: resource.id.clone(),
                name: resource.name,
                trash_id: format!("{TRASH_ID_TABLE_PREFIX}{}", resource.id),
            });
        }

        // reference 型：本体在源位置（用户工作区 / 外部路径），M6 不能未经同意移动用户文件；
        // 移入回收站 = 只软删登记行（血缘标签随登记行留着，还原时一并复活）。
        // 还原 = 复活登记行；永久删除 = 仅删登记行 + 版本元数据（§12.1.1 ③）。
        if mode == PayloadMode::Reference {
            self.store.soft_delete_archive(&resource.id).await?;
            // 引用型：源文件没动、只软删了登记行。履历同样要记「它被移走过」——
            // 否则还原之后完全看不出中间进过回收站。
            self.record_timeline(
                &resource.id,
                Some(resource.version),
                TimelineEventKind::Trashed,
                Some("移入回收站（引用型：源文件未移动，仅软删登记）"),
                resource.content_hash.as_deref(),
            )
            .await;
            return Ok(TrashArchiveEntry {
                resource_id: resource.id.clone(),
                name: resource.name,
                trash_id: format!("{TRASH_ID_REF_PREFIX}{}", resource.id),
            });
        }

        let rel_path = resource.file_rel_path.clone().ok_or_else(|| {
            service_err(
                "trash",
                &format!("「{}」没有本体路径，不能移入回收站", resource.name),
            )
        })?;
        let path = self.payload.resolve(&rel_path)?;
        if !path.is_file() {
            return Err(service_err(
                "trash",
                &format!(
                    "「{}」的本体不在（resources/{rel_path}）：先走索引修复处理",
                    resource.name
                ),
            ));
        }

        let entry = self
            .payload
            .trash()
            .move_to_trash(&path, ORIGIN_RESOURCES, &rel_path)
            .await?;
        if let Err(error) = self.store.soft_delete_archive(&resource.id).await {
            // 回滚本体：宁可回到“文件在原位、记录也在”，也不要“文件没了、记录还在列表里”。
            if let Err(rollback) = self
                .payload
                .trash()
                .restore(&entry.manifest.id, &self.payload.resources_dir())
                .await
            {
                tracing::error!(
                    error = %rollback,
                    rel = %rel_path,
                    trash_id = %entry.manifest.id,
                    "回收站回滚失败：本体留在回收站而记录仍是存活态，需人工处理"
                );
            }
            return Err(error);
        }

        // 软删成功才记履历：此刻登记行已不可见，事件里把原位置写清，
        // 还原/审计时能对上「当时它从哪走」。
        self.record_timeline(
            &resource.id,
            Some(resource.version),
            TimelineEventKind::Trashed,
            Some(&format!("移入回收站（本体 resources/{rel_path}）")),
            resource.content_hash.as_deref(),
        )
        .await;

        Ok(TrashArchiveEntry {
            resource_id: resource.id,
            name: resource.name,
            trash_id: entry.manifest.id,
        })
    }

    /// 从项目级回收站还原一条存档（原型 §4.7 的还原）。
    ///
    /// 三条守卫都不静默降级：**只认本模块的条目**（`origin` 校验——跨模块还原会拿到
    /// 不属于自己的本体）、**登记行必须还在**（软删态；行被索引修复清掉过就只能走补登）、
    /// **同名不覆盖**（回收站层自动避让，并报告改名后的路径——登记行跟着改）。
    pub async fn restore_archive_from_trash(
        &self,
        trash_id: &str,
    ) -> Result<AnalyticsResource, CoreError> {
        // reference 条目：没有实体 manifest，本体一直在源位置，还原只是复活登记行。
        if let Some(resource_id) = trash_id.strip_prefix(TRASH_ID_REF_PREFIX) {
            let record = self.store.get_resource_by_id(resource_id).await?;
            if record.deleted_at.is_none() {
                return Err(service_err(
                    "untrash",
                    &format!("「{}」不在回收站里", record.name),
                ));
            }
            self.ensure_display_name_free(&record.name).await?;
            self.store.undelete_archive(resource_id, None).await?;
            self.emit(ChangeReason::Untrashed, Some(record.id.clone()));
            self.record_timeline(
                resource_id,
                Some(record.version),
                TimelineEventKind::Untrashed,
                Some("从回收站还原（引用型）"),
                record.content_hash.as_deref(),
            )
            .await;
            return self.store.get_resource_by_id(resource_id).await;
        }

        // 表型条目：和引用型一样没有实体 manifest；还原 = 复活登记行，但**先确认表还在**。
        // 表被用户手工 DROP 后还硬还原，只会把列表里多一条 Missing 行——与其事后惊一下，
        // 不如当场说清「表已不在，要清登记请永久删除」。
        if let Some(resource_id) = trash_id.strip_prefix(TRASH_ID_TABLE_PREFIX) {
            let record = self.store.get_resource_by_id(resource_id).await?;
            if record.deleted_at.is_none() {
                return Err(service_err(
                    "untrash",
                    &format!("「{}」不在回收站里", record.name),
                ));
            }
            self.ensure_display_name_free(&record.name).await?;
            let table = record.analytics_table.as_deref().unwrap_or("");
            if self.analysis_table_present(table).await? == Some(false) {
                return Err(service_err(
                    "untrash",
                    &format!(
                        "分析库里已经没有表「{table}」：还原只会多一条缺失登记，请改用永久删除清理这条记录"
                    ),
                ));
            }
            self.store.undelete_archive(resource_id, None).await?;
            self.emit(ChangeReason::Untrashed, Some(record.id.clone()));
            self.record_timeline(
                resource_id,
                Some(record.version),
                TimelineEventKind::Untrashed,
                Some("从回收站还原（表型：登记恢复，分析库表一直都在）"),
                record.content_hash.as_deref(),
            )
            .await;
            return self.store.get_resource_by_id(resource_id).await;
        }

        let trash = self.payload.trash();
        let entry = trash.get(trash_id).await?;
        if entry.manifest.origin != ORIGIN_RESOURCES {
            return Err(service_err(
                "untrash",
                &format!(
                    "该条目属于模块「{}」，请在它的界面里还原",
                    entry.manifest.origin
                ),
            ));
        }
        let Some(record) = self
            .store
            .find_deleted_archive_by_rel_path(&entry.manifest.original_rel_path)
            .await?
        else {
            return Err(service_err(
                "untrash",
                &format!(
                    "找不到「{}」的登记记录（可能已被索引修复清掉）：请用「重建索引」补登",
                    entry.manifest.name
                ),
            ));
        };

        // 本体已经在回收站里，但显示名仍可能被“删掉后新建”的同名资产占用；
        // 闸门放在搬回本体之前，失败时磁盘状态完全不动。
        self.ensure_display_name_free(&record.name).await?;

        let restored = trash
            .restore(trash_id, &self.payload.resources_dir())
            .await?;
        // 避让改过名时，登记行的本体路径要跟着改，否则索引与本体又对不上。
        let new_rel = restored
            .path
            .strip_prefix(self.payload.resources_dir())
            .ok()
            .map(|rel| rel.to_string_lossy().replace('\\', "/"))
            .filter(|rel| rel != &entry.manifest.original_rel_path);
        if let Err(error) = self
            .store
            .undelete_archive(&record.id, new_rel.as_deref())
            .await
        {
            // 回滚：把本体再移回收站（条目 id 变了，但宁可多一条可读的回收站条目，
            // 也不要“本体回了原位、记录却还在回收站里”的错位）。
            if let Err(rollback) = trash
                .move_to_trash(
                    &restored.path,
                    ORIGIN_RESOURCES,
                    &entry.manifest.original_rel_path,
                )
                .await
            {
                tracing::error!(
                    error = %rollback,
                    path = %restored.path.display(),
                    "还原回滚失败：本体已回原位而登记行仍是软删态，需人工处理"
                );
            }
            return Err(error);
        }

        self.emit(ChangeReason::Untrashed, Some(record.id.clone()));
        // 避让改名时一并写进履历：用户看到「还原成什么路径」，免得去磁盘上猜。
        let detail = match new_rel.as_deref() {
            Some(rel) => format!("从回收站还原（避让改名 resources/{rel}）"),
            None => "从回收站还原".to_string(),
        };
        self.record_timeline(
            &record.id,
            Some(record.version),
            TimelineEventKind::Untrashed,
            Some(&detail),
            record.content_hash.as_deref(),
        )
        .await;
        self.store.get_resource_by_id(&record.id).await
    }

    /// 还原前的显示名闸门：存活资产里已经有同名条目就拒绝。
    ///
    /// 显示名唯一此前只在 `archive_new` / `rename` 收口；回收站还原、索引补登都是
    /// 绕过 `archive_new` 的写入口，不在这里拦一次，就能重新造出两条同名存活资产。
    /// 错误里带上占用方 id，用户知道该改名还是该先处理哪一条。
    async fn ensure_display_name_free(&self, name: &str) -> Result<(), CoreError> {
        let Some(holder) = self.store.alive_by_name(name).await?.into_iter().next() else {
            return Ok(());
        };
        Err(service_err(
            "untrash",
            &format!(
                "显示名「{name}」已被资产（id={}）占用；请先改名或永久删除占用方，再还原",
                holder.id
            ),
        ))
    }

    /// 由**原相对路径**还原（索引修复的「从回收站还原」走这条：那一组行只有登记记录，
    /// 手上没有回收站条目 id）。
    ///
    /// 找不到条目时**不静默降级**：这个存档的本体既不在原位、也不在回收站里——
    /// 剩下的唯一出口是删记录，所以错误直接把用户指过去。
    pub async fn restore_archive_by_rel_path(
        &self,
        rel_path: &str,
    ) -> Result<AnalyticsResource, CoreError> {
        let entry = self
            .payload
            .trash()
            .list()
            .await?
            .into_iter()
            .find(|entry| {
                entry.manifest.origin == ORIGIN_RESOURCES
                    && entry.manifest.original_rel_path == rel_path
            });
        let Some(entry) = entry else {
            return Err(service_err(
                "untrash",
                &format!(
                    "回收站里没有 resources/{rel_path} 的条目：本体已不可恢复，只能删掉这条登记记录（若你手上还有这份文件，放回 resources/{rel_path} 后重新扫描索引即可补登）"
                ),
            ));
        };
        self.restore_archive_from_trash(&entry.manifest.id).await
    }

    /// 永久删除一条回收站条目（本体 + 登记行，**不可恢复**）。
    ///
    /// 顺序：先删本体（不可逆的那一步），再清登记行——登记行没清掉只是一条看不见的幽灵行，
    /// 下次「清空」还会收它；反过来（先清行、本体留下）才是真的收不了场。
    pub async fn purge_archive(&self, trash_id: &str) -> Result<(), CoreError> {
        // reference 条目：本体留在源位置不受影响，永久删除只清登记行 + 标签 / 分组归属
        // + 版本元数据（§12.1.1 ③）；没有实体 manifest 可删。
        if let Some(resource_id) = trash_id.strip_prefix(TRASH_ID_REF_PREFIX) {
            let row = self.store.get_resource_by_id(resource_id).await?;
            if row.deleted_at.is_none() {
                return Err(service_err(
                    "purge",
                    &format!("「{}」不在回收站里", row.name),
                ));
            }
            self.store.purge_deleted_row(resource_id).await?;
            self.release_global_pins_if_reference(&row).await;
            return Ok(());
        }

        // 表型条目：只清登记行 + 标签 / 分组归属 + 版本元数据；分析库里的表**不动**
        // （它不在本模块的回收站里，删表是用户自己 SQL 的事）。
        if let Some(resource_id) = trash_id.strip_prefix(TRASH_ID_TABLE_PREFIX) {
            let row = self.store.get_resource_by_id(resource_id).await?;
            if row.deleted_at.is_none() {
                return Err(service_err(
                    "purge",
                    &format!("「{}」不在回收站里", row.name),
                ));
            }
            self.store.purge_deleted_row(resource_id).await?;
            return Ok(());
        }

        let trash = self.payload.trash();
        let entry = trash.get(trash_id).await?;
        if entry.manifest.origin != ORIGIN_RESOURCES {
            return Err(service_err(
                "purge",
                &format!(
                    "该条目属于模块「{}」，请在它的界面里处理（跨模块永久删除不是这里的事）",
                    entry.manifest.origin
                ),
            ));
        }
        trash.purge(trash_id).await?;
        if let Some(row) = self
            .store
            .find_deleted_archive_by_rel_path(&entry.manifest.original_rel_path)
            .await?
        {
            self.store.purge_deleted_row(&row.id).await?;
        }
        Ok(())
    }

    /// 清空**本模块的**回收站（返回删掉的条目数）。
    ///
    /// 不走 `ProjectTrash::empty`（整仓）：回收站是项目级的，把草稿箱的东西一起删掉不是"清空"。
    /// 登记行那边用 `purge_all_deleted` 收尾：它还兼顾“条目被手工删了、行还留着”的幽灵行——
    /// 清空的语义是“资产库的回收站彻底空了”，不是“删掉我在界面上看见的那几条”。
    /// 返回值把 registry-only 行（引用型 / 表型）也算进去，否则只有登记行时回执会说删了 0 项。
    pub async fn empty_trash(&self) -> Result<usize, CoreError> {
        let trash = self.payload.trash();
        let entries: Vec<_> = trash
            .list()
            .await?
            .into_iter()
            .filter(|entry| entry.manifest.origin == ORIGIN_RESOURCES)
            .collect();
        let registry_only = self.deleted_registry_archives().await?;
        for entry in &entries {
            trash.purge(&entry.manifest.id).await?;
        }
        self.store.purge_all_deleted().await?;
        // 永久删除的条目里可能有全局引用：登记行已清，pin 必须一起释放，
        // 否则全局版本会被永久保留（删除/裁剪守卫都以为还有人用）。
        for row in &registry_only {
            self.release_global_pins_if_reference(row).await;
        }
        Ok(entries.len() + registry_only.len())
    }

    /// 引用资产被永久删除后释放它 pin 的全部全局版本。
    ///
    /// 只对 `origin_kind='global'` 的行动作；失败只记日志、不回滚删除——登记行已经没了，
    /// 再报错会让用户以为没删掉。真正的兜底是全局侧的活跃引用计数（下次清理时仍能看到）。
    async fn release_global_pins_if_reference(&self, row: &AnalyticsResource) {
        if row.origin_kind.as_deref() != Some(crate::model::ORIGIN_KIND_GLOBAL) {
            return;
        }
        let root = self.payload.project_root().to_path_buf();
        match crate::global::GlobalInstanceStore::production().await {
            Ok(store) => {
                if let Err(error) = store.release_global_refs_for_resource(&root, &row.id) {
                    tracing::warn!(
                        resource_id = %row.id,
                        "永久删除全局引用后释放 pin 失败：{error}"
                    );
                }
            }
            Err(error) => {
                tracing::warn!(
                    resource_id = %row.id,
                    "永久删除全局引用后打开全局库失败，pin 未释放：{error}"
                );
            }
        }
    }

    /// 列出软删的 registry-only 存档（回收站第二来源；§12.1.1 ③）。
    ///
    /// copy 软删行都有实体 `ProjectTrash` 条目，回收站清单由实体条目承载；
    /// 引用型没有本体可搬、表型的本体在分析库，这两类的回收站清单都要从
    /// 「软删登记行」这一侧补出来。
    pub async fn deleted_registry_archives(&self) -> Result<Vec<AnalyticsResource>, CoreError> {
        Ok(self
            .store
            .list_deleted_archives()
            .await?
            .into_iter()
            .filter(|r| {
                PayloadMode::from_db_str(&r.payload_mode) == PayloadMode::Reference
                    || (PayloadMode::from_db_str(&r.payload_mode) == PayloadMode::Copy
                        && r.file_rel_path.is_none())
            })
            .collect())
    }

    /// 撤销一次归档（原型 §4.1：归档的立即反悔窗口）。
    ///
    /// **只管刚发生的那一次**，两条都不静默降级：
    ///
    /// - 版本 > 1（即已经再归档过）→ 拒绝：撤销会连带丢掉新内容；
    /// - 顺序与归档同构（本体先行、索引后动、失败回滚）：
    ///   - copy 模式：源文件本来就在原处（归档是复制、草稿保留为工作副本），撤销 = 删掉副本 + 删登记行；
    ///   - reference 模式：没搬过本体，撤销 = 只删登记行（源文件本来就在原位）。
    pub async fn undo_archive(&self, undo: &ArchiveUndo) -> Result<(), CoreError> {
        let resource = self.store.get_resource_by_id(&undo.resource_id).await?;
        if ArchiveKind::from_db_str(&resource.kind) != ArchiveKind::File {
            return Err(service_err("undo", "只有文件型存档支持撤销"));
        }
        let rel_path = resource
            .file_rel_path
            .clone()
            .ok_or_else(|| service_err("undo", "该存档没有登记本体路径，无法撤销"))?;
        if resource.version > 1 {
            return Err(service_err(
                "undo",
                &format!(
                    "已有新版本（v{}），撤销窗口已过；如需回退请走版本历史",
                    resource.version
                ),
            ));
        }
        let mode = PayloadMode::from_db_str(&resource.payload_mode);

        // copy：归档已消费草稿，撤销要把本体送回原位（立即反悔窗口）；
        // 若原位已有用户文件，不覆盖它，只删副本。
        if mode == PayloadMode::Copy {
            if undo.source_path.exists() {
                self.payload.remove_payload(&rel_path).await?;
            } else {
                self.payload
                    .move_payload_out(&rel_path, &undo.source_path)
                    .await?;
            }
        }
        if let Err(error) = self.store.hard_delete_row(&undo.resource_id).await {
            // 回滚本体（copy 模式）：删行失败 → 把副本放回去（与 archive_new 的回滚同纪律）。
            if mode == PayloadMode::Copy
                && let Err(rollback) = self
                    .payload
                    .copy_in(undo.source_path.as_path(), &rel_path)
                    .await
                {
                    tracing::error!(
                        error = %rollback,
                        rel = %rel_path,
                        "撤销回滚失败：副本未恢复，需经索引修复处理"
                    );
                }
            return Err(error);
        }

        self.emit(ChangeReason::Undone, Some(undo.resource_id.clone()));
        // 撤销会硬删资源行，但履历必须留下：这条正是「它曾经存在过」的证据。
        self.record_timeline(
            &undo.resource_id,
            Some(resource.version),
            crate::model::TimelineEventKind::Undone,
            Some("撤销归档（登记行已删除）"),
            None,
        )
        .await;
        Ok(())
    }

    /// 表型还原前的存在性预检：`Some(true/false)` 是查到确定结果，`None` 是**拿不到**
    /// （项目主写连接占着 `analytics.duckdb`、或文件不是 DuckDB）。
    ///
    /// 拿不到时**不拦还原**：Windows 上 DuckDB 同文件单句柄，运行期再开连接必撞锁；
    /// 为了一个预检把正常还原卡死，比偶尔漏报一条 Missing 行更糟。撞锁只记 warn。
    async fn analysis_table_present(&self, table: &str) -> Result<Option<bool>, CoreError> {
        // parquet 形态的表资产登记的是 `cas:<sha256>`：本体在系统 CAS，不在项目库里，
        // 拿它去 `duckdb_tables()` 里找必然落空，会把能还原的资产误判成“表已不在”。
        if let Some(sha) = crate::store::table_asset::analytics_table_ref_sha256(table) {
            return Ok(Some(
                crate::table_asset::parquet::system_table_cas()?.has(sha),
            ));
        }
        let path = engine::persistence::ProjectDatabaseManager::analysis_db_path(
            self.payload.project_root(),
        );
        if table.trim().is_empty() || !path.exists() {
            return Ok(Some(false));
        }
        let table = table.to_string();
        let path_sql = path.display().to_string().replace('\'', "''");
        tokio::task::spawn_blocking(move || -> Result<Option<bool>, CoreError> {
            let conn = duckdb::Connection::open_in_memory().map_err(|e| {
                CoreError::common(CommonError::General(format!(
                    "打开内存 DuckDB 以校验表存在性失败：{e}"
                )))
            })?;
            let attach = format!("ATTACH DATABASE '{path_sql}' AS probe (READ_ONLY);");
            if let Err(error) = conn.execute_batch(&attach) {
                tracing::warn!(
                    error = %error,
                    table = %table,
                    "无法只读挂载项目分析库，跳过表型还原的存在性预检"
                );
                return Ok(None);
            }
            let count: i64 = conn
                .query_row(
                    "SELECT count(*) FROM duckdb_tables() \
                     WHERE database_name = 'probe' AND table_name = ?1",
                    duckdb::params![table.as_str()],
                    |row| row.get(0),
                )
                .map_err(|e| {
                    CoreError::common(CommonError::General(format!(
                        "查询项目分析库表清单失败：{e}"
                    )))
                })?;
            Ok(Some(count > 0))
        })
        .await
        .map_err(|e| {
            CoreError::common(CommonError::General(format!(
                "表型还原预检任务失败：{e}"
            )))
        })?
    }
}
