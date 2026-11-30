# 编辑器 M7 遗留清单（合并 main 前记录）

- 记录时间：2026-12-01
- 分支 / HEAD：`feat/editor-refactor` @ `7cd029bd`（记录时）
- 复核：2026-12-01，`main` @ `016c163c`（已合入，见 §9）
- 目标：把 M7 已完成的全部改动合入 `main`，把**未完成部分**原样记录在此，供合并后从整个项目视角复核。

## 0 结论

1. 这些遗留**不阻塞合并**：全部表现为「入口存在、请求交回上层后无人消费」或「能力尚未接线」，编译、单测、门禁均通过（见 §8 的实测数字）。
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

## 2 结果区执行类：17 条里 9 条已接，8 条挂起

已接：Export / LoadReferences / OpenReferenceTarget / GoPage / GoRow / SaveValue / OpenValueExternally / OpenResultPanelSettings / PushdownFilter。

挂起的 8 条（当前行为一律是 `Plan::Unrouted` 交回，上层 catch-all 也交回 → 点击后无可见效果）：

| 请求 | 卡点（附位置） |
|---|---|
| `FetchMore` / `FetchAll` / `AskFetchAll` | `Placement::Append`（`crates/editor/model/src/result.rs:369`，"接在选中那份后面（取下一段）"）**已为分段取数预留**；真正缺的是**请求载荷**——下一段的 offset/limit 不在 `ExecRequest` 里（`crates/editor/model/src/contract/exec.rs`） |
| `CountRows` | 需要一条「取回执、但不落结果槽、只读首格数字」的通道。`Placement::NoSet` 的语义是「不占槽」，但回执仍会被判成网格/卡片，没有「只读一格」的路径 |
| `RunGroupingQuery` | 缺 `Placement` 的分组档（旧 `ResultPlacement::Grouping` 语义是「不入槽位、由回执泵直接写面板分组网格」）；面板侧亦无 `group_query` / `group_key_names` 公开 API |
| `AnalysisCustom` | 旧实现要开自定义分析对话框（`request_custom_analysis_via_window`），新栈无此窗 |
| `RequestInsightColumn` | **已定：本版不提供**（不是遗漏，见 §9）。`set_insight_available(false)` 在两处显式调用（`crates/app/src/editor_result_view.rs:206`、`:562`），`crates/workbench/src/view/lifecycle.rs:104` 注释写明「「洞察此列」显式 `insight_available: false`（本版不提供）」，测试 `crates/app/tests/editor_result_view.rs:127` 断言 `!insight_available`。接它等于推翻既有产品决定，不在遗留范围内 |
| `LocateError` | 新栈无「执行错误点位」承载（旧 `apply_error_marks` 是三源合一 + `jump_to_error_site` = `set_selected_range` + `focus`） |

**已接但有一处形状差异**（`7cd029bd` 已写在代码注释里）：`ExecRequest` 无下发载荷，新结果条目的 `pushdown` 仍为 `None`，刷新会重跑「已包一层 `rds_filtered`」的语句——功能对、形状多一层。

## 3 结果集模块（按用户口径暂缓）

- **7-6 列类型化编辑器**：范围已收窄为**仅 SQL 结果集**（对齐 DBeaver）。非结果集表格（流输出 / 富输出 / 脚本输出 / CSV 预览 / 表数据浏览）一律 `editable = false`，只提供读、排序、筛选（台账 2026-11-29 记有用户原话）。
- **7-7 结果会话恢复**：未开工。
- **F-1 结果集即时换样式**：**已落地**（`016c163c`，2026-12-01）。新增 `ResultStylePort` 接缝 + `EditorResultHost::reapply_result_style` + 工作台 `on_settings_changed` 调用，行为测试 `crates/app/tests/editor_result_style.rs`（改设置不重开文档，已上屏面板读到新值）。
  - 复核提醒：`git grep -E "apply_result_style|result_style" -- crates` 的 12 个命中是 `workbench_shell::result_style::*` **类型模块**（`ColumnHeaderExtra` / `TypeStylePrefs` / `NumberFormatPref` 等偏好枚举），不是入口函数；按命中数判断「是否落地」会误判，必须看有没有「重读并重绘已上屏面板」的调用点。

## 4 工具栏 F-4：被前置阻塞，不能单独做

- 新面板工具栏渲染的是 `editor_model::command::placed(Place::Toolbar)` 的 **10 条文档命令**（`crates/editor/ui/src/panel/view.rs:632` → `chrome/toolbar.rs::build`）。
- `ToolbarLayout` 管的 `ToolbarItemId` **12 项是旧库 SQL 执行簇**（`crates/editor/model/src/toolbar.rs:16-41`），两套 id 空间交集只有 `execute` / `format`。
- 12 项里 **9 项此刻没有任何实现方**：`ExecNewSet` / `ExecCurrent` / `ExecSelection` / `ExecBatch` / `Explain` / `Translate` / `Template` / `TxAutoCommit` / `History` —— 命令表没有、dispatch 没有 tag、渲染没有按钮。
- 结论：F-4 = 先补 9 条命令 + 动作契约，再让渲染消费 `ToolbarLayout`。单独做渲染消费会产出一排空壳按钮。

## 5 契约缺口（跨项的共性问题）

| 缺口 | 位置 |
|---|---|
| `ExecRequest` 无下发载荷（filter / segment offset / grouping） | `crates/editor/model/src/contract/exec.rs` |
| `ExecMeta` 无错误点位（`LocateError` 依赖它） | `crates/editor/model/src/result.rs:385` |
| kernel 会话容器未落地（分析模式 / 变量浏览器依赖它） | 台账 2026-11-28 记「必经拍板项」 |
| `Placement` 缺分组档 | `crates/editor/model/src/result.rs:362`（现为 Replace / NewSet / Append / NoSet） |

## 6 合并后需复核的项（可能已被主分支或其他分支的功能覆盖）

合并后按下列方式逐条核，**不要**直接沿用本清单的结论：

| 待核项 | 复核方式 |
|---|---|
| 结果区其余 8 条是否已有人在别处接上 | `git grep -n "PushdownFilter\|RunGroupingQuery\|RequestInsightColumn\|LocateError\|CountRows" -- crates/result_panel crates/app crates/editor` |
| 工具栏 12 项是否已有命令 | `git grep -n "ExecNewSet\|ExecAll\|TxAutoCommit" -- crates/editor/model/src/command.rs crates/editor/ui/src` |
| F-1 结果样式是否已落地 | `git grep -n -E "apply_result_style\|result_style" -- crates` |
| 列类型化编辑器进度 | `git grep -n "editable" -- crates/result_panel/src` |
| 分段取数载荷是否已进契约 | `git grep -n "segment\|offset\|limit" -- crates/editor/model/src/contract/exec.rs` |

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

合并为 fast-forward，不引入新代码，因此合并后 `main` 的代码状态即上表所验证的状态；全仓 `--workspace --tests` 尚未在本分支跑过，作为合并后的待办（注意本机内存/D 盘余量限制）。

## 9 合入 main 后的复核实测（2026-12-01，`main` @ `016c163c`）

按 §6 的五条 grep 在**当前 main** 上重跑，结论如下（不沿用记录时的判断）：

| 待核项 | 实测 | 结论 |
|---|---|---|
| 结果区 8 条是否已有人在别处接上 | 命中只有「请求枚举定义 + 面板发送点 + app catch-all 注释」三类（`crates/result_panel/src/ports.rs:217/242/290/294/301/309/337/569`、`crates/app/src/editor_result_actions.rs:885-889`、`crates/result_panel/src/panel/{render,tabs,events,dialog}.rs`） | **仍未接线**；其中 `CloseFetchAllConfirm` 已在宿主落地（`editor_result_actions.rs:437`），`FetchAll` 本体仍交回 |
| 工具栏 9 条命令是否已有 | `crates/editor/model/src/command.rs` 与 `crates/editor/ui/src` **零命中** | 仍未补，F-4 仍被前置阻塞 |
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
- 其余项（`CountRows` / `RunGroupingQuery` / `AnalysisCustom` / F-4 工具栏 / 7-6 / 7-7）与该线不共享文件，可独立开刀。

处置节奏按用户口径：**开分支 → 一刀一验证一提交 → 删分支**。合入方式用 fast-forward（`git push . <sha>:refs/heads/main`）或 `--no-ff`，每次推送后核对 `main == origin/main`。
