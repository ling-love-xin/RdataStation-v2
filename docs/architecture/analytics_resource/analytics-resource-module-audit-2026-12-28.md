# 资产库（M6 `analytics_resource`）模块整体审计 · 2026-12-28

> 审计对象：`crates/analytics_resource`（M6 资产库 / 分析存档）。
> 快照：`main` @ `21d84007`（当日清理提交之后），代码未改动逻辑。
> 方法：只读调查（SCOPE → ROUTE → EFFECT → BREAK → SHIP），逐条给 `文件:行` 证据。
> **未执行**：`cargo test`、UI 实机、逐行通读 49,780 行；覆盖与未覆盖见 §6。

## 0. 规模与证据边界

| 项 | 实测 | 说明 |
| --- | --- | --- |
| 生产源码 | 176 个 `.rs`，49,780 行（含内联测试） | `src/**` |
| 集成测试 | 2 个文件，2,965 行 | `tests/panel_window.rs`、`tests/dialog_window.rs` |
| 用例属性 | 338 个（`#[test]` 205 + `#[tokio::test]` 133） | grep 计数，非 `cargo test` 实数 |
| 本审计实际精读 | 约 20 个核心文件（store / global / service / jobs / payload / table_asset / 视图三层抽样） | 其余按 grep 定位后定向读取 |

审计口径：**confirmed** = 本轮读到代码直接支撑；**inferred** = 由代码结构推断、未运行验证。

## 1. 结论摘要

| 级别 | 数量 | 主题 |
| --- | --- | --- |
| P1 | 2 | 磁盘只增不减：CAS 表快照回收未接线；存量全局表形态永不回收 |
| P2 | 5 | 刷新成本随库规模线性增长；文件资产双份落盘；i18n 断档 + 文案与模型不符；依赖边界例外未登记；README 一处措辞不准（已修） |
| P3 | 5 | 迁移清单手工并集无守护；覆盖不均；静默失败；旧口径注释残留（本轮清 13 处）；架构文档正文仍停在 11-12 模型 |

整体判断：**事务与版本链的正确性设计扎实**（见 §4），主要风险不在"数据会不会写坏"，而在**长期运行后的磁盘与刷新成本**，其次是**文案/注释与现实现脱节的收敛速度**。

## 2. P1：磁盘只增不减

### P1-1 全局表 parquet 快照的 blob 回收没有接线（confirmed）

- `table_asset/sweep.rs:1-16` 的模块文档写得很清楚：parquet 快照内容寻址，跨版本/跨项目/全局共享，**只能整库扫可达集后再删**；`reachable_shas(db_paths)`（`sweep.rs:43-79`）要求把所有 `project.db` + `global.db` 一起扫。
- 但生产路径**没有任何调用方**：全仓 grep `sweep(` / `reachable_shas` 只命中该文件自身与它的 5 个单测。
- 回收入口 `jobs/mod.rs:503-535` `maybe_run_table_gc` 只跑 `run_table_gc` 与 `run_file_gc`。
- `run_file_gc`（`jobs/file_gc.rs:16-32`）只处理 `payload::cas::CasStore`；`CasStore::gc`（`payload/cas.rs:426-499`）只扫 `manifests/` 与 `blobs/`，**不含 `cas/tables/`**。
- 而 `global/gc.rs:53-56` 的注释宣称"字节回收交 `TableCas::sweep`"。

**影响**：全局表每次内容变化升级都会产出新 parquet（内容寻址，同内容才复用）；`prune_version_tables` 永久删除只删版本行/登记，`jobs::table_gc` 只结算快照元数据 → **blob 永远留在 `{system}/cas/tables/`**。长期使用 = CAS 无界增长，且没有任何界面能观测到这部分占用。

**建议**：单独加一个"parquet 表 CAS 回收"作业。注意两个闸门（`sweep.rs:12-15` 已写）：可达集必须覆盖**所有已知项目库 + 全局库**，只给当前项目库会误删其他项目的 blob；先 `dry_run` 把将删清单写进日志/诊断面板，跑一两个版本再开真删。

### P1-2 存量"全局表形态"快照永不回收（confirmed）

- `global/gc.rs:53-56`：`rds_global.rds_archive.arc_*` 那类表形态，"catalog 已退役、没有连接能 DROP 它，所以同样只结算元数据"。
- `global/promote.rs:175-179` 也确认新升级不再产生表形态。

**影响**：12-10 之前升级过的全局资产，其历史快照物理表永久占盘；这部分只能在"某天重新打开全局 DuckDB 做一次性清理"时解决。

**建议**：要么写进 known-issues（明确"老库不回收"），要么做一次性维护动作：临时挂载全局 catalog → 删除无引用的 `arc_*` → 卸载。当前两者都没写，属于**未声明的债**。

## 3. P2：成本与一致性

### P2-1 刷新是全量重算，随库规模线性增长（confirmed）

一次 `run_refresh`（`jobs/refresh.rs:200-318`）里至少四段与行数/文件数成正比的活：

1. `IndexRepair::scan()`（`:208-211`）—— 扫描本体、算 sha256；
2. `load_previews`（`:232`、`:407-439`）—— 逐行读文件头；
3. `restorable_versions`（`:154-177` 附近）—— 每个有历史的文件资产单独查一次 manifest 索引；
4. `load_global_view`（`:343-399`）—— 每个全局资产各查一次表版本链 / 文件版本链。

而"任何动作完成后都刷一次"：`jobs/mod.rs:470-498` 的 `refresh_after_op` 覆盖分发、引用、固化、删全局、恢复版本等。

**影响**：资产库到千行 / GB 级后，动作后的列表回填延迟会明显（工作线程排队，不卡 UI，但体感是"点了以后列表半天不动"）。

**建议**（按性价比排序）：① 索引扫描加 mtime+size 缓存，只对变化的文件重算 sha256；② 预览、版本链、业务断言改为"打开详情时按行查"，列表只带计数；③ 动作后只做增量 patch（已知新增/删除的那几行）。

### P2-2 文件资产双份落盘（confirmed，设计选择）

`service/archive.rs` 的归档路径同时把本体物化到 `resources/<rel>` 并写入 CAS（注释口径"本体在 `resources/` + CAS"）。

**影响**：单个文件资产约占 2× 磁盘。对"资产库要长期留档"的定位可以接受，但 README 没有量化这条代价，用户侧也无从得知。

**建议**：README §5 补一句"文件资产占用 ≈ 2× 原文件（本体 + CAS）"，或在诊断面板给出实际占用。

### P2-3 i18n 断档 + 文案与模型不符（confirmed）

`detail_view/body_sections.rs` 同一张卡里混用两种写法：

- `:446`、`:450` 用 `tr("当前版本")` / `tr("历史版本")`；
- `:400-420` 的"时间 / 大小 / 内容指纹 / 变更 / 内容副本"、`:416-419` 的"在位，可还原 / 已裁剪，只剩登记"、`:455-462` 的"内容副本已被保留策略裁掉，只能看登记信息"**全是裸中文**。

而且"被保留策略裁掉"描述的文件副本裁剪，按 `file-asset-cas-design.md` §7.1 的标注**当前并未实现**——不可回退的真实原因是 manifest 缺失。

**建议**：与下一次界面改动一起过：统一走 `tr()`，文案改成"内容不在（manifest 缺失）"这类可解释现状的说法。

### P2-4 依赖边界例外未登记（inferred）

`Cargo.toml:50-53` 直接依赖 `insight`（M8 feature）与 `opener`；`resource_host/mod.rs:94`、`resource_host/detail_actions.rs:47/77/166/208/235` 使用 `insight::SampleSource`。

`rds-architecture` skill 的硬约束是 `Feature crates → engine, shared, gpui-kit, workbench_shell`，Feature 间协作走 command / event / shared service。依赖的是 model 类型不是 view，**不构成硬违规**，但这是"Feature → Feature"的例外，文档里没有登记。

**建议**：要么在 crate README 里写一句"为什么依赖 insight（`SampleSource` 是取样来源的公共契约）"，要么把它上移到 `shared`。

### P2-5 README "覆盖 = 追加一版"缺前提（confirmed，本轮已修）

`global/promote.rs:286-297`：`previous.manifest_id == manifest.manifest_id` 时**直接返回当前版，不追加**。README 原文只说"覆盖 = 同一 `asset_id` 追加一版"，已在本次审计中补上"内容相同短路返回当前版"。

## 4. 设计上做得对的地方（不作为问题）

- **事务边界**：写路径统一 `BEGIN IMMEDIATE` / `unchecked_transaction` + `affected == 0` 守卫 + 显式 `ROLLBACK`（`store/table_asset.rs:396-485`、`store/resource/write.rs`、`store/folder.rs`、`store/resource/trash.rs`、`store/semantics.rs`）。
- **版本不可变 + 内容寻址**：`append_global_table` 只追版本行、不软删旧登记；恢复 = 追加新版本指向旧快照（零复制）；`manifest_id` 只由 schema + 数据指纹决定（`table_asset/manifest.rs:225-234`）。
- **CAS 写入安全**：写 staging → 校验 sha256 → `fs::rename` 原子转正（`payload/cas.rs:404-416`）；GC 有 grace + "解析失败的 manifest 一律保留"（`:418-425`）。
- **行序无关指纹是有意设计**（`table-asset-snapshot-design.md:211-222`），不是缺陷。
- **视图层零裸值**：`resource_view/` + `detail_view/` + `dialogs/` 里 `px(` 与 hex 命中数均为 **0**（grep 实测），尺寸全走 `ui.rs` / `workbench_shell::ui`。
- **宿主桥注入**：`resource_host` 用 `ResourceHostBackend` 注入草稿箱候选，避免反向依赖 scratchpad（`Cargo.toml:48-49`）。

## 5. P3：工程债

1. **迁移清单手工并集无守护**：`store/schema_sql.rs` 的常量要手工跟 `crates/store/migrations/project_meta/*.sql` 同步，文件注释自述"补 037 之前漏了 033，报 no such column"。建议加一条测试：比对目录里的迁移编号集合与常量包含的表/列，漏一个就红。
2. **测试覆盖不均**：338 个用例集中在 model / present / store / service；`resource_host`（6 个文件）只有 `archive_actions.rs` 5 个用例；`global/distribute.rs` 无直接用例；UI 集成只有 2 个文件。分发失败回滚、取回冲突这类"要真机才碰得到"的路径主要靠人工验收。
3. **静默失败无观测**：`let _ = inner.execute_batch("ROLLBACK")`（`store/table_asset.rs:481-483`）、`let _ = std::fs::remove_dir(...)`（`global/delete.rs` 的 purge 尾部）、staging 清理失败只 `error!`。回滚本身失败时不带任何字段进日志，出问题只能靠"数据看起来不对"。
4. **旧口径注释残留**：本轮审计顺带清掉 13 处仍把本体写成"全局 DuckDB"的注释（`jobs/mod.rs`、`jobs/global.rs`、`jobs/version.rs`、`resource_view/mod.rs`、`list_delegate/{mod,menu}.rs`、`global/{mod,distribute}.rs`、`model/{kind,affordance}.rs`、`table_asset/parquet.rs` 模块头）。
5. **架构文档正文仍停在 11-12 模型**：`analytics-resource-architecture.md` 的 §2.2 / §5.2 正文没有正文级回写（只在裁决摘要 D2/D4 与 §385 就地标注）。

## 6. 未覆盖 / 需要运行才能定的

- 未跑 `cargo test` / `cargo clippy`；本文所有"数量"结论来自 grep 与文件统计。
- 未实机验证：面板刷新耗时、分发/取回失败路径的 UI 表现、GC 实际释放量。
- 未逐行通读 `resource_view/`、`dialogs/` 的渲染代码（约 1.2 万行），只按 i18n / 裸值 / 文案三类 grep 抽样。
- 未核对迁移与代码列名的全量对照（只按表名/索引进出对过 analytics 相关的那十几份）。
- 未审计 `insight` / `opener` 侧的契约与失败语义。
- 未审 HTML 原型（`analytics-resource-prototype.html`、`showcase.html`）。

## 7. 建议的下一步（按收益排序）

1. **接线 parquet 表 CAS 回收**（P1-1）：先 dry_run 出清单，确认可达集覆盖全部项目库 + 全局库，再开删。
2. **给存量表形态一个明确说法**（P1-2）：写进 known-issues，或做一次性维护动作。
3. **刷新做增量**（P2-1）：mtime+size 缓存 + 版本链按需查。
4. **清 UI 文案/i18n 债**（P2-3）：跟下一次界面改动一起过评审。
5. **补一条迁移清单守护测试**（P3-1）：成本低、能防"新库能跑、老库报 no such column"。
