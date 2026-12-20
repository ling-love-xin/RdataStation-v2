-- 迁移版本：053
-- 数据库类型：SQLite（项目库 .RSmeta/project.db）
-- 作用：登记行自持「来源连接 id」（`analysis_attach_sources.conn_id`）
-- 更新时间：2026-12-21
--
-- 为什么加这一列（用户 2026-12-21 指出「只处理了项目级连接，没有处理全局连接」）：
--
-- - `connections.analysis_alias`（051）只存在于**项目库**。全局连接（`G_`，记录在
--   `global.db` 的 `global_connections`）没有这一列可写，于是「哪一行是这条连接」在项目里
--   没有落点：加源向导选一条全局连接能挂上，却登记不成；进项目对账也扫不到它。
-- - 靠别名 JOIN 猜（`c.analysis_alias = a.alias`）本身也不牢：手写连接串的行只要别名撞上
--   某条连接，就会被误认成「有连接指向」。
--
-- 一列只记**来源**，不记挂载态、不记凭据：
-- - `conn_id` 非空 = 这行来自某条连接（项目级 `P_*` / 全局 `G_*` 一视同仁）；
-- - `conn_id` 为空 = 手写行（连接串直接写在 `attach_before` 里，没有连接记录），合法。
--
-- 「加速档」的含义不变：项目级连接仍是 `connections.analysis_alias` 非空；全局连接的
-- 「已写入本项目的分析源」事实就是**这一行**（跨项目不该共用一个别名，所以不往 global.db 写）。
--
-- 回填：051 标记过的连接，把它那一行的 `conn_id` 补上（别名唯一的匹配来源）。

ALTER TABLE analysis_attach_sources ADD COLUMN conn_id TEXT;

CREATE INDEX IF NOT EXISTS idx_analysis_attach_sources_conn
    ON analysis_attach_sources(conn_id);

UPDATE analysis_attach_sources
   SET conn_id = (
       SELECT c.id
       FROM connections c
       WHERE c.analysis_alias = analysis_attach_sources.alias
   )
 WHERE conn_id IS NULL
   AND conn_kind = 'conn'
   AND EXISTS (
       SELECT 1
       FROM connections c
       WHERE c.analysis_alias = analysis_attach_sources.alias
   );
