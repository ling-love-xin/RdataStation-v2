---
name: rds-theme
description: RdataStation 主题系统：明暗配色 token 对照、产品语义角色注册与消费、主题资产加载与切换。新增/调整语义 token、修改配色或主题相关代码时使用。
---

# RdataStation 主题系统

> **版本勘误（2026-11-22 更新）**：本仓库 vendor 锁定的 **gpui-kit / gpui-base / gpui-component 已升到 0.10.0**
> （`gpui-fast` 0.1.17、`gpui-pre` 0.3.12；`Cargo.lock` 实测）。下文出现的 `0.6.1` / `0.7.x` / `0.8.x` / `0.9.x`
> 都是当时逐项实测留下的记录，**不是当前版本**；组件是否存在、签名与行为一律以 `vendor/` 下 0.10.0 源码为准，
> 本 skill 与 vendor 冲突时改 skill。
>
> 0.9.x → 0.10.0 必记两条：① `ThemeConfigColors` 键数 140 → **141**（新增 `list.highlight.foreground`），
> 改主题资产前先跑 `python tools/gen_theme_keys.py`，`crates/ui_guard/tests/workspace_ui_contract.rs` 守卫常量同步 141；
> ② 未被失效的保留子树在 `window.draw` 时被**原样重放**（不重跑 `render`/`paint`），改完状态要断渲染必须先 `window.refresh()`。
> 差异全量见 `docs/architecture/dependencies/core-packages-2026-11-22-upgrade-assessment.md` §2 / §11。
> 另：`component::IconName` 仍只是保留的旧子集，完整 Lucide 目录在 `gpui_kit::assets::IconName`
> （`Icon::new` 两种都收，经 `impl<T: IconNamed> From<T> for Icon`）。


设计文档：`docs/architecture/theme/theme-design.md`（设计意图）；**色值权威来源：`docs/architecture/theme/theme-tokens-complete.md`（明暗各 140 个已配 token / schema 现有 141 键，冲突以它为准）**；色卡预览：`docs/architecture/theme/theme-preview.html`。

## 布局灰度分层（核心骨架）

> 2026-10-12 对齐 VS Code Dark/Light Modern 灰阶骨架（来源 `docs/architecture/ui/vscode-ui-design-system.md` §5.4）；
> 品牌强调色（coral）保留。层级规则：**外层 chrome 比内容区暗**（暗色）——标题栏/侧栏/活动栏/状态栏/tab 栏同底 `#181818`，
> 编辑器/活动 tab/挖空槽 `#1F1F1F`，弹层 `#202020`；亮色 chrome `#F8F8F8`、编辑器白。

| 区域 | Dark | Light | 说明 |
| --- | --- | --- | --- |
| 编辑器背景 | `#1F1F1F` | `#FFFFFF` | 中央编辑区 |
| 侧边栏背景 | `#181818` | `#F8F8F8` | 左右侧边栏 |
| 活动栏背景 | `#181818` | `#F8F8F8` | 产品语义 token（与侧栏同底，靠激活条/图标区分） |
| 标题栏背景 | `#181818` | `#F8F8F8` | 标准字段 `title_bar.background` |
| 挖空槽背景 | `#1F1F1F` | `#FFFFFF` | 产品语义 token（比标题栏亮一档，内嵌感） |
| 状态栏背景 | `#181818` | `#F3F3F3` | 中性 chrome（**不是 coral**：`StatusBar` 组件文字硬编码 `muted_foreground`，珊瑚底配灰字仅 1.08:1，详见色板 §6） |

> 品牌主色 2026-11-01 起为 **coral-600 `#BC5340`**（light）/ coral-400 `#E8846F`（dark）。
> 旧 `#C25B46` 配白字仅 4.30:1 已作废。完整色阶见 `theme-tokens-complete.md` §2。

## 取色规则（硬约束）

- 标准字段：`theme.colors.<字段>`（`title_bar` / `title_bar_border` / `sidebar` / `sidebar_accent` / `border` / `background` / `popover` / `overlay` / `primary` 等，字段名对齐 gpui-kit `ThemeConfigColors`——0.6.1 → 0.7.0 字段集无变化（2026-10-02 实测）、0.7.0 → 0.7.1 亦无变化（2026-10-11 实测）；**当前 0.10.0 为 141 键**，0.9.x → 0.10.0 新增 `list.highlight.foreground`）
- 无专用字段的产品角色 → 产品语义 token（代码零裸色值）：

| 产品角色 | Dark | Light | 消费方 |
| --- | --- | --- | --- |
| `activity_bar.background` | `#181818` | `#F8F8F8` | 左右活动栏背景（与侧栏同底，靠激活条/图标区分） |
| `activity_bar.active_border` | `#FFFFFF` | `#333333` | 激活图标侧条 |
| `activity_bar.icon.active` | `#FFFFFF` | `#333333` | 激活图标色 |
| `activity_bar.icon.inactive` | `#858585` | `#616161` | 未激活图标色 |
| `title_bar.slot.background` | `#252526` | `#F3F3F3` | 标题栏项目挖空槽 |
| `quick_open.group.header` | `#3A3D41` | `#ECECEC` | Quick Open 分组头 |
| `search.match.background` | `#4A3F00` | `#FFF3C4` | 搜索命中文本底（导航连接行 / 对象行） |

## 主题资产与加载

- 资产：`assets/themes/rds-theme.json`（RDS Light / RDS Dark 两套）
- 加载：app 启动 `ThemeRegistry::watch_dir(themes_dir, cx, on_load)`（热更新）
- 切换：`Theme::change(mode, window, cx)`；命令 `ToggleThemeMode` 在 `crates/settings`，经 `SettingsService` 即时生效并持久化

## 主题方案（包）

- 一包 = 一个 Light + 一个 Dark + 一套产品 token，落在 `assets/themes/packs/<id>/`（子目录，registry 只扫第一层 json，不会注册）。
- 值域：`crates/settings/src/theme_pack.rs::BUILTIN`（当前 `rds` = 现役、`qinghua`）；默认 `rds`，行为与历史一致。
- 选择：设置页「外观 → 主题方案」（`appearance.theme_pack`）→ `settings::install_theme_pack_sink`
  → `crates/app/src/main.rs::apply_theme_pack_state` 重装「主题 + 产品 token」（只换一半会残留上一包的语义色）。
- 临时覆盖：环境变量 `RDS_THEME_PACK=<id>`（优先于设置值、不落盘，试色 / CI 用）。
- 审包：`python tools/theme_audit.py --theme assets/themes/packs/<id>/theme.json`（产品 token 自动取同目录；
  `--strict` 让不达标变成退出码 1）。批量审 8 包用 `python tools/audit_theme_packs.py`。
- **加一包 = 三件事**：目录两份 json 落 `packs/<id>/` → `BUILTIN` 加一档 → 审包到 0 不达标。
  **不需要**改装配代码，也不需要给产品 token 加"按包"维度：`ProductTokenSet` 是 `{light,dark}` 单表，
  `apply_from_str` 每次整表替换，换包不会残留上一包的产品槽（依据见 `theme-tokens-complete.md` §9）。

## 产品语义 token 消费（已落地）

0.6.1 / 0.7.0 / 0.7.1 的语义面（`SemanticThemeTokens` / `ColorTokens`）是**固定 18 角色**（`ColorTokens` 0.7.0/0.7.1 均 18 项；`SemanticThemeTokens` 23 项，2026-10-02 实测 0.7.0、2026-10-11 复核 0.7.1），装不下上表产品角色；因此落到独立资产 + 独立加载设施：

- **资产**：`assets/themes/product-tokens.json`（`light` / `dark` 各一映射，键名 = 上表角色名，值为 hex；缺失角色回退语义最接近的标准字段）
- **注册**：`crates/workbench_shell/src/product_tokens.rs`——`ProductTokenSet: Global`（`apply_from_str` / `apply_from_path` / `get(cx)`）；app 启动与主题目录热更新时调用（`crates/app/src/main.rs::attach_product_tokens`）。`settings` 侧 `pub use workbench_shell::product_tokens;` 重导，`settings::product_tokens::*` 路径不变
- **消费**（代码零 hex）：

```rust
settings::product_tokens::get(cx).activity_bar_background(cx.theme())
settings::product_tokens::get(cx).search_match_background(cx.theme())
```

- 角色→访问器：`activity_bar_background` / `activity_bar_active_border` / `activity_bar_icon_active` / `activity_bar_icon_inactive` / `title_bar_slot_background` / `quick_open_group_header` / `search_match_background`
- 消费方：`view.rs`（活动栏背景 / 激活条 / 标题栏挖空槽 / Quick Open 分组头）、`database/src/nav_view/primitives.rs::nav_name_highlight`（命中底色）
- **新增产品角色时必须同步改**：`product-tokens.json`（明暗两套）→ `TokenMap` / `ProductTokens` 字段 + `from_map` + 访问器（含回退）→ 消费方

## 检查清单

- 新增颜色一律先确认主题 JSON 已定义，代码零 hex
- 明暗切换后对照 `theme-preview.html` 核对：文字对比度（≥ 4.5:1）、选中态、hover、Quick Open 弹层
- **改色后跑** `python tools/theme_audit.py`：校验 schema 全部键覆盖（0.10.0 起 **141 键**，当前 `assets/themes/rds-theme.json` 缺 `list.highlight.foreground`，会报「已定义 140 / 141」）、对比度（**含 product-tokens 的 9 个产品角色**）、`clamp_alpha` 合规（选中态 α 超 0.2 会被 schema 静默压缩，表现为"选中看不见"）
- **改任何 crate 的视图代码后跑** `cargo test -p rds-ui-guard`：全工作区守门（25 个 crate，不只 workbench/insight）。口径是「冻结基线、只拦新增」——存量命中登记在 `BASELINE` 里（多为 `ui.rs` 的合法常量定义），**命中数上升即失败**，新增豁免必须同步上调基线并写明理由
- **gpui-kit 升级后跑** `python tools/gen_theme_keys.py`：重建 `assets/themes/theme-keys.json`（启动期键名白名单）。键名写错是静默失败（无 `deny_unknown_fields`），未知键会让该 token 回退默认蓝主题
- `overlay` 是**一键两用**（模态遮罩 + Quick Open 遮罩，无 `scrim` 键可拆档），改它前先看色板 §4.1

## 文字 × 底面对照表（WCAG，2026-12-01 对 `assets/themes/rds-theme.json` 实测）

口径：只读主题资产；半透明底（如 `list.head.background` 的 `#252526CC`）先按 alpha 混合到同主题 `background` 再算相对亮度。单元格 = **亮 / 暗**，`✗` = 低于 4.5:1（12px 正文不合格），`!` = 3.0–4.5（只够大字号/图标）。复算脚本 `.rds/tmp/contrast_matrix.py`（过程产物，不入库）。

| 文字色 | background | muted | list | list.head | group_box | sidebar | popover |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `foreground` | 12.63 / 10.26 | 11.39 / 6.80 | 12.63 / 10.26 | 12.10 / 9.78 | 11.59 / 11.16 | 11.90 / 11.06 | 12.63 / 10.15 |
| `muted_foreground` | 5.10 / 4.77 | **4.60 / 3.16 ✗** | 5.10 / 4.77 | 4.89 / 4.55 | 4.68 / 5.19 | 4.80 / 5.14 | 5.10 / 4.72 |
| `primary` | 4.72 / 6.25 | **4.25 ✗ / 4.14 ✗** | 4.72 / 6.25 | 4.52 / 5.95 | **4.33 ✗ / 6.80** | **4.44 ✗ / 6.73** | 4.72 / 6.18 |
| `danger` | 6.47 / 4.61 | **5.83 / 3.06 ✗** | 6.47 / 4.61 | 6.20 / **4.40 ✗** | 5.93 / 5.02 | 6.09 / 4.97 | 6.47 / 4.56 |
| `warning` | 4.92 / 8.47 | **4.44 ✗ / 5.61** | 4.92 / 8.47 | 4.72 / 8.07 | 4.52 / 9.21 | 4.64 / 9.12 | 4.92 / 8.37 |
| `success` | 5.02 / 9.04 | 4.52 / 5.99 | 5.02 / 9.04 | 4.81 / 8.62 | 4.60 / 9.84 | 4.72 / 9.74 | 5.02 / 8.94 |
| `info` | 6.70 / 8.29 | 6.04 / 5.49 | 6.70 / 8.29 | 6.42 / 7.90 | 6.15 / 9.02 | 6.31 / 8.93 | 6.70 / 8.20 |

三条可直接照用的结论：

1. **`muted` 面只配 `foreground`**：`muted_foreground` 暗色 3.16、`primary`/`danger` 暗色 3.06–4.14，全部不合格；对话框把选项卡内容区定在 `muted` 就是这个坑（`connection_dialog` 踩过三处，`1c2a9779` 修的）。
2. **语义色不当小字号正文**：`danger` / `primary` / `warning` 在 `muted` / `list.head` 面上普遍 < 4.5；语义色留给图标、描边、圆点，正文走 `foreground`（明暗都 ≥ 6.8）。
3. **`primary` 文字只在 `background` / `list` / `popover` 上安全**，亮色其余面 4.25–4.44 一律不够。

## 内联提示条口径（页面内一句/一块反馈用哪个）

| 场景 | 用 | 不要 |
| --- | --- | --- |
| 整块无数据（列表空、搜索无结果） | `empty::Empty`（标题 + 说明两槽） | 一条灰字 + 大留白 |
| 行内/列表内一句提示（如草稿列表空行） | 纯文本 `text_xs` + `muted_foreground`，**底必须是 `background` / `group_box` / `sidebar`** | 压 `muted` 面（暗色 3.16） |
| 行内状态点 / 强度档（如密码强度三点） | 语义色只给**圆点**（`danger` / `warning` / `success`），档位字 `text_xs` + `foreground`；未点亮圆点用 `border` | 语义色当档位字（压 `muted` 暗色 < 4.5）；空值画灰点占位 |
| 需要语义级告警（断链、失败原因） | 自绘卡片：语义色只给图标 + 描边，正文 `foreground`，卡片底给 `background` | 语义色通铺文字（暗色跌破 4.5） |
| 底部固定高度反馈条（结果行） | 自绘复合结构（摘要 + 可展开详情 + 操作按钮），占位高度用 `ui::DIALOG_HINT_PLACEHOLDER_HEIGHT` | `alert::Alert`（见下） |

**密码强度判档口径**（唯一实现在 `connection_dialog/helpers/password_strength.rs`）：空值不出提示；长度 < 8 或缺字母/数字/符号任意两类以上 → 弱；≥ 12 且三类齐全 → 强；其余（≥ 8 且至少两类）→ 中。改规则时同步该文件头注释与本节。

**`alert::Alert` 当前不释放**（台账 `core-packages-2026-12-01-upgrade-assessment.md` §5.9 记 R3）：vendor 0.10.0 `alert.rs::render` 只有 `icon` / `title` / `message` / `on_close` 四个槽、没有子元素槽，且强制 `w_full()` + 固定内距（Small 档 12/8px）+ **整块 `AlertVariant::fg` 语义色文字**：
- 结果行要「摘要 + 可展开详情（可滚动）+ 详情/复制两个按钮」，装不下；整块语义色文字还会推翻第 2 条结论。
- 网络页断链卡是横向通路行内的紧凑节点（`text_xs` 两行、随链路排布），`w_full()` 会把通路线撑开、破坏行高断言。
- 复核触发条件：上游给 `Alert` 加子槽或可定制内距/宽度（0.11/0.12 公开面未见）再评估。

## 对话框 surface 词表（`connection_dialog` 口径，新面板照抄）

| 位置 | 用 | 别用 |
| --- | --- | --- |
| 选项卡内容面 / 表单区 | `muted`（正文必须 `foreground`） | `background`（与弹层底同色，分不出层级） |
| 侧栏正文（列表容器底） | `list` | `muted` |
| 侧栏列表表头 / 分隔条底 | `list.head.background` | `border` 当填充 |
| 块头（分组标题条） | `group_box`（明暗都比正文暗一档） | `muted`（暗色比正文亮，辅助文字只剩 3.16） |
| 内嵌卡片 / 需要"凸出"的块（如断链卡） | `background` | 半透明遮罩色 |
| 下拉、浮层、Popover 内容 | `popover` | `overlay` |
| 行选中 / 悬停 | `list_active` / `list_hover` | **`sidebar_accent`**（只属侧栏选中态，对话框内禁用） |

## 禁用态覆盖清单（新增控件前逐条打勾）

1. 每个可交互控件都吃一个**统一禁用源**（本模块是 `form_disabled`，如「未选类型 / 未选驱动」），逐控件 `.disabled(...)`：`Button`、`Input`（本体方法，不是 `Disableable`）、`Switch`、`Select`、明细折叠按钮。
2. 条件禁用要叠在统一源上，别另起一个开关：本模块的 `ssl_disabled = form_disabled || !ssl_on`、`uri_editable` 反向禁用 host/port/db 三件套就是模板。
3. 自绘可点元素先换语义控件——换完才有 hover / 焦点 / 键盘 / disabled 四件套（`Button` 激活在 **KeyUp**）。
4. 禁用外观只降文字/图标到 `muted_foreground`，**不要 `.opacity()` 糊整块**：透明度叠在既有底色上，暗色会把对比度压到 3 以下且不可预测。
5. 验收断言：降级路径（未选类型 / 无驱动 / 断链）走 `connection_render_matrix::dialog_state_matrix_renders_on_degraded_path`，改禁用逻辑后必跑。
