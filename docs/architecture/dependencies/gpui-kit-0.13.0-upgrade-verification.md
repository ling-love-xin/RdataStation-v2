# gpui-kit 0.13.0 升级验证：私有补丁逐项核对

> 分支 `upgrade/gpui-kit-0.13.0`（自 `2a85e103` 开出）· 2026-12-13
> 方法：官方源码包对拍 + 符号扫描，全部结论附文件与行号，不做记忆推断。
> 本文只覆盖「升级前核对」阶段；编译、测试、目视验证的结果在 §8 落账后追加。

## 0. 结论

1. **27 个被修改文件（另有 1 个新增文件 `table/hit.rs`）里，0.13.0 上游没有吸收任何一个功能补丁。** 逐符号扫描 `gpui-base-0.13.0` / `gpui-component-0.13.0` 全树，我们新增的 API 名（`set_gutter_markers`、`TabReorder`、`set_tab_bar_max_width`、`register_syntax_context_provider`、`SelectCellsDrag`、`fold_candidates_are_authoritative` 等）命中数均为 0。
2. **有 5 处可以删或必须还原**（§4）：1 处纯注释、1 处上游 0.13 已完整吸收、3 个文件存在三方合并残留的缩进丢失。
3. **最重要的发现不是补丁，而是补丁的成因**：我们自建的 gutter 书签列、行装饰条带、滚动条概览标记，**0.12.0 上游就已经提供正式 API**（`LineDecorationProvider`、`GutterDecoration`、`OverviewRulerDecoration`、`GutterColumn`、`InputHitArea::Gutter`）。这批补丁中「字形绘制 + 常显列 + 列命中」三块是重复实现（§5）。
4. 0.13.0 真正新增、我们可以直接吃的是：**inlay 渲染**、**TextView 命中测试**、**高亮内核性能重写**、**菜单/tooltip 越界**。其中高亮性能重写对我们最相关，因为 `SyntaxHighlighter` 的公开 API 在 0.12→0.13 **零 breaking**（§6）。
5. breaking 有 4 项，项目内实测工作量集中在 `open_window` 32 处与 dialog 返回类型 156 处；`tree-sitter` 相关 4 个 API 引用数为 0（§7）。

## 1. 版本事实

| 包 | 0.12.0（当前） | 0.13.0（目标） | 备注 |
| --- | --- | --- | --- |
| gpui-kit / gpui-base / gpui-component / gpui-kit-assets | 0.12.0 | 0.13.0 | 2026-12-07 发布 |
| gpui-fast | 0.1.20 | 0.1.22 | 0.13 代际配套 |
| gpui-pre | 0.3.15 | 0.3.16 | 本项目单引擎策略下不进构建树 |
| tree-sitter | 0.26.13 | 0.27 | `LanguageConfig::new` / `LanguageParserFactory` 签名变更 |

`cargo info gpui-kit`（不带版本、tuna 源）会返回 0.12.0，属镜像 `cargo info` 的已知偏差；版本判定必须用 `cargo search` 或 `cargo info gpui-kit@0.13.0` 交叉确认。

## 2. 核对方法（可复现）

### 2.1 取三份源码

```
.rds\tmp\gp13probe   gpui-kit 0.13.0 + features [gpui-fast, component]  → cargo fetch
.rds\tmp\gp12probe   gpui-kit =0.12.0（同上）                            → cargo fetch
```

解压位置：`D:\Dev\Rust\.cargo\registry\src\mirrors.tuna.tsinghua.edu.cn-4dc01642fd091eda\gpui-{base,component}-{0.12.0,0.13.0}`。
两个探测工程各带空 `[workspace]` 表以脱离父 workspace，只 fetch 不编译。

### 2.2 补丁清单不靠文档，靠 diff

`vendor/` 是「0.12.0 + 补丁」，官方 `gpui-base-0.12.0` / `gpui-component-0.12.0` 是干净基线。逐文件比较（CRLF 归一化后）得到真实补丁面，再拿每个补丁符号去 `0.13.0` 全树数命中。

本次实测：`gpui-base` 237 文件（官方 241，差 4 个 `.cargo-ok`/`.cargo_vcs_info.json`/`Cargo.lock`/`Cargo.toml.orig`）、`gpui-component` 290 文件（官方 293，另多出 `src/table/hit.rs`）。

### 2.3 判定口径

- **已吸收**：0.13.0 存在同名或同义 API，且行为覆盖我们的用法 → 删除补丁
- **已有等价**：0.12.0 就已存在上游 API → 补丁属重复实现，记为能力未释放
- **仍缺**：0.13.0 全树 0 命中 → 保留
- **噪音**：差异只是缩进/空行 → 还原上游

## 3. 补丁清单（实测）

> 「净增」为相对官方 0.12.0 的**净行差**（已归一化 CRLF，不计增删合计）。
> 「补丁内容」列：dock / tab / theme / menu / setting 各组由本次新增行逐条提取；`input/base/element.rs`、`input/base/state.rs` 两处体量过大（+510 / +413），按补丁符号扫描加既有台账（`gpui-kit-0.10.0-private-patch-support-audit.md`、`gpui-kit-0.12.0-upgrade-report.md`）归纳，**未逐行审计**，P2 重打补丁时以三方合并结果为准。

### 3.1 gpui-base：9 文件，净 +1109 行

| 文件 | 净增 | 补丁内容 | 0.13.0 状态 |
| --- | --- | --- | --- |
| `src/input/base/element.rs` | +510 | 书签列布局与绘制、折叠说明下划线、悬停气泡 300ms、行号右移 | 部分等价（§5.1） |
| `src/input/base/state.rs` | +413 | gutter markers / pin / 悬停计时 / 折叠空守卫 / `is_*` 回读口 / cursor 回读 | 部分等价（§5.1） |
| `src/tabs.rs` | +81 | `TabReorder` / `TabDragGhost` / `Tab::on_reorder` | 仍缺 |
| `src/dock/tab_group.rs` | +58 | `GroupChrome` / `placement` / `chrome` | 仍缺 |
| `src/dock/dock_area.rs` | +24 | placement 级 `plan_tree` | 仍缺 |
| `src/input/editor/display_map/display_map.rs` | +12 | `has_fold_candidates` | 仍缺 |
| `src/input/editor/highlighting.rs` | +10 | `fold_candidates_are_authoritative` + 空候选不覆盖 | 仍缺（该文件 0.12↔0.13 零差异） |
| `src/lib.rs` | +1 | 注释：`A11yDisabledExt` 0.12 已由上游导出 | 已吸收，**删** |
| `src/dock/mod.rs` | +1/−1 | `GroupChrome` 加入 import 列表 | 连带变更 |

### 3.2 gpui-component：18 修改 + 1 新增，净 +755 行

| 文件 | 净增 | 补丁内容 | 0.13.0 状态 |
| --- | --- | --- | --- |
| `src/table/state.rs` | +232 | `SelectCellsDrag` 拖拽选区 | 仍缺 |
| `src/dock/tab_panel.rs` | +196 | dock 标题 ✕ 隐藏入口、行内 hover 分组、32px 头高 + 1px 底边 | 仍缺 |
| `src/dock/panel.rs` | +64 | `CloseRequest` / `tab_prefix` / `request_close` / `tab_context_menu` | 仍缺 |
| `src/tab/tab.rs` | +62 | `on_context_menu` / `tooltip` / `on_reorder` | 仍缺（`ManagedTooltipExt` 仍 `pub(crate)`，`tooltip.rs:319`） |
| `src/input/syntax_context.rs` | +40 | 自定义语法上下文注册表 | 仍缺 |
| `src/sidebar/menu.rs` | +26 | `SidebarMenuItem::key()` 稳定 element id（过滤后 keyed 状态不串位） | 仍缺 |
| `src/dock/mod.rs` | +22 | `set_tab_bar_max_width` / `set_tab_bar_variant` | 仍缺 |
| `src/menu/menu_item.rs` | +19 | 分隔线纯装饰 + disabled 写无障碍节点 | **已吸收，删**（§4.2） |
| `src/setting/page.rs` | +17 | `nav_group` 侧栏可折叠分组 | 仍缺 |
| `src/tab/tab_bar.rs` | +19 | `on_reorder` | 仍缺 |
| `src/theme/theme_color.rs` | +14 | `border_variant` / `toolbar_background` 两个 token | 仍缺 |
| `src/theme/schema.rs` | +10 | 同上（serde 键与 fallback） | 仍缺 |
| `src/setting/settings.rs` | +14 | 组名命中保留全部节内组（搜索口径） | 功能保留，缩进噪音还原 |
| `src/notification.rs` | +11 | `Notification::timeout(Duration)` | 仍缺（内置 5s 硬编码，`notification.rs:885`） |
| `src/input/mod.rs` | +3 | re-export `register_syntax_context_provider` | 仍缺 |
| `src/table/mod.rs` | +2 | `mod hit; pub use hit::*;` | 保留（上游删了 `hit.rs`） |
| `src/input/input.rs` | +1/−1 | 缩进丢失（`        let presentation` → `let presentation`） | **噪音，还原** |
| `src/menu/popup_menu.rs` | +1/−1 | 缩进丢失（`            PopupMenuItem::Separator` → 顶格） | **噪音，还原** |
| `src/table/hit.rs` | 新增 | 表格命中测试（上游删除） | 保留 |

## 4. 可删与必须还原

### 4.1 `gpui-base/src/lib.rs`（+1 行）

```rust
// 项目私有 patch（0.12 已由上游正式导出，见下方 `pub use a11y_disabled::A11yDisabledExt`）
```

纯注释，无代码作用。0.13.0 `gpui-base/src/lib.rs` 已导出 `A11yDisabledExt`。删除。

### 4.2 `gpui-component/src/menu/menu_item.rs`（+19 行）——上游 0.13 已完整吸收

我们的补丁做两件事，0.13.0 都有正式实现：

| 我们的补丁 | 0.13.0 上游实现 | 依据 |
| --- | --- | --- |
| 分隔线按纯装饰渲染（无 id、无 `Role::MenuItem`、不进无障碍树） | `MenuItemElement::presentational()` 把 `role` 置 `None`，文档注释即"Leave the row out of the accessibility tree, as for a separator" | `menu/menu_item.rs:74-79` |
| `disabled()` 只拦事件、不写无障碍，补写 disabled 节点 | `.a11y_disabled(self.disabled)` | `menu/menu_item.rs:189`，`gpui_base::A11yDisabledExt`（`menu_item.rs:7` 已 import） |

更关键的是**上游自己已经接好了**：`menu/popup_menu.rs:1406` 渲染 `PopupMenuItem::Separator` 时调用 `.presentational()`。
→ 删除该补丁，直接用上游。

### 4.3 两处缩进丢失（`input/input.rs` / `menu/popup_menu.rs`）

```
-        let presentation = state.presentation(cx);
+let presentation = state.presentation(cx);

-            PopupMenuItem::Separator => this
+PopupMenuItem::Separator => this
```

三方合并（`git merge-file`）在这些行丢了缩进。Rust 不依赖缩进，所以编译期从未报错，但它们不是补丁，是事故残留。升级时直接取 0.13.0 上游原文。

`setting/settings.rs` 同样有 2 处缩进丢失（`use gpui::` 的续行、`.children(`），但该文件另有真实功能补丁（组名搜索命中），需保留功能、还原缩进。

## 5. 能力未释放：补丁重复实现的部分（本次核对的核心发现）

以下 API 在 **0.12.0 就已存在**（本次用 `gpui-base-0.12.0` 官方包核实），我们的补丁在它们之上重做了一遍。

### 5.1 书签列：字形 + 常显列 + 列命中

| 上游 API（0.12.0 即有） | 位置 | 对应我们的补丁部分 |
| --- | --- | --- |
| `LineDecorationProvider::has_gutter_icons()` | `input/editor/line_decorations.rs:74`（0.12） | 常显列：`has_gutter_icons` 为真时 gutter 为每行预留图标列宽，行滚入滚出宽度不跳 |
| `LineDecoration::with_gutter_icon(icon, color)` | `:53`（0.12） | 书签字形（SVG 资源路径 + 颜色） |
| `GutterColumn::{FoldIcons,LineNumbers,Icons,Decorations}` | 0.13 定义在 `input/base/layout.rs:22`；0.12 已有（`input/mod.rs:124` 导出，`element.rs:856` 引用 `GutterColumn::FoldIcons`） | 列顺序模型；`set_gutter_order` 可配置 |
| `InputHitArea::Gutter { column: Option<GutterColumn> }` | `layout.rs:88`（0.12） | 命中"点在 gutter 的哪一列" |
| `GutterDecoration::new(range).with_color()` | `input/editor/decorations.rs:79`（0.12） | 条带标记（Monaco `linesDecorationsClassName` 模型） |
| `GutterDecorationCollection` / `create_gutter_decorations_collection` | `:359` / `:984`（0.12） | 独立生命周期、可替换 provider |
| `OverviewRulerDecoration` / `OverviewRulerLane` | `:154` / `:132`（0.12） | 滚动条轨道标记（Left/Center/Right/Full） |

**上游确实没有的**，我们的补丁必须保留：

- **行级点击事件**：`InputHitArea::Gutter` 只给 `column`，不给 `row`。点某个书签要知道是哪一行，没有现成出口 → 我们的 `InputEvent::GutterMarkerClick` 保留。
- **悬停淡出**：`LineDecoration` 无 hover 态。
- **折叠说明**（下划线 + 非悬停 chevron）。
- **悬停说明 300ms 延迟 + 跳转 pin**。

**结论**：`element.rs` +510 / `state.rs` +413 里，"字形 + 常显列 + 列命中"三块可以在后续独立改动中改用上游 `LineDecorationProvider`，从而缩小补丁面；但**本次升级不做这个重构**——它要重写项目侧接线（`crates/editor/ui` 里注册 provider），与"升级验证"是两件事，混做会让失败无法归因。

### 5.2 语法着色的自建适配器

`crates/editor/ui/src/body/ts_highlight.rs` 头部写明了自建原因：

> 上游的 `TreeSitterInputHighlighter` 与 `input_highlighter_factory()` 都是 `pub(crate)`，外部只拿得到 `SyntaxHighlighter` 与 `LanguageRegistry` 的查表口。

0.13.0 核实结果：**仍然 `pub(crate)`**。`highlighter/mod.rs` 里 `mod input_adapter;` 是私有模块，`TreeSitterInputHighlighter` 无 `pub` 导出；公开面（`pub use highlighter::*` / `languages::*` / `registry::*`）0.12 与 0.13 逐行一致。

**代价是明确且可量化的**：上游适配器有「≤256KB 同步 parse + 超限 `edit_tree` + 后台重解析」两级路径，我们只保留了限时同步 parse（2ms 预算），超时即沿用旧树。0.13.0 的上游适配器还新增了首帧 16ms 预算（`input_adapter.rs` 新增 `FIRST_PARSE_TIMEOUT`）并删掉了 `PARSE_DEBOUNCE`，**这部分收益我们拿不到**，因为用的是自己的适配器。

→ 该自建保留；若要吃掉上游适配器，需要上游把工厂公开（可向上游提 issue），或我们继续维护自己的适配器。

### 5.3 SQL 语法高亮

`tree-sitter-sql` feature 在 **0.12.0 就有**（`gpui-component-0.12.0/Cargo.toml` 的 `tree-sitter-sql = ["tree-sitter", "dep:tree-sitter-sequel"]`），0.13.0 只加了 `not(target_family = "wasm")` 约束。

项目 `Cargo.toml:190` 的 features 是 `["gpui-fast","component","assets","x11","web-threads","tree-sitter","tree-sitter-python","tree-sitter-rust","tree-sitter-markdown"]`——**没有 `tree-sitter-sql`**。SQL 着色走 `crates/editor/ui/src/body/highlight.rs`（24KB 自研词法器）。

这是"能力未释放"的第二个实例：上游有 SQL grammar 的 feature 开关，我们没开，自研了一套词法器。是否切换需单独评估（自研词法器可能承担了方言差异、关键字表等上游 grammar 不覆盖的职责），不属本次升级范围。

## 6. 0.13.0 我们能直接吃的

### 6.1 高亮内核重写（最相关）

`gpui-component/src/highlighter/highlighter.rs` **+953/−186**：

- 新增 `MAX_SCRATCH_CAPTURES = 16 * 1024`：`styles()` 调用间保留的 scratch capture 容量上限，避免一次性全文高亮长期占住大缓冲
- 新增 `CompiledHighlightQuery`：编译期预 intern capture 名 + 每 pattern 元数据，同语言的 injection 层共享
- 移除多处 `highlight_query: Arc<Query>`、`TextProvider` / `ByteChunks`
- 引入 `SmallVec`、`AtomicU64`

`input_adapter.rs` **+124/−6**（性能口径，我们拿不到，但可作对照）：

- 新增 `FIRST_PARSE_TIMEOUT = 16ms`：首帧同步解析预算更大，"a file parsed within it is highlighted in the first drawn frame, with no flash of unhighlighted text"
- 新增 `parsed: Rc<Cell<bool>>` 追踪"是否完成过首次解析"（树是空占位树时 `tree()` 判断不出来）
- 删除 `PARSE_DEBOUNCE` 的 `background_executor().timer(PARSE_DEBOUNCE).await`

**公开 API 零 breaking**：`SyntaxHighlighter` 的 `pub fn` 在 0.12 与 0.13 逐一对应（`new(range,name)` / `new(lang)` / `is_empty` / `tree` / `edit_tree` / `language` / `text` / `update` / `styles`），只有行号位移。`ts_highlight.rs` 的调用不需要改。

→ 我们已经是 `SyntaxHighlighter` 的使用方，**升级即自动继承高亮内核的这轮重写**。这是当前"点击卡顿"最直接相关的一项。

### 6.2 inlay（0.13 新增）

`input/editor/lsp/inlay_hints.rs` 是 0.12→0.13 的**新增文件**（`gpui-base-0.12.0` 无此文件）。

- `pub trait InlayHintProvider { fn inlay_hints(&self, text, range, window, cx) -> Task<Result<Vec<InlayHint>>>; }`（`:31`）
- 挂在 `Lsp` 的公开字段 `pub inlay_hint_provider: Option<Rc<dyn InlayHintProvider>>`（`input/editor/lsp/mod.rs:56`）
- 绘制在 `input/base/element.rs:3315` 的 `M::inlay_hints(state)`，按 offset 切分文本行

`crates/editor/ui/src/body/inlay.rs` 头部注释写的是"vendor 0.10.0 的编辑内核没有 inlay 支持"——这个判断在 0.13.0 已经失效。

**未确认点（必须编译验证）**：provider 挂在 `Lsp` 上，而项目 SQL 走内置引擎（`LspPolicy::Builtin`）。需要确认内置模式下 `Lsp` 实例是否存在、provider 是否会被调度。这一点**不能靠读源码断言**，只能接线后跑起来看。

### 6.3 TextView 命中测试（0.13 新增）

`text/hit_test.rs` 是新增文件：`TextViewState::hit_testable(true)` + `source_offset_for_point(point)`。

用于 hover 卡片、属性注脚这类弹层——目前只能看，0.13 后可以点、可以跳。项目 hover 走 `TextView::markdown`（`crates/editor/ui/src/lib.rs:10` 注释），SQL hover 在 `crates/app/src/sql_supply.rs:49-52` 产出 `MarkupKind::Markdown`。启用 `hit_testable` 后弹层内的链接可点。

### 6.4 菜单 / tooltip 越界（0.13 新增）

`gpui-base/src/beyond_window.rs` 与 `gpui-component/src/beyond_window.rs` 均为**私有模块**（`mod beyond_window;`，`lib.rs:25` / `:8`），无 `pub` 导出 → 纯内部实现改进，我们不需要接线，升级即生效。

### 6.5 其它可用的新 API

| API | 位置（0.13） | 对我们 |
| --- | --- | --- |
| `DisplayMap::offset_to_display_row` / `display_row_column_to_offset` | `display_map.rs:517` / `:569`（`pub(crate)`→`pub`） | 装饰/inlay 定位不用自己算折行 |
| `InputBaseState::selections()` / `set_selections()` | `input/base/state.rs:3915` / `:3936` | 可替代 `collapse_cursors` 补丁（保留主选区、清其余），**待评估** |
| `line_number_width()` | `state.rs:827`（新增 pub getter） | 只读；我们的补丁是在渲染里加书签列宽，不能靠它撤 |
| `multi_sort` / `perform_multi_sort` / `frozen_rows` / `TableDelegate::th_bg` | `table/delegate.rs` / `table/state.rs` | 结果集多列排序、冻结行、表头底色；当前自建单列排序（`crates/result_panel/src/grid/view_rows.rs` 的 `sort_state() -> Option<(usize,bool)>`），可后续迁移 |
| `DialogId` + `close_dialog_by_id` | gpui-kit | 按 id 关对话框，旧写法只能靠闭包捕获 |

## 7. breaking 与项目内工作量

| # | breaking | 项目内引用数 | 改造方式 |
| --- | --- | --- | --- |
| 1 | `open_window` 返回 `Task<Result<(AnyWindowHandle, Entity<V>)>>` | **32** | `.await` 或 `.detach_and_log_err(cx)` |
| 2 | `open_dialog` / `open_alert_dialog` 返回 `DialogId` | **120** / **36** | 闭包末尾补 `;`（返回表达式变语句） |
| 3 | tree-sitter 0.26→0.27：`LanguageConfig::new` / `language` / `LanguageParserFactory` | **0** / **0** | 无 |
| 4 | `TextMark.script`、`BlockNode::Root.align/indent` 新增字段 | **0** / **0** | 无 |

`open_sheet` 1 处（返回类型未变，但同批 dialog 改动需回归）。

计数方式：对 `crates/` 全部 `.rs` 逐 pattern 计数，非估算。

`TextMark` / `BlockNode` 虽引用数为 0，但**不是没用**：它们是 `TextView` 的文档树与行内标记类型，我们通过 `TextView::markdown`（editor hover）与 `ObjectOverview.note`（属性注脚）间接依赖。0.13 新增的 `script`（上下标）与 Root 的 `align/indent` 属 Markdown 渲染增强，对我们只有弹层内容受益，不需要主动改造。

## 8. 验证计划与当前状态

| 阶段 | 内容 | 状态 |
| --- | --- | --- |
| P0 | 补丁清点：`vendor/` vs 官方 0.12.0 文件级 diff | **完成**（§3） |
| P1 | 吸收判定：每个补丁符号在 0.13.0 全树计数 + 定义处可见性人工确认 | **完成**（§4、§5） |
| P2 | 基线对齐：`vendor/` 替换为 0.13.0 官方源码，逐文件重打补丁 | **完成**：27 文件三方合并，4 文件 8 处冲突手工解决；补丁面收敛到 23 个文件（详见升级报告 §3、§4） |
| P3 | 编译：`cargo check --workspace` → 修 `open_window` / dialog 返回 | **完成**：实测 `open_window` 受影响 **13 个文件**（非预估 32 处），dialog 返回零报错；`check --workspace` 与 `check --workspace --all-targets` 均 0 warning / 0 error |
| P4 | 测试：全量 `cargo test --workspace -j 1`，对齐基线 **312 块 / 6268 passed / 0 failed / 42 ignored** | **通过**：**324 块 / 6528 passed / 0 failed / 44 ignored**（exit 0）；块与用例增量来自 main 上 0.2.19 之后新增的测试。测试期另修了两处存量失败（toolbar `v2:`→`v3:`、ui_guard 注释误命中），见升级报告 §6.2 |
| P5 | clippy：`cargo clippy --workspace --all-targets -j 2`，0 warning / 0 error | **完成（带存量债）**：exit 0；7 处存量 warning 位于 3 个未改动文件（升级报告 §6.1） |
| P6 | 目视：启动、UI 巡视、高 DPI、任务栏图标；重点看分隔线（`menu_item` 补丁已还原官方 `presentational()`） | 待用户 |
| P7 | 记录：升级报告 `gpui-kit-0.13.0-upgrade-report.md`（替换、冲突、编译期必修项） | **完成** |

编译期已知风险（来自 0.12 升级的经验，0.13 需重新确认）：

- `A11yDisabledExt` 重复导出
- `fold_candidates` 重复定义（我们补丁与上游同名字段）
- gutter 两个方法要搬进 `TextElement<M, R>`
- `menu_item` 的 `div` 与 `.into_any_element()`
- `settings` 的 `selected_index`
- 三个私有 getter 补回（`is_soft_wrap` / `is_auto_close` / `is_smart_indent` —— 0.13.0 的 `mode.rs:109/135/145` 只有 `pub(crate)` / `pub(super)` 版本，没有 `InputBaseState` 的 pub 转发）

## 9. 判断与建议

1. **补丁不需要为"0.13 吸收了"而删**——除 §4 那 5 处。上游这轮没有回补我们的任何功能补丁。
2. **真正该做的是把 §5 的三处重复实现收回来**（gutter 书签列、语法着色适配器、SQL grammar），但**单独排期**，不要混进升级验证。混做的代价是出问题时分不清是升级引入的还是重构引入的。
3. **升级的主要收益按确定性排序**：高亮内核重写（确定，自动继承）> 菜单越界（确定，自动继承）> TextView 命中测试（确定，需一行 `hit_testable`）> inlay（不确定，依赖 `Lsp` 在内置模式下是否被调度）> 结果集多列排序/冻结行（确定有 API，但迁移是独立工作量）。
4. **`open_window` 是唯一成规模的机械工作量**：实测受影响 13 个文件（不是预估的 32 处），dialog 返回类型变化在本项目零报错。详见升级报告 §5。

> 实施结果（2026-12-13）：P2 合并实测共 4 文件 8 处冲突；`sidebar/menu.rs` 的 `key` 补丁确认为上游 `id()` 等价吸收并删除；`menu_item.rs` 整文件还原官方版（`separator` 字段全树零调用点）。补丁面 27 → 23 文件。详见 [`gpui-kit-0.13.0-upgrade-report.md`](./gpui-kit-0.13.0-upgrade-report.md)。