# RDS beta 0.2.16

> 2026-12-01 · 相对 `RDS-beta-0.2.15` 的 548 个提交 · beta：本版只出 Windows 包

## 本次重点

- **编辑器拆成四个 crate 并整删旧的 `crates/editor`**：`editor/model`（文档与文本模型）、`editor/services`（命令 / 输入法 / 补全服务）、`editor/ui`（视图与渲染）、`editor/runtime`（宿主装配）四条独立入口，`workbench` 只认接缝。接缝扩到十一条方法（`mount`、普通保存、另存为、跳行、光标位置记忆、脏标回流…），「改过就关不掉」的死结解开。
- **取数通道从「能力声明」一路做到四驱分页**：SQLite 首次真 push（读到 n+1 行即停）、PostgreSQL 走 `bind` + `query_portal` 由服务端在 `max_rows` 处挂起、DuckDB 覆写 `execute_paged`、MySQL 逐行停解码并如实报「扫描量未知」；插件通道补 `execute_paged` 并上报取数事实。取数档位统一 500 / 500，「取全部」是 `cap=None`，状态行摆成「行数 500 / 共 12,345」。
- **NULL 改按真值位图贯穿全链路**：网格显示、列统计、查看引用行谓词、DuckDB 桥接写值、CSV 导出四处口径一致，导出侧把 NULL / 空串 / 字面 `NULL` 分成三件事。
- **连接侧补齐三块底座**：会话身份键 `SessionKey`（凭据只进不可逆摘要）、隧道所有权改为 `TunnelLease` 租约 + 按「代理 + 目标 + 认证 + TLS」复用的共享隧道池、凭据引用制（驱动配置收引用，不再收明文，`host.secret.resolve` / `host.request_credential` 接通）。勾了「校验服务器证书」不再静默降级，插件兑现不了 TLS 校验就拒绝建连。
- **插件宿主 API 全部落地归属**：`permissions.host` 真正进入权限面，反向 Host API 每个方法都有归属与配额（`host.notify` / `host.log` 过窗截断、`host.storage` 修临时文件竞态 + 零 TTL 语义 + 单值上限），插件崩溃与会话失效真正弹给用户而不是只写日志。
- **新增审计面**：首次建连审计落地（`Opened` 从死变体变成真事件，带凭据来源 `cred`），右栏新增只读「审计」面板——三桶、时间窗口过滤、级别下限、当前页复制 CSV。
- **数据库内省按真值补齐**：DuckDB 恢复真实 schema 层（内省四处按 schema 取）、MySQL 索引 / 触发器、SQLite 触发器、DuckDB 序列真正落地，四个驱动补「行数估计 + 索引个数」表汇总事实；驱动保真同时修掉 MySQL 的 DECIMAL / UNSIGNED / BLOB 三类失真、PG 的 timetz / money / bit wire 解码、SQLite 混合类型列丢值。
- **告警清障**：`cargo check-all` 报错与全部 rustc 告警清零（本版修 1 个 error + 6 处 warning）。

## 编辑器

- 旧 `crates/editor` 顶层整删，取而代之 `crates/editor/{model,services,ui,runtime}` 四个 crate；`workbench` 对旧 `rds-editor` 的依赖与四条旧链真库用例一并退役。
- 接缝（seam）扩到十一条方法：`mount`、普通保存、另存为、跳行、光标位置记忆、脏标回流；「脏了就关不掉」的路径消失。
- LSP 两段落地：编解码层（positions / framing / caps / client）+ 拉起与四态池；响应解析层（completion / hover / signature / definition）。
- 工具栏按 `ToolbarLayout` 出按钮，分组折叠进渲染；`···` 自定义面板接通布局的显隐 / 折叠 / 分隔符；「模板插入」等命令接通；执行计划 EXPLAIN 进工具栏目录（12 项里 8 项有命令）；书签按下态跟光标走。
- 结果格编辑分三段落地：本地层（判据 + 变更集）→ 增删行 / 复制 / 重置格 / 撤销重做 → 写回提交整段一个事务；只读档支持排序 / 筛选；结果行定位键探测（来源表 → 元数据端口 → `key_columns`）。
- 文档元数据：文件头 `@rds:` 声明解析（从严）、sidecar 与项目 `.RSmeta/doc-meta` 两条载体；按文件 size 判档（超大文件不读盘）；写盘失败二次确认（重试 / 另存为 / 取消保存）；历史面板落新栈并接版本轮询。

## 取数通道与结果集

- 取数能力声明与策略骨架（B1/B2），四个驱动声明进能力表并与实现互锁。
- 四驱分页取数落地（B5a–B5d）：SQLite 首次真 push、PG `query_portal` 服务端挂起、DuckDB `execute_paged` 覆写、MySQL 逐行停解码。
- PG 服务端游标会话 `CursorSession`（位置留在服务端、续取同一快照），`fetch_exec` 按能力选路（B3）。
- 插件通道补 `execute_paged` 并上报取数事实 `applied`，宿主不再替对端猜；`Applied` 增 `consistency`，把「续取可能漂移」变成事实；`Applied.limit` 收归能力表，声明与事实只有一份真源。
- 取数档位改 500 / 500，「取全部」为 `cap=None`；「直接获取所有结果集」设置项接入执行网关；结果区「统计行数」接通，状态行摆成「行数 500 / 共 12,345」。
- NULL 按真值位图贯穿：网格显示、列统计、查看引用行谓词、DuckDB 桥接写值、CSV 导出（NULL / 空串 / 字面 `NULL` 三分）。
- 网格释放组件滚动能力（滚动条常驻、关弹性回弹）；列宽上限 600px；斑马 / 竖线 / 密度三项做成设置项，设置变更即时重灌结果集样式。
- 六处弹层迁到窗口级 Dialog（取全部确认、自动刷新配置、跳转到列、复制列名、筛选设置、SQL 全文）；空态与状态行分隔线改用 kit 组件。

## 连接、隧道与凭据

- 会话身份键 `SessionKey`，凭据只进不可逆摘要；隧道所有权改 `TunnelLease` 租约；共享隧道池按「代理 + 目标 + 认证 + TLS」复用一条隧道。
- 隧道审计补齐：`proxy.created` 有下文、隧道回收带 proxies 计数、插件隧道进出审计；插件 `host.ssh.open/close_tunnel` 与宿主接线（含项目根变化同步路径槽）。
- 凭据引用制：驱动配置收引用（双轨不变行为）、`host.secret.resolve`、引用制驱动不再收明文凭据、`host.request_credential` 按设施接线。
- TLS 与证书：拨号地址与证书名分离、MySQL 证书名可覆盖、SSL 词汇按实际实现注入；勾了「校验服务器证书」不再静默降级；插件 TLS 校验无法兑现即拒绝建连。
- URL 解析：userinfo 按 authority 内最后一个 `@` 切——口令里的裸 `@` 不再把半截口令留在主机段。

## 插件宿主

- `permissions.host` 真正进入权限面（登记 + 未知项 + 清单链）。
- 反向 Host API 全部方法有归属：`host.notify` 过窗截断并进审计、`host.log` 按字符过窗截断、`host.storage` 修临时文件竞态 + 零 TTL 语义 + 单值上限 + 写审计。
- 插件崩溃与会话失效真正告诉用户（不再是「只打日志」）；插件动宿主能力的审计进面板。

## 审计与留痕

- 首次建连审计落地（`Opened` 从死变体变成真事件，带凭据来源 `cred`）；连接级审计事件与读取端点；执行结果携带审计留痕。
- 右栏新增「审计」面板：三桶只读可翻页、时间窗口过滤、级别下限过滤、当前页复制 CSV。
- 编辑器状态栏摆「已记入审计」徽标。

## 数据对象与数据库内省

- 四个驱动补表汇总事实（行数估计 + 索引个数），SQLite 的行数显式不给。
- PostgreSQL 视图 / 物化视图补源版 DDL；DuckDB 恢复真实 schema 层，内省四处按 schema 取；MySQL 索引 / 触发器、SQLite 触发器、DuckDB 序列内省真正落地，能力位与实现对齐。
- MySQL 写路径按语句类别切文本协议（DDL 不再撞 1295）；空 schema 收口（`schema_arg`）并给 DuckDB 补 `main` 兜底。
- 连接属性透出驱动真值，族回退写明「由 X 替代 Y」；导航右键补「重命名…」，与 F2 共用行内重命名处理器。

## 驱动

- MySQL：DECIMAL / UNSIGNED / BLOB 三类取数失真修正并挂真机双档矩阵；二进制大整数按列声明类型出 Arrow。
- PG 补 timetz / money / bit 的 wire 解码；`pool_status` 报真实占用，不再写死。
- SQLite 混合类型列不再丢值、缺列不再静默变 NULL；DuckDB 取数改两遍转换，修掉改值与纳秒截断。
- Arrow 值 → `Value` 保真：亚秒不抹、日期 / BLOB 口径归一；大整数排序 / 分组 / 统计改走 `i128`。
- 取消全改真中断（PG `CancelToken`、MySQL 另一条连接 `KILL QUERY`、SQLite / DuckDB 连接级中断），取消令牌按请求登记；文案改为「已放弃等待（服务端可能仍在执行该语句）」。
- 事务独占连接：PG / DuckDB / SQLite 事务期间独占，commit / rollback 后立即归还。

## 连接对话框

- 「选择档案」模态落成 540px 卡片（引用器形态收口），补键盘漫游与搜索自动聚焦、类型筛选 chips、引用卡片显示「被引用 N 处」；档案被删后引用字段仍显示旧名，不退回「未引用」。
- 密码行增加强度提示；Header 缺失态改用 danger 圆点；修三处「语义色压灰面」对比度不达标。
- 草稿降级为进程内暂存（取消落库 / 恢复）；巨型 `render.rs` 按页 / 块拆为 8 个文件。

## 设置

- 行内说明收敛为悬停（77 项 → 21 项），页级与组级说明压成一句话。
- 新增设置页独立预览窗口（`examples/preview`）。
- 自由文本设置项改竖排并占满行宽；开关与自由文本控件补读屏名。
- SQL 格式化页拆为「排版 / 忽略标记 / 保存与运算符」三组；外观页「窗口材质」并入「窗口与标签栏」组。
- 新增临时溢写上限设置项。

## 工作台与引擎健康

- 底栏改为分析引擎入口；新增「分析引擎健康度」Sheet；分析实例内省快照走 control 连接；会话暴露角色与运行态（含当前语句）。
- 文档身份改取 `rds-ids`、只读位塌成 `bool`；名册刷新改后台取数、主线程回投；项目中心点击不再在 UI 线程取快照。
- 查询缓存不再跨 schema / 写 / 事务串数据；事务态取连接不再 ping 死锁。

## 工程与工具链

- 编辑器四 crate 收进 `crates/editor/`，门禁 ② 增「对外单一入口」断言；`DocumentId` 下沉到零依赖 `rds-ids`。
- `cargo check-all` 报错与全部 rustc 告警清零：`result_panel` 预览示例补 `actual_rows`；`mysql_native.get_indexes` 的 `schema` 形参显式忽略；三条驱动真机靶删掉多余的 `Applied` 导入；`connection_dialog` 帮助测试删掉无用的 trait 导入；`type_fidelity_matrix` 删掉重复的 `let db`；`workbench` 退掉零引用的 `rds-kernel`。
- `engine::duckdb::health` 读引擎设置改显式 `::VARCHAR`：DuckDB 2.0 的 `current_setting('threads')` 返回 BIGINT，旧的文本假设会让健康度面板整块报错。
- 三个同名预览 example 的 target 名各带 crate 前缀（`settings-preview` / `result-panel-preview` / `connection-dialog-preview`，文件名仍是 `examples/preview.rs`）：cargo 按 target 名出文件，同名会在同一 target 目录里抢 `preview.exe` / `preview.pdb`。
- Mock 首次落库不再偶发「另一个程序正在使用此文件」：库文件不存在时跳过「先建后查」那次预开，交给引擎一次 ATTACH 建好（Windows 上刚创建的库文件可能被杀软 / 索引器瞬时占用）。
- 工作台导航用例跟上「DuckDB 真实 schema 层」后的树形（catalog → schema → 类别文件夹），属性提示用例补揭示动效结算（首帧 ≠ 稳定帧）。
- `engine_health` 的裸 px 收进 rem 尺寸常量表；`chrome` 高度常量改 rem 倍率，随界面字号缩放；UI 侧空态 / 分隔线 / 列表容器统一迁 kit 组件层。

## 本版验证

- `cargo check-all`：**0 error / 0 warning**。
- `cargo clippy-all`：exit 0、**0 error**；存量风格 lint 仍在千条量级（仓内 `release-pipeline.md` / `hardening-plan.md` 已记为「存量债、幂清后加 `-- -D warnings`」，CI 因此不设硬门禁）。
- `cargo test --workspace`（串行、`--no-fail-fast`）：**280 个测试目标（248 个 test target + 32 组文档测试）全绿，5663 passed / 0 failed / 41 ignored**；两个真库探针（`probe_duckdb_extensions` / `probe_and_connect_all_fixtures`）按既有口径排除。
- 连跑四轮全量：第一轮 3 个用例失败（DuckDB `current_setting` 返回 BIGINT、揭示动效未结算、DuckDB 恢复 schema 层后导航契约变化），逐个定位修完后；第二、三轮又各暴露出一个**偶发**用例（Mock 首次落库的文件瞬时占用、执行通道 `Started` 被当成终态），均已从产品侧/用例侧修掉，第四轮 5663 全绿。

## 下载与校验

| 平台 | 文件 | 说明 |
| --- | --- | --- |
| Windows x86_64 | `rds-app-0.2.16-windows-x86_64.zip` | 解压即用，含 DuckDB 2.0.1 动态库与 `assets/` |
| 校验 | `rds-app-0.2.16-windows-x86_64.zip.sha256` | `Get-FileHash -Algorithm SHA256` 或 `sha256sum -c` |

- **未签名**：首次运行会有 SmartScreen 提示，选「更多信息 → 仍要运行」。
- macOS / Linux 包在定版（`v*`）标签里出，beta 只构建 Windows。
- 本版与 `0.2.15` 的库兼容：DuckDB 仍是 2.0.1（`storage version 69`），旧版 1.5 内核依旧打不开新库。

## 已知问题

- beta 只出 Windows 包；Linux / macOS 需要等定版标签。
- 未签名、未公证：Windows SmartScreen 会拦一次。
- 驱动能力靠插件：Oracle / SQL Server 需要装对应的驱动插件包，且两版 Oracle 互斥（默认装 Rust 版）。
- 主题包是 opt-in，需要在外观设置里手动选择才会启用。
- 整项目导出、文件引用、全局版本回退 UI 后置。
- `cargo fmt --check` 仍不作闸门：存量文件有 rustfmt 漂移，本仓只格式化本轮 hunk。
- DuckDB 单库现在如实露出 schema 层（`main` 一级），导航多一次展开；只想要「表 / 视图」直达的旧习惯需要适应。

**完整对比**：https://github.com/ling-love-xin/RdataStation-v2/compare/RDS-beta-0.2.15...RDS-beta-0.2.16
