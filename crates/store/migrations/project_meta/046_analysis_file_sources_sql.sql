-- 迁移版本：046
-- 数据库类型：SQLite（项目库 .RSmeta/project.db）
-- 作用：文件源登记补 `sql_text`（源定义的「怎么建」原文，含手改）
-- 更新时间：2026-12-19
--
-- 口径见 docs/architecture/layout/add-source-spec.md（v4）：
-- - 源定义**恒持久**：文件源一行 = 显示名 / schema / 根路径 / 选项 / **sql_text**；
-- - 对象本体不落库（建在 `memory`，退出即失），`sql_text` 是重开项目后「挂载」要执行的那段；
-- - 内置源（`project` / `global`）与用户源同一张表，差别只有 schema 是保留字、不可移除。

ALTER TABLE analysis_file_sources ADD COLUMN sql_text TEXT NOT NULL DEFAULT '';
