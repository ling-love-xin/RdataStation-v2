# gpui-kit 0.10.0 → 0.12.0 升级报告（附 sqlglot-rust 0.11.2 → 0.11.4）

> 日期：2026-12-05 · 分支：`chore/core-upgrade-gpui012-sqlglot`（从 `main` `70a53283` 开出）
> 结论一句话：**三包升级完成并通过全量编译验证**；`rds-app --test editor_gateway` 的 79 项失败已用对照实验证明来自工作区未提交的「编辑偏好」WIP，不是本次升级的回归（该 WIP 移出后同测试 81/81 通过）。
> 依据文档：`core-packages-2026-12-01-upgrade-assessment.md`（本次升级的评估基线；§8.1/§8.2 的 41 符号与 59 处调用点清单）

## 1. 结论

| 项 | 结果 |
| --- | --- |
| gpui-kit / gpui-base / gpui-component | `0.10.0` → **`0.12.0`** |
| gpui-pre / gpui-fast（经 gpui-kit 带入） | `0.3.12` → **`0.3.15`** / `0.1.17` → **`0.1.20`** |
| sqlglot-rust | `=0.11.2` → **`=0.11.4`**（`rds-sql` 330 + 10 项测试全绿，先于 gpui 升级完成） |
| 私有 patch 迁移方式 | **三方合并**（`git merge-file`），不逐个手工 port |
| 冲突块 | 9 个文件 / 19 个 hunk，逐处人工决策 |
| 项目侧代码改动 | 4 处（`Path<Pixels>` → `Path` 2 处；vendor 内 2 处死代码清理）；另有 3 处依赖声明收敛（§12） |
| 编译验证 | `check -p gpui-base` / `-p gpui-component` / `--workspace` / `--workspace --all-targets` 全绿 |
| 测试 | 全量 `539 passed`；唯一失败集 79 项定位为 WIP 引入（见 §10） |

**与评估文档的预判差异（重要）**：评估 §8.1 预估 59 处调用点改造，实际编译只暴露 **2 处**（`Path<Pixels>` 去泛型）＋3 个私有 getter 需补回。`Keystroke::parse` / `KeyBinding::new` 的静态字符串要求、`Modifiers::secondary()` 的 `&App` 要求，在现有代码里没有触发编译错误——本仓没有走到那些路径，无需预防性改写。

## 2. 版本与依赖事实

| 项 | 值 |
| --- | --- |
| 锁定方式 | 根 `Cargo.toml:169` `gpui-kit = "0.12.0"`；`:303` `sqlglot-rust = "=0.11.4"` |
| vendor | `[patch.crates-io]`（`:385-387`）继续指向 `vendor/gpui-base`、`vendor/gpui-component` |
| 代际绑定 | 0.12 代 = gpui-kit 0.12.0 + gpui-base/component `^0.12.0` + gpui-pre `=0.3.15` + gpui-fast `^0.1.20`（三者必须同步，跨代混用会因 trait 签名不匹配直接编不过） |
| 未动的精确锁定项 | `duckdb = "=1.20001.0"`、`lax-sql = "=0.3.0"`、`dprint-core = "=0.67.4"`、`specta "=2.0.0-rc.25"`、`lsp-types 0.97.0`、`arrow "60.1.0"` |
| 获取性验证 | 先在 `.rds/tmp/gp12probe/` 建独立 crate（`Cargo.toml` 内加空 `[workspace]` 表脱离父 workspace）跑通 `generate-lockfile` + `fetch`，确认 0.12 可真实下载后才动 vendor |

## 3. 上游改动面

`git diff --no-index` 官方 0.10.0 与 0.12.0 解压包：

| crate | 文件数 | 增/删 |
| --- | --- | --- |
| gpui-base | 85 | +15321 / −2977 |
| gpui-component | 99 | +9200 / −1359 |

我们的私有 patch 是 gpui-base 10 文件（约 1097 行增删）、gpui-component 20 文件（约 1117 行增删），且**正好落在上游大改的同一批文件上**。因此「逐个文件手工重打」不可行，改走三方合并。

## 4. 私有 patch 的迁移：三方合并

脚本 `.rds/tmp/merge3.py`，对每个 0.12 `src/` 文件执行：

```
git merge-file -p --quiet <vendor(0.10+patch)> <官方 0.10> <官方 0.12>
```

输入先做 `\r\n` → `\n` 归一化（否则整文件被判为冲突）。

| crate | clean | conflict | 上游新增（我们无） | 非 rs 保留 ours | 上游已删（我们仍引） |
| --- | --- | --- | --- | --- | --- |
| gpui-base | 206 | 2 文件 / 8 hunk | 9 | 10 | 0 |
| gpui-component | 241 | 7 文件 / 11 hunk | 4 | 20 | 2 |

原始统计存 `.rds/tmp/merge3_report.txt`。

## 5. 冲突块逐处决策

| 文件 | hunk | 决策 |
| --- | --- | --- |
| `gpui-base/input/base/state.rs` | 1 | 两边都留：先 `record_edit_delta(...)`，再上游的 `adopt_gutter_wrap_width(...)` |
| `gpui-base/input/base/element.rs` | 7 | ① import 合并为含 `GutterColumn/GutterMarkerKind`；② 常量块两边都留（我们的 `GUTTER_MARKER_*`/`GUTTER_NOTE_*` + 上游 `GUTTER_ICON_SIZE`/`GUTTER_ICON_GAP`）；③ `editor_gutter_bounds` 取上游（支持 `side`），并去掉残留的 `let bounds =`；④ `line_number_width` 取上游元组返回，前置我们的 `if state.shows_gutter_column() { line_number_width += GUTTER_MARKER_HITBOX_WIDTH; }`；⑤ 行号绘制取上游 `line_number_x(...)`，x 再加 `gutter_marker_layout.column_width` 保证书签列不被覆盖；⑥ 我们的 `paint_gutter_markers(...)` 与上游 `line_decoration_layout.icons` 的 `paint_svg` 循环并存；⑦ 测试名取上游，同时保留我们的 `gutter_note_shows_only_after_the_pointer_rests_on_the_row` |
| `gpui-component/dock/mod.rs` | 1 | 我们的 `set_tab_bar_max_width`/`set_tab_bar_variant` 与上游 `is_split_divider_line_visible`/`set_split_divider_line_visible` 都留 |
| `gpui-component/input/input.rs` | 1 | 取上游：code editor 左侧 padding 改为 `self.size.input_px().min(px(6.))` + `presentation.gutter_side()` 双侧判断 |
| `gpui-component/menu/menu_item.rs` | 2 | ① import 合并（含 `Background`，`div` 见 §8）；② 去掉上游已不需要的 `.into_any_element()` 单点，但**保留**分隔线分支的 `.into_any_element()`（两分支返回类型须一致） |
| `gpui-component/menu/popup_menu.rs` | 1 | `PopupMenuItem::Separator` 取上游内联样式 |
| `gpui-component/setting/settings.rs` | 2 | ① import 取上游；② 侧栏渲染取上游 `sidebar_sections`（0.12 侧栏改为可折叠分组），我们的 `render_sidebar` 保留为自建实现（仍在 `:786` 被调用） |
| `gpui-component/tab/tab_bar.rs` | 1 | 两个字段都留：我们的 `on_reorder`（拖拽重排）+ 上游 `context_menu: Option<Rc<TabContextMenu>>` |
| `gpui-component/table/state.rs` | 3 | 全取上游（含 `use std::{ops::Range, time::Duration}`、新的 gpui import、渲染改为 `.child(TableRowCells { .. })`），随后**手工补回拖拽选区**：`render_scrollable_cell` 内 `let drag_owner = cx.entity_id();` + `.when(self.cell_selectable, |this| this.on_drag(SelectCellsDrag::new(...), ...))`。理由：上游 0.12 的该函数已覆盖我们的 `a11y_cell`/`test_support`/`selected`/`right_clicked`/`measure_render_td`/`on_click`/`on_mouse_down`，**唯一缺口是拖拽选区** |

上游已删除但我们仍引用、需要刻意保留的文件：

- `gpui-component/src/table/hit.rs`：0.12 无此文件，但合并后的 `table/mod.rs:6` 仍有 `mod hit;`、`:14` 有 `pub use hit::*;` → 从旧 vendor 恢复。
- `gpui-component/src/time/utils.rs`：上游 0.12 已移除该文件；三向合并阶段曾保留，但 vendor 最终按 0.12 文件集重建，该文件已随本次提交删除（合并结果中无任何引用）。

## 6. 非 `.rs` 文件核对

40 个非 `.rs` 文件做三向哈希比对（`.rds/tmp/nonrs_classify.py`）：**38 个三方一致**，仅 `gpui-component/src/theme/default-theme.json` 是「上游改过、我们没改」→ 取 0.12 版本（0.12 调整了主题 token 取值）。

## 7. vendor 替换

`.rds/tmp/swap_vendor.py`：

1. 旧 vendor 完整备份到 `.rds/tmp/vendor_gpui-base_0.10/`、`.rds/tmp/vendor_gpui-component_0.10/`（回滚用）
2. 用 0.12 官方全量包重建 `vendor/`
3. 删除 `.cargo_vcs_info.json`、`Cargo.toml.orig`、`Cargo.lock`（发布包附带文件，不入库）
4. 用 `merged/<crate>/src` 覆盖 `src/`
5. 恢复 `vendor/gpui-component/src/table/hit.rs`
6. `default-theme.json` 用 0.12 版本

## 8. 编译期必须修的项目

| # | 位置 | 症状 | 处理 |
| --- | --- | --- | --- |
| 1 | `gpui-base/src/lib.rs:18` | `A11yDisabledExt` 重复导出（我们的 re-export 与上游 `:129` 同款） | 删我们的 re-export，保留 `mod a11y_disabled;` 与说明注释；上游已正式导出 |
| 2 | `display_map.rs:340/358` | `fold_candidates` 重复定义（上游新增 `pub fn`，我们有 `pub(crate) fn`） | 删上游那份，保留我们的 `pub fn`（外部 crate 需要读） |
| 3 | `input/base/element.rs` | `layout_gutter_markers` / `paint_gutter_markers` 报「方法不存在」：两个方法落在旧的 `impl<M: InputModeKind> TextElement<M>`，而 0.12 类型是 `TextElement<M, R>` | 整块搬入 `impl<M: InputModeKind, R: EditorLineNumberRenderer> TextElement<M, R>`（脚本 `.rds/tmp/move_impl.py`，删除旧 impl 块 344 行） |
| 4 | `table/state.rs` | `EntityId` / `Modifiers` / `Rc` / `Cell` 未找到（取上游 import 后我们 patch 的类型仍在用） | import 补回 `std::{cell::Cell, rc::Rc}` 与 `gpui::{EntityId, Modifiers}` |
| 5 | `menu/menu_item.rs` | ① `div` 未找到；② `render` 两分支返回类型不一致（`AnyElement` vs `A11yDisabled<Stateful<Div>>`） | ① import 补 `div`；② 上游分支补 `.into_any_element()` |
| 6 | `setting/settings.rs` | `selected_index` 未找到（自建 `render_sidebar` 依赖它） | 方法内补 `let selected_index = state.read(cx).selected_index;` |
| 7 | `input/base/state.rs` | `is_soft_wrap` / `is_auto_close` / `is_smart_indent` 三个私有回读口在合并中丢失（`crates/editor/ui/tests/edit_prefs.rs` 依赖） | 补回（`is_auto_close`/`is_smart_indent` 转发 `self.mode`），带「项目私有 patch」注释 |

死代码清理（消除 warning）：

- `gpui-component/src/menu/menu_item.rs`：删 `MenuItemElement::separator()`（0.12 分隔线走 `PopupMenuItem::Separator` 内联样式，无人调用）
- `gpui-component/src/setting/settings.rs`：删 `Settings::sidebar_items()`（108 行；0.12 侧栏改用上游 `sidebar_sections`，此方法成为孤儿）

折叠接线（2026-12-06，D-15，见 `docs/architecture/editor/editor-backlog.md` §15.26）**新增的两处私有 patch**：

| 位置 | 补丁 | 理由 |
| --- | --- | --- |
| `gpui-base/src/input/base/state.rs`（`set_folding` 旁） | `pub fn is_folding(&self) -> bool` | 上游只有写口；设置项 `editor.show_folds` 的接线要能断言"真的落进内核"，与 `is_soft_wrap` 等三个 getter 同一口径 |
| `gpui-base/src/input/editor/highlighting.rs`（`InputHighlighter`） | `fn fold_candidates_are_authoritative(&self) -> bool { false }`，并在 `state.rs` 的 `update_fold_candidates` / `update_fold_candidates_incremental` 两处「空候选不覆盖」判据里加 `|| highlighter.fold_candidates_are_authoritative()` | 旧的「空不覆盖」patch 是给外供候选的高亮器写的；由文本自己算候选的高亮器必须允许空结果写回，否则"关掉缩进折叠 / 清空自定义关键字"清不掉旧候选。默认 `false` 使外供候选的行为不变 |

## 9. 项目侧调用点改造

| 位置 | 改动 |
| --- | --- |
| `crates/editor/ui/src/chrome/sql_lineage_graph.rs:370` `polyline` | `Option<Path<Pixels>>` → `Option<Path>` |
| 同上 `:384` `arrowhead` | 同上 |

0.12 的 `Path` 不再是泛型，`PathBuilder::stroke(...).build()` 直接产出 `Path`。

## 10. 验证记录

### 10.1 编译

| 命令 | 结果 |
| --- | --- |
| `cargo check -p gpui-base` | exit 0（仅上游 manifest 的 `unused dependency gpui` 警告） |
| `cargo check -p gpui-component` | exit 0，零 warning（死代码清理后） |
| `cargo check --workspace` | exit 0 |
| `cargo check --workspace --all-targets` | exit 0（含全部测试代码） |

### 10.2 测试（`cargo test --workspace -j 2`）

| target | 结果 |
| --- | --- |
| `rds-analytics-resource`（323）、`rds-settings`（12）、`rds-insight`（29）等 | 全 ok |
| `rds-app` 各集成测试（109 / 27 / 11 / 9 / 5 / 5 / 4 / 3 …） | 全 ok |
| `rds-app --test editor_gateway` | **2 passed / 79 failed** |

79 项失败全部 panic 在同一点：

```
no state of type rds_settings::model::Settings exists
  at gpui-fast-0.1.20/src/app.rs:2710  (App::global)
```

**定位结论：与本次升级无关，是工作区未提交的「编辑偏好」WIP 引入。** 证据链：

1. 该 WIP 在 `crates/app/src/editor_gateway.rs` 新增建面板时现场读取 `SettingsService::soft_wrap/auto_close/smart_indent`，三者都经 `cx.global::<Settings>()`；
2. `crates/app/tests/editor_gateway.rs`（已跟踪、本 WIP 未改）从不调用 `SettingsService::init`，全局从未注册；
3. 对照实验：把这批 WIP（6 个修改 + 3 个新文件）`git stash -u` 后重跑 `cargo test -p rds-app --test editor_gateway` → **81 passed / 0 failed**；随后 `git stash pop` 原样恢复。

WIP 需要自己补的一步（供后续处理，不属本次升级）：在 `editor_gateway` 测试的 app 构造处调用 `settings::SettingsService::init(cx)`，或让 `reapply_edit_prefs` 走 `has_global::<Settings>()` 守卫。

### 10.3 环境注意（会反复踩）

`cargo test --workspace`（默认并行度）会因 Windows 提交内存耗尽导致 rustc 崩溃：

```
failed to spawn work thread: Os { code: 1455, ... "页面文件太小，无法完成操作。" }
→ exit code 0xc0000409 (STATUS_STACK_BUFFER_OVERRUN)
```

一次可崩掉 6 个 crate 的编译，并让整机（包括工具进程）长时间无响应。**本机跑全量测试请显式 `-j 2`**（本次 `-j 2` 下 14m41s 编译 + 全部测试通过）。另：日志里偶见 `incremental compilation: could not create session directory lock file (os error 2)`，必要时用 `CARGO_INCREMENTAL=0` 规避。

## 11. `Cargo.lock` 置换（实测）

`git diff -U0 -- Cargo.lock`：**新增 20 个包、移除 23 个包**，129 行 version 变动。

移除（23）：

```
resvg usvg svgtypes kurbo lyon lyon_algorithms lyon_tessellation
rustybuzz unicode-ccc unicode-bidi-mirroring float_next_after
png gif zune-core zune-jpeg imagesize
windows windows-core windows-implement windows-interface windows-result
windows-strings windows-sys（其中一个版本，见 §12）
```

新增（20）：

```
accesskit accesskit_atspi_common accesskit_consumer accesskit_macos
accesskit_unix accesskit_windows fontdb harfrust
jiff jiff-core jiff-static jiff-tzdb jiff-tzdb-platform
phf phf_generator phf_macros phf_shared
xxhash-rust gpui-fast-scheduler objc2-core-services
```

读法：0.12 把 SVG 光栅化栈（resvg/usvg/lyon/kurbo/png/gif/zune-*）整体换掉，文本整形由 `rustybuzz` 换 `harfrust`，无障碍拆成 `accesskit_*` 平台包，时间处理引入 `jiff` 系列；同时**顺带消掉了一整组 `windows 0.58` 系与一个 `windows-sys` 版本**。

## 12. 多版本收敛（升级验证通过后执行）

### 12.1 我方可控项：已统一

| 位置 | 改动 | 结果 |
| --- | --- | --- |
| 根 `Cargo.toml:285`（workspace 声明，`rds-shared` 等沿用） | `windows-sys = "0.52.0"` → `"0.61"` | 编译通过，零代码改动 |
| `crates/app/Cargo.toml:78` | `windows-sys = { version = "0.59" }` → `"0.61"` | 编译通过（`Win32_System_Console` feature 在 0.61 仍存在） |
| 根 `Cargo.toml:335` | `notify = "7.0.0"` → `"9.0.0"`（与 gpui-component 0.12 同版） | `rds-scratchpad` 编译通过；`watch.rs` 只用 `recommended_watcher` / `RecursiveMode` / `Watcher` / `Event`，7→9 零改动 |

回归：`check --workspace --all-targets` exit 0；`test -p rds-scratchpad -p rds-shared` 全部通过（61 + 91 + 8 passed，0 failed）。

### 12.2 `windows-sys` 剩余三个版本：全部由上游锁定

| 版本 | 引入链（`cargo tree -i ... --target all`） | 归属 | 能否消除 |
| --- | --- | --- | --- |
| 0.48.0 | `dirs-sys 0.4.1` ← `dirs 5.0.1` ← `zed-font-kit 0.14.1-zed` ← `gpui-fast-apple` / `gpui-fast-wgpu` / `gpui-pre-apple` / `gpui-pre-wgpu` | 上游平台 crate | 否（要改就得 patch zed-font-kit） |
| 0.52.0 | `ring 0.17.14`（build-dep）← `rustls 0.23.44` / `russh 0.63.3` / `jupyter-zmq-client 3.0.1` | 上游加密栈 | 否 |
| 0.59.0 | `winreg 0.55.0` ← `embed-resource 3.0.11`（**build-dependency**）← `gpui-fast 0.1.20` / `gpui-pre 0.3.15` | 上游 build-dep | 否 |
| 0.61.2 | 主流：`async-io` / `mio` / `tokio` / `notify 9` / `opener` / `socket2` / `tempfile` / `winapi-util` / `dirs-sys 0.5` / `rustix` + 我方两处声明 | 统一目标 | — |

**结论**：`windows-sys` 从「4 个版本、其中 2 个由我们自己造成」收敛为「3 个版本、全部由上游 crate 的 build-dependency 或平台 crate 锁定」。继续压缩只能靠 `[patch.crates-io]` 替换 `ring` / `winreg` / `zed-font-kit`，属高风险改动，且这些版本多在 build 期或非 Windows target 上，对产物体积与编译时间影响很小，**不建议**在本轮做。

### 12.3 其他重复包（未处理，记录在案）

`cargo tree -d --workspace` 当前仍有 153 条重复组。`windows`（非 `-sys`）并存 `0.57.0` / `0.61.3` / `0.62.2` 三版，同样全部来自上游（gpui 平台层与 `windows` 元数据包），我方无直接声明。处理原则：**只收敛我方声明能影响的部分**，不 patch 上游。

## 13. 遗留与后续

1. **多版本并存收敛**：见 §12。我方两处 `windows-sys` 声明与 `notify` 已统一；剩余版本由上游锁定。后续若上游 `gpui-fast`（`embed-resource`）、`ring`、`zed-font-kit` 换到更高 `windows-sys` 代，可重新收敛。
2. ~~`extism 1.30.0`~~ **已完成**：升至 `1.41.0`（wasmtime 43 → 49，API 零改动），记录见 `extism-1.41.0-upgrade-report.md`。
3. **highlighter 接线**（把 tree-sitter 与自建高亮补到 highlighter 组件）：`set_highlighter("sql")` + `register_syntax_context_provider("sql")` + `set_language_config("sql")` + `SqlSyntaxContext`。注意 `register_syntax_context_provider` 属我们的 17 个 patch 符号之一，升级后需确认仍在。
4. `gpui-kit-dev` skill 是按 0.7.1 实测写的，0.12 的 API/帧语义需重新对齐后更新 skill 文本。
5. `README.md` / `README.en.md` 里 `RDS-beta-0.2.7` 的构建状态描述仍是旧值，属于发布文档口径问题，另行处理。

## 14. 回滚

- 旧 vendor 完整备份：`.rds/tmp/vendor_gpui-base_0.10/`、`.rds/tmp/vendor_gpui-component_0.10/`
- 或 `git checkout -- vendor/ Cargo.toml Cargo.lock`
- 三方合并可重跑：`.rds/tmp/merge3.py`（输入目录仍在 `.rds/tmp/gp10src/`、`.rds/tmp/gp12src/`）