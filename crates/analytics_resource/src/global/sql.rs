//! SQLite / DuckDB 连接助手。

use super::*;

impl GlobalInstanceStore {
    /// 全局 SQLite 操作（懒加载打开全局库；同步段完成即放锁）。
    pub(super) fn with_sqlite<T>(
        &self,
        f: impl FnOnce(&rusqlite::Connection) -> Result<T, CoreError>,
    ) -> Result<T, CoreError> {
        let mut guard = self.sqlite.lock().map_err(|_| {
            CoreError::storage(StorageError::Persistence {
                store: "analytics_resources_global".to_string(),
                operation: "lock_sqlite".to_string(),
                reason: "全局登记 SQLite 锁中毒".to_string(),
            })
        })?;
        if guard.is_none() {
            let path = engine::migration::get_global_db_path()?;
            *guard = Some(rusqlite::Connection::open(&path).map_err(|e| {
                CoreError::storage(StorageError::Persistence {
                    store: "analytics_resources_global".to_string(),
                    operation: "open_sqlite".to_string(),
                    reason: e.to_string(),
                })
            })?);
        }
        f(guard.as_ref().expect("刚打开过，必为 Some"))
    }

    /// 在**项目连接**上执行一段 SQL（与 [`Self::with_duckdb`] 同形，只是连接由调用方给）。
    ///
    /// 用途：源属于项目的操作（表型升级要读 `analytics.<schema>.<table>` 并导出 parquet）。
    /// 这些操作过去借的是全局库句柄——它和项目库同根、`USE` 只改默认 catalog，所以“能用”，
    /// 但源在项目、执行连接就该是项目的；借全局句柄等于让资产库替项目库干活。
    pub(crate) async fn with_project<T>(
        &self,
        project: &ProjectDuckConn,
        f: impl FnOnce(&mut duckdb::Connection) -> Result<T, CoreError>,
    ) -> Result<T, CoreError> {
        let mut guard = project.0.lock().await;
        let conn = guard.as_mut().ok_or_else(|| {
            CoreError::common(CommonError::General("项目 DuckDB 连接已关闭".to_string()))
        })?;
        f(conn)
    }

    /// 全局「同名链」的下一版号。
    ///
    /// 不过滤 `deleted_at`：覆盖路径会先软删旧登记，只看未删行就让覆盖退化成
    /// 「从 v1 重开」（版本链断掉）。与项目侧 `register_project_table` 同口径。
    pub(super) fn next_global_version(&self, name: &str) -> Result<i32, CoreError> {
        self.with_sqlite(|conn| {
            conn.query_row(
                "SELECT COALESCE(MAX(version), 0) FROM analytics_resources WHERE name = ?1 AND scope = 'global'",
                rusqlite::params![name],
                |row| row.get::<_, i32>(0),
            )
            .map_err(sqlite_err("next_global_version"))
            .map(|max: i32| max + 1)
        })
    }

    /// 全局快照的引用**在本机**是否还在。
    ///
    /// `cas:<sha256>` 是 parquet 快照的登记形态：它的“在不在”在 CAS 里。
    /// 裸表名属于 `rds_global` 当存储容器时的存量形态——那个 catalog 已退役，
    /// 没有连接能读到它，一律判不在（调用方据此提示重新升级 / 迁移）。
    pub(super) async fn table_exists(&self, name: &str) -> Result<bool, CoreError> {
        match name.strip_prefix(crate::store::table_asset::SnapshotStorage::CAS_REF_PREFIX) {
            Some(sha256) => Ok(crate::table_asset::parquet::system_table_cas()?.has(sha256)),
            None => Ok(false),
        }
    }

    /// 同名链最新一版的登记 id（分发写完项目行后，用来记 `derived_from` 的上游）。
    ///
    /// 只看未软删行（分发拿到的就是当前那一版）；软删行是覆盖升级留下的历史，不参与。
    pub async fn latest_global_id(&self, name: &str) -> Result<Option<String>, CoreError> {
        self.with_sqlite(|conn| {
            conn.query_row(
                "SELECT id FROM analytics_resources \
                 WHERE name = ?1 AND scope = 'global' AND deleted_at IS NULL \
                 ORDER BY version DESC LIMIT 1",
                rusqlite::params![name],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .map_err(sqlite_err("latest_global_id"))
        })
    }

    /// 按 `KeepVersions` 裁剪全局表资产的**版本行**（不碰物理快照）。
    ///
    /// `keep` 数的是历史版本份数：`MetadataOnly`（0）只留当前版本行，`Keep(5)` 留当前 +
    /// 最近 5 份历史。当前 head、被项目 pin 的版本、被 fork 引用的版本永远保留。
    /// 快照物理表由 `jobs::table_gc` 按引用计数回收——这里删掉的只是引用，GC 看不到引用
    /// 之后才会 `DROP`，任何不确定都保留。
    pub(super) async fn prune_version_tables(
        &self,
        name: &str,
        keep: crate::model::KeepVersions,
    ) -> Result<usize, CoreError> {
        let Some(head) = self.global_table_head(name)? else {
            return Ok(0);
        };
        let snapshot_versions: i64 = self.with_sqlite(|conn| {
            conn.query_row(
                "SELECT count(*) FROM table_asset_versions WHERE asset_id = ?1",
                rusqlite::params![head.asset_id],
                |row| row.get(0),
            )
            .map_err(sqlite_err("count_prune_snapshot_versions"))
        })?;
        if snapshot_versions == 0 {
            return Ok(0);
        }
        let Some(keep) = keep.limit() else {
            return Ok(0);
        };
        let versions: Vec<i32> = self.with_sqlite(|conn| {
            let mut stmt = conn
                .prepare(
                    r#"
                    SELECT tav.version
                    FROM table_asset_versions tav
                    WHERE tav.asset_id = ?
                    ORDER BY tav.version DESC
                    "#,
                )
                .map_err(sqlite_err("prepare_prune_versions"))?;
            let rows = stmt
                .query_map(rusqlite::params![head.asset_id], |row| row.get(0))
                .map_err(sqlite_err("query_prune_versions"))?;
            rows.collect::<Result<Vec<_>, _>>()
                .map_err(sqlite_err("collect_prune_versions"))
        })?;

        let referenced = self.active_ref_versions(name)?;
        let referenced: std::collections::HashSet<i32> = referenced.into_iter().collect();
        let forked: Vec<(String, i32)> = self.with_sqlite(|conn| {
            let mut stmt = conn
                .prepare(
                    "SELECT parent_asset_id, parent_version FROM table_asset_forks \
                     WHERE parent_asset_id = ?1",
                )
                .map_err(sqlite_err("prepare_prune_forks"))?;
            let rows = stmt
                .query_map(rusqlite::params![head.asset_id], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, i32>(1)?))
                })
                .map_err(sqlite_err("query_prune_forks"))?;
            rows.collect::<Result<Vec<_>, _>>()
                .map_err(sqlite_err("collect_prune_forks"))
        })?;
        let forked: std::collections::HashSet<i32> = forked
            .into_iter()
            .filter(|(asset, _)| asset == &head.asset_id)
            .map(|(_, version)| version)
            .collect();

        let mut removed = 0usize;
        for (index, version) in versions.into_iter().enumerate() {
            if index <= keep as usize || version == head.version {
                continue;
            }
            if referenced.contains(&version) {
                tracing::debug!(name, version, "全局版本仍被项目引用，跳过裁剪");
                continue;
            }
            if forked.contains(&version) {
                tracing::debug!(name, version, "全局版本仍是 fork 来源，跳过裁剪");
                continue;
            }
            self.with_sqlite(|conn| {
                conn.execute(
                    "DELETE FROM table_asset_versions WHERE asset_id = ?1 AND version = ?2",
                    rusqlite::params![head.asset_id, version],
                )
                .map(|_| ())
                .map_err(sqlite_err("delete_pruned_version"))
            })?;
            removed += 1;
        }
        Ok(removed)
    }

    /// 统计全局表行数 / 列数（仅测试断言用；生产路径走 `project_table_stats`）。
    ///
    /// 全局快照现在是 parquet：用一次性内存连接读 `read_parquet('<本机 CAS 路径>')`，
    /// 不借全局库句柄（那个 catalog 已退役）。老式表形态的登记只留表名，读不到 → 返回空。
    #[cfg(test)]
    pub(super) async fn table_stats(
        &self,
        name: &str,
    ) -> Result<(Option<i32>, Option<i32>), CoreError> {
        let raw = name.strip_prefix("rds_archive.").unwrap_or(name);
        // 登记列对 parquet 形态给的是 `cas:<sha256>`；直接按它数，不用再查 head。
        if let Some(sha256) =
            raw.strip_prefix(crate::store::table_asset::SnapshotStorage::CAS_REF_PREFIX)
        {
            let read_expr = crate::table_asset::parquet::system_table_cas()?.read_expr(sha256)?;
            return stats_of_expr(&read_expr);
        }
        let Some(head) = self.global_table_head(raw)? else {
            return Ok((None, None));
        };
        let row = self
            .global_table_version_row(&head.asset_id, head.version)
            .map_err(|error| match error {
                InstanceOpError::Core(core) => core,
                other => CoreError::common(CommonError::General(other.to_string())),
            })?;
        match row {
            Some(row) if row.storage == crate::store::table_asset::SnapshotStorage::Parquet => {
                stats_of_expr(&row.read_expr()?)
            }
            // 表形态：`rds_global` 已不再挂载，无从统计。
            _ => Ok((None, None)),
        }
    }
}

/// 在一个**一次性内存连接**上数行数 / 列数（`read_parquet` 只需要路径，不需要挂库）。
#[cfg(test)]
fn stats_of_expr(source: &str) -> Result<(Option<i32>, Option<i32>), CoreError> {
    let conn = duckdb::Connection::open_in_memory()
        .map_err(|e| duckdb_err("open_in_memory", &e.to_string()))?;
    let rows: i64 = conn
        .query_row(&format!("SELECT count(*) FROM {source};"), [], |row| {
            row.get(0)
        })
        .map_err(|e| duckdb_err("query_count", &e.to_string()))?;
    let columns = conn
        .prepare(&format!("DESCRIBE SELECT * FROM {source};"))
        .map_err(|e| duckdb_err("prepare_describe", &e.to_string()))?
        .query_map([], |_| Ok(()))
        .map_err(|e| duckdb_err("query_describe", &e.to_string()))?
        .count();
    Ok((
        Some(rows.clamp(0, i32::MAX as i64) as i32),
        Some(columns as i32),
    ))
}

/// 指定 schema + 表名是否存在（快照在 `rds_archive`，不能用只认表名的旧检查）。
/// 按扩展名选 DuckDB read 表达式（白名单与 `engine/duckdb/file_reader.rs` 一致）。
///
/// 返回可直接嵌进 SQL 的表达式（含路径字面量，`'` 转义为 `''`）。
pub(crate) fn file_read_expr(abs_path: &Path) -> Option<String> {
    let ext = abs_path.extension()?.to_str()?.to_ascii_lowercase();
    let path_lit = abs_path.to_string_lossy().replace('\\', "/");
    let quoted = path_lit.replace('\'', "''");
    let expr = match ext.as_str() {
        "csv" | "tsv" | "txt" => format!("read_csv_auto('{quoted}')"),
        "parquet" => format!("read_parquet('{quoted}')"),
        // DuckDB 2.0.1 的 excel 扩展只注册 `read_xlsx`（没有 read_excel / read_excel_auto）
        "xlsx" | "xls" => format!("read_xlsx('{quoted}')"),
        "json" | "ndjson" => format!("read_json_auto('{quoted}')"),
        _ => return None,
    };
    Some(expr)
}

/// 标识符引用（双引号 + 内部转义）；可带 `schema.table`，逐段加引号。
pub(crate) fn qualified_ident(name: &str) -> String {
    name.split('.')
        .map(quote_ident)
        .collect::<Vec<_>>()
        .join(".")
}

/// 标识符引用（双引号 + 内部转义）；DuckDB 把标识符规范化为小写，读写同口径。
pub(crate) fn quote_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

pub(crate) fn sqlite_err(op: &str) -> impl Fn(rusqlite::Error) -> CoreError + '_ {
    move |e| {
        CoreError::storage(StorageError::Persistence {
            store: "analytics_resources_global".to_string(),
            operation: op.to_string(),
            reason: e.to_string(),
        })
    }
}

pub(crate) fn duckdb_err(op: &str, reason: &str) -> CoreError {
    CoreError::storage(StorageError::Persistence {
        store: "analytics_duckdb_global".to_string(),
        operation: op.to_string(),
        reason: reason.to_string(),
    })
}
