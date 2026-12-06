-- 迁移版本：042
-- 数据库类型：SQLite
-- 作用：删除项目库里的项目自身镜像表 `project`。
--       项目身份的唯一权威是名册（全局库 `project_info`）+ 项目内 `.RSmeta/project.json`
--       （schema 2）。三份副本 → 两份，且关系单向：名册为准、JSON 为镜像。
-- 影响：`project` 表从未承载查询 / 外键（连接、历史、设置分表存放），可直接删。
-- 更新时间：2026-12-07

DROP TABLE IF EXISTS project;