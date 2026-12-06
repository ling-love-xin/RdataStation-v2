-- 迁移版本：046
-- 数据库类型：SQLite
-- 作用：项目名册补「显示名」。`project.json` schema 2 只映射名册的
--       id / name / display_name / description 四项，显示名必须有落点。
-- 更新时间：2026-12-07

ALTER TABLE project_info ADD COLUMN display_name TEXT;