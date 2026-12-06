# SQL 编辑器模块 · 模块入口

> **宣传页（一页看懂）**：[`editor-showcase.html`](editor-showcase.html)（视觉版，明暗双主题、离线可开）· [`editor-showcase.md`](editor-showcase.md)（可贴版，适合贴进 PR / wiki）
>
> **一句话**：一个内核、三档能力——文本模式是"不与数据库通信的记事本"，SQL 模式是 DBeaver 一档的脚本窗口（连接 + 执行 + 结果 + 历史），分析模式把文档变成**单元 + 会话 + 输出**的可执行笔记；核心始终是 SQL。
>
> 本文只提炼**特点 / 边界 / 代码地图 / 硬约束**；细节一律指向本目录内文档，**不复制设计**。
> **现状（2026-12-06）**：编辑器已按能力域拆成四个 crate（`model` / `ui` / `runtime` / `services`），旧单体 `crates/editor/src/**` 不存在；三模式（通用 / SQL / 分析）均已接线，分析模式走内置内核（`runtime/notebook` + `services/kernel`）与富输出（`runtime/output`）；结果区归 `crates/result_panel`。**现行遗留清单看 `editor-backlog.md`，进度台账看 `editor-progress.md`**；下面这条「状态（2026-10-13）」保留为当时快照，不再更新。
> 状态（2026-10-13 快照）：**Phase 0 + 1a + 1b 已完成**——执行闭环（执行族五项 / 分段抓取 / 中断与超时 / 事务 / 结果区 / 历史）、**三档执行通道**（源库 / 本地加速 / 联邦全部真接通，含 T1.6 联邦档「源清单 ▾」入口）、导出五档（含 Parquet / XLSX 经 DuckDB `COPY`）、B9 补全（打字即补 + `Ctrl+Space` + 模板片段）、B10 格式化 / 转译 / 执行计划、B15 本地 DuckDB 分析（预置菜单 + 自定义 SQL + 血缘摘要）均已落地。**Phase 2a 结果集就地编辑已落地**（双击脏格 → 提交变更，六道防线 + 只做 UPDATE，详见架构 §6 D23）；**Phase 2c 全部完成**（T2c-1~6：Schema 面包屑 / 方言段 / 英文微标 / 重设菜单 / 工具栏分组自定义 / 面板布局持久化，514 tests passed）；**T2c-1 验收收尾「切 schema 真影响执行」已落地**（2026-10-13，rds-editor 516 / rds-engine 532 测绿，见任务书 T2c-1 补记）。**分析模式的笔记本视图属 1c/2d，尚未开工**。已知问题与排期的**唯一权威**是架构文档 §12 与 `editor-impl-taskbook.md`。
>
> **边界**：本模块拥有**编辑与执行**（编辑器内核 / 三模式 / 执行族 / 结果集 / 历史 / 单元与会话）。连接的新建与编辑属 M3；对象树与元数据内省属 M4；Mock 属 M7；洞察属 M8；DuckDB 分析资产属 M6。本模块只经服务/命令与它们协作（契约见架构 §3.4）。

## 1. 模块特点

### 产品行为

| 特点 | 含义 | 出处 |
| --- | --- | --- |
| **一个内核 + 三档能力** | 文本 ⊂ SQL ⊂ 分析，能力严格递进；模式只是"挂哪些服务、显示哪些 chrome、结果去哪"，**不做三套编辑器**（注：Phase 2b 拟把"文本模式"更名为"通用模式"并与 SQL 模式平行而非严格子集，现代码仍为 `EditorMode::Text`，口径以任务书为准） | 架构 D1、原型 §1.1 |
| **模式可判定、切换有代价** | 显式 > 扩展名 > 入口语义；上/降级是显式动作（SQL→分析 需确认转换粒度），**禁止静默改字段** | 原型 §1.2 / §1.3、架构 D2/D3 |
| **只读是两个维度** | 编辑器只读（不可输入）与连接只读（可输入、写语句被拦）分别表达 | 原型 §1.4、架构 D4 |
| **折叠候选自算、机制用现成的** | 折什么由我们的纯函数算（括号组 / `CASE`·`BEGIN`·`IF` 块 / 多行注释与字面量），折起来的样子、chevron、点击折叠、开关都用内核现成的；**候选随文本重喂**（内核不会替我们平移） | 架构 D26、`model/src/fold.rs` / `ui/src/body/fold.rs` |
| **执行目标是显式的** | 选区优先 → 当前语句（词法级切分定位）→ 全部 → 批量；`Ctrl+Enter` 是主动作 | 原型 §5.1、架构 D7 |
| **执行族与执行通道正交** | “执行什么”（当前语句 / 选区 / 全部 / 批量 / 新标签）与“在哪执行”（源库 / DuckDB 本地加速 / 联邦）是两个轴；通道用「执行位置」指示器表达、随文档绑定持久化 | 原型 §2.2 / §5.7、架构 D21 |
| **结果单权威、多视图** | 一份 `ResultSet`，两个视图（停靠结果面板 / 单元内联输出）；同一结果不复制数据 | 架构 D6 |
| **结果带通道徽标与血缘** | 筛选下发与 DuckDB 分析**产生新结果集**（不就地替换），旧结果可回看；标签显示来源与通道 | 原型 §2.4、架构 D22 |
| **分析模式：单元 + 会话 + 输出** | `cell_id` 稳定、输出只存引用 + 预览（数据驻 DuckDB 临时表）、`stale` 显式表达"结果已过期" | 原型 §4、架构 D14/D15/D16 |
| **键盘优先** | 保存 / 执行 / 注释 / 格式化 / 运行全部 / 插入单元全部有键位，**注册了才宣传**（不留"假快捷键"） | 原型 §5.2 |

### 执行与结果

| 特点 | 含义 | 出处 |
| --- | --- | --- |
| **执行入口唯一** | `EditorService::execute(target)`；UI 不得自行拼装执行（M4 的"查看数据自动执行"复用同一入口） | 架构 D5、§3.4 |
| **后台执行，render 零 I/O** | 执行 / 内省 / 加载一律入后台任务 + 结果队列，主线程轮询回填（沿用 M4 `nav_jobs` 模式） | 架构 D19、§5.3 |
| **取消 / 超时 / 行数上限** | 取消走连接级 token；超时按连接配置；结果超过上限截断并明示 | 架构 §8 |
| **历史字段必须真实** | 耗时 / 成功 / 失败原因 / 返回与影响行数全部落库（现状硬编码 `unknown`、耗时 0、失败不写——必须先修） | 架构 §7.3 #4 |
| **错误可定位** | 解析驱动错误文本中的行列 → 诊断 + 定位 + 聚焦；无位置信息时只提示，不误报第一行 | 原型 §5.4 |
| **结果集有条件可写**（Phase 2a 起） | 结果网格支持双击就地编辑并提交写回源库，仅做 UPDATE、受六道防线门控（通道/项目/编辑器/连接只读、无行键、列缺失）；新增/删除行属二期；独立表浏览面板（M4）仍不做。详见架构 §6 D23（2026-10-12 修订） | 架构 D23 / §3.6 |

### 架构与约束

| 特点 | 含义 | 出处 |
| --- | --- | --- |
| **独立 crate** | 编辑器有独立状态与生命周期、稳定边界、使用方 ≥2；`workbench` 退化为壳层装配。2026-12 起为 `crates/editor/` 下四个子 crate（`model` / `ui` / `runtime` / `services`，包名 `rds-editor-*`） | 架构 §3.2、D17、`editor-design-optimal-2026-11.md` §10 |
| **依赖只向下** | `app → workbench → editor-ui / editor-runtime → editor-services → editor-model → ids / exec-channel / shared / gpui-kit`；**editor 四个 crate 都不依赖 workbench**，`ui` 不得直接碰驱动或文件系统（门禁 ② 校验） | 架构 §3.1、`editor-design-optimal-2026-11.md` §10.7、`tools/editor-gates.ps1` |
| **组件选型不手搓** | 代码编辑器用 `gpui_kit::component::input::Editor`；SQL 高亮走 **sqlglot tokenizer**（不引 tree-sitter）；网格用 `table::DataTable`；标签条优先用 Dock 自带能力 | 原型 §10、架构 D12/D13 |
| **不引入 Zed 编辑器代码** | Zed 的 `editor/text/rope/language` 为 GPL-3.0-or-later（且包身份与依赖闭包不兼容）——**只借鉴设计** | 架构 D17 |
| **不引入 LSP 作为内部协议** | 单进程内 Rust，LSP 只作将来接外部语言服务的适配层 | 架构 D11 |
| **零裸值** | 颜色取主题 token（含待新增的编辑器/笔记本产品语义角色）；尺寸取 `ui.rs` 常量 | 原型 §7 / §8 |

### 工程与文档

| 特点 | 含义 | 出处 |
| --- | --- | --- |
| **纯函数优先** | 语句切分 / 模式判定 / 能力表 / 执行目标解析 / 错误位置解析 / stale 判定 全部拍成纯函数 + 表驱动测试 | 架构 §10 |
| **文档先于实现** | 本轮先出模块入口 + 原型设计 + 架构 + 开发方案 + 交互稿；实现按 Phase 0/1a/1b/1c 推进 | `editor-dev-plan.md` |
| **假底座先修** | 格式化 / 切句 / 事务 / 历史四项在 Phase 0 转真，否则功能"看起来有、实际不可用" | 架构 §7.3 |

## 2. 边界

- **做**：文本/SQL/分析三模式的编辑体验、SQL 补全与诊断、执行族与**执行通道（源库/加速/联邦）**、结果集（含血缘与筛选/分析）、历史、单元与会话、`.rdsnote` 持久化、编辑器相关快捷键与 Action。
- **不做**：连接新建/编辑对话框（M3）、对象树与内省实现（M4）、**独立表数据浏览面板（M4；结果集就地编辑已在 Phase 2a 落地，但不等于独立表浏览能力，驱动级 `table_editor` 能力位仍为 NotBuilt——此语义待定，见架构 §13）**、Mock 生成（M7）、洞察规则（M8）、通用 IDE 能力（Git / 终端 / 调试器）、Jupyter 全协议前端（第二期只做 sidecar 内核适配）。

## 3. 代码地图（按 2026-12-06 的源码树；四个子 crate，一个文件一个责任）

`crates/editor/` 下是四个子 crate：`model`（契约与纯逻辑）/ `ui`（视图）/ `runtime`（执行编排）/
`services`（SQL、LSP、内核、进程、文件）。包名 `rds-editor-{model,ui,runtime,services}`。
文件级预算与责任表见 `editor-design-optimal-2026-11.md` §10.2–§10.6。

| 想改 | 去哪 |
| --- | --- |
| 文档 / 模式 / 只读 / 能力表 | `crates/editor/model/src/{doc.rs, spec/mode.rs, spec/preset.rs, readonly.rs}` |
| 打开 / 关闭 / 激活 / 保存 / 脏状态 | `crates/editor/model/src/store.rs`（`DocumentStore`，`save_as` 在 `:158`）+ `crates/editor/services/src/fs/`（编码 / 换行 / 落盘）+ 宿主入口 `crates/app/src/editor_adapter.rs`、`editor_gateway.rs` |
| 执行编排（提交 / 保序队列 / 派发 / 取消 / 批策略） | `crates/editor/runtime/src/exec/`：`mod.rs` 门面装配、`queue.rs` 同文档单跑 + 跨文档 `DEFAULT_MAX_PARALLEL=4`、`dispatch.rs` 计划→后端、`cancel.rs` 取消与超时、`policy.rs` 逐条独立/失败不中断/事务包裹、`event.rs` 事件归一 |
| 连接后端数据面（门控 / 计时 / 信封） | `crates/editor/services/src/sql/executor.rs`——**不碰驱动**：发语句由宿主注入的 `SqlGateway` 承担；通道闸只调一次 `channel::statement_allowed` |
| 执行通道与写源库拦截 | `crates/editor/services/src/sql/channel.rs` + `crates/connection/src/secret.rs` + `crates/engine/src/duckdb/federation/mod.rs` |
| 筛选下发 / DuckDB 分析 | `crates/editor/services/src/sql/{analysis,plan}.rs` + `crates/engine/src/services/execution_service.rs` |
| 结果网格 / 结果缓冲 / 就地编辑 | `crates/result_panel/src/`（`changes.rs` 的 `ChangeSet` 与六道防线、`export/` 五档导出）+ 宿主 adapter `crates/editor/ui/src/results/adapter.rs`（≤300 行硬约束） |
| 语句切分（词法级） | `crates/sql/src/split.rs`（`SqlEngine::split_statements` 为唯一入口） |
| SQL 高亮区间 | `crates/sql/src/highlight.rs`（tokenizer → 字节区间 + 类别，不上色） |
| 格式化 / 转译 / 执行计划（计划侧） | `crates/sql/src/{formatter.rs, script/mod.rs, transpiler.rs, explain.rs}`；编辑器侧的“改哪一段 / 光标去哪”在 `crates/editor/services/src/sql/{format,translate,plan,rewrite}.rs` |
| 补全（数据侧 / 弹层侧） | `crates/editor/services/src/sql/completion.rs`（缓存 / TTL / 预热 / 实时内省回落）+ `crates/editor/ui/src/body/completion.rs`；宿主供给在 `crates/app/src/sql_completion.rs`、`sql_supply.rs` |
| 诊断（波浪线 / LSP 三态） | `crates/editor/services/src/sql/diagnostics.rs`、`lsp/` + `crates/editor/ui/src/body/diagnostics.rs`、`chrome/lsp_indicator.rs` |
| 会话 / 单元 / 输出（模型侧） | `crates/editor/model/src/{session.rs, cell.rs, result.rs}`（`CellOutput` 归 `result::RichOutput`，运行状态归 runtime） |
| 单元执行 / 内核 / 富输出（运行侧） | `crates/editor/runtime/src/{notebook/runner.rs, notebook/mod.rs, output/}` + `crates/editor/services/src/kernel/`（`backend.rs` / `protocol.rs`） |
| 单元视图（卡片 / 输出渲染） | `crates/editor/ui/src/notebook/{mod.rs, cell_card.rs, output.rs}` |
| 面板 / 模式视图 | `crates/editor/ui/src/panel/{mod.rs, state.rs, lifecycle.rs, dispatch.rs}` + `panel/view/`（`mod` / `status` / `toolbar_chrome` / `dialect` / `bookmarks` / `cells` / `restore` …） |
| SQL 语义着色 | `crates/editor/ui/src/body/highlight.rs`（`TokenClass → 主题角色`）+ `syntect_highlight.rs` / `ts_highlight.rs` 两档渲染器 |
| 折叠（候选纯函数 / 喂内核） | `crates/editor/model/src/fold.rs`（括号组 / `CASE`·`BEGIN`·`IF` → `END` / 多行注释与字面量）+ `crates/editor/ui/src/body/fold.rs`（构造一次 + 文本变更后重喂） |
| 装饰层顺序（高亮 / 折叠 / inlay / 诊断 / 脏区） | `crates/editor/ui/src/body/decorations.rs` |
| Action / 快捷键 | `crates/editor/ui/src/commands.rs`（`CommandSpec`）+ `crates/app/src/editor_keys.rs`（键位映射） |
| 中央区装配 / 面板登记 | `crates/workbench/src/view/workspace.rs::init_workspace`；注入点 `crates/app/src/editor_wiring.rs` |
| SQL 执行 / 事务 / 取消（引擎侧） | `crates/engine/src/services/sql_service.rs`（+ `execution_service.rs` / `fetch_exec.rs`） |
| 历史（写入侧 / 存储） | `crates/editor/runtime/src/history.rs` → `crates/store/src/persistence/history_store.rs` |
| 编辑器上下文持久化 | `crates/store/src/persistence/workbench_context_store.rs` |
| 尺寸常量 | `crates/editor/ui/src/chrome/mod.rs`（`TOOLBAR_HEIGHT` / `STATUS_BAR_HEIGHT` / `CHROME_BORDER` …）；`widgets.rs` 只有文本省略小件 |
| 契约测试 | `crates/workbench/tests/ui_contract.rs`（零裸色 / 零裸 px） |
| 结构门禁 | `tools/editor-gates.ps1`（`pwsh -NoProfile -File`，五项：边界 / 责任头 / 行数 / 禁字符串分支 / 契约） |

数据链路（现状）：`editor-ui 面板 → editor-runtime::exec（队列 + 派发）→ editor-services::sql::executor
（门控 / 计时 / 信封）→ 宿主 SqlGateway（app 侧接 engine / database）→ 驱动 → 目标库`；
补全：`services::sql::completion → 宿主 MetadataPort → 驱动 MetadataBrowser`；
结果：`engine::ResultSet → result_panel（唯一缓冲）→ 停靠结果面板 / 单元内联输出`。**无 HTTP / IPC 层**。

### 3.1 旧路径怎么换算

本文档目录里的历史台账（`editor-dev-plan.md`、`editor-impl-taskbook.md`、`editor-progress.md`、
`result-panel.md`、`result-panel-handoff.md` 等）记的 `crates/editor/src/**`、`editor/src/ports/editor_exec/*`
是**当时的事实**，不追改。换算规则见 [`../path-migration-map.md`](../path-migration-map.md)：

| 旧写法 | 现在在 |
| --- | --- |
| `crates/editor/src/{model.rs, mode.rs}` | `crates/editor/model/src/{doc.rs, spec/mode.rs}` |
| `crates/editor/src/view/host.rs`、`view/analysis.rs`、`view/results/*` | `crates/editor/ui/src/panel/**`、`notebook/**`、`results/`（一个文件拆成多个，按符号查） |
| `crates/editor/src/ports/editor_exec/*` | 拆成三层：编排 `runtime/src/exec/**`、数据面 `services/src/sql/executor.rs`、宿主 `crates/app/src/editor_gateway.rs` |
| `crates/editor/src/execution.rs` | `runtime/src/exec/{queue,dispatch,cancel,policy,event}.rs` |
| `crates/editor/src/{store.rs, session.rs, fold.rs}` | `model/src/{store.rs, session.rs, fold.rs}` |
| `crates/editor/src/{completion.rs, connection.rs, sources.rs}` | `services/src/sql/{completion.rs, metadata.rs, federation.rs}` |
| `crates/workbench/src/services/editor_*.rs`（`editor_exec` / `editor_channels` / `editor_insight` / `editor_lsp` …） | `crates/app/src/editor_*.rs`（`editor_gateway` / `editor_run` / `editor_exec_pump` …）+ 上述 services |

旧文档里的 `xxx.rs:NNN` 行号在拆分后一律失效，按**函数名**在本表落点里查。

## 4. 改这个模块前必须遵守

1. **执行只经 `EditorService::execute`**：不得在视图/回调用例里自己拼执行（现状 render 内联闭包是反面案例）。
2. **render 零 I/O**：加载 / 执行 / 内省一律后台任务 + 轮询回填。
3. **单一权威**：结果只有 `ResultStore`、脏状态只有 `Document.dirty`、会话只有 `SessionRegistry`；不出现"同一状态两处可写"。
4. **稳定标识**：`document_id` / `cell_id` / `result_id` 永不变，**不参与排序语义、不做下标键**。
5. **位置用锚点/偏移**，不用行号。
6. **只读两维度分开判断**：编辑器只读 ≠ 连接只读。
7. **零裸值**：颜色走主题 token（缺角色先补产品语义 token），尺寸进 `ui.rs`（裸 `px(` 会被契约测试拦下）。
8. **快捷键必须注册**：不在欢迎页/气泡里宣传未注册的键。
9. 注释与文档用简体中文，说明意图与取舍（不复述代码）。
10. `cargo` 命令固定 `-j 2`（并发链接重型 crate 会 OOM（DuckDB 已改动态链接））。
11. **高亮区间取原文**：`Token::position` 是**字符**下标（tokenizer 内部 `chars()`），必须换算成字节偏移再切 `&str`；区间要覆盖**原文**（含引号 / 转义 / 注释标记），**不得**按解码后的 `value` 反查（理由与回归见架构 §12 #20）。
12. **用 sqlglot 前先查台账**：原型 §7.4 已逐条记「签名 + 行为级事实 + 接线前置条件」（如 `transpile` 只吃单条、`plan` 只是本地计划、类型标注 / 血缘需 `MappingSchema`）；标 ⚪ 的候选先写验证用例再接线。

## 5. 测试与验证

```sh
# 模块回归（四个编辑器 crate + 引擎 SQL 层）
cargo test -p rds-editor-model -p rds-editor-ui -p rds-editor-runtime -p rds-editor-services -p rds-engine --lib -j 2

# P0.2 / P0.2b / P0.2c 真机探针（顺序亲和 + 驱动级事务 + **并发亲和**；凭据只从环境变量读）
cargo test -p rds-engine --test transaction_affinity -j 2 -- --nocapture --test-threads=1

# 能力探针（sqlglot 台账 ⚪ 候选的真实行为；离线、报告式输出）——已随 rds-sql 迁出 engine
cargo test -p rds-sql --test sqlglot_capabilities -j 2 -- --nocapture --test-threads=1

# 契约（零裸色 / 零裸 px，扫描 editor + workbench）
cargo test -p rds-workbench --test ui_contract -j 2

# 结构门禁（边界 / 责任头 / 行数 / 禁字符串分支 / 契约五项）
pwsh -NoProfile -File .\tools\editor-gates.ps1

# 全工作区编译守卫
cargo check --workspace --all-targets -j 2
```

- 集成测试目录：`crates/editor/{model,runtime,services,ui}/tests/`（单测随文件 `#[cfg(test)]`）+ `crates/engine/tests/`（29 篇真机探针）。
- 真机回归矩阵：MySQL / PostgreSQL / SQLite / DuckDB × 执行族（当前语句 / 选区 / 全部 / 批量）× 只读 / 可写 × 明暗主题。
- 逐阶段验收场景见 `editor-dev-plan.md` §3（当时 29 条）；现行进度台账是 `editor-progress.md` 与 `editor-backlog.md`。

## 6. 文档地图

| 文档 | 什么时候读它 |
| --- | --- |
| `editor-prototype-design.md` | **长什么样 / 怎么交互**：三模式对照与判定规则 / SQL 模式解剖 / 文本模式 / 分析模式（单元解剖与输出类型）/ 交互与快捷键 / 状态与空态矩阵 / 主题映射与尺寸常量 / **§9 与 V1 的逐项对照** |
| `editor-architecture.md` | **为什么这样设计 / 怎么运转**：概念模型与不变式 / 分层与 crate 归属 / 状态所有权 / 八条数据流 / **D1–D26 决策表**（D23 已于 2026-10-12 修订）/ **§7 现状与四个假底座（权威）** / 降级矩阵 / 测试策略 / 实现映射 / **§12 已知问题（权威）** / §13 待确认 |
| `editor-dev-plan.md` | **做什么、做到哪**：Phase 0/1a/1b/1c 任务表与验收 / 测试场景 29 条 / 风险与对策 / 实现位置映射 / 验证命令 |
| `editor-user-guide.md` | **怎么用**：能力与期次标注 / 入口 / 界面导览（工具栏三层 · 编辑区 · 结果区 · 状态栏）/ 典型流程（执行族 · 结果集七件事含就地改数据 · 格式化转译执行计划 · 补全模板 · 事务中断 · 三通道与联邦源选择 · 历史 · 草稿箱闭环）/ 一次操作落到哪 / 快捷键（已注册的）/ 只读与安全（含结果集编辑六道防线）/ FAQ 排查 / **USIT 验收清单** |
| `editor-prototype.html` | 可交互示意稿（明暗双主题 × 三模式；含执行、结果集上限、单元运行与 stale 演示） |
| `editor-showcase.html` / `editor-showcase.md` | **宣传页（一页看懂）**：特点 / 流程 / 架构 / 质量证据一页扫完；改了实现请顺手核对页里的关键数字 |
| `../database/README.md` | 上游：对象树与内省（M4 提供「在 SQL 编辑器中打开 / 查看数据」入口） |
| `../connection/README.md` | 上游：连接的运行态与只读策略（M3） |

## 7. 下一步

| 类别 | 项 |
| --- | --- |
| 待你拍板（阻塞开工） | 架构 §13 十项；其中必须回答：多文档标签方案 · SQL→分析 转换粒度 · 批量执行语义 · 分析模式首期语言 · 是否独立 crate |
| Phase 0（先做，无 UI） | ✅ 已落地：语句切分 · 历史字段贯通 · crate 骨架 · SQL 高亮 · 格式化选型 · Dock 关闭语义（静态）· **P0.2 三组探针跑完（顺序亲和四库成立；并发下 MySQL/PG 会换连接 → 1b 需 per-session 独占连接；MySQL `BEGIN` 已改文本协议）** · P0.10 台账候选探针已实跑／待你跑：编译基线 P0.9 ／余：驱动层真实 `affected_rows`、驱动填 `column_types`（转 1b） |
| Phase 1a | ✅ **A1–A15 全部完成（含 A9 对话框收尾）**：服务层 · Dock 标签面板 · 内核视图 · SQL 高亮 · 模式切换矩阵（含确认对话框）· 只读两维度 · 状态栏 · 脏状态 · 持久化 + workbench 接线 + 聚焦已存在标签 · Actions 与快捷键 · 查找 / 替换（内核 + 组件库，零自建）· 会话持久化（真 SQLite 实测）· 大文件档位（真 200MB 稀疏文件实测）· 最小执行 + 结果网格（真机四库实测）· ui_contract 契约 · **关闭三态 / 另存为 / 模式切换确认对话框 + 系统文件对话框（`rfd`）**。⬜ 余：A13 的“关折叠”差内核开关 · 工具栏其余控件（执行族 / 格式化 / 历史 / 执行位置 / 连接）随 1b |
| Phase 1b | 执行闭环（"合格的 SQL 客户端"，并关闭 M4 遗留的"查看数据不自动执行"）。**进度**：✅ B16（关闭口径 + 新建入口 + 工具栏执行级）· ✅ B11 + B12（**编辑器成为唯一的 SQL 编辑器**：导航四处改走 `QueryRequest`，旧 `EditorPanel` 的 SQL 区块与内联执行闭包已删，M1 草稿拦截改读 `EditorShared`；“查看数据”现在打开即执行）· ✅ B14（筛选 / 排序本地那档 + 下发源库那档都收圆）· ✅ B8（历史面板在右 Dock）· ✅ B7 / B5 / B5b / B6 / B2 / B3 / B4（导出 / 结果区 / 分段抓取 / 错误定位 / 执行族 / 中断 / 事务）· ✅ **B10 格式化 / 转译 / 执行计划（三个切片全完成）**：格式化与转译共用脚本骨架（**脚本一条不丢**）· 工具栏「格式化」+ `Ctrl+Shift+F` · 「⋯ 更多 ▾ ▸ 转译为」十个目标 · 执行计划**按通道取方言**且落新结果集贴标题 · 🟡 B13 执行通道（**切片一 / 二 / 三前半已完成**：三档互斥 + 门控真值 + 随会话持久化 + 切通道旧结果标灰与提示 + **加速档真接通**（`ATTACH … READ_ONLY` / `USE` 解析表名 / 四类执行全分流）+ **「重新挂载源库」入口** + **历史带通道字段** + **T1.6 联邦档「源清单 ▾」入口（2026-09-18 已完成，`sources.rs` / `render_sources_picker`）**）· ✅ **B1（连接绑定，切片一 + 收尾 2026-09-18）**：文档属性 + 工具栏选择器 + 状态栏 + 执行真的用它 + **绑定跨重启**（`editor_contexts.connection_id` 写真值；恢复时校验连接还在不在，不在就回退并说原因）；⬜ 余：只读锁 ⓘ（要连接侧写策略来源） · ✅ **项目只读对执行的拦截已补回（2026-09-18：`editor/src/project.rs` 端口 + 提交前拒写，判据与通道闸同一份）** · ✅ **B9 补全（两切片全完成 2026-09-18）**：打字触发 + **`Ctrl+Space` 手动触发**（与打字那条同一份候选）· 内建 provider（零自建下拉）· 候选来自导航缓存（后台预载 + 按通道限定名：联邦是 `别名.schema.表`）· **模板片段**（「⋯ 更多 ▾ ▸ 插入模板」，插到光标处并选中 `{table}`）；⬜ 余：缓存未命中时回落实时内省 · 🟡 **B15 DuckDB 分析（切片一 / 二 + 血缘已完成 2026-09-18）**：结果集「⚗ 分析 ▾」→ 本地内存 DuckDB 上对**已抓到的行**跑聚合（**不重跑源库**，上限 2 万行并如实说明）→ **新结果集**（原结果一行不动、不抢选中）；预置菜单 = 计数行数 / 逐列分组计数，底部「自定义分析 SQL…」弹输入框（预填模板，`{table}` 指桥接出来的临时表，空白在本地就拒）；结果工具栏左段带**来源摘要**（`原查询` / `下发筛选` / `排序下发` / `取下一段` / 标题中的执行计划 / 分析）· ✅ **B7 导出两切片全完成（2026-09-18）**：CSV / JSON / INSERT 编辑侧编码 + **Parquet / XLSX 经 DuckDB `COPY`**（一次性线程 + 回执，不堵 UI：XLSX 首次要装 excel 扩展；`HEADER true` 必须显式传）；⬜ 余：列类型化输出（CSV / JSON 仍是展示文本）· 沉淀为分析单元（1c 已搁置） |
| Phase 2a | ✅ **结果集就地编辑已落地（2026-10-12，T2a-1~7）**：双击脏格 → 「提交变更」写回源库（独立事务逐条 UPDATE / 失败回滚 / 0 行判冲突），六道防线门控；详见架构 §6 D23 与任务书。**未做**：新增/删除行、类型化编辑器、独立表浏览面板 |
| Phase 2c | ✅ **全部完成（514 tests passed）+ T2c-1 验收收尾已落地（2026-10-13，rds-editor 516 / rds-engine 532 测绿）**：✅ T2c-1 Schema 面包屑（绑定随会话持久化；**切 schema 已真影响执行**——执行链逐执行携带文档 schema + 引擎会话上下文注入（SET search_path / USE），未限定表名落到所选 schema，见任务书 T2c-1 补记）· ✅ T2c-2 方言段 · ✅ T2c-3 英文微标 + 行｜列入口（列编辑置灰，gpui-base 0.7.1 接口为 `pub(super)`）· ✅ T2c-4 重设菜单（缩进真改内核 + 随会话持久化；编码/换行置灰）· ✅ T2c-5 工具栏分组自定义（最右 `···` 三栏面板 / 组折叠 / 分隔符拆分 / 重置默认）· ✅ T2c-6 面板布局持久化（布局/schema/缩进跨会话，见任务书）。权威排期见 `editor-impl-taskbook.md` |
| Phase 1c / 2d | 分析模式骨架（Cell/Output/Session，仅 SQL + Markdown 单元，即任务书 2d；`notebook.rs` / `notebook_view.rs` 未建），按计划后置 |
| Phase 2（远期） | Python / Rust 内核 · Arrow 变量桥 · 富输出 · `.ipynb` 互操作 |
