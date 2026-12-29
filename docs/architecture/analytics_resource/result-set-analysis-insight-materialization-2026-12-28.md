# 结果集候选值与分析/洞察物化任务流（2026-12-28）

> 状态：**分析主链路已完成第一版后台化，更早的“当前已加载行 → 自定义分析 SQL → 本地二次分析结果页”入口、执行器和不可刷新标记层已删除；洞察源查询可直通探查窗，编辑器会话源已具备进程内阶段 A 过滤基础表复用，源取样/多源取样任务已接入工作台全局任务中心；显式关闭清理、本地完整结果分支统一和其余洞察评估作业接入仍待实施**。本文从 `docs/architecture/editor/result-set-discussion-minutes-2026-12-27.md` §14 摘出，便于单独跟踪。
>
> 若本文与早期讨论纪要中的「分析前先获取全部」「分析先同步物化再弹命名窗」「传输预算到点先询问是否继续」「对已加载行运行自定义分析 SQL」等实现记录冲突，以本文为准；历史纪要保留时间线，不回改。#90 移除了未抓完源结果进入洞察探查窗前的同步物化拦截；#91 先闭合编辑器会话源的阶段 A/B 分离与采样参数复用，不代表所有洞察来源、面板关闭即时清理或本地完整结果分支都已统一。2026-12-29 的 `5813e55e` 删除 app 层旧「源库全量分析范围询问 + 传输预算暂停 + `run_source_full_analysis`」路径；`4b2cc418` 删除旧自定义 SQL 分析入口与执行链，`903b53e6` 删除无生产者的 `Placement::Analysis` / `ResultEntry.analysis` / `ResultSyncInput.is_analysis` 标记层。分析命名确认后的续取与写入统一走 `engine_materialize_job()` / `materialize_source_blocking()`。
>
> **2026-12-29 补充拍板**：① 第一版全量取数不设行数或传输量上限；② 结果集分析/洞察只面向可安全重跑的 `SELECT` 结果，其他结果不提供这两个入口；③ 洞察明确分成「全量取数落隐藏表」和「按洞察参数决定画像数据量」两步；④ 取数/写入进度第一版放任务中心。
>
> **2026-12-29 二次补充**：① 一个结果集对应一个结果 Tab，工具栏 SQL 入口默认展示产生当前结果页的实际查询，并保留首次原始 SQL 作为血缘；② 持久分析表固定落项目分析库 `analytics.main`；③ 洞察弹窗在概念上分为「结果集过滤（列字段 + WHERE）」和「取数范围（作用于落库后的 DuckDB 关系，如自动/全量/行数/百分比/采样方式）」两组，字段/WHERE 按来源智能选择源端下推或 DuckDB 本地过滤；④ 阶段 A 完整构造过滤后的基础关系，阶段 B 画像默认保留 `Auto` 档；⑤ 任务中心第一版是全局状态栏按钮弹出的简单任务列表，不做独立中心页。

## 1. 表头「按值筛选」候选值边界

### 1.1 候选值不是源库全量 distinct

- 内存结果档只扫描当前已经加载到 `Rows` / typed rows 的数据，按出现顺序去重并受候选值上限约束。
- spill 表档可以对本地 DuckDB spill 关系执行 `GROUP BY` / `DISTINCT`，但范围仍是已经落入 spill 的结果数据，不自动回源库扫描完整业务表。
- 用户点击候选值后的筛选动作仍通过 `ColumnFilterHook`、`ResultRequest::FilterColumn` 折成列筛选条件并下发源库重查。候选值生成范围与筛选条件执行位置是两件事，不能混为「本地过滤」。

### 1.2 渲染表头时不扫描整列

- 当前 `grid/header.rs` 构造 `ContextTarget` 时 `column_values` 留空，避免 `render_th()` 每帧对整列做 O(n) 去重。
- 候选值应在菜单构建/打开阶段按需取得。
- gpui-kit 1.1.0 的 `submenu_with_icon()` 会在父菜单 builder 执行时立即构建子菜单，因此当前实际时机更接近「根右键菜单打开时」，而不是鼠标真正展开「筛选」子菜单时。这满足「不是每次表格渲染都全列计算」，但还不是严格的「子菜单展开时才计算」。

### 1.3 重复右键不重复计算，但不做结果集版本计划

- 同一份结果在没有追加、没有重查替换时，重复打开列菜单不应反复扫描同一列。
- 缓存只挂在当前结果数据载体的存活期和既有变化点上：
  - 追加页、重查/筛选/排序产生新结果、spill 关系重建等数据变化时失效或更新；
  - 列宽、列序、冻结、隐藏等纯视图变化不应使候选值缓存失效。
- 不新增结果集版本号、版本表、迁移或独立版本协调子系统。若现有数据代际/revision 不能可靠覆盖追加与替换，只补最小失效钩子，不扩大成「结果集版本计划」。

### 1.4 计算/统计范围提示

计算栏展示的统计范围是当前渲染、已加载、spill 或选区数据，而不是未抓取的源库完整结果。界面文案必须让用户能区分「当前结果集/当前页/选区」与「源表全量」。

---

## 2. 分析按钮：先确认去向，再执行全量物化

### 2.1 点击后的门禁顺序

点击工具栏「分析」时，只做**能力门禁**，不做结果完整性拦截：

1. 分析引擎设置 `result_panel.allow_engine_features` 必须开启；关闭时按钮禁用，app action 再防御一次。
2. 必须有打开的项目和可用的分析库/表源登记位置；无项目时不进入分析命名弹窗，只提示先打开项目。普通查询、结果浏览、导出等非引擎能力不受此门禁限制。
3. 必须存在可分析的 `SELECT` 结果网格；空结果、执行失败页没有可物化行时给出明确错误。写操作、DDL、存储过程回执等非 `SELECT` 结果不进入结果集分析/洞察物化链路。
4. **不得在打开命名弹窗前判断 `has_more`、是否已获取全部、是否截断，也不得提示「先获取全部数据」。** `has_more` 只表示当前本地缓存未抓完，不是打开命名窗的禁止条件。
5. 门禁通过后立即打开既有分析目标弹窗（`EngineTableAsk` / `engine_table_dialog`），由用户输入表名、注释，并选择去向：
   - **临时表**：写入项目分析实例的 `rds_tmp` schema，并写入 `analysis_table_sources` 表源登记，使其能在数据对象面板/表源体系中按临时表源重载和展示。
   - **持久表**：提升到项目分析库 `analytics.main`，写入表注释并在数据对象树中作为持久表可见。

> 当前代码中持久表按既有设计不写 `analysis_table_sources` 配方记录，因为它已经是项目分析库中的持久实物，对象树可直接从 catalog 读取；临时表位于会话 `rds_tmp`，需要表源登记和配方/依赖信息支持重载。若后续要求持久表也进入分析资源配方、血缘或版本清单，应另开登记模型，不能把它与临时表重载记录静默混为一条。
>
> 2026-12-29 实施状态：#87 已把分析链路改为命名确认后提交一次性后台作业；源库续取、spill CTAS、内存写入、临时表 rename/登记和持久表 promote 均在同一任务终态内顺序完成。持久提升仍使用 `write_shared_temp_to_project(..., PromoteMode::Create)`，随后尽力写 `COMMENT ON TABLE`；重名时安全失败，提升失败保留 staging。

### 2.2 多结果 Tab 与 SQL 身份

- 一个结果集对应一个结果 Tab；结果工具栏的固定宽度 SQL 入口用于说明“当前这一份结果由哪条查询产生”，并提供完整 SQL、来源连接/血缘、复制和在新编辑器打开。
- 若用户通过顶部 WHERE、列筛选或排序触发了源库重查，SQL 入口默认展示**产生当前结果页的实际下发查询**；首次执行的原始 SQL 作为血缘/来源信息单独保留，不能用原始 SQL 覆盖当前筛选后的实际查询身份，也不能只留原始 SQL 而丢失当前结果口径。
- 追加结果页、钉住页重跑、显式新建结果集均沿用各自结果 Tab 的 SQL 身份；后台物化任务必须绑定被点击的那个结果槽，而不是切 Tab 后取“当前活动结果”。

### 2.3 用户确认后的执行合同

用户点击「临时表」或「持久表」后，才进入取数/写入任务：

1. 有源 SQL 且结果未抓完时，使用当前编辑器连接/会话继续拉取该 SQL 的完整结果，而不是把当前首屏页或已追加页冒充全量。
2. **第一版不设传输字节预算、行数上限或「达到预算先暂停」交互。** 驱动分页大小、批次大小只是实现参数，不是产品级截断；只有源库报错、连接中断、本地磁盘/内存失败、用户取消等终止条件。普通结果浏览自身的保护参数不能被误删，但分析/洞察主动全量物化路径不得套用「100 万行 / 256 MiB 后停止」作为完成口径。
3. 已有本地 spill 关系时优先直接 rename / CTAS / 提升，避免把数据整表读回 Rust `Rows` 再灌一次 DuckDB。
4. 只有内存批次或源库续取批次时，优先走 Arrow 批次 + DuckDB Appender/批量写入，控制 Rust 堆峰值；不得继续沿用 `materialized_rows()` 将 spill 分页拼成完整 `Rows` 后再写新表的高内存路径作为大结果主路径。
5. 任务必须进入统一任务记录并提供进度、取消和失败反馈。失败或取消时清理本次未提交的内部 staging 表，不留下已登记但数据不完整的用户表源。
6. 临时表的登记顺序保持「先成功建表/写数，再写 `analysis_table_sources`」；登记失败时要明确表已存在但表源记录失败，不能反过来宣称完全成功。
7. 持久表提升成功并按 `consume` 约定清理内部临时表；提升失败时保留可诊断的临时关系和错误信息，不能先删源数据。
8. 若未来重新引入预算暂停或显式部分落表，该产物只能作为**显式部分结果**存在并携带截断/范围提示；不能以用户输入的正式表名和「完整源 SQL 配方」登记成已取全的分析表。该能力不属于当前第一版。

---

## 3. 洞察：共用物化内核，但不共用分析命名弹窗

### 3.0 用 SQL 白话描述目标数据流

用户口径中的“弹窗默认是 `SELECT * FROM (结果集)`，字段和 WHERE 是在外面继续拼 SQL，形成 DuckDB 表；之后再决定取数范围”，应拆成两个逻辑阶段：

1. **阶段 A：构造过滤后的完整基础关系。**

   设当前结果 Tab 的实际查询为 `Q`（若结果已在本地 `tmp_q_*`，则 `Q` 可以是 `SELECT * FROM "tmp_q_..."`；若仍需回源续取，则是当前结果的实际源查询）。用户在洞察弹窗选择字段 `c1,c2,...` 和 WHERE 主体 `F` 后，扫描关系为：

   ```sql
   SELECT "c1", "c2", ...
   FROM (
       SELECT *
       FROM (Q) AS rds_result
       WHERE F
   ) AS rds_filtered;
   ```

   未选字段时投影为 `*`；WHERE 为空时不包该层。该阶段不叠加 `LIMIT`、百分比或采样子句。

2. **阶段 B：在基础关系上决定画像取数范围。**

   若保留物理基础表 `rds_tmp.tmp_i_base_*`，采样/画像关系从它生成：

   ```sql
   CREATE TABLE rds_tmp.tmp_i_sample_* AS
   SELECT *
   FROM (SELECT * FROM rds_tmp.tmp_i_base_*) AS rds_sample_input
   -- Auto / RowCount / Percent / Reservoir 等采样修饰由 ProbeAmount 决定;
   ```

   列画像、表画像、图表和样本明细读取阶段 B 的样本关系；过滤后的总行数等廉价聚合可以直接读阶段 A 基础关系，避免被 Auto 样本行数误解为过滤后总量。2026-12-29 已先闭合**表级总行数**：源表画像作业和无任务句柄的 `profile_source_table()` 便捷入口均用 `SampleOutcome.sampling.source_rows` 覆盖视图行数；列级分布、空值/唯一值摘要、重复行和图表仍保持阶段 B 样本口径，不把它们表述成全量精确统计。

**2026-12-29 #90 后的实现差异（不是洞察全链路已完成）：**

- `workbench/src/components/result_set_actions.rs::select_sql_for_table()` 会把已物化表包成 `SELECT * FROM "<table>"`，再以 `SampleSource::on_duckdb()` 打开洞察。
- `insight/src/service/persistence.rs::build_source_scan_sql()` 已实现“先包 WHERE、再做列投影”的扫描 SQL；`plan_engine_sample()` / `engine_sample_select()` 会把 `Auto/Full/RowCount/Percent` 直接拼成采样修饰。
- 编辑器文档会话源（`conn_id + session_id`）确认探查参数后，走 `materialize_source_query()` 分段续取写入 `ResultSpill`；成功后通过 `rename_query_spill_to_insight_base()` 零搬运改名为 `tmp_i_*` 洞察基础表，并把全局/实例登记从 Query owner 切到 Insight 口径。随后阶段 B 从该基础表生成样本 CTAS。
- 阶段 A 指纹只包含同一次洞察打开的 `materialization_key`、连接/会话/schema 身份以及“WHERE + 列投影”后的扫描 SQL；采样量、采样方式和种子不进入指纹。指纹命中且物理基础表仍存在时，只重新生成阶段 B 样本，不回源续取。字段或 WHERE 改变会写入新指纹，并尽力删除同一打开代次的旧基础表。
- 该复用缓存目前是洞察服务进程内的 `HashMap`，不是持久化目录；DuckDB TTL/容量清理或手动删表后会通过 `information_schema` 存在性检查失效并重建。面板关闭、目标切换和项目关闭尚未接显式 drop 事件，因此不能声称“关闭洞察立即删除基础表”。
- 单源与多源取样创建的 `TaskHandle` 已通过 `insight::jobs::TaskRegistrar` 回调交给工作台 `TaskCenter`，状态栏任务中心可显示进度并请求取消；洞察面板内原任务绑定和加载文案继续保留。编辑器会话全量续取和旧连接分段取数会在段边界检查取消令牌。#93 已闭合取消后的 UI 提交资格：任务句柄进入 `Cancelled` 终态后，洞察作业不再调用会被终态忽略的 `task.fail()`，而是通过 `InsightView::mark_profile_cancelled()` 退出 Loading、解绑活动任务并显示可重试取消提示；多源作业在来源循环边界停止后续来源，取消竞争前已成功返回的当前来源样本仍写入对应槽位，画像阶段返回的迟到成功或失败不能覆盖取消面板。第一版不做每个来源页签独立的成功/取消状态；正在源库执行的当前数据库段仍需等待驱动或服务端响应，取消令牌不承诺 kill 服务端查询，本地画像计算也不能在 CPU 执行中途被强杀，只能在完成后拒绝提交结果。当前接入的是“取样 + 画像”源任务，不包含无 `TaskHandle` 的本地轻量评估/统计作业。
- 未接编辑器文档会话直通的洞察旧共享来源仍走 `fetch_source_segments()` 路径和 `fetch_budget_mb` 暂停机制；本次没有把所有洞察来源统一改成无上限 sink，也没有给 DuckDB/本地完整结果分支增加独立持久基础表缓存。普通结果浏览自身的分段/预算保护不属于已删除的 app 分析询问链。
- `app/src/editor_result_actions.rs::open_enter_engine()` 已改为先打开命名窗，确认后通过 `engine_materialize_job()` 后台续取/复制/写入；`open_result_insight()` 对未抓完的 `Source` 结果传递 `SourceQuery` 种子并打开探查窗，但已完整位于本地的结果仍调用 `materialize_current_for_engine()` 形成 `ReadyTable`。

因此，#91、#92、#93 已依次闭合“编辑器源阶段 A 复用”“取样任务接入全局任务中心”“单源/多源取消后的停止与面板终态”；2026-12-29 另以小步闭合源表画像的阶段 A 表级总行数展示。后续仍需把面板/项目生命周期清理、本地完整结果与导航树来源口径、列级廉价精确聚合和其余评估作业任务化分成可测试的小步。

**2026-12-29 已确认的两项生命周期/回退口径：**

- 阶段 A 的完整过滤基础关系在同一次洞察打开和同一字段/WHERE 代次内保留。用户只调整采样方式、采样行数、百分比或重新画像时，从同一基础关系生成新的阶段 B 样本关系，不回源重查；字段或 WHERE 改变会生成新的阶段 A 代次，旧代次在新代次成功落表后尽力清理。当前物理清理还依赖洞察 `tmp_i_` TTL/容量机制；关闭对应洞察目标、清理快照或项目时的显式 drop 事件属于后续生命周期切片。
- 源库 SQL 能安全叠加投影/WHERE 时优先源端执行；无法安全改写或源端执行失败时，第一版回退为按原结果查询完整续取到 DuckDB，再在 DuckDB 内做投影和过滤。主动任务仍可取消，不设产品行数硬上限或传输预算暂停。

1. 点击「洞察」同样只受引擎开关、项目/洞察端口、`SELECT` 只读结果和是否存在结果网格等能力条件限制；不先要求「获取全部」。
2. 洞察进入既有的洞察取数/采样配置与洞察工作台流程，而不是分析的「表名 + 注释 + 临时/持久表」命名弹窗。
3. 洞察弹窗在概念上分成两组，不能把「结果集过滤」和「取数范围」混成同一个采样设置：
   - **结果集过滤**：探查字段（全部列/指定列）与可选 WHERE。它们定义“哪些列、哪些行进入本次洞察关系”。
   - **取数范围**：`Auto / Full / RowCount / Percent`、顺序/随机采样、种子等。它们作用于过滤后形成的 DuckDB 关系，决定画像、统计、图表和样本明细实际扫描多少数据；2026-12-29 确认阶段 B 默认保留 `Auto`，用户可手动切到全量、行数或百分比。
4. 洞察链路必须区分两个数据量阶段，不能把「源结果全量物化」和「洞察画像/图表实际扫描的数据量」混成一个限制：
   - **阶段 A：构造过滤后的基础关系。** 按当前结果 SQL/会话，并应用用户确认的列投影与 WHERE，把无采样行数上限的结果批次写入洞察隐藏 staging 关系；第一版不设传输预算或行数上限。此阶段解决的是「不能只拿当前页做全量洞察」。
   - **阶段 B：按取数范围计算。** 基础关系落好后，再按 `Auto / Full / RowCount / Percent`、采样方式和种子等参数生成画像样本/扫描关系。阶段 B 默认保留现有 `Auto`（小表全量、大表采样），但不改变阶段 A 已按过滤条件完整落表的事实。
   - **字段/WHERE 执行位置（2026-12-29 已确认按来源智能选择）**：有源连接且列投影、WHERE 可安全改写时，优先改写源查询并下推到源库，减少传输；已有本地 spill、DuckDB 表或无法安全下推的本地来源时，在 DuckDB 关系上投影/过滤。无论哪条路径，都必须在任务 SQL/血缘中记录实际口径，不能让用户误以为 WHERE 是在未过滤的全量隐藏表上执行。
5. 洞察底层可以复用与分析一致的源库续取、批次写入、取消和错误处理能力；二者的主要差异在确认步骤和产物归属：
   - **分析**：用户显式命名并选择 `rds_tmp` 临时表或项目分析库持久表；临时表按普通表源登记。
   - **洞察**：写入服务洞察流程的隐藏 `rds_tmp` staging/取样关系，不登记为普通 `analysis_table_sources` 用户表源，也不在普通数据对象树中作为用户表展示；其生命周期、采样身份和清理责任归洞察模块。
6. 如果用户之后在洞察界面主动选择「保存为分析表/提升到项目分析库」，再进入分析命名、注释、临时/持久选择和登记/提升流程；洞察取数本身不自动创建普通用户表源。
7. 右栏列洞察、表洞察跳转独立洞察窗口的产品方向不变；本文只闭合结果集工具栏「洞察」按钮到洞察取数任务的主链路。

---

## 4. 任务流复用边界

仓内已有可复用的任务状态原语，不应再发明一套进度状态机：

- `crates/shared/src/task.rs` 仍提供通用 `TaskHandle`、`TaskState`（含 `AwaitingInput`）、`TaskProgress`、`CancelToken`、`ContinueDecision` 和一次性答案消费；这些是共享状态原语，不代表分析主流程仍使用预算暂停问答。
- `crates/engine/src/analysis/source_fetch.rs` 的 `fetch_source_segments()` 仍支持 `session_id`、分段续取、预算参数、`AwaitingInput` 暂停问答、取消检查和截断标记；当前主要服务未改为编辑器会话 sink 的洞察旧共享来源。
- #86/#87 的编辑器结果分析主路径已改为批次 sink：`materialize_source_blocking()` / `materialize_source_query()` 逐段读取并写入 DuckDB，不在 Rust/Arrow 侧累计完整 `QueryResult`，也不接产品传输预算暂停。普通结果浏览路径的预算保护保持不变。
- DuckDB 写入侧优先复用以下模块中已有的 Arrow Appender、CTAS、rename、promote 能力；发现重复实现时先收敛，不新增第二套临时表管理器：
  - `crates/engine/src/analysis/result_set.rs`
  - `crates/engine/src/services/duckdb_service.rs`
  - `crates/engine/src/duckdb/temp_table/`

### 4.1 任务与文档生命周期

1. 物化任务必须携带文档/结果槽身份或弱回调；编辑器 Tab/结果页关闭后，迟到的进度、成功、失败回调不得复活已销毁视图。
2. 若文档关闭时任务仍在运行，沿用已确认的执行中关闭确认口径：用户确认关闭后请求取消并放弃 UI 回调；已完成并提交登记的表/持久表不因结果页关闭而被误删。
3. 内部 staging、已登记临时表、洞察隐藏表三类所有者不同：
   - 未提交的分析 staging：任务失败/取消/关闭时清理；
   - 已命名且登记的分析临时表：归表源/临时表生命周期管理；
   - 洞察隐藏表：归洞察会话与取样生命周期管理。
4. **2026-12-29 口径：分析命名确认后、洞察弹窗确认后的取数/写入进度第一版统一放任务中心，而不是把进度长期压在命名弹窗或结果条 notice 上。** 第一版任务中心不做独立页面：在全局状态栏放一个任务按钮，点击后用 Popover 简单列出任务名、状态/进度、取消和失败信息；无任务时按钮可隐藏或置灰。当前代码可复用 `shared::task::TaskHandle/TaskState` 状态原语，状态栏已有 LSP Popover 和 Mock 任务 chip 的交互样式可参考，但还需要一个工作台级任务注册表，让 app/编辑器宿主提交的任务能被全局状态栏读取。不能把一次性 `set_notice` 或单个编辑器内任务槽误称为全局任务中心。

---

## 5. 建议实施切片

> **2026-12-29 开工核对后的顺序修正：** 不能把“删除 `has_more` 拦截”作为独立第一刀后直接把 `entry.sql` 塞给现有 `EngineTableSeed::Select`。当前 `engine_table_dialog.rs::land_select()` 在本地分析 DuckDB 实例执行 SQL，不持有源库连接/编辑器会话；旧 app 层 `run_source_full_inner()` 累计 `QueryResult` → `bridge_result()` 一次性灌表的实现已在 `5813e55e` 删除，`source_fetch.rs` 的预算能力仅保留给尚未迁移的旧洞察共享来源。因此实际顺序应为：
>
> 1. 【已完成 #86】先补“分段读取 → 批次写入 DuckDB staging”的无产品上限 sink 内核，并保留取消/错误/清理边界；
> 2. 【已完成 #85/#87】状态栏最小任务中心已落地；分析命名弹窗确认后提交后台作业，成功后再接 rename/注释/登记或持久 promote，分析入口不再提前同步物化或被 `has_more` 拦截；
> 3. 【进行中 #88】#90 已让编辑器源查询在洞察确认后复用分段 sink；#91 第一刀已为编辑器会话源增加进程内阶段 A 基础表/物化代次与采样复用，#92 已把单源/多源取样任务接入全局任务中心，#93 已闭合取消后的停止边界、迟到结果隔离和可重试面板状态；源表画像总行数已改读阶段 A；剩余显式生命周期清理、其他来源统一、列级廉价精确聚合和其余评估作业任务化另切小项；洞察确认前不得先全量落未过滤表；
> 4. 【已完成第一版 #85/#87/#92】状态栏任务注册表消费 `TaskHandle`；分析命名确认后的物化/提升作业与洞察取样作业均已注册，后续只需在新增长任务时复用同一注册口；
> 5. 入口门禁复用 `ResultEntry::is_read_only()`（底层为 `SqlStatementType::Select` 分类）、`has_grid()` 和失败状态；需要回源续取时再要求连接/会话，已有本地 spill/staging 时不强制源连接。

1. **动作与弹窗顺序切片**
   - 调整 `open_enter_engine()` / `open_result_insight()`：移除打开弹窗前的 `materialize_current_for_engine()` 和 `has_more` 拦截；先完成设置、项目、端口、`SELECT` 只读和空结果门禁，再打开对应交互面。
   - 为「未取完也能打开分析命名弹窗」「非 SELECT 网格不进入分析/洞察」补 app/宿主测试。

2. **状态栏任务中心切片**
   - 增加工作台级最小任务注册表/任务句柄集合；全局状态栏提供任务按钮和 Popover，展示标题、运行进度、取消、成功/失败终态和失败信息，不扩展成完整调度平台。
   - 分析命名弹窗确认后应关闭或进入提交态，任务中心展示取数/CTAS/提升进度；洞察确认后同样在任务中心展示阶段 A，完成后再进入洞察阶段 B。

3. **分析物化任务切片**
   - 定义一次确认后的物化计划：来源 SQL/会话、目标类型、用户表名、注释、内部 staging 名、spill 复用或批次写入路径。
   - 新增无产品行数/字节上限的批次续取与 sink 路径；驱动分页大小仅作为内部批次参数。
   - 接 `TaskHandle` 进度/取消/失败；成功后再执行 rename、注释、`analysis_table_sources` upsert 或持久表 promote。
   - 覆盖取消、源库失败、本地写入失败、重名、无项目写连接、登记失败和持久化提升失败。

4. **洞察两阶段切片**
   - 【#90/#91 第一刀已完成】编辑器会话源的阶段 A 应用字段投影和 WHERE，经同一续取内核写入 `ResultSpill` 后改名为 `tmp_i_*` 隐藏基础表；阶段 B 再把该关系交给现有 `ProbeAmount`/采样逻辑。采样参数变化复用阶段 A，字段/WHERE 变化生成新代次。
   - 保持隐藏来源不写普通 `analysis_table_sources` 登记；数据对象树隐藏与命名弹窗行为仍由 #63 做真机/集成验证。
   - 【#93 已完成第一版取消闭合】任务中心取消后，单源/多源取样均退出 Loading 并显示可重试提示；多源不再启动后续来源，已完成的当前来源样本保留在对应槽位，取消后的画像结果不得覆盖面板。该取消是协作式段边界取消，不承诺立即终止正在执行的服务端查询或本地同步计算。
   - 【2026-12-29 已完成第一小步】源表画像的表级总行数改读阶段 A `source_rows`；列统计仍为阶段 B 样本口径，列级精确计数/空值等聚合若要全量化需另开查询，不能直接覆盖样本统计。
   - 待补：面板关闭或项目关闭的显式基础表释放、本地 `ReadyTable` 与导航树来源是否采用同一缓存模型、其余廉价聚合的口径与查询、多源逐页独立成功/失败/取消状态。

5. **候选值缓存小切片**
   - 在当前内存/spill 数据载体上增加最小按列缓存与追加/替换失效；不引入版本迁移。
   - 补「同一数据重复打开不重复扫描」「追加/重查后失效」「纯列宽列序变化不失效」测试。

6. **文档与注释清理**
   - 【2026-12-29 已完成】删除 `editor_result_actions.rs`、`editor_result_analysis.rs`、`editor_result_view.rs` 中旧源库全量分析询问、传输预算暂停弹窗和不可达状态；本文同步标明 #86/#87 批次 sink 与任务中心才是分析主路径。
   - 【2026-12-29 已完成】删除结果网格和页签中的“只用当前已抓行运行自定义分析 SQL”链路，包括 `ResultRequest::Analysis/AnalysisCustom`、旧 `run_analysis()`、`analysis_task`、菜单/弹窗/测试，以及随后无生产者的 `Placement::Analysis`、`ResultEntry.analysis`、`ResultSyncInput.is_analysis` 和刷新/计数/续取禁用分支。
   - 当前用户指南已改为“命名确认后后台落表 + 洞察两阶段取数”的口径；历史 CHANGELOG、release notes、进度和时间线交接文档保留当时记录，不回改。

---

## 6. 动代码前仍需核实

- 当前 `materialize_current_for_engine()`、`analysis::request_for()`、`materialize_named()` 在文档结果工作区重构后的最新签名和调用方；顶部分析/洞察按钮的可见性是否已统一使用 `ResultEntry::is_read_only()`，还是仅检查 `has_grid`。
- `fetch_source_segments()` 如何绕开普通浏览的 `FetchAllBudget` 并按段接入 DuckDB sink；若不能直接复用，最小改造是新增无界流式变体还是在 app 侧逐段调用更低层 fetch API。
- 洞察字段/WHERE 已确定按来源智能选择；实现时仍需统一 SQL 构造、标识符引号、方言判断、不可安全下推时的回退路径和血缘记录。
- 洞察确认弹窗复用现有 `probe_dialog.rs` 时，如何把“字段 + WHERE”与“取数范围/采样”在 UI 上明确分组，并把结果集入口的阶段 A 与后续画像阶段 B 接到同一任务记录。
- 工作台级任务注册表的归属（`Shared` 或独立 service）、任务句柄跨编辑器宿主提交后的生命周期，以及状态栏 Popover 复用 gpui-kit `Popover` 的具体 API。
- `analysis_table_sources` 对 `kind=Result`、`sql_text`、`requires_json` 的重载语义；已确认默认保存产生当前结果 Tab 的实际查询，首次原始 SQL 作为血缘字段或来源信息保留，具体存储位置以现有 schema 最小扩展为准。
- 项目分析库写连接、对象树刷新和临时表 rename/promote 的跨连接可见性与失败回滚边界；后台提升期间重名、注释失败、对象树刷新失败的终态提示。

---

## 7. 2026-12-29 删除与验证记录

- `5813e55e refactor(analysis): 删除旧源库全量分析询问链路`：删除 app 层源库全量分析询问、传输预算暂停弹窗和对应一次性请求/桥接代码；通用分段取数内核仍保留给旧洞察共享来源与普通浏览。
- `67d6d55c test(app): 补齐结果宿主测试全局设置`：`editor_exec_pump` 与 `editor_result_view` 的窗口宿主测试在构造前补齐 `Settings` 全局，修复测试夹具缺失导致的 panic；未改生产行为。
- `aecef242 docs(analytics): 回写旧分析询问链删除状态`：同步本文当前状态、任务复用边界和清理清单。
- `4b2cc418 refactor(analysis): 删除旧自定义 SQL 分析入口`：删除旧菜单、请求枚举、弹窗、执行器、任务槽和对应测试；保留命名落表、源库续取、洞察取样与任务中心链路。
- `903b53e6 refactor(analysis): 删除旧分析结果标记层`：删除无生产构造方的 `Placement::Analysis`、`ResultEntry.analysis`、`ResultSyncInput.is_analysis` 及刷新/计数/续取/全量重抓旧禁用分支。
- 已通过的定向验证：
  - `cargo test -p rds-app --lib`：147 passed / 0 failed。
  - `cargo test -p rds-app --test editor_result --test editor_result_exec`：6 + 34 passed / 0 failed。
  - `cargo test -p rds-app --test editor_exec_pump --test editor_result_view`：11 + 32 passed / 0 failed。
  - `cargo test -p rds-insight`：lib 280、`column_profile_e2e` 14、`federated_sample` 2、`ui_contract` 7，均通过。
  - `rds-workbench` lib：361 passed / 0 failed。
  - `cargo test -p rds-engine source_materialize`：退出码 0。
- `4b2cc418` / `903b53e6` 删除后复跑：
  - `cargo check -p rds-result-panel -p rds-app --all-targets`：通过。
  - `cargo test -p rds-result-panel`：lib 599 passed、`scroll_bench` 1 passed、doctest 0 passed / 1 ignored。
  - `cargo test -p rds-app --lib`：141 passed / 0 failed。
  - `cargo test -p rds-app --test editor_result --test editor_result_exec --test editor_exec_pump --test editor_result_view`：6 + 30 + 11 + 30 passed / 0 failed。
- 已知无关失败：`rds-workbench --test connection_render_matrix` 中 `outline_section_collapses_from_its_whole_title_row` 仍因 gpui-kit Dialog 内元素定位/已完成帧断言失败；失败栈位于连接配置弹窗，不经过结果分析物化代码。该问题应单独修复，不能算作本次删除引入的回归。
- 旧“当前已抓行 → 自定义分析 SQL → 本地桥接表结果页”链路及其结果标记层已按用户明确指令删除。`materialize_current_for_engine()` 仍服务“已完整位于本地的结果进入洞察”的桥接分支；它不是旧自定义 SQL 结果页链路，是否改为洞察确认后的后台任务属于 #88/#61 的本地来源统一切片。
