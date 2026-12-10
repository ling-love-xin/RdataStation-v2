# rds-scratchpad — M5 草稿箱（项目工作区）

> 本文件是 crate 的 **README 级入口**：只提炼模块特点与代码结构，完整设计以 `docs/architecture/scratchpad/` 为准（架构约定：crate 内不复制设计文档）。

## 一句话定位

草稿箱是**单个项目私有**的临时探索工作区：面板根 = 项目下的模块目录，内容跟随项目走，不进 `project.db`/`global.db`，**不跨项目共享**。

## 模块特点

### 1. 根 = 模块目录（不是项目根，也不是隐藏目录）

```
{项目}/
├── scratchpad/                  ← 草稿箱根（模块内容，可见、可编辑）
├── resources/                   ← M6 分析资源（后续；提升目标）
├── mock/                        ← M7 Mock 产物（后续）
└── .RSmeta/
    ├── scratchpad/
    │   ├── config.json           ← 外部引用（file_meta 已迁 per-file sidecar，见 §5）
    │   └── meta/<相对路径>.json  ← per-file sidecar（与 rds-file-meta::FileMeta 共住）
    └── trash/                    ← 项目级回收站（草稿 + 资源共用）
```

- 内容在可见目录里，用户可直接用系统文件管理器取走；**内部态全部在 `.RSmeta/`**，面板永不用过滤。
- 「草稿」因此是一个**目录语义**而非视图过滤：在 `scratchpad/` 里的就是草稿。不需要忽略规则、不需要扫描整个项目。
- 旧布局 `{项目}/.scratchpad/` 一次性迁移（配置 → `.RSmeta/scratchpad/`、内容 → `scratchpad/`、旧回收站 → 项目级回收站）；幂等、非破坏、同名不覆盖。### 2. 回收站是项目级的，且自包含来源

- 位置 `.RSmeta/trash/`；条目为 `trash/<id>/{payload, manifest.json}`。
- `manifest` 记录 `origin`（来源模块）+ `original_rel_path`（原相对路径）+ `kind/size/deleted_at`，因此还原能回到原模块、原路径（同名自动改名，不覆盖）。
- 草稿箱的还原入口**只接受 `origin == "scratchpad"`**，其他来源报错提示在其模块中还原；列表与「清空」也**按来源过滤**（`list_trash` / `empty_trash`）——共用一处仓库，但每个模块只能动自己的东西。
- 类型已按「≥2 使用方」规则**上提到 `engine::persistence::trash`**（P0.8，中性化：来源是字符串 `origin`、还原不再返回 M5 类型、`empty_origin(origin)` 按来源清空）；`scratchpad` 侧保留重导出，旧路径仍可用。

### 3. 隔离边界：窗口 = 项目

- 项目态**不得放进程单例**：workbench 由窗口的 `Shared::project` 按需构造 `ScratchpadStore`（无进程级缓存），watcher 由面板实体自持生命周期（原 `ScratchpadState` 进程级状态壳无存在必要，已删，K11）。
- 同一项目根二次打开由 `project` crate 的 **`ProjectLock`** 兜底（已接入项目打开流程：`{.RSmeta}/project.lock`，占用时弹「只读 / 仍要打开 / 取消」）。
- **只读模式联动**：项目以只读打开时（`Shared.project_ui.read_only`），草稿箱禁止新建 / 重命名 / 删除 / 粘贴，并在状态栏给出提示。
- 不引入 multi-root：它是 Zed 的能力，但会把会话/监控/文件元数据的复杂度抬高一个量级，与本模块「应用实例即项目」的定位不匹配。

### 4. 与编辑器、资源模块的边界

- **树只做导航与文件操作**，不承担编辑态：脏点、冲突、Diff 属编辑器宿主（替换由本模块后台任务完成：预览 → 确认 → 逐文件指纹校验后写，不动编辑器状态）。
- 树发出 `OpenFile(绝对路径)` 语义（编辑器无根，按路径所属模块决定只读/可编辑）；重结果（内容搜索、Diff）落**中央编辑区**，侧栏只承载输入与摘要；替换确认是弹窗（预览列表 + 替换/取消）。
- 内容搜索结果经 `Shared::scratchpad_search` 交给中央编辑区渲染；侧栏不自己画结果。
- 提升为分析资源 = **存档（move + 只读锁定）**，要改只能取回（检出）；属 Phase D，经 command/event 协作，不直接依赖 `analytics_resource` 视图。

### 5. 元数据：只存 ID / 路径，绝不存凭据

- 文件元数据走 **per-file sidecar**（`{项目}/.RSmeta/scratchpad/meta/<相对路径>.json`，2026-10-29 从 `config.json::file_meta` 迁出，启动幂等搬迁）：与 `rds-file-meta::FileMeta` **共住**，本模块只占 `last_connection` 与 `extra` 两个 key（书签/折叠等编辑器字段互不干扰）。记录 `last_connection_id` / `last_executed_at` / `bound_connections`（均为连接 ID）；**快照语义**：文件移动 sidecar 随走，离开草稿箱即清理。
- `config.json` 只剩外部引用。
- 凭据始终在 `auth_store`（AES-256-GCM）；文件元数据不落明文。
- 外部引用（链接）：项目外的目标只能存**绝对路径** + 别名，**不复制**；加载时探测可用性，失效项置灰并提示「丢失」；可改名 / 在文件管理器中打开 / 重新引用（`update_external_reference_path`，只改路径） / 移除。
  - 与**导入**的本质差异：导入是**复制**进 `scratchpad/`（计体积、随项目迁移）；引用只记路径（不计体积、可能失效）。
- 路径安全：`resolve_path` 拒绝 `..` 穿越与点前缀（`.RSmeta` 等）内部路径；列表隐藏点前缀条目。

## 代码结构

| 文件 | 职责 |
| --- | --- |
| `src/models.rs` | 域模型：`ScratchpadEntry` / `FileMeta`（+ `preferred_connection()`：显式绑定优先、其次最近执行） / `ExternalReference` / `ExternalReferenceStatus` / 搜索 / Diff / 替换 |
| `src/store/`（2026-12-10 由 `src/store.rs` 3188 行拆分） | `ScratchpadStore`：`mod.rs` 类型 / `new` / 目录 getter / `relative_path_of`；`config.rs` `ensure_dir` + `config.json`；`path_ops.rs` sidecar 落点 + 路径防护 + 命名去撞；`tree.rs` 懒加载列表 / 整树扫描 / 可分析文件 / 书签扫描；`entries.rs` CRUD + **递归复制**（同目录 `_copy` / 跨目录保留原名）+ 移动 + 读写 + 元信息 + 打开位置；`refs.rs` 导入 + 外部引用（含**重新定位**）+ 可用性探测；`meta.rs` **per-file sidecar**（`file_meta` / `bind_connections` / `update_file_meta`）；`replace.rs` 替换（`plan_replace_in_file` 只算计划 + 内容指纹、`replace_in_file_if_unchanged` 指纹校验后写）+ `diff_with_content`；`trash.rs` 回收站入口（按来源过滤的列表 / 还原 / 清空）；`tags.rs` 标签索引（`scratchpad_tags` 走项目库）；`tests.rs` 单测 |
| ~~`src/trash.rs`~~ | 已上提到 `engine::persistence::trash`（`ProjectTrash` / `TrashManifest` / `TrashEntry` / `TrashKind` / `TrashRestoreOutcome`；P0.8）——`crate::lib.rs` 重导出保持旧路径可用 |
| `src/watch.rs` | `ScratchpadWatcher` / `ChangeFlag`：模块目录文件监控（**外部改动 → 变更标记**，视图侧去抖重拉；只监听内容目录，`.RSmeta` 不在范围内） |
| ~~`src/state.rs`~~ | ~~`ScratchpadState` 进程级状态壳~~ **已删（2026-10-09，K11）**：无使用方即删；store 按窗口构造、watcher 面板自持 |
| `src/jobs.rs` | 后台任务：单工作线程 + tokio 运行时执行加载与重操作（导入 / 粘贴 / 清空回收站 / 搜索 / **替换计划与执行** / **冲突 Diff** / **引用目录浏览 `LoadRefDir`**），结果队列 + 请求序号防过期（视图只入队 / 轮询 / 回填） |
| `src/scratchpad_view.rs` | 面板视图（`ScratchpadView`）：工具栏 / 搜索 / 树 / 引用 / 回收站 / 撤销栏 / 状态行、剪贴板与多选、键盘导航、脏点回显、**冲突条**、**拖起文件行**（载荷 `shared::InsertFileDrag`）；另提供中央编辑区的两套只读投影（搜索结果面板 / 冲突 Diff 面板）；纯函数辅助的单测在 `src/scratchpad_view/tests/` |
| `src/scratchpad_view/chrome.rs` | 面板外壳**装配点** + **只读渲染边界**：`ScratchpadChrome<'a> { view: &'a ScratchpadView }`（`Deref` 到视图，`render_*` 挂在它上面 → `&mut self` 动作方法在渲染期编译期不可达）；视图侧入口壳 `render_scratchpad(&mut self)` 只做两件 render 期副作用（首帧触发加载、懒建输入框）后委派 `render_body`；`render_body` 把面板头 / 搜索行 / 树 / 引用 / 回收站 / 撤销栏 / 状态行拼成主视图；工具栏配置持久化（`persist_toolbar_cfg`） |
| `src/scratchpad_view/chrome_header.rs` | 面板头 / 分组头 / 书签分区（只读投影；自定义工具栏 Popover 的常量也在这里） |
| `src/scratchpad_view/chrome_search.rs` | 搜索行与搜索结果面板（模式 chip、`.*` / `Aa`、虚拟列表与命中高亮） |
| `src/scratchpad_view/chrome_tree.rs` | 草稿树装配（行高表、虚拟列表、空态） |
| `src/scratchpad_view/chrome_refs_trash.rs` | 外部引用分区（含目录级只读展开树 `render_scratchpad_ref_children`）+ 回收站分区 |
| `src/scratchpad_view/chrome_dialogs.rs` | 四个弹窗渲染（外部引用 / 导入 / 替换预览 / 标签） |
| `src/scratchpad_view/actions.rs`（2026-12-10 由 2338 行拆分，本文件 677） | 加载泵与状态同步：`request_scratchpad_load` / watcher 定时轮询 / `refresh_dirty_cache` / `apply_scratchpad_{loads,dirs,ops}` / `scratchpad_store` / `apply_toolbar_op` / 输入框懒创建 |
| `src/scratchpad_view/actions_edit.rs` | 内联编辑与删除：`start` / `commit` / `cancel`、重命名、删除（含撤销栏与过期） |
| `src/scratchpad_view/actions_search.rs` | 搜索与替换：内容搜索入队、全部/单文件替换、预览确认与取消、结果树展开 |
| `src/scratchpad_view/actions_dialogs.rs` | 弹窗动作：导入五步（打开 / 浏览 / 加入 / 移除 / 确认 / 关闭）、打开本地文件、外部引用新增 |
| `src/scratchpad_view/actions_tags_refs.rs` | 标签 / 书签分区 / 外部引用重定位与**目录浏览（展开·懒加载入队·重试·刷新）** / 回收站（还原、清空） |
| `src/scratchpad_view/actions_nav.rs` | 导航与多选：打开 / 定位、视图统计与归档草稿请求、键盘移动、全选、可见键集 |
| `src/scratchpad_view/actions_conflict.rs` | 冲突检测与 Diff 投递、文件信息、忽略冲突 |
| `src/scratchpad_view/actions_clipboard.rs` | 剪贴板与导入落点：内部剪切/复制、粘贴（含系统剪贴板导入）、落点换算、导入入队 |
| `src/scratchpad_view/tests/`（2026-12-10 由 `tests.rs` 1681 行拆成 8 个文件） | 单测：`support.rs` 夹具（`file` / `folder`、`TestHost` 假宿主、`panel_root` / `panel_load` / `wait_ops`、`SizedDraftsHarness` / `WidthHarness`）、`pure.rs` 纯函数、`panel.rs` 装配与空态、`search.rs` 结果行、`toolbar.rs` 布局与最窄档容量、`tree.rs` 树行、`ops.rs` 粘贴 / 导入 / 复制 / 替换 / 冲突整链、`boundary.rs` 渲染边界守卫（`render_*` 不许带 `&mut self`） |
| `src/scratchpad_view/rows.rs` | 草稿树的**行**：行高预算（虚拟列表硬契约）、单行渲染、内联编辑行、空态 |
| `src/host.rs` | `ScratchpadHost` 端口（**本 crate 定义、宿主实现**）：项目根 / 只读判定 / 状态栏提示 / 宿主重绘 / 搜索结果投递 / 在编辑器打开文件 / 脏文档集合（`dirty_files`）/ 缓冲区读写（`draft_content` / `reload_draft`）/ 冲突 Diff 投递（`show_diff`）/ **系统文件剪贴板**（`copy_files_to_system_clipboard` / `system_clipboard_files`，均带默认实现；平台 FFI 在 `shared::file_clipboard`） |
| `src/commands.rs` | 面板键盘动作（`Scratchpad*` 系列 Action） |

- 依赖方向：`scratchpad → workbench_shell / gpui-kit / shared / engine`（**不依赖 workbench**；宿主能力经 `ScratchpadHost` 端口注入，实现在 `workbench/src/components/scratchpad_host.rs`）。依赖 `engine` 的理由只一条：回收站已上提到 `engine::persistence::trash`（P0.8）。模板：`[dev-dependencies]` 必须打开 `paths/test-support`（测试数据根隔离，见 `docs/architecture/runtime/data-paths.md` §5）。

## 能力状态

| 已实现 | 待补 |
| --- | --- |
| 模块根 + 内部态隔离 + **系统文件拖入树导入**（OS 文件拖放：拖入提示条 + 复用导入任务；**文件与目录都认**，目录递归复制内容）+ **应用内导入弹窗**（2026-11-28：路径输入 +「加入」+「浏览…」回填 + 清单去重；与「添加外部引用」同形态） | 旧布局一次性迁移已删（`f742418a`）：路径只在 `paths::ProjectPaths` 定义 |
| 项目级回收站（来源/原路径/还原/清空，均按来源过滤） | — |
| 列表/新建（含模板）/重命名/删除/移动/复制（文件与**文件夹递归**；同目录复制加 `_copy` / `_copy_1`，**跨目录保留原名**，撞名才加后缀） | — |
| 打开草稿到编辑器 + 按 `file_meta` 预选连接 + **执行后回写**最近连接 | — |
| **冲突 Diff**（外部改动 + 编辑器有未保存修改 → 冲突条：差异 / 重载 / 忽略；差异行级落中央编辑区） | — |
| **拖入编辑器插入**（拖草稿行落到编辑器文本区 → 内容插到光标处；载荷 `shared::InsertFileDrag`，落点现读）+ **命中跳转到具体行**（点命中标题 → 打开文件并选中命中文本；行号 1 基 + 行内字节区间） | — |
| 懒加载、排序（名称/大小/时间）、文件名过滤、**虚拟列表**（只渲染可视区）、空态大图标 + 按钮 | 归档/取回/版本已由资产库侧建成（**copy 语义**，非 move）；草稿箱侧入口已接（右键「归档为存档…」经 `ScratchpadHost::archive_drafts` 递绝对路径）。余 K8：归档时外部引用与 `file_meta` 的处置待产品裁决 |
| 内容搜索（正则/大小写）+ **命中高亮**（含 Unicode 宽度变化字符的正确回射）+ **全部替换**（2026-12-10 改两阶段：先出「替换预览」——零写盘、每文件行级 `- / +` 对照、hunk 与文件数上限；确认后按内容指纹逐文件校验再写，预览后被外部改动的文件跳过并提示）+ **点命中标题打开该草稿并跳行** | — |
| 外部引用（添加文件或目录 / 自定义别名 / 改名 / 打开 / 移除 / 可用性探测 / **失效后重新引用** / **目录级只读展开**：行首 chevron 展开一层，懒加载、一次一层、≤200 项、目录在前、后台读盘、失败留节点可重试，点文件用系统默认程序打开 / **目录刷新**：清该目录及下钻子孙的缓存后重读一层，展开态保留）、文件元数据（数据源绑定：读 `file_meta` + 写 `bind_connections` / `update_file_meta`） | 引用目录内**写操作**（拖入 / 改名 / 删除）有意不做：那会让「引用树里的选中」与「草稿树的选中」混成一套；外部改动不做自动轮询（引用可能是盘符根），按需点刷新 |
| **文件监控**（`notify` 递归监听模块根 + 1.2 s 去抖重拉；启动失败降级为手动 `↻`）+ **外部改动后自动重搜**已打开的搜索结果 | — |
| **书签管理面**（2026-11-25 用户拍板：跨文件书签归草稿箱）：第四分区（草稿→书签→引用→回收站，VSCode 资源管理器式——多区展开均分 / 唯一展开占满 / 收起塌成头行沉底）；行 = 文件 · 行号 · **便签**（`Bookmark.label`，与编辑器悬停备注同一数据源）；点击跳行（复用搜索命中端口）；扫描走 jobs 后台（空结果不重扫、外部改动重扫） | 归档侧只读引用查看（归档搬 sidecar，差距清单③批次）；树行书签角标（可选增强） |
| 面板侧：多选（Ctrl/Shift/Ctrl+A）、剪切/复制/**粘贴**（`Ctrl+V` + 右键「粘贴」，落点：文件夹 → 目录内、文件 → 同级父目录、无选中/多选 → 模块根；剪切成功后剪贴板即清空，不做二次粘贴）、**系统文件剪贴板互通**（2026-12-10：复制写 `CF_HDROP` → 资源管理器可粘；内部剪贴板为空时 `Ctrl+V` 读系统剪贴板并复制导入，文件与目录都认，外部源不删）、撤销栏（5s 自动消失）、右键菜单、F2/Del/Esc/↑↓/Enter/Ctrl+N、导入、打开所在位置、**脏点**（编辑器未保存修改）、只读模式禁写 | Phase D 回收站与资源删除的合并展示；应用内跨模块总线（归档 ↔ 草稿，见 backlog §7 建议 6） |
| 工具栏自定义（⋯ 更多设置四栏：图标功能 / 眼睛可见 / 左右切换 / `grip` 拖拽排序，`order` 持久化） | —（分区拖拽调高已随 VSCode 式分区移除：高度改由 flex 分配） |

> 连接绑定的**回写**发生在宿主：`crates/workbench/src/services/scratchpad_meta.rs`（编辑器回执 → 只回写模块内草稿，见 `docs/architecture/scratchpad/scratchpad-architecture.md` §6.13）。

## 设计与验证

- 设计（权威）：`docs/architecture/scratchpad/` 五件套——`README.md`（模块入口）· `scratchpad-architecture.md`（设计理念与架构 + 已知问题）· `scratchpad-prototype-design.md` + `scratchpad-prototype.html`（原型）· `scratchpad-dev-plan.md`（进度）· `scratchpad-user-guide.md`（使用手册）。
- 对外宣传 / 新人先读：`docs/architecture/scratchpad/scratchpad-showcase.html`（视觉版：吸顶导航 + 关键数字 + 卡片排版）· `scratchpad-showcase.md`（可贴版：纯文本 + 流程图，适合 PR / wiki）。
- 验证：`cargo check -p rds-scratchpad -j 2`；单测 `cargo test -p rds-scratchpad -j 2 --lib`（**85 项**：域逻辑 + 面板纯函数 + 后台任务 + 窗口级回归 + 书签扫描 + 引用目录浏览与刷新 + 系统剪贴板双向）。平台层另有 `cargo test -p rds-shared --lib file_clipboard`（`CF_HDROP` 编解码 5 项；`-- --ignored` 跑真机探针，会覆盖当前剪贴板）。
- **命令约定**：全量编译/测试必须限制并发（`cargo check-all` / `cargo test-all` 别名，含 `-j 2` 与 `RUST_MIN_STACK`）——并发链接重型 crate 会耗尽内存（DuckDB 已改动态链接）。
