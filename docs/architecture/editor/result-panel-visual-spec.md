# 结果集网格视觉规格（自研）

> 状态：**方案稿（2026-12-01）** · 本文只定「结果集网格长什么样」，不定行为与数据流。
> 行为对齐口径见 `result-panel.md` §8.7；能力台账见 `../../dependencies/core-packages-2026-12-01-upgrade-assessment.md` §5.6。
> 可评判的工作稿（明暗 / 密度 / 竖线三组开关）：`.rds/tmp/result-panel-prototype/结果集网格视觉方案原型.html`。

## 0. 口径变更（2026-12-01）

此前的路线写成「视觉层对齐 DBeaver」（`result-panel.md:438`）。现在改为：

| 层 | 是否对齐 DBeaver | 理由 |
|---|---|---|
| **功能与交互** | **对齐**——这是用户肌肉记忆，不是审美 | 双击列边界自适应、右键菜单分段与顺序、行号槽选整行、方向键移焦点、列序/列宽/隐藏落盘、分页追加 |
| **视觉形态** | **不对齐**——走本产品自己的方案 | 配色、框线、滚动条、字体、密度档、表头结构；DBeaver 的 SWT 蓝与 OS 原生控件感不属于本产品 |

判定标准：**换掉皮肤之后行为一模一样，用户可以照原来的习惯操作**——这是「对齐」；皮肤本身不再要求形似。

## 1. 现状基线（已登记，不新造值）

### 1.1 尺寸（`crates/result_panel/src/ui.rs`）

| 项 | 现值 |
|---|---|
| 表格尺寸档 | `RESULT_TABLE_SIZE = ComponentSize::Size(px(20.))` → 行高 **20px**（`sizing.rs:57-64`：`Size(n)` 直取，XSmall=26 / Small=30 / Large=40 / 默认 32）。**2026-12-01 起渲染处改读密度档**（`GridDensity`），本常量保留作「标准档 = 20px」的等值基准与测试锚点 |
| 列宽 | `RESULT_COLUMN_WIDTH = px(128.)`；按类型分档：NUMERIC 130 / BOOLEAN 120 / DATE_TIME 120 / TIMESTAMP 210 / UUID 300 / JSON 260 / BINARY 160 / TEXT 200（`ui.rs:133-168`） |
| 列宽下限 / 上限 | `RESULT_COLUMN_MIN_WIDTH = px(80.)` / `RESULT_COLUMN_MAX_WIDTH = px(600.)`（`ui.rs:246`、`:252`） |
| 行号槽 | `RESULT_ROW_NUMBER_WIDTH = px(48.)`、`RESULT_ROW_NUMBER_MAX_WIDTH = px(400.)`、字号缩放 `RESULT_ROW_LABEL_FONT_SCALE = 0.75` |
| 单元格内距 | `RESULT_CELL_PADDING_X = px(6.)`、`RESULT_CELL_VERTICAL_PADDING = px(2.)` |
| 表头 | `RESULT_HEADER_ROW_HEIGHT = px(28.)`；注释开启时 `RESULT_HEADER_COMMENT_ROW_HEIGHT = px(50.)`；类型字号 `RESULT_HEADER_TYPE_FONT_SIZE = 0.6875 rem`（11px） |
| 自适应预留 | `RESULT_FIT_CELL_PADDING = px(12.)` / `RESULT_FIT_HEADER_CHROME = px(61.)` / `RESULT_FIT_HEADER_ICON = px(12.)` / `RESULT_FIT_HEADER_SIDES = px(20.)` |

### 1.2 颜色（`assets/themes/rds-theme.json` 的 `table.*`）

| token | 明（`:67-76`） | 暗（`:278-287`） |
|---|---|---|
| `table.background` | `#FFFFFF` | `#1F1F1F` |
| `table.even.background` | `#FAFAFA` | `#252526CC` |
| `table.row.border` | `#E1E1E1` | `#3C3C3C33` |
| `table.hover.background` | `#F0F0F0` | `#2A2D2E` |
| `table.active.background` | `#BC534033` | `#E8846F33` |
| `table.active.border` | `#BC5340` | `#E8846F` |
| `table.head.background` | `#F8F8F8` | `#394248` |
| `table.head.foreground` | `#616161` | `#B0B0B0` |

**结论：主题侧已经是一套完整的自研取值，网格侧的问题不是缺颜色，而是有几个能力没开、有几处形态是照 DBeaver 画的。**

## 2. 视觉决策

| 维度 | 本项目取值 | 现状（2026-12-01 订正） | 来源 / 落点 |
|---|---|---|---|
| **行高与密度** | 三档：紧凑 18 / 标准 20 / 宽松 24（**设置项**，出厂 20） | 订正前固定 20px；现在由 `GridDensity` 驱动，出厂值 = 原 20px，默认观感不变 | `grid/status.rs` 的 `DataTable::with_size`；枚举在 `workbench_shell::result_style::GridDensity` |
| **格线** | 横线：行底 1px（组件画）；竖线：列左缘 1px 淡线（**本仓自绘**，设置项，出厂开） | 行底线由组件画（`table/state.rs:2583`）；**竖线本仓一直在画**——`grid/cell.rs:516` 与 `grid/header.rs:387/510` 的 `border_l(HAIRLINE)`，口径对齐 DBeaver `linesVisible` 默认开（`:295`），订正前误记为「没有」 | `table.row.border` |
| **斑马线** | 开，极轻（**设置项**，出厂开） | **已开**：渲染处 `DataTable::new(state).stripe(...)`（`grid/status.rs:607-610`，订正于 2026-12-01——先前误记为「未接」）；`DataTable` 每帧把 options 灌进 `TableState`（`table/data_table.rs:224`） | `table.even.background`（消费点 `table/state.rs:2547`、`:2585`） |
| **焦点格** | 珊瑚橙 20% 填充 + 1px 实边；**行号槽同步染色** | 组件只给背景高亮，2px 框是 vendor 补丁（`vendor/.../table/state.rs` 选中覆盖层 `border_2`） | `table.active.background` / `table.active.border`；行号槽是 `render_td` 自绘，需补同步 |
| **滚动条** | 自绘 9px、非活动低对比、悬停加深 | 用默认（`scrollbar_mode` / `scrollbar_visible` 未接，见台账 P2） | 组件 `scrollbar_mode`（`table/table.rs` 选项面） |
| **NULL** | 灰斜体，字面仍写 `NULL` | 已实现（`grid/cell.rs` 判 `text == "NULL"` 灰 + 斜体） | 与 DBeaver 一致，保留 |
| **表头** | 两行：列名 12px 600 + 类型 11px muted；底 `table.head.background`，底边 1px | 已实现（类型标签 `RESULT_HEADER_TYPE_FONT_SIZE` + 注释行 50px 档） | 保留；不采用 DBeaver 的「单行 + 蓝底」 |
| **状态语义** | 用文字与字重区分（pending / refunded 走 muted），不铺色块 | 现状无状态色 | `fg-mute`；不新增语义色 |

**一处取舍要写明**：斑马线是「去掉竖线」的配套，不是装饰。若竖线保留，斑马可以关；若斑马关而竖线也去，长行会串行。

## 3. 落地映射（真要做时的改动面）

**一处取舍要写明**：斑马与竖线互为替代线索。全关（无竖线 + 无斑马）时长行容易读串——这不是缺陷，是用户自选的结果，设置页 hint 已提示。

## 3. 落地面（已实现，2026-12-01）

| 决策 | 改动点 | 验证 |
|---|---|---|
| 斑马 | `grid/status.rs::render` 的 `DataTable::stripe(delegate.grid_zebra())` | `grid_appearance_defaults_and_updates`（`grid/tests.rs`）+ 全量 543 用例 |
| 竖线 | `grid/cell.rs::render_td:516` 与 `grid/header.rs::render_th:387/510` 的左缘 `border_l` 加 `delegate.grid_rules()` 判定（一关全关，表头与数据区同步） | 同上 |
| 密度 | `grid/status.rs` 的 `DataTable::with_size(Size::Size(px(delegate.grid_density().row_height())))` | `grid_density_parses_three_tiers_and_rejects_unknown` / `grid_density_default_is_the_legacy_row_height`（`result_style.rs`） |

**生效方式**：三项全部 `Immediate`，且**不重建 `TableState`**——组件的 `DataTable` 每帧把自己的 options 灌进 `TableState`（`table/data_table.rs:224`），所以选中 / 滚动位置 / 列宽都不丢，改完重绘即生效。

**已知牵连（未做）**：切密度档后行高变化，但已算过宽的行号槽 / 列宽不自动重算（下次双击列边界自适应时用新行高）。这是有意的——自动重算列宽会打断用户已经摆好的宽度。

| 焦点行号槽同步 | `grid/cell.rs::render_td` 行号槽分支读当前焦点行 | 现有 `TableEvent::SelectCell` 已订阅（`panel/lifecycle.rs:520-648`），但**不订阅 `SelectRow`**——选整行时行号槽染色会滞后，需补订阅 |
| 滚动条 | 接 `scrollbar_mode` / `scrollbar_visible` | 视觉项，无自动化判据；按 0.10 语义取值后由人在 GUI 确认 |

## 4. 三项视觉取舍改为设置项（2026-12-01 定）

用户口径：**不由产品拍定值，交给每个用户在设置页自己选**。三项都在「结果集面板 › 布局」组：

| 设置项 | 键 | 取值 | 出厂 |
|---|---|---|---|
| 网格斑马线 | `result_panel.grid_zebra` | 开 / 关 | **开** |
| 网格竖线 | `result_panel.grid_rules` | 开 / 关 | **开**（= 改开关之前的现状） |
| 网格密度 | `result_panel.grid_density` | 紧凑 18 / 标准 20 / 宽松 24 | **标准 20**（= 改开关之前的现状） |

**出厂值一律等于引入开关之前的现状**，三项都不带来默认观感变化；想换成「全去线 + 强斑马」或「全框格 + 无斑马」是用户的自由组合。

## 5. 不做

- 不把 DBeaver 的 SWT 蓝、系统滚动条、单行蓝底表头搬过来（那是它的皮，不是它的功能）。
- 不为视觉新增语义色 token：现有 `table.*` 一组已够用，缺的是「用不用」，不是「有没有」。
- 不改 `vendor` 已有的 2px 焦点补丁来「凑成 DBeaver」——反过来，这个补丁本身也该按本文档收敛成 1px（见 §3）。
