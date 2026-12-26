# M5-3b 迁移计划：workbench 切走旧 editor（接缝先行）

状态：步 1（插座）已落地；步 2–4 未开工。M5-3 整体**未完成**（`rds-editor` 仍在 workbench 依赖里）。
依据：v3 设计 §10.1（编辑器对外只有 `rds-app` 一个入口）、`tools/editor-gates.ps1` ② 之三（`use editor_{model,ui,runtime,services}::` 只许出现在 `crates/app`）。

## 1. 实测事实（2026-11-28）

workbench 对旧 `editor` crate 的引用：**156 行 / 25 文件**（`src` 96 行 / `tests` 60 行）。

| 文件 | 行数 | 主要类别 |
| --- | ---: | --- |
| `src/view/lifecycle.rs` | 38 | A/C/D/E/F（装配 + 打开文档 + 文档 I/O） |
| `tests/editor_exec_real.rs` | 36 | A/D/E（执行与会话真机测试） |
| `src/services/mod.rs` | 20 | C（16 个端口 re-export + `result_service`） |
| `tests/insight_editor_entry.rs` | 9 | B/A |
| `tests/editor_session_real.rs` | 8 | A/D |
| `src/components/editor_host.rs` | 8 | A（`EditorHost` / `FederatedSourcePort` 的宿主实现） |
| `src/panels/shared.rs` | 5 | D（`ReadOnly` 字段） |
| `src/components/scratchpad_host.rs` | 3 | A/D |
| `src/view/render.rs` | 3 | B（三个命令监听） |
| `src/components/project_host.rs` | 3 | A/D |
| `src/view/workspace.rs` | 3 | A/B |
| 其余 14 个文件 | 各 1–2 | B/D/F |

类别口径：

- **A 数据面**：`shared::EditorShared`（文档真源 / 未保存草稿 / 回执 / 执行绑定）。
- **B 宿主 UI**：`view::host::EditorHostPanel`、`view::history::HistoryView`、`quick_open::model`、`commands::{OpenDocument,CloseDocument,SaveDocumentAs}`。
- **C 端口装配**：`ports::editor_*` 16 项 + `ports::result_service`（`services/mod.rs` 只 re-export，`attach` 调用在 `lifecycle.rs::assemble`）。
- **D 文档 I/O 与会话**：`persist::{load,open_file,open_file_read_only}`、`mode::resolve_mode`、`session::*`、`store::ResultEntry`。
- **E 执行类型与常量**：`execution::{SEGMENT_ROWS,RunOptions,ExecTarget,ResultPlacement,SourceAction}`、`env::{ScriptRequest,ScriptNote}`。
- **F 文档模型与诊断**：`model::{DocumentId,EditorMode,ReadOnly}`、`diagnostics::site_in_document`、`format::dialect_of`。

## 2. 接缝契约（已落地：`crates/workbench/src/editor_seam.rs`）

工作台**不 import 任何 editor crate**，只用两种类型：

- 不透明钥匙 `DocKey(String)`（工作台只比较 / 展示，不解析）；
- `gpui_kit` 自己的 `AnyElement` / `Window` / `App`。

```rust
pub struct DocumentFace { pub key: DocKey, pub title: String, pub dirty: bool, pub read_only: bool }
pub struct OpenedDoc { pub key: DocKey, pub activated: bool }
pub type PanelFactory = Rc<dyn Fn(&mut Window, &mut App) -> AnyElement>;

pub trait EditorGateway {
    fn documents(&self) -> Vec<DocumentFace>;
    fn active(&self) -> Option<DocKey>;
    fn panel(&self, key: &DocKey) -> Option<PanelFactory>;
    fn mount(&self, key: &DocKey, area: &Entity<DockArea>, window: &mut Window, cx: &mut App) -> Result<(), String>;
    fn open_query(&self, sql: &str, run: bool, conn: Option<&str>, window: &mut Window, cx: &mut App) -> Result<DocKey, String>;
    fn open_file(&self, path: &Path, read_only: bool, conn: Option<&str>, window: &mut Window, cx: &mut App) -> Result<OpenedDoc, String>;
    fn append_sql(&self, snippet: &str, window: &mut Window, cx: &mut App);
    fn focus(&self, key: &DocKey, cx: &mut App);
    fn reveal(&self, key: &DocKey, line: usize, column: usize, window: &mut Window, cx: &mut App) -> Result<(), String>;
    fn save_as(&self, key: &DocKey, path: &Path, cx: &mut App) -> Result<(), String>;
    fn close(&self, key: &DocKey, cx: &mut App) -> Result<(), String>;
}
```

插座：`Shared::editor_gateway: GatewaySlot`，装配期由 `rds-app` 调 `Shared::install_editor_gateway`；未装时全部动作静默为空（中央内容区显示空态）。与既有 `Shared::editor_bridge`（连接对话框的两个闭包）同一手法。

契约口径：

1. `panel(key)` 的闭包捕获**实体句柄**，调用时只做 `update` + `into_any_element`，不得每次 new 视图（否则 tab 切换会丢光标 / 折叠 / 选区）。
2. `open_*` 的失败原因必须是可直接展示的中文串（工作台不解释错误码）。
3. `documents()` 是只读快照，内部不得做 I/O（render 路径每帧调用）。
4. `reveal(key, line, column)` 的行列是 **0 起**：工作台只传目标，换算与"滚进视口"在内核（`InputBaseState::set_cursor_position`）；面板首帧之前无布局时由实现方自己延后一帧，调用方不必重试。
5. `save_as(key, path)` **不发问**：路径由工作台用宿主文件对话框（`App::prompt_for_new_path`）选好后传入；接缝只落盘 + 换标题，不自己画对话框、不改 `DocKey`。

## 3. 四步增量与判据

| 步 | 内容 | 判据 |
| --- | --- | --- |
| **b1**（已完成） | 插座 + 契约 + 6 条单元测试（`Shared` 装/取/替换、克隆共享、`panel` 只认已知钥匙、`DocKey` 比较、对象安全） | `cargo check -p rds-workbench` 通过；`cargo test -p rds-workbench --lib editor_seam` 6 passed |
| **b2**（已完成，`2d4db7ff`） | `rds-app` 实现 `AppEditorGateway`：持 `EditorAdapter`（M5-2）+ 文档→`Entity<EditorView>` 表；`open_*` 落 adapter，`panel()` 返回捕获实体的闭包 | 6 条窗口级测试：打开给钥匙与活动指针 / 空查询复用同一钥匙 / 文件只读位如实上报 / 追加只按需补换行 / 关闭摘文档与面板 / 未知钥匙不给面板且关闭回错；反证（文件只读位改成恒 false → 单红） |
| b3 | 逐类替换（**修正顺序 C → A → D → B → tests**，见 §3.1）：每批一次 commit，替换后 workbench 旧引用递减且 `cargo test -p rds-workbench -j 1` 保持绿 | 每类替换前后 `editor::` 行数记录在台账；测试数不减 |
| b4 | `crates/workbench/Cargo.toml` 摘掉 `editor` 依赖；门禁 ② 增加「workbench 不得依赖旧 editor」断言 | `cargo tree -p rds-workbench` 无 `rds-editor`；`tools/editor-gates.ps1` 8/8（含新断言则 9/9） |

顺序理由（**2026-11-28 b2 后实测修正，见 §3.1**）：原顺序 F→D→E→A→C→B 是按"类型先于实现"拟的，实测不成立——F/E 两类在 `crates/workbench/src` 是 **0 行**，全部落在 tests 的真库执行套件里；src 侧剩下的 A/C/B/D 又全部以新 `Ports`、新数据面与新面板为前提。修正为 **C → A → D → B → tests（含原 F/E 类）**。

## 3.1 实测修正（2026-11-28，b2 收口后）

`crates/workbench` 对旧 `editor` 的引用按符号聚类（src 95 行 / 16 文件；tests 61 行 / 9 文件）：

| 类 | 实测内容 | src | tests |
| --- | --- | --- | --- |
| A 数据面 | `shared::EditorShared` 7、`model::{DocumentId,EditorMode,ReadOnly}` 11、`shared::{AnalyzeResultSetRequest,InsightColumnRequest,PersistResultSetRequest,MaterializedResultSetNotice}` 4、`store::ResultEntry` 1 | 23 行 | 少量 |
| B 宿主 UI | `view::host::*`（`EditorHostPanel` / 事件 / `request_close_document` / `close_document_*` / `save_sessions_for` / `request_save_as`）19、`view::history::HistoryView` 3、`commands::{OpenDocument,CloseDocument,SaveDocumentAs}` 3、`view::dialogs` 1、`quick_open::model` 1、`EditorPanel` 1 | 28 行 | 1 行（`a11y_roles` / `ui_contract`） |
| C 端口装配 | `ports::*` 16 项 re-export（`services/mod.rs`）+ `result_service` + `host::{EditorHost,FederatedSourcePort}` | 20 行 | 依赖 `services::editor_*::attach` |
| D 文档 I/O 与会话 | `persist::{load,open_file,open_file_read_only}` 5、`mode::resolve_mode` 1、`service::OpenRequest` 5 | 11 行 | 少量 |
| **E 执行类型常量** | `execution::{SEGMENT_ROWS,RunOptions,ExecTarget,ResultPlacement,SourceAction,TxAction,TxSnapshot,batch_target}` | **0 行** | `editor_exec_real.rs` 30、`federation_sources.rs` 2、`oracle_federation.rs` 2、`insight_editor_entry.rs` 3 |
| **F 脚本类型** | `env::{ScriptRequest,ScriptNote}` | **0 行** | `editor_exec_real.rs` 6 |

结论与顺序修正理由：

1. **F/E 不是"先换类型"的一步**：新 model/css 里没有 `ResultPlacement` / `RunOptions` / `TxAction` / `ScriptRequest` 对应物（`ResultPlacement` 的语义今天还没落进新结果通道）。这些引用只出现在以旧执行端口为被测对象的真库集成套件（`editor_exec_real.rs` 1604 行 / 3 条 test，另有 3 个联邦套件各 2–3 行），**要么等新执行通道与结果交付落地后改写，要么删掉**；删掉即违背 b3 判据"测试数不减"。
2. **src 侧没有可独立替换的类别**：A 类要新数据面（文档清单 / 结果条目）、C 类要 16 个端口实现 + 生产装配、B 类要新面板挂载与命令监听、D 类要 `persist`/`mode` 的新家。四类都指向同一前提——**`Ports` 落地并且 gateway 真的装进 `main.rs`**。
3. 因此下一步不是 F，而是 **C 类的第一批真端口**（可独立验证、不需要结果通道）：`project` / `files` / `connections` 三口先接真实数据源，随后 `WorkbenchView::shared()` + `main.rs` 注入，让插座在真实运行时插上；A/D/B 与 tests 改造排在其后。

**C 类第一批已落地（`440c86d8`，2026-11-28）**：

| 口 | 实现 | 真数据源 | 已知缺口 |
| --- | --- | --- | --- |
| `ConnectionPort` | `WorkbenchConnections`（`crates/app/src/editor_ports/connections.rs`） | `Shared.connections` 快照；建连走 `nav_runtime::connect_entry(id, project_root)` | 无（建连后回写快照 `connected`，与导航同口径） |
| `FilePort` | `DiskFiles`（`files.rs`） | 磁盘；**2026-12-26 起只委托** `editor_services::fs`（`read_text` = BOM → 严格 UTF-8 → chardetng → GBK 兜底，`write_text` = 同目录临时文件 + `sync_all` + `replace_file`） | 无（原缺口"保存统一 UTF-8 无 BOM、GBK 文件保存后转码"已消解：现在按文档 `FileFormat` 原样回写，宿主不再自带判定） |
| `ProjectPort` | `WorkbenchProject`（`project.rs`） | `shared.project_root()`；只读位读 `project_ui.borrow().read_only` | 无 |

口径改写（**冻结面追认偏离第 7 条**）：七个端口 trait 去掉 `Send + Sync`——宿主 `Shared` 是 `Rc`/`RefCell`，services 本就以 `Rc<dyn EnvPort>` / `Rc<dyn ProjectPort>` / `Rc<dyn HistoryPort>` 持有；唯一真实跨线程点是 `ConnectionExecutor` 的 `is_connected` 门控，改为**上移提交侧**（`EditorAdapter::run_all` 新增 `RunError::NotConnected`），`ConnectionExecutor::new` 不再收 `connections`。

**C 类第二批（已落地 `8d26ec70`，2026-11-28）**：

| 口 | 实现 | 真数据源 | 已知缺口 |
| --- | --- | --- | --- |
| `MetadataPort` | `WorkbenchMetadata`（`editor_ports/metadata.rs`） | `database::cache::NavCache`（导航侧 L2 缓存，按 conn + project_root 落 SQLite）；`all_schemas` → `objects` / `schema_id` → `columns`，命中即内存快照 | 缓存只存**已内省过的层**（用户没展开过的 schema 是空的），本端口不替导航做内省；冷缓存第一拍返回空，后台装载完才有 |
| `HistoryPort` | `WorkbenchHistory`（`history.rs`）+ `with_hooks` | `engine::persistence::history_store::{get_sql_history,save_sql_history}` | `record` 只有标题/原文/时间，落库按 `0 ms + 成功`（面板会显示"耗时 0 ms"）；执行路径要真值必须自己写 `save_sql_history`。去重只按原文扫最近 200 条、不删旧条 |
| `EnvPort` | `WorkbenchEnv`（`env.rs`） | 内置 `python`（`python`→`py`，兼容 Windows Store 桩）/ `rscript` / `rustc` 的 `--version` 探测；自定义环境读全局库 `script_environments` | 契约只有 `list`/`get`：旧 modal 的增删改不在本端口；首次 `list` 空 + 后台探测；`installed` 只回答"能报版本" |
| `KernelPort` | `WorkbenchKernels`（`kernel.rs`） | `rds_kernel::detect_kernels`（起子进程查解释器 + ipykernel） | 只上报 `ready`（`KernelInfo` 无不可用原因字段）；**`restart` 如实拒绝（不可重试）**——新栈无内核会话注册表，归 M7 |

七口已齐，但**「装配 `Ports` + `main.rs` 注入」仍是 b3 余下 A / D / B / tests 的前置**（本轮未做，`WorkbenchView::shared()` 读口也还没有）。

**b3 已推进的两批（2026-11-28）**：

| 批 | commit | 内容 | 留下的 |
| --- | --- | --- | --- |
| A 类第一批 | `ae998cdf` | `OpenInEditorRequest.read_only: bool`（旧 `ReadOnly` 连接维工作台从未消费）+ `DocumentId` 6 处改取 `workbench_shell::model::DocumentId`（同一 `rds-ids` 类型）；src 旧引用 95 → 83 | 余下 6 处 `EditorShared` / 4 个 `Request` 类型 / `ResultEntry` / `EditorMode` 全挂在未落的新数据面与结果通道上 |
| B 类前置 | `a51b59e3` | `editor_ui/panel/dock.rs`：`EditorView` 实现 base/皮肤两层 `Panel`（`panel_name = "editor"`、`set_active` 交焦点给正文、`tab_name` 取标题、`tab_prefix` 脏点槽、`zoom_control = Both`、`inner_padding = false`）；接缝增第九方法 `mount(key, area, window, cx)`；`AppEditorGateway::mount` = `panel_handle` + `add_panel_view(Center)` | 工作台 `show_document` 尚未改用 `mount`（要等 D 类把 open 路径切到 gateway）；`on_removed` 不关文档（会话持久化未落） |
| D 前置 | `9bf7f2dc` | 接缝补两件**替换 `open_in_editor` 必需**的事实：`OpenedDoc { key, activated }`（同路径只激活时工作台要跳过一次性副作用）+ `open_file(path, read_only, conn, …)` 把连接在打开时就落进 `SessionBind`（旧路是开完再 `set_connection`，新栈没有后置动词）；适配器 `open_file` 收 `conn` 并绑 `Connection + Dock`；gateway 抽 `open_and_report` 交回 `How` | 调用方**没动**（`open_in_editor_with` 仍走旧路），`grep` 侧 `editor::` 仍 83 处 |
| D 前置二 | `bf9e3f6d` | "打开并跳到第 N 行"不再是缺口：内核 `EditorState::set_cursor_position(Position)` 已含定位 + `scroll_to` + 聚焦。本层只补出口——`EditorBody::reveal/cursor_position/has_layout`、`EditorView::reveal`（首帧前无布局时 `window.on_next_frame` 再定位一遍）、接缝第十方法 `reveal(key, line, column)`、`AppEditorGateway::reveal` + `cursor_of`；状态栏光标改取内核行列（1 基） | 调用方仍没动（D 类主体待拍板）；D 类收窄清单 4 → 3（剩会话恢复 / SaveAs 与脏确认 / 三个宿主事件） |
| D 前置三 | `9c4d9271` | 另存为不新造对话框：适配器 `SaveError{Unknown,ReadOnly,Write,Store}` + `save_as(id, path, body)`（`FilePort::write` → `DocumentStore::save_as` → 按扩展名换规格 → `mark_saved`），接缝第十一方法 `save_as(key, path)`；路径留给 UI 层的 `App::prompt_for_new_path` | D 类收窄清单 3 → 2（会话恢复 / 脏确认 + 三个宿主事件）；工作台侧命令监听未接（B 类） |

`mount` 为什么必须存在：`DockArea` 注册要 `PanelHandle`，而把 `Entity<EditorView>` 包成 handle 需要面板具体类型，工作台按门禁 ② 之四认不得；八方法里的 `panel()` 只能给内容元素，挂不出真 tab。

**B 类余下（§4 第 1 条的一半已答）**：`HistoryView` 与三个命令监听仍无对应物；面板挂载这一跳已通（`cargo check -p rds-app --tests` exit 0，`cargo test -p rds-app` 61 条全绿、`cargo test -p rds-workbench --lib` 234 全绿），缺的是调用方（D 类切换 `show_document` / `restore_sessions`）。

**未决（原第 2 条作废，换成真问题）**：`editor_exec_real.rs` 这类"真库执行回归"在新栈里归谁——① 新执行通道落地后改写成走 `EditorGateway` + 新结果通道（保覆盖，成本高）；② 随旧 crate 一起退役，真库覆盖记入 M7 待补清单（成本低，覆盖缺口要写进台账）。

## 4. 仍未决（写进台账，不在这里猜）

1. **B 类的替代物**：`HistoryView`（右栏历史面板）与 `commands::{OpenDocument,CloseDocument,SaveDocumentAs}` 的监听落在新 `editor_ui` 还是 app 装配层，需要一次单独设计（牵涉 dock 与全局键位，M5-4 有重叠）。
2. **执行常量归属**：`SEGMENT_ROWS` / `RunOptions` / `ExecTarget` 等目前在旧 crate 的 `execution` 模块；b3 前要定「迁 `rds-editor-model` 常量」还是「由 adapter 转出为 workbench 可用形态」——前者改冻结面，后者多一层翻译。
3. **未保存拦截**：`Shared::project_ui` 的只读/未保存判定当前读 `EditorShared` 的在途状态；A 类替换时必须先给 `EditorGateway` 补一个「未保存文档清单」读口（本轮未加，避免空接口）。
4. **内核重启**（第二批新增）：`KernelPort::restart` 现有落法是"如实拒绝"；要么接受本版不提供重启（UI 明示），要么把会话注册表与 M7 内核通道一起做——需要拍板。
5. **编辑器私有历史**（第二批新增）：`HistoryPort::record` 目前写进引擎执行历史（0 ms / 成功）。若产品要求"编辑器历史不污染执行历史"，需要另起一份持久化（会变成两套历史，需明确取舍）。
6. **环境管理面**（第二批新增）：旧 `editor_env` 的 create/update/delete modal 在新契约里没有位置；是挪到设置面板（应给哪张表/哪个 crate），还是随 M6 一起退役。

## 5. 本轮验证

- （b1）`cargo check -p rds-workbench --offline -j 1`：通过（`rds-workbench` 重编译，无新增告警）；`cargo test -p rds-workbench --lib --offline -j 1 editor_seam`：6 passed。
- （b2）`cargo test -p rds-app -j 1 --offline`：9 + 15 + 6 + 6 passed；`cargo test -p rds-workbench --lib --offline -j 1`：234 passed。
- （b3 C 类第一批）`cargo test -p rds-app -j 1 --offline`：**9 + 16 + 6 + 9 + 6 passed**（新增 `editor_ports` 套 9 条）；`cargo test -p rds-editor-services -j 1 --offline -- --test-threads=1`：**191 passed / 22 套**；反证：`dialect_of` 兜底改成 `Some("ansi")` → 方言那条单红，还原后 9 passed。
- （b3 C 类第二批）`cargo test -p rds-app -j 1 --offline`：**9 + 16 + 6 + 17 + 6 passed**（`editor_ports` 9 → 17）；反证：去掉 `filter(|spec| spec.ready)` → 内核那条单红（16 / 1 failed），还原后 17 passed。
- （b3 B 类前置）`cargo check -p rds-app --tests --offline -j 1`：**exit 0**；`cargo test -p rds-app -j 1 --offline`：**9 + 16 + 7 + 1 + 22 + 6 passed / 0 failed**（61 条；gateway 6 → 7，新增真 Dock 挂载一条）；`cargo test -p rds-workbench --lib -j 1 --offline`：**234 passed / 0 failed**。首轮该电池红在 `layout(Center).is_none()`——`DockArea::new` 起中央树即存在，`layout()` 答的是"树在不在"，改用 `is_empty(Center, cx)`（答"有没有可见面板"）后绿；这条红也顺便证明了断言能区分挂载前后。测试前有四次 `cargo test` 卡在 rustc mmap（`os error 1455` / `memory allocation failed`，宿主 commit 29.6/31.8 GB 上限那段、页面文件固定 16 GB），并行会话释放后恢复。
- （b3 D 前置）`cargo test -p rds-app -j 1 --offline`：**9 + 18 + 8 + 1 + 22 + 6 passed / 0 failed**（64 条；adapter 16 → 18、gateway 7 → 8）；`cargo test -p rds-workbench --lib -j 1 --offline`：**234 passed**；gates 8/8（156 文件）。新增断言：适配器「带连接的文件打开落到 `SessionBind(Connection, Dock)`」「不带连接仍是只读绑定」；gateway「同路径二次打开报 `activated`、只有一份文档」。
- （b3 D 前置二）`cargo test -p rds-editor-ui -j 1 --offline`：**159 passed / 0 failed**（15 套；`panel_view` 6 → 7，新用例在**首帧之前**定位，同时断言"光标落第 200 行"与"`visible_row_range` 含 200"）；`cargo test -p rds-app -j 1 --offline`：**9 + 18 + 9 + 1 + 22 + 6 passed / 0 failed**（65 条；gateway 8 → 9）；`cargo test -p rds-editor-model`：192；`cargo test -p rds-editor-runtime`：53；`cargo test -p rds-editor-services -- --test-threads=1`：191 / 22 套；`cargo test -p rds-workbench --lib`：**234 passed**。
- （b3 D 前置三）`cargo check -p rds-app --tests --offline -j 1` → exit 0；`cargo test -p rds-app --offline -j 1` → **9 + 20 + 10 + 1 + 22 + 6 passed / 0 failed**（68 条；adapter 18 → 20、gateway 9 → 10）；`cargo test -p rds-workbench --lib` → **234 passed**。adapter 两条：写出去的就是当前文本 + 标题/路径跟着换且身份不变 + `.md` 换 markdown 规格 / 只读文档被拒且**不落盘**；gateway 一条：追加后再另存，`FilePort.write` 收到的字节 = 当前文本、`documents()` 仍一份、标题换新名、脏标 false、未知钥匙报"面板"。
- 环境坑（记下别再重排）：services 的 `backend_process` 套依赖能起 `cmd`。本会话 `PATH` 曾周期性丢掉 `System32`，表现为 `cancel_stops_the_in_flight_request_and_queued_runs_are_not_faked` 固定在「已经在跑的必须受理」处红（前端一启动就"启动失败"、登记随即摘掉，600 ms 后 `cancel` 找不到）。把 `C:\Windows\System32` 补回 `PATH` 后 `cargo test -p rds-editor-services -- --test-threads=1` 回到 **191 passed / 22 套**。这条红与代码无关，不能当回归处理。
- `pwsh -NoProfile -File tools/editor-gates.ps1`：8/8 PASS（b1/b2/C 类时为 155 文件；B 类前置新增 `dock.rs` 后 **156 文件**，同样 8/8）。
