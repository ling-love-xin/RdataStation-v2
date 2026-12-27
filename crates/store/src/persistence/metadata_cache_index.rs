//! 元数据缓存索引（**按域落盘**，与缓存载荷同域）。
//!
//! 设计见 `docs/architecture/project/project-directory-layout.md` §6。要点：
//!
//! - **一个域一份索引**：全局 `<RDS_HOME>/data/system/metadata/index.sqlite`、
//!   项目 `<project>/.RSmeta/metadata/index.sqlite`——域隔离由目录保证，索引里不再
//!   冗余 `project_path`（原来那列永远是 NULL）。
//! - 载荷与索引同域：`<域>/conn/<fp>.sqlite`（一个源库一份，指纹共享）。
//! - 表按 `fingerprint` 聚合成一行，`ref_conn_ids` 逗号分隔记录引用它的连接。
//! - 生命周期：缓存文件**首次打开**时登记（那时才知道域），连接删除时 `release`
//!   （进程内排队，下一次打开任意域索引时统一摘除引用）。
//! - 失败降级：索引写盘失败只 warn——它是诊断 / 管理用途，不影响缓存读写。

use std::cell::RefCell;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, params};

use shared::error::CoreError;

// 测试用：把**全局域**根替换到临时目录（线程局部；项目域仍按真实项目根）。
thread_local! {
    static GLOBAL_ROOT_OVERRIDE: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
}

#[cfg(test)]
fn set_global_root_override_for_tests(path: PathBuf) {
    GLOBAL_ROOT_OVERRIDE.with(|c| *c.borrow_mut() = Some(path));
}

/// 缓存作用域域（由缓存**目录**决定，不由 conn_id 前缀推断）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CacheScope {
    /// 全局域（`G_`）：`<RDS_HOME>/data/system/metadata`
    Global,
    /// 项目域（`P_`）：`<project>/.RSmeta/metadata`
    Project,
}

/// 一个缓存域的根（`.../metadata`），载荷在 `conn/`、索引在 `index.sqlite`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CacheDomain {
    root: PathBuf,
    scope: CacheScope,
}

impl CacheDomain {
    /// 全局域根：`<RDS_HOME>/data/system/metadata`。
    pub fn global() -> Result<Self, CoreError> {
        if let Some(dir) = GLOBAL_ROOT_OVERRIDE.with(|c| c.borrow().clone()) {
            return Ok(Self {
                root: dir,
                scope: CacheScope::Global,
            });
        }
        Ok(Self {
            root: crate::persistence::get_system_dir()?.join(paths::project::METADATA_DIR_NAME),
            scope: CacheScope::Global,
        })
    }

    /// 项目域根：`<project>/.RSmeta/metadata`。
    pub fn project(project_root: &Path) -> Self {
        Self {
            root: paths::ProjectPaths::new(project_root).metadata_dir(),
            scope: CacheScope::Project,
        }
    }

    /// 按连接作用域取域；项目连接必须给项目根。
    pub fn for_conn(conn_id: &str, project_root: Option<&Path>) -> Result<Self, CoreError> {
        if crate::persistence::id_prefix::uses_project_storage(conn_id) {
            let root = project_root.ok_or_else(|| {
                CoreError::common(shared::error::CommonError::General(
                    "Project path is required for project connection cache".to_string(),
                ))
            })?;
            Ok(Self::project(root))
        } else {
            Self::global()
        }
    }

    pub fn scope(&self) -> CacheScope {
        self.scope
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// 载荷目录：`<域>/conn`（一个源库一份 `<fp>.sqlite`）。
    pub fn payload_dir(&self) -> PathBuf {
        self.root.join(paths::project::METADATA_CONN_DIR_NAME)
    }

    /// 索引文件：`<域>/index.sqlite`。
    pub fn index_path(&self) -> PathBuf {
        self.root.join(paths::project::METADATA_INDEX_FILE)
    }
}

/// 索引条目（缓存管理 / 诊断展示用）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CacheIndexEntry {
    /// 身份指纹（即缓存文件名 `<fp>.sqlite`）
    pub fingerprint: String,
    /// 作用域域（= 所在索引的域）
    pub scope: CacheScope,
    /// 可读描述（最后登记连接的规范化串）
    pub description: String,
    /// 引用该缓存的连接 id 列表
    pub ref_conn_ids: Vec<String>,
    /// 最后使用时间（unix 秒）
    pub last_used_at: i64,
    /// 创建时间（unix 秒）
    pub created_at: i64,
}

/// 待释放的连接 id（`release` 时排队；下一次打开任意域索引时摘除引用）。
///
/// 为什么排队：连接删除的调用点只有 `conn_id`，拿不到项目根 → 无从知道去哪个域摘。
/// 排队后由"下一次真正打开某域索引"的动作就地处理，语义仍然是"删除即释放"。
fn pending_release() -> &'static Mutex<HashSet<String>> {
    static PENDING: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    PENDING.get_or_init(|| Mutex::new(HashSet::new()))
}

fn open(domain: &CacheDomain) -> Result<Connection, CoreError> {
    let dir = domain.root();
    std::fs::create_dir_all(dir).map_err(|e| {
        CoreError::storage(shared::error::StorageError::Persistence {
            store: "sqlite".to_string(),
            operation: "create_metadata_dir".to_string(),
            reason: format!("{}: {e}", dir.display()),
        })
    })?;
    let conn = Connection::open(domain.index_path()).map_err(|e| {
        CoreError::storage(shared::error::StorageError::Persistence {
            store: "sqlite".to_string(),
            operation: "open_metadata_cache_index".to_string(),
            reason: e.to_string(),
        })
    })?;
    let _ = conn.execute_batch(
        "PRAGMA journal_mode=WAL; \
         PRAGMA busy_timeout=5000; \
         PRAGMA synchronous=NORMAL;",
    );
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS cache_index (
            fingerprint TEXT PRIMARY KEY,
            description TEXT NOT NULL DEFAULT '',
            ref_conn_ids TEXT NOT NULL DEFAULT '',
            last_used_at INTEGER NOT NULL,
            created_at INTEGER NOT NULL
        );",
    )
    .map_err(io_err)?;
    flush_pending(&conn)?;
    Ok(conn)
}

/// 摘除排队中的释放（幂等：列表里没有就什么都不做）。
fn flush_pending(conn: &Connection) -> Result<(), CoreError> {
    let ids: Vec<String> = {
        let mut set = pending_release()
            .lock()
            .map_err(|_| CoreError::from("pending release lock poisoned".to_string()))?;
        if set.is_empty() {
            return Ok(());
        }
        set.drain().collect()
    };
    for conn_id in ids {
        release_in(conn, &conn_id)?;
    }
    Ok(())
}

fn release_in(conn: &Connection, conn_id: &str) -> Result<(), CoreError> {
    let rows: Vec<(String, String)> = conn
        .prepare("SELECT fingerprint, ref_conn_ids FROM cache_index WHERE ref_conn_ids != ''")
        .and_then(|mut stmt| {
            stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
                .and_then(|rows| rows.collect::<Result<Vec<_>, _>>())
        })
        .map_err(io_err)?;
    for (fp, refs) in rows {
        let kept: Vec<&str> = refs
            .split(',')
            .filter(|s| !s.is_empty() && *s != conn_id)
            .collect();
        if kept.len() as i64 == refs.split(',').filter(|s| !s.is_empty()).count() as i64 {
            continue;
        }
        conn.execute(
            "UPDATE cache_index SET ref_conn_ids = ?1 WHERE fingerprint = ?2",
            params![kept.join(","), fp],
        )
        .map_err(io_err)?;
    }
    Ok(())
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// 登记引用（同一个指纹的多条连接聚合成一行；同 conn_id 重复登记不叠加）。
pub fn record(
    domain: &CacheDomain,
    fp: &str,
    conn_id: &str,
    description: &str,
) -> Result<(), CoreError> {
    let conn = open(domain)?;
    let now = now_secs();

    let existing: Option<String> = conn
        .query_row(
            "SELECT ref_conn_ids FROM cache_index WHERE fingerprint = ?1",
            [fp],
            |row| row.get(0),
        )
        .ok();

    let mut list: Vec<String> = existing
        .as_deref()
        .unwrap_or("")
        .split(',')
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    if !list.iter().any(|c| c == conn_id) {
        list.push(conn_id.to_string());
    }

    conn.execute(
        "INSERT INTO cache_index (fingerprint, description, ref_conn_ids, last_used_at, created_at)
         VALUES (?1, ?2, ?3, ?4, ?4)
         ON CONFLICT(fingerprint) DO UPDATE SET
           description = excluded.description,
           ref_conn_ids = excluded.ref_conn_ids,
           last_used_at = excluded.last_used_at",
        params![fp, description, list.join(","), now],
    )
    .map_err(io_err)?;
    Ok(())
}

/// 释放引用（连接删除时调用）：排队，下一次打开某域索引时摘除。
pub fn release(conn_id: &str) -> Result<(), CoreError> {
    let mut set = pending_release()
        .lock()
        .map_err(|_| CoreError::from("pending release lock poisoned".to_string()))?;
    set.insert(conn_id.to_string());
    Ok(())
}

fn row_to_entry(
    scope: CacheScope,
) -> impl Fn(&rusqlite::Row<'_>) -> rusqlite::Result<CacheIndexEntry> {
    move |row| {
        Ok(CacheIndexEntry {
            fingerprint: row.get(0)?,
            scope,
            description: row.get(1)?,
            ref_conn_ids: row
                .get::<_, String>(2)?
                .split(',')
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect(),
            last_used_at: row.get(3)?,
            created_at: row.get(4)?,
        })
    }
}

/// 本域全部索引条目（含孤儿；按最后使用倒序）。
pub fn list(domain: &CacheDomain) -> Result<Vec<CacheIndexEntry>, CoreError> {
    let conn = open(domain)?;
    let mut stmt = conn
        .prepare(
            "SELECT fingerprint, description, ref_conn_ids, last_used_at, created_at
             FROM cache_index ORDER BY last_used_at DESC",
        )
        .map_err(io_err)?;
    let rows = stmt
        .query_map([], row_to_entry(domain.scope()))
        .map_err(io_err)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(io_err)?;
    Ok(rows)
}

/// 孤儿条目：引用列表为空（连接已删除但缓存文件还在）。
pub fn orphans(domain: &CacheDomain) -> Result<Vec<CacheIndexEntry>, CoreError> {
    Ok(list(domain)?
        .into_iter()
        .filter(|e| e.ref_conn_ids.is_empty())
        .collect())
}

/// 清理本域孤儿索引行（不删文件，返回清理行数）。
pub fn prune_orphans(domain: &CacheDomain) -> Result<usize, CoreError> {
    let conn = open(domain)?;
    conn.execute("DELETE FROM cache_index WHERE ref_conn_ids = ''", [])
        .map_err(io_err)
}

/// 孤儿缓存条目（缓存管理 UI 展示用；文件路径由域直接给出，不再有"定位不到"的情况）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrphanCacheEntry {
    pub fingerprint: String,
    pub description: String,
    pub last_used_at: i64,
    pub scope: CacheScope,
    pub file_path: PathBuf,
    pub file_size: u64,
}

/// 本域孤儿缓存条目列表（含文件路径与大小）。
pub fn list_orphan_cache_entries(domain: &CacheDomain) -> Result<Vec<OrphanCacheEntry>, CoreError> {
    let dir = domain.payload_dir();
    Ok(orphans(domain)?
        .into_iter()
        .map(|e| {
            let path = dir.join(format!("{}.sqlite", e.fingerprint));
            let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
            OrphanCacheEntry {
                fingerprint: e.fingerprint,
                description: e.description,
                last_used_at: e.last_used_at,
                scope: e.scope,
                file_path: path,
                file_size: size,
            }
        })
        .collect())
}

/// 删除本域孤儿缓存文件（先删文件，索引行由 [`prune_orphans`] 清）。返回删除文件数。
pub fn cleanup_orphan_cache_files(domain: &CacheDomain) -> Result<usize, CoreError> {
    let mut removed = 0usize;
    for e in list_orphan_cache_entries(domain)? {
        if !e.file_path.exists() {
            continue;
        }
        match std::fs::remove_file(&e.file_path) {
            Ok(()) => removed += 1,
            Err(err) => {
                tracing::warn!(
                    "[cache-index] 孤儿缓存文件删除失败 {:?}: {err}",
                    e.file_path
                )
            }
        }
    }
    Ok(removed)
}

fn io_err(e: rusqlite::Error) -> CoreError {
    CoreError::storage(shared::error::StorageError::Persistence {
        store: "sqlite".to_string(),
        operation: "metadata_cache_index".to_string(),
        reason: e.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 每个测试独立的全局域根（线程局部覆盖，互不污染）。
    fn isolated_global() -> CacheDomain {
        static SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "rds_idx_test_{}_{}_{}",
            std::process::id(),
            now_secs(),
            seq
        ));
        std::fs::create_dir_all(&dir).unwrap();
        set_global_root_override_for_tests(dir);
        CacheDomain::global().expect("global domain")
    }

    fn domain_with_temp_project() -> CacheDomain {
        static SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "rds_idx_proj_{}_{}_{}",
            std::process::id(),
            now_secs(),
            seq
        ));
        std::fs::create_dir_all(&dir).unwrap();
        CacheDomain::project(&dir)
    }

    #[test]
    fn record_release_roundtrip() {
        let d = domain_with_temp_project();
        record(&d, "fp_a", "P_conn_1", "v1|mysql|orders").unwrap();
        record(&d, "fp_a", "P_conn_2", "v1|mysql|orders").unwrap();
        record(&d, "fp_a", "P_conn_1", "v1|mysql|orders").unwrap(); // 幂等

        let all = list(&d).unwrap();
        let e = all.iter().find(|e| e.fingerprint == "fp_a").unwrap();
        assert_eq!(e.ref_conn_ids, vec!["P_conn_1", "P_conn_2"]);
        assert_eq!(e.scope, CacheScope::Project);

        release("P_conn_1").unwrap();
        let all = list(&d).unwrap(); // 打开即 flush 排队释放
        let e = all.iter().find(|e| e.fingerprint == "fp_a").unwrap();
        assert_eq!(e.ref_conn_ids, vec!["P_conn_2"]);

        release("P_conn_2").unwrap();
        assert_eq!(orphans(&d).unwrap().len(), 1);
        assert_eq!(prune_orphans(&d).unwrap(), 1);
        assert!(list(&d).unwrap().is_empty());
    }

    #[test]
    fn domains_are_isolated_files() {
        let g = isolated_global();
        let p = domain_with_temp_project();
        record(&g, "fp_g", "G_conn_x", "全局").unwrap();
        record(&p, "fp_p", "P_conn_x", "项目").unwrap();

        assert_eq!(g.scope(), CacheScope::Global);
        assert_eq!(p.scope(), CacheScope::Project);
        assert_ne!(g.index_path(), p.index_path());
        assert_eq!(list(&g).unwrap().len(), 1);
        assert_eq!(list(&p).unwrap().len(), 1);
        assert_eq!(g.payload_dir(), g.root().join("conn"));
        assert_eq!(p.index_path().file_name().unwrap(), "index.sqlite");
    }

    #[test]
    fn orphan_file_cleanup_removes_only_this_domain() {
        let d = domain_with_temp_project();
        record(&d, "fp_orph", "P_conn_orph", "孤儿").unwrap();
        record(&d, "fp_live", "P_conn_live", "在用").unwrap();

        std::fs::create_dir_all(d.payload_dir()).unwrap();
        let orphan_file = d.payload_dir().join("fp_orph.sqlite");
        let live_file = d.payload_dir().join("fp_live.sqlite");
        std::fs::write(&orphan_file, b"x").unwrap();
        std::fs::write(&live_file, b"x").unwrap();

        release("P_conn_orph").unwrap();
        let entries = list_orphan_cache_entries(&d).unwrap();
        let e = entries.iter().find(|e| e.fingerprint == "fp_orph").unwrap();
        assert_eq!(e.file_size, 1);
        assert_eq!(e.file_path, orphan_file);

        assert_eq!(cleanup_orphan_cache_files(&d).unwrap(), 1);
        assert!(!orphan_file.exists());
        assert!(live_file.exists(), "仍在引用的缓存不删");
    }
}
