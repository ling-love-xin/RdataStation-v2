# analytics_resource 过期注释与文档梳理（2026-12-28）

> 基线：`feat/doc-result-workspace` @ `d25078b4`（工作树含 result-workspace 未提交改动，本次**只读核对、未改任何源码/文档**）。
> 方法：以 `crates/analytics_resource/src` 当前实现为准，逐条对照 crate README、`docs/architecture/analytics_resource/` 文档。
> 判定口径：**与当前代码行为相反** = P0；**历史叙述混进现状** = P1；**文档层级/垃圾文件** = P2。
> 已核实为正确、不必动的：`global/mod.rs` 头部拓扑（12-10 修订单）、`global/sql.rs::prune_version_tables` 文档、`dialogs/conflict.rs` 覆盖口径、crate README §5（版本原则）。

## 0. 结论

| 层 | 数量 | 性质 |
| --- | --- | --- |
| 代码注释 | 9 处 | 与现实现相反（name 聚合、副本裁剪、`rds_global` CTAS、软删旧登记） |
| crate README | 9 行 | 能力状态表仍写旧形态；测试数与迁移编号写死 |
| docs 目录 | 26 份 md + 4 个 html | 7 份“现状指向”是**死链**；1 份“设计定稿”明确否定 parquet（与 12-10 退役相反）；2 份 autofix 备份属垃圾 |

## 1. A 类：代码注释（P0）

| # | 位置 | 现在写的 | 实际行为 | 建议 |
| --- | --- | --- | --- | --- |
| A1 | `src/jobs/version.rs:212` | “全局文件按 name 聚合（文件每版一行资源）” | 11-27 起按 `parent_resource_id` 稳定父链；入口仍传 `name` 只是定位 head | 改为“全局表按 `asset_id`、全局文件按 `parent_resource_id` 父链；`name` 只用于定位 head” |
| A2 | `src/resource_host/mod.rs:21-22` | “面板头「⋯」**四项**：打开资源目录、刷新、重建索引…、回收站…” | `HeaderMenuAction::ALL` 只有 3 项（重建索引… / 打开资源目录 / 刷新）；回收站入口在草稿箱栏，README L173 已写明 | 改“三项”，并给回收站段落补“入口在草稿箱栏（不在面板头）” |
| A3 | `src/present/rows.rs:22-24` | “裁剪只删副本、不删版本行…宿主刷新时问一次 `.RSmeta`（每资源一次目录列举）” | `jobs/refresh.rs:154` 改为 `list_file_asset_versions` 读 manifest 索引；文件版本永久保留；全局表裁剪**删版本行** | 改为“可还原数来自 `file_asset_versions`（manifest 索引）；文件不裁剪，表型按 `KeepVersions` 裁版本行” |
| A4 | `src/present/detail.rs:103-106` | “裁剪只删副本不删版本行”“只数当前版本之前的**副本**” | 同上；文件当前版本本体在 `resources/` + CAS，不是“副本” | 与 A3 同口径，去掉“副本”一词 |
| A5 | `src/detail_view/actions.rs:180` | “历史版本的表仍在全局库；「恢复上一版表」会复制旧表生成新版本” | 表快照是 CAS parquet；恢复 = 追加一条版本行指向旧快照，**不复制表** | “历史版本快照仍在 CAS；恢复上一版会追加新版本指向该快照，不复制、不原地换回” |
| A6 | `src/model/kind.rs:247` | “只作用于全局表型资产：提升时按它**裁剪旧表**” | 裁的是 `table_asset_versions` 版本行；物理快照交 `jobs::table_gc` 按引用计数回收；当前 head / pin / fork 永远保留 | “裁剪历史版本行，物理快照交 GC；当前版与被 pin / fork 的不动” |
| A7 | `src/global/delete.rs:468` | “覆盖升级会软删旧登记，但旧表还在库里” | 全局表覆盖 = 同一 `asset_id` 追加版本（`append_global_table` UPDATE head）；全局文件每版新建行；**都不再软删旧登记** | 改为“同名链全部版本行（含历史软删行）”；软删理由归到“项目侧分发覆盖” |
| A8 | `src/global/sql.rs:52` | “覆盖路径会先软删旧登记” | 同上（全局侧） | 同上；`register.rs:23` 讲的是**项目侧分发**软删，保留不动 |
| A9 | `crates/analytics_resource/Cargo.toml:42` | “双实例：直接执行全局 / 项目 DuckDB DDL（升级 = 表 + 版本信息进全局库）” | 升级 = 项目源 → CAS parquet 快照 + 全局登记库版本行；全局 DuckDB 已退役 | 改为“升级 = parquet 快照 + 版本行（全局登记库）” |

低优先（不算错，只是存量语境）：`src/global/distribute.rs:44` “被覆盖升级软删掉的那一行” —— 现只可能是 11-27 前的存量行，可加“（存量）”。

## 2. B 类：crate README（P0/P1）

| # | 行 | 现在写的 | 实际行为 | 建议 |
| --- | --- | --- | --- | --- |
| B1 | L18 | `analytics_table` 本体“全局侧 `<RDS_HOME>/data/system/analytics.duckdb`” | 12-10 起全局表本体是 CAS parquet（`analytics_table = cas:<sha256>`），全局 DuckDB 已退役 | 改成 parquet + 登记库，DuckDB 只作“表形态存量” |
| B2 | L108-135（§7 标题与正文） | “全局实例：**一版一张表**…一版一份全量副本，**全局库**随版本数线性增长” | 一版一份 parquet 快照，增长在 CAS 不在库；L127-130 的 12-10 注已经这么说了，正文没改 | 标题改“一版一份 parquet 快照”，正文把“表/全局库”换成“快照/CAS” |
| B3 | L109 | “登记行 `name`…**同名链版本号都靠它**” | 表型仍靠 name；**全局文件链已不按 name** | 加限定：`name` 只服务表型与列表展示，文件链按父链 |
| B4 | L251 | “覆盖**只软删登记**” | 覆盖 = 同一 `asset_id` 追加版本 | 改为“覆盖 = 同名链追加版本（`asset_id` 稳定）” |
| B5 | L252 | “裁掉更早版本的**表**…**登记行与版本快照一条不删**” | `prune_version_tables` **删的是 `table_asset_versions` 版本行**；物理快照由 GC 回收；登记行不删 | 整行重写：裁版本行、快照交 GC、当前版/pin/fork 保留 |
| B6 | L254 | “`purge_global` 才**逐张 DROP** 同名各版表” | `purge_global` 只清登记 / 版本行 / 分发回执，物理快照交 `jobs::table_gc` | 与 `global/delete.rs:463-466` 对齐 |
| B7 | L263 | “`restore_global_table_version`…`CREATE TABLE rds_global.<新表> AS SELECT`…软删旧活跃行” | 恢复 = 追加版本行指向旧快照（零复制），不 CTAS、不软删 | 重写该行 |
| B8 | L265 | “项目会话直接 `CREATE TABLE rds_global...`；**不再导出 parquet**、不再先锁进程单例” | 现在就是“算 manifest + 导出 parquet 到 CAS + 登记 `cas:<sha>`” | 改为“导出 parquet 到系统 CAS + 登记；不经中转表、不锁单例” |
| B9 | L273 | 测试数 “307 单测 / 348 合计” | 11-27 基线已是 317 + 29 + 12 = 358，之后又有多轮改动 | 删掉写死数字，只留命令与“以当次输出为准” |

历史句处理：L262 “旧 `resources/versions/<asset>/vN` 回退已删除” 保留，但前面加“（历史形态，已删）”，避免读者以为现在还有这条回退路径。

## 3. C 类：docs 目录（P1/P2）

### 3.1 死链：7 份文档指向一个不存在的文件（P1）

`analytics-resource/README.md`、`analytics-resource-architecture.md`、`analytics-resource-dev-plan.md`、`analytics-resource-gap-review.md`、`analytics-resource-m6-finalization-plan.md`、`analytics-resource-user-guide.md`、`analytics-resource-prototype-design.md` 的头部都写着：

> 当前实现以 `crates/analytics_resource/README.md` 与 `D:\RdataStation\RDS\M6-终审问题清单-2026-11-12.md` 为准。

实测 `Test-Path` → **False**，该文件不存在。建议统一换 banner：

> ⚠️ 历史快照（原文日期 YYYY-MM-DD）。现状以 `crates/analytics_resource/README.md` + `table-asset-snapshot-design.md`（11-27 定稿，含 12-10 parquet 修订）+ `file-asset-cas-design.md`（11-27 定稿）为准；本文只作设计沿革。

### 3.2 “设计定稿”与现实现相反（P0，最危险）

`table-asset-snapshot-design.md`（自称“旧表方案整体废弃、不做双写”）：

- L57：“**不把表导出成 Parquet 再入 CAS**：M6 已删掉 parquet 中转，本文不重新引入。”
- L109-111：项目 / 全局快照都放 `rds_archive.arc_*` 物理表。
- 但 12-10 全局 DuckDB 退役后，全局表**就是** CAS parquet（迁移 `global/047` 的 `storage` 列、`analytics_table = cas:<sha256>`），项目侧也并存 `table`/`parquet` 两种。
- 建议：在文件头加“**已被 2026-12-10 修订取代**：全局表快照改 parquet；`table` 形态仅存量”，并把 L57 / L109-111 就地标注，不删原文（保留裁决史）。

同类需加“勿据此实现”头的还有：`global-file-asset-design.md`（L303 “逐张 DROP 同名链各版表”、L405 “一版一行”讨论）、`duckdb-ownership-m6-slimming.md`（全局 RW 挂载方案已被退役）、`global-reference-design.md` 的表半部分（被 `table-asset-snapshot-design.md` 取代，文件自己已写）。

`file-asset-cas-design.md` L407：“显式裁剪…**版本行保留**，`content_pruned=true`” —— 现无文件裁剪入口（README §5：文件所有版本默认永久保留），建议标注“未实现 / 已放弃；文件内容不裁剪”。

### 3.3 文档层级与垃圾（P2）

| 文档 | 日期 | 判断 | 建议 |
| --- | --- | --- | --- |
| `README.md`（模块入口） | 11-12 快照 | 与 `analytics-resource-architecture.md` 大量重复，且都停在 11-12 | 二选一留“模块入口”，另一份降为历史；入口只留边界 + 代码地图 + 文档索引 |
| `analytics-resource-architecture.md` | 11-12 快照 | D2（`Analysis` 落 `analysis.duckdb`）/ D4（按 `keep_versions` 裁历史表）/ §385（默认留 5 份）与现模型冲突 | 回写 D2/D4 或加“已被 §D4′ 取代” |
| `analytics-resource-dev-plan.md`（157KB） | 11-13 | §0 进度记录有史料价值，其余是过期刀号 | 标“历史进度记录”，不再作为任务清单 |
| `analytics-resource-user-guide.md` | 11-13 | 仍写“八个对话框 / 三种类型”，与两档 kind、⋯ 三项不符 | 要么重写，要么标“历史版使用手册” |
| `analytics-resource-showcase.md/.html` | 09-21 | 对外展示稿，“三种存档类型 · 八个对话框” | 删除或移 `docs/reports/` |
| `analytics-resource-prototype.html` + `prototypes/` | 11-07 | 交互稿仍含旧面板头四项 / 三 kind | 保留作交互史，加“UI 已变”横幅 |
| `analytics-resource-version-diff-plan.md` | 10-28 | 自己写“已实现” | 移 `docs/reports/` 或标“已完成” |
| `analytics-resource-audit-2026-11-27.md`、`-r2`、`asset-file-table-route-audit-2026-11-27.md`、`asset-table-file-business-dataflow.md`、`analytics-resource-minimal-completion-plan-2026-11-27.md` | 11-26/27 | 过程审计与已执行计划，机制描述停在 parquet 之前 | 统一移 `docs/reports/`（过程资料），目录内只留现状文档 + 定稿设计 |
| `analytics-resource-prototype.autofix-backup-*.html`（2 份，228KB） | 10-22 | 编辑器自动修复备份 | **直接删除** |
| `analytics-resource-group-design-notes.md` | 11-25 | 讨论纪要，自己已标“未落代码” | 保留，加“纪要，未实施” |

## 4. 执行结果（2026-12-28，只动注释与文档）

按“只允许动注释和文档”的口径执行，未改任何逻辑：

1. **刀 1（注释）**：A1–A9 全部落地，另补 4 处同一旧口径的注释
   （`resource_view/mod.rs:230`、`resource_host/detail_actions.rs:448`、`jobs/global.rs:82`、`:214` 的“表型复制旧表 / 文件型复制旧副本”）。
   文件：`src/jobs/{version,global}.rs`、`src/resource_host/{mod,detail_actions}.rs`、`src/present/{rows,detail}.rs`、
   `src/model/kind.rs`、`src/global/{delete,sql}.rs`、`src/resource_view/mod.rs`、`Cargo.toml`。
2. **刀 2（README）**：B1–B9 全部落地；§7 标题改为“一版一份不可变快照”，并重写表型 `KeepVersions`、
   `purge_global`、`restore_global_table_version`、表型升级四行。
3. **刀 3（docs）**：7 份死链 banner 换成“历史快照 + 现状指向 `table-asset-snapshot-design.md` / `file-asset-cas-design.md` / crate README”；
   `table-asset-snapshot-design.md` 加 12-10 修订头并就地划掉“不导出 parquet”、全局 `rds_archive` 两处；
   `global-file-asset-design.md` 加“已被取代”头（含 §8.1.2 DROP）；`duckdb-ownership-m6-slimming.md` 加“历史草案”头；
   `file-asset-cas-design.md` §7.1 的显式裁剪标“未实现”；architecture 的 D2 / D4 / §385 D4 就地回写。

**未执行（保持现状，理由）**：

- autofix 备份（2 份 html）在 `main` 上**本就不存在**（只出现在 `feat/doc-result-workspace` 的工作树里，且未被跟踪），无需删除。
- 过程审计 / 已执行计划**未移动**到 `docs/reports/`：`docs/architecture/README.md`、`i18n.md`、`ui-constraints.md` 等多处引用这些文件名，移动会让引用断链。
- UI 文案（`detail_view/actions.rs:180` 的 `tr(...)`、`dialogs/version/render.rs:348`）未改：属产品文案，不是注释。
- `analytics-resource-prototype.html` / `showcase.html` 未做逐行比对。

## 5. 仍建议后续处理

1. `analytics-resource-architecture.md` 的正文（§2.2 / §5.2）仍按 11-12 的模型展开，本次只在裁决摘要里回写；若要正文级回写需另开一刀。
2. 模块入口 `docs/architecture/analytics_resource/README.md` 与 `analytics-resource-architecture.md` 内容重复度高，建议后续合并为“入口 + 裁决史”两份。
3. UI 文案里的“历史版本的表仍在全局库 / 会复制旧表”与“副本已裁剪”建议随下一次界面改动一起改（需要过 UI 评审，不属于本次范围）。

## 6. 未覆盖

- `analytics-resource-prototype.html`、`prototypes/*.html`、`showcase.html` 三个大 HTML 未逐行比对（只按标题与版本号判断）；若要做像素级核对需另开。
- `crates/analytics_resource/tests/panel_window.rs` 中 2 处“副本已裁剪”用例注释属**存量内容标记**语境，未列为改错。
