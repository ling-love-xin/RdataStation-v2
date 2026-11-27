# 编辑器模块最优设计（目标态）

> 状态：目标态设计（greenfield），2026-11-28。与 `editor-redesign-2026-11.md` 的关系：那份是「从现状迁到目标态」的路径与能力矩阵；本文是**目标态本身**，不受现有 67.5k 行的结构约束。
> 口径：现状引用均标注实测落点；预算是估算区间，不是承诺。

## 0 需求前提

| 需求 | 含义 | 设计上的硬约束 |
|---|---|---|
| 通用模式 | 对齐 Zed：支持多种编辑器语言、可执行 Python 等 | `Lang` 开放注册；`Process` 后端；LSP 全能力（hover/inlay/rename/符号/签名/code action） |
| SQL 模式 | 对齐 DBeaver：面向 SQL 分析 | 方言感知；`Connection` 后端；结果网格 + 工具栏 + 右键 + 多结果集 |
| 分析模式 | 对齐 Jupyter 笔记 | `Cells` 结构；逐单元语言与执行源；富输出；内核会话 |
| 列编辑 / 光标动画 / inlay | 明确要求 | 选择层由内核提供（`vendor/gpui-base/src/input/base/state.rs:2854`），编辑语义与动画由本模块实现 |
| 版本对比 | 只读双侧，不做 merge | `Presentation::Diff`，输入是两份文本 + 行映射（对齐 `analytics_resource::dialogs::version_diff` 的 `VersionDiffSeed`） |
| 结果集 | 独立产品面 | `result_panel` 保持独立 crate，editor 只实现宿主 adapter |

## 1 一句话与五条不变量

**编辑器只拥有「一份文档 + 一次执行 + 一个呈现位」，其余全部经契约注入。**

五条不变量（每条都对应一个具体病灶，违反即设计错误）：

1. **运行时没有「模式」**。模式只存在于测试夹具与验收表；运行时只有 `DocSpec`。
2. **跨子系统接口只定义在一处**（`editor-model::contracts`），实现分居 `runtime` / `services`。
3. **状态有唯一所有者**，面板只持 `DocumentId` + 视图状态，不持文档内容、不持执行状态。
4. **执行只统一「计划与回执」，绝不统一「结果形态」**。
5. **UI 不判断能力，只读 spec 与 capability**；工具栏/菜单项是否出现，由声明式谓词算，不写 `if mode`。

## 2 信息架构

```
            ┌──────────────── app（装配 + feature 切换 + 注入实现）────────────────┐
            │                                                                     │
     editor-ui ──────────────────┐                        editor-runtime ────────┤
     (GPUI 视图)                  │                        (执行 orchestrator)    │
            │                     ▼                              │               │
            │            editor-model（无 GPUI）◄─────────────────┘               │
            │        spec / contracts / lang registry /                             │
            │        cell / fold / indent / command / selection                     │
            │                     ▲                                                 │
            └─────────────────────┼─────────────────────── editor-services ────────┘
                                  │            (DB 元数据 / LSP 进程 / 文件对话框 /
                                  │             环境探测 / 内核 / 补全数据源)
                                  ▼
                            result_panel（独立产品面，自带 host trait）
```

依赖方向（编译期可用 `cargo-deny` 或 build script 断言）：

- `editor-model` → 仅标准库 + `serde` + `lsp-types`（`lsp-types` 只用于 DTO，不引客户端）
- `editor-ui` → `editor-model` + `gpui-kit`；**不依赖 `editor-runtime`、不依赖任何 DB/内核 crate**
- `editor-runtime` → `editor-model`；不依赖 GPUI、不依赖 DB 驱动
- `editor-services` → `editor-model`（只实现 contracts）；反向不成立
- `app` → 全部，负责注入

**为什么不是其它切法**（论证，不是偏好）：

| 方案 | 结果 | 否决理由 |
|---|---|---|
| 单 crate | 与现状同构 | 67.5k 行 + 23 直接依赖；改一行触发全量重编（`ports/mod.rs:1-10` 记录了当初为编译时间下沉，结果 editor 反而更大） |
| 两 crate（core + ui） | 执行与 UI 仍耦合 | `Process` 后端要 tokio 与进程管理，UI crate 不该背 |
| 五 crate（再拆 notebook / lsp / exec） | 契约分散 | 跨 crate 接口会各写一份 DTO，等于把「第二真相」制度化 |
| **按模式分三 crate** | 三份 UI 代码 | 直接违反不变量 1，且 General 会演化成超集吞掉另外两个 |

## 3 文档模型

```rust
// editor-model::spec —— 四个正交轴
pub struct DocSpec {
    shape: Shape,              // Single | Cells
    lang: LangId,              // 开放注册；内置 plain / sql(dialect) / python
    bind: Bind,                // None | Connection | Kernel | Process
    presentation: Presentation // None | Dock | Inline | File | Diff
}
```

字段私有，只有构造器（非法组合在类型层面不可构造）：

```rust
DocSpec::general(lang)          // Single + lang + None + None
DocSpec::sql(conn, dialect)     // Single + sql + Connection + Dock
DocSpec::script(lang)           // Single + lang + Process + Dock
DocSpec::analysis(defaults)     // Cells + 每单元 CellSpec + Inline
```

`Presentation` 与 `Bind` 的合法组合由构造器钉死：`Connection → Dock|File`、`Kernel → Inline`、`Process → Dock|File`、`None → None`。`Diff` 只允许 `Bind::None + Shape::Single`。

**单元级**：

```rust
pub struct CellSpec { lang: LangId, bind_override: Option<Bind> }  // None = 继承会话
```

文档层不存执行绑定——绑定只在单元上（现状反例：`core/model.rs:217` 给 Analysis 整份文档 `connection_binding: true`，导致 `:233 talks_to_database()` 对整份文档说谎）。

**文档与选择**：

```rust
pub struct Doc { id: DocumentId, path: Option<PathBuf>, encoding, newline, rev: u64 }
        // 内容不在这里：内容在内核 EditorState，Doc 只做身份与元数据
```

`Doc` 只做身份/元数据，内容归内核（`gpui-base` 的 `EditorState`）。这条避免「两份文本真相」。

**持久化**：`.rdsnote` 沿用单元级 schema（`id / language / execution_source / body`，见 `crates/editor/src/notebook/cell.rs:20`），不存输出与运行状态；会话层面单独存「打开列表 + 光标 + 布局」，与文档内容解耦。

## 4 状态所有权

| 状态 | 所有者 | 生命周期 | 跨线程 |
|---|---|---|---|
| 文档内容 / 撤销栈 / 选择 | 内核 `EditorState`（每文档一个） | 文档打开期间 | 否（UI 线程） |
| `Doc` 元数据（路径 / 编码 / 换行 / rev / dirty） | `DocumentStore`（应用级唯一真相） | 应用级 | 否 |
| 视图状态（滚动 / 折叠展开 / 书签 / 面板尺寸） | `PanelState`（每面板） | 面板存活期间 | 否 |
| 执行会话（绑定、队列、进行中句柄） | `SessionStore`（每文档一条） | 文档打开期间 | 句柄含 `cancel` 可跨线程 |
| 弹层（补全 / hover / 签名 / 菜单） | `Ephemeral`（每面板，可丢弃） | 一次交互 | 否 |
| 连接 / 内核进程 / LSP 进程 | `services`（应用级池化） | 应用级（引用计数） | 是 |

规则两条：① 面板不持文档内容与执行状态；② 只有一个 `DocumentStore`，面板拿 `DocumentId` 去取。现状反例：`view/host/mod.rs:277-500` 有 76 个 `pub(crate)` 字段，正是「面板持一切」的结果。

## 5 执行子系统

```rust
pub trait ExecBackend: Send + Sync {
    fn capabilities(&self) -> BackendCaps; // 可取消 / 可流式 / 可事务 / 有富输出
    fn plan(&self, req: ExecRequest) -> Result<ExecPlan, ExecError>;
    fn run(&self, plan: ExecPlan) -> ExecHandle;
}

pub struct ExecHandle { pub events: Receiver<ExecEvent>, cancel: CancelToken }
pub enum ResultKind { Table, RichOutput, Stream }
```

四种后端：

| 后端 | 语义 | `ResultKind` | 取消语义 |
|---|---|---|---|
| `None` | 不执行 | — | — |
| `Connection` | SQL over 连接，可事务 | `Table` | 向驱动发 cancel；无响应则丢弃连接 |
| `Kernel` | Jupyter 协议，有状态 | `RichOutput` | `interrupt`；平台不支持时显式降级为「重启内核」并提示 |
| `Process` | 一次性进程，stdout 流 | `Stream` | 杀进程树（Windows 用 Job Object） |

编排器规则：

1. **每文档一条队列**（保序），全局并发上限 = 连接/内核池容量。
2. **首批即渲染**：`Table` 先出前 N 行再续流，`Stream` 逐块追加。
3. **取消是句柄能力，不是文档能力**：`ExecHandle::cancel` 与 UI 生命周期解耦（面板关掉不杀进程，由会话决定）。
4. **错误是一条事件**，不是异常路径分支；UI 只渲染，不判断。

禁止：把 `Process` 结果塞进网格；把内核输出转成 `Table`；引入「统一 Result」类型。

## 6 呈现子系统

`Presentation × ResultKind` 决定 sink，矩阵非法组合由构造器排除：

| | Table | RichOutput | Stream |
|---|---|---|---|
| `Dock` | 结果网格（`result_panel`） | 富输出面板 | 终端式输出面板 |
| `Inline` | —（不允许） | 单元内联富输出 | 单元内联 stdout |
| `File` | 导出 CSV/文件 | 导出媒体 | 导出日志 |
| `Diff` | 只读双侧对比 | — | — |

`Diff` 的输入契约：`{ left: TextRef, right: TextRef, hunks: Vec<Hunk> }`——现有 `VersionDiffSeed`（`analytics_resource/src/dialogs/version_diff.rs`）已产出 unified patch，映射到 `hunks` 即可。editor 只渲染，不编辑、不合并。

结果面板的宿主责任归 `result_panel` 自己（它自带的 host trait），editor 侧只留 adapter（目标 ≤ 300 行）。现状 3,634 行的 `view/host/results/` 桥接不该存在。

## 7 语言子系统

```rust
pub struct LangProfile {
    pub id: LangId,                     // "plain" / "sql" / "python" / ...
    pub highlight: HighlightPlan,       // 自研词法 或 语法树
    pub indent: IndentRules,
    pub completion: Vec<CompletionSource>, // LSP / 内置
    pub lsp: Option<LspLaunch>,         // 命令 / 根目录探测 / 初始化参数
    pub runnables: Vec<RunCandidate>,   // Process 后端：这个文档能怎么跑
    pub comment: CommentSyntax,
    pub fold: FoldPlan,
}
```

**provider 链**：`LSP provider → 内置 provider → 无`，UI 按 `ServerCapabilities` 决定菜单项是否存在，不按语言名硬编码（现状反例：`sql_hover.rs` / `sql_definition.rs` / `sql_code_action.rs` 把语言名当能力）。

**LSP 会话复用**：一个 server 进程服务多份文档，事件按 `uri` 认领（现状 `lsp/host.rs:21-25 drain_for` 已有此设计，直接继承）。

**inlay hint**：请求侧通用（`textDocument/inlayHint` + 变更时重取）；渲染侧内核无槽位（`InlayHint` 在 `vendor/gpui-base` 全文 0 匹配），虚文本载体是 `display_map` 的 `InlineFragment`（`pub(crate)`，`display_map/mod.rs:12`）。两条路：patch vendor 暴露插入点，或走 decoration 层。**这是本设计唯一需要动 vendor 的地方，必须单独立项评估。**

## 8 命令与工具栏

```rust
pub struct CommandSpec {
    pub id: CommandId,
    pub title: &'static str,
    pub when: fn(&SpecView, &UiState) -> bool,  // 谓词，纯函数
    pub action: ActionRef,
}
```

- 工具栏、右键菜单、命令面板全部由 `CommandSpec` 列表**声明式**生成；UI 不得自己攒按钮。
- 谓词只看 `SpecView`（spec 派生出的可用字段）与 `UiState`（只读/选中/有结果），不看模式标签。
- 快捷键绑定挂在 `CommandId` 上，与呈现位置解耦（同一命令可同时出现在工具栏、菜单、键位）。

这条是对现状的直接替换：`support/toolbar.rs`(860) + `view/host/toolbar/`(1,520) 若按此重写，应该是「一张表 + 一个渲染器」。

## 9 线程与异步边界

- UI 线程（GPUI）：只做渲染与状态转移；`view` 层 `block_on` 必须为 0（现状已达标，保持为门禁）。
- I/O（tokio）：连接、LSP、内核、进程，全部在后台；结果经 `mpsc` 回灌 UI（`cx.spawn`）。
- 取消：`CancelToken` 跨线程；UI 不做等待，只改状态位。
- 大结果集：生产端分块，消费端按帧预算取用，避免单帧渲染阻塞。

## 10 测试与门禁（五层，全部可自证，不需 GUI）

| 层 | 方式 | 目标 |
|---|---|---|
| L1 纯逻辑 | `editor-model` 单测（无 GPUI、无 tokio） | 全套 < 1s；spec 构造器 × 非法组合 × 折叠候选 × 缩进 × 命令谓词 |
| L2 执行 | `FakeBackend` 驱动编排器 | 队列保序、并发上限、取消、超时、错误事件、首批渲染 |
| L3 视图 | headless 窗口渲染断言（`gpui-kit` 的 `test-support`） | 面板结构、工具栏项集合（由谓词算出）、inlay 位置、Diff 行映射 |
| L4 契约 | 跨 crate 的 DTO 一致性 | `contracts` 定义与实现方签名对齐（编译期即验） |
| L5 门禁 | CI 脚本 | ① `view` 层 `EditorMode::` 为 0；② 依赖方向断言；③ 禁止 `block_on`；④ 禁止硬编码颜色（主题 token 检查）；⑤ `unwrap/expect` 白名单 |

现状可继承的纪律：0 unsafe、0 TODO、生产代码 `panic!` 为 0、`unwrap/expect` 19 处（审计实测）。新模块把这些写成门禁而不是靠自觉。

## 11 反模式清单

1. 面板持有文档内容或执行状态（god object）。
2. `pub(crate)` 字段跨域直接读写（现状 76 字段即此）。
3. 转发壳 crate / 兼容 `pub use` 层（现状 8 个 6 行壳文件 + `lib.rs:130-141`）。
4. 「统一 Result」抽象。
5. 按模式分支的 UI（`if mode == Analysis`）。
6. 文档级声明执行绑定。
7. UI 线程阻塞等待 I/O。
8. 工具栏手搓按钮、菜单手搓项（不经 `CommandSpec`）。
9. 把「通用模式」做成超集。
10. 在 `model` 里引 GPUI。

## 12 规模

| crate | 生产 | 含测试（估算） |
|---|---|---|
| `editor-model` | 7–8k | 10–12k |
| `editor-ui` | 13–15k | 18–21k |
| `editor-runtime` | 6–7k | 9–11k |
| `editor-services` | 4–5k | 5–6k |
| 合计 | 30–35k | **42–50k** |

对比现状 67.5k（+ `result_panel` 44.5k）。压缩来源：去掉四层转发（3.6k）、去掉兼容壳与 re-export、工具栏/菜单声明式化、面板 chrome 单一实现、结果宿主责任回归 `result_panel`。

## 13 三预设验收基准

| 预设 | 基准 | 验收要点（可断言） |
|---|---|---|
| `general` | Zed | 任意 `LangId` 可注册；LSP 能力按 capabilities 出菜单；`Process` 可跑脚本并流式出输出 |
| `sql` | DBeaver | 方言高亮；连接绑定；结果网格工具栏/右键/多结果集；执行计划；导出 |
| `analysis` | Jupyter | 单元序列；逐单元语言与执行源；富输出；`.ipynb` 进出；中断语义显式 |

## 14 与迁移方案的关系

本文是目标态，`editor-redesign-2026-11.md` 的 §5 是从现状走到这里的路径（M0–M6）。两者共享同一套 spec 与后端定义——**差异只在路径，不在终点**。若按本文从零写，M0–M2 的产出应与迁移路径的 M0–M2 一致；若不一致，说明目标态本身需要修订。
