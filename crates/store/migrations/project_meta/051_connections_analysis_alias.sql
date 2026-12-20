-- 迁移版本：051
-- 数据库类型：SQLite（项目库 .RSmeta/project.db）
-- 作用：把「这条连接已写入分析源」从登记表搬到连接信息表
-- 更新时间：2026-12-20
--
-- 口径（用户 2026-12-20 拍板）：
-- - 「加速档」不是登记表概念，**只是连接信息表上的一枚标识**：这条连接写没写进分析源。
-- - 一列兼两用：`analysis_alias` 非空 = 已写入分析源，值 = 它在分析源里的 catalog 别名。
--   渠道门控与编辑器组装都只需要「有没有 + 叫啥」，不必再回头 join 登记表。
-- - 登记表 `analysis_attach_sources` 一行仍然是 ATTACH 原文的唯一真相（别名唯一索引在那边），
--   本列是**连接侧的视图**：改别名时两侧必须一起改（`analysis_sources::publish_project` 之后
--   由登记写入点同步），掉队只会让面板指向旧名，不会造出第二条 ATTACH。
--
-- 回填：旧登记表里 kind='conn' 的行全部代表「已写入分析源」（含 accel / federation / attach_file）。
-- 同一连接有多行时优先取 `mount_kind='accel'` 那行（加速档就是它的本义），其次按 alias 排序取第一条。
--
-- 注意：本版**不删**旧表 `analysis_sources`。删除（含 `ALIASES_BY_CONN` 快照改读本列）
-- 是下一步的独立改动，避免一条迁移同时改存储与读者。

ALTER TABLE connections ADD COLUMN analysis_alias TEXT;

UPDATE connections
SET analysis_alias = (
    SELECT s.alias
    FROM analysis_sources s
    WHERE s.connection_id = connections.id
      AND COALESCE(s.alias, '') <> ''
    ORDER BY CASE WHEN COALESCE(s.mount_kind, '') = 'accel' THEN 0 ELSE 1 END,
             s.alias
    LIMIT 1
)
WHERE EXISTS (
    SELECT 1
    FROM analysis_sources s
    WHERE s.connection_id = connections.id
      AND COALESCE(s.alias, '') <> ''
);

CREATE INDEX IF NOT EXISTS idx_connections_analysis_alias
    ON connections(analysis_alias);

-- 不变式（用户 2026-12-20）：「连接表有值 ⇒ 登记表必须有这一行」。
-- 047 刻意跳过了 accel 行（当时它不算 ATTACH 源），但它恰恰就是"已写入分析源"的本义；
-- 这里把它们补进登记表：别名沿用旧别名，显示名取连接名，类型按驱动对齐五类，AS 前留空
-- （只记基本信息，不搬 SSH / 网络配置；能不能挂由挂载当场验，不做预判）。
INSERT INTO analysis_attach_sources (
    id, alias, display_name, data_type, conn_kind,
    attach_before, attach_after, cred_id, enabled, created_at, updated_at
)
SELECT
    s.id,
    s.alias,
    COALESCE(c.name, s.name, s.alias),
    CASE
        WHEN lower(COALESCE(c.driver, '')) LIKE 'mysql%' THEN 'mysql'
        WHEN lower(COALESCE(c.driver, '')) LIKE 'postgres%'
          OR lower(COALESCE(c.driver, '')) LIKE 'pg%' THEN 'postgres'
        WHEN lower(COALESCE(c.driver, '')) LIKE 'oracle%'
          OR lower(COALESCE(c.driver, '')) LIKE 'ora%' THEN 'oracle'
        WHEN lower(COALESCE(c.driver, '')) LIKE 'duckdb%' THEN 'duckdb'
        WHEN lower(COALESCE(c.driver, '')) LIKE 'sqlite%' THEN 'sqlite'
    END,
    'conn',
    -- 与「加数据源」同一套规则：AS 前就是这条源的连接串，host/port/user/库名都要在，
    -- 否则拼不出 ATTACH；口令不在串里（只进 keys_enc，由 SECRET 供）。
    CASE
        WHEN lower(COALESCE(c.driver, '')) LIKE 'postgres%'
          OR lower(COALESCE(c.driver, '')) LIKE 'pg%' THEN
            'host=' || COALESCE(c.host, '')
            || ' port=' || COALESCE(CAST(c.port AS TEXT), '')
            || ' user=' || COALESCE(c.username, '')
            || ' dbname=' || COALESCE(c.database, '')
        WHEN lower(COALESCE(c.driver, '')) LIKE 'mysql%' THEN
            'host=' || COALESCE(c.host, '')
            || ' port=' || COALESCE(CAST(c.port AS TEXT), '')
            || ' user=' || COALESCE(c.username, '')
            || ' database=' || COALESCE(c.database, '')
        WHEN lower(COALESCE(c.driver, '')) LIKE 'oracle%'
          OR lower(COALESCE(c.driver, '')) LIKE 'ora%' THEN
            'host=' || COALESCE(c.host, '')
            || ' port=' || COALESCE(CAST(c.port AS TEXT), '')
            || ' user=' || COALESCE(c.username, '')
            || ' service_name=' || COALESCE(c.database, '')
        ELSE COALESCE(c.database, '')
    END,
    '{}',
    NULL,
    1,
    s.created_at,
    s.updated_at
FROM analysis_sources s
JOIN connections c ON c.id = s.connection_id
WHERE COALESCE(s.mount_kind, '') = 'accel'
  AND COALESCE(s.alias, '') <> ''
  AND NOT EXISTS (
      SELECT 1 FROM analysis_attach_sources a WHERE a.alias = s.alias
  )
  AND (
        lower(COALESCE(c.driver, '')) LIKE 'mysql%'
     OR lower(COALESCE(c.driver, '')) LIKE 'postgres%'
     OR lower(COALESCE(c.driver, '')) LIKE 'pg%'
     OR lower(COALESCE(c.driver, '')) LIKE 'oracle%'
     OR lower(COALESCE(c.driver, '')) LIKE 'ora%'
     OR lower(COALESCE(c.driver, '')) LIKE 'duckdb%'
     OR lower(COALESCE(c.driver, '')) LIKE 'sqlite%'
  );

