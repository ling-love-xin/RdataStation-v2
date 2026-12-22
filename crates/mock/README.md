# rds-mock — M7 测试数据生成

> 本文件是 crate 的 **README 级入口**：只提炼模块特点与代码结构，完整设计以 `docs/architecture/mock/` 为准
> （架构约定：crate 内不复制设计文档）。

## 一句话定位

按列定义生成**可信的测试数据**：元数据驱动（列名 + 类型 + 可空/主键）、确定性可复现（`seed`）、
**只落 DuckDB 分析引擎**（内存临时表 / 分析库），不回传任何源数据库。

## 模块特点

### 1. 元数据驱动，不需要真实数据样本

输入是 `MockConfig`：`table_name` / `row_count` / `seed` / `locale` / `columns`。
每列只需要四件事（列名、类型、可空率、是否唯一），生成器可以从列名与类型**自动推断**：

```
列名 + 类型串 ─► mock::parse_data_type（唯一类型入口）─► ColumnMapper::infer
    精确名 → 前后缀 → 模糊子串 → 类型兜底（≈91 条规则，143 个生成器变体）
  ─► ColumnMappingResponse{ generator, confidence: "high"|"low", sample_value }
```

未知类型回退 `Text`（DDL 同为 `VARCHAR`），配 Sentence 生成器——永远「有话可说」，不阻断用户。

### 2. 生成在后台线程（进度 + 取消）

生成与各类出口（落库 / 导出 / 草稿箱）都提交给 `services::mock_jobs` 的**工作线程**执行（`MockHost::start_job`），
面板只做三件事：读进度（`job_state`）、取一次性结果（`take_job_done`）、请求取消（`cancel_job`）；
进度由 120ms 定时泵拉取（任务进行中没有其他事件会触发重绘）。取消是**任务级令牌**（`Arc<AtomicBool>`，
每任务一个，任务结束即丢弃，互不干扰）；引擎在**批次边界**（10k 行/批）响应，回传可读的「生成已取消」。

为何不在视图里直接 `spawn`：`MockHost` 是 `Rc<dyn>`（持 `Shared`，非 Send），无法搬进 GPUI
的后台执行器；因此沿用 `nav_jobs` / `scratchpad_jobs` 的成熟模式——宿主内部起工作线程。

### 3. 生成≠写入，只进分析引擎（M7 硬约束）

- **生成**（`MockEngine::generate`）只落 `temp_mock_{表名}` **内存临时表**（engine 的进程级内存 DuckDB），
  并注册到 engine 的临时表管理器；预览随结果返回；
- **写入**只能由显式出口触发：落盘文件（CSV·Parquet·Xlsx·SQL INSERT）/ 落库到项目分析库（工作集 → `mock` schema，场景集 → 「场景名」schema）；
- **输出恒为项目级**：落库只写 `{项目}/.RSmeta/analytics.duckdb`（`analysis_db_path(project_root)`）；未打开项目时落库**明确拒绝**（`没打开项目：分析库不在，落库无处可落`），**纯生成不受影响**（内存临时表是进程级的）；要进全局分析库走 M6 资产库存档 / M5 草稿箱升级——mock 不开全局直写口子；
- crate 内**没有任何写源数据库的代码路径**；落库由装配层经 parquet 中转（`CREATE [OR REPLACE] TABLE … AS SELECT * FROM read_parquet(...)`），crate 自身只负责产 bytes 与 SQL 文本；`insert_statements` 只产 SQL 文本，供导出脚本用。

### 4. SQL 全量走构造器

DDL / DML / DQL 一律由 `engine::sql::SqlEngine` 构造（`build_create_table` / `build_insert` / `build_select*`），
消除字符串拼接与转义缺陷面；唯一例外是 DuckDB 专有的 `COPY`（导出用），已在代码中注明理由。

### 5. 确定性可复现

`seed: Some(s)` 时同配置逐值可复现（`StdRng`）；`seed: None` 走随机。
集成测试 `generate_is_reproducible_with_same_seed` 锁定该契约。

S5 起**场景同样可复现**：`ScenarioTemplate::seed` 是场景级种子，引擎按「`seed + 表下标`」派生每张表的种子
（表间不会因同种子产出相同数据，但整组数据在相同 seed 下稳定重现）；面板场景操作区有种子输入（留空 = 随机），
场景历史行标注「场景 X · seed Y」，重放按模板 id 重取并套用当时的 seed。

### 6. 场景模板与列依赖

- 内置 6 套多表模板（电商 / HR / 博客 / 金融 / 社交 / 企业通讯录），引擎 `generate_scenario` 逐表生成并按**表**回调进度；
- 面板「场景模板 ▾」一键生成：任务种类 `MockJobKind::Scenario(工作副本)`，装配层 `generate_scenario_at(template)` 逐表补预览，
  面板持多张结果（`results` / `current` / `scenario_source`），**一张结果表一个中央 tab**（表配置另有自己的 tab）；
  出口作用于当前表——**切 tab 就是切表**，右 Dock 的表清单是管理入口；
- **选模板先载入工作副本**（不立即生成）：清单列出本次要生成的表（每行可编辑 / 删除）+ 关系子行（可删）
  +「＋ 加表 / ＋ 加关系」，改完再点「生成 N 张表」——关系是这次生成的一部分，生成完再补就只能去改已落地的数据了；
- **不写库**（与单表生成同一定律），且**表配置不参与**（目标表 / 列 / 行数全来自模板）；
- **表间引用**：关系挂在列上（`ColumnDependency::referenced` 是唯一构造点），取值域由父表参数**算出**
  （父列自增 + 行数），因此 **O(1) 内存、不读任何已落地数据**，也不要求父表先于子表
  （自关联与前向引用合法）；单表生成没有父表上下文，按该列自己的 `generator` 取值（域落在父域内，自检锁定）；
  父列不是自增（uuid / 随机）就拒，并在**生成前**把关（`resolve_reference_domains`）。
  引用目标**仅支持自增主键**：跨表引用能力受限（不读父表已生成的真实数据），面板字段卡有常驻说明。
- 列依赖 `dependency` = **跨表引用**（`ColumnDependency { ref_table, ref_column }`，存在即引用）；生成器按 `columns` 顺序取值，**没有拓扑排序，也不解释依赖表达式**——v1 的 `DependencyType` 四个变体与三个只服务于它们的空字段已删（架构 D40）；真要做模板 / 加权 / 算术求值，需**带求值器一起进来**。
- 模板里的引用关系是**声明式的**（`col_ref!(列, 类型, 生成器, "父表", "父列")`），不是手写范围：
  6 套模板共 24 处；`*_id` 列要么声明引用、要么进 `NOT_A_REFERENCE` 白名单（目前只有 `companies.tax_id`），
  由 4 项自检盯住（声明可解析 / 生成器域 ⊆ 父域 / 覆盖完整 / 白名单无幽灵条目）。

### 7. 视图随 crate（Feature 自持视图，D38 排版：管理表 vs 设计这张表）

Mock 的**两处**视图都在本 crate（`mock_view/`）：

- `MockPanel`（**右 Dock**，17.5rem 起步、可拖拽调宽）**只管管理表**：表清单（唯一入口：状态点 + 表名 + 行数，
  点一行切 / 开它的 tab；关系挂在子表行下）+ 集合动作（「生成 N 张表 / 退出场景」与它的进度，量纲 = 张表）
  + 出口按钮组（生成前禁用）+ 出口反馈 + **折叠**的生成历史 / 用户模板；
- `MockDetailView`（**中央 tab**，一个目标一个）**只管这张表的设计与生成状态**：表名 / 行数 / 种子 / 语言
  + 生成三态 + 进度与取消 + 失败原因与重试 + 列（表配置可编辑 / 结果只读）+ 预览；
- **状态单点**（`job_row_scope`）：单表任务的进度 / 取消 / 失败在中央表头，集合任务的在右 Dock 场景清单下，
  同时刻只有一处；清单行只给状态点与百分比（`table_status`：已生成 / 已落库 / 引用的表未落库 / 生成中 / 失败）；
- 详情 tab 只持 `Entity<MockPanel>`，输入状态、动作与状态都归它（**状态单一权威**），面板出让的只是渲染；
- crate 依赖 `gpui-kit`（UI 基础设施），**不依赖 workbench**；
- 宿主能力（生成 / 三个出口 / 列来源 / **落库撞名探测 `conflicting_tables`** / 只读 / 打开详情 / 重绘 / **预览按列重排**）由 `MockHost` 注入，
  workbench 侧实现见 `crates/workbench/src/components/mock_host.rs`；
- 143 个生成器的分类 / 中文标签 / 参数规格由 `generator_catalog/` **穷尽派生**（脚本生成，见下）。

### 8. 生成任务与用户模板的持久化

`MockGenerationStore` 把「生成任务 / 列配置 / 用户模板 / 模板列」写入 `{项目}/.RSmeta/project.db`
（迁移 `engine/migrations/project_meta/009_mock_generation.sql`，4 表 + 3 索引），方法 8 个：
`save_task` / `get_history` / `get_detail` / `delete_task` / `save_template` / `get_templates` / `get_template_detail` / `delete_template`。
读写两侧由真库往返测试验住（`tests/persistence_roundtrip.rs`：真 SQLite + 真迁移链）；
可空列保持 `None`（不写成空串）、历史按时间倒序、删任务靠外键级联带走子行。

## 代码结构

| 文件 | 职责 |
| --- | --- |
| `src/lib.rs` | crate 入口与 re-export（含依赖方向声明） |
| `src/models.rs` | 域模型：`MockConfig` / `ColumnDef` / `ColumnDataType`(13) / `GeneratorConfig`(143) / `Locale`(13) / 导出与持久化模型 / 依赖模型（`ColumnDependency::referenced` 唯一构造点） |
| `src/engine/` | `MockEngine`：生成（分批 10k 行 + 进度回调 + **任务级取消令牌** + **集合类参数生成前校验**）/ 预览 / 5 种导出 / **`unique_export_path`（导出撞名递补 ` (2)`，绝不覆盖）** / **`clear_temp_tables`·`temp_tables`（临时表生命周期）** / `insert_statements`（INSERT 文本，仅导出脚本用）/ 草稿目录 / 持久化为资产 / 列映射 / 模板 / **场景生成（seed 派生，整组可复现）** / `sanitize_identifier` |
| `src/generators/` | `generate_cell`：143 变体 → 值（`fake` crate，接入 `StdRng`） |
| `src/generator_catalog/` | 生成器目录（分类 / 中文标签 / 参数规格 / 默认构造）；由 `tools/gen_mock_generator_catalog.py` 生成，**不手改** |
| `src/schema_map.rs` | `ColumnMapper`（列名规则表 + 置信度 + 示例值）+ `parse_data_type`（类型串唯一入口） |
| `src/mock_view/` | **视图**：`MockPanel`（右 Dock：表清单 + 场景动作 + 出口 + 折叠历史 / 模板；输入状态与动作也归它）/ `MockDetailView`（中央 tab：一个目标一个，表头 + 列 + 预览）/ `MockHost` 契约 / 导入结构 + 列编辑 + 生成器搜索 + 加关系 + 编辑表对话框 |
| `src/mock_view/tests.rs` | 视图测试（140 项 GPUI headless 窗口测试；含测试宿主桥。2026-12-22 实测） |
| `src/ui.rs` | 视图尺寸常量（结构尺寸单一来源 = `workbench_shell::ui`，与外壳同源的走重导出；本 crate 自有的输入宽 / 列表高上限 / 行号槽宽在此声明） |
| `src/templates/` | 内置 6 套场景模板 |
| `src/persistence.rs` | `MockGenerationStore`（SQLite 读写；读写两侧由真库往返测试验住） |
| `src/history.rs` | **生成历史与用户模板**：领域门面 + 后台入口（宿主只回答「项目根在哪」）；场景运行记**标注**（scene_id + seed，不落单表列行），历史行标「场景 X · seed Y」 |
| `src/error.rs` | `MockError` / `MockResult`（含 DuckDB / 锁错误桥接） |
| `src/commands.rs` | 面板动作 `GenerateMock`（`actions!` 声明；键位在 `crates/app` 注册，`key_context = "mock-detail"`） |
| `tests/mock_engine_tests.rs` | 公开 API 端到端集成测试（41 项，含 S5 场景可复现：同 seed 整组一致 / 不同 seed 不同数据） |
| `tests/persistence_roundtrip.rs` | 持久化层真库往返（5 项；走真迁移链，含级联删除） |
| `tests/history_roundtrip.rs` | 生成历史 / 用户模板端到端（4 项；记录 / 列表 / 详情 / 重放 / 模板存取用删 + 可读错误） |

宿主侧（workbench）：

| 文件 | 职责 |
| --- | --- |
| `src/services/mock_jobs.rs` | **后台任务**：工作线程 + 进度槽（含阶段）+ 一次性结果 + 取消（生成 / 场景模板 / 批量落库 / 导出 / 草稿箱）；出口路径与 schema 在提交前由 UI 线程解析 |

依赖方向：`mock → engine → shared`；视图另依赖 `gpui-kit`（不得依赖 workbench / database）。

## 能力状态

| 已实现 | 待补 |
| --- | --- |
| 生成（分批 + 唯一列 + 空值率 + 进度回调 + 取消）、预览（Arrow 前 10 行） | —— |
| **后台任务**：**六种**任务（生成 / 场景模板 / 批量落库 / 导出 / 草稿箱（单）/ 草稿箱（批））同走工作线程；生成类有批次进度（场景模板按「张表」计）+ 取消，出口类报阶段 + 不定量进度 | 出口不可取消（DuckDB / 文件系统内无中断点，见架构 D23） |
| 4 种导出（CSV / Parquet / Xlsx / SQL INSERT）+ `insert_statements` 文本 | 导出大行数时的流式写出（现在是全量文本） |
| **落库经 parquet 中转**（生成结果先落 parquet，再 `CREATE [OR REPLACE] TABLE … AS SELECT * FROM read_parquet(...)`，schema 由出口决定） | 写入期间内存库连接持有目标文件锁（导出类任务不可取消，见架构 D23） |
| **临时表清理**（切项目时按前缀清掉本进程的 mock 临时表，两套命名都认） | 同目标表名重复生成会重建，**换名字**才会多占一份内存 |
| 列映射（≈91 条规则 + 类型兜底 + 置信度三态） | —— |
| 生成器目录（143 变体分类 / 标签 / 参数规格，穷尽派生） | —— |
| **数值分布族与时序**：正态 / 对数正态 / 泊松 / 指数 / 帕累托 / Beta / 二项 + 时序数值（起始值 · 趋势 · 周期 · 噪声，按行序展开） | 「跟随另一列取值」（跨列求值，独立特性） |
| **工作日历就在列上**（不共享、不内置节假日表）：「仅工作日」+ 工作周掩码（`1111100` = 周一~周五）+ 跳过日期（节假日）+ 上班日期（调休，优先）；`date_time` / `date_time_before` / `date_time_after` / `date_time_between` 另有「仅工作时段」，**窗口可自定义**（`HH:MM`，起 > 止 按跨零点 / 夜班理解）；`date` 只要工作日 | 「跟随另一列取值」（跨列求值，独立特性） |
| **生成器搜索**：分类子菜单 + 搜索对话框（中文标签 / 名称 / 分类，多词 AND，`List` 自带搜索框与空态） | —— |
| **集合类参数可编辑**：取值集合 / 序列取值 / 加权选项用多行文本填（一行一项 / 一行「值, 权重」） | 集合的导入 / 粘贴（从 CSV 列拷值） |
| **面板：表名 / 行数·种子·语言 / 列来源 / 生成 / 出口按钮组 / 结果** | —— |
| **详情 tab：字段卡片（生成器分类子菜单 / 搜索对话框 + 编辑 / 智能 / 删除 + 列搜索框）+ 预览表格（组件库 `DataTable`，与编辑器结果集同一套原语；列头可排序 / 行数档可调 / 单元格与列名可悬停看全文 / 右键可复制值·列·行）** | 预览筛选（取样会变成长度未知的子集）；结果表 tab 的列只读，要筛先回表配置；预览排序与行数档**不是**就地生效（会重查临时表，见架构 §9-I26）；「复制此列」只给取样内的值（整列请落库 / 导出后查） |
| **三个显式出口：落库（工作集 → `mock` schema、场景集 → 场景名 schema；撞名弹框选覆盖 / 改名）/ 草稿箱 `{项目}/scratchpad/mock/` / 另存为** | 导出到源库（M7 约束：不回传源库） |
| **列编辑对话框（列名 / 类型 / 参数 / 空值率 / 唯一 / 恢复智能默认）** | 列间求值（模板 / 加权 / 算术）——若要做，是一次**带求值器**的独立特性（v1 空壳已删，架构 D40） |
| **导入源库结构（连接 / 库 / schema / 表，cache-aside 取列）** | 表结构浏览选择器（现在是手填表名 + 连接默认库预填） |
| **场景模板一键生成 + 自定义多表**：6 套内置模板起步，工作副本可**加表（当前表配置）/ 删表 / 编辑表（表名 · 行数）/ 调关系** + 多结果**一张表一个 tab**（切 tab 即切表） | 跨模板 / 跨库引用；从已落地数据取值（后续的**影子数据**，见架构 §9-I13） |
| **场景可复现（S5）**：`ScenarioTemplate::seed` 场景级种子 → 每表派生种子，整组可复现；场景操作区种子输入（留空 = 随机）；历史行标注「场景 X · seed Y」，重放回模板 + seed | —— |
| **语言偏好（A2）**：姓名 / 电话 / 城市 / 公司名等 8 类生成器随 `Locale` 取对应 fake 语言包（缺数据静默回落英文），菜单标注「· 随语言偏好」 | —— |
| **落库撞名不静默**：schema 内已有同名表时弹框，逐表选「覆盖（`CREATE OR REPLACE`）」或自己填新表名；**没有追加语义**（行数由参数决定） | —— |
| **时间 / 十进制值可见**：预览与 SQL 导出不再把时间戳 / 日期 / 十进制写成 `NULL`（值 → 文本只有 `engine::duckdb::value_text` 一处，架构 D34） | —— |
| **参数护栏**：不能采样的参数（反向区间 / 半开空区间 / 负权重 / 时间区间不足一分钟）在生成前拦住并报出具体数字（架构 D33） | 生成期 `catch_unwind` 兑底只当保险，不做主要手段 |
| 草稿目录落盘（调用方给目录） | 草稿箱面板对 `mock/` 分组的展示（Phase D） |
| 持久化为正式表（装配层 `persist_table_at` → `land_temp_table`，schema 由出口决定） | —— 落库已经就是**项目级持久表**，不再做「资源注册」这一步（M6 存档由用户在资源管理器发起） |
| **生成历史**（最近 20 条，重放 / 删除 / 自动落库）+ **用户模板**（保存 / 应用 / 删除）都落 `{项目}/.RSmeta/project.db` | —— |
| 单元 245 项（其中视图窗口 140） + 引擎集成 36 项 + 持久化往返 5 项 + 历史/模板 4 项 + 清理 2 项（2026-12-22 实测，合计 292） | 并发生成（临时表名会与同名目标表冲突，见架构 §9-I0e） |

## 设计与验证

- 设计（权威）：`docs/architecture/mock/README.md`（入口）、`mock-architecture.md`（理念与数据流）、
  `mock-prototype-design.md`（两处排版与对话框）、`mock-dev-plan.md`（阶段任务）、`mock-prototype.html`（交互稿）、
  `mock-user-guide.md`（**使用手册**：入口 / 导览 / 典型流程 / 只读与安全 / FAQ / USIT）、
  `mock-showcase.md` + `mock-showcase.html`（**一页看懂**：可贴版 + 视觉版，章节一一对应）。
- 装配与宿主桥：`crates/workbench/src/services/mock_generator.rs`（生成 / 场景模板 / 落库（schema 由出口决定）/ 导出 / 结构导入；出口只认结果）、
  `crates/workbench/src/services/mock_jobs.rs`（后台任务：进度 + 取消）、
  `crates/workbench/src/components/mock_host.rs`（`MockHost` 的宿主实现）、
  `crates/workbench/src/panels/right.rs`（面板构造期创建 + 句柄登记）、`crates/workbench/src/view.rs`（详情 tab 加入中央 tab 组）。
- 验证：`cargo check -p rds-mock --all-targets -j 2`；`cargo test -p rds-mock --lib --tests -j 1`（245 单元（140 视图 + 105 其他）+ 36 引擎集成 + 5 持久化往返 + 4 历史/模板 + 2 清理 = 292）；
  `cargo test -p rds-workbench --test mock_generator --test mock_jobs --test mock_job_cancel --test mock_panel_probe -j 1`（装配 14 + 后台任务 11 + 取消 1 + 面板探针 1 = 27）。
  测试带 `--lib --tests` 是因为本机 `rustdoc` 会被 `third_party/duckdb`「不受信任的装入点」挡住（os error 448），失败与代码无关。
- **预览工具（独立窗口，肉眼验收 UI）**：`cargo run -p rds-mock --example mock_preview`。
  它与上面的窗口测试是**互补的两件事**：窗口测试是 headless 的，只能断言「不 panic / 结构不回归」，
  **看不到像素**；而本模块的 UI 问题恰恰集中在像素层（对齐 / 间距 / 高度塌陷 / 对话框比例）。
  预览工具起一个真窗口（右侧 Mock 面板 + 中央详情 tab），走真数据与真主题，改一行看一行。
  宿主实现在 `examples/mock_preview.rs` 的 `PreviewHost`（真生成走 `MockEngine`，不是假数据）。
  支持范围：**生成 + 文件导出**；落库 / 场景会给出可读拒绝（预览没有打开项目 →
  没有分析库与草稿箱）——顺便也是错误态 UI 的验收入口。导出产物落 `.rds/tmp/mock-preview/`。
  ⚠️ **必须走 `cargo run` 启动，不能直接双击 `target/debug/examples/mock_preview.exe`**：
  duckdb 是动态链接（`duckdb.dll` 只有一份，在 `target/debug/`），而 example 产物落在
  `target/debug/examples/`；Windows 的 DLL 搜索只从 exe 所在目录开始、**不往上找父目录**，
  直接跑会报 `while loading shared libraries: duckdb.dll`（exit 127）且没有任何窗口。
  `cargo run` 会把 dylib 目录注入 PATH，所以只有它能启动。
- **命令约定**：全量编译/测试必须限制并发（`cargo check-all` / `cargo test-all` 别名，含 `-j 2` 与 `RUST_MIN_STACK`）。
- 生成器目录改动流程：改 `models.rs` 的 `GeneratorConfig` → 跑 `python tools/gen_mock_generator_catalog.py`
  → `rustfmt` 生成文件 → 补 `LABELS` / 默认值字典。
- 分布类生成器**不引 `rand_distr`**：Box-Muller（标准正态）/ 逆变换（指数、帕累托）/ Marsaglia-Tsang（Gamma，供 Beta）
  都在 `generators/` 里自建；泊松在 `λ ≥ 30`、二项在 `n > 64` 时改用正态近似，避免单值 O(λ) / O(n) 次循环
  拖慢十万行生成。参数护栏全在 `engine/` 的 `generator_param_problem`（λ、α 非正 / 非有限，p 越界，n 为 0 都在**生成前**拦住）。
- **工作日历也是列级参数**（架构 D42）：判定顺序「上班日期（调休）→ 跳过日期（节假日）→ 工作周掩码」，
  列表项按 ISO 串的**字节序**比较（`YYYY-MM-DD` 的字典序就是时间序），不建 `NaiveDate`、不排序；
  「按工作日推进」用「估跨度 + 按实际工作日数纠正」收敛（不做 O(行数) 的逐日扫描）。
  两个列表各有 366 条上限（不是存储限制，是逐行判定的生成期预算）；日期串必须是**规范 10 位**——
  `2026-1-1` 能被 chrono 解析但与字节比较对不上，所以护栏要求「解析回来与输入逐字相同」。
- 日历参数在**七个日期生成器**上（`sequential_date` / `sequential_date_with_gaps` / `date` / `date_time` /
  `date_time_before` / `date_time_after` / `date_time_between`），四个能带时刻的另有工作时段窗口：
  窗口是 `HH:MM`，**起 > 止 按跨零点理解**（夜班 `22:00~06:00` 两段按长度加权采样），起 = 止 被护栏拦住。
  日历全关的默认值收在模型构造器（`GeneratorConfig::date_time` / `date` / `date_time_between`）里，
  智能映射与内置模板都走它们——新加字段时不必满仓找构造点。
