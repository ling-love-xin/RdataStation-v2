# 编辑器能力矩阵与完全重建方案（2026-11-27）

> 状态：提案（讨论稿）。未改任何代码。
> 基线：`feat/editor-refactor`，源自 `1f18c60b`。
> 口径：每条「现状」均标注实测落点；估算标注「估算」，未查证标注「未核实」。

## 0 先修正上一轮的三处误判

| 上一轮判断 | 实测事实 | 结论 |
|---|---|---|
| 列选择「我们不做块编辑、不借鉴」 | `vendor/gpui-base/src/input/base/state.rs:2854` `build_columnar_selection`、`:2890` `select_columnar_block`（标注「项目私有 patch」）；editor 已接线并有测试 `view/tests/toolbar_custom.rs:332`、`view/host/results/tests.rs:209` | 错。列编辑**内核已具备、已接线**，缺口在「多光标同时编辑语义」与 UI 验收 |
| inlays「SQL 无类型推导、用不上」 | 分析模式跑 Python 内核（`notebook/kernel.rs`）；`lsp/language_config.rs:5` 记录 gpui-component 已为 python 提供专属语言配置 | 错。Python 才是 inlay 的主战场 |
| 光标动画「纯审美、不算能力」 | editor 内 `with_animation|Animation::|animate(` 实测 **0 匹配**；`vendor/gpui-base/src/animation.rs`、`motion.rs` 具备动画基座 | 半错。技术基座已有，我们零使用，属真实缺口 |

同时补一条上一轮没说清的事实：`display_map` 不在我们这边，而在 `vendor/gpui-base/src/input/editor/display_map/`（9 文件 15,018 行）。不是「不借鉴」，而是**这块已由内核承担**，我们既不实现也不维护。

## 1 能力矩阵

完成度记号：✅ 有且达标 ｜ ⚠️ 有但缺验收/部分 ｜ ⬜ 缺 ｜ ⓘ 未核实

### A 文本编辑内核（由 gpui-base 承担，我们不写）

| 能力 | 现状落点 | 完成度 | 新架构归属 |
|---|---|---|---|
| A1 文本模型 / 撤销 | `vendor/gpui-base/src/input/base/state.rs` | ✅ | 内核 |
| A2 显示映射 / 软换行 | `vendor/.../input/editor/display_map/`（15,018 行） | ✅ | 内核 |
| A3 选择 / 多光标 / 列选择 | `build_columnar_selection`(:2854)、`select_columnar_block`(:2890)、editor `select_columnar_block_for_test` | ✅ 选择层 | editor-model（多光标编辑语义） |
| A4 中文 IME 合成 | 内核 input 层 | ⚠️ 无单测、审计未覆盖 | 内核 + 回归用例 |
| A5 缩进规则 | `support/indent.rs` + 内核 `indent.rs` | ✅ | editor-model |
| A6 编码 / 换行 / 只读档位 | `core/limits.rs:46-61`、文档模型 | ✅ | editor-model |

### B 呈现

| 能力 | 现状落点 | 完成度 | 新架构归属 / 缺口 |
|---|---|---|---|
| B1 语法高亮 | 自研 `engine::sql::highlight` + `view/highlight.rs`（含主题资产 :671） | ✅ | editor-ui（渲染）/ editor-model（词法） |
| B2 括号着色 | 内核 `bracket_colorization.rs` | ✅ | 内核 |
| B3 折叠 | 候选 `support/fold.rs` + 应用 `view/fold.rs:44-48` | ⚠️ 视觉验收未做 | editor-model / editor-ui |
| B4 书签 | `view/host/bookmarks.rs`（393） | ⚠️ 视觉验收未做 | editor-ui |
| B5 gutter / 行号 / 缩进参考线 | ⓘ 未单列核实 | ⓘ | editor-ui |
| B6 光标动画 | editor 0 调用；基座 `animation.rs`、`motion.rs` | ⬜ | editor-ui（约 200–400 行，估算） |
| B7 inlay hint（类型提示等） | `InlayHint` 全 vendor 0 匹配；`display_map` 有 `InlineFragment`（`pub(crate)`，`display_map/mod.rs:12`） | ⬜ | editor-ui + vendor patch（见 §4.3） |

### C 语言智能

| 能力 | 现状落点 | 完成度 | 新架构归属 / 缺口 |
|---|---|---|---|
| C1 补全 | `language/completion.rs`(837) + `ports/editor_completion.rs`(1,250，cache-aside + 节流) | ✅ | editor-model + LSP 端口 |
| C2 诊断 | `lsp/bridge.rs`(736) 接内核槽位 | ✅ | editor-model |
| C3 hover | SQL 自研 `lsp/sql_hover.rs`(347)；Python 无 | ✅ SQL ／ ⬜ Python | provider 链（LSP 优先，自研兜底） |
| C4 定义跳转 | SQL 自研 `lsp/sql_definition.rs`(157) | ✅ SQL ／ ⬜ Python | 同上 |
| C5 code action | SQL 自研 `lsp/sql_code_action.rs`(226) | ✅ SQL ／ ⬜ Python | 同上 |
| C6 签名帮助 | 自研 `view/signature_help.rs`（文本解析 + 自动弹 + Ctrl+Shift+Space） | ✅ 自研 ／ ⬜ LSP 版 | 同上 |
| C7 document color | `lsp/document_color.rs`(186) | ✅ | editor-model |
| C8 SQL 语法上下文 | `lsp/sql_syntax_context.rs`(61) | ✅ | editor-model |
| C9 格式化 / 对齐 | `view/host/format.rs`(591) | ✅ | editor-model |
| C10 符号列表 / 重命名 | ⬜ | ⬜ | editor-model（P2） |
| C11 函数手册 | Dialog（审计已记） | ✅ | editor-ui |
| C12 Python 语言服务装配 | `lsp/host.rs:6-14`：**端口注入，editor 不探测语言** | ✅ 结构就绪 ／ ⬜ provider | 宿主注入 `language_id="python"` |

### D 执行

| 能力 | 现状落点 | 完成度 | 新架构归属 / 缺口 |
|---|---|---|---|
| D1 执行目标解析（选区 / 语句 / 脚本） | `exec/` | ✅ | editor-runtime |
| D2 预检 | `exec/` | ✅ | editor-runtime |
| D3 队列 / 串行 / 取消 | `exec/queue.rs`（4 处 unwrap） | ✅ | editor-runtime |
| D4 三档通道（源库 / 加速 / 联邦） | `exec/channel.rs` + `ChannelsPort` | ⚠️ 缺「用作源」标记、扫描量可见 | editor-runtime + 宿主注入 |
| D5 事务控制 | ⓘ 未核实 | ⓘ | editor-runtime |
| D6 只读锁 | ⬜ | ⬜ | editor-runtime |

### E 结果集

| 能力 | 现状落点 | 完成度 | 新架构归属 / 缺口 |
|---|---|---|---|
| E1 网格渲染 | `crates/result_panel`(50 文件 44,513) + `view/host/results/grid.rs`(488) | ✅ | result_panel 自有 |
| E2 就地编辑 / 增删行 | — | ⬜ 缺「新增删行」 | result_panel |
| E3 列类型化编辑器 | — | ⬜ | result_panel |
| E4 筛选 | `results/filter.rs`(358) | ✅ | result_panel |
| E5 排序 | `results/sort.rs`(295) | ✅ | result_panel |
| E6 统计 / 计数 | `results/count.rs`(173) | ✅ | result_panel |
| E7 复制 / 列选择导出 | `results/copy.rs`(382) | ✅ | result_panel |
| E8 导出落盘 | `results/export.rs`(447，5 处 fs 写) | ✅ | result_panel |
| E9 变更提交 | `exec/changes.rs` | ✅ | editor-runtime |
| E10 错误卡 / 脚本卡 | `view/results/error_card.rs`、`script_card.rs` | ✅ | editor-ui |
| E11 多结果集 Tab | `view/results/sets.rs` | ✅ | editor-ui |
| E12 结果会话恢复 | — | ⬜ | editor-runtime |
| E13 独立表浏览 | `table_editor` 仍 `NotBuilt` | ⬜ | 独立面（非编辑器） |

### F 分析模式

| 能力 | 现状落点 | 完成度 | 新架构归属 / 缺口 |
|---|---|---|---|
| F1 cell 模型 | `notebook/cell.rs` | ✅ | editor-model |
| F2 内核会话 | `notebook/kernel.rs` + `KernelsPort` | ✅ | 注入（`editor-services`） |
| F3 富输出 / media | `notebook/media.rs` | ✅ | editor-ui |
| F4 输入请求 `input()` | `view/host/mod.rs:455` `nb_pending: Option<...>` 单槽 | ⚠️ 缺多内核并发输入 | editor-model |
| F5 变量浏览器 | — | ⬜ | editor-ui（P2） |
| F6 `.ipynb` 互操作 | — | ⬜ | editor-model（P2） |
| F7 Windows 中断 | 现为「关内核」 | ⚠️ | 注入（内核侧） |

### G 历史与版本对比

| 能力 | 现状落点 | 完成度 | 新架构归属 / 缺口 |
|---|---|---|---|
| G1 执行历史面板 | `view/history.rs`(1,004) + `HistoryPort` | ✅ | editor-ui（只读列表） |
| G2 重放 | 端口注入 `HistoryView::attach_replay`（宿主实现） | ✅ | 保持注入 |
| G3 快速打开 | `quick_open/`(1,418) | ✅ | editor-ui |
| G4 资源库版本对比 | `analytics_resource/src/dialogs/version_diff.rs`（`similar` → unified patch）+ `jobs/version.rs:345-470` | ✅ 但呈现为对话框纯文本 | **`Presentation::Diff`**（非编辑器所有） |

### H 环境与连接

| 能力 | 现状落点 | 完成度 | 新架构归属 / 缺口 |
|---|---|---|---|
| H1 连接 / 模式浏览 | `support/connection.rs`（`ConnectionsPort` / `SchemasPort`）+ `view/manage_env.rs`(900) | ✅ | 注入（`editor-services`） |
| H2 环境探测 | `ports/editor_env.rs`(747) + `EnvPort` | ✅ | 注入 |
| H3 文件对话框 | 直接依赖 `rfd` | ⚠️ 应在体外 | 注入 |
| H4 设置 | `view/host/settings_defaults.rs`(173) + `settings` crate | ✅ | editor-ui |

### I 宿主与状态

| 能力 | 现状落点 | 完成度 | 新架构归属 / 缺口 |
|---|---|---|---|
| I1 面板 chrome / Dock | `view/host/mod.rs:277-500`（76 个 `pub(crate)` 字段）、`view/host/` 38 文件 458 fn | ⚠️ 无基类 | editor-ui（唯一 chrome） |
| I2 状态栏 | `view/widgets/status_bar.rs`(916) | ✅ | editor-ui |
| I3 工具栏 | `support/toolbar.rs`(860) + `view/host/toolbar/`(1,520) | ✅ | editor-ui |
| I4 快捷键 / 命令路由 | ⓘ 未单列核实 | ⓘ | editor-ui |
| I5 标签 / Tab 容器 | `workbench_shell` | ✅ | 外部 |
| I6 测试基线 | `cargo test -p rds-editor --lib` = 886 passed / 0 failed / 4 ignored | ✅ | 行为合同 |

统计（逐行计数）：65 条能力，✅ 39、⚠️ 13、⬜ 10、ⓘ 3。

## 2 新架构

原则一句话：**编辑器只拥有「一份文档 + 一次执行 + 一个呈现位」，其余全部注入。**

### 2.1 三个新 crate

| crate | 职责 | 禁止依赖 | 预算（估算，含测试） |
|---|---|---|---|
| `editor-model` | 文档模型、三轴 spec、折叠候选、缩进、补全编排、notebook cell、provider 链、LSP 协议状态机 | 任何 GPUI 视图、任何 DB/内核实现 | 8–9k |
| `editor-ui` | 面板、唯一 chrome、gutter、工具栏、状态栏、弹窗、inlay、光标动画、Diff 呈现 | 具体 DB/内核实现 | 17–20k |
| `editor-runtime` | 执行目标/预检/队列/通道选择/回执、结果会话、变更提交 | DB 驱动实现 | 9–10k |
| `editor-services`（体外） | DB 元数据、补全数据源、LSP 进程、文件对话框、环境探测、内核 | — | 6–7k |

旧 `editor` crate 保留为 **facade**（`pub use`），`app` 通过 feature flag 切换实现。合计目标 **34–40k**（含 Python LSP 泛化、inlay、多光标编辑、动画四项新增），对比现状 67.5k + result_panel 44.5k。

### 2.2 依赖方向（硬约束）

```
app → (feature) editor(facade) → editor-ui → editor-model
                              → editor-runtime → editor-model
editor-ui / editor-runtime → editor-services（只经 trait）
```

`editor-model` 不得依赖 `editor-ui`；`editor-runtime` 不得依赖任何 DB crate。这两条用 `cargo-deny` 或编译期断言（`#[cfg]` 断言 + CI 脚本）钉住。

## 3 三种正交轴与呈现位

`EditorMode`（General / Sql / Analysis）是**组合枚举**，把三件正交的事压成一个 tag：

| 轴 | 取值 | 决定什么 |
|---|---|---|
| `Modality` | Text / Sql / Notebook | 怎么编辑（高亮、缩进、cell） |
| `Runtime` | None / Channel | 跑不跑、往哪跑 |
| `Presentation` | None / Dock / Inline / File / **Diff** | 结果放哪 |

现有组合 = `Text+None+None`（General）、`Sql+Channel+Dock`（Sql）、`Notebook+Channel+Inline`（Analysis）。拆分后 UI **不得读 mode**：`grep -rn "EditorMode::" crates/editor-ui/src` 必须为 0，这条作为 CI 门禁。

**`Presentation::Diff`**：输入不是文件，而是「两份只读文本 + 行映射」——现有 `VersionDiffSeed` 形状已满足。editor 只做渲染与只读，不做三方合并、不允许编辑。收益：全仓只有一个 diff 渲染实现；资源域保留取数与 `similar` 生成。

## 4 语言智能：LSP 一等公民

### 4.1 现状

- 客户端是自研 JSON-RPC over stdio（`lsp/client.rs` 750、`lsp/frame.rs` 229），通用，可指向任意 LSP server。
- 装配走端口注入（`lsp/host.rs`），editor 不探测语言——Python 接入是**接线**，不是重构。
- 但 provider 层分两套：`bridge.rs`（真 LSP）+ `sql_*.rs`（自研 SQL 语义，走 `engine::sql::jump_at/hover_at`）。

### 4.2 新设计：provider 链

统一为一条链：**LSP provider 优先 → 内置 provider 兜底 → 无**。

- Python：全走 LSP（hover / definition / code action / signature / inlay）。
- SQL：有 LSP server（sqls 等）时走 LSP；没有时落回自研语义，行为不退化。
- 每个 provider 声明 `capability`（server 的 `ServerCapabilities` 如实取），UI 按 capability 决定菜单项是否存在——**不按语言名硬编码**。

这也顺带修掉现状一个隐患：`sql_hover.rs` 等把「语言名」当成「能力」用。

### 4.3 inlay hint 的真实成本

| 环节 | 现状 | 需要做什么 |
|---|---|---|
| 请求 | 无 | 新增 `textDocument/inlayHint` 请求 + 变更时重取（`language_id` 无关，通用） |
| 数据模型 | `lsp-types` 已有 `InlayHint` | 无需自造 |
| 渲染 | 内核 `display_map` 有 `InlineFragment`，但 `pub(crate)`（`display_map/mod.rs:12`） | **vendor patch 暴露虚文本插入点**，或走 decoration 层 |
| 成本 | — | 逻辑 600–900 行（估算）；风险在 vendor patch 需与 0.10.0 私有 patch 合流 |

不做全量 inlay：只做 Python 最常用的两类（类型提示、参数名提示），其余按 server 能力开关。

### 4.4 列编辑与多光标

- 选择层已具备：`build_columnar_selection` / `select_columnar_block`（内核私有 patch，已为项目开放）。
- **待核实**：多光标「同时编辑分发」是否在 selection set 层已成立（本次只核实到选择构造，未核实编辑广播）。
- 新架构把这块明确归 `editor-model`「选择与编辑语义」，并补三条用例：列选后统一输入、短行右补空格、撤销合并为一步。

## 5 完全重建路径（strangler，不是推倒重来）

你要的是「完全重新构建」。可行且可回滚的形态是：**新 crate 从零写，旧 crate 保活当行为合同，按能力对齐逐块切换。**

| 里程碑 | 范围 | 对齐清单（矩阵行） | 验收 |
|---|---|---|---|
| M1 骨架只读 | 打开/关闭、高亮、折叠、书签、gutter、命令表、chrome | A1-A6、B1-B5、I1-I4 | `editor-model` 单测毫秒级；`editor-ui` headless 渲染断言；旧 886 中对应用例全部有映射新用例 |
| M2 执行与结果 | 目标解析、预检、队列、通道、结果宿主 adapter、Diff 呈现 | D1-D6、E1-E13、G4 | 旧 `view/tests/results_*` 行为逐条对齐；result_panel 侧 adapter ≤ 300 行 |
| M3 语言智能 | provider 链、Python LSP 全套、inlay、签名 | C1-C12、B7 | pyright 真进程集成测试（可离线脚本）+ 无 server 时 SQL 自研兜底不退化 |
| M4 分析模式 | cell、内核注入、富输出、输入队列、`.ipynb` | F1-F7 | 内核端口用假实现跑全流程；中断行为单测 |
| M5 收口 | 多光标编辑、动画、历史面板、快速打开、设置 | A3 编辑语义、B6、G1-G3、H1-H4 | 全量矩阵回填；旧 crate 删除前跑双实现对照 |

每步独立提交（一刀一 commit），每步都能把 `app` 切回旧实现。

**为什么不是「一次写完再切」**：67.5k 行里 886 个用例是唯一可验证的行为合同；丢了这个参照系，新实现无法证明「等价」。strangler 让每一步都有对照物。

## 6 Zed 借鉴清单（修正版）

### 6.1 可借鉴且确实缺

| Zed 落点 | 行数 | 我们怎么用 |
|---|---|---|
| `inlays/` | 7,044 | 只取「虚文本插入 + 与光标交互 + 折叠时隐藏」，不取任意 widget 嵌入；目标是 Python 类型提示 |
| `columnar_selection.rs` | 2,762 | **作为多光标编辑语义的对照**（选择层我们已有），重点看编辑广播与撤销合并 |
| `cursor_animation.rs` | 1,204 | 取「目标位置快照 + 插值 + 中途打断」，落到 `animation.rs`；预计 200–400 行 |
| `input.rs` | 2,860 | IME 合成与编辑器状态协作；出输入法 bug 时唯一参考 |
| `hover_popover.rs` + `hover_links.rs` | 8,945 | 非模态 hover 的定位/翻转/延展；我们现在是模态 Dialog |
| `code_context_menus.rs` | 2,051 | 右键菜单上下文组装 |
| `items.rs` | 3,187 | 内嵌 widget 形态；notebook 内联输出可照此收口 |
| `completions.rs` | 1,457 | 补全弹窗定位与筛选 |
| `element.rs` | 13,070 | 结构参考：整块渲染由**一个** Element 承载（对应「唯一 chrome」） |
| `fold.rs` + `folding_ranges.rs` | 2,129 | 结构已同构（候选纯函数 + 视图应用），证明我们这块做对了 |

### 6.2 仍不借鉴

| Zed 落点 | 行数 | 理由 |
|---|---|---|
| `display_map.rs` + `display_map/` | 19,545 | 内核已承担（`vendor/gpui-base` 同源实现）；我们不写也不维护 |
| `split.rs` + `split_editor_view.rs` | 6,493 | 编辑器分屏不是我们的产品面；Diff 是只读双侧，不复用编辑态分屏 |
| `git.rs` + `git/` | 4,552 | 版本走自研资源库，不接 git |
| `semantic_tokens.rs` + `code_lens.rs` | 4,691 | SQL LSP 生态撑不起；Python 的语义标记由 server 给，但不做 code lens |
| `edit_prediction*` | 4,030 | 非产品面 |
| `multi_buffer` / `project` / `workspace` 依赖形态 | — | 单文档 Tab，不需要多 buffer |

### 6.3 只作规模参考

`editor_tests.rs` 46,251 / 174,775 = 26.5%；我们 24,789 / 67,583 = 36.7%。测试占比高 10 个点，来源是重复的窗口级 setup（`view/tests/results_a.rs` 2,056、`analysis.rs` 2,037），新架构用 harness 收口，不追求「测试少」。

## 7 不做清单

1. 不做通用 merge 工具（编辑态双侧、三方合并、冲突解决）。
2. 不重写文本内核（`gpui-base` 已承担）。
3. 不为 notebook 再造第二条执行链。
4. 不做「每模式一个 Panel 类型」（把组合爆炸换成类型爆炸）。
5. 不把版本域搬进 editor。

## 8 风险

| 风险 | 影响 | 对冲 |
|---|---|---|
| vendor patch 暴露 `InlineFragment` | 与 0.10.0 私有 patch 合流冲突 | 先只读评估 patch 面；不合流则退到 decoration 方案 |
| 单机 15.8GB / 8 核 | 双 crate 并行编译易 OOM | 一律 `-j 1`；新 crate 单独 `cargo check` |
| 无法 GUI 点验 | UI 正确性无人工确认 | 全部走 headless 渲染断言 + 逻辑层测试；视觉项仍挂 `ui-todo.md` |
| 行为合同漂移 | 新旧不等价 | 每个里程碑做「旧测试 → 新用例」映射表，缺一不切 |

## 9 复现命令

```powershell
# 矩阵中「统计」口径
rg -c --glob '*.rs' '' crates/editor/src
# 列选择能力（内核）
rg -n 'select_columnar_block|build_columnar_selection' vendor/gpui-base/src
# inlay 槽位（预期 0）
rg -n 'InlayHint|inlay_hint' vendor/gpui-base/src
# 动画使用（预期 0）
rg -n 'with_animation|Animation::' crates/editor/src
# 语言装配是端口注入
rg -n 'pub trait LspPort' crates/editor/src/lsp/host.rs
```
