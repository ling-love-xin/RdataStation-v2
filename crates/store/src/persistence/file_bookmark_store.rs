//! 文件书签的持久化载体（非草稿箱文件）。
//!
//! ## 为什么需要它
//!
//! 书签原先只活在两处：草稿箱文件的集中 sidecar（`.RSmeta/scratchpad/meta/**`）
//! 与编辑器会话内存。**项目的普通文件一关就丢**——`WorkbenchMeta::save_doc` 会把
//! 非草稿箱文件的 `bookmarks` 清空再写便携层（铁律：便携层只随文件走、不替文件记状态）。
//!
//! 用户拍板的落点：非草稿箱文件的书签进**项目库**的独立表，按"项目 + 项目内相对路径"
//! 记住，重开同一文件能复现；草稿箱文件继续走 sidecar（草稿箱的「书签」分组扫的就是它）。
//!
//! ## 为什么不是全局库
//!
//! 书签描述的是"这份文件里的这一行"，文件属于项目；项目间同名路径（如都叫 `q.sql`）
//! 不许互相串。项目删掉时行随 `project.db` 一起消失，不需要额外清理。
//!
//! ## 同步 API
//!
//! 与 `workbench_context_store` / `sql_history_store` 同一口径：自建短命 rusqlite 连接，
//! 面向 UI 线程的轻量调用（一次一条文件的书签），不持有异步池。

use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use shared::error::{CoreError, StorageError};

/// 表名（项目库内，与连接 / 标签 / 历史并列）。
const TABLE: &str = "file_bookmarks";

/// 一条书签（落库形态）。
///
/// 与 `editor_model::meta::types::Bookmark` 字段同义但不复用：store 只向下依赖，
/// 不认识编辑器模型；app 侧负责两者互转。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BookmarkRow {
    /// 行号（1 基）
    pub line: usize,
    #[serde(default)]
    pub label: String,
    /// 行锚（按内容找回；旧记录为空）
    #[serde(default)]
    pub anchor: String,
}

/// 一个文件的书签集合（按行号升序）。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FileBookmarks {
    pub rows: Vec<BookmarkRow>,
    /// 最近写入时间（毫秒；没有记录时为 0）
    pub updated_at_ms: u64,
}

/// 文件书签存储（持有一个项目库连接）。
pub struct FileBookmarkStore {
    conn: Connection,
    project_root: PathBuf,
}

impl FileBookmarkStore {
    /// 打开项目的书签表（`{项目}/.RSmeta/project.db`）。
    pub fn open_project(root: &Path) -> Result<Self, CoreError> {
        let path = root
            .join(crate::persistence::connection_org_store::RS_META_DIR_NAME)
            .join(crate::persistence::connection_org_store::PROJECT_DB_NAME);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(io_err)?;
        }
        let conn = Connection::open(&path).map_err(|e| storage_err("open_bookmark_store", e))?;
        let store = Self {
            conn,
            project_root: root.to_path_buf(),
        };
        store.ensure_tables()?;
        Ok(store)
    }

    /// 测试 / 多环境：指定库文件路径。
    pub fn open_at(path: PathBuf) -> Result<Self, CoreError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(io_err)?;
        }
        let conn = Connection::open(&path).map_err(|e| storage_err("open_bookmark_store", e))?;
        let store = Self {
            conn,
            project_root: path.parent().unwrap_or(Path::new(".")).to_path_buf(),
        };
        store.ensure_tables()?;
        Ok(store)
    }

    fn ensure_tables(&self) -> Result<(), CoreError> {
        // 项目库的主力连接由 `ProjectDatabaseManager` 持池并发写；本条短命连接撞上
        // 写锁时应当等（与 `project_db::open` 的 5s 口径一致），而不是立刻报 BUSY。
        let _ = self.conn.busy_timeout(std::time::Duration::from_secs(5));
        self.conn
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS file_bookmarks (
                    path_key      TEXT PRIMARY KEY,
                    bookmarks     TEXT NOT NULL,
                    updated_at_ms INTEGER NOT NULL DEFAULT 0
                );",
            )
            .map_err(|e| storage_err("create_file_bookmarks", e))
    }

    /// 项目根（调用方拼相对路径用）。
    pub fn project_root(&self) -> &Path {
        &self.project_root
    }

    /// 读某个文件的书签（没有记录 = 空集合）。
    pub fn load(&self, path_key: &str) -> Result<FileBookmarks, CoreError> {
        let found: Option<(String, i64)> = self
            .conn
            .query_row(
                &format!("SELECT bookmarks, updated_at_ms FROM {TABLE} WHERE path_key = ?1"),
                params![path_key],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(|e| storage_err("load_file_bookmarks", e))?;
        let Some((text, updated)) = found else {
            return Ok(FileBookmarks::default());
        };
        // 坏 JSON 不当作"没有书签"以外的结论：按空读，并把原因带上（用户能看见日志）。
        let mut rows: Vec<BookmarkRow> = serde_json::from_str(&text).map_err(|e| {
            storage_err(
                "parse_file_bookmarks",
                rusqlite::Error::ToSqlConversionFailure(Box::new(e)),
            )
        })?;
        rows.sort_by_key(|b| b.line);
        Ok(FileBookmarks {
            rows,
            updated_at_ms: updated.max(0) as u64,
        })
    }

    /// 写某个文件的书签（整份覆盖）；空集合 = 删行。
    pub fn save(
        &self,
        path_key: &str,
        rows: &[BookmarkRow],
        updated_at_ms: u64,
    ) -> Result<(), CoreError> {
        if rows.is_empty() {
            return self.remove(path_key).map(|_| ());
        }
        let mut sorted = rows.to_vec();
        sorted.sort_by_key(|b| b.line);
        let text = serde_json::to_string(&sorted)
            .map_err(|e| io_err(std::io::Error::other(e.to_string())))?;
        self.conn
            .execute(
                &format!(
                    "INSERT INTO {TABLE} (path_key, bookmarks, updated_at_ms)
                     VALUES (?1, ?2, ?3)
                     ON CONFLICT(path_key) DO UPDATE SET
                        bookmarks = excluded.bookmarks,
                        updated_at_ms = excluded.updated_at_ms"
                ),
                params![path_key, text, updated_at_ms as i64],
            )
            .map_err(|e| storage_err("save_file_bookmarks", e))?;
        Ok(())
    }

    /// 删掉某个文件的整份书签；返回是否真删到。
    pub fn remove(&self, path_key: &str) -> Result<bool, CoreError> {
        let affected = self
            .conn
            .execute(
                &format!("DELETE FROM {TABLE} WHERE path_key = ?1"),
                params![path_key],
            )
            .map_err(|e| storage_err("remove_file_bookmarks", e))?;
        Ok(affected > 0)
    }

    /// 有书签的文件数（诊断 / 测试用）。
    pub fn count(&self) -> Result<usize, CoreError> {
        let n: i64 = self
            .conn
            .query_row(&format!("SELECT COUNT(*) FROM {TABLE}"), [], |r| r.get(0))
            .map_err(|e| storage_err("count_file_bookmarks", e))?;
        Ok(n.max(0) as usize)
    }

    /// 整表快照：`(path_key, 该书签集合)`，按 `path_key` 升序；空集合的行不返回。
    ///
    /// 谁读它：草稿箱「书签」分组的管理面——用户口径是「编辑器的书签只管本文件，
    /// 跨文件的管理在草稿箱书签分组」，那里必须同时列出项目库里的普通文件书签，
    /// 否则非草稿箱文件的书签在 UI 上没有入口，只有编辑器自己知道。
    ///
    /// 坏行（JSON 解不开）跳过而不是整表失败：一条坏记录不该让管理面整块空掉；
    /// 跳过多少条由调用方从条数差看得出（本方法不吞错误日志，写进 tracing）。
    pub fn list_all(&self) -> Result<Vec<(String, Vec<BookmarkRow>)>, CoreError> {
        let mut statement = self
            .conn
            .prepare(&format!(
                "SELECT path_key, bookmarks FROM {TABLE} ORDER BY path_key"
            ))
            .map_err(|e| storage_err("prepare_list_file_bookmarks", e))?;
        let mut rows = statement
            .query([])
            .map_err(|e| storage_err("list_file_bookmarks", e))?;
        let mut out: Vec<(String, Vec<BookmarkRow>)> = Vec::new();
        while let Some(row) = rows
            .next()
            .map_err(|e| storage_err("list_file_bookmarks", e))?
        {
            let key: String = row
                .get(0)
                .map_err(|e| storage_err("list_file_bookmarks", e))?;
            let text: String = row
                .get(1)
                .map_err(|e| storage_err("list_file_bookmarks", e))?;
            match serde_json::from_str::<Vec<BookmarkRow>>(&text) {
                Ok(mut found) => {
                    found.sort_by_key(|b| b.line);
                    if !found.is_empty() {
                        out.push((key, found));
                    }
                }
                Err(error) => {
                    tracing::warn!(path_key = key, %error, "书签库: 单条记录解不开，跳过");
                }
            }
        }
        Ok(out)
    }
}

fn storage_err(operation: &str, e: rusqlite::Error) -> CoreError {
    CoreError::storage(StorageError::Persistence {
        store: "sqlite".to_string(),
        operation: operation.to_string(),
        reason: e.to_string(),
    })
}

fn io_err(e: std::io::Error) -> CoreError {
    CoreError::storage(StorageError::Persistence {
        store: "sqlite".to_string(),
        operation: "create_bookmark_dir".to_string(),
        reason: e.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store(name: &str) -> (PathBuf, FileBookmarkStore) {
        let dir = std::env::temp_dir().join(format!("rds_bookmarks_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("mkdir");
        let store = FileBookmarkStore::open_at(dir.join("project.db")).expect("open");
        (dir, store)
    }

    fn row(line: usize, label: &str) -> BookmarkRow {
        BookmarkRow {
            line,
            label: label.to_string(),
            anchor: format!("anchor-{line}"),
        }
    }

    #[test]
    fn bookmarks_round_trip_per_file() {
        let (dir, store) = store("roundtrip");
        store
            .save("queries/a.sql", &[row(3, "review"), row(1, "top")], 1000)
            .expect("save");
        store
            .save("queries/b.sql", &[row(9, "other")], 2000)
            .expect("save b");

        let a = store.load("queries/a.sql").expect("load");
        assert_eq!(a.rows, vec![row(1, "top"), row(3, "review")], "按行号升序");
        assert_eq!(a.updated_at_ms, 1000);
        assert_eq!(store.load("queries/b.sql").expect("b").rows.len(), 1);
        assert!(
            store
                .load("queries/missing.sql")
                .expect("missing")
                .rows
                .is_empty(),
            "没记录 = 空，不是报错"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn saving_again_replaces_the_whole_file_set() {
        let (dir, store) = store("replace");
        store
            .save("a.sql", &[row(1, "one"), row(2, "two")], 1000)
            .expect("first");
        store
            .save("a.sql", &[row(5, "five")], 2000)
            .expect("second");
        let got = store.load("a.sql").expect("load");
        assert_eq!(got.rows, vec![row(5, "five")], "整份覆盖，不合并");
        assert_eq!(got.updated_at_ms, 2000);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn an_empty_set_removes_the_row_instead_of_storing_empty_json() {
        let (dir, store) = store("empty");
        store.save("a.sql", &[row(1, "one")], 1000).expect("save");
        store.save("a.sql", &[], 2000).expect("clear");
        assert_eq!(store.count().expect("count"), 0, "空集合删行，不留垃圾");
        assert!(store.load("a.sql").expect("load").rows.is_empty());
        assert!(
            !store.remove("a.sql").expect("remove again"),
            "再删一次是 no-op"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn list_all_snapshots_every_file_and_skips_a_corrupt_row() {
        let (dir, store) = store("list_all");
        store
            .save("queries/b.sql", &[row(4, "b")], 1000)
            .expect("b");
        store
            .save("queries/a.sql", &[row(2, "a2"), row(1, "a1")], 2000)
            .expect("a");
        // 手塞一条坏 JSON（模拟旧版本写坏 / 手工改坏）：不该让整表读不出来
        store
            .conn
            .execute(
                "INSERT INTO file_bookmarks (path_key, bookmarks, updated_at_ms) VALUES ('bad.sql', 'not-json', 0)",
                [],
            )
            .expect("bad row");

        let all = store.list_all().expect("list");
        assert_eq!(
            all.iter().map(|(key, _)| key.as_str()).collect::<Vec<_>>(),
            vec!["queries/a.sql", "queries/b.sql"],
            "按 path_key 升序，坏行跳过"
        );
        assert_eq!(
            all[0].1,
            vec![row(1, "a1"), row(2, "a2")],
            "集合内按行号升序"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_project_store_lands_in_rsmeta_project_db() {
        let dir = std::env::temp_dir().join(format!("rds_bookmarks_path_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("mkdir");
        let store = FileBookmarkStore::open_project(&dir).expect("open project");
        assert_eq!(store.project_root(), dir.as_path());
        store.save("a.sql", &[row(1, "one")], 1000).expect("save");
        drop(store);
        let db = dir.join(".RSmeta").join("project.db");
        assert!(db.exists(), "落点是项目根下的 .RSmeta/project.db");
        let raw = Connection::open(&db).expect("raw");
        let n: i64 = raw
            .query_row("SELECT COUNT(*) FROM file_bookmarks", [], |r| r.get(0))
            .expect("count");
        assert_eq!(n, 1);
        let _ = std::fs::remove_dir_all(dir);
    }
}
