-- 迁移版本：055
-- 数据库类型：SQLite（项目库 {项目}/.RSmeta/project.db）
-- 作用：Mock 设计态的持久化（工作集表 / 表列 / 场景 / 场景引用 / 自定义生成器）+ 运行日志
-- 日期：2026-12-22
--
-- 口径（2026-12-22 定稿）：
--   * 最小单元是**表**：表不属于任何场景，列定义、行数、种子、语言都在表自己身上。
--   * 场景只是**容器**（类比 schema）：只引用表，不复制表、不持有数据；删场景不动表。
--   * 表间引用是**逻辑关系**，存在列的 ref_table / ref_column 上，不是库内外键。
--   * 用户模板整块退场（示例改由「场景 + 表」承载），历史瘦身为**运行日志**一张表
--     （配置快照与 mock_table_columns 重复，已删）。

-- ===========================================================================
-- ======================== 工作集：设计的表 ==================================
-- ===========================================================================

CREATE TABLE IF NOT EXISTS mock_tables (
    -- 稳定 id：与运行时 MockTable.id 同一个值（u64 的十进制字符串），改表名不换身份
    id          TEXT PRIMARY KEY,
    table_name  TEXT NOT NULL,
    row_count   INTEGER NOT NULL,
    -- NULL = 随机（每次生成不同）；有值 = 可复现
    seed        INTEGER,
    locale      TEXT NOT NULL DEFAULT 'ZH_CN',
    -- 工作集里的显示顺序（创建顺序）
    sort_order  INTEGER NOT NULL,
    created_at  TIMESTAMP DEFAULT CURRENT_TIMESTAMP,
    updated_at  TIMESTAMP DEFAULT CURRENT_TIMESTAMP
);

-- ===========================================================================
-- ======================== 表的列：构造器 + 参数 + 引用 ======================
-- ===========================================================================

CREATE TABLE IF NOT EXISTS mock_table_columns (
    id               TEXT PRIMARY KEY,
    table_id         TEXT NOT NULL,
    column_name      TEXT NOT NULL,
    -- 建表类型（面板类型列显示的就是它），如 "DECIMAL(10, 2)" / "VARCHAR(64)"
    column_type      TEXT NOT NULL,
    -- GeneratorConfig 变体名（目录名），参数放 generator_params 的 JSON 里
    generator        TEXT NOT NULL,
    generator_params TEXT,
    -- 选中的自定义生成器 id（内建生成器为 NULL）
    user_generator   TEXT,
    null_ratio       REAL NOT NULL DEFAULT 0,
    is_unique        INTEGER NOT NULL DEFAULT 0,
    -- 跨表引用的父表 / 父列（逻辑关系，不作库内外键）
    ref_table        TEXT,
    ref_column       TEXT,
    -- 智能映射置信度：high / low / manual（UI 复原）
    confidence       TEXT,
    -- 智能映射示例值（UI 复原）
    sample_value     TEXT,
    sort_order       INTEGER NOT NULL,
    FOREIGN KEY (table_id) REFERENCES mock_tables(id) ON DELETE CASCADE
);

-- ===========================================================================
-- ======================== 场景：表的容器（= 落库 schema 名） ================
-- ===========================================================================

CREATE TABLE IF NOT EXISTS mock_scenes (
    id          TEXT PRIMARY KEY,
    -- 场景名同时是落库时的 schema 名：UNIQUE 兜住「两个场景同名」这件事
    name        TEXT NOT NULL UNIQUE,
    -- 默认场景永远存在、不可删（可改名、可加表）
    is_default  INTEGER NOT NULL DEFAULT 0,
    -- 场景级种子 / 语言：表级为 NULL 时兜底
    seed        INTEGER,
    locale      TEXT NOT NULL DEFAULT 'ZH_CN',
    sort_order  INTEGER NOT NULL,
    created_at  TIMESTAMP DEFAULT CURRENT_TIMESTAMP,
    updated_at  TIMESTAMP DEFAULT CURRENT_TIMESTAMP
);

CREATE TABLE IF NOT EXISTS mock_scene_tables (
    scene_id  TEXT NOT NULL,
    table_id  TEXT NOT NULL,
    PRIMARY KEY (scene_id, table_id),
    FOREIGN KEY (scene_id) REFERENCES mock_scenes(id) ON DELETE CASCADE,
    -- 表没了，场景对它的引用也就没有意义了
    FOREIGN KEY (table_id) REFERENCES mock_tables(id) ON DELETE CASCADE
);

-- 默认场景有且只有一个（部分唯一索引：只对 is_default = 1 的行生效）
CREATE UNIQUE INDEX IF NOT EXISTS ux_mock_scenes_default ON mock_scenes(is_default) WHERE is_default = 1;

-- ===========================================================================
-- ======================== 自定义生成器（内建生成器不落库） ==================
-- ===========================================================================

CREATE TABLE IF NOT EXISTS mock_generators (
    id          TEXT PRIMARY KEY,
    name        TEXT NOT NULL,
    -- 产出的列类型（同 ColumnDataType 的建表类型串）
    data_type   TEXT NOT NULL,
    -- 业务分组（GeneratorCategory；不选业务组时为 NULL）
    category    TEXT,
    -- 基础生成器变体名 + 参数 JSON（与 mock_table_columns.generator / generator_params 同编码）
    base        TEXT NOT NULL,
    base_params TEXT,
    sort_order  INTEGER NOT NULL,
    created_at  TIMESTAMP DEFAULT CURRENT_TIMESTAMP
);

-- ===========================================================================
-- ======================== 运行日志（历史瘦身后的一张表） ====================
-- ===========================================================================
--
-- 只记「跑过什么、结果如何」。列配置不在这里存——真身在 mock_table_columns，
-- 表在库里一直都在，不需要从日志里恢复一份配置。

CREATE TABLE IF NOT EXISTS mock_run_log (
    id             TEXT PRIMARY KEY,
    -- table / scene
    kind           TEXT NOT NULL,
    -- 单表运行：表名；场景运行：NULL
    table_name     TEXT,
    -- 场景运行：场景名（快照，不引用场景 id，场景删了日志仍然可读）
    scene_name     TEXT,
    row_count      INTEGER NOT NULL,
    generated_rows INTEGER,
    elapsed_ms     INTEGER,
    -- success / failed
    status         TEXT NOT NULL,
    error_message  TEXT,
    seed           INTEGER,
    locale         TEXT,
    created_at     TIMESTAMP DEFAULT CURRENT_TIMESTAMP
);

CREATE INDEX IF NOT EXISTS ix_mock_run_log_time ON mock_run_log(created_at DESC);

-- ===========================================================================
-- ======================== 退场：用户模板 + 旧历史 ==========================
-- ===========================================================================
--
-- 用户模板整块退场（示例改由「场景 + 表」承载）；旧历史表的列快照与
-- mock_table_columns 重复。不做迁移、不保留数据——旧版本记录直接丢弃。
-- 子表先删，避免外键顺序问题。

DROP TABLE IF EXISTS mock_generation_columns;
DROP TABLE IF EXISTS mock_generation_tasks;
DROP TABLE IF EXISTS mock_template_columns;
DROP TABLE IF EXISTS mock_user_templates;
