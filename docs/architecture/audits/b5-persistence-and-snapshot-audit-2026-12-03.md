# B5 持久化与快照恢复审计（2026-12-03）

> 审计对象：持久化底座（项目/全局 SQLite + DuckDB、迁移、设置、编辑器会话）+ 表资产快照闭环（归档 → 版本 → 恢复 → checkout → GC）+ 库级备份快照模块。
> 审计方式：**只读**源码追踪 + 现场数据根实测；不改代码、不跑负例。
> 判据文档：`docs/architecture/analytics_resource/table-asset-snapshot-design.md`（2026-11-27 定稿）、`docs/architecture/runtime/data-paths.md`。
> 证据口径沿用 `analytics-resource-audit-2026-11-27.md`：「已确认」= 源码路径闭合；「未运行时复现」= 由代码与磁盘状态推演成立，尚未造数据跑一遍。
> 范围外：凭据/密钥（B1）、依赖供应链（B4）、文件资产 CAS 本体（另有文档）。前序审计 P0-1/P0-2（名称即身份、按名清链）本轮未复核。

---

## 1. 结论

**用户的直觉是对的：问题不在"某一处写错了"，而在三条闭环各自缺一段。**

1. **表资产快照的"元数据闭环"成形了，"物理一致性闭环"没成形。** 归档/版本/租约/乐观锁都写了，但设计里承诺的三件事——`state='missing'` 检测与落库、恢复前的快照存在性校验、崩溃孤儿物理表回收——**在实现层全部缺席**。三者互相兜底，缺一条就会让另外两条的兜底也失效。
2. **持久化底座在"并发写"和"切项目"两个动作上不稳。** 同一个 `project.db` 在同进程里有 4–6 个独立连接池（UI、归档作业、GC、洞察索引、ProjectStore），全部**没有 `busy_timeout`**，而 `BEGIN IMMEDIATE` 是常规写法；DuckDB 又是单根 + 切项目 `DETACH`，成败取决于所有会话句柄是否已释放。
3. **"库级快照"（`SnapshotManager`）是零调用的死代码，而且实现本身会毁数据**（复制活库、不复制 WAL、恢复时直接覆盖）。它不参与当前任何流程，但一旦有人接线就是事故。

| 等级 | 数量 | 主题 |
| --- | --- | --- |
| P0（数据正确性/可感知丢数据） | 4 | 恢复不校验快照；缺 missing 检测；再归档失败删共享快照；连接池无 busy_timeout |
| P1（可靠性/功能闭环缺失） | 8 | GC 检查与 DROP 非原子；孤儿表不可回收；checkout 全链路无 UI；DuckDB 迁移非事务；单根 DETACH；池归还丢连接；启动迁移失败不阻断；每文档结果集布局断链；库级快照管理器（未接线，潜在） |
| P2（容量/一致性/文档） | 10 | 复用候选快照未过滤；归档尾部传错参；全局早退孤儿；`close()` 删 WAL；迁移无 checksum/编号洞；设置无 fsync/备份；无自动保存；幂等分支字段错；迁移注释编号漂移；迁移编号洞 |

> 一句话优先级：**先补"恢复前校验 + missing 落库 + GC 原子化"（P0/P1 三条，同一处代码），再修连接池与迁移；checkout 的 UI 入口与库级快照模块建议先决策"做还是删"，不要留着半成品。**

---

## 2. 表资产快照闭环

### 2.1 状态机与设计承诺

设计文档的关键承诺（原文锚点）：

- `§3.1-4`（`:100`）：任何 live 版本引用的 snapshot 必须 `state='live'`；物理表缺失时**先标 `missing`**，读取明确报错，不静默回退。
- `§7.2`（`:252`）：物理快照先于元数据落地；失败 → 快照成为孤儿，**由 GC 回收**。
- `§7.6`（`:284`）：恢复目标快照已 missing 时**明确拒绝**。
- `§7.10`（`:313-316`）：GC 两条——元数据 GC + 物理 GC；物理 GC 是"`rds_archive` 中没有任何 `table_snapshots` 行引用的物理表，超过 grace 后 DROP；`state='missing'` 的快照只清元数据"。
- `§10`（`:394`）：归档中途崩溃"不存在 live 版本指向缺失快照；孤儿物理表可被 GC"。
- `§12`（`:403-411`）：schema / manifest / store / 归档·checkout·再归档·恢复 全部标"已实现"。

### 2.2 缺陷清单

| ID | 等级 | 现象 | 证据 | 判据 | 后果 |
| --- | --- | --- | --- | --- | --- |
| **P-01** | **P0** | 项目侧「回退到 vN」只取 version/manifest/snapshot 行，**不判 `state`、不查物理表**，直接追加 vN+1 | `service/table_asset.rs:358-386`（无校验）；入口 `service/checkout.rs:115-134`；`jobs/version.rs:609-610`。**UI 可达**：`dialogs/version/render.rs:469-481` 对该行只按 `can_act` 启用，表型资产按钮文案"回退到 vN（生成 vN+1）"，并提示"两张表都在，不删数据"（`:345-346`）。对照：同文件 `checkout` 有双检查 `:427-441`，`table_asset/diff.rs:238-258` 有 state + `SELECT LIMIT 0`，全局 `global/promote.rs:113-129` 有 `table_exists_in` 并明确报错 | `§3.1-4`、`§7.6` | 一次点击即可把 head 指向已被 DROP 的表，UI 还承诺"不删数据"；之后该资产的任何读取才失败，用户无法把失败归因到这次回退 |
| **P-02** | **P0** | `state='missing'` 永不落库、`verified_at` 永不写：快照行只在 INSERT 时固定 `'live'`，全仓 `UPDATE table_snapshots` 只改 `gc_candidate_at` | `store/table_asset.rs:779-795`（`VALUES (..., 'live', ?)`）；`table_asset/gc.rs:44-73`；`map_snapshot` 只读 `verified_at` `:824-838` | `§3.1-4`、`§7.10` | 物理缺失永远表现为"live 但打不开"；`diff`/`checkout` 的 Missing 分支是死代码，永远走不到 |
| **P-03** | **P0** | 再归档内容变化时先按 manifest **复用**既有快照，但提交失败分支**无条件** `drop_table_best_effort(snapshot.physical_*)` | `service/table_asset.rs:506-515`（复用）＋`:566-581`（无条件删）；对照 `archive_table` 用 `created_physical` 只删本次新建 `:148-166、:267-277`（并有单测 `:902-970`） | `§7.2`、`§8`（多版本共享快照，删一版不删表） | 删掉被其它版本/资产共享的物理表 → 那些版本立刻悬空；**当前未暴露只因 checkout 无 UI 入口（P-09）** |
| **P-04** | P1 | GC 的"查引用 → 取 DuckDB 锁 → DROP → 结算"不是原子操作；DROP 成功后若 `finish_snapshot` 发现新引用则返回 false，**留下 live 行指向已 DROP 的表** | `jobs/table_gc.rs:82-133`（`:83-87` 检查、`:100-123` DROP、`:124-128` 结算）；`global/gc.rs:35-87` 同构；`gc.rs:115-131` | `§7.10` 的"任何不确定都保留" | 与 P-02 叠加：既不标 missing，也不回滚，永久不一致 |
| **P-05** | P2 | 项目侧按 manifest 复用快照只过滤 `state='live'`，**漏 `gc_candidate_at IS NULL`**；全局侧有过滤 | `store/table_asset.rs:656-668` vs `global/table_asset.rs:548-561` | `§7.10` | 可能复用一个 24h 内将被 DROP 的候选快照，把竞态窗口拉长 |
| **P-06** | P1 | 崩溃留下的 `rds_archive.arc_*` 物理表 **GC 看不到**：GC 只遍历 `table_snapshots` 行，没有扫 `rds_archive` 找未登记表的逻辑 | `service/table_asset.rs:269-277` 注释自承"元数据事务失败时…GC 也看不到它"；`jobs/table_gc.rs` 全程按元数据驱动；全仓无 orphan 扫描 | `§7.2`（孤儿交 GC）、`§7.10`、`§10`（`:394`） | 崩溃/断电后孤儿表永久占磁盘；与文档承诺直接矛盾 |
| **P-07** | P2 | `archive_table` 尾部把 `outcome.snapshot_id`（`tsnap_*`）当物理表名传给消费守卫，导致"别删自己"的守卫失效；且追加分支内部已经消费过一次 | 调用 `:279-286`；守卫 `:731`（`source_table == snapshot_table`）；重复消费 `:181` | 代码自身契约 | 同一源表被 DROP 两次（第二次失败仅 warn）；首次归档分支返回 `source_consumed:false` 再由尾部覆盖，回执语义绕 |
| **P-08** | P2 | 全局"文件→表资产"在 `previous.manifest_id == manifest` 时早退，但此前可能已新建物理快照，早退分支不清理 | `global/promote.rs:294-305`；错误分支有清理 `:330-340` | `§7.2` | 孤儿物理表（同样 GC 看不见），仅在"同内容重发 + 旧快照已缺失"时触发 |
| **P-09** | P1 | **checkout→编辑→再归档整链无 UI 入口**（且是**代码注释里明写的主动挡住**，不是漏接线）：服务层三个函数只有测试调用；`can_checkout` 对表恒 false，注释写"项目表没有文件可复制，仍挡在这里"；即便被调也会在通用取回里报"没有本体" | 服务层 `:399-469、:472-593、:596-608` 无生产调用；`affordance.rs:107-117`（注释 `:110`）；`service/checkout.rs:25-29` | `§7.4`（"编辑只能 checkout"）、`§12:406` 标"已实现" | 设计承诺的编辑路径在产品里不存在；租约/唯一索引/P-03 的补偿逻辑全是死代码——**需要产品先决策"接上还是删掉"**，否则它是后面每次审计都要重新确认一遍的悬空面 |
| **P-10** | P2 | `restore` 的幂等分支返回字段名实不符：`snapshot_id` 填物理表名、`manifest_id` 填 `content_hash` | `:347-357` | 调用方只用 `manifest_id` | 目前影响有限，但会让日志/回执误导排查 |
| **P-11** | P2 | 迁移注释编号漂移：`039_...sql` 头写"038"、`040_...sql` 头写"039"、`041_...sql` 称"与项目库 038 同构"、`044_...sql` 称"与项目库 039 同构" | 四个文件首行 | 文档一致性 | 排查迁移时按注释找错文件 |

### 2.3 三个 P0 的共同根因

P-01/P-02/P-04 指向同一件事：**"快照存在性"从未被当作需要维护的状态**。

- 写侧只在 INSERT 时写 `'live'`，之后不管物理表是否还在（P-02）；
- 读侧只有 checkout/diff/global-restore 三处临时查物理表（P-01），项目 restore 不查；
- 回收侧靠 `DROP + 删行`，但删行失败时留下"live 但无表"（P-04）。

因此最小修法不是补三个 if，而是补一条**统一的存在性校验 + 状态落库**路径：

```text
ensure_snapshot_usable(store, duckdb, snapshot_id):
    row = table_snapshots[snapshot_id]        # 不存在 → 明确报错
    if duckdb.table_exists(schema, table):
        if row.state != 'live' → UPDATE state='live', verified_at=now
        return Ok
    UPDATE state='missing', verified_at=now
    return Err("该版本快照已缺失")            # 明确拒绝，不静默回退
```

调用点：`restore_table_asset_version`（恢复前）、`checkout_table_asset`（已有检查，改为走同一函数）、`diff`（已有检查，同上）、`global restore`（已有物理检查，补 state 写回）。GC 在 DROP 前也应走该函数并在 DROP 后**同一事务**内删行，避免 P-04。

---

## 3. 持久化底座

### 3.1 连接池：并发写的真实规模

同一项目 `project.db` 在同进程内至少有以下独立池：

| 来源 | 池大小 | 证据 |
| --- | --- | --- |
| UI 会话（`ProjectStore`） | 3 | `store/persistence/project_store.rs:85` |
| 归档/再归档作业 | 4 | `service/table_asset.rs:303`（`ProjectDatabaseManager::open(project_root, 4)`） |
| 表快照 GC 作业 | 4 | `jobs/table_gc.rs:53` + `jobs/mod.rs:80` |
| 洞察索引 | 2 | `insight/src/store/mod.rs:55,86` |
| 其他作业（index/rename/tag/refresh/global） | 各 4 | `jobs/index.rs:41`、`jobs/rename.rs:35,58`、`jobs/refresh.rs:34,122`、`jobs/global.rs:132,401,433` |

而 `ProjectSqlitePool::open_connection` **没有 `busy_timeout`**：

- `project_db.rs:110-167`：`journal_mode=WAL`、`wal_autocheckpoint=1000`、`cache_size`、`foreign_keys=ON`、`synchronous=NORMAL`——**唯独没有 busy_timeout**；
- `global_db.rs:149-197` 同样缺失（且没有 `wal_autocheckpoint`）；
- 同仓 `metadata_cache.rs:161-163` 明确 `PRAGMA busy_timeout=5000`，并有单测 `open_sets_busy_timeout`（`:4624-4630`）——**说明团队知道这个模式，只是这两个池漏了**。

配合 `BEGIN IMMEDIATE` 的广泛使用（`store/table_asset.rs:282`、`:174`、`:217`），WAL 下写者唯一 → 第二个写者立刻 `SQLITE_BUSY`，而代码没有重试/退避。用户侧表现就是"归档/保存表/删除偶发失败"。

| ID | 等级 | 现象 | 证据 | 后果 |
| --- | --- | --- | --- | --- |
| **P-12** | **P0** | 项目/全局池无 `busy_timeout`，同库多池并发写 | 上表 + `project_db.rs:110-167`、`global_db.rs:149-197`、`BEGIN IMMEDIATE` `store/table_asset.rs:282` | 归档与 GC/索引并发时随机失败；叠加 P-03 可把"失败"放大成"共享快照被删" |
| P-13 | P1 | 归还连接用 `try_lock`，失败即丢弃；`acquire` 池空时无限 10ms 自旋、不补建 | `project_db.rs:65-79`、`:173-189`；全局同病 `global_db.rs:100-116`、`:203-...` | 多次归还失败可把池永久打空 → 后续 acquire 死等（UI 卡死）；连接数上限无从恢复 |
| P-16 | P2 | `close()` 等 3s → drain → `wal_checkpoint(TRUNCATE)` → 删 `-wal/-shm`；超时后**照样继续** | `project_db.rs:197-256`（删除 `:244-253`） | 同一 `project.db` 常有第二个 Manager 在用时，Windows 句柄占用删不掉（仅 warn）；成功也可能破坏其它连接的一致性 |

### 3.2 DuckDB 单根与切项目

`shared/duckdb_root.rs:1-19` 规定同进程同一 DuckDB 文件只能有一条根连接；项目库以 `ATTACH ... AS analytics` 挂到内存根。

- 换项目时先 `DETACH analytics`（`duckdb_root.rs:141-162`，全局同构 `:164-181`），任一旧会话句柄仍存活就报 **"摘除旧项目分析库失败（旧会话可能还在用）"**；
- `ProjectDuckdbConnection::close`（`project_db.rs:344-349`）只是 `*conn = None`，**不 DETACH、不释放根**；
- 任何 `ProjectDatabaseManager::open(其它项目)` 都会走到 `ensure_write` → DETACH 当前项目。

**P-14（P1）**：切项目/打开项目失败取决于"所有 `Arc<ProjectDuckdbConnection>` 克隆是否恰好都 drop"，错误信息也不告诉用户该关什么。这是一个"看起来随机、实际由引用计数决定"的失败面。

### 3.3 迁移

| ID | 等级 | 现象 | 证据 | 后果 |
| --- | --- | --- | --- | --- |
| **P-15** | P1 | DuckDB 迁移逐条 `execute_batch` 后再写 `schema_version`，**无事务**；DuckDB DDL 自动提交 | `store/migration/duckdb.rs:74-97` | 中途失败留下半套 schema 且版本未记，下次打开重放可能撞"表已存在"→ 项目打不开。当前只有 2 条 DuckDB 迁移且用 `IF NOT EXISTS`（`migrations/project_analysis/002_insight_storage.sql:10-39`），风险被掩盖；未来一条 `ALTER TABLE` 就会爆 |
| P-17 | P2 | SQLite 迁移判据是 `SELECT MAX(version)` + `version <= current` 跳过，**无 checksum**；编号有洞 | `migration/manager.rs:93-107`、`:151-153`；global 文件 40 个、max 44，缺 015/036/039/042；project_meta 39 个、max 40，缺 026 | 已应用的 SQL 被改动不会被发现；以后往洞里补文件会被静默跳过（版本号 <= MAX） |
| **P-18** | P1 | 启动期全局库初始化失败**不阻断**，只 `eprintln` + 记日志，应用继续以旧 schema 运行 | `app/main.rs:521-531` | 后续任何依赖新表的操作报 `no such table`；用户看到的是"功能坏了"，而不是"启动迁移失败" |

### 3.4 现场实测（只读）

| 检查 | `global.db` | 示例项目 `project.db` |
| --- | --- | --- |
| 路径 | `.rds/data/system/global.db` | `.rds/data/samples/示例项目/.RSmeta/project.db` |
| `PRAGMA integrity_check` | ok | ok |
| `journal_mode` | wal | wal |
| `schema_version` | max **37**，36 行 | max **18**，18 行 |
| `table_manifests/table_snapshots/table_asset_versions/table_checkout_leases` | **全部不存在** | **全部不存在** |
| 其它 | `editor_contexts` 9 行 / 正文合计 1311 字符 / 带结果集布局 0 行；`-wal` 667,472 B、`-shm` 32,768 B；同目录 3 份手工 `.bak-*` | `analytics.duckdb` 106,496 B；`project.db-wal` 0 B；`project.lock` 0 B + `project.lock.owner` 61 B |

**解读（避免过度推断）**：这两个库都停在表资产迁移之前，只能说明"该数据根上尚未跑过含 039/040/041/044 的启动"，不能证明迁移会失败。但它带来两个客观后果：

1. 现场**没有任何已迁移到 39/40 的项目库**，表资产快照闭环在真实数据上**零验证**；
2. 打开示例项目时会在一次启动里连续应用 19→40 共 22 条迁移，**这条升级路径本机从未跑通**，且迁移失败没有回滚、也没有自动备份（见 P-17）。

---

## 4. 应用状态持久化（设置 / 会话 / 结果集布局）

| ID | 等级 | 现象 | 证据 | 后果 |
| --- | --- | --- | --- | --- |
| **P-19** | P1 | **每文档结果集布局在新栈里"移交后无人接手"**：`session.rs` 明确声明结果集六列"一个字段都不碰"，理由是这部分交给"结果集那一层"；但那一层（`DocMeta.result` / `ResultLayout`）在**生产代码里既无写入也无读取**，只有迁移代码单向构造过它 | 声明 `editor_ports/session.rs:3-7`；落默认值 `:88-116`（`result_height=20.0`、五个 `String::new()`）；`INSERT OR REPLACE` 整行 `workbench_context_store.rs:355-392`；`ResultLayout` 全仓仅 7 处（`meta/types.rs:179-225` 定义 + `editor_meta_migrate.rs:209-249` 迁移），无任何写入点；触发点 `lifecycle.rs:535-552` | 列序/列宽/隐藏/冻结/结果区高度/筛选**重启即丢**，且"不碰"的承诺被 `INSERT OR REPLACE` 打破：旧库真实值同样被改写成默认值——声明与存储语义相互矛盾；现场 9 条会话 0 条有布局，与此一致 |
| P-20 | P2 | 无自动保存/定时快照：正文只在 `Ctrl+S`、关文档、窗口关闭三处落库 | `lifecycle.rs:537-538` 注释自承"此前只在 Ctrl+S 与关文档时写，点 ✕ / Alt+F4 会丢"；grep `autosave` 零命中 | 崩溃/强杀丢未保存 SQL；与"持久化感觉有问题"的主观体验直接相关 |
| P-21 | P2 | 设置保存：临时文件 + `rename`（原子），但**无 `sync_all`、无 `.bak`、固定 `settings.json.tmp`、无文件锁**；读失败静默回默认 | `settings/persistence.rs:117-134`、`:56-64`（`unwrap_or_default()`）；`LAST_SAVE_ERROR` 只覆盖写失败 `:137-158` | 断电可能留下"改名成功但内容未落盘"；两个实例同时改设置互相覆盖；坏 JSON 无任何用户可见信号 |

补充两条**已做对**、不应误伤的：

- 数据根有可写性探测与回退（`paths/src/lib.rs:481-497`，`Program Files` 场景回退 `%LOCALAPPDATA%/RdataStation`）——设置"默认落在安装目录"不等于"一定写不进去"；
- 项目锁是 OS 文件锁（`project/src/lock.rs:64-104`），进程崩溃由内核释放，不存在残留锁导致永久打不开。

---

## 5. 库级备份快照（死代码，且实现有数据风险）

| ID | 等级 | 现象 | 证据 |
| --- | --- | --- | --- |
| **P-22** | P1（潜在） | `engine::duckdb::snapshot::SnapshotManager` **零生产调用**，只被自身测试引用；但 `create_snapshot` 用 `std::fs::copy` 复制**活着的** `.duckdb` 主文件（不 `CHECKPOINT`、不复制 `-wal`），`restore_snapshot` 直接 `fs::copy` 覆盖目标库（不关连接、不清目标遗留 `-wal/-shm`、不做恢复前备份） | `crates/engine/src/duckdb/snapshot/snapshot.rs:111-156`（copy）、`:167-200`（restore）、`:89`（目录 `<db_dir>/snapshots`）；`crates/engine/src/duckdb/snapshot/mod.rs` 仅再导出；现场 `.rds/data` 下无 `snapshots/` 目录 |

**结论**：这是"设计过、没接线、实现也不正确"的模块。三种处置，选一即可：

1. 删除（推荐，当前没有任何调用方与用户预期）；
2. 重写为"停写 → `CHECKPOINT` → 复制主文件 + `-wal`（或直接用 DuckDB `EXPORT DATABASE`/`ATTACH` 复制）→ 记录校验和"；
3. 保留但标注 `#[deprecated]` + 编译期禁止调用（不解决正确性问题，只是防止误接）。

任何情况下**不要**把它当作"库级快照恢复"的现成能力写进产品说明。

---

## 6. 已对齐 / 实现正确、本轮不应改坏的部分

| 项 | 证据 |
| --- | --- |
| 归档物理先建、元数据后提交，失败只删"本次新建" | `service/table_asset.rs:127-167`、`:267-277`；单测 `:902-970` |
| 版本提交是单事务 + 乐观锁（`WHERE id=? AND version=parent AND deleted_at IS NULL`，affected==0 整笔回滚），租约消费在同一事务内 | `store/table_asset.rs:258-369`（`:282` BEGIN IMMEDIATE、`:301-330`、`:339-356`） |
| checkout 有 `state` + 物理表双检查；lease 建失败会删工作表 | `service/table_asset.rs:427-441`、`:452-461` |
| 版本 diff 有 `state` + `SELECT LIMIT 0` 物理检查 | `table_asset/diff.rs:238-258` |
| 活跃 lease / 工作表唯一性由部分唯一索引保证，UNIQUE 错误翻译成中文 | `migrations/project_meta/039_table_asset_snapshots.sql:64-70`；`store/table_asset.rs:509-552` |
| 全局恢复有物理存在检查并明确报错 | `global/promote.rs:113-129` |
| 全局引用守卫：有 pin 的全局表禁止永久删除 | `global/delete.rs:482-490` |
| 全局版本裁剪保护 head / pin / fork 来源，只删版本行不碰物理表 | `global/sql.rs:135-222`（`:199-210`） |
| 表型资产永久删除只清登记行，物理快照交 GC | `service/trash.rs:374-386`；`global/delete.rs:564-636` |
| 全局同内容复用过滤 `state='live' AND gc_candidate_at IS NULL` | `global/table_asset.rs:543-566` |
| 项目锁是 OS 文件锁，崩溃自动释放 | `project/src/lock.rs:64-104` |
| 数据根可写性探测 + 回退 | `paths/src/lib.rs:481-497` |

---

## 7. 未验证项与最小验证清单

本轮**没有**运行任何测试或负例，以下结论属于"源码闭合、未运行时复现"。建议按顺序补：

1. **基线**：`cargo test -p rds-analytics-resource --lib`、`-p rds-settings`、`-p rds-store`（先确认现网绿）。
   - 编译口径：`$env:DUCKDB_LIB_DIR="<repo>\third_party\duckdb\2.0.1"`、`$env:CARGO_INCREMENTAL="0"`、`-j 1`。
2. **负例 A（P-01/P-02）**：临时项目 → 归档一张表 → 用 DuckDB 手工 `DROP` 掉 `rds_archive.arc_*` → 调 `restore_table_asset_version` 回旧版。
   - 预期（修后）：恢复被拒绝且快照行 `state='missing'`；
   - 现状（修前）：恢复成功返回 vN+1，head 指向不存在的表。
3. **负例 B（P-03）**：两张表内容相同 → 归档 A、B（共享同一 snapshot）→ 让 B 的第二次提交失败（例如临时改 `parent_version` 制造乐观锁冲突）→ 断言 A 的物理表仍在。
4. **负例 C（P-12）**：两个进程/两个 Manager 同时 `BEGIN IMMEDIATE` 写同一 `project.db`，观察是否直接 `SQLITE_BUSY`（无等待）。
5. **负例 D（P-04）**：GC 走到 `still_unreferenced` 通过后，在 DROP 前插入一个新版本引用同一 snapshot → 断言不出现"live 行 + 表已删"。
6. **升级路径**：在一份项目库副本（当前 schema 18）上跑一次真实启动，确认 19→40 全部应用成功、失败时有备份/回滚。

工具缺口：本机 python 无 `duckdb` 模块，`third_party/duckdb/2.0.1` 只有 dll/lib 无 CLI，负例 A/B/D 需要用工作台真实运行或临时加一个 `#[ignore]` 集成测试来完成。

---

## 8. 修复路线建议（不含代码改动，等拍板）

| 顺序 | 动作 | 覆盖 | 估计 |
| --- | --- | --- | --- |
| 1 | `ensure_snapshot_usable()` 统一校验 + `missing` 落库，接到 restore/checkout/diff/global restore | P-01、P-02、P-04 的一半 | 0.5–1 人日 |
| 2 | GC 改成"锁内二次确认 + DROP + 删行"的同一临界区；DROP 后失败不保留 live 行 | P-04、P-05 | 1 人日 |
| 3 | 两个 SQLite 池补 `busy_timeout=5000`（对齐 `metadata_cache`）+ 归还改 `blocking_lock`/有界重试 | P-12、P-13 | 0.5 人日 |
| 4 | DockerDB 迁移包事务；启动迁移失败改为阻断并提示 | P-15、P-18 | 0.5 人日 |
| 5 | 决策 checkout UI：接线（并同时修 P-03）或明确下线服务层租约代码 | P-09、P-03 | 2 人日 / 0.5 人日 |
| 6 | 结果集布局接回 `DocMeta.result`（写 + 读），会话落库不再碰 legacy 列 | P-19 | 1 人日 |
| 7 | 删 `SnapshotManager`；孤儿表扫描补进 GC（或明确登记"不回收"并改文档） | P-22、P-06 | 0.5 人日 |
| 8 | 迁移 checksum/编号洞、设置 fsync/备份、自动保存、注释编号 | P-17、P-21、P-20、P-11 | 1 人日 |

---

## 9. 判定边界（本文件不主张的事）

- 不主张"现网已经丢过数据"：现场两库都停在表资产迁移前，**没有可丢的表资产数据**；P-01/P-03 是"一旦有数据就可能丢"的路径，不是已发生的事实。
- 不主张"`global.db` 停在 37 是 bug"：可能只是该数据根没跑过新构建；但它确实意味着升级路径未经本机验证。
- 不主张"迁移一定会在 18→40 失败"：只指出它未被验证、且失败无回滚/无备份。
- 不主张"每文档结果集布局曾经能持久化"：legacy 六列仍在表里，但新栈没有写入路径；是否回归取决于产品是否把该能力定义为"必须"。

---

## 10. 修复落地记录（2026-12-03，追加）

> 本节由实施者追加，与 §1–§9 的只读审计分开读：§1–§9 是**当时**的判断，本节是**之后**落地的代码与其验证。
> 分支 `fix/persistence-snapshot-2026-12-03`（基于 `main` `c503dc12`），一刀一 commit；每刀先 `cargo check -p <crate> --lib`，再跑针对性单测，收尾跑全量。

### 10.1 已落地的刀

| # | commit | 一句话 | 覆盖 |
| --- | --- | --- | --- |
| 1 | `481eab5b` | 快照缺失落库并拒绝回退/检出：`ensure_snapshot_usable` / `ensure_snapshot_not_missing` + `set_snapshot_state` | P-01、P-02 |
| 2 | `c66c7a97` | 归档/再归档的消费与补偿不再误伤共享快照（只删本次新建的物理表；尾部守卫参数对齐物理表名） | P-03、P-07 |
| 3 | `6a15a7a7` | GC 的 DROP 改不了，就把快照落 `missing`（项目不动持与全局同口径） | P-04 |
| 4 | `2a6ada65` | 复用快照必须排除已进 GC 候选的（`AND gc_candidate_at IS NULL`） | P-05 |
| 5 | `f2b1ffe5` | 两个 SQLite 池的连接都带 `busy_timeout=5000` | P-12 |
| 6 | `e5aa8c9c` | 两个 SQLite 池不再丢连接（归还 spawn 补位）、`acquire` 给 300 ms 预算后自愈补连接 | P-13 |
| 7 | `7d448faa` | DuckDB 迁移逐条包事务，失败 `ROLLBACK` 不留半截结构 | P-15 |
| 8 | `add83b16` | `close` 不再删 `-wal`/`-shm`（只诊断，文件交还 SQLite） | P-16 |
| 9 | `aa96ce09` | 设置落盘 `fsync` + 唯一临时名 + `.bak`，读坏文件不再静默默认 | P-21 |
| 10 | `3ab10500` | （修第 9 刀自引入的回归）落盘失败信息补回「未能写入」前缀 | — |
| 11 | `88d87819` | 保存编辑器上下文不再抹掉旧写者的 `result_*` 列（`INSERT OR REPLACE` → upsert） | P-19（前半） |
| 12 | `24399e6a` | 删除零调用的 `SnapshotManager` 快照模块（复制活库、恢复直接覆盖） | P-22 |

### 10.2 验证

| 检查 | 命令 | 结果 |
| --- | --- | --- |
| 全工作区编译 | `cargo check --workspace -j 2` | 通过（2m03s，含 `rds-app`） |
| store 全量 | `cargo test -p rds-store --lib -j 2` | 215 passed / 0 failed / 2 ignored |
| settings 全量 | `cargo test -p rds-settings --lib -j 2` | 61 passed / 0 failed |
| analytics_resource 全量 | `cargo test -p rds-analytics-resource --lib -j 2` | 323 passed / 0 failed |

逐刀新增的关键测试（都在对应文件的 `#[cfg(test)] mod tests`）：

- `restore_refuses_when_the_snapshot_is_marked_missing`、`checkout_refuses_and_marks_missing_when_the_physical_snapshot_is_gone`、`restore_of_a_live_but_vanished_snapshot_fails_at_the_next_read`
- `rearchiving_identical_content_still_consumes_the_source`（首归档 → 重建同内容表 → 再归档：`created_new_version=false`、`version=1`、源表被消费）
- `table_asset::gc::tests::mark_snapshot_missing_flips_state_and_stamps_verified_at`、`store::table_asset::tests::manifest_lookup_skips_gc_candidates`
- `pool_connections_wait_on_busy`、`exhausted_pool_heals_instead_of_spinning`、`connection_survives_a_contended_pool_lock`
- `failed_migration_rolls_back_partial_schema`、`close_leaves_the_wal_of_another_open_handle_intact`
- `save_backs_up_the_file_it_replaces`、`broken_main_file_falls_back_to_the_backup`
- `saving_keeps_the_result_columns_an_old_writer_left_behind`

### 10.3 代价与新增的边界（必须知道）

1. **恢复路径只做台账校验，不做物理核对。** `restore_table_asset_version` 由后台作业调用（`jobs/version.rs` 现开 service，拿不到写连接），所以第 1 刀只拒 `state != live`。**"state 仍为 live 但物理表已被删"的窄窗口**由下一次读取（checkout / 分析 / 对比）走 `ensure_snapshot_usable` 落 `missing` 兜底；`restore_of_a_live_but_vanished_snapshot_fails_at_the_next_read` 就是这个边界的显式记录。
2. **第 2 刀不夸大成"重复 DROP"。** 尾部守卫原来传 `tsnap_*` 而比较对象是 `arc_*` 物理表名，守卫永远不成立——是参数错，不是已发生的重复删表。改正后，共享快照在"本表已消费、对方表失败"时不会被尾部误删。
3. **第 11 刀只做到"不再抹掉"，没做到"接回"。** `result_*` 六列现在保留原值，但新栈仍没有写入/读取结果集布局的路径（§8 第 6 行的"接回 `DocMeta.result`"未做）。
4. **第 6 刀的自愈是有代价的**：池被耗尽时会临时多开一条连接（受 `cap` 约束，归还时按 cap 截断），不是无限扩张。

### 10.4 本轮未做（如实记录）

| 项 | 为什么没做 |
| --- | --- |
| P-18 启动迁移失败仅 `eprintln!` 继续跑 | 处置方式是产品决策：阻断启动会让"库坏了 → 应用打不开 → 用户无法自救"，需要配合"备份 + 明确的修复入口"一起设计，且必须在真机 GUI 上验证失败路径（本轮不允许启应用做验证）。现状至少不静默（`eprintln!` + `startup::record` 重放进日志三层）。 |
| P-09 表资产 checkout 无 UI 入口 | `affordance.rs` 是**主动遮挡**（`can_checkout` 要求 `has_payload`），放开等于新做一条交互，超出"修缺陷"范围。 |
| P-06 崩溃孤儿的物理表 GC 不可见 | 需要新增"扫 `rds_archive` 里没有台账的 `arc_*` 表"的回收作业，属新功能面。 |
| P-20 无自动保存 | 产品行为设计，不是缺陷修复。 |
| P-17 迁移 checksum / 编号洞、P-11 注释编号漂移 | 文档与迁移元数据治理，与本轮数据安全主线不同批；迁移文件已大量存在，动 checksum 机制要单独评估兼容。 |

### 10.5 仍未验证（沿用 §7 的缺口）

- 未做**真实崩溃注入**：`failed_migration_rolls_back_partial_schema` 是"SQL 半成功"的进程内模拟，不是掉电/杀进程。
- 未做**双实例并发保存设置**：只保证了唯一临时名与 fsync，没有起两个进程实测。
- 未做**启动期负例**：没有在一份 schema 18 的项目库副本上跑真实启动看 19→40（本机无 DuckDB CLI，且不允许启 GUI）。
- 未验证 `global/promote.rs::restore_global_table_version` 的 missing 落库——它已有存在性检查与报错，但仍不写 `state`（本轮未改，属遗留）。
