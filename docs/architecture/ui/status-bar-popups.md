# 状态栏弹层口径：只有一种形态——锚在原按钮上、向上弹出

本文是编辑器状态栏弹层的**唯一形态口径**。做成两种（一份右侧抽屉、一份锚定菜单）已被用户否决：
「状态栏的按钮弹出统一使用 sheet 在原按钮上向上弹出 不要做两种」。

口径只有一条：**点状态栏任意一格，弹层都从这一格向上展开、左沿与该格对齐**。十处入口共用同一个锚常量
`chrome::status_popup::STATUS_POPUP_ANCHOR = Anchor::BottomLeft`，实现落点
`chrome/status_popup.rs`（原语）与 `panel/view/status_panels.rs`（输入型浮层的内容与开合状态）。

## 1. 为什么不是 `Sheet`

用户要的是"sheet 的感觉 + 从原按钮弹出"。这两半在组件能力上**互斥**，核查结论（`vendor/` 源码，非推测）：

- `vendor/gpui-component/src/sheet.rs`：`Sheet` 的字段只有
  `placement / size / resizable / overlay / overlay_closable / on_close / title / footer / style / children`；
  渲染时按 `Placement::{Top,Right,Bottom,Left}` 分别钉到 `top_0() / right_0() / bottom_0() / left_0()`，
  尺寸默认 `DefiniteSize::Absolute(px(350.))`。**没有 anchor、没有 offset**——它只能贴窗口四边，
  锚不到任意控件。
- 能做到"锚在控件上、向上弹"的是 `Popover`：`Anchor::BottomLeft` 的定位是
  `trigger.origin - point(px(0.), offset)`（`vendor/gpui-base/src/popup.rs`），即触发器原点向上让开一点、
  左沿对齐。菜单 `dropdown_menu_with_anchor` 内部也只是
  `Popover::new().appearance(false).overlay_closable(false).anchor(..).content(PopupMenu)`。

所以取"唯一形态"时保住**位置**（在原按钮上、向上）而不是保住**组件名**（Sheet）：
全部走同一种 `Popover` 锚定层。视觉上也确实一致——`PopupMenu` 容器取 `popover_style(cx)`
（`vendor/gpui-component/src/menu/popup_menu.rs`），与 `Popover::appearance(true)` 的内容层是同一个表面样式
（同底色 / 边框 / 圆角 / 阴影）。

## 2. 一种形态，两种内容

弹层位置与开合方式完全相同，差别只在"里面装什么"：

| 内容 | 用于 | 实现 |
| --- | --- | --- |
| **就地选一项** | 语言 / 方言 / 行尾 / 编码 / 光标数 —— 从一组固定候选里挑一个，选完立刻生效 | `chrome::status_popup::trigger(id, label, tooltip, build)`（内部 `dropdown_menu_with_anchor(STATUS_POPUP_ANCHOR, ..)`）+ `item(...)` 产出 `PopupMenuItem` |
| **看一组事实 / 逐行开关 / 填一个值** | 文件信息 / 选区详情 / 转到行列 / 不可见字符 / 缩进 | `chrome::status_popup::panel_trigger(id, ..)` 或 `panel_trigger_button(id, trigger, ..)`（受控 `Popover`），内容为 `facts_panel(...)` / `GotoForm` / `InvisiblesForm` / `IndentForm` |

「不可见字符」与「缩进」从菜单改成面板的原因只有一条：**菜单摆不下控件**。前者要九行
「名字 + 码位 + 本文 N 处」各配一个开关，外加一个筛选输入框；后者要一个数字输入框
（宽度任意 1–16，不是 2/4/6/8 四档）。
`PopupMenu` 的公开面只有条目 / 分隔 / 勾选，没有 `Input` 与 `Switch` 的落点，所以这两格走同一锚的
受控 `Popover`（`chrome/invisibles_panel.rs` / `chrome/indent_panel.rs`）——形态没有新增第二种。

**不是两种形态**：锚点、方向、宽度基准、关闭方式都对同一条口径。禁止再引入居中 `Dialog`、右侧 `Sheet`、
或任何"不在原按钮上"的浮层来做状态栏交互。

## 3. 唯一开合来源（受控型）

五张受控浮层的开合由视图自己的一个状态位决定，不由 `Root` 的层栈决定：

- `panel::view::EditorView::status_popup: Option<StatusPopup>`，
  `StatusPopup = { FileInfo, Goto, Selection, Invisibles, Indent }`；
- 唯一写入口 `set_status_popup(kind, open, window, cx)`：`open = true` → `Some(kind)` 并按 kind 重建内容实体
  （`GotoForm` 预填 `行:列`；`InvisiblesForm` 不预填；`IndentForm` 预填当前宽度）；
  `open = false` → 仅当当前就是该 kind 才清空；
- 三个 `panel_trigger` / 两个 `panel_trigger_button` 的 `on_open_change` 只调这一个入口，`Popover` 端
  `.open(open)` 受控，所以"同一时刻只开一个""再点同一格自己收起""点外部 / Esc 收起"都由同一处兜住。

## 4. 统一口径（逐条都是硬约束）

1. **锚点只此一份**：`STATUS_POPUP_ANCHOR`，`Anchor::BottomLeft`（向上开）。不要各入口自己写 `Anchor`；
   默认的 `Anchor::TopLeft` 会向下开，状态栏贴窗口底，结果是被裁再被硬夹回，看起来"位置随意"。
2. **宽度取 `chrome::STATUS_POPUP_WIDTH`（22rem）**，不写物理 px。`Sheet` 默认的 `px(350.)` 不随字号缩放。
3. **只读事实表用 `description_list::DescriptionList`（`columns(1).bordered(true).label_width(rems(6.))`）**，
   不手搓两列（手搓会分叉行高 / 边框 / 标签列宽）。`bordered` 只在 `horizontal()` 生效，故配 `columns(1)`。
4. **不摆 footer「关闭」按钮**：点外部、Esc、再点同一格都能关。底部只留给"有主行动"的场景
   （转到行列的 取消 / 转到 在表单底部）。
5. **错误就地显示**：校验失败写 `GotoForm::error` 并 `cx.notify()`，不弹全局通知。
6. **内容实体在开之前建好**：`GotoForm` 里的 `InputState` 不能在 render 闭包里 `cx.new`（层重建会丢编辑态）；
   预填走 `InputState::set_value` + `window.focus(&handle, cx)`。
7. **受控打开时焦点会先被 `Popover` 自身拿一次**：它先把焦点交给 `track_focus` 的 handle 或自身 handle，
   再调 `on_open_change`（`vendor/gpui-base/src/popover.rs`）。输入类内容要在自己的开合回调里落焦点。
8. **点外部关闭依赖 `overlay_closable`**：菜单沿用默认 `true`；详情面板用 `.overlay_closable(true)`，
   并让 `on_open_change(false)` 把状态位清空——两者不能只做一半，否则浮层关了状态位还停在"开"。

## 5. 现役清单（改任一处先看这里）

- 选项型 5 处：语言（`chrome/language_picker.rs`）、方言（`chrome/dialect_picker.rs`）、
  行尾 / 编码 / 光标数（`chrome/status_pickers.rs`），统一走 `status_popup::trigger` + `status_popup::item`。
- 受控型 5 处：文件信息、选区详情、转到行列（内容在 `panel/view/status_panels.rs`：
  `file_info_rows` / `selection_rows` / `GotoForm`），以及
  **不可见字符**（`chrome/invisibles_panel.rs`：一行「空格 / 制表符」+ 九档字符类
  （换行符 + 八档隐藏字符）各一个开关，顶部**按类名筛选**的输入框，底部「全部开启 / 全部关闭」）与
  **缩进**（`chrome/indent_panel.rs`：形式两钮 + 宽度输入 1–16 + 快捷 2/4/6/8 + 检测 / 转空格 / 转制表符）。
  入口按钮：前三格是文字触发器（`panel_trigger`），后两格的状态栏表面分别是**一枚 ¶ 图标**
  （`IconName::Pilcrow`，有任一项开着按 `selected` 上底色）与 `Spaces: N` / `Tab` 文案（`panel_trigger_button`）。

## 6. 新增状态栏弹层的自检（五问）

1. 这个弹层是不是从原按钮向上开？不是就没资格进状态栏。
2. 锚点是不是引 `STATUS_POPUP_ANCHOR`，而不是自己拼 `Anchor`？
3. "选一项"是否用 `trigger`？"看/填"是否用 `panel_trigger` + 视图状态位？有没有偷偷开 `Sheet` / `Dialog`？
4. 尺寸是否引常量、事实行是否走 `DescriptionList`？
5. 关闭是否只有"点外部 / Esc / 再点同一格"三条，没有多余 footer 按钮？状态位是否跟着回落？

## 7. 已知限制

- **无头环境点不开锚定层**：`Root` + `add_window_view` 的测试壳里，`PopupMenu` / `Popover` 内容的
  `debug_bounds` 为 `None`（`tests/status_menu.rs` 有记录）。所以单测只钉两件事：触发器真的画进状态栏
  （`debug_bounds` 存在），以及点击后视图状态位真的翻过去（`status_popup()` 为 `Some(kind)` / `None`）。
  候选可达性与浮层几何靠真机点验。
- 浮层宽度取 22rem 是沿用上一轮刻度，未按内容宽度自适应；行数多时的滚动依赖锚定层自身，未单独设 `max_h`。
- 十处入口**尚未真机点验**（需重编 `target\debug\rds-app.exe` 后手点）。

## 8. 代码落点

| 关注点 | 文件 |
| --- | --- |
| 状态栏分段与点击接线 | `crates/editor/ui/src/panel/view/status.rs`（`status_slot` / `popup_toggle` / 各支触发器） |
| 弹层原语与唯一锚点 | `crates/editor/ui/src/chrome/status_popup.rs`（`STATUS_POPUP_ANCHOR` / `StatusPopup` / `trigger` / `panel_trigger` / `panel_trigger_button` / `facts_panel`） |
| 五个选项入口的候选表 | `chrome/status_pickers.rs`、`chrome/language_picker.rs`、`chrome/dialect_picker.rs` |
| 受控浮层的内容与开合状态 | `crates/editor/ui/src/panel/view/status_panels.rs`（`set_status_popup` / `PopupForms` / `file_info_rows` / `selection_rows` / `GotoForm`） |
| 不可见字符面板与判据 | `chrome/invisibles_panel.rs`、`panel/view/invisibles.rs`、`editor-model/src/hidden.rs` |
| 缩进面板 | `chrome/indent_panel.rs`（宽度解析 `parse_width`） |
| 尺寸常量 | `crates/editor/ui/src/chrome/mod.rs`（`STATUS_BAR_HEIGHT` / `STATUS_POPUP_WIDTH`） |
| 内容模型（纯函数） | `crates/editor/ui/src/dialogs/{file_info,position,selection}.rs` |
