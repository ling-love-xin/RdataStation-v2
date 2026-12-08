# 连接配置「编辑态左树」开发计划

> 依据：`docs/analysis/DBeaver连接配置页机制分析-2026-12-07.md`（§10 四页字段表、§13 对齐方案）、原型 `docs/analysis/connection-dialog-prototype/新增数据源-布局原型对比.html`（B 形态，功能已全接通，94 条 jsdom 断言通过）。
> 本文件只做一件事：把原型里的每一个可用控件，落到 RDS 现有 Rust/GPUI 代码的真实文件与函数上，并说清分几刀、每刀怎么验、哪里可能翻车。
> 日期：2026-12-07（刀 8 实录补于 2026-12-08）。当前主树 `main` 干净。
>
> **进度**：刀 0–刀 14 全部完成并合入 `main`（刀 11 = 编辑态左树与七页文案接入 i18n；刀 12 = 占位符模板 `tr_fmt` + `pages/` 词表补齐 139 键 + 静态守卫；刀 13 = 编辑态四条定义收敛 + 「查询前 SQL」全链路打通；刀 14 = 补上 DBeaver 的 Bootstrap SQL，并把「建连后一次」与「每条语句前」的边界写进页面）。**仍未做**：人眼视觉核验（预览窗口只能用户侧启动）；`pages/` 之外旧面板的 i18n（`managers.rs` / `ref_picker.rs` / `config_center*.rs` / `type_tree.rs` / `staging.rs` 等）；连接池型驱动（SQLite / MySQL）的会话状态重放——Bootstrap 目前只作用于建连那条物理连接。

---

## 0. 一句话结论

现在这块面板是**单层页签 + 两行 Header**（常规 / 网络 / 高级，内部索引 0 / 1 / 4）。原型要的是**四顶层左树 + 三个子节点**。所以这不是"调样式"，是**换外壳 + 重新分配字段归属**，必须按刀切，且第一刀只能动接缝、不能动视觉——否则旧草稿、暂存列表、smoke 用例会同时红。

改动范围：`crates/connection_dialog`（主体）+ `crates/connection`（`advanced_options` 子对象）+ 只读引用 `crates/settings`（全局默认值）。**不动** SQL 执行、事务、策略判定。唯二触及"建连路径"的是刀 6（建连后 `set_schema`）与刀 8（超时覆盖读值），都不改执行语义。

---

## 1. 目标形态

```
┌ 编辑连接 · zz-jump-a ─────────────────────────────────────┐  ← Header 退化为只读身份条
├──────────────┬───────────────────────────────────────────┤
│ 连接设置  3  │                                           │
│  ├ 网络通道  │            当前节点的内容区                │
│  ├ 驱动属性  │        （单列分组大纲，可滚动）             │
│  └ 会话初始化│                                           │
│ 常规      1  │                                           │
│ 元数据    0  │                                           │
│ 错误和超时 1 │                                           │
├──────────────┴───────────────────────────────────────────┤
│ [测试连接]                    [取消] [保存]                │
└──────────────────────────────────────────────────────────┘
```

节点右侧的 `3 / 1 / 0 / 1` 是"本节点有值/有覆盖的项数"（来自原型的副标题），缺失项在节点上打 `!`——复用现有 Header 的 `danger` 小圆点语义（`helpers/mod.rs:66-89` `header_label_state`）。

**四个顶层 + 三个子节点**，与原型 `data-bpage` 七值一一对应：

| 原型 `data-bpage` | 左树位置 | 现状在哪 |
| --- | --- | --- |
| `conn` | 连接设置（顶层） | `pages/connection_page.rs` 三组 + `pages/identity.rs` 身份字段 + `header.rs` 只读条 |
| `net` | └ 网络通道 | `pages/network_page.rs`（整页，刀 3 已迁入） |
| `adv` | └ 驱动属性 | `pages/driver_props_page.rs`（刀 4 已迁入） |
| `init` | └ 会话初始化 | `pages/session_page.rs`（刀 6 已迁入：默认 schema / 保活 / 三项禁用说明） |
| `gen` | 常规（顶层） | `pages/general_page.rs`（环境与策略 → 过滤器 → 页尾「会话初始化 →」→ 能力；刀 4 入前两组，刀 5 补过滤器，刀 6 补页尾入口） |
| `meta` | 元数据（顶层） | `pages/meta_page.rs`（刀 7：显示系统对象开关 + 六项未发布的书面理由） |
| `err` | 错误和超时（顶层） | `pages/error_page.rs`（刀 8：建连超时覆盖 + 六项未发布的书面理由） |

---

## 2. 现状核对（都是本次现读的代码，不是记忆）

| # | 事实 | 位置 |
| --- | --- | --- |
| 1 | 外壳是 `TabBar::underline`，页集合由 `dialog_tab_defs()` 决定：网络型 3 页（常规/网络/高级），文件型 2 页 | `render.rs:927-960`、`helpers/mod.rs:413-419` |
| 2 | 内部索引是 0/1/4，"能力(2)""驱动属性(3)"已并入高级，靠 `normalize_tab_index` / `visible_tab_index` 兜旧草稿 | `helpers/mod.rs:421-444`、`helpers/tests.rs:613-641` |
| 3 | 页签状态是 `Rc<Cell<usize>>`，草稿序列化按 `normalize_tab_index(d.active_tab, false)` 还原 | `state.rs:43`、`mod.rs:507`、`staging.rs:109/240/339/459-460` |
| 4 | Header 两行：第一行 名称/驱动/作用域/项目/分组/备注/标签，第二行就是 TabBar | `header.rs:61-140`、`:440`、`:472` |
| 5 | 连接设置页是三组单列大纲：连接设置 / 数据库认证 / 连接安全（SSL）；刀 2 已归位为 `pages/connection_page.rs` | `pages/connection_page.rs`（原 `general_tab.rs`） |
| 6 | 原「高级」页三组（驱动属性 / 环境与策略 / 能力）已被刀 4 拆开：kv → `pages/driver_props_page.rs`，后两组 → `pages/general_page.rs`；`advanced_tab.rs` 已删除 | `pages/driver_props_page.rs`、`pages/general_page.rs` |
| 7 | 已落库的连接级扩展点全在 `advanced_options` JSON：`ssl` / `policy_overrides` / `navigator`，按"子对象 + 保留其他键"合并 | `state.rs:1775-1836`（写）、`:1459-1512`（读）、`connection/model.rs:174-225`（`NavigatorSettings` 范式） |
| 8 | 连接表结构：`options`、`advanced_options`、`driver_properties`、`schema_name`、`network_refs` 都是既有列；最新迁移 `project_meta/043`、`global/046` | `store/migrations/project_meta/002_refactor_connections.sql`、`010`、`041` |
| 9 | 全局连接默认值只有两项：`connect_timeout_ms`（15000）、`lan_disable_tls`。**`query_timeout_ms` 是已裁撤字段**，只出现在旧配置容错用例里 | `settings/model/connection.rs:5-16`、`settings/model/mod.rs:107-123` |
| 10 | 超时的唯一消费点是建连：`settings::connection_defaults().connect_timeout_ms` → `Duration` | `connection_service/runtime.rs:427-428`、`:475` |
| 11 | 对话框新增/编辑共用一套状态，靠 `editing_id: Option<String>` 区分 | `state.rs:115`、`staging.rs:351-380`、`render.rs:1647` |
| 12 | 有独立预览窗口（只开面板本体，不用起工作台） | `examples/preview.rs`，`cargo run -p rds-connection-dialog --example connection-dialog-preview` |
| 13 | 有窗口级冒烟（层与面板必须真有非零 bounds） | `tests/dialog_window_smoke.rs` |
| 14 | gpui-kit 有现成左树件：`Sidebar` / `SidebarMenu` / `SidebarMenuItem`（`.active()` / `.children()` / `.suffix()` / `.key()` / `.click_to_open()`，`Role::Tree`） | `vendor/gpui-component/src/sidebar/menu.rs:122-246`、`sidebar/mod.rs:234-310` |

> 第 14 条是"第一铁律"的结论：**左树不需要手搓**。`SidebarMenuItem` 已经同时给了图标、子节点、选中态、行尾后缀（正好放副标题与 `!` 红点）、以及子菜单展开。唯一待确认的是**键盘方向键**（见 §6 风险 3）。

---

## 3. 差距矩阵

| 原型能力 | 现状 | 动作 | 档 |
| --- | --- | --- | --- |
| 左树外壳 + 子节点 | 页签 | 换壳（`Sidebar`） | P0 |
| Header 退化为身份条 | Header 兼做表单 | 拆字段 | P0 |
| 连接设置：连接参数（含 URI 双模式） | 已有（刀 2 已归位 `pages/connection_page.rs`） | 已就位 | P0 |
| 连接设置：认证 + 凭据引用器 | 已有 | 搬 | P0 |
| 连接设置：SSL/TLS 六档 | 已有 | 搬 | P0 |
| 网络通道：有序引用行 | 已有（`network_tab.rs`） | 搬成子节点 | P0 |
| 驱动属性：kv 覆盖表 | 已有 | 搬成子节点 | P0 |
| 会话初始化：默认 schema | `schema_name` 列**不是**默认 schema 的消费点（只用于元数据缓存分区指纹）；"建连后切 schema"原不存在 | **刀 6 已落地**：`advanced_options.session.default_schema` + 建连后/重连后各下发一次（文本框，见 §6 刀 6 偏离说明） | 已完成 |
| 会话初始化：保活秒数 | 计划原文的 `keepalivesIdle` **写错**——`tokio-postgres` 只认 `keepalives_idle`（驼峰会 `UnknownOption` 直接失败） | **刀 6 已落地**：写 `driver_properties.keepalives_idle`，与驱动属性页同一份 `props` | 已完成 |
| 会话初始化：隔离级别 / 空闲回收 / Bootstrap | 无通道，Bootstrap 还撞 SQL guard | **不发布**（页面留一行说明） | P2 |
| 会话初始化：自动提交 | 已被 `TX_AUTO_COMMIT` 明确否决（手动事务） | **不出现控件** | 不做 |
| 常规：名称/描述/归属/项目/分组/标签 | 刀 2 已随身份下沉到「连接设置」页 | 已就位（常规页不再重复） | P0 |
| 常规：环境与策略 | 刀 4 已搬入 `pages/general_page.rs` | 已就位 | P0 |
| 常规：能力（只读）折叠 | 刀 4 已搬入 `pages/general_page.rs` | 已就位 | P0 |
| 常规：过滤器四档 + 面板级 | store 已有（`navigator.visible_databases` / `global_mask` / `set_object_mask`） | **刀 5 已落地**：五行摘要 + 转发到既有对话框（不另存） | 已完成 |
| 常规：列级过滤 | 无列级模型 | 禁用行 + 写明原因（已落地） | 不做 |
| 元数据 6 项 | DBeaver 六项全部无消费点；本仓自有的 `navigator.show_system_objects` 有消费点但缺控件 | **刀 7 已落地**：六项逐项核查后 0 项发布（矩阵见 §6 刀 7），只发布「显示系统对象」，其余给书面理由 | 已完成（1 项 + 6 项说明） |
| 错误和超时 7 项 | 只有全局 `connect_timeout_ms` | **刀 8 已落地**：七项逐项核查后只发布「打开连接超时」（`advanced_options.timeouts.connect_ms`，纯函数 `effective_connect_timeout_ms` 为唯一读点），其余六项给书面理由（矩阵见 §6 刀 8） | 已完成（1 项 + 6 项说明） |
| 保存语义：校验定位 / UNCHANGED / 重连询问 | 无（当前只校验名称/驱动） | 新增 | P1 |
| 内层页签 / 驱动页注册 | — | **不做**（§11.3/§11.4 已论证） | 不做 |

---

## 4. 数据模型决定（这节决定后面八刀怎么写）

### 4.1 不新增表、不新增列，全部落 `advanced_options` 子对象

理由不是"省事"，是**已经有一条跑通的范式**：`NavigatorSettings`（`connection/model.rs:174-225`）定义了 `const KEY`、`from_advanced_options`（坏 JSON / 缺键一律回默认、不 panic）、`apply_to_advanced_options`（保留 `ssl` / `policy_overrides` 等其他键）。新字段照抄这个范式，写读两端各自有单测，就不会出现"读得出来但保存被覆盖"。

新增四个子对象（全部可选、全部"键不存在 = 继承"）：

```jsonc
{
  "ssl": { "mode": "require" },            // 既有
  "policy_overrides": ["security"],         // 既有
  "navigator": { "show_system_objects": true }, // 既有
  "session": {                              // 新 · 会话初始化
    "default_schema": "public",
    "keepalive_secs": 60
  },
  "timeouts": {                             // 新 · 错误和超时（只发布这一项）
    "connect_ms": 30000
  },
  "meta": {                                 // 新 · 元数据（核查通过的项才写）
    "case_sensitive": true
  }
}
```

### 4.2 "继承"必须是真空缺，不是复制全局值

DBeaver 的坑在 §10.5 已记：它靠"store 里有没有这个 key"判断覆盖，用户在界面上看不出"这个值是我手写的还是继承来的"。我们统一：

- 三态控件 = `继承 / 开 / 关`（下拉），数字控件 = **空 = 继承**（placeholder 显示当前继承到的值）；
- 继承态**不写键**（写 `null` 也不行，要真删键）；全局值改了，继承的连接自动跟随；
- 左树副标题只数"覆盖项"，不数继承项。

### 4.3 新建态与编辑态共用一套状态

`editing_id` 已存在（`state.rs:115`）。不需要两套状态机，只需要两套**页集合**（§5 决定点 a）。

---

## 5. 三条已拍板的口径（2026-12-07 用户裁定）

| # | 问题 | 裁定 | 对计划的影响 |
| --- | --- | --- | --- |
| a | 新建态（A 形态）要不要也用左树？ | **不动**：新建继续用现有页签，左树只给编辑态 | `render_panel` 按 `editing_id` 分派两套**外壳**；七个页面板是共用函数，不是两套实现。代价要说清：**这是长期双壳**——每加一个新页面，要同时确认"页签里怎么进去"和"左树里怎么进去"。缓解办法见 §6 刀 1 的 `shell_for()` 说明 |
| b | 元数据 / 错误超时里**没有消费点**的项怎么处理？ | **不发布**，页面写一行原因 | 元数据页最终可能只有 1–4 项、错误超时页只有 1 项上线；原型仍是完整版（原型用于讨论，产品只上有实现的部分） |
| c | 对话框宽度 980px（`workbench_shell/src/ui.rs:376` `DIALOG_EDIT_WIDTH = 61.25rem`）加左树后内容区只剩 780 | **加宽到 1080**（67.5rem） | 只改这一个常量；左树宽度**新增** `DIALOG_NAV_WIDTH`，不复用 `DIALOG_SIDEBAR_WIDTH`（那是暂存列表面板的宽度） |

> 决策 a 带来的一个硬要求：**编辑态与新建态的页内容必须同源**。刀 1 起，每个页面函数只接受"当前是编辑还是新建"作为参数决定差异（例如名称字段是否可编辑、保存按钮语义），**不允许**出现 `if editing { 编辑版表单 } else { 新建版表单 }` 这种分叉——那就会变成维护两份表单，和决策 a 的初衷相反。

---

## 6. 分刀计划

每刀独立可编译、可回滚、可单独提交。分支：`feat/connection-editor-left-tree`（一刀一 commit，验完合 main 再删分支）。

### 刀 0 · 接缝：节点模型 + 旧索引映射（**已完成**，2026-12-07）

- 新增 `components/connection_dialog/pages.rs`（已在 `mod.rs` 声明 `mod pages;`）：
  - `pub(crate) enum EditorNode { Connection, Network, DriverProps, SessionInit, General, Metadata, Errors }`
  - `EditorNode::parent()` / `is_subnode()`——用于渲染缩进与"选子节点时父节点高亮"
  - `node_of_legacy_tab(ix)`：`1→Network`、`2→General`（旧"能力"）、`3|4→DriverProps`、`_→Connection`
  - `legacy_tab_of(node)`：反向；三个新节点在旧格式里只能退到 `4`（旧 `Draft::active_tab` 只有 5 个槽位），**这是已知上限**。刀 1 实际没有加 `editor_node` 键：现在树里只有三个节点，全都落在 0/1/4 上，往返闭合；等刀 5–8 引入那三个新节点时再决定加不加键（那时若不加，切草稿会丢失"停在哪个新页"）
- 单测 6 条（`pages.rs` 内 `mod tests`）：五个旧索引、越界、四页往返、新节点退化、父子标记、与 `normalize_tab_index` / `visible_tab_index` 的组合用法
- 本刀**没有**动 `state.rs` / `staging.rs`：`active_node` 字段留到刀 1 与真正读它的渲染一起加，避免造一个"写了没人读"的字段
- 验证：`cargo test -p rds-connection-dialog --lib pages::`；外观零变化（本刀不参与渲染）
- 提交：`feat(connection-dialog): 引入编辑态节点模型与旧页签映射`

### 刀 1 · 换壳：编辑态 TabBar → 左树（已完成，2026-12-07）

**实际落地与本节的原始设想有三处偏离，理由写在下面（改的是实现路径，不是目标）。**

1. **`shell_plan()` 最终叫 `shell_for(editing) -> DialogShell`**，放在 `pages.rs` 而不是 render 里：外壳判定和「旧页签索引 ↔ 节点」是同一组知识，分两个文件容易各自漂移。`DialogShell::{Tabs, LeftTree}`，全仓只有这一个判定点。
2. **左树用 `list::List` + `NavTreeDelegate`，没用 `Sidebar`**（R3 式理由，对应 §5.9 台账里已有的「`connection_dialog` 左栏本体不用 `sidebar::Sidebar`」一条）：
   - `Sidebar` 的子项没有任何 `on_action`（`vendor/gpui-component/src/sidebar/menu.rs` 全文），方向键走不了；`List` 自带 `List` key context（↑↓ 选中 / Enter 确认 / Esc 取消），键盘可达是白拿的——而键盘导航是用户 2026-12-07 明确点过的设计理念。
   - `Sidebar` 取色写死 `sidebar` / `sidebar_accent` / `sidebar_border`，与本仓对话框口径（`list` / `list_hover` / `list_active`，不用 `sidebar_accent`）冲突；`ListItem` 的选中态正是 `list_active`。
   - 七行以内、不需要折叠动画，`Sidebar` 的图标折叠 / offcanvas 能力用不上。
3. **本刀不加宽对话框**（原计划写的 67.5rem 推迟到刀 10）。原因：左树是**替换**原来 200px 的左栏（类型树 + 暂存列表），右列可用宽度与今天完全一致；先加宽再等页面定型，等于用一个还没定内容的尺寸去挤现有表单。刀 10 页面全部落地后再一次性加宽并复核每个页面的换行。

**实际改动清单**

- `pages.rs`：`DialogShell` / `shell_for` / `nav_nodes(is_file_db)` / `nav_label` / `nav_key`；4 条单测（外壳两态、节点集合两型、每个可见节点都落在可见旧页签上、文案非空且互不相同）。
- `nav_tree.rs`（新）：`NavTreeDelegate`，行 = `nav_nodes(...)`，`set_selected_index` 即切页（VSCode 设置树口径：点一下/按一下↑↓就换页，不必再按 Enter），`confirm` 空实现。
- `mod.rs`：`mod nav_tree` + re-export；`ConnectionDialogState` 加 `active_node: Rc<Cell<EditorNode>>`、`nav_is_file_db: Rc<Cell<bool>>`、`nav_tree: Rc<RefCell<Option<Entity<ListState<NavTreeDelegate<H>>>>>>`。
- `state.rs` / `staging.rs`：`active_node` 初值 `Connection`；草稿恢复时 `active_node = node_of_legacy_tab(active_tab)`（`Draft` 仍只存旧 `active_tab`，不新增字段）。
- `workbench_shell/src/ui.rs`：新增 `DIALOG_NAV_WIDTH = 12.5`（与 `DIALOG_SIDEBAR_WIDTH` 同值不同义：左树不参与拖动）。
- `render.rs`：`editing_now` / `shell` 分派；懒建 nav 列表；每帧把 `nav_is_file_db` 写进状态并校正 `active_node` 到本类型行集合内；列表选中行与 `active_node` 双向对齐（只在真不一致时写，避免每帧自激重绘）；`tab_ix_now` 在编辑态改由 `legacy_tab_of(active_node)` 提供；右列 `tab_bar` 变 `Option`；左列按壳二选一（编辑态是定宽导航列 `#conn-nav-tree`，新建态仍走 `h_resizable` 可拖侧栏）。

**本刀只放三个节点**（连接设置 → 旧常规页 / 网络通道 → 旧网络页 / 高级 → 旧高级页），文件型库隐藏「网络通道」。元数据 / 常规 / 会话初始化 / 错误和超时**不出现**——用户口径「无消费点的项不发布」，点进去是空页比没有入口更糟。`DriverProps` 的文案暂时用旧页名「高级」（内容仍是合并的高级页，叫「驱动属性」名不副实），刀 4 拆页后改。

**验证**：`cargo check -p rds-connection-dialog --tests` 零新增告警（只剩仓库既有的 `rds-project` 一条）；`cargo test -p rds-connection-dialog --lib` 150 passed（刀 0 基线 146 + 本刀 4）；新增窗口用例 `edit_mode_mounts_left_tree_and_new_mode_does_not`（`tests/dialog_window_smoke.rs`）——`Some(id)` 打开时 `#conn-nav-tree` 有非零宽度、`None` 打开时它不存在（`dialog_window_smoke` 2 passed）。这是本刀唯一的结构判据：外壳分派对了、导航列真的进了元素树。

> **构建环境备注（已定位）**：中途连续几次构建失败，报 `invalid metadata files` / `can't find crate` / `crate ... required to be available in rlib format`，看起来像 target 缓存损坏。实际根因是 **内存不足**：日志里出现 `memory allocation of 2654224 bytes failed`，rustc 被 OOM 杀掉，留下残缺 rlib/rmeta。本机 16GB、可用约 6GB，GPUI + arrow 并行链接顶不住。
>
> 处置：`cargo clean -p` 定点清理受影响的包，并把并发降到 `-j 1`/`-j 2` 复跑即通过。**这不是代码问题**，但 CI 与本机都建议对 `rds-connection-dialog` 这类重依赖包限制并发，否则会反复出现「随机报找不到 crate」的假故障。

### 刀 2 · 连接设置页合并（**结构部分已完成**，2026-12-08）

**先说探测结论，它改变了这一刀的定位**：`general_tab.rs` 现在的内容**已经就是**「连接设置 / 数据库认证 / 连接安全（SSL/TLS）」三组（`make_section("conn"…)` / `("auth"…)` / `outline_section_with_trailing("ssl"…)`）。所以本刀不是"搬表单"，真正的增量只有两件：**(a) 建 `pages/` 目录把页归位；(b) 身份字段要不要从 Header 下沉到本页**。(a) 已落地，(b) 涉及新建态、需要拍板（见下"待裁项"）。

**已落地的改动（分支 `feat/connection-page-merge`）**

- **`pages.rs` → `pages/mod.rs`**：Rust 不允许 `pages.rs` 与 `pages/mod.rs` 并存，所以原文件原地升级成目录入口；原有内容（`EditorNode` / `shell_for` / `nav_nodes` / `nav_label` / `nav_key` / 10 条单测）一字未改，只在顶部加了目录说明与 `mod connection_page; pub(crate) use connection_page::*;`。
- **`general_tab.rs` → `pages/connection_page.rs`**：`GeneralTab` → `ConnectionPage`，`general_tab_ui` → `connection_page_ui`（名字对齐树节点 `EditorNode::Connection` 的文案「连接设置」，而不是旧页签名「常规」）。
- **`use super::*;` 改成 `use super::super::*;`**：本文件在 `pages/` 下深一层，`super` 只是 `pages`（它只导出本页与节点模型），共用件要从 `connection_dialog` 取。这是唯一一处"文件搬运引起的语义修正"。
- **分组顺序抽成单一事实源** `connection_page_sections(is_file_db, driver_declares_ssl, form_disabled) -> Vec<ConnectionPageSection>`（`Connection` / `Auth` / `Security`）。原来这三组的出现条件是散在渲染里的三层 `if`，改一处漏一处没人拦得住；现在渲染只按它的结果装内容，`contains(&Auth)` / `contains(&Security)`。
- **新增 4 条单测**钉住产品口径：文件型只有 `Connection`（且表单禁用时也不加组）；网络型无 SSL 声明停在 `[Connection, Auth]`；有 SSL 声明追加 `Security`；表单被策略禁用时**也**露出 `Security`（让用户看见被锁住的开关）。
- `mod.rs`：删 `mod general_tab;` 与 `pub(crate) use general_tab::*;`，页面经 `pages` 统一出口；`render.rs` 调用点两行改名。

**验证**：`cargo test -p rds-connection-dialog --lib -j 2` → **154 passed**（刀 1 基线 150 + 本刀 4），0 failed、0 warning；`cargo test -p rds-connection-dialog --test dialog_window_smoke -j 1` → **2 passed**（含刀 1 加的 `edit_mode_mounts_left_tree_and_new_mode_does_not`）。`git diff -M` 显示两个文件被识别为 **rename**（`R`），不是删除+新建，diff 形状符合"只搬不改"。外观零变化。

**待裁项 ① 已裁决（2026-12-08，用户拍板走 A）**：身份字段**两态都下沉**到「连接设置」页第一组，Header 退化为单行只读身份条。选 A 的直接后果：**新建态的填写动线也变了**——名称 / 作用域 / 驱动 / 项目 / 分组 / 标签不再在头部横排，而是在页面最上的一组里；用户此前的「新建态先不动」由此被最新裁定覆盖。

**A 方案落地实录（同一分支 `feat/identity-into-page`，第二 commit）**

- `git mv header.rs pages/identity.rs`：原 Header 的**整套**编辑控件（名称输入 + 备注弹层 + HoverCard + 类型徽标 + 作用域分段 + `?` 提示 + 驱动三态下拉 + 项目 + 分组 + 标签芯片与「＋」弹层）与其 handler 一行没改，只改三处：结构体 `Header` → `IdentityFields`、函数 `header_ui` → `identity_group_ui`、**外层去掉 `muted` 底色 / 内边距 / 下边框**（它现在是页面里的一节，外框由 `make_section` 给）。文件头 `use super::*` 同样改 `use super::super::*`。
- `header.rs` 重写为**只读身份条**（约 200 行 → 单行）：`类型徽标 + 名称文本（空值显示「未命名连接」，悬停浮备注）+ 作用域短名 chip + 驱动名 chip`。不承担任何写入；它回答的是「滚到任何一页，也知道自己在配哪条连接」。
- `connection_page.rs`：`ConnectionPage` 增 `identity: IdentityFields<'a, H>`；`ConnectionPageSection` 增 `Identity` 且**恒为第一组**；渲染处用 `#conn-identity` 的 `debug_selector` 包一层做窗口级锚点。
- `render.rs`：「最小可保存集」（`name_now` / `needs_project` / `has_project` / `blocker` / `missing_*`）整段**上移到各页内容之前**——页面第一组与只读身份条都要用这几项，不能再等到 Header 处才算。Header 调用点换成新的 6 字段形态。
- 测试：分组断言改为 5 条（新增「`Identity` 恒为第一组」，四种驱动组合全覆盖）；`dialog_window_smoke.rs` 新增 `identity_group_is_on_the_page_in_both_modes`，`None` / `Some(id)` 两次打开都要 `#conn-identity` 有非零宽高。

**验证**：`cargo check -p rds-connection-dialog --tests` 零告警；`cargo test --lib` **155 passed**；`dialog_window_smoke` **3 passed**（含新用例）。

**已知取舍（A 的代价，记在册）**：名称与驱动现在只在「连接设置」页（`tab_ix_now == 0` / 树节点 `Connection`）可见。新建态若切到网络 / 高级页再点保存，缺口提示会告知「缺名称 / 缺驱动」，但用户需要自己退回该页——这与 DBeaver 一致（它的名称也只在「常规」页），但确实比原先"头部永远可填"多一步。若日后觉得碍事，最小改法是新建态把该页固定在页签首位并默认选中（现状已是首位）。

**待裁项 ②（仍在册）**：`DriverProps` 节点的文案现在借用旧页名「高级」，要等刀 4 把高级页拆成「驱动属性 + 环境与策略」才名副其实。
- 提交：`feat(connection-dialog): 连接设置页合并连接参数/认证/SSL`

### 刀 3 · 网络通道子节点（约 0.5 人日）

- `network_tab.rs` 整页搬进 `Conn → Net` 节点，逻辑零改动（包括 `net_expanded` / `net_tests` 这些纯 UI 态）。
- 副标题 = 启用跳数；空态一行"直连"。
- 提交：`refactor(connection-dialog): 网络通道降级为连接设置子节点`

**已落地实录（分支 `feat/network-page-node`，2026-12-08）**

- **`network_tab.rs` → `pages/network_page.rs`**：`git mv` 搬运，`network_tab_ui` → `network_page_ui`（对齐树节点文案「网络通道」，与刀 2 的 `connection_page_ui` 同名法）；`use super::*` → `use super::super::*`。页内**一行逻辑未改**：`net_expanded` / `net_tests` / 链增删跳 / `ref_field_ui` / TLS 行全部原样搬走，diff 显示为 rename。
- **`mod.rs`** 删 `mod network_tab;` 与 `pub(crate) use network_tab::*;`（页面统一从 `pages` 出口）；`render.rs:1077` 唯一调用点改名（已 grep 确认全仓只此一处）。
- **左树父子缩进**（`nav_tree.rs`）：子节点内容 `pl(rems(2.0))`（32px，正好落在父行文字左缘下方），**悬停/选中底色仍占满整行**——缩进的是内容不是行，与 VSCode 设置树一致。`pages::EditorNode::{parent, is_subnode}` 由此真正被消费，两处 `#[allow(dead_code)]` 一并删掉。
- **「网络通道」副标题**：新增纯函数 `pages::network_nav_subtitle(hops, broken) -> String`，三态 `N 跳` / `直连` / `断链`。数值来源是 `state.network_rows` 这份**解析缓存**（`helpers::net_rows_chain`，与网络页同一来源），左树不重复解析 `network_refs` JSON。补 `断链` 一态是计划外的一处增补：链路不可用时报「直连」会把失效的连接说成没配代理，属误导。
- **副标题没用 `ListItem::suffix`**：读 `vendor/gpui-component/src/list/list_item.rs` 的 `render`（L240-259），children 被包在 `div().w_full()` 里、suffix 是其**兄弟**且 `justify_between`；`w_full` 与 suffix 抢宽，文字一长就会被挤。所以副标题作为本行 `div().h_flex()` 的第三个子项（`flex_shrink_0` + `text_xs` + `muted_foreground`），标签用 `flex_1 min_w_0` 让位。
- **验证**：`cargo check -p rds-connection-dialog --tests -j 2` → 0 warning；`cargo test --lib -j 2` → **156 passed**（刀 2 基线 155 + 本刀新增 `network_nav_subtitle_reports_hops_direct_and_broken`）；`dialog_window_smoke -j 1` → **3 passed**。视觉仍未目视核验（预览 exe 在本会话建不了窗口），缩进量与副标题实际观感待用户在自己终端 `cargo run -p rds-connection-dialog --example connection-dialog-preview` 确认。
- 提交：`refactor(connection-dialog): 网络通道降级为连接设置子节点`

### 刀 4 · 驱动属性子节点（**已完成**，2026-12-08）

**一处超出计划原文的取舍（先说）**：本节原文只要求搬 kv 表，环境与策略（`advanced_tab.rs:170-201`）和能力面板（`:224-…`）留给刀 5。但按原文做，编辑态会出现一段**可达性缺口**——「高级」页被拆走后，这两组在左树里没有任何节点能进得去（刀 5 才给 `General` 安家）。所以本刀把两件事合并落地：**kv 表 → `驱动属性` 节点，环境/能力 → 新的 `常规` 节点**。副作用是 §6 待裁项 ② 提前消解：「驱动属性」这个节点名终于名副其实，不再借用旧页名「高级」。代价是刀 5 的体量变小（只剩归属、过滤器四档、会话初始化跳转）。

**实际改动清单**（分支 `feat/connection-editor-driver-props`，commit `c1f7a95f`）

- **`pages/driver_props_page.rs`（新）**：`driver_props_page_ui(panel, theme, make_section)`，只装 kv 覆盖表，重复键标红规则原样保留；section id 仍是 `"driver-props"`，「后端未接」说明文字一字未改。
- **`pages/general_page.rs`（新）**：`GeneralPage` 结构体 + `general_page_ui` + `env_section_ui(&p, cx)` + `capability_section_ui(p)`。`Div` 不可 `Clone`，所以能力面板按值取：`general_page_ui` 里先渲染 env 段、再把 `p` move 进 capability 段。git 把它识别为 `advanced_tab.rs → pages/general_page.rs` 的 **rename（71%）**，因为环境与策略段是原样搬的。
- **`advanced_tab.rs` 删除**：`mod advanced_tab;` / `pub(crate) use advanced_tab::*;` 一并删。至此 `advanced_tab` 这个名字在仓里只剩文档引用（刀 10 收尾时清理）。
- **`pages/mod.rs`**：`nav_nodes` 改为 `NETWORK_DB = [Connection, Network, DriverProps, General]`、`FILE_DB = [Connection, DriverProps, General]`；`nav_label(DriverProps)` 由「高级」改「驱动属性」；新增纯函数 `driver_props_nav_subtitle(rows)` → 非空键计数 `N 项` / `未设置`；4 条相关单测更新/新增，其中一条钉住「旧页名『高级』不得再回到左树」。
- **`nav_tree.rs`**：`subtitle()` 增 `DriverProps` 分支，读 `self.dialog.props`（`Rc<RefCell<Vec<(String,String)>>>`），与驱动属性页同一份数据，不重复计算。
- **`render.rs`**：`capability_panel` / `driver_props_panel` 从"先建好再传"改成**闭包按需构建**（`Div` 不可 `Clone`，同一帧里两个壳只有一个会用到）；抽出 `connection_page` / `general_page` 两个闭包；`tab_content` 改**双层 match**——`LeftTree` 按 `active_node_now` 派发（Network / DriverProps / General，其余回落连接设置），`Tabs` 按 `tab_ix_now`（1 = 网络页，4 = 驱动属性页 + 常规页拼接，其余连接设置）。**新建态页序仍是 kv → env → 能力**，与拆分前的「高级」页完全一致，所以新建态视觉零变化。

**编译期修掉的两个真错**（记下来免得下次踩）：

1. 闭包收尾多一个逗号——`connection_page_ui(...),` 在 `let x = ...;` 位置是语法错，去掉逗号。
2. `Rc::clone(entity)` 在这里类型是 `&&Entity<H>`（`entity` 已是 `&Entity<H>`），要写 `let entity_click: Entity<H> = (*entity).clone();`。

**验证**

| 项 | 命令 | 结果 |
| --- | --- | --- |
| 静态 | `cargo check -p rds-connection-dialog --tests -j 2` | 零错零告警 |
| 单元 | `cargo test -p rds-connection-dialog --lib -j 2` | **157 passed**（刀 3 基线 156 + 本刀 1） |
| 窗口 | `cargo test -p rds-connection-dialog --test dialog_window_smoke -j 1` | **3 passed** |
| 跨 crate | `cargo test -p rds-workbench --test connection_render_matrix advanced_tab_absorbs -j 1` | **1 passed**（`advanced_tab_absorbs_capability_and_driver_props`） |

> 跨 crate 用例第一次跑 `-j 2` 时，rustc 在 `rds-analytics-resource` 上崩 `STATUS_STACK_BUFFER_OVERRUN (0xc0000409)`、exit 101，属并发编译资源问题（同 §6 刀 1 的 OOM 备注：本机 16GB），**不是代码错误**；`-j 1` 复跑 3m38s 编译通过、用例绿。workbench 全量编译代价高，后续每刀只跑这一条断言。

**流程偏差（记在册）**：本刀的代码改动是先直接落在 `main` 工作树上、验证完才补切分支的，不符合「先开分支」的硬流程。事后按同一形状补齐：切 `feat/connection-editor-driver-props` → 单 commit `c1f7a95f` → `git switch main` + `merge --ff-only` → `branch -d`，最终 `main` 头 `c1f7a95f`、分支唯一、工作树干净。**改动内容与形状未受影响，但流程上不该这样，后续各刀照旧先切分支**。

**仍未做**：视觉核验（预览 exe 在本会话建不了窗口，需用户在自己终端跑 `cargo run -p rds-connection-dialog --example connection-dialog-preview` 看「常规」与「驱动属性」两个节点）。

### 刀 5 · 常规页：过滤器（**实录**；原估 1.2 人日）

**计划原文（保留对照）**

1. 通用：名称 / 描述（从 Header 搬）
2. 归属：作用域二选一 + 项目下拉 / 分组 / 标签
3. ~~环境与策略~~ —— 刀 4 已提前落地
4. ~~能力（只读）折叠~~ —— 刀 4 已提前落地
5. 过滤器四档 + 全局（转发，不另存）：数据库 → `navigator.visible_databases`；架构 → 环境策略 `schema.include/exclude`；表 → `set_object_mask`；列 → 禁用行；全局 → `navigator.global_mask`
6. 底部「会话初始化 →」跳转

**实际落地（只做 5，其余各项的去向写明）**

- **1 / 2 不再做**：名称 / 描述 / 作用域 / 项目 / 分组 / 标签已于刀 2（A 方案）随身份整组下沉到「连接设置」页第一组。常规页再放一份就是同一字段两个编辑面，直接违反刀 2 定的唯一编辑位。身份组在编辑态与新建态都出现在「连接设置」页，常规页只显示只读身份条（`header.rs`）。
- **6 未做**：跳转目标 `EditorNode::SessionInit` 的页面到刀 6 才存在，现在点过去是空页 —— 按「无消费点的项不发布」先不加。
- **`show_system_objects` 开关未加**：该键仍只有状态字段、无 UI（见 §8 风险 6），本刀没有把它接进常规页；**刀 7 已补在「元数据」页**（它是元数据读取的开关，不是常规页的属性）。
- **5 的做法**：新建 `pages/filters_section.rs`，只做**摘要 + 转发**，不另存任何规则。
  - `filter_rows(visible, mask, global, schema_policy, schema_overridden) -> Vec<FilterRow>` 是纯函数（5 行数据），单测覆盖空态 / 计数 / 正则标记 / 覆盖优先 / 面板级作用域。
  - 每行：标签（`LABEL_COL_W` 宽）+ 状态文案 + 可选「配置」按钮。**有值 = 前景色，未设置 = 灰字**，不用字重表达状态。
  - 四档落点与计划一致：数据库 → `SettingsService::visible_databases[conn]`；架构 → 当前环境里启用的 `schema` 策略摘要（勾了 `schema` 覆盖则写「本连接已覆盖（不受环境限制）」）；表 / 视图 → `object_masks[conn]`；列 → 灰行「驱动未提供列级过滤」；**面板级** → `global_mask`。
  - 转发走宿主：`ConnectionDialogHost` 新增 `open_visible_databases` / `open_object_mask`（默认实现返回 `false`，headless 测试不受影响），workbench `Shared` 实现里转调既有的两个对话框函数（与导航树右键同一对入口，不新写一套）。
  - **新建态整组不渲染**：四档全部以连接 ID 为键（`visible_databases` / `object_masks` 都是 `BTreeMap<conn_id, _>`），新建态没有可写槽；判定复用 `editing_id.borrow().clone()`，不另设分支。

**两处与计划不同，均已确认原因**

1. 「全局」改称「面板级」并标注「所有连接」。DBeaver 的 *Global filter* 指**本连接、该对象类型**的统一规则，与本仓 `global_mask`（跨连接共享）同名不同义；沿用原名会读错作用域。
2. **写入时机从 A 改为「转发即生效」**。A（对话框内暂存、保存时提交）要求编辑器内嵌在页面里 —— DBeaver 正是这么做的（页内 include/exclude 表只改内存副本，`performFinish` 才 `setObjectFilter`）。我们选择转发到既有对话框，而那些对话框自身就是编辑面、点保存即写 settings，无法被连接对话框「取消」撤销。为避免误导，组底固定一行 `WRITE_NOTE`：「以上入口保存后立即生效，不受本对话框「取消」影响」。若要恢复 A，唯一路径是把 include/exclude 内嵌进本页并引入草稿副本 —— 那等于给同一规则开第二编辑面，与「不另存」冲突，故不做。

**验证**

| 项 | 命令 | 结果 |
| --- | --- | --- |
| 静态 | `cargo check -p rds-connection-dialog --tests --offline -j 1` | 零错零告警 |
| 宿主 | `cargo check -p rds-workbench --offline -j 1` | 零错（`Shared` 两方法编译通过） |
| 单元 | `cargo test -p rds-connection-dialog --lib --offline -j 1` | **164 passed**（刀 4 基线 157 + 本刀 7） |
| 窗口 | `cargo test -p rds-connection-dialog --test dialog_window_smoke --offline -j 1` | **3 passed** |
| 跨 crate | `cargo test -p rds-workbench --test connection_render_matrix advanced_tab_absorbs --offline -j 1` | **1 passed** |

- 本机 16GB：`-j 2` 首次编译直接 `memory allocation of 7055664 bytes failed`（allocator abort），改 `-j 1` 通过；同时必须带 `--offline`——在线解析会在 schannel 上 `SEC_E_INSUFFICIENT_MEMORY` 失败，报成「下载 gpui-fast-apple 失败」，与代码无关。

**仍未做**：视觉核验（预览 exe 在本会话建不了窗口）。用户侧命令：`cargo run -p rds-connection-dialog --example connection-dialog-preview`，进「常规」节点看五行过滤器与三个「配置」按钮。

### 刀 6 · 会话初始化子节点（**实录**；原估 1.5 人日）

**计划原文（保留对照）**

- UI：默认 schema（下拉，**只列当前可见 schema**）+ 保活间隔（秒，空=继承 60）。其余三项（隔离级别/空闲回收/Bootstrap）以禁用态出现并各带一行原因。
- 落库：`session.default_schema` → `advanced_options.session`；保活 → `driver_properties.keepalivesIdle`（PG 驱动已消费，见 `013_add_native_drivers.sql:47`）。
- 建连后的 `set_schema`：在 `connection_service/runtime.rs` 建连成功分支调用 `driver/src/utils.rs:649-685` 的既有 `SET search_path`；失败**只提示、不阻断**（DBeaver 同策略）。
- 硬约束：被 `schema.include/exclude` 隐藏的 schema 不能当默认值（否则设成功但树里看不见）；下拉来源与「数据库可见性」同一条。

**一处计划被实证推翻：保活的键名**

计划写的 `driver_properties.keepalivesIdle` 是**错的**，写下去会让连接直接失败。证据（vendor 源码，非文档推断）：

- `tokio-postgres-0.7.18/src/config.rs:646` 认 `keepalives`、**:653 认 `keepalives_idle`**、`:662` `keepalives_interval`、`:671` `keepalives_retries`；
- 同文件 `:715-719`：无法识别的键 → `UnknownOption`，连接**直接报错**（不是忽略）；
- `descriptors.rs:654-656` 的注释也写明驼峰 `keepalivesIdle` 没有对应项。

故落库键名定为 **`keepalives_idle`（下划线、秒）**，并在 `connection::model` 里收敛为常量 `KEEPALIVE_IDLE_KEY`，UI 与写入两侧共用，避免第二处手写字符串。另外 `tokio-postgres` 默认 `keepalives: true`（`config.rs:262`），不需要额外写 `keepalives=1`。

链路已实证贯通：`driver_properties` → `registry/config.rs:257-300` `append_query_params` 原样追加到 URL query → `postgres_native.rs:147` `tokio_postgres::connect(url, tls)`。所以保活只需 UI 落 `props` 表，**零新增消费点**。

**默认 schema 的执行时机：从「建连后」扩到「建连后 + 每次重连后」**

计划只写建连成功分支。实测 `sql_service.rs` 的 `applied_schema`（`:473`）/`remember_schema`（`:482`）是 `SqlService` 实例内存表（`session_schemas`，`:468`），而生产入口是**短生命周期实例**、重连后还会残留——靠"每句 SQL 前注入 + 去重"不可靠。会话级 `SET search_path` / `USE` 本身就随物理连接重建失效，因此：

- 建连后：`connection_service/runtime.rs` 的 `add_connection` 成功分支下发一次；
- 重连后：`engine/src/connection_manager.rs` 的 `reconnect_connection` 成功分支调用新增私有方法 `apply_session_default_schema` 再下发一次；
- 语句由纯函数 `driver::utils::session_default_schema_sql(advanced_options, db_type)` 生成（复用既有 `schema_context_sql` 的方言映射与引号转义），失败**只 `warn!` 不阻断**。

**一处偏离计划：默认 schema 用文本输入，不是「只列可见 schema 的下拉」**

编辑态拿不到可信的 schema 候选源：连接可能还没建、导航缓存不在 `connection_dialog` 手里，跨 crate 异步取会把一个文本框变成一条异步依赖链。做成"下拉但列表可能空/过期"比文本框更糟（会出现选了却不存在的值）。因此本刀用 `Input` + 两行说明（切换语义 / 失败只告警），并在 §12 记为后续升级项：**接入导航缓存后换下拉**。

**三项未发布（禁用行 + 原因，不做假开关）**

隔离级别（引擎没有把隔离级别下发给驱动的通道）、空闲回收（每连接一条物理连接，回收参数无落点）、Bootstrap SQL（多语句执行的错误分级与事务边界未设计）。页底一行统一说明"接上后在此逐个解锁"。

**计划外补的两处（否则设置会静默丢失）**

1. **草稿快照加字段**：`ConnectionDraft` 增 `session_schema` / `session_keepalive`，`snapshot_form` 写入、`form_matches_draft` 参与脏判定、`apply_draft` 回填、`draft_to_save_input` 消费。不补的话，"暂存过一趟再保存"会丢掉这两项——草稿路径不读表单控件。
2. **常规页页尾「会话初始化 →」入口**：刀 5 留的 6 号项（当时目标页不存在）。本刀补上，只切 `active_node`。

**落库形态**

| 项 | 位置 | 空值语义 |
| --- | --- | --- |
| 默认 schema | `advanced_options.session.default_schema` | 走 `SessionSettings::apply_to_advanced_options`：空 → **移除 `session` 键**（不写 `null`，避免"没设"与"设了个空"两种形态） |
| 保活空闲（秒） | `driver_properties.keepalives_idle` | 空 → 不动 `props`（保留驱动属性页手填值）；非纯数字 → 不写库 |

`props` 是会话页与驱动属性页的**同一份**内存表：回读是单向的（`props` → 输入框，在连接回读时做一次），写入以会话页输入为准覆盖该键。

**验证**

| 项 | 命令 | 结果 |
| --- | --- | --- |
| 静态 | `cargo check -p rds-connection-dialog --tests --offline -j 1` | 零错零告警 |
| 引擎 | `cargo check -p rds-engine --offline -j 1` | 零错（`reconnect` 分支 + 新方法编译通过） |
| 宿主 | `cargo check -p rds-workbench --offline -j 1` | 零错 |
| 模型 | `cargo test -p rds-connection --lib --offline -j 1` | **170 passed**（含 `SessionSettings` 3 条） |
| 驱动 | `cargo test -p rds-driver --lib --offline -j 1` | **138 passed**（含 `session_default_schema_sql` 方言矩阵） |
| 单元 | `cargo test -p rds-connection-dialog --lib --offline -j 1` | **165 passed**（刀 5 基线 164 + 本刀 1：`draft_to_save_input_writes_session_settings`） |
| 窗口 | `cargo test -p rds-connection-dialog --test dialog_window_smoke --offline -j 1` | **3 passed** |
| 跨 crate | `cargo test -p rds-workbench --test connection_render_matrix advanced_tab_absorbs --offline -j 1` | **1 passed** |

新用例覆盖三件事：正向（`session.default_schema` 写入 + `keepalives_idle` 写入且不清掉原有 `sslmode`）、清空（`session` 键被移除、其它 `advanced_options` 键保留、`keepalives_idle` 不被写）、非数字保活（不写库）。

**仍未做**

- **真实 PG 实测**（计划里的验收项）：本会话无可用 PG 实例，"设 `search_path` → `SHOW search_path`"与"设不存在的 schema → 连接仍成功 + 一条告警"两条都未验证，需在有库的环境补跑。
- 视觉核验：预览 exe 在本会话建不了窗口；用户侧 `cargo run -p rds-connection-dialog --example connection-dialog-preview` → 编辑态左树「连接设置 › 会话初始化」。
- 「被 `schema.include/exclude` 隐藏的 schema 不能当默认值」这条硬约束**当前无从校验**（用文本框而非下拉，值不与可见性比对）；换成下拉时一并实现。

**提交**：`feat(connection-dialog): 会话初始化子页（默认 schema / 保活 / 三项禁用说明）`

### 刀 7 · 元数据页（**实录**；原估 1.5 人日）

**计划原文（保留对照）**

- **先核查再写 UI**（半天）：对 6 项各查"读这个值的地方在哪"，产出矩阵表；查不到消费点的项，按 §5-b 拍板处理。
  - 已知确定：`独立元数据连接` 无（我们是单通道，无 metadata 专用连接概念）→ 不发布。
  - 已知确定：`服务端对象过滤` 无（`schema.include/exclude` 是客户端列举时过滤，`metadata_service.rs:169-175`）→ 不发布。
  - 待核查：大小写敏感标识符、附加 DDL 信息、禁用额外元数据读取、读取昂贵属性（行数/大小）。
- 存储：`advanced_options.meta.<key>`，三态（继承/开/关）。
- 提交：`feat(connection-dialog): 元数据页（仅发布有消费点的覆盖项）`

**核查矩阵（6 项全部查完，结论：计划设想的 `advanced_options.meta.*` 一个都不需要建）**

| # | DBeaver 项（key） | "读这个值的地方"在本仓是否存在 | 证据 | 处置 |
| --- | --- | --- | --- | --- |
| 1 | 独立元数据连接 `META_SEPARATE_CONNECTION` | 否 | 每条连接只有一条物理通道；无 metadata 专用连接池概念 | 不发布 |
| 2 | 大小写敏感标识符 `META_CASE_SENSITIVE` | 否 | 标识符引号/折叠由方言固定：`database/src/nav/dialect/{postgresql,mysql,sqlite}.rs` 的 `quote_ident`，无连接级入参；全仓 `case_sensitive` 命中项均属内容搜索/会话键归一化，与此无关 | 不发布 |
| 3 | 附加 DDL 信息 `META_EXTRA_DDL_INFO` | 否 | DDL 是客户端**拼装**而非查询：`database/src/sql_gen.rs` 的 `ddl_*` 单测族 + `property_panel.rs:647 ddl_section`；没有"额外读一次 DDL"的往返可省 | 不发布 |
| 4 | 服务端对象过滤 `META_USE_SERVER_SIDE_FILTERS` | 否 | 列举后客户端过滤（`database/src/metadata_service.rs` 只做 `browser.get_*` / `db.list_*` 直通，过滤在调用方） | 不发布 |
| 5 | 禁用额外元数据读取 `META_DISABLE_EXTRA_READ` | 否（无统一 gate） | 索引/约束是**展开某表时**按需调用（`metadata_service.rs:251 list_indexes`、`:265 list_constraints`），连接初始化不批量读，没有可关的总开关 | 不发布 |
| 6 | 读取昂贵属性 `READ_EXPENSIVE_PROPERTIES` | **是，但已有主** | 全局 `navigator.row_estimate`（`settings/src/registry/entries/navigator.rs:227`，consumer 写明 `nav_view/actions.rs` 门控估计任务）；连接页再放一个 = 同一开关两个位置（双真相） | 不发布，指路全局 |

**结论：DBeaver 这六项在本仓 0 项可落地。** 计划里的 `advanced_options.meta.<key>` 三态存储层不建——没有消费者的字段建了就是负债。

**实际发布的那一项（本仓既有能力，DBeaver 挂在别处）**

`显示系统对象` → `advanced_options.navigator.show_system_objects`：

- 消费点：`workbench/src/components/nav_host.rs:293-303`（`NavHost::show_system_objects`，编辑回读与导航树列举同源，都走 `nav_runtime::load_entry` 读 `advanced_options.navigator`）。
- 存储链路在刀 6 之前就已完整（`state.rs:1532` 回读、`:1875` 写回、`staging.rs:245` 草稿快照），**唯独没有控件**——这是 §8 风险 6 / 刀 6 遗留 ③ 的补口。

**顺带补齐（刀 6 缺口，同一处代码区域）**

`nav_nodes` 刀 6 只加了页面与副标题，没把 `SessionInit` 加进行集合，导致该页在左树不可见（只能从常规页页尾「会话初始化 →」进入，进去后树上无选中行）。本刀把 `SessionInit` 与 `Metadata` 一起进树：

| 形态 | 行集合 |
| --- | --- |
| 网络型 | 连接设置 / 网络通道 / 驱动属性 / 会话初始化 / 常规 / 元数据 |
| 文件型 | 连接设置 / 驱动属性 / 会话初始化 / 常规 / 元数据 |

`nav_shows_only_pages_that_exist` 同步改为钉 6 行 / 5 行，另加三条顺序断言（三个子节点紧跟父节点、元数据在末行且非子节点）。

**页面结构（`pages/meta_page.rs`，新文件）**

- 卡 1「系统对象」：`Switch`（`form_disabled` 未选驱动时置灰）+ 两行说明（系统对象指什么；只改导航树列举，不改服务端权限）。
- 卡 2「其他元数据项」：六行禁用说明，一行一句原因（与 `session_page.rs` 的「禁用行 + 原因」同款形态），末行统一「不做假开关」。
- 左树副标题：`Metadata` 只在**开**时报「含系统对象」，默认（关）不报——默认态人人相同，写出来是噪音（与 `SessionInit` 只在设了默认 schema 时报同一原则）。

**验证**

| 项 | 命令 | 结果 |
| --- | --- | --- |
| 静态 | `cargo check -p rds-connection-dialog --tests --offline -j 1` | 零错零告警 |
| 宿主 | `cargo check -p rds-workbench --offline -j 1` | 零错 |
| 单元 | `cargo test -p rds-connection-dialog --lib --offline -j 1` | **165 passed**（与刀 6 持平：本刀无新增用例，改的是既有 `nav_*` 断言） |
| 窗口 | `cargo test -p rds-connection-dialog --test dialog_window_smoke --offline -j 1` | **3 passed** |
| 跨 crate | `cargo test -p rds-workbench --test connection_render_matrix --offline -j 1` | **14 passed**（本次跑全量，含 `advanced_tab_absorbs`） |

**仍未做**

- 视觉核验：预览 exe 在本会话建不了窗口；用户侧 `cargo run -p rds-connection-dialog --example connection-dialog-preview` → 编辑态左树「元数据」。
- 六项里任何一项若将来接上消费点（如给驱动加"元数据连接"），需先在本文件补一行矩阵再发布。

**提交**：`feat(connection-dialog): 元数据页（仅发布显示系统对象）+ 会话初始化进树`

### 刀 8 · 错误和超时页（**实录**；原估 1 人日）

**计划原文（保留对照）**

- 只发布**打开连接超时**：`advanced_options.timeouts.connect_ms`，消费点在同一处——`runtime.rs:427-428` 改成"连接覆盖优先，否则 `settings::connection_defaults()`"。
- 其余六项（关闭超时 / 校验超时 / 出错回滚 / 断连恢复 / 重试次数 / 取消检查间隔）**不发布控件**，页底一行说明"这些机制当前没有对应实现"，避免假开关。
- 注：§10.6 原文提到"全局 `query_timeout_ms`"——**订正**：该字段已裁撤，仅存在于旧配置容错用例（`settings/model/mod.rs:113/122`）。计划里不再引用它。
- 验证：设 3000ms 指向一个黑洞地址，连接应在 ~3s 失败（现在固定 15s）。

**七项消费点核查（结论：只有「打开连接超时」有落点）**

| # | 项 | 消费点 | 处置 |
| --- | --- | --- | --- |
| 1 | 打开连接超时 | **有**：`connection_service/runtime.rs::add_connection` 的 `tokio::time::timeout` | 发布 |
| 2 | 关闭超时 | 无：关闭是 `drop`，没有"等对端回应"的阶段 | 禁用行 + 原因 |
| 3 | 校验超时 | 无独立一道：测试连接与正式建连走同一 `add_connection` | 禁用行 + 原因 |
| 4 | 出错回滚 | 无：引擎没有按连接配置下发事务策略的通道 | 禁用行 + 原因 |
| 5 | 断连自动恢复 | 无：重连只由用户动作 / `reconnect_connection` 触发，无守护协程 | 禁用行 + 原因 |
| 6 | 重试次数 | 无：`add_connection` 是一次性尝试，失败后由用户再点一次 | 禁用行 + 原因 |
| 7 | 取消检查间隔 | 无：查询取消走异步取消句柄，不是轮询式检查 | 禁用行 + 原因 |

**存储口径**（`crates/connection/src/model.rs`）

`TimeoutSettings { connect_ms: Option<u64> }`，键 `advanced_options.timeouts`：

- `Some(0)` 在 `from_advanced_options` 里归一成 `None`（0 与"清空"同义，不写一个 1ms 的灾难值）；
- `apply_to_advanced_options` 对 `None` **移除**键，不写 `null`（与 `SessionSettings` 同口径，避免 `{"timeouts":{"connect_ms":null}}` 这种要额外判断的三态）；
- 3 条单测：默认继承 / 合并保留其它键且可往返 / 清空移键而非写 null。

**消费点改动（唯一触及建连路径的地方）**

原 `let timeout = Duration::from_millis(defaults.connect_timeout_ms.max(1_000));` 改成读连接级覆盖，并把这段算法抽成纯函数：

```rust
fn effective_connect_timeout_ms(advanced_options: Option<&str>, global_ms: u64) -> u64
```

理由：它是"这次建连等多久"的**唯一**决定点。抽成纯函数后，输入框里存的值是否真的生效不再靠"看代码确认"——`connect_timeout_override_wins_over_global`（新增 1 条）钉住继承 / 覆盖 / 放宽 / 0 / 非数字 / 亚秒夹到 1s / 同层其它键共存七个分支。

`ConnectionError::Timeout { duration_ms }` 一并改成报**实际使用**的 `connect_ms`（原来固定报全局值，设了覆盖之后会报错数字骗人）。

**UI 链路**（编辑态与新建态同源，不判断 `editing`）

- `pages/error_page.rs`（新文件）：三张卡——① 超时（`Input` + 「毫秒」后缀 + 两行说明，其中一行把全局默认值写成具体数字）；② 连接生命周期（关闭 / 校验两项禁用说明）；③ 出错与恢复（回滚 / 恢复 / 重试 / 取消检查四项禁用说明）。
- 实体 `error_connect_ms` 与 `session_schema` / `session_keepalive` 并列，一路穿到 `cloned_state`：`mod.rs`（字段）→ `state.rs`（`state_inputs` / `Self` / `ClonedDialogState` 字段与构造 / 回读 / `collect` 写回 / `draft_to_save_input` 写回）→ `staging.rs`（`ConnectionDraft` 字段 + 快照 + `apply_draft`）→ `render.rs`（取实体 + 两处 `cloned_state` 实参 + 派发）。
- **回读段无条件写回**（含清空）：从 A 连接切到 B 连接时输入框不能残留 A 的覆盖值，否则保存会把 A 的超时写到 B 身上。这一点与 `session_schema` 的既有写法不同（那里只写不写空），是本刀的有意收紧。
- 进树：`nav_nodes` 网络型 7 行 / 文件型 6 行，`Errors` 收尾（与 DBeaver 四顶层页的收尾位置一致）；`nav_tree.rs` 副标题只在**覆盖**时报「N ms」，继承是默认态不报。

**验证**

| 项 | 命令 | 结果 |
| --- | --- | --- |
| 静态 | `cargo check -p rds-connection-dialog --tests --offline -j 1` | 零错零告警 |
| 宿主 | `cargo check -p rds-workbench --offline -j 1` | 零错 |
| 依赖 | `cargo check -p rds-engine --offline -j 1` | 零错 |
| 单元（模型） | `cargo test -p rds-connection --lib --offline -j 1` | **173 passed**（170 + 3 条 `TimeoutSettings`） |
| 单元（对话框） | `cargo test -p rds-connection-dialog --lib --offline -j 1` | **166 passed**（165 + 1 条 `connect_timeout_override_wins_over_global`） |
| 窗口 | `cargo test -p rds-connection-dialog --test dialog_window_smoke --offline -j 1` | **3 passed** |
| 跨 crate | `cargo test -p rds-workbench --test connection_render_matrix --offline -j 1` | **14 passed** |

**仍未做**

- 计划里"设 3000ms 指向黑洞地址，连接应在 ~3s 失败"的**端到端实测**没做（本会话无对端环境，且预览 exe 建不了窗口）。已用纯函数单测覆盖到"值 → duration"这一段；剩下"duration → tokio 真的在 3s 掐断"属 tokio 语义，等有库环境时补一次手工实测。
- 视觉核验（同上，用户侧跑预览 exe）。
- 六项禁用项若将来接上消费点，先回本文件补一行矩阵再发布。
- 提交：`feat(connection-dialog): 错误和超时页接入连接级建连超时覆盖`

### 刀 9 · 保存语义（原估 1.5 人日；**实际拆成 9a / 9b**，9c 已由持久层满足）

> 拆分原因（2026-12-08）：四件事里「UNCHANGED」写歪会**静默丢数据**（用户改了一个字符却判定"没变"，改动不落盘），
> 属于必须单独一刀、单独验证的风险项；「校验 + 定位」是纯加值、可纯函数单测。混在一刀里，
> 出问题分不清是判据错了还是比较错了。

#### 刀 9a · 逐页校验 + 定位（**已完成并合入 `main`**）

- **单一判据**：新增 `pages/validation.rs` —— `Missing { node, message }` + `missing_list(..) -> Vec<Missing>`
  （**不短路**，一次收全部缺口）+ `blocker_message()` + `has_missing_at()`。`helpers::save_blocker`
  降级为它的「首项视图」，并标 `#[cfg(test)]`：只作措辞回归护栏（`helpers/tests.rs` 那 20+ 条断言继续锁顺序与文案）。
- **定位**：`do_test` / `do_batch_commit`（编辑态）在 `collect` 返回 `None` 时，按 `missing_nodes.first()` 写
  `active_node` —— 左树跳到缺口页；结果行文案变成 `页面 › 缺什么`（如「连接设置 › 请填写连接名称」）。
- **树上 `!`**：`nav_tree::render_item` 在 `blocked_hint` 为真时，给缺口节点打 `danger` 色 `!`；
  未拦截过不出现（避免一进编辑态满树红点，"没填"和"填错了"在用户眼里就没区别了）。
- **地址标红**：新增 `helpers/form.rs::form_field_danger`，只加一颗 4px `danger` 圆点、标签文字仍走 muted
  （`danger` 压 muted 不足 4.5:1，12px 正文不合格；与 `header_label_state` 同口径）。落点：文件型「地址 / URI」行、网络型「URI」行。
  名称 / 驱动仍走 Header 已有的圆点。
- **为什么不给输入框描边标红**：`vendor/gpui-component/src/input/input.rs` 的 `Input` **没有** `invalid`，
  只有 `input/group.rs:91` `InputGroup::invalid(bool)`；包一层 `InputGroup` 会改变本对话框输入框的视觉基线
  （全仓唯一用法在 `crates/app/src/sql_lineage_window.rs:897`）。要动就是一次全局视觉口径变更，不在本刀偷偷做。
- **验证**：`cargo check -p rds-connection-dialog --tests` 零错零告警；`--lib` **172 passed**（166 + 6 条新增判据测试）；
  `dialog_window_smoke` **3 passed**；`connection_render_matrix` **14 passed**。
- **仍未做**：真实窗口里的人眼核验（预览 exe 在 agent 会话里建不了窗口）；缺口目前全部落在「连接设置」页——
  结构已经支持跨页（`Missing.node`），但"网络通道引用失效"这类跨页缺口**尚未升级为拦截项**（会改变保存行为，留到有消费点时再定）。
- 提交：`feat(connection-dialog): 保存前缺口定位（单判据 + 跳页 + 树上标记）`

#### 刀 9b · UNCHANGED + 重连询问（**两半都已完成并合入 `main`**）

**UNCHANGED（已完成并合入 `main`）**

- **难点（开工前调研结论）**：`props` 的"驱动默认值同步"发生在 `render`（render 是权威同步点）。
  若基线在 `load_for_edit` 之后、`open()` 里面取，会与"同步之后的 props"产生**假差异**，UNCHANGED 永不成立。
- **落地**：
  - 新增 `save_fingerprint.rs`：`save_fingerprint(&DataSourceSaveInput) -> String`（每段带长度前缀 + `\u{1}` 分隔）
    + `fingerprint_unchanged(baseline, current)`。
  - **防漏字段的机制是编译期 + 测试双保险**：指纹里对 `DataSourceSaveInput` 做**穷举解构**（不带 `..`），
    上游加字段这里直接编译失败；单测 `fingerprint_covers_every_field` 对 20 个字段各改一次、断言指纹必变，
    并断言"用例条数 == 字段数"（加字段忘补用例也会红）。
  - 状态：`ConnectionDialogState.save_baseline: Rc<RefCell<Option<String>>>`，`open()` 每次清空；
    `render` 在「驱动已解析 + 驱动属性默认值已同步」之后用 `collect_current()` 取一次
    （`collect_current` = `cloned_state` + `collect`，与「保存并退出」**同一条装配路径**，因此基线等于"此刻保存会写出什么"）。
  - 保存：`do_batch_commit` 的编辑条目先比指纹，一致则不 push 进 `pending`（不写库、`updated_at` 不动、不需要重连）；
    若此时也没有草稿，直接关窗并给「未检测到改动：连接保持原样（未写入数据库，更新时间未变）」。
  - **安全方向**：基线缺失（表单没填够 / 驱动没解析出来）⇒ 一律按"有改动"处理，宁可多写一次。
- **验证**：`cargo check -p rds-connection-dialog --tests` 零错零告警；`--lib` **176 passed**（172 + 4 条指纹测试）。
- **仍未做（如实记录）**：
  ① "改一个字符再保存 → `updated_at` 不变"的**端到端实测**没做（需要真窗口 + 真库，预览 exe 在 agent 会话里建不了窗口）；
  ② 关窗那句提示**不会出现在状态栏**——`ConnectionDialogHost` 目前没有"发一条非保存类提示"的通道，
  要补的话是新增一个默认空实现的 trait 方法（连带 workbench 侧实现），已列入按需项，不在本刀擅自开口子。

**重连询问（已完成）**

- **宿主能力（两条，都带默认实现）**：`ConnectionDialogHost::is_connection_open(conn_id) -> bool`（默认 `false`）
  与 `reconnect_connection(conn_id, cx) -> bool`（默认 `false`）。默认值的方向是**不打扰**：
  宿主没接能力时保存流程与以前逐字节一致，绝不会对着草稿箱里一堆没连上的连接弹无意义确认。
- **workbench 实现**：`is_connection_open` = `nav_runtime::is_connected`（导航树同一个判据，不另算一套）；
  `reconnect_connection` = `disconnect_entry` → `connect_entry(conn_id, 当前项目根)`，
  返回"是否**已发起**"而不是"是否连上"——建连在后台线程，成败由导航泵回填，这里不替它下结论。
  断不开就直接 `false`（带着旧连接继续跑，比报个错更糟）。
- **判据抽成纯函数**（新文件 `reconnect.rs`）：`needs_reconnect_prompt(will_write, answered, is_open)`
  与 `should_reconnect(answered, wrote_this_connection)`，5 条单测钉住"什么时候问 / 什么时候不问"。
  抽出来的理由很实在：这三条判据是交互正确性的要害，而它长在 render 闭包里、只有真窗口能跑。
- **交互**：footer 顶部横贯一条确认条（提示 `连接「X」正在进行中…`）＋ 两按钮
  「只保存，稍后手动重连」/「保存并重连」。确认条在场时「测试连接 / 保存 / 保存并退出」置灰
  ——此刻下一步只能是二选一；「取消」始终可点。配色只用 `list_hover` + `border` 两个 token。
- **状态机**：`reconnect_prompt: Rc<RefCell<Option<(id, name)>>>`（有值 = 显示确认条）＋
  `reconnect_decision: Rc<RefCell<Option<bool>>>`（已作答）。**为什么要第二份**：确认条收起来之后
  与"还没问过"都是空，只靠 prompt 分不清，「保存并退出」重入会反复追问。
- **两条实现细节（都是踩过的）**：
  ① 询问位置必须在 `staging_flush` **之前**——第一遍在这里返回，草稿只会在作答后的第二遍刷一次；
  ② footer 里两个按钮的闭包**各写一遍**，不要抽成"返回闭包的工厂函数"：gpui 的高阶生命周期签名
  过不了 `Fn` 的推断，实测报 `` implementation of `Fn` is not general enough ``（4 个 error）。
- **失败路径**：落库失败时续体把 `reconnect_decision` 清回 `None`，下次点保存重新问一遍
  （否则会出现"问过了、这遍没存成、新配置生效却没人重连"的错位）。
- **验证**：dialog check 零错零告警；`--lib` **181 passed**（176 + 5）；smoke **3**；matrix **14**；
  `cargo check -p rds-workbench` 零错零告警。
- **仍未做（如实记录）**：真窗口里的观感（确认条高度 / 文案换行 / 两按钮与右簇的视觉对齐）**未经目视确认**；
  「连接确实处于打开态」的端到端实测也没做（需要真库 + 真窗口，预览 exe 在 agent 会话里建不了窗口）。

#### 刀 9c · 解除引用即清口令（**已由持久层满足，无新增代码**）

- `data_source_service.rs:1704-1713` `project_connection_from_input`：`input.save_password == Some(false)` →
  `password_encrypted = None`（P0-4）；`collect` / `draft_to_save_input` 已写 `save_password: Some(self.save_credentials.get())`；
  `state.rs` 已有既有测试断言「关掉保存凭据 → `save_password == Some(false)`」。语义与 DBeaver 一致：**置空，不留旧值**。

### 刀 10 · 收尾（**已完成**，2026-12-08）

原计划三件事，实际做成四件——**计划里那两项有两项不成立**，理由都写在下面。

**(a) 对话框加宽 61.25 → 67.5rem（980 → 1080px）**
编辑态换成「左树 + 内容区」后，内容区只剩 980 − 左树 13rem ≈ 772px，两列表单在窄屏下反复折行。只改 `crates/workbench_shell/src/ui.rs` 一处常量 `DIALOG_EDIT_WIDTH`（高度 `DIALOG_BODY_HEIGHT` = 32.5rem、行高、列宽各自独立不跟着变）；设置页弹层有自己的 `SETTINGS_PAGE_WIDTH` = 61.25，两处已不再同档——`ui.rs` 与 `helpers/dialog_width` 的文档、`helpers/tests.rs` 的 `dialog_width_is_clamped_to_the_window` 注释一并改口径（常量值本身没动，用例仍绿）。

**(b) 死符号清理**
- `services/driver_service.rs`：删 `list_driver_files` / `install_driver`（只返回"后续版本开放"占位错误）/ `check_driver_for_project` + `DriverAvailability`（全仓 grep 只命中定义处），连带不再需要的 `DriverFile` / `ProjectConnectionStore` 导入；结构注释写明「驱动安装真实入口是插件管理页 `show_plugin_manager`」。保留 `new` / `get_available_drivers` / `get_data_source_types`（`data_source_service.rs` 仍在调）。
- `services/secret_integration.rs`：删两个无人调用的 `None` 默认目标包装 `ensure_secret_registered` / `remove_connection_secret`（`_at` / `_gated` 变体仍在用，调用点 10 处）；`remove_connection_secret_at` 的文档补一句"两个入口会在该删哪个库上产生分歧"。
- `mod.rs`：删 `#[allow(dead_code)]` 的两个孤儿 `conn_display_name` / `saved_result`——它们是"保存并退出"改成批量提交后剩下的单条成功行构造器，生产路径已不调用，只靠 `#[allow(dead_code)]` 活着。随之把 `helpers/tests.rs:454` 的 `saved_result_keeps_connection_id_out_of_the_summary`（守 #32 B 案「ID 不进可见文案」）**换成守口径本身**的 `batch_success_message_never_carries_a_connection_id`：现在成功文案只剩条数（`已保存 {total} 条连接…`），连接 ID 在结构上就进不去，原用例守的是一个不再存在的函数。库用例总数 **181 不变**（删一换一）。

**(c) 调试探针该留的留、该删的删**
`render.rs` 删掉 3 处 `tracing::info!("【探针】…")`（测试连接 / 保存 / 保存并退出）及只为打日志存在的 `driver_now` / `url_now` 局部量，文件内现无 `tracing::`；`staging.rs` 那 1 处正常日志保留。

**(d) 文档漂移（本轮最值得记的一条）**
`pages/driver_props_page.rs` 的说明原写「引擎尚未把驱动属性注入连接串（后端未接），当前不改变连接行为」——**这句是错的**，留着会让用户不敢填、也让后来人以为这里没有消费点。现读代码取证：`connection_service/runtime.rs:531` 调 `apply_driver_properties`（`:842` 实现，逐键塞进 `DriverConnectionConfig.driver_properties`），消费端 `crates/driver/src/factory.rs`：SQLite `:39` / DuckDB `:102` 走 `new_with_properties`、MySQL `:135-144` 把 `prefer_socket` 写进连接串、PG 的键落 `tokio_postgres::Config`（刀 6 已实证 `keepalives_idle` 生效、**未知键会让连接直接失败而不是被忽略**）。文案改为「键值随连接保存并注入驱动配置；只填目标驱动真正认的参数名——写错的键会让连接直接失败，而不是被忽略」。`general_page.rs` 里"还在后端未接状态"的半句同样改掉；`connection_dialog/mod.rs` 的模块头按双壳现状重写（原文还写着"Phase B：完整 Tab"）。

**两处「（后端未接）」保留**（`pages/connection_page.rs:375` 显示所有数据库 / `:416` Oracle 连接方式）：逐个 grep 过，两个值只在本 crate 内 `set` / 读回 / 落 `options.show_all_databases`、`options.oracle_naming`，`crates/` 下**没有**任何引擎或导航侧消费点，标注属实。

**§12 原列的另两项，本轮核查后判定「不能按原写法做」：**
- *旧页签索引兼容层收尸*：`dialog_tab_defs` / `normalize_tab_index` / `visible_tab_index` / `legacy_tab_of` / `node_of_legacy_tab` **删不得**——新建态仍是页签壳（`shell_for(editing)` 的 `Tabs` 分支），且磁盘上的旧草稿仍带 `active_tab`（`staging.rs:484` 还原时要 `normalize_tab_index`）。留着不是历史包袱，是双壳并存的必需接缝。
- *i18n 全量*：不在收尾刀里夹带，已另立**刀 11**（见下节）。

**提交**：`chore(connection-dialog): 收尾——对话框加宽到 67.5rem / 清死符号 / 去掉调试探针 / 修文档漂移`

**验证（全绿）**：`cargo check -p rds-connection-dialog --tests` 0 错 0 告警；`--lib` **181**；`dialog_window_smoke` **3**；`connection_render_matrix` **14**；`cargo check -p rds-workbench` 与 `-p rds-workbench-shell` 均 0 错 0 告警。**仍未做**：视觉人眼核验（预览 exe 在 agent 会话里建不了窗口，只能用户侧跑），故 §11「视觉经人工核验」一条保持未勾。

### 刀 11 · 编辑态左树与七页文案 i18n（**已完成**，2026-12-08）

刀 10 明确挂账的那一项：本计划**产出/改写**的文案在英文模式下仍显示中文。这一刀只收这一段，不是「`connection_dialog` 全量英文化」。

**(a) 先扫描再定范围（三轮）**
`.rds/tmp/scan_i18n.py` → 文件总数 1243 / 已包 `tr` 385 / 待定 506；`scan_i18n2.py` 排掉注释后静态 366 + 带插值模板 175；`scan_i18n3.py` 把上一行并入判断、剔掉跨行 `tr(`，聚焦到 `pages/` 只剩 58 条候选。**关键发现：大部分「未包 tr」是按设计正确的**，不能一把梭：

- `RefModalLabels` / `RefField.placeholder` / `FilterRow.label` 这类结构体存的是**中文 key**，渲染出口才 `tr()`（`helpers/ref_picker.rs:160` 注释、`:274 tr(field.placeholder)` 为证）——给它们再包一层会把「查表键」翻成英文，`tr` 查不到反向条目，反而更糟。
- 带插值的 `format!` 模板**本仓没有 i18n 机制**：`format!` 首参必须是字面量，全仓 `tr(` 内带 `{}` 的写法先例为 0（只有 3 处无关的 `from_str("{}")`）。要支持得先造占位符方案，属另一件事，不在本刀。

**(b) 实际改动**
- `pages/mod.rs`：`nav_label` 七个节点全走 `tr`（连接设置 / 常规 / 网络通道 / 会话初始化 / 元数据 / 错误和超时 / 驱动属性）；`network_nav_subtitle`（断链 / 直连）、`driver_props_nav_subtitle`（未设置）。
- `pages/connection_page.rs`：未选类型的说明句、文件型 hint、驱动未声明字段 hint、第一次配置数据源的两句。
- `pages/driver_props_page.rs`：驱动属性说明句（刀 10 修正过的那句）。
- `pages/general_page.rs`：未选择环境 / 无可覆盖策略 / 只读 capability 三句。
- `pages/filters_section.rs`：`hint_line(theme, tr(WRITE_NOTE))`、`.child(tr(row.label).to_string())`，以及全部静态状态句（未设置（默认隐藏系统库）/ 本连接已覆盖 / 未设置（环境未限制 schema）/ 驱动未提供列级过滤 / 未设置 / （正则）/ 未设置（不影响任何连接））。
- `pages/network_page.rs`：「未引用 = 直连…」hint、「缺失」chip。
- **判定不改**：上面 (a) 的两类；`meta_page.rs` 全部（刀 7 已全 `tr`）；`filters_section.rs` 测试里的示例文案；`#[cfg(test)]` 内的断言字面量。
- locale：`zh.json` / `en.json` 各 **+29 键**（1676 → 1705 键；文件行数 1707，含收尾 `}`），只追加不动既有条目，UTF-8 无 BOM、CRLF、两空格缩进。追加脚本 `read_text()` 的通用换行把正文读成了 LF，用 `.rds/tmp/fix_eol.py` 统一回 CRLF（LF_ONLY=0），`git diff` 因此只有 31 增 2 减（2 减是末条补逗号与收尾 `}`）。

**(c) 补一条守卫**
`crates/shared/src/i18n.rs` 的 `connection_dialog_labels_are_localized` 列表 +14 个 key（七节点标签 + 断链/直连/未设置 + 数据库/架构/表 \/ 视图/列/面板级/缺失）。**为什么要有这条**：`tr` 未登记时静默回退中文，英文界面里露一句中文不会报错——只有逐个钉住才会红。

**本刀明确没做（如实记录）**：`pages/` 之外的旧面板（`managers.rs` 14 条、`ref_picker.rs` 32 条、`config_center.rs` 9 条、`config_center_vault.rs` 8 条、`type_tree.rs` / `project_picker.rs` / `staging.rs` 各 3 条等）仍是中文；带插值的 `format!` 模板仍为中文。**这两项里前者的后一半与后者已由刀 12 收掉**（见下节）：刀 12 补齐了 `pages/` 全部 211 条字面量的译文并加了静态守卫，`pages/` 之外的面板仍未动。

**提交**：`feat(connection-dialog): 编辑态左树与七页文案接入 i18n`

**验证（全绿）**：`cargo check -p rds-connection-dialog --tests` 0 错 0 告警；`--lib` **181**；`dialog_window_smoke` **3**；`connection_render_matrix` **14**；`cargo test -p rds-shared --lib` **92**（含键集合对齐与上面那条新守卫）；`cargo check -p rds-workbench` / `-p rds-workbench-shell` / `-p rds-connection-dialog --examples` 均 0 错 0 告警。**仍未做**：EN 模式下的视觉核验（同刀 10，预览 exe 在 agent 会话里建不了窗口）。

### 刀 12 · 占位符模板机制 + `pages/` 词表补齐（**已完成**，2026-12-08）

刀 11 收尾时我把两件事挂账：带插值的 `format!` 没有 i18n 机制、`pages/` 之外的面板仍是中文。本刀先做前者，并顺带发现刀 11 **并没有真的把 `pages/` 翻完**。

**(a) 先戳破一个假机制（本轮最值得记的一条）**

`network_page.rs` 原有 10 处写成 `tr_dyn(&format!("改跳失败：{msg}"))`。这看着像翻译，**实际从不命中**：`format!` 先把变量值拼进了句子，拼好的串再当 key 去查表，表里不可能有「改跳失败：connection refused」这种带具体错误文本的键，于是英文模式下照旧显示中文。全仓 `tr(` 里带 `{}` 的先例是 0（只有 3 处无关的 `from_str("{}")`），说明这条路本来就没通过。

为什么不能反过来：`format!` 的首参必须是**字面量**，把 `tr()` 的返回值当格式串用不成立。所以正确形态只能是**把模板本身当 key**。

**(b) 新机制：`shared::i18n::tr_fmt`**

```rust
pub fn tr_fmt(zh: &'static str, args: &[&dyn std::fmt::Display]) -> String
```

- 占位符一律写 `{}`，按**位置**依次填；英文译文可以按自己的语序重排（`"{} 跳"` → `"{} hops"`）；
- 只有**含自然语言词句**的句子进词表；纯分隔符拼接（`"{} · {}"`）仍用 `format!`。例外是全角标点：`"{}："` → `"{}: "` 这类也进表；
- 参数个数与占位符不一致时**不 panic**（界面文案不该让进程崩）：`debug_assert` 在开发/测试期直接红，release 下缺的参数保留 `{}` 原文、多余参数忽略；
- 顺带加了 `is_registered(zh) -> bool`：判断「这句在英文下会不会露中文」而**不必切换全局语言**（`LOCALE` 是进程级状态，测试并行时切换会串味）。

`tr_fmt` 落地的调用点（共 23 处，全部去掉 `tr_dyn(&format!(...))`）：`pages/mod.rs` 两条副标题；`filters_section.rs` 五行摘要（含「所有连接：」前缀与「（正则）」后缀）；`general_page.rs` 环境摘要；`connection_page.rs` 信息条三句、复用说明两句、非凭据认证说明；`error_page.rs` 建连超时 hint；`network_page.rs` 摘要/停用计数/路线来源/整链与单节点测试结果/改跳失败/档案跳数共 12 处。

**(c) 词表补齐（本刀的主要体量）**

按源码扫 `tr("…")` / `tr_fmt("…")` 字面量与 `en.json` 比对：`pages/` 共 **211 条字面量，只有 72 条真的登记过**——剩下 **139 条**虽然包了 `tr`，`en.json` 里根本没有，英文模式会原样显示中文。刀 11 当时只钉了 20 来个抽样键，所以「刀 11 完成」这个结论**只对被我改到的那几句成立**，我把它说过头了。

139 条一次补齐（逐条给英文，脚本 `.rds/tmp/add_i18n_t2.py` 里有全文；缺一条就报错退出，不允许静默漏译）。词表 **1705 → 1844 键**，两份仍键集合一致、`zh` 键=值、UTF-8 无 BOM、CRLF、两空格缩进。

**(d) 两条守卫**

1. `shared` 新增 `template_placeholder_counts_match_between_zh_and_en`：扫全表，**译文占位符个数必须与中文键一致**（少一个＝英文界面少一段信息，多一个＝露出没填的 `{}`），同时校验模板键在 `zh.json` 里键=值。
2. `connection_dialog` 新增 `pages_have_no_untranslated_tr_literals`：按 `CARGO_MANIFEST_DIR` 扫 `pages/*.rs` 的 `tr(` / `tr_fmt(` 字面量，逐个过 `is_registered`；跳过 `//` 注释行，并要求字面量总数 > 150（防止扫描器自己失效后静默通过）。

第 2 条的**反向验证**（这条比「跑绿了」重要）：临时从 `en.json` 删掉 `"毫秒"` 再跑，用例变红并精确报 `error_page.rs:47 「毫秒」`；按字节还原后复跑变绿。中途踩到一个坑：`Copy-Item` 还原会**保留源文件的旧 mtime**，cargo 认为 `en.json` 没变、不重编，于是测试用的是旧二进制里 `include_str!` 的旧内容——必须先刷新 mtime 再跑，否则会误判成「还原失败」。

**提交**：`feat(i18n): 占位符模板 tr_fmt + 补齐 pages 全部译文与静态守卫`

**验证（全绿）**：`cargo check -p rds-connection-dialog --tests` 0 错 0 告警；`--lib` **182**（181 + 新守卫）；`dialog_window_smoke` **3**；`connection_render_matrix` **14**；`cargo test -p rds-shared --lib` **95**（92 + 3 条 tr_fmt / 占位符用例）；`rds-workbench` / `rds-workbench-shell` / `--examples` 三处 check 均 0 错 0 告警。**仍未做**：EN 模式下的视觉核验（预览 exe 在 agent 会话里建不了窗口）；`pages/` 之外的面板（`managers.rs` / `ref_picker.rs` / `config_center*.rs` / `type_tree.rs` / `staging.rs` 等）仍是中文。

### 刀 13 · 编辑态四条定义收敛 + 「查询前 SQL」真释放（**已完成**，2026-12-08）

刀 12 收尾后用户对**编辑态**补了四条定义，这一刀只收这四条，没有别的夹带：

1. **没有草稿概念**——编辑态不该出现「暂存」这套动作；
2. **只针对这一条连接**——提交的作用域是当前这条，不是批量；
3. **底部按钮只有测试连接 / 取消 / 应用**——不是「保存 / 保存并退出」；
4. **必须真正释放「查询前 SQL」**——不做假开关。

**(a) 提交一：编辑态三按钮（`011c64c2`，移植到 `main` 为 `e8e4239f`）**

- `footer.rs` 整体重写：新增 `pub(crate) enum FooterMode { Create, Edit }`，`Footer` 加 `mode` 字段；原来的 `do_batch_commit` **改名 `do_commit`**——同一个闭包按态分流，不复制两份提交路径（复制出来的两条路早晚各自漂移）。
- `Create` = 测试连接 · 取消 / 保存 / 保存并退出；`Edit` = 测试连接 · 取消 / 应用（`.when(mode == Edit, |b| b.primary())`，新建态 primary 仍归「保存」）。
- 重连确认条四段文案分态：编辑态「只应用 / 应用并重连」，新建态「只保存 / 保存并重连」。
- 取消的 tooltip 也分态：「本次修改不保存」（编辑态）/「草稿会保留」（新建态）；`staging_flush` 只在 `Create` 调——编辑态本就不该有草稿。
- `render.rs`：`drafts` 收集段与 `staging_flush` 用 `editing.is_none()` 门控；失败分支 `remove_drafts_at`、成功分支 `staging_clear` 同样只在非编辑态（编辑态可能还有用户没提交的草稿，清掉就是替他丢东西）。
- 两处快捷键（`SaveConnection` 与 `InputEnter.secondary`）改为「编辑态走 commit、新建态走 stage」；`do_stage` 在编辑态的兜底提示改成「编辑态不暂存：本次修改在点「应用」时写入」。
- locale +7 键（1844 → 1851），其中「本次只写库，不动正在运行的连接」是刀 9b 就用了 `tr()` 却一直漏登记的。

**(b) 提交二：「查询前 SQL」全链路（`0603620f`，移植到 `main` 为 `0f79ada8`）**

先划清语义（与刀 6 的「Bootstrap SQL 不做」不是一回事，别再拿那条理由挡这个）：

| | 时机 | 本刀 |
| --- | --- | --- |
| Bootstrap SQL | 建连后**一次性**（重连再跑） | 刀 13 时未做；**刀 14 已落地**（见下节） |
| 查询前 SQL | **每条**用户语句下发前 | 本刀实现 |

> 2026-12-08 补：刀 6 当时"不做 Bootstrap"的两条理由里，**"没有建连后钩子"已经不成立**——刀 6 自己就建了两处（`runtime.rs:546-563` 首连 / `connection_manager.rs:1039` 重连）。留下的唯一理由是安全面（不能给连接配置开一个绕过策略的自由 SQL 口子），刀 14 用白名单收窄解决。

四处边界都写进了代码注释与页面文案，两边必须一致：

- **位置**：`engine::services::sql_service::execute` 的非事务分支内、schema 上下文应用之后、`is_dql` 判定之前；显式事务里（含 `auto_begin`）**不执行**——事务里插语句会打乱用户自己的语句序列。
- **失败**：本次查询失败，错误带「查询前 SQL 执行失败（本次查询未下发）」+ 真正失败的那句；同时按 `record_history` 给**用户那条语句**记一条失败历史（不是给前置语句另立一条，用户看到的是他那条失败了）。
- **缓存**：设了本项后该连接**既不读也不写**结果缓存。这是「假释放」最容易漏的一处——缓存命中会直接返回，前置语句根本没机会跑。
- **策略**：前置语句同样过 `parse_and_route` + `policies.check_statement`，只读环境里的写语句在这里被拦（reason 写明「查询前 SQL 被环境策略拦截（本次查询未下发）」）。

实现要点：

- `connection/model.rs`：`SessionSettings` 增 `pre_query_sql: Option<String>`，只 trim 首尾——**中间换行必须原样保留**，否则 `--` 注释会吃掉后面所有语句；`apply_to_advanced_options` 的移除判据从「`default_schema` 非空」放宽为「两者皆空才移除 `session` 键」，避免清 schema 时连带删掉查询前 SQL（已加用例 `session_settings_pre_query_survives_schema_clear` / `session_pre_query_keeps_inner_newlines`）。
- `driver/utils.rs`：`pub fn session_pre_query_sql(advanced_options) -> Option<String>` 纯函数，**不做方言过滤**——内容就是用户写的 SQL，猜方言只会让配置静默失效。
- 对话框：`session_pre_query: Entity<TextareaState>`（多行；单行 `Input` 会吞换行，用户看到的和执行的就成了两回事），`collect` / `draft_to_save_input` / `ConnectionDraft` / `load_for_edit` 全接线；`load_for_edit` **先清空再回填**，否则连接没有 `advanced_options` 时会残留上一条连接的 SQL。
- 页面：`session_page.rs` 新增第 ③ 段「查询前 SQL」+ 两条 hint；原来那行禁用的「Bootstrap SQL」删掉（它属于「本刀不做」，留着只会让人以为差一点就通），禁用区改列「隔离级别 / 空闲回收」两项。
- 左树副标题：有 schema 报 schema，否则有查询前 SQL 报「查询前 SQL」。
- locale +4 键（1851 → 1855）。

**(c) 验证：新增一条端到端探针**

`crates/engine/tests/pre_query_sql_probe.rs`（真 SQLite 文件 + `manager.update_connection_info` 注入配置），四条断言：

1. 两条 SELECT + 那条 COUNT 自身 → 前置语句执行 **3** 次（每条语句前都跑，含计数语句自己）；
2. 前置语句写错表名 → 本次查询失败，错误里同时出现「查询前 SQL」与表名；
3. 清空配置后不再注入（计数仍是 3，旧配置没残留）；
4. 打开 `use_cache` 连跑同一条 COUNT：第二次比第一次多 1 —— 相等就说明命中了缓存、前置被跳过（假释放）。

第 1 条一开始按 2 写、跑红了：**COUNT 也是用户语句，它自己前面也会跑一次前置**，所以是 3。这个红比绿更有价值——它证明机制不是"建连时跑一次"。

**(d) 合并方式（值得记一笔）**

分支上除了本刀两个提交，还坐着一个 `7031c464`（editor-toolbar 的修复），与 `main` 的 `1e7679c5` **patch-id 完全一致**——同一改动被并行会话在两条线上各提交了一次。所以没有走 `merge`（会把重复改动再落一次），而是把本刀两个提交 `cherry-pick` 到 `main`，再删分支；`git diff <分支 tip> main` 为空，两棵树内容逐字节相同。

**提交**：`feat(connection-dialog): 编辑态收敛为「测试连接/取消/应用」三按钮，提交只含这一条连接` + `feat(connection-dialog): 会话初始化页真正释放「查询前 SQL」`

**验证（全绿）**：`cargo check -p rds-connection-dialog --tests` 0 错（唯一 warning 在依赖 `rds-paths`，非本刀引入）；`--lib` **182**；`dialog_window_smoke` **3**；`connection_render_matrix` **14**（注意包名是 `rds-workbench`，不是 `rds-connection-dialog`）；`rds-shared --lib` **95**；`rds-connection --lib` **178**；`rds-driver --lib schema_context_tests` **7**；`pre_query_sql_probe` **1 passed**（四条断言）。**仍未做**：视觉人眼核验（同前几刀，预览 exe 在 agent 会话里建不了窗口）；显式事务内不执行这一条只有代码与文案、没有探针覆盖。

**合计约 14 人日**（不含真实环境回归等待时间；刀 11 / 12 / 13 在挂账里，未单列）。

---

### 刀 14 · 补上 DBeaver 的「Bootstrap SQL」（**已完成**，2026-12-08）

**起因**：用户问「Bootstrap SQL 与查询前 SQL 的差异是什么，有没有对齐 DBeaver」。取证结论是**没对齐，而且是两层不同的东西**——刀 13 只实现了「每条语句前」，DBeaver 的 Bootstrap 是「建连后一次」。用户据此定：补上 Bootstrap，两个控件各管一段。

**(a) DBeaver 侧取证（本地 `D:\RdataStation\RDS\dbeaver-ref`）**

| 事实 | 位置 |
| --- | --- |
| `initQueries` 是 `List<String>`，不是单条 | `DBPConnectionBootstrap.java`（类注释：Bootstrap properties are applied to each opened connection after data-source initialization） |
| 执行点：context 打开时按序逐条跑，带 `GeneralUtils.replaceVariables` 变量替换 | `AbstractExecutionContext#initContextBootstrap`（:113-143） |
| 单条失败且未勾 `ignoreErrors` → 抛 `DBCException`（**整条连接失败**）；勾了 → `log.warn` 继续 | 同上 |
| UI tooltip：SQL queries to execute right after connection establishment | `ConnectionPageInitialization.java:351-353` + `UIConnectionMessages.properties:428` |
| 全仓**没有**「每条语句前」的前置钩子 | `SQLEditorListener.beforeQueryExecute` 只是 UI 回调 |

**(b) 先只改文档（提交 `ba0c7e0d`）**

修掉两处已失效的论据，不夹带代码：本节刀 13 表里的「刀 13 时未做」改成「刀 14 已落地」+ 失效理由补注；`docs/analysis/DBeaver连接配置页机制分析-2026-12-07.md`（gitignore，不入库）补 §12.4「DBeaver Bootstrap SQL 的真实语义」六条证据，并把 §12.0 / §12.1 / §13.1 里「DBeaver 同样不把初始化当致命错误」这种对 Bootstrap 不成立的话改掉。

**(c) 实现（两个新字段 + 一个新模块 + 两处接线 + 一张卡）**

- `connection/model.rs`：`SessionSettings` 增 `bootstrap_sql: Option<String>` / `bootstrap_ignore_errors: bool`。两处刻意设计：`from_advanced_options` 里 **bootstrap 为空则强制 `ignore=false`**；`apply_to_advanced_options` 落库用 `ignore && bootstrap_set`——防「只有一个忽略开关、没有语句」的假开关。合并判据从 `schema_set || pre_query_set` 扩成三项。
- 新模块 `engine/src/services/session_init.rs`：`bootstrap_statements()`（切分 + 逐条白名单，错误带「第 N 条（第 M 行）」）、`apply_bootstrap()`（按序执行，返回已处理条数）、`check_allowed()`、`first_word()`（跳注释取首关键字）、`one_line()`（日志截断），7 条单测。
- **白名单口径**：`SET`（拒 `GLOBAL` / `PERSIST` / `PERSIST_ONLY`）、`USE`、`RESET`、`ALTER SESSION`（Oracle 写法，其他 `ALTER` 拒）、`PRAGMA`（拒 `writable_schema`）；含 `rds_global` 一律拒。中途从「只 SET/USE/RESET」扩到这套，原因：只允许前三者会让这项在 Oracle 与 SQLite 上变成**一句也写不出来的死开关**。**白名单违规永远致命**，勾「忽略错误」也不放过——那是配置错误，不是运行时故障。
- 接线复用刀 6 已建的两处建连后执行点：`connection_manager.rs` 把 `apply_session_default_schema` 重写为 `apply_session_init`（先 Bootstrap 后默认 schema，Bootstrap 失败 `remove_connection` 并 Err）；`runtime.rs` 首连在 `add_connection` 之后、落 schema 之前调，失败则 `close_connection` + `release_tunnels` + Err。
- 页面：会话初始化页第 ④ 张卡「Bootstrap SQL」（`Textarea` 4.5rem + `Switch` 忽略错误 + 3 条 hint）；`mod.rs` / `state.rs`（含 `ClonedDialogState` 36 参）/ `staging.rs`（快照 / 比较 / 恢复）/ `render.rs` 全链路接线。locale 1855 → 1859。

**(d) 连接池边界（实测发现，写进了代码与页面文案）**

Bootstrap 执行的是**建连当下那一条物理连接**的会话状态。DBeaver 每会话只有一条物理连接，所以「建连后一次」= 整个会话生效；我们的 SQLite（`sqlite_pool.rs` pop / replenish）与 MySQL（`mysql_async::Pool`）是连接池，后续 `db.query` 可能换连接。探针里能复现：建连写 `PRAGMA busy_timeout = 4321`，下一次查询读回旧值。PostgreSQL / DuckDB 原生驱动是单连接，没有这个落差。

处理方式：不偷偷 replay（那要按驱动补会话状态重放，MySQL 只为默认 schema 做了 `replay_session_sql`），而是**在页面 hint 里写明边界并指出替代项**——要每条语句都生效请用「查询前 SQL」。模块头注释同步记了这条与证据位置。

**(e) 端到端探针 `crates/engine/tests/bootstrap_sql_probe.rs`（5 条断言，全绿）**

1. `PRAGMA journal_mode` `delete → wal`（真的执行，不是"没报错"）；
2. 白名单拦 `CREATE TABLE`，勾忽略也拦；
3. 第二条**运行期**失败（`SET timezone = 'UTC'` 在 SQLite 上不认）→ 整体 Err 且错误指向第 2 条；
4. 同两条勾「忽略 SQL 错误」→ `Ok(2)`；
5. 无配置 / 只有「查询前 SQL」→ 0 条（两条通道不串）。

两处断言口径是跑红之后改对的，值得记：① 原用 `busy_timeout` 读回当证据，被连接池打脸（换连接就丢），换成 `journal_mode`（写进库文件头）；② 原用 `SELECT * FROM no_such_table` 当"坏语句"，结果被白名单先拦——那测的是规则不是失败策略，换成白名单内但在 SQLite 上会失败的 `SET timezone`。

**提交**：`feat(connection): 会话初始化新增 Bootstrap SQL（建连后一次，含忽略错误与白名单）`

**验证（全绿）**：`cargo check -p rds-engine -p rds-connection -p rds-connection-dialog --tests` 0 错 0 warning；`rds-connection-dialog --lib` **182**；`rds-connection --lib` **180**；`rds-engine --lib services::session_init` **7**；`rds-shared --lib` **95**（locale 键 1859，`zh==en` 且 `zh[k]==k`）；`bootstrap_sql_probe` **1 passed / 5 断言**。**仍未做**：视觉人眼核验（同前几刀）；「测试连接」按钮不跑 Bootstrap（它只 create/ping/drop，页面文案未承诺）；连接池型驱动下的会话重放（记入挂账，属另一刀）。

---

## 7. 顺序与并行度

```
刀0 ──► 刀1 ──┬─► 刀2 ──┬─► 刀5 ──► 刀9 ──► 刀10
              │         ├─► 刀3 ──┤
              │         ├─► 刀4 ──┤
              │         └─► 刀6 ──┘
              └─► 刀7（需先核查）─►
              └─► 刀8（独立，消费点已知）
```
- **必须串行**：刀 0 → 刀 1（壳没换完，内容搬迁没地方放）；刀 9 必须最后（它要给每一页加 `missing()`）。
- **可并行**：刀 3 / 4 / 6 互不相干（都只是"搬一组控件 + 一个子节点"）；刀 7 / 8 与它们也不冲突。
- **依赖**：刀 5 不再与 Header 抢改动——身份已于刀 2 全部下沉，`header.rs` 只剩只读条；`show_system_objects` 最终落在刀 7 的「元数据」页（它是元数据读取开关，不属常规页属性）。

---

## 8. 风险与对策

| # | 风险 | 影响 | 对策 |
| --- | --- | --- | --- |
| 1 | 旧草稿索引兼容 | 用户打开旧草稿落到空白页 | 刀 0 双写 + `node_of_legacy_tab` 单测；序列化仍写旧字段 |
| 2 | 宽度 980 加左树后内容区塌 | 两列行折行、标签列错位 | §5-c 拍板；行宽全走 `ui.rs` 常量，改一处 |
| 3 | `Sidebar` 键盘方向键 / 焦点 | 左树只能用鼠标 | **开工前 30 分钟预检**：读 `vendor/gpui-component/src/sidebar/*` 的键盘处理；不支持则改用 `List` + `ListDelegate`（有 `set_selected_index`，`list/delegate.rs:119`），不留不可键盘操作的树 |
| 4 | 保存语义改动破坏既有回调 | 保存后导航不刷新 | `apply_saved_connections` / `dialog_redraw` 契约不动；只改"什么时候调用" |
| 5 | 三态"继承"被写成复制值 | 全局调整后连接不跟随 | §4.2 硬规则 + 一条单测：继承态保存后 `advanced_options` 里不该出现该键 |
| 6 | `navigator.show_system_objects` 双真相 | 刀 4 后一段时期：该键只有状态字段（`state.rs:1515/1831`、`staging.rs:123`），**没有任何 UI 开关**（`rg show_system_objects crates/connection_dialog` 只命中 state/staging），原「高级页里的旧开关」随 `advanced_tab.rs` 删除而消失 | **刀 7 已闭环**：开关只加在「元数据」页一处（`pages/meta_page.rs`），常规页不再放同名开关 |
| 7 | 元数据/超时页出假开关 | 用户以为调了有效 | §5-b + 刀 7 / 刀 8 前置核查；无消费点一律不发布。刀 8 唯一发布项已抽成纯函数 `effective_connect_timeout_ms` 并加单测，值是否生效不靠"看代码确认" |
| 8 | 刀 6 的 `set_schema` 触发业务回归 | 建连变慢 / 报错阻断 | 已按「只 warn 不阻断」实现（建连 + 重连两处）；**真实 PG 用例仍未跑**（见 §6 刀 6「仍未做」） |
| 9 | 对话框尺寸/布局改动影响 `workbench_shell` 其他面板 | 别的弹窗变形 | `EDIT_WIDTH` 是连接对话框专用常量，改前 `rg` 确认无第二个消费点 |

---

## 9. 验证矩阵

| 层 | 手段 | 覆盖 | 命令 |
| --- | --- | --- | --- |
| 单元 | 映射 / 三态读写 / 校验函数 | 逻辑 | `cargo test -p rds-connection-dialog` |
| 组件 | `examples/preview.rs` 独立窗口 | 七节点切换、表单交互 | `cargo run -p rds-connection-dialog --example connection-dialog-preview` |
| 窗口 | `tests/dialog_window_smoke.rs` | 层与面板真有尺寸（防白板） | `cargo test -p rds-connection-dialog --test dialog_window_smoke` |
| 静态 | clippy + 无硬编码中文 | 质量 | `cargo clippy -p rds-connection-dialog --all-targets`；`rg -n '"[^"]*[\p{Han}]' crates/connection_dialog/src/components/connection_dialog/pages/` |
| 真实环境 | 本地 PG（有则用） | 默认 schema / 建连超时 / SSL 六档 | 手测清单见各刀 |
| 回归 | `rg "active_tab" crates/connection_dialog` | 兼容层只剩映射 | 刀 10 结论：**兼容层保留**（新建态仍用页签壳 + 旧草稿仍带 `active_tab`），只在刀 10 改口径说明 |
| 静态（刀 10） | `rg "allow\(dead_code\)"` / `rg "【探针】"` / `rg "后端未接"` | 死符号 / 调试残留 / 错标 | 分别为：仅剩 `state.rs:621` 的 `cfg_attr(not(test), …)`；`【探针】` 0 处（"探针"仅剩 2 处业务叙述）；"后端未接"文案仅剩 `connection_page.rs:375/416` 两处（已核实无下游消费点）+ `driver_props_page.rs:9` 一处记录该措辞为何被推翻的注释 |
| 视觉 | **人眼过一遍**（jsdom 无布局） | 字号/间距/暗色 | 必须人工，不写在自动断言里 |

每一刀的最低门槛：`cargo check` + 该刀相关单测 + preview 能开且该节点可操作。**不做"先全写完再一起验"**。

---

## 10. 明确不做（及理由）

| 不做 | 理由（已取证） |
| --- | --- |
| 内层页签（网络通道每个 handler 一个 tab） | 我们是同一形态重复 N 次（引用 + 启停），行列表 + 展开已能表达；DBeaver 的页签是装"形态各异、数量不定"的容器（§11.3） |
| 驱动页注册机制（`IDialogPageProvider`） | 我们驱动是数据驱动（`driver_properties` + `config_schema`），不是 Java 插件类加载（§11.4） |
| 连接级「只读」开关 | 与既有环境策略 `readonly` 同义，放两处就是双开关（§11.1） |
| 连接级对象过滤器另存一份 | 与导航树 store 双真相；本计划只加第二入口（§11.2 + §13.2） |
| 列级过滤 | 无列级模型，不假装可用 |
| 自动提交（会话初始化） | `TX_AUTO_COMMIT` 已否决连接级 `SET autocommit`（`editor/model/src/command.rs:544-557`） |
| Bootstrap queries | 只能在 SQL guard 白名单内（`sql/src/guard.rs:12`），安全面未设计 |
| `query_timeout_ms` 全局默认 | 该字段已裁撤，不作为本计划依据 |

---

## 11. 验收标准

- [ ] 编辑态打开后是左树，键盘可达（Tab 进树、上下移动、Enter 进入）；行集合刀 8 起为网络型 7 行 / 文件型 6 行（`nav_shows_only_pages_that_exist` 已钉住）
- [ ] Header 只剩只读身份；名称只在"连接设置"页可编辑（不会出现两个编辑面）
- [ ] 网络通道 / 驱动属性 / 会话初始化 是"连接设置"的子节点，与原型层级一致
- [x] 常规页过滤器入口全部指向既有 store；改完去导航树看到同样效果，`advanced_options` 里没有多出第二份规则（刀 5 落地：五行摘要 + 三个「配置」转发到既有对话框，零新增存储）
- [x] 会话初始化子节点只有两项可编辑（默认 schema / 保活），另三项带原因禁用；默认 schema 落 `advanced_options.session.default_schema`、保活落 `driver_properties.keepalives_idle`，且建连与重连后各下发一次（刀 6 落地；真实 PG 未实测）
- [ ] 三态控件在"继承"态保存后，`advanced_options` 中**没有**该键
- [x] 元数据页只出现一个真开关（显示系统对象，落 `advanced_options.navigator.show_system_objects`），DBeaver 的六项各有一行原因且无控件；该页可从左树进入（刀 7 落地）
- [x] 错误和超时页只出现"打开连接超时"，其余项有说明不给假开关（刀 8 落地：落 `advanced_options.timeouts.connect_ms`，六项禁用行各带原因；端到端"3s 掐断"实测未做，值→duration 已有单测）
- [x] 保存 / 测试被拦下时，左树跳到第一处缺口节点，结果行给「页面 › 缺什么」，缺口节点上出现 `!`（刀 9a 落地：判据单源 `pages::missing_list`，`missing_list_*` 6 条单测；人眼未验）
- [ ] 未改动时保存 → `updated_at` 不变（UNCHANGED 生效）
- [x] 有改动且连接正在运行时保存 → 先问「重连 / 稍后」（`reconnect.rs` 5 条单测钉判据；**真窗口观感未目视确认**）
- [x] 指纹覆盖 `DataSourceSaveInput` 全部字段，漏字段会编译失败 / 测试变红（刀 9b：穷举解构 + 20 字段逐条断言；**端到端 `updated_at` 实测未做**）
- [x] 解除凭据引用后，连接记录里没有残留口令（刀 9c：持久层 `project_connection_from_input` 在 `save_password=false` 时置 `password_encrypted=None`，`data_source_service.rs:1704-1713`；`state.rs` 既有测试断言 `save_password == Some(false)`）
- [ ] 旧草稿（带 `active_tab=2/3/4`）打开后落到合理节点，不空白
- [ ] `dialog_window_smoke` 与 `cargo test -p rds-connection-dialog` 全绿
- [ ] 视觉经人工核验（明/暗两套主题各一次）
- [x] 对话框加宽到 67.5rem（1080px），窄窗口仍按 `dialog_width` 夹住（刀 10；`dialog_width_is_clamped_to_the_window` 三条断言覆盖宽/窄/极窄）
- [x] 本模块无 `#[allow(dead_code)]` 孤儿、无调试探针、无"后端未接"错标（刀 10：`rg 'allow\(dead_code\)' crates/connection_dialog` 只剩 `state.rs:621` 的 `cfg_attr(not(test), …)`）

---

## 12. 新增文件清单（便于评审 diff 形状）

```
crates/connection_dialog/src/components/connection_dialog/
  pages/mod.rs                # 刀0 建的节点模型 + 旧索引映射；刀2 起同时是页面目录入口
  pages/connection_page.rs    # 刀2（已完成，原 general_tab.rs 搬入并改名）
  pages/identity.rs           # 刀2（已完成，原 header.rs 的编辑控件搬入并改名）
  pages/network_page.rs       # 刀3（已完成，原 network_tab.rs 搬入并改名）
  pages/driver_props_page.rs  # 刀4（已完成，原 advanced_tab.rs 的 kv 表）
  pages/general_page.rs       # 刀4 起：环境与策略 + 能力（原 advanced_tab.rs rename 71%）；
                              #   刀5 起：页序改为 环境与策略 → 过滤器 → 能力
  pages/filters_section.rs    # 刀5：过滤器五行摘要 + 转发（filter_rows 纯函数 + 7 条单测）
  pages/session_page.rs       # 刀6：默认 schema + 保活 + 三项禁用说明（三张卡）
  pages/meta_page.rs          # 刀7：显示系统对象开关 + 六项未发布的书面理由（两张卡）
  pages/error_page.rs         # 刀8：建连超时覆盖 + 六项未发布的书面理由（三张卡）
                              #   同刀抽 `effective_connect_timeout_ms`（runtime.rs）并加单测
  pages/validation.rs         # 刀9a：保存前缺口（Missing 带节点 + missing_list 不短路 + blocker_message）6 条单测
  save_fingerprint.rs         # 刀9b：保存指纹（穷举解构防漏字段）+ fingerprint_unchanged，4 条单测
  reconnect.rs                # 刀9b：needs_reconnect_prompt / should_reconnect 判据，5 条单测
  helpers/form.rs             # 刀9a：+ form_field_danger（标签加 4px danger 圆点，不动文字色）
  nav_tree.rs                 # 刀1：左树装配（List + NavTreeDelegate）；刀9a：缺口节点打 `!`
  header.rs                   # 刀2 起：单行只读身份条（不再承载编辑）
```
既有文件改动集中在：`render.rs`（壳 + 缺口提示上移 + 刀 4 的双层派发）、`state.rs`（状态与快照）、`staging.rs`（草稿兼容）、`footer.rs`（保存语义）。`advanced_tab.rs` **已于刀 4 删除**。

刀 10 **不新增文件**，是净删除 + 文案纠正：删 `driver_service.rs` 三个死函数与一个枚举、`secret_integration.rs` 两个死包装、`mod.rs` 两个 `#[allow(dead_code)]` 孤儿（`conn_display_name` / `saved_result`）；改 `workbench_shell/src/ui.rs`（一处宽度常量 + 两处文档）、`pages/driver_props_page.rs`（说明句）、`pages/general_page.rs` / `connection_dialog/mod.rs`（模块头）、`helpers/tests.rs`（换一条守口径的用例）。

刀 11 同样**不新增文件**：改 `pages/{mod,connection_page,driver_props_page,general_page,filters_section,network_page}.rs`（文案包 `tr`）、`crates/shared/locales/{zh,en}.json`（各 +29 键）、`crates/shared/src/i18n.rs`（守卫列表 +14 key）。

刀 12 也不新增文件：`crates/shared/src/i18n.rs`（`tr_fmt` / `fill` / `is_registered` + 3 条用例）、`pages/{mod,connection_page,error_page,filters_section,general_page,network_page}.rs`（23 处调用改用 `tr_fmt`，`pages/mod.rs` 加静态守卫用例）、`connection_dialog/mod.rs`（一处 import）、`locales/{zh,en}.json`（各 +139 键）。