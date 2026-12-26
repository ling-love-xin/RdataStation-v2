# 编辑器 M7 遗留清单（合并 main 前记录）

- 记录时间：2026-12-01
- 分支 / HEAD：`feat/editor-refactor` @ `7cd029bd`（记录时）
- 复核：2026-12-01，`main` @ `016c163c`（见 §9）；同日 `CountRows`（`0bfe5491`）、`RunGroupingQuery`（§2.1）、工具栏 `F-4a` 四条命令（§4.1）、**F-4 主体「渲染消费 `ToolbarLayout`」**（§4.2）、**组折叠**（§4.3）、**书签按下态跟光标走**（§4.4）、**执行计划 `EXPLAIN`**（§4.5）相继落 `main`，复核结论随之更新
- 目标：把 M7 已完成的全部改动合入 `main`，把**未完成部分**原样记录在此，供合并后从整个项目视角复核。

## 0 结论

1. 这些遗留**不阻塞合并**：记录时全部表现为「入口存在、请求交回上层后无人消费」或「能力尚未接线」，编译、单测、门禁均通过（见 §8 的实测数字）。**2026-12-02 复核**后，§2 的执行类只剩 `LocateError` 一条真缺口（见 §2.4），其余已接或已定为不提供。
2. 合并形态：`main` 为 `05bb46bf`，是 `feat/editor-refactor` 的直接祖先（`git merge-base --is-ancestor main feat/editor-refactor` → 0），可 fast-forward；待合并提交 4 个（`4931a666` / `94970478` / `3a384fd5` / `7cd029bd`）。
3. 本清单**只记录事实与卡点**，不含方案推测；每条都给出可复核的文件位置或命令。

## 1 本分支已完成（M7）

| 提交 | 内容 |
|---|---|
| `ae90f884` | F-2 大文件档位 |
| `73cafff1` | F-3 写盘失败二次确认 |
| （F-5） | Python 语言服务按如实退场处理（状态栏保留「本版未启用」） |
| `4be6bc93` / `075d9f70` / `cbfdaf1d` | F-6a/b/c 诊断链（判断 → 目录缓存 → 映射上屏） |
| `c2889c35` / `11e44a9f` / `36868b87` | F-8a/b/c 历史面板 |
| `26e4c9fa` / `bb67bf5a` / `ca95719f` | 7-1 只读锁 |
| `f5d4dfdb` / `b37841a2` | 7-2 增删行事务 |
| `4931a666` | F-9 审计徽标 + `affected_rows` 沿回执带回 |
| `94970478` | 结果区三条 I/O（导出落盘 / 引用页取外键 / 目标表定位） |
| `3a384fd5` | 结果区五条（翻页 / 跳行 / 保存值 / 外部打开 / 打开设置页） |
| `7cd029bd` | 结果区「下发筛选」（关键词 → 每列 `CAST … LIKE`，`NewSet`） |

## 2 结果区执行类：17 条里 16 条已接（1 条明确不做、1 条仍挂起）

已接：Export / LoadReferences / OpenReferenceTarget / GoPage / GoRow / SaveValue / OpenValueExternally / OpenResultPanelSettings / PushdownFilter / **CountRows**（`0bfe5491`）/ **RunGroupingQuery**（§2.1）/ **FetchMore / FetchAll / AskFetchAll**（刀 1b 起已接，2026-12-02 复核更正，见 §2.2）/ **AnalysisCustom**（2026-12-02 刀 10，见 §2.3）。

明确不做：`RequestInsightColumn`（本版不提供，是既有产品决定，不是遗漏：`set_insight_available(false)` 在 `crates/app/src/editor_result_view.rs` 两处显式调用，`crates/workbench/src/view/lifecycle.rs:104` 注释写明理由，`crates/app/tests/editor_result_view.rs` 断言 `!insight_available`）。

仍挂起 1 条：

| 请求 | 卡点（附位置） |
|---|---|
| `LocateError` | 新栈没有「执行错误位点」的承载：`ExecMeta` / `ExecResult`（`crates/editor/model/src/contract/exec.rs`）无 line / column / offset / span 字段，`crates/app/src/editor_result_view.rs` 的 `ErrorCard { location: None }` 因此永远不摆「跳到错误处」。要先在模型层定「位点挂在哪、各驱动能否给出」，再谈按钮，见 §2.4 |

（原表里 `FetchMore` / `FetchAll` / `AskFetchAll` 的「挂起」与 `AnalysisCustom` 的「新栈无此窗」两条已作废：前者刀 1b 就接了，后者刀 10 换了通道落地。）

### 2.1 `RunGroupingQuery` 已接（2026-12-01 第四刀）

面板层本来就已经全套做好（`ResultRequest::RunGroupingQuery { columns, duplicates_only }`、`ResultPlacement::Grouping` 在 `ResultStore::push` 里直接返回不建槽、`set_group_projection` / `write_group_grid` / `group_key_names` / `group_query` / `clear_group_projection`、分组页工具条与 `crates/sql/src/filter.rs::rewrite_with_grouping`）——**缺的只有三处接线**，本刀补齐：

1. 契约层 `Placement::Grouping`（`crates/editor/model/src/result.rs`）：不占结果槽，结论写进面板「分组」页的内嵌网格；
2. `EditorResultStore::record` 在映射之前截走它（`Recorded::Grouped { ok }`，保住 `Copy`），`placement_of` 给 `Some(ResultPlacement::Grouping)`（真值；即便被绕过，`push` 里也不建槽）；
3. 回执写路径：`ExecPump::pump` 认到 `Grouped` 后按文档找宿主调 `EditorResultHost::apply_group_reply`——**不**走 `resync`（`resync` 是主结果集投影，分组若走它会看起来像又跑出一份结果）。成功 `set_group_projection`、失败 `clear_group_projection` 原地摆原因、取消/流/提示保持原样不清上一次投影。

翻译层 `plan()` 走 `rewrite_with_grouping`（分组键取**当前结果**的列名 → 包派生表，顶层 `LIMIT`/`ORDER BY` 去掉，`HAVING COUNT(*) > 1` 表达「只看重复行」），`show_sql: false`（替用户拼的语句不摊进「执行SQL」页签）。

验证：`cargo check -p rds-app --tests` 通过；`editor_result` 4 / `editor_result_exec` 29 / `editor_result_store` 7 / `editor_result_view` 19 / `editor_exec_pump` 9 / `rds-sql` 257+10 / `rds-result-panel --lib` 540 全绿。

**已接但有一处形状差异**（`7cd029bd` 已写在代码注释里）：`ExecRequest` 无下发载荷，新结果条目的 `pushdown` 仍为 `None`，刷新会重跑「已包一层 `rds_filtered`」的语句——功能对、形状多一层。

### 2.2 `FetchMore` / `FetchAll` / `AskFetchAll` 的现状更正（2026-12-02 复核）

§2 原文写「挂起、缺请求载荷」，**实际刀 1b 起已接线**。本轮逐处核对：

- `FetchMore`：`crates/app/src/editor_result_exec.rs` 翻成 `Placement::Append` + `FetchDirective::page_after(已加载行数)`；
- `FetchAll`：同文件翻成 `Placement::Replace` + `FetchDirective::everything()`（从第 0 行取到底，不能接在已加载段后面，否则整段重行）；
- `AskFetchAll`：宿主 `crates/app/src/editor_result_actions.rs` 按 `entry.can_fetch_more()` 决定弹确认浮层还是回一句「已经取完了」，确认后把 `FetchAll` 推进队列；
- 用例：`crates/app/tests/editor_result_exec.rs` 的 `fetch_more_appends_the_next_page_from_loaded_rows` / `fetch_more_without_more_is_refused_not_rerun` / `fetch_all_reruns_everything_and_replaces_the_slot` / `ask_fetch_all_is_left_to_the_host_not_the_translator`，`crates/app/tests/editor_result_view.rs` 的 `ask_fetch_all_is_intercepted_by_the_host_not_the_executor`。

两条都是**重跑**语义（不是流式续传）：引擎落成 `LIMIT/OFFSET` 窗口，原查询 `ORDER BY` 不稳时两段之间可能重复或跳过行。这句取舍写在 `notice` 里，用户点「下一段」时能看到。

### 2.3 `AnalysisCustom` 已接（2026-12-02 第十刀）

**口径**：分析对象 = 当前活动结果；`{table}` 是唯一占位符，由执行器替换（界面不拼串）；数据源是**已经抓到的那批行**（不重跑源库）；执行在**进程内 DuckDB 单例**；落位 = 新开一份结果集并带 `analysis` 标记。

**链路**（右键「分析这份结果集…」→ 新集）：

1. 网格 delegate 的 `analyze_result_set_hook`（`crates/result_panel/src/grid/delegate.rs`）入队 `ResultRequest::AnalysisCustom`；
2. 宿主 `EditorResultHost::dispatch_requests` 就地开确认对话框（`crates/app/src/editor_result_actions.rs::open_analysis_dialog`：标题 / 默认 `SELECT count(*) AS "行数" FROM {table}` / 行数提示 / 取消 +「运行分析」）；
3. 确认后回队 `Analysis { sql }`，宿主 `run_analysis` 在后台跑 `crates/app/src/editor_result_analysis.rs::run`——`materialize_rows` 建 `tmp_q_*` 桥接表 → 替换 `{table}` → `open_for_result_set("结果集分析").run(sql)` → 回成 `TableData`；
4. `analysis_done` 记一条 `Envelope`（`Placement::Analysis`）落新集，提示「分析完成：N 行 · X ms（桥接 N 行，按显示文本建表）」。

**落位与展示**：`Placement::Analysis` 是 `crates/editor/model/src/result.rs` 的新变体，和 `NewSet` 的唯一差别是「条目带 analysis 标记、不参与重跑源库语义」；`EditorResultStore::placement_of` 仍映射成 `ResultPlacement::NewSet`（建槽），`entry_of` 把 `analysis` 写进条目；面板标签徽标对分析结果显示「本地」（不显示通道、不算「·旧」）。

**拒绝口径**：`plan()` 对 `entry.analysis` 的 `Refresh` / `FetchMore` / `FetchAll` 一律如实拒绝（桥接临时表已不在，重跑源库取不回这份数据）；`plan()` 收到 `Analysis` 也拒绝——分析不经执行通道，归属是宿主 + 进程内 DuckDB。

**边界（如实记录）**：

- 桥接走**显示矩阵档**：值按网格展示文本进 DuckDB，类型由 JSON 值推断，数值列可能整列 `VARCHAR`（`count(*)` 不受影响，做着比较的 SQL 要自己 `CAST`）。Arrow 事实档直灌缺原语——`create_analysis_temp_table_arrow` 只建洞察前缀 `tmp_i_`，查询前缀 `tmp_q_` 没有 Arrow 入口，混进洞察列表就是错口径，故不硬接；
- 分析 SQL 不做语法校验，DuckDB 报错原样回显；
- 空结果 / 失败回执不参与分析（宿主回「没有可分析的结果」），已在测试里钉住；
- 分析结果是否自动切为活动集依赖 `ResultStore::push(NewSet)` 的既有行为，本轮未单独断言。

**验证**：`crates/app/src/editor_result_analysis.rs` 内 5 条（含真库 e2e：3 行 2 列 → `tmp_q_` → `count(*)` 得 3）；`editor_result_view` 28 条（+2：分析回执落新集且徽标「本地」、钩子装上并被宿主拦下）；`editor_result_exec` 的 `analysis_opens_a_new_result_set` 改为 `analysis_is_not_the_exec_channel_business`（断言拒绝）；`rds-result-panel` / `rds-editor-model` 全量绿；`tools/editor-gates.ps1` 全部 PASS。

### 2.4 `LocateError` 为何仍挂起（2026-12-02 复核）

按钮的问题不是「没接线」，而是**模型层没有位点可接**：`ExecMeta` / `ExecResult`（`crates/editor/model/src/contract/exec.rs`）里没有 line / column / offset / span，`crates/app/src/editor_result_view.rs` 只能写死 `ErrorCard { location: None }`，「跳到错误处」按钮因此永不出现。

要收它得先答两个问题（本轮未做）：

1. 位点挂在哪：`ExecMeta`（元数据，跟回执走）还是 `ExecResult`（结果体）？关系到所有驱动的一致形状与序列化；
2. 各驱动能否稳定给出位点：DuckDB / MySQL / PostgreSQL 的错误文本格式不同，能否解析出可靠位点需逐驱动实测；给不出的驱动要允许 `None` 而不是编位点。

按「按顺序继续」的口径，这一条留作下一刀。

## 3 结果集模块（按用户口径暂缓）

- **7-6 列类型化编辑器**：范围已收窄为**仅 SQL 结果集**（对齐 DBeaver）。非结果集表格（流输出 / 富输出 / 脚本输出 / CSV 预览 / 表数据浏览）一律 `editable = false`，只提供读、排序、筛选（台账 2026-11-29 记有用户原话）。
- **7-7 结果会话恢复**：未开工。
- **F-1 结果集即时换样式**：**已落地**（`016c163c`，2026-12-01）。新增 `ResultStylePort` 接缝 + `EditorResultHost::reapply_result_style` + 工作台 `on_settings_changed` 调用，行为测试 `crates/app/tests/editor_result_style.rs`（改设置不重开文档，已上屏面板读到新值）。
  - 复核提醒：`git grep -E "apply_result_style|result_style" -- crates` 的 12 个命中是 `workbench_shell::result_style::*` **类型模块**（`ColumnHeaderExtra` / `TypeStylePrefs` / `NumberFormatPref` 等偏好枚举），不是入口函数；按命中数判断「是否落地」会误判，必须看有没有「重读并重绘已上屏面板」的调用点。

## 4 工具栏 F-4：布局消费已落（主体），目录 12 项全部有命令（2026-12-02 刀 9 清零）

- **渲染已按 `ToolbarLayout` 出按钮**（2026-12-01 第六刀，§4.2）：`crates/editor/ui/src/panel/view.rs` 的 `toolbar()` 把 `panel.toolbar_layout()` 传进 `chrome/toolbar.rs::build`；`build` 先按 `layout.groups()` 出**布局段**（段的标题、段内顺序、可见性全由布局决定），再把「命令表仍在 `Place::Toolbar`、但布局目录里没有对应项」的固定项按 `ORDER` 六组补在布局段之后——保存 / 另存为 / 打开 / 注释 / 脚本 / 书签上一处·下一处 / 导出结果 / 语言服务共 8 条，功能入口一个不丢。
- `ToolbarLayout` 管的 `ToolbarItemId` **12 项是旧库 SQL 执行簇**（`crates/editor/model/src/toolbar.rs:16-41`），与命令 id 不同源；映射由 `crates/editor/ui/src/chrome/toolbar.rs::command_of` 显式声明，**12 项里 11 项有对应命令**：`ExecRun`→`editor.execute`、`ExecAll`→`editor.execute-all`、`ExecCurrent`→`editor.execute-current`、`ExecSelection`→`editor.execute-selection`、`ExecNewSet`→`editor.execute-new-set`、`ExecBatch`→`editor.execute-batch`（刀 8，§12.8）、`Explain`→`editor.explain`（第九刀，§4.5）、`Format`→`editor.format`、`History`→`editor.history`、`Template`→`editor.insert-template`（第十一刀，§4.7）、`Translate`→`editor.translate`（刀 6，§12.7）；`TxAutoCommit`→`editor.tx-auto-commit`（刀 9，§12.9）。**12 项全部接上，无 `None` 分支**。
- **F-4a（2026-12-01 第五刀）已补 4 条命令**：`ExecCurrent` / `ExecSelection` / `ExecNewSet` / `History`，命令、动作、dispatch、执行入口与工作台口全部接通（细节见 §4.1）。
- **原来的「缺能力」项 `TxAutoCommit` 已于 2026-12-02 随刀 9 销号**（§12.9）：`ConnectionPort` 加 `in_transaction` / `begin_transaction` / `commit_transaction` 三个带默认实现的端口方法，`WorkbenchConnections` 落**手动事务**（点一次 `BEGIN`、再点 `COMMIT`），状态栏加 TX 段、工具栏「事务」格带 `toggled`。下表整行留档，**已不再是现状**：

| 目录项 | 缺什么（实证位置，已销号） |
|---|---|
| `TxAutoCommit` | 事务状态端口。`crates/result_panel/src/auto_refresh.rs:33` 注释写明「本仓没有事务状态端口可问，固定取 autocommit 口径」；`auto_commit` / `autocommit` 在运行期零命中。**但事务底座已在**：`crates/app/src/editor_ports/sql.rs` 的 `WorkbenchSqlGateway` 走 `SqlService::{begin,commit,rollback}_transaction`、引擎侧 `sql_service.rs` 有 `is_in_transaction`，缺的是「把这条连接在不在事务里」暴露给编辑器（`SqlGateway` 无状态方法、`ConnectionPort` 无事务方法、状态栏无 TX 段）；另按钮语义（只读徽标 / 手动事务开关 / 自动提交开关）用户未拍板，见 §12.3 结论 |

- `ExecBatch` / `Translate` 两行已分别随刀 8、刀 6 销号：`ExecBatch` 走「整篇切语句 → 逐条顺序提交 → 回执驱动续跑」（§12.8），`Translate` 走「先预览再确认」（§12.7）。

- `Template` 一行已于第十一刀销号（§4.7）。**原表对它的判断是错的**：写「全仓模板命中都是连接模板与 `sql_gen.rs` 的 DML 模板」，而 `crates/store/src/persistence/sql_template_store.rs` 早就有 SQL 模板库（6 条内置、`get_all()` 出口）。教训：判「有没有能力」要按**能力对象名**（template store / snippet / library）在各 crate 的 `src` 里搜，不能只搜「模板」这一个词的中文实现。

- 结论：F-4 目录 **12 项全部接通**，缺能力项清零（2026-12-02 刀 9 补上最后一项 `TxAutoCommit`）；**组折叠已落进渲染**（§4.3），**面板入口与折叠开关已随第十刀迁移**（§4.6：工具栏最右 `···` → 自定义面板，组头行自带折叠 `Switch`）；在此之前折叠态只能靠旧布局串（`encode` 的 `;` 段）经会话恢复带进来。

### 4.1 F-4a 已补的四条（2026-12-01 第五刀）

1. **取段**（`crates/editor/services/src/sql/scope.rs`）：新增 `statement_only(text, cursor) -> Option<RunTarget>`（来源标签 `Statement`，**忽略选区**）与 `selection_only(text, selection) -> Option<RunTarget>`（只吃选区，空选区返回 `None` 而**不回退**到光标语句）。测试 `crates/editor/services/tests/sql_scope.rs` 加 2 条。
2. **执行入口**（`crates/app/src/editor_run.rs`）：`RunCommand` 由三档扩到六档（`Execute` / `ExecuteCurrent` / `ExecuteSelection` / `ExecuteNewSet` / `ExecuteAll` / `Script`），`parse` 认三个新标签，`placement()` 一律 `NewSet`。`ExecuteNewSet` 与主执行取段相同、落位也相同——**本仓执行类已固定新结果集**（`editor_run.rs` 原注释：旧实现 2026-10-27 口径），两项同义是既成事实，等主执行改回「覆盖当前结果」才分家。
3. **命令表 / 动作 / dispatch**：`crates/editor/model/src/command.rs` 加 4 条 `CommandSpec`（`editor.execute-current` / `editor.execute-selection` / `editor.execute-new-set` / `editor.history`）与新谓词 `runnable_with_selection`；`crates/editor/ui/src/commands.rs` 加 4 个 `doc_action!`（`ALL` 17 → 21）；`crates/editor/ui/src/body/edit_commands.rs::route` 加 4 个标签到 `Route::Host`；`crates/editor/ui/src/panel/dispatch.rs::HANDLED` 18 → 22；`crates/editor/ui/src/chrome/toolbar.rs::group_of` 补 4 条映射（`Run` 组三条 + `History` 归 `File`）。
4. **落位**（本刀先取 `PALETTE_AND_MENU`，第六刀改扩）：4 条命令的 `places` 当初取 `PALETTE_AND_MENU`，原因是工具栏渲染**还没读 `ToolbarLayout`**，放进 `Place::Toolbar` 会让目录声明「默认隐藏」的项变成常驻按钮。**该理由已随 F-4 主体失效**：第六刀把这 4 条与 `editor.execute-all` 一并改成 `TOOLBAR_AND_MENU`——布局段按 `visible_items()` 出按钮，`ExecCurrent` / `ExecSelection` 默认隐藏（只有用户在「自定义工具栏」里勾上才出现），`ExecNewSet` / `ExecAll` 在默认布局里可见。
5. **历史面板**（`crates/workbench/src/view/workspace.rs`）：`view.history` 走**已有的** `doc_commands` 命令标签口，落点是 `WorkbenchView::open_right_panel(RightPanel::History, window, cx)`——tab 挂载/激活只在本视图的 DockArea 上做得到，`Shared::open_right_panel` 只改状态。右侧历史 tab（`HistoryPanelTab`）与实体装配在 `crates/app/src/history_panel_install.rs` + `crates/workbench/src/panels/right_tabs.rs:251` 早已存在，缺的正是这个入口。
6. **顺手修掉「选区恒为空」的前置缺陷**（做第 2 条时暴露）：`HostCommand.offsets` 来自 `gpui-base` 的 `cursor_offsets()`，语义是**每个 selection 的游标**（`vendor/gpui-base/src/input/base/state.rs:3732`），单光标时只有一项、**不含锚点**；而 `HostCommand` 的注释与 `editor_run::selection_of` 都按 `[cursor, anchor, ..]` 解析 → app 侧算出的选区恒为 `cursor..cursor`，主执行的「选区优先」实际从未生效（实测 `run.execute` 提交的是光标那条语句，不是选中文本）。改法：`HostCommand` 增 `selection: Option<(usize, usize)>`（`crates/editor/ui/src/panel/view.rs`），由 `EditorBody::selection_offsets(cx)`（`crates/editor/ui/src/body/mod.rs`，读内核 `selected_range`，空选区返回 `None`）在两个构造点（`handle` 的 `Route::Host` 与 `fire`）填好；`target_for(..., selection)` 只认这一项，`offsets` 退为「光标落点」，旧注释同步改写。

**验证**（`D:\RdataStation\RDS\wt-tb`，共享 `CARGO_TARGET_DIR`，`-j 1`）：

- `cargo check --offline -p rds-editor-model -p rds-editor-services -p rds-editor-ui` exit 0（仅既有 `unused variable: schema` 警告）；`cargo check --offline -p rds-app -p rds-workbench --tests` exit 0。
- 全绿：`sql_scope` 14（新增 2）、`command_table` 9、`chrome` 16、`edit_commands` 9、`panel_view` 25、`panel` 20、`editor_gateway` **58**（新增 4，56 → 58）。
- 期间两条红（`the_explicit_selection_command_takes_only_the_selection` / `execute_current_ignores_the_selection_and_runs_the_caret_statement`）由第 6 条修掉；测试夹具同时改成「先 `reveal` 落光标、再 `select_range`」——顺序反了会被内核的 `set_cursor_position` 清掉选区。

### 4.2 F-4 主体（2026-12-01 第六刀）：渲染消费 `ToolbarLayout`

1. **渲染层重写**（`crates/editor/ui/src/chrome/toolbar.rs`）：`Entry` 去掉 `group` 字段（分组改由「段」承载）；新增 `ToolbarSection { title, entries, tail_separator }` 与 `ToolbarModel { sections }`，对外 `sections()` / `is_empty()` / `entries()`（迭代器）/ `section_of(id)`。`build(spec, ui, bookmarked, lsp_on, layout)`：先按 `layout.groups()` 出**布局段**（`visible_items()` → `command_of` → `entry_of`，空段跳过、标题取 `group.head.label()`），再按 `ORDER` 六组补**固定段**（只收 `Place::Toolbar` 且 `item_of(id).is_none()` 的命令）。
2. **映射表**（同文件）：`pub fn command_of(item) -> Option<CommandId>`（12 项目录里 7 项有命令）与 `pub fn item_of(id) -> Option<ToolbarItemId>`（反向）。`Group` / `group_of` **保留**——`chrome/menu.rs` 的 `Section{group, items}` 与 `ORDER` 仍依赖它们。
3. **消费点**（`crates/editor/ui/src/panel/view.rs`）：`toolbar()` 多传 `self.panel.toolbar_layout()`；`render()` 按 `model.sections().enumerate()` 每段一个 `ToolbarGroup::new(format!("editor-toolbar-section-{index}"))`；`restore()` 与 `set_toolbar_layout()` 的「渲染消费点还没接」注释改为已接。`crates/editor/ui/src/panel/mod.rs` 的 `toolbar` 字段注释同步。
4. **命令表**（`crates/editor/model/src/command.rs`）：`editor.execute-current` / `execute-selection` / `execute-new-set` / `editor.history` 由 `PALETTE_AND_MENU` 改 `TOOLBAR_AND_MENU`；`editor.execute-all` 由 `MENU_ONLY` 改 `TOOLBAR_AND_MENU`（布局里 `ExecAll` 默认可见，旧库也摆它）。
5. **用例**：`crates/editor/ui/tests/chrome.rs` 删旧三条、新增五条——`toolbar_follows_the_layout_order_and_visibility`（默认布局：第 0 段标题「执行」+ entries `execute`/`execute-all`/`execute-new-set` + `tail_separator`；第 1 段标题「自动提交」+ `format`/`history`；固定段 8 条；总 13 格）、`toolbar_hidden_items_disappear_and_order_comes_from_the_layout`（藏 `ExecAll` + `move_item(History, Left)` → 段内序变 `[history, format]`）、`toolbar_covers_every_layout_command`、`toolbar_disables_what_predicates_forbid`、`toolbar_reports_toggle_states`。`tests/panel_view.rs` 的工具栏全覆盖用例改为「每条 id 必在 `Place::Toolbar` 集合内 + 无重复 + 默认不出现 `editor.execute-current` + 保存可点」；`tests/panel.rs` 的 `工具栏顺序等于命令表工具栏顺序` 去掉 `Toolbar <= Palette` 断言（工具栏品类已由布局决定，不再是命令面板的子集），改为 `Toolbar <= Menu && Palette <= Menu`。

**验证**（`D:\RdataStation\RDS\wt-tb2`，共享 `CARGO_TARGET_DIR`，`-j 1`）：

- `cargo check --offline -p rds-editor-model -p rds-editor-ui --tests` exit 0（7m22s，无新增 warning）。
- 全绿：`chrome` 17、`panel_view` 25、`panel` 20、`edit_commands` 9、`editor_gateway` 58、`rds-editor-model --lib` 27。
- 期间两条红都已修：① 编译 `E0599`（`model.entries().iter()`，`entries()` 已改成迭代器）；② `panel` 那条 `Toolbar <= Palette` 断言随布局扩品类失效，改成对各位置都包含于 `Menu`。
- 落 `main` 前已 rebase 到当时最新 `main`（`a70e9a45`，含并行线三条 result_panel 文档提交）：`cargo check` 24.56s exit 0，六组测试重跑同步全绿（`chrome` 17 / `panel_view` 25 / `panel` 20 / `edit_commands` 9 / `editor_gateway` 58 / `editor-model lib` 27）。

**未做**：§4 表里 5 项的能力前置。**既有缺陷（非本刀引入）**：`EditorView::toolbar()` 的 `bookmarked` 曾硬传 `false`（工具栏「书签」按钮的开关态永不亮）——已在 §4.4 修掉。**待拍板**：主执行是否改回 `Replace`（当前 `Execute` 与 `ExecuteNewSet` 同落 `NewSet`）。

### 4.3 组折叠（2026-12-01 第七刀）：`folded` 进渲染

1. **模型层**（`crates/editor/ui/src/chrome/toolbar.rs`）：`ToolbarSection` 增 `folded: Option<Vec<Entry>>`（`Some` = 本段已折叠，`entries` 只剩组首一件，其余在 ▾）；新增 `ToolbarModel::all_entries()`（段内 + 折叠菜单成员），`section_of()` 也认菜单成员。折叠判定与旧库同口径：`visible.len() >= 2 && layout.is_collapsed(group.head)`，且 ▾ 真收得出成员——收不出就保持展开（不给空下拉）。
2. **菜单成员口径**：`FOLD_MENU_FAMILY` 只收执行族（旧库实证：非执行族动作要 `&mut Window`，菜单回调拿不到可靠窗口）。**比旧库多收 `ExecNewSet`**：它同为不需窗口的执行族，旧库清单（Run/All/Current/Selection/Batch）漏了它，折叠后会丢掉「在新结果标签中执行」入口——折叠是收纳，不该吞按钮。
3. **渲染层**（`crates/editor/ui/src/panel/view.rs`）：抽出 `EditorView::command_button`（展开段的格与折叠组首都用它，点击仍走 `handle`）；折叠段用 vendor 的 `DropdownButton`（`gpui_kit::component::button::DropdownButton`，0.10.0 vendor 实证存在；`Sizable` 由 `gpui_kit::component::Sizable` 引入）+ `PopupMenuItem`：组首按钮 + ▾ 半区。
4. **用例**（`tests/chrome.rs`，+2）：`toolbar_folds_a_group_into_head_plus_menu`（折第 0 段：段内只剩 `editor.execute`，▾ 成员 `[execute-all, execute-new-set]`，段尾分隔符不变，`entries()` 11 / `all_entries()` 13）；`toolbar_keeps_a_group_open_when_folding_would_leave_an_empty_menu`（藏掉另外两项后即使布局记着折叠也按展开摆）。

**验证**：`cargo check -p rds-editor-ui --tests` exit 0（无 warning）；`chrome` **19**（+2）、`panel_view` 25、`panel` 20、`edit_commands` 9、`editor-model lib` 27、`editor_gateway` 58。

**未做 / 已知缺口**（本节记录的是第七刀当时的状态，折叠入口已由第十刀 §4.6 补上）：
- ~~**没有"点折叠"的 UI 入口**~~：`ToolbarLayout::toggle_collapsed` 在第七刀时运行期零调用（只有测试调用）；旧库的开关在「自定义工具栏面板」组头行（`Switch` + 折叠），该面板当时尚未迁移。**第十刀已迁移**：`chrome/toolbar_customize.rs::render` 的组头行挂折叠 `Switch` → `EditorView::apply_toolbar_op(ToggleCollapsed)`，见 §4.6。折叠态另可由会话恢复的布局串（`encode` 的 `;` 段）带进来——`decode` 会校验"折叠键必须是真实组头"（`crates/editor/model/src/toolbar.rs:480-495`），所以不是死分支。
- **视觉未目视确认**：第七刀只跑组件/模型层用例，未启动 GUI（按用户口径需人工确认后再说）；第十刀的呈现同样待人工确认。

### 4.4 书签按下态跟光标走（2026-12-01 第八刀）

1. **问题**：`crates/editor/ui/src/panel/view.rs::toolbar()` 曾把 `bookmarked` 硬传 `false`（非本轮引入），工具栏固定段的「切换书签」（`editor.toggle-bookmark`，`crates/editor/model/src/command.rs:340`，`TOOLBAR_AND_MENU`）因此永远抬起——`chrome/toolbar.rs::entry_of` 只把 `bookmarked` 用于这一条的 `toggled`。
2. **改法**：`toolbar()` 签名加 `cx: &App`，书签态取**光标所在行**：`self.panel.state().has_bookmark(self.cursor_position(cx).0)`（`cursor_position` 与 `has_bookmark` 同为 0 起口径，与 gutter 打点同一份 `PanelState::bookmarks`）。调用点同步：`render()` 传 `cx`；`tests/panel_view.rs` 两处 `view.toolbar(cx)`。
3. **用例**（`tests/panel_view.rs`，+1）：`toolbar_bookmark_toggle_follows_the_cursor`——光标第 0 行无书签时 `toggled=false`；在该行 `handle("nav.toggle-bookmark")` 打出书签后变 `true`（并先断言状态里真有第 0 行）；`reveal(1, 0)` 挪到无书签行后回到 `false`（钉住"按下态跟光标走，不是一旦按下就固定"）。

**验证**：`panel_view` **26**（+1）、`chrome` 19、`panel` 20、`edit_commands` 9 全绿；改的是视图签名，`editor-model` 与 `editor_gateway` 不涉。

**未做**：`bookmarked` 目前只覆盖「当前行是否已有书签」，不含"书签集合非空"这类更细的按钮语义；旧库是否按 `BTreeSet` 非空点亮按钮未核（本节不做推断）。

### 4.5 执行计划（2026-12-01 第九刀）：`EXPLAIN` 按方言前缀下发

1. **前缀表**（**原实现** `crates/app/src/editor_run.rs::explain_prefix`，已于 S1 收敛到 `rds_sql::explain_sql`，见本节末「后续修正」）：`postgres` / `mysql` / `duckdb` → `EXPLAIN `；`sqlite` → `EXPLAIN QUERY PLAN `（裸 `EXPLAIN` 吐的是 VDBE 字节码，不是查询计划）。`mssql` / `oracle` / `ansi` 及方言不可得一律 `None`——**明确拒绝**，不硬拼一条必然报错的 SQL。`explain_code(dialect, code)` 负责拼装，`None` 即拒绝理由的来源。
2. **方言来源**：`editor_gateway` 新增 `Entry::dialect_of(id)` —— 适配器 `binding(id).exec()` 取 `ExecTarget::Connection(ConnRef)`，再问 `Ports.connection.dialect(conn)`，与 `catalog_snapshot` 的 `driver` **同一个口**（补全认的方言与计划拼的前缀不许分叉）。为此 `diag_ports` 由 `RefCell<Option<DiagPorts>>` 改为 `Rc<RefCell<Option<DiagPorts>>>`，`Entry` 与网关共享同一份（端口只有一个真相）。
3. **执行入口**（`editor_run.rs`）：`RunCommand` 六档 → 七档（新增 `Explain`），`parse` / `tag` / `placement`（`NewSet`，计划与普通结果并排比对才有用）/ `target_for`（取段同主执行：选区优先 → 光标语句）；`explain_refusal(dialect)` 给两句区分明确的理由（「没绑定可识别方言的连接」vs「方言 X 暂不支持」）。
4. **命令表 / 动作 / dispatch / 路由 / 工具栏**：`command.rs` 加 `EXPLAIN_PLAN`（`editor.explain`，`when: runnable`，`TOOLBAR_AND_MENU`）并进 `COMMANDS`（22 → 23）；`ui/commands.rs` 加 `doc_action!(ExplainPlan => "run.explain")`（`ALL` 21 → 22）；`body/edit_commands.rs::route` 加 `run.explain` → `Route::Host`；`panel/dispatch.rs::HANDLED` 22 → 23；`chrome/toolbar.rs::command_of` 的 `Explain` 由 `None` 改为 `editor.explain`（12 项里 8 项有命令），`group_of` 把 `editor.explain` 归 `Run`。
5. **布局后果**：布局第 2 段（组头 `Explain`，标题「执行计划」）此前整段无命令被跳过，本刀起该段只剩一格（`Translate` / `Template` 仍无命令）；默认工具栏 13 格 → **14 格**，段结构由「执行 / 自动提交 / 固定段」变为「执行 / 执行计划 / 自动提交 / 固定段」。`tests/chrome.rs` 的段结构、总格数、折叠后 12 格、菜单 23 条断言随之重算。
6. **用例**：`editor_run.rs` 内联 6 条（前缀四家 / 越界方言拒绝 / 拼装与 `None` / 标签往返 / 取段同主执行 / 选区优先）；`crates/app/tests/editor_gateway.rs` 加 2 条端到端——`explain_wraps_the_statement_with_the_dialect_prefix`（`DialectPort("duckdb")` → 提交 `EXPLAIN select 1`、`NewSet`）、`explain_is_refused_for_a_dialect_out_of_scope`（`mssql` → **零提交**）；新增 `DialectPort` 夹具，连接口同一个 `Arc` 同时喂适配器与 `attach_diagnostics`。

**验证**（`D:\RdataStation\RDS\wt-tb2`，共享 `CARGO_TARGET_DIR`，单命令单 target）：

- `cargo check -p rds-editor-model --tests` / `-p rds-editor-ui --tests` / `-p rds-app --test editor_gateway --offline` 均 exit 0（仅既有 `unused variable: schema` 警告）。
- 全绿：`chrome` **19**（改 4 条断言的数字，条数不变）、`panel_view` 26、`panel` 20、`edit_commands` 9、`rds-editor-model --lib` 27、`editor_gateway` **60**（58 → 60）。
- 期间三条红都已修：① `edit_commands::every_command_has_a_route` 失败——`run.explain` 没进 `route` 表，补 `Route::Host`；② `E0433/E0609`——`RunError` 未导入、`Entry` 没有 `diag_ports` 字段，按第 2 条改成 Rc 共享；③ `boot_with_dialect` 的 `E0106`（`&mut TestAppContext` + `&'static str` 两个输入引用无法省略输出生命周期），显式 `'a`。
- 另记一条**环境坑**（非代码问题）：共享 `CARGO_TARGET_DIR` 下第一次跑 app 测试时，`crates/settings` 报了 3 条 `cannot find GridDensity in workbench_shell::result_style`；单独 `cargo check -p rds-settings` exit 0，touch 相关源码后复跑即恢复——是陈旧制品的假错，别据此判断 main 基线坏了。

**后续修正（S1，2026-12-01）：本刀是重复实现，已收敛到 `rds-sql`**

- 事实：`crates/sql/src/explain.rs` 从 `19` 起就有 `pub fn explain_sql(dialect: SqlDialect, sql: &str) -> Option<String>`，语义与本刀手写的 `explain_prefix` / `explain_code` **完全同构**（MySQL / PG / DuckDB → `EXPLAIN`，SQLite → `EXPLAIN QUERY PLAN`，MsSQL / Oracle / Ansi → `None`），并且多做一件本刀没做的事：**裁掉尾部多余分号**（`EXPLAIN SELECT 1;;` 会拆出空语句而报语法错误）。全仓 `explain_sql` 在修正前**零生产调用**，只有自身测试。
- 修法：`SqlDialect` 增 `from_name(&str) -> Option<Self>` 与反向 `name()`（方言名 ↔ 枚举的唯一真相源，避免各处再写一份 match）；`editor_run.rs` 的 `explain_prefix` 删除，`explain_code` 收敛成一行 `explain_sql(SqlDialect::from_name(dialect?)?, code)`。
- 行为变化（属修复）：带尾分号的语句现在会被裁干净再拼前缀。
- 教训：这与 §4.7 是同一条教训的两面——判"有没有能力"必须按**能力对象名**在 `crates/sql/src/lib.rs` 的 `pub use` 全表里核（`explain_sql` / `transpile_with_report` 都在那儿），不能凭"我搜过关键词"下结论。

**未做（本刀边界）**：MSSQL / Oracle 的 `SET SHOWPLAN_ALL ON` 三段下发与 Oracle `PLAN_TABLE` 读取、以及「专用计划面板」（图形化 / 树形展示，而非把计划当普通结果集看）都不在这一刀；两者都要跳出「前缀 + 语句」的形态。

### 4.6 工具栏自定义面板（2026-12-01 第十刀）：`···` 入口 + 三段面板

1. **策略层**（`crates/editor/ui/src/chrome/toolbar_customize.rs`，新增）：`Row` 三态（`GroupHead` / `Item` / `Separator`）+ `ToolbarOp` 八变体（`SetVisible` / `MoveItem` / `MoveGroup` / `ToggleCollapsed` / `InsertSeparator` / `MoveSeparator` / `RemoveSeparator` / `Reset`）+ `build(layout) -> CustomizeModel` 纯函数。行序与组界一律复用 `ToolbarLayout::groups()`（面板看到的顺序**就是**工具栏上的顺序）；组尾分隔符跟在本组成员行之后，**没有归属组**的分隔符（前导 / 连续 / 末尾新增）补在末尾——否则用户加了分隔符却在面板上找不到、删不掉。
2. **渲染**（同文件下半段；`panel/view.rs` 只留 4 行瘦委托 `toolbar_customize::render(cx.entity())`）：`Popover`（**不用** `DropdownMenu`——菜单实体是缓存的，切换可见性后内容陈旧；`Popover::content` 闭包每帧重建，旧库同口径）+ `Button(Ellipsis)` 触发。面板宽 `TOOLBAR_CUSTOMIZE_WIDTH = 20.0`rem、`TOOLBAR_CUSTOMIZE_MAX_HEIGHT = 26.0`rem（两常量在 `chrome/mod.rs`，与旧库 `support/ui.rs:88/110` 同口径）。控件全用 `Switch` / `Button` / `Separator`（禁手搓）：组头行 = 组名 + 折叠 `Switch` + 整组上/下移；成员行 = 标签 + 可见 `Switch`（`fixed_visible()` 置灰）+ 单项上/下移；分隔符行 = ┃ + 左/右移 + 删除；底部「添加竖线分隔符 / 重置默认」。
3. **回调收口**（`panel/view.rs::apply_toolbar_op`）：面板所有操作走这一个入口（一个枚举 → `PanelState` 八个 `*_toolbar*` 方法），**真变化才** `emit(StatusChanged)`，恒 `notify`（没变化也让控件回弹到实际态）。宿主在退出快照里 `panel.toolbar_layout().encode()` 现取，所以面板上的改动天然随会话落盘，不需要面板自己写存储。
4. **模型 bug 修复**（`crates/editor/model/src/toolbar.rs::move_group`）：旧实现把「整段含段尾分隔符」搬走，两组之间失去分隔符 → **直接并成一个组**（默认布局把末组左移可复现：三组并成两组，面板上「组上移」看起来像「组消失」）。改为**只交换两组的 `Item` 槽位、分隔符留在原处**（可见性跟着项走）；新增模型用例 `moving_a_group_swaps_items_and_keeps_both_boundaries`（含右移可逆性、隐藏项跟随、组数不变三重断言）。
5. **用例**：`toolbar_customize.rs` 内 5 条纯函数单测（默认 3 组头 + 12 成员 + 2 分隔符 = **17 行**；隐藏 3 项 / 固定 1 项；折叠态与边缘禁用；末尾新增分隔符仍有行；整组移动后行序跟随）；`tests/panel_view.rs` 加 `toolbar_customize_ops_reshape_the_toolbar`（`cx.debug_bounds("editor-toolbar-customize")` 断言入口已渲染 → `SetVisible(ExecCurrent)` 后工具栏出现 `editor.execute-current` → `ToggleCollapsed(ExecRun)` 后 `section_of(editor.execute).folded.is_some()` 且 `entries().len() == 1` → `Reset` 后隐藏项消失、`folded.is_none()`）；`tests/host_events.rs` 加 `a_toolbar_customize_change_reports_status_changed`（真改报**一次** `StatusChanged`；隐藏 `ExecRun` 是空操作（模型 `set_visible` 对 `fixed_visible` 关闭返回 `false`），`changed == false` 且不得再报）。

**验证**（`D:\RdataStation\RDS\wt-tb2`，共享 `CARGO_TARGET_DIR`，`-j 1`）：

- `cargo check --offline -p rds-editor-ui --tests` exit 0（**0 error 0 warning**）。
- 全绿：`rds-editor-ui --lib` 5、`chrome` 19、`panel_view` **27**（26 → +1）、`panel` 20、`edit_commands` 9、`host_events` **6**（5 → +1）、`rds-editor-model --lib` **28**（27 → +1）、`editor_gateway` 60。
- `tools/editor-gates.ps1` 8/8 PASS（扫 182 个 `.rs`）。

**编译期坑（记下来省下次）**：

- `Popover::trigger` 的 bound 是 `Selectable`——`div()` 不满足，trigger 只能用 `Button` / `DropdownButton` 这类。
- `IconName` 必须取 `gpui_kit::assets::IconName`（完整 Lucide）：`gpui_kit::component::IconName` 是旧子集，**没有 `RotateCcw` / `X`**（E0599）。
- 返回 `impl IntoElement` 时在 Rust 2024 会捕获 `&mut cx` 的生命周期（E0502）→ 返回类型改 `AnyElement` + 末尾 `.into_any_element()`。
- 文件顶部 `use gpui_kit::*;` 之后，`#[test]` 会被解析成 gpui 的 `test` 属性宏并展开到递归上限——`mod tests` **不能** `use super::*`，要显式导入（`use super::{build, Row}`）。
- `panel/view.rs` 一度涨到 1221 行（门禁 ⑦ >1200 硬拦）→ 把面板渲染整段搬到 `chrome/toolbar_customize.rs`，`view.rs` 降到 932 行只留瘦委托。**教训：新增视图段先算行数预算再落笔。**

**未做 / 已知缺口**：

- **面板未目视**：只跑组件/模型/事件层用例，未启动 GUI（按用户口径，截图与目视仍需人工确认）。
- 面板没有"恢复上一次会话面板展开态"之类的状态（Popover 每次重建，打开即最新布局）；旧库是否有该态未核（本节不做推断）。

### 4.7 模板插入（2026-12-01 第十一刀）：`Template` 从缺能力到接通

1. **前一版判断有误**（§4 表已更正）：SQL 模板库**早就在 store 层存在**——`crates/store/src/persistence/sql_template_store.rs`：`SqlTemplate { id, name, content, db_type, category, description, tags, is_builtin, created_at_ms, updated_at_ms }`，`SqlTemplateStore::new(pool)` 自建表 + `seed_builtin_templates`（6 条内置，正文均含 `{table}`），`get_all() -> Result<Vec<SqlTemplate>, CoreError>`；读库通道 `global_db.rs::get_sql_template_store()`，app 侧 `engine::migration::get_global_db_manager()`。缺的只是**端口 + 命令 + 渲染**三件，不是"没有模板库"。
2. **新文件** `crates/editor/ui/src/chrome/template_picker.rs`（新增，184 行）：`TemplateRow { name, content, category }` + `new()`；`placeholder_range(content) -> Option<(usize, usize)>` 返回**字符偏移**（`content[..byte].chars().count()`）；`render(view, entity) -> AnyElement` 用**受控 `Popover`**（`.open(view.template_picker_open())` + `.on_open_change` 回写视图字段，旧库 `render_template_button` 的 `DropdownButton + PopupMenuItem` 是同一交互的另一种实现）+ `Button(IconName::FilePlus).label("模板")` 触发，每条模板一个 `Button`（`editor-template-item-{index}`，点击 → `EditorView::insert_template`）。4 条纯函数单测（ASCII 前缀 `(14, 21)`、中文前缀 `(30, 37)`、无占位返回 `None`、行字段保持宿主顺序）。
3. **占位符口径差异（本刀修掉的隐患）**：旧库 `language/completion.rs::placeholder_range` 给的是**字节**区间，而内核 `EditorState::cursor()` / `set_selected_range` 都按**字符**计。模板正文一旦有中文前缀（内置模板就有），旧口径会选错位。本刀统一取字符偏移，并在 `insert_template` 里用 `content[..byte].chars().count()` 换算后再 `set_selected_range`。
4. **命令链**：`crates/editor/model/src/command.rs` 新增 `INSERT_TEMPLATE`（`editor.insert-template`，title「插入模板」，`when: editable`，action `edit.insert-template`，`places: TOOLBAR_AND_MENU`），`COMMANDS` 23 → **24**；`crates/editor/ui/src/commands.rs` 加 `doc_action!(InsertTemplate => "edit.insert-template")`，`ALL` 22 → **23**；`crates/editor/ui/src/body/edit_commands.rs` 加 `ViewAction::InsertTemplate` 与 `Route::View`（`mutates_text() == true`）；`crates/editor/ui/src/panel/dispatch.rs::HANDLED` 23 → 24（含 `result.export`）。
5. **宿主注入**（`crates/app/src/editor_gateway.rs`）：`materialize` 建完 `EditorView` 后 `view.set_templates(template_rows(), cx)`；`fn template_rows() -> Vec<TemplateRow>` 走 `get_global_db_manager() → get_sql_template_store() → get_all()` 映射，读不到就空表（`tracing::warn`/`debug` 各一条）——**空表不是静默降级**：工具栏「模板」格同时置灰（见 6）。
6. **格态随宿主数据**（第十一刀给 `chrome/toolbar.rs::build` 加了第 6 个参数 `template_count: usize`）：`id == "editor.insert-template" && template_count == 0` → `entry.enabled = false`。命令谓词看不见宿主数据，置灰只能由工具栏模型判；这也是第一个"命令行表存在、按钮按宿主数据灰/亮"的项。
7. **插入行为**（`panel/view.rs::insert_template`）：先 `set_template_picker_open(false)` → 只读文档直接 return（第二道拦截，谓词已置灰）→ `EditorState::insert(content)`（光标处写入、忽略选区、光标落在插入末尾）→ `placeholder_range` 命中则 `set_selected_range(start..end)`（选区正好是 `{table}`，含花括号）→ `emit(StatusChanged)`。
8. **布局后果**：默认布局第 2 组 `[Explain, Translate, Template]` 里 `Template` 本就在场、因缺命令不渲染，现在渲染 → 默认工具栏 **14 → 15 格**（布局段 7 + 固定段 8），折叠态 **12 → 13**；菜单 **23 → 24** 条。
9. **用例**：`tests/chrome.rs` 7 处 `build` 补第 6 参数、段 2 断言改 `["editor.explain","editor.insert-template"]`、格数 15 / 折叠后 13 / 在场 15、只读置灰列表加该项，新增 `toolbar_disables_the_template_button_when_the_host_injected_nothing`（count 0 置灰、3 可点）；`tests/edit_commands.rs` 22 → 23；`tests/toolbar_panel.rs`（**新文件**）两条：`inserting_a_template_writes_it_and_selects_the_placeholder`（无模板置灰 → 注入后可点 → `handle("edit.insert-template")` 打开选择器（`Landing::Done`）→ `insert_template` 后正文含模板、`selection_offsets` 切片 == `"{table}"`、面板收起）、`inserting_a_template_into_a_readonly_document_is_refused`（只读文档文本不变）。

**验证**（`D:\RdataStation\RDS\wt-tb2`，共享 `CARGO_TARGET_DIR`，`-j 1`）：

- `cargo check --offline -p rds-editor-ui --tests` exit 0（**0 error 0 warning**）；`-p rds-app --tests` exit 0（仅既有 `rds-driver` 的 `unused variable: schema` 警告）。
- 全绿：`rds-editor-ui --lib` **9**（5 → +4）、`chrome` **20**（19 → +1）、`panel_view` 26（27 → -1，工具栏交互三条迁出）、`toolbar_panel` **3**（新）、`panel` 20、`edit_commands` 9、`host_events` 6、`rds-editor-model --lib` **28**、`editor_gateway` 60。
- `tools/editor-gates.ps1` **8/8 PASS**（扫 184 个 `.rs`）。

**编译期坑（本刀新增）**：

- `use gpui_kit::*;` **不含** `Popover` / `Button` / `IconName` / `Separator` / `SharedString`，要用就照 `toolbar_customize.rs` 的显式 import 头写全。
- `ToolbarGroup::child` 的 bound 是 `Sizable + IntoElement`——`AnyElement` 与 `Div` 都不满足（弹层入口不是尺寸控件）。改用 `ToolbarGroup::content(impl IntoElement)`（无 bound、可多次 push）。
- 门禁 ⑤（`\.unwrap\(\)|\.expect\(`）**扫内联 `#[cfg(test)] mod tests`**——单测里也不能用 `expect`，改 `if let Some(..)` 断言。
- 门禁 ⑦ `tests/` 同样计入 1200 行硬拦：`tests/panel_view.rs` 涨到 1291 → 把「工具栏自定义 + 插入模板」三条迁到 `tests/toolbar_panel.rs`（自备 `sql_panel` / `draw` 夹具），`panel_view.rs` 回到 1100 行。

**未做 / 已知缺口**：

- **选择器未目视**：只跑组件/模型/事件层用例，未启动 GUI（同 §4.6 口径）。
- 模板**只能在选择器里挑内置/已有条目**，没有编辑器侧的新建-编辑-删除入口（store 有 `save` / `delete` 一类能力未接 UI），也不做"模板分类筛选"。
- 插入不替换选区（与旧库一致：忽略选区、按光标落点写）。

## 5 契约缺口（跨项的共性问题）

| 缺口 | 位置 |
|---|---|
| `ExecRequest` 无下发载荷（filter / segment offset） | `crates/editor/model/src/contract/exec.rs` |
| `ExecMeta` 无错误点位（`LocateError` 依赖它） | `crates/editor/model/src/result.rs` 的 `ExecMeta` |
| kernel 会话容器未落地（分析模式 / 变量浏览器依赖它） | 台账 2026-11-28 记「必经拍板项」 |

（原「`Placement` 缺分组档」已随 `RunGroupingQuery` 落地销号，见 §2.1。）

## 6 合并后需复核的项（可能已被主分支或其他分支的功能覆盖）

合并后按下列方式逐条核，**不要**直接沿用本清单的结论：

| 待核项 | 复核方式 |
|---|---|
| 结果区其余 8 条是否已有人在别处接上 | `git grep -n "PushdownFilter\|RunGroupingQuery\|RequestInsightColumn\|LocateError\|CountRows" -- crates/result_panel crates/app crates/editor` |
| 工具栏 12 项是否已有命令 | `git grep -n "run.execute-current\|run.execute-selection\|run.execute-new-set\|run.explain\|view.history" -- crates/editor/model/src/command.rs crates/editor/ui/src crates/app/src/editor_run.rs`；另 3 项 `ExecBatch` / `Translate` / `TxAutoCommit` 已分别随刀 8 / 刀 6 / 刀 9 销号（§12.8 / §12.7 / §12.9） |
| F-1 结果样式是否已落地 | `git grep -n -E "apply_result_style\|result_style" -- crates` |
| 列类型化编辑器进度 | `git grep -n "editable" -- crates/result_panel/src` |
| 分段取数载荷是否已进契约 | `git grep -n "segment\|offset\|limit" -- crates/editor/model/src/contract/exec.rs` |
| LSP 响应解析是否已在别处落地 | `git grep -n "CompletionList\|HoverInfo\|SignatureHelp\|DefinitionTarget" -- crates/editor/services/src`（记录时 0 命中，第十二刀起 `lsp/parse.rs` 有） |

## 7 与本分支无关的既有问题（合并后不应算在 M7 头上）

1. `crates/driver/src/native/mysql_native.rs:1661` `unused variable: schema`（`cargo check` 一直报的一条 warning，本分支未引入）。
2. `crates/workbench/tests/data_source_lifecycle.rs:390` 的 `save_without_federation_does_not_register_secret` 既有失败：台账 2026-11-30 记有举证（在干净 HEAD 上单跑同样失败），涉及「保存无联邦连接是否应注册 DuckDB Secret」的产品口径，未经拍板不修。

## 8 合并前的实测状态（`7cd029bd`）

- `cargo check --offline -j 1 -p rds-app --tests` → exit 0
- `cargo test -p rds-app --lib` → 34 passed
- `cargo test -p rds-app --test editor_result_exec` → 24 passed
- `cargo test -p rds-app --test editor_result_view` → 16 passed
- `tools/editor-gates.ps1` → 8/8 PASS（扫 181 个 `.rs`）
- 工作树 `git status --porcelain` 为空

合并为 fast-forward，不引入新代码，因此合并后 `main` 的代码状态即上表所验证的状态。

原「全仓 `--workspace --tests` 尚未跑」的待办已销号：2026-12-01 在 `main` @ `6e98d9dd` 上跑 `cargo check --offline -j 1 --workspace --tests` → **exit 0**（`Finished dev profile in 5m 27s`），12 条 warning 全部落在并行线文件上（`rds-driver` lib 的 `unused variable: schema`、`rds-connection-dialog` lib test 的 `unused import`、`rds-driver` 三个测试各一条），编辑器四 crate 0 warning。

## 9 合入 main 后的复核实测（2026-12-01，`main` @ `016c163c`）

按 §6 的五条 grep 在**当前 main** 上重跑，结论如下（不沿用记录时的判断）：

| 待核项 | 实测 | 结论 |
|---|---|---|
| 结果区 8 条是否已有人在别处接上 | 命中只有「请求枚举定义 + 面板发送点 + app catch-all 注释」三类（`crates/result_panel/src/ports.rs:217/242/290/294/301/309/337/569`、`crates/app/src/editor_result_actions.rs:885-889`、`crates/result_panel/src/panel/{render,tabs,events,dialog}.rs`） | **仍未接线**；其中 `CloseFetchAllConfirm` 已在宿主落地（`editor_result_actions.rs:437`），`FetchAll` 本体仍交回 |
| 工具栏 9 条命令是否已有 | 记录时 `crates/editor/model/src/command.rs` 与 `crates/editor/ui/src` **零命中** | 复核实测为「未补」；本次已由 F-4a（2026-12-01 第五刀，见 §4.1）补上 4 条，第九刀（§4.5）再补 `Explain`，第十一刀（§4.7）再补 `Template`，剩 3 条按 §4 表各自缺能力 |
| F-1 是否已落地 | 12 个命中全是 `workbench_shell::result_style::*` 类型 | 记录时未落地；本次已由 `016c163c` 接上（见 §3） |
| 列类型化编辑器进度 | `crates/result_panel/src` 已有完整 `editable` 机制（`grid/edit.rs::can_edit_cell`、`delegate.editable`、菜单的 `add`/`copy`/`delete` 判据） | 机制在，**仅 SQL 结果集**的产品口径仍未落到"非结果集一律 false"的开关点 |
| 分段取数载荷是否已进契约 | `crates/editor/model/src/contract/exec.rs` 里 `segment` / `offset` / `limit` **零命中** | 仍未进契约；但驱动层已在另一条线推进（见 §10） |

`RequestInsightColumn` 一条据此**销号**：它是既定的产品决定（本版不提供），不是待补能力。

## 10 并行作业线（本轮避让）

2026-12-01 期间 `feat/fetch-inner-loop`（另一会话/另一条线）正在推进取数分页底座，已落：

- `aef42472` 取数页携带列名（`Page.columns`，driver 五个后端 + 两个测试）
- `7f4845c4` 引擎「只读非事务语句走取数通道（B3 接线）」

该线持续改动 `crates/driver/src/{fetch,traits,capability}.rs`、`crates/driver/src/native/*`、`crates/engine/src/services/{sql_service,fetch_exec}.rs`。因此：

- `FetchMore` / `FetchAll` / `AskFetchAll`（缺分段载荷）**不在本线接**：撞同一批文件，等该线合入 main 后从整仓视角接。
- `LocateError`（缺执行错误点位）**不在本线接**：点位要引擎侧提取并随回执带回，落点正是 `sql_service.rs` / `fetch_exec.rs`。
- 其余项（`AnalysisCustom` / 7-6 / 7-7）与该线不共享文件，可独立开刀；`CountRows`（`0bfe5491`）、`RunGroupingQuery`、工具栏 `F-4a`（§4.1）、**F-4 主体**（§4.2）与**组折叠**（§4.3）已按此路径落 main。**执行计划**（§4.5）只碰 `crates/editor/{model,ui}`、`crates/app/src/{editor_run,editor_gateway}.rs` 与 `crates/app/tests/editor_gateway.rs`，也不在该线手上。**工具栏自定义面板**（§4.6）只碰 `crates/editor/model/src/toolbar.rs`、`crates/editor/ui/src/{chrome/{mod,toolbar_customize}.rs,panel/{mod,view}.rs}` 与 `crates/editor/ui/tests/{panel_view,host_events}.rs`，同样不在该线手上。F-4a 只碰 `crates/editor/{model,services,ui}`（含 `ui/src/panel/view.rs` 的 `HostCommand` 契约加 `selection` 字段）、`crates/app/src/editor_run.rs` 与 `editor_gateway.rs` 一行调用、`crates/workbench/src/view/workspace.rs` 一处 match 分支；F-4 主体与折叠只碰 `crates/editor/ui/src/{chrome/toolbar.rs,panel/view.rs,panel/mod.rs}`、`crates/editor/model/src/command.rs` 与 `crates/editor/ui/tests/{chrome,panel,panel_view}.rs`，均不在该线手上。**模板插入**（§4.7）只碰 `crates/editor/ui/src/{chrome/{mod,toolbar,template_picker}.rs,commands.rs,body/{mod,edit_commands}.rs,panel/{view,dispatch}.rs}`、`crates/editor/model/src/command.rs`、`crates/app/src/editor_gateway.rs` 与 `crates/editor/ui/tests/{chrome,edit_commands,toolbar_panel}.rs`（`tests/panel_view.rs` 复归 main 版本，只减不增），同样不在该线手上。

处置节奏按用户口径：**开分支 → 一刀一验证一提交 → 删分支**。合入方式用 fast-forward（`git push . <sha>:refs/heads/main`）或 `--no-ff`，每次推送后核对 `main == origin/main`。

**LSP 响应解析**（§11）只碰 `crates/editor/services/src/lsp/{mod,parse}.rs`，与 `driver` / `engine` / `editor/{model,ui}` 全无交集，不在该线手上。

## 11 LSP 侧（7-3 / 7-4 前置）：响应解析层已落地（2026-12-01 第十二刀）

### 11.1 开工前的实证（原清单「前置为整套 LSP 运行时未建」需拆开看）

| 事实 | 查法 | 结论 |
|---|---|---|
| `LspService` trait 无任何生产实现 | `rg "impl LspService for" crates` | 只有测试桩 `OffService`（`crates/editor/model/tests/contract_exec_lsp.rs:261`） |
| 契约里没有 rename | 读 `crates/editor/model/src/contract/lsp.rs` | `ServerCaps` 已预留 `rename: bool`（33–39 行），但 trait 只有 status/start/stop/completion/hover/signature_help/definition |
| `rename_params` 无人调用 | `rg "rename_params" crates` | 仅 `crates/editor/services/src/lsp/client.rs:273` 定义 + `tests/lsp_caps_client.rs:221` 一处测试调用 |
| 响应 JSON → 契约类型的解析层不存在 | `rg -e CompletionList -e HoverInfo -e SignatureHelp -e DefinitionTarget -e CompletionItem crates/editor/services/src` | **0 命中**（契约类型只在 model 侧定义） |
| 内核无 inlay hint | `rg -e InlayHint -e inlay_hint vendor/gpui-base/src` | 0 命中 → 7-4 落地前必须先改 vendor 内核，不能靠上层拼出来 |

结论：「整套运行时」不是一块，至少可拆 3 层——**解析（纯函数）** / 连接（spawn + 管道 + JSON-RPC 请求关联）/ 契约（rename、inlay）。7-4 另有 vendor 前置。

### 11.2 本刀范围：解析层（`crates/editor/services/src/lsp/parse.rs`）

四个纯函数，入参一律 `serde_json::Value`，出参只有契约类型：

| 函数 | 对应请求 | 兼容的协议形状 |
|---|---|---|
| `completion(&Value) -> CompletionList` | `textDocument/completion` | `CompletionItem[]` 与 `{ isIncomplete, items }` 两种等价写法；`textEdit.newText` → `insertText` → `label` 三级取值 |
| `hover(&Value) -> Option<HoverInfo>` | `textDocument/hover` | `MarkedString` / `MarkedString[]` / `MarkupContent`（`{kind,value}`）；空文本与 `null` 统一回 `None` |
| `signature_help(&Value) -> SignatureHelp` | `textDocument/signatureHelp` | 参数标签为字符串或 `[起,止]`（UTF-16 偏移，按签名 label 切片） |
| `definition(&Value) -> Vec<DefinitionTarget>` | `textDocument/definition` | `Location` / `Location[]` / `LocationLink`（取 `targetSelectionRange`，回退 `targetRange`）/ 单个对象 / `null` |

**显式不做的转换**（写进文件头，避免被读成漏项）：

- completion 的 `textEdit.range` 不参与——契约只有 `insert_text`，按范围替换属内核职责。
- snippet 格式（`insertTextFormat == 2`）的占位符（`${1:item}`）**原样透传**，展开属内核职责。
- `labelDetails` 忽略，`label` 仍是显示名。
- `CompletionKind` 只映射 4 个协议 kind（`2 Method`/`3 Function` → `Function`，`14 Keyword`，`15 Snippet`），其余 `Other`；`Table`/`Column` 由 SQL 自研补全给，不来自 LSP。

**验证**：`cargo check -p rds-editor-services --tests` exit 0（0 error，编辑器四 crate 0 warning）；`cargo test -p rds-editor-services --lib` **8 passed**（本刀新增 8 条，覆盖上述每种协议形状各一条）；`tools/editor-gates.ps1` **8/8 PASS**（扫 185 个 `.rs`，较第十一刀 +1）。

首个用例实现缺陷（已修，留档）：UTF-16 切片初版把「起点落在字符内部」和「区间超出文本」混在一个标志位里判，且测试取的是 `[8,12]`（实际 `text` 占 `[7,11)`）——`cargo test` 直接报红，按用例定位后重写为「先找起点、再逐字符推进到端点」的线性版本。

### 11.3 仍缺（按依赖顺序）

1. **连接层**：`spawn` + stdin/stdout 管道 + `initialize`/`initialized` 握手 + 请求 id 关联 + 超时与取消。零件已在 `framing`（编解码）、`client`（构造/识别）、`launch`（拉起计划）、`LspHub`（状态机），但**没有任何一处把它们串起来**。
2. **落点判据**：门禁 ② 的 `$allowedDeps` 里 `rds-editor-runtime` 只许 `editor_model + tokio`，用不了 `framing`/`client`/`caps`，因此运行时必须在 `rds-editor-services` 内新开模块（`lsp/mod.rs` 旧注释写「在 runtime（M3）」与白名单不符，已在头注释中更正）。
3. **契约侧**：trait 缺 `rename`、缺 `didChange` 增量（现在是 `did_change_params` 整篇替换）、缺 `codeAction`；`ExecMeta` 类错误点位与本项无关。
4. **7-4 inlay hint**：需先改 `vendor/gpui-base`（内核无此原语），再谈服务端下发。
   - 2026-12-04 在 0.10.0 上复核（用户裁决：**挂起 inlay，先做分析模式执行**）：`vendor/gpui-base/src/input/editor` 下
     `rg -e InlayHint -e inlay_hint` 仍 0 命中；内核唯一的虚文本通道是**光标处 ghost 文本**
     （`lsp/completions.rs:177 CompletionProvider::inline_completion` → `base/element.rs:2048 layout_inline_completion`，
     画在光标行、光标之后、`muted_foreground` 50% 透明），任意位置常驻提示没有现成通道；
     自建 overlay 需在 `crates/editor/ui/src/body/mod.rs:1026` 的 `render`（只有 `Editor::new(&self.state)`）旁
     自己做 offset→像素、滚动与折行同步，而内核不暴露 offset→bounds（`rope_ext.rs:194` 只有反向的 `position_to_offset`）。
     要真 inlay 仍是「先 patch vendor 暴露 `display_map` 的 `InlineFragment` 插入点」这条路，单独立项。

## 12 旧栈 → 新栈能力迁移台账（工具栏）：差异从何而来

> 回答"新版工具栏和旧版差好多"这类疑问的唯一可信依据。旧栈源码仍在历史里：`git show 7044c5d6:crates/editor/src/view/host/toolbar/render_buttons.rs`（390 行，删除前最后一版）。**开工前先按这张表对照，不要凭记忆判断"新功能"还是"补迁移"。**

### 12.1 机制：不是 UI 改设计，是换 crate 时能力没一并搬

M6 的动作是**删掉单体 `crates/editor`**，按 `model / runtime / services / ui` 四层重建（`docs/architecture/editor/editor-dev-plan-2026-11.md`）。旧工具栏是一整块 `impl EditorHostPanel` 的 `render_*` 方法（依赖旧 crate 的 `view/host` 结构与 `shared` 端口），新栈无法原样搬——UI 是按契约重建的。重建时优先落「骨架 + 命令契约」，各按钮的迁移被记成 M7 遗留项，于是对外表现就是"先退步、再一项项补回来"。

### 12.2 逐项对照（旧栈 `7044c5d6` ↔ 当前 main）

| 旧栈能力（`render_buttons.rs`） | 旧栈形态 | 新栈现状 |
|---|---|---|
| `render_format_button` | 常驻按钮 → `format_document` | 有命令 + 渲染（§4.1） |
| `render_history_button` | 常驻；未接 `open_history_port` 时置灰，点了给状态栏原因 | 有命令（`view.history`） |
| `render_explain_button` | 常驻（2026-10-11 从"更多"提升）→ `explain_current` | 第九刀接线（§4.5）；**S1 收敛到 `rds_sql::explain_sql`** |
| `render_translate_button` | `dropdown_menu` → 子菜单「转译为」→ `translate::targets_for(source)`（源方言已知则排除自身）→ `transpile_document(dialect)` | **刀 6 补回**（§12.7）：工具栏「转译」→ 预览对话框（目标方言单选 → 只读预览、未转译段标红 → 「替换正文」一次撤销）。形态改为**先预览再确认**（旧栈是点选即替换），按用户裁决「方言切换 = 方言转换（预览窗确认）」 |
| `render_template_button` | 常驻；无模板时 `.disabled`；`dropdown_menu` 列模板名 → `insert_template(index)` | 第十一刀补回（§4.7，形态改为受控 `Popover` 选择器） |
| `render_tx_auto_commit_button` | 常驻开关：`.toggled(self.autocommit)` + `toggle_autocommit`（从状态栏 TX 区移到工具栏，原型 §2.2「事务开关常显」） | **缺**：`crates/result_panel/src/auto_refresh.rs:33-34` 明确"本仓没有事务状态端口可问" |
| `render_channel_control` | 通道 pill（DropdownButton：源库 / 本地加速 / 联邦），切换即 `set_channel` + 重装配执行目标 | **刀 2 补回只显示格**（`crates/editor/ui/src/chrome/toolbar_right.rs`）：`ExecChannel::label()` + tooltip「执行通道：…」。**下拉仍未接**——`crates/app/src/editor_install.rs:30-40` 注释原文「用户切通道是会话层的事，尚未接」，`assemble_exec(..., ExecChannel::Source, ...)` 写死 |
| `render_conn_slots` | 连接名 + `schema@db`（固定宽 + 截断） | **刀 2 补回一格**：`ExecTarget::label()` 原文（`连接 conn-1` / `内核 k-7` / `python`），绑了 schema 拼 ` · sales`；绑定为空时整格不摆。**没有连接显示名**（宿主未提供，不编造） |
| `render_ro_lock_button` | `Button("editor-ro-lock")` 翻「窗口级合成只读」，tooltip 两态 | **刀 2 补回**，语义收敛为 `ReadOnly` 新增第五维 `user`（不借 `view_only`）：点击落到内核只读位，状态栏「只读 · 手动切换」，宿主推快照按位合并、不清这一维 |
| 溢出滚动（`editor-toolbar-viewport` + 两端箭头） | 原生 `overflow_x_scroll` + `track_scroll`（**不用** kit `Scrollable`，后者把内层 id 换成 `(id,"content")`、测试观测不到）；`has_overflow = max_offset.x < 0`，`160px` 步长箭头按 `offset.x` 显隐 | **刀 2 补回同构实现**（`crates/editor/ui/src/panel/view.rs`）；新增：右簇固定在最右、不参与滚动 |
| `render_toolbar_customize` | 最右 `···` + `Popover`；三栏（图标功能｜可见 ▢｜移动 ↑↓）+ 组头行（折叠 `Switch`）+ 分隔符行（┃ + ✕）+ 底部（＋分隔符｜↺ 重置） | 第十刀补回（§4.6） |
| 执行簇 `ExecRun/ExecAll/ExecCurrent/ExecSelection/ExecBatch/ExecNewSet` | 6 格（后三项默认隐藏） | **6 项全有命令**（`ExecBatch` 由刀 8 补，§12.8）；每条语句各占一个结果集（`Placement::NewSet`），逐条顺序提交、失败不中断 |

### 12.3 结论

工具栏在旧栈是**完整可用**的 12 项 + 自定义面板；新栈不是"重新设计"，而是**迁移未完成**。已补回 6 项（自定义面板 §4.6、模板 §4.7、执行计划接线 §4.5 + S1 收敛、方言转译 §12.7、分批执行 §12.8、事务开关 §12.9），**§12.3 台账已清零（2026-12-02）**。`TxAutoCommit` 落成**手动事务开关**（点一次 `BEGIN`、再点 `COMMIT`；不做 `SET autocommit` 通道）：`ConnectionPort` 加 `in_transaction` / `begin_transaction` / `commit_transaction` 三个带默认实现的事务方法，`WorkbenchConnections` 走引擎 `SqlService::{begin,commit}_transaction` 并把开关位记在内存集合里，状态栏 TX 段与工具栏 `toggled` 都读 `SessionView::in_transaction`。旧栈 `render_tx_auto_commit_button` 的真定义在本地源码不可查（`.rds/tmp/old-stack/toolbar_render.rs` 只有两处调用点，`grep "fn render_tx_auto_commit_button"` 全仓 0 命中），只有状态栏 TX 段的证据（`old-stack/status_bar.rs:833/855`：「TX 未开启 / TX 已开启 3.4s」，跟随连接段、无信息不占位）——秒级计时本刀未接、段位「无信息不占位」（详见 §12.9 边界）。

刀 2 另补回**工具栏右簇与溢出滚动**（通道格 / 连接槽 / roLock / 原生横滚 + 两端箭头，见 §12.2 四行）；其中通道下拉与连接显示名两处仍缺宿主事实（`editor_install` 尚未接通道切换、连接池未给显示名），当前形态是"只显示现状、不摆空壳入口"。逐条实测数字见 `editor-progress.md` 同日行。

因此开工顺序应按「旧栈已有什么 → 新栈还差什么」排，而不是按"看起来像新功能"排；**凡旧栈已有的交互，新栈复原即可，不要重新发明**（与"DBeaver 只对齐功能与交互、视觉走自研"的口径一致）。

### 12.4 相邻项：状态栏语言段（刀 2 显示 / 刀 3 切换）

语言段不在工具栏台账里（它挂在**面板状态栏**右侧），但同属"旧栈 ↔ 新栈"对照口径，记在这里以免被读成新功能：

| 旧栈证据 | 新栈现状 |
|---|---|
| 现有导出源码（`.rds/tmp/old-stack/status_bar.rs`、`toolbar_render.rs`）里 **0 处** `language` / `Language` 字样 | 刀 2 落地「只显示」的语言段（`LangProfile::label`，注册表顺序）；刀 3 落地「可点切换」：`chrome/language_picker.rs` 每个档案一行 → `EditorView::set_language` 一次换面板快照 / 正文档案 / 状态栏，并把覆盖写进便携层 `DocMeta.language`（下次打开优先于扩展名） |

所以语言切换**不是"补迁移"**，是按用户口径（VSCode 式：语言只决定渲染、与模式互不决定）新增的能力；若日后在旧栈历史（`7044c5d6` 及更早）里查到语言入口，本条要改成"迁移"并补一行对照。

### 12.5 相邻项：工具栏模式下拉（刀 4，含 2026-12-02 修正）

模式入口挂**工具栏最左固定前置**（旧栈三颗固定前置之一：模式下拉 → 书签 → 函数手册），**不挂状态栏**：

| 旧栈证据 | 新栈现状 |
|---|---|
| 旧栈工具栏最左固定前置 = 模式下拉 / 书签 / 函数手册，不参与横向滚动；状态栏左段只拼 `shape_label`（"单文档 / 单元格"）纯文案，没有切换入口 | 刀 4：`Mode` 三档（`model/spec/mode.rs`）+ `Preset::mode()` 单向对应；`chrome/mode_picker.rs` 挂在 `editor-toolbar-prefix`（`ToolbarModel::prefix` 承载书签 / 函数手册，模式下拉由渲染层拼在首位）。`EditorView::set_mode` 一次换面板 `mode`（`spec.shape` 由它派生）与渲染外壳（分析 = 全文一个单元卡）。状态栏保持刀 3 形态：左段仍只有标题 / 脏点 / 只读 / 档位 / `shape_label`，无模式文案、无可点段 |

口径两条（已定）：模式不由 `spec.lang` 反推（`.sql` 被刀 3 切成 python 后仍应是 SQL 模式）；切模式的执行绑定变化是**宿主动作**——`editor_gateway::subscribe_mode` 解绑 / 按便携层 `DocMeta.binding`（钉住优先、其次指纹）重连，匹配不到只提示"上次是哪条"（不静默绑别的库）。

**模式持久化按 B 口径落 `DocMeta.mode`（2026-12-02 定）**：值是 `Mode::key()`（`text` / `sql` / `analysis`）；写侧在 `subscribe_mode` 里按**合并**语义写回（读 snapshot → 只改 `mode` → `save_doc`，不整份重造，`binding` / `bookmarks` 不被冲掉）；读侧 `apply_mode_override` 与语言覆盖同序（`materialize` 之前生效），显式值优先于扩展名推断，认不出的值按扩展名。结果区分叉同步改按恢复后的模式判定（`is_sql = mode == Sql`、`has_output = Analysis || 有运行候选`），否则会出现"外壳是分析、结果区按通用摆"。未列入：`save_as` 后新模式路径不继承旧路径的 `mode`（按扩展名重推），重开按新扩展名即可。

**已知不一致（记着，未修）**：模式下拉由渲染层固定拼在前置区，书签 / 函数手册由 `ToolbarModel::prefix` 承载——但这两条仍在 `ToolbarItemId::ALL` 的目录里，而自定义面板（`···`）的显隐 / 折叠开关只作用于**布局段**条目，对前置区无效。两种收口方向：把这两条从 `ALL` 目录摘掉、由面板特判"固定不可关"，或让面板同时读前置区。当前不实现，避免在刀 4b 里扩口。

### 12.6 状态栏：既定三段定义与方言位落点（2026-12-02 排查）

**结论：语言段本来就在，缺的是方言位。**

`chrome/status_bar.rs` 头注释给状态栏定了三段，逐段职责写在 `Input` 的字段注释里，并非临时拼：

| 段 | 职责 | 现有内容 |
|---|---|---|
| 左 | 文档身份与改动状态 | 标题 · 未保存 · 只读 · 档位 · `shape_label`（单文档 / 单元格） |
| 中 | 执行事实 | 执行器 · 通道 · `schema` · 语言服务 · 审计徽标 |
| 右 | 这份文档此刻以什么身份被解读 | 光标 · 选区 · **语言** · 诊断 |

- 右段语言是**活的**：`panel/view/status.rs:48` 传 `language: Some(self.profile.label)`；`SegmentAction::PickLanguage`（刀 3）把它换成语言选择器。`Input.language` 的注释写明"放右段，与左段的文档身份、中段的执行事实分开"。
- 此前口头判断"状态栏没有语言位"**是错的**（把 `query.sql` 的文件名后缀当成唯一语言显示），以本节为准。

**缺的是方言位**，三处既有口径都要求它：

| 口径 | 位置 | 原文要点 |
|---|---|---|
| 共识 §2.2 | `.rds/tmp/编辑器链路共识整理.md:57` | 转译后视图方言跟随目标：**状态栏标示**、高亮、提示跟着变 |
| 共识 §7 | 同上 `:156` | `HighlightPlan::Sql{dialect}` 由语言级下放到文档级 + **状态栏标示**（现在写在 `SQL_PROFILE`，多文档共享会串） |
| 共识 §7 | 同上 `:188` | 方言双轨：文档方言管高亮 / 转译源，连接方言管诊断，**不一致时状态栏给对照** |

落点（刀 5b-3 已落 1 / 2 / 3 / 4）：

1. ✅ **已落**：方言位进**左段**，紧接 `shape_label` 之后——`status_bar::Input.dialect` + `SegmentAction::PickDialect`，`panel/view/status.rs` 装配、`status_slot` 换 `dialect_picker::render`；
2. ✅ **已落**：数据源是 `DocMeta.dialect`（便携层，值取 `SqlDialect::name()`）。打开时 `Entry::open_dialect` 按「便携层 → 绑定连接方言 → 标准 SQL」定初值（`with_dialect` 注入、不 emit 事件）；用户换方言走 `set_dialect` → `DialectChanged` → `subscribe_dialect` 写回原路径。语言切到非 `sql` 只 `clear_dialect`（收起显示，不删便携层）；（2026-12-04 补：方言现在同时决定**词法档**，见 §12.19）
3. ✅ **已落**（2026-12-02）：文档方言与连接方言不一致时的对照段（`Tone::Warning`，对齐共识 `:188`）。连接方言这一面单独进会话快照——`SessionView` 加 `connection_dialect: Option<String>`（展示名；`with_connection_dialect` 空串按"没有"归一）+ 读口；app 侧 `session_view(bind, connection_dialect)` 由 `dialect_of` 的 slug 经 `SqlDialect::from_name(..).label()` 折成展示名，`materialize` 与 `subscribe_mode` 的重连回写两处都带上；`status_bar::Input.connection_dialect` 只在**文档方言与连接方言都存在且不同**时产一段 `连接 {…}`（`Tone::Warning`），一致 / 任一侧缺失都不占位（一致是常态，常态不抢位置）。本段只报事实、不提议改：执行仍按连接方言；
4. ✅ **已落**：`chrome/dialect_picker.rs`（形态对齐 `language_picker.rs`）：18 官方可点 + 12 社区置灰（宿主把 `SqlDialect::ALL` / `community()` 折成 `DialectChoice{slug,label,selectable}` 注入，UI 侧因门禁 ② 不认识 `rds-sql`）。

口径补充：方言**只改解析口径**（着色 / 诊断 / 转译源），不改执行——真正跑库仍按连接自己的方言（与 `run.explain` 取方言同一个 `dialect_of` 口）。

**遗留（5b-2 真见了但有意未动）**：`crates/engine/src/services/sql_parser_service.rs` 有第二份 `SqlDialect`（10 项，`Generic` 代 `Ansi`，带 `specta::Type`）+ `to_engine_dialect`；其 `transpile_sql` 全仓零调用、该枚举无外部引用（`rg` 只命中定义本身）。判定为旧架构残留，未并入 `rds_sql::SqlDialect`——并入等于把"方言身份"变成两份都能被调用的公开面。原计划刀 6（Translate 复原）时一并处理；**刀 6 实际未动**：删枚举会改 `engine` crate 的公开面（`specta::Type` 供导出），属独立清理项，需单独一刀并重跑 `engine` / `app` 全量，故顺延记在这里（`transpile_sql` 仍是零调用，不构成新隐患）。

**已处理（2026-12-02，刀 6d）**：复查发现"该枚举无外部引用"这句不准——同文件的 `FormatRequest` / `TranspileRequest` / `ValidateRequest` 三个 DTO 的字段在用这个枚举，只是它们自己也零消费（`rg` 全仓只命中本文件，`engine/src/lib.rs` 未 re-export 该模块，`specta` 绑定列表里也不含这些 DTO）。因此本刀**整模块删除**而不是只删枚举：`crates/engine/src/services/sql_parser_service.rs`（179 行：`SqlDialect` + `to_engine_dialect` + 5 个 pub 函数 + 7 个 DTO）连同 `services/mod.rs` 的声明与文档条目一起删；`crates/engine/README.md` 模块表、`crates/sql/src/transpiler.rs` 头注释（原写"`sql_parser_service::transpile_sql` 在用"）同步改为事实。保留 `SqlEngine::{validate, format, transpile, split_statements}` 不动——它们是 `engine::sql` 的公开面，`SqlEngine::split_statements` 仍是语句切分唯一入口。

### 12.7 sqlglot C 组四项已释放（刀 5a，2026-12-02）

`crates/sql/src/analysis.rs` 的六项出口（`scope_report` / `column_types` / `lineage_of_column` / `diff_summaries` / `pushdown_sql` / `plan_summary`）现在**全部零生产调用**，但成因不是"从没接过线"，分两类（`99a5c4e4` 出生 → `9afa711a` M6-3 整删旧 crate）：

| 项 | 出生时（2026-11-08） | 现在 | 断点 |
|---|---|---|---|
| `scope_report` | 有：旧栈 `lsp/sql_hover.rs:74` 给 hover 补"来源：a、b"一行 | **已消费**（A 组 P1，2026-12-02） | ✅ 已补：`services/src/sql/hint.rs::hover_scope_markdown` → `app/src/sql_supply.rs` 的 `HoverProvider`，`materialize` 时装到内核 |
| `pushdown_sql` | 有：旧栈 `language_service/face_actions.rs:58` 产「把 WHERE 下推进子查询」动作 | **已消费**（A 组 P1，2026-12-02） | ✅ 已补：`hint::pushdown_plan` → `SqlSupply` 的 `CodeActionProvider`，点选走 `EditorState::replace_all`（一次撤销回退整篇） |
| `column_types` | 无（grep 命中的全是 driver / result 的**同名结构体字段**，不是本函数） | 0 | 等结果集列头类型化（M7-7-6） |
| `lineage_of_column` | 无 | **已消费**（刀 7，2026-12-02） | ✅ 已补：`services/src/sql/lineage.rs::lineage_panel` → 工具栏「血缘」→ `app/src/sql_panel.rs` 弹层，静态追到输出列/来源，mermaid 源码同层可选 |
| `diff_summaries` | 无 | 0 | 等差异视图（未排期） |
| `plan_summary` | 无 | 0 | 等执行计划面板（`Explain` 现只回文本） |

机制上有三处要记住：① `99a5c4e4` 一次铺 8 项出口、message 只承诺"编辑器侧接线三处"（`semantic_diagnostics` / `predicate_pushdown` / `hover_scope`），另 4 项是**预备 API**，出生即无消费；② M6-3 判定"已无运行时消费者"指的是**旧链整体**（app / workbench 依赖已退），不等于这些功能已在新栈重建——两个消费点随 198 个文件一起消失，且没有交接清单；③ M6-3 把 `consumer:` 字符串登记为"已知残留（注释内历史路径……未改）"，把"丢失"记成了"来源说明"，审计时容易误读（本轮曾据它判断，方向对但漏了"曾经真接过"）。

用户侧后果：3 个设置开关里 `semantic_diagnostics` 新栈接了（`editor_gateway.rs:725` 传 `diagnostics.rs`），`predicate_pushdown` / `hover_scope` 只有 `app/src/main.rs` 灌值、**没有读点**——开关可拨但无效果。（**2026-12-02 起已有读点**：两个开关在 `services/src/sql/hint.rs` 的两个生产函数里读，经 `app/src/sql_supply.rs` 挂成内核 `HoverProvider` / `CodeActionProvider`；`main.rs` 那两处灌值不变。）

`translate_time_format` / `unsupported_for_target` 仍真接线（`editor/services/src/sql/format.rs`）。本次补齐上游仍空着的四项：

| 能力 | 出口 | 口径 |
|---|---|---|
| 类型串解析 | `normalize_type_name` | 上游 `parse_data_type_with_udt` 替掉手写 18 条 match；补回长度 / 精度，UDT 保留名字（不再错标 TEXT） |
| 目录按需查询 | `TableCatalog` + `column_types_with` / `lineage_diagram_with` | 只按 `table_paths` 抽出的实际表名要列；上游 `annotate_types` / `lineage` 只收 `&MappingSchema`，`Schema` trait 只做注册、做不到按需拉取，故回调放在本层 |
| 血缘图输出 | `lineage_diagram` / `LineageDiagram` | mermaid + dot + 源表 + 源列；`lineage_of_column` 去掉空目录短路（纯表达式列不靠目录也能出结构） |
| 整条优化管线 | `optimize_sql` | 常量折叠 + 布尔化简 + 子查询展开 + 谓词下推四段 |

**§12.7-1 A 组 P1 已落（2026-12-02，分支 `feat/m7-a-p1-sql-supply`）**：补齐上面两张断点表的**第一张**（hover 来源 + 谓词下推动作），只补供给层、不重算语义。落点：`crates/editor/services/src/sql/hint.rs`（`hover_scope_markdown` / `PushdownPlan` / `pushdown_plan`，纯数据，读 `AnalysisPrefs`）、`crates/app/src/sql_supply.rs`（`SqlSupply` 实现 `HoverProvider` + `CodeActionProvider`，`install_sql_supply` 幂等，悬停 `range: None` 交内核 `word_range`、动作点选走 `EditorState::replace_all` 保留一次撤销）；`crates/editor/ui` 只加 `EditorView::editor_state(cx)` 一句句柄转发（门禁 ② 不许 ui 引 `lsp_types`）。接线：`materialize` 装机、`subscribe_dialect` 换方言重建、`subscribe_language` 切走 `sql` 卸掉。验证：services 242 / ui 26 目标 244 / app 21 目标 315 全绿、三 crate check 0 warning、门禁 8/8（203 .rs）。**未做**：列级定位（只到「标识符 ← 来源表」一行，与旧栈同精度）、资源预览 A、血缘面板。

**§12.7-2 刀 7 已落（2026-12-02，「血缘 + SQL 资源预览」两个按钮全链路接线）**：口径按用户裁决的 A——**静态资源清单**（语句引用的表 / 视图 / CTE / 列），不碰表数据行、不需要连接；血缘同理（只按语句与可选目录追，静态）。

- 分层落点（门禁 ② 逼出来的）：ui 只许 `editor_model + gpui-kit`，故 **DTO 在 `editor_model`、解析在 `editor_services`、渲染体在 `ui`、对话框在 `app`**。
- `crates/sql/src/tables.rs` 新增 `cte_names(sql, dialect)`（与 `table_paths` 共用同一套扫树，不复制第二份）：给 CTE 加 `on_cte` 回调，`table_paths` 传空闭包。
- `editor/model/src/sql_panel.rs`：`SqlPanelKind{Resources, Lineage}`（`title` / `id`）、`PanelRow{label,value}`、`SqlPanelState{kind,summary,rows,detail,problem}` + builder。
- `editor/model/src/toolbar.rs` / `command.rs`：`ToolbarItemId` 加 `Lineage` / `Resources`（目录 12 → 14、默认布局第 2 组 3 → 5 项），两条 `CommandSpec`（`editor.lineage` / `editor.resources`，`ActionRef` 分别 `sql.lineage` / `sql.resources`，`when: sql_doc`），`COMMANDS` 24 → 26。
- `editor/services/src/sql/resources.rs`：`resource_panel`（`table_paths` 保序去重 + `cte_names` + `scope_report` 列/派生，派生名已在 CTE 名单里则跳过，避免同一实体两行）；summary `"{表} 张表/视图 · {CTE} 个 CTE · {列} 个列引用"`；解析失败把解析器原话放进 `problem`，全空给「没有引用任何表 / CTE / 列」。
- `editor/services/src/sql/lineage.rs`：`lineage_panel(sql, offset, dialect)` + `identifier_at`（**字符**偏移扫标识符，光标停词尾/空格取前词，`o.amount` 上停在 `o` 会跳过点号取后段）；先直接 `lineage_of_column(..., &[])`，成功则按 `LineageStep` 出行（`depth==0` → 「输出列」，否则「第 N 跳」，有 `source` 则 `name（source）`），并附 `lineage_diagram` 的 mermaid 源码；**仅在 Err 分支**才用 `scope_report` 区分「点错列」与「追不到来源（需目录）」。
- `editor/ui`：`chrome/sql_panel.rs::body(state, cx)`（`DescriptionList` 逐行 + `Separator` + 等宽 `detail` 块，零裸色），`commands.rs` 两条 `doc_action!`（`ALL` 23 → 25），`body/edit_commands.rs::route` 两条 `Route::Host`，`panel/dispatch.rs::HANDLED` +2，`chrome/toolbar.rs` 的 `command_of` / `group_of` 各 +2（归 `Group::Run`）。
- `app`：新增 `sql_panel.rs`（`open_resources` / `open_lineage` / `resolve_dialect` / `show`），`run_command` 在 `RunCommand::parse` **之前**拦 `sql.resources | sql.lineage` 并 `return Ran::Delegated`；`resolve_dialect` 与 `Entry::open_dialect` 同口径（slug → `SqlDialect::from_name` → 缺省 Ansi，方言缺失不拒绝打开）。
- **不走「回填 View」**：`Route::Host` 的 sink 在 `EditorView::handle` 的实体 `update` 内被调，回写会 `BorrowMutError`；`cx.defer_in` 首参仍是 `&mut T`（`vendor/gpui-component/src/select.rs:176` 实证）。故 dialog 在 sink 里直接开（不借实体；`bookmarks.rs` 同窗范式）。
- 连带修：`ToolbarLayout::move_group` 在**两组项数不等**时按槽位逐格对调，短组会被邻居多出的项挤满（末组左移后中间组只剩 3 槽、另 2 项原地留下 → 组头变了但成员是拼盘）。改为「整段重填 + 分隔符按新前段长度落位」（向左 = 本组·分隔符·邻组）。
- **未做**：真图渲染（gpui-kit 无 mermaid 渲染器，现给源码文本）；静态无法区分表与视图，行标签统一「表」、summary 写「表/视图」；无连接时只能追纯表达式列，穿透源表列给「需要该连接的表目录」降级文案；点选后自动收层同刀 2/3/4 遗留（需人工目视）。

#### §12.7-3 刀 6 已落：Translate 复原（方言转译，2026-12-02）

**形态按用户裁决改为「先预览再确认」**：旧栈 `render_translate_button` 是 `dropdown_menu` 点选方言即整篇替换（无预览、无撤销语义），新栈改为工具栏「转译」→ 对话框（目标方言单选 → 只读预览、未转译段标红 →「替换正文」一次撤销）。

分层落点（每层只做一件事）：

- `sql`：`rewrite::RewriteSegment{start,end,rewritten}` + `ScriptRewrite.segments`——`rewrite_statements_with_gap_nl` 逐条记输出文本的**字节区间**；`transpiler::TranspileReport.segments` 透传。`kept_verbatim` 只是计数，标红必须能定位到具体那一段，故必须带区间。`lib.rs` 补导出 `RewriteSegment` / `transpile_with_report`（后者原先未导出）。
- `editor/model`：`translate_panel::TranslatePanelState{source,target,blocks,transpiled,kept_verbatim,problem}`；`TranslateBlock{text,converted}` 是渲染单元（`converted=false` 即未转译）。`command.rs` 新增谓词 `sql_doc_editable`（`lang=="sql" && !ui.read_only`）与命令 `TRANSLATE`（`editor.translate` /「转译」/ `sql.translate` / `TOOLBAR_AND_MENU`），`COMMANDS` 26 → 27（文件因此到 500 行，补 `// 不拆理由:`）。
- `editor/services`：`sql::translate::{target_dialects, translate_panel}`。`target_dialects` = `SqlDialect::ALL` 去掉源方言（17 项）；`translate_panel` 只用 `TranspileReport.segments` 切块——被转译段 `converted=true`、语句间夹的注释/空行补成 `converted=true` 的普通段（**不是**标红，因为它们本来就无需翻译）。三种 `problem` 都**不给**「替换正文」：空文档、源=目标、一条都没翻成（`report.transpiled == 0`，文案带 `kept_verbatim` 计数）。
- `editor/ui`：`chrome::translate_panel::preview` 纯渲染（统计行 `"{源} → {目标}：{n} 条已转译，{m} 条原样保留"`（`source` / `target` 存 `SqlDialect::label()`，如「MySQL → Postgres」）+ problem 用 `colors.danger` + 逐段等宽文本，未转译段 `danger`、其余 `muted_foreground`），零裸色；`commands::TranslateSql`（`ALL` 25 → 26）、`edit_commands::route` Host 组、`panel::dispatch::HANDLED`、`chrome::toolbar` 的 `command_of`（此前 `ToolbarItemId::Translate` 返回 `None` 被跳过）与 `group_of`（归 `Group::Run`）。`body::replace_text` + `panel/view::replace_text_keeping_undo`：走内核 `replace_all`（**保留撤销历史**，与 `set_value` 清栈相对），只读返回 `false`，成功 emit `StatusChanged`。
- `app`：`sql_translate::{open_translate, TranslateDialog}`。目标方言缺省 `target_dialects(source).first()`；`RadioGroup::vertical` 列 17 项，`From<SharedString> for Radio` 让 id=label 天然唯一（避免 A11y 重复 id）；切换只重算预览不关窗；预览容器的 `debug_selector("sql-translate-body")` **挂在外层 div**（`overflow_y_scrollbar` 渲染时会把内层 id 改写成 `(caller,"content")`，挂内层测试取不到）。确认时先 `window.close_dialog` 再 `editor.update(|view,cx| view.replace_text_keeping_undo(text, window, cx))`——与刀 7 同理不在 `EditorView::handle` 内回写。`editor_gateway::run_command` 在 `sql.resources | sql.lineage` 块**之前**拦 `sql.translate`，源方言 = `open_dialect` 的 slug → `SqlDialect::from_name`，缺省 `Ansi`，返回 `Ran::Delegated`。

**语义边界（有意不做）**：只替换正文，**不动 `DocMeta.dialect`**、**不改执行口径**——执行仍按连接方言；转译结果是用户手里的一份新文本，不替用户决定"这个文档现在算哪种方言"。「部分失败也能替换」是刻意的：`problem` 只拦"整篇没得换"的三种情形，逐段标红把取舍交给用户。状态栏方言切换**未**接到预览窗（`open_dialect` / `subscribe_dialect` 仍是直接 `set_dialect`），"方言切换 = 方言转换"目前只有工具栏一条入口，待单独一刀。

验证（实测）：`cargo check --all-targets`（`rds-editor-ui` / `rds-app`）exit 0、0 warning；`cargo test -j 1`——`rds-sql` 270、`rds-editor-model` 37、`rds-editor-services` 26、`rds-editor-ui` 27 个 test result 全 ok（合计 248，含新增 `panel_view` 2 条整篇替换/只读拒绝）、`rds-app` 21 个 test result 全 ok（合计 317，含新增 `translate_opens_a_preview_and_never_reaches_the_exec_channel`）；门禁 8/8 PASS（210 个 `.rs`）。

#### §12.7-4 刀 6b 已落：状态栏方言切换接到预览窗（2026-12-02）

§12.7-3 收尾写下的「状态栏方言切换未接到预览窗」即本节补的缺口。用户裁决是「方言切换 = 方言转换（预览窗确认）」，刀 6 只落了工具栏一条入口，`chrome/dialect_picker.rs` 点选仍直接 `set_dialect`——正文不变、方言直接换，预览窗被绕过。

- **为什么不能在 ui 层直接开窗**：`vendor/gpui-base` 内无 `App::active_window` / `windows()`（grep 0 命中），`cx.subscribe` 回调拿不到 window → 只能走既有的 `HostCommand` sink 交到 app 层开窗。
- `panel/view/mod.rs`：新增 `pub enum HostCommandArgs { TranslateTo { from: Option<String>, to: String } }`；`HostCommand` 加 `pub args: Option<HostCommandArgs>`（`handle` 的 `Route::Host`、`fire`、测试夹具三处构造点全部补 `args: None`）。新增 `pub fn request_dialect(&mut self, dialect, window, cx) -> bool`——非空文档时**只构造请求**（tag `sql.translate.to`，带 `from` / `to` / 正文 / offsets / selection）交 sink，**不先换方言**。新增 `pub fn apply_translation(&mut self, text, commit: Option<DialectChoice>, window, cx) -> bool`——先 `replace_text_keeping_undo`，**成功才** `set_dialect`，「要么一起成、要么都不做」。
- `chrome/dialect_picker.rs`：`set_dialect` → `request_dialect`，注释同步。
- `app/src/sql_translate.rs`：`open_translate(..., commit: Option<DialectChoice>)`，`TranslateDialog.commit` 字段；确认走 `view.apply_translation(text, commit, window, view_cx)`；按钮文案在 `commit.is_some()` 时为「替换并切换方言」，否则「替换正文」。
- `app/src/editor_gateway.rs`：`run_command` 在 `sql.translate` 分支**之前**新增 `sql.translate.to`——`views.borrow().get(id).cloned()` 取视图否则 `Ran::NoDocument`；解 `HostCommandArgs::TranslateTo{from,to}` 否则 `Refused`；source = `from` → `open_dialect` 兜底 → `Ansi`；target = `SqlDialect::from_name(&to)` 否则 `Refused`；`commit` = `dialect_choices()` 里 `slug == to` 的项（社区 12 项不在 choices，不可能被提交）；开窗后 `Ran::Delegated`。

**语义（保守）**：只对**非空文档**弹预览；空文档 / 重复点同一项 / 无 sink 时仍直接 `set_dialect`（没有正文可转，弹窗无意义）。取消 = 方言与正文都不变。

**两条入口有意不同**：工具栏「转译」= 换正文不换方言（`commit=None`，文档身份不动）；状态栏方言切换 = 正文与方言一起换（`commit=Some`，用户显式声明这篇按新方言解析）。是否统一未拍板。

验证：`rds-editor-ui` **27 目标 / 252 passed**（`panel_dialect` 3 → **7**：请求转译不先换方言 / 空文档直接换 / `apply_translation` 文本与方言同换 / 只读拒绝且方言不动）、`rds-app` **21 目标 / 318 passed**（`editor_gateway` **69**，新增 `picking_a_dialect_in_the_status_bar_opens_the_translate_preview`）；门禁 8/8 PASS（210 个 `.rs`）。`app` 全量首跑 `rustc` OOM（`memory allocation of 2097152 bytes failed`，编译期内存不足、非代码问题，空闲 5.1G/16G），重试通过。`view/mod.rs` 已到 **1197** 行；随后已拆出 `panel/view/dialect.rs`（方言这一轴 8 个方法，纯移动），`view/mod.rs` 归 **1076** 行、门禁 8/8（**211** 个 `.rs`）。

### 12.8 分批执行（刀 8：`ExecBatch`，2026-12-02）

**缺口（原 §4 表）**：`crates/editor/services/src/sql/scope.rs` 只有 `target_at` / `statement_at` / `all`，没有批拆分出口；`EditorAdapter::run_with` 一次只吃一段文本；工具栏 `ExecBatch` 格在 `command_of` 里返回 `None`，装配时被跳过。

**口径**：按 `editor-prototype-design.md:734` 的 **P4 批量执行 = 逐条独立（与 DBeaver 一致，失败不中断）**，不做"整篇 `;` 交给引擎一次跑"，而是**切语句 → 逐条提交 → 每条各占一个结果集**。

分层落点（每层只做一件事）：

- `editor/services/src/sql/scope.rs`：`RunScope` 加 `Batch`（`label()` = 「批量」）；新增 `statements(text) -> Vec<RunTarget>`——`split_statements` 逐条按 `span.start..span.end` 切片并 `trim`，**空文档 / 纯注释返回空 vec**（调用方据此拒绝，不拿空串或注释去 prepare）。切分器既有行为：**前导注释并进其后那条语句的 span**（与刀 6 `RewriteSegment` 同源），注释是合法 SQL 前缀，既不拆成另一条空语句、也不丢弃。
- `editor/model/src/command.rs`：新增 `EXECUTE_BATCH`（`editor.execute-batch` /「分批执行」/ `run.execute-batch` / `TOOLBAR_AND_MENU`，`when: runnable`），`COMMANDS` 27 → 28；「其余三项没有补」的注释改写为「现只剩 `TxAutoCommit`」。
- `editor/ui`：`commands::doc_action!(ExecuteBatch)`（`ALL` 26 → 27）、`panel::dispatch::HANDLED` 26 → 27、`body::edit_commands::route` Host 组、`chrome::toolbar` 的 `command_of`（`ToolbarItemId::ExecBatch` → `CommandId::new("editor.execute-batch")`，此前返回 `None`）与 `group_of`（归 `Group::Run`）；菜单按 `Place::Menu` 自动多收一条，`tests/chrome.rs` 的菜单计数 27 → 28、`tests/edit_commands.rs` 的 `ALL` 计数 26 → 27 同步。
- `app/src/editor_run.rs`：`RunCommand` 加 `ExecuteBatch`（`parse` 认 `run.execute-batch`，`placement` = `NewSet`，`tag` 同表）；`target_for` 对它返回 `None`——批执行不由"取一段"决定，多条目标由网关自己拆。
- `app/src/editor_gateway.rs`：`Entry` 加 `batch: RefCell<HashMap<DocumentId, VecDeque<RunTarget>>>`（注释写明"不并发提交同会话、逐条顺序、失败不中断，P4 口径"）；`run_command` 在 `views.contains_key` 之后、`target_for` 之前分叉——`scope::statements` 为空 → `Ran::Refused`，否则 `start_batch` 入队后立即发第一条 → `Ran::Submitted{scope: RunScope::Batch}`。`Entry::start_batch` 写队列后调 `advance_batch`；`Entry::advance_batch` `pop_front` 取下一条 → `adapter.borrow_mut().run_with(id, &target.code, Placement::NewSet)`；**提交失败清空队列并返回 Err**（不留下会无限重试的残队）。
- `app/src/editor_exec_pump.rs`：`ExecPump` 加 `advance_sink: Option<Rc<dyn Fn(&DocumentId)>>` + `set_advance_sink`；`pump()` 的 `Finished` 分支在「落库 → 分组回执」之后调它——**成功与失败都推进**（P4 的"失败不中断"就落在这里）。
- `app/src/editor_install.rs`：`set_audit_sink` 之后补 `set_advance_sink`（`Rc::downgrade(&gateway)` → `gateway.advance_batch_queue(document)`，与其余 sink 同一个弱句柄范式，不造 Rc 环）。
- `AppEditorGateway::advance_batch_queue(&self, id)`：泵驱动续跑的**唯一**入口，转调 `Entry::advance_batch`，失败只 `tracing::warn`（一条失败不该让整个泵崩）。

验证（实测，`wt-tb2`，共享 `CARGO_TARGET_DIR`，`-j 1`）：`sql_scope` **16**（+2：`a_batch_is_every_statement_split_and_trimmed` / `an_empty_batch_is_an_empty_vec_not_a_blank_statement`）；`rds-editor-model` 全量绿；`rds-editor-ui` **27 目标 / 255 passed**；`rds-app` **21 目标 / 322 passed**（+3：`batch_execution_submits_every_statement_one_at_a_time`、`a_batch_without_runnable_statements_is_refused`、`every_receipt_asks_the_advance_sink_whether_another_statement_is_queued`）；四 crate `cargo check --all-targets` exit 0、0 warning；门禁 8/8 PASS（**211** 个 `.rs`）。

踩坑：① `split_statements` 返回 `SqlStatement`（带 `.start` / `.end` 字段），不能 `&text[span]`（E0277）→ `&text[span.start..span.end]`；② 首跑 `sql_scope` 一红——期望"注释与空白不进任何一条"与切分器实际（前导注释并进其后语句）冲突，改断言与文档注释接受该行为（与刀 6 `segments` 首跑同一个坑）；③ `TestAppContext::update` 在**未**经 `add_window_view` 重新绑定的测试里只收 1 参闭包（`|cx|`），照抄既有 `|_window, cx|` 是 E0593——`editor_exec_pump` 的新用例因此改了闭包形状。

边界 / 未做：① 结果区会按语句条数堆 N 个结果标签（`Placement::NewSet` 的语义就是「新开一份并切到它」），没有「批完成 3/3」之类的汇总，是否需要状态栏汇总**未讨论**；② "失败不中断"的直接后果是连接已断时会连续产 N 条失败回执，未加"连续失败即停"的保护（P4 口径原样落地）；③ 未目视真窗口里逐条结果标签的切换观感。

### 12.9 事务开关（刀 9：`TxAutoCommit`，2026-12-02）

**缺口（原 §4 表最后一行）**：工具栏 12 项目录里只剩 `TxAutoCommit` 没有命令。编辑器侧拿不到「这条连接现在在不在事务里」——`SqlGateway` 全是无状态方法，`ConnectionPort` 只有连接清单 / 建连 / 方言 / 身份，状态栏也没有 TX 段。引擎侧底座其实齐全：`WorkbenchSqlGateway` 已有 `TxStep::{Begin,Commit,Rollback}`（落到 `SqlService::{begin,commit,rollback}_transaction`），`connection_manager` 有 `has_transaction`。

**口径（对手动事务开关）**：同一颗按钮两态——不在事务里点 = `BEGIN`，已在事务里点 = `COMMIT`；**不做**「自动提交开关」形态（那要按连接跟踪 `SET autocommit` 会话变量，引擎没有这条通道，成本最高）。按钮不自存状态，两态都取宿主回读的事实；执行失败不留「假事务」。

分层落点（每层只做一件事）：

- `editor/model/src/contract/svc.rs`：`ConnectionPort` 加三个**带默认实现**的方法——`in_transaction(&self, id) -> bool`（默认 `false`；注释钉住「渲染路径可读、实现必须是内存快照、不得 `block_on`」）、`begin_transaction` / `commit_transaction`（默认 `Err("这个连接端口不支持事务")`，事件路径）。**不加第八个 `Ports` 槽**（`editor_wiring` 的 `TABLE: [Row; 7]` 被门禁 ① 钉死）。
- `app/src/editor_ports/connections.rs`：`WorkbenchConnections` 加 `tx_rt: OnceLock<Runtime>`（惰性、单线程、线程名 `rds-editor-tx-rt`，与 `WorkbenchSqlGateway` 的 2 worker 执行 rt 分开）+ `tx_open: RefCell<HashSet<String>>`（内存快照）。`tx(id, begin)` 与网关同一手法：`spawn` + `std::mpsc::recv`，**不 `block_on`**；`begin` / `commit` **幂等**（已在事务里再点 `BEGIN`、不在事务里点 `COMMIT` 都直接成功）；只有引擎回报成功才写 / 删集合位。
- `editor/model/src/command.rs`：新增 `TX_AUTO_COMMIT`（`editor.tx-auto-commit` /「事务」/ `sql.tx` / `TOOLBAR_AND_MENU` / `when: runnable`），`COMMANDS` 28 → **29**；`UiState` 加 `in_transaction: bool`（工具栏开关态与状态栏 TX 段的唯一输入）。
- `editor/model/src/toolbar.rs`：`ToolbarItemId::TxAutoCommit` 显示名「自动提交」→**「事务」**（落的是手动事务，沿用旧名会误导）。
- `editor/ui`：`commands::doc_action!(TxAutoCommit => "sql.tx")`（`ALL` 27 → **28**）、`panel::dispatch` 的 `HANDLED` 27 → **28**（`ui_state` 带 `in_transaction: panel.session().in_transaction()`）、`body::edit_commands::route` 的 Host 组、`chrome::toolbar` 的 `command_of`（`TxAutoCommit` → `editor.tx-auto-commit`，此前 `return None`）/ `toggled`（读 `ui.in_transaction`）/ `group_of`（归 `Group::Run`，文件头「14 项里 2 项不摆」改为「12 项目录全部接上」）；`panel/mod.rs` 的 `SessionView` 加 `in_transaction` + `with_in_transaction` / `in_transaction()`；`panel/view/mod.rs` 加 `EditorView::set_in_transaction`（同值返回 `false`，否则换会话快照 + `StatusChanged` + `notify`）；`chrome/status_bar.rs` 的 `Input` 加 `in_transaction`，`build` 在连接段之后**仅 `true` 时**产 `TX 已开启`（`Tone::Warning`）。
- `app/src/editor_gateway.rs`：`run_command` 在 `sql.lineage` / `sql.resources` 之后、`RunCommand::parse` 之前拦 `sql.tx`——连接 id 走 `EditorAdapter::binding` + `bound_connection`（**不读视图实体**，见踩坑）；`in_transaction` 为真就 `commit`、否则 `begin`；成功才 `window.defer` 回写 `set_in_transaction`（命令分发退栈后再改会话快照）；未绑连接直接 `Ran::Refused`。`session_view(bind, connection_dialect, in_transaction)` 变三参，`bind_session` 弱句柄回调与 `materialize`（仅 `is_sql`）都在建视图时按绑定连接取一次开关位。
- `crates/result_panel/src/auto_refresh.rs`：注释同步——事务状态端口已开出，但结果面板这条链没有「当前连接」入参（`ResultPanel` 不持 `ConnectionPort`），故仍固定取 autocommit 口径，登记为有意差异；接线要把绑定连接随会话快照传进结果面板，属独立一刀。

验证（实测，`wt-tb2`，共享 `CARGO_TARGET_DIR`，`-j 1`）：`rds-editor-ui` **27 目标 / 257 passed**（`chrome` 23 → **25**：`tx_switch_reflects_the_session_and_carries_its_tag`（默认可见 + `!toggled` + `action == "sql.tx"` + 置真后 `toggled` + `exec = None` 置灰）、`status_bar_shows_the_tx_segment_only_inside_a_transaction`）；`rds-app` **21 目标 / 323 passed**（`editor_gateway` 72 → **73**：`the_tx_switch_begins_then_commits_on_the_bound_connection`——第一次点记 `begin`、会话开关位为真且 `exec.submitted` 为空，第二次点记 `begin,commit`、开关位回落）；`rds-editor-model` 全量绿、`rds-editor-services` **257 passed**；四 crate `cargo check --all-targets` exit 0、0 warning；门禁 8/8 PASS（**211** 个 `.rs`，与刀 8 同数——本刀只改既有文件、未新增）。合并 main（`c6fdb5cb`）后重跑同样三组全绿（门禁 exit 0 / ui 75 目标 775 passed / app 21 目标 323 passed）；其间 app 全量首轮撞两件环境事：`LNK1140`（程序数据库体积上限，PDB 写不全）与 D 盘满 `os error 112`——清掉 `target\debug\incremental`（16.8 GB，编译产物按约定直接删除）后重跑通过，与代码无关。

踩坑：① 首跑 `editor_gateway` 一红——`sql.tx` 分支里 `view.read(cx)` 撞 `cannot read rds_editor_ui::panel::view::EditorView while it is already being updated`：这条命令由 `EditorView::fire`（`&self` 借用期内）同步转进网关，与刀 6 / 刀 7 同一个坑。改成连接 id 走 `EditorAdapter::binding`（不碰实体）、视图回写放 `window.defer`，测试两处 `press` 后补 `cx.run_until_parked()` 等退栈。② 这批改动里 `crates/app/tests/editor_gateway.rs` 被二次 CRLF 化成 `\r\r\n`（3120 处裸 CR = 6298 − 3178），rustc 报 `bare CR not allowed in doc-comment` 145 条；按字节循环归一 `\r\r\n → \r\n` 后 `CR == CRLF`、`git diff --numstat` 从 `3179/3036` 回到真实的 +145/−2。

边界 / 未做：① 状态栏 TX 段**不带秒**（旧栈是「TX 已开启 3.4s」，秒级刷新要定时 repaint，未接），且**「TX 未开启」不占位**（与连接方言段同一纪律：无信息不抢位置，`Input::in_transaction == false` 时整段不产）；② 事务开关是**连接级**事实、不是文档级：同一连接上两个文档的「事务」格同亮；③ `tx_open` 是**进程内快照**——外部开的事务看不见、重启前开的看不见、连接断开后引擎已回收的事务不会自动清位（端口与实现注释已写明）；④ 未目视真窗口里「事务」格按下态与 TX 段 `Tone::Warning` 的观感；⑤ 结果面板按事务态切 refresh hint 未接（见上）。

### 12.10 结果集本地分析（刀 10：`AnalysisCustom`，2026-12-02）

**缺口（原 §2 表里最后一条「新栈无此窗」）**：面板模型层早已齐备（`result_panel::analysis` 的 `AnalysisRequest` / `menu_items` / `request_for` / `CUSTOM_TITLE` / `CUSTOM_DEFAULT_SQL` / `custom_hint` / `is_runnable`、结果集标签右键 `on_analyze`、`ResultGridDelegate` 的 `on_analyze_result_set` + `set_analyze_result_set_hook`），但 app **从未注入 hook**、`AnalysisRequest` 在生产代码里**零消费**、`SqlRun` 无 analysis 标记——右键菜单项因为 hook 不存在而永不出现。

**口径**：分析对象 = 当前活动结果；`{table}` 是唯一占位符，由执行器替换（界面不拼串）；数据源是**已经抓到的那批行**（不重跑源库）；执行在**进程内 DuckDB 单例**；落位 = 新开一份 + `analysis` 标记（用来分辨「本地算出来的」，并据此拒绝刷新 / 取段）。

分层落点（每层只做一件事）：

- `editor/model/src/result.rs`：`Placement` 加 `Analysis`——与 `NewSet` 的唯一差别是「条目带 analysis 标记、不参与重跑源库语义」；
- `app/src/editor_result_analysis.rs`（新）：`run(&AnalysisRequest)`——`is_runnable` 校验 → `materialize_rows(&columns, &json_rows, "editor-analysis")` 建 `tmp_q_*` → `sql.replace("{table}", name)` → `open_for_result_set("结果集分析").run(sql)` → `editor_ports::sql::table(result, false)` 回成 `TableData`；`NullBits::Unknown` **退回文本判据**（文本 `"NULL"` 算空，与面板 `entry.is_null` 同源），不是「按字符串处理」；
- `app/src/editor_result.rs`：`placement_of` 补 `Analysis => ResultPlacement::NewSet`（建槽）；`entry_of` 把 `analysis` 写进条目（成功与失败两支都写）；
- `app/src/editor_result_view.rs`：`main_grid` 的 delegate 注入 `set_analyze_result_set_hook(Rc::new(move |app| queue.request(AnalysisCustom, app)))`——钩子只给 `&mut App`，开不了对话框，故只入队；`sync_input` 把 `analysis` 带进 `ResultSetTab`；
- `app/src/editor_result_actions.rs`：`AnalysisCustom` → `open_analysis_dialog`（判「当前条形目有网格且未失败」，否则回「没有可分析的结果」；`Input` + 默认 `SELECT count(*) AS "行数" FROM {table}` + 行数提示 + 取消 /「运行分析」）；`Analysis { sql }` → `run_analysis`（后台 `spawn` 跑 `editor_result_analysis::run`，`cx.spawn` 回来 `analysis_done`）；`analysis_done` 记 `Envelope`（`ExecMeta{ placement: Analysis, channel: Source, … }`）落新集，提示「分析完成：N 行 · X ms（桥接 N 行，按显示文本建表）」；
- `crates/result_panel/src/sets.rs`：`ResultSetTab` 加 `analysis: bool`；`badge()` 对分析结果显示「本地」（不看通道、不加「·旧」），`tabs()` 的 `stale` 不算它；
- `app/src/editor_result_exec.rs`：`Analysis` 分支从「翻成 `NewSet` 重跑」改为**拒绝**（分析不经执行通道，归属是宿主 + 进程内 DuckDB）；`Refresh` / `FetchMore` / `FetchAll` 对 `entry.analysis` 一律拒绝（桥接临时表已不在，重跑源库取不回这份数据）。

验证（实测，`wt-tb2`，共享 `CARGO_TARGET_DIR`，`-j 1`）：`editor_result_analysis` **5 passed**（含真库 e2e：3 行 2 列 → `tmp_q_` → `count(*)` 得 3）；`editor_result_view` **28 目标 / 28 passed**（+2：`an_analysis_receipt_lands_a_new_set_badged_local`、`the_analyze_result_set_hook_is_installed_and_intercepted_by_the_host`）；`editor_result_exec`（`analysis_opens_a_new_result_set` 换成 `analysis_is_not_the_exec_channel_business`）全绿；`rds-app` **21 目标 / 329 passed**；`rds-result-panel`、`rds-editor-model` 全量绿；`tools/editor-gates.ps1` 8/8 PASS（211 个 `.rs`）。合并 main（`ecc2ecb6`）后重跑同样全绿（门禁 exit 0 / ui 75 目标 775 passed / app 21 目标 329 passed）。

边界 / 未做：① 桥接走**显示矩阵档**——值按网格展示文本进 DuckDB，类型由 JSON 值推断，数值列可能整列 `VARCHAR`（`count(*)` 不受影响，做数值比较的 SQL 要自己 `CAST`）；Arrow 事实档直灌缺原语（`create_analysis_temp_table_arrow` 只建洞察前缀 `tmp_i_`，查询前缀 `tmp_q_` 没有 Arrow 入口，混进洞察列表就是错口径，故不硬接）；② 分析 SQL 不做语法校验，DuckDB 报错原样回显；③ 空结果 / 失败回执不参与分析（宿主回「没有可分析的结果」），已在测试里钉住；④ 分析结果是否自动切为活动集依赖 `ResultStore::push(NewSet)` 的既有行为，本轮未单独断言；⑤ 未目视真窗口里「本地」徽标与确认对话框的观感；⑥ `LocateError` 仍未做（见 §2.4）。

### 12.11 状态栏 / 模式入口对齐旧栈 + 三格免连接（2026-12-02，`a4d22e70` / `4bbca1c9`）

**用户口径**：① 状态栏对齐旧编辑器状态栏的形态；② 「血缘 / 资源预览 / 转译」不涉及连接器，就该直接可用；③ 工具栏最左模式按钮回到旧栈风格。

**① 状态栏（对齐 `9afa711a^:crates/editor/src/view/widgets/status_bar.rs`）**

| 维度 | 旧栈 | 本轮落点 |
|---|---|---|
| 分区 | 左段身份 + 通道控件 + 文本单行，右段徽标条 | 模型仍按 `Left / Center / Right` 三槽产出；**渲染把 `Center` 并入左区**（通道控件不居中浮着），左区 `flex_1 min_w_0`、右区 `flex_none` |
| 徽标 | 语义徽标 = `Icon::size_3()` + 文案；数据徽标纯文字；徽标间 1px 半高竖线 | `Segment.icon` / `Segment.chip` + `Badges` 入参；右区逐段出 `Icon::new(icon).size_3().text_color(muted)` + 文案，段间 1px `border` 竖线 |
| 内容 | 只读（带原因）/ 连接只读 / `Ln N, Col N` / `Ch N` / 已选 / `Tab`·`Spaces: N` / `human_size` / `N 条语句` / 模式 / `脏` / `N 光标` | 已落：只读（含原因）/ 连接只读 / `Ln N, Col N` / `Tab`·`Spaces: N` / `human_size` / `N 光标` / 语言 / 诊断。**未落**：`Ch N`、已选行·字符、`N 条语句`、`脏`（与左段「未保存」重复，刻意省略）、模式徽标（用户裁决状态栏去模式段） |
| 容器 | 侧栏底 + 顶部 1px + `EDITOR_STATUS_BAR_HEIGHT = 1.5`（24px） | `STATUS_BAR_HEIGHT` 1.625 → **1.5**；`py_0()` + `h(rems)` + `bg(sidebar)` + `border_color(border)` |
| 颜色 | 整条 muted，只有危险 / 警告 / 成功上色 | `tone_color` 的 `Normal` 由 `foreground` 改为 `muted_foreground` |
| 收缩 | 文本那一格单行省略 | 省略号给左区**第一个**纯文案段（文档身份），不是最后一个（旧栈的"文本格"就是身份格） |

**未落的右段交互控件**（EOL / 编码 / 缩进菜单 / 编辑模式 / 不可见字符 / 空白开关 / 中断）依赖新栈内核尚无的写口（`TabSize` 写回 / 中断信号；编码与换行写口**已有**——`FileFormat` + `editor_services::fs::write_text`，2026-12-26 收敛），`status_bar.rs` 与 `view/status.rs` 的文件头注释已写明缺口，不摆空壳入口。

**② 「血缘 / 资源 / 转译」免连接（事实核查 + 回归钉住）**

- 谓词：`model/src/command.rs` 的 `sql_doc`（只看 `lang == "sql"`）给 `editor.lineage` / `editor.resources`；`sql_doc_editable`（`+ !read_only`）给 `editor.translate`。三条都**不看 `exec`**，注释原文即「没有执行器也能用」。
- 宿主：`app/src/editor_gateway.rs` 在 `RunCommand::parse` **之前**拦 `sql.resources | sql.lineage`（`dialect_of(id)` 可为 `None`）与 `sql.translate`（`open_dialect` 失败退 `Ansi`）；`app/src/sql_panel.rs::resolve_dialect` 与 `::show` 均不需要连接；`sql_translate` 同理。
- 新增 `crates/app/tests/editor_gateway.rs::static_analysis_commands_need_no_connection`：文档以 `conn = None` 打开，三条仍各自开出 `sql-resources-body` / `sql-lineage-body` / `sql-translate-body`，且 `exec.submitted` 为空。
- **预览窗的观感来源**：`examples/editor_preview.rs` 没有宿主，三条属 `Route::Host`，点了只弹「宿主命令：…」toast——不是门禁。真机由 app 宿主开对话框。`toolbar-dump.txt` 实测三条 `enabled = true`。

**③ 模式入口回到旧栈范式**

原 `Popover` + 手搓 `v_flex` 列表 → `Button::new("editor-mode-indicator").ghost().small().icon(mode_icon).label().dropdown_caret(true).dropdown_menu(...)`，菜单项 `PopupMenuItem::checked(is_current)`；`chrome/toolbar.rs` 新增 `pub fn mode_icon(Mode) -> IconName`（General→`FileCode` / Sql→`Database` / Analysis→`Notebook`，与旧栈同值；图标属工具栏概念，不进模型层）。模式仍在 `editor-toolbar-prefix` 最左（`toolbar_chrome.rs`）。`MODE_PICKER_MIN_WIDTH` 随之删除。

**连带**：工具栏格子补 `Entry.icon`（`icon_of(CommandId)` / `icon_of_item(ToolbarItemId)`），按钮改 `.small().icon(...).tooltip(...)`（上一轮已改、本轮一并提交）。

验证（实测，`wt-tb2`，共享 target，`-j 1`）：`cargo check -p rds-editor-ui --tests --example editor_preview` exit 0；`cargo test -p rds-editor-ui -j 1 --no-fail-fast` **27 目标 / 257 passed**（改断言：只读移右区、`Ln N, Col N`、`N 光标`、状态栏 24px / 20px 基准 30px、模式 selector `editor-mode-indicator`）；`cargo test -p rds-app --test editor_gateway -j 1` **74 passed**；`cargo check -p rds-app --tests -j 1` exit 0；门禁 8/8 PASS（211 个 `.rs`）。

环境记录：`rds-app` 全量 21 目标在这台 16GB 机器上**未跑成**——并行链接阶段 `STATUS_STACK_BUFFER_OVERRUN (0xc0000409)` / `memory allocation … failed`，随后 `rds-workbench` rlib 被写坏（`E0786 … os error 1455 页面文件太小`）；`cargo build -p rds-workbench -j 1` 重编修复后再跑单目标 `editor_gateway` 通过。结论：**app 侧本轮只验证了 `editor_gateway` 一个目标**，其余 20 目标沿用刀 10 的 329 passed，未在本轮重跑。

边界：状态栏右区的交互控件与 `Ch N` / 已选计数 / `N 条语句` 仍是缺口；`PROD` chip 有渲染分支但新栈还没有"生产环境"来源（`Badges.prod = None`），故预览窗里看不到；工具栏「转译」（`commit = None`）与状态栏方言切换（`commit = Some`）语义仍保持两种入口，未统一。

### 12.12 状态栏编码段 + 四条口径（语言全集 / 缩进对齐 VSCode / 三段 sheet / 弹层锚定）（2026-12-03，`e396f728`）

**用户口径**（本轮原话）：① 状态栏「文件语言」切换同 VSCode，把 TreeSitter 支持的都放进去；② 文件缩进对齐 VSCode，而不是简单地设几个选项；③ 三段详情「直接弹窗」好突兀，改用 sheet 组件；④ 弹层风格统一，都要在原按钮处弹出，不要现在这种随意位置。

合并形态：**本此把刀 12（编码段）与刀 13（四条口径）合成一个提交**，偏离「一刀一 commit」。原因：两刀在同一批文件里交织（`chrome/status_pickers.rs` / `panel/view/status.rs` / `panel/view/mod.rs` / `panel/view/status_dialogs.rs` / `chrome/mod.rs` 及三个测试文件），且刀 12 的 `render_encoding` 菜单化依赖刀 13 新建的 `chrome/status_menu` 模块——任何"只含刀 12"的中间态都编不过；按 hunk 硬拆要另造一个带旧 `Popover` 的可编译中间态并重跑全量。已向用户征询该取舍、120s 无响应，按此提交并在提交消息里写明；如用户要求拆，可在此基础上返工。

**① 编码段（刀 12）：两条 VSCode 动作，都在宿主做**

- `panel/view/mod.rs`：`HostCommandArgs::Encoding(Encoding)`（与 `Newline` 并列，两个 tag 共用参数）；`request_reopen_encoding` 发 `doc.reopen-encoding`、`request_save_encoding` 发 `doc.save-encoding`；`set_doc_disk_bytes` 回写面板快照。
- `chrome/status_pickers.rs::render_encoding`：两段候选——「用其他编码重新打开」5 档（当前项打勾）+「以其他编码保存」5 档；私有 `encoding_slug()`（`UTF-8 BOM` → `UTF-8-BOM`）。
- `panel/view/status.rs`：`SegmentAction::PickEncoding` 只在 `self.format()` 有值时才挂编码入口；未命名草稿退回纯文字。
- `app/src/editor_gateway.rs`：两个分支插在 `doc.set-newline` 之后、`sql.tx` 之前。
  - `doc.reopen-encoding`：视图不在 → `Ran::NoDocument`；**store 脏则拒绝**（`window.defer` 里 `report_failure("有未保存改动，先保存或撤销后再按其他编码重新打开")`，回 `Ran::Failed`）；否则 `TextPort{views,cx,writes}` + `adapter.reopen_with(id, encoding, &mut port)`，成功后 defer 回写 `set_text` / `set_doc_format` / `set_doc_disk_bytes` / `set_dirty(false)`。
  - `doc.save-encoding`：换行沿用 `store.get(id).format().newline`，`FileFormat::new(encoding, newline)` → `adapter.save_with(id, &command.text, format)`，成功后回写 `set_doc_format` / `set_doc_disk_bytes` / `set_dirty(false)`。
  - 依据：`Ran::Failed` 只进 trace（用户看不见），失败必须走 `view.report_failure` → `EditorSignal::ExecutionFailed` → 工作台通知。

**② 语言段 = tree-sitter 全集（注册表 + 菜单）**

- `model/src/lang/registry.rs`：新增 `JSON` / `JSON_EXTENSIONS`（`json`/`jsonc`/`geojson`）/ `JSON_PROFILE`（`HighlightPlan::TreeSitter{lang:"json"}`、`CommentSyntax::NONE`——标准 JSON 无行注释，`Ctrl+/` 会写坏文件、`FoldPlan::CODE`、2 空格）；`json` 从 `PLAIN_EXTENSIONS` 摘除（现为 `txt/log/csv/yaml/yml/toml/ini`）；`BUILTINS` 4 → 5 项。
- `chrome/language_picker.rs` 重写：`language_entries()`（纯文本固定第一，其余按 `label` 排序，实际顺序 `JSON / Markdown / Python / SQL`）+ `missing_tree_sitter_profiles()` 探针——遍历 `gpui_kit::component::highlighter::Language::all()` 的 `name()`，除 `"text"` 外凡 `LangRegistry::resolve` 查不到档案即返回，保证"新开 grammar 忘加档案"直接红。
- **本构建实际编进的 grammar**（`Cargo.lock` 实测）：`tree-sitter` / `tree-sitter-json` / `tree-sitter-language` / `tree-sitter-python` / `tree-sitter-sequel`（= sql）。`Cargo.toml` 的 gpui-kit features 只开 `gpui-fast` + `tree-sitter-python` + `tree-sitter-sql`，**没有**开 `tree-sitter-languages` 全家桶；所以"VSCode 那样的长列表"取决于后续按需开 feature，探针会随 feature 变化自动扩表。

**③ 缩进段对齐 VSCode（不是一个固定表）**

- `chrome/status_pickers.rs`：`INDENT_SIZES: &[usize] = &[2,4,6,8]`；菜单四件事——节「缩进形式」（`空格缩进` / `制表符缩进`，只换形式、沿用当前宽度）→ 节「缩进宽度」（`2/4/6/8`，只换宽度、沿用当前形式）→ 节「转换」（`从内容检测缩进` / `将缩进转换为空格` / `将缩进转换为制表符`）。
- 算法复用 model 现成的纯函数 `IndentRules::{detect,convert}`；`convert` 用 `split_inclusive('\n')` 保留 CRLF 与末尾换行。
- 视图口拆出 `panel/view/indent.rs`（主文件触 1200 行硬拦才单拆，`mod indent;` 声明紧跟 `mod status_dialogs;`）：`detect_indent(&mut self, cx) -> IndentRules`（只改规则不动正文、不标脏）、`convert_indent(&mut self, hard_tabs, window, cx) -> bool`（正文真变才走 `replace_text_keeping_undo`；只读面板返回 `false`；末尾 `set_indent`）。
- 删除 `indent_candidates()` 与四个 `*_PICKER_MIN_WIDTH` 常量（`chrome/mod.rs` 里只留 `TOOLBAR_HEIGHT` / `STATUS_BAR_HEIGHT` / `CHROME_BORDER` / `TOOLBAR_CUSTOMIZE_WIDTH` / `TOOLBAR_CUSTOMIZE_MAX_HEIGHT` / `TEMPLATE_PICKER_WIDTH` / `TEMPLATE_PICKER_MAX_HEIGHT`）。

**④ 三段详情改 sheet**

- `panel/view/status_dialogs.rs`：`open_file_info_dialog` / `open_selection_dialog` / `open_goto_dialog` → `open_file_info_sheet` / `open_selection_sheet` / `open_goto_sheet`，`window.open_dialog` → `window.open_sheet(cx, ...)`，形态为 `.title(...)` + `.child(fact_rows(...))` + `.footer(close)`；`GotoForm` 内两处 `window.close_dialog(cx)` → `close_sheet(cx)`（取消 / 成功）。`panel/view/status.rs` 三处 `segment_button(...)` 同步改指 `open_*_sheet`。
- 依据：`vendor/gpui-component/src/sheet.rs`（`Sheet::new` / `title` / `footer`，自带关闭按钮发 `Cancel` → `close_sheet`；默认宽 `px(350.)`）；`vendor/gpui-component/src/window_ext.rs`（`open_sheet` / `has_active_sheet` / `close_sheet`）。
- 文件头「形态」段补充：三段是"看一眼 / 改一下就走"的轻交互，走 sheet；选项型入口走锚定菜单，不用 sheet。

**⑤ 五个选项入口统一锚定菜单**

- 新增 `chrome/status_menu.rs`（`chrome/mod.rs` 加 `pub mod status_menu;`）：`pub const STATUS_MENU_ANCHOR: Anchor = Anchor::BottomLeft;`、`trigger(id, label, tooltip, build)`（`Button::new(id).ghost().xsmall().label().tooltip().debug_selector().dropdown_menu_with_anchor(STATUS_MENU_ANCHOR, build)`）、`item(label, checked, on_click) -> PopupMenuItem`。
- 五个 picker 全改用它：语言 / 方言（社区项 `checked + disabled`，节标题 `menu.separator().label("社区方言（暂无驱动）")`）/ 缩进 / 行尾 / 编码（节标题用 `menu.label(...)`）。
- **根因**（vendor 实测）：`Popover` 默认 `Anchor::TopLeft`（向下开，`popover.rs:158`），状态栏贴窗口底 → 弹层画到栏下被裁再被硬夹回，看起来"位置随意"；`Anchor::BottomLeft` 才是向上开（`gpui-base/src/popup.rs:125-128`：`trigger.origin - point(px(0.), offset)`）。
- 取舍：`Button` 已 `impl DropdownMenu`（`menu/dropdown_menu.rs:33`），`DropdownButton` 是 split button 不适合单入口；`PopupMenu::min_w/max_h` 只吃 `Pixels`（`rems()` 传不进），故**放弃逐段宽度下限**、交给 `PopupMenu` 自适应；`PopupMenu` 默认 `check_side = Side::Left`。

验证（实测，`wt-tb2`，**工作树自带 `target`**，`-j 1`）：

- `cargo test -p rds-editor-ui -j 1 --no-fail-fast` → **29 目标 / 270 passed**。新增 `tests/status_menu.rs` 3 条：`language_menu_covers_every_tree_sitter_grammar_in_this_build`（探针为空、5 档案、顺序、`.json` 归 JSON、`.toml` 仍归 PLAIN）、`indent_detection_and_conversion_use_the_real_document`（`\t` 文本 → `detect_indent` 得 hard_tabs 且正文不变 → `convert_indent(false)` 得 `"fn a() {\n  return 1;\n}\n"` 且 `dirty()` 为 true）、`every_option_segment_renders_a_clickable_trigger`（五个 `debug_bounds` 都存在且宽 > 0；dialect 段需 `.with_dialect(Some(DialectChoice{slug:"generic",…selectable:true}))` 才出现）。
- `tests/status_dialogs.rs`：`each_status_segment_opens_its_dialog` → `each_status_segment_opens_its_sheet`（`has_active_dialog` → `has_active_sheet`，`close_all_dialogs` → `close_sheet`×3），该目标 **9 passed**；`encoding_segment_renders_a_picker_trigger` 断言 `DropdownMenu` 触发存在，`debug_bounds("editor-save-GBK")` 仍为 `None`——无头环境点不开锚定层，候选可达性靠真机。
- `cargo test -p rds-editor-model -j 1 --no-fail-fast` → **24 目标 / 262 passed**；`lang_registry` **11 passed**（`four_builtins_…` 改名 `every_builtin_is_registered_with_a_distinct_id`，4 → 5，新增 `json_owns_the_json_family_and_highlights_with_tree_sitter`）。
- `cargo test -p rds-app --test editor_gateway -j 1` → **77 passed**（74 + 刀 12 三条：reopen 换正文 / 脏拒绝 / save-encoding 写盘格式；`FakeFile` 加 `write_formats` 记录）。
- `tools/editor-gates.ps1` → **8/8 PASS，220 个 `.rs`**（中途因 `panel/view/mod.rs` 1232 行 > 1200 硬拦 FAIL，靠单拆 `indent.rs` 修好）。

环境记录（**本轮把共享 target 的病根治了，但只在本机、未改仓库配置**）：共享 `CARGO_TARGET_DIR` 下有并行会话反复构建，症状固定为"源码明明有、编出来却没有"（本轮先后撞 `FileFormat` / `Newline::ALL` / `Encoding::ALL` / `InputBaseState::position_for_offset` 不存在）。查明 `Cargo.toml` 的 `[patch.crates-io]` 指向**各工作树各自的** `vendor/gpui-component` / `vendor/gpui-base`（`vendor/` 下是真实目录，非 junction），两棵工作树在同一 target 下对同名包交替重建才互相踩；`cargo clean -p` 按包名清、跨来源生效，是放大器。处置：本轮改为**不设 `CARGO_TARGET_DIR`**、用工作树自带 `wt-tb2\target` 从零重建（gpui 栈首编 7m08s，app gateway 6m30s），此后全部结果稳定复现。**仓库里 `[patch]` 与文档都不用改**；但任何共享 `CARGO_TARGET_DIR` 的会话仍会互相污染，建议多工作树并行时一律用各自 target（代价是磁盘与首编时间）。

边界 / 未做：① 语言列表仍**无 VSCode 式搜索 / 过滤框**，只按展示名排序；② 语言全集受编译 feature 限制（本构建只有 json/python/sql 三档 grammar），未开 `tree-sitter-languages` 全家桶（体积与编译时间代价未评估）；③ 缩进只做了"形式 / 宽度 / 检测 / 转换"，VSCode 的 `detectIndentation`（打开文件时自动套用检测结果、以及 `trimAutoWhitespace`）没有接——检测是手动触发且不改写正文；④ `Reopen with Encoding` 遇脏文档是**直接拒绝 + 提示**，没有"是否丢弃改动"的二次确认窗（用户尚未裁决要不要）；⑤ 三张 sheet 与五个锚定菜单**未在真机点验**（headless 点不开锚定层），当前二进制 `target\debug\rds-app.exe` 只含刀 10/11；⑥ `DocMeta` 的 `encoding` / `newline` 仍未由打开 / 保存链路写入 sidecar（`editor_model::doc::Doc` 已定义、adapter 已写）。

### 12.13 状态栏弹层收成一种形态：锚在原按钮上向上弹（2026-12-03）

**用户裁决**（原话）：「对第三条：你理解错了，我的意思 状态栏的按钮弹出统一使用sheet 在原按钮上向上弹出 不要做两种」。

上一节按「详情走右侧 `Sheet` 抽屉 / 选项走锚定菜单」做成两套，被这句话否决：用户要的是**位置与形态唯一**——不管里面装的是"选一项"还是"看一组数"，都必须从被点的那个按钮向上展开。本节记的是纠正过程。

**① 能力核查（`vendor/` 源码，非推测）：`Sheet` 做不到"锚按钮"**

- `vendor/gpui-component/src/sheet.rs`：字段只有 `placement / size / resizable / overlay / overlay_closable / on_close / title / footer / style / children`，渲染时按 `Placement::{Top,Right,Bottom,Left}` 分别钉 `top_0()` / `right_0()` / `bottom_0()` / `left_0()`，默认尺寸 `DefiniteSize::Absolute(px(350.))`。**没有 anchor / offset**——只能贴窗口四边。
- 能锚在控件上向上开的是 `Popover`：`Anchor::BottomLeft` → `trigger.origin - point(px(0.), offset)`（`vendor/gpui-base/src/popup.rs:128`）。菜单 `dropdown_menu_with_anchor` 内部也只是 `Popover::new(..).appearance(false).overlay_closable(false).anchor(..).content(PopupMenu)`（`vendor/gpui-component/src/menu/dropdown_menu.rs:86-135`）。
- 表面样式同源：`PopupMenu` 容器取 `popover_style(cx)`（`vendor/gpui-component/src/menu/popup_menu.rs:1619`），与 `Popover::appearance(true)` 的内容层同一套底色 / 边框 / 圆角 / 阴影——所以"菜单"和"面板"在视觉上本来就是同一个壳。
- 结论：**「统一用 Sheet」与「锚在原按钮向上弹」互斥**，取后者（位置），不取组件名。

**② 代码落点（本仓 `crates/editor/ui`）**

- `chrome/status_menu.rs` → **`chrome/status_popup.rs`**（`git mv` + 整文件重写）：`STATUS_MENU_ANCHOR` → **`STATUS_POPUP_ANCHOR = Anchor::BottomLeft`**；新增 `pub enum StatusPopup { FileInfo, Goto, Selection }`（三格互斥）；`trigger(...)` / `item(...)` 原样保留（选项型）；新增 **`panel_trigger(id, label, tooltip, open, on_open_change, content)`**（受控 `Popover`：`.anchor(STATUS_POPUP_ANCHOR).open(open).on_open_change(..).overlay_closable(true)`）与 **`facts_panel(title, subtitle, rows, cx)`**（标题 + 说明 + `DescriptionList::new().columns(1).bordered(true).label_width(rems(6.))`，宽 `STATUS_POPUP_WIDTH`）。
- `panel/view/status_dialogs.rs` → **`panel/view/status_panels.rs`**（`git mv` + 整文件重写）：删掉全部 `open_*_sheet` / `window.open_sheet`；改为 `status_popup()`（测试读口）、`goto_form()`、`file_info_rows()`、`selection_rows()`、`set_status_popup(kind, open, ..)`（唯一开合入口；open 置 `Some(kind)`、Goto 时 `rebuild_goto_form`；close 只在"关的正是自己"时清空）、`rebuild_goto_form`（`InputState` 预填 `行:列` + `window.focus`）、`apply_goto`（逻辑不变）。`GotoForm` 的取消 / 转到都经 `set_status_popup(Goto, false, ..)` 收起；失败仍写 `form.error` 就地显示。
- `panel/view/mod.rs`：`mod status_panels;`；新增 `status_popup: Option<StatusPopup>` 与 `goto_form: Option<Entity<GotoForm>>` 两字段（`new()` 里 `None`）。**同时删掉了一行转发的 `fn status_bar(..) -> StatusBar { self.status_bar_parts(..) }`**：加上这两处字段后本文件 1209 行撞上门禁 ⑦ 的 1200 硬拦，而该函数只是 `render` 里一次的纯转发（唯一调用点），直接调用 `self.status_bar_parts(..)` 更省一行且不丢信息（原注释移到调用点）。
- `chrome/mod.rs`：`pub mod status_popup;`；`STATUS_SHEET_WIDTH` → **`STATUS_POPUP_WIDTH`**（仍 22.0）。
- `panel/view/status.rs`：三支改 `status_popup::panel_trigger(id, text, tooltip, self.status_popup == Some(kind), popup_toggle(entity, kind), content)`；`segment_button` 整体换成 `popup_toggle(view, kind)`（`downgrade()` + `weak.update(.. set_status_popup(kind, open, ..))`）；删掉 `Button` / `ButtonVariants` 导入。
- 三个 picker（`language_picker` / `dialect_picker` / `status_pickers`）模块名同步。
- `tests/status_dialogs.rs` → **`tests/status_panels.rs`**：`each_status_segment_opens_its_sheet`（断言 `has_active_sheet`）→ **`each_status_segment_opens_its_popup`**；断言换成视图自己的状态位（点一次 `Some(kind)`、再点一次 `None`），选区段另测。理由：浮层内容挂在锚定层上，无头下拿不到内容元素的 `debug_bounds`（同 `tests/status_menu.rs`），能钉住的是"触发器真的画进状态栏 + 点击真的把状态翻过去"。
- 口径文档 `docs/architecture/ui/status-bar-popups.md` 整体重写为"只有一种形态"，并写进 `Sheet` 无 anchor 的源码依据。

**③ 验证**

- `tools/editor-gates.ps1` → **8/8 PASS，221 个 `.rs`**（首次 6/8→7/8 的经过：⑦ 报 `panel/view/mod.rs` 1209 行 > 1200 硬拦，按上条删转发修好）。
- `cargo check -p rds-editor-ui --lib -j 1` → **`Finished`，0 error / 0 warning**。过程记准确：前四次崩在 `Checking windows v0.62.2`（`memory allocation of 2359312 bytes failed` + `0xc0000409`；总内存 15.79 GB、提交上限 32.55 GB、编译期已提交 30.9 GB，余量 1.5–2.5 GB），**第五次越过 `windows` crate 并报了 1 个真错误**：`status_popup.rs:141` 的 `.v_flex()` → `E0599 no method named v_flex`（`StyledExt` 不在作用域）。按编译器提示补 `use gpui_kit::base::StyledExt as _;`（与 `panel/view/status_panels.rs` 同一写法），同时清掉两条 unused import 警告（`panel/view/mod.rs` 的 `Theme`——删掉 `fn status_bar` 转发后已无用户；`panel/view/status.rs` 的 `Sizable as _`）。第二次 check 干净通过（5.25 s）。日志：`.rds/tmp/check_popup_lib2.err.txt`（报错原文）、`check_popup_lib3.err.txt`（通过）。
- `cargo test -p rds-editor-ui -j 1 --no-fail-fast` → **29 目标 / 274 passed / 0 failed**（与四刀合入时基线一致；`.rds/tmp/test_editor_ui_popup.txt`）。本次新增的接线断言 `each_status_segment_opens_its_popup` 通过：点 `editor-file-info` / `editor-goto` 各一次 → 视图 `status_popup()` 分别为 `Some(FileInfo)` / `Some(Goto)`，再点一次回落 `None`（同一时刻不留第二层）；造选区后点 `editor-selection` → `Some(Selection)`。
- `cargo build -p rds-app -j 1` → 成功，`target\debug\rds-app.exe` 177,195,008 B（2026-12-03 19:22:39），即当前二进制已含本刀。

**④ 未做 / 下一步**

- 八处入口（三张详情浮层 + 五个锚定菜单）**未真机点验**：无头下锚定层内容拿不到 `debug_bounds`，能自动钉住的只有"点击把开合状态翻过去"这一层（已进测试）。浮层是否真贴按钮、是否真向上、22rem 是否合适，需手点 `rds-app.exe` 确认。
- 三张详情互斥、点外部 / `Esc` 收起、`GotoForm` 的焦点三次点击链路（开 → 输入 → 转到后收起）只有源码推断，未实测。
- `DescriptionList` 的行高与 22rem 宽度的实际观感未核（只读了 API，没看渲染）。

### 12.14 编辑器模块遗留复核（2026-12-03，口径：「能不能点、点了有没有东西」）

用户问"状态栏是不是还差隐藏字符"。复核结论：**状态栏唯一真缺的是「不可见字符」这一段，而且缺的不是 UI 是内核**；「语言服务」确实不在编辑器状态栏，在工作台全局状态栏且恒为"未启用"。

**A. 状态栏（`crates/editor/ui/src/chrome/status_bar.rs` + `panel/view/status.rs`）**

| 段 | 现状（实证） | 判定 |
|---|---|---|
| 语言 / 方言 / 缩进 / 行尾 / 编码 | 五个选项入口全部接线：`SegmentAction::{PickLanguage, PickDialect, PickIndent, PickNewline, PickEncoding}` → `status.rs:179 / 183 / 191 / 199 / 206`，统一 `status_popup::trigger`（`Anchor::BottomLeft` 向上开） | ✅ 接线完成，⚠️ 未真机点验 |
| 文件信息 / 转到行 / 选区统计 | 三张受控 `Popover` 详情（`status_popup::panel_trigger` + `facts_panel`），`status_panels.rs` 唯一开合口 `set_status_popup` | ✅ 接线完成，⚠️ 未真机点验 |
| **不可见字符（空白字符 / 隐藏字符）** | `SegmentAction::PickWhitespace` 当时 `status_bar::build` 里没有任何 `with_action(PickWhitespace)`，这一段根本不出现；`status.rs` 落 `Some(_)` 纯文字兜底 | ✅ **已交付（§12.15，2026-12-03）**。原判"阻塞在内核、须自绘 `·`/`→`"只对了一半：**空白字符内核原生就支持**（`set_show_whitespaces` → `•`/`→`），**隐藏字符**才是标注路线（`RangeDecorationStyle` 只有 `Fill`/`Frame`，无 replacement 字形，所以是填充标注而非字形替换）。旧栈 `f0ace9b9` 早就是这么做的 |
| 语言服务（LSP） | **不在编辑器状态栏**：`crates/workbench/src/view/status.rs:110 lsp_status_chip`，五档文案；`render_lsp_manager`（`:167`）与 `view/actions.rs:386` 都**硬编码** `LspBlock::NotAvailable` | ✅ 指示器在，❌ 无驱动（M7 F-5 口径①「本版如实不提供」）。属工作台 UI，门禁② 也不许编辑器 crate 进工作台 |
| `Ch N` / 已选行·字符 / `N 条语句` / 模式徽标 | 旧栈有，新栈未落（§12.11 表） | ❌ 计数类，数据都在 `UiState` / 会话快照里，可一刀补齐，无内核依赖 |

**B. 编辑器其他遗留**

| 项 | 现状 |
|---|---|
| 语言列表搜索 / 过滤框 | 未做，只按展示名排序（VSCode 有） |
| grammar 全集 | 本构建 **5 门**（`tree-sitter` 基础 + json、`-sql` / `-python` / `-rust` / `-markdown`，见 §12.16 前的收口）；未开 `tree-sitter-languages` 全家桶（体积/编译代价已否）。长尾语言不编 grammar，改由 `自动（按扩展名）` 档走 syntect 兜底（§12.16） |
| `detectIndentation` / `trimAutoWhitespace` | 未接。手动「检测缩进」只换规则、不改正文 |
| `Reopen with Encoding` 遇脏文档 | 直接拒绝 + 提示，无"是否丢弃改动"二确认窗（用户未裁决要不要） |
| ~~`DocMeta.encoding/newline` 未写入 sidecar~~ | **§12.12 边界⑥ 已过时**：`editor_adapter.rs` 保存（`set_format`）与 `reopen_with` 都写回，`crates/app/tests/editor_meta.rs` 断言 sidecar `encoding="utf-8"` / `newline="lf"`，`editor_meta_view.rs:71-72` 读它显示 → **已落地，不再是遗留** |
| 折叠候选双算（§16.1 A3） | 有意推迟，等折叠区人工验收 V-6/V-7 |
| `inline_completion` | 置灰占位；放开时必须同批接 provider |
| 修饰符高亮（readonly / deprecated） | 未做：缺内核 + 主题 token + 词法三处 |
| 高亮 token 自定义 | 无入口 |
| 分析笔记环境维度 | 不可改（§16.2 B6） |
| 结果区 `LocateError` | 执行类唯一剩余（任务 #11） |
| M7-7 系列 | 列类型化编辑器 / 结果会话恢复 / 独立表浏览（#14）、符号·重命名 / inlay（#15）、变量浏览器 / `.ipynb` 进出（#16）均未开 |

**C. 只差人工目视**：八处状态栏入口是否真贴按钮、真向上、22rem 是否合适；三张详情互斥 / 点外部 / `Esc` 收起；`GotoForm` 焦点链路；`DescriptionList` 行高观感。headless 拿不到锚定层内的 `debug_bounds`，只能手点。

**建议顺序**（下一步只做一件）：① 状态栏计数段（`Ch N` / 已选 / `N 条语句`）——纯数据、零内核依赖、一次可完；② 不可见字符已交付（§12.15）；③ 真机点验清单并入 `ui-todo.md` 勾选。

### 12.15 不可见字符落地：两条通道分开（2026-12-03）
> **已被 §12.17 取代的粒度**：本节落的两个布尔开关（空白字符 / 隐藏字符整体）只算第一版。
> 用户当天复述口径「不可见字符可以单独设置显隐……这些设计之前已经说了好多次了」，要求**一行一个字符类、
> 每行独立开关**；逐档重做见 §12.17，本节的"两条通道"（内核 `•`/`→` vs 我们的填充标注）与技术事实仍然成立。

**用户口径**（原话）：「不可见字符：之前有过设计的，状态栏上有一个标识，点击展开页面，不可见字符可以单独设置显隐，我记得为了支持更多的字符还引入的其他包」。

**① 旧栈实证（`f0ace9b9`，13 文件）**：`crates/editor/src/hidden.rs`（131 行）+ `view/host.rs` + `view/widgets/status_bar.rs`。要点三条，全部照搬：

- **不是替换字形**：`RangeDecorationStyle` 只有 `Fill` / `Frame`，所以隐藏字符是 `RangeDecoration::new(range).with_style(Fill).with_color(warning.opacity(0.3))` 的**填充标注**；
- **空白字符走内核**：`EditorState::set_show_whitespaces(show, window, cx)`，`•`（半字号）/ `→`（全字号）由 `input/base/element.rs layout_whitespace_indicators` 画，色取 `editor_style.editor_invisible` 回退 `muted_foreground`；
- **两条通道互不重叠**：`\t \n \r` 归"空白字符"，零宽 / 特殊空格 / 双向控制 / C0·C1 归"隐藏字符"（`hidden::is_hidden` 显式排除 `\t\n\r`）。
- **关于"引入的其他包"**：那一刀新增的依赖只有 `encoding_rs = "0.8.41"`（GBK / UTF-16 转码），**不可见字符本身没引任何包**——纯手写码点表。此记忆点按事实记在案，避免以后又去找一个不存在的 crate。

**② 新栈落点（本仓 `crates/editor`）**

| 层 | 文件 | 内容 |
|---|---|---|
| 纯判据 | `model/src/hidden.rs`（**新**） | `hidden_ranges(&str) -> Vec<Range<usize>>` + `is_hidden(char)`；6 条单测（零宽 / 特殊空格 / 控制字符排除 `\t\n\r` / 纯文本 / 区间不重叠 / 多字节绝对偏移） |
| 正文装配 | `ui/src/body/mod.rs` | 字段 `show_whitespaces: bool` + `invisible: Option<RangeDecorationCollection>`；`set_show_whitespaces`（转发内核）/ `set_show_invisible`（懒建集合 → 刷区间 / `clear`）；`refresh_invisible`（`warning.opacity(0.3)` + `Fill`）；`invisible_ranges`（`get_ranges` 从内核读回，测试用它区分"本地算过"与"真交给内核了"）；**`InputEvent::Change` 与 `set_text` / `replace_text` 三处都重算**（区间是字节偏移，文本一动全失效） |
| 视图 | `ui/src/panel/view/invisibles.rs`（**新**） | 两个开关 + `invisibles()` / `invisible_ranges()` 读口；**不发 `StatusChanged`**（显示偏好不落盘，旧栈同一裁决）。拆出本文件同时把 `panel/view/mod.rs` 从 1237 行拉回 1200 硬拦以内 |
| 状态栏 | `ui/src/chrome/status_bar.rs` | `Input.invisibles: Invisibles{spaces,hidden}` + 右段常驻一格（`不可见` / `不可见 · 空白` / `不可见 · 隐藏` / `不可见 · 全部`，开着一个就翻 `Tone::Normal`），座位在诊断之后 |
| 菜单 | `ui/src/chrome/status_pickers.rs` | `render_invisibles`：`显示` 组 + 两项打勾（显示空白字符 / 显示隐藏字符），锚点与其余四格同一个 `status_popup::trigger`（向上开） |
| 状态栏装配 | `ui/src/panel/view/status.rs` | `PickWhitespace` 分支接 `render_invisibles`；**兜底 `Some(_)` 臂删除**——九个动作全有渲染分支后它不可达，留着就是 `unreachable_patterns` 噪声；今后新增动作必须同时补渲染，编译期即红 |

**为什么这一格常驻而不是"开着才显示"**：旧栈把两个开关藏在「重置」下拉的「显示」组里（`status_bar.rs` 无任何 `不可见` / `whitespace` 字样，本节已 grep 实证）；新栈没有那个下拉，若这一格只在开启时出现，就**没有任何入口能打开它**。常驻 + 四态文案是唯一自洽解。

**③ 验证**

- `cargo check -p rds-editor-model -j 1` / `cargo check -p rds-editor-ui -j 1` → `Finished`，0 error / 0 warning（后者在并行会话改动落地**之前**跑过两轮）。
- `cargo test -p rds-editor-model -j 1` → 全绿（含新增 `hidden` 6 条）。
- `cargo test -p rds-editor-ui -j 1 --test invisibles` → **3 passed**：① 文案四态；② 开关落到内核 + `get_ranges` 读回 `[1..4, 4..6]`，`set_text("ab\u{3000}")` 后变 `[2..5]`，关掉清空且两个开关互不影响；③ `editor-invisibles` 触发器真画进状态栏、宽 > 0、段位是 `Slot::Right` 且动作是 `PickWhitespace`。
- `cargo test -p rds-editor-ui -j 1 --no-fail-fast`：首轮 **6 failed**，全是"右段原本是 `None` / 精确串"的断言（那一格常驻必然多一段），逐条改成 `Some("不可见")` / 串尾补 ` · 不可见`，并给"右槽可点项"清单补上 `不可见 → PickWhitespace`；改后该套件 6 条全过、其余目标全 ok（`tests/chrome.rs` 与 `tests/invisibles.rs` 合计）。
- `tools/editor-gates.ps1` → **7/8**：⑦ 修复（`panel/view/mod.rs` 1237 → **1200** 行——硬拦是 `> 1200`，等于压线过关，下一次往里加任何东西都必须先再拆一块）；⑤ 剩 1 处 **不是本刀**——并行会话未跟踪文件 `crates/editor/services/src/sql/plan.rs:78`（`state.plan.expect(..)`，Explain 计划树面板），归那一刀自行收口或登记白名单。

**④ 未做**

- 真机点验（headless 点不开锚定层）：菜单是否真向上、两项打勾是否跟着翻、填充色在明暗两套主题下的观感，均未目视。
- 空白字符只验证了"开关进了内核字段"，`•` / `→` 的实际字形未截图核对（内核能力，`element.rs` 已读源码）。
- 两个开关**不随会话持久化**（沿用旧栈裁决）；要持久化需进 `DocMeta` 并改 sidecar 契约，本轮未做。

### 12.16 长尾语言兜底：`自动（按扩展名）` + syntect 接缝（2026-12-03）

**用户口径**（原话要点）：「为什么 vscode 对文件语言切换那么轻，我们是否可以参考……gpui-component 用的
two-face 是 Sublime 的 `.sublime-syntax` 集合——和 TextMate 同一血统……通用模式 → syntect 兜底；
SQL / 分析模式 → tree-sitter；任意文件都能看 → syntect 兜底，不要为了长尾语言让 34 个 C grammar 进二进制」，
随后拍板「按照你的建议继续，做完之后合到主分支，验证」。

**① 先纠正一个上游事实（决定实现方式）**：syntect 与 tree-sitter 在 `gpui-component` 是 **or，不是 and**
（`highlighter/mod.rs:16-20` 的 `#[cfg(all(feature = "syntect", not(feature = "tree-sitter")))]`）。
我们必须开 `tree-sitter`（sql/python/rust/markdown 的 grammar），因此上游那 545 行 `syntect_backend.rs`
**根本不参与编译**，"直接打开 syntect 特性"拿不到任何东西。取舍细节与依赖台账见
`docs/architecture/dependencies/core-packages-2026-12-01-upgrade-assessment.md` §5.12 ⑥。

**② 方案（保留五门 grammar，只加兜底一档）**

| 层 | 文件 | 内容 |
|---|---|---|
| 契约 | `model/src/lang/mod.rs` | `HighlightPlan::Syntect`（**不带语言名**：语法由文档名在运行期查）+ `is_syntect()` |
| 档案 | `model/src/lang/registry.rs` | 新 `AUTO` / `AUTO_PROFILE`（label `自动（按扩展名）`、`FoldPlan::INDENT`、无 LSP / 无运行候选 / `CommentSyntax::NONE`）；`PLAIN_EXTENSIONS` 从 `txt/log/csv/yaml/yml/toml/ini` 收窄到 `txt/log/csv`（前三类本来就没语法，后三类交给语法集）；`BUILTINS` 6 → 7 |
| 接缝 | `ui/src/body/syntect_highlight.rs`（**新** 313 行） | `SyntectHighlighter::for_name(name, fold)`：扩展名 → 整名 token → 语法名三层查，跳过 `Plain Text`；`SYNTAXES = LazyLock<two_face::syntax::extra_newlines>`；`SYNTECT_SYNC_MAX_BYTES = 64 KiB`（同上游 `SYNC_PARSE_MAX_BYTES`）；scope → **`TokenClass` 同一套词表**（`keyword`/`string`/`number`/…），不引第二套颜色词 |
| 装配 | `ui/src/body/mod.rs` | `highlighter_factory(plan, fold, document_name)` 多一个文档名入参；`EditorBody` 新增 `document_name: String`（建正文时给一次，`set_profile` 沿用——文件没换，查语法的输入就没变）；`Syntect` 查不到语法时退回 `BodyHighlighter::None`（**只丢颜色，不丢缩进折叠**） |
| 文档名来源 | `ui/src/panel/view/mod.rs` | `EditorBody::new(text, profile, panel.title(), …)`（`DocView.title` 就是 `config.toml` 这种文件名；本行改动**不增行**，`view/mod.rs` 仍是 1200 行的硬拦线） |
| 宿主 | `app/src/editor_adapter.rs` | 打开文件时 `by_path` 查不到 → `DocSpec::single(AUTO)`（原来落 `PLAIN`）。注册表本身**仍然返回 `None`**：兜底成自动档是宿主的显式一步，不是 `by_path` 的隐式行为 |
| 菜单 | `ui/src/chrome/language_picker.rs` | 排序档位 `纯文本 0 / 自动 1 / 其余 2`（两档"还没决定"挨着），并在文件头说明"自动不是内容嗅探" |
| 门禁 | `tools/editor-gates.ps1` | ② 白名单 `rds-editor-ui` 增 `syntect` / `two-face`（语法引擎，与 tree-sitter 同层） |

**③ 与"现在的方案"的差别（可复述的三条）**

- **语言覆盖**：过去未知扩展名 = 一片黑白；现在 `.toml/.yaml/.yml/.ini` 与约 200 门长尾格式有语法级着色，
  且**没有多编一份 C grammar**（`Cargo.lock` 只多 6 个纯 Rust 包，语法资产实测 ≈0.9 MB）。
- **着色精度**：syntect 是行级正则 + 状态栈，**没有语法树**；SQL/Python/Rust/JSON/Markdown 仍走各自的
  grammar（精度不降级），自动档只服务"本来没有任何着色"的那批文件。
- **代价**：自动档每次编辑整篇重解析（syntect 无增量 API），因此 64 KiB 以上不上色；上游那条 150 ms
  后台 debounce 依赖 `pub(crate)` 内部状态，本轮不接。

**④ 验证**

- `cargo check -p rds-editor-ui --tests -j 1` → `Finished`，0 error / 0 warning（首次含 syntect/two-face 编译）。
- `cargo test -p rds-editor-model -j 1` → 全绿（`lang_registry` 13 条，含新增 `auto_profile_is_the_syntect_fallback_for_unrecognized_extensions`）。
- `cargo test -p rds-editor-ui -j 1 --no-fail-fast` → **32 个目标全绿、0 失败**；新增 `tests/syntect_auto.rs` 4 条：
  `config.toml` 真查出 `TOML` 语法并上色（问到 `comment` / `string`·`keyword`）；`blob.zzz9` 与 `notes.txt`
  不建着色器；超过 64 KiB 整篇默认样式；`yaml/yml/ini` 三种都被认得且至少一段带样式。
- `cargo check -p rds-app -j 1` → `Finished`，0 warning。
- `tools/editor-gates.ps1` → **7/8**：⓪①②③④⑥⑦ 全 PASS；⑤ 剩 3 处全部在
  `crates/editor/services/src/sql/lineage.rs`（`mod tests` 内 `expect`），**HEAD 里就有**（`git show HEAD:` 该文件
  已有 3 处），归血缘那条线自行收口，本刀一个字符都没碰它。扫描 227 个 `.rs`。
- 期间修掉的两处真问题：`plan_spans` 的 `match` 因新增枚举臂不穷尽（补 `Syntect` 臂）；
  `find_syntax_by_token` 是**整串**匹配（不会把 `config.toml` 拆成扩展名），改为分层查找后才通。

**⑤ 未做**

- 真机目视：`.toml` 打开后的实际观感（自动档是默认兜底，最容易撞见）、状态栏语言段显示「自动（按扩展名）」的宽度是否合适。
- 64 KiB 以上自动档不上色（要上色得接后台解析，另一个量级）；`auto` 档不持久化到 `DocMeta`（沿用"语言默认按扩展名"的口径）。
- 用户自丢 `.sublime-syntax`（`SyntaxSetBuilder::add_from_folder`）：未做，属语法资产分发。

### 12.17 不可见字符逐档重做 + 缩进宽度可自定义（2026-12-03）

**用户口径**（原话）：①「不可见面板的行粒度：按上面那张 10 行的"字符名"表，即可，常见的复制不可见字符
因该都可以看到了，另外 最好有个定位搜索，和开启全部和隐藏全部的按钮」；②上一条同批需求的
「状态栏『缩进』的缩进宽度要可自定义」；③过程反复强调「这些设计之前已经说了好多次了」——
即"两个整体开关"被判不合格，粒度必须到**每个字符类一行**。

**① 十行 = 一行空白 + 八档隐藏字符（不是九档）**

内核 0.10.0 里空格与制表符**共用一个布尔**（`vendor/gpui-base/src/input/base/state.rs:587`
`show_whitespaces: bool`；`element.rs:1998` 一处 `if !state.show_whitespaces { return None; }`，
`:2040` 一次性建 `WhitespaceIndicators { space, tab }`）。不动 vendor 就拆不开，所以面板上它们是
**一行「空格 / 制表符」**（用户 `interaction_ask` 明确选"合并为一行"），其余八档逐行独立。

| 档 | 码位 | 面板文案 |
|---|---|---|
| `NoBreakSpace` | U+00A0 | 不换行空格 |
| `IdeographicSpace` | U+3000 | 全角空格 |
| `OtherSpace` | U+1680 / U+2000–200A / U+202F / U+205F | 其他 Unicode 空格 |
| `ZeroWidthSpace` | U+200B | 零宽空格 |
| `ZeroWidthJoiner` | U+200C / U+200D / U+2060 | 零宽连接符 |
| `Bom` | U+FEFF | 字节序标记（BOM） |
| `Bidi` | U+202A–202E / U+2066–2069 | 双向控制符 |
| `Control` | C0（除 `\t\n\r`）/ DEL / C1 | 控制字符 |

**② 落点**

| 层 | 文件 | 内容 |
|---|---|---|
| 纯判据 | `model/src/hidden.rs`（整篇重写） | `HiddenKind`（8 档：`COUNT` / `ALL` / `index` / `bit` / `name` / `code` / `id`）+ `HiddenSet` 位集（`EMPTY` / `ALL` / `from_bits` / `bits` / `is_all` / `count` / `set` / `toggle` / `set_all` / `clear` / `iter`）+ `kind_of` / `is_hidden` / `ranges_of(text,set)` / `hidden_ranges`（= ALL 兼容旧读口）/ `counts(text) -> [usize;8]`（一次扫描出八个数，不逐档扫八遍）。10 条单测（原 6 条 + 分档 / 按集过滤 / 计数合计 / 位集边界） |
| 正文 | `ui/src/body/mod.rs` | `hidden_set: HiddenSet`（唯一权威）；`set_hidden_set(set, cx)`（集空 → `clear` 内核集合，非空 → 懒建 + 刷区间）；`hidden_counts` / `first_hidden(kind)`；`refresh_invisible` 走 `ranges_of(text, set)`；三处（`InputEvent::Change` / `set_text` / `replace_text`）仍重算 |
| 视图 | `ui/src/panel/view/invisibles.rs` | `set_hidden_kind(kind,on)` / `set_all_hidden(on)`（只动八档，空白那行是另一个开关）/ `hidden_counts` / `locate_hidden(kind) -> bool`（选中第一处；**不做**下一处循环——那要再记游标，用户没提） |
| 状态栏 | `ui/src/chrome/status_bar.rs` | `Invisibles { whitespace: bool, hidden: HiddenSet }`；`label()` 六态（`不可见` / `· 空白` / `· 隐藏` / `· 全部` / `· 隐藏 n/8` / `· 空白 + 隐藏 n/8`）。文案只给 a11y 与测试读，**表面是一枚图标**（`IconName::Eye` 有任一项开着 / `EyeOff` 全关） |
| 弹层 | `ui/src/chrome/invisibles_panel.rs`（新） | 标题 + 一句说明 + 定位输入框 + 结果提示 + `Separator` + 九行（`Switch` 逐行）+ 底部「全部开启 / 全部关闭」（这两钮**连空白那行一起**开/关，语义是"全都标出来 / 全都别标"；逐行开关只影响自己那行） |。定位接受三种输入：单个不可见字符（`kind_of`）、类名、码位文本（`U+200B`） |
| 触发器 | `ui/src/chrome/status_popup.rs` | 新增 `panel_trigger_button(id, trigger, open, on_open_change, content)`：与 `panel_trigger` 同锚同开合，只是按钮表面由调用方给（图标入口） |

**③ 缩进宽度可自定义（同批需求，一并落）**

`PopupMenu` 摆不下输入框，所以缩进从"菜单"改成同一锚的受控面板（`ui/src/chrome/indent_panel.rs`，
新；`StatusPopup::Indent`）：

- 形式：`空格` / `制表符` 两钮（当前项 `Primary`）；
- 宽度：`Input`（预填当前值，回车或「应用」生效）+ 快捷 `2 / 4 / 6 / 8`；合法区间 **1–16**，
  越界/非数字就地给一行原因（`parse_width` 是唯一判据，`EditorView::apply_indent_width` 是唯一落点）；
- 「从内容检测缩进」/「转换为空格」/「转换为制表符」三条照旧走 `detect_indent` / `convert_indent`。
- 旧 `INDENT_SIZES = [2,4,6,8]` 与 `render_indent` 删除；`status_pickers.rs` 只剩行尾 / 编码 / 光标数三段。

**④ 一处结构让步（门禁 ⑦ 逼出来的）**：`panel/view/mod.rs` 在 HEAD 就正好 1200 行（硬拦是 `>1200`），
三个输入型浮层的实体字段再加就把墙捅破，所以把 `goto_form` / `invisibles_form` / `indent_form`
收成一个 `status_panels::PopupForms` 字段——净增 0 行，`mod.rs` 仍是 1200。
下一次往这个文件加任何东西之前，必须先拆一块出去。

**⑤ 验证**

- `cargo check -p rds-editor-ui -j 1` → 0 error / 0 warning；`cargo test -p rds-editor-model -p rds-editor-ui -j 1 --no-fail-fast`
  → **全绿**（`tests/invisibles.rs` 3 条重写：六态文案 / 逐档进内核（只开 ZWSP 时 `[1..4]`，再开 NBSP 变
  `[1..4, 4..6]`）/ 定位命中与未命中 / 全部开启与关闭互不干扰（空白那行不跟着关）/ `set_text` 后区间重算；
  `tests/status_panels.rs` 新增 `indent_width_takes_any_number_in_range`，并把 `editor-invisibles` 并入
  "点开 → `status_popup == Some(..)` → 再点收起"的循环）。
- `tools/editor-gates.ps1` → **8/8 PASS**（231 个 `.rs`）。为此给 `status_bar.rs` 补 `// 不拆理由:`
  （它 500 行出头，属"500–1200 需双注释"那档）。

**⑥ 未做 / 已知边界**

- 九行开关**不随会话持久化**（沿用旧栈裁决：显示偏好不落盘、不进撤销栈）；
- 真机目视未做（headless 点不开锚定层）：图标宽高、九行在 22rem 里的排布、明暗主题下的观感；
- 内核没有 replacement 字形能力（`RangeDecorationStyle` 只有 `Fill` / `Frame`），所以隐藏字符是
  **填充标注**而不是替换成 `·`——能力边界在内核。

### 12.18 不可见字符二修：换行符成行 / 筛类名 / ¶ 图标（2026-12-04）

**用户口径**（原话）：「定位指的是 类名，不涉及到文档，现在也可以不用往下做了，另外怎么都是空格什么
其他的符号不支持吗？如换行符，图标换一个合适的」。

**① 「换行符」补成一档（[`HiddenKind::LineBreak`]，九档 → 十行）**

内核只 shape 空格 `•` 与制表符 `→`（`layout_whitespace_indicators` 只建
`WhitespaceIndicators { space, tab }`），换行**没有任何原生指示符**。但内核的区间装饰对行尾 `\n`
会给一格宽（`layout_range_corners`：`if newline { shaped.width + space_width }`），所以这一档用我们
自己的 `Fill` 标注就能看见——行尾一小块，等于"这里有换行"。

- `model/src/hidden.rs`：`HiddenKind` 加 `LineBreak` 置首位（`COUNT` 8 → 9），`kind_of` 把
  `\n` / `\r` 归它；`Control` 仍排除 `\t\n\r`，`\t` 仍归内核（一个 `show_whitespaces` 布尔管空格 + 制表符）。
- 区间：`\n` 一个字节 → 行尾一格；CRLF 会出两段（`\r` 那段画不出宽度，无害）。
- 面板行数 = **10**（1 行空白 + 9 档），与用户那张 10 行表对齐。

**② 「定位」改成「按类名筛选」**

用户明确「不涉及到文档」+「现在也可以不用往下做了」，所以删掉"选中第一处"的定位通道：

- 删 `EditorView::locate_hidden` / `EditorBody::first_hidden`（它们只服务那一处，留着就是死码）。
- 纯判据进模型：`HiddenKind::matches_query(query)`——类名 / 码位 / 稳定键三处做忽略大小写的子串匹配，
  空串全中（`model/src/hidden.rs`，带单测）。筛的是**类**，不是文档，所以不进正文、不改选区。
- 面板（`chrome/invisibles_panel.rs`）订阅 `InputEvent::Change` 后 `cx.notify()`，逐帧按输入过滤行；
  空格那行不是 `HiddenKind`，用同一套 `hit(query, &[...])` 参与筛选；零命中时给一行危险色提示。
  顶部提示语明写「按类名筛行」，避免再被读成"在文档里找"。

**③ 图标换成 `¶`（`IconName::Pilcrow`）**

`Eye` / `EyeOff` 表达的是"显示与否"，与"编辑标记"不是一件事；Word / VSCode 的同一功能都用 ¶。
现在固定用 `Pilcrow`，开着时 `.selected(true)`（ghost 变体上底色）+ `.toggled(true)`（a11y），
不再靠换字形表达状态。`Selectable` 需显式导入（`gpui_kit::component::Selectable as _`，
`use gpui_kit::*` 里没有它）。

**④ 状态栏文案跟着改词**：`隐藏 n/8` → `已标 n/9`，`空白 + 隐藏` → `空白 + 已标`，
`空白 + 全部` 单独一态（十档量级下"全部"同时含空白与九档）。文案只做 tooltip / a11y / 测试读口。

**⑤ 验证**

- `cargo test -p rds-editor-model -j 1` → **24 个 test 目标全绿**（`hidden` 12 条，含新增
  `line_breaks_are_their_own_row` / `query_matches_name_code_and_id_but_not_the_document`）。
- `cargo check -p rds-editor-model -p rds-editor-ui --tests -j 1` → 修掉本轮唯一报错
  （`Button::selected` 缺 `Selectable`）后，`rds-editor-ui` 只剩 **1 处**报错且不在本轮文件：
  `chrome/sql_lineage_graph.rs:253` 的 `LineageKind::ResultSet` 未覆盖——并行会话把
  `model/src/sql_panel.rs` 加了新变体（`feat(sql): 表级血缘与语句清单`，`93c1fb62` 之后的工作树改动），
  UI 侧匹配还没跟上。按并行纪律**不碰他们的文件**，等其收口后复跑。

**⑥ 未做 / 已知边界**

- 上述 `rds-editor-ui` 全量 `check` / `test` 被并行会话的半成品挡住，本轮只验到"模型全绿 + UI 除那一处
  外无错"；`tests/invisibles.rs` 的新断言（换行档进内核 `[1..2]`）尚未真正执行过。
- 换行符的观感（行尾一格块的大小 / 颜色与诊断波浪线是否打架）未真机目视。
- 十行仍不随会话持久化；筛选串不记忆（关掉面板即清空）。

### 12.19 链路核查 + P0-a：文档方言进着色器（2026-12-04）

用户提问：「文件语言，模式，渲染器等是否通畅了」。本轮先只读核查三轴（语言 / 模式 / 渲染），
把结论落成下表，再修掉唯一"写进文档却一直没接"的那一段（P0-a）。

**① 三轴现状（逐段实证，不含推测）**

| 段 | 现状 | 证据 |
|---|---|---|
| 扩展名 / 便携层 → 语言档案 | 通 | `registry::by_path`（查不到返回 `None`）+ 宿主 `by_path_or_auto`（认不出落 `AUTO` → syntect）；`DocMeta.language` 优先于扩展名 |
| 语言档案 → 外壳（`Mode`） | 双向独立，符合设计 | `Mode::shape()` 只派生 `Shape`（`Single`/`Split`/`Cells`），不改 `highlight`；`set_language` / `set_mode` 是两条轴（`panel/mod.rs:383`、`panel/view/mod.rs:312`） |
| 语言档案 → 着色方案 | 通 | `highlighter_factory(plan, fold, name)`（`body/mod.rs`）：`Sql` 走自研词法、`TreeSitter` 走上游、`Syntect` 按文档名查语法、`None` 卸工厂 |
| **文档方言 → 词法方言** | **本轮前不通，已修** | 见 ② |
| SQL 的 LSP | 仍 `Off` | `SQL_PROFILE.lsp = LspPolicy::Off`（`registry.rs`，D11 口径"v1 不引 SQL 专用语言服务"），与用户口径「LSP = 内置引擎」不一致；要落得先加 `LspPolicy::Builtin` 档 |
| 分析模式 = Jupyter | 只有外壳 | `Mode::Analysis → Shape::Cells`；无 kernel 协议、无逐格执行 / 输出流，`CellSpec.lang` 只进卡片文字 |

**② P0-a 的成因与修法**

成因：`SQL_PROFILE.highlight` 恒为 `Sql { dialect: "generic" }`，而 `EditorBody::plan()` 直接读
`profile.highlight`；`set_dialect` 只改状态栏文案与解析口径（宿主侧），**没有任何一条路把文档方言送进着色器**。
于是"选 MySQL / 打开一份 MySQL 连接的文档"时，`# 行注释`、反引号标识符都不按 MySQL 走。

修法（三处，均为唯一落点）：

1. **载荷从字符串变枚举**：新增 `model/src/lang/dialect.rs::SqlDialect{Generic, MySql, Sqlite}` +
   `from_slug(&str)`（唯一映射表：`mysql|mariadb|tidb` → MySql，`sqlite|duckdb` → Sqlite，其余 Generic），
   `HighlightPlan::Sql { dialect: SqlDialect }`；同时删掉 ui 侧同形的 `Dialect` + `from_name(&str)`
   （那份等于把"slug 怎么落词法档"写了两遍）。`HighlightPlan::with_sql_dialect(d)` 让档案只当默认值。
2. **正文存两份状态**：`EditorBody` 加 `plan: HighlightPlan`（生效方案）与 `sql_dialect: SqlDialect`
   （文档口径）；`plan()` 改读字段；新增 `set_sql_dialect(d, cx)` —— 当前档案是 SQL 档时重装着色器
   （`install_highlighter` 会清旧实例，词法缓存不残留），非 SQL 档只记下口径、等切回 SQL 时由
   `set_profile` 经 `with_sql_dialect` 带上。
3. **视图三处落点**：`with_dialect(dialect, cx)`（打开初值，**不** emit `DialectChanged`，仍不冒充用户选择）、
   `set_dialect`（用户换方言 / 宿主导入）、`clear_dialect`（切走 SQL：显示收起，着色回 `Generic`）。
   `editor_gateway` 的 `.with_dialect(dialect.clone(), view_cx)` 跟着改签名。

**③ 验证**

- `cargo check -p rds-editor-model -p rds-editor-ui --tests -j 1` → 0 error / 0 warning；
  `cargo check -p rds-app -j 1` → 0 error / 0 warning。
- `cargo test -p rds-editor-model -p rds-editor-ui -j 1 --no-fail-fast` → **56 个 test 目标全绿、0 failed**
  （新增：模型 2 条 slug/flavor 断言；UI `the_document_dialect_reaches_the_highlighter`——Opening 即按文档
  方言定档、换 MySQL 后 `body.plan() == Sql{MySql}`、`plan_spans` 里 `#` 是 `Comment`，且同一段文本在
  `Generic` 下不是注释，作为反证）。
- `tools/editor-gates.ps1` → **8/8 全 PASS**（扫描 232 个 `.rs`；⑦ 上一轮那两处 500+ 行缺双注释头已由
  并行会话补齐）。

**④ 未通 / 未做（不掩盖）**

- SQL 的 `LspPolicy::Off` 仍是现状；`LspPolicy::Builtin` 档未建（诊断 / 函数手册走内置源，与 LSP 无关）。
- 分析模式仍无 kernel 协议；逐格着色未做（`CellSpec.lang` 只进卡片）。
- >1 MB 的 SQL 降级 `tree-sitter-sql`：那条路不吃 `SqlDialect`（grammar 只有一份），大文件 Multi-DB 写法
  仍按 grammar 的通用规则上色——能力边界在 grammar，不在本层。
- 真机目视未做（`#` 注释在 MySQL 档下的实际颜色与主题映射、反引号标识符的类名）。


