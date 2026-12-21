-- 迁移版本：054
-- 数据库类型：SQLite
-- 作用：洞察快照记录**采样身份**（D7）
-- 更新时间：2026-12-22
--
-- 为什么进元数据表而不是正文表：正文（analytics.duckdb）存的是画像结果本身，
-- 采样身份是「这份结果是哪来的」的元信息，与版本链、来源、耗时同属一类，
-- 列表渲染时也只需要元数据那一次查询。
--
-- 各列含义：
--   source_rows      进引擎前源数据的行数（源库扫描累计 / 引擎内计数）
--   sampled_rows     实际落进洞察表的行数
--   sample_bytes     本次取数传输字节（源库路径为实取字节；文件路径拿不到就是 NULL）
--   sample_mode      取数口径（全量 / 前 N 行 / 百分比 / 自动），存人话，便于列表直读
--   sample_seed      reservoir 种子（没配就是 NULL）
--   sample_truncated 1 = 这次取数被预算 / 硬上限截断过（样本不代表全量）

ALTER TABLE insight_snapshots ADD COLUMN source_rows INTEGER;
ALTER TABLE insight_snapshots ADD COLUMN sampled_rows INTEGER;
ALTER TABLE insight_snapshots ADD COLUMN sample_bytes INTEGER;
ALTER TABLE insight_snapshots ADD COLUMN sample_mode TEXT;
ALTER TABLE insight_snapshots ADD COLUMN sample_seed INTEGER;
ALTER TABLE insight_snapshots ADD COLUMN sample_truncated INTEGER;
