-- 迁移版本：004
-- 数据库类型：DuckDB
-- 作用：把框架自有表收敛到 rds_internal schema，与用户持久表（main）隔离
-- 更新时间：2026-12-26
--
-- 锁定的 DuckDB 版本不支持 ALTER TABLE ... SET SCHEMA，因此采用
-- “按 001/002 的结构在内部 schema 重建 → 复制数据 → 删除 main 旧表 → 重建索引”。
-- 迁移账本 schema_version 由 DuckDB 迁移执行器在判断版本前用同样方式搬迁。

CREATE SCHEMA IF NOT EXISTS rds_internal;

-- ======================== 查询结果缓存表 ===================================

CREATE TABLE rds_internal.query_results (
    id                TEXT PRIMARY KEY,
    query_id          TEXT,
    sql_hash          TEXT,
    connection_id     TEXT,
    result_json       TEXT,
    row_count         INTEGER,
    execution_time_ms INTEGER,
    created_at        TIMESTAMP DEFAULT CURRENT_TIMESTAMP
);

INSERT INTO rds_internal.query_results (
    id, query_id, sql_hash, connection_id, result_json,
    row_count, execution_time_ms, created_at
)
SELECT
    id, query_id, sql_hash, connection_id, result_json,
    row_count, execution_time_ms, created_at
FROM main.query_results;

DROP TABLE main.query_results;

CREATE INDEX idx_query_results_connection ON rds_internal.query_results(connection_id);
CREATE INDEX idx_query_results_created ON rds_internal.query_results(created_at DESC);
CREATE INDEX idx_query_results_hash ON rds_internal.query_results(sql_hash);

-- ======================== 旧版分析记录表 ===================================

CREATE TABLE rds_internal.analytics (
    id                TEXT PRIMARY KEY,
    analysis_type     TEXT,
    source_connection TEXT,
    source_table      TEXT,
    analysis_json     TEXT,
    created_at        TIMESTAMP DEFAULT CURRENT_TIMESTAMP
);

INSERT INTO rds_internal.analytics (
    id, analysis_type, source_connection, source_table, analysis_json, created_at
)
SELECT
    id, analysis_type, source_connection, source_table, analysis_json, created_at
FROM main.analytics;

DROP TABLE main.analytics;

CREATE INDEX idx_analytics_type ON rds_internal.analytics(analysis_type);

-- ======================== 洞察正文表 =======================================

CREATE TABLE rds_internal.insight_column_snapshots (
    snapshot_id         TEXT PRIMARY KEY,
    column_name         TEXT NOT NULL,
    data_type           TEXT,
    stats_json          TEXT NOT NULL,
    version_id          TEXT NOT NULL,
    parent_version_id   TEXT,
    checksum            TEXT NOT NULL,
    created_at          TIMESTAMP DEFAULT CURRENT_TIMESTAMP
);

INSERT INTO rds_internal.insight_column_snapshots (
    snapshot_id, column_name, data_type, stats_json, version_id,
    parent_version_id, checksum, created_at
)
SELECT
    snapshot_id, column_name, data_type, stats_json, version_id,
    parent_version_id, checksum, created_at
FROM main.insight_column_snapshots;

DROP TABLE main.insight_column_snapshots;

CREATE INDEX idx_ics_column ON rds_internal.insight_column_snapshots(column_name);
CREATE INDEX idx_ics_version ON rds_internal.insight_column_snapshots(version_id);
CREATE INDEX idx_ics_created ON rds_internal.insight_column_snapshots(created_at DESC);

CREATE TABLE rds_internal.insight_table_reports (
    report_id           TEXT PRIMARY KEY,
    table_name          TEXT NOT NULL,
    report_json         TEXT NOT NULL,
    version_id          TEXT NOT NULL,
    parent_version_id   TEXT,
    checksum            TEXT NOT NULL,
    created_at          TIMESTAMP DEFAULT CURRENT_TIMESTAMP
);

INSERT INTO rds_internal.insight_table_reports (
    report_id, table_name, report_json, version_id,
    parent_version_id, checksum, created_at
)
SELECT
    report_id, table_name, report_json, version_id,
    parent_version_id, checksum, created_at
FROM main.insight_table_reports;

DROP TABLE main.insight_table_reports;

CREATE INDEX idx_itr_table ON rds_internal.insight_table_reports(table_name);
CREATE INDEX idx_itr_created ON rds_internal.insight_table_reports(created_at DESC);

CREATE TABLE rds_internal.insight_schema_reports (
    report_id           TEXT PRIMARY KEY,
    schema_name         TEXT NOT NULL,
    report_json         TEXT NOT NULL,
    version_id          TEXT NOT NULL,
    parent_version_id   TEXT,
    checksum            TEXT NOT NULL,
    created_at          TIMESTAMP DEFAULT CURRENT_TIMESTAMP
);

INSERT INTO rds_internal.insight_schema_reports (
    report_id, schema_name, report_json, version_id,
    parent_version_id, checksum, created_at
)
SELECT
    report_id, schema_name, report_json, version_id,
    parent_version_id, checksum, created_at
FROM main.insight_schema_reports;

DROP TABLE main.insight_schema_reports;

CREATE INDEX idx_isr_schema ON rds_internal.insight_schema_reports(schema_name);
CREATE INDEX idx_isr_created ON rds_internal.insight_schema_reports(created_at DESC);
