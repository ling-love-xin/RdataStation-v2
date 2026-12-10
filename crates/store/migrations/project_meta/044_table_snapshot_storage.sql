-- 044: 表快照的存储形态（table | parquet）
--
-- 背景（engine-project-root-and-parquet-assets.md §3）：表型资产改 Parquet + CAS，
-- 一个版本 = 一份不可变 parquet。存量快照仍是项目库里的物理表 `rds_archive.arc_*`，
-- 两种形态必须能并存，所以快照行要显式声明存储形态——读取面不能靠“表名像不像”
-- 去猜，猜错的代价是拿空表凑数或对着 blob 执行 DDL。
--
-- 形态语义：
--   storage = 'table'   → physical_schema / physical_table 是项目 DuckDB 里的物理表；
--   storage = 'parquet' → physical_schema 固定 'cas'，physical_table 存 blob 的 sha256；
--                         实际绝对路径由 CAS 根在打开时解析，不落进库、不进视图。
--
-- 为什么复用 physical_* 两列、不把它们改成可空：SQLite 不支持就地放宽 NOT NULL，
-- 重建表会把 135 处 `physical_schema/physical_table` 消费点的迁移风险和这次改动
-- 绑在一起。这里让两列退化为“定位键”，权威判据是本列取值，读取面按 storage 分派。

ALTER TABLE table_snapshots ADD COLUMN storage TEXT NOT NULL DEFAULT 'table';