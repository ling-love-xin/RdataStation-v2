//! 表型资产的 Parquet 落点（CAS）。
//!
//! 目录（全局内容寻址，与文件型资产的 `{system}/cas/blobs` 并列）：
//!
//! ```text
//! {system}/cas/tables/
//! ├── <aa>/<sha256>.parquet     # 一个版本 = 一份不可变 parquet
//! └── staging/<uuid>.parquet    # 写入暂存，校验后原子转正
//! ```
//!
//! 为什么一个版本一份 parquet、按内容 hash 去重：同一张表被反复归档时内容不变就
//! 不重复占盘；「恢复历史版本」只改 manifest 指向，不复制字节（方案 §3.3）。
//!
//! **本模块只负责写、读与导出**，不决定"什么时候用 Parquet 存"：**2026-12-10 起全局**表快照
//! 就是这里的 parquet（`table_snapshots.storage = 'parquet'`，`analytics_table = cas:<sha256>`）；
//! 项目侧 `storage = 'table'` 的 `rds_archive.arc_*` 只作存量。
//!
//! 设计出处：`docs/architecture/database/engine-project-root-and-parquet-assets.md` §3。

use std::io::Read;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use shared::error::{CoreError, StorageError};

/// CAS 下存放表型 blob 的子目录名。
pub const TABLES_DIR_NAME: &str = "tables";
const STAGING_DIR_NAME: &str = "staging";
const HASH_CHUNK: usize = 64 * 1024;

/// 不能可靠往返 Parquet 的类型前缀（方案 §3.4：拒绝升级并说明列名，不静默降精度）。
const UNSUPPORTED_TYPE_PREFIXES: &[&str] = &["ENUM", "UNION", "HUGEINT", "UHUGEINT", "BIT"];

/// 全局 CAS 根（`{system}/cas`）下的表型资产仓。
///
/// 表资产是**跨项目共享**的：同内容只存一份，靠 sha256 去重。所以它的落点是系统目录，
/// 不是项目目录——这一点与引擎 Secret / 扩展（项目级）刻意不同。
pub fn system_table_cas() -> Result<TableCas, CoreError> {
    let system = engine::migration::get_system_dir()?;
    Ok(TableCas::new(system.join("cas")))
}

/// 一份已入库的表快照 blob。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableBlob {
    /// parquet 文件内容的 sha256（十六进制，小写）。
    pub sha256: String,
    /// 文件字节数。
    pub bytes: u64,
    /// 行数（写入时从源表统计，并在读回时核对）。
    pub rows: i64,
}

/// 表型资产的 CAS（按 `{system}/cas` 根实例化）。
#[derive(Debug, Clone)]
pub struct TableCas {
    root: PathBuf,
}

impl TableCas {
    /// 以**全局 CAS 根**（`{system}/cas`）构造；内部再进 `tables/`。
    pub fn new(cas_root: impl Into<PathBuf>) -> Self {
        Self {
            root: cas_root.into().join(TABLES_DIR_NAME),
        }
    }

    /// 直接指定 `tables/` 这一层（测试或迁移脚本用）。
    pub fn at_tables_root(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn staging_dir(&self) -> PathBuf {
        self.root.join(STAGING_DIR_NAME)
    }

    /// blob 的绝对路径：`<aa>/<sha>.parquet`。
    pub fn blob_path(&self, sha256: &str) -> Result<PathBuf, CoreError> {
        validate_sha256(sha256)?;
        Ok(self
            .root
            .join(&sha256[..2])
            .join(format!("{sha256}.parquet")))
    }

    /// 该 blob 是否已在本机（跨机器场景下"不在本机"要明确报，见方案 §3.6）。
    pub fn has(&self, sha256: &str) -> bool {
        self.blob_path(sha256)
            .map(|path| path.is_file())
            .unwrap_or(false)
    }

    /// 读这张表的 SQL 表达式：`read_parquet('<本机绝对路径>')`。
    ///
    /// 只用于**打开时**把逻辑引用物化成 SQL；不要把结果持久化进视图——换机器后
    /// 绝对路径就失效了，视图必须在下次打开时重建（方案 §3.6）。
    pub fn read_expr(&self, sha256: &str) -> Result<String, CoreError> {
        let path = self.blob_path(sha256)?;
        if !path.is_file() {
            return Err(asset_err(
                "read_expr",
                format!(
                    "资产不在本机（{}…）：{} 缺少 parquet blob",
                    &sha256[..sha256.len().min(12)],
                    path.display()
                ),
            ));
        }
        Ok(format!("read_parquet({})", quote_path(&path)))
    }

    /// 把 `schema.table` 导出成 parquet 并入 CAS（内容相同则复用已有 blob）。
    ///
    /// 步骤：类型边界 → 统计行数 → `COPY` 到 staging → 读回核对行数 → hash →
    /// 原子 rename。任何一步失败都会清掉 staging，不留半截文件。
    pub fn export(
        &self,
        conn: &duckdb::Connection,
        schema: &str,
        table: &str,
    ) -> Result<TableBlob, CoreError> {
        let source = qualified_name(schema, table);
        // 表不存在时 `COPY` 的报错是 "Table with name ... does not exist"，先探一下给出
        // 带 schema 的明确错误。
        self.export_source(
            conn,
            &source,
            &format!("源表 {schema}.{table} 不存在或不可读"),
        )
    }

    /// 导出任意“可 FROM 的源”到 CAS：`read_parquet('<sha路径>')`、`read_csv(...)` 等。
    ///
    /// 文件型升级（源本身不是表）走这条，避免为了算 manifest 或导出而在库里
    /// 建一张中转表——那类表正是这轮要去掉的东西。
    pub fn export_query(
        &self,
        conn: &duckdb::Connection,
        source: &str,
    ) -> Result<TableBlob, CoreError> {
        self.export_source(conn, source, &format!("源查询不可读：{source}"))
    }

    fn export_source(
        &self,
        conn: &duckdb::Connection,
        source: &str,
        missing: &str,
    ) -> Result<TableBlob, CoreError> {
        conn.prepare(&format!("SELECT * FROM {source} LIMIT 0"))
            .map_err(|error| asset_err("export", format!("{missing}：{error}")))?;

        // `DESCRIBE read_csv(...)` 是语法错误，表函数必须写成 `DESCRIBE SELECT * FROM ...`。
        ensure_describe_roundtrip_safe(conn, &format!("DESCRIBE SELECT * FROM {source}"))?;

        let rows: i64 = conn
            .query_row(&format!("SELECT count(*) FROM {source}"), [], |row| {
                row.get(0)
            })
            .map_err(|error| asset_err("export_count", error.to_string()))?;

        std::fs::create_dir_all(self.staging_dir())
            .map_err(|error| asset_io(&self.staging_dir(), "create_staging_dir", error))?;
        let staging = self
            .staging_dir()
            .join(format!("{}.parquet", uuid::Uuid::new_v4().simple()));

        let copy = format!(
            "COPY (SELECT * FROM {source}) TO {} (FORMAT parquet, COMPRESSION zstd)",
            quote_path(&staging)
        );
        if let Err(error) = conn.execute_batch(&copy) {
            let _ = std::fs::remove_file(&staging);
            return Err(asset_err("export_copy", error.to_string()));
        }

        // 读回核对：行数不一致说明导出过程被截断/类型转换丢行，绝不能登记成"版本"。
        let read_back: Result<i64, _> = conn.query_row(
            &format!(
                "SELECT count(*) FROM read_parquet({})",
                quote_path(&staging)
            ),
            [],
            |row| row.get(0),
        );
        match read_back {
            Ok(read_rows) if read_rows == rows => {}
            Ok(read_rows) => {
                let _ = std::fs::remove_file(&staging);
                return Err(asset_err(
                    "export_verify",
                    format!("导出后行数不一致：源 {rows} 行，parquet {read_rows} 行"),
                ));
            }
            Err(error) => {
                let _ = std::fs::remove_file(&staging);
                return Err(asset_err("export_verify", error.to_string()));
            }
        }

        let bytes = std::fs::metadata(&staging)
            .map_err(|error| asset_io(&staging, "stat_staging", error))?
            .len();
        let sha256 = hash_file(&staging)?;
        let target = self.blob_path(&sha256)?;
        if target.is_file() {
            // 内容寻址：同一份内容已经在了，丢掉暂存即可。
            let _ = std::fs::remove_file(&staging);
            return Ok(TableBlob {
                sha256,
                bytes,
                rows,
            });
        }
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| asset_io(parent, "create_blob_dir", error))?;
        }
        std::fs::rename(&staging, &target).map_err(|error| {
            let _ = std::fs::remove_file(&staging);
            asset_io(&target, "commit_blob", error)
        })?;

        Ok(TableBlob {
            sha256,
            bytes,
            rows,
        })
    }
}

/// 升级前探测列类型：`ENUM` / `UNION` / `HUGEINT` / `BIT` 等 Parquet 往返有风险的
/// 类型一律拒绝，并点名是哪些列——静默降精度比失败更糟。
pub fn ensure_parquet_roundtrip_safe(
    conn: &duckdb::Connection,
    schema: &str,
    table: &str,
) -> Result<(), CoreError> {
    ensure_describe_roundtrip_safe(conn, &format!("DESCRIBE {}", qualified_name(schema, table)))
}

fn ensure_describe_roundtrip_safe(
    conn: &duckdb::Connection,
    describe: &str,
) -> Result<(), CoreError> {
    let mut stmt = conn
        .prepare(describe)
        .map_err(|error| asset_err("describe", error.to_string()))?;
    let rows = stmt
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(|error| asset_err("describe_rows", error.to_string()))?;

    let mut rejected: Vec<String> = Vec::new();
    for row in rows {
        let (name, ty) = row.map_err(|error| asset_err("describe_row", error.to_string()))?;
        let upper = ty.trim_start().to_ascii_uppercase();
        if UNSUPPORTED_TYPE_PREFIXES
            .iter()
            .any(|prefix| upper.starts_with(prefix))
        {
            rejected.push(format!("{name} {ty}"));
        }
    }
    if !rejected.is_empty() {
        return Err(asset_err(
            "parquet_type_guard",
            format!(
                "以下列的类型不能可靠往返 Parquet，已拒绝转为表资产：{}",
                rejected.join("、")
            ),
        ));
    }
    Ok(())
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

/// SQL 字符串字面量：单引号翻倍（Windows 路径里的反斜杠原样保留）。
fn quote_path(path: &Path) -> String {
    format!("'{}'", path.display().to_string().replace('\'', "''"))
}

fn hash_file(path: &Path) -> Result<String, CoreError> {
    let mut file = std::fs::File::open(path).map_err(|error| asset_io(path, "open_hash", error))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; HASH_CHUNK];
    loop {
        let read = file
            .read(&mut buf)
            .map_err(|error| asset_io(path, "read_hash", error))?;
        if read == 0 {
            break;
        }
        hasher.update(&buf[..read]);
    }
    Ok(hex::encode(hasher.finalize()))
}

fn validate_sha256(sha256: &str) -> Result<(), CoreError> {
    if sha256.len() != 64 || !sha256.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(asset_err(
            "validate_sha256",
            format!("非法 sha256：{sha256}"),
        ));
    }
    Ok(())
}

pub(crate) fn asset_err(operation: &str, reason: impl Into<String>) -> CoreError {
    CoreError::storage(StorageError::Persistence {
        store: "table_asset_parquet".to_string(),
        operation: operation.to_string(),
        reason: reason.into(),
    })
}

fn asset_io(path: &Path, operation: &str, error: std::io::Error) -> CoreError {
    CoreError::storage(StorageError::io(
        path.display().to_string(),
        operation,
        error.to_string(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempRoot(PathBuf);

    impl Drop for TempRoot {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn temp_root(tag: &str) -> TempRoot {
        let dir = std::env::temp_dir().join(format!(
            "rds-table-parquet-{tag}-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).expect("tempdir");
        TempRoot(dir)
    }

    fn conn() -> duckdb::Connection {
        duckdb::Connection::open_in_memory().expect("duckdb")
    }

    #[test]
    fn export_writes_deduped_blob_and_reads_back() {
        let root = temp_root("export");
        let cas = TableCas::new(root.0.clone());
        let conn = conn();
        conn.execute_batch(
            "CREATE TABLE orders AS \
             SELECT 1::BIGINT AS id, 'a'::VARCHAR AS side, NULL::DOUBLE AS amount \
             UNION ALL SELECT 2, 'b', 1.5;",
        )
        .unwrap();

        let first = cas.export(&conn, "main", "orders").expect("首次导出");
        assert_eq!(first.rows, 2);
        assert!(first.bytes > 0);
        let blob = cas.blob_path(&first.sha256).expect("blob path");
        assert!(blob.is_file(), "blob 必须落在 <aa>/<sha>.parquet");
        assert!(cas.has(&first.sha256));
        assert_eq!(
            blob.parent()
                .unwrap()
                .file_name()
                .unwrap()
                .to_string_lossy(),
            first.sha256[..2].to_string(),
            "分桶目录取 sha 前两位"
        );

        // 读回：行数与内容都对（NULL 也保留）
        let count: i64 = conn
            .query_row(
                &format!(
                    "SELECT count(*) FROM {}",
                    cas.read_expr(&first.sha256).unwrap()
                ),
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, 2);
        let nulls: i64 = conn
            .query_row(
                &format!(
                    "SELECT count(*) FROM {} WHERE amount IS NULL",
                    cas.read_expr(&first.sha256).unwrap()
                ),
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(nulls, 1, "NULL 不能变成 0");

        // 内容相同 → 同一 blob，不重复占盘
        let second = cas.export(&conn, "main", "orders").expect("再次导出");
        assert_eq!(second.sha256, first.sha256);
        assert_eq!(
            std::fs::read_dir(blob.parent().unwrap()).unwrap().count(),
            1,
            "同一内容只留一份 blob"
        );
        assert_eq!(
            std::fs::read_dir(cas.root().join(STAGING_DIR_NAME))
                .map(|dir| dir.count())
                .unwrap_or(0),
            0,
            "staging 必须清干净"
        );
    }

    #[test]
    fn content_change_produces_a_new_blob() {
        let root = temp_root("changed");
        let cas = TableCas::new(root.0.clone());
        let conn = conn();
        conn.execute_batch("CREATE TABLE t AS SELECT 1::BIGINT AS id;")
            .unwrap();
        let first = cas.export(&conn, "main", "t").expect("导出 v1");

        conn.execute_batch("DELETE FROM t; INSERT INTO t VALUES (2);")
            .unwrap();
        let second = cas.export(&conn, "main", "t").expect("导出 v2");
        assert_ne!(second.sha256, first.sha256);
        assert!(cas.has(&first.sha256) && cas.has(&second.sha256));
    }

    #[test]
    fn enum_columns_are_rejected_with_the_column_name() {
        let root = temp_root("enum");
        let cas = TableCas::new(root.0.clone());
        let conn = conn();
        conn.execute_batch(
            "CREATE TYPE mood AS ENUM ('ok', 'bad'); \
             CREATE TABLE t (id BIGINT, m mood);",
        )
        .unwrap();

        let error = cas.export(&conn, "main", "t").expect_err("ENUM 必须被拒");
        let text = error.to_string();
        assert!(text.contains("m "), "错误要点名列：{text}");
        assert!(text.contains("ENUM"), "错误要带上类型：{text}");
        assert!(
            !cas.root()
                .join(STAGING_DIR_NAME)
                .read_dir()
                .map(|dir| dir.count() > 0)
                .unwrap_or(false),
            "被拒时不应留下 staging 文件"
        );
    }

    #[test]
    fn missing_table_reports_schema_and_table() {
        let root = temp_root("missing");
        let cas = TableCas::new(root.0.clone());
        let conn = conn();
        let error = cas.export(&conn, "main", "nope").expect_err("缺表必须报错");
        let text = error.to_string();
        assert!(text.contains("main.nope"), "错误要带限定名：{text}");
    }

    #[test]
    fn read_expr_reports_missing_blob_instead_of_duckdb_no_files_found() {
        let root = temp_root("absent");
        let cas = TableCas::at_tables_root(root.0.join("tables"));
        let sha = "a".repeat(64);
        let error = cas.read_expr(&sha).expect_err("缺 blob");
        assert!(
            error.to_string().contains("资产不在本机"),
            "要明确说资产不在本机：{error}"
        );
    }

    #[test]
    fn invalid_sha_is_rejected_before_touching_disk() {
        let root = temp_root("bad-sha");
        let cas = TableCas::new(root.0.clone());
        assert!(cas.blob_path("not-a-sha").is_err());
        assert!(!cas.has("not-a-sha"));
    }
}
