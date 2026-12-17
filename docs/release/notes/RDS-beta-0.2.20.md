# RDS beta 0.2.20

> 相对 `RDS-beta-0.2.19` 的 141 个提交（40 feat / 18 fix / 19 refactor / 41 文档 / 17 test / 2 style / 2 chore / 1 perf / 1 merge）。
> 主线三条：**渲染内核升到 gpui-kit 0.13.0**（私有补丁三方合并后 27 → 23，`open_window` 异步化，高亮内核换成上游重写版）；
> **分析引擎以项目为根、全局分析库退役**（根库换成 `<项目>/.RSmeta/analytics.duckdb` + `ATTACH ':memory:' AS memory`，表型资产改 Parquet + 内容寻址）；
> **扩展体系收成三层**（能力层 / 项目策略层 / 源层，界面上「本机有没有」与「本项目允不允许」分开说）。

## 渲染内核：gpui-kit 0.13.0

- `gpui-kit` / `gpui-base` / `gpui-component` 全部 0.12.0 → **0.13.0**；`vendor/` 两个包换成官方源码，27 个私有补丁逐个三方合并，其中 5 个确认是上游等价能力或合并事故残留，删掉或还原，补丁面 **27 → 23**（22 修改 + 1 新增 `table/hit.rs`）。
- 唯一机械 breaking 是 **`App::open_window` 异步化**（返回 `Task<Result<WindowHandle>>`），实测受影响 **13 个文件**；`open_dialog` 返回 `DialogId`、`open_alert_dialog` 改签名，本项目调用处零报错。
- 换来的是一套**真正的高亮内核**（`highlighter.rs` +953/−186）：`SyntaxHighlighter` 的 9 个公开方法 0.12↔0.13 逐一对应、零 breaking，自研 `ts_highlight.rs` 不改签名就能吃上。
- 传递升级：`gpui-fast` 0.1.22（新增 `gpui-fast-d3d11`）、`gpui-pre` 0.3.16（新增 `gpui-pre-d3d11`，移除 `collections` / `ztracing` 三包）、`taffy` 0.16.1、`tree-sitter` 0.27.2；新增 `jiff` 系列。`Cargo.lock` 锁包 1202 → 1206。
- 主题说明、技术栈表、`gpui-kit-dev` skill 与 README 口径同步到 0.13.0；升级报告与「补丁吸收判定」各一份落在 `docs/architecture/dependencies/`。

## 分析引擎以项目为根

- 引擎根从「内存库 + `ATTACH analytics` + `ATTACH rds_global`」换成**项目文件根** `<项目>/.RSmeta/analytics.duckdb`，另 `ATTACH ':memory:' AS memory` 承接临时结果（`memory.rds_tmp` 的引用一处没改，临时结果仍不落盘）。
- 实测钉死四条事实（`crates/engine/tests/engine_project_root_probe.rs`）：文件根 `current_database()` = `analytics`、文件根**不自带** `memory`、`ATTACH ':memory:' AS memory` 后清单变 `["analytics","memory","system","temp"]`、关库再开项目表还在而 `memory` 不持久化。
- **全局分析库整层退役**：全局管理器只剩 SQLite 池（不再持 DuckDB 句柄，全局执行改一次性连接）；「全局分析表」数据源删除；`sql` 的全局写守卫随库移除，写闸门只保留归档判定。
- 引擎 Secret 落**项目目录** `.RSmeta/secrets/engine`；用户连接 Secret 改成**一连接一目录** `secrets/connections/<conn_id>`（多个连接不再共用一个目录）。
- 新增 `DuckDbScope` 统一扩展 policy 的读写与默认值。

## 表资产：Parquet + 内容寻址

- 表快照支持 **Parquet 存储形态**（`storage` 列区分 `table` / `parquet`），全局版本行带上 `storage`，「在线」判定与读取表达式按形态统一；登记列写 `cas:` 前缀。
- 归档写入切 **CAS Parquet**（内容寻址去重 + 类型守卫），新增 **mark-sweep 回收**；fork、回收站、引用全局版本一律按存储形态判存在性。
- Parquet 表资产的列结构改读 blob 元数据，不再解析文件头。
- Mock 落库改走 parquet 桥，读路径复用项目库会话句柄（不再开第二条连接）。
- 项目侧**存量表快照**（`storage='table'`，本体是项目库里的物理表）继续可读；只有全局侧的存量表型快照不可读，见「已知问题」。

## 扩展体系：三层 + 策略门

- **三层模型落地**：能力层（本机有没有）/ 项目策略层（本项目启没启用）/ 源层（项目挂了哪些源）。清单答前者、开关答后者，同一页分开陈述，不许合并成一句「可用 / 不可用」。
- 扩展准入加**项目策略门**：拒绝时把「项目未启用」与「本机没装」分开说，并指出该改哪个 policy 文件；policy 解析失败按拒绝处理。
- 数据对象面板挂源被拦时弹「**启用并继续**」：写 policy 后立刻重走挂载；选「先不启用」则什么都不写。源行同时标出「能力不可用：<引擎原话>」与「项目未启用「X」」两类原因。
- 用户连接侧是**另一份** policy（`connection_extensions.policy`）：逐条允许 / 撤销（名字与指纹一起摘）；开关只改 `auto_load`，白名单与指纹登记原样保留。
- 建连加载扩展改成**真比对指纹**（`plan_connection_extensions`）：未登记 / 文件不在扩展目录 / **指纹与登记不符（文件被换过）**都不加载——补上「界面写着拦、代码照样 `LOAD`」的旧漏洞。
- 引擎扩展与连接扩展都补上「**安装 / 重装**」入口；「白名单点名但文件不在」也占一行，撤销与补齐有落点。
- 状态栏新增「**引擎扩展**」摘要 chip，打开管理面时重取一次；管理面形态两次改判（真窗口 → 右侧 Sheet → 最终贴 chip 的浮层），与分析引擎外壳统一。

## 联邦与文件源

- 项目登记的 **`.duckdb` 文件源进编辑器联邦会话**；`MountSpec` 泛化成带 `db_type` 的 `FileSource`，文件源可带**显式别名**（这才当得了主源）。
- **SQLite 文件源**同样进联邦，并有真机探针钉住「文件源按登记别名挂载 + 能当主源」。
- 挂源取值改**两级事实来源**（项目登记 + 保存记录），冷启动也能挂上。

## 工具栏与弹窗

- 工具栏组新增「**画法**」三态（下拉 / 平铺 / 只显首项），按调用方能力提供——草稿箱不摆。
- **含弹层入口的组不许选下拉**：旧实现靠 `head_is_picker` 特判补的洞，改由布局模型的不变量堵死。
- 段的 `ElementId` 改用组 id，段标题取可见首项。
- 管理分组 / 管理标签 / 打标签三处由右侧 Sheet 改为**模态 Dialog**。
- 修分析引擎浮层「打开即空白」与工具栏面板高度塌陷。

## 导航与草稿箱

- 导航树类别文件夹**一次拉全**，删掉「加载更多」与跳页定位；去掉「最近使用」段，移动分组改弹窗。
- 草稿箱**批量替换改两阶段**（先预览命中再确认执行）；跨目录复制**保留原名**，只有同目录才加 `_copy`；剪贴板**跨应用互通**（`CF_HDROP` 双向）；引用支持**目录级展开**与手动刷新。
- 草稿箱渲染搬进只读边界 `ScratchpadChrome`（render 期改状态直接编不过）；`chrome.rs` → 6 个文件、`actions.rs` → 8 个、`store.rs` → 目录、`tests.rs` → 8 个。

## 结果面板

- 取数按钮改图标；「取全部」确认条可关；新增取数**在途闸门**（不重复发）。
- 大结果落表判据对齐两口径，不再两处各判一次。

## 工程与门禁

- 修掉 Linux CI 的**长期红灯**：6 处跨平台断言（`rds-engine` 4 / `rds-kernel` 1 / `rds-paths` 1）改用平台分隔符与平台可执行名；顺带删掉从未接线的读连接池（`create_read_pool` 与两个 `MIN/MAX_READ_POOL_SIZE` 常量，零调用点）。
- clippy 收掉 4 处新告警（多余解引用 / 悬空文档注释 / `Default` 后逐字段赋值），全为等价改写。

## 本版验证

- `cargo clippy --workspace --all-targets -j 2 -- -D warnings`：`Finished dev profile in 7m 31s`，**0 error / 0 warning**。
- 全量测试 `cargo test --workspace -j 2 --no-fail-fast`（`RUST_TEST_THREADS=1`）：**324 个 test result 块 / 6532 passed / 0 failed / 44 ignored**，54 分钟跑完。
- 发版包在 CI（`release.yml`，Windows）用同一提交构建，`rds-app.exe` 的 `FileVersion` / `ProductVersion` 由 `Cargo.toml` 的 `0.2.20` 注入；下载后已核对版本号与 `sha256`。

## 下载与校验

| 平台 | 文件 | 说明 |
| --- | --- | --- |
| Windows x86_64 | `rds-app-0.2.20-windows-x86_64.zip` | 解压即用，含 DuckDB 2.0.1 动态库与 `assets/`（主题与图标） |
| 校验 | `rds-app-0.2.20-windows-x86_64.zip.sha256` | `Get-FileHash -Algorithm SHA256` 或 `sha256sum -c` |

- **未签名**：首次运行会有 SmartScreen 提示，选「更多信息 → 仍要运行」。
- macOS / Linux 包在定版（`v*`）标签里出，beta 只构建 Windows。

## 已知问题

- beta 只出 Windows 包；Linux / macOS 需要等定版标签。
- 未签名、未公证：Windows SmartScreen 会拦一次。
- **全局存量表型快照不可读**：0.2.19 及更早归档到全局的表资产（`storage='table'`、本体在已退役的 `rds_global` 里）现在一律判「不在本机」，需要重新从项目升级一次；本版不做迁移（没有原始 parquet 字节可搬）。
- **项目目录与 0.2.19 兼容**：`.RSmeta` 布局、`project.json` schema 2、分析库文件名都没变，旧项目可直接打开。
- 驱动能力靠插件：Oracle / SQL Server 需要装对应驱动插件包。
- 落表档默认阈值 96 MiB 以下的常规结果仍全程在内存。
- 超大文件档（Huge）只有提示文案，没有「重载 / 改用外部工具 / 截取片段」的按键入口。
- 提交成功后不自动重查；DELETE 的删除标记会留着，状态栏计数不清零。
- 语言服务（Python LSP）本版仍不提供，状态栏显示「语言服务：本版未启用」。
- `cargo fmt --check` 仍不作闸门：存量文件有 rustfmt 漂移，本仓只格式化改动 hunk。

**完整对比**：https://github.com/ling-love-xin/RdataStation-v2/compare/RDS-beta-0.2.19...RDS-beta-0.2.20
