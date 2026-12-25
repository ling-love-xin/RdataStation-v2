# docs/architecture 导航

> 架构设计决策统一存放于此层（**方案 A**：按主题细分目录），实现说明随代码（注释 + PR + 各文档尾部映射表），crate 目录不承担文档仓库职责。

## 目录

| 文档 | 主题 | 关键内容 |
| --- | --- | --- |
| `overview.md` | 架构总览 | 三层架构 / 双层数据 / 双引擎 / crate 依赖方向 |
| `references/README.md` | **外部参考索引**（同类项目） | 七个参考仓（navop / zqlz / dbflux / fluxDB / dbui / sqlab / Rdata-Sidecar）的位置与**许可红线**（哪些能抄）/ **按模块查**（编辑器内核 · 结果网格 · 执行与取消 · 导航与元数据 · 驱动与插件 · 类型映射 · 分析 · 连接与隧道 · 设置主题 · 打包发布 · CI 测试 · 文档与 agent 工作流）/ 跨项目共同结论 / 五处坑 / **可落地项 R1–R10** |
| `hardening-plan.md` | **健壮性调整单（按模块 · 可直接交给 AI 会话）** | 目标是不崩/不静默/可复现/可回归/可诊断，而非功能对齐 · §1 通用约定与提交规矩 · **H-1 工程基线**（测试进门禁 750 项实测 / fmt 与告警分两步 / cargo-deny / 实机容器化 / 性能基线 / 构建隔离）· H-2 引擎与驱动（类型保真 · 错误映射台账 · 取消矩阵 · 临时表残留 · 声明同步）· H-3 导航与缓存 · H-4 编辑器与结果集 · H-5 插件（能力协商握手化 · 三道闸 · 孤儿进程实测 · 崩溃可见性 · 安装完整性）· **H-6 mock / H-7 洞察 / H-8 分析存档**（三个优势模块的可信化）· H-9 连接与凭据 · H-10 项目与路径 · H-11 UI 与主题 · H-12 发布与更新 · §14 差异点守住什么 · §15 五批顺序 · §16 许可与素材 |
| `core-design-current.md` | 核心设计**现状版** | 与各 `*-architecture.md`（设计意图）并列的「实际如此」版本：crate 图与实测违规 / 落盘真相表（**含 §3.1 对象模型：四族 + `ObjectRef` 引用**）/ **三层缓存（L1·L2·L3 词表澄清）** / 驱动与元数据闸门 / 迁移双账本 / 视图层宿主端口模式 / 逐模块接通状态 / 横切机制 / 健康度总表 / 文档新鲜度偏差清单 |
| `driver-capability-matrix.md` | 驱动能力**横向台账** | **谁连得上、看得见什么**：三条接入路径（原生 / 联邦 scanner / L3 桥接）与判据 / `DriverKind` 8 取值 vs 1 个实现 / 6 个原生驱动的引擎与备注 / **元数据内省覆盖矩阵（catalogs…触发器…例程源码）** / 能力位（事务·流式·Arrow·联邦）/ 补一个驱动要签的 4 个 trait / 联邦三层 scanner 与验收状态 / **空壳与死路（JDBC·WASM·Sidecar 死代码）** / 三步接新驱动 / 已知缺口 6 条 |
| `db-core-design.md` | 数据库核心**设计骨架**（连接·驱动·执行·取数·结果集） | 五段职责与边界 / 十条规定 / 执行三分路由 / 取数三路径与事实三件套 / **与 DBeaver 机制对照（读写·游标·跳行，实读源码）** / 已排除设计 9 条 / **问题台账（已修 5 · 挂账 10，带提交号与 locator）** / 守护测试与复跑命令 |
| `data-layer-wiring-matrix.md` | 数据层**接线台账** | **有什么、谁在用、缺在哪**：判据四级（活 / 半接线 / 零调用 / 有意不做）/ 驱动接口面 / **L1 十三组 key 与 L2 十四张表的消费者逐行状态** / 持久化层方法面规模与纪律推论 / 缓存事实源纪律 / **缓做三项调查结论（稳定 ID 设计已回避 · L2 行类型转换点仍 1 处 · `dbi` 层 2100 行死代码与三套扩展清单）** / 本轮接线清单（含顺带修的两个坏 SQL）/ 已知缺口 6 条 |
| `crate-ownership-proposal.html` | crate 归属 | app / workbench / settings / Feature / shared / 资产 归属示意 |
| `file-meta/README.md` | 文件元信息（`rds-file-meta`）**模块入口** | **先读这个**：一句话定位（每个文件一份快照式 sidecar 元信息）/ 依赖方向（基础元数据 crate，无应用依赖）/ 当前状态（P0 全绿 · 方案 A · 第③步迁移）/ 验证命令 |
| `file-meta/file-meta-design.md` | 文件元信息**设计与实现** | 需求（快照 / `extra` 扩展）/ sidecar 位置策略（默认同目录 + `_at` 自定义目录）/ 数据结构与 API / 消费方（editor 书签 · scratchpad 连接迁移）/ 实现状态 |
| `module-status.md` | 模块状态与测试基线（**实测版**） | **全仓唯一一份「刚跑过」的台账**：工作区 `85 目标 / 2005 通过 / 0 失败 / 51 忽略`（另有「项目自身套件 84 目标 / 2004 项」口径）· 逐包基线（lib + 集成）· 工作台 32 个集成目标明细 · 模块接通状态 · 零调用清单 · **复现命令（含 rustup shim `Permission denied` 的绕行）** · 本轮实测发现（本机诊断脚本入库事件 / 失败目标的环境归因 / **两次复跑的漂移修正表**）· 维护约定 |
| `notification-crate-design.md` | 通知系统 crate 设计 | **把通知系统从 workbench 抽成独立 crate** · 核心类型（NotificationType / NotificationRecord / NotifyConfig）· 通知服务 API（推送 / 合并 / 历史 / 未读计数）· 设置桥接层 · 迁移路径（P0 骨架已完成，待接入）· 未来扩展方向（通知中心 UI / 操作按钮 / 分组 / 持久化 / 勿扰模式） |
| `layout/layout-proposal.html` | 布局示意（v5） | 五段布局最终共识的可视化示意 |
| `layout/layout-design.md` | 布局方案 | 五段结构 / 三模式交互 / Quick Open / 改动清单 / 实施步骤 |
| `quick_open/quick-open-prototype-design.md` | Quick Open（统一检索 / 命令面板）**原型设计** | 定位（**核心 = 元数据搜索**）与三入口分工 / 面板解剖 / 模式与前缀（`>` `#` `@`）/ **元数据两档：名称（`metadata_index`，索引直出）与全文档（`metadata_fts`，trigram）** + 中文分词取舍（已实测定案）/ 行规格（面包屑 · 为什么命中标签 · 片段行）/ 匹配排序与上限（单字符门槛 · 异步不抢选中 · 跨档去重）/ 状态机与异步 / 空态矩阵（含转移入口 · 范围常显）/ 尺寸与主题 / GPUI 落点 / **与现状差异清单 15 条（P0–P2）** / 分期 / 测试点 / crate 归属判定 / 未决项 **Q1–Q11（Q11 已定案）** / **§18 优化建议清单（含已落地项的实测数字）** |
| `quick_open/quick-open-prototype.html` | Quick Open 原型（交互稿） | RDS Light/Dark 双主题；**9 场景可切**（名称 / 全文 / 同名消歧 / 默认混排 / `>` 命令 / 单字符门槛 / 搜索中 / 无匹配 / 未打开项目）；输入框可直接试前缀、↑↓ 选中、↵（含 Ctrl/Shift 三态）执行提示；展示面包屑归属 · 「为什么命中」标签 · 「还有 N 条」· 搜索范围常显 · 无结果转移入口（**示意稿，非权威**） |
| `quick_open/quick-open-dev-plan.md` | Quick Open **开发方案** | 进度记录（**Phase 0 两刀 + Phase 1 四刀已落地**：模块骨架 / `List` 化 / 键盘三态 / 打开即聚焦 / 命中高亮 / 单字符门槛 / **FTS 写侧接线 + `#` 全文档档** / 元数据名称档异步接线 / 截断不静默 / 命令目录外提 / **草稿箱文件源** / **名称档索引直出提速（158 ms → 1.5 ms）**）/ 现状盘点 / 5 条决策 / 任务表 / T1–T9 测试场景 / R1–R5 风险 / 验证命令（含 shim 损坏绕行）/ 实现位置映射 |
| `quick_open/quick-open-showcase.md` | Quick Open **一页看懂（可贴版）** | 15 节：一句话 + 它替你做到的事 / 为什么不是一个「搜索框」/ 三档模式（默认 · `>` · `#`）与 2·3 字门槛 / 三个高光 / 四个剧本 / 一次搜索全流程（ASCII + 落点表）/ 结果区怎么读 / 名称档两段式与索引直出（含 10 万对象实测对照表）/ 全文档 FTS5 trigram（含语料边界与两处**已修**底座缺陷）/ 键盘与选中 / 异步与状态 / 架构（ASCII 分层 + 五条纪律）/ 尺寸与主题 / 质量与证据 / 边界与待办 / 文档地图；适合贴进 PR、wiki 与聊天 |
| `quick_open/quick-open-showcase.html` | Quick Open **一页看懂（视觉版）** | 首屏是标题栏入口 + 浮层线框，**可点着切三档模式**（默认四组 / `>` 命令 / `#` 两行式 snippet）；吸顶导航 + KPI chips + 剧本卡 + ASCII 流程与分层图 + 对照表 + 缺陷卡 + 数字卡；自包含可离线打开、明暗双主题、带打印样式，与编辑器 / 导航 / 洞察宣传页同一套设计语言 |
| `theme/theme-preview.html` | 配色预览 | 明暗色卡对比 |
| `theme/theme-design.md` | 主题方案 | 明暗 token / 产品语义角色 / 落地方式 |
| `theme/ui-constraints.md` | UI 约束规范 | 字体阶梯 / 图标三档 / 间距阶梯 / 控件规格 / 区域固定尺寸 / 按钮与自绘控件 / 交互态 / 检查清单与迁移计划 |
| `settings/settings-prototype-design.md` | 设置页**原型设计** | 形态选型（两栏弹层 vs 单列 / 独立窗口 / 侧栏）/ 页面解剖 / 行规格（四形态 · 生效方式标注）/ 搜索行 / **第一版内容清单（只收有生产者的项）与不设节的理由** / 主题映射 / 5 个新增尺寸常量 / GPUI 落点 / 状态矩阵 / 与 V1 对照 / 落地项 8 条 |
| `settings/settings-architecture.md` | 设置**准入裁决书**（设计理念与架构） | 裁决摘要 D1–D12 / 定位与边界 / **三分法作用域（应用级·项目级·会话态）** / 概念模型（设置项解剖 · 登记≠上页）/ 分层与归属（其他 Feature 不直接依赖 settings）/ 单一权威与读写路径 / 六条数据流 / **设置项登记表（权威）** / **准入五条 + 退役清单（7 项无生产者字段）** / 持久化与迁移 / 降级矩阵 / **插件 beta3 预留** / 测试策略（含登记表一致性契约测试）/ 实现位置映射 / K1–K9 / Q1–Q6 |
| `settings/settings-crate-design.md` | settings crate（**沿革**） | 动机 / 结构 / model / 持久化 / 迁移清单；§2–§3 已由 `settings-architecture.md` 取代 |
| `settings/settings-prototype.html` | 设置页**交互稿** | RDS Light/Dark 双主题；5 场景可切（默认 / 搜索有结果 / 搜索无结果 / 已修改 / 深色）；分段·开关·搜索·恢复默认可交互（**示意稿，非权威**） |
| `settings/settings-dev-plan.md` | 设置**开发方案** | 进度记录（文档 + 代码侧登记表 + 僵尸项裁撤已落地）/ 现状盘点 / P0–P4 任务表 / T1–T12 测试场景 / R1–R6 风险 / 验证命令 / 实现位置映射 / 明确不做 |
| `project/README.md` | 项目管理**模块入口** | **先读这个**：一句话定位 / 文档索引 / 特点速览（一实例一项目 · 名册与元数据分离 · 两道护栏 · 视图归属）/ 代码落点 / 状态与范围外 |
| `project/project-prototype-design.md` | 项目管理原型 | 一实例一项目 / CRUD（增删改查）/ 选择器（最近·全部·已移除）/ 项目菜单 / 新建对话框 / 项目设置 / 未保存拦截与项目锁逃生口 / 固定排序持久化 |
| `project/project-prototype.html` | 项目管理原型（交互稿） | RDS Light/Dark 双主题：选择器、项目菜单、新建/设置/CRUD/拦截与锁弹层（可切换、可切主题） |
| `project/project-dev-plan.md` | 项目管理开发方案 | P0/A/B/C 任务（CRUD 主线 + 名册迁移 019）/ 文件落点 / 测试场景 / 风险 / 映射 |
| `project/project-view-architecture.md` | 项目视图架构（A3） | 宿主桥 `ProjectUiHost` 契约与状态所有权 / 对话框栈语义 / 窗口测试方案（含 `#[test]` 宏遮蔽坑）/ 实现映射 |
| `project/project-user-guide.md` | 项目管理**使用手册** | 入口 / 界面导览（选择器·卡片菜单·设置）/ 典型流程（新建含目录选择·空目录询问·拦截·重定位·删除找回）/ 状态速览 / 快捷键 / 数据与安全 / FAQ / 验收清单 |
| `project/project-showcase.md` | 项目管理**一页看懂（可贴版）** | 14 节：一句话 + 它替你做到的事 / 为什么它不是一个「打开文件夹…」按钮 / 一个项目两处记录（名册与本体分离 + 目录树）/ 三个高光 / 四个剧本 / 一次打开的全流程与三道岔路（mermaid）/ 危险区三道门（mermaid）/ 卡片解剖 / 搜索 facet / 只读两道防线 / 键盘与右键 / 架构（依赖只向下 + 六个注入点）/ 质量与证据 / 边界与待办 / 文档地图；适合贴进 PR、wiki 与聊天 |
| `project/project-showcase.html` | 项目管理**一页看懂（视觉版）** | 首屏工作台线框可切「选择器 / 项目设置 / 逃生口」，并能点着试 Tab 切换 · facet 收窄 · 卡片 `⋯` 菜单 · 只读置灰 · 删除输入项目名；吸顶导航滚动高亮 + KPI / 高光 / 剧本 / 流程 / 三道门 / 分层排版；自包含可离线打开，与编辑器 / 导航 / 洞察宣传页同一套设计语言 |
| `connection/README.md` | 连接模块**入口** | **先读这个**：特点提炼（产品行为 / 数据与安全 / 架构约束 / 工程与文档）/ 边界 / 代码地图 / 改前必守约束 / 测试与验证命令 / 文档地图 / 下一步 |
| `connection/connection-showcase.md` | 连接模块**一页看懂（可贴版）** | 与编辑器宣传页同一体例的 12 节：一句话 + 它替你做到的事 / 为什么不再是一个填 URL 的弹窗（V1 逐条对照）/ 三个高光 / 四个剧本（新建·连续配置·项目快照·连不上定位）/ 一次保存全流程（mermaid 时序 ×2）/ 两层目录 / 五 Tab / 安全与凭据 / 零造数据 / 架构（mermaid 分层）/ 质量与证据 / 边界 / 文档地图 |
| `connection/connection-showcase.html` | 连接模块**一页看懂（视觉版）** | 首屏是**新增数据源连接对话框线框**，可点着切 MySQL / PostgreSQL / SQLite / DuckDB——驱动短名、地址标签、表单与「网络」Tab 显隐、结果行落点全部联动；作用域三态内联可点；吸顶导航滚动高亮 + KPI / 对照表 / 高光 / 剧本 / 流程条 / 分层 / 质量 / 边界，与 md 一一对应，明暗双主题、离线可开 |
| `connection/connection-prototype-design.md` | 连接模块原型 | 新增连接对话框布局（v5 对齐）/ 五 Tab / 交互 / 主题映射 |
| `connection/connection-dialog-prototype.html` | 连接模块原型（交互稿） | RDS Light/Dark 双主题新增连接对话框示意（可交互） |
| `connection/connection-dev-plan.md` | 连接模块开发方案 | Phase A/B/C 任务 / 文件落点 / 测试场景 / 风险 |
| `ui/ui-design-spec.md` | UI 设计规范 | 三层约束（主题 token / 尺寸常量 / 组件规格）、rem 基准常量表 |
| `ui/version-badge.md` | 版本标识与「关于」弹窗 | 真机验证防「验错对象」：标识格式（`0.2.11+932554dc-dirty`）· 8 个 `RDS_BUILD_*` 注入字段 · `version.rs` API · 弹窗结构与状态栏入口 · 刷新时机（只有重编才更新）· 4 条局限 · 三来源核对口径 |
| `connection/connection-dialog-architecture.md` | 连接模块架构与数据流 | 分层与依赖 / 概念模型（数据库类型 vs 驱动实现、作用域、三类引用、Secret、暂存草稿）/ 状态所有权与对话框层挂载 / 五条数据流（打开·保存·暂存状态机·运行时连接）/ 快捷键 / 决策取舍 / 测试策略 / 数据字典与迁移 / 降级矩阵 / 性能·可观测·安全 / 成熟度评估 / **已知问题与后续项（§14，权威待办清单）** / **数据来源审计（§15，零 UI 造数据）** |
| `security/project-scoped-vault.md` | **项目级凭据钥匙（A 方案）** | 项目 DEK 落 `.RSmeta/secrets/project.key` / 项目域 vs 全局域 scope 边界（连接·认证·网络·分析凭据）/ 旧全局钥懒迁移与「从旧数据根导入钥匙」/ 解不开条目的重输态 / 失败进持久通知中心与打开项目预检 / 四刀实施计划；2026-12-26 由 0.2.21 换数据根解密全败事件驱动 |
| `connection/connection-user-guide.md` | 连接模块使用指南 | 入口 / 界面导览 / 典型流程（新建·编辑·连续编辑·标签分组）/ Tab 速览 / 快捷键 / 草稿与安全 / FAQ 排查 / USIT 验收清单 |
| `database/README.md` | 数据源管理 / 数据库导航**模块入口** | **先读这个**：特点提炼（产品行为 / 数据与缓存 / 架构约束 / 工程与文档）/ 边界 / 代码地图 / 改前必守约束 / 测试与验证命令 / 文档地图 / 下一步 |
| `database/database-navigator-architecture.md` | 数据源管理 / 数据库导航**架构与设计理念** | 定位与边界 / **设计理念（心智模型 + 三条边界规则 + 概念定位表 + 视觉通道预算）** / 分层与 render 零 I/O / 概念模型与数据 / 五条数据流 / 决策取舍 / 降级容错 / 性能可观测 / 测试策略 / 实现映射 / **已知问题与后续项** |
| `database/database-navigator-prototype-design.md` | 数据源管理 / 数据库导航原型 | 面板布局与**连接行解剖（v6/v7 降密）** / 双通道徽标 / 归属域列 / **facet 筛选（类型 / 驱动 / 标签）与搜索语法** / 分组头 / 树模型 / 三级元数据管线 / 交互 / 主题映射 / 落点 |
| `database/database-navigator-prototype.html` | 数据源管理 / 数据库导航原型（交互稿） | RDS Light/Dark 双主题面板示意（双通道徽标 / 加载 / 搜索 / **可点「筛选 ▾」弹层** / 右键菜单 / 空态可切；含 **v5 → v7 密度对比**） |
| `database/database-nav-dev-plan.md` | 数据库导航开发方案 | Phase A/B/C + **v6/v7 任务（V1–V10，逐项状态）** / 迁移与表 / 测试场景 / 风险 / 验证 / 映射 |
| `database/database-navigator-user-guide.md` | 数据源管理 / 数据库导航**使用手册** | 入口 / 界面导览（**连接行怎么读 · 状态色 · 类型形状**）/ 典型流程 / 分组与标签分工 / 快捷键 / 显示开关 / FAQ 排查 / 验收清单 |
| `database/database-navigator-showcase.md` | 数据源管理 / 数据库导航**一页看懂（可贴版）** | 15 节：一句话 + 它替你做到的事 / 为什么它不是一个「连接列表」（V1 对照）/ 三条轴各归一地问 / 四个高光（密度 · 事实只读 · 记得住 · 十万表只给一页）/ 四个剧本 / 一次展开全流程（mermaid）/ 连接行解剖 / **三级缓存与取数管线（含 L2 内布局与池化）** / **大库是怎么扛住的（索引分页 · 计数 · 内省级别 · 跨连接搜索 + 仍缺项触发条件）** / 刷新预热预取 / 属性面板 / 键盘右键拖拽 / 架构 / 质量与证据（含测试基线 440+51）/ 边界 / 文档地图；适合贴进 PR、wiki 与聊天 |
| `database/database-navigator-showcase.html` | 数据源管理 / 数据库导航**一页看懂（视觉版）** | 吸顶导航滚动高亮 + 首屏线框（**新增索引搜索结果区示意**，可切归属域 facet、可开关标签 / 归属域列）+ KPI 五枚（三级缓存 · 首屏 200 条 · 一份索引三用 · 每文件一次固定开销 · 测试 491 项）+ 15 节与可贴版一一对应；自包含可离线打开，与项目 / 草稿箱 / 编辑器 / 洞察宣传页同一套设计语言 |
| `database/metadata-cache-vs-dbeaver-datagrip.md` | 元数据缓存**与 DBeaver / DataGrip 深度对比** | 两款产品的缓存取向（会话内内存 vs 持久化+内省级别 vs 本仓的“每连接 SQLite + 可管理”）/ 10 维度对照表 / 本仓三条硬约束（为何不照抄）/ 缓存侧补齐（L1 回填 · 连接池接线 · 表视图分键）/ **导航侧分页消费（§4.5，表/视图各自分块 + 加载更多）** / **搜索两档都已接：名称档 `metadata_index`（2026-09-18）+ 内容档 `metadata_fts` trigram（2026-09-19，§4.6，含两处旧硬伤已修的记录）** / 仍缺项按“对 10 万表体验贡献”排序并附**触发条件** |
| `scratchpad/README.md` | 草稿箱**模块入口** | **先读这个**：一句话定位（项目私有的临时探索工作区）/ 特点提炼（产品行为 · 语义与数据 · 架构约束 · 工程与文档）/ 边界 / 代码地图 / 改前必守 10 条 / 测试与验证命令 / 文档地图 / 下一步 |
| `scratchpad/scratchpad-showcase.md` | 草稿箱**一页看懂（可贴版）** | 11 节：一句话 + 它替你做到的事 / 为什么它不是一个「临时文件夹」（V1 逐条对照）/ 三个高光 / 四个剧本 / 一次「找 + 改」全流程 / 与编辑器联动闭环 / 内容与内部态分离 / 渲染期零 I/O / 架构（依赖只向下 + 端口清单 + 两条纪律）/ 质量与证据 / 边界与待办 / 文档地图；适合贴进 PR、wiki 与聊天 |
| `scratchpad/scratchpad-showcase.html` | 草稿箱**一页看懂（视觉版）** | 吸顶导航滚动高亮 + 首屏关键数字 + 章节与 md 一一对应（KPI / 对照表 / 高光 / 剧本 / 流程图 / 分层 / 端口 / 证据 / 边界）；自包含可离线打开，与编辑器 / 项目 / 洞察 / 资产库 / Mock 宣传页同一套设计语言 |
| `scratchpad/scratchpad-prototype-design.md` | 草稿箱原型 | 根 = 项目目录 / 240px 左 Dock 面板 / 树与交互 / 主题映射 |
| `scratchpad/scratchpad-prototype.html` | 草稿箱原型（交互稿） | RDS Light/Dark 项目工作区示意（可交互） |
| `scratchpad/scratchpad-architecture.md` | 草稿箱**设计理念与架构** | 裁决摘要 9 条 / 定位与三段式（M4 看数据 · M5 干活 · M6 留证据）/ 概念模型与四条不变式 / 存储布局（内容与内部态分离 · 迁移）/ 项目级回收站 / 路径安全与只读 / 十条数据流（列表 · 虚拟化 · 新建落点 · 移动复制 · 删除撤销 · 导入 vs 引用 · 搜索 · 替换 · 缓存刷新 · 键盘）/ 分层与状态所有权 / D1–D13 决策表 / 降级矩阵 / 性能 / 测试策略 / 实现映射 / **§13 已知问题（权威）** |
| `scratchpad/scratchpad-dev-plan.md` | 草稿箱开发方案 | P0 项目会话 + Phase A/B/C/D / 文件落点 / 测试场景 / 风险 / 逐轮进度记录 |
| `scratchpad/scratchpad-user-guide.md` | 草稿箱**使用手册** | 能力与期次标注 / 入口 / 界面导览（**一行怎么读 · 分组分工**）/ 典型流程（新建模板 · 导入 · 引用与重定位 · 移动复制多选 · 删除与撤销 · 搜索 · 替换 · 键盘导航）/ 一次操作落到哪 / 快捷键 / 只读与数据安全 / FAQ 排查 / USIT 验收清单 |
| `sql/sql-language-service-architecture.md` | **SQL 语言服务（唯一接入点）** | 定位（`crates/sql` = 全仓唯一允许接触 SQL 语法的 crate，依赖只向下）· 职责分工（**语义走 `sqlglot-rust`，排版走 `lax-sql`**）· 为什么弃 `generate_pretty`（注释位置实测三条硬伤 + 选区格式化被解析门槛卡死）· 引擎一手核验（`lax-sql 0.3.0` API / `dprint-core` 依赖坑 / 不引 tokio）· 数据流（`plan → format_report → gap 规整 → apply_options`）· **换行符混排的成因与修法** · **11 个设置项 × lax `Configuration` 映射表**（含 `keyword_case` 唯一例外：85 词 vs 200+ 变体）· 排版不按方言 · 三道保真机制（空串防御 / 注释+逗号+行注释逗号签名回退）· **已知差距 6 条（实测）** · 验证命令 · 后续建议 6 条 |
| `editor/README.md` | SQL 编辑器**模块入口** | **先读这个**：一句话定位 / 特点速览（一内核三档能力 · 模式判定与切换代价 · 只读两维度 · 执行入口唯一 · 结果单权威 · 单元与会话）/ 边界 / 代码地图 / 改前必守约束 / 测试命令 / 文档地图 / 待拍板项 |
| `editor/editor-prototype-design.md` | SQL 编辑器原型 | 三模式对照与判定规则 / SQL 模式解剖（工具栏 · 编辑区 · 结果区 · 状态栏）/ 文本模式 / 分析模式（单元解剖 · 输出类型）/ 交互与快捷键 / 状态矩阵 / 主题映射与尺寸常量 / 与 V1 的逐项对照 |
| `editor/editor-prototype.html` | SQL 编辑器原型（交互稿） | RDS Light/Dark 双主题 × 三模式；可执行（含执行中/中断、结果集上限淘汰、快速过滤、分隔条拖拽、单元运行与 stale、单元增删排序） |
| `editor/editor-architecture.md` | SQL 编辑器**设计理念与架构** | 概念模型与不变式 / 分层与 crate 归属 / 状态所有权 / 八条数据流 / D1–D20 决策表 / **§7 现状与四个假底座** / 降级矩阵 / 测试策略 / 实现映射 / **§12 已知问题（权威）** / §13 待确认 |
| `editor/editor-dev-plan.md` | SQL 编辑器开发方案 | Phase 0（地基与技术验证）/ 1a（内核 + 文本/SQL 编辑体验 + 最小执行）/ 1b（执行闭环）/ 1c（分析模式骨架）/ 任务表与验收 / 测试场景 29 条 / 风险 / 验证命令 |
| `editor/editor-user-guide.md` | SQL 编辑器**使用手册** | 能力与期次标注 / 入口 / 界面导览（工具栏三层 · 编辑区 · 结果区 · 状态栏）/ 典型流程 / 一次操作落到哪 / 已注册快捷键 / 只读四道防线 / FAQ 排查 / **USIT 验收清单** |
| `insight/README.md` | 洞察模块（M8）**入口** | **先读这个**：一句话定位（把数据变成结论）/ 特点提炼（一次分析 = 一个目标 + 一份结论 · 规则三层作用域 · 校验失败不连坐 · 采样必须明示 · 视图随 crate（D21 = 方案 A）· **分析中间表一律走 `duckdb::analysis`（D50）** · **规则安全边界：静态门（D52）+ 项目规则信任门（D53）**）/ 边界 / 代码地图 / 改前必守约束 14 条 / 测试命令与 225 项基线 / 文档地图 / 下一步（含**收口清单与扩展记录的指针**） |
| `insight/insight-prototype-design.md` | 洞察模块原型 | 核心语义（一次分析 = 一个目标 + 一份结论）与规则三层作用域 / 280px 右 Dock 面板布局（Tab 宽度核算；现行六 Tab：摘要 / 列 / 表 / 多列 / 结构 / 历史）/ 目标视图分派（列画像 · 表探查 · 多列 · Schema · **快照历史与版本对比（含两批实现期修正）**）/ 状态与空态矩阵 / **规则管理对话框（可禁用内置规则 + 校验错误可见 + 未信任横幅与首次确认框 + 全局层目录首次写入时创建）** / 主题映射与尺寸常量 / GPUI 落点 / **§10 与 V1 的逐项对照（照搬 / 重接 / 重设计 / 不迁）** |
| `insight/prototypes/workspace/workspace.html` | 洞察工作区原型（交互稿） | RDS Light/Dark 双主题工作区示意（顶部 tab 条 / 左栏对象树 / 右栏 EDA·总览·设置 / 多对象并列），由 `insight-workspace-prototype.html` 改名迁入 |
| `insight/insight-showcase.md` | 洞察模块**一页看懂（可贴版）** | 16 节：一句话 + 它替你做到的事 / 为什么不是一个统计面板（V1 逐条对照） / **集合 + 下钻**与一个目标模型 / 三个高光 / 四个剧本 / 五步旅程与分层架构（mermaid） / **下钻四类（表 · 列 · schema · 多列）详解** / 规则 TOML 与两道门 / 入口矩阵 / 质量与证据 / 边界 / 文档地图；适合贴进 PR、wiki 与聊天 |
| `insight/prototypes/overview/overview.html` | 洞察模块**一页看懂（视觉版）** | 首屏工作台线框里的右 Dock 洞察面板按**集合 + 下钻**示意；吸顶导航滚动高亮 + KPI / 高光 / 剧本 / 流程 / 分层排版；自包含可离线打开，与编辑器宣传页同一套设计语言 |
| `insight/prototypes/` | 洞察**交互原型集**（四域，各自带 README） | `eda/`（列卡展开后的 EDA：`eda.html` 122KB + 按类型 `col-*.html`）· `overview/`（表级总览）· `workspace/`（工作区主框架 + 多标签）· `probe-dialog/`（探查配置）· `source-picker/`（加源）；原 `insight-prototype.html` 已删除，`insight-showcase.html` / `insight-eda-prototype.html` / `insight-workspace-prototype.html` 于 `61ccde46` 改名迁入 |
| `insight/insight-architecture.md` | 洞察模块**设计理念与架构** | 定位与边界 / 概念模型与**九条不变式** / 分层与 crate 归属（含四处归属偏差）/ **状态所有权表（单一写入者）** / 六条数据流（装配 · 索引同步 · 列画像 · 快照版本链（含面板侧的保存 / 读取 / 对比 / 清理）· 表级评估 · 目录监听）/ **D1–D61 决策表** / 并发与资源 / 降级矩阵 / 测试策略与三条测试纪律 / 实现位置映射 / **§11 已知问题 K1–K16（K1 规则安全边界 · K14 剪链标注 · K16 临时表回收均已处置）** / §12 待确认 Q1–Q7（**Q1 / Q4 / Q5 / Q6 / Q7 已定案**） |
| `insight/insight-user-guide.md` | 洞察模块**使用手册** | 入口（四个）/ 界面导览与怎么看数字（类型徽标 · 质量色阶 · 采样口径 · 临时表口径）/ 典型流程六条（含**规则管理对话框与它的两处行为**、**多列分析的列序语义**、**快照历史 / 版本对比 / 清理旧快照**）/ **§4 规则编写指南（对外契约）**：三层作用域 · 字段全表 · `applies_to` 与 `value_type` 取值表 · 质量门控判定语义与两个已知坑 · 两份可照抄示例 · 参数替换与**安全边界（静态门 + 项目规则信任门 + 如实说明无沙箱）** · **§4.8 内置规则 16 条一览** / FAQ 排查 / USIT 验收清单 |
| `insight/insight-dev-plan.md` | 洞察模块开发方案 | 已确认决策 9 项 / **§0 进度记录（Phase 0 两批 + Phase 1 六批 + Phase 2 两批 + Phase 3 三批 + Phase 4 一批 + Phase 5 三批 + 规则校验补强 + 死副本与残留规则收口 + 临时表一致化（K16 ①+②）+ 内存闸与可观测（K16 ③④）+ 规则 SQL 静态门（Q1 ①）+ 项目规则信任门（Q1 ③）+ 结果集临时表命名与回收口（K16 收口）+ 快照收尾三件（Q5 双写回滚 / Q4 保留期 / K14 剪链标注）+ 入口统一（D58 源取样通道））** / 现状盘点 / **§2 五项实证缺陷** / **§3 目标 crate 边界（4 类文件归位）** / **§4 规则三层作用域与索引表设计** / Phase 0–5 任务与落点 / 测试场景 T1–T14 / 风险 R1–R7 / 实现位置映射 / 验证命令 / **§10 未接与预留项（收口清单 · 权威）** / **§11 `insight_view.rs` 按 Tab 位移（已完成 2026-09-18）** |
| `insight/insight-extension-notes.md` | 洞察模块**实现手段与第三方扩展的调研**（讨论稿） | DuckDB 扩展评估：现状约束（外部编译库 / 单例 / 已有扩展机制）· 边界（三层实现 · 扩展可换实现不可换语义 · 准入四件套；契约 = 架构 D61）· 候选逐项（`dq` / `stats_duck` / `datasketches` / `stochastic` + 顺带发现）· 可参考的扩展设计（GE / Deequ / dbt / Soda / gatekeeper …）· **§6 可采取之处（不引扩展也能拿的 10 条）** · 探针口径 |
| `analytics_resource/README.md` | 资产库 / 分析存档**模块入口** | **先读这个**：一句话定位（我留下了什么，它当时长什么样）/ 特点提炼（归档凭证三件套 · 复现强度可见 · 只读常态 · 版本只追加 · 异常可处理）/ 边界 / 代码地图 / 改前必守 12 条 / 测试命令与 15 项基线 / 文档地图 / 下一步 |
| `analytics_resource/analytics-resource-architecture.md` | 资产库 / 分析存档**设计理念与架构**（本文是语义裁决书） | 裁决摘要 D1–D12 / 定位与三段式（M4 看数据 · M5 干活 · M6 留证据）/ 三种 kind 与复现强度 / 归档凭证三件套 / 存储布局与真相源规则 / 对 v1 `007` 的处置（增 9 列 + `scope` 派生 + `config` 降级）/ 版本语义（内容指纹 + 历史内容保留）/ 归档取回契约（顺序与回滚）/ 回收站统一与索引修复 / 分层与接线缺口 / 降级矩阵 / 已知问题 19 条 |
| `analytics_resource/analytics-resource-prototype-design.md` | 资产库 / 分析存档原型 | 面板解剖（头 / 工具栏 / **行解剖与字段优先级** / 单层分组 / 状态行）/ 详情属性面板（按 kind 分派）/ 五条核心交互（归档 · 取回 · 版本 · 回收站 · 索引修复）/ 状态与空态矩阵 / 主题映射（视觉通道预算）/ 尺寸常量与对话框宽度 / GPUI 落点 / **§10 与 V1 的逐项对照** |
| `analytics_resource/analytics-resource-prototype.html` | 资产库 / 分析存档原型（交互稿） | RDS Light/Dark 双主题；12 场景可切（默认 · 归档 · 取回 · 版本历史 · 回收站 · 索引修复 · 空库 · 无结果 · 异常态 · 筛选排序 · 右键菜单 · 只读被拒） |
| `analytics_resource/analytics-resource-showcase.md` | 资产库 / 分析存档**一页看懂（可贴版）** | 与编辑器宣传页同一体例的 16 节：一句话与「它替你做到的事」/ v1 对照（六条「看着有、实际是假」的底座）/ 三种存档类型与复现强度（诚实标注只落地文件档）/ 三个高光 / 四个剧本（每步都能照着做）/ 归档全流程与落点（ASCII）/ 版本语义 / 面板与详情骨架（ASCII）/ 组织与检索 / 八个对话框 / 回收站与索引修复 / 只读三重守卫 / 架构分层 + 22 个端口 + 两条纪律 / 质量与证据（套件表 + 两处开发期实证缺陷）/ 边界（不做与还没做）/ 文档地图；适合贴进 PR、wiki 与聊天 |
| `analytics_resource/analytics-resource-showcase.html` | 资产库 / 分析存档**一页看懂（视觉版）** | 同一套 16 节内容的卡片化排版：吸顶导航 + Hero（首屏是面板与详情线框）+ 剧本卡 + ASCII 流程图与骨架 + 守卫/缺陷卡；自包含可离线打开，与原型页同一套设计语言、支持明暗切换与打印 |
| `analytics_resource/analytics-resource-dev-plan.md` | 资产库 / 分析存档开发方案 | 已确认决策 / 现状盘点（store 层 55% 可用 · `recycle.rs` 作废 · 四处占位 · 接线缺口 3 项）/ **Phase 0 地基（含 engine 连接池修复）** / Phase 1–5 任务与落点 / §8 明确不做 / T1–T16 测试场景 / R1–R9 风险 / 验证命令 / 实现位置映射 |
| `analytics_resource/analytics-resource-user-guide.md` | 资产库 / 分析存档**使用手册** | 能力与期次标注 / 入口 / 界面导览（**行怎么读 · 复现强度三档 · 状态行 · 详情面板**）/ 典型流程（归档 · 取回 · **归档→取回→再归档核心循环** · 重命名打标签归组 · 版本 · 回收站 · 索引修复）/ 一次操作落到哪 / 快捷键 / 只读与安全（三重守卫 · 指纹 · 手工改动三态 · 备份）/ FAQ 排查 14 条 / USIT 验收清单 / 相关文档 |
| `mock/README.md` | Mock 数据生成（M7）**入口** | **先读这个**：一句话定位（把**表结构**变成可用的测试数据：命名新表 + 组织列 → 生成到临时表 → 显式出口）/ 特点（元数据驱动 · 只进分析引擎 · 只取结构 · 确定性可复现 · 生成在后台线程 · 场景模板与列依赖 · 视图随 crate · 历史与模板落项目库）/ 代码结构（含自持视图与宿主桥）/ 能力状态（已实现 / 待补逐条：含 143 变体目录 · 分布族与时序 · 列级工作日历）/ 设计与验证（文档地图 + 验证命令与当前基线 + 生成器目录改动流程 + 分布与日历的实现约束） |
| `mock/mock-prototype-design.md` | Mock 数据生成原型 | 落位与尺寸（右 Dock 280px + 中央「Mock 数据」tab）/ **为什么拆两处（方案①）** / 两处解剖图 / 导入结构与列编辑对话框 / 生成器目录（143 变体 · 15 分类 · 分类子菜单）/ 智能映射置信度呈现 / 状态与空态矩阵 / 主题映射与尺寸常量 / GPUI 落点与组件选型 / **§9 与 V1 的逐项对照（已迁 / 重设计 / 待办 / 不迁）** / 待拍板项 |
| `mock/mock-prototype.html` | Mock 数据生成原型（交互稿） | v2 原生（RDS Light/Dark 双主题 · **18 场景可切**：空态 · 导入结构 · 已生成·出口就绪 · 生成中 · 写入/导出中 · 落库反馈 · 生成失败 · 只读 · 生成器分类子菜单 · 生成器搜索 · 列编辑 · 约束类参数 · 场景模板 · 场景工作副本 · 场景生成中 · 加关系 · 编辑表 · 场景结果（多表多 tab））；由 v1 原型（`v1/prototype/mock-data-generator.html`）**参考重画**，非搬运 |
| `mock/mock-architecture.md` | Mock 数据生成**设计理念与架构** | **九条不变式 I1–I9**（含只进分析引擎 · 生成不写库 · 出口不覆盖 · 输出项目级 · 只取结构不取数据）/ 概念模型（配置 · 列 · 临时表 · 出口）/ 分层与 crate 归属（**视图随 crate，宿主经 `MockHost` 注入**）/ 状态所有权与副作用边界 / 数据流（含生成不写库与 cache-aside 取列）/ **D1–D42 决策表**（含生成器自建分布 · 列级工作日历）/ 降级矩阵 / 性能与可观测 / **§9 已知问题（含 v1 迁移实证与锁重入死锁教训）** / 测试策略 / 实现位置映射 |
| `mock/mock-dev-plan.md` | Mock 数据生成开发方案 | 现状盘点（迁移完整度对照）/ **Phase A–G 任务与落点（已标完成态：A1–A17 / B1–B8 / C1–C5 / D1–D6 / E1–E5 / F1–F6 / G1–G6）** / 测试场景 T1–T35 / 风险 R1–R8 / 验证命令 / 进度记录（逐轮） |
| `mock/mock-user-guide.md` | Mock 数据生成**使用手册** | 能力与不该用的场景 / 入口（含导航右键定向导入）/ **两处排版导览**（右 Dock 管理表 · 中央 tab 设计这张表 · 结果表只读 · 六个对话框）/ 典型流程九条（源库导入落库 · 手工建表 · 场景模板 · 自建多表与关系 · 追加 · 导出与草稿箱 · 历史与模板 · **工作日历** · **分布族与时序**）/ 一次操作落到哪 / 快捷键 / 只读与数据安全（三条硬边界 · 生成前护栏 · 取消与并发 · 跨表落地完整性）/ FAQ 排查 17 条 / USIT 验收清单 / 相关文档 |
| `mock/mock-showcase.md` | Mock 数据生成**一页看懂（可贴版）** | 关键数字 / 三个高光（不读数据也能像真的 · 生成≠写入 · 护栏在生成前）/ 四个剧本（联调表 · 压测大表 · 多表关系 · 像真的）/ 六阶段与四条出口（mermaid）/ 目录 143 变体 15 分类 / 两处排版 / 关系与多表 / 工作日历 / 三条硬约束与不做的事 / 架构（mermaid，依赖只向下）/ 质量与证据（190+37+5+4+2 与 workbench 12+11+1）|
| `mock/mock-showcase.html` | Mock 数据生成**一页看懂（视觉版）** | 同一套内容的卡片化排版 + 首屏窗口线框（单表生成 / 多表场景可切）+ 吸顶导航 + 明暗切换；自包含可离线打开，与原型页 / 编辑器宣传页同一套设计语言 |
| `dependencies/dependency-strategy.md` | 依赖治理 | 版本唯一入口 / 升级流程 / 编译时间手段 / 跨大版本待办 |
| `dependencies/core-packages-2026-11-22-upgrade-assessment.md` | 核心包升级评估（**0.10 基线，历史**） | §1 结论摘要 / §2-§6 逐包判断（gpui-kit 0.10.0 · gpui-fast · duckdb 2.0 暂缓 · sqlglot 0.11.2 · rustls-webpki）/ §7 执行顺序 / §9 取证命令 / §10 对结果集面板的影响 / **§11 隔离分支实测（编译阶梯 · 验证矩阵 · `window.refresh()` 帧语义 · 主题键 141→143）§11.3 含 2026-11-25 新增的两键 patch** / §12 合流记录与文档-skill 同步清单 / §13 DuckDB 2.0 切换时间表 |
| `dependencies/gpui-kit-0.13.0-upgrade-report.md` | **gpui-kit 升级报告（当前口径，0.12.0 → 0.13.0）** | §1 结论 / §2 版本与依赖事实 / §3 vendor 替换与三方合并（8 处冲突决策）/ §4 可删补丁处置（27→23）/ §5 breaking 与 13 文件改造（`open_window` 异步化）/ §6 验证记录 / §7 收益排序 / §8 遗留排期 / §9 回滚 |
| `dependencies/gpui-kit-0.13.0-upgrade-verification.md` | 升级前补丁吸收判定（P0–P7 状态表） | 逐补丁符号在 0.13.0 的命中计数 → 哪些可删、哪些必须重打；P2–P7 实施结果回填 |
| `dependencies/gpui-kit-0.12.0-upgrade-report.md` | 上一代升级报告（0.10.0 → 0.12.0） | 补丁迁移、14 节结构与多版本收敛记录（历史，供追溯） |
| `dependencies/duckdb-linking.md` | DuckDB 内核动态链接 | 为什么不再 `bundled`（编译时间 / 内存 / 体积）/ 库的落位（`third_party/duckdb/<版本>`，gitignore）/ 取库脚本 / 运行时 dll 拷贝 / 升级步骤与排错 / **§9 `target/` 体积治理（60 GB 提醒 + `--clean`）** |
| `release/release-pipeline.md` | 发布流水线 | 打 `v*` 标签 → 四平台云端构建 → 打包（exe + DuckDB 动态库 + `assets/`）→ Release Assets：触发与产物矩阵 / 包内结构与「谁会去读它」/ 维护者操作步骤 / 平台限制（未签名、无 AppImage）/ 设计取舍 / 故障排查 / **PR 与 main 的编译门禁（§9）** / 实现位置映射 |
| `federation/README.md` | 联邦查询**模块入口** | **先读这个**：一句话定位（多源挂进同一条 DuckDB 会话的只读跨源查询）/ 特点速览（只读硬边界 · 联邦 = 连接上的挂载状态 · 主源语义 · 三层策略 · 扩展显式管理 · 状态如实）/ 边界（含不做 ODBC / 不做 ADBC 主干）/ 代码地图 / 改前必守 10 条 / 测试命令 / 文档地图 |
| `federation/federation-architecture.md` | 联邦查询**设计理念与架构** | 三层选型的**实测依据**（`duckdb_extensions_probe`：官方与社区 scanner 全部 INSTALL + LOAD 成功）/ 与邻居的关系（accel · extensions · analysis · editor 通道 · 1c 会话）/ **D1–D10 决策表** / 表名解析与写作规范 / 资源与生命周期 / 失败降级矩阵 / **§8 已知问题（权威，10 条）** / 实现位置映射 |
| `federation/federation-prototype-design.md` | 联邦查询原型 | 入口（执行位置第三档）/ **源清单浮层**（失败行带原话原因 · 按源重挂 · 设为主源）/ 主源与同名表报错卡片 / 结果区的代价与一致性标注 / 跨源错误点名源 / 门控与空态矩阵 / 主题映射 |
| `federation/federation-dev-plan.md` | 联邦查询开发方案 | 进度记录 / 现状盘点 / **三期任务表（第一期多源挂载 · 第二期 L3 桥接 · 第三期社区 scanner 待真机）** / 测试场景 11 条 / 风险 R1–R5 / 实现位置映射 |
| `federation/federation-entry-design.md` | 联邦查询**公共入口方案**（数据对象面板归属此文档） | `AnalysisSession` 统一会话模型 / 三分法来源（根 3 · 叶 5）/ 二维表（持久×临时 × 本机×外部）/ **§11 入口口径定稿（14 条）** / **§12 数据对象面板规格**（五容器分组 · 树化 · 加源三去向 · 资产行来源）/ Phase 0–5 开发计划与可证伪验收 |
| `federation/federation-entry-handoff.md` | 联邦查询公共入口**交接活文档** | 已定裁决 12 条（不要再问）/ 已落地逐刀（§8）/ 未完成按优先级 / 关键事实免重查 / 禁令与坑 |
| `federation/prototypes/entry/`（7 张 HTML + 索引 README） | 公共入口**界面原型** | 加源三分法 picker（01）/ 对象树与搜索规范（06）/ 右侧数据对象面板（07）/ 结果集分析对话框（08）/ 编辑器联邦联动（09）/ 三段模型总览（10） |

## 关联目录

- `../migration/`：v1 → v2 迁移记录与命令退役
- `path-migration-map.md`：**源码路径变迁对照**（拆分前旧路径 → 现位置；含机械换算规则、`crates/editor` 二义陷阱、自查命令）
- 各 crate 内 `README.md`：该模块的入口与**特点提炼**（不复述设计），如 `../crates/project/README.md`、`../crates/scratchpad/README.md`
- `../architecture/` 之外：各 crate 内仅保留 README 级入口指针，不复制设计

## 阅读顺序建议

1. `overview.md` → 2. `crate-ownership-proposal.html` → 3. 按需进入 `layout/` / `quick_open/` / `theme/` / `settings/` / `connection/` / `database/` / `project/` / `scratchpad/` / `editor/` / `file-meta/` / `insight/` / `analytics_resource/` / `mock/` / `federation/` / `release/`

## 模块文档集约定（每模块应具备的类型）

| 类型 | 作用 | 命名示例 |
| --- | --- | --- |
| 模块入口 | **从哪开始读**：特点提炼 / 边界 / 代码地图 / 硬约束 / 测试命令 / 文档地图 | `README.md` |
| 原型设计 | **长什么样**（视觉 / 布局 / 交互规格） | `*-prototype-design.md` |
| 可交互原型 | 可切换的视觉稿 | `*-prototype.html` |
| 架构与设计理念 | **为什么这样设计 / 怎么运转**（概念模型 / 数据流 / 决策 / 测试策略 / 实现映射） | `*-architecture.md` |
| 开发方案 | **做什么、做到哪**（阶段任务 / 逐轮记录 / 风险） | `*-dev-plan.md` |
| 使用手册 | **怎么用**（入口 / 导览 / 典型流程 / FAQ / 验收清单） | `*-user-guide.md` |

### 各模块文档类型缺口（功能模块）

| 模块 | 原型设计 | 交互稿 | 架构 / 设计理念 | 开发方案 | 使用手册 |
| --- | --- | --- | --- | --- | --- |
| `connection/` | ✅ | ✅ | ✅ `connection-dialog-architecture.md` | ✅ | ✅ |
| `database/` | ✅ | ✅ | ✅ `database-navigator-architecture.md`（本轮新增） | ✅ | ✅ `database-navigator-user-guide.md`（本轮新增） |
| `project/` | ✅ | ✅ | ✅ `project-view-architecture.md` | ✅ | ✅ `project-user-guide.md`（本轮新增） |
| `scratchpad/` | ✅ | ✅ | ✅ `scratchpad-architecture.md`（本轮新增） | ✅ | ✅ `scratchpad-user-guide.md`（本轮新增） |
| `editor/` | ✅ | ✅ | ✅ `editor-architecture.md` | ✅（方案待确认） | ⬜ 缺使用手册（实现后补） |
| `insight/` | ✅ | ✅ | ✅ `insight-architecture.md` | ✅ | ✅ `insight-user-guide.md`（规则格式属对外契约，已补） |
| `analytics_resource/` | ✅ | ✅ | ✅ `analytics-resource-architecture.md`（本轮新增，兼语义裁决书） | ✅ | ✅ `analytics-resource-user-guide.md`（本轮新增） |
| `mock/` | ✅（本轮新增） | ✅（自 v1 迁入） | ✅ `mock-architecture.md`（本轮新增） | ✅ `mock-dev-plan.md`（本轮新增） | ✅ `mock-user-guide.md` |
| `federation/` | ✅（本轮新增） | ✅ `prototypes/entry/`（7 张公共入口原型 + 索引；另 `federation-prototype-design.md` 覆盖源清单浮层） | ✅ `federation-architecture.md`（本轮新增）+ `federation-entry-design.md`（公共入口） | ✅ `federation-dev-plan.md`（第一期与 T3.2 已完成 2026-09-18） | ⬜ 缺使用手册（实现后补） |
| `file-meta/`（基础元数据 crate，无 UI） | ⬜ 无 UI | ⬜ 无 UI | ✅ `file-meta-design.md`（本轮新增） | ✅ 实现随设计（`file-meta-design.md` §8 实现状态） | ⬜ 无 UI |

> `layout/` / `theme/` / `ui/` / `dependencies/` 属**规格类**（单文档即可，不强制五件套）。
> `file-meta/` 属**基础元数据 crate**（无 UI，`README.md` + `file-meta-design.md` 即可，原型 / 交互稿 / 使用手册不适用）。

### `settings/` 的定位（跨行）

设置同时有**规格性**（尺寸与组件约束已归 `ui/`、配色已归 `theme/`）与**页面性**（有入口、有交互、有内容清单），因此按“页面”补文档：

| 文档 | 状态 |
| --- | --- |
| `settings-prototype-design.md`（原型设计） | ✅ 首版（待迭代） |
| `settings-architecture.md`（架构 / 准入裁决） | ✅ 首版（待迭代） |
| `settings-dev-plan.md`（开发方案） | ✅ 首版（P0 + P1a 已落地，见其 §0） |
| `settings-user-guide.md`（使用手册） | ⬜ 实现后补（与 `editor/` 同例） |
| `settings-prototype.html`（可交互原型） | ✅ 首版（示意稿，非权威；规格仍以 `ui/` + 原型设计文档为准） |

> 插件（M9）**已建五件 + 五张可交互原型**（2026-09-20 补齐）：
> `plugin/README.md`（模块入口：一句话形态 / 文档地图 / 已定未定 / 代码地图 / 硬约束 / 命令）+
> `plugin/plugin-architecture.md`（设计意图）+ `plugin/plugin-dev-plan.md`（开发方案：现状/决策/对照/阶段/验收）+
> `plugin/plugin-prototype-design.md`（原型设计：VS Code 模式的进程边界 / 清单 / `rds` API 面 / 激活时机 / 贡献点映射 / Q7–Q10 定案依据）+
> `plugin/plugin-user-guide.md`（使用手册：使用者入口与排障 + 插件作者从零写一个插件）。
>
> 可交互原型 5 张（`plugin/prototype/`）：插件入口 / 宿主渲染的面板 / webview 全屏面板（档①）/ webview 独立窗口（档②）/ 驱动 sidecar；
> 索引与自查见 `plugin/prototype/README.md`。原型自带 `node check-prototypes.mjs`（语法 + 加载 + 交互探针），当前 5/5 通过。
