-- 迁移版本：047
-- 数据库类型：SQLite（项目库 .RSmeta/project.db）
-- 作用：新增「源层登记表」analysis_attach_sources，并从旧 analysis_sources 回填
-- 更新时间：2026-12-20
--
-- 口径见 docs/architecture/layout/add-source-registry.md：
-- - **一行 = 一条 ATTACH 原文**：`attach_before`（AS 前）+ `attach_after`（AS 后括号）。
-- - `TYPE` / `SECRET` 不落库：由 `data_type` 与 `cred_id` 派生，避免两处真相。
-- - 口令不在这张表：`cred_id` 指向 `analysis_credentials`；连接串里只允许 `password=:pwd` 占位。
-- - 旧表 `analysis_sources` 本版**不删不改**：S8 的 050 才收尾删除，让新旧并存可分阶段回退。
--
-- 回填规则（尽力而为，不猜）：
-- - 跳过 `mount_kind='accel'`（加速档不是 ATTACH 源）；
-- - 跳过 driver 无法归类到五类的旧行（留在旧表，由 050 人工确认，绝不硬猜一个类型）；
-- - `dbfile` 行 `attach_before` 取 `path`，后缀像 sqlite 的判 sqlite，其余判 duckdb；
-- - 网络型 `attach_before` 置 ''、`cred_id` 置空：端口/账号/口令要由 S3 的
--   `legacy_import`（Rust，能解密旧密文）生成凭据后回填，SQL 迁移里做不到。

CREATE TABLE IF NOT EXISTS analysis_attach_sources (
    id            TEXT PRIMARY KEY,
    alias         TEXT NOT NULL,
    display_name  TEXT NOT NULL DEFAULT '',
    data_type     TEXT NOT NULL,
    conn_kind     TEXT NOT NULL,
    attach_before TEXT NOT NULL DEFAULT '',
    attach_after  TEXT NOT NULL DEFAULT '{}',
    cred_id       TEXT,
    enabled       INTEGER NOT NULL DEFAULT 1,
    created_at    TIMESTAMP DEFAULT CURRENT_TIMESTAMP,
    updated_at    TIMESTAMP DEFAULT CURRENT_TIMESTAMP
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_analysis_attach_sources_alias
    ON analysis_attach_sources(alias);
CREATE INDEX IF NOT EXISTS idx_analysis_attach_sources_cred
    ON analysis_attach_sources(cred_id);
CREATE INDEX IF NOT EXISTS idx_analysis_attach_sources_kind
    ON analysis_attach_sources(conn_kind);

INSERT INTO analysis_attach_sources (
    id, alias, display_name, data_type, conn_kind,
    attach_before, attach_after, cred_id, enabled, created_at, updated_at
)
SELECT
    t.id          AS id,
    t.alias       AS alias,
    t.display_name AS display_name,
    t.data_type   AS data_type,
    t.conn_kind   AS conn_kind,
    t.attach_before AS attach_before,
    '{}'          AS attach_after,
    NULL          AS cred_id,
    1             AS enabled,
    t.created_at  AS created_at,
    t.updated_at  AS updated_at
FROM (
    SELECT
        s.id AS id,
        s.alias AS alias,
        COALESCE(s.name, s.alias) AS display_name,
        CASE
            WHEN s.kind = 'dbfile' THEN
                CASE
                    WHEN lower(COALESCE(s.path, '')) LIKE '%.sqlite%'
                      OR lower(COALESCE(s.path, '')) LIKE '%.sqlite3'
                      OR lower(COALESCE(s.path, '')) LIKE '%.db' THEN 'sqlite'
                    ELSE 'duckdb'
                END
            WHEN lower(COALESCE(c.driver, '')) LIKE 'mysql%' THEN 'mysql'
            WHEN lower(COALESCE(c.driver, '')) LIKE 'postgres%'
              OR lower(COALESCE(c.driver, '')) LIKE 'pg%'   THEN 'postgres'
            WHEN lower(COALESCE(c.driver, '')) LIKE 'oracle%'
              OR lower(COALESCE(c.driver, '')) LIKE 'ora%'  THEN 'oracle'
            WHEN lower(COALESCE(c.driver, '')) LIKE 'sqlite%' THEN 'sqlite'
            WHEN lower(COALESCE(c.driver, '')) LIKE 'duckdb%' THEN 'duckdb'
            ELSE NULL
        END AS data_type,
        CASE WHEN s.kind = 'dbfile' THEN 'dbfile' ELSE 'conn' END AS conn_kind,
        CASE WHEN s.kind = 'dbfile' THEN COALESCE(s.path, '') ELSE '' END AS attach_before,
        s.created_at AS created_at,
        s.updated_at AS updated_at
    FROM analysis_sources s
    LEFT JOIN connections c ON c.id = s.connection_id
    WHERE COALESCE(s.mount_kind, '') <> 'accel'
      AND COALESCE(s.alias, '') <> ''
) t
WHERE t.data_type IS NOT NULL;
