//! 分析引擎健康度快照：**一次采全**，界面只渲染它。
//!
//! 为什么单独立一份而不是复用 `DuckDBManager::memory_stats()`：
//!
//! - `memory_stats()` 要抢 **process 会话**的连接锁——用户正在那个会话上取样 / 导出时，
//!   这块读数就会被堵住；健康度面板是「随时点开都要有数」的东西，不能等。
//! - 它只给三样（上限 / 逻辑大小 / 临时表数）；面板还要 tag 去向、每库体积、溢写文件、
//!   会话与当前语句。
//!
//! 所以读数统一走 [`AnalysisInstance::control_connection`]：那条连接按设计不承载用户查询，
//! 只跑四条短 SQL。**render 路径不许调这里**——它至少一次连接锁 + 一次 SQL。

use std::time::{SystemTime, UNIX_EPOCH};

use duckdb::Connection;
use shared::error::{CommonError, CoreError};

use super::instance::{AnalysisInstance, SessionInfo};
use super::manager::{DuckDBManager, MemoryStats, parse_human_size};

/// `duckdb_memory()` 一行：某类内存（tag）现在占多少、其中多少已溢写到磁盘。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TagUsage {
    pub tag: String,
    /// `memory_usage_bytes`：该 tag 的**常驻**占用。
    pub bytes: u64,
    /// `temporary_storage_bytes`：该 tag 已经落到临时目录的部分（磁盘上的溢写）。
    pub spill_bytes: u64,
}

/// `pragma_database_size()` 一行：一个 catalog 的体积。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DatabaseSize {
    pub name: String,
    /// 口径见 [`read_databases`]：`memory` 取 `memory_usage`，其余取 `used_blocks * block_size`。
    pub bytes: u64,
    pub wal_bytes: u64,
    pub used_blocks: i64,
    pub total_blocks: i64,
}

/// `duckdb_temporary_files()` 一行：一个溢写文件。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TempFile {
    pub path: String,
    pub bytes: u64,
}

/// 引擎的有效设置（读回来的是**生效值**，不是设置页里存的意向值）。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct EngineSettingsView {
    pub memory_limit_bytes: u64,
    /// DuckDB 原样打印值（`1.8 GiB` 这类近似读数），界面对不上时拿它兜底说明。
    pub memory_limit_text: String,
    /// `temp_directory`（相对路径按进程工作目录解析，原样给出，界面不擅自改写）。
    pub temp_directory: String,
    /// `max_temp_directory_size` 原样文本：可能是 `16 GiB`，也可能是 `90% of available disk space`。
    pub max_temp_text: String,
    /// 上限能换算成字节时才有值；「跟随磁盘」是百分比口径，换算不出就是 `None`。
    pub max_temp_bytes: Option<u64>,
    pub threads: u32,
}

/// 一块面板的全部数据。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineSnapshot {
    pub taken_at_ms: u64,
    /// 引擎自报版本（`v2.0.1`）。
    pub version: String,
    /// 复用既有读数口径（上限 / 逻辑大小 / 临时表数）。
    pub memory: MemoryStats,
    pub settings: EngineSettingsView,
    /// 16 个 tag，按 `bytes` 降序（界面不用再排）。
    pub tags: Vec<TagUsage>,
    pub databases: Vec<DatabaseSize>,
    pub temp_files: Vec<TempFile>,
    /// 会话摘要（含角色与运行态），按 id 稳定排序。
    pub sessions: Vec<SessionInfo>,
}

impl EngineSnapshot {
    /// 全部溢写字节（各 tag 之和）。
    pub fn spill_bytes(&self) -> u64 {
        self.tags.iter().map(|tag| tag.spill_bytes).sum()
    }

    /// 溢写文件合计体积。
    pub fn temp_file_bytes(&self) -> u64 {
        self.temp_files.iter().map(|file| file.bytes).sum()
    }

    /// 正在跑语句的会话数。
    pub fn running_sessions(&self) -> usize {
        self.sessions
            .iter()
            .filter(|session| session.running)
            .count()
    }

    /// 内存占用率（`0.0..`；上限为 0 时返回 `None`，界面显示「—」而不是 Infinity）。
    pub fn memory_ratio(&self) -> Option<f32> {
        if self.memory.limit_bytes == 0 {
            return None;
        }
        let used = self.memory.database_bytes.unwrap_or(0) as f32;
        Some(used / self.memory.limit_bytes as f32)
    }
}

impl AnalysisInstance {
    /// 采一份快照。
    ///
    /// 一次拿控制连接，跑四条短 SQL + 一次版本查询；会话清单是**纯内存读**。
    /// 任何一条读数失败即整体失败（部分成功会让面板显示不自洽的数字）。
    pub fn snapshot(&self) -> Result<EngineSnapshot, CoreError> {
        let conn = self.control_connection()?;
        let version = read_version(&conn)?;
        let settings = read_settings(&conn)?;
        let tags = read_tags(&conn)?;
        let databases = read_databases(&conn)?;
        let temp_files = read_temp_files(&conn)?;
        drop(conn);

        let memory_bytes = databases
            .iter()
            .find(|database| database.name == "memory")
            .map(|database| database.bytes);
        let memory = MemoryStats {
            limit_bytes: settings.memory_limit_bytes,
            database_bytes: memory_bytes,
            table_count: DuckDBManager::temp_table_stats().total(),
        };

        let mut sessions = self.sessions();
        sessions.sort_by(|left, right| {
            left.created_at_ms
                .cmp(&right.created_at_ms)
                .then_with(|| left.id.cmp(&right.id))
        });

        Ok(EngineSnapshot {
            taken_at_ms: now_ms(),
            version,
            memory,
            settings,
            tags,
            databases,
            temp_files,
            sessions,
        })
    }
}

fn read_version(conn: &Connection) -> Result<String, CoreError> {
    conn.query_row("SELECT version()", [], |row| row.get::<_, String>(0))
        .map_err(|error| failure("读引擎版本", error))
}

fn read_settings(conn: &Connection) -> Result<EngineSettingsView, CoreError> {
    // 四个读数一律显式转 `VARCHAR`：DuckDB 2.0.1 的 `current_setting('threads')`
    // 回的是 `BIGINT`（1.5 时是文本），按 `String` 取会报
    // `Invalid column type BigInt at index: 3`——类型由内核版本决定，不能靠猜。
    let raw = conn
        .query_row(
            "SELECT current_setting('memory_limit')::VARCHAR, \
                    current_setting('temp_directory')::VARCHAR, \
                    current_setting('max_temp_directory_size')::VARCHAR, \
                    current_setting('threads')::VARCHAR",
            [],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                ))
            },
        )
        .map_err(|error| failure("读引擎设置", error))?;
    let (memory_limit_text, temp_directory, max_temp_text, threads_text) = raw;

    // 显式设置过就用那份精确字节：DuckDB 回读会把 `2GB` 打印成 `1.8 GiB`（2.0.1 实测），
    // 直接显示会让用户以为设置没生效。
    let recorded = DuckDBManager::recorded_memory_limit_bytes();
    let memory_limit_bytes = if recorded > 0 {
        recorded
    } else {
        parse_human_size(&memory_limit_text).unwrap_or(0)
    };

    Ok(EngineSettingsView {
        memory_limit_bytes,
        memory_limit_text,
        temp_directory,
        max_temp_bytes: parse_size_setting(&max_temp_text),
        max_temp_text,
        threads: threads_text.trim().parse().unwrap_or(0),
    })
}

fn read_tags(conn: &Connection) -> Result<Vec<TagUsage>, CoreError> {
    let mut stmt = conn
        .prepare(
            "SELECT tag, memory_usage_bytes, temporary_storage_bytes \
             FROM duckdb_memory()",
        )
        .map_err(|error| failure("准备内存去向查询", error))?;
    let rows = stmt
        .query_map([], |row| {
            Ok(TagUsage {
                tag: row.get::<_, String>(0)?,
                bytes: row.get::<_, i64>(1)?.max(0) as u64,
                spill_bytes: row.get::<_, i64>(2)?.max(0) as u64,
            })
        })
        .map_err(|error| failure("查内存去向", error))?;
    let mut tags = rows
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| failure("读内存去向", error))?;
    // 排序放引擎侧：界面按「谁占得多」列，稳定且不用每次自己排。
    tags.sort_by(|left, right| {
        right
            .bytes
            .cmp(&left.bytes)
            .then_with(|| left.tag.cmp(&right.tag))
    });
    Ok(tags)
}

fn read_databases(conn: &Connection) -> Result<Vec<DatabaseSize>, CoreError> {
    let mut stmt = conn
        .prepare(
            "SELECT database_name, database_size, block_size, total_blocks, used_blocks, \
                    wal_size, memory_usage \
             FROM pragma_database_size()",
        )
        .map_err(|error| failure("准备库体积查询", error))?;
    let rows = stmt
        .query_map([], |row| {
            let name: String = row.get(0)?;
            let database_size: String = row.get(1)?;
            let block_size: i64 = row.get(2)?;
            let total_blocks: i64 = row.get(3)?;
            let used_blocks: i64 = row.get(4)?;
            let wal_size: String = row.get(5)?;
            let memory_usage: String = row.get(6)?;
            // 口径：`memory` catalog 的块数恒为 0，体积只在 `memory_usage` 里；
            // 磁盘库反过来——`database_size` 是打印文本，块数才是精确值。
            let bytes = if name == "memory" {
                parse_human_size(&memory_usage).unwrap_or(0)
            } else {
                parse_human_size(&database_size)
                    .filter(|bytes| *bytes > 0)
                    .unwrap_or_else(|| used_blocks.max(0) as u64 * block_size.max(0) as u64)
            };
            Ok(DatabaseSize {
                name,
                bytes,
                wal_bytes: parse_human_size(&wal_size).unwrap_or(0),
                used_blocks,
                total_blocks,
            })
        })
        .map_err(|error| failure("查库体积", error))?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|error| failure("读库体积", error))
}

fn read_temp_files(conn: &Connection) -> Result<Vec<TempFile>, CoreError> {
    let mut stmt = conn
        .prepare("SELECT path, size FROM duckdb_temporary_files()")
        .map_err(|error| failure("准备溢写文件查询", error))?;
    let rows = stmt
        .query_map([], |row| {
            Ok(TempFile {
                path: row.get::<_, String>(0)?,
                bytes: row.get::<_, i64>(1)?.max(0) as u64,
            })
        })
        .map_err(|error| failure("查溢写文件", error))?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|error| failure("读溢写文件", error))
}

/// `max_temp_directory_size`：`16 GiB` 能换算；`90% of available disk space` 换算不出（`None`）。
fn parse_size_setting(raw: &str) -> Option<u64> {
    if raw.contains('%') || raw.contains("disk") {
        return None;
    }
    parse_human_size(raw)
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}

fn failure(what: &str, error: impl std::fmt::Display) -> CoreError {
    CoreError::common(CommonError::General(format!("{what}失败：{error}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::duckdb::instance::SessionRole;
    use std::time::Duration;

    /// 「跟随磁盘」是百分比口径，换算不出字节；绝对上限要能算出来。
    #[test]
    fn temp_size_setting_only_parses_absolute_limits() {
        assert_eq!(
            parse_size_setting("16.0 GiB"),
            Some(16 * 1024 * 1024 * 1024),
            "绝对上限要换算成字节"
        );
        assert_eq!(
            parse_size_setting("90% of available disk space"),
            None,
            "百分比口径不是字节，界面要显示「跟随磁盘」而不是编一个数"
        );
    }

    /// 真实实例上采一遍：结构、tag 数、会话清单都要对得上。
    #[test]
    fn snapshot_reads_the_engine_structure_and_sessions() {
        let instance =
            AnalysisInstance::open_tagged("t_health", Duration::from_secs(3)).expect("开实例");
        let session = instance.open_session("doc-a", "编辑器 A").expect("开会话");
        session
            .run_with_timeout("SELECT 1", Duration::from_secs(3))
            .expect("跑一句");

        let snapshot = instance.snapshot().expect("采快照");

        assert_eq!(snapshot.tags.len(), 16, "duckdb_memory() 固定 16 个 tag");
        assert!(
            snapshot.tags.iter().all(|tag| !tag.tag.is_empty()),
            "tag 名不能空：{:?}",
            snapshot.tags
        );
        assert!(
            snapshot
                .tags
                .windows(2)
                .all(|pair| pair[0].bytes >= pair[1].bytes),
            "tag 必须按占用降序排好（界面直接用）：{:?}",
            snapshot.tags
        );
        assert!(
            snapshot
                .databases
                .iter()
                .any(|database| database.name == "memory"),
            "内存 catalog 必须出现在库清单里：{:?}",
            snapshot.databases
        );
        assert!(
            snapshot.settings.memory_limit_bytes > 0,
            "上限必须能读出来：{:?}",
            snapshot.settings
        );
        assert!(
            snapshot.settings.threads > 0,
            "线程数读不到说明 current_setting('threads') 变了：{:?}",
            snapshot.settings
        );
        assert!(
            snapshot
                .sessions
                .iter()
                .any(|info| info.owner == "doc-a" && info.role == SessionRole::User),
            "会话清单要带角色：{:?}",
            snapshot.sessions
        );
        assert!(!snapshot.version.is_empty(), "版本自报不能为空");
        assert!(snapshot.taken_at_ms > 0);
        assert_eq!(snapshot.running_sessions(), 0, "刚跑完的语句必须已经清位");
        assert!(
            snapshot.memory_ratio().is_some(),
            "上限非零时必须算得出占用率"
        );
    }

    /// 上限为 0（读数失败 / 未初始化）时占用率是 `None`，别算成 Infinity 让界面画出怪条。
    #[test]
    fn memory_ratio_is_none_without_a_limit() {
        let snapshot = EngineSnapshot {
            taken_at_ms: 1,
            version: "v2.0.1".to_string(),
            memory: MemoryStats::default(),
            settings: EngineSettingsView::default(),
            tags: Vec::new(),
            databases: Vec::new(),
            temp_files: Vec::new(),
            sessions: Vec::new(),
        };
        assert_eq!(snapshot.memory_ratio(), None);
        assert_eq!(snapshot.spill_bytes(), 0);
        assert_eq!(snapshot.temp_file_bytes(), 0);
    }
}
