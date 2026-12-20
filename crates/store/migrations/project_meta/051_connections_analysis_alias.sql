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
