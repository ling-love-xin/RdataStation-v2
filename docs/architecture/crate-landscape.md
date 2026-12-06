# crate 全景与结构性风险（2026-12 基线）

> 口径：本文只描述**当前代码事实**，每条结论都给出可复查的路径或命令。
> 与 `module-status.md` 的关系：那份台账记的是 333.7k 行 / 2000+ 测试，已明显过期；
> 本文是重新实测的基线，`module-status.md` 的更新另开一刀。

## 1. 统计口径

| 项 | 口径 |
|---|---|
| member 数 | `cargo metadata --no-deps` 的 `packages` |
| 文件数 / 行数 | `crates/**/*.rs`，行数 = 物理行（含空行与注释），不含 `target/` |
| 测试数 | 源码里 `#[test]` / `#[tokio::test]` 标注数（不含 `#[ignore]` 区分） |
| 依赖 | `cargo metadata --no-deps` 里 `dependencies[].path` 命中的工作区内部边 |

`crates/editor/` 是一个目录下的四个 member（model / ui / runtime / services），下表分开列。

## 2. 总量

- **35 个 member**，**1,487 个 `.rs`**，**608,051 物理行**，**5,482 个测试函数**
- 依赖图 **0 个环**；10 个叶子 crate（无内部依赖）：`cell`、`driver-sql`、`exec-channel`、
  `file-meta`、`ids`、`kernel`、`paths`、`property`、`sql`、`ui_guard`
- 入度最高：`rds-shared` 18、`rds-paths` 18、`rds-engine` 13、`rds-workbench-shell` 12
- 出度最高：`rds-app` 22、`rds-workbench` 17、`rds-engine` 8、`rds-scratchpad` 8

## 3. 分册体量

| crate | 文件 | 行 | 测试 |
|---|---:|---:|---:|
| workbench | 178 | 64,081 | 382 |
| result_panel | 56 | 54,665 | 443 |
| analytics_resource | 176 | 51,319 | 322 |
| app | 76 | 38,850 | 308 |
| insight | 98 | 38,283 | 241 |
| engine | 104 | 36,974 | 488 |
| database | 54 | 35,980 | 336 |
| mock | 67 | 35,201 | 191 |
| plugin | 60 | 32,270 | 408 |
| store | 53 | 30,419 | 213 |
| editor/ui | 117 | 28,284 | 235 |
| connection_dialog | 46 | 24,764 | 131 |
| driver | 56 | 22,706 | 216 |
| sql | 33 | 16,596 | 340 |
| editor/model | 64 | 14,599 | 323 |
| scratchpad | 15 | 13,888 | 49 |
| editor/services | 56 | 13,315 | 295 |
| settings | 60 | 12,937 | 49 |
| connection | 20 | 11,028 | 181 |
| project | 15 | 8,651 | 44 |
| shared | 22 | 7,390 | 99 |
| editor/runtime | 21 | 3,091 | 53 |
| workbench_shell | 8 | 2,635 | 16 |
| kernel | 4 | 2,039 | 20 |
| notification | 5 | 1,896 | 23 |
| paths | 4 | 1,163 | 15 |
| driver-sql | 4 | 1,017 | 11 |
| content_search | 2 | 850 | 5 |
| tag | 3 | 798 | 12 |
| property | 4 | 709 | 7 |
| ui_guard | 2 | 681 | 5 |
| file-meta | 1 | 435 | 12 |
| cell | 1 | 320 | 6 |
| exec-channel | 1 | 157 | 0 |
| ids | 1 | 60 | 3 |

前十（含 editor 四册合计 59,289）占全仓 **约 76%**：UI 与产品层是绝对大头，基座层
（`paths` / `shared` / `ids` / `cell` / `file-meta`）合计不到 1 万行。

## 4. 分层现状

| 层 | crate | 判据 |
|---|---|---|
| 产品层 | `app`、`workbench`、`result_panel`、`insight`、`connection_dialog`、`analytics_resource`、`scratchpad`、`settings`、`project` | 有 GPUI 视图或直接面向用户流程 |
| 能力层 | `engine`、`database`、`store`、`driver`、`driver-sql`、`sql`、`plugin`、`mock`、`tag`、`content_search`、`file-meta`、`cell`、`editor/*`、`connection` | 无窗口依赖或只依赖 GPUI 基元（editor 系列属"半产品层"，见 G5） |
| 基座层 | `paths`、`shared`、`ids`、`kernel`、`exec-channel`、`notification`、`property`、`workbench_shell`、`ui_guard` | 被大量 crate 依赖，自身依赖极少 |

`project` 的上下游很窄：**依赖** `engine` / `paths` / `shared` / `workbench_shell`；
**被** `app` / `workbench` / `connection_dialog` 依赖。它是全仓最小的产品级 crate（8.6k 行），
却承担"程序以项目为准"的唯一入口职责——这解释了本系列各刀为何集中在它身上。

## 5. 六条结构性风险（均有实证）

### G1｜`project.db` 所有权分裂，池化实现被绕过

`store` 里有池化的 `ProjectDatabaseManager` / `ProjectSqlitePool`，但全仓仍有 **134 处
`Connection::open(`**，其中 `rusqlite::Connection::open` **39 处**，分布：

| crate | 裸 open 次数 |
|---|---:|
| store | 10 |
| project | 8 |
| connection_dialog | 6 |
| workbench | 5 |
| insight | 3 |
| driver / analytics_resource / plugin | 各 2 |
| engine | 1 |

影响：同一进程里对同一 `project.db` 可能出现"池连接 + 裸连接"并存，写事务粒度、
busy_timeout、WAL 行为都不受池统一管控。`project` crate 自己就占 8 处。

### G2｜`PROJECT_DB_NAME` 曾有三份副本（✅ 2026-12-07 已收敛）

原状：`crates/project/src/store.rs:37`、`crates/store/src/persistence/connection_org_store.rs:26`、
`crates/tag/src/store.rs:17` 各自定义常量，改文件名时三处必须同改，漏一处就是"文件找不到"
的运行时错误。

现态：唯一来源是 `paths::project::PROJECT_DB_FILE`（刀 A 引入），三处全部改为引用它；
`rds-tag` 为此新增一条 `paths` 依赖（叶子 crate，方向安全）。

### G3｜`.RSmeta` 路径字面量仍广泛存在（生产侧 `project.db` 已清零）

`paths::ProjectPaths`（刀 A）已是唯一权威，但直接写 `.RSmeta` 的地方仍有 **408 处**：
workbench 90、project 66、store 46、analytics_resource 43、insight 36、connection_dialog 31、
paths 26（常量定义本身）、scratchpad 26、app 15、engine 12……

另有 **39 处**直接 `join("project.db")` 绕过 `ProjectPaths::project_db()`。**2026-12-07 已清生产代码**：

- 原 24 处生产调用中，实际需改的是 **7 处**（其余 17 处虽在 `src/` 下但位于 `#[cfg(test)]` 模块内）：
  `store/navigator_state.rs`、`store/analysis_sources.rs`（3 处）、`store/network_store.rs`、
  `store/vault_switch.rs`、`store/project_db.rs`、`workbench/services/overview.rs`；
- 现态：生产代码 **0 处**裸拼，剩余 **31 处全部在测试 / example**（`tests/`、`#[cfg(test)]`、`examples/`）；
- `.RSmeta` 字面量由 **415 → 408**（同批改掉的 7 处）；其余 408 处里 paths 自身 26 处是常量定义，
  剩余按 crate 分批清（G3 二期）。

### G4｜`crates/app` 已变成业务层，但名字没变

`crates/app/src` 顶层 36 个 `.rs`，其中 `editor_*` **13 个**、`sql_*` **9 个**；
真正的 `main.rs` / `lib.rs` / `assets.rs` / `theme_pack.rs` 只占少数。它出度 22（全仓第一），
等价于"装配 + 业务编排"层。名字叫 app 会让新人以为它只是启动壳。

### G5｜`default-members = ["crates/app"]`（已消除）

原 `Cargo.toml` 里 `default-members = ["crates/app"]`，不带 `-p` 的 `cargo check` / `cargo test`
只覆盖 **app 的依赖闭包**，与 app 无关的 crate（`ui_guard`、`mock`、`scratchpad`、`insight`…）
永远得不到裸命令检查。

现态（`1fec4851`）：`default-members` 已删，`workspace_default_members` = **35 个全量**。
实测依据：删后跑裸 `cargo check -j 2`，日志里出现 `rds-analytics-resource`、`rds-scratchpad`、
`rds-mock`、`rds-result-panel`、`rds-app` 等 app 依赖图之外/末端的 crate。

### G6｜CI 不跑测试，且注释里的测试数与实测差 2.7 倍（部分消除）

原 `.github/workflows/ci.yml` 只有三个实质动作：`cargo clippy-all -j 2`（Linux + Windows 矩阵）、
`cargo test -p rds-ui-guard`、两个 Python 主题审计；文件头注释写"2000+ 项"，而实测 **5,482 个
测试函数** → **5,482 个测试没有任何自动化门禁**。

现态（`3b7c1274`）：新增 `tests` job（Linux + Windows 矩阵，`-j 2`，`RUST_TEST_THREADS=1` 由
`.cargo/config.toml` 钉死，DuckDB 内核走缓存），收 19 个**非 UI 层** crate：
`paths` `ids` `cell` `property` `file-meta` `kernel` `exec-channel` `driver-sql` `content-search`
`shared` `notification` `tag` `project` `store` `engine` `sql` `driver` `database` `connection`。
同时改写文件头注释，把"有意不跑"的范围从"全部测试"收窄为"UI 层测试"，并写清理由。

**仍然敞开**：UI 层 crate（`workbench`、`result_panel`、`editor-*`、`analytics_resource`、`insight`、
`mock`、`plugin`、`settings`、`scratchpad`、`connection_dialog`、`app`、`workbench-shell`）的测试
要 GPUI 图形栈，Linux runner 无显示服务；本机全量跑也会在 `rds-workbench` 栈溢出。
G6 的剩余解法是"从 UI 层拆出无窗口子集"，不是"塞进 runner"。

## 6. 与本轮目录结构改造（刀 0–D）的关系

| 刀 | 涉及 crate | 状态 |
|---|---|---|
| 刀 0 删迁移代码 | paths、app、scratchpad、project | 已提交 `f742418a` |
| 刀 A `ProjectPaths` | paths、project、scratchpad、store、app、engine、connection_dialog | 已提交 `c81a9bfe` |
| 刀 B 缓存按域 | store、engine、workbench | 已提交 `6b80f702` |
| 刀 C `project.json` schema 2 | project、store | 已提交 `2552b05b` |
| 刀 D 示例项目 | project | 已提交 `8ce5a9bd` |

刀 A 之后 G3 **没有变好**：`ProjectPaths` 有了，但调用方没迁完（412 处字面量）。这是下一刀
最值得投的地方。G1 / G2 也同源：都是"`project.db` 的打开与命名没有单一入口"。

## 7. 处置建议

| 编号 | 处置 | 档位 | 理由 |
|---|---|---|---|
| G2 | `PROJECT_DB_NAME` 收敛到 `paths::ProjectPaths` 一处，另两处改为引用 | **R1 · ✅ 已执行** | 改动极小，消灭一类"改名漏改"的运行时错误 |
| G3 | `join("project.db")` **生产代码已清零**（7 处 → 0，余 31 处在测试/example）；`.RSmeta` 字面量按 crate 分批清（415 → 408） | **R1 · 一期已执行** | 二期按 crate 清 `.RSmeta`，一并把测试里的断言改成 `ProjectPaths` |
| G1 | `Connection::open` 生产调用（去掉测试后约 30 处）收敛到 `ProjectDatabaseManager` | **R2 排期** | 需要逐个判断"是否真需要独立连接"，属独立技术债 |
| G6 | CI 新增 `tests` job，收 19 个非 UI 层 crate（Linux + Windows 矩阵，`-j 2`）；UI 层拆分无窗口子集留二期 | **R2 · 一阶段已执行** | 5,482 个测试零门禁是最大风险；UI 层要图形栈，只能逐批拆 |
| G5 | 删 `default-members`，默认成员改为全工作区 35 个 | **R2 · ✅ 已执行** | 与 G6 同一刀，裸 `cargo check` 口径才可信 |
| G4 | `crates/app` 更名（如 `rds-shell`）或把 `editor_*` / `sql_*` 拆出独立 crate | **R3 主动不释放** | 纯改名收益低于改动面；真正收益在拆分，属架构级重排，不在当前优先级 |
| — | `module-status.md` 用本文数据刷新 | **R1** | 台账过期会导致后续判断继续基于错数 |

## 8. 复查命令

```powershell
# 总量与分册
cargo metadata --no-deps --format-version 1 | python tools/crate_stats.py

# 依赖环与入度（本文用的同一口径）
python tools/crate_graph.py

# G2 / G3
Select-String -Path crates\**\*.rs -Pattern 'PROJECT_DB_NAME\s*:\s*&'
Select-String -Path crates\**\*.rs -Pattern 'join\("project\.db"\)'

# G1
Select-String -Path crates\**\*.rs -Pattern 'rusqlite::Connection::open'
```

> 上面两个 `tools/*.py` 目前在 `.rds/tmp/`（`crate_stats` / `graph.py`）里是一次性脚本，
> 若要长期复查，应移进 `tools/` 并去掉硬编码路径（本文暂不落，避免把临时脚本入库）。