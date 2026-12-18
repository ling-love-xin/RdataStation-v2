-- 迁移版本：045
-- 数据库类型：SQLite（项目库 .RSmeta/project.db）
-- 作用：文件源登记（数据对象面板「加源」→ 文件源）
-- 更新时间：2026-12-19
--
-- 口径见 docs/architecture/layout/add-source-spec.md：
-- - 一个文件源 = 项目分析库里**一个 schema** `src_<slug>`；建/删都以 schema 为单位。
-- - 本表只存"这个源是怎么来的"：显示名、schema、选中的根路径、扫描/编排选项。
-- - **不存表清单**：产物以 `information_schema` 为唯一真相源（schema 在就是有，schema 没了就是没了）。
-- - 数据库源仍走 `analysis_sources`（kind='conn'），不在这里重复登记。

CREATE TABLE IF NOT EXISTS analysis_file_sources (
    id            TEXT PRIMARY KEY,
    display_name  TEXT NOT NULL,
    schema_name   TEXT NOT NULL,
    roots_json    TEXT NOT NULL,
    options_json  TEXT NOT NULL DEFAULT '{}',
    table_count   INTEGER NOT NULL DEFAULT 0,
    created_at    TIMESTAMP DEFAULT CURRENT_TIMESTAMP,
    updated_at    TIMESTAMP DEFAULT CURRENT_TIMESTAMP
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_analysis_file_sources_schema
    ON analysis_file_sources(schema_name);
CREATE UNIQUE INDEX IF NOT EXISTS idx_analysis_file_sources_name
    ON analysis_file_sources(display_name);
