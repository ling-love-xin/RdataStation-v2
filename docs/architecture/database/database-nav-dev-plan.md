# 数据源管理 / 数据库导航模块 · 开发方案（Phase A/B/C）

> 状态：**Phase A/B 完成；Phase C 进行中（C1–C7 已实现；C8 由连接侧推进）；v6/v7 降密与徽标语义（V1–V10）、虚拟列表与拆分层 + 结果区并入列表 + 首个动效 + `Esc` 清搜索 + 状态持久化（V11–V18，2026-09-20）已实现** · 测试基线（2026-09-20 复跑，`-j 2`）：`rds-database` 73 / `rds-scratchpad` 37 / `rds-workbench-shell` 9 / `ui_contract` 7 全绿 · 关联文件：`database-navigator-prototype-design.md`（原型设计）、`database-navigator-prototype.html`（可交互原型）
> 设计基线：作用域来源短码 `P/G/GP`、项目级自定义分组（多对多）+ 多值标签、三级缓存与增量刷新、缓存永不自动删除、属性面板填充编辑区右侧、预热方案 C。
> 技术栈：GPUI（gpui-kit 0.7.1）；M4 领域/服务在 `crates/database`（非 UI），视图在 `crates/workbench`。
> 前置：M3 连接模块 Phase A/B 已实现；engine 元数据缓存（含增量/预热索引/FTS/分页/版本迁移）已迁移。

## 0. 进度

| 阶段 | 状态 |
| --- | --- |
| Phase A（骨架与核心闭环） | ✅ 已实现 |
| Phase B（分组/标签/搜索/属性面板/状态/菜单/缓存） | ✅ 已实现（B1–B8） |
| Phase C（预热/增量/收尾） | 🟡 进行中（C1–C7 已实现；C8 由连接侧推进） |
| **v6/v7 降密与徽标语义** | ✅ **已实现（V2–V10，2026-09-13）** |

**v6/v7 降密与概念定位（2026-09-13）**

设计依据：`database-navigator-prototype-design.md` §1.1（定位表 + 3 条边界规则）、§2（行内解剖 / 双通道徽标 / 归属域列 / 分组头）、§6.1。

| # | 任务 | 落点 | 状态 |
| --- | --- | --- | --- |
| V1 | 概念定位与命名（文档） | `database-navigator-prototype-design.md` §1.1/§2/§6；「来源 / 作用域」→「归属域」 | ✅ 2026-09-13 |
| V2 | 连接行瘦身：**移除行内 🗂 与驱动文本**；名称 `text_ellipsis` | `database/src/nav_view.rs::render_connection_row` | ✅ 2026-09-13 |
| V3 | **双通道徽标**：颜色 = 状态，形状 = 类型（内叠 2 字母） | `database/src/nav_view.rs::{nav_type_badge, NavBadgeStatus}` + `Shared::driver_catalog`（`nav_runtime::driver_catalog()` 一次性加载） | ✅ 2026-09-13（hover 卡已接：`nav_badge_hover_card` 用 `HoverCard`，300ms 显类型 / 状态 / 驱动） |
| V4 | **归属域右对齐固定列** + `⋯ → 显示归属域` | `database/src/nav_view.rs::render_connection_row`（`.justify_end()` 定宽列）+ `settings::SettingsService::{show_scope,set_show_scope}` | ✅ 2026-09-13 |
| V5 | 分组头**聚合健康度** + **全折叠** | `database/src/nav_view.rs::render_group_header`（`已连接/总数` + 失败计数 + 全折叠）+ `render_nav_tree` 预计算连接 / 错误集 | ✅ 2026-09-13 |
| V6 | **多组引用样式 + 主组** | `database/src/nav_view.rs::{render_nav_tree, render_connection_row, render_reference_row}`；主组显式存储 `connection_group_members.is_primary`（右键 `设为主组 ▸`），未指定回退 `membership[conn][0]`（组排序最前） | ✅ 2026-09-13 |
| V7 | **facet 入口**（归属域 chips + 「筛选 ▾」承载类型 / 驱动 / 标签） | `database/src/nav_view.rs::{render_database_nav, build_facet_items, nav_facet_candidates, apply_facet}` + `DatabaseNavView` facet 状态 + `settings::model::NavigatorFilters`（持久化）；搜索语法 `scope:/source:/type:/driver:/tag:` | ✅ 2026-09-13（搜索 token 作额外 AND 约束，与 chips 叠加，不互相回写） |
| V8 | 行操作**悬停 / 选中显隐**（`+`、`✎`、连接/断开） | `database/src/nav_view.rs::render_connection_row`（`.group("nav-conn-row")` + `.group_hover` + `.opacity`） | ✅ 2026-09-13（右键 + 键盘仍为全量入口） |
| V9 | 行尾 **`+` = 标签快捷入口** | `database/src/nav_view.rs::render_connection_row`（复用行内组织编辑器） | ✅ 2026-09-13 |
| V10 | **`⋯ → 显示标签`**（默认关）+ 标签行内「≤2 chip + `+N`」 | `database/src/nav_view.rs::render_connection_row` + `settings::SettingsService::{show_tags,set_show_tags}` | ✅ 2026-09-13 |
| V11 | **视觉通道与行态统一**（类别=形状 / 颜色=状态；选中条与悬停不互盖；行尾操作改为不可命中；定高行全部截断；图标走资产路径） | `database/src/nav_view.rs::{nav_icon, nav_kind_icon, nav_disclosure, nav_active_bar, nav_row_selected}` + `render_{connection_row,group_header,reference_row,nav_node,more_row,jumped_row,search_hit}` | ✅ 2026-09-20（原型设计 v8 修订点；真机验收待过：见 §2.6 第 1/2/9/15/17 条） |
| V12 | **面板框与空态**（面板头 36px 统一；面板底状态行「N 已连接 · M 离线 · 元数据更新于 X」；分组头健康度·计数合并；筛空空态给筛选清单 + 清除入口） | `database/src/nav_view.rs::{render_nav_status_bar, nav_filter_summary, nav_relative_time, render_group_header, render_nav_empty_state}` + `NavViewState::last_loaded_at` | ✅ 2026-09-20（原型设计 v9 修订点；真机验收：§2.6 第 1/17/18 条 + 新增一条「筛空 → 清除筛选」） |
| V13 | **拆分子模块 + 常量去重**（7808 行单文件 → 根 642 + 7 子模块；面板头 / 行高 / 图标 / 分组色条常量改由 `workbench_shell::ui` 单一来源） | `database/src/nav_view.rs` + `nav_view/{primitives,rows,chrome,editors,actions,dnd,tests}.rs`；`analytics_resource/src/ui.rs` 改重导出；`analytics_resource/Cargo.toml` 加 `workbench_shell` 依赖 | ✅ 2026-09-20（纯位移：`rds-database` 65 测试全绿；模块地图见 `database-navigator-architecture.md` §10） |
| V14 | **行的共用原语抽取**（A：行高预算 `RowHeight` + `row_sizes`；B：`active_bar` / `disclosure_slot` / `disclosure_icon` / `indent_spacer` / `indent_rem`；当时还有两种展开指示载体的 `disclosure_glyph`，三面板统一到图标后**已删** 2026-09-20） | 新增 `workbench_shell/src/tree.rs`（带 3 个单测）；消费方：导航 / 草稿箱 / 资产库 / Mock | ✅ 2026-09-20（导航 66 / 草稿箱 37 测试全绿；草稿箱侧因并发写损坏先回 HEAD 再重接，见下方「并行写冲突记录」；行态口径已收成 `theme/ui-constraints.md` §8.3 一处） |
| V15 | **搜索结果并入虚拟列表**（`NavRow::SearchHit`；命中行进 ↑↓ 漫游、与树行同套悬停 / 选中反馈、同一片滚动区；`NAV_SEARCH_SECTION_MAX` 与 128px 二段滚动窗退场，只剩列表外一行标题；命中身份带位次以免同层 id / 业务键重复） | `database/src/nav_rows.rs::{search_hit_row_key, search_hit_row_id, NavRow::SearchHit}` + `nav_jobs.rs::SearchHit::key` + `nav_view/rows.rs::{collect_search_rows, render_search_hit, nav_row_height, sync_nav_order}` + `nav_view/chrome.rs::render_search_header`；`workbench_shell/src/ui.rs` 删 `NAV_SEARCH_SECTION_MAX` | ✅ 2026-09-20（原型设计 v11 修订点；新增 2 个测试：身份唯一性 / 命中行进列表与漫游序列；`rds-database` 68 测试全绿） |
| V16 | **「连接中」徽标脉冲**（仓内首个动效：范式落定 + 实现。只用 gpui-kit 自带的 `Animation::new(d).repeat().with_easing(bounce(ease_in_out))` + `AnimationExt::with_animation`，只改透明度，只挂暂态） | `database/src/nav_view/rows.rs::render_connection_row`（徽标）+ `nav_view/primitives.rs::nav_badge_pulses`（纯函数 + 单测）+ `workbench_shell/src/ui.rs::NAV_BADGE_PULSE_MS`；范式写入 `.agents/skills/gpui-kit-dev` §动效 | ✅ 2026-09-20（原型设计 §2.3 动效口径；`rds-database` 69 测试全绿；真机验收：连接一条真实连接看是否呼吸、非连接中状态是否静止） |
| V17 | **`Esc` 清空搜索框**（原型 §6.3 的最后一条缺口；只清自由文本、facet 不动，与资产库 `ClearSearch` 同一口径） | `database/src/commands.rs::NavClearSearch` + `nav_view/actions.rs::clear_nav_search` + `nav_view/chrome.rs`（`.on_action`）+ `workbench/src/commands.rs` 重导 + `app/src/main.rs`（`escape` → `database-nav` context） | ✅ 2026-09-20（新增窗口测试 `clear_search_action_clears_only_the_search_box`；`rds-database` 70 测试全绿） |
| V18 | **导航状态持久化收口**（选中 / 搜索词入 `navigator_state` 的**面板级保留行**；滚动由**选中锚点**恢复；展开态写库**防抖 600ms**；定位途中的展开链也落库；修掉旧实现「写展开态用 `..Default::default()` 把选中 / 搜索词抹掉」） | `engine::persistence::{PANEL_STATE_CONN_ID, NavState}`（+1 单测）+ `database/src/nav_store.rs::{load,save}_panel_state`（+1 单测）+ `nav_view/actions.rs::{ensure_panel_state_loaded, set_nav_selected, mark_nav_state_dirty, mark_panel_state_dirty, flush_nav_state}` + `nav_view/primitives.rs::nav_selection_is_persistable`（+1 单测）+ `workbench_shell/src/ui.rs::NAV_STATE_SAVE_DEBOUNCE_MS` | ✅ 2026-09-20（原型设计 §6.4 实现订正；新增窗口测试 `panel_state_is_restored_on_the_next_open`；`rds-database` 73 / `rds-engine` 509 全绿） |

### 评估未采纳（2026-09-20）：`VisibleRows<T>`（扁平行 + 同序键表）

原计划里的第四项（抽一个「行与键同序」的共用容器，替掉导航的 `rows` + `nav_order` 与草稿箱的二次 flatten）。
实施 A+B 后重估，**结论：不划算，不采纳**，理由写在这里以免重复提议：

1. **导航的漫游序列不是「行 + 键」**：`nav_order: Vec<NavOrderItem>` 带了过滤器（分组头不可漫游）
   与额外载荷（`conn_id` / `path` / `property` / `has_children`），通用容器盖不住，存两份反而多一处口径；
2. **导航的定位查询已经是一行**：`rows.iter().position(|r| r.key() == key)`（`nav_scroll_to_key`），
   容器能省的只是这行；
3. **草稿箱的二次 flatten 是借用生命周期问题**（`keys` 要在 `rows` 不借用时用），容器解决不了；
4. 净效果：新增一层抽象、删不到 40 行、却让两处都多一个跟面板无关的概念。

> 判断依据与当初拒绝「抽通用树组件」同源：**只抽自变量少、语义确定的东西**（A/B 两层），
> 「行集合怎么来」各面板差异是真实的。

### 并行写冲突记录（2026-09-20，已处置）

`crates/scratchpad/src/scratchpad_view.rs` 在同一时段被两个写入者改写，出现**字节错位交织**：
`ScratchpadEdit` 枚举区与搜索结果 `unique_files` 区文本互相嵌套，
`cargo check -p rds-scratchpad` 报 6 个解析错误，`rds-workbench` / `rds-app` 随之编译不过。
与 HEAD 做 token 多重集对比：**HEAD 独有 331 个 token 缺失**——说明内容确有丢失，不是纯格式化，
无法靠缝合恢复。

**处置（经确认执行）**：

1. 损坏内容先备一份取证副本：`.rds/tmp/scratchpad_view.rs.corrupted-20260920.bak`（4117 行，gitignored）；
2. `git checkout HEAD -- crates/scratchpad/src/scratchpad_view.rs` 回到干净版本（丢掉那 266/209 行未提交改动）；
3. 在干净文件上重做草稿箱侧的共用原语接入（4 处）：`tree::active_bar` · `tree::indent_spacer` ·
   `tree::disclosure_slot` + `disclosure_glyph`（顺带清掉两处 `chevron` 字符变量）·
   `scratchpad_row_height` 改返 `tree::RowHeight` + `tree::row_sizes`；
4. 验证：`rds-scratchpad` 37 测试全绿、`cargo check --workspace --all-targets` 无错、`ui_contract` 7/7。

**教训（写入本仓工作纪律）**：同一文件不要在两个会话里同时写——本仓的视图文件（nav_view / scratchpad_view
/ resource_view）都很长，两个写入者各自整文件重写就会交织出不可解析的文件；
若必须并行，请先 `git status` 看一眼该文件是否已被别人改过。

---

> 新增常量：`ui.rs::{NAV_BADGE_SIZE, NAV_SCOPE_COL_SHORT, NAV_SCOPE_COL_TEXT, NAV_ADD_TAG_SIZE}`。
> 单测：`panels::tests::{type_badge_maps_known_types_and_falls_back, search_facets_parse_tokens_and_free_text, type_short_label_strips_category_suffix}`、`database::model::tests::source_key_roundtrip`、`engine::persistence::connection_org_store::tests::primary_group_is_exclusive_and_falls_back`、`settings::model::tests::{legacy_config_without_navigator_uses_defaults, navigator_filters_roundtrip}`。
> **驱动目录**：`nav_runtime::driver_catalog()`（同步读全局 `drivers` 表；随组织数据在 `defer_in` 一次性加载）→ `Shared::driver_catalog` 跨面板共享，**render 期零 I/O**。
> **属性面板**：连接项新增「数据库类型」行（`property_panel::load_properties` 接 `db_type`）、「驱动」行显示目录友好名（`PostgreSQL (Official) · postgres_native`）。
> **仍待做**：工作线程优先级队列；大 schema 列内联阈值；标签命名规范 `key:value`。
> V11 常量变更（2026-09-20）：新增 `ui::ICON_SIZE_XS`（0.75rem = 12px，图标阶梯第三档）；`NAV_ADD_TAG_SIZE`（16px）改名并改为 `NAV_ROW_ACTION_SIZE`（1.25rem = 20px，`+` / `✎` 共用）。三处已同步：`ui.rs` / `ui-design-spec.md` §2.1 / `ui_contract.rs`。
> V13 备注（2026-09-20）：拆分用的一次性脚本在 `tools/split_nav_view.py`（阶段 1：纯函数 / 拖拽类型 / 测试）与 `tools/split_nav_view_impl.py`（阶段 2：`impl NavView` 按方法归属切分），**已执行，勿重复运行**。
> V15 备注（2026-09-20）：命中行的身份口径（`search:{位次}:{引用}`）是**单一来源**（`nav_rows.rs` 两个纯函数 + `nav_jobs::SearchHit::key`），渲染与漫游都读它——别在 `render_search_hit` 里再拼一份 id。
> V16 备注（2026-09-20）：这是仓内**第一个动效**，范式写在 skill `gpui-kit-dev` §动效（不手搓 `request_animation_frame`、循环缓动必须首尾同值、循环动画只挂暂态、`div` 不能缩放）。后续要加动效（入场 / 展开 / 值补间）按那份口径走，不要各自发明。
> V18 备注（2026-09-20）：状态持久化有两条**容易做错**的口径，改动前先看原型设计 §6.4 的实现订正——① 选中 / 搜索词是**面板级**的（一行保留行），别按连接各写一份；② 滚动不存偏移，用选中锚点恢复。另外 `InputState::set_value` **不发** `InputEvent::Change`（程序化写入不触发订阅），只有真敲键才发——要靠订阅标记「用户改了」的场合别指望它。

### 草稿箱侧行态收尾（2026-09-20，已处置）

共用原语接入之后剩下的两件（与导航侧对称）已按**同一口径**收口——不再挂「产品决策未定」：

- 展开指示**统一到图标**：2 处调用（树行 / 回收站头）改 `tree::disclosure_icon`，字符载体
  `disclosure_glyph` 随之删除（届时已无调用方）。「按扩展名给色块」是**类型标识**通道
  （名称前的 8px 色点），与缩进槽里的展开指示互不影响——槽宽仍 10px，**缩进不漂**；
- hover **不再覆盖选中**：改 `when(!is_selected, hover(..))`，与导航树 6 处同形；同文件 4 处
  「开关 chip」（模板 chip / 搜索模式 / `.*` / `Aa`）一并按「激活时不换色」处理（同 `nav_source_chip`）；
- 选中底 token 由 `sidebar_accent` 改 `list_active`：两者在 `rds-theme.json` 亮/暗取值**完全相同**
  （`#E4E4E4` / `#37373D`），属**零视觉变化**的语义统一（导航 / 资源库 / Mock 均已取 `list_active`；
  「sidebar_accent` 归「侧栏容器」角色）——与导航侧对称。
- 新增常量 `ui::{ROW_HEIGHT_COMPACT, SCRATCHPAD_ROW_CHIPS}`（三处同步：`ui.rs` / `ui-design-spec.md` §2.1 /
  `ui_contract.rs`），并修掉 4 处裸 `rems(1.375)`。

> 这三条（展开指示载体 / 悬停与选中优先级 / 选中底 token）现在是**跨面板口径**，权威表在
> `docs/architecture/theme/ui-constraints.md` §8.3（导航 / 草稿箱 / 资产库 / Mock 四个消费方共用）。
> 以后再遇同类问题（例如「要不要给这一行加 hover」）**改那一处**，不要在面板文档里各拍一次。

> 顺手修了一处**不在本次两项之内**的真 bug：内联「新建文件」行的模板 chip 块（26px）此前没算进
> `scratchpad_row_height`，而 `v_virtual_list` 按给定高度累计 origin、**不实测回写**——估小 26px 会让
> 紧随其后的行被重叠。判定口径写进了 `ui::SCRATCHPAD_ROW_CHIPS` 的文档注释。

> 未做（有意）：引用行 / 回收站行的 hover 反馈（它们**不是可点行**，行本体无 `on_click`，只有行内动作按钮）。

**第二轮：视图拆分（2026-09-20，已处置）**——4101 行的 `scratchpad_view.rs` 按 `nav_view` 的 V13 同法
拆成「根 296 + 7 子模块」（`primitives` / `search` / `rows` / `chrome` / `actions` / `dnd` / `tests`）：
纯位移、**调用点一字未改**（子模块 `use super::*;` + 搬出的项加 `pub(super)` + 根用 glob 收回；
`pub` 公开面不降级）；脚本在 `tools/split_scratchpad_view.py`（一次性，已执行）。
动机不只是可读性：本文件有过**并发写损坏**，单文件越大越容易重演；拆完最大的文件是 `actions.rs`（1292 行）。
配套：`ui_contract` 的尺寸 / 颜色扫描清单补上两侧拆分后的子模块（拆分不得让契约漏扫）。
**第三轮：外壳收段（2026-09-20，已处置）**——`render_scratchpad` 的「工具栏 + 冲突条」「搜索行」「草稿树」「外部引用 + 回收站」
四段抽成私有方法（`render_scratchpad_header` / `_search` / `_tree` / `_refs_and_trash`），主视图从 ~950 行降到 210 行；
面板头的分组标题行同步升级为私有方法 `scratchpad_group_header`（两处共用）。纯位移、行为不变（37 测试全绿、零警告）；
一次性脚本随提交入库（`tools/split_scratchpad_view.py` 与 `tools/extract_scratchpad_*.py`，均为纯位移，已执行勿重跑）。

仍在（下一轮）：撤销栏与底部状态行仍在主视图里（同法可再抽，约 60 行）；行尾动作按钮
（18px 宽自绘 `div`，导航同位置是 20px）换 `Button`。

**Phase A 实现位置**

| 交付 | 文件 |
| --- | --- |
| 导航领域模型（NavNode/NavSource/NavFolder/NavPath/NavState/ConnectionEntry/分组/标签） | `crates/database/src/model.rs` |
| 导航编排服务（三级缓存预留、懒加载、来源过滤） | `crates/database/src/navigator_service.rs` |
| 迁移：`navigator_state` / `connection_tags`（global） | `crates/engine/migrations/global/018_add_navigator_state.sql` |
| 迁移：`navigator_state` / `connection_tags` / `connection_groups` / `connection_group_members`（project） | `crates/engine/migrations/project_meta/017_add_navigator_groups_tags_state.sql` |
| 连接 / 断开运行时（保留缓存） | `crates/workbench/src/services/nav_runtime.rs` |
| 数据源导航面板（标签页 + 对象树懒加载 + 连接/断开） | `crates/workbench/src/panels/`（`render_database_nav` 等） |
| 断开不删缓存 | `crates/workbench/src/services/connection_service.rs`（`close_connection`） |
| 依赖声明 workbench → database | `Cargo.toml` / `crates/workbench/Cargo.toml` |

**Phase A 已知限制（已收敛，保留作历史记录）**

- 加载为阻塞式 → ✅ 已迁后台（`nav_jobs` 工作线程 + 结果队列，见「导航加载迁后台（收尾）说明」）；
- 未接 L2 每连接缓存 → ✅ 已接（`database::cache::NavCache`，C3）；
- 展开态未持久化到 `navigator_state` → ✅ 已持久化（`nav_store`，B6）；
- 面板头按钮（新建连接 / 刷新 / 断开）与搜索输入、右键菜单——✅ 已实现（新建/刷新/断开/搜索/右键均落地，见 Phase B 表）；
- 连接 URL 未做密码百分号编码——✅ 已修复（2026-09-11，随 M3 C3 第一批收敛：URL 组装下沉 `connection::url::build_connection_url`，userinfo 统一百分号编码）；
- 只渲染数据源与其对象树，**不含分析资产**（符合范围边界）。

**M3 连接侧协作能力（2026-09-11，已可供导航消费）**

- 运行态连接状态：`workbench::services::workspace_loader::fill_connected`（列表项 `connected` 来自连接管理器）；
- 作用域可见性：`load_connections_for_scope(project_root)` 合并全局 + P_/GP_（未打开项目仅全局）；
- 运行时连接入口：`nav_runtime::{connect_entry, disconnect_entry, is_connected}`（缓存断开不删）；
- 来源短码 `P/G/GP` 展示：归属本模块 B8（短码⇄文字开关），连接侧仅保证 ID 前缀语义稳定；
- **标签 / 分组权威存储**（2026-09-11 上提，连接域数据）：`engine::persistence::ConnectionOrgStore`（`open_global` / `open_project` / `open_at`）；M3 `DataSourceService` 保存/更新时同步 tags、删除时一致性清理；导航侧 `nav_runtime::{list_tags,set_tags}` 已接线，分组视图待 B3。
- **M3 C3 传输层收敛完成**（2026-09-11）：URL 处理族 / URL 参数注入改写 / 协议链执行与隧道生命周期已全部下沉 `crates/connection`（`url.rs` / `url_params.rs` / `chain.rs`），`ConnectionService` 仅剩依赖 engine 的会话生命周期编排（50KB），原「85KB 遗留」风险解除。

**Phase B 实现进度**

| 任务 | 状态 | 落点 |
| --- | --- | --- |
| B5 属性面板（类型信息 + 属性网格 + 子实体表格） | ✅ | `crates/database/src/property_panel.rs`、`crates/database/src/navigator_service.rs`（`load_properties`） |
| B5 属性面板视图（编辑区右侧停靠，双击对象/连接打开） | ✅ | `crates/workbench/src/panels/`（`EditorPanel::render_property_panel`、`Shared::property_target`） |
| B4 搜索（本地筛选：连接/对象名，命中自动展开） | ✅ | `crates/workbench/src/panels/`（`InputState` + `nav_node_matches`） |
| B6 状态持久化（展开态，`navigator_state`） | ✅ | `crates/workbench/src/services/nav_store.rs`、`nav_runtime.rs`、`panels/` |
| B1 分组服务（CRUD + 多对多 + 排序） | ✅ 服务层就绪（2026-09-11） | `engine::persistence::ConnectionOrgStore`：create/update/delete/list_groups、add/remove_member、set_member_order、list_group_members、list_groups_for_connection |
| B2 标签服务（多值 + 检索） | ✅ 服务层就绪（2026-09-11） | `ConnectionOrgStore`：set_tags/list_tags/list_connections_by_tag/list_all_tags；`nav_runtime::{list_tags,set_tags}` 已接线；M3 保存/更新同步、删除清理 |
| B3 分组/标签视图（拖拽/右键/对话框） | ✅ 已实现（2026-09-12） | `crates/workbench/src/panels/`：`render_nav_tree`（分组一级 + 「未分组」）、`render_group_header`（统一色条 + 计数 + 折叠）、`render_group_editor`（右键「移动到分组…」：行内分组多选 + 新建分组）、`render_tag_editor`（行尾 `+`：仅标签输入）、`nav_source_chip`（来源筛选 chips）、`ensure_nav_org` / `reload_nav_org` |
| B1/B2 视图接线（分组多对多 + 标签多值） | ✅ 已实现 | `nav_runtime::{list_groups,create_group,list_group_members,add_to_group,remove_from_group,list_all_tags}`；`ConnectionOrgStore::list_tag_pairs`（一次性映射） |
| B1 组内排序口径落地（未排按名称） | ✅ 已实现（2026-09-16） | `ConnectionOrgStore::{MEMBER_ORDER_UNSET, list_group_members_detailed}` + 迁移 `022_normalize_group_member_order.sql`；视图 `database/src/nav_view.rs::nav_order_members`（纯函数，分组内与「未分组」共用） |
| B7 上下文菜单动作（查看数据 / 复制名 / 查看属性 / 刷新） | ✅ 已实现（2026-09-12） | `crates/workbench/src/panels/`：`ContextMenuExt::context_menu` 挂到连接行 / 对象节点 / 分组头；`Shared::editor_set` + `SidebarEvent::EditorSqlRequest`（生成 SELECT → 编辑区）；`toggle_connection` / `refresh_node` / `delete_group` / `create_group_interactive`；分组删除带 `AlertDialog` 确认 |
| B8 缓存管理入口 + 短码⇄文字开关 + 属性面板宽度记忆 | ✅ 已实现（2026-09-12） | `crates/settings/src/model.rs`（`Navigator` 分区）+ `settings_view.rs`（数据源导航节）；`crates/workbench/src/components/cache_dialog.rs`（两处入口）；`database/src/nav_view.rs::{refresh_all, render_connection_row}` + `panels/editor.rs::render_property_panel` + `EditorPanel::render`（`h_resizable`） |
| B7 拖拽（表 / 视图 → 编辑区插入限定名） | ✅ 已实现（2026-09-16） | `crates/workbench/src/panels/`：`NavDragPayload` + `NavDragGhost`（拖拽幽灵）、`render_nav_node` 挂 `on_drag`（仅表 / 视图）、SQL 区容器 `drag_over` + `on_drop`、编辑区 `content` 兜底 `on_drop`、`EditorPanel::apply_nav_drag`（`NavDropMode::{AtCursor, Append}`） |
| B3 归组拖拽 + 组内外手动排序 | ✅ 已实现（2026-09-16） | `panels/`：`NavConnDragPayload` / `ConnDropTarget` / `nav_reorder`（纯函数）、连接行与引用行挂 `on_drag`+`on_drop`、分组头挂 `on_drop`（归组 / 移出全部）、`SidebarPanel::{apply_conn_drop, container_order, container_label}`；落库 `ConnectionOrgStore::{set_member_order_all, list_ungrouped_order, set_ungrouped_order}` + `nav_runtime::set_container_order` |
| B3 分组描述表单（名称 + 描述） | ✅ 已实现（2026-09-16） | `crates/workbench/src/components/group_form_dialog.rs`（新建 / 编辑共用；名称必填 + 内联提示）；入口：面板头 `🗂＋`、分组右键「新建分组 / 编辑分组…」、组内联编辑器「新建分组」；落库 `nav_runtime::{create_group_with, update_group}`（`rename_group` 不再洗掉描述） |
| B3 分组本身排序 + 连接重排快捷键 | ✅ 已实现（2026-09-16） | `panels/`：`NavGroupDragPayload` / `group_ids` / `apply_group_drop` / `step_group`（分组排序）、`nav_step`（纯函数）+ `nav_step_selected`（`Alt+↑/↓`）；落库 `ConnectionOrgStore::set_group_order` + `nav_runtime::set_group_order`；命令 `NavReorderUp/Down` 绑在 `database-nav` context |

**Phase B 已知限制**

- 属性面板为**堆叠分区**（列/索引/约束），暂未做子实体 Tab 切换；
- 双击节点打开属性（gpui `click_count >= 2`）；右键菜单已实现（见下方 B7 范围）；复制 / 生成 SQL 已支持、INSERT/UPDATE/DELETE 待后续；
- 属性加载已迁后台（`nav_jobs::enqueue_properties` + `apply_props_results`），与 Phase A 的阻塞式问题一并收敛；
- 归组：入口=右键「**移动到分组…**」或**把连接行拖到分组头**（v6 已移除行内 `🗂`）；组内外手动排序已接线（见下方「B3 归组拖拽与排序实现说明」）；
- 新建分组与编辑分组都走**表单**（名称 + 描述，`group_form_dialog.rs`）；行内重命名（分组头右键 → 行内输入）仍保留，只改名称；
- **facet 筛选**（归属域 + 类型 / 驱动 / 标签）持久化在 `settings.json` 的 `Navigator::filters`（UI 偏好）；**展开 / 选中**仍走 `navigator_state`；分组关系走组织存储；无单独的面板级 `navigator_state` 行。
- 搜索支持**连接名 + 标签**子串匹配，并支持 `scope:` / `source:` / `type:` / `driver:` / `tag:` 结构化 token（作额外 AND 约束）；命中高亮已实现（C5）。

**Phase B7 上下文菜单已实现范围**

| 节点 | 菜单项 |
| --- | --- |
| 连接 | 连接 / 断开 · **测试连接** · 编辑连接… · 查看属性 · 移动到分组… · 设为主组 ▸ · **复制连接（模板）…** · **共享至项目**（仅 `G_`）/ **取消共享**（仅 `GP_`） · **删除连接**（二次确认） · 复制名称 · 刷新元数据 · **通用项** |
| 表 / 视图 | 查看属性 · 在 SQL 编辑器中打开（**表 / 视图上这一项显示为「查看数据」**：注入 `SELECT * FROM <表>;`、**无 LIMIT**、打开即执行；2026-12-04 起原「查看数据（LIMIT 200）」独立条目已删） · **生成 SQL ▸**（INSERT / UPDATE / DELETE） · 复制名称 · 复制限定名 · 刷新元数据 · **通用项** · **生成 Mock 数据**（表 / 视图专属） |
| 其他对象（列 / Catalog / Schema / 文件夹 / 例程 / 序列 / 触发器） | 查看属性 · 复制名称（*限定名仅在有 catalog/schema 时出现*） · 刷新元数据（*仅可展开节点*） · **通用项** |
| 分组头 | 重命名分组（行内输入） · **编辑分组…**（表单：名称 + 描述） · 新建分组（表单） · 删除分组（`AlertDialog` 二次确认）；「未分组」仅「新建分组」 |

> **通用项**（所有节点都有，位于菜单底部、分隔线之后）：**在 SQL 编辑器中打开** · **查看洞察**；
> **生成 Mock 数据**仅**表 / 视图**有，夹在两者之间。

**B7 待办（后续阶段）**

- 连接右键「查看洞察」与各节点右键「生成 Mock 数据」目前仅切换到右 Dock 占位面板（M7 / M8 待实现）；「在 SQL 编辑器中打开」仅选中连接 + 聚焦编辑区（SQL 可执行区目前受 `use_duckdb_fed` 限制，见架构 §11#16）。

**B7 拖拽实现说明（2026-09-16）**

- 只有**表 / 视图**行可拖；拖拽幽灵显示短名，插入的是**限定名**（`nav_qualified_name`，`db.db.name` 已去重）。
- 载荷（`NavDragPayload`）只带两个字符串，**不带连接句柄与执行计划**：拖拽不承诺语义，落点决定动作。
- 落点两条路径（gpui 的 drop 按 bubble 派发 + `stop_propagation`，**内层落点优先**，不会双插）：
  - **SQL 区容器**（`use_duckdb_fed` 连接才渲染）：插到**光标处**（`TextareaState::insert`，尊重选区）；拖入时描边高亮（`drag_over::<NavDragPayload>`，颜色走主题 token）。
  - **编辑区内容区**（兜底）：追加到草稿末尾；拖到编辑区任意位置都不会“没落点”。
- 未聚焦的 SQL 输入光标停在 0，直接插入会把表名顶到用户语句前面 → 只有**SQL 区可见且已聚焦**时才走光标插入，其余一律追加（与右键「查看数据」同策略走 `set_value`，不发 `InputEvent`，手动同步 `editor_dirty` / `editor_sql`）。
- 两种落点都**聚焦 SQL 区**；SQL 区不可见（非联邦连接）时额外给一条面板通知，说明名字已进草稿。

**B3 归组拖拽与排序实现说明（2026-09-16）**

- 连换行（含引用行）可拖，载荷 `NavConnDragPayload { conn_id, name }`（与表 / 视图的载荷**不同类型**：落点只认自己的类型，拖到不相干的元素上自然什么都不发生）。
- 落点语义（`ConnDropTarget`）：
  - **分组头**（`Container`）：自定义组 = 加入并**保留**其它归属（多对多）；「未分组」头 = `remove_from_all_groups`（移出全部）；已在容器内且落组头→**不改位置**（避免“只是归组”把行拽到末尾）。
  - **连接行 / 引用行**（`BeforeRow`）：先归组，再插到该行**之前**（跨组拖 = 归组 + 定位一步到位）。
- 顺序计算是纯函数 `nav_reorder(ids, moving, before)`：拖到自己身上 / 已就位 → `None`（不写库）；目标行被筛选掉不在列表里 → 退化为追加。
- 落库**每次写整个容器的 `0..n`**（`set_member_order_all` / `set_ungrouped_order`），不做相对插入：序号不会出现空洞，也不依赖拖拽前的快照。写库前先 `reload_nav_org()` 拿**变更后**的成员表（否则刚加入的成员会缺席）。
- **「未分组」没有真实分组行**，成员是推导出来的（不属于任何分组），故顺序单开 `navigator_ungrouped_order`（迁移 021）；写库是**整体替换**（先清后写），避免连接重新回到未分组时“复活”旧位置。
- 渲染顺序：手动排序在前，未排过的按名称升序（`container_order` / `render_nav_tree` 同源）；排序落库时用**未筛选**的全量成员，避免被搜索过滤掉的行丢位置。
- 「未分组」头在**已有自定义分组时也渲染**（即使为空）：它是「拖拽移出分组」的常驻落点；右键菜单也能移出，两条路都在。
- 未做：见架构 §11#20（缓存首版限制）与 §11#21（C8 接线）；组内「未排按名称」已落到存储侧（§11#22）。

**Phase B8 已实现范围**

| 能力 | 实现 |
| --- | --- |
| 缓存管理（占用 / 逐条与全部清理） | `crates/workbench/src/components/cache_dialog.rs`；入口：设置面板「数据源导航 → 缓存管理…」+ 导航面板头 `⋯` →「缓存管理…」；**仅此处**删除 `conn_{id}.sqlite` |
| 来源短码 ⇄ 文字开关 | `settings::model::Navigator::source_short_code`；设置面板「数据源导航 → 来源标识（短码/文字）」；`render_connection_row` 消费；切换后 `refresh_windows()` 即时生效 |
| 属性面板宽度记忆 | `settings::model::Navigator::property_panel_width`（默认 24.5 rem）；`EditorPanel::render` 用 `h_resizable` 包裹，拖拽实时更新，**关闭面板时**写 `settings.json` |
| 刷新全部元数据 | 导航面板头 `⋯` →「刷新全部元数据」（`refresh_all`，不删磁盘缓存） |
| 新建数据源入口（2026-09-12 补齐） | 导航面板头 `＋` + 空态「还没有数据源」引导按钮（对齐原型 §2.1 / §2.4）；`Shared::new_connection_request`（`panels/` 置位 + `SidebarEvent::NewConnectionRequest`，`view.rs` 级联通知，`EditorPanel::render` 消费并 `request_new_connection`） |
| 面板头工具栏补齐（2026-09-12） | 对齐原型 §2.1 `[＋][🗂＋][⟳][断开][⋯]`：`⟳ 刷新元数据` = 刷新当前选中连接（§4.2「单连接 = 工具栏 ⟳」，全部在 `⋯`）；`断开当前连接` = 断开当前选中连接（仅运行时已连接时可用，缓存保留）；作用目标由 `SidebarPanel::nav_current_connection`（选中节点为连接根）推导，未选中 / 未连接时 `disabled` |

**B8 说明**

- 属性面板宽度在关闭面板时持久化（拖拽过程不写盘，避免每帧 I/O）；窗口直接退出而未关闭面板时，保留上次持久值。
- 缓存列表按当前可见连接采集；`P_`/`GP_` 缓存落项目 `meta/connection_metadata/`、`G_` 落系统 `global_metadata/`，与 `MetadataCacheManager` 路径规则一致。

**Phase C 实现进度**

| 任务 | 状态 | 落点 |
| --- | --- | --- |
| C4 大 schema 客户端分页（「加载更多」） | ✅ 已实现（2026-09-12；渲染窗口 2026-09-20 退场） | `crates/database/src/nav_view.rs`（`collect_node_rows` 的 More 行 + `render_more_row`）+ `ui.rs::NAV_FOLDER_PAGE_SIZE`（取数每批 200）/ `nav_jobs::PAGE_SIZE` |
| C6 收敛遗留：移除死代码 | ✅ 部分（2026-09-12） | `database/src/nav_view.rs::render_connection_list` 已删（无调用点）；`db_navigator.rs` **保留**（仍被 Mock 面板与 `mock_generator` 消费，属 M5/M6 范围） |
| C7 快捷键：Ctrl+F 聚焦搜索 + 导航树键盘操作 | ✅ 已实现（2026-09-12） | `workbench::commands::{FocusNavSearch, NavUp, NavDown, NavExpand, NavCollapse, NavOpenProperties}` + `app/main.rs` 绑定（`database-nav` context）+ `database/src/nav_view.rs::{nav_move, nav_expand, nav_collapse, nav_open_properties, nav_order}`（选中高亮 + 行点击聚焦面板） |
| C1 预热方案 C（仅 catalogs/schemas）+ 进度 + 取消 | ✅ 已实现（2026-09-12） | `crates/database/src/navigator_service.rs::warm_schemas`；`crates/workbench/src/services/nav_jobs.rs`（后台任务）；面板头显示「预热 d/t + 取消」 |
| C2 邻接节点预加载（列） | ✅ 已实现（2026-09-12） | `navigator_service::prefetch_columns` + `nav_jobs::prefetch_columns`；`database/src/nav_view.rs::ensure_nav_loaded` 在「表」文件夹首次加载后排队前 20 张表（`nav_jobs::PREFETCH_BATCH`） |
| 导航后台任务基建（阻塞 → 工作线程） | ✅ 已实现（2026-09-12） | `services/nav_jobs.rs`：单工作线程 + tokio 运行时 + mpsc 串行队列；原子量进度/取消；面板用主线程 async 任务 300ms 轮询重绘 |
| C-收尾 导航加载全部迁后台（消除 render 期 I/O） | ✅ 已实现（2026-09-12） | `nav_jobs::{enqueue_load, enqueue_properties, drain_load_results, drain_props_results}`；`panels/`：树加载/属性加载改为入队 + 主线程轮询回填（`apply_load_results` / `apply_props_results`），render 只读内存；本地 SQLite 一次性读取（分组/标签、展开态）改用 `cx.defer_in` 在渲染后执行 |
| C3 增量刷新接入 | ✅ 已实现（首版，2026-09-12） | `crates/database/src/cache.rs`（新增 `NavCache` cache-aside）+ `navigator_service.rs`（`with_context(project_root, fresh)`）；范围：schema / 表 / 视图 / 列；刷新（`fresh`）先 `prune_schema` 再重写；**修复 engine 既有缺陷** `list_columns_normalized` 引用了不存在的 `fkc.table_id` |
| C5 产品语义 token（含 `search.match.background`）+ 命中高亮 | ✅ 已实现（2026-09-12） | `crates/workbench_shell/src/product_tokens.rs`（`ProductTokens: Global`、`get`、`apply_from_str` / `apply_from_path`；缺失角色回退最接近的标准字段；2026-09-16 自 settings 迁入壳层）+ `assets/themes/product-tokens.json`（明暗各 7 角色：`activity_bar.*` / `title_bar.slot.background` / `quick_open.group.header` / `search.match.background`）；`crates/app/src/main.rs::attach_product_tokens`（启动 + `ThemeRegistry::watch_dir` 热更新）；消费方 `view.rs`（活动栏背景+激活条、标题栏挖空槽、Quick Open 分组头）、`database/src/nav_view.rs::nav_name_highlight`（命中底色：连接行 + 对象行）；单测 `product_tokens::tests::parses_roles_and_tolerates_missing` |
| C8 元数据缓存键切身份指纹 | ⚙️ engine 侧部分落地 | `engine::persistence::metadata_identity`（纯函数 + 测试，已提交 `fd1ffdb`）**尚未接线**（由连接侧任务推进） |

**C3 首版说明（已知限制）**

- 缓存命中判据为「非空即有数据」，空对象列表（如某 schema 无视图）会回落实时内省；
- 刷新（`fresh`）会先删该 schema 的缓存行再重写（外键级联删表 / 列），兄弟文件夹缓存随之失效 → 下次展开回落实时（可接受）；
- **列级删除不会剪枝**（`save_column` 为 upsert，无 per-table 清空 API）；删除列后直到「缓存管理 → 清理」或整 schema 刷新才会消失；
- 每次 `NavCache::open` 都新建一条缓存 SQLite 连接并跑幂等迁移；后续可改为每服务实例复用一份句柄。

**C7 说明**

- `Ctrl+F` 聚焦搜索（宿主 action）；`↑↓` 移动选中、`→` 展开、`←` 折叠、`Enter` / `F4` 打开属性；
- 可见序列由渲染顺序每帧重建（`nav_order`），避免与树的过滤 / 分组 / 分页逻辑重复实现；
- 仅当焦点在导航面板内时生效（点击行会聚焦面板）；搜索框获得焦点时 `↑↓` 仍由输入框处理优先（未消费才冒泡）。

**连接池运行时生命周期（修复，2026-09-13）**

- 现象：真实端点（MySQL/PostgreSQL）在导航里连不上 / 连了却加载不出对象树；SQLite/DuckDB 正常。
- 根因：`nav_runtime::{connect_entry, disconnect_entry, is_connected, load_entry_with}` 每次调用都 `Runtime::new()` 再丢弃；sqlx / 原生驱动连接池建在该运行时上，运行时销毁后池的后台任务死亡，池**永久不可用**（取用挂起）。`app::init_global_system` 早已用 `OnceLock` 常驻运行时（并有注释），`nav_runtime` 是漏网特例。
- 修复：`nav_runtime` 引入进程级 `BRIDGE_RUNTIME: OnceLock<Runtime>`，四个入口统一改用它。
- 实测证据：建池后 drop 运行时 → 新运行时上查询恒超时；改为进程级共享运行时 → 即时返回 `PostgreSQL 18.6`。
- 排查提示：该问题是**环境无关的确定性 bug**；偶发的 LAN 建连慢（池 `acquire_timeout` 默认 30s）会与其症状叠加，勿混为一谈。
- 鲁棒性加固（2026-09-13）：`ConnectionService::connect_with_type` 增加「可配建连超时 + 失败重试一次」；未配置 SSL 档案且目标为 LAN / 本机时，对 sqlx 驱动（`mysql` / `postgres`）显式关 TLS。设置项：`connection_defaults.{connect_timeout_ms, lan_disable_tls}`（设置面板「连接默认值」可改）。单测：`connection_service::tests::{lan_host_detection_covers_private_and_loopback, lan_tls_default_only_touches_sqlx_direct_lan}`。
- 展开即建连 + 行内操作收敛（2026-09-13）：连接根展开前先 `ensure_connected_for_browse`（未连则先建连），避免 `MetadataService` 取不到运行时句柄而冒泡 `CONN_NOT_FOUND`；行尾 hover 仅 `+` / `✎`，**连接 / 断开仅右键菜单**；标签改为显示在**名称下一行**（不在名称行内，字号取最初版 `text_xs`）。
- 展开态恢复防护（2026-09-13）：`render_connection_row` 仅在**运行时已连接**时才排后台加载——展开态跨重启恢复但运行时连接不跨重启，否则启动即报 `CONN_NOT_FOUND`；未连接时改显提示「未连接 · 右键「连接」或再次展开」。实测复现：未连接直接 `load_children("G_real_mysql", Connection)` → `[CONN_NOT_FOUND]`；`connect_entry` 后再加载 → 正常返回 catalogs/schemas。
- MySQL 内省空修复（2026-09-13）：`driver/native/mysql.rs::mysql_rows_to_arrow` 把 VARCHAR/TEXT 列误判为 Arrow `Binary`（`Vec<u8>` 探测先于 `String`），导致 `StringArray` 下转全失败、catalog/schema/table/column 全空。修复：先按声明类型名识别文本族；TEXT 与真 BLOB 在协议层同名 `BLOB`，改用「字节可否 UTF-8 解码」区分，并在 Utf8 建数组时回退 lossy 解码。实测全深度：MySQL `mall_business → 表 7 → order → 16 列`。
- 入口职责拆分（2026-09-13）：行尾 `+` **只做标签**（`tag_editor_for` → `render_tag_editor`）；归组改为右键「**移动到分组…**」（`group_picker_for` → `render_group_editor`，仅多选组 + 新建分组）。切换连接时重建标签输入并重新预填（避免把 A 的标签写到 B）。
- **树层级按数据库类型动态渲染（2026-09-13）**：旧实现里 MySQL 的 `get_schemas` 回退为 catalog 列表，导致 `catalog(db) → schema(同名 db) → 表` 出现同名重复层。新增驱动能力位 `MetadataBrowser::has_schema_level()`（默认 `true`）；MySQL / SQLite / DuckDB 为 `false`，PostgreSQL 保留 `true`。`MetadataService::has_schema_level` 透出，`navigator_service::load_children` 在 `NavPath::Catalog` 分支判定：有 Schema 层走 `load_schemas`，否则直接 `load_folders(conn_id, catalog, catalog)`。`NavPath` / `NavNode` / 渲染层不分叉；无 Schema 层驱动的 `get_schemas` 改为返回空（**不再回退 catalog 列表**）。实测（真实端点）：MySQL `mall_business → 表 (7) → order → 16 列`；PG `postgres → public → 表 (12)`；SQLite `main → 表 (25)`；DuckDB `main → 表 (8)`。
- **文件型库同文件多 id 别名（2026-09-13）**：旧实现 `ConnectionService::connect_with_type` 发现同 URL 已有文件型连接时**直接返回旧连接 id**（避免文件锁重复打开），导致 `connect_entry("P_real_sqlite")` 返回 Ok 但管理器里只有 `G_real_sqlite`，随后按请求 id 加载报 `[CONN_NOT_FOUND]`。修复：命中同 URL 时把同一 `Arc<dyn Database>` **再挂到请求的 conn_id**（别名，改写 `ConnectionInfo` 的 id / 作用域 / 名称；重连配置沿用权威连接），返回请求 id；文件只打开一次，断开只摘该 id 映射，最后一个引用释放才真正关连。实测：先连 `G_real_sqlite` / `G_real_duckdb` 再连 `P_real_sqlite` / `P_real_duckdb`，四条 id 均可加载 `main → 表 (25) / 表 (8)`。
- **PostgreSQL 只列当前库（2026-09-13）**：一条 PG 连接只绑定一个数据库，`information_schema` 仅暴露当前库；旧 `get_catalogs` 用 `pg_database` 列出服务器全部库，非当前库展开恒空（`get_schemas(catalog)` 0 行 → 回退 `main` → 表空）。修复：`get_catalogs` 改为 `SELECT current_database()::text`（sqlx 与 native 两驱动），消除兄弟库假节点。实测：`G_real_pg` / `P_real_pg` 均只列 `postgres → pg_toast, public`。跨库浏览（展开时另开一条连接）留待后续。
- **右键模块入口：通用项 + 表 / 视图专属（2026-09-14）**：菜单底部固定**通用项**（分隔线之后、与节点类型 / 连接状态无关）——「在 SQL 编辑器中打开」（选中该节点所属连接 + 清空导航 / 结果残留 + 聚焦编辑区）、「查看洞察」（右 Dock `RightPanel::Insight` 展开）；**所有节点都有**（连接 / Catalog / Schema / 文件夹 / 表 / 视图 / 列 / 例程）。**「生成 Mock 数据」仅表 / 视图**（`RightPanel::Mock` 展开），夹在两个通用项之间；连接菜单不含该项。经 `SidebarEvent::{OpenSqlEditor, OpenRightPanel}` 由 `WorkbenchView` 订阅处理（宿主是布局状态的唯一权威）。
- **序列 / 触发器解蔽 + 例程源码接入 + 属性面板覆盖扩展（2026-09-14）**：
  - `MetadataService::{list_sequences,list_triggers}` 在浏览器层返回空时回退 `Database::list_*`——此前 `MetadataBrowser::{get_sequences,get_triggers}`（四驱动均未实现，trait 默认空）遮蔽了 PG 的真实实现，「序列」文件夹永不出现；实测 PG `public` 序列 0 → 12 条。
  - `get_routine_source` 接入属性面板「源码」分区（先按存储过程取、未命中再按函数取）；顺带修复 MySQL / MySQL(native) `SHOW CREATE` **取列 1（sql_mode）而非 DDL**：改为按列名 `Create …` 定位。
  - `PropertyKind` 新增 `Routine` / `Sequence` / `Trigger`，`load_objects` 对所有类别对象挂 `property`（此前仅表 / 视图有 → 例程 / 序列 / 触发器无「查看属性」）。
  - 限定名去重：无独立 Schema 层的驱动把 schema 传成 catalog，`db.db.name` 折为 `db.name`（`property_panel::qualify` + `panels::nav_qualified_name`）。
- **导航侧「测试连接」与「生成 SQL ▸」（2026-09-14）**：
  - 测试连接：新增 `DataSourceService::test_saved`（回读记录 → 组装 `DataSourceSaveInput`（密文列解密）→ 走既有 `test`，与对话框同源）与 `nav_runtime::test_entry`；结果由导航后台任务回传，落面板提示（成功含版本 / 耗时）。
  - 生成 SQL：新增 `database::sql_gen`（纯函数 `dml_template` / `qualified_name` + 7 个单测）与 `nav_jobs::{enqueue_generate_dml, enqueue_test_connection}`；列由后台任务取（导航同一套 cache-aside，命中 L2 不发查询），生成后注入编辑区、**不自动执行**；`UPDATE` / `DELETE` 的 `WHERE` 取主键，无主键退化为 `WHERE 1 = 0` 并附注释。
- **连接右键：复制模板 / 共享 / 取消共享 / 删除（2026-09-14）**：
  - `DataSourceService::{duplicate_as_template, share_to_project}` + 作用域同名检查 `ensure_name_available_scoped`（全局 + 当前项目，大小写不敏感——`save` 原先只拦全局侧）；UI 侧新增行内「复制为模板」输入器（`nav_copy_input`）与导航侧删除二次确认（`AlertDialog`）。
  - **踩坑**：`connection::url::build_connection_url` 会**解密并内联密码**（供真实连接用），模板直接用它会导致「无密码」失效（保存时又从 URL 解析回密码）——改为先清空 `password_encrypted` 再组装 URL。
  - 「已共享」判定按**来源全局 id** 匹配（`id_prefix::source_global_id`）而非当天快照 id：`to_snapshot_id` 带日期，跳天再共享会得到不同 id → 会漏判。
  - 实测（真实数据，跑完完全回滚）：复制 `G_real_pg` → `G_conn_zz_tmp_src_pg`（用户名保留、密码为空）、同名拦截 ✓；共享 → `GP_conn_zz_tmp_src_pg_20260914`（含凭据密文）、重复共享拦截 ✓；取消共享后 `G_` 保留且可再次共享 ✓；删除副本 ✓；全局连接数回到基线 4 条。

**导航加载迁后台（收尾）说明**

- **render 现在的 I/O 为零**：树子节点、对象属性、预热、预取全部进工作线程；结果通过结果队列回传，面板用主线程 async 任务（60ms）轮询回填并 `notify`。
- 本地 SQLite（分组 / 成员 / 标签、各连接展开态）的一次性读取改用 `cx.defer_in`，在渲染的效果周期后执行（不再在 render 内读盘）；未就绪时树区域显示「加载中…」。
- 展开 / 刷新改为**先入队 + 显示占位**（`DatabaseNavView::loading`），不再阻塞首帧。
- 已知限制：工作线程串行——大预取（`PREFETCH_BATCH`）可能延迟用户展开的响应；后续可做优先级队列或双队列。
- 不在本模块范围、仍为同步的 render 期 I/O：`M5 草稿箱`（`load_scratchpad`）与 `M3 连接`（`connect_entry` 在事件路径 `block_on`，非 render）。

- 内省驱动依赖 tokio，不能在 UI 线程上跑；`services/nav_jobs.rs` 用**单工作线程 + tokio 运行时 + mpsc 串行队列**执行，面板只提交任务；
- 预热进度为原子量，面板用主线程 async 任务 300ms 轮询重绘（连续两次非活动才结束，避开入队→启动的竞态）；「取消」在 catalog 之间生效；
- C2 仅在「表」文件夹首次加载后排队一次（每连接重新连接时重置），最多 20 张（`PREFETCH_BATCH`）；命中 L2 的表不再内省；
- 已知限制：面板自身的展开加载仍是同步 `block_on`（仅预热/预取进了后台）；将全部加载迁后台属后续收尾。

**导航失败语义收口（2026-09-23，已处置）**

两条都属「卡住」而不是「报错」的那一类（现象见 `../driver-capability-matrix.md` §7 #24）：

- **失败后可重试**：`attempted` 只增不减，失败节点收起再展开也不会重试，红字像焊在树上。现在：① 错误行**可点**
  （左段截断 + 右侧固定「重试」，高度仍 `ui::NAV_SUBLINE` —— 虚拟列表的行高契约不变）；② 「收起再展开」走同一条路
  （判据 `nav_load_is_retry` = **失败且手里没有子节点**；有子节点的那种失败是翻页失败，重试在「加载更多」那一行自己身上）；
  ③ 入口 `NavView::retry_nav_node` 清掉失败 / 已请求 / 加载中三样痕迹后按 **cache-aside** 重排（上次多半什么都没查到，
  缓存里本就没有它的行；跳过 L2 的重查留给右键「刷新元数据」）。渲染路径 `collect_node_rows` **不查**那条判据 ——
  否则一个失败节点会被每帧重排一次加载。
- **类别级失败不再拖垮整层**：`load_folders` 逐类 `collect_objects`，此前任何一类失败都 `?` 冒泡（例程 / 触发器要的权限
  常比表清单高，PG 尤其）。现在表之外的类别失败只留 `tracing::warn!` 并跳过，**「表」失败仍然冒泡**，一类都没读成才
  返回错误（不给空树假装「这个 schema 是空的」）。

回归：`nav_view::tests` 2 项（判据 / 重试前的痕迹清理）+ `navigator_service::l1_tests` 2 项（只喂「表」进 L1、
其余类别在空连接管理器下必失败 → 仍出树；一类都没读成 → 如实报错）。真机套件（PG 内省 / 跨库 / DDL）同批复跑全绿。

## 1. 现状结论（盘点摘要）

> 下表为 Phase A 前的盘点快照； M4 已于 Phase A–C 落地（进度见上方表格）。

| 层 | 状态 |
| --- | --- |
| M3 数据源（`DataSourceService` list/get/save/update/delete/test、连接对话框、作用域 G_/P_/GP_） | ✅ 已实现 |
| M4 实时内省（`database::MetadataService`：catalog/schema/table/column/index/constraint/routine/trigger/sequence） | ✅ 已实现 |
| engine 元数据缓存（`MetadataCacheManager` / `MetadataCacheOps`：L1/L2、增量同步、FTS、分块、同步状态、`CacheVersionManager`） | ✅ 已实现 |
| 运行时连接（`workbench::ConnectionService`：connect/close/switch/has/list） | ✅ 已实现（C3 收敛后 50KB：传输/协议层已下沉 `crates/connection`，仅剩依赖 engine 的会话编排） |
| M4 领域模型 / 视图 / 命令 / 属性面板 | ✅ 已实现（`crates/database/src/{model,property_panel}.rs` + `panels/editor.rs::EditorPanel::render_property_panel`） |
| 分组 / 标签 / 导航状态表 | ✅ 已实现（`connection_groups` / `connection_group_members` / `connection_tags` / `navigator_state`） |
| 导航视图与装配 | ✅ 已实现（`database/src/nav_view.rs::{render_database_nav, render_nav_tree, render_connection_row, render_nav_node}`；原 `render_connection_list` / `render_navigation_placeholder` 占位已删） |

**核心缺口**：导航领域模型、导航编排服务、视图面板、分组/标签/状态表、运行时连接接入、属性面板注册表。

## 2. 阶段划分

### Phase A — 骨架与核心闭环（目标：真实对象树 + 连接/断开）

| # | 任务 | 落点 | 验收 |
| --- | --- | --- | --- |
| A1 | 领域模型：`NavNode` / `NavNodeKind`（Connection/Schema/Folder/Table/View/Column/Routine/Trigger/Sequence）/ `NavSource`（P/G/GP）/ `NavState` | `crates/database/src/model.rs` | 编译通过；节点类型覆盖既有 `SchemaObjectKind` |
| A2 | 迁移：新增表 `navigator_state`、`connection_tags`（global）；`connection_groups`、`connection_group_members`、`connection_tags`、`navigator_state`（project） | `crates/engine/migrations/global/018_*.sql`、`crates/engine/migrations/project_meta/017_*.sql` | 迁移幂等；表结构见原型设计 §2.2 / §6.4 |
| A3 | 导航服务：三级缓存读取（L1→L2→L3）+ 懒加载 + 按来源过滤 + 刷新粒度 | `crates/database/src/navigator_service.rs`（新增） | 展开节点返回真实 schema/表/列；命中 L2 时不走网络 |
| A4 | 视图面板：面板头 + 来源标签页 + 搜索 + 树 + 底部状态；Dock 装配 | `crates/workbench/src/components/database_nav_panel.rs`（新增）、`crates/workbench/src/panels/` | `LeftPanel::Database` 渲染真实面板；标签切换与展开正常 |
| A5 | 连接 / 断开：接入 `ConnectionService`；`close_connection` 去掉删缓存；状态点四态 | `crates/workbench/src/services/connection_service.rs`、导航面板 | 双击连接可连接/断开；状态点正确；断开后 L2 仍在 |
| A6 | 依赖声明：`workbench → database` | `crates/workbench/Cargo.toml` | 无依赖环 |
| A7 | 验证：`cargo check` + 手动走通 §3 场景 1–4 | 全仓 | 编译零告警；真实连接可用 |

### Phase B — 分组 / 标签 / 搜索 / 属性面板 / 状态

| # | 任务 | 落点 | 验收 |
| --- | --- | --- | --- |
| B1 | 分组服务：CRUD + 多对多成员 + 排序（手动优先，未排按名称）| ✅ `crates/engine/src/persistence/connection_org_store.rs`（连接域共用，2026-09-11 上提；2026-09-16 补 `set_member_order_all` / `list_ungrouped_order` / `set_ungrouped_order`） | 一连接可属多组；排序持久化 |
| B2 | 标签服务：多值增删改 + 按标签检索 | ✅ 同上 + `connection_tags`（权威检索表；M3 保存同步 / 删除清理） | `tag:x` 检索命中 |
| B3 | 分组/标签视图：拖拽归组、右键「分组 ▸ / 标签 ▸」、分组对话框（名称/描述） | `database_nav_panel.rs` + `Dialog` | ✅ 归组拖拽 + 连接排序 + 分组排序（拖拽 / 右键）+ 分组表单（名称/描述）均走通；分组头统一配色 |
| B4 | 搜索：本地筛选 + 索引名称搜索（结果落**树顶结果区**）+ 高亮 | `navigator_service.rs` + `nav_jobs.rs` + `nav_view.rs` | ✅ 已实现（2026-09-18）：本地过滤命中已加载节点；跨连接索引搜索（中缀、≥ 2 字、无缓存不建文件）命中树顶结果区，单击开属性面板。**内容档（注释 / 数据类型）在 Quick Open 的 `#` 档**（2026-09-19），不在本面板；「结果落编辑区」未采（当年原型设想，已由树顶结果区 + Quick Open 取代） |
| B5 | 属性面板：类型注册表（connection/table/view/column/index/constraint/routine/…）+ 右侧停靠面板（属性/数据 Tab） | `crates/database/src/property_panel.rs` + workbench 编辑区右侧面板 | 双击/右键打开；字段随类型变化；宽度记忆 |
| B6 | 状态持久化：`navigator_state` 读写 + 800ms 防抖；分组展开态 | `navigator_service.rs` + engine `persistence` | 重启恢复展开/选中/过滤 |
| B7 | 上下文菜单动作：查看数据、复制名/限定名、生成 SELECT/INSERT/UPDATE/DELETE → 编辑器；表 / 视图**拖拽**插入限定名 | `database_nav_panel.rs` + `crates/workbench/src/commands.rs` | 生成 SQL 落到编辑器；拖拽落 SQL 区插光标处、落其它位置追加 |
| B8 | 缓存管理入口（设置 + 面板头「更多」）+ 短码⇄文字开关 | `crates/settings` + 导航面板 | 查看占用 / 显式清理；开关生效并持久化 |
| B9 | **契约面补齐（M3↔M4 审计，2026-09-12）**：① 导航行 / 右键**删除入口**（调同一 `workspace_loader::delete_connection(conn_id, project_root)`，删除后清 `DatabaseNavView` 缓存与状态）；② **标签 / 分组视图接线**（消费 `nav_runtime::{list_tags,set_tags,list_groups,create_group,rename_group,delete_group,*_member}`，权威源为 `connection_tags` / `connection_group_members`）；③ `NavSource::from_conn_id` 改依赖 `engine::persistence::id_prefix`（废弃自实现前缀推导）；④ 行点击同步 `shared.selected` | `crates/workbench/src/panels/`、`crates/database/src/model.rs` | 导航行可删除（作用域路由正确）；标签 / 分组可读可改且与对话框一致；遗留 `conn-` ID 归库与 M3 一致（审计详表见 `connection-dialog-architecture.md` §16） |

### Phase C — 预热 / 增量 / 收尾

| # | 任务 | 落点 | 验收 |
| --- | --- | --- | --- |
| C1 | 预热方案 C（仅 databases/schemas）+ 进度 + 取消 | `navigator_service.rs`（`build_metadata_index` / `is_syncing` / `get_sync_status` / `cancel_sync`） | 首连后台预热；进度可见可取消 |
| C2 | 邻接节点预加载 | `navigator_service.rs` | 展开表后相邻预取，失败静默 |
| C3 | 增量刷新接入（`detect_all_changes` / `incremental_sync` + 快照） | `navigator_service.rs` | 二次刷新只落变更 |
| C4 | 大 schema 分页 + **虚拟列表** | `navigator_service.rs` + `nav_view.rs`（视图已下沉到 `crates/database`） | ✅ **分页 + 虚拟滚动已接**（2026-09-20）：`get_object_chunk` 索引分块 + 「加载更多」行 + `v_virtual_list` 虚拟滚动（S1–S3 见 §2.5；S4/S5 待做） |
| C5 | 主题 token：注册 `search.match.background`；明暗核对 | `assets/themes/rds-theme.json`、`app` | 两套主题对比度达标 |
| C6 | 收敛遗留：移除 `panels/` 导航占位；`db_navigator.rs` 移出本模块 | `crates/workbench` | 无死代码残留 |
| C7 | 快捷键与无障碍（↑↓/→←/Enter/F4/Ctrl+F） | `crates/workbench/src/commands.rs`、导航面板 | 键位走通 |
| C8 | **元数据缓存键切身份指纹**（规则已冻结，见 `connection-dialog-architecture.md` §3.6）：L2 路径 `conn_{id}.sqlite` → `meta_{fp}.sqlite`（`engine::persistence::metadata_identity`）；新增 `metadata_cache_index`（`canonical_desc` 可读描述 / `ref_conn_ids` 引用计数 / `last_used_at` / `size_bytes`）；同指纹并发预热互斥（进程内 + WAL / `busy_timeout`）；旧 `conn_*.sqlite` 按 legacy 保留（copy 不 move） | `crates/engine/src/persistence/{metadata_identity.rs,metadata_cache.rs,metadata_cache_pool.rs}`、`crates/workbench/src/services/connection_service.rs` | 改名 / 改密 / 换驱动实现后命中同一份 L2；同库两条连接不重复预热；孤儿缓存（引用为 0）可见且不自动删 |

### 2.5 C4 实施规格与实施记录：导航树虚拟列表

**目标**：树不再靠「首屏 200 + 加载更多」限流，而是**扁平静态 + 虚拟滚动**；顺带解掉「滚到眼前」——
需要一个**可编程滚动入口**（导航树以前是自绘递归，没有）。

**状态：S1–S3 已落，S5 的滚动部分已接**（2026-09-20）：`843b5e1`（扁平静态 + 契约）· `2f51176`（改渲染）·
`scroll_to_item` 接线（定位 / 键盘漫游）。

#### 决策：用 `gpui-base::v_virtual_list`，**不用** `gpui-component::List`

原计划是 `List` + `NavTreeDelegate`（新文件 `nav_tree.rs`）。动手前核实两边的实际能力后改掉了：

| | `List`（gpui-component） | `v_virtual_list`（gpui-base，已采用） |
| --- | --- | --- |
| item 渲染期拿得到面板吗 | 拿不到（`render_item` 在面板被借用时跑，回头读面板会 panic）→ **行数据得拷一份进委托** | 拿得到（闭包签名 `Fn(&mut V, Range<usize>, &mut Window, &mut Context<V>)`） |
| 行高 | 按一个被测量的 item 定全表行高（文档明写「Every item should have same height」） | 按索引给高度（`Rc<Vec<Size<Pixels>>>`），支持不齐 |
| 鼠标事件 | 组件自己消费（拖拽是最大不确定项） | 不管事件（行还是行，现有 `on_drag` / `on_click` / 右键菜单全部原样） |
| 选中 | 组件维护选中索引，需镜像 + 防重入守卫 | 不维护（选中仍由 `selected_key` 一处管） |

代价：滚动 / 定位要自己写（`VirtualListScrollHandle::scroll_to_item`，列在 S5）；
行高要自己算准（`v_virtual_list` **不回写**测量结果，见下）。

#### 已就绪的三块（重构没从零开始）

1. **扁平静态**：`NavView::collect_nav_rows` 一次算出 `Vec<NavRow>`（六类行：分组头 / 连接 / 引用 /
   对象 / 「更多」/「已定位」，带 `key / conn_id / depth / 载荷`）。它是顺序**唯一权威**——
   `render_*` 不再递归、不再推顺序，键盘漫游序列（`nav_order`）是它的**投影**。
2. **可见性规则已集中**：`nav_node_matches`（本地过滤）· `child_total` vs 已加载（`pending_more`）·
   `folder_limit`（渲染窗口）· `jumped`（定位窗口）· `skip`（过滤时不得整支隐藏）。
3. **副作用跟着顺序走**：展开即排队加载、索引搜索排程都在 `collect_nav_rows` 里——
   留在旧渲染路径上，切换后就会静默失效。

#### 实施步骤（实际）

| # | 做什么 | 状态 | 验收 |
| --- | --- | --- | --- |
| S1 | `NavRow` 六类行 + `collect_nav_rows`（复刻原递归遍历的顺序与副作用）+ 抽 `NavConnFilter`（树与索引搜索共用一份连接级判据） | ✅ `843b5e1` | 8 阶段等价验收：收集序与渲染序逐步相等（分组 / 引用行 / 分页 / 定位窗口 / 过滤 / 无匹配） |
| S2 | 行渲染器只画自己这一行（去递归 / 去 push / 去排队加载）；`sync_nav_order` 把行投影成漫游序列 | ✅ `2f51176` | 上项 + 键盘漫游覆盖引用行 / 「更多」/「已定位」行 |
| S3 | 装配：`v_virtual_list` + `nav_row_sizes`；面板头 / facet / 搜索框 / 搜索结果区 / 空态都在列表外 | ✅ `2f51176` | 窗口级验收：行被真的画出来、次序自上而下、行高分级 |
| S4 | 拖拽（对象→编辑器、连接行→分组）· 右键菜单 · 行内编辑器——**逐个真机确认**（测试盖不到鼠标；仓库已记载 `simulate_click` 全套跑不可靠，所以不写点击模拟） | ⏳ 待做 | **逐条清单见 §2.6**（18 条，记 ✅/❌） |
| S5 | `scroll_to_item` 落地（定位 + 键盘漫游把行滚进视口）· `page_limit` 退场 · 「加载更多」只留数据侧含义 | ✅ **全部已落**（滚动见上；`page_limit` / `folder_limit` / 「显示更多」分支已删——虚拟列表只画视口内那几行，已加载的行全进列表也不会多花代价。`v_virtual_list` 没有 `load_more` 钩子，所以「加载更多」行仍是显式入口：这是选择，不是遗留） | 定位→目标在可视区（窗口测试 ✅） |

#### 行高是一条硬约束（换组件时最大的坑）

`v_virtual_list` 按给定高度**定义**每行槽位（`AvailableSpace::Definite`），**不会**反过来测量并写回：
估小 → 下一行压上来，估大 → 多留一段空隙。所以：

- 每种行高在 `crates/workbench_shell/src/ui.rs` 有常量（`NAV_ROW_GROUP` / `NAV_ROW_CONNECTION` /
  `NAV_ROW_TREE`），渲染里的 `h(rems(…))` 与 `nav_row_height` **成对维护**；
- 行下附加行（加载中 / 错误 / 未连接 / 标签 chip）与行内编辑器（标签 / 复制模板 / 归组）改成**钉高**
  （`NAV_SUBLINE` / `NAV_EDITOR_*`，超出内部滚动）——否则高度由字体排版决定，算不出来。

**已知代价**：行集合每帧重算（含按行克隆节点），上界是**已加载**条数——分页每批
`NAV_FOLDER_PAGE_SIZE`（200）且“加载更多”只拉一次，实际用量在千级以内。真出现万级已加载行时
再加一层脏标记缓存（不预先做）；渲染侧已经与条数无关（只画视口内那几行）。

#### 风险与对策（更新）

- ~~拖拽是最大不确定项~~ → 未换组件，拖拽仍是原来的行内 `on_drag`，**风险降级为“待真机确认”（S4）**。
- **行高不齐** → 已按上节钉成常量；新增行类时必须同时加常量与分支。
- **回归面大** → 已补：可见行顺序 · 定位链路（3 条）· 行被真的画出来（本切片）；`ui_contract` 两份清单**无需**改动
  （没有新建视图文件，渲染仍全在 `nav_view.rs`，已在扫描清单里）。
- **不做的事**：不把连接分组层塞进另一套框架；不重写元数据取数（它已接好）。

**收益**：① 十万行同屏不再靠分页限流；② 得回可编程滚动（S5 已接：定位与键盘漫游都把行滚进视口）；
③ 顺序与副作用单源，过滤 / 分组 / 定位的判据只有一份；④ 「加载更多」从两个意思（取数 / 放大窗口）
收敛成一个（取数），少一个会让人误以为“数据已经拿全了”。

### 2.6 S4 真机验收清单（逐条过，别用“应该没事”结案）

为何不能自动化：仓库已有两条明确记载（`analytics_resource/tests/dialog_window.rs`、
`editor/src/view/tests.rs`）——`simulate_click` **单跑能中、全套跑就中不了**；拖拽更没有可靠的模拟方式。
所以 S4 靠人过一遍，每条记下结果（✅ / ❌ + 现象）。

**准备**：一个带多 schema + 大表文件夹（≥ 500 张表）的库；一个已建好的分组；`⋯ → 显示标签 / 显示归属域` 打开。

| # | 操作 | 期望 | 结果 |
| --- | --- | --- | --- |
| 1 | 单击连接行 | 选中高亮；再单击展开 / 折叠 | |
| 2 | 点行首三角、按 `→` / `←` | 与 1 同一行为（键盘与鼠标不各管一套） | |
| 3 | 双击表 / 列 / 视图行 | 右侧属性面板打开且字段是该对象 | |
| 4 | 右键连接行 | 菜单：连接/断开 · 编辑 · 复制名称 · 刷新元数据 · 在 SQL 编辑器中打开 · 查看洞察 | |
| 5 | 右键分组头 / 对象行 | 分组：重命名 / 新建 / 删除 / 上移 / 下移；对象：查看数据 / 生成 SQL / 复制限定名 / 结构洞察 / 生成 Mock / 查看统计 | |
| 6 | 拖表 / 视图行 → SQL 编辑器 | 插入**限定名**，幽灵显示短名 | |
| 7 | 拖连接行 → 另一个分组头 | 归组（该连接在两个组里出现；非主组是引用行 `∈ 主组名`） | |
| 8 | 拖连接行 → 组内某行之前 | 组内排序；拖分组头 → 分组头：分组排序 | |
| 9 | 行尾 `+` 打标签 | 行内标签编辑器出现（行**变高**而不是压住下一行），回车保存、重开仍在；**未 hover 时行尾不应该能点到任何东西**（v8：`+`/`✎` 用 `invisible()` 隐藏） | |
| 10 | 右键「移动到分组…」 | 归组编辑器出现，勾选即时生效 | |
| 11 | 右键「复制连接（模板）…」 | 复制编辑器出现，回车提交、取消可关 | |
| 12 | 大表文件夹点「加载更多」 | 拉下一页，余量数字变小，新行接在末尾；**筛选态**下标签含「筛选仅覆盖已加载」 | |
| 13 | 定位到一个屏外的大表（搜索结果行「定位」/ Quick Open `⌥↵`） | 链路逐层展开、选中目标、**列表自动滚到目标（居中）**；窗顶有「已定位第 N 条（本窗 M）· 回开头」 | |
| 14 | 点窗顶「回开头」 | 回到首页量行，余量数字恢复 | |
| 15 | 键盘 `↓` 一直往下 | 选中一路往下，**出屏即自动滚**；能走到引用行 / 「更多」行 | |
| 16 | 滚轮 / 滚动条拖拽 | 正常滚动；行与行不重叠（钉高估准了）、不因主题字号变化而错位 | |
| 17 | 切明暗主题 | 行色 / 选中底 / 分组头色正常；**树内类别靠形状辨认**（明暗两套下都不依赖颜色） | |
| 18 | 无连接项目启动 | 空态标题 + 说明 + 「新建连接」可点 | |
| 19 | 项目里有连接，但在搜索框里输入一个不存在的词 | 空态给「没有匹配的数据源」+ **当前筛选清单** + 「清除筛选」；点一下搜索框与 facet 一起清（§V12） | |

> 真发现问题的重点怀疑对象：行高估算（与渲染成对维护，见 §2.5 硬约束）、
> 拖拽落点（`on_drop` 仍在行上，未被列表接管）、行内编辑器块高（内部滚动而不是被截断）。

## 3. 测试场景清单

1. 新建连接 → 出现在对应来源标签 → 展开 schema → 表 → 列（真实 PG/MySQL/SQLite/DuckDB）
2. 来源过滤：项目标签含 `P`/`GP`；全局标签含 `G`
3. 连接 / 断开：状态点四态切换；断开后 L2 缓存文件仍在（可离线浏览）
4. 三级缓存：首次走 L3 写入 L2；重开面板命中 L2（<100ms）
5. 分组：新建 → 拖入连接 → 同一连接出现在两个分组 → 折叠/计数/排序（手动优先，未排按名称）
6. 标签：连接打多个标签 → 搜索 `tag:x` 命中
7. 搜索：本地筛选 + 索引名称搜索（树顶结果区）+ 高亮 + 单击开属性面板；内容档在 Quick Open `#` 档（≥ 3 字）
8. 属性面板：双击表/列/索引/约束 → 字段正确；属性/数据 Tab 切换；宽度记忆
9. 状态持久化：展开/选中/过滤 → 重启恢复；`navigator_state` 分区（project/global）正确
10. 刷新：单表 / 单 schema / 单连接 / 全部；增量只落变更
11. 预热：首连后台预热 schema、进度显示、可取消
12. 缓存管理：查看占用 → 显式清理单连接 / 全量；断开/删除不触发删除
13. 明暗主题切换：面板各区域 token 正确（对照原型）
14. 依赖红线：`cargo check --workspace` 零告警；Feature 间无 view 依赖、无环

## 4. 风险与对策

| 风险 | 对策 |
| --- | --- |
| 缓存只增不删导致磁盘膨胀 | 「缓存管理」显示占用 + 孤儿缓存提示（**不自动删**）；`CacheVersionManager` 治理 |
| M:N 分组 + 多标签查询性能 | `connection_group_members(group_id, connection_id)` 与 `connection_tags(connection_id, tag)` 建唯一索引 |
| 大 schema（10 万+ 表）渲染卡顿 | 已落：`get_object_chunk` 分页 + `v_virtual_list` 虚拟滚动（只画视口内的行，见 §2.5）；列内联仅在 ≤50 列时展开 |
| 连接/内省阻塞 UI | 后台任务 + 进度/取消；复用 `get_sync_status`；L2 命中先渲染 |
| 遗留 `ConnectionService` 职责重叠 | 传输/协议层已按 connection-dev-plan C3 全部下沉 `crates/connection`（url / url_params / chain）；服务内仅剩依赖 engine 的会话编排（50KB），职责边界清晰 |
| L2 缓存陈旧 | TTL 标记（非删除）+ 手动刷新 + 增量 diff |
| 分组/标签越界到其他项目 | 分组存项目库；标签随连接所在库（project/global）分区 |
| 标签双源（JSON 字段 vs `connection_tags`） | `connection_tags` 为权威检索表（M3 保存/更新同步、删除清理）；连接记录 `tags` JSON 仅作兼容投影 |

## 5. 与 v1 对齐表

| v1 设计 / 实现 | v2 现状 | 本方案 |
| --- | --- | --- |
| `database-navigator.vue` + 虚拟树 + 右键菜单 | GPUI 占位 | 按原型重写 |
| `useGroupManager`（localStorage 分组） | 无 | 分组/标签落库（新增表） |
| `use-cache-warming.ts`（智能预热） | engine 有索引/队列能力 | 采用方案 C（仅 databases/schemas） |
| `06-CACHE-OPTIMIZATION.md`（三层缓存 / 增量同步 / 版本迁移） | engine 已迁移 | 导航服务编排接入 |
| `database-navigator-store.ts`（refresh/clearCache/disconnect） | `db_navigator.rs` 只读分析库 | 移出；新服务接入连接 + 刷新 |
| `properties-registry.ts` + `properties-panel-dbeaver.html` | 无 | 属性面板注册表 + 右侧停靠面板 |
| localStorage 导航状态 | 无 | SQLite `navigator_state` |

## 6. 验证方式

- 每阶段：`cargo check -p rds-workbench -p rds-app -p rds-database --all-targets` 零告警
- 服务层集成测试：`crates/database/tests/`（缓存读取、分页、搜索、分组/标签 CRUD）、`crates/workbench/tests/`（连接/断开、面板装配）
- UI：`cargo run -p rds-app` 手动走通 §3 场景
- 主题：明暗切换核对 token（`theme-preview.html` 为基准）
- 架构红线：Feature 间无对方 view 依赖、无依赖环

## 7. 实现位置映射（设计决策 → 代码文件）

| 设计决策 | 代码文件 |
| --- | --- |
| 导航领域模型（NavNode/NavSource/NavState） | `crates/database/src/model.rs` |
| 导航编排服务（缓存/刷新/预热/搜索/分页） | `crates/database/src/navigator_service.rs` |
| 分组与标签服务（M:N + 多值；连接域共用） | ✅ `crates/engine/src/persistence/connection_org_store.rs`（2026-09-11 上提；原计划 `crates/database/src/group.rs` 取消） |
| 实时内省 | `crates/database/src/metadata_service.rs`（已有） |
| 属性面板注册表 | `crates/database/src/property_panel.rs` |
| 导航视图面板（标签页/分组/树/搜索） | `crates/workbench/src/components/database_nav_panel.rs` |
| 左 Dock 装配 | `crates/workbench/src/panels/` |
| 属性面板（编辑区右侧） | `crates/workbench`（编辑区分栏 + `crates/database` 数据） |
| 连接 / 断开 | `crates/workbench/src/services/connection_service.rs` |
| 数据源 CRUD + 标签读取 | `crates/workbench/src/services/data_source_service.rs` |
| 标签读写入口（导航侧） | `crates/workbench/src/services/nav_runtime.rs`（`list_tags`/`set_tags`） |
| 新增迁移（global 018 / project_meta 017） | `crates/engine/migrations/{global,project_meta}/` |
| 新表访问（navigator_state） | `crates/workbench/src/services/nav_store.rs`（导航视图状态私有） |
| 新表访问（groups / members / tags） | `crates/engine/src/persistence/connection_org_store.rs`（连接组织元数据，M3/M4 共用） |
| 协议链执行 / 隧道生命周期（`connection::chain::TunnelRegistry`，M3 C3） | `crates/connection/src/chain.rs` |
| 缓存占用 / 清理 | engine `MetadataCacheManager::{size,delete}`（仅设置入口调用） |
| 主题 token `search.match.background` | `assets/themes/rds-theme.json` |
| 视图开关（短码⇄文字、面板宽度） | `crates/settings` |
