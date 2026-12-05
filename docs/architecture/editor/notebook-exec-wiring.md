# 分析模式执行接线方案（内核后端 / 逐格提交 / 逐格输出）

> 状态：**部分落地**。① 内核后端已落（刀 D-1，`crates/editor/services/src/kernel/backend.rs` +
> `editor_ports/exec.rs` 注册 + 快照与内核菜单共用一份）；② 逐格提交已落（刀 D-2：
> `editor_run::cell_at` / `cell_lang` + `EditorAdapter::run_cell` + `KernelPort::resolve` +
> 网关在 Cells 形态改路由）；③ 逐格输出、④ Chunk 上屏仍未接；`run_cells_all`（全部运行）
> 仍等刀 19 的 `NotebookRunner`。
> 取证基线 `HEAD = 899b2f43`（刀 17 `# %%` 分格已推），刀 D-1 / D-2 落地于其后。
> 本文只描述"接哪根线、接在哪个函数、为什么这么接"，§4 是照此实现的唯一依据。
> 与 [`analysis-cells.md`](./analysis-cells.md) 配套：那篇讲"格怎么切出来"，这篇讲"格怎么跑、输出怎么回来"。

---

## 0. 一句话结论

**执行编排已经齐了，缺的是三处接线**：

| 缺口 | 位置 | 性质 |
|---|---|---|
| ① 没有任何 `BackendKind::Kernel` 后端 | `app/src/editor_ports/exec.rs:69-72` 只注册了 Connection / Process | 新写一个后端（翻译层已存在，见 §1.5）**已落（刀 D-1）** |
| ② 单元文档被硬拒，且没有"按格提交"的口 | `app/src/editor_adapter.rs:551-564`、`606-610` | 加一条提交路径，闸序复用 **已落（刀 D-2）**；`run.execute-all` 已接排程器 **（刀 D-4）** |
| ③ 输出按文档一档，不按格 | `app/src/editor_result_store.rs:157-166`（`outputs[document]` 单槽） | 加一个按格键的存储 + 呈现位：**存储已落（刀 D-3a）、卡片栈已落（刀 D-3b）、卡头折叠已落（刀 D-3c，原生 `Accordion`）、陈旧徽标已落（刀 D-3d，提交记指纹 + 重扫比对）**；`In[n]` / 点卡头跳格仍缺 |

顺带被这三处解锁、但不在本方案范围内的：`KernelPort::restart` 的"本版不提供重启"（`app/src/editor_ports/kernel.rs:74-78`）、`Presentation::Inline` 的首个消费点、`.rdsnote` 的可执行化。

---

## 1. 契约侧现状（逐条证据）

### 1.1 执行目标三档已经存在

`crates/editor/model/src/session.rs:88-124`

```rust
pub enum ExecTarget { Connection(ConnRef), Kernel(KernelRef), Process(RunSpec) }
// backend() → BackendKind::{Connection, Kernel, Process}
```

`SessionBind::new()` 已经判过合法组合（`session.rs:199-220`）：**Kernel 只允许 `Dock | Inline`**；`with_exec()` 切到 Kernel 时呈现位自动选 `Inline`（`session.rs:258-265`）。也就是说"内核结果进单元内联"在模型层是既定口径，只是 app 侧没人消费 `Inline`。

### 1.2 请求 / 事件 / 句柄：够了，不用改契约

`crates/editor/model/src/contract/exec.rs`

- `ExecHandle { document, key }`（189-209），`key` 是任意字符串 —— **格键可以直接当 key 用**，不需要新字段。
- `ExecEvent::{Started, Chunk, Finished}`（219-233），`handle()` 能从三种事件里都取到 handle（243-248）—— 泵按格分流不需要再加字段。
- `ChunkSink = Arc<dyn Fn(StreamChunk) + Send + Sync>`（264），注释已写明"后端可以边跑边交，也可以一次性交"。
- `ExecBackend` trait：`kind / available / run(request, sink) -> BoxFuture<Result<Envelope, ContractError>> / cancel(&ExecHandle) -> bool`（`exec.rs:270+`）。

### 1.3 运行时：队列、并行、超时、单飞、事件泵，一条不缺

`crates/editor/runtime/src/exec/{dispatch,queue,cancel,event,policy}.rs`：按 `HashMap<BackendKind, Arc<dyn ExecBackend>>` 分派，`DEFAULT_MAX_PARALLEL = 4`，单条 `RunKey` 单飞，`Started → Chunk* → Finished` 保证顺序。

**这意味着：只要写一个 Kernel 后端并注册，队列 / 并发 / 取消 / 超时 / 事件泵全部白拿，不需要动 runtime。**

### 1.4 内核会话：真实协议能力已在 `rds_kernel`

`crates/kernel/src/session.rs`

- `KernelEvent`（69-93）：`Status / Stream{name,text} / Display(Media) / ExecuteReply{status,execution_count} / Error{ename,evalue,traceback} / Failed(String) / InputRequest{prompt,password}`。
- `KernelEventEnvelope { msg_id: Option<String>, event }`（104-119）——**每个输出/回复都带它属于哪次 `execute_request`**，注释 95-102 明确写了"没有归属时上一单元迟到的事件会被算进本单元"。
- `take_events()`（215-217）**把 receiver move 出来**（`std::mem::replace`）。这条决定了 §4.1 的核心约束：**一个内核只能有一个事件消费方**。
- `execute()` 返回本次 `msg_id`（221-223）。

### 1.5 报文翻译层：写好了，零调用

`crates/editor/services/src/kernel/protocol.rs` 全文都在做"内核报文 → 模型类型"：

| 函数 | 干什么 | 行 |
|---|---|---|
| `stream_chunk(name, text)` | stdout/stderr → `StreamChunk`，空串不产块 | 105-115 |
| `rich_outputs(&Media)` | MIME bundle → `Vec<RichOutput>`，按 `MIME_RANK` 排序、图片解 base64 成 `Bytes`、坏图丢弃不整体失败 | 20-33 / 125-138 |
| `error_text(ename, evalue, traceback)` | traceback 逐行保留，空则 `ename: evalue`，绝不返回空串 | 188-203 |
| `TurnEnd::from_reply_status` | `ok/error/abort` → 收口态 | 36-61 |
| `interrupt_plan` + `InterruptPlan::notice` | Windows 上 signal 内核 = `Restart`，并给出给人看的文案 | 64-99 |
| `parse_message(value)` | `JupyterMessage::from_value`（不自己 match msg_type） | 206-209 |

`crates/editor/services/src/kernel/mod.rs`：

- `kernel_language_of(lang)` 只认 `python/r/julia`（26-33），SQL 明确返回 `None` 并给文案。
- `resolve_kernel(specs, source, session_default, lang)`（51+）已实现"显式执行源 > 会话默认 > 该语言第一个 ready"的优先级。
- `KernelClient`（`mod.rs:116`）**全仓只有定义与 impl 两处命中，没有任何实例化点**。

### 1.6 分析模式的落位现状

- `crates/editor/model/src/spec/mod.rs:69` `is_cells()`。
- 刀 17 已把切分做出来：`crates/editor/model/src/cell_scan.rs`（`scan` / `index_at` / `CellSpan{marker, body, title, lang}`），视图侧缓存 `crates/editor/ui/src/panel/view/cells.rs`，状态栏 `i/total` 已上屏。
- **正文仍是一个编辑器**：`crates/editor/ui/src/body/mod.rs:56` 用的是 `gpui_kit::component::input::{Editor, EditorState}`，一个 rope、一套 undo。`decorations.rs` / `inlay.rs` 只能做"行高内的装饰"，**没有块级插槽**。这一条决定了 §4.4 的取舍。

### 1.7 输出侧：按文档一档

- `crates/app/src/editor_result_store.rs:157-166`：非表格/非错误形态 → `self.outputs.insert(document, Captured{outcome, elapsed_ms})`，返回 `Recorded::Output{kind}`。**每文档只有一个槽，后跑的覆盖先跑的。**
- `crates/app/src/editor_exec_pump.rs:99-158`：每文档只注册一个宿主（`HostRef::Sql` 或 `HostRef::Plain`）。
- `editor_exec_pump.rs:183`：`ExecEvent::Chunk { .. } => pumped.chunks += 1` —— **流式输出今天只计数，不进 UI**（头注释 6 行同样写明）。
- `crates/app/src/editor_output_view.rs`：`OutputSnapshot` + 一张卡 / 一个网格（45-137）。

### 1.8 逐格排程器：写好了，**已接上（刀 D-4）**

`crates/editor/runtime/src/notebook/runner.rs`（172 行）只回答排程判据：`in_flight`、`next()/finished(kind,reason)/cancel()/stop()/executed(cell)/remaining()`，**不提交、不取消、不碰执行器**。刀 D-4 起生产调用方是 `Entry::run_cells_all` / `Entry::advance_notebook` / `Entry::resume_notebook`（见 §4.5 落地段）；`cancel()` 仍无调用方（没有"取消执行"的命令出口）。

`crates/editor/runtime/src/exec/policy.rs:15-55`：`BatchPolicy::{ContinueOnError, StopOnError}`，`after(kind) -> RunNext|Stop`，`from_stop_on_failure(bool)` —— 与"遇错即停"开关同口径，逐格全跑应当复用它，不另立规则。

### 1.9 执行入口：全是 SQL 取段口径

`crates/app/src/editor_run.rs:40-47` 八条 `run.*`；`target_for`（113-135）除 `ExecuteBatch` 外全部走 `sql::scope::{target_at, statement_only, selection_only, all}`。**没有"按格取"的分支。**

`crates/app/src/editor_adapter.rs:551-564`：

```rust
if is_cells { return Err(RunError::NotSingle); }   // 文案："单元文档请用「全部运行」的笔记本路径"
```

而 `RunCommand::ExecuteAll` 走的也是 `scope::all(text)`（`editor_run.rs:130`），所以那句文案指向的"笔记本路径"**当时并不存在**——这是当时唯一的循环引用式空缺。刀 D-2 / D-4 已补上：Cells 形态的命令出口先于批量分叉（`run_cell_command`），`ExecuteAll` 落 `run_cells_all`。

### 1.10 `.rdsnote` 现状

`crates/app/src/editor_adapter.rs:941` 附近：`is_notebook(&path)` → `preset::ANALYSIS.spec`，**正文原样塞 JSON 文本**，未过 `cell::parse`。所以打开一份 `.rdsnote` 后按 `# %%` 切只有 1 格。

格式（`crates/editor/model/src/cell.rs`，`NOTEBOOK_VERSION = 2`，兼容 v1）：
`NotebookFile { version, session: { id, default_connection, env, default_kernel }, cells: [{ id, language, execution_source?, body }] }`。

---

## 2. 缺口清单

| 编号 | 缺口 | 级别 | 证据 |
|---|---|---|---|
| P0-1 | 无 Kernel 后端、无注册 | 阻塞整条链 | `editor_ports/exec.rs:69-72` |
| P0-2 | 逐格提交被拒，且无按格取段 | 阻塞 | `editor_adapter.rs:551-564,606-610`；`editor_run.rs:113-135` |
| P0-3 | 输出按文档单槽，多格全跑只留最后一格 | 阻塞呈现 | `editor_result_store.rs:157-166` |
| P0-4 | `Chunk` 丢弃，流式输出不可见 | 功能缺失 | `editor_exec_pump.rs:183` |
| P0-5 | `KernelPort::restart` 明确拒绝 | 与 P0-1 同源 | `editor_ports/kernel.rs:74-78` |
| P1-1 | `NotebookRunner` 无调用方，"全部运行"无排程 | 功能缺失 | `runtime/src/notebook/runner.rs` |
| P1-2 | `.rdsnote` 打开是 JSON 原文 | 功能缺失 | `editor_adapter.rs:941` |
| P1-3 | 无内联输出承载位 | 形态冲突（见 §4.4） | `body/mod.rs:56` + 原型 `.cell-out` |

---

## 3. 接线拓扑

```
                      ┌─────────────── UI 线程 ───────────────┐
  ctrl-enter ────────►│ run.execute        (Cells 形态改路由)  │
  ctrl-shift-enter ──►│ run.execute-all    (Cells 形态改路由)  │
                      │        │                              │
                      │   cell_scan::index_at(text, cursor)   │  ← 刀 17 已有
                      │        ▼                              │
                      │  EditorAdapter::run_cell(id, index)   │  ← 新增（§4.3）
                      │    闸序：只读 / 空 / 连接就绪 / 语言   │
                      │    target: sql→Connection, py→Kernel  │  ← resolve_kernel 已有
                      │    handle = "cell-{index}-{seq}"      │
                      └────────┬──────────────────────────────┘
                               │ ExecRequest
                      ┌────────▼──────────────────────────────┐
                      │ ExecRuntime（已有，零改动）            │
                      │  队列 / 单飞(RunKey) / 4 并行 / 超时   │
                      │  HashMap<BackendKind, Arc<dyn Backend>>│
                      └────────┬──────────────────────────────┘
                               │ BackendKind::Kernel
                      ┌────────▼──────────────────────────────┐
                      │ KernelBackend（新增，§4.1）            │
                      │  slot[KernelRef] = { client, router } │
                      │  async mutex：同一内核同时只跑一格      │
                      └────────┬──────────────────────────────┘
                               │ execute() / take_events()（只取一次！）
                      ┌────────▼──────────────────────────────┐
                      │ rds_kernel::KernelSession（已有）      │
                      │  ZMQ 四通道 / 单命令队列 / msg_id 归属 │
                      └────────┬──────────────────────────────┘
                               │ KernelEventEnvelope
                      ┌────────▼──────────────────────────────┐
                      │ protocol.rs（已有，零改动）            │
                      │  Stream→StreamChunk  Display→RichOutput│
                      │  Error→text  ExecuteReply→TurnEnd     │
                      └────────┬──────────────────────────────┘
                               │ ChunkSink + Envelope
                      ┌────────▼──────────────────────────────┐
                      │ ExecPump（改：Chunk 不再只计数，§4.4）  │
                      │  按 handle 分流 → CellOutputs         │
                      └────────┬──────────────────────────────┘
                               ▼
                     底部输出区：按格卡片栈（第一刀）
```

---

## 4. 逐段设计

### 4.1 `KernelBackend`：一个内核一个槽，一个内核一条事件泵

新建 `crates/editor/services/src/kernel/backend.rs`（与 `protocol.rs` 同目录、同层，只做进程与报文编排，不碰 UI）。

```rust
pub struct KernelBackend {
    specs: Arc<Mutex<Vec<KernelSpec>>>,          // 来自探测快照（§4.2）
    slots: Mutex<HashMap<KernelRef, Arc<Slot>>>, // 标准锁，不跨 await
    owner: Mutex<HashMap<String, KernelRef>>,    // handle.key → 内核（cancel 反查用）
}

struct Slot {
    client: tokio::sync::Mutex<KernelClient>,    // 串行化 execute（内核本身就是单队列）
    router: Arc<Router>,                         // 常驻 drain task
    language: KernelLanguage,
}
```

**核心约束（必须写进代码注释）**：`KernelSession::take_events()` 会把 receiver move 走（`kernel/src/session.rs:215-217`）。所以**每个内核只在 `start()` 时取一次 events**，起一条常驻任务把 `KernelEventEnvelope` 分发给当次执行；**绝不允许在 `run()` 里再 take**（第二次 take 拿到的是空 channel，第一次的消费方永远收不到东西）。

**分发协议（解决 `msg_id` 生成晚于首事件的竞态）**

内核的 `Stream` 事件有可能在 `execute()` 返回 `msg_id` 之前就到达路由。用"待认领 → 已认领"两态消除竞态：

```
router.begin() -> rx                      // 置 Pending；同一内核同时只允许一个 begin（async mutex 保证）
client.execute(code) -> msg_id            // 此刻之前到达的事件全部压在 Pending 的缓冲里
router.claim(msg_id)                      // Pending → Claimed{msg_id}，把缓冲里 msg_id 匹配的按到达序补发，
                                          // 不匹配的丢弃（上一单元迟到的，正是 msg_id 归属要解决的事）
```

路由规则：

| 事件 | 处理 |
|---|---|
| `msg_id == Some(m)` 且 `m == claimed` | 发给当次 `rx` |
| `msg_id == Some(m)` 且不匹配 | 丢弃（迟到） |
| `msg_id == None`（`Status` / `Failed`） | 无条件接受：`Status(Stopped)` / `Failed(text)` 置槽死并唤醒当次 `rx` 让 `run()` 收口为 `Err` |

`run(request, sink)` 的步骤：

1. `slot = self.slot_for(&kernel_ref)?` —— 未启动则用 `specs` 里那条 `KernelSpec` 走 `KernelClient::start(spec)`，成功才入 `slots`；启动失败按 `Err(ContractError)`（文案照 `KernelSpec.launch` 失败原因）。
2. `self.owner.insert(handle.key(), kernel_ref)`。
3. `let rx = slot.router.begin()`。
4. 取 `slot.client.lock().await`（同一内核串行；`ExecRuntime` 的 4 并行会让不同文档的同一内核排队，这是内核语义正确的行为）。
5. `let msg_id = client.execute(code)`；`router.claim(msg_id)`。
6. 循环收 `rx`：
   - `Stream{name,text}` → `protocol::stream_chunk` → 非 `None` 就 `sink(chunk.clone())` **并且**累积进 `Vec<StreamChunk>`（`Envelope` 仍要带全量，UI 折叠/复制都靠它）。
   - `Display(media)` → `protocol::rich_outputs(&media)` 追加进 `Vec<RichOutput>`。
   - `Error{..}` → `protocol::error_text(...)` 记下（traceback 全文）。
   - `ExecuteReply{status,..}` → `TurnEnd::from_reply_status`；`Completed` 且有错误文本/错误计数 → 收口 `Outcome::Error`；`Aborted` → `Outcome::Cancelled`；其余按下一条规则出 `Outcome`。
   - `Failed(text)` → `Err(ContractError)`（会话已死，从 `slots` 摘掉）。
7. `Outcome` 选择（互斥，按优先级）：有 `Error` → `Outcome::Error`；有 `RichOutput` → `Outcome::Rich`；有流块 → `Outcome::Stream`；都没有 → `Outcome::Message("执行完成，没有输出")`。

`Envelope` 用现有构造，`elapsed` 从 `Instant` 自算（与 Connection 后端同口径，不新造字段）。

**取消**：`cancel(handle)` → `owner` 反查内核 → `protocol::plan_interrupt(&spec)`：

| 计划 | 动作 | 返回 |
|---|---|---|
| `Request` | `client.interrupt()`，等下一次 `ExecuteReply{abort}` 收口 | `true` |
| `Restart`（Windows + signal 内核） | **不发无效请求**；把 `notice()` 文案作为 `Outcome::Error` 提前收口，并可选出槽让下次自动重启 | `false` |

`Restart` 的语义需要用户拍板（§7 D3）：本方案默认"如实报错 + 提示，不自动重启"，因为自动重启会静默丢掉用户的内核态（变量、导入）。

**`available()`**：`specs` 里至少一条 `ready`。**`kind()`**：`BackendKind::Kernel`。

**生命周期**：内核会话按 `KernelRef` 常驻，文档关闭**不**杀内核（内核是有状态的，跨文档共享变量是分析模式的正常预期）；应用退出时 `shutdown()`；后续 `KernelPort::restart` 直接落到 `Slot` 的 shutdown + start。

**输入请求（`InputRequest`）**：第一刀**不弹输入框**，自动回送空串并在本次输出的第一行写一句"该单元要求输入（`input()`），本版自动回送空串"。理由：不回送会让内核永久阻塞，回送空串至少让后续格能跑。这条必须写进文档与文案，否则就是"点了没反应"。

### 4.2 装配

`crates/app/src/editor_ports/exec.rs:69-72`：

```rust
let exec = ExecRuntime::new(spawner)
    .with_parallelism(DEFAULT_MAX_PARALLEL)
    .with_backend(Arc::new(ConnectionExecutor::new(gateway, channel)))
    .with_backend(Arc::new(ProcessBackend::new(process_timeout_ms)))
    .with_backend(Arc::new(KernelBackend::new(specs)));   // 新增
```

`specs` 来源：`WorkbenchKernels` 的探测快照是 `Arc<Mutex<Vec<KernelSpec>>>`（`editor_ports/kernel.rs:26-27`），`assemble_exec` 目前拿不到它。两种落法：

- **A（推荐）**：`assemble_exec` 多收一个 `Arc<Mutex<Vec<KernelSpec>>>`，由装配点把同一个 Arc 同时给 `WorkbenchKernels` 与 `KernelBackend`，探测一次两边共用。
- B：`KernelBackend` 自己起一次 `detect_kernels()`（重复一次几百毫秒的子进程探测，且与菜单里的快照可能不一致）。

`WorkbenchExec::registered()`（`exec.rs:44-46`）会把第三种后端带出来，启动自检自然显示 "Connection / Process / Kernel"，无需改。

### 4.3 逐格提交

**取格**：不新增取段逻辑。`editor_run.rs::target_for` 旁加一条并行函数：

```rust
pub fn cell_at(text: &str, cursor: usize) -> Option<(usize, CellSpan)>  // cell_scan::index_at + head
```

游标来自 `HostCommand` 已有的 `offsets`（`editor_run.rs:110-112` 注释说明它是游标偏移表），所以 UI 到 adapter 之间不需要新管道。

**提交**：`EditorAdapter` 新增两条，闸序与 `run_on_flagged`（`editor_adapter.rs:597-639`）逐条对齐，一条不少：

```rust
pub fn run_cell(&mut self, id: &DocumentId, index: usize) -> Result<RunOutcome, RunError>
pub fn run_cells_all(&mut self, id: &DocumentId) -> Result<Vec<RunOutcome>, RunError>
```

`run_cell` 的判定：

| 判定 | 规则 | 失败文案 |
|---|---|---|
| 形态 | 必须 `is_cells()`；`Single` 文档照旧走 `run_with` | 现在的 `NotSingle` 反向使用 |
| 格存在 | `cell_scan::scan(body)` 里 `index` 越界 → 拒 | "第 N 格不存在（文本已改动，请重扫）" |
| 语言 → 目标 | 见下表 | 逐档写清 |
| 只读 | `ports.project.read_only()` | 复用 `RunError::ReadOnly` |
| 代码非空 | 格 `body.trim()` | 复用 `RunError::Empty`，文案带格号 |
| 连接就绪 | `target == Connection` 时 `is_connected` | 复用 `RunError::NotConnected` |

语言 → 目标（唯一翻译点，写在一处并单测）：

| 格语言 | 目标 | 说明 |
|---|---|---|
| `sql` | `bind.exec()` 里的 `Connection` | 与单文档 SQL 同口径；没有连接 → `NotRunnable` + 文案"这一格是 SQL，但会话没绑连接" |
| `python` / `r` / `julia` | `resolve_kernel(specs, bind.exec(), session.default_kernel, lang)` → `ExecTarget::Kernel` | 复用既有优先级；`ContractError` 原文上屏 |
| 其它（`markdown` / 无 `[lang]` 且文档语言不是内核语言） | 拒 | "这一格不是可执行语言（markdown 说明格）" |

`handle = format!("cell-{index}-{seq}")`（`seq` 沿用 `EditorAdapter.seq` 自增）。`Placement` 用 `NewSet`（与主执行口径一致，`editor_adapter.rs:538-541`）。

**为什么格键要带 `seq`**：`index` 会随上方插入分隔行而移动，单靠 index 无法判"这张卡还是不是那一格"。`seq` 只用于取消反查与日志；卡片归属靠 §4.4 的指纹。

**`run_cells_all`**：不自己循环，交给 `NotebookRunner`（§4.5），返回已提交的句柄列表（后续格在排程器里逐条交出去）。

### 4.4 逐格输出：存储与呈现

**决策 D1（需拍板，本方案推荐"先底部卡片栈"）**

| 方案 | 做法 | 代价 | 与现有一致性 |
|---|---|---|---|
| **A 底部卡片栈（推荐）** | 底部输出区从"一张卡"改为"按格堆叠的多张卡"（每卡：格号 · In[n] · 耗时 · 折叠 · 点击跳格） | 需要按格键的存储 + 宿主改多卡 | 与 `# %%` 单编辑器口径、刀 17 的 `goto_cell` 完全相容 |
| B 内联卡片（原型 `分析模式-笔记与内联输出原型.html` 的 `.cell-out`） | 每格源码下方插输出块 | **正文不是块级容器**：`body/mod.rs:56` 是单个 `gpui_kit Editor`，`decorations/inlay` 只能在行高内做文章，插块要换成"每格一个源码块"的单元格列表渲染器 —— 与用户 12-04 裁定的"整篇文本按 `# %%` 切分"是两套模型 | 需要先推翻刀 17 的单编辑器形态，属独立大改 |
| C 沿用单槽 | 只显示最近一格 | 多格全跑只剩最后一格，跨格对照消失 | 零改动但等于没做 |

推荐 A 的实质理由：**它是唯一不需要推翻 `# %%` 单编辑器口径、又能让多格输出同时可见的形态**；B 不是"多做一点"，而是"换渲染器"，应当单独立项（本方案 §8 列为不做）。

**存储**：`crates/app/src/editor_cell_outputs.rs`（新建）

```rust
pub struct CellOutput {
    pub cell: String,        // handle key
    pub index: usize,
    pub fingerprint: u64,    // 格的 marker + body 的 hash（判陈旧）
    pub state: CellState,    // Idle / Running / Done{in_n, elapsed_ms} / Failed / Cancelled / Stale
    pub outcome: Option<Outcome>,
    pub stream: String,      // 流式累积（Chunk 边到边拼）
}

pub struct CellOutputs { map: HashMap<(DocumentId, String), CellOutput> }
// 按 (document, cell) 键；clear_document / prune(document, 现存格集合)
```

写入点（都已在现有泵里）：

| 事件 | 今天 | 改成 |
|---|---|---|
| `Started` | 只计数 | 置 `Running` |
| `Chunk` | 只计数（`pump:183`） | 按 `handle` 追加 `stream` + 标脏，下一帧重绘该卡 |
| `Finished` | `store.record(envelope)`（文档单槽） | **两条都走**：文档槽照旧（`Recorded::Output` 让"最近一次"语义不变）+ 按 `envelope.handle()` 写 `CellOutputs` |

**陈旧判定**：文本重扫后（`cells.refresh` 返回变化）对每张卡比对 `fingerprint`；不一致 → `CellState::Stale`，卡上显示"格内容已变，输出为旧结果"（不隐藏 —— 隐藏会让用户以为输出丢了；原型里也已有 `stale` 徽标位）。

**排序**：卡片按 `index` 排；`index` 因插入分隔行位移时，指纹仍能判出"这张卡属于哪段正文"，只是可能和邻居换序 —— 这是可接受的降级，且重跑即归位。

**跳格**：卡片头点击 → `EditorView::goto_cell(index)`（刀 17 已有，`panel/view/cells.rs`）。

**宿主改造**：`EditorOutputHost`（`editor_output_view.rs:71-137`）现在是"一张卡 or 一个网格"。落法二选一：

- A1：`EditorOutputHost` 内部由 `OutputSnapshot` 换成 `Vec<CellCard>`，按 `store.latest()` 决定"表格单卡 / 多格卡片栈"。
- A2：新建 `CellOutputHost`，`ExecPump` 增加 `HostRef::Cells`，Cells 形态文档注册它。
   推荐 **A2**：`EditorOutputHost` 已经背着表格网格、排序、过滤（`sort_by_column` / `filter_column`），把多格栈塞进去会让它两个职责打架；而 `HostRef` 是三档枚举，加一档与 `register_plain` 同一形态。

**实际落地（刀 D-3b，2026-12-05）：A1′——同一宿主加「逐格档」，A2 未采用**

- 新增 `EditorOutputHost::with_cells(Rc<RefCell<CellOutputs>>)`：装配期由网关按 `spec.is_cells()` 决定是否带账；带账时 `resync` 只投影 `Vec<CellCard>`（不读文档单槽），`render` 的下半栏画卡片栈，不带账时原单卡 / 网格行为一字不变。
- 否决 A2 的理由（第一铁律「不许开第二条实现」）：新宿主要把 `EditorOutputHost` 那一整套 Dock 两层 trait（标签名 / 焦点 / 内距 / 缩放 / 关闭 / `panel_name`）再抄一遍，还要给网关加第三张宿主登记表（`panels` / `outputs` / 新表），而"一份文档只挂一个宿主"这条不变式要靠三张表互相摘干净才维持得住。A1′ 只多一条分支，不变式原样成立。
- 流式重绘：`ExecPump::pump` 收 `Started` / `Chunk` 时把文档记进 `streamed_documents`，与终态文档合并后一起 `resync` 宿主——卡片正文边跑边长，不必等终态。
- 本刀**没做**（留给后续）：卡头折叠、点卡头跳格（`EditorView::goto_cell`）、`In[n]`（`ExecMeta` 无 `execution_count`）、指纹盖戳与陈旧徽标（`stamp` / `mark_stale` 已有存储侧能力，宿主侧尚未接"重扫后比对"）。

**实际落地（刀 D-3c，2026-12-05）：卡头折叠走原生 `Accordion`；跳格未落（交互口径待定）**

- 折叠不再手搓：`card_stack` 改成 `gpui_kit::component::accordion::Accordion::new("editor-cell-cards").multiple(true).bordered(true)`，一格一 `item`，卡头 = `.title(..)`、正文 = `.child(..)`；chevron、弹簧展开动画（`MotionReveal` + `spring`）、`accordion` 底色、item 间分隔线全由组件给，视图里既没有自造箭头也没有自造展开位。
- 折叠态的唯一真相在宿主：`collapsed: HashSet<String>`，键是**执行句柄**而不是格号（上方插一行分隔行，格号整体位移，用户折叠的是"这一格的输出"）。`Accordion::on_toggle_click` 回填的是「展开的下标」，`set_open_cells(&[usize])` 反算出哪些句柄被折叠；`render` 再用 `.open(!collapsed.contains(&cell))` 喂回去。空集合 = 全展开，所以**新到一张卡默认是摊开的**（刚跑完的输出不该被上一次的折叠动作埋掉）。
- 卡头内容不动：仍是 `第 N 格 · 执行中/完成 · N ms/失败/已取消/内容已变（输出为旧结果）` + `· 旧结果` 徽标；组件给的 chevron 在右端，标题文本左对齐。
- **点卡头跳格没做**：`Accordion` 把整条卡头当成折叠触发器，同一块区域再挂「跳格」会让一次点击同时做两件事；要么改成"卡头只跳格、chevron 才折叠"（要弃用 accordion 的自制卡头），要么换双击/右键。这属于交互口径决策，未擅自选一种硬塞。
- 测试：`cells_cards_default_open_and_fold_writes_back`（两格两卡 → 默认全展开 → `set_open_cells(&[1])` 后第 1 格折叠、第 2 格仍开 → 重新 `resync` 投影后折叠态不丢）→ `editor_output_view` 14 passed。

**实际落地（刀 D-3d，2026-12-05）：陈旧徽标接上宿主——"提交时记指纹，重扫后比对"**

- 指纹口径：`editor_cell_outputs::fingerprint` = **FNV-1a 64**（常数写死在代码里）。不用 `DefaultHasher`：它的算法与种子是标准库未承诺稳定的实现细节，指纹要能跨版本比对。`fingerprints(text)` 逐格只取 **body**，标题 / 语言提示不参与——输出是代码跑出来的，改个标题不该让输出变旧。
- "提交那一刻"的指纹：`intend(document, handle, fp)` 在请求过通道时记进 `pending`，`started()` / `chunk()` 补建 / `finish()` 补建三处建卡路径都把它取走挂到卡上。**不拿结果回来时的正文去算**：请求到回来之间可能又编辑过，那段时间的编辑不算进这一跑。
- 重扫：`rescan(document, text) -> Rescan { marked, pruned }`，**先 `prune` 再逐格 `mark_stale`**（顺序反了会因格号位移把指纹配错格）。宿主只在 `touched()` 为真时 `resync`——一个光标移动不该重排整栏。
- 触发：宿主订阅编辑器 `EditorViewEvent::StatusChanged`，命中后 **`cx.defer_in` 到下一拍**再读正文（编辑器正在派发事件、被可变借用，当场读会 panic）。为了让"打开文件 / SQL 落地"这类程序化整篇写入也被看见，`EditorView::set_text` 补发了同一个事件（原先只有 `replace_text_keeping_undo` 发）。
- 口径：陈旧是**黏性**的——改回原样不自动摘徽标，重跑一次才归位（与 Jupyter outdated 同口径）；删格即删输出卡，撤销删格不把输出带回来。
- 测试：`tests/editor_cell_outputs.rs` 4 条（指纹只认正文、两条建卡路径都取走指纹、重扫三种结局、流式卡补建仍带指纹）；`editing_a_cell_marks_its_output_stale` 走生产入口 `EditorView::set_text` 断言卡 `stale` 且卡头含「内容已变」——去掉 `set_text` 里那行 emit 它立刻红 → `editor_output_view` 15 passed。

### 4.5 全部运行：把 `NotebookRunner` 接上电

`run_cells_all` 的流程：

1. `cells = cell_scan::scan(body)`，过滤掉不可执行格（markdown / 无语言）。
2. `NotebookRunner::new(policy, cells)`（`runner.rs:81`，签名就是"策略 + 格列表"），`cells = RunCell::new(format!("cell-{i}"), lang)`（`RunCell::new(id, LangId)`，`runner.rs:24`），`policy = BatchPolicy::from_stop_on_failure(设置项)` —— 与 SQL 批执行同一个开关，不新造"分析模式遇错即停"。
3. 提交第一格 → `run_cell`。
4. 泵的 `advance_sink`（`editor_exec_pump.rs:254-256`）已经每有终态就回调一次文档 id。这里把它从"批执行续跑"扩成两用：文档在"逐格全跑中" → 取 `runner.finished(kind, reason)` → `RunNext` 就提交下一格，`Stop` 就收尾并给一行汇总（"已跑 5/7，第 6 格失败"）。
5. 停止按钮 → `runner.cancel()` + `service.cancel(&当前 handle)`；`Stop::Cancelled` 的汇总文案"已在第 N 格停止"。

`in_flight` 与 `ExecRuntime` 的队列是双保险：runner 保证"同一时刻只提交一格"，runtime 保证"内核侧串行"。

**实际落地（刀 D-4，2026-12-05）**

- **切格与过滤**：`editor_run::executable_cells(text, doc_lang) -> Vec<(usize, LangId)>`。判据与提交侧同一套：`cell_lang` 认语言提示，说明格（`markdown`）、空格子、认不出的提示一律**不排**；SQL 格保留（它走连接，不是"内核语言"，不能一起被 `kernel_language_of` 滤掉）。格号是 `cell_scan` **原序**，不重新编号（重编号会让卡上的格号与正文第几格对不上）。
- **排程表**：`Entry::notebook: RefCell<HashMap<DocumentId, NotebookRun>>`，`NotebookRun { runner, text, current }`。与 `batch`（整篇按语句切）分开存：两套切分不共用队列，免得一条通路的清队把另一条的在途批次清掉。`text` 是按下那一刻的**快照**：运行中继续编辑只让已出的卡标陈旧（`rescan`），不改这一批的格号与正文。
- **提交与续跑**：`run_cells_all` 建表 → `advance_notebook` 交第一格；之后每一格由泵的终态驱动（`advance_sink` → `advance_batch_queue` → `resume_notebook`）。**本段不自己循环**：排程只有一个出口。
- **续跑口签名扩了一维**：`advance_sink: Fn(&DocumentId, &str /*handle*/, ResultKind, &str /*reason*/)`。泵在 `store.record` 消费信封**之前**把这三样取好（句柄认"哪一格"，种类与原文认"成没成"）；不交信封本体（随后被 move）。SQL 批执行不看这三样，行为不变。
- **认领判据**是句柄里的格号（`CellOutputs::index_of("cell-3-17") == Some(3)`）：同一份文档里用户可能一边跑"全部"一边按单格执行，两条终态都会到，只有格号与 `current` 对上的那条推进排程；对不上的交回批队列。
- **`Entry::cells` 另存一份格账句柄**：续跑发生在 `ExecPump::pump` 的调用栈里，那一刻泵自己被 `borrow_mut` 持有，续跑路径再 `pump.borrow()` 就是 `RefCell already mutably borrowed`（本刀实测踩到并修掉）。格账是独立一层 `RefCell`，装配点 `attach_pump` 顺手取同一份 `Rc`——同一本账，不是第二份真相。
- **口径偏离（需知悉）**：`policy` 用 `BatchPolicy::default()`（`ContinueOnError`，"一格失败照跑下一格"），因为"遇错即停"这个设置项**在 SQL 批执行那边也没接**；`Stop` 分支的收尾只记日志（`第 N 格失败，已停止：<原文>`），状态栏汇总条由刀 D-5 补上（见 §4.7）。`runner.cancel()` 仍未接：全仓没有"取消执行"的命令出口（`run.*` 里没有 cancel 档），中断按钮那刀再说。
- **测试**：`crates/app/tests/editor_gateway.rs::execute_all_hands_the_cells_out_one_at_a_time`（`# %%` 四格含一个 markdown 格 → 只交 0、2 两格；第一格失败仍交第二格；排完不多发；格账两张卡状态正确）；`editor_run.rs` 四条纯函数用例（原序保留 / SQL 不被滤 / 散文笔记无格 / 标识往返）。

### 4.6 命令与键位：**零新增**

`crates/app/src/editor_keys.rs:79-80` 已经绑好：

```
ctrl-enter        ExecuteSql   → run.execute
ctrl-shift-enter  ExecuteAll   → run.execute-all
```

做法：在 Cells 形态下把这两条的落地改成按格语义，键位表、命令表、谓词表都**不动**：

| 命令 | Single 形态（现状） | Cells 形态（新） |
|---|---|---|
| `run.execute` | 选区优先 / 光标语句（`scope::target_at`） | 光标所在格整格 |
| `run.execute-all` | 整篇（`scope::all`） | 全部可执行格，按序 |
| `run.explain` / `run.script` / `run.execute-batch` | SQL 专用 | **在 Cells 形态下明确拒**："该命令只对 SQL 文档有效"（不静默改成别的意思） |

分派点：`editor_run.rs::target_for` 旁边加形态判断。`RunTarget` 是 `{ scope: RunScope, code: String }`（`crates/editor/services/src/sql/scope.rs:50-54`），**不改成枚举、不塞格号**：给 `RunScope` 补 `Cell` / `Cells` 两档（`scope.rs:26-35`，`label()` 一并给中文名"当前格"/"全部格"），格号作为 `run_cell(id, index)` 的参数单独走 —— 这样 `RunTarget` 结构不变，SQL 侧的取段函数完全不受影响。

### 4.7 状态栏

`chrome/status_bar.rs` 的 `cells: Option<CellCount>`（刀 17）已有 `2/7`；本轮只加一处执行态：

- 有格在跑：`2/7 · 第 3 格执行中`（`CellCount` 增 `running: Option<usize>`，紧跟在位置段后新开一段，不并进 `2/7`）。
  **为什么点名格号而不写"执行中"**：光标可以一边等结果一边挪到别处，`2/7` 说的是光标所在格，两者不是一件事；把"执行中"挂在 `2/7` 上会让人读成"这一格在跑"。
- 全跑结束带失败：`2/7 · 6/7 已跑`（失败格数在卡片上给，状态栏不堆细节）。—— 明确口径：实际落成「在跑 `已跑 3/6`（Info）/ 停下 `已跑 3/6 · 已停止`（Warning）」，不带失败计数（刀 D-5，见本节末）。

`NextCell` 那颗 ghost 按钮（`editor-cell-next`）不动。

**实际落地（刀 D-3e，2026-12-05）：执行态已接**
- 判据在格账：`CellOutputs::running(document) -> Option<usize>`（0 基，取 `CellState::Running` 的最小格号）。只认"已受理、终态没到"的卡，不是宿主记的"我刚提交过"——提交被通道拒掉、进程崩掉时卡会以失败 / 取消收尾，这里自然回到 `None`。
- 通路：`EditorOutputHost::resync` 每拍把 `running` 推进 `EditorView::set_cells_running`（内部比对，不变不重绘）→ `status()` 折进 `CellCount.running`（1 基）→ `build` 出新段，色调 `Tone::Info`（新增档，取 `colors.info`）。
- 编辑会让格号位移：`running` 不随正文重算，靠回执路径每次 `resync` 重推纠正（流式每块都会 `resync`）。
- 切出 `Cells` 形态时 `Cells::clear()` 一并清 `running`（单文档形态不报格数，也不报执行中）。
- 测试：`tests/editor_cell_outputs.rs` 的 `running_names_the_cell_between_started_and_finished`（提交未受理 → 不算；受理 → `Some(1)`；终态 → `None`；别的文档不算）；`tests/editor_output_view.rs` 的 `a_running_cell_is_reported_in_the_status_bar`（左段出现「第 1 格执行中」，终态后撤掉且位置段仍在）。
- **仍未接**：`run.execute-all` 的"6/7 已跑"汇总 —— 排程器已上电（刀 D-4），汇总条只差一处界面文案与出条通道（泵的续跑口没有 `cx`）；失败那格自己的卡片带着原文，用户不至于看不见。

**实际落地（刀 D-5，2026-12-05）：汇总段落已接**
- **出条通道不走 `cx`**：泵的续跑口确实没有 `cx`，但也不必给——进度写进格账（`CellOutputs::runs: HashMap<DocumentId, RunProgress>`），宿主 `resync` 每拍读一次推给视图（与 `running` 同一条通道）。网关在提交/续跑时写账，全程只碰 `Rc<RefCell<…>>`。
  - 放进同一本账的理由：唯一读者（逐格输出宿主）手上只有这一个 `Rc`；另开一份共享状态要同时塞进泵、宿主、网关三处，任一处漏装就是"进度永远不动"。
- **`RunProgress { done, total, stopped }`**：`total` = 这一批**排进去的格数**（`executable_cells` 的长度，说明格不排，报全篇格数会显得永远跑不完）；`done` 只数**收过终态**的格（失败也算跑过）。
- **生命周期**：`run_cells_all` 成功建表后 `begin_run(id, total)`；`resume_notebook` 每吃掉一条终态 `settle_run`；`advance_notebook` 排到尽头 `finish_run(id, false)`（**摘掉**，不留"已跑 2/2"）；`resume_notebook` 的 `Stop` 分支与"中途提交被拒" `finish_run(id, true)`（**留着**，带一句"已停止"）；第一格就发不出去时 `finish_run(id, false)`（失败本身由 `Ran::Failed` 报，不留半条进度）；关文档 `clear_document` 一并清。
- **文案**（`chrome/status_bar.rs`，`CellCount.run: Option<CellRun>`，紧跟"第 N 格执行中"段）：在跑 `已跑 3/6`（`Tone::Info`）；停下 `已跑 3/6 · 已停止`（`Tone::Warning`）。**不报失败原因**：完整那句（`第 4 格失败，已停止：<原文>`）在日志与失败卡上，状态栏只回答"排到哪就不跑了"。
- **与 `2/7` 是两套数**：前面那个是"光标在第几格 / 全篇共几格"，后面这个只数排进去的可执行格；两段并存、不合并（合并会让"3/6"看起来像分格结果）。
- **测试**：`editor_cell_outputs.rs` 两条（计入/封顶/跑完摘掉；停下留数、关文档才清）；`editor_gateway.rs::execute_all_hands_the_cells_out_one_at_a_time` 补三处断言（开跑 `0/2`、一格终态后 `1`、整批跑完 `None`）；`editor_output_view.rs::a_batch_progress_is_reported_in_the_status_bar`（账 → 宿主 → 左段字串，含"已停止"）；`chrome.rs::status_left_reports_how_far_the_batch_has_run`（三种形态的文案与色调）。
- **同刀修掉的一处回归**：刀 D-3d 曾在 `EditorView::set_text` 里补发 `EditorViewEvent::StatusChanged`，与 `tests/host_events.rs` 钉死的"程序化写入不上报状态变化""会话恢复只报一次"冲突（两条用例一直红着）。本刀撤回该 emit：程序化整篇写入不是"用户改了状态栏要重读的事"，恢复那条路由恢复层自己发一次。
- **仍未接**：`BatchPolicy::StopOnError`（"遇错即停"开关）没接，所以生产路径上 `stopped = true` 目前只有"中途提交被拒"能触发；`runner.cancel()` 仍无出口，取消后的"已停止"等中断那刀再验。

**实际落地（刀 D-6，2026-12-05）：中断 / 停止执行接上电**
- **命令**：`editor.stop`（标题「停止执行」，动作 `run.cancel`，`MENU_ONLY`，分组 `Group::Run`）。谓词用 `has_exec` 而不是 `runnable`——取消不改文本，**只读文档里跑着的查询同样要能停**。
  - 为什么不再细到"此刻真在跑"：`UiState` 没有在途位（`Phase` 只有开/关/后台），要做得先加一位状态；本刀不造那一位，按了没有在跑的，网关如实说"没有在跑的执行"，不假装停过。
- **键位**：`ctrl-alt-enter`（与 `ctrl-enter` / `ctrl-shift-enter` 同簇，"跑"的键换 Alt 就是"停"）。取证：内核只绑 `enter` / `shift-enter` / `ctrl-enter` / `cmd-enter`（`vendor/gpui-base/src/input/base/state.rs:252-271`），全仓无人占用。
- **落点**（`editor_gateway::Entry::cancel_run`）分两步、分别如实回报，因为可停性不同：
  1. **停排程**（一定成功）：批量队列 `batch` 与逐格排程 `notebook` 两份都按文档摘掉——续跑口靠"表里没有这份文档"不再交下一条；逐格那条同时 `runner.cancel()` 并把进度账 `finish_run(id, true)` 留成"已跑 N/M · 已停止"。
  2. **中断在飞的那条**：`Entry::inflight: RefCell<HashMap<DocumentId, String>>` 记最近一次提交的句柄（提交成功即记，终态信封到账时按句柄比对着摘）。请求走 `ExecPump::cancel(document, handle)` → `ExecService::cancel(&ExecHandle)`。
- **"停不下来"照实说**（不收 `false` 当成功）：后端 `Kernel` → "Windows 内核只能重启，不能中断"；`Connection` → "数据库没有受理这次中断（可能已经跑完，或驱动不支持取消）"；`Process` → "进程没有受理"。真能否停取决于后端：源库 SQL / 进程可真中断，本地加速与联邦 DuckDB 的 `SessionHandle` 没有取消入口，内核在 Windows 上是 `Restart` 档。
- **测试**：`editor_gateway.rs::stop_asks_the_channel_to_cancel_the_run_in_flight`（句柄对得上、终态后不再发第二条）、`stop_also_drops_the_rest_of_a_batch_queue`（中断后不再交下一条）、`command_table.rs::stop_needs_an_executor_but_not_a_writable_document`（只读也要能停）、`chrome.rs` 菜单 33→34、`edit_commands.rs` 动作表 32→33 与 `run.cancel` 落点。
- **仍未接**：`run.execute-all` 遇错即停（`BatchPolicy::StopOnError`，「已停止」目前仍只有"中途提交被拒"与"用户按下停止"两条触发路径）。

**实际落地（刀 D-7，2026-12-05）：卡头摆 `In[n]` 执行序号**
- **序号归谁记**：不塞进执行契约（`ExecMeta` 没有 `execution_count`，为它加字段要动所有构造点；而序号不是"这次执行的事实"，是"这份文档的第几次执行"）。唯一发号口是格账 `CellOutputs::take_in_n(document)`：`counters: HashMap<DocumentId, u64>` 按文档各数各的，`In[1]` 起。
- **发号点**：卡被建起来那一刻——`started()`（`Started` 到账，正常路径），或后端从不发 `Started` 时的第一段 `chunk()` / 终态 `finish()`。对齐 Jupyter：`In[n]` 在执行开跑时就定下来，不是跑完才补。
- **占号规则**：失败 / 取消都占号（下一格是 `In[n+1]`）；同一格重跑换新卡也就换新号；`clear_document` **不回零**——那是会话计数，不是"当前有几张卡"。
- **摆在哪**：`CellOutput.in_n: Option<u64>`（不放进 `CellState::Done`——`In[n]` 是执行身份，失败卡也占号，塞进 `Done` 会让失败卡永远没有号）；`CellCard.header` 前置成 `In [3] · 第 1 格 · 完成 · 120 ms`。
- **测试**：`editor_cell_outputs::tests::in_n_is_a_per_document_counter_that_survives_reruns_and_failures`（受理即占号、失败占号、重跑换号、跨文档各记、清输出不回零）；`editor_output_view.rs::cells_mode_stacks_one_card_per_cell` 断言卡头按执行先后（不是格号）带 `In [1]` / `In [2]`。
- **跑着的格子也带号**：卡头对**所有状态**都取 `cell.in_n()`（`CellCard::of` 第 105 行的 `match` 在状态分流之前就拼好前缀），所以「执行中」卡头是 `In [3] · 第 1 格 · 执行中`，不是只写「执行中」。
- **仍未接**：`NotebookRunner` 自己那份 `executed` 记账仍留着（只有它自己的测试读，序号真相在格账这一份）。

**实际落地（刀 D-8，2026-12-05）：「遇错即停」开关**
- **只给出口，不改默认**：默认仍是 `BatchPolicy::ContinueOnError`（一格失败照跑下一格）——把默认改成 Jupyter 的"停"是产品裁决，不能用一刀功能顺手改掉既有行为。开关打开才 `BatchPolicy::from_stop_on_failure(true)`。
- **落点选菜单 + 命令面板**（`PALETTE_AND_MENU`），**不占工具栏目录位**：`ToolbarItemId` 是持久化布局的目录，加第 15 项会动用户已经排好的布局（要迁移）。菜单侧用 `Item.toggled` 表达勾选态（`menu.rs` 按 id 从 `UiState.stop_on_error` 取），语义对齐 DBeaver 的「出错时停止」。
- **状态归宿主**：`UiState.stop_on_error` 只是面板快照，真相在网关 `Entry::stop_on_error: RefCell<HashMap<DocumentId, bool>>`——跟着文档走，切标签不串台；`run.toggle-stop-on-error` 在 `run_command` 里拦截，**不产生执行请求**，回写面板走 `window.defer`（与 `sql.tx` 同一个"不能在分发栈里改会话快照"的坑）。
- **谓词**：用 `has_exec`（没有执行器就没得停），与「停止执行」一致；只读文档里也能拨。键位不给（一次性动作，不是高频操作）。
- **测试**：`command_table.rs::stop_on_error_needs_an_executor_and_lands_in_the_menu_and_palette`（谓词 + 两处落点）；`chrome.rs::the_stop_on_error_switch_shows_its_checked_state_in_the_run_section`（勾选态随 `UiState` 翻、无执行器置灰）；`editor_gateway.rs::stop_on_error_makes_run_all_stop_at_the_first_failure`（真链路：拨开 → 全部运行 → 首格失败 → 第二格不再提交，进度账 `done=1, stopped=true`）。
- **仍未接**：开关只在会话内存里，不落盘进设置项（重开就回默认关）；工具栏没有可见位。

---

## 5. `.rdsnote` 编解码：三选一（需拍板 D2）

`# %%` 文本形态能承载的：格序、`[lang]`、标题（`cell_scan` 已解析）。**载不了的两项**：`CellFile.id`、`CellFile.execution_source`（`cell.rs` 的 v2 字段）。不处理就是"打开→保存→再打开，执行源从 `Kernel(x)` 静默变回默认"。

| 方案 | 做法 | 收益 | 代价 |
|---|---|---|---|
| **A 属性语法（推荐）** | 分隔行扩展：`# %% [sql] {id=a1b2 via=conn:prod} 取数` | 无损往返；文本形态是唯一真相；`.rdsnote` 保存为 v2 JSON 时 id/via 不丢 | 要改 `cell_scan` 的解析（现在遇 `{` 当标题的一部分）+ 双向 codec + 往返测试；对不认识 `{}` 的读者（纯 Python 脚本）是注释，无副作用 |
| B 不转换 | `.rdsnote` 正文继续是 JSON，按 `# %%` 只有 1 格、不可分格执行 | 零改动 | 笔记格式与执行链彻底脱节，"分析模式能跑"对自家笔记格式不成立 |
| C 打开即转文本、禁保存 | 只读渲染，另存为 `.py` 提示迁移 | 简单 | 丢掉编辑能力，等于废掉 `.rdsnote` |

推荐 A。附带一条硬要求：**A 落地前，打开 `.rdsnote` 必须先 `cell::parse` 再渲染成 `# %%` 文本**（现在是 JSON 原文，`editor_adapter.rs:941`），否则"分格"对自家格式永远是 1/1。

---

## 6. 切片与验收

### 刀 18：内核后端 + 单格跑通（不含逐格存储）

**文件**

| 文件 | 动作 |
|---|---|
| `crates/editor/services/src/kernel/backend.rs` | 新建：`KernelBackend` / `Slot` / `Router` + 内联单测（用假 `KernelSession` 替身，见下） |
| `crates/editor/services/src/kernel/mod.rs` | `pub mod backend;` + re-export |
| `crates/app/src/editor_ports/exec.rs` | 注册第三后端；`assemble_exec` 多收 `specs`（§4.2-A） |
| `crates/app/src/editor_adapter.rs` | `run_cell` + 语言→目标翻译表 |
| `crates/app/src/editor_run.rs` | `cell_at` + `RunScope::{Cell, Cells}` 两档 + `run.*` 在 Cells 形态的路由 |
| `crates/app/src/editor_exec_pump.rs` | `Chunk` 按 handle 追加（先写进单槽 `Captured` 也行，存储留刀 19） |

**`Router` 的可测性**：`KernelClient` 依赖真实进程，单测不启 Python。落法：把"事件源"抽象成 `mpsc::UnboundedReceiver<KernelEventEnvelope>` 的注入点（`Slot` 构造时可由测试直接塞一个 channel），路由与认领协议就能纯单测覆盖：

1. 事件早于 `claim` 到达 → 认领后按序补发，不丢。
2. `msg_id` 不匹配的事件被丢弃（上一单元迟到）。
3. `Failed` → 当次 `run` 收 `Err`，槽被摘。
4. `ExecuteReply{abort}` → `Outcome::Cancelled`。
5. `Error` + 空 traceback → `error_text` 兜底非空。
6. `Restart` 计划下 `cancel` 返回 `false` 且给 notice 文案。

**验收**

- `cargo test -p rds-editor-services -p rds-app -j 1` 全绿。
- `tools/editor-gates.ps1` 8/8 PASS（新增文件计入 242+ 行数扫描；`backend.rs` 若 > 500 行必须写双头）。
- `cargo check -p rds-app` exit 0。
- 真机项（**按项目纪律不代做，列给用户**）：一份含 `# %% [python]` 的 Cells 文档，`ctrl-enter` 后底部出现输出；同一文档连跑两格看是否串味。

### 刀 19：逐格输出 + 全部运行

| 文件 | 动作 |
|---|---|
| `crates/app/src/editor_cell_outputs.rs` | 新建：`CellOutputs` / `CellOutput` / `CellState` / 指纹 |
| `crates/app/src/editor_exec_pump.rs` | `Started`/`Chunk`/`Finished` 三路都按 handle 写格存储；`HostRef::Cells` 注册与新宿主 resync |
| `crates/app/src/editor_cell_output_view.rs` | 新建：卡片栈（卡头：`第 N 格 · In[n] · 耗时 · 折叠 · 跳格`，正文走 `editor_ui::notebook::output::render`，陈旧徽标） |
| `crates/app/src/editor_adapter.rs` / 网关 | `run_cells_all` + `NotebookRunner` 接线 + `advance_sink` 两用 |
| `crates/editor/ui/src/chrome/status_bar.rs` | `CellCount.running`（刀 D-3e；`Tone::Info` 取 `colors.info`） |

**验收**

- 单测：指纹判陈旧（改第 1 格不影响第 2 格卡片归属）；`StopOnError` 在 `Error` 后 `Stop`、`ContinueOnError` 继续；取消后 `Stop::Cancelled` 汇总文案。
- 门禁 8/8；`panel/view/mod.rs` 不得再涨（1173 → 本刀不该动它）。
- 真机项：7 格文档全跑，看卡片顺序与状态栏 `n/7`；改一格再跑，看陈旧徽标。

### 刀 20：`.rdsnote` 往返（依赖 D2 拍板）

- `crates/editor/model/src/cell_scan.rs`：分隔行可选属性块 `{id=…, via=…}` 解析（未知键原样保留，不猜）。
- `crates/editor/model/src/cell.rs`：`NotebookFile ↔ # %% 文本` 双向 codec（v1/v2 都要能进文本）。
- `crates/app/src/editor_adapter.rs:941`：打开 `.rdsnote` 改为 parse → 文本；保存时反向序列化。
- 验收：一份 v2 笔记（含 `via=conn:prod` 与指定 id）→ 打开 → 不动内容 → 保存 → 逐字段 diff 一致。

---

## 7. 需拍板的三件事

| 编号 | 问题 | 方案建议 |
|---|---|---|
| **D1** | 逐格输出放哪 | 底部按格卡片栈（A）。内联卡片要换渲染器，另立项 |
| **D2** | `.rdsnote` 与 `# %%` 共存 | 分隔行属性语法 A（无损往返） |
| **D3** | Windows 上 signal 内核的"中断 = 重启" | 如实报错 + 提示，不自动重启（自动重启会静默丢内核态） |

D3 若不接受，替代是"中断即重启 + 显式通知条 + 变量丢失警告"，但那需要内核态快照（`%who` 之类）才有意义，属更大一刀。

---

## 8. 本方案明确不做

| 项 | 理由 |
|---|---|
| 格下内联输出块 | 要换"每格一个源码块"的单元格列表渲染器，与 `# %%` 单编辑器口径互斥，独立立项 |
| 输出持久化进 `.rdsnote` / `.ipynb` | Jupyter 语义里输出是"执行痕迹"不是"源"，持久化要连 `execution_count` 一起设计 |
| 变量浏览器 / 调试器 | 依赖内核 introspection 通道，与执行接线不是一条线 |
| 多内核并行（同文档同时跑 Python + R） | 排程器现在是单飞；多内核并行要先解决"输出归属多个内核"的卡片编号问题 |
| `input()` 交互输入框 | 刀 18 自动回送空串 + 提示，交互输入单独立项 |
| 大输出截断策略 | `RichOutput::Bytes` 会整块进 `Envelope`；单格上限（建议图片 > 8 MB 只留 `text/plain` 兜底）留到有真实大图样本再定阈值 |

---

## 9. 一句话回顾每条线的"接在哪"

| 线 | 接点 | 现有代码是否够用 |
|---|---|---|
| 命令/键位 | `run.execute` / `run.execute-all` 在 Cells 形态改路由 | 够（键位已绑） |
| 取格 | `cell_scan::index_at` | 够（刀 17） |
| 目标解析 | `resolve_kernel` / `bind.exec()` | 够 |
| 提交 | `EditorAdapter::run_cell` | 新增，闸序复用 `run_on_flagged` |
| 排程 | `ExecRuntime` + `NotebookRunner` | 够（后者第一次被调用） |
| 内核 | `KernelClient` + `protocol.rs` | 够（第一次被实例化） |
| 后端 | `KernelBackend` | 新增 |
| 事件 | `ExecEvent::Chunk{handle}` | 够（`handle()` 已存在） |
| 输出存储 | `CellOutputs` | 新增（现有 store 是文档单槽） |
| 呈现 | `CellOutputHost` 卡片栈 | 新增（`notebook::output::render(&Outcome) -> Lines` 可复用，`output.rs:46`） |
| 笔记格式 | `cell.rs` 双向 codec | 新增（D2 之后） |
