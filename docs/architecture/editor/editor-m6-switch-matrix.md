# 编辑器重构 M6 切换矩阵（实证盘点）

> 盘点基线：`feat/editor-refactor` @ `a3e1d382`（2026-11-29）
> 方法：`git grep` 全量计数 + 逐行归类；每条结论都附可复核的位置，没有"大概"。

## 0. 结论先说

M6 不是"改几行 `use`"。旧 crate `rds-editor`（`crates/editor/src`）在工作台里还有
**src 83 行 / 15 文件、tests 61 行 / 9 文件**，在 `crates/app` 里还有 **3 处真实代码引用**。
它们分属五类，只有两类能机械替换；真正的工作量集中在两类：

1. **打开 / 关闭 / 身份（37 行）**——换接缝（`open_file` / `mount` / `close` / `save_as`），
   这批接缝方法 M5 已全部备好，属于"换调用方"。
2. **17 个 `attach`（`lifecycle.rs:102-183`）**——旧 crate 的 services 挂进旧 `EditorShared`。
   新栈把同一批能力做成了**端口 + services**（M2/M3 的产出），**数据/服务层基本齐**，
   缺的是 **UI/交互件**（见 §3）。

所以"删旧 crate"的真实代价可以用一张表说清：**若干项用户可见能力会暂时消失**，
而不是"编辑器整个没功能"。

**补记（M6a-1 施工时发现，上一版盘点漏掉的一项）**：新栈面板 `EditorView::render` 只有
工具栏 / 正文 / 状态栏三段，`editor_ui::results` 只有**数据翻译**（`adapt`）与 diff 模型，
**没有结果区**（文件头自述"结果网格的绘制归 M5/结果集面板"）。旧面板的执行结果展示
（底部结果面板 + 网格 + 行数/耗时）在新栈没有对应物——这是 M6 的**硬缺口**：
外壳接上 `run.execute` 之后，查出来的结果无处可看。见 §3 第 8 项。

**成本实测（M6a-2 之后）**：结果区不是"给 `EditorView` 加一段"，也不是小切片——

- `result_panel` 依赖 `workbench_shell`，`editor_ui` 门禁只准 `editor_model`+`gpui-kit`，
  所以结果区只能由**宿主**把 `EditorView` 与 `ResultPanel` 上下组合（接缝 `panel(key)`
  返回复合元素），与旧 `EditorHostPanel` 同构，只是组合点从旧面板移到 `app`。
- `ResultPanel::new(window, cx, queue)` 只收动作队列，但要能看/能用得再搬
  3 个网格（主 / 对比 / 分组页）、`set_grids`、settings 十余项（列头附加、类型样式、
  右栏宽度、段大小、统计项、分组排序、右栏页签、状态栏命令显隐、选中统计、筛选条显隐）、
  动作泵（渲染期 `push` / 事件路径 `drain` 分派）、结果同步（`ResultStore` → 网格）。
  旧 `view/host` 12 个文件共 **6,367 行**（`construct.rs` 803、`render.rs` 903、
  `mod.rs` 717、`session.rs` 793、`notebook.rs` 1157 …），其中编辑器本体已在新栈、
  结果区编排与动作泵仍在这里。

结论：结果区是**阶段级**工作量（独立切片组），不是 M6a 的两三个小步。

**对齐口径（2026-11-29 用户定，按此执行）**：

| 档 | 适用 | 要求 |
|---|---|---|
| **完整档（DBeaver 对齐）** | 只有**编辑器 SQL 模式**（`DocSpec::single(LangId("sql"))`，单篇 SQL 脚本） | **必须一次到位**：标签条 / 工具栏 / 状态行段 / settings 十余项 / 对比 / 分组页 / 筛选 / 列操作 / 导出 / 右键菜单 / 动作泵全量；不接受"先最小档再补"的半套 |
| **基础档** | 非 SQL 模式：通用文本、`.rdsnote` 单元格、流 / 富输出结果 | 只保证"看到结果"（网格可滚 + 错误卡 + 文本卡 / 富输出卡），**不**做 DBeaver 那些细节 |
| **只读档（2026-11-29 追加）** | 非结果集表格：流输出 / 富输出 / 脚本输出 / CSV 预览 / 表数据浏览 | 只提供**读、排序、筛选**三项常规操作；`editable=false`，不提供字段写入、行插入/复制/删除、变更集提交/回滚。写入能力只留在**SQL 结果集**（拆五刀：3-6-2 编辑本地层 / 3-6-3 主键探测 / 3-6-4 提交写库 / 3-6-5 重置格与撤销重做 / 3-6-6 行增删复制；**五刀全落**）。**现状（3-6-1 后）：三项都在**——读 = 只读网格可滚 / 可选中 / 可拖列宽；排序 = 列头左键排序图标三态（升 → 降 → 清）本地 `apply_sort`，列头菜单「按「X」升 / 降序」同样走 `apply_sort`（重排视图行序）；筛选 = 列头菜单「按值筛选此列 / 清除」走本地 `set_column_filter`（按列包含匹配，与全局词、查找栏三层取交集）。两者都只改视图行序、不碰数据、不发起执行（非结果集表格没有源库可重查） |

这条口径把 §5 的切片形状也改了：3-3/3-4 不能"先最小再补"，只能按模式分两条路径；
SQL 模式的完整档一次搬完，非 SQL 模式走卡片，二者互不阻塞。

**再补一条更硬的约束（读旧投影实现后）**：`view/host/results/grid.rs` 组装 `ResultSyncInput`
时直接读旧 `EditorShared`——`results()` 的 `ResultStore`（按文档分槽的结果集）、
`history()` / `row_history()` 的撤销栈、书签、绑定连接、通道状态，一个投影里 **25+ 个字段**。
所以结果区不是"独立 UI 接一下"，它和缺口 2（洞察依赖 `EditorShared`）、缺口 3（结果持久化）
是**同一块结果域**。正确顺序是：

1. 先把结果域服务从旧 `EditorShared` 解耦（`ResultStore` 按文档持有 + 撤销栈 + 书签读口）；
2. 再把投影（`ResultSyncInput`）与面板组合搬进 `app`；
3. 最后才接 `run.execute` 的实时回执。

这决定了 M6a 必须开一个独立阶段（下称 **M6a-3 结果域**），期间**不切用户入口**——
否则用户会拿到一个"能写能存、查了看不到结果"的编辑器，比现状差。

**第三个缺口（回执信封）**：新栈 `model::result::Envelope{document, handle, elapsed_ms, outcome}`
只有 4 个字段，`Outcome::Table(TableData)` 只带 columns / rows / truncated。旧
`exec::notes::ExecOutcome` 有 11 个：`connection` / `channel` / `sql` / `placement` /
`transaction` / `analysis` / `lineage` / `pushdown` / `result`（其内还有 `affected_rows` /
`has_more` / `elapsed_ms` / `truncated`）。结果区要用的**连接、通道、SQL、影响行数、
还有下一段**在新栈回执里全都没有——所以 M6a-3 的第一块不是 UI，是**把回执信封补到能喂
结果区**。

### M6a-3 切片序列（按"只 SQL 模式对齐 DBeaver、且一次到位"重排）

| 切片 | 内容 | 判据 |
|---|---|---|
| M6a-3-1 ✅ | `Envelope` 增 `ExecMeta`（sql / connection / channel / placement / affected_rows / has_more） | 契约测试绿、既有 205 条不回归（`e1e71674`） |
| M6a-3-2 ✅ | `Envelope → ResultEntry` 纯转换（表 / 失败 / 非表形态 / 落位） | 四形态各有断言（`e28c482f`） |
| M6a-3-3 ✅ | `app` 持 `ResultStore`（按文档分槽）+ 回执写入（`entry_of` + `placement_of` → `push`） | 真跑一条查询后 `store.active()` 有条目（`47e5c5fe` + `8a5cfb63`） |
| M6a-3-4a ✅ | **非 SQL 基础档**：`EditorOutputHost` 把 `EditorView` + 下半栏（`v_resizable`）组合；回执按「最后一次是表格 / 卡片」两路投影——表格走只读网格（`ResultGridDelegate`，`editable=false` / 无 `has_more` / 无洞察，可滚、可选中、可拖列宽），流 / 富输出 / 提示 / 取消 / 错误走文本卡（复用 `editor_ui::notebook::render_output` 的展示口径，不另立一套）；存储扩 `Captured`（非表格回执留存且**不抹结果槽**）+ `Latest`（决定当前样子）；泵按宿主类型双登记（SQL → 结果宿主 / 非 SQL → 输出宿主）；网关按档分叉（SQL 单篇 → 结果宿主、非 SQL 且可运行/单元 → 输出宿主、纯文本 → 无下半栏） | 10 条输出用例（没跑过不占分栏 / 流带 `err│` 前缀 / 空流 `（无输出）` / 表格进只读网格且行数 1 / 失败 `[错误] …` danger / 取消 `[已取消]` 非失败 / 富输出 `[text/plain] 文本 2 字符` / 最新回执决定网格或卡片 / 无宿主照样落卡片）；网关 3 条分档用例；泵用例改断言 `captured`；排序 / 筛选 hook 由 3-6-1 补齐（见下行） |
| M6a-3-6-1 ✅ | **只读档专项**：`EditorOutputHost` 装 `set_sort_down_hook` / `set_column_filter_hook`，落点都在**本地**——排序 = 列名 → `columns()` 查数据列下标 → `apply_sort`（只重排视图行序，数据不动、不发起执行；列名查不到保持原样）；筛选 = `set_column_filter`（按列包含匹配收窄视图行，空串 = 清除）。钩子用 `WeakEntity` 回写宿主（宿主持有网格，强引用成环，与 `ExecPump::register_plain` 同因）；`sort_by_column` / `filter_column` 即钩子体，测试直接调。顺带对齐 DBeaver `OrderByAttributeAction:34-36`：升 / 降序文案去掉自造的「（下发源库）」（只读档走本地重排，写死执行路径会说谎） | 3 条输出用例（两条钩子装配 / 升序后 `visible_rows` 真变 `3,1,2`→`1,2,3` 且基准行数仍 3 / 按 name 筛选收窄到 1 行且空值清除回原序）+ result_panel 514 条文案断言同步；**反证两条**：摘 `apply_sort` → 排序用例红、摘 `set_column_filter` → 筛选用例红，均还原后绿（`aa373e60`） |
| M6a-3-6-2 ✅ | **结果格编辑本地层**：判据迁新栈（`crates/app/src/editor_result_edit.rs`：`EditInputs` + `EditGate` 五闸——通道 / 项目锁 / 文档只读 / 无行定位 / 列越界）+ 主网格装 `set_commit_edit_hook` / `set_commit_local_edit_hook`（钩子只动 `Rc<RefCell>` 不 update 实体，避免与 delegate 的 `commit_edit` 重入）+ `sync_input` 真投影 `editable` / `dirty` / `conflict` / `pending_changes` / `can_undo` / `can_redo`（此前硬编码 false / 0）。**不含写库**：点「提交」的 UPDATE 下发是 3-6-4。归属结论：编辑表现层 / 变更集 / 撤销栈 / UPDATE 文本生成**全在 `result_panel`**（`grid/edit.rs` / `changes.rs` / `store` 槽），宿主只补判据与接线——把行编辑整块划进 M7-6 是划宽了 | app 184 passed / 18 套（判据 6 条 lib 单测 + 编辑域 4 条投影：有主键可编辑 / 无主键只读 / 加速档与项目锁与查看态只读 / 脏格与撤销栈）；门禁 8/8（166 文件）；**反证**：`editable` 换常量 `false` → 有主键用例红、其余 3 绿；**真实条目仍只读**——`ResultEntry.key_columns` 至今无填充点（主键探测 = 3-6-3）（`a52a0e71`） |
| M6a-3-6-3 ✅ | **行定位键探测**：判据签名由 `Option<&[String]>` 收成 `Option<&RowKey>`（口径照旧 `crates/editor/src/view/host/results/grid.rs:213-223` 的 `entry.row_key()`，键列只留结果里真有的列；复合键缺列退化成部分键仍算有键，回绝在写库编码层 `RowKey::indices`）；`probe_key_columns` = 词法 `FROM` 抽表 → 必须有来源连接 → 端口按 `ColumnInfo::primary_key` 过滤（三级任一不满足就不探，不拿唯一索引猜）；`ResultStore::set_key_columns` 只补缺不覆盖；宿主 `resync` 内补探、探到先回填再投影；网关用 `Ports::metadata` 装探针（`EditorAdapter::ports()`） | app 191 passed / 18 套；result-panel 515 passed；门禁 8/8（166 文件）；**反证两条**：抽掉 `key.is_none()` 闸 → lib 无键只读用例红；删 `set_key_columns` 回填 → 宿主回填用例红（`3532c38c`） |
| M6a-3-6-4 ✅ | **提交写库**：发送口径 = 复用 `Connection` 目标 + `Placement::NoSet`（不落槽；`placement_of` 改返 `Option`）；`EditorResultStore` 加 `CommitInFlight` + `begin_commit` / `record_commit`（成功逐格 committed、失败逐格 conflict、无在途登记不动变更集）；`PanelFacts.commit`（宿主算草稿）+ `CommitDraft` + `Plan::Commit` + 纯函数 `build_commit`；网关 `Plan::Commit` = 在途闸 → `run_on(NoSet)` → `begin_commit` → 排泵；`RollbackPending` 就地丢弃 Pending；判据补 `EditGate::ConnectionReadOnly` 并按旧 `read_only_flags` 口径装配（连接只读 = 项目只读，实证旧 connection 维无独立写入点） | app 198 passed / 18 套；result-panel 515 passed；门禁 8/8（166 文件）；**反证两条**：抽 `record` 的 `NoSet` 拦截 → 编辑域 2 条红；抽连接只读闸 → 1 条红（`93c14cd2`） |
| M6a-3-6-5 ✅ | **重置格 / 撤销 / 重做**：`editor_result_edit.rs` 新增三纯函数——`reset_cell`（组件列减行号槽 → `RowRef::Data`：行已标删则 `unmark_deleted`，否则 `changes.remove`；**不碰撤销栈**，对齐 DBeaver `resetCellValue`；`Local`/`ArrayChild` 静默）/ `undo_edit` / `redo_edit`（**组合语义**：格级 `EditHistory` 非空先走格级，栈空再走行级 `RowHistory`；行级四支 `InsertLocal`/`DuplicateLocal` → `remove_local`、`DeleteData` → `unmark_deleted`、`RemoveLocal` → 凭 `cells` 快照 `push_local`）；`sync_input` 的 `can_undo`/`can_redo` 改两栈取或（旧 `grid.rs:286-301` 同口径）；动作表加三条就地分支，`ResetCell` 用 delegate `reference_of` 把视图行翻译回 `RowRef`，撤销 / 重做收窄 `store` 借用后调纯函数、真有改动才 `resync`。**重做同向回放**（先格级、再行级；旧实现同口径，非跨栈 LIFO） | app 202 passed / 19 套（新增 4 条宿主级用例：清脏格 / 忽略行号槽 / 撤销先格级后行级且重做同向 / 空栈不动）；result-panel 515 passed；门禁 8/8（166 文件）；**反证两条**：抽行级回退 → `…row_stack:193` 红；不减行号槽 → `reset_cell_clears_the_dirty_cell:155` 红（`099988b3`） |
| M6a-3-6-6 ✅ | **行增删复制**（纯本地）：`insert_row`（末尾一条按列数铺空串的本地行 + 行级 `InsertLocal`，锚点只取 `Data(ix)`）/ `duplicate_row`（整行 / cells 快照 → 新本地行 + `DuplicateLocal`）/ `delete_row`（底层只 `mark_deleted`（已标删不重复入栈）+ `DeleteData`；本地行 `remove_local` 后凭快照入 `RemoveLocal`；数组子行不可删）/ `copy_row_values`（逐格改写现有行：`row_copy_changes` 算写哪几格 → 变更集 + 格级历史，本地行只写快照，已标删行不改值）；每个落盘动作都检查存储返回 `bool`，槽不存在就不推历史。四条请求在动作表就地落地，视图行经 `reference_of` 翻译，邻行复制源行 = 视图行 ±1 | app 207 passed / 19 套（新增 5 条：空行 + 行级栈一步 / 整行快照 / 只标删且撤销恢复 / 邻行复制写两格 / 无结果集静默）；result-panel 515 passed；门禁 8/8（166 文件）；**反证两条**：不落本地行 → `insert_row_appends…:274` 红；不标删 → `delete_row_marks…:299` 红（`7b3d46e6`） |
| M6a-3-4b-1 ✅ | SQL 结果区宿主组合骨架：`EditorView` + `ResultPanel` 上下 `v_resizable` 分栏、3 网格、`set_grids`、settings 十二项注入、`sync_input` 投影、高度回写 | 无结果不占位；落一条回执后同帧画出两块；面板动作分「落到 / 交回」两类（`34c3187b`） |
| M6a-3-4b-2a ✅ | 动作分派表：面板态 / 网格态 / 存储态 / 偏好落盘四路落地；补齐对比栏投影（`sync_compare_grid` + 并排三段语义） | 约 50 条请求真落到面板 / delegate / store / settings；执行类原样交回保参数（`81a16b1f`） |
| M6a-3-4b-2b-1 ✅ | 执行类接线第一批：宿主执行出口（`ExecSink` 收「请求 + 面板事实」、回执只带面板回写，出口不读宿主实体）+ 翻译层（刷新 → 原查询原位重跑、按条件重查 / 筛选设置应用 → `rewrite_with_where(_order)` 下发并摊到「执行SQL」、历史导航 → 目标状态重跑 + 位置回填、分析 / 引用行 → `NewSet`）+ 适配器 `run_on`（按条目记的连接提交，闸序与 `run_with` 同源） | 翻译层 19 条纯函数断言；网关 4 条端到端（刷新按条目连接 `Replace` 提交 / 空条件零提交 / 取下一段零提交 / 无结果零提交）；既有无结果不带 `NotSingle` 回归不改（`editor_adapter` 20 条全绿） |
| M6a-3-4b-2b-2 ⏳ | 执行类剩余 18 条：分段取数（取下一段 / 取全部 / 取全部确认）、计数、翻页 / 跳行、导出、错误位、分组重查、结果面板设置、洞察列、引用目标 + 存值 / 外部打开 | **按用户 2026-11-29 指令整体暂缓**（数据库核心设计调整还会改结果集模块，先做非结果集 `M6a-N`）。挂起原因不变：**卡在新契约**：`ExecTarget` 无 `Filtered/SortedDown/Segment`、`Placement` 无 `Grouping`、`ExecService` 无分段取数；洞察（缺口 2）/ 引用（缺端口）/ settings 动作（缺 app 侧落点）；**结果集行操作五刀已全落**（3-6-2 / 3-6-3 / 3-6-4 / 3-6-5 / 3-6-6），`CommitPending` / `RollbackPending` / `ResetCell` / `UndoAction` / `RedoAction` / `InsertRowBelow` / `DuplicateRow` / `DeleteRow` / `CopyRowValuesFrom` 不再在交回清单 |
| M6a-3-5-1 ✅ | 回执泵：`ExecPump`（执行通道 + 结果存储 + 文档→弱宿主登记）把 `Finished` 终态落库并通知宿主，`on_next_frame` 自续轮询 | 真 `ExecRuntime` + 假后端：表格入槽并通知 1 次；失败入槽；提示 / 流 / 取消不入结果槽但**留成 `Captured` 卡片**（3-4a 起 `Recorded::Output`，见该行）；无宿主也落库（`edaa2409`；3-4a 后登记表按宿主类型分派） |
| M6a-3-5-2a ✅ | 结果区宿主接管停靠面板：`EditorResultHost` 补齐 Dock 两层 trait（`EventEmitter<PanelEvent>` / `Focusable` / `BasePanel` / `ComponentPanel`），网关 `panel()` / `mount()` 优先交宿主、`close()` 摘除；通用文本仍挂裸 `EditorView` | SQL 文档有宿主且能挂进真 Dock；通用文本没有宿主、`panel()` 仍给得出工厂（`4adb663c`） |
| M6a-3-5-2b ✅ | 执行入口接线：`run.execute` / `run.execute-all` / `run.script` 三条 Host 命令 → `HostCommand{tag,text,offsets}`（素材随命令递出，避免出口回读同一实体）→ `target_for` 取段（选区优先 / 光标所在语句 / 全文）→ 适配器 `run_with`（落位 `NewSet`）→ 提交成功把该文档宿主登记进泵并 `schedule` | 执行取光标语句而非全文、光标换行后取第二条、全部执行取全文、空文档三命令零提交、无连接在适配器闸被拒且零提交、泵登记不重复（`2c4384ff`；反证两条：改取全文 → 1 红、摘 `with_meta` → 3 红） |
| M6a-3-5 ✅ | SQL 路径执行接线（= 3-5-1 泵 + 3-5-2a 宿主 + 3-5-2b 入口）：sink → 适配器 → 回执 → store → 结果区同帧刷新 | 端到端断言见上三条；用户入口仍未切（`editor_keys.rs:44` 的 45 条键位绑旧 crate 动作类型） |

3-4a 与 3-4b 相互独立：4a 可以先落（让笔记本 / 脚本有输出），4b 按"一次到位"整块交付。
3-4b 的"一次到位"指**用户可见面**一次齐（不出现"先最小档、再返工"的中间态），工程上按 4b-1 / 4b-2a / 4b-2b 三条 commit 收口，三条走完才算 4b 完成；期间不切用户入口。
4b-2b 实测清点出 **33 条**执行类请求；其中 7 类能在当前契约内真接（2b-1，`7e2ac68c`），其余 26 条要等契约扩展（`ExecTarget` 补 `Filtered` / `Segment`、`Placement` 补 `Grouping`、`ExecService` 补分段取数）与挂起拍板点（洞察缺口 2、结果持久化缺口 3、行编辑的写库下发是否做），故 2b 自身再分 2b-1 / 2b-2——"一次到位"说的是用户可见面，不是"一次接完 33 条"（硬接只会接到空实现上）。行编辑已拆五刀：3-6-2 本地层（已落）、3-6-3 主键探测、3-6-4 提交写库、3-6-5 重置格与撤销重做、3-6-6 行增删复制。
`analysis` / `lineage` / `pushdown` 三个字段随 4b 一起补进 `ExecMeta`（4b 的刷新与血缘段要用）。

### M6a-N 支线（非结果集，2026-11-29 用户口径后新开）

用户 2026-11-29 指令：**先不处理结果集细节**（数据库核心设计调整还会改结果集模块，避免来回冲突），
转做编辑器「非结果集」部分。故 M6a 拆两条并行支线——M6a-3（结果域，已进 3-6-6）与 M6a-N（非结果集）：

| 切片 | 内容 | 判据 |
|---|---|---|
| M6a-N1 ✅ | **面板书签就地接线**：`EditorView::handle` 的 `Route::Panel` 从"一律 `Unwired`"改为三条真行为——`nav.toggle-bookmark`（光标行 → `PanelState::toggle_bookmark`）/ `nav.next-bookmark` / `nav.prev-bookmark`（循环取下一个 / 上一个 → `reveal(line, 0)`）；`nav.bookmark-note` 明细弹窗挂载点在宿主层，仍 `Unwired`；行号口径 0 起（与 `cursor_position` / `reveal` 一致） | ui 168 passed / 15 套（panel_view 12 = 原 10 + 2）；app 207 passed / 19 套不回归；门禁 8/8（166 文件）；**反证两条**：摘跳转 → 导航用例红；摘落状态 → 切换用例 + `panel_landing_*` 双红（`5891228b`） |
| M6a-N2 ✅ | **书签 gutter 渲染**（不走 `body/decorations.rs` 的 `Layer` 五层——那是**文本装饰**层序；书签是内核 `GutterDecorationCollection` 的一等公民）：`EditorBody::new` 建集合并在 `EditorState` 上预留 3px 条带（`gpui_kit` 的 `Editor` 组件不透传宽度），`set_bookmarks` 把 0 起行号经 `RopeExt::line_start_offset` 翻成**行首空区间**（`KEEPS_EMPTY`，行边界记号），`EditorView::sync_bookmarks` 在 `nav.toggle-bookmark` 落状态后整批重画、颜色取 `Theme.colors.accent` | ui 169 passed / 15 套（panel_view 13 = 原 12 + 1，断言单点 / 多点升序 / 撤销三态 + 文本与脏标不动）；app 207 passed / 19 套不回归；门禁 8/8（166 文件）；**反证三条**：不写集合 → 新用例红；toggle 不同步 → 新用例红；删条带宽度 → **全绿**（宽度预留无断言覆盖，`extras` 为 `pub(crate)` 无读口，记入台账偏离）（`fdef4044`） |
| M6a-N3 ✅ | **`nav.bookmark-note` 就地开窗**（三级职责）：模型复用 `dialogs::bookmark_note::Note`（`MAX_CHARS=120` / `apply() -> Option<String>`：无改动或超长不交付）；视图态 `PanelState` 加 `notes: BTreeMap<usize, String>` + `set_bookmark_note`（非空说明**顺带打书签**、空串/`None` 只清说明**不摘书签**，0 起）；视图 `EditorView::open_bookmark_note_dialog` 在**开窗前**建 `InputState`（builder 每帧重跑不能在里 `cx.new`），`apply_bookmark_note` 是提交唯一入口并自己 `sync_bookmarks`（状态是权威、记号是投影） | **挂载点判据改写**：原写"弹窗要 root / window 层"，实测 `window.open_dialog` 即可（须 `gpui_kit::component::init` 装窗口插件层，测试里窗口用 `Root::new` 包一层）；ui 171 passed / 17 套（panel_view 15 = 原 13 + 2）；app 207 / 19 套不回归；门禁 8/8（166 文件）；**反证三条**：摘 `bookmarks.insert` → "写说明即落书签"红；摘开窗调用 → "真开在窗口对话框层"红；不同步 gutter → `gutter_marks` 得 `[]`（`52f7abae`） |
| M6a-N4 ✅（文档动作层） | **动作类型 + 键位触达**：新建 `crates/editor/ui/src/commands.rs`（`doc_action!` 宏 → `actions!(editor_ui, …)` + `impl X { const TAG }`，17 条 = `HANDLED` 去掉 `result.export`），`EditorView::render` 串 17 条 `on_action` → 一律 `handle(TAG)`；`ALL` ↔ `HANDLED` 双向闭合 + 动作名必须带 `editor_ui::` 前缀（与旧 `editor::*` 不撞名） | ui 174 passed / 17 套（panel_view 16 = +1 真按键、edit_commands 9 = +2 表闭合）；app 207 / 19 套不回归；门禁 8/8（167 文件）；**反证三条**：摘 `ToggleBookmark` 的 `on_action` → 按键用例红；tag 错钉 → 闭合断言红；命名空间改回 `editor` → 前缀断言红。**本行刻意不含"`app/editor_keys.rs` 脱旧 crate"**：旧 `EditorHostPanel` 仍上屏，改绑会让 `Ctrl+S` 等立即失效，该判据（`grep 'editor::' crates/app/src` → 0）顺延到用户入口切换刀（N5）（`45d52be6`） |

N 支线的共同约束：**不切用户入口、不动结果集**；每条都能在 `crates/editor/ui` 内自证（不需要 workbench 改动）。
N1–N4 已全落。**N5（用户入口切换）拆成「N5-1…N5-4b-9 若干前置小刀 + 一刀切换（刀 B）」**，前置各刀（含刀 A 上下两半 N5-4b-7/-8、刀 B 前置二 N5-4b-9）已全落：

| 切片 | 内容 | 判据 |
|---|---|---|
| N5-1 ✅ | **会话快照模型 `SavedDoc`**（`crates/editor/model/src/recovery.rs`）：11 项文档事实 + `key_of` / `worth_saving` / `fitted` / `key_matches_path`；**不收结果集展示偏好** | model 212 / 21 套（recovery 5）；门禁 8/8（169）；反证两条（`b5994f8c`） |
| N5-2 ✅ | **会话端口**（`crates/app/src/editor_ports/session.rs`）：旧三键 `text/sql/analysis` ↔ `DocSpec`、行 ↔ 快照、`WorkbenchSessions::{open,over,load_all,save}`；**结果集六列一律落「没存过」的形** | app 213 / 19 套（6 条单测）；反证两条（`f9557f77`） |
| N5-3 ✅ | **失败回执回流**（`editor_exec_pump` 的 `Failure` / `failure_sink` / `report`）：执行失败原因的原文从 `Outcome::Error` 取出，由泵交付给宿主，`editor_install` 接到 `notification::notify_error` | `--test editor_exec_pump` 8 passed；app 214 / 19 套；反证一条（`0af9b26e`） |
| N5-4a ✅ | **视图恢复 `EditorView::restore`**：文本 → 光标 → 选区（次序照旧），偏移 `fitted` 钳制，字节→行列走 `LineIndex`；`EditorBody::select_range` 补上公开选区入口 | ui 176 / 17 套（panel_view 18）；反证一条（`17a0d9c2`） |
| N5-4b-1 ✅ | **缩进承载**：`EditorBody` 持 `IndentRules`（构造时显式 `spaces_2()` + `set_tab_size`）、`set_indent` 是视图态与内核的唯一同步点、`restore` 按 `Option` 语义落值，`EditorView::set_indent/indent(cx)` 暴露给宿主 | ui 178 / 17 套（panel_view 20）；app 214 不回归；反证一条（恒覆盖 → 「没存过不得被重置」红）；**断言缺口**：内核宽度无读口，只钉到视图层交接 |
| N5-4b-2 ✅ | **通道承载**（显示在 ui、切换在宿主）：`status_bar::Input` 加 `channel`、中段接 `ExecChannel::label()`；`SessionView` 持 `channel`（默认 `Source` / `with_channel`），`EditorPanel::set_channel` / `EditorView::set_channel` 作宿主回写口 | ui 179 / 17 套（panel_view 21）；门禁 8/8；反证一条（`channel` 传 `None` → 状态栏断言红）；app 全量本轮因 rustc 栈溢出未跑完，以 `check` + `exec_pump` 8 passed 替代（`ee254b28`） |
| N5-4b-3 ✅ | **schema 承载**（显示在 ui、切换在宿主）：`SessionView` 加 `schema`（`None` = 用连接默认，空串归一成 `None`）、`with_schema` / `schema()`；`EditorPanel::set_schema` / `EditorView::set_schema` / `schema()`；状态栏中段接 `schema <name>`（`Muted`）；`restore` 落第 5 项 | ui 181 / 17 套（panel_view 23）；门禁 8/8；反证两条（`status()` 恒 `None` → 两条 schema 断言双红）；app check 25.53s（`5bd89db0`） |
| N5-4b-4 ✅ | **工具栏布局模型迁入 model**：`editor_model::toolbar` 接原 `support/toolbar.rs` 纯逻辑（12 项目录 / 槽位与组投影 / 可见性·折叠·单项与整组移动 / 分隔符增删移 / `encode`·`decode`，编码串与旧库同形）；`SavedDoc` 加 `toolbar`、`worth_saving` 补回「工具栏 ≠ 默认」；app 会话端口两向映射补齐 | model 226 / 21 套（toolbar 14）；门禁 8/8（170 文件）；`--lib editor_ports` 6 passed；反证一条（默认可见性改错 → 红）。**未接**：渲染侧消费点（`chrome/toolbar.rs` 仍出默认序）（`51c78696`） |
| N5-4b-5 ✅ | **宿主事件出口**（旧宿主三个事件的 ui 侧发声点）：`EditorViewEvent`（`StatusChanged` / `ExecutionFailed{document,reason}` / `FederatedChannelActivated`）+ `EventEmitter`；七处发出（`BodyEvent::Changed` / `set_indent` / `set_channel`（联邦时先激活后状态）/ `set_schema` / `nav.toggle-bookmark` / `apply_bookmark_note` / `restore` 收尾一次）；`report_failure`（自带 `document_id`，供 app 执行泵直调）/ `report_federated_channel` | ui 187 / 18 套（`--test host_events` 5 = 真实按键上报 / 程序化写入不上报 / 失败带文档与原因 / 切联邦上报激活且切回只报状态 / 恢复收尾一次）；门禁 8/8（171 文件）；**反证两条**（同轮摘除）：摘 `_body_sub` emit → 真实编辑用例红（`left: []`）；摘联邦分支 → 切联邦用例红（缺 `FederatedChannelActivated`），其余 3 条仍绿（未提交，`16438dc6`） |
| N5-4b-6 ✅ | **工具栏布局承载位**（`SavedDoc.toolbar` 的视图落点）：`EditorPanel` 持私有 `toolbar: ToolbarLayout`（构造期 `default_layout()`）+ `toolbar_layout()` / `set_toolbar_layout()`；`EditorView::set_toolbar_layout` 发 `StatusChanged`；`restore` 落快照 `toolbar`（`Some` 才 `decode`，解不开或没存过都保留现状） | ui 188 / 18 套（panel_view 24 = 原 23 + 1：默认起步 / 编码串解回 / 缺列与坏码保留现状 / 回写口读回）；门禁 8/8（171 文件）；**反证一条**：摘 `restore` 的落值块 → 恰新用例红（`ExecAll` 可见位没落回），其余 23 条绿（`8124094d`）。**明确未接**：渲染消费点（`chrome/toolbar.rs` 仍出文档命令默认序） |
| N5-4b-7 ✅ | **接缝文档信号座**（刀 A 上半：宿主事件出口）：`editor_seam` 新增 `EditorSignal`（`StatusChanged` / `FederatedChannelActivated` / `ExecutionFailed{document,reason}`）+ `EditorSignalSeat`（`pending` / `take` / `push` + `EventEmitter`），`EditorGateway` 加 `signals(key, cx)`（惰性建座、同 key 只给一个，未知文档给 `None`）；app 侧 `AppEditorGateway` 加 `seats` / `seat_subs` 两表，`signals()` 用 `App::subscribe` 把三个 `EditorViewEvent` 折成三条信号推进座，`close` 时座与订阅一起摘 | workbench 接缝 9 条（+惰性且一文档一座、+push 到订阅方）；app 网关 34 条（+座生命周期、+联邦切换两条信号按序到、+失败原因原样到座）；门禁 8/8（171 文件）；**反证一条**：摘 `seat_subs` 入库 → 恰两条转发用例红、惰性/生命周期那条绿（`dd43e4d4`）。**用户可见变化：0**（旧面板仍是唯一上屏面板，刀 B 才接订阅） |
| N5-4b-8 ✅ | **会话快照组装点**（刀 A 下半：新栈 → `SavedDoc`）：`AppEditorGateway::snapshot_of` 取十项文档事实（规格 / 路径 / 正文 / 光标 / 选区 / schema / 缩进 / 通道 / 连接 / 工具栏），`snapshots()` 给全部已挂面板；未命名照样出快照、`worth_saving` 恒假（判据只在 model 一处）；`EditorBody::selection_offsets` 补内核选区读口（与 `select_range` 成对） | app 网关 36 条（+十项事实全取、+全量快照含未命名）；ui 188 / 18 套不回归；门禁 8/8（171 文件）；**反证一条**：摘选区取值 → 恰「快照带选区」红（`left: None / right: Some((3,9))`）（`f8329318`）。**用户可见变化：0** |
| N5-4b-9 ✅ | **会话存/恢复纳入接缝**（刀 B 前置二）：`EditorGateway` 加第 14/15 条 `save_sessions(cx)` / `restore_sessions(window,cx)`——判据与库表形状留实现方，工作台只拿顺序表排 tab；app 侧 `snapshots()` → `WorkbenchSessions::save`，恢复 `load_all()` → 倒序 → `open_file` → `EditorView::restore`（六项）→ 通道用 `panel_mut().set_channel` 摆回且**不发** `FederatedChannelActivated`；单份失败只跳过并 warn | workbench 接缝 10 条（+会话调用必须落到实现方）；app 网关 36 条不回归；门禁 8/8（171 文件）；**反证一条**：假实现返回值改 0 → 恰该用例红（`left: Ok(0) / right: Ok(2)`）（`8c837de8`）。**已知退化**：恢复先读盘，文件已删的会话恢复不了（见缺口 3） |
| N5-4b ✅ | **装配点切换本身**（`EditorHostPanel` 退场 + `editor_keys.rs` 改绑 + 三宿主事件改订阅座 + 关闭三态 / 另存为 + 门禁 ② 破法） | **已落**（`696ae4a2` 刀 B-1a 草稿拦截读接缝 / `6600b3c7` 地基一 / `dbe2ee79` 地基二 / `20df6513` 主刀）：workbench 文档路径全部走接缝（`editor_hosts` → `Vec<DocKey>`；`open_in_editor_with` / `open_query_document` / `open_file_via_dialog` / `show_document` / `restore_sessions` / `save_all_editor_sessions` / `close_active_editor` / `close_editor_document` / `save_active_editor_as` / `new_editor_document` / `close_untitled_editor_documents` 逐条改道）；关闭三态 `open_close_confirm`（取消 / 不保存 / 保存）与另存为 `offer_save_as` 在工作台自建；`editor_keys.rs` 文档段 14 条改绑 `editor_ui::commands`；三条命令监听撤除、改走 `Shared::doc_command_slot` 标签口（`Ran::Delegated`），`editor_ui` 依赖移出 `workbench` → 门禁 ② 重新 PASS；`failure_sink` 只写日志（双通知收口） | 实测：门禁 8/8 PASS / 171 .rs；`rds-workbench --lib` 242 passed；`rds-app --test editor_gateway` 43 passed（含新增 `host_document_commands_are_handed_to_the_workbench_port`，反证成立）；`scratchpad_editor_entry` 1 passed（整文件改写为测试内 `RecordingGateway` 桩）。**仍未清**：`services/mod.rs` 重导、`assemble` 的 `EditorShared` + 15 attach、project 桥旧源兜底、`quick_open`/sidebar 的 `editor_service`（全归 B-2，见 §7.3） |

**N5-4b 的前置承载缺口（实证计数，剩「座订阅侧」「工具栏渲染侧」「关闭三态 + 另存为」三处；事件源 / 出口 / 快照 / 会话读写均已落）**：

| # | 缺口 | 实测证据 | 补齐后要落的点 |
|---|---|---|---|
| 1 | 工具栏布局的渲染消费点（**且必须随执行簇，不可单独提前**） | 模型 / 解码器 / **视图承载位**均已落（`editor_model::toolbar::ToolbarLayout`、`EditorPanel.toolbar`、`restore` 落值，N5-4b-4 + N5-4b-6）；将 `toolbar::build` 收布局 + 图标映射迁 `chrome` 层的**渲染侧仍未接**：`chrome/toolbar.rs` 的 `build` 入参只有 `SpecView` / `UiState` / `bool` / `lsp_enabled`，`ToolbarItemId::icon` 与 `mode_icon` 仍在旧 crate。**目录口径冲突（N5-4b-5 轮核出）**：新面板工具栏实际渲染 `editor_model::command::placed(Place::Toolbar)` 的 **10 条文档命令**（save / save-as / open / toggle-comment / format / execute / run-script / toggle-bookmark / export-result / toggle-lsp），而 `ToolbarItemId` 的 **12 项**是旧库 SQL 执行簇（ExecRun / ExecAll / ExecCurrent / ExecSelection / ExecBatch / ExecNewSet / Explain / Translate / Template / TxAutoCommit / Format / History），两套目录**交集只有 execute 与 format**；旧实现在 `crates/editor/src/view/host/toolbar/{render.rs,render_buttons.rs,actions.rs,comments.rs,icons.rs,toolbar_ops.rs}`（约 76KB） | **随「执行类 18 条」一起做**（否则 12 项里 9 项无对应按钮，接出来是空壳） |
| 2 | 宿主事件**座的订阅侧**（出口已建，随面板替换接） | 已完成的一半：ui 侧事件源（`EditorViewEvent`，N5-4b-5）+ 接缝出口（`EditorSignal` / `EditorSignalSeat` / `signals()`，app 侧折事件、关文档即摘，N5-4b-7）。**仍未接**：`crates/workbench/src/view/lifecycle.rs:576-603` 订阅的仍是旧 `EditorHostEvent`（旧面板仍上屏）。为何不现在接：必须同时撤旧订阅，否则同一次失败会弹两条——app `editor_install` 的 `failure_sink` 已直发 `notification::notify_error("SQL 执行失败")`；而撤旧订阅又会让现有 UI 退化（状态不刷 / 右栏不开） | **随刀 B 一起做**：面板换成新栈后，`lifecycle.rs` 改 `cx.subscribe(&gateway.signals(key)?, …)` 三分支照旧语义，并在 `failure_sink` 与「执行失败通知」之间只留一处 |
| 3 | **关闭三态确认 + 另存为**（刀 B 必须自建，不能再用旧 crate） | 旧实现在 `crates/editor/src/view/host/ops.rs`：`request_close_document` 弹 `dialogs::open_close_confirm`（保存 / 不保存 / 取消）、`save_then_close` 对未命名走 `pick_and_save_as`、写盘失败再弹「重试 / 另存为 / 取消」；路径选择走注入端口 `EditorShared::pick_save_path`（`rfd`）。新栈接缝只有 `save` / `save_as(key, path)`，**确认对话框与路径选择都没有**；workbench 侧已有 `components::dialog_helpers`（可自建三按钮）与 `rfd`，接缝注释指定 `App::prompt_for_new_path` | 随刀 B：workbench 自建三态对话框 → 三分支调 `gateway.save` / `gateway.close`；未命名走 `prompt_for_new_path` + `gateway.save_as`；失败要落到可见位置（新栈 `EditorView` 是否已有"消息位"**未核**，没有则本刀补 `set_message` 或改走通知） |
| 4 | **恢复的"带内容打开"退化**（N5-4b-9 实测） | 接缝 `open_file` 只认路径（读盘在适配器里），恢复用"先读盘再 `restore` 覆盖"实现；**文件已被删除的会话恢复不了**，而旧 `OpenRequest::file(path, content, mode)` 带内容、可离线恢复 | 随刀 B 给适配器补"种子内容"入口（`OpenKind::File { seed }`），或在 `restore_sessions` 里先判磁盘存在再决定走哪条 |

~~缩进宽度 / 制表符~~ 已由 N5-4b-1 补上（`EditorBody` 持 `IndentRules`，`set_indent` 调内核 `set_tab_size`）。
~~执行通道显示 / 切换~~ 已由 N5-4b-2 补上（`SessionView` 持 `ExecChannel`，状态栏可见；切换由宿主经 `set_channel` 回写）。
~~schema 绑定~~ 已由 N5-4b-3 补上（`SessionView` 持 `schema`，状态栏可见，`restore` 落值，宿主经 `set_schema` 回写）。
~~工具栏布局模型 / 解码器~~ 已由 N5-4b-4 补上（`editor_model::toolbar::ToolbarLayout` + `SavedDoc.toolbar`）。
~~宿主三个事件的 ui 侧发声点~~ 已由 N5-4b-5 补上（`EditorViewEvent` + 七处发出）。
~~宿主事件的转发出口~~ 已由 N5-4b-7 补上（接缝 `EditorSignal` + `EditorSignalSeat` + `signals(key, cx)`，app 侧折事件、关文档即摘），**订阅侧仍随刀 B**。
~~会话快照的组装（新栈 → `SavedDoc`）~~ 已由 N5-4b-8 补上（`snapshot_of` / `snapshots` 十项事实 + `EditorBody::selection_offsets`）。
~~会话保存全部 / 启动恢复~~ 已由 N5-4b-9 补上（接缝 `save_sessions` / `restore_sessions`，app 侧接 `WorkbenchSessions` 与 `EditorView::restore`），**恢复的离线分支（文件已删）随刀 B**（缺口 4）。
~~缺口 2（座的订阅侧）~~ 已由刀 B-1b 主刀（`20df6513`）收口：`lifecycle.rs::show_document` 首次入册即 `gateway.signals(key, cx)` 建订阅，三分支照旧语义（状态刷新 / 联邦开右栏 / 执行失败只弹一次——`editor_install` 的 `failure_sink` 改为只写日志）。
~~缺口 3（关闭三态 + 另存为）~~ 已由同刀收口：`open_close_confirm`（`window.open_dialog` + 取消 / 不保存 / 保存三按钮，回调经 `weak.upgrade()` 落到 `discard_document` / `save_then_close`）、`offer_save_as`（工作台自有 `pick_save_path`，未命名落项目草稿箱根）。**写盘失败后的三选一（重试 / 另存为 / 取消）仍未搬**，记为 §7.2 的 F-3。
~~缺口 4（恢复的离线分支）~~ **仍未收口**：`restore_sessions` 仍是"先读盘再 restore 覆盖"，文件已删的会话恢复不了（台账偏离表同条）。

工具栏渲染侧不是「取舍」而是**顺序**问题：12 项目录里 9 项目前没有实现方，硬接只会得到空壳，
故该项与「执行类 18 条」（用户口径暂缓）绑定，不单独提前。
因此 N5-4b 的实际路径是：**刀 A（上下两半）已全落**（N5-4b-7 转发出口 + N5-4b-8 快照组装，均不动上屏面板）→ **刀 B 前置二已落**（N5-4b-9 会话存/恢复纳入接缝）→ **刀 B 已落**（`696ae4a2` / `6600b3c7` / `dbe2ee79` / `20df6513`：换面板与键位、座的订阅、`failure_sink` 去重、关闭三态确认与另存为全部收口；**恢复的离线分支仍未收口**，见上一条）。刀 B-1b 之后的实测盘点与四个新缺口见 §7。
**§E 判据同步改写**：原 `git grep -c 'editor::' crates/app/src` → 0 因用户冻结结果集**不再成立**——结果集两套键位段（`RESULT_GRID_CONTEXT` 18 条 / `RESULT_PANEL_CONTEXT` 13 条）
的动作类型仍绑旧 `editor::commands`，判据改为「**除结果集键位段外归零**」，并在 `editor_keys.rs` 里用注释标出该两段的边界，配套一条脚本断言（统计排除该段后的 `editor::` 命中数 = 0）。

## 1. 引用盘点（实测计数）

| 位置 | 行数 | 文件数 | 内容 |
|---|---|---|---|
| `crates/workbench/src` | **83** | 15 | 见 §2 五类 |
| `crates/workbench/tests` | **61** | 9 | `editor_exec_real` 36、`insight_editor_entry` 9、`editor_session_real` 8、`federation_sources` 2、`oracle_federation` 2、`a11y_roles` 1、`history_editor_entry` 1、`scratchpad_editor_entry` 1、`ui_contract` 1 |

> **2026-11-30 说明**：上表是刀 B 开工前的盘点，本轮**未重新统计行数**（`editor::` 计数与逐文件行数没重跑，不凭印象改数字）。刀 B-1b 主刀之后，命中已从 A 类（打开 / 关闭 / 身份）整体迁走，剩余集中在 B / C / D 三类与 `editor_service` 字段；**位置级分布与判据见 §7.1**。`crates/workbench/tests` 里的 `scratchpad_editor_entry` 已改写为测试内桩（不再 import 旧 crate 的宿主面板），其余 8 个文件本轮未动。
| `crates/app/src` | **3**（真实代码）+ 8 行口径注释 | 8 | `editor_keys.rs:44`（45 条键位的动作类型）、`main.rs:206/208`（设置页 SQL 格式化预览）、其余 8 行是同源口径注释（`editor_ports/{connections,env,history,kernel,metadata}.rs` 文件头 + `editor_meta_migrate.rs` 哨兵注释 + `editor_keys.rs` 模块边界） |
| `Cargo.toml` | 2 | 2 | `crates/workbench/Cargo.toml:44`、`crates/app/Cargo.toml:22` |

分布（src 83 行的归类，合计对得上）：

| 类 | 行数 | 主要文件 |
|---|---|---|
| A 打开 / 关闭 / 身份 | 37 | `view/lifecycle.rs` 32、`view/workspace.rs` 3、`view/mod.rs` 2 |
| B services 重导 | 22 | `services/mod.rs` 20、`services/query_history.rs` 1、`services/scratchpad_meta.rs` 1 |
| C 宿主 trait 实现 | 13 | `components/editor_host.rs` 8、`components/scratchpad_host.rs` 3、`components/project_host.rs` 2（`components/mod.rs` 另有 1 行注释） |
| D 面板 / 模型重导 | 7 | `panels/mod.rs` 2、`panels/right.rs` 2、`panels/right_tabs.rs` 1、`quick_open/mod.rs` 2 |
| E 命令监听 | 3 | `view/render.rs` 3 |

## 2. 五类归属与替换目标

### A. 打开 / 关闭 / 身份（37 行）→ 接缝

| 旧位置 | 旧写法 | 新栈对应物 | 状态 |
|---|---|---|---|
| `lifecycle.rs:102-108` | `EditorShared::new()` + `OpenRequest::untitled(Sql)` | 接缝 `open_query(sql, run, conn)`；执行通道 `assemble_exec` 已装 | 接缝就绪 |
| `lifecycle.rs:329` | `editor_panels_for_test() -> Vec<Entity<EditorHostPanel>>` | `EditorGateway::documents()`（`DocumentFace`） | 测试改读口 |
| `lifecycle.rs:340,365-369` | `persist::open_file` / `resolve_mode(&path)` | `gateway.open_file(path, read_only, conn)`；模式由适配器按扩展名定规格 | 接缝就绪 |
| `lifecycle.rs:429-430,499,653,783-789` | `OpenRequest` / `EditorMode` | `open_query` / `open_file`；`EditorMode` → `DocSpec` | 接缝就绪 |
| `lifecycle.rs:511,535,572` | 建 `EditorHostPanel` / `close_document_now` | `gateway.mount(key, area)` / `gateway.close(key)` | 接缝就绪 |
| `lifecycle.rs:579-596` | 三个事件订阅（`StatusChanged` / `FederatedChannelActivated` / `ExecutionFailed`） | `ChangeSink` 报脏标（M5-5）；`failure_sink` 报执行失败原文（N5-3） | **部分就绪**：`FederatedChannelActivated` 无对应 UI 动作（承载缺口 1，§0 表） |
| `lifecycle.rs:700` | `save_sessions_for(&panels)` | `WorkbenchSessions::{load_all,save}`（N5-2）+ `EditorView::restore`（N5-4a） | **就绪**，切换刀接上 `restore_sessions` / `save_all_editor_sessions` 即可 |
| `lifecycle.rs:733-750,770` | `request_close_document` / `request_save_as`（含"先保存再关"对话框） | `gateway.close` 已做脏拒绝；保存走 `save_as`；**对话框**用 `gpui_component::AlertDialog` | 接缝 + 宿主对话框 |
| `lifecycle.rs:810` | "已打开只激活、不重读" | `OpenedDoc.activated` 已备 | 接缝就绪 |
| `workspace.rs:779-788` | 同上（`untitled` + `EditorHostPanel::new`） | `open_query` + `mount` | 接缝就绪 |
| `view/mod.rs:140,142` | 字段 `editor_service` / `editor_hosts` | 字段删除；需要处改走 `shared.editor_gateway()` | 结构性删除 |

### B. services 重导（22 行）→ 分三档

`services/mod.rs:28-43,59` 是 16 个 `pub use editor::ports::editor_*` + `result_service`。
它们被 `lifecycle.rs:102-183` 的 17 个 `attach` 消费。按"新栈有没有同一个能力"分：

| 档 | 能力 | 新栈现状（文件） | 处理 |
|---|---|---|---|
| 已有 | exec / files / connections / project / metadata(schema+table_keys) / env / kernel / completion / channels / federation(sources) / lsp | `app/src/editor_ports/*`（七口 + `MetaPort`）、`editor_services/src/sql/{channel,completion,federation}.rs`、`editor_services/src/lsp/*`、`editor_services/src/kernel/*` | 删重导，改调端口 |
| 半有 | history（数据有、UI 无） | `editor_runtime/src/history.rs`（标题工具）+ `app/src/editor_ports/history.rs`（数据端口） | 补 UI（§3-4） |
| 无 | insight（洞察）、result_service（结果持久化） | 无 | 补或接受回退（§3-2、§3-3） |

### C. 宿主 trait 实现（13 行）→ 整块删除

`components/editor_host.rs` 是 `editor::host::EditorHost` / `FederatedSourcePort` / `PrimaryMemory`
的 workbench 实现，另有 `project_host.rs:35,91`、`scratchpad_host.rs:16,123,183` 持旧 `EditorShared`。
新栈没有 host trait（用"接缝 + 七端口"取代），**这块没有替换目标，随旧 crate 一起删**；
但它提供的 `analyze_result_set` / `persist_result_set` / 联邦源回调正是 §3-2、§3-3 的能力，
删它 = 删能力。

`scratchpad_host.rs:123` 用的是 `editor::persist::load(path)`（纯读文本），
新栈对应 `DiskFiles::read`（BOM → UTF-8 → GBK 同口径），**可机械替换**。

### D. 面板 / 模型重导（7 行）→ 换或删

| 旧 | 新 |
|---|---|
| `panels/mod.rs:66` `pub use editor::EditorPanel` | 新 `editor_ui::panel::EditorPanel`（同名不同 crate） |
| `panels/mod.rs:42` `::editor::shared::EditorShared` | 删（随 A 类字段一起） |
| `panels/right.rs:17`、`right_tabs.rs:21` `editor::view::history::HistoryView` | 新栈无历史面板 → §3-4 |
| `quick_open/mod.rs:19` `editor::quick_open::model` | 新 `editor_ui::quick_open`（纯逻辑在 ui，M4-12） |

### E. 命令监听（3 行）→ 新动作 + 接缝

`view/render.rs:330,338,344` 只监听 3 个动作：`CloseDocument` / `SaveDocumentAs` / `OpenDocument`
（普通保存 `SaveDocument` 的处理器在旧 crate 内部，不在工作台）。
新栈没有 Action 类型（`editor_ui` 里没有 `actions!`），所以键位表（`app/editor_keys.rs` 45 条）
目前绑的是旧 crate 动作。摘旧 crate 必须先把动作类型 + 处理器搬进新栈：

- 动作类型：`editor_ui::commands`（或 app 层）新建，45 条同名；
- 处理器：闭包化到接缝（`close` / `save` / `save_as` / 打开对话框 / 执行 / 书签…），
  挂在 `EditorView` 的 `CommandSink` 上——`CommandSink` 字段 M5-3a 已留，一直是 `None`。

**2026-11-29 实测更新（N4 已落，切换刀只剩改绑）**：`editor_ui::commands` 现有 17 条动作类型
（= 面板 `HANDLED`（18）去掉结果集专属 `result.export`），`EditorView::render` 已串 17 条 `on_action` → `handle(TAG)`。
`editor_keys.rs` 的 45 条 `row!` 实际分三段：

| 段 | 条数 | 现状 | 本刀处理 |
|---|---|---|---|
| `EDITOR` context | 14 | 绑旧 `editor::commands::*` | **改绑 `editor_ui::commands::*`**（同名 14 条，接缝处理器走 `EditorGateway::save/save_as/close/…`） |
| `RESULT_GRID_CONTEXT` | 18 | 绑旧 `editor::commands::*` | **不动**（用户冻结结果集，等融合主分支） |
| `RESULT_PANEL_CONTEXT` | 13 | 绑旧 `editor::commands::*` | **不动**（同上） |

因此 §E 的实际判据是「**除结果集两段外，`editor::` 命中归零**」，不是全量归零；
前两段的边界须在 `editor_keys.rs` 里用注释标出，并配一条排除该两段后计数为 0 的脚本断言。

**2026-11-30 实测更新（刀 B-1b 主刀已落，`20df6513`）**：三条监听（A9 另存为 / 打开、A10 关闭）
已从 `view/render.rs` 撤除，`crates/workbench/Cargo.toml` 的 `editor_ui` 依赖同时删除——
门禁 ②「只有 rds-app 可以依赖 editor_*」重新 PASS（此前实测 FAIL：`rds-workbench → crates/workbench/Cargo.toml`）。
四条命令改走**命令标签口**：面板 `handle(tag)` → `CommandSink` → `AppEditorGateway` 的
`Entry::run_command` 遇到非 `run.*` 就按 `HostCommand.tag` 转交 `Shared::doc_command_slot`
（工作台在 `init_workspace` 用 `cx.entity().downgrade()` 注入），成功转交记 `Ran::Delegated`，
口未装记 `Ran::Unrouted`（不假装做完）。工作台落点：`doc.open`→`open_file_via_dialog`、
`doc.save`→`save_active_editor`（本刀新增）、`doc.save-as`→`save_active_editor_as`、
`panel.close`→`close_active_editor`。
`crates/app/src/editor_keys.rs` 的 `EDITOR` 14 条**已改绑** `editor_ui::commands::*`（同名 14 条），
结果集两段（`RESULT_GRID_CONTEXT` 18 + `RESULT_PANEL_CONTEXT` 12）仍绑旧类型（用户冻结结果集）。
区分性用例：`host_document_commands_are_handed_to_the_workbench_port`（app 侧四条标签逐个到达、
且不误提交执行；反证临时取消转交 → 恰一条红）。

## 3. 能力缺口矩阵（删旧 crate 会带走什么）

| # | 能力 | 旧位置 | 新栈现状 | 删后后果 | 补齐路径 |
|---|---|---|---|---|---|
| 1 | **历史面板**（SQL 历史列表 / 点击回填） | `crates/editor/src/view/history.rs`、`ports/editor_history.rs` | 数据端口有（`app/editor_ports/history.rs`）、无 UI | 右侧"历史"tab 空 | 新栈加一个只读列表视图（数据现成），估 1 个切片 |
| 2 | **结果集洞察 / 分析**（列统计、结果分析对话框） | `ports/editor_insight.rs`、`view/dialogs/result_analyze.rs` | 无（`editor_ui/results` 只有内容模型与 diff） | 结果面板"分析"入口消失 | 先接 `result_panel` 现存分析能力，或登记回退 |
| 3 | **结果集持久化**（结果存成资产表） | `ports/result_service.rs`、`host::persist_result_set` | 无（`result_panel` crate 仍在，服务侧无） | 右键"保存为表"消失 | 需 `analytics_resource` 侧接缝，估 1 切片 |
| 4 | **联邦查询确认 + 通道 UI** | `view/dialogs/federated.rs`、`ports/editor_channels.rs` | 服务有（`services/sql/{federation,channel}.rs`）、UI 无 | 联邦执行前无确认、无通道选择 | 服务现成，补确认对话框（`AlertDialog`） |
| 5 | **DML 确认**（写库前确认） | `view/dialogs/dml_confirm.rs`、`exec/preflight.rs` | 无 | 危险写操作无确认 | 接缝加"预检回执"，UI 用 `AlertDialog` |
| 6 | **会话落盘 / 恢复** | `view/host` 的 `save_sessions_for`、`shared/session.rs` | `editor_model::session::SessionBind` 有结构、无落盘 | 重启后打开的编辑器会话丢失 | 唯一"真要新造"的一项（台账已列为 D 类验收前必须拍板） |
| 7 | **三个宿主事件订阅** | `lifecycle.rs:579-596` | 无（只有 `ChangeSink`） | 连接状态 / 联邦通道 / 执行失败不回传工作台 | 新栈事件出口（`EditorEvent`），可随 4、5 一起做 |
| 8 | **面板结果区**（执行结果展示：底部结果面板 + 网格 + 行数/耗时/状态） | 旧 `view/host` 的结果区 + `result_panel` crate | `editor_ui::results` 只有数据翻译（`adapt` / `value_of`）与 diff 模型；`EditorView::render` 只有三段 | **执行了看不到结果**——SQL 编辑器的核心回路断在最后一环 | **宿主组合**，不是给 `EditorView` 加字段：ui 门禁只准 `editor_model`+`gpui-kit`，而 `result_panel` 依赖 `workbench_shell`，只能由 `app` 把两个实体上下组合（接缝 `panel(key)` 返回复合元素）。实测成本见下 |

**不受影响**（新栈已有）：格式化（`services/sql/format.rs`，含 `options_from_settings` 与
`PREVIEW_SAMPLE_SQL`，`main.rs:206/208` 两行可直接换）、补全（`body/completion.rs`）、
诊断 / hover / 签名帮助（`body/{diagnostics,hover,signature}.rs` + `chrome/lsp_indicator.rs`）、
书签（数据与放置纯函数在 `model/meta`；行为接线 N1、gutter 渲染 N2 均已落，见 §0 末小节）、折叠、inlay 骨架、笔记本、结果导出对话框。

## 4. 三种切换策略

| 策略 | 做法 | 代价 | 风险 |
|---|---|---|---|
| ① 先补后删 | 把 §3 的 1–8 在新栈补完，再删旧 crate | 大（旧 view 层整体重写进新 ui；§3-8 的结果域还绑着旧 `EditorShared`，需先解耦再搬） | 低（切换时功能齐） |
| ② 先删后补 | 直接删，§3 登记 M7 | 小（结构先干净） | 用户可见回退 **7 项**（含最核心的"执行后看不到结果"）；旧链测试 61 行要退役 |
| ③ 并存分入口 | 旧 crate 保留，只服务历史 / 洞察 / 结果持久化三个入口 | 中 | 两套编辑器共用键位与会话，workbench 仍依赖旧 crate（**删不掉**，等于不切） |

**策略选择（M6a-1/2 施工后的实证结论）**：走 ①，但要认清 ① 的主成本在 §3-8
（结果域），不在"改几行 `use`"。所以 ① 必须拆成"结果域 → 面板出口 → 入口切换"三段，
前两段完成前不切用户入口。

## 5. 建议：M6 拆两轮，先切主入口再删

### M6a（不删旧 crate，让新栈真正接管用户入口）

0. **先做结果域（M6a-3，阶段级）**（§3-8）：结果存储从旧 `EditorShared` 解耦 → 按模式分两条路径
   （SQL 单篇走**完整档一次到位**，非 SQL 走卡片）→ 接 `run.execute` 实时回执。
   没有它，下面第 4 步接上的 `run.execute` 是"执行了看不到"；不装就切换，等于把 SQL 编辑器
   降级成纯文本编辑器。
1. `crates/app/src/main.rs:206/208` → `editor_services::sql::format::{options_from_settings, PREVIEW_SAMPLE_SQL}`（2 行）。**已完成**（`98335c10`）。
2. 动作类型搬到 `editor_ui::commands`（45 条同名），`editor_keys.rs:44` 改指向新类型；
   `EditorView` 的 `CommandSink` 从 `None` 变真实现（经接缝调用）。**面板内落点已完成**（`67b7c937`：18 条按 Text / Kernel / Host / Panel 四类分流），还差 app 侧 12 条 Host 的真实行为。
3. D 类主体（A 类 37 行）：`lifecycle.rs:102-183` 的 `EditorShared` + 17 个 `attach` 换成
   `shared.editor_gateway()` 的 `open_query` / `open_file` / `mount` / `close`；
   `view/mod.rs:140,142` 字段删除；`editor_panels_for_test` 改 `documents()`。
4. 三命令监听（E 类）换新动作，调接缝；`SaveDocument` 走 `gateway.save()`（M5-5b 已备）。
5. §3-6 会话落盘做掉（否则切完重启丢会话，体验倒退）。

判据：`git grep -c 'editor::' crates/workbench/src` 降到只剩 C 类（宿主 trait）与
`services/mod.rs` 重导；用户从新栈打开 / 编辑 / 保存 / 关闭 / **执行并看到结果**。

### M6b（删旧 crate）

1. `crates/workbench/Cargo.toml:44`、`crates/app/Cargo.toml:22` 去依赖；
   `crates/editor/Cargo.toml`（旧 package）与 `crates/editor/src` 删除，
   四子 crate（model/ui/runtime/services）提升为 workspace 成员。
2. 删 C 类（`components/editor_host.rs` 整文件 + 两处字段）、B 类 22 行重导、
   D 类 7 行、`panels/mod.rs` 的 `pub use`。
3. tests 收口决策：`editor_exec_real`(36) / `insight_editor_entry`(9) / `editor_session_real`(8)
   / `federation_sources`(2) / `oracle_federation`(2) 是按新栈改写，还是退役（§3 缺口的函数级覆盖）。
4. 缺口 1–5、7 若未补，登记 M7，并在 CHANGELOG 如实写明"该功能暂缺"。

判据：`git grep -c 'editor::' crates` = 0；`cargo tree -p rds-workbench` 无 `rds-editor`；
workspace members 含四新 crate；门禁 8/8（文件数按新树重算）；全量测试绿。

### 为什么不是"一轮到底"

A 类换接缝会立刻改变用户看到的东西（打开 / 保存 / 关闭全走新栈）。如果同一次提交里
再删旧 crate，一旦有回归，回滚粒度是"整个编辑器"；拆两轮后，M6a 可单独回滚，
M6b 只是删死代码。

## 6. 待拍板（会改变范围的三个点）

1. §3-2 洞察、§3-3 结果持久化：**先补**（M6a 变重）还是**接受回退**（登记 M7）？
2. tests 9 个文件：改写还是退役？（`editor_exec_real.rs` 36 行是旧执行链的端到端，
   新栈已有 `editor_ports` / `editor_gateway` 覆盖同类事实，倾向退役 + 迁移关键断言）
3. M6a 是否包含会话落盘（§3-6）：做则 M6a 多一个切片，不做则切换后重启丢会话。
4. **非结果集表格的排序 / 筛选**（用户口径"只要读、排序、筛选"里的后两项）：**已落（3-6-1）**。
   口径定为**本地档**：非结果集表格没有源库可重查，所以排序 = `apply_sort` 重排视图行序、
   筛选 = `set_column_filter` 按列包含匹配，都不碰数据、不发起执行；也不依赖 `ResultStore` 的
   `Order` / 条件重查（那条属 SQL 完整档的下发路径）。本条不再挂起；SQL 结果集的排序下发仍在
   3-4b-2b-2（卡 `ExecTarget::Filtered` / `SortedDown`）。
5. **SQL 结果集的行编辑**：**归类已纠正（3-6-2）**——编辑的表现层 / 变更集 / 撤销栈 / UPDATE
   文本生成本来就在 `result_panel`（`grid/edit.rs`、`changes.rs`、`store` 的 `changes` /
   `history` / `locals` 槽），不是「编辑器要补的能力」；旧宿主只做「给判据 + 接存储槽」两件事，
   3-6-2 已把这两件接上（不含写库）。**主键探测已落（3-6-3）**：`probe_key_columns` 从结果 SQL
   推来源表 → 端口按 `primary_key` 过滤，`ResultStore::set_key_columns` 只补不缺地回填；真实
   SQL 结果集终于能带着行定位键进判据。**提交写库已落（3-6-4）**：
   - 发送口径取「复用 `Connection` 目标 + `Placement::NoSet`（不落槽）」，不加
     `ExecTarget::Statement`（新栈目标是「往哪条通道发」，旧实现「不占执行位、不产结果集」
     是落位语义）；`placement_of` 改返 `Option`，`None` = 不落槽；
   - `EditorResultStore` 持 `CommitInFlight`，回执按 `per_line` 逐格回投 committed /
     conflict，无匹配在途登记时**不动变更集**；
   - 判据补 `EditGate::ConnectionReadOnly`；实证旧 `ReadOnly{editor,connection}` 的
     connection 维在生产代码无独立写入点（等价项目只读），装配按旧 `read_only_flags`
     口径折叠，独立语义位保留；
   - `RollbackPending` 就地丢弃 `Pending`（`Committed` / `Conflict` 保留成证据）。
   **重置格 / 撤销 / 重做已落（3-6-5）**：`ResetCell`（组件列减行号槽 → 行已标删则取消标记、
   否则清该格变更，不碰撤销栈；`Local` / `ArrayChild` 静默）、`UndoAction` / `RedoAction`
   按**组合语义**（格级 `EditHistory` 优先、栈空退行级 `RowHistory`，行级四支各自逆操作），
   `can_undo` / `can_redo` 投影改两栈取或；重做是**同向回放**（先格级、再行级，非跨栈 LIFO）。
   **行增删复制已落（3-6-6）**：`InsertRowBelow` / `DuplicateRow` / `DeleteRow` /
   `CopyRowValuesFrom` 四条就地落地——新增落空本地行、复制取整行快照、删除只标删
   （本地行凭快照移除）、邻行复制逐格改写变更集（本地行只写快照）；数组子行一律不动作。
   结果集行操作五刀由此收口；4b-2b-2 剩 18 条（分段取数按用户 2026-11-29 指令最后做）。
   **另：用户同日追加「先不处理结果集细节（数据库核心设计调整还会改结果集模块）」——结果域 18 条整体暂缓，
   当前工作重心移到 `M6a-N` 支线（非结果集，见 §0 末小节），已落 N1 面板书签就地接线（`5891228b`）、
   N2 书签 gutter 渲染（`fdef4044`）、N3 书签说明弹窗就地开窗（`52f7abae`）、N4 文档动作类型 + 键位触达新栈。
   N 支线四条收口，之后才是 N5 用户入口切换（见 §0 末小节末行）。**

## 7. 刀 B-1b 之后的实测状态（2026-11-30，`20df6513`）

### 7.1 引用盘点（重新实测）

| 位置 | 现状 |
|---|---|
| `view/lifecycle.rs` 文档路径 | **全部走接缝**：`open_file` / `open_query` / `open_untitled` / `mount` / `discard` / `close` / `save` / `save_as` / `save_sessions` / `restore_sessions`；关闭三态确认 `open_close_confirm` 为本文件自建（`window.open_dialog` + 三按钮），另存为 `offer_save_as` 走工作台自有对话框模块 |
| `view/workspace.rs` | `document_pump` 读 `gateway.active()`；无文档时由网关 `open_untitled(DocPreset::Sql, None)` 建首份空白；`set_center` 只放编辑器与选择器，文档面板在其后按有无项目 `show_document` |
| `view/mod.rs` | `editor_hosts: Vec<Entity<EditorHostPanel>>` → `Vec<DocKey>`；`editor_service` 只剩"15 个旧端口 attach + project 桥第三参"的过渡职责 |
| `view/render.rs` | 三条文档命令监听已撤（§E 更新）；根视图不再持有编辑器动作类型 |
| `view/actions.rs` | 结果集「即时换样式」的 `hosts_for_style` / `apply_result_style` 循环已删（缺口 F-1，代码里留注释指向本节） |
| `quick_open/host.rs` | `Action::NewDocument(mode)` 已补 `Sql/Analysis/General → DocPreset` 映射 |
| `services/mod.rs` | 仍 `pub use editor::ports::*`（新增 `editor_file_dialogs` 与旧重导并存，B-2 删旧） |
| `lifecycle.rs:98-259`（`assemble`） | 仍 `editor::shared::EditorShared::new()` + `open(untitled(""))` + 15 处 `attach`（B-2 清） |
| `components/project_host.rs` | 仍 `EditorShared` 过渡用法 + `EditorBridge`（B-1a 的「接缝优先、旧源兜底」双源，B-2 摘旧源） |
| `sidebar` / `quick_open` | 仍 `&self.editor_service`（B-2 清） |

§E 判据口径不变：`git grep -c 'editor::' crates/app/src` **尚未归零**；`cargo tree -p rds-workbench`
**仍含 `rds-editor`**。刀 B-2 完成的唯一判据是这两条同时成立，之后才是 M6b 整包删
`crates/editor/src`（206 文件 / 67,583 行）。

### 7.2 §F 本轮新出缺口（四项，均为实证而非推测；F-2 / F-3 已销项）

| 编号 | 缺口 | 实证 | 补齐路径 |
|---|---|---|---|
| F-1 | 结果集「即时换样式」链路断 | `view/actions.rs` 删掉 `hosts_for_style` / `apply_result_style` 循环后，`crates/editor/ui` 与 `crates/app` 内 `apply_result_style` / `result_style` 零命中 | 随结果集模块改写（用户已冻结结果集，等融合主分支） |
| F-2 | 打开文件的大文件档位未迁 | 旧 `crates/editor/src/support/persist.rs` 的 `open_file_with` 有 `limits::tier_for_path`（>50MB 关重能力、≥200MB 不加载内容）；新 `editor_adapter::open_file` 只有"按路径去重 + 读盘 + 按扩展名定档"，无档位逻辑 | **已完成（M7 F-2，`ae90f884`）**：读盘前按 `FilePort::size` 判档，`Huge` 不读内容只建元数据、`Large` 只关打字期诊断；详见 §7.8 |
| F-3 | 写盘失败二次确认未搬 | `lifecycle.rs::save_then_close` 现在写盘失败只 `say_error` 并保留脏态；旧 `view/host/ops.rs::open_save_failure` 有三选一（重试 / 另存为 / 取消），失败枚举为 `SaveAsFailure{NoPicker,Cancelled,Io,Gone}` | **已完成（M7 F-3，`73cafff1`）**：只对写盘失败弹三选一，接缝 `SaveProblem` 分类、`SaveFailureOrigin` 四档、重试按 key；详见 §7.9 |
| F-4 | 工具栏自定义布局渲染消费点未接 | `chrome/toolbar.rs` 仍调 `build(&spec,&ui,…)` 出默认序；`ToolbarItemId::icon` / `mode_icon` 仍在旧 crate（目录冲突见 §0 末） | 随执行类 18 条一起做（用户口径暂缓） |

记录口径：**F-1 在代码里留有缺口注释**（`view/actions.rs`）；F-3 / F-4 无内联注释，本节是唯一记录处，
B-2 开工时按本表逐条销项。**F-2 / F-3 已于 M7 销项**（`ae90f884` / `73cafff1`，详见 §7.8 / §7.9）。

### 7.3 B-2 开工前的已知残留（不是缺口，是待清代码）

1. `services/mod.rs` 的 `pub use editor::ports::*`：`editor_file_dialogs` 已在 B-1b 落地，旧
   `editor::ports::editor_files` 重导可删（调用方已换成新模块）。
2. `assemble` 的 `EditorShared`：`EditorBridge` 只做拖拽/草稿两件事，接缝已覆盖其文档面，
   摘掉后 `editor_service` 字段可整体删除。
3. `project_host.rs` 的 `EditorShared`：project 桥（`is_dirty(cx)` / `sql(cx)`）B-1a 已改成
   接缝优先，旧源兜底在此删除。
4. `sidebar` / `quick_open` 的 `&self.editor_service`：换成 `Shared` 上的接缝或局部字段。

> **本节是 B-2 开工前的快照，保留原文不修改**；四条的实际销项情况见 §7.4 末表。

### 7.4 刀 B-2 四刀纪实与剩余逐条判活（2026-11-30，`a4608be2` 之后）

#### 7.4.1 已入库四刀

| 刀 | 提交 | 做了什么 | 验证 |
|---|---|---|---|
| B-2a | `43880fe6` | Quick Open 纯逻辑回家（`git mv` 旧 `crates/editor/src/quick_open/{model/*,commands.rs}` → `crates/workbench/src/quick_open/`，路径不变、`crate::quick_open::…` use 零改动）；`Action::NewDocument(EditorMode)` → `NewDocument(DocPreset)`；`quick_open/host.rs` 的 mode↔preset 恒等化删除 | workbench lib 258 passed、quick_open 子集 33、门禁 8/8 / 171 |
| B-2b | `23f8b36a` | 项目桥删旧源：`EditorBridge.legacy` 与 `drafts_from` 的 legacy 形参删除，规则改「只认接缝」；`build_host(shared, entity)` 去第三参；草稿属性弹窗「连接 ID→名称」改读 `Shared::connections` | workbench lib 259、门禁 8/8 / 171 |
| B-2c-1 | `664b4a6c` | 接缝新增第 19 条 `reload(key, window, cx)`（照磁盘重载）：`ReloadError{Unknown/NoPath/Read/Store}` + `EditorAdapter::reload` + `AppEditorGateway::reload`；读失败不留「已同步」假状态 | app `--test editor_gateway` 45（+2）、workbench lib 259、门禁 8/8 / 171 |
| B-2c-2 | `a4608be2` | 草稿箱三个编辑器口改走接缝：端口 `dirty_files` / `draft_content(cx)` / `reload_draft(window, cx)` 全部走 `Shared::editor_gateway()`；`SidebarPanel::new` 去掉 `EditorShared` 参数 | scratchpad lib 54、workbench lib 260（+1）、a11y 4、`scratchpad_editor_entry` 1、门禁 8/8 / 171 |
| B-2e | 本刀 | 资源面板 `pick_path` 改走工作台自有 `editor_file_dialogs::pick_open_path()`（与 `lifecycle.rs:776/835` 同一实现，逐字核对等价）；删 `rds_workbench::ResultService` 死导出与 `result_service` 重导（全仓零消费者） | workbench lib 260、门禁 8/8 / 171 |

#### 7.4.2 关键判活结论：剩余不是死代码

`view/lifecycle.rs::assemble` 的 15 条 `attach`（`:112-182`）与 `services/mod.rs` 的 18 条重导
**同生共死**——每条重导的最小消费点就是对应的 attach。因此「删重导」与「删 attach 段」必须同刀；
而 attach 段里**有四条对应仍在用户可见链上的功能，新栈尚无承接**：

| 缺口编号 | 活功能 | 旧侧证据 | 新栈现状 |
|---|---|---|---|
| F-5 | LSP 状态栏（就绪/错误芯片、启动/停止弹窗）与空闲回收 | `view/status.rs:144-220`、`view/actions.rs:297-360`、`view/lifecycle.rs:251 spawn_lsp_reaper` | `editor_services::lsp::LspHub`（`services/src/lsp/mod.rs:85`）已有 `status/statuses/open_docs/stop_if_idle/stop/request_start/can_serve/indicators`；`editor_ui/src/chrome/lsp_indicator.rs` 有 UI 件；**`LspHub` 在 app/gateway 零引用**（只出现在 services 内部与 `tests/lsp_hub.rs`） |
| F-6 | 语义目录快照泵（补全目录每秒刷新） | `view/workspace.rs:327-352` `editor_catalog::pump(&editor_service, &completion)` | `editor_services::sql::{completion,metadata}` 有取数能力，但**「目录快照 → 端口」的泵无对应物**，`editor_catalog` 只有旧 crate 实现 |
| F-7 | 草稿执行回执回写（草稿箱元数据：用没用到哪个连接、成没成） | `services/scratchpad_meta.rs::write_back` + `view/workspace.rs:295-319` 每秒泵，读 `EditorShared::drain_exec_receipts()` | 接缝 **无「执行成功」信号**；`EditorRuntime` 的 exec 事件（`runtime/src/exec/event.rs`）未接到接缝 |
| F-8 | 右栏历史面板（点一条回填编辑器） | `panels/right.rs:111 HistoryView::new`、`panels/right_tabs.rs:254/258` | `editor_runtime/src/history.rs` 只有内容判据（`title_of/entry_of/push/record`），`crates/app/src/editor_ports/history.rs` 有落盘口；**`editor_ui` 无历史视图** |

其余 attach 的处置按「新栈已有对应实现（可退）」/「需逐项核查」两类处理，**尚未逐条实证**，
不在本节下结论——开工前必须逐个看到新栈对应模块的调用链才能删，否则会把功能静默带走。

#### 7.4.3 §7.3 四条残留的实际销项

| §7.3 条目 | 现状 |
|---|---|
| 1. `editor_files` 重导 | **仍留**：调用方已全部换成 `editor_file_dialogs`（`lifecycle.rs:776/835`、`resource_host.rs:221`），但 `editor_files::attach`（`lifecycle.rs:134`）还在给旧宿主注入另存为选择器，故重导随 attach 段退场 |
| 2. `assemble` 的 `EditorShared` | **未销**：`view/mod.rs:144` 字段与 `lifecycle.rs:101` 构造都在，只因 15 attach 仍需要宿主 |
| 3. `project_host.rs` 的 `EditorShared` | **已销**（B-2b）：`EditorBridge` 双源已删，改「只认接缝」 |
| 4. `sidebar` / `quick_open` 的 `&self.editor_service` | **已销**（B-2c-2 + B-2a）：`SidebarPanel::new` 无编辑器参数，`quick_open/host.rs` 改读接缝 |

**结论**：刀 B-2 不能再以「删代码」收尾。剩余部分的正确形态是
**M7 能力重建（F-5..F-8 四项）→ 每项接完即退掉对应 attach 与重导 → 最后整段删 attach + `EditorShared` 字段 + `components/editor_host.rs` → 再删旧 crate**。
在此之前 `cargo tree -p rds-workbench` 含 `rds-editor` 是**预期状态**，不是遗漏。

## §7.5 `assemble` 的 18 条 attach 逐条实证（2026-11-30，销 §7.4.3 条目 2 的判断依据）

### 7.5.1 判定方法（可复现）

判一条 attach 的死活，只看一件事：**它注入的端口槽，有没有被「仍在工作台上屏的视图」读**。

1. 先从 `crates/editor/src/shared/{mod,exec,env_lsp,meta,session,fold,notebook,tx}.rs` 取每个槽的读口名（`channels_port` / `sources_snapshot` / `env_port` / `lsp_service` / `table_key_columns` / `catalog_snapshot_for` / `has_connections` / `connection_options` / `online_ids` / `schemas(` / `channel_availability` / `project_state` / `project_read_only` / `completion_catalog` / `completion_enabled` / `kernel_specs` / `save_session` / `load_all_sessions` / `has_save_path_picker` / `has_export_path_picker` / `insight_column_port` / `analyze_result_set_port` / `persist_result_set_port` / `materialized_result_set_port` / `open_history_port` / `show_document_port` / `reveal_object_port`）。
2. `Grep` 这些读口在 `crates/editor/src` 的命中文件（两次：`channels_port|sources_snapshot|env_port|lsp_service|table_key_columns|catalog_snapshot_for` 得 14 个文件；`has_connections|…|completion_templates` 得 31 个文件）。
3. 命中文件全部落在 `crates/editor/src/{shared,ports,host.rs,view/**}`；**没有一处落在 `crates/workbench/src`**（本仓工作台不调用 `EditorShared` 的读口）。
4. 再反查「工作台 src 里对旧 crate 视图的引用」：`Grep 'editor::view|editor::panels|editor::host|editor::service|editor::shared' crates/workbench` → 28 处，去重后只剩五类：
   - `components/editor_host.rs`（`EditorHost` trait 的 workbench 实现，供 attach 端口转发）
   - `view/mod.rs:144` + `lifecycle.rs:101`（`EditorShared` 字段与构造）
   - `panels/right.rs` + `right_tabs.rs`（`HistoryView`，**活的右栏面板**）
   - `lifecycle.rs:172`（`attach_reveal_object` 的 trait 擦除）
   - tests 五个文件（`editor_exec_real` / `editor_session_real` / `insight_editor_entry` / `history_editor_entry` / `ui_contract`，各用旧面板自建，不经 `assemble`）
5. 因此判据只有一条例外线：**工作台自己的 `view/status.rs`**。它读 `entity.read(cx).lsp`（`:144/201/216`）渲染 LSP 芯片与启停弹窗，`view/actions.rs:296-360` 是回收泵与启停动作——所以「LSP 那一条」是活的，其余槽的读口在 workbench 内**零命中**。

### 7.5.2 18 条实证结果

| # | attach（`lifecycle.rs`） | 注入槽 | 读口命中位置 | 工作台上屏链 | 处置 |
|---|---|---|---|---|---|
| 1 | `editor_exec::attach`（`:112`） | `exec` | `view/host/exec/{scan,execute,connection}.rs`、`shared/exec.rs` | 否（执行已由 app `ExecPump` 承接） | 可退 |
| 2 | `editor_env::attach`（`:115`） | `env` | `view/host/{env,notebook}.rs`、`shared/env_lsp.rs` | 否（且属非 SQL 模式，用户口径不做） | 可退 |
| 3 | `editor_lsp::attach`（`:120`） | `lsp` | **`crates/workbench/src/view/status.rs:144/201/216`**、`view/actions.rs:296-360`、`view/host/*` | **是**（状态栏芯片 + 启停弹窗 + 回收泵） | **已执行退场（M7 F-5，口径 ①：本版如实不提供，见 §7.7）**——状态栏改为恒显示「本版未启用」，不摆启停 |
| 4 | `editor_session::attach`（`:125`） | `sessions` | `view/host/session.rs`、`shared/session.rs` | 否（新栈会话走 `crates/app/src/editor_ports/session.rs`） | 可退 |
| 5 | `editor_files::attach`（`:134`） | `save_path` | `view/host/ops.rs` | 否（B-2e 已切 `editor_file_dialogs`；另存为走 `gateway.save_as`） | 可退 |
| 6 | `editor_connections::attach`（`:144`） | `connections` | `view/host/*`、`shared/meta.rs` | 否 | 可退 |
| 7 | `editor_channels::attach`（`:146`） | `channels` | `view/host/toolbar/*`、`view/host/exec/*` | 否（新栈 `SessionView.channel` 由宿主 `set_channel` 回写） | 可退 |
| 8 | `editor_sources::attach`（`:148`） | `sources` | `view/host/{render,session}.rs` | 否 | 可退 |
| 9 | `editor_insight::attach`（`:150`） | `insight_column` | 旧结果集列头右键 | 否（但属**结果集模块**） | **保留**（用户口径「结果集不要动」） |
| 10 | `editor_insight::attach_result_set`（`:152`） | `analyze_result_set` | 旧结果集右键 | 否（同上） | **保留**（同上） |
| 11 | `editor_history::attach`（`:154`） | `open_history` | `view/host/toolbar/*`（旧工具栏「⟲ 历史」按钮） | 否（右栏 `HistoryView` 的数据走 `HistoryPort`，不读此槽） | 可退（按钮属旧工具栏） |
| 12 | `editor_project::attach`（`:156`） | `project` | `view/host/*`、`view/host/exec/*`（只读拦截） | 否（新栈 `editor_services::sql::executor` 已有「写源库拒绝」四道门；**项目只读这一档是否等价，待核**） | 可退（退前先核只读口径） |
| 13 | `editor_completion::attach`（`:159`） | `completion` | `view/completion.rs`、`view/cell_diagnostics.rs`、`view/host/*` | 否（旧编辑器补全 / 诊断） | 可退，**但 F-6 泵当前唯一数据源**：泵的产出（`set_catalog_snapshot`）也只有旧视图读，故退它等于承认「F-6 未承接」——随 F-6 重建同刀删。**已执行退场（F-6c `cbfdaf1d`，见 §7.6.5）** |
| 14 | `editor_catalog::attach_jump`（`:165`） | `show_document` | `view/host/*`（跳转定义） | 否 | 可退 |
| 15 | `attach_reveal_object`（`:169-176`） | `reveal_object` | 旧结果集「引用」页 | 否 | 可退 |
| 16 | `editor_schema::attach`（`:178`） | `schemas` | `ports/editor_schema.rs`（11 处命中，最集中）+ `view/host/*` | 否（`set_schema` 由宿主回写，数据来自导航缓存） | 可退 |
| 17 | `editor_kernels::attach`（`:180`） | `kernel_port` | `view/host/*`（内核档菜单） | 否（且注入时会**后台探测一次内核**，是实打实的启动开销） | 可退 |
| 18 | `editor_table_keys::attach`（`:182`） | `table_keys` | `view/host/results/export.rs`（导出 SQL Updates） | 否（旧结果集导出视图） | 可退，但属结果集域，随结果集模块一起处理 |

### 7.5.3 由实证得出的两条硬结论

1. **可退 13 条**（#1、2、4、5、6、7、8、11、12、14、15、16、17）+ 两条随 F-6（#13）与结果集域（#18）后置。
   这 13 条的共同特征是「注入的端口只有 `crates/editor/src/view/**` 读」，而该目录在工作台上屏链上只剩 `HistoryView`（它不读这些槽）。
   **退掉它们不改任何可见行为**——因为这些端口背后没有屏幕。
2. **`EditorShared` 字段本身要留到 F-6 之后**：`view/workspace.rs:335-341` 的目录泵仍用 `editor_service` 与 `editor_completion`，
   而 #3 的 LSP 字段（`View.lsp`）与 `#3` 的 attach 同生共死。所以「整段删 attach」的边界不是一刀切：
   **先退 13 条（本刀）+ F-6 重建后退 #13 + F-5 重建后退 #3 → 最后才删 `EditorShared` 字段与 `components/editor_host.rs`**。
   #9/#10/#18 属结果集域，等主分支融合后再动（用户口径）。

### 7.5.4 退 13 条的前置条件与落地（2026-11-30 已执行，`c1158cbd`）

- `EditorShared::new()` + `open(untitled(""))` 仍须保留：`view/status.rs` 与目录泵经 `View` 字段间接需要它（#3 未重建前 LSP 端口挂在同一个 `EditorShared` 上）。
- `components/editor_host.rs` 仍须保留：`editor_insight::attach`（#9/#10）与 #3 的端口都持它。
- 待退的 13 条对应的 `services/mod.rs` 重导**不得同刀删**：`editor_host.rs` 与 tests 五个文件仍直接 `use editor::ports::*`（tests 自建面板）。
  重导随最后一刀（`EditorShared` 字段退场）一起删。

**落地实测（`c1158cbd`）**：`cargo check -p rds-workbench --all-targets` → Finished（无新增 warning，唯一是 `rds-analytics-resource` 既存 never used）；
`cargo test -p rds-workbench --lib -j 1 -- --test-threads=1` → **264 passed / 0 failed**（不回归）；`--test a11y_roles` → 4；`--test scratchpad_editor_entry` → 1；
`tools/editor-gates.ps1` → 8/8 PASS，扫描 .rs 171（不变）。三条前置全部遵守。
实际改动只有一个文件（`crates/workbench/src/view/lifecycle.rs`）：删 13 段注入与 `fed_source` 局部，其余按 7.5.4 原样保留。

### 7.6 诊断链重建（F-6 三刀：判据 → 承载 → 注入）与 #13 退场

#### 7.6.1 旧链的三段与真缺口

旧 `editor_catalog::pump` 每秒做三件事：活动文档 → `connection()` → `catalog_snapshot(conn)` →
`editor.set_catalog_snapshot(doc_id, snapshot)`；`retain_catalog_snapshots(&alive)` 清残留；注释明写
「只推活动文档、非活动最多旧 1s、目录未载好推 `None`、关文档清残留」。产物只被旧编辑器扫描线程消费
（红波浪线）。

新栈两侧都早已存在：

| 段 | 新栈已有物 | 位置 |
|---|---|---|
| 渲染层 | `Layer::Diagnostics` / `DiagnosticLevel` / 五层 `ORDER`，`Diag` + `normalize` / `at` / `summary` / `to_decorations` / `offset_of` | `editor_ui::body::{decorations,diagnostics}` |
| 判据内核 | `diagnose(sql, dialect, &[CatalogTable])`（只报 `unknown_table` / `unqualified_column`，裸 `*` 跳过裸列） | `crates/sql/src/semantic.rs` |

**真缺口是中间的产出层与注入链**：词法层判据（括号 / 美元引号 / 未闭合）在旧实现里是独立一层
（`face_diag.rs` 299 行），而目录快照 → 判据 → 上屏这条线在新栈没有任何一环。

#### 7.6.2 三刀与各自的合同

| 刀 | 落点 | 判据 | 合同 |
|---|---|---|---|
| F-6a（`4be6bc93`） | `services/src/sql/diagnostics.rs`（约 380 行） | 旧 `face_diag` 判据整段迁入：`SCAN_MAX_BYTES` / `PROBE_BUDGET` / `SqlDiag` + `level_hint` → `DiagLevel` 四值自有 | `--test sql_diagnostics` 14 条 |
| F-6b（`075d9f70`） | `ui/src/body/mod.rs` + `panel/view.rs` | 诊断写成内核 `DiagnosticSet`（`element.rs` 的 `wavy` 路径渲染），ui 不自绘 | `--test diagnostics_flow` 3 条（窗口级） |
| F-6c（`cbfdaf1d`） | 接缝第 22 条 + `services::sql::diagnostics::diagnose_catalog` + `AppEditorGateway::{attach_diagnostics,pump_diagnostics}` + `workspace::ensure_catalog_pump` 改向 | 工作台每秒只喊一声 `refresh_diagnostics`；判据 / 目录 / 映射 / 上屏全在 app 侧 | services +3、app +3（窗口级） |

#### 7.6.3 接缝只开一条无参触发口（为什么）

- 门禁 ② 不许工作台 import 编辑器 crate。若把 `Vec<SqlDiag>` 或 `Vec<Diag>` 经接缝递过去，就得在
  `editor_seam` 里复制一份 UI 无关的同形结构 —— 那就是第三套诊断类型（model 的、ui 的、接缝的）。
- 工作台对诊断**没有任何自己的判断**：不排序、不合并、不筛选，它只是时钟。所以接缝收口为
  `fn refresh_diagnostics(&self, cx: &mut App)`，注释写死三条口径：
  ① 只算活动文档（与旧 `editor_catalog::pump` 一致）；② 无目录不做语义（只跑词法层）；
  ③ 实现方须按文本指纹与目录代际跳过（否则状态栏每秒抖一次）。

#### 7.6.4 注入链的事实（`cbfdaf1d`）

- **目录来源**：`CatalogCache`（与补全共用，TTL 5 分钟）+ `Lookup` 三态；`Expired` 且已在途返回 `None`
  目录（只跑词法层，不报语义）——与旧「目录未载好推 `None`」同一取舍。`generation_of` 进指纹，
  目录换代（`commit` 新代际）会触发重算。
- **指纹**：`DocKey` + `text_len` + `text_hash`（`DefaultHasher`，非加密用途）+ `catalog_generation`；
  四者全同即 return，不调 `set_diagnostics`，因此不 emit `StatusChanged`。
- **预设分流**：活动 face 不是 `DocPreset::Sql` 直接 return 并**清指纹**（切回 SQL 时要重算一次）。
- **端口**：`attach_diagnostics(Arc<dyn ConnectionPort>, Arc<dyn MetadataPort>)`，与 `EditorAdapter`
  共用同一份 `Arc`（两处读的必须是同一套连接与元数据）；端口未装时 `pump_diagnostics` 直接返回，
  不写空诊断（"没装端口"与"诊断为空"不能混成同一件事）。
- **语义开关**：`engine::sql::prefs().semantic_diagnostics`（app 已依赖 `engine`，`engine::sql` 即
  `pub use rds_sql::*`，不新增 `rds-sql` 依赖）。

#### 7.6.5 #13 退场（本刀执行）

| 项 | 处置 | 依据 |
|---|---|---|
| `editor_completion::attach` 两行 | 删 | F-6c 之后补全端口无读者（新栈补全走 `CompletionPort`，不读旧槽） |
| `WorkbenchView.editor_completion` 字段 + `use` | 删 | 同上；`HistoryView::new(window, cx)` 不依赖 `EditorShared` |
| `WorkbenchView.editor_service` 字段 + 构造初始化 | 删 | 实测 `git grep 'editor_service' -- crates/workbench/src` 只剩 `lifecycle.rs:101` 的**局部变量**与 attach 实参（#3/#9/#10/#18 仍要它），**没有 `self.editor_service`**；字段留着只会持续报 `field never read` |
| 旧 `EditorShared` 实例 | #3 退场前由 `lsp` 字段的 `WorkbenchLsp{ editor }` 持有；**F-5 退 #3 后不再有字段持有它**，现场只剩局部变量 | #3 已退（§7.7）；`assemble` 的局部 `editor_service` 仍被 #9/#10/#18 三条 attach 需要，B-2 整段删时一起清 |

**重导未同刀删**：`crates/workbench/src/services/mod.rs:34` 的 `pub use editor::ports::editor_completion;`
仍存在（tests 与旧视图重导），归 B-2 整段删 ports 时一起清；本刀只退"注入与字段"，不退重导。

**已知退化风险（已随 F-5 消失）**：F-6c 时 `spawn_lsp=false` 的路径下 `lsp=None` → 旧 `EditorShared`
在 `assemble` 返回后即被 drop，属"没有测试依赖、但观感上像还活着"的隐患。**F-5 退 #3 后
`WorkbenchLsp` 与 `lsp` 字段都不存在了**，这个"某条装配档位会让旧共享态提前 drop"的分叉也随之消失：
现在真机与测试走同一条 `assemble`，`editor_service` 是纯局部变量、生命周期只覆盖装配期，
#9/#10/#18 三条 attach 拿的是 `clone()` 后的 `Rc`。

#### 7.6.6 仍未闭合的三处（不隐瞒）

1. **`EditorBody::decorations()` 无生产消费者**（只有测试读）。波浪线真正画出来走的是内核
   `EditorState` 的 `DiagnosticSet`（`vendor/gpui-base/src/input/base/element.rs:3347-3384`），
   `Decorations` 那条路目前是并行产物；"是否另需把 `Decorations` 交给内核"属未确认项。
2. **语义层级别口径**（词法 Error / 语义 Warning）是依据"目录可能被 `MAX_OBJECTS` 截断"自行定的，
   用户未逐字确认。
3. **非活动文档不更新**：切走一秒内旧诊断仍在画面上（与旧实现一致），切换时不清空 —— 若将来要
   "切走即清"，在 `pump_diagnostics` 的非 SQL 分支里补 `set_diagnostics(vec![])` 即可（本刀刻意不做，
   避免切换时闪一次空画面）。

### 7.7 语言服务退场（M7 F-5，口径 ①：本版如实不提供）

#### 7.7.1 为什么不是"重建"，而是"如实不支持"

原计划（§7.5.2 #3、台账"下一个任务"）是「`LspHub` 管理器驱动 + 状态栏换源，接完退 #3」——即把 Python
语言服务（`.py` → `jedi-language-server`）重新拉起。取证后这条计划不成立，四条事实：

1. **旧端口的唯一消费者已不在屏幕上**：`crates/editor/src/ports/editor_lsp.rs`（634 行）的 `LspPort` 实现
   只被旧 `EditorHostPanel` 调用；该面板自刀 B-1b（`20df6513`）起不再上屏，工作台渲染的是新 `EditorView`。
   所以对用户来说，这条 LSP **现在就已经是"关着的"**，不是"能用但没迁"。
2. **新栈缺的是进程宿主，不是状态机**：`crates/editor/services/src/lsp/{mod,caps,client,framing,launch,positions}`
   已有 `LspHub` 四态状态机、消息构造/解析、`launch` 计划与 UTF-16 位置换算，**没有**拉进程、写 stdin、
   读线程、握手这一层（runtime 也只有 exec / notebook / output）。补齐约 300 行，且要新装配 + 接缝。
3. **新面板没有 LSP 消费点**：SQL 模式的补全走 `services::sql::completion`（目录驱动），hover 没有 provider
   接线，跳转定义 / 引用在接缝里没有口（§7.5 #14/#15 已退）。服务起来了，没有一处界面会用。
4. **口径边界**：用户锁定「只有 SQL 模式需对齐 DBeaver」；按旧设计 D11，SQL 模式**不引** LSP。所以这条
   服务唯一的可能落点是通用模式的 `.py` 文档，而通用模式本版不做。

结论：完整重建的产出是"一个常驻子进程 + 一套无人调用的通道"，与"如实说明未启用"相比，前者是**假装支持**。
用户拍板口径 ①：本版不提供，删端口，状态栏如实显示。

#### 7.7.2 退 #3 的逐项处置

| 项（改动前位置） | 处置 | 依据 |
|---|---|---|
| `services/mod.rs:44` `pub use editor::ports::editor_lsp;` | 删 | 该重导的全部读者都在工作台内，此后零引用（`git grep 'editor_lsp' crates/workbench` 仅剩注释） |
| `lifecycle.rs:118-122` `let lsp = if spawn_lsp { Some(editor_lsp::attach(..)) }` | 删 | 端口没消费者；"按需启动"这套机制随之失去对象 |
| `lifecycle.rs:98` `assemble(shared, spawn_lsp, cx)` 的 `spawn_lsp` 参数 | 删（两处调用点同改） | 端口已无，档位无意义；真机与测试回到同一条 `assemble`，`new_for_test` 不再需要"躲测试副作用"的注释 |
| `view/mod.rs:171` `lsp: Option<Rc<WorkbenchLsp>>` | 删 | 现场唯一读者是状态栏与泵 |
| `view/mod.rs:173` `lsp_reaper: Option<Task<()>>` + `:175` `last_lsp_epoch: u64` | 删 | 没有进程可回收、没有状态会变 |
| `view/actions.rs:296-331` `spawn_lsp_reaper` / `sync_lsp_epoch` | 删 | 同上（1 s 空闲回收 + 状态版本轮询） |
| `view/mod.rs:48` `use crate::services::editor_lsp::{LspBlock, WorkbenchLsp};` | 删 | 类型不再跨 crate 引用（见 7.7.3） |
| `crates/editor/src/ports/editor_lsp.rs`（旧 crate 内） | **不动** | 属 M6b 整包删 `crates/editor/src`；本刀只断开工作台对它的依赖 |

`EditorService` 的 **`editor_service` 局部变量仍保留**：`editor_insight::attach`（#9/#10）与
`editor_table_keys::attach`（#18）还要它，三条属结果集域（用户口径「结果集不要动」）。

#### 7.7.3 状态栏换源：恒显示「本版未启用」，判据留在本层

| 决策 | 做法 | 理由 |
|---|---|---|
| 状态项是否保留 | **保留**（由「未接端口就不摆」改为**恒摆一项**） | 静默消失会让用户以为"这功能本来就没有"；保留一项 + 如实文案是"能力位存在、本版未启用"的最短表达 |
| 类型归属 | 在 `view/status.rs` **自持** `LspBlock`（`Manual` / `StartFailed(String)` / `Crashed(String)` / `NotAvailable`） | 门禁 ②「工作台不得 import 编辑器 crate」；`editor_model::contract::lsp::LspStatus` 跨不过这条线。状态栏要的只是"哪个原因配哪个图标 / 前缀"的纯展示判据 |
| 判据是否精简 | **保留五档**（就绪 / 启动中 / 已停止 / 启动失败 / 崩溃 / 本版未启用） | 这块文案口径先冻结，将来接驱动时不用从零重写；`ui_contract` 逐档断言（含新增 `NotAvailable` 一条） |
| 启停控件 | **删**（浮层不再有「启动 / 停止」） | 没有驱动就没有可启停的对象；摆两个永远 disabled 的按钮是假入口 |
| 浮层内容 | 状态行 + 两句原因：Python 服务尚未接入本版；SQL 模式不用外部语言服务、诊断走本地判据 | 用户点开时能当场看懂"为什么没有"，不必去翻文档 |

#### 7.7.4 将来接回的条件（写死，免得下次又从零论证）

接回 Python 语言服务的前提是三件**同时**成立，缺一件就还是"服务起了没人用"：

1. 新面板出现 LSP 消费点（补全 / hover / 跳转定义任一）——例如通用模式编辑器或 `.py` 文档被重新纳入范围；
2. 接缝出现对应口（按 §7.6 的口径：**只递"触发"，不递协议类型**，如 `hover_at(offset)` 返回已渲染文本，
   或让 app 侧网关持有 LSP 会话、工作台只发坐标）；
3. runtime 补进程宿主（拉进程 / stdin 写 / stdout 读线程 / `initialize` 握手 / 退出回收），复用时直接
   `services::lsp::LspHub` 现成的四态机与 `framing`。

#### 7.7.5 同刀修掉的两条既有断言债（不隐瞒）

`crates/workbench/tests/ui_contract.rs` 有两条测试在 B-2 各刀之后**一直是红的**，原因是各刀只跑
`--lib`（264 套件），integration 目标 `ui_contract` 没进那一轮的全量口径：

1. `shared_fields_are_whitelisted`：`Shared` 已多出 `doc_command_slot` / `doc_meta` / `editor_gateway` /
   `stale_publish_dialog` 四字段（B-2f / B-1b 主刀 / B-2 系列各刀新增），白名单没跟。
   本刀补齐，并按该测试自己要求的「判定归属」写进 `docs/architecture/layout/panels-modules.md` §3
   （四条均为**宿主级插口，不跨模块**）。
2. `view_layer_has_no_raw_size_literals`：`view/lifecycle.rs:863` 的 `.w(px(420.0))`（关闭文档对话框）。
   本刀改为 `workbench_shell::ui::DIALOG_CLOSE_DOC_WIDTH`（26.25 rem）；因 `Dialog::w` 只吃 `Pixels`，
   调用侧写 `px(ui::DIALOG_CLOSE_DOC_WIDTH * ui::BASE_FONT_SIZE)`——`px(` 后跟标识符，不触发该测试
   只拦「`px(` 后直接跟数字」的判据。

流程补一条：**改到 `crates/workbench/**` 时必须跑 `--test ui_contract`**，不能只跑 `--lib`。

#### 7.7.6 实测（M7 F-5）

`-p rds-workbench --test ui_contract` **10 passed**；`-p rds-workbench --lib` **264 passed**（0 warning）；
`-p rds-workbench --test scratchpad_editor_entry` 1；`--test a11y_roles` 4；
`-p rds-app --test editor_gateway` **49 passed**；`tools/editor-gates.ps1` → 8/8 PASS，扫描 .rs **174**。


### 7.8 大文件档位（M7 F-2）

#### 7.8.1 判据早已存在，缺的是唯一消费点

`editor_model::limits::{LARGE_FILE_BYTES, HUGE_FILE_BYTES, FileTier, FileTier::for_size,
read_only()}` 与 7 条断言在 M1-9 就已齐备（现 8 条），全仓却**零消费点**。这不是判据没做，
而是「谁来问」的问题：档位的输入是**文件大小**，而唯一有路径的地方是 `EditorAdapter::open_file`。

判档时机因此只能定在**打开那一刻**。`contract::svc::FilePort` 早有 `size(&path)`，其注释原文
就是"档位吃 size"——本刀不新增端口能力，只把这条已有契约接上：

- `size().map(FileTier::for_size).unwrap_or(FileTier::Normal)`：取不到大小按常规档，
  让随后的 `read` 报真实错误，而不是先编一个"大文件"再失败。
- 判档在 `read` **之前**，这是一切的前提（见下一条）。

#### 7.8.2 Huge：不读盘，而不是"读进来再标记只读"

`content = if tier.read_only() { String::new() } else { read }`，且**不** `text.set_text`——
视图保持空文本，不伪造一份"读出来是空的"内容。

"写回即清空文件"由三道既有/新增的门拦住：

1. `save` / `save_as` 开头本来就有 `if view.read_only` 拦截（M5-3b-2 落的面字段），
   `read_only = 调用方只读 || tier.read_only()` 把它接上，无需改这两个方法的逻辑。
2. `reload` 新增 `if tier.read_only() { return Err(ReloadError::Unloaded) }`——
   否则用户点一次"照磁盘重载"就把 200 MiB 读进内存，Huge 档等于没设。
3. `DocView.tier` 随文档一起存：档位是**打开时的事实**，重算需要再问一次 `size`，本版不重算。

#### 7.8.3 Large：真实的降级只有诊断

旧 `limits` 对 Large 的语义是"关重能力"（折叠、补全、诊断）。在新栈里：

- **诊断**有消费点（F-6 链），且每一拍都要全文重扫 → 本刀接通 `accepts_diagnostics()`（仅 Normal）；
- **折叠**的候选由 `model::fold::spans` 算，但 Large 档从不需要折叠重建（折叠是用户动作驱动的，
  没有"打字每拍重算"的路径），故无降级可关；
- **补全**在 F-6c 已随 #13 退场，新栈没有补全消费点。

因此 `notice()` 只承诺"已关闭打字期诊断"，**不写"已关闭补全"**。`file_tier.rs` 的
`notices_name_the_degradation_that_actually_happens` 显式断言 Large 文案**不含**"补全"——
文案不能比实现多说一件。

#### 7.8.4 提示上屏：两档，位置不同

- **Large**：只进面板状态栏的档位段（`Slot::Left`，段 tone `Muted`）。注意 `tone_for` 取段内
  **最重**色调（`Muted` 权重最低），标题段是 `Normal`，所以整段仍是 `Normal`——文档可编辑，
  不该因为"大"就染成警告色。档位段自身 `Muted` 这一点由 `segments()` 逐段断言，不只断整段。
- **Huge**：额外在工具栏与正文之间挂 `Alert::warning("editor-file-tier-notice", …).banner()`，段 tone `Warning`。
- **全局状态栏不塞档位**：其注释已写死"文档级上下文归编辑器自身状态栏"，两处都放会重复。

#### 7.8.5 跨 crate 的落点：接缝自持，app 一处翻译

门禁 ② 不许 `rds-workbench` 依赖 `editor_model`，所以：

- 接缝自持 `DocTier{Normal,Large,Huge}` + `label()` + `read_only()` + `accepts_diagnostics()`；
- `DocumentFace` 加 `tier` 与 `notice: Option<String>`（提示文案由适配器给，工作台不重写）；
- `face_tier(FileTier) -> DocTier` 是 app 侧**唯一**翻译点，三档一一列举、无 `_ =>` 兜底。

#### 7.8.6 诊断门的位置是有意为之

`pump_diagnostics` 里的 `if !active.tier.accepts_diagnostics()` 放在 **SQL 预设门之后、
`catalog_snapshot` 之前**。因此大文件不仅不产诊断，**连目录都不载**——合同用目录载入计数
`== 0` 断言这一点（只看"没有诊断"是分不出"算了没推"还是"根本没算"的）。

#### 7.8.7 实测（M7 F-2）

`-p rds-editor-model --test file_tier` **8 passed**；`-p rds-editor-ui` **192 passed**（191 + 1）；
`--test chrome` 14；`-p rds-workbench --lib` **264 passed**；`--test scratchpad_editor_entry` 1；
`--test ui_contract` 10；`-p rds-app --test editor_gateway` **52 passed**（49 + 4：
Huge 不读盘 / Large 照常读 / Normal 门槛下界 / Large 跳过诊断且目录零载）；
`tools/editor-gates.ps1` → 8/8 PASS，扫描 .rs **174**。

#### 7.8.8 仍缺（如实登记）

Huge 档只给了文字建议（"请用外部工具查看，或截取片段后再打开"），**没有可点的动作入口**
（重载 / 打开所在文件夹 / 截取片段都不存在于新栈）。要做需先有"截取片段"这条产品路径的定义。

### 7.9 F-3 写盘失败二次确认（M7，`73cafff1`）

旧实现是 `view/host/ops.rs::open_save_failure` + `view/dialogs/confirm.rs::open_save_failure_confirm`：
失败经 `SaveAsFailure{NoPicker,Cancelled,Io,Gone}` 分类，只有 `Io` 走到三选一（重试 / 另存为 / 取消）。
新栈原样搬了意图，但判据落在接缝的 `SaveProblem` 上。

#### 7.9.1 为什么"只对写盘失败弹框"是判据而不是简化

`SaveError` 五个变体的重试价值不同：

| 变体 | 场景 | 重试的结果 |
|---|---|---|
| `Write(ContractError)` | 目录不可写 / 文件被占用 / 编码失败 | **可能有不同结果**（占用会释放、权限可恢复）→ 值得弹 |
| `ReadOnly` | 存档本体 / 项目只读 | 永远是同一句拒绝 → 不弹 |
| `NoPath` | 新建查询 / 未命名草稿 | 重试也长不出路径，该走"另存为" → 不弹 |
| `Unknown(id)` | 面板还没挂上 | 面板不在，重试找不到对象 → 不弹 |
| `Store(StoreError)` | 字节已落盘、登记失败 | 再写一遍只覆盖同一内容 → 不弹 |

四类"不弹"全部只上状态栏（`say_error`），文档保持脏态——不粉饰保存成功。

#### 7.9.2 契约位置：分类归适配器，判断归工作台

- 接缝 `editor_seam.rs`：`SaveProblem{ReadOnly,NoPath,Write,Other}` + `is_write_failure()` /
  `reason()` / `Display`；`save_as -> Result<(),SaveProblem>`、`save -> Result<PathBuf,SaveProblem>`。
  工作台因此**不需要知道** `SaveError` 有几个变体（也不 import `editor_*`，门禁 ②）。
- app `save_problem(error) -> SaveProblem`：先 `error.to_string()` 拿到完整句，再按 `matches!` 分类。
  顺序重要——先分类后 `to_string()` 会丢 `Write(ContractError)` 里的原始原因。
- `text_of` 缺失（面板还没挂）→ `SaveProblem::Other("这份文档还没有面板：…")`。

#### 7.9.3 顺带修掉的双前缀

`SaveError::Write` 的 Display 是 `保存失败：{error}`，工作台此前又拼一层
`format!("保存失败：{reason}")` → 用户实际看到「保存失败：保存失败：权限不足（…）」。
现在 Display 是唯一拼接口，工作台直接 `problem.to_string()`；`save_problem_tests` 断言不回归。

#### 7.9.4 `SaveFailureOrigin` 为什么是四档而不是两个布尔

两维：**随后要不要关**（关闭流程 vs `Ctrl+S`）× **写回原路径 vs 换新落点**。

| 变体 | 入口 | 重试回到 |
|---|---|---|
| `SaveThenClose` | 关闭确认「保存」 | `save_then_close`（写盘成功才关） |
| `SaveAsThenClose` | 关闭流程里的另存为 | `save_then_close_as`（选路径成功才关） |
| `Save` | `Ctrl+S` | `save_document`（写盘成功不关） |
| `SaveAs` | `Ctrl+Shift+S` / 无路径时的另存为 | `offer_save_as`（重选路径） |

`after_save_as()` 只把"覆盖原路径"翻成"换新落点"，**关不关跟着原来那条路**。
布尔对会在这个维度上翻错：把"另存为成功 → 关"翻成"不关"，用户以为关了其实没关；
反之则会在保存成功后关掉用户正在看的文档。有单元测试钉这四条映射。

`SaveAs` 档重试**必须重新选路径**：用户刚被"原路径不可写"拒绝，若重试还往同一个地方写，
按钮就成了摆设。

#### 7.9.5 重试按 key，不按活动文档

`open_save_failure` 把 `DocKey` 与 `WeakEntity<WorkbenchView>` 一起捕进三个按钮的闭包。
重试落在"当初失败的那一份"上——对话框弹出后用户完全可能切 tab，按活动文档重试会写到
另一个文件里（这是数据事故，不是体验问题）。`save_document(key, …)` 与
`save_active_editor(window, cx)` 因此拆成两层，后者只负责"当前是哪一份"。

#### 7.9.6 对话框形态

`open_save_failure`：标题「保存失败」，正文三段（`「{title}」保存失败。` / 原因（`cx.theme().colors.danger`）/
`文档仍处于未保存状态（改动不会丢失）。`（`muted_foreground`）），footer 三按钮
「取消保存 / 另存为… / 重试」（`save-fail-cancel` / `save-fail-save-as` / `save-fail-retry`）。
宽度走新常量 `workbench_shell::ui::DIALOG_SAVE_FAILURE_WIDTH = 22.5`（rem），调用侧
`px(ui::DIALOG_SAVE_FAILURE_WIDTH * ui::BASE_FONT_SIZE)`——`Dialog::w` 只吃 `Pixels`，
`rems()` 返回 `Rems` 不能用，所以换算基准统一在 `BASE_FONT_SIZE` 这一处。

#### 7.9.7 实测（M7 F-3）

`-p rds-workbench --lib` **265 passed**（264 + 1）；`--test scratchpad_editor_entry` 1；
`--test ui_contract` 10；`-p rds-editor-ui` 全 target **192 passed**；
`-p rds-app --lib` 新增 `save_problem_tests` **2 passed**；
`-p rds-app --test editor_gateway` **53 passed**；`cargo check -p rds-workbench -p rds-app` → exit 0
（仅 `rds-analytics-resource` 一条既有 warning）；`tools/editor-gates.ps1` → 8/8 PASS，扫描 .rs **174**。

同刀暴露的一条"假绿"：`the_second_tick_skips_an_unchanged_document` 的 `#[gpui_kit::test]`
被粘连在前一行文档注释末尾（编译器报 "function is never used"），**该用例从未执行过**。
拆开后真跑并通过（52 → 53）。这是编译器 warning 直接指出的漏测，登记在此以免再犯。

#### 7.9.8 仍缺（如实登记）

- 三个按钮的**实际点击路径**没有 headless 覆盖：`SaveProblem` 分类与 `after_save_as` 映射有单元
  证明，但"点『另存为…』真的会打开文件对话框并重走那条路"要真窗口（`window.open_dialog` 的
  footer 闭包在 headless 下拿不到可点击的按钮节点）。
- Huge 档仍缺动作入口（承 §7.8.8，未在本刀处理）。

### 7.10 F-8 历史面板（M7，`c2889c35` + 本刀）

矩阵 §4 的「能力缺口 1 = 历史面板（服务现成、UI 无）」在此闭环。旧实现是 `crates/editor/src/view/history.rs`
（1081 行，行为面 82–384 / 渲染 384–654 / 空态与 meta 656–697 / 窗口测试 709–1078）与
`crates/editor/src/support/history.rs`（478 行判据）。判据平移与新 UI 分成两刀。

#### 7.10.1 为什么契约先动（F-8a `c2889c35`）

冻结面的 `HistoryPort` 只有 `recent(limit)` / `record(entry)` —— 那是**执行路径**的窄接口（刚跑完一句、
记一条、看最近几条）。面板要的是筛选 / 翻页 / 删单条 / 清空，窄接口一条都做不到，所以扩到 5 方法：

| 方法 | 读者 | 说明 |
|---|---|---|
| `recent(limit)` | 执行路径 | 最近 N 条 |
| `record(entry)` | 执行路径 | 记一条（去重归实现方） |
| `page(&HistoryQuery, limit, offset)` | 面板 | 最新在前，`offset` 供「加载更多」 |
| `remove(&str)` | 面板 | 删单条（勾选批量删除逐个走它） |
| `clear()` | 面板 | 清空 |

**不合成一个方法**：执行路径每次都得填三个空条件，而面板需要"条件 + 分页"这一对参数。两套读法
服务两类读者，注释写在 trait 头上，避免下一个人"顺手统一"。

形状（`HistoryItem` 14 字段 / `HistoryQuery` 三条件 / 七条文案纯函数）放 `model/src/history.rs`，
**文案在 model 就定型、UI 不再拼串**：同一个「返回 1,204 行」若由两处各拼一次，改口径必然漏一处。
`meta()` 是第二行唯一拼接口（时间 · 耗时 · 行数 · 来源 · 驱动 · 参与源 · 血缘 · 失败原因）。

#### 7.10.2 视图（`ui/src/history/{mod,render}.rs`）

| 区域 | 实现 | 与旧版差异 |
|---|---|---|
| 搜索 | `Input` + 占位「搜索历史…」，`InputEvent::Change` → `set_keyword` | 一致 |
| 成败筛选 | `TabBar::segmented()` 三档（全部 / 成功 / 失败） | 一致 |
| 库类型筛选 | 下拉硬编码 6 + 全部（`sqlite`/`mysql`/`postgres`/`duckdb`/`oracle`/`mssql`） | 一致（旧版也是硬编码一份库类型） |
| 驱动筛选 | 候选**只来自已载入的行**，排序去重 | 一致（插件驱动是用户自己装的，硬编码清单是假的） |
| 批量删除 | 勾选后出现「删除选中 (n)」 | 一致 |
| 单条操作 | `suffix` 删除按钮 + 右键（复制 SQL / 删除该条） | 一致 |
| 打开 | 单击勾选 / 双击重放（`click_count >= 2`） | 一致 |
| 翻页 | `load_more`，`has_more = 取回条数 == PAGE_SIZE(200)` | 一致 |
| 空态 | 失败 → `Alert::error(..).banner()`；未载完 →「正在读取历史…」；无匹配 →「没有匹配「x」的历史」；真空 →「暂无历史记录——执行过的 SQL 会出现在这里」 | 一致（失败从"灰字"改为 `alert` 组件，见门禁「组件选型禁手搓」） |
| 元素身份 | `ListItem::new(format!("history-item-{}", id))` | **改**：旧版可以用下标，新版一律业务 id——删一条后下标全体前移，元素身份会串 |

#### 7.10.3 挂载：工厂闭包（门禁 ② 的硬约束）

`rds-workbench` 不得依赖任何 `editor_*` 新 crate，所以面板实体只能归 `rds-app`。做法与既有
`PanelFactory` 同一手法：

- `editor_seam::HistoryPanelSlot = Rc<RefCell<Option<HistoryPanelFactory>>>`，
  `HistoryPanelFactory = Rc<dyn Fn(HistoryReplay, &mut Window, &mut App) -> AnyElement>`；
- `Shared::install_history_panel(factory)` / `Shared::history_panel()`，未装时 `None`；
- `app/src/history_panel_install.rs::factory(port)` 持 `Rc<RefCell<Option<WeakEntity<HistoryPanel>>>>`：
  `upgrade()` 成功就 `set_replay` 复用，失败就 `cx.new(..)` 新建并写回 `downgrade()`；
- `panels/right.rs::render_history_panel` 每帧构造 replay 再取工厂；`None` 时给文本空态
  「历史面板未装配（宿主未接入编辑器）」，不 panic。

**为什么不是 `downgrade()` 省掉一层**：`Shared` 是若干 `Rc<Cell/RefCell>` 字段的组合，不是单一 `Rc`，
没有 `Weak` 可拿。replay 因此每帧新建，闭包捕获 `Shared` clone（字段共享同一底层，跨帧有效）。

#### 7.10.4 刷新时序：写方 bump + 读方 1 秒泵

历史文件全局一份、多宿主共享，所以版本号放**契约层**（`editor_model::history::REVISION: AtomicU64`，
`revision()` / `bump()`），不放在某个面板里：

- app 的三个写口（`record` / `remove` / `clear`）**成功后** `bump()`，失败不 bump
  （失败没改变文件，读方不必重读）；`with_hooks` / `with_panel_hooks` 不 bump（只是装钩子）。
- 面板 `ensure_pump`：`cx.spawn` + `background_executor().timer(1s)` 循环，`refresh_if_stale()`
  在版本变化时回第一页重读；`loaded_revision` 记的是"最后一次成功读盘的版本"。
- 没有版本号只剩两个都站不住的选项：每帧读盘（面板一开就持续 I/O），或永不刷新（别处删了记录，
  面板还显示旧列表）。

#### 7.10.5 两处缺陷（全量测试暴露，均已修）

1. **删除顺序不确定**：`remove_selected` 首版 `self.selected.iter().cloned()` —— `HashSet` 的哈希种子
   每进程不同，同一勾选集合两次运行给出不同次序（单独跑绿、全量跑红，报
   `["rec-3","rec-1"] != ["rec-1","rec-3"]`）。改为按**列表排列**决定顺序，翻页前勾上而已滚出列表的
   项排在最后补上（不漏删）。远端若按顺序落删除，用户看到的撤销次序不该随运行而变。
2. **`meta()` 丢失败原因**：旧 `history_meta` 末尾 `parts.push(error)`，首版 `meta()` 漏了它 ——
   单条失败只剩"预览变红"，没有"为什么失败"。已补回，`--test history` 断言
   `"刚刚 · 12 ms · 返回 1,204 行 · MYSQL · no such column: nope"`。

#### 7.10.6 实测（M7 F-8）

`-p rds-editor-model --test history` **9 passed**（含 meta 失败段）、`--test contract_ports` 3、
`--test public_surface` **14 passed**（13 + `history_surface_is_frozen`：14 字段构型 + `meta()` 文案 +
关键词 trim + 五方法可引用 + 版本号单调）；`-p rds-editor-ui --test history_panel` **9 passed**（新）、
`-p rds-editor-ui` 全 target **201 passed**；`-p rds-workbench --lib` **266 passed**
（+`history_slot_is_empty_until_assembled_and_shared_across_clones`）；`-p rds-app` 全 target **243 passed**；
`cargo check -p rds-editor-model -p rds-editor-ui -p rds-workbench -p rds-app --tests` → exit 0
（仅 `rds-analytics-resource` 1 条既有 warning）；`tools/editor-gates.ps1` → 8/8 PASS，扫描 .rs **179**。

一次环境噪声：`-p rds-app` 全量首轮 `editor_adapter` 目标 rustc 报
`memory allocation of 1458192 bytes failed`（OOM，非代码问题），可用内存 6.44 GiB 后单跑该 target
与全量重跑均 exit 0。

#### 7.10.7 仍缺（如实登记）

- 「清空全部」**无二次确认**（旧实现也没有；本刀口径是全量迁移，不趁机加新产品行为）。
- dock tab 关掉后窗口实体释放、重开重建 → 用户已选的筛选与关键词丢失（旧实现同构）。
- F-7 的「执行成功 → 记一条历史」只有 `record` 端口与 `bump`，**执行成功路径尚未调用它**。
- 旧 `view/history.rs`（1081 行）已在 F-8c 退役（零消费者，连带清掉 `crates/editor/Cargo.toml` 的死依赖
  `scratchpad`）；`support/history.rs`（478 行）仍被 `workbench/tests/editor_exec_real.rs` 的
  `editor::history::load` 使用，随 M6 整包删。



