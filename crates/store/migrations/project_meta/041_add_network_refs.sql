-- 迁移版本：041
-- 数据库类型：SQLite（项目库 project.db）
-- 作用：为 connections 表添加 network_refs 字段（决策 #136）
--       有序网络节点引用，JSON 数组、保序：`[{"node_id":"…","enabled":true}]`
--       取代单值 network_config_id 的读写；旧列保留不动，不再写入
-- 更新时间：2026-12-03

ALTER TABLE connections ADD COLUMN network_refs TEXT;
