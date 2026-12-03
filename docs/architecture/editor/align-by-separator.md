# 按分隔符对齐（选中多行把值推到同一列）

> 状态：已实现（`rds-editor-model` 纯规则 + `rds-editor-ui` 两条入口），已过门禁 8/8。
> 用户口径（2026-12-03）：**选中多行，按分隔符（`=` / `AS` / `,`）把值推到同一列，分隔符可以指定
> 某个字符、字符串，入口放在状态栏以及右键菜单。**

## 1. 它做什么

选中文档里的若干**整行**，每行取**第一个**分隔符，把分隔符（含）之后的内容推到同一列：

```text
对齐前                              按「=」对齐后
let a = 1;                          let a    = 1;
let bbbb = 2;          ────▶        let bbbb = 2;
let cc = 3;                         let cc   = 3;
```

- 目标列 = 参与行的**左侧显示宽度最大值 + 1 个空格**（不是"最长行 + 1"，是"最长左侧 + 1"）。
- 分隔符与它右边的内容**一个字都不动**；只在左侧和分隔符之间补空格。
- 不是格式化、不改大小写、不重排、不动行序、不动行尾。

## 2. 两条入口（同一套规则，同一条落点）

| 入口 | 在哪 | 什么时候出现 |
| --- | --- | --- |
| 状态栏「对齐」 | 状态栏右段、紧跟「N 行 · N 列 · N 字符」那格之后 | 选区覆盖 **≥ 2 行** 且文档**非只读**时出现；否则这一格不摆 |
| 右键菜单 | 正文右键菜单末尾一节（4 条） | **始终出现**；不可对齐（只读 / 选区不足两行）时 4 条一起置灰 |

右键菜单那一节的 4 条：`按「=」对齐`、`按「AS」对齐`、`按「,」对齐`、`自定义分隔符…`。

- 前三条是**一键到底**：点下去直接改正文，不弹窗。
- 「自定义分隔符…」打开的是**状态栏那张「对齐」浮层**（锚在状态栏按钮上、向上开，
  与「文件信息 / 转到 / 选区详情 / 缩进」同一套外壳、同一个锚、同一份互斥状态）。
  舍此没有第二种浮层形态：自定义分隔符需要一个输入框，`PopupMenu` 摆不了输入框。
- 浮层里：输入框（预填 `=`）+「对齐」按钮 + 三个预设小按钮 + 一句"已选中 N 行"的事实提示 +
  最近一次被拒的原因（只在被拒时出现）。回车 = 点「对齐」。

失败（分隔符为空、选中的行里不到两行含这个分隔符、文档只读）时的落点：

- 从**浮层**点：原因显示在浮层自己那一格，浮层留着，用户当拍改分隔符重试；
- 从**右键菜单**点：同样把原因摊进那张浮层（并打开它），不弹全局通知。

## 3. 规则逐条（实现与单测一一对应）

规则全在 `crates/editor/model/src/align.rs::align_lines`，纯函数、不碰窗口、不判只读、不判语言
（SQL / Python / 纯文本都能用）:

1. **块 = 选区覆盖的整行**。几何复用 `edit::block_range`（与 `Ctrl+/` 注释开关同一份口径）：
   选区起点落到所在行行首、终点落在行首时不吞下一行；行首到行尾，不含行尾 `\n`。
2. **每行只取第一个分隔符**。一行里出现多次时，后面的不管（`a = b = c` 对齐到第一个 `=`）。
3. **行首即分隔符的行跳过**（`  , b` 这种续行）：去掉左侧空白后前缀为空，没有左列可对齐，
   原样保留、也不参与基准列计算。
4. **没有分隔符的行原样保留**，同样不参与基准列——被跳过的行不会被凭空塞进一串空格。
5. **参与行必须 ≥ 2**，否则不改（`选中的行里至少要有两行含这个分隔符`）。单行对齐是空操作，
   报错比悄悄不动诚实。
6. **空分隔符拒绝**（`分隔符不能为空`）。
7. **宽度按显示宽度算**：CJK / 全角占 2 格、组合符 0 格、`\t` 按视图当前的 tab stop 算
   （缩进是 4 还是 8，结果不同——同一份文本两种缩进口径会给出不同的列）。
   左侧已有的行尾空格 / 制表符先 `trim_end` 掉再量宽度，所以"需求里带旧空白"的文本也能对齐。
8. **幂等**：对齐过的块再对齐一次，结果逐字节相同（目标列已经是"最大 + 1"）。
9. **CRLF 不破**：`\r` 属于上一行内容，不参与宽度、也不会被吃掉。
10. **分隔符匹配两套口径**，由分隔符**自身**决定，不给用户开关：
    - 纯 ASCII 字母数字下划线（`AS` / `on` / `id` 这类"词"）→ 按**整词**匹配、**ASCII 大小写不敏感**。
      `AS` 不命中 `CAST(x AS int)` 里的 `as`；`as` 与 `AS` 视为同一个词；重建时**保留原文大小写**。
    - 其余（`=` / `,` / `->` / 任意字符串）→ 按**字面首次出现**匹配。

## 4. 改完怎么退回去

对齐走的是内核 `state.replace(block, window, cx)`，不是 `set_value`——**撤销栈保留**，
一次 `Ctrl+Z` 整块退回对齐前。落点顺序与注释开关完全一致：

```
set_selected_range(替换块) → replace(块) → set_selected_range(整块)
```

对齐完成后选区落回**整块**（不是坍缩到光标），所以"连着点两次"稳定、也不会把选区弄丢。

## 5. 已知限制（都是当前实现的事实，不是待修 bug）

| 限制 | 现状 | 想要别的话改哪 |
| --- | --- | --- |
| 只对齐第一个分隔符 | 一行多个分隔符时后面的不管 | `align::split_at_separator` |
| 行尾 `--` 注释参与对齐 | 注释在分隔符右边，原样保留、不受影响；但注释在**左边**时会被当成左侧内容 | 同上（按档案加"注释起点"裁剪左侧） |
| 不做"右侧也对齐" | 只把值推到同一列，值本身不再二次分列 | `align_lines` 的 `block` 拼装 |
| 词形分隔符不能关掉整词匹配 | 设计取舍：词天然是词、符号天然是符号 | `align::is_word` |
| 只对**行块**生效 | 不是列选区（块选择）对齐；列选区没有"整行"概念 | 需另立规则（未做） |
| 大文件不额外降级 | 走的是同一条 `text()` + `replace`；超大文件档位下正文本来就只读，会被第 1 条挡掉 | — |

## 6. 代码地图（改动都在工作树，未提交）

| 文件 | 责任 |
| --- | --- |
| `crates/editor/model/src/align.rs` | **规则本体**：`align_lines` + `AlignProblem` + `AlignEdit`；宽度、整词匹配、幂等；11 个单测 |
| `crates/editor/model/src/edit.rs` | 抽出 `pub(crate) fn block_range`（行块几何），注释开关与对齐共用 |
| `crates/editor/ui/src/commands.rs` | 两条**载荷动作** `AlignSelection { separator }` / `AlignCustom`（刻意不进 `ALL`：它们不是文档命令、没有键位） |
| `crates/editor/ui/src/body/context_menu.rs` | 右键菜单的**内容模型**：内置六项（按 vendor `input.rs` 的 capabilities 判灰）+ 对齐四条 + 3 条分隔线；`plan()` 纯函数、`render()` 装配；5 个内联测试 |
| `crates/editor/ui/src/body/mod.rs` | `EditorBody::align_selection`（判只读 → 调规则 → 三步落内核）、`align_readiness`（菜单置灰判据）、`Editor::context_menu(...)` 接上 |
| `crates/editor/ui/src/chrome/align_panel.rs` | 「对齐」浮层内容：输入框 + 预设 + 对齐按钮 + 错误行；`PRESETS` 是预设分隔符的**唯一**清单 |
| `crates/editor/ui/src/chrome/status_popup.rs` | `StatusPopup::Align`（状态栏浮层互斥枚举加一格） |
| `crates/editor/ui/src/chrome/status_bar.rs` | `SegmentAction::AlignSelection` + `build()` 里"≥2 行且非只读才 push"的判据 |
| `crates/editor/ui/src/panel/view/status.rs` | 这一段怎么画：`panel_trigger("editor-align", …)` 受控浮层 |
| `crates/editor/ui/src/panel/view/status_panels.rs` | `PopupForms.align` + `align_form()` / `rebuild_align_form()`（每次打开重建，输入框预填 `=`） |
| `crates/editor/ui/src/panel/view/align.rs` | `EditorView::apply_align`（唯一转发口）、`open_align_panel`、两条动作的注册 |
| `crates/editor/ui/tests/align.rs` | 6 个窗口级接线断言 |

依赖：`unicode-width 0.2.2` 由 `Cargo.lock` 里已有的传递依赖升级为 `rds-editor-model` 的直接依赖
（`Cargo.toml` + `tools/editor-gates.ps1` 的依赖白名单同步）。

## 7. 验证证据

| 检查 | 结果 |
| --- | --- |
| `cargo test -p rds-editor-model align` | 11 passed / 0 failed |
| `crates/editor/ui/src/body/context_menu.rs` 内联测试 | 5 passed（菜单条数、置灰、只读只灰"写"、非 code editor 掉两项） |
| `cargo test -p rds-editor-ui --test align` | 6 passed / 0 failed（改正文、幂等、拒不改字、状态栏出现条件、两条动作接线） |
| `tools/editor-gates.ps1` | 8/8 PASS（扫描 237 个 `.rs`） |

窗口级断言的口径：浮层内容挂在窗口锚定层上，无头下拿不到内容元素的 `debug_bounds`
（同 `status_menu.rs` 记录的限制），所以测试只钉**视图自己的 `status_popup`**——
"点一下真的把开合状态翻过去"是这一层能钉住的事实；菜单/浮层的像素位置留给真机。
