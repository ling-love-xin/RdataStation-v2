# 资产库（M6 `analytics_resource`）Schema 架构与数据流 · 2026-12-28

> 对象：`crates/analytics_resource` 及其落在 `project.db` / `global.db` / 文件系统的全部持久面。
> 快照：`main` @ `310d481e`。证据：迁移 SQL（`crates/store/migrations/{project_meta,global}/`）+ 源码。
> 配套：审计见 `analytics-resource-module-audit-2026-12-28.md`；版本模型裁决见 `table-asset-snapshot-design.md` / `file-asset-cas-design.md`。

## 1. 一句话

资产库把「存档」拆成三层：**登记（SQLite 行）→ 版本（每版一行）→ 本体（文件 / 表快照 / CAS 对象）**。
同一模块在**两个存储域**各有一份同构 schema（项目库 / 全局库），本体一律落在文件系统，SQLite 只存指针。

## 2. 存储域与本体落点

| 域 | SQLite | 本体 | 说明 |
| --- | --- | --- | --- |
| 项目 | `{项目}/.RSmeta/project.db` | `{项目}/resources/<rel>`（文件型 copy）<br>`{项目}/.RSmeta/analytics.duckdb` 的 `rds_archive.arc_*`（表型快照）<br>`{项目}/.RSmeta/cas/{manifests,blobs,staging}`（文件 CAS） | 拷走项目目录即带走资产，不依赖系统目录 |
| 全局 | `{系统}/global.db` | `{系统}/cas/tables/<hh>/<sha>.parquet`（表型快照）<br>`{系统}/cas/{manifests,blobs}`（文件 CAS）<br>`{系统}/resources/<rel>`（文件型当前物化） | 跨项目共享；`{系统}/analytics.duckdb` 的 `rds_global` 已退役，只剩存量 |

三处「本体」都不进 SQLite；SQLite 里只留可重建的指针（相对路径 / 物理表名 / sha256）。

## 3. Schema 总览

### 3.1 项目库（15 张表）

```
analytics_resources ──1:N── analytics_resource_versions      (JSON 快照，每版一行)
        │            ──1:N── file_asset_versions             (CAS：manifest_id → 内容)
        │            ──1:N── table_asset_versions            (表：snapshot_id → 快照)
        │            ──1:N── analytics_resource_events        (履历，无外键)
        │            ──1:1── analytics_resource_assertions    (业务断言)
        │            ──1:1── analytics_resource_lifecycle     (效力)
        │            ──N:M── analytics_folders (via analytics_resource_folder)
        │            ──N:M── 全局 tags (via analytics_resource_tags，跨库无外键)
        │            ──1:N── analytics_resource_refs          (谱系 from/to)
table_asset_versions ──N:1── table_snapshots ──N:1── table_manifests
        │
        └── table_checkout_leases (active 唯一)
analytics_resource_checkouts  (取回凭据，dest_path 主键)
checkout_leases               (文件取回租约，active 唯一 per asset+scope)
analytics_tags                (存量：定义已上移全局 tags，仅迁移读取)
analytics_recycle_bin         (存量 v1：当前回收站 = deleted_at 软删，本表不再写入)
```

| 表 | 作用 | 关键列 / 约束 |
| --- | --- | --- |
| `analytics_resources` | **登记 + head**：一条资产一行，`version` 即当前 head | `id` PK；`kind ∈ (file, analysis, table_ref)`；`analytics_table` 非空即表型；`file_rel_path` 有「存活行唯一」部分索引；`scope`、`content_hash`、`payload_mode ∈ (copy, reference)` |
| `analytics_resource_versions` | **资源快照**：每版整行 JSON，供回滚/履历 | `UNIQUE(resource_id, version)`，外键→`analytics_resources` |
| `file_asset_versions` | **文件内容指针**：本版由哪份 manifest 组成 | `PK(resource_id, version)`；`manifest_id`、`content_hash`、`meta_hash`、`content_pruned`；外键 CASCADE |
| `table_manifests` | 表逻辑内容（schema + 数据指纹） | `manifest_id` PK（内容寻址：schema_hash + data_fingerprint + 行列数） |
| `table_snapshots` | 表的物理实例 | `snapshot_id` PK；`instance ∈ (project, global)`；`physical_schema/table` 是定位键；`storage ∈ (table, parquet)`（parquet 时 physical_table=sha256）；`state ∈ (live, missing)`；`gc_candidate_at`；`UNIQUE(physical_schema, physical_table)` |
| `table_asset_versions` | 表资产版本链 | `PK(asset_id, version)`；`snapshot_id`、`manifest_id`、`parent_version`；外键到 `analytics_resources` / `table_snapshots` / `table_manifests` |
| `table_checkout_leases` | 表检出工作表租约 | `state ∈ (active, consumed, abandoned)`；`active` 时**同资产唯一** + **同工作表唯一** |
| `checkout_leases` | 文件检出租约 | `base_scope ∈ (project, global)`；`active` 时 `(resource_id, base_scope)` 唯一；**无外键**（允许 `global:<name>`） |
| `analytics_resource_checkouts` | 文件取回凭据（路径 → 来源版本） | `dest_path` PK；`consumed_version` 记录"凭此再归档生成了 vN" |
| `analytics_resource_events` | 履历（归档/改名/取回/还原…） | 无外键；硬删资源后仍留；`(resource_id, occurred_at DESC, id DESC)` 索引 |
| `analytics_resource_assertions` | 业务断言（口径/假设/时间窗/结论） | `resource_id` PK；`semantic_hash` |
| `analytics_resource_lifecycle` | 效力（draft / valid_until / superseded_by） | `resource_id` PK |
| `analytics_resource_refs` | 谱系（派生 / 取代 / 分发 / 引用） | `rel_type` 用字符串，新增种类不改表 |
| `analytics_folders` / `analytics_resource_folder` | 分组（层级 + 多对多） | `sort_order` |
| `analytics_resource_tags` | 资源↔标签（**标签定义在全局 `tags`**） | 024 去掉了指向项目 `analytics_tags` 的外键 |
| `analytics_tags`（存量） | v1 标签定义 | 只被 `store/tag.rs` 的一次性上移迁移读 |
| `analytics_recycle_bin`（存量） | v1 回收站快照 | 当前无写入；永久删除只清历史残留行 |

### 3.2 全局库（11 张表）

与项目库**镜像同构**，差异只在语义：

| 表 | 与项目库的差异 |
| --- | --- |
| `analytics_resources` | 只存 `scope='global'` 的行；**一条活跃登记行一个 `asset_id`**（不再"一版一行"）；`file_rel_path` 在全局表示"分发到项目时重建为文件的目标名" |
| `analytics_resource_versions` | 全局独立版本链（升级/分发各自接续） |
| `file_asset_versions` | 全局文件版本索引（字节在 `{系统}/cas`）；`content_hash` 有索引 |
| `global_checkout_leases` | 全局文件取回：`(resource_name, project_root)` 活跃唯一 |
| `asset_forks`（文件） | 按名字记父子：`parent_name/parent_version → child_name/child_version` |
| `table_asset_forks`（表） | 按 `asset_id` 记父子；fork 的 v1 **零复制引用父版快照** |
| `global_publish_links` | 发布链：全局版本来自哪条项目资产 / 哪一版（项目删了仍可追溯） |
| `analytics_resource_dispatch` | **分发回执**：`(global_id, project_root, target_name)` 唯一，重复分发累加 `dispatch_count` |
| `analytics_global_refs` | **引用 pin**：`global_asset_id + global_version`；`released_at IS NULL` 才阻止裁剪/删除 |
| `table_manifests` / `table_snapshots` / `table_asset_versions` / `table_checkout_leases` | 与项目库同构；`table_snapshots.storage='parquet'`（新升级）/ `'table'`（存量） |

### 3.3 三条并行的「版本线」

同一次归档会同时写**两条**：通用快照 + 内容指针。理解这张图就不会问"为什么有两张版本表"。

| 线 | 表 | 存什么 | 谁依赖它 |
| --- | --- | --- | --- |
| 通用线 | `analytics_resource_versions` | 整行资源的 JSON 快照 | 版本详情/履历展示、老资产的兜底回滚 |
| 文件线 | `file_asset_versions` + `manifest_id` | 内容由哪些 CAS 对象组成 | 取回、还原、diff、CAS GC 保留集 |
| 表线 | `table_asset_versions` + `table_snapshots` + `table_manifests` | 逻辑内容（manifest）与物理实例（snapshot）分离 | 版本恢复（零复制）、fork、快照 GC、diff |

**为什么要三条**：文件的内容身份是"字节集合"，表的内容身份是"schema + 数据指纹"，两者都无法塞进通用 JSON 快照又不失真；而通用快照要独立存在，因为改名/改别名/改标签也要留痕。

## 4. 关键不变量（改代码时不能破）

1. **一条资产一条 head**：`analytics_resources.version` 即 head；版本表按 `(asset, version)` 主键，不允许多行自称 head。
2. **版本号连续**：`commit_table_version_to_head` 要求 `version == parent_version + 1`，且 `UPDATE ... WHERE version = parent` 必须 `affected == 1`，否则报"head 已不是 vN，拒绝覆盖"。
3. **内容不变不升版**：`manifest_id` 与 head 相同 → 短路返回当前版（升级/归档同口径）。
4. **同一本体只被一条存活存档占用**：`file_rel_path` 部分唯一索引（`deleted_at IS NULL`）。
5. **同一物理表只对应一份快照**：`UNIQUE(physical_schema, physical_table)`。
6. **同资产同时最多一条 active 租约**（文件按 scope、表按资产），且 active 工作表全局唯一。
7. **可还原 = 内容指针在**：文件还原要求 manifest 存在；表还原要求快照存在（parquet 还要求 blob 在本机）。
8. **裁剪只删版本行**：head、被 pin、被 fork 的版本永远保留；物理快照交给 GC（先 `gc_candidate_at`，超 grace 且无引用才删）。
9. **引用按 id + 版本 pin**：改名不影响指向；`purge_global` 见活跃 pin / 活跃租约直接拒绝。
10. **跨项目只走「项目 → 全局 → 项目」**：有分发回执为证。
11. **硬删资源保留履历**：`events` / `refs` / `assertions` / `lifecycle` 刻意不建外键。

## 5. 数据流

### 5.1 文件归档（新建 / 并入既有）

```
草稿 / 任意文件
  │ service/archive.rs::archive_new
  ├─ 1 payload 定 resources/<rel>（copy）或只记 source_path（reference）
  ├─ 2 内容入 CAS：payload/cas.rs::import → manifest（blobs + manifests/<hh>/<id>.json）
  ├─ 3 物化本体：cas.materialize_content → {项目}/resources/<rel>
  ├─ 4 写库（单事务）：analytics_resources + analytics_resource_versions(v1)
  │                    + file_asset_versions(v1, manifest_id) + analytics_resource_events
  ├─ 5 来源是草稿箱 → 删源文件（消费）
  └─ 6 emit ResourcesChanged → jobs/refresh.rs 重取快照
并入既有：写前快照 → 覆盖本体 → version+1（同一资产链），内容相同则幂等返回
```

### 5.2 表归档（冻结成不可变快照）

```
源表（分析库普通表 / 检出工作表 / 全局导出源）
  │ service/table_asset.rs::archive_table
  ├─ 1 manifest_for_source：DESCRIBE 列结构 + count/sum(bit_xor)/min/max(hash(cols)) → manifest_id
  ├─ 2 命中同 manifest 的现存快照 → 复用（不复制字节）；否则新建：
  │      项目：CTAS 到 rds_archive.arc_<snapshot12>（storage=table）
  │      全局：export_query → {系统}/cas/tables/<hh>/<sha>.parquet（storage=parquet）
  ├─ 3 写库（事务）：table_manifests + table_snapshots + table_asset_versions
  │                 + 更新 head（new v1 或 v+1）+ 事件
  ├─ 4 若来自带租约 → consume_lease（state=consumed, consumed_version=v）
  └─ 5 refresh
```

### 5.3 取回 / 检出

| 类型 | 落点 | 租约 | 之后 |
| --- | --- | --- | --- |
| 文件 | CAS 物化到草稿箱（或指定路径） | `checkout_leases(active)` + `analytics_resource_checkouts` 凭据 | 用户编辑 → 归档并入 → v+1，凭据记 `consumed_version` |
| 表 | 建 `rds_work.wrk_<asset12>_<lease8>` 工作表 | `table_checkout_leases(active)` | 改工作表 → 再归档消费租约 → v+1 |

### 5.4 版本恢复 / 裁剪 / 回收

```
还原：文件 → 旧版 manifest 物化 → 追加新版本（历史不动）
      表   → 追加新版本，直接指向旧快照（零复制，不 CTAS）
裁剪：model::KeepVersions → DELETE 版本行（head / pin / fork 保留）
回收：jobs/table_gc（项目 DROP arc_*；全局只结算元数据）
      jobs/file_gc（项目 + 全局 CAS：manifest → blob mark-sweep，24h grace）
```

### 5.5 回收站

```
移入：analytics_resources.deleted_at = now + 事件（行还在，版本行不动）
还原：deleted_at = NULL
永久删除：硬删资源行 + LINKED_TABLES（folder/tags/versions/recycle_bin/assertions/lifecycle）
          + refs 双向；物理快照 / CAS 对象交给 GC；events 保留
```

### 5.6 全局：升级 / 分发 / 引用 / fork

```
升级（项目 → 全局）service + global/promote.rs
  ├─ 算 manifest → 全局快照（parquet）→ analytics_resources(global, 一条活跃行) + versions + publish_links
  └─ 同名且内容相同 → 短路；base 落后 → 只能 fork（dialogs/stale_base.rs）
分发（全局 → 项目）global/distribute.rs
  ├─ 表型：按全局快照 COPY 成项目表 → register_project_table（项目 analytics_resources kind=analysis + analytics_table）
  ├─ 文件型（脚本内容表）：重建为 {项目}/resources/<rel>
  └─ 回执 upsert：analytics_resource_dispatch（(global_id, project_root, target_name) 唯一）
引用：项目建引用行 + analytics_global_refs pin(global_asset_id, global_version)
fork：文件 asset_forks / 表 table_asset_forks；子资产 v1 指向父版快照
```

### 5.7 面板读路径（只读，零 I/O 在渲染期）

```
jobs/refresh.rs（后台线程）
  ├─ store 批量：all_resources / 版本计数 / 最近版本 / 文件版本 / 表版本 / 标签 / 分组 / 断言 / 效力 / 租约
  ├─ IndexRepair::scan（本体在位 / 内容已变 / 未登记）
  ├─ load_global_view（全局行 + 分发使用面 + 全局版本链）
  └─ present::build_snapshot → 面板快照（纯函数）→ List/详情只读快照
```

### 5.8 版本 diff 读路径（已有实现）

```
版本表 Shift 点选两版 → jobs/version.rs::load_version_diff（项目/全局分流）
  ├─ 表型：table_asset::diff::table_version_diff
  │        schema 差异 + 有界行级差异（ROW_DIFF_LIMIT = 200）→ patch + summary
  └─ 文件型：两版各自读 UTF-8 文本
           ├─ from_utf8 失败 → Err「该文件不是文本（可能是二进制），无法对比」
           ├─ 任一侧 > 512 KiB（DIFF_MAX_TEXT_BYTES）→ Err「文件过大，请用编辑器查看差异」
           └─ similar::TextDiff::from_lines().unified_diff().context_radius(3)
              header = a/<name>@<旧版> / b/<name>@<新版>
呈现：dialogs/version_diff.rs → gpui-kit `Diff` + `DiffState`（Unified / Split、行号、语法高亮、hover 行高亮），只读
```

组件（gpui-kit 1.1.0 `component::diff`）已具备、本模块尚未全部启用的能力：binary 标记（`DiffFile::is_binary` + `Binary files ... differ` 解析）、折叠/展开未变更区、gutter 标记与 span 高亮、行内单元（`DiffInlineUnit`）、冲突解决、选择复制、注释渲染。

## 6. 代码地图（谁写哪张表）

| 表 | 写入方 |
| --- | --- |
| `analytics_resources`（项目） | `store/resource/write.rs`、`store/resource/trash.rs`（软删/复活） |
| `analytics_resource_versions` | `store/version.rs`、`global/register.rs`、`global/file.rs` |
| `file_asset_versions` / `checkout_leases` | `store/file_asset.rs` |
| `table_*`（项目） | `store/table_asset.rs`（事务集中在 `commit_table_version_to_head` 等 4 个写方法） |
| `table_*`（全局） | `global/table_asset.rs`（`append_global_table`、fork） |
| `analytics_resource_dispatch` | `global/distribute.rs` |
| `analytics_global_refs` | `global/refs.rs` |
| `analytics_resource_events` | `store/timeline.rs` |
| `analytics_resource_refs` | `store/refs.rs` |
| 快照 GC 元数据 | `table_asset/gc.rs` + `global/gc.rs` |

## 7. 已知与 schema 有关的偏差（本日审计已确认）

1. **项目侧仍写表形态**：`service/table_asset.rs:163-178` 项目归档 = `rds_archive.arc_*`（`storage='table'`）；只有全局升级写 parquet。迁移 `044` / `047` 的注释写"项目侧也写 parquet"，与当前代码不符（以代码为准）。
2. **两张存量表不再写入**：`analytics_recycle_bin`（回收站改 `deleted_at` 软删）与 `analytics_tags`（定义上移全局 `tags`，只被迁移读）。
3. **parquet 快照的 blob 没有回收接线**：`table_asset/sweep.rs` 无生产调用方，`cas/tables` 只增不减（详见审计 P1-1）。
4. **文件型双份落盘**：CAS 一份 + `resources/` 物化一份。
5. **非文本对比直接报错**：没有走 `DiffFile` 的 binary 通道，二进制（parquet 之外）目前只得到一句「无法对比」，看不到"哪两版、体积变化"。
6. **文本/二进制分类不落库**：靠 diff 时试解码 UTF-8 现算，列表无法预先标出"哪些版本可对比"。

## 8. 未覆盖

- 未逐一核对 `analytics_resources` 的全部列与 `RESOURCE_COLUMNS` 常量的一致性（只按迁移与 map 代码抽查）。
- 未审计全局 `tags` 表（属 M6 之外的 tag crate）与标签定义迁移的完整性。
- 未验证多进程/多窗口并发写同一项目库时的事务行为（只读代码推断 `BEGIN IMMEDIATE` 覆盖）。
