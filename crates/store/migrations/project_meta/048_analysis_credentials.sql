-- 迁移版本：048
-- 数据库类型：SQLite（项目库 .RSmeta/project.db）
-- 作用：新增「凭据表」analysis_credentials —— 全项目唯一一处密文
-- 更新时间：2026-12-20
--
-- 口径见 docs/architecture/layout/add-source-registry.md §2.2 / §3：
-- - 数据库凭据（postgres / mysql / oracle）被登记行显式引用（`cred_id`）。
-- - 云凭据（s3 / r2 / gcs / azure / http …）不被任何行引用，会话里常驻、靠 `scope` 命中。
-- - `keys_enc` = base64(nonce12 ‖ AES-256-GCM(JSON))，复用 `shared::crypto`，与连接口令同一密钥档。
-- - 明文 JSON 的 `fields` 键**不做白名单**：DuckDB 加新类型不改表。
-- - `secret_type` 也不做白名单：目前已知 13 类，后续扩展只加 profile。

CREATE TABLE IF NOT EXISTS analysis_credentials (
    id            TEXT PRIMARY KEY,
    display_name  TEXT NOT NULL,
    secret_type   TEXT NOT NULL,
    scope         TEXT,
    keys_enc      TEXT NOT NULL,
    note          TEXT NOT NULL DEFAULT '',
    created_at    TIMESTAMP DEFAULT CURRENT_TIMESTAMP,
    updated_at    TIMESTAMP DEFAULT CURRENT_TIMESTAMP,
    last_used_at  TIMESTAMP
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_analysis_credentials_name
    ON analysis_credentials(display_name);
CREATE INDEX IF NOT EXISTS idx_analysis_credentials_type
    ON analysis_credentials(secret_type);
