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

## 4. 被上游吸收、本次删除的私有 patch

这三处 0.13.0 时代是**我们自建**，1.1.0 上游原生具备，按「能用原生就用原生」删掉了：

| 我们的私有扩展 | 上游 1.1.0 等价物 | 处置 |
| --- | --- | --- |
| `SkinShared::tab_bar_variant`（字段 + getter）+ `DockArea::set_tab_bar_variant` | `SkinShared::tab_variant` / `tab_variant()` / `DockArea::set_tab_variant()` / `panel_style()` / `set_panel_style()` | 私有扩展整段删除，调用点改 `set_tab_variant` |
| `TabBar::on_reorder`（字段 + builder，拖拽重排） | 上游原生 `TabBar::on_reorder` + `reorder_to` / `drops_after` | 私有副本删除，保留上游实现 |
| `Tab` 上的 `mut self` / 圆角处理 | 上游已具备 | 取上游 |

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

worktree 里跑编译的两个环境坑（脚本/CI 复用时会再撞）：

1. `.cargo/config.toml` 把 `TEMP`/`TMP` 钉到仓库内 `.rds/tmp`（相对路径）。worktree 是干净检出，
   **没有** `.rds/` 目录 → 链接器写临时文件失败，报 `link.exe` 错误码 **1104**（LNK1104）。
   解法：在 worktree 根建 `.rds/tmp`。
2. `third_party/duckdb/2.0.1/` 是 gitignore 的预编译库，worktree 里为空 →
   `DUCKDB_LIB_DIR` 指向主工作树的那一份（config 里没开 `force`，命令行环境变量可覆盖）。

## 9. 未验证 / 遗留

- **未跑 `cargo test`**（全仓 5000+ 用例、默认串行，耗时长）：编译层到 `--all-targets` 为止，
  用例未执行。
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

## 10. 相关文档

- `gpui-kit-0.13.0-upgrade-report.md`（上一代，§4.1 是补丁台账的权威清单）
- `gpui-kit-1.0.0-upgrade-rehearsal.md`（1.0.0 预演，未合入）
- `gpui-kit-1.1.0-recon.md`（升级前侦察：冲突预估、三路线实测）
