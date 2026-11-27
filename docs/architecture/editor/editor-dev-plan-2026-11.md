# 编辑器模块开发计划（M0–M7）

> 依据：`editor-design-optimal-2026-11.md`（目标态 v3）。本文只回答「按什么顺序做、每步怎么算完成」。
> 口径（2026-11-28 确认）：
> 1. **行数不是门禁**。判据是「一个文件一个责任」：文件头一行 `// 责任: <一句话>`；500 行只是建议值，>1,200 行才硬拦。
> 2. **旧 `rds-editor` 不保留**：不做空壳、不做 facade。M5 一次性把 `app`/`workbench` 切到新 crate，M6 删除目录。
> 3. 每任务一个 commit；每阶段末一个验收 commit（含门禁输出摘要）。
> 4. 编译一律 `-j 1`（双构建必 OOM）；测试用 `--test-threads=1`。
> 5. 进度台账：`editor-progress.md`（同目录），任务完成即写 commit + 证据。

## 0 阶段与总览

| 阶段 | 内容 | 任务数 | 专注日 | 完成判据（一句话） |
|---|---|---|---|---|
| M0 | 四 crate 骨架 + L5 门禁 | 4 | 1 | 门禁脚本能跑，模型 crate 能 `cargo check` |
| M1 | `model`：spec / session / contract / 纯逻辑 | 10 | 4 | L1 全绿且 <1s；非法组合构造期被拒 |
| M2 | `services`：SQL / LSP / kernel / process / fs | 9 | 5 | LSP 三态与 SQL 通道各有测试；不连真库 |
| M3 | `runtime`：编排 / 队列 / 三后端 / notebook | 8 | 5 | L2 七项矩阵全绿 |
| M4 | `ui`：panel / chrome / body / notebook / adapter | 12 | 12 | 三预设 headless 断言过；执行器切换不重建 |
| M5 | `app` + `workbench` 接线（切走旧 crate） | 4 | 3 | `rds-app` 构建通过，`workbench` 不再 use `rds-editor` |
| M6 | 删旧 crate + 全量门禁收口 | 2 | 2 | `crates/editor` 不存在，门禁与既有测试通过 |
| M7 | 10 项真缺补齐 | 8 | 6 | 能力矩阵 65 项全 ✅ |

合计 **57 个任务 / 38 专注日**（±40%）。阶段之间有硬依赖，任务内部可并行。

## 1 M0 骨架与门禁（4 任务 / 1 天）

| ID | 任务 | 产出 | 完成判据 |
|---|---|---|---|
| M0-1 | 建 4 个 crate 目录与清单，注册进 workspace | `crates/editor-{model,ui,runtime,services}/Cargo.toml`；根 `Cargo.toml` members | `cargo metadata --offline` 能解析出 4 个新包 |
| M0-2 | `model/lib.rs` 空模块树 + 头注释约定 | 模块骨架 + `// 责任:` 模板 | `cargo check -p rds-editor-model -j 1` 通过 |
| M0-3 | L5 门禁脚本 | `tools/editor-gates.ps1`（7 条断言） | 脚本输出 7 行 PASS/FAIL，退出码可用于 CI |
| M0-4 | 命令表与验收说明 | 本文 §12 | 任一人照命令表能在隔离树跑通 |

**门禁 7 条**（脚本逐条实现）：

1. `ui`/`model` 中 `"sql"|"analysis"|"general"` 字面串做分支 → 0（白名单：`spec/preset.rs`、测试夹具）
2. 依赖方向：`editor-ui` 的 `Cargo.toml` 不含 `rds-editor-runtime`、`duckdb`、`database`、`engine`；`rds-editor-model` 不含 `gpui`、`tokio`；**除 `rds-app` 外任何 crate 不得依赖 `editor_*`**（依赖表与 `use` 两条都查）
3. `block_on(` 在 `ui`/`model` → 0
4. 硬编码颜色（`rgb(`/`rgba(`/`#RRGGBB`/`0x` 颜色常量）→ 0
5. `unwrap(`/`expect(` 只允许出现在白名单文件
6. `pub use` 兼容层 → 0（每 crate `lib.rs` 只 `pub mod`）
7. 文件 >1,200 行 → 0；500–1,200 行必须有 `// 责任:` 与 `// 不拆理由:`

## 2 M1 `model`（10 任务 / 4 天）

| ID | 任务 | 主要来源 | 判据 |
|---|---|---|---|
| M1-1 | `ids` + `doc` + `store`（文档身份与元数据） | `core/service.rs`(1,023) | 打开/关闭/激活/重命名/rev/dirty 单测通过 |
| M1-2 | `spec` + `spec/preset`（取代 `core/mode.rs`） | `core/model.rs`(284)、`core/mode.rs`(676) | 三预设构造成功；`from_key` 类兼容函数不存在 |
| M1-3 | `session`：`SessionBind`/`ExecTarget`/`Presentation` | 新增（替代 `connection_binding`） | 默认值表 6 行各有断言；5 类非法组合构造失败 |
| M1-4 | `cell` + `.rdsnote` schema | `notebook/cell.rs`(712) | 往返序列化一致；`execution_source: null` 可解析 |
| M1-5 | `text`：偏移/行列/选区规范化（含列选数据侧） | `support/edit.rs`(265) | 行列↔偏移双向等价；多行块选边界正确 |
| M1-6 | `fold` + `indent` | `support/fold.rs`(551)、`indent.rs`(138) | 候选纯函数对 5 类结构（括号/`CASE`/`BEGIN`/注释/字面量）各有用例 |
| M1-7 | `command` + `lang`（profile / registry） | `support/commands.rs`(104) | 谓词表可枚举；`LspPolicy::Off` 时能力位正确 |
| M1-8 | `contract`（exec / lsp / svc 三个 trait 文件） | 17 个 `pub trait` 收敛 | 每个 trait 只有一份定义；无空方法占位 |
| M1-9 | `result` + `limits` + `diff` | `exec/{changes,editability}`、`core/limits.rs` | 档位三档判定正确；`DiffInput` 能接 `VersionDiffSeed` |
| M1-10 | L1 测试套 | — | `cargo test -p rds-editor-model -j 1` 全绿，<1s |

**契约冻结点**：M1-10 完成即宣布 `contract` 冻结；M4 期间若需变更，先回 M1 改并重跑。

## 3 M2 `services`（9 任务 / 5 天）

| ID | 任务 | 来源 | 判据 |
|---|---|---|---|
| M2-1 | `lsp/client` + `positions` + `caps` | `lsp/client.rs`(750)、`frame.rs`(229) | UTF-16↔字节换算有边界用例；caps→能力位有表 |
| M2-2 | `lsp/launch` + 池化（`Off` 语义） | `lsp/host.rs`(306)、`bridge.rs`(736) | 未启用/启动中/就绪/已降级 四态可观测 |
| M2-3 | `sql/channel` + `executor` + `federation` | `exec/channel.rs`(354)、`ports/editor_exec/*` | 三通道选择有测试；写源库拦截判据单一实现 |
| M2-4 | `sql/metadata` + `completion` | `support/sources.rs`(341)、`ports/editor_completion.rs`(1,250) | 缓存未命中回落有测试；TTL 过期重载有测试 |
| M2-5 | `sql/format`（格式化 + 转译计划） | `support/{format,translate,scan}.rs`(1,241) | 有选区只动选区；未绑定连接时拒绝转译并说明 |
| M2-6 | `kernel`（客户端 + protocol） | `notebook/kernel.rs`(205) | 消息往返可解析；中断不支持时返回可读错误 |
| M2-7 | `process` + `job`（Windows 树杀） | `exec/env.rs`(217)、`preflight.rs`(334) | 子进程树被杀；退出码/编码正确 |
| M2-8 | `process/env` + `fs`（persist/encoding） | `ports/editor_env.rs`(747)、`support/persist.rs`(489) | 解释器探测顺序可断言；外部修改检测有测试 |
| M2-9 | L4 契约一致性测试 | — | 同一 DTO 出现两份即失败；实现方签名对齐 |

## 4 M3 `runtime`（8 任务 / 5 天）

| ID | 任务 | 判据 |
|---|---|---|
| M3-1 | `ExecService` 骨架 + `FakeBackend` | 能提交、能收事件、能取消 |
| M3-2 | `queue`（保序 + 并发上限） | 乱序提交仍按序执行；超限排队 |
| M3-3 | `dispatch` + `event` 归一 | 三种后端产出的 `ExecEvent` 形状一致（进度/首批/追加/错误/结束） |
| M3-4 | `cancel` + 超时 + `policy`（批量不中断） | 取消三态可读；批量中途失败不影响后续 |
| M3-5 | `backend/{connection,kernel,process}` | 后端只经 contract 调用，不 import 驱动 |
| M3-6 | `notebook/runner` + `session` | run all / 中断 / 跳过失败三路径有测试 |
| M3-7 | `output/normalize` + `history` | mime 回退顺序正确；历史写入不含 UI 逻辑 |
| M3-8 | L2 矩阵测试 | 7 项（保序/上限/取消/超时/错误/首批渲染/批不中断）全绿 |

## 5 M4 `ui`（12 任务 / 12 天，按能力优先级接）

| ID | 任务 | 判据 |
|---|---|---|
| M4-1 | `panel`（mod/state/lifecycle/dispatch），公开字段 0 | 面板不持内容/执行状态；`DocumentId` 取文档 |
| M4-2 | `body` 装配 + `decorations` + `highlight` | 装饰层顺序固定；SQL 着色快照稳定 |
| M4-3 | `body/fold` + `body/inlay`（decoration 原型） | 折叠候选与 plan 一致；inlay 位置在 LSP 就绪时出现 |
| M4-4 | `body/colsel`（列编辑 + 光标动画） | 块选/多光标可用；动画可关 |
| M4-5 | `body/edit_commands`（注释/缩进/行操作） | 增删行、上下移动、注释开关各有用例 |
| M4-6 | `completion` / `hover` / `signature` / `diagnostics` 弹层 | `LspPolicy::Off` 时菜单项消失，内置源仍可用 |
| M4-7 | `chrome`（mod/toolbar/menu/status_bar） | 工具栏项由谓词算出；无手搓按钮 |
| M4-8 | `executor_picker` + `lsp_indicator` | 切换执行器不重建文档、不丢撤销栈、不改 dirty |
| M4-9 | `dialogs` | 关闭三态、保存失败、执行器不可用可复现 |
| M4-10 | `notebook`（列表/cell_card/output） | 富输出 mime 回退；单元语言 chip 与执行源一致 |
| M4-11 | `results/adapter`（≤300）+ `diff` | adapter 行数达标；diff 只读、不合并 |
| M4-12 | `quick_open` + `widgets` + L3 测试 | 三预设 headless 断言全绿 |

## 6 M5 接线（4 任务 / 3 天）

| ID | 任务 | 判据 |
|---|---|---|
| M5-1 | `app/editor_wiring`：预设 + 注入 7 个 port | 一张注入表可读；`ui` 内无兜底构造 |
| M5-2 | `app/editor_adapter`：`open_document`/`run_all`/`focus`/`reveal` | 导航「查看数据」路径可走通 |
| M5-3 | `workbench` 适配：改 use、切依赖、删旧调用 | `cargo test -p rds-workbench -j 1` 通过；`rds-editor` 不在依赖里 |
| M5-4 | `app/editor_keys`：键位收拢 | 键位只在一处映射 |

## 7 M6 删除与收口（2 任务 / 2 天）

| ID | 任务 | 判据 |
|---|---|---|
| M6-1 | 删 `crates/editor` 目录 + 注册 + 依赖 | 目录不存在；`git grep rds-editor` 为 0 |
| M6-2 | 全量门禁 + 文档收口 | `cargo build -p rds-app -j 1` 通过；7 条门禁全 PASS；映射表标完成 |

## 8 M7 能力补齐（8 任务 / 6 天）

| ID | 任务 | 判据 |
|---|---|---|
| M7-1 | 只读锁 | 只读文档键盘输入无效、UI 明示原因 |
| M7-2 | 增删行（结果集就地编辑二期） | 增/删行走事务，失败回滚 |
| M7-3 | 符号 / 重命名 | 符号列表来自 LSP；rename 冲突可读 |
| M7-4 | inlay 落地（Q1 决议后） | 虚文本不参与光标与撤销 |
| M7-5 | 光标动画 | 可全局关闭；关闭后无残留 |
| M7-6 | 列类型化编辑器 | 单元格按列类型校验，错误可读 |
| M7-7 | 结果会话恢复 + 独立表浏览 | 重开文档恢复结果集；表可单独浏览 |
| M7-8 | 变量浏览器 + `.ipynb` 进出 | `.ipynb` 往返不丢单元；变量来自内核 |

## 9 进度跟踪机制

1. **台账**：`editor-progress.md` 每个任务一行；状态只有三种：`未开始` / `进行中` / `完成`。
2. **完成即写**：任务完成时同一 commit 里更新台账，写 `commit` 与一行证据（命令 + 结果摘要），不写「已完成」这种无证据的话。
3. **阶段验收**：每阶段末跑门禁 + 该 crate 测试，把输出摘要写进台账「阶段验收」小节。
4. **进度口径**（对外只报两个数）：
   - 任务完成率 `n/57`
   - 能力矩阵项完成率 `✅/65`
5. **每轮同步**：每次对话结束我给一次当前进度（任务数 + 未通过项 + 下一个要做的任务）。

## 10 熔断条件（超了就停，不硬推）

| 条件 | 触发后动作 |
|---|---|
| M1 超过 6 天 | 停下来重审契约（大概率是 `contract` 收得太宽） |
| M4 超过 15 天 | 自查是否在「搬旧代码」而不是「按新结构写」 |
| M4 期间 `model/contract` 变更 >3 次 | 判定 M1 冻结失败，回 M1 重跑 L1 |
| 任一阶段测试红超过 2 天 | 停止加新功能，先把红修绿 |

## 11 第一件事（M0 的具体起手）

1. 在隔离树 `D:\RdataStation\RDS\RdataStation-v2-editor` 上做（分支 `feat/editor-refactor`，不动主树）。
2. 建目录与清单 → 注册 workspace → 建 `model/lib.rs` 骨架 → 写 `tools/editor-gates.ps1`。
3. 跑 `cargo metadata --offline`、`cargo check -p rds-editor-model -j 1`、`tools/editor-gates.ps1` 三件，输出写进台账。
4. 一个 commit：`feat(editor): M0 骨架与 L5 门禁`。

## 12 命令表（每个阶段都用这几条）

前提：`Set-Location D:\RdataStation\RDS\RdataStation-v2-editor`（隔离树，不是主树）。
`-j 1` 是硬约束（本机 15.8GB/8 核，双构建会 OOM / 链接器 `STATUS_STACK_BUFFER_OVERRUN`）。

| 用途 | 命令 | 说明 |
|---|---|---|
| 清单与依赖解析（不编译） | `cargo metadata --offline --format-version 1` | 唯一能证明"包已进 workspace 且依赖可解析"的便宜手段 |
| 单 crate 编译检查 | `cargo check -p rds-editor-model -j 1` | 换成 `-ui` / `-runtime` / `-services` 逐个来 |
| 单 crate 测试 | `cargo test -p rds-editor-model -j 1 -- --test-threads=1` | 测试要确定性，不开并行 |
| L5 七条门禁 | `pwsh -NoProfile -File .\tools\editor-gates.ps1` | 退出码 0/1，可直接给 CI；先跑它再跑编译 |
| 全量验收（M5/M6） | `cargo build -p rds-app -j 1` | **不要用** `cargo check --workspace`：duckdb 链接与内存会失败，见设计文档 §18.1 |

门禁脚本自带反证探针的用法（改了脚本必须重跑一遍）：临时放一个故意违规的 `.rs` 到 `crates/editor-ui/src/`，确认对应编号变 FAIL，然后删掉它、确认回到全 PASS。人为造违规、看它真抓不抓，是这套门禁唯一可信的验证方式。

