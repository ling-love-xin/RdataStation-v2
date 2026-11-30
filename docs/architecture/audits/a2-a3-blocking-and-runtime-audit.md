# A2 / A3 审计：Tokio 运行时生命周期 与 点击路径阻塞

> 状态：**审计完成，仅记录，未改代码**
> 时间：2026-12-01 ｜ 范围：`crates/` 全部非测试、非 `examples/` 的 `.rs`（1127 个源文件里剔除 `#[cfg(test)]` 块与 `examples/`）
> 原始数据：`.rds/tmp/a23_probe_v3.json`、`a23_probe_v3.txt`（脚本 `a23_probe_v3.py` 可复跑）
> 上游：`docs/architecture/audits/audit-program.md` A2、A3 两项；`docs/architecture/ui/stability-and-capability-release-triage.md`（本文件对其 P1-⑥/⑦ 做了修订）

---

## 0. 方法与两处口径修正（先说清，否则数字不可信）

| 版本 | runtime | block_on | notify 在循环内 | render 内 notify | 结论可用性 |
|---|---|---|---|---|---|
| v1（朴素正则） | 40 | 205 | 84 | **140** | ❌ 三处系统性误报 |
| v3（本文件采用） | **28** | **172** | — | **7** | ✅ 逐点回查源码验证 |

修正的三处：

1. **注释与字符串必须先掩码**。`//` `/* */`、`"…"`、`r#"…"#`、`'x'` 一律置空再统计，否则注释里出现的 `.notify()` 会被计入。v3 用带状态的扫描器实现（含嵌套块注释）。
2. **"闭包内外"必须用括号配对，不能用花括号**。v1 的闭包正则 `\|…\|\s*{` 已经消费了 `{`，随后再 `find('{')` 必然跨到下一个块，导致 `.on_click(|..| { .. })`、`.on_click(|..| match .. { .. })` 里的调用全部被判成"渲染期直调"。v3 改用**实参括号区间**：调用点落在 `.on_*()` / `.defer_in()` / `.defer()` / `.spawn()` / `.update()` / `.when()` 的括号内即归为"回调内"。这一条把 render 内 notify 从 140 压到 **7**。
3. **`examples/` 与 `#[cfg(test)]` 不是产品路径**。v1 把 `examples/preview.rs`、`#[cfg(test)] mod tests` 里的 `Runtime::new().unwrap()` 也算进去了（例如 `connection_probe.rs:114` 是测试函数 `driver_not_found_is_error`）。v3 排除后 40 → **28**。

结论都以 v3 为准；v1/v2 结果留在 `.rds/tmp/` 供对照，不作为依据。

**还有一处 v3 自身也没解决的语义问题（人工回查补上）**：`.on_click` / `.on_toggle` / `cx.subscribe_in(…)` 这类回调，**代码位置就在 render 函数体里**（渲染时创建、事件时执行）。括号配对只能判断"在回调实参内与否"，而 `Rc<dyn Fn>`、`cx.subscribe_in` 的闭包并不出现在 `.on_*()` 的实参位置上，于是被算成"渲染期直调"。这 16 处（notify 7 + refresh 9）已逐个打开源码确认归属（见 §4 表），**全部是回调，渲染期执行 0 处**。

---

## 1. 结论摘要

| 用户反馈的症状 | 本审计的结论 | 证据 |
|---|---|---|
| "点击卡顿" | **成立，但与"组件能力没释放"无关**。根因是 3 类：① 在 UI 线程上做网络/库 I/O；② 同一个动作里按条/按 schema 重复新建 Tokio 运行时；③ 在渲染期做"值变了就查询"的探测 | §3.1 / §3.2 / §3.3 |
| "卡顿是 notify 太少/太多造成的" | **不成立**（本轮推翻我此前在 triage 文档里的推测）。831 处 `cx.notify()`：295 在回调实参内、536 在普通方法里；词法上落在 `render_*` 体内的 16 处经逐个回查**全部是"渲染时创建、事件时执行"的订阅/点击闭包**，渲染期执行 = **0** | §4 |
| "闪退也是没释放能力造成的" | 仍维持 triage 结论：45 条 panic 无一来自"组件能力未释放" | triage §2（本审计未重复） |

**一句话**：卡顿是**线程与频次**问题，不是组件能力问题；能直接改的只有 5 类点，其中 2 类是"把已有的正确写法复制过去"（仓库里已经有 3 个正确样板）。

---

## 2. A2：Tokio 运行时生命周期（28 处，四类）

**为什么重要**：`Runtime::new()` 创建的是**独立线程池 + IO driver**（multi-thread 默认按 CPU 核数起 worker）。在 UI 线程上建它、再 `block_on`，等于"为了跑一条查询，先起一套线程池"。

### 2.1 已经存在的正确样板（3 处，可复用但未复用）

| 位置 | 写法 | 说明 |
|---|---|---|
| `crates/connection_dialog/src/services/rt.rs:17-20` | `OnceLock<Option<Runtime>>` + `get_or_init` | **本仓最佳实践**，文件头注释就是把问题写在脸上的：*"对话框首开时会串起十几条『同步 UI → 异步 store』的查询，每条都新建一个 Runtime…9 次创建 ≈ 9 次线程池启停，全压在同一帧的 UI 线程上——首次打开明显发涩"*。**但它是 `pub(crate)`，只对 `connection_dialog` 可见** |
| `crates/app/src/main.rs:515` | `Builder::new_multi_thread()` 一次 | 启动期初始化全局系统，合理 |
| `crates/connection_dialog/src/components/connection_dialog/state.rs:486-492` | `cx.background_executor().spawn` + 复用 `rt::runtime()` | **正确下沉的样板**：查库在后台线程、不新建运行时、完成回主线程 |

### 2.2 按操作/按行新建（可疑，24 处）

按"触发频次"分三档（档位是本审计的判断，行号是实测）：

| 频次 | 位置 | 触发时机 |
|---|---|---|
| **高**（每次交互 / 每条记录 / 每个 schema） | `workbench/src/components/source_picker/load.rs:39`、`:49`、`:122` | 展开树节点；`load_db_layer` 里**每个 schema 再建一个** |
| | `connection_dialog/src/components/connection_dialog/render.rs:1362` | 批量保存时**每条草稿建一个**（在后台线程，不卡 UI，但纯浪费） |
| | `connection_dialog/src/components/connection_dialog/render.rs:491` | 点"测试连接" |
| | `scratchpad/src/scratchpad_view/actions.rs:729`、`workbench/src/panels/shared.rs:635` | 每次取 scratchpad store |
| **中**（每次操作） | `workbench/src/services/db_navigator.rs:36`、`nav_runtime.rs:39`、`persist_jobs.rs:167`/`:210`/`:355`、`project_session.rs:58` | 加载导航树 / 桥接运行时 / 每次持久化 |
| | `analytics_resource/src/jobs/mod.rs:312`、`scratchpad/src/jobs.rs:247`、`database/src/nav_jobs/worker.rs:351`/`:735`/`:851` | 每个后台 job |
| | `project/src/service.rs:145`、`insight/src/service/mod.rs:441`、`mock/src/history.rs:262` | 每次构造 service / 每次 drive |
| **低**（每实例 / 启动） | `app/src/editor_ports/exec.rs:57`、`sql.rs:45` | 每个编辑器端口 |
| | `kernel/src/session.rs:180` | 内核专用线程 **1:1**，注释明确"全程不碰 UI 线程"——**合理，不动** |

### 2.3 已书面论证、属"主动不释放"（1 处）

`crates/store/src/persistence/global_db.rs:233-254` `acquire_sync`：每次同步取连接建一个 `new_current_thread` 短命 runtime，并在返回前 `drop`。原注释给了理由——"`Semaphore`/`Mutex` 不绑 reactor，新 runtime 只当驱动器；代价是每次调用建销一个 runtime（微秒级），而这些调用都在事件路径上，不在渲染里"。

**本审计不推翻这个判断**，但登记一条待核项：`acquire_sync` 的调用方是否全在事件路径（若任一处来自 render，这条论证就不成立）。核对方式见 §6 待办。

### 2.4 A2 的处置建议

| 档 | 动作 | 面积 | 估算 |
|---|---|---|---|
| **R2（排期）** | 把 `connection_dialog/services/rt.rs` 的 `runtime()` 提到 `crates/shared`（或 `kernel`），供全 workspace 复用；高/中频 24 处里逐点替换 | 1 个新公共 API + 24 个调用点 | **1 人日**（改造）+ **0.5 人日**（逐点回归） |
| **R3（不做）** | `global_db.rs:241`、`kernel/session.rs:180` | — | 不改 |

> 注意：替换时不能简单照抄——`rt::runtime()` 的边界写着"不要在 async 上下文里 `block_on`"（tokio 会在 runtime 内嵌 runtime 时 panic）。这 24 处里有 6 处已在 `async` 块内（如 `render.rs:1362`），只能改成 `await` 或统一走 `background_executor`。

---

## 3. A3：点击路径阻塞点（按严重度）

### 3.1 【最重】source picker 展开节点：N 次运行时 + N 次网络往返，全在 UI 线程

**链路（实测）**：

```
dialog.rs:248  on_toggle（点击展开箭头，UI 线程）
  └─ dialog.rs:252  window.refresh()
  └─ dialog.rs:254  load_db_layer(...)          ← 同步调用，UI 线程
       └─ load.rs:237  query_catalogs()          ← Runtime::new() + block_on
       └─ load.rs:242  query_schemas()           ← Runtime::new() + block_on
       └─ load.rs:259  for schema in &schemas {
                        query_tables(...)        ← 每个 schema 各来一次
                      }                          ← Runtime::new() + block_on × N
       └─ load.rs:279  window.refresh()
```

**后果**：展开一个 50 schema 的 PG/Oracle 连接 = **52 次 `Runtime::new()` + 52 次串行网络往返**，期间 UI 线程完全不可交互。这不是"某些连接才慢"，是**随 schema 数线性变慢**，schema 越多越像"卡死"。

**注意**：`load.rs:230` 有缓存判断（`db_cache.is_loaded` 命中直接返回），所以只有**首次展开**会付这个代价；但首次展开正是用户对"打开面板"的观感所在。

**处置**：`on_toggle` 只切展开态 + 显示占位行，`load_db_layer` 整体挪到 `cx.background_executor().spawn`，完成后回主线程 `db_cache.put` + `notify`。**估 0.5–1 人日**（含把 `Rc<RefCell<PickerState>>` 换成可跨线程的持有方式，这块是本项唯一的真难点）。

### 3.2 【重】插件面板 10 处 `cx.spawn` 内 `block_on`，且注释写反了框架语义

`workbench/src/panels/left_tabs/plugin_tab/panel.rs` 10 个动作（`refresh_driver_registration`、`retry_plugin`、`set_plugin_enabled`、`bulk_set_plugin_enabled`、`bulk_retry_failed_plugins`、`uninstall_plugin`、`regenerate_checksums`、`reload_plugins`、`install_package`…）都是同一形态：

```rust
cx.spawn(async move |_this, cx| {
    handle.block_on(async { mgr.xxx().await });   // :189 :222 :287 :289 :379 :456 :513 :561 :635 :682
    ...
}).detach();
```

`panel.rs:285` 的注释写着：**"block_on 跑在 gpui 后台线程（cx.spawn 的 executor），不阻塞 UI 线程"**。

**这条注释是错的。** `gpui-pre-0.3.12/src/app.rs:2445-2457`：

> `/// Spawns the future returned by the given function on the main thread.`
> `self.foreground_executor.spawn(...)`

`Context::spawn`（`context.rs:225`）只是转发到 `App::spawn`，也就是**foreground（主线程）执行器**。所以 `handle.block_on` 在 `cx.spawn` 里 = 在主线程上阻塞等 I/O：**插件页的安装/启停/重试/卸载全部会让窗口无响应**，装插件时尤其明显。

**处置**：改成 `cx.background_executor().spawn(async move { mgr.xxx().await })` + 用 `AsyncApp` 回主线程更新（`state.rs:486` 就是这个写法）。10 处同型，可一次性收口。**估 1 人日**。

### 3.3 【中】连接对话框：渲染期同步查库（切环境）

`connection_dialog/src/components/connection_dialog/render.rs:391-402`：

```rust
if env_policies_loaded_for.borrow().as_deref() != Some(env_now.as_str()) {
    self.refresh_env_policies(&env_now);   // → state.rs:436 同步版 → :447 block_on 查库
}
```

- 触发条件：所选环境 ≠ 已加载环境 → **切环境下拉后的第一帧**。
- 同文件 `:184` 已经有**异步版** `refresh_env_policies_async`（走 `background_executor` + 共用 runtime）。
- 即：**正确实现已在同文件里，渲染期探测仍在用同步版**。

**处置**：`:401` 改为调用异步版（回填标记在异步完成后再写）。**估 0.5 人日**。

### 3.4 【中】管理器入口的 8 处同步查询

`connection_dialog/.../managers.rs:85`/`:97`/`:227`/`:437` 等 8 处 `rt.block_on`，由 `:790`/`:990` 的事件回调进入（新建/编辑管理项的提交路径）。属"用户主动点了保存，等一下"可接受，但同样是 UI 线程阻塞，且用的是 `rt::runtime()`（**运行时已复用**，这点是对的）。

**处置**：并入 §3.3 的对话框下沉批次，不单独立项。**估 0.5 人日**。

### 3.5 【轻】后台线程里的"每条一个 runtime"

`render.rs:1369`/`:1371` 在 `app.background_executor().spawn` 内（**真后台，不卡 UI**），但 `for (draft…) in pending` 里每条都 `Runtime::new()`。批量保存 10 条 = 10 套线程池启停。

**处置**：随 §2.4 的共用运行时改造一起解决，不单列。

---

## 4. A3 的另一半：推翻"notify 风暴"

| 指标 | 实测 | 说明 |
|---|---|---|
| `cx.notify()` 总数（非测试、非 examples） | **831** | 与 triage 的 846 差 15，差异来自剔除 `examples/` 与 `#[cfg(test)]` |
| 位于回调实参内（点击/延迟/后台任务） | **295** | "事件发生 → 通知重绘"，正常用法 |
| 其余 | **536** | 分布在普通方法 / 更新函数里（保存、加载、状态机流转后通知），也属正常 |
| 词法上落在 `render_*` 函数体内的 | 16（notify 7 + refresh 9） | ← 这是 v3 的机械统计结果 |

**对这 16 处逐个回查后的结论：其中 0 处是"渲染期执行"。** 全部是"在 render 里创建回调"这类合法写法：

| 位置 | 实际归属 | 依据 |
|---|---|---|
| `database/nav_view/chrome.rs:49`、`:134`、`:170`、`:210` | `cx.subscribe_in(&input, window, \\|..\\| match ev { Change => cx.notify() })` 订阅回调 | `chrome.rs:36-51` 可见订阅体 |
| `insight/workspace/sample.rs:153`、`:174` | 同上（`col_search` / `picker_search` 两个输入框的订阅） | `sample.rs:145-176` |
| `workbench/panels/property_panel/render.rs:60` | 同上（"过滤属性…"输入框订阅） | `render.rs:46-63` |
| `result_panel/grid/cell.rs:339`、`:492` | `on_click` 闭包（行数组展开） | `cell.rs:325-342`，`changed` 后 `refresh` |
| `workbench/components/source_picker/dialog.rs:252`、`:340`、`:551/555/569/578/593` | `on_toggle` / `on_select` 的 `Rc<dyn Fn>` 回调 | `dialog.rs:248-257` |

**因此：不存在"渲染期自刷新风暴"。"notify 数量"与卡顿之间没有证据支持的因果关系。**

triage 文档里"`result_panel` 151 处 notify → 每次交互都可能整实体重绘"是**按标量计数的推测**，结构统计不支持（该 crate 149 处 notify 中 0 处渲染期执行）。已在该文档对应位置插入修订说明，P1-⑦ 的工作量从 3–4 人日改为 **0 人日**（该项作废），判据也从"notify 总数"改为"渲染期执行"。

**唯一残留的 smell**（P2 微项，不影响卡顿）：63 处 `window.refresh()` 中有相当一部分与同一回调里的 `cx.notify()` 并用。`refresh()` 强制立即重绘、绕过 gpui 的失效合并；`notify()` 已经够用。逐点删 `refresh()` 是"减少一次多余帧"的收益，量级远小于 §3 三项，**建议只在顺手改到的文件里清理**，不单独立项。

---

## 5. 分级与工作量

| 档 | 事项 | 位置 | 估算 |
|---|---|---|---|
| **P0（先做）** | ① source picker 展开节点下沉（§3.1） | `source_picker/load.rs` + `dialog.rs:248` | 0.5–1 人日 |
| | ② 插件面板 10 处 `block_on` 移到后台 + 删掉错误注释（§3.2） | `plugin_tab/panel.rs` | 1 人日 |
| **P1** | ③ 切环境的渲染期同步查库改异步（§3.3） | `render.rs:401` | 0.5 人日 |
| | ④ 共用运行时上提到 `shared`，替换 24 处（§2.4） | 24 个调用点 | 1 + 0.5 人日 |
| **P2（微项）** | ⑤ 回调里与 `notify()` 并用的 `window.refresh()` 顺手清理 | 涉及文件随 ①②③ 一起改 | 0（顺手） |
| **作废** | ~~"notify 收敛（3–4 人日）"~~ | 渲染期执行实测 0 处，该项无对象 | — |
| **P3（不做）** | `global_db.rs:241`、`kernel/session.rs:180`、`examples/` | — | — |

**P0 合计 1.5–2 人日；P1 合计 1.5–2 人日。** 全部完成 3–4 人日（原 triage 估 P1 合计 4–5.5 人日，其中 3–4 人日属作废项）。

**执行顺序的理由**：① 和 ② 是用户**每天都会碰**的两个动作（展开树、开插件页），改完立刻能感觉出来；③ 是"切环境"的顿感；④ 是上面所有的**放大器**（不换运行时，单纯下沉也能把卡顿削一半，但每条仍要付一次线程池启停）。

---

## 6. 未完成项与待拍板（如实记录）

1. **`acquire_sync` 的调用方未逐一核对**（§2.3）。它的"不在渲染里"是注释断言，本审计**没有验证**。待办：`rg "acquire_sync" crates/` 逐点回到调用链上游，确认无一处在 render 内。
2. **用户看到的"闪退"是 debug 还是 release 包未确认**（triage 遗留）。这决定 P0 排序，但不影响本文件的卡顿结论（卡顿在两种构建下都存在）。
3. **`cx.spawn` → 主线程 这条判断的适用范围**：本审计引用的是 `gpui-pre 0.3.12`（`Cargo.lock` 现用版本）。若将来升级 `gpui-pre`，需重新确认 `App::spawn` 的 executor 归属。
4. **`nav_jobs/worker.rs:351` 的 `picker_catalog_schemas`** 建运行时在 worker 线程内，看起来合理，但它是"每个 job 一套"，与 §2.2 中频同类，未单独验证。
5. 本文件**未改任何代码**；§5 的所有工作量均为估算（人日），不含 Cargo 编译验证时间。
