# gpui-kit 1.1.0 原生能力接回清单（backlog P1 #5）

> 目的：把 1.1.0 已具备、而本仓还在自建或干脆没接的能力**逐项核实**，避免"再造一遍"。
> 判据只有两条：①上游确有该 API（列出 vendor 行号）；②本仓 grep 实测为「未用 / 部分用 / 已用」。
> 只有同时满足"上游有 + 本仓缺"才进建议清单，**不为凑数硬接**。
>
> **本节结论（2026-12-26 逐项核实后）**：7 项里**没有一项是功能缺口**。其中 1 项已在用、
> 1 项属视觉决策、2 项按现有对齐目标不该做、3 项是可选质量项。首版本文曾把 #1 误判为
> "结果集没有多选"，纠错依据见 §2。

## 1. 逐项核实

| # | 能力 | 上游位置（`vendor/gpui-kit-1.1.0`） | 本仓现状（grep 实测） | 结论 |
|---|---|---|---|---|
| 1 | `TableState::multiple` / `selected_rows` / `set_selected_rows` / `TableDelegate::row_key` | `component/src/table/state.rs:728`、`:742`、`:758`；`component/src/table/delegate.rs:217` | 生产构造（`crates/result_panel/src/grid/status.rs:483-497`）**没有** `.multiple(...)`，但选区由自建矩形模型承担：`crates/result_panel/src/grid/selection.rs`（`CellRange` 全文）+ `grid/delegate.rs:586-606`（行号槽整行）、`:608-618`（Shift 扩选格）、`:640`（列头整列）、`:694`（全选）、`:742`（键导航含 Shift 扩选）、`panel/lifecycle.rs:544/668` 与 `panel/render.rs:1532/1580`（Shift 接线） | **不适用**：语义不同，见 §2 |
| 2 | `gpui_base::selection`（`SelectionModel` / `SelectionKey` / `SelectionEvents`） | `base/src/selection/mod.rs:17/54/76/95` | `crates/` 里 0 处引用 | 不单独接：只在"任意项集合"模型下有用 |
| 3 | `TabVariant::Folder`（第六态） | `component/src/tab/tab.rs:58-69` 共 6 态 | registry 只给 5 档；`settings/src/fields.rs:882` 已有 `"folder"` 预览分支（当前命中不到）；`workbench/src/view/actions.rs:24-30` 5 态与 registry 一致 | 口径无 bug；开放第六档属**视觉/产品决策** |
| 4 | `DockArea::set_bottom_dock_spans_sides` | `base/src/dock/dock_area.rs:207`（只改外框排布，不动布局树/持久化） | 0 处使用（默认 `false`） | 按 DBeaver 形态**不需要**，见 §4 |
| 5 | `<组件>::accessibility_id` | `button/button.rs:402`、`button/toggle.rs:359`、`input/textarea.rs:133`、`table/table.rs:84`、`clipboard.rs:83`、`menu/popup_menu.rs:527` | 0 处使用 | a11y 与自动化定位收益，非功能缺口 |
| 6 | `InputState::begin_undo_group` / `end_undo_group` | `base/src/input/base/state.rs:1336`、`:1342` | 0 处使用 | 编辑质量项，见 §5 |
| 7 | `TabBar::on_reorder` | `component/src/tab/tab_bar.rs` | **已接**：`result_panel/src/sets.rs:342`（我们 0.13 的私有副本已删） | 完成 |

## 2. #1 为什么不该开 `multiple`（含首版误判的纠错）

**两套模型不一样：**

- 上游 `multiple(true)`（`state.rs:718-731`）= **任意不连续的行集合**：Ctrl 增减单行、Shift 选范围、
  Ctrl+A 全选、Esc 清空，靠 `TableDelegate::row_key` 在排序/过滤后保持。
- 本仓 = DBeaver `LightGrid` 的**矩形单元格选区**（`grid/selection.rs:1-12` 写明分工）：
  真值是两个对角格 `anchor`/`focus`（外加一个可另置的 `cursor`），需要格集合的地方按矩形现算。
  这带来 DBeaver 的真实语义：点行号槽选整行、点列头选整列、Shift 拖出矩形、Ctrl+A 全表、
  行号槽是列 0 但不算数据列（`data_columns()`）、状态行三项由矩形反推（`selection_counts()`）。

**开 `multiple` 的后果**：组件会自己接管"哪些行被选中"并在内部铺一层高亮，而 delegate 已在
`render_td` 按 `CellRange` 铺色（`grid/cell.rs`）→ 两套真值并存、颜色叠两层、`SelectRow` 事件与
矩形互不同步。这不是"释放能力"，是引入第二套实现（违反第一铁律的另一面）。

**首版为什么错**：只 grep 了 `grid/status.rs` 的构造点（看到没有 `.multiple(`）就断言"没有多选"，
漏查同一模块下的 `grid/selection.rs` 与其 1000+ 行测试（`grid/tests.rs` 里整行/整列/TSV 形状用例）。
教训：判断"能力缺失"必须把**整个模块目录**扫完 + 看既有测试，不能只看构造点的一行。

**结论**：`TableState::multiple` 保持不开；矩形模型是更强的对齐结果，不需要替换。

## 3. 已具备、无需再接的相邻能力（本次一并核实）

| 能力 | 落点 |
| --- | --- |
| 整行 / 整列复制（TSV 转义、含制表符/换行的引用规则） | `grid/tests.rs:1086`（`row_text` / `column_text`） |
| 键盘导航（四向 / Home / End / PageUp / PageDown + Shift 扩选） | `grid/selection.rs:97-172`、`grid/delegate.rs:742` |
| 全选（左上交角与 Ctrl+A） | `grid/header.rs:356` → `grid/delegate.rs:694` |
| 行/列/格三项计数 | `grid/selection.rs:183`（`selection_counts`） |

## 4. #4 为什么不做

`bottom_dock_spans_sides = false`（现状默认）＝底部区被左右 dock 夹住，左侧导航栏贯穿全高 —— 这正是 DBeaver 的形态，也是本仓对齐目标。
`true` 会变成 VSCode 式全宽底栏（侧栏被底部区截断）。除非将来要改布局范式，否则不接。

## 5. #6 的适用点（有则接，没有就不接）

`begin_undo_group` / `end_undo_group` 的用途是把**一次用户意图里的多步编辑**合成一个 undo 步。本仓有真实场景才对得上：

- SQL 编辑器里补全接受（删除前缀 + 插入完整词 + 移动光标）应算 1 步 undo，而不是 3 步；
- 批量缩进 / 注释切换（多行同时改）同理。

接入前先确认这些路径当前是不是各自 `transact`；若已经是单步，就不需要这项。

## 6. 建议（供作者排序）

| 顺序 | 项 | 理由 |
|---|---|---|
| 1 | #6 undo group | 唯一能对上"多步合成"诉求的一项，先核实再动手 |
| 2 | #5 accessibility_id | 按面板逐步铺，可与自动化/目视验证一起做 |
| — | #3 Folder 档位 | 作者定视觉口径后再开 |
| — | #1、#2、#4 | 不做（理由见 §2、§1、§4） |
| — | #7 | 已完成 |

## 7. 相关

- [`gpui-kit-1.1.0-upgrade-report.md`](gpui-kit-1.1.0-upgrade-report.md)（升级主体、§10 构建缺陷）
- [`docs/backlog.md`](../../backlog.md) §3.2 P1 #5
