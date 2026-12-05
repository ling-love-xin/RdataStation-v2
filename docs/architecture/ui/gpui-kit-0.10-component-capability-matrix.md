# gpui-kit 0.10 组件能力矩阵（逐组件核实）

> **⚠️ 已被取代（2026-12-06）**：项目已升级到 gpui-kit **0.12.0**，本文的版本基线、模块行数、
> 状态判定均已过期。**现行依据为** [`gpui-kit-0.12-component-capability-matrix.md`](./gpui-kit-0.12-component-capability-matrix.md)。
> 本文仅作历史记录保留，并特别提示两处已被证伪的结论（不要据此施工）：
> ① `native_menu` 记为"0 处"——实际在用（`crates/editor/ui/src/body/context_menu.rs:20`）；
> ② `command` 记为"自建替代"——实际在用（`crates/app/src/function_manual.rs:12`）。
> 根因：本文按"文件里定义了 `pub`"统计公开面，把 `pub(crate) use` 的内部件也算作能力。

> 配套文档：`docs/architecture/dependencies/core-packages-2026-12-01-upgrade-assessment.md` §5.7（释放度）/
> §5.9（台账）/ §5.10（结果集盘点）/ §5.11（未触达）/ §5.12（highlighter 深挖）。
> 本文回答三件事：**每个组件到底是什么**（性质）、**它真正能做什么**（能力，只列源码里真有的公开方法名）、
> **我们用到什么程度**（状态，附证据）。
>
> **数据来源**：`vendor/gpui-component` 0.10.0（与 `Cargo.lock` 一致，含私有 patch）。三个可复跑脚本：
> - `.rds/tmp/comp_surface.py` → `comp_surface.txt`：模块行数 / `pub fn` 数 / 公开类型 / 模块与类型文档首行
> - `.rds/tmp/comp_fns.py` → `comp_fns.txt`：每模块去重后的公开方法名（≤30 个/模块）
> - `.rds/tmp/comp_usage.py` → `comp_usage.txt`：每模块在本仓 `crates/`（1364 个 `.rs` 文件）里的
>   **`component::<模块>` 路径引用次数**
>
> **口径局限（已知）**：路径统计漏两类——①扩展 trait（`WindowExt::open_dialog`、`Root::push_notification`）；
> ②经 `component::` 重导出的类型（`Theme`/`Icon`/`TitleBar`/`Size`）。这些模块在表里标 `[间接]`，
> 状态按实际调用点判定，不按路径计数。

---

## 1. 先分清"性质"：70 个模块其实只有四种东西

这是 0.9/0.10 重构后的结构事实，直接决定查证路径：

| 性质 | 含义 | 模块 |
|---|---|---|
| **门面 Facade** | 只有 `pub use`，行为在别处（多为 `gpui-base`）。用它是为了拿类型/函数，不等于"用了一个控件" | `global_state`(9 行)、`history`(1)、`searchable_list`(13)、`component_traits`(2)、`element_ext`(34)、`virtual_list`(22)、`index_path`(14)、`window_ext`(282)、`styled`(327)、`icon`(385)、`root`(849)、`lib`(181)、`text`(3961，兼容门面) |
| **皮肤层 Skin** | **行为在 `gpui-base`，component 只负责长什么样**。模块文档原话即 "Base owns X, everything here is appearance" | `grid_layout`(105)、`resizable`(151)、`scroll`(1201)、`tree`(145)、`questionnaire`(2249)、`plot`(663) |
| **控件 Widget** | 行为 + 外观都在 component：`new()` 出元素，需要交互的另配 `State`/`Delegate` | 见 §2.2–§2.6 的 40+ 项 |
| **重型复合 / 设施** | 不是"一个控件"，是一整套子系统或全局设施 | `table`、`dock`、`diff`、`chart`、`input`、`highlighter`、`theme`、`setting`、`command`、`native_menu`、`notification`、`speech`、`window_border`、`touch_selection`、`sizing`、`inspector` |

**四种性质最容易看错的是这五个**：
- `text` 看着像富文本控件，实际是 `gpui-base` 的兼容门面（模块文档自称 "Compatibility facade for rich text now owned by `gpui-base`"）——真正的 markdown/html 能力在 base 的 `TextView`。
- `plot` / `grid_layout` / `resizable` / `scroll` / `tree` / `questionnaire` 看着像控件，实际只有皮肤，行为在 base。
- `inspector` 不是"属性检查器面板"，是 Ctrl+Shift+I 的元素调试器。
- `native_menu` 不是"更好的 menu"，是没有 OS 原生弹出能力时的回退（把 `PopupMenu` 画进 `Root` overlay）。
- `command` 是命令面板子系统（`CommandState` + `CommandDelegate` 式数据源），不是"一个菜单"。

---

## 2. 逐组件矩阵

体量列 `行数/pub fn 数`（来自 `comp_surface.txt`）。状态口径：
`✅完全` = §5.7 符号命中率 100% ｜ `🟡部分` = 在用但命中率 <100%（括号给比例）｜ `⚪在用` = 有调用点、未逐项核
｜ `🔵间接` = 经扩展 trait / 重导出在用 ｜ `⛔未用` = 0 引用且无自建 ｜ `🧱自建` = 有同类自建

### 2.1 布局与容器

| 组件 | 行数/pubfn | 性质 | 能力（源码真有的公开方法/类型） | 我们 |
|---|---|---|---|---|
| `dock` | 4101/38 | 重型复合：面板停靠 | `DockArea`/`Dock`/`Panel`/`PanelView`/`DockSkin`/`DockToggleEvent`/`DragPanelPreview`；`Dock::new`/`placement`/`is_open`/`area`/`dock_area`/`panel`/`panel_handle`/`panel_title`/`set_visible`/`from_view`；`DockSkin`：`set_panel_style`/`set_tab_bar_variant`/`set_toggle_button_visible`/`set_close_button_visible`/`set_collapsed_tab_bar_visible`/`toggle_dock_by_user`/`report_user_toggle`/`resizing_dock`/`toolbar_visible`/`menu_visible` | 🟡 50%（97/194，66 处引用） |
| `resizable` | 151/5 | **皮肤层**（band/光标/拖拽归 base） | `h_resizable`/`v_resizable`/`resize_handle`/`resize_handle_appearance`/`render_resize_handle` | 🟡 64%（25/39，4 处） |
| `scroll` | 1201/2 | **皮肤层**（滚动所有权归 base） | `Scrollable`/`ScrollableElement`、`id`、`scroll_bounce` | 🟡 只差 `scroll_bounce`（33 处引用） |
| `grid_layout` | 105/1 | **皮肤层**（0.10 新增） | `grid_layout(...)`：给 base 的 GridLayout 套主题间距/动效 | ⛔ 0 处 |
| `sidebar` | 1681/37 | 控件：侧栏骨架 | `Sidebar::new`/`side`/`header`/`footer`、`active`/`collapsed`/`collapsible`/`default_open`/`click_to_open`/`click_to_toggle`/`disable`/`context_menu`/`suffix`/`icon`/`key`/`label_style`、`SidebarGroup`/`SidebarMenu` | ⚪ 1 处（`workbench/src/view/mod.rs`） |
| `status_bar` | 116/3 | 控件：窗口底部三区栏 | `new`、`left`、`right`（`impl Styled`，故 `.h()` 生效；默认 `py_1 + text_xs + border_t`，**无固定高**） | ✅ 100%（3 处） |
| `title_bar` | 550/4 | 门面 + 控件 | `TitleBar`、`TitleBarOptions`、`window_options`、`appears_transparent` | 🔵 类型在用 |
| `window_border` | 530/6 | 设施：窗口圆角/阴影/边缘命中区 | `WindowBorder`、`window_border`、`window_paddings`、`window_corner_radii`、`shadow_size`、`resize_hit_size` | ⛔ 0 处。我们自建 Mica 材质（`settings/window_material.rs`），但**圆角/阴影/resize hit 从未评估** |
| `separator` | 155/7 | 控件（最轻） | `vertical`/`horizontal`/`vertical_dashed`/`horizontal_dashed`/`dashed`/`label`/`color` | ⚪ 12 处 |
| `group_box` | 216/8 | 控件：带标题分组框 | `new`/`id`/`title`/`title_style`/`content_style`/`footer`/`from_str`/`as_str` | ⚪ 1 处 |
| `toolbar` | 379/11 | 控件：命令按钮行（roving 焦点） | `new`/`label`/`content`/`contents`/`children`/`child`/`disabled` | ✅ 100%（6 处） |
| `tree` | 145/4 | **皮肤层**（`TreeState` 归 base） | `tree(...)`/`new`/`context_menu`/`scroll_bounce` | ⚪ 1 处（`result_panel/src/panel/tabs.rs`） |

### 2.2 按钮与动作

| 组件 | 行数/pubfn | 性质 | 能力 | 我们 |
|---|---|---|---|---|
| `button` | 3952/77 | 控件：7 变体 + 图标按钮 + 分组 | `Button`/`ButtonGroup`/`Toggle`/`ToggleVariants`/`DropdownButton`；`new`/`label`/`icon`/`color`/`foreground`/`with_base`/`variant`/`is_ghost`/`is_outline`/`is_link`/`is_text`/`is_compact`/`is_icon_only`/`is_disabled`/`rounded`/`border_corners`/`border_edges`/`shadow`/`hover`/`hover_group`/`hover_group_held`/`tooltip`/`tooltip_placement`/`tooltip_show_delay`/`role`/`accessibility_id`/`accessibility_label` | 🟡 77%（46/60，93 处） |
| `menu` | 3633/61 | 控件：菜单族 | `PopupMenu`/`DropdownMenu`/`ContextMenu`/`ContextMenuExt`/`AppMenuBar`；`anchor`/`separator`/`selected`/`checked`/`disabled`/`on_click`/`on_hover`/`element`/`submenu`/`label`/`icon`/`action`/`link`/`build`/`action_context`/`set_action_context`/`min_w`/`max_w`/`max_h`/`scrollable`/`check_side`/`menu` | 🟡 67%（33/49，38 处） |
| `native_menu` | 1386/11 | 设施：无 OS 原生弹出时的回退 | `new`/`menu`/`menu_with_disabled`/`menu_with_check`/`menu_with_icon`/`menu_with_icon_disabled`/`separator`/`submenu`/`is_empty`/`show` | ⛔ 0 处（Windows 走 `menu` 即可） |
| `kbd` | 342/8 | 控件：快捷键徽标 | `new`/`keystroke`/`format`/`appearance`/`outline`/`binding_for_action`/`binding_for_action_in`/`global_binding_for_action`（后三者从 keymap 自动取按键） | ⛔ 0 处；我们有 `shortcut: Option<&str>` 字段但无组件 → **能力空档** |
| `link` | 189/4 | 控件 | `new`/`href`/`on_click`/`disabled` | ⛔ 0 处 |
| `clipboard` | 194/8 | 控件：复制按钮（带已复制反馈） | `new`/`label`/`tooltip`/`accessibility_label`/`value`/`value_fn`（惰性取值）/`on_copied` | ⚪ 1 处 |
| `hover_card` | 245/9 | 控件：悬停触发胶囊卡 | `new`/`anchor`/`trigger`/`trigger_style`/`content`/`open_delay`/`close_delay`/`appearance`/`on_open_change` | ⚪ 9 处 |

### 2.3 输入与表单

| 组件 | 行数/pubfn | 性质 | 能力 | 我们 |
|---|---|---|---|---|
| `input` | 8441/144 | 重型复合：编辑器内核 + 输入控件 + InputGroup | `Input`/`Editor`/`Textarea`/`InputGroup`；`InputState`：`set_value`/`set_highlighter`/`set_highlighter_factory`/`set_editor_style`/`set_fold_placeholder_renderer`；`clear_button`/`appearance`/`bordered`/`disabled`/`readonly`/`invalid`/`loading`/`outline`/`context_menu`/`on_paste`/`addon`/`align`/`label`/`icon`/`token`/`on_token_click`/`dropdown_caret`/`set_native_touch_selection` | 🟡 37%（182/489，73 处）；缺口集中在补全/悬停等自建 UI |
| `select` | 1299/25 | 控件：单选下拉 | `SelectState`/`SelectEvent`；`set_selected_index`/`set_selected_value`/`set_items`/`selected_index`/`selected_value`/`searchable`/`search_placeholder`/`highlight_matches`/`cleanable`/`menu_width`/`menu_max_h`/`empty`/`appearance`/`title_prefix`/`scroll_bounce` | 🟡 83%（30/36，3 处） |
| `combobox` | 1956/35 | 控件：多选 + 可搜索 | `ComboboxState`；`multiple`/`searchable`/`selected_values`/`selected_value`/`set_selected_values`/`set_selected_indices`/`add_selected_index`/`remove_selected_index`/`clear_selection`/`set_items`/`query`/`set_query`/`handle_item_select`/`menu_width`/`menu_max_h`/`check_icon`/`search_placeholder`/`cleanable`/`empty`/`appearance` | ⚪ 2 处 |
| `searchable_list` | 13/0 | **门面**（re-export） | `SearchableList` 家族 | ⚪ 5 处 |
| `checkbox` | 689/13 | 控件 | `new`/`checked`/`indeterminate`/`on_change`/`on_click`/`label`/`tooltip`/`tab_stop`/`tab_index`/`checkbox_check_icon`/`role`/`accessibility_label` | ⚪ 11 处 |
| `radio` | 462/21 | 控件 + 分组 | `Radio`/`RadioGroup`；`checked`/`on_change`/`label`/`vertical`/`horizontal`/`layout`/`selected_index`/`tab_stop`/`disabled` | ⚪ 3 处 |
| `switch` | 606/11 | 控件 | `new`/`checked`/`on_change`/`on_click`/`label`/`color`/`tooltip`/`tab_stop`/`tab_index` | ⚪ 11 处 |
| `slider` | 438/8 | 控件 | `new`/`horizontal`/`vertical`/`reverse`/`disabled`/`tab_stop`/`tab_index` | ⛔ 0 处 |
| `rating` | 207/7 | 控件（星标） | `new`/`value`/`max`/`color`/`with_size`/`disabled`/`on_click` | ⛔ 0 处（IDE 无场景） |
| `color_picker` | 853/10 | 控件 | `new`/`featured_colors`/`anchor`/`placeholder`/`icon`/`label` | ⛔ 0 处 |
| `stepper` | 568/12 | 控件：步骤条 | `new`/`items`/`item`/`selected_index`/`vertical`/`text_center`/`layout`/`icon`/`disabled`/`on_click` | ⛔ 0 处（连接对话框用 Tab 而非步骤条） |
| `form` | 775/28 | 控件：表单骨架（label + 控件 + 列网格 + footer） | `Form`/`Field`；`label`/`label_width`/`description`/`required`/`columns`/`col_span`/`col_start`/`col_end`/`horizontal`/`vertical`/`footer`/`field`/`v_form`/`h_form` | ⚪ 1 处 |
| `questionnaire` | 2249/15 | **皮肤层**（答案/校验/导航归 base） | `new`/`indicator_style`/`content_style`/`shortcut_style`/`render_indicator`/`render_shortcut` | ⛔ 0 处 |

### 2.4 数据展示

| 组件 | 行数/pubfn | 性质 | 能力 | 我们 |
|---|---|---|---|---|
| `table` | 5502/98 | 重型复合：虚拟化表格 | `TableState`/`TableDelegate`/`Column`；列：`width`/`min_width`/`max_width`/`fixed`/`fixed_left`/`fixed_right`/`resizable`/`is_resizable`/`movable`/`selectable`/`sortable`/`sort`/`ascending`/`descending`/`text_center`/`text_right`/`paddings`/`p_0`；表：`stripe`/`bordered`/`header_row_height`/`fixed_cols_border`/`scrollbar_visible`/`scrollbar_mode`/`scroll_bounce`/`cell_at_point` | 🟡 77%（71/92，46 处）；详见评估 §5.6 |
| `list` | 2038/55 | 控件：等高虚拟列表 + 委托 | `List`/`ListState`/`ListDelegate`/`ListItem`/`ListSeparatorItem`；`searchable`/`set_searchable`/`selectable`/`set_selectable`/`reset_held_items_height`/`set_selected_index`/`selected_index`/`set_right_clicked_index`/`right_clicked_index`/`delegate`/`items_count`/`position_of`/`first_entry_position`/`prev`/`next`/`Loading` | 🟡 76%（28/37，23 处）；已有 `right_clicked_index` 能力但**我们未用** |
| `tab` | 3619/36 | 控件：Tab / TabBar 四变体 | `TabBar`：`pill`/`outline`/`segmented`/`underline`/`folder`/`selected_index`/`on_reorder`/`track_scroll`/`last_empty_space`/`tab_bar_prefix`；`Tab`：`label`/`aria_label`/`icon`/`prefix`/`suffix`/`on_context_menu`/`tooltip`；`max_width` 为 `pub(super)`（**无公开 setter**，靠 patch `set_tab_bar_max_width`） | 🟡 93%（25/27，17 处） |
| `tag` | 271/13 | 控件 | `new`/`primary`/`secondary`/`danger`/`success`/`warning`/`info`/`custom`/`color`/`outline`/`rounded`/`rounded_full` | ✅ 100%（10 处） |
| `badge` | 166/6 | 控件 | `new`/`dot`/`count`/`max`/`icon`/`color` | ✅ 100%（5 处） |
| `avatar` | 459/9 | 控件 + 分组 | `new`/`src`/`name`/`placeholder`/`child`/`children`/`limit`/`ellipsis` | ⛔ 0 处 |
| `description_list` | 386/14 | 控件：只读 label/value 列表（属性面板首选） | `new`/`item`/`value`/`span`/`columns`/`label_width`/`vertical`/`horizontal`/`layout`/`bordered`/`separator` | ✅ 100%（8 处） |
| `label` | 582/8 | 控件：带**匹配高亮**的文本 | `new`/`secondary`/`masked`/`highlights`/`highlight_matches`/`id`/`as_str`/`is_prefix` | ⚪ 2 处；`highlight_matches` 是现成的搜索高亮，若我们自绘可核对 |
| `pagination` | 289/6 | 控件：页码导航 | `new`/`current_page`/`total_pages`/`visible_pages`/`compact`/`on_click` | ⛔ 0 处（结果集是无限滚动） |
| `breadcrumb` | 185/6 | 控件：路径面包屑 | `new`/`child`/`children`/`on_click`/`disabled` | ⛔ 0 处（我们只有 `breadcrumb: Option<String>` 字段，无 UI） |
| `marker` | 536/14 | 控件：装饰性标记（分隔/加载/图标 + 文本） | `new`/`id`/`role`/`with_variant`/`alignment`/`loading`/`with_loading_style`/`with_shimmer_style`/`separator_style`/`icon`/`content`/`text` | ⛔ 0 处 |
| `carousel` | 3835/34 | 控件：轮播 | `CarouselState`：`set_selected_index`/`select_previous`/`select_next`/`select_first`/`select_last`/`set_item_count`/`with_axis`/`with_looping`/`has_previous`/`has_next`；`CarouselContent`/`Item`/`Previous`/`Next`/`Pagination` | ⛔ 0 处 |

### 2.5 文本与富文本

| 组件 | 行数/pubfn | 性质 | 能力 | 我们 |
|---|---|---|---|---|
| `text` | 3961/43 | **兼容门面**（富文本已归 `gpui-base`） | `TextView`/`TextViewStyle`/`Plugin`；`new`/`markdown`/`html`/`image_source`/`style`/`selectable`/`max_lines`/`scrollable`/`stream_fade`/`motion`/`selection_format`/`inline_code_style`/`list_style`/`blockquote_style`/`code_block_actions`/`table_actions`/`on_link_click`/`link_tooltip`/`on_task_toggle`/`on_reveal`/`markdown_extensions`/`markdown_mdx`/`plugin`/`get_text` | ⛔ 0 处。我们只按文件类型识别 `"md"`，**没有任何 markdown 渲染** → 真空档 |
| `highlighter` | 5051/106 | 重型设施，**按 feature 三分**：tree-sitter(3445) / syntect(545) / stub(501) | `SyntaxHighlighter`：`new`/`tree`/`edit_tree`/`language`/`language_name`/`text`/`update`/`update_edits`/`update_input`/`styles`/`unique_styles`/`style`/`style_for_index`/`injection_parse_data`/`compute_injection_layers`/`input_highlighter_factory`/`has_grammar`；`HighlightTheme`/`SyntaxColors`/`LanguageRegistry`/`Language` | 🟡 见 §5.12：着色接缝已接（`LexHighlighter`），**语法上下文与 SQL 编辑规则未接线**；3990 行因 feature 未开从不编译 |
| `diff` | 9409/223 | 重型复合：diff 查看器 | `DiffState`/`DiffFile`/`DiffMode`/`DiffAnnotation`/`DiffGutterMarker`/`DiffHunkSeparator`；`parse_conflicts`（Git 冲突标记）/`with_syntax_highlighter`（宿主注高亮）/`with_background`/`with_label`/`current_lines`/`base_lines`/`incoming_lines` | ⚪ 1 处（`analytics_resource/dialogs/version_diff.rs`） |
| `chart` | 6655/208 | 重型复合：图表族 | `LineChart`/`BarChart`/`AreaChart`/`PieChart`/`RadarChart`/`CandlestickChart`/`SankeyChart`；`x_axis`/`y_axis`/`y_domain`/`grid`/`grid_columns`/`grid_dashed`/`reference_line`/`tooltip`/`interactive`/`appear`/`point_count`/`y_tick_format` | ⚪ 1 处（`insight/workspace/view/column.rs`） |
| `plot` | 663/29 | **皮肤层**（scale/shape/axis 归 base） | `new`/`band`/`span`/`h_span`/`progress`/`glide`/`focus`/`halo`/`stroke`/`fill`/`cross_line`/`dots`/`title`/`row`/`plain_row`/`show_vertical`/`show_horizontal` | ⛔ 0 处 |

### 2.6 反馈与浮层

| 组件 | 行数/pubfn | 性质 | 能力 | 我们 |
|---|---|---|---|---|
| `dialog` | 2725/77 | 控件：模态对话框族 | `Dialog`/`AlertDialog`/`DialogFooterButton`；`new`/`confirm`/`trigger`/`content`/`footer`/`icon`/`title`/`description`/`button_props`/`ok_text`/`ok_variant`/`cancel_text`/`cancel_variant`/`width`/`show_cancel`/`overlay_closable`/`close_button`/`keyboard`/`entrance`/`centered`/`margin_top`/`on_ok`/`on_cancel`/`on_close`/`ok_handler`/`cancel_handler`/`close_handler` | 🟡 76%（44/58，40 处） |
| `sheet` | 305/10 | 控件：侧滑/底部抽屉 | `Sheet`：`new`/`title`/`footer`/`size`/`resizable`/`overlay`/`overlay_closable`/`physical_placement`/`on_close` | 🔵 `WindowExt::open_sheet`（18 处） |
| `notification` | 1833/31 | 控件 + **双通道**（应用内 / 系统） | `Notification`：`info`/`success`/`warning`/`error`/`title`/`message`/`icon`/`delivery`/`system`/`in_app_and_system`/`includes_in_app`/`includes_system`/`autohide`/`timeout`/`action`/`on_click`/`on_close`/`placement`/`dismiss`；`NotificationList`；`push`/`close`/`close_by_type`/`clear`/`notifications` | 🟡 88%（28/32，9 处）；**系统通知通道未用** |
| `alert` | 257/11 | 控件：内联告警条 | `new`/`info`/`success`/`warning`/`error`/`with_variant`/`icon`/`title`/`banner`/`visible`/`on_close` | ⚪ 5 处 |
| `popover` | 1004/17 | 控件：点击弹层 | `new`/`anchor`/`offset`/`arrow`/`mouse_button`/`trigger`/`default_open`/`open`（受控）/`on_open_change`/`trigger_style`/`overlay_closable`/`track_focus`/`dropdown_popup` | 🟡 65%（17/26，7 处）；受控开合未用 |
| `tooltip` | 1104/8 | 控件 | `new`/`element`/`action`（**自动渲染快捷键**）/`key_binding`/`apply`/`build`/`tooltip_renderer` | 🟡 46%（12/26，5 处） |
| `progress` | 418/10 | 控件 | `new`/`value`/`loading`/`color`/`accessibility_label`、`ProgressCircle` | ✅ 100%（6 处） |
| `spinner` | 103/4 | 控件 | `new`/`icon`/`color`/`ease` | ⚪ 1 处 |
| `skeleton` | 59/2 | 控件 | `new`/`secondary` | ⚪ 2 处 |
| `shimmer` | 658/16 | 控件/装饰：扫光 | `new`/`duration`/`highlight_color`/`spread`/`reverse`/`once`/`animation`/`loading_animation`、`with_shimmer_style` | ⛔ 0 处（`Skeleton` 内部已用） |
| `empty` | 529/12 | 控件：空态 | `new`/`header`/`content`/`media`/`title`/`description`/`with_variant` | ✅ 100%（20 处） |
| `attachment` | 1842/33 | 控件：附件卡（上传/处理/失败/完成四态） | `new`/`id`/`src`/`media`/`content`/`actions`/`axis`/`overlay`/`title`/`description`/`status`/`progress`/`is_pending`/`is_uploading`/`is_processing`/`is_failed`/`is_complete`/`is_in_progress`/`on_click`/`on_remove`/`on_retry`/`track_scroll`/`with_edge_fade`/`with_shimmer_style` | ⛔ 0 处 |
| `bubble` | 479/12 | 控件：聊天气泡 | `new`/`alignment`/`with_variant`/`is_ghost`/`content`/`reactions`/`side`/`action` | ⛔ 0 处 |
| `message` | 600/19 | 控件：消息行（头像 + 头/体/脚） | `new`/`avatar`/`avatar_slot`/`header`/`content`/`footer`/`bubble`/`alignment`/`with_stack_style`/`content_inset` | ⛔ 0 处 |
| `message_scroller` | 780/25 | 控件：跟随尾部的虚拟滚动 | `MessageScrollerState`：`append`/`prepend`/`splice`/`reset`/`remeasure`/`scroll_to_item`/`scroll_to_end`/`is_following_tail`/`is_scrolled_up`/`jump_button`/`with_bottom_fade` | ⛔ 0 处 |
| `speech` | 4011/35 | 重型设施：语音输入（采集 + 识别，跨平台后端） | `SpeechState`：`start`/`stop`/`cancel`/`toggle`/`status`/`transcript`/`levels`/`recognizer`/`has_recognizer`/`is_available`/`error`/`finish`/`push`/`sample_rate`/`channels` | ⛔ 0 处（macOS/Linux 后端为主，Windows 场景未评估） |

### 2.7 折叠、设置与主题

| 组件 | 行数/pubfn | 性质 | 能力 | 我们 |
|---|---|---|---|---|
| `accordion` | 488/12 | 控件：手风琴 | `new`/`multiple`/`bordered`/`disabled`/`item`/`title`/`open`/`icon`/`hover`/`on_toggle_click`/`title_style`/`content_style` | 🟡 74%（17/23，3 处） |
| `collapsible` | 145/4 | 控件：单块折叠（`motion_id` 带 spring，收起保持挂载） | `new`/`open`/`motion_id`/`content` | ✅ 100%（4 处） |
| `setting` | 2839/76 | 重型设施：设置页骨架 | `Settings`/`SettingPage`/`SettingGroup`/`SettingItem`/`SettingField`；字段类型 `switch`/`checkbox`/`input`/`number_input`/`dropdown`/`scrollable_dropdown`/`element`；`is_switch`/`is_input`/`is_number_input`/`is_dropdown`/`is_element` 判型；`get_value`/`set_value`/`default_value`/`on_reset`/`reset`/`is_resettable`/`keywords`（搜索）/`is_match`/`render` | 🟡 71%（41/58，4 处） |
| `theme` | 4918/54 | 设施：主题系统 | `Theme`/`ActiveTheme`/`ThemeMode`；`init`/`change`/`global`/`global_mut`/`update`/`is_dark`/`theme_name`/`sync_system_appearance`/`sync_scrollbar_appearance`/`set_scrollbar_mode`/`sync_base`/`semantic_tokens`/`motion_tokens`/`color_tokens`/`oklch`/`hsl`/`scale`/`radius_full`/`try_parse_color`/`try_parse_background`/`try_parse_theme_color`/`input_background`/`editor_background` | 🟡 44%（36/81，🔵 全局在用）；`scrollbar_mode`/`sync_scrollbar_appearance` **0 次** |
| `styled` | 327/0 | 门面：`StyledExt` 家族 | `h_flex`/`v_flex`/`size_full`/`gap_*` 等 | 🔵 全仓基础设施 |

### 2.8 门面与设施（非控件）

| 模块 | 行数/pubfn | 性质 | 能力 | 我们 |
|---|---|---|---|---|
| `root` | 849/11 | 门面 + 窗口根 | `Root::new`、`open_dialog`/`close_dialog`/`close_all_dialogs`/`open_sheet_at`/`close_sheet`、`push_notification`/`remove_notification`/`clear_notifications` | 🔵 重度在用 |
| `window_ext` | 282/0 | 门面：`WindowExt` 扩展 trait | `open_dialog`/`open_sheet` 等窗口级入口 | 🔵 |
| `icon` | 385/10 | 门面 + 设施 | `Icon::new`、`IconName`、`path`/`data`、`rotate`/`transform`、`set_icon_resolver` | 🔵 |
| `sizing` | 412/10 | 设施：尺寸档位 | `Size`（`sizing.rs:6`）、`Sizable`/`StyleSized` 两个 trait、`input_px`/`input_py`、`table_cell_padding`/`table_row_height`、`larger`/`smaller` | 🔵 9 处 |
| `virtual_list` | 22/0 | 门面 | `VirtualList`/`v_virtual_list`/`h_virtual_list` | 🔵 |
| `index_path` | 14/0 | 门面 | `IndexPath`（`eq_index_path`/`index`/`section_ix` 等，列表/树定位用） | 🔵 |
| `component_traits` | 2/0 | 门面 | `Selectable`/`Sizable`/`Disableable` | 🔵 |
| `element_ext` | 34/2 | 门面 | `AnyChildElement`/`into_any`（异构子元素包装） | ⛔ 0 处 |
| `global_state` | 9/1 | 门面 | `GlobalState`（re-export base） | ⛔ 0 处；我们用 `ProductTokenSet: Global` 同类模式 |
| `history` | 1/0 | 门面 | 撤销历史（re-export base） | ⛔ 0 处（编辑器内核自带 undo） |
| `lib` | 181/3 | 入口 | `init`、`locale`/`set_locale` | 🔵 |
| `inspector` | 689/2 | 设施：元素调试器（Ctrl+Shift+I） | `new`、`update_inspected_element` | ⛔ 0 处；开发期能力，当前未开 |
| `touch_selection` | 551/0 | 设施：触摸端选中 | `set_native_touch_selection`（经 `input` 暴露） | ⛔ 0 处（桌面端无场景） |

---

## 3. 状态分布

**70 个 `pub mod`：**

| 状态 | 数量 | 组件 |
|---|---|---|
| ✅ 完全释放 | 8 | `badge` `collapsible` `description_list` `empty` `progress` `status_bar` `tag` `toolbar` |
| 🟡 部分释放 | 18 | `accordion` `button` `dialog` `dock` `highlighter` `input` `list` `menu` `notification` `popover` `resizable` `scroll` `select` `setting` `tab` `table` `theme` `tooltip` |
| ⚪ 在用未逐项审计 | 18 | `alert` `chart` `checkbox` `clipboard` `combobox` `diff` `form` `group_box` `hover_card` `label` `radio` `searchable_list` `separator` `sidebar` `skeleton` `spinner` `switch` `tree` |
| 🔵 间接在用 | 1 | `sheet` |
| 🧱 自建替代 | 1 | `command` |
| ⛔ 未用 | 24 | `attachment` `avatar` `breadcrumb` `bubble` `carousel` `color_picker` `global_state` `grid_layout` `history` `kbd` `link` `marker` `message` `message_scroller` `native_menu` `pagination` `plot` `questionnaire` `rating` `shimmer` `slider` `speech` `stepper` `text` |

**14 个非 `pub mod` 门面/设施：**
🔵 在用 10（`root` `window_ext` `icon` `sizing` `virtual_list` `index_path` `component_traits` `styled` `title_bar` `lib`）；
⛔ 未用 4（`element_ext` `window_border` `inspector` `touch_selection`）。

> ⛔ 的 24 + 4 项里，对数据库 IDE 真正有意义、属**能力空档**的只有五项：
> **`kbd`**（快捷键徽标，keymap 自动取值）、**`breadcrumb`**（路径面包屑）、**`pagination`**（若结果集要分页）、
> **`text`**（markdown/HTML 渲染，含 `code_block_actions`）、**`window_border`**（圆角/阴影/resize hit）。
> 其余（`speech` 语音、`carousel`、`rating`、`stepper`、`questionnaire`、`bubble`/`message` 聊天）是场景不匹配，
> 不算缺陷；`marker`/`shimmer`/`avatar`/`attachment`/`plot`/`grid_layout`/`native_menu`/`link`/`slider`/`color_picker`
> 属"用得上但优先级低"。

---

## 4. 性质层面最容易踩的四个坑（均已实证）

1. **`text` ≠ 富文本控件**。它是 `gpui-base` 的兼容门面，能力在 base 的 `TextView`（markdown/html/plugin）。
   要加 markdown 预览，应走 `TextView`，而不是在 component 里找"Text 控件"。
2. **`plot`/`grid_layout`/`resizable`/`scroll`/`tree`/`questionnaire` 只有皮肤**。改样式是改皮肤；改行为要去
   `gpui-base`（滚动所有权、band 拖拽、树状态机、问卷答案与校验）。在 component 里找"行为 API"必然找不到。
3. **`inspector` 不是属性面板**。它是元素树调试器。DBeaver 风格属性面板应走 `description_list::DescriptionList`
   （我们已 100% 在用），或自绘键值网格。
4. **`native_menu` 不是"更好的 menu"**。它是无 OS 原生弹出能力时的回退（`PopupMenu` 画进 `Root` overlay）。
   Windows 上我们要的是 `menu::AppMenuBar` 或 `PopupMenu`。

---

## 5. 对"第一铁律"的操作含义

选型时先判"性质"，再决定查证路径，这个顺序能挡住绝大多数误判：

1. **读模块文档首行**：出现 "Base owns …" → 行为不在 component，去 `gpui-base` 找能力，component 只套皮肤。
2. 出现 "Compatibility facade" 或整文件只有 `pub use` → 是门面，能力在别处，别在这里找控件语义。
3. **看 `new()` 返回什么**：返回 `RenderOnce` 元素的是纯控件；另有 `State` + `Delegate`（`table`/`list`/`select`/
   `combobox`/`command`/`setting`）说明交互模型归组件，宿主只供数据与回调——**这类接缝最多，优先查 `Delegate`
   方法而不是自建**。
4. **重型复合先列 `*State` 的 `pub fn`**，再决定是否自建；它们的自建成本都在千行级（对照 `quick_open` 160 KB）。
5. **`pub(super)` 是明确的"未公开"信号**（如 `tab::max_width`）。遇到它不要假设"组件没这个能力"，
   也不要用它——按 §5.9 台账登记 patch 或自建，二选一且留书面理由。
