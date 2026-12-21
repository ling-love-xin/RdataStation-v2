# 状态栏「分析引擎」健康度面板 · 设计

> 状态：**定稿并已实现**（v3；2026-11-28 落地在 `feat/engine-health-sheet`）。v3 取代 v1/v2 的讨论记录；
> 实测附录在 §9，实现相对本文的差异逐条记在 §10（**两处不一致时以 §10 为准**）。
> 日期：2026-11-28
> 范围：只做**分析引擎这一个 DuckDB 实例**；项目其它资源（归档/CAS/草稿/日志）不在本期。

## 0. 一句话

底栏「数据连接」换成「分析引擎」；点击后在 chip 上**向上弹出浮层**（`Popover`，2026-12-09 起，见 §14），里面是一块**只读快照 + 少量可控阀门**的仪表盘：健康度一眼可见、限制可直接改、会话/语句可取消、磁盘占用可看清。

## 1. 设计原则

1. **一个实例、一块面板、一条数据通路**：所有数字来自 `AnalysisInstance`（`control` 连接上的内省 SQL），不跨引擎、不读别的库。
2. **快照渲染**：面板只渲染 `EngineSnapshot`，render 零 I/O、零 SQL；采样在后台 executor。
3. **可读性优先**：一律「人话 + 百分比 + 一档颜色」，不堆原始字节。
4. **改限制 = 改设置**：面板与设置页共用同一个 settings key，只有一个真值。
5. **危险操作可见但拦得住**：会丢 TEMP 表的动作都要二次确认，且文案说清后果。

## 2. 信息架构

一个贴 chip 向上开的浮层，四块 + 一条页脚。宽 608px（38rem）、高上限 544px（34rem），超出部分由主体区自己滚，
点外部 / Esc 关闭；**不再占满窗口宽度**（2026-12-09 用户裁决，见 §14）。

> 下面的示意图只示意**内容与顺序**，不代表实际宽度：真实浮层是 608px 宽的窄面板，
> 四块全部竖向堆叠（`v_flex().w_full()`），chip 行自带 `flex_wrap()`。

```
┌ 分析引擎 ─────────────────────────────── DuckDB 2.0.1 · 单实例  ✕ ┐
│ ● 正常   内存 1.8 GB / 4 GB · 45%    溢写 0 B    临时表 12   会话 3（1 在跑）│
│                                                                  │
│ ── 资源限制（改动立即生效） ─────────────────────────────────────  │
│ 内存上限      [ 4 GB ▾ ]   提示：改小不会释放已占内存              │
│ 语句超时      [ 30 秒 ▾ ]                                          │
│ 溢写上限      [ 跟随磁盘（90%） ▾ ]                                │
│ 线程         8（跟随 CPU 核数，只读）                              │
│                                                                  │
│ ── 内存去向（16 个 tag，只列非零） ──────────────────────────────  │
│ 表数据 1.2 GB ▍ 哈希表 300 MB ▍ 排序 120 MB ▍ 其它 180 MB         │
│                                                                  │
│ ── 任务（会话 / 语句） ──────────────────────────────────────────  │
│ 名称        角色   状态      当前语句            查询   最近使用    │
│ 查询 1 结果  用户   ● 运行中  SELECT ... FROM ...  42    3 秒前  [取消]│
│ 数据对象     进程   ○ 空闲    —                   7     2 分钟前 [关闭]│
│                                           [全部关闭]              │
│                                                                  │
│ ── 库与临时存储 ────────────────────────────────────────────────  │
│ analytics   12.4 MB（项目分析库）   memory 220 MB                   │
│ 溢写文件 0 个 · 0 B      临时目录 .rds/tmp       上限 90% 可用磁盘   │
│                                                                  │
│ 上次刷新 20:19:03   [刷新]                        [打开设置 · 洞察]│
└──────────────────────────────────────────────────────────────────┘
```

### 2.1 健康度一行（最重要）

| 元素 | 数据 | 呈现 |
| --- | --- | --- |
| 状态灯 | 由 `占用率` + `溢写` 推出 | `● 正常` / `● 偏高` / `● 危险` / `● 未启动` |
| 内存 | `used / limit`（`memory_stats().database_bytes` / `limit_bytes`） | `1.8 GB / 4 GB · 45%` + 细进度条 |
| 溢写 | `Σ duckdb_memory().temporary_storage_bytes` | `0 B` / `640 MB`（非零即变色） |
| 临时表 | `memory_stats().table_count` | `12` |
| 会话 | `sessions().len()` + `running` 数 | `3（1 在跑）` |

判定（纯函数，可单测）：

```
ratio = used / limit
危险  = ratio >= 0.85 或 溢写 >= 1 GB
偏高  = ratio >= 0.60 或 溢写 > 0
正常  = 其余
未启动 = instance.current() 为 None
```

颜色全部取主题 token：危险 `theme.colors.danger`、偏高 `theme.colors.warning`、正常 `theme.colors.success`、未启动 `theme.colors.muted_foreground`。

### 2.2 资源限制（可改）

| 控件 | 预设 | 写入 | 立即生效 |
| --- | --- | --- | --- |
| 内存上限 | 512 MB / 1 / 2 / 4 / 8 GB / 自定义 MB | `insight.memory_limit_mb`（service 已限定 256–16384） | `SET memory_limit` |
| 语句超时 | 0 / 5 / 10 / 30 / 60 / 120 秒 | `insight.statement_timeout_ms` | `AnalysisInstance::set_timeout_ms` |
| 溢写上限 | 跟随磁盘（90%，默认）/ 2 / 4 / 8 / 16 GB / 自定义 | **新增** `insight.max_temp_size_gb`（0 = 跟随磁盘） | `SET max_temp_directory_size` |
| 线程 | 只读展示 `current_setting('threads')` | — | — |

写链路统一走 `settings::bridge::write_scalar(key, value, Some(window), notify, host_changed, cx)`，与设置页同一入口；面板不自己 `SET`，避免两处写。

**必须在界面写的一句话**：`改小不会释放已占用的内存，只会让新内存分配更早溢写到磁盘`（源码与既有注释一致，不写会像没生效）。

### 2.3 内存去向

`duckdb_memory()` 16 个 tag → 中文标签（映射写死在一张表里）：

`BASE_TABLE 表数据`、`HASH_TABLE 哈希表`、`ORDER_BY 排序`、`WINDOW 窗口函数`、`PARQUET_READER Parquet 读取`、`CSV_READER CSV 读取`、`ART_INDEX 索引`、`COLUMN_DATA 列数据`、`METADATA 元数据`、`OVERFLOW_STRINGS 超长字符串`、`IN_MEMORY_TABLE 内存表`、`ALLOCATOR 分配器`、`EXTENSION 扩展`、`TRANSACTION 事务`、`EXTERNAL_FILE_CACHE 外部缓存`、`OBJECT_CACHE 对象缓存`。

只列 `memory_usage_bytes > 0` 的；超过 4 个就合并成「其它」。每个带一条同色细条（宽度 = 该项 / 已用）。

### 2.4 任务（会话 / 语句）

列：`名称`、`角色`（用户 / 进程 / 系统，来自 `SessionRole`）、`状态`、`当前语句`（截断 48 字，hover 全文）、`查询数`、`最近使用`（相对时间）、行操作。

- 「取消」只对 `running` 的行出现，调 `interrupt_conn(id)`；文案「只中断这一条语句，会话还能继续用」。
- 「关闭」调 `close_session(id)`；有 TEMP 表的会话要先确认：「这条会话的临时表会一起消失」。
- 「全部关闭」= `close_all_sessions`，二次确认，说明编辑器里的结果集会失效。
- 空态：`没有任何会话——查询一次就会自动建一条`。

### 2.5 库与临时存储

- `pragma_database_size()` 每库一行：`database_name` → 中文别名（`analytics` 项目分析库、`memory` 临时表所在），显示 `database_size`，悬停看 `used_blocks / total_blocks / wal_size`。
  全局库 `rds_global` 已于 2026-12-10 退役，不再出现在这一行（只给真实存在的 catalog 留中文名）。
- `duckdb_temporary_files()`：文件数 + 合计体积。
- 临时目录路径 + 上限（同一份设置值）。
- **不提供「清理临时文件」按钮**：DuckDB 没有公开的手动清理 API，做了就是假按钮。

### 2.6 页脚

`上次刷新 HH:MM:SS` + `刷新` + `打开设置 · 洞察`（跳设置页并定位 insight 分区）。

## 3. 状态栏入口

- 位置：原来「连接：{name}」的位置（`actions.rs:394–398/524`），**连接字样整体删除**（编辑器状态栏已有连接信息，底栏这枚是重复）。
- 文案：`分析引擎：就绪` / `分析引擎：1 条查询` / `分析引擎：未启动`。
- 前面一枚 `IconName::Database`（或现有引擎图标），尺寸/间距对齐旁边 LSP chip。
- tooltip：`内存 1.8 GB / 4 GB · 临时表 12 个`。
- 点击：`Popover::new("engine-health-popover").anchor(Anchor::BottomLeft).trigger(Button)`（`Anchor::BottomLeft` = 向上开、与按钮左沿对齐）；触发元素必须是 `Button`（`Popover::trigger` 的 `T: Selectable` 约束），故 chip 为 `Button::new("engine-health-chip").xsmall().custom(...)`，与旁边 LSP chip 同款。
- 取数只用 `AnalysisInstance::current()`（不 I/O），chip 每帧可读；状态从最近一次快照取，没有快照就是「就绪/未启动」。

## 4. 数据通路

### 4.1 引擎侧新增（`crates/engine`）

```
src/duckdb/probe.rs        // 新增
    pub struct EngineSnapshot {
        pub taken_at_ms: u64,
        pub memory: MemoryStats,             // 复用现有
        pub tags: Vec<TagUsage { tag, bytes, spill_bytes }>,
        pub databases: Vec<DbSize { name, size_text, wal_text, used_blocks, total_blocks }>,
        pub temp_files: Vec<TempFile { path, size }>,
        pub settings: EngineSettingsView { memory_limit_text, temp_dir, max_temp_text, threads },
        pub sessions: Vec<SessionInfo>,      // 含运行态
    }
    impl AnalysisInstance { pub fn snapshot(&self) -> Result<EngineSnapshot, CoreError> }

src/duckdb/instance.rs     // 改
    SessionInfo += { role, running, running_sql, running_since_ms }
    AnalysisSession += running_sql: Mutex<Option<RunningQuery>>
    run_with_timeout: 置/清 RunningQuery（只在内存原子，不加锁竞争）
```

快照在 **`control` 连接**上跑（`control: Mutex<Connection>`，文档写明「不承载用户查询」），因此**不会被用户正在跑的长查询阻塞**。一次快照 4 条短 SQL：

```sql
SELECT current_setting('memory_limit'), current_setting('temp_directory'),
       current_setting('max_temp_directory_size'), current_setting('threads')
SELECT * FROM duckdb_memory()
SELECT * FROM pragma_database_size()
SELECT * FROM duckdb_temporary_files()
```

加 `memory_stats()`（已有）与会话列表（纯内存读）。

### 4.2 UI 侧新增（`crates/workbench`）

```
src/components/engine_health/mod.rs      // 入口：engine_popover(read_only, workbench, trigger)
src/components/engine_health/view.rs     // EngineHealthView：持有快照 + 轮询
src/components/engine_health/format.rs   // 纯函数：bytes→人话、状态分档、tag 中文名
src/components/engine_health/sections.rs // 四块的渲染
src/view/status.rs                       // 新增 engine_chip_text()（纯函数，可测）
src/view/actions.rs                      // 用 engine chip 换掉连接文本
```

打开流程：

```
engine_popover(read_only, workbench, trigger) {
    let slot: Rc<RefCell<Option<Entity<EngineHealthView>>>> = Rc::new(RefCell::new(None));
    Popover::new("engine-health-popover")
        .anchor(Anchor::BottomLeft)          // 状态栏贴底边：向上开
        .overlay_closable(true)
        .on_open_change(move |open, window, cx| {
            if *open {
                let view = cx.new(|cx| EngineHealthView::new(window, cx, read_only));
                view.update(cx, |view, cx| view.ensure_poll(cx));   // 先采一次，打开即有数
                *slot.borrow_mut() = Some(view);
            } else {
                *slot.borrow_mut() = None;                            // 关掉即释放
            }
        })
        .trigger(trigger)
        .content(move |_state, _window, cx| panel(&entity, workbench, cx))
}
```

轮询（照洞察工具栏 `insight_view/state.rs:285–295`）：

```
executor.spawn(async move {
    loop {
        let stats = executor.spawn(|| instance.snapshot()).await;   // 后台线程
        if weak.update(cx, |view, cx| { view.apply(stats); cx.notify() }).is_err() { break }
        executor.timer(Duration::from_secs(2)).await;
    }
}).detach();
```

实体随浮层一起释放（关闭时槽位清空 → 实体丢弃 → `Weak` 升级失败 → 循环退出），无需显式停。

## 5. 交互细节

| 场景 | 行为 |
| --- | --- |
| 引擎未启动（`current()` 为 None） | 空态卡：`分析引擎会在第一次查询时自动启动` + `[现在启动]`（后台调 `instance()`，成功后刷新） |
| 快照失败 | 顶部黄条：`读数失败：{原因}`，保留上一份快照并标注 `数据停在 HH:MM:SS` |
| 改限制时引擎在跑 | 允许；写设置成功 → 下一次快照即可看到新上限；失败 → 行内红字（不弹 toast） |
| 关闭浮层 | 点外部 / Esc / 再点 chip（组件记账）；页脚「打开设置 · 洞察」先 `PopoverState::dismiss` 再跳页，免得设置页压在浮层上 |
| 项目切换 | 面板标题下小字显示当前项目库名（`analytics`），切项目后下一次快照自然变 |
| 查询在跑 | chip 与状态灯同时显示「忙」；面板不抢焦点 |

## 6. 为什么不是别的形态

- **不做独立窗口**：这是低频巡检，贴 chip 弹出的浮层更贴近「从底栏点出来的东西」，也符合用户「向上弹出」的要求。
- **不用底部满宽 `Sheet`**（2026-12-09 起）：`Placement::Bottom` 是 `bottom_0().left_0().right_0()`，横向必然吃掉整个底边；用户要求「区域不应该完全填充」。
- **不塞进设置页**：设置页是「配置」，这里是「体检 + 紧急处置」，混在一起会让设置页变成仪表盘。
- **不复用洞察工具栏那块**：那块是给洞察视图用的常驻小字（`内存 X / 上限 · 临时表 N`），没有处置能力，也没有会话/语句维度。

## 7. 改动清单与提交计划

分支 `feat/engine-health-sheet`，一刀一 commit：

1. `feat(engine): 会话暴露角色与运行态（含当前语句）`
   - `instance.rs`：`SessionInfo` 加 4 字段、`AnalysisSession` 加 `running_sql`、`run_with_timeout` 置/清；单测：置位/清位/超时中断也清。
2. `feat(engine): 分析实例内省快照（control 连接）`
   - `probe.rs` + `InstanceSnapshot` 类型；单测：临时实例上跑一遍，断言 16 个 tag、库列表、临时文件返回结构正确。
3. `feat(settings): 临时溢写上限设置项`
   - `registry/entries/insight.rs` 新增 `insight.max_temp_size_gb`（0 = 跟随磁盘，预设 2/4/8/16 GB）；`service/insight.rs` 加 sink；`duckdb_host.rs`/装配层接 `SET max_temp_directory_size`；文档 `docs/architecture/settings/` 回口。
4. `feat(workbench): 分析引擎健康度 Sheet`
   - `engine_health/*` 四块 + 轮询 + 纯函数单测（bytes/阈值/chip 文案）。
5. `feat(workbench): 底栏改为分析引擎入口`
   - `actions.rs` 删连接文本、加 engine chip；`status.rs` 加 `engine_chip_text`；单测：三态文案。
6. `docs(ui): 状态栏分析引擎面板`
   - 本文件升为定稿 + `docs/architecture/ui/status-bar-analysis-engine.md` 关联 `analysis-instance-sessions.md` 的会话语义。

## 8. 验收（必须实测到的）

1. 无项目/无连接启动，底栏显示`分析引擎：未启动`，点开空态正确。
2. 跑一条长查询：chip 变「1 条查询」，Sheet 任务行显示语句前 48 字，点「取消」后查询中断、会话仍可用。
3. 内存上限从 4 GB 改 2 GB：设置页同步变 2 GB；再跑大查询出现溢写，健康度从正常转偏高。
4. 关一条有 TEMP 表的会话：出现二次确认；确认后 `rds_tmp` 里对应表消失。
5. 关闭 Sheet 后 5 秒内 CPU 无持续占用（轮询已停）。
6. 只读模式（无写锁）：面板照常可看；改设置被拒时给出「只读项目不能改」的行内提示。

## 9. 附录：实测与事实

（保留 v2 的结论，供实现时对照）

- vendored `third_party/duckdb/2.0.1/duckdb.dll`，`SELECT version()` = `v2.0.1`。
- `duckdb_memory()` 16 行 × `tag/memory_usage_bytes/temporary_storage_bytes`；`duckdb_temporary_files()` = `path/size`；`pragma_database_size()` 9 列；`duckdb_databases()` 11 列；`duckdb_process()` **不存在**。
- 默认：`memory_limit` 12.5 GiB、`max_temp_directory_size` = 可用磁盘 90%、`threads` = 8。
- 现有读数接口：`DuckDBManager::memory_stats()`（上限 / 逻辑大小 / 临时表数），洞察工具栏 5s 轮询、数据对象面板刷新时各取一次。
- 现有设置项：`insight.memory_limit_mb`（256–16384，Immediate）、`insight.statement_timeout_ms`（Immediate）、`insight.work_set_limit`、`insight.status_usage`。
- 承载容器（2026-12-09 起）：`Popover` + `Anchor::BottomLeft`（状态栏贴底边，向上开、与按钮左沿对齐）；开合由组件记账（非受控），关闭走 `PopoverState::dismiss`。
- ~~Sheet：`Placement::Bottom` 时 `size` 是高度、0.15s 滑入、`overlay` 默认 true；打开入口 `window.open_sheet_at`；关闭 `window.close_sheet`。~~ → 已弃用，理由见 §14。
- 会话：`control` 连接专供建会话/挂载/维护，不承载用户查询 → 快照不会被长查询卡住。

### 9.1 溢写上限（`max_temp_directory_size`）实测补充（2026-11-28）

探针：`.rds/tmp/probe_globals.py`（进程内 `duckdb` python 模块，非本项目进程；库为同一份 `2.0.1` dll）。

1. **实例级生效、跨连接可见**：在连接 A 上 `SET max_temp_directory_size='2GB'`，连接 B 立刻读到 `2GB`
   —— 与 `memory_limit` 一样是数据库实例级设置，不是连接级。
2. **`SET ...='90%'` 是 Parser Error**：该参数只认 `KiB/MiB/GiB/TiB` 字面量，不接受百分比；
   所以「跟随磁盘（默认 90%）」只能靠 `RESET max_temp_directory_size` 恢复，不能靠写回 `'90%'`。
3. **`RESET` 同样跨连接生效**：A 上 RESET 后，B 读回 `90% of available disk space`。
4. **`SET GLOBAL` 语法可用**：`SET GLOBAL max_temp_directory_size='2GB'` 与不带 GLOBAL 行为一致
   （本项目仍用不带 GLOBAL 的写法，与既有 `SET memory_limit` 保持一致）。
5. **回读是近似文本**：写 `2GB` 后 `current_setting` 打印为 `1.8 GiB`（二进制进位），
   因此面板**字节口径**以 `current_setting` 文本解析出的字节数为准（`max_temp_bytes` 可空 = 百分比口径）。

## 10. 实现回口（相对 §2–§7 的差异，落码时定下）

| 项 | 本文原计划 | 实际实现 | 为什么 |
| --- | --- | --- | --- |
| 引擎侧文件 | `src/duckdb/probe.rs` | `src/duckdb/health.rs`（`pub mod health`） | `mod probe;` 已被「文件探查」目录占用，不重名 |
| 快照类型 | `DbSize { size_text, wal_text … }` | `DatabaseSize { bytes, wal_bytes, used_blocks, total_blocks }` | 字节给前端统一转人话；文本字段无法比较/累加 |
| 设置写链路 | `settings::bridge::write_scalar(...)` | `SettingsService::set_memory_limit_mb / set_statement_timeout_ms / set_max_temp_size_gb` | 与设置页同一份 getter/setter + 同一 sink；`bridge` 是页面侧入口，面板不绕页面 |
| 关闭会话确认 | 「有 TEMP 表才确认」 | **一律二次确认**（文案说明会清理临时表） | 引擎侧没有廉价「这条会话有没有 TEMP 表」判据；宁可多一次点击，不做假判据 |
| 全部关闭 | `close_all_sessions` | 逐条 `close_session`，**跳过 `SessionRole::System`** | 系统会话是全局迁移的唯一写入通道，关掉会打断归档/迁移 |
| chip tooltip | `内存 X / 上限 · 临时表 N` | 只保留图标 + 文案（无 tooltip） | 0.10 里 `Div::tooltip` 要 `Fn(&mut Window,&mut App)` 闭包，不值得为一句提示多建实体 |
| 语句超时读数 | 期望读引擎生效值 | 只显示设置值（`insight.statement_timeout_ms`） | 语句超时是引擎侧包装参数（本项目 `run_with_timeout`），DuckDB 无对应 `current_setting` 可读 |
| 内存「当前值」对照 | 不涉及 | 设置值与快照生效值不一致时，线程行补一句「引擎生效 X（设置 Y）」 | 不藏矛盾：设置改了但引擎没重启/没应用时要看得见 |
| 底栏取数 | chip 每帧读 `current()` | 同 | `current()` + `sessions()` 都是纯内存读，不发 SQL |
| 轮询节拍 | 2s | 2s；开面板先立刻采一次，「刷新」可手动补采 | 打开即有数；刷新不打断节拍 |
| 只读项目 | 改设置被拒 + 行内提示 | 同；读全部照常（含会话列表） | `Shared.project_ui.read_only` 在打开时传入面板 |

## 11. 落地留档（分支 `feat/engine-health-sheet`）

| 刀 | 提交 | 内容 |
| --- | --- | --- |
| 1 | `87cf35b7` | `feat(engine)` 会话暴露角色与运行态（`RunningQuery` + 当前语句前三段，`RunningSqlGuard` 保证提前返回也清位） |
| 2 | `f4967bbe` | `feat(engine)` `duckdb::health` 内省快照 + `control_connection()` + `set_max_temp_size_gb()` + `parse_human_size` 提权 |
| 3 | `200a514a` | `feat(settings)` `insight.max_temp_size_gb` 设置项与 sink 接线（含装配时兜底对齐） |
| 4 | `657d7d29` | `feat(workbench)` `components/engine_health/` 面板（format / view / sections） |
| 5 | `858dd293` | `feat(workbench)` 底栏「连接：{name}」→「分析引擎」入口 |
| 6 | `5b116996` | `docs(ui)` 设计升定稿 + §9.1 溢写实测 + §10 实现回口（本文件） |

另有一次收尾提交 `8abfd335`：`mod.rs` 注释与真实导出口径对齐、删掉未使用的 `engine_sessions_text`
（不留 `#[allow(dead_code)]` 的死代码）。

验证口径（本地实测，2026-11-28）：

- `cargo check -p rds-workbench`：`EXIT=0`，本次涉及 crate **零 warning**（`.rds/tmp/check-workbench-4.log`，warning 计数 0）。
- `cargo test -p rds-workbench --lib engine_health -- --test-threads=1`：`8 passed; 0 failed`（`.rds/tmp/test-engine-health-3.log`）。
- 主树同时有另一会话的并行改动（`connection_dialog` / `result_panel` / `data_objects` 等），本线未 stage、未 commit 其任何文件。
- 未做：真机目视验收（按项目约定需用户授权启动程序后自查，对应 §8 的 6 条）。

## 12. 评估记录：社区扩展 `sazgar`（2026-11-29，结论=不采用）

**这是什么**（官方页 + 仓库 README，`https://duckdb.org/community_extensions/extensions/sazgar`、
`https://github.com/Angelerator/Sazgar`，MIT / 纯 Rust / v1.1.0）：25 个**表函数**，分两组——
① **OS 层系统监控**（`sazgar_memory/cpu/disks/load/processes/ports/docker/services/uptime/gpu`…）；
② **远程查询路由**（`sazgar_target/route/targets`，走 PostgreSQL 线协议 + SQLGlot 方言翻译，
不传 `remote_query` 时**依赖本机 Python**（`pip install duckdb / sqlglot`））。

**实测（vendored 2.0.1 + windows_amd64，脚本 `.rds/tmp/probe_sazgar.py`，`extension_directory`
指向 `.rds/tmp/extdir`，未写用户 `~/.duckdb`）**：

```
SELECT version()                       -> v2.0.1
INSTALL sazgar FROM community          -> ERROR: IO Error: Failed to install 'sazgar'
   The file was built specifically for DuckDB version 'v1.5.6' and can only be loaded with
   that version of DuckDB. (this version of DuckDB is 'v2.0.1')
LOAD sazgar                            -> ERROR: Extension ... not found.
                                          Candidate extensions: "azure","spatial","postgres","legacy_parser","postgres_scanner"
duckdb_extensions() WHERE name='sazgar'-> 0 行
```

即：**2.0.1 没有产物，装不上**。`description.yml` 写的下限是 `1.5.6+`，社区页兼容矩阵只覆盖 1.5.x。

**逐块对照（左=本文要实现的能力，右=sazgar 能给什么）**

| 面板要的东西 | sazgar | 判断 |
| --- | --- | --- |
| 内存占用率 / 溢写字节 / 临时表数 / 会话数分档 | 只有 OS 的 RAM 与磁盘占用，没有 `duckdb_memory()` / `duckdb_temporary_files()` 口径 | 不能用 |
| 资源限制可改（内存上限 / 语句超时 / 溢写上限） | 不提供任何 setter，也没有新增 `SET` 项 | 不能用 |
| 内存去向 16 个 MemoryTag | 无 | 不能用 |
| 任务（会话 / 当前语句 / 取消） | `sazgar_processes()` 是 OS 进程表，不是 DuckDB 会话；无法取消查询 | 不能用 |
| 库与临时存储体积 | `sazgar_estimate(path)` 是「估路径下文件大小」，不是 `pragma_database_size()` | 不能用 |
| 临时目录所在磁盘剩余 | `sazgar_disks(unit)` 有 | **可借鉴，但不必装它** |

**为什么不采用**

1. **版本强绑定**：社区扩展按 DuckDB 版本编译，我们升一次内核（2.0.1 → 2.x）就得等对方重建；装了 1.5.6 的产物在 2.0.1 上直接被拒。
2. **离线交付冲突**：`INSTALL … FROM community` 需要联网；预置二进制还要处理签名/unsigned，桌面端不值得为几个 OS 指标加这条依赖链。
3. **能力方向错位**：它的一半价值是「远程查询 + 方言翻译」，与我们的 driver / 联邦层重复，且兜底依赖用户装 Python。

**如果以后要补「整机 / 进程」这一维度**（用户早先提过「类似简单任务管理器」），正路是
`sysinfo`：`Cargo.lock` 里已有 0.31.4（`zed-scap` 传递依赖，零新增下载），可离线读
**本进程 RSS / CPU% / 临时目录所在盘剩余**，与 §10 的「不做进程 RSS」并不冲突——
那是当时的取舍，要加就按「进程与磁盘」独立一块加，而不是引一个版本绑定的 SQL 扩展。

## 13. 评估记录：`table_inspector` 与原生 metrics（2026-11-29）

### 13.1 结论速览

| 候选 | 2.0.1 上可用性（实测） | 对面板的增量 | 结论 |
| --- | --- | --- | --- |
| 社区扩展 `sazgar`（§12） | 装不上（产物为 v1.5.6） | 0（只有「磁盘剩余」可借鉴） | 不采用 |
| 社区扩展 `table_inspector` | **可 INSTALL + LOAD**，有结果 | 表级字节归因、块级占用、列级压缩 | **暂不引入**（见 13.2.4） |
| `duckdb_available_metrics()`（原生） | 存在，95 行 | 0：它是指标**字典**，不含值 | 不作数据源 |
| `duckdb_live_query_metrics()`（原生） | 存在，每连接 8 计数器 | 0：本产物**恒为 `0`**（profiler 正在记录真值时也是 0） | 不作数据源 |
| profiler 输出（`enable_profiling='json'`，非表函数） | **有真值**：`io.total_bytes_read = 30416160` | 单条语句的 io / 扫描 / 溢写 / 分配内存 | 只作**按需剖析**通道，不进 2 s 轮询（见 13.3.3） |

面板「库与临时存储」一块继续用原生三件：`PRAGMA database_size`（库/块/WAL/内存）、
`duckdb_temporary_files()`（溢写文件）、`duckdb_memory()`（16 tag）。结论不变。

### 13.2 `table_inspector`

#### 13.2.1 是什么

官方页 `https://duckdb.org/community_extensions/extensions/table_inspector`（维护者
Andrewtangtang / dentiny 组织），4 个表函数：`inspect_storage()`（库文件 + WAL 字节）、
`inspect_database()`（每个附挂库/每张表的持久化字节与索引字节）、`inspect_block_usage()`
（块占用按 表数据 / 索引 / 元数据 / 空闲 拆分）、`inspect_column(table, column)`
（逐 row group 的分段压缩与压缩后字节）。不新增任何 `SET` 项。

#### 13.2.2 安装与体积（决定性成本）

```
INSTALL table_inspector FROM community   -> Success（联网下载）
LOAD   table_inspector                   -> Success
落盘：.rds/tmp/extdir/v2.0.1/windows_amd64/table_inspector.duckdb_extension
     46,233,622 字节（约 44 MB）；同名 .info 记 version=0.2.1 / source=community / sha256
```

即：**44 MB / 每个平台 / 每个 DuckDB 版本**各一份二进制，`.info` 里锁死
`v2.0.1/windows_amd64`，内核一升就必须换新。

#### 13.2.3 实测输出（脚本 `.rds/tmp/probe_table_inspector.py`，库 `.rds/tmp/inspector-probe.duckdb`，表 `t` 20 万行 × 2 列）

| 调用 | 结果 |
| --- | --- |
| 内存库 `inspect_storage()` | 0 行 |
| 内存库 `inspect_block_usage()` | `Invalid Input Error: inspect_block_usage() requires a persistent database file` |
| 文件库 `inspect_storage()` | `inspector-probe | database_file_bytes=2359296 | wal_file_bytes=0` |
| 文件库 `inspect_database()` | `inspector-probe | main | t | persisted_data_bytes=262144 | index_bytes=1617360` |
| 文件库 `inspect_block_usage()` | `table_data 262144 (11.1%, 1 block)` / `index 1835008 (77.8%, 7 blocks)` / `metadata 262144 (11.1%, 1 block)` / `free_blocks 0` / `total 2359296 (100%, 9 blocks)` |
| 文件库 `inspect_column('t','s')` | 2 个 row group；`compression=DICT_FSST`；`compressed_bytes=15528 / 244640`；`estimated_decompressed_bytes=NULL` |
| 同库 `PRAGMA database_size` | `2.2 MiB | block_size 262144 | total_blocks 9 | used_blocks 9 | free_blocks 0 | wal_size 0 bytes | memory_usage 1.0 MiB | memory_limit 12.5 GiB` |

#### 13.2.4 原生能不能替代？——表级归因不能

| 原生手段 | 实测结论 |
| --- | --- |
| `pragma_storage_info('t')` | 15 列（`row_group_id / column_name / column_path / segment_type / compression / block_id / block_offset / additional_block_ids …`），**没有字节列**；试 `sum(total_compressed_size)` 直接 Binder Error（该列不存在）→ 算不出表级字节 |
| `duckdb_tables().estimated_size` | 实测 `200000`，是**行数估计**，不是字节 |
| `PRAGMA database_size` | 只有库级总量（块数 / 空闲块 / WAL / 内存），没有表级或块级归属 |

所以「哪个表/哪个索引吃掉空间」确实是 `table_inspector` 独有。**但仍然暂不引入**，三条：

1. **离线交付**：`INSTALL … FROM community` 要联网；预置二进制要带 44 MB × 平台 × 内核版本，
   且社区扩展是 unsigned（需 `allow_unsigned_extensions`），桌面端为一屏附属信息付这个代价不划算。
2. **覆盖面窄**：4 个 storage 函数只对**持久库文件**有效；我们的分析引擎是内存库 + ATTACH 项目文件，
   内存库上 `inspect_storage()` 直接 0 行、`inspect_block_usage()` 直接报错——面板主场景用不上，
   只有「已 ATTACH 的 .duckdb 文件」这一段能受益。
3. **用户要的不是这个粒度**：§2 写的是「库与临时存储**体积**」，`PRAGMA database_size` +
   `duckdb_temporary_files()` 已经答完；「表级归因」是另一个问题，真要做得单独设计（是否只对
   ATTACH 文件库显示、是否随内核版本打包）。

留档：扩展目录指 `.rds/tmp/extdir`（未写用户 `~/.duckdb`），实测脚本与探针库都在 `.rds/tmp/`，可随时复验。

### 13.3 原生 metrics：`duckdb_available_metrics()` 与 `duckdb_live_query_metrics()`

#### 13.3.1 `duckdb_available_metrics()`：是指标字典，不是读数

`SELECT * FROM duckdb_available_metrics()` 在 2.0.1 上返回 **95 行 × 4 列**
（`metric_name / metric_type / description / unit`），按前缀分 **9 组**
（`.rds/tmp/probe_metrics_groups.py` 实测 `GROUP BY` 计数，合计 95）：

| 组 | 条数 | 代表项 |
| --- | --- | --- |
| `optimizer.*` | 48 | 优化器逐规则的耗时/改动数（最大的一桶） |
| `operator.*` | 11 | `operator.bytes_scanned`、`operator.cpu_time`、`operator.intermediate_rows/size_bytes`、`operator.extra_info` |
| `query.*` | 9 | `query.cpu_time`、`query.sql`、`query.total_time`、`query.total_rows_scanned`、`query.total_intermediate_size_bytes`、`query.total_row_groups_{scanned,to_scan}` |
| `storage.*` | 8 | `storage.checkpoint_latency`、`storage.write_to_wal_latency`、`storage.wal_replay_entry_count`、`storage.attach_load_storage_latency` |
| `io.*` | 6 | `io.total_bytes_read / written`、`io.total_read_time / write_time`、读写操作数 |
| `system.*` | 6 | `system.total_bytes_spilled`、`system.peak_temp_dir_size`、`system.total_memory_allocated`、`system.peak_buffer_memory`、`system.blocked_thread_time`、`system.peak_streaming_buffer_size` |
| `physical_planner.*` | 4 | 物理计划阶段耗时 |
| `planner.*` | 2 | 逻辑计划阶段耗时 |
| `parser.*` | 1 | 解析耗时 |

这 95 行里没有任何数值——它是**「有哪些指标可采」的目录**。取值只有两条路：
① profiler 输出（`enable_profiling='json' | 'query_tree'`）按语句聚合；
② `duckdb_live_query_metrics()` 的每连接实时计数器。两条都实测过，见下。

#### 13.3.2 `duckdb_live_query_metrics()`：有函数，但本产物不产数

结构：3 列 `connection_id(UBIGINT) / metric_name(VARCHAR) / metric_value(VARIANT)`，
每条连接固定 8 个计数器（`io.*` 6 个 + `system.total_bytes_spilled` + `system.total_memory_allocated`），
2 条连接 = 16 行。源码语义（`src/function/table/system/duckdb_live_query_metrics.cpp`）：
遍历 `ConnectionManager` 的连接列表，取 `connection->GetLiveQueryMetrics()`，注释原文
「the counters of each connection's current query, or of its most recent one if it is idle」——
**空闲连接也保留最近一条查询的计数**，这点设计上是有用的。

**读数陷阱（先踩了）**：`metric_value` 是 `VARIANT`，C API 的 `duckdb_value_varchar` 对它
取不出值（返回空指针 → 表现为 `NULL`）。必须 `metric_value::VARCHAR` 才是真值。改用 CAST 后
`typeof(metric_value)` = `VARIANT`、取值 `0`（不是 NULL）。

**实测（`.rds/tmp/probe_live_metrics{3,4,5,6,7}.py`，2 条连接，全部通过 `::VARCHAR` 读）**

| 场景 | `io.total_bytes_read` | `system.total_bytes_spilled` | 其他 |
| --- | --- | --- | --- |
| 空闲（未跑过查询） | 0 | 0 | 全 0 |
| 读 30 MB CSV 全表（`read_csv_auto`，1.2M 行）后 | **0** | 0 | 全 0 |
| 100M 行 `range` 聚合后 | 0 | 0 | 全 0（不涉 I/O） |
| `CALL enable_profiling(format:='no_output')` 后再读 30 MB CSV | **0** | 0 | 全 0 |
| 查询进行中（1.5s 重查询，100ms 轮询 16 次） | 0 | 0 | 全 0 |

旁证：`tracked_metrics` 在 `duckdb_settings()` 里显示 `[*]`，`current_setting('tracked_metrics')`
返回 `NULL`；**显式写入也不改变结果**——`SET tracked_metrics=['io.*']`、`SET tracked_metrics='["io.*","system.*"]'`
都 ACCEPT（`duckdb_settings()` 回读为 `[io.*]` / `[io.*, system.*]`），再读 CSV，计数器仍全 0。
（注：`SET tracked_metrics='io.*'` 会报 `failed to cast VARCHAR to VARCHAR[]`，必须写成数组字面量。）

**结论**：一次真实的 30 MB 文件扫描后 `io.total_bytes_read` 仍为 `0`，足以判定**这一版 2.0.1 产物里
live 计数器没有被填充**。它今天不能当面板数据源；面板继续用
`duckdb_memory()` / `duckdb_temporary_files()` / 会话表是正确选择。

#### 13.3.3 对照实验：profiler 输出「有真值」，同一时刻 live 计数器「仍是 0」

为排除「是不是 profiling 没开、所以计数器没被喂」这一可能，做了对照（脚本
`.rds/tmp/probe_profile_io.py`）：`CALL enable_profiling(format:='json')` +
`SET profiling_output='.rds/tmp/prof-io.json'`，然后跑同一条 30 MB CSV 全表扫描，读回 profile 文件。

profile JSON 里的真值（`io` / `query` / `system` 段）：

```
io.total_bytes_read        = 30,416,160     ← 正好等于那个 CSV 的字节数
io.total_read_operations   = 1
io.total_read_time         = 0.015941 s
query.total_bytes_scanned  = 30,416,160
operator(scan).bytes_scanned = 30,416,160
system.total_memory_allocated = 30,416,896
system.total_bytes_spilled = 0
```

而**同一个连接、同一个 profiler 刚写完这份真值**，紧接着查 `duckdb_live_query_metrics()`：
8 个计数器依然全 `0`。

这一组对照把两件事同时钉死了：

1. **指标系统本身是好的**——95 个指标大部分能在 profiler 输出里拿到真值（`query.*`、
   `io.*`、`operator.*`、`system.*`、`optimizer.*` 的逐规则耗时都在）。
2. **`duckdb_live_query_metrics()` 是死的**——不是「没开 profiling」「`tracked_metrics` 没配」
   这类用法问题，而是该产物里这条链路不产数。源码侧 `FileHandle::Read(QueryContext, …)`
   用 `GetTrackingProfiler(track_io, context)` 取 profiler（`track_io` 默认 `true`，
   只在压缩包装句柄里置 false），说明链路存在、只是没被喂数。

**对面板的处置**（不新增默认功能）：

- 面板的常规读数**不改**：全局内存/溢写/临时表继续走 `duckdb_memory()` /
  `duckdb_temporary_files()` / `PRAGMA database_size`，2 s 轮询零成本。
- 「每条语句的读盘/扫描/溢写」若要，唯一可用通道是 **profiler 输出文件 + 事后解析 JSON**：
  跑前 `CALL enable_profiling(format:='json')` + `SET profiling_output=<临时文件>`，跑完
  `SET enable_profiling=NULL` 收尾、解析该文件。代价是每条被剖析的语句写一个文件、profiling 有开销，
  **只适合「用户点一下『剖析这条语句』」的按需场景，不能挂在 2 s 轮询上**。
- 因此把它留成可选能力（尚未实现，未获授权不改码）：在任务行加「剖析」入口，按需开关 profiler、
  解析后把 `query.total_time / io.total_bytes_read / system.total_bytes_spilled /
  system.total_memory_allocated` 摊在面板上。

**后手**（不现在做）：升级 DuckDB 后重跑 `.rds/tmp/probe_live_metrics7.py`；若那时 live 计数器有非零值，
它比 profiler 文件更轻，可直接补进任务行（任务行已有 `running / current_sql / running_since_ms`，
只差这 4 个计数，且该函数原生、零依赖）。

## 14. 变更记录：承载容器由底部满宽 Sheet → 贴 chip 浮层（2026-12-09）

**用户原话**：「这两个 sheet 直接在按钮下方 简单弹窗即可，而不是靠近左侧，同时修改的还有 全局状态栏处分析引擎的设计，区域不应该完全填充」「我们 sheet 大小 高低 应该是合理的」。

**问题（读源码确认，非推测）**

| 事实 | 出处 |
| --- | --- |
| `Placement::Bottom` 的实现是 `bottom_0().left_0().right_0()` → 横向占满整窗 | `vendor/gpui-component/src/sheet.rs:207-212` |
| `Sheet` 自带 `flex_1 + overflow_y_scrollbar` 的满高滚动区，`size` 只能给一个高度 | `vendor/gpui-component/src/sheet.rs:236-244` |
| `Sheet` 四种 placement 全是边缘贴边，**无 anchor / offset**，做不到「贴某个按钮出现」 | 同上 |

**改法**

1. 入口 `open_engine_sheet(window, cx, …)` → `engine_popover(read_only, workbench, trigger)`：`Popover` +
   `Anchor::BottomLeft`（向上开、左沿对齐）+ `overlay_closable(true)`，开合交给组件记账。
2. 实体按需建：`on_open_change(true)` 里 `cx.new` 并把实体放进 `Rc<RefCell<Option<_>>>` 槽位；
   `on_open_change(false)` 清槽 → 实体丢弃 → 轮询持的 `Weak` 升级失败自然退出。
3. 尺寸：宽度 `PANEL_WIDTH = 38.0rem`（608px），高度上限 `PANEL_MAX_HEIGHT = 34.0rem`（544px），
   超出由主体区自己滚（替代 `SHEET_HEIGHT = 28.75rem`）。
4. 标题与页脚自绘（`Popover` 没有 `title` / `footer` 槽）：标题 = `分析引擎` + `{version} · 单实例`；
   页脚沿用 `sections::footer`，签名从 `&mut App` 收窄成 `&App`（`content` 每帧只有 `&App` 这一档），
   「打开设置 · 洞察」由 `window.close_sheet` 换成 `PopoverState::dismiss`。
5. 触发元素：自绘 `div#engine-health-chip` → `Button::new("engine-health-chip").xsmall().custom(...)`
   （`Popover::trigger` 要求 `T: Selectable`，元素侧只有 `Button` 实现），视觉与旁边 LSP chip 同源。

**版式影响评估**：`sections::body` 四块全部 `v_flex().w_full()`（无并排多列），chip 行已 `flex_wrap()`，
收窄到 608px 不会挤爆，也不需要改 `sections.rs` 的任何行结构。

**验证**：`cargo check -p rds-workbench --all-targets`（`-j 2`）通过、零 warning；
`cargo test -p rds-workbench --test a11y_roles`（4 passed）、`--test ui_contract`（10 passed）。
真机目视未做（按项目约定不擅自启动程序）。

**同一轮的另一处同源改造**（工具栏自定义面板，见 `toolbar-customize-unification.md` §19）：
右侧 Sheet 抽屉 → 贴「⋯」按钮下方的 `Popover`（`Anchor::TopLeft`）。两处都废弃了「用 Sheet 承载浮层」这条路。





## 15. 修复记录：打开即空白小方块（2026-12-11 真机反馈）

真机现象：状态栏看不到分析引擎面板，点 chip 只弹出一个约 26×40px 的空白圆角方块，「引擎扩展」
入口也随之不可见。截图对应 `p_3()`（12px 内距）撑出的空 `div` —— 内容确实为空。

### 15.1 根因（两条，均已实证）

| # | 问题 | 机制 | 位置 |
|---|---|---|---|
| 1 | 实体槽位每帧重建，面板永远读不到实体 | `engine_popover` 是**每次渲染都被调用**的装配函数，原来在函数体里 `Rc::new(RefCell::new(None))` 新建槽位。点击时 `on_open_change` 把实体写进**上一帧**那个 Rc，而本帧渲染的 content 闭包捕获的是刚新建的空 Rc → 走 `div().into_any_element()` 分支 | `crates/workbench/src/components/engine_health/view.rs` |
| 2 | 主体高度塌成 0 | 浮层根节点用的是 `max_h`（高度 auto），主体却写 `flex_1()`（`flex_basis: 0`）—— auto 高度容器里的 flex 增长没有可分配的剩余空间，主体高度为 0，只剩标题与页脚 | 同上 |

### 15.2 改法

1. 槽位进元素状态：`window.use_keyed_state("engine-health-slot", cx, |_, _| Rc::new(RefCell::new(None)))`，
   与 `Popover` 自己存 `PopoverState` 是同一套机制；读侧 `slot.read(cx).borrow().clone()`。
   `engine_popover` 因此多一个 `&mut Window` 参数，调用点（`render_status_bar`）本来就有 window。
2. 主体改 `max_h(ui::PANEL_BODY_MAX_HEIGHT)`（29rem，= `PANEL_MAX_HEIGHT` 34 减去标题行、页脚与两处
   `gap_2`）+ `overflow_y_scrollbar`，不再用 `flex_1`。高度随内容长、超线自己滚。
3. 触发容器补 `.flex_none()`：原来手搓 chip 带 `flex_none()`，换成 `Popover` 外壳后丢了，状态栏右区
   条目多时会被 flex 收缩挤没。

### 15.3 验证（headless 实证，非"应该没问题"）

在 `rds-toolbar-ui`（依赖最少的 crate）写了两条**同构最小复现**测试，跑完即删：

- 旧写法（每帧 `Rc::new` 槽位）→ 点击后 `debug_bounds("naive-panel")` **为 None**（复现空白）；
- 新写法（`use_keyed_state` 槽位）→ 点击后 `debug_bounds("keyed-panel")` **存在且宽度 > 300px**
  （20rem 内容宽度真的画出来了）。

两条均 PASS，证明「槽位跨帧」是这条链路成立的必要条件，且面板宽度不会塌成几十像素。

回归：`cargo check -p rds-workbench`（零 error 零 warning）、`cargo test -p rds-toolbar-ui`（6 passed）、
`cargo test -p rds-workbench --test a11y_roles`（4 passed）。

### 15.4 「引擎扩展」入口的现状（如实）

`Grep -n "引擎扩展" crates/` + `git log -S"引擎扩展" -- crates/workbench/src/components/engine_health`
的结论：**健康度面板从来没有过引擎扩展入口**（该路径历史零匹配）。引擎扩展管理面（清单 / 偏差 / 动作 /
审计四块）落在 `crates/workbench/src/panels/plugin_manager/extensions.rs`，入口是左 Dock「插件」页的
「管理」按钮 → 中央「插件管理」tab 里的**默认收起**区块（`show_extensions: false`）。

即：用户"入口也没有了"的直接原因是**面板空白**（面板里的东西一个都看不到）；面板本身不承载扩展入口。

**已落地（2026-12-11 下午，用户确认「请加一个入口吧」）**：页脚新增「能力扩展」按钮
（`engine-health-open-extensions`，与「打开设置 · 洞察」同排）→ 先 `popover.dismiss`，再
`shared.show_engine_extensions`。落点**三度改判**：先「右侧 Sheet（宽 42 rem）」，同日第三批
（用户：「这两个 sheet 从按钮处弹出，不要为了铺满而铺满」）改为「打开中央「插件管理」页 +
`expand_extensions`」，2026-12-18 定回**独立窗口**（`components/engine_capabilities.rs`）。
`expand_extensions` 已随旧浮层模块一起删除；现在这条路径和状态栏 chip 共用同一个窗口端口。
新增接线：`Shared::open_engine_extensions`（开窗 / 前置）+ `Shared::engine_extensions`（chip 摘要缓存）。
决策与落点见 `docs/architecture/plugin/engine-extensions.md` §16。

**同日第二批**：状态栏 `cap_chip`（`扩展 ?` / `扩展 · N 处偏差` / `扩展 N/M`）也补上了，排在
`engine_chip` 左侧（`.children(mock_chip).child(cap_chip).child(engine_chip)`）。数字走
`Shared::engine_extensions` 缓存，render 不 I/O：`claim_engine_extensions_probe()` 领一次 →
`cx.defer_in` → 后台 `summarize_engine_extensions()` → 写回 + `notify_host`；打开管理面时
`invalidate_engine_extensions()` 让下一帧重取（**调用点必须在 `on_open_change` 这类事件路径**，
放装配函数里会自激循环）。取数失败显示 `扩展 ?`，不假装「0 处偏差」。

**同日第三批（尺寸与形态）**：分析引擎浮层与「引擎扩展」浮层收进**同一组尺寸常量**，
"铺满感"取消——

| 常量（`engine_health/ui.rs`） | 旧 | 现 | 像素 |
|---|---|---|---|
| `PANEL_WIDTH` | 38.0 rem | **32.0 rem** | 512 |
| `PANEL_MAX_HEIGHT` | 34.0 rem | **28.0 rem** | 448 |
| `PANEL_BODY_MAX_HEIGHT` | 29.0 rem | **23.0 rem** | 368 |

都是 `max_h`（内容短则跟着变矮）+ 主体 `overflow_y_scrollbar`，不再是固定整高。
「引擎扩展」不再有 Sheet：改贴 chip 的 `Popover`（`Anchor::BottomLeft`）。详见
`docs/architecture/plugin/engine-extensions.md` §13.2。