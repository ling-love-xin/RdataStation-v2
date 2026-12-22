-- 迁移版本：057
-- 数据库类型：SQLite（项目库 {项目}/.RSmeta/project.db）
-- 作用：表源登记（`analysis_table_sources`）——「表」段的记录驱动名单
-- 日期：2026-12-23
--
-- 口径（2026-12-23 定稿，见 docs/architecture/layout/data-objects-panel-columns-and-table-sources-plan.md）：
--   * 这张表只存**配方**（表名 / 注释 / 类型 / 原句 SQL / 依赖清单），不存数据、不存列清单；
--     数据在分析实例的 `memory.rds_tmp`，列从 `duckdb_columns()` 现读。
--   * 事务不归它管：建表 / 删表 / 改名全在 DuckDB 侧，SQLite 只管登记。两边不一致时
--     面按「表在不在」判三态（已加载 / 未加载 / 上次失败），并允许用户删掉记录。
--   * `table_name` 唯一：撞名**直接覆盖**（upsert 保 `id`，换配方与注释），不做"收养"。
--   * `requires_json` 是依赖清单（`[{"kind":"catalog","catalog":…,"schema":…,"table":…}]`
--     或 `{"kind":"memory","table":…}`），改名 / 删除前用它反查"影响 N 处"。
--   * `auto_alias = 1` 留给"由系统按规则生成的表名"（当前一律 0：名字必须用户确认）。

CREATE TABLE IF NOT EXISTS analysis_table_sources (
    id            TEXT PRIMARY KEY,
    table_name    TEXT NOT NULL UNIQUE,
    comment       TEXT NOT NULL DEFAULT '',
    kind          TEXT NOT NULL,
    sql_text      TEXT NOT NULL,
    requires_json TEXT NOT NULL DEFAULT '[]',
    auto_alias    INTEGER NOT NULL DEFAULT 0,
    last_error    TEXT,
    created_at    TIMESTAMP DEFAULT CURRENT_TIMESTAMP,
    updated_at    TIMESTAMP DEFAULT CURRENT_TIMESTAMP
);
