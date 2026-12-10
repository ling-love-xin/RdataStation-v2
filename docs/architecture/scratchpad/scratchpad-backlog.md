# 草稿箱 · 缺口清单与设计判断（2026-11-28 建，2026-12-10 复核）

> **本文定位**：`crates/scratchpad` 的**未完成项台账** + **修复记录** + **设计取舍判断**。
> 与 [`scratchpad-architecture.md`](./scratchpad-architecture.md) §13 互指：§13 记「问题是什么、怎么修」，
> 本文记「还差多少、修没修、值不值得换设计」。
> **口径**：所有规模数字都是本机实测（命令见 §5），不引用旧文档的过时口径。
> **最近一次复核：2026-12-10**（刀45 替换两阶段 / 刀46 复制命名 / 刀47 文档对账 / 刀48–50 用例补齐 / 刀51 剪贴板双向互通 / 刀52 `chrome.rs` 按职责拆分 / 刀53 `store.rs` 拆成 `store/` 目录 / 刀54 `actions.rs` 拆成 8 个 `actions*.rs` / 刀55 `tests.rs` 拆成 `tests/` 8 个文件 / 刀56 弹窗渲染收 `&self` / 刀57 只读渲染边界 `ScratchpadChrome`，见 §9）。

## 1. 完成度结论

一句话（2026-12-11 复核）：**面板自身约 96%，跨模块闭环约 78%**；作为「可日常使用的草稿箱」已经成立，作为
「VSCode 级文件树」还差 2 项（跨根展开、多文件 Tab 边界）——替换预览已于刀45 补齐，
与资源管理器/其他应用的**文件剪贴板互通**已于刀51 补齐。

| 维度 | 完成度 | 判据（均可在代码里指到） |
| --- | --- | --- |
| 域逻辑与存储 | 95% | 路径防护（`resolve_path` 拒绝 `..` / 隐藏目录 / 越界）、递归复制（同目录 `_copy` / 跨目录保留原名）、回收站跨模块还原拒绝、引用重定位、`diff_with_content`、标签关联表，均有实现 + 测试（旧布局迁移已于 `f742418a` 删除，见 §2 P4-3） |
| 编辑器联动（Phase C） | 100%（模块侧） | 打开 / 脏点 / 冲突 Diff / 拖入插入 / 执行回执回填连接，全部经 `ScratchpadHost` 端口；本模块不认识编辑器类型 |
| 面板 UI | 94% | 工具栏（已统一到 `toolbar-layout` + `toolbar-ui`）/ 空态 / 搜索面板 / 引用（整块可折叠 + 目录级只读展开 + 手动刷新）/ 回收站 / 撤销栏 / 状态行齐备；组件标准化：裸 hex **0**、`rounded_full` **0**、`cursor_pointer` 仅 6 处（折叠头 + 树行的允许例外） |
| 剪贴板 | **100%（刀51 双向互通）** | 剪切 / 复制 / 粘贴三件套闭环（`ctrl-v` + 右键「粘贴」两入口）；**跨应用**：复制把绝对路径写进系统 `CF_HDROP`（资源管理器可直接粘贴），`ctrl-v` 在内部剪贴板为空时读 `CF_HDROP` 并复制进草稿箱（文件与目录都认，落点沿用选中目录）。应用内跨模块总线仍未做（§7 建议 6 的完整形态） |
| 导入 | 100% | 应用内 Dialog：路径输入 +「加入」+「浏览…」回填 + 清单 + 去重；与「添加外部引用」同形态；**目录也可导入**（递归复制内容，刀51 起拖入不再拒绝文件夹） |
| 搜索与替换 | **100%（刀45 补齐预览）** | 替换走「预览（零写盘、行级 diff）→ 确认（按指纹校验后写）」两阶段；预览后文件被外部改动则跳过并提示 |
| 自动化测试 | **98%** | **85 项** lib 测试全绿；「粘贴真落盘」整链（刀48）、「最窄侧栏容量天花板」（刀49）、「导入校验 + 入队 + 落盘」（刀50）、「复制投系统剪贴板 / 剪切不投 + 从系统剪贴板导入进选中目录」（刀51）已入库；系统剪贴板的 FFI 真机读写由 `shared` 的 `#[ignore]` 探针 + PowerShell `Get-Clipboard -Format FileDropList` 交叉复核。弹窗**可见性/点按**仍归 §8 手工验收（测试窗口无 `WindowState` 根实体，Dialog 渲染会 panic） |
| 文档 | **95%（刀47 对账）** | 六件套齐；本文件、模块 README、crate README 的测试数 / 迁移条目 / 缺口状态已与代码对齐 |

## 2. 缺口清单

| # | 级别 | 问题 | 证据（本轮实测） | 状态 |
| --- | --- | --- | --- | --- |
| P1 | 高（断链） | 剪贴板只有「剪切 / 复制」，**没有任何粘贴入口**：右键粘不进去、`ctrl-v` 不响应 → 功能只做了一半 | `paste_scratchpad_clipboard` 曾带 `#[allow(dead_code)]` 且零调用方；`commands.rs` 无粘贴动作；`app/main.rs` 无 `ctrl-v` 绑定 | **✅ 已修（本轮）** |
| P2-1 | 中 | 导入走系统原生 `prompt_for_paths`，引用走应用内 `Dialog` → 两个弹窗观感不成一套（用户「弹出窗口没实现」体感的来源） | `actions_dialogs.rs::pick_scratchpad_imports` 用 `cx.prompt_for_paths`；`chrome.rs::render_ref_dialog` 用 `Dialog` | **✅ 已修（本轮，用户拍板改应用内）** |
| P2-2 | 中 | **批量替换没有预览**：`replace_*` 直接原子写盘，用户在「搜索命中」和「写回」之间没有确认环节 | 曾无 `preview_diff` / `替换预览` 任何实现；`jobs::ReplaceAll` 是「匹配 → 写回 → 重搜」单程 | **✅ 已修（刀45，2026-12-10：`Job::ReplacePlan` 零写盘 → 预览窗 → `Job::ReplaceAll` 校验内容指纹后写）** |
| P2-3 | 中 | **复制固定加 `_copy`**：复制到另一个目录也改名（`notes` → `notes_copy`），与资源管理器 / VSCode 的「同目录才改名」不符 | `store::copy_entry` 第一次尝试即为 `{stem}_copy{ext}` | **✅ 已修（刀46，2026-12-10）** |
| P3-1 | 待拍板 | 外部引用目录**不能在树内展开**，只作「打开位置」入口；2026-12-08 起整块引用区已可折叠（`refs_expanded` + `Collapsible`），但没有目录级展开 | `external_refs` 只渲染一行；跨根路径树的读写策略未定义 | ⏳ 部分（折叠已做；目录级展开待拍板，架构 §13.3 K6） |
| P3-2 | 待拍板 | 多文件 Tab 与草稿箱的边界：Tab 体系属编辑器侧，脏点/冲突已接但「草稿是否该有自己的 Tab」未定 | `open_in_editor` 只保证「同路径激活」 | ❌ 待拍板（K7） |
| P3-3 | 低 | 冲突改真模态（现为「冲突条 + 中央 Diff 面板」，内容等价、交互不是模态） | `render_scratchpad_diff_pane` | ❌ 待拍板（K8 相邻） |
| P4-1 | 工程债 | 巨型文件：原 `store.rs` **3188** / `actions.rs` **2338** / `tests.rs` **1681**；渲染分支与状态变更混在同一个 `impl` 里 | §5 实测（2026-12-10） | **🟢 已收口（刀52–刀57）**：`chrome.rs` 2743 → 6 个文件（装配 579 / 头 571 / 搜索 549 / 弹窗 519 / 引用回收站 360 / 树 226）；`store.rs` 3188 → `store/` 11 个文件（最大 `store/tests.rs` 946）；`actions.rs` 2338 → 8 个 `actions*.rs`（最大 677）；`tests.rs` 1681 → `tests/` 9 个文件（最大 `tests/toolbar.rs` 407）。**根因也已处理**：刀56 弹窗渲染收 `&self`、刀57 引入 `ScratchpadChrome` 只读边界（`&mut self` 在 render 期不可达），并加 `tests/boundary.rs` 守卫 |
| P4-2 | 工程债 | 工具栏「显示不全」：**2026-12-10 实测后降级为「零余量容量上限」**，不是缺口 | `chrome.rs` 两槽平铺；实测最窄档（256px）出厂 6+2 与「8 个全塞左槽」都放得下（左槽 `12..156` / `12..204`，`⋯` `220..244`，右缘 ≤244 < 244 上限），200px 才叠压（左缘 156 > 右组左缘 112），而 200px 低于 `LEFT_DOCK_MIN`（16rem），侧栏拖不到 | **✅ 已澄清（刀49）**：不加折叠、只钉天花板——`toolbar_fits_the_narrowest_dock_width_even_with_all_buttons_on_one_side` 守住；再加第 9 枚按钮或往左槽加文字前必须先抬 `LEFT_DOCK_MIN` |
| P4-3 | 文档滞后 | 测试基线三处不同步（`docs/.../README.md` §1「52 项」、§5「56 项」、实测 70）、`README.md` 仍列「旧布局一次性迁移」（代码 `f742418a` 已删）、`jobs.rs` 注释仍写「含旧布局迁移」 | 刀47 对账 | **✅ 已修（刀47，2026-12-10）** |

## 3. 本轮修复明细（P1 + P2-1）

### 3.1 粘贴入口（P1）

| 改动 | 文件 | 说明 |
| --- | --- | --- |
| 新增动作 `ScratchpadPaste` | `scratchpad/src/commands.rs` | 与 `ScratchpadNewFile` 同组；`workbench/src/commands.rs` 重导 |
| 绑定 `ctrl-v`（context `scratchpad`） | `app/src/main.rs` | 只在本面板内生效，不抢编辑器/输入框的粘贴 |
| `.on_action(ScratchpadPaste)` | `scratchpad_view/chrome.rs` | 面板根元素上接住动作 |
| 右键「粘贴」 | `scratchpad_view/rows.rs` | **剪贴板为空时不出现**（不放「点了没反应」的入口）；落点 = 本行 |
| 落点语义 | `scratchpad_view.rs::scratchpad_paste_target_of` | 文件夹 → 自身；文件 → **父目录**（VSCode 同级语义）；根级文件 → 模块根 |
| 落点取数 | `actions_clipboard.rs::scratchpad_paste_target` | 唯一选中项 → 绝对路径 → `relative_path_of` → 相对路径（`jobs::Paste.target` 口径） |
| 源路径换算 | `actions_clipboard.rs::paste_scratchpad_clipboard` | 剪贴板存绝对路径，入队前统一转相对（不依赖 `Path::join` 遇绝对路径替换前缀的隐式行为）；一个都转不出时提示「已不在模块内」 |
| 剪切的一次性 | `actions_clipboard.rs::paste_scratchpad_clipboard` | 剪切搬运成功后清空剪贴板，避免二次粘贴引用已不存在的源 |
| 编辑态早退 | 同上 | `edit.is_some()` 直接 return：内联重命名的 `ctrl-v` 归输入框文本粘贴 |
| 移除 `#[allow(dead_code)]` | 方法 + `primitives.rs::ScratchpadClipboard` | 字段与模式从此都是读写字段 |

**未拍板项（如实标注）**：用户只拍了「导入改应用内」，没有明确「选中文件时粘到父目录」。
本次按 VSCode 同级语义实施；若不认可，只改 `scratchpad_paste_target_of` 的文件分支
（返回 `String::new()` 即退回「粘到模块根」），其余不动。

### 3.2 导入改应用内 Dialog（P2-1）

| 改动 | 文件 | 说明 |
| --- | --- | --- |
| 状态 | `scratchpad_view.rs` | `import_dialog_open` / `import_paths: Vec<String>` / `import_path_input` |
| 输入框懒创建 | `actions.rs::ensure_scratchpad_inputs` | 占位「文件或目录路径（多个用换行 / 分号分隔）」 |
| 打开 | `actions_dialogs.rs::pick_scratchpad_imports` | **方法名不变**（工具栏「⬇」与空态「导入」两个调用点零改动），内部改为清空 + 开弹窗 + 聚焦 |
| 浏览 | `actions_dialogs.rs::browse_scratchpad_imports` | 系统选择器**只回填清单**，不再直接导入 |
| 加入 / 移除 | `add_scratchpad_import_paths` / `remove_scratchpad_import_path` | 换行与分号分隔；去重（大小写不敏感）；移除按路径文本（不用下标，避免删前一项后漂移） |
| 确认 | `confirm_scratchpad_imports` | 合并输入 → 过滤不存在的路径（提示跳过条数）→ 入队后台复制 → 关窗；一个有效路径都没有时提示并保持打开 |
| 渲染 | `chrome.rs::render_import_dialog` | `Dialog` + `Input` + 两个 `Button` + 清单行（路径 + ✕）；挂载点在 `ref_dialog_el` 之前 |
| 文案 | 同文件 | 空清单给一句指路：粘贴路径后点「加入」，或点「浏览…」 |

## 4. 未完成项（不在本轮范围）

| # | 事项 | 为什么现在不做 / 已做到哪 | 建议 |
| --- | --- | --- | --- |
| ~~W1~~ | ~~批量替换的 Diff 预览（P2-2）~~ | **✅ 已修（刀45，2026-12-10）**：`Job::ReplacePlan`（零写盘 + 行级 hunk + 内容指纹）→ 预览 Dialog → `Job::ReplaceAll { stamps }`（逐文件指纹校验，改动则跳过并统计） | 见 §7 建议 3 的「已落地形态」 |
| ~~W2~~ | ~~粘贴真落盘 / 导入弹窗交互的**窗口级**测试~~ | **✅ 已补（刀48 + 刀50，2026-12-10）**：`paste_lands_on_disk_beside_selection_and_at_root` 走完「剪贴板绝对路径 → 相对换算 → 落点 → 真后台线程 → `drain_ops` → 回填 → 磁盘断言」；`import_dialog_copies_into_module_root_and_rejects_missing_paths` 覆盖「路径不存在 → 返回 false + 提示」与「有效路径 → 复制进模块根 + 通知 + 关窗」 | **余**：弹窗的**可见性与点按**仍只能手工验收——Dialog 的 `render` 需要 `WindowState` 根实体，测试窗口没有（实测 panic 在 `gpui_component::root::WindowState::read`），补它要先给测试窗装 `Root` |
| ~~W3~~ | ~~引用目录跨根展开（P3-1）~~ | **✅ 已落地（刀58 + 刀59，2026-12-10 / 12-11）**：引用行首加展开槽，目录引用点开即一层只读目录树，可逐层下钻；**只读**（下钻 + 用系统默认程序打开文件，不可拖 / 改名 / 删除，也不进草稿树选中体系）、**懒加载**（点开才读，一次一层，不递归预读——引用可能是盘符根）、一层上限 200 项（超出说「仅显示前 200 项」）、排序归数据层（目录在前、同类按小写名）、读盘走后台 `Job::LoadRefDir`，失败只留节点（行内「无法读取」+「重试」）不写全局错误 | 余：目录内容在应用外变化时需要点行内「刷新」（**刀59 已做**：清该分支缓存（含下钻子孙）→ 展开态重读一层，收起态只清缓存、不读盘）；无自动重扫（外部目录不归模块 watcher 管，自动轮询会把盘符根拖成高频 I/O） |
| ~~W4~~ | ~~工具栏「显示不全」（P4-2）~~ | **✅ 已澄清（刀49，2026-12-10 实测）**：受支持的最窄侧栏（`LEFT_DOCK_MIN` = 16rem = 256px）下，出厂 6+2 与「8 个全塞左槽」都恰好放得下，余量 **0px**；只有 200px（低于下限、拖不到）才叠压（左组 12..156 撞右组 112..160）。**结论**：不引入折叠，改为把「零余量天花板」钉成回归用例（`toolbar_fits_the_narrowest_dock_width_even_with_all_buttons_on_one_side`） | 若将来加第 9 枚按钮 / 往左槽塞文字或下拉：先抬 `LEFT_DOCK_MIN`，再跑该用例 |
| ~~W5~~ | ~~巨型文件拆分（P4-1）~~ | **✅ 已全部拆完（刀52–刀55，2026-12-10）**：刀52 `chrome.rs` 2743 → 六个文件（579/575/553/517/364/226）；刀53 `store.rs` 3188 → `store/` 十一个文件（最大 `store/tests.rs` 946）；刀54 `actions.rs` 2338 → 八个 `actions*.rs`（最大 677）；刀55 `tests.rs` 1681 → `tests/` 八个文件（最大 `tests/toolbar.rs` 407）。四刀均以逐行多重集比对证明零逻辑变化（1376 / 1734 / 2410 三条口径全 0/0），`src` 已无 1000 行以上文件（最大 `jobs.rs` 1369） | 结构分层（渲染与状态真正分家）见 §7 建议 4，属后续独立议题，不在 W5 范围 |
| ~~W6~~ | ~~复制固定加 `_copy` 后缀，跨目录也加~~ | **✅ 已修（刀46，2026-12-10）**：`copy_entry` 先判目标目录是否等于源所在目录；同目录 `name_copy` → `name_copy_1`，跨目录先按原名、撞名才 `_copy`。粘贴（`Paste` → `copy_entry`）语义随之修正 | 用例：跨目录保留原名 / 跨目录撞名加 `_copy` / 同目录必加 `_copy` 三条 |
| ~~W7~~ | ~~**剪贴板状态锁在草稿箱模块内**，跨模块搬运没有通道~~ | **✅ 已修（刀51，2026-12-10）**：新模块 `shared::file_clipboard`（Windows `CF_HDROP` 读写，`windows-sys` FFI）+ `ScratchpadHost::{copy_files_to_system_clipboard, system_clipboard_files}` 两个带默认实现的端口方法。**复制**把绝对路径写进系统剪贴板（资源管理器可粘贴），**剪切**不写（避免二次搬运）；内部剪贴板为空时 `ctrl-v` 读系统剪贴板并**复制**导入（文件 + 目录，落点沿用选中目录）。**余**：应用内跨模块总线（`FileOpsBus`，含归档 ↔ 草稿）仍是 §7 建议 6 的完整形态，未做 | 若之后做总线：把 `ProviderId::System` 作为其中一个源，这两个端口方法退化为总线的一个后端 |
| ~~W8~~ | ~~文件元数据两套 sidecar 口径，书签不随归档往返~~ | **✅ 已修（2026-12-08 / 12-09）**：书签落点收敛到集中 sidecar（`82676885`）+ `MetaPort` 端口（`crates/app/src/editor_ports/meta.rs`，草稿文件便携层 = `.RSmeta/scratchpad/meta/`，本机层 = `.RSmeta/doc-meta/`），归档采集（`archive.rs::source_meta_path`）与取回读写同一路径。**余**：端到端用例仍只到 service 层（`t132`） | 补一条「书签 → 归档 → 取回 → 编辑器可见」全链用例 |

## 5. 实测与验证

命令（仓库根，2026-12-11 复核）：

```powershell
cargo test  -p rds-scratchpad -j 2                    # 85 passed; 0 failed; 0 warning（刀59 后）
cargo test  -p rds-shared -j 2                        # 100 passed + 8（另有 1 ignored = 真机剪贴板探针）
cargo clippy -p rds-scratchpad -p rds-shared --all-targets -j 2   # exit 0，warning/error 计数 0
cargo check -p rds-workbench -p rds-app -j 2          # exit 0（刀45–51 改的是 crate 内契约 + 端口默认实现，下游无破坏）
```

真机剪贴板（刀51，会覆盖当前剪贴板，故为 `#[ignore]` 手动探针）：

```powershell
cargo test -p rds-shared --lib file_clipboard -- --ignored      # 写 → 读回，进程内一致
Get-Clipboard -Format FileDropList                              # Shell 侧交叉复核：应看到同一批路径
```

规模（`python` 逐文件计数物理行数，含空行与注释，2026-12-11 刀59 后实测；单测形态按属性实测 = 22 tokio + 21 gpui + 42 普通 = 85）：

| 文件 | 行数 |
| --- | ---: |
| `jobs.rs` | 1469 |
| `scratchpad_view/rows.rs` | 1060 |
| `store/tests.rs` | 946 |
| `scratchpad_view/primitives.rs` | 871 |
| `scratchpad_view/actions.rs` | 726 |
| `scratchpad_view/chrome.rs` | 620 |
| `store/entries.rs` | 610 |
| `scratchpad_view.rs` | 603 |
| `scratchpad_view/chrome_refs_trash.rs` | 587 |
| `scratchpad_view/chrome_header.rs` | 571 |
| `scratchpad_view/chrome_search.rs` | 549 |
| `scratchpad_view/chrome_dialogs.rs` | 519 |
| `models.rs` | 457 |
| `scratchpad_view/tests/toolbar.rs` | 407 |
| `store/replace.rs` | 390 |
| `scratchpad_view/tests/refs.rs` | 387 |
| `scratchpad_view/scratchpad_toolbar.rs` | 382 |
| `scratchpad_view/tests/ops.rs` | 350 |
| `store/tree.rs` | 340 |
| `scratchpad_view/actions_tags_refs.rs` | 330 |
| `scratchpad_view/tests/pure.rs` | 320 |
| `scratchpad_view/actions_edit.rs` | 309 |
| `scratchpad_view/search.rs` | 282 |
| `store/refs.rs` | 275 |
| `scratchpad_view/actions_search.rs` | 259 |
| `scratchpad_view/tests/search.rs` | 247 |
| `scratchpad_view/actions_dialogs.rs` | 240 |
| `scratchpad_view/actions_nav.rs` | 228 |
| `scratchpad_view/chrome_tree.rs` | 226 |
| `scratchpad_view/actions_conflict.rs` | 222 |
| `store/path_ops.rs` | 191 |
| `host.rs` | 187 |
| `scratchpad_view/tests/support.rs` | 180 |
| `scratchpad_view/actions_clipboard.rs` | 172 |
| `watch.rs` | 139 |
| `scratchpad_view/tests/panel.rs` | 133 |
| `store/mod.rs` | 133 |
| `store/tags.rs` | 127 |
| `store/meta.rs` | 117 |
| `scratchpad_view/tests/tree.rs` | 100 |
| `scratchpad_view/tests/boundary.rs` | 92 |
| `store/config.rs` | 86 |
| `store/trash.rs` | 70 |
| `lib.rs` | 53 |
| `scratchpad_view/dnd.rs` | 28 |
| `commands.rs` | 23 |
| `scratchpad_view/tests/mod.rs` | 18 |
| **合计（47 个文件）** | **16631** |

配套：`crates/shared/src/file_clipboard.rs` **297 行**（`CF_HDROP` 载荷编解码 + Windows FFI + 5 项单测 + 1 项真机探针），不计入草稿箱规模。
刀52 把原 `chrome.rs`（2743 行）按职责切成 6 个文件，模块头开销 +76 行，逻辑行零变化
（拆分后做了「逐行多重集比对」：允许的差异只有 `pub(super)`、import、模块文档、重复常量删除）。
刀53 把原 `store.rs`（3188 行）切成 `store/` 目录 11 个文件，模块头开销 +97 行，逻辑行同样零变化
（同法比对：2410 条逻辑行，两侧差额 0/0）。
刀54 把原 `actions.rs`（2338 行）切成 8 个 `actions*.rs`（最大 677 行），模块头开销 +5 行，逻辑行同样零变化
（同法比对：1734 条逻辑行，两侧差额 0/0）。
刀55 把原 `scratchpad_view/tests.rs`（1681 行，W5 最后一块）切成 `tests/` 目录 8 个文件：
`mod.rs` 16 / `support.rs` 180 / `pure.rs` 320 / `panel.rs` 133 / `search.rs` 247 / `toolbar.rs` 407 / `tree.rs` 100 / `ops.rs` 350，
最大文件降到 **407 行**，模块头与文件级文档开销 +72 行，逻辑行零变化（同法比对：1376 条逻辑行，两侧差额 0/0）。
刀57 又在同目录加 `boundary.rs` 92 行（三条边界守卫），`tests/` 现为 **9 个文件**（`mod.rs` 18）；
刀58 再加 `refs.rs`（引用目录浏览五条用例，刀59 后 387 行），`tests/` 现为 **10 个文件**。
至此 W5 四项（`chrome.rs` / `store.rs` / `actions.rs` / `tests.rs`）全部拆完，草稿箱 src 无 1000 行以上文件（最大 `jobs.rs` 1469）。

规模对比基线（2026-11-28，**非空行**口径 `Measure-Object -Line`，与上表物理行数是两套口径，勿混用）：合计 12769 行、56 项测试；
今日物理行数 **16631**、测试 **85** 项（`python` 逐文件计数、47 文件；演进：刀53 后 15524；刀54 后 15536；刀55 后 15608；
刀56 后 15598、刀57 后 15740、刀58 后 16464、**刀59 后 16631**）。
增量来自刀42–刀59 的功能落地与用例
（导入 Dialog / 剪贴板粘贴 / 替换两阶段 / 书签管理面 / 工具栏统一 / 粘贴整链 / 容量天花板 / 导入链 /
系统文件剪贴板互通），不是重构膨胀。

规范残留（2026-12-10 抽样）：裸 hex **0** 处；`rounded_full` **0** 处；`cursor_pointer` 6 处
（折叠头 2 + 树行 4，属允许例外）。

**未做的验证（如实说明）**：仍没有真机点按验收。用户已明令禁止虚拟桌面截图通道，
自绘透明标题栏窗口只能用 PrintWindow 或用户截图佐证；§8 的手动验收清单需要一次真点击。

## 6. 文档同步动作

- 2026-11-28（首建）：本文；`scratchpad-architecture.md` §13.5；`docs/.../README.md` §5/§6/§7；
  `crates/scratchpad/README.md` 能力表；`scratchpad-dev-plan.md` 补 B1–B4（`ea270f37`）与本轮（三十二次）。
- 2026-12-10（刀47 对账）：本文 §1/§2/§4/§5/§7/§8/§9；`docs/.../README.md` 删「旧布局一次性迁移」、
  测试数 52/56 → 70、§7 下一步勾掉替换预览与复制命名；`crates/scratchpad/README.md` 能力表补
  「替换先预览」「跨目录复制保留原名」；`scratchpad-dev-plan.md` 补 11-29～12-10 记录；
  `jobs.rs` 删「含旧布局迁移」过期注释。

## 7. 更优设计方案（如果由我重做）

按「收益 / 代价」排序，不是许愿清单。

### 建议 1：把「粘贴落点」从选择集里解耦出来（收益高，代价小）

现状用 `selected`（多选集合）推断落点：多选时只能落到模块根，且「右键某行 → 粘贴」还得
先把选择集改成那一行（副作用式改写 UI 状态）。更干净的做法是引入**锚点**：

- `paste_anchor: Option<String>`：右键点的行、或最后一次单击的行；
- `ctrl-v` 的落点 = 锚点 → 若无锚点 → 唯一选中项 → 否则模块根；
- 粘贴**不改** `selected`，选择集只表达「选了什么」，不兼职「粘到哪」。

收益：多选场景可支持「选中 3 个 → 右键某文件夹 → 粘进去」；`selected` 不再被事件路径偷偷改写。
代价：多一个状态字段与两处取数逻辑（约 30 行）。

### 建议 2：导入的主通道应该是「拖入」，弹窗只服务「路径字符串」（收益中，代价中）

现在弹窗里还留一个「浏览…」调系统框 —— 形态统一了一半，因为系统框本身不可能被应用内替代
（多选、网络位置、最近访问都在 OS 侧）。更合理的分工：

- **拖入面板**（`ExternalPaths` 已有）= 推荐主通道，文案直接引导；
- **应用内 Dialog** = 只处理「我手上有一串路径」（从日志、文档、聊天里复制来的），
  这正是应用内弹窗不可替代的价值；
- 「浏览…」保留但降为次要按钮（`ghost`），不与「加入」抢视觉。

收益：两条通道各自回答一个真问题，不再互相扮演对方。
代价：文案与按钮层级调整；不需要新代码。

### 建议 3：替换预览做成两阶段任务，而不是 UI 提示（收益高，代价中高）— **✅ 已落地（刀45）**

`ReplaceAll` 原来是「匹配 → 写回 → 重搜」单程，中间没有用户确认点。目标形态：

1. `PlanReplace { query, replacement, include, exclude }` → 返回
   `{ plan_id, hits, 每文件 diff 摘要, 涉及文件数 }`，**零写盘**；
2. 中央 Diff 面板展示计划（复用现有 `DiffLineKind` 渲染）；
3. `ApplyReplace { plan_id, 文件 mtime+size 指纹 }` → 写盘前逐个校验指纹，
   不一致就整批拒绝并提示「文件已被外部修改，请重新生成预览」。

**实际实现与设想的差异（据实记录）**：

| 设想 | 落地形态 | 原因 |
| --- | --- | --- |
| `plan_id` + 生命周期管理 | **不用 id**：`ReplaceReview { request, plan }` 挂在视图状态上，回填时用 `review.request == 回传 request` 判过期；关窗 / 换项目即失效 | 计划只服务一次确认，发 id 反而要额外维护失效表 |
| 中央 Diff 面板 | Dialog 内列表：每文件最多 8 段 hunk（`REPLACE_PLAN_HUNKS_PER_FILE`）、最多 200 文件（`REPLACE_PLAN_MAX_FILES`），超出标 `truncated` | 替换确认是「一次性决策」，弹窗比切中央区更省注意力；上限防超大工程卡渲染 |
| `mtime + size` 指纹 | **内容指纹（FNV-1a 64）**：`plan_replace_in_file` 算、`replace_in_file_if_unchanged` 复核 | mtime 会被 touch / 同步工具误伤；预览时本来已读过内容，多算一遍 hash 代价可接受 |
| 不一致时「整批拒绝」 | **逐文件跳过**：`skipped` 计数回传，提示「N 个文件因预览后被改动而跳过」，其余照写 | 整批拒绝在「只改了一个文件」时太粗暴；跳过同样保证不改用户没看过的内容 |
| 执行阶段重新搜索 | **不重搜**，只认预览给出的文件清单 + 指纹 | 重搜会把预览后新增的命中一起改掉，违背「所见即所改」 |

### 建议 4：巨型文件的根因是「渲染与状态混在一个 impl」，拆文件解决不了（收益中，代价中）— **已落地（刀56 + 刀57）**

> **现状注（2026-12-10，刀57 后）**：W5 的「按行数切文件」由刀52–刀55 做完后，本节说的根因（`render_*` 与状态变更共用一个 `impl ScratchpadView`）已由刀56 + 刀57 处理：
> `render_*` 全部搬进 `ScratchpadChrome<'a>`（只持 `&ScratchpadView`），视图侧只留一个 `render_scratchpad(&mut self)` 入口壳
> 承担两件 render 期副作用（首帧触发加载、懒建输入框），然后委派 `render_body`。**「render 期改状态」现在是编译错误**，
> 不再靠评审纪律；`tests/boundary.rs` 把这条边界钉成三条可回归断言。
>
> 与下面原始设想的两处有意偏离（更省、可回退）：
> 1. 入参不是 `&ScratchpadState + &dyn Host + 回调束`，而是直接 `Deref` 到 `ScratchpadView` —— 因为现有 `render_*` 已经全是
>    `&self + &mut Context<Self>`，字段访问自动解引用后**方法体零改写**；反过来先拆 `&ScratchpadState` 会把 `cx.listener`
>    的 `this` 类型一起搅动，收益不增加、改动面翻倍。
> 2. 没有引入「回调束 / 渲染快照」这层中间物：事件路径已经是 `cx.listener` + `Entity`，再包一层只是多一层样板。
>
> 仍开放（都不阻塞，按需再做）：见文末「仍未拍板」第 6 条——是否要把 `Deref` 进一步收紧成显式字段快照，用于规避
> 「渲染里 `borrow_mut()` 运行时 panic」这另一半风险（当前靠评审 + 用例守，编译器只管住 `&mut self`）。

`chrome.rs` 2688 行里绝大部分是 `render_*` 分支（工具栏 / 搜索 / 引用 / 回收站 / 撤销 / 状态行），
它们只读状态、只吐元素，却和「状态变更方法」共用一个 `impl ScratchpadView`。更优的切法是
**按职责切类型**，而不是按行数切文件：

- `ScratchpadState`（`RefCell` 里的纯数据，已有）；
- `ScratchpadChrome<'a>`：纯渲染结构，无 `&mut self`（刀57 实现为 `{ view: &'a ScratchpadView }` + `Deref`，见上方现状注）；
- `ScratchpadView`：只留状态变更 + 动作派发（`actions*.rs` 那一族）。

收益：渲染函数无法偷偷改状态（编译期保证「render 纯读」），巨型 `impl` 自然消失。
代价：回调束的样板代码；一次性迁移风险（需要逐块搬迁 + 渲染快照测试兜底）。

### 建议 5：把「测试数 / 行数」从文档里挪到可生成的表（收益低，代价低）

现在文档里写「52 项」/「56 项」而实测已到 70 —— 不是谁写错了，而是**手写数字必然滞后**
（2026-12-10 已对账一次，但下一次改动还会滞后）。
可以在 `tools/` 放一个 10 行的脚本（`cargo test -- --list` + 行数统计）生成一张表，
文档只引用「见 `docs/.../metrics.md`（由脚本生成）」。单人项目不必上 CI，手动跑一次即可。

### 建议 6：剪贴板不该是模块字段，而应是应用级「文件操作总线」（收益高，代价高）— **部分落地（刀51）**

现状：`ScratchpadClipboard { paths: Vec<PathBuf>, cut: bool }` 是 `ScratchpadView` 的字段，
复制 / 剪切 / 粘贴三个动作也都在 scratchpad 内部闭环。后果有两个：

- **跨模块搬运无通道**：归档、项目文件、草稿箱各自有自己的剪贴板语义，用户想把归档里的文件
  挪进草稿箱，只能绕系统文件管理器（离开应用再做一次，丢失「草稿」这层归属转换）；
- **一次性剪切是各模块自己实现的约定**：本轮靠在粘贴成功后手动 `view.clipboard = None`，
  下一个模块大概率会漏掉这一行。

更优形态：workbench 层放一个 `FileOpsBus`（或独立 `file_ops` crate）：

| 概念 | 形态 |
| --- | --- |
| 源 | `Vec<FileRef>`，`FileRef { provider: ProviderId, key: String }`（`key` 由提供方解释：草稿用模块内相对路径、归档用资产 id） |
| 操作 | `Copy` / `Cut` / `Move` + `generation: u64`（一次性剪切靠 generation 失效，不靠各模块自觉清空） |
| 目标 | `DropTarget { provider, dir_key }` |
| 提供方 | `trait FileOpsProvider { copy_in / move_in / copy_out / move_out / exists }`，草稿箱、项目文件、归档各实现一份 |

收益：跨模块拖拽与粘贴天然成立（`ExternalPaths` 拖入只是 `ProviderId::System` 的一种源）；
「剪切只能生效一次」「跨提供方移动要复制 + 删除」变成总线里的单点规则，不再每个模块各写一遍。

代价：接口收敛 + 三个提供方适配，约 300–400 行；建议先做**只含草稿箱 ↔ 项目文件**的最小总线
（两个提供方、只支持 `Copy` / `Move`），验证语义后再接归档。

**已落地形态（刀51，据实记录）**：没有上总线，而是把「跨出应用」这一段先接通，代价小一个数量级：

| 设想 | 落地形态 | 原因 |
| --- | --- | --- |
| `FileOpsBus` + `FileOpsProvider` trait | 只加 `ScratchpadHost::{copy_files_to_system_clipboard, system_clipboard_files}` 两个**带默认实现**的端口方法 | 端口默认实现就能让「测试宿主零改动」，也不新增 crate；总线要三个提供方才有价值，现在只有一个 |
| 应用内多提供方搬运 | **系统剪贴板**当中间层：复制 → `CF_HDROP`（资源管理器可粘）→ 回粘即导入 | 用户本来就用资源管理器搬文件；先把这条真实路径打通，比先造总线更快见效 |
| 剪切靠 `generation` 失效 | 剪切仍只在应用内生效且粘贴成功后清空；系统剪贴板只写「复制」 | 外部 paste 若带 move 语义，会二次搬运/删源，属破坏性动作 |
| 跨提供方移动 = 复制 + 删除 | 外部 → 草稿**只复制不删源**（导入语义），删源留给用户自己决定 | 一次 `ctrl-v` 顺手删掉外部文件不可接受 |
| 目录支持 | 外部目录递归复制内容进来（复用 `copy_dir_contents` 的隐藏项过滤，不搬 `.git`） | 资源管理器复制目录是常态，只支持文件等于一半 |

### 建议 7：元数据落点应由「文件归属提供方」决定，而不是两套路径各写各的（收益高，代价中）

现状是两条互不相认的 sidecar 口径：

| 数据 | 落点 | 生产者 | 读取方 |
| --- | --- | --- | --- |
| 编辑器书签 | 同目录 `.{name}.meta.json` | `editor::sync_bookmarks`（整份 `FileMeta::default()` 覆盖写） | 编辑器 `load_bookmarks`、草稿箱 `scan_bookmarks` |
| 草稿连接元信息 | `.RSmeta/scratchpad/meta/{rel}/{name}.meta.json` | `scratchpad::write_file_meta`（read-modify-write） | 草稿箱打开草稿时预选连接 |
| 归档采集 | 草稿源只读集中、本地文件源只读同目录 | `analytics_resource::source_meta_path` | — |
| 取回恢复 | 只写集中 | `archive::run_checkout` | 编辑器不读集中 → **书签丢失** |

更优形态：引入 `MetaLocation` 端口（与 `editor_files` 的「默认目录提供者」同一思路）——
打开一个文件时问它的归属提供方「这份文件的 sidecar 在哪」，编辑器、草稿箱、归档三方
都走这一个答案。收益：`FileMeta` 真正成为「一份文件的元数据」而不是「两个落点的同名结构」；
归档/取回的书签往返、跨模块移动元数据跟随都自然成立。代价：编辑器要能问端口（现已通过
`attach` 注入宿主能力，通道是现成的）；端到端测试要覆盖「书签 → 归档 → 取回 → 编辑器可见」，
而现有 `t132` 只断言了 service 层返回值。

顺带两件事（低成本、先做无妨）：

1. `editor::sync_bookmarks` 改成 read-modify-write（现在整份覆盖，若同目录 sidecar 出现
   `last_connection`/`extra` 字段会被抹掉）；
2. `FileMeta` 的 `execution` / `view` 目前**无任何生产者**，要么接上，要么在文档里标成预留，
   不要让读者以为折叠/字号已经持久化。

## 8. 手动验收清单（需要一次真点击）

前置：`Start-Process target\debug\rds-app.exe -WorkingDirectory 'D:\RdataStation\RDS\RdataStation-v2'`，
打开示例项目，侧栏进「草稿」。

1. **导入弹窗**：点工具栏「⬇」→ 出现应用内 Dialog（标题「导入外部文件」），**不再直接弹系统框**。
2. **浏览回填**：点「浏览…」→ 系统框选 2 个文件 → 回来后清单出现 2 行（弹窗不关）。
3. **手动加入**：在输入框粘一个路径（`;` 分隔两条也行）→ 点「加入」→ 清单 +1/+2；
   重复加入同一路径 → 提示「这些路径已在列表里」，不重复。
4. **移除**：点某行「✕」→ 该行消失，其余行不错位。
5. **确认导入**：点「导入」→ 弹窗关闭，草稿根出现文件，badge 计数增加。
6. **粘贴-文件夹（跨目录保留原名）**：右键 `notes` →「复制」→ 右键 `sql` →「粘贴」→
   `sql/notes` 出现（**不带 `_copy`**，刀46 后的语义）；再粘一次 → `sql/notes_copy`
   （撞名才改名）；第三次 → `sql/notes_copy_1`。
7. **粘贴-文件同级**：右键 `notes/1.sql` →「复制」→ 右键 `notes/README.md` →「粘贴」→
   `notes/1_copy.sql` 出现（同目录必须改名，否则撞上 `1.sql` 自己；不是粘进 `README.md` 里面）。
8. **粘贴-快捷键**：单击 `sql` 文件夹（不右键）→ `Ctrl+V` → 同样粘进 `sql`。
9. **剪切一次性**：右键某文件「剪切」→ 粘到另一目录 → 再按 `Ctrl+V` → **无第二次粘贴**
   （剪贴板已清空，右键菜单里「粘贴」也不再出现）。
10. **编辑态不误触**：`F2` 重命名某文件 → 在输入框里按 `Ctrl+V`（先复制一段文字）→
    文本粘进输入框、草稿树不发生任何粘贴。
11. **替换预览（刀45）**：内容搜索输 `foo` → 替换栏填 `bar` → 点「全部替换」→ 出现「替换预览」窗，
    列出「将替换 N 处，涉及 M 个文件」+ 每文件 `- 旧行 / + 新行`；点「取消」→ **磁盘无变化**；
    再点一次并「替换」→ 文件真的改了，结果列表重搜。
12. **替换的 TOCTOU**：走完第 11 步的预览后，先用外部编辑器改掉其中一个文件（加一行），
    再点「替换」→ 提示「… N 个文件因预览后被改动而跳过」，该文件保持外部改动后的内容。
13. **草稿 → 资源管理器（刀51）**：右键某草稿「复制」→ 到桌面/资源管理器 `Ctrl+V` →
    文件真的被复制出来（内容一致）。**预期**：能粘出文件；这一步同时证明 `CF_HDROP` 写入与 Shell 兼容。
14. **资源管理器 → 草稿（刀51）**：在资源管理器选 1 个文件 + 1 个文件夹 `Ctrl+C` → 回草稿箱
    （可先单击某个子目录）`Ctrl+V` → 文件与文件夹都出现在该目录下（目录带内容）、
    状态栏显示「已导入所选文件」、**外部源文件仍在**（只复制）。
    再验一次「剪切不写系统剪贴板」：草稿里「剪切」某文件 → 到资源管理器 `Ctrl+V` → 应粘不出东西。
15. **引用目录展开（刀58）**：引用一个**目录**（🔗 → 选目录）→ 行首出现 chevron → 点开，
    **预期**：一级子项出现（目录在前、按名称排序），行高与草稿树一致、缩进逐层 +1；
    点子目录继续下钻；点文件 → 系统默认程序打开且**应用内不产生选中**；
    再点一次 chevron 收起；引用一个文件 → 行首无 chevron（空槽占位，别名列不跳）；
    把某个引用目录在系统里改名/删掉再点开 → 行内显示「无法读取」+「重试」，**草稿树仍正常显示**（不被全局错误盖住）。
16. **引用目录刷新（刀59）**：展开某引用目录 → 在**资源管理器**里往该目录新建一个文件（或删掉一个）→
    回到草稿箱，列表仍是旧的（外部改动不归模块 watcher 管，预期如此）→ 点该行「刷新」按钮 →
    **预期**：新文件立刻出现 / 被删的消失，且**仍是展开状态**（不需要收起再展开）；
    对下钻过的子目录做同样操作 → 子目录内容也一起刷新；收起状态下点刷新 → 不展开、不闪加载态。

## 9. 2026-12-11 复核与本次落地（刀45–刀59）

### 9.1 本次改了什么

| 刀 | 主题 | 提交 | 关键点 |
| --- | --- | --- | --- |
| 刀45 | 替换改两阶段 | `35874e28` | `ReplaceRequest` / `ReplacePlan` / `ReplaceReview`；`Job::ReplacePlan`（只算不写）+ `Job::ReplaceAll { stamps }`（只认预览清单，逐文件指纹校验）；`render_replace_dialog`；`replace_in_file_if_unchanged` |
| 刀46 | 复制命名 | `4e8b7bf4` | `copy_entry` 按「同目录 / 跨目录」分流；跨目录先原名、撞名才 `_copy`；两条用例重写 |
| 刀47 | 文档与注释对账 | `595a1048` | 本文 §1/§2/§4/§5/§7/§8/§9；`docs/.../README.md`；`crates/scratchpad/README.md`；`scratchpad-dev-plan.md`；`jobs.rs` 过期注释 |
| 刀48 | 粘贴整链用例（W2） | `d58d2aab` | `tests/ops.rs::paste_lands_on_disk_beside_selection_and_at_root`：剪贴板绝对路径 → 相对换算 → 选中目录落点 → 真后台线程 → `drain_ops` → `apply_scratchpad_ops` → 断言磁盘产物 / 源文件不动 / 通知 / 选择清空 / 剪贴板保留；第二段验「无选中 → 模块根 + 同目录 `_copy`」 |
| 刀49 | 工具栏容量天花板（W4 澄清） | `c245b378` | `tests/toolbar.rs::toolbar_fits_the_narrowest_dock_width_even_with_all_buttons_on_one_side`：256px 下两种布局都不得叠压/越界；实测得出「余量 0px、200px 才叠压」的复现口径，据此判定不需要折叠 |
| 刀50 | 导入链用例（W2 余项） | `1f59f9fa` | `tests/ops.rs::import_dialog_copies_into_module_root_and_rejects_missing_paths`：不存在路径 → 返回 false + 提示「请先添加要导入的文件路径」；有效路径 → 关窗 + 后台复制 + 磁盘上有 `scratchpad/raw.csv` + 通知「已导入所选文件」。**限制**：测试窗无 `WindowState` 根实体，Dialog 渲染即 panic，故弹窗可见性不在此断言 |
| 刀51 | 剪贴板跨应用互通（W7） | `de689ac3` | `shared/src/file_clipboard.rs`：`build_payload` / `parse_payload` 纯函数（DROPFILES 头 + UTF-16LE 双 NUL + ANSI 容错 + 截断不 panic）、`write_paths` / `read_paths` 走 `windows-sys`（`OpenClipboard` / `GlobalAlloc` / `SetClipboardData` / `GlobalSize`；`CF_HDROP = 15` 因 0.61 未导出常量而自定义）；`host.rs` 加两个带默认实现的端口方法；`actions_clipboard.rs` 复制投系统剪贴板、内部剪贴板为空时从系统剪贴板导入；`store::import_external_entry(source, target)` 支持目录与落点，`jobs::Job::Import` 加 `target`；拖入不再拒绝文件夹。用例：`copy_publishes_absolute_paths_to_system_clipboard_but_cut_does_not`、`paste_imports_files_from_system_clipboard_into_selected_folder`；真机探针 `probe_round_trip_through_the_real_clipboard`（`#[ignore]`）写后读回一致，PowerShell `Get-Clipboard -Format FileDropList` 交叉复核到同一批路径 |

| 刀52 | 巨型文件拆分（W5 第一步） | `bb129d0d` | `chrome.rs` 2743 行按职责切成 6 个：装配 `chrome.rs` 579 / 头与书签 `chrome_header.rs` 575 / 搜索 `chrome_search.rs` 553 / 弹窗 `chrome_dialogs.rs` 517 / 引用回收站 `chrome_refs_trash.rs` 364 / 树 `chrome_tree.rs` 226。全部是 `impl ScratchpadView` 的搬迁：跨文件方法加 `pub(super)`，常量只留在真正使用它的 `chrome_header.rs`，import 用 `cargo fix` 收敛到零告警。**零逻辑变化的证据**：拆分前后做「逐行多重集比对」（忽略空行 / 注释 / `use` / `pub(super)` / `impl` 大括号），两侧差额均为 **0**；`cargo test -p rds-scratchpad` 75 passed、clippy 0 告警、`rds-workbench`+`rds-app` check exit 0 |
| 刀53 | 巨型文件拆分（W5 第二步） | `75771b07` | `store.rs` 3188 行切成 `store/` 目录 11 个文件：`mod.rs` 133（类型 + `new` + 目录 getter + `relative_path_of`）、`path_ops.rs` 191（sidecar 落点 / 路径防护 / 命名去撞）、`tree.rs` 340（读侧列表与扫描）、`entries.rs` 610（条目写操作）、`trash.rs` 70、`refs.rs` 275（引用与导入）、`meta.rs` 117（sidecar 读写与绑定）、`replace.rs` 390（替换 / Diff / 指纹 / hunk）、`config.rs` 86、`tags.rs` 127、`tests.rs` 946。同一 `impl ScratchpadStore` 的方法按职责分家，自由函数留在各文件模块层（`mod.rs` 不转发，靠子模块 `use super::<mod>::*`），跨文件方法加 `pub(super)`，import 用 `cargo fix --lib --tests` 收敛到零告警。**零逻辑变化的证据**：同法「逐行多重集比对」→ 旧 2410 条逻辑行 / 新 2410 条，`only_old 0`、`only_new 0`（差异只在 import 重排、模块文档与 `mod tests` 包装层）；`cargo test -p rds-scratchpad` 75 passed、`cargo clippy --all-targets` 0 告警、`rds-workbench`+`rds-app` check exit 0 |

| 刀54 | 巨型文件拆分（W5 第三步） | `40557fba` | `actions.rs` 2338 行按职责切成 8 个：加载泵 `actions.rs` 677（`apply_scratchpad_*` / watch / dirty / `scratchpad_store` / `apply_toolbar_op` / `ensure_scratchpad_inputs`）、编辑 `actions_edit.rs` 309、搜索替换 `actions_search.rs` 259、弹窗 `actions_dialogs.rs` 240、标签与引用 `actions_tags_refs.rs` 236、导航 `actions_nav.rs` 228、冲突 `actions_conflict.rs` 222、剪贴板 `actions_clipboard.rs` 172。仍是同一 `impl ScratchpadView` 的搬迁（非首组方法加 `pub(super)`），`scratchpad_view.rs` 的 `mod` 声明同步补齐 7 条。**零逻辑变化的证据**：同法「逐行多重集比对」→ 旧 1734 条逻辑行 / 新 1734 条，`only_old 0`、`only_new 0`；`cargo test -p rds-scratchpad` 75 passed、`cargo clippy --all-targets` 0 告警、`rds-workbench`+`rds-app` check exit 0 |
| 刀55 | 巨型文件拆分（W5 第四步，收口） | `ad3fcfd4` | `scratchpad_view/tests.rs` 1681 行切成 `tests/` 目录 8 个文件：`mod.rs` 16（模块声明）、`support.rs` 180（`file` / `folder` 夹具、`TestHost` + `ScratchpadHost` impl、`panel_root` / `panel_load` / `host_with` / `wait_ops`、`SizedDraftsHarness` / `WidthHarness`）、`pure.rs` 320（12 条纯函数用例）、`panel.rs` 133、`search.rs` 247、`toolbar.rs` 407、`tree.rs` 100、`ops.rs` 350。**零逻辑变化的证据**：同法「逐行多重集比对」→ 旧 1376 条逻辑行 / 新 1376 条，`only_old 0`、`only_new 0`；`cargo test -p rds-scratchpad` 75 passed（22 tokio + 16 gpui + 37 普通，与拆分前一致）、`cargo clippy --all-targets` 0 告警、`rds-workbench`+`rds-app` check exit 0 |
| 刀56 | 弹窗渲染收成 `&self`（建议 4 铺垫） | `0d4d4e43` | `chrome_dialogs.rs` 四个 `render_*_dialog` 由 `&mut self` → `&self`（函数体内零 `self.method(` 调用、零字段写，变更全走 `entity.update(...)` 回事件路径，故零代价）；同时删掉刀52–55 拆分遗留的三个空 `impl ScratchpadView {}`（`chrome_header` / `chrome_search` / `chrome_refs_trash` 末尾）。check 0 告警、75 passed、clippy 0 告警 |
| 刀57 | 只读渲染边界 `ScratchpadChrome`（建议 4 落地） | `b1fbabe2` | 新增 `pub(crate) struct ScratchpadChrome<'a> { view: &'a ScratchpadView }` + `new()` + `Deref<Target = ScratchpadView>`（`chrome.rs` 顶部）；`chrome_header` / `chrome_search` / `chrome_tree` / `chrome_refs_trash` / `chrome_dialogs` / `rows` 的渲染 impl 块整体转 `impl<'a> ScratchpadChrome<'a>`，块内 `Context<Self>` → `Context<ScratchpadView>`、`Entity<Self>` → `Entity<ScratchpadView>`；`chrome.rs` 的 `render_scratchpad` 拆成「视图侧入口壳（保留首帧 `request_scratchpad_load` + `ensure_scratchpad_inputs` 两件副作用）」+ `render_body(&self)`；`rows.rs` 的 `set_scratchpad_template(&mut self)` 单独留在视图侧（动作不是渲染）。新增 `tests/boundary.rs` 三条守卫：① `chrome*.rs` / `rows.rs` 内任何 `fn render_*` 不许带 `&mut self`（唯一豁免入口壳）；② 六个渲染文件必须挂着 `ScratchpadChrome`；③ 入口壳唯一且必须委派 `ScratchpadChrome::new(self).render_body(...)`。验证：check 0 告警（lib + all-targets）、78 passed（原 75 + 新 3）、clippy --all-targets 0 告警、下游 `rds-workbench`+`rds-app` check exit 0 |
| 刀58 | 引用目录级展开（W3） | `2a6af6c0` | `jobs.rs` 新增 `Job::LoadRefDir { dir }` + `RefChild` / `RefDirPayload`（`children` + `truncated`）/ `RefDirResult` / `REF_DIR_LIMIT = 200`、`pending_ref_dirs` / `ref_dir_results` 计数与队列、`enqueue_ref_dir_load` / `drain_ref_dirs`、`list_ref_dir_one_level`（`read_dir` + `file_type()` 不 follow 符号链接；目录在前、同类按小写名再按原名；超限截断）；`has_pending` 纳入。视图侧加 `ref_dirs_expanded: HashSet<PathBuf>` + `ref_dir_nodes: HashMap<PathBuf, ScratchpadRefDirNode>`（`children` / `loading` / `error` 三态），动作 `toggle_scratchpad_ref_dir` / `ensure_scratchpad_ref_dir`（render 只入队）/ `retry_scratchpad_ref_dir`，泵里 `drain_ref_dirs` → `apply_scratchpad_ref_dirs`（只写节点，不写全局 `error`）；`chrome_refs_trash.rs` 引用行加展开槽 + `render_scratchpad_ref_children` 递归一层（缩进 / 槽 / 图标 / 空目录 / 加载中 / 无法读取 + 重试 / 截断提示）。缓存生命周期：移除引用与重新链接成功全清；根加载只 `retain` 仍挂在某条引用路径下的分支（文件操作频繁触发重载，整体清空会把用户展开的分支反复折回去）。用例 5 条：排序与截断 / 后台回填 / 失败只留节点 / 重载只修剪脱离引用的分支 / **展开后真画出一级子项**（d955019 补，子项名挂 debug_selector 供 debug_bounds 断言）。验证：83 passed、clippy --all-targets 0 告警、`rds-workbench`+`rds-app` check exit 0 |

| 刀59 | 引用目录手动刷新（W3 余项收口） | `415fe5ca` | `scratchpad_view.rs` 新增 `prune_ref_dir_branch(&mut nodes, dir)`（只丢该目录及其下钻子孙，`Path::starts_with` 按分量匹配，`…/ext2` 不被 `…/ext` 误伤）；`actions_tags_refs.rs` 新增 `refresh_scratchpad_ref_dir`：清分支缓存 → **仍展开才**重读这一层（收起状态只清缓存、不白读盘）→ `cx.notify()`，且不动 `ref_dirs_expanded`（刷新后仍停在原地）；`chrome_refs_trash.rs` 引用行「打开」之后加一枚仅 `is_ref_dir` 可见的刷新按钮（`sp-ref-refresh-{alias}`，图标 `icons/refresh-cw.svg`）。用例 2 条：`refresh_prunes_only_the_target_branch`（分支剪除边界）、`refresh_reloads_expanded_dirs_and_skips_collapsed_ones`（展开重读 loading 起 / 收起只清缓存 / 展开态保留）。验证：85 passed、clippy `--all-targets` 0 告警、`rds-workbench`+`rds-app` check exit 0 |

> 刀53 的路径坑（留档）：`store.rs` 里 `paths::project::SCRATCHPAD_CONFIG_FILE` 指的是 `paths` **crate**，新模块若命名 `paths` 会把它遮住 → 文件改叫 `path_ops.rs`；源文件带 UTF-8 BOM，复制 import 块必须 `lstrip("\ufeff")`，否则每份文件首行都是非法 token。

> 刀54 的坑（留档）：脚本按 `impl ScratchpadView {$` 找 impl 头，但源文件是 CRLF，`$` 前残留 `\r` 导致匹配失败 → 读入时先 `replace("\r\n","\n")`、写出时 `"\r\n".join` 还原；否则会把整段方法判成「impl 外代码」。

> 刀55 的坑（留档）：① `support.rs` 里的夹具对同级测试模块不可见 → 需按顶层 `fn` / `struct` / 字段逐个加 `pub(super)`（脚本里叫 `publish_support()`）；② 按行号切块时若起点落在 `///` 文档注释中间，`#[gpui_kit::test]` 会与 doc 注释被空行隔开 → clippy 报 `empty line after outer attribute`，必须按真实 doc 起点回退；③ `toolbar.rs` 里原本函数体内的 `use super::ToolbarButtonKey;` 因层级下沉失效 → 改 `use crate::scratchpad_view::ToolbarButtonKey;`；④ `support.rs` 需自带 `use std::path::PathBuf;`（`file` / `folder` 签名用到）。

> 刀57 的坑（留档）：① `ScratchpadChrome` 定义在私有模块 `chrome` 里，兄弟模块靠 `use super::*` 取需在 `scratchpad_view.rs` 里 `pub(crate) use chrome::ScratchpadChrome;`（`pub(super)` 重导出私有项会报 E0365）；② 工作区是 **edition 2024**，RPIT 默认捕获所有在作用域内的生命周期 → `render_body(&self) -> impl IntoElement` 会被临时值 `ScratchpadChrome::new(self)` 的借用卡住（E0716），返回类型要写 `impl IntoElement + use<>`；③ `rows.rs` 里 `scratchpad_row_height` 是 Chrome 块内的关联函数，`chrome_tree.rs` 调用点要用 `Self::` 而不是 `ScratchpadView::`；④ 虚拟列表闭包里的 `this.scratchpad_row(...)` 在边界改造后要写 `ScratchpadChrome::new(this).scratchpad_row(...)`。

> 拆分脚本一律「先读全量再写」：曾有 PowerShell 一行 python 在同一个 `io.open(p,'w')` 表达式里读同一文件，把 11 个文件写成 0 字节（刀53）。

### 9.2 复核结论（与 12-08 那次相比的变化）

- **已不再是问题**：
  1. 书签与元数据三方口径（编辑器 / 草稿箱 / 归档）已统一到「草稿文件走集中 sidecar」+ `MetaPort`；
     `meta.rs` 把 `bookmarks.clear()` 收进非草稿分支，不再互相抹写。
  2. 引用区整块可折叠（`refs_expanded` + `GroupHeader.expanded` + `Collapsible`）。
  3. 工具栏已统一（`toolbar-layout` 1020 行 + `toolbar-ui` 1037 行）；草稿箱侧 `scratchpad_toolbar.rs`
     只剩「目录 ↔ 布局 ↔ 编码串」换算，旧 `scratchpad.toolbar` BTreeMap 只服务一次性迁移。
  4. 深度限制已释放（`UNBOUNDED_DEPTH`），旧的 `MAX_DEPTH=4` 不再约束搜索/复制。
  5. 旧布局迁移整段删除（`f742418a`），`ProjectPaths` 成为路径唯一来源。
- **仍是问题**（按优先级）：暂无功能缺口。
  （**W3 已落地**（刀58，2026-12-10）：引用行首展开槽 → 一层只读目录树，懒加载、一层 200 项上限、
  失败只留节点不写全局错误；余项「外部改目录后得收起再展开」已由**刀59** 的「刷新」按钮收口
  （2026-12-11：清该分支缓存（含下钻子孙）→ 展开态下重读一层，收起态只清缓存）。
  **W5 已全部拆完**：`chrome.rs` 刀52 六个文件均 ≤620 行、`store.rs` 刀53 十一个文件均 ≤946 行、
  `actions.rs` 刀54 八个文件均 ≤726 行、`tests.rs` 刀55 八个文件均 ≤407 行；草稿箱 `src` 已无 1000 行以上文件，最大 `jobs.rs` 1469。
  W2 已由刀48 + 刀50 补齐（余下的弹窗可见性受测试窗 `WindowState` 限制）；W4 已由刀49 实测澄清为
  「零余量容量上限」而非缺口；W7 已由刀51 打通「草稿 ↔ 系统剪贴板」，应用内总线仍留在 §7 建议 6。
  建议 4 已由刀56 + 刀57 落地：渲染与状态在类型层分家。）
- **已拍板口径（2026-12-11 定稿，均按推荐方案执行，不再逐条追问）**：
  1. ~~W4 的最小复现口径~~ **已闭环（刀49 实测）**：256px 下不叠压、余量 0px；不需要折叠，只需在加按钮前抬 `LEFT_DOCK_MIN`；
  2. ~~W3 引用目录是否要目录级展开~~ **已按默认语义落地（刀58）+ 刷新收口（刀59）**：只读、懒加载、不递归预读、
     目录可下钻、文件用系统默认程序打开、外部改动显式刷新。**边界仍守住**：不把只读浏览改成写通道
     （若将来要「把引用里的文件拖进草稿」，需重新拍板——那是一次语义升级，不是补按钮）；
  3. **粘贴落点「选中文件 → 粘到父目录」保留**（VSCode 同级语义）。理由：粘贴是「在当前上下文里造一个新东西」，
     树里选中文件即「我在这个文件所在的位置」；改为「粘进文件内部」只有在目标是目录时才成立，
     而目录本来就直接落点，两套语义并存会让同一手势的结果取决于条目类型。落点判定只在
     `scratchpad_paste_target_of` 一处，将来要改是一行。
  4. **跨目录撞名的 `_copy` / `_copy_1` 保留**，不改 ` copy` / ` - 副本`。理由：后缀要进
     **Windows / macOS / 各类同步盘 / 大小写不敏感文件系统**的路径，ASCII 下划线无空格是唯一不会在
     某处被截断或转义的形态；` - 副本` 是资源管理器的展示约定，不是文件系统规则，学它只会让
     「跨平台同一份代码」多一条平台分支。
  5. **导入（`x_1.csv`）与复制（`_copy`）两套改名规则各自保留**。理由：两者语义不同——
     导入是「一批外来文件进来，别覆盖本地已有的」，序号表达「第几个」；复制是「这就是原件的一份副本」，
     `_copy` 表达「同一个东西」；统一成一套会让其中一方失去这层含义。用户可见的区分点在入口（导入有弹窗与清单、
     复制是右键动作），不在后缀。
  6. **系统剪贴板导入的提示不拆来源，保留现状文案**。理由：成功后用户刚做完动作，来源自明；
     而拆来源要给 `OpResult::Import` 加标签、`apply_scratchpad_ops` 的文案从 1 条变 3 条，
     换来的是通知里多四个字。**这条是可逆的**：将来若要做「最近导入」历史，来源标签会随那次需求一起加，成本不变。
  7. **`ScratchpadChrome` 不再收紧成显式字段快照**（判定不做）。理由：现在靠 `Deref` 已把
     「渲染里调 `&mut self` 动作方法」变成编译错误（`tests/boundary.rs` 三条守卫钉住），剩下的是
     `self.scratchpad.borrow_mut()` 这类运行时 panic——要消掉它得把入参改成 `&ScratchpadState + &dyn Host`，
     改动面约等于重写一遍渲染层，收益是「把少量残留 panic 提前到编译期」。当前 `render_body` 同步执行的那段
     已不写状态，剩下的 `borrow_mut` 全在 `on_click` / `on_change` 回调体里（事件路径，已实测抽查
     `chrome_search.rs` / `chrome_refs_trash.rs`），继续加码属过度设计。
- **仍待用户拍板（真语义问题，非工程口径）**：
  1. P3-2 草稿是否该有自己的多文件 Tab（边界在编辑器侧，K7）；
  2. P3-3 冲突是否升级为真模态（现为「冲突条 + 中央 Diff 面板」，K8 相邻）；
  3. 应用内跨模块文件操作总线（§7 建议 6 的完整形态：归档 ↔ 草稿 ↔ 系统剪贴板统一为一个源）。
