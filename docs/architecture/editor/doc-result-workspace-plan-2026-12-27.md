# 文档作用域结果工作区 · 实施清单（2026-12-27）

> 依据：`result-set-discussion-minutes-2026-12-27.md` 第 13 节（D17–D21，定稿提交 `fc22b234`）+ 2026-12-27 讨论拍板。
> 本文件是**施工清单与核查记录**，不是新的产品方案；产品口径以纪要第 13 节和本文件第 1 节为准。
> 最近更新：2026-12-27 19:15（刀 2 已提交 `27b2fa2b`）。Git 现场以第 7 节为准，提交前需重新 `git status` / `git log` 核验（存在并行 worktree）。
> **行号警告**：第 2 节的源码行号基于 `a5a13e68`（result_panel 列浏览器重构）之前的旧提交，该提交已大改 `result_panel`；刀 3 动刀前必须重读磁盘现状，不得按旧行号定位。

---

## 1. 已拍板口径（不再重复讨论）

1. **一个编辑器 Tab = 一个 `DocumentId` = 一个会话/工作区聚合根**。文档记录关联模式（通用 / SQL / 分析）、连接会话绑定（数据库会话 / LSP；连接本体全局，Tab 只持会话绑定，关 Tab 不断全局连接）、文件元数据。
2. 纵向结构固定为：**工具栏 — 编辑区 — 编辑器状态栏 — 文档结果区**。`EditorView`（含前三段）保留不动；重做的是下半「文档结果区」。
3. 文档结果区内部用**真 gpui-kit 内层 `DockArea`** 承载多个结果页 + 一个累积输出页；第一版只保证中央区多页签的切换 / 关闭 / 可选重排，不承诺左右下 Dock 放置与跨 DockArea 拖放。
4. **物理分离、完整重写、不留旧设计与兼容双轨**：旧的结果集内嵌 TabBar（`result_panel/src/sets.rs` 那层）由内层 Dock 页签取代；两套 Host（SQL 的 `EditorResultHost` 与非 SQL 的 `EditorOutputHost`）合一。**表格内核（网格 / 筛选 / 右栏 / 状态栏 / 导出 / 编辑 / 分析 / 数据槽 / 列偏好）保留，不重写。**
5. **实体策略 A**：每个打开的结果页保留一个活对象（`Entity<ResultPanel>` 及该页表格状态），手动关闭才释放；不做自动 LRU 淘汰，内存靠既有行预算 / spill 与页数量保护。
6. **重跑语义对齐 DBeaver**：默认替换当前活动结果页；**钉住的结果页重跑自动新开**，并在页签右键 / 结果工具栏提供显式「新结果页」入口（两者都要）。
7. **失败 / 输出采用方案甲**：单一累积「输出」页，消息 / 错误 / 非表格回执都追加进日志（错误红色、失败自动切换定位），旧成功结果页保留；不设独立错误 Tab。分析文档的 cells 卡片栈作为输出页的一种内容形态。
8. **执行中关 Tab 选 A**：弹确认（取消并关闭 / 继续等待）；先核实驱动取消能力，不支持时明确提示「关闭 UI 不保证源库查询立即停止」；第一版不做后台保留查询。
9. **持久化边界**：内层工作区是 Tab 存活期内存态，**不接 `PanelRegistry` 持久化、不 `dump/load` 布局**，关 Tab 即销毁；**保留列偏好**（列宽 / 冻结 / 显隐等既有设置与存档通道），只砍工作区布局存档。
10. 通用文档统一进同一容器：SQL = 结果页 + 输出页；分析 / 可运行文本 = 输出页（cells 卡片栈 + 日志）；纯文本无可运行项不挂载结果区。
11. 本期不做：OS detach / 独立窗口、右栏全局 Dock 化、引入 dockspace 作为主依赖、结果集自动全量落库、工作区布局跨重启恢复。

---

## 2. 现状核查（2026-12-27 实测，本地 vendor 1.1.0；行号待刀 3 重读）

### 2.1 宿主与渲染

- `crates/app/src/editor_result_view.rs`
  - `EditorResultHost`（旧 struct 约 `:260`，`new` 约 `:345`）同时实现外层全局 Dock 的 `BasePanel`（约 `:1199`，`panel_name()` 固定 `"editor"`，注释说明换名会丢持久化分组——**外层面板名保持 `"editor"` 不变**）与组件层 `Panel`（约 `:1223`，标题 / 脏点 / zoom 委托 `EditorView`）。
  - `render`（约 `:1261`）当前用 `v_resizable("editor-result-split")` 组合：上 `edit_area`（`Entity<EditorView>`，约 `:1287-1294`），下**单个** `self.panel: Entity<ResultPanel>`（约 `:1288`、`:1304-1315`）；`has_content()` 为假时不挂分割（约 `:1295`、`:1324-1326`）。分割高度 `height: Rc<Cell<f32>>`（rem，约 `:274`）与 `split_state`（约 `:278`）为文档内存态，保留。
  - 宿主还持有：`queue: ResultActionQueue`、`store: Rc<RefCell<EditorResultStore>>`、`main_grid/group_grid`、`exec_sink`、`edit_inputs`、各 IO / 引擎 / 洞察端口、`fetching` 在途集合、分析任务与暂停卡状态（约 `:260-337`）。
- `crates/app/src/editor_output_view.rs`：`EditorOutputHost`（旧 struct 约 `:159`，`new` 约 `:185`，`resync` 约 `:323`，`BasePanel` 约 `:644`、组件 `Panel` 约 `:665`、`Render` 约 `:700`）承载非 SQL 文档；含 `OutputSnapshot`（约 `:56`）、`CellCard`（约 `:86`）与 `with_cells`（约 `:251`，接 `CellOutputs`）。**合并时迁移其渲染与 cells 接线，不删能力。**
- `crates/app/src/editor_gateway.rs`
  - 创建分支（旧约 `:1829-1932`）：`is_sql` 建 `EditorResultHost` 入 `self.panels`（约 `:1860-1903`）并 `outputs.remove`；否则 `panels.remove`，`has_output` 时建 `EditorOutputHost` 入 `self.outputs`（约 `:1921-1928`），再否则移除（约 `:1929-1931`）。**两张 HashMap 二选一，是合一的主要改动点。**
  - 外层挂载 `mount`（旧约 `:2367`），约 `:2392` 注释提示 `add_panel_view` 不查重（同文档挂两次会生两个节点），约 `:2397` `area.add_panel_view(panel, Center, None, window, cx)`。
  - 关闭链路：`close_inner`（旧约 `:576`）、`unmount`（旧约 `:627`）、`close`（旧约 `:2552`）。

### 2.2 数据槽与输出

- `crates/app/src/editor_result_store.rs`
  - `EditorResultStore`（旧约 `:119-127`）：`store: ResultStore`（result_panel 多结果槽）、`outputs: HashMap<DocumentId, Captured>`（**每文档仅最后一条、覆盖写**，约 `:122`）、`last: HashMap<DocumentId, Latest>`、`commit`。
  - `record`（旧约 `:144-229`）语义：`Grouping/Count/NoSet` 不落槽；非表格非错误回执写 `outputs` 卡（约 `:165-172`）；Append 失败 `Skipped`（约 `:176-178`）；K9b 写回重读失败转 `RefreshStale`（约 `:183-198`）；**主查询失败不占结果槽、落 `outputs` 卡、旧网格保留**（约 `:200-210`）；表格 `store.push`（约 `:220`），成功后清 `outputs`（约 `:225`）。
  - 访问器：`clear`（约 `:340`）、`output`（约 `:355`）、`latest`（约 `:360`）、`active`（约 `:375`）。
  - `DocumentId` 来源：`editor_model::ids::DocumentId`（约 `:22`）。
- 现状断链（必须随方案甲修复，**不得直接删测试**）：`editor_result_view.rs` 的 `resync`（旧约 `:871-905`）只同步 `store.store()` 与 `panel.sync`，未投影 `store.output()/latest()`；红测试 `a_failed_entry_projects_an_error_card_without_grid` 与现行「失败落卡、旧网格保留」语义不一致。按方案甲重写该测试为「失败追加到累积输出页 + 旧结果页保留 + 自动切输出页」。

### 2.3 旧结果标签条（待删的「壳」）

- `crates/result_panel/src/sets.rs`：`editor-result-sets` `TabBar`（旧约 `:304-313`，Medium / `track_scroll` / `menu` / `selected_index` / `on_click` / 可选 `on_reorder`），每个 tab 含类型图标、失败点、钉住图标（约 `:204-238`）、右键菜单（分析 / 进入分析引擎 / 重命名 / 钉住 / 关闭，约 `:260-300`），外层 `editor-result-tabs` 容器（约 `:320-325`）。
- 调用点：`crates/result_panel/src/panel/render.rs` 构造 tabs（旧约 `:108-166`，`result_sets::render` 约 `:154`），动作经 `self.queue` 发 `ResultRequest::{SelectSet,CloseSet,MoveSet,TogglePin,BeginRename,CommitRename,CancelRename,EnterEngine}`。
- **删除原则**：标签 UI 与 `TabActions/ResultSetTab` 中仅服务旧条的部分在动作迁移完成后删除；右键菜单的业务动作（分析、引擎、重命名、钉住、关闭、重排）必须迁移到内层 Dock 页签菜单 / 工作区命令，不得随 UI 一起丢失。`store/` 数据槽与 `panel/` 内核保留。
- 注意：`a5a13e68` 已对 `result_panel` 做列浏览器重构（column_browser / sidebars / tabs / events / lifecycle / data / mod / ports / ui / grid / tests），刀 3 先 `git show a5a13e68 --stat` 再读磁盘现状。

### 2.4 DockArea 嵌套 API（已读本地 vendor 1.1.0，刀 2 已按此落地并测试通过）

- 构造（生产范本 `crates/workbench/src/view/workspace.rs:727` 起）：
  `let (area, skin) = DockSkin::dock_area("workspace", Some(1), window, cx);`
  随后 `skin.set_close_button_visible(true, cx)`、`skin.set_toggle_button_visible(false, cx)`；`area.update(cx, |a, window, cx| a.set_center(DockLayout::tabs().panel_view(handle, cx), window, cx))`，激活用 `area.select_panel(id, window, cx)`。
- 实体与 API（`vendor/gpui-kit-1.1.0/crates/base/src/dock/dock_area.rs`）：
  - `DockArea::new(id, version, window, cx)`（约 `:131`）内部仅 `PanelRegistry::init(cx)`。
  - `add_panel::<P: Panel>(Entity<P>, Placement, size, window, cx)`（约 `:498`）/ `add_panel_view(Arc<dyn PanelView>, …)`（约 `:516`）；同 `PanelId` 同区去重并选中、跨区走 `move_panel`（约 `:537-560`），**不会重复注册**；`remove_panel::<P>(Entity<P>, …)`（约 `:590`）；按 `PanelId` 的 `remove_panel_id` 为 crate 私有，故容器移除必须由调用方传具体 `Entity<P>`；`select_panel(PanelId,…)`（约 `:684`）、`panel(PanelId)->Option<&Arc<dyn PanelView>>`（约 `:253`）、`is_empty(DockPlacement,cx)`（测试已用）。
  - `DockArea` 自身 `impl Render`，`Entity<DockArea>` 可像 `Entity<EditorView>` 一样嵌入 Host 下半区。
- 纯内存：`PanelRegistry` 只是进程内「按 panel_name 重建面板」的 builder 全局表（`dock/registry.rs`，`init` 仅 `set_global`，不写盘）；**不调用 `register_panel`、不调用 `dump/load` 即无布局持久化**，满足第 1 节第 9 条。
- 面板契约：`Panel`（`dock/panel.rs:21`，`EventEmitter<PanelEvent> + Render + Focusable + panel_name`，含 `closable/zoomable/set_active/on_added_to/on_removed/dump` 默认实现）；`PanelView` 是对象安全句柄（约 `:98`），`Entity<T: Panel>` 有 blanket impl（约 `:134`）。组件层 `gpui_kit::component::dock` re-export `BasePanel`、`PanelView`、`DockArea/DockPlacement/DockSkin/DockLayout/panel_handle`（`component/src/dock/mod.rs:36-61`）；`panel_handle::<P: component::Panel>(Entity<P>) -> Arc<dyn base::PanelView>`（约 `:393`）。
- **适配缺口（刀 3/4）**：`ResultPanel` 与输出视图目前未实现 dock `Panel`；需在 app 层写薄适配器（参照 `EditorResultHost` 自身的 `BasePanel/ComponentPanel` impl），转发标题 / 关闭 / 激活 / 移除 / 焦点；不改表格内核去实现 dock trait。
- 第一版不承诺跨 DockArea 拖拽与 OS 拖出；内层 zoom 先隐藏（皮肤关闭或 `zoom_control` 返回 `None`），避免覆盖编辑器状态栏（纪要 13.2-2），容器内最大化作为后续。

### 2.5 分层与门禁

- `crates/editor/` 现有 4 个子包：`model` / `runtime` / `ui` / `services`。`rds-editor-ui`（`crates/editor/ui/Cargo.toml`）门禁②只允许 `editor_model / toolbar-ui / gpui-kit / syntect / two-face`，**不得依赖 result_panel / runtime / services / 驱动**。
- 硬约束方向（`crates/result_panel/Cargo.toml`）：**editor → result_panel → engine / gpui-kit / workbench_shell；result_panel 绝不反向依赖 editor**。
- 门禁 `tools/editor-gates.ps1` 为七条**纯静态扫描**（`pwsh -File tools/editor-gates.ps1`，退出码 0/1）：②之二全仓扫 `Cargo.toml`（除 `rds-app` 外禁依赖 `editor_*`）；②之三全仓扫 `use editor_*::`（仅豁免 `crates/app/*` 与 editor 四包目录）；⑦责任头 / 规模只扫 editor 四包。**W2 落在 `crates/app/src/editor_workspace/`，不新增 Cargo 包，是门禁明确豁免的 app 消费侧，不触发新包依赖登记与⑦规模扫描。**
- CI（`.github/workflows/ci.yml`）跑 `cargo clippy-all -j 2`（Linux+Windows）、tests job 仅非 UI crate 白名单（不含 `rds-app` / `result-panel` / `editor-*` / `workbench`）与 `ui_guard`；**CI 不跑 `editor-gates.ps1`、不跑 `cargo fmt --check`、告警不设 `-D warnings`**。
- 本地工具链固定 **rustc/cargo/rustfmt 1.100.0 stable**（`rust-toolchain.toml`，含 rustfmt/clippy），仓库无 `rustfmt.toml`。当前 `cargo fmt -p rds-app -- --check` 报约 **699 个存量文件**差异（旧版 rustfmt 风格与 1.100 默认格式漂移，连已提交的刀 1 文件也在其中）；**不得全量 `cargo fmt -p rds-app`**，只对本特性新增 / 修改文件用 `rustfmt --edition 2024` 限定格式化（刀 2 已对 `editor_workspace/` 5 文件执行，`--check` 通过；`output_log.rs` 无改动）。统一全仓 fmt 留待独立提交，不夹带进本特性。

---

## 3. 目标结构与实际落点（W2，已拍板并落地刀 1/刀 2）

**最终落点为 W2：不新建 cargo 子包，工作区作为 `rds-app` 内模块 `crates/app/src/editor_workspace/`。** 早期 W1「新建 `crates/editor/workspace/`（`rds-editor-workspace`）子包 + `ports.rs` 依赖倒置」方案**未实施、不做双轨**；W2 接线最短且处于门禁豁免的 app 消费侧，可直接装配 gpui-kit `DockArea` 并与宿主 / `ResultPanel` 实体协作。

```
EditorResultHost（app，外层 Dock 面板 + Tab 会话聚合根，panel_name 仍为 "editor"）
├─ EditorView（工具栏 / 编辑区 / 编辑器状态栏，不动）
├─ 上下 Resizable 分割（高度内存态，保留）
└─ WorkspaceDock（app 模块 editor_workspace/dock.rs，内层真 DockArea）
    ├─ ResultPage  ×N（刀3：app 适配器包 Entity<ResultPanel>，每页绑一个 SlotId）
    └─ OutputPage  ×1（刀4：app 适配器，日志 + 分析 cells 卡片栈）
```

**已落地文件（feat 分支）：**

| 文件 | 职责 | 状态 |
| --- | --- | --- |
| `crates/app/src/editor_workspace/slot.rs` | `SlotId`（单调不透明 ID，不用下标做身份）、`SlotKind::{Result,Output}`、`SlotState`、`RunDecision::{Replace,Open}`、`SlotError`、`WorkspaceSlots`（含 `MAX_RESULT_SLOTS=20`）与纯决策函数；含单测 | 刀 1 `7823ef79` |
| `crates/app/src/editor_workspace/output_log.rs` | `OutputLevel`、`OutputEntry`、`OutputLog`（`VecDeque` 环形，`DEFAULT_OUTPUT_CAPACITY=500`）、`last_error_seq`；含单测 | 刀 1 `7823ef79` |
| `crates/app/src/editor_workspace/dock.rs` | `WorkspaceDock`（普通结构，非 Entity）：持有 `Entity<DockArea>` 与 `SlotId↔PanelId` 双向映射；`new/area/len/is_empty/contains_slot/panel_id/slot_of_panel/slots/attach_page/select_slot/remove_page/forget_slot` | 刀 2 `27b2fa2b` |
| `crates/app/src/editor_workspace/mod.rs` | 模块门面、文档与 re-export（`WorkspaceDock`、槽位与日志类型） | 刀 1/刀 2 |
| `crates/app/tests/editor_workspace_dock.rs` | headless 集成测试 `dock_attaches_selects_and_removes_pages`（最小 `ProbePage` 实现 dock `Panel` + 组件 `Panel`） | 刀 2 `27b2fa2b` |
| `crates/app/src/lib.rs` | `pub mod editor_workspace;`（app lib 顶部有 `#![allow(dead_code)]`，未接线项不阻塞编译） | 刀 1 |

**刀 3/刀 4 待新增的 app 层适配器（不在 `editor_workspace/` 内堆砌宿主逻辑）：**

- `ResultPagePanel` / `OutputPagePanel`：实现 dock `Panel`（+ 组件层标题），分别持有 `Entity<ResultPanel>` 与输出视图（迁移 `EditorOutputHost` 的 `OutputSnapshot/CellCard` 渲染与 `CellOutputs` 接线）。
- `EditorResultHost` 保留为唯一外层 Host：持有 `WorkspaceDock`、`EditorResultStore`、执行泵 / 端口 / 订阅；render 下半由单个 `ResultPanel` 换成 `WorkspaceDock`；`EditorOutputHost` 取消独立外层身份，能力并入 `OutputPagePanel`。
- `editor_gateway.rs`：`panels` 与 `outputs` 合并为 `HashMap<DocumentId, Entity<EditorResultHost>>`；按 `DocPreset`（SQL / Analysis / Text）决定初始页集合；`mount/unmount/close` 走统一生命周期。
- `EditorResultStore`：`outputs` 覆盖卡改为向 `OutputLog` 追加（或由 workspace 持有日志、store 只发回执事件——刀 4 落地时按订阅拓扑二选一，优先让 store 保持纯数据、workspace / 输出页负责投影）。

---

## 4. 关键语义与接线

### 4.1 槽模型与多活实体（策略 A）

- 数据槽仍集中在 `ResultStore`（按 `DocumentId`，内部 `usize` index）；新 `SlotId` 与 store index 之间由工作区维护映射，避免用下标当 UI 身份。
- 现状「1 文档 1 个 `ResultPanel` + 内部多 set 标签」改为「1 文档 N 个结果页实体，每页一个 `ResultPanel`，绑定一个 `SlotId`」。
- 现状 Host 级单例的 `main_grid/group_grid`、`ResultActionQueue`、`_panel_sub` 要按页归属：
  - 每页自建该页 `TableState`（网格）与面板订阅；`ResultActionQueue` 可每页一个，Host/workspace 统一 drain 后经既有 `exec_sink`（旧 `editor_result_view.rs:290`、gateway 旧 `:1862`）提交；若 `ResultRequest` 未带槽位标识，需扩展载荷携带 `DocumentId + SlotId`（内核小改，非兼容层）。
  - `resync` 从「同步整个 store + active index」改为「按当前活动页 / 回执槽分发投影」；切页时同步该页槽数据与滚动 / 选中 / 右栏状态（实体保活天然保留）。
- 页数量保护：不做自动 LRU；设每文档结果页软上限（`MAX_RESULT_SLOTS=20`），超出提示先关闭或钉住整理，避免无界实体与内存。

### 4.2 重跑 / 钉住 / 追加

- 默认 `Replace`：新表格回执替换当前活动结果页对应槽（沿用 `ResultStore::push` 的 Replace 语义与 K9b stale 保护）。
- 当前活动页钉住时，重跑不覆盖，走 `NewSet` 新开一页并激活。**权威口径（刀 3c 修正）**：钉住状态存于 `ResultStore` 的 `SetSlot.pinned`（`is_pinned` 读取），由发起边界 `RunCommand::resolve_placement` 决策（见 9.4 / 纪要 13.8）；`WorkspaceSlots` 只维护槽位结构与活动页，不保存钉住标记（刀 3c 已删 `SlotState.pinned` / `on_run` / `RunDecision` 双轨）。
- 显式「新结果页」：页签右键菜单 + 结果工具栏入口，手动新增空结果页 / 绑定下一次执行；动作迁移自旧 `sets.rs:277-298` 与 `ResultRequest`。

### 4.3 输出页（方案甲）

- 单一 `Output` 槽，日志累积：主查询失败、非表格回执（影响行数 / 提示 / 取消）、续取错误等追加为条目；失败条目级别 error 且自动激活 Output 页并定位最新一条；旧成功结果页不关闭（store 现有语义已保证，补齐 UI 投影）。
- 分析 / 可运行文本文档：Output 页主体为 cells 卡片栈（迁移 `editor_output_view.rs` + `editor_cell_outputs.rs`），日志区可作为页内次级分区；纯文本无 runnable 不挂载工作区。
- 日志可清空（页签菜单 / 工具栏），环形上限 500 条（`DEFAULT_OUTPUT_CAPACITY`）；不持久化。

> **落地修订（2026-12-28，刀 4 完成，以代码为准）**：最终没有把日志做成 cells 页内次级分区，而是拆成「一份日志内核 + 两个可关辅助页」：
> - `editor_workspace/output_log.rs::OutputLog` 是唯一日志真相（`push` / `push_kind` / `push_receipt` 三写口，环形上限 500，不持久化）；`editor_output_log_panel.rs::OutputLogPanel` 是日志页，✕ 只隐藏页签、保留内核，工具栏「日志」再开恢复。
> - `editor_cells_output_panel.rs::CellsOutputPanel` 是「单元输出」页：非 SQL 可执行文档（Python 等）的 cells 卡片栈，或单次结构化回执（文本 / 只读表格网格 / 错误卡 / 取消 / Rich 占位）；它与 SQL 结果页同处一个内层 `WorkspaceDock`，由统一的 `EditorResultHost` 承载。旧 `EditorOutputHost` 与 `editor_output_view.rs` 已物理删除，不做双轨兼容。
> - 日志入口挂在内层 Dock 面板工具栏右端的「日志」按钮（`ensure_log_page`），不设状态栏常驻兜底；所有页签关光后收起整个结果 Dock，下次执行 / 失败自动展开（SQL 主查询失败自动弹出日志页）。
> - 结果页 ✕ 删除该 `Set` 与视图实体；日志页 ✕ 仅隐藏并保留 `OutputLog`，两者语义不同。

### 4.4 关闭 Tab（确认 A）

- 关闭链路 `editor_gateway.rs::close_inner/unmount/close` 接入运行中判定：结合 `EditorResultHost.fetching`（旧 `:323`）与执行泵 / 提交句柄判断是否有在途查询。
- 有在途：用窗口 `open_dialog` 弹确认（遵循 gpui-kit skill 的 Root / dialog 挂载口径），「取消并关闭」走取消 + 销毁，「继续等待」留在 Tab。
- 取消能力先核实 `exec-channel` / `driver` 与 `editor_exec_pump.rs`；不支持取消时对话框文案明确「关闭 UI 不保证源库查询立即停止」。
- 确认关闭后顺序：取消 / detach 执行泵订阅 → `WorkspaceDock` 移除全部页（触发 `on_removed`、释放页实体与订阅；Dock 标签 ✕ 路径由 `forget_slot` 回收映射）→ `EditorResultStore::clear(document)`（旧 `:340`）→ 移除 gateway host 表项与一次性意图 / 回调，保证弱引用回执不写入已销毁文档。

---

## 5. 切片顺序（每刀保持可编译、可测，再进下一刀）

- **刀 0 · 基点与门禁 —— 已完成**：处置工作树 WIP；切 `feat/doc-result-workspace`；核查 `tools/editor-gates.ps1` 七条静态扫描与 CI 口径；确认 W2 落点可规避②之二/之三与⑦扫描。
- **刀 1 · 纯模型 —— 已完成 `7823ef79`**：`slot.rs` / `output_log.rs` 与纯函数单测（替换 / 钉住 / 追加 / 关闭 / 上限 / 失败入日志决策）。`cargo test -p rds-app --lib editor_workspace` **13 passed**。
- **刀 2 · 容器 Spike 固化 —— 已完成 `27b2fa2b`**：`WorkspaceDock` + `DockSkin` 装配；headless 集成测试验证挂载 / 幂等 / 双向映射 / 选中 / 摘除 / 空态，`cargo test -p rds-app --test editor_workspace_dock` **1 passed**（rustfmt 限定格式化后复跑仍通过）；纯内存无 registry 写入，`Entity<DockArea>` 可嵌入。
- **刀 3 · 结果页接通（最大，可再拆 3a/3b/3c）—— 3a / 3b / 3c 已完成（见 9.1 / 9.2 / 9.5）**
  - 3a：`ResultPagePanel` 适配器包现有 `ResultPanel`；Host 下半换成 `WorkspaceDock`，单页跑通查询 / 筛选 / 导出 / 右栏 / 状态栏。
  - 3b：多槽多活实体、`SlotId` 映射、替换 / 钉住 / 追加、页签菜单与重排。
  - 3c：删除旧 `sets.rs` TabBar 与 `panel/render.rs` 旧 tabs 构造，动作全部迁移后再删模块及其测试；`ResultRequest` 按需带槽位。**动作迁移完成后才删，不得随 UI 一起丢业务动作。**
- **刀 4 · 输出页与 Host 合一 —— 已完成（4a–4d，2026-12-28，详见 §9.6 与纪要 13.10）**：`OutputLog` 累积日志单一真相 + 日志页 / 单元输出页两类可关辅助页；失败自动展开日志；gateway 两套 Host 合一并物理删除旧 `EditorOutputHost`；执行反馈闭环；旧宿主测试按新架构迁移；文档回写与 fmt 口径。
- **刀 5 · 生命周期 —— 已完成（`850ae653` / `7e61ddfe` / `96dc8c74`，详见 §9.7）**：关 Tab 前在途判定、执行中确认框（继续等待 / 取消并关闭）、取消与 detach、关闭后静默回收执行态并丢弃迟到终态；切 Tab 隔离由每文档独立 Host / Dock / 订阅天然保证。
- **刀 6 · 测试、清理、真机、文档 —— 进行中（详见 §9.8）**：#39 标题栏 / 标签栏统一与徽标已提交（`47e35862` / `8e40fac3`）；自动化回归收尾（app / ui-guard / result-panel / workbench，wb 仅余 #54 两个基线既有红）；文档回写与本地提交；**真机验收清单见 §6.2 与 §9.8；合回 `main` 与 push 均需用户明确授权**（不 push）。全仓存量 rustfmt 漂移归 #53，不夹带。

---

## 6. 测试与验收

### 6.1 自动化（headless，遵循 gpui-kit skill 窗口测试口径）

- 纯模型：替换 / 钉住新开 / 显式新增 / 关闭 / 槽上限；输出日志追加、环形淘汰、清空、失败级别与自动激活决策。（刀 1 已覆盖 13 例。）
- 容器：多页 add / select / remove、同 PanelId 不重复挂载、关闭回调、纯内存（不触发 registry 持久化）。（刀 2 已覆盖 1 例主路径；关闭回调与纯内存断言在刀 3 补宿主级用例时加强。）
- 宿主级（`crates/app/tests/editor_gateway.rs` 现有 DockArea 测试骨架，旧约 `:1251` 起 `a_panel_can_be_mounted_into_a_real_dock`、`:1451` 关闭移除 Tab）：
  1. 一次执行产生主结果：新增 / 替换槽与活动页正确；
  2. 钉住后重跑新开、未钉住默认替换；显式新结果页；
  3. 主查询失败：追加输出页错误条目、旧结果页保留、自动切输出页（**重写** `a_failed_entry_projects_an_error_card_without_grid`，不删除）；
  4. 输出累积多条且上限淘汰；
  5. 关闭文档后旧回执 / 弱引用不复活 UI，订阅与实体释放；
  6. 关 Tab 有在途查询时弹确认（取消 / 继续两分支）；
  7. 切 Tab 后各文档结果页、滚动、选中、右栏、日志相互隔离；
  8. 分割布局不覆盖编辑器状态栏（几何断言）；
  9. 列偏好（列宽 / 冻结 / 显隐）在重开文档后仍按既有通道恢复，工作区布局不恢复。

### 6.2 真机验收（用户执行，助手不占用虚拟桌面）

`cargo run -p rds-app`（环境变量见 `.cargo/config.toml`；启动前停旧 `rds-app` 进程，勿并发 cargo）。用 `.rds` 测试项目（PG / MySQL / SQLite，PG 密码 `postgresql`）逐项验：

- SQL：查询出结果、重跑替换、钉住后重跑新开、多结果页切换 / 关闭 / 右键菜单 / 拖拽重排；
- 失败 SQL：输出页红色错误、旧网格仍在、自动定位；影响行数 / 提示进输出页；
- 分析 / 通用文档：cells 卡片栈与日志；纯文本无结果区；
- 切 Tab 隔离；关 Tab 确认（含执行中）；列偏好保留；重启后工作区不恢复；
- 10 万行结果集滚动帧耗与多结果页内存观察（既有性能基线：滚动 3 秒帧耗、冷启动首帧）。

---

## 7. Git 现场与协作注意（2026-12-27 19:15 实测，写操作前重新核验）

- 主 worktree：`D:\RdataStation\RDS\RdataStation-v2`，当前分支 `feat/doc-result-workspace`，HEAD `27b2fa2b`（刀 2）。
- feat 提交链（新→旧）：
  `27b2fa2b` 刀 2 容器 → `9aec57f1` docs(backlog) 存量记录更正 → `7823ef79` 刀 1 纯模型 → `a5a13e68` refactor(result-panel) 列浏览器重构（并行会话）→ `fc22b234` 纪要第 13 节定稿（merge-base）。
- **linked worktree**：`D:\RdataStation\RDS\rds-main-rel` 检出 `main`，HEAD `68820942`，`main` 本地领先 `origin/main` 87 个提交（未 push）。`68820942` 与 feat 上的 `9aec57f1` 是**同一处 `docs/backlog.md` 改动在两个分支的等价提交（hash 不同，作者 / 时间 / 内容一致）**，merge-base 为 `fc22b234`。
- 合回 `main`（刀 6）注意：
  1. `main` 正被另一 worktree 检出，主 worktree 不能直接 `git checkout main`（Git 会拒绝）；需在 `rds-main-rel` worktree 操作，或先协调移除该 worktree；
  2. feat 与 main 各有一个等价 backlog 提交（`9aec57f1` / `68820942`），合并 / rebase 时由 Git 识别 patch 等价，若出现重复提交或冲突，先只读核查再处理，不强行 reset；
  3. 本特性**尚未 push**；`push` 与合 main 均需用户明确授权（用户偏好：本仓库默认直接在 main 提交，本次重构是明确授权的 feat 分支例外，完成后本地合回 main）。
- 并行会话可能仍在同一仓库 / worktree 操作；任何 `git add/commit/branch -f/reset` 前重新 `git status -sb`、`git branch -vv`、确认无 `.git/index.lock`，只 `git add` 本刀明确路径，不夹带他人 WIP。

---

## 8. 已确认的默认值（原待确认项均已拍板）

1. **落点 W2**：不新建 `rds-editor-workspace` 子包，容器与纯规则在 `crates/app/src/editor_workspace/`，app 层做实体适配器与执行接线；W1 子包方案废弃不双轨。
2. **分支与时机**：纪要第 13 节已在 `fc22b234` 入库；`feat/doc-result-workspace` 已切出并推进刀 1/刀 2；并行的 `a5a13e68`（result_panel 重构）与 backlog docs 提交已在分支 / main 上，按第 7 节协调，不代提交他人 WIP。
3. **输出日志上限**：环形 500 条、可清空、不持久化（`DEFAULT_OUTPUT_CAPACITY`，后续再做设置项）。
4. **结果页软上限**：每文档 20 页（`MAX_RESULT_SLOTS`），超出提示整理，不做自动淘汰。

---

## 9. 刀 3a 完成记录、刀 3b 拆步与标题栏统一增补（2026-12-27 晚）

### 9.1 刀 3a 已提交并真机验收通过

- `150dc610`：新增 `crates/app/src/editor_result_page.rs` 的 `ResultPagePanel`（包 `Entity<ResultPanel>` 的 dock 适配器，转发 `BasePanel`/组件 `Panel`/`EventEmitter`/`Focusable`/`Render`）；`ResultPanel` 补 `pub fn focus_handle()`。
- `1a23b1a4`：Host 下半由直接渲染 `ResultPanel` 改为嵌入 `WorkspaceDock`（单页 `closable=false`）；`ResultPanel` 加 `embedded_tabs_visible` 开关（默认 `true`，独立预览/单测不变），宿主用 Dock 时关闭旧 `sets` 条渲染，消除双层页签；`sets.rs` 代码与动作保留到刀 3c。
- 验证：`cargo check -p rds-app` 通过；`editor_workspace` lib 13、`editor_workspace_dock` 1、`editor_result_view` 28 过 1 红、`editor_result_style` 1、`editor_result_row_ops` 9、`editor_exec_pump` 11 通过。唯一红 `a_failed_entry_projects_an_error_card_without_grid` 已用 `git stash` 回 HEAD 基线复现同样失败（left 0/right 1），确认存量红、归刀 4 重写，**不在刀 3 删测试**。
- 用户真机 `cargo run -p rds-app` 验收：「基本没有问题」（2026-12-27 晚，dev 全量编译约 12 分钟，增量快）。

### 9.2 刀 3b 拆步（多槽活实体，保持每步可编译可测）

- **3b-1 多页状态表与映射**：Host 从单例 `panel/main_grid/group_grid/queue` 改为 `HashMap<SlotId, ResultPageState>`，每页持有 `Entity<ResultPanel>` + `ResultPagePanel` + 该页 `ResultActionQueue` + 主/分组 `TableState` + 面板订阅 + 绑定的 store `usize` index；维护 `SlotId ↔ store index ↔ PanelId` 映射；`resync/drain_actions/flush_actions/facts_for/apply_write/on_envelope` 按「活动槽 / 回执目标槽」路由，`edit_target` 指针随活动页更新。先不接 Dock 多页 UI 也可编译测。
- **3b-2 替换/钉住/追加与多页挂载**：接入 `WorkspaceSlots::on_run/open_result/activate/close/set_pinned`；`Recorded::Table{active}` 与 `RunDecision` 对齐（默认替换活动未钉住页，钉住或无页则新开）；Dock 逐页 `attach_page`，开放 `closable`，接面板 `on_removed`/Dock ✕ → `WorkspaceSlots::close` + `WorkspaceDock::forget_slot` + 释放该页状态；关闭活动页由模型选相邻页并 `select_slot`。
- **3b-3 页签菜单与重排**：用组件层 `Panel::tab_context_menu`（vendor `component/src/dock/panel.rs:189`，私有 patch 钩子）迁移旧 `sets.rs` 右键动作（分析 / 进入分析引擎 / 重命名 / 钉住 / 关闭 / 新结果页），`title_suffix`/`tab_prefix` 承载钉住与失败状态；拖拽重排用上游原生 `TabBar::on_reorder` 与 `DockArea::set_tab_variant`（`component/src/dock/mod.rs:311`），不自建。完成后刀 3c 删 `result_panel/src/sets.rs` 与 `panel/render.rs` 旧 tabs 构造及专属测试，保留 `panel/tabs.rs`（右栏页签域）。

### 9.3 标题栏 / 标签栏统一与弱边框（用户 2026-12-27 增补，范围待确认）

实测区分三类，不能混为一谈：

1. **文档/面板级标签条（用户抱怨「多个打开分不清边界」的主体）**：
   - 主窗外层 Dock：`crates/workbench/src/view/workspace.rs:727` `DockSkin::dock_area("workspace",..)`，页签变体由 `crates/workbench/src/view/actions.rs:21 apply_tab_bar_settings` → `skin.set_tab_variant`（设置项 `settings/model/appearance.rs` 的 `tab_bar_variant`）；左右侧栏、编辑器、结果宿主都在外层 Dock。
   - 编辑器文件标签条即外层 Dock 原生 tab（`result_panel/src/sets.rs:306`、`ui.rs:98` 注释佐证 `TabBar::new("tab-bar")` 默认 size）。
   - 结果区内层 Dock 页签：刀 3 新增（`editor_workspace/dock.rs`），刀 3b/3c 继续统一。
   - 结果集右栏页签：`result_panel/src/panel/sidebars.rs:439` `TabBar::new("editor-result-right-tabs")`（保留）。
   - 洞察工作区页签：`crates/insight/src/workspace/tab_strip.rs:26`、`rel.rs:22`、`eda.rs:18`、`drill.rs:196` 等。
2. **控件级分段 TabBar（筛选/模式切换，不是标题栏，不套标题边框）**：连接对话框、设置、属性、插件管理、能力扩展、mock、通知、搜索、SQL 翻译/解释等约 30 处 `TabBar::new`，保持组件分段语义。
3. **独立窗口标题栏**：已有统一件 `crates/workbench_shell/src/window_title.rs::WindowTitleBar`（44px、`title_bar` 底、`TitleBar` 自带底部 hairline、任务栏名同源守卫）；需另行核查 `sql_translate.rs` / `sql_explain_window.rs` / `sql_lineage_window.rs` 等是否全部迁到该件。

**边框现状债（实测）**：`colors.border`、`colors.border_variant`、`ui::HAIRLINE`、`border_b_1()`、`border_b(HAIRLINE)` 多种写法混用；`crates/workbench_shell/src/panel_toolbar.rs:6` 头注已自认「分隔线有的用 `border_b_1` 有的用 `border_b(HAIRLINE)`」；`product_tokens.rs:191 result_header_border` 是面板头边框产品 token（回退 `colors.border`）。

**统一原则（建议）**：

- 优先用 gpui-kit 原生 Dock 页签皮肤与主题 token（`title_bar` / `title_bar_border` / `border` / `border_variant`），不手搓标签分隔；先查 vendor `DockSkin`/`TabVariant`/`tab_panel.rs` 与主题键确认可配置项，再决定是否需要私有 patch。
- 「弱边框显示边界」拆成两个可独立验收的视觉点：① 标签项之间的弱分隔/间距 + 激活态底色或指示（解决「多个标题分不清」）；② 标题/标签条底部一条 1px 弱分隔（解决「标题栏与内容粘连」）。
- 控件级分段 TabBar 不套面板标题栏边框，避免语义混淆；独立窗口沿用 `WindowTitleBar`。
- 建议切分：**结果工作区（内层 Dock + 结果右栏）随刀 3b/3c 先落地统一规范并真机验收**；主窗外层 Dock 页签（编辑器/左右侧栏）与洞察页签的全局统一另开一刀（候选刀 7），避免夹在结果区重写里扩大回归面；全局边框 token 收敛（`border` vs `border_variant` vs `HAIRLINE`）单独小提交，不与功能重构混杂。
- 范围确认：2026-12-27 晚就「标题栏统一范围」发起选择（结果区先行 / 全局一次统一 / 只补弱边框），用户暂离未答；按推荐 **A 结果区先行** 推进，全局项保留为候选刀 7，用户回来可改。

**【2026-12-28 落地更新 · #39 已实现 a/b，详见 §9.8】** 实际调查纠正了「三套自建标签栏」的初判：用户感知的三处标签栏底层都是 gpui-kit 原生 `DockArea` / `TabBar`——①左右侧边栏与②编辑器 / 洞察 / mock 同属中央工作台**一个** DockArea（`crates/workbench/src/view/workspace.rs`），③结果集页签是每个编辑器 Tab 内嵌的独立 `WorkspaceDock`（`crates/app/src/editor_workspace/dock.rs`）；`result_panel/src/panel/tabs.rs` 是右栏详情页签、`insight/src/workspace/tab_strip.rs` 是洞察自建标签条（本刀未碰，列候选）。「不统一」根因是两个 DockArea 皮肤配置各自为政：中央 Dock 调了 `apply_tab_bar_settings`，内层 `WorkspaceDock::new` 只设 close/toggle、未应用 variant/max_width。#39-a 抽共享 `workbench_shell/src/dock_chrome.rs` 统一装配；#39-b 把源库 / 分析徽标移到 `#` 序号表头。弱边框观感、✕ 是否激活态常显属真机主观项，headless 无法判定，留 §9.8 清单验收；在真机看到前不盲改 `RESULT_ROW_NUMBER_WIDTH`，也不给结果工具栏额外加 `border_t`（vendor `TabBar` 自带底部 1px 弱分隔线，叠加会双线）。

### 9.4 刀 3b-1 开工前耦合点核查（2026-12-27 晚，行号随编辑漂移，以磁盘为准）

`EditorResultHost` 当前是**单例深度耦合**，多页化必须逐处按页路由，不能只加 HashMap：

- 单例字段（`editor_result_view.rs` struct 约 `:262-345`）：`panel: Entity<ResultPanel>`、`main_grid/group_grid: Entity<TableState<..>>`、`queue: ResultActionQueue`、`_panel_sub`、`edit_target: Rc<RefCell<Option<(DocumentId,usize)>>>`、刀3a 的 `workspace/result_page/result_slot`。
- `new`（约 `:353-671`）：建单 panel/两 grid/queue，`set_grids`/`queue.set_panel`，随后约 200 行把排序、列筛选、编辑提交、本地行、分析、查看值、按值筛选、列统计等钩子闭包捕获到**这一份** grid/panel/queue（约 `:380-609`）；`_panel_sub` 只 observe 单 panel（`:605`）。
- 直接读单例的方法：`resync`（`:891`，`panel.sync` + `edit_target` + 主键探测）、`refresh`（`:885`）、`drain_actions`/`flush_actions`（`:1000`/`:1021`，`self.panel` 置取数态）、`on_envelope`（`:1089`）、`facts_for`（`:1100`，读 `self.panel`）、`active_connection_dialect`（`:1136`，读 `store.active`）、`commit_draft`（`:1154`，读 `store.active/active_index`）、`apply_write`（`:1188`，写 `self.panel`）、`apply_group_reply`（`:837`，写 `self.panel` 分组页）、`reapply_result_style`（`:822`）、`has_content`（`:972`）、访问器 `panel()`/`grids()`/`queue()`（`:977`/`:987`/`:982`）；render 下半 `:1314-1348` 用 `self.panel.has_content()` 决定分栏并嵌 `workspace.area()`。
- 动作队列：`ResultActionQueue`（`result_panel/src/ports.rs:1269`）内部 `set_panel(WeakEntity<ResultPanel>)` 单绑定，`request/drain`（`:1292`/`:1305`）；每页一个 queue 后，Host 需逐页 drain 或在页级聚合，注意 `queue.set_panel` 只认一个 panel。

**3b-1 实施策略（保持每步可编译可测）**：

1. 先核实 `result_panel/src/store.rs` 的 `ResultStore` 按文档 `Vec<ResultEntry>` 的 `usize` index 在 `push(Replace/NewSet)`/`CloseSet` 下是否稳定；index 会漂移则让条目带稳定 id，`SlotId` 只做 UI 身份，工作区映射层维护 `SlotId ↔ store 稳定键/index`，不要把可变下标当身份。
2. 抽 `ResultPageState`（`slot: SlotId`、`store_index`、`panel`、`page: Entity<ResultPagePanel>`、`queue`、`main_grid`、`group_grid`、`_panel_sub`）与 `build_page(...)` 工厂，把 `new` 中页级 grid/panel/queue/钩子内聚进去；Host 持 `HashMap<SlotId, ResultPageState>` + `active_slot: SlotId`，保留 `panel()/grids()/queue()` 指向**活动页**的内部访问器以最小化外部与测试改动（这是路由重构手段，不是旧 `sets.rs` 兼容层；刀 3c 删旧壳时一并清理）。
3. `resync` 按活动页投影；回执 `Recorded::Table{active}` 与 `WorkspaceSlots::on_run` 决策在 3b-2 接通（替换/新开），3b-1 可先保持单页行为不变、仅把结构改为表 + 单活动页，确保 `cargo check` 与现有测试全绿后再做多页。
4. 测试：`crates/app/tests/editor_result_view.rs` 28 例多直接构造 Host 并断言单 `panel()/grids()/queue()`，用活动页访问器保持其可用；唯一存量红 `a_failed_entry_projects_an_error_card_without_grid` 仍归刀 4，不在 3b 顺手改。
5. 环境：预览 `rds-app` 已停；编译一律 `$env:CARGO_BUILD_JOBS='1'` + 精确 `cargo test -p rds-app --lib <filter>` / `--test <name>`，避开并行 linked worktree 的 cargo，防止 OOM。

### 9.5 3b-1 身份内核已提交（79bab89b）与 3b-2 精确拆步（2026-12-27 晚）

**已完成（提交 `79bab89b`，仅 `store.rs`/`store/mod.rs`；result_panel lib 613 passed / 0 failed）**：

- `store::SetId(u64)`（Copy/Eq/Hash/Ord，`raw`/`from_raw`），`SetSlot.id` 创建即分配、跨文档全局唯一（`ResultStore.next_set_id` 单调 `saturating_add`）；`reset_with` 不覆盖 id → Replace/Append 命中同槽时身份保留，`NewSet` 分配新 id，remove/move 随槽移动。
- 解析原语：`set_id_at(document,index)`、`active_set_id(document)`、`index_of_set_id(document,id)`、`set_ids(document)`（按当前展示顺序）。现有按 `usize index` 的公共 API 全部保留，全仓约 157 处调用零改动。

**命名澄清**：原 9.2 的「3b-1 多页状态表」拆成两层——身份内核（本节，已完成）+ Host 状态表内聚（下）。后续编号固定为：

- **3b-2a Host 页状态内聚（行为不变，仍单页）**：
  - 新增 `ResultPageState`（建议 `crates/app/src/editor_result_page_state.rs`）：`slot: SlotId`、`set_id: Option<SetId>`、`panel: Entity<ResultPanel>`、`page: Entity<ResultPagePanel>`、`main_grid/group_grid: Entity<TableState<ResultGridDelegate>>`、`queue: ResultActionQueue`、`_panel_sub: Subscription`、`edit_target: Rc<RefCell<Option<(DocumentId,usize)>>>`。
  - 抽 `build_page(...)` 工厂，把 `EditorResultHost::new` 约 `:359-609` 的 grid/queue/panel/`set_grids`/`queue.set_panel`/约 200 行钩子闭包/`observe` 订阅整体内聚为「一页」装配；Host 持 `pages: HashMap<SlotId, ResultPageState>` + `active_slot: SlotId`。宿主级字段（`editor`/`store`/`height`/`split_state`/`_split_sub`/`exec_sink`/`edit_inputs`/各端口/`fetching`/`analysis_*`）留在 Host。
  - **不保留 Host 上 `panel/main_grid/group_grid/queue` 数据字段做镜像**（避免双轨，违背物理分离要求）；统一保留同名**访问器方法** `panel()`/`queue()`/`grids()` 转发到活动页（前三者已存在，按需补 `main_grid()`/`group_grid()` 或收敛 `grids()` 调用点），把 `editor_result_actions.rs` 等对字段的直接访问 `self.panel`/`self.main_grid`/`self.group_grid`/`self.queue` 机械改为访问器调用；`editor_result_edit.rs` 纯函数只收 `&mut ResultStore`，不动。
  - `edit_target` 下沉到页（提交钩子捕获该页自己的 Rc）；`resync` 仍只投影活动页，先维持 `active_index` 口径，2b 再用 `index_of_set_id` 翻译。
  - 本步不接 `WorkspaceSlots` 多页、不开放 closable、不改 render 布局；唯一目标是 `cargo check -p rds-app` 与相关测试通过、行为与刀 3a 一致，再进 2b。
  - **【已完成 · 提交 `b352346e`；前置访问器收敛 `45b42232`】** 实际落地与上条建议有两处有意的节奏偏差，留待 2b 收口：
    - `ResultPageState` 先定义在 `editor_result_view.rs` 同文件，未拆 `editor_result_page_state.rs`；`build_page` 工厂也未抽——2a 仅一个固定槽、装配与 `new()` 强耦合，等 2b 出现 Open 第二个调用点再抽工厂并按体量拆文件，避免提前抽象。
    - 访问器收敛分两提交：`45b42232` 先把 151 处同行 `self.panel.`/`self.queue.`/`self.main_grid.`/`self.group_grid.` 改为方法调用；`b352346e` 字段下沉后再补 34 处跨行/裸接收者（`self` 换行 `.panel` 形态），五个访问器体统一从 `active_page()` 取；面板 `observe` 订阅改为捕获本页 `queue` clone，不再回读宿主活动页。
    - 验证：`cargo check -p rds-app` EXIT=0；`cargo test -p rds-app --lib editor_result` 37 passed/0 failed；集成 `editor_result_view` 28 passed，唯一失败为刀 4 存量红 `a_failed_entry_projects_an_error_card_without_grid`（left 0/right 1，stash 基线同红），本次无新增失败。
- **3b-2b 多页生命周期（真正多页）**：`Recorded::Table{active}` 成功后取 `active_set_id`，与 `WorkspaceSlots::on_run(title)` 的 `Replace(SlotId)/Open(SlotId)` 对齐；Replace 复用页（SetId 不变，reset 已保身份），Open 调 `build_page` 新建并 `WorkspaceDock.attach_page`、插入 map、激活；Dock 切页 → `WorkspaceSlots.activate` + 按该页 `set_id` 经 `index_of_set_id` 切 store 活动下标 + `resync`；关闭（`ResultPagePanel` 开放 closable + `on_removed`/Dock ✕）→ `WorkspaceSlots.close` + `WorkspaceDock.remove_page/forget_slot` + 从 map 移除（drop 订阅/实体/队列）+ `ResultStore.remove_set` + 激活相邻页。
  - **队列路由决策**：每页一个 `ResultActionQueue`（`set_panel` 单绑定，随页）；Host 只 drain **活动页**队列（非活动页不可见、无 UI 交互，后台入队极少），切到某页时先 drain 该页积压；不做全量并行分派，避免 `dispatch_one` 内 `self.panel()` 路由歧义。若后续证实后台请求必须跨页处理，再把 `dispatch_requests` 改为显式传 `&mut ResultPageState`。
  - **【口径拍板 · 2026-12-27】重跑落位采用 A：默认替换（对齐 DBeaver）**。现行 `editor_run.rs::RunCommand::placement()`（约 `:66-77`）对 Execute/Current/Selection/NewSet/Batch/All/Explain/Script 一律 `Placement::NewSet`，是 2026-10-27「每次执行一个 tab、便于比对」的旧口径（注释自述「改回覆盖当前结果是另一个决定」）；本刀按纪要第 13 节定稿改为：普通运行默认 Replace 复用当前结果页（SetId 不变、内容 reset），活动页被钉住时重跑自动 Open 新页，工具栏/右键「追加结果页」（`ExecuteNewSet`）显式 NewSet；排序/筛选/刷新/提交回读等原地操作维持 Replace（`editor_result_exec.rs` 已如此），取段 Append、分析 Analysis→NewSet 不变。落位决策前移到发起边界（`editor_gateway.rs:3779` 主出口可经 `panels` 表读活动页钉住态），store 增删与 Dock 增页由同一个 placement 驱动，不在回执后另跑一套 `on_run` 决策。锁定旧 NewSet 期望的测试（`editor_gateway.rs`、`editor_adapter.rs` 等）在 2b-4 随口径一并更新。**落地修正（2b-4）**：钉住态最终由 `Entry` 直接读共享 `ResultStore`，不经 `panels` / Host 实体（规避 `fire` 回调内 `EditorView` 重入），详见下方 2b-4 完成条目。
  - **拆步与进展（2b-1 ~ 2b-4）**：
    - **2b-1 身份贯通（已完成 · 提交 `eadbe510`，单页行为不变）**：Host 持有 `WorkspaceSlots`，首个结果槽由 `open_result("结果")` 分配真实 `SlotId`（取代硬编码 `SlotId::from_raw(1)`），与 `WorkspaceDock` 映射、`pages` 表同一身份；**删除 `active_slot` 镜像字段**，`active_page()/active_page_mut()` 统一从 `slots.active_id()` 取键（活动态唯一权威，避免双轨），`pages/slots` 收敛为私有；`resync` 同时读 `active_set_id` 回填 `ResultPageState.set_id`（单页投影对齐，2b-2 改为对账）。验证：`cargo check -p rds-app` EXIT=0 无 warning；`cargo test --lib editor_result` 37 passed/0 failed；集成 `editor_result_view` 28 passed，仅刀 4 基线红 `a_failed_entry_projects_an_error_card_without_grid`（left 0/right 1）。
    - **2b-2 多页增删 / 切换 / 按页队列**：回执后以 store 实际 `active_set_id` 与页绑定对账（必要时扩展 `Recorded::Table` 携带 `set_id/created`，避免 Host 猜新建）；Replace 复用页并激活，NewSet 调 `build_page` 新建 `ResultPanel`+queue+grid+`ResultPagePanel` 并 `attach_page`/插表/激活；Dock 切页 → `slots.activate` + `store.select(index_of_set_id)` + 先 drain 该页积压队列 + `resync`；Host 只 drain 活动页队列。
    - **2b-3 关闭生命周期与 0 页空态（已完成，2026-12-28）**：**口径以用户最新拍板为准，取代本条旧版「store 最后一份保留、重跑按 active SetId 重挂」**——普通结果页 ✕ 随时可关（含最后一个），关即销毁该页视图实体 / 订阅 / 按页队列与该份 `ResultStore` 数据，允许关到 0 页空态（下半区不占位、仅留编辑区）；重跑在空槽列表上由 `push(Replace)` 新建 `SetSlot` 并分配新 `SetId`，经 pending → materialize 全新建页，不做保留重挂。洞察 / 分析 / 对比等增值能力需要留存的数据，由这些功能自身的物化 / 临时表生命周期负责，不挂结果页保留。
      - 实现：`ResultStore::remove_set` 去掉 `len<=1` 拒删、删空时 `active=0`（读侧本就 `.get` / `is_empty` 防护）；`ResultPagePanel` 开放 `closable=true` 并实现 `BasePanel::on_removed`，只往与 Host 共享的 `Rc<RefCell<Vec<SlotId>>>` 移除队列写槽位（避免在 Dock / Host 更新栈内重入 `host.update`）；Host 在 `render` / `refresh` 开头 `flush_removed_pages` 统一 `destroy_page`（`pages.remove` → `forget_slot` → `slots.close` 忽略 NotFound → 按页绑定 SetId 翻译下标后 `remove_set`，幂等）；程序化关闭（旧 `CloseSet` 动作 / 菜单 / 测试）走 `close_page_programmatic`（先 `WorkspaceDock.remove_page` 再同步 destroy + resync），保证动作 drain 返回即一致；`resync_inner` / `has_content` 补 0 页空守卫，`dispatch_requests` 关光后中断本批并以空安全 `drain_active_queue` 收尾。
      - 验证：`cargo check -p rds-app` 0 warning；`rds-result-panel store` 85 passed、`editor_workspace` 14 passed、`editor_result` lib 37 passed；集成 `editor_result_view` 31 passed，唯一红为刀 4 基线 `a_failed_entry_projects_an_error_card_without_grid`（left 0/right 1）；新增「关光 → 空态 → 重跑新 SetId 重建」「Dock ✕ 队列 flush 幂等」两个窗口测试。
    - **2b-4 落位口径切换（A，已完成，2026-12-28）**：
      - 纯逻辑：删除静态全 `NewSet` 的 `RunCommand::placement()`，改为 `RunCommand::resolve_placement(active_pinned)`——普通运行（`Execute` / `ExecuteCurrent` / `ExecuteSelection` / `ExecuteAll`）未钉住 → `Replace`（复用当前页，空槽由 store 自建第一份），活动页钉住 → `NewSet`；固定新页命令（`ExecuteNewSet` 显式追加、`Explain` 计划并排、`ExecuteBatch` 批每条、`Script` 外部解释器）恒 `NewSet`，不看钉住态。
      - 发起边界：`Entry::run_command` 在提交前调 `Entry::active_result_pinned(id)` 再 `resolve_placement`。**落地修正**：未按本条上文「经 `panels` 表读 Host」实现，而是直接读 `Entry.store`（`Weak<RefCell<EditorResultStore>>`，`upgrade` 后取共享 `ResultStore` 活动份 `active_index` + `is_pinned`），不碰任何 GPUI 实体——命令从编辑器视图 `fire` 回调进入时 `EditorView` 正处于 update 借用中，经 `Host.read(cx)` → `Host::document()` → `editor.read(cx)` 会重入 panic（首跑 `editor_gateway` 集成测试 10 连红 `cannot read EditorView while it is already being updated`）；store 是纯数据，提交边界可安全读。
      - 其余入口：`advance_batch` 批处理每条仍固定 `NewSet`（批语义，不受单页钉住影响）；`EditorAdapter::run` 无钉住上下文便捷口默认改 `Replace`（`run_all` / 打开查询自动执行走它，首跑空槽行为不变）；分析 / 笔记本格 `run_cell` 固定 `NewSet` 不变；`editor_result_exec.rs` 的刷新 / 筛选 / 提交回读 `Replace`、分析 `NewSet`、取段 `Append` 均未动。
      - 测试：`editor_run` 新增决策表单测（普通四命令 pinned false/true、固定新页四命令两态），`explain_tags_round_trip` 改调 `resolve_placement`，共 15 passed；`editor_gateway` 91 passed（反转 Execute / ExecuteAll / ExecuteSelection 旧 `NewSet` 断言为 `Replace`，补 ExecuteCurrent `Replace`，保留 ExecuteNewSet / Explain / Batch 的 `NewSet`）；`editor_adapter` 29 passed（仅更新格执行断言消息，断言仍 `NewSet`）；`editor_result` lib 37 passed；集成 `editor_result_view` 31 passed / 1 failed，唯一红仍是刀 4 基线 `a_failed_entry_projects_an_error_card_without_grid`（left 0/right 1）。
      - 附带修复基线测试编译破损：`tests/editor_gateway.rs` 导出用例的 `attach_result_io` 漏传后来新增的第 5 参 `insight_result_set_slot()`（该集成 target 在 2b-3 期间未被编译，仅跑了 `editor_result_view` target），本次补齐。
      - 脏代码 / 过期注释同步清理：`editor_run.rs` 旧「执行类一律 NewSet / 2026-10-27 口径」doc、`editor_adapter.rs::run` 旧默认注释、`result_panel/store` 的 `push` 分支与模块头「默认执行走 NewSet」、`editor/model` 的 `Placement::NewSet` 与 `ExecRequest::with_placement` 契约、`EditorResultHost::active_page(_mut)`「单页阶段由构造保证」expect 文案、相关测试注释，均改为口径 A 现行表述。
      - **遗留双轨（登记，刀 3c 收口，本刀不删）**：`editor_workspace/slot.rs` 的 `WorkspaceSlots.pinned` / `set_pinned` / `on_run` / `RunDecision` 是刀 1 预留的平行槽位决策，当前无生产调用（仅本文件单测）；落位唯一权威是网关读 `ResultStore` 活动份 pinned，**未采用** `on_run` 回执后决策（符合本条上文「不在回执后另跑一套 on_run」）。刀 3c 迁移页签右键菜单 / 接 `TabBar::on_reorder` 时再决定：把钉住态接线到 Dock 槽位模型，或随旧 `sets.rs` 标签条一并删除，避免双轨长期并存。
- **3b-3 页签菜单与重排**：按 9.2 原计划把 `sets.rs` 右键动作迁到 `Panel::tab_context_menu`，接原生 `TabBar::on_reorder`；刀 3c 删旧 `sets.rs` 与 `panel/render.rs` 旧 tabs 构造及专属测试，保留 `panel/tabs.rs`（右栏页签域）。

**验证口径（防 OOM，沿用 9.4-5）**：`$env:CARGO_BUILD_JOBS='1'`；先 `cargo check -p rds-app`（或 `cargo test -p rds-app --lib --no-run` 编译测试 target），再精确 `cargo test -p rds-app --lib <filter>` 与 `cargo test -p rds-result-panel --lib`；**不要**裸跑 `cargo test -p rds-app`（会编译全部集成 target 并 OOM）。存量红 `a_failed_entry_projects_an_error_card_without_grid` 仍归刀 4，不在 3b 改。

### 9.5 刀 3c 完成记录（2026-12-28，删旧 sets 壳 + 收口双轨；详见纪要 13.9）

- 已删除 `result_panel/src/sets.rs` 与 `ResultSyncInput.tabs` / `ResultPanel` 内嵌标签字段、`panel/render.rs` 旧 tabs 构造、`ResultRequest::MoveSet` 接线；重命名条独立化，`BeginRename` 由 Host 预填标题。右栏 `panel/tabs.rs` 保留。
- **重排口径 A（修正 9.2 / 9.3 与 3b-3 的 `TabBar::on_reorder` 设想）**：vendor 1.1.0 Dock 原生页签拖拽仅为视觉布局态、不对外发顺序事件；不回写 store / slots，身份走 `SetId`，保留 `ResultStore::move_set` 内核备用。
- **双轨收口**：删 `WorkspaceSlots` 的 `pinned / set_pinned / on_run / rename / last_result / RunDecision / InvalidState`；钉住权威归 `ResultStore.SetSlot.pinned`。
- 验证：`cargo check -p rds-app --tests` 0 warning；`rds-result-panel --lib` 603、`rds-app --lib` 134、`editor_gateway` 91、`editor_adapter` 29 passed；`editor_result_view` 31 passed / 1 刀 4 基线红。
- 遗留：Dock 页签的失败 / 分析 / 钉住视觉徽标与错误卡投影归刀 4；本特性文件 fmt / clippy 与真机验收归刀 6。

### 9.6 刀 4 完成记录（2026-12-28，输出日志单一真相 + 两套 Host 合一；详见纪要 13.10）

**提交链（新→旧）**：`ed0e712b` 刀4d 面板投影测试迁移 → `021f4af8` 刀4c 两套 Host 合一 / 删 `EditorOutputHost` / 输出日志单一真相（同提交并入结果面板筛选下发与来源 SQL 交互线）→ `d25078b4` 日志入口迁工具栏、末页可关、删启动占位页 → `2b263efa` 执行反馈闭环与 `CONN_NO_ACTIVE` 竞态修复 → `f1025a8c` vendor dock 中央组 placement/chrome 刷新修复 → `48d15771` 刀4b-2b-2 Host 日志页接线 / 失败路由 / 关闭回收 → `5575f1e0` 刀4b-2b-1 累积日志 Dock 面板与未读错误纯判定 → `4e37d890` 刀4b-2a 失败切页纯策略、错误卡红测试改日志合同 → `2af55db1` 刀4b-1 槽模型拆两类可关辅助页 → `15bbc85e` 刀4a 输出日志存储层与回执分流。

**最终结构（壳删核留）**：

- 删「壳」：`crates/app/src/editor_output_view.rs` 与 `crates/app/tests/editor_output_view.rs`（旧 `EditorOutputHost` 及其 17 例），以及旧 `outputs` / `Latest` / `last` 等并行输出状态。
- 留「核」：`editor_workspace/output_log.rs`（`OutputLog` + `StructuredReceipt`）、`editor_cell_outputs.rs`（cells 状态机 / 指纹 / 进度，9 个内联测试）、`editor_result_store.rs`（结果槽 + 日志写口）、`result_panel` 内核与 `ResultGridDelegate`、`editor_ui::notebook::render_output` / `DataTable`。
- 新增「投影」：`editor_output_log_panel.rs`（日志页）、`editor_cells_output_panel.rs`（单元输出页，含 `OutputSnapshot` / `CellCard` 纯投影与只读网格）。
- 统一宿主：SQL 与非 SQL 可执行文档都由 `EditorResultHost` 承载，`with_document_mode(sql_mode, cells)` 切档；非 SQL 只插单元输出 / 日志面板，无运行候选的纯文本不建宿主。

**关键口径落地**：

- 成功执行只出结果页（决策 1 甲）；日志按需打开，主查询失败自动展开日志页并定位错误，未读红点提示。
- 日志页 ✕ = 隐藏保 `OutputLog`（工具栏再开恢复）；结果页 ✕ = 删该 `Set` 与视图实体；最后一个结果页可关，关光后收起整个内层 Dock，不保留启动占位 mock（决策 2 b：全关后不设常驻日志入口，下次执行 / 失败自动展开）。
- 执行反馈：状态栏下沿常驻进度条（空闲淡 track、仅切换 loading，避免跑完消失导致布局抖动）；修复连续执行无反馈与 `CONN_NO_ACTIVE` 连接竞态（`2b263efa`）。执行中再点「执行」=B（先取消旧再发新）仍归刀 5（#37），需先核实驱动取消能力。
- 单元输出网格**不做本地排序 / 本地筛选 / 列 hook**（用户拍板去本地能力）；SQL 主网格经下发 SQL 的筛选条 / 列菜单排序筛选不在删除范围（已随 `021f4af8` 落地：`ClearFilterAndOrdering` 重查、`CopySql` / `OpenSqlInEditor` 用 `origin_sql`、`RunFilterAsQuery`）。
- 徽标口径（用户拍板）：源库 / 分析徽标置于结果集 `#` 序号表头，文字过大时用图标 + tooltip；视觉实现随 #39 标题栏统一一并验收。

**测试迁移（刀4d，`ed0e712b`）**：旧 `tests/editor_output_view.rs` 17 例不机械照搬——存储 / 回执分流由 `tests/editor_result_store.rs` 12 例承接，cells 状态机由 `editor_cell_outputs.rs` 内联 9 例承接，泵与「无宿主照样落库」由 `tests/editor_exec_pump.rs` 11 例（含 `a_receipt_lands_even_when_no_host_is_registered`）承接，非 SQL 统一宿主装配由 `tests/editor_gateway.rs`（`a_python_document_gets_the_unified_cells_host` 等）承接；面板投影缺口补 `editor_cells_output_panel.rs` 内联 6 例（快照内容判定、完成 / 失败卡顺序与卡头、执行中、取消 / 陈旧、折叠集合按句柄）。旧第 10–12 例（列 hook、本地排序、本地筛选）按去本地能力决策不迁移。

**验证（2026-12-28）**：`cargo test -p rds-app --no-fail-fast` 33 个测试目标合计 **495 passed / 0 failed / 0 ignored**（其中 lib 146）；`cargo check -p rds-app --all-targets` 与 `-p rds-result-panel` 通过。刀 4 当时已构建 debug 包；后续用户真机点验后决定**刀 4 默认闭环**（SQL 结果 / 日志、非 SQL 单元输出、关光收起、WHERE 草稿下发、`origin_sql` 打开来源 SQL 等主路径通过），遗留视觉 / 交互统一项并入 #39 与刀 6 真机清单（§9.8），不再单独阻塞刀 4。

**fmt 漂移（不夹带）**：仓库无 `rustfmt.toml`，`rust-toolchain.toml` 固定 1.100.0 / rustfmt 1.11.0；`cargo fmt --check -p rds-app` 对大量**本特性未触碰的存量文件**（如 `editor_keys.rs`、`sql_jump.rs`、`main.rs` 等）也报风格差异，属工具链升级后的全仓存量漂移。本刀只对新建文件 `editor_cells_output_panel.rs` 跑 rustfmt；`result_panel/src/panel/render.rs`、`examples/preview.rs` 两个纯折行改动是本刀文件的格式补全，拟单独 style 提交，不与功能提交混杂；全仓统一 fmt 另开 chore 评估（建议先定 rustfmt 版本 / 增加 `rustfmt.toml`），不在特性分支批量重排。

**遗留**：#50 Dock 慢需 release 分段计时诊断（现有 release exe 为 2026-12-26 旧包，无分段证据不臆断根因）；#37 关 Tab 确认 A + 取消 / detach / 释放顺序；#39 标题栏 / 标签栏统一与弱边框（结果区先行，✕ 常显 / hover 口径并入）；#38 刀6 真机验收、文档回写收尾与本地合回 `main`（不 push）。

### 9.7 刀 5 完成记录（2026-12-28，关 Tab 确认 / 取消 / 迟到终态回收）

提交链（新→旧）：`96dc8c74` 刀5-3 静默回收执行态并丢弃迟到终态 → `7e61ddfe` 刀5-2 执行中关 Tab 确认并接入取消 → `850ae653` 刀5-1 单文档在途状态。（其间 `3c5cde1f` / `29c3cd72` / `802268ca` / `96e74f29` 为并行 result-panel 线提交，非本刀。）

- **在途判定按文档而非全局**（`850ae653`）：`DocumentFace` 新增 `executing` 只读位，app 网关汇总该文档 inflight / batch / notebook 三类执行态；`Entry::is_executing` 按文档判定，避免误用全局 `pump.is_busy` 把其他文档的执行算到当前 Tab；补三表命中与他文档不误判单测，workbench 各测试 / 辅助构造点同步补字段。
- **执行中关闭确认 A**（`7e61ddfe`）：seam `EditorGateway::cancel_execution` 经 app 既有 `cancel_run` 转发（受理口径沿用 `Ran::Delegated`）；关闭编排拆出执行中闸门，先弹「继续等待」（默认安全）/「取消并关闭」（Danger）；取消为异步请求，对话框如实说明「关闭 UI 不保证源库查询立即停止」。确认取消后复用事务 / 脏态后续闸门，避免重入被执行中框拦截；补齐 Fake / Recording / Seam 三个测试 mock。
- **关闭后静默回收 + 迟到终态丢弃**（`96dc8c74`）：`ExecPump` 增关闭墓碑 `ClosedDocuments`，泵事件入口按文档整体丢弃已关文档的迟到事件（不计数 / 不落库 / 不审计 / 不续跑 / 不通知宿主），避免 `store.clear` 后结果复活、关闭后仍弹成功 / 失败通知或推进已销毁的批 / 逐格队列；`unregister` 清理宿主 `Weak` 登记，避免 hosts 累积死引用。`Entry::detach_execution` 关闭时摘 batch / notebook 本地排程（停续跑、幂等 `finish_run`）、清 inflight、泵 `mark_closed` + `unregister`，不重复发后端中断（「取消并关闭」闸门已在刀5-2 发过一次），也不弹警告。
- **同文档重开**：同一 `DocKey` 重开时 `DocumentId` 复用，`open_and_report` 调 `reopen_document` 清墓碑，避免重开后新会话事件被上一轮墓碑误杀。
- **边界 / 遗留**：跨重开且旧查询仍在跑的**代际竞态**（旧查询终态跨重开到达）需引入 generation 才能彻底解决，登记 #55，不在本刀扩大；「执行中再点执行 = 先取消旧再发新」（刀5b Q1-B）未实现，需先核实 DML / DDL 中途取消的事务后果，随 #55 或独立刀处理。切 Tab 隔离结果 / 选中 / 滚动 / 右栏 / 日志由每文档独立 `EditorResultHost` + 内层 `WorkspaceDock` + 订阅天然保证，无需额外状态搬运。

### 9.8 #39 标题栏 / 标签栏统一 + 刀 6 自动化回归（2026-12-28）

**#39-a 统一两个 DockArea 的标签栏 chrome（`47e35862`）**

- 新增 `crates/workbench_shell/src/dock_chrome.rs`（**不读 settings** 的纯装配，避免 `workbench_shell → settings` 成环）：`tab_variant_from_setting(&str) -> TabVariant`（未知值回退 `Tab`）与 `apply_dock_chrome(&DockSkin, TabVariant, f32 max_width, &mut App)`，统一 `set_close_button_visible(true)` / `set_toggle_button_visible(false)` / `set_tab_bar_max_width` / `set_tab_variant`。
- 中央工作台 `crates/workbench/src/view/actions.rs::apply_tab_bar_settings` 改为块内读 settings 后调共享函数，`workspace.rs` 删分散 set；内层结果 Dock `crates/app/src/editor_workspace/dock.rs::new` 同样块读 settings 并 apply，保留 `set_center_emptiable(true, …)`。默认 `tab_bar_variant="tab"`、`tab_bar_max_width=200.0`（`crates/settings/src/model/appearance.rs`），外观零变化。
- 调查纠正「三套自建标签栏」初判：用户感知的三处标签栏底层都是 gpui-kit 原生 `DockArea` / `TabBar`——①左右侧边栏与②编辑器 / 洞察 / mock 同属中央工作台**一个** DockArea；③结果集页签是每个编辑器 Tab 内嵌的独立 `WorkspaceDock`。`result_panel/src/panel/tabs.rs` 是右栏详情页签，`insight/src/workspace/tab_strip.rs` 是洞察自建标签条（本刀未碰，列候选）。「不统一」根因是两个 DockArea 皮肤配置各自为政。

**#39-b 源库 / 分析徽标移到 `#` 序号表头（`8e40fac3`）**

- 权威语义用 `ExecChannel::origin()`（二值「源库」/「分析」，`runs_locally()` 把 `Accelerated` / `Federated` 归分析），**不用** `ResultEntry.analysis: bool`——后者是用户显式分析落表、决定是否摆刷新，语义不同，代码注释已写明不可互换。
- 数据链：`ResultSyncInput.channel`（`result_panel/src/panel/data.rs`）→ `ResultGridDelegate::set_channel` → `panel/lifecycle.rs` sync 段；app 主投影 `editor_result_view.rs` 构造带 `channel`；`examples/preview.rs` 补 `Default`。
- 渲染：`grid/header.rs::render_th` 仅在行号（`#`）列右端生成 `origin_badge`：`runs_locally()` 显示单字「析」（warning 色），否则「源」（primary 色）；样式照抄同文件 `type_badge`（浅底彩字、`px_1`、`rounded(px(3.))`、`text_size`、`flex_none`），**不改** `RESULT_ROW_NUMBER_WIDTH` 与列宽测量；corner 早退分支整格加 tooltip，文案物化为 `结果来源：{origin()}`。

**弱边框 / ✕ 显隐调查结论（留真机，未盲改）**

- vendor `TabBar` 在 Tab / Underline 变体下自带整条底部 1px 弱分隔线（`vendor/gpui-kit-1.1.0/crates/component/src/tab/tab_bar.rs`），结果工具栏**不应再加 `border_t`**，否则双线。
- 结果页 `inner_padding() = false`（`editor_result_page.rs`），vendor `content_frame` 因此无顶部留白，排除「padding 造成工具栏与标题间隔」。
- 结果工具栏是 `result_panel/src/grid/status.rs` 自绘高密度条（30px、`tab_bar` 底、仅 `border_b`），与统一容器 `workbench_shell/src/panel_toolbar.rs::PanelToolbar`（36px）口径不同；因 DBeaver 30px 几何与既有测试，本刀不强行替换，列真机观感项。
- ✕ 显隐 vendor 已原生实现（`dock/tab_panel.rs` 私有 patch：关闭钮常驻占位但 `opacity(0.)`、group_hover 浮出，占位不抖宽；中键关闭、脏文档先询问）。历史「单页无 ✕」根因是 `center_emptiable=false` 致最后面板 `close_panel` 静默 return，已在 `dock.rs` 修。

**刀 6 自动化回归（2026-12-28，本机 debug，`CARGO_BUILD_JOBS=1` / `RUST_TEST_THREADS=1`）**

- `cargo test -p rds-ui-guard`：**6/6 通过**。
- `cargo test -p rds-result-panel`：lib **604 passed** + `scroll_bench` **1 passed**（10 万行滚动帧预算），0 failed；`status.rs` 常量替换后复跑确认无回归。
- `cargo test -p rds-app --no-fail-fast`：首轮暴露 #39-a 测试夹具缺口——内层 `WorkspaceDock::new` 读 `Settings` 全局状态，`editor_result_row_ops`（**0 passed / 9 failed**）、`editor_result_view`（**14 passed / 18 failed**，共 32）、`editor_workspace_dock`（**0 passed / 1 failed**）三个集成 target 均 panic `no state of type rds_settings::model::Settings exists`，其余 target 全绿（lib 149、`editor_gateway` 91、`editor_exec_pump` 11 等）。按 `tests/editor_gateway.rs` 既有口径在测试夹具显式摆 `Settings::default()`（不弱化生产契约、不用 try_global 容错）：`editor_exec_pump.rs` 抽文件内 `init_test_app` 并替换 11 处；`editor_result_row_ops.rs` 入共享 `boot()`；`editor_result_view.rs` 同样抽 `init_test_app` 替换 19 处；`editor_workspace_dock.rs` 测试开头内联注册。复跑 **row_ops 9 / result_view 32 / workspace_dock 1 全绿**，pump 11 例保持绿。
- `cargo test -p rds-workbench --no-fail-fast`：lib **353 passed** 与其余集成 target 全绿；仅 #54 两个**刀5 / #39 之前已存在的基线红**，与本特性无关，不谎称全绿、不夹修：
  1. `connection_render_matrix::outline_section_collapses_from_its_whole_title_row`：panic 缺 ElementId `conn-sec-body-conn`（注册路径停在 dialog 层，疑似 gpui-kit 1.1.0 升级后 headless 对话框 scope / 帧语义失修；该测试最后更新 2026-11-22）。
  2. `data_source_lifecycle::network_profile_secrets_are_encrypted_and_masked_in_list`：断言「解析需拿到明文」`left: "AES:…"`（密文）vs `right: "jump-secret"`，疑似测试密钥 / 解密路径（同 binary 其余 28 例含其他 secret 用例通过）。
- ui-guard 基线处置：`editor_output_log_panel.rs` 未读红点两个尺寸提为 `LOG_DOT_SIZE` / `LOG_DOT_TOP_OFFSET` 常量；`result_panel/src/grid/status.rs` 展开态裸 `px(3.)` 改引用既有 `ui::RESULT_TOOLBAR_PADDING`（同值单源，无视觉变化）；`result_panel/src/column_browser.rs` 四张元数据列宽（已按列枚举集中，后续令牌化进 `result_panel/ui.rs`）与上述红点常量在 `workspace_ui_contract.rs` BASELINE 登记并写中文理由。**已知扫描器盲区**：guard 遇文件中部首个 `#[cfg(test)]` 即 `break`，`grid/header.rs` 本次徽标 px 位于该标记之后被漏扫（guard 报 0）；本刀不改扫描器（改它需重校全仓基线，风险大），登记遗留。

**真机验收（自动化不覆盖主观视觉项）**：#39 弱边框深浅、✕ 是否需要激活态常显（当前 hover 浮出 + 占位不抖）、`#` 表头「源 / 析」单字徽标与 tooltip、行号列是否需因徽标加宽、结果工具栏与标题行间隔，均需 `cargo run -p rds-app` 真机截图确认；真机确认前不盲改 `RESULT_ROW_NUMBER_WIDTH`，也不给结果工具栏加 `border_t`。完整可勾验清单见交付对话与 §6.2。

**提交与合入边界**：刀 6 回归修复按文件定向分提交（app 测试夹具 / ui-guard 合规 / 文档回写），**不夹带**并行 analytics 文档线——工作区 `result-set-discussion-minutes-2026-12-27.md` 的未提交改动与两个 untracked `docs/architecture/analytics_resource/*.md` 一律不 add。合回 `main` 与 push 均需用户明确授权；合前协调 linked worktree `D:\RdataStation\RDS\rds-main-rel`（检出 `main`）。
