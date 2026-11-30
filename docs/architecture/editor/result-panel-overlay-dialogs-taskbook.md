# 结果集六个弹层迁移 `open_dialog` 任务书

- 状态：**待拍板**（交互决策 5 条未定，见 §3；未动任何代码）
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

1. **覆盖范围**：面板内（现状）还是整窗模态（`open_dialog` 的默认效果）。整窗模态会顺带盖住左侧导航 / 顶部工具栏，观感与 DBeaver 的窗口级对话框一致，但会改变现有「浮层只遮结果集」的体验。
2. **背板点击**：`overlay_closable(true)` 允许点背板关闭（DBeaver 多数对话框可），还是保持现状（只能 ✕ / 取消 / `ESC`）。允许关闭时，「复制列名选项」这类有未提交输入（`copy_names_dialog` 缓存的样式）的层要不要弹二次确认。
3. **`ESC` 归属**：迁完后 `ESC` 由 `Dialog`（`keyboard(true)`）收，面板 `dismiss_overlay` 必须让路，否则一次 `ESC` 会同时触发两套关闭。让路的判据用 `window.has_active_dialog(cx)` 还是面板自己的开关字段，需要定一个**唯一权威来源**（现状是开关字段，迁完后 dialog 层会成为第二个状态源）。
4. **初始焦点**：四层现在把焦点交给 `InputState`。迁到 dialog 后沿用（在 builder 里首帧 `focus`，参照 `window_ext.rs:58-74` 的示例写法），还是交给 dialog 自己的首个可聚焦控件。
5. **宽度与位置**：现在卡片宽 680 / 420 / 384 / 448 / 560px、居中。`Dialog::w()` 的单位是 `Pixels`，迁过去要不要保住原宽（保住 = 视觉等值；不保 = 吃 `Dialog` 的默认宽度与内距）。

## 4. 迁移顺序（一刀一 commit）

前置：先加一条「dialog 开着时面板 `ESC` 让路」的断言，再动第一个弹层，保证两套 `ESC` 不会双触发。

| 刀 | 内容 | 验收 |
|---|---|---|
| 0 | 台账 / 本文档定稿（含 §3 决策记录） | 文档提交，无代码改动 |
| 1 | **样板：取全部确认 → `open_alert_dialog`**（最小、只有确定/取消，无输入框） | `cargo check` + 单测；`editor-result-fetch-all-confirm*` 断言迁移到新渲染入口后仍绿 |
| 2 | `ESC` 让路：interceptor 里 `has_active_dialog` → `return` 不 `stop_propagation`；`dismiss_overlay` 对已迁层不再处理 | 一条「dialog 开着按 `ESC` 只关一次」的用例 |
| 3 | 自动刷新配置（有 `InputState` + 勾选，验证「开前建实体」的写法） | 同上 + 焦点落在输入框 |
| 4 | 跳转到列（有校验与错误行，验证 builder 重建时读实时状态） | 同上 + 反例：非法列名报错行仍上屏 |
| 5 | 复制列名选项（有 `copy_names_dialog` 缓存 + `unescape` 语义，验证关闭时清理缓存） | 同上 + 「取消不写剪贴板」用例保留 |
| 6 | 筛选设置（最大一层，含 TabBar 页签与列约束表） | 同上 + 页签切换与列约束几何断言迁移 |
| 7 | SQL 预览（`Textarea` 只读长文 + 复制按钮） | 同上 + 空态/长文滚动 |
| 8 | 收口：删六个 hand-rolled 背板与卡片壳、`dialog.rs` 顶部过期的「kit Div 无 on_click」注释（`:38`）、`ui.rs` 里只为卡片宽服务的常量复核 | `cargo check` + 全量 543 基线 |

## 5. 测试影响（迁移前必须核到的点）

现在用例是在**面板渲染树**里找 selector。dialog 层属于 `Root`，面板单测若只画面板实体，selector 会查不到。迁移时每个弹层都要先确认用例的绘制入口：

- `panel/tests.rs:927-1172`：SQL 预览 / 取全部确认的 `visible()` 断言；
- `panel/tests.rs:5798-5883`：筛选设置列约束的几何断言（4 个 `debug_bounds`）；
- `panel/tests.rs:6615-6667`：跳转到列的开关与错误行；
- `panel/tests.rs:7464-7502`：自动刷新卡片；
- `panel/tests.rs:7602` 起：复制列名 `escape_display_string` / `unescape_display_string` 往返（纯逻辑，不受迁移影响）。

处置原则：**不改断言语义**（该断的仍然断），只改查找入口；若某条断言依赖「浮层在面板子树内」这一事实本身（例如相对面板的绝对坐标），改为断 `Dialog` 层的存在与内容，不保留旧坐标口径。

## 6. 风险

| 风险 | 说明 | 处置 |
|---|---|---|
| 双 `ESC` | 面板 interceptor 与 `Dialog` 同时响应，一次按键关两层 | 第 2 刀先落地让路断言 |
| 状态双源 | 面板开关字段 vs dialog 层是否存活，二者可能不同步（例如用户从别处 `close_all_dialogs`） | 定唯一权威来源（§3.3），另一侧只做投影 |
| 模态范围变化 | 面板内 → 整窗，会改变「浮层开着时左侧还能不能点」 | §3.1 拍板，并在视觉规格补一条 |
| builder 重入 | `open_dialog` 的 builder 会重建时再跑；捕获快照会显示旧值 | builder 内只读 `WeakEntity<ResultPanel>` 的实时状态 |
| 实体生命周期 | `InputState` 必须在开框前创建（`window_ext.rs:58-74` 明写「not inside the builder」） | 沿用现有「开框时建实体」的路径，不新建 |

## 7. 不做的事

- 不把这六层做成窗口级独立窗口（`Root::open_sheet_at` 是侧栏 sheet，语义不符）。
- 不改六层的内容布局与文案（那是视觉规格的事，本次只换容器与开合机制）。
- 不为「即时反馈」顺手接 `push_notification`（§5.9 另一项 R2，等通知中心收口）。
