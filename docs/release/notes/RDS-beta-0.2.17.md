# RDS beta 0.2.17

> 2026-12-03 · 相对 `RDS-beta-0.2.16` 的 221 个提交 · beta：本版只出 Windows 包

## 本次重点

- **结果集所有权收口成「一份 typed `Rows`」**：`ResultEntry.rows`、`GridPayload.rows`、网格 delegate、分组页、写回、回执落库全部改持同一份 typed 数据（`CellValue` 页 + `Arc<[Row]>` + 修订号），文本只在边界物化；编辑另起 overlay 层（`None` = 真 NULL），基座不动。1M 行 × 20 列的写回不再先物化整份文本矩阵。
- **导出与渲染解耦 + 类型保真**：导出的是 SQL 结果集本身（逻辑列序、不看隐藏列 / 滚动 / 未提交编辑）；文本档五个编码器改流式写盘，DuckDB 档（Parquet / XLSX）改 `COPY` 并按批灌数；按驱动声明类型给 `COPY` 加 `CAST`（DECIMAL / 日期时间带时区校验，值不规矩整列回落 `VARCHAR`），JSON 列按 `JSON` 逻辑类型写，BLOB 按真二进制写。
- **落表模式（大结果落本地 DuckDB spill 表）**：按 `行数 × 列数 × 32 B` 超过 96 MiB 落 `tmp_q_` 表，Rust 侧只留 500 行可见窗口；排序 / 筛选 / 去重只回 rowid，跨窗才整窗重载；落表失败回退内存并在状态栏给降级原因。
- **编辑器补完模式轴与方言轴**：模式切换（通用 / SQL / 分析外壳 + 模式选择器 + 绑定重连）与模式持久化（`DocMeta.mode`），状态栏语言段可切换、方言身份扩到 18 项、方言转译改成「先预览再确认」；打开文件按 size 判档（50 MiB / 200 MiB），超大档不读盘且只读。
- **新增列血缘图（GPUI 原生绘制）**：列血缘结构化图（节点 / 边 / 分层）在弹窗里真画图，而不是只列清单；视图类型留在 `editor-model`（不引入 `rds-sql` 依赖），绘制走 GPUI `canvas`，不走 webview / wasm。
- **连接对话框与设置**：常规 Tab 改用 `Form` / `Field` 网格、左栏可拖动分栏；驱动属性提示撤下后端无读取点的项（缓存路径 / 显示系统对象），Oracle 服务名 / SID 标注「后端未接」；认证档案支持一键生成随机口令，密钥来源接入设置侧栏第四叶。
- **存储与设置健壮性一批**：`settings` 落盘加 fsync + 唯一临时名 + `.bak`、读坏文件不再静默默认；两个 SQLite 池带 `busy_timeout` 且不再丢连接 / 自旋；`close` 不再删 WAL / SHM；DuckDB 迁移逐条事务化；保存编辑器上下文不再抹掉 `result_*` 列。
- **CI 与门禁归零**：修复 main 上 `rds-app` 的 E0308 / E0277（分析桥接按 typed `CellValue` 取文本），CI clippy 双平台编译错误清零；两处裸 px 提为 `chrome` 常量，`ui-guard` 契约回到 5 用例全绿。

## 结果集与数据所有权

- `view_column_indices` 成为「用户看到的列序」唯一来源，列序改视图映射，不再每次 sync 搬整份矩阵。
- `set_data` 按修订号与列形状门控，同内容直接返回；主网格、分组页投影、写回共用同一份 `Rows`，`clone` 即共享页。
- 回执入口不再文本化：行值 move 进 `Rows`，NULL 保持 `CellValue::Null`；追加段零复制并合并逐格 NULL 位图。
- 写回按行号现读 typed 键值；改格 / 删行 / 重置格 / 撤销重做全部落在 overlay，提交时一次生成 INSERT / UPDATE / DELETE。
- 分组页按值排序与网格同一套 `compare_cells`；DECIMAL 文本排序改十进制精确比较（20 位整数 / 19 位小数不再被 `f64` 判等）。

## 导出

- 文本档五个编码器（CSV / JSON / INSERT / SQL Updates / WHERE）改流式写盘，正文不再整份驻内存。
- DuckDB 档（Parquet / XLSX）改走 `COPY` 并按批灌数（10000 行一批），不再整份物化 JSON 行。
- 有更多行且为只读查询时，导出重执行取全量（100 万行 ∧ 256 MiB 双闸门仍生效）。
- BLOB 值查看器与「复制值」按真字节 hex；`CellValue::Bytes` 改 `BlobRef`（≤1 MiB 内联、超出只记长度，IPC wire 形态不变）。

## 落表模式

- 引擎侧 `ResultSpill`：建空表 → 逐批追加 → `rowid` 窗口取 → 定向回收（表落 `tmp_q_`，TTL / 上限 / 按来源清理照旧）。
- 回读走 typed 通道：BLOB 还原真字节、`NaN` / `Infinity` 保留、超 `i64` 不截断。
- 落表档三条 rowid 原语（排序 / 筛选 / 去重只回 rowid，8 B/行）+ `rows_at_typed` 离散行号批量取。
- 面板读口收敛到 `data_*` 系列（内存档读 `Rows`、落表档读 `WindowCache`），视口变化预取，跨窗才整窗重载。

## 编辑器

- 模式切换落地（通用 / SQL / 分析外壳 + 模式选择器 + 绑定重连），模式持久化落 `DocMeta.mode`，模式入口归位到工具栏最左固定前置。
- 状态栏语言段可切换、语言覆盖落便携层；方言位落到文档级，方言身份扩到 18 项并收敛为唯一映射入口；方言转译改成「先预览再确认」。
- 释放非 SQL 语言的 tree-sitter 着色；删引擎侧零消费的 `sql_parser_service`（第二份 `SqlDialect` 了结）；方言轴拆出 `view/dialect.rs`。
- 恢复 SQL 悬停来源与谓词下推动作的供给层；状态栏连接方言对照段接通。
- 打开文件按 size 判档（50 MiB / 200 MiB）：超大档不读盘、只读、诊断关闭并给提示条；写盘失败二次确认（重试 / 另存为 / 取消）。
- 项目只读锁接到文档只读位与保存（此前项目锁可绕过 `Ctrl+S`），锁变化推送到已开文档，状态栏徽标说出原因。
- 历史面板全量迁移（契约层 5 方法 + 视图 + 挂载 + 1 s 版本泵），旧 `crates/editor/src/view/history.rs`（1081 行）退役。

## 血缘图与分析对话框

- 列血缘结构化图落地（节点 / 边 / 分层），弹窗可画图而非只列清单。
- 视图类型在 `editor-model`（不依赖 `rds-sql`），绘制走 GPUI 原生 `canvas`（不走 webview / wasm）。
- 编辑器工具栏容器按面板头口径统一（36px 高 / 底色 / 下界 / 内距）。
- 新增血缘弹窗预览示例与「列血缘 / 解释计划 / 查询资源 / 归属对比」分析对话框 HTML 原型。

## 连接与设置

- 常规 Tab 字段行改用 `Form` / `Field` 组件网格；左栏改成可拖动分栏（宽度上限 = 两列行宽的 2/5）。
- 驱动属性提示改正：撤下后端无读取点的缓存路径与「显示系统对象」；PG 显示全部库；Oracle 服务名 / SID 标注「后端未接」。
- 认证档案密码行支持一键生成随机口令；密钥来源接入设置侧栏第四叶。
- 认证管理器能力盘点、宿主自开隧道的明文边界与待决项登记进架构文档。

## 存储与设置健壮性

- `settings` 落盘加 fsync + 唯一临时名 + `.bak`，读坏文件不再静默默认；落盘失败信息补回「未能写入」前缀。
- 两个 SQLite 池带 `busy_timeout`、不再丢连接也不无限自旋；`close` 不再删 WAL / SHM 文件；DuckDB 迁移逐条包事务，失败不留半截结构。
- 保存编辑器上下文不再抹掉旧写者的 `result_*` 列；删除零调用的 `SnapshotManager` 快照模块。
- 分析资源快照：GC / 归档 / 再归档的消费与补偿不再误伤共享快照，快照缺失落库并拒绝回退 / 检出，复用快照排除已进 GC 候选的。

## 取数通道与驱动

- 「取全部」双闸门（1,000,000 行 ∧ 256 MiB 估算占用）；结果集续取（`after_row` 跳过已加载行再取下一页），落法按方言能力位选（窗口 or 客户端跳行）。
- `QueryResult` 枚举化 `QueryPayload{Rows,Batches}`，编译期杜绝双存；回执信封消费式落库，消除两处整份复制；DuckDB 取数改引擎原生 Arrow；类型族补 `Decimal` / `Date` / `Time` / `Timestamp`。
- 截断原因分档（行数闸门 / 内存闸门 / 页上限 / 服务端上限）。
- 插件协议补 `query.close`，宿主取完就释放对端游标，取消通道也释放；`applied.stop` 进线格式。

## 工作台与会话

- 会话按当前项目过滤（避免跨项目开标签）；按路径打开项目时清 `removed_at`，打开即回名册；启动恢复上次项目的默认值改回开。

## 工程与门禁

- `CellValue` 抽成独立 `rds-cell`，两侧共用一份单元格口径；门禁白名单补登 `editor-model -> cell`。
- 修复 main 上 `rds-app` 的 E0308 / E0277（分析桥接按 typed `CellValue` 取文本、`Rows::collect` 口径），CI clippy 双平台编译错误清零。
- `crates/editor/ui/src/chrome/sql_lineage_graph.rs` 与 `panel/view/toolbar_chrome.rs` 两处裸 px 提为 `chrome` 常量（`LINEAGE_EDGE_WIDTH` / `CHROME_BORDER`），三条「基线可下调」按实际命中数收敛到 3 / 0 / 0。

## 本版验证

- `cargo check-all`（`--offline -j 2`）：**0 error / 0 warning**，`Finished dev profile in 2m 30s`。
- `cargo clippy-all`（`--offline -j 2`，target 从零重编）：exit 0、**0 error**；存量风格 lint 1366 条仍在（仓内已记为存量债，CI 不设 `-D warnings`）。
- `cargo test --workspace`（串行、`--no-fail-fast`、`--test-threads=1`）：**291 个 test result 块全绿，5828 passed / 0 failed / 43 ignored**；两个真库探针（`probe_duckdb_extensions` / `probe_and_connect_all_fixtures`）按既有口径排除。
- `cargo test -p rds-ui-guard`：**5 passed**，无「基线可下调」提示。
- 本版 CI（`CI` workflow：`clippy (Linux)` / `clippy (Windows)` / `ui-guard`）在本标签提交上全绿——此前三连红的两类原因（`rds-app` 的 E0308/E0277、两处未登记的裸 px）已在本版提交里修掉。

## 下载与校验

| 平台 | 文件 | 说明 |
| --- | --- | --- |
| Windows x86_64 | `rds-app-0.2.17-windows-x86_64.zip` | 解压即用，含 DuckDB 2.0.1 动态库与 `assets/` |
| 校验 | `rds-app-0.2.17-windows-x86_64.zip.sha256` | `Get-FileHash -Algorithm SHA256` 或 `sha256sum -c` |

- **未签名**：首次运行会有 SmartScreen 提示，选「更多信息 → 仍要运行」。
- macOS / Linux 包在定版（`v*`）标签里出，beta 只构建 Windows。
- 本版与 `0.2.16` / `0.2.15` 的库兼容：DuckDB 仍是 2.0.1（`storage version 69`），旧版 1.5 内核依旧打不开新库。

## 已知问题

- beta 只出 Windows 包；Linux / macOS 需要等定版标签。
- 未签名、未公证：Windows SmartScreen 会拦一次。
- 驱动能力靠插件：Oracle / SQL Server 需要装对应的驱动插件包，且两版 Oracle 互斥（默认装 Rust 版）。
- 落表模式（D1a）的「接线 + 真正省内存」只完成了底座与构造口，面板侧的落表档读口已接，但默认阈值 96 MiB 以下的常规结果仍全程在内存。
- 超大文件档（Huge）只有提示文案，没有「重载 / 改用外部工具 / 截取片段」的按键入口。
- 提交成功后不自动重查；DELETE 的删除标记会留着，状态栏计数不清零。
- 语言服务（Python LSP）在本版如实不提供，状态栏显示「语言服务：本版未启用」。
- `cargo fmt --check` 仍不作闸门：存量文件有 rustfmt 漂移，本仓只格式化本轮 hunk。

**完整对比**：https://github.com/ling-love-xin/RdataStation-v2/compare/RDS-beta-0.2.16...RDS-beta-0.2.17
