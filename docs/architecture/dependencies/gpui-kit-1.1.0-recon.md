# gpui-kit 1.1.0 版本事实核查（探查结论，未升级）

> 核查时间：2026-12-21
> 分支：`upgrade/gpui-kit-1.0.0`（结论存档进 main，代码未升级）
> 目的：核实「GitHub 上 gpui-kit 已到 1.1」这一说法，并判断对 RdataStation-v2 的直接可用性。
> 边界：版本存在性可查 GitHub / crates.io 元数据；组件用法仍以本地 `vendor/` 源码与 1.1.0 解包源码为准，不联网查用法。

## 1. 结论

1. **GitHub 确有 `v1.1.0`**：tag `v1.1.0` / commit `69b14e8`，发布于 2026-12-21 03:14 UTC（北京时间 11:14），距核查约 10 小时。
2. **crates.io 发布不完整**：只有组件层发了 1.1.0，`gpui-kit`（伞包）、`gpui-kit-assets`、`gpui-component-macros` 仍停在 1.0.0，而 `gpui-component 1.1.0` 硬依赖后两者 1.1.0 —— **走 registry 版本号 + `[patch.crates-io]` 这条现行接线解析不出来**。
3. **但「以 GitHub 为基线」成立，且已实测通过**（§12）：tag 源码与已发布 crate 逐文件哈希一致（488 个 `.rs` 全同），git 依赖与整仓 path 依赖两条接线均能解析（731/732 包），所以不必等 crates.io 补齐 —— 真正拦住 1.1.0 的不是「拿不到源码」，而是「私有补丁往哪落」。
4. 综合判断：如需提前升 1.1.0，走 §12 的整仓 vendor 路线；如不赶时间，等 registry 三包补齐后按现行 `[patch.crates-io]` 方式升级，改造面最小。

## 2. crates.io 发布矩阵

| 包 | 最新版本 | 1.1.0 是否已发 | 备注 |
| --- | --- | --- | --- |
| `gpui-kit`（伞包） | **1.0.0** | 否 | 20 个版本封顶，`updated_at` 2026-12-14 |
| `gpui-kit-assets` | **1.0.0** | 否 | 19 个版本封顶，`updated_at` 2026-12-14；`default = ["gpui-pre","bundled"]` |
| `gpui-component-macros` | **1.0.0** | 否 | 42 个版本封顶，`updated_at` 2026-12-14 |
| `gpui-component` | **1.1.0** | 是 | 依赖 `gpui-base 1.1.0`、`gpui-kit-assets 1.1.0`、`gpui-component-macros 1.1.0`、`gpui-fast 0.1.24` |
| `gpui-base` | **1.1.0** | 是 | 依赖 `gpui = =0.3.0`、`gpui-fast 0.1.24`、`edition 2024` |
| `gpui-fast` | **0.1.24** | 是（2026-12-21 02:01 UTC） | 特性：`default = ["font-kit","wayland","x11"]`，**仍无** `windows-manifest*` / `screen-capture` |
| `gpui-fast-platform` | **0.1.24** | 是 | 仍有 `windows-manifest-provided-by-host` 特性 |
| `gpui-fast-apple` | **0.1.24** | 是 | 仍要 `cbindgen ^0.29.4` |

判定依据：`crates.io` crate 元数据里的 `max_version` / `newest_version`，以及各版本 `features` / `dependencies` 端点；本地 sparse index 缓存 (`gpui-fast` 已含 0.1.24) 相互印证。

## 3. Release 说明（原文要点）

> GPUI Kit 1.1 adds multiple selection to Table, List and Tree, drag reordering for TabBar, an opt-in bottom dock, and an `accessibility_id` on every labelled component. It also moves to GPUI Fast 0.1.24, adds Korean, and fixes a long list of input, text selection, dialog and right-to-left issues. **There are no breaking changes for 1.0 code.**

对应到本项目的具体条目（括号内为上游 issue 号）：

- 组件能力
  - Table / List / Tree 多选（#4844）
  - TabBar 拖动重排 + `on_reorder`（#4796）
  - 可选底部 dock，跨左右侧栏（#4852）；dock 标签栏可选 tab variant（#4703）；标签溢出时的菜单按钮（#4895）
  - Editor：`EditorState::begin_undo_group` / `end_undo_group`（#4921）；补全项携带附加文本编辑（#4879）；禁用的 code action 跳过并给出原因（#4934）
  - Text：`TextView::on_link_hover`（#4827）、范围高亮可改文字色（#4391）、Label 可选文本（#4374）、`TextViewStyle` strong 色（#4464）
  - Notification `closable`（#4836）；Setting 搜索框清除按钮（#4829）；Calendar/DatePicker `time_zone` 与 `accessibility_label`
- 无障碍与键盘
  - 所有带标签组件暴露 `accessibility_id`（#4937）；Inspector 显示 a11y 详情（#4890）
  - Table 用 Shift+F10 开行菜单（#4917）；Input 在非 macOS 绑定 Ctrl+Insert / Shift+Insert / Shift+Delete（#4889、#4896）
- 平台与工具
  - `hot-reload` 转发到选定引擎（#4887）；prelude derive 宏经 Kit 解析（#4913）；assets 集成测试按 feature 门控（#4886）
  - **highlighter：无 tree-sitter 也能读 `editor.*` 主题键（#4867）**
  - **table：首帧即虚拟化表头列（#4802）**；条纹按 list bounds 绘制（#4918）；单选按 `row_key` 跟随（#4919）
  - Windows 下 driver 走命名管道（#4809）、`driver-in-release`（#4810）
- 修复（与我们有直接关系的）
  - Dialog：Enter 先给焦点控件（#4554）、通知与浮层保持在 Dialog 之上（#4824、#4854、#4864、#4722）
  - Input：失焦时提交 IME 组合（#4823）、宽度变化后先换行（#4920）、缩进/反缩进处理空行与部分缩进（#4903、#4904、#4905）、光标浮层不出窗口（#4875）
  - text selection：双击/三击临近文本时选最近词/行（#4825）

## 4. 1.0.0 → 1.1.0 规模

| crate | 文件数 | 行数 |
| --- | --- | --- |
| `gpui-base` 1.0.0 → 1.1.0 | 227 → **232** | 162,009 → **169,524**（+7,515） |
| `gpui-component` 1.0.0 → 1.1.0 | 255 → **256** | 129,406 → **134,958**（+5,552） |

（统计口径：`src/**/*.rs`，按物理行计数。）

## 5. 上一轮预演的三个阻塞在 1.1.0 的状态

| 阻塞 | 1.0.0 的处置 | 1.1.0 状态 |
| --- | --- | --- |
| `windows-manifest` 特性下移，与 `crates/app/build.rs` 的 manifest 撞车 | 门面（`vendor/gpui-kit`）在 `gpui-fast-platform` 上开 `windows-manifest-provided-by-host` | **未变**：`gpui-fast 0.1.24` 仍无该特性，`gpui-fast-platform 0.1.24` 仍有 `windows-manifest-provided-by-host`。既有门面补丁可原样照搬 |
| `cbindgen` 互斥（extism 钉 `=0.29.3` vs apple 要 `^0.29.4`） | vendor `gpui-fast-apple`，下限放宽成 `0.29` | **未变**：`gpui-fast-apple 0.1.24` 仍要 `^0.29.4`。沿用 vendor 方案，只需把基线版本换成 0.1.24 |
| `gpui-kit-assets` 的 `bundled` 闸门 | 门面 `assets` 特性转发 `gpui-kit-assets?/bundled` | **加重**：assets 1.1.0 尚未发布，1.1.0 的 `bundled` 闸门无法验证 |

新增阻塞：`gpui-component-macros 1.1.0` 未发布（`gpui-component 1.1.0` 硬依赖）。

## 6. 我方补丁点在上游 1.1.0 的现状（源码核实）

| 补丁点 | 1.1.0 现状 | 影响 |
| --- | --- | --- |
| 自建 `tab_bar_variant` 配置 | 上游新增 `DockArea::set_tab_variant(TabVariant, cx)`（`gpui-component/src/dock/mod.rs:296`），`SkinShared::tab_variant` 内部存储 | **可被上游取代**：从 1.1.0 起可直接接原生 API，我们的配置项改为转发即可 |
| `title_suffix` 去重 | 仍在：`dock/tab_panel.rs:51` `TAB_BAR_SUFFIX_SELECTOR`、`:536` 画后缀；`dock/panel.rs:92/161/182` `title_suffix()` | 补丁仍有落点（1.0.0 起它已是正式能力） |
| `draws_tab_strip` / `in_closed_bottom_dock` | 仍在：`tab_panel.rs:273`、`:283` | 但 1.1.0 引入 bottom dock，这块语义变了，**三个未移植的 dock 补丁要重新评估，不能照抄** |
| 自建 `TableEvent::CellClicked` | 1.1.0 无同名事件；有 `row_menu` / `action_show_context_menu`（`table/state.rs:1274`）、`delegate.context_menu` | 补丁仍需保留；但可评估改走原生 `row_menu` 路径 |
| 编辑器逐条行增量 `record_edit_delta` | 上游仍是批处理 `on_text_changed_batch`，另新增 `begin_undo_group`/`end_undo_group`（`input/base/state.rs:1241/1247`） | 增量补丁仍需保留；undo group 可用于合并我们的连续编辑 |
| `GroupChrome` | 1.1.0 全树仍不存在 | 与 1.0.0 一致，placement 级组头形态依旧缺失 |

## 7. 建议（不含执行）

1. **现在不做任何升级动作**，等 `gpui-kit-assets` / `gpui-component-macros` / 伞包 `gpui-kit` 的 1.1.0 发布（1.0.0 是 12-14，1.1.0 是 12-21，补包通常同日或次日）。
2. 发布齐了之后，把预演分支的基线从 1.0.0 换到 1.1.0 重做一次，复用既有产出：
   - 门面补丁：照搬（改版本号到 1.1.0 / 0.1.24）
   - `gpui-fast-apple` vendor：基线换 0.1.24，放宽 `cbindgen` 下限
   - assets：若 1.1.0 已发则无需放宽，验证 `bundled` 闸门即可
   - dock 三处未移植补丁：**必须重新评估**，至少 `tab_bar_variant` 那处可以由 `set_tab_variant` 取代
3. 1.1.0 的收益里，与当前「点击卡顿、能力未释放」直接相关的三项优先验证：Table 多选 + 表头首帧虚拟化、TabBar 拖动重排、bottom dock。

## 8. 补丁重打代价实测（1.1.0）

方法：`git merge-file -p` 三方合并，对方 = 预演分支 `upgrade/gpui-kit-1.0.0` 的 `vendor/`（1.0.0 + 项目私有补丁），基线 = registry `*-1.0.0`，目标 = registry `*-1.1.0`；比较前对三方去空行（噪声来源见 §9），冲突按 `<<<<<<<` 块计数。

结果：23 个文件中 20 个带补丁，**只有 6 处冲突，集中在 4 个文件**。

| 文件 | 我方补丁规模（去空行后） | 冲突 | 冲突性质 |
| --- | --- | --- | --- |
| `gpui-base/src/input/base/element.rs` | +495 / −11 | 1 | 上游新增 `use web_time::Instant;`，紧邻我方改过的导入块 |
| `gpui-component/src/notification.rs` | +11 / −1 | 3 | 我方在同一结构体加 `timeout: Option<Duration>`，上游加 `closable: bool`；两边保留即可 |
| `gpui-component/src/tab/tab.rs` | +72 / −12 | 1 | 上游新增 `caller_corners()` / `inner_corners`（#4924 Tab 半径修复），该段我方无改动，取上游 |
| `gpui-component/src/table/state.rs` | +222 / −3 | 1 | 上游导入行加 `SelectionEvents, SelectionModel, SelectionSource`，与我方导入合并即可 |

其余 16 个带补丁文件 0 冲突。三个 dock 文件（`base/dock/dock_area.rs`、`base/dock/tab_group.rs`、`component/dock/tab_panel.rs`）在预演分支上本就未移植，实测为 `no_patch`，与 §6 判断一致。

`gpui-component/src/table/hit.rs` 是我方新增模块（149 行，公开 `CellHitGeometry` + `cell_at_point`），1.0.0 与 1.1.0 官方都不存在，1.1.0 也没有等价公开 API（无 `hit_test` / `row_at` / `cell_at`）。它属于几何计算而非组件重建，可保留，但要随 1.1.0 的表格命中改动重新验证。

## 9. 预演分支的源码质量缺陷（升级前必须先处理）

`upgrade/gpui-kit-1.0.0` 中被合并管线重写过的文件，存在**每一行后面多一个空行**的膨胀。这是 blob 层面的事实，不是工作区 checkout 造成的：

- 影响 17 个文件，虚增约 26,085 行
- 例：`gpui-base/src/input/base/element.rs` 的 blob 为 510,444 B / 24,346 行，官方 1.0.0 为 446,905 B / 11,663 行；空行率 53% vs 6%
- 主线 `main` 的 vendor（0.13.0）没有该问题（同一文件空行率 7%），说明是该次 1.0.0 预演的写入方式引入的
- Rust 编译器忽略空行，`cargo check` 照常通过，缺陷不会自我暴露；但任何 `diff` / `merge` / patch 统计都会被噪声淹没 —— 本报告 §8 若不做去空行处理，会把 6 处真实冲突误报成 66 处

处置建议：合并或再次升级之前，对这 17 个文件做一次「去空行后原样落盘」的清洗，或直接在新基线上重做补丁移植，不要在这份 vendor 上继续叠加。

## 10. 1.1.0 关键 API 明细（本地源码核实）

- 表格多选：`TableState::multiple(bool)`（`gpui-component/src/table/state.rs:684`）、`selected_rows(&App) -> Vec<usize>`、`selected_row_count`、`selection() -> TableSelection`、`selection_events() -> &Entity<SelectionEvents>`；底层新增 `gpui_base::selection`（1,785 行），公开 `SelectionModel::new().multiple(bool).keyed(bool)`、`selected_count`、`contains`、`anchor` / `lead`
- 列表 / 树：`List::multiple(bool)`（`list/list.rs:286`）；Tree 同族 `selected_rows`
- 标签样式：`pub enum TabVariant { Tab(默认), Outline, Pill, Segmented, Underline, Folder }`（`tab/tab.rs:56`）；`DockArea::set_tab_variant(TabVariant, cx)`（`dock/mod.rs:296`）
- 底部 dock：`DockArea::set_bottom_dock_spans_sides(bool)`（`gpui-base/src/dock/dock_area.rs:205`），默认 `false`
- 无障碍：`accessibility_id(impl Into<SharedString>)`，各带标签组件同名 builder
- 编辑器：`EditorState::begin_undo_group` / `end_undo_group`（`gpui-base/src/input/base/state.rs:1241` / `1247`）
- 拖拽重排：`TabBar::on_reorder(Fn(usize, usize, &mut Window, &mut App))`（`tab/tab_bar.rs:237`），配 `reorder_to(from, ix, after)`（`:249`）

## 11. 1.0.0 → 1.1.0 变更热点（供预判风险面）

| 文件 | 增删行 |
| --- | --- |
| `gpui-component/src/table/state.rs` | +1,363 / −218 |
| `gpui-component/src/list/list.rs` | +934 / −18 |
| `gpui-component/src/dock/tab_panel.rs` | +447 / −31 |
| `gpui-component/src/tab/tab_bar.rs` | +426 / −17 |
| `gpui-component/src/dialog/dialog.rs` | +371 / −5 |
| `gpui-base/src/text/text_view.rs` | +777 / −11 |
| `gpui-base/src/input/base/state.rs` | +668 / −10 |
| `gpui-base/src/tree.rs` | +637 / −22 |
| `gpui-base/src/dock/dock_area.rs` | +266 / −5 |
| 新增 `gpui-base/src/selection/mod.rs` | +1,785 |
| 新增 `gpui-component/src/table/stripe_fill.rs` | +149 |

合计：`gpui-base` 76 个文件 +9,002 / −939；`gpui-component` 82 个文件 +6,618 / −629。

## 12. 「以 GitHub 为准」的可行性实测

前提澄清：`crates.io` 未发齐只堵住「按版本号从 registry 解析」这一条路。GitHub tag 本身就是可用的基线来源，本轮做了三项实测。

### 12.1 tag 源码 == 已发布 crate

取 `https://codeload.github.com/longbridge/gpui-kit/tar.gz/refs/tags/v1.1.0`（9,661,177 B）解包，与 registry 解包的 `gpui-base-1.1.0` / `gpui-component-1.1.0` 做全量 `.rs` 哈希比对：

| crate | `.rs` 文件数 | 内容不同 | registry 缺失 |
| --- | --- | --- | --- |
| `gpui-base` | 232 | 0 | 0 |
| `gpui-component` | 256 | 0 | 0 |

即 tag 与发布包是同一份源码，以 GitHub 为准不存在「与发布版不一致」的风险。

### 12.2 路线 A：git 依赖（探针 `.rds/tmp/probe_git110`）

```toml
gpui-kit = { git = "https://github.com/longbridge/gpui-kit", tag = "v1.1.0", default-features = false, features = ["gpui-fast", "component", "assets"] }
```

`cargo generate-lockfile` 结果：锁 731 个包，exit 0。其中 5 个来自 git（`gpui-kit` / `gpui-base` / `gpui-component` / `gpui-kit-assets` / `gpui-component-macros`，rev `69b14e8f`），`gpui-fast` 与 `gpui-fast-platform` 走 registry `0.1.24`，`ropey 2.0.0-beta.1`。

原因：仓库 `[workspace.dependencies]` 里 `gpui-base` / `gpui-component` / `gpui-kit-assets` / `gpui-component-macros` 都写成 `{ path = "crates/...", version = "1.1.0" }`，`crates/kit` 再 `xxx.workspace = true` 引用 —— git 模式下这五个包在仓库内部用 path 互相解析，**不存在缺包**。

**局限**：cargo 的 git 依赖会被检出到 `~/.cargo/git/checkouts/`，该目录不受本项目版本控制，改动既不可复现，也会在 rev 或缓存变化时被重新检出覆盖。项目 23 个文件里 20 个带私有补丁，这条路等价于「放弃全部私有补丁」，除非上游吸收。

### 12.3 路线 B：整仓 path vendor（探针 `.rds/tmp/probe_path110`）

```toml
gpui-kit = { path = "../gh110/gpui-kit-1.1.0/crates/kit", default-features = false, features = ["gpui-fast", "component", "assets"] }
```

`cargo generate-lockfile` 结果：锁 731 个包（lock 内 732 条 package 记录），exit 0；五个 crate 全部 `源 = path`。说明**可以直接把 GitHub tag 的整仓 vendor 进项目，用 path 依赖接入，补丁就地打在 vendor 源码上**，接线形态与现在的 `vendor/` 一致，只是来源从「registry 解包」换成「GitHub tag 整仓」。

**代价（清单层面）**：GitHub 源码是 workspace 成员形态，清单大量使用继承 —— `crates/base` 22 处、`component` 33 处、`kit` 20 处、`assets` 9 处、`component-macros` 3 处 `workspace = true`。两种处理：

1. 整仓保留（推荐）：把仓库根 `Cargo.toml` 一起 vendor，我们的 workspace 用 `exclude` 排除该目录，再 path 依赖 `crates/kit` —— 继承由它自己的 workspace 根展开，`cargo` 实测接受这种嵌套（12.3 已验证）。
2. 拆成独立 vendor 包：需要把 87 处 `workspace = true` 展平成具体版本（registry 发布包就是这么做的）—— 机械工作，但每升一次都要重做。

### 12.4 结论

| 路线 | 今天可用 | 私有补丁 | 改造面 |
| --- | --- | --- | --- |
| registry 版本号 + `[patch.crates-io]`（现行） | 否（缺 3 包） | 保留 | 极小，等发布 |
| git 依赖 | 是 | **无法保留** | 中，且失去补丁 |
| 整仓 path vendor（GitHub tag） | 是 | 保留 | 中：vendor 形态 + `exclude` + 根清单接线 |

所以「以 GitHub 为准直接看/直接用」不是问题，问题只剩选哪条接线，以及 §9 那份脏 vendor 必须先处理。
