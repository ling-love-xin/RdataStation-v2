# 能力释放的必要性与工作量评估（针对"点击卡顿 / 闪退"）

> 结论先行：**当前闪退与卡顿，没有一类是"组件能力没释放"直接造成的。** 7 类崩溃全部落在
> 我们自己的 id 唯一性、更新时序、焦点/线程上下文上；卡顿落在 **UI 线程同步 I/O 与"每操作新建 Tokio 运行时"** 上
> （2026-12-01 修订：原句尾的"notify 面过宽"已作废，见 §3 末修订块与 A2/A3 审计文档）。
> "释放能力"的真实价值是**缩小自建代码面积，从而减少这些 bug 的发生面**——是间接收益，不是修复手段。
>
> 取证产物（均在 `.rds/tmp/`，gitignore）：`panic_agg.txt`（崩溃点聚合）、`blocking_surface.txt`
> （block_on / notify 分布）、`dup_ids.txt`（ElementId 字面量重复扫描）。原始日志 `.rds/logs/panic-*.log`。

---

## 1. 闪退的真实分布（45 条日志 / 29 个崩溃点 / 2026-09-20 → 2026-11-25）

| # | 类别 | 条数 | 占比 | 归属 | 现状 |
|---|---|---|---|---|---|
| 1 | `Duplicate a11y node id` | **22** | 49% | 我们的 ElementId 唯一性 | **debug 构建才 panic**（gpui 原文："In a release build, this node would be silently discarded from the a11y tree"）；最近一次 2026-11-15 |
| 2 | PG `ColumnDecode` 上 `.unwrap()` | 8 | 18% | `driver/native/postgres*` | **已消除**：驱动已重写，现为 `if let Ok(Some(v)) = row.try_get(..)`（`postgres_native.rs:379-445`） |
| 3 | 实体重入 / `RefCell already borrowed` | 5 | 11% | 更新时序 | **仍存在**："cannot update `EditorPanel` while it is already being updated"、"cannot read `ListState<QuickOpenDelegate>`…"、"attempted mutable App borrow…" |
| 4 | `set_focus called more than once in a single frame` | 4 | 9% | 焦点管理 | **最新一条就是这个（2026-11-25，`gpui-fast-0.1.17`＝当前版本）** |
| 5 | `panic in a function that cannot unwind` | 3 | 7% | 双 panic / FFI 边界 | 待复现定位 |
| 6 | `InvalidKeystrokeError { keystroke: "secondary-enter" }` | 2 | 4% | keymap 配置 | **已修**：`main.rs:398` 注释"旧 `secondary-enter`"，改用静态绑定 |
| 7 | `there is no reactor running`（`mysql_native.rs:680`） | 1 | 2% | 线程上下文 | 2026-11-20，repo 侧：在无 Tokio runtime 的线程调异步客户端 |

**读法**：
- 第 1 类占一半，但**在 release 构建里不会崩**（只会丢无障碍节点）。所以如果你看到的闪退来自 beta 包（release），元凶是第 3/4/5/7 类；如果来自 `cargo run`（debug），第 1 类才是主凶。这个分支必须先用当前构建复现一次才能收敛。
- 第 2、6 类已在代码层面消失，属于**旧日志**，不构成当前问题。
- 第 4 类（`set_focus` 一帧两次）是**当前版本仍在崩**的唯一已确证项。

## 2. ElementId 的排查结果（"22 条"到底来自哪）

扫 `crates/`（不含 tests/examples）里 83 个字面量 id，**只有 6 个字面量出现两次，且全部是互斥分支或不同面板**：

| 字面量 | 位置 | 判定 |
|---|---|---|
| `mock-lib-history` | `mock/generator_library/pick.rs:290` / `:303` | 互斥分支 |
| `editor-result-array-toggle` | `result_panel/grid/cell.rs:597` / `:627` | 收起态 / 展开态互斥 |
| `scratchpad-panel` | `scratchpad_view/chrome.rs:246` / `:568` | 不同视图 |
| `metadata-search-host` | `workbench/metadata_search.rs:242` / `:431` | 不同视图 |
| `md-pane` | 同文件 `:457` / `:494` | 不同视图 |
| `search-results-host` | `workbench/search_results.rs:113` / `:291` | 不同视图 |

→ **字面量不是主因**。22 条冲突来自**动态拼接 id**（`("cell", row, col)`、`ElementId::Name(format!(...))` 这类）在
同一帧里同值，例如：同一组件被两个实例同时挂载、virt 列表复用 id 时未带容器前缀、或 hover/选中态各画一份。
这类要靠"id 必须带宿主 entity 前缀"的规范 + 渲染树快照比对来抓，靠扫字面量抓不到。

## 3. 卡顿的真实面（不是"组件不会动"）

非测试代码统计（`blocking_surface.txt`）：

| crate | `block_on` | `cx.notify()` | `window.refresh()` | `thread::sleep` |
|---|---|---|---|---|
| scratchpad | 48 | 106 | 1 | 2 |
| workbench | 46 | 167 | 35 | 4 |
| analytics_resource | 32 | 24 | 9 | 0 |
| connection_dialog | 27 | 50 | 2 | 0 |
| insight | 21 | 101 | 0 | 3 |
| database | 13 | 106 | 1 | 6 |
| result_panel | 0 | **151** | 11 | 0 |
| **合计** | **225** | **846** | **63** | **38** |

> **口径修订（2026-12-01）**：本表是**标量计数**（含 `examples/` 与 `#[cfg(test)]` 块），只用于看分布。
> 剔除后精确值为：`block_on` **172**、`cx.notify()` **831**、`window.refresh()` —— 见
> `docs/architecture/audits/a2-a3-blocking-and-runtime-audit.md` §0。**分布结论不变**（workbench / scratchpad /
> analytics_resource 仍是 `block_on` 大头，result_panel 仍是 notify 大头），但"数量大"不等于"每帧都跑"。

其中 `block_on` 落在 UI 形态文件（`state/render/view/panel/dialog`）的：**26 处 / 4 文件**
（`connection_dialog` 16：`managers.rs` 8、`state.rs` 5、`render.rs` 3；`workbench/plugin_tab/panel.rs` 10）。

逐点核实了 4 个典型，结论分三种：

| 位置 | 实际行为 | 判定 |
|---|---|---|
| `render.rs:485-495` 测试连接 | 闭包内 `block_on`，但调用处 `app.background_executor().spawn(...)`（`:1102-1104`） | **已正确**，不是卡顿源 |
| `state.rs:198` `refresh_meta`（6 条目录查询合一） | 由 `render.rs:420` 的 `meta_refreshed` 一次性标记守护 | **一次性开销**，不是每帧 |
| `state.rs:447` `refresh_env_policies`（同步版） | 由 `render.rs:401` 在"环境值 ≠ 已加载值"时调用，**在 UI 线程 block_on 查库**；异步版 `:472` 走 `background_executor`（`render.rs:184` 用异步版） | **真卡顿点**：切环境后第一帧顿一下（一次性，但仍压 UI 线程） |
| `plugin_tab/panel.rs:189`（共 10 处同型） | `cx.spawn(async { handle.block_on(...) })`；源码注释称"跑在 gpui 后台线程" | **真卡顿点 + 认知错误**：`cx.spawn` 是 **foreground**（`gpui-pre/src/app.rs:2445` 原文 "on the main thread"），`block_on` 直接阻塞 UI 线程 |

`result_panel` 151 处 notify + workbench 167 处 → 每次交互都可能整实体重绘，这是"点一下卡一下"的结构性来源，
与组件无关，与"通知粒度太大"有关。

> **修订（2026-12-01，见 `docs/architecture/audits/a2-a3-blocking-and-runtime-audit.md`）**
> 上一段是**按标量计数的推测**，已被结构统计推翻：831 处 `cx.notify()` 里 295 处在事件回调实参内，
> 536 处在普通方法里；**词法上落在 `render_*` 函数体内的 16 处（notify 7 + refresh 9）逐个回查后
> 全部是"渲染时创建、事件时执行"的订阅/点击闭包**（`cx.subscribe_in`、`Rc<dyn Fn>`、`on_click`），
> 渲染期执行 **0 处**。所以"notify 面过宽导致每帧重绘"不成立，本卡 P1-⑦ **整条作废**。
> 真正决定"卡不卡"的是**点击路径里的同步 I/O 与每操作新建 runtime**（同文档 §3）。

---

## 4. 必要性分级（判据：是否直接影响闪退/卡顿）

| 档 | 事项 | 为什么必须/不必 | 与"能力释放"的关系 |
|---|---|---|---|
| **P0** | ① ElementId 唯一性规范 + 动态 id 扫描 ② 实体重入（5 条）③ `set_focus` 一帧两次（当前版本仍在崩）④ 无 runtime 调异步（1 条）⑤ `cannot unwind` 3 条定位 | 直接决定"崩不崩"，且全部在 `crates/` 内可闭环 | **无关**：换组件不会自动消除 |
| **P1** | ⑥ UI 线程 `block_on` 下沉（真热点：`plugin_tab` 10 处 + `refresh_env_policies` 1 处 + source picker 展开节点）⑦ ~~热路径 notify 收敛~~（**作废**，渲染期执行实测 0 处） | 直接决定"卡不卡" | **无关**：属线程与调用频次 |
| **P2** | ⑧ `table` 6 钩子 ⑨ `input` 补全接线（替掉自建 187 行）⑩ `dock`（`dock_locked`/`TabGroupRenderer`）⑪ `kbd`/`breadcrumb` ⑫ `text`→`TextView` markdown 预览 | **间接**：削掉自建面积，自建 UI 正是 id 冲突与重入的高发区 | **就是能力释放本身** |
| **P3** | `message`/`bubble`/`carousel`/`speech`/`rating`/`stepper`/`questionnaire`/`color_picker`/`native_menu`/`plot` | 场景不匹配，接了也没人用 | 释放了也无收益 |

**"完全释放"不必要**。真正必要的是 P0+P1；P2 只做能给"减少自建代码"带来实质收益的 5 项；P3 明确不做。

一个可验证的因果链（这是"释放能力"唯一站得住的论证）：
> 自建 UI 越多 → 自己管 id 唯一性、自己管更新时序、自己管 focus 的代码越多 → P0 的三类 bug 发生面越大。
> `result_panel` 自建 grid（`cell.rs` 里手写 `("editor-result-…", row_ix*64+col_ix)` 的 ElementId）就是这条链的样本
> （该 crate 149 处 notify 经核查 0 处渲染期执行，不构成"卡"的原因，只是"自建面积大"的证据）。

---

## 5. 工作量（按调用点/文件数估，非拍脑袋；人日为估算值）

估算口径：单点改造含"改代码 + 单测/手测回归"，不含跨模块设计；已按实测调用点数给出区间。

| 档 | 事项 | 实测面积 | 估算 |
|---|---|---|---|
| P0-① | ElementId 规范 + 动态 id 扫描工具 + 逐个修 | 83 个字面量已扫（6 处已排除）；需扫 `ElementId::Name(format!)` / tuple 形态 | **1.5–2 人日** |
| P0-② | 实体重入：把"回调里 update 正在更新的实体"改为事件投递 | 5 条日志 / 3 个实体（EditorPanel、EditorHostPanel、`ListState<QuickOpenDelegate>`） | **1 人日** |
| P0-③ | `set_focus` 一帧两次 | 需定位一处双 focus 的渲染路径（对话框首帧最可能） | **0.5 人日** |
| P0-④ | mysql 无 runtime | `mysql_native.rs:680` 单点，包一层 runtime 或改调用方 | **0.5 人日** |
| P0-⑤ | `cannot unwind` | 3 条无明确栈，需带最新构建复现 | **0.5–1 人日（排查）** |
| P1-⑥ | UI 线程 `block_on` 下沉 | UI 形态 26 处，其中"每次交互都跑"估 8–12 处（`refresh_env_policies` 2 处 + `plugin_tab` 10 处为主） | **1–1.5 人日** |
| P1-⑦ | ~~渲染期 notify/refresh 收敛~~ → **作废** | 实测渲染期执行 **0 处**（16 处"词法在 render 内"的全是订阅/点击闭包）；该项无对象 | **0 人日**（原估 3–4 人日） |
| P2-⑧ | `table` 6 钩子（§5.6） | 结果集单 crate | **1.5 人日** |
| P2-⑨ | `input` 补全接线 | 替换 `body/completion.rs` 187 行 | **3–5 人日** |
| P2-⑩ | `dock` 释放 | `dock` 66 处引用 | **2 人日** |
| P2-⑪ | `kbd`/`breadcrumb` | 各 1 个组件 + 2–3 处接入 | **0.5 人日** |
| P2-⑫ | `text`→`TextView` markdown | 只读预览一处入口 | **2 人日** |

**P0 合计 4–5.5 人日；P1 合计 4–5.5 人日；P2 合计 9–11 人日。** 先做完 P0+P1（约 9–11 人日）再谈 P2，
因为 P0/P1 是"每天在发生"的成本，P2 是"以后少踩坑"的收益。

---

## 6. 建议执行顺序

1. **先复现再动手**：用当前构建（`gpui-pre 0.3.12`）跑一次崩溃场景，确认 22 条 a11y 是否已不复现、第 4 类是否仍复现。
   这一步决定 P0 的优先级排序，不做就等于瞎修。
2. **P0 按"当前版本仍能复现"排序**：`set_focus`（已确证）→ 实体重入（5 条）→ a11y id → 无 runtime → `cannot unwind`。
3. **P1 单独立项**：`plugin_tab` 的 10 处 `cx.spawn` 内 `block_on`（真在主线程，注释写反了）+ `refresh_env_policies` 渲染期同步查库 + source picker 展开节点（每 schema 一套 runtime + 一次往返）。notify 收敛项已作废。
4. **P2 只做 ⑧⑨⑪⑫**，`dock`(⑩) 看并行会话进度再定。
5. 每项单独分支、一刀一 commit、验证后合 main 并删分支（沿用既有规矩）。

## 7. 两个附带发现（与本次问题无直接因果，但应记录）

- 根 `Cargo.toml` **没有 `[profile.release]` 段**：release 走默认（`panic=unwind`、无 lto）。当前没出问题，
  但如果后续出现"release 也闪退"，第一件事是确认 panic 是否被 `catch_unwind` 吞掉而没有日志。
- ~~`Cargo.toml:294` 附近的注释仍写 "vendor 一份 gpui-component **0.8.0**"（注释过期）~~ —— **2026-12-13 已修**：该段注释随 0.13.0 升级改为 0.13.0 口径（`[patch.crates-io]` 上方，行号已移到 ~398），并改指 `gpui-kit-0.13.0-upgrade-report.md` §4 的 23 文件补丁清单。
