---
name: gpui-kit-dev
description: GPUI-kit 视图开发规范：依赖只向下、主题取色零裸色值、render 权威同步点、事件/Action 模式、布局与滚动陷阱、组件选型（禁止手搓）、动效（禁止手搓 request_animation_frame）、API 查证路径与常用组件 API、简体中文注释约定。组件清单/尺寸档位按 0.7.1 实测，**API 与行为以当前 vendor 1.1.0 为准**（0.13.0 → 1.1.0 的整仓 path vendor 升级与 patch 迁移见 `docs/architecture/dependencies/gpui-kit-1.1.0-upgrade-report.md`；0.12.0 → 0.13.0 见 `gpui-kit-0.13.0-upgrade-report.md`）。编写或修改任何 GPUI 视图、元素、组件代码时使用。
---

# GPUI-kit 视图开发规范（组件清单按 0.7.1 实测；当前 vendor 1.1.0）

> **版本勘误（2026-12-26 更新，覆盖下方 2026-12-13 那条）**：本仓库 vendor 已改为
> **整仓 path vendor：`vendor/gpui-kit-1.1.0/`**（`gpui-kit` / `gpui-base` / `gpui-component` = `1.1.0`；
> `gpui-fast` 0.1.24、`gpui-pre` 0.3.16、`gpui` / `gpui_platform` = 0.3.0；`Cargo.lock` 实测）。
> 旧的 `vendor/gpui-base` + `vendor/gpui-component` 已删除，**源码路径变成
> `vendor/gpui-kit-1.1.0/crates/base`、`vendor/gpui-kit-1.1.0/crates/component`**
> （包名才带 `gpui-` 前缀，目录名不带）。升级记录、27 处冲突的定稿口径、被上游吸收的私有 patch 见
> `docs/architecture/dependencies/gpui-kit-1.1.0-upgrade-report.md`。
>
> **1.1.0 对本仓最直接的两条**：
> 1. `set_tab_bar_variant`（我们的私有扩展）已被上游吸收为 **`DockArea::set_tab_variant`**，调用点照此写；
> 2. `TabBar::on_reorder` 上游原生具备，**不要再自建**拖拽重排回调。
>
> 下方 0.13.0 的 `open_window` 异步约束在 1.1.0 **没有变化**，仍然照那条写。
>
> 本 skill 的**组件清单、尺寸档位与 API 示例尚未逐条按 1.1.0 复核**（仍带 0.7.1 实测烙印，
> 下方各条勘误也停在当时版本）。因此：**引用任何具体签名、feature 名或行为前，先查
> `vendor/gpui-kit-1.1.0/crates/base`、`vendor/gpui-kit-1.1.0/crates/component` 源码或本地 MCP 索引**，
> 不得凭本 skill 正文直接落笔；发现冲突以源码为准并回改本 skill。

> **版本勘误（2026-11-22 更新｜历史记录，已被上方 2026-12-13 条覆盖）**：本仓库 vendor 锁定的 **gpui-kit / gpui-base / gpui-component 已升到 0.10.0**
> （`gpui-fast` 0.1.17、`gpui-pre` 0.3.12；`Cargo.lock` 实测，隔离分支 `upgrade/core-2026-11-22`）。
> 下文出现的 `0.6.1` / `0.7.0` / `0.7.1` / `0.8.x` / `0.9.x` 都是当时逐项实测的历史记录，**不是当前版本**；
> 组件是否存在、签名与行为一律以 `vendor/` 下 0.10.0 源码为准，本 skill 与 vendor 冲突时改 skill。
>
> 0.9.x → 0.10.0 的四条口径差异（本次升级实测）：
> 1. **`ThemeConfigColors` 键数 140 → 141**，新增键 **`list.highlight.foreground`**（列表高亮前景色）。改主题资产/守卫常量前先 `python tools/gen_theme_keys.py` 重建 `assets/themes/theme-keys.json`，`crates/ui_guard/tests/workspace_ui_contract.rs` 的守卫常量同步为 141。
> 2. **未被失效的保留子树在 `window.draw` 时被原样重放**（0.10.0 + gpui-fast 0.1.17 起），不再重跑 `render`/`paint`。改完状态直接 `window.draw` 会读到**上一帧**；断言渲染结果必须 `window.refresh()` 再 draw（上游同一口径见 `vendor/gpui-component/src/lib.rs::test_redraw`）。
> 3. `vendor/gpui-kit-1.1.0/crates/base/src/tabs.rs` 依赖 `Entity`，重打 patch 时别漏这个导入（本次三方合并踩过）。
> 4. `component::IconName` 仍是保留的旧子集，完整 Lucide 目录在 `gpui_kit::assets::IconName`
>    （`Icon::new` 两种都收，经 `impl<T: IconNamed> From<T> for Icon`）。
>
> 更细的差异与验证矩阵见 `docs/architecture/dependencies/core-packages-2026-11-22-upgrade-assessment.md` §2、§11。


## 依赖与导入

- 视图层只依赖 gpui-kit：`gpui_kit::*`（聚合包）= gpui-pre；`gpui_kit::base` = gpui-base（dock/flex/styled）；`gpui_kit::component` = gpui-component（组件/主题/图标）；`gpui_kit::assets`
- 常用导入（对照 `crates/workbench/src/view.rs`）：

```rust
use gpui_kit::*;
use gpui_kit::base::StyledExt;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::dock::{panel_handle, DockArea, DockLayout, DockPlacement, DockSkin};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::status_bar::StatusBar;
use gpui_kit::component::{ActiveTheme, Icon, IconName, Root, Theme, ThemeRegistry, TitleBar};
use gpui_kit::prelude::FluentBuilder as _;
```

- 例外：**测试模块**里不要用 `use gpui_kit::*`（详见「窗口测试」一节，会与 `#[gpui_kit::test]` 自相残杀）

## 颜色（硬约束）

- **禁止裸 hex/rgb**；一律 `cx.theme().colors.<字段>`（需 `use gpui_kit::component::ActiveTheme`）
- 常用字段：`background` / `foreground` / `border` / `muted_foreground` / `sidebar` / `sidebar_accent` / `title_bar` / `title_bar_border` / `popover` / `overlay` / `primary` / `danger` / `success` / `warning` / `info`
- 无专用字段的产品角色走语义 token（见 rds-theme skill）
- 不留下调试背景色（如 `bg(theme.colors.danger)` + `DBG-` 注释）；调试用边框/临时标识，完成后清理

## 状态与同步（权威同步点）

- 可交互状态放 `Shared`（模型），渲染时从 Shared 读取
- 副作用（Dock 装配/移除、模式切换）不在点击回调里直接做：回调只更新 Shared 状态 + `cx.notify()`；`render` 是模式同步的权威点（如 `WorkbenchView::render` 中的 `apply_left_mode` / `apply_right_mode`）
- **`cx.theme()` 借用了 `cx`**：同一个函数里既要拿 theme 又要 `entity.update(cx, …)` 时，把 update 放在 `let theme = cx.theme();` **之前**（否则 E0502：不可变借用尚未结束）
- **控件集合与文案随数据语义动态渲染**：同一页面在不同类型下只渲染有意义的控件（如文件型库不显示认证/SSL 卡片）；标签与占位由当前数据推导（如驱动 `url_template`），不要写死某一种类型的示例
- **单输入源**：同一个 `InputState` 只在一处渲染；两处同时可编辑会分不清权威值（需要“只读回显”时用文本，不要复制一个输入框）
- **不要在回调里重入 `update` 当前实体**：方法持有 `&mut Context<T>` 时直接用 `cx.subscribe_in` / `cx.notify()` / 修改 `self`，不要 `entity.update(cx, …)`（同一实体正在被更新 → panic `cannot update … while it is already being updated`）。订阅句柄存到字段（`_xx_sub: Option<Subscription>`，前缀下划线表明“仅持有”）；若订阅需要挂到别的实体上，就把建立动作放到那个实体的入口方法里，而不是被它调用的方法里（实例见 `docs/architecture/connection/connection-dialog-architecture.md` 决策 #30）

## 事件与 Action

- 全局命令用 `actions!(crate_name, [ActionA, ActionB])` 注册 GPUI Action；在 app 层 `cx.bind_keys` 绑定快捷键；视图用 `.on_action(...)` + `.key_context("...")` 处理
- 点击回调模式：更新 Shared → `entity.update(app, |_, cx| cx.notify())`

## 开窗（0.13 起异步，硬约束）

`open_window` 返回 `Task<anyhow::Result<WindowHandle<V>>>`，必须显式收尾，三种形态（项目内已落地 13 处，见升级报告 §5）：

```rust
// A. 不持句柄（预览窗 / 辅助窗）：detach 让它跑完，失败记日志
let opened = cx.open_window(options, move |window, cx| { /* ... */ });
cx.spawn(async move |_cx| {
    if let Err(err) = opened.await {
        eprintln!("[preview] 预览窗口创建失败: {err}");
    }
})
.detach();

// B. 失败要给用户可见提示：先取 `window.window_handle()`（AnyWindowHandle），回来再 push_notification
let owner = window.window_handle();
cx.spawn(async move |_cx| {
    if let Err(err) = opened.await {
        let _ = owner.update(cx, |_, window, cx| {
            window.push_notification(Notification::error("..."), cx);
        });
    }
})
.detach();

// C. 需要窗口句柄（设置窗这类要回存 handle 的）：用 `this` 把结果写回实体
cx.spawn(async move |this, cx| {
    if let Ok(handle) = opened.await {
        this.update(cx, |this, cx| { this.settings_window = Some(handle.into()); cx.notify(); });
    }
})
.detach();
```

- `Context::spawn` 的闭包是 `AsyncFnOnce(WeakEntity<T>, &mut AsyncApp)`，不需要 `this` 时写 `async move |_cx|`。
- 闭包要 `move` 且满足 `'static`：捕获局部量（`section` / `Rc<...>`）时漏写 `move` 会报 E0373。
- **测试里断言窗口数（`open_window_count`）前必须 `cx.run_until_parked()`**，否则任务没跑完、窗口还没落进 `cx.windows`（`crates/app/tests/editor_gateway.rs` 四处已按此口径）。

## 组件选型（0.7.1 已有，禁止手搓）

写控件前先查下表；表中每一项都在 0.7.1 存在（`gpui_kit::component::…`）。手搓 `div().on_click()` 会丢 hover / 键盘 / 焦点 / disabled / a11y，属于回归。

| 需求 | 用 | 不要 |
| --- | --- | --- |
| Tab 条 / 分段控件 | `tab::{Tab, TabBar}`（`TabBar::underline()` / `segmented()`，`selected_index` + `on_click`） | 自绘下划线 tab、`scope_seg` |
| 开关 | `switch::Switch`（`new/checked/label/on_click`，`Disableable::disabled`，`Sizable` 档位） | 自绘轨道 + 滑块 |
| 复选 / 单选 | `checkbox::Checkbox`、`radio::{Radio, RadioGroup}` | 自绘勾选 |
| 按钮（含图标按钮） | `button::Button`：`.ghost()` / `.toggled(bool)` / `.disabled(bool)` / `.icon(IconName::…)` / `.label(…)` / `.size(…)` | 文本 div + `cursor_pointer` + `on_click` |
| 菜单 / 右键菜单 | `menu::{PopupMenu, DropdownMenu}`（项用 `PopupMenuItem`） | `Popover` 里手搓 `menu_item` |
| 折叠分组 | `accordion::Accordion`、`collapsible::Collapsible`（`open(bool)`；再给 `motion_id(ElementId)` 就有 spring 揭示动效，且**收起时内容保持挂载**——高度按进度夹住，不重建段落、不丢输入焦点；没给 `motion_id` 则收起直接不渲染） | `▸/▾` 字符 + `on_click` |
| 下拉选择 | `select::{Select, SelectState}`、`combobox::{Combobox, ComboboxState}` | 点击循环切换的 div |
| 列表 / 树行 | `list::{List, ListState, ListDelegate}`；虚拟化用 `v_virtual_list` | 手搓 hover/选中态行 |
| 禁用态 | `gpui_kit::base::Disableable as _` 的 `.disabled(bool)`（Input 是本体方法） | 自绘控件漏掉 disabled（实例：对话框三个自绘开关未接 `form_disabled`） |

### 容器层组件（0.7.0 新增 / 0.8.0 已有，同样禁止手搓）

具体控件用上面的表；**容器层组件**（面板头按钮行、空态、徽标、分隔线等）也必须用标准组件，手搓会导致各面板按钮高度/间距/空态布局不一致，且丢 a11y 语义与上游升级跟进。

| 需求 | 用 | 不要 |
| --- | --- | --- |
| 面板头 / 工具条命令按钮行 | `toolbar::{Toolbar, ToolbarGroup}`（`Toolbar::new(id).children([...])`，自带 roving 方向键焦点 + toolbar a11y 语义 + 统一 size 托管；背景/边框/高度外层自己画；标题/徽标/弹簧走 `.content()` 槽） | `div().h_flex().gap_1().child(Button)` 手搓按钮行 |
| 空态（无数据 / 无连接 / 空搜索结果） | `empty::Empty::new().header(EmptyHeader::new().media(EmptyMedia::new()).title("…").description("…"))`（自带居中布局 + 虚线框 + 图标变体；主按钮走 `.content()` 槽） | 手搓 `div().v_flex().items_center().justify_center().child(图标块).child(标题).child(说明).child(按钮)` |
| 计数 / 状态点 / 图标徽标 | `badge::Badge::new().dot()` / `.count(n).max(n)` / `.icon(IconName::…).color(hsla)`。**注意它是角标覆盖层**（0.13.0 复核仍在：`badge.rs:116` `div().relative()` + `:122` `.absolute()` 的徽标）：必须挂在宿主子元素（头像 / 图标 / 按钮）上，挂到零尺寸空 `div` 上只会得到一圈浮空角标，做「独立行内徽章 / 状态点」仍要自绘 | 手搓 `div().rounded_full().bg(color).child(计数)` |
| 工具栏 / 菜单分组间视觉分隔 | `separator::Separator`（菜单里 `.separator()` 已有先例；工具栏垂直分隔 `Separator::vertical()`） | 手搓 `div().w_px().bg(…)` 或 `gap_1` 无分隔 |
| 悬停触发明细卡片 | `hover_card::HoverCard::new(id).open_delay(Duration).trigger(el).content(|_,_,cx| …)` | 用 `Popover` 做 hover 触发（Popover 是点击触发） |
| 通知 / 反馈消息 | `notification::{Notification, NotificationList, NotificationType}`（`Notification::info/success/warning/error(msg)`） | 手搓 toast div |
| 窗口级底部状态栏 | `status_bar::StatusBar::new().left(…).right(…)`（三区域 left/center/right；导航面板底部小状态行是面板内摘要，不用这个） | 手篦通栏底部 div |
| 不确定加载中转圈 | `spinner::Spinner` / `skeleton::Skeleton`（骨架屏） | 手篦转圈 div / 文字"加载中…" |
| 可拖拽分栏面板组 | `resizable::ResizablePanelGroup::horizontal()/vertical()` + `ResizeHandle` | 手篦拖拽分栏 |
| 命令面板（搜索框 + 过滤命令列表 + 快捷键提示） | `command::CommandPalette` | 自实现搜索框 + 过滤列表 |

> **树行例外**：导航树这类复合行模型（staged 删除线 / 行内重命名 Input / 分段高亮 / 统计元素 / 呼吸动画 / 增量 diff-merge）超出 `tree::Tree`（gpui-base TreeState `set_items` 整棵替换、不支持增量）的设计边界，**继续用 `v_virtual_list` + 自绘行模型**，但行内控件（按钮/输入/徽标/折叠箭头）仍须用标准组件，颜色/高度/缩进走 `workbench_shell::tree` 共享原语与 `ui.rs` 常量。
> **折叠分组例外**：`accordion::Accordion` / `collapsible::Collapsible` 是面板级折叠（手风琴内容块），不是树节点展开/收起子树；树行折叠用 `tree::disclosure_slot()` + `tree::disclosure_icon()` 共享原语。

> 已知反例（技术债，不要照抄）：`panels/` 的 `tool_btn` / 树展开字符 / 文本按钮。反向结论（“库没有 Tabs/Switch/List”）已作废——`connection_dialog` 已在 2026-09-20 完成 TabBar / Switch / **List** 迁移（侧栏两处列表 = `list::{List, ListItem}` + 委托，行尾与添加动作 = `Button::ghost()`）。
>
> **已迁批次（2026-12-01，`connection_dialog`）**：侧栏两块头（暂存列表 / 数据源类型）的「折叠按钮 + 动作按钮行」= `toolbar::Toolbar`（`with_size(Size::XSmall)` + `.child(折叠按钮)` + `.content(div().flex_1())` 弹簧 + `.content(动作按钮行)`，块头底色/内距仍由外层 `div` 画）；`Managers` 列表空态 = `empty::Empty::new().header(EmptyHeader::new().title(…).description(…))`。换上去后 `connection_render_matrix` 14 条几何断言与 113 条单测全绿，块头高度未变。

### 容器层迁移台账（2026-12-01 建，改任何「手搓容器」前先查这里）

口径同 §5.9 台账：每项落一档；**R3 必须写理由**，未登记的"手搓"视为违规。

| 位置 | 需求 | 档 | 结论 |
| --- | --- | --- | --- |
| `connection_dialog/side_panel.rs` 两块头 | 面板头命令按钮行 | ✅ 已迁 | `toolbar::Toolbar`（`51445438`） |
| `connection_dialog/managers.rs` 列表空态 | 空态 | ✅ 已迁 | `empty::Empty`（`51445438`） |
| `connection_dialog/render.rs` 两列行 | 左右分栏（可拖动） | ✅ 已迁 | `resizable::{h_resizable, resizable_panel}`：左列 `size_range(8rem .. 行宽 × 2/5)` + `fixed()`，宽度挂 `window.use_keyed_state`，拖拽手势与分隔条外观全由组件给（2026-12-03） |
| `connection_dialog` 左栏本体 | 侧栏容器 | R3 | **不用 `sidebar::Sidebar`**：其子项必须是 `SidebarItem + Collapsible` 的导航组 / 菜单项（`SidebarMenuItem` 只有 `suffix` 一个槽），而左栏是搜索框 + 两段 `List`（自定义行、两块独立滚动、块内折叠）+ 块头 `Toolbar`，内容模型与导航栏不同；分栏交给 `resizable`，行交给 `List` |
| `connection_dialog/draft_list.rs` `render_empty` | 列表内空行 | R3 | `ListDelegate` 的空行是「行」不是页面级空态；`Empty` 的居中大留白与 `flex_1` 会撑坏列表高度 |
| `connection_dialog/managers.rs:1026`「该环境暂无策略」 | 行内提示 | R3 | 单句提示，走 `text_xs + muted_foreground`（见 rds-theme「内联提示条口径」） |
| `connection_dialog/header.rs` 类型徽标 | 徽标 | R3 | 定宽槽（`BADGE_W`/`BADGE_H`）保证类型名长短不推移后续元素，组件 `Badge` 无定宽语义 |
| `connection_dialog/draft_list.rs` 类型图标块 / 状态点 | 徽标 / 状态点 | R3 | `Badge` 是角标覆盖层（见容器层表），不能当独立行内徽章 |
| `connection_dialog/{network_tab,result_row}.rs` 断链卡 / 结果行 | 语义告警块 | R3 | `alert::Alert` 无子槽、强制 `w_full()` 与整块语义色文字（`core-packages-2026-12-01-upgrade-assessment.md` §5.9 已登记） |
| `connection_dialog/general_tab.rs` 常规 Tab 字段行（原 `form_row` / `hint_line`） | 表单行（label + 控件 + 提示） | ✅ 已迁 | `Form::horizontal()` + `Field`（`helpers/form.rs`：`dialog_form` / `form_field` / `form_hint` / `form_note`；标签走 `label_fn` 保持 `text_xs`+muted，列宽走 `theme.font_size × DIALOG_LABEL_COLUMN_WIDTH`；2026-12-03）。网络 / 高级 Tab 仍用旧原语，下一刀跟进 |
| `connection_dialog/general_tab.rs` 文件型地址行（Input + 打开/新建） | 输入框内附加动作 | R3 | **不用 `input::InputGroup`**：组只收一个控件（`Input` / `Textarea`）且按钮会被降级成字段内 ghost + XSmall，两个动作按钮需要留在字段外保住「次级按钮」的视觉权重。2026-12-03 试点后按实测观感回退（`878675e1` → `ee4bb277`）；「主机 + 端口」一行两控件的行本来就不适用 |
| `database/src/nav_view/chrome.rs` | 面板头命令按钮行 | 待做（M1） | 计划迁 `Toolbar`，属 nav_view 批次，非本模块 |
| `database/src/nav_view` 空态 | 空态 | 待做（M2） | `render_nav_empty_state` → `Empty` |
| `database/src/nav_view` 徽标 | 徽标 | 待做（M3） | 连接状态点 / 待删除计数 → `Badge`（首次引入，注意角标语义） |
>
> **容器层反例（2026-10-28 审计登记）**：`crates/database/src/nav_view/chrome.rs` 面板头手篦 `div().h_flex().gap_1().child(Button)`（应迁 `toolbar::Toolbar`）；`render_nav_empty_state` 手篦居中图标块（应迁 `empty::Empty`）；连接状态点 / 待删除计数 / 预热计数手篦 div 徽标（应迁 `badge::Badge`，全仓首次引入）。迁移批次 M1（Toolbar+Separator）/ M2（Empty）/ M3（Badge）。
>
> 补充事实（2026-09-19 查证 0.6.1、2026-10-02 复核 0.7.0、**2026-10-11 复测 0.7.1**）：**0.6.1** 的 `PopupMenuItem` / `DropdownButton` **没有 shortcut 槽位**（菜单项显示不了 `Ctrl+Shift+P`）；**0.7.0 起** `PopupMenuItem::Item` 带 `action` 字段，`PopupMenu::render_key_binding` 经 `Kbd::binding_for_action_in` / `global_binding_for_action` **自动渲染快捷键**（实测 0.7.1 `popup_menu.rs:1119/:1143`，挂 action + 注册 key binding 即可显示，见 `project-dev-plan` C2 解阻）。`PopupMenuItem::ready_for_use()` 之类探针不存在，`PopupMenu` 不暴露菜单项（只有 `is_empty()`）。

### 0.8.1 组件总清单（vendor 实测，写控件前先在这里找）

`gpui_kit::component::` 下 **71 个顶层 `pub mod` + 若干 re-export**（源自 vendor `gpui-component/src/lib.rs` 实测，不是估计；版本演进：0.6.1 → 0.7.0 新增 `carousel` / `empty` / `questionnaire` / `toolbar`；0.7.0 → 0.7.1 新增 `speech`；0.8.x 新增 `diff`（0.7.1 无）；0.10.0 新增 `grid_layout`；**0.12.0 → 0.13.0 顶层 71 → 71、零增删**——0.13 的能力增量都在既有模块内部，见下方「0.12 → 0.13 差异清单」）：

| 用途 | 模块 |
| --- | --- |
| 布局与容器 | `dock`、`resizable`、`scroll`、`virtual_list`（`VirtualList` / `v_virtual_list` / `h_virtual_list`）、`sidebar`、`title_bar`、`status_bar`、`group_box`、`separator`、`root`、`grid_layout`（**0.10.0 新增**：表格式布局控件，`gpui_kit::base::grid_layout` 的低层布局 + 组件侧封装）、`styled`、`global_state`（`GlobalState` 全局状态容器，re-export 自 gpui-base；本仓 `ProductTokenSet: Global` 即此模式）、`window_border`（`WindowBorder` / `window_border()` / `window_paddings`，窗口边框容器） |
| 按钮与动作 | `button`（`Button` / `ButtonVariants` / 图标按钮）、`link`、`kbd`、`clipboard`、`tooltip`、`hover_card`、`menu`（`PopupMenu` / `DropdownMenu` / `DropdownButton`）、`native_menu`、`command`、`history`、`toolbar`（0.7 新增） |
| 输入与表单 | `input`（编辑器内核 + `Input` / `InputState`）、`select`、`combobox`、`searchable_list`、`checkbox`、`radio`、`switch`、`slider`、`rating`、`color_picker`、`stepper`、`form`、`questionnaire`（0.7 新增）、`speech`（0.7.1 新增：语音识别输入，`SpeechButton` / `Microphone`） |
| 数据展示 | `list`（`List` / `ListState` / `ListDelegate`）、`table`、`tree`、`tag`、`badge`、`avatar`、`breadcrumb`、`pagination`、`description_list`（`DescriptionList` + `DescriptionItem{label,value,span}`，只读 label/value 列表，DBeaver 属性检查器风格）、`label`、`marker`、`plot`、`chart`、`carousel`（0.7 新增） |
| 文本与 diff | `text`（`Text` / `TextView` 组件族 + `TextViewStyle` + `frontmatter`，富文本/文本渲染；re-export 聚合 `gpui_base::text`）、`diff`（**0.8.x 新增**：`Diff` / `DiffState` / `DiffMode` / `DiffAnnotation` / `DiffFile`，代码 diff 查看器） |
| 反馈与浮层 | `dialog`、`sheet`、`notification`、`message` + `message_scroller`、`alert`、`bubble`、`popover`、`progress`、`skeleton`、`shimmer`、`spinner`、`attachment`、`inspector`、`empty`（0.7 新增空态组件） |
| 折叠与设置 | `accordion`、`collapsible`、`tab`（`Tab` / `TabBar`）、`setting`（设置页骨架）、`highlighter`、`icon`、`theme`、`index_path` |
| 动效 | `gpui_base::animation`（`EffectTransition` / `Lerp` / `cubic_bezier` / `ease_*`）、`gpui_base::motion`（`transition` / `spring` / `animate_keyframes` / `MotionReveal` / `Presence` / `Stagger`）、`Animation` + `AnimationExt`（来自 `gpui-pre`，重导出在 `gpui_kit::*` 顶层）|
| 扩展原语 | `element_ext`（`AnyChildElement` 子元素包装）、`styled::*`、`icon::*`、`Disableable`、`index_path::IndexPath`、`input::{Rope, RopeExt, RopeLines}`、`WindowExt` |

> 勘误（2026-10-02 初记，2026-10-11 修正）：`time` 相关模块**没有 `pub mod time`**（`grep "^pub mod"` 查不到，故早期清单误判为"不存在"）；但 0.7.0 与 0.7.1 的 `lib.rs` 均有 **`pub use time::{calendar, date_picker, time_field}`**（隐藏 mod re-export，实测），`calendar` / `date_picker` / `time_field` 组件实际可用。
>
> 勘误（2026-10-28）：**`inspector` 是 gpui 内置的元素调试器**（Ctrl+Shift+I 的 `DivInspector` / `render_inspector`，供开发期检查元素树），**不是"属性检查器面板"容器**——做 DBeaver 风格属性面板用 `description_list::DescriptionList` 或自绘网格，不要误解 `inspector` 的用途。

- **先查再写**：不确定某个控件库里有不有时，`grep -n "^pub mod" <vendor>/gpui-component/src/lib.rs`（vendor 即**当前 0.13.0**权威：**71** 个顶层模块；0.12.0→0.13.0 零增删，0.9.0→0.10.0 只新增 `grid_layout`），再读那个模块的 `pub fn`。本仓曾多次出现「库没有 X」的错误结论（Tabs / Switch / TabBar 已作废）。
- **弹层 / 提示 / 进度 / 加载骨架 / 旋转指示器也都是现成的**：`popover` / `tooltip` / `hover_card` / `dialog` / `sheet` / `notification` / `progress` / `skeleton` / `shimmer` / `spinner`——它们自带**入场动效**（fade / slide / spring），不要自己再包一层。
- **容器选型速查（2026-10-28 增补）**：看到"手搓容器"先对号——空态 → `empty::Empty`；label/值只读列表 → `description_list::DescriptionList`；表单（label + 控件 + 列网格 + footer）→ `form::{Form, Field}`（`horizontal()`/`vertical()`/`columns(n)`/`label_width(px)`）；带标题的分组框 → `group_box::GroupBox`；多折叠组 → `accordion::Accordion`（`multiple(true)` 可同时展开）；单折叠块 → `collapsible::Collapsible`；全局状态容器 → `global_state::GlobalState`；窗口边框 → `window_border::WindowBorder`；代码 diff 展示 → `diff::DiffState`（0.8.1）。

**可点元素都要键盘可达**：优先换成语义 `Button`（自带 `track_focus` + `tab_stop`，Enter/Space 在 **KeyUp** 上激活，见下）——选择器 Tab / 状态筛选 / 排序这种自绘可点 `div` 改 `Button` 后同时拿到 hover / 焦点 / 键盘。若确实要自绘，必须 `.track_focus(&handle).tab_stop(true)` 并自己处理键盘激活；且 **`ElementId` 不能随状态变化**（例：id 拼上筛选键 → 一换筛选就丢焦点）。

## 布局与滚动陷阱（项目内已验证）

- **`h_flex()` = `flex_row().items_center()`，交叉轴居中**。把「列」（带 header / footer / 滚动区的 `v_flex`）放进 `h_flex` 必须 `.items_stretch()` 或给列 `h_full()`，否则列高于行时上下同时被裁。正例：`crates/workbench/src/view.rs` 的 `div().h_flex().items_stretch().flex_1().min_h_0()`。
- **`rems(x)` 的基准是主题字号（默认 16px），不是 Tailwind 的 4px**。`gap_1`（=4px，Tailwind 方法）与 `rems(1.)`（=16px）是两套单位，不要混算；px 意图不要手写 `/ 4.`（曾把树缩进放大 4 倍）。结构尺寸一律引用 `crate::ui::*` 常量。
- **滚动所有权**：Dock 面板的 `#tab-content` 是 `absolute().size_full()` + `overflow_y_scroll`，**不产生滚动**；面板自己要有 `flex_1() + min_h_0()` 的滚动主体并挂 `overflow_y_scrollbar()`。滚动条要贴滚动区域边缘——`Scrollable` 挂在拥有整块内容的元素上，内距放在它内部，不要在外面再包一层 padding。
- **允许收缩的 flex 子元素要 `min_w_0()` / `min_h_0()`**（`flex_1()` 不够）；长文本还要 `text_ellipsis()` 或 `overflow_hidden()`，否则会视觉溢出推挤同行按钮。
- **固定宽度的表格式布局**（每列 `w(rems(N.)).flex_none()`）必须配横向滚动，否则列一多必然溢出。

## 状态与副作用

- `render` 是纯读路径：不做 I/O（`Runtime::new` / `block_on` / `fs` / 打开数据库）、不写 `Shared`、不解析 JSON、不深拷贝大集合。副作用回事件路径（`Shared` 更新 + `cx.notify()`）。
  - 已知反例（技术债）：`panels/editor.rs` 的连接详情卡在 render 内调 `load_navigator_tree` **同步读分析库文件**（真读盘，缓存键 = 当前连接）；另有 render 内**写状态 + 入队后台任务**（`database/src/nav_view/rows.rs` 的 `render_connection_row` / `render_nav_node` → `ensure_nav_loaded`、`panels/scratchpad_panel.rs` 的 `render_scratchpad`；I/O 在工作线程）；`project/ui.rs` 的 `render_settings` 每帧 `fs::metadata`。更重的一类是**事件路径**同步 I/O（`block_on` 阻塞 UI 线程）：`nav_host.rs` 4 处 + `scratchpad_panel.rs` 14 处，见 `docs/architecture/layout/panels-modules.md` §4。
  - 属性面板（`panels/property_panel.rs`）是**纯读 render 正例**：加载走事件路径入队（`show_properties`）+ 后台轮询回填（`props_pump`），`render_property_panel` 只读 `PropertyState`；Select 常驻下拉用 `window.use_keyed_state` 惰性创建状态（gpui 渲染管线状态设施，非副作用），确认提交走 `run_property_edit` 事件路径。
- 重复元素（列表 / 树 / tab / 协议链）的 `ElementId` 用业务键（`conn.id` / `node.key` / 稳定名称），**不用下标**——下标在增删与「最新在前」插入后会让 hover 等按 id 记录的状态串行。

## 颜色语义

- 取色一律 `cx.theme().colors.<字段>`；`border` 是描边色，**不当文字色/大面积填充**；对话框内用 `list` / `list_hover` / `list_active` / `popover`，不要拿 `sidebar_accent`。
- 状态文案按语义取色：成功 `success` / 失败 `danger` / 提示 `info`；同一个 `notice` 字段不要一律一个色（项目内已出现「失败用 info」「成功用 danger」两处反向误用）。
- 不要用 `rgb(...)` / `hsla(...)` 造色（`settings_view.rs` 曾用裸 hex）；透明用 `transparent_black()`。

## 字体（硬约束）

- 等宽族一律 `theme.mono_font_family.clone()`，正文族用 `theme.font_family`。**禁止** `.font_family("monospace")` / `"Consolas"` 这类族名字面量：字面量绕过 `gpui-component` 的 `theme::mono_font::resolve_default_mono_font`（Windows 在默认等宽族缺失时按 `Cascadia Mono → Courier New → .SystemUIFont` 兜底），族名解析不到时 GPUI 在首帧布局直接 panic，`Font::fallbacks` 救不了。
- 字体族与字号只由主题键决定：`font.size`（默认 16）/ `font.family` / `mono_font.size`（默认 13）/ `mono_font.family`，改 `assets/themes/*.json` 就全局生效。不要在代码里另写字号数值；结构尺寸用 `rems()`，它的基准就是 `font.size`。
- `assets/fonts/` **不会**自动加载（gpui 不扫目录，项目当前零内置字体）。要内置字体必须显式 `cx.text_system().add_fonts(vec![bytes])`（`gpui-pre` 0.3.16 `src/text_system.rs:304`；会清字体缓存并 `font_generation += 1`）。

## 本地化（两套 i18n，别混）

- 自有文案走 `shared::i18n::tr("中文原文")`：key 就是中文原文，`locales/zh.json` + `en.json` 编译期 `include_str!` 内嵌、惰性解析。
- 组件库自带文案（Dialog 的确认/取消、Select 占位、Empty、Pagination、Diff…）走 `gpui-component` 内建的 rust-i18n（`vendor/gpui-kit-1.1.0/crates/component/locales/ui.yml`，7 种语言），是**另一套全局状态**。唯一同步点是 `SettingsService::set_locale`（`crates/settings/src/service/appearance.rs`）：`gpui_kit::component::set_locale(locale.component_code())`；启动首帧（`app/src/main.rs`）与运行时切换共用该入口，别在别处再调一次。
- **语言码必须映射**：存储码 `Locale::code()` 是 `zh`，组件库语言键是 `zh-CN`（`ui.yml` 的块名）。直接透传 `zh` 会被 rust-i18n 静默回退 `en` 且不报错——用 `Locale::component_code()`。
- 新写交互控件不要把 `cancel_text` / 占位符留空指望“组件自动翻译成中文”：那属组件库文案，只有 locale 同步后才会切换（历史现象与背景见 `docs/architecture/ui/i18n.md`）。

### 写新 UI 时的翻译三条铁律（覆盖实战踩出来的）

1. **常量 / 静态表不能就地 `tr`**：`const` / `static`（如 `settings::registry::REGISTRY`、`mock::generator_catalog::specs.rs`、
   `driver::property_spec::DRIVERS`）里的中文是**数据原文**，常量上下文调不了 `tr` → 一律「表里存原文，只在渲染出口 `tr(...)`」。
   静态表的 `label` 还可能被当**查找键 / 折叠状态键**（`generator_library/mod.rs` 的 `spec.label == picked`、
   `expanded.insert(category.label().to_string())`）→ 方法体与表原文一律不动，只包纯显示位。
2. **`tr` 只接 `&'static str`**：遇到返回 `String` 的 `label()` / `hint()` 用 `shared::i18n::tr_dyn(&x)`；`TitlebarOptions::title`
   是 `Option<SharedString>` → `tr(..).to_string().into()`。
3. **`Tab::new(..)` 第一个参数是 tab 标识不翻**；交互动作的实参（`picked_config(...)`、`DropdownItem` 值）不翻——
   翻译只作用于 `.child/.label/.tooltip/.title/.placeholder/.text` 与 `Text::new` / `MenuItem::new` / `PopupMenuItem::{new,label}` 这类显示位。
   纯数据模块没有 `use` 行时用全路径 `shared::i18n::tr(..)`；`mod shared;` 遮蔽同名 crate 的模块里用 `use ::shared::i18n::tr;`。

## 注释约定

- 注释与文档一律简体中文，说明非显而易见的意图、约束、取舍；不写复述代码的注释

## 常用组件速查

- **TitleBar**：自带窗口拖拽与窗口控制按钮（Windows 上按钮只需 `window_control_area` hitbox，点击由系统触发，无需 `on_click`）。窗口用 `TitleBar::window_options()` 创建（`appears_transparent`）
- **DockArea**：`set_dock` / `toggle_dock` / `remove_dock` / `is_dock_open` / `has_dock`（三模式用法见 rds-layout skill）
- **Button**：`.icon(...).size(px(28.)).ghost().toggled(bool).label(...)`
- **StatusBar**：`.left(...)` / `.right(...)`
- **Input**：`Input::new(&InputState)`；InputState 用 `cx.new(|cx| InputState::new(window, cx))` 创建
  **程序化写值不发事件**：`InputState::set_value(..)` 内部临时 `emit_events = false`（gpui-base `input/base/state.rs`），所以订阅了 `InputEvent::Change` 的地方**不会**因程序化写入而触发——「用户改了才做」的副作用（标脏 / 落库 / 搜索）要靠真敲键；反过来程序化回填也不会把副作用重跑一遍（这正是想要的）。

## 窗口测试（GPUI headless）

写视图测试时按 `crates/project/src/ui/tests.rs` 的骨架来：

- 标注 `#[gpui_kit::test]`，参数用 `cx: &mut gpui_kit::TestAppContext`；进入测试先 `cx.update(gpui_kit::init)`（主题/组件/输入）；依赖需在 crate 的 `[dev-dependencies]` 启用 `gpui-kit = { workspace = true, features = ["test-support"] }`
- 需要窗口时 `cx.add_window_view(|window, cx| MyView::new(window, cx))` 拿到 `(Entity<V>, &mut VisualTestContext)`；渲染一帧用 `cx.update(|window, cx| window.draw(cx).clear(cx))`
- **安全模式：不要通配导入**。`use gpui_kit::*` 或 `use super::*` 会把 gpui 的 `test` 属性宏带进作用域，而 `#[gpui_kit::test]` 展开出的裸 `#[test]` 会解析到它自己 → `recursion limit reached while expanding #[test]`（提高 `recursion_limit` 只会让需求跟着翻倍，不要加）。测试模块里显式列举依赖，别忘这些 trait：`AppContext as _`（`cx.new`）、`StyledExt as _`（`v_flex`）、`Styled as _`（`gap_2` / `size_full`）、`FluentBuilder as _`（`when_some`）、`ActiveTheme as _`、`WindowExt as _`（`has_active_dialog`）
- **模态对话框**（`window.open_dialog` / `open_alert_dialog`）要求窗口根是 `gpui_kit::component::Root`：`cx.add_window_view(|window, cx| Root::new(view, window, cx))`；且宿主视图的 `render` 要自己挂 `Root::render_dialog_layer(window, cx)`，否则对话框不渲染。断言用 `window.has_active_dialog(cx)`
- 图标资产未注册时静默渲染为空（不 panic），测试无需 `set_assets`
- 测试里的其他依赖（存储 / 设置服务 / 后端口）用测试桥替身，只记录调用，不接真实宿主
- **验证「键盘能操作」**：先 `window.draw(cx).clear(cx)`（Tab 顺序来自上一帧布局），再循环 `window.focus_next(cx)` 逐个停靠，最后发键。**激活发生在 `KeyUpEvent`**：gpui 的可点元素在 key up 上派发 `ClickEvent::Keyboard`，所以 `cx.simulate_keystrokes("enter")`（只发 KeyDown）不会触发点击，要 `cx.simulate_event(KeyDownEvent { .. })` + `cx.simulate_event(KeyUpEvent { .. })` 各发一次；断言**业务状态真的变了**而不是「焦点非空」。参考 `crates/project/src/ui/tests.rs` 的 `picker_controls_activate_from_the_keyboard`
- **菜单断言不要指望读 `PopupMenu` 内部**（0.6.1 / 0.7.0 / 0.7.1 都只暴露 `is_empty()`，2026-10-02 复核 0.7.0、2026-10-11 复测 0.7.1）：把「菜单长什么样」抽成纯函数（顺序 / 文案 / 图标 / 可用性），渲染只按 id 挂事件，测试断言纯函数。参考 `crates/project/src/ui.rs` 的 `project_menu_entries` + `tests.rs` 的 `menu_spec_*`
- **宿主交互测试走生产入口**：不要直接调 `state.open(...)` 或自建一份状态，而是通过宿主面板的方法（如 `EditorPanel::request_new_connection`）驱动——否则订阅、宿主通知等副作用不会被覆盖（曾因此漏掉一个必现的重入 panic，仅 `dialog_host_layer` 这类走入口的测试能拦住）；断言需要内部状态时由宿主提供只读访问器（如 `dialog_state()`）
- **点击用 kit 的测试 API，不要手算坐标**：`gpui_kit::test::TestWindowExt` 提供 `find` / `try_find` / `click` / `click_at` / `hover` / `scroll` / `drag_to` / `press` / `input`（与 `ElementSnapshot` 快照）。它自己先 `render_frame` → 取观测快照的 bounds → 发鼠标移动 → 命中测试，比 `debug_bounds` + `point(x, y)` 可靠；代价是目标元素必须带 `.id(...)` **加 `.test_support()`**（`Element::id()` 为 `None` 的组件——如 `Button` 这类 `RenderOnce`——观察不了，给它套一层带 id 的 `div`）。`snapshot.focused()` 会 panic，除非该元素是以 `.test_support().track_focus(&handle)` 观察的。
- **`find` 比 `debug_bounds` 强在哪**：`visible()` 能区分「不在元素树里」（`try_find` → `None`）与「在树里但被裁 / 隐藏 / 透明」——`debug_bounds` 只回答后者之外的一半（隐藏元素也登记），所以“展开后才出现”这类断言以前其实是弱断言；`find` 取不到时 panic 信息里带**已登记路径**（id 拼错一眼可见）；`ElementSnapshot` 还带 a11y 事实（`role` / `label` / `selected` / `checked` / `disabled` / `value`，取决于组件有没有写 a11y info）。两个实测例外：① 组件 `Scrollable`（`overflow_y_scrollbar`）渲染时会把**内层元素的 id 换成 `(caller, "content")`**（`scrollable.rs` 的 `self.element.id(content_id)`），那个元素的 id 进不了观测（继续用 `debug_selector`）；② `dialog-layer` 是上游 gpui-component 的 debug_selector。
- **首帧 ≠ 稳定帧**：对话框内容会在头几帧继续长高（实测第 5 帧才稳定），拿首帧当几何基线做前后对比会得到偏差；先空出几帧再量（推时钟的 spring 帮助函数同理）。
- **改完状态要 `window.refresh()` 再 draw（0.10.0 / gpui-fast 0.1.17 起）**：未被失效的保留子树在 `window.draw` 时被**原样重放**，不重跑 `render`/`paint`。只改字段、只 `notify` delegate 之后直接 draw，读到的是**上一帧**，用例会假红/假绿。口径：`cx.update(|window, _| window.refresh());` 再 `window.draw(cx).clear(cx)`，并在注释里写明这是帧语义而非放宽断言。参考 `crates/result_panel/src/panel/tests.rs`、`connection_render_matrix::settle_reveal`、`crates/database/src/nav_view/tests.rs::redraw`。
- **0.13 起开窗是异步任务**：`cx.open_window(...)` 返回的 `Task` 要在 poll 之后才把窗口落进 `cx.windows`，所以断言 `open_window_count(cx)` / 窗口内容的用例，必须先在触发动作后 `cx.run_until_parked()`（`gpui-fast-0.1.22/src/app/test_context.rs:630`）。
- **headless 下鼠标点击到不了对话框层**：`Root::render_dialog_layer` 的内容走 deferred 子树，实测同样结构的行在**普通窗口**里一点就中、放进对话框就中不了（本仓已有两处同款注记：`analytics_resource/tests/dialog_window.rs`、`editor/src/view/tests.rs`）。所以对话框用例的口径是：**断言层真渲染 + 直接调提交函数**（与按钮回调同一函数）；想要“真点击”就把控件抽到**不带对话框**的窗口用例里钉（例：`connection_dialog/helpers.rs::tests::header_interaction`）。
- **组件内 spring 在 headless 下不会自己走**：`spring` 取 `background_executor().now()`，要“推时钟 + 出帧”成对做（`cx.background_executor().advance_clock(Duration::from_millis(16))` + `window.draw(cx).clear(cx)`，循环到收敛）；只 `draw` 不推时钟，让步永远停在原处（断言高度永远等不到变化）。

## 动效（0.7.1 已有，禁止手搓）

动画能力**就在 gpui-kit 里**（`Animation` / `AnimationExt` / 缓动函数都在 `gpui_kit::*` 顶层，来自 `gpui-pre` = crate `gpui`）：

```rust
// 循环呼吸（骨架屏 / 「连接中」徽标这类**暂态**指示器）
element.with_animation(
    // id 必须**逐行唯一**（业务键，不要下标）；动画不会因重渲染重启动，要重启用 epoch 换 id
    SharedString::from(format!("nav-badge-pulse-{scope_key}::{}", conn.id)),
    Animation::new(Duration::from_millis(ui::NAV_BADGE_PULSE_MS))
        .repeat()                               // 不 repeat 就是一次性的（oneshot）
        .with_easing(bounce(ease_in_out)),      // **循环缓动必须首尾同值**（bounce：0→1→0）
    |el, delta| el.opacity(1.0 - delta * 0.5),
)
```

- **不手搓 `window.request_animation_frame()`**：装饰性动画的官方入口是 `with_animation`（它自己申请帧，并自动尊重 `App::reduce_motion`）。
- **循环缓动必须首尾同值**：`bounce(f)` / `pulsating_between(min, max)` 专为此设；拿 `ease_in_out`（0→1）做循环，每圈接缝会“啪”地跳一下。
  先想 `reduce_motion` 下会停在哪一帧：`AnimationElement` 在减弱动效时给 `delta = 0` 并停帧——`bounce` 在 0 处是 1.0（静止时外观正常），`pulsating_between` 停在中值（静止时像蒙了一层）。
- **只给暂态挂**：循环动画会让窗口**每帧重绘**；稳态（已连 / 未连 / 失败）挂上就是纯消耗（上游动效规范：动效解释变化，不做常驻装饰）。
- **只能改透明度 / 颜色 / 位移**：gpui 的 `Style` 没有 transform，`Transformation`（rotate / scale）**仅服务 SVG**；`div` 不能缩放。
- **缓动函数位置不一样**：`linear` / `quadratic` / `ease_in_out` 是函数（直接用），`ease_out_quint()` / `bounce(f)` / `cubic_bezier(..)` 是**工厂**（要加括号）。
- **值补间与关键帧**（不做元素包装）在 `gpui_base::motion`：`transition(id, target, Transition::new(d), window, cx)` / `animate_keyframes` / `spring` / `MotionReveal`（手风琴式展开）——均在 **render 里**调。入场 / 退场组合动效用 `gpui_base::animation::EffectTransition`（`gpui_base::animation::Transition` 是它的废弃别名，别与 `motion::Transition` 混淆）。
- **组件自带的动效别重复实现**：`Spinner`、`Skeleton`、`Progress::loading`、`TabBar` 指示条（spring）、`Dialog` / `Popover` / `Tooltip`（入场）、`Collapsible` / `Accordion`（展开）。
- 项目实例：`crates/database/src/nav_view/rows.rs::render_connection_row`（仅「连接中」徽标呼吸）+ `crates/database/src/nav_view/primitives.rs::nav_badge_pulses`（纯函数，带单测）；常量 `ui::NAV_BADGE_PULSE_MS`。展开 / 收起见 `crates/workbench/src/components/connection_dialog/helpers.rs::outline_section`（决策 #108）。
- 上游规范：本地包 `D:/ABDM/Compressed/gpui-kit-main/gpui-kit-main/skills/gpui-kit-design-guides/references/design-guides.md` §Motion。

## 0.6.1 → 0.7.0 差异清单（2026-10-02 对锁定源码实测）

升级 0.7.0 已合入 main（`Cargo.toml` / `Cargo.lock` = 0.7.0，2026-10-01 verify 分支验证后合回）；**0.7.1 已在本仓分支 `refactor/ui-standalone` 完成文件级 + 编译级升级（2026-10-11）**。API 表面变化**很小**，但行为有回归实例，对照如下：

| 类别 | 0.6.1 → 0.7.0 |
| --- | --- |
| 组件模块 | **+4 无删除**：`carousel`（数据展示）、`empty`（空态）、`questionnaire`（表单问卷）、`toolbar`（按钮组） |
| `switch::Switch` | +`tab_index` / +`tab_stop`（键盘可达补齐） |
| `dock` | +`set_close_button_visible`；**-`set_tiles_scrollbar_mode` / -`tiles_scrollbar_mode`**（tiles 滚动条模式 API 已移除，改用标准 scroll 装配） |
| `theme` | +`update` |
| `popover` | +`arrow` / +`offset`（箭头与偏移定制） |
| `button` / `input` / `tab` / `list` / `select` / `combobox` / `checkbox` / `radio` / `text` / `menu` | **pub fn 无变化**（2026-10-02 逐个 diff 实测） |
| `h_flex` | 定义两版相同：`flex().flex_row().items_center()`（styled.rs 逐字一致） |
| 行为回归实例 | 「连接对话框卡片标题双重居中」为 0.7 行为回归（**非** `h_flex` 定义变化）：0.7 下标题在容器内双向居中，已用 `section_header` + `w_full`（`connection_dialog/helpers.rs`）修复为左对齐；在 0.7 新增代码遇到"莫名居中 / 莫名被裁"先查 flex 祖先的 `justify_center` / `items_center` 组合 |

> 经验结论：0.6.1 → 0.7.0 是**源码兼容的增量升级**（表面 API 几乎不变），本项目已实测完成迁移（`connection_dialog` 五 Tab / 列表 / 左对齐均按 0.7 验证）。新增代码直接按 0.7.1 写（0.7.0 兼容写法同样有效），无需兼容 0.6.1 写法；若遇编译错先 `grep -rn "pub fn" <0.7.1 源码>` 查证，不凭 0.6.1 记忆猜。

### 0.7.0 → 0.7.1 差异（2026-10-11 对锁定源码 + vendor 实测）

| 类别 | 0.7.0 → 0.7.1 |
| --- | --- |
| 组件模块 | **+1 无删除**：`speech`（语音识别输入，`SpeechButton` / `Microphone`）；0.7.0 = 67 → 0.7.1 = 68 |
| `ThemeColor` 字段集 | **141 → 141 无变化** |
| `button` | **focus 样式重构**：`FocusLine`（`Outside` / `Edge` / `Inside`）三态焦点线 + `focus_style(...)`（原 `focus_ring_style` 调用点改）；filled 按钮焦点线用自身前景色 0.6 透明度。**不是尺寸/API 变化**，`.compact()` 等接口不变 |
| `menu/popup_menu` | +4 行（shortcut 渲染保持：`PopupMenuItem::action` + `render_key_binding`，`is_empty` 仍在） |
| `dock/tab_panel` | 无变更（vendor patch `title_suffix` 可干净重放） |
| 依赖 | `gpui-pre` `=0.3.7` → `=0.3.8`；`lsp-types` ^0.97 不变 |
| 门面符号 | gpui-kit 20 → 21、gpui-base 1572 → 1584（均 0 删除） |
| 已知风险 | vendor patch 升级后会被静默弃用（`patch … was not used in the crate graph`），0.7.1 下已重新生效；换版本时先看 `cargo tree -d` 确认 patch 命中 |

### 0.12.0 → 0.13.0 差异（2026-12-13 对 vendor 实测）

顶层 `pub mod` **71 → 71 零增删**，主题键 **141 不变**，所以这一版没有"新模块可用"，改动集中在**既有组件的签名放开与行为修正**，以及一处**必须改写的 breaking**。

| 类别 | 0.12.0 → 0.13.0 |
| --- | --- |
| **breaking** | `App::open_window` / `AsyncApp::open_window` 返回 `Task<anyhow::Result<WindowHandle<V>>>`；`open_window_sync` 降为 `pub(crate)`，`Task` 无 `expect` / `is_err` / `now_or_never`。所有调用点必须改成 detach / spawn（见「开窗（0.13 起异步）」） |
| `dock` | `PanelStyle` 被 `GroupChrome` 取代（`group.chrome() == GroupChrome::Auto` 顶替 `panel_style() == PanelStyle::Auto`，枚举在 `gpui-base/src/dock/tab_group.rs:68`）；`set_close_button_visible` 等其余签名不变 |
| `sidebar` | `SidebarMenuItem::id(ElementId)`（`sidebar/menu.rs:330`）—— 上游正式支持显式 id，改名时用 id 保持展开态，**不要再打私有补丁**（本仓原 `key` / `element_id` 补丁已删） |
| `menu` | `MenuItem::presentational()`（`menu_item.rs:74`）+ `.a11y_disabled()`（`:189`）；`PopupMenuItem::Separator` 走它，**分隔线自己不要再手写一行 div** |
| `setting` | `render_sidebar(state, selected_index, filter, ..)` 新增 `selected_index` 形参（`setting/settings.rs:237`） |
| `table`（能力放开） | `TableState::multi_sort(bool)`（`table/state.rs:638`，多列排序）、`TableState::frozen_rows(usize)`（`:712`，冻结顶部行）；`DisplayMap::offset_to_display_row` 转为 `pub`（`gpui-base/src/input/editor/display_map/display_map.rs:538`） |
| `input` / 编辑器（能力放开） | `InputBaseState::selections() -> Vec<(Range<usize>, bool)>`（`gpui-base/src/input/base/state.rs:4083`，多光标选区只读视图，可替代本仓 `collapse_cursors` 补丁）；`line_number_width() -> Pixels`（`:917`，行号槽宽度不再自己算） |
| `text`（TextView，能力放开） | `TextState::hit_testable(bool)`（`gpui-base/src/text/state.rs:321`）、`source_offset_for_point(Point<Pixels>) -> Option<SourceHit>`（`:839`）—— 命中测试与坐标→源码位置不再自建 |
| `dialog` | `DialogId` + `WindowExt::close_dialog_by_id(DialogId, cx)`（`window_ext.rs:117`）；`Root` 侧同名额（`root.rs:578`），按 id 关对话框不必再扫栈 |
| `lsp` | inlay **全链路已在核心里**：`InlayHintProvider` trait（`gpui-base/src/input/editor/lsp/inlay_hints.rs:31`）→ `Lsp::update` 每次文本变更调 `update_inlay_hints`（`lsp/mod.rs:141`，内部 100ms debounce）→ 转 `Inlay` → `input/base/element.rs:3439` 绘制 → `sync_inlay_hint_widths` 参与软换行。缺的只是 provider 注入：`inlay_hint_provider` 默认 `None`（`lsp/mod.rs:56/98`）且上游未给公开 setter |
| 依赖 | `gpui-fast` 0.1.20 → **0.1.22**（新增 `gpui-fast-d3d11`）、`gpui-pre` 0.3.15 → **0.3.16**（移除 `gpui-pre-collections` / `gpui-pre-ztracing` / `gpui-pre-ztracing-macro`，新增 `gpui-pre-d3d11`）、`taffy` 0.15.0 → 0.16.1、`tree-sitter` 0.26.13 → **0.27.2**、新增 `jiff` 0.2.46 系列 |
| 私有补丁面 | 27 处 → **23 处**（22 修改 + `table/hit.rs` 新增）：`lib.rs` 注释、`menu_item.rs` 整文件、`input/input.rs` 与 `popup_menu.rs` 的缩进、`sidebar/menu.rs` 的 `key`/`element_id` 共 5 处已由上游吸收，详见报告 §4 |

> 迁移经验：0.13 的 breaking 只有 `open_window` 一条，但它在本仓命中 **13 个文件**（其中 **7 个是 example**：result_panel / editor lineage / connection_dialog 两处 / settings / mock / insight）。`cargo check` 一次报不完全部调用点，按「本 crate → examples → tests」顺序过一遍更省时。

## 查 API（版本对齐，必读）

- **权威源（首选）是本地 vendor 源码**：`vendor/gpui-kit-1.1.0/crates/component/src/` 与 `vendor/gpui-kit-1.1.0/crates/base/src/`（与 `Cargo.lock` 解析一致；**当前 1.1.0**，含项目私有 patch **23 个文件**=22 处修改 + `crates/component/src/table/hit.rs` 新增，逐文件清单与三方合并决策见 `docs/architecture/dependencies/gpui-kit-1.1.0-upgrade-report.md` §3 / §4）。不确定 API 时 `rg -n "pub fn xxx" vendor/gpui-kit-1.1.0/crates/component/src/`，或直接读 `src/` 对应文件。
  gutter / 折叠箭头这一族（`GutterMarker`、`gutter_marker_column`、`gutter_note_pin`、`toggle_fold_at_row`，以及 2026-12-27 新增的 **`FoldControls` 三档 + `set_fold_controls`**，落设置项 `editor.show_folding_controls`）都在私有 patch 里，**不要再手搓箭头 / 书签列**。
- **0.8.1 起的 API 变化（gpui-pre 0.3.10+，当前 0.3.16）**：`Modifiers::secondary()` 需 `&App` 参数（原无参；0.3.16 实测仍在 `keystroke.rs:527`）；纯函数（无 cx）里用编译期平台等价判断（mac = `platform`，其余 = `control`），见 `crates/analytics_resource/src/resource_view.rs::classify_click`。
- **次选 crates.io 解包源码**：`D:/Dev/Rust/.cargo/registry/src/mirrors.tuna.tsinghua.edu.cn-4dc01642fd091eda/` 下的 `gpui-fast-0.1.24/` 等第三方 crate（kit 本体已不再从 registry 取，见 vendor；每次升级后目录名要跟着改，别指着旧版本目录查新 API）。
- **本 skill 的组件清单 / 尺寸档位 / 行为描述按 0.7.1 实测**（2026-10-11）；0.8.0 差异（TabBar `track_scroll`/`menu`/`max_width`、TabVariant Folder、ScrollableMask::vertical_wheel、TabReveal、Dock tab_panel 原生接线等）见 `docs/architecture/ui/gpui-kit-0.8.0-upgrade-report.md` §7；0.10.0 差异见 `docs/architecture/dependencies/core-packages-2026-11-22-upgrade-assessment.md` §2 / §11；0.13.0 差异见 `docs/architecture/dependencies/gpui-kit-0.13.0-upgrade-report.md` §5 / §7；**1.1.0 差异见 `docs/architecture/dependencies/gpui-kit-1.1.0-upgrade-report.md`**；若本 skill 与 vendor 冲突，以 vendor 为准并回写本 skill。
- 本地 `D:\ABDM\Compressed\gpui-kit-main\gpui-kit-main` 是 main 分支快照，不是锁定版本：与 vendor 仍有文件差异。它只用于读 `skills/`（coding-guides / design-guides）与 `docs/` 等**规范类内容**；**禁止**拿它的函数签名 / 组件清单当锁定版本的 API 依据。
- 上游设计规范（选组件、版式、文案、动效）看本地包的 `skills/gpui-kit-design-guides/references/design-guides.md` 与 `skills/gpui-kit/references/coding-guides.md`（规范性文件，优先于任何示例代码）。
- 找不到 API 时：宁可在该组件源码里找等价能力，也不要凭 React / CSS / 旧版 GPUI 经验“推断”一个方法名。
