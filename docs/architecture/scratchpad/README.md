# 草稿箱模块（M5）· 模块入口

> **一句话**：草稿箱是**单个项目私有的临时探索工作区**——面板根 = 项目下的可见目录 `{项目}/scratchpad/`，随项目迁移、不进任何数据库、不跨项目共享。它回答的是「**我正在做什么**」（M4 是"我能看到什么数据"，M6 是"我留下了什么"）。
>
> **宣传页（一页看懂）**：[`scratchpad-showcase.html`](scratchpad-showcase.html)（视觉版，明暗双主题、离线可开、吸顶导航）· [`scratchpad-showcase.md`](scratchpad-showcase.md)（可贴版，适合贴进 PR / wiki）
>
> 本文只提炼**特点 / 边界 / 代码地图 / 硬约束**；细节指向本目录内文档，**不复制设计**。
> 状态：**面板与存储闭环已落地**（2026-09-15）——Phase A/B 全部完成；**Phase C（编辑器联动）已接**（打开 / 连接预选与执行回写 / 脏点 / 冲突 Diff / 拖入编辑器插入，2026-09-16 ~ 09-17；**系统文件拖入树导入 · 命中跳行，2026-10-09**）；**Phase D（归档/取回/版本）已通**——本体在 `analytics_resource` 侧建成（**copy 语义**，2026-10-13 裁决），草稿箱侧右键「归档为存档…」入口 2026-11-06 接入；文件元数据已迁 per-file sidecar（2026-10-29）；2026-11-24 目视四项修复（工具栏 Toolbar 布局 / 搜索行底色 / 分组头底色 / 属性面板接 sidecar）；**2026-12-10 收口**：批量替换改「预览 → 确认」（刀45）、跨目录复制保留原名（刀46）、文档与测试基线对账（刀47）、用例补齐（刀48–50）、系统文件剪贴板互通（刀51）、巨型文件拆分（刀52–55：`chrome.rs` / `store.rs` / `actions.rs` / `tests.rs`，`src` 已无 1000 行以上文件）、**渲染与状态类型化分家**（刀56 弹窗收 `&self` + 刀57 `ScratchpadChrome` 只读边界）。

## 1. 模块特点

### 产品行为

| 特点 | 含义 | 出处 |
| --- | --- | --- |
| **根 = 可见模块目录** | 草稿箱根是 `{项目}/scratchpad/`，用户可直接用系统文件管理器取走；「草稿」因此是**目录语义**而非视图过滤，不需要忽略规则、不扫描整个项目 | 架构 §0 决策 D1、§3.1 |
| **导入 ≠ 引用** | 导入 = **复制**进 `scratchpad/`（计体积、随项目迁移）；引用 = 只记路径 + 别名（不计体积、可能失效） | 架构 §6.6、原型 §2.2 |
| **失效必须可处理** | 引用目标被移走 → 置灰 + 「（丢失）」+ `⟲` 重新引用（只改路径，别名不动） | 架构 §6.6、§9 |
| **新建落点跟随选中** | 选中文件夹 → 内联行插在该文件夹首行（并自动展开）；未选中 → 模块根。粘贴同规则 | 架构 §6.3 |
| **删除先进回收站** | 删除 = 移入**项目级**回收站，底部撤销栏 5 s 自动消失；回收站可逐条还原、可清空 | 架构 §4.2、原型 §4.4 |
| **重结果落中央编辑区** | 内容搜索的命中列表与替换栏由**中央编辑区**渲染，侧栏只承载输入与开关（侧栏 240 px 装不下结果） | 架构 §0 决策 D7、§6.7–6.8 |
| **模板起步** | 新建文件可选 空白/SQL/Python/Markdown/JSON，自动补后缀 + 填充占位内容 | 架构 §6.3、原型 §4.1 |

### 语义与数据

| 特点 | 含义 | 出处 |
| --- | --- | --- |
| **内容与内部态分离** | 内容在可见目录 `scratchpad/`；内部态在 `.RSmeta/scratchpad/`——外部引用在 `config.json`，**文件元数据走 per-file sidecar**（`meta/<相对路径>.json`，与 `rds-file-meta::FileMeta` 共住；2026-10-29 迁出），面板永不需要过滤 | 架构 §3 |
| **回收站为项目级** | `.RSmeta/trash/<id>/{payload, manifest.json}`，条目自带 `origin` + `original_rel_path`，草稿与将来的资源删除共用；草稿箱只还原 `origin = "scratchpad"` 的条目 | 架构 §4 |
| **元数据只存 ID / 路径** | sidecar `file_meta` 记 `last_connection_id` / `last_executed_at` / `bound_connections`（**均为连接 ID**），凭据始终在 `auth_store`；快照语义：文件离开草稿箱即清理 sidecar | 架构 §3.2 |
| **路径防护** | `resolve_path` 拒绝 `..` 穿越与点前缀（`.RSmeta` 等）路径；列表跳过点前缀条目 | 架构 §5 |
| **旧布局已无迁移负担** | 旧 `{项目}/.scratchpad/` 的一次性迁移已整段删除（`f742418a`，2026-11-24）；路径布局只在 `paths::ProjectPaths` 定义，草稿箱、归档、编辑器共用同一来源 | 架构 §3 |
| **惰性加载 + 虚拟化** | 树只取模块根，展开时按目录拉取；渲染走 `v_virtual_list`（只画可视区行）；递归深度已释放（`UNBOUNDED_DEPTH`，2026-11-24 起不再有 `MAX_DEPTH=4`） | 架构 §6.2 |

### 架构与约束

| 特点 | 含义 | 出处 |
| --- | --- | --- |
| **依赖只向下** | `scratchpad → workbench_shell / gpui-kit / shared`，**不依赖 `workbench`**；宿主能力经本 crate 定义的 `ScratchpadHost` 端口注入（实现在 `workbench/src/components/scratchpad_host.rs`） | 架构 §7.1 |
| **render 是纯读路径** | 渲染期不做 I/O：加载与重操作（导入/粘贴/清空回收站/搜索/替换）均走 `scratchpad::jobs` 工作线程 + 轮询回填；仅元数据级操作保持同步（架构 K1c） | 架构 §6.1、§13.1 |
| **双击打开到编辑器** | 行双击 / `Enter` / 右键「打开」→ 中央编辑器（同路径已打开只激活，不重读）；打开时按 `file_meta` **预选连接**；模式与只读等级由编辑器按路径判定 | 架构 §6.12 |
| **执行后回写连接** | 编辑器每完成一次执行留一份回执；宿主 1 s 一拍只对草稿箱内的文件写 `last_connection_id` / `last_executed_at`（模块外路径跳过，同草稿后到者胜） | 架构 §6.13 |
| **脏点回显** | 编辑器里有未保存修改的文件，在树上前一个实心圆点（只有文件；经 `ScratchpadHost::dirty_files` 取绝对路径集合，1.2 s 一拍比对缓存） | 架构 §6.16 |
| **冲突 Diff** | 同一份草稿在编辑器里有未保存修改、磁盘上又被外部改了 → 侧栅出冲突条（差异 / 重载 / 忽略）；「差异」把行级对比投到中央编辑区（左=磁盘 / 右=编辑器，行号 + 红/绿） | 架构 §6.15 |
| **拖入编辑器插入** | 拖草稿文件行落到编辑器文本区 → 内容插到光标处（载荷只带路径，落点现读；只读 / 空文件 / 读失败都给消息） | 架构 §6.17 |
| **外部改动自动刷新** | 监听模块目录（`notify`），1.2 s 去抖后重拉列表，并给已打开的结果面板重跑一次搜索；监控不可用则降级为手动 `↻` | 架构 §6.11 |
| **窗口 = 项目** | 项目态**不得放进程单例**：workbench 由窗口的 `Shared::project` 按需构造 `ScratchpadStore`，watcher 由面板实体自持生命周期（原 `ScratchpadState` 进程级状态壳已删，K11，2026-10-09） | 架构 §7.2 |
| **两道护栏** | 同项目二次打开由 `project` crate 的 `ProjectLock` 拦截（只读/仍要打开/取消）；只读打开时草稿箱全面禁写并给状态栏提示 | 架构 §7.3 |
| **不做 multi-root** | 多根会把会话 / 监控 / 文件元数据的复杂度抬高一个量级，与本模块「应用实例即项目」的定位不符 | 架构 §7.4 |
| **树不承担编辑态** | 脏点、冲突 Diff、多文件 Tab 属编辑器宿主（**Phase C 已接**：三者都经 `ScratchpadHost` 端口反接编辑器）；树只发「打开这个绝对路径」的意图 | 原型 §9.4 |
| **零裸值 / 组件不手搓** | 颜色一律 `cx.theme()`（含产品 token `search.match.background`）；尺寸进 `crates/workbench_shell/src/ui.rs`；列表/按钮/菜单用 gpui-kit 组件 | 原型 §6–§7 |

### 工程与文档

| 特点 | 含义 | 出处 |
| --- | --- | --- |
| **业务在 crate、视图也在 crate** | 递归复制（同目录 `_copy` / 跨目录保留原名）/ 搜索 / 替换（先预览后确认）/ 引用重定位等语义与**面板视图**都在 `crates/scratchpad`（**75 项单测**：域逻辑 + 面板纯函数 + 后台任务 + 窗口级回归 + 系统剪贴板双向，2026-12-10 实测）；workbench 只剩宿主端口实现与左 Dock 装配 | 架构 §7.1 |
| **命令要限并发** | 并发链接重型 crate 会耗尽内存（DuckDB 已改动态链接）：`cargo check/test` 必须带 `-j 2` | 本文 §5 |
| **设计先于实现** | 本轮补模块入口 + 架构 + 使用手册；原型/开发方案的进度记录逐轮追加 | 本文 §6 |

## 2. 边界

- 本模块拥有：**草稿文件读写 / 导入 / 外部引用 / 项目级回收站入口 / 内容搜索与替换 / 文件元数据（连接绑定）**。
- 不属于本模块：
  - **中央编辑区**（打开、编辑、`Ctrl+S` 回存、脏点、冲突 Diff、多文件 Tab）→ `editor`（**Phase C 已接**，经 `ScratchpadHost` 端口；多文件 Tab 体系仍属编辑器侧）；
  - **归档与取回**（提升为分析资源、只读存档、版本）→ `analytics_resource`（**已通**，copy 语义；草稿箱侧经 `ScratchpadHost::archive_drafts` 端口转交绝对路径，右键入口 2026-11-06 接入）；
  - **数据源连接与内省** → `database` / `connection`（草稿只保存连接 **ID**）；
  - **项目 CRUD / 锁 / 回收站基础设施** → `project`（回收站由 `project` 定义位置与清单格式，草稿箱只是使用方）。
- **不做**：跨项目共享草稿、multi-root 工作区、在草稿箱内做数据计算（计算属 `engine`/DuckDB）。

## 3. 代码地图

| 位置 | 职责（括号内为现状） |
| --- | --- |
| `crates/scratchpad/src/watch.rs` | 模块目录文件监控：`ScratchpadWatcher`（`notify` 递归监听）+ `ChangeFlag`（外部改动 → 变更标记） |
| `crates/scratchpad/src/store/`（**2026-12-10 刀53 由 `store.rs` 3188 行拆成 11 个文件**） | `ScratchpadStore`：`mod.rs` 类型 + `new` + 目录 getter + `relative_path_of`；`config.rs` `ensure_dir` 与 `config.json` 读写；`path_ops.rs` sidecar 落点与路径防护；`tree.rs` 懒加载列表 / 整树扫描 / 可分析文件 / 书签扫描；`entries.rs` CRUD + `move_entry`/`copy_entry`（递归；同目录 `_copy` / 跨目录保留原名）；`refs.rs` 导入 + 外部引用 CRUD / 探测 / 重定位；`meta.rs` per-file sidecar 读写与绑定；`replace.rs` 替换（`plan_replace_in_file` 只算计划 + 指纹 / `replace_in_file_if_unchanged` 校验后写）与 `diff_with_content`；`trash.rs` 回收站入口；`tags.rs` 标签索引；`tests.rs` 原内联单测 |
| `crates/scratchpad/src/trash.rs` | `ProjectTrash` / `TrashManifest` / `TrashEntry`：项目级回收站（来源 + 原相对路径 + 还原/清除） |
| `crates/scratchpad/src/models.rs` | 域模型：`ScratchpadEntry` / `SearchMatch`（含 `match_spans`）/ `ExternalReference(Status)` / `FileMeta` / `AnalyzableFile` / `ReplaceResult` / `DiffResult` 等 |
| `crates/scratchpad/src/jobs.rs` | 草稿箱后台任务（crate 内）：单工作线程 + tokio 运行时执行加载与重操作（导入/粘贴/清空回收站/搜索/替换/**冲突 Diff**），结果队列 + 请求序号防过期 |
| `crates/shared/src/drag.rs` | 跨 crate 拖放载荷（`InsertFileDrag`：只带路径 + 展示文案；拖起方与落点方分属不同特性 crate，所以住在最底层） |
| `crates/scratchpad/src/scratchpad_view.rs` | **面板视图（A'4 下沉进 crate）**：`ScratchpadView`（工具栏 / 搜索行 / 树 / 引用 / 回收站 / 撤销栏 / 状态行）、`scratchpad_row`（含**拖起**与拖拽幽灵 `ScratchpadDragGhost`）、`render_scratchpad_edit_row`、`render_scratchpad_empty_state`、`request_scratchpad_load` / `ensure_scratchpad_pump`、`ensure_scratchpad_watch`（外部改动监控）、剪贴板与多选、键盘导航、**脏点回显**（`dirty_seen` 缓存 + `scratchpad_shows_dirty_dot`）、**冲突条**；纯函数辅助（排序 / 压平 / 模板后缀 / 搜索结果映射 / 脏点判据）带单测。行为方法（动作）2026-12-10 拆进 `scratchpad_view/actions*.rs` 八件（加载泵 / 编辑 / 搜索替换 / 弹窗 / 标签引用回收站 / 导航 / 冲突 / 剪贴板） |
| `crates/scratchpad/src/host.rs` | `ScratchpadHost` 端口（**本 crate 定义、宿主实现**）：项目根 / 只读判定 / 状态栏提示 / 宿主重绘 / 搜索结果投递 / 在中央编辑器打开文件 / **脏文档集合**（`dirty_files`，默认空集） |
| `crates/scratchpad/src/scratchpad_view/tests/`（**2026-12-10 刀55 由 `tests.rs` 1681 行拆成 8 个文件**，刀57 增 `boundary.rs`、刀58 增 `refs.rs`） | 单测：`support.rs` 夹具（`file` / `folder`、`TestHost` + `ScratchpadHost` 假实现、`panel_root` / `panel_load` / `wait_ops`、`SizedDraftsHarness` / `WidthHarness`）、`pure.rs` 纯函数、`panel.rs` 装配与空态、`search.rs` 结果行、`toolbar.rs` 布局与最窄档容量、`tree.rs` 树行、`ops.rs` 粘贴/导入/复制/替换/冲突整链、**`boundary.rs`（刀57）渲染边界守卫**（`render_*` 不许带 `&mut self`、六个渲染文件必须挂 `ScratchpadChrome`、入口壳必须委派 `render_body`）、**`refs.rs`（刀58，刀59 增刷新）引用目录浏览**（排序与截断、后台回填、失败只留节点、重载只修剪脱离引用的分支、刷新只剪目标分支 / 展开重读收起只清缓存） |
| `crates/scratchpad/src/commands.rs` | 面板键盘动作（`ScratchpadNewFile` / `ScratchpadRename` / `ScratchpadDelete` / `ScratchpadOpen` / ↑↓ / `ScratchpadSelectAll` / `ScratchpadCancelEdit`） |
| `crates/workbench/src/components/scratchpad_host.rs` | 宿主端口实现（`WorkbenchScratchpadHost`）：**只做转接，不加戏**，全部落到 `Shared`；脏文档集合 / 缓冲区读写（`dirty_files` / `draft_content` / `reload_draft`）落在编辑器句柄上 |
| `crates/workbench/src/panels/search_results.rs`（`SearchResultsHostPanel`） | 内容搜索结果面板宿主：`ScratchpadHost::show_search_results` → `Shared` → 本面板渲染 `scratchpad::scratchpad_view::render_scratchpad_search_pane`（`chrome_search.rs`）；替换入口在草稿箱侧栏搜索区（替换行 → `actions_search.rs::replace_scratchpad_all` → 预览 Dialog 在 `chrome_dialogs.rs`） |
| `crates/workbench/src/panels/shared.rs`（`Shared`） | 跨面板共享态：`request_open_in_editor` / `take_open_in_editor`（打开草稿）、`scratchpad_search`（搜索结果）、`scratchpad_pump_request`（轮询印接力）、`scratchpad_store`（元数据级操作） |
| `crates/workbench/src/panels/mod.rs`（`SidebarPanel`） | 左 Dock 装配：持 `Entity<ScratchpadView>`，`LeftPanel::Draft` 分支转发渲染 |
| `crates/workbench/src/commands.rs`、`crates/workbench_shell/src/ui.rs` | `scratchpad` key context 动作；`SCRATCHPAD_GROUP_MAX_HEIGHT` / `SCRATCHPAD_EMPTY_ICON_SIZE` 等尺寸常量（外壳 crate，经 `crate::ui` 重导） |
| `crates/workbench/src/view/lifecycle.rs`（`WorkbenchView`） | 宿主：消费 `Shared::take_open_in_editor()` → `open_in_editor`（同路径只激活；草稿带 `file_meta` 绑定时**预选连接**）；持「执行回执→元数据回写」泵 |
| `crates/workbench/src/services/scratchpad_meta.rs` | 执行回执 → 草稿元数据回写（Phase C-2 后半）：1 s 一拍，`draft_targets` 只留模块内草稿，`store.update_file_meta` 同步写（K1c），失败进状态栏 |
| `crates/app/src/main.rs` | 快捷键绑定（`ctrl-a` / `f2` / `delete` / `escape` / `↑↓` / `enter` / `ctrl-n`，context = `scratchpad`） |
| `crates/scratchpad/README.md` | crate 入口（特点提炼，不复述设计） |

## 4. 改这个模块前必须遵守

1. **依赖方向**：`scratchpad → workbench_shell / gpui-kit / shared`，**不得依赖 `workbench`**。宿主能力（项目根 / 只读 / 提示 / 重绘 / 搜索落地 / 打开文件）一律经本 crate 定义的 `ScratchpadHost` 端口，实现放 `workbench/src/components/scratchpad_host.rs`。
2. **零裸 hex / 零裸 px**：颜色走 `cx.theme()`（含产品 token）；尺寸先进 `ui.rs` 再引用。
3. **业务逻辑不进视图**：可单测的语义（复制、搜索、替换、路径防护）放 crate；视图只编排与渲染。
4. **`render` 是纯读路径**（已落实于加载路径）：I/O 与 `Shared` 写入放事件路径或后台任务（`scratchpad::jobs` 模式），不要在 render 里 `block_on` / 读盘。
5. **`cx.theme()` 借用**：同一函数里既要 theme 又要 `cx` 可变借用时，把可变操作放在 `let theme = cx.theme();` **之前**。
6. **重复元素的 `ElementId` 用业务键**（条目相对路径），不要用下标。
7. **只读项目**（`Shared.project_ui.read_only`）下所有写操作必须拒绝并给出提示。
8. **路径安全**：任何新建/删除/复制都必须走 `resolve_path` / `validate_name` 校验，禁止绕过。
9. **不做进程级单例**：项目态只挂在窗口的 `Shared` / 面板实体上。
10. **改完必须更新**：`crates/scratchpad/README.md` 能力表 + `scratchpad-dev-plan.md` 进度记录。

## 5. 测试与验证

```bash
# 类型检查（必须 -j 2：并发链接重型 crate 会耗尽内存（DuckDB 已改动态链接））
env RUSTC="<toolchain>/bin/rustc.exe" "<toolchain>/bin/cargo.exe" \
  check -p rds-scratchpad -p rds-workbench -p rds-app --all-targets -j 2

# 单测（85 项，2026-12-11 刀59 后实测：路径防护 / 回收站来源 / 跨模块还原拒绝 / 引用状态与重定位 /
# 绑定与最近执行回读 / 绝对路径→模块内相对路径 / 搜索区间 / 正则大小写 / 递归复制（同目录·跨目录） /
# 替换（计划零写盘·指纹跳过·hunk 截断）/ 标签关联读写 / Diff 行分类与两侧行号·行前级 /
# 面板纯函数（排序·压平·模板后缀·搜索结果映射·脏点判据·粘贴落点）/
# 引用目录浏览（排序截断·后台回填·失败只留节点·重载修剪·刷新剪分支）/
# 后台任务（加载·粘贴·导入·搜索替换两阶段）/ 窗口级回归（树空白·面板尺寸·对齐断言·工具栏左右分组分离·最窄档容量天花板·粘贴整链落盘·导入校验与落盘·系统剪贴板双向））
env RUSTC="<toolchain>/bin/rustc.exe" "<toolchain>/bin/cargo.exe" test -p rds-scratchpad -j 2 --lib

# 平台层：系统文件剪贴板（CF_HDROP）编解码 + 真机探针（探针会覆盖当前剪贴板，故默认 ignored）
env RUSTC="<toolchain>/bin/rustc.exe" "<toolchain>/bin/cargo.exe" test -p rds-shared --lib file_clipboard -j 2
env RUSTC="<toolchain>/bin/rustc.exe" "<toolchain>/bin/cargo.exe" test -p rds-shared --lib file_clipboard -- --ignored

# 宿主侧（回执→相对路径的纯函数）
env RUSTC="<toolchain>/bin/rustc.exe" "<toolchain>/bin/cargo.exe" test -p rds-workbench --lib -j 2 scratchpad_meta
```

- 单测文件位于 `scratchpad_view/tests/`（刀55 起按主题拆开，夹具集中在 `support.rs`；刀57 增 `boundary.rs` 守卫渲染边界，刀58 增 `refs.rs` 覆盖引用目录浏览与刷新，现共 10 个）；覆盖**域逻辑 + 面板纯函数**（排序 / 压平 / 模板后缀 / 搜索结果映射 / 粘贴落点）与后台任务；窗口级交互（多选、剪贴板真落盘、虚拟列表、替换栏、引用目录展开与刷新）仍靠人工验收，见 `scratchpad-user-guide.md` §9 与 `scratchpad-backlog.md` §8。
- 已知环境限制：本机 `rustdoc` 执行报 Windows `os error 448`（doctest 阶段），与本模块无关。

## 6. 文档地图

| 文档 | 作用 |
| --- | --- |
| `README.md`（本文） | 模块入口：**从哪开始读** |
| `scratchpad-architecture.md` | **为什么这样设计 / 怎么运转**：不变式 / 概念模型 / 存储布局 / 回收站与元数据 / 数据流 / 决策表 / 降级 / 测试策略 / 已知问题（权威） |
| `scratchpad-showcase.md` / `scratchpad-showcase.html` | **宣传页（一页看懂）**：一句话 + 它替你做到的事 / 为什么它不是一个「临时文件夹」（V1 逐条对照）/ 三个高光 / 四个剧本 / 一次「找 + 改」全流程 / 与编辑器联动闭环 / 内容与内部态分离 / 渲染期零 I/O / 架构（依赖只向下 + 端口清单 + 两条纪律）/ 质量与证据 / 边界与待办 / 文档地图；**可贴版**适合 PR 与 wiki，**视觉版**（吸顶导航滚动高亮 + 首屏关键数字 + 卡片排版）自包含、离线可开 |
| `scratchpad-prototype-design.md` | **长什么样**：面板布局 / 树与分组 / 交互规格 / 主题映射 / 落点映射 |
| `scratchpad-prototype.html` | 可交互原型（RDS Light/Dark，可切主题） |
| `scratchpad-dev-plan.md` | **做什么、做到哪**：Phase 划分 / 逐轮进度记录 / 测试场景 / 风险 / 映射 |
| [`scratchpad-backlog.md`](./scratchpad-backlog.md) | **还差什么、值不值得换设计**：完成度分维度表 / 缺口台账（P1–P4，含状态）/ 本轮修复明细 / 更优设计方案 / 手动验收清单 |
| `scratchpad-user-guide.md` | **怎么用**：入口 / 界面导览 / 典型流程 / 快捷键 / FAQ / 验收清单 |
| [`../../../crates/scratchpad/README.md`](../../../crates/scratchpad/README.md) | crate 级特点提炼（不含设计细节） |

## 7. 下一步

| 项 | 归属 | 说明 |
| --- | --- | --- |
| ~~系统文件拖入树导入~~ ✅ **已实现（2026-10-09，目录支持 2026-12-10）** | Phase C 余项 | OS 文件拖放（`FileDropEvent` → 面板根 3 事件 + 拖入提示条；复用导入任务）。刀51 起**目录也认**（导入链支持递归复制内容），不再提示「暂不支持拖入文件夹」 |
| ~~命中跳转到具体行~~ ✅ **已实现（2026-10-09）** | Phase C 余项 | `ScratchpadSearchHitTarget{file,line,span}` → 打开文件并选中命中文本（行号 1 基 + 行内字节区间） |
| ~~归档 / 取回 / 版本~~ ✅ **已通（资产库侧，copy 语义）** | Phase D | 本体在 `analytics_resource`（2026-10-13 裁决 copy）；草稿箱右键「归档为存档…」2026-11-06 接入。**余 K8**：归档时外部引用与 `file_meta` 的处置待产品裁决 |
| ~~书签管理面~~ ✅ **已实现（2026-11-25）** | 跨文件书签 | 第四分区（VSCode 资源管理器式分区：多开均分 / 单开占满 / 收起沉底）；含便签 `label`；点击跳行。单文件书签在编辑器（Ctrl+Shift+B / F8）。**余**：归档侧只读查看（归档搬 sidecar，与 K8 同批）；树行书签角标（可选） |
| ~~剪贴板粘贴入口~~ ✅ **已闭环（2026-11-28）** | 面板交互断链 | 新增 `ScratchpadPaste`（`ctrl-v` + 右键「粘贴」）：文件夹 → 目录内、文件 → 同级父目录、无选中/多选 → 模根；剪切成功后剪贴板清空。落点判据抽成纯函数并有单测 |
| ~~导入改应用内弹窗~~ ✅ **已实现（2026-11-28，用户拍板）** | 形态统一 | 与「添加外部引用」同形态 Dialog：路径输入 +「加入」+「浏览…」回填 + 清单去重；系统文件选择器退为填表辅助 |
| ~~批量替换的 Diff 预览~~ ✅ **已实现（2026-12-10，刀45）** | 搜索替换 | 两阶段 job：`Job::ReplacePlan`（零写盘 + 行级 hunk + 内容指纹）→「替换预览」Dialog → `Job::ReplaceAll { stamps }`（只认预览清单，逐文件指纹校验，被外部改动的跳过并提示）。设计设想与落地差异见 `scratchpad-backlog.md` §7 建议 3 |
| ~~复制固定加 `_copy`~~ ✅ **已实现（2026-12-10，刀46）** | 文件操作 | 同目录复制才改名（`name_copy` / `name_copy_1`）；跨目录先按原名，撞名才 `_copy`（资源管理器 / VSCode 语义）。粘贴走同一函数，语义一并修正 |
| ~~工具栏窄窗折叠（宽度自适应）~~ ✅ **已澄清（2026-12-10，刀49）** | 已闭环 | 实测最窄受支持侧栏（256px）下 6+2 与 8+0 都放得下、余量 0px，200px（拖不到）才叠压；判定不需要折叠，改为钉「容量天花板」回归用例。加第 9 枚按钮前先抬 `LEFT_DOCK_MIN` |
| ~~视图级粘贴链路测试~~ ✅ **已补（2026-12-10，刀48 + 刀50 + 刀51）** | 测试债 | `paste_lands_on_disk_beside_selection_and_at_root`（内部粘贴整链）、`import_dialog_copies_into_module_root_and_rejects_missing_paths`（导入校验 + 落盘）、`copy_publishes_absolute_paths_to_system_clipboard_but_cut_does_not` / `paste_imports_files_from_system_clipboard_into_selected_folder`（系统剪贴板双向） |
| ~~跨模块剪贴板通道（W7）~~ ✅ **已打通（2026-12-10，刀51）** | 跨应用互通 | 复制写系统 `CF_HDROP`（资源管理器可粘）；内部剪贴板为空时 `ctrl-v` 读系统剪贴板并复制导入（文件 + 目录）。应用内总线（归档 ↔ 草稿）仍是 backlog §7 建议 6 的完整形态 |
| ~~未命名 SQL 看不到~~ ✅ **已闭环（2026-11-25）** | 编辑器联动 | 导航打开的 untitled 文档另存为**默认目录 = 草稿箱根**（`editor_files::attach` 端口加目录提供者），保存落 `scratchpad/` 后 watcher 自动上树 |
| 属性面板组件形态 | 待拍板 | 数据已接 sidecar（2026-11-24）；当前 Dialog + DescriptionList，形态待用户确认 |
| 工具栏按钮 hover 提示 | 对齐原型 | 原型 HTML 用 `title=`；gpui-kit 有 `.tooltip()` 可接（大部分入口已带） |
| 冲突改真模态对话框（可选） | 待拍板 | 现为"冲突条 + 中央 Diff 面板"（内容等价、形式不同）；改模态需挂宿主 `open_dialog` 层 |
| ~~引用目录可展开浏览~~ ✅ **已落地（2026-12-10，刀58；刷新刀59）** | 只读浏览 | 引用行首 chevron 展开一层目录树：懒加载、一次一层、≤200 项、目录在前、后台 `Job::LoadRefDir`；失败只留节点（行内「无法读取」+ 重试）。行内「刷新」（刀59）清该目录及下钻子孙的缓存后重读一层（展开态），收起态只清缓存。写通道不进（不可拖 / 改名 / 删除，也不进草稿树选中体系） |
