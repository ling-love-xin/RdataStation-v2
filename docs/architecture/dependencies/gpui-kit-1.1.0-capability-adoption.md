# gpui-kit 1.1.0 原生能力接回清单（backlog P1 #5）

> 目的：把 1.1.0 已具备、而本仓还在自建或干脆没接的能力**逐项核实**，避免"再造一遍"。
> 判据只有两条：①上游确有该 API（列出 vendor 行号）；②本仓 grep 实测为「未用 / 部分用 / 已用」。
> 只有同时满足"上游有 + 本仓缺"才进建议清单，**不为凑数硬接**。

## 1. 逐项核实

| # | 能力 | 上游位置（`vendor/gpui-kit-1.1.0`） | 本仓现状（grep 实测） | 结论 |
|---|---|---|---|---|
| 1 | `TableState::multiple` / `selected_rows` / `set_selected_rows` / `TableDelegate::row_key` | `component/src/table/state.rs:728`、`:742`、`:758`；`component/src/table/delegate.rs:217` | `crates/result_panel/src/grid/status.rs:483-497` 的生产构造只开 `col_resizable/row_selectable/cell_selectable/row_header/col_movable/sortable/col_selectable/loop_selection/select_on_modifier_click`，**没有 `.multiple(...)`**；delegate 的镜像口只有单行 `set_selected_row(Option<usize>)`（`grid/delegate.rs:452`） | **真缺口**：结果集没有多行选择 |
| 2 | `gpui_base::selection`（`SelectionModel` / `SelectionKey` / `SelectionEvents`） | `base/src/selection/mod.rs:17/54/76/95` | `crates/` 里 0 处引用 | 是 #1 的底层（`TableState` 内部已用），不单独接 |
| 3 | `TabVariant::Folder`（第六态） | `component/src/tab/tab.rs:58-69` 共 6 态 | registry 只给 5 档；`settings/src/fields.rs:882` 已有 `"folder"` 预览分支（当前命中不到）；`workbench/src/view/actions.rs:24-30` 5 态与 registry 一致 | 口径无 bug；开放第六档属**视觉/产品决策** |
| 4 | `DockArea::set_bottom_dock_spans_sides` | `base/src/dock/dock_area.rs:207`（只改外框排布，不动布局树/持久化） | 0 处使用（默认 `false`） | 按 DBeaver 形态**不需要**，见 §3 |
| 5 | `<组件>::accessibility_id` | `button/button.rs:402`、`button/toggle.rs:359`、`input/textarea.rs:133`、`table/table.rs:84`、`clipboard.rs:83`、`menu/popup_menu.rs:527`、`carousel/carousel.rs:69`、`time/date_picker.rs:668` | 0 处使用 | a11y 与自动化定位收益，非功能缺口 |
| 6 | `InputState::begin_undo_group` / `end_undo_group` | `base/src/input/base/state.rs:1336`、`:1342` | 0 处使用 | 编辑质量项（见 §4） |
| 7 | `TabBar::on_reorder` | `component/src/tab/tab_bar.rs` | **已接**：`result_panel/src/sets.rs:342`（我们 0.13 的私有副本已删） | 完成 |

## 2. #1 是真缺口，依据

`select_on_modifier_click` 不等于多选。上游注释写得很明确：

- `select_on_modifier_click`：`state.rs:1046-1048`——"whether a row click with the secondary modifier **or Shift** held **selects the row**"，即"修饰键点击也选中该行"，语义仍是单选。
- `multiple(true)`：`state.rs:718-731`——**开启后才是多选**，带来 Ctrl/⌘ 增减、Shift 范围、Shift+方向/Home/End/Page、Ctrl+A 全选、Esc 清空；并且**此模式下 `select_on_modifier_click` 被忽略**。

本仓当前只开了前者，所以：Shift 范围选、Ctrl+A 全选、多行复制这些 DBeaver 里有的交互，在结果集里**不存在**。这不是"参数没调优"，是能力没接。

## 3. #4 为什么不做

`bottom_dock_spans_sides = false`（现状默认）＝底部区被左右 dock 夹住，左侧导航栏贯穿全高 —— 这正是 DBeaver 的形态，也是本仓对齐目标。
`true` 会变成 VSCode 式全宽底栏（侧栏被底部区截断）。除非将来要改布局范式，否则不接。

## 4. #6 的适用点（有则接，没有就不接）

`begin_undo_group` / `end_undo_group` 的用途是把**一次用户意图里的多步编辑**合成一个 undo 步。本仓有真实场景才对得上：

- SQL 编辑器里补全接受（删除前缀 + 插入完整词 + 移动光标）应算 1 步 undo，而不是 3 步；
- 批量缩进 / 注释切换（多行同时改）同理。

接入前先确认这些路径当前是不是各自 `transact`；若已经是单步，就不需要这项。

## 5. 建议顺序（供作者排序）

| 顺序 | 项 | 理由 |
|---|---|---|
| 1 | #1 结果集多选 | 唯一的能力缺口，DBeaver 有、我们没有；改动集中在 `crates/result_panel`（不碰他人进行中的文件） |
| 2 | #6 undo group | 只在确有"多步合成"诉求的编辑路径上做，先核实再动手 |
| 3 | #5 accessibility_id | 按面板逐步铺，可与自动化/目视验证一起做 |
| — | #3 Folder 档位 | 作者定视觉口径后再开 |
| — | #4、#2 | 不做（理由见 §3、§1） |

## 6. #1 的落点（只标位置，未实施）

| 位置 | 要改什么 |
|---|---|
| `crates/result_panel/src/grid/status.rs::new_table_state` | 加 `.multiple(true)`；`select_on_modifier_click` 随即失效，可删 |
| `crates/result_panel/src/grid/delegate.rs` | 实现 `row_key`（**O(1)、不分配**，建议用结果行号或稳定行 id）让选择跨排序/过滤保持；`set_selected_row(Option<usize>)` 的镜像口扩成多行（渲染侧按 `is_row_selected` 铺色） |
| `crates/result_panel/src/panel/lifecycle.rs:625` | `TableEvent::SelectRow` 订阅要补读 `selected_row_count` / `selected_rows(cx)`，否则状态行与复制只认 lead 行 |
| `crates/result_panel/src/grid/status.rs:125` | 状态行 `selected_rows: usize` 改由上游 `selected_row_count` 驱动，避免两套计数 |
| 工具栏 / 右键菜单的"复制" | 多行时按 `selected_rows()` 拼 TSV，而不是当前单行 |

## 7. 相关

- [`gpui-kit-1.1.0-upgrade-report.md`](gpui-kit-1.1.0-upgrade-report.md)（升级主体、§10 构建缺陷）
- [`docs/backlog.md`](../../backlog.md) §3.2 P1 #5
