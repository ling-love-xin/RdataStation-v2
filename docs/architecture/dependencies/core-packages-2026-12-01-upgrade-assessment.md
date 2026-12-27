# 核心包代际评估：gpui-kit 0.12.0 / gpui-fast 0.1.20（2026-12-01）

> 本文回答两个问题：**gpui-fast 单独升有没有必要**、**gpui-kit 0.12 这一代对我们具体有什么用处**。
> 所有数字来自本地源码、`Cargo.lock`、crates.io API 与镜像 sparse index 实测，取证命令见 §11。
> 上一代评估见 [`core-packages-2026-11-22-upgrade-assessment.md`](./core-packages-2026-11-22-upgrade-assessment.md)；
> 0.11 单版评估见 [`gpui-kit-0.11.0-impact-assessment.md`](./gpui-kit-0.11.0-impact-assessment.md)。

> **状态回填（2026-12-06）：本文"当前不建议升"的结论已被推翻并执行完毕。**
> 2026-12-05 已按"整代升级 + 两个 vendor 包重打私有 patch"的路径落地
> gpui-kit / gpui-base / gpui-component **0.12.0**（`gpui-fast` 0.1.20 / `gpui-pre` 0.3.15），
> 过程、patch 迁移与验证矩阵见 [`gpui-kit-0.12.0-upgrade-report.md`](./gpui-kit-0.12.0-upgrade-report.md)。
> 本文保留为**决策前的评估快照**：§2 的可获取性判断（镜像只到 0.11.0）在当时成立、现已不适用；
> §5.5 关于 `component::table` 的回归面提示**仍然有效**（`set_selected_*` 不再自动滚动）。

## 1. 结论摘要

1. **gpui-fast 不能单独升。** 它被 `gpui-pre` 精确版本锁在代际内：`gpui-kit` 0.10.0 / `vendor/gpui-base` /
   `vendor/gpui-component` 三处都要求 `gpui-pre =0.3.12`，而 gpui-fast 0.1.19 要求 0.3.14、0.1.20 要求 0.3.15。
   单独改 gpui-fast 会拉入第二套 `gpui-pre-*` 支撑 crate，`SharedString` / `SumTree` 类型不同源，编译即断。
   **换 gpui-fast 的唯一路径是整代升级。**

2. **当前不建议升，理由是可获取性 + 时机，不是价值。** 镜像 sparse index 实测：`gpui-kit` / `gpui-base` /
   `gpui-component` 只到 **0.11.0**，**0.12.0 未同步**（0.12.0 于 2026-11-30 22:58 北京时间发布，本篇写于
   12-01 凌晨 02:21，距今约 3.5 小时）；同期 `gpui-fast` 已到 0.1.20、`gpui-pre` 已到 0.3.15。要装 0.12.0
   只能走 git 依赖或官方 sparse index，不在既有构建假设内。

3. **收益真实存在，且集中在四处**：Windows 端渲染健康（软渲染 / RDP / 窗口生命周期 / 高密度浮层）、
   大列表与结果集布局（列表层策略 + 保留布局节点）、右键菜单与 a11y 语义化、**编辑器能力从"我们手搓"变成
   "base 层公开 API"**（折叠批量控制、gutter 左右与顺序、命中测试、亚像素滚动、IME 组字状态）。

4. **勘误（相对上一轮口头结论）**：上一轮说"gpui-kit 高层 Editor 组件功能丰富、我们吃不到"，这个判断不成立。
   实测 `component/input/editor.rs` 只有 **12 个公共项**（`Editor`/`new`/`appearance`/`aria_label`/`bordered`/
   `context_menu`/`disabled`/`h`/`on_paste`/`readonly`/`role`/`tab_index`），是个薄壳，0.12 仅多 `gutter_style`。
   真正的编辑器能力全在 `gpui-base` 的 `input` 层——**我们正好建在这一层**（见 §6），所以新版编辑器能力
   绝大部分**用得到**。

5. **代价确定**：整代升 + 两个 vendor 包重打私有 patch——补丁面 **16 个源文件、约 +1459 −100**
   （审计文档前次记 93 hunk，最后一版未重数），上游一个都没有的 public 符号实测 **41 个**（base 24 +
   component 17，详见 §8.2）。其中 gutter 一组与上游新增的 gutter API 语义重叠，需合并而非覆盖；另需改
   `Keystroke::parse` / `KeyBinding::new` 59 处，并全量复跑 142 个目标。

6. **结果集表格是反例（§5.5）**：`component::table` 的公开面 0.10→0.12 **83 个符号一字不差**，
   8 个文件里 5 个字节完全相同。唯一实质变化是 `set_selected_*` **不再自动滚动**——编译不报错、
   行为静默翻转，命中我们 36 处调用点。收益只有「退役 1 个补丁 + 列宽拖拽手柄 hover 修复 + 内部列虚拟化」。
   所以表格不是升级理由，而是升级时**必须单独过一遍的回归面**。

## 2. 版本事实与可获取性（实测）

| 包 | 我们锁的版本 | crates.io 最新 | 清华镜像 sparse index | 备注 |
|---|---|---|---|---|
| gpui-kit | 0.10.0 | 0.12.0（11-30 22:58） | **仅到 0.11.0** | 0.12.0 未同步 |
| gpui-base | 0.10.0（vendor） | 0.12.0 | **仅到 0.11.0** | 同上 |
| gpui-component | 0.10.0（vendor） | 0.12.0 | 仅到 0.11.0 | 同上 |
| gpui-pre | 0.3.12 | 0.3.15 | 0.3.15 ✅ | 精确钉死，项目不直接使用 |
| gpui-fast | 0.1.17（11-17） | 0.1.20（11-30 10:16） | 0.1.20 ✅ | 由 gpui-kit 的 `gpui-fast` feature 带入 |

发布节奏（crates.io）：

- gpui-fast：0.1.16（11-16）→ 0.1.17（11-17）→ 0.1.19（11-23）→ 0.1.20（11-30）
- gpui-kit：0.10.0（11-16）→ 0.11.0（11-23）→ 0.12.0（11-30）

## 3. 代际绑定关系（硬约束）

| 代际 | gpui-kit | gpui-base / component | gpui-pre | gpui-fast |
|---|---|---|---|---|
| **当前** | 0.10.0 | ^0.10.0 | **=0.3.12** | ^0.1.16 → 实锁 0.1.17 |
| 中间代 | 0.11.0 | ^0.11.0 | =0.3.14 | ^0.1.19 |
| 目标代 | 0.12.0 | ^0.12.0 | =0.3.15 | ^0.1.20 |

`vendor/gpui-base` 与 `vendor/gpui-component` 自身还硬钉了一组支撑 crate：

```
gpui =0.3.12 · gpui_macros =0.3.12 · sum-tree =0.3.12
```

gpui-fast 0.1.17 同样把自己钉在 `=0.3.12`（`collections` / `scheduler` / `sum_tree` / `refineable` /
`gpui_util` / `gpui_shared_string` / `http_client` / `bench_metrics`）。两侧一致，所以现在能编；
一旦 gpui-fast 换代而 base 不动，这组类型就会分裂。

## 4. 收益一：gpui-fast 0.1.17 → 0.1.20（渲染内核）

| 变化 | 内容 | 对我们的落点 |
|---|---|---|
| 渲染管线重写（0.1.19, zed#66806–66812） | 手工裁剪基元几何、路径分块、基元批处理、depth-buffer overdraw 降低、Levien 阴影近似；wgpu/Metal/DX 全量移植 | 结果集网格重绘、ER 图路径（`crates/database/src/er/view.rs`）、面板阴影 |
| Windows 遮挡剔除（#149） | 被后续不透明矩形/图片覆盖的基元跳过绘制 | 多层 Dock + 浮层 HoverCard 叠加 |
| 软件适配器部分重绘（#150） | 无独显 / 远程桌面（WARP）走增量重绘 | RDP、虚拟机、老机器 |
| 窗口生命周期（#186 / #190 / #198） | VSync 循环跳过已销毁窗口；空闲唤醒不等 VSync 出首帧；`WM_DESTROY` 后不再调销毁 | 频繁开关面板/对话框、切回窗口时的卡白帧 |
| 图层与列表（#169 / #170 / #171 / #181） | 出屏行布局节点设上限；列表层只重绘可见行；每帧剧变的层自动降级；动态纹理复用场景 | 结果集虚拟滚动、数据源树、Mock 生成器长列表 |
| 布局复用（#199, zed#67222/23） | 上游保留布局节点；测量未变则不重新布局；新增 `request_keyed_measured_layout` | 大表格/网格的静止帧布局成本 |
| 交互正确性（#175 / #174 / #191） | hover 样式与实际绘制对齐；按下即取消挂起 tooltip；指针离开窗口清除 hover / group_hover | 我们 Tooltip 相关 421 处 / 91 文件 |
| 无障碍（#184 / #188 / #189） | prepaint 失败回滚 a11y 节点；重复跟踪的 focus handle 合并为一个 Tab 停靠点；a11y 节点仅在可见可命中处响应 | 我们 a11y 相关 102 处 / 55 文件；此前踩过 A11y 重复 ID 闪退 |
| 字体与文本（#200 / #177） | 无字体可解析不 panic；缺斜体字面时合成斜体 | 特殊字体健壮性、SQL 注释斜体 |

**性能幅度要说实话**：上游只公布了 0.1.20 的 headless 结果——65 个场景每帧指令数**中位数 −1.53%**，
最差场景 +0.30%。0.1.19 的渲染器重写未公开幅度。所以这一层的价值是**架构换代 + 正确性**，不是可量化的帧率跃升。

## 5. 收益二：gpui-kit 0.12（组件与输入层）

### 5.1 `gpui-base` 的 `input/base/state.rs`：0.12 新增 21 项公共 API（全表）

```
fold_all · unfold_all · fold_at_level · set_folded · fold_candidates
gutter_side · gutter_order · set_gutter_side · set_gutter_order
hit_test · context_menu_hit · row_bounds
scroll_y_f64 · set_scroll_y_f64 · scroll_by_y_f64 · content_height_f64
scrollbar_placement · set_scrollbar_placement
is_composing
active_line_only_when_focused · set_active_line_only_when_focused
```

口径说明：其中 `set_folded` 在 0.10 已存在于 `DisplayMap` 层（`display_map/display_map.rs:138`，`pub fn`），
`fold_candidates` 在 0.10 只是 `FoldMap` 的 `pub(super)`（外部不可达）；0.12 的实质提升是**把它们搬到
`InputState` 公开面**，并补齐批量（`fold_all` / `unfold_all`）与层级（`fold_at_level`）命令。其余 17 项 0.10 完全没有。

新增文件（0.10 均无）：

| 文件 | 归属 | 内容 |
|---|---|---|
| `input/editor/line_decorations.rs` | gpui-base | `LineDecoration` 行装饰（书签/行标记） |
| `input/editor/spacers.rs` | gpui-base | `Spacer` / `SpacerProvider` 间隔行（折叠占位、分组分隔、内联承载）；投影层 `SpacerMap` / `SpacerRows` 为 `pub(super)` |
| `input/base/spelling.rs` | gpui-base | 拼写检查 |
| `src/live_region.rs` | gpui-component | `LiveRegion` 无障碍播报 |

### 5.2 组件层（我们确实在用 component 组件，故可直接受益）

| 变化 | 对我们的落点 |
|---|---|
| `PopupMenuItem::ElementItem` 增 `accessibility_label`、`Item` 增 `danger` | 右键菜单 464 处 / 56 文件；`danger` 补上 rds-design「危险操作要明确」缺的那一环 |
| `Table::set_selected_*` 不再自动滚动；仅主键拖动滚动条；隐藏面板不参与 resize | 结果集选格/多选、Dock 分隔条 |
| Tabs 指针按下即聚焦 | 焦点管理 390 处 / 68 文件 |
| Popover 关闭后按受控方式恢复焦点 | 浮层焦点归属 |
| Dialog backdrop 收进 client frame；通知层位于模态之上 | 弹窗层级正确性 |
| 左侧竖滚动条、`DockSkin` 隐藏静止分隔线、resizable 拖拽状态 | Dock 视觉细节 |
| `LiveRegion` + 菜单/对话框/图表/侧栏读屏覆盖 | a11y 语义补齐 |

### 5.3 `gpui-component::input::Editor`：我们在用，但它是个壳

**先纠正一个此前说错的事实**：我们**在用它**——`crates/editor/ui/src/body/mod.rs:435` 就是
`Editor::new(&self.state)`。此前"我们没采用高层 Editor"的说法不成立。

壳层的公开方法实测（`pub fn` 计数）：

| 版本 | 公开方法 | 清单 |
|---|---|---|
| 0.10 | **11** | `new` / `appearance` / `aria_label` / `bordered` / `context_menu` / `disabled` / `h` / `on_paste` / `readonly` / `role` / `tab_index` |
| 0.12 | **12** | 上述 11 项 + **`gutter_style`** |

所以"好多功能用不上"的真实成因不是壳缺功能，而是**壳只做属性装配、不做行为透传**。这一点在我们代码里
有直接物证——`body/mod.rs:142` 的注释原文：

> 书签 gutter：条带宽度只能设在状态上（`Editor` 组件没有透传口），集合先建空的——

即：想配置任何语义能力，都必须绕过 `Editor::new`，自己拿 `EditorState` → `InputState` 去设。
0.12 给壳补的 `gutter_style` 是**唯一**一项新增透传口，其余 20 项状态层 API 仍要走状态层。这不是缺陷，
但决定了我们的用法：**壳负责外观，能力全在状态层**。

### 5.4 编辑器能力可得性总表（"到底哪些功能我们现在用不上"）

逐项回答"0.10 我们只能怎样 → 0.12 能怎样 → 落到哪个模块"。表内"现状"一列全部来自 `crates/` 实测。

| 能力 | 0.10 现在的做法 | 0.12 提供的 | 我们的落点 | 性质 |
|---|---|---|---|---|
| 批量折叠 / 按层级折叠 | 只能逐条 `DisplayMap::set_folded`；候选集 `pub(super)` 读不到，嵌套层级要自己算 | `fold_all` / `unfold_all` / `fold_at_level(level)` / `fold_candidates` | 编辑器折叠 15 处 / 6 文件；"折叠全部""按层级折叠"命令 | 去掉自算 |
| 整行背景带（不只是 gutter） | 无。`GutterDecoration` 只能画行号槽 | `LineDecoration { row, background, gutter_icon }` + `LineDecorationProvider`（每帧按可见行询问，颜色可跟主题） | 书签与行标记 **264 处 / 35 文件**；出错行、当前执行行、搜索命中行着色 | 替代自绘 |
| 行间插入空行（承载内容） | 无 | `Spacer::below/above(line, rows).with_background(..)` + `set_spacer_provider` + `refresh_spacers`（`spacers.rs:88/103`，均为 `pub`） | **分析模式内联结果块**（SQL 语句下方直接摊开结果/图，不必另开面板）；折叠占位；分组间隔 | **纯新增能力** |
| gutter 左右与顺序 | 只能设宽度（壳无透传口，见 §5.3） | `gutter_side` / `gutter_order` / `set_gutter_side` / `set_gutter_order` | 行号槽置左、书签列紧邻行号（对齐 DBeaver 习惯） | 配置能力 |
| 坐标命中 | 自算偏移量 | `hit_test(pos) -> Option<InputHit>` / `context_menu_hit` / `row_bounds` | 双击跳转、右键菜单定位行（右键菜单 **464 处 / 56 文件**） | 去掉自算 |
| 亚像素滚动 | 整像素 | `scroll_y_f64` / `set_scroll_y_f64` / `scroll_by_y_f64` / `content_height_f64` / `scrollbar_placement` | 长 SQL 滚动位置保存与恢复、滚动条位置精确 | 精度补齐 |
| 中文输入法组字期 | 无法判断，组字中仍可能触发补全/快捷键 | `is_composing` | 补全 **170 处 / 34 文件**（`body/completion.rs` 17 处） | 正确性修复 |
| 活动行高亮作用域 | 恒高亮 | `active_line_only_when_focused` / `set_active_line_only_when_focused` | 三预设共用一份视图、Dock 内可能并排多个编辑器时不串高亮 | 正确性修复 |
| 拼写检查 | 无 | `input/base/spelling.rs` | `.rdsnote` 分析笔记 | 纯新增能力 |
| 壳层 gutter 样式 | 必须绕 `Editor::new` 去 `EditorState` 设 | `Editor::gutter_style` | `body/mod.rs:435` 一处配好 | 少一次绕道 |

**仍然拿不到（诚实边界）**：

- 壳层其余语义仍不透传：20 项状态 API 全部要走 `EditorState` / `InputState`，`Editor::new` 只管外观。
- `SpacerMap` / `SpacerRows` / `DisplayRow` 都是 `pub(super)`，投影逻辑不可自定义；能用的只有
  `Spacer` / `SpacerProvider` 这一对公开入口，且折叠隐藏行上的 spacer 不显示。
- `LineDecoration` 只有"整行背景 + 一个 gutter 图标"两个字段，没有前景色/边框/圆角；
  复杂样式（例如整段 diff 的左右分栏着色）仍需自绘。
- 0.12 新增的 13 项之外，我们的 13 个补丁方法上游一个都没有（§8.2），**升级会先丢能力、再补回来**。

### 5.5 结果集表格（`component::table`）：公开面**零变化**，但行为变了

比对方法：拉未打补丁的 `gpui-component-0.10.0.crate` 解包（`.rds/tmp/gp10/`），与 `vendor/gpui-component`
（0.10 + 私有 patch）、`gpui-component-0.12.0`（`.rds/tmp/gp12/`）三份逐文件做 MD5 + `pub` 符号集合差。

| 文件 | 原始 0.10 | vendor | 0.12 | 10 vs 12 |
|---|---|---|---|---|
| `data_table.rs` | 14152 | 14549 | 14152 | **字节相同** |
| `delegate.rs` | 9465 | 9752 | 9465 | **字节相同** |
| `loading.rs` | 3089 | 3089 | 3089 | **字节相同** |
| `mod.rs` | 257 | 282 | 257 | **字节相同** |
| `table.rs` | 18502 | 19212 | 18502 | **字节相同** |
| `column.rs` | 9954 | 10275 | 10069 | 有改动 |
| `state.rs` | 127441 | 141962 | 145613 | 有改动 |
| `hit.rs` | — | 6174 | — | **纯补丁新增文件** |

公开符号：原始 0.10 = **83**、0.12 = **83**，集合完全相同 → **上游 0.10→0.12 新增 0 项、删除 0 项**。
vendor 多出的 7 项全部是我们的私有 patch：

```
CellHitGeometry · cell_at_point · SelectCellsDrag · begin_drag_at
drag_select_to · debug_hit_geometry · set_selected_cell_without_scroll
```

#### 唯一的真实变化：选中 API 不再滚动（编译不报错，行为翻转）

| 版本 | `set_selected_cell` | `set_selected_row` |
|---|---|---|
| 原始 0.10 / vendor | `scroll_to_item(row, ScrollStrategy::Center)` + `scroll_to_col(col)`——**会滚** | 按方向 `Bottom` / `Top`——**会滚** |
| 0.12 | `select_cell(row, col, **false**)`（`state.rs:850` → `:854`）——**不滚** | `select_row(row, **false**)`（`state.rs:745` → `:749`）——**不滚** |

0.12 新增私有方法 `select_row(row, scroll: bool)`（`:749`）、`select_col(..)`、`select_cell(row, col, scroll)`
（`:854`）：`set_selected_*` 传 `false`，点击与键盘路径传 `true`。上游自己的测试名把意图写明了：
`programmatic_selection_keeps_the_viewport_but_keyboard_reveals`。

**我们的调用点实测 36 处**：

| API | 处数（含测试） | 非测试关键点 |
|---|---|---|
| `set_selected_cell` | 22 | `panel/events.rs:413/813/2843`、`panel/lifecycle.rs:541/700` |
| `set_selected_row` | 13 | `app/src/editor_result_nav.rs:89`、`panel/lifecycle.rs:532/608/617/653/701`、`panel/events.rs:2575/2576` |
| `set_selected_cell_without_scroll`（补丁） | 1 | `grid/header.rs:360`（左上角全选，本就要求不滚） |

升级后这 36 处**全部不再把选中行滚进视口**——编辑器结果导航跳行、切换结果集恢复选中、搜索定位命中
都会停在视口外。必须逐点判定，需要露出的显式补 `scroll_to_row` / `scroll_to_col`（两者 0.10 已有）。

#### 净收益（都很小，只有一条是实打实的）

1. **可退役 1 个补丁**：`set_selected_cell_without_scroll` 的存在理由（0.10 的 Center 居中）在 0.12 消失，
   `grid/header.rs:360` 可改回 `set_selected_cell`。
2. **列宽拖拽手柄 hover 一致性**：`column.rs` 唯一改动是新增私有字段 `resize_handle_group: SharedString`
   （拖拽手柄的 hover group 缓存），即 0.1.19 的 #175「hover 样式与实际绘制一致」落到了表格 resize 手柄。
3. **列侧内部虚拟化重构（间接，API 驱动不了）**：`state.rs` 生产代码 **+561 / −213 行**（不含测试；
   测试从 264 行增到 476 行），新增 `visible_scrollable_col_range`、`prepare_visible_body_cols`、
   `render_scrollable_cell`、`rebuild_col_origins`、`horizontal_offset_for_col_in`、`table_cell_id`、
   `header_corner_radius`，并把 `scroll_to_col` 调用点从 3 处扩到 13 处。公开面没变，所以对我们只是
   「少 prepaint 一些列」的间接收益；宽表能否实测受益**未验证**。
4. **表头圆角** `header_corner_radius`——视觉细节。

#### 代价：4 个补丁必须继续挂

`hit.rs`（6174 字节）在原始 0.10 与 0.12 里都不存在，是纯新增文件：公开项 `CellHitGeometry` /
`cell_at_point` + 5 个测试。实测它**不访问任何私有字段**（`self.xxx` / `state.xxx` 零命中），只走公开取值
方法，重打成本低但必须做——`grid/selection.rs:271` 依赖它，`SelectCellsDrag` / `begin_drag_at` /
`drag_select_to` / `debug_hit_geometry` 会一并消失。

**一句话结论**：结果集这一块的升级动机远弱于编辑器（零 API 新增），真正的风险是那条**静默的行为变更**；
收益只有「退役 1 个补丁 + 一处 hover 修复 + 内部列虚拟化」。所以它不是升级的理由，而是升级时必须
专门过一遍的回归面。

### 5.6 表格组件能力覆盖度：没有完全释放（钩子缺 6 个、配置缺 5 个）

口径：`vendor/gpui-component/src/table` 公开面 90 个符号 + `TableDelegate` 26 个方法，对照 `crates/` 实际调用点
（`.rds/tmp/table_coverage.py` / `.rds/tmp/gap_check.py`）。注意 `new`/`child`/`id` 这类泛名统计会严重污染，
下表只列语义唯一、可核实的项。

**已接通（组件内部路径或我们主动驱动）**

| 能力 | 走哪条路 |
|---|---|
| 单元格 / 行 / 列三种选择、`set_selection` | `set_selected_cell` 23 处、`set_selected_row` 15 处、`set_selected_col` 3 处、`set_selection` 5 处 |
| 拖拽框选 | 我们的补丁 `SelectCellsDrag` / `begin_drag_at` / `drag_select_to` + `cell_at_point`（`grid/selection.rs`） |
| 列宽拖拽 | 组件 resize handle 内部（`state.rs:1949` `resize_handle_band`） |
| 双击列头自适应 | 组件内部 `click_count == 2 → view.fit_col(...)`（`state.rs:2019`）+ 我们的 `fit_column`（`table_impl.rs:171`） |
| 列排序 / 列移动 | `Column::sort` + delegate `perform_sort`；`col_movable` + `move_column` |
| 列固定（仅左侧） | `Column::fixed_left` 3 处 |
| 斑马纹 / 边框 / 表头行高 / 内边距 | `stripe` 6、`bordered` 12、`header_row_height` 10、`paddings` 4 |
| 分页加载 | delegate `has_more` / `load_more` + `visible_rows_changed` |
| 空态 / 表头渲染 / 右键菜单 | delegate `render_empty`、`render_header`、`render_th`、`context_menu` |

**组件给了、我们没接（含已核销项）**

| 钩子 / API | 不接的后果 | 优先级 |
|---|---|---|
| `cell_label` / `row_label` | 两者默认 `None`，组件把 `cell_label` 拼成 `row_label` 也只得空串；`render_td` 里没有 aria/role（`table_impl.rs:145` 全区无 `aria`）→ 表格体对读屏近乎空白 | P1 ✅ 已接（`22f67e02`） |
| `visible_columns_changed` | 经核销：**无消费场景**。一格的文本全部在内存（`grid/text.rs:49-71` 的 `row_cell_text` 只读 `rows` / `local` / 展开快照，形状见 `panel/data.rs:117-120` 的 `Vec<Vec<String>>`），事实帧只服务排序比较（`grid/view_rows.rs:756-769`）；横向虚拟化本就跳过不可见列（`table/state.rs:2410`）→ 回调到了也无事可做 | **P0 → 核销（不释放）** |
| `Column::max_width` | 列宽无上限，双击自适应遇到超长文本列可能被撑到极宽（只有行号槽自己 clamp 到 400） | P1 ✅ 已接（`4258d5ec`，上限 600px） |
| `loading` / `render_loading` | 经核销：`loading == true` 时组件**整表替换**（`table/state.rs:3185-3189` 只挂 `loading_view`，`!loading` 才挂 `inner_table`，列头一起消失），而本仓翻页是追加式（`load_more` 追加进 `rows`）、执行期保留上一份结果（同步只在结果到达时下发，`panel/lifecycle.rs:954-989`）——接上会在翻页瞬间抹掉已显示的行 | **P1 → 核销（不释放）** |
| `Column::fixed_right` / `ColumnFixed::Right` | 只能左固定，不能右固定（DBeaver 场景弱需求） | P2 |
| `scrollbar_mode` / `scrollbar_visible`（1 处）/ `scroll_bounce` / `fixed_cols_border` | 滚动条形态、回弹、固定列分隔线全部用默认，DBeaver 风格细常显滚动条无法对齐 | P2 |
| `group_headers` / `render_group_th` | 无多级/分组表头（结果集无此场景，可明确划掉） | — |
| `render_last_empty_col` / `clear_selection` / `refresh_header_layout` / `dump_range` / `headers` | 空白列填充、清空选择、表头布局显式刷新、区域导出都没走组件入口 | P3（见下） |

**看起来绕开了组件、实际同源（三条已核，前两条是假风险）**

| 项 | 现状 | 核查结论 |
|---|---|---|
| 右键定位 | 走的是组件钩子 `context_menu(row_ix, …)`（`grid/table_impl.rs:156-167`），目标格由本仓在 `render_td` 的右键 handler 里记一笔（`grid/cell.rs:370` 行号槽 / `:582` 数据格） | **同源，无分叉**：组件在 td 外层 wrap 挂右键（`table/state.rs:2892-2894`），本仓 `render_td` 是它的 inner child（`:2868`），事件从内层冒出时两边拿到同一个 `(row_ix, col_ix)` 字面值；组件的 `right_clicked_cell` 只用来画描边（`:2844`）。**`cell_at_point` 全仓只在测试出现，不存在坐标反推** |
| 选择模式 | 读 `selected_cell` / `selected_row` / `selected_col`，不读 `selection()` | **同源，无分叉**：`selection()` 就是这三个 accessor 按 行→列→格 优先级合并（`table/state.rs:567-577`），不带来新信息 |
| 复制导出 | 自实现 TSV（`grid/view_rows.rs:466`、`grid/menu.rs` 多处 `write_to_clipboard`），不用 `dump_range` | 口径差异是真的（行号列、固定列顺序），但 `dump_range` 属 P3 便捷项，不是缺口 |

**结论**：能力释放度约是「行为主干全通、周边接口没接」。主干（选择/列宽/排序/固定/分页/空态/右键）都在用；
本轮四项候选全部有定论：`cell_label`/`row_label` 读屏文本（`22f67e02`）与 `Column::max_width`（`4258d5ec`，上限 600px）**已落地**；
`visible_columns_changed`（P0）与 `loading`/`render_loading`（P1）**经核销为不释放**——不是遗留缺口，而是本仓数据模型与组件语义对不上
（全量文本在内存、追加式分页、执行期保留旧结果）。剩下的是 P2 视觉项（滚动条形态 / 右固定）与 P3 便捷项。

**能不能不升级就补齐？能。**

上表每一项在 vendor 0.10.0 里都存在，且**都被组件内部真正消费**（不是只声明了没人调）：

| 能力 | 0.10 消费点 |
|---|---|
| `visible_columns_changed` | `state.rs:1753`（可见列范围变化时组件自己回调） |
| `cell_label` / `row_label` | `state.rs:1825`、`delegate.rs:162` / `state.rs:2562` |
| `loading` / `render_loading` | `state.rs:3031` / `state.rs:3056` |
| `Column::max_width` | `column.rs:235` 定义，`state.rs:1580` 在 `fit_col` 里 `.min(max_width)` |
| `Column::fixed_right` | `column.rs:179` 定义，`state.rs:1874`/`2530` 右固定渲染与手柄 |
| `scrollbar_mode` / `scroll_bounce` / `fixed_cols_border` | `state.rs:2986`+`:3006` / `:3175` / `:2044` |
| `render_last_empty_col` | `state.rs:2429`/`2458`/`2752`/`2826` |
| `group_headers` / `render_group_th` | `state.rs:822` / `:2445`/`:2513` |
| `clear_selection` | `state.rs:724`/`1182`（`TableSelection::None` 时组件自调） |
| `refresh_header_layout` | `state.rs:801` 对外入口 |
| `dump_range` / `headers` | `state.rs:770`/`795`（`to_csv`/`to_tsv` 系方法内部用） |

**顺带纠正一处过时注释**：`crates/result_panel/src/grid/cell.rs:438` 写着"组件库只公开了 `right_clicked_row`"，
但 0.10 的 `state.rs:618` 就有 `pub fn right_clicked_cell() -> Option<(usize, usize)>`。右键定位可以直接接组件，
不必再自己用 `cell_at_point` 反推——这条注释建议在动手改右键时一并删掉。

因此：**补能力不需要升级；0.12 换的是内部实现质量**（列侧虚拟化重构、`resize_handle_group` 修 #175 拖拽手柄 hover
一致性、表头圆角）**和 `set_selected_*` 不再滚动这条语义翻转**，不是"解锁新 API"。补完钩子后若再升 0.12，这些钩子
原样保留，不产生二次返工——这也是先补 0.10、后升代的依据。

唯一需要留意的粒度差：`visible_columns_changed` 在 0.10 由重构前的代码触发（`state.rs:1753`），0.12 把列可见范围
计算换成了 `visible_scrollable_col_range` / `prepare_visible_body_cols`，`scroll_to_col` 调用点 3→13。回调签名
（可见列 `Range<usize>`）不变，但触发频次可能更细。按 0.10 写完不必改，升级后行为只会更准。

### 5.7 逐组件释放度（口径：vendor 0.10 公开符号 vs `crates/` 出现过的标识符）

> 取证：`.rds/tmp/comp_audit.py` → `comp_audit.txt`；`.rds/tmp/comp_tokens.py` → `comp_tokens.txt`。
> 这是**粗口径**（标识符是否出现），不等于调用次数；只用来定位"能力在不在线"，不用于宣称功能完整度。
>
> **逐组件完整版**：`docs/architecture/ui/gpui-kit-0.10-component-capability-matrix.md`
> （全部 70 个 `pub mod` + 14 个门面，逐条给"性质 / 真实公开方法名 / 路径引用次数"，本节的百分数是它的粗口径前置）。

我们一共接了 40+ 个模块。按引用量：`button`(93) `input`(73) `dock`(66) `table`(45) `dialog`(40)
`menu`(38) `scroll`(33) `list`(23) `empty`(19) `tab`(16) `separator`(12) `checkbox`(11) `tag`(10) `switch`(10)。

| 组件 | 公开/命中 | 释放不完全的关键能力 | 判定 |
|---|---|---|---|
| `input` | 489 / 182 | `CompletionMenu`(State)、`HoverPopover`/`HoverProvider`、`DiagnosticPopover`/`DiagnosticEntry`、`InlineToken` 全家、`CodeActionMenu`/`Provider`、`DocumentColorProvider`、semantic tokens provider、`FoldPlaceholderRenderer` | **主动自建替代**（`editor/ui/src/body/completion.rs`），不是漏接 |
| `table` | 92 / 71 | 见 §5.6（6 个钩子 + 5 个配置） | 真缺口，可在 0.10 补 |
| `dock` | 194 / 97 | `DockAreaState`、`dock_locked`、`TabGroupRenderer`、`PanelBuilder`、`is_dock_collapsible`、`DropPlaceholderBounds` | 布局锁定/快照需求没落在组件上 |
| `tab` | 27 / 25 | `last_empty_space`（右侧空白区）、`aria_label` | 空白区新建/拖拽与读屏未接 |
| `list` | 37 / 28 | `set_selectable`、`set_searchable`、`right_clicked_index`/`set_right_clicked_index`、`ListEvent`、`on_mouse_enter`、`ListSeparatorItem` | 行选中与右键**全自管** |
| `theme` | 81 / 36 | `set_scrollbar_mode`、`sync_scrollbar_appearance`、`ScrollbarTheme`、`ResizableTheme`、`MotionTokens`/`with_motion` | 滚动条形态与动效令牌没接 |
| `dialog` | 58 / 44 | `close_on_escape`、`close_on_backdrop_press`、`entrance`、`DialogFooterButton`、`DialogClose`、`margin_top` | 关闭行为吃默认 |
| `menu` | 49 / 33 | `ContextMenuState`、`menu_element*` 系列、`AppMenuBar`、`check_side` | 菜单构造走 `PopupMenuItem`，等价 |
| `button` | 60 / 46 | `ButtonGroup`、`ToggleGroup`/`ToggleVariant`、`ButtonIcon`、`loading_icon`、`tooltip_placement`、`shadow` | 按钮组/图标按钮未接 |
| `tooltip` | 26 / 12 | `show_delay`、`grace_period`、`with_offset`、`key_binding`、`render_with` | 延迟与快捷键提示未接 |
| `popover` | 26 / 17 | `set_open`/`toggle_open`/`sync_open`/`set_on_open_change`/`trigger_with` | 开合状态自管 |
| `select` | 36 / 30 | `highlight_matches`、`on_dismiss`、`title_prefix`、`accessibility_value` | 搜索高亮未接 |
| `scroll` | 4 / 3 | `scroll_bounce` | 未接 |
| `notification` | 32 / 28 | `NotificationSettings`（`includes_in_app`/`includes_system`）、`NotificationDelivery` | 系统通知通道未接 |
| `resizable` | 39 / 25 | `ResizableState`、`ResizeHandle(Renderer/State)`、`reset_panel`、`insert_panel`、`with_appearance` | 只用 `h_resizable`/`v_resizable`/`resize_handle` 三件套 |
| `setting` | 58 / 41 | 字段渲染器整体绕开（理由见 §5.9 的 `setting` 条）；`resettable`、`number_input`、`sidebar_size_range`、`with_disabled`、`group_variant` | 行框架全释放；控件层主动自建（分段档位对齐 DBeaver）；`layout` 与 a11y 已释放 |
| `accordion` | 23 / 17 | `keep_mounted`、`AccordionItem`、`title_style` | 收起态卸载，长内容会重建 |
| **已满** | — | `empty` 14/14、`tag` 15/15、`toolbar` 10/10、`description_list` 16/16、`badge` 7/7、`progress` 8/8、`status_bar` 4/4、`collapsible` 6/6（`switch`/`checkbox`/`radio` 只差 Styles 类型） | 口径是**全仓**；其中 `empty` / `description_list` / `status_bar` / `badge` / `tag` / `progress` 在**结果集模块内仍是 0 引用**，模块内有同构自建，见 §5.10 表二 |

一句话：**除表格外，释放度最低的三块是 `input`（37%，但属于主动自建）、`list`（关键选择语义没接）、
`theme`（滚动条/动效）**；`dock` 差的是"布局锁定/快照"这类我们明确提过需求的能力。

### 5.8 组件已有、我们却在手搓：分三类，别一刀切

**A. 可直接换，换完只有收益**

| 位置 | 现状 | 组件已有 |
|---|---|---|
| `crates/insight/src/workspace/view/mod.rs:199` | 分隔线手搓 `div` | `Separator`（同文件 `:203` 已用 `Skeleton`，切换成本近零） |
| 行级列表：`database/nav_view/rows.rs`（9 处 `cursor_pointer`）、`scratchpad/rows.rs`（4）、`workbench/panels`（3）、`content_search/view.rs`（2）、`mock/.../table_list.rs`（2），共用原语在 `workbench_shell/src/tree.rs:395-397` | 行 = `cursor_pointer + on_click`，选中/右键自己维护 | `List`/`ListItem` 自带 hover、键盘焦点、选中、`right_clicked_index`、`set_selectable`；`ListItem::new` 已在 12 个文件使用，迁移路径现成 | 
| `crates/analytics_resource/src/dialogs/pick.rs:29` | 明确"不为对话框手搓虚拟化" | **这是克制的正确决定**，不是缺陷，列在此处只为避免后续被误判 |

> 行级那条是**结构性迁移**（树形缩进 / 展开折叠要一起搬），按 crate 分批做，不是一行替换。

**B. 有真值或像素理由，暂不该换（写清楚，免得下次又被当成手搓）**

| 位置 | 为什么手搓 |
|---|---|
| `grid/header.rs:209-216` 排序图标 | 组件 `render_sort_icon` 是 12px 双 chevron；DBeaver 真值 16px 单支带杆三态（`GridColumnRenderer.java:43-50`）——**2026-12-01 已翻转**：视觉口径改为自研后「DBeaver 真值」不再是硬理由，见 §5.9 首段与 `table` 表首行（R1） |
| `grid/header.rs:232-233` 16px 图标槽 | `Button` 自带 padding/焦点线会把 16px 槽撑开 |
| `grid/cell.rs:383/597/627` 单元格 | td 由 `render_td` 产出，命中与拖拽选格依赖补丁 `cell_at_point` |
| `panel/tabs.rs` TabBar 宽度 | 组件 `max_width` 字段是 `pub(super)`（`tab/tab.rs:564`、`:765`），无公开 setter → patch `set_tab_bar_max_width` 是唯一路径 |

**C. 不是手搓，是"默认态没对齐"**

| 项 | 证据 | 后果 |
|---|---|---|
| 滚动条形态 | `scrollbar_mode` / `Theme::set_scrollbar_mode` / `sync_scrollbar_appearance` / `scroll_bounce` 全 **0 次** | DBeaver 细常显滚动条没做，全吃组件默认 |
| TabBar 空白区 | `last_empty_space` **0 次** | 空白区双击/拖拽新建未做（需求本身也未定） |
| Tab 读屏 | `aria_label` **0 次** | 页签对读屏无名 |
| List 右键 | `right_clicked_index` **0 次** | 右键行定位与组件不同源 |

### 5.9 释放台账：哪些必须释放、哪些写清理由、各怎么做

> **决策变更（2026-12-01，用户明确）**：**不再以 DBeaver 像素级视觉为基准**。
> §5.8 B 类里"真值 16px 单支带杆箭头"这条理由随之失效——表格排序图标从"不该换"翻转为"可直接释放"
> （组件 0.10 本来就提供**可点击的三态排序**，见下）。
> **同日补充（视觉复核）**：翻转的是"理由"，不等于"等值替换"——组件 `render_sort_icon`（`table/state.rs:2087`）
> 给的是 12px 双 chevron 且无 `TableDelegate` 覆盖钩子，自绘是 16px 三态单支带杆（`grid/sort_icon.rs`）。
> 换 = 排序图标**形态变更**（16px 三态单支带杆 → 12px 双 chevron，尺寸与笔画都变），因此该项不是无条件 R1。
> **再一层证据（交互不同构）**：组件把排序态存在 `column.sort` 上并循环 `Default → Descending → Ascending`（`table/state.rs:1600-1620`，
> 首次点击是**降序**、清空后回落 `Default` 仍画一枚淡化双箭头），本仓排序态存在 delegate（`apply_sort`）且清空态**不画图标**、
> 循环是「未排 → 升 → 降 → 清空」。两套模型不同构：换组件槽 = 首次方向、清空语义、图标驻留行为同时变。
> 另：组件图标 `on_click`（`state.rs:2122`）未 `stop_propagation`，而列头格 `on_click` 在其祖先层（`:2162`），
> 点图标是否会连带触发「选中整列」**未实测**（自绘图标是显式 `stop_propagation` 的，`grid/header.rs:236-238`）。
>
> **结论（2026-12-01 判 R3，用户确认修订方向）**：排序图标**保留自绘**。理由不是"像 DBeaver"，而是
> 组件槽与本仓排序模型不同构（排序态归属、循环次序、清空语义、图标驻留四处都要改），换组件等于改交互而不是换容器。
> **复核触发条件**：组件把排序态交回 delegate 或暴露图标尺寸/形态定制；届时重评 R1。

四档判据，每项能力必须落进一档，档位本身就是"已处理"的证明：

| 档 | 定义 | 处理方式 |
|---|---|---|
| **R1 立即释放** | 改 1–2 处调用、无回归面 | 进当前迭代，每项配一条断言 |
| **R2 排期释放** | 结构性（跨 crate / 迁移原语 / 需序列化） | 单独任务书，按 crate 分批 |
| **R3 主动不释放** | 自建替代更合适 / 无产品场景 | 写明理由 + 复核触发条件，不进待办 |
| **R4 靠补丁** | 上游未公开（`pub(super)` 或不存在） | 记入 §8.2 补丁清单，升级时重打 |

**`table`（结果集）**

| 能力 | 档 | 做法 |
|---|---|---|
| 排序图标与点击 | **R1（新增，翻转自 §5.8 B）** | 删 `grid/header.rs` 自绘 `sort_control`，`column()` 设 `sort(ColumnSort::Default)`；组件 `render_sort_icon` 自带 `perform_sort` listener（`state.rs:2087-2123`），循环 降→升→清（`:1606-1610`），点其他列自动复位（`:1612-1620`）；我们的 `perform_sort` 已实现（`grid/table_impl.rs`）。连带退役 `grid/sort_icon.rs` 与相关断言 |
| `visible_columns_changed` | **R3** | 核销：本仓没有「按可见列准备」的数据——`row_cell_text` 全读内存（`grid/text.rs:49-71`），横向虚拟化已由组件内建（`table/state.rs:2410` 跳过不可见列）；接线只是空转 |
| `Column::max_width` | R1 | ✅ **已落地**（`4258d5ec`）：`ui::RESULT_COLUMN_MAX_WIDTH = px(600.)`，数据列与转置的字段/值两列都挂；超宽的历史落盘值在 builder 阶段被拉回（`column.rs:239-243`），拖拽与 `fit_col` 另由 `state.rs:1578` 的 `.min(max_width)` 兜住 |
| `loading` / `render_loading` | **R3** | 核销：组件语义是整表替换（`table/state.rs:3185-3189`），与「追加式分页 + 执行期保留旧结果」冲突；要表尾加载行得等上游先有「追加行」能力 |
| `cell_label` / `row_label` | R1 | ✅ **已在做**（`22f67e02` 接上无障碍的 cell_label/row_label） |
| `scrollbar_mode` / `scroll_bounce` | R1 ✅ `grid/status.rs:619` 已上链 | 口径变更为「可发现性」而非对齐 DBeaver：`.scrollbar_mode(ScrollbarMode::Always)`——组件对 data grid 的原话就是常驻滚动条让视窗外的列可见（`table/data_table.rs:180-186`），平台在 Windows 上本就落 `Always`（`theme/mod.rs:387` 的 `system_scrollbar_mode`，auto-hide=false → Always），此处显式钉住，换平台或主题开自动隐藏后仍保持；`.scroll_bounce(false)`——桌面端末尾不做 overscroll 惯性，高密度行不会因回弹位移显成「错行」。**断言缺口**：`TableOptions` 字段是 `pub(super)`（`data_table.rs:33-41`），下游读不到，headless 也无法量滚动条常驻（可视性属渲染观感），故只以源码锚点登记，未伪造断言 |
| `scrollbar_visible` / `fixed_cols_border` | R3（原 R1，按载体重判） | `scrollbar_visible` 默认 `Edges::all(true)`（`data_table.rs:52`），上链等于复述默认，无释放价值；`fixed_cols_border` 只在**存在冻结列**时才被消费（`table/state.rs:2044` 的 `fixed_cols_border.then(..)` 在冻结列渲染分支里），本仓当前 `fixed_right` 未接（R2），上链是死调用——等冻结列落地时一并接 |
| `fixed_right` | R2 | 有"操作列"再上 |
| `group_headers` / `render_group_th` / `col_span` | R3 | 结果集无分组表头场景 |
| `render_last_empty_col` / `dump_range` / `headers` | R3 | 默认实现够用；导出走自实现 TSV，口径已自有测试 |
| 网格外观三点（斑马 / 竖线 / 密度） | **R1（新增，2026-12-01）** | 做成**设置项**由用户自选，不由产品定值：`result_panel.grid_zebra` / `grid_rules` / `grid_density`（「结果集面板 › 布局」组，全部 `Immediate`）。不留补丁、不重建表格状态：组件的 `DataTable` 每帧把 options 灌进 `TableState`（`table/data_table.rs:224`），渲染处读 delegate 即生效。**竖线是本仓自绘**（`grid/cell.rs:516` 与 `grid/header.rs:387/510` 的左缘 `border_l`，组件数据列间没有这个能力），本轮只加开关、不改既有形态；出厂三项都等于引入开关前的现状 |

**结果集非表格区（弹层 / 右栏 / 状态行，2026-12-01 盘点新增）**

> 反查口径与证据见 §5.10；本节只给档位与做法。

| 能力 | 档 | 做法 |
|---|---|---|
| 六个弹层：`panel/dialog.rs` 的 SQL 预览(:25) / 跳转到列(:152) / 取全部确认(:286) / 自动刷新配置(:435) / 复制列名选项(:665) / 筛选设置(:877) | **R2** | 现状是自绘浮层（六处同款 `.absolute().inset_0()` 遮罩 + 手写卡片；已迁 5 层后剩 `:29` 一处 = SQL 预览）。容器语义（模态层级 / 焦点陷阱 / ESC / 背板关闭）应由 `WindowExt::open_dialog`（`window_ext.rs:75`，`impl WindowExt for Window :176`）与 `Dialog`（`dialog/dialog.rs:314`）管，视觉仍自研。工作量集中在焦点链与逐层退出顺序，需独立任务书；迁移时删掉 `dialog.rs:38` 已过期的「kit Div 无 on_click」注释。**任务书已出**：`docs/architecture/editor/result-panel-overlay-dialogs-taskbook.md`（含现状取证、5 条待拍板交互决策、8 刀迁移顺序）。**进度 6/6**：① 取全部确认已迁 `Dialog`（`open_fetch_all_confirm_dialog`），标志由 `on_close` 回收、`ESC` 让路给层（`has_active_dialog`），测试补 `has_active_dialog` 断言；② 自动刷新配置已迁 `Dialog`（`open_auto_refresh_config_dialog`，保原宽 420px、`overlay_closable(false)`），输入框实体在开层前建好、开层后交焦点（用例已钉 `Focusable::focus_handle().is_focused`），勾选「点即写」的口径不变；③ 跳转到列已迁 `Dialog`（`open_goto_column_dialog`，保原宽 384px），错误行随 builder 每帧读实时态，关闭路径统一把焦点还回网格（`✕` 走 `on_close` 也回）。三刀均 `cargo check` + 单测 543 全绿。④ 复制列名选项已迁 `Dialog`（`open_copy_names_options_dialog`，保原宽 420px、`overlay_closable(false)`）：`copy_names_dialog` 缓存仍是唯一真值，只做「层是否开」的投影；预览串「将复制 N 个列名（分隔符 X）」每帧读第一行输入框当前显示串重算（builder 是 `Fn`）；✕ / `ESC` 走组件 `on_close` 时 `take()` 收缓存。⑤ 筛选设置已迁 `Dialog`（`open_filter_settings_dialog`，保原宽 560px、`overlay_closable(false)`）：正文三块的 `px_3` 去掉，改吃组件 16px 内距（原 12px，避免 28px 双内距）；✕ / ESC 走组件 `on_close` 回收标志，关闭与应用两条面板出口也补了 `has_active_dialog` 守卫下的 `close_dialog`。⑥ SQL 全文本（原始 SQL / 生成 DDL 共用一层）已迁 `Dialog`（`open_sql_preview_dialog`，保原宽 680px → `ui::RESULT_SQL_DIALOG_WIDTH`、`overlay_closable(false)`）：这是六层里最后一处 `.absolute()` 遮罩，替换后 `panel/dialog.rs` 的 `.absolute()` 计数归零、`div()` 73 → 70；只读 `Textarea` 仍 `h(px(360.))`，超长由层的正文区滚动；来源行（血缘 · 连接）随标题下行排布，选择器仍叫 `editor-result-sql-dialog-lineage`，原遮罩选择器 `editor-result-sql-dialog` 由正文卡片 `-card` + `has_active_dialog` 承接。⑦ 收口（刀 8）：六层的自绘壳已随各刀逐个删净（收口实测 `panel/dialog.rs` 的 `.absolute()` 与 `inset_0()` 均为 0，全 crate 只剩三处正当用途：单元格编辑层 / 焦点列框 / 列头查找条），删掉只为卡片宽服务的 `ui::RESULT_FETCH_ALL_CONFIRM_WIDTH`（刀 1 后已无引用），模块文档改为「六层全部窗口级 `Dialog`」。**任务书 8 刀全部完成** |
| 筛选历史浮层（`panel/render.rs:1837` `render_filter_history_table`） | **R3** | **2026-12-01 判 R3（用户确认修订方向）**：组件侧没有等值通道——`PopupMenu::new` 是 `pub(crate)`（`menu/popup_menu.rs:346`），外部只能 `PopupMenu::build(..)` 拿 `Entity`（`:372`）后自渲染；宿主现为 `Popover::new(..)`（`render.rs:542-559`，锚 `TopLeft` + `offset 2px` + `on_open_change`），把菜单塞进 popover 会出现「菜单壳（bg/border/阴影/内距）+ popover 壳」双层，且菜单行高 ≈28px（现 20px）、菜单项 label 是 `SharedString`（等宽字体与 `text_ellipsis` 都给不了）。该层是「多条历史口径的单行表格」（要等宽展示 SQL 片段 + 截断），与菜单项语义不同构。**复核触发条件**：组件提供可自定义字体/行高的列表型菜单项，或 `Popover` 内容可换 `list::List` 且行高可控——届时重评 |
| 右栏键值行 `kv_row`（`panel/tabs.rs:1886`） | **R3** | **2026-12-01 判 R3（用户确认修订方向）**：`DescriptionList` 默认是表单式属性表——`bordered=true`（label 列 `border_e` + `bg(description_list_label)`、行间 `border_b_1`）、`label_width=120px`、label **硬编码 `text_sm`（14px）**、值 `flex_1 + overflow_hidden` 且**无 `text_ellipsis`**；`bordered(false)` 时 `padding=0`、行距 = `base_gap`（Small/XSmall **2px**）。现 `kv_row` 是 `h_flex` + `px_2` + `h_5(20px)` + `text_xs(12px)` + 值 `text_ellipsis`，右栏是长列表、靠 20px 定行高维持密度。换组件要改字号/定行高/行距/内距/label 取色/值省略号六项，等于换一种信息密度。**复核触发条件**：组件暴露 label 字号与行高，或右栏改为表单式呈现 |
| 空态三处：`render_empty`（`grid/table_impl.rs:373-387`）、`sidebar_empty` / `sidebar_empty_lines`（`panel/tabs.rs:1762/1769`） | **R1 ✅ 已落地 `db285062`** | 居中灰字 → `Empty`（`empty.rs:14`，Header/Media/Title/Description/Content 五槽）。文案与居中语义保留，只换骨架。做法：`Empty::new().p_0().border_0().text_xs().text_color(muted)`（表格空表）、`.min_h_0().p_0().px_2().gap_1()`（右栏页内）——组件默认是「虚线框 + `p_6` + `gap_4` + foreground」的页面级空态，逐项归零回原像素；右栏补 `min_h_0`（组件根只有 `min_w_0`）。圆角保持默认：无边框无底色时不上色 |
| 状态行分隔线（`grid/status.rs:715`） | **R1 ✅ 已落地 `e16fcfb3`** | `div().w_px().h_3().bg(border)` 自画 1px → `Separator`（本仓 `panel/dialog.rs:12` 已在别处 import）。做法：`div().h_3().flex_none().child(Separator::vertical().w(HAIRLINE).h_full())`——`Separator` 内部线是 `.absolute()`，必须由外层壳给尺寸，写法对齐 `panel/render.rs:792` 既有先例 |
| 行号槽（`grid/cell.rs:291-412`） | **R3** | 自绘整块（底色 / 加粗 / 三角 / 缩进 / 右键记录 / 调试选择器）；组件的 `row_header(true)`（`state.rs:483`）给不了选中染色与展开三角，自研视觉下继续自绘 |
| 状态行外壳（`grid/status.rs:643-917`） | **R3** | 组件 `StatusBar`（`status_bar.rs:33`）只是三段文本容器，换等于重写布局；段内控件（`Button` / `Input` / 选中统计）本仓已用成品 |
| 翻页四钮 + 段大小框（`grid/status.rs:775-891`） | **R3** | 组件 `Pagination`（`pagination.rs:42`）是页码 + 每页条数形态，与「首页/上页/下页/末页 + 段大小」不同构 |
| 列类型徽标（表头 `show_type_badge`） | **R3** | `Badge`（`badge.rs:32`）/`Tag`（`tag.rs:124`）是 pill 形态，塞不进 12px 表头槽；自研视觉下徽标走字号/字色表达 |
| 统计页 / 分组页结果表（`panel/tabs.rs:785/1276`） | **R3** | 右栏小面板内嵌 `Table` 会引入第二套虚拟化与选择态，收益不抵成本 |
| 执行中 / 导出进度（`Spinner` / `Skeleton` / `Shimmer` / `Progress`） | **R3** | 目前只有状态行文字与 `loading_more` / `committing` 字段；`loading` 已核销（`table` 表），接 spinner 无独立承载位，等右栏有长任务面板再评估 |
| 即时反馈（`WindowExt::push_notification`，`window_ext.rs:118/218`） | **R2** | 导出完成 / 复制成功现在只在状态行改字；通知层属宿主级统一，等通知中心收口时一起接，不在本模块单独开 |

**`list`（列表/树）**

| 能力 | 档 | 做法 |
|---|---|---|
| 行选中/右键/搜索 | **R2** | `workbench_shell/src/tree.rs`（398 行原语）改 `ListItem`；`set_selectable`、`right_clicked_index`、`set_searchable` 替代自管。影响 `database/nav_view/rows.rs`(3551)、`scratchpad/rows.rs`(1022) 等约 20 处行级命中 |
| `ListEvent` / `on_mouse_enter` | R3 | 自管等价，无收益 |

**`theme`**：`set_scrollbar_mode` + `sync_scrollbar_appearance` **R1**（启动一次）；`MotionTokens`/`with_motion` **R2**（动效统一）；`ResizableTheme`/`ScrollbarTheme` **R3**。

**`dock`**：`dock_locked` **R1**（布局锁定一键，正是我们提过的需求）；`DockAreaState` 快照/恢复 **R2**（需序列化 + 兼容校验）；`TabGroupRenderer`/`PanelBuilder` **R3**。

**`tab`**：`aria_label` **R1**（逐页签加，读屏）；`last_empty_space` **R3/待产品**（空白区双击新建尚未定需求）。

**`dialog`**：`close_on_escape` / `close_on_backdrop_press` **R1**（先核对我们现有 Esc/背板关闭是否为自实现，是则换）；`entrance` **R3**；`DialogFooterButton`/`DialogClose` **R3**（footer 已统一在 `workbench/src/components/dialog_helpers.rs`）。

**`tooltip`**：`show_delay`/`grace_period` **R1**（全局统一提示延迟）；`key_binding` **R2**（菜单项显示快捷键）。

**`popover`**：`set_open`/`toggle_open`/`set_on_open_change` **R2**（受控开合，涉及结果集浮层表）。

**`select`**：`highlight_matches` / `accessibility_value` **R1**（搜索命中高亮 + 读屏值）。

**`setting`**：**行框架全释放、控件层主动自建**（2026-12-01 对 `vendor/gpui-component/src/setting/` 实测）。126 个登记项（Bool 45 / Enum 41 / Number 22 / Text 9 / BoolPair 2 / Composite 7）里的 117 个标量行都走 `SettingItem::new(title, SettingField::<SharedString>::render(..))`——行框架、label、`description`、`keywords`、`disabled`、横向 `max_w_3_5` 与 dirty 判定全由组件给（`item.rs:253` 的 `Item` 分支），只有 `#field` 槽里的控件本体是自拼（`crates/settings/src/fields.rs::render_control`）。这是**主动不释放**而不是漏接：Enum/Number 走 `TabBar::segmented` 的预设档位，是对齐 DBeaver 交互的产品选择（`registry/mod.rs` 的 `SettingKind::Enum` 注释明确「当前页面一律用分段控件」）。
- `number_input` **R2（候选）**——自动刷新间隔现在用普通输入框 + 解析兜底（`result_panel/src/auto_refresh.rs:143` 注释），组件数值输入能从根上消掉那段兜底；页面里的 Number 项保持预设档位，不换。
- `SettingItem::layout` **R1 已释放**（`15e63b1f`）：9 个 `SettingKind::Text`（折叠关键字、忽略标记、页签 id 列表、上次新建路径）改竖排；竖排输入框用 `flex_1` 而非原生 `w_full`——同行右侧还有恢复默认按钮，`w_full` 会把按钮挤出。
- a11y **R1 已释放**（`f587c26c`）：自拼控件此前漏了读屏名（原生 `BoolField` 用 `accessibility_label`、`StringField` 用 `aria_label`），45 个开关 + 9 个文本框已补；分段控件**不用补**——`Tab::aria_label` 缺省回落到 `label`（`tab/tab.rs:660`），段名即读屏名。
- `resettable` **R2**（页级重置开关；17 页都有可重置项，暂无整页豁免需求）。
- `SettingGroup::variant` **R3**：页面级已统一 `GroupBoxVariant::Outline`（`skeleton.rs:39`），组级差异没有产品需求（「操作」组靠自带按钮行区分）。
- `SettingGroup::footer` **R3**：组尾统一说明现由每项 hint 的 `HoverCard` 承担，再加 footer 是同一信息两处。
- `SettingPage::default_open` **R3**：侧栏页节点的展开由点击驱动（`settings.rs:178-179` 的 `click_to_open` / `click_to_toggle`），组节点恒展开，无默认折叠态需求。
- `SettingPage::resettable(false)` **R3**：页头 reset 只在有 dirty 项时出现（`page.rs:282` 的 `is_resettable`），不会误伤动作行与预览卡。
- `SettingPage::icon` **R2**：17 页只有 3 页有图标，一致性待补（纯视觉）。
- `header_style` / `sidebar_style` / `sidebar_size_range` / `pages()` **R3**：侧栏固定 200px、页头留默认内距，无定制需求。

**`highlighter`（编辑器着色，2026-12-01 刀 1 起）**

> §5.12 回答"这 5051 行是什么、该释放哪一段"；这里落档位。

| 能力 | 档 | 做法 |
|---|---|---|
| `tree-sitter` / `tree-sitter-python` / `tree-sitter-sql` feature | **R1 ✅ 已落地（刀 1）** | 根 `Cargo.toml` 的 `gpui-kit` features 加三项，**不碰** `tree-sitter-languages` 全家桶（30+ grammar 全编）。`wasm_stub` 不再编。断言：`crates/editor/ui/tests/ts_highlight.rs::python_source_is_highlighted`（真拿到 keyword/function 词汇名，不是 inert 空跑） |
| 非 SQL 着色适配器（`crates/editor/ui/src/body/ts_highlight.rs`） | **R2 ✅ 已落地（刀 1）** | 上游 `TreeSitterInputHighlighter` 与 `input_highlighter_factory()` 均 `pub(crate)`（`highlighter/mod.rs:14`）；自建薄适配器只吃 `SyntaxHighlighter` 的 `new` / `update` / `styles` 三个公开口。**复核触发**：上游公开 factory 即改为直接用。**1.1.0 追加（2026-12-27）**：`update` 的返回值语义是「注入层是否在**剩余**预算内完成」，`剩余 = timeout − 主树耗时`；1.1.0 起 markdown 走 block + `markdown_inline` 注入双树，2 ms 总预算下剩余趋零 → 注入层必然超时，行内强调 / 行内代码永远不亮（该路径返回 `false`，还把空树写回 `self.tree`，下一帧不会重试）；上游的后台回填链 `injection_parse_data` / `apply_background_tree` 仍是 `pub(crate)`，外部够不到。适配器改为「**还没有树时**给 8 ms、拿到树之后回到 2 ms」（实测 markdown 首帧 2.7–2.9 ms），断言仍是 `ts_highlight.rs::rust_and_markdown_sources_are_highlighted` |
| 样式"完整覆盖"收口（`fill_runs`） | **R2 ✅ 已落地（刀 1）** | 上游 `unique_styles` 裁重叠但不保证两头贴边，内核契约要求完整覆盖；ui 侧统一补 `HighlightStyle::default()`。断言：`fill_runs_pads_gaps_and_keeps_styles` / `fill_runs_drops_overlap` |
| 后台异步 parse（150 ms debounce） | **R2（未释放）** | 依赖 `parse_input_bytes` / `apply_background_tree` / `compute_injection_layers`（全 `pub(crate)`）；现状退成限时同步 parse（**首帧 8 ms / 拿到树之后 2 ms**，见上一行 1.1.0 追加），超时保留旧树（着色停在上次成功结果）。**复核触发**：上游公开增量 / 后台口 |
| tree-sitter 折叠（`extract_fold_ranges`） | **R2（未释放）** | `extract_fold_ranges` / `_in_range` 是 `pub(crate)`；折叠仍走 model 层 `fold::ranges`（纯文本启发）。**复核触发**：上游公开即释放 |
| SQL 交给 tree-sitter | **R3** | 用户拍板"SQL 是核心模块"：SQL 走自研词法器，`tree-sitter-sql` 只做 >1 MB 兜底（词法对超阈值文本返回空 = 整篇不上色）。**复核触发**：词法在方言书写差异上被 `tree-sitter-sequel` 反超 |

**`resizable`**：`reset_panel` / `ResizableState` **R2**（布局重置）；`with_appearance` **R3**。

**`accordion`**：`keep_mounted` **R1**（收起不再卸载重建）。

**`alert`**：**R3 主动不释放**（2026-12-01 实测 `vendor/gpui-component/src/alert.rs`）。`Alert` 只有 `icon` / `title` / `message` / `on_close` 四个槽、**无子元素槽**，且强制 `w_full()` + 固定内距（Small 档 12/8px）+ 整块 `AlertVariant::fg` 语义色文字（`Error → theme.danger`）。本仓两处候选都因此不成立：
- `connection_dialog` 结果行（`result_row.rs`）要「摘要 + 可展开详情（滚动）+ 详情/复制两个按钮」，Alert 装不下复合结构；整块语义色文字还会推翻「语义色只留图标、正文走 foreground」的既有修复（暗色 danger 压灰面 3.06:1）。
- 网络页断链卡（`network_tab.rs`）是横向通路行内的紧凑节点（`text_xs` 两行、随链路排布），`w_full()` 与 12/8px 内距会把通路线撑开、破坏行高断言。
**复核触发条件**：上游给 `Alert` 加子元素槽或可定制内距/宽度（0.11 / 0.12 公开面未见）。


**`notification`**：`NotificationSettings`（系统/应用内开关）**R3/待产品**——系统通知是产品决策，不是能力缺口。

**`button` / `menu`**：`ButtonGroup`/`ToggleGroup` **R3**（无分段控件场景）；`ContextMenuState`/`menu_element*` **R3**（`PopupMenuItem` 等价）。

**`input`（489 项里未接的 307）**：全部 **R3**——`body/completion.rs`（187 行）等为自建替代，弃用等于重做 LSP UI。
**复核触发条件**：上游若把补全/悬停做成可接线的 delegate（0.12 的公开面差异里未见），再重新评估。

**`scroll`**：`scroll_bounce` **R1**（一行）。

**汇总：R1 是可一次性打包的调用点级改动**（table / theme / dock / tab / dialog / tooltip / accordion / scroll 各段之和，
已完成 3 项：`cell_label`/`row_label`、`Column::max_width`；核销转 R3 2 项：`visible_columns_changed`、`loading`/`render_loading`），
全部是调用点级改动，无结构性风险；R2 四项（list 迁移 / popover 受控 / dock 快照 / **结果集六个弹层迁 `open_dialog`**）需要独立任务书；R3 已写明理由，不再讨论。

**2026-12-01 盘点新增**（§5.10，结果集模块）：R1 五项里**已落地 2 项**——三处空态（`db285062`，`Empty`）、状态行分隔线（`e16fcfb3`，`Separator`）；
另 3 项（排序图标 / 筛选历史浮层 / `kv_row`）经复核判**R3 保留自绘**——组件形态与自研视觉不等值、且排序图标一项连交互模型都不同构（见各行理由与复核触发条件）。
R2 两项（六个弹层迁 `open_dialog`——**已收口（6/6 迁完 + 收口刀）**、即时反馈接 `push_notification`）、R3 六项（行号槽 / 状态行外壳 / 翻页 / 表头徽标 / 统计与分组结果表 / 执行中进度）。

**自建 crate 登记：`rds-toolbar-layout` / `rds-toolbar-ui`（2026-12-08，「工具栏自定义统一」刀 5）**

按 AGENTS.md「第一铁律」第 3 步（确需自建必须在 §5.9 登记档位与理由）。两项均已过三步自查，结论是**能力缺口**而非漏接：

| 自建项 | 档 | 三步自查结果（证据） | 理由与复核触发 |
|---|---|---|---|
| `rds-toolbar-layout`（`crates/toolbar-layout`，纯模型：显隐 / 顺序 / 分槽 / 折叠 / 分隔符 / 编码） | **R3 主动自建** | ① `vendor/gpui-component/src/toolbar.rs` **存在**；`rg "pub fn "` 只有 `new` / `disabled` / `child` / `children` / `content` / `contents`（`Toolbar`）与 `new` / `label` / `child` / `children` / `content`（`ToolbarGroup`）；② `rg -n "toolbar" crates/` 无任何布局模型 | 组件只负责「把子元素摆成一行」，**没有**显隐、排序、跨槽、折叠、持久化中的任何一项，也没有可注入的 delegate/provider 扩展点。工具栏的"哪些按钮、什么顺序、在哪一槽、用户改过没有"是**数据模型**，放在 UI crate 里会迫使非 UI 层（设置校验、迁移单测）依赖 gpui-kit。**复核触发**：上游为 `Toolbar` 引入布局/持久化扩展点（delegate 或 state 快照）时重评 R1 |
| `rds-toolbar-ui`（`crates/toolbar-ui`，通用自定义面板：行投影 + Popover 装配） | **R3 主动自建** | ① 组件里的 `Popover` / `Switch` / `Toggle` / `Button` / `Separator` **全部用上**，没有手搓控件；② 组件无"自定义面板"这类复合件；③ 本仓无同类复合件（编辑器与草稿箱两处各写一份是实现重复，抽取正是为了消除它） | 自建部分只有**装配逻辑**（`Row` 投影、`ToolbarOp` 分发、id 前缀约定），视觉与交互全部来自组件。抽成独立 crate 的理由是编辑器（单槽）与草稿箱（双槽）共用同一套面板，避免第三处工具栏再抄一遍。**复核触发**：组件出现「列表项自定义/可重排」类官方复合件时，把行投影换过去 |

两项都**不含**自绘图标、自绘开关、自绘弹层——即 §5.9 判 R3 时最容易被质疑的"手搓"面为零。

**"完全释放"的定义（治理口径）**：不是"每项都用上"，而是**台账里每一项都有档位与书面理由**，且：
1. 每次代际升级前重跑 `.rds/tmp/comp_audit.py`，与台账 diff，新增/消失的符号必须归入某一档；
2. R4 项随 §8.2 补丁清单联动，补丁能退役时台账同步销号；
3. R1 每项验收 = 一条断言或快照；R2 验收 = 任务书里的验收条件；
4. 本文档只在一处维护（当前多分支有副本，合并到 `main` 时以最新一份为准）。

### 5.10 结果集模块组件覆盖盘点（2026-12-01）

> 口径：`crates/result_panel/src` 共 49 个 `.rs`（`panel/tests.rs` 与 `grid/tests.rs` 两个测试文件不计），逐文件核对
> `gpui_kit::component::*` 实际引用（16 个模块：alert / button / checkbox / date_picker / input / list / menu /
> popover / resizable / scroll / separator / tab / table / toolbar / tooltip / tree）、
> `div()` 手搓密度、`table/delegate.rs` 的 25 个 trait 方法实现（18 个）、vendor 公开面零引用模块。
> 反查得到的每一项都已落档位，见 §5.9「结果集非表格区」段与 `table` 段。

**表一：模块内没用 gpui-kit、自建的（正查）**

| 位置 | 现状 | `div()` 计数 | 档 |
|---|---|---|---|
| `panel/dialog.rs` 六个弹层 | 自绘遮罩 + 手写卡片（`.absolute()` **0 处**，`div()` 85 → 83 → 80 → 78 → 75 → 73 → **70**） | 70（刀 7 后实测） | R2，**6/6 已落地**：取全部确认（§4.1）、自动刷新配置（§4.2）、跳转到列（§4.3）、复制列名选项（§4.4）、筛选设置（§4.5）、SQL 全文本（§4.6）→ `Dialog` |
| `panel/render.rs:1837` 筛选历史浮层 | 自绘列表 + 手写行 hover/选中 | 36（整文件） | R3（不等值，理由见 §5.9） |
| `panel/tabs.rs:1886` `kv_row` | 手写两列键值行 | 50（整文件，含右栏各页） | R3（不等值，理由见 §5.9） |
| `grid/table_impl.rs:373-387` `render_empty` + `panel/tabs.rs:1762/1769` 两处空态 | 居中灰字 | 3 / 50 | R1 ✅ `db285062` |
| `grid/status.rs:715` 状态行分隔线 | `div().w_px().h_3()` 自画 1px | 17（整文件） | R1 ✅ `e16fcfb3` |
| `grid/header.rs:217-248` 排序图标 | 自绘三态 16px SVG（`grid/sort_icon.rs`），`Column::sort` 传 `None` 关组件槽（`table_impl.rs:362-367`） | 14（整文件） | R3（交互不同构，理由见 §5.9 `table` 段首注） |
| `grid/status.rs:643-917` 状态行外壳 / `:775-891` 翻页 / 表头徽标 / `panel/tabs.rs:785/1276` 统计与分组结果表 | 自绘布局与四钮翻页 | — | R3（理由见 §5.9） |

> **落地节奏（2026-12-01）**：`table` 段的 builder 两条（`scrollbar_mode` + `scroll_bounce`）已上链 `grid/status.rs:619`（当轮最后一刀）。
> 表一里三行已落地——状态行分隔线（`e16fcfb3`）、三处空态（`db285062`，用 `Empty` 后归零虚线框/内距，保留原字号与灰字）、六个弹层里的**前 4 层**（取全部确认、自动刷新配置、跳转到列、复制列名选项 → 窗口级 `Dialog`）。另三行（筛选历史浮层、`kv_row`、排序图标）动手前做了组件默认视觉复核，结论是**与自研视觉不等值**、排序图标连交互模型都不同构（证据见 §5.9 对应条目），已判 **R3 保留自绘**并写明复核触发条件：不做「换了再说」的折中。
> 已迁五层的同类视觉缺口（遮罩不压暗 / 内距 16px / 纵向偏上 10% / 组件自带 ✕）不是漏做：`DialogProps::overlay_visible` 是 `pub(crate)` 且无公开 setter（`dialog/dialog.rs:749-751`），要压暗得给 vendor 开口子，已登记为 R2 待办，不擅自改 vendor；宽度一律保原值（448 / 420 / 384 / 420 / 560px），不吃组件默认。
> 刀 4 另发现**跳转到列的键位入口断链**（`GotoColumn` action 有绑定无处理器，`open_goto_column` 除用例 0 调用点）：属行为缺口，已记入任务书 §4.3 尾注与 `result-panel.md` §9.58.9，未擅自接线。
> 刀 5（复制列名选项）有一处与前几刀不同的口径：页脚**没有**用 `DialogFooter`——左侧要放「将复制 N 个列名（分隔符 X）」预览串，而 `DialogFooter` 是 `justify_flex_end()` 纯右对齐（`dialog/footer.rs`），故页脚自排 `h_flex().justify_between()` 挂在正文末尾；预览串每帧按第一行输入框当前显示串重算，不另设事件。详情见任务书 §4.4。
> 刀 7（SQL 全文本）多处理了一处：原卡片是「标题 + 来源行」两行，而组件 `.title(elem)` 会被塞进 `DialogTitle::new()`
> （容器 `text_base().font_semibold()`），故标题元素传 `v_flex()`：首行 `text_sm()`、次行来源 `text_xs()` 灰字省略。
> 另有一处选择器改名（遮罩 `-sql-dialog` → 正文卡片 `-sql-dialog-card`，语义等价）。详情见 §4.6。
>
> 刀 6（筛选设置）多处理了一处：组件内容区自带 16px 内距，原卡片边缘 12px，正文若保留自己的 `px_3` 会叠成 28px，故去掉正文三块的横向内距（垂直保留），统一吃 16px——差 4px，记入任务书 §3.1 视觉缺口表。详情见 §4.5。

**表二：组件有、模块内没接（反查）**

| 组件 / 能力 | 公开面锚点 | 模块内引用 | 对应自建物或现状 | 档 |
|---|---|---|---|---|
| `Dialog` / `WindowExt::open_dialog` / `Root::open_sheet_at` | `dialog/dialog.rs:314`、`window_ext.rs:75`+`:176`、`root.rs:525` | 6（`panel/dialog.rs` 刀 1 / 3 / 4 / 5 / 6 / 7） | 六个自绘弹层（已全部迁完，面板内 0 挂载点） | R2，**6/6 已落地** |
| `PopupMenu`（列表型菜单） | `menu/` | 已用（12 个文件） | 仅筛选历史浮层例外（`new` 为 `pub(crate)`，只能 `build` 出 `Entity`；菜单壳与 popover 壳叠加、行高/字体不可定制） | R3（不等值） |
| `DescriptionList` | `description_list.rs:11` | 0 | `kv_row`（组件默认 14px label / 2px 行距 / 无 ellipsis，与现 12px 定行高不等值） | R3（不等值） |
| `Empty` | `empty.rs:14` | 2 个调用点（`table_impl.rs` 空表 + `tabs.rs::sidebar_empty_lines`；`sidebar_empty` 单行版委托它） | 三处空态 | R1 ✅ `db285062` |
| `Separator` | `separator.rs` | 4 个文件（含状态行） | 状态行分隔线 | R1 ✅ `e16fcfb3` |
| `StatusBar` / `Pagination` / `Badge` / `Tag` | `status_bar.rs:33` / `pagination.rs:42` / `badge.rs:32` / `tag.rs:124` | 0 | 状态行外壳 / 翻页 / 表头徽标 | R3 |
| `Spinner` / `Skeleton` / `Shimmer` / `Progress` | `spinner.rs` / `skeleton.rs` / `shimmer.rs` / `progress.rs` | 0 | 只有状态行文字 + `loading_more` / `committing` 字段 | R3 |
| `Notification`（`push_notification`） | `window_ext.rs:118`+`:218` | 0 | 导出完成 / 复制成功只改状态行文字 | R2 |
| `HoverCard` / `Kbd` / `Radio` / `Switch` / `Select` / `Combobox` / `ColorPicker` / `SearchableList` / `GroupBox` / `Accordion` / `Sidebar` / `Inspector` | 各模块根 | 0 | **无模块内场景**：自定义颜色入口在设置页、分组折叠不在结果集、无单选/开关需求 | 不出档 |
| `table` 钩子 7 个：`group_headers` / `render_group_th` / `render_last_empty_col` / `load_more_threshold` / `loading` / `render_loading` / `visible_columns_changed` | `table/delegate.rs` | 18/25 实现 | 见 `table` 段 | R1/R3 |
| `table` builder 4 个：`scrollbar_mode` / `scrollbar_visible` / `scroll_bounce` / `fixed_cols_border`；API 3 个：`clear_selection` / `headers` / `dump_range`；`Column::fixed_right` | `data_table.rs:185/171/137/165`、`state.rs:732/752/780`、`column.rs:179` | 2（`grid/status.rs:619` 的 `scrollbar_mode` + `scroll_bounce`） | 见 `table` 段 | `scrollbar_mode`/`scroll_bounce` **R1 ✅**；`scrollbar_visible`/`fixed_cols_border` R3（复述默认 / 无冻结列载体）；`clear_selection`/`headers`/`dump_range` R3；`fixed_right` R2 |

**表三：已经是组件、别再当手搓（防误判）**

| 位置 | 用的组件 |
|---|---|
| `sets.rs:302` 结果集标签条、`panel/sidebars.rs:578` 右栏页签、`panel/dialog.rs:945` 设置页签 | `TabBar` |
| `panel/sidebars.rs:18/775` 右栏拖拽 | `resizable::resize_handle`（`HandleEdge::Leading`） |
| `column_browser.rs:38` 列浏览器 | `List` / `ListState` / `ListDelegate` |
| `panel/tabs.rs:494` JSON 树 | `component::tree::tree` |
| `grid/status.rs:347` 上方工具栏 | `toolbar::Toolbar` |
| 右键菜单、列头菜单、筛选设置菜单 | `PopupMenu` / `ContextMenuExt` |
| 按钮 / 输入 / 多行文本 / 勾选 / 日期 / 提示卡 | `Button` / `Input` / `Textarea` / `Checkbox` / `DatePicker` / `Alert` |
| `render_th` / `render_td` / `render_tr` / `render_header` / `render_empty` | 组件的 delegate 扩展点 —— 在这里自绘是**正常用法**，不是绕开 |

一句话：模块内真正的「绕开」只有 6 项（六个弹层、筛选历史浮层、`kv_row`、三处空态、状态行分隔线、排序图标），其余自绘都发生在组件给的 hook 里。这 6 项里**三处空态与状态行分隔线已于 2026-12-01 收口**（`db285062` / `e16fcfb3`），**六个弹层已全部收口**（取全部确认 / 自动刷新配置 / 跳转到列 / 复制列名选项 / 筛选设置 / SQL 全文本），余下按 §5.9 各自档位推进（只剩收口刀）。

### 5.11 第一铁律落地：未触达组件全清单（防再造）

> **铁律（2026-12-01 定，已写入 `AGENTS.md`）**：能用原生能力就直接用原生能力。自建 UI 前必须查
> `vendor/gpui-component` 公开面；确需自建要在 §5.9 台账登记档位与理由，未登记的"手搓"视为违规。

写完 §5.7–§5.9 后又补了一轮**反向扫描**：把 vendor 里的组件模块与我们 `crates/` 的引用面对撞，
找出"组件存在但我们从没碰过"的模块——这类才是"再造"的真正温床。

**A. 真·从未触达，而我们有自建**

| 组件 | 原生体量 | 我们的自建 | 判定 |
|---|---|---|---|
| `command`（命令面板） | 123 KB（`state.rs` 103 KB）；`Command`/`CommandState`/`CommandItem`/`CommandGroup`，自带 `filterable`、`highlight_matches`、`keywords`、`empty`、`footer`、`is_loading` | `crates/workbench/src/quick_open/` 22 个文件 **160 KB**（`palette.rs` 16 KB、`host.rs` 12 KB、`groups.rs` 13+9 KB、`scoring.rs`、`sources.rs`…） | **R3 暂不换**：自建带产品态（对象源 / SQL 源 / 文件 / goto / 自有评分），换壳要重接全部源。复核条件：新增第 3 个 palette 入口时先试组件壳 |
| `highlighter`（tree-sitter 高亮） | 5051 行总账，但按 feature 三分，本仓实际只编译 501 行 stub（详见 §5.12） | `crates/editor/ui/src/body/highlight.rs` 的 `LexHighlighter` **545 行** | **判定已修正 → 见 §5.12**：这不是两套实现二选一，我们的 `LexHighlighter` 就是组件 `InputHighlighter` 接缝上的实现；剩余待释放的是「语法上下文 + SQL 编辑规则」两段 |

**B. 真·从未触达、也没有自建（能力空档，不是再造）**

`kbd`（快捷键徽标 342 行）、`pagination`（页码导航 289 行）、`stepper`（步骤条 568 行）、
`breadcrumb`（185 行，我们只有 `breadcrumb: Option<String>` 字段，没有 UI 组件）、`slider`（438）、
`color_picker`（853）、`native_menu`（Windows 原生菜单 1386）、`inspector`（689，开发调试用）、
`shimmer`（658，`Skeleton` 内部已用）、`marker`（536，是否被 list/table 内部引用待核实）、
`time`（1543，`date_picker` 可能内部依赖，待核实）。

对数据库 IDE 有实际意义的只有三项：**`kbd`（快捷键提示）**、**`breadcrumb`（路径面包屑）**、**`pagination`（按页取数）**，
体量都在 400 行以内，接入成本低。

**C. 自动化扫成"未导入"但其实在用的（假阴性，必须纠正）**

| 模块 | 实际入口 | 证据 |
|---|---|---|
| `sheet` | `WindowExt::open_sheet` | 18 处（`workbench/src/components/*`） |
| `dialog` | `WindowExt::open_dialog` / `close_dialog` | 多处 |
| `notification` | `Root::push_notification` | 9 处引用 |
| `title_bar` / `theme` / `icon` / `root` / `sizing` | 类型经 `component::` 重导出 | `TitleBar` / `Theme` / `Icon` / `Root` / `Size` |

> **审计口径修正**：`.rds/tmp/comp_modules.py` 只匹配 `component::<模块>` 路径，会漏掉**扩展 trait**
> （`WindowExt` / `Root`）和**重导出类型**——本次 43 个"未导入"里有 8 个属于此类。下次审计要加
> `WindowExt::` / `Root::` 调用名匹配，否则会把"在用"误报成"未用"。

**净结论**：仓库里真正的"再造"只有一处（命令面板 160 KB）；`LexHighlighter` 经 §5.12 复核属**组件接缝上的
合法实现**，不算再造。其余未触达模块中，值得接的只有 `kbd`/`breadcrumb`/`pagination` 三项空档。

### 5.12 `highlighter` 深挖：5051 行是什么、我们该释放哪一段

用户要求"释放 highlighter 组件、最好把自建补丁进去"。实测后**框架需要修正**：我们从未绕开组件，
`LexHighlighter` 就是组件 `InputHighlighter` 接缝上的实现。证据链如下。

**① 5051 行按 feature 三分（刀 1 起树栈参与编译）**

| 文件 | 行数 | 编译条件 | 本仓是否编译 |
|---|---|---|---|
| `highlighter.rs` | 1765 | `feature = "tree-sitter"` | **✓（2026-12-01 刀 1 起）** |
| `languages.rs` | 686 | 同上 | **✓（同上）** |
| `registry.rs` | 753 | 同上 | **✓（同上）** |
| `input_adapter.rs` | 241 | 同上 | **✓（同上；类型与 factory 均 `pub(crate)`，外部不可直接用）** |
| `syntect_backend.rs` | 545 | `syntect` 且非 `tree-sitter` | ✗ |
| `wasm_stub.rs` | 501 | 两者皆无 | ✗（刀 1 后不再编译） |
| `mod.rs` / `language_name.rs` / `diagnostic_styles.rs` | 41 / 36 / 30 | 总是 | ✓ |

> 以上是**刀 1 之前**的实测（`Cargo.toml:130` 只开 `features = ["gpui-fast"]`，`Cargo.lock` 里 `tree-sitter*` 与 `syntect` 各 0 条）。
> **2026-12-01 刀 1 已改**：features 加 `tree-sitter-python` + `tree-sitter-sql`，树栈 4 个文件开始参与编译；
> `wasm_stub.rs` 不再编。代价与断言见 §5.12 ⑤ 与 §5.9 的 `highlighter` 段。

**② 我们用的是接缝，不是"组件外的替代品"**

- `gpui_base::input::InputHighlighter`（`input/editor/highlighting.rs:30`）：`language` / `update` /
  `update_batch`（有默认体）/ `styles` / `fold_ranges` / `fold_ranges_for_edit`（有默认体）。
  文档原话："Parser-independent syntax highlighting seam… Implementations own parsing… Base only asks for
  styled ranges and fold candidates."
- 装配点 `crates/editor/ui/src/body/mod.rs` 的 `set_highlighter_factory`：按 `HighlightPlan` 分派——`TreeSitter` 给 `TreeSitterHighlighter`（tree-sitter），其余给 `BodyHighlighter`（自研词法 + 折叠 + SQL >1 MB 降级）；
  `BodyHighlighter` = `LexHighlighter`（着色）+ `fold::ranges`（折叠）+ `TreeSitterHighlighter`（仅 SQL 超阈值兜底），把接缝合成内核只认的那一个。
- 组件自己的默认由 `ensure_highlighter_factory`（`state.rs:1239`，语义是"不覆盖宿主已装的"）在
  `input/input.rs:575` 装入 → 与我们的装配不冲突。

**③ 真正没释放的两段（都零新依赖、零补丁）**

| 段 | 现状 | 组件公开面 | 缺的后果 |
|---|---|---|---|
| 着色 `styles` | 已用 | `InputHighlighter::styles` | — |
| 折叠 `fold_ranges` | 已用（走 `fold::ranges`） | `fold_ranges` / `fold_ranges_for_edit` | 未实现 `_for_edit`，退化为全量重算 |
| **语法上下文 `SyntaxContext`** | **未接** | `SyntaxContextProvider` + `register_syntax_context_provider`（`input/mod.rs:22`，**我们自己的 patch**，见 §8.2 清单 `SyntaxContextFactory · register_syntax_context_provider`） | `context_at` 恒 `Code` → 在字符串/注释里也自动补引号（`AutoClosingPair::not_in([String, Comment])` 形同虚设） |
| **SQL 编辑规则 `LanguageConfig`** | **未接** | `set_language_config`（`input/mod.rs:57` 公开） | `sql` 落到 `ComponentLanguages::fallback`（`input/language_config.rs:38`）= `LanguageConfig::default()`：括号对 `()[]{}`、自动补 `"` `'`，SQL 里 `{}` 无意义；无 `indentation_rules`（Enter 不按括号缩进） |

补丁钩子的注释甚至点名了用途（`syntax_context.rs:40`："自定义注册优先（自研 SQL 词法判定）"）——
说明这条注入路径当初就是为本仓词法准备的，只是**app 侧从未注册**。

**④ 释放方案（app 侧接线，不动 vendor）**

关键耦合：内核查 `LanguageConfig` 和 `SyntaxContextProvider` 用的都是 **`EditorState` 的语言名**
（`state.rs:1197 set_highlighter(name)` → `language.set_name`；`language.rs:121/136` 再拿这个名字去查 provider），
**不是** `InputHighlighter::language()` 的返回值。而本仓 `crates/` 里 `set_highlighter(` / `set_language_config(` /
`register_syntax_context_provider(` **各 0 次调用** —— 语言名因此是默认空串，两项能力全部落空。
所以接线是三步，缺一步都不生效：

```rust
// 1) 建 state 时给语言名（否则下面两条查不到）
state.set_highlighter("sql", cx);

// 2) 语法上下文：自定义 provider 优先于 grammar（syntax_context.rs:41/:56）
gpui_kit::component::input::register_syntax_context_provider(
    "sql",
    Arc::new(|| Some(Rc::new(SqlSyntaxContext::default()) as Rc<dyn SyntaxContextProvider>)),
);

// 3) SQL 编辑规则（省略 indentation_rules 时走 brackets 的"结尾是否是开括号"回退，
//    不需要引入 regex）
gpui_kit::component::input::set_language_config(
    "sql",
    LanguageConfig::default()
        .brackets([BracketPair::new("(", ")")])
        .auto_closing_pairs([
            AutoClosingPair::new("'", "'").not_in([SyntaxContext::String, SyntaxContext::Comment]),
            AutoClosingPair::new("\"", "\"").not_in([SyntaxContext::String, SyntaxContext::Comment]),
        ]),
);
```

`SqlSyntaxContext::context_at(text, offset)` 复用 `editor_ui::body::plan_spans` 的区间：
offset 落在 `TokenClass::String` → `SyntaxContext::String`，`TokenClass::Comment` → `Comment`，其余 `Code`。
provider 必须无状态（`syntax_context.rs:13` 注释：`context_at` 每次对全文判定，内核按语言缓存 provider）。

**⑤ feature 已开（2026-12-01，刀 1）——原"不开"的三条理由逐条重判**

- 原理由 1（代价）：**接受**。只开 `tree-sitter-python` + `tree-sitter-sql`（各自带 `tree-sitter` 核心与
  `tree-sitter-json`），**不碰** `tree-sitter-languages` 全家桶（那会把 30+ grammar 全编进来）。
  实测 `Cargo.lock` 新增 5 个包：`tree-sitter` 0.26.13 / `tree-sitter-language` 0.1.9 /
  `tree-sitter-python` 0.23.6 / `tree-sitter-json` 0.24.8 / `tree-sitter-sequel` 0.3.13。
- 原理由 2（两套解析器并存）：**在 SQL 上成立、在非 SQL 上不成立**。SQL 仍走 `set_highlighter_factory`
  （自研词法）；非 SQL（Python 等）走 `HighlightPlan::TreeSitter` → 新适配器。两者按 `LangProfile.highlight`
  分派，**同一文档只跑一套**（`body/mod.rs` 的 factory `match`）。
- 原理由 3（唯一值得的场景是"多语言预览"）：**场景已出现**——M7 刀 1 要求"释放非 SQL 语言的着色"，
  打开 `.py` 就要上色，正是原来说的"多语言"。方言覆盖度问题仍成立（`tree-sitter-sequel` 不区分 PG/MySQL），
  所以 SQL 主路径不换，只做 >1 MB 兜底（方案 A）。

④ 的接线三步（`set_highlighter("sql")` / `register_syntax_context_provider` / `set_language_config`）**仍待做**，
与刀 1 不冲突：它们服务 SQL 的语法上下文与编辑规则，不在本次范围。

**台账更新**：R1 新增 3 项（同上，仍待做）+ R1 已落地 1 项（feature 开启，刀 1）；R2 新增 1 项
（`fold_ranges_for_edit` 增量折叠，仍待做）+ R2 已落地 1 项（非 SQL 薄适配器，刀 1）；
R3 新增 1 项（SQL 不交给 tree-sitter）。

**⑥ syntect / two-face 直接依赖（2026-12-03，「自动（按扩展名）」档）**

用户问"VSCode 为什么切语言那么轻、我们能不能参考"，拍板按"五门 grammar 保留 + syntect 只做兜底"
实施。这里登记为什么是**直接依赖**而不是复用 vendor 的 syntect backend：

| 事实 | 证据 |
|---|---|
| 上游两套是互斥的（or，不是 and） | `vendor/gpui-component/src/highlighter/mod.rs:16-20`：`#[cfg(all(feature = "syntect", not(feature = "tree-sitter")))] mod syntect_backend;` |
| 我们必须开 `tree-sitter`（sql/python/rust/markdown 的 grammar），所以那 545 行**不参与编译** | 同上 + 根 `Cargo.toml` 的 `gpui-kit` features |
| 上游自己写明了取舍 | `syntect_backend.rs:1-12`：syntect = "200 门语言换几 MB、没有语法树"，tree-sitter = "有结构、几十 MB" |
| 上游的同步上限与 debounce | `SYNC_PARSE_MAX_BYTES = 64 * 1024`（`:35`）、`PARSE_DEBOUNCE = 150 ms`（`:36`） |

落地口径：

- 依赖直接声明 `syntect 5.3.0`（**不带** `default-syntaxes`，避免 syntect 自带集与 two-face 集双份进包）
  + `two-face 0.4.5`（`syntect-fancy`，纯 Rust 正则后端，不引 oniguruma C 库）。
  `Cargo.lock` 新增 6 个包：`syntect 5.3.0` / `two-face 0.4.5` / `fancy-regex 0.16.2` /
  `bit-set 0.8.0` / `bit-vec 0.8.0` / `bincode 1.3.3`（后两个是 syntect 的 dump-load 链）。
- 嵌入的语法资产实测：`two-face-0.4.5/generated/syntaxes-fancy-newlines.bin` = **921,717 B（≈0.9 MB）**。
- 接缝自建 `crates/editor/ui/src/body/syntect_highlight.rs`（实现 `InputHighlighter`，与
  `TreeSitterHighlighter` 同形）——先例即本节的 ② 判定：**用接缝不算"手搓"**，
  `LexHighlighter` 同性质。
- 门禁 ② 的依赖白名单因此扩到 `rds-editor-ui = [editor_model, gpui-kit, syntect, two-face]`，
  判定理由与上表同：**语法引擎，与 tree-sitter 同层，不进业务判据**；台账档位按本节 ① 的口径记为
  R1 已落地（一次接缝实现，非长期维护项）。
- 不同意的做法（本轮没做）：改 vendor patch 放开 `#[cfg]` —— 那会把"上游明确否决的共存"
  变成我们的长期 patch 面，且仍强绑双份语法集。

未做（明确的边界）：syntect 路径**没有增量解析**（syntect 无增量 API），因此
`SYNTECT_SYNC_MAX_BYTES = 64 KiB` 以上不上色；上游那条"150 ms 后台 debounce"要走 `pub(crate)`
内部状态，外部不可达，本轮不做。真 VSCode 式"用户自丢一份 `.sublime-syntax`"需要
`SyntaxSetBuilder::add_from_folder` + 语法资产分发，是另一个量级。

## 6. 我们实际建在哪一层（证据）

`crates/editor/ui` 的依赖语句（逐条取自源码）：

```
// 渲染壳 + 状态（body/mod.rs:43）
use gpui_kit::component::input::{Editor, EditorState, InputEvent, Position, Rope};
// 语义能力（全 crate 多处）
use gpui_kit::base::input::{Diagnostic, DiagnosticSeverity, FoldRange, GutterDecoration,
                            GutterDecorationCollection, InputEdit, InputHighlighter,
                            RopeExt as _, TabSize};
use gpui_kit::base::input::{HighlightStyleResolver, InputHighlighter};
use gpui_kit::base::input;
```

结论是**两层**，不是一个：

| 层 | 我们用它做什么 | 0.12 新增能力是否可达 |
|---|---|---|
| `component::input::Editor`（壳） | `Editor::new(&state)` 组装外观（body/mod.rs:435） | 仅 `gutter_style`（壳唯一新增透传口） |
| `component::input::EditorState` / `base::input::InputState`（状态） | 折叠、装饰、高亮、滚动、光标、补全的全部语义 | **21 项状态 API + 4 个新类型/模块全部可达** |

因此"新编辑器能力吃不到"是错的：`base/input/base/state.rs` 的 21 项、`input/editor/line_decorations.rs`、
`input/editor/spacers.rs`、`input/base/spelling.rs` 全在可达范围；真正够不着的只有壳层的装配便利，
而壳层 0.12 本来就只补了 `gutter_style` 一项。

这也解释了 0.11 评估中"折叠变成公开命令"的价值判断——0.10 我们只能逐条调 `DisplayMap::set_folded`
（`display_map/display_map.rs:138` 为 `pub fn`），而候选集是 `FoldMap` 的 `pub(super)`
（`fold_map.rs:235`），外部拿不到，批量折叠与按层级折叠只能自己算嵌套深度；0.12 把这一整套搬到
`InputState` 公开面（`fold_all` / `unfold_all` / `fold_at_level` / `fold_candidates`）。

## 7. 对我们各模块的具体用处

| 模块 / 现状 | 命中面（实测，`crates/` 内） | 0.12 能接管什么 |
|---|---|---|
| 编辑器折叠 | 15 处 / 6 文件 | `fold_all` / `unfold_all` / `fold_at_level` / `fold_candidates` 替代自维护遍历；`SpacerRow` 承担折叠占位与分组间隔 |
| 书签与行标记 | **264 处 / 35 文件**（`editor/model/src/meta/resolve.rs` 21、`editor/ui/src/panel/view.rs` 19） | `LineDecoration` 注册式行装饰替代自绘；`hit_test` 支撑双击跳转，不必自算坐标 |
| 行号槽 / gutter | — | `gutter_side` / `gutter_order` 可配左右与顺序（对齐 DBeaver 行号槽习惯） |
| 右键菜单 | **464 处 / 56 文件**（`result_panel/src/grid/menu.rs` 59） | `PopupMenuItem::Item` 的 `danger` 语义色 + `accessibility_label`；`context_menu_hit` 给出命中的行/位置 |
| 补全弹层 | 170 处 / 34 文件（`editor/ui/src/body/completion.rs` 17） | 输入层 IME `is_composing` 保证中文组字期不误触发补全/快捷键 |
| Tooltip / HoverCard | **421 处 / 91 文件** | hover 与绘制对齐、指针离开窗口清除 hover、按下取消 tooltip（内核修复，非 API） |
| 无障碍 | 102 处 / 55 文件 | a11y 节点仅在可见可命中处响应、重复 focus handle 合并、prepaint 失败回滚 |
| 焦点 / Tab | 390 处 / 68 文件 | Tabs 指针按下即聚焦、Popover 受控恢复焦点 |
| 大结果集 / 长列表 | 结果集网格、数据源树 | 列表层策略 + 保留布局节点 + 出屏行布局节点上限 |
| 分析模式笔记（`.rdsnote`） | — | `spelling.rs` 拼写检查 |
| 滚动 | — | `scroll_y_f64` / `content_height_f64` / `scrollbar_placement` 亚像素精确滚动与滚动条位置 |

## 8. 成本与断裂面

### 8.1 代码改造（实测命中）

| 变更 | 命中 |
|---|---|
| `Keystroke::parse` / `KeyBinding::new` 需静态字符串；`Modifiers::secondary()` 需 `&App` | **59 处 / 7 文件**（`app/src/editor_keys.rs`、`app/src/main.rs`、`workbench/quick_open`、`source_picker` 等） |
| `Path` 不再泛型 | 1 处（`crates/database/src/er/view.rs:99`，`Option<Path<Pixels>>`） |
| `PlatformInput::ScrollWheel` → `Scroll`（带 `source`） | 0 处 |
| `PopupMenuItem` 变体加字段、`InputMode::Extras` 改 `TextareaExtras`、自写 `impl IntoElement` | 0 处 |
| `gpui-pre` 变默认 feature、WebView 由 `lb-wry` 换 wry 0.57.3 | 需复核 `Cargo.toml` 与 `crates/app/build.rs`（未验证） |

### 8.2 私有 patch 重打（上游 0.11 / 0.12 均 0 命中，一条都少不了）

**先纠正口径**：早前写"16 个补丁符号"是误读。`gpui-kit-0.10.0-private-patch-support-audit.md` §1 里的
"16" 是**源文件数**（约 `+1459 −100`，口径 `git diff --no-index --ignore-cr-at-eol` vs 纯净 0.10.0 发布包；
前次记 93 hunk，最后一版未重数）。符号数另算，本轮实测结果如下。

包级聚合（原始 0.10.0 发布包 vs vendor，`.rds/tmp/patch_pkg.py`）：

| 包 | 上游公开符号 | vendor | 仅 vendor 有 | 上游被我方删掉的 |
|---|---:|---:|---:|---|
| gpui-base | 1763 | 1787 | **24** | **0** |
| gpui-component | 1238 | 1255 | **17** | **0** |

```
gpui-base 24 项：
  GutterMarker · GutterMarkerKind · gutter_markers · set_gutter_markers · set_gutter_marker_column
  gutter_note_pin · set_gutter_note_pin · LineDelta · take_last_edit_delta
  cursor_offsets · cursor_count · collapse_cursors
  add_cursor_above · add_cursor_below · add_cursor_below_line · select_columnar_block
  TabReorder · on_reorder · has_fold_candidates
  GroupChrome · chrome · with_chrome
  A11yDisabled · A11yDisabledExt

gpui-component 17 项：
  CellHitGeometry · cell_at_point · SelectCellsDrag · begin_drag_at · drag_select_to
  debug_hit_geometry · set_selected_cell_without_scroll
  SyntaxContextFactory · register_syntax_context_provider
  set_tab_bar_max_width · set_tab_bar_variant · CloseRequest
  on_context_menu · key · nav_group · timeout
```

口径说明（避免把"可见性放宽"当成"新 API"）：

- `A11yDisabled` / `A11yDisabledExt`（`gpui-base/src/a11y_disabled.rs`）上游 0.10 就有，但声明是
  `pub(crate)`；component 的 `on_context_menu` 上游也是 `pub(crate) fn`（`input/state.rs:151`）。
  这三项属**可见性放宽**。
- 其余按审计文档 §1 的 16 文件表逐文件对得上（gutter 书签列、多光标/列选择、`LineDelta`、标签拖拽重排、
  dock 三层 chrome、语法上下文、通知时长、标签右键/悬停）。`key` / `nav_group` / `timeout` 三个泛名经
  原始包全量 grep 确认零命中，是新增。
- **好消息**：上游没有任何 public 符号被我们删掉（两包均为 0），所以补丁不会造成"上游有、我们用不了"。

**state.rs 层面的逐方法差集（最硬的一条证据）**：对 `vendor/gpui-base/src/input/base/state.rs`（0.10）
与 0.12 同名文件做 `pub fn` 集合差：

```
0.10 = 155 个公开方法 · 0.12 = 163 个 → 新增 21、消失 13
消失的 13 项全部是我们的补丁方法：
  add_cursor_above · add_cursor_below · add_cursor_below_line · collapse_cursors
  cursor_count · cursor_offsets · gutter_markers · gutter_note_pin
  select_columnar_block · set_gutter_marker_column · set_gutter_markers
  set_gutter_note_pin · take_last_edit_delta
```

这 13 项"消失"不是上游删了、而是上游**从未有**——它们只存在于我们的 vendor 副本里。所以升 0.12 的编辑器
回归面不只是 API 改名，还包括**多光标（5 项）、gutter 书签列（5 项）、列选择（1 项）、编辑 delta（2 项）
四组功能必须先摘掉再打回去**，否则直接静默丢能力。

**冲突提示**：上游 0.12 新增的 `gutter_side` / `gutter_order` / `set_gutter_side` / `set_gutter_order`
与我们的 `set_gutter_markers` / `set_gutter_marker_column` 同处 gutter 语义区，重打补丁时需**合并语义**，
不能机械覆盖。这是 0.11 评估里"书签列 / 折叠说明两块补丁要重做"的延续。

**另有一条可退役的**：我们的 `has_fold_candidates()` 补丁（`display_map.rs +9`）与 0.12 公开的
`fold_candidates()` 功能重叠，重打时可评估合并成一次调用。

### 8.3 工程成本

- `vendor/gpui-base`（62 文件 `+7466 −1900`）、`vendor/gpui-component`（48 文件 `+3026 −546`）的 0.10→0.11 改动量来自 0.11 评估；0.11→0.12 增量未逐文件统计（**未做**）。
- `crates/app/build.rs` 的 Windows manifest 契约（`windows-manifest-provided-by-host`）复核。
- 全量复跑：`cargo test --workspace -j 2 --no-fail-fast`。README §质量与验证记录的最近一次全量基线是
  **2026-10-23（r9）108 个 Running 目标 + 21 个 Doc-tests 段 · 3162 通过 · 1 失败 · 48 忽略**（唯一失败为
  `quick_open` 鼠标点击用例，已明确暂停）。该基线早于 0.2.7 与新编辑器栈落地，**升级前必须重新测一次基线**，
  不能拿 10-23 的数字直接对照。

## 9. 无法兑现的部分（明确划掉）

| 项 | 原因 |
|---|---|
| macOS CADisplayLink / iOS 键盘遮挡 / 死键合成 | Windows 单平台 |
| wasm 线程、`gpui-pre-web` | 不构建 wasm |
| X11 / Wayland | 不构建 Linux |
| WebView（wry 0.57.3 / macOS 无缝隙 / Windows 部分可见裁剪） | 当前不使用 WebView |
| `LiveRegion` 直接调用 | 我们不用该组件本身，但确实在用 component 的 `button` / `alert` / `menu` / `tab` / `dock` / `list` / `status_bar` / `toolbar`；这些是否已在 0.12 内部接入 `LiveRegion` **未验证** |

## 10. 建议

1. **现在不升 0.12**：镜像未收录（0.11 已收录），0.12.0 / gpui-fast 0.1.20 均不足 24 小时，首发期回归未知。
2. **也不建议单独动 gpui-fast**：技术上不成立（§3），且没有对应症状。
3. **触发条件**（满足任一再动手）：
   - 出现 Windows 端实测症状：hover 残留、tooltip 不消失、窗口销毁后崩溃、RDP / 软渲染掉帧、a11y 崩溃；
   - 启动 10 亿级结果集渲染专项，需要列表层策略与保留布局节点；
   - 需要 `LineDecoration` / `fold_all` / `gutter_side` / `is_composing` 这类能力以减少手搓；
   - 镜像收录 0.12.x 且上游已出 0.12.1+ 补丁版。
4. **执行顺序（真要升时）**：
   1. 先等镜像收录（或临时改用官方 sparse index / git 依赖，需在分支上验证可复现）；
   2. 开 `upgrade/core-2026-12` 隔离分支，**一步跳到 0.12.0**，不做 0.10→0.11→0.12 两段；
   3. 重打 16 个源文件的补丁（41 个 public 符号，§8.2），处理 gutter 语义合并，并清掉升级后才空出来的
      `set_selected_cell_without_scroll`；
   4. 按 §8.1 改造 59 处 keystroke + 1 处 `Path`；
   5. 编译阶梯验证 → 全量 142 目标 → 真机目视 hover/a11y/滚动/RDP；
   6. 合流 main 前清空工作区未提交改动。

## 11. 取证命令（可复跑）

过程脚本落在 `.rds/tmp/`（gitignore，不入库）：

| 脚本 | 用途 |
|---|---|
| `.rds/tmp/check_mirror.py` | 镜像 sparse index 收录情况 |
| `.rds/tmp/locate_api.py` | 新 API 落点（base vs component）与两代符号计数 |
| `.rds/tmp/diff_editor_api.py` | 编辑器公共 API 逐项差集 |
| `.rds/tmp/list_editor_items.py` | component Editor 12 项 / base state 新增 21 项 / 补丁独有 16 项 |
| `.rds/tmp/scan_breakpoints.py` | 破坏性变更在 `crates/` 的命中统计 |
| `.rds/tmp/scan_handcraft.py` | 折叠 / 书签 / hover / 菜单 / a11y / 焦点等自实现面统计 |
| `.rds/tmp/check_editor_layer.py` | 编辑器实际依赖层核实（含 `Editor::new` 调用点） |
| `.rds/tmp/diff_editor_api2.py` | Editor 壳层公开方法计数 + `state.rs` 公开方法差集（新增 21 / 消失 13） |
| `.rds/tmp/check_spacer_api.py` | `Spacer` / `SpacerProvider` / `LineDecoration` 落点与可见性 |
| `.rds/tmp/check_index2.py` | 清华镜像 vs 官方源 sparse index 收录对照（输出落 `.rds/tmp/idx.txt`） |
| `.rds/tmp/diff_table_api.py` | table 模块公开项差集 + 我们代码里的 table/grid 导入与关键词用量（`.rds/tmp/table_report.txt`） |
| `.rds/tmp/diff_table_3way.py` | 原始 0.10 / vendor / 0.12 三方文件清单与符号差集（`.rds/tmp/table_3way.txt`） |
| `.rds/tmp/cmp_hash.py` | table 各文件 MD5 对照 + 0.10 是否已有 `scroll_to_row/col` + `select_cell` 定义（`.rds/tmp/table_hash.txt`） |
| `.rds/tmp/cmp_sel.py` | 三版 `set_selected_cell/row` 实现逐行对照（`.rds/tmp/sel_compare.txt`） |
| `.rds/tmp/cmp_hit.py` | 补丁 `hit.rs` 依赖面 + `column.rs` 差异 + 选中调用点清单（`.rds/tmp/hit_and_col.txt`） |
| `.rds/tmp/cmp_state_scope.py` | `table/state.rs` 生产代码与测试的变更归属统计（`.rds/tmp/state_scope.txt`） |
| `.rds/tmp/patch_pkg.py` | 补丁符号包级聚合（排除上游换文件误判，`.rds/tmp/patch_pkg.txt`） |
| `.rds/tmp/patch_inventory.py` | 逐文件补丁清点与新增文件（`.rds/tmp/patch_inventory.txt`，注意行尾噪声） |

原始 `gpui-component-0.10.0.crate` / `gpui-base-0.10.0.crate` 解包在 `.rds/tmp/gp10/`（未入库）。

0.12.0 与 0.11/0.12 源码包解压在 `.rds/tmp/kit012/`（未入库）。

## 12. 本次未做（明确记账）

- 0.11→0.12 的逐文件改动量统计（只做了符号级与公共 API 级）。
- `Cargo.toml` / `crates/app/build.rs` 在 0.12 下的实际可行性验证（未拉分支编译）。
- `LiveRegion` 是否已被 component 内部组件接入（未读 0.12 全部组件源码）。
- 0.12 下 `gpui-fast` 与 `gpui-pre` 双核心是否仍"同编不双份"的实证（依据上游 release 说明，未本地验证）。
- 真机性能与 RDP 表现（无升级分支，无从测量）。
