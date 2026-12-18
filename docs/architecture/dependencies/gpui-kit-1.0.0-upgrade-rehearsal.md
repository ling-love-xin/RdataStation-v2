# gpui-kit 1.0.0 升级预演报告（upgrade/gpui-kit-1.0.0）

> 性质：**预演（rehearsal）**，不是升级落地。目的只有一个——把「升到 1.0.0 到底要付什么代价」量出来，
> 结论可以是否决。分支只留在本地，不推送、不合并。
>
> 基线：`main` @ `67bc205a`（v0.2.20，已发布）。预演分支：`upgrade/gpui-kit-1.0.0`。
> 日期：2026-12-18。

---

## 1. 结论（先看这里）

1. **不建议现在把 1.0.0 合进 main。** 官方伞包 `gpui-kit` 仍停在 **0.13.0**，crates.io 上到 1.0.0 的只有组件层
   （`gpui-component` / `gpui-base` / `gpui-kit-assets` / `gpui-component-macros`）。要升 1.0.0，我们必须**自己**
   vendor 一个门面（`vendor/gpui-kit`），把「伞包该做的事」长期背在身上。
2. **技术上是通的**：本分支 `cargo check --workspace` 已通过（见 §7），说明 1.0.0 的 API 面对我们项目代码的
   破坏面**很小**——真正的工作量全部在「23 个私有补丁的重打」上，而不是在我们自己的业务代码上。
3. **23 个私有补丁**：18 个字符级合并干净、2 个冲突已解（`input/base/state.rs`、`table/state.rs`）、
   **3 个未移植**（`dock/dock_area.rs`、`dock/tab_group.rs`、`dock/tab_panel.rs`，共 15 处冲突）。
   未移植这三处 = 4 项自有行为在本分支上**静默失效**（§5）。
4. **还有 3 个解析/特性层的坑**（§4）：`gpui-fast 0.1.23` 删特性并把 Windows 清单责任下移、`cbindgen` 版本互斥、
   `gpui-kit-assets` 新增 `bundled` 闸门。这三个坑不是我们代码的问题，是「组件层 1.0.0 先于伞包发布」的必然摩擦。
5. **建议路线**：
   - **A（推荐）**：等伞包 `gpui-kit 1.0.0`。上游发布时会把版本、特性、manifest 责任一次性收口，我们只重打补丁。
   - **B**：真要现在升，就在本分支继续把 3 个 dock 文件移植完（估 0.5–1 人日）+ 一轮目视验收；门面、
     `gpui-fast-apple` 放宽这两处 vendor 必须保留，属于「自担成本」。
   - **C（不推荐）**：只升 `gpui-component` 不升 `gpui-base`——1.0.0 的 component 硬绑 `gpui-base =1.0.0`，做不到。

---

## 2. 为什么 1.0 只能是「组件层」

| 包 | crates.io 最新 | 说明 |
| --- | --- | --- |
| `gpui-kit`（伞包） | **0.13.0** | 19 个版本封顶，没有 1.0.0 |
| `gpui-component` | **1.0.0** | 组件层 |
| `gpui-base` | **1.0.0** | 基础层 |
| `gpui-kit-assets` | **1.0.0** | 图标资源 |
| `gpui-component-macros` | **1.0.0** | 宏 |
| `gpui-fast` | 0.1.23 | 渲染内核（0.13.0 用 0.1.22） |

`gpui-kit 0.13.0` 对三个组件包是 **`=0.13.0` 硬绑**，所以「把 `[patch]` 直接指到 1.0.0」会解析失败。
三条路只有一条可行：

- A 等伞包 —— 可行，代价是等；
- B vendor 门面 —— 门面 `src/lib.rs` 仅 231 行，薄，可行（本分支走的就是这条）；
- C 绕开门面 —— **不可行**：`crates/` 下 425 个文件、4288 处 `gpui_kit` 引用。

1.0.0 的依赖要求同时抬了一档：`gpui-fast 0.1.23`、`jiff 1.0`、`markdown 1.0.0`、`ropey =2.0.0-beta.1`、
`edition 2024`、`windows 0.62`。

---

## 3. 预演做了什么

1. 从 `67bc205a` 切 `upgrade/gpui-kit-1.0.0`。
2. `vendor/gpui-base`、`vendor/gpui-component` 的 0.13.0+23 补丁版本**整体移走**到 `.rds/tmp/vendor013/`
   （不是删除，可随时回滚），再从 registry 的 1.0.0 源码复制新 vendor。
3. `vendor/gpui-kit`：以 `gpui-kit-0.13.0` 发布包为底做本地门面，只改同族依赖版本（0.13.0→1.0.0、0.1.22→0.1.23），
   文件头写明「项目预演 patch，官方未发 1.0.0」。
4. 根 `Cargo.toml`：`gpui-kit` 依赖指向 1.0.0，`[patch.crates-io]` 增加 `gpui-kit`（门面）与
   `gpui-fast-apple`（见 §4.2）。
5. 23 个私有补丁做三方合并（0.13.0 原始发布包 / 我们的 0.13.0+patch / 1.0.0 原始发布包）。

**行尾陷阱（踩过一次，值得记）**：`core.autocrlf=true`，工作区是 CRLF、registry 源码是 LF。
直接 `git merge-file` 会产生**整文件假冲突**（`element.rs` 报 33211 行冲突、`dock_area` 报 14059 行）。
正确做法：把备份副本统一转 LF 再合并，结果转回 CRLF 写回。
后来又把 CRLF 归一化时写出过 `\r\r\n`（裸 CR），Rust 直接报 `bare CR not allowed in doc-comment` 746 条——
**这是本预演里唯一一次「看起来像大规模 API 破坏、其实是行尾」的误判**，记在这里避免下一个人重踩。

---

## 4. 解析/特性层三个硬阻塞（已处理，但都属于「要自己长期维护」）

### 4.1 `gpui-fast 0.1.23` 删掉了 manifest 特性，责任下移到平台层

- 0.1.22：`gpui-fast` 有 `windows-manifest` / `windows-manifest-provided-by-host`，
  `build.rs` 里 `embed_resource_unless_host_provides_it()` 自己嵌清单；门面开 provided-by-host 就够。
- 0.1.23：**两个特性都删了**（连带 `screen-capture`），`build.rs` 不再嵌任何资源；
  清单嵌入下移到 **`gpui-fast-windows`**，而它的 `default = ["gpui/default", "d3d11", "windows-manifest"]`。
- 后果：如果门面什么都不做，`gpui-fast-windows` 会嵌自己的 `resources/gpui.rc`（manifest + ID=1 图标），
  与 `crates/app/build.rs` 嵌的 `assets/windows/app.manifest` 撞车 → 链接期 `CVT1100: 资源重复，类型 MANIFEST`。
- 处置：门面在 `gpui-fast-platform` 依赖上显式开 **`windows-manifest-provided-by-host`**（0.1.23 该特性仍在
  platform 与 windows 两层），把「宿主提供清单」的契约保住。
- 评价：**这是升级 1.0.0 必须自己记住的一条**，官方伞包发布时应该会替我们做掉。

### 4.2 `cbindgen` 版本互斥（`extism` vs `gpui-fast-apple`）

```
extism 1.42.0        -> cbindgen =0.29.3   （build-dep，写死）
gpui-fast-apple 0.1.23 -> cbindgen ^0.29.4 （build-dep，仅 macOS/iOS）
```

两者区间不相交，解析直接失败（`failed to select a version for cbindgen`）。
`gpui-fast-apple` 只是 Apple 平台的着色器头生成工具，**Windows 构建不编译它**，所以把它 vendor 下来、
把下限从 `0.29.4` 放宽成 `0.29`（解析到 0.29.3），是本预演选的处置。
代价：多一个 vendor 包要跟版本。

### 4.3 `gpui-kit-assets 1.0.0` 新增 `bundled` 闸门

0.13.0 里 `AllAssets`/`Assets` 无条件导出；1.0.0 把它们收到 `#[cfg(feature = "bundled")]` 后面（默认开）。
门面对该依赖是 `default-features = false`，于是 `gpui_kit::assets::AllAssets` 直接消失
（`crates/app/src/assets.rs` 两处报 `cannot find value AllAssets`）。
处置：门面 `assets` 特性补 `gpui-kit-assets?/bundled`。

---

## 5. 私有补丁重打矩阵（23 个文件）

| 包 | 文件 | 结果 |
| --- | --- | --- |
| base | `dock/dock_area.rs` | **未移植**（4 处冲突） |
| base | `dock/mod.rs` | 已合并（另手工删掉 `GroupChrome` 导出，上游已删该类型） |
| base | `dock/tab_group.rs` | **未移植**（4 处冲突） |
| base | `input/base/element.rs` | 已合并 |
| base | `input/base/state.rs` | **冲突已解**（1 处） |
| base | `input/editor/display_map/display_map.rs` | 已合并 |
| base | `input/editor/highlighting.rs` | 已合并 |
| base | `tabs.rs` | 已合并 |
| component | `dock/mod.rs` | 已合并 |
| component | `dock/panel.rs` | 已合并 |
| component | `dock/tab_panel.rs` | **未移植**（7 处冲突） |
| component | `input/mod.rs` | 已合并 |
| component | `input/syntax_context.rs` | 已合并 |
| component | `notification.rs` | 已合并 |
| component | `setting/page.rs` | 已合并 |
| component | `setting/settings.rs` | 已合并 |
| component | `tab/tab.rs` | 已合并 |
| component | `tab/tab_bar.rs` | 已合并 |
| component | `table/hit.rs` | 新增文件，直接复制 |
| component | `table/mod.rs` | 已合并 |
| component | `table/state.rs` | **冲突已解**（1 处） |
| component | `theme/schema.rs` | 已合并 |
| component | `theme/theme_color.rs` | 已合并 |

### 已解的两处冲突（可复用的解法）

**`input/base/state.rs`（1 处）**：1.0.0 把「逐次编辑立刻刷 display_map」改成**批处理**
（`replacement_input_edit`、`adjust_folds_for_edits`、`on_text_changed_batch`）。
我们的 `record_edit_delta`（每次替换产一条行维增量，书签/边栏标记按行平移用）是**逐条语义**，
所以保留在循环里，被 1.0.0 批处理接管的折叠/换行那几行删掉。

**`table/state.rs`（1 处）**：1.0.0 新增「列可不可选」闸门（`column.selectable`，动作列/复选框列不参与选中）。
解法 = 先过它的闸门，再把我们的 `CellClicked { row_ix, col_ix, modifiers }` 在改选区之前发出去。
两者不矛盾，顺序有语义。

### 未移植的三处（= 本分支的行为退化面）

| 文件 | 我们加的东西 | 1.0.0 里发生了什么 | 不移植的后果 |
| --- | --- | --- | --- |
| `base/dock/dock_area.rs` | `plan_tree`/`plan_node` 带 `placement: DockPlacement` 参数 | 1.0.0 给 `plan_tree` 加了 `emptiable: bool` 和 `visible: &dyn Fn(&PaneNode)->bool` 两个参数（可见性/可空区域） | 组「在哪棵树」的位置信息断了，`placement` 级形态无从判断 |
| `base/dock/tab_group.rs` | `TabGroupConstraints { placement, chrome: GroupChrome }` + 两个 getter | **`GroupChrome` 在 1.0.0 全树删除**，换成 `TabGroupConstraints`（`sealed/in_split/dock_locked/collapsed/closable/emptiable`）+ `TabGroupRenderer` | 组头形态只剩全局 `panel_style`，中央/停靠两种口径合一 |
| `component/dock/tab_panel.rs` | ① dock 标题栏 hover 才浮出的「隐藏入口」② 关闭前 `request_close` 询问脏文档 ③ 标签条不再重复画 `title_suffix`（状态槽唯一化）④ 按 `group.chrome()` 决定标题行/标签条 | 1.0.0 重构了 `render_tabs`/`draws_tab_strip`，工具栏改成 `.children(...)` 传入，还**主动**在标签条尾部渲染 `title_suffix`（带 `TAB_BAR_SUFFIX_SELECTOR`），关闭按钮顺手加了无障碍标签 | 4 项行为同时失效：dock 没有 hover 隐藏入口、脏文档点 ✕ 不问就关、脏点/失败点在标签条右端重复出现、形态跟随全局设置 |

**注意第 ③ 条是反向冲突**：我们当初去掉标签条尾部的 `title_suffix` 是因为「同一状态画了两遍」，
而 1.0.0 恰恰把它变成正式能力（带选择器）。移植时必须重新论证：是要上游这套，还是保留去重。

---

## 6. 1.0.0 带来的东西（收益侧，量化）

| 项 | 0.13.0 | 1.0.0 | 备注 |
| --- | --- | --- | --- |
| `input/editor/highlight.rs` | 3238 行 | **5273 行**（+2035） | 含 tree-sitter injection range 等内部重写；`pub fn` 仍 9 个（对外面不变） |
| `input/editor/reveal_tab_focus.rs` | — | **1284 行（新模块）** | 按 Tab 时把焦点滚进视口 |
| `input/editor/display_map/cell_index.rs` | — | **390 行（新模块）** | 单元格索引，表格/对齐用 |
| `input/editor/indent_guides.rs` | — | **302 行（新模块）** | 缩进参考线 |
| `input/base/long_lines.rs` | — | **238 行（新模块）** | 超长行治理（对结果集/大 SQL 有用） |
| `input/editor/text_selection.rs` | — | +1403/−112 | 选择模型 |
| `input/base/state.rs` | — | +1650/−186 | 编辑路径批处理 |
| `dock/dock_area.rs` | — | +1532/−228 | 空区域/可见性（就是我们补丁冲突的来源） |
| `scroll_bounce.rs` | — | +1525/−38 | 滚动回弹 |
| `element.rs` | — | +1188/−43 | 输入渲染 |

规模：`gpui-base` 111 文件 +17286/−2910；`gpui-component` 121 文件 +15149/−2725。

**对我们最直接的三条**：`highlighter` 的 injection range（我们正在做的 tree-sitter 自建着色可以对照收口）、
`long_lines`（结果集/长 SQL 卡顿）、`reveal_tab_focus`（Tab 焦点可用性）。

---

## 7. 验证记录

| 步骤 | 命令 | 结果 | 日志 |
| --- | --- | --- | --- |
| 版本事实核查 | `cargo info <pkg> --registry crates-io` | 见 §2 表 | — |
| 解析（第 1 次） | `cargo check --workspace` | 失败：`gpui-fast` 无 `windows-manifest-provided-by-host` | `.rds/tmp/ck1.txt` |
| 解析（第 2 次） | 同上 | 失败：`cbindgen` 互斥 | `.rds/tmp/ck2.txt` |
| 编译（第 3 次） | 同上 | 746 条 `bare CR` 假错误（行尾） | `.rds/tmp/ck3.txt` |
| 编译（第 4 次） | 同上 | 11 条真错误（`state.rs` 未移植） | `.rds/tmp/ck4.txt` |
| 编译（第 5 次） | 同上 | 2 条（`TableEvent::CellClicked`、`set_selected_cell_without_scroll`） | `.rds/tmp/ck5.txt` |
| 编译（第 6 次） | 同上 | 2 条（`gpui_kit::assets::AllAssets`） | `.rds/tmp/ck6.txt` |
| **编译（第 7 次）** | `cargo check --workspace` | **通过**，1m12s | `.rds/tmp/ck7.txt` |
| 测试目标编译 | `cargo test --workspace --no-run -j 2` | **通过**：289 个测试可执行文件，37m23s，0 error，4 warning | `.rds/tmp/ck-test.txt` |

### 7.1 编译告警（有两条是「补丁没移植」的编译器证据）

`gpui-component` 4 条：

- 3 条 `multiple lines skipped by escaped newline` —— `vendor/gpui-component/src/dock/mod.rs:727/773/775`，
  是我们补丁里 `assert!` 提示文案的续行风格，1.0.0 的 lint 更严。风格问题，不阻塞。
- 1 条 **`methods `tab_bar_max_width` and `tab_bar_variant` are never used`**（`dock/mod.rs:319`）——
  这两方法就是 `DockSkin` 的组头扩展，读它们的地方在 `tab_panel.rs`，而该文件未移植。
  **编译器直接证明了「配置项变成死代码」**：项目里设置 `set_tab_bar_variant(...)` 不会有任何效果。

### 7.2 没有做的事（明确缺口）

- **没有跑测试用例本体**（只编译了测试目标）。1.0.0 改的是编辑内核/dock 布局，跑一遍要额外 30–60 分钟，
  且本分支已知有 4 项行为退化，跑了也不能作为「可合并」的依据。
- **没有目视验收**。按项目约定目视由用户做，而本分支的形态退化（§5）恰恰是目视才能看出来的，所以在补丁移植前
  不建议起应用看。


---

## 8. 回滚与现场

- 预演前的 vendor（0.13.0 + 23 补丁）：`.rds/tmp/vendor013/`（CRLF 原样）、`.rds/tmp/vendor013lf/`（LF，供合并）
- 冲突留档：`.rds/tmp/conflicts/`（5 个文件，含冲突标记）、片段汇总 `.rds/tmp/hunks2.txt`
- 过程日志：`.rds/tmp/ck*.txt`、`.rds/tmp/merge2.txt`、`.rds/tmp/ctomls.txt`
- `main` 未动；本分支未推送。回滚 = 删分支。

---

## 9. 如果真要升级，待办清单

1. 移植 `dock_area` 的 `placement` 参数（与上游 `emptiable`/`visible` 并列，4 处）。
2. 用 1.0.0 的 `TabGroupConstraints` + `TabGroupRenderer` 重写「placement 级组头形态」，
   **不要**保留 `GroupChrome` shim（上游已删，留着就是维护两套语义）。
3. `tab_panel` 4 个行为逐个重贴：hover 隐藏入口、`request_close`、`title_suffix` 去重（需重新论证）、
   `draws_tab_strip` 按 group 取形态。
4. 保留门面的三处修正（manifest 下移、`assets` 的 `bundled` 转发）、保留 `gpui-fast-apple` 的 cbindgen 放宽。
5. `cargo check --workspace` + `cargo test --workspace` 全绿；再跑一轮目视（用户验收）。
6. 更新 `docs/architecture/dependencies/gpui-kit-0.13.0-upgrade-report.md` 的版本段、
   `.agents/skills/gpui-kit-dev/SKILL.md` 的版本口径（当前写的是 0.13.0）。
