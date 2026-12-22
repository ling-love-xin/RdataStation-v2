# 独立窗口标题栏统一

> 2026-12-23。起因：用户反馈「弹出的真实窗口都没有标题」。

## 为什么独立窗口看不见标题

不是「忘画」，是**系统标题栏被主动藏掉、自绘那层又没画成标题**：

1. 所有独立窗口都走 `TitleBar::window_options()`（`vendor/gpui-component/src/title_bar.rs`），
   它把 `titlebar.appears_transparent` 设成 `true`。这个字段的语义是「隐藏系统标题栏，
   好让应用自绘」（`gpui-pre/src/platform.rs`：*Should the default system titlebar be hidden
   to allow for a custom-drawn titlebar?*）；Windows 后端据此算 `hide_title_bar`
   （`gpui-pre-windows/src/window.rs`），原生标题栏不画。
2. `Root` 也不补标题（`gpui-base/src/root.rs`）。于是标题完全取决于各窗口把 `TitleBar` 画成什么样。
3. 改造前是两套写法：
   - **规范**（4 处）：`.h(rems(TITLE_BAR_HEIGHT))` + `.pl_2p5()` + `.bg(theme.colors.title_bar)`
     + 图标 + `text_sm` / `SEMIBOLD` 标题 + `text_xs` 副标题；
   - **裸写**（8 处）：`TitleBar::new().child(一行 div)`，字重常规、无图标、字号不统一
     （有的 `text_sm`、有的继承 16px），视觉上就是「一行小字」，不像标题栏。
4. 另有一处真相不一致：窗口名（HWND / 任务栏 / Alt-Tab）与窗口内自绘文字**各写一遍**，
   出现过「任务栏叫『引擎能力』、窗口里写『能力扩展』」这类分叉。

## 统一后的形态

组件在 `crates/workbench_shell/src/window_title.rs`，两个入口：

```rust
// 画在窗口里
WindowTitleBar::new(title)          // impl Into<SharedString>
    .icon(IconName::Database)       // impl Into<assets::IconName>，16px
    .subtitle("一行说明或当前对象")  // text_xs / muted / 超宽省略
    .right(some_button)             // 窗口控制按钮左侧的唯一动作槽

// 开窗选项：任务栏名与上面那个 title 同源
let mut options = workbench_shell::window_title::window_options(title);
```

规范：

- 高度 `workbench_shell::ui::TITLE_BAR_HEIGHT`（2.75rem = 44px），底色 `theme.colors.title_bar`，
  下缘 `/` 渐变由 `TitleBar` 自己画 —— 不要在外面再叠 `border_b`。
- 标题字号 `text_sm` + `SEMIBOLD` + `foreground`；副标题 `text_xs` + `NORMAL` + `muted_foreground`。
- 图标用 `gpui_kit::assets::IconName`（完整目录）。`gpui_kit::component::IconName` 是子集，
  且只有 `component → assets` 单向 `From`，所以组件签名收 `impl Into<IconName>`，两边都传得进。
- **窗口名只写一次**：`window_options(title)` 与 `WindowTitleBar::new(title)` 必须吃同一个文案
  （同一 `tr()` key 或同一 `format!` 结果）。不要再手写 `options.titlebar.title`。
- 组件单测 `window_options_title_matches_title_bar_title` 守着这条同源关系，以及
  「`appears_transparent == true`」这个自绘前提。

## 覆盖清单（改造后）

| 窗口 | 入口文件 | 标题 |
| --- | --- | --- |
| 主窗 | `crates/app/src/main.rs` + `workbench/src/view/dock.rs` | `RdataStation`（标题栏左侧是 logo 槽，按 `rds-layout` 规格不写文本标题） |
| 设置 | `workbench/src/view/actions.rs` + `settings/src/settings_page.rs` | 设置 |
| 方言转换 | `app/src/sql_translate.rs` | 方言转换（副标题 `源 → 目标`） |
| 血缘 | `app/src/sql_lineage_window.rs` | 血缘（副标题 选区 / 整篇文档） |
| 解释查询 | `app/src/sql_explain_window.rs` | 解释查询（副标题 real / plan） |
| 能力扩展 | `workbench/src/components/engine_capabilities.rs` | 能力扩展 |
| 数据源设置 | `workbench/src/components/registry_settings.rs` | 数据源设置 |
| 密钥 / 秘密表单 | `workbench/src/components/cred_manager.rs` | 密钥；增加 / 修改秘密 · 种类 |
| 添加数据源 | `workbench/src/components/add_source/window.rs` | 添加数据源（右侧槽：加源向导） |
| 源登记表单 | `workbench/src/components/add_source/source_form_window.rs` | 源登记 · 新增 / 编辑 |
| 文件源表单 | `workbench/src/components/add_source/file_form_window.rs` | 文件源 · 新增 / 编辑 |
| 解锁窗 | `workbench/src/unlock.rs` | **例外**：保留系统原生标题栏（`TitlebarOptions::default()`，`appears_transparent = false`） |

解锁窗为什么例外：它是启动第一段的门禁窗（440×250），自绘一层 44px 标题栏会挤掉口令输入区的
垂直空间，而它没有「窗口内标题 + 顶部动作」的诉求，系统标题栏已能显示名字并拖动关闭。
若将来它需要和外层同款外观，按本文件同一套接进来即可。

## 验证

```powershell
cargo check -p rds-workbench-shell -p rds-workbench -p rds-app -p rds-settings
cargo test  -p rds-workbench-shell --lib window_title
cargo test  -p rds-ui-guard
```

真机点验（本环境未做，用户禁止擅自启动 GUI）：逐个打开上表窗口，确认 ①窗口内有标题文字、
②任务栏 / Alt-Tab 名字与之一致、③拖拽与 ─ □ ✕ 可用。
