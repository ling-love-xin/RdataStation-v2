# 工具栏自定义统一方案

> 状态：**刀 1–5 全部落地**（模型 / 通用面板 / 编辑器「设为默认」/ 草稿箱迁移 / 收口，见 §12–§18）；
> 后续三次形态变更与口径修正见 §19（Sheet → Popover）、§20（面板高度与触发容器）、§21（「画法」三态）。
> 与早期章节冲突时，以编号最大的章节为准。
> 目标：把「编辑器工具栏」与「草稿箱工具栏」两套各自生长的自定义能力收成一套机制，并给出后续面板接入的次序。
> 依据：全部结论取自仓库内代码，标注 `file:line`；无推测项。

## 0. 结论摘要

现状不是"只有两个面板有这个功能"，而是**三重不统一**：模型、作用域、交互。其中真正的缺陷是**作用域**——编辑器布局是 per-document 且没有"设为默认"，新文档永远回出厂九组；草稿箱却是全局一份。

方案分三层统一，不铺开到全部面板：

| 层 | 统一到什么 | 落点 |
|---|---|---|
| 模型 | `ToolbarLayout`（组 / 成员 / 分隔符 / 折叠 / 可见性）+ 新增"第二槽"表达左右分侧 | 新纯数据 crate `rds-toolbar-layout` |
| 交互 | `···` → `Popover` 面板，组头 / 成员 / 分隔符三类行 | 新 UI 原子 crate `rds-toolbar-ui` |
| 存储 | 面板级默认（settings 编码串）+ 文档级覆盖（`SavedDoc.toolbar`） | `rds-settings` 新增两个键 |

覆盖次序：编辑器 + 草稿箱（P0，本期）→ 结果集（P1，另立项）→ 导航栏（P2，待评估）。其余面板**主动不开放**。

## 1. 现状（实证）

### 1.1 编辑器工具栏

| 项 | 事实 | 位置 |
|---|---|---|
| 模型 | `ToolbarLayout { left: Vec<ToolbarSlot>, folded: Vec<ToolbarItemId> }` | `crates/editor/model/src/toolbar.rs:245-250` |
| 目录 | `ToolbarItemId` 24 项（`ALL`），默认 9 组 / 8 分隔符 / 默认隐藏 3 项 / 不可隐藏 1 项 | `toolbar.rs:22-102`、`toolbar.rs:267-306`、单测 `toolbar.rs:655-690` |
| 编码 | `可见项名,~隐藏项名,|` + `;组头名,…`（人可读、可手改） | `toolbar.rs:547-564` |
| 解码容错 | 未知名 / 重复项 / 空串 → `None`；目录扩项后缺项按 `ALL` 序补末尾、可见性取默认 | `toolbar.rs:574-633` |
| 作用域 | **每文档一份**：`SavedDoc.toolbar: Option<String>` | `crates/editor/model/src/recovery.rs:51` |
| 全局默认 | **不存在**。`EditorPanel` 构造即 `ToolbarLayout::default_layout()` | `crates/editor/ui/src/panel/mod.rs:418` |
| 交互 | `Popover` + 三类行；`···` 在最右 | `crates/editor/ui/src/chrome/toolbar_customize.rs:147-211` |
| 写回口径 | 唯一入口 `apply_toolbar_op` → 真变了才发 `StatusChanged` | `crates/editor/ui/src/panel/view/mod.rs:813-843` |

### 1.2 草稿箱工具栏

| 项 | 事实 | 位置 |
|---|---|---|
| 模型 | `BTreeMap<ToolbarButtonKey, ToolbarButtonCfg { visible, side: String, order: i32 }>` | `crates/settings/src/model/scratchpad.rs:8-29` |
| 目录 | 8 项；默认左 6（Search/NewFile/NewFolder/Reference/Import/Open）、右 2（Sort/Refresh） | `crates/scratchpad/src/scratchpad_view.rs:140-213` |
| 作用域 | **全局一份**：`settings.scratchpad.toolbar` | `crates/settings/src/model/scratchpad.rs:11-12` |
| 交互 | `DropdownMenu` 逐行：眼睛图标切换显隐 + 左/右 `Toggle` + `↑↓` + 拖拽把手 + 重置 | `crates/scratchpad/src/scratchpad_view/chrome.rs:1222-1413` |
| 装配 | 可见 → 按 `order`（-1 落默认序）排序 → 按 `side` 分进 `PanelToolbar` 左/右槽 | `chrome.rs:1415-1562` |
| 登记 | settings 注册表有一支 `Slot::ScratchpadToolbar`（`Composite`，不生成设置页控件） | `crates/settings/src/registry/mod.rs:192,384,526`；`service/scratchpad.rs:14` |

### 1.3 其余面板

`PanelToolbar::new` 共 16 处调用点（`app` 3、`analytics_resource` 3、`insight` 3、`workbench` 2、`mock` 1、`scratchpad` 1、`database/nav_view` 1、`+compare` 3 条运行条），全部**硬编码按钮，无自定义**。编辑器工具栏不用 `PanelToolbar`，自己画 `toolbar_frame`。

## 2. 已拍板的两个决策

1. **编辑器保留 per-document 布局**，但补「设为默认」——否则新建第 N 个文档永远丢配置。
2. **模型抽独立纯 crate**，不塞进 `workbench_shell`。

## 3. 对上一轮说法的一处纠正（重要）

上一轮我说"把 `toolbar_customize::render` 泛化后放进 `workbench_shell`"。**这条不成立**：

- `tools/editor-gates.ps1:42` 的依赖白名单是 `'rds-editor-ui' = @('editor_model', 'gpui-kit', 'syntect', 'two-face')`，`workbench_shell` 不在其中；
- 同文件 `crates/workbench/Cargo.toml:47` 又写明"只有 `rds-app` 可以依赖 `editor_*`"。

所以编辑器 UI **拿不到** `workbench_shell` 的组件。两条出路：

| 选项 | 代价 | 评价 |
|---|---|---|
| A. 新增 `rds-toolbar-ui`（依赖 `rds-toolbar-layout` + `gpui-kit`），并在门禁白名单登记 | 白名单加一项；新增一个 crate | **推荐**：职责单一，结果集/导航栏将来都用得上；`workbench_shell` 继续做布局外壳 |
| B. 组件并入 `workbench_shell`，白名单加 `workbench_shell` | 白名单加一项；shell 继续膨胀（已有 `result_style` / `panel_toolbar` / 尺寸常量） | 省一个 crate，但把"工具栏 UI"塞进"面板外壳" |

两者都要改门禁并登记，区别只在职责归属。下文按 A 写。

同理 `rds-editor-model` 的白名单（`tools/editor-gates.ps1:38`）要加 `toolbar`——与 `cell` / `exec-channel` 同性质（纯数据、零 UI），属既有先例。

## 4. 目标架构

```
rds-toolbar-layout        （新，纯数据：trait + Layout<I> + Row<I> + ToolbarOp<I> + encode/decode）
   ├─ rds-editor-model      type ToolbarLayout = Layout<ToolbarItemId>;  （re-export，API 路径不变）
   ├─ rds-settings          ScratchpadToolbarItem + 迁移函数 + 两个键
   └─ rds-toolbar-ui  （新，gpui-kit：通用 `···` 面板）
          ├─ rds-editor-ui
          ├─ rds-scratchpad
          └─ （将来）rds-result-panel / rds-database
```

依赖只向下，无环。`rds-toolbar-layout` 不依赖 gpui / settings / 任何特性 crate。

## 5. 模型 API 草案

> 落地版本与本草案的三处差异（以代码为准，见 §12.2）：目录取 `fn all()` 而非 `const ALL`；
> 槽位参数统一为 `Side`（`groups(side)` / `separator_positions(side)` / `insert_separator(side)` …），
> 没有单独的 `secondary_groups()`；跨槽用 `move_to(id, side)` 一个方法而不是两个。

```rust
// crates/toolbar-layout/src/lib.rs
pub trait ToolbarItem: Copy + PartialEq + Eq + std::fmt::Debug + 'static {
    const ALL: &'static [Self];
    fn code(self) -> &'static str;              // 编码串稳定名（改名 = 改协议）
    fn from_code(name: &str) -> Option<Self>;
    fn label(self) -> &'static str;
    fn visible_by_default(self) -> bool;
    fn fixed_visible(self) -> bool;
    /// 出厂分组（组 × 成员）。整份默认布局由此声明，不再硬编码在 `default_layout`
    fn default_groups() -> &'static [&'static [Self]];
}

pub enum Slot<I> { Item { id: I, visible: bool }, Separator }
pub struct Group<I> { pub head: I, pub items: Vec<I>, pub tail_separator: bool }
pub enum MoveDir { Left, Right }

pub struct Layout<I: ToolbarItem> {
    primary: Vec<Slot<I>>,     // 主槽（编辑器全部在这）
    secondary: Vec<Slot<I>>,   // 副槽（草稿箱"右"那一组；编辑器恒空）
    folded: Vec<I>,
}
```

`Layout<I>` 保留现有全部方法（`groups` / `group_of` / `is_visible` / `set_visible` / `move_item` / `move_group` / `toggle_collapsed` / `insert_separator` / `move_separator` / `remove_separator` / `separator_positions` / `reset` / `encode` / `decode` / `default_for()`），新增：

- `move_to_secondary(id)` / `move_to_primary(id)`（草稿箱左右换位）
- `secondary_groups()`（副槽投影）

`ToolbarOp<I>` 增加两个变体：`MoveToSecondary { id }`、`MoveToPrimary { id }`；其余 8 个照搬。

## 6. 编码格式与兼容

- 现行：`primary;folded`（第 2 段可省）。
- 扩展：`primary;folded;secondary`。**仅当 `secondary` 非空才输出第 3 段**。
- 解码：1 段 / 2 段视为旧格式，`secondary` 为空。
- 结论：编辑器的编码串字节与现在完全一致 → 旧 `SavedDoc.toolbar` 不动、旧版本回退也不丢；草稿箱用第 3 段，且它本来就没有旧编码串 → **无降级风险**。

## 7. 五刀拆解

每刀独立可回滚，验证通过再进下一刀。

### 刀 1：`rds-toolbar-layout` 纯模型

| 项 | 内容 |
|---|---|
| 新增 | `crates/toolbar-layout/Cargo.toml`、`crates/toolbar-layout/src/lib.rs`（通用 `ToolbarItem` trait + 两槽 `Layout` + 编码串；另写 15 条 fixture 单测覆盖通用算法） |
| 改 | workspace `Cargo.toml` members；`crates/editor/model/src/toolbar.rs` 瘦成"`ToolbarItemId` + `impl ToolbarItem` + `pub use` + 类型别名"；`editor/model/Cargo.toml` 加 `toolbar.workspace = true` |
| 保留 | 原 13 条 toolbar 单测**留在 editor-model**（用 `ToolbarItemId`，别名后原样编译）：它们断言的是"编辑器九组的视觉顺序 / 默认可见性"，属目录语义而非通用算法 |
| 改 | `crates/editor/ui/src/chrome/toolbar.rs` 的 `group_foldable` 保持具体类型签名（`FOLD_MENU_FAMILY: &[ToolbarItemId]`），只补 `Side::Primary` |
| 改 | `tools/editor-gates.ps1:38` 白名单加 `toolbar` |
| 验证 | `cargo test -p rds-toolbar-layout`；`cargo test -p rds-editor-model`；`cargo check --workspace`；`pwsh -File tools/editor-gates.ps1` 七条全 PASS |
| 回滚 | 整刀 revert（`ToolbarLayout` 仍是同一类型名，外部无感） |

**验收硬指标**：`ToolbarLayout::default_layout().encode()` 与迁移前逐字节相同（用旧值做断言常量）；`decode` 对 5 类坏数据仍返回 `None`。

### 刀 2：`rds-toolbar-ui` 通用面板 + 编辑器切换

| 项 | 内容 |
|---|---|
| 新增 | `crates/toolbar-ui/src/lib.rs`（`Popover` + 三类行 + `Switch` + `↑↓` + 分隔符行 + 重置；照搬 `chrome/toolbar_customize.rs` 的组件用法，禁手搓） |
| 签名 | `customize_popover<I>(id, rows: impl Fn(&App) -> Vec<Row<I>>, on_op: impl Fn(ToolbarOp<I>, &mut App) + Clone, extra: Option<ExtraAction>)` —— `rows` 用闭包每帧现算（`Popover::content` 本来每帧重建，见 `toolbar_customize.rs:160-162`） |
| 改 | `crates/editor/ui/src/chrome/toolbar_customize.rs` 只留 `build`（行投影）转调通用组件；`panel/view/mod.rs:1010` 不变 |
| 改 | `tools/editor-gates.ps1:42` 白名单加 `toolbar-ui`；`editor/ui/Cargo.toml` 加依赖 |
| 验证 | `cargo test -p rds-editor-ui --test panel_toolbar_chrome chrome panel_view host_events`；四个 `debug_selector`（`editor-toolbar-customize` / `-panel` / `-item-*` / `-sep-*`）必须原样存在 |
| 回滚 | revert 本刀，编辑器回自带实现 |

### 刀 3：编辑器「设为默认」

| 项 | 内容 |
|---|---|
| 事件 | `EditorViewEvent::ToolbarDefaultRequested { code: String }`（与 `LanguageChanged` / `BookmarksChanged` 同构：快照整份带出，宿主落盘） |
| 面板 | `ToolbarOp::SaveAsDefault` → `apply_toolbar_op` 里发上述事件；`···` 面板多一颗「设为默认」 |
| 设置 | `crates/settings/src/model/editor.rs` 加 `toolbar_default: Option<String>`；`registry` 登记键 `editor.toolbar.default`（参照 `scratchpad.toolbar` 的登记方式，`registry/mod.rs:384,526`） |
| 宿主 | 新建文档时读该键 → `EditorView::set_toolbar_layout(decode(code))`；解码失败静默回出厂 |
| 语义 | 「重置」= 回到用户默认（有默认时），无默认则出厂；「设为默认」把当前布局写进默认 |
| 验证 | 新增窗口级用例：设默认 → 新开文档布局等于默认 → 已有文档不受影响 → 删键后回出厂 |
| 回滚 | 本刀可单独 revert（默认键不被读即回旧行为） |

### 刀 4：草稿箱迁移

| 项 | 内容 |
|---|---|
| 新增 | `ScratchpadToolbarItem`（8 项，`impl ToolbarItem`，`code` 沿用 `as_str()` 的 `search|new_file|...`） |
| 改 | `settings::model::scratchpad` 加 `toolbar_layout: Option<String>`；`registry` 登记 `scratchpad.toolbar.layout` |
| 迁移 | `settings` 内纯函数 `migrate_legacy_toolbar(&BTreeMap) -> String`：按 `order`（-1 落 `ALL` 序）排序 → 按 `side` 分 primary/secondary → 编码。**旧键 `scratchpad.toolbar` 保留不删**（降级安全）；新键存在则忽略旧键 |
| 改 | `scratchpad_view.rs:348,484,554-569` 状态从 `BTreeMap` 换成 `Layout<ScratchpadToolbarItem>`；`chrome.rs:1209-1562` 的菜单与排序逻辑整体替换为「通用面板 + 两槽投影」；`actions.rs:745-782` 的 `persist_toolbar_cfg` 换成写新键 |
| 验证 | 迁移用例（旧配置 8 项含自定义 side/order → 新布局逐一等价）；`cargo test -p rds-scratchpad`（含 `toolbar_action_row_keeps_natural_width`、`toolbar_left_and_right_groups_split_at_panel_edges`）；旧 JSON 手测一次 |
| 回滚 | 迁移是"读旧写新"，revert 后旧键仍在，配置不丢 |

### 刀 5：收口

- `docs/architecture/ui/toolbar-customize-unification.md` 补"已落地"章节与实测数据；
- 在 `docs/architecture/dependencies/core-packages-2026-12-01-upgrade-assessment.md` §5.9 台账登记两个新 crate 的档位与理由（门禁白名单变更必须留痕）；
- 结果集（P1）/ 导航栏（P2）另立任务，不在本期。

## 8. 草稿箱迁移映射（逐项）

| 旧 | 新 |
|---|---|
| 键存在且 `visible=false` | 该项在布局里但 `visible=false`（面板仍有一行可重开） |
| 键不存在 | 落在默认位置、默认可见 |
| `side="right"` | 移进 `secondary` 槽 |
| `order >= 0` | 排序键（升序）；`-1` 用 `ToolbarItemKey::ALL` 的序 |
| 无组概念 | 迁移后每槽单组（不擅自给用户造分组） |
| 重置 | 清成 `default_for::<ScratchpadToolbarItem>()`（左 6 右 2，与现行默认一致） |

## 9. 验证矩阵

| 层 | 命令 | 通过标准 |
|---|---|---|
| 新模型 | `cargo test -p rds-toolbar-layout` | 全绿；编码串字节级与迁移前一致 |
| 编辑器契约 | `cargo test -p rds-editor-model` | 原 toolbar 用例全绿 |
| 编辑器 UI | `cargo test -p rds-editor-ui --test panel_toolbar_chrome chrome panel_view host_events` | 全绿；订阅器/选择器不变 |
| 草稿箱 | `cargo test -p rds-scratchpad` | 全绿；左右分槽断言不变 |
| 设置 | `cargo test -p rds-settings` | 新键往返 + 迁移用例 |
| 结构门禁 | `pwsh -File tools/editor-gates.ps1` | 七条全 PASS |
| 手工 | 编辑器改一项 → 关窗重开 → 保持；新建文档 → 继承默认；草稿箱调左右 → 重启 → 保持 | 三项都对 |

编译注意：本机 `cargo` 并行度高会 `0xc0000409` 崩，测试一律 `-j 1`/`-j 2`；`$env:CARGO_TARGET_DIR` 指向仓库 `target`。

## 10. 风险

| 风险 | 影响 | 处置 |
|---|---|---|
| 泛型化改动面大（`ToolbarOp` / `Row` / `group_foldable` 全部带类型参数） | 编译错误面广，但不改行为 | 刀 1 单独落地、单独验；先机械替换再编译修 |
| 门禁白名单变更 | 若漏改 `editor-gates.ps1` 直接 FAIL | 刀 1/刀 2 各自带一行白名单改动 |
| 草稿箱旧配置迁移写错 | 用户排布丢失 | 迁移是纯函数 + 8 项等价断言；旧键不删，可回退 |
| `SavedDoc.toolbar` 在会话表里 | 编码格式若改错，历史文档布局回默认 | 格式扩展只在第 3 段，编辑器串不变 |
| 文件规模门禁（⑦ 500–1200 需双注释） | 新文件超限被拦 | `rds-toolbar-layout` 已带"责任 + 不拆理由"头注释；`rds-toolbar-ui` 同样写 |

## 11. 非目标（本期不做）

- 结果集 / 导航栏 / 资产库 / Mock / Insight / 插件管理工具栏的自定义——按 P1/P2 另议，其余主动不开放；
- 工具栏按钮的**图标自定义**、拖拽式面板（现在是 ↑↓ 按钮）；
- 编辑器的模式控件与右对齐簇（通道 / 连接 / 只读锁）纳入自定义——见 `toolbar.rs:13-18` 的边界声明，保持现状。

## 12. 刀 1 落地记录（2026-12-08）

### 12.1 落地范围

| 文件 | 变更 |
|---|---|
| `crates/toolbar-layout/Cargo.toml` | 新增 `rds-toolbar-layout`，**零依赖**（连 serde 都不用：编码串自己写） |
| `crates/toolbar-layout/src/lib.rs` | `ToolbarItem` trait、`Side` / `Slot` / `Group` / `MoveDir` / `Layout<I>`、`catalog_is_complete`、编码 `encode` / `decode`，15 条 fixture 单测 |
| `crates/editor/model/src/toolbar.rs` | 930 → 590 行；只留 `ToolbarItemId`（24 项目录）+ `impl ToolbarItem`（含九组 `default_groups`）+ `ToolbarLayout` / `ToolbarGroup` 别名；13 条原测试 + 新增 1 条 |
| `crates/editor/model/Cargo.toml` | `toolbar.workspace = true` |
| 根 `Cargo.toml` | members 加 `crates/toolbar-layout`；`[workspace.dependencies]` 加 `toolbar = { path = "crates/toolbar-layout", package = "rds-toolbar-layout" }` |
| `crates/editor/ui/src/panel/mod.rs` | 三个分隔符包装方法内部传 `Side::Primary`（对外签名不变） |
| `crates/editor/ui/src/chrome/toolbar.rs` | `groups(Side::Primary)`；`use ToolbarItem as _`（`head.label()` 由 trait 提供） |
| `crates/editor/ui/src/chrome/toolbar_customize.rs` | `build` 两处加 `Side::Primary`；`fixed_visible()` 走 trait；测试同步 |
| `crates/editor/ui/tests/chrome.rs` | `use ToolbarItem as _`（`fixed_visible` / `visible_by_default` 走 trait） |
| `tools/editor-gates.ps1` | `rds-editor-model` 白名单加 `toolbar` |

### 12.2 与草案的两处偏差（已落地，需知会）

1. **原 13 条单测没搬到新 crate**。它们断言的是"编辑器九组的视觉顺序 / 默认隐藏三项 / 补缺顺序"，属目录语义；搬过去就要在新 crate 里复制一份 24 项目录。做法：留在 editor-model（别名后零改编译），新 crate 另写 15 条 6 项 fixture 覆盖通用算法与两槽语义——覆盖不减，且没有两份目录。
2. **目录用 `fn all()` 而不是关联常量**。trait 里放 `const ALL` 会让具体类型无法再保留同内容的 inherent `const ALL`（`ToolbarItemId::ALL` 有 6 处调用点）；改成 `fn all()` 后，`ToolbarItemId` 保住 `pub const ALL`，trait 侧用 `I::all()`。

### 12.3 实测结果

| 命令 | 结果 |
|---|---|
| `cargo test -p rds-toolbar-layout` | **15 passed / 0 failed** |
| `cargo test -p rds-editor-model` | 全 target ok（lib **78 passed**，含 toolbar 13+1 条） |
| `cargo test -p rds-editor-ui` | 全 target ok（lib **38 passed**，含 `toolbar_customize` 4 条；`panel_toolbar_chrome` 6、`chrome` 27、`panel_view` 28、`host_events` 6） |
| `cargo check --workspace -j 2` | Finished，无 error |
| `cargo clippy -p rds-toolbar-layout -p rds-editor-model --all-targets` | 无 warning |
| `pwsh -File tools/editor-gates.ps1` | ①–⑥ PASS，**⑦ FAIL**（见 12.4，均为他处既存红） |

**编码串字节级不变**：`ToolbarLayout::default_layout().encode()` 仍无分号（副槽为空不写第三段），由 `the_editor_only_uses_the_primary_slot` 断言锁死。

### 12.4 门禁 ⑦ 的红项（非本刀引入，逐条留档）

| 文件 | 行数 | 最后提交 | 归属 |
|---|---|---|---|
| `crates/editor/ui/src/chrome/sql_lineage_cards.rs` | 1381 | `de54f883` 2026-12-04 | 历史（>1200 硬拦） |
| `crates/editor/ui/src/panel/view/mod.rs` | 1216 | `fe184f40` 2026-12-08 | 并行会话已提交（>1200 硬拦） |
| `crates/editor/ui/src/panel/view/toolbar_chrome.rs` | 544 | `1e7679c5` 2026-12-08 | 并行会话（500–1200 缺双注释） |
| `crates/editor/ui/tests/panel_dialect.rs` | 515 | `b048abe9` 2026-12-04 | 历史（缺双注释） |
| `crates/editor/ui/tests/toolbar_right.rs` | 568 | 未提交（并行会话在途） | 并行会话（500–1200 缺双注释） |
| `crates/editor/services/src/sql/lineage.rs` | 1323 | `a52a4280` 2026-12-05 | 历史（>1200 硬拦） |

本刀新增/改动的文件（`crates/toolbar-layout/src/lib.rs`、`crates/editor/model/src/toolbar.rs` 等）均带"责任 + 不拆理由"双注释，未被 ⑦ 点名。上表 6 条属各自作者的在途/历史债，本刀不代改。

### 12.5 清理记录

- 删除 `editor_model::toolbar::ToolbarSlot` 别名与 `Slot` 的 re-export：全仓零引用（`Slot` 只在 `Layout` 内部与测试中按 `Slot::Item` 使用）。
- `ToolbarGroup` 别名保留（`chrome/toolbar.rs::group_foldable` 在用）。
- 旧模块无残留：`editor/model/src/toolbar.rs` 里不再有 `left` 字段、分隔符增删实现、`encode` / `decode` 本体；这些只有一份，在 `crates/toolbar-layout`。

## 13. 刀 2 落地记录（2026-12-08）

### 13.1 落地范围

| 文件 | 变更 |
|---|---|
| `crates/toolbar-ui/Cargo.toml` | 新增 `rds-toolbar-ui`，只依赖 `toolbar`（rds-toolbar-layout）+ `gpui-kit` |
| `crates/toolbar-ui/src/lib.rs` | `Row<I>` / `ToolbarOp<I>` / `CustomizeConfig` / `customize_popover` + 行渲染、图标列、移动/删除按钮、底部两个动作，2 条 id 前缀单测 |
| 根 `Cargo.toml` | members 加 `crates/toolbar-ui`；`[workspace.dependencies]` 加 `toolbar-ui = { path = "crates/toolbar-ui", package = "rds-toolbar-ui" }` |
| `crates/editor/ui/Cargo.toml` | `toolbar-ui.workspace = true`（**不直接依赖** `toolbar`：目录 trait 走 `editor_model::toolbar` 的 re-export） |
| `crates/editor/ui/src/chrome/toolbar_customize.rs` | 583 → 230 行；`Row` / `ToolbarOp` 改成 `toolbar_ui` 的类型别名（`ToolbarItemId` 实例化），删掉 `render` 本体 / `icon_cell` / `row` / `move_button`，只留 `CustomizeModel` / `build` / 一段薄的 `render`（注入前缀、图标、落地回调） |
| `crates/editor/ui/src/chrome/mod.rs` | 删掉零引用的 `Row as CustomizeRow` re-export（`CustomizeModel` / `ToolbarOp` 保留） |
| `tools/editor-gates.ps1` | `rds-editor-ui` 白名单加 `toolbar-ui`（附理由：与 gpui-kit 同层的通用渲染层，不碰业务） |

### 13.2 设计要点

1. **三个注入点**：`rows`（每帧现算 `Vec<Row<I>>`）、`icon`（`Fn(I) -> Option<IconName>`）、`on_op`（`Fn(ToolbarOp<I>, &mut App)`）。通用 crate 里没有 `EditorView`、没有目录、没有主题取色硬编码。
2. **ElementId 单点拼装**：入口按钮 / 面板 / 行 / 行内控件全部由 `CustomizeConfig::id(suffix)` 拼出。编辑器传 `id_prefix = "editor-toolbar-customize"`，所以 `editor-toolbar-customize`（入口）、`…-panel`、`…-group-{id:?}`、`…-item-{id:?}`、`…-sep-{index}` 与统一前**逐字相同**；行内控件改为带前缀（`…-fold-…` / `…-vis-…` / `…-group-up-…` 等），编辑器与将来草稿箱两个面板共存时不会撞 id。
3. **为什么把 `Row` / `ToolbarOp` 放进 UI crate**：草案写的是"面板接收 `Row<I>` 与 `ToolbarOp<I>`"，没说定义放哪。落地时两者随 `customize_popover` 一起进 `rds-toolbar-ui`——否则通用 crate 要反过来依赖某个"行定义"来源。编辑器侧用类型别名保住 `chrome::ToolbarOp` / `editor_ui::chrome::toolbar_customize::ToolbarOp` 两个既有路径，测试与 `apply_toolbar_op` 零改。
4. **文案仍中文直出**：与统一前一致（`rds-editor-ui` 至今不依赖 `shared`，无 `tr` 可用）。将来接 i18n 时改 `rds-toolbar-ui` 一处即可，面板文案不再散在两处。
5. **每帧 clone 回调**：`Popover::content` 是 `Fn`，闭包内必须 `on_op.clone()` 再交给按钮，不能把捕获值移走（首版按 `FnOnce` 写会编译失败，已修）。

### 13.3 实测结果（2026-12-08）

| 命令 | 结果 |
|---|---|
| `cargo check -p rds-toolbar-ui` | Finished，无 error / warning |
| `cargo check -p rds-editor-ui --all-targets` | Finished，无 error |
| `cargo check --workspace -j 2` | Finished，无 error |
| `cargo test -p rds-toolbar-ui` | **2 passed / 0 failed** |
| `cargo test -p rds-editor-ui --lib` | **38 passed**（含 `toolbar_customize` 5 条行投影用例） |
| `cargo test -p rds-editor-ui --test panel_toolbar_chrome` | **6 passed**（真实渲染 + 点击驱动，锁 `editor-toolbar-customize` selector 与面板行为） |
| `cargo test -p rds-editor-ui --test toolbar_panel` | **3 passed** |
| `cargo test -p rds-editor-ui --test host_events` | **6 passed** |
| `cargo clippy -p rds-toolbar-ui --all-targets` | 无 warning |
| `cargo clippy -p rds-editor-ui --all-targets` | 2 条 warning，均在 `chrome/toolbar_right.rs:153` / `:308`（并行会话在途文件，非本刀） |
| `pwsh -File tools/editor-gates.ps1` | ①–⑥ PASS，**⑦ FAIL**（6 条，见 §12.4，均为他处既存红） |

### 13.4 清理记录

- 删掉 `crates/editor/ui/src/chrome/mod.rs` 的 `Row as CustomizeRow` re-export：全仓（含 `apps/`）零引用，属统一后遗留的死别名。
- 旧渲染实现无残留：`icon_cell` / 行渲染 / `move_button` / 底部两按钮全仓只有 `crates/toolbar-ui` 一份；`toolbar_customize.rs` 里不再有 `Button` / `Switch` / `Separator` / `Popover` 的直接组装。
- `rds-editor-ui` 未新增 `toolbar`（rds-toolbar-layout）直接依赖：目录 trait 仍从 `editor_model::toolbar` 取，依赖边数不增。

## 14. 刀 3 落地记录（2026-12-08）

### 14.1 落地范围

| 文件 | 变更 |
|---|---|
| `crates/toolbar-ui/src/lib.rs` | `ToolbarOp::SaveAsDefault`；`CustomizeConfig.save_default_label: Option<&'static str>`（`None` = 该工具栏不摆这颗按钮）；底部动作行第三颗 `save-default`（`IconName::Check`）；id 断言补一条 |
| `crates/editor/ui/src/chrome/toolbar_customize.rs` | 构造点注入 `save_default_label: Some("设为默认")`（231 行） |
| `crates/editor/ui/src/panel/view/mod.rs` | `EditorViewEvent::ToolbarDefaultRequested { code: String }`；工作台信号 match（`:2455` 那段）补 `=> return`；四条工具栏口迁出（见下行），文件回到 1086 行 |
| `crates/editor/ui/src/panel/view/toolbar_layout.rs` | **新增**（66 行）：`set_toolbar_layout` / `toolbar_layout` / `set_toolbar_default` / `apply_toolbar_op`（含 `SaveAsDefault` 分支）。模块名带 `_layout`：`chrome::toolbar` 已被主文件引入，同叫 `toolbar` 会撞名（首次编译即 `E0255`） |
| `crates/editor/ui/src/panel/mod.rs` | 字段 `toolbar_default: Option<ToolbarLayout>`（`None` = 没人存过）；`reset_toolbar` 改成"有默认回默认、无默认回出厂"；新增 `toolbar_default_layout()` / `set_toolbar_default()` |
| `crates/settings/src/model/editor.rs` | 第 16 个字段 `toolbar_default: String`（**空串 = 无默认**）+ `default_toolbar_default()` |
| `crates/settings/src/registry/mod.rs` | `Slot::EditorToolbarDefault`；`"editor.toolbar_default" =>` 映射；`kind_of_slot` → `KindTag::Text`（`slot_is_scalar` 走黑名单，自动为标量） |
| `crates/settings/src/registry/entries/editor.rs` | 新增一条：`group: "toolbar"`、`SettingKind::Text`、`default_json: "\"\""`、`SettingEffect::NextUse`、**`SettingEntry::Module`**（不摆设置页，写入口只在面板） |
| `crates/settings/src/service/mod.rs` | `value_by_key` 增一支（`Text(toolbar_default)`）；`apply_by_key` 的 editor 段并入新槽 |
| `crates/settings/src/service/editor.rs` | `apply_slot` 增一支（trim 后空串 = 清除、非空原样存）；新增 `editor_toolbar_default(cx) -> Option<String>` / `set_editor_toolbar_default(Option<String>, cx)` |
| `crates/app/src/editor_gateway.rs` | 字段 `toolbar_default_subs`；`subscribe_toolbar_default`（写设置库 + 广播所有已开视图）；`materialize` 建面板时注入（`is_sql` 分支**之前**，对所有文档生效）；`close` 摘订阅 |
| `crates/editor/ui/tests/panel_toolbar_default.rs` | **新增**（161 行，2 条窗口级用例） |

### 14.2 与草案的三处偏差（已落地，需知会）

1. **键名是 `editor.toolbar_default`，不是草案写的 `editor.toolbar.default`**。登记不变式要求 `key` 与 `Settings` 的 JSON 字段路径逐字一致（`registry::tests::model_leaves_match_the_registry` 拿模型叶子与登记表对差集），字段叫 `editor.toolbar_default`，键就必须同名。
2. **模型类型是 `String`，不是草案写的 `Option<String>`**。不变式 3（`registered_defaults_match_the_model`）要求"登记默认 == 模型默认"，而不变式（`default_value_follows_the_declared_kind`）要求 `Text` 形态的默认值能解析成字符串——`null` 两条都过不了。取"空串 = 无默认"后三者同形；`SettingsService::editor_toolbar_default` 对外仍返回 `Option<String>`，调用方不必自己判空串。
3. **「设为默认」是底部动作行第三颗，不是 `···` 按钮旁的单颗**。底部已有「添加竖线分隔符」「重置默认」，三颗同一语义层（都对整份布局生效）；并且由 `CustomizeConfig.save_default_label` 决定摆不摆——刀 4 的草稿箱若不需要"全局默认"，传 `None` 即可，通用层不下判断。

### 14.3 语义（四条路径，逐条对应代码）

| 路径 | 行为 | 落点 |
|---|---|---|
| 新文档出生 | 读 `editor.toolbar_default` → `decode` → `set_toolbar_layout` + `set_toolbar_default`；解不开静默回出厂 | `editor_gateway.rs::materialize`（`is_sql` 分支前） |
| 打开已有文档 | 先按默认出生，随后 `SavedDoc.toolbar` 覆盖（`restore_sessions` → `view.restore`），**排过布局的文档不受默认影响** | 同上 + `panel/view/restore.rs` |
| 重置 | 有默认回默认，无默认回出厂九组序 | `EditorPanel::reset_toolbar` |
| 设为默认 | `apply_toolbar_op(SaveAsDefault)` → emit `{ code }`（**不改布局**，回 `false` 所以不发 `StatusChanged`）→ 宿主写设置库并广播所有已开视图的 `toolbar_default` | `panel/view/toolbar_layout.rs` + `editor_gateway.rs::subscribe_toolbar_default` |

**新增的退化行为（须知会）**：`SavedDoc.toolbar = None` 的老文档（从没排过布局）在用户存过默认后会**继承默认**——以前它总是出厂序。这是"默认"这个词的应有之义，但与旧行为不同，写在这里备案。

### 14.4 实测结果（2026-12-08）

| 命令 | 结果 |
|---|---|
| `cargo check -p rds-toolbar-ui -p rds-settings` | Finished，无 error |
| `cargo check -p rds-editor-ui` | Finished，无 error / warning |
| `cargo check -p rds-app` | Finished，无 error |
| `cargo test -p rds-settings` | **62 passed / 0 failed**（含两条登记不变式；首次跑红过一次：`default_json` 写 `null` 与 `Text` 形态冲突，改 `""` 后绿） |
| `cargo test -p rds-toolbar-ui` | **2 passed** |
| `cargo test -p rds-editor-ui --test panel_toolbar_default` | **2 passed**（新用例：重置回默认 / 设为默认只上报不改布局） |
| `cargo test -p rds-editor-ui --test panel_view` | **28 passed** |
| `cargo test -p rds-editor-ui --test panel_toolbar_chrome` | **6 passed** |
| `cargo test -p rds-editor-ui --test host_events` | **6 passed** |
| `cargo test -p rds-editor-ui --test toolbar_panel` | **3 passed** |
| `cargo test -p rds-editor-ui --test toolbar_right` | **15 passed** |
| `cargo test -p rds-editor-model --lib` | **78 passed** |
| `cargo clippy -p rds-editor-ui -p rds-toolbar-ui -p rds-settings --all-targets` | 2 条 warning，均在 `chrome/toolbar_right.rs:153` / `:308`（并行会话在途，非本刀） |
| `pwsh -File tools/editor-gates.ps1` | ①–⑥ PASS，⑦ FAIL **5 条**（从 6 条降到 5 条，见 14.5） |

**新用例的反证方向**（写进注释）：把 `reset_toolbar` 改回无脑 `self.toolbar.reset()` → 第一条红；让 `SaveAsDefault` 顺手重置或不发事件 → 第二条红。

### 14.5 规模与清理

- 加完这刀后 `panel/view/mod.rs` 一度到 **1250 行**（门禁 ⑦ 多出一条新红，属本刀引入）。按该文件既有惯例（`restore` / `doc_format` / `executor` 三次"整块迁出"）把四条工具栏口迁到 `panel/view/toolbar_layout.rs`，主文件回到 **1086 行**，⑦ 的红项从开工前 6 条降到 **5 条**。
- 迁出后 `use editor_model::toolbar::ToolbarLayout;` 在主文件变成 unused（clippy 报出），已删。
- 未新增任何重复实现：`Reset` / `SaveAsDefault` 的判定只在 `toolbar_layout.rs` 一处；设置侧读写只走 `SettingsService` 单口（`subscribe_toolbar_default` 不直接摸 `Settings` 全局）。
## 15. 刀 4 落地记录（2026-12-08）

### 15.1 落地范围

| 文件 | 变更 |
|---|---|
| `crates/toolbar-ui/src/lib.rs` | 新增 `project_rows(layout, split_sides, foldable)` 通用行投影（原先只有编辑器那份私有投影）；`Row::Item.side: Option<Side>`（`Some` 才在行上摆左右两个 `Toggle`）；`ToolbarOp::MoveToSide { id, side }`；`CustomizeConfig` 增 `entry_selector` / `entry_tooltip` / `entry_icon`（入口控件不再写死 ⋯ 图标与 selector） |
| `crates/editor/ui/src/chrome/toolbar_customize.rs` | `build` 收成一行 `project_rows(layout, false, group_foldable)`——编辑器自己的行投影整块删掉（原 231 行降到约 200），单槽口径由 `split_sides = false` 表达 |
| `crates/editor/ui/src/panel/view/toolbar_layout.rs` | `apply_toolbar_op` 补 `MoveToSide => false`（单槽面板不会发这条，仅为 match 穷尽） |
| `crates/settings/src/model/scratchpad.rs` | 新增 `toolbar_layout: String`（空串 = 未定制）；`toolbar` 字段注释改为"旧口径，只读不写"；`ToolbarButtonCfg` 三个字段注释同步改口径 |
| `crates/settings/src/registry/mod.rs` | `Slot::ScratchpadToolbarLayout` + `"scratchpad.toolbar_layout" =>` 映射 + `KindTag::Text` |
| `crates/settings/src/registry/entries/scratchpad.rs` | 新增条目（`Text` / `default_json: "\"\""` / `Immediate` / `SettingEntry::Module`） |
| `crates/settings/src/service/mod.rs` | `value_by_key` 增一支；`apply_by_key` 的 scratchpad 段两位并列（`ScratchpadToolbar` / `ScratchpadToolbarLayout` 都进 `scratchpad::apply_slot`） |
| `crates/settings/src/service/scratchpad.rs` | `apply_slot` 改 `match (slot, value)`；新增 `SettingsService::scratchpad_toolbar_layout(cx) -> Option<String>`（trim 后空 = `None`）/ `set_scratchpad_toolbar_layout` / `legacy_scratchpad_toolbar` |
| `crates/scratchpad/src/scratchpad_view/scratchpad_toolbar.rs` | **新增**（约 340 行）：目录 `ScratchpadToolbarItem`（8 项，码不动）+ `factory_layout()`（左 6 右 2）+ `layout_from_code` / `layout_from_legacy` / `code_of_layout` / `icon_of_item` + 7 条单测 |
| `crates/scratchpad/src/scratchpad_view.rs` | 状态字段 `toolbar_cfg: BTreeMap` → `toolbar: Layout<ScratchpadToolbarItem>`；`new()` 三段式读入（新键 → 旧键迁移 → 出厂）；删旧 `ToolbarButtonKey` 枚举与 impl、删 `toolbar_drag` 字段、删 `ToolbarButtonCfg` 别名 |
| `crates/scratchpad/src/scratchpad_view/chrome.rs` | ⋯ 入口换成 `toolbar_ui::customize_popover`；渲染改成"布局投影出两槽 id 序 → 从按钮池里按序取"；`persist_toolbar_cfg` 改写新键（等于出厂写空串）；删 `ToolbarDragOverlay`（拖拽把手已随菜单移除） |
| `crates/scratchpad/src/scratchpad_view/actions.rs` | 新增 `apply_toolbar_op`（10 个变体逐个落 `Layout`）；删 `reorder_toolbar`（拖拽重排，已无调用者） |
| `crates/scratchpad/src/scratchpad_view/tests.rs` | `toolbar_more_toggles_visibility_and_reset` 改走布局（`set_visible(.., false)` / `factory_layout()` / `move_to(Sort, Primary)`）；目录断言 `side()` / `default_side_text()` 改 `default_side()` |
| `crates/scratchpad/Cargo.toml` | 加 `toolbar` / `toolbar-ui` 依赖（带理由注释） |

### 15.2 与 §7 草案的四处偏差（已落地，需知会）

1. **键名是 `scratchpad.toolbar_layout`，不是草案的 `scratchpad.toolbar.layout`。** 同 §14.2 第 1 条：登记不变式要求 key 与模型 JSON 叶子路径逐字一致。
2. **模型类型是 `String`（空串 = 未定制），不是 `Option<String>`。** 同 §14.2 第 2 条：`registered_defaults_match_the_model` 与 `default_value_follows_the_declared_kind` 两条不变式同时卡住 `null`；对外访问器仍返回 `Option<String>`。
3. **迁移函数落在 `crates/scratchpad`，不在 `crates/settings`。** `settings` 不依赖 `rds-toolbar-layout`（依赖方向同上刀），旧键到布局的换算必须由认识两侧的调用方做——即 `scratchpad_toolbar::layout_from_legacy`。`settings` 侧只提供 `legacy_scratchpad_toolbar(cx)` 把旧表原样交出来。
4. **面板交互从"拖拽把手 + 眼睛图标"改成"↑↓ + Switch + 侧 Toggle"。** 拖拽重排按 §11 非目标条款移除（`actions.rs::reorder_toolbar` 与 `ToolbarDragOverlay` 一并删）；位置切换从旧菜单的左右两颗小按钮变成行内 `Toggle`，语义不变（`MoveToSide`）。

### 15.3 语义（五条路径，逐条对应代码）

| 路径 | 行为 | 落点 |
|---|---|---|
| 启动读入 | 先读 `scratchpad.toolbar_layout` → 解得开就用；空串/解不开 → 读旧键 `scratchpad.toolbar` 迁移（有内容才认，主槽空则弃用）；再不行 → 出厂布局（左 6 右 2） | `ScratchpadView::new` + `layout_from_code` / `layout_from_legacy` |
| 面板改布局 | `ToolbarOp` → `apply_toolbar_op` → 改 `Layout`；只有真变化才落盘 | `actions.rs::apply_toolbar_op` |
| 落盘 | `code_of_layout` 编码；等于出厂写 `None`（→ 空串）；旧键一个字节不动 | `chrome.rs::persist_toolbar_cfg` |
| 重置 | `factory_layout()`（不是 `Layout::default_layout()`——后者会把 8 项全塞主槽） | `actions.rs` 的 `Reset` 分支 |
| 回退到旧版本 | 旧版本读 `scratchpad.toolbar`（我们没动过它），布局回到上次旧版本的状态 | 设计使然，无需代码 |

**必须写明的两处不对称**：

- **旧键只读不写**：`persist_toolbar_cfg` 不再触碰 `scratchpad.toolbar`。代价是新版本里改了布局、再回退旧版本，看到的是"上次旧版本时的排布"而不是最新排布。收益是删键不可逆——保留一个版本周期再删，符合 §6「兼容」的既定口径。
- **面板图标与工具栏按钮图标来源不同**：面板 `icon_of_item` 用 `gpui_kit::assets::IconName`（`customize_popover` 的入参类型），工具栏按钮仍用 `gpui_kit::component::IconName` + 两条 svg 路径（`icons/folder-open.svg` / `icons/link.svg`，统一之前就有的写法）。两者指向同一套 lucide 图，视觉一致；但**不要**以为改一处图标就能同时改两处。

### 15.4 实测结果（2026-12-08）

| 命令 | 结果 |
|---|---|
| `cargo check -p rds-scratchpad --all-targets` | Finished，无 error / warning |
| `cargo check -p rds-editor-ui --all-targets` | Finished（40 个 target 全过） |
| `cargo check --workspace --all-targets` | **Finished in 3m49s**，零 warning |
| `cargo test -p rds-scratchpad -j 2` | **67 passed / 0 failed**（含改写后的 `toolbar_more_toggles_visibility_and_reset`、新增 `scratchpad_toolbar::tests` 7 条） |
| `cargo test -p rds-editor-ui --lib` | **38 passed**（含 `toolbar_customize` 5 条，投影收进通用层后断言不变：`9 + 24 + 8` 行） |
| `cargo test -p rds-editor-ui --test panel_toolbar_default` | **2 passed** |
| `cargo test -p rds-editor-ui --test panel_view` | **28 passed** |
| `cargo test -p rds-editor-ui --test toolbar_panel` | **3 passed** |
| `pwsh -File tools/editor-gates.ps1` | ①–⑥ PASS；⑦ FAIL **5 条**（与刀 3 后完全一致，无一条来自本刀） |

**编译期两次真错误（记录以免重犯）**：

1. `icon_of_item` 首版返回 `gpui_kit::component::IconName`，而 `customize_popover` 的 `icon` 参数要 `gpui_kit::assets::IconName` → `E0271`，且 `Link` / `Inbox` 在精简枚举里根本不存在（`E0599`）。改 `use gpui_kit::assets::IconName;` 后两条同时消失。
2. `chrome.rs` 里的 `use toolbar::ToolbarItem as _;` 是多余 import——`visible_items` 是 `Layout` 的固有方法，不需要 trait 在作用域。编译器 warning 直接指出。

### 15.5 规模与清理（刀 5 同一轮完成）

- `chrome.rs` 净减：删掉 ⋯ PopupMenu 构造（约 300 行分槽渲染 + 菜单行）与 `ToolbarDragOverlay`，新增 178 行通用面板 + 约 120 行按钮池/取用逻辑。文件从约 2560 行降到约 2500 行。
- **删掉的死代码**：`actions.rs::reorder_toolbar`（拖拽重排，唯一调用点随菜单消失）、`ToolbarDragOverlay`（拖拽浮层）、`scratchpad_view.rs` 的 `ToolbarButtonCfg` 类型别名（无人引用）、`chrome.rs` 的 `toolbar::ToolbarItem as _` import。
- **删掉的失效断言**：`ToolbarButtonKey::side()` / `default_side_text()`（随旧 impl 删除），换成 `default_side()` 的左右双断言。
- 未新增重复实现：行投影只有 `toolbar_ui::project_rows` 一处（编辑器与草稿箱都过它）；布局变更只有各自一个 `apply_toolbar_op`；设置读写只走 `SettingsService`。
- 遗留待议（未做，需用户拍板）：草稿箱面板底部仍会出现「添加竖线分隔符」按钮，而草稿箱出厂布局没有分隔符、旧 UI 也从来没有这个能力。要不要给 `CustomizeConfig` 加一个"允许分隔符"开关把它屏蔽掉，等确认。
## 16. 更名记录（2026-12-09）

**`crates/toolbar`（`rds-toolbar`）→ `crates/toolbar-layout`（`rds-toolbar-layout`）**，依赖别名 `toolbar` → `toolbar-layout`。

起因：用户读「`crates/toolbar`」时理解为「工具栏组件」，并反问「gpui-kit 本身就有这个组件呀」。这个误读是名字造成的，不是结构造成的——本 crate 一行 UI 都没有，工具栏渲染一直是 gpui-kit 的 `toolbar::Toolbar`（内层）+ `workbench_shell::PanelToolbar`（外壳），面板是 `rds-toolbar-ui`。名字带 `layout` 之后，三者的层次在命名上就能分开。

| 改动 | 位置 |
|---|---|
| 包名 | `crates/toolbar-layout/Cargo.toml`：`name = "rds-toolbar-layout"` |
| 目录 | `crates/toolbar` → `crates/toolbar-layout`（含 `src/lib.rs` 原样） |
| workspace | 根 `Cargo.toml`：members + `[workspace.dependencies]` 的 `toolbar-layout = { path, package }` |
| 依赖键 | `crates/editor/model`、`crates/scratchpad`、`crates/toolbar-ui` 三处 `toolbar.workspace` → `toolbar-layout.workspace` |
| Rust 路径 | `use toolbar::` → `use toolbar_layout::`、`toolbar::Side` → `toolbar_layout::Side`，共 14 处（toolbar-ui 2、scratchpad_view 1、scratchpad_toolbar 2、chrome 3、actions 3、tests 3、editor/model 1） |
| 门禁白名单 | `tools/editor-gates.ps1` 的 `rds-editor-model` 白名单 `'toolbar'` → `'toolbar-layout'` |
| 注释 | 各 crate 头注释、`recovery.rs` 的指引、本文档与 §5.9 台账 |

**没有改的**：

- `rds-toolbar-ui` 保持原名——它的语义是「工具栏自定义**面板**」，名字没歧义，且改名会让两个 crate 的对应关系（layout / ui）反而变乱。
- `editor/ui` 里的 `chrome::toolbar` 模块保持原名——它是编辑器工具栏的**内容模型**（命令映射、分段），与 `rds-toolbar-layout` 是两回事，`use toolbar::` 的那批路径属于它，一处没动。
- `gpui-kit` 的 `toolbar::Toolbar` 当然不动。

**验证**（改名后重跑）：

| 命令 | 结果 |
|---|---|
| `cargo check --workspace --all-targets` | Finished in 1m55s，零 error / warning |
| `cargo test -p rds-toolbar-layout -p rds-toolbar-ui -p rds-editor-model -p rds-settings -p rds-scratchpad` | **78 / 4 / 15 / 62 / 67** 全绿（共 32 个 target，0 failed） |
| `pwsh -File tools/editor-gates.ps1` | ①–⑥ PASS（② 依赖方向确认白名单改名生效）；⑦ 仍是那 5 条历史项 |
## 17. 改版定稿（2026-12-09，两轮确认后）

前面 §12–§15 的口径（`Slot = Item | Separator`、分隔符兼任组边界）**作废**，以本章为准。改名相关的 §16 仍然有效。

### 17.1 为什么要改

旧模型里 `Separator` 同时担三件事：竖线、组边界、折叠状态的锚点（`folded: Vec<I>` 用组内第一项当键）。一旦组要渲染成 `DropdownButton`（组必须有独立身份，第一项做显示），这三件事就撑不住——第一项可以被移走、可以被隐藏，折叠键会漂。用户的原意只有第一件：**竖线只是工具栏上的一根线**。

### 17.2 新模型

```rust
pub struct Item<I> { pub id: I, pub visible: bool }
pub struct Group<I> { pub id: GroupId, pub items: Vec<Item<I>>, pub collapsed: bool }
pub enum Node<I> { Item(Item<I>), Group(Group<I>) }
pub struct Layout<I> { pub primary: Vec<Node<I>>, pub secondary: Vec<Node<I>> }
```

四条硬规则：

| 规则 | 理由 |
|---|---|
| 组与独立项**平级**，都排在槽序列里 | 用户口径：「不在分组，是工具栏的左右位置，对象包含分组」 |
| 组内只有顺序，**没有槽** | 一个组渲染成一个 `DropdownButton`，跨区就没法画 |
| 竖线**不是对象**，是组边界的自动装饰 | 用户原意：竖线就是一根线 |
| 折叠键 = `GroupId`，不是组内第一项 | 旧实现会漂 |

`GroupId` 用 `u32` 递增序号，只在内存里做 `ElementId`；**不进编码串**（解码时按出现顺序重编），避免重排后 id 与串不一致。

### 17.3 动作全集（面板上只有这些）

```rust
pub enum Step { Prev, Next }
pub enum Edge { First, Last }
pub enum NodeRef { Item(I), Group(GroupId) }

pub enum ToolbarOp<I> {
    SetVisible { item: I, on: bool },                        // 组内项与独立项通用
    MoveItem   { group: GroupId, item: I, dir: Step },        // 组内，一格
    MoveItemTo { group: GroupId, item: I, edge: Edge },       // 组内，到头
    MoveNode   { node: NodeRef, dir: Step },                  // 顶层，一格（整组连内部一起走）
    MoveNodeTo { node: NodeRef, edge: Edge },                 // 顶层，到头
    FlipSide   { node: NodeRef },                             // 顶层，换区（循环，仅两个区）
    ToggleCollapsed { group: GroupId },
    SplitGroupAfter { group: GroupId, item: I },              // 自此另起一组
    MergeWithNext   { group: GroupId },                       // 与下一组合并
    Reset,
    SaveAsDefault,                                            // 仅编辑器
}
```

文案口径（用户定）：**换区**叫「换到右侧区 / 换到左侧区」；**顺序**叫「往前 / 往后 / 移到最前 / 移到最后」。两套词不混用。

禁用条件（面板置灰，不靠模型返回 false 事后兜）：

| 动作 | 何时禁用 |
|---|---|
| `MoveItem{Prev}` / `MoveNodeTo{First}` | 已在序列首位 |
| `MoveItem{Next}` / `MoveNodeTo{Last}` | 已在序列末位 |
| `FlipSide` | 目标区已有该节点（不会发生，仅防御） |
| `SplitGroupAfter` | 该 item 已是组内最后一项（切出来是空组） |
| `MergeWithNext` | 组已在末位 |
| `SetVisible` | `ToolbarItem::fixed_visible()` 为真的项 |

### 17.4 编码 v2 与迁移

新格式（人可读、可手改、不依赖 serde）：

```
v2:<主槽>;<副槽>
```

| 记号 | 含义 |
|---|---|
| `;` | 槽分隔（省掉第二段 = 副槽空） |
| `\|` | 槽内**节点**分隔 |
| `{}` | 组；不带花括号的是独立项 |
| `,` | 组内项分隔 |
| `~` | 项隐藏（`~exec-all`） |
| `!` | 组折叠（`!{exec-run,exec-all}`） |

例：`v2:bookmark,{exec-run,~exec-all}|{export-result}` = 主槽「独立项 bookmark」+「组(exec-run 可见, exec-all 隐藏)」；副槽「组(export-result)」。
编辑器只用主槽，产出 `v2:toggle-bookmark,function-manual;{...};...` 这样单段串。

**旧串迁移（无损）**：无 `v2:` 前缀的按旧三段解析 `主槽;折叠组头;副槽`，每个槽内按 `|` 切段，**每段正好成一个组**；第二段里的每个组头 → 找到含它的组标 `collapsed`。旧串里的 `~` 隐藏语义不变。因此老用户布局一项不丢，只是"原来用竖线分出来的段"正式变成组。

反向不保证：v2 写出的串，旧版本读不了（会有 `v2:` 前缀不认识）。版本回退由用户在升级前决策，不额外做双写。

### 17.5 工具栏本体渲染规则（用户第 ① 条确认：这是本体，不是面板）

| 节点 | 渲染 |
|---|---|
| `Item` | 普通 `Button`（icon / label / tooltip / on_click 用该项自己的） |
| `Group`，可见项 ≥ 2 | `DropdownButton`：左半 = 组内**第一个可见项**的 Button；右半 caret = `PopupMenu` 列出组内其余可见项（点击执行该项） |
| `Group`，可见项 = 1 | 退化成普通 `Button`，**不带 caret**（避免"点开只有一个同名项"） |
| `Group`，可见项 = 0 | **整组不渲染**（不留空壳） |
| 组之间 | 自动 `Separator::vertical()` |
| 槽 | 主槽左对齐、副槽右对齐，仍由 `workbench_shell::PanelToolbar` 三槽承载 |

`DropdownButton` 事实（已核实）：`vendor/gpui-component/src/button/dropdown_button.rs:27`，`button(Button)` + `dropdown_menu(Fn)`，两半共享 variant / size，ghost 下 hover 任一半整体浮出。

### 17.6 面板：Popover → Sheet

**事实**：`Sheet::new(window, cx)` + `title / footer / size(DefiniteLength) / resizable / overlay / overlay_closable / on_close`（`vendor/gpui-component/src/sheet.rs:75-129`）；`WindowExt::open_sheet` 默认 `Placement::Right`（`window_ext.rs:146-151`）。项目现有 2 处用法（`saved_view_dialog` / `engine_extensions`）。

> 2026-12-11 变更：`group_manager_dialog` / `tag_manager_dialog` / `tag_assign_dialog` 三处**已改回模态 Dialog**（用户裁决：这类面板是增删改查，标题 / 错误位 / 底部按钮须固定在框内，贴边抽屉不合适）。Sheet 只留给「边看主界面边改」的场景。

**硬约束**：builder 是 `Fn`，层重建会再跑一遍（`window_ext.rs:26-29`）→ 布局状态必须留在 `EditorPanel` / `ScratchpadView` 实体里，闭包只读 + 回调用 weak entity，**不能**在 builder 里建实体或存状态。

面板结构：

```
Sheet（右侧抽屉，宽 ~24rem，overlay(false) 便于边改边看）
├ 动作栏（Toolbar，置顶）
│  ├ 恢复默认
│  └ 设为默认（仅编辑器）
├ 主槽区
│  ├ 独立项行   ：图标 · 名称 · 眼睛 · ⋯（换区 / 往前 / 往后 / 移最前 / 移最后）
│  └ 组块
│     ├ 组头行  ：序号 · 项数 · 折叠 · 换区 · ⋯（往前 / 往后 / 移最前 / 移最后 / 与下一组合并）
│     └ 项行 ×M（缩进）：图标 · 名称 · 眼睛 · ⋯（往前 / 往后 / 移最前 / 移最后 / 自此另起一组）
└ 副槽区（同构，带区标题；空时显示一行说明）
```

**与用户原话的三处对齐说明**：

1. 「动作行放上方」→ 落实为置顶 `Toolbar`。
2. 「分组」→ **不作为动作栏按钮**：新模型下"分组"是"在某一项处另起一组"，动作必须挂在项上（项行的 ⋯ 菜单「自此另起一组」），放顶部无法表达"在哪切"。
3. 「分隔符」→ **按钮删除**：竖线不再可增删，由组边界自动画。

眼睛图标：可见 `Eye` / 隐藏 `EyeOff`（`assets::IconName` 已核实存在）。换区图标：`PanelLeft` / `PanelRight`，显示的是**点击后要去的那一侧**还是**当前所在侧**，实现时统一取「当前所在侧」（与工具栏实际位置一致，不玩反向）。

### 17.7 改动面与四刀

| 刀 | 内容 | 主要文件 | 规模估计 |
|---|---|---|---|
| 1 | 模型重写：`Node` / `Group` / 新 `ToolbarOp` / 编码 v2 / 迁移 / 动作实现 | `crates/toolbar-layout/src/lib.rs` | ~500 行，20+ 测试 |
| 2 | 面板 Sheet 化：`open_customize_sheet(config, …)` 取代 `customize_popover`，两级行模型，动作栏置顶 | `crates/toolbar-ui/src/lib.rs` | ~450 行 |
| 3 | 编辑器接线：工具栏本体 `DropdownButton` 化 + Sheet 打开点 + 动作落地 | `crates/editor/ui/src/chrome/toolbar*.rs`、`panel/view/toolbar_layout.rs` | 中 |
| 4 | 草稿箱接线：同上 | `crates/scratchpad/src/scratchpad_view/{chrome,actions}.rs` | 中 |

settings 键不变（`editor.toolbar_default` / `scratchpad.toolbar_layout`），但值格式从 v1 变 v2；旧值靠 17.4 的迁移读入，首次保存时写成 v2。

### 17.8 风险与对策

| 风险 | 对策 |
|---|---|
| `DropdownButton` 内部是 `DropdownMenu`，菜单实体缓存会让内容陈旧（刀 2 踩过的坑） | `dropdown_menu` 收的是 `Fn`，每次打开现算 `PopupMenu`，`checked` 从模型现读 |
| Sheet builder 每次重建，状态存进去就丢 | 状态一律留实体，builder 只读 + 发回调 |
| v2 / v1 双向测试不足导致布局丢失 | 迁移必须闭环：v1 串 → 解码 → 编码 v2 → 解码，三态等价 |
| 组内第一项隐藏后左半显示什么 | 顺延到第一个可见项；全隐则整组消失（17.5） |
| 门禁⑦ 文件规模（编辑器 `chrome/toolbar_right.rs` 544 行等 5 条红项非本主线） | 新代码一律拆文件，不再往 `toolbar_chrome.rs` 堆 |
---

## §18 落地结果（2026-12-09，四刀完成）

本节记录 §17 定稿的实际落地情况与落地过程中发现的偏差，**与 §17 冲突时以本节为准**。
§17 是"要做什么"，本节是"做成了什么 + 哪里变了口径"。

### 18.1 四刀状态

| 刀 | 范围 | 状态 |
| --- | --- | --- |
| 1 | `crates/toolbar-layout` 模型重写（组一等公民 / 编码 v2 / v1 迁移） | 完成，25 条单测 |
| 2 | `crates/toolbar-ui` 面板重写（Sheet + 两级行 + 11 变体 `ToolbarOp`） | 完成，6 条单测 |
| 3 | 编辑器接线（`ToolbarSection` / `DropdownButton` 本体 / 面板入口） | 完成 |
| 4 | 草稿箱接线（`apply_toolbar_op` / `customize_button` / 出厂两区两组） | 完成，67 条单测 |

全仓 `cargo check --workspace --all-targets` 零 error、零 warning；
`rds-toolbar-layout` 25 / `rds-toolbar-ui` 6 / `rds-editor-model` 79 / `rds-scratchpad` 67 / `rds-editor-ui`（全部 target）全绿；
`tools/editor-gates.ps1` ⓪–⑥ PASS，⑦ 仍为那 5 条历史红项（非本次引入）。

### 18.2 落地中发现并修掉的模型 bug：跨槽 `GroupId` 重号

**症状**：草稿箱「把排序/刷新搬回左区」之后，左区变空、右区变成两组。

**根因**：`decode_v2` / `decode_v1` 里，两个槽各调一次 `decode_nodes`，而组 id 计数器
是函数内的局部变量、每个槽都从 `0` 开始 —— 于是「主槽第 0 组」与「副槽第 0 组」撞号。
`flip_side` / `move_node` 都按 `GroupId` 定位节点，撞号后 `find_group` 命中先出现的那个，
搬走的是**主槽那组**。

**为什么编辑器没暴露**：编辑器是单区工具栏，副槽恒空，从来不会有两个槽各自编号。

**修法**：`next_id: &mut GroupId` 由调用方持有并跨两槽传递（`decode_v2` / `decode_v1` 各自
建一个，两个槽共用），`decode_nodes` / `decode_legacy_slots` 改成接受它。

**回归**：`group_ids_are_unique_across_both_slots` —— 解 `v2:{A,B,E,F};{C,D}`，断言两槽
组 id 不等、换区只搬副槽那组、两组的成员数都不变、换区后编码串为 `v2:{A,B,E,F}|{C,D}`。

### 18.3 口径变化：折叠只管面板，不动工具栏本体

§17 把 `collapsed` 保留在模型里（面板上可折，减少长列表噪声）。落地时明确了它**只影响面板**：

- 工具栏本体永远按 `group.visible_items()` 摆，不看 `collapsed`；
- 组内可见项 ≥2 → `DropdownButton`（左半首项、右半其余），1 项 → 普通按钮，0 项 → 整段不渲染；
- 因此"折起来"在工具栏上表现为"下拉消失"，那是负体验，不做。

对应测试：`collapsing_a_group_only_folds_the_panel_not_the_toolbar`（折叠后段内仍三格）、
`a_single_entry_group_has_nothing_to_fold`。

### 18.4 两处本体的形态差异（有意为之，不是遗漏）

| | 编辑器工具栏 | 草稿箱工具栏 |
| --- | --- | --- |
| 组在本体上的呈现 | `DropdownButton`（≥2 可见项） | 平铺（组成员各自一个按钮） |
| 组的作用 | 显示单位 + 换区/排序单位 | **仅**换区单位 |
| 出厂布局 | 九组（对照 §17.4） | 两组：主区 6 项、副区 2 项 |

草稿箱的按钮是文件操作（搜索/新建/导入/打开/排序/刷新），平铺一眼可见才是它该有的形态；
若按编辑器的 `DropdownButton` 规则，出厂"一组 6 项"会缩成 1 个按钮 + 下拉，与它一致以来的
外观差得太远。所以草稿箱保持平铺，组在那里只承担"换区不可拆"的语义。

**由此带的约束**：草稿箱的组是"跨区不可同组"的最小单位，出厂布局因此必须是
**两区各一组**，不能再用「一组 8 项 + 把后两项搬去副区」的写法（组搬不动单个成员）。
`factory_layout` 改为直接拼 `v2:{6 项};{2 项}` 再 `decode`。

### 18.5 下游改动的文件清单

- `crates/editor/ui/src/chrome/toolbar.rs`：`ToolbarSection{group,title,entries}`，删
  `tail_separator` / `folded` / `FOLD_MENU_FAMILY` / `group_foldable`。
- `crates/editor/ui/src/panel/view/toolbar_chrome.rs`：段渲染改 `DropdownButton`
  （`entries.len() >= 2` 且首项不是模板选择器）。
- `crates/editor/ui/src/chrome/toolbar_customize.rs`：整片重写，`build` 走
  `project_rows(layout, false, foldable_when_multiple)`。
- `crates/editor/ui/src/panel/mod.rs`：工具栏方法换新模型（8 个），删 separator 三方法。
- `crates/editor/ui/src/panel/view/toolbar_layout.rs`：`apply_toolbar_op(op, window, cx)`
  —— 新增 `Window` 参数（Sheet 的 builder 需要），11 变体 match 重排。
- `crates/scratchpad/src/scratchpad_view/actions.rs`：`apply_toolbar_op(op, window, cx)`
  同上；`Flip` 是真的（草稿箱有两区），`SaveAsDefault` 恒 `false`（没有全局默认）。
- `crates/scratchpad/src/scratchpad_view/chrome.rs`：入口改 `customize_button`、
  `foldable_when_multiple`、`group.visible_items()` 去参；删 `SP_TOOLBAR_CUSTOMIZE_MAX_HEIGHT`。
- `crates/scratchpad/src/scratchpad_view/scratchpad_toolbar.rs`：`factory_layout` 改两区两组的
  编码拼装。

### 18.6 旧测试口径的替换

| 旧断言 | 新断言 |
| --- | --- |
| `section.tail_separator`（4 处） | 删除 —— 竖线是渲染层相邻节点的自动装饰，不再是模型字段 |
| `section.folded`（3 处） | 删除 —— 折叠不下发到 `ToolbarSection`，改断言"折叠不改段内 entries" |
| `toggle_collapsed(item_id)` | `toggle_collapsed(group_id)`，用 `group_of_item(id)` 取 |
| `move_item(id, MoveDir::Left)` | `move_item(group, id, Step::Prev)` |
| `move_group(id, MoveDir::Right)` | `move_node(NodeRef::Group(group), Step::Next)` |
| `move_to(id, Side)` | `flip_side(NodeRef::Group(group))` —— 组是换区单位 |
| 草稿箱「右侧按钮恒显 `right_w > 0`」 | 「⋯ 入口恒显 `sp-more-trigger` 宽 > 0」—— 副区搬空后那槽宽度本就该是 0，但入口挂在工具栏自己的右槽上，必须仍可点 |

### 18.7 仍未收口的三条

1. **换区图标语义**：面板上画的是"当前所在侧"（`PanelLeft` = 现在在左区），点击即换到另一侧。
   §17 定的是这个，但用户尚未逐字确认"图标表示当前位置"这一读法。
2. **动作栏偏差**：面板顶部只有「恢复默认 / 设为默认」，"分组"下沉到项行 ⋯ 菜单的
   「自此另起一组」，"分隔符"按钮已删。这是 §17.6 提出的、用户以"开始处理"默认接受的口径。
3. **`panel_toolbar_chrome.rs` / `toolbar_right.rs` 两个测试文件**在并行会话的改动清单里，
   本次没有按新模型改写它们的旧口径 —— 目前编译与测试都过（它们断言的是元素 id 而非模型字段），
   但若并行会话那边继续动，冲突面在这里。

---

## §19 形态回退：面板由右侧 Sheet 抽屉改为贴「⋯」的 Popover（2026-12-09）

**与前两节冲突时以本节为准**：§17.6「面板：Popover → Sheet」与 §18.1 刀 2「Sheet + 两级行」描述的
右侧抽屉形态**已被推翻**，本节记录推翻的原因与当前真实形态。

### 19.1 用户裁决（原话）

> 「这两个 sheet 直接在按钮下方 简单弹窗即可，而不是靠近左侧，同时修改的还有 全局状态栏处分析引擎的设计，
> 区域不应该完全填充」「我们 sheet 大小 高低 应该是合理的」

即：面板要**贴着触发按钮**在它下方弹出，不要从窗口边缘滑出、不要撑满一列。

### 19.2 为什么 Sheet 做不到（组件事实，非判断）

| 事实 | 出处 |
| --- | --- |
| `Sheet` 只能贴窗口四边：`Placement::{Top,Right,Bottom,Left}` 分别渲染成 `top_0()` / `right_0()` / `bottom_0()` / `left_0()` | `vendor/gpui-component/src/sheet.rs:207-212` |
| 它没有 `anchor` / `offset`，也没有「贴某个元素出现」的入口 | 同上（`Sheet` 公开面只有 `title/footer/size/resizable/overlay/overlay_closable/on_close`） |
| 默认 `Placement::Right` + 350px，且渲染层自带 `flex_1 + overflow_y_scrollbar` 的满高滚动区 | `sheet.rs:236-244` |

「贴按钮下方」+「尺寸合理」两条，用 `Sheet` 无法同时满足 —— 不是参数没调对。

### 19.3 现在的真实形态

```
Popover::new(config.id("popover"))
    .anchor(Anchor::TopLeft)      // 工具栏贴窗口顶部：向下开、与按钮左沿对齐
    .overlay_closable(true)       // 点外部收起
    .trigger(trigger)             // Button（Popover::trigger 要求 T: Selectable）
    .content(|_state, _window, cx| panel_body(config, &rows, &icon, &on_op, cx))
```

- `customize_button(config, rows, icon, on_op)` 构造 `Button` 后转调
  `customize_popover(config, trigger, rows, icon, on_op)`（想换入口样式时直接调后者）。
- 面板主体抽成 `panel_body(config, &rows, &icon, &on_op, cx: &App)`：
  动作栏（`N 组 · M 项` + 恢复默认 + 设为默认）→ 分隔线 → `flex_1 min_h_0 overflow_y_scrollbar` 的列表；
  根节点 `w(rems(width_rems)).max_h(rems(max_height_rems))`。
- `CustomizeConfig` 重新引入 `max_height_rems`（Popover 必须自己封顶，组件不会给满高滚动区）：
  编辑器 `TOOLBAR_CUSTOMIZE_MAX_HEIGHT = 26.0`，草稿箱 `SP_TOOLBAR_CUSTOMIZE_MAX_HEIGHT = 24.0`。
- 开合交给组件记账（非受控）：工具栏面板没有互斥对象，不需要像状态栏那样由视图持有 `Option<Open>`。
- 删除了 `open_customize_sheet`；不再 import `WindowExt`。

### 19.4 与 §18 的关系

§18 的**模型层结论全部有效**（组一等公民、编码 v2、`GroupId` 跨槽唯一、`collapsed` 只管面板、
草稿箱两区平铺、`ToolbarOp` 11 变体）。被推翻的只有**承载容器**这一层：`Sheet` → `Popover`。
`apply_toolbar_op(op, window, cx)` 的 `Window` 参数仍然需要（动作里有需要 `window` 的分支），保留。

### 19.5 验证

- `cargo check -p rds-toolbar-ui -p rds-editor-ui -p rds-scratchpad --all-targets`（`-j 2`）通过、零 warning。
- `cargo test -p rds-toolbar-ui`：6 passed；编辑器工具栏四个 target：6 / 2 / 3 / 15 passed。
- 真机目视未做（按项目约定不擅自启动程序）。

**注**：`--all-targets` 一次并行编十几个 test binary 会在本机（空闲内存 ~5GB）触发
`memory allocation of 1048576 bytes failed`，随后出现一连串「can't find crate」假错 ——
判据是日志里的 `Finished`，不是退出码；重跑一律加 `-j 2`（或 `-j 1`）。

## 20. 修复记录：面板高度塌陷与触发容器被压缩（2026-12-11）

§19 把面板搬到 `Popover` 之后，列表区仍沿用 Sheet 时代的 `flex_1().min_h_0().overflow_y_scrollbar()`。
这在 `Popover` 下是错的：

| 问题 | 机制 |
|---|---|
| 列表高度塌成 0 | 面板根节点是 `max_h`（高度 auto）。auto 高度容器里 `flex_1`（`flex_basis: 0`）没有可分配的剩余空间，列表高度算成 0 —— 面板只剩动作栏。Sheet 时代没错，是因为 Sheet 自带满高。 |
| 「⋯」可能被挤没 | 原来手搓的触发按钮带 `flex_none()`；换成 `Popover` 外壳后这层没了，工具栏右端条目多时外壳会参与 flex 收缩。 |

**改法**

1. 列表区改 `.max_h(rems((config.max_height_rems - 4.0).max(8.0)))` + `overflow_y_scrollbar()`：
   扣掉动作栏、分隔线与两处 `gap_2`，高度随内容长、超线自己滚。
2. `customize_popover` 的 `Popover` 补 `.flex_none()`。

**同源改动**：状态栏「分析引擎」面板是同一个 bug 家族（主体 `flex_1` 塌陷 + 触发容器无 `flex_none`），
见 `status-bar-analysis-engine.md` §15。那处另有一条更致命的：实体槽位每帧重建导致面板永远空白。

**验证**：`cargo check -p rds-toolbar-ui -p rds-workbench`（零 error 零 warning）、
`cargo test -p rds-toolbar-ui`（6 passed）。真机目视未做（按项目约定不擅自启动程序）。

## 21. 「画法」三态与一条硬不变量（2026-12-14）

### 21.1 三态是什么

组除了"成员 / 可见性 / 折叠"之外多一个属性 `Group.render: GroupRender`，决定**这一组在工具栏本体上怎么画**：

| 形态 | 编码记号 | 本体渲染 |
| --- | --- | --- |
| `Split`（下拉组） | `{…}` | `DropdownButton`：左半 = 可见首项，右半 ▾ = 组内其余项 |
| `Flat`（平铺组） | `[…]` | 每个可见项各占一格 |
| `HeadOnly`（只显首项） | `!{…}` | 只画第一个可见项，其余不画 |

折叠（`collapsed`）与形态正交：前者只管面板里收不收拢，后者只管本体画法（§18.3 的口径不变）。
编码仍用 §17.4 的 `v3:` 前缀；`^`（折叠）挂在形态记号之前，互不干扰
（`crates/toolbar-layout/src/lib.rs` 的 `encode` / `decode_wire`）。

### 21.2 硬不变量：含"弹层入口"的组不能是下拉组

**症状**：把含「插入模板」的组在面板里切成「下拉组」后，点它**没有任何反应**。

**机制**：`editor.insert-template` 不是普通命令——它要打开一个 `Popover`（模板列表）。
唯一渲染该 `Popover` 的地方是 `panel/view/toolbar_chrome.rs::entry_slot`，而它只被
"单件 / 平铺 / 只显首项"三条分支调用；`Split` 分支只把项塞进 ▾ 的 `PopupMenuItem`。
点菜单项走到 `handle("edit.insert-template")` → `Route::View(InsertTemplate)` →
`set_template_picker_open(true, cx)`，但**本帧没有 Popover 消费这个字段**，于是点了没反应。
出厂第 3 组恰好是平铺，所以默认看不到；一旦切成下拉组即复现。

**修法（模型层，不在渲染层猜）**：

- `ToolbarItem::needs_own_slot()`（`crates/editor/model/src/toolbar.rs`，只认 `Template`）；
- `Group::holds_own_slot()`（`crates/toolbar-layout/src/lib.rs`）；
- `set_group_render` 前门拒绝：组含 must-own-slot 项时 `Split` 返回 `false`（状态不变）；
- `Layout::normalize_render()` 兜底：`split_group_after` / `merge_with_next` / `decode_wire` /
  `decode_v1` 之后各调一次，把"含控件项却是 Split"的组纠正为 `Flat`；
- 面板菜单相应把「下拉组」置灰，文案后缀「（含弹层入口，只能平铺）」——
  `PopupMenuItem` 没有 tooltip 槽位（vendor `menu/popup_menu.rs`），原因只能写进文案。

**为什么不改成"下拉组里也挂 Popover"**：`PopupMenuItem` 只带 `on_click`，没有"自定义子面板"的位置；
强行在菜单项上叠 `Popover` 等于自己实现一套菜单。三态本来就是用户要的"简单枚举"，加例外会让
"组形态"从属性退化成特判。

### 21.3 本轮顺带修的三处口径

| 项 | 原状 | 现状 |
| --- | --- | --- |
| 面板组名取自哪一项 | `group.items.first()`（**含隐藏项**） | `first_visible()`，回退组首。组首被藏时面板写 A、工具栏画 B 的口径分裂就此消除；与 `chrome/toolbar.rs::build` 的段标题（`entries[0].title`）对齐 |
| 「只显首项」组里被抑制的行 | 眼睛显示"可见"，工具栏却不画 | 文案后缀「（本组只显示首项）」+ 弱化色（`muted`），行仍可操作（改可见性 / 排序） |
| 模板格的判定 | `entry.id.as_str() == "editor.insert-template"`（裸命令串） | `toolbar::item_of(entry.id) == Some(ToolbarItemId::Template)`，命令改名时跟着 `command_of` 一起走 |

### 21.4 兼容取舍（必须知道的降级行为）

`v2:` 旧串（没有形态记号）解码时**按 `needs_own_slot` 重算形态**：含模板项的组一律读成 `Flat`。
于是"升级前显式把该组切成过 `Split`"的布局，在读入时会被**静默改回平铺**。
这是有意的：旧版本里那个组的下拉组本来就是死按钮，保留它没有收益。用户下一次改形态即写成 `v3:`。

### 21.5 未改的两条（既有设计，另行决策）

1. **布局不是即时落库**：工具栏布局在退出 / 切项目时由 `editor_gateway.rs::save_sessions` 统一写，
   改完形态马上崩溃会丢这次调整（非本次引入）。
2. **真机手点复验未做**：画法切换与 `HeadOnly` 抑制行只在 headless 模型层与窗口级用例里验证过，
   按项目约定不擅自启动程序。

### 21.6 验证

| 命令 | 结果 |
| --- | --- |
| `cargo test -p rds-toolbar-layout -p rds-toolbar-ui -j 1` | **31 / 7 passed**（本轮 +3：拒绝切下拉 / 并组回落平铺 / 坏串按平铺解码） |
| `cargo test -p rds-editor-ui -j 1 --test chrome --test panel_toolbar_chrome --test toolbar_panel --test host_events --test panel_toolbar_default` | **27 / 9 / 3 / 2 / 3 passed**（`panel_toolbar_chrome` +1：走 `apply_toolbar_op` 真实通道，断言回 `false` 且形态留平铺） |
| `cargo test -p rds-scratchpad -j 1` | **85 passed** |
| `cargo test -p rds-app -j 1 --lib` | **111 passed** |

零 warning。另：`group_ids_are_unique_across_both_slots` 的输入串由 `{A,B,E,F}` 改为 `[A,B,E,F]`
——该用例只查跨槽编号，不该让形态纠正掺进来。