# 结果集六个弹层迁移 `open_dialog` 任务书

- 状态：**已完成**（第 1、3、4、5、6、7、8 刀全部落地，第 2 刀的「让路」随刀 1 同批落地，见 §4 与 §3.1 决策记录）。六层（取全部确认 / 自动刷新配置 / 跳转到列 / 复制列名选项 / 筛选设置 / SQL 全文本）已全部改挂窗口级 `Dialog`，`panel/dialog.rs` 的 `.absolute()` 归零、面板内不再有浮层挂载点
- 归属：`core-packages-2026-12-01-upgrade-assessment.md` §5.9「结果集非表格区」六个弹层（**R2**）、§5.10 表一第一行 / 表二第一行
- 口径：**功能与交互对齐 DBeaver，视觉走 RdataStation 自研**（`result-panel-visual-spec.md` §0）；第一铁律「能用原生能力就直接用」
- 关联：`result-panel-visual-spec.md`、`result-panel.md` §9.68（自动刷新三处有意差异）

## 1. 现状取证

六个弹层都是**面板内模态浮层**：`.absolute().inset_0()` 铺 `theme.colors.overlay` 作背板，内嵌一张手写卡片（`rounded_md` + `border_1` + `bg(background)` + `overflow_hidden`），整体作为 `ResultPanel` 渲染树的一部分绘制。

| # | 弹层 | 函数（`panel/dialog.rs`） | 开关字段（`panel/data.rs`） | 出口方法（`panel/events.rs`） | 卡片宽 |
|---|---|---|---|---|---|
| 1 | SQL 预览 | `render_sql_dialog` :25 | `sql_dialog_open` :237 | `close_sql_dialog` | 680px |
| 2 | 跳转到列 | `render_goto_column` :152 | `goto_column_open` :269 | `close_goto_column` | `RESULT_GOTO_COLUMN_WIDTH` 24rem |
| 3 | 取全部确认 | `render_fetch_all_confirm` :286 | `fetch_all_confirm_open` :262 | `close_fetch_all_confirm` | `RESULT_FETCH_ALL_CONFIRM_WIDTH` 28rem |
| 4 | 自动刷新配置 | `render_auto_refresh_config` :435 | `auto_refresh_dialog_open` :477 | `close_auto_refresh_config` | 420px |
| 5 | 复制列名选项 | `render_copy_names_options` :665 | `copy_names_dialog: Option<CopyNamesDialog>` :489 | `close_copy_names_options` | 420px |
| 6 | 筛选设置 | `render_filter_settings` :877 | `filter_settings_open` :655 | `close_filter_settings` | `RESULT_FILTER_SETTINGS_WIDTH` 35rem |

交互现状（逐项实测于代码，不是推断）：

| 交互 | 现状 | 证据 |
|---|---|---|
| `ESC` 收起 | 面板级 keystroke interceptor 统一收口（不依赖焦点），一次 `ESC` 收最上层一个，关完把焦点交回呈现焦点目标 | `panel/lifecycle.rs:291-315`、`panel/events.rs:1702-1722` |
| 背板点击关闭 | **无**（六处背板都没有点击处理，点背板等于点空白） | `panel/dialog.rs` 全文无 `on_mouse_down` / 背板 `on_click` |
| 初始焦点 | 有输入框的三层（跳列 / 自动刷新 / 复制列名 / 筛选设置）在开启时 `focus(window)` 交给 `InputState`；SQL 预览与取全部确认不移交焦点 | `panel/events.rs:170`、`:193`、`:1504`、`:1679` |
| 焦点陷阱 | **无**：卡片内没有把 Tab 限制在卡片内，焦点可落到被背板遮住的面板控件 | 同上，无 trap 代码 |
| 叠放 | 字段独立，允许并存；`dismiss_overlay` 按叠放次序逐个判，不假设互斥 | `panel/events.rs:1694-1695` |
| 覆盖范围 | 只覆盖结果集面板自身边界（`inset_0` 相对面板根），越不出面板 | 六处卡片都在面板渲染树内 |
| 测试抓手 | 每层都有 `debug_selector`（`editor-result-sql-dialog` / `...-goto-column` / `...-fetch-all-confirm` / `...-auto-refresh-config-card` / `...-copy-names-*` / `...-filter-settings`），用例靠 `visible()` / `debug_bounds()` 断言 | `panel/tests.rs:927`、`:1120-1172`、`:5798-5883`、`:6615-6667`、`:7464-7502` |

## 2. 目标机制（组件能力面，已核源码）

| 能力 | 公开面 | 关键约束 |
|---|---|---|
| `WindowExt::open_dialog(cx, build)` | `window_ext.rs:75`（`impl WindowExt for Window :144`） | 需要 `&mut Window` + `&mut App`：**只能在事件处理器里开**，渲染期不能开。builder 会在 dialog 层重建时**再次执行**，所以里面只能读实时状态，不能捕获快照 |
| `Dialog` | `dialog/dialog.rs`：`title` `:405`、`content` `:396`、`footer` `:424`、`w` `:508`、`max_w` `:522`、`overlay` `:528`、`overlay_closable` `:536`、`keyboard` `:542`、`entrance` `:552`、`close_button` `:485`、`on_close` `:454` | `close_on_escape` 与 `close_on_backdrop_press` 由 `keyboard` / `overlay_closable` 派生（`dialog.rs:740-741`）；层根 `occlude()`（`:728`），整窗遮罩 |
| `WindowExt::open_alert_dialog` | `window_ext.rs:101` | 确认型（取全部确认）的现成形态：`AlertDialog` + `AlertVariant` |
| `WindowExt::has_active_dialog` | `window_ext.rs:109` | 用来给面板的 `ESC` interceptor 让路（见 §4 第 2 刀） |
| `WindowExt::close_dialog` / `close_all_dialogs` | `:112` / `:115` | 关闭出口 |

已经存在的同源先例：`crates/workbench/src/components/dialog_helpers.rs`（footer 统一）。迁移后的 footer 应复用它，而不是各自再拼一遍按钮。

## 3. 必须拍板的 5 条（拍板前不动代码）

> **第 1 刀落地时采取的口径**（用户只给了「继续」，未逐条答复，故按**最小改动 / 保现状**取值；
> 每条都是一行可逆的开关，改起来只需改 `open_fetch_all_confirm_dialog` 里对应那一句）：

| # | 落取值 | 理由 | 反转方式 |
|---|---|---|---|
| 1 覆盖范围 | 整窗（组件默认） | `open_dialog` 只能整窗，面板内模态不是组件选项；与 DBeaver 窗口级对话框观感一致 | 无（除非放弃迁移） |
| 2 背板点击 | `.overlay_closable(false)` | 保现状：确认层误点背板会丢确认，代价偏高 | 改 `true` |
| 3 `ESC` 归属 | **层**权威（`Dialog` 的 `keyboard(true)`），面板 interceptor 见 `has_active_dialog` 即让路 | 组件已提供关闭语义，重复收口会双触发；标志仍由 `on_close` 回收，状态不双源 | —— |
| 4 初始焦点 | 本层无输入源，交给 `Dialog` 自身的焦点陷阱与首焦点 | 与迁移前一致（原来也不移交焦点） | 有输入框的第 3/4/5/6 刀再按「开框前建实体」沿用原焦点 |
| 5 宽度 | 保原值 448px（组件 `DialogProps::width` 默认即 448px，与原 `28rem × 16` 同值） | 视觉等值 | `.w(px(..))` 显式写 |

**第 5 刀（复制列名选项）**宽度 420px → `ui::RESULT_COPY_NAMES_WIDTH`；**第 6 刀（筛选设置）**宽度 560px → `ui::RESULT_FILTER_SETTINGS_WIDTH`；
**第 7 刀（SQL 全文本）**宽度 680px → `ui::RESULT_SQL_DIALOG_WIDTH`（42.5rem；只读长文要比别的层宽一档）。

**第 3 刀（自动刷新配置）同口径落取值**：宽度保原值 `w(px(420.))`（原卡片宽，与组件默认 448 不同，故显式写）；
背板不可关（间隔输入有未提交值，误点背板就丢）；`ESC` 归层；焦点由面板主动交给已存在的 `InputState`（不是等组件首焦点）。

1. **覆盖范围**：面板内（现状）还是整窗模态（`open_dialog` 的默认效果）。整窗模态会顺带盖住左侧导航 / 顶部工具栏，观感与 DBeaver 的窗口级对话框一致，但会改变现有「浮层只遮结果集」的体验。
2. **背板点击**：`overlay_closable(true)` 允许点背板关闭（DBeaver 多数对话框可），还是保持现状（只能 ✕ / 取消 / `ESC`）。允许关闭时，「复制列名选项」这类有未提交输入（`copy_names_dialog` 缓存的样式）的层要不要弹二次确认。
3. **`ESC` 归属**：迁完后 `ESC` 由 `Dialog`（`keyboard(true)`）收，面板 `dismiss_overlay` 必须让路，否则一次 `ESC` 会同时触发两套关闭。让路的判据用 `window.has_active_dialog(cx)` 还是面板自己的开关字段，需要定一个**唯一权威来源**（现状是开关字段，迁完后 dialog 层会成为第二个状态源）。
4. **初始焦点**：四层现在把焦点交给 `InputState`。迁到 dialog 后沿用（在 builder 里首帧 `focus`，参照 `window_ext.rs:58-74` 的示例写法），还是交给 dialog 自己的首个可聚焦控件。
5. **宽度与位置**：现在卡片宽 680 / 420 / 384 / 448 / 560px、居中。`Dialog::w()` 的单位是 `Pixels`，迁过去要不要保住原宽（保住 = 视觉等值；不保 = 吃 `Dialog` 的默认宽度与内距）。

### 3.1 第 1 刀实测到的视觉缺口（组件侧限制，不是漏做）

| 缺口 | 事实 | 影响 |
|---|---|---|
| 背板不压暗 | `DialogProps::overlay_visible` 默认 `false`，遮罩只在 `overlay_visible` 为真时 `bg(overlay_color)`（`dialog/dialog.rs:749-751`）；该字段 `pub(crate)`，**没有公开 setter**（公开面只有 `overlay(bool)`） | 迁移前是 `bg(theme.colors.overlay)` 压暗，现在是「拦输入但不上色」。观感差异明确存在 |
| 内距 | 层根 `paddings = Edges::all(px(16.))`（`dialog/dialog.rs:697`），由 `pl/pr` 传给 header / body / footer | 原卡片自带 12px 内距，现为 16px |
| 位置 | `centered` 默认 `false`，纵向按 `viewport.height / 10.`（`:675`） | 原来是正居中，现在偏上 10% |
| ✕ 归属 | 组件自带 ✕ 走 base 的 `Cancel`（`gpui-base/src/dialog.rs:581-594` → `on_close` → 再 `request_close`） | 与自绘 ✕ 行为等价，区别是我们不再需要自己接一支按钮 |

处置：这三条要「压暗 / 正居中 / 12px 内距」需要么给 vendor `Dialog` 补公开 setter（登记为 R2 待上游开口子），要么接受组件默认。**未在本次擅自改 vendor**。

## 4. 迁移顺序（一刀一 commit）

前置：先加一条「dialog 开着时面板 `ESC` 让路」的断言，再动第一个弹层，保证两套 `ESC` 不会双触发。

| 刀 | 内容 | 验收 | 状态 |
|---|---|---|---|
| 0 | 台账 / 本文档定稿（含 §3 决策记录） | 文档提交，无代码改动 | ✅ |
| 1 | **样板：取全部确认 → `Dialog`**（最小、只有确定/取消，无输入框） | `cargo check` + 单测；`editor-result-fetch-all-confirm*` 断言迁移到新渲染入口后仍绿 | ✅ 见下 |
| 2 | `ESC` 让路：interceptor 里 `has_active_dialog` → `return` 不 `stop_propagation`；`dismiss_overlay` 对已迁层不再处理 | 一条「dialog 开着按 `ESC` 只关一次」的用例 | ✅ 让路已落地（与刀 1 同批，否则必双触发）；「只关一次」的按键用例**待补**（headless 下按键到 dialog 层需另起窗口，见 §5 注） |
| 3 | 自动刷新配置（有 `InputState` + 勾选，验证「开前建实体」的写法） | 同上 + 焦点落在输入框 | ✅ 见 §4.2（3 条口径）：`cargo check`（result-panel + app）通过；单测 543 全绿（补了焦点断言）；`preview` 示例另有一处**与本刀无关的既有编译错**（见 §4.2 尾注） |
| 4 | 跳转到列（有校验与错误行，验证 builder 重建时读实时状态） | 同上 + 反例：非法列名报错行仍上屏 | ✅ 见 §4.3：`cargo check`（result-panel）通过；单测 543 全绿（失败不关层 + 成功收层的断言都在）；同时发现**键位入口断链**（见 §4.3 尾注） |
| 5 | 复制列名选项（有 `copy_names_dialog` 缓存 + `unescape` 语义，验证关闭时清理缓存） | 同上 + 「取消不写剪贴板」用例保留 | ✅ 见 §4.4：`cargo check`（result-panel + app）通过；单测 543 全绿（「打开不写剪贴板」「取消不写剪贴板」「确定按对话框分隔符拼」三条断言都在） |
| 6 | 筛选设置（最大一层，含 TabBar 页签与列约束表） | 同上 + 页签切换与列约束几何断言迁移 | ✅ 见 §4.5：`cargo check`（result-panel + app）通过；单测 543 全绿（开关 / 应用两条用例 + 列序几何断言全部保留，`-card` 断言改由窗口层承载仍绿） |
| 7 | SQL 预览（`Textarea` 只读长文 + 复制按钮） | 同上 + 空态/长文滚动 | ✅ 见 §4.6：`cargo check`（result-panel + app）通过；单测 543 全绿（开关 / 关层 / 空态断言保留）；`rds-ui-guard` 5 绿 |
| 8 | 收口：删六个 hand-rolled 背板与卡片壳、`dialog.rs` 顶部过期的「kit Div 无 on_click」注释（`:38`）、`ui.rs` 里只为卡片宽服务的常量复核 | `cargo check` + 全量 543 基线 | ✅ 见 §4.7：`cargo check` exit 0；单测 543 全绿；`rds-ui-guard` 5 绿。六层壳已随各刀逐个删净（刀 8 只余注释与常量清理） |

### 4.1 第 1 刀落地明细

- `panel/dialog.rs`：`render_fetch_all_confirm(&self, cx: &App) -> AnyElement` → `open_fetch_all_confirm_dialog(&self, window: &mut Window, cx: &mut Context<Self>)`。`&mut Context<Self>` 能直接当 `&mut App` 传给 `window.open_dialog`（gpui-pre 0.3.12 的 `Context` 实现了 `DerefMut<Target = App>`，`app/context.rs:25-37`）。
- `panel/events.rs`：`open_fetch_all_confirm` / `close_fetch_all_confirm` 补 `&mut Window`；关闭时先收标志再 `window.close_dialog(cx)`（`has_active_dialog` 守卫），`on_close` 负责回收标志（✕ / `ESC` 走 base 的 `Cancel` 时会先 `request_close` 再 `on_close`）。
- `panel/render.rs`：删掉面板内挂载点（原 `:1790-1793`）。
- `panel/lifecycle.rs`：`ESC` interceptor 在 `has_active_dialog` 时 `return`（让路）。
- `crates/app/src/editor_result_actions.rs`：`CloseFetchAllConfirm` 派发改传 `window`。
- `panel/tests.rs`：`fetch_all_confirm_renders_only_while_open` 补 `has_active_dialog` 断言（开 → 真、关 → 假），按钮/正文选择器保留原名。
- 验证：`cargo check -p rds-result-panel --lib` 通过；`cargo check -p rds-app --lib` 通过；单测 **543 passed / 0 failed**（与迁移前同数，基线条数不变）。

### 4.2 第 3 刀落地明细（自动刷新配置）

- `panel/dialog.rs`：`render_auto_refresh_config(&self, cx: &App) -> AnyElement` → `open_auto_refresh_config_dialog(&self, window: &mut Window, cx: &mut Context<Self>)`（原 `:417-644` 整段替换）。宽度**保原值 `w(px(420.))`**（组件默认 448px）；`.overlay_closable(false)`（口径同刀 1，防误点背板丢未保存的间隔）。
- 三条口径（沿用刀 1 的「最小改动 / 保现状」，都是单行可逆开关）：
  1. **开前建实体**：`InputState` 在面板构造期就存在（`data.rs:486`），本刀只是「开层后再 `focus`」，不在 builder 里建实体——builder 是 `Fn` 每帧重跑，建实体会每帧新建一个 Input；
  2. **勾选「点即写」不变**：`Checkbox` 的 `on_click` 照旧入队 `SetAutoRefreshStopOnError`，不攒到「确定」；
  3. **✕ 交组件**：原自绘 ✕ 的按钮 id 与 `close_queue2` 随迁移删除，只留「取消 / 确定」两钮；取消钮复用 `close_queue` 入队 `CloseAutoRefreshConfig`。
- `panel/events.rs`：`open_auto_refresh_config` 顺序改为「回填 → 置标志 → 开层 → 交焦点」；`close_auto_refresh_config(window, cx)` 与 `apply_auto_refresh_settings(window, cx)` 都先收标志再 `close_dialog`（`has_active_dialog` 守卫）；`dismiss_overlay` 的 auto_refresh 分支传 `window`。
- `panel/render.rs`：删掉 auto_refresh 的面板内挂载点（原 `:1796-1799`）。
- `crates/app/src/editor_result_actions.rs` / `editor_result_view.rs`、`examples/preview.rs`：4 处派发/示例补 `window`。
- `panel/tests.rs`：两条 auto refresh 用例改调用签名；`auto_refresh_config_dialog_applies_interval_and_enables` 补**焦点断言**（`Focusable::focus_handle(&self, cx).is_focused(window)`——`InputBaseState` 上没有零参 `focus_handle()`，见 `gpui-pre/src/window.rs:713`）。
- 坑（本刀实测）：**一个元素只能挂一个 `debug_selector`**（后写覆盖前写，`gpui-pre/src/elements/div.rs:909` 是 `= Some(f())`），一开始在同一个 `div` 上同时挂 `-card` 与 `-settings`，导致 `-card` 查不到、用例红；收口为只留 `-card`。
- 验证：`cargo check -p rds-result-panel --lib` exit 0（无新 warning）；`cargo check -p rds-app --lib` exit 0；单测 **543 passed / 0 failed**。
- 尾注（**与本刀无关的既有问题**）：`cargo check -p rds-result-panel --examples` 报 `preview.rs:198 missing field actual_rows in initializer of ResultToolbar`——该字段由 `0bfe5491`（feat(app): 结果区「统计行数」接通）加入 `ResultToolbar`，当时没同步示例；不在本刀范围，未擅自改。

### 4.3 第 4 刀落地明细（跳转到列）

- `panel/dialog.rs`：`render_goto_column(&self, cx: &App) -> AnyElement` → `open_goto_column_dialog(&self, window, cx)`（原 `:138-271` 整段替换）。宽度保原值 384px（`RESULT_GOTO_COLUMN_WIDTH * 16.0`）。
- 与前几刀不同的一处：本层的关闭路径要**回焦点到网格**。做法：
  - `close_goto_column` / `submit_goto_column` 先收标志再 `close_dialog`，随后各自 `window.focus(grid)`；
  - ✕ / `ESC` 走组件 `on_close`（不经过面板方法），所以 `on_close` 里**也**清标志 + 回焦点，
    仅当标志还是 `true` 时执行（避免与面板出口重复聚焦）。
  - 理由：焦点若不还回网格，`✕` 之后网格键位全部失效（第 70 批 `row_jump_focus` 同一条坑）。
- builder 每帧读实时状态：`goto_column_error`（错误行随提交结果变）与 `columns().len()`（列数行）。
- 测试：两条跳列用例补 `has_active_dialog`，遮罩选择器改名断 `-card`；其余语义不变。
- 尾注（**既有问题，未擅自修**）：`ctrl-shift-g` 的 action `GotoColumn` 有绑定（`editor_keys.rs:125`）但
  全仓没有处理器消费——文档里记的 `EditorHostPanel::on_goto_column`（`exec/edit_cmds.rs`）文件已不存在，
  `ResultRequest` 里也没有 `AskGotoColumn` 变体。结论：**跳转到列当前只有测试能打开**（`open_goto_column`
  在用例之外 0 调用点）。修法属行为改动（接 action 或补请求变体），留给用户决定。

### 4.4 第 5 刀落地明细（复制列名选项）

- `panel/dialog.rs`：`render_copy_names_options(&self, cx: &App) -> AnyElement` → `open_copy_names_options_dialog(&self, window, cx)`
  （原 `:634-790` 整段替换，157 行 → 154 行）。宽度保原值 420px，提到 `ui::RESULT_COPY_NAMES_WIDTH`（26.25rem，写作 `px(RESULT_COPY_NAMES_WIDTH * 16.0)`，与跳列同口径——裸 `px(420.)` 会触 `rds-ui-guard` 的硬编码 px 守卫）；`.overlay_closable(false)`
  （口径同刀 1/3：本层三行输入框是「未保存的编辑」，误点背板丢内容比误触关层更贵）。
- 内容与自绘卡片逐项对应：
  - 标题取 `crate::copy_names::COPY_NAMES_OPTIONS_TITLE`（文案常量，不在本层硬编码）；
  - 正文 `div().v_flex().gap_2().debug_selector("...-card")` 里串三次 `read.render_copy_names_row(...)`
    （`read = panel.read(cx)`，`render_copy_names_row` 辅助函数**原样保留**：label + `Input` + 候选下拉）；
  - 热键提示行 `COPY_NAMES_HOTKEY_HINT`；
  - 页脚行**不是 `DialogFooter`**：左侧要放「将复制 N 个列名（分隔符 X）」预览串，而 `DialogFooter` 是
    `h_flex().justify_flex_end()` 纯右对齐（`dialog/footer.rs`）。做法：页脚仍 `h_flex().justify_between()`，
    左侧 `-preview`、右侧「取消 `-cancel` / 确定 `-apply`」两钮 → 挂在 `.footer(...)` 之外、正文末尾。
- **预览串每帧重算**：builder 是 `Fn` 每帧重跑，正好读第一行（列分隔符）输入框的**当前显示串**再
  `unescape`，所以改分隔符时预览跟着变，不需要额外事件。数量取缓存里的 `names.len()`。
- 缓存语义不变：`copy_names_dialog: Option<CopyNamesDialog>` 仍是唯一真值来源，只做「层是否开」的投影；
  组件 `on_close` 里 `copy_names_dialog.take()` 收缓存（✕ / `ESC` 两条组件路径都会走到）。
- `panel/events.rs`：
  - `copy_names_for` 多列分支：`fill_copy_names_inputs` → 置缓存 → `open_copy_names_options_dialog(window, cx)` → `Ok(Options(n))`；
  - `apply_copy_names_options(window, cx)`：`take()` 缓存 → 逐字段 `unescape` 写 settings → 拼文本写剪贴板 →
    存 `copy_names_settings` → `has_active_dialog` 守卫下 `close_dialog`；
  - `close_copy_names_options(window, cx)`：`take()` 成功才关层（缓存已空说明层已关，直接返回）；
  - `dismiss_overlay` 的 copy_names 分支改传 `window`（面板 `ESC` 路径，与组件 `ESC` 互为兜底，
    实际先到达的是组件那条——interceptor 已让路）。
- `panel/render.rs`：删掉 `copy_names_dialog.is_some().then(|| self.render_copy_names_options(cx))` 挂载点
  （原 `:1796-1803`），注释改为说明「挂载已迁窗口层、字段只是缓存标志」。
- 派发点补 `window`：`crates/app/src/editor_result_actions.rs`、`editor_result_view.rs`、`examples/preview.rs` 各 2 处（共 6 处）。
- `panel/tests.rs`：3 处调用改签名（`apply` 两处、`close` 一处，闭包参数由 `|_w, app|` 改 `|window, app|`）；
  **断言语义一个字没改**——「打开对话框本身不写剪贴板」「取消不写剪贴板且不改记忆样式」
  「输入框显示串 `\t` 经 `unescape` 还原后按对话框分隔符拼」全部保留。
- 验证：`cargo check -p rds-result-panel --lib` exit 0（无新 warning）；`cargo check -p rds-app --lib` exit 0；
  单测 **543 passed / 0 failed**（与刀 4 同数）。

- 守卫：`cargo test -p rds-ui-guard -j 1` **5 passed**（本刀一度把 `panel/dialog.rs` 的裸 `px` 计数从 5 顶到 7，提常量后回落）——以后改 `dialog.rs` 宽度一律走 `ui.rs` 常量。

### 4.5 第 6 刀落地明细（筛选设置）

- `panel/dialog.rs`：`render_filter_settings(&self, cx: &App)` → `open_filter_settings_dialog(&self, window, cx)`
  （原 `:845-1019` 整段替换，175 行 → 180 行）。宽度保原值 560px（`RESULT_FILTER_SETTINGS_WIDTH × 16.0`）；
  `.overlay_closable(false)`（口径同前几刀：本层有排序草稿，误点背板丢内容更贵）。
- **内距归零一处**：组件内容区是 `paddings = Edges::all(16px)`（`dialog/dialog.rs:697`），原卡片边缘是 12px。
  为免「16 + 12 = 28px」的双内距，正文三块（页签条 / 两个页 / 页脚）的 `px_3` 全部去掉、垂直 `pt_2`/`pt_3` 保留，
  视觉改为统一的 16px 内距（原 12px，差 4px，记入 §3.1 视觉缺口）。
- 结构照搬：标题取 `tr("筛选设置")`；`TabBar::segmented` 两页签（列约束 / 自定义条件，点击仍发
  `SetFilterSettingsTab`）；页内容走原来的 `render_filter_settings_columns` / `render_filter_settings_custom`
  （函数体只去掉 `px_3`，逻辑一字未动）；页脚仍自排 `justify_between`（左提示 + 取消 / 应用），
  不用 `DialogFooter`（纯右对齐放不下左侧提示）。
- 自绘 ✕ 与 `CloseFilterSettings` 走按钮的那条路径删除：关闭统一走组件 ✕ / `ESC` / 取消钮 / 应用。
  `on_close` 里回收 `filter_settings_open`（仅当标志仍为真，避免与面板出口重复 notify）。
- `panel/events.rs`：`open_filter_settings` 在「回填 → 交焦点 → 置标志」之后调 `open_filter_settings_dialog`；
  `close_filter_settings(window, cx)` 与 `apply_filter_settings(window, cx)` 先收标志再 `has_active_dialog` 守卫下
  `close_dialog`（应用路径同时入队 `ApplyFilterSettings`，语义不变）；`dismiss_overlay` 分支补 `window`。
- `panel/render.rs`：删面板内挂载点（原 `:1784-1787`），`render.rs:657` 注释改指新入口。
- 派发点补 `window`：`crates/app/src/editor_result_actions.rs` 两处；`panel/tests.rs` 两处（闭包参数 `_window` → `window`）。
- 测试语义未改：列序几何断言（`pos < vis < pin < criteria`）与「开关 / 应用只入一条请求」全部保留；
  `-card` 断言现在由窗口层承载（`panel_harness` 的 `Root` 会画 dialog 层，见 §5 实测补充）。
- 验证：`cargo check -p rds-result-panel --lib` exit 0（本 crate 无新 warning；`rds-driver` 那条既有 warning 照旧）；
  `cargo check -p rds-app --lib` exit 0；单测 **543 passed / 0 failed**。


### 4.6 第 7 刀落地明细（SQL 全文本 / 生成 DDL 共用一层）

- `panel/dialog.rs`：`render_sql_dialog(&self, cx: &App) -> AnyElement` → `open_sql_preview_dialog(&self, window, cx)`
  （原 `:25-136` 整段替换，112 行 → 97 行）。这是**六层里最后一处 `.absolute()` 遮罩**，替换后 `panel/dialog.rs` 的 `.absolute()` 计数为 **0**（`div()` 73 → 70）。
- 宽度保原值 680px，提 `ui::RESULT_SQL_DIALOG_WIDTH`（42.5rem，写作 `px(... * 16.0)`——裸 `px(680.)` 会顶破 `rds-ui-guard` 的裸 px 计数上限 5）。
  `.overlay_closable(false)`（口径同前几刀）。正文只读 `Textarea` 仍 `h(px(360.))`（原值），超长内容交给层的正文区滚动（`dialog/dialog.rs:829-837` 自带 `overflow_y_scrollbar`）。
- **标题带副行的写法**：原卡片是「标题行 + 来源行」两行。组件 `.title(elem)` 内部塞进 `DialogTitle::new()`（`dialog/dialog.rs:809-816`，容器 `text_base().font_semibold().line_height(1.25)`），
  所以标题元素传一个 `v_flex().gap_1()`：首行 `text_sm()` 覆盖容器字号，次行来源（`来自血缘 · 连接`）用 `text_xs().text_color(muted_foreground).text_ellipsis().overflow_hidden()`。
  来源行选择器仍叫 `editor-result-sql-dialog-lineage`（用例按 id 找）。没有来源（`toolbar.lineage` 为空）时整行缺席，不编文案。
- **一处选择器改名**：原外层遮罩 `editor-result-sql-dialog` 不再存在，正文卡片改由 `editor-result-sql-dialog-card` 承担（用例从断遮罩改断卡片 + `has_active_dialog`，语义等价：开→真、关→假）。
- `panel/events.rs`：
  - `open_sql_dialog` 在「置标志 → 标题恢复 `None`」之后调 `open_sql_preview_dialog(window, cx)`；
  - `open_ddl_dialog` 同理（复用同一层，只是把 `sql_dialog_title` 换成生成 DDL 的文案）；
  - `close_sql_dialog(window, cx)`：**先收标志再 `has_active_dialog` 守卫下 `close_dialog`**；标志已假时直接返回（避免和组件 `on_close` 那条重复 notify）；
  - `dismiss_overlay` 的 sql 分支改传 `window`。
- 关闭三条路径：组件 ✕ / 组件 `ESC`（都走 `on_close`，里面清 `sql_dialog_open` + `sql_dialog_title`）、面板出口（`close_sql_dialog`）。本层**没有**焦点要还回网格（打开前后焦点都在网格/工具栏，没有输入控件可聚焦）。
- `panel/render.rs`：删掉最后一个面板内挂载点（`self.sql_dialog_open.then(|| self.render_sql_dialog(cx))`），注释改为「已改挂窗口级 `Dialog`」。
- 派发点补 `window`：`crates/app/src/editor_result_actions.rs` 的 `CloseSqlDialog` 一处；`panel/tests.rs` 两处（`close_sql_dialog` 调用）。
- 验证：`cargo check -p rds-result-panel --lib` exit 0（`rds-driver` 那条既有 warning 照旧）；`cargo check -p rds-app --lib` exit 0；
  单测 **543 passed / 0 failed**；`cargo test -p rds-ui-guard` **5 passed**（裸 px 计数未涨）。
### 4.7 第 8 刀落地明细（收口）

- **壳已随各刀逐个删净**：六个自绘背板 / 卡片不是攒到最后一次删的，而是每刀随迁移一起消失（刀 1 :286-293、刀 3 :417-644、刀 4 :138-271、刀 5 :634-790、刀 6 :845-1019、刀 7 :25-136）。
  收口时实测：`panel/dialog.rs` 的 `.absolute()` = **0**、`inset_0()` = 0；全 crate 剩余的 `.absolute()` 只有三处正当用途——
  `cell.rs:563`（单元格编辑覆盖层）、`header.rs:109`（焦点列四边框）、`render.rs:1998`（列头内查找条），都与弹层无关。
- **过期注释**：`dialog.rs` 顶部模块文档原写「SQL 预览弹出层（等效浮层 + kit Textarea）」，改为
  「结果集六个浮层全部走窗口级 `Dialog`（`WindowExt::open_dialog`）」。台账里记的 `:38`「kit Div 无 on_click」那条在
  迁移过程中已随整段删除（该注释所在的卡片壳在刀 1/4 就没了），本轮核到行号已空。
- **只服务卡片宽的常量**：删掉 `ui::RESULT_FETCH_ALL_CONFIRM_WIDTH`（28rem = 448px）——刀 1 之后该层直接用组件默认宽度，
  全仓已无引用（唯一提及是 `dialog.rs` 一条解释性注释，同步改写）。其余四个宽度常量都在用：
  `RESULT_FILTER_SETTINGS_WIDTH`（560）→ 刀 6、`RESULT_GOTO_COLUMN_WIDTH`（384）→ 刀 4、
  `RESULT_COPY_NAMES_WIDTH`（420）→ 刀 5、`RESULT_SQL_DIALOG_WIDTH`（680）→ 刀 7。
- 验证：`cargo check -p rds-result-panel --lib` exit 0（本 crate 无新 warning）；单测 **543 passed / 0 failed**；`rds-ui-guard` **5 passed**。

## 5. 测试影响（迁移前必须核到的点）

现在用例是在**面板渲染树**里找 selector。dialog 层属于 `Root`，面板单测若只画面板实体，selector 会查不到。迁移时每个弹层都要先确认用例的绘制入口：

- `panel/tests.rs:927-1172`：SQL 预览 / 取全部确认的 `visible()` 断言；
- `panel/tests.rs:5798-5883`：筛选设置列约束的几何断言（4 个 `debug_bounds`）；
- `panel/tests.rs:6615-6667`：跳转到列的开关与错误行；
- `panel/tests.rs:7464-7502`：自动刷新卡片；
- `panel/tests.rs:7602` 起：复制列名 `escape_display_string` / `unescape_display_string` 往返（纯逻辑，不受迁移影响）；
  外层两条用例（`:7602` 前）已随第 5 刀改调用签名（`apply` / `close` 补 `window`），断言未动。

处置原则：**不改断言语义**（该断的仍然断），只改查找入口；若某条断言依赖「浮层在面板子树内」这一事实本身（例如相对面板的绝对坐标），改为断 `Dialog` 层的存在与内容，不保留旧坐标口径。

实测补充（第 1 刀）：`panel_harness`（`tests.rs:2097`）已经把宿主包在 `Root::new(host, window, cx)` 里，`Root` 自己挂 `WindowStateLayers`（`root.rs:784-794`，含 `dialog_layer`），所以迁移后 `window.draw(cx)` 能画出对话框层、`debug_bounds` 也能登记层内 selector——**不需要给测试补绘制入口**。真正受限的是**鼠标**：headless 下点击到不了 deferred 的对话框子树（gpui-kit-dev「窗口测试」一节已记），所以按钮行为仍靠「直接调同一提交函数 / 队列」钉，不靠点击。

## 6. 风险

| 风险 | 说明 | 处置 |
|---|---|---|
| 双 `ESC` | 面板 interceptor 与 `Dialog` 同时响应，一次按键关两层 | 第 2 刀先落地让路断言 |
| 状态双源 | 面板开关字段 vs dialog 层是否存活，二者可能不同步（例如用户从别处 `close_all_dialogs`） | 定唯一权威来源（§3.3），另一侧只做投影 |
| 模态范围变化 | 面板内 → 整窗，会改变「浮层开着时左侧还能不能点」 | §3.1 拍板，并在视觉规格补一条 |
| builder 重入 | `open_dialog` 的 builder 会重建时再跑；捕获快照会显示旧值 | builder 内只读 `WeakEntity<ResultPanel>` 的实时状态 |
| 实体生命周期 | `InputState` 必须在开框前创建（`window_ext.rs:58-74` 明写「not inside the builder」） | 沿用现有「开框时建实体」的路径，不新建 |
| `close_dialog` 只认「最上一层」 | `WindowState::close_dialog_internal` 取 `rposition(!closing)`（`root.rs:429-432`），没有按 id 关单层的公开面。若面板的 dialog 被别的 dialog 压在下面，外部收标志时会误关上层 | **当前假设：本模块六层与其他 dialog 不叠放**（六层彼此互斥，面板也不主动开别的 dialog）。若后续出现叠放（如分析引擎弹窗压在确认层上），改为「标志只做投影 + 由 dialog 自身 `on_close` 收」而不在路上调 `close_dialog` |

## 7. 不做的事

- 不把这六层做成窗口级独立窗口（`Root::open_sheet_at` 是侧栏 sheet，语义不符）。
- 不改六层的内容布局与文案（那是视觉规格的事，本次只换容器与开合机制）。
- 不为「即时反馈」顺手接 `push_notification`（§5.9 另一项 R2，等通知中心收口）。
