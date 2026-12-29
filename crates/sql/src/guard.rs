//! SQL 写范围判定（归档快照读闸门的唯一分类口）。
//!
//! `analytics.rds_archive` 是冻结的表资产快照：任何会话都只能读，写必须先在项目里
//! 改完再归档。守卫在 `AnalysisSession::run_with_timeout` 入口调用本模块，不靠正则猜。
//!
//! 2026-12-10 起本模块只管归档：全局分析库（`rds_global`）已退役，全局表资产改由
//! CAS 里的 parquet 承载，原来那套「拒写全局库」的分支随库一起删掉。
//!
//! 判定口径（保守）：
//! - 写语句只看**目标**：目标段点到 `rds_archive` 才拒；`AS SELECT` 里读归档不算写
//!   （`CREATE TABLE analytics.c AS SELECT * FROM rds_archive.t` 放行）；
//! - `CREATE TEMP` 只落 temp schema，不算写归档；
//! - `USE rds_archive` / 含归档 schema 的 `SET search_path` / `ATTACH … AS rds_archive`：
//!   直接拒；
//! - 分类不了的 `Command`（`CALL` / `ATTACH` / `COPY` 到库文件 / `VACUUM` / `EXPORT` …）：
//!   交给调用方按角色拒，宁可在真实语句上收集误伤再放宽。

use sqlglot_rust::ast::{Statement, TableRef};
use sqlglot_rust::parse;

use super::engine::SqlDialect;
use super::refs::to_inner_dialect;

/// 归档快照 schema：表资产只读，任何 DDL/DML 都不允许从分析会话进入。
const ARCHIVE_SCHEMA: &str = "rds_archive";

/// 一条（或一批）SQL 的写范围报告。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SqlWriteReport {
    /// 目标表落在归档 schema `rds_archive`（或对它的 schema 做 DDL）。
    pub writes_archive: bool,
    /// 出现 `USE rds_archive` / 含归档 schema 的 `SET search_path`。
    pub touches_archive_schema: bool,
    /// 无法安全分类的语句（原因为中文，直接进用户错误）。
    pub unclassifiable: Option<String>,
}

impl SqlWriteReport {
    /// 任何角色都必须拒绝写归档快照：`rds_archive` 是冻结资产，只能读。
    pub fn denied_for_archive_writer(&self) -> bool {
        self.writes_archive || self.touches_archive_schema
    }
}

/// 判定 `sql` 会写到哪些受限位置。
///
/// 解析失败 / 空 SQL 不会 panic：解析不了就落进 `unclassifiable`，由调用方按角色决定。
pub fn write_report(sql: &str, dialect: SqlDialect) -> SqlWriteReport {
    let mut report = SqlWriteReport::default();
    for statement in crate::split_statements(sql) {
        let text = statement.text(sql);
        if text.trim().is_empty() {
            continue;
        }
        classify_statement(text, dialect, &mut report);
        if report.denied_for_archive_writer() {
            // 多语句里只要有一条越界就整批拒；不再继续解析后面的。
            break;
        }
    }
    report
}

fn classify_statement(text: &str, dialect: SqlDialect, report: &mut SqlWriteReport) {
    let parsed = parse(text, to_inner_dialect(dialect));
    let Ok(statement) = parsed else {
        classify_command(text, report);
        return;
    };
    match statement {
        Statement::Select(_) | Statement::SetOperation(_) | Statement::Explain(_) => {}
        Statement::Transaction(_) => {}
        Statement::Use(use_stmt) => classify_use(&trim_identifier(&use_stmt.name), report),
        Statement::Insert(stmt) => mark_write(report, &stmt.table),
        Statement::Update(stmt) => mark_write(report, &stmt.table),
        Statement::Delete(stmt) => mark_write(report, &stmt.table),
        Statement::Merge(stmt) => mark_write(report, &stmt.target),
        Statement::CreateTable(stmt) => mark_write(report, &stmt.table),
        Statement::DropTable(stmt) => mark_write(report, &stmt.table),
        Statement::AlterTable(stmt) => mark_write(report, &stmt.table),
        Statement::CreateView(stmt) => mark_write(report, &stmt.name),
        Statement::DropView(stmt) => mark_write(report, &stmt.name),
        Statement::Truncate(stmt) => mark_write(report, &stmt.table),
        Statement::Expression(_) => {}
        Statement::Command(command) => classify_command_parts(&command.kind, &command.body, report),
    }
}

fn mark_write(report: &mut SqlWriteReport, table: &TableRef) {
    // TEMP 表落 temp schema，写不到归档；但显式写 `rds_archive.xxx` 仍然拒。
    if explicit_archive(table) {
        report.writes_archive = true;
    }
}

fn explicit_archive(table: &TableRef) -> bool {
    [table.catalog.as_deref(), table.schema.as_deref()]
        .into_iter()
        .flatten()
        .any(|name| trim_identifier(name).eq_ignore_ascii_case(ARCHIVE_SCHEMA))
}

fn classify_use(name: &str, report: &mut SqlWriteReport) {
    if name.eq_ignore_ascii_case(ARCHIVE_SCHEMA) {
        report.touches_archive_schema = true;
    }
}

fn classify_command(text: &str, report: &mut SqlWriteReport) {
    let trimmed = text.trim_start();
    let kind = trimmed
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .trim_end_matches(';');
    let body = trimmed[kind.len()..].trim_start();
    classify_command_parts(kind, body, report);
}

fn classify_command_parts(kind: &str, body: &str, report: &mut SqlWriteReport) {
    let kind = kind.trim().to_ascii_uppercase();
    let body_lower = body.to_ascii_lowercase();
    match kind.as_str() {
        "SELECT" | "WITH" | "VALUES" | "TABLE" | "SHOW" | "DESCRIBE" | "DESC" | "EXPLAIN" => {}
        "USE" => classify_use(&trim_identifier(body.trim().trim_end_matches(';')), report),
        "BEGIN" | "COMMIT" | "ROLLBACK" | "START" | "SAVEPOINT" | "RELEASE" => {}
        "SET" => {
            if body_lower.contains(ARCHIVE_SCHEMA) {
                report.touches_archive_schema = true;
            }
        }
        "ATTACH" | "DETACH" => {
            if body_lower.contains(ARCHIVE_SCHEMA) {
                report.touches_archive_schema = true;
            } else {
                // 挂载是引擎的动作（`MountRegistry`），用户 SQL 不该自己 ATTACH：
                // 认不出目标就交调用方按角色拒，别放一条任意挂载进来。
                report.unclassifiable =
                    Some("分析会话里不允许自己 ATTACH / DETACH：挂源请走数据对象面板".to_string());
            }
        }
        "COPY" => classify_copy(&body_lower, report),
        // `CREATE SCHEMA` / `CREATE MACRO` / `CREATE INDEX` 这类 sqlglot 解析不出的 DDL：
        // 目标是**当前 catalog 里的容器内对象**；对象词认不出（如 `DATABASE`）或目标段
        // 点到归档 schema 时仍拒。
        "CREATE" | "DROP" | "ALTER" => {
            // 只看目标段：`CREATE TABLE c AS SELECT * FROM rds_archive.t` 是「读归档、写自己」，
            // 这类已经被 `Statement::CreateTable` 分支判过；能走到这里的是解析失败的写法，
            // 仍按目标段判，避免把 `AS SELECT` 后面的只读引用算成写。
            let head = body_lower.split(" as ").next().unwrap_or(&body_lower);
            if head.contains(ARCHIVE_SCHEMA) {
                report.writes_archive = true;
                return;
            }
            if catalog_local_object(head).is_none() {
                report.unclassifiable = Some(format!(
                    "语句「{kind}」不在可安全分类的白名单里（写入闸门默认拒绝）"
                ));
            }
        }
        // 明确会改文件 / 会话之外状态，或分类不了：非系统会话一律拒。
        "CALL" | "EXPORT" | "IMPORT" | "LOAD" | "INSTALL" | "VACUUM" | "CHECKPOINT" | "ANALYZE"
        | "PRAGMA" | "GRANT" | "REVOKE" | "COMMENT" | "TRUNCATE" | "INSERT" | "UPDATE"
        | "DELETE" | "MERGE" => {
            if body_lower.contains(ARCHIVE_SCHEMA) {
                report.writes_archive = true;
            }
            report.unclassifiable = Some(format!(
                "语句「{kind}」不在可安全分类的白名单里（写入闸门默认拒绝）"
            ));
        }
        _ => {
            report.unclassifiable = Some(format!("语句「{kind}」无法分类（写入闸门默认拒绝）"));
        }
    }
}

/// `CREATE` / `DROP` / `ALTER` 后面的对象类型是不是**只存在于当前 catalog**
///
/// 跳过 `OR REPLACE` / `IF NOT EXISTS` / `TEMP` 这些修饰词，取第一个对象词。
/// 认不出、或对象本身是 catalog 级（`DATABASE`）时返回 `None`，调用方据此继续拒。
fn catalog_local_object(head_lower: &str) -> Option<String> {
    const KINDS: [&str; 9] = [
        "schema", "sequence", "index", "macro", "type", "function", "view", "table", "secret",
    ];
    for word in head_lower.split_whitespace() {
        let word = word.trim_matches(|c: char| c == '"' || c == '`' || c == ';' || c == ',');
        match word {
            "or" | "replace" | "if" | "not" | "exists" | "unique" | "temp" | "temporary" => {
                continue;
            }
            other if KINDS.contains(&other) => return Some(other.to_string()),
            _ => return None,
        }
    }
    None
}

fn classify_copy(body_lower: &str, report: &mut SqlWriteReport) {
    // COPY ... TO：读表 / 查询，写外部文件；只拦「往库文件里写」。
    // COPY ... FROM：目标表写在 FROM 之前，目标含归档就拒。
    if let Some(index) = body_lower.find(" from ") {
        let target = body_lower[..index].trim();
        if target.contains(ARCHIVE_SCHEMA) {
            report.writes_archive = true;
        }
    } else if body_lower.contains(".duckdb") {
        report.unclassifiable =
            Some("COPY 目标是数据库文件（可能覆盖库文件），写入闸门拒绝".to_string());
    }
}

fn trim_identifier(value: &str) -> String {
    value
        .trim()
        .trim_matches('"')
        .trim_matches('`')
        .trim_matches('\'')
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(sql: &str) -> SqlWriteReport {
        write_report(sql, SqlDialect::Duckdb)
    }

    #[test]
    fn archive_schema_is_read_only() {
        for sql in [
            "INSERT INTO rds_archive.arc_x VALUES (1)",
            "UPDATE rds_archive.arc_x SET x = 1",
            "DELETE FROM rds_archive.arc_x",
            "CREATE TABLE rds_archive.arc_new AS SELECT 1",
            "DROP TABLE rds_archive.arc_x",
            "ALTER TABLE rds_archive.arc_x ADD COLUMN y INT",
            "TRUNCATE rds_archive.arc_x",
            "COPY rds_archive.arc_x FROM '/tmp/x.csv'",
            "CREATE SCHEMA rds_archive",
            "DROP SCHEMA rds_archive",
        ] {
            let r = report(sql);
            assert!(r.writes_archive, "{sql}");
            assert!(r.denied_for_archive_writer(), "{sql}");
        }
    }

    #[test]
    fn archive_reads_and_project_writes_are_allowed() {
        for sql in [
            "SELECT * FROM rds_archive.arc_x",
            "CREATE TABLE analytics.copy AS SELECT * FROM rds_archive.arc_x",
            "INSERT INTO analytics.copy SELECT * FROM rds_archive.arc_x",
            "DESCRIBE rds_archive.arc_x",
            "CREATE TEMP TABLE t AS SELECT * FROM rds_archive.arc_x",
        ] {
            let r = report(sql);
            assert!(!r.denied_for_archive_writer(), "{sql}");
        }
    }

    #[test]
    fn archive_schema_switches_and_search_path_are_denied() {
        assert!(report("USE rds_archive").denied_for_archive_writer());
        assert!(report("SET search_path = 'main,rds_archive'").denied_for_archive_writer());
        assert!(report("ATTACH 'x.duckdb' AS rds_archive").denied_for_archive_writer());
    }

    #[test]
    fn container_local_ddl_is_allowed() {
        // 分析引擎里建 schema / 宏 / 索引 / 序列：目标是当前 catalog，碰不到归档。
        // 这些写法 sqlglot 解析不出（Statement 里没有对应变体），此前会被整条拒掉。
        for sql in [
            "CREATE SCHEMA s1",
            "CREATE SCHEMA IF NOT EXISTS s1",
            "DROP SCHEMA s1",
            "DROP SCHEMA IF EXISTS s1 CASCADE",
            "CREATE MACRO add_one(a) AS a + 1",
            "CREATE OR REPLACE MACRO add_one(a) AS a + 1",
            "CREATE INDEX idx_t ON t (a)",
            "DROP INDEX idx_t",
            "CREATE SEQUENCE seq1 START 1",
            "ALTER SEQUENCE seq1 RESTART",
            "CREATE SECRET s1 (TYPE s3, KEY_ID 'x', SECRET 'y')",
        ] {
            let r = report(sql);
            assert!(r.unclassifiable.is_none(), "{sql} → {:?}", r.unclassifiable);
            assert!(!r.writes_archive, "{sql}");
            assert!(!r.denied_for_archive_writer(), "{sql}");
        }
    }

    #[test]
    fn unknown_object_kinds_are_still_denied() {
        // 对象词认不出就不猜：`DATABASE` 是 catalog 级，不能当容器内对象放行。
        for sql in ["CREATE DATABASE x", "ALTER DATABASE x SET x = 1"] {
            assert!(report(sql).unclassifiable.is_some(), "{sql} 该继续拒");
        }
    }

    #[test]
    fn unclassifiable_commands_are_denied() {
        assert!(report("CALL some_procedure()").unclassifiable.is_some());
        assert!(report("VACUUM").unclassifiable.is_some());
        assert!(
            report("EXPORT DATABASE '/tmp/out'")
                .unclassifiable
                .is_some()
        );
        assert!(
            report("ATTACH 'x.duckdb' AS other")
                .unclassifiable
                .is_some()
        );
        assert!(
            report("COPY t TO '/tmp/analytics.duckdb'")
                .unclassifiable
                .is_some()
        );
        // 刀 6：`LOAD` / `INSTALL` 必须留在「分类不了」这一档——引擎的能力入口只有
        // 项目 `engine_extensions.policy`（实例打开时显式 LOAD），用户 SQL 里出现
        // 这两个词就是绕 policy，一律拒。
        assert!(report("LOAD postgres").unclassifiable.is_some());
        assert!(report("INSTALL postgres").unclassifiable.is_some());
        assert!(
            report("INSTALL oracle_scanner FROM community")
                .unclassifiable
                .is_some()
        );
    }

    #[test]
    fn copy_out_to_files_is_allowed() {
        let r = report("COPY memory.tmp_i_1 TO '/tmp/x.parquet' (FORMAT PARQUET)");
        assert!(r.unclassifiable.is_none());
        assert!(!r.denied_for_archive_writer());
    }
}
