# 洞察取数与分析引擎预算（决策记录）

> 状态：**ADOPTED v5（2026-12-22，八轮对齐；第 1–3 步已落地，第 4–6 步待做）**
> 关联：`insight-probe-config-decision.md`（探查配置 v4，本文件是它的**作用域与预算补充**）、`insight-architecture.md` §六数据流、`insight-dev-plan.md` §10
> 本文件回答四个问题：**数据怎么进分析引擎、进多少、采样在哪一层做、取数作为任务的形态是什么**。不改画像 / 规则 / 快照的既有语义。

## 1. 背景

`insight-probe-config-decision.md` 已定：探查范围由用户定（全量 / 行数 / 百分比 + 列子集 + WHERE + seed），取样 = 取数 = 建表（C2）。但**"取样"发生在源库还是分析引擎**、**"全量"与预算阈值是什么关系**、**取数作为任务如何被观测与暂停**，在本轮才被澄清。v1–v3 的相应结论已被修订，本版为准。

### 讨论演进（保留过程，避免后人重复走这条路）

| 轮次 | 我方表述 | 用户纠正 |
| --- | --- | --- |
| 1 | 把"联邦档"列为独立于三条路线之外的第四条落点 | **联邦档本质也在分析引擎里**——同一实例的另一条会话 + 多挂载源 |
| 2 | 把"分析引擎"理解为"项目分析库 + 内存库"两个东西 | **分析引擎 = 项目分析库 + 内存 + ATTACH 的各源**，一个 DuckDB 实例 |
| 3 | 认为"驱动直连"是洞察的例外，建议新增执行面 | **没有例外**：驱动直连的表要洞察，也是先进分析引擎 |
| 4 | 建议加"同源指纹复用"以支持"反复洞察" | **每次点击就是一个洞察**；"反复"指同一洞察内在右栏面板 / EDA 上多次分析 |
| 5 | 把"百分比 / 随机采样"当成发给源库的参数，报"源库采样退化" | **取数页里只有列名针对源库**；行数、百分比、采样方式、seed 全作用于引擎 |
| 6 | 追问 WHERE 归属与"全量"语义 | **`SELECT` 与 `WHERE` 都针对源库；先组成 SQL，再判断数据量 / 阈值；之后的参数全属引擎** |
| 7 | 提议给工作集独立命名 `tmp_w_` + 独立释放规则 | **不要分开管理**：是洞察就直接进去，从集合移除后受 TTL；另外**结果集落 `rds_tmp` 与洞察取数都有任务流**，将来进任务窗口 |
| 8 | 追问任务层粒度与兜底阈值 | **认可边拉边算**；**任务进度先归拢三处**（结果集落表 / 洞察取数 / EDA 过程）；D10 与 D2 同批；小表兜底按 100 行**但必须有提示** |

## 2. 已确认的前提（A）

| # | 前提 |
| --- | --- |
| A1 | **洞察永远面向分析引擎里的一张表**，不存在"直接在源库上分析"的形态 |
| A2 | **分析引擎 = 一个 DuckDB 实例**：`memory` catalog（含 `rds_tmp` schema 承接临时结果）+ `analytics` catalog（项目分析库，实例级 ATTACH）+ 各源 catalog（`ATTACH … READ_ONLY`）+ 多条会话 |
| A3 | **不支持下推源库聚合**。未来接入多种数据库，下推 SQL 必然遇到方言差异与报错；"所有数据进引擎"可保证单一代码路径、零方言依赖 |
| A4 | **每次点击 = 一个新洞察 = 一份新数据**，不做跨次复用 |
| A5 | **"反复洞察" = 同一洞察内**在右栏面板 / EDA 上反复分析，共享同一份数据 |
| A6 | `rds_global` 已退役，全局表资产改 CAS parquet |
| A7 | **取数页的每个选择有明确作用域**（见下表） |
| A8 | **取数动作有固定四段顺序**（见下文） |
| A9 | **取数是任务流**，将来要能被统一的任务窗口观测与管理；临时表**只有一套管理**（登记 + 保护名单 + TTL），不为工作集另立体系 |

### A7 作用域划分

| 界面选择 | 作用域 | 落点 |
| --- | --- | --- |
| **列**（探查哪些字段） | **源库** | 源库 SQL 的 `SELECT` 投影 |
| **WHERE 过滤** | **源库** | 源库 SQL 的 `WHERE`（先过滤再拉，减传输） |
| **数据量：全量 / 行数 N / 百分比 P%** | **分析引擎** | 引擎内 `LIMIT N` / `USING SAMPLE reservoir(P PERCENT)` |
| **采样方式：Head / Reservoir** | **分析引擎** | 同上 |
| **seed** | **分析引擎** | `USING SAMPLE reservoir(...) (SEED n)` |

### A8 取数动作顺序

```
① 源库作用域
   SELECT <列投影> FROM (<源 SQL>) WHERE <过滤>      ← 不含 LIMIT，不含任何采样语法
        │
② 传输闸门（方言无关，任务态可暂停）
   按该 SQL 拉取，流式累计字节 → 判断数据量 → 与阈值（默认 50 MB）比较
        ├─ 未超 → 拉完
        └─ 超阈 → 任务进入等待确认：继续拉完 / 就到这里 / 取消
        │
③ 落引擎（就是洞察表，不另立体系）
   拉到的数据落成临时表（源投影副本），登记进洞察表集合
        │
④ 引擎作用域
   全量 / 行数 N / 百分比 P% + 采样方式 + seed → 在③的表上执行
   → 产出洞察表（登记 + 保护）
```

三个直接推论：

1. **源库 SQL 里没有 `LIMIT`**。"取多少行"是 ④ 的事，④ 在引擎里。
2. **"全量" = 对③的表不采样**，不等于"对源表不截断"。边界由 ② 决定；只有用户点过"继续拉完"，全量才等于源表全部。
3. **阈值与口径是两个独立旋钮**：50 MB 管传输 / 内存，全量 / 行数 / 百分比管分析口径。改 ④ 不重跑 ①②。

### A9 任务流约束（现状与目标）

**现状**：两条任务流各自实现，形态不同，都没有任务 ID 与统一注册表。

| | 结果集 → `rds_tmp` | 洞察取数 |
| --- | --- | --- |
| 实现 | 单线程 worker + `mpsc` 通道（`workbench/src/services/persist_jobs.rs:66-112`） | `cx.spawn(...).detach()`（`insight/src/jobs/mod.rs:223-232` 即此形态） |
| 结果回收 | 单槽 `Mutex<Option<PersistOutcome>>` + `pending` 计数（`:58-64`），一次只放一条 | `view.update()` 直接回填 |
| 进度 | 无 | 有（`TableEvalProgress` / note「取样中 → 画像中」） |
| 取消 | 无 | 无真取消，只有"中断列留灰态可补算"（C5） |

**目标**：统一任务窗口（全仓 `task_window` / `job_center` / `TaskListView` **0 命中**，尚未建设）。

**对 A8 的硬约束**：② 的"超阈值暂停"不能用一次性 async 闭包表达（没有"停下等人回答再继续"的位置），任务需具备状态机：

```
Queued → Running(已拉 X 行 / X MB) → AwaitingBudgetConfirm → Running → Done
                                   ↘ Cancelled（清理已拉部分）
                                   ↘ Failed（清理已拉部分）
```

含义：
- 暂停是**任务态**，不是模态框挂线程，也不是阻塞 UI；
- 回答入口可以有多处（取数页、以后的任务窗口），任务本身不关心谁回答；
- 取消与失败必须能清理已落的半成品表，否则会绕开保护名单留下孤儿；
- 因此取数实现需要**任务句柄 + 取消令牌**，不能继续 `detach` 一把梭。

**临时表管理只有一套**（A9）：③ 的表与 ④ 的表都进同一套登记 + 保护名单 + TTL。在洞察集合里 → `protect`（含 TTL 豁免）；移出集合 → `unprotect` → 30 分钟 TTL 回收。不引入 `tmp_w_` 之类独立命名，也不搞独立释放规则。

> 客观事实：`reservoir` 采样必须先有数据在库里，所以"拉进来"与"采完"是两次建表。但这是同一套管理下的两张表，不是两套体系。

## 3. 现状盘点（已具备，confirmed）

| 能力 | 位置 | 说明 |
| --- | --- | --- |
| 统一落点 `memory.rds_tmp` | `engine/src/duckdb/temp_table/temp_schema.rs:21/28` | 物理落点钉死，`search_path = 'main,rds_tmp'` 让调用方用裸名 |
| 建表即登记 + 惰性清理 | `temp_table/analysis.rs:199-226` | 建表前先跑 TTL / 上限清理 |
| 洞察表 TTL / 上限 | `temp_table/temp_table.rs:111-114` | `ttl_secs = 1800`（30 分钟）、`max_count = 100` |
| **保护名单**（会话工作集） | `temp_table/temp_table.rs:314-338`、`:578-579`、`:596`；`insight_view/state.rs:54-76` | 集合内的表**不参与 TTL、不被上限淘汰**；随洞察表集合同步 `protect` / `unprotect` |
| DuckDB 溢写 | `instance.rs:489-491`、`manager.rs:210-213` | `temp_directory` + `max_temp_directory_size` 已设置，内存到顶自动 spill —— **"进引擎"不等于"全占内存"** |
| 取数口径五字段 | `insight/src/model/probe.rs:49-60` | `amount / sample_mode / columns / filter / seed` 都已在模型里，**不存在字段缺失**——问题在消费方用不用（见 P1） |
| 随机采样（引擎侧） | `insight/src/service/persistence.rs:328`、`:331` | `USING SAMPLE reservoir(P PERCENT) (SEED n)`；带 / 不带 seed 两条 |
| 会话内样本复用 | `insight/src/insight_view/tests.rs:1793` | 多源标签页切回已取过样的页不重取 |
| 结果集落表通道 | `workbench/src/services/persist_jobs.rs:161` | `persist_result_table`；`tmp_q_` → `analytics.<res_…>`，同源直接 CTAS |

## 4. 发现的问题（P）

> 分级：**confirmed** = 有代码 / 实跑证据；**inferred** = 由代码结构推断，未实测；**unknown** = 未核实。

### P1 源库 SQL 里出现了 `LIMIT`，把引擎作用域的参数下推到了源库 — confirmed（本记录首要问题）

- `sample_source_to_analysis_table` 按 `conn_id` 分流（`persistence.rs:52`）。`Some` 分支先算 `Percent → RowCount(n)`（`:58-67`），再拼进源库 SQL（`build_source_sample_sql`，`:285-287` 的 `LIMIT n`）。
- 该分支**完全不读 `sample_mode` 与 `seed`**：只使用 `config.amount` / `filter` / `column_subset`（`:57-84`）。
- 注释把偏离写成了既定语义：`probe.rs:13-15`「源库连接没有 `TABLESAMPLE reservoir`：百分比在那里退化为 `COUNT(*)` 估算行数 → `LIMIT N'`」；`persistence.rs:288`「源库路径的 Percent 在调用方已折算成 RowCount（此处不出现）」。
- **按 A7 / A8 这是错的方向**：源库不该出现 `LIMIT`，也不需要 `COUNT(*)` 预判（那是方言）。后果是用户选「百分比 · 随机采样」，MySQL/PG 上拿到的是前 N 行，UI 不告知；对按时间追加的表会系统性偏差。
- 额外代价：`Percent` 在源库路径上多打一次 `COUNT(*)`（`:59`），大表上等于白跑一遍扫描。

### P2 全量护栏只看行数、硬编码、硬拒 — confirmed

- `SOURCE_FULL_GUARD_ROWS = 1_000_000`（`persistence.rs:19`），超限直接返回 `Err`（`:22-30`）。
- 三点问题：① 判据是**行数**，宽表（100 万行 × 300 列文本）可达数 GB；② 阈值硬编码，不可配、不可见；③ 超限是**拒绝**，不是 A8 ② 要求的"暂停 + 让用户决定"。

### P3 没有 Auto 档，默认 500 行 — confirmed

- `ProbeAmount` 只有 `Full / RowCount(u32) / Percent(f64)`（`probe.rs:26-32`），`sample_default()` = `RowCount(500)`（`:70-78`）。
- 后果：3000 行的小表也要用户手动改成"全量"才能看全；大表则每次手动改采样。

### P4 小表百分比会只取到 1 行 — confirmed

- `Percent` 折算 `n = ceil(count × pct / 100)` 后 `.max(1)`（`persistence.rs:58-67`）。采样移入引擎后退化为"100 行表上 `reservoir(1 PERCENT)` 取 1 行"，问题仍在，需单独兜底（见 D6）。

### P5 两条取数实现，同一目标两份代码 — confirmed

- `None` 分支（DuckDB / 文件 / 分析库表）→ `mount::plan_for` → `kernel::open` → `materialize::materialize_sample`（`persistence.rs:92-107`）。
- `Some` 分支（源库）→ 直接 `SqlService.execute` + `create_analysis_temp_table_arrow` / `_table`（`:440-500`），**绕开 plan / kernel**。
- `:88-91` 注释写"将来开联邦取样时，只要这里换 `from_toggle` 的通道即可"——只对 `None` 分支成立。
- **修 P1 后这条更突出**：A8 的四段顺序必须由同一条流水线保证，两份代码迟早走偏（P1 就是走偏的结果）。

### P6 快照不记采样身份 — confirmed（缺失）

- 全仓 grep `sampled_rows` / `based_on_rows` / `rows_analyzed` 无命中；仅有加载进度 note（`insight_view/tests.rs:470-499`）。
- 后果：历史快照对比时，"上次全量、这次 2 万行采样"无法分辨；用户也看不到"这份画像基于几行"，更看不到 ② 是否截断过。

### P7 保护名单没有上限，可绕过 `max_count` — confirmed

- `max_count = 100` 只对**非保护**表生效（`temp_table.rs:593-609`，在 `:596` 处跳过保护表）；`protect()` 不计数（`:314-338`）。
- 后果：开 200 个洞察 → 200 张表全部驻留。`warn_if_near_capacity` 只发日志（`analysis.rs:233-244`），不拦。

### P8 洞察表寿命是"会话内" — confirmed（机制清楚，需产品明示）

- 表在 `memory` catalog，保护名单是内存登记；进程结束两者同时消失。关掉应用再打开，右栏集合为空，需重取。不是缺陷，但**必须让用户知道**。

### P9 文档数据链路落后 — inferred

- `README.md` 数据链路一段仍写「`insight → engine::DuckDbService（临时表）或 engine::SqlService（源库采样）→ 目标库`」，其中"源库采样"在 A7 / A8 下已经不成立。

### P10 取数没有任务态，无法暂停也无法取消 — confirmed

- 洞察取数是 `cx.spawn` + `detach`（`insight/src/jobs/mod.rs:223-232` 的 `request_overlap` 即代表形态），没有句柄、没有取消令牌；落库通道是单槽无进度（`persist_jobs.rs:58-64`）。
- 后果：A8 ② 的"超阈值暂停"无处安放；用户中途放弃无法回收已拉部分；将来接任务窗口需要重写。

### P11 结果集落表与洞察取数是两套形态，统一窗口无法复用 — inferred

- 一个走 `mpsc` + worker 线程、单槽结果；一个走 gpui 异步闭包 + 事件回填。
- 后果：任务窗口要接两个适配层；沉淀不出公共的"进度 / 取消 / 等待确认"抽象。

## 5. 决策（D）

| # | 决策 | 理由 | 落地位置 |
| --- | --- | --- | --- |
| **D1** | **所有数据先进分析引擎**；统一落 `memory.rds_tmp`；**不做源库聚合下推** | 零方言依赖；单一代码路径；数据在引擎内可反复分析（A5） | 取数入口唯一分流点 `service/persistence.rs:52` |
| **D2** | **采样只在引擎内做**：`LIMIT` / `USING SAMPLE reservoir` / `SEED` 全部出现在引擎侧 SQL；**源库 SQL 只有投影 + 过滤** | A7 / A8；引擎只有 DuckDB 一种方言，`reservoir` 永远可用 | `build_source_sample_sql` → 改为只做投影/过滤（建议更名 `build_source_scan_sql`）；`build_duckdb_sample_sql` 承接采样 |
| **D3** | **取数预算默认 50 MB**，设置页可改默认值，取数页可单次覆盖 | 用户拍板；是**体验阈值**（值不值得等），不是能力边界（DuckDB 会 spill） | settings + `workspace/probe_dialog.rs` |
| **D4** | 大小判定**不预判源库**：按 A8 ② 边拉边累计字节，超阈值暂停。文件源例外，可 `stat` 精确预判 | 预判要用方言（`COUNT(*)` 昂贵、`information_schema` 口径不一、PG 要 `pg_total_relation_size`），与 D1 冲突（Q1 待确认） | `persistence.rs` 取数循环 |
| **D5** | 超预算三动作：**继续拉完 / 就到这里 / 取消**；另留极高的绝对硬上限防 OOM（替代 P2 的 100 万行） | A8 ②；硬拒只作最后防线 | `check_full_guard` 改造（`persistence.rs:19-30`） |
| **D6** | `ProbeAmount` 增加 **`Auto`** 并设为默认：小表全量、大表按预算采样；百分比折算后不足 100 行时**按 100 行取，且必须在取数页 / 进度区明示「已按 100 行下限取样」** | 消除 P3；兜住 P4；提示是用户明确要求 | `model/probe.rs:26-33`、`:70-78`；提示落在 `workspace/probe_dialog.rs` 与取数进度 |
| **D7** | 快照记录采样身份五元组：`source_rows / sampled_rows / bytes / mode / seed`，并记录 ② 是否截断 | P6 | `store/body.rs`、`store/meta.rs`、快照视图 |
| **D8** | 保护名单加**上限 20 张**，超限提示从集合移除旧洞察；`warn_if_near_capacity` 覆盖保护表 | P7；用户已认可 | `temp_table.rs:314-338`、`insight_view/state.rs:57-76` |
| **D9** | UI 明示"洞察表集合仅本次会话有效" | P8 | 右栏集合空态文案 |
| **D10** | 取数实现**收敛为一处**：`conn_id = Some` 的驱动拉数也收进 `engine::analysis`，洞察侧只调一个入口 | P5 | `engine/src/analysis/materialize.rs` + `persistence.rs:52-86` |
| **D11** | 取数改为**带状态机的任务**：`Queued / Running / AwaitingBudgetConfirm / Done / Cancelled / Failed`，具备进度、取消、等待确认三件事；**同批归拢三处任务进度**（范围与设计见 §5「D11 落地」） | P10 / A9；否则阈值暂停无处安放，将来接任务窗口要重写 | `crates/shared/src/task.rs`（公共类型）+ `insight/src/jobs/` + `workbench/src/services/persist_jobs.rs` |
| **D12** | 临时表**一套管理**：③ 的表与 ④ 的表都进 `tmp_i_` 登记 + 保护名单 + TTL；进集合 protect、出集合 unprotect | 用户拍板；避免两套释放规则互相踩 | 复用 `temp_table.rs` 现有机制，不新增命名空间 |
| **D13** | 任务取消 / 失败时清理已落半成品表 | 否则绕开保护名单留孤儿，且 D8 的上限统计会被污染 | D11 任务状态机 + `temp_table` 登记接口 |

### D11 落地：三处任务进度归拢（范围与设计，2026-12-22 核实）

| 处 | 现有进度 | 取消 | 任务 ID | 实现位置 |
| --- | --- | --- | --- | --- |
| 结果集 → `rds_tmp` | **无**，只有 `pending` 计数 + 单槽结果 | 无 | 无 | `workbench/src/services/persist_jobs.rs:58-64` 的 `Shared` |
| 洞察取数 | 取样阶段只有 note 文本；评估阶段有 `TableEvalProgress{done,total}` | 无 | 无 | `insight/src/jobs/`（`cx.spawn` + `detach`） |
| EDA 过程 | 与上一条**同一条** `jobs` 路径 | 无 | 无 | 同上 |

**注意**：洞察取数与 EDA 在代码里是**同一个模块**（`insight::jobs`），不是两套。真正独立的只有 `persist_jobs`。

**公共类型落点**：`crates/shared/src/task.rs`。依据 shared 的准入口径（「只有 ≥2 个真实使用方的稳定能力才进入本 crate」，`shared/src/lib.rs:4`），三处使用方满足。

```rust
pub struct TaskId(u64);                    // 进程内递增
pub enum TaskState {
    Queued,
    Running(TaskProgress),
    AwaitingInput(AwaitInput),             // 接阈值确认
    Done(Option<String>),
    Cancelled,
    Failed(String),
}
pub struct TaskProgress {
    phase: &'static str,                   // "取样" / "落表" / "评估"
    done: u64,
    total: Option<u64>,                    // None = 不定量（字节型）
    bytes: Option<u64>,
    note: Option<String>,
}
pub struct CancelToken(Arc<AtomicBool>);   // cancel() / is_cancelled()
pub struct TaskHandle { /* id + Arc<Mutex<TaskState>> + CancelToken */ }
```

**接入范围（只换状态层，不动各自执行机制）**

| 处 | 做什么 | 不动什么 |
| --- | --- | --- |
| `persist_jobs` | `submit` 返回 `TaskHandle`；worker 每批写 `Running{done,total}` | worker 线程 / `mpsc` / 单槽 result 全保留 |
| `insight` 取样 | 取样开始建 `TaskHandle`，每批写 `Running{bytes}`；阈值暂停写 `AwaitingInput` | `cx.spawn` 机制保留 |
| EDA 评估 | **不动**（`TableEvalProgress` 已够用） | 全部不动 |

**明确不做**：全局任务注册表。当前零消费者，加进 shared 违反其准入口径；等任务窗口落地时再加，届时三处已使用 `TaskHandle`，注册表只是全局索引。

### 明确不做（与 A3 / A9 一致）

- 不做 `COUNT(DISTINCT)` / `MIN/MAX` / 分位数等**聚合下推**；
- **源库 SQL 不出现 `LIMIT`**、不出现采样语法、不为了估大小打 `COUNT(*)`；
- 不为工作集另立 `tmp_w_` 命名空间或独立 TTL 规则；
- 不做跨次点击的数据复用（A4）。

**代价（必须接受并明示）**：大表的"唯一值数 / 空值率"只基于采样，是**估计值**；② 截断后的表也不是源表全集。UI 必须标"基于 N 行 / 已截断"，不得当作精确事实。

## 6. 拍板记录（2026-12-22，本轮全部关闭）

| # | 问题 | 定稿 |
| --- | --- | --- |
| Q1 | ② 的数据量判断方式 | **边拉边累计**（方言无关，与 A3 / D1 一致） |
| Q2 | D10 统一取数的时机 | **与 D2 同批** |
| Q3 | 小表采样兜底阈值 | **100 行 + 必须提示**（见 D6） |
| Q4 | 任务层粒度 | **本轮做**，范围限定为归拢三处（见 §5「D11 落地」） |

无遗留未决项。

## 7. 实施顺序（建议）

1. **D2 + P1 + D10**：把 `LIMIT` / 采样 / `COUNT(*)` 从源库挪到引擎，源库只留投影 + 过滤；顺带收敛成一条流水线
2. **D11 + D13**：`shared/src/task.rs` 公共类型 + 三处归拢（先接 `persist_jobs`，它缺口最大：连进度都没有）+ 半成品清理
3. **D4 + D3 + D5**：② 的流式累计 + 阈值暂停三出口；预算进 settings 与取数页
4. **D6**：`Auto` 档 + 100 行兜底 + 下限提示
5. **D7**：快照采样身份（含"是否截断"标记）
6. **D8 + D9 + D12**：保护名单上限 + 会话寿命明示 + 核对"一张表一套管理"

## 8. 验证方式

```sh
cargo test -p rds-insight --lib -j 2
cargo test -p rds-insight --test column_profile_e2e -j 2
cargo check --workspace --all-targets -j 2
```

- `--lib` 基线：266 项（2026-11-27 复核，`--test-threads=1` 全绿）
- **注意**：默认并发下 `store` / `jobs` / `service::indexer` 有 5 条**已知并发 flake**（DuckDB catalog `write-write conflict on create`；并发 2 时 2 条，单线程 0 条）。归 engine/store 迁移层，不在本记录范围。
- 新增用例应覆盖：**源库 SQL 不含 `LIMIT` / 采样语法 / `COUNT(*)`（断言 SQL 字符串）**／引擎侧 `reservoir` 生效／阈值内全拉／超阈暂停三出口／取消后无残留表／文件源 `stat` 预判／`Auto` 小表全量／快照五元组与截断标记落库。

## 9. 落地记录

### 2026-12-22 — 第 1 步（D2 + P1 + P5 + P12 + P13）已完成

分支 `insight/fetch-engine-scope`。改动集中在 `crates/insight/src/service/persistence.rs`，
连带 `model/probe.rs`、`workspace/probe_dialog.rs`、`insight_view/probe.rs` 的语义/文案。

| 项 | 落地形态 |
| --- | --- |
| P1 / D2 | `build_source_sample_sql` → **`build_source_scan_sql`**：源库 SQL 只有「`WHERE` 包内层 + 投影外层」，**无 `LIMIT`、无 `COUNT(*)`、无采样语法** |
| P5 / D10 | 源库路径与 DuckDB 路径共用 `build_source_scan_sql` + **`engine_sample_clause`**（唯一采样片段生成点），两条路只剩「数据怎么进来」不同 |
| P13 | `sample_from_connection` 改 `fetch_all: true`：不再被首屏 `DEFAULT_FETCH_ROWS=500` 钉死；上限交给引擎 `FetchAllBudget`（100 万行 ∧ 256 MiB），触发时 `truncated` 日志如实上报 |
| P2 / D5 | 删 `check_full_guard` / `SOURCE_FULL_GUARD_ROWS` / `count_source_rows`——护栏由引擎预算承担，不再对源库发 `COUNT(*)`、不再硬拒 |
| P12 | `sample_mode` 生效：`RowCount + Head` → `LIMIT n`；`RowCount + Reservoir` → `USING SAMPLE n ROWS (SEED s)`；`Percent` → `reservoir(p PERCENT)`（比例档只有比例随机一种稳定语义，UI 切到百分比时自动把采样方式归一到 `Reservoir`，说明文案同步改口） |
| 流式 | 扫描结果先落一张 `tmp_i_` **扫描表**（单批 Arrow 直灌优先，多批 / 行式载荷回退 JSON 打型），再在引擎内 CTAS 采样成洞察表，最后 `drop_analysis_temp_table` 收掉扫描表——扫描表不进会话工作集、不占 TTL 名额 |

**验证**：`cargo test -p rds-insight --lib -j 2` → **266 passed / 0 failed**（测试数持平：删 5 条旧语义用例，加 5 条新语义用例）。

**尚未做**：D4/D3/D5（流式阈值三出口、预算进 settings 与取数页）、D6（`Auto` + 100 行兜底提示）、D7（快照采样身份）、D8/D9/D12（保护名单上限、寿命明示）——按 §7 顺序继续。

### 2026-12-22 — 第 2 步（D11 任务状态层）已完成

| 落点 | 形态 |
| --- | --- |
| `crates/shared/src/task.rs`（新增） | `TaskId`（进程内递增）/ `TaskProgress`（`phase` / `done` / `total` / `bytes` / `note` + `ratio()`）/ `TaskState`（`Queued → Running → AwaitingInput → Done/Cancelled/Failed`，**终态冻结**，完事的任务不能被复活）/ `AwaitInput`（只描述问题、不关心谁回答）/ `CancelToken` / `TaskHandle`（克隆同源）。7 条单测 |
| `workbench/src/services/persist_jobs.rs` | `submit` 返回 `TaskHandle`；worker 写 `Running("落表")` → `finish("已写入 N 行")` / `fail(原因)`；新增 `recent_tasks()`（最近 16 条、新在前）。顺带修掉**入队失败不回退 `pending`** 的旧缺陷（会让泵永远以为还有任务在跑） |
| `insight/src/jobs/profile.rs` + `insight_view` | 取样建 `TaskHandle`：单源两拍（取样 → 画像，`total = None` 不编假总数）；多源用 `total = 来源数`、逐份 `advance(done)` 表达真进度；`InsightView::active_task()` 承载句柄，切目标 / 清目标时一并释放。文案仍走 `loading_note`（渲染面不动） |
| EDA 评估 | 按 D11 **不动**（`TableEvalProgress{done,total}` 已够用，不重复造一套） |

**这一步没做（如实留在下一步）**：

- **真取消**：`CancelToken` 已提供，但取数 / 落表的执行方还没有「周期性查它并清理半成品」的位置——那要与 D5 的三出口一起接，否则取消按钮只是改状态。
- **`AwaitingInput` 接线**：状态机与 `AwaitInput` 已就位，实际"停下来问阈值"要等第 3 步 D4/D5。
- **半成品清理**（D13 的另一半）：依赖取消接通。
- **全局任务注册表**：仍然明确不做（无消费者，违反 shared 准入口径）。

**验证**：`rds-shared` **109 passed**（+7 新）、`rds-insight` **266 passed**、`rds-workbench` **350 passed**。

### 2026-12-22 — 第 3 步（D3 + D4 + D5）已完成

分四刀落地（每刀一个 commit，各自验证）：

| 刀 | 落点 | 形态 |
| --- | --- | --- |
| 3a 设置层（D3 一半） | `settings/{model,registry,service}/insight.rs` | `InsightSettings.fetch_budget_mb`（默认 50，旧配置回退）；设置页登记 `insight.fetch_budget_mb`（Number / NextUse，预设 20/50/100/200/500）；`Slot::InsightFetchBudgetMb` + `apply` 只认 1–4096 MB |
| 3b 引擎分段（D4 引擎一半） | `engine/services/fetch_exec.rs` + `sql_service.rs` | `fetch_all_from(db, sql, start, cancel, budget)`：从 `start` 起续取，返回只含新取行并报 `Applied{stop, exhausted}`；`SqlExecuteOptions` 加 `fetch_budget` / `fetch_resume_at`。新测试：从 500 起续取到底、预算 1 字节在页边界停 |
| 3c 分段拼接 + 问答（D4 地基） | `shared/task.rs` + `shared/models.rs` | `ContinueDecision{Continue,StopHere,Cancel}`、`TaskHandle::{ask,answer,take_answer}`（答案只采纳一次、仅 `AwaitingInput` 有效）；`QueryResult::absorb(other)` 把两段列式 Arrow 原地追加（混合载荷落行式） |
| 3d 取数循环 + UI（D4 主体 + D5） | `insight/service/persistence.rs`、`insight/jobs/profile.rs`、`insight/workspace/{sample,probe_dialog}.rs`、`workbench/components/insight_actions.rs` | ① 取数按段循环：每段带预算 + `resume_at`，段间 `absorb` 累计；`ByteBudget` 停 → `task.ask` 并 50 ms 轮询回答，`Continue` 之后不再反复问（只受引擎硬上限）、`StopHere` 用已取部分继续、`Cancel` 清理并返回错；② 界面出口：中间页取样进度下给暂停卡（问句 + 已取行数 + 取消 / 就到这里 / 继续拉完），`InsightView::set_active_task` 起 150 ms 重绘 tick（任务状态在共享锁里，变化不会自己驱动重绘），终态后自行退出；③ 取数页给「传输预算（MB）」输入：预填上次覆盖或设置值，留空回落设置、填了必须 1–4096，越界行内提示且不取数 |

**语义口径（D4 的实现细节，供后续复核）**：

- 预算只决定「何时停下问」，**不参与引擎内取样**：分段拼好的数据照旧按行数 / 百分比 / seed 采样；
- 「继续拉完」把本段之后的预算换成 `FetchAllBudget::DEFAULT`（100 万行 ∧ 256 MiB），不重置已取部分；
- 无 `TaskHandle` 的取数路径（旧调用点）超预算按「就到这里」处理并 `warn`，不静默截断；
- 取数页的预算是**单次覆盖**：设置页仍是默认值，取数页只改这一次的配置。

**验证**：`rds-shared` **113 passed**（+4）、`rds-engine` **543 passed**、`rds-insight` **268 passed**（+2）、`rds-workbench` **350 passed**、`rds-settings` **63 passed**；`cargo check --workspace --all-targets` Finished。

**尚未做（按 §7）**：D6（`Auto` 档 + 100 行兜底 + 下限提示）、D7（快照采样身份 + 截断标记）、D8+D9+D12（保护名单上限、寿命明示、核对「一张表一套管理」）。

### 2026-12-22 — 第 4 步（D6：自动档 + 100 行下限 + 提示）已完成

| 刀 | 落点 | 形态 |
| --- | --- | --- |
| 4a 口径判定收进引擎 | `model/probe.rs`、`service/persistence.rs` | `ProbeAmount::Auto`（**默认档**，`sample_default()` 从 `RowCount(500)` 改过来）；`plan_engine_sample(config, rows)` 成为**唯一判定点**，输入是「进入引擎那份数据的真实行数」，输出 `SamplePlan{clause, notice}`；`AUTO_FULL_MAX_ROWS = 50_000` / `AUTO_SAMPLE_ROWS = 10_000` / `PERCENT_MIN_ROWS = 100` 三个常量带理由注释 |
| 4b 两条路都按真实行数判 | `service/persistence.rs` | 源库路径：扫描表落地后 `count(*)`（引擎内，廉价）→ 判定 → CTAS 采样；文件 / DuckDB 路径：`SELECT count(*) FROM (扫描 SQL)`（Parquet 走元数据，CSV 是一次扫描）→ 判定 → 物化；联邦档同源（代价是远端多一次扫描，已在注释里写明） |
| 4c 提示有出处 | `service/persistence.rs`、`jobs/profile.rs`、`insight_view`、`workspace/{sample,overview}.rs` | `SampleOutcome{table, notice}` 把「口径说明」从取数层带到界面层；`InsightView::sample_notice()` 常驻**报告头**（warning 色小签）与取数进度信息表；多源时汇总成一行，不互相盖掉 |
| 4d 确认窗口 | `workspace/probe_dialog.rs`、`insight_view/{mod,probe}.rs`、`state.rs` | 数据量 Radio 四档（自动 / 全量 / 行数 / 百分比，自动在前为默认）；快捷预设加「自动」chip；规模估算行写「自动（5 万行内全量，超出 1 万行）」；采样方式说明按档改口（自动档 / 百分比档各一句，百分比明写「折算不足 100 行时按 100 行取样」） |

**判定规则（D6 落地口径）**：

- 自动档：`rows <= 50_000` → 全量（不修饰）；否则取 `10_000` 行。**采样方式仍归用户选的**（`Head` → `LIMIT`，`Reservoir` → `USING SAMPLE`），自动档只决定「取多少行」。
- 行数档：请求行数 ≥ 实际行数时退化成全量（不留无意义的 `LIMIT` / 采样）。
- 百分比档：折算行数 < 100 且表本身 > 100 → 按 100 行取，**提示「p% 折算不足 100 行，已按 100 行下限取样」**；表本身 ≤ 100 行 → 取全，提示「表只有 N 行，已取全部」；否则保持真比例 `reservoir(p PERCENT)`。
- 提示不是 toast：`sample_notice` 常驻报告头，用户回头能查到「为什么这张洞察表是这个行数」。

**两个数字的处置**：`AUTO_FULL_MAX_ROWS` / `AUTO_SAMPLE_ROWS` 本轮**先做常量**（与 `PERCENT_MIN_ROWS` 同处集中），设置页登记留待用户确认后再做——避免先加一个可能要被推翻的配置项。用户未在提问窗口期内回答，按推荐值 5 万 / 1 万推进，此处如实记录。

**验证**：`rds-insight` **269 passed**（删 2 条旧签名用例、加 3 条：四档 × 行数判定、百分比下限提示、扫描 + 引擎修饰 SQL 断言）；`cargo check --workspace --all-targets` Finished。

### 2026-12-22 — 第 5 步（D7：快照采样身份）已完成

| 刀 | 落点 | 形态 |
| --- | --- | --- |
| 5a 结构 | `store/migrations/project_meta/054_insight_snapshot_sampling.sql`（新增） | `insight_snapshots` 加 6 列：`source_rows` / `sampled_rows` / `sample_bytes` / `sample_mode` / `sample_seed` / `sample_truncated`；全部可空（旧快照留空，**不补 0、不补「未知」**）；迁移按 `rust_embed` 目录扫描自动纳入 |
| 5b 读写 | `store/meta.rs`、`store/mod.rs`、`service/{mod,analyze}.rs`、`service/persistence.rs` | `SnapshotSampling`（6 字段 + `describe()`）+ `InsightSnapshotMeta` 六字段；`save_meta` / `save_column_snapshot` 增 `sampling` 参数；三处 SELECT 扩到 17 列、`sample_truncated` 按 `0/1 → bool` 还原 |
| 5c 传递 | `service/persistence.rs`、`jobs/profile.rs`、`insight_view/{mod,state}.rs`、`jobs/{mod,history}.rs` | `SampleOutcome` 增 `sampling`：文件 / 引擎路径记 `source_rows + mode`，源库路径记 `source_rows + mode + seed + truncated`；`InsightView::sample_identity` 与 `sample_notice` 同时写入（一个是给人看的一句话，一个是要落库的结构化事实）；`SnapshotSaveRequested` 带上它，保存链路透传 |
| 5d 呈现 | `service/mod.rs`、`model/history.rs`、`workspace/view/history.rs` | `HistoryEntryView.sampling: Option<String>`（`describe()` 的产物）；`history_view_of` 读元数据挂身份（读失败 `unwrap_or_default()`，列表照常可用）；历史行第二行用 warning 色小字显示「源 X 行 → 样本 Y 行 · 口径 · 种子 N · 已截断」，旧快照整行不出现 |

**`truncated` 的口径（实现事实）**：只有在**取数没取全**时为 `true`——撞引擎硬上限（`RowBudget` / 服务端上限 / `Cap`）、或用户在预算处选「就到这里」、或无回答入口时按「就到这里」处理。`StopReason::Unstated`（驱动没报原因）**不算截断**：不猜。文件 / DuckDB / 联邦路径的数据本来就在本地，一律 `false`。

**`describe()` 的取舍**：拿不到的项直接省掉，不编 0（`(None, None)` 输出空串，界面据此整行不渲染）；源行数与样本行数相等时只说「样本 N 行」，不复述两遍。

**验证**：`rds-insight` **273 passed**（+4：`describe` 三例——双端 + 口径 + 种子、截断标记、未知不编 0；`sampling_mode_label` 与确认窗口四档同词）；`cargo check -p rds-insight --all-targets` 通过（含 `column_profile_e2e` 五处签名适配）。

### 2026-12-22 — 第 6 步（D8 + D9 + D12）已完成

| 项 | 落地形态 |
| --- | --- |
| D8 保护名额封顶 | `engine/duckdb/temp_table/temp_table.rs` 增 `PROTECTED_LIMIT = 20` + `protected_count()` 已有；`protect()` 改为 **返回 `bool`**：名额内成功、已保护的幂等成功、**名额满返回 `false` 且不撬掉任何已有保护**（表照旧受 TTL / 上限管辖）。`set_insight_set` 按**集合顺序（新表在前）**保护，前 20 张进名单、其余明确落回 TTL |
| D8 界面说明 | 右栏集合卡 `it-note` 增一条 warning：`其中 N 张已超出 20 张保护名额：仍按 30 分钟未用清理，长期留用请归档`；N 由 `InsightView::unprotected_set_len()`（`有表的条目数 − 20`，与保护顺序同源）算出，不另存状态 |
| D9 会话寿命明示 | 同卡固定一句：`集合仅本次会话有效：临时表随会话结束清理，跨会话留用请归档。` |
| D12 核对「一张表一套管理」 | 全仓无 `tmp_w_` 前缀；洞察表只有 `tmp_i_` 一套（登记 + 保护名单 + TTL 30 min + `max_count = 100` 都走同一个 `TempTableManager`）。③ 的工作集表与 ④ 的临时表本就是同一命名空间、同一管理器，**无需再改** |

**没做的（如实记录）**：`PROTECTED_LIMIT` 没有进设置页——它保护的是「清理机制不被关掉」这条底线，做成可调等于允许用户把它关掉；如需可调应连同 `max_count` 一起重新设计。`unprotected_set_len` 只有渲染侧调用，未单独写视图级用例（真实不变量「第 21 张保护不上」已在 engine 单测覆盖）。

**验证**：`rds-engine` **544 passed**（+1 `test_protect_stops_at_limit`）、`rds-insight` **273 passed**、`cargo check -p rds-insight --all-targets` 无警告。

### 2026-12-22 — 第 7 步（D6 两个阈值进设置页）已完成

第 4 步把 `AUTO_FULL_MAX_ROWS = 50_000` / `AUTO_SAMPLE_ROWS = 10_000` 落成常量并注明「留待用户确认」；
用户随后回「按照你的建议即可」，本轮按建议把它们迁到设置页，与 `insight.fetch_budget_mb` 同级。

| 刀 | 落点 | 形态 |
| --- | --- | --- |
| 7a 设置层 | `settings/src/model/insight.rs`、`registry/mod.rs`、`registry/entries/insight.rs`、`service/{insight,mod}.rs` | `Insight` 增 `auto_full_max_rows`（默认 50 000）/ `auto_sample_rows`（默认 10 000），均 `serde(default = ...)`（旧配置缺键回退，不报错）；`Slot::{InsightAutoFullMaxRows, InsightAutoSampleRows}` + 键映射 + `KindTag::Number`；设置页两条 `SettingKind::Number` + `SettingEffect::NextUse`，预设 1 万 / 5 万 / 20 万 / 100 万 与 1000 / 5000 / 1 万 / 5 万；`apply_slot` 区间校验（前者 1 000–10 000 000，后者 100–1 000 000） |
| 7b 配置载体 | `insight/src/model/probe.rs` | 新增 `SampleLimits{full_max_rows, sample_rows}`（`Default` = 5 万 / 1 万、`from_settings` 把 0 / 负数兜回默认档）；`ProbeConfig.sample_limits`（`serde(default)`）+ `with_sample_limits`。**不做** advisory 的 `effective_*(fallback)`：加成 Option 会让「谁生效」有两处答案，盖一次章更干净 |
| 7c 判定点读配置 | `insight/src/service/persistence.rs` | 常量改名 `DEFAULT_AUTO_FULL_MAX_ROWS` / `DEFAULT_AUTO_SAMPLE_ROWS`（语义变成「出厂默认」）；`plan_engine_sample` 改读 `config.sample_limits`，提示文案里的阈值也报当时的值。`PERCENT_MIN_ROWS = 100` **保持常量**——它是统计意义下限，不是产品口味 |
| 7d 视图字段 + 文案 | `insight_view/{mod,state}.rs`、`workspace/probe_dialog.rs` | `InsightView.sample_limits` + `sample_limits()`；`apply_insight_prefs` 扩两参（坏值走 `SampleLimits::from_settings` 兜底）；确认窗口规模估算行与 `sample_amount_label()` 都改读「当时那一档」的阈值，不再引用常量 |
| 7e 下发路径 | `jobs/profile.rs` | `ProfileRequest::with_sample_limits`；`request_profile` 入口统一盖章 `view.read(cx).sample_limits()`——确认窗口开很久也不影响，`config: None` 的旁路（默认取样 / 全量切换）一并覆盖 |
| 7f 宿主转发 | `workbench/src/components/insight_actions.rs` | 装配时读 `SettingsService::{auto_full_max_rows, auto_sample_rows}` 一并转发（与预算同一处） |

**口径（第 7 步后的三档关系）**：

- `insight.fetch_budget_mb` 管**传输**：源库拉多少就先停下来问（三出口），不参与取样；
- `insight.auto_full_max_rows` / `insight.auto_sample_rows` 管**取样**：自动档的「小表全量」与「大表取多少行」；
- `PERCENT_MIN_ROWS` 管**正确性下限**：百分比档折算不足 100 行时按 100 行取并提示，不可调；
- 三者的生效时机一致：`NextUse`（下次取数）。

**没做的（如实记录）**：确认窗口里不暴露这两个数——它们是全局口味，塞进单次对话框会让「设置」与「覆盖」互相打架；单次覆盖仍只有传输预算一处。

**验证**：`rds-settings` **64 passed**（+1 `auto_sample_thresholds_default_and_fall_back`）、`rds-insight` **273 passed**（`apply_insight_prefs_updates_fields` 扩到 5 参 + 坏值兜底断言，`auto_branch_reads_limits_from_config` 断言判定确实读配置）、`cargo check --workspace --all-targets` 通过。

### 2026-12-22 — 第 8 步（D10 收尾：分段取数循环收敛到引擎）已完成

第 1 步只把「SQL 怎么拼」收敛成一处（`build_source_scan_sql` + `engine_sample_clause`），**取数循环本身**仍在洞察侧，是唯一的实现——结果集分析（S9c）要复用它时只有两条路：抄一遍（第三份实现），或下沉到共同下界。选后者。

| 项 | 落地形态 |
| --- | --- |
| 新原语 | `engine/src/analysis/source_fetch.rs`：`fetch_source_segments(conn_id, sql, label, budget_bytes, session_id, task)` → `SegmentedFetch{result, rows, truncated}`。口径全部继承既有语义：源库 SQL **原样跑**（无 `LIMIT` / 无采样语法 / 无 `COUNT(*)`）、每段 `fetch_resume_at` 续起、段间 `QueryResult::absorb` 累计、撞字节预算挂 `AwaitingInput` 三出口、取消逐段检查、`StopReason::Unstated` 不算截断 |
| 洞察侧 | `service/persistence.rs::sample_from_connection` 的 130 行循环换成一次调用（`session_id = None`：洞察取样无编辑器归属，走共享连接）；删掉因此无人使用的 `fetch_cancelled`。建表 / 采样 / 收扫描表三段不动 |
| 新增能力 | `session_id` 参数：结果集分析要走**编辑器会话**（K11 一个编辑器一个会话），洞察仍传 `None`（行为不变） |

**行为等价性**：日志文案里的阈值 MB 由引擎侧统一成 `{label}`（不再打印具体 MB），其余判据、停因、`truncated` 语义逐条对应；洞察 `--lib` 由 273 → **275 passed**（他人同日也在加，0 failed），引擎 543 → **546 passed**。

**验证**：`cargo test -p rds-engine --lib` **546 passed**；`cargo test -p rds-insight --lib` **275 passed**；`cargo check -p rds-insight --lib` Finished。

**下一步（S9c-2，未做）**：`app` 的分析入口在源库档 `has_more` 时调这条原语——全量取数 → 灌 `rds_tmp` → 跑分析 SQL，作为独立任务（进度 / 取消 / 失败不动已抓行）。
