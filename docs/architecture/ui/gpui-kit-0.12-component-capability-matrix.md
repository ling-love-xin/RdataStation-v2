# gpui-kit 0.12 组件能力台账（逐组件核实）

> 本文**取代** [`gpui-kit-0.10-component-capability-matrix.md`](./gpui-kit-0.10-component-capability-matrix.md)（0.10 版保留备查）。
> 回答四件事：**这个模块到底是什么**（性质）、**它对外真正能做什么**（可达公开面）、
> **我们用到什么程度**（状态 + 硬数字）、**没有释放的部分该怎么办**（§6 分档）。
>
> **口径修正（相对 0.10 版，重要）**：0.10 版按"文件里定义了 `pub`"统计公开面，把
> `pub(crate) use` 的内部件也算成能力，导致一批误判。本文只认**经 `pub use` 可达**的类型；
> 子模块里 `pub` 但未导出的单列为 `unreachable`——**那是上游内部实现，不是我们能调的能力**。
> 实证例：`input` 的 `CompletionMenu` / `DiagnosticPopover` / `HoverPopover` / `CodeActionMenu`
> 全部定义在 `input/popovers/`（`pub(crate) mod popovers`），**对外不可达**（见 §6 C 档）。

> **版本注记（2026-12-13）**：项目 vendor 已升到 **0.13.0**（见 `docs/architecture/dependencies/gpui-kit-0.13.0-upgrade-report.md`）。
> 本文的逐模块判定是在 **0.12.0** 基线上跑出来的，**尚未按 0.13.0 重跑**，所以引用具体行数 / `pub fn` 数量前要回查 `vendor/` 源码。已知范围：
> ① 顶层 `pub mod` **71 → 71 零增删**（0.13.0 实测），模块集合没变；
> ② 0.13.0 把若干能力从"不可达 / 不存在"变为可达：`TableState::multi_sort` / `frozen_rows`、`SidebarMenuItem::id`、`DialogId` + `close_dialog_by_id`、`DisplayMap::offset_to_display_row`、`InputBaseState::selections` / `line_number_width`、`TextState::hit_testable` / `source_offset_for_point`、`InlayHintProvider`（inlay 全链路）；
> ③ 已知的**减少**：`dock::PanelStyle` 被 `GroupChrome` 取代。逐条行号见报告 §5。

- 数据源：`vendor/gpui-component` **0.12.0**（扫描时基线；现行 vendor 已为 0.13.0，见上方版本注记，与 `Cargo.lock` 一致，含项目私有 patch）
- 对照源：`.rds/tmp/vendor_gpui-component_0.10/`（0.10.0 备份，同脚本同口径）
- 扫描范围：`crates/` 下 **1,483** 个 `.rs`

---

## 1. 三句话结论

1. **71 个 `pub mod` 里只有约 35 个是"一个控件"**：8 个是门面或皮肤（行为在 `gpui-base`），
   13 个是重型设施（`table` / `dock` / `diff` / `chart` / `input` / `highlighter` / `theme` /
   `setting` / `command` / `notification` / `native_menu` / `speech` / `window_border`）。
   选型前先判性质，否则会在 component 里找一个根本不在那里的行为 API。
2. **0.10 → 0.12 的公开面增量极小**：`table` / `highlighter` / `dialog` / `notification` /
   `tree` / `list` / `select` / `combobox` / `tooltip` / `progress` 等 **符号零变化**；
   真实增量集中在 `input` 的 gutter 行号（+1 类型 / +14 方法）、`menu` 的 `danger`、
   `setting` 的搜索与 `SettingSection`、`diff` 的 span 高亮与文本交互、`dock` 的分割线开关。
   所以"升 0.12 的收益"**主要是行为修复与内部质量，不是新控件**。
3. **我们的空档不在"没升级"，而在"能力可达但没接"**：`kbd` / `breadcrumb` / `window_border` /
   `live_region` / `text`(TextView) 五处是真空档；`notification` 的系统通道、`theme` 的
   `scrollbar_mode`、`label` 的 `highlight_matches`、`list` 的 `right_clicked_index` 属零成本未接。

---

## 2. 口径

| 列 | 含义 |
|---|---|
| **体量** | `<行数>/<去重 pub fn 数>/<可达类型数>`；行数为该模块全部 `.rs` 合计 |
| **性质** | 门面 Facade ｜ 皮肤 Skin（行为在 base）｜ 控件 Widget ｜ 重型复合/设施 |
| **能力** | 只列源码里真有的公开类型与方法名，不写"应该能做" |
| **状态** | ✅ 完全（可达类型 100% 命中且引用 >0）｜ 🟡 部分（<100% 且在用）｜ ⚪ 在用未逐项核 ｜ 🔵 间接（扩展 trait / 重导出）｜ ⛔ 未用（0 引用 0 import）｜ 🧱 自建（上游不可达，自建必要） |

可复跑脚本（`.rds/tmp/`）：`comp_scan2.py`（体量 + 双命名空间引用）、`comp_api.py`（可达公开面 + 命中）、
`comp_diff.py`（0.10 vs 0.12 全模块 delta）、`comp_delta.py`（关键模块符号增量）、`comp_hit.py`（方法级命中，仅参考）。

**已知局限**：类型名按词边界在 `crates/` 全文匹配，短名或通用名会误报（`Text` / `Message` /
`Link` / `History` 均属此类），因此凡 `⛔` 与"100%"两类都另做了 import 级复核（`component::<mod>` 路径 grep）。

---

## 3. 布局与容器

| 组件 | 体量 | 性质 | 能力（可达） | 状态 |
|---|---|---|---|---|
| `dock` | 4266/21/46 | 重型复合：面板停靠 | `DockArea`/`Dock`/`Panel`/`PanelView`/`PanelHandle`/`DockSkin`/`DockToggleEvent`/`TabGroup`/`NodeId`/`PanelEvent`/`DockPlacement`；**0.12 新增** `set_split_divider_line_visible`/`is_split_divider_line_visible` | 🟡 37%（17/46，66 处引用）。缺口：`DragPanelPreview`、`TitleStyle`、分割线开关未接 |
| `resizable` | 162/4/7 | **皮肤层**（band/光标/拖拽归 base） | `ResizablePanel`/`ResizablePanelGroup`/`ResizableState`/`ResizablePanelEvent`/`HandleEdge`/`resizable_panel` | 🟡 86%（6/7，8 处）；仅 `ResizableState` 未直接引用 |
| `scroll` | 1203/2/14 | **皮肤层**（滚动所有权归 base） | `Scrollable`/`ScrollableElement`/`ScrollbarMode`/`scroll_bounce` | 🟡 21%（3/14，41 处）。`ScrollbarMode` 已在用；`scroll_bounce` 仅 1 处 |
| `grid_layout` | 106/1/0 | **皮肤层**（0.10 起） | `grid_layout(...)`：给 base 的 GridLayout 套主题间距/动效 | ⛔ 0 处（布局仍走 flex） |
| `sidebar` | 1820/20/9 | 控件：侧栏骨架 | `Sidebar`/`SidebarGroup`/`SidebarMenu`/`SidebarMenuItem`/`SidebarItem`/`SidebarCollapsible`/`SidebarHeader`/`SidebarFooter` | 🟡 44%（4/9，1 处）。`click_to_open`/`click_to_toggle`/`label_style` 未用 |
| `status_bar` | 117/3/1 | 控件：三区栏（默认 `py_1 + text_xs + border_t`，无固定高） | `StatusBar::new`/`left`/`right` | ✅ 100%（6 处） |
| `title_bar`（私有 mod） | 714/4/1 | 门面 + 控件 | `TitleBar`/`TitleBarOptions`/`window_options`/`appears_transparent` | 🔵 类型在用 |
| `window_border`（私有 mod） | 662/6/1 | 设施：圆角/阴影/边缘命中区 | `WindowBorder`/`window_border`/`window_paddings`/`window_corner_radii`/`shadow_size`/`resize_hit_size` | ⛔ 0 处。自建 Mica 材质，但**圆角/阴影/resize hit 从未评估** |
| `separator` | 156/7/2 | 控件（最轻） | `vertical`/`horizontal`/`dashed`/`label`/`color` | 🟡 50%（22 处；`SeparatorStyle` 未用） |
| `group_box` | 217/8/3 | 控件：带标题分组框 | `GroupBox`/`GroupBoxVariant`/`GroupBoxVariants`；`title`/`content_style`/`footer` | 🟡 67%（2 处；`content_style`/`title_style` 未用） |
| `toolbar` | 380/7/2 | 控件：命令按钮行（roving 焦点） | `Toolbar`/`ToolbarGroup`；`label`/`content`/`contents`/`children` | ✅ 100%（7 处） |
| `tree` | 268/4/5 | **皮肤层**（`TreeState` 归 base） | `Tree`/`TreeState`/`TreeItem`/`tree(...)`/`context_menu`/`scroll_bounce` | 🟡 60%（3/5，1 处，`data_objects` 面板） |
| `sheet` | 306/8/2 | 控件：侧滑/底部抽屉 | `Sheet`；`title`/`footer`/`size`/`resizable`/`overlay`/`overlay_closable`/`physical_placement`/`on_close` | 🔵 经 `WindowExt::open_sheet` / `open_sheet_at`（≥4 处） |
| `live_region` | 172/2/1 | 设施：无障碍播报（**0.12 新增**） | `LiveRegion` | ⛔ 0 处。屏幕阅读器播报，可无障碍化状态变化 |

---

## 4. 按钮与动作

| 组件 | 体量 | 性质 | 能力（可达） | 状态 |
|---|---|---|---|---|
| `button` | 4028/43/13 | 控件：7 变体 + 图标 + 分组 | `Button`/`ButtonGroup`/`ButtonIcon`(不可达)/`Toggle`/`ToggleGroup`/`DropdownButton`/`ButtonCustomVariant`/`ButtonRounded`；`variant`/`is_ghost`/`is_outline`/`is_link`/`is_text`/`is_compact`/`is_icon_only`/`rounded`/`border_corners`/`shadow`/`tooltip`/`role`/`accessibility_id`；**0.12 新增** `hover_foreground`/`aria_expanded` | 🟡 64%（7/11，114 处）。`is_ghost`/`is_link`/`is_text`/`shadow`/`tooltip_placement` 未用 |
| `menu` | 4153/43/8 | 控件：菜单族 | `PopupMenu`/`PopupMenuItem`/`DropdownMenu`/`ContextMenu`/`ContextMenuExt`/`ContextMenuState`/`AppMenuBar`；`anchor`/`separator`/`checked`/`selected`/`submenu`/`min_w`/`max_h`/`scrollable`/`check_side`；**0.12 新增** `danger`/`accessibility_label` | 🟡 63%（5/8，46 处）。`AppMenuBar`（窗口菜单栏）未用；`danger` 是现成的危险项语义 |
| `native_menu` | 1394/11/1 | 设施：无 OS 原生弹出时的回退 | `NativeMenu`；`menu`/`menu_with_disabled`/`menu_with_check`/`menu_with_icon`/`separator`/`submenu`/`show` | ✅ 100%（1 处，但有真调用：`editor/ui/src/body/context_menu.rs:20`）。**0.10 版误判为"0 处"** |
| `kbd` | 410/8/1 | 控件：快捷键徽标 | `Kbd`；`keystroke`/`format`/`appearance`/`outline`/`binding_for_action`/`binding_for_action_in`/`global_binding_for_action`（后三者从 keymap 自动取按键）；**0.12 新增** `label` | ⛔ 0 处。**真空档**：我们的快捷键提示是裸 `&str`，换键位不会跟着变 |
| `link` | 190/4/1 | 控件 | `Link`；`href`/`on_click`/`disabled` | ⛔ 0 处（帮助/关于页可用） |
| `clipboard` | 195/8/1 | 控件：复制按钮（带已复制反馈） | `Clipboard`；`label`/`tooltip`/`value`/`value_fn`（惰性取值）/`on_copied` | ✅ 100%（1 处，`property_panel`） |
| `hover_card` | 246/9/1 | 控件：悬停胶囊卡 | `HoverCard`；`anchor`/`trigger`/`content`/`open_delay`/`close_delay`/`on_open_change` | 🟡 50%（8 处；`close_delay` 未用） |

---

## 5. 输入与表单

| 组件 | 体量 | 性质 | 能力（可达） | 状态 |
|---|---|---|---|---|
| `input` | 10806/62/153 | 重型复合：编辑器内核 + 输入控件 + InputGroup | `Input`/`Editor`/`Textarea`/`InputGroup`/`NumberInput`/`OtpInput`/`AnyInputState`/`InputEvent`/`EditorState`/`InputState`；`set_value`/`set_highlighter`/`set_highlighter_factory`/`set_editor_style`/`set_fold_placeholder_renderer`/`clear_button`/`addon`/`token`/`on_token_click`/`dropdown_caret`/`set_native_touch_selection`；**0.12 新增** `GutterStyle` + `gutter_style`/`line_number_color`/`line_number_font_size`/`line_number_font_family`/`active_line_number_color`/`gap`/`default_context_menu`/`spelling_context_menu`（含 `with_*` 版本） | 🟡 37%（57/153，94 处）。**可达面 153 大是因为连带 `gpui_base::input::*` 全量重导出**。真实缺口见下行 |
| ↳ 补全/诊断/hover | — | 上游 `pub(crate)` | `CompletionMenu`/`DiagnosticPopover`/`HoverPopover`/`CodeActionMenu` **不可达**（`input/mod.rs:16` `pub(crate) mod popovers`） | 🧱 自建**必要**：`editor/ui/src/body/{completion,diagnostics,signature,inlay}.rs` |
| `select` | 1300/23/5 | 控件：单选下拉 | `SelectState`/`SelectEvent`/`Select`/`Caret`/`SearchableVec`；`set_selected_index`/`set_selected_value`/`set_items`/`searchable`/`highlight_matches`/`cleanable`/`menu_max_h`/`title_prefix`/`scroll_bounce` | ✅ 100%（5/5，3 处）。`highlight_matches`/`title_prefix` 未用 |
| `combobox` | 1957/31/5 | 控件：多选 + 可搜索 | `Combobox`/`ComboboxState`/`ComboboxEvent`/`ComboboxChange`/`ComboboxTriggerContext`；`multiple`/`selected_values`/`set_selected_values`/`add_selected_index`/`remove_selected_index`/`check_icon` | ⛔ 0 处，**有意不用**（`connection_dialog/.../ref_picker.rs:7` 有书面理由：弹层结构不匹配） |
| `searchable_list` | 14/0/0 | **门面**（re-export） | `SearchableList` 家族 | ⚪ 3 处（经其它路径） |
| `checkbox` | 690/12/1 | 控件 | `Checkbox`；`checked`/`indeterminate`/`on_change`/`label`/`tooltip`/`tab_stop` | ✅ 100%（13 处） |
| `radio` | 463/17/2 | 控件 + 分组 | `Radio`/`RadioGroup`；`checked`/`on_change`/`vertical`/`horizontal`/`selected_index`/`layout`/`disabled` | ✅ 100%（3 处） |
| `switch` | 660/12/1 | 控件 | `Switch`；`checked`/`on_change`/`label`/`color`/`tooltip`/`tab_stop`；**0.12 新增** `label_side` | ✅ 100%（14 处） |
| `slider` | 441/8/1 | 控件 | `Slider`；`horizontal`/`vertical`/`reverse`/`disabled`/`tab_stop` | ⛔ 0 处（字号/缩放目前是输入框） |
| `rating` | 208/7/1 | 控件（星标） | `Rating`；`value`/`max`/`color`/`with_size` | ⛔ 0 处（IDE 无场景） |
| `color_picker` | 854/7/2 | 控件 | `ColorSelect`/`ColorPicker`；`featured_colors`/`anchor`/`placeholder`/`icon`/`label` | ⛔ 0 处（主题配色靠预设包） |
| `stepper` | 572/10/2 | 控件：步骤条 | `Stepper`/`StepperItem`；`items`/`selected_index`/`vertical`/`text_center`/`layout`/`icon` | ⛔ 0 处（连接对话框用 Tab） |
| `form` | 780/27/3 | 控件：表单骨架（label + 控件 + 列网格 + footer） | `Form`/`Field`/`FieldBuilder`；`label`/`label_width`/`description`/`required`/`columns`/`col_span`/`horizontal`/`footer`/`v_form`/`h_form` | 🟡 67%（2/3，3 处）。`col_span`/`col_start`/`required` 未用 |
| `questionnaire` | 2251/6/9 | **皮肤层**（答案/校验/导航归 base） | `Questionnaire`/`QuestionnaireItem`/`QuestionnaireProgress`/`QuestionnaireError` 等；`indicator_style`/`render_indicator`/`render_shortcut` | ⛔ 0 处 |

---

## 6. 数据展示

| 组件 | 体量 | 性质 | 能力（可达） | 状态 |
|---|---|---|---|---|
| `table` | 6065/70/20 | 重型复合：虚拟化表格 | `TableState`/`TableDelegate`/`Column`/`DataTable`/`ColumnSort`/`TableEvent`/`TableSelection`/`CellHitGeometry`；列：`width`/`min_width`/`max_width`/`fixed`/`fixed_left`/`fixed_right`/`resizable`/`movable`/`selectable`/`sortable`/`text_center`/`text_right`/`paddings`；表：`stripe`/`bordered`/`header_row_height`/`fixed_cols_border`/`scrollbar_visible`/`scrollbar_mode`/`scroll_bounce`/`cell_at_point` | 🟡 45%（9/20，46 处）。**公开面 0.10 → 0.12 零变化**；`ColumnFixed`/`ColumnGroup`/`TableVisibleRange`/`SelectCellsDrag` 未用 |
| `list` | 2115/30/7 | 控件：等高虚拟列表 + 委托 | `List`/`ListState`/`ListDelegate`/`ListItem`/`ListSeparatorItem`；`searchable`/`selectable`/`set_selected_index`/`set_right_clicked_index`/`right_clicked_index`/`position_of`/`prev`/`next` | 🟡 57%（4/7，23 处）。**`right_clicked_index` 能力已有但未用**（我们自己在算哪一行被右键） |
| `tab` | 3711/25/3 | 控件：Tab / TabBar 四变体 | `TabBar`（`pill`/`outline`/`segmented`/`underline`/`folder`/`selected_index`/`on_reorder`/`track_scroll`/`last_empty_space`/`tab_bar_prefix`）；`Tab`（`label`/`icon`/`prefix`/`suffix`/`on_context_menu`/`tooltip`）；**0.12 新增** `Tab::context_menu` | ✅ 100%（3/3，20 处）。`folder` 变体、`last_empty_space` 未用；`max_width` 无公开 setter（靠私有 patch） |
| `tag` | 272/13/2 | 控件 | `Tag`/`TagVariant`；`primary`/`secondary`/`danger`/`success`/`warning`/`info`/`custom`/`outline`/`rounded_full` | ✅ 100%（10 处） |
| `badge` | 167/6/1 | 控件 | `Badge`；`dot`/`count`/`max`/`icon`/`color` | ✅ 100%（5 处） |
| `avatar` | 462/8/2 | 控件 + 分组 | `Avatar`/`AvatarGroup`；`src`/`name`/`placeholder`/`limit`/`ellipsis` | ⛔ 0 处（无用户头像场景） |
| `description_list` | 387/13/3 | 控件：只读 label/value 列表（属性面板首选） | `DescriptionList`/`DescriptionItem`/`DescriptionText`；`item`/`span`/`columns`/`label_width`/`vertical`/`bordered`/`separator` | ✅ 100%（11 处） |
| `label` | 590/7/2 | 控件：带**匹配高亮**的文本 | `Label`/`HighlightsMatch`；`secondary`/`masked`/`highlights`/`highlight_matches`/`is_prefix` | 🟡 50%（2 处）。**`highlight_matches` 是现成的搜索命中染色**，若搜索结果自绘可改 |
| `pagination` | 290/6/1 | 控件：页码导航 | `Pagination`；`current_page`/`total_pages`/`visible_pages`/`compact`/`on_click` | ⛔ 0 处（结果集是无限滚动） |
| `breadcrumb` | 236/5/2 | 控件：路径面包屑 | `Breadcrumb`/`BreadcrumbItem`；`child`/`children`/`on_click`/`disabled` | ⛔ 0 处。**真空档**：我们只有 `breadcrumb: Option<String>` 字段，没有可点的层级 |
| `marker` | 537/12/6 | 控件：装饰性标记（分隔/加载/图标 + 文本） | `Marker`/`MarkerContent`/`MarkerIcon`/`MarkerVariant`/`MarkerLoadingStyle`/`MarkerAlignment` | ⛔ 0 处 |
| `carousel` | 3821/21/9 | 控件：轮播 | `Carousel`/`CarouselContent`/`CarouselItem`/`CarouselState`/`CarouselPagination` 等 | ⛔ 0 处 |

---

## 7. 文本、富文本与图表

| 组件 | 体量 | 性质 | 能力（可达） | 状态 |
|---|---|---|---|---|
| `text` | 3940/33/26 | **兼容门面**（富文本已归 `gpui-base`） | `TextView`/`TextViewStyle`/`TextViewPlugin`/`FrontmatterPlugin`；`markdown`/`html`/`selectable`/`max_lines`/`scrollable`/`stream_fade`/`motion`/`code_block_actions`/`table_actions`/`on_link_click`/`on_task_toggle`/`markdown_extensions`/`get_text` | ⛔ 0 处（只有注释提到"应走 `TextView::markdown`"）。**真空档**：hover 提示目前是纯文本；insight 的 `to_markdown()` 只导出文本，没有渲染 |
| `highlighter` | 5629/41/21 | 重型设施，**按 feature 三分**：tree-sitter / syntect / stub | `SyntaxHighlighter`/`Language`/`LanguageRegistry`/`HighlightTheme`/`SyntaxColors`/`GrammarConfig`/`LanguageParserFactory`；`new`/`tree`/`edit_tree`/`language`/`text`/`update`/`update_edits`/`update_input`/`styles`/`unique_styles`/`style_for_index`/`injection_parse_data`/`compute_injection_layers`/`input_highlighter_factory`/`has_grammar` | 🟡 38%（8/21，2 处）。**公开面 0.10 → 0.12 零变化**（+569 行是内部）；详见 [`highlighter-capability-release.md`](./highlighter-capability-release.md) |
| `diff` | 10566/130/22 | 重型复合：diff 查看器 | `DiffState`/`DiffFile`/`DiffMode`/`DiffAnnotation`/`DiffGutterMarker`/`DiffHunkSeparator`/`DiffConflict`/`DiffConflictResolution`/`DiffSpanHighlight`/`DiffTextPosition`；`parse_conflicts`/`with_syntax_highlighter`/`excerpts`/`sticky_header`/`span_highlights`/`on_text_click`/`on_text_hover`/`run_bounds`/`text_at`；**0.12 新增** span 高亮与文本命中一整套 | ⚪ 23%（5 处，`analytics_resource/dialogs/version_diff.rs`）。0.12 的 span/text 能力完全未接 |
| `chart` | 7143/83/9 | 重型复合：图表族 | `LineChart`/`BarChart`/`AreaChart`/`PieChart`/`RadarChart`/`CandlestickChart`/`SankeyChart`；`x_axis`/`y_axis`/`y_domain`/`grid`/`reference_line`/`tooltip`/`interactive`/`point_count`；**0.12 新增** `accessibility_label` | ⚪ 11%（1 处，`insight/workspace/view/column.rs` 只用 `BarChart`）。7 类图表只用了柱状 |
| `plot` | 665/25/4 | **皮肤层**（scale/shape/axis 归 base） | `new`/`band`/`span`/`h_span`/`progress`/`glide`/`focus`/`halo`/`stroke`/`fill`/`cross_line`/`dots`/`title`/`row`/`plain_row`/`show_vertical`/`show_horizontal`；**4 个类型不可达**（`CrossLine`/`Dot`/`Tooltip`/`CrossLineAxis`） | ⛔ 0 处 |

---

## 8. 反馈与浮层

| 组件 | 体量 | 性质 | 能力（可达） | 状态 |
|---|---|---|---|---|
| `dialog` | 3097/27/14 | 控件：模态对话框族 | `Dialog`/`AlertDialog`/`DialogFooter`/`DialogFooterButton`/`DialogButtonProps`/`DialogContent`/`DialogHeader`/`DialogTitle`/`DialogDescription`/`DialogEntrance`；`confirm`/`trigger`/`footer`/`icon`/`title`/`description`/`button_props`/`ok_text`/`ok_variant`/`cancel_text`/`cancel_variant`/`width`/`show_cancel`/`overlay_closable`/`close_button`/`keyboard`/`entrance`/`centered`/`margin_top` | 🟡 71%（10/14，45 处）。`cancel_variant`/`entrance`/`margin_top` 未用；**公开面 0.10 → 0.12 零变化** |
| `notification` | 1834/27/5 | 控件 + **双通道**（应用内 / 系统） | `Notification`/`NotificationList`/`NotificationType`/`NotificationDelivery`/`NotificationSettings`；`info`/`success`/`warning`/`error`/`delivery`/`system`/`in_app_and_system`/`includes_in_app`/`includes_system`/`autohide`/`timeout`/`action`/`on_click`/`placement`/`dismiss` | 🟡 60%（3/5，14 处）。**系统通知通道只用了 2 处 `in_app_and_system`，`delivery` 枚举未接**；公开面 0.12 零变化 |
| `alert` | 258/11/2 | 控件：内联告警条 | `Alert`/`AlertVariant`；`info`/`success`/`warning`/`error`/`icon`/`title`/`banner`/`visible`/`on_close` | 🟡 50%（5 处） |
| `popover` | 1017/15/2 | 控件：点击弹层 | `Popover`/`PopoverState`；`anchor`/`offset`/`arrow`/`mouse_button`/`trigger`/`default_open`/`open`（受控）/`on_open_change`/`track_focus`/`overlay_closable`/`dropdown_popup` | 🟡 100% 类型（10 处）。**受控 `open` 未用**（弹层开合仍靠内部状态） |
| `tooltip` | 1105/6/2 | 控件 | `Tooltip`；`element`/`action`（**自动渲染快捷键**）/`key_binding`/`apply`/`tooltip_renderer` | 🟡 5 处。`action`+`key_binding` 未用 ⇒ 提示里的快捷键是手写字符串 |
| `progress` | 421/5/2 | 控件 | `Progress`/`ProgressCircle`；`value`/`loading`/`color` | ✅ 100%（6 处） |
| `spinner` | 104/4/1 | 控件 | `Spinner`；`icon`/`color`/`ease` | ✅ 100%（1 处） |
| `skeleton` | 60/2/1 | 控件 | `Skeleton`；`secondary` | ✅ 100%（2 处） |
| `shimmer` | 655/8/3 | 控件/装饰：扫光 | `ShimmerText`/`ShimmerStyle`/`ShimmerSpread`；`duration`/`spread`/`reverse`/`once`/`loading_animation` | ⛔ 0 处（`Skeleton` 内部已用） |
| `empty` | 530/7/7 | 控件：空态 | `Empty`/`EmptyHeader`/`EmptyTitle`/`EmptyDescription`/`EmptyMedia`/`EmptyContent`/`EmptyMediaVariant` | ✅ 100%（22 处） |
| `attachment` | 1843/25/8 | 控件：附件卡（四态） | `Attachment`/`AttachmentContent`/`AttachmentMedia`/`AttachmentActions`/`AttachmentStatus` 等 | ⛔ 0 处 |
| `bubble` | 480/7/6 | 控件：聊天气泡 | `Bubble`/`BubbleContent`/`BubbleReactions`/`BubbleGroup` 等 | ⛔ 0 处（AI 助手消息可用） |
| `message` | 601/12/7 | 控件：消息行（头像 + 头/体/脚） | `Message`/`MessageHeader`/`MessageContent`/`MessageFooter`/`MessageAvatar` | ⛔ 0 处 |
| `message_scroller` | 884/25/2 | 控件：跟随尾部的虚拟滚动 | `MessageScroller`/`MessageScrollerState`；`append`/`prepend`/`splice`/`reset`/`scroll_to_item`/`scroll_to_end`/`is_following_tail`/`jump_button`/`with_bottom_fade` | ⛔ 0 处 |
| `speech` | 4167/31/16 | 重型设施：语音输入 | `SpeechState`/`SpeechButton`/`SpeechRecognizer`/`SpeechLocale`/`Microphone` 等 | ⛔ 0 处（Windows 后端未评估） |

---

## 9. 折叠、设置与主题

| 组件 | 体量 | 性质 | 能力（可达） | 状态 |
|---|---|---|---|---|
| `accordion` | 489/12/2 | 控件：手风琴 | `Accordion`/`AccordionItem`；`multiple`/`bordered`/`disabled`/`open`/`icon`/`hover`/`on_toggle_click`/`title_style`/`content_style` | 🟡 50%（4 处） |
| `collapsible` | 146/4/1 | 控件：单块折叠（`motion_id` 带 spring） | `Collapsible`；`open`/`motion_id`/`content` | ✅ 100%（4 处） |
| `setting` | 3116/52/13 | 重型设施：设置页骨架 | `Settings`/`SettingsState`/`SettingPage`/`SettingGroup`/`SettingItem`/`SettingField`/`SettingSection`/`SettingFieldElement`/`NumberFieldOptions`；`switch`/`checkbox`/`input`/`number_input`/`dropdown`/`scrollable_dropdown`/`element`；`get_value`/`set_value`/`default_value`/`on_reset`/`reset`/`keywords`（搜索）/`is_match`/`render`；**0.12 新增** `SettingSection`/`SettingsState` 与 `set_query`/`set_selected_index`/`state`/`section` | 🟡 62%（8/13，4 处）。**0.12 的搜索/选中态是新增能力**，我们仍用自绘侧栏 |
| `theme` | 5044/52/29 | 设施：主题系统 | `Theme`/`ActiveTheme`/`ThemeMode`/`ThemeRegistry`/`ThemeConfig`/`ThemeConfigColors`/`ThemeToken`/`SemanticThemeConfig`/`MotionTokens`/`ColorName`/`ThemeSet`；`init`/`change`/`global`/`is_dark`/`sync_system_appearance`/`sync_scrollbar_appearance`/`set_scrollbar_mode`/`semantic_tokens`/`motion_tokens`/`color_tokens`/`oklch`/`hsl`/`scale`/`radius_full`/`try_parse_color`；**0.12 新增** `ThemeLoadError` + `failed_files`/`theme_path` | 🟡 41%（12/29，🔵 全局在用）。**`scrollbar_mode`/`sync_scrollbar_appearance` 0 次**；语义 token（`SemanticThemeConfig` 等 9 类）未接 |
| `styled`（私有 mod） | 328/0/1 | 门面：`StyledExt` 家族 | `h_flex`/`v_flex`/`size_full`/`gap_*` 等 | 🔵 全仓基础设施 |
| `time`（私有 mod） | 1346/25/8 | 设施：时间格式化/locale | 25 个方法 | ⛔ 0 处（时间显示自己拼） |

---

## 10. 门面与设施（非控件）

| 模块 | 体量 | 性质 | 能力 | 状态 |
|---|---|---|---|---|
| `root`（私有 mod） | 951/11/0 | 门面 + 窗口根 | `Root::new`、`open_dialog`/`close_dialog`/`close_all_dialogs`/`open_sheet_at`/`close_sheet`、`push_notification`/`remove_notification`/`clear_notifications` | 🔵 重度在用 |
| `window_ext` | 283/0/1 | 门面：`WindowExt` 扩展 trait | `open_dialog`/`open_sheet` 等窗口级入口 | 🔵 |
| `icon`（私有 mod） | 421/9/3 | 门面 + 设施 | `Icon`/`IconName`/`IconWithAnimation`；`path`/`data`/`rotate`/`transform`/`set_icon_resolver` | 🔵 |
| `sizing`（私有 mod） | 413/10/3 | 设施：尺寸档位 | `Size`/`Sizable`/`StyleSized`；`input_px`/`input_py`/`table_cell_padding`/`table_row_height`/`larger`/`smaller` | 🔵 9 处 |
| `virtual_list` | 22/0/0 | 门面 | `VirtualList`/`v_virtual_list`/`h_virtual_list` | 🔵 |
| `index_path` | 15/0/0 | 门面 | `IndexPath`（`eq_index_path`/`index`/`section_ix`） | 🔵 |
| `component_traits` | 3/0/0 | 门面 | `Selectable`/`Sizable`/`Disableable` | 🔵 |
| `element_ext` | 35/2/2 | 门面 | `AnyChildElement`/`into_any` | ⛔ 0 处 |
| `global_state` | 10/0/0 | 门面 | `GlobalState` | ⛔ 0 处（我们用 `ProductTokenSet: Global`） |
| `history` | 2/0/0 | 门面 | 撤销历史（re-export base） | ⛔ 0 处（编辑器内核自带 undo） |
| `inspector`（私有 mod） | 690/2/1 | 设施：元素调试器（Ctrl+Shift+I） | `new`/`update_inspected_element` | ⛔ 0 处（开发期能力） |
| `touch_selection`（私有 mod） | 555/0/0 | 设施：触摸端选中 | `set_native_touch_selection`（经 `input` 暴露） | ⛔ 0 处（桌面端无场景） |
| `command` | 3433/34/5 | 子系统：命令面板 | `Command`/`CommandState`/`CommandItem`/`CommandEntry`/`CommandGroup`；`set_query`/`set_selected_index`/`on_select`/`on_query`/`filterable`/`max_h`/`group` | 🟡 60%（3/5，1 处：`app/function_manual.rs`）。**0.10 版误标"自建替代"，实际已在用**；命令面板 `quick_open` 是另一套自建，二者并存 |

---

## 11. 状态分布

**85 个模块 = 71 个 `pub mod` + 14 个私有 mod**（`component_traits` `element_ext` `icon` `index_path`
`inspector` `root` `sizing` `styled` `time` `title_bar` `touch_selection` `virtual_list`
`window_border` `window_ext`）。逐行判定合计：

| 状态 | 数量 | 模块 |
|---|---|---|
| ✅ 完全（可达类型全命中且在用） | 17 | `badge` `checkbox` `clipboard` `collapsible` `description_list` `empty` `native_menu` `progress` `radio` `select` `skeleton` `spinner` `status_bar` `switch` `tab` `tag` `toolbar` |
| 🟡 部分（在用但 <100% 或有具名缺口） | 25 | `accordion` `alert` `button` `command` `dialog` `dock` `form` `group_box` `highlighter` `hover_card` `input` `label` `list` `menu` `notification` `popover` `resizable` `scroll` `separator` `setting` `sidebar` `table` `theme` `tooltip` `tree` |
| ⚪ 在用未逐项核 | 3 | `chart` `diff` `searchable_list` |
| 🔵 间接（扩展 trait / 重导出） | 10 | `component_traits` `icon` `index_path` `root` `sheet` `sizing` `styled` `title_bar` `virtual_list` `window_ext` |
| ⛔ 未用（0 引用 0 import） | 30 | `attachment` `avatar` `breadcrumb` `bubble` `carousel` `color_picker` `combobox`(有意) `element_ext` `global_state` `grid_layout` `history` `inspector` `kbd` `link` `live_region` `marker` `message` `message_scroller` `pagination` `plot` `questionnaire` `rating` `shimmer` `slider` `speech` `stepper` `text` `time` `touch_selection` `window_border` |
| 🧱 自建（上游不可达，不在模块表内） | 1 类 | 编辑器补全 / 诊断 / hover / 签名 / inlay（`input/popovers` 全 `pub(crate)`） |

> 校验：17 + 25 + 3 + 10 + 30 = **85**，与模块总数一致。
> `⛔` 的 30 项里，对数据库 IDE 构成**能力空档**的只有 `kbd` / `breadcrumb` / `window_border` /
> `live_region` / `text` 五项；其余是场景不符（§13 D 档）或优先级低。

---

## 12. 0.10 → 0.12 变化（实测 delta）

| 模块 | 0.10 行 | 0.12 行 | Δ | 公开面变化 |
|---|---|---|---|---|
| `input` | 8464 | 10806 | **+2342** | +`GutterStyle`；+14 个 gutter/行号方法（颜色/字号/字体/间距/活动行/默认右键菜单/拼写菜单） |
| `diff` | 9426 | 10566 | +1140 | +`DiffSpanHighlight` `DiffTextPosition`；+17 个 span/文本命中方法 |
| `highlighter` | 5060 | 5629 | +569 | **零变化**（内部修复） |
| `table` | 5510 | 6065 | +555 | **零变化** |
| `menu` | 3639 | 4153 | +514 | +`danger` `accessibility_label` |
| `chart` | 6663 | 7143 | +480 | +`accessibility_label` |
| `dialog` | 2735 | 3097 | +362 | **零变化** |
| `setting` | 2851 | 3116 | +265 | +`SettingSection` `SettingsState`；+`section`/`state`/`set_query`/`set_selected_index`/`selected_index` |
| `title_bar` | 551 | 714 | +163 | 零变化 |
| `speech` | 4024 | 4167 | +143 | +4 方法 |
| `dock` | 4134 | 4272 | +138 | +`set_split_divider_line_visible` `is_split_divider_line_visible` |
| `tree` | 146 | 268 | +122 | **零变化** |
| `window_border` | 531 | 662 | +131 | 零变化 |
| `theme` | 4926 | 5044 | +118 | +`ThemeLoadError` `failed_files` `theme_path` |
| `tab` | 3622 | 3711 | +89 | +`Tab::context_menu` |
| `button` | 3958 | 4028 | +70 | +`hover_foreground` `aria_expanded` |
| `kbd` | 343 | 410 | +67 | +`label` |
| `notification` | 1834 | 1834 | **0** | **零变化** |
| `live_region` | — | 172 | **新增模块** | `LiveRegion` |
| `time` | 1548 | 1346 | −202 | 零变化（内部精简） |

**结论**：0.12 不是"新增控件"的一代。对结果集/表格/对话框/通知这些我们重度使用的模块，公开面是**冻结**的；
升级收益集中在 ①编辑器 gutter 行号可定制、②`menu::danger` 与 `button::aria_expanded` 这类语义补全、
③`setting` 的搜索/选中态、④`diff` 的 span 级高亮与文本命中、⑤`ThemeLoadError` 让主题加载失败可诊断。

---

## 13. 能力未释放清单（分档处置）

### A 档：可达、零成本、只是没接（建议直接接）

| 能力 | 位置 | 收益 |
|---|---|---|
| `kbd::Kbd` + `binding_for_action` | 快捷键提示 | 键位改一次，所有提示跟着变，不再手写 `"Ctrl+S"` |
| `tooltip::Tooltip::action` / `key_binding` | 同上 | 提示里自动带快捷键徽标 |
| `breadcrumb::Breadcrumb` | 编辑器/结果集路径 | 可点层级（当前只有字符串） |
| `window_border::window_corner_radii` / `shadow_size` / `resize_hit_size` | 窗口外观 | 圆角与边缘命中区，与自建 Mica 不冲突 |
| `live_region::LiveRegion` | 状态变化 | 无障碍播报（保存完成、执行失败） |
| `list::right_clicked_index` | 列表类面板 | 不再自己算右键行 |
| `label::highlight_matches` | 搜索结果 | 命中染色由组件做 |
| `notification::delivery`（`system` / `in_app_and_system` 枚举） | 通知 | 系统托盘通知通道 |
| `theme::set_scrollbar_mode` / `sync_scrollbar_appearance` | 主题 | 滚动条模式跟主题走 |
| `menu::danger` | 危险操作用菜单 | 语义化，不手工染色 |
| `tab::TabBar::folder` 变体 | 编辑器页签 | 文件夹样式（若要对齐 VS Code） |

### B 档：部分释放，缺口明确

| 组件 | 缺口 |
|---|---|
| `input` | gutter 行号定制（0.12 新增）未接；`Editor` 的 `default_context_menu` 未用（我们自建右键菜单）；`NumberInput`/`OtpInput` 未用 |
| `highlighter` | 语法上下文（`injection_parse_data`/`compute_injection_layers`）未接；SQL 走自写词法器（见 `highlighter-capability-release.md`） |
| `table` | `ColumnFixed`/`ColumnGroup`/`TableVisibleRange`/`SelectCellsDrag` 未用；`set_selected_*` 不再自动滚动需自查 36 处调用 |
| `dock` | `DragPanelPreview`/`TitleStyle`/分割线可见性未接 |
| `dialog` | `cancel_variant`/`entrance`/`margin_top` 未用 |
| `setting` | 搜索与选中态（0.12 新增）未用，侧栏自绘 |
| `theme` | 9 类语义 token（`SemanticThemeConfig` 家族）未接 |
| `popover` | 受控 `open` 未用 |
| `diff` | 0.12 的 span 高亮与文本命中完全未接 |
| `chart` | 7 类图表只用了 `BarChart` |

### C 档：上游未公开，自建是唯一路径（已确认，不算浪费）

| 自建 | 原因 |
|---|---|
| 编辑器补全菜单 / 诊断弹层 / hover 卡片 / code action | `input/popovers/*` 全部 `pub(crate)`，`InputState` 无补全注入 API |
| 编辑器签名帮助 / inlay hints | 同上，上游无对应公开面 |
| 编辑器 fold placeholder | `set_fold_placeholder_renderer` 可用，但占位内容需自绘 |
| `quick_open` 命令面板 | 与 `command::CommandState` 并存；`command` 用在函数手册 |

### D 档：有意不用（有书面理由或场景不符）

| 组件 | 理由 |
|---|---|
| `combobox` | `ref_picker.rs:7`：弹层结构不匹配（要标题/尺寸/底部说明三块） |
| `speech` / `carousel` / `rating` / `stepper` / `questionnaire` / `avatar` / `bubble` / `message` / `message_scroller` / `attachment` | 场景不符（无语音、无轮播、无评分、无向导、无问卷、无头像、无聊天） |
| `grid_layout` | 布局统一走 flex；引入需重排 |
| `plot` | 图表走 `chart`；`plot` 的 4 个关键类型还不可达 |
| `slider` | 数值项走输入框，滑块收益不足 |
| `pagination` | 结果集是无限滚动 |
| `shimmer` / `marker` / `link` / `color_picker` | 优先级低，需要时再接 |

---

## 14. 对"第一铁律"的操作含义（0.12 版）

1. **先判性质再看能力**：读模块文档首行出现 "Base owns …" → 行为在 `gpui-base`；
   整文件只有 `pub use` → 门面；`pub(crate)` → **不可用，别找**。
2. **只认 `pub use` 可达的名字**：`pub struct` 定义在私有子模块里等于不存在。
   判断方法：`grep "^pub use" src/<mod>/mod.rs`，不在其中的就是内部件。
3. **`pub(super)`/`pub(crate)` 是明确的"未公开"信号**（`tab::max_width`、`input::popovers`）。
   遇到它不要假设"组件没这个能力"，也不要绕道取用——按 §13 C 档自建，并留书面理由。
4. **重型复合先列 `*State` 的 `pub fn`**，再决定是否自建；它们的自建成本都在千行级。
5. **本次审计纠正了两处历史误判**：`native_menu` 实际在用（编辑器右键菜单）、`command` 实际在用（函数手册）；
   0.10 版把"文件里定义 pub"当公开面，导致 `input` 的补全族被误记为"能力已有而未用"。

---

## 15. 待办

- [ ] A 档 11 项逐条评估落地成本，给出"接/不接"结论（下一轮）
- [ ] `table::set_selected_*` 不再自动滚动的 36 处调用点自查（0.12 行为静默翻转）
- [ ] `theme` 语义 token 与自建主题键的映射表（`theme-keys.json` 现为 143 键）
- [ ] `diff` 的 span/text 能力在版本对比面板的可用性验证
- [ ] 0.10 版矩阵在文首标注"已被本文取代"（避免两份并存误导）