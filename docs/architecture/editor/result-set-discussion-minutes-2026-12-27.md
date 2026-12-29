# 结果集模块讨论纪要（2026-12-27）

> 状态：**Ctrl/Cmd 多选列头复制、左右边缘固定、双向区间隐藏、稳定冻结首行入口已分别落地；排序状态恢复、类型+注释双行表头和前 N 行冻结也已在当前分支实现。编辑器/结果区已明确为「每个编辑器 Tab 持有文档作用域结果 Dock 工作区」方向；右固定/区间隐藏的跨会话持久化、对比窗口、右栏深化、失败回执投影与结果 Dock 第一刀仍待继续**。
> 本文件是讨论台账，不是已冻结的实现方案；标注「待核查」的代码事实以落地前重新检索为准，标注「待拍板」的条目不得在未确认前直接实现。
>
> **2026-12-28 更新**：表头候选值口径、分析/洞察「先交互确认、后任务化物化」流程已摘到独立文档 [`../analytics_resource/result-set-analysis-insight-materialization-2026-12-28.md`](../analytics_resource/result-set-analysis-insight-materialization-2026-12-28.md)；与本文 §2.3、§2.4、§10.2 中「先抓全/先物化再弹窗」的旧实现描述冲突时，以独立文档为准。

## 0. 元信息

| 项 | 内容 |
|---|---|
| 讨论日期 | 2026-12-27（延续 2026-12 月多轮结果集讨论） |
| 范围 | 结果集数据内核与导出边界、分析引擎开关与按需物化、右栏/洞察/计算/列浏览器、集合对比窗口、对比能力 crate 抽离、结果集工具栏、文档作用域结果 Dock 与生命周期 |
| 主要代码区 | `crates/result_panel`、`crates/app`、`crates/engine`、`crates/database`、`crates/insight`、`crates/analytics_resource`、`crates/editor`、`crates/workbench`、`crates/workbench_shell` |
| 关联文档 | `result-panel.md`、`result-set-ownership-design.md`、`result-buffer-single-copy-design.md`、`paging-and-fidelity-plan.md`、`result-panel-right-panel-tabs.md`、`../analytics_resource/analytics-resource-version-diff-plan.md`、`../dependencies/duckdb-2.0.1-upgrade-report.md`、`../dependencies/gpui-kit-1.1.0-upgrade-report.md` |
| 外部依据 | DuckDB 2.0 集合操作文档：<https://duckdb.org.cn/docs/2.0/sql/query_syntax/setops> |

### 0.1 版本事实校准

- 分析内核实际引擎为 **DuckDB 2.0.1**。
- `Cargo.toml` 中 `duckdb = "=1.20001.0"` 是 duckdb-rs 绑定版本；映射规则为第二段 `20001` → 引擎 `2.0.1`。
- 动态库位于 `third_party/duckdb/2.0.1/`，Arrow 随 DuckDB 升级到 60.x；不得再依据 crate 版本号推断引擎为 1.2.x。
- UI 组件基线为 **gpui-kit 1.1.0**，以 `vendor/gpui-kit-1.1.0/crates/base` 与 `vendor/gpui-kit-1.1.0/crates/component` 源码为准；写 GPUI 视图前必须重读 `.agents/skills/gpui-kit-dev/SKILL.md`。

---

## 1. 讨论结论总览

| 编号 | 主题 | 结论 / 当前倾向 | 状态 |
|---|---|---|---|
| D1 | 导出 OOM 边界 | 二进制格式走 DuckDB `COPY` 且大结果可零搬运；文本类导出仍可能整表物化，是残留缺口 | 已核查，待排期 |
| D2 | 「全部结果集落库」 | 自动 spill 有阈值与 owner 门槛，不等同于分析预落库；异常全量落表来源未定位 | 待核查 |
| D3 | 分析引擎总开关 | 设置 `result_panel.allow_engine_features` 默认开启；关闭后分析、洞察、对比入口禁用，动作分派再做一次防御校验 | 第一批已接线；保护性 spill/导出仍不与该开关绑定 |
| D4 | 按需物化纪律 | 只有用户实际点击分析/洞察/对比等功能时才准备关系；禁止每个结果集自动建功能表 | 已确认 |
| D5 | 无项目门禁 | 「无项目状态无法打开引擎类模块」；是否包含普通查询/导出/保护性 spill 待澄清 | 待拍板 |
| D6 | 按值筛选/排除 | 点击候选值后折成筛选条件并下发源库 `WHERE` 重查；不是本地过滤 | 已确认，过期注释待修 |
| D7 | 分组与计算口径 | 分组已下推 `GROUP BY`；计算页必须提示统计范围只是当前已加载/事实/选区数据 | 方向确认，文案与 spill 口径待核查 |
| D8 | 洞察改造 | 「列洞察」改为「洞察」页，内含引擎开关；开启后走取数弹窗；列洞察留右栏，表洞察跳独立窗口 | 结果集整表洞察的第一批宿主 seam 已接；右栏改名/开关与表洞察独立窗口仍待深化 |
| D9 | 列浏览器 | 取消上下 master-detail，改为单张表格；行序与显隐跟随主结果集；元数据列自身可移动/调宽/显隐 | 已确认 |
| D10 | 右栏形态 | 值/计算/列浏览器/分组/引用等检查器服务单个结果页，不做全局 Dock 化；优先使用 gpui-kit 原生 Tab/Resizable/Collapsible/DataTable，视觉走自研皮肤 | 已确认 |
| D11 | 结果集对比模型 | 不做主键字段级 diff，不把文本 Diff 组件作为结构化结果主体；使用 DuckDB `UNION/INTERSECT/EXCEPT` 集合运算 | 已确认 |
| D12 | 对比窗口形态 | 弹出**独立真实 OS 窗口**，不是结果 tab 或模态弹窗；第一版只允许两个结果集 | 已确认 |
| D13 | 对比复用范围 | 同一对比内核未来复用于数据对象面板的表/视图节点；当前导航树尚无对比入口 | 方向确认，跨源策略待拍板 |
| D14 | 对比能力 crate | 倾向抽无 GPUI、不持有连接的 `compare-core`，窗口由壳层装配；也可单 crate 或暂缓抽离 | 待拍板 |
| D15 | 结果集工具栏 | 顶部筛选条固定 SQL 来源宽度、WHERE 标签，并加入分析/洞察/对比三个图标按钮；旧双栏对比入口和状态已删除 | 第一批已落地；展开筛选条是否同步 WHERE 标签待确认 |
| D16 | 集合对比默认值 | 建议默认 `ALL`、按位置对齐并做同名校验、结果先用轻量只读网格 | 建议，待最终确认 |
| D17 | 文档结果工作区 | 每个编辑器 Tab 持有文档作用域结果工作区；其内部 DockArea 只承载结果集、错误页、通用输出页等执行产物 | 方向已确认，待落地 |
| D18 | 结果 Dock 生命周期 | 结果 Dock 是 Tab 存活期内的会话布局，不做关闭文档后的布局/结果恢复；Tab 关闭即销毁视图、订阅和结果布局 | 已确认 |
| D19 | 编辑器弹出窗口 | 编辑器 Tab OS 级 detach/新窗口当前不支持，也不是 gpui-kit 1.1.0 Dock 原生能力；结果集独立窗口另议 | 本期不做 |
| D20 | 标题与状态栏边界 | 外层 Dock Tab 标题继续委托 `EditorView`；编辑器状态栏、结果集状态栏、应用全局状态栏分层，不互相覆盖 | 已核查现状并确认约束 |
| D21 | dockspace 参考项目 | `Latias94/dockspace` 可作为文档级 Dock、pop-out、关闭协调和多窗口布局的设计参考；暂不整体替换 gpui-kit Dock，先做兼容 Spike | 调研结论，待决策 |

---

## 2. 数据内核、导出与落库边界

### 2.1 导出通道的 OOM 结论

已核查的实现分布在 `crates/app/src/editor_result_io.rs`、`crates/result_panel/src/export/`、`crates/engine/src/services/execution_service.rs` 与 DuckDB 管理代码。

- **CSV / JSON / Parquet / XLSX**：优先走 DuckDB `COPY`；若结果已有 spill 表，可直接 `COPY (SELECT * FROM spill_table)`，避免把大表读回 Rust 堆。
- 无现成表时按批次转 JSON/临时表再 `COPY`，临时表结束后删除；DuckDB 自身受 `memory_limit` 与临时目录约束，可溢写磁盘。
- **残留缺口**：INSERT 脚本、SQL UPDATE 语句、WHERE 条件子句等文本导出，即使底层已 spill，仍可能经 `materialized_rows()` 整表读回 Rust 后再写文件；写盘使用 `BufWriter` 只解决文件写入缓冲，不消除编码前的整表物化。
- 只读 SQL 在未抓全时可通过 `refetch_full` / `FetchDirective::everything()` 重查源库；写语句不允许重跑，`has_more` 时只能以已抓取行为界并明确提示。
- 其他非 OOM 风险仍包括磁盘空间、超大单行/BLOB、XLSX 行数上限与额外内存、源库重查压力、导出暂无取消等。

### 2.2 自动 spill 与「全部落库」异常

- 大结果自动落 DuckDB 是内存安全保护：执行层按 Arrow 实测字节与行宽估算，对照阈值决定是否 spill；面板侧 `RowSource::append` / `ResultEntry::try_spill` 还有第二道水位。
- 自动 spill 有 owner、是否 Arrow 列式载荷、批次是否为空、是否超阈值等门槛，并非所有小结果都会落表。
- 设置中的「事实数据存放方式」（自动水位 / 强制内存 / 强制表档）控制的是**事实帧的性能载体**，不等同于「为洞察、对比、分析预建功能表」。
- 用户观察到的「结果集全部落库」尚未定位。后续核查必须基于真实证据：
  1. 实际表名前缀（`tmp_q_`、`tmp_i_`、`tmp_m_`、`tmp_p_`、`tmp_l_` 等）与登记 owner；
  2. 对应设置值与是否存在「强制表档」；
  3. 调用栈来自自动 spill、Arrow 直灌、二次分析，还是导出分批临时表；
  4. 不能仅凭表前缀或一次观察归因。

### 2.3 分析引擎开关与按需物化

产品边界：

1. 设置中提供分析引擎总开关，**默认开启**。
2. 关闭后，分析、洞察、集合对比等依赖 DuckDB 分析能力的入口应禁用或明确说明不可用。
3. 开关关闭是否同时禁用保护性 spill、DuckDB 导出、驱动自身 DuckDB 连接，属于待确认项；建议这些数据存取/导出能力不与「分析增值功能」简单同关。
4. 无打开项目时，引擎类模块不可用；但普通 SQL 执行、分页、导出等是否受「无项目门禁」限制，需要用户明确。
5. **禁止每个结果集自动创建分析功能表。** 只有用户点击具体功能后才按以下顺序准备关系：
   - 已有 spill/物理关系：直接引用，零搬运；
   - 仅内存批次：按需物化为该功能的临时关系；
   - 需要完整数据但未抓全：提示并执行取全部/源库重查；
   - 洞察采样：走取样弹窗与 `tmp_i_` 生命周期，不默认全量落库。
6. 功能临时表应使用独立前缀（如对比使用 `tmp_cmp_`），登记 TTL、数量上限、孤儿清理与关闭窗口时的删除责任；源结果 spill 表的生命周期归结果集，对比窗口关闭不得误删。

### 2.4 第一批落地记录（2026-12-27）

- 新增设置键 `result_panel.allow_engine_features`，默认 `true`；设置页位于「数据与显示」，运行时通过 `EditorResultHost::apply_runtime_settings` 同步到已打开面板。
- 顶部筛选条新增「分析」「洞察」「对比」三个 ghost 图标按钮；关闭开关、无项目/引擎端口或主网格不可进入引擎时，按钮禁用并给出对应 tooltip/通知。
- 「分析」先要求命名物化：临时表/持久表、表名和注释由既有 `EngineTableAsk` 收集，持久表进入项目分析库 `main`，临时表进入 `rds_tmp`；只有用户确认后才写表。
- 「洞察」生成 staging 关系并通过 `InsightResultSetPort` 交给洞察工作台；当前近似满足「不弹命名表登记、不在数据对象树主动登记」，但是否在元数据/对象树层完全隐藏仍需验证。
- 「对比」本轮只显示后续集合对比窗口即将提供的通知；旧双栏对比代码已删除，不恢复旧 `compare_index/select_compare/toggle_compare` 状态。
- 当前物化仍要求活动结果已经抓全（`!has_more`）。获取全部完成后自动续跑分析/洞察的一次性意图尚未实现，不能把分段数据冒充完整结果。

---

## 3. 结果面板交互口径

### 3.1 筛选、分组与计算

- **按值筛选 / 排除**：候选值点击后经 `FilterColumnValue`、列筛选 hook、`ResultRequest::FilterColumn` 折成列筛选条件，最终下发源库重查。候选值列表在 spill 档可通过 `GROUP BY/DISTINCT` 下推生成，内存档只扫描当前已加载行；这是候选值生成成本，不是筛选动作本地化。
- 2026-12-27 收尾时已修正 `grid/menu.rs`、`grid/header.rs`、`grid/tests.rs` 中「本地列级筛选 / 行号菜单只有复制」等过期注释；实际按值筛选由列筛选 hook 交宿主折成 SQL 条件并重查。
- **分组**：`RunGroupingQuery` 将原查询包成派生表后执行 `GROUP BY`，结果进入分组页；「本地 groupby 纯函数」类注释已过期。
- **计算页**：当前统计可能来自选区显示值、Arrow 列统计或当前物化值，口径随数据载体变化。必须在界面明确提示「统计基于当前已加载/事实/选区数据，而非未抓取的完整源结果」；spill 窗口下是否覆盖全表或仅当前页，需在实现前核实并让文案与真实范围一致。

### 3.2 洞察页改造

已确认的产品形态：

- 原「列洞察」入口/页签改名为「**洞察**」。
- 洞察页内放置分析引擎开关；开关关闭时不提供取样与画像执行。
- 用户触发洞察后，先打开取数/采样配置弹窗（自动、全量、行数、百分比、顺序前 N、随机采样、列选择、WHERE、seed 等），再展示列画像。
- 列洞察放在右侧栏洞察页；表洞察不在右栏展开，而是跳转到独立洞察窗口/工作区。

现状与风险：

- `result_panel` 内存在 `RequestInsightColumn`、`InsightColumnHook`、菜单文案等请求形状，但宿主注入与真实分派不完整，`insight_available` 被置为 false，属于断链。
- `crates/insight` 已有较完整的探查弹窗、列卡和画像模型；`crates/workbench` 也存在 `open_insight_column`、`open_insight_source_table`、`open_insight_source_column` 等宿主能力。
- 接线前必须确认当前实际运行的是 `app` 壳还是 `workbench/workbench_shell` 壳，避免向未运行的一套壳重复接线。
- 2026-12-27 第一批只接通 SQL 编辑器宿主到 Workbench 洞察工作台的整表取样入口；右栏页签名、洞察开关和表洞察独立窗口跳转尚未完成，不能把该入口视为完整洞察改造。

### 3.3 列浏览器

- 取消当前上下两段 master-detail（列表 + 固定底部明细），改为一张元数据表格承载。
- 表格数据行的**顺序与显隐状态跟随主结果集逻辑列序**，包括被隐藏的列；隐藏列保留并以置灰等方式表达，而不是从浏览器数据中删除。
- 浏览器自身的元数据列（名称、类型、可空、默认值、注释、来源等）允许拖拽换序、调整宽度、显隐并持久化；这与「数据列行顺序跟随主网格」是两层顺序，不能混为一个拖拽模型。
- 实现前需确认主网格提供的是包含隐藏列的完整逻辑列序，而非仅可见列。

### 3.4 右栏与 UI 组件边界

- 不把结果集右栏整体迁移为可停靠 DockArea；当前五页签、三态开合与宽度拖拽不需要完整 dock 布局树。
- 优先使用 gpui-kit 1.1.0 已有组件：`TabBar`、`Resizable`、`Collapsible`、`DataTable`、`DescriptionList` 等；视觉皮肤继续走 RdataStation 自研方案，只对齐 DBeaver 的功能与交互，不复制其视觉。
- 新增自建 UI 前仍执行项目「第一铁律」：查 vendor 组件、查仓内已有实现；确需自建时按 AGENTS 要求登记。

---

## 4. 结果集集合对比窗口

## 4.1 已否决路线

- **不使用 gpui-kit 文本 Diff 组件作为结构化结果集对比主体**：其输入是 unified/patch 文本，最小模型是文本行；CSV 化会受列序、换行、NULL/空串、数字与时间格式影响，也不能按主键识别字段更新。
- **不把 `duck_diff` 社区扩展作为硬依赖**：扩展与 DuckDB 版本、平台、联网安装和 Windows 构建环境绑定；其主键 diff 输出契约可作为未来设计参考。
- **第一版不做主键级字段 before/after diff**；无主键时无法可靠识别同一实体的更新。
- **不做三个及以上结果集对比**，第一版固定 A/B 两份。
- 不把对比结果做成可编辑源表；对比产物是本地只读关系。

## 4.2 DuckDB 2.0 集合操作矩阵

文档确认的原生形式如下。不带 `ALL` 为集合语义并去重；带 `ALL` 为包/多重集语义。

| 操作 | 去重形式 | `ALL` 形式 | 对称性 / 说明 |
|---|---|---|---|
| 并集 | `A UNION B` | `A UNION ALL B` | 对称；ALL 保留重复行 |
| 交集 | `A INTERSECT B` | `A INTERSECT ALL B` | 对称；ALL 按两侧重复次数取较小份数 |
| 左差集 | `A EXCEPT B` | `A EXCEPT ALL B` | 不对称；仅输出左侧关系，可交换 A/B |

派生的「两侧独有」可由两条差集组合，并在外层增加来源标记：

```sql
SELECT 'left_only' AS side, * FROM (
    SELECT ... FROM A
    EXCEPT ALL
    SELECT ... FROM B
)
UNION ALL
SELECT 'right_only' AS side, * FROM (
    SELECT ... FROM B
    EXCEPT ALL
    SELECT ... FROM A
);
```

注意：`side` 等标记列只能加在差集外层；若直接加入参与集合运算的两侧投影，会改变比较列并导致语义错误。

### 4.3 列对齐

| 模式 | 状态 | 行为 |
|---|---|---|
| 按位置 | 文档确认的传统默认 | 列数相同，按位置配对；必要时隐式类型转换，失败则报错；结果列名取第一个查询 |
| 按名称 | `UNION [ALL] BY NAME` 已确认 | 按列名配对，不要求列数相同；单侧缺失列在另一侧填 `NULL` |
| `EXCEPT/INTERSECT BY NAME` | **待真机验证** | 指定文档页未明确展开；若 2.0.1 不支持，改写为按公共列名显式 `SELECT`，缺失列 `CAST(NULL AS 类型)` |
| 手动映射/CAST | 应用层兜底 | 允许删列、调序、指定目标类型，生成显式投影，避免依赖不可控隐式转换 |

### 4.4 必须告知用户的语义

1. 比较单位是整行，不是主键实体；某行一个字段更新会表现为「旧行仅左、新行仅右」。
2. 无 `ALL` 的 `EXCEPT` 只判断行值是否存在于右侧，不关心重复次数；`EXCEPT ALL` 才按多重集份数相减。
3. 集合运算中所有比较列均为 `NULL` 的两行按相等处理。
4. `EXCEPT` 不对称，需要提供交换 A/B 与双向差异视图。
5. 混合集合操作存在优先级；第一版每次只执行一个二元操作，两侧用括号包裹，不暴露混合优先级设计。
6. `ORDER BY`、`LIMIT/OFFSET` 作用于整个集合结果；生成总数包装查询时必须保留正确层级。

## 4.5 独立窗口形态

- 使用独立 OS 窗口，复用仓内现有 `cx.open_window(WindowOptions, …)` 与 `workbench_shell::window_title::{window_options, WindowTitleBar}`；血缘、SQL 转译预览、设置等已有独立窗口先例。
- 窗口不是结果面板 tab，也不是模态 Dialog；第一版不要求与主窗口 dock 布局融合。
- 窗口建议包含：
  1. A/B 来源选择器、交换按钮、来源行数与数据范围徽标；
  2. 操作选择：六类原生操作 + 「两侧独有」派生项；
  3. 列对齐：按位置 / 按名称 / 手动映射与类型 CAST；
  4. SQL 只读预览；
  5. 执行、取消、错误展示；
  6. 行数摘要：A、B、结果、左独有、右独有、共有等（按操作类型展示）；
  7. 只读分页结果网格，支持复制；不提供源库编辑、筛选下推、刷新重跑；
  8. 未取全时提示范围受限，并提供「取全部后对比」。
- 窗口状态、主题、实体句柄、关闭清理和临时表删除责任需要在实现设计中明确。

## 4.6 数据对象面板复用

- `crates/database/src/nav_view/` 当前没有表/视图数据对比入口，也没有已确认的多选对比槽。
- 未来在数据对象面板的连接、库、Schema、表/视图等层级中，选择两个关系进入同一对比窗口。
- 导航树多选改造成本未评估；若首版需要快速落地，可采用「加入对比槽 A/B」的右键动作，而不是先改造整棵树的多选模型。
- 跨数据源边界待拍板：
  - 首版仅支持结果集与 DuckDB 可直接访问/ATTACH/扫描的关系；
  - 或同源同构下推源库集合 SQL，跨源时按需取样/拉取并落 DuckDB；
  - 或统一将所选关系物化到 DuckDB 后比较（实现统一，但大表传输与磁盘成本高）。

---

## 5. diff / 对比能力现状与 crate 抽离

### 5.1 现有资产

| 位置 | 职责 | 主要限制 |
|---|---|---|
| `crates/editor/model/src/diff.rs` | 纯文本差异输入、行模型、LCS/hunk 计算 | 属于编辑器契约层，当前只服务文本 |
| `crates/editor/ui/src/results/diff.rs` | 文本差异展示模型与 GPUI 视图，含上下文、统计和展示上限 | 面向 SQL/草稿/版本文本 |
| `crates/analytics_resource/src/table_asset/diff.rs` | 表资产版本对比：schema 统计、双向 `EXCEPT ALL`、生成 unified patch | 绑定 `duckdb::Connection`、版本 manifest/snapshot；差异行有 200 行展示上限，输出是 patch 文本而非可分页网格 |
| `crates/result_panel` 旧并排双栏 | 曾有两个结果集双栏只读展示；本轮已删除其请求、状态、投影、菜单和测试 | 不再作为对比方向；未来集合对比使用独立窗口与 DuckDB 集合操作 |
| `crates/insight/src/workspace/compare/` | 洞察画像/多表统计对比 | 不是行集合差异 |
| gpui-kit 1.1.0 `component/src/diff/` | 面向 unified/patch 的文本差异组件 | 输入为 patch 文本，不适合结构化行集合 |

此外，`crates/scratchpad` 中存在与编辑器 `DiffLine` 同名同义的差异行模型，属于可收敛的重复类型。

### 5.2 倾向方案

推荐采用「纯内核 + 壳层窗口」的两层组织：

1. **`compare-core`（名称可再定）**
   - 不依赖 GPUI，不持有具体 `duckdb::Connection`；
   - 文本差异模型与 hunk 类型（迁入或 re-export，并收敛 scratchpad 重复模型）；
   - 集合操作枚举、列对齐规划、显式投影/CAST、count/分页/排序 SQL 生成；
   - 对比摘要、截断策略、来源描述与错误模型；
   - 若后续做结构对比，再加入 schema/DDL 差异模型。
2. **对比窗口与结果网格适配**
   - 第一阶段放在 `app` 或 `workbench` 壳层装配，复用独立窗口、主题、通知和执行服务；
   - `result_panel`、`database` 只通过请求、hook 或宿主事件打开对比，不反向依赖窗口实现，避免循环依赖；
   - 窗口网格可先使用轻量只读表格，不把编辑、筛选、行操作等完整结果网格钩子全部拖入独立窗口。
3. `analytics_resource::table_asset::diff` 第一阶段可不迁移；等集合 SQL、列映射和摘要逻辑出现真实重复后，再回收为 `compare-core` 的消费者，避免一次性改动版本链路。

备选方案：

- 单个 `compare` crate 同时包含内核与 GPUI 窗口：crate 数量少，但纯模型复用会被 UI/引擎依赖污染。
- 暂不抽 crate，先在结果集实现窗口：落地最快，但数据对象面板接入时可能二次迁移。

---

## 6. 结果集工具栏

### 6.1 顶部筛选条第一批口径

- SQL 来源 chip 使用固定宽度 `RESULT_SQL_SOURCE_WIDTH = 16.0rem`，避免 SQL 文本长短变化挤压 WHERE 输入框。
- 普通筛选态在 WHERE 输入框前显示不收缩的 `WHERE` 标签；历史按钮后用竖分隔线隔离引擎动作组。
- 引擎动作组依次为：
  - 分析：`ChartColumn`，selector `editor-result-engine-analysis`；
  - 洞察：`Lightbulb`，selector `editor-result-engine-insight`；
  - 对比：`GitCompare`，selector `editor-result-engine-compare`。
- 三按钮同时受用户开关和引擎可用条件约束；展开态筛选条是否也显示 WHERE 标签尚未最终确认。

### 6.2 实现约束

- 工具栏由 `ResultToolbar` 数据驱动，主面板渲染入口在 `crates/result_panel/src/panel/render.rs`。
- 仓内已有 `toolbar-layout`、`toolbar-ui` 通用 crate，以及结果面板自身的工具栏项显隐配置。
- 新增或调整按钮需要同步：动作/请求枚举、面板事件、宿主分派、图标、禁用/在途状态、显隐配置与持久化。
- 旧「并排对比」工具栏和标签右键菜单已删除；未来集合对比是独立窗口，不再复用双栏工具栏。

---

## 7. 历史挂起项

- 取数/获取全部图标化、获取全部确认可关闭、在途闸门等已在主线提交，仍需实机 GUI 验收。
- 行操作注入、错误定位到行、滚动到底自动续取、持久化/列洞察等死链的接入或删除尚未完全收口。
- 行数统计策略、自动全量阈值、写语句不可重跑、导出范围提示等仍需统一 UI 口径。
- 计算页、列浏览器、右栏页签的改造在开工前需重新核对当前代码与持久化结构。
- 是否将本纪要或后续正式设计同步到 `result-panel.md` 主文档、`editor/README.md` 索引，尚未决定。

---

## 8. 建议推进顺序

1. 用户确认第 9 节开放问题，尤其是 Q1–Q6。
2. 形成正式实现设计：对比来源抽象、SQL 生成与分页、临时表生命周期、窗口状态与跨壳入口。
3. 重读 `.agents/skills/gpui-kit-dev/SKILL.md`，核对 gpui-kit 1.1.0 窗口、表格、工具栏与主题 API。
4. 建议实现顺序：
   1. `compare-core` 集合 SQL/列映射/摘要模型与单元测试；
   2. 独立对比窗口与只读结果展示；
   3. 结果集 A/B 选择与按需物化接线；
   4. 数据对象面板表/视图入口；
   5. 列浏览器单表化、洞察页与计算口径提示等右栏改造；
   6. 工具栏按最终清单调整。
5. 每个阶段单独验证 SQL 语义、计数、分页、NULL/重复行、未取全提示与临时表清理，再进入下一阶段。

---

## 9. 待拍板问题清单

- **Q1 数据对象面板对比内容**：仅数据行集合对比；仅结构/DDL 对比；还是数据与结构分期都做（当前建议：数据先行）。
- **Q2 跨源执行边界**：首版同引擎/可扫描关系；同源下推 + 跨源按需物化；还是统一落 DuckDB。
- **Q3 crate 形态**：`compare-core` + 壳层窗口（建议）；单 `compare` crate；或先在结果集落地后再抽。
- **Q4 集合对比默认值**：是否默认 `ALL`、按位置 + 同名校验、轻量只读网格。
- **Q5 分析开关与门禁范围**：关闭分析引擎后，保护性 spill、DuckDB 导出、普通查询是否保留；无项目时具体禁用哪些模块。
- **Q6 洞察主壳与跳转**：当前运行主线是 `app` 还是 `workbench`；表洞察独立窗口由哪条宿主通道打开。
- **Q7 工具栏清单**：需要调整的具体按钮、顺序、图标与「集合对比」入口位置。
- **Q8 列浏览器持久化**：元数据列布局是按全局、连接类型还是结果集列结构指纹保存。
- **Q9 文档去向**：本纪要保留在 `docs/architecture/editor/`，还是后续合并进 `result-panel.md` / `editor-backlog.md`。

---

## 10. 2026-12-27 落地验证记录

### 10.1 已验证

- `cargo test -p rds-result-panel --lib`：604 passed / 0 failed。
- `cargo test -p rds-app --test editor_result_view --no-run`：测试目标编译通过。
- `cargo check -p rds-result-panel --example result-panel-preview`：通过。
- 预览真实 OS 窗口已启动：进程 `result-panel-preview`，标题 `RdataStation · 结果集预览`，窗口响应正常。预览不接真实数据库、设置持久化、项目分析库、洞察工作台或生产宿主物化，只能验证布局、图标、禁用/启用外观和本地 notice。

### 10.2 未闭合

1. `editor_result_view::a_failed_entry_projects_an_error_card_without_grid` 仍失败：旧测试要求失败占一个结果标签并直接从失败 `ResultEntry` 投影；现行 `EditorResultStore::record` 则把主查询失败写入 `outputs/Latest::Card`、不占结果槽。`EditorResultHost::resync` 尚未把 `outputs/latest` 投影给 `ResultPanel`，且 `Captured` 未保存失败 SQL。继续修改前需要确认「失败是否保留/切换旧成功结果标签」的最终交互，不能直接删测试。
2. 分段结果点击分析/洞察时只提示先获取全部；获取全部完成后自动续跑物化尚未实现。
3. `EngineTableAsk` 的临时表/持久表、注释、`rds_tmp` 与项目分析库 `main` 的实际 SQL、完成后对象树刷新尚未在本轮重新读码和真机验证。
4. 洞察 staging 表对数据对象面板的隐藏尚未在元数据注册/对象树层验证。
5. 右侧栏「计算」范围提示、列浏览器单表格化、列顺序/隐藏/拖动、gpui-kit 原生侧栏面板替换、表洞察独立窗口跳转仍未完成。
6. 集合对比独立窗口、`compare-core` 纯内核和数据对象面板复用入口仍处于设计阶段；顶部「对比」当前只提示即将提供。

---

## 11. 2026-12-27 晚些时候：排序、冻结与双行表头收口

### 11.1 排序状态与图标

- 保留业务侧「升序 → 降序 → 清空」点击循环和源库重查链路，不启用 gpui-kit 列定义自带的排序事件接管。
- 排序图标改用 gpui-kit 默认 `SortAscending`、`SortDescending`、`ChevronsUpDown`，尺寸为 12px；旧自绘 `sort_icon.rs` 已无模块引用，但文件删除需单独确认，当前仍保留在磁盘。
- 新增一次性 `pending_server_sort: Option<(String, bool)>`：点击排序时按列名 arm，下一份结果数据替换后按新列名解析并消费；排序失败不替换数据，因此旧排序图标保留。
- `GridPayload.server_sort` 与宿主 `Pushdown` 权威映射仍保留；但 `Pushdown::from_job`、执行回执和 `SqlRun` 排序元数据尚未完全接通，因此当前主要依赖结果面板 crate 内的 pending 恢复态。

### 11.2 冻结列与冻结行

- gpui-kit 1.1.0 的左侧固定列要求连续前缀，右侧固定列要求连续后缀；离散冻结列在列移动、隐藏和拖拽后会破坏几何约束。
- `frozen` 仍按数据列身份和列名持久化，但运行时解释为完整显示序（包含隐藏列）上的左侧连续前缀；渲染固定判断使用可见前缀长度。
- 列拖拽后按原冻结数量保留新的左前缀，而不是让冻结身份跟随被拖走的列。
- 菜单文案收敛为「冻结至『列名』」和「取消左侧冻结」；隐藏列也属于完整前缀，因此不使用可能与可见列计数混淆的「前 N 列」。
- 行号槽右键菜单新增「冻结至第 N 行 / 取消冻结前 N 行」。gpui-kit 只支持顶部 leading frozen rows，不支持任意中间区间或 Excel 式冻结到任意滚动位置。
- 行冻结目前是会话内状态，不随列冻结名持久化；换数据源、清空、分页追加、排序/筛选重查、切换结果标签和 spill source 时保留还是清空，仍需产品口径与 kit `TableState` 同步核验。

### 11.3 类型与注释双行表头

- `ColumnHeaderExtra` 从三档扩展为四档：`nothing`、`description`、`data_type`、`type_and_comment`；Rust 默认值和独立预览初始值均为 `type_and_comment`。
- `type_and_comment` 模式下类型在上、注释在下；某列缺少类型或注释时显示灰色 `—` 占位行，避免各列因附加行数不同产生基线和竖向分隔错位。
- 表头高度按附加行数计算：无附加行 28px、单行附加信息 50px、类型+注释双行 72px。
- 双击列宽自适应同时计量列名、类型和注释文本；排序槽按 kit 实际 12px 图标计量，表头固定 chrome 调整为 57px。
- 设置页位于「数据与显示」，枚举注册默认 JSON 为 `"type_and_comment"`。旧配置文件中已显式保存的 `nothing`、`description` 或 `data_type` 不会因 Rust 默认值变化而自动迁移；是否迁移旧显式值仍待确认。

### 11.4 本轮验证

- `cargo test -p rds-result-panel --lib`：606 passed / 0 failed。
- `cargo test -p rds-settings -p rds-workbench-shell`：settings 65 passed、workbench-shell 17 passed。
- `cargo check -p rds-app`：通过；非测试构建中 `column_header_extra_text` 仅因测试调用产生 dead-code warning，测试构建会使用该兼容函数。
- 已执行 `cargo fmt -p rds-result-panel -p rds-settings -p rds-workbench-shell`。该命令同时规范化了三个包内此前未格式化的既有改动，提交前必须按文件定向审查，不能整体 `git add .`。
- 独立预览命令：`cargo run -p rds-result-panel --example result-panel-preview`。预览不接真实数据库、设置持久化、项目分析库、洞察 Workbench 或生产宿主物化；冻结几何、双行截断、tooltip 和列拖拽仍需真实窗口人工复验。

---

## 12. 2026-12-27 收尾：列头多选、边缘固定、区间隐藏与首行冻结

本节记录当前分支已提交的四刀；只代表 `rds-result-panel` 包内状态与测试，不代表 app/session 持久化已经闭合。

### 12.1 已落地提交

| 提交 | 能力 | 关键口径 |
|---|---|---|
| `7fe48ae1` | Ctrl/Cmd 多选列头复制字段名 | `ResultGridDelegate.header_columns` 只服务列头多选和字段名复制，不与单元格 `CellRange` 混用；多选按当前显示序输出，排除选中后隐藏的列。普通点击、Shift 列点击、换数据/数据源/清空会清空多选；Ctrl/Cmd 点击在表头事件层截获，避免触发排序或普通列选择。 |
| `48416b56` | 左右边缘列固定 | gpui-kit 1.1.0 要求左固定为显示序连续前缀、右固定为连续后缀。边缘 pin 会同步移动 `order_cache`/`display_order`，再维护 `frozen` 与 `frozen_right`；插入位置在同侧既有固定组内缘，取消固定不恢复原位置。旧“冻结至此列”前缀能力保留；若前缀会覆盖右后缀，则禁止并提示先取消右侧冻结。 |
| `96706fcb` | 双向区间隐藏 | 菜单提供“从左到右隐藏至此列”和“从右到左隐藏至此列”；区间包含右键列，只改隐藏集合、不移动列序。区间内原本隐藏的列保持隐藏，至少保留一列可见；若区间外没有可见列，则整次拒绝。恢复入口为列浏览器多选显示和“显示全部列”，不记录不可靠的上一次隐藏批次。 |
| `01f68409` | 稳定冻结首行入口 | 行号槽菜单始终提供“冻结首行”；非首行或当前冻结边界额外提供“冻结至第 N 行/取消冻结前 N 行”，避免首行无冻结时出现两个等价入口。底层仍复用 `set_frozen_rows(1)` / `FreezeRowsThrough(1)`，未新增行冻结模型。 |

### 12.2 验证

- 每刀提交前执行 `cargo fmt -p rds-result-panel`。
- 最终 `cargo test -p rds-result-panel --lib`：**610 passed / 0 failed**。
- 新增域测试覆盖：边缘 pin 后连续组与取消固定保留列序、按显示序的左右区间隐藏、最后可见列保护、右固定导致的非自然列序，以及冻结首行菜单不重复展示等价动作。

### 12.3 仍未闭合

1. **右固定和区间隐藏不能视为已跨会话持久化。** SQLite `editor_contexts.result_column_frozen`、`ResultLayout.column_frozen` 和面板 `column_frozen` 当前主要承载左侧列名数组；`frozen_right` 尚未进入面板快照、`ResultRequest` 载荷、`ResultLayout` 与 SQLite migration。app 层 `ColumnOrderChanged` / `ColumnWidthsChanged` 仍需重新核查实际保存通道。
2. 左固定恢复链路也需在真实 app 宿主中验证；`ResultPanel::set_column_frozen()` 不能仅凭存在方法判定已有生产调用方。
3. 列浏览器单表格化、浏览器自身列拖动/显隐持久化、右侧栏 gpui-kit 原生外壳、洞察取数弹窗和计算范围提示仍需按当前代码重新核对，不能把本节的主网格列布局能力外推到浏览器。
4. `grid/sort_icon.rs` 当前未在模块树中声明，也无 `sort_icon::` 调用；它与 `assets/sort_*.svg` 是旧自绘排序图标路线的遗留文件。删除文件及资产需单独确认，本次注释清理未删除。
5. 表头类型/注释附加行在本轮收尾中不再追加修改；后续若调整默认值、设置项或高度，应另起一刀并迁移/尊重用户显式配置。

---

## 13. 2026-12-27 架构讨论：文档作用域结果工作区

### 13.1 已确认的宿主形态

讨论从“结果集标题栏与编辑器标题栏对齐”推进到编辑器/结果区的生命周期和布局边界。当前确认的目标形态不是把所有结果集和右侧面板塞进全局 Dock，而是：

1. **外层全局 DockArea 保持现有职责**：管理数据源、对象树、编辑器组、全局面板和全局状态栏所在的应用骨架。
2. **每个编辑器 Tab 拥有一个文档作用域结果工作区**：SQL 文档、通用文档等各自持有自己的执行产物区域；切换编辑器 Tab 时，结果页、选中态、滚动位置和右侧检查器状态随该文档宿主隔离。
3. **文档结果区内部使用独立 DockArea / Tab 容器**：承载一次或多次执行产生的结果集页、SQL 失败页、消息/输出页等。多个结果集可以并存、切换和关闭，但第一阶段不要求复杂拖拽布局。
4. **SQL 编辑器本身不是内层结果 Dock 的普通 item**：编辑器与下方结果工作区仍保持上下 `Resizable` 分割；结果 Dock 只负责执行产物页，避免把代码编辑区、结果区和右栏全部变成可互相拖走的同级 Dock。
5. **每个结果页的右侧功能区属于该结果页内部**：值、计算/统计、分组、列浏览器、引用等面板继续围绕当前结果集组织，不提升为跨结果集共享的全局右 Dock，也不与其他编辑器文档共享选中状态。
6. **结果工作区不做关闭重开恢复**：它是编辑器 Tab 存活期内的内存工作区，不接入全局 `PanelRegistry` 的持久化恢复；编辑器 Tab 关闭后，结果视图、结果页布局、右侧状态、订阅和临时 UI 状态一并销毁。未保存 SQL、查询结果缓存或历史记录是否另有持久化，不属于“Dock 布局恢复”。
7. **编辑器 Tab 弹出独立 OS 窗口本期不做**：gpui-kit 1.1.0 的 Dock 模块没有已核实的 OS 级 detach/pop-out API；应用层虽可自行 `cx.open_window`，但“活动实体跨窗口迁移、拖出、拖回和关闭协调”不是简单开关，不能假设由 Dock 原生提供。结果集未来单独弹真实窗口仍可作为独立议题。

一句话边界：**外层管应用，编辑器 Tab 管文档生命周期，内层结果容器管执行产物，结果页内部管自己的表格和检查器。**

### 13.2 标题、分割与状态栏边界

当前代码核查到的实现事实：

- `crates/app/src/editor_result_view.rs` 中 `EditorResultHost` 仍实现外层 Dock 面板契约，`panel_name()` 固定为 `"editor"`，`title()` 读取内部 `EditorView` 的面板标题；图标、脏点、关闭、焦点和 zoom 等语义也委托给 `EditorView`。因此外层编辑器 Tab 仍是唯一的文档标题来源，内层结果 Tab 不应重复渲染完整文档名和文件脏点。
- `EditorResultHost::render()` 当前通过 `v_resizable("editor-result-split")` 将 `edit_area` 与单个 `ResultPanel` 作为相邻可调整区域，而不是 absolute 叠加。
- `crates/editor/ui/src/panel/view/mod.rs` 中 `EditorView::render()` 自身按纵向顺序组织工具条、可收缩内容区和 `id("editor-status-frame")` 的编辑器状态栏。
- `crates/workbench/src/view/render.rs` 的应用根布局依次为标题栏、`middle`（`flex_1 + min_h_0`）和应用全局状态栏；`middle` 内再挂载全局 Dock 区域。

因此，在正常 flex/Resizable 几何下，下方文档结果 Dock 只会占据分割条以下的空间，不会覆盖编辑器自身状态栏，也不会覆盖应用全局状态栏。改造时必须保持以下约束：

1. 结果工作区根容器使用 `size_full()`、`min_h_0()` 和可收缩高度，不能用固定大高度或浮层覆盖编辑器状态栏。
2. 内层结果 Dock 的 zoom/最大化只能在“编辑器 + 结果区”的结果容器范围内生效；若实现为覆盖整个 `EditorResultHost` 的浮层，就会遮住编辑器和其状态栏，需要明确这是“结果区临时最大化”还是缺陷。
3. 三类状态栏不合并：
   - **编辑器状态栏**：光标行列、语言、编码、诊断、执行格等编辑器上下文；
   - **结果集状态栏**：行数、取数状态、耗时、选中统计、分页/spill 等结果上下文；
   - **应用全局状态栏**：全局连接、后台任务、项目/工作区状态等。
4. 内层结果 Tab 标题建议只表达执行产物，例如“结果 1”“结果 2”“错误”“输出”，必要时附带 SQL 摘要或序号；完整文件名继续由外层编辑器 Tab 展示。

### 13.3 dockspace 项目调研结论

参考项目：<https://github.com/Latias94/dockspace>。调研时抓取版本为 `0.11.2`，许可证为 MIT OR Apache-2.0，定位是 renderer-neutral docking、constraint solver、gesture、multiview engine，并提供 `dockspace`、`dockspace_chrome`、`dockspace_host`、`dockspace_os`、`gpui_dockspace`、`gpui_kit_dockspace` 等分层。

可借鉴的设计：

| 能力 | 对本项目的参考价值 |
|---|---|
| 文档级 workspace/surface 生命周期 | 可参考“一个文档或一个作用域对应一个 workspace/session generation”的隔离和销毁方式。 |
| 关闭审批与关闭协调 | 对“SQL 仍在执行时关闭编辑器 Tab”“结果页关闭前是否取消查询”等异步确认有参考价值。 |
| OS pop-out / dock-back | 可作为未来结果集独立窗口、编辑器 detach 的交互模型参考，但不能视为当前 gpui-kit Dock 的现成能力。 |
| `PreviewMount` / 独占挂载 | 对 GPUI 同一活动实体不能同时挂多个窗口、拖出期间使用预览占位、结束后回迁等问题有参考价值。 |
| `ExternalKey` 与持久化映射 | 可区分“布局可序列化标识”和“运行时实体 ID”，避免把 `DocumentId`、`SlotId` 直接当成持久化面板 ID。 |
| 多显示器和窗口位置状态 | 若未来做真实结果窗口，可参考窗口 bounds、显示器和会话代际管理。 |

不立即整体引入的原因：

1. 本仓使用的是带私有 patch 的 gpui-kit 1.1.0 vendor/path 依赖，dockspace adapter 对 gpui-kit、`gpui-fast` feature、Rust 版本和 GPUI API 的兼容必须在本仓真实验证。
2. 整体采用意味着结果区布局引擎、Tab chrome、拖拽手势、窗口效果和关闭流程可能由另一套 `DockWorkspace` 接管，与当前全局 gpui-kit `DockArea`、主题、TabBar、右键菜单和持久化模型形成双轨。
3. 当前第一阶段只需要文档内多结果页和错误/输出页，gpui-kit 1.1.0 的 Dock/Tab/Resizable 能力大概率足以覆盖；OS detach 不是第一阶段目标。
4. 若后续验证，建议只做受限 Spike：在 `.rds/tmp/` 或独立示例中验证多 `DockWorkspace` 隔离、私有 patch 编译、主题/TabBar/菜单 API、实体关闭和结果页拖拽，不直接改主应用依赖。

### 13.4 建议的落地切片

在正式改代码前，建议先把第一刀限制为“文档结果工作区容器”，不同时重写右栏和对比窗口：

1. **建立文档作用域结果槽模型**：以 `DocumentId + SlotId` 作为执行回执、结果实体、错误页和输出页的稳定路由键；区分 `Result`、`Error`、`Output` 等页面类型。
2. **把 `EditorResultHost` 下半区从单个 `ResultPanel` 改为结果工作区容器**：第一版可只使用居中 Tab 条 + 页面栈或 gpui-kit 居中 Dock，不开放左右下 Dock 放置。
3. **接通新增结果页与活动页切换**：一次执行产生主结果时新增或替换槽位；多个结果集、错误和输出按既定产品语义入槽。
4. **保留编辑器/结果上下分割状态**：分割高度仍按文档宿主保存于会话内存；本期不承诺结果 Dock 布局跨重启恢复。
5. **结果页内部继续挂载现有 `ResultPanel`**：筛选条、表格、状态栏和右侧检查器不随容器改造一次性重写，降低回归面。
6. **关闭 Tab 时显式释放**：取消或 detach 执行泵订阅、关闭结果实体、清理一次性意图和后台任务回调，避免弱引用回执写入已销毁文档。
7. **补宿主级测试**：至少覆盖多结果槽新增/切换/关闭、错误回执入错误页、关闭文档后旧回执不复活 UI、分割布局不覆盖编辑器状态栏。

### 13.5 仍需拍板的执行语义

1. **重新执行 SQL 时替换当前主结果页，还是新增结果页？**
   - 建议：同一 SQL 编辑会话的主查询默认替换当前活动结果槽；若用户已手动“固定/钉住”旧结果，则新增槽，避免覆盖可对比的历史结果。该“钉住”能力尚未实现，需确认第一版是否只做简单替换。
2. **SQL 执行中关闭编辑器 Tab：直接取消、后台保留，还是弹确认？**
   - 建议：有运行中查询时弹确认；确认关闭后取消查询并销毁文档结果工作区。若驱动不支持取消，则明确“关闭 UI 不保证源库查询立即停止”。
3. **多个结果页的实体保留策略**：
   - 每个槽位长期持有 `Entity<ResultPanel>` 可保留滚动、选区、右栏和列布局，但实体、订阅和大结果内存成本更高；
   - 单活动面板 + 每槽快照内存更低，但滚动位置、临时筛选、右栏状态和未提交编辑的恢复更复杂。第一版建议按槽保留实体并设置数量上限/淘汰策略。
4. **失败查询是否新增错误 Tab**：
   - 现有失败测试 `a_failed_entry_projects_an_error_card_without_grid` 与当前 `EditorResultStore::record`、`EditorResultHost::resync` 的投影不一致。不能删测试；需先确认“失败时保留旧成功结果并新增错误页”还是“替换当前结果区为错误卡”。
5. **结果集独立窗口的时机**：
   - 文档内 Dock 先闭合多结果页生命周期；OS pop-out、拖出和拖回作为后续独立 Spike，不阻塞第一刀。

### 13.6 本期明确不做

- 不把每个结果页右侧的值、计算、分组、列浏览器改成全局 Dock 面板。
- 不把 SQL 编辑器变成结果 Dock 中的普通 Tab item。
- 不做结果工作区关闭文档后的布局恢复或历史结果自动恢复。
- 不把编辑器 Tab 弹出独立窗口作为本期承诺。
- 不在未完成兼容 Spike 前引入 `dockspace` 作为主布局依赖。
- 不以“结果 Dock 化”为理由恢复每个结果集自动全量落库；分析、洞察、对比仍遵守用户主动触发和按需物化边界。

### 13.7 落地更新（2026-12-28，刀 3b-2b-3 关闭生命周期）

- **口径补充（用户拍板，覆盖此前「store 最后一份保留」的实现设想）**：普通结果页 ✕ 随时可关，**包括最后一个**；关即销毁该页视图实体 / 订阅 / 按页队列与该份 `ResultStore` 数据，允许关到 0 页空态（下半区不占位、仅留编辑区）。关光后重跑在空槽列表上新建 `SetId` 并全新建页，不做保留重挂。洞察 / 分析 / 对比等增值能力需要留存的数据，由这些功能自身的物化 / 临时表生命周期负责，不挂结果页保留。
- 实体策略按 13.5 第 4 条策略 A 落地：每个打开的结果页保留一个活 `Entity<ResultPanel>`；Dock ✕ 的 `on_removed` 只写与 Host 共享的 `Rc<RefCell<Vec<SlotId>>>` 队列，Host 在 `render` / `refresh` 开头统一回收，规避在 Dock / Host 更新事件栈内重入 Host 实体；程序化关闭（旧 `CloseSet` 动作 / 菜单 / 测试）走同步摘除 + 回收，保证动作 drain 返回即一致。
- 验证：`cargo check -p rds-app` 0 warning；`rds-result-panel store` 85 passed、`editor_workspace` 14 passed、`editor_result` lib 37 passed；集成 `editor_result_view` 31 passed，唯一红为刀 4 存量 `a_failed_entry_projects_an_error_card_without_grid`（left 0/right 1，基线同红），新增「关光 → 空态 → 重跑新 SetId 重建」「Dock ✕ 队列 flush 幂等」两个窗口测试。

### 13.8 落地更新（2026-12-28，刀 3b-2b-4 重跑落位口径 A）

- **口径落地**：普通运行（执行 / 执行当前语句 / 执行选区 / 执行全部）默认 `Replace` 复用当前结果页（`SetId` 不变、内容 reset，0 页空态时 store 在空槽上自建第一份）；活动页被钉住时重跑自动 `NewSet` 新开，保护用户保留的结果。显式「追加结果页」（`run.execute-new-set`）、`EXPLAIN`、批量执行每条、外部脚本固定 `NewSet`；刷新 / 筛选 / 提交回读等原地操作仍 `Replace`，取段 `Append`、分析 `Analysis` 不变。
- **决策位置**：从旧的命令级静态 `RunCommand::placement()`（全量 `NewSet`，2026-10-27 旧口径）改为发起边界 `RunCommand::resolve_placement(active_pinned)`；网关 `Entry::run_command` 提交前读钉住态。**实现修正**：最终直接读 `Entry.store`（与回执泵 / 结果宿主共享的 `ResultStore`，`Weak` upgrade），没有经 `panels` 表读 Host——命令在编辑器视图 `fire` 回调内进入，`EditorView` 正处于 update 借用，经 Host 反读 `editor.read()` 会重入 panic（首轮集成测试 10 连红）；纯数据 store 可在提交边界安全读取。批处理续跑 `advance_batch` 仍每条固定 `NewSet`。
- **验证**：`cargo check -p rds-app --tests` 0 warning；`editor_run` 15、`editor_gateway` 91、`editor_adapter` 29、`editor_result` lib 37 全 passed；`editor_result_view` 31 passed / 1 failed，唯一红仍是刀 4 基线 `a_failed_entry_projects_an_error_card_without_grid`。顺带修复 `editor_gateway` 集成测试 `attach_result_io` 漏传第 5 参 `insight_result_set_slot()` 的基线编译破损（该 target 此前未编译）。
- **遗留（刀 3c 收口）**：`WorkspaceSlots` 的 `pinned / set_pinned / on_run / RunDecision` 是刀 1 预留、当前无生产调用的平行决策；落位以 `ResultStore` 活动份 pinned 为唯一权威，未采用 `on_run`。迁移页签右键菜单与 `TabBar::on_reorder` 时再决定接线到 Dock 槽位或随旧 `sets.rs` 删除，避免双轨长期并存。

### 13.9 落地更新（2026-12-28，刀 3c 删除旧 sets 标签条、收口重排/钉住双轨）

- **删除旧内嵌标签条壳（核保留）**：删除 `result_panel/src/sets.rs`（`ResultSetTab` / `TabActions` / 旧 `TabBar` 渲染与专属测试）、`ResultSyncInput.tabs`、`ResultPanel.tabs / tabs_scroll / embedded_tabs_visible` 与 `panel/render.rs` 旧标签构造块、`set_embedded_tabs_visible` 开关；`ResultRequest::MoveSet` 变体与 app 分派、旧 `TabBar::on_reorder` 生产者一并删除。重命名条改为面板内独立 `Option<AnyElement>`（不再包旧条容器）；`BeginRename` 由 Host 从 `ResultStore` 取当前标题预填（`tab_label` 提为 `pub(crate)`），面板 `begin_rename(index, prefill, window, cx)` 不再自持标签投影。`panel/tabs.rs` 是右栏页签域，保留。
- **重排口径 A（用户拍板，修正 9.2 / 3b-3 原 `TabBar::on_reorder` 设想）**：vendor `gpui-kit 1.1.0` 实证 `DockArea` 原生支持页签拖拽（`component/src/dock/tab_panel.rs` 的 `tab_drag` / `DragPanelPreview`，`base/src/dock/tab_group.rs` `on_drop` 构造 `InsertTarget::Tabs`，`dock_area.rs` 内部 `move_panel`），但**内部页签拖拽不对外发顺序事件**：对外 `DockEvent` 仅 `LayoutChanged`（无顺序载荷、每次编辑都发）与 `DragDrop`（仅 host-owned 外部拖入 `AnyDrag`）；控件级 `TabBar::on_reorder` 只服务旧独立 `TabBar`，Dock 内部页签未挂。故 Dock 原生拖拽只作**视觉布局态**，不回写 `ResultStore` / `WorkspaceSlots`；数据身份走 `SetId`，视觉顺序不是权威。`ResultStore::move_set` 内核 API 与其单测保留备用。
- **钉住 / 槽位双轨收口**：删除 `editor_workspace/slot.rs` 的 `SlotState.pinned`、`RunDecision`、`WorkspaceSlots::on_run / set_pinned / rename / last_result(+last_result_id)` 与 `SlotError::InvalidState` 及仅服务它们的自测；`WorkspaceSlots` 只保留槽位结构 / 活动 / 关闭 / 计数。钉住唯一权威是 `ResultStore` 的 `SetSlot.pinned`（`is_pinned` 保留，批量 `pinned()` 投影随旧条删除），重跑落位由发起边界 `resolve_placement` 决策（见 13.8）。连接绑定的 `binding.pinned` 与 `ResultPageState.pinned`（右键菜单文案）是另一对象，未误删。
- **测试迁移**：集成 `tests/editor_result_view.rs` 旧 `input.tabs` 断言改为直接钉 store 权威事实（`sets(doc).len()/sql`、`is_pinned`、`entry.analysis/channel/failed`）；新增 `editor_result_view` 内联 `tab_label` 单测；删除 `sets.rs` 与 slot 双轨专属测试。
- **验证**：`cargo check -p rds-app --tests` 0 warning；`rds-result-panel --lib` 603 passed；`rds-app --lib` 134 passed；`editor_gateway` 91、`editor_adapter` 29 passed；`editor_result_view` 31 passed / 1 failed，唯一红仍是刀 4 基线 `a_failed_entry_projects_an_error_card_without_grid`（卡在 `toolbar.failed` 错误卡投影，stash 基线同红），不在刀 3 改绿。
- **遗留（归刀 4 / 真机视觉补齐）**：旧 sets 条上的失败红标、「分析」徽标、钉住图标尚未投影到 Dock 原生页签（当前页签标题仅纯文本 `tab_label`，`ResultPageState.pinned` 只驱动右键菜单文案）；失败 / 输出页合并与错误卡投影在刀 4 处理。

### 13.10 落地更新（2026-12-28，刀 4 输出页合并、两套 Host 合一与测试迁移）

> 完整提交链、文件清单与验证数字见 `doc-result-workspace-plan-2026-12-27.md` §9.6；本节只记录对 13.5 待拍板项的最终结论与口径演进。

- **13.5-1 重跑替换**：已按 13.8 落地口径 A（普通运行 Replace 复用当前页、钉住页重跑 NewSet、显式「追加结果页」/ EXPLAIN / 批处理 / 脚本恒 NewSet），不再讨论。
- **13.5-2 执行中关 Tab**：用户拍板方案 A（有在途查询弹确认，「取消并关闭」先取消再销毁、「继续等待」留下），但**实现归刀 5（#37）**；取消能力需先核实 `exec-channel` / 驱动，不支持时对话框明确「关闭 UI 不保证源库查询立即停止」。
- **13.5-3 实体策略**：按策略 A 落地（13.7）：每个打开的结果页保留活 `Entity<ResultPanel>`，Dock ✕ 经共享移除队列由 Host 在 render / refresh 开头统一回收。
- **13.5-4 失败是否新增错误 Tab**：最终采用第三种形态——**不新增独立错误结果 Tab**，而是 `OutputLog` 单一真相 + 日志页错误条目与单元输出页错误卡：主查询失败写 Error 日志并自动展开日志页、定位最新错误，旧成功结果页与网格保留（`editor_result_store` 用例锁定「失败追加日志但不删旧网格」）；表格失败但槽内无网格时，单元输出页投影为 danger 错误卡而不是空网格。
- **13.5-5 独立窗口**：本期不做（见 13.6）。
- **输出页结构（取代 §4.3 早期「日志作为 cells 页内次级分区」设想）**：拆成日志页（`OutputLogPanel`，✕ 隐藏保内核、工具栏再开）与单元输出页（`CellsOutputPanel`，cells 卡栈 / 单次回执只读投影）两个可关辅助页，共用内层 `WorkspaceDock` 与统一 `EditorResultHost`；旧 `EditorOutputHost` + `editor_output_view.rs` 物理删除，不留双轨兼容。
- **日志入口与 Dock 收起（用户多轮纠正后定稿）**：日志入口在内层 Dock 工具栏右端「日志」按钮（`ensure_log_page`），不做状态栏常驻兜底、不做首屏占位 mock；所有页签（含最后一个）可关，关光后收起整个结果 Dock；全关后不设常驻日志入口（决策 2 b），下次执行 / 失败自动展开。日志页 ✕ 仅隐藏保 `OutputLog`，结果页 ✕ 删除该 `Set`，二者语义不同。
- **执行反馈**：针对「连续执行两次 SQL 完全无反馈、误以为没执行」，`2b263efa` 修复 `CONN_NO_ACTIVE` 会话竞态并在状态栏下沿加常驻进度条（空闲淡 track、只切 loading，避免跑完消失导致编辑器抖动）；执行中再点执行的 B 方案（先取消旧再发新）随 #37 落地。
- **去本地能力（用户拍板）**：单元输出只读网格不做本地排序、本地筛选与列 hook（旧测试第 10–12 例不迁移）；SQL 主网格「下发 SQL」的筛选条 / 列菜单排序筛选保留并已随 `021f4af8` 落地（含 `origin_sql` 来源 SQL 与 `OpenSqlInEditor`）。
- **测试迁移**：旧 `tests/editor_output_view.rs` 17 例按架构分层承接（store 12 / cells 内联 9 / pump 11 / gateway 装配 / panel 投影新增 6），不机械复制；详见 plan §9.6。
- **fmt 漂移**：工具链升级到 1.100.0 / rustfmt 1.11.0 后全仓存量代码普遍不符合默认格式且无 `rustfmt.toml`；本特性只格式化新建文件与本刀改动文件，全仓统一 fmt 另开 chore，不夹带在功能提交。
- **遗留**：#50 Dock 慢需 release 分段计时（无证据不臆断）；#37 关 Tab 生命周期；#39 标题栏 / 标签栏统一与弱边框；#38 真机验收与本地合回 `main`（不 push）。

---

## 14. 2026-12-28 已拆出

本节已整理为独立文档：[`../analytics_resource/result-set-analysis-insight-materialization-2026-12-28.md`](../analytics_resource/result-set-analysis-insight-materialization-2026-12-28.md)。

核心口径：候选值只来自当前内存/spill 数据且不做结果集版本计划；分析先确认表名、注释和临时/持久去向，洞察进入取数流程；用户确认后再通过任务流续取、批量写入、登记或提升，不能把局部结果冒充全量。
