-- 迁移版本：052
-- 数据库类型：SQLite（项目库 .RSmeta/project.db）
-- 作用：物理退役旧登记表 analysis_sources（S8b 收尾）
-- 更新时间：2026-12-20
--
-- 数据早在 047 / 051 分两步搬完：
-- - 能 ATTACH 的行（conn / dbfile）→ `analysis_attach_sources`（047 回填 + 051 补 accel 行）；
-- - 「已写入分析源」这枚标识 → `connections.analysis_alias`（051）；
-- - 凭据明文列 → `analysis_credentials`（写入点 2026-12-20 已切过去）。
--
-- 唯一还没搬走的是 `secret_enc`（历史由 Rust `ensure_tables` 补建的列，老库才有）：
-- 它是密文，SQL 解不开，要由 `legacy_import` 解密后拆成 `analysis_credentials.keys_enc`；
-- 而迁移在进项目时先跑、导入在后面跑。所以这里**不直接 DROP，而是改名**：
-- 旧表退成 `analysis_legacy_sources`，导入搬完自己删（见 `legacy_import::retire`）。
-- 这样既没丢口令，也不再有任何代码从 `analysis_sources` 读/写。

DROP INDEX IF EXISTS idx_analysis_sources_alias;
DROP INDEX IF EXISTS idx_analysis_sources_alias_accel;
DROP INDEX IF EXISTS idx_analysis_sources_kind;

ALTER TABLE analysis_sources RENAME TO analysis_legacy_sources;
