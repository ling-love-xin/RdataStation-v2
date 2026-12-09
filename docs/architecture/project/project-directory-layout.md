# 磁盘目录结构设计（RDS_HOME 与项目）

> 状态：**设计定稿，未落码**（2026-12-07）
> 范围：`<RDS_HOME>` 布局、项目目录布局、示例项目、元数据缓存的域模型、迁移路径
> 依据：2026-12-06/07 对仓库与 `.rds`、`D:\data\A1\A1`、`D:\data\A2\A2`、`dist/` 绿色包的实际核查（只读）
> 相关：`docs/architecture/runtime/data-paths.md`（旧布局描述，本文取代其 §2/§3）、
> `docs/architecture/project/persistence-scope-convergence-plan.md`（作用域收敛口径）、
> `crates/analytics_resource/README.md`（资产两档口径）

---

## 0. 一句话目标

**两个根，职责分离**：`<RDS_HOME>` 只放应用资产，项目目录只放该项目的资产；项目目录拷走即可迁移，项目内不出现第二个数据根，同一概念只有一个落点。

---

## 1. 设计原则

| # | 原则 | 反例（现状） |
|---|---|---|
| P1 | `<RDS_HOME>` 只放应用资产（配置 / 全局库 / 缓存 / 日志 / 插件 / 扩展），用户资产一律在项目内 | A1 自己长出一整个 `.rds/`（440KB `global.db`、日志、插件目录全在项目里） |
| P2 | 项目自包含：拷走项目目录 = 拷走项目；机器绑定项（密钥、secret）显式标注 | 项目连接被写成全局连接 `G_conn_sample_*`，项目搬走后连接悬空 |
| P3 | 机器目录名一律小写 ASCII、单数、无歧义；中文只出现在用户命名的项目目录上 | 无（现状基本满足，需固化） |
| P4 | 同一概念只有一个落点 | `meta/`、`.RSmeta/meta/`、`.RSmeta/project_metadata/` 三份并存，只有一份在用且用错域 |
| P5 | 可重建物与不可重建物物理分开，按目录名即可判断"删了会不会丢数据" | 缓存与本体同在 `meta/` 里，无人敢清理 |
| P6 | 项目根是白名单：除用户自己的文件外只允许约定目录，其余判定为脏数据 | `.rds/`、`demo-sqlite.db`、根级 `welcome.sql`、`mock/` 与 `scratchpad/mock/` 重复 |

---

## 2. `<RDS_HOME>` 目标结构

```
<RDS_HOME>/
├── config/
│   ├── settings.json
│   ├── settings.json.bak
│   └── notifications.json              # 原名 notification_history.json
├── data/
│   ├── system/                         # 应用数据域（不可重建）
│   │   ├── global.db  (+ -wal / -shm)  # 名册 / 全局连接 / 驱动 / 认证 / 环境 / 推送
│   │   ├── analytics.duckdb            # 系统级分析库
│   │   ├── metadata/                   # 全局域连接元数据（与项目域同构）
│   │   │   ├── index.sqlite            # 本域索引：指纹 → 引用计数 / 孤儿
│   │   │   └── conn/<fp>.sqlite        # 一份缓存一个文件
│   │   ├── secrets/                    # DuckDB Secret
│   │   ├── keys/                       # 原散落在 data/ 根下的三个文件
│   │   │   ├── encryption-salt
│   │   │   ├── machine-id
│   │   │   └── vault-os-key
│   │   ├── doc-meta/                   # 项目外文件的编辑器元数据（原 data/.RSmeta/doc-meta）
│   │   └── seed/                       # 演示/测试种子库（可重建）
│   └── 示例项目/                        # 示例项目：结构与普通项目 100% 一致（见 §5）
├── logs/
│   ├── app.YYYY-MM-DD
│   └── panic/panic-<ts>.log
├── tmp/                                # 启动清空（sidecar 活进程目录除外）
│   ├── duckdb/                         # spill
│   ├── sidecar/<plugin-id>/            # 插件子进程 CWD
│   └── export/                         # 导出中间件
├── third_party/duckdb/                 # DuckDB 扩展（版本/平台子目录由 DuckDB 自管）
├── plugins/
│   ├── .registry/
│   └── <plugin-id>/
├── plugin-data/<plugin-id>/
├── plugin-cache/<plugin-id>/
└── icons/db/<type>.svg                 # 用户自定义库图标
```

规则：

1. `data/` 根下**不允许散文件**（现状：`encryption-salt`、`machine-id`、`vault-os-key`、`sql_history.json`）。
2. `data/system/` = 应用数据，`data/<其他>` = 随应用附带/用户置于 home 下的项目。二者不混。
3. `tmp/` 每次启动清理超过 N 小时的内容（sidecar 只清死进程目录）；**唯一允许无限增长的是 `logs/`，且受 7 天 / 256MiB 双限**。
4. 备份文件（`*.bak-*`）不允许长期驻留：就地保留最近一份，其余由启动自检**直接删除**（不做归档，见 §8）。

---

## 3. 项目目标结构

```
<项目根>/                                # 用户选的位置；目录名 = name（唯一、稳定）
├── .RSmeta/                             # 项目元数据（隐藏；除 cas/ 外均可重建）
│   ├── project.json                     # 项目自述（§4），唯一权威
│   ├── project.db  (+ -wal / -shm)      # 项目库：项目连接、连接标签、书签、SQL 历史、资产登记
│   ├── analytics.duckdb                 # 项目分析库：analytics_table 资产本体
│   ├── config/settings.json             # 项目级偏好
│   ├── metadata/                        # 项目域连接元数据（与全局域同构）
│   │   ├── index.sqlite
│   │   └── conn/<fp>.sqlite
│   ├── doc-meta/                        # 项目内文件的编辑器元数据
│   ├── scratchpad/                      # 草稿箱元数据：config.json + meta/<相对路径>.json
│   │   ├── config.json
│   │   └── meta/
│   ├── cas/                             # 文件资产内容仓（sha256）
│   ├── secrets/                         # 项目级 DuckDB Secret（机器绑定，不可移植）
│   ├── duckdb/                          # 用户连接库（直连 duckdb 文件）的落点
│   │   └── extensions/                  # 它的 DuckDB 扩展（DuckDB 再追加 <版本>/<平台>）
│   ├── trash/                           # 项目回收站（软删对象）
│   └── project.lock                     # 单写锁（pid + 时间）
├── resources/                           # 已归档「文件型」资产的本体（copy 档）
│   └── reports/dau.csv
├── data/                                # 项目自带的本地数据源文件（项目连接指向的 sqlite/duckdb）
│   └── sales.sqlite
└── scratchpad/                          # 用户工作副本区
    └── mock/                            # 伪数据（唯一默认子目录）
```

### 3.1 目录职责与所有权

| 路径 | 写入方 | 是否可重建 | 可移植 |
|---|---|---|---|
| `.RSmeta/project.json` | project | 否（可由名册重建骨架） | 是 |
| `.RSmeta/project.db` | store / project / database / app | 否 | 是 |
| `.RSmeta/analytics.duckdb` | engine / analytics_resource | 否 | 是 |
| `.RSmeta/config/settings.json` | settings | 是（回落默认） | 是 |
| `.RSmeta/metadata/**` | store::metadata_cache | 是（首次导航变慢） | 否（机器相关） |
| `.RSmeta/doc-meta/**` | app::editor_meta | 是 | 是 |
| `.RSmeta/scratchpad/**` | workbench::scratchpad | 是 | 是 |
| `.RSmeta/cas/**` | analytics_resource | **否（本体）** | 是 |
| `.RSmeta/secrets/**` | engine | 否 | **否**（机器绑定） |
| `.RSmeta/duckdb/**` | driver（用户连接库） | 是（重装扩展即可） | **否**（按版本/平台编译） |
| `.RSmeta/trash/**` | 各模块 | 否 | 是 |
| `resources/**` | analytics_resource | **否（本体）** | 是 |
| `data/**` | 用户 / 连接模块 | 否 | 是（若为普通文件库） |
| `scratchpad/**` | 用户 / mock | 否（可能含未归档内容） | 是 |

### 3.2 创建时建什么

只建**必需且非空语义**的目录（`ProjectPaths::ensure_layout()` 的完整产出，共 12 个，由
`paths::project::tests::layout_skeleton_is_exactly_the_documented_set` 逐项钉死）：

```
.RSmeta/  .RSmeta/config  .RSmeta/metadata  .RSmeta/metadata/conn
.RSmeta/doc-meta  .RSmeta/cas  .RSmeta/secrets  .RSmeta/trash
.RSmeta/duckdb  .RSmeta/duckdb/extensions
scratchpad/  scratchpad/mock
```

- `.RSmeta/scratchpad/`（`config.json` + `meta/`）**创建时不建**：首次写草稿箱 sidecar 时才落（空目录没意义）。
- `resources/`、`data/` **不预建**，写到时才建（避免项目根出现一堆空目录）。
- `scratchpad/` 下**不再预建** `sql/`、`data/`、`notes/`；草稿文件由用户或模块按需落盘。
- `.RSmeta/queries/` **删除**：全仓库无产品代码读写（仅集成测试拿 `queries/plain.sql` 当样例路径）。
- **普通项目创建后连接列表为空**：不建任何连接、不建 `data/`、不建 `resources/`。只有示例项目才带一条预置的项目连接（见 §5）。

---

## 4. `project.json` 规范（schema 2）

**定位**：全局名册 `project_info` 在项目内的映射，只放"项目自己知道、且换台机器也成立"的字段。不承载状态、路径、版本。

```json
{
  "schema": 2,
  "id": "40b1e081-a695-45f9-b0e5-11d7ec44e00a",
  "name": "sales-2026",
  "display_name": "2026 销售分析",
  "description": "季度销售数据的探索与分析"
}
```

| 字段 | 含义 | 唯一性 | 可变 |
|---|---|---|---|
| `schema` | 本文件结构版本（不是项目版本） | — | 随结构升级 |
| `id` | 项目标识，名册主键 | 全局唯一 | 否 |
| `name` | 项目名 = 目录名 | 同 home 内唯一 | 改它同时改目录名 |
| `display_name` | 展示名，默认取 `name` | 否 | 是 |
| `description` | 备注 | 否 | 是 |

**明确不写入**：`path`（权威 = 名册 + 打开时实际路径）、`status` / `is_pinned` / `pinned_at` / `removed_at` / `last_opened_at`（用户视角，属名册）、`created_by`、`version_count`、`created_at`（名册已有；项目内再存一份必然打架）。

### 4.1 名册与项目自述的唯一性

- 名册 `project_info`（`data/system/global.db`）：项目**存在性**与**用户视角**的唯一权威。
- `project.json`：项目**身份**（id/name/display_name/description）在项目内的镜像，供"项目自己读得出我是谁"。
- `project.db` 的 `project_info` 镜像表：**删除**（现由 `project/src/store.rs:459 sync_project_info_to_db` 维护）。三份副本 → 两份，且二者关系单向：名册为准，JSON 为镜像；不一致时以名册覆盖 JSON 的 `name/display_name/description`，`id` 不一致则拒绝打开并提示"项目身份冲突"。

---

## 5. 示例项目规范

**路径**：`<RDS_HOME>/data/示例项目`（不再是 `data/samples/示例项目`，也不是任何 C 盘位置）。

**生成方式**：走与普通项目**完全相同**的创建路径，再注入种子内容；不允许出现普通项目没有的目录或根级文件。

```
data/示例项目/
├── .RSmeta/                                    # 与普通项目同构（§3.2 那 10 个目录）
│   ├── analytics.duckdb                        # 表档本体：main.demo_region_sales 冻结成的表资产
│   └── project.db                              # 项目连接 P_conn_sample_sales 落这里
├── resources/示例/示例-区域销售汇总.md          # 文件档：草稿箱归档后的只读副本（+.RSmeta/cas 副本）
├── data/sales.sqlite                           # 可连接的示例源库（customers 6 行 / orders 12 行）
└── scratchpad/
    ├── mock/                                   # 伪数据目录（创建时就建）
    └── welcome.sql                             # 开箱草稿（含一条可直接跑通的 SQL）
```

**两条演示资产都是真归档链路的产物**（`workbench::sample_seed`，在项目打开时补齐、幂等）：

| 档 | 链路 | 落点 | 来源列 |
|---|---|---|---|
| file | 草稿 `scratchpad/示例-区域销售汇总.md` → `ArchiveService::archive`（`Copy` 粒度） | `resources/示例/…` + `.RSmeta/cas/` | `promoted_from = scratchpad/示例-区域销售汇总.md` |
| table | 分析库建 `main.demo_region_sales`（6 区域）→ `archive_table_at`（`consume_source=false`） | `.RSmeta/analytics.duckdb` 快照 | 无（来源=分析库） |

**归档会消费掉那份草稿**（来源是 `scratchpad/` 才删，本地文件不动）——这是产品口径「归档 = 草稿从草稿箱毕业」，
所以种子跑过之后 `scratchpad/示例-区域销售汇总.md` 不在，**不是丢了**。

要点：

1. **可连接的示例库只在示例项目里**，且必须是**项目连接**（`P_` 前缀，落 `project.db.connections`），指向项目内 `data/sales.sqlite`；**禁止**再登记 `G_conn_sample_sqlite` / `G_conn_sample_duckdb`。理由：全局连接属于"跨项目的共享资产"，指向示例项目内部文件会在项目搬走后悬空。
2. **普通自建项目默认没有任何连接、没有 `data/`、没有 `resources/`**：示例连接与示例资产只由 `ensure_sample_*` 在示例项目上注入，`create()` 不碰。
3. 演示资产两档必须齐全：`file`（本体 `resources/` + `.RSmeta/cas/`，来源草稿箱，`promoted_from` 指向草稿相对路径）与 `analytics_table`（表本体在 `.RSmeta/analytics.duckdb`）。这是"业务库只有两个来源"的可视化样板。
4. **删除**旧残留：根级 `demo-sqlite.db`、`demo-analysis.duckdb`、根级 `welcome.sql`、`data/sample.sqlite`、`data/sample.duckdb`，以及 `<RDS_HOME>/data/samples/demo-en-*`。
5. 示例项目在名册中照常登记（`is_pinned=0`）；用户删除后不自动重建，仅在"从未有过任何项目"时提供"从示例项目开始"。

---

## 6. 元数据缓存：域模型

**两层，按域成对出现**：

| 层 | 全局域 | 项目域 | 作用 |
|---|---|---|---|
| 索引 | `data/system/metadata/index.sqlite` | `<项目>/.RSmeta/metadata/index.sqlite` | 域内清单、引用计数、孤儿判定 |
| 载荷 | `data/system/metadata/conn/<fp>.sqlite` | `<项目>/.RSmeta/metadata/conn/<fp>.sqlite` | 该"源库身份"的 schema/表/列缓存 |

规则：

1. **一个"源库身份"一个文件**，不是"一个连接一个文件"。身份指纹 `fp` = 驱动 + host + port + database + user（对文件库为规范化绝对路径 + 驱动版本）。同一源库被两个连接引用 → 共用一个载荷文件，由索引的 `ref_conn_ids` 记引用。
2. 索引字段：`fingerprint, scope(Global|Project), description, ref_conn_ids, last_used_at, created_at`，**去掉 `project_path`**（按域拆分后不再需要；这修掉了现状"该字段恒为空"的瑕疵）。
3. 载荷文件里的表命名与结构保持现状（`NavCache`），只改文件放置位置与命名：统一 `<fp>.sqlite`，**取消** `conn_<safe_id>.sqlite` 兜底命名（现状导致同一源库出现两份缓存且不进索引）。身份信息不全（内存库 / 地址空）时用 `local-<conn_id 的 FNV-1a64 哈希>.sqlite` 兜底，同一 conn_id 稳定复现、仍进索引、仍是一身份一文件。
4. 域隔离：项目域 `conn/` 下出现全局连接缓存 = 缺陷；反向亦然。缓存载入时按连接 ID 前缀（`G_` / `P_`）决定域，不再看"当前项目根是否可用"。
5. 当前真实落点 `<项目>/meta/connection_metadata/`（`store/src/persistence/metadata_cache.rs:108`）**废弃**，改回 `.RSmeta/metadata/conn/`。

---

## 7. 硬性不变量（启动自检 + CI 脚本）

| # | 不变量 | 违例处理 |
|---|---|---|
| I1 | 项目根白名单：`.RSmeta/`、`resources/`、`data/`、`scratchpad/` + 用户文件 | 出现 `.rds/`、`meta/`、`demo-*`、`.RSmeta/meta/`、`.RSmeta/queries/`、`.RSmeta/project_metadata/` → 启动时直接删除并写 WARN（不做弹窗、不做迁移） |
| I2 | 域隔离：项目缓存目录不含 `G_` 连接缓存，全局缓存目录不含 `P_` 连接缓存 | 启动时归位；数不一致写 WARN 日志 |
| I3 | 路径单一入口：所有路径由 `paths` / `ProjectPaths` 派生 | 禁止 `join("meta/connection_metadata")` 这类字面量；CI 用 `rg` 拦截字面量 |
| I4 | 项目内不得出现数据根（`.rds`、`config/settings.json`、`data/system/global.db`） | 三条特征同时成立（且无 `.RSmeta`）→ 判定为"把数据根当项目"，**拒绝把它当项目接管**（退回欢迎页）并打 ERROR + 修复命令；**不拒绝应用启动**（把用户锁在门外解决不了问题）。只命中单条 → 落"需人工处理"，只报不动（用户可能把 `data/` 当备份拷进了项目，不能因此判死他的项目） |
| I5 | `data/` 根下无散文件、无 `*.bak-*` | 启动**直接删除**（不归档、不回捞） |
| I6 | `tmp/` 下无超期残留（导出中间物、构建临时目录、测试数据根） | 超过 `TMP_MAX_AGE_DAYS=7` 天没动过 → fix 档直接删除（按 mtime 判；读不到 mtime 的一律不碰） |
| I7 | `logs/` 下无超期日志 | 普通日志（`logs/app.*`）超 `LOG_MAX_AGE_DAYS=30`、崩溃栈（`logs/panic/*.log`）超 `PANIC_LOG_MAX_AGE_DAYS=90` → fix 档直接删除；**`logs/selfcheck/` 的删除账本永不自动清**（"删了也要留账"） |

---

## 8. 旧布局处理：删除，不迁移

**原则**：本版**不做任何兼容、不做任何迁移**。旧路径、旧文件、旧字段一律视为无效数据，启动时直接删除；不写迁移代码，不留兼容分支，不留 `legacy_*` 函数，不留 `<RDS_HOME>/.migrated-from-legacy` 标记。

### 8.1 磁盘层：一律删除

> **2026-12-07 口径确认**：启动自检的 `fix` 档（`RDS_LAYOUT_SELFCHECK=fix`）就是**直接删**，
> 不进回收站、不进隔离区；每次删除把清单落到 `<RDS_HOME>/logs/selfcheck/deleted-<时间戳>.log`
> （删了也要留账）。默认档位仍是 dry-run，只报不动。
> 例外：项目内 `.rds/` 与 `demo-*` 落 `Manual`，永不自动删除（可能含用户唯一的连接 / 改过的示例）；
> I2 域隔离命中的缓存文件同样只报——那是同步逻辑写错的症状，删掉只会把证据抹了。

| 检出项 | 处理 |
|---|---|
| `data/samples/` 整目录（含 `示例项目/`、`demo-en-*`） | 删除，全新生成 `data/示例项目` |
| 示例项目内根级 `demo-sqlite.db` / `demo-analysis.duckdb` / `welcome.sql` / `data/sample.*` | 随目录删除 |
| `data/{encryption-salt, machine-id, vault-os-key, sql_history.json}` | 删除（见 §8.3 后果） |
| `data/.RSmeta/`（含 `doc-meta/`） | 删除，新建 `data/system/doc-meta/` |
| `data/system/*.bak-*`、`data/system/global_metadata/`、`data/system/metadata_cache_index.sqlite` | 删除（缓存与备份全部作废） |
| `<RDS_HOME>/extensions/` | 删除 |
| 项目内 `.RSmeta/project_metadata/`、`.RSmeta/queries/`、`.RSmeta/meta/`、`.RSmeta/*.bak-*` | 删除 |
| 项目内 `meta/connection_metadata/`、`mock/` | 删除 |
| 项目内 `.rds/` | 删除，**但先取证**：2026-12-07 实测 `D:\data\A1\A1\.rds\data\system\global.db`（440KB，旧 30 表结构）内含 4 条真实全局连接 `G_real_mysql / G_real_pg / G_real_sqlite / G_real_duckdb`，在真数据根里**不存在唯一副本**。删前把 `global_connections` / `project_info` 导出到 `tmp/knife0-evidence/` |
| `project.json` 带旧字段（`path`/`status`/`version_count`/`created_by`/`created_at`） | 不迁移：整文件作废，由名册按 schema 2 重写 |

### 8.2 代码层：同步退场

- `crates/paths/src/migrate.rs`、`crates/paths/src/legacy.rs` 整体删除；`marker_path` / `.migrated-from-legacy` 概念删除；`app/src/main.rs:75-81` 的启动调用块、`paths/src/lib.rs:47,53` 的模块与 re-export、`crates/paths/README.md:32` 的契约描述一并删。
- `crates/scratchpad/src/store.rs`：`LEGACY_DIR=".scratchpad"` / `LEGACY_CONFIG_FILE` / `migrate_legacy_layout`（`:201`）/ `migrate_file_meta_to_sidecar`（`:177`）与对应测试删除，`ensure_dir` 只建目录不再迁。
- `crates/project/src/store.rs:193` 读旧位置 `.RSmeta/config/project.json` 的兼容分支删除（只认 `.RSmeta/project.json`）。
- `store/src/persistence/metadata_cache.rs`：`legacy_cache_path` 删除，`conn_<safe_id>.sqlite` 兜底命名删除。
- `project/src/models.rs`：`Version` / `Versioned<T>` 删除；`ProjectInfo` 的 JSON 序列化/反序列化改为严格 schema 2（只认 4 个字段，未知字段直接报错，不静默丢弃）。
- `project/src/store.rs::sync_project_info_to_db` 与 `project.db` 的 `project_info` 表删除。
- `project/src/service.rs`：`G_conn_sample_sqlite` / `G_conn_sample_duckdb` 与全局登记路径删除，改为只在示例项目注入 `P_` 连接。

### 8.3 后果（必须写进发布说明）

- **布局残留不再保留**：旧 `data/samples`、项目内 `meta/`、`.RSmeta/project_metadata/`、`.rds/` 一律消失，不做备份。
- **加密身份重置**：`encryption-salt` / `machine-id` / `vault-os-key` 换目录并旧件删除 → 已保存的凭据与 DuckDB Secret 全部失效，用户需重新录入。
  > 若不想承担这一项，唯一例外是这三个文件**原位保留**（`data/` 根下），刀 F 需明确豁免；其余项仍按删除执行。
- **缓存全部作废**：首次打开连接会重新拉取元数据（表现为首次导航变慢）。
- **数据库不动数据**：`global.db` 与 `project.db` **不删库**，名册与全局/项目连接保留；只删废弃表与列（`project.db.project_info`、`project.json` 旧字段）。
- **示例项目重生成**：老示例项目的 `resources/`、`scratchpad/`、`.RSmeta/cas/`、`.RSmeta/analytics.duckdb` 属用户数据，若用户改过则整目录随 `data/samples/` 一起被删（示例项目按"可再生资产"对待，不做保留）。

---

## 9. 代码触点清单（本文只列，未改动）

| 关注点 | 位置 |
|---|---|
| 项目目录常量与创建 | `crates/project/src/store.rs:24-45`（`RS_META_DIR_NAME` / `PROJECT_METADATA_DIR_NAME` / `PROJECT_DB_NAME`…）、`:68-116`（`create`）、`:434`（`save_info`）、`:459`（`sync_project_info_to_db`）、`:570`（`project_metadata_dir`） |
| 示例项目 | `crates/project/src/ui/dialogs.rs:521`（`sample_project_dir`）、`crates/project/src/service.rs:341-361`（`SAMPLE_*` 常量）、`:446-550`（`ensure_sample_*`） |
| `project.json` 结构 | `crates/project/src/models.rs:92-152`（`ProjectInfo` / `Versioned<T>` 死代码） |
| 元数据缓存落点 | `crates/store/src/persistence/metadata_cache.rs:96-129`、`metadata_cache_index.rs:1-60`、`crates/database/src/cache.rs:28-78` |
| 全局路径 | `crates/store/src/persistence/global_paths.rs:27-76`、`crates/paths/src/lib.rs:124-530` |
| 旧布局代码（整块删除） | `crates/paths/src/migrate.rs:88-127`、`crates/paths/src/legacy.rs`、`store/src/persistence/metadata_cache.rs` 的 `legacy_cache_path` |
| 新建项目默认位置 | `crates/project/src/ui.rs:662`（`default_location` = `USERPROFILE`，建议改 `RDS_HOME/projects`，待定） |

---

## 10. 落地刀次（建议顺序，每刀独立 commit）

0. **刀 0｜破坏性清理**：按 §8.1 删除全部旧路径与残留；删除 §8.2 所列迁移代码；`project.json` 旧字段整文件重写。此刀之后仓库内不存在任何"兼容旧布局"的分支。
1. **刀 A｜路径与常量**：`ProjectPaths` 单一入口（`.RSmeta/metadata/conn`、`data/`、`scratchpad/mock`），删除 `queries/`、`project_metadata/` 常量；CI 字面量拦截。
2. **刀 B｜缓存域模型**：索引按域拆分 + 载荷统一 `<fp>.sqlite` + 取消 `conn_<id>` 兜底。
3. **刀 C｜`project.json` 收敛**：schema 2 严格模式、删除 `project.db.project_info` 镜像表与 `sync_project_info_to_db`。
4. **刀 D｜示例项目重建（✅ 2026-12-07 已执行，file/table 演示留 D2）**：生成 `<RDS_HOME>/data/示例项目`，`G_conn_sample_*` → 项目连接 `P_conn_sample_sales`，补 file/table 两档演示；普通项目 `create()` 不建连接、不建 `data/`。
5. **刀 E｜自检与清理（一期 dry-run ✅ 2026-12-07；二期 I3 守门 + 删除档 ✅ 2026-12-07；`tmp` / `logs` 保留期 ✅ 2026-12-07）**：I1–I7 启动自检；`RDS_LAYOUT_SELFCHECK=fix` 才是删除档，默认 dry-run，删除清单落 `logs/selfcheck/`。
6. **刀 F｜`RDS_HOME` 归位（✅ 2026-12-07：panic 日志进 `logs/panic/`、旧迁移标记删除）**：`data/keys/`、`data/system/doc-meta/`、`notifications.json`、`logs/panic/`、`extensions/` 删除。

---

## 11. 未决项

| # | 问题 | 影响 |
|---|---|---|
| 1 | ~~新建项目对话框默认位置是否改为 `<RDS_HOME>/projects`~~ **已决（2026-12-07）**：默认改 `<RDS_HOME>/projects`，**已存项目不搬迁**；名册对"不在默认目录下"的项目给一行中性提示（提示不是警告） | 普通项目纳入 home 管辖 |
| 2 | ~~`promoted_from` 语义是否放宽为"项目根相对路径"~~ **已决（2026-12-07）：不放宽**。它是**一字段两义**的过渡列（草稿写 `scratchpad/<rel>`、分发 / 升级写 `global:<id>`），而 `archive.rs::is_scratchpad_source` 用 `starts_with("scratchpad/")` 判定**"归档后删不删源文件"**——放宽取值等于把"删用户文件"的判据变模糊。跨来源的可回溯已由 031 的 `origin_kind`/`origin_ref`（`present/origin_chain.rs` 的来源链）承接，草稿这一跳仍留在 `promoted_from` | 归档登记与来源链 |
| 3 | ~~`scratchpad/meta` 与"用户把草稿放项目根任意位置"是否都纳入草稿箱索引~~ **已核实（2026-12-07 按源码）：都不是问题，问题本身不成立** | 见下方「草稿箱元数据落点（按源码核实）」 |
| 4 | ~~031 回填给历史行写了 `origin_kind = 'scratchpad'`~~ **已决（2026-12-07）：回填改成不写，历史数据清掉**。`promoted_from` 是草稿出处的唯一权威列（`is_scratchpad_source` 与详情页都读它），`describe` 只认 `project` / `global` → 写进去的 `origin_kind='scratchpad'` 永远没人读。031 的回填段已删，老库由 `043_clear_scratchpad_origin.sql` 擦除（`global:%` 那段保留） | 来源链只剩一处权威 |

### 草稿箱元数据落点（按源码核实，2026-12-07）

**扫描范围**：草稿箱只认模块目录 `{project}/scratchpad/`（`store.rs::scan_dir_tree(&self.scratchpad_dir, …)`，深度**不限**，见 `UNBOUNDED_DEPTH`）。
不在 `scratchpad/` 下的文件根本不进草稿树——"用户把草稿放项目根任意位置"**不会、也不该**被索引（这正是"可见模块目录"设计的前提）。
唯一例外是**引用**（`external_references`）：拖入项目外文件只写一条记录、**不动磁盘**，内容不在 `scratchpad/` 下但会出现在面板里。

**元数据落点（不是数据库，是文件系统 JSON）**

| 载体 | 位置 | 内容 |
|---|---|---|
| per-file sidecar（权威） | `{project}/.RSmeta/scratchpad/meta/{相对目录}/{文件名}.meta.json` | `file-meta` 的 `FileMeta`：`bookmarks`（书签 + 便签 label）、`last_connection`、执行元信息；草稿箱专属字段走 `extra`（`scratchpad.bound_connections` / `scratchpad.last_executed_at`） |
| 模块配置 | `{project}/.RSmeta/scratchpad/config.json` | `external_references`（引用清单）；`ScratchpadConfig.file_meta` 是 per-file sidecar 之前的遗留字段——没有任何代码再往里写新条目（保存整个 config 时原样回写旧值），权威是 per-file sidecar |
| 项目内普通文件的书签 | 项目库 `project.db` 的 `file_bookmarks` 表 | 编辑器侧写；草稿箱「书签」分组两处都扫（sidecar + 该表） |
| 项目外文件的书签 | 文件旁 `.{name}.meta.json` | 会话内临时物，不列入任何管理面 |

**为什么集中**：编辑器写书签、草稿箱写连接 / 标签**必须落同一个文件**（`store.rs:32-40` 的注释），否则同一文件出现两个 sidecar 各存一半，而且文件旁的 `.{name}.meta.json` 会污染用户可见的 `scratchpad/` 目录。`.RSmeta/` 已被 watcher 排除，写它不会自激刷新。
**生命周期**：rename / 移动时 sidecar 跟着迁移；文件离开草稿箱（归档 / 移出）就删 sidecar（快照语义，回收站还原不恢复连接预选）。

---

## 12. 执行记录

### 2026-12-07｜刀 0 已落地（未提交）

**磁盘（已删，共约 46 MB）**

- `<RDS_HOME>/data/system/`：`global_metadata/`、`metadata_cache_index.sqlite`、6 个 `global.db.bak-*`
- `<RDS_HOME>/data/`：`.RSmeta/`、`encryption-salt`、`machine-id`、`vault-os-key`
- `<RDS_HOME>/extensions/`
- `A1`：`.RSmeta/{project_metadata,queries,meta}`、`meta/`（29.85 MB）、`mock/`、`.rds/`、3 个 `.RSmeta/*.bak-*`
- `A2`：`.RSmeta/{project_metadata,queries}`、`meta/`
- `clean-test`：`.RSmeta/{project_metadata,queries,meta}`、`meta/`
- `示例项目`：`.RSmeta/project_metadata`、`demo-analysis.duckdb`、`demo-sqlite.db`

**取证**：`D:\data\A1\A1\.rds\data` 与 `config` 已整份拷到 `<RDS_HOME>/tmp/knife0-evidence/`（31 文件 / 3.71 MB），并导出 `A1-fakeroot-connections.json`——其中 4 条全局连接（`G_real_mysql` / `G_real_pg` / `G_real_sqlite` / `G_real_duckdb`）在真数据根里无副本。

**代码（-807 / +15）**

| 文件 | 改动 |
|---|---|
| `crates/paths/src/migrate.rs`、`legacy.rs` | 删除（248 + 48 行） |
| `crates/paths/src/lib.rs` | 去 `mod`/`re-export`、`NEW_LAYOUT_DIRS`、`PREVIOUS_TEMP` / `previous_temp()` |
| `crates/paths/src/tests.rs` | 删 5 个迁移相关测试 |
| `crates/app/src/main.rs` | 删启动期迁移调用块 |
| `crates/scratchpad/src/store.rs` | 删 `.scratchpad/` 迁移、`file_meta`→sidecar 迁移、两个辅助函数、`TRASH_DIR`、1 个测试 |
| `crates/project/src/store.rs` | 删 `migrate_old_structure` / `merge_connections_db` 与 `load()` 旧结构分支 |
| `crates/project/src/service.rs` | `is_valid_project` 只认 `.RSmeta` |
| `crates/workbench/src/services/project_session.rs` | 注释同步 |
| `crates/paths/README.md` | 启动契约改为"不迁移" |

**验证**：`cargo check -p rds-paths -p rds-scratchpad -p rds-project -p rds-app -p rds-workbench -j 2` 全通过（0 warning）；`cargo test -p rds-paths --lib` 12 passed、`cargo test -p rds-scratchpad --lib` 60 passed。

**未做（留给后续刀次）**：`data/samples/` 整目录（等刀 D 生成新示例项目后再删）；`storage/public` 之外的 `Versioned<T>` 与 `project.db.project_info`（刀 C）；`{项目}/meta/connection_metadata` 已删但缓存载入仍指向旧路径（刀 B）。

### 2026-12-07｜刀 A 已落地：`ProjectPaths` 成为唯一路径入口

**新增**

- `crates/paths/src/project.rs`：`ProjectPaths`（`meta_dir` / `project_db` / `project_json` / `analytics_db` / `config_dir` / `settings` / `metadata_dir` / `metadata_conn_dir` / `metadata_index` / `doc_meta_dir` / `cas_dir` / `secrets_dir` / `duckdb_dir` / `duckdb_extensions_dir` / `trash_dir` / `lock_file` / `scratchpad_dir` / `scratchpad_mock_dir` / `resources_dir` / `data_dir`）与全部目录名常量；`ensure_layout()` 只建 `.RSmeta` 骨架 + `scratchpad/mock`，**不**预建 `resources/`、`data/`。
- `paths::ProjectPaths` 在 crate 根重导出（`paths::ProjectPaths`）。

**改（删重复实现）**

| 位置 | 改动 |
|---|---|
| `crates/project/src/store.rs` | `create()` 走 `ensure_layout()`；删 `PROJECT_METADATA_DIR_NAME` 与 `project_metadata_dir` / `connection_metadata_path` / `create_connection_metadata` / `delete_connection_metadata`（第二套"每连接一个 .db"实现，仅测试在用）；配置 / `project.json` / `project.db` 路径改由 `ProjectPaths` 推导 |
| `crates/project/src/lock.rs` | 删本地 `META_DIR=".RSmeta"` 副本，改 `paths::project::{META_DIR_NAME, LOCK_FILE}` |
| `crates/project/src/service.rs` | `ensure_project_meta` / `delete_disk` 走 `ProjectPaths` |
| `crates/scratchpad/src/store.rs` | `META_DIR_NAME` / `META_SUBDIR` / `MODULE_DIR_NAME` / `CONFIG_FILE` 全部指向 `paths::project::*`；`scratchpad_dir` 由 `ProjectPaths` 推导（仍在项目根，用户可见） |
| `crates/store/src/persistence/metadata_cache.rs` | 缓存目录：全局 `data/system/metadata/conn`、项目 `.RSmeta/metadata/conn`（删 `global_metadata/` 与 `meta/connection_metadata/`） |
| `crates/app/src/editor_ports/{meta,session}.rs` | 删 `MODULE_DIR=".RSmeta"` / `LOCAL_DIR` 本地常量；`doc-meta` 走 `ProjectPaths::doc_meta_dir()`，项目外落 `data/system/doc-meta`；`project.json` 走 `ProjectPaths::project_json()` |
| `crates/engine/src/analysis/persistent.rs` | `analytics.duckdb` 走 `ProjectPaths::analytics_db()` |
| `crates/connection_dialog/src/services/connection_service/{network,runtime}.rs` | 4 处 `pp/.RSmeta/project.db` 改 `ProjectPaths::project_db()` |
| `crates/connection_dialog/src/services/workspace_loader.rs` | `is_project_root` 改判 `ProjectPaths::meta_dir().is_dir()`（删大小写扫描） |

**验证**：`cargo check --workspace -j 2` 通过（0 error / 0 warning）；`cargo test -p rds-paths --lib` 14 passed、`cargo test -p rds-project --lib` 70 passed、`cargo test -p rds-scratchpad --lib` 60 passed。

**顺手修掉的**：`crates/app/src/editor_ports/exec.rs` 未使用的 `Ordering` 导入；`test_project_store_create` 改为唯一临时目录（Windows 上旧 duckdb 文件被映射导致删不掉、断言误判）。

### 2026-12-07｜刀 B 已落地：缓存按域落盘，索引与载荷同域

**形态（`crates/store/src/persistence/metadata_cache_index.rs` 整份重写）**

- `CacheDomain`（`Global` / `Project`）+ `CacheScope`：
  - `CacheDomain::global()` → `<RDS_HOME>/data/system/metadata`
  - `CacheDomain::project(root)` → `<project>/.RSmeta/metadata`
  - `payload_dir()` = `<域>/conn`、`index_path()` = `<域>/index.sqlite`
- 索引表改名 `cache_index`（`fingerprint, description, ref_conn_ids, last_used_at, created_at`），
  **删掉恒为空的 `project_path` 列**；域隔离由"索引在哪个目录"保证，不再靠一列数据自证。
- 生命周期按"域"收口：
  - 登记：缓存**首次打开**时在 `build_metadata_path` 里就地 `record(&domain, fp, conn_id, canonical)`
    （只有那里同时知道域与身份；注册表只有 `conn_id`，拿不到项目根）。
  - 释放：`release(conn_id)` 只推进程内队列，下一次打开任一域索引时 `flush_pending` 统一摘除引用。
- `list` / `orphans` / `prune_orphans` / `list_orphan_cache_entries` / `cleanup_orphan_cache_files`
  全部改为接收 `&CacheDomain`；`OrphanCacheEntry.file_path` 改为非 Option（同域必然可定位）。

**载荷命名统一**

| 之前 | 现在 |
|---|---|
| 指纹命中 `meta_<fp>.sqlite` | `<fp>.sqlite` |
| 未命中回退 `conn_<safe_id>.sqlite` | `local-<FNV-1a64 conn_id>.sqlite` |
| 全局 `<RDS_HOME>/data/system/global_metadata/` | `<RDS_HOME>/data/system/metadata/conn/` |
| 项目 `<project>/meta/connection_metadata/`（污染项目根） | `<project>/.RSmeta/metadata/conn/` |

**删除（不迁移、不留兼容口）**

- `MetadataCacheManager::legacy_cache_path()` / `copy_legacy_cache_if_absent()` 及 `open()` 里的调用
  （旧 `conn_*.sqlite` 按需 copy 逻辑整块退场）与 `sanitize_conn_id_for_filename()`。
- 单测 `legacy_cache_is_copied_to_fingerprint_path_on_first_open` 整块删除。
- `register_identity` 里的索引登记调用（登记已下移到缓存打开点）。
- `global_paths::get_global_metadata_dir()`（`data/metadata/global/`，"第四套位置"，无调用方）
  及其在 `engine::migration` 的重导出；`GlobalDatabaseManager::new` 不再预建 `system/global_metadata`。

**改**

| 位置 | 改动 |
|---|---|
| `crates/store/src/persistence/metadata_cache.rs` | `build_metadata_path` 走 `CacheDomain` + `<fp>.sqlite` + 就地登记索引；新增 `fallback_fingerprint`；模块头注释重写 |
| `crates/store/src/persistence/metadata_identity.rs` | `cache_file_name(fp)` → `{fp}.sqlite`（断言同步） |
| `crates/store/src/persistence/metadata_identity_registry.rs` | 注释重写；`unregister_identity` 只排队释放 |
| `crates/store/src/persistence/mod.rs` | 重导出改为 `CacheDomain` + 按域名（`cleanup_orphan_cache_files` 等），删 `index_path` |
| `crates/workbench/src/components/cache_dialog.rs` | 孤儿列表按域采集（全局 + 当前项目）、清理按域执行；"无法定位"分支随 `file_path` 非 Option 消失 |

**验证**：`cargo check --workspace -j 2` 通过（0 error / 0 warning）；`cargo test -p rds-store --lib` 210 passed / 2 ignored。

### 2026-12-07｜刀 C 已落地：`project.json` schema 2，删除镜像表与版本概念

**`project.json`（新类型 `models::ProjectFile`）**

- 只写四项 + 结构版本：`{"schema":2,"id","name","display_name","description"}`；
- `#[serde(deny_unknown_fields)]`：旧文件里的 `path` / `status` / `version_count` 直接反序列化失败，
  不静默忽略、不写回"看似正常"的新文件（旧布局一律删除重建）；
- `schema != 2` → 中文明确报错：「旧布局不做迁移，请删除旧项目后重建」；
- `ProjectInfo` 收敛为 `{id, name, display_name, description, path}`：`version_count`、`created_by`、
  `status`、`created_at` / `updated_at` / `last_opened_at` 全部移出（它们是名册事实，项目文件不存）。

**名册补 `display_name`**

| 位置 | 改动 |
|---|---|
| `store/migrations/global/046_add_project_display_name.sql` | `ALTER TABLE project_info ADD COLUMN display_name TEXT` |
| `global_db.rs` | 7 条 `project_info` SELECT 追加 `display_name`（索引 10，空串归一为 `None`）；`ProjectInfoRecord` 加字段；新增 `set_project_display_name(id, Option<&str>)` |

**删除（不迁移）**

| 位置 | 改动 |
|---|---|
| `project_meta/042_drop_project_mirror.sql` | `DROP TABLE IF EXISTS project`（项目库不再有项目自身镜像表） |
| `project/src/store.rs` | 删 `sync_project_info_to_db` / `load_project_info_from_db`；`load()` 只认 `.RSmeta/project.json`，缺文件即报错（`project.db` 不再兜底） |
| `project/src/models.rs` | 删 `Version` / `Versioned<T>` / `VersionInfo` / `calculate_checksum` / `ConnectionRef` / `QueryRef` / `Project::{connections, queries, add_connection, add_query, touch}` |
| `project/src/service.rs` | 删 `status_key`；打开时不再为"最后打开时间"改写项目文件（名册 `open_project_by_path` 负责）；`relocate` 只改名册、保留原 `status`；`set_archived` 从名册回填 `name` / `description`（原实现会把备注冲成空串） |

**验证**：`cargo check --workspace -j 2` 通过（0 error / 0 warning）；`cargo test -p rds-project --lib` 72 passed、`-p rds-store --lib` 210 passed / 2 ignored、`-p rds-engine --lib` 429 passed。`test_dual_layer_assembled` 断言反转为「`project` 表必须不存在、`connections` 表必须在」。

### 2026-12-07｜刀 D 已落地：示例项目搬到 `<RDS_HOME>/data/示例项目`，示例库改项目连接

**落点**

| 位置 | 改动 |
|---|---|
| `project/src/ui/dialogs.rs::sample_project_dir` | `data/samples/示例项目`（旧：`get_system_dir().parent()/samples`）→ `paths::data_dir().join("示例项目")`，即 `<RDS_HOME>/data/示例项目`；删掉 `get_system_dir()` 回退分支 |
| `project/src/service.rs::SAMPLE_SQLITE_FILE` | `sample.sqlite` → `sales.sqlite`（`data/sales.sqlite`） |

**只留一个可连的示例库，且是项目连接**

- `SAMPLE_DUCKDB_FILE` / `SAMPLE_DUCKDB_SQL` / `SAMPLE_DUCKDB_CONN` 全部删除：示例项目不再预置 DuckDB 业务库；
- `SAMPLE_SQLITE_CONN`：`G_conn_sample_sqlite` → `P_conn_sample_sales`；
- `ensure_sample_connections` 改走 `ProjectDatabaseManager::open(root, 2)` + `ProjectConnectionStore::create_connection`，
  落 `<project>/.RSmeta/project.db` 的 `connections` 表（`get_connection` 先探一次，幂等）；
- 不再调用 `save_global_connection`：全局连接列表里不再出现任何示例条目；
- 开箱草稿文案同步（只提 `data/sales.sqlite`，且从"全局连接"改为"项目连接"）。

**磁盘清理（本机 dev 实例）**

| 对象 | 处置 |
|---|---|
| `<RDS_HOME>/data/samples/`（含 `示例项目/`、`demo-en-analysis.duckdb`、`demo-en-sqlite.db`，5.18 MB） | 整目录删除 |
| 名册 `project_info` 里指向 `data\samples\示例项目` 的那一行（id `40b1e081-…`） | 删除；下次点"从示例项目开始"按新路径重建 |

**未做（留刀 D2）**：`resources/` 归档文件演示（草稿箱→归档，`promoted_from`）与 `analytics_table` 演示表
——两者都要落 `analytics_resource` 的登记通路，与"新建项目不预建 `resources/`"的口径一起验，单独一刀更安全。

刀 D2 的两个前置约束（已核实，不解决不要在 `project` crate 里硬做）：

1. **依赖方向**：`project` 目前只依赖 `engine` / `paths` / `shared` / `workbench_shell`，
   而归档入口在 `analytics_resource`（`ArchiveService` + `AnalyticsResourceStore`）。
   在 `project` 里调它等于让"项目"反向依赖"分析归档"，与 `scratchpad → analytics_resource` 的既定方向相悖；
   落点应是 `workbench`（示例项目的开箱内容属产品行为）或 `analytics_resource` 自己提供 seed 入口。
2. **DuckDB 单句柄**：表档归档要 `Arc<ProjectDuckdbConnection>` 去读源表，而 Windows 上
   `analytics.duckdb` 同一 PID 只允许一个句柄（`ProjectDuckdbConnection::new` 的注释已写明生产不要走它）。
   `prepare_sample_project` 跑在"项目尚未打开"的时刻，此时另开句柄有 `File is already open` 风险；
   要么改成"项目打开后首跑一次种子"，要么由已持句柄的一方发起。

**验证**：`cargo check -p rds-project -j 2` 通过（0 error / 0 warning）；删除后 `data/samples` 不存在，名册仅剩 A1 / A2 / clean-test 三条。

> 2026-12-07 复查：`data/samples/示例项目` 又出现了（`demo-sqlite.db`、`data/sample.sqlite` 均为 **0 字节**）——
> 是仍在运行的旧映像按老代码路径建的空壳，不是新代码行为。已删除；重启到新 exe 后不会再生成。

### 2026-12-07｜刀 A1 已落地：关闭项目后中央 tab 落回项目列表

**问题**：关项目后 `active_ix` 仍指着编辑器面板。dock 渲染遇到"选中面板不可见"会回退到首个可见面板
（`vendor/gpui-base/src/dock/tab_group.rs` 的 `active_panel()`），所以画面看着正常，但布局状态回写后
下次启动仍停在空白编辑器，用户要再点一次才回到项目列表。

**约束**：`on_closed` 的签名是 `HostAction = Rc<dyn Fn(&mut App)>`——回调发生在主窗口 update 期间，
拿不到 `&mut Window`，而 `DockArea::select_panel` 必须带 window。

**做法**：不动 `HostAction` 签名，改「置位 + 下一次 render 用 `cx.defer_in` 落位」，
与属性面板 / 配置中心 / 搜索面板同一模式。

| 文件 | 改动 |
|---|---|
| `workbench/src/view/mod.rs` | 新增 `focus_picker_pending: bool` |
| `workbench/src/view/lifecycle.rs` | 构造时初始化为 `false` |
| `workbench/src/view/workspace.rs` | `request_picker_focus` / `apply_pending_picker_focus`（`PanelId::from(picker.entity_id())`） |
| `workbench/src/view/render.rs` | `init_workspace` 之后按需 `defer_in` 切 panel |
| `workbench/src/components/project_host.rs` | `on_closed` 里置位 |

**验证**：`cargo check -p rds-workbench -j 2` 通过。UI 级实机验证待用户重启新 exe 后确认
（`rds-workbench` 的 `--lib` 测试在本机因栈溢出跑不了，该刀只有编译级证据）。

### 2026-12-07｜刀 E 一期已落地：启动自检 dry-run（只扫只报）

**档位**：§7 定义违例处理是「启动时直接删除」；本轮先落**报告档**——`selfcheck` 模块内不存在任何
删除 / 移动 / 写入路径，命中项只产 `Finding` 并写 WARN。真机上跑一段确认无误报，再开删除开关（刀 E 二期）。

| 文件 | 改动 |
|---|---|
| `paths/src/selfcheck.rs` | `scan_home` / `scan_project`；规则 I1 / I2 / I4 / I5，`Action::{Delete, MoveToOwningDomain, RefuseStart}` |
| `paths/src/lib.rs` | 导出 `selfcheck` |
| `app/src/main.rs` | `ensure_dirs()` 之后跑一次，逐条经 `logging::startup::record` 进日志 |

**口径修正（实现时发现）**：I5「`data/` 根下无散文件」只适用于**数据根**。项目自己的 `data/`
就是放数据文件的地方（示例项目的 `data/sales.sqlite` 在此），故 `scan_project` 不扫 `data/`——
否则示例项目会被自己误报。

**真机只读扫描（`<RDS_HOME> = .rds`）**：命中仅 `data/samples/`（旧示例目录空壳，已删）；
`data/` 根无散文件、无 `extensions/`、无 `data/.RSmeta`；唯一的项目根 `data/示例项目` 除
`.RSmeta/project_metadata/`（空目录，已删）外全部合规。

**未做（留刀 E 二期 / 刀 F）**：I1 / I5 的删除开关；I2 的自动归位；I3 的 CI `rg` 拦截；
I4 的「拒绝启动 + 修复命令」（当前只写 WARN）；`tmp` 清理策略。

### 2026-12-07｜刀 F 已落地：`logs/panic/` 归位 + 旧迁移标记退场

**实况核对（`<RDS_HOME> = .rds`）**：`notifications.json`、`data/keys/`、`data/system/doc-meta/`
在磁盘与代码里都已不存在（凭据在 `data/system/secrets/`，文档元数据在项目 `.RSmeta/doc-meta/`），
故刀 F 的清单只剩两项真的要做。

| 对象 | 处置 |
|---|---|
| `logs/` 根下 47 个 `panic-*.log` | 移入 `logs/panic/`（`logs/` 根只留按天滚动的 `app.YYYY-MM-DD`） |
| `<RDS_HOME>/.migrated-from-legacy`（4327 B，刀 0 后已无代码读写） | 删除 |

**代码**

| 文件 | 改动 |
|---|---|
| `app/src/main.rs::install_panic_logger` | 落点 `logs/` → `logs/panic/`，注释写明为何单独一层 |
| `paths/src/selfcheck.rs` | 新增两条 I1 检查：旧迁移标记、`logs/` 根下的 `panic-*.log`（后者建议归位而非删除） |

**验证**：`cargo test -p rds-paths --lib` 20 passed / 0 failed（新增
`legacy_marker_and_panic_logs_are_reported`）；`cargo test` 后真机扫描预期零命中
（`data/samples` / `extensions` / `data/.RSmeta` / 标记 / `logs` 根 panic 全部已清）。

### 2026-12-07｜刀 E 二期：I3 守门落地 + 修复档接上删除

一期的遗留是「删除开关还没接」。落的时候先试过"移入隔离区"，用户拍板要按 §8.1 字面意思**直接删**：
留着只会让目录继续变质，而"先搬到某个地方等以后清"最后就是没人清。所以 `fix` 档删就删，
但**删了留账**——清单写 `<RDS_HOME>/logs/selfcheck/deleted-<时间戳>.log`，出问题能说清谁在什么时候删了什么。

**I3 从「CI 里 grep」改成 Rust 守门**

| 文件 | 改动 |
|---|---|
| `crates/ui_guard/tests/layout_guard.rs`（新增） | 扫 `crates/**/src/**/*.rs`，拦「已退场目录名被重新拼出来」：`join("project_metadata")` / `join("connection_metadata")` / `join(".migrated-from-legacy")` / `join("samples")` |

复用现有 `ui_guard` job（不编 DuckDB、2.8s 跑完）。两处口径细节：

- **只认拼接路径的写法**（`join("…")`）。第一版匹配裸字符串，立刻命中
  `store/src/migration/manager.rs:41` 的 `MigrationType::ConnectionMetadata => "connection_metadata"`——
  那是 include_dir 嵌入的**迁移包**目录名（`metadata_cache` 用它迁移每连接缓存库），
  不是运行期路径。按裸字符串守会把合法代码判成违规。
- 文件内出现 `#[cfg(test)]` 之后整体跳过（本仓测试都在文件尾内联模块，测试里拼旧名字写负数断言是合法的）；
  豁免名单只有 `paths/src/selfcheck.rs`（规则定义处），并用 `only_the_rule_table_is_exempt` 锁住。

**执行档**

| 文件 | 改动 |
|---|---|
| `paths/src/selfcheck.rs` | `Action` 改 `{Delete, Relocate, Manual, RefuseStart}`，`Finding.relocate_to`；`.rds/` 与 `demo-*` 落 `Manual`，I2 域隔离落 `Manual` |
| `paths/src/selfcheck_fix.rs`（新增） | `Mode::{Off, DryRun, Fix}` 读 `RDS_LAYOUT_SELFCHECK`；`apply()` 删 `Delete` 项（符号链接只删链接本身）、归位 `Relocate` 项（panic 日志 → `logs/panic/`）、写删除账本 |
| `app/src/main.rs::run_layout_selfcheck` | 按档位分流；默认 dry-run 行为与一期完全一致 |

**硬红线**（`refusal_reason`）：数据根本身、数据根的上级目录、文件系统根、项目回收站内的路径一律拒绝；
删除失败记 ERROR 不静默；归位目标已有同名文件时不覆盖。

**验证**：`cargo test -p rds-paths` 25 passed（新增 5：删除 + 账本、`Manual` 不动、数据根自保护、
panic 归位、档位解析）；`cargo test -p rds-ui-guard` 9 passed（新增 3 + 常量守门口径修订 1）；
`cargo check --workspace -j 2` / `cargo build -p rds-app -j 2` 通过。

### 2026-12-07｜刀 D2 已落地：示例项目的两条来源演示（文件 ← 草稿箱，表 ← 分析库）

刀 D 留的两个前置约束按用户「项目打开后首跑一次种子，由 workbench 或 analytics_resource 发起」落地，
两处都在 `workbench` 里解开：

1. **依赖方向**：种子放 `crates/workbench/src/services/sample_seed.rs`（`workbench` 本来就同时依赖
   `project` 与 `analytics_resource`），`project` 对 `analytics_resource` 的依赖一条没加；
2. **DuckDB 单句柄**：种子的落点是 `project_host::build_host` 的 `on_opened`——**项目已打开**、
   但还没为它建联邦会话（`analysis_bases::sync` 只发布路径，不 ATTACH），所以此时按次开关项目分析库是安全的。
   调用位置在 `refresh_after_open` 与资产面板刷新**之前**，面板第一次取数就能看到货。

**落点**

| 位置 | 改动 |
|---|---|
| `workbench/src/services/sample_seed.rs`（新增） | `seed_if_sample(Option<&Path>)`：`is_sample_project`（`<RDS_HOME>/data/示例项目`，两侧 canonicalize）守门 → 幂等（按显示名查 `analytics_resources` 存活行）→ 文件档 + 表档 |
| `workbench/src/services/mod.rs` | 挂 `pub mod sample_seed;` |
| `workbench/src/components/project_host.rs` | `on_opened` 开头调 `sample_seed::seed_if_sample(root)`（打开 / 切换项目都会走到） |

**两条演示各自的口径**

- 文件档：先写草稿 `scratchpad/示例-区域销售汇总.md`，再经 `ArchiveService::archive`（`File` + `Copy`，
  `promoted_from = scratchpad/…`）落 `resources/示例/示例-区域销售汇总.md` + 登记行。
  **草稿会被归档消费掉**（`service/archive.rs:262` 的口径：来源是 scratchpad 才删，本地文件不动）——
  演示里写的就是这条，不假装"草稿箱还留一份工作副本"。
- 表档：同一个 `ProjectDatabaseManager` 上建 `main.demo_region_sales`（6 个区域 × 订单数 / 金额），
  出了作用域再调 `archive_table_at`（它自己要开一个 manager，手上有写连接时会报"已被占用"），
  `consume_source = false` 所以源表留在分析库，SQL 里仍能查。

**验证**（`cargo test -p rds-workbench --lib sample_seed`，4 passed）：

| 用例 | 断言 |
|---|---|
| `the_sample_project_gets_both_assets_and_stays_idempotent` | 真建项目 → 种子 → `resources/示例/示例-区域销售汇总.md` 在、草稿已被消费、表档登记行 `row_count=6 / column_count=3`、两档各一条存活资产；**再跑一遍不新增** |
| `a_self_made_project_is_not_seeded` | 自建目录不被判定成示例项目 |
| `seed_table_sql_creates_the_declared_table` | 演示表 SQL 是建表语句且六个区域齐全 |
| `draft_and_archive_paths_are_distinct` | 草稿与归档两条路径不同域 |

用例把数据根钉到 `temp_dir()/rds_seed_e2e_<pid>`（`paths::pin_root`）再建项目：开发机上常带 `RDS_HOME`，
不钉会往用户的真实 `<RDS_HOME>/data/示例项目` 上写。

### 2026-12-07｜刀 E 二期收口：I6 tmp 残留 + I4 拒绝档真正接线

刀 E 二期此前只差两件：`tmp/` 没人管、I4 的 `RefuseStart` 只打日志不拦任何东西。两件都在此收口。

**I6：`tmp/` 残留按年龄判废**

| 点 | 内容 |
|---|---|
| 判据 | `paths::selfcheck::scan_tmp_stale(tmp, now, max_age)`：只看 `tmp/` 第一层条目的 mtime，不递归、不看内容、读不到 mtime 的一律不碰（判不了年龄的东西当"可能还在用"） |
| 阈值 | `TMP_MAX_AGE_DAYS = 7`。不选"每次启动清空"：`tmp/` 里也有正在用的东西（导出中间文件、构建临时目录、测试数据根），按年龄比按"是否本次会话创建"安全 |
| 动作 | `Action::Delete`，因此只有 `RDS_LAYOUT_SELFCHECK=fix` 才真删，清单照旧落 `logs/selfcheck/deleted-<时间戳>.log` |
| 可测性 | `now` 由调用方注入（std 改不了 mtime，只能投影时间），`scan_home` 内部传 `SystemTime::now()` |

**I4：从"只会打日志"变成"真的不接管"**

原状：`scan_project` 产出 `RefuseStart`，`apply()` 把它丢进 `untouched`，日志写"将拒绝启动"，
**没有任何代码拒绝任何东西**。真漏洞是 `workbench/src/services/project_session.rs::from_env`：
它只判 `is_dir()`，`RDS_PROJECT_PATH` 指到 `<RDS_HOME>` 时会把数据根当项目接管（在数据根上建项目锁）。

| 落点 | 改动 |
|---|---|
| `paths::selfcheck::looks_like_data_root(dir)`（新增） | 判据：`config/settings.json` **且** `data/system/global.db` **且** **没有** `.RSmeta`。三条同时成立才判——用户可能把 `RDS_HOME/data` 当备份拷进项目里，单条就拒绝会把他自己的项目判死 |
| `selfcheck::scan_project` 的 I4 | 用同一判据分两档：三条成立 → `RefuseStart`；单条命中 → `Manual`（只报不动） |
| `workbench::project_session::from_env` | 三道门：目录存在 → 不是数据根 → `is_valid_project`（有 `.RSmeta`）。数据根命中时打 ERROR + 修复命令（删掉该环境变量 / 改指具体项目）并返回 `None` |
| `project::service::open` | 数据根命中时直接给一句人能看懂的话（"这是数据根（RDS_HOME），不是项目目录"，并指出 `<RDS_HOME>/projects`），不再只落到"缺少 .RSmeta" |
| `app::run_layout_selfcheck` | 逐条打 `[自检·拒绝]` ERROR + 汇总（`共 N 项数据根误用，已拒绝接管（应用仍可正常启动）`），dry-run / fix 两档都打 |

**口径**：I4 的"拒绝启动"落成**"拒绝把它当项目接管、退回欢迎页"**，不是"进程退出"。
理由：能进欢迎页，用户就能自己挑正确的项目；把整个应用拒绝在外，只会让人以为软件坏了。

**验证**：`cargo test -p rds-paths --lib` 27 passed（新增 `a_single_data_root_trait_is_not_refused`、
`stale_tmp_is_reported_by_age`，`root_misuse_is_refused` 补成"三特征齐 + 两条都 `RefuseStart`"）；
`cargo test -p rds-project -p rds-ui-guard` 74 + 18 passed；`cargo check -p rds-paths -p rds-project -p rds-workbench` Finished。

### 2026-12-07｜刀 E 收尾：`logs` 保留期（I7）+ 名册位置提示

**I7：`logs/` 保留期**

| 点 | 内容 |
|---|---|
| 判据 | `paths::selfcheck::scan_logs_stale(logs, now, app_max_age, panic_max_age)`：只收文件、不递归别的子目录 |
| 两档 | 普通日志 `LOG_MAX_AGE_DAYS=30`；崩溃栈 `PANIC_LOG_MAX_AGE_DAYS=90`（事后唯一证据，留更久） |
| 例外 | `logs/selfcheck/deleted-*.log` 是删除账本，**永不被这条规则收走**（只扫 `logs/` 第一层文件与 `logs/panic/` 文件） |
| 动作 | `Delete`，同样只在 `RDS_LAYOUT_SELFCHECK=fix` 才执行 |

**名册位置提示（未决项 1 的落法）**

默认父目录已改成 `<RDS_HOME>/projects`，但**已存项目不搬迁**（搬动会让名册里的路径失效）。
所以只在名册卡片上加一行中性提示，让人一眼看懂"为什么这个项目不在 projects 里"。

| 点 | 内容 |
|---|---|
| 判据 | `ProjectSummary.outside_projects_dir`（`service.rs::outside_default_dir`）：`path.starts_with(projects_dir())` 为假、且不是内置示例项目 |
| 为什么排除示例项目 | 示例项目按设计就在 `<RDS_HOME>/data/示例项目`，不排除的话那张卡会永远挂着提示 |
| 示例项目路径收敛 | 新增 `project::service::sample_project_dir()` / `SAMPLE_PROJECT_DIR_NAME`；`ui/dialogs.rs` 的薄封装改为调用它，`workbench::sample_seed::is_sample_project` 也不再自己拼字面量 |
| 展示 | 卡片一行 muted 文案「ⓘ 不在默认项目目录（projects）下」，**不是警告色**；`tr()` 键已登记 zh/en |

**验证**：`cargo test -p rds-paths --lib` 29 passed（新增 `stale_logs_follow_the_retention_policy`、
`scan_home_wires_the_new_rules`）；`cargo test -p rds-project -p rds-shared --lib` 75 + 91 passed
（新增 `outside_default_dir_separates_projects_sample_and_elsewhere`）；
`cargo test -p rds-workbench --lib sample_seed` 4 passed；`cargo check -p rds-workbench -p rds-app` Finished。

### 2026-12-07｜草稿来源只留一处权威（未决项 4 收口）+ 释放文件夹深度限制

**031 不再回填草稿出处**

| 点 | 内容 |
|---|---|
| 删掉 | `031_analytics_table_payload.sql` 里 `promoted_from LIKE 'scratchpad/%'` → `origin_kind='scratchpad'` 那段（`global:%` → `global` 那段保留） |
| 为什么 | `promoted_from` 已是草稿出处的唯一权威（`archive::is_scratchpad_source` 决定归档后删不删源文件、详情页「来源草稿」也读它）；`model/origin.rs::describe` 只认 `project` / `global`，`origin_kind='scratchpad'` 是没人读的悬空数据 |
| 老库 | 新增 `043_clear_scratchpad_origin.sql`：`UPDATE analytics_resources SET origin_kind=NULL, origin_ref=NULL WHERE origin_kind='scratchpad'`（`promoted_from` 不动）。迁移靠 `include_dir!` + 文件名排序自动发现，加文件即生效 |
| 为什么 031 改就地还要 043 | 031 在既有库上已执行过，改它对老库没有任何作用——**改 031 只影响新库，043 负责老库** |

**释放文件夹深度限制**

原状 `MAX_DEPTH = 4` 被用在两处，性质完全不同：

| 用途 | 原行为 | 结论 |
|---|---|---|
| `list_local_entries(depth)` 的 `max_depth` | 懒加载粒度（`0` = 只列一层，面板展开再取） | **不是限制**，保留语义，只是改用 `UNBOUNDED_DEPTH` 表达"整棵树" |
| `copy_dir_contents(depth)` 的递归闸 | 复制文件夹超过 4 层 → 第 5 层起**静默不复制**，复制体是半截的 | **真 bug**，直接删掉深度参数 |

其余两个硬编码上限一并放开：`jobs::FLAT_LIST_MAX_DEPTH`（原 32，Quick Open 扁平清单）、
`workbench::resource_host` 的 `list_local_entries(4)`（原 4，归档对话框的草稿候选——第 5 层起的草稿
在选择器里**根本看不见**）。

**为什么不担心失控**：`scan_dir_tree` / `copy_dir_contents` 都**不跟随符号链接**（`DirEntry::file_type`
不 follow：链接目录既不进树也不递归），所以不存在环；其余"深"只可能是用户自己一层层建的目录，那是要展示的内容。
条目数仍由 `flatten_files` 的 `limit` 截断，且会把「没全列」回传（不当成「就这么多」）。

**验证**：`cargo test -p rds-scratchpad --lib` 61 passed（新增 `copy_entry_keeps_content_below_four_levels`：
手写 7 层嵌套复制后最深层文件仍在）；`cargo check -p rds-scratchpad -p rds-workbench -j 2` Finished；
043 的 SQL 用内存 SQLite 跑过（草稿行清空、`global` 行与 `promoted_from` 原样）。