# 编辑器模块最优设计（目标态 v3）

> 状态：目标态设计（greenfield），2026-11-28。**允许重构目录与文件结构**——本文不受现有 67.5k 行的组织方式约束。
> 与 `editor-redesign-2026-11.md` 的关系：那份是「从现状迁到目标态」的路径与能力矩阵（65 项）；本文是**目标态本身**，含完整目录/文件结构与现状映射。
> 口径：现状数字为实测（`crates/editor/src` 逐目录计量，2026-11-28）；预算是**文件级上限之和**，不是承诺。

## 0 需求前提与偏差口径

| 需求 | 含义 | 设计上的硬约束 |
|---|---|---|
| 通用模式 | 对齐 Zed：支持多种编辑器语言、可执行 Python 等 | `LangId` 开放注册；`Process` 后端；LSP 全能力（hover / inlay / rename / 符号 / 签名 / code action） |
| SQL 模式 | 对齐 DBeaver：面向 SQL 分析 | 方言感知；`Connection` 后端；结果网格 + 工具栏 + 右键 + 多结果集 |
| 分析模式 | 对齐 Jupyter 笔记 | `Cells` 结构；逐单元语言与执行源；富输出；内核会话 |
| LSP 可关闭 | 语言服务不是前提（对齐 Zed） | `LspPolicy { Off, On { .. } }`；关闭时高亮、缩进、折叠、书签全保留 |
| 默认不执行 | 新建文件是「编辑与查看」，不是「要跑」 | `SessionBind.exec = None` 是默认；执行是显式选执行器的结果 |
| 列编辑 / 光标动画 / inlay | 明确要求 | 选择层由内核提供（`vendor/gpui-base/src/input/base/state.rs:2854/2890`），语义、动画、虚文本渲染由本模块负责 |
| 版本对比 | 只读双侧，不做 merge | `Presentation::Diff`，输入两份文本 + 行映射（对齐 `analytics_resource::dialogs::version_diff` 的 `VersionDiffSeed`） |
| 结果集 | 独立产品面 | `result_panel` 保持独立 crate；editor 只实现宿主 adapter |

**偏差判定口径**（评审时按此判断本文是否偏离你的要求）：

1. 任何「以模式为运行时分支」的写法都是偏差（不变量 1）。
2. 任何「执行器存在文档里」的写法都是偏差（不变量 6）。
3. 任何「没有 LSP 就不可用」的写法都是偏差（不变量 7）。
4. 目录与文件名可以在 M0 调整，但**四 crate 边界与依赖方向不可调**（本文 §2，改了等于换方案）。
5. 行数预算可以超，但**超出的必须是能力实现（视图/后端），不能是转发层或兼容层**。

## 1 一句话与七条不变量

**编辑器只拥有「一份文档 + 一次执行 + 一个呈现位」，其余全部经契约注入。**

1. **运行时没有「模式」**。模式只存在于「创建时的预设」与「验收表」；运行时只有 `DocSpec` + `SessionBind`。
2. **跨子系统接口只定义在一处**（`rds-editor-model::contract`），实现分居 `runtime` / `services`。
3. **状态有唯一所有者**；面板只持 `DocumentId` + 视图状态 + `SessionBind` 的**只读视图**。
4. **执行只统一「计划与回执」，绝不统一「结果形态」**。
5. **UI 不判断能力，只读 spec 与 capability**；菜单项由声明式谓词算，不写 `if mode`。
6. **执行器属于会话，不属于文档**。同一份文档可在「只读 / 进程 / 内核 / 连接」之间切换，文档身份不变；新建默认 `exec = None`。
7. **语言服务是可关闭的能力，不是前提**。无 LSP 时编辑器仍可用，并如实显示「未启用」，不假装就绪。

## 2 信息架构（四 crate）

```
                    ┌────────── app（装配 · 预设构造 · 注入实现 · 键位）──────────┐
                    │                                                          │
         rds-editor-ui ─────────┐                        rds-editor-runtime ────┤
         (GPUI 视图，唯一 UI)     │                        (执行编排，无 GPUI)     │
                    │           ▼                              │               │
                    │   rds-editor-model（无 GPUI / 无 tokio）◄──┘               │
                    │     spec · session · cell · doc · store · lang ·          │
                    │     command · fold · indent · text · result · diff ·      │
                    │     limits · contract（全部跨域 trait）                    │
                    │           ▲                                              │
                    └───────────┼──────────────────── rds-editor-services ──────┘
                                │            (SQL 通道 / LSP 进程 / 内核 / 进程 /
                                │             文件与编码 / 元数据 / 补全数据源)
                                ▼
                          result_panel（独立产品面，自带 host trait）
```

依赖方向（编译期断言，见 §12 L5）：

- `rds-ids` → 标准库（**零依赖**）：`DocumentId` 的唯一定义点；`workbench_shell` / `result_panel` / 编辑器四个 crate 共用同一份文档身份
- `rds-exec-channel` → 标准库（**零依赖**）：`ExecChannel` 三通道枚举的唯一定义点；`workbench_shell`（360 处引用）与编辑器四个 crate 共用
- `rds-editor-model` → `rds-ids` + `rds-exec-channel` + 标准库 + `serde` / `serde_json` + `lsp-types`（仅 DTO，不含客户端）
  （`serde_json` 只用于 `.rdsnote` 的「先看 version 再选形状」分派，见 §10.2 `cell.rs`）
- `rds-editor-ui` → `rds-editor-model` + `gpui-kit`；**不依赖 runtime、不依赖 services、不依赖任何 DB 驱动**
- `rds-editor-runtime` → `rds-editor-model`；不依赖 GPUI、不依赖 DB 驱动
- `rds-editor-services` → `rds-editor-model`（只实现 contract）+ 引擎/驱动 crate
- `app` → 全部，负责装配与注入；`workbench` 只经 `app` 提供的 adapter 触达编辑器

`rds-ids` 为什么独立成一个顶层 crate（而不是放进 model，或让 model 去依赖 `workbench_shell`）：
`DocumentId` 在编辑器之外已有 127 处引用（`result_panel` / `workbench`），而 `workbench_shell` 依赖 gpui-kit ——
若 model 反向依赖它，`model 无 GPUI` 这条不变量当场破产；若在 model 里再定义一份，就是规则 ⑥ 明令禁止的同形 DTO。
零依赖小 crate 是唯一同时满足"单一真相"与"依赖只向下"的落点（3 个测试，编译 &lt; 0.3s）。

`rds-exec-channel` 同理（`ExecChannel` 在 `workbench_shell` 有 360 处引用 / 52 个文件）：
shell 依赖 gpui-kit，不能依赖 `rds-editor-model`；而 §12 L5 的「对外单一入口」断言禁止外部直接 use 编辑器内部模块，
所以在 model 里定义、由 shell 反向引用这条路也走不通。定义搬进零依赖 crate，model 侧只留 `channel.rs` 一行出口，
将来换层也只需改这一处（对应 §10.2 的 `channel.rs` 行）。

**为什么不是其它切法**（论证，非偏好）：

| 方案 | 结果 | 否决理由 |
|---|---|---|
| 单 crate | 与现状同构 | 67.5k 行 + 23 直接依赖；改一行触发全量重编（`ports/mod.rs` 记录当初为编译时间下沉，结果 editor 反而更大） |
| 两 crate（core + ui） | 执行与 UI 仍耦合 | `Process` 后端要 tokio 与进程管理，UI crate 不该背 |
| 五 crate（再拆 notebook / lsp / exec） | 契约分散 | 跨 crate DTO 各写一份，等于把「第二真相」制度化 |
| 按模式分三 crate | 三份 UI 代码 | 直接违反不变量 1，且 General 会演化成超集吞掉另外两个 |
| 保留 `rds-editor` 作 facade | 多一层转发 | 违反不变量 2；**不保留，M5 一次性切走**（§16） |

## 3 文档模型

### 3.1 文档身份只有两轴

```rust
pub struct DocSpec {
    shape: Shape,   // Single | Cells
    lang:  LangId,  // 开放注册；内置 plain / sql(dialect) / python / markdown
}
```

字段私有，只有构造器 `DocSpec::single(lang)`、`DocSpec::cells(default_lang)`。

**执行器不在文档里**。写进文档会让「同一 `.py` 从只读切到进程执行」变成改文档身份，并逼出非法组合（`sql + Kernel`）。

### 3.2 执行器是会话选择

```rust
pub struct SessionBind {
    pub exec: Option<ExecTarget>,    // None = 只读/编辑（默认）
    pub presentation: Presentation,  // None | Dock | Inline | File | Diff
}
pub enum ExecTarget { Connection(ConnRef), Kernel(KernelRef), Process(RunSpec) }
```

默认值（「新建 py 文件不用跑」的实现）：

| 场景 | `DocSpec` | `SessionBind` 默认 |
|---|---|---|
| 新建 / 打开 `.py` | `single(python)` | `exec = None` → 纯编辑查看 |
| 通用模式点「运行」 | 同上 | 用户选执行器 → `Process` 或 `Kernel` |
| 打开 `.sql` | `single(sql(dialect))` | 选连接前 `None`；选后 `Connection` |
| 打开 `.rdsnote` 只读 | `cells(..)` | `exec = None` |
| 进入分析运行 | 同上 | `Kernel`（`presentation = Inline`） |
| 版本对比 | `single(..)` | `exec = None` + `Diff` |

`Presentation` 的合法组合由 `ExecTarget` 决定：`Connection → Dock / File`、`Kernel → Dock / Inline`、`Process → Dock / File`、`None → None / Diff`。非法组合（如 `None + Inline`）在构造 `SessionBind` 时**不可构造**（构造器返回 `Err(SpecError::IllegalPresentation)`）。

执行器是 UI 一等控件（§10.2 `chrome/executor_picker.rs`）：切换执行器不重建文档、不丢撤销栈、不影响 dirty。

### 3.3 单元级

```rust
pub struct CellSpec { pub lang: LangId, pub exec_override: Option<ExecTarget> } // None = 继承会话
```

与现有 `.rdsnote` 的 `execution_source: null` 语义一致（`crates/editor/src/notebook/cell.rs:20`）。文档级不存执行绑定——现状反例：`core/model.rs:217` 给 Analysis 整份文档 `connection_binding: true`，导致 `:233 talks_to_database()` 对整份文档说谎（目标态该 API 不存在）。

### 3.4 文档与内容

```rust
pub struct Doc { id: DocumentId, path: Option<PathBuf>, encoding: Encoding,
                 newline: Newline, rev: u64, dirty: bool }
```

`Doc` 只做身份与元数据（唯一真相在 `DocumentStore`）；内容与撤销栈归内核 `EditorState`。避免「两份文本真相」。

**持久化**：`.rdsnote` 沿用单元级 schema（`id / language / execution_source / body`），不存输出与运行状态；会话层单独存「打开列表 + 光标 + 布局 + 上次执行器选择」，与内容解耦。

## 4 状态所有权

| 状态 | 所有者 | 生命周期 | 跨线程 |
|---|---|---|---|
| 文档内容 / 撤销栈 / 选择 | 内核 `EditorState`（每文档一个） | 文档打开期间 | 否（UI 线程） |
| `Doc` 元数据（路径 / 编码 / 换行 / rev / dirty） | `DocumentStore`（应用级唯一真相，`model/store.rs`） | 应用级 | 否 |
| 视图状态（滚动 / 折叠展开 / 书签 / 面板尺寸） | `PanelState`（每面板，`ui/panel/state.rs`） | 面板存活期间 | 否 |
| 会话绑定（执行器 + 呈现位）、队列、进行中句柄 | `SessionStore`（每文档一条，`runtime/exec`） | 文档打开期间（窗口切回可恢复） | 句柄含 `cancel`，可跨线程 |
| 弹层（补全 / hover / 签名 / 菜单） | `Ephemeral`（每面板，可丢弃） | 一次交互 | 否 |
| 连接 / 内核 / LSP 进程 | `services`（应用级池化，引用计数） | 应用级 | 是 |

两条规则：① 面板不持文档内容与执行状态；② 只有一份 `DocumentStore`，面板拿 `DocumentId` 去取。

现状反例：`view/host/mod.rs:277-500` 有 76 个 `pub(crate)` 字段——「面板持一切」的结果。目标态 `EditorPanel` 的**公开字段为 0**，全部经方法访问。

## 5 执行子系统

```rust
pub trait ExecBackend: Send + Sync {
    fn capabilities(&self) -> BackendCaps;   // 可取消 / 可流式 / 可事务 / 有富输出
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
| `Process` | 一次性进程，stdout 流 | `Stream` | 杀进程树（Windows Job Object） |

`exec = None` 时不存在后端调用——「只读 / 编辑」不是第五种后端，而是**没有后端**。`Process` 默认不启用。

编排器规则：

1. **每文档一条队列**（保序），全局并发上限 = 连接/内核池容量。
2. **首批即渲染**：`Table` 先出前 N 行再续流；`Stream` 逐块追加。
3. **取消是句柄能力，不是文档能力**：面板关掉不杀进程，由会话决定。
4. **错误是一条事件**，不是异常路径分支；UI 只渲染，不判断。

禁止：把 `Process` 结果塞进网格；把内核输出转成 `Table`；引入「统一 Result」类型。

## 6 呈现子系统

`Presentation × ResultKind` 决定 sink；`exec = None` 时只有 `None` 与 `Diff`，不进入本矩阵：

| | Table | RichOutput | Stream |
|---|---|---|---|
| `Dock` | 结果网格（`result_panel`） | 富输出面板 | 终端式输出面板 |
| `Inline` | —（不允许） | 单元内联富输出 | 单元内联 stdout |
| `File` | 导出 CSV/XLSX/Parquet | 导出媒体 | 导出日志 |
| `Diff` | 只读双侧对比 | — | — |

`Diff` 输入契约：`{ left: TextRef, right: TextRef, hunks: Vec<Hunk> }`——现有 `VersionDiffSeed` 已产出 unified patch，映射到 `hunks` 即可。editor 只渲染，不编辑、不合并。

结果面板的宿主责任归 `result_panel` 自己（它自带 host trait），editor 侧只留 adapter（目标 ≤ 300 行）。现状 3,634 行的 `view/host/results/` 桥接在目标态不存在。

## 7 语言子系统

```rust
pub struct LangProfile {
    pub id: LangId,                          // "plain" / "sql" / "python" / ...
    pub highlight: HighlightPlan,            // 自研词法 或 语法树
    pub indent: IndentRules,
    pub completion: Vec<CompletionSource>,   // LSP / 内置
    pub lsp: LspPolicy,                      // 可关闭（7.1）
    pub runnables: Vec<RunCandidate>,        // Process 后端：这个文档能怎么跑
    pub comment: CommentSyntax,
    pub fold: FoldPlan,
}
pub enum LspPolicy { Off, On { launch: LspLaunch, autostart: bool } }
```

### 7.1 LSP 是可关闭的能力（对齐 Zed）

| 状态 | 行为 | UI 表示 |
|---|---|---|
| `Off` | 不启动进程；补全只剩内置源；hover / 定义 / code action / inlay 不出现在菜单 | 「语言服务：未启用」 |
| `On` 未就绪 | 启动中或连不上 | 「启动中 / 不可用（原因）」 |
| `On` 就绪 | 按 `ServerCapabilities` 出菜单项 | server 名 |
| `On` 崩了 | 重启有上限；超限降为 `Off` 并记住原因 | 「已降级（原因）」 |

覆盖层级：`LangProfile` 默认 → 文档级覆盖 → 会话内全局关闭。**三级都不改文档内容**。

正面先例可继承：`lsp/host.rs:12-14` 的「未注入 = 无语言服务，如实，不假装探测过」。

**provider 链**：`LSP provider → 内置 provider → 无`；`Off` 时自动缩为「内置 provider → 无」。UI 按 `ServerCapabilities` 决定菜单项，不按语言名硬编码（现状反例：`sql_hover.rs` / `sql_definition.rs` / `sql_code_action.rs` 把语言名当能力）。

**会话复用**：一个 server 服务多文档，事件按 `uri` 认领（现状 `lsp/host.rs:21-25` `drain_for` 的设计直接继承）。

**inlay**：请求侧通用（`textDocument/inlayHint` + 变更重取）；渲染侧内核无槽位（`InlayHint` 在 `vendor/gpui-base` 全文 0 匹配），虚文本载体是 `display_map` 的 `InlineFragment`（`pub(crate)`，`display_map/mod.rs:12`）。两条路：patch vendor 暴露插入点，或走 decoration 层。**本设计唯一需动 vendor 的地方，单独立项（§17 Q1）。**

**位置换算**：LSP 用 UTF-16 code unit，Rust 侧用字节偏移。换算集中一处（`services/lsp/positions.rs`），禁止各调用点自算。

## 8 命令与工具栏

```rust
pub struct CommandSpec {
    pub id: CommandId,
    pub title: &'static str,
    pub when: fn(&SpecView, &UiState) -> bool,   // 谓词，纯函数
    pub action: ActionRef,
}
```

- 工具栏、右键菜单、命令面板全部由 `CommandSpec` 列表**声明式**生成；UI 不得自己攒按钮。
- 谓词只看 `SpecView`（spec 派生可用字段）与 `UiState`（只读 / 有选区 / 有结果 / exec 是否存在），不看模式标签。
- 快捷键挂在 `CommandId` 上，与呈现位置解耦。

这是对现状的直接替换：`support/toolbar.rs`(860) + `view/host/toolbar/`(1,520) 若按此重写，应是「一张表 + 一个渲染器」。

## 9 线程与异步边界

- UI 线程（GPUI）：只做渲染与状态转移；`view`/`ui` 层 `block_on` 必须为 0（现状已达标，保持为门禁）。
- I/O（tokio）：连接、LSP、内核、进程全在后台；结果经 `mpsc` 回灌 UI。
- 取消：`CancelToken` 跨线程；UI 不做等待，只改状态位。
- 大结果集：生产端分块，消费端按帧预算取用。

## 10 目录与文件结构

### 10.1 工作区布局

**一个模块，四个编译单元。** 物理上收在一个目录，编译与增量是四份；对外只暴露一个面。

```
crates/
  editor/                    # 编辑器模块（唯一入口目录）
    model/                   # 契约与纯逻辑，无 GPUI、无 tokio、无 DB
    ui/                      # 唯一 UI crate（GPUI 视图）
    runtime/                 # 执行编排（tokio，无 GPUI）
    services/                # 外部能力实现（DB / LSP 进程 / 内核 / 进程 / 文件）
    Cargo.toml, src/, tests/, README.md
                             # ↑ 迁移期残留：旧 rds-editor（包名不变，M6 整包删除）
  app/                       # 装配：editor_wiring.rs（预设构造 + 注入 + 键位）
  workbench/                 # 面板登记与 Dock；只经 app 提供的 adapter 触达编辑器
  result_panel/              # 独立产品面（不改）
```

两条与"看起来像一个"有关的硬约束（门禁 ② 的第三、四条断言）：

1. **依赖面收口**：除 `rds-app`（唯一装配点）外，任何 crate 都不得在 `[dependencies]` 里出现 `editor_model` / `editor_ui` / `editor_runtime` / `editor_services`。
2. **源码面收口**：`use editor_{model,ui,runtime,services}::` 只允许出现在 `crates/app/` 下。外部要编辑器做事，只能走 `app` 的 `editor_adapter`（`open_document` / `run_all` / `focus` / `reveal_document`）。

M6 删掉旧包后，`crates/editor/` 下只剩 `model / ui / runtime / services` 四个子 crate——目录里只有一个 `editor`，不再平铺四条。

### 10.2 `rds-editor-model`（生产 ≤ 5.8k，测试 ~3.2k）

| 文件 | 职责 | 预算 | 来源（现状） |
|---|---|---|---|
| `lib.rs` | 模块出口，无 `pub use` 兼容层 | 60 | `lib.rs` |
| `ids.rs` | 编辑器自有标识：`PanelId` / `LangId` / `CommandId` / `ConnRef` / `KernelRef`；`DocumentId` 由 `pub use ids::DocumentId` 引出（**定义点在 `crates/ids`，此处不得再定义**） | 160 | `core/model.rs` 部分 |
| `channel.rs` | `ExecChannel` 出口：`pub use exec_channel::ExecChannel`（**定义点在 `crates/exec-channel`，此处不得再定义**；单独成文件是为了换层只改一处） | 20 | `workbench_shell/model.rs` 片段 |
| `spec/mod.rs` | `Shape` / `DocSpec` 构造器与不变量断言 | 260 | `core/model.rs:19-79` |
| `spec/preset.rs` | `general` / `sql` / `analysis` 三预设（纯数据，仅创建期用） | 180 | `core/model.rs:167-236` 重写 |
| `session.rs` | `SessionBind` / `ExecTarget` / `Presentation` / `RunSpec`（进程运行规格：程序 + 参数 + 工作目录 + 环境）/ 默认值表 / 非法组合拒绝 | 380 | 新增（替代 `connection_binding`） |
| `cell.rs` | `CellSpec` / `Cell` / `CellFile` / `NotebookFile`（v2 直读 + v1 迁移）/ `NoteError`；**`CellOutput` 不在此**（输出归 `result::RichOutput`，运行状态归 runtime 的 notebook runner） | 380 | `notebook/cell.rs`(712) 精简 |
| `doc.rs` | `Doc` 元数据、`Encoding`、`Newline`、dirty 规则 | 200 | `core/model.rs` + `support/encoding.rs` |
| `store.rs` | `DocumentStore`：打开/关闭/激活/重命名/rev | 380 | `core/service.rs`(1023) 精简 |
| `text.rs` | 偏移/行列/`Range`/选区规范化（含列选择数据侧） | 320 | `support/edit.rs` + `shared` 片段 |
| `fold.rs` | `FoldPlan` + 候选纯函数（括号组 / `CASE`·`BEGIN` / 注释 / 字面量） | 420 | `support/fold.rs`(551) |
| `indent.rs` | `IndentRules` | 160 | `support/indent.rs` |
| `command.rs` | `CommandSpec` / `SpecView` / `UiState` / 谓词表 | 320 | `support/commands.rs` 重写 |
| `lang/mod.rs` | `LangProfile` / `LspPolicy` / `HighlightPlan` / `RunCandidate` / `CommentSyntax` | 320 | `language/` 元数据部分 |
| `lang/registry.rs` | 注册表 + `plain` / `sql(dialect)` / `python` / `markdown` 内建 | 280 | 新增 |
| `lang/quick_open.rs` | Quick Open 匹配纯逻辑 | 300 | `quick_open/model`(687) 精简 |
| `result.rs` | `ResultKind` / `TableData` / `RichOutput` / `Stream` / `Envelope` | 380 | `exec/changes.rs` + `editability` 纯判定 |
| `limits.rs` | 文件档位（Normal / Large / Huge） | 120 | `core/limits.rs:46-61` |
| `diff.rs` | `DiffInput` / `Hunk` | 100 | 新增（对齐 `VersionDiffSeed`） |
| `contract/mod.rs` | 跨 crate trait 总出口 + 边界说明 | 80 | `host.rs` 重组 |
| `contract/exec.rs` | `ExecBackend` / `ExecRequest` / `ExecPlan` / `ExecHandle` / `ExecEvent` / `ExecService` | 360 | `ports/editor_exec/runner.rs`(759) 的 trait 侧 |
| `contract/lsp.rs` | `LspService` / `LspSession` / `ServerCaps` / 请求 DTO | 300 | `lsp/host.rs`(306) + `ports/editor_lsp.rs`(583) |
| `contract/svc.rs` | `ConnectionPort` / `MetadataPort` / `FilePort` / `EnvPort` / `KernelPort` / `HistoryPort` / `ProjectPort` | 420 | `ports/` 17 trait 收敛 |
| `tests/` | L1 单测（无 GPUI / 无 tokio） | ~3.2k | 部分 `view/tests` 与 `ports/*/tests.rs` |

### 10.3 `rds-editor-ui`（生产 ≤ 9.1k，测试 ~8.5k）

| 文件 | 职责 | 预算 | 来源 |
|---|---|---|---|
| `lib.rs` | 出口 | 40 | — |
| `panel/mod.rs` | `EditorPanel`：持 `DocumentId` + `PanelState` + `SessionBind` 只读视图；**公开字段 0** | 340 | `view/host/mod.rs`(717, 76 字段) |
| `panel/state.rs` | `PanelState`：滚动/折叠展开/书签/尺寸 | 260 | `view/host/session.rs` 片段 |
| `panel/lifecycle.rs` | 打开/关闭/激活/重建（含 `rev` 变化重载） | 240 | `view/host/mod.rs` 片段 |
| `panel/dispatch.rs` | 命令分发 → 动作；`UiState` 组装 | 320 | `view/host/ops.rs`(411) |
| `chrome/mod.rs` | Chrome 基类：标题 / 脏点 / slot 布局（三种预设共用一份） | 300 | `shared/mod.rs`(677) 重组 |
| `chrome/toolbar.rs` | 由 `CommandSpec` 渲染工具栏（含置灰与溢出折叠） | 240 | `support/toolbar.rs`(860) + `host/toolbar/`(1520) 归约 |
| `chrome/menu.rs` | 右键菜单（同一份 `CommandSpec`） | 180 | `host/toolbar/comments.rs` 等 |
| `chrome/status_bar.rs` | 状态栏段：连接 / 执行器 / LSP / 环境 / 内存·耗时·条数 / 事务 | 400 | `view/widgets/status_bar.rs`(916) |
| `chrome/executor_picker.rs` | 执行器下拉（只读 / 连接 / 内核 / 进程）与切换语义 | 300 | 新增（替代模式切换） |
| `chrome/lsp_indicator.rs` | 语言服务状态（未启用 / 启动中 / 就绪 / 已降级） | 160 | 新增 |
| `body/mod.rs` | 主体装配：内核 `EditorState` + 装饰层顺序 | 340 | `view/host/construct.rs`(803) |
| `body/decorations.rs` | 装饰层合成（高亮 / 折叠 / inlay / 诊断 / 脏区），顺序固定 | 280 | `view/highlight.rs` + `view/fold.rs` |
| `body/highlight.rs` | `HighlightPlan` → spans（SQL 语义着色 / 词法） | 420 | `view/highlight.rs`(707) |
| `body/fold.rs` | `FoldPlan` → 内核折叠入口（打开喂一次 + 变更重喂） | 240 | `view/fold.rs` |
| `body/inlay.rs` | inlay 虚文本渲染（依赖 §7 inlay 载体决议） | 300 | 新增 |
| `body/colsel.rs` | 列编辑语义 + 多光标 + 光标动画接线 | 380 | 新增（内核已提供 `build_columnar_selection`） |
| `body/edit_commands.rs` | 注释开关 / 缩进 / 行操作（增删行、上下移动） | 420 | `support/edit.rs` + `host/exec{edit_cmds,row_ops}` |
| ~~`body/hover.rs`~~ | **不建**：hover 弹层直接由 vendor 渲染——`gpui-component/src/input/popovers/hover_popover.rs:61` → `popovers/mod.rs:28` `TextView::markdown`；本地只保留供给方（`crates/app/src/sql_supply.rs` 的 `HoverProvider` 返回 `Markup(Markdown)`）。2026-12-05 删掉手搓的 `from_markdown` / `HoverContent` / `Block`（生产零调用） | 0 | `lsp/sql_hover.rs` 的 UI 侧（由 `TextView` 取代） |
| `body/signature.rs` | 签名帮助（自动弹 + 手动） | 260 | `view/signature_help.rs` |
| `body/completion.rs` | 补全弹层（provider 合并 / 替换语义 / 触发） | 380 | `language/completion.rs`(837) 的 UI 侧 |
| `body/diagnostics.rs` | 诊断波浪线 + gutter 标记 | 220 | `support/diagnostics.rs` 的 UI 侧 |
| `dialogs/mod.rs` | 关闭三态 / 保存失败 / 只读说明 / 执行器不可用 | 320 | `view/dialogs`(1576) 归约 |
| `notebook/mod.rs` | 单元列表（插入/删除/移动/排序/当前单元） | 380 | `view/analysis.rs`(999) |
| `notebook/cell_card.rs` | 单元卡片（语言 chip / 执行按钮 / 状态机 / 折叠） | 420 | `view/analysis.rs` 片段 |
| `notebook/output.rs` | 富输出渲染（text/plain·html·image·json·error → widget） | 520 | `notebook/media.rs` + `exec/analysis.rs` 的 UI 侧 |
| `results/adapter.rs` | `result_panel` 宿主 adapter（**≤ 300 行硬约束**） | 300 | `view/host/results/`(3634) → 归零重写 |
| `diff/mod.rs` | 双侧只读对比（行映射 + 高亮 + 同步滚动） | 380 | 新增（对齐 `version_diff`） |
| `quick_open/mod.rs` | Quick Open 视图 | 300 | `quick_open`(153) |
| `widgets/mod.rs` | 通用小件（非 chrome 专用，禁手搓重复） | 200 | `view/widgets` |
| `tests/` | L3 视图断言（headless，无截图） | ~8.5k | `view/tests`(13940) 大幅收敛 |

### 10.4 `rds-editor-runtime`（生产 ≤ 4.2k，测试 ~3.5k）

| 文件 | 职责 | 预算 | 来源 |
|---|---|---|---|
| `lib.rs` | 出口 | 40 | — |
| `exec/mod.rs` | `ExecService` 实现：提交/取消/订阅 | 280 | `exec/execution` 编排侧 |
| `exec/queue.rs` | 每文档队列 + 保序 + 并发上限 | 380 | `exec/queue.rs`(775) 精简 |
| `exec/dispatch.rs` | 计划 → 后端 → 句柄；事件归一回灌 | 360 | `exec/target.rs`(507) |
| `exec/cancel.rs` | `CancelToken` / 超时 / 中断三态 | 140 | `exec/channel.rs` 片段 |
| `exec/event.rs` | `ExecEvent` 归一（进度/首批/追加/错误/结束） | 220 | 新增 |
| `exec/policy.rs` | 批处理策略（逐条独立 / 失败不中断 / 事务包裹） | 220 | `exec/channel.rs` 片段 |
| `backend/connection.rs` | 经 `contract::SqlExecutor` 转发（**不 import 驱动**） | 300 | `ports/editor_exec/runner.rs` 实现侧 |
| `backend/kernel.rs` | 内核执行适配（经 `KernelPort`） | 400 | `notebook/{kernel.rs(205),orchestrate.rs(337)}` 重组 |
| `backend/process.rs` | 进程执行（stdout 流 / 退出码 / 编码） | 380 | `exec/env.rs` + `run_script` |
| `backend/process/job.rs` | Windows Job Object 杀进程树（跨平台降级说明） | 260 | 新增 |
| `notebook/runner.rs` | 单元序列执行（run all / 中断 / 跳过失败） | 380 | `notebook/controller.rs`(400) |
| `notebook/session.rs` | 内核会话状态（execution_count / 重启） | 320 | `notebook/session.rs`(446) |
| `output/normalize.rs` | 富输出归一（mime 集合 → `CellOutput`） | 300 | `notebook/media.rs` |
| `history.rs` | 执行历史写入（经 `HistoryPort`），**不是版本 diff** | 260 | `view/history.rs`(1004) 的非 UI 部分 |
| `tests/` | L2 `FakeBackend` 矩阵（保序/上限/取消/超时/错误） | ~3.5k | `exec/execution/tests`(1720) |

### 10.5 `rds-editor-services`（生产 ≤ 5.8k，测试 ~1.5k）

| 文件 | 职责 | 预算 | 来源 |
|---|---|---|---|
| `lib.rs` | 出口 | 40 | — |
| `sql/channel.rs` | 三通道（本地加速 / 联邦 / 默认源）+ 写源库拦截判据 | 420 | `exec/channel.rs` + `support/project.rs` |
| `sql/executor.rs` | `ConnectionExecutor` 实现（`contract::exec` 的 Connection 后端数据面）：门控 → 计时 → 装 `Envelope` → 取消转发；**发语句不在 services**——由宿主注入的 `SqlGateway` 端口承担（`contract::exec` 的 `ConnectionPort` 没有执行方法，驱动实例在 app 手里） | 380 | `ports/editor_exec/*` |
| `sql/federation.rs` | 联邦源适配 | 340 | `ports/editor_exec/federation.rs`(496) |
| `sql/metadata.rs` | 方言 / schema / 表 / 列元数据 | 360 | `support/sources.rs` + `support/connection.rs` |
| `sql/completion.rs` | 补全数据源（缓存 / TTL / 预热 / 实时内省回落） | 460 | `ports/editor_completion.rs`(1250) 精简 |
| `sql/format.rs` | 格式化与方言转译的计划（切分→逐条改写→原位回填） | 300 | `support/format.rs`(465) + `translate.rs` + `scan.rs`(463) |
| `lsp/mod.rs` | LSP 池化与会话复用（一 server 多文档） | 300 | `lsp/host.rs` + `bridge.rs`(736) |
| `lsp/client.rs` | JSON-RPC 2.0 over stdio | 520 | `lsp/client.rs`(750) |
| `lsp/launch.rs` | 探测 / 启动 / 重启策略 / `Off` 语义 | 340 | `lsp/language_config.rs`(101) + 新增 |
| `lsp/caps.rs` | `ServerCapabilities` → 能力位（菜单可见性数据） | 160 | 新增 |
| `lsp/positions.rs` | UTF-16 ↔ 字节偏移换算（唯一实现点） | 220 | 新增 |
| `kernel/mod.rs` | Jupyter 客户端封装（zmq / 注入实现） | 300 | `notebook/kernel.rs` |
| `kernel/protocol.rs` | 消息构造与解析 | 260 | 新增 |
| `process/mod.rs` | 进程启动 / stdout 分块 / 退出码 / 取消接线 | 320 | `exec/env.rs`(217) + `exec/preflight.rs`(334) |
| `process/env.rs` | 解释器探测（python 等）/ 环境管理 | 340 | `ports/editor_env.rs`(747) |
| `fs/mod.rs` | 打开/保存/另存为（`rfd` 等）/ 外部修改检测 | 320 | `support/persist.rs`(489) |
| `fs/encoding.rs` | 编码与换行探测 | 200 | `support/encoding.rs` |
| `dto.rs` | 与 `engine` / `database` / `shared` 的 DTO 适配 | 180 | `shared` 片段 |
| `tests/` | L4 契约一致性（默认不连真库；真库走独立 gate） | ~1.5k | `ports/*/tests.rs` |

### 10.6 `app` 装配（唯一注入点）

| 文件 | 职责 | 预算 |
|---|---|---|
| `editor_wiring.rs` | 构造三预设 → 建 `DocumentStore` / `SessionStore` → 注入 `services` 实现（连接、元数据、文件、环境、内核、LSP、历史）→ 注册 `CommandSpec` 表与键位 | 420 |
| `editor_adapter.rs` | 向 `workbench` 暴露最小面：`open_document(req)` / `run_all(id)` / `focus(id)` / `reveal_document(id)`（现状 `EditorHostPanel::run_all` 等的替代） | 260 |
| `editor_keys.rs` | `CommandId → KeyBinding` 映射（现状散在 `crates/app`，收拢一处） | 180 |

`workbench` 侧只保留「面板登记 + Dock 布局 + 导航/查看数据入口调用 adapter」，不再持有编辑器状态。

### 10.7 结构与命名规则（门禁可查）

1. 每个 crate 顶层只有 `lib.rs` + 领域目录；**禁止 `pub use` 兼容层**（不变量 2）。
2. **一个文件一个责任**（不是行数限制）。判据：文件头一行 `// 责任: <一句话>` 必须能唯一描述该文件负责什么；若要用「和」「以及」连接两个名词，说明该拆。
   - ≤500 行是**建议值**，不是门禁。
   - 500–1,200 行：必须在文件头写 `// 责任: ...` 与 `// 不拆理由: ...` 两行（脚本可查）。
   - >1,200 行：硬门禁不通过（这类文件按现状实测必然是多个职责混在一起）。
3. `ui` 层不得出现 `"sql"` / `"analysis"` / `"general"` 字符串做分支判定（门禁 grep，白名单仅 `spec/preset.rs`）。
4. 每个 trait 只在 `model/contract` 定义一次；实现方在 `services`/`runtime`。
5. `ui` 的 `pub(crate)` 字段不跨目录写（跨目录用方法；`panel` 对外字段为 0）。
6. 跨 crate 出现两份同形 DTO 即视为缺陷（L4 检查）。

## 11 现状 → 目标映射

### 11.1 目录级（实测行数）

| 现状路径 | 行数 | 目标归宿 |
|---|---|---|
| `core/` | 2,210 | `model/{spec,session,doc,store,limits,command}` |
| `exec/` | 3,024（+ tests 1,720） | `runtime/{exec,backend}` + `services/sql` + `model/result` |
| `language/` | 842（+ `language_service` 758 + tests 507） | `services/{sql/completion,lsp}` + `ui/body/completion` |
| `lsp/` | 3,141 | `services/lsp`（trait 侧进 `model/contract/lsp`） |
| `notebook/` | 2,366 | `model/cell` + `runtime/notebook` + `ui/notebook` |
| `ports/` | 4,688（+ `editor_exec` 2,239） | `model/contract`（trait）+ `services`（实现搬离） |
| `quick_open/` | 153（+ model 687 + tests 578） | `model/lang/quick_open` + `ui/quick_open` |
| `shared/` | 1,918 | `ui/{panel,chrome}` + `app/editor_wiring` |
| `support/` | 6,350 | `model/{fold,indent,command,text}` + `services/{sql,fs}` + `runtime/history`；`toolbar.rs` 删除 |
| `view/`（含 host 6,811 / host/results 3,634 / host/exec 2,128 / host/toolbar 1,520 / dialogs 1,576 / tests 13,940） | 36,127 | `ui/`（tests 收敛至 ~8.5k） |
| `host.rs`（`EditorHost` trait） | 133 | `model/contract/svc.rs` + `app/editor_adapter` |
| `lib.rs`（含 130-141 兼容层） | 142 | `lib.rs`（仅出口，无 re-export 层） |

### 11.2 大文件去向（≥ 400 行，逐个）

| 现状文件 | 行 | 去向 |
|---|---|---|
| `view/tests/results_a.rs` / `results_b.rs` | 2,056 / 985 | `ui/tests/results_*.rs`（合并精简） |
| `view/tests/analysis.rs` | 2,037 | `ui/tests/notebook.rs` + `runtime/tests/notebook_runner.rs` |
| `ports/editor_completion.rs` | 1,250 | `services/sql/completion.rs` + `ui/body/completion.rs` |
| `view/host/notebook.rs` | 1,157 | `ui/notebook/{mod,cell_card}.rs` |
| `view/tests/{notebook_win,channels,dialogs,exec}.rs` | 1,138 / 1,135 / 1,113 / 945 | 拆到 `ui/tests` 与 `runtime/tests`（按断言对象归位） |
| `core/service.rs` | 1,023 | `model/store.rs` |
| `view/history.rs` | 1,004 | `runtime/history.rs`（数据）+ `ui/chrome/status_bar.rs`（呈现） |
| `view/analysis.rs` | 999 | `ui/notebook/*` |
| `view/host/results/dispatch.rs` | 967 | `ui/results/adapter.rs` + `result_panel` 内部 |
| `exec/execution/tests/tx.rs` | 930 | `runtime/tests/tx.rs` |
| `view/widgets/status_bar.rs` | 916 | `ui/chrome/status_bar.rs` |
| `view/tests/mod.rs` | 914 | 拆分为夹具与用例文件 |
| `view/host/render.rs` | 903 | `ui/body/decorations.rs` + `ui/panel/mod.rs` |
| `view/manage_env.rs` | 900 | `services/process/env.rs`（模型）+ `ui/dialogs`（环境管理弹窗） |
| `support/toolbar.rs` | 860 | **删除**，改 `model/command.rs` 表 + `ui/chrome/toolbar.rs` |
| `language/completion.rs` | 837 | `services/sql/completion.rs`（数据）+ `ui/body/completion.rs`（弹层） |
| `view/host/construct.rs` | 803 | `ui/body/mod.rs` |
| `view/host/session.rs` | 793 | `ui/panel/state.rs` + `runtime` 会话桥 |
| `exec/queue.rs` | 775 | `runtime/exec/queue.rs` |
| `ports/editor_exec/runner.rs` | 759 | `model/contract/exec.rs`（trait）+ `runtime/exec/dispatch.rs`（实现） |
| `lsp/client.rs` / `lsp/bridge.rs` | 750 / 736 | `services/lsp/{client,mod}.rs` |
| `ports/editor_env.rs` | 747 | `services/process/env.rs` |
| `view/host/mod.rs` | 717 | `ui/panel/mod.rs`（76 字段 → 0 公开字段） |
| `notebook/cell.rs` | 712 | `model/cell.rs` |
| `view/highlight.rs` | 707 | `ui/body/highlight.rs` |
| `shared/mod.rs` | 677 | `ui/chrome/mod.rs` + `app/editor_wiring.rs` |
| `core/mode.rs` | 676 | **删除**（模式判定表 → `spec/preset.rs` 的静态数据） |
| `view/host/toolbar/render.rs` | 650 | `ui/chrome/toolbar.rs` |
| `ports/editor_lsp.rs` | 583 | `model/contract/lsp.rs` |
| `support/fold.rs` | 551 | `model/fold.rs` |
| `exec/target.rs` | 507 | `model/session.rs`（`ExecTarget`）+ `runtime/exec/dispatch.rs` |
| `support/persist.rs` | 489 | `services/fs/mod.rs` |
| `view/host/results/grid.rs` | 488 | `result_panel` 内部（editor 侧只剩 adapter） |
| `support/{format,scan}.rs` | 465 / 463 | `services/sql/format.rs` |
| `ports/{editor_session,editor_channels}.rs` | 455 / 446 | `model/contract/svc.rs` |
| `notebook/session.rs` | 446 | `runtime/notebook/session.rs` |
| `view/host/exec/pump.rs` | 445 | `runtime/exec/event.rs` |
| `support/{history,bookmark,diagnostics}.rs` | 441 / 434 / 433 | `runtime/history.rs` / `model`（数据）/ `ui/body/diagnostics.rs` |
| `view/host/{ops,editor_body}.rs` | 411 / 405 | `ui/panel/dispatch.rs` / `ui/body/mod.rs` |
| `notebook/controller.rs` | 400 | `runtime/notebook/runner.rs` |

### 11.3 删除清单（目标态不存在）

| 对象 | 理由 |
|---|---|
| `EditorMode` / `core/mode.rs`(676) / `Capabilities::for_mode`(167-236) / `talks_to_database`(233) | 不变量 1；模式不再参与运行时判定 |
| 文档级 `connection_binding` | 不变量 6（执行器属会话） |
| `lib.rs:130-141` 与 11 个 ≤12 行壳/转发文件（`exec/{changes,export,store}.rs`、`view/results/{grid,error_card,script_card,sets}.rs`、`view/widgets/mod.rs`、`view/host/toolbar/mod.rs` 等） | 不变量 2（无转发层） |
| `support/toolbar.rs`(860) + `view/host/toolbar/`(1,520) 的手搓按钮 | 改 `CommandSpec` 声明式 |
| `view/host/results/`(3,634) 桥接 | 归 `result_panel` 自持，editor 只留 ≤300 行 adapter |
| `view/host/mod.rs` 的 76 个 `pub(crate)` 字段 | 不变量 3（god object） |
| 10 处模式分叉（`view/fold.rs:44-48`、`view/highlight.rs:142`、`support/toolbar.rs:31-34`、`support/edit.rs:19-20`、`view/host/render.rs:400`、`lsp/host.rs:110`、`ports/editor_exec/runner.rs:649`、`quick_open/model/types.rs:49`、`core/limits.rs:52`） | 全部改为读 `DocSpec` / `LangProfile` / `UiState` |

## 12 测试与门禁（五层，全部可自证，不需 GUI）

| 层 | 位置 | 方式 | 目标 |
|---|---|---|---|
| L1 纯逻辑 | `model/tests` | 单测，无 GPUI / 无 tokio | 全套 < 1s；spec 构造器 × 非法组合 × 折叠候选 × 缩进 × 命令谓词 × 位置换算 |
| L2 执行 | `runtime/tests` | `FakeBackend` 驱动编排器 | 队列保序、并发上限、取消、超时、错误事件、首批渲染、批处理不中断 |
| L3 视图 | `ui/tests` | headless 渲染断言 | 面板结构、工具栏项集合（由谓词算）、inlay 位置、Diff 行映射、执行器切换不重建 |
| L4 契约 | `services/tests` | DTO 一致性 + 实现方签名 | 编译期即验；同一 DTO 两份即失败 |
| L5 门禁 | CI 脚本 | 结构断言 | ① `ui` 层 `EditorMode::` / 模式字面串为 0；② 依赖方向（`ui` 不含 `runtime`/`database`）；③ `block_on` 为 0；④ 硬编码颜色为 0（主题 token）；⑤ `unwrap/expect` 白名单；⑥ `pub use` 兼容层为 0；⑦ 单文件 >1,200 行为 0，且 500–1,200 行文件必须有 `// 责任:` 与 `// 不拆理由:` 头注释 |

现状可继承的纪律：0 unsafe、0 TODO、生产 `panic!` 0、`unwrap/expect` 19 处（审计实测）。这些在目标态写成门禁而不是靠自觉。

## 13 规模

| crate | 生产（文件预算上限和） | 含测试（估算） |
|---|---|---|
| `rds-editor-model` | 5.8k | 9.0k |
| `rds-editor-ui` | 9.1k | 17.6k |
| `rds-editor-runtime` | 4.2k | 7.7k |
| `rds-editor-services` | 5.8k | 7.3k |
| `app`（editor 相关） | 0.9k | 1.2k |
| **合计** | **26k** | **40–43k** |

对比现状：`crates/editor` 67,583 行（生产 42,794 / 测试 24,789），另有 `result_panel` 44,513 行不动。

- 生产 42,794 → 26k：差额主要来自 ① 结果桥接 3,634 归零；② 工具栏 2,380 → 420；③ 对话框 1,576 → 320；④ host 单体 6,811 → 约 3.5k；⑤ 端口实现下沉后不再保留两套判定（`mode.rs` 676 + `talks_to_database` 等）；⑥ 兼容壳与 `pub use` 层。
- 测试 24,789 → 约 16k：删去「模式 × 面板」全组合用例（10 处模式分叉带来的组合爆炸），改为按能力矩阵点对点断言。**这是估算，不是承诺**；若实测超出 10% 需回头核对是否混入了转发层。

## 14 反模式清单

1. 面板持有文档内容或执行状态（god object）。
2. `pub(crate)` 字段跨域直接读写。
3. 转发壳 crate / 兼容 `pub use` 层。
4. 「统一 Result」抽象。
5. 按模式分支的 UI（`if mode == Analysis`）。
6. 文档级声明执行绑定。
7. UI 线程阻塞等待 I/O。
8. 工具栏手搓按钮、菜单手搓项（不经 `CommandSpec`）。
9. 把「通用模式」做成超集。
10. 在 `model` 里引 GPUI 或 tokio。
11. 把执行器写进文档属性。
12. 把 LSP 当必需依赖。
13. 为「以后可能要用」预留 trait 方法（无实现方的空契约）。
14. 同一能力在 `ui` 与 `services` 各写一份判定。

## 15 三预设验收基准

| 预设 | 基准 | 验收要点（可断言） |
|---|---|---|
| `general` | Zed | 任意 `LangId` 可注册；LSP 可关且关闭后仍可编辑；默认 `exec = None`；执行器可在 Process / Kernel 间切换且不重建文档；`Process` 流式出输出；列编辑与多光标可用；inlay 在有 LSP 时出现 |
| `sql` | DBeaver | 方言高亮；连接绑定；结果网格工具栏/右键/多结果集；执行计划；导出（CSV/XLSX/Parquet）；换连接不丢撤销栈；批量执行逐条独立且失败不中断 |
| `analysis` | Jupyter | 单元序列；逐单元语言与执行源；富输出（含 mime 回退）；`.ipynb` 进出；中断语义显式（interrupt 或明示降级为重启）；`exec = None` 时可只读浏览 |

## 16 与迁移方案的关系

本文是目标态；`editor-redesign-2026-11.md` §5 的 M0–M6 是从现状走到这里的路径。两者共享同一套 spec 与后端定义——**差异只在路径，不在终点**。

**不保留旧 crate**：`rds-editor` 不做空壳、不做 facade。M5 完成时把 `app` / `workbench` 的依赖一次性切到新 crate，M6 直接删除 `crates/editor` 目录。旧路径不存在，就不存在「两套 UI 并存」的窗口——这是对自己的硬约束，也是对工期的保护（§19.5 第 1 条杀手）。

## 17 待拍板（评审时请指方向）

| # | 问题 | 影响 | 我的建议 |
|---|---|---|---|
| Q1 | inlay 载体：patch `vendor` 暴露 `InlineFragment` 插入点，还是走 decoration 层 | 决定 `ui/body/inlay.rs` 与 vendor 分支维护成本 | 先做 decoration 层原型；能接受视觉差异就不动 vendor |
| Q2 | crate 命名（`rds-editor-model` 等四名） | 影响 `workbench`/`app` 的 use 面 | 旧 `rds-editor` 不保留，M5 一次性切走 |
| Q3 | `Process` 的执行计划来源（`RunCandidate` 探测优先 python / 项目 venv / 系统） | 决定 `services/process/env.rs` 的探测顺序 | 文档所在目录向上找 venv → 全局配置 → 系统 PATH |
| Q4 | SQL 结果集上限（现状 5，淘汰最旧未选中） | 影响 `PanelState` 与 `result_panel` 接口 | 保留 5，可配 |
| Q5 | `Diff` 复用 `result_panel` 的表格壳，还是独立只读文本视图 | 影响 `ui/diff` 体量与一致性 | 独立文本视图（对比是文本语义，不是表格语义） |
| Q6 | 现状外部 API（`EditorHostPanel::run_all` / `open_query_document` / `panels::QueryRequest`）的承接方 | 影响 `workbench` 改造面 | 全部收敛到 `app/editor_adapter.rs` |

## 18 编译成本、影响面与横向对比（实测，2026-11-28）

### 18.1 实测（本机 15.8GB/8 核，`-j 1`，dev profile）

| 场景 | 结果 | 备注 |
|---|---|---|
| 触一处编辑器源码，`cargo build -p rds-editor` | **243.7s（4m03s）** | 本次日志同时编了 `rds-database`、`rds-result-panel`（并行会话刚改过它们） |
| 同上（target 锁被另一会话占用） | 505.9s（8m25s） | 日志首行 `Blocking waiting for file lock`，**不是纯编译时间** |
| 同上（源码内容不变，仅 mtime 变） | **7.4s** | 增量编译全命中，`Finished in 7.42s` |

**结论（如实）**：真实「改一行」的耗时落在 7.4s–4m03s 之间，取决于 invalidate 范围。带内容改动的干净数字**我没有测**——那需要改你的源码，按约定不擅自动。

### 18.2 拆分带来的变化（结构量，不是倍数承诺）

| 指标 | 现状 `rds-editor` | 本设计（常见改动路径） |
|---|---|---|
| 重编单元 | 42,794 行（生产全量） | `ui` 约 9.1k 行（改 UI/高亮/工具栏/单元格） |
| 单 crate 直接依赖 | 23（含 `duckdb` / `rfd` / `settings` / `scratchpad` / `result_panel`） | `model` 3 / `ui` 2 / `runtime` 4 / `services` 8 |
| 改动 `model` 契约 | 1 个 crate | 4 个 crate + `app`/`workbench`（**比现在更贵**） |
| 冷编译（首次全量） | — | **不变**：`duckdb` / `gpui-kit` / `tokio` 等第三方仍各编一次 |
| 下游 | `app` + `workbench` | 仍是 `app` + `workbench`（收益来自中间一环变小） |

收益的前提是**契约稳定**：`model` 改得越勤，拆分越不划算。这也是 §10.7 把「trait 只定义一处、DTO 只允许一份」做成门禁的原因。

### 18.3 影响面（反向依赖实测）

工作区 29 个 crate 中，依赖 `editor` 的只有两个：

| crate | 位置 |
|---|---|
| `app` | `crates/app/Cargo.toml:22` |
| `workbench` | `crates/workbench/Cargo.toml:44` |

`result_panel` 独立且有「不反向依赖 editor」硬约束（`crates/result_panel/Cargo.toml:10-11`）。其余 26 个 crate 与编辑器无关，拆分不会波及。

### 18.4 与 Zed 对比（同一口径实测）

| 维度 | 现状 `crates/editor` | 本设计 | Zed `crates/editor` |
|---|---|---|---|
| crate 数 | 1 | 4 | 1（另有 `display_map` / `inlays` / `git` / `scroll` 等目录） |
| 直接依赖 | 23 | 3–8（分 crate） | **71**（含 `workspace` / `ui` / `project` / `language`） |
| 代码量 | 67,583 行 / 206 文件 | 26k / 约 80 文件 | 174,512 行 / **77 文件** |
| 平均文件 | 328 行 | 约 320 行 | **2,266 行** |
| >500 行文件 | 42 | 1（`notebook/output.rs` 520，已注明理由） | 50 |
| >1000 行文件 | 9 | **0** | **37** |
| 最大文件 | 2,056（测试） | 520 | **46,229**（`editor_tests.rs`） |
| 模式表达 | 10 处分叉 | 运行时无模式（`DocSpec`+`SessionBind`） | 无业务模式；`EditorMode`(`editor.rs:488`) 只是布局模式 |
| 依赖方向 | 含 `duckdb` / `rfd` / `settings` / `scratchpad` | 严格单向 + 注入 | editor → `workspace` / `ui`（**向上依赖**） |
| 契约位置 | 17 个 trait 散在 12 个目录 | 集中 `model/contract` | 分散在 `language` / `project` / `lsp` |

**判读**：Zed 的强项是 crate 切分（能力各自成 crate），弱项是文件粒度（37 个破千行、单文件 4.6 万行）。本设计吸收它的 crate 划分思路，文件粒度比它严一档。**现状真正的问题不是「文件平均太大」**（平均才 328 行），而是「42 个文件越界、9 个破千、且所有职责挤在一个 crate、依赖 23 个」。

### 18.5 与既有规范的落点

| 既有规定 | 设计中的落点 |
|---|---|
| `AGENTS.md`：文档进 `docs/architecture/` | `docs/architecture/editor/`（本文所在地） |
| `AGENTS.md`：过程产物只进 `.rds/tmp/` | 本次探针日志 `probe_editor_*.txt` 即在隔离树与主树 `.rds/tmp/` |
| `AGENTS.md`：gpui-kit 只查 `vendor/` 与本地索引 | §7 inlay / 列选择 / 动画的断言全部标注 `vendor` 行号 |
| `.cargo/config.toml`：`-j 1`（双构建必 OOM） | §18 全部实测与 M0–M6 步骤一律 `-j 1` |
| 「一刀一 commit」 | M0–M6 每步独立提交，本文档修订也都是独立 commit |
| 主题 token / 禁硬编码颜色（`gpui-kit-dev`） | L5 门禁 ④ |
| `ui_guard`（全工作区 UI 契约扫描，零产品依赖） | 新 crate 自动纳入，无需额外接线 |
| `default-members = ["crates/app"]` | 新 crate 只要在 `app` 依赖图内，`cargo build` 默认行为不变 |

## 19 架构优劣与工期估算

### 19.1 优势（每条都有实测依据）

| # | 优势 | 依据 |
|---|---|---|
| 1 | 重编单元与依赖面同时变小 | 42,794 行 / 23 依赖 → `ui` 约 9.1k 行 / 2 依赖；`model` 3 依赖 |
| 2 | 模式分叉归零 | 现状 10 处分叉（`view/fold.rs:46`、`view/highlight.rs:142`、`support/toolbar.rs:31` 等）→ 全部改读 `DocSpec`/`LangProfile`/`UiState` |
| 3 | 契约单一来源 | 17 个 `pub trait` 散在 12 个目录 → 收敛到 `model/contract`（3 文件） |
| 4 | god object 消失 | `view/host/mod.rs:277-500` 的 76 个 `pub(crate)` 字段 → `EditorPanel` 公开字段 0 |
| 5 | 结果面板责任归位 | `view/host/results/`(3,634) → adapter ≤300，`result_panel` 自持宿主 |
| 6 | 三个产品面共用一份内核 | 通用 / SQL / 分析只是「预设构造 + 会话绑定」的差异，不是三套代码 |
| 7 | 失败可降级 | LSP `Off`、`exec = None`、内核不支持 interrupt 时显式降级——今天这些都没有「如实显示」的通道 |
| 8 | 测试可自证 | L1 无 GPUI、L2 用 `FakeBackend`、L3 headless；不再靠「模式 × 面板」组合爆炸 |

### 19.2 劣势与风险（诚实列出，含触发条件）

| # | 劣势 | 触发条件 / 后果 | 缓解 |
|---|---|---|---|
| 1 | 装配复杂度上移到 `app` | `app/editor_wiring.rs` 要懂全部 crate 的构造与注入；新人看不懂「谁注入了什么」 | 装配只有一个文件 + 一张注入表；禁止在 `ui` 里兜底构造 |
| 2 | 契约变更比现在更贵 | 改一次 `model/contract`：4 crate + `app`/`workbench` 全部重编（现状 1 个） | 契约先冻结再动 UI；`model` 变更单独成 commit 并跑全量门禁 |
| 3 | 迁移期双份代码 | 旧 `rds-editor` 未删时，两份 UI 并存 → 编译更慢、审阅混乱、易改错边 | 「搬一块删一块」，禁止在新旧两处同时补功能 |
| 4 | `dyn` 注入 + GPUI `Entity` 生命周期的结合点难写 | trait object 需 `Send + Sync + 'static`，与 `Entity<T>` 的借用期冲突，容易写出 `Arc<Mutex>` 滥用 | 注入一律「句柄 + 通道」，不注入 `&mut` 状态；每处注入写一条 L2 用例 |
| 5 | inlay 需要动 `vendor` | `InlineFragment` 是 `pub(crate)`（`display_map/mod.rs:12`）；若走 decoration，视觉与内核不一致 | 先做 decoration 原型；不动 vendor（§17 Q1） |
| 6 | 列选择依赖项目私有 patch | `build_columnar_selection`（`vendor/gpui-base/.../state.rs:2854`）是 patch，升级 gpui-kit 可能丢 | 补一条 vendor 回归用例，升级时先跑它 |
| 7 | 测试总量仍约 16k 行 | 测试维护成本没消失，只是不再组合爆炸 | 按能力矩阵点对点断言，禁止「全模式跑一遍」 |
| 8 | 26k 是预算不是结果 | 超支最可能出现在 `ui`（富输出 / 结果 adapter / 列编辑） | 每个 M 阶段末对账；超 15% 先查是否混入转发层 |
| 9 | 一次性重建，非渐进重构 | M4 期间功能冻结，不能边用边改 | M0–M3 不动用户可见行为；M4 按能力矩阵分批接 |
| 10 | 四 crate 略增冷编译单元 | 首次全量多 3 个 codegen 单元，秒级 | 可接受，不做优化 |

### 19.3 「100%」的可判定定义

只有下面 5 条同时成立才算 100%，否则只能说「迁移完成」：

1. 4 个 crate 的 §10.2–10.5 文件清单全部落地；每个文件头有 `// 责任:` 一行，且责任不重叠。
2. 能力矩阵 65 项全部为 ✅（现状 ✅39 / ⚠️13 / ⬜10 / ⓘ3）。
3. 10 项真缺全部补齐：光标动画、inlay、符号 / 重命名、只读锁、增删行、列类型化编辑器、结果会话恢复、独立表浏览、变量浏览器、`.ipynb`。
4. L5 七条门禁全绿（模式字面串 0 / 依赖方向 / `block_on` 0 / 硬编码色 0 / `unwrap` 白名单 / `pub use` 层 0 / >1,200 行文件 0 且 500–1,200 行有头注释）。
5. 旧 `rds-editor` 已删除，`app` + `workbench` 全量构建与既有测试门禁通过。

### 19.4 工期（分阶段、带假设）

先说不用作依据的东西：本仓近 60 天 `.rs` 中位新增 **8,019 行/活跃日**（已排除 `vendor`/`third_party`）。这个数字**不能**直接除——它含批量搬迁与多会话并行产出，用它算出「5 天完工」是假的。所以下面按阶段估。

| 阶段 | 内容 | 可搬运存量 | 专注日 |
|---|---|---|---|
| M0 | 4 个 crate 骨架 + L5 门禁脚本 + 依赖方向断言 | — | 1 |
| M1 | `model`：spec/session/doc/store/text/fold/indent/command/lang/contract | core 2,210 + fold 551 + indent 138 + quick_open 687 | 4 |
| M2 | `services`：sql 通道 / lsp / kernel / process / fs | lsp 3,141 + completion 1,250 + env 747 + persist 489 + format·translate·scan 1,241 | 5 |
| M3 | `runtime`：编排 / 队列 / 三后端 / notebook runner / history | exec 3,024 + kernel 205 + orchestrate 337 + history 441 | 5 |
| M4 | `ui`：chrome 基类 / body 装饰 / notebook / output / diff / adapter | view 22,187（生产，36,127 含测试 13,940） | 12 |
| M5 | `app` adapter + `workbench` 接线 + 键位收拢 | shared 1,918 | 3 |
| M6 | 删旧 crate + 全量门禁 + 文档收口 | — | 2 |
| M7 | 10 项真缺（inlay / 列动画 / `.ipynb` / 变量浏览器 等） | — | 6 |

合计 **38 个专注日**。三情景（同一工作量，不同投入方式）：

| 情景 | 投入方式 | 日历工期 | 主要风险 |
|---|---|---|---|
| A 单线专注 | 每天 1 个实现会话 + 你当天验收 | **6–10 周**（含返工 30%） | 验收不及时会卡住下一步 |
| B 常规 | 每天 2–3 小时有效 | **3–5 个月** | 上下文切换成本高 |
| C 多会话并行 | `model`/`services`/`runtime` 三条并行，`ui` 单开 | **5–7 周** | 契约漂移 → 整合返工，收益可能被吃光 |

不确定性说明（不装确定）：

- 上表是**纸面估算**，误差 ±40%（27–53 专注日）；`ui` 与 M7 是最大不确定项。
- 每个阶段必须过 `cargo test -p <新 crate> -j 1` + L5 脚本才算完成；不过不算进度。
- 编译开销已计入：单 crate 重编 7.4s（增量全命中）到 4m03s（多 crate 连带），每阶段约 20–40 次编译，折合 1–2 专注日。

### 19.5 工期最大的三个杀手

1. **双份代码期过长**——旧 crate 不删就一直有两套 UI 要同步，工期会从 38 天涨到 60+ 天。
2. **契约反复**——`model/contract` 每改一次全链路重编 + 全量回归；M1 不冻结契约，M4 会返工。
3. **能力矩阵不按优先级接**——先接低频能力（书签 / diff / quick open）会导致高频路径晚可用，验收迟迟无法通过。
