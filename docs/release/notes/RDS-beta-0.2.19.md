# RDS beta 0.2.19

> 相对 `RDS-beta-0.2.18` 的 136 个提交（截至 `1f831c98`；35 feat / 29 fix / 29 文档 / 17 refactor / 9 test / 2 merge 及若干主题式提交）。
> 主线三条：**连接对话框从「一页页填」变成「左树 + 就地校验」**（编辑态左树、会话初始化、保存前缺口定位、全量 i18n）；
> **项目目录与元数据收敛到单一事实源**（`ProjectPaths` / `project.json` schema 2 / 目录自检，旧布局迁移链整体删除）；
> **执行通道的失败路径全部说人话**（挂源失败、执行期表不存在、写源库被拒各有明确归因，不再只抛 DuckDB 原文）。

## 连接对话框

- 编辑态外壳换成**左树导航**（四页 + 三个子节点：网络通道 / 驱动属性 / 会话初始化），新建态保持页签——「一屏能看到这条连接的全部设置」。
- 身份字段下沉到页面，Header 退为只读身份条；网络通道与驱动属性降级为「连接设置」下的子节点，左树有缩进与副标题。
- **保存前缺口定位**：单判据判定，直接跳到缺的那一页，并在树上标出来；不再保存成功一次、连的时候才发现缺字段。
- 编辑态 **UNCHANGED**（保存指纹 + 基线）：没有真改动就不落盘，避免「打开即产生修改」。
- 保存后询问「要不要重连」，把「改了配置但会话还是老的」这个坑明确交回用户决定。
- **会话初始化**真正落地：Bootstrap SQL（建连后一次，含忽略错误与白名单）、查询前 SQL、默认 schema、保活、三项禁用说明；新增元数据页；错误和超时页接入**连接级建连超时**覆盖。
- 常规页接入过滤器摘要（四档 + 面板级规则），不再要靠记忆填正则。
- 编辑态左树与七页文案**全量接入 i18n**；占位符模板 `tr_fmt` 补齐并加静态守卫。
- 修掉编辑态 Header 标签 id 重复导致的 debug 构建崩溃（无障碍重复节点）。

## 数据导航

- 双击语义对齐 DBeaver：**连接双击展开**，对象双击按设置偏好落页（新增两个设置项）。
- 恢复单击展开（平台不派客户区双击事件，双击改由自己判）；展开箭头自带热区、行名单击只选中，两个热区分开。
- 连接行右键新增 **「SQL 编辑器 ▸」** 子菜单，含「打开 SQL 控制台」——用完即弃的临时文档，不落盘、不进项目。
- 导航面板加「新建查询」入口。
- catalog 映射对齐 DBeaver：**一文件一库**，ATTACH 进来的库作为同级 catalog 展示，不再把库塞成 schema。
- 缺密码的连接不再拿空密码硬连，而是直接打开「编辑连接…」。
- 打开文档前按需建连，导航入口不再开出「连接未建立」的空壳。
- 未连接的拒绝提示改用**连接名**，不再把连接 id 甩给用户。

## 执行通道与 DuckDB

- **联邦挂源两阶段**：客户端库参数先带着 ATTACH，扫描器不接受就剥参数重挂，并在源上写明「哪些参数没生效、已回退」；两跳都失败报第二跳原文。
- **执行期失败点明是哪个源**：`Catalog "x" does not exist` 后面直接缀上该源的挂载失败原因（缺库名 / 参数被拒 / 连不上），不再只让用户看到「表不存在」。
- **写源库被拒说清是只读**：DuckDB 只回 `statements that do not produce result sets cannot be run`，现翻译成「联邦源以 READ_ONLY 挂载，只能读」，原文保留供排查（可写挂载上同类语句已验证全部成功）。
- **容器内对象的 DDL 不再被误拒**：`CREATE SCHEMA` / `CREATE MACRO` / `CREATE INDEX` / `CREATE SEQUENCE` / `CREATE SECRET` 等在分析引擎里可直接执行；目标段点到 `rds_global` / `rds_archive` 仍拒，`DATABASE` 这类 catalog 级对象仍拒。
- 分析引擎的 Secret 统一落**系统 secret 目录**；用户连接库的凭据与 DuckDB 扩展落**项目目录**（`.RSmeta/duckdb/…`），重连配置补上项目级目录注入——「自己连的 DuckDB」不再把 secret 与扩展丢到 C 盘用户目录。
- 开发构建的 DuckDB 扩展目录钉到**仓库根 `third_party/duckdb`**（发布构建仍走 `<RDS_HOME>/third_party/duckdb`），编译测试阶段不必再依赖 `~/.duckdb`。
- **静默结局一律上屏**：执行链补 info 锚点，命令被拒时把原因交给界面，不再只落 trace。

## 项目与目录

- `ProjectPaths` 成为项目目录的**唯一入口**；`.RSmeta`、`project.db`、项目名等字面量全部收敛到 `paths` 单一来源。
- `project.json` 收敛到 **schema 2**：删掉镜像表与版本概念，显示名 = 名字（去掉第二个写口）。
- 元数据缓存按域落盘，索引与载荷同域；打开项目不再凭空建 `.RSmeta/project_metadata`。
- 新增**目录布局自检**（dry-run，只扫只报）；目录字面量守门进 `ui_guard`；`tmp` 残留按龄判废。
- 新建项目默认父目录改到 `<RDS_HOME>/projects`。
- 示例项目与普通项目**同构**：数据落 `data/`，示例库改成项目连接，落两条来源演示（文件←草稿箱 / 表←分析库）。
- **删除旧布局迁移与兼容分支**：0.2.18 之前的项目目录直接不兼容（有意为之，不做半吊子兼容）。

## 编辑器与结果

- 修掉点状态栏「缩进」卡死：缩进面板改为快照入参。
- 脚本执行超时接设置 `editor.env_timeout_ms`。
- 折叠态落盘与恢复；行号槽开关 `editor.show_line_numbers` 真正生效。
- `edit.format` 接到宿主末环（`Ctrl+Shift+F` 真能排版）；`result.export` 与 `has_result` 接线；`execute-selection` 的 `has_selection` 谓词接上生产者（两条动作不再恒置灰）。
- Python 语言服务据实降为 Off——LSP 开关不再挂空挡。
- 保存 / 另存为的每个放弃点都补回执；导航 `Ctrl+S` 空集提示点明语义。
- 布局锁定真正落到 `DockArea`，不再只改设置与图标。

## 工具栏与面板

- 除模式控件外**全部按钮进自定义目录**（24 项 / 9 段）。
- 通道 / 连接 / schema 三格同形可点；连接格恒在，未绑定写「选择连接」并可点开选执行器（换库 = 整份会话重绑）。
- 两处抽屉改浮层：工具栏自定义从右侧 Sheet 改为贴按钮的 Popover，分析引擎面板从底部满宽 Sheet 改为贴「引擎能力」chip 向上开的浮层。

## 工程与门禁

- CI 新增 `tests` job：非 UI 层 19 个 crate 进门禁（`rds-paths` / `rds-engine` / `rds-store` / `rds-sql` 等）。
- `default-members` 移除，默认成员改为全工作区。
- `ui_guard` 两条守门：常量分叉只比模块级常量与字面量（不再误报 impl 关联常量），目录布局字面量单独一条。
- panic 日志统一进 `logs/panic/`，清掉旧迁移标记。
- 执行通道补三刀**真库覆盖**：适配器入口直连 DuckDB、MySQL / PG 真库执行。

## 本版验证

- `cargo clippy --workspace --all-targets -j 1 -- -D warnings`：在**空 `target`** 上重编复验，`Finished dev profile in 15m 16s`，**0 error / 0 warning**。本版共收掉 12 处 lint（`collapsible_if` 六处改 let-chains、`needless_borrow`、`manual_pattern_char_comparison`、`redundant_closure`、`unused_unit`、`let_underscore_untyped` 等），全部为等价改写。
- 全量测试 `cargo test --workspace -j 1 --no-fail-fast`（`RUST_TEST_THREADS=1`，`RUST_MIN_STACK=1GiB`）：**336 个 test result 块，6455 passed / 43 ignored，1 处失败**。失败项 `rds-workbench --test mock_generator::persist_writes_many_rows_in_one_go` 的 panic 是 DuckDB 打不开临时库（`Cannot open file "…\.rds\tmp\rds_mg_persist_many_27204\analytics.duckdb": 另一个程序正在使用此文件`），属跑全量时并发进程占用 `.rds/tmp` 的环境问题：该 target 串行单独复跑 **12 passed / 0 failed**，用例本身无缺陷。
- 本版修掉五处过期断言与一处产品口径分叉：
  - `editing_saved_connection_backfills_form`：0.2.19 起编辑态左列是导航树（`conn-nav-tree`），`conn-side-panel` 只存在于新建态页签壳，断言锚点随之改。
  - `test_connection_reports_unknown_driver_without_io`：凭据预检排在驱动解析之前，缺口令会先被拦下，用例补口令。
  - `global_service_singleton`：密钥目录另有来源（`get_secrets_dir()`），用例补 `.with_secret_dir(...)`，否则断言读的是私有库。
  - **`navigator_reads_tables_and_columns` 抓到的是真缺陷**：`load_navigator_tree` 把 catalog 写死成 `main`，而驱动谓词是 `COALESCE(NULLIF(?,''), current_database())`、文件库 catalog 名是文件主干（`analytics.duckdb` → `analytics`），表清单恒为空——改传空串后恢复。
  - **`missing_password_hint` 口径分叉**：落库路径会回退取 URL userinfo 里的口令，预检只看 `input.password`，于是「URL 里带口令」的连接能存能连却被判缺密码；预检补同口径回退并加单测。

## 下载与校验

| 平台 | 文件 | 说明 |
| --- | --- | --- |
| Windows x86_64 | `rds-app-0.2.19-windows-x86_64.zip` | 解压即用，含 DuckDB 2.0.1 动态库与 `assets/`（主题与图标） |
| 校验 | `rds-app-0.2.19-windows-x86_64.zip.sha256` | `Get-FileHash -Algorithm SHA256` 或 `sha256sum -c` |

- **未签名**：首次运行会有 SmartScreen 提示，选「更多信息 → 仍要运行」。
- macOS / Linux 包在定版（`v*`）标签里出，beta 只构建 Windows。
- 与 `0.2.18` 库兼容：DuckDB 仍是 2.0.1（storage version 69）。**但项目目录不兼容**：旧布局迁移链已删除，请用 0.2.19 新建项目目录。

## 已知问题

- beta 只出 Windows 包；Linux / macOS 需要等定版标签。
- 未签名、未公证：Windows SmartScreen 会拦一次。
- **项目目录不兼容 0.2.18 及更早**：`.RSmeta` / `project.json` schema 2 是新布局，迁移与兼容分支本版已删（有意为之）。
- 驱动能力靠插件：Oracle / SQL Server 需要装对应驱动插件包。
- 落表档默认阈值 96 MiB 以下的常规结果仍全程在内存。
- 超大文件档（Huge）只有提示文案，没有「重载 / 改用外部工具 / 截取片段」的按键入口。
- 提交成功后不自动重查；DELETE 的删除标记会留着，状态栏计数不清零。
- 语言服务（Python LSP）本版仍不提供，状态栏显示「语言服务：本版未启用」。
- 联邦会话的结果区尚无「挂了哪些源 / 跨源怎么写」的引导小字（源清单在数据面板可见）。
- `cargo fmt --check` 仍不作闸门：存量文件有 rustfmt 漂移，本仓只格式化改动 hunk。

**完整对比**：https://github.com/ling-love-xin/RdataStation-v2/compare/RDS-beta-0.2.18...RDS-beta-0.2.19