# 联邦查询模块 · 模块入口

> 本文只提炼**特点 / 边界 / 代码地图 / 硬约束**；细节一律指向本目录内文档，**不复制设计**。
> 状态：**第一期（T1.1～T1.6）与 T3.2（L2 挂载路径）均已完成（2026-09-18）**——编辑器里选
> 「执行位置：联邦」能跑跨源 join，**L1（MySQL / PG / SQLite / DuckDB）与 L2（Oracle）同池**，
> 「源清单 ▾」能看到并维护源（重挂 · 换主源）。剩余：扩展的显式安装动作与进度（T3.1 后半）、
> SQL Server 真机（T3.3 待通知）、第二期 L3 桥接。
> 进度与验收见 `federation-dev-plan.md`；凭据与 Secret 的实测台账见架构 §8。
> **公共入口与数据对象面板**：「联邦 / 二次分析 / 洞察共用一个分析入口与一套 DuckDB 资源」的方案见
> `federation-entry-design.md`（§11 入口口径定稿、§12 数据对象面板规格）；逐刀进度见 `federation-entry-handoff.md`。

## 1. 模块特点

### 产品行为

| 特点 | 含义 | 出处 |
| --- | --- | --- |
| **只读是硬边界** | 外部源一律 `ATTACH … (READ_ONLY)`；本地临时对象（分析用的“变量”）照常允许。**L2 例外**：扫描器不接受 `READ_ONLY`，改由会话层拒写（保守判据）+ 编辑器闸门 + 只读账号 | 架构 D1、D14 |
| **联邦 = 一条连接上的“挂载状态”** | 不是独立连接：连接的主人是分析会话（1c），临时对象因此天然共享 | 架构 D2 |
| **主源语义** | 未限定表名**只在主源解析**；跨源写 `<别名>.<schema>.<表>`（**L2 源是两段：`<别名>.<表>`**）；两源同名时报错不猜 | 架构 D3、原型 §4 |
| **L2（社区 scanner）与 L1 不同形** | Oracle 这类：凭据**只能走会话级 Secret**（不落盘，重挂时重建）、**不带 `READ_ONLY`**（写保护靠会话层 + 闸门 + 只读账号）、限定名**两段**；扩展从 **community 仓库**装；且**只做联邦源、不做本地加速** | 架构 D14 / §2.1 |
| **三层策略** | L1 官方 scanner（mysql/pg/sqlite）→ L2 社区 scanner（mssql/oracle_scanner…）→ L3 桥接兜底（拉数 → 临时表） | 架构 §2 |
| **扩展显式管理** | 关掉 DuckDB 的自动安装/自动加载（实测默认全开，会静默联网）；装到应用目录、可离线预置 | 架构 D4 |
| **凭据随连接串进 `ATTACH`** | 扫描器**不认** Secret（真机实测）；口令只在内存里传，出引擎前一律脱敏（`accel::scrub_credentials`） | 架构 D11 |
| **源 = 开了「DuckDB 直连」的连接** | 一个开关管“本地加速 + 联邦源”（不另设开关）；源从**连接记录**组装，**不要求已连接**——无原生驱动的库（Oracle）也靠这条进来 | 架构 D15 / D16 |
| **会话按源清单缓存** | 同一个连接上的文档共享一条联邦会话；换主源不重建，源清单变了才重建 | 架构 D12 |
| **状态如实** | 挂不上的源留在清单里并带原因；一致性（非事务快照）与代价（扫描 / 拉取行数）都能看见 | 架构 D8、原型 §5 |
| **部分可用好过整体失败** | 一个源挂不上，其余源照常可用；查询用到它时给带源名的可读错误 | 架构 D6 |

### 工程与文档

| 特点 | 含义 | 出处 |
| --- | --- | --- |
| **不新建 crate** | 无独立状态与生命周期、使用方只有 editor（经 engine）→ 在 `engine/duckdb/` 下独立成目录 | 架构 D9 |
| **复用而不是另起** | 会话基建复用 `accel.rs`（`MOUNT_LOCK` / 旁路回执 / 写保护双保险）；临时表复用 `analysis.rs`；扩展复用 `extensions.rs` | 架构 §3 |
| **选型有实测** | 三层选型的依据是 `crates/engine/tests/duckdb_extensions_probe.rs` 的实跑结论（不是文献） | 该探针 |
| **先文档后实现** | 本目录四份文档先行；每一期的验收口径写死在 `federation-dev-plan.md` | 本文档目录 |

## 2. 边界

**做**：多源挂载与别名 · 主源与表名解析 · 只读跨源查询（join / union / 派生表）· 按源刷新表清单 ·
源清单与状态呈现 · L3 桥接（拉数 → 临时表）。

**不做**：

- **跨源写**（写源库对象）——写语义未定义就不开放；本地临时对象不受限；
- **跨源事务 / 快照一致**——各源各自时刻的数据，界面要如实标“非事务一致”；
- **自动联网装扩展**——一律显式装、状态可见（默认值会静默下载，必须关）；
- **ODBC 通道**——1.5.5 时代 DuckDB 没有 ODBC 扫描器；**2.0.1 的扩展清单里已出现 `odbc_scanner`**（未安装、连通性未实测，见 `dependencies/duckdb-2.0.1-upgrade-report.md` §11）。结论仍是**不做**：要用户侧装 ODBC 驱动、多一格分发矩阵，收益不如 L1 / L2 scanner 与 L3 桥；
- **ADBC**——可选层，等“两种 scanner 都没有、但有 ADBC 驱动”的库出现再接。

**第一期的一条硬口径**：联邦档要求**两个以上**已连接、开启「DuckDB 本地加速」的连接——
联邦与本地加速的区别就是“跨源”，只有一个源时两者是同一件事（门控与执行路径同一口径，
原因写在两处行尾）。

## 3. 代码地图

| 职责 | 落点（✅ = 已有，🟡 = 待做） |
| --- | --- |
| 模块入口与硬约束 | `crates/engine/src/duckdb/federation/mod.rs`（✅） |
| 旧实现（四类源 / 进程内状态） | `.../federation/legacy.rs`（✅ 迁入，标“已被取代”，待 `session.rs` 覆盖后退役） |
| 源登记与状态快照 | `.../federation/registry.rs`（✅ 别名三件套 / 挂载状态 / 会话快照） |
| 多源会话与挂载 | `.../federation/session.rs`（✅ 多源只读挂载 + 按 owner 取**分析实例里的会话**（真值只有一份，2026-11-26 起不再自持缓存）+ 按源刷新 + **L2：`ensure_secret` / `attach_source` / `write_refusal`**） |
| L2 凭据（会话级 Secret） | `.../federation/registry.rs`（✅ `SourceSecret` + `oracle_secret_from_url`：`oracle://…/服务名` → `CREATE SECRET`） |
| 联邦档执行路径 | `crates/editor/services/src/sql/federation.rs`（宿主侧组装：源清单 / 别名 / 主源 / 没参与；真开会话仍在引擎 `analysis::kernel::open`。M6 前的 `ports/editor_exec/federation.rs` 已删） |
| 源清单（数据 / 挂载态） | `crates/engine/src/duckdb/federation/{registry.rs, session.rs}`（`FederatedSource` / `MountState` / `attach_source` / `write_refusal`） |
| 源清单（视图 / 动作） | `crates/editor/ui/src/chrome/executor_picker.rs`（执行器与通道下拉）+ `crates/workbench/src/components/data_objects/`（源清单与 `SourceAction`）；旧 `editor/view/host.rs::render_sources_picker` 已随 M6 删除 |
| 联邦档门控 | `crates/editor/services/src/sql/channel.rs::writes_source_object` 等纯判据（真值：≥ 2 个可挂连接且开关打开才允许切联邦档） |
| 凭据台账与脱敏 | `crates/engine/tests/federation_credentials_probe.rs`（✅）+ `accel::scrub_credentials` |
| L2 装扩展（社区仓库） | `accel::{extension_repository, install_sql}`（✅ L2 带 `FROM community`） |
| L2（Oracle）真机台账 | `crates/engine/tests/oracle_probe.rs`（✅ 装/载 · Secret · 目录两段名 · 表函数 · 跨源 · **只读不可用**） |
| L2 联邦路径真机验收 | **当前无对应用例**：旧 `crates/workbench/tests/oracle_federation.rs`（Oracle × MySQL 跨源 / 挂载 / 重挂 / 写拒绝）随旧 crate 在 M6 删除（备份标签 `backup/m6-pre-delete-old-crate-20261130`）；新栈真库覆盖是待补项，见 `../editor/editor-progress.md` M6-2b |
| L3 桥接（拉数 → 临时表） | `.../federation/bridge.rs`（🟡 第二期） |
| 单源加速会话（复用对象） | `crates/engine/src/duckdb/accel.rs`（✅） |
| 扩展安装与状态 | `crates/engine/src/duckdb/extensions/mod.rs`（✅） |
| 临时表生命周期 | `crates/engine/src/duckdb/{analysis.rs, temp_table.rs}`（✅） |
| 通道档位（编辑器侧） | 枚举与能力位在 `crates/exec-channel`（`ExecChannel`，经 `crates/editor/model/src/channel.rs` 出口）；可用性与写拦截在 `crates/editor/services/src/sql/channel.rs` |
| 选型实测探针 | `crates/engine/tests/duckdb_extensions_probe.rs`（✅） |
| 数据对象面板（DuckDB 视角全览，规格见 `federation-entry-design.md` §12） | `workbench/src/panels/data_objects_tab.rs` + `workbench/src/components/data_objects/`（✅ 2026-11-18：四形态分组（源/持久表/文件/临时表）、源行展开表/视图叶子、**加速档不占源段**（只在连接行写「已挂载」；2026-11-27 起判据 = 驱动能力 + 项目登记，连接开关已删）、加源文件线+连接线；未加载草稿与 tmp_i_/tmp_m_/tmp_p_ 均不进清单） |

## 4. 改这个模块前必须遵守

1. **只读**：外部源只用 `READ_ONLY`；写拒绝在引擎侧与编辑器侧**各一道**（双保险）。
2. **不新造连接模型**：多源挂载是 `accel.rs` 会话模型的推广；`MOUNT_LOCK`、旁路回执、
   `USE` 解析表名都照用，不另写一套。
3. **主源唯一**：未限定名只在主源解析；同名表必须报错。
4. **扩展显式管理**：`autoinstall_known_extensions` / `autoload_known_extensions` 关掉；
   `extension_directory` 钉在应用数据目录（`SET` 已实测生效，扩展落 `<目录>/v<内核版本>/`）。
5. **资源边界**：会话设 `memory_limit` / `temp_directory` / `max_temp_directory_size`。
6. **取消要传到源库**：DuckDB `InterruptHandle` + 各源驱动 `cancel`，只断一边就是假象。
7. **凭据只在内存里传，出错就脱敏**：L1 的 `ATTACH` 串**带凭据**（扫描器不认 Secret）、L2 的凭据进**会话级 Secret**（不落盘）；
   错误文本出引擎前过 `accel::scrub_credentials`；`ConnectionInfo.url`（脱敏）**不能**喂给 `ATTACH`。
8. **L2 源与 L1 不同形**（架构 D14）：凭据走**会话级 Secret**（`ATTACH '<secret>'`）、**没有 `READ_ONLY`**（→ 写拒绝靠
   会话层 `write_refusal` + 编辑器闸门 + 只读账号；拒要**保守**：宁可多拒一句，不能漏真写）、限定名是**两段**
   （`<别名>.<表>`）；装扩展要走 **community 仓库**；**L2 只做联邦源**（`local_accel_support` 拒绝本地加速）。
9. **源从记录组装**（架构 D16）：`federated_plan` 读连接记录 + 运行态，交给 DuckDB 前把 scheme 归一
   （`accel::normalize_scheme`：`mysql_native://` → `mysql://`）；驱动 id 不能当 scheme 用。
10. **状态如实、命名如实**：徽标写“联邦”不写“快照”；桥接数据标“拉取于 HH:MM 的副本”。
11. **零裸值**（视图层）：颜色走主题 token、尺寸进 `ui.rs`（契约测试会拦）。
12. 注释与文档用简体中文，说明意图与取舍（不复述代码）。
13. `cargo` 命令固定 `-j 2`。

## 5. 测试与验证

```sh
# 选型实测（联网一次；装到 target/duckdb-extension-probe/，不碰 ~/.duckdb）
cargo test -p rds-engine -j 2 --test duckdb_extensions_probe -- --nocapture --test-threads=1

# 模块单测（源登记 / 会话缓存 / 别名 / 脱敏）
cargo test -p rds-engine -j 2 --lib -- federation

# 凭据路径真机探针（脱敏串为何不行 · Secret 为何不靠它 · 错误文本脱敏）
RDS_TEST_MYSQL_URL='mysql://root:root@192.168.3.138:3306/mysql' \
  cargo test -p rds-engine -j 2 --test federation_credentials_probe -- --nocapture --test-threads=1

# 多源真机：MySQL + SQLite 同会话跨源
RDS_TEST_MYSQL_URL='…' RDS_TEST_SQLITE_PATH='D:\FossilT\T.fossil' \
  cargo test -p rds-engine -j 2 --test federation_probe -- --nocapture --test-threads=1

# L2 真机：Oracle（建/删自己的探针表，不碰用户对象）
RDS_TEST_ORACLE_URL='oracle://devuser:***@192.168.3.138:1521/XEPDB1' \
  RDS_TEST_SQLITE_PATH='D:\FossilT\T.fossil' \
  cargo test -p rds-engine -j 2 --test oracle_probe -- --nocapture --test-threads=1

# 联邦档执行路径（编辑器侧：源组装 / 门控，纯逻辑，不起库）
cargo test -p rds-editor-services --lib -j 2

# 说明：旧的两条工作台真机用例（--test federation_sources / --test oracle_federation）
# 随旧 crate 在 M6 一起删除，现无对应用例；新栈真库覆盖挂在
# docs/architecture/editor/editor-progress.md 的 M6-2b 待补项。
```

## 6. 文档地图

| 文档 | 回答什么 |
| --- | --- |
| `README.md`（本文） | 这个模块是什么、边界在哪、代码在哪、不能碰什么 |
| `federation-prototype-design.md` | 长什么样：源清单 / 主源 / 错误呈现 / 代价与一致性怎么给用户看 |
| `federation-architecture.md` | 为什么这样设计：三层选型（含实测证据）、关键决策、已知问题权威清单 |
| `federation-dev-plan.md` | 怎么落地：分期与任务表、验收口径、进度记录 |
| `federation-entry-design.md` | 公共分析入口怎么共用会话：`AnalysisSession` 模型 / 三分法来源 / **§11 入口口径定稿 / §12 数据对象面板规格（面板归属此文档）** |
| `federation-entry-handoff.md` | 接到哪一步：已定裁决 / 逐刀进度（§8）/ 禁令与坑 |
| `prototypes/entry/`（索引见其 `README.md`） | 界面原型 7 张：根 3 / 叶 5 映射、对象树与搜索规范（06）、面板（07）、编辑器联动（09）、加源（01） |
| `archive-analytics-table-handoff.md` | 一次性修正交接：存档三档不覆盖「本体 = 项目分析库持久表」的事实与改动点 |

## 7. 下一步

T3.2 已收圆（Oracle 能真的挂进联邦会话，真机验过）。接下来：

1. **T3.1 后半**：扩展的显式安装动作 + 进度（现在仍是执行时装、失败原因入状态门控）；
2. **SQL Server 真机验收**（T3.3，等用户通知驱动 / 端点——代码口径写死“待真机”）；
3. **第二期 L3 桥接**（拉数 → DuckDB 临时表）：任务清单见 `federation-dev-plan.md` §2。
