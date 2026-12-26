# 数据源与凭据结构设计

> 状态：设计稿 · 2026-12-20 · 取代 `add-source-registry.md` 的早期版本
> 原型：`docs/architecture/layout/add-source-prototype.html`
> 现有实现：`crates/store/src/persistence/analysis_sources.rs`、`analysis_file_sources.rs`、`crates/engine/src/duckdb/federation/registry.rs`、`crates/connection/src/secret.rs`、`crates/shared/src/crypto.rs`

## 0. 硬口径

| 编号 | 口径 | 依据 |
|---|---|---|
| H1 | **项目分析引擎只有一个 DuckDB 实例**，凭据表与登记表都只服务它 | 用户确认 |
| H2 | 凭据**不落 DuckDB 持久 secret**，不进 `secret_directory`；进程启动即 `SET allow_persistent_secrets = false` | `secret_manager.cpp:648` 会在首次用 secret 时扫 `secret_path` 自动加载 |
| H3 | 凭据只在**用时**由应用层解密，拼 `CREATE OR REPLACE TEMPORARY SECRET` 后 `ATTACH`；卸载走 `DETACH` + `DROP SECRET` | `secret_manager.cpp:654`：TEMPORARY 落 `TemporarySecretStorage`（内存、实例级、不持久） |
| H4 | **数据库凭据**显式写 `SECRET <name>`（ATTACH 必须指名）；**云凭据**不做引用关系，会话内常驻、按 `SCOPE` 自动命中——这是既定行为，不视为"不可控的自动匹配" | 用户口径 |
| H5 | 登记表只登记"ATTACH 得起来的 catalog"；云凭据不进登记表、不被任何行引用，只在会话里存在 | 用户确认 |
| H6 | 凭据表**一张**，数据库与云存储共用 | 存储、加密、生命周期同构；数据库凭据常被多行复用 |
| H7 | 云凭据的寿命 = 会话：引擎启动（或凭据新增）即建临时 secret，编辑即重建，删除即 `DROP`，引擎关闭随内存消失 | 无引用计数，因为无引用者 |

> **H2/H3 的作用域（2026-12-21 澄清）**：这两条只管**分析引擎的挂载路径**——加源 / 文件源 / 云凭据一律临时 secret。
> `connection_dialog::secret_integration` 里那套连接保存时注册 `PERSISTENT SECRET` 的老逻辑属于**基础连接侧**
> （普通连接 / 本地加速的凭据集中管理），不在本文件约束范围内，也不要为了 H2 去删它：
> 分析挂载**不依赖**它（`SecretRuntime` 自己拼临时 secret），两套并存、互不引用。
> 要清的是「分析侧去读持久 secret」，不是「基础侧不许写」。

## 1. 结构总览

```
analysis_attach_sources ──cred_id(可空)──▶ analysis_credentials
        │                                   （数据库凭据：被行显式引用）
        │ alias / data_type / attach_before   （云凭据：会话内常驻，无人引用）
        │ attach_after / enabled
        ▼
analysis_mount_state            analysis_file_sources
（mounted / last_error /          （schema_name / roots_json / sql_text；
  fingerprint）                    云根只要求"会话里有对应凭据"）

analysis_primary（主源别名，仅 attach 行）
```

- **谁描述形状**：`analysis_attach_sources`（ATTACH 参数）、`analysis_file_sources`（DDL）。
- **谁描述身份**：`analysis_credentials`（唯一一处密文）。
- **谁描述现状**：`analysis_mount_state`（挂没挂、上次为什么失败）。
- **文件源不持有凭据**：云根是否需要凭据，由"会话里有没有 scope 覆盖它的临时 secret"决定。

## 2. 表结构

### 2.1 `analysis_attach_sources`（源层，原 `analysis_sources`）

| 列 | 类型 | 约束 | 说明 |
|---|---|---|---|
| `id` | TEXT | PK | 行 id（`src_` 前缀） |
| `alias` | TEXT | NOT NULL, UNIQUE | ATTACH 后的 catalog 名；面板节点名；受保留字限制 |
| `display_name` | TEXT | NOT NULL DEFAULT '' | 显示名（原 `name`） |
| `data_type` | TEXT | NOT NULL, CHECK IN (`duckdb`,`sqlite`,`postgres`,`mysql`,`oracle`) | 决定括号里的 `TYPE`；`oracle` 落 `oracle_scanner` |
| `conn_kind` | TEXT | NOT NULL, CHECK IN (`conn`,`dbfile`) | `duckdb`/`sqlite` → `dbfile`，其余 `conn` |
| `conn_id` | TEXT | NULL | **来源连接 id**（053）：项目级 `P_*` 与全局 `G_*` 一视同仁；空 = 手写行（连接串直接写在 `attach_before` 里，合法） |
| `attach_before` | TEXT | NOT NULL DEFAULT '' | **AS 前原文**：`''` / DSN / URI / 库文件路径；可含 `password=:pwd` |
| `attach_after` | TEXT | NOT NULL DEFAULT `'{}'` | **AS 后括号**的 JSON 键值（`READ_ONLY` 等）；`TYPE`、`SECRET` 不重复存 |
| `cred_id` | TEXT | NULL, FK → `analysis_credentials.id` ON DELETE RESTRICT | 空 = 连接串自带全部参数，不建 secret |
| `enabled` | INTEGER | NOT NULL DEFAULT 1 | 启动是否重放 |
| `created_at` / `updated_at` | TEXT | NOT NULL | ISO8601 |

索引：`UNIQUE(alias)`；`INDEX(cred_id)`；`INDEX(conn_kind)`；`INDEX(conn_id)`。

> `mount_kind`、`connection_id`、`path`、`secret_enc`、`name` 全部退出（迁移见 §8）。
> `conn_id` 是 053 新加的一列，与上面退出的旧 `connection_id` **不是一回事**：旧列在旧表
> `analysis_sources` 上、与 `mount_kind` 同代；这一列只记"这行来自哪条连接"，不记挂载形态。

### 2.2 `analysis_credentials`（凭据，唯一密文处）

| 列 | 类型 | 约束 | 说明 |
|---|---|---|---|
| `id` | TEXT | PK | `cred_` 前缀；运行时 secret 名 = `rds_` + 前 8 位 |
| `display_name` | TEXT | NOT NULL | 展示名，如「商城库只读」「数据分析 S3」 |
| `secret_type` | TEXT | NOT NULL | `postgres` / `mysql` / `oracle` / `s3` / `r2` / `gcs` / `azure` / `http` / `huggingface` / `iceberg` / `ducklake` / `quack`…**不设白名单** |
| `scope` | TEXT | NULL | 云类必填（如 `s3://rds-lake/`）；数据库类可空 |
| `keys_enc` | TEXT | NOT NULL | 键值 JSON 的密文（见 §3） |
| `note` | TEXT | NOT NULL DEFAULT '' | 备注（不进 SQL） |
| `created_at` / `updated_at` / `last_used_at` | TEXT | NOT NULL / NULL | `last_used_at` 供 UI 排序 |

索引：`UNIQUE(display_name)`；`INDEX(secret_type)`。

### 2.3 `analysis_mount_state`（现状）

| 列 | 说明 |
|---|---|
| `owner_kind` + `owner_id` | PK（`attach` / `file`） |
| `mounted` | 0/1 |
| `mounted_at` / `last_attempt_at` | 时间 |
| `last_error` / `last_error_at` | 上次失败原因（原文，最长 500 字） |
| `fingerprint` | 挂载时用到的 `alias + attach_before + attach_after + cred_id + cred.updated_at` 哈希；不一致 = 需要重挂 |

### 2.4 `analysis_file_sources`（文件层，沿用 045/046）

| 列 | 类型 | 说明 |
|---|---|---|
| `id` | TEXT PK | 行 id |
| `display_name` | TEXT UNIQUE | 显示名 |
| `schema_name` | TEXT UNIQUE | `src_<slug>` / `project` / `global`，即文件源的 schema |
| `roots_json` | TEXT | 根路径数组（本地目录或 `s3://` / `az://` 前缀） |
| `options_json` | TEXT | reader 参数等 |
| `sql_text` | TEXT | 整建整删的 DDL 原文 |
| `table_count` | INTEGER | 生成的表数（展示用） |
| `enabled` | INTEGER | 启动是否重放 |
| `created_at` / `updated_at` | TEXT | — |

`schema_name`（`src_<slug>`）是身份；表清单不落库，`information_schema` 为唯一真相。
**文件源不存凭据引用**：云根能不能读，只看会话里有没有 scope 覆盖它的临时 secret；没有时挂载报「缺云凭据」，并指名该补哪一类（s3 / azure / gcs）。

`enabled` **不进 `FileSourceRow`**：它会把一个布尔值牵连到所有行构造点（含面板 mock）。DAO 只提供
`enabled_of` / `enabled_ids` / `enabled_map` / `set_enabled` 四个读法，重放时按 `enabled_ids` 筛。

### 2.5 `analysis_primary`

`singleton INTEGER CHECK = 1` PK / `alias` / `updated_at`；只接受 `attach` 行。

## 3. 密钥设计（重点）

### 3.1 存储形态

`keys_enc = base64( nonce12 || AES-256-GCM( JSON ) )`，直接复用 `shared::crypto::encrypt_password / decrypt_password`（`crates/shared/src/crypto.rs`）。密钥来自 `vault_source::active_key()`（主密码档 / 机器档 / 兼容档三档），切档时按现有"重加密"流程逐条改写。

明文 JSON 结构：

```json
{
  "v": 1,
  "type": "postgres",
  "fields": { "host": "10.0.3.7", "port": "5432", "user": "rds_reader", "password": "…", "database": "shop" },
  "scope": ""
}
```

- `v` 供以后改结构；`type` 冗余一次（便于解不开类型时排错）。
- `fields` 的键**不做白名单**：DuckDB 加新类型、扩展加私有键都不改表。
- `scope` 以列为准（冗余存一份进 JSON 只为整体导出时自洽）。

### 3.2 `SecretProfile`：代码里的静态档案（不进库）

每个 `secret_type` 一个 profile，只驱动**校验与表单**，不改变存储形态：

```rust
struct SecretProfile {
    kind: &'static str,              // postgres
    required: &'static [&'static str],   // ["host","port","user","password","database"]
    optional: &'static [&'static str],   // ["ssl_mode","connect_timeout"]
    mask: &'static [&'static str],       // ["password"]  —— UI 与日志一律掩码
    scope_required: bool,            // 云类 true
    scope_hint: &'static str,        // "s3://bucket/prefix/"
}
```

| type | required（默认） | optional（示例） | scope |
|---|---|---|---|
| `postgres` | host, port, user, password, database | sslmode, connect_timeout | 可空 |
| `mysql` | host, port, user, password, database | ssl_mode | 可空 |
| `oracle` | host, port, user, password, service_name | — | 可空 |
| `s3` | key_id, secret, region | session_token, endpoint, url_style, use_ssl | **必填** |
| `r2` | key_id, secret, account_id | endpoint, region | **必填** |
| `gcs` | key_id, secret | region, endpoint | **必填** |
| `azure` | account_name, account_key | endpoint | **必填** |
| `http` | （bearer_token 或 basic user/password 二选一） | extra_http_headers | **必填** |
| `huggingface` | token | — | 可空 |
| `iceberg` / `ducklake` / `quack` | 按扩展文档，profile 先留空（只校验非空） | — | 按需 |

> 表里是**默认值**，不是白名单：profile 缺项时表单退化成自由键值对，保存仍走同一 JSON。

### 3.3 运行时命名与作用域

- secret 名：`rds_<cred_id 前 8 位>`（稳定、幂等、可读；同名 `CREATE OR REPLACE` 直接顶掉旧值）。
- 建语句：

```sql
CREATE OR REPLACE TEMPORARY SECRET rds_ab12cd34 (
  TYPE postgres, HOST '10.0.3.7', PORT 5432, USERNAME 'rds_reader', PASSWORD '…', DATABASE 'shop'
) SCOPE 'happy_cattle';
```

- `SCOPE`：数据库类不写（ATTACH 已用名字显式指定）；云类**强制**写，值来自 `analysis_credentials.scope`。
- **云凭据的建时机**：引擎会话建立时，把 `secret_type` 属于云类且 `scope` 非空的凭据全部建成临时 secret（数量通常个位数，一次性代价可忽略）。这样任何 `read_parquet('s3://…')` 在第一次执行前就已经有候选，不存在"先读后建"的竞态。
- 备选更严格档：`IN connection_storage`（连接关闭即消失，`secret_manager.cpp:658`）。默认仍用 `TEMPORARY`，因为要支撑"引擎内多会话共用 + 显式 DROP"。

### 3.4 口令的三个来源（互斥，按优先级）

| 来源 | 用在 | 说明 |
|---|---|---|
| `keys.fields.password` | 建 secret | 常规路径；`ATTACH` 只写 `SECRET <name>` |
| 登记行 `attach_before` 里的 `password=:pwd` | 不建 secret、连接串自给 | `:pwd` 在重放时由 `keys.fields.password` 替换（**同一份密文，不再有第二列**） |
| 挂载时现填（不落库） | 用户不勾"记住口令" | 只在本次会话可用 |

### 3.5 掩码与导出

- 日志/错误里 `mask` 键一律 `***`；`duckdb_secrets()` 只用来展示 `name/type/storage`，不展示值。
- 导出项目时：`keys_enc` 原样导出（解不开就没意义），但导出清单里只列 `display_name / secret_type / scope`。

## 4. 运行时模型（单实例）

### 4.0 两条不变式（2026-12-21 补齐读取侧）

「连接表的加速档」(`connections.analysis_alias`) 是**标识**，不是源本身；源的事实在
`analysis_attach_sources`。两者是一对不变式，写入侧与读取侧各管一半：

| 方向 | 谁保证 |
|---|---|
| 登记表有这行 ⇒ 连接表那列有值 | 写点：`ensure_conn_registered`（登记行 + 写标识，一次落完） |
| 标识有值 ⇒ 登记表必须有这行 | 写点：`ensure_conn_registered` 按标识**对齐**（行不在就用标识值补一行，不重分配别名）<br>读点：进项目时 `reconcile_project_sources(root)` 补一遍（只补不删） |

对账的方向：缺行的连接按标识补齐（补完紧接着被 `bootstrap::replay_project` 挂）；
来源连接查不到的行报 `broken`、`conn_kind = conn` 但没有任何连接指向的行报 `unlinked`，
两者都只**报**不删——手写连接串的行本来就没有连接记录，删掉等于替用户撤销决定。

#### 4.0.1 作用域：项目级 `P_*` 与全局 `G_*`（053）

连接记录有两个库、两套表，同一套规则对待：

| 连接 | 记录在哪 | 「已写入本项目分析源」的标识 |
|---|---|---|
| 项目级 `P_*` | 项目库 `.RSmeta/project.db` 的 `connections` | `connections.analysis_alias` 非空（051），值 = 别名 |
| 全局 `G_*` | 全局库 `global.db` 的 `global_connections` | **登记行本身**（`analysis_attach_sources.conn_id = 'G_...'`） |

为什么不给全局连接也加一列标识：别名是**项目级**的（同一个全局连接在两个项目里可以叫不同名字、
也可以一个登记一个不登记），写进 `global.db` 就变成跨项目共用，等于把项目决定记到全局账上。

因此：

- `connection_attach_info` 读连接信息**按 id 分派**：先项目库、再全局库（`G_` 前缀，只读打开）；
  `attach_before` 的拼法完全一样（host / port / user / 库名，口令不进串）；
- `ensure_conn_registered` / `deregister_conn` 以 `find_by_conn` 为第一判据（行在 = 已登记），
  051 标识只用于「标识有值、行丢了」的补行；
- `set_analysis_alias` 写不到项目库连接行时按"没有列可写"收尾（全局连接 / 裸项目），不报失败——
  否则加源向导会出现「挂上了、行也写了，却报标识写失败」；
- 执行侧快照（`publish_from_connections`）两处都读：登记行的 `conn_id`（含全局）+ 051 标识。

```rust
enum Holder { Ref(u32) }                    // 只有数据库凭据有引用计数
struct RuntimeSecret { name: String, refs: u32, fingerprint: String }
struct SecretRuntime { by_cred: HashMap<String, RuntimeSecret> }   // 进程内唯一
```

API：

| 方法 | 语义 |
|---|---|
| `acquire(cred_id) -> name` | 数据库凭据：未建则解密建 secret，`refs += 1`，返回名字 |
| `release(cred_id)` | `refs -= 1`；归零即 `DROP SECRET` |
| `ensure_session(cred_id)` | 云凭据：只建不计数，幂等；引擎会话建立时批量调用 |
| `drop(cred_id)` | 删除凭据时调用，无论 refs |
| `rebuild(cred_id)` | 凭据被改：`DROP` + `CREATE`；数据库凭据把引用行 `fingerprint` 置脏（提示需重挂），云凭据无副作用 |
| `drop_all()` | 引擎关闭前清空（临时 secret 随实例消失，这步只是显式） |

持有者：

| 凭据类别 | 何时建 | 何时拆 |
|---|---|---|
| 数据库（postgres / mysql / oracle） | 每一行 `ATTACH` 前 `acquire` | `DETACH` / 禁用 / 删行，计数归零 |
| 云存储（s3 / r2 / gcs / azure / http / iceberg / ducklake…） | 引擎会话建立时 `ensure_session` | 删凭据 / 改凭据（rebuild）/ 引擎关闭 |

> 云凭据不设引用关系：它存在即被会话里所有路径读取按 `scope` 命中，这是既定行为（用户口径）。若两条云凭据 scope 重叠，按 DuckDB 自己的选取规则生效，我们只在保存时提示"scope 重叠"。

## 5. SQL 生成

### 5.1 ATTACH 的权重

```
AS 后选项（attach_after）  >  AS 前连接串（attach_before）  >  SECRET（凭据）  >  内置默认
```

### 5.2 四种组合

```sql
-- 全走凭据
ATTACH ''  AS shop (TYPE postgres, SECRET rds_ab12cd34, READ_ONLY);
-- 连接串单项覆盖（仅换库名，凭据仍来自 secret）
ATTACH 'dbname=shop_ro' AS shop_ro (TYPE postgres, SECRET rds_ab12cd34, READ_ONLY);
-- 不建 secret，参数全在连接串（口令用 :pwd）
ATTACH 'host=10.0.3.9 port=3306 dbname=ops user=rds password=:pwd' AS ops (TYPE mysql, READ_ONLY);
-- 库文件
ATTACH 'D:/data/warehouse.duckdb' AS warehouse (READ_ONLY);
ATTACH 'D:/data/a.sqlite' AS legacy (TYPE sqlite, READ_ONLY);
```

### 5.3 生成规则

1. `TYPE`：`duckdb` 不带；`oracle` → `oracle_scanner`；其余原值。
2. `SECRET`：`cred_id` 非空才写，名字取 `rds_<id8>`（不写进库）。
3. `READ_ONLY`：`attach_after` 里没有时自动补；`oracle_scanner` 不补（与 `registry.rs::attach_sql` 一致）。
4. `conn_kind = dbfile` → `attach_before` 必须是路径；`cred_id` 必须为空。
5. `:pwd` 只允许出现在 `attach_before`；出现在 `attach_after` 直接判非法。

## 6. 生命周期时序

```
引擎启动
  SET allow_persistent_secrets = false
  └─ 不预建任何"持久" secret

打开项目 / 会话建立
  publish_project(root)                       # 快照：连接 → 别名（登记行 conn_id + 051 标识）、主源
  reconcile_project_sources(root)             # 标识有值而缺行 → 按标识补行（只补不删）
                                              # 来源连接查不到 → broken；无连接指向 → unlinked（都只报）
  for cred in credentials where 云类 且 scope 非空:
      ensure_session(cred.id)                  # 建临时 secret，不计数
  for row in attach_sources where enabled:
      name = acquire(row.cred_id)              # 数据库凭据：此时才解密建
      ATTACH row.attach_before AS row.alias (TYPE …, SECRET name, …)
      mount_state.fingerprint = hash(row, cred.updated_at)

加源 / 登记一条连接（项目级 P_* 或全局 G_* 同一套）
  connection_attach_info(conn_id)             # 先项目库 connections，再全局库 global_connections（G_ 前缀）
  insert attach_sources(conn_id = conn_id, attach_before = host/port/user/库名, …)
  set_analysis_alias(conn_id, alias)          # 项目级写 051 那列；全局连接行即标识（无列可写→收尾成功）

新增 / 改云凭据
  立即 ensure_session / rebuild（会话里随即生效，路径读取马上能命中）
  不需要重挂任何 ATTACH

卸载一行
  DETACH alias
  release(cred_id)                             # 归零即 DROP SECRET

改数据库凭据
  rebuild(cred_id)                             # DROP + CREATE，refs 不变
  引用行 fingerprint 置脏 → UI 标「凭据已变，需重挂」

删凭据
  数据库：有引用则拒；云凭据：drop(cred_id)，之后的路径读取报缺凭据

引擎关闭
  drop_all()（临时 secret 本就不落盘）
```

> **改数据库凭据不会自动改已挂载的 catalog**：DuckDB 在 `ATTACH` 那一刻就把参数读走，必须 `DETACH` + 重挂。云凭据没有这个问题——它不参与 ATTACH。

## 7. 护栏与错误

| 场景 | 行为 |
|---|---|
| `allow_persistent_secrets=false` 下写了 `PERSISTENT` | DuckDB 直接报错，作为"不许落持久 secret"的硬护栏 |
| 云凭据 `scope` 为空 | 保存即拒（`scope_required`） |
| `cred_id` 被引用时删凭据 | `ON DELETE RESTRICT` + 界面提示"被 N 个源引用" |
| 解密失败 | 明确文案：密文与数据根绑定，换机需整套搬（沿用 `crypto.rs::salt_missing_error`） |
| 同名 secret | `CREATE OR REPLACE` 覆盖，不报错 |
| 别名是保留字 | 保存前拦（`RESERVED_ALIASES`） |
| 挂载失败 | 只写 `mount_state.last_error`，不影响其它行 |

## 8. 迁移实录（047–052）

> 与草案的差别：**没有 RENAME 旧表**。047 是"新建 + 回填"，旧表 `analysis_sources` 原样留着，
> 让新旧并存可分阶段回退（草案里的 `RENAME` / `DROP COLUMN` 一步到位，回退不了）。

```sql
-- 047 analysis_attach_sources：新建 + 从 analysis_sources 回填（已实施）
CREATE TABLE IF NOT EXISTS analysis_attach_sources (
    id TEXT PRIMARY KEY, alias TEXT NOT NULL, display_name TEXT NOT NULL DEFAULT '',
    data_type TEXT NOT NULL, conn_kind TEXT NOT NULL,
    attach_before TEXT NOT NULL DEFAULT '', attach_after TEXT NOT NULL DEFAULT '{}',
    cred_id TEXT, enabled INTEGER NOT NULL DEFAULT 1,
    created_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP,
    updated_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP
);
CREATE UNIQUE INDEX IF NOT EXISTS idx_analysis_attach_sources_alias ON analysis_attach_sources(alias);
CREATE INDEX IF NOT EXISTS idx_analysis_attach_sources_cred ON analysis_attach_sources(cred_id);
CREATE INDEX IF NOT EXISTS idx_analysis_attach_sources_kind ON analysis_attach_sources(conn_kind);
-- 回填：跳过 accel；driver 归不到五类的旧行留在旧表（绝不硬猜类型）；
--       dbfile 行 attach_before=path；网络型 attach_before=''、cred_id=NULL（口令由 Rust 导入补）

-- 048 analysis_credentials（已实施）
CREATE TABLE IF NOT EXISTS analysis_credentials (
  id TEXT PRIMARY KEY, display_name TEXT NOT NULL, secret_type TEXT NOT NULL, scope TEXT,
  keys_enc TEXT NOT NULL, note TEXT NOT NULL DEFAULT '',
  created_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP, updated_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP,
  last_used_at TEXT
);
CREATE UNIQUE INDEX IF NOT EXISTS idx_analysis_credentials_name ON analysis_credentials(display_name);
CREATE INDEX IF NOT EXISTS idx_analysis_credentials_type ON analysis_credentials(secret_type);

-- 049 analysis_mount_state（已实施）
CREATE TABLE IF NOT EXISTS analysis_mount_state (
  owner_kind TEXT NOT NULL, owner_id TEXT NOT NULL,
  mounted INTEGER NOT NULL DEFAULT 0, mounted_at TEXT,
  last_attempt_at TEXT, last_error TEXT, last_error_at TEXT, fingerprint TEXT,
  PRIMARY KEY (owner_kind, owner_id)
);

-- 050 文件层补停用位（已实施）
ALTER TABLE analysis_file_sources ADD COLUMN enabled INTEGER NOT NULL DEFAULT 1;

-- 051 连接侧视图 + 补 accel 行（已实施）
ALTER TABLE connections ADD COLUMN analysis_alias TEXT;
-- 从旧表回填：同一连接多行时优先 mount_kind='accel'，其次按 alias 排序取第一条；
-- 并把被 047 跳过的 accel 行补进 analysis_attach_sources（AS 前按驱动拼连接串，cred_id 留空）。
CREATE INDEX IF NOT EXISTS idx_connections_analysis_alias ON connections(analysis_alias);

-- 052 物理退役旧表（已实施：登记行与凭据都搬完、读者全部切到新表/新列之后）
DROP INDEX IF EXISTS idx_analysis_sources_alias;
DROP INDEX IF EXISTS idx_analysis_sources_alias_accel;
DROP INDEX IF EXISTS idx_analysis_sources_kind;
DROP TABLE IF EXISTS analysis_sources;

-- 053 登记行自持来源连接（已实施：全局连接 G_* 在项目库没有 051 那列可写）
ALTER TABLE analysis_attach_sources ADD COLUMN conn_id TEXT;
CREATE INDEX IF NOT EXISTS idx_analysis_attach_sources_conn ON analysis_attach_sources(conn_id);
-- 回填：051 标记过的连接，把它那一行（alias = analysis_alias）的 conn_id 补上。
UPDATE analysis_attach_sources SET conn_id = (
  SELECT c.id FROM connections c WHERE c.analysis_alias = analysis_attach_sources.alias
) WHERE conn_id IS NULL AND conn_kind = 'conn'
  AND EXISTS (SELECT 1 FROM connections c WHERE c.analysis_alias = analysis_attach_sources.alias);
```

### 8.1 Rust 侧数据导入（`legacy_import`）

047 只搬得动明文列——端口 / 账号 / 口令都在 `secret_enc` 的密文里，SQL 解不开。所以补一段
Rust 导入（`crates/store/src/persistence/legacy_import.rs`），进项目时幂等跑一次：

- 解 `secret_enc`（明文形状 `{"driver","url"}`）→ 按 `scheme://u:p@h:port/db` 拆
  `host / port / user / password / (database|service_name)`；
- 建一条 `analysis_credentials`（`display_name = "<别名>（旧登记导入）"`）→ 回填 `cred_id`；
- `attach_before` 保持 `''`：端口账号由 secret 提供，不把口令再抄一份进原文；
- **解不开 / 认不出协议 / 缺端口或用户 → 跳过并留旧行**，报告里记原因，绝不硬造一条"看起来能用"的凭据。


## 9. UI 映射

**入口有三个，各管一件事**（都在数据对象面板工具栏，2026-12-21 定，**纯图标 + tooltip**）：

- 「加源」（`Plus`）→ 直接进**向导首屏（选类型）**，不再先落一张登记表；登记表从首屏
  左下「返回登记」进（那里能直接改行）。
- 「密钥」（`KeyRound`）→ `analysis_credentials` 的增 / 删 / 概查，**独立窗口**（860×560，单实例）；
  新增 / 修改的表单再各开一个 560 宽小窗（字段随密钥类型变，弹窗一关就得重填）。
  表格只有一份（`registry_view::creds_table`），登记页的「凭据」页签与窗口画的是同一张表。
- 「设置」（`Settings`）→ **数据源设置窗口**（1080×720，`components::registry_settings`）：
  五 tab —— 源 / 表 / 文件 / 云 / 秘密，即三张登记表 + 一张秘密表的增删改查。
  **表 tab**（2026-12-23）= `analysis_table_sources` 逐行（表层临时表的配方：表名 / 注释 /
  类型 / 状态 / 上次错误），动作只有「重新加载 / 改名 / 删除」，**没有「新建」**——
  表源只能由"用户确认落表"产生，不让人在设置里补一条没有数据的记录。
  配方**冻结**：这一页能改的只有表名（连带 `ALTER TABLE … RENAME TO`）；注释与配方一样只在
  落表那一步给一次，要换就重新落一次同名的临时表（撞名覆盖会一起刷新注释）。
  配方依赖不在这张表里占一列（`requires_json` 是给重载和反查用的），看它去面板右键
  「属性…」的「配方依赖」行。
  **云 tab 只有一句「等待后期实现」**（云凭据按 scope 在会话里自动命中，不挂任何源，没有表可登记）。
  面板源层 / 文件层段头 hover 出的「管理」也落到这个窗口（带上是哪个 tab）。
  ~~原来的 `ⓘ`（三条口径说明）~~ 已删除：说明该进文档，不该常年占一颗按钮。

**四个真实窗口都必须有 OS 标题**（`TitleBar::window_options().titlebar.title`）：
加源 `添加数据源`、密钥 `密钥`、凭据表单 `凭据 · {kind}`、数据源设置 `数据源设置`、
源登记表单 `新增源登记` / `编辑源登记`、文件源表单 `新增文件源` / `编辑文件源`。
自绘标题栏时 `title` 默认 `None`，不填就是任务栏 / Alt+Tab 里一片空白。

**两个登记行表单（都是真实小窗，不是 Dialog）**：

- **源登记行**（`add_source::source_form_window`）：一行 = 一条 ATTACH。
  字段 = `analysis_attach_sources` 一行（别名 / 显示名 / 类型 / 接入形态 / AS 前 / AS 后 /
  凭据 / 来源连接（只读）/ 启用位），**下方实时预览**这一行真要执行的 `ATTACH …`，
  并把「别名被占 / 类型不认识 / 库文件挂凭据 / 连接既没参数也没凭据 / AS 后 JSON 不合法」
  当场列出来。新增与编辑是同一张表；`alias` 默认值来自连接 id（加速档有值的连接）。
  保存直写登记表（`insert` / `update`），**不在这里挂载**——挂载是源层那一行的动作。
- **文件登记行**（`add_source::file_form_window`）：一行 = 一个 `src_<slug>` schema。
  字段 = `analysis_file_sources` 一行（显示名 / schema / 根路径（一行一条）/ 选项 JSON），
  schema 建好即锁（`update` 不改 schema），下方预览库里已有的 `sql_text`；
  还没生成 SQL 时明说"保存后要在文件层点重建"。改根路径走 `set_roots`，
  名字与选项走 `update` —— 三列各管各的，互不覆盖。

**登记表页签**（`analysis_attach_sources`）：`别名 / 显示名 / 类型 / 目标（AS 前）/ 选项（AS 后）/ 凭据 / 状态 / 删`；凭据列下挂「覆盖 N 项」徽标。

**文件页签**（`analysis_file_sources`）：`显示名 / schema / 根路径 / 产物数 / 改删`。

**凭据页签**（`analysis_credentials`）：`名称 / 类型 / scope / 掩码后的主键 / 被 ATTACH 引用数 / 删`；表单由 `SecretProfile` 渲染，`mask` 键为密码框。云凭据那一行额外标注「会话内已生效」，删的时候提示"删掉后按该 scope 的路径读取会失败"。

**面板源层 / 文件源根**（`data_objects`，2026-12-20 定；2026-12-26 扩到文件源）：`analysis_attach_sources` **逐行**一棵，
外加一条 `analytics` 底座行；行主文本 = `alias`，副文本 = `display_name`。`Source` / `Catalog` / `FileSource`
挂载根共用图标三态：亮 = 已挂载，暗 = 普通未挂载，红 = 上次挂载或文件源清点失败；失败原话挂在节点 `error` / 展开层。
数据对象树不再显示「已挂载」「文件源」等行内 pill。

**四段容器**（源 / 表 / 文件 / 云，2026-12-21 定）：草稿箱式，段头常驻、展开吃 `flex_1`
并各自滚动、收起 `flex_none`。**唯一例外：源段永不沉底**——它钉在工具栏下面第一段，
只有"源段自己也收起、且后面段全收起"时，才在源段**后面**插一枚弹性空隙让其余段沉底。

**文件源配置页**：不出现任何凭据字段。云根的提示落在**扫描**这一步（`file_source::cloud`）：
认出 `s3://` / `gs://` / `az://` / `r2://` / `http(s)://` 后直接说"属于 X 协议，需要在「增加秘密」里
建一条 X 类型的秘密（scope 形如 …），之后按 SQL 读取"，不再落到 fs 报错那句"换机或移动目录后需要重新选路径"。

**状态**：`就绪 / 已挂载 / 需重挂（fingerprint 脏）/ 秘密不存在 / 后缀存疑`。

## 10. 待定

1. ~~文件源引用凭据~~ → **已按最终口径删除**：文件源不持有、不校验 `cred_id`；云凭据存在即被会话引用（§0 H4/H5、§4）。
2. `iceberg` / `ducklake` / `quack` 的 profile 必填项待查各自扩展文档后再填。
3. 凭据"每次挂载现填、不落库"这一档要不要保留（现在只有"记住"和"现填一次性"两种）。
4. 切码档重加密：`keys_enc` 批量改写要与现有连接密码的重加密流程合并批次，避免只改一半。
5. 两条云凭据 scope 重叠（同一桶两套密钥）时按 DuckDB 自身选取规则生效；我们只在保存时提示重叠，不做仲裁。
6. **加源窗口的尺寸令牌化**：`add_source/{dialog,registry_host,window}.rs` 现有 144 处裸 `px(<数字>)`（颜色 0），
   按原型像素稿直写并在 `ui_guard` 基线登记（理由写在 `workspace_ui_contract.rs` 那三条注释里）。
   全仓 `text_xs/text_sm` 按 base 16px 折成 12/14px，与稿子的 9.5–12.5px 档不一致，一提就是观感变化，
   所以等真机看过一眼再收进本区域自己的 `ui.rs`，然后把这三条基线归零。

## 11. 实施状态（2026-12-20）

| 阶段 | 内容 | 状态 |
|---|---|---|
| S0 | 原型与口径 | 原型已改；现行口径以本文为准（`add-source-spec.md` 的数据库源段落已标注废弃，只留文件源口径） |
| S1 | 迁移 047–049、051–053 | 已提交（053 = 登记行 `conn_id`，见 §4.0.1） |
| S2 | 三张表的 DAO | 已提交 |
| S3 | `keys_enc` 编解码 + 13 类 `SecretProfile` | 已提交 |
| S4 | `SecretRuntime`（临时 secret 生命周期） | 已提交，**已接会话**（`attach_mount` 先 `harden` 再 `acquire`） |
| S5 | ATTACH 生成 + 重放计划 | 已提交，**已接会话**（`bootstrap::replay_project` 进项目即重放） |
| S6 | 两 tab 登记页模型 + 只读视图 | 已提交，**已接 `AddSourceWindow`**（登记页为默认页，行内 挂载/卸载/修改/停用/删除，凭据增改删） |
| S7 | 文件层 `enabled` + 云根指名协议 | 已提交 |
| S8a | 旧密文导入新两表 | 已提交 |
| S8b | 物理退役旧表 + 调用点收口 | **已提交**：迁移 052 删表；`analysis_sources.rs` 重写成**登记表投影**（`analysis_attach_sources ⟕ connections`，`AnalysisMountKind` 已撤）；`ensure_conn_registered` 直写登记行 + 回写 `connections.analysis_alias`；面板 / 编辑器通道 / 重启探针全部改判 `is_registered` |
| S9 | 合 main / 0.2.21 / 删分支 | **已合入 main（0.2.21 起板）**；clippy 全目标 0 warning、store+engine 858 / workbench --lib 354 / app --lib 111 全绿。**8 条真机验收仍未做**（见 `docs/release/notes/RDS-beta-0.2.21.md`），验完再删 `feat/attach-registry` |
| P1 | 面板源层改登记表逐行 | 已提交（`a4f88dcd`）：`duckdb::catalog::{attached_aliases,tables_by_schema}` + 面板 `reg:<alias>` 节点族 + 图标三态 + `reg:` 右键（挂载/卸载/编辑/删除登记） |
| P2 | 三段分组容器 | 已提交（`0b9bbf5a`）：源 / 表 / 文件各自成段（头行常驻、展开吃 `flex_1`、收起沉底、各自滚动），首层行左缘 12px |
| P3 | 「密钥」入口 | 已提交（`425d2a07`）：面板工具栏「密钥」→ 独立窗口；凭据表单 Dialog → 独立小窗；`creds_table` 单一实现；删掉旧 Dialog 表单 189 行 |
| P4 | 加源直达向导 | 已提交：`AddSourceWindow` 默认落向导首屏（选类型），登记表走首屏「返回登记」；登记页页头入口更名「加源向导」 |
| P5 | 全局连接（`G_*`）纳入登记 | 已提交（`ea8cb245` / `5edde78b` / `4b0bcf45`）：迁移 053 加 `conn_id`；`connection_attach_info` 按 id 分派项目库 / 全局库；对账改按 `conn_id` 判定并新增 `broken`；执行侧快照两处都读 |

接线后的三条闭环（2026-12-20）：

1. **进项目** → `lifecycle` 先 `publish_project` → `legacy_import` → `bootstrap::replay_project`
   （只挑 `enabled`，逐行独立成败，失败写 `analysis_mount_state.last_error`，不挡进项目）；
2. **窗口手挂** → 行内「挂载」→ `attach_mount::mount_row`（`DETACH` → 临时 secret → `ATTACH`
   → `mark_mounted(fingerprint)`），失败把**生成的 SQL** 一起写进消息区；
3. **窗口手卸** → 行内「卸载」→ `DETACH` + `release(secret)` + `mark_unmounted`。

「加源」窗口保存连接时（`add_source/dialog` → `ensure_registration`）就写这一条登记行，与右键
「登记为项目源」同一处；登记只写意图（别名 + 类型 + AS 前原文），挂载仍由会话当场做、当场验。
登记行也可在窗口里直接增删改（两个页签），或由 047 回填 / `legacy_import` 搬运得到。
