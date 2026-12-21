# 洞察模块（M8）· 开发方案（Phase 0–5 + 中间工作页 + 去评级化收口）

> 状态：**Phase 0–5 已完成**；2026-10-18 落地中间 EDA 工作页 / 多表对比 v1 / 会话集合模型；2026-10-25 收口检查器四态、DuckDB-only 科研统计、四个缺口与**去评级化**（表 / 列画像撤总分与等级，审计评级归 M6）。关联文件：`insight-eda-prototype.html`（现行对齐基准原型）、`insight-architecture.md`（设计理念与架构）、`insight-cleanup-2026-10.md`（本轮收口清单）
> 前置：v1 行为蓝本 `v1/backend/src/core/insight/` + `core/services/{insight_engine,quality_scorer,table_profile_service}.rs`，已迁移至 `crates/insight`；v1 前端蓝本 `v1/frontend/extensions/builtin/workbench/ui/components/panels/`（7 个 Vue 组件 + `insight-store.ts`）
> 复用 `project-dev-plan.md` / `editor-dev-plan.md` 的推进方式：Phase 划分 → 文件落点 → 验收 → 测试场景 → 风险
> **范围**：库 / 表 / 列画像（事实统计 + 分布 + 样本）、检查器四态命中事实、规则引擎与规则管理、多列关系分析、Schema 结构洞察报告、会话内集合与多表对比、洞察快照历史。**不含** SQL 执行（M5 编辑器）、对象树内省（M4）、Mock 生成（M7）、资源目录与审计 / 评级 / 长期归档（M6）——只经服务与命令协作。**表 / 列画像不出质量总分与等级**。

### 已确认决策（2026-09-15）

| # | 决策 | 出处 |
| --- | --- | --- |
| 1 | **规则随项目走**：项目规则落 `{项目}/.RSmeta/insight-rules/`，进 git、可 diff、可手工编辑（正文以文件为唯一真相源） | 本节 §4.1 |
| 2 | **规则作用域三层**：`Builtin`（编译期内嵌）→ `Global`（用户级，跨项目）→ `Project`（项目级），后者覆盖前者 | §4.1 |
| 3 | **规则正文不入库，只入索引**：库表只存 scope / checksum / enabled / 校验状态，正文归文件 | §4.2 |
| 4 | 规则**可禁用**（含内置规则），经索引表抑制记录实现，不改文件 | §4.2 |
| 5 | 规则热加载走**目录监听**（复用 `ThemeRegistry::watch_dir` 同款机制），不设「重新加载」按钮作为唯一入口 | §4.3 |
| 6 | 洞察 UI 归属 `crates/insight`——**2026-09-16 定案为方案 A**（依据：架构硬约束允许 Feature 直接依赖 gpui-kit 并把同一能力的 model / service / view 放同一 crate；`project` 先例已跑通；`panels/` 已 8600+ 行不宜再增） | §3.1 |
| 7 | 多列分析**重新设计**，不照搬 v1（v1 该功能从未跑通） | §5 Phase 3 |
| 8 | 快照持久化链路在 Phase 0 闭合（`InsightStorage` 构造点接线），不留到最后 | §5 Phase 0 |
| 9 | 保留 v1 「项目 → 全局」手动 reload 语义**不采纳**：注册表按项目根缓存，消除调用方义务 | §4.3 |

---

## 0. 进度记录（最近在前）

### 2026-11-06 — 类型面扩展第二步：DECIMAL Decimal128 全链 + PG 时间族/NUMERIC 直取

**已落地并验证**（driver 100 + shared 59 + engine 219 + insight 280 全绿；clippy 零错误）：

| 项 | 内容 | 落点 |
| --- | --- | --- |
| MySQL DECIMAL | 声明 DECIMAL/NEWDECIMAL **直取 BigDecimal → Decimal128**（i128 mantissa + scale；超 i128 巨精度列回退文本不出错）；不再交文本档 | `driver/native/mysql.rs` |
| PG 时间族 + NUMERIC | 直取档同构：timestamptz（DateTime\<Utc\>→Timestamp(µs)）/ timestamp / date / time / **numeric**（探测链对它们全失败→Utf8 兜底的历史终结）；直取在探测循环外拦截（`pg_direct_kind`） | `driver/native/postgres.rs` |
| engine DDL | `arrow_type_to_ddl` 返回 String，Decimal128(p,s) → **DECIMAL(p,s)** 原样落 DDL（此前暂 DOUBLE） | `engine/.../analysis.rs` |
| shared 显示 | Decimal128 → **保精度文本**（手写 i128+scale 还原，SQL 语义**保留 scale 位小数**不截尾零：DECIMAL(10,2) 显示 .90）；粗粒度 column_types 补 DECIMAL | `shared/models.rs` |
| 闭环 | MySQL price DECIMAL(10,2) → Decimal128 → DuckDB **DECIMAL(10,2)** 列 → numeric-stats `::DOUBLE` 聚合保真 + 网格显示原文 | — |
| 依赖 | driver 显式 bigdecimal + num-traits（workspace 注册；ToPrimitive for BigInt） | `Cargo.toml` × 2 |

**测试**：shared（DECIMAL 三形态显示：正常/负数/纯小数 + scale 保留语义）、driver（decimal_precision clamp）、engine（直灌 DECIMAL 类型断言可后续真机补）。

### 2026-11-06 — 驱动类型面扩展第一步：MySQL 时间族 + Arrow 直灌洞察取样（P1-8b 第一段）

**范围拍板**：先 MySQL 时间族（DATETIME/TIMESTAMP/DATE/TIME——时间列被打成文本的根因，YData 时间列卡的前置），DECIMAL Decimal128 全链与 PG 时间族下一批。**已落地并验证**（driver 98 + shared 58 + engine 219 + insight 280 + e2e 14 + 契约 7 全绿；clippy 零错误）：

| 项 | 内容 | 落点 |
| --- | --- | --- |
| 时间族直取 | `mysql_rows_to_arrow`：声明类型 DATETIME/TIMESTAMP→**Arrow Timestamp(µs)**、DATE→Date32、TIME→Time64(µs)（sqlx-mysql 已带 chrono feature，`NaiveDateTime/NaiveDate/NaiveTime` 直取，不再被探测链解成字符串）；`mysql_time_kind` 纯函数 + 判定测试 | `driver/native/mysql.rs` |
| 下游显示 | `column_types` 粗粒度补时间族（Timestamp→DATETIME / Date32/64→DATE / Time→TIME——网格徽标不再 TEXT）；`arrow_value_at` 时间数组→**格式化文本**（"YYYY-MM-DD HH:MM:SS[.fff]"，MySQL DATETIME 无时区语义按 UTC 解释） | `shared/models.rs` |
| **Arrow 直灌** | 新 `create_analysis_temp_table_arrow`：类型从 Arrow schema 直接映射 DDL（`arrow_type_to_ddl` 保守映射，DECIMAL 暂 DOUBLE），数据走 duckdb crate **appender-arrow**（`append_record_batch` + flush，C++ 侧灌入不过 Rust 值序列化）；失败收半成品；**洞察取样切换**：源库路径 batches 非空走直灌、缺失回退 JSON 打型 | `engine/duckdb/temp_table/analysis.rs` + `insight/service/persistence.rs` |
| 闭环价值 | MySQL DATETIME → Arrow Timestamp → **DuckDB TIMESTAMP 临时表**——洞察时间列卡（datetime.rs）首次有真数据；结果网格类型徽标正确；直灌免 JSON 往返（大表取样更快） | — |
| 测试 | engine 直灌端到端（Timestamp/Date32/Utf8/Int64 batch → DESCRIBE 断言 `created=TIMESTAMP` / `day=DATE` + 行数）；shared 时间格式化 + column_types；driver 时间族判定 | 各文件测试模块 |

**下一批（已登记）**：DECIMAL→Decimal128 全链（驱动 bigdecimal→i128 + DuckDB DECIMAL DDL）、PG 时间族同构扩展、`execute_duckdb_analysis` 结果集物化路径切换直灌。

### 2026-11-06 — EDA 点击闪退修复（a11y 重复 id 第二轮：渲染器同帧共存）+ D12 测试 flake 根治

**闪退**（panic-1793923115/23241 等，仍是 `Duplicate a11y node id`，但联动循环已修复不复现）：真机操作「EDA 页面点击其它区域」触发。**根因（代码面锁定）**：同一列的分布图渲染器被 **Stats 右栏 / Dist 区 / 折叠行 mini 三处共用**，而 Collapsible **收起后内容保持挂载**（motion_id 语义）——三处可能同帧共存，Progress id 只按「列」区分 → 同帧重复注册。**修复**：① `quantile_strip` 色块段去掉无谓 `.id()`（纯 div 无交互，id 需求只属于可交互元素）；② `mini_freq_rows` 加 **variant 前缀**（折叠行 `"fold"` / 右栏 `"zone"`）——同列不同位不同 id；③ Stats 右栏改用 **mini 渲染器**（`type_mini_chart`，无 `dist-*` id）不再共用完整 `dist_visual`——`dist-*` id 从此只属于 Dist 区。原则固话：**带 id 的元素在同一帧内、同一 id 只能出现一次；共用渲染器必须携带位置前缀**。

**D12 测试 flake 根治**：`INSIGHT_MAX_CONCURRENT` 拆 `#[cfg(test)] 64` / 非 test 4——窗口级测试并行度高（test-threads=核数），多评估用例并发抢 4 permit 是 flake 根因；背压语义属生产，测试不模拟资源紧张。4 连跑全绿（此前约 1/3 概率红）。

**验证**：lib 280（4 连跑）+ e2e 14 + 契约 7 全绿；examples 编译过。落点 `colcard/{numeric,text,datetime,mod}.rs` + `insight_engine.rs`。

### 2026-11-06 — YData 详细布局收口（表格化统计行 / 警告块 / 极值双小表）

展开体**显示方式**对齐 YData 的最后一批（数据面补齐 + 渲染质感）。**已验证**（lib 280 + e2e 14 + 契约 7 全绿；examples 编译过；lib 全量并行下评估用例仍偶发 D12 配额 flake——降线程必过，已知环境问题）：

| 项 | 内容 | 落点 |
| --- | --- | --- |
| 统计表表格化 | `zone_rows` 从纯文本键值行升级为**真表格**：外框 + label 格（灰底定宽）+ value 格 + 行间 border——YData 统计表的质感；分组渲染（zone_rows_grouped）自动继承 | `helpers.rs`（唯一消费方是 colcard Stats，视觉全局统一） |
| 警告块 | 展开体顶部（规则开关下、tabs 上）**未命中告警框**：`⚠ n 项未命中` + 前 3 条 name:detail + 等价计数——YData Warnings 的展开体顶部呈现；不用切到检查器区就知道问题 | `colcard/mod.rs` |
| 极值双小表 | 新内置规则 **`numeric-extremes`**（19 条）：最小 5 / 最大 5 个不同值 + 出现次数（UNION ALL 单条查询，值 `::VARCHAR` 文本化保真）；引擎两条链（自算/预计算）挂 `get_column_extremes_internal`；`ColumnInsightFull.extremes`（serde default 旧快照兼容）→ `TableColumnView.extremes`（with_column_detail 回填）→ Dist 区直方图下方**双小表**（并排，值+×计数） | 规则 TOML + `rule_types.rs`（COUNT 19）+ `insight_engine.rs` + `model/types.rs` + `model/profile.rs` + `colcard/numeric.rs` |

**不追（终版口径）**：bin 调节 / log 轴（不做交互）；Memory size per column（列级行数不可得）；Sample 整行表（表级视图）。

### 2026-11-06 — 单列面板对齐 YData 三件（计数组 / 分位条 / Miss 前置）

展开体面板继续对齐 YData（数据全部现成，纯渲染零新取数）。**已验证**（lib 280 + e2e 14 + 契约 7 全绿）：

| 项 | 内容 | 落点 |
| --- | --- | --- |
| 计数组 | Stats 左表最前统一插「计数」组（空值数 / 唯一值，精确计数来自表级摘要）——YData Overview 的 Distinct/Missing 对应物，全类型通用 | `colcard/mod.rs`（type_stats_groups 前置插入，类型分派改名 `type_stats_groups_by_kind`） |
| 分位条 | 数值卡 Dist 区直方图上方：min→max 轨道按 P25/中位/P75 分四段交替着色，段宽 = 分位间距（一眼看出集中侧）+ 五分位 tick 行——YData Statistics 分位可视化的对应物，纯渲染无交互（按用户指示不追图交互） | `colcard/numeric.rs`（quantile_strip，常数列回退不渲染） |
| Miss 前置 | 检查器列表**未命中条目排最前**（YData Warnings 语义：问题一眼看到）；其余保持原序 | `colcard/mod.rs`（render_checker_list） |

### 2026-11-06 — 列分布单列化（用户拍板：一个字段一行，废弃双列网格）

列分布段**一列一行**：每张列卡占满整行（`render_col_section` 废弃 chunks(2)
双列切行）——折叠行的统计块 + 右端 240px 迷你图本就按全宽设计，半宽格子放不下；
对齐 YData 单列卡流。渐进渲染 / 锚点跳转 / 交互接线不变。相关注释同步
（`ui.rs` MIN_WIDTH / `workspace/mod.rs`）。**已验证**（lib 280 + e2e 14 + 契约 7 全绿）。
落点 `workspace/eda.rs`。

### 2026-11-06 — YData 密度收口三件（折叠统计块 / 分组统计表 / 16 柱直方图）

对齐差距盘点（折叠行信息密度 / 统计表组织 / 柱数）的收口批。**已落地并验证**（lib **280** + e2e 14 + 契约 7 全绿；examples 编译过）：

| 项 | 内容 | 落点 |
| --- | --- | --- |
| 折叠行统计块 | 类型专属内联块：数值=**均值 + 范围**、文本=Top 值×计数、时间=起止、布尔=真占比——YData「折叠头一眼读全」的核心；**检查器未命中数直接亮在折叠行**（`⚠ n 未命中` danger，YData 行内告警对应物，数据来自已算好的 checker 零查询） | 新 `colcard/folded.rs`（自 mod.rs 抽出，mod.rs 回归纯骨架） |
| 分组统计表 | 数值卡按 **概览 / 分位 / 离散 / 形状** 四组、文本=长度/频次、时间=范围/频次（对齐 YData Statistics 分组呈现）；布尔三行平铺不分組。新原语 `zone_rows_grouped`（空标题组平铺） | `colcard/{numeric,text,datetime}.rs` + `helpers.rs` |
| 16 柱直方图 | 内置 `histogram` 规则 10→**16** 分箱（GENERATE_SERIES + 边界同步）；引擎取样迷你直方图 8→16 柱；展示 limit 全部 16；折叠行迷你图宽 176→**240px**（`INSIGHT_CARD_VIS_WIDTH` 15rem，契约同步） | `insight-rules/column/histogram.rule.toml` + `insight_engine.rs` + `colcard/numeric.rs` + `ui.rs` + 契约 |

**不追项（维持盘点结论）**：bin 调节 / log 轴（交互成本高）、Sample 整行表（表级视图）、文本长度分布 / 时间多档直方图（依赖驱动层类型面 P1-8b）。

### 2026-11-06 — 列卡 YData 版式定稿：colcard/ 类型拆分（一列一行）+ 样本图自愈

**版式定稿**（对齐 YData）：**一列一行可展开卡**——折叠行 = 名称 + 类型徽标 +
缺失/唯一 + 探索价值 + **右端常驻迷你图**（类型专属；缺席给四档原因短文案，措辞与
真因一致：评估中断可补算 / 评估中 / 类型未识别 / 取样统计未就绪可重算——不再一律
写「样本不足」）；展开体 = 规则开关 + 五区 Tab（基础统计**左表右图** / 分布 / 检查器 /
样本 / 规则）+ 检查器汇总 + SQL 入口。**已落地并验证**（lib **280** + e2e 14 +
契约 7 全绿；examples 编译过；3 连跑稳定）：

| 项 | 内容 | 落点 |
| --- | --- | --- |
| colcard/ 拆分 | 新目录五文件：`mod.rs`（骨架：折叠行 + Collapsible + 五区分派 + 检查器/样本/规则区 + **事件接线清单注释**）+ `numeric.rs` / `text.rs` / `datetime.rs` / `boolean.rs`（各持「统计行集 + 分布图 + 迷你图」；numeric 增 P95/0值/负值行）；eda.rs 切除 ~1200 行瘦身，只留筛选器 + 行列表 + 缺失矩阵 | `workspace/colcard/`（5 新文件，契约逐个登记）+ `workspace/eda.rs` |
| 样本图自愈 | 评估收尾时若 Sample scope 下有列缺 mini_stats（初算失败/时序残留）→ **自动重发一次取样现算**（幂等）；mini 现算失败日志 debug→**warn**（真机排障可见——上轮 10/10 无图时日志查不到即此因） | `jobs/table.rs` + `jobs/profile.rs` |
| 文案准确化 | 「样本不足，未生成分布图」措辞废弃（与真因不符）；LIMIT 500 对小表即全表、对大表是预览语义，全量档有完整直方图——口径不变，只修文案 | `colcard/mod.rs` |

**接线清单防错**（劣迹对策）：搬迁时事件 id 全部保持原样（toggle/recalc/zones/
colrule-load/colrule-sql/col-sql 六组），清单写进 colcard/mod.rs 头注——下次改这里
先对照。**已知边界**：时间列卡（datetime.rs）在驱动层类型面扩展前少有真实数据
（JSON 打型把 DATETIME 打成文本走 text 卡），结构先落。

### 2026-11-06 — 真机三连修：双栏联动死循环（panic 根因）/ mini_stats 竞态 / YData 差异盘点

**日志证据**（`.rds/logs/app.2026-11-05` + 4 个 panic 日志）：

1. **双栏联动死循环 → 崩溃**：`【探针】目标切换 → 打开探查确认窗口` 以 40ms 间隔无限循环 → 同帧几十个探查确认窗 → `Duplicate a11y node id` panic ×4。**根因**：宿主 observe 联动（view.rs:1062）比较「右栏 target ≠ 中间页 target」，而右栏 `set_target` 对**源目标**只开确认窗**不落 target**（C3 设计，确认在中间页）——右栏 target 永不落下，中间页每次回填（85 万行表评估逐列，每秒多次）都重推右栏。**修复**：① observe 在中间页探查窗开着时不同步（`probe_confirm_open()`）；② 右栏同步改 `set_target_loaded`（中间页已落 target = 已确认，右栏属会话内导航）；③ `set_right_insight_target` 对新源目标不同步（等确认后 observe 补齐）。
2. **mini_stats 竞态 → 10/10 列「样本不足，未生成分布图」**：评估循环回填从循环外累积的 `current` 整体覆盖面板，把先到的取样档迷你统计冲掉。**修复**：回填改 `merge_onto(&面板现值)`——评估流只携带进度 / 明细 / 中断，其余（mini / sample / dup_rows）保留现值；列清单不一致退回整体覆盖。+回归测试。
3. **慢查询 85 万行 / 14.98s**（`order_item` 全量档）：P1-8a 护栏（100 万）没拦 85 万——按拍板口径属放行区间，但 JSON 往返 + 评估代价已明显过重。**登记观察项**：真机数据支持把源库全量档阈值收紧（待拍板）；编辑器列分布的 `created_at`/`product_price` 被打成「文本」= JSON 打型类型损失（P1-8b 查证结论的真机实证）。

**验证**：lib **280**（+1 merge_onto 竞态回归）+ e2e 14 + 契约 7 全绿；workbench 编译通过（其契约 2 失败属 mock 并行未完成工作）。

### 2026-11-06 — EDA 列卡 YData 密度对齐（左表右图 + 规则 Tab + SQL 入口）

**背景**：列分布信息密度与 YData Profiling 差距大——YData 一字段一卡 = 左统计表
+ 右图可切换 Tab。定稿：**Stats Tab 改左右双栏**（左 = 键值统计表，右 = 分布图，
与 Dist 同源同数据）；新增**「规则」Tab**（本产品超出 YData 的部分）= 适用该列的
规则摘要（id / 名称 / 描述 + 已代入参数的 SQL）+ SQL 入口（编辑器查看不执行）。
**已落地并验证**（lib 279 + e2e 14 + 契约 7 全绿；examples 编译过）：

| 项 | 内容 | 落点 |
| --- | --- | --- |
| 统计扩展 | `numeric-stats` 规则增 **0 值 / 负值 / P95** 三个输出（TOML + 引擎解析 + `NumericStats` 字段，serde default 旧快照兼容）；预览示例同步 | `insight-rules/column/numeric-stats.rule.toml` + `insight_engine.rs` + `model/types.rs` |
| 精确计数 | `TableColumnView` 增 `null_count` / `unique_count`（表级摘要回填精确值，卡头仍百分比） | `model/profile.rs` |
| 左表右图 | Stats 区 `h_flex` 双栏：左 `zone_rows` 统计表（flex_1）+ 右 `render_col_dist_visual` 纯图（定宽 `INSIGHT_CARD_VIS_WIDTH` 11rem）；图与 Dist 区同源渲染（数值直方图 / 文本 Top / 时间月度 / 布尔占比） | `workspace/eda.rs` + `ui.rs`（契约登记） |
| 规则 Tab | `ColZone::Rules`（5 Tab）；`InsightService::column_rule_briefs`：类型族匹配（`applies_to` ∋ 族或 Any）+ 单列参数代入 `build_sql`（提为 pub(crate)），multi/多列参数规则排除；摘要经 `ColumnRuleBrief` 展示，SQL 按钮发 `OpenSqlRequested` | `service/mod.rs` + `model/mod.rs` + `model/columns.rs`（`rule_family`）+ `rule_executor.rs` |
| 惰性载入 | 切到 Rules Tab（或首次点「载入规则摘要」按钮）→ 后台代入 → `col_rules` 缓存回填；render 纯读 | `workspace/mod.rs`（col_rules）+ `eda.rs`（ensure_col_rules） |
| 顺手修回归 | 模态化改写曾丢 `amount_group` 的 `on_change`（数据量 Radio 点选无反应）——补回 | `probe_dialog.rs` |

**同批并行改动说明**：工作区混有另一会话的 insight 未提交改动（取样标签动态化 /
集合按钮左对齐 / dist_bars 加 scope 参数——本批代码编译依赖），一并入库；mock 侧
改动（列分区重构）未完成、不卷入。

### 2026-11-03 — 信任横幅话术区分 + 集合空态组件化 + P1-8b 查证收口（backlog 1–4 批）

| 项 | 状态 | 内容 |
| --- | --- | --- |
| ① P1-8b Arrow 直灌 | **查证后不做**（结论如下） | 驱动层 `mysql_rows_to_arrow` 类型面实测为 **bool/i64/f64/binary/utf8 五族**——DECIMAL 已在驱动层压成 f64、日期无专型。Arrow 直灌的「类型保真」前提不成立，只剩免 JSON 往返的性能收益，不抵复杂度。**方向修正**：先扩驱动层类型面（Decimal128 / Timestamp / Date 位列 Arrow），此后直灌才有意义；届时按上一条登记的 `create_analysis_temp_table_arrow` 方案实施 |
| ② P2-12 InsightView 拆分 | **方案定稿待实施** | 四组内聚子状态：`multi_*`（表单选择/执行/提示）、`history_*`（保存/清理/对比/提示）、`overlap_*`（结果/执行/提示）、`set_*`（集合/多选/勾选）各成 struct，字段访问点集中在 insight_view.rs 本体 + view/{multi,history,set}.rs + jobs；probe/scope/prefs 三小组随做随并。纯重构无行为变化，整段会话做 |
| ③ 右栏「引向中央」按钮化 | **并入 P2-12 同批** | drill 表画像卡尾「…完整清单见中间报告」说明行 → 语义 Button（新事件 `OpenWorkspaceRequested` → 宿主 `focus_insight_workspace_tab`）；说明行本身已是有效引导，单独做跨 crate 改动收益薄，与拆分同批顺手接 |
| ④a 信任横幅话术 | **已落地** | 新增 `trust_content_changed`（记录 Trusted ∧ 生效非 Trusted = 指纹不符）→ `PendingRulesView.content_changed` → 横幅三分支：declined / **「内容已变化（你此前信任的是旧版本），重新确认后按新内容装配」** / 首次未信任——指纹变化场景用户要知道**为什么又问了一次**，被当首次打扰会以为信任丢了 |
| ④b 集合空态 | **已落地** | 右栏集合空态升标准 `Empty` 组件（与中央工作页同一口径；标题+引导说「去哪儿开始」：导航树右键 / 草稿箱 / 分析存档） |

**验证**：lib **279**（+1：content_changed 透传断言）+ e2e 14 + 契约 7/9 全绿。落点：`lib.rs`（`trust_record_at` 抽取 + `trust_content_changed`）、`rule_view/{data,view,mod}.rs`、`service/mod.rs`（snapshot 三元组）、`view/set.rs`。

### 2026-11-03 — P1-8a 源库全量档护栏（+ P1-8b Arrow 直灌方案登记）

**P1-8a 已落地**（lib **278** + e2e 14 + 契约 7/9 全绿）：源库连接路径的「全量档」
先 `COUNT(*)` 过护栏（`SOURCE_FULL_GUARD_ROWS` = 1,000,000，边界含），超限**拒拉并
给替代路径**（改取样档 / 先过滤）——这一路数据要整表过 Rust（JSON 值往返），千万行
表是内存尖峰 + 15s 超时的必然失败；DuckDB 内存库路径（文件类）有内存闸（D51）与
溢写兜底，不设闸。**不做静默截断**（截断的「全量」是假全量）。护栏判定为纯函数
`check_full_guard`（接线与测试分离）。落点 `service/persistence.rs`。

> **2026-12-22 变更（本条已被取代）**：全量档护栏 `SOURCE_FULL_GUARD_ROWS` / `check_full_guard`、
> 以及源库 `COUNT(*)` 预判**均已删除**。源库只做列投影 + `WHERE`，数据量 / 采样 / 种子在引擎内生效，
> 上限交给引擎 `FetchAllBudget`（100 万行 ∧ 256 MiB）。见
> `insight-fetch-budget-decision.md` §9。

**P1-8b（Arrow 直灌，未做——实现方案已定）**：源库路径现走 `result_columns_and_rows`
→ `create_analysis_temp_table`（JSON 打型），DECIMAL→f64、日期→字符串有精度/类型
损失。改法：`QueryResult.batches`（native 驱动已带 Arrow + schema）→ 新增
`engine::duckdb::analysis::create_analysis_temp_table_arrow`：① Arrow `DataType` →
DuckDB DDL 列类型映射；② duckdb crate 的 `appender-arrow` feature（workspace 已启用
未使用）`Appender` 批量灌入；③ 空表（0 批）回退 JSON 路径保列名。前置查证：
native 驱动 sqlx→Arrow 转换层的类型保真度（若该层已丢 DECIMAL 精度，需先修驱动层）。

> **2026-12-22 变更（本条已部分落地）**：`create_analysis_temp_table_arrow` 已进
> `engine::duckdb::analysis`，`sample_from_connection` 在载荷为**单批 `Batches`** 时
> 直接 Arrow 直灌（类型保真），多批 / 行式载荷才回落 `create_analysis_temp_table` 的
> JSON 打型（正确性优先于类型精度，多段累计会走到这条回落）。

**收益面**：不只洞察——联邦 / 结果集二次分析共用 `source_picker` 内核，取样通道
是三方复用面。量级：中（引擎侧 ~150 行 + 类型映射表 + 双路径回归）。

### 2026-11-02 — UI 建议清单落地（1–9 批：4 项实装 / 2 项查证已达标 / 3 项裁定缓行）

**实装**（lib **277** + e2e 14 + 契约 7/9 全绿）：

| 项 | 内容 | 落点 |
| --- | --- | --- |
| ① 空图原因 | 列卡**折叠态**迷你图缺席给原因行（评估中断可补算 / 评估中 / 类型未识别 / 样本不足四档；展开态分布区原因提示此前已有） | `workspace/eda.rs` |
| ② 徽标一致 | 列卡「未完成」由手拼纯文本改 `Tag::color(Amber)`（与类型 / 探索徽标同一样式面）；「检查器 N/M」为复合比率，Badge::count 表达不了，维持语义色文本 | 同上 |
| ③ 五卡跳转 | 五卡正下方「缺失矩阵 → / 列分布 →」直达小按钮（语义 Button 键盘可达；Tab 条与五卡间隔着类型分布与值得关注两段） | `workspace/overview.rs` |
| ⑥ 弹窗收尾 | 底部按钮迁移 `DialogButtonProps`（信任门同款：on_ok 返回值=应否关窗，解析失败行内提示保留不关）；表单自绘按钮行删除、「探查全部」留提示区 | `probe_dialog.rs` + `mod.rs` + `insight_view.rs`（confirm 返回 bool） |
| ⑦ 大表缓解 | 列分布渐进渲染：超 `INSIGHT_WS_COL_RENDER_CAP`(40) 默认渲染前 40 张 + 「显示全部」；锚点跳转 / 折叠态与全量一致（虚拟列表 #14 专项后再换） | `workspace/eda.rs` + `mod.rs`（col_show_all）+ `ui.rs` |

**查证已达标（不动）**：④ 列卡折叠已是 `Collapsible + motion_id`（spring 揭示，收起不丢状态）；⑧ `dist_bars` 每行已带区间 label + 计数文本，hover 增值有限。

**裁定缓行**：⑤ 集合空态已有引导文案（「去哪儿进洞察」），升 Empty 组件留待右栏整体改版一起做；⑨ 右栏/中央信息分层是**行为改版**（下钻区是 D1/D35 结构），需右栏使用频率数据拍板后专项；ESC 关闭探查窗——上游 Dialog 无 dismiss/escape 钩子（vendor 0.8.1 查证），待上游补 API 后接 `cancel_probe_dialog`。

### 2026-11-02 — 布局四问题收口（用户反馈：探查窗模态化 / 集合行对齐 / 列分布图表 / 标题去重）

**已完成并验证**（lib **277** + e2e 14 + 契约 7/9 全绿；examples 编译通过）：

| 问题 | 根因 | 处置 | 落点 |
| --- | --- | --- | --- |
| ① 探查确认窗内嵌中央区，应弹出 | C3 落地时占满 `render_insight_content` | 改**模态弹窗**：表单体抽成独立实体 `ProbeDialogBody`（对话框架构下逐帧重渲，`rule_view` 同款——builder 只跑一次，纯 Div 是静态快照）；面板观察 `probe_dialog` 状态变迁经存下的窗口句柄 `open_dialog` / `close_dialog`（`on_added_to` / 首帧 render 存句柄，`sync_probe_modal` 带 `probe_modal_open` 去重）；中央区在确认期间落到空态引导。宽度常量 `INSIGHT_PROBE_DIALOG_WIDTH`(30rem)，契约基线登记 | `workspace/probe_dialog.rs`（实体化重写）+ `workspace/mod.rs` + `overview.rs`（删内嵌分支）+ `ui.rs` |
| ② 右栏集合行名称不对齐 | 来源徽标文案 2~3 字宽（源表/结果集/文件），名称起点随类型漂移 | 徽标列定宽 `INSIGHT_SET_KIND_WIDTH`(4rem) | `view/set.rs` + `ui.rs` |
| ③ 列分布没有图表 | 默认 scope=Sample 读 `mini_stats`，但迷你统计只在用户手动切档时才算（`SampleInsightRequested` 无自动触发）——首次进入一张图都没有 | `set_table_profile` 自动评估时**顺发**取样档迷你统计（Sample scope 下 500 行轻查询随评估一并发出） | `insight_view.rs` |
| ③ EDA 标题重复 | 表名一处三现：tab 条 + 工具栏切换按钮 label + 尾部「来源 · 表名」chip | 信息分层：**tab = 对象名**（VS Code 约束）；切换按钮 label 改**来源描述**（源目标「来源 xxx」/无来源「切换目标」），tooltip 保留全名；**尾部 chip 整体删除**（来源已由按钮承担）。孤儿 `ellipsize_title` / `INSIGHT_WS_CHIP_MAX_WIDTH` / 基线行一并清理 | `workspace/toolbar.rs` + `ui.rs` + 契约基线 |

**测试**：探查用例改模态断言（Root 包窗口根 + `has_active_dialog` 开/关两态）；模态遮罩下主树不可观测（`find` 可见性语义），「中央区不再内嵌」由删分支本身保证。

### 2026-11-02 — 信任门内容指纹（Q1「更严一档」落地，迁移 027）

**背景**：D53 的已知取舍——「信任绑路径不绑内容，`git pull` 带进新规则不重新确认」——是 Q1 预告过的收严方向。本批把决定绑定到**决定时的规则集内容**。**已完成并验证**（lib **277**（+4）+ e2e 14 + 契约 7/9 + store 迁移幂等测试全绿）：

| 项 | 内容 | 落点 |
| --- | --- | --- |
| 迁移 027 | `insight_rule_trust` 加 `fingerprint TEXT`；旧记录 NULL = 纯路径语义放行（升级零打扰，下一次决定起绑定）；空规则集的决定绑定空串 `''`（NULL 严格留给旧记录，「先信任空集、后出现文件」也算内容变化） | `crates/store/migrations/global/027_insight_rule_trust_fingerprint.sql` |
| 指纹 | `ruleset_fingerprint`：与索引扫描同一来源（`scan_scope_dir`），`(相对路径, 文件 SHA256)` 排序聚合再哈希——解析失败的文件也算内容；增 / 删 / 改 / 重命名都变，与扫描顺序无关；`sha256_hex` 提为 `pub(crate)` 复用 | `service/rule_trust.rs` + `service/indexer.rs` |
| 读取 | `read_record_at` 返回（决定, 指纹）；缺表 / 缺列（025/027 未跑）/ 出错一律 fail closed | 同上 |
| 写入 | `write` 决定即绑定此刻指纹（decide 链零改动——签名不变，指纹在内部算） | 同上 |
| 生效判定 | 缓存值 `TrustRecord { state, fingerprint }`；`effective_trust`：非 Trusted 不校验；Trusted ∧ 无指纹（旧记录）→ 放行；Trusted ∧ 指纹不符 → **Undecided（不回写库，重新确认时覆盖）** | `lib.rs`（`project_rule_trust` / `apply_project_rule_trust`） |
| 回归 | 指纹基础性质（稳定 / 内容变 / 顺序无关 / 重命名变 / 空目录 None）×3 + 端到端：信任 → `git pull` 模拟新规则 → 降级未确认且 pending 摊开两条 → 重新确认装配 | `rule_trust.rs` / `lib.rs` 测试 |

**取舍（有意接受，手册 §4.7 已同步）**：规则开发者改规则也要重新确认——替代路径是全局层（随本机走，无信任门）。

### 2026-11-02 — 错误分类类型化（K24 ⑬：describe_error 类型优先、子串兜底）

**背景**：面板「要不要给重试」的判断原先完全靠错误 `Display` 文本的子串匹配——而
`CoreError::Connection` / `CommonError::Timeout` 这两个**类型化变体早已存在**，连接
错误文本里只要含 "does not exist" 就会被误判成「结果集失效」（丢重试入口）。**已完成
并验证**（lib **273**（+3）+ e2e 14 + 契约 7/9 全绿）：

| 项 | 内容 | 落点 |
| --- | --- | --- |
| 分类出口 | 新增 `InsightErrorKind`（TooManyConcurrent / ResultExpired / ConnectionTrouble / Other）与 `InsightService::classify_error`；`describe_error` 改为「分类 → 文案 + retryable」映射 | `service/mod.rs`（lib.rs re-export） |
| 类型优先 | `CoreError::Connection(_)` 与 `CommonError::Timeout` 按变体判（不再压平成文本猜子串）；并发配额维持自家常量精确等值 | 同上 |
| 子串兜底 | DuckDB「表不存在 / catalog / binder」与连接类关键词维持原文匹配（engine 尚无 `TableNotFound` 类 typed error），**子串面不扩大**；等 engine 给出结构化分类后收编 | 同上 |
| 回归 | 连接变体文本含 "does not exist" 仍判连接类（旧实现会翻转）；`CommonError::Timeout` 走类型路径；配额 / 失效 / 其它三分类直断 | 同上测试模块 |

### 2026-11-02 — 评估链逐列去冗余（K24 ⑫：表级摘要喂给逐列评估）

**背景**：上一批加固后评估链剩最后一块冗余——逐列评估每列重跑 `COUNT / COUNT(DISTINCT) / typeof`（其中 `COUNT(DISTINCT)` 是**全表重聚合**），而基准 bundle 的列摘要**一次查询**已算出全表各列计数、`DESCRIBE` 已给列类型。**已完成并验证**（`cargo test -p rds-insight --lib` **270 项**（+2 等价性 / 精确计数）+ 集成 **14 项**（含 `stats_agree_with_duckdb_summarize` 交叉校验——预计算路径数字端到端正确）+ 契约 **7 + 9 项**全绿；examples 编译通过；全套连跑 3 次稳定）：

| 项 | 内容 | 落点 |
| --- | --- | --- |
| 精确计数 | `ColumnStatBrief` 增 `total` / `non_null` / `unique`（精确 `i64`，率由计数派生）；摘要 SQL 每列改 `COUNT(col)` + `COUNT(DISTINCT col)`（替代 `AVG(IS NULL)`，免浮点中转；口径不变，`null_rate` / `unique_rate` 语义与取值同旧） | `model/profile.rs` + `insight_engine.rs` |
| 预计算入口 | 新增 `ColumnBasics`（total / non_null / unique / data_type）与 `get_column_stats_with_basics`（统计构建拆出，免三查）、`get_column_insight_full[_on]_with_basics`（画像入口）；`get_column_stats_internal` = 自算 basics + 前者（两路径同源）。计数转 u32 改**饱和**（原 `as u32` 截断回绕） | `insight_engine.rs` |
| 直方图提示 | `get_column_histogram_with_non_null(non_null_hint)`：预计算路径免 `COUNT … WHERE IS NOT NULL` 一查（行数下限直接用摘要值） | 同上 |
| 评估循环接线 | jobs 评估循环：基准改 `get_table_eda_bundle` + `table_profile_view_of`（视图构建与 `profile_table_view` 共用一处），逐列喂 `ColumnBasics`；摘要缺席（该步失败）或列不在摘要 → 回退自算路径（行为同旧）。每列净省 2~3 查（200 列表 ≈ 省 400+ 次查询，其中 199 次为重聚合） | `jobs/table.rs` + `service/mod.rs`（`table_profile_view_of` / 门面 `get_column_insight_full_with_basics`）+ `service/sampling.rs` |
| 一致性口径 | basics 与后续规则查询非同一快照——分析临时表是取样产物、建表后不再写入；表被回收则规则查询自己失败（列灰态可补算）。**等价性测试**钉住两路径 `ColumnStats` 完全一致（数值 / 文本 / 布尔 × 含 NULL 数据） | `insight_engine.rs` 测试 |

**仍不做**（维持上一批口径）：源库连接路径 Full 档的行数上限与 Arrow 化、`InsightView` 状态分组拆分、typed error 替换 `describe_error` 字符串匹配、信任门内容指纹。

### 2026-11-02 — 规则执行器与评估链加固（K24：全量审计 → 8 项收口）

**背景**：对洞察 crate 做了一次全量代码审计（引擎 / 执行器 / 注册表 / 服务 / jobs / 视图宿主 / 规则资产），发现一批正确性与静默失败问题，详见 `insight-architecture.md` §11 K24。**已完成并验证**（`cargo test -p rds-insight --lib` **268 项** + 集成 `column_profile_e2e` **14 项** + 洞察契约 `ui_contract` **7 项** + 外壳契约 **9 项**全绿；`--examples` 编译通过）：

| 项 | 内容 | 落点 |
| --- | --- | --- |
| 双重执行 | 规则 SQL 旧实现「预执行取列名 + `query_map` 再跑一遍」= 每条规则 ×2；改单次执行（`run_query` 回调式，列名从执行后的 `Rows` 反取 `Statement`）——评估链最大单项性能收益 | `rule_executor.rs` |
| 静默丢行 | `execute_list` 的 `filter_map(r.ok())` 违反 D19，行读错误现向上抛 | 同上 |
| single 多行 | 旧实现静默取「最后一行」；改早失败（提示加聚合或声明 `list`） | 同上（+回归用例） |
| 门控 null 语义 | `min` 遇 null 判失败 / `max` 遇 null 通过的不对称，统一为**均不判**（D49 口径；`validate_rule` 注释同步） | `rule_executor.rs` + `rule_registry.rs` |
| 标识符转义 | 手拼 SQL 统一走 `quote_ident`（count / typeof / 样本 / 直方图 / 摘要 / 迷你统计 / 重复行 / overlap / DESCRIBE）；含 `"` 的 CSV 表头不再拼坏查询。**已知边界**：规则参数路径仍拒 `"`，含引号列的逐列规则统计会失败（报错可读） | `insight_engine.rs` |
| 唯一率分母 | `compute_table_column_summary_on` 注释「唯一值数 / 非空行数」、代码除以总行数（含 NULL）——已对齐注释口径（`>0.9` 疑似键判定随之更准） | 同上（+回归用例） |
| 假统计 | `numeric-stats` 被覆盖成输出契约不完整版本时不再 `unwrap_or(0.0)`，早失败点名缺失字段（K10 加固面） | 同上（+回归用例） |
| 评估单列失败不连坐 | `request_table_evaluation` 单列失败改标灰态（C5 补算入口）继续；全列失败才推整页错误态——对齐架构 §5.5（原文一直这么承诺，代码此前是「一列失败整表报废」）。新增 `TableProfileView::with_column_interrupted` | `jobs/table.rs` + `model/profile.rs`（+端到端用例） |
| 表探查一次成型 | 一次表探查（DESCRIBE / 列摘要 / 重复行 / 样本）原各自抢一次 D12 令牌与锁——快速失败窗口 ×4，并行测试下还把偶发配额错误放大成用例失败（实测 1/3 概率）；合并为 `get_table_eda_bundle`（一次令牌 + 一次锁内四段 `*_on`），`profile_table_view` 与 `profile_source_table` 两处重复序列一并收敛 | `insight_engine.rs` + `service/sampling.rs` + `service/persistence.rs` |
| 缓存 | `builtin_rule_ids()`（索引同步热路径）`OnceLock` 缓存，不再每次重解析 18 份内嵌 TOML | `lib.rs` |
| 死代码 | 删 `service::persistence::{profile_column_from_table, batch_evaluate_columns, get_column_insight_history}`（零调用者 + 反引号方言写死 + 唯一残留的旧评分模型生产调用点；2026-09-17「两处样本表改姿势」的受益方即这两个函数，改造随函数删除一并退场，历史记录见 2026-09-17 小节） | `service/persistence.rs` + `service/mod.rs` re-export + `rule_trust.rs` 注释 |
| 静态门 | 黑名单补 `EXECUTE` / `PREPARE` / `ANALYZE` | `rule_registry.rs` |

**本批不做**（另立项）：评估链逐列去冗余（profile 摘要已算过的 null/unique 不必逐列重算，`typeof` 可复用列元数据——表探查侧的四段合并已随 `get_table_eda_bundle` 落地，逐列侧未动）、源库连接路径 Full 档的行数上限与 Arrow 化、`InsightView` 状态分组拆分、typed error 替换 `describe_error` 字符串匹配、信任门内容指纹。

### 2026-11-01 — 版式路线对齐原型（固定栅格 + 整体横向滚动）

**背景**：真机跑 `examples/insight_preview` 后反馈「差距好多」，遂与
`docs/architecture/insight/insight-eda-prototype.html` 逐项比对。结论是**功能不缺，
缺的是版式路线**——实现反而比原型多（spearman / cramer-v / 值重叠 / 探索价值排序）。

| 维度 | 原型 | 原实现 | 本轮处置 |
|---|---|---|---|
| 窄窗策略 | `body{min-width:1000px}` + 整体横向滚 | 响应式换行 / 压缩 | 中央工作页加 `INSIGHT_WS_MIN_WIDTH`(672px) + `overflow_x_scroll` |
| 概览五卡 | `repeat(5,1fr)` **永不换行** | `flex_wrap` + `min_w(176px)` → 换行 | 撤掉 wrap 与 min_w，回 `flex_1` 等分 5 列 |
| 卡内数值字号 | `.o-card .v` = **17px** | 21px（基准 28 × 缩放 0.75） | 收敛为单一 `INSIGHT_CARD_VALUE_REM`=1.0625rem(17px)，删基准 / 缩放两个中间量 |
| 列卡网格 | `repeat(2,1fr)` 固定双列 | `min_w(272px)`，窄时塌单列 | 两张一组切行、行内 `flex_1` 平分（读序与 grid 行优先一致，同行等高） |
| 对比表方向 | **指标为行、表为列** | 表为行、指标为列 | 转置：6 指标行 × N 张表列；新增 `metric_rows` 与 `ui::metric_table_min_width`（按表数算） |

**重要：本轮推翻了上一批布局修复的方向。** 上一批按「响应式换行 / 压缩」修（加
`flex_wrap` + `min_w`），与原型「固定栅格 + 整体横向滚动」正好相反。教训：动手修布局
前必须先确认设计源是**响应式**还是**固定栅格**，否则修得越多离原型越远。

**未动（边界外）**：右栏宽原型 280px vs 实现 `RIGHT_DOCK_WIDTH` 320px——属
`workbench_shell`，非洞察模块，此处仅记录不修改。

**清理**：`INSIGHT_WS_RESULT_MIN_WIDTH` / `INSIGHT_WS_FACT_WIDTH` 在转置后零消费者，
连同契约登记一并删除（保留会误导后来者以为还有「表为行」的表）。

**验证**：`cargo check -p rds-insight --all-targets` 零 error **零 warning** ·
`--lib` 261 passed · `--test ui_contract` 7 passed（与基线一致）·
`cargo build --example insight_preview` 链接通过。

**风险**：仍未经真机确认——尤其 gpui 下 `overflow_x_scroll` + 内容 `min_w` 的实际横向
滚动手感，以及五卡在约 118px 卡宽下 ellipsis 的截断观感。

### 2026-11-01 — 视图层重复卡片助手收敛 + 过期迁移注释清除

**背景**：盘点「已实现 / 未实现」时暴露的两项一致性欠账。均**非功能改动**，渲染字节不变，属 housekeeping。

| 项 | 处置 |
|---|---|
| `view/drill.rs` 与 `view/overview.rs` 各自定义了一份**逐字重复**的 `summary_card` 容器（`rounded_md` + `bg(sidebar)` + `w_full`；drill 6 个 + overview 4 个调用点） | 收敛为 `view/mod.rs` 一处私有 `fn summary_card`，两个子模块改用 `use super::…`（与 §可见性约定一致：父模块私有项对子模块可见）。**未**与 `workspace/helpers.rs` 那版合并——后者是三参数 key/value/sub、`rounded_sm` + `flex_1` 的另一个元语，合并会改变右栏渲染 |
| `model/types.rs` 头部仍挂 `TODO(migration): 自 v1 result_service.rs 抽取` 与「占位于此」 | 该迁移早已落地（Phase 0.2 边界归位），类型被全 crate 消费。换成如实描述双重契约（宿主载荷 + store 持久化 / `specta` IPC）的头注——把「已完成」说成「待迁移」比没有注释更误人 |

**收益**：右栏卡片版式此前两处独立维护，改一处会静默错另一位；收敛后此风险由类型消灭。
**风险**：仍是静态核对，未跑真机；但因渲染输出字节不变，视觉回归风险为零。

**验证**：`cargo check -p rds-insight --all-targets` 零 error 零 warning ·
`cargo test -p rds-insight --lib` 261 passed · `--test ui_contract` 7 passed（与改动前基线一致）。

### 2026-11-01 — 视图层布局修复（溢出 / 挤压 / 契约漂移）

**背景**：静态核算暴露洞察视图层的一组**布局失效**——所有 UI 契约都管「尺寸从哪来」，没有一个管「值放不放得下」。可用宽口径：中央工作页 = 窗口宽 − activity 48 − 左 dock 288 − 右 dock 320（1280 窗口 ≈ 624px、1024 窗口 ≈ 368px）。真机未跑，以下均为常量推导 + flex 语义推演，**建议在 1024×768 + 左右 dock 全开 + 30 字符长列名的表上一次复现验证**。

**已完成并验证**（`cargo test -p rds-insight --lib` **261 项** · `ui_contract` **7 项**（原 4 项，新增 3 项）· lib / tests check 零 error 零 warning）

| 项 | 内容 | 落点 |
| --- | --- | --- |
| 对比表横向滚动 | 结果表刚性内容 492px（1280 尚能容，1024 只有 368px）塞进只有**纵向**滚动的容器 → 右侧四列整列不可达。抽 `compare_table_scroll(min_width, header, rows)`：候选表 424px / 结果表 588px 为最小可读宽，低于它才出横向滚动条（够宽时 `w_full` 铺满，视觉无变化） | `workspace/compare.rs` + `ui.rs` 的 `INSIGHT_WS_{CANDIDATE,RESULT}_MIN_WIDTH`（按列宽表达式推导，不写死 588） |
| 概览五卡换行 | 五张卡单排 `flex_1`、无 wrap、无 min_w（对比 EDA 列卡网格两者都有）→ 窄容器压到 21px 数值溢出卡边框。加 `flex_wrap` + 每卡 `min_w(176px)`；`summary_card` 三行文案统一 `text_ellipsis`（此前只有副标题有） | `workspace/overview.rs` + `workspace/helpers.rs` + `ui::INSIGHT_CARD_MIN_WIDTH` |
| 卡片数值字号 | 契约锁 28px（**从未被画出来**），真正渲染的 21px 来自视图里 `* 0.75` 魔数且无人看守。缩放登记为 `INSIGHT_CARD_VALUE_SCALE`，结果值收进 `INSIGHT_CARD_VALUE_REM`，视图只引用结果 | `ui.rs` + `helpers.rs` + 契约 1b |
| 工具栏目标名 | 「表名」chip 错用**数据源列宽**（56px，连一个中文字都放不下）；下拉 label 完全无截断（`Button::label` 是纯文本槽，套不上 `max_w` + ellipsis）→ 文本层左侧省略 + tooltip 给全名；chip 整体限 224px | `workspace/toolbar.rs`（新增 `ellipsize_title`）+ `ui::{INSIGHT_WS_CHIP_MAX_WIDTH, INSIGHT_WS_TITLE_MAX_CHARS}` |
| 集合列表高度 | 右栏 it-list 全量渲染、无高度上限（`insight.work_set_limit` 默认 30 ≈ 840–1200px），把下钻区整块推出首屏。加 `max_h(288px)` + 自身纵向滚动 | `view/set.rs` + `ui::INSIGHT_SET_LIST_MAX_HEIGHT` |
| tab 宽硬编码 | `px(INSIGHT_WS_TAB_MAX_WIDTH * 16.0)` 是全仓唯一脱离主题字号处（`has_literal_px` 打不到、也不在契约 cases 里）→ 改由 render 入口 `window.rem_size()` 换算 | `workspace/mod.rs`（`render_tab_strip` 增 `tab_max_width: Pixels` 形参） |
| 类型图例一致性 | 色条跳过 `count == 0` 段而图例照常渲染 0 项（「有条无形」）→ 两者同跳过；图例加 `flex_wrap` + ellipsis | `workspace/overview.rs` |
| 死常量清理 | `INSIGHT_TAB_HEIGHT` 自 2026-10-30 移除 Tab 条后全仓零消费者（含注释里写的「17.5rem 面板宽」也早已不等于右 dock 320px）→ 连常量一起删，避免被当成现行口径接走 | `ui.rs` + `insight-prototype-design.md` §7 |
| 契约补全 + 守卫 | 补 9 个漏登记常量（含全模块唯一的响应式换行阈值 `INSIGHT_WS_COL_CARD_MIN`）；新增**反查守卫**：`ui.rs` 每个 `pub const …: f32` 必须在本契约现身，漏登记不再是静默失效 | `tests/ui_contract.rs`（1b / 1c / 1d 三项） |

**风险 / 未做**：
- 以上**未经真机验证**，尤其 `flex_wrap` + `flex_1` + `min_w` 在 gpui 0.8.1 的换行行为（按 flexbox 假想主尺寸 ≥ min-width 推导）与嵌套滚动的滚动链传递。
- `overflow_x_scrollbar()` 返回 `Scrollable<Div>`，`compare_table_scroll` 因此返回 `impl IntoElement`（不是 `Div`）。
- 集合列表现在是**内层纵向滚动**（外层 body 也滚）；滚动链手感待真机确认，若不适可改为折叠 / 分页。
- `quality_scorer` 的那套加权评分仍仅在 Schema 健康分上生效（见 2026-11-01 模块分析备忘），本次未动。

### 2026-10-30 — 右栏洞察面板对齐 EDA 原型（拍板 ×2 + 布局重写）

**背景**：用户指出「洞察右侧面板布局等也应该是同 EDA 原型的右侧面板，而不是现在的」——推翻此前「设置最右 + Tab 条」临时形态（该形态本身已是推翻「标题右对齐」后的产物）。连问两个关键决策均获拍板：① **完全对齐原型**——移除 6-Tab 条，右栏只保留「洞察表集合 `it-list` + 选中目标下钻 `drillzone`」；② **工具栏按原型**——规则管理 / 重算画像 / 全量统计 [spacer] ＋新建洞察最右（推翻「设置最右」惯例）；③ **下钻区按目标自适应**——表→表画像卡 / 列→列摘要卡 / schema→结构摘要卡 / 多列→聚合占位（非表目标不另走中间页）。

**已完成并验证**（`rds-insight --lib` **244 项** · `column_profile_e2e` **14 项** · `ui_contract` **4 项** · 1 ignored · **零 warning**；`rds-workbench` lib check 通过）

| 项 | 内容 | 落点 |
| --- | --- | --- |
| 下钻区 | `render_drillzone(entity, theme, inline_icon, ring_px, empty_icon)` 按目标类型分派：Table / SourceTable→表画像卡（前 8 列 + 「…共 N 列」）+ `drill_table_summary`（命中环按原型 grade-ring：≥80% success / ≥50% warning / 否则 danger）；Column / SourceColumn→列摘要卡；Schema→结构摘要卡（健康分环 + 表数 / 列数 / 问题数）；MultiColumn→聚合占位 `insight-agg-placeholder`（多列聚合统计**后续实现**，原型同款占位）；无目标→空态、加载→skeleton、错误→error_block | **新增 `view/drill.rs`**（~560 行）+ `insight_view.rs` |
| 集合区 | it-head（已洞察表 + 计数 + 多选 Switch `insight-set-multi`）/ it-list 行卡片（r1 多选框 `insight-set-sel-{key}` + 等宽表名 + 行数；r2 来源 Tag + 检查器命中 + 对比 / 关系 / 归档 `insight-set-{compare,relation,archive}-{key}`）/ it-actions 质量对比（勾选 ≥2 才显示 `insight-set-quality-compare`）/ it-note 文案 / 关系排查结果区保留 | `view/set.rs`（重写）+ `insight_view.rs`（`set_multi` / `selected_tables` / `toggle_multi_mode` / `toggle_table_selection` / `request_quality_compare`——对每张勾选 key 各发一次 `CompareRequested`，不新开批量事件） |
| 工具栏 | ⚙ 规则管理 → ⟳ 重算 → ⧉ 全量统计（仅 SourceTable / SourceColumn 可点）→ content spacer → ＋新建洞察**最右**；删目标头 / data_kind | `view/header.rs`（重写） |
| 旧 Tab 渲染 | `view/mod.rs` 删 `render_tab_bar` / `render_body`（Tab / TabBar / InsightPanelState import 清理）；`overview/table/multi/schema/history` 各 `render_*` 标 `#[allow(dead_code)]` 保留待中间页 / 资产库复用；`view/column.rs::render_column_profile` 被 `workspace/sample.rs` 复用不算 dead；`set_tab_from_index` / `empty_hint` / `tab_hint` 标 allow（tests.rs 断言依赖）；`insight_set_open` / `toggle_insight_set` 已删（集合不再折叠） | `view/mod.rs` / `insight_view.rs` |
| 测试适配 | `multi_tab_shows_sample_guide_without_request...` 改断言聚合占位存在 + 样本就位后引导消失（不再有专门「先取样」引导）；`history_compare_selects_a_version...` 改断言载荷带 diff + compare_target 跟载荷走 + 不抢整页状态（对比面板渲染留待中间页复用） | `insight_view/tests.rs` |
| 契约守卫 | `view_sources()` 补 `"view/drill.rs"` include_str 分支（未登记即 panic）；契约 1 删 `INSIGHT_TAB_HEIGHT 28.0` 案例（Tab 条没了）；`INSIGHT_OVERVIEW_RING_SIZE 68.0` 保留（drill 环用） | `tests/ui_contract.rs` |
| 权威文档同步 | `insight-prototype-design.md` §2 布局 ASCII + 窄栏核算、§2.1 动作表 + 二次拍板注记、§4 关键帧重写、§3 各 Tab 标注「保留为能力规格」 | `docs/architecture/insight/insight-prototype-design.md` |

**配套拍板记录**（另批，先于本批）：source_picker 复用内核**留 workbench 不抽 crate**（差异只在物化策略：洞察→SampleSource、联邦→ATTACH / 本地加速、二次分析→联邦+结果集直连；抽 crate 触发信号：第二个非 workbench 消费者 / editor 就地内嵌 / 依赖面倒挂 / 稳定+规模）；导航右键洞察菜单去重（`NavActionId::Stats/InsightSchema` 两变体 13→11，「查看洞察」升级为统一入口：表/视图→data_target→取样画像、schema→insight_schema→结构洞察、其余→纯面板；`NavOp` 能力位与 schema_analyzer 引擎能力保留，只收敛菜单）。

### 2026-10-25 — 收口批次：检查器四态 + 科研统计 + 四缺口 + 去评级化（A 类必修 + 拍板 B 类）

**背景**：按 `insight-cleanup-2026-10.md` 清单一次性收口。定位再次校准为**会话级 EDA 探索**（YData-Profiling 式）：对当前这份数据出画像事实与检查器命中；审计、评级、长期快照归档归 M6 资产库；统计边界限定 DuckDB 原生可提供量。

**已完成并验证**（target 清空后分 target 重跑：`rds-insight --lib` **244 项** · `column_profile_e2e` **14 项** · `rds-insight --test ui_contract` **4 项** · `rds-settings --lib` **32 项** · `rds-engine --lib duckdb::manager::tests` **11 项**（manager 子集）· `rds-workbench --test ui_contract` **9 项** · `cargo fmt -p rds-insight --check` exit 0 · lib check 零 error 零 warning）

| 项 | 内容 | 落点 |
| --- | --- | --- |
| 检查器四态（T28–T31） | `ColumnChecker { column, name, state, detail }`，`ColumnCheckState` = Hit / Miss / NotApplicable / Excluded；`compute_column_checks` 按列类型适用；`TableQualityView` 只留 checker / applicable / hits；右栏检查器环 + 四态列表 | `quality_scorer.rs` / `model.rs` / `jobs.rs` / `view/overview.rs` |
| DuckDB-only 科研统计（T24） | 偏度 / 峰度（样本）、Spearman 秩相关、Cramér's V；多列规则扩至 6 条，内置规则当前 **18 条**（列 9 · 多列 6 · 表 3） | `insight_engine.rs` / `insight-rules/multi/` |
| 中间 EDA 工作页（D63–D66，T15） | `InsightWorkspacePanel`：工具栏[画像 / 对比切换、刷新] + 概览五卡 + 值得关注跳列 + 列分布 + 缺失矩阵 + 关联 + 样本 + 多表对比三态；候选仅会话内已洞察表（导航树不加勾选框）；双栏单源 | `workspace.rs` / `model.rs` / `view/set.rs` / `workbench` 装配 |
| 集合模型 + 关系排查 + 归档（T18–T20） | 会话内已洞察表登记 / `target_key` 去重；跨表值重叠关系排查；快照归档路径接 M6 方向 | `model.rs` / `service/` / `view/set.rs` |
| 四缺口（T33–T37） | ① 报告导出（Markdown，5 列事实口径）；② 列卡四区 + 只看规则过滤；③ 探索价值徽标（缺失权重 + 高基数 + 检查器命中，事实性提示，非质量总分）；④ 跳列建议行改标准 `Button`（键盘可达） | `workspace.rs` / `view/column.rs` / `view/overview.rs` / `insight_view.rs` |
| 资源治理设置（T38–T41） | settings 新增 insight 节四项（取样行数 / 大表全量两段确认 / 内存上限 / 工作集提示阈值）；engine 内存上限动态设置 + 统计 API；全量两段式确认 + 内存显示 | `crates/settings` / `crates/engine/duckdb` / `workbench` 确认弹窗 |
| 基础修复（A1–A3 / B1-a / B4-a / B7-a） | A1 切目标清 `loading_note`（K22 收口）；A2 裸 px 改 rem 并登记 `ui.rs`；A3 视图 import 拆行；B1-a 多列空态引导；B4-a 列选择弹层内搜索框；B7-a 跳列建议行键盘可达 | 各视图文件 + `ui.rs` |
| **去评级化（A6，方案 A）** | 列卡 / 表画像 / 摘要列卡撤除总分环、五档等级（优秀 / 良好 / 一般 / 较差 / 差）与加权合成分；四维只留纯事实占比条；模型层裁 `ScoreView` / `DimensionView` / `TableColumnView.score`；`finish_evaluation()` + `with_checker()` 替代旧 `evaluated(&quality)`；Markdown 报告删评分列；旧领域结构仅留历史快照只读兼容 + Schema 健康分独立域 | `model.rs` / `types.rs` / `jobs.rs` / `view/*` / `quality_scorer.rs`（保留兼容） |
| 跨 crate 回归 + 契约补登 | settings 32 / engine manager 11 / workbench ui_contract 9 全绿；补登 `Shared` 白名单漏登的宿主级字段 `conflict_dialog`（M6 冲突对话框流转）、`reference_stale`（M6 reference 失效槽位），同步 `panels-modules.md` §3 同类注记 | `crates/workbench/tests/ui_contract.rs` / `panels-modules.md` |

**二期预留**（已拍板后置，登记在 §10，本批不实现）：Kendall τ、分组聚合统计、解析级 SQL 门控替代关键字黑名单、200+ 列虚拟列表、表 / 列表达式规则、多列真并发取数对比、历史快照作为对比候选（待 K6 存储落地）。

### 2026-09-18 — §10 #11 `insight_view.rs` 按 Tab 位移（收口）

**背景**：`insight_view.rs` 4225 行（含约 1470 行测试）里挤着状态宿主、Tab 条、五路 Tab 渲染与十余个片段助手，新功能仍在往里加（导出按钮即在此）；§11 的触发条件到了，本批按规格做**纯位移**（不改语义、不改 UI、不动 `ui.rs` 常量、不拆 crate）。

**已完成并验证**（`rds-insight --lib` **227 项不变** · `column_profile_e2e` **14 不变** · `ui_contract` **7 不变** · `cargo check --workspace --all-targets` 零告警）

| 项 | 内容 | 落点 |
| --- | --- | --- |
| 状态宿主 | 只留 `InsightEvent` / `ColumnSection` / `InsightView`（字段、`new`、各状态回填、`set_tab` / `emit_request_for_tab` / `ensure_data_for_tab`、`Render` 转发）——**4225 → 915 行** | `insight_view.rs` |
| 渲染片段 | 按 Tab 分文件：头部三件（`render_header` / `render_project_hint` / `render_target_head`）· Tab 条与内容分派（`render_tab_bar` / `render_body` / `empty_hint`）+ 九个共用助手 · 列画像（评分卡 + 四区）· 表探查 · 多列 · 结构 · 历史 | `view/{header,mod,column,table,multi,schema,history}.rs` |
| 测试 | 整块搬到宿主的子模块（照 `mock_view/tests.rs` 先例，仍是 `crate::insight_view::tests`）：只动了 `truncate` 的引入路径（`crate::view::column::truncate`），**其余一行未改** | `insight_view/tests.rs`（1481 行） |
| 可见性口径（写进 `view/mod.rs` 的台账） | 片段入口 `pub(crate)`（宿主 `impl Render` 转发要调）· 只在本目录内用的 `pub(in crate::view)` · Tab 内部助手模块私有（子模块 `use super::…`）· 字段 `pub(crate)`（片段与宿主不同模块，读字段必须如此） | `view/mod.rs` |
| 引用面零改动 | `lib.rs` 的 re-export、`jobs.rs` / `test_support.rs` / `workbench` 的 `insight_view::` 引用一字未动；新增的模块声明是 crate 私有的 `mod view;`（**不进公共 API**） | `lib.rs` |

### 2026-09-18 — 编辑器结果集入口「洞察此列」（§10 #6）

**背景**：施工单 #6（用户明确要这个批次做）。编辑器侧本来就有**钩子注入**的先例（`FilterValueHook` / `SortDownHook`：网格只说“用户点了谁”，面板接活），因此新入口照同一套做，**不物化结果集**（D58 决策在案：洞察侧重跑取样）。

**已完成并验证**（`cargo test -p rds-editor --lib` **343 项**（本批 +2）· `rds-insight --lib` **227** · `column_profile_e2e` **14** · `rds-workbench --lib` **94** + `insight_entry` **2** + `ui_contract` **7** + 新增 `insight_editor_entry` **2**（含**真机**）全绿；`cargo check --workspace --all-targets` 零告警）

| 项 | 内容 | 落点 |
| --- | --- | --- |
| 端口（编辑器 ← 宿主） | `InsightColumnRequest { column, sql, connection, label }` + `InsightColumnPort`；`attach_insight_column` / `insight_column_port`（与 `attach_runner` / 选路径器同一套“宿主注入”范式）。编辑器**不依赖 insight** | `editor/src/shared.rs` |
| 菜单与判据 | `ContextAction::InsightColumn` + 菜单项「洞察「列」这一列」；**没接端口 / 不能取样就不摆这一项**（与「按值筛选」同口径）。纯函数据此多一个 `insight` 形参 | `editor/src/view/results/grid.rs` |
| 入场条件（条目级） | `ResultEntry::can_insight_column()`：成功 + 有列 + SQL 是**只读查询**（走 `SqlEngine` 的语句分类，口径与引擎一致）。**连接不在这里管**——见下一行 | `editor/src/store.rs` |
| 「跟随活动连接」的口径 | 文档可以未绑定（执行时落到当前活动连接），而“活动连接是谁”只有执行器知道——新增 `QueryRunner::active_connection`（默认 `None`）+ `ExecQueue::runner()` + `EditorShared::active_connection()`；workbench 的实现**复用 `resolve_conn_id`**（绑定优先 → 回退活动连接），保证「执行走 A、洞察取样走 B」不会发生 | `editor/src/{execution,shared}.rs`、`editor/src/view/host.rs`（`effective_connection` / `insight_available`）、`workbench/src/services/editor_exec.rs` |
| 宿主翻译 | 新端口实现：`SampleSource::new(connection, sql, label)` → `Shared::open_insight_source_column`（展开右 Dock + 递目标）。类型留空（编辑器只有字符串化的行）——取样后由洞察侧读出真类型；`InsightTarget::detail()` 对空类型只报来源，不摆空段 | `workbench/src/services/editor_insight.rs`（新）+ `view.rs` 一口气 + `insight/src/model.rs` |
| **不物化 ⇒ #3 的定向回收不入本批** | 决策在案：编辑器入口不建 `tmp_q_*`（洞察侧重跑取样），所以没有“结果集被丢弃时回收临时表”可接。`drop_temp_table(Query)` 的定向口仍然无生产调用者——**清场口已接**（项目切换），它继续盖住将来真出现的结果集临时表 | §10 #3 已改口径 |
| 真机验证 | `insight_editor_entry`：MySQL 真库 + 真执行器，**不绑定连接**跑一句（跟随活动连接）→ 执行器报出活动连接 → 端口 → 面板目标 → 洞察侧重跑取样（`tmp_i_` 样本表，3 行 / 0 空值 / Numeric）→ 收掉探针表 | `workbench/tests/insight_editor_entry.rs`（新） |

**下一步**：§10 #7 分析表型存档（`kind = Analysis`）——需要 ATTACH `analytics.duckdb` + 用 `definition_sql` 重建定义，另批做。

### 2026-09-18 — K19 收口：门面自建 runtime 导致 PG 下条语句卡 30s；桥接驱动的空报告回执

**背景**：上一批发现「PG 报告后第一条语句偶发卡 ~30s」。本批用**对照实验**把它查实了：同一段元数据取数交替跑两条路径——`A` 走门面（`InsightService::schema_report_view`，自建 runtime）、`B` 直调分析器（`runtime.block_on(SchemaAnalyzer::analyze)`，宿主 runtime）。

**已完成并验证**（`cargo test -p rds-insight --lib` **227 项**（本批 +1：空报告是不是「没这个能力」的判据）· `column_profile_e2e` **14 项** · `rds-workbench --lib` **94 项** · `ui_contract` **7 项** · 真机四库 + 源取样（含 Oracle 扩展腿）全绿）

| 项 | 内容 | 落点 |
| --- | --- | --- |
| **K19 根因** | 门面 `block_on` **每次调用新建 Tokio runtime**，而它驱动的是**宿主建的 sqlx 池**：池里连接的 I/O 任务绑在创建时的 runtime 上，临时 runtime 一 drop，那条连接的后台任务被干掉、池还以为它是好的——下一条语句在「僵尸连接」上等到超时才重建（≈ sqlx `acquire_timeout`，语句**最终成功**，所以看着诡异） | 对照数据：`A ping = 30.2s / 30.2s`，`B ping = 104ms / 123ms` |
| **修法** | `block_on` 改用**进程级单例 runtime**（惰性建、永不 drop，两条 worker 线程）：寿命与宿主池一致。修后 `A ping = 16ms / 11ms`，四库真机用例总时长 **32.4s → 2.39s**（PG 腿 31.3s → 1.2s） | `insight/src/service/mod.rs` |
| 桥接驱动的空报告回执 | 驱动**只有查询能力、未实现元数据接口**时（JDBC 那类桥接驱动的典型形态），结构洞察之前会得到一张空报告；现在两个信号都缺（无 `MetadataBrowser` 且库清单也答不出）→ 报「这个驱动还没有提供元数据内省（结构洞察不可用）；数据画像不受影响」。只看「无 `MetadataBrowser`」会误伤只实现了 `Database::list_*` 的自定义驱动，所以判据要两个信号 | `insight/src/schema_analyzer.rs` + 用例 |

> 诊断探针（`insight_schema_k19_probe`）完成使命后已删：结论与对照数据记在本条与架构 K19；行为回归由 `insight_schema_real`（四库）覆盖。

### 2026-09-18 — 结构洞察改走驱动元数据（D62）+ 边界口径修正

**背景**：用户提出两点——① 数据源早就抽象了（`MetadataBrowser`），为什么结构洞察还按库写方言 SQL；② 洞察主要用 DuckDB，结构洞察却是唯一绕开它、直连源库的例外。核查确认：**六个内置驱动都已实现元数据接口**（导航树 / 属性面板在用），洞察侧那 150 行方言 SQL + 3 个方言用例是**重复实现**（上一批真机踩坑时，我只在原地加方言分支，没回头用已有抽象——已改）。

**已完成并验证**（`cargo test -p rds-insight --lib` **226 项**（方言 6 项 → 新 3 项）· `column_profile_e2e` **14 项** · `rds-workbench --lib` **94 项** · `ui_contract` **7 项** · 真机四库 + 负例全绿；`cargo check --workspace --all-targets` 零告警）

| 项 | 内容 | 落点 |
| --- | --- | --- |
| **D62** 元数据只走驱动接口 | 删 `SchemaDialect` / `schema_filter` / `display_name` / `fetch_all_*` 的方言 SQL（连带 `escape_sql_string`）→ `ensure_target_exists`（库 / schema 名写错 → 可读回执，不拿「零张表」冒充结论）+ `fetch_metadata`（表清单 → 逐表列；单表失败只记账并在报告摘要里说明）+ `TableColumnInfo::from_detail`（`ColumnDetail` → 报告行：`is_primary_key`→`PRI`、`is_foreign_key`→`MUL`、序数取列表下标） | `insight/src/schema_analyzer.rs` |
| **SQLite 结构洞察自动可用** | 原来被「没有 information_schema」硬回绝；驱动侧本来就写着 `PRAGMA table_info` → 真机：27 表 / 125 列 / 34 项需关注 | 同上 + `insight_schema_real` |
| 超时口径 | 驱动接口没有逐条超时形参（不走 `SqlService`）→ 整段 **30s 上界**（`METADATA_TIMEOUT`） | 同上 |
| **边界口径**（按用户修正） | 洞察的边界 = **导航树所见**（有真正驱动 + 活连接）+ **草稿箱 / 分析存档两块文件**；只能靠 `ATTACH` / 三方扩展到达的远程库**不在边界内**（扩展是「文件读取器」的实现手段，不是把无驱动库拉进来的通道）。已写进架构 §1.1，并把上一批的 Oracle 用例改标为**机制回归**（不是边界判据） | 架构 §1.1 / §10 / D59 行；手册 §1 |
| 顺手修 | `project_switch_clears_result_temp_tables` 并行跑时偶发失败：清场口是**非阻塞**的（拿不到内存库锁就留给下一次切项目），用例按生产语义改为**重试几拍** | `workbench/src/components/project_host.rs` |

**真机数字**（元数据段耗时）：MySQL 47 表 / 318 列 ≈0.45s · PG 25 / 144 ≈0.4s · SQLite 27 / 125 ≈3ms · DuckDB 10 / 27 ≈50ms——N+1 在真实库上可接受（将来大 schema 可在驱动接口加批量方法）。**新发现**：PG 偶发「报告后第一条语句卡 ~30s」（架构 **K19**，未修，已排除慢查询与服务端锁，给了排查方向：洞察门面每次调用新建 runtime × 宿主 sqlx 池）。

### 2026-09-18 — D59 边界实证：**扩展**提供的源（Oracle）也能洞察

**背景**：D59 的产品口径是「凡 DuckDB 能分析的资源都能洞察」。到本批为止，这条只被**文件类**（CSV / Parquet / Excel，DuckDB 自己的读取器）验过；经 **community 扩展**读进来的源（表函数 / `ATTACH`）没有实证。

**已完成并验证**（`cargo test -p rds-workbench --test insight_source_real -j 2`：新用例 + 原四库用例**同进程全绿**；`cargo check --workspace --all-targets` 零告警）

| 项 | 内容 | 落点 |
| --- | --- | --- |
| 新用例 `extension_provided_source_is_analyzable` | 在**洞察自己的内存库**上装 `oracle_scanner`（community）+ 建**会话级** Secret → 在 Oracle 建探针表 / 插 3 行 → `SampleSource::on_duckdb("SELECT * FROM oracle_query(...)")` → 列画像（3 行 / 0 空值 / Numeric）+ 表探查（3 行 3 列）→ 收掉探针表 | `workbench/tests/insight_source_real.rs` |
| 证明的是边界而不是入口 | 洞察侧只认「一段能在它自己的内存库里跑的只读 SQL」；数据怎么进来的（文件读取器 / `ATTACH` / 扩展表函数）是调用方的事——所以扩展**可换实现不可换语义**（D61）在这里成立 | 同上 |
| 环境要求 | `RDS_TEST_ORACLE_URL`（未设自动跳过）；扩展需要网络（**只装一次**，缓存在 `target/duckdb-ext-scratch`——与 `engine/tests/oracle_probe.rs` 同一处，不碰产品目录） | 同上 |

### 2026-09-18 — 6.1 `SUMMARIZE` 交叉校验 + `RenderHint` 处置（定案：保留并登记）

**背景**：施工单剩下的两项。#6.1 是「让画像里的数字可被外部实现校验」；`RenderHint`（原 §10 #8）是「预留字段零消费」要拍板。

**已完成并验证**（`cargo test -p rds-insight --lib` **229 项** · `column_profile_e2e` **14 项**（本批 +1）· `rds-engine --lib` **428 项** · `rds-workbench --lib` **94 项** · `cargo check --workspace --all-targets` 零告警）

| 项 | 内容 | 落点 |
| --- | --- | --- |
| 6.1 交叉校验 | 新增用例 `stats_agree_with_duckdb_summarize`：同一张表分别过**我们的规则管道**与 DuckDB 内置 `SUMMARIZE`，逐项对表（类型 / 总行数 / 空值率 / 极值 / 均值 / 标准差） | `crates/insight/tests/column_profile_e2e.rs` |
| 实测得到的两条口径（写进用例注释） | ① `SUMMARIZE.count` 是**总行数**而非非空计数；② `approx_unique` 是 HLL **近似**，小表上会偏（本用例精确 18 → 报 20）→ 唯一值改用 DuckDB 的**精确** `COUNT(DISTINCT)` 对表，近似列只做**量级**参照 | 同上 |
| `RenderHint`（原 §10 #8） | **决定：保留 + 登记为「解析后无人消费」**，不删。理由：规则 schema 是 `deny_unknown_fields`，删字段会让**已有带 `[render]` 的用户规则整体加载失败**（静默消失，比多一个不生效字段贵得多）；留着只需在**写规则的人能看到的地方**说清它不生效——手册 §4.2 已加说明（含“不要靠它排序”）。若将来明确不做图表，再删并**同时**加迁移（把 `[render]` 当可忽略段，而不是解析失败） | `insight-user-guide.md` §4.2 + 架构 K18 |

### 2026-09-18 — 收口（二）：结构洞察入口接线 + 源取样取数根因修复（真机四库验证）

**背景**：施工单 §10 #5（导航右键「结构洞察」→ `InsightTarget::Schema`）。做真机验证时先撞上一个**静默失败**：洞察侧取数照 v1 的 JSON 形态读引擎结果（`json["batches"][0]["rows"]`），而 v2 的 `QueryResult` 契约序列化**不含 `batches`**（只输出 `columns` / `rows` / …），native 驱动却只填 `batches`、`rows` 恒空 —— 于是「取数」恒得「有列名、零行」。受影响的不只是结构洞察：**源取样**（导航树 / 存档 / 草稿箱「查看统计」、结构报告下钻）全走同一处，此前会报「取样没有拿到列」。

**已完成并验证**（`cargo test -p rds-engine --lib` **428 项**（本批 +1：无符号声明类型仍算数值族）· `rds-insight --lib` **229 项**（本批 +4：方言 3 + 取数回归 1）· `column_profile_e2e` **13 项** · `rds-workbench --lib` **94 项** · `insight_entry` **2** + `ui_contract` **7** 全绿；`cargo check --workspace --all-targets` 零告警；**真机四库**（MySQL / PostgreSQL / SQLite / DuckDB）两个新用例全绿）

| 项 | 内容 | 落点 |
| --- | --- | --- |
| **取数根因**（本批最大发现） | 契约序列化是**给跨进程看的**（`batches` 不参与），进程内必须直读 `columns` + `to_rows()`。新增单一口径 `service::result_columns_and_rows`（含 `Value → serde_json::Value` 转换），四处调用点全部改走它 | `insight/src/service/mod.rs`（helper + 回归用例）、`schema_analyzer.rs`（表 / 列两条查询）、`service/persistence.rs`（源取样 / 表列画像 / 批量评估三处） |
| **结构洞察入口**（§10 #5） | 导航右键新增「结构洞察」：表 / 视图 → 其所在 schema，schema 节点 → 自己（列 / catalog 不给这一项）；`SchemaRef { conn_id, catalog, schema }` → `NavHost::open_insight_schema` → `Shared::open_insight_schema`（展开右 Dock + `InsightTarget::Schema`） | `database/src/{model,nav_host,nav_view}.rs`、`workbench/src/components/nav_host.rs`、`workbench/src/panels/shared.rs` |
| 方言（前批未提交的一并收） | `SchemaDialect { Mysql, PostgresLike, Unsupported }`：MySQL 用 `table_schema`、PG / DuckDB 用 `table_schema + table_catalog`；`column_key` 仅 MySQL 取（其余给 `''`）；SQLite 明确回绝（可读回执，不是「零张表」） | `insight/src/schema_analyzer.rs` |
| 元数据列名**大小写** | MySQL 的 `information_schema` 结果列名是**全大写**（`TABLE_NAME` / `DATA_TYPE`）：按列名取值的比较改大小写不敏感（否则整张表被过滤成空集） | 同上 |
| 驱动（顺手修的根） | 无符号列在协议层带 `UNSIGNED` 后缀（`BIGINT UNSIGNED`），`declared_numeric_rank` 没剥 → 落进 `try_get::<bool>` 盲探，0/1 值的无符号列被判成布尔（真机：`ordinal_position` → `true`） | `engine/src/driver/native/mysql.rs`（+1 用例） |
| 真机验证（新增两个用例） | `insight_schema_real`（MySQL 47 表 / 318 列 · PG 25 / 144 · DuckDB 10 / 27 · SQLite **明确回绝**）、`insight_source_real`（四库源取样 → 列画像 3 行 / 空值率 / 表探查 3 列；样本表带 `tmp_i_` 前缀）——未设环境变量自动跳过 | `workbench/tests/{insight_schema_real,insight_source_real}.rs` |

**真机口径**（照 `editor_exec_real.rs`）：`RDS_TEST_{MYSQL_URL,PG_URL,SQLITE_PATH,DUCKDB_PATH}`；**sh / bash 下一律加单引号**（`D:\…` 的反斜杠会被吃掉 → 驱动在工作目录建空库 → 假通过）。`insight_source_real` 会在真库建 `rds_probe_source_*`、`insight_schema_real` 建 `rds_probe_schema_*`，跑完 DROP。

> **后续修正（同日，最新一条进度）**：本批的 `SchemaDialect`（以及 SQLite 的「明确回绝」）已由 **D62** 删除——结构洞察改走驱动元数据接口，SQLite 因此可用。本表保留当时的原貌，只作历史记录。

### 2026-09-18 — 收口（一）：删源库内省路径 + 接结果集清场口

**背景**：按 §10 收口清单的建议顺序做「纯减法 + 一项接线」。清单 #1（`crates/engine/insight-rules/` 重复副本）已由 `e3684d67`（洞察规则收敛）删除，不在本批。

**已完成并验证**（`cargo test -p rds-insight --lib` **225 项不变** + 集成 **13 项** · `rds-workbench --lib` **94 项**（本批 +1：结果集临时表清场）· `insight_entry` **2** + `ui_contract` **7** 全绿；`cargo check --workspace --all-targets` 零告警）

| 项 | 内容 | 落点 |
| --- | --- | --- |
| 删源库内省表探查（§10 #2） | `table_profile_service.rs` 与 `InsightService::get_table_profile` **零调用者**（面板走 `insight_engine::get_temp_table_profile`；源库表先取样再探查，D58/D59）→ 整体删除；`TableProfile` 类型保留（临时表内省仍在用） | 删 `crates/insight/src/table_profile_service.rs`；`lib.rs` / `service/mod.rs` 去声明与门面；`insight_engine` 的注释改口径 |
| 接结果集**清场口**（D54 契约的另一半） | 项目切换 / 关闭时清 `TempTableSource::Query`（`tmp_q_*`）：**非阻塞**（`try_drop_in_memory_temp_tables`，照 mock 先例）——拿不到内存库锁就留给下一次切项目 | `workbench/src/components/project_host.rs`（`clear_result_temp_tables` + `refresh_after_open` 调用 + 用例） |
| 澄清（已写回 §10） | **建表侧也零调用者**：`create_duckdb_temp_table` / `ResultService` / `execute_duckdb_analysis` 全链无 UI 调用点 → 「结果集 → DuckDB 分析」整条链路未接；所以**定向回收口**（`drop_temp_table(Query)`）现在无处可接，随「编辑器结果集入口」（§10 #6）一起做 | §10 #3 / #6 |

### 2026-09-18 — Phase 4 收尾：Schema 报告的导出与下钻（D60）

**背景**：Phase 4 一批把门面 / 视图 / 导出函数 / 下钻事件做完了，但两处**宿主动作**悬着——导出按钮「等宿主提供选路径 + 写文件后再画」、下钻「等宿主登记临时表」。本批把这两条断头路补齐（并在 D58 之后把下钻改成源取样，不再建临时表）。

**已完成并验证**（`cargo test -p rds-insight --lib` **225 项**（本批 +3：导出格式标签与扩展名 · 文件名净化 · 面板侧导出事件）· 集成 `column_profile_e2e` **13 项** · `rds-workbench --lib` **73 项**（本批 +1：下钻端到端）· `insight_entry` **2 项** 全绿）

| 项 | 内容 | 落点 |
| --- | --- | --- |
| 导出格式与文件名 | `SchemaExportFormat { Json, Markdown }`（菜单标签 / 扩展名）+ `schema_export_file_stem`：只挡**文件名非法字符**、保留中文（ASCII 化会把中文名变成横线）、空名兜底 `schema` | `schema_view.rs` |
| 导出事件 | `InsightEvent::SchemaExportRequested { format, file_stem, content }`：**内容在面板侧编码**（与界面同源的视图模型，D36）——宿主只选路径写文件，不必懂 JSON 分组键与 Markdown 转义；没有报告时不发事件 | `insight_view.rs`（`request_schema_export`）+ `jobs.rs`（未接时记日志） |
| 导出按钮 | 结构 Tab 健康条右上「导出 ▾」（JSON / Markdown 两项）：原型画的两个 `⤓` 图标并成一个菜单 | `insight_view.rs` |
| 下钻落地 | 宿主按 `{conn_id, database, schema, table}` 拼源取样 SQL（与导航树同口径）交 `SampleSource` → 展开右 Dock 面板；**不建临时表**——D58 之后那一步是多余的 | `workbench/src/components/insight_actions.rs`（新）+ `panels/right.rs`（装配 + 持有订阅） |
| 导出落地 | `rfd` 保存对话框（默认名 `schema-<schema 名>.<扩展名>`）→ 写文件 → **状态栏回执**；回执收进 `Shared::say`（写入 notice + 请求宿主重绘，两件事不再各处写一遍） | 同上 + `panels/shared.rs` |
| 测试 | 导出格式标签 / 扩展名 · 文件名净化（中文保留 / 非法字符挡 / 空名兜底）· 面板侧导出（无报告不发、JSON 带真内容与安全名、Markdown 同事件不同编码）· **下钻端到端**（发事件 → 宿主落地：右 Dock 展开 + 面板目标换成源取样，MySQL 反引号） | `schema_view.rs` / `insight_view.rs` / `insight_actions.rs` 测试模块 |

### 2026-09-18 — 文件类数据源 + 三个入口接线（D59）

**背景**（产品口径）：**凡 DuckDB 能分析的资源都能洞察**——数据库导航树、分析存档、草稿箱、编辑器结果集，**包括 Excel 这类需要扩展的文件**（CSV / Parquet / Excel / JSON）。上一批（D58）交的是「源取样通道」，宿主侧入口还欠着（当时记档在案）；本批把通道补成「文件也能走」，并接上三个入口。

**已完成并验证**（`cargo test -p rds-engine --lib` **377 项**（本批 +2：`create_analysis_temp_table_as` 建成且登记 / 失败不留半成品）· `cargo test -p rds-insight --lib` **222 项**（本批 +1：文件来源的读取器映射与路径转义）· 集成 `column_profile_e2e` **13 项** · `rds-analytics-resource` lib **93 项**（本批 +1：`can_view_stats` 三态）+ 窗口 **11 项** · `rds-scratchpad` **36 项** · `rds-workbench` lib **72 项**（本批 +1：取样 SQL 的引号与空段）+ `insight_entry` **2 项** + `ui_contract` **7 项** 全绿）

| 项 | 内容 | 落点 |
| --- | --- | --- |
| **D59** 文件类数据源 | `SampleSource.conn_id` 改 `Option`：`None` = 跑在 **DuckDB 内存库**（文件与已 `ATTACH` 的表）；新增 `on_duckdb` / `duckdb_file`（扩展名 → 读取函数，**映射与 `load_file_source` 共用一处**；路径做单引号转义；认不出的格式直接报「这个格式还不能分析」而不是猜一个读取器） | `insight/src/model.rs` + `engine/src/duckdb/file_reader.rs`（原记 `engine/src/dbi/engine/duckdb_engine.rs`；`dbi` 层 2026-09-19 已删，那个函数摘到了 `file_reader.rs`） |
| 取样分两条 | 源库连接 → 引擎 JSON 打型建表（原路，抽为 `sample_from_connection`）；DuckDB 侧 → `create_analysis_temp_table_as`（`CREATE TABLE … AS`，**数据不过 Rust**，类型由 DuckDB 定，失败收半成品） | `insight/src/service/persistence.rs` + `engine/src/duckdb/analysis.rs` |
| 入口①导航树 | 表右键「查看洞察」（2026-10-30 菜单去重后为唯一洞察入口）→ 按驱动加引号的限定名 → `open_insight_source_table`；引号与拼装收进 `Shared::insight_sample_sql`（**口径只一处**） | `workbench/src/components/nav_host.rs` + `panels/shared.rs` |
| 入口②分析存档 | 行右键「查看洞察」：受管文件走本体文件（`duckdb_file`）；远端引用按 `source_connection_id` + `schema.table` 重新取样；分析表型（本体在 `analytics.duckdb`，要 ATTACH + 重建定义）随后续批次。菜单项是否可用由 `can_view_stats` 定（按 kind + 可读扩展名） | `analytics_resource/src/resource_view.rs` + `workbench/src/components/resource_host.rs` |
| 入口③草稿箱 | 文件右键「查看洞察」：判定与落地都问宿主（`ScratchpadHost::can_view_stats` / `view_stats`）——草稿箱不依赖 `engine`，读取器口径不该在那边抄一份（默认实现 `false`，不接洞察的宿主不会摆出点了没反应的入口） | `scratchpad/src/{host,scratchpad_view}.rs` + `workbench/src/components/scratchpad_host.rs` |
| 暂不做 | 编辑器结果集列头「洞察此列」——用户明确说不急（真做时照 `FilterValueHook` 那样注入，**不需要执行期物化**：洞察侧会重跑取样） | — |

### 2026-09-17 — 入口统一：源取样通道（D58）

**背景**：产品口径确定——**凡是能喂给 DuckDB 的数据都能洞察**（数据库导航树 / 分析存档 / 草稿箱 / 编辑器 SELECT 结果集）。它们形态各异，但分析能力只有一套（列画像 / 表探查 / 多列 / 下钻都要临时表），所以先把入口统一成一条通道。

**已完成并验证**（`cargo test -p rds-insight --lib` **221 项**（本批 +3：源目标同形、样本表解析、请求映射）· 集成 **13 项**全绿；本批文件 clippy 零新增告警）

| 项 | 内容 | 落点 |
| --- | --- | --- |
| 统一契约 | `SampleSource { conn_id, sql, label }`：入口只给「哪条连接 + 一段只读查询 + 来源标签」 | `model.rs` |
| 统一口径 | `sample_source_to_analysis_table`：外层再包一层 `SELECT * FROM (…) AS rds_sample LIMIT 500` → 落 `tmp_i_` 分析临时表（建表即登记，TTL / 上限 / 回收全现成）。**行数上限只在洞察侧**，不让每个入口各写一次 | `service/persistence.rs`（`SOURCE_SAMPLE_LIMIT`） |
| 目标形态 | `InsightTarget::{SourceColumn, SourceTable}`：Tab / 标题 / 下钻与临时表目标**完全同形**，副标题写「来源 xxx」，差别只在「多一步取样」 | `model.rs` |
| 取数与回填 | `ProfileRequest::{SourceColumn, SourceTable}` → 取样 → 画像 → 接缝把**样本表名回填**面板（`PanelData.source_sample`），保存快照 / 多列 / 下钻接着用**同一份样本**（不重新抽样） | `jobs.rs` + `insight_view.rs`（`set_source_sample` / `sample_table()`） |
| 快照来源 | 保存快照带上来源标签（`SnapshotSaveRequested.source_label`）→ `entity_source` 写「`analytics.orders · amount`」而不是一个过期就没人认识的 `tmp_i_…` | `insight_view.rs` + `jobs.rs` + `service/mod.rs` |
| 测试 | 源目标与临时表目标同形（Tab / 标题 / 副标题 / 空临时表名）；`PanelData::sample_table` 三态（普通目标 / 源目标未取样 / 已取样）；源目标能解析成取样请求 | `model.rs` / `jobs.rs` 测试模块 |

**宿主侧仍欠（一次一行）**：`Shared::open_insight_source_table / open_insight_source_column`（把上表的目标推给面板）还没写，导航树 / 存档 / 草稿箱 / 结果网格的右键菜单也还没接——所以本批交付的是**通道**，四个入口接上即可用（结果集用 `SampleSource::new(conn_id, 原SQL, "结果集 · xxx")`，洞察侧会自己包 LIMIT）。

### 2026-09-17 — 快照收尾三件：Q5 双写回滚 · Q4 保留期定案 · K14 剪链标注

**已完成并验证**（`cargo test -p rds-insight --lib` **218 项**（本批 +2：双写回滚 1 + 剪链标注 1）· 集成 **13 项**全绿；本批文件 clippy 零新增告警）

| 项 | 内容 | 落点 |
| --- | --- | --- |
| **Q5 → D55** 双写失败回滚 | 正文写了、元数据没写时，**把刚写的正文删掉**（要么都成、要么都不留），错误文案写清「已回滚」，回滚自身失败时同时报两件事与出路 | `store/mod.rs`（`rollback_snapshot_body`）+ `service/persistence.rs`（另一处双写点） |
| **Q4 → D56** 保留期定案 | 固定 **30 天**（单一常量，不做配置项）——v1 同值；快照是几 KB 的 JSON，30 天够用；每多一个配置项就多一处能写错的数 | `model.rs` 的 `SNAPSHOT_RETENTION_DAYS`（已有）+ 文档 |
| **K14 → D57** 剪链头部标注 | 清理剪掉链的起段后，最旧一版**不再默默无标记**：界面标「更早的版本已清理」（**数据不改**——置空 `parent` 会丢掉「前面还有历史」这个事实）。判据三合一：最旧一版 + 父版不在列表 + **列表未被分页截断** | `model.rs`（`chain_truncated`）+ `insight_view.rs`（标记三档：当前 / 首版 / 更早的版本已清理） |
| 测试 | 回滚的契约：先把「只有正文」的孤儿写进库 → 调补偿 → 断言原错误未被掩盖、正文与存储用量都回到原样；剪链标注的三态：被剪（标）/ 完整链（不标）/ 满页（不当假阳性） | `store/mod.rs` / `model.rs` 测试模块 |

**诚实记档**：Q5 的端到端失败路径（真的让 `save_meta` 失败）没有做故障注入测试——它需要在测试里造一个「元数据表不可写」的项目库，脆且贵；本批测的是补偿函数本身的契约（把孤儿收回去、不掩盖原错误），接入点是三行 `if let Err(..)`。

### 2026-09-17 — K16 结果集侧收口：查询结果临时表的命名与回收口（D54）

**已完成并验证**（`cargo test -p rds-engine --lib` **373 项**（本批新增 4：命名 1 + 拒跨来源 1 + 定向删除 1 + 建表前缀/登记 1）· `cargo test -p rds-insight --lib` **216 项** + 集成 **13 项** · `cargo test -p rds-workbench --test insight_entry` **2 项**（环境干净后补跑的）全绿；本批文件 clippy 零新增告警）

| 项 | 内容 | 落点 |
| --- | --- | --- |
| 命名收口 | `generate_unique_name(source, description)`：`tmp_{缩写}_{描述}_{时间戳}_{8 位随机}`。描述清洗与名字生成从 `analysis.rs` **搬到 `temp_table.rs`**（两处共用一份实现，不再各拼一套）；`sanitize_description` 空描述兜底从 `t` 对齐为 `tmp`（无行为影响） | `duckdb/temp_table.rs` + `duckdb/mod.rs`（导出） |
| 结果集建表改前缀 | `create_temp_table_internal` 从 `rs_<uuid>` 改为 `tmp_q_result_<时间戳>_<随机>`，仍建完即登记——**前缀终于与回收机制对齐** | `services/duckdb_service.rs` |
| 定向删除口 | 新增 `drop_temp_table(conn, source, name)`：前缀守卫（拒跨来源）+ `DROP TABLE IF EXISTS` + 同步摘登记。与 `drop_by_source`（按来源清场）分工：前者丢**一张**，后者清**一批** | `duckdb/temp_table.rs` |
| 洞察侧复用 | `analysis.rs` 的 `generate_table_name` / `quote_ident` 改为转发共享实现；`drop_analysis_temp_table` 保留自己的前缀报错文案后转调 `drop_temp_table` | `duckdb/analysis.rs` |

**K16 至此收口（三块全做完）**，但有一条**诚实的边界**要记下：全仓仍然**没有任何调用者**去建结果集临时表（`create_duckdb_temp_table` / `open_insight_column` 都是零调用）——“结果集 → 临时表 → 洞察”这条路还没接。所以今天既没有活泄漏、也没有可回收对象；接线时按 D54 的契约在丢弃点调 `drop_temp_table` 即可（宿主侧欠账见下一条）。

### 2026-09-17 — Q1 ③ 落地：项目规则信任门（D53）

**已完成并验证**（`cargo test -p rds-insight --lib` **216 项**（本批 +11：存储 5 + 门控 2 + 服务 1 + 视图 3）· 集成 **13 项** · `cargo test -p rds-engine --lib` **360 项**（迁移目录多一个文件，无断言受影响）全绿；本批文件 clippy 零新增告警）

| 项 | 内容 | 落点 |
| --- | --- | --- |
| 决定记在哪 | 新表 `insight_rule_trust`（**全局库**，键 = 规范化项目路径，`state ∈ trusted/declined`）——存项目库等于让项目给自己发信任（自我授权） | `crates/engine/migrations/global/025_insight_rule_trust.sql` + `crates/insight/src/service/rule_trust.rs`（新） |
| 门控 | `build_registry` 的项目层：信任不是 `Trusted` 就**不装配**，改为扫盘把「带了什么」（id 列表 + 解析失败条数）记进 `registry.pending_project`（扫描不执行任何 SQL） | `crates/insight/src/lib.rs` + `rule_registry.rs`（`PendingProjectRules`） |
| fail closed | 无记录 / 查库失败 / 库里值不认识 → 未决定（不装配）。读法：进程级缓存 → 未命中**自开一条只读连接**查全局库（**不用 `acquire_sync`**：它在 tokio 运行时内直接报错，而装配路径确实会从 `profile_column_from_table` 这类 async 进来——真失败就会静默少装一层规则） | `lib.rs`（`project_rule_trust` / `apply_project_rule_trust`） |
| 首次弹确认 | 首次在规则管理里拿到「有未信任项目规则」的数据 → **叠一个确认框**（对话框层是栈式的；窗口句柄在 `begin_load` 时存下，回填时 `update_window` 打开）；两个按钮 → `RulesEvent::TrustDecided`。之后再遇到只留横幅 | `rule_view.rs` |
| 常驻横幅 | 列表顶部：多少条 / 叫什么（前 6 条 + 「等 N 条」）/ 目录 / 其中几条解析失败；按钮「信任并加载」/「不加载」（已拒绝时改说「你此前选择了不加载」+「改为信任并加载」） | 同上 |
| 接缝 | `RulesEvent::TrustDecided` → 写全局库 → 推缓存 + 失效注册表 → 重扫索引 → 回填列表；写库失败只挂行内提示（信任状态不变） | `jobs.rs` + `service/mod.rs`（`decide_project_rules_trust`） |
| 测试 | 存储 5（往返 / 按项目隔离 / 路径归一 / 脏值 / 表未建）+ 门控 2（未信任与已拒绝都不装配且 pending 可见 → 信任后进来且 pending 消失；没有规则文件就不打扰）+ 服务 1（无项目报错）+ 视图 3（确认框只弹一次、两个按钮发事件且**不就地改状态**、横幅不被搜索过滤、摘要截断） | 各文件测试模块 |
| 顺带修的测试 | 监听热加载 / 宿主接缝两个用例原以「项目规则自动装配」为前提 → 现在显式信任那个临时项目（并把「为什么要先信任」写在注释里） | `service/watcher.rs` / `jobs.rs` |

**对用户的影响（破坏性）**：项目规则**第一次不再自动生效**——打开「洞察规则」会被问一次；回答记在全局库，之后不再问（横幅可随时改主意）。从没打开过规则管理的项目，其规则不参与分析（fail closed，文档已写）。

**上游踩到的坑（供后来者）**：`GlobalSqlitePool::acquire_sync` 在「已处于 tokio 运行时」的调用点会**直接返回错误**（它自己的契约）——同步读全局库的那段最初用它，单测里全是 `#[tokio::test]` 所以当场就红了。改成自开只读连接后与运行环境无关。

### 2026-09-17 — Q1 ① 落地：规则 SQL 静态门（D52）

**已完成并验证**（`cargo test -p rds-insight --lib` **205 项**（本批 +3）+ 集成 **13 项**全绿；16 条内置规则全过（`test_builtin_count_matches_constant` 的「内置规则必须全部可解析」就是回归网）；本批文件 clippy 零新增告警）

| 项 | 内容 | 落点 |
| --- | --- | --- |
| 四步判定 | ① 只能一条语句（仅末尾分号放行）；② 首个关键字必须是 `SELECT` / `WITH`；③ 关键字黑名单（`ATTACH`/`COPY`/`EXPORT`/`IMPORT`/`INSTALL`/`LOAD`/`UNLOAD`/`PRAGMA`/`CALL`/`SET`/`CREATE`/`INSERT`/`UPDATE`/`DELETE`/`DROP`/`ALTER`/`TRUNCATE`/`REPLACE`/`MERGE`/`GRANT`/`REVOKE`/`VACUUM`/`CHECKPOINT`/`SECRET`/`BEGIN`/`COMMIT`/`ROLLBACK`）；④ 表函数黑名单（`read_*` / `parquet_*` / `*_attach` / `*_scan` / `*_query` / `glob` / `sniff_csv` / `query` / `query_table`）——后两类按前缀 / 后缀匹配（这类函数由扩展提供，名字是开放集合，写全必漏） | `rule_registry.rs`（`validate_rule_sql` / `is_forbidden_function`） |
| 防误报 | 校验前先剥**字符串字面量 / 注释 / 双引号标识符**（`strip_literals_and_comments`）：`WHERE name = 'copy'` 与 `"copy"` 都不算违规——字面量是数据、双引号是标识符。这也给了误报出口：**把名字用双引号包起来就能过**（报错文案直说） | 同上 |
| 挂点 | 接在 `validate_rule` 第一条 → 注册表 / 索引器 / 测试共用 `parse_rule_toml` 一个入口，**用户在规则管理里看到的报错原文就是它给的** | 同上 |
| 定位 | 防呆，**不是安全边界**（DuckDB 没有官方解析沙箱，黑名单天然有漏）。报错文案点出规则 id + 撞上的词 + 改法 | 架构 D52 / K1、手册 §4.7 |
| 测试 | 通过组 7 例（含字面量 / 注释 / 双引号 / 末尾分号四个**不该误报**的）、拒绝组 7 例（多语句 / DML / DDL 开头 / `PRAGMA` / `read_csv_auto` / `sqlite_attach` / 未加引号的 `copy`）+ 空 SQL + **挂点回归**（把 `sample_toml` 的模板换成 `read_parquet(...)`，断言解析期报错） | `rule_registry.rs` 测试模块 |

**对用户规则的破坏性变更（有意）**：写了多语句 / DDL / DML / 文件表函数的规则**现在会在解析期变无效**（规则管理里一行红字）。这是 Q1 ① 的全部目的——早失败优于「打开一个项目就执行了它带的 SQL」。下一档（真正的边界）是 **Q1 ③ 项目规则信任门**，需要先拍板产品语义。

### 2026-09-17 — K16 ③+④：内存闸与可观测（D51）

**已完成并验证**（`cargo test -p rds-engine --lib` **357 项**全绿（本批新增 4：`manager` 3 + `temp_table` 1；总数里另有你在改的 `sql_service` / `history_store` 新增的用例）· `cargo test -p rds-insight --lib` **202 项** + 集成 **13 项**全绿；本批文件 clippy 零新增告警——`manager.rs` 那条 `collapsible_if` 是既有代码；workbench 侧因 `crates/editor` 在制品编译不过，**未跑** `insight_entry`）

| 项 | 内容 | 落点 |
| --- | --- | --- |
| 内存闸（③） | `configure_connection` 上 `SET memory_limit`（默认 **2GB**）——内存库是进程级单例，DuckDB 默认吃物理内存的 80%，桌面应用把机器吃光不是可接受的失败方式 | `duckdb/manager.rs` |
| 溢写口（③） | `SET temp_directory` 钉 `<RDS_HOME>/tmp`（`paths::temp_dir()`；先 `create_dir_all`，**建不出来就跳过溢写设置、不挡启动**）+ `SET max_temp_directory_size`（默认 **10GB**）；到顶是「溢写到 `tmp/`、慢一点」而不是报错 | 同上 |
| 覆盖与防呆 | `RDS_DUCKDB_MEMORY_LIMIT` / `RDS_DUCKDB_MAX_TEMP_SIZE` 可覆盖；值拼进 SQL 前过 `parse_size_setting` 白名单（数字 + 可选 B/KB/MB/GB/TB）——`SET` 不接受绑定参数，窄白名单同时挡住手滑与注入；非法值回退默认并告警，**配错环境变量不该让程序起不来** | 同上（`size_setting` / `parse_size_setting`） |
| 可观测（④） | `TempTableStats`（按来源分档计数；mock 的两套前缀不重复计）+ `TempTableManager::stats()` + `DuckDBManager::temp_table_stats()`；洞察建表时 ≥ 上限 80% 打 warn（`warn_if_near_capacity`）——登记表只增不减**没有任何外部表现**，这条日志是唯一的提前信号 | `duckdb/temp_table.rs` + `manager.rs` + `analysis.rs` |
| 测试 | `parse_size_setting` 白名单（合法 4 / 非法 6，含 SQL 尾巴）、`size_setting` 覆盖与回退、`configure_connection` **真读回** `current_setting('memory_limit')` / `temp_directory` / `max_temp_directory_size`、`stats` 分档计数 | 各文件测试模块 |

**本批把上一条里的 ③④ 做完了**（上一条按当时状态记录，不改）。**K16 至此只剩结果集侧（`tmp_q_`）未接**——回收策略得与编辑器生命周期一起定。

**踩到的一个真坑**：`duckdb-rs` 的 `execute_batch` **不把换行当语句分隔符**（必须分号）。第一版用 `\n` 拼接，结果**所有**建连接的路径都报 `Parser Error: syntax error at or near "SET"`（12 个测试同时红）。已改为 `settings.join(";\n")` 并补尾分号。

### 2026-09-17 — Q1 核查（规则 SQL 安全边界）：先前的「禁用外部访问」建议作废

**核查结论**（只读代码，无改动）：对 DuckDB 设 `enable_external_access = false` / 「只读连接 / 禁用扩展」这类限制**在现有连接模型下不可行**——`dbi/engine/duckdb_engine.rs` 的 `register_external_database`（`ATTACH`）与 `load_file_source`（`read_csv_auto` / `read_parquet` / `read_excel_auto`）、`duckdb/extensions.rs` 的 `INSTALL` / `LOAD` 都跑在**同一个进程级内存单例**上（就是洞察与结果集临时表所在的连接），且该开关只能在建连接时设、设了回不去 → 会把产品自身的「连接 DuckDB 数据源 / 打开 CSV·Parquet·Excel / 装扩展」一起挡掉。

> 注（2026-09-19）：上述两个文件已不存在（前者的 `dbi` 层整体删除，后者的 `ExtensionManager` 零调用删除；`INSTALL` / `LOAD` 现由 `duckdb/accel.rs` 承担）。**结论不受影响**——它依据的是「同一个进程级内存单例」这一连接模型事实，而模型未变。

**Q1 推荐改为**（已写进架构 §11 K1 / §12 Q1 与手册 §4.7，待拍板）：① **解析期静态门**（只放行单条 `SELECT` / `WITH`，禁分号 / `ATTACH` / `COPY` / `read_*` 等——**防呆层，不是安全边界**）；② 诚实声明（规则文件 = 可信本地文件，现状）；③ **项目规则信任门**（推荐新增，真正的边界：项目规则跟着仓库走，克隆不信任的仓库 + 打开项目 = 把它的 SQL 拿到本机执行）。

### 2026-09-17 — 临时表一致化（K16 ①+②：洞察中间表改走 `duckdb::analysis`）

**已完成并验证**（`cargo test -p rds-engine --lib` **345 项**（含新增 `duckdb::analysis` **6 项**）· `cargo test -p rds-insight --lib` **202 项** + 集成 **13 项** · `cargo test -p rds-workbench --test insight_entry` **2 项**全绿；本批文件 clippy 零告警，全仓 `cargo fmt --check` 本就不通过，未跑 fmt）

| 项 | 内容 | 落点 |
| --- | --- | --- |
| 分析侧新增 engine 支撑 | `engine::duckdb::analysis` 三个入口：① `with_analysis_temp_table`（**默认姿势**：建 → 用 → 无论成败都收）；② `create_analysis_temp_table` / `drop_analysis_temp_table`（跨函数持有时用；`drop` **只接受 `tmp_i_` 开头**，防误删别人建的表）；③ `cleanup_analysis_temp_tables`（惰性清理）。表名 `tmp_i_<描述>_<紧凑时间戳>_<8 位随机>`——末尾随机不是装饰：管理器的 `generate_name` 只到**秒**，同秒同描述必撞名（多列分析逐列建表就会撞） | `crates/engine/src/duckdb/analysis.rs`（新）+ `duckdb/mod.rs` 挂模块 |
| 前缀 = 回收口 | `ANALYSIS_TABLE_PREFIX = "tmp_i_"` 与 `TempTableSource::Insight` 的前缀**必须一致**：TTL / 上限 / 按来源清理（`list_by_source` / `drop_by_source`）全靠它识别。建表即 `register` | 同上 |
| 补「只腾登记表」的缺口 | `lazy_cleanup_*` 拿不到连接、执行不了 DDL（K16 的第二个事实）→ 真正 DROP 必须由持有连接处补，就是 `cleanup_analysis_temp_tables`。它放在建表**之前**调用：让 TTL / 上限落在「下一次建表」这个廉价时机上 | 同上 + `manager.rs`（新增 `temp_table_manager()` 访问器） |
| 洞察两处样本表改姿势 | `profile_column_from_table` / `batch_evaluate_columns` 原先各自调 `create_duckdb_temp_table`（建 `rs_<uuid>`、不回收）→ 现改为 `with_analysis_temp_table` + `get_column_insight_full_on`（**已持连接**版本，与建表同一把锁，避开 std `Mutex` 自重入死锁） | `crates/insight/src/service/persistence.rs` |
| 打型口径共用 | `infer_type` / `json_to_duckdb_value` 由 `pub` 收到 `pub(crate)`：`analysis` 与结果集那条建表路径**共用同一套 JSON → DuckDB 打型与值转换**，不另立第二份口径 | `services/duckdb_service.rs` |
| 测试 | `analysis.rs` 6 项：前缀与登记 / 同秒不撞名 / 描述清洗 / `drop` 拒收外来名 / 清理只收过期的 / **`body` 报错也把表收掉**。洞察侧行为面沿用原有 202 + 13（不改断言） | `duckdb::analysis` 测试模块 |

**K16 的准确边界（别再把①当全修）**

- **①洞察侧已修**（本批）：洞察自己建的中间产物一律 `tmp_i_` + 用完即删，**不占内存库**。
- **②登记与 DDL 的缺口已补**（本批）：惰性清理名单驱逐后由 `cleanup_analysis_temp_tables` 真正 DROP。
- **③结果集侧（`tmp_q_`）仍未接**：编辑器要求结果集活到用户不用为止，回收策略得与编辑器生命周期一起定（改前缀为 `tmp_q_` + 结果集丢弃 / 项目关闭时 drop；`crates/mock/src/engine.rs` 的 `clear_temp_tables` 就是范本）。这是 K16 唯一剩下的部分。
- **④内存闸与可观测未做**（`SET memory_limit` / `temp_directory` 钉 `.rds/tmp` / 临时表计数上报），等你拍板。
- **诚实记档**：`profile_column_from_table` / `batch_evaluate_columns` 目前**没有宿主侧调用者**（表入口与导航右键欠账），所以这两个函数的行为变化**没有 live 测试能盖住**——集成测试走的是 DuckDB 内存临时表直建路径，engine 侧 6 项单测盖的是 `analysis.rs` 本身。没有写易碎的 live 集成测试来凑覆盖率。

### 2026-09-17 — 死副本与残留规则收口（Q2 / Q3 / K15 处置）

**已完成并验证**（`cargo test -p rds-insight --lib` **202 项** + 集成 **13 项**全绿；本批只改常量与注释，无逻辑改动；clippy 零告警）

| 项 | 内容 | 落点 |
| --- | --- | --- |
| **Q2 = K2** 删重复规则目录 | `crates/engine/insight-rules/` 整目录删除——**没有任何代码引用它**（v1 迁移时留下的死副本，内容还是旧的，带着 `str`）。要找回从 git 历史取 | — |
| **Q3 = K3** 下线 `table-quality-overview` | 它的 SQL 从一张**从不存在的物化表**（`insight_column_stats`）里读逐列统计；静态 SQL 不可能对任意表的每一列算统计（需动态 SQL），而能力已在 Rust 侧（「评估全表」+ 表质量摘要）。留着就是「一条永远跑不通的内置规则」 | `insight-rules/table/` |
| **K15** 下线 `quality-score` | 残留规则：无代码按 id 执行，自述也写着真实评分在 `quality_scorer.rs`；且 SQL 对文本列跑不通（`AVG(VARCHAR)` 是绑定错误）。同一件事不留两份口径 | `insight-rules/quality/`（目录随之清空） |
| 口径同步 | `BUILTIN_RULE_COUNT` 18 → **16**；`jobs` 测试里硬编码的 18 改成引用常量（免得下次再漂）；代码注释与使用手册 §4.8（表 + 注）、README / 原型 / 本方案里的「18 条」全部对齐 | 多处 |
| **顺带的发现（新记 K16）** | **临时表的 TTL/上限在生产里是死代码**：`TempTableManager` 除测试与一个没人调用的 `list_by_source` 外**没有调用者**，而实际建表路径（`create_duckdb_temp_table`）建的表叫 `rs_<uuid>`（不登记、不带 `tmp_q_`/`tmp_i_` 前缀）→ 进程内内存表**永不回收**。而文档写的「TTL 30 分钟」与实际行为不符——这比单纯泄漏更难查。已记档（含三条处置方向），与 Q1 一起等你定 | 架构 §7 行改注 + K16 |

**对用户的影响**：内置规则从 18 条变 16 条（规则管理里少两条）。若曾对这两条做过启停，那份项目层抑制记录会被 `plan_index` 原样保留（不报错、也不会把规则复活）。


### 2026-09-17 — 规则校验补强：Q6 / Q7 落地（K11 / K12 结案）

**已完成并验证**（`cargo test -p rds-insight --lib` **202 项** + 集成 **13 项**全绿；本批文件 `cargo clippy --all-targets` 零告警）

| 项 | 内容 | 落点 |
| --- | --- | --- |
| `value_type` 白名单（Q7 → **D48**） | 解析期校验；报错写清「哪个输出字段用了什么值 + 可用取值清单」。白名单常量与执行器的 `match` 分支一一对应（`f64` / `f64?` / `i64` / `i64?` / `String` / `string` / `String?` / `string?` / `bool` / `bool?` / `usize`） | `rule_registry.rs`（`VALUE_TYPES`） |
| 门控字段必须存在（Q6 → **D49**） | 解析期校验 `[[quality]] field` ∈ `[[output]] json_name`，报错列出该规则已有的输出字段。**值合法地为 `null`（空表算不出空值率）仍算通过**——那是刻意的，要它在 `null` 时也失败就加 `min` | `rule_registry.rs`（`validate_rule`） |
| 校验挂点 | 两条都加在 `parse_rule_toml` 里：注册表 / 索引器 / 测试共用这一个入口，所以**索引里显示的错误原文就是这些文案**（用户能照着改） | `rule_registry.rs` |
| 内置规则改正 | `null-check` 的 SQL 真算出 `null_rate`（`ROUND((COUNT(*) - COUNT(col)) * 1.0 / NULLIF(COUNT(*), 0), 4)`，空表给 NULL → 声明 `f64?`）；全仓 **8 处** `value_type = "str"` 全部改正（`quality-score` 3 × `String?`、`table-column-overview` 4 × `String`、`table-null-overview` 1 × `String`） | `insight-rules/**` |
| 测试 | 解析期 2（白名单外的值 / 门控字段不存在，都断言报错文案含可用取值与规则 id）+ **K11 回归 1**：直接解析**二进制里那一条** `null-check`，在真 DuckDB 临时表上跑——50% 空值必须失败、空表不误报 | `rule_registry.rs` + `rule_executor.rs` |
| 顺带的发现 | 内置 18 条里有 **10 条没有任何代码按 id 执行**（`null-check` / `quality-score` / 四条 `table-*` 等）：它们是规则库条目，不是面板会跑的东西。其中 `quality-score` 另记 **K15**（残留规则 + SQL 对文本列跑不通），与 K3 同类待决 | 架构 §11 |

**对用户规则的破坏性变更（有意）**：`value_type = "str"` 现在会让规则变**无效**（规则管理里一行红字 + 明确文案）。这正是 Q7 的本意（早失败优于静默错）；迁移就是把 `str` 改成 `String` / `String?`。


### 2026-09-17 — Phase 5 三批：存储清理（5.4 收尾）

**已完成并验证**（`cargo test -p rds-insight --lib` **199 项** + 集成 **13 项**全绿；本批文件 `cargo clippy --all-targets` 零告警）

| 项 | 内容 | 落点 |
| --- | --- | --- |
| 入口 | 历史 Tab 头行的「清理」：无项目 / 无快照 / 有动作在跑三种情况置灰，且**各自写明原因**（不是点了没反应） | `insight_view.rs`（`begin_cleanup` / `history_busy_ready`） |
| 确认框 | `window.open_dialog` + `DialogButtonProps`（「清理」取 danger 变体）——**在 crate 内就能开**（规则对话框同款），不需要宿主配合；框内写明「删 30 天前的快照」「正文与版本链一并删除，不可撤销」与「当前：存储 … · N 个快照」 | `insight_view.rs` |
| 天数口径 | `model::SNAPSHOT_RETENTION_DAYS = 30`：对话框写的数与实际切档取**同一个常量**（事件不带天数，避免多一个入口就多一个数） | `model.rs` + `jobs.rs` |
| 回执 | `HistoryView.cleanup: Option<CleanupOutcome>`（载荷，下次刷新自然消失）；**两侧条数分开报**：对不上就是半写信号（D16），行内改 danger。没东西可清时说「没有 30 天前的快照」，不报假成功 | `model.rs` + `insight_view.rs` |
| 接缝 | `SnapshotCleanupRequested` → `request_cleanup`（保留天数由接缝持有）；失败只挂行内提示（列表与快照都还在） | `jobs.rs` |
| **修的真问题** | `InsightColumnStore::cleanup_older_than` 写的是 `created_at < (CURRENT_TIMESTAMP - INTERVAL ? DAY)`——**DuckDB 不接受 `INTERVAL` 里的绑定参数**（实测 `Parser Error: syntax error at or near "?"`），所以自迁入以来这条路径**一次也没跑通过**。现改为把天数（`i64`，无注入面）拼入 SQL。是新写的存储层用例第一次真调它才暂露出来 | `store/body.rs` |
| 测试 | 存储层 1（把两侧 `created_at` 回填到 40 天前 → 30 天档两侧各删 2；刚存的不受影响）+ 模型 1（回执三态：空操作 / 正常 / 两侧对不上）+ 视图 1（Root 窗口根：点入口只弹框不发请求 → 确认后发请求且不允许重入 → 回执随载荷回来）+ 接缝与集成各 1（空操作也要有回执、列表不动） | 各文件测试模块 |

**覆盖率说明（不做假定性的「已完全覆盖」）**：真正的删除路径只在存储层验（那里能把时间回填）；服务层与接缝验的是「开库 → 调存储 → 贴回执 → 回列表」以及空操作时的诚实文案。服务层用 `days = 0` 去造删除**不可行**：DuckDB 的时间戳带亚秒而 SQLite 只到秒，0 天档会出现一边删一边不删（那反而是个值得知道的细节，但不是本批要钉的东西）。

**Phase 5 完成**：5.1 保存入口、5.2 历史列表、5.3 版本对比、5.4 用量与清理全部落地。剩下的是**宿主侧欠账**（表入口 / Schema 导出按钮 / 下钻登记临时表），都在并行改动的 `panels/` 里。


### 2026-09-17 — Phase 5 二批：版本对比（5.2 收尾 + 5.3）

**已完成并验证**（`cargo test -p rds-insight --lib` **196 项** + 集成 **12 项**全绿；`cargo test -p rds-workbench --test insight_entry` 2 项全绿（需临时带 `--features opener/reveal`，同上批）；本批文件 `cargo clippy --all-targets` 零告警）

| 项 | 内容 | 落点 |
| --- | --- | --- |
| 方向定案 | 对比方向固定为**「选中的那一版 → 最新一版」**（D43）：这个 Tab 问的是「和上次比变了什么」，两个方向都能选只是多一个状态（还要多一套「谁是基准」的文案）。最新那一版**不给点击入口**（`ListItem` 的 disabled 态），状态层也兜一道底——拿最新当基准无从比 | `insight_view.rs` + `service/mod.rs` |
| 视图模型 | `VersionDiffView` / `DiffRowView` / `DeltaView`：行集合与「列」Tab 的**基础统计同源**（同一个 `ColumnProfileView`），所以对比里的数字就是用户已读过的那几个（D44） | `model.rs` |
| 行集合 | ~~质量分（头号结论，两侧都算得出才给）~~ 2026-10-25 去评级化后该首行已撤除；现行首行为总行数 / 非空值 / 空值 / 空值率 / 唯一值 / 类型 → 类型专属行（平均 / 长度范围 / 跨度 …）。「空值」与「空值率」在「列」Tab 里合成一行（`12（14.3%）`）便于阅读，而对比要的是**能对齐的两个数**，故拆开；旧版有、新版没有的行（类型变了）如实列出并在新版侧写「—」 | `model.rs` |
| 差值口径 | 一律**按展示精度算**（计数取整、占比 1 位小数、评分取整）：否则会出现「显示 62 → 62 却 +0.4」「显示 8.2% → 8.2% 却 +0.01」这种自相矛盾。解不出数字的行（`3 ~ 8` / `2.5（右偏）` / 类型串）只说「已变」，**不编差值** | `model.rs` |
| 三态着色 | 方向 ≠ 好坏（空值率上升是坏、唯一值上升不一定是好）→ 增 / 减 / 变化无数值 / 不变 用 `info` / `warning` / `primary` / `muted_foreground`，**不用** `success` / `danger` 预设评价；箭头（▲ ▼ ◆ ●）才是方向 | `insight_view.rs` |
| 组件 | 可点版本行用 `ListItem`（hover / 选中 / 禁用三态与其它列表同一套视觉）；对比面板用 `DescriptionList`（`columns(1)` + `bordered(false)` + `label_width` 常量），不手搭表格 | `insight_view.rs` + `ui.rs`（`INSIGHT_DIFF_LABEL_WIDTH`） |
| 载荷口径 | 对比结果就在 `HistoryView.diff` 里（与列表同一个载荷）：面板「有没有对比」只认载荷，选择位在出数时**从载荷反推**——列表刷新后「最新」就变了，留一个指向旧「当前」的选中位比不选中更坏（D43） | `model.rs` + `insight_view.rs` |
| 失败语义 | 对比失败 → `set_compare_notice`：行内提示 + **放掉选中位**（否则留下「亮着却没有面板」的死状态，而选中的意义就是「面板该在」）；列表照旧可见，不抢整页错误态 | `insight_view.rs` + `jobs.rs` |
| 服务护栏 | 拿最新一版当基准 → 「最新一版没有更新的版本可比」；版本不在列表里 → 「这一版已不在历史里（找不到 xxxxxxxx）」。都是**可读的错误**，不是静默给一份空对比 | `service/mod.rs` |
| 引导 | 只有一版时说「再存一版就能对比」；多版且未选中时说「点更早的一版，和当前对比」（行可点这件事必须说出来） | `insight_view.rs` |
| 测试 | 模型 4（方向与千分位 / 完全一致 / 文本行与类型变化 / 空值拆两行）+ 视图 2（选中→事件→出数面板在（`debug_selector` 锚点）→✕ 关掉→刷新后落回；对比失败放掉选中位）+ 接缝 1（扩展上批用例：两次保存之间真插一行，对比看得见 `3 → 4`）+ 集成 1（真项目：两版对比、基准=最新报错、版本不存在报错） | 各文件测试模块 |

**Phase 5 剩余**：TTL 清理入口（`cleanup_old_insight_snapshots` 已就绪，等 **Q4/Q5** 拍板保留天数与双写补偿）。


### 2026-09-17 — Phase 5 一批：快照历史（5.1 + 保存入口）

**已完成并验证**（`cargo test -p rds-insight --lib` **190 项** + 集成 **11 项**全绿；`cargo test -p rds-workbench --test insight_entry` 2 项全绿（当时需临时带 `--features opener/reveal`：`resource_host.rs` 用了 `opener::reveal` 而 `opener` 尚未开该 feature，与本批无关；**已由根 Cargo.toml 补上 `features = ["reveal"]`，现已不需要**）；本批文件 `cargo clippy --all-targets` 零告警）

| 项 | 内容 | 落点 |
| --- | --- | --- |
| 保存入口 | 历史 Tab 顶部的「保存」：无项目置灰并写明原因（快照落项目目录），保存中按钮改文案并置灰。**保存入口必须有**：v1 的 `saveCurrentInsight` 没有任何调用方，前端根本点不到 | `insight_view.rs` + `jobs.rs` |
| 视图模型 | `HistoryView` / `HistoryEntryView` / `StorageStatsView`：版本列表 + 每行短版本号（`created_at` 只有秒级精度，D18 撞秒时靠它认人）+ 「当前」/「首版」标记 + 存储用量 | `model.rs` |
| 列表口径 | 顺序**只由存储层的 `ORDER BY` 决定**（视图不再排序：显示顺序与写入顺序只能有一处权威）；分页上限 `HISTORY_PAGE_SIZE` 单一来源（查询与界面提示共用），满一页明示「只列出最近 N 条」（与采样提示 D15 同一立场）；**不另设内层滚动**（面板主体已是滚动区，嵌套滚动滚轮会卡住；Phase 5.2 的对比面板要接在列表下方） | `model.rs` + `insight_view.rs` |
| 用量行 | 存储统计取不到就**整行不显示**（编一个 0 会让人以为历史被清了）；显示串用后端给的（带单位），面板不换算 | `model.rs` + `insight_view.rs` |
| 失败语义 | 保存失败只挂**行内提示**（已有历史必须还在，整页转错误态会让人以为快照丢了）；读历史失败推整页错误态（列表无从部分展示） | `insight_view.rs` + `jobs.rs` |
| 状态分派 | `emit_request_for_tab` 改成「发得出去就进加载态，**发不出去就落空态**」：原先只是沉默返回，而调用方为了「点了有反应」已先摆上骨架——骨架会一直转下去（无项目时切「历史」正是这种情况）。空态文案按 Tab + 项目状态给 | `insight_view.rs` |
| 顺带修的真问题 | `save_column_snapshot` 原先写完快照又**重新开一次项目库**读历史——DuckDB 在同一进程里对同一份文件只允许一个实例，第二次 open 必失败（集成测试实测表现为「快照真落库了，却提示保存失败」）。现改为复用同一个句柄（`read_history`，保存后的读回与单纯读取共用一处口径） | `service/mod.rs` |
| 测试 | 视图模型 3（最新/首版标记与顺序不重排 · 用量行 · 缺类型与满页）+ 视图实体 2（有项目才取数·保存事件·出数落回·失败不清列表；表目标切历史落空态）+ 接缝 1（真实项目：列画像 → 切历史 → 两版保存 → 版本链 → 临时表消失后失败只挂提示）+ 集成 2（真项目目录下保存→读历史→版本链；无项目的错误文案） | 各文件测试模块 |

**Phase 5 剩余**：版本对比面板（`old → new (±Δ)` 三色）；TTL 清理入口（`cleanup_old_insight_snapshots` 已就绪，等 Q4/Q5 拍板保留天数与双写补偿）。

**宿主侧待接**：历史 Tab 的保存 / 读取与其他 Tab 同形——装配处只多两行（`attach` 已把 `SnapshotSaveRequested` / `HistoryRequested` 接进接缝，宿主持有 `Subscription` 即生效）。


### 2026-09-17 — Phase 4 一批：Schema 健康报告（4.1 门面 + 4.2 视图 + 4.3 导出 + 4.4 下钻）

**已完成并验证**（`cargo test -p rds-insight --lib` **184 项** + 集成 9 项全绿；`cargo test -p rds-workbench --test insight_entry` 2 项全绿；本批文件 `cargo clippy --all-targets` 零告警）

| 项 | 内容 | 落点 |
| --- | --- | --- |
| 门面 | `InsightService::schema_report_view`：分析器是异步的（走源库内省），门面保持同步口径（同一道阻塞桥），调用方放后台 | `service/mod.rs` |
| 目标 | `InsightTarget::Schema` 补 `database`：分析器的表清单要按 `table_catalog` 过滤，否则同名表会跳库混在一起 | `model.rs` |
| 视图模型 | `schema_view.rs`：四个分区（外键候选 / 类型不一致 / 孤立表 / 冗余列）+ 行语气（中性 / 提示 / 问题）+ 可下钻的表清单；**等级按分数现算**（`Grade`），不再解析领域里的 `health_level` 字符串——顺手把 `schema_analyzer::compute_health` 的分档也换成同一份阀值（原先 50–70 那段自己叫「需改进」） | `schema_view.rs`（新）+ `schema_analyzer.rs` |
| 导出 | `to_json` / `to_markdown`（纯函数）：JSON 分组键用稳定英文（不拿中文当键）、`issue_count` 与界面同源；Markdown 表格转义竖线与换行（否则表会断列），空分区写明「空」的含义 | `schema_view.rs` |
| 结构 Tab | 健康条（分数 + 等级 + 规模 + 需关注项数）+ 四个折叠区（默认全展开，**空区也渲染**并解释「空」是什么）+ 表名下钻热点（每行最多 4 个） | `insight_view.rs` |
| 接缝 | `SchemaReportRequested`（带连接 / 库 / schema）；`TableDrilldownRequested` 只报「看哪张表」——把源表登记成临时表是宿主的活（它才知道连接与临时表约定） | `jobs.rs` |
| 顺带修的真问题 | ① `set_target` 原先一律发 `ProfileRequested`：结构目标因此永远停在加载态。现改为**按目标种类发对应请求**；② 换目标**必须清载荷**——载荷按 Tab 分开存，不清就会渲染出上一个目标的数据（比空白更坏） | `insight_view.rs` |
| 测试 | 视图模型与导出 9（分组 / 等级取数 / 语气 / 问题计数 / 空报告 / JSON 稳定键 / Markdown 可读 / 转义 / 陌生置信度）+ 结构 Tab 实体与窗口 1 | `schema_view.rs` + `insight_view.rs` |

**未接（下一批或宿主侧）**：导出按钮需要宿主提供「选路径 + 写文件」（面板不发一个无人处理的请求）；下钻需要宿主把源表登记成临时表。两者都是宿主侧一两行，但落在正在并行改动的 `panels/` 与编辑器里。


### 2026-09-17 — Phase 3 三批：多列分析的界面与接线（3.2 / 3.3 收尾）

**已完成并验证**（`cargo test -p rds-insight --lib` **174 项** + 集成 **9 项**全绿（连跑 3 次稳定）；`cargo test -p rds-workbench --test insight_entry` 2 项全绿；本批文件 `cargo clippy --all-targets` 零告警）

| 项 | 内容 | 落点 |
| --- | --- | --- |
| 数据态改形状 | `InsightPanelState::Data` 不再带载荷：**载荷按 Tab 分开存**（`PanelData { column, table, multi }`）。Tab 条是「同一目标的多个视角」，切 Tab 不该丢掉别的视角已取到的数据（单格子设计下切「表」再切回「多列」会把表单与结果丢掉）（**D35**） | `model.rs` + `insight_view.rs` |
| 渲染以载荷为准 | `render_body` 先看载荷、再看状态：错误态整页接管，没载荷时才分骨架 / 入口提示。于是「切到另一个 Tab 时后台还在取数」不会把已取到的那个 Tab 盖成骨架 | `insight_view.rs` |
| 切 Tab 即取数 | `set_tab` 在**事件路径**补一次取数（载荷缺失才发）：多列 → 表单、列 / 表 → 对应画像。判定只看载荷在不在，不拿 `Loading` 当挡板（表目标先到的是表载荷，拿它挡就会把「切到多列」的第一次请求吃掉） | `insight_view.rs` |
| 多列界面 | 列多选（带**序号**：顺序即参数顺序，相关性是有方向的）+ 规则单选（类型不匹配置灰并写明“需 N 列：…”）+ 执行 + 结果区（键值 / 表格）+ 门控提示 + 失败只挂一行提示（表单与已有结果照旧可见） | `insight_view.rs` |
| 接缝 | 两个新事件：`MultiColumnRequested`（取表单）与 `MultiRunRequested`（执行）；执行失败不推整页错误态 | `jobs.rs` |
| 测试辅助 | 新增 `test_support`（记录型宿主 `EventSink`）：订阅必须被持有这类细节只该错一次 | `test_support.rs`（新） |
| 测试 | 实体 3（切 Tab 取数 / 选择顺序与执行门槛 / 结果与失败不动表单）+ 窗口 1（表单·单值·表格·提示逐帧）+ 接缝 1（真实接线：切 Tab → 表单 → 跑规则 → 结果回填） | 各文件测试模块 |

**发现并修的真问题**：集成测试并行跑时抢**进程级并发配额**（上限 4）而随机报 `洞察分析任务过多`——加串行锁（与 `rule_state_guard` 同一手法），非并发引入。

**Phase 3 收尾**：3.2 / 3.3 / 3.4 均已落地；剩下的是宿主侧入口（`Shared::open_insight_table` 与导航右键「查看统计」）。


### 2026-09-17 — Phase 3 二批：多列分析的数据层（3.2 一半 + 3.3 一半）

**已完成并验证**（`cargo test -p rds-insight --lib` **169 项** + 集成 **9 项**全绿；本批文件 `cargo clippy --all-targets` 零告警）

| 项 | 内容 | 落点 |
| --- | --- | --- |
| 列清单 | 与表探查**同源**（同一个 `get_temp_table_profile`）：v1 的 `availableColumns` 恒空是「多列分析从未跑通」的根因，不再另存一份列清单（**D32**） | `service/mod.rs::multi_column_view` |
| 规则清单 | `category = multi` 的规则 → `MultiRuleView`（类型化）：除 `table` 外的参数即**顺序列位**，`applies_to` 即每位的类型要求 | `model.rs` + `insight_engine::list_insight_rules` |
| 可选项判定 | `arity()` / `accepts(kinds)` / `types_hint()`：列数与类型族逐位比对（`Any` 放行；缺位不限制）。类型不符**不在服务层报错**——SQL 自己会拒，界面先把不可用的选法标出来就够（**D33**） | `model.rs` |
| 结果渲染 | `MultiResultView::{Single, Table}`：按**数据形态**分派（`Value::Object` → 键值行；`Value::Array` → 表格，表头取各行键的并集，缺键补「—」）；`json_cell` 统一处理 null / 数值格式 | `model.rs` |
| 参数拼装 | `rule_params(parameters, temp_table, columns)`：`table` 恒为临时表，其余按选择顺序对位；列数不匹配**直接报错**（少传参数会让 SQL 静默变成另一个查询） | `service/mod.rs` |
| 质量门控 | `quality_notes(report)`：只把**未通过**的检查转成提示行（有规则文案用规则的，没有就拼一条可定位的） | `model.rs` |
| 测试 | 视图模型 7（规则解析与列位 / 接受判定 / 单值与列表形态 / 缺键不错位 / 标量兵底 / 门控只留失败 / 结果就地写入）+ 参数拼装 2（对位与不匹配报错）+ 集成 3（真 DuckDB：列清单与候选规则、Pearson 完全相关=1.0、交叉频次表成表） | 各文件测试模块 |

**下一批（Phase 3 三批）**：多列 Tab 的界面与接线——列多选（带序号）+ 规则选择 + 执行按钮 + 结果区（键值 / 表格）+ 门控提示；Tab 切到「多列」时才发取数请求（事件路径，不能在 render 里发）。


### 2026-09-17 — Phase 3 一批：表探查 + 评估全表（3.1 + 3.4 + 2.2）

**已完成并验证**（`cargo test -p rds-insight --lib` **160 项** + 集成 **6 项**全绿；`cargo test -p rds-workbench --test insight_entry` 2 项全绿；本批文件 `cargo clippy --all-targets` 零告警）

| 项 | 内容 | 落点 |
| --- | --- | --- |
| 表内省 | `get_temp_table_profile(_on)`：`DESCRIBE` + `COUNT(*)` → 列元数据与行数。走临时表而不是源库（面板的表目标只有 `temp_table`），也不按 catalog 过滤（`ATTACH` 进来的表不得混入）——**D29** | `insight_engine.rs` |
| 视图模型 | `TableProfileView` / `TableColumnView` / `TableQualityView` / `TableEvalProgress`；`PanelData::Column | Table` 取代「数据态只装列画像」 | `model.rs` |
| 表 Tab | 表头（表名 + 行数）+ 评估入口 + 表级质量卡 + 进度行 + 列元数据表（序号 / 列名【PK】/ 类型 / 可空 / 质量）+ 底部**实际**口径；未评估显示 `—`，不产假分数 | `insight_view.rs` |
| 评估全表 | **串行逐列**、每列单独回填（**D30**）：真进度而不是转动图标；单列失败直接报错，不静默跳列。表级摘要与列分数同源（`compute_table_quality`） | `jobs.rs` |
| 列名下钻 | 表 → 列（点列名切「列」Tab，目标持 `temp_table` + 列名 + 类型） | `insight_view.rs` |
| 类型族归位 | 四个判定谓词自 `insight_engine` 迁到 `model`（**唯一来源**）：列画像的分派与表探查的徐标共用，依赖方向变单一（算法层 → 领域词汇） | `model.rs` / `insight_engine.rs` |
| 测试 | 视图模型 6（列 / 无假分 / 进度单调且不丢分 / 摘要与问题列数 / 行数缩写 / 进度边界）+ 内省 2（真 DuckDB：列序与行数、不存在的表报错）+ 接缝 2（表目标→探查回填；评估的进度序列断言有中间态）+ 窗口 1（四类评估状态逐帧）+ 集成 2（真 DuckDB 表探查、评估逐列打分） | 各文件测试模块 |

**测试踩的坑**：观察者（`cx.observe`）的订阅必须由**外层**持有——写在 `cx.update(\|cx\| { let _obs = … })` 里会随闭包一起析构，表现是「进度序列为空」而功能其实正常。

**与原型的两处**（原型已加修正说明）：① 底部写的是**实际**口径（全量统计 + 样本前 5 行），不照搬原型的「500 行采样」（**D31**）；② `PK` 角标只在元数据真带主键时出现，从查询结果建的临时表通常没有。

**待接线**：宿主入口 `Shared::open_insight_table`（与 `open_insight_column` 同形，一行）——本次未改 `panels/shared.rs`（该文件正在并行改动中）；导航右键「查看统计」与结果集入口因此还没接上。

**下一批**：Phase 3.2/3.3（多列分析重新设计：列清单改取真实列元数据 + 规则选择与结果渲染）。


### 2026-09-16 — Phase 2 二批：规则管理对话框（2.3 + 2.4）

**已完成并验证**（`cargo test -p rds-insight --lib` **147 项** + 集成 4 项全绿；`cargo test -p rds-workbench --test insight_entry` 2 项全绿；本批文件 `cargo clippy --all-targets` 零告警）

| 项 | 内容 | 落点 |
| --- | --- | --- |
| 对话框 | 新实体 `RulesView` + 模态对话框（`window.open_dialog`）：三层分组（项目 → 全局 → 内置，按**覆盖优先级**而非加载顺序）/ 搜索 / 启停开关 / 校验错误行（错误原文）/ ⧉ 打开规则文件 / 底部统计 | `rule_view.rs`（新文件，~700 行含测试）|
| 视图模型 | `RulesData` / `RuleGroupView` / `RuleRowView` / `RuleRowStatus`（纯数据 + 纯函数，可脱窗口单测）；搜索在**事件路径**重算可见行，render 只读 | 同上 |
| 取数与写库 | `InsightService::{rules_data,toggle_rule,create_rule_file}`：**先同步后读数**；两层索引库（项目库现开 / 全局库进程单例）收在私有 `IndexStores`；门面保持同步口径，阻塞段由调用方放后台 | `service/mod.rs` |
| 接缝 | `jobs::attach_rules(panel, host_cx, 项目根闭包)`；四个事件（重载 / 开关 / 新建 / 打开文件）；订阅回调**只提交任务、不回头改实体**（避免重入） | `jobs.rs` |
| 面板入口 | ⚙ 由「占位禁用」改为**按项目状态启用** → 开窗 + 发一次取数；`InsightView::rules_view()` 供宿主接缝 | `insight_view.rs` |
| 2.4 目录 | `rule_dir`（作用域 → 目录，全集一处拼）/ `create_rule_file`（建目录 + 写模板）/ `new_rule_template`（**能解析但不生效**：`applies_to = []`，文件名与 id 按序号避让） | `service/indexer.rs` |
| 宿主 | 只多一行：`insight::jobs::attach_rules(&insight_panel, cx, 项目根提供者)` | `workbench/src/panels/right.rs` |
| 测试 | 视图模型 9 项（分组顺序 / 抑制记录不被当成项目规则 / 同 id 覆盖 != 禁用 / 错误原文与文件丢失 / 统计 / 搜索 / 过滤保骨架 / 大小写 / 空数据）+ 窗口与实体 3 项（弹窗 + 事件 + 四态逐帧 + 就地翻位）+ 接缝 2 项（真实项目库：加载→开关一路走到规则集；新建目录与模板）+ 目录派发与新建模板 3 项 | 各文件测试模块 |

**排掉的坑**：`MutexGuard` 与进程级规则缓存——开关会写 `apply_disabled_rules`，必须与同类缓存测试串行（`rule_state_guard()`）；首次跑全集时因此而间歇失败。另：单测里不真的拉起系统编辑器（`cfg!(test)` 短路），否则 `cmd.exe` 的输出会混进测试日志。收尾时把作用域 → 目录的派发收敛到 `service::indexer::rule_dir` 一处（D28）——原先视图层与同步器各有一份，`.RSmeta` 的拼写会在两处漂移。

**与原型的两处**（已在 §5 标注）：① 新建入口除「＋ 新建项目规则」外，全局分组在目录缺失时也给「创建目录并新建规则」（K7 的落地形态）；② 启停开关是**受控**的（先就地翻位、后台落库失败时回填真值并把原因挂在状态行），不静默丢掉失败。

**下一批**：2.2 表级「评估全表」+ 进度——已于 Phase 3 一批与表探查视图合并落地（入口在表探查上）。


### 2026-09-16 — Phase 2 第一批：质量评分卡（列级）

> **2026-10-25 口径**：本批落地的评分卡 / 总分 / 五档等级 / 四维细条已随去评级化撤除（见 §0 2026-10-25 条与架构 §1 D36）；`Grade` 阈值与旧领域类型仅保留给历史快照只读兼容与 Schema 结构健康分独立域。下方为当时实现记录，不回改。

**已完成并验证**（`cargo test -p rds-insight --lib` **130 项** + 集成 4 项全绿；`cargo clippy -p rds-insight --all-targets` 对本批文件零告警）

| 项 | 内容 | 落点 |
| --- | --- | --- |
| 等级归位 | 新增 `Grade`（五档 + `of(f64)` + `label()`）；列级与表级**共用**一份阀值与文案——表级原先写死 `85/70/50/30`，视图再取一次色就是三处漂移 | `quality_scorer.rs` |
| 评分卡进视图模型 | `ScoreView` / `DimensionView`；`ColumnProfileView::score: Option<ScoreView>`，**全空列不产分**（`total_count > 0` 才给）——全空列若给 0 分，用户会读成「质量差」而非「没数据」 | `model.rs` |
| 评分卡渲染 | 钉在**滚动区之外**（分数是这列的头号结论，不该滚走）；总分行大字 + 四维细条（每维条色按**自己**的等级，短板一眼可见），与分布区共用 `ratio_bar` | `insight_view.rs` |
| 尺寸常量 | `INSIGHT_SCORE_FONT`（1.75rem）；占比条高由分布专用改为两者共用，只留一条常量 | `ui.rs` |
| 测试 | 等级阀值边界（`85/70/50/30` 含端点、`84.99` 等降级）；`level` 字符串与 `Grade::of(总分)` 对账（防「88 分 · 良好」）；权重合计 1.0；空列 `score == None` 且基础统计照给；渲染测试逐帧画过评分卡 | 三文件测试模块 |

**排掉的坑**：`model.rs` 与 `insight_view.rs` 原先都从**私有再导出**路径引入 `Grade` / `QualityScore`（E0603）——四个领域类型是 `pub use` 到 crate 根的，视图侧一律走 `crate::{…}`，新增类型沿同一路径。

**下一批**：2.2 表级「评估全表」+ 进度（复用 `jobs.rs` 形态）；2.3 规则管理对话框（新文件 `insight/src/rule_view.rs`，含改错行与打开规则文件）；2.4 全局规则目录首次写入时创建（K7）。


### 2026-09-16 — Phase 1 第六批：尺寸常量改取外壳（镜像债清零）

**已完成并验证**（`cargo test -p rds-insight --lib` **124 项** + 集成 4 项全绿；零告警）

| 项 | 内容 |
| --- | --- |
| 依赖 | `insight` 新增 `workbench_shell` 依赖（方向 insight → workbench-shell；后者不得依赖任何特性 crate），与 `workbench` 同取一份共用资产 |
| 常量 | `insight/src/ui.rs` 的 4 个**镜像**常量（面板头 / 行高 / 内距 / 空态图标）改为 `pub use workbench_shell::ui::{…}`——镜像两份会在任一侧调整时静默错位，而这几条恰好是面板与外壳必须一致的值；视图侧 `ui::PANEL_HEADER_HEIGHT` 等路径不变 |
| 保留 | M8 专用常量（Tab 条高 / 直方图条高 / 占比条高 / 样本截断 / 行内图标 / 分区标题字号）仍登记在本 crate |

**背景**：原先的结论是「`shared` 不依赖 gpui-kit，跨 crate 尺寸常量没有归宿；出现第三个使用方时再上收」。外壳 crate 落地后归宿已存在（`crates/workbench_shell`，定位「面板状态 + 视图共用资产」），洞察作为第二个视图自持的模块直接接上。


### 2026-09-16 — Phase 1 第五批：取数作业随特性 crate 归位

**已完成并验证**（`cargo test -p rds-insight --lib` **124 项** + 集成 4 项全绿；零告警）

| 项 | 内容 | 落点 |
| --- | --- | --- |
| 归位 | `services/insight_jobs.rs`（workbench）→ `insight/src/jobs.rs`：符合面板耦合治理计划 §5 的目标形态「特性 crate 内的 jobs + 面板 drain」。Phase 2 的「评估全表 + 进度」与 Phase 5 的快照保存都要复用同一套后台形态，先摆对位置就不用写两遍 | `crates/insight/src/jobs.rs`（新） |
| 宿主编排面 | 只剩一行：`insight::jobs::attach(&panel, cx, 项目根提供者闭包)`——事件接缝与取数都在特性 crate 内；项目根用**闭包**而非值（项目可能已切换，且解析结果必须在提交任务前脱离 `Shared`） | `crates/workbench/src/panels/right.rs` |
| 契约测试 | `attach` 的宿主契约在本 crate 内验住：订阅被触发 → 提供者被问一次 → 后台取数真的跑起来并回填错误态（不是只验「不 panic」） | `jobs.rs` 测试 |

**测试坑（已写进注释）**：宿主实体必须被持有——只留 `Subscription` 不足以让订阅者存活，实体一旦释放，订阅就被剪掉。

**不变式**：项目根在**提交前**解析成 `PathBuf`（所有权数据）才进后台任务——`Shared` 的 `Rc<RefCell<…>>` 不出线程；弱句柄升级失败即丢结果（面板已关）。

**验证边界**：workbench 侧当前因在途重构（`Shared` 字段搬迁、`NavDropMode` 等符号调整）整体编译不过，因此本步的可验证面收在特性 crate 内（`jobs.rs` 自己验了宿主那一行的契约）。


### 2026-09-16 — Phase 1 第四批：列入口命令 + 重算键位

**已完成并验证**（`cargo check -p rds-app` 零告警；`rds-insight` lib **121 项**；新增 `crates/workbench/tests/insight_entry.rs` **2 项**——走真实接线的端到端）

| 项 | 内容 | 落点 |
| --- | --- | --- |
| 1.5 | `Shared::open_insight_column(temp_table, column, data_type)`：入口只发这一条命令（展开右 Dock + 递目标），面板与取数链都在 insight crate | `crates/workbench/src/panels/` |
| 1.6 | `InsightRefresh` 绑 `Ctrl+Shift+R`（key context = `insight`，只在焦点位于面板内生效）；面板 `on_action` 与面板头 ⟳ 走同一条路径 | `crates/app/src/main.rs`、`insight_view.rs` |
| — | app 新增 `insight` 依赖（与 editor / settings 同一口径：app 直接依赖要绑键的 Feature crate） | `crates/app/Cargo.toml` |
| 测试 | `insight_entry.rs`：请求 → 后台执行器 → 回填（数据态 + 友好错误态），首次覆盖装配胶水（不只重测服务层） | `crates/workbench/tests/` |

**未完成**：结果表列头右键「洞察此列」的**界面落点**在结果区（M5/编辑器在途）——宿主侧入口已就位，接线时只需一行；导航树表节点的右键「查看洞察」已能打开面板，表探查取数属 Phase 3。


### 2026-09-16 — Phase 1 第三批：右 Dock 装配 + 后台取数接线

**已完成并验证**（`cargo check -p rds-workbench --lib` 零告警；`rds-insight` lib **121 项**全绿；`cargo build -p rds-app` 通过；**实际启动一次实例**：右侧洞察面板正常渲染、零 stderr）

| 项 | 内容 | 落点 |
| --- | --- | --- |
| 装配 | 右 Dock 去掉三行占位：面板实体在**构造期**创建 + 登记 `Shared::insight_panel`（右键入口要在事件路径拿到句柄，懒创建会丢目标），渲染改为转发 `InsightView` | `crates/workbench/src/panels/` |
| 宿主桥 | **不设 trait**：面板与宿主之间只用事件 + 两个公开方法（`set_profile` / `set_error` / `set_project_open`），因为面板没有需要同步回调宿主的能力（⚙ 也是事件）。何时才需要 `MockHost` 那种 trait：出现「面板得同步问宿主」的需求时（如导出目录、只读态） | — |
| 事件接缝 | `InsightEvent::ProfileRequested { target }`（带 payload，宿主不必回读面板）；`set_target` 与 ⟳/重试都发它 | `insight_view.rs` |
| 后台取数 | `insight::jobs`：面板只发请求 → **后台执行器**上跑阻塞的 `profile_column_view` → 弱句柄回填四态（面板已关则丢结果）。项目根在提交时解析成所有权数据（`Shared` 不可跨线程）。宿主侧只剩一行 `jobs::attach(&panel, cx, ‖ 项目根)` 胶水 | `crates/insight/src/jobs.rs`（新，2026-09-16 从 workbench 迁入） |
| 项目开关 | 面板给出「未打开项目：画像可用，规则管理与快照不可用」提示；宿主在**渲染时**同步（同 `apply_*_mode` 口径，值不变不 notify） | `panels/` + `insight_view.rs` |

**一处刻意的降级**：面板头的 ⚙（规则管理）**暂时禁用**并注明「Phase 2 落地」——规则管理对话框属 Phase 2，先给一个「点了没反应」的按钮等于静默失效（同「注册了才宣传」）。`InsightEvent::RulesRequested` 也随之移除（无生产者就不留死变体），Phase 2 接入时一并恢复。

**未完成（下一批）**：1.5 入口接线——结果表列头右键「洞察此列」、导航树表右键「查看统计」；1.6 键位注册。面板现已装配并可打开，但**还没有入口把目标递进来**，所以看到的是空态引导。


### 2026-09-16 — Phase 1 第二批：面板侧编排（1.1）

**已完成并验证**（`cargo test -p rds-insight --lib` **118 项全绿**，上一批 113 → +5；零告警）

| 项 | 内容 | 落点 |
| --- | --- | --- |
| 1.1 | `InsightService::profile_column_view(project_root, temp_table, column)`：一次拿齐「取当前项目规则集 → 计算链 → 视图模型」。直方图在 `ColumnInsightFull::histogram` 上而不在 `NumericStats` 里，所以由视图模型构造器一并消费，面板不必分两次取数 | `crates/insight/src/service/mod.rs` |
| 1.1 | `InsightService::describe_error(&CoreError) -> InsightErrorInfo`：错误 → 「文案 + 是否可重试」。**不展示 `CoreError` 的 `Display`**（带 `[code]` 内部错误码）；并发 → 复用引擎那份文案且可重试；结果集失效/过期 → 不给重试（要重新执行查询）；连接抖动 → 可重试；其余原文照给 | 同上 |
| — | `ERR_TOO_MANY_CONCURRENT` 由 `const` 改 `pub`，成为并发文案的**单一来源**（面板原样展示，不再各写一版） | `crates/insight/src/insight_engine.rs` |

**文档随之收敛**：原型 §4「并发受限」与架构 §8 原本写着两份不同文案（「正在分析中，请稍候」vs 引擎那份），已统一为引擎那一份并注明单一来源；架构 §5.3 补上「面板侧编排 + 阻塞语义（宿主放后台线程）」；0.4 记录里的旧文案说明也已改正。

**顺带发现（已修，真缺陷）**：类型族判定原本在 `engine/services/duckdb_service.rs`，用**精确**字符串比较，而 DuckDB 的 `typeof()` 会带参数 / 后缀——`DECIMAL(12,2)` 判不进数值族而落入文本分支（**金额列必中**：没有均值 / 中位 / 直方图，反而多出一行「长度范围」）；`TIMESTAMP_NS` / `TIMESTAMP WITH TIME ZONE` 同理。修法：取基名后比较（时间族按前缀判），并补上 `UBIGINT` 等无符号整型。

同时把四个判定函数（`is_numeric_type` / `is_datetime_type` / `is_binary_type` / `is_array_type`）**移入 `insight_engine.rs`**：唯一使用方是洞察的类型分派，且它们编码的是「哪种类型该用哪些统计量」——与 Phase 0 的 `detect_extremes` 同理，不该由低层持有。engine 侧只留通用的值转换（`duckdb_value_to_json`）与 `is_json_type`。

**新增端到端测试**（本模块首次覆盖「取数 → 映射」全链路）：`crates/insight/tests/column_profile_e2e.rs`（4 项）——真实内存 DuckDB 临时表 → 规则驱动统计 → 视图模型。它建在**独立进程**里（不会与 lib 单测共享 DuckDB 单例与规则缓存），不需要任何全局初始化。价值在两处：① 建表后当场拓出上述 DECIMAL 缺陷；② 用**真实 DuckDB 报错文案**验证 `describe_error` 的字符串匹配确实对得上（不靠猜）。

**验证**：`cargo test -p rds-insight` **120 项 lib + 4 项集成全绿**；`cargo check -p rds-engine --all-targets` 零告警。

**未完成（下一批）**：1.5 入口接线（结果表列头右键「洞察此列」/ 导航树右键「查看统计」）、右 Dock 装配（`workbench/src/panels/` 去掉三行占位）、`InsightHost` 宿主桥（订阅 `InsightEvent` + 提供项目根）、键位注册；以及**无项目态的降级呈现**（原型 §4：⚙ 与历史禁用 + 「打开项目后可保存快照」引导）——它需要宿主告知「项目是否已打开」，故随装配一起落，不先写一个无人调用的开关。上述落点均在 `workbench`，与并行会话正在改的 `panels/` / `view.rs` / `components/` 相交，故本批仍不动。

### 2026-09-16 — Phase 1 第一批：视图层开工（D21 定案 = 方案 A）

**已完成并验证**（`cargo check -p rds-insight --all-targets` 零告警；`cargo test -p rds-insight --lib` **113 项全绿**，基线 91 → +22）

| 项 | 内容 | 落点 |
| --- | --- | --- |
| D21 | 视图归属定案为**方案 A**（视图随 crate）；`insight` 依赖 gpui-kit（测试启用 `test-support`） | `crates/insight/Cargo.toml` |
| 1.2 | 视图模型：`PanelTab`（五 Tab × 2 字）/ `InsightTarget`（四类目标 + 默认 Tab）/ `InsightPanelState`（四态）/ `ColumnProfileView`（四区内容 + 类型分派 + 阈值与文案，**纯函数可单测**） | `crates/insight/src/model.rs` |
| 1.3 | 面板骨架：面板头（⚙ / ⟳）+ 目标头（列名 + 类型徽标 + 空值率）+ Tab 条（`TabBar::underline`）+ 四态（空 / 骨架 / 错误 + 重试 / 数据） | `crates/insight/src/insight_view.rs` |
| 1.4 | 列画像四区 + 类型分派（Numeric / Text / DateTime / Boolean / Unknown）用 `Accordion` 折叠；折叠偏好跨「重算」保留 | 同上 |
| — | 面板与宿主解耦：点 ⚙ / ⟳ 只发 `InsightEvent`，面板不自己取数、不开对话框（D20） | 同上 |
| — | M8 尺寸常量集中登记（其中 4 个与 workbench 外壳必须一致的值是镜像，已注明待上收） | `crates/insight/src/ui.rs` |
| 1.6 | 三个动作定义：`OpenInsight` / `InsightRefresh` / `ReloadInsightRules`（键位待入口批次注册） | `crates/insight/src/commands.rs` |

**顺带发现（已修）**：视图模型的数值分布一开始写成自相矛盾的空占位（数值列的直方图挂在 `ColumnInsightFull::histogram` 而非 `NumericStats` 上，漏接会让数值列**永远看不到分布**），已改为在分派时传入并加两条断言固定。

**未完成（下一批）**：1.1 `InsightService::profile_column` 编排、1.5 入口接线（结果表列头右键 / 导航树右键）、右 Dock 装配（`workbench/src/panels/` 去掉三行占位）、键位注册。三项落点都在 `workbench`，与并行会话正在改的 `panels/` / `view.rs` 相交，故本批不动。

### 2026-09-15 — Phase 0 第四批：0.2 边界归位（**Phase 0 全部完成**）

**已完成并验证**（`cargo check -p rds-insight -p rds-workbench --all-targets` 零告警；`rds-insight` **91 项测试全绿**）

| 原位置 | 新位置 | 说明 |
| --- | --- | --- |
| `engine/persistence/insight_types.rs` | `insight/src/model/types.rs` | 16 个领域类型；`model.rs` 作为模块根声明 `pub mod types;` |
| `engine/persistence/insight_store.rs`（562 行） | `insight/src/store/body.rs` | DuckDB 正文：列快照 + 表/Schema 报告（预留）+ `InsightStorage` 门面 |
| `engine/persistence/insight_meta_store.rs`（317 行） | `insight/src/store/meta.rs` | SQLite 元数据 + 版本链 |
| （原 `insight/src/store.rs`） | `insight/src/store/mod.rs` | 模块根：子模块声明 + 装配点 `ProjectInsightStores` |
| `engine/services/duckdb_service.rs::detect_extremes` | `insight/src/insight_engine.rs::detect_extremes` | 曾是**方向倒置**（低层持有上层的业务启发式与词汇） |
| `workbench/services/persistence_service.rs`（271 行） | `insight/src/service/persistence.rs` | 100% 洞察快照回写；`pub(crate)` → `pub` |
| `workbench/services/result_service.rs` 的洞察半边 | `insight/src/service/mod.rs`（`InsightService`） | 结果集半边留在 workbench |

**关键约束：必须原子搬迁**——`insight_store` / `insight_meta_store` 引用 `insight_types`，且 `detect_extremes` 返回其类型；若先搬类型会造成 `engine → insight` 环。因此**类型 + 两个仓库 + detect_extremes 在同一批内完成**。

**顺带收敛**：`persistence.rs` 里那份重复的 `sha256_hex`（第三份）改为复用 `store::snapshot_checksum`；`workbench` 的 `sha2` 依赖随之成为零使用并移除。engine 侧只剩连接与迁移（`ProjectDatabaseManager` 及其实体），**不再认识「洞察」**。

**未完成**：无。Phase 0 的 §2 / 0.3 / 0.4 / 0.5 / 0.6 / 0.7 / 0.8 / 0.2 均已落地。

### 2026-09-15 — Phase 0 第三批：目录监听热加载（0.6 完成）

**已完成**（`cargo check -p rds-insight --all-targets` 零告警；`rds-insight` **91 项测试全绿**，连续 5 轮无波动）

| 项 | 内容 | 落点 |
| --- | --- | --- |
| 0.6 | 规则目录监听：**内容哈希轮询**（非事件监听），默认 2s；变更时重扫三层并应用启停 | `insight/src/service/watcher.rs` |
| 0.6 | **跟随项目切换**：监听器不持固定目录，每轮读 `watched_project_root()` 现算；宿主调 `set_watched_project_root` 告知 | 同上 |
| 0.6 | 索引陈旧标记：监听**不碰数据库**（不把项目库访问拉进后台轮询线程），只置 `index_is_stale()`，由规则管理视图打开时消费 | 同上 |
| 0.6 | 接线：构造期启动监听 + 项目打开/切换时告知当前项目 | `workbench/src/view.rs`（`WorkbenchView::new`）、`workbench/src/components/project_host.rs`（`refresh_after_open`） |

**为何不用 `notify` / `ThemeRegistry::watch_dir`（决策 D22）**

| 方案 | 不用它的理由 |
| --- | --- |
| `notify` | 在本仓只是**传递依赖**（未在 `workspace.dependencies` 声明），直接使用属隐式依赖 |
| `gpui-kit::ThemeRegistry::watch_dir` | 需要 gpui 的 `Context`，而洞察 crate 在视图归属拍板前不依赖 gpui |
| **内容哈希轮询**（选用） | 零新依赖；**去抖天然成立**（不看事件只看内容哈希，编辑器保存/连写多次都只得到一个结论）；几十个小 TOML 的文件读取走页缓存，开销可忽略 |

**本轮发现并修复的竞态**

| # | 问题 | 修法 |
| --- | --- | --- |
| F7 | 基线指纹若在**线程内**首次取样，则 `spawn` 返回后、线程首次取样前的文件变化会被当成「本来就是那样」而**永久漏报** | 基线指纹在**起线程之前**建立并 move 进闭包；测试以 5s 超时暴露过该问题 |

> **验证受阻说明**：`crates/mock` 当前处于编译不过的状态（你正在写的 `mock_view.rs`），而 `workbench` 依赖 `mock`，因此本次 `view.rs` / `project_host.rs` 的接线**只做了人工核对（签名、作用域、字段类型）与编译器无关的验证**，尚未经过类型检查。详见下方「阻塞项」。

### 2026-09-15 — Phase 0 第二批：索引表 + 索引同步器 + 快照链路闭合

**已完成并验证**（`cargo check --workspace --all-targets` 零告警；`rds-insight` **85 项测试全绿**，基线 53 + 新增 32）

| 项 | 内容 | 落点 |
| --- | --- | --- |
| 0.5 | 索引表迁移：`insight_rule_index`（含 `enabled` / `checksum` / `load_status` / `load_error`），global 与 project 两库同构 | `engine/migrations/global/024_insight_rule_index.sql`、`project_meta/019_insight_rule_index.sql` |
| 0.5 | 索引扫描器 `scan_scope_dir`：读磁盘 → SHA256 + 试解析 → 索引行（**含解析失败的文件**，用文件名兜底 id 并记录错误原文） | `insight/src/service/indexer.rs` |
| 0.5 | 索引合并 `plan_index`（纯函数）：磁盘为准 + 启停以用户为准 + 内置抑制记录保留 + 文件删失转 `missing` | 同上 |
| 0.5 | 索引表读写 `RuleIndexStore`：`load` / `replace`（单事务整体替换）/ `set_enabled`（唯一用户写入口）/ `disabled_ids` | 同上 |
| 0.5 | 同步编排 `sync_project_rules`：扫描 → 合并 → 写库 → `apply_disabled_rules` → 注册表缓存失效 | 同上 |
| 0.5 | **禁用真正生效**：`apply_disabled_rules` 推入同步可读缓存，`build_registry` 在**覆盖之后**摘除被禁规则（与它来自哪一层无关），并清 `sources` 以免界面显示“存在但用不了”的规则 | `insight/src/lib.rs`、`rule_registry.rs`（`remove_rules`） |
| 0.5 | 规则解析提为自由函数 `parse_rule_toml`（注册表与索引器共用；索引器必须能解析“坏文件”） | `insight/src/rule_registry.rs` |
| 0.7 | 快照链路**装配点** `ProjectInsightStores`：`from_project_db`（复用已打开的项目库，推荐）/ `open`（只有项目根时的便捷入口）/ `save_column_snapshot`（正文 + 元数据**双写** + `parent_version_id` 版本链） | `insight/src/store.rs` |
| 0.7 | 校验和算法单一来源：`engine::persistence::insight_store::snapshot_checksum` 公开，避免第三份 `sha256_hex` | `engine/src/persistence/insight_store.rs` |
| 依赖 | `insight` 重新引入 `rusqlite`（索引存储真的用到了）与 `sha2`（规则文件哈希）——先前 §2-0.5 删掉是因为当时零使用点 | `insight/Cargo.toml` |

**本轮发现的实际缺陷（已修）**

| # | 发现 | 影响 | 处置 |
| --- | --- | --- | --- |
| F5 | `get_latest_meta` / `get_latest_snapshot` / 两处 `get_history` 均为 `ORDER BY created_at DESC`，而 `CURRENT_TIMESTAMP` **只有秒级精度**——同一秒内保存两次时「最新版本」返回任意一条 | 高：版本链会挂错父版本，历史对比比错对象 | ✅ 四处均加 `, rowid DESC` 作确定性兜底 |
| F6 | `get_history` 把 `created_at`（TIMESTAMP）直接读成 `String` → 行级读取报错，而错误被 `.filter_map(|r| r.ok())` **静默吞掉** → 历史列表**恒为空**（phase 5 的“历史版本”会是一个永远空的列表） | 高：功能看似实现、实际恒空 | ✅ SQL 侧 `CAST(created_at AS VARCHAR)`；两处 `filter_map(r.ok())` 改为**向上抛错**（静默少行比报错难查得多） |

**既有问题（非本轮引入，本轮未触碰）**：`crates/engine/src/sql/{split.rs,highlight.rs}` 共 3 个测试失败（未跟踪的新文件，属 editor Phase 0 在制品）；`ui_contract::view_layer_has_no_raw_size_literals` 失败于 `panels/` 裸 `px(`。

**未完成（Phase 0 最后一项）**：0.2 边界归位（4 类文件搬 crate）。

**阻塞项（非本模块）**：`crates/mock` 编译失败（`mock_view.rs`：`IconName` 未引入、`Locale` 缺 `PartialEq`、`Window::open_dialog/close_dialog` 不存在），而 `workbench` 依赖 `mock` → **任何涉及 workbench 的改动（包括 0.2 的一一）都无法做类型检查**。修复后方可恢复全量验证。

### 2026-09-15 — Phase 0 第一批：§2 缺陷修复 + 作用域模型 + 注册表按项目缓存

**已完成并验证**（`cargo check --workspace --all-targets` 零告警；`rds-insight` 71 项测试全绿，基线 53 + 新增 18）

| 项 | 内容 | 落点 |
| --- | --- | --- |
| §2-0.1 | `by_category` 索引**删除**，`list_by_category` 改为从 `rules` 实时派生——消除覆盖时的「重复项」与「一规则现身两个分类」两类不一致 | `insight/src/rule_registry.rs` |
| §2-0.2 | `get_project_rules_dir` 改用 engine 权威常量 `connection_org_store::RS_META_DIR_NAME`，不再硬编码 `.RSmeta`；新增 `RULES_DIR_NAME` 与 `get_global_rules_dir` | 同上 |
| §2-0.3 | `get_or_create_duckdb` 注释改为真实语义（**单例**而非 round-robin 连接池，临时表进程内全局可见） | `insight/src/insight_engine.rs` |
| §2-0.4 | 并发受限文案改用户可读 `洞察分析任务过多，请稍候重试`（常量 `ERR_TOO_MANY_CONCURRENT`）；注释说明**为何刻意快速失败**（同步函数内无法 await，阻塞会卡住 UI 线程） | 同上 |
| §2-0.5 | 删除零使用依赖 `rusqlite` / `once_cell`（后者已被 `std::sync::OnceLock` 取代） | `insight/Cargo.toml` |
| 0.3 | 内部接缝开放：`get_column_stats_internal` / `get_column_sample_internal` / `get_column_histogram_internal` 提 `pub`；新增 `get_column_insight_full_on(registry, conn, ...)`（在调用方已持有的连接上计算，避免 `Mutex` 重复加锁与重复争抢并发额度） | `insight/src/insight_engine.rs` |
| 0.4 | `RuleScope`（`Builtin` / `Global` / `Project`）+ `RuleSource` + `RuleLoadFailure`；注册表记录每条规则的**实际来源**与**解析失败列表**；`load_builtin` / `load_from_dir(dir, scope)` | `insight/src/rule.rs`、`rule_registry.rs` |
| 0.4 | 注册表**按项目根缓存**：`registry_for` / `with_rules` / `reload_insight_rules` / `clear_registry_cache` / `builtin_registry`；移除进程单例 `GLOBAL_REGISTRY` 与 `load_user_rules` | `insight/src/lib.rs` |
| 0.4 | 规则集贯穿分析链路：`get_column_insight_full(_on)` / `get_column_insights` / `get_column_stats_internal` / `execute_insight_rule` / `list_insight_rules` / `list_rules_for_column` 均要求显式传入 `&RuleRegistry`（**基础统计本身由 TOML 规则驱动**，不能取进程级全局） | `insight/src/insight_engine.rs` |
| 0.4 | 门面适配：`ResultService` 相关方法加 `project_root`，统一走 `insight::with_rules`；整表评估改为**取一次规则集**后串行逐列（不再逐列加读锁），单列失败改为记日志而非静默跳过 | `workbench/src/services/{result_service,persistence_service}.rs` |
| 0.4 | 新增 16 号命令等价物：`ResultService::reload_insight_rules`（规则热加载的兜底入口） | `workbench/src/services/result_service.rs` |
| 0.8 | 三个空占位文件接入 `lib.rs` 并在文件头写清 Phase 1 规划内容（不再「文件在此但不参与编译」） | `insight/src/{commands,model,insight_view}.rs` + `lib.rs` |

**本轮发现的实际缺陷（已修 / 待决策）**

| # | 发现 | 影响 | 处置 |
| --- | --- | --- | --- |
| F1 | `insight-rules/table/table-quality-overview.rule.toml` 把 `result_type` 写在 `[meta]` 而非 `[query]`；`RuleMeta` 是 `deny_unknown_fields`，导致**该文件解析失败被静默跳过** → 文档与 `BUILTIN_RULE_COUNT` 都写 18 条，**实际只有 17 条生效**。v1 同病（文件字节一致） | 高：定量核对的口径错了 | ✅ 已修（并把 `builtin = true` 补齐）；新增 `test_builtin_count_matches_constant` 守住常量与实载数一致 |
| F2 | `crates/engine/insight-rules/` 是 `crates/insight/insight-rules/` 的**逐字节重复副本**（首提交带入），**全仓无任何代码引用**（engine 的 `include_dir!` 只指向自己的 `migrations/`） | 中：后来者可能改错副本 | ⬜ **待你确认删除**（未自行动手） |
| F3 | `table-quality-overview` 规则的 SQL 引用表 `insight_column_stats`，该表**在迁移与代码中都不存在**（只有 `insight_column_snapshots`）→ 即使解析修复，执行仍会报「表不存在」 | 中：该规则不可执行 | ⬜ **待决策**：建表 / 改 SQL / 下线该规则 |
| F4 | `ui_contract::view_layer_has_no_raw_size_literals` 失败：`panels/` 含裸 `px(` | — | ⬜ **非本轮引入**：HEAD 版本已有裸 `px(`（该测试在 HEAD 即失败），你未提交的改动又新增数处；本轮未触碰该文件 |

**未开始（Phase 0 剩余）**：0.2 边界归位（4 类文件搬 crate）、0.5 索引表与 `RuleIndexer`、0.6 目录监听热加载、0.7 快照持久化链路闭合。

### 2026-09-15 — 方案定稿（含规则作用域与索引表）

尚无代码改动。范围 = M8 全模块。本轮新增（相较 v1 行为蓝本）：

| 项 | 内容 |
| --- | --- |
| 规则作用域 | 由 v1 的**隐式两层**（内置 + 项目）升为**显式三层**（+ 用户全局），`RuleScope` 枚举化 |
| 规则管理 | 新增索引表 `insight_rule_index`（global / project 各一份）+ `RuleIndexer` 同步器：可枚举、可启停、校验错误可见、checksum 增量热加载 |
| 热加载 | 由「UI 按钮触发」改为「目录监听 + 按钮兜底」 |
| 边界归位 | `insight_types` / `insight_store` / `insight_meta_store` / `detect_extremes` 由 `engine` 迁入 `insight`（见 Phase 0） |
| 不迁移项 | 多列分析的 v1 实现（`availableColumns` 恒空，功能不可达）、`autoOpenVisualization` 死标志、`pendingVisualizationRequest` 半条链路（消费者 `DockviewLayout.vue` 在 v1 已不存在） |

## 1. 现状结论（盘点摘要）

> **口径注记（2026-10-25）**：本节是 2026-09 v1 → v2 迁移期的历史盘点快照，其中「16 条规则」「QualityScoreCard 四维评分重接」等表述为当时口径；当前内置规则 **18 条**（列 9 · 多列 6 · 表 3），表 / 列画像的四维评分卡与五档等级已随去评级化撤除（见 §0 2026-10-25 条），本节历史处置记录不回改。

### 1.1 后端（已迁移，质量高）

| 层 | 状态 |
| --- | --- |
| 规则资产（`crates/insight/insight-rules/`，16 条 TOML） | ✅ 与 v1 字节级一致；`include_dir!` 编译期嵌入。**注：其中 1 条因字段位置写错被静默跳过（见 §0 F1，已修）** |
| 规则引擎（`rule_types` / `rule_registry` / `rule_executor`） | ✅ 已迁移；`by_category` 覆盖缺陷**已修**（§0 0.1）；已升级为三层作用域 + 来源与失败记录（§0 0.4） |
| 分析服务（`insight_engine` / `quality_scorer` / `table_profile_service` / `schema_analyzer`） | ✅ 已迁移；53 单测与 v1 **逐个对齐** |
| 快照存储 | ✅ 已迁移；**但全仓无 `::new()` 构造点** → 链路悬空（**已于 0.7 闭合**） |
| 领域类型 | ✅ 已迁移（**归属已于 0.2 纠正**：现位于 `insight/src/model/types.rs`） |
| SQL 迁移（`002_insight_storage` / `008_insight_snapshots`） | ✅ 已随迁移目录迁入（`insight_table_reports` / `insight_schema_reports` 为预留） |
| 服务门面（`workbench/services/{result,persistence}_service.rs`） | ⚠️ 已迁移，**归属错位**（业务服务在壳层，待 0.2 处理）；16 个 v1 命令的对接口径**已全部备齐**（含本轮补上的 `reload_insight_rules`） |
| `get_schema_insight` 等价物 | ❌ 缺：`SchemaAnalyzer::analyze` 是唯一入口且全仓零调用（Phase 4） |
| `reload_insight_rules` 等价物 | ✅ 已补：`ResultService::reload_insight_rules`（兜底入口；常规热加载走 0.6 目录监听） |
| 用户规则加载 | ✅ 已通：`registry_for(project_root)` 首次访问时自动组装三层，不再依赖调用方手动 reload |

### 1.2 前端（V1 蓝本已盘点，v2 为零）

v1 有 7 个 Vue 组件（约 2188 行）+ `insight-store.ts`（607 行，23 个 action）。**v2 目前只有 `RightSidebarPanel::render_insight_placeholder` 的三行占位文字**。

关键：v1 蓝本需**分级对待**——并非全部照搬：

| v1 功能 | 是否真正可用 | v2 处置 |
| --- | --- | --- |
| `ColumnInsightsPanel`（轻量列统计） | ✅ 已挂载，可用 | **照搬语义** |
| `InsightStatsSection`（基础统计 / 分布 / 质量建议 / 样本） | ✅ 经上者间接挂载 | **照搬** |
| `QualityScoreCard`（四维评分） | ⚠️ 组件在，但 `qualityScore` 恒 null（`loadQualityScore` 无调用方） | **重接**（评分算法本身已在后端就绪） |
| `TableProfileView`（表探查） | ✅ 可用 | **照搬** |
| `SchemaInsightPanel`（Schema 健康报告） | ✅ 可用 | **照搬** |
| `InsightHistoryTab`（历史 + diff） | ⚠️ 可加载历史，但**无保存入口**（`saveCurrentInsight` 无调用方） | **重接**（先补保存） |
| `MultiColumnView`（多列分析） | ❌ **从未跑通**：`availableColumns` 从未赋值、`multiColumnRules` 恒空、`canExecute` 恒 false | **重新设计**（决策 #7） |
| `BottomInsightPanel`（底部容器） | ✅ 已挂载 | v2 改为右 Dock 单面板（见原型 §2） |
| `filterByValue` | ❌ 语义错误（把「值」当「列名」传） | **删除**，改「按值筛选结果集」另立（属 M5） |
| `autoOpenVisualization` / `pendingVisualizationRequest` | ❌ 死标志 + 半链路 | **不迁**（图表可视化属 M6/M5，洞察只出 `RenderHint`） |

### 1.3 关键缺口

① 边界归位（4 个文件搬 crate）；② 规则作用域与索引表；③ 用户规则加载与热加载接线；④ 快照存储构造点；⑤ 洞察视图（右 Dock）；⑥ 规则管理视图；⑦ 多列分析重新设计；⑧ Schema 洞察门面。
**可复用**：全部算法与规则资产开箱可用；v1 三个可用面板的布局语义可直接参照。

## 2. Phase 0 前置修复（实证缺陷，与功能解耦）

> **状态：五项均已在 Phase 0 第一批修复**（2026-09-15，见 §0）。下表保留为缺陷记述与修复口径。

这五项是**读源码得到的既有缺陷**，先修可避免后续在错误地基上叠加。

| # | 位置 | 缺陷 | 修法 |
| --- | --- | --- | --- |
| 0.1 | `insight/src/rule_registry.rs:72-77` | `by_category` **只增不减**：同名规则覆盖时（a）同分类 → 列表返回**重复项**；（b）换分类 → 规则**同时出现在两个分类**。`seen_ids` 只在单次扫描内去重，跨「内置 → 用户」无效 | 改 `by_category` 为**从 `rules` 实时派生**（消除整类不一致；18–30 条规模无性能问题）；或 `insert` 前按旧 category `retain` 掉本 id |
| 0.2 | `insight/src/rule_registry.rs:185` | `get_project_rules_dir` 硬编码 `.RSmeta`，未复用权威常量 | 改为 `project::store::RS_META_DIR_NAME`（或 `engine::persistence::connection_org_store::RS_META_DIR_NAME`，取现有单一来源） |
| 0.3 | `insight/src/insight_engine.rs:39-43` | 文档注释描述 **round-robin 连接池**，实现是 `DuckDBManager` **单例** `Arc<Mutex<Connection>>`（`duckdb/manager.rs:80-87`）——注释为 v1 连接池时代遗留、被 1:1 迁移带入 | 改写注释为真实语义（单例 + 全局串行化），删「跨连接临时表不可见」的误导段落 |
| 0.4 | `insight_engine.rs` 各公开函数的 `try_acquire()` | 并发上限 4 且**快速失败**；v1 的错误文案 `"Too many concurrent insight operations, please retry"` 面向开发者，已改为用户可读的 `ERR_TOO_MANY_CONCURRENT`（「洞察分析任务过多，请稍候重试」，已 `pub` 供面板原样展示）；保留 try 不改成排队，面板按「并发受限」设计加载态（见原型 §4） |
| 0.5 | `crates/insight/Cargo.toml` | `rusqlite`、`once_cell` **零使用**（`once_cell` 已被 `std::sync::OnceLock` 取代） | 删除两行依赖 |

## 3. 目标 crate 边界（**Phase 0 / 0.2 已完成**）

```
workbench ──► insight ──► engine ──► shared
   │              │           ▲
   └──────────────┴───────────┘
（workbench 只保留 SQL 结果集服务与监听接线；洞察服务/仓库/类型全归 insight）
```

| 原位置 | 实际迁移目标 | 理由 |
| --- | --- | --- |
| `engine/persistence/insight_types.rs` | `insight/src/model/types.rs` | 16 个领域类型（`ColumnInsightFull` / `QualityScore` / `TableProfile` / `TableQuality` …）是洞察领域词汇，不属数据层 |
| `engine/persistence/insight_store.rs` | `insight/src/store/body.rs` | 洞察快照正文的领域持久化；`ProjectDuckdbConnection` 仍来自 engine |
| `engine/persistence/insight_meta_store.rs` | `insight/src/store/meta.rs` | 同上（元数据 + 版本链） |
| `engine/services/duckdb_service.rs::detect_extremes` | `insight/src/insight_engine.rs` | 唯一调用方是 insight，且返回洞察类型（进度偏差） |
| `workbench/services/persistence_service.rs`（271 行） | `insight/src/service/persistence.rs` | 该文件 100% 是洞察快照回写，借用「工作台持久化」之名名不副实 |
| `workbench/services/result_service.rs` 的洞察转发 | `insight/src/service/mod.rs`（`InsightService`） | 结果集自身的方法（`re_execute_with_filter` / `execute_duckdb_analysis` / `save_cell_update` / `export_result` / 临时表）留在 workbench |

> 与初稿的差异：初稿拟将 `insight_store.rs` 拆为 `column_store` / `table_store` / `schema_store` 三个文件。实际**按原文件整体搬迁**（`body.rs`）——本轮目标是**边界归位**，拆分属内部重构，混在一起会让 diff 难审。

> **过渡期口径**：其余 Feature crate 的 `*_view.rs` 目前多为占位或已删除，视图大多暂收在 `workbench/panels/`。本模块的视图归属见 §3.1——**该决策尚未拍板**。

### 3.1 视图归属：两套相反的在用先例（**2026-09-16 定案：方案 A**）

| 先例 | 做法 | 证据 |
| --- | --- | --- |
| `project`（唯一入 crate 者） | **视图与 model / service 同 crate**：`crates/project/src/ui.rs` + `src/ui/`，crate **依赖 gpui-kit**，宿主依赖经 `ProjectUiHost` 注入（重绘桥 / 编辑区桥 / 排序持久化 / 打开后刷新）；workbench 侧只剩 `components/project_host.rs` 桥接 | `crates/project/README.md` §「视图与 model / service 同 crate」；`project-dev-plan.md` §0「A3」（2026-09-11） |
| `scratchpad`（刚完成反向清理） | **视图留在 workbench**：删除 `src/{commands,model,scratchpad_view}.rs`，crate **不依赖 gpui**，只保留 `models/state/store/trash` | `crates/scratchpad/README.md`："依赖方向：`scratchpad → shared`（视图层在 `workbench`，本 crate 不依赖 gpui）" |

依赖现状：**8 个 Feature crate 中仅 `project` 依赖 gpui-kit**（`scratchpad` / `mock` / `database` / `analytics_resource` / `connection` / `plugin` / `insight` 均不依赖）。`editor/README.md` §7 亦把「是否独立 crate / 视图归属」列为**待你拍板项**——即团队尚未形成统一口径。

| 方案 | 做法 | 优点 | 代价 |
| --- | --- | --- | --- |
| **A. 视图入 insight**（本方案默认） | `insight/src/insight_view.rs` 等自带视图；`insight` 的 `Cargo.toml` 加 `gpui-kit`；`workbench` 只留 `RightSidebarPanel` 装配 | 对齐 `overview.md` §「Feature 可以直接依赖 gpui-kit」与 GPUI-kit 官方指南；`project` 已跑通此路（含宿主桥 `ProjectUiHost` 的成熟范式）；面板状态与域模型同 crate，无需跨 crate 传视图模型 | `insight` 新增 gpui 依赖；需自建宿主桥（参照 `ProjectUiHost`）；与 7 个未迁移 crate 暂时分叉 |
| **B. 视图留 workbench** | 面板内容写在 `workbench/panels/`（如现状）；`insight` 保持纯后端（`insight → engine → shared`） | 与 `scratchpad` 刚确立的口径一致；crate 纯净、编译快 | `panels/` 继续膨胀（现已 8600+ 行）；面板状态与域模型跨 crate；与 `overview.md` 目标架构相背 |

**影响面**（拍板后需同步修改）：`crates/insight/Cargo.toml`（gpui-kit）、`crates/insight/src/lib.rs`（模块声明）、`crates/workbench/src/panels/`（`RightSidebarPanel` 是渲染内容还是仅装配）、`crates/workbench_shell/src/ui.rs`（尺寸常量放哪边）。

> 本文其余部分按 **方案 A** 书写（文件路径与落点均指向 `crates/insight/src/*_view.rs`）；若改选 B，只需把视图文件落点改为 `workbench/panels/`，其余设计（语义 / 布局 / 交互 / 作用域 / 索引表）不受影响。

## 4. 规则作用域与索引（本轮核心设计）

### 4.1 三层作用域

| 层 | 存储位置 | 作用域 | 可写 | 优先级 |
| --- | --- | --- | --- | --- |
| `Builtin` | `crates/insight/insight-rules/`（`include_dir!` 编译期嵌入，18 条：列 9 · 多列 6 · 表 3） | 所有项目 | ❌ | 最低 |
| `Global` | `{data_dir}/RdataStation/system/insight-rules/` | 所有项目 | ✅ | 中 |
| `Project` | `{项目}/.RSmeta/insight-rules/` | 当前项目 | ✅ | 最高 |

- 加载顺序 `Builtin → Global → Project`，**同名 `meta.id` 后者整体覆盖前者**（沿用 v1 语义，不加前缀、不做字段级合并）。
- `Global` 层为 v2 新增：解决 v1「跨项目复用规则只能手动复制文件」的问题。
- 解析失败**不影响其他规则**：该条标记 `invalid` 并记录原文错误，其余照常加载（v1 已是此语义，见 `rule_registry.rs:80-82`）。

枚举化：

```rust
// crates/insight/src/rule.rs
pub enum RuleScope { Builtin, Global, Project }
```

### 4.2 索引表（正文不入库）

```sql
-- crates/engine/migrations/global/024_insight_rule_index.sql   （Global 层）
-- crates/engine/migrations/project_meta/019_insight_rule_index.sql（Project 层；同构）
CREATE TABLE IF NOT EXISTS insight_rule_index (
    rule_id      TEXT NOT NULL,               -- meta.id
    scope        TEXT NOT NULL CHECK (scope IN ('global','project')),
    category     TEXT NOT NULL,               -- column / multi / table / quality
    name         TEXT NOT NULL,
    version      TEXT NOT NULL,
    source_path  TEXT NOT NULL,               -- 相对项目根 / 相对系统目录，便于项目迁移
    checksum     TEXT NOT NULL,               -- 规则正文 SHA256（增量热加载判据）
    enabled      INTEGER NOT NULL DEFAULT 1,  -- ★ 可禁用；内置规则靠抑制记录
    load_status  TEXT NOT NULL CHECK (load_status IN ('ok','invalid','missing')),
    load_error   TEXT,                        -- TOML 解析错误原文（UI 直接展示）
    loaded_at    TIMESTAMP DEFAULT CURRENT_TIMESTAMP,
    PRIMARY KEY (scope, rule_id)
);

CREATE INDEX IF NOT EXISTS idx_iri_category ON insight_rule_index(category);
CREATE INDEX IF NOT EXISTS idx_iri_status ON insight_rule_index(load_status);
```

设计要点：

1. **`enabled` 是这张表的最大价值**：内置规则不入库，但允许在**项目库**写一条 `rule_id` = 内置 id、`enabled = 0` 的**抑制记录**——用户终于能在 UI 里关掉一条内置规则，而 v1 只能伪造一个同名覆盖文件（且 `deny_unknown_fields` 要求逐字段照抄）。
2. **`checksum` 驱动增量热加载**：与 `store::body` 的快照 checksum 同一思路；文件未变则不重解析。
3. **`load_error` 让严格 schema 变得可用**：`RuleFile` 全套 `#[serde(deny_unknown_fields)]`（早失败优于静默错，保留），但失败必须**有出口**——入库后 UI 可直接显示「第 3 行多了个 `outputs` 字段」。
4. **物理落两库**：与 `id_prefix`（`G_`/`P_`/`GP_`）的双库约定一致；不采用 `analytics_resources` 那种「单表 + scope 判别列」的做法（那会让项目库里躺着全局数据）。`Builtin` 层不入库（编译期已知，由内存快照参与合并）。
5. **预留**：`insight_table_reports` / `insight_schema_reports` 两张表在 Phase 4 前保持空闲，代码与文档均需标注 `// 预留（Phase 4）`。

同步器（`insight/src/service/indexer.rs`）：

```
扫描三层目录 → 逐文件算 checksum → 与索引对比
  新增 / 变更 / 消失 三类差异
  → 重解析失败 → load_status='invalid' + load_error
  → 写回索引（Global 层写 global 库，Project 层写项目库）
  → 产出内存快照 → 装配 RuleRegistry
```

### 4.3 注册表生命周期（消除「调用方义务」）

v1/v2 现状：`GLOBAL_REGISTRY: OnceLock<RwLock<RuleRegistry>>` 是**进程单例**，而规则目录是**项目级**——「切项目要 reload」靠调用方手动维持（v1 在 `project_commands.rs` 两处手动调用，v2 直接漏了）。

v2 改为：

```rust
// 按项目根缓存，而非进程单例
pub fn registry_for(project_root: Option<&Path>) -> Arc<RwLock<RuleRegistry>>;
```

- 一实例一项目（`project_session.rs`）下并发复杂度极低；项目切换时旧条目自然淘汰。
- 热加载：`watch_dir` 监听 Project 层目录（`app/src/main.rs` 已有 `ThemeRegistry::watch_dir` 同款用法）；Global 层目录应用启动时监听一次。
- UI 保留一个「重新加载规则」动作作为兜底与排障入口（不再是唯一入口）。

## 5. 阶段划分

### Phase 0 — 地基（无 UI，可独立验收）

| # | 任务 | 落点 |
| --- | --- | --- |
| 0.1 | §2 的五项前置修复 | `insight/src/rule_registry.rs`、`insight_engine.rs`、`Cargo.toml` |
| 0.2 | 边界归位：4 类文件搬入 `insight`（§3 表） | `insight/src/{model/types.rs, store/, engine/stats.rs, service/}` |
| 0.3 | 开放内部接缝：`get_column_stats_internal` / `get_column_sample_internal` / `get_column_histogram_internal` 提 `pub`（现有 10 个单测已走这条路径，仅缺公开） | `insight/src/insight_engine.rs` |
| 0.4 | `RuleScope` 三层 + 用户全局目录 + `registry_for(project_root)` 缓存 | `insight/src/{rule.rs, lib.rs, rule_registry.rs}` |
| 0.5 | 索引表迁移（global 024 / project_meta 019）+ `RuleIndexer` 同步器 | `engine/migrations/`、`insight/src/service/indexer.rs` |
| 0.6 | 热加载：Project / Global 目录 `watch_dir` + 兜底 Action | `insight/src/service/watcher.rs`、`app/src/main.rs` |
| 0.7 | 快照持久化链路闭合：项目打开时装配 `InsightStorage` / `InsightMetaStore` | `insight/src/store/mod.rs`、`workbench/src/services/workspace_loader.rs` |
| 0.8 | 残留占位文件处置：`insight/src/{commands,model,rule,insight_view}.rs` 在 `lib.rs` 声明 `mod`（与 `database/src/lib.rs:12` 一致），避免「文件在此但不参与编译」 | `insight/src/lib.rs` |

**验收**：`cargo test -p rds-insight` 全绿且新增作用域 / 索引 / 同步器单测；`cargo check --workspace --all-targets` 零告警。

### Phase 1 — 列画像（最小可用洞察）

| # | 任务 | 落点 |
| --- | --- | --- |
| 1.1 | `InsightService::profile_column(temp_table, column)` 编排（含加载态与并发语义） | `insight/src/service/mod.rs` |
| 1.2 | 视图模型（`InsightPanelState` / `SelectedTarget` / `PanelTab`） | `insight/src/model.rs` |
| 1.3 | 右 Dock 洞察面板骨架：头部（目标名 + 类型徽标 + 动作）/ 四态（空 / 加载 / 错误 / 数据）/ Tab 条 | `insight/src/insight_view.rs` |
| 1.4 | 列画像四区：基础统计 / 数据分布 / 数据质量 / 样本数据（含类型分派：Numeric / Text / DateTime / Boolean / Unknown） | 同上 |
| 1.5 | 入口接线：结果表列头右键「洞察此列」；左侧导航树表右键「查看统计」 | `workbench/src/panels/`（只发命令） |
| 1.6 | Action 与快捷键：`OpenInsight`（已有 Quick Open 项）/ `InsightRefresh` | `insight/src/commands.rs`、`app/src/main.rs` |

**验收**：从结果表右键到列画像出数全链路可走；空态 / 加载 / 错误三态可复现。

### Phase 2 — 规则管理（质量评分卡已于 2026-10-25 去评级化撤除，见 §0 2026-10-25 条）

| # | 任务 | 落点 | 状态 |
| --- | --- | --- | --- |
| 2.1 | ~~质量评分卡：总分 + 等级取色（85 / 70 / 50 / 30 四档）+ 四维进度条（权重 .35 / .25 / .20 / .20）~~ | `insight/src/{quality_scorer,model,insight_view,ui}.rs` | **已撤除（2026-10-25，方案 A）**：表 / 列画像不再出总分与等级；旧领域函数 `compute_column_quality` / `compute_table_quality` / `Grade` 阈值仅保留给历史快照只读兼容与 Schema 结构健康分独立域，生产画像链路不调用 |
| 2.2 | 表级评估：「评估全表」→ 逐列事实明细 + 检查器四态命中（`finish_evaluation().with_checker(...)`）+ 逐步进度（避免撞并发上限） | `insight/src/service/mod.rs`、`jobs.rs` | ✅ Phase 3 一批（入口在表探查上）；2026-10-25 由旧 `TableQuality` 加权聚合改为检查器事实口径 |
| 2.3 | 规则管理视图：三层分组列表 + 启停开关 + 校验错误行 + 打开规则文件 | `insight/src/rule_view.rs`（新文件） | ✅ 第二批 |
| 2.4 | 用户全局规则目录的创建与管理（首次写入时建目录） | `insight/src/service/indexer.rs` | ✅ 第二批 |

**验收**：可禁用一条内置规则并验证其不再出现在适用规则列表；故意写坏一个 TOML 能看见错误原文。

### Phase 3 — 表探查与多列分析

| # | 任务 | 落点 | 状态 |
| --- | --- | --- | --- |
| 3.1 | 表探查视图：列元数据表（序号 / 列名 + PK 角标 / 类型 / 可空 / 缺失率事实列，未统计中性「—」）+ 行数 + 评估入口 | `insight/src/insight_view.rs` | ✅ Phase 3 一批；2026-10-25 旧「质量分」列改为缺失率事实列（去评级化） |
| 3.2 | 多列分析**重新设计**：列清单来源改为「当前结果集 / DuckDB 临时表的真实列元数据」（v1 的 `availableColumns` 恒空是该项从未跑通的根因） | `insight/src/service/mod.rs` | ✅ Phase 3 二/三批 |
| 3.3 | 规则选择与结果渲染：单值 KV / `result_type = "list"` 表格 | `insight/src/insight_view.rs` | ✅ Phase 3 三批 |
| 3.4 | 表探查 → 列画像下钻（点列名） | 同上 | ✅ Phase 3 一批 |

### Phase 4 — Schema 洞察报告

| # | 任务 | 落点 |
| --- | --- | --- |
| 4.1 | `get_schema_insight` 门面（补上唯一缺失的命令等价物） | `insight/src/service/mod.rs` | ✅ Phase 4 一批 |
| 4.2 | 报告视图：健康评分条 + 四个折叠区（外键候选 / 类型不一致 / 孤立表 / 冗余列），置信度与严重度分级取色 | `insight/src/schema_view.rs`（新文件） | ✅ Phase 4 一批 |
| 4.3 | 导出 JSON / Markdown | 同上 | ✅ 一批（函数）+ **收尾（D60）**：面板侧编码 + 宿主选路径写文件 + 状态栏回执 |
| 4.4 | 下钻联动：类型不一致的受影响表 → 表探查 | 同上 | ✅ 一批（事件）+ **收尾（D60）**：宿主走源取样（不建临时表） |
| 4.5 | **入口**：导航树「结构洞察」→ `InsightTarget::Schema` | `database/src/nav_view.rs` + `workbench/src/components/nav_host.rs` | ✅ 收口（二）：表 / 视图 → 所在 schema、schema 节点 → 自己；实现映射见架构 §10 |

### Phase 5 — 快照历史与版本对比

| # | 任务 | 落点 | 状态 |
| --- | --- | --- | --- |
| 5.1 | 保存快照入口（含 `entity_source`：conn / db / schema / table） | `insight/src/insight_view.rs` | ✅ 一批（`entity_source` 现写 `temp_table=…`：面板手里只有临时表，就如实写） |
| 5.2 | 历史列表（`created_at` + 类型 + 版本链）+ 版本详情 | 同上 | ✅ 二批（另加短版本号与分页提示） |
| 5.3 | 版本对比面板：差异字段与 `old → new (+Δ)` 摘要；颜色分增 / 减 / 不变**三态**（v1 定义了 `.val-same` 却从未使用，此处修正） | 同上 | ✅ 二批（另加「变了但算不出数值」一档，方向用箭头而不用颜色暗示好坏） |
| 5.4 | 存储用量（后端真实统计，**不用 v1 的 `history.length * 2` 前端估算**）+ 清理（默认 30 天，需确认） | 同上 | ✅ 用量（一批）· ✅ 清理（三批：确认框 + 回执 + 成对删；**天数固定 30 天，D56**） |

### Phase 6（候选，不在本期）

类型覆盖补齐（BLOB / 全 NULL 列 P0，JSON 列基础统计 P1，ARRAY 元素分布 P2）、异常检测（IQR + Z-Score）、时序分析、规则数量扩充（18 → 30+）、报告导出（PDF / HTML）、洞察结果缓存。均见 v1 `design.md` §十二 路线图，**v1 未实现，v2 不承诺**。质量评分权重可配置项随去评级化移出范围（本模块不再做质量评分）。

## 6. 测试场景清单

| # | 场景 | 层级 |
| --- | --- | --- |
| T1 | 三层作用域加载顺序与同名覆盖（Project 覆盖 Global 覆盖 Builtin） | 单测 |
| T2 | `by_category` 派生正确：同名同分类不重复、换分类不串（回归 §2-0.1） | 单测 |
| T3 | 索引同步器三类差异（新增 / 变更 / 消失）+ checksum 未变不重解析 | 单测 |
| T4 | 非法 TOML：`load_status = invalid` + `load_error` 落库，且**不影响其他规则** | 单测 |
| T5 | 禁用内置规则：抑制记录生效，`rules_for_column_type` 不再返回该 id | 单测 |
| T6 | `registry_for(project_root)` 缓存与项目切换（同根同实例、异根异实例） | 单测 |
| T7 | 列画像五类型分派（Numeric / Text / DateTime / Boolean / 全 NULL → Unknown） | 单测（现有 10 项扩充） |
| T8 | ~~质量评分四维权重与等级边界（85 / 70 / 50 / 30）~~ | 已随去评级化移除（2026-10-25）；旧阈值边界单测仅作为 `quality_scorer` 领域兼容函数保留，生产画像链路不调用 |
| T9 | 快照保存 → 历史 → 版本详情 → 对比（版本链 `parent_version_id`） | 集成 |
| T10 | `SchemaAnalyzer` 健康分与四类检测（现有 16 项） | 单测 |
| T11 | 并发超限时的 UI 语义（排队或可读错误，不出现英文重试文案） | 集成 |
| T12 | 契约：洞察视图零裸色 / 零裸 `px(` | `cargo test -p rds-workbench --test ui_contract` + `cargo test -p rds-insight --test ui_contract`（insight 自有守卫：常量契约 / 裸 px / 裸色 / 清单登记） |
| T13 | 空态 / 加载 / 错误三态渲染（无数据、非表临时表、连接断开） | 窗口测试（参照 `project/src/ui/tests.rs`） |
| T14 | 多列分析：列清单来自真实临时表、规则选择、结果渲染（单值 + list） | 集成 |

## 7. 风险与对策

| # | 风险 | 影响 | 对策 |
| --- | --- | --- | --- |
| R1 | 边界归位（4 类文件跨 crate 搬迁）触碰 `engine` 复用面 | 编译面广 | Phase 0 单独一轮、只搬不改逻辑；`insight_types` 已在 engine 内被 `duckdb_service` / `persistence/mod.rs` 引用，搬迁时同步改导出 |
| R2 | 索引表引入「文件与库不一致」的新失效模式 | 规则显示与实际加载不符 | `source_path` 缺失 → `missing` 状态显式展示；同步器为**唯一写入者**，UI 不直接改表 |
| R3 | 目录监听在 Windows 上的重复触发 / 抖动 | 频繁重载 | 按 checksum 去抖（变更判定不看事件、只看内容 hash） |
| R4 | 并发上限 4 导致「评估全表」批量失败 | 体验差 | 批量走串行 + 进度；`acquire()` 排队而非 try 失败（§2-0.4） |
| R5 | 大表探查耗时（`LIMIT 500` 采样）导致评分失真 | 误判质量 | 原型与 UI 明示「基于 N 行采样」；不做静默全表扫描 |
| R6 | v1 三个可用面板（TableProfile / SchemaInsight / InsightStats）体量不小 | 工期 | 分 Phase 落地，Phase 1 先出「列画像」主干，其余按序 |
| R7 | 视图归属已定案（方案 A）：与 7 个仍在 workbench 的 Feature 面板分叉 | 一致性 / 可维护性 | 已按 A 落地第一支面板作样板（`crates/insight/src/insight_view.rs`）；宿主桥在装配批次落地（参照 `ProjectUiHost`）。分叉以「面板随 crate」为长期口径逐步收敛 |

## 8. 实现位置映射（设计决策 → 代码文件）

| 设计决策 | 代码文件 |
| --- | --- |
| 三层作用域 `RuleScope` | `crates/insight/src/rule.rs` |
| 注册表按项目根缓存 | `crates/insight/src/lib.rs`（`registry_for`） |
| 规则索引表（global / project） | `crates/engine/migrations/global/024_*.sql`、`crates/engine/migrations/project_meta/019_*.sql` |
| 索引同步器（checksum 增量） | `crates/insight/src/service/indexer.rs` |
| 目录监听热加载 | `crates/insight/src/service/watcher.rs`、`crates/app/src/main.rs` |
| 规则管理视图（启停 / 校验错误） | `crates/insight/src/rule_view.rs` |
| 领域类型归位 | `crates/insight/src/model/types.rs`（自 `engine/persistence/insight_types.rs`） |
| 快照存储归位 | `crates/insight/src/store/{column_store.rs,table_store.rs,schema_store.rs,meta_store.rs}` |
| 异常值检测归位 | `crates/insight/src/engine/stats.rs`（自 `engine/services/duckdb_service.rs::detect_extremes`） |
| 洞察服务门面 | `crates/insight/src/service/mod.rs`（自 `workbench/services/{result,persistence}_service.rs` 的洞察部分） |
| 列画像 / 检查器事实 / 表探查 | `crates/insight/src/insight_view.rs`（状态）+ `crates/insight/src/view/{column,table}.rs`（渲染，按 Tab 位移见 §11）；表 / 列画像不含质量总分与等级（去评级化，2026-10-25） |
| Schema 报告与导出 | `crates/insight/src/schema_view.rs`（结构健康分与 `Grade` 为独立域，不与表 / 列画像混用） |
| Action 与快捷键 | `crates/insight/src/commands.rs`、`crates/app/src/main.rs` |
| 右 Dock 装配（仅协议） | `crates/workbench/src/{view.rs,panels/}`（`RightSidebarPanel`） |
| 尺寸常量 | `crates/workbench_shell/src/ui.rs`（新增「洞察（M8）专用尺寸」节） |
| 规则资产 | `crates/insight/insight-rules/`（18 条：列 9 · 多列 6 · 表 3） |
| 协议契约测试 | `crates/workbench/tests/ui_contract.rs` + `crates/insight/tests/ui_contract.rs`（insight 自有守卫：常量契约 / 裸 px / 裸色 / 清单登记） |

## 9. 验证方式

```sh
# 模块回归（洞察 + 引擎持久化）
cargo test -p rds-insight -p rds-engine --lib -j 2

# 全工作区编译守卫
cargo check --workspace --all-targets -j 2

# 契约（零裸色 / 零裸 px）：workbench 外壳守卫 + insight crate 自有守卫
cargo test -p rds-workbench --test ui_contract -j 2
cargo test -p rds-insight --test ui_contract -j 2
```

**真机（四库）**：两个用例都按环境变量自跳过，未设不算失败；**sh / bash 下一律加单引号**
（`D:\…` 的反斜杠会被吃掉 → 驱动在工作目录建空库 → 假通过）。

```sh
export RDS_TEST_MYSQL_URL='mysql://root:root@192.168.3.138:3306/mysql'
export RDS_TEST_PG_URL='postgres://postgres:postgresql@192.168.3.138:5432/postgres'
export RDS_TEST_SQLITE_PATH='D:\FossilT\T.fossil'
export RDS_TEST_DUCKDB_PATH='D:\data\123'

```sh
# 结构洞察：information_schema 方言 + 报告（真库建 rds_probe_schema_*，跑完 DROP）
cargo test -p rds-workbench --test insight_schema_real -j 2 -- --nocapture --test-threads=1

# 源取样 → 列画像 / 表探查（真库建 rds_probe_source_*，跑完 DROP）
cargo test -p rds-workbench --test insight_source_real -j 2 -- --nocapture --test-threads=1
```

`insight_source_real` 里还有一条**扩展源**腿（D59 边界实证）：

```sh
# Oracle 经 community 扩展 oracle_scanner 读进来，同样能洞察（未设则跳过）
export RDS_TEST_ORACLE_URL='oracle://devuser:***@192.168.3.138:1521/XEPDB1'
cargo test -p rds-workbench --test insight_source_real -j 2 -- --nocapture --test-threads=1 extension_provided
```

> `cargo` 命令固定 `-j 2`：并发链接重型 crate 会 OOM（DuckDB 已改动态链接）（见 `project-dev-plan.md` §0 工程配置）。

真机回归矩阵：MySQL / PostgreSQL / SQLite / DuckDB × 列类型（数值 / 文本 / 日期 / 布尔 / 全 NULL）× 明暗主题。

## 10. 未接与预留项（收口清单 · 权威）

> **定位**：本表是「接口状态」的**唯一权威**——哪些东西写好了但**没有入口 / 没有调用者**、哪些是预留、每项的「接 / 删 / 等」建议与量级。架构 §11 的 K 表是**问题视角**（缺陷与取舍），本表是**施工视角**（接口与入口）；两表互相引用，不重复。
> **使用约定**：做完一项 → 在 §0 加一条进度记录 → **从本表删掉该行**（本表只列还没做的）；新增预留接口时同步加行，否则会出现「看起来有、实际没有」的错觉。
> **最近核对**：2026-10-25（逐项用 grep 核实调用者 / 构造点；本轮收口后刷新）。

| # | 项 | 现状证据 | 建议 | 量级 / 阻塞 |
| --- | --- | --- | --- | --- |
| 3 | 结果集临时表的**定向回收**（K16 收尾） | `drop_temp_table(TempTableSource::Query)` 零生产调用者；且建表侧（`create_duckdb_temp_table` / `ResultService` / `execute_duckdb_analysis`）**也零调用**——整条「结果集 → DuckDB 分析」链路未接 UI。**清场口已接**（2026-09-18：项目切换清 `tmp_q_*`） | **维持**：编辑器入口走**不物化**（洞察侧重跑取样，2026-09-18），所以没有可回收的临时表；定向口留着——将来真接「结果集 → DuckDB 分析」（物化）时再用 | 小（无阻塞） |
| 4 | 表级 / Schema 报告快照（K6） | 两表零写入者；`save_table_quality` / `save_schema_insight` 零调用者 | **定为二期，且 UI / 资产模型归 M6（分析归档）**（2026-09-18 用户拍板：快照对比属二期；洞察是“对此刻的库表给结论”，把某一刻存下来再比较是**资产管理**的语义）。**但 diff 不拄第二份**：差异计算与展示口径继续用洞察的 `VersionDiffView::between`，存储（正文+元数据成对写 / 版本链 / 清理）用洞察 `store` —— 归档调它，将来若要搬就连同那套一起搬 | 中（一期不动） |
| 7 | 分析表型存档的洞察（`kind = Analysis`） | `can_view_stats` 对该 kind 返回 false；本体层与四条上游都在 M6（`analytics-resource-dev-plan.md` §6 **Phase 4**：P4.1 本体层 · P4.2 Mock · P4.3 编辑器结果 · **P4.5 草稿箱数据文件** · **P4.6 导航表**），代码均未做 | **等 M6 P4.1**：本体命名 / 存在性 / `definition_sql` 定了，洞察侧就很小（放开 `can_view_stats` + 宿主 ATTACH `analytics.duckdb` + `SampleSource::on_duckdb` 取样）。**储存口径已建议不复制**（存配方 + 指纹）——那样洞察取样就是 DuckDB 直接读本体文件，连 ATTACH 都省了 | 小（依赖 M6 P4.1） |
| 9 | 源目标下「多列」Tab 在样本表解析前点击不发请求 | 已知小限制（样本表要等列 / 表目标先取过样） | **维持并在 UI 提示**：本批不抢先自取样（避免与列 / 表目标重复取数）；多列表单已带空态引导（B1-a） | 小 |
| 10 | 静态门（D52）是关键字黑名单 | 设计记录（见 `insight-extension-notes.md` §6.4） | **二期加强**：解析级策略检查（解析能力 `engine/src/sql` 已有），替代纯关键字黑名单 | 中 |
| 12 | Kendall τ 秩相关（多列） | 现多列规则已含 Pearson 相关 / Spearman / Cramér's V / 交叉表 / 分组统计 / 散点样本 | **二期**：Spearman 已覆盖常规秩场景，Kendall τ 留作科研补充；只接 DuckDB 原生可提供量，不引扩展 | 小 |
| 13 | 分组聚合统计（EDA 分组求和 / 均值等） | 现多列规则 `grouped-stats` 仅出基础分组量 | **二期**：与 DBeaver 右侧统计区对齐的轻分组 / 求和 / 计数面板；先定字段选择器交互（下拉多选，不内嵌 200+ 列全量列表） | 中 |
| 14 | 200+ 列虚拟列表 | 列分布 / 列卡当前为全量渲染 | **二期**：大表（200+ 字段）接 `virtual_list`；本轮先用搜索 + 下拉多选定位，不内嵌全量列表 | 中 |
| 15 | 表 / 列表达式规则 | 规则体系当前只支持内置统计量与 SQL 模板结果映射 | **二期**：用户对选定字段写表达式派生列 / 规则；需先定表达式沙箱口径 | 中 |
| 16 | 多列真并发取数对比 | 对比 v1 只聚合会话内已完成画像摘要（`TargetSummary`），不重新取数 | **二期**：阶段③真并发取数对比 + 表 / 列对比表达；历史快照作为对比候选随 #4 一起接 M6 | 大 |
| 17 | 科研统计扩展层（DuckDB 社区扩展） | DuckDB 原生聚合已覆盖描述统计 / 偏峰 / Pearson / Spearman / Cramér's V；正态检验 / ANOVA / Kendall τ / 效应量原生无。社区扩展 `stats_duck`（假设检验 + R 风格分布 + OLS）、`duckfn_statrs`（Rust statrs 封装 34 aggregates + 509 scalars）、`anofox_statistics`（GLM/混合效应）可补，但均为**社区个人维护**、需 `INSTALL FROM community` 网络下载、版本跟进 DuckDB 最新 stable | **本期不做，登记为预留**：EDA 核心画像（高频路径）继续纯原生聚合，不依赖外部扩展；科研统计增强归二期科研分析模式。前置条件：① DuckDB 引擎版本与社区扩展 ABI 对齐；② 扩展随应用 bundle 预下载（离线可用）或首次在线安装；③ 加载失败降级显示「扩展未安装，跳过」，不阻塞核心画像。选型实测在二期启动时做（stats_duck vs duckfn_statrs vs Rust 侧手写三选一） | 大（依赖二期科研分析模式） |

> **已移出本表**（完成后从施工单删行，记录见 §0）：#1 删 `crates/engine/insight-rules/` 重复副本（`e3684d67`）；#2 删源库内省路径（`table_profile_service.rs` + 门面，2026-09-18）；#5 结构洞察入口（`SchemaRef` + `NavHost::open_insight_schema`，2026-09-18，真机四库验证）；#8 `RenderHint`（定案：保留 + 登记，2026-09-18，见架构 K18）；#6 编辑器结果集「洞察此列」（2026-09-18，真机验证）；#11 `insight_view.rs` 按 Tab 位移（2026-09-18，纯位移）；**2026-10-25 批次**：中间 EDA 工作页 / 集合模型 / 关系排查 / 归档路径 / 检查器四态 / 科研统计 / 四缺口 / 资源治理设置 / A1–A3 与 B1-a / B4-a / B7-a 基础修复 / 去评级化（记录见 §0 2026-10-25 条）。

**建议顺序**：7（分析表型存档，**等 M6 P4.1 本体层**）→ 4（二期，UI 归 M6）→ 13 / 14（大表 EDA 体验）→ 12 / 15 / 16 → 17（科研统计扩展层，等二期科研分析模式）→ 其余。

## 11. `insight_view.rs` 按 Tab 位移（规格 · **已完成 2026-09-18**）

> **结果**：`insight_view.rs` **4225 → 915 行**（只剩状态宿主）；片段在 `view/{mod,header,column,table,multi,schema,history}.rs`（288 / 160 / 338 / 285 / 343 / 213 / 368 行）；测试整块搬到 `insight_view/tests.rs`（1481 行，照 `mock_view/tests.rs` 先例，仍是宿主的子模块，所以状态入口**没有**为了测试放宽可见性）。
> **现行口径（2026-10-25 复核）**：后续批次又补 `view/overview.rs`（摘要 Tab）、`view/set.rs`（集合 / 对比管理）与 `workspace.rs`（中间 EDA 工作页）；下方规格中提到的 `render_score_card` / `dimension_row` 评分卡函数已随去评级化撤除，`ScoreView` / `DimensionView` 已从视图模型移除——本段数字与函数名是 2026-09-18 位移当时的历史记录，仅作结构判据保留。
> **右栏对齐 EDA 原型（2026-10-30，§11 的下一次结构变动已发生）**：移除 6-Tab 条与目标头，右栏 = **集合 it-list + 选中目标下钻 drillzone**。`view/` 变化：**新增 `view/drill.rs`**（`render_drillzone`，按目标类型自适应：表→表画像卡前 8 列 / 列→列摘要卡 / schema→结构摘要卡 / 多列→聚合占位）；`view/mod.rs` **删除 `render_tab_bar` / `render_body`**，只留台账与 `pub(crate) mod drill;`；`view/header.rs` 工具栏按原型重排（⚙ 规则管理 → ⟳ 重算 → ⧉ 全量统计 [spacer] ＋新建洞察**最右**，推翻「设置最右」惯例）；`view/set.rs` 折叠卡改为 it-head/it-list/it-actions/it-note 卡片列表（多选 Switch / 行 Checkbox / 质量对比仅勾选 ≥2）；`view/overview.rs` / `table.rs` / `multi.rs` / `schema.rs` / `history.rs` 的 `render_*` 入口标 `#[allow(dead_code)]` **保留待中间页 / 资产库复用**（`view/column.rs::render_column_profile` 被 `workspace/sample.rs` 复用，不算 dead）。状态侧：`PanelTab` / `set_tab` / `ensure_data_for_tab` / `emit_request_for_tab` **全保留**（下钻区展示的正是各 Tab 载荷），`insight_view.rs` 新增集合多选字段与方法（`set_multi` / `selected_tables` / `toggle_multi_mode` / `request_quality_compare`，质量对比对每张勾选 key 各发一次 `CompareRequested`）。验证基线见 §0 2026-10-30 条（244 / 14 / 4 / 1 ignored，零 warning）。
> **实际可见性口径**（2026-10-25 复核）：片段入口（`render_header` / `render_insight_set` / `render_drillzone` 等）是 `pub(crate)`——宿主的 `impl Render` 要调；`InsightView` 的字段是 `pub(crate)`——片段与宿主不同模块，读字段必须如此（**对外 API 与引用面零改动**）。`render_tab_bar` / `render_body` 已于 2026-10-30 删除，不再列入口。
> **验证**（2026-09-18 当时基线）：`rds-insight --lib` **227** · `column_profile_e2e` **14** · `ui_contract` **7** · `cargo check --workspace --all-targets` 零告警 · `grep -rn "insight_view::" crates/` 的宿主引用零改动。现行基线见 §0 2026-10-25 条（244 / 14 / 4）。
>
> 下方为规格原文（保留作判据记录）。

> **触发条件**：下一次要**较大地**动结构 Tab / 历史 Tab，或新增一个 Tab 时**顺手做**；不单独开批（纯位移没有产品收益，单独占一批只是多付一次验证成本）。

### 为什么

`insight_view.rs` 现约 2500 行代码（另有约 900 行测试），内含：状态宿主、头部、Tab 条、五路 Tab 渲染、评分卡与十余个片段函数——新功能仍在往里加，继续下去会成为第二个 5000+ 行视图文件。

### 目标结构（照 editor `view/results/` 那次位移）

```
crates/insight/src/
├── insight_view.rs   # 只留：InsightView 结构体与字段、new、set_target 与各状态回填、
│                     #      emit_request_for_tab / ensure_data_for_tab、Render 转发
└── view/
    ├── mod.rs        # 结构与台账（哪个函数在哪 / 为什么不拆 crate；照 editor results/mod.rs 的写法）
    ├── header.rs     # 头部（目标名 + 类型徐标 + ⚙ 规则管理 + ⟳ 重算）
    ├── column.rs     # 列画像四区 + 评分卡（render_score_card / dimension_row / ratio_bar）
    ├── table.rs      # 表探查 + 评估进度 + 列名下钻热点
    ├── multi.rs      # 多列表单 + 结果渲染 + 字段中文映射
    ├── schema.rs     # 结构报告（健康条 + 四区 + 下钻热点 + 导出菜单）
    └── history.rs    # 历史列表 + 对比面板 + 清理 + 存储用量
```

**命名取舍**：保留 `insight_view.rs` 作为状态宿主（而不是整体搬去 `view/host.rs`）——因为 `InsightView` / `InsightEvent` 是对宿主的 `pub` 面（`workbench` / `jobs` / 测试都在用），搬家会让 `lib.rs` 的 re-export 与引用面全动；本次位移的验收条件就是**引用面零改动**。

### 不做什么

- 不改语义、不改 UI、不加功能、不动 `ui.rs` 常量（纯位移）
- **不拆 crate**：状态（target / state / data / tab）就是一个面板实例的状态，拆出去要跳 crate 传两遍（与 editor 那次判定同口径）
- 测试可以整块移到 `view/tests.rs`，也可以先留在原处——一次只做一件事

### 验收（纯位移的判据）

- `cargo test -p rds-insight --lib` **225 项不变** · `--test column_profile_e2e` **13 项不变**
- `cargo check --workspace --all-targets` 零告警（含 `rds-workbench`）
- `cargo test -p rds-workbench --test ui_contract` **7 项不变**
- `grep -rn "insight_view::" crates/` 的宿主引用**零改动**；`lib.rs` 的 re-export 不变
- `view/mod.rs` 写清结构与台账（不留“这个函数为什么在这里”的疑问）
