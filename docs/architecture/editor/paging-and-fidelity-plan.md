# 分页与保真方案（内置四库）

> **⚠️ 已被 `../database/session-fetch-writeback-plan.md` 取代（2026-12-04）。** 本文的"keyset 优先 / 补游标"结论已作废：
> 持久游标已否决（`DECLARE … WITH HOLD` 会在开放时整份物化，是首屏变慢的元凶），
> 改为"服务端限行首屏 + SQL 窗口续取 + 客户端兜底 + 深翻转分析引擎"。仅作历史记录保留。

> 状态：待评审。范围：PostgreSQL / MySQL / SQLite / DuckDB 四个内置驱动的取数与翻页。
> 结论先行：**跨交互翻页不引入持久游标**；单次调用内（取全部 / 导出）用顺序流；跨交互优先 keyset，兜底 OFFSET，深翻设闸门。

---

## 0. 一句话结论

- **源库只被"一条语句"碰一次**是目标，但只在**单次调用**内成立（导出 / 取全部）。跨 UI 滚动的每次翻页本质上是一次新请求，不存在"零成本"。
- 因此把问题拆成两半：**调用内**（用游标/流，扫一次）与**调用间**（用 keyset / OFFSET，每次一条 SQL）。
- 五家竞品**没有一家**用跨交互持久游标做翻页；我们不发明第六种。

---

## 1. 我方现状（逐条可核）

| # | 事实 | 位置 |
|---|---|---|
| 1 | 档位：首屏 500、续取 500、单结果集上限 1,000,000 行 | `crates/driver/src/fetch.rs:223-241` |
| 2 | 「取全部」双闸门：100 万行 ∧ 256 MiB | `crates/engine/src/services/fetch_exec.rs:57-70` |
| 3 | 默认执行只取**首屏 500**（`cap = Some(row_cap(500))`） | `crates/engine/src/services/sql_service.rs:778-783` |
| 4 | 滚动翻页 = 原查询 + `after_row` → 引擎套窗口 `SELECT * FROM (Q) rds_segment LIMIT n OFFSET m` | `sql_service.rs:216-232`、`862-880` |
| 5 | 套窗口的理由与代价，代码里已自认：四驱动"一次拿全"，持游标要改四份 + sqlite/duckdb 语句借连接（自引用）；代价是每段重跑、ORDER BY 不稳会重复/跳行 | `sql_service.rs:216-222` |
| 6 | `fetch()` 循环用 `FetchOp::Next{offset}` 逐页调驱动 | `fetch_exec.rs:396-417` |
| 7 | 只有 PG 实现了 `CursorSession`（`DECLARE … CURSOR WITH HOLD` + `FETCH FORWARD want+1`） | `crates/driver/src/native/postgres_native.rs:1697-1783` |
| 8 | 其余三库默认 `cursor_session() = None` | `crates/driver/src/traits.rs:408` |
| 9 | MySQL 每页重新 `query_iter` 再 drain 到 offset（注释自认"服务端全跑"） | `crates/driver/src/native/mysql_native.rs:899`、`942` |
| 10 | SQLite / DuckDB 每次 `prepare + query` 后循环跳到 offset；连接是 `Arc<Mutex<Connection>>` 单条 | `sqlite.rs:680-720`、`duckdb.rs:874`、`sqlite.rs:262`、`duckdb.rs:207` |
| 11 | 筛选/排序下发已有实现：包 `rds_filtered`、去顶层 LIMIT、ORDER BY 提到外层 | `crates/sql/src/filter.rs:67-112` |
| 12 | 结果集已带 `key_columns`（主键）与落表（96 MiB 阈值，`tmp_q_`） | `crates/result_panel/src/store/entry.rs:353` |

**由此得到的关键事实**：当前架构下，滚动到第 N 页的成本是 `O(N×500)` 次源库扫描；「取全部」是一次调用内跑 `2000` 次语句（1,000,000 / 500）。

---

## 2. 五家竞品对照（全部读源码核过）

| 竞品 | 跨交互翻页怎么做 | 一致性处理 | 代价 |
|---|---|---|---|
| **DBeaver** | 每次滚动 `readNextSegment` → `runDataPump(offset=已加载行数, maxRows=段)`；`REREAD_ON_SCROLLING` 默认 true → 从第 0 行重读；`RESULT_SET_MAX_ROWS` 默认 200 | 重读=强一致，但慢 | 每页 O(n) 重读到 offset |
| **dbdelve** | `paged()` 只对 SQL Server 改写 `LIMIT→OFFSET…FETCH`；**无 ORDER BY 时追加 `ORDER BY (SELECT NULL), <主键…>`**，注释明写"没有全序服务端可能把同一行给两页"；改排序/改 limit 时 offset 归零 | 靠强制全序 | OFFSET 扫描 |
| **dbflux** | `fetch_next_rows` 用 `limit = 已加载 + page` **重跑整条查询**；`append_next_rows` 用 `rerun.rows[..loaded] == result.rows` 前缀比对，不一致就整体替换 | 前缀比对发现漂移 | OFFSET 扫描 ×2 内存 |
| **tablex** | 页码式 `offset/limit`（`pagination.offset()/page_size()`）；非可翻页语句**禁止 offset > 0、绝不重跑** | 页内一致 | 深翻平方代价（自认） |
| **rustgrid** | `PageRequest{page, page_size, order_by, filter}` → 服务端 `ORDER BY/WHERE + OFFSET`，默认每页 `COUNT(*)` | 无 | OFFSET 扫描 |

**共性**：全部是"无状态重跑"；没有一家持有跨交互游标。差别只在「怎么保证顺序」与「发现漂移后怎么处理」。

---

## 3. 三条路线的账

| 路线 | 源库扫描 | 内存 | 一致性 | 工程风险 |
|---|---|---|---|---|
| **A. OFFSET 重跑**（现状） | 每页 O(offset) | 只存已加载行 | 漂移（可标注） | 无（已上线） |
| **B. keyset（seek）** | 每页 O(log n)，走索引时 | 同上 | 同一全序内不重不漏 | 需要可证明的全序键 + SQL 改写 |
| **C. 持久游标**（跨交互） | 扫一次 | 同上 | 最强 | 每结果集占一条连接；自引用靠 worker；事务可见性；导出要读完；五库各一份实现 |

C 被否决的硬理由（不是偏好）：

1. 每文档 ≤5 份结果集 → 最多 5 条连接被长期占用；MySQL 的流式结果还会让服务端保持结果集。
2. 事务可见性：显式事务内的查询只有原连接看得见未提交数据，第二连接必然看到旧快照 —— 这是**真失真**。
3. 导出语义：导出 = 全部结果集，必须把游标读到底；此时游标与"边看边翻"互相争用。
4. 五家竞品无一采用，我们没有充分证据证明收益大于上面三条代价。

**结论：A 做兜底、B 做主路、C 只用于单次调用内部（游标 open→N 页→close，不跨请求）。**

---

## 4. 选定方案

### 4.1 决策树

```
执行一条 SELECT
├─ 用户点了「取全部」/ 导出
│   └─ 单次调用内：open_cursor → fetch×N → close（不跨请求）
│       PG 已有；SQLite / DuckDB / MySQL 补齐
└─ 普通执行（首屏 500）
    ├─ 用户滚动 → 取下一段
    │   ├─ 可证明全序键（见 4.2）→ keyset 谓词
    │   └─ 否则 → OFFSET 窗口（现状），界面标「重跑·可能漂移」
    └─ offset 超过闸门（默认 100,000 行）→ 提示「加过滤条件或取全部落表」
```

### 4.2 keyset 的准入条件（全部满足才用，任一不满足立刻退回 OFFSET）

1. 单条 `SELECT`，能被现有 tokenizer 定位顶层 `ORDER BY` / `LIMIT`（`filter.rs` 的能力边界）。
2. 排序列在**输出列**里可见（外层子查询引用得到）。
3. 排序列 + 追加的 tie-break 能构成**全序**：tie-break 取结果集 `key_columns`；无主键则不启用。
4. 键列**不允许 NULL**（NULL 在四库排序位置不一致，行值比较也失效）。任一可空列 → 不启用。
5. 方向一致：全 ASC 或全 DESC（混合方向的行值比较要逐列翻转，第一版不做）。

谓词形状（ASC）：

```sql
SELECT * FROM (<原查询，去顶层 LIMIT/OFFSET>) AS rds_page
WHERE  (k1 > $1)
   OR  (k1 = $1 AND k2 > $2)
ORDER BY k1, k2
LIMIT 500
```

`k1..kn` 取**上一页最后一行的键值**，随结果集保存（`ResultEntry` 增 `last_key: Option<Vec<CellValue>>`）。

### 4.3 单次调用内的游标（T1）

只服务两件事：`fetch_all` 与导出。不跨请求、不跨 UI 交互，所以：

- 没有事务可见性问题（该路径本就限定"非事务、只读"，`sql_service.rs:771-772`）。
- SQLite / DuckDB 需要**第二条连接**（同文件）；`:memory:` 与 `from_connection` 无法开第二条 → 返回 `None`，退回现状。
- MySQL 提前停止（到 cap）时，`QueryResult` 的 Drop 会把剩余数据读完丢弃 —— 该代价保留并如实标注，不假装省了服务端流量。

---

## 5. 失真与资源的口径（必须显示在界面上）

| 路径 | `Consistency` | 文案 | 备注 |
|---|---|---|---|
| 首屏 | Stable（本次无续取） | 无 | 现状已如此 |
| OFFSET 翻页 | Moving | 「分段取数：每段重跑查询，期间数据变化可能导致重复/漏行」 | 现状 `Applied` 已能表达，界面未展示 |
| keyset 翻页 | Stable | 「按主键续取：同一排序内不重不漏」 | 新增 |
| 单次调用游标 | Stable | 无 | PG 已有 |
| 深翻闸门 | — | 「已翻到 10 万行之后，建议加过滤条件或取全部落表」 | 新增 |

---

## 6. 分刀计划

| 刀 | 内容 | 验证 | 风险 |
|---|---|---|---|
| **K0（spike，不改产品码）** | 三件事各写一个一次性测试：① SQLite 同文件第二只读连接（含 WAL/rollback journal）；② DuckDB 同路径第二个 `Connection` 是否共享实例；③ MySQL `query_iter` 持有 + 提前 drop 的 drain 行为 | 三个测试的输出即结论 | 低 |
| **K1** | SQLite `CursorSession`：`path` 字段 + worker 线程（`blocking_recv`）+ 第二只读连接；内存库返回 `None` | 单测：翻页无重无漏、close 即释放、内存库退化 | 中 |
| **K2** | DuckDB `CursorSession`：复用 K1 骨架，连接来源按 K0 结论 | 同 K1 | 中 |
| **K3** | MySQL `CursorSession`：tokio task 持有 `PooledConn + QueryResult` | 真机：语句执行次数 1 次（对比现状 N 次） | 中 |
| **K4** | keyset 判定器（纯函数）：`crates/sql/src/keyset.rs` —— 给定 SQL + 输出列 + `key_columns`，答"能不能 keyset"并生成谓词 | 单测覆盖：无 ORDER BY / 可空键 / 混合方向 / 有 LIMIT / 子查询 | 低 |
| **K5** | 接线 keyset：`after_row` 路径优先 keyset，失败回 OFFSET；`ResultEntry` 存 `last_key` | 引擎级：SQLite 造 5000 行，翻 3 页无重无漏 | 中 |
| **K6** | 深翻闸门 + 文案 + 一致性标签 | 界面截图 + 状态行文本 | 低 |

**K1-K3 与 K4-K6 互不依赖**，可并行；建议先 K0，再 K1（唯一可完全离线验证的一刀）。

---

## 7. 明确不做

1. **跨交互持久游标**（第 3 节 C）——理由已列，不做。
2. **客户端内存排序/筛选**——继续一律下发源库 SQL（`filter.rs` 已是这条路的实现）。
3. **Arrow 页租约**（tablex 形态）——需要驱动常驻 + 页生命周期，与落表档重复。
4. **DBeaver 式 `REREAD_ON_SCROLLING`**——每页从第 0 行重读，O(n²) 且无收益。
5. **为翻页改用户 SQL 的语义**（加 ORDER BY 改变结果顺序）——只在"能证明全序"时加 tie-break，否则退回 OFFSET。

---

## 8. 验收清单

- [ ] 1,000,000 行「取全部」：源库语句执行次数 = 1（四库各测）
- [ ] 导出：结果与直接 `SELECT` 全量一致（逐行比对）
- [ ] keyset 翻 3 页：无重复、无漏行（含并发插入场景的边界说明）
- [ ] OFFSET 兜底：界面明确显示"分段重跑"
- [ ] 内存库 / `from_connection`：自动退回现状且不报错
- [ ] 5 份结果集并存：无连接饥饿（四库各测）
