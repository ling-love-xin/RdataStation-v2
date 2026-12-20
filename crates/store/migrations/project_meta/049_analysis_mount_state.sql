-- 迁移版本：049
-- 数据库类型：SQLite（项目库 .RSmeta/project.db）
-- 作用：新增「挂载现状表」analysis_mount_state —— 挂没挂、上次为什么失败
-- 更新时间：2026-12-20
--
-- 口径见 docs/architecture/layout/add-source-registry.md §2.3：
-- - 只记录**现状**，不参与生成 SQL；事实侧仍是运行态 `duckdb_databases()`。
-- - `owner_kind`：`attach`（登记行）/ `file`（文件源）；`owner_id` 是对应表的主键。
-- - `fingerprint` = hash(alias + attach_before + attach_after + cred_id + cred.updated_at)，
--   与当下不一致就说明「参数或凭据变过，需要重挂」，界面据此标状态。
-- - `last_error` 存原文（最长 500 字，含口令的串在写入前必须脱敏）。

CREATE TABLE IF NOT EXISTS analysis_mount_state (
    owner_kind      TEXT NOT NULL,
    owner_id        TEXT NOT NULL,
    mounted         INTEGER NOT NULL DEFAULT 0,
    mounted_at      TIMESTAMP,
    last_attempt_at TIMESTAMP,
    last_error      TEXT,
    last_error_at   TIMESTAMP,
    fingerprint     TEXT,
    PRIMARY KEY (owner_kind, owner_id)
);

CREATE INDEX IF NOT EXISTS idx_analysis_mount_state_mounted
    ON analysis_mount_state(mounted);
