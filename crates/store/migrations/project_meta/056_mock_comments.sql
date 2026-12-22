-- 迁移版本：056
-- 数据库类型：SQLite（项目库 {项目}/.RSmeta/project.db）
-- 作用：Mock 设计态的注释（表注释 / 列注释 / 场景注释）
-- 日期：2026-12-22
--
-- 口径（2026-12-22 定稿）：
--   * 注释是**设计态资产**：只在项目库这里存、在这里观测；只有「落库」这一条出口消费它
--     （写进分析库的 `COMMENT ON TABLE / COLUMN`）。
--   * 场景注释**不落库**：DuckDB 2.0.1 的 `COMMENT ON SCHEMA` 未实现
--     （实测 `Not implemented Error: Adding comments to schemas is not implemented`），
--     场景注释只随项目保存、在面板与项目库里可见。
--   * 导出（CSV / Parquet / Xlsx / SQL）与草稿箱**不带注释**：这些格式没有无损承载点，
--     携带只会污染数据（CSV 无 metadata、Parquet 只能挂表级、Xlsx 只能塞首行）。
--   * 空注释存 NULL（不是空串）：NULL = 没写注释，落库时不发 COMMENT ON 语句。

ALTER TABLE mock_scenes ADD COLUMN comment TEXT;

ALTER TABLE mock_tables ADD COLUMN comment TEXT;

ALTER TABLE mock_table_columns ADD COLUMN comment TEXT;
