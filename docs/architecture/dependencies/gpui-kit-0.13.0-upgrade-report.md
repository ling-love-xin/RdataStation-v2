# gpui-kit 0.12.0 → 0.13.0 升级报告

> 升级前核对见 [`gpui-kit-0.13.0-upgrade-verification.md`](./gpui-kit-0.13.0-upgrade-verification.md)（补丁逐项吸收判定）。
> 上一次升级（0.10.0 → 0.12.0）见 [`gpui-kit-0.12.0-upgrade-report.md`](./gpui-kit-0.12.0-upgrade-report.md)。
> 分支：`upgrade/gpui-kit-0.13.0`（自 `main` 的 `2a85e103` 开出）。

## 1. 结论

1. **升级可行且已完成到可编译、可测试的程度**：`vendor/` 两个包替换为 0.13.0 官方源码，27 个私有补丁三方合并落位，编译期 breaking 全部按原因修复，`cargo check --workspace --all-targets` 与 `cargo clippy --workspace --all-targets` 均通过。
2. **唯一的机械 breaking 是 `open_window` 异步化**（`App::open_window` 返回 `Task<Result<WindowHandle>>`）。实测受影响点 **13 个文件**，不是升级前预估的 32 处；`open_dialog` 返回 `DialogId`、`open_alert_dialog` 改签名在本项目**零报错**（调用处忽略返回值即可编译）。
3. **补丁面从 27 个文件缩到 23 个**（22 修改 + 1 新增 `table/hit.rs`）：5 个文件被确认是上游等价能力或合并事故残留，已删除或还原。详见 §4。
4. **带来的是一个真正的高亮内核**（`highlighter/highlighter.rs` +953/−186），`SyntaxHighlighter` 的 9 个公开方法 0.12↔0.13 逐一对应、零 breaking —— 我们自建的 `ts_highlight.rs` 不用改签名就能吃上。
5. **不建议本次连带做的**：gutter 书签列改接 `LineDecorationProvider`、SQL 切 `tree-sitter-sql` 下线自研词法器。这两项是"能力未释放"的重构，混进升级会让失败无法归因。已在 §8 列独立排期。

## 2. 版本与依赖事实（实测）

| 包 | 升级前 | 升级后 | 说明 |
| --- | --- | --- | --- |
| `gpui-kit` | 0.12.0 | 0.13.0 | `Cargo.toml:190`，features 不变 |
| `gpui-base` / `gpui-component` | 0.12.0 | 0.13.0 | `vendor/` 覆盖 + `[patch.crates-io]` 不变 |
| `gpui-component-macros` / `gpui-kit-assets` | 0.12.0 | 0.13.0 | 随 kit 传递 |
| `gpui-fast` 全家 | 0.1.20 | 0.1.22 | 新增 `gpui-fast-d3d11 0.1.22` |
| `gpui-pre` 全家 | 0.3.15 | 0.3.16 | 新增 `gpui-pre-d3d11 0.3.16`；移除 `gpui-pre-collections` / `gpui-pre-ztracing` / `gpui-pre-ztracing-macro` |
| `taffy` | 0.15.0 | 0.16.1 | 布局内核 |
| `tree-sitter` | 0.26.13 | 0.27.2 | 仅 `tree-sitter` feature 之下 |
| `jiff` 系列 | 无 | 0.2.46 | 新增（`jiff-core` / `jiff-static` / `jiff-tzdb` / `jiff-tzdb-platform`） |

`Cargo.lock` 变更：**175 insertions / 118 deletions**（291 行受影响）。`[[package]]` 记录 **1202 → 1206（+4）**：新增 `gpui-fast-d3d11`、`gpui-pre-d3d11` 与 `jiff` 系列 5 个包（`jiff` / `jiff-core` / `jiff-static` / `jiff-tzdb` / `jiff-tzdb-platform`），移除 `gpui-pre-collections` / `gpui-pre-ztracing` / `gpui-pre-ztracing-macro` 3 个包。

注意：本轮**只**执行 `cargo update -p gpui-kit --precise 0.13.0`。全量 `cargo update` 已实测会额外引入 `windows-sys 0.101.0`、`aws-lc-rs 1.19.0`/`aws-lc-sys`/`cmake`、`extism-convert-macros 1.42.0`（247 行变更），属另一件事，不做。

## 3. vendor 替换与三方合并

### 3.1 替换口径

1. 先把 27 个补丁文件备份到 `.rds/tmp/vold/<pkg>/<rel>`（`total_saved=27`，无缺失）；`vendor/gpui-component/src/table/hit.rs` 另备份为 `.rds/tmp/hit.rs.bak`。
2. 清空 `vendor/gpui-base`、`vendor/gpui-component`，从 registry 的 `gpui-base-0.13.0` / `gpui-component-0.13.0` 全量复制，排除 4 个元文件（`.cargo-ok`、`.cargo_vcs_info.json`、`Cargo.lock`、`Cargo.toml.orig`）。
3. 恢复 `table/hit.rs`（我们新增的私有模块）。

### 3.2 三方合并

对 27 个文件逐个执行：

```
git merge-file -p --diff3 <ours=vold 备份> <base=0.12.0 官方> <theirs=0.13.0 官方>
```

输入先做 CRLF → LF 归一化，结果写回 `vendor/`（脚本 `.rds/tmp/merge3.py`）。结果 **27 文件 / 4 文件 8 处冲突**，其余 23 个零冲突。

### 3.3 8 处冲突的逐一决策

| 文件 | 处数 | 决策 | 依据 |
| --- | --- | --- | --- |
| `gpui-base/src/input/base/element.rs` | 1 | import 取并集 | ours 的 `MouseButton`/`MouseDownEvent`/`TransformationMatrix` + theirs 新增 `StrikethroughStyle` |
| `gpui-component/src/dock/tab_panel.rs` | 2 | ① import 删 `PanelStyle`、保留 ours 其余符号；② `menu` 取并集 | `PanelStyle` 已被我们 placement 级 `group.chrome() == GroupChrome::Auto` 取代，符号零引用；`PopupMenuItem` 0.13 仍存在（`menu/popup_menu.rs:40`） |
| `gpui-component/src/sidebar/menu.rs` | 4 | 全部取 theirs，再删残留 | 0.13 给 `SidebarMenuItem` 加了 `id: Option<ElementId>` + `pub fn id()`（`menu.rs:283/330`），测试 `SidebarMenuItem::new("Inbox, renamed").id("inbox")` 验证"改名保持展开态"——我们的 `key` 补丁被上游以等价（且区分 `usize`/`&str`）方式吸收 |
| `gpui-component/src/table/state.rs` | 1 | import 取并集 | ours 的 `EntityId`/`Modifiers` + theirs 的 `KeyDownEvent` |

### 3.4 合并后的编译期修正（非冲突，但必须改）

- `setting/settings.rs`：合并后 `warning: unused variable: selected_index` —— 我们的补丁用 `let selected_index = state.read(cx).selected_index;` 遮蔽了入参。0.13 的 `render_sidebar(&self, state, selected_index: SelectIndex, filter, _, cx)` 传的就是最新值，删除遮蔽行。
- `sidebar/menu.rs`：取 theirs 后残留 `pub fn key`（341-348）与 `fn element_id`（431-439）两段，已删。

## 4. 可删补丁的最终处置（27 → 23）

| 文件 | 升级前补丁 | 处置 | 结果 |
| --- | --- | --- | --- |
| `gpui-base/src/lib.rs` | +1 行（`A11yDisabledExt` 相关注释） | **删除**：0.12 起上游已正式导出 | 与官方一致 |
| `gpui-component/src/menu/menu_item.rs` | +19 行（`separator: bool` + render 早返回 + `.into_any_element()`） | **整文件还原官方版**：`MenuItemElement::presentational()`（`menu_item.rs:74-79`）与 `.a11y_disabled(self.disabled)`（`:189`）0.13 已有，上游 `popup_menu.rs:1405` 已对 `Separator` 调 `.presentational()`；`separator` 字段全树零外部调用点，是死补丁 | 与官方一致 |
| `gpui-component/src/input/input.rs` | +1/−1 | **还原缩进**（合并事故残留） | 与官方一致 |
| `gpui-component/src/menu/popup_menu.rs` | +1/−1 | **还原缩进** | 与官方一致 |
| `gpui-component/src/sidebar/menu.rs` | `key` + `element_id` | **删除**（上游 `id()` 吸收） | 与官方一致 |
| `gpui-component/src/setting/settings.rs` | 组名搜索（保留）+ 2 处缩进丢失 | **保留功能、修缩进** | 仍有功能补丁 |

`menu_item.rs` 的还原带来一处**行为变化**：分隔线从"我们自绘 2px div"回到上游 `.presentational()` 路径，高度/间距由上游 `.h_auto().p_0()` 控制。目视时需确认分隔线视觉未变（P6）。

### 4.1 最终补丁面（实测，与官方 0.13.0 逐文件 diff）

`gpui-base` 8 文件：

| 文件 | +/− |
| --- | --- |
| `src/dock/dock_area.rs` | +31/−7 |
| `src/dock/mod.rs` | +1/−1（导出 `GroupChrome`） |
| `src/dock/tab_group.rs` | +59/−1 |
| `src/input/base/element.rs` | +522/−12 |
| `src/input/base/state.rs` | +421/−8 |
| `src/input/editor/display_map/display_map.rs` | +18/−6 |
| `src/input/editor/highlighting.rs` | +10/−0 |
| `src/tabs.rs` | +86/−5 |

`gpui-component` 14 修改 + 1 新增：

| 文件 | +/− |
| --- | --- |
| `src/dock/mod.rs` | +26/−0 |
| `src/dock/panel.rs` | +64/−0 |
| `src/dock/tab_panel.rs` | +233/−36 |
| `src/input/mod.rs` | +3/−0 |
| `src/input/syntax_context.rs` | +41/−1 |
| `src/notification.rs` | +12/−1 |
| `src/setting/page.rs` | +18/−0 |
| `src/setting/settings.rs` | +12/−0 |
| `src/tab/tab.rs` | +74/−12 |
| `src/tab/tab_bar.rs` | +20/−1 |
| `src/table/hit.rs` | 新增（仅 vendor） |
| `src/table/mod.rs` | +2/−0 |
| `src/table/state.rs` | +235/−3 |
| `src/theme/schema.rs` | +10/−0 |
| `src/theme/theme_color.rs` | +14/−0 |

净行差与升级前清点的原始补丁一致（`element.rs` 522−12=510、`state.rs` 421−8=413、`tabs.rs` 86−5=81、`dock_area.rs` 31−7=24、`tab_group.rs` 59−1=58、`tab.rs` 74−12=62、`table/state.rs` 235−3=232），说明补丁完整落位、未丢块。

## 5. 编译期 breaking 与项目侧改造

### 5.1 唯一的机械 breaking：`open_window` 异步化

0.13 起 `App::open_window` / `AsyncApp::open_window` 返回 `Task<Result<WindowHandle<V>>>`（`gpui-fast-0.1.22/src/app.rs:1775`、`app/async_context.rs:199`），且**没有公开的同步开窗 API**：`open_window_sync` 是 `pub(crate)`（`app.rs:1793`），`add_window` 只在 test context。`Task` 也没有 `expect`/`is_err`/`now_or_never`（`gpui-fast-scheduler-0.1.22/src/executor.rs:575-631`）。

因此原写法 `.expect("...")`、`let _ = cx.open_window(...)`、`if task.is_err()` 全部失效。三种落地方案：

```rust
// A. 不持句柄（examples、explain/translate 之外的辅窗）
let opened = cx.open_window(options, move |window, cx| { ... });
cx.spawn(async move |_cx| {
    if let Err(err) = opened.await {
        eprintln!("[preview] 预览窗口创建失败: {err}");
    }
})
.detach();

// B. 失败要给用户可见提示（explain / translate）
let owner = window.window_handle();               // AnyWindowHandle, window.rs:2997
cx.spawn(async move |_cx| {
    if let Err(err) = opened.await {
        let _ = owner.update(cx, |_, window, cx| {
            window.push_notification(Notification::error("..."), cx);
        });
    }
})
.detach();

// C. 需要窗口句柄（workbench 设置窗）
cx.spawn(async move |this, cx| match open.await {
    Ok(handle) => this.update(cx, |this, cx| {
        this.settings_window = Some((handle.into(), page.downgrade()));
        cx.notify();
    }),
    Err(_) => {}
})
.detach();
```

`Context::spawn` 的闭包签名是 `AsyncFnOnce(WeakEntity<T>, &mut AsyncApp)`（`context.rs:226-233`），所以 `async move |_cx|` 只有在你不需要 `this` 时才省略第一个参数。

### 5.2 改动清单（13 个文件）

| 文件 | 形态 |
| --- | --- |
| `crates/workbench/src/unlock.rs` | A |
| `crates/workbench/src/view/actions.rs` | C |
| `crates/app/src/main.rs` | A（闭包加 `move`，失败 `eprintln!` + `exit(1)` 保留原 `expect` 语义） |
| `crates/app/src/sql_explain_window.rs` | B |
| `crates/app/src/sql_lineage_window.rs` | A |
| `crates/app/src/sql_translate.rs` | B |
| `crates/result_panel/examples/preview.rs` | A |
| `crates/editor/ui/examples/lineage-preview.rs` | A |
| `crates/connection_dialog/examples/preview.rs` | A |
| `crates/connection_dialog/examples/net_nodes_preview.rs` | A |
| `crates/settings/examples/preview.rs` | A（闭包加 `move`，`section` 被捕获） |
| `crates/mock/examples/mock_preview.rs` | A（闭包加 `move`，`Rc<PreviewHost>` 被捕获） |
| `crates/insight/examples/insight_preview/main.rs` | A |

两处原本是 `let _ = cx.open_window(...)`（`mock_preview.rs`、`insight_preview/main.rs`）。**丢弃 `Task` 在 0.13 等于取消开窗**，必须改成 `detach`，否则预览窗根本不出现。

### 5.3 未报错的 breaking（记录在案）

- `open_dialog` 返回 `DialogId`：项目侧调用处不接收返回值，零报错。
- `open_alert_dialog` 签名变化：零报错。
- `TextMark.script`、`BlockNode::Root.align/indent` 新增字段：项目侧直接引用数 0，靠 `TextView::markdown`（editor hover）与 `ObjectOverview.note` 间接依赖，编译通过。

## 6. 验证记录

| 阶段 | 命令 | 结果 |
| --- | --- | --- |
| 编译（组件） | `cargo check -p gpui-component` | 通过，1m03s，0 warning / 0 error |
| 编译（工作区） | `cargo check --workspace` | 通过，15.43s，0 warning / 0 error |
| 编译（全 target） | `cargo check --workspace --all-targets -j 2` | 通过，0 warning / 0 error（6 轮收敛） |
| clippy | `cargo clippy --workspace --all-targets -j 2` | 通过，3m58s，exit 0；**7 处存量 warning**（见 §6.1） |
| 测试 | `cargo test --workspace -j 1` | 见 §6.2 |

### 6.1 clippy 存量 warning（非本次引入）

3 个文件、4 个位置，均不在本次改动清单内（`git status` 可证），与 gpui-kit API 无关：

| 位置 | lint |
| --- | --- |
| `crates/toolbar-layout/src/lib.rs:254` | `deref which would be done by auto-deref` |
| `crates/connection_dialog/src/services/connection_service/runtime.rs:90` | `empty line after doc comment` |
| `crates/engine/src/duckdb/extensions/connection.rs:425/426/582/583` | `field assignment outside of initializer` |

按"不扩大到无关文件"的原则本轮不修，单独一批处理。

### 6.2 测试结果（实测）

`cargo test --workspace -j 1` → **324 块 / 6528 passed / 0 failed / 44 ignored**（exit 0）。

对照基线（0.2.18 时的 312 块 / 6268 passed / 0 failed / 42 ignored）：多出 12 块 / 260 个用例 / 2 个 ignored，来自 main 上 0.2.19 之后新增的测试，不是本次升级引入。

第一次全量跑出 **5 个失败**，全部定位并处理（其中 4 个是升级引起、1 个是存量缺陷）：

| 失败 | 位置 | 性质 | 处置 |
| --- | --- | --- | --- |
| `static_analysis_commands_open_a_dialog_and_never_reach_the_exec_channel` | `crates/app/tests/editor_gateway.rs:2637` | 升级引起：`open_window_count(cx)` 断言窗口立即可见，0.13 是异步开窗 | `press(...)` 后加 `cx.run_until_parked()` |
| `static_analysis_commands_need_no_connection` | 同上 `:2679`、`:2687` | 同上（两处断言） | 同上 |
| `translate_opens_a_preview_and_never_reaches_the_exec_channel` | 同上 `:2714` | 同上 | 同上 |
| `picking_a_dialect_in_the_status_bar_opens_the_translate_preview` | 同上 `:2752` | 同上（走 `request_dialect` 而非 `press`） | 同上 |
| `toolbar::tests::default_layout_round_trips_through_its_code` | `crates/editor/model/src/toolbar.rs:313` | **存量缺陷**：`rds-toolbar-layout::encode()` 已升 `v3:`（`lib.rs:684/686`），这个镜像断言仍钉 `v2:`；main 上同样红 | 断言改 `v3:` |
| `no_new_hardcoded_color_or_pixel` | `crates/ui_guard/tests/workspace_ui_contract.rs:368` | **存量缺陷 + 守卫假阳性**：`ui.rs` 的文档注释里写了 `` `px(300.)` ``，被当成代码计入；基线 7 与真实 8 个几何常量也不符；main 上同样红 | 扫描器跳过 `//` 注释行；基线校正为 8 并逐项注明

### 6.3 环境注意（本轮踩到）

- 本机 cargo 1.100.0 为 per-unit out-dir，全量测试链接极慢；16 GB 内存下测试必须 `-j 1`，clippy 固定 `-j 2`（并发高会 `0xc0000409`）。
- `cargo ... *> file` + 另写 rc 文件是稳定写法；`Start-Process -RedirectStandardOutput` 亦可。
- `Set-Content`/`Out-File -Encoding utf8` 在 pwsh 7 写入无 BOM，但 commit message 若带 BOM 会污染 subject → 统一用 `[IO.File]::WriteAllText` + `UTF8Encoding($false)`。
- 后台任务 `TaskOutput` 偶发 `tool call timeout`，以落盘文件为准。

## 7. 0.13.0 带来的实际收益

按确定性排序（全文依据见 verification §6）：

1. **高亮内核重写**（`highlighter/highlighter.rs` +953/−186）：预 intern capture 名（`CompiledHighlightQuery`）、`MAX_SCRATCH_CAPTURES` 预算、去掉多处 `Arc<Query>`/`TextProvider`/`ByteChunks` 中转、引入 `SmallVec`/`AtomicU64`。`SyntaxHighlighter` 9 个 `pub fn` 0.12↔0.13 逐一对应 → 我们自建的 `ts_highlight.rs` **不改签名**即继承全部性能改进。
2. **菜单 / tooltip 越界**（新增 `beyond_window.rs`，base 与 component 各一份）：本项目大量使用右键菜单与 hover tooltip，贴边弹出被裁切的问题自动消失。
3. **TextView 命中测试**（新增 `text/hit_test.rs`）：`TextViewState::hit_testable(true)` + `source_offset_for_point(point)`，给行内跳转/定位提供官方路径。
4. **`DisplayMap::offset_to_display_row` / `display_row_column_to_offset` 由 `pub(crate)` 变 `pub`**：结果集与编辑器的行列换算可以不再自己算。
5. **`InputBaseState::selections()` / `set_selections()`** 公开：可能替代 `collapse_cursors` 补丁（待评估，本次未动）。
6. **`SidebarMenuItem::id()`**：吸收我们的 `key` 补丁，且支持"改名保持展开态"。
7. **inlay hints**（新增 `input/editor/lsp/inlay_hints.rs`，`pub trait InlayHintProvider` 挂在 `Lsp` 的公开字段 `pub inlay_hint_provider`）：**链路已在核心里，不是只有 trait**。`Lsp::update`（`lsp/mod.rs:133`）每次文本变更依次调 `update_document_colors` / `update_semantic_tokens` / `update_inlay_hints`（`:141`），后者带 100ms debounce 拉取、转内部 `Inlay`，由 `input/base/element.rs:3439` 绘制并参与软换行（`sync_inlay_hint_widths`）、编辑时 `adjust` 跟随。缺口只剩 provider 注入：`inlay_hint_provider` 默认 `None`（`lsp/mod.rs:98`）且上游没给公开 setter（字段本身 `pub`）。逐条证据见 `editor-backlog.md` §19.5 表下注。
8. 次级：`line_number_width()` 公开 getter；结果集 `multi_sort`/`perform_multi_sort`/`frozen_rows`/`TableDelegate::th_bg`；`DialogId` + `close_dialog_by_id`。

### 7.1 本轮同步的文档与 skill（防文档债）

按"当前事实"口径逐处核对后改的，历史记录类陈述（"0.7.1 实测""0.9.x 当时"）一律保留：

| 文件 | 改动 |
| --- | --- |
| `.agents/skills/gpui-kit-dev/SKILL.md` | 版本勘误改 0.13.0；新增「开窗（0.13 起异步）」节（三种收尾形态 + `run_until_parked` 测试口径）；新增「0.12.0 → 0.13.0 差异」表（含 vendor 行号）；顶层模块 69 → 71；查 API 首选项与 crates.io 路径改 0.13.0；复核 `badge` 角标实现、`add_fonts` 行号（0.3.16 `text_system.rs:304`）、`Modifiers::secondary()` 仍需 `&App` |
| `AGENTS.md` | 技能条目补三代版本差异报告链（0.8.0 / 0.12.0 / 0.13.0） |
| `README.md` / `README.en.md` | 技术栈表 UI 行 → 0.13.0（`57a40a2c`） |
| `Cargo.toml` | `[patch.crates-io]` 上方注释 0.8.0 → 0.13.0，改指本报告 §4 |
| `docs/architecture/dependencies/dependency-strategy.md` | R4 例外表"当前版本" 0.10.0 → 0.13.0 |
| `docs/architecture/audits/audit-program.md` | 废止"升级 gpui-kit 0.12 不做"；vendor 权威 0.10.0 → 0.13.0；升级可行性条目补推翻注记 |
| `docs/architecture/editor/editor-backlog.md` | inlay 结论更正（0.13 内核已有完整链路，性质从"新功能"变"接线"） |
| `docs/architecture/editor/result-panel.md` | 技术栈行 → 0.13.0，补表格能力放开三项 |
| `docs/architecture/layout/layout-design.md` | 技术栈行 → 0.13.0，补 `PanelStyle → GroupChrome` |
| `docs/architecture/ui/theme-spec.md` | 基线 → 0.13.0；复核 patch 键仍在 `theme/schema.rs:284/635`、资产侧仍 143 键 |
| `docs/architecture/ui/gpui-kit-0.12-component-capability-matrix.md` | 加 0.13.0 版本注记（模块零增删 / 新增可达 API / `PanelStyle` 被取代 / 逐模块判定未重跑） |
| `docs/architecture/ui/stability-and-capability-release-triage.md` | "Cargo.toml 注释过期"一项标为已修 |
| `docs/architecture/README.md` | 登记本报告与 verification 为当前口径，0.10 评估降为历史 |
| `docs/project-progress.md` | 分支表（`verify/gpui-kit-0.7` → `upgrade/gpui-kit-0.13.0`） |

## 8. 遗留与后续（不混入本次升级）

| 项 | 性质 | 建议 |
| --- | --- | --- |
| gutter 书签列改接 `LineDecorationProvider::has_gutter_icons` / `LineDecoration::with_gutter_icon` / `GutterColumn` / `InputHitArea::Gutter` | 能力未释放，重复实现 | 单独排期；上游 0.12 就有全套，书签补丁的"字形 + 常显列 + 列命中"三块可收回。上游确实没有的四块（行级点击、悬停淡出、折叠说明、悬停说明 300ms + 跳转 pin）必须保留 |
| SQL 切 `tree-sitter-sql` | 能力未释放 | `tree-sitter-sql` feature 0.12 就有，项目刻意摘除；自研 `crates/editor/ui/src/body/highlight.rs`（24KB 词法器）存在的原因是上游 `TreeSitterInputHighlighter` / `input_highlighter_factory()` 仍 `pub(crate)`，拿不到"≤256KB 同步 parse + 后台重解析"两级路径与 0.13 新增的 `FIRST_PARSE_TIMEOUT = 16ms` 首帧预算。需先推动上游公开 factory，或接受自研适配器的维护成本 |
| 仍必须保留的补丁（0.13 未提供） | 上游缺口 | `mode.rs` 的 `is_folding`/`is_auto_close`/`is_smart_indent` 只有 crate 级可见性；`update_fold_candidates` 无条件 `set_fold_candidates`（缺空守卫）；`ManagedTooltipExt` 仍 `pub(crate)` 且 `tab/tab.rs` 无 tooltip 字段；`Notification` timeout 仍硬编码 5s；`render_sidebar` 仍是私有 `fn`；`setting/page.rs` 的 `nav_group`、`theme` 的 `border_variant`/`toolbar_background` 均无。（原 `sidebar/menu.rs` 的 `key` 补丁已删——上游 `SidebarMenuItem::id()` 已吸收，见 §4） |
| clippy 存量 warning（§6.1） | 技术债 | 单独一批 |
| `sqlglot-rust 0.11.4 → 0.12.0` | 依赖升级 | 上游已发（仅两条日期修复），待拍板 |
| `gpui-pre` 仍在 lock 中 | 双引擎痕迹 | 项目只启用 `gpui-fast`，`gpui-pre` 是传递依赖，是否收敛另议 |

## 9. 回滚

**已合并到 main（2026-12-13，merge commit `cd6b311d`，推送 `2a85e103..cd6b311d`）之后的回滚**：

```powershell
# 在 main 上撤销整个合并（保留历史，不重写已推送的提交）
git revert -m 1 cd6b311d
```

后续文档/skill 同步与主题口径修正另有四个提交（`04504bbd`、`85952138`、`d18eed7e`、`abf06376`），回滚时按需一并 revert。

**验证分支状态**：`upgrade/gpui-kit-0.13.0` 已于 2026-12-14 合入 main 后**删除**（删前 tip = `04504bbd`）。要重新拉开分支继续改，用 merge commit 的父提交重建：

```powershell
git branch upgrade/gpui-kit-0.13.0 04504bbd
```

`vendor/` 的 27 个原始补丁文件备份在 `.rds/tmp/vold/`（未入库），`table/hit.rs` 备份在 `.rds/tmp/hit.rs.bak`。若只需回退 vendor 而不弃分支：

```powershell
git checkout HEAD -- vendor Cargo.toml Cargo.lock
cargo update -p gpui-kit --precise 0.12.0
```