# 编辑器 model 层契约冻结（M1 完成时点）

> 冻结日：2026-11-28（分支 `feat/editor-refactor`，M1-10 完成即生效）
> 适用范围：`crates/editor/model`（crate `rds-editor-model`）的**公开 API 与外部键**
> 依据：[`editor-design-optimal-2026-11.md`](editor-design-optimal-2026-11.md) §10.2、[`editor-dev-plan-2026-11.md`](editor-dev-plan-2026-11.md) §2「契约冻结点」

## 1 为什么冻结

model 是四个编译单元里唯一被另外三个依赖的一层。它的签名一旦在 M2–M4 期间随手漂移，
下游三个 crate 会同时返工，而 `cargo check -p rds-editor-model` 永远是绿的——问题要到
M5 接线才暴露。所以把"公开面"钉成一份清单 + 一组编译级断言：

- 断言在 `crates/editor/model/tests/public_surface.rs`（14 条）：改名、改签名的第一现场就红；
- 本文是"人读的口径"：看到这里没有的东西，就不要在 M2–M4 里假设它存在。

## 2 冻结规则

1. **只许新增**：M2–M4 期间可以往 model 加新类型、新方法、新常量；不许改已有名字、
   改参数顺序、把 `const fn` 变成返回 `Result`、把 `Copy` 类型变成非 `Copy`。
2. **外部键必须稳定**：命令 id、预设持久化键、`.rdsnote` 的 `version` 与字段名、语言 id
   是配置 / 老文件 / 日志 / 测试共用的键，改名等于让历史数据读不回来。
3. **需要改冻结面时**：回 M1，改代码 + 改 `public_surface.rs` + 改本文，三个改动同一个
   commit，并重跑全量（`cargo test -p rds-editor-model` + 八条门禁）。
4. **不冻结的东西**：`services` / `runtime` / `ui` 的公开面尚未存在；M2 起它们的形状由
   各自 crate 内的 `// 责任:` 头与测试决定，不再回到本文。

## 3 冻结面清单（按模块）

| 文件（行） | 责任 | 冻结的公开面 | 关键不变量 |
|---|---|---|---|
| `lib.rs`(23) | crate 根，只声明模块 | 无 `pub use`（门禁 ⑥ 强制） | 模块路径即 API 路径：`rds_editor_model::<module>::<item>` |
| `ids.rs`(105) | 本层 id 类型 | `PanelId`/`ConnRef`/`KernelRef`/`LangId`/`CommandId`（`LangId`/`CommandId` 为 `&'static str`，`const fn new`）；`DocumentId` 由 `rds-ids` re-export | id 不等于展示名；`LangId::new` 只接受已注册静态语言名 |
| `doc.rs`(126) | 单文档元数据 | `Doc::new(id, path)`、`id/path/encoding/newline/rev/saved_rev/is_dirty/touch/mark_saved/set_*`；`Encoding{Utf8,Utf8Bom,Gbk}`、`Newline{Lf,Crlf}` + `label()` | **不持正文**：脏判据是 `rev != saved_rev`，没有手工 `dirty` 标志位 |
| `store.rs`(171) | 文档集合与激活位 | `DocumentStore::{new,len,is_empty,docs,active_id,active,contains,get,get_mut,open,new_untitled,close,activate,touch,mark_saved,save_as}`、`OpenOutcome`、`StoreError` | 同 id `open` 只激活不覆盖；`close` 后激活位顺延；未知 id 返回 `StoreError` 而不是 `Option` |
| `spec/mod.rs`(79) | 文档规格 | `Shape{Single,Cells}`、`DocSpec::{single,cells}`（**都 `const fn`、不返回 `Result`**） | 规格是构造期数据，不是运行期开关 |
| `spec/preset.rs`(73) | 三份预设 | 模块级常量 `GENERAL`（key `text`）/`SQL`（key `sql`）/`ANALYSIS`（key `analysis`）（`ALL` 顺序 = 菜单顺序）、`by_key`（未命中 `None`） | 预设只答"新建时长什么样、叫什么名"；**不从预设反推运行期能力** |
| `session.rs`(274) | 会话执行绑定 | `RunSpec`、`ExecTarget::{Connection,Kernel,Process}` + `backend()`、`Presentation`、`ResultShape`、`BackendKind`、`BindError`、`SessionBind::{new,default,readonly,diff,with_exec,clear_exec,exec,presentation,backend,is_runnable}` | 非法「执行能力 × 呈现位」在 `new`/`with_exec` 就 `Err`；文档级不存执行绑定 |
| `cell.rs`(315) | `.rdsnote` 数据形状 | `CellSpec`/`Cell`/`ExecSourceFile`/`CellFile`/`NoteSessionFile`/`NotebookFile`/`NOTEBOOK_VERSION=2`/`NoteError`/`parse()`/`CellFile::into_cell(resolve)` | v1 文件读盘必须能升级；`Process` 覆盖**不许落盘**；会话缺省 id = `"default"` |
| `text.rs`(214) | 行几何 | `LineCol`、`TextRange`、`LineIndex::{new,line_count,line_start,line_content,offset_to_line_col(text,offset),line_col_to_offset,line_of}`、`columnar_ranges(index,text,from,to)`、`normalize` | 空文本仍是一行；列按**字符**计；列编辑每行一段、短行不 panic |
| `fold.rs`(457) | 折叠计划 | `FoldSpan`、`FoldPlan`（四档 `NONE/INDENT/CODE/SQL`）、`SQL_BLOCKS`、`spans(text,plan)` | model 不依赖 `engine` 的 sqlglot：自带最小扫描器；`>1MB` 不扫 |
| `indent.rs`(141) | 缩进规则 | `IndentRules::{new,spaces_2,tabs,tab_size,hard_tabs,unit,detect,convert}`、`trim_trailing_whitespace` | `detect()` 是 VSCode 启发式；`convert()` 不碰行首之外的空白 |
| `lang/mod.rs`(186) | 语言剖面 | `LspPolicy{Off,On{launch,autostart}}`、`LspLaunch`/`LspFallback`、`HighlightPlan`、`CompletionSource`、`RunCandidate`(+`FILE_PLACEHOLDER`)、`CommentSyntax` 常量、`LangProfile` + `completion_chain`/`runs_as_process` | **`Off` 是正常策略**（不装服务也能编辑）；`completion_chain()` 在 `Off` 时剔除 LSP 源 |
| `lang/registry.rs`(175) | 内置语言表 | `PLAIN/SQL/PYTHON/MARKDOWN` 常量、`SQL_EXTENSIONS`/`PYTHON`/`MARKDOWN`/`PLAIN` 扩展名表、`BUILTINS`、`JEDI`、`PYTHON_RUN`、`LangRegistry::{all,get,resolve,by_extension,by_path}` | `resolve` 大小写不敏感且**不兜底**；`by_path` 取最后一段再取最后一个点之后 |
| `lang/quick_open.rs`(357) | Quick Open 纯逻辑 | `QuickMode`、`Query::{parse,mode,needle,is_empty,is_active}`、`Tier`、`Rank`、`Candidate`、`Hit`、`Results`、`match_span`、`rank_candidate`、`rank_candidates`、`apply_mode` | 排序是**全序**（同输入同输出）；高亮只按 `title` 算；单字符不搜别名 |
| `command.rs`(361) | 命令注册表 | `Place`、`ActionRef`、`SpecView`、`UiState`、`CommandSpec`（`id/title/when/action/places` + `enabled`/`in_place`）、`by_id`、`placed`、18 条命令 | 命令层**只有谓词**没有实现：`enabled` 返回 `bool`，不做动作 |
| `edit.rs`(142) | 注释切换 | `CommentEdit`、`toggle_line_comment(syntax,text,selection)` | 光标所在行即可切换，**不要求选区**（VSCode/DataGrip 口径） |
| `result.rs`(424) | 结果形态 | `ResultKind`、`CellValue`、`Column`、`TableData`、`Stream`/`StreamChunk`、`RichData`/`RichOutput`、`Outcome`、`Envelope`、`TableShapeError` | `TableData::new` 校验行宽；`Outcome` 可序列化，`Envelope` **不参与序列化**（运行期中转，落盘只有 `Outcome`） |
| `limits.rs`(121) | 文件档位 | `LARGE_FILE_BYTES=50MiB`、`HUGE_FILE_BYTES=200MiB`、`FileTier::{for_size,label,read_only,needs_notice,plan}`、`CapabilityPlan`(+`NONE`) | 边界含下界；大文件只降能力，**提示卡只给超大文件**；超大文件只读 |
| `diff.rs`(249) | 行级差异 | `DiffInput::new(title,left_label,right_label,left,right)` + `lines`、`DiffLineKind`、`DiffLine`(+`is_change`)、`Hunk`、`diff_lines(left,right)`、`hunks(lines,context)` | 是否相同**按行**判（末尾换行不算差异）；LCS 超预算退化整段替换 |
| `contract/mod.rs`(81) | 契约公共件 | `ContractError{message,retryable}` + `new/retryable/message/is_retryable`、`BoxFuture<'a,T>` | model 不引 `futures`/`tokio`：`BoxFuture` 用 std `Future` |
| `contract/exec.rs`(212) | 执行边界 | `ExecRequest`/`ExecPlan`/`ExecHandle`/`ExecEvent`、`trait ExecBackend`、`trait ExecService` | trait 只写形状不写实现；`Finished` 是唯一终态（成败/取消由 `Envelope` 区分） |
| `contract/lsp.rs`(288) | 语言服务边界 | `LspPosition`、`ServerCaps`、`LspStatus`、`LspSession`、`CompletionKind`/`CompletionItem`/`CompletionList`、`HoverInfo`、`Signature`/`SignatureHelp`、`DefinitionTarget`、`trait LspService` | 位置一律 0 基；服务端不持文档内容（客户端每次交当前文本）；`Off` 时返回"没有能力"而非 `Err` |
| `contract/svc.rs`(228) | 宿主能力端口 | `ConnectionInfo`/`ConnectionPort`、`TableInfo`/`ColumnInfo`/`MetadataPort`、`FilePort`、`EnvInfo`/`EnvPort`、`KernelInfo`/`KernelPort`、`HistoryEntry`/`HistoryPort`（**M7 F-8a 起 5 方法**：`recent`/`record` + `page`/`remove`/`clear`）、`ProjectPort` | 渲染路径只读方法不落盘；路径用 `String`（不在 model 里解析 `Path`） |
| `history.rs`(242) | 历史列表项的形状与文案（**M7 F-8a 新增**） | `HistoryItem`（14 字段）+ `meta()`（第二行唯一拼接口）、`HistoryQuery`（三条件 + `with_keyword`/`is_empty`）、`preview_text`/`duration_text`/`rows_text`/`source_text`/`driver_text`/`sources_text`/`thousands`、`revision()`/`bump()`（进程内 `AtomicU64`） | 文案字段在 model 定型、UI 不再拼串；关键词 trim 空 = "没填"；版本号跟着历史文件（全局一份、多宿主共享），不跟着某个面板 |
| `readonly.rs`(134) | 文档只读锁判据（**M7-1a 新增**） | `LockCause{Project,TooLarge,ViewOnly,Connection}` + `text()`、`ReadOnly`（四维快照 + `NONE` / `from_tier` / `with_project` / `with_view_only` / `with_connection`）、`locked` / `can_edit` / `first` / `status_text` | **四维独立**：项目锁不折进文档只读位（折进去就分不清"是项目锁"还是"这份本来就只能看"，解锁后无法如实还原）；只报第一条，**项目优先**（用户能自己解开的那条）；超大文件的原因交给状态栏档位段，徽标只写"只读" |

## 4 校验方式

```powershell
cargo test -p rds-editor-model -j 1 -- --test-threads=1   # 245 passed / 0 failed，各套合计 0.2s
pwsh -NoProfile -File tools/editor-gates.ps1              # 8/8 PASS
```

`public_surface.rs` 覆盖的取值级冻结：三份预设的 key / 形状 / 短标签 / 默认文件名；
18 条命令 id 与"至少出现在一个位置"；会话绑定九格矩阵中的合法与非法各两例；
`NOTEBOOK_VERSION=2` 与缺省 session id；`LspStatus::Off.label()="未启用"`；
`FileTier` 三档边界与提示/只读口径；`DiffInput` 五字段与"一行删一行增"；`Quick Open`
从 ui 侧可用的最小调用链；`LspPolicy::Off` 不会自己拉进程；`HistoryItem` 14 字段构型与
`meta()` 段序、`HistoryQuery` 关键词 trim、`HistoryPort` 五方法可引用、版本号单调（F-8a 漏掉的
冻结点断言在本刀补上，13 → 14 条）。

## 5 事后追认的偏离（进入冻结面与设计稿的差异）

| 差异 | 现状 | 设计稿原文 |
|---|---|---|
| `Envelope` 不序列化、改持 `DocumentId` | 运行期中转，落盘只留 `Outcome` | 原按"可序列化结果信封"写 |
| `ExecTarget::backend()` | 新增 `const fn`，契约分流用 | 原只在 `SessionBind` 上有 `backend` |
| `Edit` 从 `text.rs` 拆出 | `edit.rs`(142) 单独负责注释切换 | 原写在 `text.rs` 预算内 |
| `contract/svc.rs` 预算 | 实际 157 行（预算 420） | 预算按 22 个旧 trait 平铺估算，收敛后大幅缩水 |
| `lang/quick_open.rs` | 357 行（预算 300） | 预算 300 |
| `ExecBackend::run` 增加 `sink: ChunkSink` 参数（**M3-3 追认偏离第 6 条**） | `ChunkSink = Arc<dyn Fn(StreamChunk) + Send + Sync>`；后端每产出一段调一次，编排层翻成 `ExecEvent::Chunk`；表格后端不调 | 原签名 `run(request) -> BoxFuture<Envelope>`，`ExecEvent::Chunk` 没有任何来源，进程 / 内核的实时输出无法交付 |
| 七个端口 trait 去掉 `Send + Sync`（**M5-3b-3 追认偏离第 7 条**） | `contract::svc` 的 `ConnectionPort` / `MetadataPort` / `FilePort` / `EnvPort` / `KernelPort` / `HistoryPort` / `ProjectPort` 均为单线程对象；唯一的跨线程门控（连接就绪）已上移到 `app::editor_adapter::run_all` | 冻结时七个 trait 头都带 `Send + Sync`（按「端口可能被后台线程使用」估），与宿主 `Rc`/`RefCell` 及 services 侧 `Rc<dyn …>` 用法矛盾 |
| `HistoryPort` 扩到 5 方法 + 新模块 `history`（**M7 F-8a 追认偏离第 8 条**） | 冻结面只有 `recent(limit)` / `record(entry)` 两条执行路径的窄接口；F-8 加 `page(&HistoryQuery, limit, offset)` / `remove(&str)` / `clear()`，在 `model/src/history.rs` 新增 `HistoryItem`（14 字段，含 `meta()` 唯一拼接口）与 `HistoryQuery`（三条件）、七条文案纯函数、以及进程内 `REVISION: AtomicU64`（`revision()` / `bump()`） | 冻结时按「历史面板是旧 crate 的视图、新栈只需执行路径记一条」估，没给面板留读口；面板要筛选 / 翻页 / 删单条 / 清空，窄接口一条都做不到；刻意**不合成一个** trait 方法（两套读法服务两类读者，合成后执行路径每次都得填三个空条件） |
