<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/public/rds-icon-dark.png">
  <source media="(prefers-color-scheme: light)" srcset="assets/public/rds-icon-light.png">
  <img alt="RdataStation" src="assets/public/rds-icon-light.png" width="88">
</picture>

<h1>RdataStation v2</h1>

**本地优先的数据库分析与查询工作台**

*Analysis begins where the query ends.*
*取数立本，分析明道；数不虚取，析不妄断。*

[![Rust](https://img.shields.io/badge/Rust-edition%202024-000000?logo=rust&logoColor=white)](https://www.rust-lang.org)
[![GPUI-kit](https://img.shields.io/badge/GPUI--kit-0.12.0-4B8BBE)](https://gpui-kit.com)
[![DuckDB](https://img.shields.io/badge/DuckDB-2.0.1-FFF000)](https://duckdb.org)
[![SQLite](https://img.shields.io/badge/SQLite-rusqlite-003B57?logo=sqlite&logoColor=white)](https://sqlite.org)
[![Crates](https://img.shields.io/badge/workspace-35%20crates-6E4AFF)](#架构)
[![Status](https://img.shields.io/badge/status-beta-blue)](#发布与验证进度)
[![License](https://img.shields.io/badge/license-MIT-blue)](LICENSE)

**简体中文** · [English](README.en.md)

<br>

<img alt="RdataStation v2 界面轮播：洞察 · 资产库 · SQL 编辑器 · 草稿箱搜索 · Mock 造数 · 数据库导航" src="assets/screenshots/RDS-beta-0.2.18/readme-scroll.gif" width="920">

<sub>界面轮播 6 屏：洞察 · 资产库 · SQL 编辑器 · 草稿箱搜索 · Mock 造数 · 数据库导航（Windows · 深色主题）· <a href="#界面预览">看全部截图 ↓</a></sub>

</div>

---

> **查询跑完了，接下来呢？**
>
> 导出 CSV → Excel 打不开 → 换 Python 写 pandas → 再贴进 Jupyter……
> RdataStation v2 想补的正是这一段：**让「查询之后」的分析留在同一个工具里。**

## 目录

- [这是什么](#这是什么)
- [业务](#业务)
- [十个亮点](#十个亮点)
- [界面预览](#界面预览)
- [一条主线：从连接到结论](#一条主线从连接到结论)
- [架构](#架构)
- [模块与进度](#模块与进度)
- [与主流工具的对照](#与主流工具的对照)
- [技术栈](#技术栈)
- [快速开始](#快速开始)
- [质量与验证](#质量与验证)
- [文档地图](#文档地图)
- [路线图与已知边界](#路线图与已知边界)
- [致谢与声明](#致谢与声明)

## 这是什么

RdataStation v2 是用 **Rust + GPUI-kit** 重构的桌面数据库工作台：单体应用，35 个按业务能力组织的 crate，依赖只向下、无环，**零遥测、零云同步、零登录**。

它不试图做「又一个全能数据库客户端」。它把重心放在三段常被割裂的工作上：

| 阶段 | 通常的做法 | RdataStation 的做法 |
| --- | --- | --- |
| **取数** | 连接、浏览、写 SQL | 照做，但把地基做厚：4 类引擎 · 元数据三级缓存 · 大 schema 分页 |
| **分析** | 导出到 Excel / pandas / Jupyter | **结果集一键进本地 DuckDB**（不重跑源库）· 列 / 表 / 库画像 · TOML 规则引擎 |
| **留证** | 结果散落在临时文件里 | **资产库**：只读、有版本、带来源与 sha256 指纹，可复现 |

再加两件周边：**草稿箱**（项目私有的临时探索区）与 **Mock 造数**（把表结构变成可用测试数据，只写分析引擎，永不回源库）。

### 明确不做的事

图表 / 仪表盘 / 报表（留给插件生态）· 跨源写入 · 结果网格就地编辑 · ODBC / ADBC 主干 · 用假数据填充空态。

### 项目规模

| 指标 | 数值 |
| --- | --- |
| 工作区 crate | **35**（34 个业务/基础 crate + `app` 装配层） |
| Rust 代码 | **606,026 物理行**（非空 562,730），1,483 个 `.rs` 文件（`crates/`，不含 `target/`、`v1/` 历史区与 `vendor/`；2026-12-06 本机实测，口径见 [质量与验证](#质量与验证)） |
| 迁移资产 | **4 套** SQLite / DuckDB 迁移目录，双版本账本 |
| 内置驱动 | **4 条原生**（SQLite / DuckDB / PostgreSQL / MySQL）+ Oracle / SQL Server 驱动插件 |
| 文档 | 5 类模块文档集（入口 / 原型 / 交互稿 / 架构 / 开发方案 / 手册） |

## 业务

> 业务视角：RdataStation 服务谁、解决哪段工作流、业务模块如何组织、近期业务往哪个方向走。能力与技术细节见 [十个亮点](#十个亮点) 与 [架构](#架构)。

### 业务定位

把「查询之后」的分析工作留在同一个本地工具里闭环：**取数 → 分析 → 留证**，每一步都留得住来源。业务上它不跟全能客户端拼引擎数量，而是补「结果拿到手之后」这段被割裂的日常——导出、换工具、重跑、丢来源。

### 服务对象与场景

| 角色 | 他们最常做的事 |
| --- | --- |
| 数据分析师 | 写 SQL 拿到结果 → 就地聚合 / 画像 → 结论归档留证 |
| 数据工程师 | 连多个数据源 → 探索大库结构 → 为下游准备测试数据 |
| 开发者 | 本地库随手查 → 结果快速导出 → 长脚本书签 / 折叠管理 |
| 数据运维 | 跨库对账 → 只读核对 → 不碰生产 |

### 典型使用场景

| 使用场景 | 用户实际在做什么 | 产品怎么支撑 |
| --- | --- | --- |
| **数据源接入与浏览** | 把 MySQL / PostgreSQL / SQLite / DuckDB 等源连进来，看清里面有哪些库、表、字段 | 4 类引擎 · 连接对话框 · 元数据三级缓存 · 数据源树 + 跨连接搜索 · 标签体系 |
| **SQL 编写与执行** | 打开编辑器写 / 改 SQL，格式化、转译方言、补全，执行并看到真实结果 | 三模式内核 · 三条执行通道 · 格式化保真 · 书签 / 折叠 · 命名参数绑定 |
| **结果就地分析** | 拿到结果不导出，就地筛选、排序、聚合，细看具体值 | 值查看器（JSON 树 / Hex / 图片）· 结果集就地进本地 DuckDB · 五种导出 |
| **数据画像与质量检查** | 让工具自动出列 / 表 / 库画像，按规则检查数据质量，结论可复现 | 洞察六 Tab · TOML 规则引擎 · 四维质量评分 |
| **准备测试数据** | 把表结构变成可用的测试数据，不碰生产库 | Mock 造数 · 字段预设 · 自定义生成器 · 工作日历 |
| **结论留证与归档** | 把重要结果正式存下来，带来源、可追溯、可复现 | 资产库 · sha256 指纹 · 版本历史 · 全局 / 项目归档 |
| **临时探索与笔记** | 随手记想法、跑本地脚本、在项目里做不落正式的探索 | 草稿箱 · 连接元信息随文件走 · 内容搜索 |
| **跨源只读对账** | 多个源挂进同一条会话做跨源查询，只读、不复制数据 | 联邦查询 · 凭据会话级 Secret · 写语句拦截 |
| **工作台个性化** | 调整主题、字号、类型样式，偏好可审查、可进 git | 独立设置窗口 · 类型样式矩阵 · 打开配置文件 |

### 常见痛点与解法

> 挑几个最常见的「查询之后」场景，看 RdataStation 怎么把坑填上。每个解法都对应真实实现，不是概念宣传。

**① 结果没出处：这张表是哪来的？**

- **痛点**：两天前导出的 CSV，忘了是哪个库、哪条 SQL、什么参数跑出来的；被问「这个数准吗」，回答不上来。
- **解法**：结果集工具栏**实时写血缘**——来源连接、耗时、影响行数都留痕，行的来源看得见；归档进资产库时自动带上**来源 + sha256 指纹 + 版本号**，文件变没变、哪一版是谁导的，一目了然；查询失败也留痕，**绝不回填假值**凑数。

**② 结果到手就散：分析要换三个工具**

- **痛点**：查询跑完，聚合要导出 Excel，画像要开 pandas，来回倒腾还容易对不上数。
- **解法**：结果集**一键进本地 DuckDB** 做二次分析——**不重跑源库**，源库断了、慢查询不想重跑也照样分析；上限行数**明示**（截断会写清「另有 N 行未参与」）；分析结论落**新结果集**，原结果一行不动。

**③ 大库打不开：十万张表，光展开就卡死**

- **痛点**：大 schema 的库，导航树展开要几十秒，找一张表靠翻。
- **解法**：元数据**三级缓存**（内存 → 每连接 SQLite → 实时内省）逐级回填；对象超 500 时首屏只取一页 +「加载更多」按 offset 追加；Quick Open 十万对象实测 **158ms → 1.5ms**；还能跨连接搜索命中后「在树中定位」。

**④ 造测试数据：怕碰脏生产库**

- **痛点**：要给下游造一批测试数据，直接在生产库上生成谁都不敢。
- **解法**：Mock 造数**只读表结构**（列名 / 类型 / 可空 / 主键），**代码里没有任何一条写回源库的路径**；产物只落本地分析引擎，出口绝不覆盖已有表；同 seed 同配置**逐值可复现**，测试环境与数据能对上。

**⑤ 结论复现不了：报告里的数字，别人跑不出来**

- **痛点**：规则和口径存在脑子里，换个人、换个环境就复现不出来。
- **解法**：洞察规则以**文件为唯一真相源**（进 git、可 diff、目录一改即热加载）；采样口径永远写在界面上（`LIMIT 500`）；空表不给假分数；归档结论带指纹和版本，报告可追溯。

**⑥ 跨库对账：两个库的账，要分别连、分别查、手动拼**

- **痛点**：订单在 MySQL、流水在 PG，对账要开两个客户端来回切。
- **解法**：把多个已连接源挂进**同一条 DuckDB 会话做只读联邦查询**——不复制数据、不回写任何源库；跨源必须写 `<别名>.<schema>.<表>`，两源同名报错、不猜归属；写语句在 ATTACH 层直接拦截。

### 近期业务迭代

> 0.2.7 → 0.2.18 之间 `main` 合入的迭代，按业务域提炼（逐版条目见 [`docs/release/notes/`](docs/release/notes/)）：

| 业务域 | 本轮迭代 | 业务意义 |
| --- | --- | --- |
| **分析内核与联邦（M2 / M8）** | 内核收成三档（源库直连 / 本地加速 / 联邦共用一个开会话出口）→ 引擎收成「一个分析实例 + 每编辑器一条会话」→ 会话收成「一条源一行、一会话一 owner」→ 执行通道四块接线（加速 / 联邦接内核、owner 归文档、可用性快照、失败不回落）；DuckDB 升到 2.0.1（`storage version 69`，明确不做 1.5 兼容） | 跨库对账从「开两个客户端来回切」变成一条 SQL；`tmp_q_ JOIN 源表` 从能力缺失变成会话边界问题 |
| **结果集（结果面板）** | 所有权收口成一份 typed `Rows`（编辑另起 overlay，`None` = 真 NULL）· 落表模式（>96 MiB 落本地 DuckDB，Rust 侧只留 500 行窗口）· 导出与渲染解耦 + 类型保真（五个文本编码器流式写盘、DuckDB 档走 `COPY` 并按驱动声明加 `CAST`）· 网格按真值收口（行高 20 / 表头 28·50、矩形选区、数组列三级展开、31 条键位） | 百万行 × 20 列可看、可改、可导出；**导出不再先物化整份文本矩阵**，DECIMAL / 时间 / BLOB 不在导出时变样 |
| **编辑器** | 拆成 `editor/{model,services,ui,runtime}` 四个 crate 并整删旧 crate（接缝扩到 11 条方法）· 补模式轴与方言轴（模式持久化、方言 18 项、转译「先预览再确认」）· 书签整套回归（落盘 + 行锚找回 + 编辑后行号校正）· 语言档案 38 档 + 不可见字符三档开关 · 解释计划面板 + 函数手册弹层 | 「改过就关不掉」的死结解开；18 种方言切换不靠记忆；书签换个环境仍能找回原行 |
| **列血缘** | 从弹窗清单变成**真画板**：单画布卡片 + 字段行 + 悬浮链条树，`WITH` 里的 CTE 画成独立节点并继续穿透到基表；表级实线 / 字段级虚线，作用域可选选区 / 全文 / 单条语句 | 「这个数从哪来」可以指着图讲，不再靠口头追溯 |
| **连接与安全** | 连接配置中心成型（三域计数 / 列表 ⇄ 表单 / 密钥三档切档重加密）· 连接级策略能压过环境策略（DML 确认 / 审计 / 超时 / 行数上限，PROD 徽标，schema 白黑名单）· `SessionKey` + `TunnelLease` 隧道池 + 凭据引用制（勾了「校验服务器证书」不再静默降级）· 只读审计面板 · 网络节点有序引用链打通到界面 | 生产库有了**可指认的边界**：谁能改、改前要不要确认、连过几次，都留痕 |
| **资产与分析资源** | 表型资产入库与整表升级 · 文件资产 CAS 发布 / 取回 / 归档 · 表资产冻结快照（元数据表 + manifest + 快照索引）· 全局引用按版本 pin 并可固化成项目内独立表 · 回收站收成唯一入口（项目 / 全局三路来源合并） | 结论可复现、可回溯、可分发；删除只有一条路，绕不过回收站 |
| **插件与驱动** | 插件管理页成型（驱动登记总表 / 批量启停 / 操作留痕 / 依赖守卫）· Oracle 与 SQL Server 原生 Rust 驱动插件 · 内核自带 sqlx 驱动退役，每族一条官方驱动 + `sqlx-rust` sidecar · 插件 Host API 每个方法有归属与配额（`host.notify` / `host.log` 过窗截断、`host.storage` 修竞态） | 驱动从编译期绑定变成**可装卸的能力**；插件崩了弹给用户，而不是只写进日志 |
| **界面与国际化** | 整界面切英文（11 个区域跟随，词表 1089 → 1661）· 11 处面板工具栏迁进同一容器 · Mica / Mica Alt 窗口材质 · 主密码解锁窗 · 项目中心退役并入全局设置 | 英文用户不再是「半个界面」；同一套面板口径贯穿全工作区 |
| **工程门禁** | 工具链钉 `1.100.0`（`rust-toolchain` / CI / 发版三处对齐）· `cargo clippy --workspace --all-targets -- -D warnings` 存量风格告警 **1366 → 0**，0.2.20 全量复验仍 **0 error / 0 warning**（`Finished dev profile in 7m 31s`）· 0.2.20 全量复跑 **324 个 test result 块 / 6532 passed / 0 failed / 44 ignored** · Linux CI 的跨平台断言红灯本版清零（`engine` 4 / `kernel` 1 / `paths` 1） | 接手成本低于「先关掉告警再看代码」 |

### 业务设计原则

1. **本地优先，数据不出门**——零遥测、零云同步、零登录；凭据 AES-256-GCM 落盘，网络链走 SSH / SSL / 代理。
2. **真实不造假**——失败留痕不回填假值、格式化不丢注释、空表不给假分数、未注册的能力不宣传。
3. **状态跟文件走**——书签、折叠、连接元信息以 sidecar 快照持久化（rds-file-meta），换个环境也能复现工作现场。
4. **UI 统一即体验**——rds-design 设计规范（4px 网格 / 字号层级 / 视觉层级 / 组件统一）落地各模块，mock / settings / result_panel 按同一套组件语言收敛。
5. **性能即体验**——十万表分页、文本视图缓存、大值裁剪上界，让「用起来快」成为默认。

## 十个亮点

### ① 双引擎 · 双层数据

SQLite 记事务元数据（连接、历史、草稿、资源目录、洞察缓存、日志），DuckDB 做分析计算（二次分析、联邦查询、画像、造数、快照）。**两套迁移器、两本版本账本，不可混用**——`ProjectAnalysis` 会被 SQLite 迁移器直接拒绝，建库产物还要断言头部 `DUCK` 魔数。

数据分两层：**系统级共享**（跨项目复用的连接与分析库）+ **项目级物理隔离**（`.RSmeta/` 随项目走，项目之间互不可见）。

### ② 查询之后的二次分析

对任意结果集点「分析」：数据被桥接进本地 DuckDB 做聚合，**不重跑源库查询**——源库断了、慢查询不想再跑一遍，照样能分析；分析的对象就是你眼前这份数据。上限 20,000 行**明示**（截断会写清「另有 N 行超出上限未参与」），结论落**新结果集**，原结果一行不动。

### ③ 为十万张表准备的元数据管线

三级缓存：**L1 进程内内存**（命中 <0.1ms）→ **L2 每连接 SQLite**（<5ms，连接池复用）→ **L3 实时内省**（10~500ms，*不是缓存*，是事实源）。命中即返回，L2 / L3 结果逐级回填。

大 schema 不硬扛：对象数 > 500 时首屏只从索引取一页 + 「加载更多」按 offset 追加；计数直接来自索引，展开 schema 不再为标题里的数字全量物化；内省级别按对象数自适应降级。

### ④ Mock：把表结构变成可用的测试数据

**不读你的数据，只读结构**（列名 / 类型 / 可空 / 主键）。**143 种生成器 · 15 个分类**，含对数正态 / 泊松 / 指数 / 帕累托 / Beta / 二项等分布族（自建实现，不引第三方分布库）与时序数值；**工作日历落在列上**（工作周掩码 `1111100`、节假日、调休、可跨零点的上下班时段）。

三条硬边界：生成 ≠ 写入（生成只产内存临时表 + 预览）· 只能落分析引擎与项目文件（**代码里没有任何一条写回源库的路径**）· 出口绝不覆盖已有表。同 seed 同配置 → 逐值可复现。

### ⑤ 洞察：加一个 TOML 就多一种规则

摘要 / 列画像 / 表探查 / 多列 / Schema 报告 / 快照历史六个 Tab，一个目标一份结论，**采样口径永远写在界面上**（`LIMIT 500`）。

规则引擎三层作用域（内置 16 条 → 全局 → 项目），**正文以文件为唯一真相源**（进 git、可 diff、目录一改即热加载）；两道安全门：规则 SQL 过解析期静态门，项目规则过信任门。四维加权质量分（完整度 / 唯一性 / 类型一致性 / 分布，阈值 85 / 70 / 50 / 30），**空表不给假分数**。

### ⑥ 本地优先，凭据不出门

无遥测、无云同步、无账号体系。连接密码以 **AES-256-GCM** 落盘（`AES:` 前缀、幂等加密，启动时一次性迁移明文存量）。网络链支持 SSH 隧道 / SSL / SOCKS5 代理，含 known_hosts 校验。**严格模式不做静默降级**：缺少认证或网络档案时如实报错，而不是悄悄用明文重连。

### ⑦ 工程纪律：端口与契约

视图层的核心模式是**宿主端口**——feature crate 定义 `trait XxxHost` 并自带视图，`workbench` 只做转接，`workbench_shell` 只放两侧共用的纯数据。四个后台任务模块同构（进程级单工作线程 + 结果槽 + 定时泵），**`render` 是纯读路径**。

有自动化契约测试盯着两条硬规矩：**零裸尺寸**（尺寸只走 `crates/workbench_shell/src/ui.rs` 常量）与**零裸色值**（取色只走主题 token）。规则文档写着「宣传稿的铁律：数字只为表达服务，口径以模块文档为准」。

### ⑧ 一个内核，三种文档模式

同一个编辑器内核支撑三种文档模式，命令面板三个入口分开：**新建查询**（`Ctrl+N` = SQL）· **新建笔记**（分析）· **新建文件**（通用）。模式只决定挂哪些服务与结果区，核心始终是同一套文本缓冲与渲染管线。

- **通用（`.txt`）**：带高亮的记事本，**不连数据库**；本地脚本走独立链（环境选择器 + 运行按钮 → 结果卡片），不碰连接。
- **SQL（`.sql`）**：脚本 + 连接 + 执行 + 停靠结果面板；五条执行入口（当前语句 / 选区 / 全部 / 批量 / 新结果标签页）× 三条执行通道（源库 · 本地 DuckDB 加速 · 联邦），不可用通道置灰并写明原因。
- **分析（`.rdsnote`，标签 `NOTE`）**：笔记本式单元序列——新增 / 删除 / 上移下移 / 复制 / 运行，SQL / 文本类型徽标，内联网格上限 200 行，空态引导。**进行中**：单元正文复用编辑内核、完整会话与 kernel 执行属 Phase 1c 搁置项（见 [路线图](#路线图与已知边界)）。

### ⑨ 只读联邦查询

把多个已连接的源挂进同一条 DuckDB 会话做跨源**只读**查询，不复制数据、不回写任何源库。

- **两层 scanner 同池**：L1 官方（MySQL / PostgreSQL / SQLite / DuckDB 文件 / Parquet / CSV / httpfs）；L2 社区（Oracle 等，`INSTALL … FROM community`）。扩展显式管理——关掉 DuckDB 默认的自动安装 / 自动加载，不静默联网下载。
- **门控**：至少两个已连接且开启 DuckDB 本地加速的连接才出联邦档。
- **主源语义**：未限定表名只在主源解析；跨源必须写 `<别名>.<schema>.<表>`（L2 两段 `<别名>.<表>`），两源同名报错、不猜归属。
- **凭据与边界**：凭据走会话级 Secret、不落盘，出引擎前脱敏；写语句在 ATTACH 层直接拦下（不做语义分析，宁可多拒一句，不能放过去真写）。
- **缺口**：L3 桥接（两种 scanner 都没有的源按「拉行 → 临时表」接入）· SQL Server 真机 · 扫描 / 拉取行数可见 · 扩展安装动作与进度呈现。

### ⑩ 三模块统一标签体系

独立 `rds-tag` crate 提供统一模型与定义存储：全局 / 项目两域、`(name, scope) WHERE deleted_at IS NULL` 部分唯一索引、软删后可同名重建、跨库按 `tag_id` 批量解析定义。三个消费方均已接线：

- **导航连接**：连接级轻量标签——行内 chip（色点 = 名称哈希 → 主题语义色分档，不直渲 hex）· 标签编辑器（已加 chip 集合 + 追加输入框）· 搜索 `tag:` facet · facet 标签按引用数降序。**保持轻量，不做批量打标**。
- **分析资源**：做重——列表按标签筛选 · 详情打标 · 批量打标。
- **草稿箱**：项目域标签 + `scratchpad_tags` 关联表，列表标签筛选；归档时标签跨域携带（同名复用全局定义，避免同名异色）。
- **管理覆盖层**：导航面板标题栏「更多（⋯）→ 管理标签…」打开——批量重命名（关联按 `tag_id` 自然跟随）· 清理空标签（软删）· 跨库引用数聚合展示。

## 界面预览

### 实际运行截图

> 以下为 **2026-12 开发版 rds-app（0.2.18 截图集）** 在 Windows · 深色主题下的真实运行截图。界面会随版本演进，以 Release 包为准。

| 截图 | 说明 |
| --- | --- |
| ![洞察](assets/screenshots/RDS-beta-0.2.18/洞察.png) | **洞察**：表画像 · 质量评分 18/53 · 列分布（缺失 / 唯一 / 统计）· 值分布 · 17 项检查与未命中项 |
| ![资产库](assets/screenshots/RDS-beta-0.2.18/资产库.png) | **资产库**：归档 SQL 资产 · 内容预览 · 版本历史 · 属性与内容指纹 |
| ![编辑器 · SQL](assets/screenshots/RDS-beta-0.2.18/编辑器-sql.png) | **编辑器 · SQL**：CTE 长查询 · 方言与执行通道 · 结果停靠 · 状态栏布局 |
| ![列血缘](assets/screenshots/RDS-beta-0.2.18/编辑器-sql血缘.png) | **列血缘**：选区 → 2 张源表 + 2 个 CTE → 结果集；节点、链路与字段级追踪 |
| ![草稿箱搜索](assets/screenshots/RDS-beta-0.2.18/草稿箱-搜索.png) | **草稿箱搜索**：跨文件内容搜索 · 全局替换 · 命中文件与行上下文 |
| ![Mock 造数](assets/screenshots/RDS-beta-0.2.18/mock.png) | **Mock 造数**：列级配置 · 1000 行预览 · 场景模板 / 场景种子 · 生成历史 |
| ![数据库导航](assets/screenshots/RDS-beta-0.2.18/数据库导航栏.png) | **数据库导航**：数据源树（库 / 表 / 列 / 视图 / 存储过程 / 序列 / 触发器）· 右侧属性面板 |

> 截图按版本归档在 `assets/screenshots/<版本>/`：本组位于 `RDS-beta-0.2.18`，历史版本保留在 `RDS-beta-0.2.7` / `RDS-beta-0.2.4` / `RDS-beta-0.2.2`。标题下方的轮播 GIF（`readme-scroll.gif`）由同目录 6 张原图合成。

### 设计原型

> ⚠️ **以下是设计原型，不是应用截图。** 仓库自带的 `*-prototype.html` / `*-showcase.html` 是**自包含、可离线打开**的交互稿（明暗双主题可切、多状态可点），用来在实现前锁定布局与交互；它们与《UI 规格》《主题设计》同源，但**不是运行中应用的截图**。

**怎么看**：克隆仓库后用浏览器直接打开对应文件即可（无需构建、无需联网）。在 GitHub 文件地址前加 `https://htmlpreview.github.io/?` 也能在浏览器里直接预览——该预览服务非本项目提供，可用性不保证。

| 模块 | 原型文件（浏览器打开） | 能看到什么 |
| --- | --- | --- |
| 工作台整体布局 | [`layout/layout-proposal.html`](docs/architecture/layout/layout-proposal.html) | 五段布局：标题栏 / 活动栏 / 左右 Dock / 状态栏 |
| SQL 编辑器 | [`editor/editor-prototype.html`](docs/architecture/editor/editor-prototype.html) | 三模式（文本 / SQL / 分析）· 执行中与中断 · 结果集上限淘汰 · 快速过滤 · 单元运行与 stale |
| 数据源树 | [`database/database-navigator-prototype.html`](docs/architecture/database/database-navigator-prototype.html) | 双通道徽标 · 归属域列 · 「筛选 ▾」弹层 · 右键菜单 · 空态 · v5→v7 密度对比 |
| 洞察 | [`insight/insight-prototype.html`](docs/architecture/insight/insight-prototype.html) | 五个 Tab 可切换 · 质量色阶 · 规则对话框（含禁用与校验失败）· 空态 / 骨架 / 过期错误 |
| Mock 造数 | [`mock/mock-prototype.html`](docs/architecture/mock/mock-prototype.html) | **18 个场景**：导入结构 · 生成中 · 生成器分类与搜索 · 列编辑 · 场景模板 · 多表结果 |
| 资产库 | [`analytics_resource/analytics-resource-prototype.html`](docs/architecture/analytics_resource/analytics-resource-prototype.html) | **12 个场景**：归档 · 取回 · 版本历史 · 回收站 · 索引修复 · 只读被拒 |
| 草稿箱 | [`scratchpad/scratchpad-prototype.html`](docs/architecture/scratchpad/scratchpad-prototype.html) | 项目工作区 · 树与交互 |
| 项目管理 | [`project/project-prototype.html`](docs/architecture/project/project-prototype.html) | 选择器 · 卡片菜单 · 新建 / 设置 · 只读置灰 · 删除需输入项目名 |
| 数据源连接 | [`connection/connection-dialog-prototype.html`](docs/architecture/connection/connection-dialog-prototype.html) | 新增连接对话框 · 五个 Tab |
| Quick Open | [`quick_open/quick-open-prototype.html`](docs/architecture/quick_open/quick-open-prototype.html) | **9 个场景**：名称 / 全文档 / 命令（`>`）/ 单字符门槛 / 无匹配 |
| 设置页 | [`settings/settings-prototype.html`](docs/architecture/settings/settings-prototype.html) | 分段 · 开关 · 搜索 · 恢复默认 · 深色 |
| 明暗主题 | [`theme/theme-preview.html`](docs/architecture/theme/theme-preview.html) | RDS Light / Dark 色卡对照 |

想看带讲解的**视觉版宣传页**，可打开各模块目录下的 `*-showcase.html`（首屏是工作台线框，可点着切状态）。

## 一条主线：从连接到结论

```mermaid
flowchart TD
    A["① 连接<br/>MySQL · PostgreSQL · SQLite · DuckDB<br/>SSH / SSL / SOCKS5 协议链"]
    B["② 导航<br/>数据源树 + 属性面板<br/>元数据三级缓存"]
    C["③ 编辑与执行<br/>一个内核 · 三种模式<br/>源库 / 本地加速 / 联邦"]
    D["④ 结果<br/>多结果集 · 分段抓取<br/>本地筛选排序 · 五种导出"]
    E["⑤ 二次分析<br/>结果集进本地 DuckDB<br/>不重跑源库"]
    F["⑥ 洞察<br/>列 / 表 / 库画像<br/>质量评分 + TOML 规则"]
    G["⑦ 留存<br/>资产库归档<br/>sha256 指纹版本"]
    A --> B --> C --> D --> E --> F --> G
```

工作台是**五段布局**：标题栏 36px · 左右活动栏 48px · 左右 Dock 边栏（起步 240 / 280，随字号缩放）· 状态栏。边栏三模式（显示 / 隐藏 / 收起），**状态权威同步点在 `render`**，单向从共享状态流向 Dock。

### 编辑器：一个内核，三种文档模式

通用（`.txt` 记事本，不连库）· SQL（`.sql` 脚本窗口）· 分析（`.rdsnote` 可执行单元）共用同一文本缓冲与渲染管线；**模式只决定挂上哪些服务与结果区**，命令面板三个入口分别新建三类文档（详见 [亮点 ⑧](#⑧-一个内核三种文档模式)）。

- **执行（SQL 模式）**：当前语句 / 选区 / 全部 / 批量 / 新结果标签页，五条入口 × **三条执行通道**（源库 · 本地 DuckDB 加速 · 联邦），不可用的通道会置灰并写明原因。
- **结果**：结果集上限 5 个（淘汰最久未选中的）· 首段 1000 行、滚到底自动续取、未知总数写 `N+` · 本地筛选排序 · 冻结列 · 「从 N 行起」按行定位。
- **真实**：行的来源（血缘）、连接、耗时、影响行数都写在工具栏上；失败也留痕，不回填假值。「注册了才宣传」——没绑定的快捷键不写进文档。

## 架构

### 三层与 35 个 crate

```mermaid
flowchart TD
    subgraph P0["表现层 GPUI-kit"]
        A["app 装配<br/>窗口 / 主题 / 键位 / 启动顺序"]
        B["workbench 工作台壳<br/>五段布局 · 命令面板 · 宿主端口实现"]
        C["feature 自带视图<br/>导航 · 草稿箱 · Mock · 资产库 · 洞察 · 编辑器"]
    end
    subgraph S0["服务层 feature crates"]
        D["M1 project · M3 connection · M4 database · M5 scratchpad"]
        E["M6 analytics_resource · M7 mock · M8 insight · M9 plugin"]
        F["engine 双引擎底座<br/>驱动 · 缓存 · 迁移 · 持久化 · SQL 服务 · 日志"]
        G["settings · paths · workbench_shell · shared"]
    end
    subgraph L0["数据层"]
        H["系统级<br/>global.db · system/analytics.duckdb · conn 元数据缓存"]
        I["项目级 .RSmeta<br/>project.db · analytics.duckdb · 缓存 · 回收站"]
        J["会话级<br/>DuckDB 进程内存单例 · 临时表族"]
    end
    A --> B --> C
    B --> D
    B --> E
    D --> F
    E --> F
    F --> G
    F --> H
    D --> I
    E --> I
    F --> J
```

**依赖规则**：`app → feature → engine / shared → gpui-kit`。Feature 不得反向依赖 App Shell，也不得进入另一个 Feature 的内部；彼此协作走明确的 command / event / 端口。共享 crate 有门槛：**同一能力有清晰名称且 ≥2 个真实使用方**才进 `shared/`。

### 元数据读取路径

```mermaid
flowchart TD
    A["展开节点 / 搜索对象"] --> B{"L1 进程内内存<br/>命中即返回"}
    B -->|命中| Z["渲染"]
    B -->|未命中| C{"L2 每连接 SQLite<br/>连接池复用"}
    C -->|命中| W["回填 L1"]
    C -->|未命中| D["L3 实时内省<br/>驱动 MetadataBrowser"]
    D --> W
    W --> Z
```

元数据访问有**唯一闸门** `database::MetadataService`，下接驱动 `MetadataBrowser`。缓存**只增不自动删**，是用户可见、可管理的资产（提供《缓存管理》对话框按连接查看大小与删除）——这是刻意的取向：指向同一物理库的连接重开后应当秒开，所以缓存必须落盘。

### 模块速查

| crate | 一句话 | 内部依赖 |
| --- | --- | --- |
| `app` | App Shell：启动装配、键位、主题、全局库初始化 | 几乎全部 |
| `workbench` | 五段布局、共享状态、命令面板、**所有宿主端口实现** | 多个 feature crate |
| `workbench_shell` | 纯数据 + 尺寸常量 + 产品 token（零反向依赖） | gpui-kit / serde |
| `project` (M1) | 项目生命周期、`.RSmeta`、实例锁、名册 | engine / shared / paths |
| `connection` (M3) | 传输层：协议链（SSH / SSL / 代理）、URL、DuckDB Secret | shared |
| `connection-dialog` | 连接对话框组件与连接服务层（自 `workbench` 下沉：对话框 / 连接 / 驱动 / 数据源服务 / 工作区装载 / 密钥集成） | engine / connection / shared / workbench_shell |
| `database` (M4) | 导航域模型 + `NavigatorService` + `MetadataService` + 缓存 | engine / shared / workbench_shell |
| `property` | 属性面板：对象类型 → 属性页描述模型、数据容器与注册表契约（自 M4 抽取） | serde |
| `engine` (M2) | 双引擎、驱动层、连接管理、多级缓存、迁移、持久化、SQL 服务、日志 | shared / paths |
| `kernel` | Jupyter 内核协议客户端（ZMQ）；分析模式的会话与内核执行属 Phase 1c 搁置项，当前未上线 | jupyter-zmq-client / jupyter-protocol |
| `editor` | 编辑器内核 + 执行编排 + 结果 / 历史；通用 / SQL / 分析三模式共用文本缓冲与渲染管线 | engine / shared |
| `scratchpad` (M5) | 草稿箱：文件语义 + 回收站 + 监控 | shared / gpui-kit / workbench_shell |
| `analytics_resource` (M6) | 资产归档 / 取回 / 版本（sha256 指纹） | engine / shared |
| `tag` | 产品级统一标签能力（M4 导航连接 / M6 分析资源 / M5 草稿箱共用）：统一模型 + 全局 / 项目两域定义表 + CRUD / 软删 / 部分唯一索引 + 跨库按 id 批量解析 + 引用数聚合；三模块关联与管理覆盖层已接线 | shared / engine / rusqlite |
| `mock` (M7) | 元数据驱动造数（只进分析引擎） | engine / shared |
| `insight` (M8) | 列 / 表 / 库画像 + TOML 规则引擎 | engine / shared |
| `plugin` (M9) | WASM / Sidecar 宿主（**未接通**） | engine / shared |
| `settings` | 应用级偏好登记 / 持久化 / 设置页 | gpui-kit / workbench_shell / paths |
| `rds-search` | 内容搜索独立 crate：目录递归扫描 + 内容逐行匹配 + 结果模型 + 后台任务，供命令面板 / 全局搜索复用（不依赖草稿箱视图） | anyhow / regex / tokio |
| `paths` | 运行时路径唯一解析点（最底层） | dirs |
| `shared` | 错误 / 模型 / 加密 / 拖放（**≥2 使用方才可进入**） | paths / gpui-kit |
| `rds-sql` | SQL 工具链独立 crate（engine 三刀拆分之一）：sqlglot 封装（解析 / 格式化 / 转译 / 令牌化） | sqlglot-rust / serde |
| `rds-store` | 持久化 / 迁移 / 日志强耦合簇（engine 三刀拆分之二）：双引擎账本、日志落库 | shared / connection / paths / duckdb / rusqlite |
| `rds-driver` | 驱动层独立 crate（engine 三刀拆分之三）：驱动 trait 与实现、DuckDB 桥 | shared / paths / connection / rds-store / duckdb / arrow |
| `rds-notification` | 通知模型与列表独立 crate（自 workbench 抽离）：记录 / 持久化 / per-App 分发 | gpui-kit / settings / paths |
| `rds-result-panel` | 结果集面板独立 crate：网格 / 导出 / 值查看器（按类型分派） | engine / gpui-kit / workbench_shell / shared |
| `rds-file-meta` | 文件级元信息 sidecar：书签 / 折叠 / 连接元信息快照持久化 | serde / paths |

### 目录结构

```
RdataStation-v2/
├── Cargo.toml               # workspace：35 个 crate + 依赖唯一入口 [workspace.dependencies]
├── .cargo/config.toml       # 命令别名 / RUST_MIN_STACK / DUCKDB_LIB_DIR / RDS_HOME
├── .agents/skills/          # 7 份项目内 Agent 技能：架构 / GPUI-kit / 设计规范 / 布局 / 主题 / UI 规格 / 插件编写
├── assets/
│   ├── themes/              # 主题定义与产品语义 token
│   ├── icons/  public/      # 应用图标与品牌资产
│   └── screenshots/         # 实际运行截图（按版本归档：screenshots/RDS-beta-<版本号>/）
├── crates/                  # 35 个 crate（见上表）
├── docs/
│   ├── architecture/        # 架构说明（模块文档集：入口 / 原型 / 交互稿 / 架构 / 方案 / 手册）
│   ├── migration/           # v1 → v2 迁移映射与命令退役记录
│   └── README.scaffold.md   # v2 初期的脚手架与迁移说明（存档）
├── third_party/duckdb/      # DuckDB 预编译内核（不入库，由脚本获取）
├── tools/                   # 取库 / 体积体检 / 目录生成脚本
└── v1/                      # v1 源码暂存区（Vue3 + Tauri，不参与编译）
```

## 发布与验证进度

> 汇总文档：[`docs/project-progress.md`](docs/project-progress.md)（模块状态 / 发布规则 / 增量计划 / 分支约定）；执行看板：[GitHub Project V2](https://github.com/users/ling-love-xin/projects/5)。

| 里程碑 | 状态 | 说明 |
| --- | --- | --- |
| **beta 0.2.21**（`RDS-beta-0.2.21`） | 🚧 待发布 | 2026-12-20，工作区版本 `0.2.21`，相对 0.2.20 **28 个提交**；**「加源」收敛成「登记表 + 凭据表」两页签**（行内改别名 / 接入类型 / AS 前原文 / AS 后选项 / 归属凭据，挂载卸载停用删除都在行上；6 步向导降为文件源入口）· **凭据统一一张表**（13 类密钥按类型出必填键，口令只有一处密文，云类必填 `SCOPE`；不落 DuckDB 持久 secret，用时 `CREATE OR REPLACE TEMPORARY SECRET`，`allow_persistent_secrets=false` 兜底）· **云凭据不引用计数**（会话内常驻按 `SCOPE` 命中，加一条 S3 凭据文件源即可读 `s3://`）· ATTACH 权重定死（AS 后 > AS 前 > SECRET > 默认，`TYPE`/`SECRET` 不重复存）· 连接信息表加「加速档」标识，内置连接与手工加源同一套规则 · **`analysis_sources` 旧表与 `mount_kind` 物理退役**（052 改名 + 旧密文搬完自删）· 文件源补 `enabled`、云根缺凭据指名协议 · 全量验证：`cargo check --workspace --all-targets` 通过，`rds-store` 247 / `rds-engine` 532 / `rds-workbench --lib` 354 / `rds-app` 111 全绿 |
| **beta 0.2.20**（`RDS-beta-0.2.20`） | ✅ 已发布 | 2026-12-17，工作区版本 `0.2.20`，相对 0.2.19 **141 个提交**；**渲染内核升到 gpui-kit 0.13.0**（vendor 换官方源码 + 27 个私有补丁三方合并后缩到 23 个，`App::open_window` 异步化实测 13 个文件，高亮内核换成上游重写版且 `SyntaxHighlighter` 9 个方法零 breaking；传递升级 gpui-fast 0.1.22 / gpui-pre 0.3.16 / taffy 0.16.1）· **分析引擎以项目为根、全局分析库退役**（根库 `<项目>/.RSmeta/analytics.duckdb` + `ATTACH ':memory:' AS memory`，四条事实钉成探针；全局管理器只剩 SQLite 池，全局写守卫删除）· **表资产改 Parquet + 内容寻址**（`storage` 列区分 `table`/`parquet`，CAS 去重 + mark-sweep 回收，`cas:` 前缀登记）· **扩展体系三层收口**（能力层 / 项目策略层 / 源层；建连加载改真比对指纹，补「界面说拦、代码不拦」的洞；挂源被拦弹「启用并继续」；安装 / 重装入口 + 状态栏 chip）· `.duckdb` 与 SQLite 文件源进联邦并可当主源 · 工具栏「画法」三态 + 含弹层入口的组不许选下拉 · 三处 Sheet 改模态 Dialog · 草稿箱批量替换两阶段 / 跨目录复制保留原名 / 剪贴板 `CF_HDROP` 双向 · 修 Linux CI 长期红灯（6 处跨平台断言）· `cargo clippy --workspace --all-targets -D warnings` **0 error / 0 warning**，全量测试 **324 个 test result 块 / 6532 passed / 0 failed / 44 ignored** |
| **beta 0.2.19**（`RDS-beta-0.2.19`） | ✅ 已发布 | 2026-12-09，工作区版本 `0.2.19`，相对 0.2.18 **136 个提交**；**连接对话框换成「左树 + 就地校验」**（编辑态四页三子节点：网络通道 / 驱动属性 / 会话初始化，保存前直接跳到缺字段那页并在树上标出，编辑态 UNCHANGED 指纹不落盘，保存后询问是否重连，全量 i18n）· **项目目录与元数据收敛到 `ProjectPaths` 单一事实源**（`project.json` schema 2、目录布局 dry-run 自检、目录字面量进 `ui_guard` 守门；旧布局迁移链整体删除，0.2.18 之前的项目目录不兼容）· **执行通道失败路径全部给真因**（联邦挂源两阶段并在源上写明哪些参数没生效、执行期报错点明是哪个源没挂上、写源库被拒翻译成「只读挂载」）· 导航 catalog 映射对齐 DBeaver（一文件一库，ATTACH 库作同级 catalog）+ 连接行右键「SQL 编辑器 ▸」· 工具栏除模式控件外 24 项 / 9 段全部进自定义目录，两处抽屉改浮层 · `cargo clippy --workspace --all-targets -- -D warnings` **12 处清零、0 error / 0 warning**，全量测试 **336 个 test result 块 / 6455 passed / 43 ignored** |
| **beta 0.2.18**（`RDS-beta-0.2.18`） | ✅ 已发布 | 2026-12-04，工作区版本 `0.2.18`，相对 0.2.17 **97 个提交**；**列血缘成画板**（单画布卡片 + 卡片内字段行 + 字段旁拉起悬浮链条树，`WITH` 里的 CTE 画成独立节点并继续穿透到基表；表级实线 / 字段级虚线只在选中字段时出现；作用域可选选区 / 全文 / 单条语句；血缘独立成可拖动窗口）· **书签整套回归**（落盘 + 打开按行锚找回 + 编辑后行号自动校正，gutter 从 8px 小圆点改整行竖条）· 语言档案扩到 **38 档** + 不可见字符逐档开关 · 解释计划面板（逻辑算子缩进树可一键复制 Mermaid）+ 函数手册弹层 · 执行通道四块接线（加速 / 联邦接引擎内核、owner 归文档、可用性快照、失败不回落）· 连接侧 `network_refs` 有序引用链从数据层打通到界面 · `cargo clippy --workspace --all-targets` 存量风格告警 **1366 → 0**（0 error） |
| **beta 0.2.17**（`RDS-beta-0.2.17`） | ✅ 已发布 | 2026-12-03，相对 0.2.16 **221 个提交**；结果集所有权收口成**一份 typed `Rows`**（`CellValue` 页 + `Arc<[Row]>` + 修订号，文本只在边界物化；编辑另起 overlay，`None` = 真 NULL）· 导出与渲染解耦 + 类型保真（五个文本编码器改流式写盘、DuckDB 档走 `COPY` 并按驱动声明加 `CAST`、BLOB 按真二进制写）· **落表模式**（`行数 × 列数 × 32 B` 超 96 MiB 落 `tmp_q_`，Rust 侧只留 500 行窗口，排序 / 筛选 / 去重只回 rowid）· 编辑器补完模式轴与方言轴（模式持久化 `DocMeta.mode`、方言身份 18 项、转译改「先预览再确认」）· 列血缘图走 GPUI `canvas` 原生绘制 · 设置落盘加 fsync + 唯一临时名 + `.bak`；本版 `cargo test --workspace` **291 个 test result 全绿 / 5828 passed / 0 failed** |
| **beta 0.2.16**（`RDS-beta-0.2.16`） | ✅ 已发布 | 2026-12-01，相对 0.2.15 **548 个提交**（本线单版最多）；**编辑器拆成 `editor/{model,services,ui,runtime}` 四个 crate** 并整删旧 `crates/editor`（接缝扩到 11 条方法，「改过就关不掉」的死结解开）· 取数通道做到四驱分页（SQLite 真 push 读到 n+1 行即停 / PG 走 `bind` + `query_portal` / DuckDB 覆写 `execute_paged` / MySQL 逐行停解码并如实报「扫描量未知」），档位统一 500 / 500 · NULL 按真值位图贯穿网格 / 列统计 / 谓词 / DuckDB 桥接 / CSV 导出 · 连接侧补齐 `SessionKey` + `TunnelLease` 隧道池 + 凭据引用制（勾了「校验服务器证书」不再静默降级）· 插件 Host API 每个方法都有归属与配额 · 新增只读「审计」面板 · 四驱动内省按真值补齐，同时修掉 MySQL `DECIMAL` / `UNSIGNED` / `BLOB` 与 PG `timetz` / `money` / `bit` 三类失真 |
| **beta 0.2.15**（`RDS-beta-0.2.15`） | ✅ 已发布 | 2026-11-28，相对 0.2.14 **183 个提交**；分析会话收成「一条源只出一行、一条会话一个 owner」（会话行并入连接行，加速档 owner 收敛到 `accel:{conn_id}`，底座「卸载」从 `DETACH` 改会话视角遮蔽）· catalog 事实面落进 engine（一个别名一条事实，删 `Shared.loaded_files` 与 `use_duckdb_fed`）· SQL 发送前预检（表引用 / 多源候选 / 别名占用；冲突改「拒绝 + 点名占用者」，有人在用的别名拒绝 `DETACH`）· 文件资产 CAS 发布 / 取回 / 归档 + 表资产冻结快照（元数据表 + manifest + 快照索引）· 回收站收成唯一入口 · 网格行高 26→20、表头 28/50，列头排序图标改自绘 SVG · 工具链钉 `1.100.0`（三处对齐）并清掉 14 条 unused dependency 告警 |
| **beta 0.2.14**（`RDS-beta-0.2.14`） | ✅ 已发布 | 2026-11-26，相对 0.2.13 **124 个提交**；**分析引擎升到 DuckDB 2.0.1**（crate `1.10506.1` → `1.20001.0`，`arrow` 60.2.0；2.0 新建库是 `storage version 69`，**1.5 客户端读不了**，产品已拍板不做 1.5 兼容与旧库探测）· 引擎收成「一个分析实例 + 每编辑器一条会话」（原多实例结构退役，`tmp_q_ JOIN 源表` 从能力缺失变成会话边界问题）· 结果集继续收口（列头常显下拉三角、数组列三级展开、复制列名对话框、页签 MRU、查找 250ms 防抖）· 数据对象面板出「底座」行 · 资产库补全局引用（按版本 pin）· 工作台首页拆开（欢迎页 + 统计看板面板） |
| **beta 0.2.13**（`RDS-beta-0.2.13`） | ✅ 已发布 | 2026-11-25，相对 0.2.12 **213 个提交**；**界面能整体切英文**（工作台壳层 / 设置 / 编辑器 / 结果集 / 洞察 / 资源库 / 导航 / 草稿箱 / 项目 / 通知 / Mock 全跟随，词表 1089 → 1661 条）· 数据对象面板重做（源 / 表 / 文件三段，源段改三级树，一页只画 200 张叶子、列举挪到后台线程）· 结果集矩形选区成套（正文拖拽 / 任意格起拖 / 行号槽整行 / 列头整列 / 交角全选）+ `Home` / `End` 挪焦点 · 结果内查找改成覆盖网格的浮层 · 11 处面板工具栏迁进同一容器（主题键 141 → 143）· 项目中心退役并入全局设置「项目」页 · Notebook 能收键盘输入（`input()` 走内核 stdin，`getpass()` 遮挡） |
| **beta 0.2.12**（`RDS-beta-0.2.12`） | ✅ 已发布 | 2026-11-23，相对 0.2.11 **112 个提交**；数据对象面板加「源库表」段（已连接的库不用先挂载，展开即按 catalog → schema → 表 / 视图逐层内省，远端内省只在展开时发生）· 工作集回到多选 · 面板 1 秒内自动重取清单（新建结果集 / 挂载文件 / 连接上下线之后）· 结果集筛选存档落盘 + 右键菜单补三段 + 31 条键位接线 · **底层换代 gpui-kit 0.10.0**（gpui-fast 0.1.17 / gpui-pre 0.3.12）+ SQL 排版引擎换 `lax-sql 0.3.0` + 通知中心重做 |
| **beta 0.2.11**（`RDS-beta-0.2.11`） | ✅ 已发布 | 2026-11-20，相对 0.2.10 **217 个提交**；数据对象面板按口径拆「挂载源 / 持久表 / 文件 / 临时表」四段 · **连接配置中心成型**（左栏三域计数、类型目录置顶、列表 ⇄ 表单两态、密钥来源三档且切档时全量重加密）· 连接级策略能压过环境策略（DML 确认 / 审计 / 超时 / 行数上限可按连接覆盖，PROD 在状态栏挂徽标，schema 白黑名单决定内省范围）· 结果集右栏六页可逐页关闭 · 新增 Mica / Mica Alt 窗口材质与主密码解锁窗 · 设置页补 SQL 格式化开关与实时预览 |
| **beta 0.2.10**（`RDS-beta-0.2.10`） | ✅ 已发布 | 2026-11-17，相对 0.2.9 **209 个提交**；结果集右键「分析此结果集」（先物化 `tmp_q_` 临时表，再可落成 `res_` 项目表，洞察产物也能再分析一次）· **分析内核收成三档**（源库直连 / 本地加速 / 联邦共用一个开会话出口，挂载计划与源翻译各自独立）· 多源取样一次采完（`SampleSet` + 逐源落 `tmp_i_`，取齐再算画像）· 新增右 dock「数据对象」面板 · 来源选择器重写（三分法入口 + 懒加载树 + 跨根搜索，>60 行切虚拟视口）· 资产库补表型资产 · DuckDB 扩展三处收敛成一条通道并登记 `global.sqlite` |
| **beta 0.2.9**（`RDS-beta-0.2.9`） | ✅ 已发布 | 2026-11-14，相对 0.2.8 **129 个提交**；**插件管理页成型**（驱动登记总表 / 批量启停 / 「重试全部出错」/ 操作留痕 / 依赖守卫在入口拦住被依赖的插件）· **Oracle 与 SQL Server 有了原生 Rust 驱动插件** · 内核自带 sqlx 驱动退役，每族只留一条官方驱动 + `sqlx-rust` 双驱动 sidecar · 主题包可换（随包 8 套明暗方案，含青花 / 朱砂 / 墨金三套中国风）· 换驱动包不用重启宿主 |
| **beta 0.2.8**（`RDS-beta-0.2.8`） | ✅ 已发布 | 2026-11-09，相对 0.2.7 **338 个提交**；**渲染内核换代**（升到 gpui-kit 0.9.0 并启用 gpui-fast 渲染路径）· 分析模式能日常用了（Python 单元接上语言服务：补全 / 悬停 / 逐单元诊断，内核改按 Jupyter kernelspec 启动）· 结果集表格对齐（列宽自适应与持久化、列隐藏 / 冻结、多列分组、右栏可拖宽、日期与布尔列就地编辑）· 插件系统闭环补齐（安装 / 卸载 / 重载 / 校验和 / 覆盖安装回滚）· 新增「资产库」面板（归档 / 取回 / 版本历史与对比 / 回收站 / 索引修复 / 标签分组） |
| **beta 0.2.7**（`RDS-beta-0.2.7`） | ✅ 已发布 | 2026-11-02，工作区版本 `0.2.7`（补丁级）；**实际携带 0.2.6 已打标未发出的全部内容**（Mock 造数产品化 / 设置体系 / 编辑器书签 v4 / 结果面板值查看器 / 架构瘦身等 100 提交，见 git 历史 `daaeef91` 登记）+ 0.2.6 之后 **55 个提交**：洞察探查管线（#19–#26）与 K24 评估链加固 · Mock 列编辑弹窗定稿 / 生成器库两栏化 / 状态栏进度条 / 预览空态组件化 · 140 键色板接入全工作区 UI 守门 · rustfmt 全量接入；**修复 0.2.6 Release 构建失败**（见下行）；全仓复跑 **142 目标 / 3687 通过 / 0 失败 / 49 忽略**；`main` 与标签已推送，Windows 包 + sha256 由云端 CI 挂载 |
| **beta 0.2.6**（`RDS-beta-0.2.6`） | ❌ 构建失败（版本号已消耗，随 0.2.7 重发） | 2026-10-30 打标，云端 `cargo build --release --locked` **7 秒即败**：`crates/notification/Cargo.toml` 版本仍钉 `0.2.5`（未随 bump 更新，也未走 workspace 继承），而 Cargo.lock 已写 `0.2.6`——`--locked` 拒绝过期 lock，Release 页未建立。修复：notification 改 `version.workspace = true`（0.2.7 起 bump 只动根 Cargo.toml 一处）；功能内容并入 0.2.7 行 |
| **beta 0.2.5**（`RDS-beta-0.2.5`） | ✅ 已发布 | 2026-10-29，工作区版本 `0.2.5`（补丁级）；新增 `rds-file-meta`（Sidecar 快照式文件元信息）；编辑器折叠增强（VS Code 风格缩进折叠 + 自定义块关键字）与书签（切换 / 跳转 / 编辑校正 + sidecar 持久化）；结果面板（文本视图缓存 / 列序拖拽恢复 / 按钮断链修复 / SQL 预览）；设置面板增强（折叠设置项 + HoverCard + 文本输入）；草稿箱连接元信息迁移 file-meta sidecar；通知列表 per-App 化；编辑器行号 / 左边距对齐；SQL 格式化注释保真；`rds-design` 设计规范 skill 与设计 / 主题 spec 落盘；`main` 与标签 `RDS-beta-0.2.5` 已推送，Windows 包 + sha256 已由云端 CI 挂载 |
| **beta 0.2.4**（`RDS-beta-0.2.4`） | ✅ 已发布 | 2026-10-23，工作区版本 `0.2.4`（补丁级）；全仓第十一次复跑 **108 Running 目标 + 21 Doc-tests 段 / 3162 通过 / 1 失败 / 48 忽略**（唯一失败为现象 1 命令面板鼠标点击暂停用例，0.2.4 不修；项目自身 107 目标 / 3161 项）；功能：SQL 命名参数绑定、洞察内存管理链、资产库全局实例分发、左 dock 面板化装配修复；本轮修复：应用日志两类真 bug（mmap_size PRAGMA 误用 execute、本地文件源错误注册 Secret）、vendor 窗口关闭/失焦时序噪音不再写库、导航探针建连失败级别由 error 降 warn、**编辑器回执按文档隔离排空（成功/失败结果回填修复，双文档结果互不覆盖，真机复测闭环）**、settings/mock 两处并行测试竞态；应用图标换新版母版（任务栏/窗口类 `icon.ico` + macOS `icon.icns` + 标题栏按明暗主题切换）；**已知未闭环**：现象 1 命令面板鼠标点击进右 dock 暂停至下一版本，M9 plugin 整包未接入；`main` 与标签 `RDS-beta-0.2.4` 已推送，Windows 包 + sha256 已由云端 CI 挂载 |
| **beta 0.2.3**（`RDS-beta-0.2.3`） | ✅ 已发布 | 2026-10-20，工作区版本 `0.2.3`（补丁级）；全仓第八次复跑 **107 目标 / 3074 通过 / 0 失败**（plugin 首次纳入全量全绿）；GPUI-kit 0.7.1 → 0.8.0 升级、右 dock 面板化装配修复（`Shared::open_right_panel` dock 同步）与洞察契约登记修复；Windows 包 + sha256 由云端 CI 挂载 |
| **beta 0.2.2**（`RDS-beta-0.2.2`） | 🟡 tag 已打 · Release 待补 | 2026-10-16，工作区版本 `0.2.2`（补丁级）；标签 `01d3df75` 已推到远端，Release 页与云端包未补发（基于 0.7.1） |
| **beta 0.2.0 / 0.2.1**（`RDS-beta-0.2.0` / `RDS-beta-0.2.1`） | 🟡 部分已发布 | 基于 gpui-kit 0.7.1 的版本线；`0.2.0` 有 prerelease Release 页（`52438336`），`0.2.1`（`8e49dde8`）仅标签、无 Release 页 |
| **beta 0.1.0**（`RDS-beta-0.1.0`） | ✅ 已发布 | Windows x86_64 分发包 + sha256 挂载 Release；云端构建流水线已修复（beta 阶段矩阵收敛为 Windows） |
| **gpui-kit 0.7.0 → 0.7.1 升级** | ✅ 已合入 main | 分支 `verify/gpui-kit-0.7` → main（2026-10-01，`RDS-beta-0.2.0` 基于此）；`render_dialog_layer` 手动挂载移除（0.7 由 Root 自动挂载），全仓 0 error / 0 warning；`a11y_roles` 等 4 项集成目标已在 0.7.1 下全过 |
| **连接模块增量**（#A 留痕 / #B 环境策略 / #C 管理窗） | 🟡 原型定稿待评审 | 权威设计见 [`docs/architecture/connection/`](docs/architecture/connection/)；交互原型 v2.3（网络测试 / 认证引用与手动二选一 / 四分类 / chain 拓扑）与增量计划见 `docs/tmp/`，评审表 Y/N/改 待填；**连接对话框本体已收尾**（决策 #104–#109：列表 / 折叠 / 开关全组件化，2026-09-20） |
| **数据源 ID / 认证 / 网络 / 环境 / 标签分组** | 🟡 设计中 | 双轨三态 ID、AES-256-GCM 字段级加密、网络递归加密、环境策略 5+1（脱敏明确不做） |

## 模块与进度

状态口径：**✅ 主线可用** · **🟡 部分可用**（有具名缺口） · **⛔ 未接通**。缺口一列全部取自各模块文档的权威待办清单，不做美化。

| 模块 | 一句话定位 | 状态 | 代表性能力 | 已知缺口 |
| --- | --- | --- | --- | --- |
| **M1 project** | 一实例一项目；名册与本体分离；OS 字节锁 | ✅ | 项目选择器（facet 搜索 / 固定 / 最近）· 未保存拦截与只读逃生口 · 重命名不改磁盘目录名 · 内置示例项目 · **窗口退出草稿兜底**（点 ✕ / `Alt+F4` 时每份打开文档的会话落库）· **无项目时选择器面板化为中央常驻 tab**（右 Dock 各面板不受项目前提影响） | 项目目录移动 · 提升 / 快照 |
| **M2 engine** | 双引擎底座 + 统一数据访问层 | ✅ | 4 条原生驱动（SQLite / DuckDB / PostgreSQL / MySQL）两层 trait + Oracle / SQL Server 走驱动插件 · 双迁移账本 · `sqlglot` 唯一接入点 · 自写语句切分（能吃半截 SQL）· DuckDB 内存上限与用量统计 | 缓存层与持久化层仍有零调用项（清单见接线矩阵 §7）· 增量同步未接 |
| **M3 connection** | 把「一个数据源该怎么连」做完整、做诚实 | ✅ | 五 Tab 对话框 · **测试连接 = 真实连一次** · 协议链与隧道注册表 · DuckDB Secret 加速通道 · 零 UI 造数据 | SSH 主机密钥默认放行 · Secret 无门控不清理 |
| **M4 database** | 把「有哪些数据源、里面有什么」做成一眼可读的树 | ✅ | 归属域 `P/G/GP` 列 · 分组=结构 / 标签=检索 · 连接标签（chip 色点 + 标签编辑器 + 搜索 `tag:` facet + 管理标签覆盖层：批量重命名 / 清理空标签 / 跨库引用数）· 双通道徽标 · 三级缓存 + 索引分页 · 跨连接搜索（名称档 + 内容档 `#`）· **搜索结果「在树中定位」**（含大 schema 跳页）· 预热与邻接预取 | 虚拟列表（规格见导航 dev-plan §2.5）· PG 跨库浏览 · 导航面板内不提供内容档 |
| **M5 scratchpad** | 单个项目私有的临时探索工作区 | ✅ | 导入 vs 引用 · 项目级回收站 + 撤销栏 · 内容搜索与全局替换 · 文件监控 · 冲突条 + 行级 diff（判据是内容不是 mtime）· 项目标签（列表筛选 + 打标弹窗）· 归档时标签跨域携带（同名复用全局定义） | Phase D（归档 / 取回 / 版本）· 系统拖入导入 · 命中跳转到行 |
| **M6 analytics_resource** | 只读、有版本、带来源的正式存档 | ✅ | 指纹决定版本（未变不增版）· 归档凭证三件套 · 三类孤儿索引修复 · 只读三重守卫 · 项目级回收站 · 全局实例归属（项目 / 全局）· 全局实例分发 · 标签体系（列表筛选 · 详情打标 · 批量打标） | Phase 4 分析表档 · Phase 5 引用档 · 内容预览 |
| **M7 mock** | 把表结构变成可用的测试数据 | ✅ | 143 生成器 / 15 分类 · 分布族与时序 · 列级工作日历 · **字段预设（12 项五分组入口，重名去重）** · **自定义生成器（编辑含重命名 + 删除）** · **双视角生成器库** · 6 套场景模板与列依赖 · 落库到项目分析库（内存临时表 ATTACH 直写 · 可追加分析库既有表 · **不回写源业务库**）· 四条出口 · **标题栏 + 新建 Mock 表（草稿 tab）** · **无项目可用（纯生成）** · 面板 UI 统一化（状态图例收进 HoverCard） | 出口不可取消 · 大导出非流式 · 并发生成 |
| **M8 insight** | 把数据变成结论 | ✅ | 六 Tab 面板（摘要 / 列 / 表 / 多列 / 结构 / 历史）· 四维质量分 · 16 条内置规则 + 三层作用域 + 热加载 · 快照版本对比 · 结构洞察走驱动元数据（SQLite 可用）· DuckDB 内存上限可配并持久化 · 全量分析确认弹窗 | 分析表型存档入口 · 解析级策略门 · 表 / 库级快照 |
| **M9 plugin** | WASM / Sidecar 宿主，四类扩展点 | ⛔ | 设计文档与包结构已就绪 | **整包无调用方**；wasmtime 在 Windows + rustc 1.98 下崩溃（编译受限，未纳入 `cargo test-all`）；等 beta3 立项 |
| **editor** | 一个内核、三种文档模式（通用 / SQL / 分析） | 🟡 | **通用**（`.txt` 记事本 + 本地脚本独立链）· **SQL**（`.sql` 脚本 + 连接 + 停靠结果：三条执行通道 · 分段抓取 · 真实事务与中断 · 五种导出 · 格式化 / 十种方言转译 / 执行计划 · 补全与模板 · 会话跨重启 · SQL 命名参数绑定 `:name` · **执行回执按文档隔离排空，双文档结果互不覆盖** · **书签管理器 v4：搜索定位 + 类型筛选 + 三栏列表 + 双击跳转** · **折叠增强：缩进折叠 + 自定义块关键字**）· **分析**（`.rdsnote` 单元序列 + 内联输出骨架） | Phase 1c 分析单元：单元正文复用编辑内核 · 完整会话与 kernel 执行（搁置）· 值预览 / 编辑 · 血缘持久化 · tx/commit/source/export 四通道回执隔离待清偿（见 §6.10 A.3） |
| **federation** | 多源挂进同一条 DuckDB 会话的只读跨源查询 | 🟡 | L1 官方 scanner（MySQL / PostgreSQL / SQLite / DuckDB 文件 / Parquet / CSV / httpfs）+ L2 社区 scanner（Oracle）同池 · ≥2 个已连接且开启本地加速才出联邦档 · 主源语义（未限定名只在主源解析，跨源写 `<别名>.<schema>.<表>`）· 扩展显式管理（关掉自动下载）· 写语句 ATTACH 层拦截 · 凭据会话级 Secret 不落盘、出引擎脱敏 | L3 桥接（无 scanner 源「拉行 → 临时表」）· SQL Server 真机 · 扫描 / 拉取行数可见 · 扩展安装动作与进度呈现 |
| **quick_open** | 元数据搜索与命令面板 | ✅ | 三档（`>` 命令 · `#` 元数据全文 trigram · 无前缀名称档 `metadata_index`）· 内容档 `metadata_fts` trigram（≥3 字）· 十万对象延迟 **158ms → 1.5ms** · **命中行 `⌥↵` 在树中定位** | 源码（视图 / 例程定义）未进 FTS · 最近使用 / 空态建议 |
| **settings** | 偏好登记 + 原子持久化 + 设置页 | ✅ | 三分法作用域（应用 / 项目 / 会话）· 登记表 + 准入五条 · 原子写 · **独立 OS 窗口** · **对齐 / 着色矩阵化** · **类型样式扩展（13 → 23 项，按族背景色 + 字体）** · **分组卡片化 + 页面级说明 + 打开配置文件入口** · **Text 设置控件** | `effect` 字段无人消费 · 无跨进程写锁 |

### 未接通与已知缺口的完整口径

本仓库对自身状态的记录比多数项目更细：`docs/architecture/core-design-current.md` 有一张「设计健康度总表」和一份「文档偏差清单」，逐项说明哪些能力是活的、哪些是零调用、哪些文档已经过期。**改实现前请读它**——它比任何单篇架构文档都新。

### UI 调整进度

> 权威口径：布局 / 主题 / UI 规格见 `docs/architecture/layout/` · `theme/` · `ui/ui-design-spec.md`；各模块实现进度以模块文档 §0 为准。

| 方向 | 状态 | 说明 |
| --- | --- | --- |
| **无障碍 a11y（2026-10-15 / 16）** | 🟢 主界面归零（1 条残留） | 聚焦元素补 `.role(...)`（批次 1/2，12 文件）；workbench 主界面 7 个关键元素接入 kit 观测（`.test_support()`）；新增 `a11y_roles` 集成目标 4 项全过；真机复核 21 条告警 → 仅 `142v1` 残留（已定论不在项目代码可修范围，嫌疑 vendor 组件，保持可升级性不改） |
| **连接对话框组件化（2026-09-20）** | ✅ 完成 | 决策 #104–#109：侧栏两处列表 → `list::List` + 委托、折叠 → `Collapsible` + 语义 `Button`、开关/Tab/分段 → 组件（`TabBar` / `Switch`）；窗口断言从 `debug_selector` 迁到 kit 观测（`find` + `visible()` / a11y 事实） |
| **编辑器 UI 调整（2026-10-11 修订）** | 🟡 原型 UI 侧进行中 | 编辑器 UI 呈现（高亮 / 行号 / 折叠 / 布局）由用户原型 UI 侧调整后落地；状态栏规格定稿（面板专属，VSCode 式点击重设，`Ln/Col/Ch/Row/UTF-8/LF` 微标）；行 / 列编辑切换入状态栏；重设能力（缩进 / 列编辑）内核原生支持已实测 |
| **结果网格表格编辑** | 🟡 设计中 | 结果网格从只读改为共用表格内建编辑（单元格编辑 + 行内写回 + 批量提交），M4 独立模块不再排期 |
| **明暗主题** | ✅ 可用 | RDS Light / Dark 双主题，取色只走主题 token（零裸色值契约测试钉住） |
| **Mock 面板入口修复（2026-10-17）** | ✅ 完成 | 无项目时右 Dock / Mock 面板照常可用（项目选择器面板化为中央常驻 tab，落实 mock 定位「纯生成仍可用」）；Mock 面板标题栏新增 **+** 入口（打开 Mock 草稿 tab，与清单草稿行同一目标、同一去重）；连接探针入口把空字符串 `network_config_id` 规范化为无引用（历史数据 `Some("")` 不再误报「引用的网络配置无法解析」） |
| **GPUI-kit 0.7.1 → 0.8.0 升级（2026-10-20，0.2.3）** | ✅ 完成 | vendor 由本地源码换为 crates.io 发布包，保留 `gpui-base` 5 项 + `gpui-component` 2 项项目 patch；结果集标签条接入 `TabBar` `track_scroll` 与 overflow 菜单（0.8.0 新能力）；升级差异见 `docs/architecture/ui/gpui-kit-0.8.0-upgrade-report.md` |
| **左 Dock 命令面板 / 装配修复（2026-10-22，0.2.4）** | ✅ 完成 | `apply_left_mode` 对称右 Dock 补齐 `active_tab` / `active_id` 句柄；`OpenLeftPanel` 先登记 `left_open_panels`、置活动态再调 `apply_left_mode`，强制宿主这一拍同步（此前左 Dock 命令打开面板不挂载 / 不激活） |

## 与主流工具的对照

> **对照口径（重要）**
> 关于其他产品，本文只陈述其**公开的形态与产品取向**，不推断内部实现——DataGrip 为闭源商业产品，DBeaver 的可引用资料也集中在产品行为层面。本仓对该口径的完整说明见 `docs/architecture/database/metadata-cache-vs-dbeaver-datagrip.md`。
> 关于 RdataStation 的每一格，都有代码与测试为依据（基线日期见 [质量与验证](#质量与验证)）。
> **本节的结论不是「谁更好」，而是「各自的取舍在哪里」。**

| 维度 | DBeaver | DataGrip | Navicat | TablePlus | Beekeeper Studio | **RdataStation v2** |
| --- | --- | --- | --- | --- | --- | --- |
| 形态 · 许可 | 开源社区版 + 商业版 | 闭源商业（IDE） | 闭源商业 | 商业 · 有免费额度 | 开源社区版 + 商业版 | 开源项目 · **MIT** |
| 引擎覆盖 | JDBC 生态，覆盖面广 | 内置多方言 | 多引擎分版本 | 常见主流引擎 | 常见主流引擎 | 4 类引擎 / 6 个驱动 + 联邦挂载 Oracle |
| 元数据缓存 | 会话内内存，重连重拉 | 本地持久模型 + 内省级别 | 持久缓存，成熟 | 轻量，会话为主 | 轻量，会话为主 | 每连接 SQLite + L1 内存 + **用户可管理的资产** |
| 十万表大库 | 懒加载 + 客户端过滤 | 内省级别 + 分库懒加载 | 懒加载 | 懒加载 | 懒加载 | **索引分块分页**（>500 首屏只取一页） |
| 大库元数据搜索 | 基于已加载 / 按需查询 | Search Everywhere（走本地缓存） | 有对象搜索 | 有对象搜索 | 有对象搜索 | 跨连接名称搜索（走 `metadata_index`，索引级） |
| 查询之后 | 导出 / 数据编辑 / 图形化 | 分析图表 + IDE 智能 | 数据迁移 / 同步 / 备份 | 专注查询与编辑 | 专注查询与编辑 | **结果集就地进 DuckDB 二次分析 · 画像 · 归档** |
| 扩展方式 | Java 插件生态，成熟 | IDE 插件生态 | 有限 | 有限 | 有限 | WASM / Sidecar 宿主（**设计中，未接通**） |

### 各有所长

这几款产品把不同的事做到了很高水准，值得单独说清楚：

- **DBeaver** —— 开源社区的一份厚礼。JDBC 生态让它能连的引擎种类最广，「刷新就是刷新」的心智模型最简单；插件生态与数据编辑能力都很成熟。
- **DataGrip** —— SQL 编辑体验的标杆。本地持久化的对象模型让断连也能看结构、能补全、能全库搜索（Search Everywhere），内省级别让大库体验最好——本项目的内省级别与「从缓存搜索」正是向它学习的结果。
- **Navicat** —— 以稳定与易用著称。数据同步 / 传输 / 备份 / 定时任务这类「数据库运维日常」做得最完整，是很多企业用户的默认选择。
- **TablePlus** —— 原生、轻快、克制。启动与交互手感极佳，多引擎支持却不臃肿，适合「随时打开看一眼」的用法。
- **Beekeeper Studio** —— 现代友好的开源选择。界面清爽、上手成本低，社区版对小团队的日常查询足够好用。

### 分场景建议

- 要连的引擎种类多（Oracle / DB2 / Snowflake / 国产库……）→ **DBeaver** 的覆盖面最省心。
- 要 IDE 级的 SQL 智能、重构与团队协作 → **DataGrip**。
- 要商业级的数据同步 / 迁移 / 备份 / 定时任务 → **Navicat**。
- 要即开即用、轻快顺手 → **TablePlus** 或 **Beekeeper Studio**。
- 如果工作常常停在「结果出来了，接下来呢」——那正是 RdataStation 想补的那一段。

### 本项目的自我约束：为什么不照抄

对标产品的同时，本仓给自己立了三条硬约束（详见对比文档 §3），它们解释了为什么有些「更省事」的做法没有被采用：

1. **元数据缓存是资产，不是临时物**——落盘且**永不自动删除**，因此必须能回答「这个文件是谁的、能删吗、删了会怎样」。DBeaver 不落盘，不需要操心这件事。
2. **要服务的不止导航**——Mock 导入列结构、SQL 生成的列模板读的是同一份缓存，所以缓存记录的是**驱动层结构**（`SchemaObject` / `ColumnDetail`），不是「UI 节点」。
3. **单进程 + 项目锁**——同一项目同时只有一个实例，让「每连接一个 SQLite 文件 + WAL」成为安全选择；换成多实例并发写同一缓存文件，就必须像 DataGrip 那样处理跨进程一致性。

也**有意不学**两点：不照搬「会话内不落盘」（本项目需要无活连接时也能出结构），不引入「本地模型 ↔ 库结构」的双真相源（只存「上次从驱动读到的事实」，过期判断只靠 `fresh` 与 TTL）。

## 技术栈

| 领域 | 选型 | 用途 |
| --- | --- | --- |
| 语言 | Rust · edition 2024 | 全栈（前端也是 Rust，无 JS 运行时） |
| UI | **GPUI-kit 0.13.0**（`gpui-fast` 0.1.22 / `gpui-pre` 0.3.16） | 视图层；与 `gpui-base` / `gpui-component` 版本强绑定，整体升降 |
| 分析引擎 | **DuckDB 2.0.1**（动态链接，crate `1.20001.0`） | 二次分析 / 联邦 / 画像 / 造数 / 快照 |
| 元数据库 | **rusqlite 0.40**（bundled） | 事务元数据 + 三层缓存的 L2 |
| 驱动 | `mysql_async` 0.37 · `tokio-postgres` 0.7 · rusqlite · duckdb-rs | 内核 4 条官方驱动；sqlx 版（MySQL / PostgreSQL 的第二实现）已剥离成 sidecar 插件（`tools/plugin-drivers/sqlx-rust`，版本与 lock 由插件自钉） |
| 连接安全 | russh 0.63（ring 后端）· native-tls 0.2 · tokio-socks 0.5 | SSH 隧道 / TLS / SOCKS5 代理（证书校验走 rustls 栈） |
| SQL 工具链 | **sqlglot-rust 0.11.4**（精确锁定，语义解析/转译）· **lax-sql 0.3.0**（lossless 排版） | 解析 / 格式化 / 转译 / 令牌化高亮 / 筛选改写 / DDL 构造 / SQL 语义层（optimizer） |
| 异步 | tokio 1.54 · tokio-util · futures · async-trait | 全域异步；导航侧另有进程级桥接运行时 |
| 加密 | aes-gcm 0.11 · sha2 · hex · base64 | 凭据 AES-256-GCM；资产 sha256 内容指纹 |
| 可观测 | tracing · tracing-subscriber · tracing-appender | 一条事件三出口（stderr / 按天文件 / `app_logs` 表）+ 脱敏 |
| 造数与文件 | fake 5.1 · notify 9 · rfd 0.17 · similar 3.2 · opener | Mock 语料 / 草稿箱监控 / 原生文件对话框 / 行级 diff / 资源管理器定位 |
| 插件宿主 | **extism 1.41**（`wasm` feature，默认关闭）· std 级 JSON-RPC sidecar | WASM 运行时与独立进程 sidecar 通道（**尚未接通**） |

依赖治理：**版本唯一入口**在根 `[workspace.dependencies]`，crate 内一律 `dep.workspace = true`；gpui-kit 家族 / `specta` / `sqlglot-rust` / `arrow`（`60.2.0`，跟随 duckdb）四者精确锁定。详见 `docs/architecture/dependencies/dependency-strategy.md`。

## 快速开始

### 0. 前置：取 DuckDB 预编译内核

DuckDB 内核走**动态链接**（不再开 `bundled`）：编 C++ 内核单次数分钟，且并发链接静态库会耗尽内存。

```bash
# 每台机器 / 每个版本跑一次；Windows 请在 Git-Bash 或 MSYS 中运行
tools/fetch-duckdb.sh

# 取完自检
cargo check -p rds-engine
```

库落在 `third_party/duckdb/2.0.1/`（已 gitignore，`cargo clean` 不会删它）。**crate 版本与库版本必须成对升级**：`1.20001.0` ↔ DuckDB `v2.0.1`（第二段十进制数 `20001` → `2.0.1`）；版本不匹配会在**运行时**表现为缺符号，而不是编译报错。2.0 线另有三条连带约束：`arrow` 必须同批到 `60.2.0`（`duckdb 1.20001.0` 对它是非可选依赖，两端传 `RecordBatch` 必须是同一 arrow）；写出的库默认 storage version 69，**旧版 DuckDB 读不了**（存储格式单向兼容）；本项目**只支持 2.0.1 客户端**，不兼容 1.5、也不做旧库版本探测/只读挂载——旧库要保 1.5 可读请在打开前自行备份；升级/回退口径见 `docs/architecture/dependencies/duckdb-2.0.1-upgrade-report.md`。

### 1. 构建与运行

```bash
cargo check --workspace     # 工作区检查
cargo run -p rds-app        # 启动工作台窗口

cargo check-all             # = check --workspace --all-targets
cargo test-all              # = test --workspace -j 2（必须限制并发）
cargo clippy-all            # = clippy --workspace --all-targets
```

### 2. 发布版（下载即用，本地不打包）

发布包由 **GitHub Actions 在云端**构建并挂到 Release 页（本地不编、不打包、不上传）。**beta 阶段与定版使用两套标签规则**：

| 阶段 | 标签 | 平台 | 说明 |
| --- | --- | --- | --- |
| **beta**（当前） | `RDS-beta-<版本号>`（如 `RDS-beta-0.1.0`） | 仅 Windows x86_64 | 验证期，只出 Windows 包 |
| **定版** | `v<版本号>`（如 `v0.1.0`） | 全平台矩阵 | 验证通过后去 beta，恢复 Linux / macOS |

| 平台 | 资产 | 上手 |
| --- | --- | --- |
| Windows x86_64 | `rds-app-<版本>-windows-x86_64.zip` | 解压后跑 `rds-app.exe`（`duckdb.dll` 就在旁边） |
| Linux x86_64 | `rds-app-<版本>-linux-x86_64.tar.gz` | 解压后 `./rds-app`（动态库靠 RPATH 命中，不必设 `LD_LIBRARY_PATH`） |
| macOS arm64 / x86_64 | `rds-app-<版本>-macos-*.tar.gz` | 解压得到 `RdataStation.app`；**未签名**，首次打开需右键 → 打开（或 `xattr -dr com.apple.quarantine RdataStation.app`） |

**发布动作就是推一个标签**，其余全在云端：

```bash
# beta 阶段（只编 Windows）：
git tag RDS-beta-0.1.0 && git push origin RDS-beta-0.1.0

# 定版（恢复全平台矩阵）：
# 版本号在根 Cargo.toml 的 [workspace.package]（建议与标签对齐）
git tag v0.1.0 && git push origin v0.1.0
```

每个归档另带 `.sha256`。包内结构（可执行文件 + DuckDB 动态库 + `assets/`）、
平台限制与故障排查见 `docs/architecture/release/release-pipeline.md`。

PR 与 `main` 上另有一套轻量编译门禁（Linux + Windows 跑 `clippy-all`，不跑测试），
用来在打标签之前把「某一端编不过」挡下来：见同一文档 §9。

### 需要注意的几件事

| 事项 | 说明 |
| --- | --- |
| **必须 `-j 2`** | 全量编译时多个 rustc 同时链接重型 crate 会耗尽内存 |
| **不要去掉 `RUST_MIN_STACK`** | edition 2024 下视图层深链式 builder 在 codegen 阶段递归更深；缺了它会表现为 `cargo check` 正常但 `cargo build` / `cargo test` 崩溃 |
| 默认构建不含 `plugin` | `default-members = ["crates/app"]`，`plugin` 不在 app 依赖图上，裸 `cargo test` 也不会覆盖它 |
| 开发期数据根是 `.rds/` | `RDS_HOME` 与 `TEMP` 都被钉到仓库内，避免一次 `cargo clean` 清掉 `global.db` 与密钥库；命令行显式 `RDS_HOME=<某处>` 仍可覆盖 |
| **全新检出先 `mkdir -p .rds/tmp`** | `TEMP`/`TMP`/`TMPDIR` 被钉在仓库内 `.rds/tmp`，而新克隆里没这个目录：Windows 上 MSVC 链接器写不了临时文件，构建直接报 `LNK1104`（Linux/macOS 看不出来）。克隆后先建一次；两个 CI 工作流里已自动建 |
| `target/` 会膨胀 | `tools/target-guard.sh` 体检（默认 60 GB 阈值，超出退出码 1），`tools/target-guard.sh --clean` 清理可再生文件 |
| Linux / macOS | 本地开发需 `LD_LIBRARY_PATH` 指向 `third_party/duckdb/2.0.1`（Windows 由 `build.rs` 自动拷贝 dll）；**发布包已把 `$ORIGIN` / `@executable_path` 写进 RPATH，解压即用** |

## 质量与验证

测试分四层：**纯函数单测** → **GPUI headless 窗口测试** → **集成 / 契约测试** → **真机探针**（需真数据库，默认 `#[ignore]`，约定「默认 `cargo test` 不依赖外部服务」）。

> **最新全量基线（2026-12-03，`RDS-beta-0.2.17`）**：
>
> - `cargo test --workspace --no-fail-fast --test-threads=1` = **291 个 test result 块全绿 · 5828 通过 · 0 失败 · 43 忽略**（两个真库探针 `probe_duckdb_extensions` / `probe_and_connect_all_fixtures` 按既有口径排除在外）
> - `cargo check-all --offline -j 2` = **0 error / 0 warning**；`cargo clippy-all` = **0 error**（存量风格 lint 1366 条）
> - `cargo test -p rds-ui-guard` = **5 通过**（零裸尺寸 / 零裸色值 / 面板登记 / 共享字段白名单等契约）
> - CI（`clippy (Linux)` / `clippy (Windows)` / `ui-guard`）在该标签提交上全绿
> - **未作闸门**：`cargo fmt --check` 仍不设门禁（存量文件有 rustfmt 漂移，本仓只格式化本轮 hunk）

> **0.2.18 开发版增补（未打标，口径见 [`docs/release/notes/RDS-beta-0.2.18.md`](docs/release/notes/RDS-beta-0.2.18.md)）**：
> `cargo test --workspace -j 1 --no-fail-fast`（`RUST_TEST_THREADS=1`）= **300 个 test result 块全绿 · 6070 通过 · 0 失败**；
> `cargo clippy --workspace --all-targets -j 2` 存量风格告警由 1366 条**清零**（0 error / 0 warning，设计性 lint 以显式豁免 + 书面理由收口）。

> **历史基线（2026-10-23，0.2.4 阶段第十一次复跑 r9，保留备查；详见 [`docs/architecture/module-status.md`](docs/architecture/module-status.md) §6.10 A.3）**：
>
> - `cargo test --workspace -j 2 --no-fail-fast` = **108 个 Running 目标 + 21 个 Doc-tests 段 · 3162 通过 · 1 失败 · 48 忽略**；唯一失败 `quick_open::tests::clicking_a_row_executes_the_selected_action` 是命令面板鼠标点击进右 dock 的现象 1 用例（任务 #21/#25），**本轮已明确暂停、0.2.4 不修**，非编译错误；48 忽略 = lib 28：engine 真机探针 24 · editor 1 · kernel 3，加 Doc-tests 20：engine 16 · connection / insight / plugin / workbench_shell 各 1
> - 项目自身套件（去掉本机诊断脚本 `zz_fixture_probe`）= **107 个 Running 目标 · 3161 项通过**
> - 编译门禁：`cargo check --workspace --all-targets` 0 error / 3 行既有 warning 头（plugin `supervisor.rs` mut 不必要 ×2 · workbench `history_editor_entry` unused import · kernel `registry.rs` unused var）；`clippy` 0 error（lint 告警为存量风格债，CI 不设硬门禁）；本轮改动未引入新 warning
> - 0.2.4 功能：① SQL 命名参数绑定（`:name` 扫描替换 + 绑定对话框 + 取消中止，含参数绑定纯函数与窗口状态机测试）；② 洞察内存管理链（DuckDB 内存上限可配 + 偏好持久化 + 全量分析确认弹窗）；③ 资产库全局实例归属与分发（`RowScope` / `InstanceFilter` + 分发任务 + 面板夹具适配）；④ 左 dock 命令面板装配修复（`apply_left_mode` 对称补活动 tab 句柄，`OpenLeftPanel` 先登记再同步宿主）。本轮日志与资源修复：⑤ `metadata_cache` 的 `PRAGMA mmap_size` 误用 `execute` 改 `query_row` 容错（498 条历史 WARN 根除）；⑥ 本地文件源错误注册 SQLite/DuckDB Secret 的分支移除（64 条历史 WARN 根除）；⑦ GPUI vendor 窗口关闭/失焦时序噪音（`window not found` / 无效窗口句柄 / 光标位置拒绝访问等）写库前过滤，仅 `target=="log"` 命中、业务消息不吞；⑧ 导航探针建连失败由 `error!` 降 `warn!`（失败结果已回填面板，属环境性状态）；⑨ 应用图标换新版母版，标题栏按明暗主题切换 32px 图标；⑩ **编辑器回执按文档隔离排空**（修复空闲幽灵面板跨文档抢走回执导致成功网格 / 失败错误卡片都不回填；双文档结果互不覆盖，2026-10-23 真机复测闭环：5 条回执全部归属正确、零跨文档误抢）；⑪ settings 字号越界断言、mock 未知列预览两处并行测试竞态修复
> - **本轮已知未闭环（0.2.4 如实标注）**：现象 1 命令面板鼠标点击无法进入洞察 / Mock / 历史（键盘回车可进入，鼠标点击未抵达宿主端口，暂停至下一版本）；`tx_notes` / `commit_notes` / `source_notes` / `export_notes` 四通道仍是全量排空后按文档过滤，存在与现象 2 同类的跨面板丢回执风险，列入下一版本阶段 1；M9 plugin 整包未接入应用

下表为 **2026-09-19 的逐包实测快照**（同一套 `cargo test-all`，逐目标台账见 `module-status.md` §6.5 前的历史段；两期数字口径有差异——10-16 起排除 plugin）：

| 套件 | 实测（2026-09-19 快照） |
| --- | --- |
| **全工作区** | **85 个目标 · 2005 通过 · 51 忽略 · 0 失败**（含 1 项本机诊断脚本，见下） |
| `rds-engine --lib` | **452 通过 / 24 ignored** |
| `rds-editor --lib` | **377** |
| `rds-insight` | lib **227** + 端到端集成 **14** |
| `rds-mock` | lib **190** + 引擎集成 **37** + 持久化往返 **5** + 历史模板 **4** + 清理 **2** |
| `rds-workbench --lib` | **116** |
| `rds-analytics-resource` | lib **125** + 面板窗口 **18** + 对话框窗口 **9** |
| `rds-connection` | lib **48** + `tunnel_roundtrip` **4** |
| `rds-project` | lib **43** + 集成 **5** |
| `rds-database` | lib **59** |
| `rds-scratchpad` | lib **37** |
| `rds-shared` · `rds-settings` · `rds-plugin` · `rds-paths` · `rds-workbench-shell` | **22** · **21** · **11** · **11** · **1** |
| `ui_contract`（界面契约） | **7**（零裸尺寸 / 零裸色值 / 面板登记 / 共享字段白名单） |

> 上表是**同一次 `cargo test-all`** 的实测结果（Windows · stable · `-j 2`，2026-09-19 快照口径）。**逐目标台账与复现命令见 [`docs/architecture/module-status.md`](docs/architecture/module-status.md)**；该轮次编译 0 告警，最新编译告警口径见上方第十一次（r9）基块。
>
> **2026-10-01 增量更新（gpui-kit 0.7.0 迁移）**：`cargo check --workspace` 0 error / 0 warning；受影响 crate（workbench / editor / project / mock / insight / analytics / connection / settings / scratchpad / app / engine 等）实测 **~1328 通过 / 0 失败**；dialog 打开 / 渲染 / 关闭 / 不重复挂载测试全部通过。2 项非回归：`quick_open` 并行负载下 20s 超时（单跑 0.08s 通过，flaky）；`zz_fixture_probe` 依赖内网真机（环境性）。
>
> **口径**：85 个目标里有 1 个是 `rds-workbench --test zz_fixture_probe`——一个**本机专用诊断脚本**（四条真机连接自检），已从版本控制中移除并加入忽略规则（本机文件保留）。去掉它，**项目自身套件 = 84 个目标 / 2004 项通过**。它本轮通过；上一轮曾因目标 DuckDB 文件被别的程序占用而失败（`File is already open in … dbeaver.exe`），**与代码无关**。同一轮里该脚本的 MySQL / PostgreSQL / SQLite 六条链路（测试连接 + 真实连接）**全部通过**。

真机探针（需环境变量，默认不跑）：`duckdb_accel_probe` · `duckdb_export_probe` · `federation_probe` · `federation_credentials_probe` · `oracle_probe` · `sqlglot_capabilities` · `transaction_affinity` · `official_driver_real` · `insight_schema_real` / `insight_source_real`。（旧编辑器执行链的 `editor_exec_real` / `editor_session_real` / `federation_sources` / `oracle_federation` 已于 2026-11-30 随旧 `rds-editor` crate 退役；新栈执行链的真库覆盖待补，见 `docs/architecture/editor/editor-progress.md`。）

### 这个项目如何对待自己的缺陷

值得单独一提：仓库把「文档声称」与「代码实测」分开记录。`core-design-current.md` 每一条都标 **［档］**设计文档如此 / **［验］**代码实测如此 / **［偏］**两者有偏差，并保留一份**已修缺陷清单**（例如：建项目曾产出 SQLite 格式的 `analytics.duckdb`、`delete_schema` 引用不存在的表导致刷新静默失效、L1 缓存恒空只失效不填充、每次缓存访问都重开 SQLite）。v1 → v2 迁移过程中还修掉了一批「看着有、实际是假」的底座（永远为空的评分卡、硬编码 `false` 因而从未显示过的加速按钮、从未编译过的测试文件）。

## 文档地图

想深入哪一块，从这个顺序进去最快：

| 你想了解 | 从这里开始 |
| --- | --- |
| **最快建立全貌** | `docs/architecture/core-design-current.md` —— 现状版核心设计，含健康度总表与文档偏差清单 |
| **模块状态与测试基线** | [`docs/architecture/module-status.md`](docs/architecture/module-status.md) —— 全仓唯一一份「刚跑过」的台账：逐包基线、接通状态、复现命令 |
| 架构总览 | `docs/architecture/overview.md` |
| 各模块（M1–M9） | `docs/architecture/<模块>/README.md` 是入口，每个模块配五类文档：入口 / 原型设计 / 交互稿 / 架构 / 开发方案 / 使用手册 |
| 布局 / 主题 / UI 规格 | `docs/architecture/layout/` · `theme/` · `ui/ui-design-spec.md` |
| 依赖与 DuckDB 链接 | `docs/architecture/dependencies/` |
| **发布与打包（打标签即发版）** | [`docs/architecture/release/release-pipeline.md`](docs/architecture/release/release-pipeline.md) —— 四平台云端构建 → Release Assets；包内结构、平台限制与故障排查 |
| v1 → v2 迁移 | `docs/migration/v1-to-v2-mapping.md` |
| 可交互原型（浏览器直接打开） | [`docs/architecture/`](docs/architecture/) 下各模块的 `*-prototype.html` 与 `*-showcase.html`（自包含、可离线；**是设计原型，不是应用截图**） |

模块文档集自成体系，各有 6 类文档（可贴版宣传页 / 视觉版宣传页 / 原型设计 / 架构与设计理念 / 开发方案 / 使用手册）。想知道「长什么样」看原型，「为什么这样设计」看架构，「做到哪了」看开发方案的 §0 进度记录。

## 路线图与已知边界

本项目**诚实标注自己还没做到的事**，这一节按「离可用有多远」排序：

**近期（有明确触发条件）**

- **编辑器分析单元（Phase 1c，已搁置）**：把分析模式做成 notebook 式单元 + 会话 + 输出。
- **元数据全文搜索**：**已接线**（名称档 `metadata_index` 中缀；内容档 `metadata_fts` trigram，注释 / 数据类型，Quick Open `#` 档 ≥ 3 字）。**仍缺**：视图 / 例程**定义文本**未进 FTS。
- **搜索结果在树中定位**：**两个入口都已接**——导航面板搜索结果行的「定位」、Quick Open 元数据命中行的 `⌥↵`（都展开链路并选中；大 schema 按位次直达那一页）。**状态机已由 3 条窗口级测试钉住**（展开 + 选中 + 渲染窗口 + 失败提示）。**仍缺**：视觉上的「滚到眼前」——导航树是自绘递归（不是 `List`），没有可编程滚动入口。
- **导航树虚拟列表**：当前靠分页限制条数（首屏一页 + 加载更多），十万行同屏尚未验证；**实施规格已就绪**（`docs/architecture/database/database-nav-dev-plan.md` §2.5：扁平静态已存在 + `ListDelegate::scroll_to_item` 能力已核 + 五步 S1–S5）。
- **联邦 L3 桥接**：把无 scanner 的源按「拉行 → 临时表」接进来。

**中期**

- **插件宿主（M9）**：WASM / Sidecar 四类扩展点（驱动 / 面板 / 命令 / 设置）已有设计与包结构，**整包尚未接通**，等 beta3 立项。
- **分析表型存档（M6 Phase 4）**：让 M7 Mock 产物与 M5 编辑器结果能归档为「查询 / 分析」类存档。
- **冻结零调用**：engine 缓存层与持久化层仍有零调用项（含 5 张 v1 遗留表），需要一套机制阻止继续增长；本轮已先清理约 4.3k 行（`dbi` 死层 / 重复的扩展管理 / 持久化 v1），逐项清单见 [`data-layer-wiring-matrix.md`](docs/architecture/data-layer-wiring-matrix.md) §7。

**工程化待补**

- **CI 已建立**（`.github/workflows/`）：`ci.yml` 在 PR 与 `main` 上跑 Linux + Windows 编译门禁（`clippy-all`）；`release.yml` 在推 `RDS-beta-*` / `v*` 标签时云端构建并自动创建 Release + 挂资产（beta 阶段仅 Windows 包）。**仍缺**：工作区整体未过 `cargo fmt`（格式化门禁未接）。
- 各模块测试基线是**不同日期**的快照；现已汇总为一份实测台账 `docs/architecture/module-status.md`，改了实现请顺手更新它。
- **许可证**：**MIT**（见 [`LICENSE`](LICENSE)）。

## 致谢与声明

RdataStation 受许多优秀产品启发，架构中也确实向它们学习过（内省级别对标 DataGrip，属性面板与结果集体验对标 DBeaver，驱动描述模型参考 DBeaver 的驱动定义）。v1 的 README 里写过一段话，这里原样保留：

> DBeaver is a treasure of the open-source community. DataGrip sets the benchmark for SQL editing experience. Navicat is known for its stability and ease of use. We have deep respect for all of them.

RdataStation 不是为了取代它们而存在，而是想回答一个因历史与架构原因它们尚未聚焦的问题：**查询跑完、拿到几十万行之后，你打算做什么？**

### 友情提示

本项目处于 **beta** 阶段（`RDS-beta-*` 标签发布 Windows 包），**主线可用但接通度不平均**：M1 / M3 / M4 / M5 / M6 / M7 / M8 与编辑器执行链是活的，M9 插件整包未接通；验证通过后定版（`v*` 标签）将恢复全平台矩阵。用于生产环境前请自行评估，并注意项目文档中标注的「已知缺口」。

---

<div align="center">

**取数立本，分析明道；数不虚取，析不妄断。**

[⬆ 回到顶部](#目录) · [English README](README.en.md) · [架构现状](docs/architecture/core-design-current.md)

</div>
