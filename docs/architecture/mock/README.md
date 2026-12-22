# Mock 数据生成（M7）— 模块入口

> 本文件是 mock 模块的**入口**：先读这个，再按需进入同目录的设计稿 / 架构 / 使用手册。
> 约定遵循 `docs/architecture/README.md` 的「模块文档集约定」。

## 一句话定位

**把「表结构」变成「可用的测试数据」**——用户在工作集里设计**表**（列 + 生成器 + 表级参数），
在 DuckDB 分析引擎生成模拟数据，再经**显式出口**落地（落库 / 导出 / 草稿箱）；
**数据只进分析引擎，绝不回传源库**（M7 硬约束）。

**落库 = 入库/进资产库**（出口之一，不是必须）：写的是 `{项目}/.RSmeta/analytics.duckdb`。
工作集里的表落默认 schema `mock`；场景集落「场景名 = schema 名」建出来的 schema。
导出到文件、存草稿箱**都不落库**。

## 三层模型（M3 定稿）

| 层 | 是什么 | 不是什么 |
| --- | --- | --- |
| **表**（最小单元） | 一张表的设计：表名 + 行数 / 种子 / 语言 + 列定义；生成后带自己的结果与状态 | 不是一个"场景里的副本"——表只有一份，可被多个场景引用 |
| **工作集**（有且只有一个） | 本项目所有已设计的表，按创建顺序排列 | 不是"多套工作集"；默认显示全部表，选中场景时只显示该场景的表 |
| **场景**（容器，类比 schema） | 一个名字 + 「引用哪些表」+ 场景级 seed/locale；落库时建同名 schema | 不拥有表、不存表参数；**删场景只删容器，不动表** |

表间关系**只是逻辑关系**：真身在 `ColumnDef.dependency`（`ref_table` / `ref_column` 按表名存），
不落 FK、不建外键；编辑入口只有一个——列编辑对话框「属性 · 引用（跨表）」下拉（候选 = 工作集里
**有自增列**的表，父表不在工作集时属性区给警示行）；改名时入边自动重定向（`retarget_references`），
删表时清入边，清不干净的（比如父表被移出场景）由 `scene_dangling` 在生成前提示。

## 界面口径

**右栏四区**（自上而下，`#mock-panel-scroll` 单一滚动区）：

| 区 | 内容 |
| --- | --- |
| 工具栏 | `＋表` / `＋场景` / 表名搜索框 / 计数提示 |
| 工作集 | 唯一的表清单；每行＝状态点 + 表名 + 行数 + 勾选框（多选）；选中场景时只列该场景的表 |
| 场景集 | 默认场景 + 各场景；每行＝勾选框 + 名字 + 编辑 / 删除 + 场景出口 |
| 历史 | **运行日志**（跑过什么、结果如何：重放 = 填回种子与语言 / 删除） |

**中央五段**（一张表一个 tab，身份是表 id `table:{id}`；①②③ 三段可拖拽分栏）：

| 段 | 内容 |
| --- | --- |
| ① 表名 + 表级参数 | 表名 / 行数 / 种子 / 语言（表级；缺省跟随场景级） |
| ② 列构造 | 列工具栏（加列 / 预设 / 搜索）+ 字段行（类型 / 生成器 / 可空 / 唯一 / 引用） |
| ③ 数据预览 | 预览表（同源取样）+ 空态 + 生成主按钮 + 预览行数菜单 |
| ④ 出口栏（固定底部，不参与分栏） | 生成 / 落库 / 导出 / 存草稿箱 / 取消 + 状态行 |

**出口三粒度**（都只认结果 `MockGenInfo`，不读表配置）：

| 粒度 | 动作 |
| --- | --- |
| 单表（中央底栏） | 生成 / 落库（→ `mock` schema）/ 导出（CSV·Parquet·Xlsx·SQL INSERT）/ 存草稿箱 / 取消 |
| 多选表（工作集底栏） | 批量落库（→ `mock` schema）/ 批量存草稿箱 |
| 多选场景（场景集底栏） | 按场景模板一次生成（量纲是"张表"）/ 批量落库（→ 各场景同名 schema） |

## 特点速览

| 特性 | 含义 |
| --- | --- |
| 生成与写入分离 | 「生成」只产内存临时表 `temp_mock_*` + 预览；落库 / 落盘只能由出口按钮触发 |
| 元数据驱动 | 输入只有「列名 + 类型 + 生成器 + 可空/唯一」；未知类型一律退到可读默认值 |
| 只进不出 | 目标只有分析引擎（内存临时表 / `analytics.duckdb`）与项目文件；没有任何写入源库的代码路径 |
| 只取结构 | 与源库的**唯一沟通**是「表结构」，经元数据管理取（`NavCache` L2 → `MetadataService` 实时内省，cache-aside） |
| 落库经 parquet 中转 | 落库 = 临时表 `COPY` 成 parquet → 分析库 `read_parquet` 建表（`CREATE TABLE` / `CREATE OR REPLACE TABLE`）；**只有一条落库路径** |
| 不追加数据 | schema 内同表名只给两个选择：覆盖（`CREATE OR REPLACE`）或**用户自己填新表名**新建；没有「往已有表里加行」这回事——行数由参数决定 |
| 临时表随项目收敛 | 切项目时宿主清掉本进程的 mock 临时表（按前缀、以库为准），并作废面板里的旧预览 |
| 确定性可复现 | `seed` 固定即同序列（`StdRng`）；表级 seed/locale 优先，缺省跟随场景级 |
| 列名智能映射 | 四级优先：精确名 → 前后缀 → 模糊子串 → 类型兜底；置信度写回 `high` / `low` / `manual` |
| 后台任务 | 六种任务都在工作线程上跑：生成 / 场景生成 / 批量落库 / 导出 / 草稿箱 / 批量草稿箱 |
| 生成器目录穷尽派生 | 143 变体的分类 / 标签 / 参数规格由脚本从 `models.rs` 派生，新增变体编译失败强制补齐 |
| 数值分布族与时序 | 对数正态 / 泊松 / 指数 / 帕累托 / Beta / 二项 + 时序数值（起始值 + 趋势 + 周期 + 噪声） |
| 工作日历就在列上 | 仅工作日 + 工作周掩码（`1111100`）+ 跳过日期（节假日）+ 上班日期（调休）+ 工作时段窗口 |
| SQL 全量走构造器 | DDL/DML/DQL 一律 `engine::sql::SqlEngine` 生成，`format!` 仅保留给 DuckDB 专有 `COPY` |
| 文件命名 | 导出 / 草稿箱文件名 = **表名 + 扩展名**（无前缀、无时间戳）；撞名在落盘前追加 ` (2)`，绝不覆盖 |

## 边界

### 依赖方向（硬约束）

```
mock ──► engine ──► shared          （crate 依赖，见 crates/mock/Cargo.toml + lib.rs）
mock ──► gpui-kit                   （视图基础设施：面板 / 详情 tab / 对话框随 crate）
workbench ──► mock                  （宿主：实现 MockHost + 持面板与详情句柄）
```

- **允许**：用 engine 的内存 DuckDB（`DuckDBManager`）、SQL 构造器（`SqlEngine`）、元数据缓存
  （`metadata_cache`）、项目 SQLite 池（`project_db`）；用 shared 的 `error` / `models`；用 gpui-kit 写视图。
- **禁止**：mock 依赖 workbench / database（宿主能力必须经 traits 注入）；mock 自己拼 DDL/DML 字符串。
- **无上游模块**：mock 不依赖导航 / 编辑器 / 洞察；表结构由宿主经 `MockHost::import_columns` 送进来。

### 与相邻模块的关系

| 模块 | 关系 | 边界要点 |
| --- | --- | --- |
| M4 数据库导航 | 上游（输入结构） | 只消费「列名 + 类型」；结构由宿主编排读取 |
| M2 engine | 下游（执行与生命周期） | 临时表建在 engine 的进程级内存库；`register_temp_table` 注册，TTL/清理归 engine |
| M1 project | 持久化载体 | **设计态**（工作集表 / 列 / 场景 / 场景引用 / 自定义生成器）+ **运行日志** 落 `{项目}/.RSmeta/project.db`（迁移 `055_mock_workset.sql`）；产物落 `{项目}/scratchpad/mock/` |
| M5 草稿箱 / M6 资源 | 出口 | 草稿箱目录 `{项目}/scratchpad/mock/`；落库 = 分析库里的持久表（`mock` / 场景名 schema），**不做「资源注册」** |
| M8 洞察 | 无依赖 | 各自独立使用分析引擎临时表（`temp_mock_` / `temp_insight_`） |
| workbench | **唯一装配方** | `services/mock_generator.rs` 决定「从哪读结构、往哪写」；`components/mock_host.rs` 实现 `MockHost` |

## 代码地图（视图层已按三层模型切分）

| 文件 | 职责 |
| --- | --- |
| `crates/mock/src/models.rs` | 域模型：`MockTableConfig` / `ColumnDef` / `ColumnDataType`（13 类）/ `GeneratorConfig`（143 变体）/ `Locale` / `MockGenInfo` |
| `crates/mock/src/engine/` | `MockEngine`：生成（分批）/ 预览 / 导出 / 临时表生命周期 / 场景生成 / 取消 / `sanitize_identifier` / `unique_export_path`（落库都在装配层，见下） |
| `crates/mock/src/generators/` | `generate_cell`：143 变体 → 值（fake + 自建分布，确定性接入 `StdRng`） |
| `crates/mock/src/generator_catalog/` | 生成器目录（分类 / 中文标签 / 参数规格 / 默认构造）；脚本生成，**不手改** |
| `crates/mock/src/schema_map.rs` | `ColumnMapper` + `parse_data_type`（类型串唯一入口） |
| `crates/mock/src/mock_view/mod.rs` | 视图入口与共用 re-export（`FILE_FORMATS` 等） |
| `crates/mock/src/mock_view/contract.rs` | `MockHost` 契约（宿主能力注入点） |
| `crates/mock/src/mock_view/panel/mod.rs` | **状态层**：`MockTable` / `MockScene` / `tables` / `current` / `scenes` + 全部访问器 |
| `crates/mock/src/mock_view/panel/scenes.rs` | 工作集与场景的状态操作：加/删表、加/删场景、勾选、批量应用、引用重定向 |
| `crates/mock/src/mock_view/panel/view/` | **右栏四区渲染**：`mod.rs`（总装）/ `toolbar.rs` / `workset.rs` / `scenes.rs` / `history.rs` / `form.rs` |
| `crates/mock/src/mock_view/panel/{actions,columns,preview,sinks,jobs,history,store,dialogs}.rs` | 动作 / 列操作 / 预览取样 / 出口 / 任务泵 / 运行日志 / **设计态加载与静默落盘** / 三个语义对话框 |
| `crates/mock/src/mock_view/detail/render.rs` | **中央四段渲染**（表名 / 表级参数 / 列构造 / 预览 / 出口栏，三段 `v_resizable`） |
| `crates/mock/src/mock_view/detail/{mod,fields,params,column_edit,column_dialog,preview_table}.rs` | 详情视图、字段行、参数控件、列编辑弹窗、预览表委托 |
| `crates/mock/src/mock_view/generator_library/` | 双视角生成器库（基础集 / 自定义）+ 精调层 |
| `crates/mock/src/mock_view/{pure,style,progress,presets,job,generator_search}.rs` | 纯函数 / 样式 / 进度 / 字段预设 / 任务类型 / 生成器搜索 |
| `crates/mock/src/mock_view/tests.rs` | 视图测试（headless 窗口 + 测试宿主桥） |
| `crates/mock/src/history.rs` · `persistence.rs` | 运行日志与工作集 I/O 门面（`history.rs`）/ 项目库读写（`persistence.rs`：`MockStore` 全量对账 + `mock_run_log`） |
| `crates/mock/src/templates/` | 内置 6 套场景模板（电商 / HR / 博客 / 金融 / 社交 / 企业通讯录） |
| `crates/workbench/src/components/mock_host.rs` | 宿主桥：`MockHost` 实现 |
| `crates/workbench/src/services/mock_jobs.rs` | 后台任务：单工作线程 + 进度槽 + 结果一次取回 + 取消 |
| `crates/workbench/src/services/mock_generator.rs` | 装配层：生成 / 场景 / **落库（schema 化）** / 导出 / 草稿箱 / 结构导入 / `conflicting_tables` 撞名探测 |
| `crates/workbench/src/panels/right.rs` | 右 Dock 面板：转发渲染 `MockPanel` |
| `crates/workbench/src/view/dock.rs` | 中央 tab 打开（按 `DetailTarget::key()` 去重，已存在则聚焦） |

## 改前必守约束

1. **不拼 SQL**：DDL/DML/DQL 必须经 `engine::sql::SqlEngine`（`COPY` 是唯一例外，且注明理由）。
2. **生成不写库**：`generate` 只写 `temp_mock_{safe_name}` 内存临时表；写入只能由出口触发。
3. **表名项目内唯一**：撞名一律 `free_table_name` 追加 `_2`，不覆盖既有表（**落库撞名是另一回事**：交给用户在弹框里选覆盖 or 改名）。
4. **列名规范化只走 `sanitize_identifier`**：临时表列名与本层建表列名必须同一算法。
5. **类型串只走 `mock::parse_data_type`**。
6. **`seed` 语义**：`Some(s)` 可复现，`None` 随机；表级优先、缺省跟随场景级。
7. **只读项目禁写**：`MockHost::read_only()` 为真时四个写出口都要拒绝。
8. **不持锁调用 `insert_statements`**：内存库是 `Mutex<Connection>`，重入加锁会死锁。
9. **临时表注册**：新建 `temp_mock_*` 后调 `DuckDBManager::register_temp_table`。
10. **渲染期零 I/O**：渲染只读状态；列来源 / 撞名探测 / 生成 / 出口全在事件路径。
11. **输出恒为项目级**：落库只写 `{项目}/.RSmeta/analytics.duckdb`；未打开项目时落库**明确拒绝**（「分析库不在，落库无处可落」）。
12. **场景不持有表参数**：场景只存「表 id 列表 + seed/locale」；表的列与行数永远在表上。
13. **场景名 = schema 名**：落库时直接用场景名建 schema，不让用户另填、不许空、不许重名。
14. **不追加数据**：撞名只给「覆盖 / 改名新建」，没有 append 分支——这是产品口径，不是待办。

## 测试与验证命令

```bash
# 重型 crate 链接耗内存（DuckDB 动态链接），并发一律压到 1
cargo check -p rds-mock --all-targets -j 1
cargo test  -p rds-mock -j 1                                    # 231 单元 + 4 运行日志 + 36 引擎 + 5 设计态往返 + 2 清理
cargo test  -p rds-workbench --test mock_generator -j 1          # 装配层 14 项
cargo test  -p rds-workbench --test mock_jobs -j 1               # 后台任务 11 项
cargo test  -p rds-workbench --test mock_job_cancel -j 1         # 取消 1 项（独立进程）
cargo test  -p rds-workbench --test mock_panel_probe -j 1        # 装配回归 1 项
```

实测基线（2026-12-22，D45 落库 schema 化合并前）：

| 目标 | 结果 |
| --- | --- |
| `cargo check -p rds-mock --all-targets` | 通过 |
| `cargo test -p rds-mock` | **245 单元**（105 非视图 + 140 视图）+ 4 + 36 + 5 + 2 = **292 全过**，零告警 |
| `cargo check -p rds-workbench --lib` | 通过 |
| `cargo test -p rds-workbench --test mock_*` | 14 + 11 + 1 + 1 = **27** |

## 文档地图

| 文档 | 内容 |
| --- | --- |
| `mock-workset-design.md` | 设计稿 v5 + **实现状态表**：三层模型、5 张目标表 DDL（M4 未落地）、A1–A22 决策（A10/A15 已按 D45 改写）、§9 界面口径、§10 迁移步骤 |
| `mock-prototype.html` | 交互稿 v10（右栏四区 + 中央四段 + 出口栏） |
| `mock-architecture.md` | 为什么这样设计：不变式 I1–I10 / 概念模型 / 数据流 / D1–D45 决策表 / 降级矩阵 |
| `mock-acceptance-inventory.md` | 视图测试验收清单（141 条四档：A 保留 / B 改写 / C 删重写 / D 语义变化） |
| `mock-user-guide.md` | 怎么用：入口 / 界面导览 / 典型流程 / 只读与安全 / FAQ |
| `field-attribute-model.md` | 字段属性模型（四件属性 + 参数分层 + 生成器架构） |
| `prototypes/` | 原型分块：`generator-library/`（生成器库）、`column-dialog/`（列编辑弹窗） |
