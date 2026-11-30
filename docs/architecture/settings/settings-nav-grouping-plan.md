# 设置页导航分组 + 资源域并入：改动任务书

状态：**侧栏 6 组 17 页已落地并验证**；第二轮页内分组整理 3 刀落地（含预览页，见 §8）；
第三轮说明收敛 3 刀落地（见 §8.4）；遗留见 §6 / §8.5
更新：2026-12-01（第三轮：行内说明 77→21、页级说明压成一句、独立预览窗口）

## 1. 目标与边界

把设置页从「14 节平铺一列」改为「组 → 页 → 节内组」，并把原先挂在配置中心的
认证 / 网络 / 环境 / 密钥来源收进设置页，形态参照 dbflux 0.11.1 的 `network` 组。

**业务层不动**（已核证）：不碰 `rds-store`、`global.db` 表结构、引用计数、AES 密文、
`ManagerWorkspace` 的增删改逻辑、连接执行与 `probe`。改动只落在视图 / 装配层，
加一处 vendor 侧栏能力。

## 2. 现状诊断（已实测）

1. **项数失衡**：`result_panel` 40 项对 `logging` 1 项，平铺后侧栏长度差 40 倍。
2. **顺序即登记顺序**：侧栏页序 = `registry::sections()` = `entries/mod.rs::all()` 的
   extend 顺序；要调顺序就得重排登记表，还牵着 `sections_are_contiguous` 契约。
3. **术语分裂**：`resources` 的 `section_label` 是「资产库」，`page_description`
   写的是「资源库历史保留、排序与分组」。

**勘误（本次实测）**：导航节是 **14 个**，不是 15 个。`scratchpad`（草稿箱）是纯
`SettingEntry::Module` 节——`sections()` 只收 `page_rows()`（非 Module）的节，
它不进导航（强行列进来会渲染一个空页）。第一版分组表误把它列进「系统」组，
被新增的 `every_group_member_exists` 测试当场拦下。

## 3. 目标信息架构：6 组 17 页

| 组 | 叶（section id + 显示名） | 项数 |
|---|---|---|
| 界面 | `appearance` 外观 · `layout` 布局 | 7 + 4 |
| 编辑器与 SQL | `editor` 编辑器 · `sql_analysis` SQL 分析 · `sql_format` SQL 格式化 | 16 + 3 + 12 |
| 结果与分析 | `result_panel` 结果集面板 · `insight` 洞察 · `resources` 资产库 | 40 + 6 + 4 |
| 数据源 | `navigator` 数据源导航 · `connection` 连接默认值 · `projects` 项目 | 15 + 2 + 2 |
| 系统 | `notifications` 通知 · `startup` 启动 · `logging` 日志 | 11 + 2 + 1 |
| 资源 | `auth` 认证档案 · `network` 网络链路 · `env` 连接环境 | 面板型（无 SettingSpec） |

**登记顺序不变**：分组是独立静态表 `registry/nav_groups.rs`，`sections()` 的返回顺序
与契约测试都不受影响。侧栏页序改用 `ordered_sections()`（按组重排，集合不变）。

**`resources`（资产库）归「结果与分析」，不归「数据源」**（2026-11-30 用户口径修正）：
它管的是**归档模块**——`crates/analytics_resource`（「资产库 / 分析存档」）的四项设置：

| 设置项 | 实际作用 |
|---|---|
| `resources.keep_versions` 全局表版本保留 | 表型资产每版一张表，升级后留几张（`prune_version_tables`） |
| `resources.default_sort` 默认排序 | 资产列表排序，含「归档时间」这一列 |
| `resources.collapsed_groups` 分组折叠状态 | 按项目分开存 |
| `resources.default_group` 默认分组 | **归档时**预选哪个分组（`ArchiveDialogSeed::group_id`） |

即：这里的「资产」是**归档出来的分析产物（表 / 文件）**，与数据源资源库（连接 / 认证 /
网络）不是同一件事。原先把它和 `navigator` / `connection` 摆在一起，是拿「资源库」这个
同名词把两个模块的错误拼在了一起。

`connection`（连接默认值）留在设置页：它管新建连接的默认超时与传输安全，不是资源条目。

**资源组只有三叶，没有「密钥来源」**：`docs/architecture/connection/scope-and-reuse-rules.md`
§9 U2 定「不做第四类『密钥来源』资源、不引入这一层、不加第四格选择器」——凭据只经认证
档案解析（`kss://auth/<id>/<field>`）。配置中心整页上那第四格是**加密档选择**
（机器绑定 / 系统凭据 / 主密码），是存储加密策略而非可复用资源，不进设置侧栏。
同一份铁律 §9 U3 另拒的「运行环境」是编辑器 LSP（`crates/editor/src/view/manage_env.rs`
的 `script_environments`），与本处「连接环境」（`environments` + `environment_policies`）
是两件事。

## 4. 落地记录

### 第一刀：vendor 侧栏「页归组」——已完成

| 文件 | 改动 |
|---|---|
| `vendor/gpui-component/src/setting/page.rs` | `SettingPage` 加 `nav_group: Option<SharedString>` + builder；`None` 时行为与旧版逐像素一致 |
| `vendor/gpui-component/src/setting/settings.rs` | 新增 `sidebar_items()`：按**连续**同组名聚合出组节点；`render_sidebar` 改为调它；`SettingsFilter::new` 支持组名命中保留整组（与 dbflux `group_matches` 同口径） |
| `vendor/gpui-component/src/sidebar/menu.rs` | `SidebarMenuItem` 加稳定 `key` + `element_id()`；组节点/页节点不再依赖位置索引做 id |

为什么加 `key`：`SidebarMenu::render` 原来用「父 id + 下标」生成子项 id，`use_keyed_state`
把展开态按 id 存。搜索过滤会改变列表长度，下标复用会让「系统」组的折叠态滑到别的组上。

**验证**：`cargo check -p gpui-component` 通过（仅既有 `enum-iterator` unused-dependency 警告）。
未跑 `gpui-component` 的单元测试（该 vendor crate 无侧栏相关测试；行为回归靠 §5 的
设置页冒烟测试与 `rds-workbench` 的 `ui_contract`）。

### 第二刀：14 节打标 + 分组表——已完成

| 文件 | 改动 |
|---|---|
| `crates/settings/src/registry/nav_groups.rs`（新增） | `NAV_GROUPS` 静态表 + `group_of()` + `ordered_sections()`；4 个测试：成员存在、集合不变、不重复归组、组内连续 |
| `crates/settings/src/registry/mod.rs` | `pub mod nav_groups;` |
| `crates/settings/src/skeleton.rs` | 建页改用 `ordered_sections()`；`SettingPage::nav_group(tr(group))`；`page_index_for` 同步按新顺序查 |
| `crates/settings/src/skeleton.rs`（测试） | `page_index_lands_on_the_requested_section` 的期望改取 `ordered_sections()`（原取 `sections()`，重排后断言必然错） |
| `crates/settings/src/settings_page.rs` | 模块头注释的分节来源同步 |

**组内连续性**由 `groups_are_contiguous_in_ordering` 测试守住：侧栏按「连续同组」聚合，
一旦某组被别的组隔断就会长出两个同名节点，这个测试会先失败。

**验证（第二刀落地时的基线）**：`cargo test -p rds-settings --lib` → 54 passed / 0 failed；
`cargo test -p rds-workbench --test ui_contract -j 1` → 10 passed / 0 failed。
（第三刀后的最终数字见 §5，计数已增至 56。）

> 编译环境注记：`cargo test -p rds-workbench` 默认并行度下 `rds-database` 会以
> `0xc0000409 STATUS_STACK_BUFFER_OVERRUN` 中断（`.cargo/config.toml` 已抬 `RUST_MIN_STACK`
> 仍复现），`-j 1` 可稳定通过。与本次改动无关（该 crate 未动）。

## 5. 第三刀：3 个资源叶子——已完成

原先挂在配置中心的三域（认证档案 / 网络链路 / 连接环境）现在是设置页第 6 个组
「资源」下的三页，排在「系统」之后。

> **初版做成了四叶，第四叶「密钥来源」已被撤掉。** 依据是
> `docs/architecture/connection/scope-and-reuse-rules.md` §9 U2：不做第四类
> 「密钥来源」资源、不引入这一层、不加第四格选择器。凭据只经认证档案解析
> （`kss://auth/<id>/<field>`）；配置中心整页上的第四格是**加密档选择**
> （机器绑定 / 系统凭据 / 主密码），属于存储加密策略，不是可复用资源。
> 用户最初的原话也只点了三个：「认证，网络，环境，这些能否也进入此中」。

| 文件 | 改动 |
|---|---|
| `crates/settings/src/registry/nav_groups.rs` | 新增 `RESOURCE_GROUP` + `RESOURCE_SECTIONS`（3 叶的 id 与显示名）+ 测试 `resource_sections_do_not_collide_with_registry`（防与登记表节 id 撞车）；`resources` 从「数据源」组挪到「结果与分析」组 |
| `crates/settings/src/settings_page.rs` | 新增类型 `PanelRenderWithNotify`（多一个 `notify` 参数）；`SettingsHost` 加 `auth_panel` / `network_panel` / `env_panel` 三个字段 |
| `crates/settings/src/fields.rs` | 新增 `panel_item_with_notify(render, notify)`：装配期把设置页自己的 notify 绑进渲染闭包 |
| `crates/settings/src/skeleton.rs` | `build` 在 14 页之后追加 3 页（`nav_group("资源")`）；`page_index_for` 增加「14 + 资源索引」分支；`page_description` 补三句总览 + 改写 `resources` 的归档口径；新增测试 `resource_pages_sit_right_after_the_registry_sections` |
| `crates/connection_dialog/src/components/config_center.rs` | 新增 `render_body(&self, notify, window, cx)`：只出域正文，去掉左域导航 / 面包屑 / 三格统计 |
| `crates/workbench/src/view/actions.rs` | `open_settings_at` 注入三个面板（每域一个懒建槽） |

三处设计取舍及理由：

1. **三个页恒在，宿主没注入时给一句占位**。若「按宿主状态决定建不建页」，
   `page_index_for` 就得知道宿主装了什么、侧栏页号会随装配状态漂移。页恒在换来
   稳定的「14 + 索引」映射，代价只是一个几乎不可能出现的占位分支。
2. **每域一个懒建槽（`Rc<RefCell<Option<Rc<ConfigCenterPage>>>>`）**。
   `ConfigCenterPage::new` 会立刻读一次表算引用计数（导航 chip 的数字）。打开设置时
   把三张表全扫一遍没有理由，改到「点开该页」那一帧才建。槽同时保证同一次设置窗口
   会话里来回切页不重置正在编的表单。
3. **`ManagerKind` 保持三值不动**。三个资源叶恰好一一对应 `Auth` / `Network` / `Env`，
   不需要新造枚举值，也不需要 `open_vault()` 这类跨视图跳转——这正是撤掉第四叶之后
   顺带消掉的复杂度。

**验证**（本次实测，工作树完整态）：

| 命令 | 结果 |
|---|---|
| `cargo check -p rds-settings -j 1` | 通过，无警告 |
| `cargo check -p rds-connection-dialog -j 1` | 通过，无警告 |
| `cargo check -p rds-workbench -j 1` | 通过，无警告 |
| `cargo test -p rds-settings --lib -j 1` | **56 passed / 0 failed**（第二刀 54 + 本轮 2） |
| `cargo test -p rds-workbench --test ui_contract -j 1` | 10 passed / 0 failed |

> 编译环境注记（本轮新增一条）：把三个 crate 放进**同一条** `cargo check` 时，
> rustc 在 `TyCtxt::mk_args` / `DroplessArena::grow` 处 `rust_oom` 崩溃
> （`0xC00000FD` 栈溢出），与代码无关；拆成单 crate + `-j 1` 即可。上一轮
> `cargo test -p rds-workbench` 的 `0xc0000409` 同为环境问题。

## 6. 取舍（已定）与遗留

**已定**：

- **notify 接线**走「扩展签名」而不是「给 `ConfigCenterPage` 建包装实体」：
  新增 `PanelRenderWithNotify` + `fields::panel_item_with_notify`，`projects_panel`
  那条老路径（`PanelRender`）保持原样不动。理由：包装实体要额外持有 `Entity`、
  多一层生命周期，而本质只是转交一个回调。
- **`render()` 保留**，另加 `render_body()`。配置中心整页与设置页内嵌同时存在，
  共用同一份 `manager_panel_ui`，不复制面板体。
- **侧栏显示名取「网络链路 / 连接环境」**（`domain_meta` 里叫「网络代理 / 环境策略」）。
  两套说法并存，靠 `page_description` 写清各域实际内容兜住，不靠名字猜。
- **`resources` 的口径已统一为归档**：页名沿用登记表的「资产库」，`page_description`
  改为「归档（资产库）：表型资产的版本保留、资产列表排序、分组折叠与归档时预选分组」。
  不再出现「资源库」这个会与数据源资源库混淆的词。

**遗留（未做，需另行拍板）**：

1. **入口归属**：独立「配置中心」Dock 常驻 tab 与连接对话框的「管理」按钮都还在，
   于是同一时刻可能存在两份 `ConfigCenterPage` 状态（Dock 里一份、设置窗里一份）。
   两者都读同一张 `global.db` 表，写路径一致，所以不会看到陈旧数据；但**同一张表
   在两个视图里各有一份未保存的表单**这种冲突是可能的。推荐收敛为单一入口
   （撤 Dock tab），但那会动 Dock 注册与 `workspace.rs` 的常驻页装配，需单独授权。
2. **加密档选择没有归宿**：撤掉「密钥来源」页后，机器绑定 / 系统凭据 / 主密码三档
   仍只在配置中心整页里能改。按铁律它不该是可复用资源，但它作为一项**本机存储策略**
   是否该在设置页有个位置（例如放在「系统」组下的「安全」节），铁律没覆盖，需你定。

## 7. 明确不做

- 不重排 `entries/mod.rs` 登记顺序，不动 126 个 SettingSpec。
- 不搬 `resources` / `connection` 两节到独立资源库页（前者是归档模块，后者是连接默认值）。
- **不做「密钥来源」第四类资源、不加第四格选择器**（铁律 §9 U2）。
- **不把「运行环境」（编辑器 LSP）当连接资源**（铁律 §9 U3）。
- 不动 `ConnectionScope` 三值枚举的迁移（数据源线的事，另案）。
- 不动工作树里已有的在途改动（`result_panel/grid/header.rs`、`rowset.rs`、
  `workbench/components/data_objects/layout.rs`）。

## 8. 第二轮：页内分组整理（2026-12-01）

第一轮把「侧栏」理顺到 6 组 17 页；第二轮处理**页内**：同一页里若干组之间的
标题、顺序与薄卡（1 项单独成卡）。

### 8.1 实测基线（解析 `entries/*.rs`，非估计）

登记 126 个 `SettingSpec`，其中 11 个 `entry: SettingEntry::Module`（navigator 7、
resources 2、projects 1、scratchpad 1）不参与页面渲染（`registry::page_rows()` 过滤），
**页面可见 115 行**。

| 页（section） | 可见项 | 组数 | 组（标题 + 项数） |
|---|---|---|---|
| 外观 `appearance` | 7 | 2 | 主题与语言 4 / 窗口与标签栏 3 |
| 布局 `layout` | 4 | 1 | 单组（无组标题，页级 description 兜住） |
| 编辑器 `editor` | 16 | 3 | 编辑行为 11 / 新文档默认值 4 / 执行 1 |
| SQL 分析 `sql_analysis` | 3 | 1 | 单组（**页级 description 缺**） |
| SQL 格式化 `sql_format` | 12 | 3 | 排版 8 / 忽略标记 2 / 保存与运算符 2 |
| 结果集面板 `result_panel` | 40 | 4 | 数据与显示 7 / 选择与操作 8 / 布局 5 / 类型样式 20（矩阵） |
| 洞察 `insight` | 6 | 1 | 单组 |
| 资产库 `resources` | 2 | 1 | 单组 |
| 数据源导航 `navigator` | 8 | 2 | 名称与标签 4 / 行内信息 4（`filter` 组 7 项全是 Module，不渲染） |
| 连接默认值 `connection` | 2 | 1 | 单组 |
| 项目 `projects` | 1 | 1 | 单组 |
| 通知 `notifications` | 11 | 4 | 静音（全局）2 / 弹出与消失 4 / 系统通知 4 / 同类合并 1 |
| 启动 `startup` | 2 | 1 | 单组 |
| 日志 `logging` | 1 | 1 | 单组（另有 2 个动作行） |
| 认证档案 / 网络链路 / 连接环境 | — | — | 面板型，无 SettingSpec |

> **勘误**：第一版解析把 `group_label: Some("…")` 判成了 `None`（正则只认裸字符串），
> 一度得出「12 个组无标题」，并据此写了整改项。修正解析后实测——**多组页的组标题是全的**
> （编辑器 3 组、结果集 4 组、导航 2 组、通知 4 组都有标题）。单组页
> （布局 / SQL 分析 / 洞察 / 资产库 / 连接默认值 / 项目 / 启动 / 日志）没有组标题，
> 那是单组页的正常形态，不是缺陷。

由此真正可挑的两点（不是审美判断）：

1. **薄卡**：`editor/exec`「执行」1 项（脚本执行超时）、`notifications/merge`「同类合并」
   1 项、`logging` 整页 1 项（+2 动作行）、`projects` 1 项。都是 1 项自成一张卡。
2. **页级描述缺一处**：`sql_analysis` 在 `page_description` 的 `match` 里没有分支，
   页头是空白。

### 8.2 已落地（3 刀，均通过 `cargo test -p rds-settings --lib -j 1` → 56 passed）

| # | 提交 | 改动 | 效果 |
|---|---|---|---|
| 1 | `9dca4637` | `appearance.rs`：`tab_bar_max_width` / `tab_bar_variant` / `window_material` 三条的 `group` 统一为 `chrome`、`group_label` 统一为「窗口与标签栏」 | 外观页 3 组 → 2 组，消掉「窗口材质」1 项薄卡 |
| 2 | `0cbd79f3` | `sql_format.rs`：12 条从 `group: "sql_format"` + `group_label: None` 拆为 `sql_layout`「排版」8 / `sql_ignore`「忽略标记」2 / `sql_behavior`「保存与运算符」2 | 全站最长单组（12 行平铺）变成 3 个有标题的组合组 |
| 3 | `2d9a5203`（cherry-pick 自 `d1bc0896`） | `skeleton.rs`：`page_index_for` 旁的注释「资源域四叶」→「三叶」 | 注释与 `nav_groups::RESOURCE_SECTIONS`（3 叶）一致 |

分组契约（`registry/mod.rs` 的 `groups_are_contiguous_and_consistently_named`）全程未破：
同节内组必须连续、同 `(section, group)` 的 `group_label` 必须一致、`page_groups()`
顺序 = 登记顺序、多分组节的每组必须有标题。

### 8.3 设置页预览（`prototypes/settings-preview.html`）

**用途**：在不启动应用、不改生产 UI 的前提下，把「侧栏 6 组 17 页 + 页内分组」按
真实登记数据渲染出来，用于评审分组是否还乱。

- 数据来源：`crates/settings/src/registry/entries/*.rs` 的 115 条可见行（含 `group` /
  `group_label` / `label` / `hint` / `kind` / `default_json` / `disabled`）、
  `nav_groups::NAV_GROUPS` + `RESOURCE_SECTIONS`、`skeleton::page_description`。
- 复刻了三处渲染层行为，避免预览与真实界面不符：`result_panel` 的
  对齐 / 着色 / 背景 / 字体 → 一张「类型样式」矩阵（20 项）；`layout` 与 `sql_format`
  首组顶部的预览卡；`navigator` / `logging` 的「操作」组（动作行）。
- 组标题缺失的组显式标「（无分组标题 · group_label: None）」——这正是 8.1 的问题 1，
  预览页把它暴露出来，而不是用推断标题掩盖。
- 交互：点组折叠、点页切换、搜索（页名 / 组名 / 项文案）、明暗切换；控件只是示意，
  不写 `settings.json`。
- 生成脚本：`.rds/tmp/gen_settings_preview.py`（过程脚本，不入库）；模板
  `prototypes/_settings-preview.tpl.html`，改动登记表后重跑脚本即可刷新。

### 8.4 第三轮：说明收敛 + 独立预览窗口（2026-12-01，3 刀）

**问题**：117 条 `SettingSpec` 里 77 条 `hint_inline: true`，其中相当多是把开发注释漏进了 UI
（"sqlx 与 tokio-postgres 默认都先试 TLS""对应 TabVariant 五态"）。而标题与说明同字号
（`item.rs:300` 与 `item.rs:305` 都用 `text_sm()`），说明又用更弱的 `muted_foreground`，
叠加起来就是"每行两句、整页灰一片"。

| # | 提交 | 改动 | 效果 |
|---|---|---|---|
| 1 | `87192c7b` | 新增 `crates/settings/examples/preview.rs`（134 行） | `cargo run -p rds-settings --example preview -- <section>` 起独立窗口；宿主桥 8 个字段全 noop，认证 / 网络 / 环境 / 项目四页显示宿主占位，不动生产 UI |
| 2 | `f7d78ff3` | 9 个 `entries/*.rs`：`hint_inline` **77 → 21** | 56 条转 HoverCard；文案一字未改，信息不丢，只从常驻降级为悬停 |
| 3 | `c8bf90ee` | `skeleton.rs` 8 处 | 删 3 条组说明（项目列表 / 当前项目设置 / 结果集 `data` 组）、缩 1 条（类型样式）、精简 4 条 `page_description`（projects / resources / sql_format / auth） |

**保留行内说明的四条判据**（其余一律转悬停）：① 术语需解释；② 有非直觉副作用；
③ 关键边界值（0 / 空 / 继承）；④ 能力当前不可用。

- ① 术语：`connection_defaults.lan_disable_tls`、`sql_analysis.predicate_pushdown`、`sql_analysis.hover_scope`
- ② 副作用：`resources.keep_versions`、`navigator.global_mask`、`sql_format.ignore_node_comment_text`、`sql_format.ignore_file_comment_text`
- ③ 边界值：`connection_defaults.connect_timeout_ms`、`insight.memory_limit_mb`、`insight.statement_timeout_ms`、`insight.max_temp_size_gb`、`navigator.saved_views`、`navigator.visible_databases`、`resources.collapsed_groups`、`result_panel.number_format`
- ④ 不可用：`editor.inline_completion`（全库唯一 `disabled: true`；`fields.rs:80` 的 disabled 分支会用「该能力已预留，尚未启用」盖掉原说明，故它必须留着 `hint_inline`）
- 其余保留项属"标题不足以判断"：`editor.indent_folding`、`editor.fold_open_keywords`、`editor.fold_close_keywords`、`scratchpad.toolbar`、`sql_analysis.semantic_diagnostics`

**说明为什么是浅灰**（实证，不是设计意图）：`vendor/gpui-component/src/setting/` 三处写死
`text_sm().text_color(cx.theme().muted_foreground)`——行 `item.rs:305-306`、组 `group.rs:129-131`、
页 `page.rs:301-303`；**标题也是 `text_sm()`**（`item.rs:300`），两者只靠颜色分层。
本项目 `assets/themes/rds-theme.json`：Light `muted #6E6E6E` / `fg #333333` / bg `#FFFFFF`；
Dark `muted #8A8A8A` / `fg #CCCCCC` / bg `#1F1F1F`。WCAG 实测对比度：Light muted 5.10:1、
title 12.63:1；Dark muted 4.77:1（对 #1F1F1F）/ 4.72:1（对 #202020）、title 10.26:1。
即**颜色合规（过 AA 4.5）但只有标题的约 40%**，再叠加同字号与条目数量，才有"灰一片"的观感。

可选改法（均未执行，待拍板）：① 说明降为 `text_xs()`、颜色不动——靠字号分层，影响面最小，
但需改 vendor 组件或自建行渲染；② 调 `muted.foreground`——一行主题改动，牵连所有次要文字；
③ 维持现状（已过 AA，靠本轮说明收敛缓解密度）。

复核口径：`.rds/tmp/hints.py` 抽取全部 `SettingSpec` 的 `hint_inline`（本轮基线 total 117 / inline 21）；
`.rds/tmp/contrast.py` 重算上述四个对比度；预览窗口 `cargo build -p rds-settings --example preview -j 1`（约 20 秒增量）。

### 8.6 第四轮：文本项占位 + `sql_analysis` 页说明（2026-12-01，2 刀）

**问题**：`fields.rs:795` 把 `InputState::placeholder` 直接喂 `tr(spec.hint)`——整段说明塞进输入框。
9 个 Text 项里 6 条 hint 超过 85 字（`result_panel.hidden_status_commands` 362、
`result_panel.stats_items` 249、`result_panel.group_sort` 99、
`sql_format.ignore_node_comment_text` 98、`result_panel.open_tabs` 85、
`editor.fold_open_keywords` 55），空输入时输入框里是一段话而不是"该填什么"。

| # | 提交 | 改动 | 效果 |
|---|---|---|---|
| 1 | `3440a88d` | `fields.rs`：Text 项 `.placeholder(text_placeholder(spec))` | 占位改为短格式示例：命中示例表取示例；`hint_inline` 项留空（行内已有说明，不重复）；hint ≤40 字用原文；其余留空 |
| 2 | `257491df` | `skeleton.rs`：补 `"sql_analysis"` 分支 | 页头「SQL 诊断、改写动作与悬停提示的范围」，补齐 17 页最后一个空页头 |

示例表（`text_placeholder` 内的 `EXAMPLES`）：`result_panel.stats_items` → `count,countdistinct`；
`result_panel.group_sort` → `none | value | countdesc`；`result_panel.open_tabs` → `value`；
`result_panel.hidden_status_commands` → `undo,redo`；`projects.last_create_location` → 空。
长说明仍在 HoverCard，信息不丢。

验证：`cargo test -p rds-settings --lib -j 1` → **59 passed**（8.4 基线 58 + 新增单测
`text_placeholder_never_repeats_a_paragraph`）。

编译环境记录（本机 16 GB）：多会话并行时 `gpui-pre` 的 LLVM 会 `out of memory`（exit 101）。
可过的组合是 `CARGO_PROFILE_DEV_DEBUG=0` + `CARGO_INCREMENTAL=0` +
`CARGO_PROFILE_DEV_CODEGEN_UNITS=256` + `RUSTFLAGS=-C codegen-units=256`（减少单单元 codegen 峰值），
并把编译放到独立进程（`Start-Process pwsh -File <script>`）里跑——放在 shell 工具后台任务里，
工具超时转后台后任务记录会被回收、进程随之被杀，日志断流。

### 8.5 遗留（未做，按优先级）

1. **薄组**：`editor/exec`「执行」（1 项，脚本执行超时）与同页另两组的语义不同
   （它管运行、那两组管编辑与默认值），建议保留独立组、组下补一句
   `SettingGroup::description` 说明；`notifications/merge`「同类合并」（1 项）与
   「静音（全局）」都属抑制重复，但一个是「静音」、一个是「合并窗口」，并入会让标题失配。
   两项都需你拍板「并」还是「留 + 补说明」。
2. **薄页**：`logging`（1 项 + 2 动作行）、`projects`（1 项）。页粒度合并会改变侧栏页数
   （现 17 页）与 `page_index_for` 的「14 + 资源索引」映射，需单独立案，本轮不动。
3. ~~**`sql_analysis` 缺 `page_description`**~~：已在 8.6 刀 2 补齐。
4. **语义错位两项**（改动会牵动行的连续性，需单独评估）：`navigator/filter` 里的
   「启动时自动连接上次打开的连接」属连接行为而非过滤；`result_panel/data` 里的
   「取段行数」属分页而非值呈现。
5. **单组页无页内层次**（洞察 6 项、布局 4 项、资产库 2 项…）：一页一组，组标题意义
   有限，靠页级 `description` 兜住即可，暂不做。

