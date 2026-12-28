# gpui-kit 1.1.0 升级报告（整仓 path vendor）

- 日期：2026-12-26
- 分支：`upgrade/gpui-kit-1.1.0`（起点 `main @ 6b7d6d32`）
- 路线：**方案② 整仓 path vendor**（`vendor/gpui-kit-1.1.0/`），不用 crates.io 依赖
- 结论：`cargo check --workspace` **通过（exit 0、0 warning）**；编译期 breaking 只有 1 处 API 改名（见 §6）。
  运行时（真机 UI）与 `cargo test` 尚未跑，见 §9。

## 1. 版本事实（vendor 根 manifest 实测）

| 组件 | 版本 |
| --- | --- |
| `gpui-kit` / `gpui-base` / `gpui-component`（含 macros / assets / fps / webview） | `1.1.0`（path，`version = "1.1.0"`） |
| `gpui` / `gpui_platform` | `=0.3.0` |
| `gpui-fast*`（platform / ios / apple / web …） | `0.1.24` |
| `gpui_macros` / `gpui-pre-macros` | `=0.3.16` |
| resolver | `2` |

上游 1.1.0 包内目录名是 `crates/base`、`crates/component`（包名才带 `gpui-` 前缀），
因此接线路径是 `vendor/gpui-kit-1.1.0/crates/kit`，补丁落在 `crates/base` / `crates/component`。

## 2. vendor 形态

- 只带 `crates/`（11 个 crate）+ 根 `Cargo.toml` + LICENSE / README / rustfmt.toml：
  `examples/`、`website/`、`docs/`、CI 配置均未入库。
- 根 `Cargo.toml` 的 `members` 收窄为 11 个 `crates/*`，`default-members = ["crates/component"]`，
  避免 cargo 把 `examples/` 里那堆独立 crate 当成员解析。
- 规模：**2957 文件 / 22.6 MiB**（旧 `vendor/gpui-base` + `vendor/gpui-component` 全量删除）。
- 根 manifest：`[workspace] exclude` 增加 `"vendor/gpui-kit-1.1.0"`——不加会让 cargo 把内层
  workspace 当自己的成员、并从本清单继承 `workspace.dependencies`，报
  `dependency.gpui was not found in workspace.dependencies`。
- `[patch.crates-io]` 里给 gpui-base / gpui-component 的两条 path 覆盖**已删除**（现在整个 kit 就是 path 依赖）。

## 3. 私有 patch 台账（1.1.0 版）

上游 1.1.0 的 `crates/` 是 pristine 源；我们仍带 **23 个文件**的补丁（22 处修改 + 1 个新增），
与 0.13.0 报告 §4.1 的文件集一致，内容按三方合并重解：

- `crates/base`：8 个文件（`dock_area.rs`、`tab_group.rs`、`input/base/element.rs`、
  `input/base/state.rs`、`dock/tab_panel.rs`、`notification.rs`、`tab/tab.rs`、`table/state.rs`
  的同名模块镜像）
- `crates/component`：14 个文件修改 + **新增 `src/table/hit.rs`**（149 行 `CellHitGeometry` +
  `cell_at_point`，上游 1.1.0 仍无等价公开 API）

三方合并（ours=1.1.0 官方、base=0.13.0 官方、theirs=我们 0.13.0+补丁）命中 **8 个文件 / 27 处冲突**：

| 文件 | 冲突数 | 定稿口径 |
| --- | --- | --- |
| `dock_area.rs` | 4 | 上游新增 `emptiable` / `visible` 闭包 + 我们的 `placement: DockPlacement` → 合成一个签名 `plan_tree(tree, placement, collapsed, locked, emptiable, visible, out)` |
| `tab_group.rs` | 4 | 全「两者并存」：`emptiable` + `placement` + `chrome`；两个构造器各补 `emptiable: false`；getter 同时留 `is_emptiable()` / `placement()` / `chrome()` |
| `dock/tab_panel.rs` | 11 | 标题行保留上游 `collapsed`/`drag`/`opens_dock` 再接我们的 hide-dock ✕；`.children(toolbar).children(right_button).children(hide_button)`；`tab_bar_variant` 改用上游 `self.shared.tab_variant()`；标签条形态**不渲染** `title_suffix` |
| `notification.rs` | 3 | 上游新增 `closable: bool` + `closable()`，我们的 `timeout: Option<Duration>` + `timeout()` → **两者并存** |
| `table/state.rs` | 2 | imports 合并；`CellClicked` emit 放进上游新加的「列可选择性 guard」**之前**（保持 0.13.0 既有行为） |
| `input/base/state.rs` | 1 | 上游改成批量 `adjust_folds_for_edits` / `on_text_changed_batch`，我们只保留循环内那行 `record_edit_delta` |
| `input/base/element.rs` | 1 | imports 合并（我们的 `time::Duration` + 上游 `web_time::Instant`） |
| `tab/tab.rs` | 1 | 直接取上游（上游已含 `mut self` + `caller_corners()` / `inner_corners`） |

### 3.1 gutter / 书签两态（2026-12-27 追加）

上表按「三方合并的冲突点」记，不等于私有 patch 的全集——gutter 这一族是**新增代码**而不是冲突，
所以没出现在表里。2026-12-27 追加的改动登记如下（都在 `input/base/` 两个文件内，§3 的
23 文件集不变）：

| 位置 | 改动 | 为什么 |
| --- | --- | --- |
| `state.rs::shows_gutter_column` | 代码编辑器**只认** `gutter_marker_column`，不看 `gutter_markers` 是否为空；非代码编辑器保持上游「有标记才出列」 | 上游原式 `if !gutter_markers.is_empty() { return true }` 让列宽随内容变：加第一个书签时文本区右移 `GUTTER_MARKER_HITBOX_WIDTH`(18px)，删到零又跳回。VS Code 的 glyph margin 只有两态 |
| `state.rs::set_gutter_marker_column` | doc 重写：默认**关**（对齐 `editor.glyphMargin`）、两态语义、非代码编辑器不受此开关影响 | 原 doc 还写「默认开」，与设置项默认值脱节 |
| `state.rs` 初始化（2026-12-27 改） | `gutter_marker_column` 初值 `true` → `false`；字段 doc / `set_gutter_marker_column` / `set_gutter_markers` 三处注释同步为「默认不留、由应用按设置显式开启」 | 上游 `input::element::tests` 的 4 条 gutter 几何用例按「行号 + 折叠列」算 `text_origin`，初值 `true` 让零标记时凭空多算 `GUTTER_MARKER_HITBOX_WIDTH`(18px)：实测 `left: 48px` vs `right: 30px`、`left: 24px` vs `right: 6px`，四条全红（`text_origin_offset_tracks_rendered_gutter_and_scrolling` / `gutter_typography_updates_wrapping_scrollbars_and_pointer_coordinates` / `a_click_lands_on_the_fold_icon_or_the_line_number_in_every_gutter` / `the_text_keeps_clear_of_the_whole_track_of_a_scrollbar_on_the_left`）。改初值**不改产品行为**：产品侧本就由设置 `editor.bookmark_column`（默认 `false`，对齐 `editor.glyphMargin`）驱动、建面板时显式推 `set_gutter_marker_column` |
| `element.rs::layout_gutter_markers` | 早退判据 `markers.is_empty() && column_width == 0` → `column_width == 0` | 列宽 0 时即使有标记也不画（书签走应用下发的行级装饰条带），免得字形挤到行号上 |
| `element.rs::layout_gutter_markers` | 折叠说明下划线（`layout.fold_notes`）的收集提到早退**之前**，早退只跳过行映射与字形 | 下划线画在折叠列、不占书签列宽度。早退放前面会把「带说明的折叠行」的下划线一起砍掉——箭头常显还在（`fold_note_rows` 由 `layout_fold_icons` 独立收集），横线没了，能力就残缺一半 |
| `state.rs::FoldControls` + `set_fold_controls` / `fold_controls`（2026-12-27 增） | 新增公开枚举与读写口（`Always` / `MouseOver` / `Never`），落 `fold_controls` 字段 | 对齐 VS Code `editor.showFoldingControls` 三档；上游只有「悬停或当前行」一档，没有对外开关 |
| `element.rs::paint_fold_icons`（2026-12-27 改） | 绘制判据接 `FoldControls`：`Always` 恒显、`MouseOver` 保持原条件、`Never` 直接早退（连 hover 重绘都不登记） | 只改绘制，不动列宽与折叠能力；`Never` 时省掉无意义的 mouse-move 订阅 |
| `element.rs:4259` 折叠说明气泡（2026-12-27 修） | `window.text_style().clone()` → 直接借 `&TextStyle` | vendor 的 `[workspace.lints.clippy]` 是 `redundant_clone = "deny"`，这行是我们的 gutter-note 补丁引入的多余 clone，`cargo clippy -p gpui-base` 直接报 error |
| `dock/dock_area.rs::plan_node`（2026-12-27 修） | 补 `#[allow(clippy::too_many_arguments)]` + doc 说明 8 参来源 | 8 参是三方合并定局（上游 `emptiable`/`visible` + 我们的 `placement` + `collapsed`/`locked`/`out`），商品侧 workspace 早已 allow 这条 lint，vendor 侧没 allow 所以报 8/7 |

### 3.2 dock 中央组约束刷新路径（2026-12-28 追加，`f1025a8c`）

§3 表格记录的是三方合并冲突点；真机验收又在 `dock_area.rs` 补了一处**合并表之外**的私有 patch（文件仍在 23 个补丁文件集内，不新增文件）：

| 位置 | 改动 | 为什么 |
| --- | --- | --- |
| `dock_area.rs::for_each_group_constraints` 与 `each_group_constraints` | 把 `DockPlacement` 透传进递归约束生成（中央组传 `Center`，各 dock 传自身 placement）；`PaneRef::Tabs` 分支与 `plan_node` 同口径补 `.at(placement).with_chrome(...)`：`Center` → `GroupChrome::Tabs`，其余 → `Auto`，并加简体中文注释要求两条路径一致 | 渲染前 `refresh_stale_constraints` 用 `for_each_group_constraints` 生成约束与现行约束做相等比较；该路径此前漏掉 `reconcile -> plan_tree` 已有的中央 `Tabs` chrome patch，每帧判定 stale 并用默认 `Auto` 覆盖中央组，导致单页签退化为无 ✕ 的纯标题行、标题回退 kit 默认「未命名」；可见面板 ≥2 时又无条件画完整页签条，表现为点开日志后「未命名」变成「结果 1」，像切换了 mock |

> 教训：vendor 私有 patch 若同时存在于「reconcile/plan」与「渲染前刷新/约束比较」两条路径，必须逐路径对齐，否则后者会用默认值静默覆盖前者；后续升级 gpui-kit 时按 `for_each_group_constraints` / `each_group_constraints` / `plan_node` 三个符号一起核对。

同族但本次**未改**的旧 patch（0.9.0 起累积，属新增代码）：`gutter_markers` / `GutterMarker` /
`GutterMarkerKind` / `gutter_marker_column`、`gutter_note_pin` + `set_gutter_note_pin` +
`on_mouse_move` 开头清 pin、`gutter_hover_note_since` + `set_gutter_hover_row`、
`toggle_fold_at_row` / `unfold_row` / `folded_count` / `fold_candidate_count`。
**这张清单是「已知在用的」，不是与 pristine 1.1.0 逐行 diff 得到的全集**——做下次升级时仍需按
0.13.0 报告的 §4.1 文件集重新比对，不要把这节当权威清单。

顺带记两条上游原生、我们**主动不接**的 gutter API（避免下次又当成缺口去手搓）：

- `set_gutter_side(Side)`（`state.rs:16888`）：给双侧 diff 的左栏做镜像，我们现在没有双侧 diff；
- `set_gutter_order([...])`（`state.rs:16905`）：默认 `[FoldIcons, LineNumbers, Icons, Decorations]`
  （from the text outward）视觉上正好等于 VS Code 的三段，不需要动。

## 4. 被上游吸收、本次删除的私有 patch

这三处 0.13.0 时代是**我们自建**，1.1.0 上游原生具备，按「能用原生就用原生」删掉了：

| 我们的私有扩展 | 上游 1.1.0 等价物 | 处置 |
| --- | --- | --- |
| `SkinShared::tab_bar_variant`（字段 + getter）+ `DockArea::set_tab_bar_variant` | `SkinShared::tab_variant` / `tab_variant()` / `DockArea::set_tab_variant()` / `panel_style()` / `set_panel_style()` | 私有扩展整段删除，调用点改 `set_tab_variant` |
| `TabBar::on_reorder`（字段 + builder，拖拽重排） | 上游原生 `TabBar::on_reorder` + `reorder_to` / `drops_after` | 私有副本删除，保留上游实现 |
| `Tab` 上的 `mut self` / 圆角处理 | 上游已具备 | 取上游 |

> **2026-12-27 回归补记**：三方合并后 `component::TabBar` 仍残留旧拖拽桥下发（`tab.reorder = ...`），
> 与上游 1.1.0 的 `attach_drag_reorder` 在同一个 Tab 上各注册一次 `on_drag`，debug/test 构建会触发
> `calling on_drag more than once on the same element is not supported`。已删除 `component::Tab`
> 的 `reorder` 字段、标签文案克隆和渲染期 `base::Tab::on_reorder` 桥；确认主仓与 vendor 内没有其他调用方后，
> `base::Tab::on_reorder`、`TabReorder` 和 `TabDragGhost` 也一并删除。标签拖拽统一使用
> `component::TabBar` 的 `on_reorder` / `attach_drag_reorder`，不要恢复底层私有拖拽桥。

> 设置项本身没变：`appearance.tab_bar_variant` 仍是 **RDS 自有**键名，只是下发给 kit 的 API 换了名字。

## 5. 三方合并过程中修掉的“脏产物”（清理记录）

合并脚本产出的文件里有 5 类结构性残渣，均已修掉并记在此处，避免下次重蹈：

1. `tab_panel.rs` 关闭按钮块：`.child(` 提前闭合 + `.ms/.me` 重复两遍 + 尾部 paren 错位
   → 按「上游结构（`.ms/.me` 挂 Button）+ 我们的 `request_close`」整块重写。
2. `tab_panel.rs` 在 `draws_tab_strip` 的 `if` 之后多出一个孤立 `}`。
3. `table/hit.rs`（我们的新增文件）在 vendor 落盘时漏拷 → 补拷。
4. `tab_bar.rs`：`on_reorder` 字段 + 方法各出现两份（我们的 + 上游的）。
5. `dock/mod.rs`：`tab_bar_variant` 的 getter 残留 4 份、初始化 1 处、setter 1 处。

## 6. 依赖解析阻塞：`cbindgen` 硬冲突（本次唯一的路线级障碍）

```
extism 1.42.0            build-dep  cbindgen =0.29.3
gpui-fast-apple 0.1.24   build-dep  cbindgen ^0.29.4     （经 gpui-fast-platform → gpui-fast-ios）
```

两条 semver 不交 → cargo 无法统一 → `cargo metadata` 直接失败。实测 **extism 最新就是 1.42.0**
（`cargo search extism --limit 5 --registry crates-io`），上游没有放宽 pin 的版本。

**处置**：把 `extism` 移出依赖图，`crates/plugin` 的 `wasm` feature 置空（`wasm = []`），
wasm 轨源码（`crates/plugin/src/wasm/{mod,extism,api}.rs`，约 12.5 KB）**原样保留**、默认不编译。
依据：wasm 轨 2026-10-16 已定案冻结为「可选性能轨」（`docs/architecture/plugin/README.md` Q10），
默认构建与发布流水线都不编译 wasmtime，用户也确认“extism 目前没有使用”。

**恢复路径（三选一，按代价排序）**：

1. fork / vendor 一份 extism，把 `cbindgen = "=0.29.3"` 放宽成 `0.29`（extism 只在自己的 build.rs
   生成 C 头文件时用到它，放宽无行为风险）——恢复成本最低。
2. 换后端：把 `crates/plugin/src/wasm/extism.rs` 换成 wasmtime / wasmi 实现。
3. 把 wasm 轨整段挪到 workspace 之外的独立子 crate（自带 lockfile，不进主图）。

> 现状是一个**显式的空壳 feature**：打开 `--features rds-plugin/wasm` 会因缺 extism 编译失败。
> 若要长期保留，建议按上面 1 或 3 落地，而不是留着这个开关。

## 7. 编译期 breaking：只有一处

| 位置 | 改动 |
| --- | --- |
| `crates/workbench/src/view/actions.rs`（`apply_tab_bar_settings`） | `skin.set_tab_bar_variant(...)` → `skin.set_tab_variant(...)` |

0.13.0 那次最痛的 `App::open_window` / `AsyncApp::open_window`（返回 `Task<Result<…>>`）在 1.1.0
**没有再次变更**，本仓 13 处调用点在 0.13.0 阶段已改造完，本次零改动。

## 8. 验证

| 项 | 命令 | 结果 |
| --- | --- | --- |
| 依赖解析 | `cargo metadata` | 通过（extism 移出后） |
| 组件层编译 | `cargo check -p gpui-component` | 通过，0 warning |
| 全仓编译 | `cargo check --workspace` | **exit 0，0 warning** |
| 全仓 + examples/tests 编译 | `cargo check --workspace --all-targets` | **exit 0，0 warning**（6m56s；examples 与 test 目标全过） |
| 格式 | `rustfmt --check`（4 个改动文件） | 通过 |
| 真链接（bin） | worktree `cargo build -j 2 -p rds-app --bin rds-app` | **exit 0**，0 warning（修 §10 的 CVT1100 之后） |
| 真链接（test 目标） | worktree `cargo test -j 2 -p rds-app --no-run` | **exit 0**，0 warning |
| 真链接（全 workspace 全 test 目标） | worktree `cargo test -j 2 --workspace --no-run` | **exit 0**，0 warning（38 个 crate 的 test 可执行文件全部产出，`CVT1100`/`LNK1123` 零命中） |

`cargo check` 不链接，链接期缺陷查不出来；上表最后两行是合并后补做的真链接验证，过程与根因见 §10。

worktree 里跑编译的两个环境坑（脚本/CI 复用时会再撞）：

1. `.cargo/config.toml` 把 `TEMP`/`TMP` 钉到仓库内 `.rds/tmp`（相对路径）。worktree 是干净检出，
   **没有** `.rds/` 目录 → 链接器写临时文件失败，报 `link.exe` 错误码 **1104**（LNK1104）。
   解法：在 worktree 根建 `.rds/tmp`。
2. `third_party/duckdb/2.0.1/` 是 gitignore 的预编译库，worktree 里为空 →
   `DUCKDB_LIB_DIR` 指向主工作树的那一份（config 里没开 `force`，命令行环境变量可覆盖）。

## 9. 未验证 / 遗留

- **未跑 `cargo test` 用例**（全仓 5000+ 用例、默认串行，耗时长）：编译层已到 `--all-targets` 的 check，
  合并后又补了 `cargo test -p rds-app --no-run` 的真链接（绿，见 §8），但**用例仍未执行**。
- **未做真机 UI 冒烟**：dock 关闭按钮（hover 浮出 / 关闭前询问）、tab 状态槽、右键菜单、
  hide-dock ✕、标签条最大宽度、结果集表格 `cell_at_point` 几何——这些只在类型层通过。
- vendor 树是 LF，仓库开启了 `core.autocrlf`，`git add` 时按 CRLF 归一化（2957 条 warning）。
  真要让 vendor 保持 LF 原样，可后续加 `.gitattributes`（`vendor/gpui-kit-1.1.0/** -text`），
  本次未动以免扩大改动面。
- `gpui-fast` 0.1.23 → 0.1.24 未逐条 diff（上游未给细粒度 changelog）。
- `windows` / `windows-sys` 多版本集合与 main **完全一致**（`0.57.0/0.61.3/0.62.2`、
  `0.48.0/0.52.0/0.61.2`），本次升级**没有**引入 0.62 回归。
- vendor 内的 `【项目私有 patch】` 注释头保留原样（它们是 patch 台账的行内索引），
  若后续改成只看本文档，需要一次性清理。
- **守卫写死 vendor 路径 → 升级后静默变成"永红"（已修，2026-12-26）**：
  `crates/ui_guard/tests/workspace_ui_contract.rs` 的 `theme_asset_colors_only_use_schema_keys`
  读 `vendor/gpui-component/src/theme/schema.rs`（0.13.0 时代的布局），而 1.1.0 是
  `vendor/gpui-kit-1.1.0/crates/component/src/theme/schema.rs`。后果不是"少查一条"，而是
  **整条守卫 `expect` panic** —— 从升级那天起主题色键名这条校验实际上再没跑过（该 target
  一直红，只是没人单独跑 `cargo test -p rds-ui-guard`）。已改为按
  `vendor/*/crates/component/src/theme/schema.rs` 探测（多 vendor 并存时取版本字典序靠后者），
  修后该 target 实跑 **6 passed**，反证主题资产键名与 1.1.0 schema 一致、升级没留脏键。
  **教训**：任何按字符串拼 vendor 路径的脚本/守卫，都要在升级 checklist 里列一条"跑一遍守卫"。
- **同款问题在 `tools/` 两个 Python 脚本里也有一份（已修，2026-12-26）**：
  `tools/theme_audit.py`（`SCHEMA` L14 与 `REGISTRY` L223）和 `tools/gen_theme_keys.py`（`SCHEMA` L11）
  同样写死 `vendor/gpui-component/src/...`（0.13.0 布局），1.1.0 之后 `python tools/theme_audit.py`
  直接 `FileNotFoundError` 崩溃。后果比守卫轻（脚本报错看得见），但影响面是 **UI 设计规范 §8.1 唯一的
  对比度校验口径**，等于对比度检查停摆一整轮。已改为同一套 `ROOT.glob("vendor/*/crates/component/...")`
  探测（多 vendor 取字典序靠后者，空则 `SystemExit` 指向本节），并给 `theme_audit.py` 加 `--stats`
  （输出全口径对比度分布，`design-spec.md §8.1` 的数字引它）。
  **结论**：这条教训的适用面不止 Rust 守卫——凡是从仓库根拼 `vendor/<包名>/...` 的地方都要探测。
- **markdown 行内样式在 1.1.0 下整段丢失（已修，2026-12-27）**：1.1.0 把 markdown 拆成 block 树 +
  `markdown_inline` **注入层双树**，而 `SyntaxHighlighter::update` 的返回值是「注入层是否在**剩余**
  预算内完成」（`剩余 = timeout − 主树耗时`）。我们的适配器（`crates/editor/ui/src/body/ts_highlight.rs`）
  给的是 2 ms 总预算 → 剩余趋零 → 注入层必然超时，行内强调 / 行内代码永远不出样式；更糟的是超时
  路径会把**空树**写回 `self.tree`，下一帧也不重试。`crates/editor/ui/tests/ts_highlight.rs::
  rust_and_markdown_sources_are_highlighted` 写于 2026-12-03（0.13.0 时代），从 1.1.0 起一直红。
  已改为「**还没有树时** 8 ms、拿到树之后回到 2 ms」，实测 markdown 首帧 **2.7–2.9 ms**；
  台账见 `core-packages-2026-12-01-upgrade-assessment.md` 的 R2 行。**教训**：读上游签名要把
  返回值的语义一起读，`update` 的 `bool` 不是「主树成功」。

## 10. 升级引爆的构建缺陷：`CVT1100` 资源重复（已修）

**症状**：合进 main 后，`cargo build` 与 `cargo test --no-run` 在**链接期**全线失败：

```text
CVTRES : fatal error CVT1100: 资源重复。类型: MANIFEST，名称: 1，语言: 0x0409
LINK : fatal error LNK1123: 转换到 COFF 期间失败: 文件无效或损坏
```

**根因**：同一个 exe 里出现两份 `MANIFEST/1`。

| 来源 | 何时嵌入 |
| --- | --- |
| `gpui-fast-windows 0.1.24` 的 `build.rs` | `feature = "windows-manifest"` 且**非** `windows-manifest-provided-by-host` 时，用 `embed-resource` 把 `resources/gpui.rc`（`MANIFEST/1` + 图标）编进依赖链 |
| 宿主 `crates/app/build.rs` | 2026-12-06 单引擎切换时新增的 `set_manifest_file("assets/windows/app.manifest")` |

`cargo metadata` 实测 `gpui-fast-windows` 的激活 features =
`['d3d11','default','headless-renderer','test-support','windows-manifest']`，**没有**
`windows-manifest-provided-by-host`，所以它自己就嵌了一份清单。而
`vendor/gpui-kit-1.1.0/crates/kit/Cargo.toml` 只让 `gpui-pre` feature 转发
`gpui-fast-platform?/windows-manifest-provided-by-host`，**`gpui-fast` feature 不转发**；
上游根 manifest 注释（`vendor/gpui-kit-1.1.0/Cargo.toml:40-42`）也明写"只靠 Fast 的应用应由
Fast 自己嵌清单"。即 2026-12-06 那次 `set_manifest_file` 的前提，在 1.1.0 下不成立。

**排查中试过但无效的两条路**（勿重复）：

1. `res.compile_for("rds-app")` —— 改成 `cargo:rustc-link-arg-bin`，bin 目标同样吃到两条，仍 `CVT1100`；
2. `println!("cargo:rustc-link-arg=/MANIFEST:NO")` —— 关掉 link.exe 的自动清单后**仍** `CVT1100`，
   说明撞的不是自动清单，而是两份显式资源。

**修法**：`crates/app/build.rs` 回归"只嵌 icon"——保留 `set_icon`，删掉 `set_manifest_file` /
`set_manifest` 与 `/MANIFEST:NO`，文件头注释固化根因与历史。图标仍由 `winresource` 以
`ICON` + `GROUP_ICON` 资源 ID=1 嵌入（GPUI 的 Windows 平台从当前模块资源 ID=1 取窗口/任务栏图标），
清单由 `gpui-fast-windows` 提供。

**验证**（干净 worktree：`cb028f06` + 改后 `build.rs`）：

| 项 | 结果 |
| --- | --- |
| `cargo build -j 2 -p rds-app --bin rds-app` | **exit 0**，0 warning，`CVT1100` / `LNK1123` 未再现 |
| `cargo test -j 2 -p rds-app --no-run` | **exit 0**，0 warning（原先炸的就是这些 test 目标） |
| `cargo test -j 2 --workspace --no-run` | **exit 0**，0 warning（38 个 crate 的 test 目标全链接，`CVT1100`/`LNK1123` 零命中） |
| 清单是否仍在 exe 内 | 是：exe 内含 `PerMonitorV2` / `SegmentHeap` / `Microsoft.Windows.Common-Controls` 明文，来自 `gpui-fast-windows` |
| 图标是否仍在 exe 内 | 是：`assets/icons/icon.ico` 的 7 个图像块（16/24/32/48/64/128/256）**7/7** 逐字节出现在 exe 中 |

**为什么现在才炸**：`cargo check` 不链接。0.13.0 → 1.1.0 的验证只做到 `--all-targets` 的 check，
链接期缺陷因此被推迟到合并后才暴露；本次已在 worktree 补上真链接验证（见 §8 末三行）。

`assets/windows/app.manifest` 保留不删：`crates/mock/examples/mock_preview.rs:14` 的
`/MANIFESTINPUT` 示例路径仍指向它；其内容与 `gpui-fast-windows/resources/gpui.manifest.xml`
**逐字相同**，将来若改回"宿主提供清单"（在 `gpui-fast` feature 上转发
`windows-manifest-provided-by-host`）可直接接回。

## 11. 相关文档

- `gpui-kit-0.13.0-upgrade-report.md`（上一代，§4.1 是补丁台账的权威清单）
- `gpui-kit-1.0.0-upgrade-rehearsal.md`（1.0.0 预演，未合入）
- `gpui-kit-1.1.0-recon.md`（升级前侦察：冲突预估、三路线实测）
