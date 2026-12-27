# 编辑器模块遗留问题清单（Backlog）

> 维护约定：本文档只记录**当前仍未完成 / 未接线**的事项；已完成项移入
> `editor-impl-taskbook.md` 或对应提交。更新时同步任务板（#37 等）与
> 本仓 git 提交链。状态字段：`待排期` / `已批准` / `进行中` / `下期` / `已关闭`。
> 最后盘点：2026-11-09（逐单元补全/诊断/执行错误三条闭合后重排全量遗留，见 §16
> 「遗留总账」；§15.14 / §15.15 为本轮改法记录）；2026-11-10 增 §15.21
> （语言面收敛批：Python 创建入口 / Markdown 预览 / .py F12 / 脚本解释器统一）。

## 一、结果网格（DBeaver 表格能力分期）

| 编号 | 项 | 内容 | 状态 |
| --- | --- | --- | --- |
| P0 | 引擎驱动上报列类型 | `QueryResult::with_batches` + 七驱动接线；`type_label` 已生效 | ✅ 已提交 `3b6e22d0` |
| P1 | 字段注释 | sqlglot 血缘映射（`projection_sources`）+ NavCache 列元数据 + 表头 tooltip 分块 | ✅ 已提交 `dbdc9f38` |
| P2 | 隐藏列 / 列统计 / BLOB / 转置 | P2-1 隐藏列（右键「隐藏此列/显示全部列」，视图列序↔数据列序折算，复制整行跳过隐藏列）+ P2-2 BLOB 摘要（`BLOB · N B`，悬停给全 hex）+ P2-3 列统计（count/NULL/min/max/avg/sum，复用值预览弹层）+ **P2-4 单行转置（DBeaver 式：面板级切换按钮，选中一行竖排成「# / 字段 / 值」，转置面板自带上一行/下一行导航，隐藏列跳过，只读视图，换结果自动退出）已提交** | ✅ 已提交（P2-1/2/3/4） |
| P3 | 钻取关联数据（右键值→查关联表） | `ColumnDetail.references` 已就位，取数链路现成 | 下期（用户明确） |

P1 边界（已实现，勿当缺口）：`SELECT *` 只展开实体表；表达式列无注释；
跨 schema 同名表取首个命中；解析失败 / 未绑定连接 / Federated 全列无注释且**不影响结果**。

## 二、已讨论、方案确认但未开工

| 项 | 方案要点 | 状态 |
| --- | --- | --- |
| DBeaver 式参数绑定 | SQL 里 `:name` → 弹参数表单 → 字面替换后执行（与结果区分期无关） | ✅ 已实现（B16，2026-10-24 盘点确认：`view/dialogs.rs::open_bind_dialog` + `host.rs` 挂起/替换，测试 `named_parameters_hold_execution_until_filled` 通过） |
| LSP hover 槽位 | 评估结论：本仓高亮/补全为自研（sqlglot + 关键字表），未接 LSP | 已关闭（#21）；2026-10-24 用户新定：通用模式接入 LSP（python，诊断+补全+hover），SQL 模式维持自研内核，见任务 #54 |
| 执行上下文模型（对标 DBeaver） | 现状物理连接 / 事务 / 取消令牌按 `conn_id` 跨文档共享、全局单忙位串行；目标 Source 档 per-context 独立连接 + 独立事务 + 独立取消，**明确不做通用连接池**；Accelerated / Federated 本地会话维持现有复用键。分阶段：① 事务状态 UI 归属文档级 + 清偿四通道同根因回执竞态 → ② 队列按连接分组并发、取消按作业句柄 → ③ 引入 ExecutionContext 独立连接 + 生命周期 + 独立元数据上下文。方案 A（per-context，推荐）/ B（单连接 + UI 归属修正）/ C（池化，不推荐）与待拍板项见 [`../connection/execution-context-model.md`](../connection/execution-context-model.md) | 讨论定稿未开工（下一版本，0.2.4 不实现） |

## 三、历史面板（右 Dock）缺口（2026-10-22 已全部接线）

现状：`crates/editor/src/view/history.rs` + `crates/editor/src/history.rs`；
数据源 `engine::persistence::history_store`。引擎侧 `HistoryFilter` 七维
（db_type / connection_id / success_only / failed_only / start_time / end_time / keyword）
匹配逻辑齐全（`HistoryStore::filter_records`），但对外只暴露了 keyword 一维。

| 缺口 | 现状 | 接线结果 |
| --- | --- | --- |
| 过滤维度 | UI 只有关键词搜索框；`search_sql_history(keyword, limit)` 只包 keyword | 引擎加 `query_sql_history(filter, limit, offset)`（含 `to_public_record` 公共投影）；面板加成功/失败筛选（TabBar segmented）+ 库类型下拉（DropdownMenu） |
| 翻页 / 加载更多 | `PAGE = 200` 每次加载最新 200 条，无更多入口 | 面板维护 offset，满页时出「加载更多」（`load_more` 追加下一页） |
| 多选批量删除 | 只有行内单条删除 + 清空全部 | 单击行 = 勾选（`HashSet` 选中集 + `ListItem::selected`），「删除选中 (N)」按钮逐条删 |
| 右键菜单 | 无 | `ContextMenuExt`：复制 SQL（写剪贴板）/ 删除该条；双击行 = 重放（对齐 DBeaver 对象列表口径） |

> 交互口径变更：行点击原为**单击重放**，现改**单击勾选 / 双击重放 / 右键菜单**（为多选让路）。
> 测试：`view::history` 7 例 + `history::tests` 7 例全绿（新增成败筛选 / 库类型筛选 / 多选删除 / 加载更多）。

## 四、结果网格其它

| 项 | 现状 | 说明 |
| --- | --- | --- |
| ~~列宽持久化~~ | ✅ 已交付（2026-11-08）：会话 `result_column_widths` + `列名=宽` 编解码 + `persist_column_widths` 开关 | 换文档/重启按列名恢复；列名对不上的列回默认档 |
| analyze 路径 | 分析/引擎内结果无列类型也无注释 | `ResultSet` 无类型字段；P1 已按「无注释」如实处理（已知边界） |

## 五、工程与流程

| 项 | 现状 | 影响 / 处置 |
| --- | --- | --- |
| origin/main 推送 | ✅ **已推送（2026-11-10 用户授权）**：`git push origin main` = `9ce3c98e..fb380196`（161 个提交），推送后 `origin/main` 停在 `fb380196`、0 领先 0 落后。此前「只做本地合并、推送另排」的口径由用户本轮解除 | — |
| insight 线未提交（外部线） | 2026-11-08 复核：未提交只剩 `docs/architecture/insight/**`（1 处修改 + 6 个未跟踪），`crates/insight/*` / `plugin/*` 均已落库 | ✅ **不再阻塞**：`cargo test -p rds-workbench --lib --no-run` exit 0（2.07s，已编过）；用例本次未跑 |
| Cargo.lock 未提交改动 | 2026-11-08 复核 `git status` 不含 Cargo.lock | ✅ 已无改动 |

## 六、已完结（盘点确认无遗留）

高亮修复（sql/python/rust/rlang/log）→ 分析模式（内核接入 / 渲染分发 / cell 升级 /
串行队列 / 笔记级动作）→ CSV 表格 → 多文档恢复 → 补全缓存回落实时内省 →
值查看器 → 结果区高度持久化 → P0 列类型 → P1 字段注释 → 工具栏/状态栏
对齐 + 图标化 + 微标拆分 + 行号槽收窄 + 左裁修复 → 通用/SQL 模式对齐核对 →
历史面板缺口（过滤 / 加载更多 / 多选删除 / 右键菜单，2026-10-22）→
P2 结果网格增强之隐藏列 / BLOB 摘要 / 列统计 / 单行转置（2026-10-22 全量落地）→
DBeaver 式参数绑定（B16，2026-10-24 盘点确认已落地）→
补全菜单对齐 tusk 补丁（kind 字形/捕获色/前缀粗体）+ 补全替换起点修复
（2026-10-24，`e016754a` / `3035dc74`）。

### 状态栏专项收尾（2026-10-27）

| 项 | 处置 |
| --- | --- |
| 光标全文偏移占位 0（`cursor_offset`） | ✅ **已接入真实值 + 右段 `Ch N` 微标**（`45ba0edd`）：内核字节偏移经 Rope `byte_to_char_idx` 换算字符（大文件 O(log n)），与 Ln/Col 相邻 |
| host.rs 状态栏控件注释过期（「重设」残留） | ✅ **已修正**（交互控件清单 = 编辑模式/缩进/换行/编码/不可见字符/事务/中断） |
| 不可见字符「替换符号」渲染（VSCode `·`/`↹`） | ⛔ **内核不支持，不硬做**：`gpui-base input/editor/decorations.rs` 的 `RangeDecorationStyle` 仅 `Fill`/`Frame` 两种几何样式，`RangeDecoration` 只有 range/style/color，**无 replacement 字形能力**；当前 Fill 填充标注是内核能给的几何表达上限。待内核 decoration 支持替代字形后再接 |

> 注：host.rs 的 cursor_offset 接入与注释修正与 HEAD 已一致（并行线曾提交同款），
> 本次仅 status_bar.rs 的渲染段与测试断言为新增并单独提交。

## 建议优先级

1. ~~阻塞阶段②：队列按连接分组并发 + 取消按作业句柄（任务 #52，进行中）~~ ✅ 已提交 `7ac86854`（2026-10-24）
2. 补全缓存 MetadataCache TTL/generation（任务 #53）：代码已提交 `75c8bb07`；2026-10-24 收口 workbench 编译后 `cargo test -p rds-workbench --lib editor_completion` **12 测试全绿**（TTL 边界 / 时钟回拨 / 过期重载代际递增）——✅ 已验
3. #54 语义层（engine 四能力全部完成：`c7de3e06` 诊断 / `129eb656` hover / `d69a971f` 签名 / `2f90e066` 手册 / `1136862f` 跳转 + refs）——**editor 侧接线全部完成**：
   - ① 语义诊断 editor 层已接（`96be41a8`：`Request.dialect` + Catalog→CatalogTable + diagnostics 语义段 + 3 测试）；B 批目录注入端口已提交（`76b59ac1`：`EditorShared::set_catalog_snapshot` + scan 提交链带目录与方言 + `sql_dialect_for_document` 统一口径）——✅ **workbench 注入已闭合（2026-11-08 核证）**：`workbench/src/view.rs:887 ensure_catalog_pump`（1 s 一拍、复用补全 L1 目录）+ `:1203` 挂载；空目录 → 语义段跳过
   - ② SQL hover 已接（`cd23301e`：`lsp/sql_hover.rs` + `install_hover` 泛型化 + Sql 分支挂载，函数签名/中文可测；表/列列表随目录注入已有数据源，**列级展示效果待人工验收**）
   - ③ 函数手册 Dialog 已提交（C5：`function_manual.rs` + `FunctionManual` action + `Ctrl+Shift+M` + 工具栏书本按钮，597→602 测试全绿）
   - ③ 签名帮助已提交（C4：`signature_help.rs` + `SignatureHelp` action + `Ctrl+Shift+Space`，当前参数位高亮；「输入 `(` 自动弹」二期已接入：`host/mod.rs:642-651` 在 `InputEvent::Change` 上判 `auto_call`，模态 Dialog 打开时不抢）
   - ④ 跳转定义已提交（C6/C7：`lsp/sql_definition.rs` + `install_definition`，`rds://navigator` 由 workbench show_document handler 解析定位导航树）
   - ④ 收尾：✅ **已闭合（2026-11-08 核证）**——目录快照推送（`ensure_catalog_pump`）与 `rds://navigator` 定位（`view.rs:238 attach_jump`）均已在 workbench 接线；B1-B4 / C2 / C3 / C6 / C7 转人工验收
4. P3 钻取（下期）
5. **SQL 格式化增强（2026-10-28 用户定：优先级高）**——见「十、SQL 格式化增强」

## 十、SQL 格式化增强（2026-10-28，优先级高）——已实施（本线提交）

**现状（已盘点）**：主链路完整——工具栏「格式化」按钮 → `format_document`（选区感知，只格式化选区）→ `format::plan` → `crates/sql/src/formatter.rs`（多语句安全：切分→逐条排版→原位回填，一条失败不影响其它条）。**排版引擎 2026-11-22 已从 sqlglot `generate_pretty` 换成 `lax-sql`**（lossless，只调空白、不拒绝输入），详见 `../sql/sql-language-service-architecture.md`；本节的引擎相关表述以该文档为准，以下是当轮（2026-10-28）的历史记录。

**已落地（2026-10-28）**：
1. **格式化选项**：`engine/sql/formatter.rs` 新增 `KeywordCase{Preserve,Uppercase,Lowercase}` + `FormatOptions{keyword_case,indent_width}`（Default = preserve / 2）；`format_with_report` / `format_single` 签名加 options。**安全后处理**：关键字大小写复用 `highlight_spans` 的 `TokenClass::Keyword` 区间改写（字符串/注释/标识符天然不碰）；缩进宽度逐行重排行首 2 空格倍数（行首落入 String/Comment 保护区间的行不碰）。**kept_verbatim 逐字保留语义高于选项**。
2. **设置入口**：`settings` 三个新项——`editor.format_keyword_case`（Enum：preserve/upper/lower）、`editor.format_indent_width`（Number：2/4/8 预设）、`editor.format_on_save`（Bool 默认关）；model / lib / registry 全接线，设置页按 registry 自动渲染。
3. **保存时自动格式化**：`host.rs::on_save`（Ctrl+S）开头按 `format_on_save` 开关先格式化再落盘；`Self::format_options(cx)` 异常档位回退 preserve/2 不猜。
4. **边界（当轮）**：~~尾随注释会被 sqlglot 生成器丢弃~~、~~行宽重排 sqlglot-rust 不支持~~ —— 两条 **2026-11-22 随换 `lax-sql` 一并消解**（尾随注释保真、`lineWidth` 生效）。

**测试**：formatter 12 单测全绿（含关键字只改关键字、前导注释不改写、缩进含保护区不碰）；settings 契约除存量 `fold_open_keywords` 登记怪癖（Enum(&[]) 空候选 + 文本默认值）外全绿。

**缺口**（已解决）：
1. ~~无格式化选项~~ → 已实现 A/B（关键字大小写 + 缩进宽度）
2. ~~设置模块无格式化项~~ → 已登记三设置项（section editor / group "format"）
3. ~~保存时自动格式化~~ → 已实现 C（format_on_save 开关）

**2026-11-22 第二轮（排版换引擎，本线已提交）**：
1. **排版引擎换成 `lax-sql 0.3.0`**（dprint 生态 lossless formatter）：只调空白、**永不拒绝输入**
   → 行内 / 尾随 / 关键字之间的注释全部保真，**选区里的半截片段真正能排版**（此前的选区格式化
   被 sqlglot 解析门槛卡死，等于从未生效）。
2. **设置项 6 → 11**：新增 `line_width`（默认 120）/ `clause_style`（`expanded`）/ `new_line_kind`
   （`auto`）/ `ignore_node_comment_text` / `ignore_file_comment_text`，把 lax 的 `Configuration`
   能力全部释放到设置页；`keyword_case` 仍走 sqlglot 词法器（lax 词表只有 85 个通用词）。
3. **修掉换行符混排**：`rewrite.rs` 的 gap 规整原本硬编码 `\n`，与 lax 的 body 换行不一致；
   新增 `rewrite_statements_with_gap_nl`，`formatter` 按**整篇多数换行**算出具体换行符同时喂两边。
4. **保真兜底**：注释标记数 + 逗号数 + 行注释内逗号数三项签名比对，不一致整篇回退原文
   （实测 `select a -- 注释\n, b` 会被 lax 排成 `a -- 注释,`，逗号被行注释吞掉 → 必须拦）。
5. **行为变化（已知代价）**：不再有"解析不了、原样保留"，半截/无效片段也会被重排
   （`NOT VALID SQL` → `NOT\n  VALID SQL`）；`FormatReport.kept_verbatim` 退化为兜底计数。
6. **选区吸附到完整语句**：`support/format.rs::expand_to_statements` —— 与选区**相交**的语句
   首尾相接（跨两条就两条一起排），只落在语句之间空白时不吸；`clamp_range` 仍只做边界钳制。
   同时核证 **lax 没有 range API**（`lib.rs` 只导出整篇 `format_text`，`generation` 私有），
   所以"选中某段能格式化"始终是应用层切 slice 的功劳，不是引擎能力。

**2026-11-22 第三轮（运算符间距，带设置项）**：
1. **新设置项 `sql_format.normalize_operators`**（`label` = "运算符两侧补空格"），12 项里的第 12 项，
   **默认关**。它**不是** lax 能力（lax 只调结构性空白），是本地 token 后处理。
2. **规则**：白名单 13 项 `= <> != <= >= < > + - * / % ||`；`- + *` 按**前一个 token** 判一元/通配
   （无前 token / Keyword / Operator / `(` `[` `,` `.`）；只补不删（`a  =  1` 原样）。
3. **落点**：`formatter.rs::apply_options` 第 3 步（关键字大小写 → 逗号迁移 → 运算符），
   因前两步改过长度，执行前**重新取 `highlight_spans`**，字符从后往前插入。
4. **实测依据**（`probe_operator_tokens`，写规则之前先跑）：`<>` `!=` `<=` `>=` `||` `::` `->` `->>` `#>`
   `#>>` 各是一个 token；`@@version` 是两个 `@`；`count(*)` 的 `*` 前是 `(`、`select *` 前是 Keyword、
   `t.*` 前是 `.`；`select !a, ~a from t` **词法失败 → span 为空 → 后处理全部静默跳过**（已记入
   `../sql/sql-language-service-architecture.md` §7 #8）。
5. **测试**：3 条（15 条用例的形态矩阵、幂等、开关经整条 lax 链路生效）；`rds-sql` lib **226**、
   `rds-editor` lib **832**、`rds-settings` lib **47** 全绿。

**2026-11-22 第四轮（真实语料对拍，修两处非幂等）**：
1. **语料**：`crates/store/migrations` 的 **85 个**手写 DDL 迁移（CRLF、中文注释、事务、引号、索引、
   触发器），按 default / ops-on / all-on 三组 options 各跑"排两轮是否一致 + 保真签名"。
2. **缺陷一（上游）**：`lax 0.3.0` 行注释把行尾 `\r` 当注释文本，CRLF 输入每轮多一个 `\r`
   （修复前三组分别 **68 / 68 / 67**，85 个文件）。直连 lax 复现（无注释 / 块注释正常），sqlglot
   的行注释 span 不含 `\r` 给了判据 → 新增 `strip_line_comment_cr`，在喂给 lax **之前**删掉那个
   `\r`；修复后 `default` 0。
3. **缺陷二（我们自己）**：补空格把行撑过 `line_width`，第二轮的 lax 再折行（`\r` 修完后 ops-on
   仍剩 1 个 `011`）→ `format_single` 加不动点迭代（最多 2 轮，仅在 `affects_text()` 且
   `comma_style == Trailing` 时执行；首版无条件迭代把 `all-on` 从 1 恶化到 35，因 `leading`
   与 lax 折行方向相反）。
4. **最终数据**：`default` 0 / `ops-on` 0 / `all-on` 1（`005` 的 `leading` 固有摆动，不承诺幂等）；
   `sig_fail` 三组恒 0。新增 2 条永久测试（`crlf_line_comments_do_not_accumulate_cr`、
   `real_migration_fragment_is_idempotent`）。
5. **`dprint-ignore` 实测**：独立行生效、行尾不生效、块注释独立行也生效、只作用于紧跟的第一条
   （详见 `../sql/sql-language-service-architecture.md` §7.2）。
6. **设置页 hint 落文案**：节点忽略标记 / 整篇忽略标记两项写明"独占一行、紧贴语句上方（行尾不生效）"；
   逗号风格补"前导不承诺幂等"。
7. **复跑**：`rds-sql` lib **232** + 集成 **10**、`rds-editor --lib format` **33**、`rds-settings` lib **47**
   全绿；`cargo check` 三包零 error / 零 warning；`rustfmt --check` clean。

## 十一、高亮 token 自定义（2026-10-28 记录在案，优先级低于格式化）

**需求**：VS Code `editor.tokenColorCustomizations` 式——用户自定义「词 → token 类 / 颜色」。

**现状（已盘点）**：高亮三层全硬编码——① `engine/sql/highlight.rs::class_of`（TokenType 语义 + `TYPE_NAMES` 硬编码类型名表 + 函数启发式）；② `view/highlight.rs::token_name`（TokenClass → 14 个主题词汇，写死）；③ resolver = `theme.highlight_theme`（查 `rds-theme.json` highlight.syntax）。**无配置入口**。

**内核能力（已查证）**：`HighlightStyleResolver`（gpui-base `highlighting.rs:13`，`fn style(&self, name) -> Option<HighlightStyle>`）是应用侧 trait，`InputEditorStyle.highlight_styles: Arc<dyn HighlightStyleResolver>` 可任意提供——**支持包一层用户覆盖 resolver**（默认查主题 + 命中覆盖表先返回覆盖值）。

**方案（A+B）**：
- A 词级分类表：设置 JSON 声明「词 → token 类」，引擎 `class_of` 前先查覆盖表（TYPE_NAMES 同级数据驱动）
- B 颜色覆盖：设置声明「token 名 → 色值」，resolver 包一层用户覆盖表
- 新增 token 类（TOKEN_NAMES + 资产项）机制已成熟（14 项就是那么扩的）
- scope 级匹配（「字符串里的关键字」）需 token 携带 scope 链，大工程，**不做**

## 七、文档残留（#54 相关，2026-10-24 已核实清理）

> 原表列 4 处（editor-dev-plan L29/L30/L199、README L86、prototype L601）经逐一核实：
> L29/L30 是 2026-09-18 的**历史日志**（转译「静默丢第二条」为当时发现的准确过去时叙述，保留）；
> prototype L600/L603 是当时 grep 操作的**历史记录**（含版本号，保留）；README L86 无相关措辞（行号已漂移）。
> 实际过时残留仅 1 处，已改：

| 位置 | 内容 | 处理 |
| --- | --- | --- |
| `README.md` L417 | 「sqlglot-rust 0.10.29（精确锁定）」 | ✅ 已改为 0.10.33 并补「SQL 语义层（optimizer）」用途 |

## 八、内核能力释放（2026-10-27，A1/A2/B2/B3/B4）

对照 vendor `gpui-base/src/input/` 能力面 vs `crates/editor/src/` 使用面盘点后，
用户拍板「释放全部能力、AI 置灰、1~4 项都实现」，本轮落地：

| 项 | 内容 | 落点 | 状态 |
| --- | --- | --- | --- |
| A1 | 代码操作（code_action_providers） | 新建 `lsp/sql_code_action.rs`（自研动作 ADD_WHERE/ADD_LIMIT 挂内核槽位）+ `lsp/bridge.rs` LSP 版转发 + host.rs 三分支接线（Sql / Lsp / None） | ✅ 3 单测全绿 |
| A2 | 文档颜色（document_color_provider） | 新建 `lsp/document_color.rs`：SQL 十六进制字面量 `#rgb/#rrggbb/#rrggbbaa` 色块；SQL 分支挂、通用 LSP 分支不挂（避免语言服务重复报色） | ✅ 4 单测全绿 |
| B2 | 编辑器正文右键菜单 | 新建 `view/editor_menu.rs`：能力位 → 中文菜单项纯函数（剪切/复制/粘贴/全选/转到定义/代码操作）；host.rs `Editor::context_menu` 定制（覆盖 Input 自带英文默认菜单），能力位从内核实体读（is_editable / selected_range / lsp providers） | ✅ 5 单测全绿 |
| B3 | 软换行开关（set_soft_wrap） | 设置模块加 `editor.soft_wrap`（默认 true，与内核一致）；render 权威同步点比对缓存后同步内核；设置页自动出开关（registry spec 驱动） | ✅ settings 35 全绿 |
| B4 | 语言编辑规则（set_language_config + 开关） | ① 设置模块加 `editor.auto_close`（自动闭合括号/引号）+ `editor.smart_indent`（智能缩进），render 同步 `set_auto_close`/`set_smart_indent`；② 新建 `lsp/language_config.rs`：`set_language_config("sql", …)` 注册 SQL 括号/引号配对；③ 主编辑器按高亮类型设语言键（`editor_language_key`：Sql→sql / Python→python / … / CSV/Log→空），cell 编辑器已用 `as_key()` 自动吃到 | ✅ 2 单测全绿 |
| B1 | Inline Completion（AI 置灰） | 设置模块加 `editor.inline_completion`（**disabled 置灰** + 默认关 + hint「能力已预留，放开后立即生效」）；`SettingSpec` 新增 `disabled` 字段、设置页 Bool 开关渲染为禁用态；model/lib 全接线（放开 disabled 即用，无需改设置侧）。**行为层天然置灰**：内核 `CompletionProvider::inline_completion()` 默认返回空数组，未挂任何 AI 源，恒不产出建议 | ✅ 已落地（随并行线 `56404b36` 提交落库；代码为本线所写，提交信息为并行线「布局设置项完整实现」） |

已知取舍（记录，不硬做）：

- **SQL 的 `not_in([String, Comment])` 已生效（A 方案，2026-10-27）**：syntax context 原只来自
  全局 `LanguageProvider`（gpui-component 查 tree-sitter grammar registry），本仓 SQL 走自研
  词法不注册 grammar → `context_at` 恒 `Code` → 字符串/注释内引号仍配对。**A 方案**（见下节）
  以 vendor patch 注册点 + 自研 provider 解除此取舍，`lsp/language_config.rs` 无需装 grammar。
- `view/mod.rs` 的 `indent_dialog` / `invisible_dialog` 模块注册属并行线（缩进/不可见字符），
  未随本线提交。

### A 方案：SQL 语法上下文自研封装（2026-10-27 落地，commit 见本线提交）

- **动机**：不装 tree-sitter-sql（避免「内核 grammar 理解 vs 自研 sqlglot 理解」两套偏差；2026-12-01 刀 1 起 `tree-sitter-sql` 已编入但**只作 >1 MB 兜底**，SQL 上下文仍走本 provider），
  字符串/注释判定**收口到自研词法器**，与高亮同源。
- **落地**：① vendor patch `gpui-component/input/syntax_context.rs` 新增
  `register_syntax_context_provider`（自定义 provider **优先于** tree-sitter grammar；
  `input/mod.rs` re-export，diff 备份 `tools/_archive/` 或 `.rds/tmp/patch-081/`）；② engine
  新增 `context_kind_at`（与 `highlight_spans` 共用同一 `Tokenizer`：行注释 `start..=end` 算
  Comment、块注释/字符串闭合后 Code、词法失败不猜 → Code）；③ editor 新建
  `lsp/sql_syntax_context.rs::SqlSyntaxContext` 实现内核 `SyntaxContextProvider`，
  `language_config::install` 注册 `"sql"`。
- **附带修复**：签名帮助 `current_call` 排除字符串/注释内的调用括号（判定 `open_at` 处上下文
  而非光标处，`SELECT 'substr('` 不再误弹）。
- **已知边界**：未闭合字符串（词法失败）整体 Code——签名帮助可能临时误弹，补上闭合引号即正确。

## 九、未决项（不编造，记录现状）

- ~~AGENTS.md 标「GPUI-kit 0.8.x」而 vendor / 代码按 0.7.1~~：✅ **口径已升到 0.9.0（2026-11-08 复核）**——`Cargo.toml` / `Cargo.lock` / `vendor/{gpui-base,gpui-component}` 全为 **0.9.0**、`gpui-pre` **0.3.11**（`../ui/gpui-kit-0.9.0-upgrade-report.md` §2）；`Cargo.toml` 用 `gpui-kit = { version = "0.9.0", features = ["gpui-fast"] }`。AGENTS.md 的「GPUI-kit 0.8.x」已同步改为 0.9.x；其「本地索引覆盖 0.7.1–0.8.0」逐版本枚举**未能从仓库内证实**（索引属工具侧），故未动该句
- 执行上下文模型（DBeaver per-context 独立连接）：讨论定稿未开工（0.2.4 不实现，见 `../connection/execution-context-model.md`）
- ~~列宽持久化~~：✅ 已交付（2026-11-08，落会话 `result_column_widths`，受 `result_panel.persist_column_widths` 开关控制）
- analyze 路径结果无列类型/注释（`ResultSet` 无类型字段，已知边界）
- 函数手册官方文档 URL：workbench 按「引擎+函数名」生成（真实环境验证后定）
- 列类型进目录后 hover 补类型：`annotate_types` 现多数表达式返回 Unknown，暂不做

## 十二、书签与折叠（2026-11-08 盘点）

**已交付基线（勿当缺口）**：v1——工具栏 `editor-bookmarks` 按钮（三模式通用）+ 右键
「添加书签/说明…」（`AddBookmarkNote`）+ 快捷键（`Ctrl+Shift+B` / `F8` 下一 / `Shift+F8` 上一）
+ 说明对话框 + 跳转（`jump_to_line`）+ sidecar 落盘；v4——书签管理器浮层
（`open_bookmark_manager`）：搜索定位框内嵌「全部 / 书签 / 折叠」类型按钮（`Input::suffix` +
`ButtonGroup`）、三栏列表（行号 ｜ 徽标+说明 ｜ 编辑 / 删除图标）、**双击行跳转**、空态区分
「无书签 / 过滤后无匹配」；工具栏图标固定 `IconName::Bookmark`（`23d6397d`，函数手册保持
`BookMarked`）。数据口径：`file_meta::Bookmark { line, label }`（1 起）；徽标判据
`label == 行号`；折叠无说明不记录、书签空说明如实保存（`apply_bookmark_label`）。

| 优先级 | 项 | 现状 / 缺口 | 状态 |
| --- | --- | --- | --- |
| 高（阻塞） | **gutter 书签入口 5 项**：① 已标记行常显书签轮廓 / 带横线书签 ② hover 淡色 + 单击切换 ③ Shift+单击弹说明 ④ 有说明的折叠行：箭头常显 + 箭头下方一道横线（「无说明」的可折叠行仍只在 hover / 当前行 / 已折叠时才显箭头）⑤ 指针停在有说明书签行时显示说明气泡（设置 `editor.bookmark_hover_note` 可关） | **已按授权改 vendor 落地（2026-11-08；第一轮 4 项 + 第二轮按像素验收反馈调整）**：内核 `vendor/gpui-base/src/input/base/state.rs` 的 `GutterMarker{line, kind, note}`（`note: SharedString`，空串 = 无说明；`Ord/PartialOrd` 只按 `(line, kind)` 比较，`set_gutter_markers` 仍按 `(line,kind)` 排序去重）；`GutterMarkerKind{Bookmark,BookmarkNote,FoldNote}` + `set_gutter_markers` / `gutter_markers` + 上报事件 `InputEvent::GutterMarkerClick{line,shift}`（切换 / 弹框语义留在应用层）。`element.rs`：书签列移到 gutter **最左**（`GutterMarkerLayout.column_width`，`marker_column_x = origin_x`，行号文本整体右移一列）；`layout_line_numbers` 仅在 markers 非空时留宽 18px、图标 13px，**无标记时列宽 0 且 hitbox 零宽**（不吞行号点击、未用书签的编辑器行号栏宽度不变）；折叠说明改为「箭头下方一道横线」（`GUTTER_FOLD_NOTE_UNDERLINE_WIDTH 9` / `HEIGHT 1.5`，画在箭头 hitbox 内不占新空间，`FoldIconLayout.fold_note_rows` 让该行箭头常显），原 9px 笔形角标 SVG 已删；悬停说明 `HoverNote`（`shape_line` 截断到 `GUTTER_NOTE_POPOVER_MAX_WIDTH 420px` 并补 `…`、内边距 6/3、画在书签列右侧该行下方、半透明底 `fill`）；hover 已标记 0.5 / 未标记 0.3，点击 `cx.stop_propagation()` 后上报。editor 侧：`view/host/bookmarks.rs::push_gutter_markers`（1 起→0 起，判据 `label == 行号`，有说明同时附 `BookmarkNote` 与 `FoldNote` 并下发同一 `note`；设置关掉时下发空串）+ `on_gutter_marker_click`（Shift → 说明框，否则切换）；`view/host/mod.rs` 订阅分派 + `editor_bookmark_hover_note_or_default` 读取包装；`view/host/render.rs` 新增 `show_bookmark_hover_note` 缓存比较 → 重新投影。设置 crate 全链新增 `editor.bookmark_hover_note`（`model/editor.rs` 字段 + 默认 true / `registry` Slot + slot_for + slot_kind(Bool) / `service/editor.rs` apply_slot + `bookmark_hover_note`/`set_bookmark_hover_note` / `service/mod.rs` by_key 分发 + value_by_key / `registry/entries/editor.rs` 登记项，设置页用 Switch）。测试：`crates/editor/src/view/tests/bookmarks.rs` 3 例（标记与说明投影、单击 / Shift 分派、设置关闭后说明不下发） | ✅ 已实现并人工验收（2026-11-08 用户回「验证基本没有问题」） |
| 中 | **折叠末行收起（统一 `end+1`）** | 内核 `fold_map.rs::rebuild` 只藏 `[start+1, end-1]`（首末行都强制可见），所以 `SELECT (` 折起来后 `)` 还挂着、`SELECT / a / b` 折起来 `b` 还挂着。用户口径：**不动内核**，在候选侧加一——`crates/editor/src/support/fold.rs` 的 `FoldSpan.end_line` 记**块真实末行**，`kernel_end_line()` 统一返回 `end_line + 1`，`view/fold.rs::to_kernel` 走它：内核因此藏 `[start+1, end]`，**两类块都只留首行**（`(`…`)` / `CASE`…`END` / 多行注释 / 缩进块最后一条内容行一起收起，对齐 VS Code）。缩进块末行恰是文档最后一行时也安全（内核 `rebuild` 越界兜底、`line_start_offset(end+1)` 落回文本末尾）。另：同起始行只发一条并留**范围最大**者（内核 `set_candidates` 的 `dedup_by_key(start_line)` 只留一个，否则折一次能收几行取决于排序） | ✅ 已实现并人工验收（2026-11-08 用户回「ok，没有问题了」；`3cdf651f`） |
| 中 | 书签行号漂移不校正 | **已在 `8234474b` 实现，本轮只校准记录**：`view/host/bookmarks.rs::adjust_bookmarks_for_edit` 在 `InputEvent::Change` 里 `take_last_edit_delta`（vendor 私有 patch）→ `support/bookmark.rs::adjust_for_edit` 按「区前不动 / 区内锚到首行 / 区后整体平移」改书签并回写 sidecar；本轮补端到端用例 `bookmarks_follow_an_inserted_line`，并修掉 `bookmarks.rs:61` 那句已过时的「暂不校正」注释。原证据（`:61` 注释）已不成立 | ✅ 已实现（记录已校准） |
| 中 | 标签方案 B / C | 现只有 A「说明即标签」（`#tag` 约定，schema 与 sidecar 零变更）；B = 结构化 `tags: Vec<String>`（需 schema + sidecar 迁移）、C = 全局 Tag System（远期） | 待排期 |
| 低 | 行内悬停信息 + 设置开关 | 用户口径「跳转后鼠标位于当前行时显示信息，设置可关闭」。已交付：指针停在有说明书签 / 折叠行时出说明气泡，设置 `editor.bookmark_hover_note` 可关（随 gutter 5 项，`8234474b`）；**跳转后自动弹出已实现（2026-11-08，`set_gutter_note_pin`，见 §15.10）**——书签管理器双击与 F8 落地即显示该行说明，指针一动不动也可见。仍缺：hover 气泡无 300ms 延迟（`gutter_hovered_row` 当帧计算，实现路径见 §15.10 末） | 自动弹出已交付；延迟待排期 |
| 低 | 书签交互无自动化测试 | headless 下对话框按钮点击分发不可靠（`simulate_click` 单独跑能中、全套跑中不了），只断言 `debug_bounds`；双击 / 编辑 / 删除靠人工验收；gutter 的 hover 淡色与图标像素亦无自动断言 | 已知限制 |

## 十三、SQL 三执行通道（2026-11-08 核证）

| 通道 | 入口 → 动作 | 状态 |
| --- | --- | --- |
| 快捷键 | `Ctrl+Enter` → `ExecuteSql` → `execute_preferring_selection`；`Ctrl+Shift+Enter` → `ExecuteAll` → `run_all`（`app/main.rs:268-272`） | ✅ 通 |
| 工具栏 | `editor-exec-run` / `editor-exec-all` / 执行位置族 5 项（`ExecMenuKind::ALL`，`exec/target.rs:442`）/ `editor-explain` | ✅ 通 |
| 宿主 | workbench `request.run` → `run_all` | ✅ 通 |

核心提交线唯一闭合：`execute` → `execute_labeled`（守卫拒绝留痕）→ 提交 → `ensure_exec_pump`
（`exec/pump.rs:12`）→ `drain_exec_results` 回填（`exec/pump.rs:93`）。

**唯一接通缺口**：右键菜单没有 SQL 执行项——`view/editor_menu.rs:65-107` 只有剪切 / 复制 /
粘贴 / 全选 / 添加书签说明 / 转到定义 / 代码操作。

## 跨 crate 指针：结果面板（rds-result-panel）

结果面板遗留清单在 [`result-panel-handoff.md`](result-panel-handoff.md) §2.4，本模块不重复维护。
2026-11-08 复核补一条更正：**「行级叠加层收尾」的 A2 依赖已解除**——事实档载体与构造链已交付
（`store/store.rs` 的「A2 事实档状态」槽位 + `FactFrame` 合并/降级；外部线 `7a9afb5c` 确认
「内存档/表档构造走 A2/B 批已交付链」）；剩余缺口是**渲染期尚未消费事实档**（注释「渲染第一期
不读它」）与行级叠加收尾本身。

## 文档漂移更正（2026-11-08，调用链核对）

以下声明仍以「遗留 / 未实现」措辞存在于代码注释，实际调用链已闭合；本批同步修正注释措辞：

| 位置 | 旧声明 | 实际情况 |
| --- | --- | --- |
| `view/host/toolbar/render.rs:408` | 【遗留】Markdown「预览 / 源码」切换 | 已闭合：`render.rs:160` 挂载 → `toggle_markdown_preview` → `editor_body.rs:28` 渲染 `TextView::markdown` |
| `core/model.rs:124` | 「笔记级动作当前未实现」 | 已闭合（2d）：`view/host/notebook.rs:315/338/378` 会话切换 / 全部运行 / 重启 + 工具栏挂载 |
| `view/signature_help.rs:12` | 「输入 `(` 自动弹」留二期 | 二期已接入：`host/mod.rs:642-651`（`InputEvent::Change` + `auto_call`，模态不抢） |
| `view/widgets/status_bar.rs:79` | 【2b/遗留 #14】脚本文件类型段 | 已接入，测试 `status_bar_shows_the_script_file_type_segment_in_general_mode` |
| `lib.rs:57` | 「其余控件（格式化 / 历史 / 更多 / 执行位置）未实现就不放」 | 已落地：「⋯ 更多」含方言转译 / 执行计划（`format.rs:91`），执行位置族 5 项在工具栏 |
| `result-panel-handoff.md:100` | 「列序拖拽 UI 未接线」 | 外部线 `7a9afb5c` 已删该条（五段链路闭合） |

## 十四、本轮技术债清除（2026-11-08）

| 项 | 缺口 | 处理 | 状态 |
| --- | --- | --- | --- |
| Toolbar 埋点刷日志 | `view/host/toolbar/render.rs` 每帧一条 `tracing::info!`，光标闪烁每 0.5s 出帧 → 启动 13 秒积 93 行 | 改 `static TOOLBAR_TRACE: std::sync::Once` + `call_once`，只记首帧一次，无运行时成本 | ✅ 已清 |
| `rds-mock` 两条 warning | ① `mock_view/mod.rs` `use crate::history::{self, …}` 的多余 `self`；② `pub(crate) fn spawn_history` 收私有 `HistoryTask`（`private_interfaces`） | ① 去掉 `self`；② `HistoryTask` 提 `pub(crate)` 并注明白为何不留在私有 | ✅ 已清 |
| `generators` 测试是孤儿 | `144c4c0b` 拆文件时把内联 `mod tests` 提成 `crates/mock/src/generators/tests.rs`，却没在 `generators/mod.rs` 声明；同时 `text.rs` 末尾留着指向不存在 `generators/text/tests.rs` 的 `#[cfg(test)] mod tests;` → `cargo test -p rds-mock --lib` 自那时起 `E0583` 编译失败，**69 个生成器用例从未跑过**（`cargo check` 不带 `--all-targets` 不编译 `cfg(test)`，所以 workspace check 一路绿灯） | `mod.rs` 补 `#[cfg(test)] mod tests;`（附原因注释）、删 `text.rs` 断链与文件末尾多余的模块闭合括号；`cargo test -p rds-mock --lib` 首跑 243 例 | ✅ 已修，243 passed |
| 类型不匹配警示用例走错入口 | `column_dialog_shows_type_mismatch_warning` 用「换生成器」触发警示，但 `apply_generator_config_to_draft` 会顺带把 `data_type` 同步成生成器产出类型 → 恒不匹配；真实触发是「改类型下拉、生成器不动」 | 把下拉回调抽成 `MockDetailView::select_column_type`（UI 与用例同一入口），用例改走它 | ✅ 已修 |

## 十五、全模块遗留盘点（2026-11-08，调用链核对）

盘点口径：文档声明 + 代码内 `暂不/后续/尚未/未实现` 声明（58 处）+ 设置项消费核对
（`settings/registry/entries/editor.rs` 17 个 `editor.*` key 逐个回 `crates/editor/src` 查消费）。
任一条按**调用链五段**（定义 → 生产者 → 通道 → 宿主消费 → 落盘/回放）核对，缺一段才算真遗留。

边界：本表只记**代码侧调用链缺段**。gpui-kit 0.9.0 + gpui-fast 合并后需要**人工目视**验收的 8 项
（判的是"画面有没有"，自动化观察层读不到）记在 `../ui/ui-todo.md` §五，不进本表；`rds-editor --lib`
的两条已知失败用例（`legacy.rs:58`、`notebook_win.rs:347`）见 `../ui/gpui-kit-0.9.0-upgrade-report.md` §12。

### 15.1 真遗留（调用链缺段，带证据）

| 优先级 | 项 | 缺在哪一段 | 证据 |
| --- | --- | --- | --- |
| **高** | **折叠候选的后台路径不吃 `editor.fold_open_keywords` / `fold_close_keywords`** | 生产者：`Job` 无关键字字段，`run()` 写死默认表 | ✅ **本轮已修，见 15.4**。原证据：`support/scan.rs:88-97`（`Job{revision,text,channel,scope,catalog,dialect}`）、`support/scan.rs:236-242`（硬编码 `CASE,BEGIN,IF,LOOP,WHILE,FOR,REPEAT` / `END`）；消费在 `view/host/exec/pump.rs:98-105`（`fold::refresh` 覆盖候选）。前台正确口径：`view/host/render.rs:49-55`（设置→shared）+ `view/host/ops.rs:420-431`（`sync_fold`→`fold::install`）。**原后果**：改设置后首帧正确，编辑一次即被后台候选覆盖回默认关键字（设置静默失效） |
| 高 | 右键菜单无 SQL 执行项 | 宿主消费分支：`menu_entries` 无执行条目 | ✅ **本轮已修**，见 15.5。原证据：`view/editor_menu.rs:63-110`（只有剪切/复制/粘贴/全选/添加书签说明/转到定义/代码操作） |
| ~~中~~ | ~~书签行号漂移不校正~~ | 回放：sidecar 行号**会**随编辑平移（方案 A 已实现，`8234474b`；本轮补端到端用例） | `view/host/bookmarks.rs:149`（`adjust_bookmarks_for_edit`） |
| 中 | 分析模式逐单元补全未装 provider | 装配：cell 编辑器只建实例不装 provider | ✅ **补全已修（15.8）、诊断已修（2026-11-09，见 15.14）**。原证据：`view/host/notebook.rs:44-49`（`EditorState::new(..).language(..)` + `set_value`，无 completion / diagnostics）；`completion::install` 仅两处主编辑器（`view/host/mod.rs:633`、`view/host/session.rs:498`）。逐单元诊断的落点：`view/cell_diagnostics.rs`（新增）+ `ensure_cell_editor` 首帧与 Change 后重建 |
| 中 | 标签方案 B（结构化 `tags`）/ C（全局 Tag System） | 数据层：现只有 A「说明即标签」 | §十二 |
| ~~低~~ | ~~跳转后自动弹说明~~ / ~~hover 300ms 延迟~~ | ✅ **两条都已修（2026-11-08）**：跳转后自动弹说明 = 内核「跳转 pin」（`set_gutter_note_pin`，`jump_to_line` 落地即 pin 给内核），见 §15.10；hover 300ms 延迟 = 内核 `gutter_hover_note_since` 跨帧计时 + `request_animation_frame` 推帧，见 §15.13 | 原证据：`jump_to_line` 不回传行号；`gutter_hovered_row` 当帧计算 |
| 低 | 修饰符高亮未映射（readonly / deprecated） | 渲染：主题侧无对应 token | `view/highlight.rs:217` |
| ~~低~~ | ~~脚本执行超时不可配~~ | ✅ **本轮已修（2026-11-08）**：设置项 `editor.env_timeout_ms`（默认 60000，1000–3600000）+ 超时随 `ScriptRequest::timeout_ms` 进执行线程，见 §15.9 | 原证据：无 `editor.env_timeout`；`ports/editor_env.rs` 只有写死常量 |
| 低 | R 内核单元占位（只有语言标签） | 执行端：无 R 解释器 | `notebook/cell.rs:49` |
| 下期 | P3 钻取关联数据（右键值→查关联表） | 入口：菜单未接 | §一（用户明确下期） |
| 下一版本 | 执行上下文模型（per-context 独立连接/事务/取消） | 整体未开工 | §二 + `../connection/execution-context-model.md` |
| 记录在案 | 高亮 token 自定义 A+B | 配置层：无入口 | §十一 |
| 已排除 | 不可见字符替换字形 | 内核 `RangeDecorationStyle` 无 replacement 字形 | §六（⛔ 不硬做） |
| 已排除 | 三通道 `尚未接入 / 尚未注册外部源` 文案 | 设计如此（宿主没注入端口就如实报不可用） | `exec/channel.rs:59/278`、`view/host/render.rs:555` |

### 15.2 文档漂移（声明仍写「未实现」，调用链已闭合）—— ✅ 已全部修（2026-11-08，逐条处置见 §15.11）

| 位置 | 旧声明 | 实际情况 |
| --- | --- | --- |
| `lsp/mod.rs:19` | 「其余 hover / definition 等 provider 槽位暂未实现」 | 已实现并挂载：`lsp/sql_hover.rs`（`view/host/session.rs:503-506`）、`lsp/sql_definition.rs`（工具栏/右键「转到定义」）、`lsp/sql_code_action.rs`、`lsp/document_color.rs` |
| `view/analysis.rs:9`、`:520` | 「单元正文按纯文本渲染，编辑内核复用属后续」 | 已复用内核：`analysis.rs:273-300` 挂 `Editor::new(&editor)`（定高 + 中文右键菜单）；纯文本只剩 `when_none` 回退分支（`:260-272`，编辑器实例没建出来时） |
| `view/host/notebook.rs:28` | 【遗留 #10】「为一个单元确保内核编辑器实例存在」 | #10 已交付，措辞应改 |
| §五 | insight 未提交阻塞 workbench 整包测试 | `cargo test -p rds-workbench --lib --no-run` exit 0（2.07s） |
| §九 | AGENTS.md 0.8.x 与 vendor 0.7.1 口径未确认 | 全链 0.8.1（`Cargo.toml` / `Cargo.lock` / `vendor`），AGENTS.md 正确。**盘点当日晚间已升 gpui-kit 0.9.0 / gpui-pre 0.3.11**，见 `../ui/gpui-kit-0.9.0-upgrade-report.md` |

### 15.3 优化点（不影响可用性）

| 项 | 观察 | 建议 |
| --- | --- | --- |
| 折叠候选算两遍 | 前台 `sync_fold`（`fold::install`，全文）与后台 scan（`fold::spans`，全文）各算一次；后者每编辑一拍 | **关键字已贯通（15.4 已做）**；"后台成为唯一候选来源、前台 install 只在设置/模式/换文本变化时跑"**未做**（会改候选刷新时机，等折叠区人工验收完再动） |
| 设置项消费面已核 | 17 个 `editor.*` 除 `inline_completion` 外都有代码消费；`default_line_ending` / `default_tab_size` / `default_hard_tabs` 在新文档创建时读（`view/host/mod.rs` 的 `apply_editor_defaults`） | `inline_completion` 是**刻意置灰**（B1 预留），放开 `disabled` 时必须同步接 provider，否则即静默失效 |
| 大文件 | ✅ `ports/editor_exec.rs` **已拆（2026-11-08）**：2058 行 → `ports/editor_exec/` 8 个文件（`mod.rs` 128 / `conn.rs` 83 / `accel_exec.rs` 102 / `federation.rs` 384 / `runner.rs` 741 / `convert.rs` 83 / `history.rs` 45 / `tests.rs` 532），最大块从 2058 降到 741。✅ `quick_open/model.rs` **已拆（2026-11-08）**：1299 行 → `quick_open/model/` 6 个文件（`mod.rs` 26 / `types.rs` 220 / `groups.rs` 241 / `sources.rs` 131 / `scoring.rs` 113 / `tests.rs` 588），最大块从 1299 降到 588。✅ `view/dialogs.rs` **已拆（2026-11-08）**：1303 行 → `view/dialogs/` 9 个文件（`mod.rs` 83 / `confirm.rs` 221 / `analysis_sql.rs` 65 / `value_preview.rs` 77 / `bind.rs` 92 / `connection_picker.rs` 199 / `schema_picker.rs` 210 / `bookmarks.rs` 298 / `picker_tests.rs` 95），最大块从 1303 降到 298。✅ `view/host/mod.rs` **已拆（2026-11-08，实测 1478 行——本节旧记的 1366 已过期）**：1478 → 留在 `mod.rs` 668（模块文档 + 导入 + `PendingExport`/`PendingBind`/`EditMode`/`EditorStatusSnapshot`/`EditorHostEvent`/`EditorHostPanel` 结构定义 + 子模块声明 + 构造以外的 impl 方法 + 尾部 re-export）/ `construct.rs` 645（`EditorHostPanel::new` 那一个 636 行单体，独立 `impl` 块）/ `settings_defaults.rs` 180（15 个「设置 → 行为」读取辅助，全部 `pub(crate)` 并由 `pub(crate) use settings_defaults::*;` 转出，调用点零改动），最大块从 1478 降到 668。**四处大文件全部拆完** | 沿 `view/host/` 已验证的按域拆分惯例切完。`editor_exec/runner.rs`（741）与 `model/tests.rs`（588）已到无痛上限：`impl QueryRunner for EngineQueryRunner` 同一类型只能有一个 trait impl 块，**不能再按方法拆文件**；单文件用例要再降得按域拆 `tests/` 目录——两者都属改结构，不再是无损搬运 |
| 大文件拆分纪律 | 四批拆分实证：目录化后模块路径不变（`ports::editor_exec::attach` / `quick_open::model::Row` / `view::dialogs::open_close_confirm` 等对外签名零改动）；子模块里同名 `mod accel` 会与 `use engine::duckdb::accel` 撞车（E0255），须改名 `accel_exec`；`use` 经 `use super::*` 被后代模块使用**不会**报 unused（`dialogs/mod.rs` 一份统一导入供 8 个子文件共用、`host/mod.rs` 一份供 `construct.rs` / `settings_defaults.rs` 共用，均零 warning）；`view/host/mod.rs` 拆出 `construct.rs` 后仍是同类型多处 `impl EditorHostPanel` 块（合法，`new` 独占一块） | 后续拆包按此八条走：① 不动对外路径（`pub use` 子模块通配，别逐个枚举）；② 子模块名避开外部 crate 同名；③ inherent 方法跨文件调用一律 `pub(crate)`；④ 用例要跨文件访问结构体私有字段时**字段也要 `pub(crate)`**（只提方法不够：读字段报 E0616、直接 struct literal 构造报 E0451，两批才全暴露）；⑤ 批量 `Replace("    X: T,")` 会误伤函数形参——同一名字常在 `fn new(..)`/`open_xxx(..)` 的形参里也出现，改完必须 grep 逐处确认；⑥ 搬走 `impl` 内的一段方法时 **`impl` 头跟着搬、留在原处的部分各自补一行 `impl` 头**（否则 `unexpected closing delimiter`）；⑦ 切片按 1-based 闭区间核对末行是不是 `}`（少取一行就 `unclosed delimiter`）；⑧ 新子文件必须有 `use super::*;`，父模块的导入到不了子模块（缺它一片 `cannot find type` E0425/E0433）。**`view/host/` 还剩七块 500 行以上**（2026-11-09 实测，旧记的 848/782/645 已随 §15.14/§15.15 增补漂移）：`render.rs` 833 / `session.rs` 759 / `notebook.rs` 715 / `toolbar/render.rs` 648 / `construct.rs` 633 / `mod.rs` 632 / `format.rs` 561，都属"单一职责但行数大"，要再降得拆方法体（属改结构，见 §16.2 B4） |
| `view/signature_help.rs:17` | 「DBeaver 式完整目录留给后续」 | 已有 C5 函数手册 + #54 B 目录注入，复核这句是否还成立 |

### 15.4 本轮已修（2026-11-08，15.1 第 1 条）

**折叠关键字贯通后台扫描**（`crates/editor` 内 2 文件）：

- `support/scan.rs`：新增 `FoldKeywords { open, close }`（`defaults()` 与 settings 默认同值；
  `Default` 刻意取内置表而非空表——空表会让扫描一个块候选都不给）；`Job` 增加 `fold_keywords`
  字段；`run()` 删掉硬编码关键字表，改用提交时带进来的值。
- `view/host/exec/scan.rs::submit_scan`：从 `shared.fold_open_keywords()` / `fold_close_keywords()`
  取设置值（与前台 `sync_fold` 同一份 shared，同源），随 `Job` 进扫描线程。
- 新增用例 `the_scan_uses_the_fold_keywords_it_was_given`：同一段 `WHEN … END` 文本，
  默认口径 0 个块候选、自定义口径 1 个 `(0, 2)` 候选，钉住"后台真的吃了设置"。
  **选词注意**：`fold::spans` 只在词法归 `Keyword` 的 token 上判块，`DO` 这类词会落进
  `Identifier`，写这类用例必须用真关键字。

验证：`cargo check -p rds-editor --all-targets -j 1` → 0；`cargo test -p rds-editor --lib -- --test-threads=1`
→ 758 passed / 2 failed / 1 ignored（两条失败即本节开头边界里记的基线）；`cargo test -p rds-workbench --test ui_contract` → 9 passed。

**附带修复**（不在本模块范围，但阻塞 `--all-targets` 编译）：vendor `gpui-base` 的
`text/node.rs` / `test_support.rs` 仍按 `Rc::as_ptr(window.text_system())` 取身份指针，而
gpui-pre 0.3.11 起 `text_system()` 返回 `&Arc<WindowTextSystem>` → E0308，必须改 `Arc::as_ptr`。

**未做（有意）**：前台/后台候选双算的合并（会改候选刷新时机，等折叠区人工验收完再动），见 15.3 第 1 条。

### 15.5 本轮已修（续）：右键菜单执行项（15.1 第 2 条）

**改法**（`crates/editor` 内 3 文件）：

- `view/editor_menu.rs`：新增 `MenuExec`（`Hidden` / `Ready` / `Unavailable`）——内核
  `EditorState` 不知道文档模式，执行项能力位不能从内核读，改由宿主判定后传进纯函数；
  `menu_entries` 在组首插入「执行」（`ExecuteSql`）与「执行全部」（`ExecuteAll`）。
- `view/host/editor_body.rs`：`exec = 能力表允许通信 ? (通道就绪 ? Ready : Unavailable) : Hidden`；
  通道未就绪时**保留项但置灰**（灰的原因由状态栏与执行提示解释，不在菜单里猜）。
- `view/analysis.rs`：分析单元显式传 `Hidden` —— 单元运行走笔记本自己的入口，不接主执行链。

用例 3 条：`sql_document_offers_execute_items_before_edit_items` /
`unready_channel_keeps_execute_items_visible_but_greyed` / `plain_text_editor_has_no_execute_items`。

验证：`cargo check -p rds-editor --all-targets -j 1` → 0；`view::editor_menu` → 8 passed；
`rds-editor --lib` → 761 passed / 2 failed / 1 ignored（仍只有那两条基线失败）。

### 15.6 本轮校准：书签行号校正**早已实现**（15.1 第 3 条原是过时记录）

盘点发现 15.1 第 3 条与 `view/host/bookmarks.rs:61` 注释都写着「行号漂移暂不校正」，但
**`8234474b` 就已经做了方案 A**，调用链完整：

`InputEvent::Change`（`view/host/construct.rs:129`）→ `adjust_bookmarks_for_edit`
（`bookmarks.rs:149`）→ `state.take_last_edit_delta()`（vendor 项目私有 patch，
`vendor/gpui-base/src/input/base/state.rs:3590`）→ `bookmark::adjust_for_edit`
（`support/bookmark.rs:105`，5 条单测）→ `shared.set_bookmarks` + 重绘 + `sync_bookmarks` 回写 sidecar。

本轮做的两件（不改行为）：

1. `bookmarks.rs:61` 注释改成「行号由 `adjust_bookmarks_for_edit` 校正，本函数只投影」——
   原句会让后来的人在 `refresh_bookmark_decorations` 里重算一次平移（那边拿不到 delta）。
2. 新增端到端用例 `view/tests/bookmarks.rs::bookmarks_follow_an_inserted_line`：真实换行插入
   → 书签 3→4、说明文本不变；再删行 → 4→3。原单测只证明算法，这条证明**接线通**。

headless 经验：正文编辑要走 `editor.read(cx).focus_handle(cx)` + `focus` 再 `cx.simulate_input("\n")`；
`simulate_keystrokes("enter")` 和面板自己的 `focus_self` 都到不了内核 `EditorState`（前者没焦点、
后者是异步切 tab），文本不会变——用例里成了「前提不成立」的假失败。

### 15.7 代码编辑器常显书签列（+ 设置可关；用户选定「改内核」方案）

**问题**（用户报「查看数据」打开的编辑器没有书签位置）：书签列宽度由「当前有没有书签」决定，
不是由「这份文档支不支持书签」决定——`element.rs:800` 原为
`let has_column = !gutter_markers.is_empty()`，`:805` 零标记 → `column_width = px(0.)`。
零宽列既不报 hover 也不吞点击（点击落到行号），所以「查看数据」那类**未命名文档**
（`workbench/src/view.rs:491` `OpenRequest::untitled`，`bookmark_path()` 为 `None` →
`load_bookmarks` 早退，`bookmarks.rs:28`）永远零书签 → 永远没有那一列。
普通 `.sql` 只是此前存过书签，才「看起来一直有」。

**决策**：用户明确选「改内核让 code-editor 常显」，并追加「这块可以在设置中关闭」——
原先「我们不动内核」的约束由用户本轮亲自放开。

**内核**（vendor/gpui-base，两文件）：

1. `state.rs`：新增 `gutter_marker_column: bool`（默认 `true`，`Default` 初始化处补一行）+
   `pub fn set_gutter_marker_column(show, cx)`（值不变直接 return，不 notify）+
   `pub(crate) fn shows_gutter_column(&self) -> bool`：
   有标记任何模式都出列；零标记时只有 `gutter_marker_column && matches!(mode, CodeEditor)` 才留空列。
   `set_gutter_markers` 的 doc 原写着「空列表…行号栏也不为标记留宽」，同步改写。
2. `element.rs`：三处判据统一走 `shows_gutter_column()`——`:802` 的 `has_column`、`:1850`
   的 `line_number_width + GUTTER_MARKER_HITBOX_WIDTH`；另把 `:836` 的早退从
   「markers 空就 return」收紧为「markers 空 **且** 列宽 0 才 return」——否则常显列
   没有行映射，空行既不出悬停淡书签也不上报点击，列就成了摆设。

**设置链路**（照 `editor.bookmark_hover_note` 的模板，五处 + 模型）：

| 位置 | 改动 |
| --- | --- |
| `settings/src/model/editor.rs` | 字段 `bookmark_column: bool`（`#[serde(default)]`）+ `default_bookmark_column() -> true` + `Default` |
| `settings/src/registry/entries/editor.rs` | 登记 `editor.bookmark_column`（label「常显书签列」，Bool，默认 true，`Immediate`，`Entry::Page` 即设置页自动出项） |
| `settings/src/registry/mod.rs` | `Slot::EditorBookmarkColumn` + `slot_for` 映射 + `slot_kind` 归 Bool 组 |
| `settings/src/service/mod.rs` | `value_by_key` 读分支 + `apply_by_key` 的 editor 域分支 |
| `settings/src/service/editor.rs` | `apply_slot` 分支 + `bookmark_column(cx)` / `set_bookmark_column(on, cx)`（改 global → `persist` → `refresh_windows`） |

**宿主**（crates/editor，三处）：`host/settings_defaults.rs` 加 `editor_bookmark_column_or_default`（无全局回退
`true`）+ 面板缓存字段 `show_bookmark_column`（**初值取内核默认 `true`**——若初值取设置值，
「设置为关」时缓存与设置相等，render 永不调用内核 setter）；`host/render.rs` 在行号开关同款
同步块里比对后调 `set_gutter_marker_column`。

**语义**：关闭 ≠ 隐藏书签。关闭只是回到「有书签才出列」（`shows_gutter_column` 首行仍按
`!gutter_markers.is_empty()` 放行），已有书签照旧显示，`Ctrl+Shift+B` / `F8` / `Shift+F8`
不受影响。环境代价：代码编辑器行号整体右移一列 `GUTTER_MARKER_HITBOX_WIDTH = px(18.)`
（`element.rs:58`），折叠图标随之右移（`:845` 的 x 由 `line_number_width` 推）。

**验证**：

- `cargo check -p rds-editor --all-targets -j 1` → exit 0（含 vendor / settings 重编）。
- `view::tests::bookmarks` → 4 passed（相机口径不变）。
- `rds-editor --lib -- --test-threads=1` → **761 passed / 3 failed / 1 ignored**。第 3 条是
  `view::tests::results_a::the_result_header_sorts_from_its_arrow`（`editor-result-th-1` 无坐标），
  **来自 `crates/result_panel` 的在途未提交改动**（`grid/fit.rs` / `grid/header.rs` / `ui.rs` 同时被改，
  `header.rs` 把 early-return 分支的 `debug_selector` 挪走）：把本轮内核判据临时回退成原式重跑，
  该条**仍失败**，故与本次改动无关。
- `cargo test -p rds-settings` → 33 passed / 1 failed：`tests::invalid_locale_is_rejected`
  断言「初始 locale = Zh」，但 `SettingsService::init` 会 `load_settings()` 读本机配置，
  本机存的是 `en` → **环境性既有失败**，与本轮无关。

**未覆盖**：列宽属布局层，headless 下没有可断言的接缝（`gutter_markers()` 只反映数据不反映宽度），
常显效果靠人工验收：打开任一 `.sql`（无书签）与「查看数据」文档，行号左侧应有一列空白槽，
悬停出淡书签、点一下即加书签；设置页关掉「常显书签列」后，那列在零书签时消失。

**后续变更（2026-12-27）：默认值翻转为关（对齐 VS Code）**。用户反馈行号区观感「区域过大」，
口径改为只对齐 VS Code，不再对齐 DBeaver。VS Code 的行号区结构是
`[glyph margin] [line numbers] [line decorations(折叠箭头在内)] [text]`，其中
`editor.glyphMargin` 默认 `false`（`lineNumbersMinChars = 3`、`lineDecorationsWidth = 26`）。
我们的书签列对应的正是 glyph margin，因此把 `default_bookmark_column()` 由 `true` 改为 `false`、
登记项 `default_json` 由 `"true"` 改 `"false"`。

宽度账（gpui-kit 1.1.0，`base/src/input/base/element.rs:2255` `layout_line_numbers`）：
`line_number_width + LINE_NUMBER_RIGHT_MARGIN(6) + FOLD_ICON_HITBOX_WIDTH(18, is_folding) +
GUTTER_MARKER_HITBOX_WIDTH(18, shows_gutter_column) + gutter_decorations_width(3)`，
三位行号下为 `23 + 6 + 18 + 18 + 3 ≈ 68px`；关掉书签列后 ≈ 50px，与 VS Code 的 49–50px 齐平。
上表的「默认 `true`」与 441 行起的五处链路描述属当时实施记录，链路本身不变，仅默认值变化。

**另两个 VS Code 配置项要不要也参数化：不必**（逐条核过，我们的实测值不比 VS Code 宽）：

| VS Code 配置 | 默认 | 我们 | 判断 |
| --- | --- | --- | --- |
| `editor.glyphMargin` | `false` | `editor.bookmark_column`，本次改为默认 `false` | 已可配，本次对齐 |
| `editor.lineNumbersMinChars` | RSCode 注释称 5（`textEditor.ts` 内置默认）、workbench 文本编辑器覆盖为 3——**二手转述，未核 VS Code 源码** | `MIN_LINE_NUMBER_DIGITS = 3`（`element.rs:141`，常量） | 按 workbench 档 3 对齐，且比内置默认 5 窄；常量够用，不做 patch |
| `editor.lineDecorationsWidth` | RSCode 取 `DECORATIONS_WIDTH = 26.`——同为二手转述 | 折叠 18 + 装饰 3 = 21 | 比 26 窄，无需加宽；常量够用，不做 patch |
| `editor.showFoldingControls` | `mouseover` | `editor.show_folding_controls`，默认 `mouseover`（2026-12-27 新增） | 三档全接出（见上表），此前只有「悬停才显」一档 |

所以「预留 API」这件事在本仓库的结论是：唯一真差异是 glyph margin（已有设置项），另两项我们是更窄的一侧，
把 `MIN_LINE_NUMBER_DIGITS` / `FOLD_ICON_HITBOX_WIDTH` / `gutter_decorations_width` 参数化只增加 vendor
私有 patch 的维护面，收益为零——按 AGENTS.md「不手搓、能用原生就用原生」，不做。

RSCode（`rokartur/rscode`，GPUI 重写 VS Code）作参照：它也没把这三项下沉到 gpui-kit，而是在
`workbench/editor_view.rs` 用 `DECORATIONS_WIDTH = 26.` / `LINE_NUMBERS_MIN_CHARS = 3` 常量 +
`content_left()` 自己算左边界，`multi_diff_editor_view.rs` 另用 5 / 10——即「每个编辑器视图一套常量」。
这套做法只在它自持布局时成立；我们的宽度由 gpui-kit `layout_line_numbers()` 内部算，要走同款得先把
布局挪出来，属重构，不在本次对齐范围内。

对齐后仍与 VS Code 有差距的一点（**2026-12-27 已补上第三档**）：折叠箭头 `element.rs` 原条件是
`!is_hovered && !is_current_line && !is_folded && !has_note` 即 `continue`——只在悬停行号槽 / 当前行 /
已折叠行 / 带折叠说明的行显示，这正是 VS Code `showFoldingControls: mouseover` 的语义。用户在真机上看
「找不到折叠符号」，于是把 VS Code 的三档一并接出：新增设置项 `editor.show_folding_controls`
（`always` / `mouseover` / `never`，默认 `mouseover`），落点是 vendor 私有 patch
`FoldControls` 枚举 + `InputBaseState::set_fold_controls` / `fold_controls()`（`input/base/state.rs`）
与 `paint_fold_icons` 的绘制判据（`input/base/element.rs`）。

| 档 | 行为 |
| --- | --- |
| `always` | 有折叠候选的行恒显箭头 |
| `mouseover`（默认） | 悬停行号槽 / 当前行 / 已折起行 / 带折叠说明的行才显（= 原行为） |
| `never` | 一个箭头都不画；`paint_fold_icons` 直接早退，连 hover 重绘都不登记 |

三档都**不动列宽**（折叠槽恒按 `FOLD_ICON_HITBOX_WIDTH` 占位）、**不动折叠能力**：`Ctrl+Shift+[` /
`Ctrl+Shift+]` / 命令面板的折叠展开照常可用，切档也不会丢已有折起态。若 `mouseover` 档下现场
「悬停行号区也看不到箭头」，那仍不是语义问题而是 hover 命中问题，需另查 gutter hitbox。

**缓存初值不能跟着设置默认值改**：`crates/editor/ui/src/panel/view/bookmarks.rs` 的
`BookmarkOptions::default()` 里 `always_column` 必须保持 `true`（= 内核 `EditorState` 出厂
`gutter_marker_column: true`）。`set_bookmark_options` 是「值变了才推」，若把它跟着设置写成 `false`，
设置为关时首推即相等而早退，内核永远停在 `true`，零书签照样留 18px 空列——这正是本次改默认值时踩到的
陷阱，注释已写在代码里。

**第二轮（2026-12-27，同一天）：改成两态，消掉宽度抖动**。用户口径补充「不要有抖动」。
缘由：只把默认值翻成 `false` 时，`shows_gutter_column()` 仍是上游原式
`if !gutter_markers.is_empty() { return true }` —— 于是列宽随**内容**变：加第一个书签那一帧
文本区右移 18px，删到零书签又跳回。VS Code 的 glyph margin 只有两态，不会因为内容抖。

改法（vendor，两文件三处）：

| 位置 | 改动 |
| --- | --- |
| `state.rs::shows_gutter_column` | 代码编辑器**只认开关** `gutter_marker_column`，不看 `gutter_markers` 是否为空；非代码编辑器保持上游「有标记才出列」 |
| `state.rs::set_gutter_marker_column` | doc 重写：默认关、两态语义、非代码编辑器不受影响 |
| `element.rs::layout_gutter_markers` | 早退判据由 `markers.is_empty() && column_width == 0` 收紧为 `column_width == 0`——列宽 0 时即使有标记也不画，免得把字形挤到行号上 |

**代价（明确记录，不是副作用可以忽略）**：关档下书签**不再有字形与悬停气泡**，只剩应用下发的
行级装饰条带（`set_bookmarks` 的 accent 竖条，宽 3px）与书签管理器列表。开档仍是完整能力
（恒 18px、零书签也能悬停加）。这一条是「不抖动」与「既有书签照旧显示」的互斥取舍：列宽要么恒占、
要么恒不占，没有第三种。用户选定不抖动。

**关档下跟着一起没有的三样东西（写清楚，免得以后当 bug 查）**：① 书签字形；② 悬停说明气泡；
③ 书签管理器「跳转」/ F8 落地后钉住的那条说明（`set_gutter_note_pin` 的调用仍在，但气泡的 note
取自 `layout.markers`，零宽列早退时不登记 → 不显示，也不留悬空状态）。开档即全部恢复，且两态
下都不会抖。

**同一处连带修掉的**：`layout_gutter_markers` 的那个循环同时干两件事——登记行映射（hover / 点击
定位）与算折叠说明的下划线（`layout.fold_notes`，画在**折叠列**、不占书签列宽度）。上面那句早退
若放在循环之前，关档下「带说明的折叠行箭头常显」仍在（`fold_note_rows` 由 `layout_fold_icons`
独立收集，`element.rs:2643`），但箭头下方那道 9×1.5 横线会一起消失。已把下划线的收集提到早退
之前：早退只跳过行映射与字形，零宽列不接收指针，登记了也没有消费者。

设置项的两个默认值此刻都对：`default_bookmark_column() == false`（50px 恒定）、
`BookmarkOptions::default().always_column == true`（缓存初值，与内核出厂一致，保证首推能生效）。

### 15.8 分析模式逐单元补全（15.1 第 4 条已修）

**问题本体是「能力位空转」**：`Capabilities::for_mode(Analysis)` 的 `completion` 一直是 `true`
（`core/model.rs:219`，原注释还写着「1c 预留，尚未装 provider」），`completion_enabled` 因此对
`.rdsnote` 一律回 true——但 provider 只装在两处**主编辑器**（`view/host/construct.rs:66`、
`view/host/session.rs:498`）。笔记模式下主编辑器的正文是单元列表，那个 provider 一辈子没人调用；
单元自己的内核（`view/host/notebook.rs:44-49`）只 `EditorState::new(..).language(..)` + `set_value`。
`choose_completion`（`lsp/host.rs:86`）对 `Analysis` 走 `_` 分支、只认 LSP，所以分析模式连 SQL
目录补全的选择都走不到。

**改法**（`crates/editor` 三文件 + 一处用例）：

| 位置 | 改动 |
| --- | --- |
| `notebook/cell.rs` | `CellLanguage::uses_local_sql_completion()`（只有 `Sql` 为真）+ 单测 `only_sql_cells_use_the_local_sql_completion` |
| `view/host/notebook.rs` | `ensure_cell_editor` 建实例时：`uses_local_sql_completion()` **且** `shared.completion_enabled(&document)` → `completion::install(&mut state, shared, document)`，装在单元自己的内核上 |
| `core/model.rs` | `completion` 字段注释改写：分析模式为真值，由单元语言门控落到单元内核 |
| `view/tests/legacy.rs` | 新用例 `sql_cells_of_a_note_get_the_completion_provider`：SQL 单元 `lsp_mut().completion_provider.is_some()`、文本单元 `None` |

**为什么按单元语言门控**：本地目录补全给的是表名 / 列名候选，Python / R / Julia 单元吃这一位
就是满屏错候选。它们的补全要各自的语言服务会话，而笔记模式还没给单元建会话（一条 URI 一个会话，
单元没有自己的路径）——**如实不装**，不拿 SQL 候选冒充。

**验证**：

- `cargo check -p rds-editor --all-targets -j 1` → exit 0
- `cargo test -p rds-editor --lib notebook::cell` → 11 passed（含新单测）
- `view::tests::legacy::sql_cells_of_a_note_get_the_completion_provider` → 1 passed
  —— 顺带证明 `completion_enabled` 对 `.rdsnote` 真的回 true（分析文档可编辑、非大文件档位）
- `rds-editor --lib -- --test-threads=1` → **763 passed / 3 failed / 1 ignored**（比 15.5 的 761
  多出的 2 条即本轮新增）。三条失败全部是既有基线：
  `legacy::opening_an_analysis_document_builds_a_cell_editor_per_cell`（渲染树找不到
  `editor-nb-cell-source-c1`，见 `../ui/gpui-kit-0.9.0-upgrade-report.md` §12）、
  `notebook_win::analysis_cell_renders_multiple_output_blocks`（同上 §12）、
  `results_a::the_result_header_sorts_from_its_arrow`（`editor-result-th-1` 无坐标）。
  第三条上轮归因于 `result_panel` 在途改动，**那笔改动已由他人提交（`a24d9c18`，改
  `grid/header.rs` / `ui.rs` / `delegate.rs`）且失败照旧**——与本轮四个文件零交集（本轮只碰
  `notebook/` / `view/host/notebook.rs` / `view/tests/legacy.rs` / `core/model.rs` 注释）。

**本轮未做（如实记录）**：

1. ~~**逐单元语义诊断（diagnostics）**~~：15.1 原文把 completion 与 diagnostics 写在同一格。诊断要
   每单元独立的 SQL 解析上下文与 catalog 位置映射，`sql_diagnostics` 目前只装在主编辑器上；
   未做。→ **已做（2026-11-09），见 §15.14**
2. **Python / R / Julia 单元的补全**：需要 per-cell 语言服务会话（虚拟 URI），是一条独立改造。
3. `choose_completion` 对 `Analysis` 仍可能把 LSP provider 装到主 state —— 笔记模式下没人调用，
   无害但无用；改它会动"唯一开关处"的语义，留到与 per-cell LSP 一起做时收口。

### 15.9 脚本执行超时可配（15.1 第 5 条已修）

**问题**：`ports/editor_env.rs` 只有写死的 `SCRIPT_TIMEOUT_MS = 60_000`，`run_script` 直接把常量
塞进 `run_script_process`——用户改不了，长跑脚本（训练、批量导出）一律被 60 秒杀掉。原注释也自认
「超时可配列为后续项」。

**改法：配置在主线程读出、随请求进执行线程**（不是让工作线程读设置——它拿不到 `App`）。

| 层 | 位置 | 改动 |
| --- | --- | --- |
| 模型 | `settings/src/model/editor.rs` | `env_timeout_ms: i64`（`#[serde(default = "default_env_timeout_ms")]` = `60000`）+ `Default` |
| 登记 | `settings/src/registry/entries/editor.rs` | `editor.env_timeout_ms`（Number，组 `exec`/「执行」，presets 10 秒 / 30 秒 / 60 秒（默认）/ 5 分钟，`Immediate`） |
| 槽位 | `settings/src/registry/mod.rs` | `Slot::EditorEnvTimeoutMs` + `slot_for` + `slot_kind = Number` |
| 读写 | `settings/src/service/{mod.rs,editor.rs}` | `value_by_key` / `apply_by_key` 分发 + `apply_slot`（范围 1000–3600000）+ `env_timeout_ms(cx)` / `set_env_timeout_ms`（`clamp` 兜底，不调 `refresh_windows`——不牵渲染） |
| 请求 | `editor/src/exec/env.rs` | `ScriptRequest` 加 `timeout_ms: u64`（必填：逼每处调用方想清楚） |
| 生产构造 | `editor/src/view/host/env.rs::run_script` | 提交前读设置（设置服务未装载时回退 `SCRIPT_TIMEOUT_MS`，不取 0）→ 随请求传入 |
| 消费 | `editor/src/ports/editor_exec/runner.rs::run_script` | `request.timeout_ms` 取代常量（文件位置：2026-11-08 目录化后由 `ports/editor_exec.rs` 移入 `runner.rs`） |
| 常量 | `editor/src/ports/editor_env.rs` | 注释改为「兜底」：只服务设置未装载的宿主，值与设置默认同值（两处同改） |

**为什么不在执行线程里读设置**：后台线程不该碰 `App`（`Settings` 是 `App` 全局）。设置值必须在
提交边界由主线程快照后传入——这与 §15.4「折叠关键字贯通后台扫描」同一条纪律。

**验证**：

- `cargo test -p rds-settings --lib` → **34 passed / 0 failed**（含 `every_model_leaf_is_registered`、
  `registered_defaults_match_the_model`、`page_rows_are_scalar_and_writable`、
  `number_presets_are_consistent`、`groups_are_contiguous_and_consistently_named` 五项契约）
- `cargo check -p rds-editor --all-targets -j 1` → exit 0
- `rds-editor --lib -- --test-threads=1` → **763 passed / 3 failed / 1 ignored**（与 §15.8 基线逐条一致）
- 新增真机用例 `script_timeout_comes_from_the_request_not_the_constant`（`workbench/tests/editor_exec_real.rs`）
  → 1 passed：脚本 `time.sleep(3)`、请求只给 800ms → `timed_out == true`、`stdout` 不含 `done`、总耗时
  1.17s。**这是区分性证明**：若执行器仍读 60 秒常量，脚本会正常跑完（`timed_out == false`）而失败。
- `real_python_script_runs_through_the_editor` 回归 → 1 passed（原链路未被改坏）
- `cargo test -p rds-workbench --test ui_contract` → **9 passed / 0 failed**
- `cargo build -p rds-app` → exit 0

**边界与未做**：

1. 只覆盖**本地脚本**（Python / R / Rustc）。数据库查询的超时走连接默认值 / 取消通道，不归此项。
2. 不提供「0 = 不限」语义：范围硬约束 1 秒–1 小时。低到 1 秒以下会把正常解释器启动误杀，
   高于 1 小时等同没超时——两档都不做成可选项，避免"配了等于没配"。
3. `SCRIPT_TIMEOUT_MS` 与设置默认值是**两处同值**（`60000`），注释里已写死这条约束；
   改一处必须改另一处，否则「用户没配过」时前后台口径又会分叉。

**顺带修复（上轮遗漏，本轮门禁照出来）**：`crates/workbench/tests/ui_contract.rs::every_panel_module_is_registered_in_the_manifests`
红——`src/panels/overview.rs`（上一轮工作台概览卡片新增）没登记进尺寸 / 颜色两份契约清单，
等于这两份契约对该文件静默失效。已在两处清单各补一条登记；补后 `ui_contract` 9 passed
（同时证明 overview.rs 无裸色值、无裸尺寸字面量）。

### 15.10 跳转后自动弹书签说明（15.1 第 3 条已修一半）

**问题本体**：内核的 gutter 说明气泡只在「指针停在书签列上」时画——
`vendor/gpui-base/src/input/base/element.rs::layout_gutter_markers` 里
`gutter_hovered_row(&layout.marker_hitbox, ..)` 用当帧 `window.mouse_position()` 算命中行，
命中且该行 `note` 非空才 shape 出气泡。而 `jump_to_line` 只 `set_cursor_position`，
内核不知道"刚跳到哪一行"——于是从书签管理器双击跳转、或 `F8` / `Shift+F8` 循环跳转后，
用户看不到自己刚落到的那条说明写了什么，必须把鼠标移到行号栏再悬停一次。

**改法：给内核加一个「跳转 pin」（应用设定、指针一动即让位）**。三处，约 30 行：

| 层 | 位置 | 改动 |
| --- | --- | --- |
| 内核状态 | `vendor/gpui-base/src/input/base/state.rs` | 新字段 `gutter_note_pin: Option<usize>`（buffer 0 基）+ `set_gutter_note_pin(Option<usize>)` + `gutter_note_pin()` 读取器；`set_gutter_markers` 内容变化时清 pin（标记变了，pin 的行可能已无说明） |
| 内核渲染 | `vendor/gpui-base/src/input/base/element.rs::layout_gutter_markers` | `note_row = gutter_hovered_row(..) 的结果.or_else(pin 在该帧可视行里的位置)`；气泡的 y / 文本查找都改用 `note_row`，绘制不变 |
| 让位 | 同上 `state.rs::on_mouse_move` | 函数**开头**（任何早退分支之前）`if self.gutter_note_pin.take().is_some() { cx.notify() }`——鼠标一动就交给 hover 逻辑，两份说明不争同一行位置 |
| 应用 | `crates/editor/src/view/host/bookmarks.rs::jump_to_line` | 算出"该行是否有说明"（判据与 gutter 标记一致：`label != 行号`）→ `set_cursor_position` 之后 `set_gutter_note_pin(line_1 - 1)` |

**覆盖的两个入口**（都汇到 `jump_to_line`，实测确认）：
`open_bookmark_manager` 的 `on_jump` 回调（`view/host/bookmarks.rs:368`，双击列表行）、
`jump_to_bookmark`（`F8` / `Shift+F8`，同文件 `:243`）。

**为什么不给 `jump_to_line` 加返回值**：原证据写的是「不回传行号」，但真正的缺口不在返回值——
调用方本来就知道自己要跳的行。缺的是「内核拿这个行没有用来显示说明」。所以修法是把行交给内核
（pin），而不是把行回传给一个已经有行号的人。

**尊重既有设置**：`editor.bookmark_hover_note` 关闭时 `push_gutter_markers` 下发空 `note`，
内核判据要求 `!note.is_empty()`（与 hover 同一处），所以 pin 也只画书签不弹说明——两处口径一致。

**验证**：

- `cargo check -p rds-editor --all-targets -j 1` → exit 0（vendor 改动联动重编，27s）
- 新用例 `view::tests::bookmarks::jumping_to_a_bookmarked_line_pins_its_note` → ok：
  第 3 行带说明、第 2 行纯书签 → 跳 3 行 pin = `Some(2)`；再跳 2 行 pin = `None`（无说明不 pin）
- `bookmarks_follow_an_inserted_line` 回归 → ok（标记刷新清 pin 的路径没打断编辑平移）
- `rds-editor --lib -- --test-threads=1` → **764 passed / 3 failed / 1 ignored**
  （= §15.9 基线 763 + 本轮新增 1 条；三条失败仍是既有基线
  `legacy::opening_an_analysis_document_builds_a_cell_editor_per_cell`、
  `notebook_win::analysis_cell_renders_multiple_output_blocks`、
  `results_a::the_result_header_sorts_from_its_arrow`）

**同一条后半：hover 300ms 延迟 —— 已做（2026-11-08，§15.13）**。原判「代价不同、留作
独立一项」的两点都已落地：跨帧记忆放进了 state（`gutter_hover_note_since`），到点那一帧靠
`window.request_animation_frame()` 推进。**内核单测跑不了的老结论已被推翻**——vendor 不在
workspace members 但可以复制成独立副本跑（口径见 §15.13）。

**回归补记（2026-12-27）：迁移到 `rds-editor-ui` 后调用方丢失，已重建**。

实证：「跳转后自动弹说明」在旧栈是 `crates/editor/src/view/host/bookmarks.rs::jump_to_line`
里调 `set_gutter_note_pin`。该文件在编辑器重构中已不存在；全 `crates/` 检索
`set_gutter_note_pin` / `note_pin` **零命中**——vendor 的字段、setter、`on_mouse_move` 清 pin
三处都还在，只有应用层不再调用，于是能力静默失效（bookmarks 双击与 `F8` 落地都不再弹说明）。

重建：

| 位置 | 改动 |
| --- | --- |
| `crates/editor/ui/src/body/mod.rs` | 新 `set_gutter_note_pin(line: Option<usize>)`，转发内核 `set_gutter_note_pin` |
| `crates/editor/ui/src/panel/view/bookmarks.rs` | 新 `jump_to_bookmark(line, window, cx)`：先算 `bookmark_note(line).is_some()`（判据用面板状态的说明表，比旧栈的 `label != 行号` 更直接），再 `reveal` + 钉 pin；书签管理器双击与 `nav.next/prev-bookmark` 两处都改走它 |
| `crates/editor/ui/tests/panel_view.rs` | 新用例 `bookmark_navigation_pins_the_note_of_the_target_line`：行 2 带说明、行 4 只有书签 → 跳 2 得 `(2, Some(2))`、跳 4 得 `(4, None)` |

为什么加断言：这条能力已经静默丢过一次，没有测试钉住，下一次重构还会再丢一次。
`gutter_note_pin()` 是内核 `pub` 读取器，测试直接读它，不依赖布局。

### 15.11 文档漂移逐条处置（2026-11-08，闭合 §15.2 五条 + 顺手两条）

判定方法：每一条都先回到**当前源码**确认「声明」与「实际」是否还差，差的才改——
不照抄 §15.2 的旧描述（那份表本身是上一轮写的，也可能已经跟着漂）。

| # | 位置 | 旧声明 | 处置 |
| --- | --- | --- | --- |
| 1 | `crates/editor/src/lsp/mod.rs` 模块文档 | 「其余 hover / definition 等 provider 槽位暂未实现」 | **已改**。所有槽位都在挂载：completion / hover / definition / showDocument 经 `lsp/bridge.rs`（`install_completion` `:309`、`install_hover` `:322`、`install_definition` `:337`、`install_show_document` `:355`），`document_color`（`:141`）、`sql_code_action`（`:189`，槽位可多挂）、`semantic_tokens`（`view/highlight.rs:301`）是 SQL 自研不经 LSP。新文写清「hover 是单槽、LSP 转发与 SQL 自研二选一」，避免下次又被读成"没实现" |
| 2 | `crates/editor/src/view/analysis.rs` 模块文档 | 「单元正文按纯文本渲染，编辑内核复用属后续」 | **已改**。正文是逐单元内核编辑器：`analysis.rs:63` 的 `cell_editors: &HashMap<String, Entity<EditorState>>`，`:273` `when_some(cell_editor, ..)` 渲染 `Editor`，`:260` `when_none` 才是纯文本退化。新文明确「纯文本不是默认形态」 |
| 3 | 同上 `cell_body_text` 文档注释（原 `:522`） | 「本切片按纯文本渲染；编辑内核复用属后续」 | **已改**为「只在面板还没建出该单元内核实例时用的退化内容」，并指向正常路径 `cell_card` |
| 4 | `crates/editor/src/view/host/notebook.rs::ensure_cell_editor` | `【遗留 #10】` | **已改**：编号删掉（#10 已交付，函数内已用「【15.1 第 4 条】」指向 backlog 真实条目），只留函数语义 |
| 5 | §五（本文）origin/main 行 | 「✅ 已推送（2026-10-28）：44 个 commit 同步（0 领先 0 落后）」 | **已改**：实测 `git rev-list --left-right --count origin/main...main` = `0	71`，`origin/main` 停在 `9ce3c98e`。改为「本地领先 71、未推送」并注明用户口径（只做本地合并） |
| 6 | §九（本文）首条 | 「全链 0.8.1、gpui-pre 0.3.10，AGENTS.md 正确」 | **已改**为 0.9.0 / gpui-pre 0.3.11 口径（依据 `../ui/gpui-kit-0.9.0-upgrade-report.md` §2 的 vendor / lock 实测） |
| 7 | `AGENTS.md` L5 | 「GPUI-kit 0.8.x」 | **已改**为「当前 vendor 为 `0.9.0`，即 `GPUI-kit 0.9.x`」。**未动**L7 的「全部源码（0.7.1/0.7.2/0.7.3/0.8.0）已本地索引」——索引覆盖属 MCP 工具侧事实，仓库内无从证实，不猜 |

**没有改的东西**（避免下次重复判断）：`view/signature_help.rs:17`「DBeaver 式完整目录留给后续」
仍属 §15.3 的待复核项（C5 函数手册 + #54 目录注入是否已覆盖该措辞，未定论）；`§九` 其余
未决项（执行上下文模型 / analyze 无列类型 / 函数手册 URL / `annotate_types` Unknown）复核后
**仍然成立**，原样保留。

验证：`cargo check -p rds-editor --all-targets -j 1` → exit 0（只动注释与文档，无行为变化）；
`rds-editor --lib` 不重跑（本轮无代码语义改动，上一次全量即 §15.10 的 764/3/1）。

### 15.12 `view/host/mod.rs` 拆分（§15.3 大文件第 4 批，也是最后一批）

**拆前实测 1478 行**（§15.3 旧记的 1366 是更早的盘点值，已过期——这也是本轮先量再切的原因）。

切法与边界（按顶层结构切，不动任何方法体）：

| 文件 | 行数 | 内容 |
| --- | --- | --- |
| `mod.rs` | 668 | 模块文档 + 导出的两段导入（原 `:9-28` 与 `:203-227` 合到一处）+ `mod construct;` / `mod settings_defaults;` / `pub(crate) use settings_defaults::*;` + `PendingExport` / `PendingBind`(+`impl`) / `EditMode`(+`impl`) / `EditorStatusSnapshot` / `EditorHostEvent` / `impl EventEmitter` / `EditorHostPanel` 结构定义 + 10 个子模块声明 + `apply_editor_defaults` 起的一段 impl 方法 + 尾部 `ops` / `render` re-export |
| `construct.rs` | 645 | `impl EditorHostPanel { pub fn new(..) }`——原 `:591-1226` 的 **636 行单体构造函数**整段搬家，独占一个 `impl` 块 |
| `settings_defaults.rs` | 180 | 原 `:30-201` 的 15 个「设置 → 行为」读取辅助（`editor_settings_or_default` / `editor_show_line_numbers_or_default` / `editor_fold_*` / `fact_storage_pref_or_default` / `active_fact_snapshot` / `active_set_index` 等），一律 `pub(crate)` |

为什么这么切：`new` 里的装配有严格顺序（建内核 → 装 provider → 订阅 → 恢复会话 → 应用设置默认），
拆成小函数会让"谁在谁之前"看不出，所以整段搬；设置辅助是纯读取、无状态，独立成文件最干净。
`settings_defaults.rs` 的名字刻意避开 `settings`（外部 crate 同名，E0255 风险）。

**零改动边界**：`mod.rs` 仍是 `view::host` 的模块根，`pub use ops::{…}` 与 `pub(crate) use render::*;`
原样保留，`view/mod.rs`、`workbench` 侧调用点一行没改；10 个子模块的 `use super::*` 继续吃到
`mod.rs` 那段落统一导入（与 `dialogs/mod.rs` 同一模式），**零 unused warning**。

**三轮编译错误的成因**（写下来防下次重犯）：
1. `unexpected closing delimiter`（`mod.rs:655`）——把 `impl EditorHostPanel {`（原 `:586`）连同 `new`
   一起搬给了 `construct.rs`，留在 `mod.rs` 的那段方法失去 impl 头。补一行 `impl EditorHostPanel {` 即可。
2. `settings_defaults.rs:177` `unclosed delimiter`——切片取了 `:30-201`，而 `active_set_index` 的收尾 `}`
   在 `:202`。按 1-based 闭区间重取 `30..202`。
3. 一片 `cannot find type App` / `EditorShared` / `SettingsService`（E0425/E0433）+ `unused import:
   settings::SettingsService`——新文件忘了 `use super::*;`，父模块的导入到不了子模块。

验证（全部实跑）：

- `cargo check -p rds-editor --lib -j 1` → exit 0，**零 warning**
- `cargo check -p rds-editor --all-targets -j 1` → exit 0
- `cargo test -p rds-editor --lib -- --test-threads=1` → **764 passed / 3 failed / 1 ignored**，
  与 §15.10 基线逐条一致（三条既有失败仍是 `legacy.rs` / `notebook_win.rs` / `results_a.rs`）——
  这就是"纯结构改动、零行为变化"的运行证据
- `cargo build -j 1 -p rds-app` → exit 0（45.71s）
- 重启应用（新二进制）**pid 23636**：stderr 92 行、`panic=0` / `ERROR=0`

**一次需要解释的噪音（已排除）**：第一次重启（`Stop-Process -Force` 后仅等 800ms 就起新进程）的
日志里出现 6 条 `ERROR … gpui-fast-windows … 无效的窗口句柄 (0x80070578 / 0x80040102)`，
集中在同一秒、之后不再出现。把间隔拉到 2s 再重启一次 → **0 条**。结论：这是强杀上一进程后窗口句柄
尚未回收的启动竞态，落在 `gpui-fast-windows` 依赖里，与本轮改动代码零交集，不是回归。
（顺带记下：重启脚本的 `Start-Sleep` 别压到 1s 以内。）

**没有做的**：没有继续把 `construct.rs` 的 `new` 拆成小函数，也没有动 `render.rs`（848）/ `session.rs`（782）
——那属于改方法结构，不是无损搬家，需要单独决策。

## 15.13 hover 300ms 延迟（2026-11-08，闭合 §15.10 后半）

**语义**（两个入口口径不同，别再混）：

| 来源 | 触发 | 是否等 300ms |
| --- | --- | --- |
| pin | 书签管理器双击「跳转」/ `F8`·`Shift+F8` 落到带说明书签 | **不等**，落地即显示；指针一动即让位 |
| hover | 指针停在行号右侧标记列某行上 | **要等**，同一行停满 300ms 才弹 |

**为什么必须把计时放进 state**：上一版 hover 靠 `GutterMarkerLayout::last_hovered_row`
（`Rc<Cell<Option<usize>>>`）自查"行变没变"，但那个 `Rc` 是**每帧 layout 新建**的，只记得住
"上一帧的行"，记不住"这一行从什么时候开始停"。计时跨帧存活只能落到 state：

- `vendor/gpui-base/src/input/base/state.rs`
  - 字段 `gutter_hover_note_since: Option<(usize, std::time::Instant)>`（紧接 `gutter_note_pin`）
  - `set_gutter_hover_row(row: Option<usize>, cx)`：换行或离开即重置计时；**行没变不 notify**
    （所以每帧重复调用不会自激重绘）
  - `gutter_hover_note_since() -> Option<(usize, Instant)>`（`pub(crate)`）
- `vendor/gpui-base/src/input/base/element.rs`
  - 常量 `GUTTER_NOTE_HOVER_DELAY = Duration::from_millis(300)`（紧接
    `GUTTER_NOTE_POPOVER_MAX_WIDTH`）
  - 纯函数 `gutter_note_hover_ready(since, row, now) -> bool`：行相同且已满 300ms。
    **时间从外部传入**——这是它能被单测覆盖的关键（不必 sleep）
  - `layout_gutter_markers` 拆成 `hovered_now`（指针当前行）与 `pinned_row`（pin 行），
    `note_row = hovered_now.or(pinned_row)`；说明来自 hover 且未满延迟时
    `window.request_animation_frame()` + `return layout`（本帧不画，下一帧继续判断；到点画出后
    不再申请，帧自然停）
  - `paint_gutter_markers` 的鼠标回调改为 `state.update(cx, |s, cx| s.set_gutter_hover_row(row, cx))`，
    `GutterMarkerLayout::last_hovered_row` 字段与 `use std::cell::Cell` 一并删除

**代价**：一次悬停最多多画约 18 帧（60Hz × 0.3s）。停住后不再申请帧，稳态零开销；
划过的行因计时不断重置而始终不弹，正是要的体感。

**vendor 单测怎么跑（推翻了「跑不了」的老结论）**：`gpui-base` 是 `[patch.crates-io]` 的 path 目标，
不是 workspace member，`cargo test -p gpui-base` 会报 `requires dev-dependencies and is not a member
of the workspace`；`--manifest-path vendor/gpui-base/Cargo.toml` 又报 `believes it's in a workspace
when it's not`。可行口径是**复制成独立副本**，两个坑都在这儿：

1. 在副本 `Cargo.toml` 末尾加空的 `[workspace]`，让它脱离父 workspace；
2. 副本里有个 `include_str!("../../../../README.md")`，按相对层级它要落在副本的
   **上上级目录**——把副本放在 `.rds/tmp/gpui-base-probe` 时就在 `.rds/` 放一份占位 `README.md`；
3. 必须带 `--features test-support`（`crate::test_support` 与 `TestAppContext` 都在该 feature 后）。

命令形态（`--target-dir` 必须隔离，别污染主 target）：

```powershell
Copy-Item -LiteralPath vendor\gpui-base -Destination .rds\tmp\gpui-base-probe -Recurse -Force
Add-Content -LiteralPath .rds\tmp\gpui-base-probe\Cargo.toml -Value "`n[workspace]`n"
cargo test --manifest-path .rds\tmp\gpui-base-probe\Cargo.toml --lib -j 1 `
  --target-dir .rds\tmp\gb-target --features test-support -- gutter
```

**验证**：

- 新内核用例 `input::element::tests::gutter_note_shows_only_after_the_pointer_rests_on_the_row` → ok
  （0ms/299ms 不显示、300ms 显示、换行后即使过了 5s 也不显示、无计时起点不显示）
- 同批 gutter 相关内核用例 **11 passed / 0 failed**（探针副本内实测）
- `cargo check -p gpui-base --lib -j 1` → exit 0，零 warning
- `cargo check -p rds-editor --all-targets -j 1` → exit 0
- `cargo test -p rds-editor --lib -- --test-threads=1` → **764 passed / 3 failed / 1 ignored**
  （与 §15.10/§15.12 基线逐条一致，说明内核行为改动未打断任何编辑器用例）
- `cargo build -j 1 -p rds-app` → exit 0（3m58s）

**未覆盖**：延迟本身是体感项，只有人工能判"300ms 是否偏慢/偏快"；自动化只钉住了判定函数与
"换行即重置"的语义。`gpui-base --all-targets` 仍会挂在 bench `text_view_scroll`
（缺 `gpui_fast_platform`），与本轮改动无关，属该 bench 的老问题。

## 15.14 分析模式逐单元诊断（2026-11-09，闭合 §15.8「本轮未做」第 1 条）

**问题**：诊断的三条来源（打字期词法 / LSP / 执行错误）**只在一处重建**——
`view/host/results/errors.rs::apply_error_marks`——而它只 `self.editor.update(..)`（主编辑器）。
笔记模式下主编辑器正文是**单元列表 JSON**：后台扫描（`support/scan.rs::run`）对整篇
`job.text` 调 `language_service::diagnostics`，算出来的是"这段 JSON 的括号/引号"，
单元里那段 SQL 的错永远报不出来。能力表给分析模式 `diagnostics: true`，但这个位一直没落地。

**为什么不能只把 provider 装到单元**：诊断在内核里不是 provider 槽位（`lsp_mut()` 只有
completion / hover / definition 等），而是"调用方算好再推"的集合：
`EditorState::diagnostics_mut() -> Option<&mut DiagnosticSet>`，集合只有 `clear` + `push`。

**改法**（新增 1 个模块 + 1 处接线 + 1 条用例）：

| 位置 | 改动 |
| --- | --- |
| `view/cell_diagnostics.rs`（新增） | ① `diagnostics_for(text, catalog, dialect)` 纯函数，内部就是 `language_service::diagnostics(&Request{text, cursor:0, selection:None, catalog, connection:None, channel:默认, dialect})`——与后台扫描同一填法，不另造判据；② `apply(state, found, cx)`：`clear` 后逐条 `push`，行列用 `Diagnostic::positions(&text)`（0 基），来源「语法」、严重度 Error、`code` 原样带给内核——与主编辑器词法层同一口径 |
| `view/host/notebook.rs::ensure_cell_editor` | ① 建实例时取一次目录快照（`shared.catalog_snapshot_for(&document)`）与方言（`self.sql_dialect_for_document()`），与 `submit_scan` 同源；② `cx.new` 里 `set_value` 之后立刻 `apply`（**首帧就有波浪线**，不必等敲键）；③ Change 订阅里重算，**经 `cx.defer`** 写回内核 |
| `view/tests/legacy.rs` | 新用例 `cell_diagnostics_are_per_cell_and_rebuild_on_typing`：好 SQL 单元 0 条、未闭合字符串单元 ≥1 条、文本单元 0 条；再点进好 SQL 单元敲 `/*` → 该单元自己出现诊断，另一个单元不受影响 |

**为什么必须 `cx.defer`**：Change 事件由单元编辑器**自己**发出，此刻它正在 `update` 中；
在订阅回调里再 `update` 同一实体会 panic（`cannot update … while it is already being updated`，
与 gpui-kit-dev「不要在回调里重入 update 当前实体」同一条）。延迟到本次更新结束再写，
订阅里只做"算"。

**门控**：只有 `CellLanguage::uses_local_sql_completion()`（即 SQL 单元）且
`completion_enabled(&document)` 的单元接诊断。Python / R / Julia 单元不接——它们的诊断要
per-cell 语言服务会话，与补全同一笔欠账（§15.8 未做 2）。

**验证**：

- `cargo check -p rds-editor --lib -j 1` → exit 0，零 warning
- 定向 `cell_diagnostics_are_per_cell_and_rebuild_on_typing` → 1 passed
- `cargo check -p rds-editor --all-targets -j 1` → exit 0
- `cargo test -p rds-editor --lib -- --test-threads=1` → **765 passed / 3 failed / 1 ignored**
  （= §15.13 基线 764 + 本轮 1 条；三条失败仍是既有基线 `legacy.rs:58` / `notebook_win.rs:347` /
  `results_a.rs:290`）
- `cargo build -j 1 -p rds-app` → exit 0；重启应用后日志 0 panic / 0 ERROR

**未覆盖（如实记录）**：

1. ~~**执行错误没有进单元诊断**~~：单元跑出错误时，错误信息仍以「单元输出块」呈现（
   `source「执行」` 那条只喂主编辑器与结果面板）。要把"这个单元的 SQL 在第 N 行出错"也画成
   波浪线，需要执行回执里带上 per-cell 错误位点，属执行端改造。→ **已做（2026-11-09），见 §15.15**
2. ~~**目录快照与方言是创建时快照**~~：用户切连接/切 Schema 后，已存在的单元仍按旧快照算语义诊断
   （词法层不受影响）。重建单元实例（增删单元、重开文档）即刷新；持续跟随要订阅连接变更，
   属另一条接线。→ **已随 §15.15 顺带修**：重建入口改成每次现取
   （`catalog_snapshot_for` + `sql_dialect_for_document`），切连接后**下一次敲键或执行**即用新快照，
   不必重建单元实例；仍不订阅连接变更（连接一变就主动重画是另一条接线）
3. 延迟/抖动未测：每次 Change 同步算一次是纯 CPU（单元文本远小于 `SCAN_MAX_BYTES`），
   但没有为"超大单元"设闸；如出现卡顿，可照 `scan_scope` 的做法按档位关掉。

## 15.15 单元执行错误进单元诊断（2026-11-09，闭合 §15.14 未覆盖第 1、2 条）

**问题**：单元执行失败时错误只以「输出块」呈现，编辑区里没有任何标记——用户要在结果卡片里
读一句驱动原文，再自己数第几行。主编辑器有这套（`error_site` + `apply_error_marks`），
单元没有：那是主编辑器坐标系，路径不同。另外单元诊断的目录快照/方言原本是**创建时快照**，
切连接后已存在的单元仍按旧快照算语义诊断。

**为什么必须做成"一条重建流程"**：内核的诊断集合只有 `clear` + `push`（不是 provider 槽位）。
词法诊断与执行错误要是各写一遍，后写的必然擦掉先写的——重跑成功旧错误还挂着，或一敲键
执行错误就消失。所以执行错误存成面板字段一条"记忆"，与词法诊断在同一个入口合并重建。

**改法**：

| 位置 | 改动 |
| --- | --- |
| `view/cell_diagnostics.rs` | 新增 `ExecMark { site, reason }`（位点 + 驱动原文）；`apply` 增第三参 `exec`：词法（来源「语法」）与执行错误（来源「执行」）在两趟 push 里合并，一次 `clear` 管全部 |
| `view/host/mod.rs` + `construct.rs` | 面板新增 `cell_error_marks: HashMap<String, ExecMark>`（键 = 单元 id；位点按单元存，因为单元正文与主编辑器正文是两套坐标系） |
| `view/host/notebook.rs::ensure_cell_editor` | 变化回调不再自带 catalog/dialect 闭包，改为 `cx.defer` 回面板 `rebuild_cell_diagnostics`（单元 id + weak 句柄）；建实例后立刻调一次（首帧就带波浪线） |
| `notebook.rs::rebuild_cell_diagnostics`（新增） | **唯一的重建入口**：现取 units 正文 + 目录快照 + 方言 → 算词法 → 合并 `cell_error_marks` → 写内核。每次重建都现取快照，因此切连接后下一次敲键/执行即刷新（不再依赖"重建单元实例"） |
| `notebook.rs::drain_cell_notes` | 回执到达时：判据与 `apply_cell_note` 一致（会话一致 + 单元仍在 Running）才认；失败→写 mark，成功或提交层失败→清 mark；然后重建该单元 |
| `notebook.rs::notebook_run_cell` | 提交成功即清该单元旧 mark 并重建（新结果没回来之前不该还挂着旧波浪线） |
| `notebook.rs::cell_error_mark_for_note`（新增） | 从回执取位点：`site_in_document(当前单元正文, 这次提交的 SQL, 错误原文)`——与主编辑器同一判据；正文在提交后被改过就认不出，**不给位置**（只在输出块里报原因，不猜） |
| `view/tests/legacy.rs` | 新用例 `a_failing_cell_run_marks_its_own_cell_and_a_successful_rerun_clears_it`：假执行器按 SQL 内容回"带 `at position N` 的解析错误"或成功 |

**验证**：

- `cargo check -p rds-editor --lib -j 1` → exit 0，零 warning
- 定向用例 → 1 passed
- `cargo check -p rds-editor --all-targets -j 1` → exit 0
- `cargo test -p rds-editor --lib -- --test-threads=1` → **766 passed / 3 failed / 1 ignored**
  （= §15.14 基线 765 + 本轮 1 条；三条失败仍是 `legacy.rs:58` / `notebook_win.rs:347` /
  `results_a.rs:290`）
- `cargo build -j 1 -p rds-app` → exit 0；重启后日志 0 panic / 0 ERROR

**未覆盖（如实记录）**：

1. **只覆盖 SQL 单元**：Python / R / Julia 的内核错误（`KernelEvent::Error`）仍是输出块，
   它们的位点要先有 per-cell 语言服务会话（§15.8 未做 2 / §15.14 未覆盖）。
2. **不订阅连接变更**：切连接后语义诊断要"下一次敲键或执行"才按新快照刷新；要做到连接一变
   就主动重画，需订阅连接事件（另一条接线）。
3. 结果卡片的「定位」按钮仍只作用于主编辑器路径（`jump_to_error_site`）；单元的诊断目前
   只画波浪线、不做跳转（单元里位置本来就在眼前，跳转需求未出现）。

## 15.16 §16.1 的 A4 / A2 落地（2026-11-09）

按 §16.1 里 assistant 自排的顺序（A4 → A2 → A1）推进，本条收口前两项。A1 需要先定会话成本
口径（每单元一份 server 会话 vs 每文档一份会话 + 虚拟 URI 多文档），不擅自开工。

### A4 删 `save_cell_update` 死代码

**问题**：`ports/result_service.rs` 的 `save_cell_update`（原 `:105-158`）拼单条 `UPDATE … WHERE`
逐格改；T2a 批量提交（`CommitPending` → `submit_pending_changes`）落地后全仓零调用方，只留一条
注释自述"遗留的单格更新路径"——读代码的人会误以为单格编辑还走这条路。

**改法**：删方法体与 `:144` 那句注释；模块文档首行清单里的"单元格回写与结果导出"改成
"结果导出"，并补一段口径：**单格回写不在这里**，要恢复单格编辑请接 T2a 批量提交链，不要再拼
单条 `UPDATE`。

**验证**：`cargo check -p rds-editor --lib -j 1` → exit 0（7.80s），零 warning；全仓
`grep save_cell_update` → 0 命中。

### A2 目录快照代际 → 切连接不必等敲键

**问题**（§15.15 未覆盖 2）：`rebuild_cell_diagnostics` 每次重建都现取目录快照，但**触发点只有
"单元正文变化"和"执行回执"**。切连接 / 切 Schema 后，宿主泵把新目录推给 `EditorShared`，已有
单元的语义波浪线却要等用户下一次敲键或执行才按新目录算。

**为什么是代际计数而不是订阅**：`EditorShared` 是 `Rc` 句柄，没有"文档激活 / 绑连"事件流（绑定
发生在 editor 侧、跨 crate 不推事件），加一套订阅是架构级改动。而宿主泵
（`ports/editor_catalog.rs::pump`）本来就每 1 秒推一拍快照，**"快照真的变了"这个事实只有 shared
自己知道**——那就让它记一个代际，面板在既有的 render 权威同步点上比对（与行号/书签列/软换行/
自动闭合等十余个设置同步点完全同款），零内核改动、零跨 crate 订阅。

**改法**：

| 位置 | 改动 |
| --- | --- |
| `shared/mod.rs` | 新字段 `catalog_revision: Rc<Cell<u64>>`（紧邻 `catalog_snapshots`；Clone / `new` 各一行） |
| `shared/env_lsp.rs::set_catalog_snapshot` | 用 `Arc::ptr_eq` 判"内容真变化"才 +1——宿主泵 1s 一拍推的是同一份 `Arc`，相等即不涨（否则面板每秒整批重建一遍） |
| `shared/env_lsp.rs::catalog_revision`（新增） | 读代际 |
| `shared/env_lsp.rs::retain_catalog_snapshots` | 只在实际删了条目（关文档）时才 +1 |
| `view/host/mod.rs` + `construct.rs` | 面板缓存字段 `catalog_revision: u64`（最近一次比对过的代际） |
| `view/host/render.rs` | 权威同步点：代际不等 → 更新缓存 → **同步**调 `rebuild_all_cell_diagnostics`。试过用 `cx.defer` 挪出渲染栈，但渲染周期里排的 defer 在 `window.draw` 下**不摊平**（headless 用例实测：defer 版本红、同步版本绿），只能像行号/书签列那十余个同步点一样直接写 |
| `view/host/notebook.rs::rebuild_all_cell_diagnostics`（新增） | 遍历 `cell_editors` 逐个走同一个 `rebuild_cell_diagnostics`——三源合并只在一处，不另写批量逻辑；非笔记模式 `cell_editors` 为空 → 安全空转 |
| `view/tests/legacy.rs` | 新用例 `a_new_catalog_snapshot_refreshes_cell_diagnostics_without_typing`：目录先含 `t_old`（c1 干净）→ 换成只含 `t_new` 的一份 → **不敲键**，只渲一帧 → c1 出现 `unknown_table` 诊断，c2 仍干净 |
| `shared/mod.rs`（单测） | 新用例 `catalog_revision_only_moves_when_the_snapshot_really_changes`：同一份 `Arc` 重复推不涨 / 换目录涨 / 清条目涨 / 空推不涨 / `retain` 没真删不涨 |

**区分性**：旧实现在这条用例上必红——不敲键就没有任何重建触发点。实测把 render 里那段同步点
临时改成 `if false && …`，该用例立刻红（0 passed / 1 failed），恢复后绿。

**验证**：

- `cargo check -p rds-editor --lib -j 1` → exit 0，零 warning；`--all-targets -j 1` → exit 0（42.77s）
- 定向：`catalog_revision_only_moves_when_the_snapshot_really_changes` → 1 passed；
  `a_new_catalog_snapshot_refreshes_cell_diagnostics_without_typing` → 1 passed
- `cargo test -p rds-editor --lib -- --test-threads=1` → **768 passed / 3 failed / 1 ignored**
  （= §15.15 基线 766 + 本轮 2 条；三条失败仍是 `legacy.rs:58` / `notebook_win.rs:347` /
  `results_a.rs:290` 那三条固定失败）

**未覆盖（如实记录）**：

1. **重建发生在"面板下一次重绘"**：render 是权威同步点，所以快照变了而面板一帧都不重绘时不会
   自发重建。真实路径里"切连接"的那次点击本身就会 `cx.notify()`（`notebook_switch_connection`
   末尾），切 Tab / 任何交互也同样触发，所以实际感知是"点完就刷"。1s 泵的静默推快照本身不产生
   重绘——这是本条与"订阅式即时刷新"的差别，选择它是为了零跨 crate 订阅（见上文理由）。
2. **只覆盖"目录快照变了"**：`sql_dialect_for_document` 的方言变化若不同时伴随目录变化（同一连接
   换方言这类极端组合），仍要等下一次敲键。把方言纳入代际是同一模式的第二条计数，等真出现再补。
3. **主编辑器不在本条范围**：主编辑器语义诊断走 `submit_scan`，文本不变就不重扫；切连接后主编辑器
   的未知表波浪线同样要等敲键。要同一口径需把代际也接到 `submit_scan` 的触发条件上（另一条接线）。
4. **1 秒粒度**：宿主泵一拍 1s，所以"切完连接"到"快照到达 shared"最坏 1s（与语义诊断本身晚一拍
   同一哲学）。


## 15.17 A1 剩余：Python 单元的语言服务（接线方案，**未开工**）

**先纠正一处口径**：§16.1 的 A1 曾被写成"per-cell 语言服务会话（分析模式的单元补全/诊断）"，
容易读成"单元的补全还没做"。实际**SQL 那一半已经交付**：

- 补全：`view/host/notebook.rs:48-62`（`uses_local_sql_completion()` + `completion_enabled` 门控，
  `crate::view::completion::install` 装到单元自己的内核），回归用例
  `view/tests/legacy.rs:66 sql_cells_of_a_note_get_the_completion_provider`（SQL 单元装、文本单元不装）
- 诊断：§15.14 / §15.15（词法 + 语义 + 执行错误三源合一，`view/cell_diagnostics.rs`）

**真正缺的是非 SQL 单元**：`CellLanguage::{Python, R, Julia}`（`notebook/cell.rs:88-98`）既没有补全
也没有诊断——它们的候选/诊断必须来自语言服务，而 `ports/editor_lsp.rs:77-86 language_for()` 对
`EditorMode::Analysis` 直接返回 `None`（`mode != General → None`），所以分析模式一个会话都拿不到。

### 已经在跑的部分（服务本体，**不要重做**）

“Python LSP 还没开发”是错觉——`plugin-prototype-design.md` 的第四刀（宿主起真 server）已交付并
记 ✅。逐项核过源码：

| 能力 | 位置 | 状态 |
| --- | --- | --- |
| 起 server：`python -m jedi_language_server`、后台 `initialize`（15s 超时）、失败记原因不重试 | `ports/editor_lsp.rs:371-395` / `:216-244` | ✅ |
| 生命周期：按需启动 / 空闲回收 / 手动启停 / 崩溃拦截（四态） | `ports/editor_lsp.rs:196-276`，工作台 1s 一拍 `workbench/src/view.rs:2547-2564` | ✅ |
| 协议客户端：`initialize` / `didOpen` / `didChange` / `didClose` / `shutdown` | `lsp/client.rs:275-394` | ✅ |
| provider：补全 / hover / code action（都按 `(client, uri)` 构造，**同一 client 可复用**） | `lsp/bridge.rs:48` / `:106` / `:178` | ✅ |
| 通用模式 `.py` 文档全链路：didOpen → provider 装配 → 事件认领 → 诊断进内核 | `view/host/session.rs:571-610`、`exec/pump.rs:57-87`、`results/errors.rs:18` | ✅ |
| 生产装配真的调了 | `workbench/src/view.rs:209-210` `editor_lsp::attach(&editor_service)` | ✅ |

**因此 §15.17 的手不是“造服务”，只是“把已有的会话接到单元上”**：provider 不需要新类型，
`LspSession` 只需要一个单元级 uri，`client` 由所有单元共用。

### 已核事实（方案依据，全部本仓源码）

| 事实 | 位置 |
| --- | --- |
| 会话就是「共用一个 client + 本文档 uri + 语言 id」三件套，没有别的状态 | `lsp/host.rs:39-46 LspSession{client, uri, language_id}` |
| 端口三个方法：`service(文档)` / `drain_for(文档)` / `wants(文档)`，全以 **DocumentId** 为键 | `lsp/host.rs:49-65` |
| 一个常驻 server 已经同时服务多份文档，事件按 `uri` 认领 | `ports/editor_lsp.rs:92-119`（`uri_for` / `claim_events`） |
| `didOpen` / `didClose` 由**面板**发，不是宿主 | `view/host/session.rs:584-597` |
| 服务是否该被回收只看「有没有 `.py` 文档」 | `ports/editor_lsp.rs:186-193 active_document_count` |
| 单元诊断只能一处重建（内核集合只有 `clear` + `push`） | `view/cell_diagnostics.rs:68 apply(state, found, exec, cx)` |
| 内核诊断类型可直接从 `lsp_types::Diagnostic` 转 | `lsp/mod.rs:19-21` 注释（`DiagnosticSet: From<lsp_types::Diagnostic>`） |

### 接线清单（6 处，落点已定）

| # | 位置 | 改动 |
| --- | --- | --- |
| 1 | `lsp/host.rs` | 端口加两个**带默认实现**的方法：`cell_service(&DocumentId, cell_id) -> Option<LspSession>`（默认 `None`）、`drain_for_uri(&str) -> Vec<LspEvent>`（默认空）。默认值保证现有 `FakePort`（`:190`）与测试零改动 |
| 2 | `ports/editor_lsp.rs` | `language_for` 加单元分支：`Analysis` 时按**单元语言**判（Python → `python`）；新增 `uri_for_cell(document, cell_id)` = `untitled:Rds-<doc>-c<cell>`；`drain_for` 的实现抽成 `drain_for_uri(uri)` 复用；`active_document_count` 改为「`.py` 文档 **或** 含 Python 单元的分析文档」（否则 server 会在需要它时被回收） |
| 3 | `view/host/notebook.rs` | 面板新字段 `cell_lsp: HashMap<String, CellLsp{ session, version }>`；`ensure_cell_editor` 之后 `sync_cell_lsp(cell)`：`did_open(uri, language_id, 单元正文)` + 装 `LspCompletionProvider` / `LspHoverProvider`；Change 回调里 `did_change(uri, version, 正文)`（session 与 version 通过 `Rc<RefCell<…>>` 共享给订阅闭包）；删单元 / 关文档时 `did_close` |
| 4 | `view/cell_diagnostics.rs` | `apply` 加第四参 `lsp: &[lsp_types::Diagnostic]`：来源标「语言服务」，与词法/语义（「语法」）、执行（「执行」）在同一趟 `clear` + push 里合并 |
| 5 | `view/host/notebook.rs::rebuild_cell_diagnostics` | 现取 `cell_lsp` 里该单元最新一批 LSP 诊断，传给 `apply` 第四参；非 Python 单元传空 |
| 6 | 事件泵 | 沿用现有面板泵：`drain_for_uri(cell_uri)` → 转 `Diagnostic` → 存 `cell_lsp` → `rebuild_cell_diagnostics` |

### 必须实测的风险（动手前先验，不靠推断）

0. **环境已就绪（2026-11-09 实测；原“本机没有 jedi”的结论已作废）**：`jedi-language-server`
   0.47.0 装在 `D:\python-UV\lsp`（uv venv，基于 cpython-3.12.14；`UV_CACHE_DIR=D:\python-UV\cache`、
   `UV_PYTHON_INSTALL_DIR=D:\python-UV\python`，**解释器 / venv / 缓存全部在 D 盘、不落用户目录**，
   `pyvenv.cfg` 的 `home` 已指向 `D:\python-UV\python\…`）。`D:\python-UV\` 本来就在用户 PATH 里、且该目录**没有 `python.exe`**
   （只有 uv / uvx / ruff / jj / fossil / uvw），所以把 `jedi-language-server.exe` 复制进去后
   `Get-Command jedi-language-server` 命中 `D:\python-UV\jedi-language-server.exe`，
   **既按 PATH 设计走，也不劫持全局 `python`**。
   **顺带查出一个真 bug**：0.47.0 的包**没有 `__main__`**，`python -m jedi_language_server` 直接报
   `No module named jedi_language_server.__main__`；原 `spawn_server` 硬编码这一方式，**装了也起不来**。
   已改为**优先 PATH 上的 console script、仅 `NotFound` 才回退 `python -m`**（`ports/editor_lsp.rs`
   的 `spawn_server` + 新增 `spawn_wired`），编译通过、应用已重启。
   遗留一条未改：**脚本执行 / `resolve("python")` 仍会解析到用户目录的 3.14 shim**（venv 的
   `Scripts` 不在 PATH 的 `python` 名位）；LSP 走 console script 不受影响，Python **单元执行**
   仍用系统 python。
1. **多 `untitled:` 文档：已实测通过**（2026-11-09，脚本 `.rds/tmp/lsp_probe.py`）：一条连接
   `did_open` 两个 `untitled:Rds-doc-1-c{1,2}`，`os.` 返回 457 条、`jso` 返回 `json` 1 条。
   服务端 capabilities 实测：completion / hover / definition / codeAction / signatureHelp /
   documentHighlight / documentSymbol / references / rename / executeCommand / workspaceSymbol。
   **注意 `signatureHelp` 我方接不上**：`vendor/gpui-base/src/input/editor/lsp/mod.rs:39-56` 的
   `Lsp` 只有 6 个槽位（completion / code_action / hover / definition / document_color /
   semantic_tokens）+ `show_document`，没有签名帮助槽位，v1 不接。
   另：`.py` 通用模式的 **F12 跳定义没接 LSP**（`session.rs:471-495` 只装补全 / hover / code action，
   `install_definition` 只在 SQL 分支）——属通用模式的独立缺口，不在 A1 范围。
2. **单元内坐标是否需要换算**：不需要——单元是独立内核实例，LSP 返回的 range 就是单元正文坐标，
   直接进该单元的 `DiagnosticSet`（与"文档行号偏移"无关，这一点此前被误判过）。
3. **R / Julia 不在本方案内**：`editor_env::resolve` 目前只解析 Python；R 服务还要先定"是否真要
   R 内核单元"（§16.2 B 组待拍板）。

### 验收口径（若批准）

- 假端口用例：Python 单元装补全 provider、文本/SQL 单元不装；LSP 诊断进单元且**敲键后不清失**
  （与词法诊断合并正确）、非 Python 单元不受影响。
- 真机：`.rdsnote` 里 Python 单元敲 `import os` 后 `os.` 出补全；故意写未定义名字看是否有波浪线。
- 未装 `jedi-language-server` 的环境必须**如实无服务**（不假装、不 panic）。

### 外部参考调研（GitHub 实测，2026-11-09）

本地 13 个竞品仓库没有任何 notebook 客户端实现（前文已核），故转 GitHub 检索。查询与命中
（GitHub 仓库搜索 API 实调）：`jupyter lsp in:name,description` → 47 条；
`notebook language server protocol cells in:description`、`marimo notebook language server lsp`、
`polynote notebook language server` → **均 0 条**。

| 项目 | 星 | 语言 / 状态 | 核心机制（读源码/README 所得） | 对 A1 的取舍 |
| --- | --- | --- | --- | --- |
| `jupyter-lsp/jupyterlab-lsp` | 2002 | TS，活跃 | **虚拟文档**：每个 cell 一个 URI；可选「影子文件系统」——在 `virtual_documents` 目录落盘真实文件，拦 `didOpen/didChange/didSave` 把 cell 内容增量写进文件（`python_packages/jupyter_lsp/jupyter_lsp/virtual_documents_shadow.py` 自带 `apply_change` 增量合并）；server 声明 `requires_documents_on_disk: false` 时整段短路不落盘 | **机制最完整的业界答案**；但落盘那条我们不需要（见实测 ②） |
| `microsoft/vscode-jupyter-lsp-middleware` | 9 | TS，**已归档**（2021→2023） | 专职「notebook cell ↔ LSP」中间件，cell URI 映射 + 消息转发 | 已归档且栈不同，只作机制旁证 |
| `TheSquake/epycell` | 11 | **Rust**，2026-06 | 终端 Jupyter；**每个 cell 编辑时 spawn 一个自造 `epycell-lsp`**，经 ZMQ 桥到 kernel 拿「运行中命名空间」补全 | 同语言栈，但走「per-cell 一个 server」；我们一 server 多文档（实测 ①），不采用 |
| `ArneshBanerjee/zed-jupyter` | 20 | Python + Rust ext，2026-09 | **反例**：不做 per-cell LSP，而是把 notebook 与 `# %%` percent script **配对**，LSP/执行都作用在那份 `.py` 上；自带 stdlib LSP 只给 `.ipynb` 做 JSON/nbformat 校验 | 绕开问题而非解决；notebook 内没有真正的语言服务 |

**我们自己的三条实测**（探针 `.rds/tmp/lsp_probe.py`、`lsp_probe_diag.py`、`lsp_probe_change.py`）

| # | 待验假设 | 做法 | 结果 |
| --- | --- | --- | --- |
| ① | 一条连接能否服务多个无文件文档 | 同一连接 `didOpen` 两个 `untitled:` 文档各请求补全 | ✅ `os.` → 457 条、`jso` → 1 条 `json` |
| ② | 无磁盘文件能否拿到**诊断** | `didOpen` 语法错误 `def broken(:`，等 3s 收 `publishDiagnostics` | ✅ 1 条：`SyntaxError: invalid syntax`，`severity=1`，range line 0 char 11–12，`source=compile`，**uri 即 `untitled:`** |
| ③ | client 发**全量** `didChange` 是否被接受（server 声明 `change: 2` 增量） | `os.` 补全 457 条 → 全量替换为 `jso` → 再补全 | ✅ 无 error，457 → 1（`json`），**全量同步被正确应用** |

**据此收敛出的三条设计确认**：
1. **不需要影子文件系统**：jedi 对 `untitled:` 的补全与诊断都工作，不落盘、不碰用户目录。
2. **不需要 per-cell server**：一个常驻 server 服务所有单元（`epycell` 式 per-cell spawn 只会多进程）。
3. **不需要改同步模式**：既有 `LspClient::did_change`（`lsp/client.rs:368`，全量 `contentChanges`）可直接复用，
   不必为 `change: 2` 另做增量合并（jupyter-lsp 的 `apply_change` 不引入）。

## 15.18 对齐 Jupyter：内核按 kernelspec 启动（2026-11-09，**已实现**）

### 口径

用户原话「希望可以对齐 Jupyter」。把「接入 Jupyter」按 A–E 五层算过账后的结论是：
**A（内核协议 ZeroMQ 四通道）早已接上，C（kernelspec 标准）才是缺的那层**。没接 C 的可见
后果只有一个但很硬：**R / Julia 单元永远是灰的**（旧 `registry.rs` 把 `ready:false` 写死），
并且 Python 单元会跑在 PATH 上那个 3.14 shim 而不是装了 ipykernel 的 venv。接 C 一次解决三件事：
R/Julia 亮、Python 跑对解释器、与机器上已有 Jupyter 共用同一套 kernelspec。

**不做**：B（Jupyter Server：要分发并常驻 Python 守护进程 + 管 token/端口/WS 多路复用，只买到
「生命周期托管」而这层自写更可控）；D（内嵌 JupyterLab：`crates/kernel/src/lib.rs:4` 明写 GPUI
无 DOM）；E（nbformat / `.ipynb` 读写：等 ipynb 口径拍板）。

### 落点（内核侧 3 文件 + editor 侧 4 处）

| 文件 | 改动 |
| --- | --- |
| `crates/kernel/src/registry.rs` | 全文重写：`KernelLaunch{argv,env,interrupt_mode}`（`ipykernel()` / `placeholder()` / `is_launchable()`）、`KernelInterruptMode{Message,Signal}`、`probe_python()`（**一次子进程**同时拿 `sys.executable` / `sys.prefix` / `find_spec('ipykernel')`）、`kernelspec_data_dirs()`、`scan_kernelspecs()`、`spec_from_kernelspec()`、`detect_kernels()` 双路（kernelspec 优先 + 旧探测兜底）。kernelspec 条目 id = **`ks:<kernel_name>`**（命名空间，不撞旧探测 id）；6 个单测 |
| `crates/kernel/src/lib.rs` | 导出 `KernelInterruptMode` / `KernelLaunch` |
| `crates/kernel/src/session.rs` | `spawn(python)` 变薄包装（转调 `spawn_spec`，保住既有调用点与集成测试）；新增 `spawn_spec(launch, kernel_name)`；`run_kernel_launch` 按 argv 模板拼命令（`{connection_file}` 替换 + `env` + stdin/stdout/stderr 全 null）；`ConnectionInfo.kernel_name` 参数化 |
| `crates/editor/src/shared/notebook.rs` | `ensure_kernel(cmd)` 保留（内部转 `KernelLaunch::ipykernel`）；新增 `ensure_kernel_spec(&spec)`；二者共用私有 `ensure_kernel_with` |
| `crates/editor/src/view/host/notebook.rs`（`run_kernel_cell`） | 原来「resolve 拿 id → 再回查 spec 取 `command`」改成直接用 resolve 返回的**条目本身**。回查会把 `launch` 丢掉，只剩下一条可执行路径，R / Julia 就起不来 |
| `crates/editor/src/notebook/kernel.rs` | 测试辅助补 `launch`；新增 `legacy_explicit_id_falls_back_after_kernelspec_takeover` |
| `crates/editor/src/ports/editor_kernels.rs` | 测试构造补 `launch` |

### 三条硬约束的落实

1. **不落用户目录**：解释器 / venv / uv 缓存全在 D 盘；connection file 仍走 `std::env::temp_dir()`
   （`session.rs` 既有行为不变）。
2. **按 PATH 设计**：`kernelspec_data_dirs()` 里补了 `jupyter --paths --json` 报的 data 目录。
   必须补的原因在依赖源码里：`jupyter-zmq-client-1.0.1` 的 `dirs.rs:60` / `:115` 明确留着
   TODO「Use the `sys.prefix` from python」，**venv 的 `<prefix>/share/jupyter` 不在默认扫描范围内**
   ——本机 `jupyter` 命令原本不存在、`%APPDATA%\jupyter\kernels` 也不存在，直接扫会得到**空表**。
   补法沿用 jedi 那次的手法：`D:\python-UV\lsp\Scripts\jupyter.exe` 复制到 `D:\python-UV\jupyter.exe`
   （`D:\python-UV\` 已在用户 PATH，目录里没有 `python.exe`，不劫持全局解释器）。实测
   `jupyter --paths --json` → `data: ["D:\\python-UV\\lsp\\share\\jupyter", "C:\\Users\\sling\\AppData\\Roaming\\jupyter"]`。
3. **不另造 LSP**：内核侧只提供 provider 接口 + `lsp-types` 数据模型（`DiagnosticSet: From<lsp_types::Diagnostic>`），
   client / 起进程 / 生命周期由 `crates/editor/src/lsp/` 承担（已交付，本轮未改）。

### 裸 `"python"` 的绝对化（关键坑）

`uv pip install ipykernel` 生成的 `kernel.json` 里 `argv[0]` 是**裸 `"python"`**，按它启动会跑到
PATH 上那个 3.14 shim。`spec_from_kernelspec()` 的规则：`argv[0]` 无路径分隔符 → 用该 spec
所属环境（由 `<prefix>/share/jupyter` 反推 `<prefix>`）的解释器**绝对化**；绝对路径不存在 →
`ready=false` + note「内核启动命令不存在（环境可能已删除）」。本机实测 `detect_kernels()`：

```
KernelSpec { id: "ks:python3", display_name: "Python 3 (ipykernel)", language: Python,
  command: "D:\\python-UV\\lsp\\Scripts\\python.exe", ready: true, note: None,
  launch: KernelLaunch {
    argv: ["D:\\python-UV\\lsp\\Scripts\\python.exe", "-m", "ipykernel_launcher", "-f", "{connection_file}"],
    env: [], interrupt_mode: Message } }
```

### 验证（本轮实测，逐项）

| 项 | 结果 |
| --- | --- |
| `cargo check -p rds-kernel --lib --tests -j 1` | exit 0，0 warning |
| `cargo test -p rds-kernel -- --test-threads=1` | **9 passed / 0 failed / 2 ignored**（ignored = 需真内核） |
| 同上再加 `--ignored`、`RDS_KERNEL_PYTHON=D:\python-UV\lsp\Scripts\python.exe` | **2 passed / 0 failed**，15.61 s（真起内核 → 握手 → 执行 → 富输出 → error 回传） |
| `cargo check -p rds-editor --lib -j 1` / `--all-targets -j 1` | 均 exit 0（工作区重新变绿） |
| `cargo test -p rds-editor --lib -- --test-threads=1` | **768 passed / 3 failed / 1 ignored**（基线三条固定失败）；新用例通过。同轮另有一条 `exec::execution::tests::queue::cancel_right_after_submit_still_targets_the_job_connection` 偶发失败，单独复跑 3 次全过 → 判偶发，不归因本轮 |

### 已知限制（记录在案，不是遗漏）

- **`interrupt_mode = "signal"` 未落地**：IRkernel 声明 signal，但 Windows 没有给子进程投递 SIGINT
  的标准方式，硬杀会丢内核态，所以 `Interrupt` 仍走 control 通道 `InterruptRequest`。已在
  `session.rs` 模块文档标注为已知限制。
- **旧内核 id 的兼容**：`ks:` 接管后旧探测 id（`python` / `python-venv` / `r` / `julia`）不再产出。
  `default_kernel` 失效会静默降级（`resolve_kernel` 第 2 步，早就如此）；**单元级显式
  `ExecutionSource::Kernel("python")` 现在退化为「同语言第一个可用内核」**，不再把老笔记的单元
  永久卡在「内核不在注册表里」（新用例钉住）。带 `ks:` 前缀的 id 查不到仍如实报错。
- **R / Julia 仍不亮**：本机没装 R / IJulia，逻辑已就绪——装上 IRkernel / IJulia、kernelspec 一出现即可用，不必再改码。
- signatureHelp 仍接不上（vendor `Lsp` 无该槽位）；**A1（Python/R/Julia 单元的语言服务）仍未开工**，与本轮无耦合。

## 15.19 P0 三条真 bug 修复（2026-11-09，**已实现**）

§16 盘点里判为「用起来就是错的」级别的三条，本轮逐条修完。三条的共同点是**都不是缺功能，
而是错的**：单元跑完永远停在「执行中」、复制单元两个共用正文、波浪线在没跑过的单元上复活。

### B1 跨文档回执抢食 → 单元永久停在「执行中」

**机制**（行号为本轮改动前的状态）：多面板共享同一执行队列。`view/host/exec/pump.rs:246/248`
每拍先 `drain_script_notes` 再 `drain_cell_notes`，两个都是**全取**
（`exec/queue.rs:281/:290` 的 `queue.drain(..).collect()`）；取完之后视图层才判
`if note.document != self.document { continue; }`（`view/host/notebook.rs:692`、
`view/host/env.rs:188`）。回执此时已经离开队列，`continue` 就是**丢失**——归属面板的单元
再也等不到结论，永久 Running。

**SQL 主通道早就修过同一个坑**：`pump.rs:250-251` 的原注释写着「多面板共享同一执行队列：
只取本文档回执…否则空闲面板的泵会抢先 drain 走别的文档结论并丢弃」，实现是
`shared/exec.rs:134` 的 `drain_exec_for` → `channel.drain_for(document)`。**单元与脚本两条
回执通道从没接上这个口径**。

**修法**（无新状态、无新通道）：

| 位置 | 改动 |
| --- | --- |
| `exec/queue.rs` | 新增 `drain_cell_notes_for(&DocumentId)` / `drain_script_notes_for(&DocumentId)`，共用私有 `drain_matching<T,F>`（`pop_front` 搬运句柄，**不 clone** 大结果，非本轮条目按原顺序 `push_back`） |
| `shared/notebook.rs` / `shared/exec.rs` | 各加一层同名包装，与既有 `drain_exec_for` 同口径 |
| `view/host/notebook.rs::drain_cell_notes` | 换 `drain_cell_notes_for(&self.document)`，删掉「非本文档 continue」的兜底分支 |
| `view/host/env.rs::drain_script_notes` | 同上（脚本通道一并修） |

**用例**：`exec::queue::tests::draining_by_document_leaves_other_documents_in_the_queue` +
`draining_scripts_by_document_also_keeps_foreign_notes`。都走产品入口（`ExecQueue::new` +
真队列，把两条不同文档的回执同时塞进去）：断言 A 的泵只拿到自己的两条、**B 的那条仍在队列**、
随后 B 的泵能取到。区分性：旧实现只有全取入口 `drain_cell_notes()`，这两条断言无法成立。

### B2 复制单元 id 冲突 → 两个单元共用正文

**机制**：`format!("{}-copy", original.id)` 是常数，连点两次「复制单元」都产出 `c1-copy`；
`ensure_cell_editor` 见 id 已存在直接 `return`，第二个副本**没有编辑器实例**，两个单元按 id
取到同一个实例、键入串到第一个里。

**修法**：已占用就退到 `c1-copy-2`、`-3`…（`while state.cells.iter().any(|cell| cell.id == copy_id)`，
`view/host/notebook.rs::notebook_duplicate_cell`）。插入位置仍是 `pos + 1`，所以连点两次后
顺序是 `[first, first-copy-2, first-copy]`。

**用例**：`view::tests::notebook_win::cell_copy_ids_are_unique_and_convert_or_delete_clears_error_marks`
（连点两次 → 断言三个 id 互不相同且顺序如上）。区分性：旧实现第二次仍是 `first-copy`。

### B3 转换 / 删除后错误线复活

**机制**：`cell_error_marks` 只在两处清——**重跑**（`notebook_run_cell` 的重跑分支）与
**回执成功**（`drain_cell_notes` 的 Done 分支）。`notebook_delete_cell` 与
`notebook_convert_cell` 都不碰它。于是：SQL 单元跑失败（正文有红波浪线）→ 转 Markdown
（输出清空、该单元根本没再跑过）→ 再转回 SQL → 重建诊断时又把旧位点读回来，**波浪线原地复活**。
删除更直接：单元没了、id 还在 map 里（长会话里是一份只增不减的残留）。

**修法**：删除与转换各加一行 `self.cell_error_marks.remove(id)`。

**用例**：同 B2 那条的第二段（直接往 `cell_error_marks` 塞一条 `ExecMark` → 转类型 → 断言
`contains_key` 为 false；再塞一条 → 删除 → 同样为 false）。区分性：旧实现两处 `remove` 都不存在。

### 验证（本轮实测，逐项）

| 项 | 结果 |
| --- | --- |
| `cargo check -p rds-editor --lib -j 1` | exit 0，3.45 s，0 warning |
| `cargo check -p rds-editor --all-targets -j 1` | exit 0 |
| `cargo test -p rds-editor --lib -- exec::queue::tests --test-threads=1` | **2 passed / 0 failed**（774 filtered）= 三条 bug 的队列级断言单独通过 |
| `cargo test -p rds-editor --lib -- --test-threads=1` | **772 passed / 3 failed / 1 ignored**（30.34 s，总数 776）；3 条失败与基线逐字一致（`legacy::opening_an_analysis_document_builds_a_cell_editor_per_cell`、`notebook_win::analysis_cell_renders_multiple_output_blocks`、`results_a::the_result_header_sorts_from_its_arrow`），归因见 `docs/architecture/ui/gpui-kit-0.9.0-upgrade-report.md` §12。新增 4 条（本轮 3 + §15.18 的 1）全部通过 |
| `cargo build -j 1 -p rds-app` | exit 0 |
| 重启后 `panic` / `ERROR` 行数 | 0 |

### 已知边界

- **B1 的视图层没有跨文档窗口用例**：`view/tests/mod.rs::open_panel` 借用 `&mut TestAppContext`
  并返回 `&mut VisualTestContext`，同一测试里开不了第二个面板。所以 B1 的证明停在队列层
  （产品入口 + 真队列），视图层两处换调用由代码审查兜住。要补窗口级证据得先给 helper 加一个
  不还回 `VisualTestContext` 的变体，属于测试设施改造，本轮没做。
- **`drain_cell_notes` / `drain_script_notes`（全取版）保留**：`view/host` 已不再调它们，但
  `ExecQueue` 上仍留着一个全取入口给「所有面板都要收尾」的场景（用例 `draining_*` 用它断言
  队列真的空了）。若确认无人再用，下一轮可删。

## 15.20 A1：Python 单元的语言服务接线（2026-11-09，**已实现**）

§15.17 把接线清单与三条必须先实测的风险写清楚了，但一行代码都没动（当时判为「方案就绪、未开工」）。
本轮按 §15.17 的口径落地，**只做 Python 单元**（R / Julia 仍卡在 §16.2 B3 的拍板）。

### 开工前的三条复核结论（本轮实测，不再重做）

| 原判为「必须实测的风险」 | 实测结论 | 依据 |
| --- | --- | --- |
| 单元正文没有磁盘文件，jedi 会不会拒绝服务 | **不会**。`untitled:Rds-doc-1-c1`、`untitled:Rds-doc-1-c2` 两个虚拟 uri 各自 `didOpen` / 补全都正常应答（`os.` 返回 457 条） | `.rds/tmp/lsp_probe.py` 两轮实测 |
| 是否要给每个单元起一个 server | **不用**。一条连接服务多份虚拟文档即可，事件按 uri 认领 | 同上（同一次探测里两个 uri 并行） |
| 单元内坐标要不要换算 | **不用**。单元是独立内核实例，服务端返回的 range 就是该单元正文坐标 | 探测返回的 range 与单元内行列一致 |

所以本轮没有引入影子文件系统、没有 per-cell server、没有坐标换算——这三条被 §15.17 标为
「必须实测」的假设都不成立，省掉了最贵的那部分。

### 改动清单（8 文件）

| 位置 | 改动 |
| --- | --- |
| `lsp/host.rs` | `trait LspPort` 加两个**带默认实现**的方法：`cell_service(&DocumentId, cell_id) -> Option<LspSession>`（默认 `None`）、`drain_for_uri(&str) -> Vec<LspEvent>`（默认空）。默认值保证既有假端口与全部旧用例零改动，未实现的宿主 = 「单元级语言服务如实没有」 |
| `ports/editor_lsp.rs` | 新增纯函数 `cell_language_for(CellLanguage)`（**只 Python → `"python"`**）与 `uri_for_cell(document, cell_id)` = `untitled:Rds-<doc>-<cell>`；把 `service()` 那套门（`init_failed` 收尾 → `blocked` 判 → `ensure_started` → `is_initialized`）抽成私有 `ready_client()`，文档级 / 单元级共用一份口径；`drain_for` 的认领逻辑抽成 `drain_claimed(uri)`；新增 `needs_service`（`.py` 文档 **或** 含 Python 单元的分析笔记）与 `has_python_cell`；`active_document_count` 改走 `needs_service`；`impl LspPort` 补 `cell_service` / `drain_for_uri` |
| `shared/env_lsp.rs` | 新增 `lsp_cell_service(document, cell_id)` 与 `drain_lsp_events_for_uri(uri)`（未接端口分别为 `None` / 空） |
| `view/cell_diagnostics.rs` | `apply(state, found, exec, lsp, cx)` 加第四参：`clear` 一趟后依次 push「语法」（Error）、「执行」（Error）、**「语言服务」**（severity 取服务端值、`None` 按 Warning、range 原样） |
| `view/host/mod.rs` | 新字段 `cell_lsp: HashMap<String, CellLsp>`（与文档级 `lsp` 并列） |
| `view/host/construct.rs` | 初始化 `cell_lsp: HashMap::new()` |
| `view/host/notebook.rs` | 新增 `struct CellLsp { session, version, diagnostics, providers_installed }`；`ensure_cell_editor` 的 Change 订阅改走统一入口 `on_cell_text_changed`（Python 单元一并 defer）；`rebuild_cell_diagnostics` 改**三源**；新增 `sync_cell_lsp` / `install_cell_providers` / `uninstall_cell_providers` / `on_cell_text_changed` / `drain_cell_lsp`；删除 / 转换单元时 `did_close` + 移出 map |
| `view/host/exec/pump.rs` | 每拍（60 ms）在 `drain_cell_notes` 之后调 `drain_cell_lsp` |

### 三处关键判据（都是踩过才知道）

1. **`wants()` 必须认「含 Python 单元的分析笔记」**。`active_document_count` 决定服务起不起，
   `wants` 决定泵要不要继续轮询。两者任一漏掉「只有一份 Python 单元笔记」这种情况，结果都是
   服务刚起就被 `reap_if_idle` 回收、泵因「文档不想要」退出、重启后单元永远接不回来。
   `active_document_count` 里若在 `docs.documents()` 的借用期内再叫 `needs_service()`（它再借一次
   `editor.service()`）会 E0502，所以先收集 `Vec<DocumentId>` 再逐个判。
2. **`drain_cell_lsp` 里对 `self.cell_lsp.iter_mut()` 循环内部调 `self.shared.drain_lsp_events_for_uri()`**
   属两个不同字段的分离借用，可行；但 `rebuild_cell_diagnostics`（借 `&self` 全体）必须挪到循环之后。
3. **有 Python 单元就必须有泵在跑**：单元可能是文档打开后才加的，而建面板那次 `sync_lsp_session`
   里还没有单元（那时 `lsp_wants` 为 false、泵没起）。所以 `ensure_cell_editor` 的 Python 分支
   末尾补一次 `ensure_exec_pump(cx)`。

另外两条沿用既有纪律：单元 Change 订阅里**绝不 update 本实体**（一律 `cx.defer` 回面板）；
SQL 词法源保持「补全能力开着」的门控，Python 的语言服务诊断**不受**该门控连坐（诊断不该被
补全档位限制）。

### 用例（4 条，全绿）

| 用例 | 断什么 | 区分性 |
| --- | --- | --- |
| `ports::editor_lsp::tests::cell_language_for_only_python_cells` | 只有 Python → `"python"`，Sql/Markdown/R/Julia → `None` | 旧实现没有这个函数 |
| `ports::editor_lsp::tests::uri_for_cell_is_distinct_per_cell_and_never_collides_with_document` | 同文档两单元不同 uri、不同文档同名单元不同 uri、与文档级 uri 不相等 | 若 uri 不按单元区分，第二、三断言直接红 |
| `view::tests::notebook_lsp::only_python_cells_get_a_language_service_session` | 加 SQL + Python 各一单元后：Python 在 `cell_lsp` 里且 `providers_installed == true`；SQL 不在 | 旧实现 `cell_lsp` 字段都不存在 |
| `view::tests::notebook_lsp::cell_lsp_diagnostics_land_in_the_cell_and_survive_a_rebuild` | 假端口按单元 uri 推一条诊断 → 单元诊断集合里出现源「语言服务」；再走一次 `on_cell_text_changed`（重建）后**仍在** | 若 `rebuild` 三条源各写一遍 `clear`，第二次断言必红 |

视图层两条用假 `LspPort`（只对单元给会话、`drain_for_uri` 只交出自己的事件），不碰真
`jedi-language-server`——验的是面板接线，协议侧已有 `lsp_probe*.py` 实测。

### 验证（本轮实测，逐项）

| 项 | 结果 |
| --- | --- |
| `cargo check -p rds-editor --lib -j 1` | exit 0（首轮 E0609 `new.session.uri` 已修，复检 1m23s） |
| `cargo test -p rds-editor --lib -- view::tests::notebook_lsp --test-threads=1` | **2 passed / 0 failed** |
| `cargo test -p rds-editor --lib -- --test-threads=1` | **776 passed / 3 failed / 1 ignored**（23.80 s，总数 780 = 基线 772 + 本轮 4）；3 条失败与基线逐字一致（`legacy::opening_an_analysis_document_builds_a_cell_editor_per_cell`、`notebook_win::analysis_cell_renders_multiple_output_blocks`、`results_a::the_result_header_sorts_from_its_arrow`），归因见 `docs/architecture/ui/gpui-kit-0.9.0-upgrade-report.md` §12 |
| `cargo build -j 1 -p rds-app` | **第 1~5 次 exit 101**，报错全在并行线（`crates/workbench/src/panels/property_panel/sections.rs:190` 的 `E0423 cannot initialize a tuple struct which contains private fields`——`Pixels(theme.font_size * ui::PROPERTY_GENERAL_LABEL_WIDTH)` 撞 `gpui-fast-0.1.13/src/geometry.rs:2689` 私有字段；同目录另有 `E0425` 与未用变量 warning），**rds-editor 侧零错误**；按纪律未动他人文件，间隔 120 / 150 / 200 s 重试均未消失。并行线提交 `371aafb8 refactor(property_panel): 拆分单文件为模块目录 + DBeaver 对齐` 之后**第 6 次 exit 0**（7m49s），只剩并行线的 2 个 `unused_variables` warning |
| 重启后 `panic` / `ERROR` 行数 | **pid 15948**（StartTime 2026-11-09 8:55:52），`app_run_err19.log` 43 行全为 INFO，`panic|ERROR` 命中 **0** |

### 仍是边界（如实）

- **R / Julia 单元不接**：`cell_language_for` 只认 Python。R / Julia 要先过 §16.2 B3（要不要真做），
  且本机没装 R / IJulia，接了也无法验收。
- **signatureHelp 接不上**：vendor `input/editor/lsp/mod.rs:39-56` 的 `Lsp` 只有 completion /
  code_action / hover / definition / document_color / semantic_tokens 六个槽位 + `show_document`，
  没有签名帮助槽位。要接得改 vendor 内核。
- **通用模式 `.py` 的 F12 跳定义仍未接 LSP**：`install_definition` 只在 SQL 分支
  （`view/host/session.rs`），属独立缺口，与本轮 A1 无关。
- **没有「当前连接切了、语言服务诊断要不要跟着变」的窗口用例**：Python 单元的诊断来自
  jedi，与数据库目录快照无关，A2 那条口径（目录代际）只作用于 SQL 词法源。
- **单元级 `did_close` 只在删除 / 转换 / 会话失效时发**；面板整体关闭时没有显式 `did_close`
  （server 侧残留由 server 被 `reap_if_idle` 回收时整体 shutdown 兜住）。
- **A1 的真机视觉验收仍待你确认**：应用已重启（pid 15948），但「真 `jedi-language-server` 下敲
  `os.` 出补全 / 未定义变量出波浪线 / hover 出类型」这三条只有假端口窗口用例的证明，
  **没有人工目视证据**。若某条不亮，先看 `app_run_err19.log` 里有没有 LSP 相关行，
  再查 `D:\python-UV\jedi-language-server.exe` 能否被拉起（`PATHEXT` 与 console script 两个坑
  见 §15.18 与 `d754fa64`）。

## 15.21 语言面收敛批（2026-11-10，已实现）

**拍板**：用户定「目前只做 python、markdown、sql」——分析单元语言面收敛为
**Python / Markdown / SQL**，R / Julia 不做（§16.2 B3 就此关闭：变体仅为旧 `.rdsnote`
兼容保留，渲染 / 执行链如实降级，不再有创建入口）。本批顺带落了两条快赢
（.py 转到定义、脚本解释器统一），都属拍板语言面的收尾。

| # | 项 | 问题（改前事实） | 改法 | 落点 |
| --- | --- | --- | --- | --- |
| 1 | **Python 创建入口** | UI 上**没有任何入口能造出 Python 单元**：底部「＋ 插入单元」直接加 SQL，空态只有 SQL / 文本，转换只做 SQL↔Markdown——Python 单元只能靠旧文件或测试造出来（§15.20 装的服务因此一个用户都碰不到） | 底部插入行改**三个快捷入口**（SQL / Python / 文本，集合出自 `CellLanguage::offered()` 这一份权威清单）；空态引导卡补「＋ Python 单元」 | `notebook/cell.rs`（`offered()` + R/Julia 注释）、`view/analysis.rs` |
| 2 | **Markdown 单元预览** | Markdown 单元只有源码编辑器（固定高、无渲染态）——「备注」语言看不到排版效果 | Markdown 单元的 ▶ 运行位换「预览 / 编辑」切换按钮；预览开 = 正文按 `TextView::markdown` 渲染（与主编辑器预览同款，高度随内容）；状态在面板 `cell_markdown_preview`（视图偏好，不落 `.rdsnote`），删除 / 转类型时清掉 | `view/analysis.rs`、`view/host/{mod,construct,notebook,editor_body}.rs` |
| 3 | **.py 通用模式 F12** | `install_definition` 只在 SQL 分支挂（自研语义层）；`.py` 走 LSP 分支但没有 definition 转发器——通用模式的「转到定义」名不副实 | bridge 新增 `LspDefinitionProvider`（与补全 / hover / code action 同构：后台线程 `textDocument/definition`，`Location[]`/`LocationLink[]` 统一解析，null / 坏值 = 空）；Lsp 分支挂载 | `lsp/bridge.rs`、`view/host/session.rs` |
| 4 | **脚本解释器统一** | `SystemEnvPort` 对 Python 只按 PATH 候选探测（本机会命中用户目录的 3.14 shim）——而分析单元已随 kernelspec 走 venv 绝对路径（§15.18），**两条 Python 执行线各跑各的** | Python 内置环境**优先内核注册表**：`python_command_from_kernelspecs`（`ks:` 命名空间优先、必须 ready 且命令非空）挑出的解释器先探测，不行回落 python→py 候选；展示命令 = 实际解析成功的那个 | `ports/editor_env.rs` |

**用例（6 条，全过）**：`offered_languages_are_sql_python_and_markdown_only`（含 R/Julia
读得进、造不出）、`python_cells_have_a_creation_entry`（空态入口 + 生产入口加出带编辑器
实例的 Python 单元）、`markdown_cells_can_toggle_preview`（开 → `editor-nb-md-preview-*`
渲染态出现 + 面板入集；SQL 单元走同入口无操作；关 → 消失 + 清集）、
`definition_request_maps_locations_to_links` / `definition_links_pass_through_and_null_is_empty`
（假 server 全链路 + 纯解析）、`python_command_prefers_ready_kernelspec_entries`（ks: 优先 /
不 ready 不挑 / 空命令不挑 / 全不可用回 None）。

**验证**：`cargo check -p rds-editor --all-targets -j 1` → 0 错误 0 警告；
`cargo test -p rds-editor --lib -- --test-threads=1` → **782 passed / 3 failed / 1 ignored**
（3 条失败与 §16.5 基线逐条一致，非本批引入）；`cargo check -p rds-workbench --lib -j 1`
→ exit 0（跨 crate 无破坏）。

**踩坑**：新用例最初断言 `editor-nb-cell-source-*`（div 的 id + test_support 观察路径）——
正是 §16.5 那两条固定失败的已知失真路径（gpui-fast 观察层，升级报告 §7 第 5 条）。
改为 `debug_selector`（Button / div 都支持，走的是可靠注册表）后全绿。**后续新用例
一律走 `debug_selector`，别用 `id+test_support` 断言渲染存在性**，直到观察层迁移那轮做完。

**边界（如实）**：
1. F12 的目标若在**别的文件**（如 stdlib 源码）：show_document handler 不认的 scheme 落回
   内核默认（当前文档内移动），无副作用——打开外部源码文件是宿主职责，不在本批。
2. 解释器统一只覆盖 **Python 内置环境**；R / Rustc 维持 PATH 探测（R 已拍板不做；Rustc 无
   kernelspec 概念）。`detect_kernelspecs_for_python` 在 `cfg!(test)` 下短路成空表——探测
   结果依机器而异，测试只锁挑选逻辑。
3. Markdown 预览是**显式切换**（按钮），不是 Jupyter 的「失焦即渲染」——后者要焦点跟踪，
   属另一档交互改造；`.rdsnote` 不存预览开关（换机不跟着走）。
4. 并行线在途：Quick Open 批次① 已由并行会话提交（`37597ac2`）、S0 目录 rename 在途——
   本批全程未碰 `quick_open` 任何文件。

## 15.22 折叠命令：键盘 / 菜单 / 命令面板（2026-12-05，已实现）

**病根不是"没实现折叠"，是"只有鼠标"**。取证：`model::fold::spans` 早已算候选
（括号组 / 块关键字 / 缩进 / 跨行字符串注释），`EditorState::new` 把 `mode` 设成
`LayoutMode::code_editor(...)`（`folding: true`）→ `update_fold_candidates` 会把候选拉进
`display_map`，行号栏 chevron（`element.rs`）与单击折/展全通。全仓 `crates/editor/**` 对
`"fold` / `fold.toggle` / `unfold` **零命中**——没有键位、没有菜单项、没有命令面板项。

| # | 段 | 改法 |
| --- | --- | --- |
| 1 | **内核（私有 patch）** | `display_map` 是 `pub(super)`，`EditorState` 没有按行折叠的公开面。补 5 个方法（`vendor/gpui-base/src/input/{editor/display_map/display_map.rs,base/state.rs}`，均带【项目私有 patch】注释）：`fold_candidates()` 读口、`toggle_fold_at_row(row)`、`unfold_row(row)`、`set_all_folded(folded)`、`folded_count()` / `fold_candidate_count()` |
| 2 | **正文动作** | `body/mod.rs`：`toggle_fold_at_cursor` / `unfold_at_cursor` / `set_all_folded` / `folded_count` / `fold_candidate_count` + 私有 `cursor_row`（`cursor_offsets().first()` → `offset_to_point`）。折叠态**不在正文层缓存**：写走内核、读也回内核读 |
| 3 | **命令表（4 条）** | `editor.fold-toggle`「折叠 / 展开」、`editor.fold-unfold`「展开」、`editor.fold-all`「全部折叠」、`editor.unfold-all`「全部展开」；`PALETTE_AND_MENU`，分组 `Group::Edit`，**不进工具栏**（`ToolbarItemId` 是持久化布局目录，加条目要迁移用户布局） |
| 4 | **谓词** | `SpecView.can_fold`（`with_profile` 里 `!profile.fold.is_none()`）+ `foldable`。**不看候选数**（候选是文本的函数，空文档按钮亮着、按下去不折，与 VSCode 一致），**不看只读**（折叠是视图形态，不该要写权限） |
| 5 | **键位** | `ctrl-shift-[` / `ctrl-shift-]`（VSCode 同键；内核只绑 `ctrl-[` / `ctrl-]` 缩进，全仓无人占用）、`ctrl-alt-shift-[` / `]`。VSCode 的「全部折叠 / 展开」是 `Ctrl+K` 和弦，本仓键位表是平表、无和弦，改同族键 + Alt |
| 6 | **分发** | `commands.rs` 4 个 `doc_action!`（`ALL` 34 → 38）、`dispatch::HANDLED`、`edit_commands::route`（→ `Route::Panel`：只改内核收/展、不动文本）、`panel/view::handle` 四条分支（→ `Landing::Done`，无候选时内核返回 `false` 也不假装折过） |

**踩到的真坑（`Ctrl+Shift+]` 会没反应）**：内核 `unfold_at` 只认"**严格位于**折叠区间内部的行"
（`line > start_line && line < end_line`），而 `Ctrl+Shift+[` 折完之后光标仍停在块的**首行**上，
所以直接用 `unfold_at` 恒返回 `false`。新增 `unfold_row`：先看手柄行本身是否折起，再退化到
`unfold_at`（展开包住该行的块）。这一条由 `panel_fold.rs` 首跑抓出来（`left: 1, right: 0`），不是推断。

**用例（5 条，全过）**：`panel_fold.rs` 4 条（`fold_toggle_and_unfold_act_on_the_cursor_row` 双向 + `unfold_row`
收场、`folding_a_row_without_a_candidate_is_a_no_op_not_a_fake_state`、`fold_all_and_unfold_all_walk_the_registered_candidates`、
`folding_never_touches_the_text`）；`command_table.rs::fold_commands_follow_the_language_fold_plan_not_the_text`
（SQL 可点 / 只读可点 / 未注册语言置灰 / 落点三断言）。计数改动：`edit_commands.rs` 动作表 34 → 38。

**边界（如实）**：
1. `#region` 一类**手动折叠标记**已补（§15.23）；折叠态**不落盘**（会话内，重开全展开）——与 VSCode 的 `foldingState` 不同档，未排期。
2. 状态栏没有"已折 N 块"段；`folded_count()` 已是公开读口，接的时候不用动内核。
3. 折叠区人工验收 V-6/V-7（`ui-todo.md`）仍未做；§16.1 A3「候选双算」不受本刀影响（本刀只读候选，不改计算时机）。

## 15.23 手动折叠标记 `#region` / `-- region`（2026-12-05，已实现）

**病根**：§15.22 收尾时登记的边界之一——`FoldPlan` 只有"缩进 / 括号 / 块关键字"三层来源，
写 `-- region` 的人得不到折叠手柄。要补不是改 UI 回调，而是**给候选计算加第四层来源**。

**改法（两文件）**
| # | 落点 | 做了什么 |
| --- | --- | --- |
| 1 | `fold.rs` `FoldPlan` | 新增 `regions: bool`；`NONE` / `INDENT` 为 `false`，`CODE` / `SQL` 为 `true`。单独一位而不是"有折叠方案就认"，因为 Markdown（`INDENT`）的 `# ` 是标题，`# region` 在那里是一个叫 region 的标题 |
| 2 | `fold.rs` `spans()` | `plan.regions` 打开时在缩进层之后调 `add_regions(text, &mut found, &toks)`，仍走原来的 `settle()` 收口（同起始行留范围最大） |
| 3 | `fold.rs` `add_regions` / `region_mark` / `inside_quoted` | 逐行认三种行注释前缀 `--` / `#` / `//`，标记词 `region` / `endregion`（大小写不敏感、可带名字、不校验名字是否一致）；**栈配对**，可嵌套；只有开或只有闭都不产候选；落在多行字符串 / 块注释内部的标记不算 |

**口径说明（都是刻意的）**
- **不校验名字**：`-- region A` 配 `-- endregion B` 照样折——VSCode 也不校验，校验会让"改名字"变成静默失效。
- **未闭合不折**：折到文末等于凭空造一个假块，与既有"只有闭没有开 → 不产候选"同一条降级口径。
- **不认 `/* region */`**：块注释形态各语言写法不一，且已有"块注释自身跨行即候选"这一条覆盖；先只做行注释。
- **不落盘**：与 §15.22 一致，标记本身是文本，展开态仍在会话内。

**用例（6 条，`crates/editor/model/tests/fold_plan.rs`，全过）**：`a_region_marker_pair_folds_the_lines_between_them`、
`regions_nest_and_pair_on_a_stack`、`half_a_region_produces_no_candidate`、
`region_markers_in_every_line_comment_style_are_recognised`、
`markers_inside_a_multi_line_string_or_comment_do_not_count`、
`indentation_only_languages_do_not_treat_hash_headings_as_regions`。`rds-editor-model` 全量 76 + 11 + 3 + … 全绿。
另有面板层 1 条（`crates/editor/ui/tests/panel_fold.rs::a_region_marker_becomes_a_fold_candidate_in_the_real_panel`）：
正文里**一个括号都没有**、唯一结构来源就是 `-- region` 时，语言档案 → `fold::spans` → 内核这条链
才真的成候选（`fold_candidate_count == 1`、能折、展开后归零、正文一字不动）。

## 15.24 删掉 `PanelState` 里与内核重复的折叠态（2026-12-05，已实现，刀 D-12）

**病根**：按代码复核遗留项时发现"两套真相"——`PanelState` 里有 `folds: BTreeSet<usize>` 与
`toggle_fold` / `is_folded` / `folded()` 三个读口，`reset_view()` 还顺手清它；而 D-10 之后
折叠态的唯一权威在内核（`fold_map` / `toggle_fold_at_row` / `folded_count`）。
`rg 'toggle_fold\(|\.is_folded\(|\.folded\(\)|state\.folds'` 的结论：生产代码**零调用方**，
唯一使用者是 `crates/editor/ui/tests/panel.rs` 两条用例。

**改法（三文件）**：`panel/state.rs` 删 `folds` 字段与「折叠」段三个方法，`reset_view()` 只清滚动
（折叠态由内核在 `rev` 前进重建 `fold_map` 时按新文本重算），责任头补一句"折叠态不在这里"；
`tests/panel.rs` 的 `rev_前进触发重建并清滚动折叠` 改为 `rev_前进触发重建并清滚动`，
删掉专测已删 API 的 `折叠切换返回值与状态一致`；`dialogs/bookmark_manager.rs` 责任注释里
「新栈折叠是 `PanelState.folds`」改为「折叠态在内核」。

**验证**：`cargo build -p rds-editor-ui --tests` 通过（无 unused 告警）；`cargo test -p rds-editor-ui`
38 个二进制全绿。**为什么值得删**：留着它，下一个人接"折叠态落盘"会顺手写进 `PanelState`，
那才真的会出现"界面折了、内核没折"的分裂。

## 15.25 编辑行为三开关接线（2026-12-05，已实现，刀 D-14）

**病根**（§17.1 C1 的落地）：`editor.soft_wrap` / `editor.auto_close` / `editor.smart_indent`
三档在设置页点得动、也落盘，但**新栈没有任何消费点**。`rg smart_indent` 的 9 处命中全在
`crates/settings`；`rg 'SettingsService::(soft_wrap|auto_close|smart_indent)'` 在 `crates/`
**零命中**；registry 声明的消费点 `crates/editor/src/view/host.rs` 是旧栈路径（目录已不存在）。
后果：关掉"智能缩进"，回车照旧按括号缩进——比置灰更糟，因为看不出没生效。

**为什么不能直接让 ui 读设置**：`rds-editor-ui` 门禁 ② 只允许依赖 `editor_model` 与
`gpui-kit`（见 `crates/editor/ui/Cargo.toml` 头注释），反向依赖 `rds-settings` 就是违规。
所以通道是「app 读设置 → 推给视图 → 视图转给正文 → 正文渲染时落内核」。

**三段实现**：
1. `crates/editor/ui/src/body/edit_prefs.rs`（新）：`EditPrefs { soft_wrap, auto_close,
   smart_indent }`（默认全开，与内核 `code_editor` 默认、设置出厂值三方一致）+
   `EditorBody::set_edit_prefs` 只记期望值、`flush_edit_prefs` 在 `render` 里比一次
   （`edit_prefs_wall` ≠ 期望值才写），三档分别落内核 `set_soft_wrap` / `set_auto_close` /
   `set_smart_indent`。**落值必须在 render**：三个 setter 都要 `&mut Window`，而设置变更的
   回调口（`Shared::bookmark_options` 那条 `Fn(&mut App)`）没有窗口。
2. `crates/editor/ui/src/panel/view/edit_prefs.rs`（新）：`EditorView::set_edit_prefs` 一条转发，
   与 `set_bookmark_options` 同一条纪律（视图不留第二份真相）。放在新文件是因为
   `panel/view/mod.rs` 已 1196 行（门禁 ⑦ 硬线 1200）。
3. `crates/app/src/editor_gateway.rs`：建面板时按 `SettingsService::{soft_wrap, auto_close,
   smart_indent}` 灌一次（与书签两档同一个位置）；新增 `reapply_edit_prefs` 把改动重灌到所有
   已打开视图。`crates/app/src/editor_install.rs` 里**复用** `install_bookmark_options` 那条
   插座（它本来就随任何设置改动触发）——不为这两档新开一条插座，少一处"要记得调"的地方。

**顺手删谎**：`crates/settings/src/registry/entries/editor.rs` 三条 `consumer` 从旧栈路径改成
`crates/app/src/editor_gateway.rs::AppEditorGateway(...)`；`crates/settings/src/model/editor.rs`
三条字段注释同步（"render 权威同步点"→"app 建面板灌 + reapply 重推"）。

**内核回读口（vendor patch）**：`vendor/gpui-base/src/input/base/state.rs` 补
`is_soft_wrap` / `is_auto_close` / `is_smart_indent` 三个只读口——原来的 setter 没有 getter，
测试只能证明"我们记了期望值"，证明不了"内核收下了"。

**验证**：`crates/editor/ui/tests/edit_prefs.rs`（新，2 条）——建窗后三档内核值 = `(true,true,true)`；
推"全关"并出一帧后内核 = `(false,false,false)`；推回默认后恢复；重复推同一份不改内核。
`cargo test -p rds-editor-ui` 39 个二进制全绿（38 + edit_prefs）。

**仍未覆盖**：`editor.show_line_numbers` 属同一族但内核**连 setter 都没有**
（`vendor/gpui-base/src/input/base/mode.rs:280 line_number()` 只读，值在 `LayoutMode`
构造期定死）；要接得先给 vendor 补口。`editor.fold_*` 关键字表同理待查（本轮未动）。
本轮只接这三档，其余见 §17.4。

### 15.25.1 gpui-kit 0.12 迁移后的复验（2026-12-06）

0.12 升级（`6c4f092a`）把我那三个 vendor 只读口一并带过来了
（`vendor/gpui-base/src/input/base/state.rs:14282/14287/14292`，带「项目私有 patch」注释），
D-14 因此解冻。复验时发现升级报告 §10.2 记的 `rds-app --test editor_gateway`
**2 passed / 79 failed** 确实是本刀引入的，根因与修法：

- **根因**：`SettingsService::soft_wrap` / `auto_close` / `smart_indent` 三个读口写的是
  `cx.global::<Settings>()`，而 `crates/app/tests/editor_gateway.rs` 从不调
  `SettingsService::init`，全局未注册 → 建面板时就 panic 在 `App::global`。
  书签两档（`bookmark_hover_note` / `bookmark_column`）之所以没踩到，是因为它们早就写成
  `try_global` + 出厂默认兜底。
- **修法**（`crates/settings/src/service/editor.rs`）：三个读口改成同一口径
  `match cx.try_global::<Settings>() { Some(s) => .., None => Editor::default()... }`。
  只影响"全局未注册"这一个场景（真机上 `SettingsService::init` 必在启动时跑），
  不改正常路径读数。
- **复验**（全量重建后，`CARGO_INCREMENTAL=0`，`-j 2`）：
  - `cargo check -p rds-editor-ui --tests` → `Finished` 3m51s，零 warning
  - `cargo test -p rds-editor-ui` → 38 个测试块全 ok / 0 failed（含 `edit_prefs` 2 条）
  - `cargo test -p rds-app --test editor_gateway` → **81 passed / 0 failed**


## 15.26 折叠四项接线（2026-12-06，已实现，刀 D-15）

**病根**：`editor.show_folds` / `indent_folding` / `fold_open_keywords` / `fold_close_keywords`
四档"点得动、也落盘、没人读"。新栈折叠候选在**装高亮工厂时**就按 `profile.fold` 定死了
（`body/mod.rs` 的 `install_highlighter`），设置值没有链路能进去；总开关 `set_folding` 更是零调用。
§17.4 记的十项零消费点里，这一组是"同一个 `FoldPlan`、一次改完"的那包。

**三层落点**（与 D-14 同一条纪律：app 读设置 → 推视图 → 视图转正文 → 正文按需落内核）：

1. **model 层加运行期覆盖**（`crates/editor/model/src/fold.rs`）
   - `FoldOverrides { indent: Option<bool>, blocks: Vec<(String, String)> }` + `EMPTY`：
     档案 `FoldPlan` 是"这门语言**能**折什么"（`blocks` 是 `&'static`），设置是"用户**要**折什么"，
     只能运行期叠加；两层分开，同一份档案被多个文档共用时互不污染。
   - `spans_with(text, plan, over)`：`spans` 保留为"空覆盖"的薄封装。
     缩进层按 `over.indent.unwrap_or(plan.indent)` 决定跑不跑；块关键字配对时**用户词表优先**
     （`close_for`：同名开词以设置里写的闭词为准，档案里别的对不受影响）。
   - `FoldPlan::foldable_with(over)`：判"折不折"不能再用 `is_none()`——纯文本档案 + 非空自定义词对
     是**能折**的，用 `is_none` 判会把这条设置吞掉。
   - `parse_pairs(opens, closes)`：半角/全角逗号都认、逐项 `trim`、空项丢弃、按序号配对取较短长度。
2. **ui 层把口径钉进工厂**（`crates/editor/ui/src/body/fold.rs` 重写，29 → 约 210 行）
   - `FoldSpec { plan, overrides }`：三个高亮器（自研词法 / tree-sitter / syntect）都按它算候选；
     `FoldOptions { show, overrides }` 是宿主推来的设置投影，默认 `show = true`、空覆盖。
   - `EditorBody::set_fold_options`：覆盖层变了就**立刻**用新 `FoldSpec` 重装高亮工厂
     （候选由它算，拖到渲染会晚一帧）；总开关只记期望值。
   - `EditorBody::flush_fold_options`：`render` 第一段的同步点，与 `flush_edit_prefs` 并排，
     值变才写内核 `state.set_folding(show, window, cx)`。
   - `set_profile` / `set_sql_dialect` 重装工厂时改用 `self.fold_spec()`：换语言不再把用户的
     缩进开关 / 自定义关键字丢掉（原先直接读 `profile.fold`）。
   - `install_highlighter` 的判空改成 `!plan.is_none() || spec.foldable()`。
3. **app 层读设置并重灌**（`crates/app/src/editor_gateway.rs` / `editor_install.rs`）
   - `fold_options_from_settings(cx)`：唯一的翻译点，两处口径写进注释——
     `indent_folding` 开 → `None`（听档案，不给纯文本硬开缩进折叠）、关 → `Some(false)`；
     自定义两串走 `parse_pairs`。
   - 建面板灌一次 + `reapply_fold_options`；后者复用 `install_bookmark_options` 那条插座
     （与 D-14 的 `reapply_edit_prefs` 同一拍，不新开插座）。
   - `settings/src/service/editor.rs` 四个读口从 `cx.global::<Settings>()` 改成 `try_global` +
     出厂默认——这正是 D-14 那 79 项 `editor_gateway` panic 的成因，先手一起处理掉。

**vendor 侧两处补丁（`vendor/gpui-base`）**：

- `EditorState::is_folding()`（`state.rs`，`set_folding` 旁）：上游只有写口没有读口，
  无法断言"关折叠真的落进内核"。与 `is_soft_wrap` / `is_auto_close` / `is_smart_indent` 同一条口径。
- `InputHighlighter::fold_candidates_are_authoritative()`（`editor/highlighting.rs`，默认 `false`）：
  原「空候选不覆盖已有候选」的私有 patch 是为外供候选的高亮器写的，但它同时让
  "关掉缩进折叠"永远清不掉旧候选。现在由**自己从文本算候选**的三个高亮器覆盖成 `true`，
  全量/增量两条刷新路径都在该标志为真时允许空结果写回；外供候选的适配器行为不变。

**验证（全量重建，`CARGO_INCREMENTAL=0`、`-j 2`）**：

- `cargo test -p rds-editor-model --test fold_plan` → **36 passed / 0 failed**（新增 5 条：
  缩进关掉只留结构块、纯文本 + 自定义词对能折、用户闭词压过档案、`parse_pairs` 的逗号/空格口径、
  `EMPTY` 覆盖等价于不带覆盖）
- `cargo test -p rds-editor-ui` → **39 个测试块全 ok / 0 failed**（新增 `tests/fold_options.rs` 3 条：
  `show_folds` 落内核回读、关缩进后候选数归零、纯文本 + 自定义词对候选数 0 → 1）
- `cargo check -p rds-app --tests` → `Finished` 1m20s，零 warning
- `cargo test -p rds-app --test editor_gateway` → **81 passed / 0 failed**

**关键字口径的一个已知取舍**：设置出厂值（`CASE,BEGIN,IF,LOOP,WHILE,FOR,REPEAT` / `END`）
按旧栈同一份词表全局生效——旧栈 `0bbae7f5`（`FoldKeywords::defaults()` 与设置默认同值，
对**所有**文档的扫描生效）就是这条路。新栈 model 层的 `SQL_BLOCKS` 刻意不含
`WHILE/FOR/REPEAT`（`FOR UPDATE` 会等一个不相干的 `END`），所以 D-15 接上默认词表后，
SQL 里 `FOR UPDATE` 这类写法**可能**与后文的 `END` 误配。这是设置文本与档案取舍的不一致，
不是接线错误：要避开就在设置页把这三个词去掉（现在它真的会生效了）。

**未覆盖（如实）**：折叠态是否落盘（C7）、状态栏「已折 N 块」（C8）不在本刀；
`show_line_numbers` 仍需先给内核补 setter（`LayoutMode` 构造期定死），未动。


## 16. 遗留总账（2026-11-09 全量盘点）

**盘点口径**：文档声明（§一 ~ §15）+ 代码内 `TODO|FIXME|未接线|暂不支持|暂不|遗留|待接线`
全扫（`crates/editor/src` 命中 45 处，其中 39 处是【遗留 #N】历史编号注释、对应能力都已交付，
只剩措辞）+ 设置项消费核对 + 各文件行数实测。逐条按**调用链五段**（类型定义 → 生产者 →
通道/事件 → 宿主消费分支 → 落盘/回放）核对：整链闭合的不进本表（记进 §16.7），缺一段才算。

**本表按"谁能拍板"分档**，与旧文档的"按优先级"不同——因为剩下的项里，卡在代码上的
（§16.1）和卡在决定上的（§16.2）不该混在同一张优先级表里排。

### 16.1 可继续推进（代码侧，无需产品/成本决定）

| # | 项 | 证据 | 现在的影响 | 处置 |
| --- | --- | --- | --- | --- |
| A1 | **per-cell 语言服务会话**（分析模式的单元补全/诊断） | `ports/editor_lsp.rs:25-27`「v1 只服务 Python（`.py`）；分析模式（`.rdsnote`）暂不服务；Markdown 留后」；主编辑器装 provider 只在 `view/host/mod.rs` / `session.rs` 两处 | **SQL 单元那半已交付**（§15.8 补全 + §15.14/15.15 诊断）；**Python 单元已交付**（§15.20）；R / Julia 随 §16.2 B3 拍板**不做**（2026-11-09 语言面收敛 Python / Markdown / SQL） | **剩余清零**：R / Julia 不做即无剩余；Markdown 单元无需语言服务（无 server，备注语义） |
| A2 | **连接变更未订阅** | §15.15 未覆盖 2；`rebuild_cell_diagnostics` 每次现取快照，但触发点是敲键/执行 | 切连接 / 切 Schema 后，已有单元的语义诊断要下一次敲键或执行才按新快照刷新 | **已修（§15.16，2026-11-09）**：不订阅，改「目录快照代际 + render 权威同步点」——同一份 `Arc` 重复推不涨，真换目录才涨，面板重绘时整批重建 |
| A3 | **折叠候选双算未合并** | §15.3 第 1 条：前台 `sync_fold`（`fold::install`，全文）与后台 scan（`fold::spans`，全文）各算一次，后者每编辑一拍 | 纯 CPU 重复，未见卡顿；合并会改候选刷新时机（后台成为唯一来源），属行为变更 | **有意推迟**，等折叠区人工验收（`ui-todo.md` V-6/V-7）确认后再动 |
| A4 | `save_cell_update` 死代码 | `ports/result_service.rs:105`，全仓 `grep save_cell_update` 仅 1 命中（定义本身），零调用方；注释自述「遗留的单格更新路径（无调用方；T2a 批量提交已取代它）」 | 无运行时影响；留着会误导"单格更新还走这条路" | **已删（§15.16，2026-11-09）**；模块文档改为"单格回写不在这里，要恢复请接 T2a 批量链" |
| A5 | `inline_completion` 置灰（B1 预留） | §八 B1：设置项 `disabled` + 默认关 + hint「能力已预留」（`crates/settings/src/registry/entries/editor.rs:203`）；新栈唯一的 `CompletionProvider` 实现是 `crates/app/src/sql_completion.rs:45`，只覆写 `completions` / `is_completion_trigger`，内核 `inline_completion`（`vendor/gpui-base/src/input/editor/lsp/completions.rs:177`）走默认 `None` | 用户看到开关但点不动（刻意的） | **放开 `disabled` 时必须同步覆写 `inline_completion`**，否则从"刻意的灰"变成"静默失效"。registry 里 `consumer` 写的是旧栈路径（`crates/editor/src/lsp/completions.rs`），改现状见 §17.3 第 4 条 |

### 16.2 需你拍板（产品口径 / 成本量级 / 架构取舍）

| # | 项 | 证据 | 卡在哪 | 需要你定什么 |
| --- | --- | --- | --- | --- |
| B1 | 标签方案 B（结构化 `tags: Vec<String>`）/ C（全局 Tag System） | §十二：现只有 A「说明即标签」（`#tag` 约定，schema / sidecar 零变更） | 数据层：B 要 schema + sidecar 迁移；C 是远期系统 | 走 B 还是维持 A？C 是否进路线图 |
| B2 | 修饰符高亮（readonly / deprecated） | `view/highlight.rs:217`（`token_modifiers: Vec::new()` + 注释「暂不用：主题侧也未映射」） | 三处同时缺：内核 `decode_semantic_tokens` 不消费 `token_modifiers_bitset`；主题无 modifier token；SQL 词法没把 readonly/deprecated 判为独立 type | 值不值得改 vendor 内核 + 扩主题？**先得定"SQL 里哪些 token 算 readonly/deprecated"**（现在没有这个概念） |
| B3 | ~~R 内核单元（只有语言标签）~~ | `notebook/cell.rs` | — | **✅ 已拍板（2026-11-09）：不做**。单元语言面收敛 **Python / Markdown / SQL**：R / Julia 变体仅为旧 `.rdsnote` 兼容保留（渲染 / 执行链如实降级），不再有创建入口（`CellLanguage::offered()` 是唯一权威清单）。落地见 §15.21 |
| B4 | `view/host/` 继续降到 500 行内 | 实测（2026-11-09）：`render.rs` 833 / `session.rs` 759 / `notebook.rs` 715 / `toolbar/render.rs` 648 / `construct.rs` 633 / `mod.rs` 632 / `format.rs` 561 | 都是"单一职责但行数大"，再降必须拆方法体（改结构，不是无损搬运） | 接受到哪一档？还是维持现状（拆分纪律已证明无损搬运的空间已用尽） |
| B5 | 高亮 token 自定义 A+B | §十一：三层全硬编码，无配置入口；内核 `HighlightStyleResolver` 支持包一层用户覆盖 resolver（可行） | 配置层：无入口 | 是否立项（scope 级匹配已明确不做） |
| B6 | 分析笔记的环境维度不可改 | `view/host/notebook.rs:380`「环境维度暂不在此菜单改（分析环境跟随通用模式解释器）」 | 菜单只有连接/会话级动作 | 分析笔记要不要独立环境选择（= 又一个 per-cell/每笔记的执行上下文问题） |

### 16.3 已排期（口径已定，不重复讨论）

| 项 | 口径 | 证据 |
| --- | --- | --- |
| P3 钻取关联数据（右键值 → 查关联表） | 用户明确「下期」；`ColumnDetail.references` 已就位，取数链路现成 | §一 P3 |
| 执行上下文模型（per-context 独立连接 / 事务 / 取消） | 讨论定稿未开工，**0.2.4 不实现**；方案 A/B/C 与待拍板项见 `../connection/execution-context-model.md` | §二 |

### 16.4 已知边界（记录在案，别当遗留重复立项）

| 项 | 证据 | 为什么不是遗留 |
| --- | --- | --- |
| analyze 路径结果无列类型 / 注释 | `ResultSet` 无类型字段 | P1 已按「无注释」如实处理（§四） |
| `explain_sql` 部分方言返回 None → 「暂不支持生成执行计划」 | `view/host/exec/tx.rs:45-53` | 方言能力边界，不是没接线：能出计划的方言已出 |
| 函数手册的官方文档 URL | workbench 按「引擎 + 函数名」生成 | 需真实环境验证后定口径（§九） |
| hover 补列类型 | `annotate_types` 多数表达式返回 `Unknown` | 依赖 sqlglot 语义层，暂不做（§九） |
| 补全候选被截断时界面未标注 | `language/completion.rs:93`（字段有、界面没摆） | 现有候选表远未触发上限；留着给状态栏/诊断用 |
| 尾随注释在格式化后丢失 | 已过时（2026-11-22 换 lax 后不再丢） | 旧引擎 `generate_pretty` 的行为；现由 §十 第四轮对拍守着（`sig_fail` 恒 0） |
| 未闭合字符串时签名帮助可能误弹 | §八 A 方案边界 | 补上闭合引号即正确 |
| 不可见字符「替换符号」渲染 | §六：内核 `RangeDecorationStyle` 仅 `Fill`/`Frame`，无 replacement 字形 | ⛔ 不硬做，等内核能力 |
| 单元诊断只画波浪线、不做跳转 | §15.15 未覆盖 3 | 位置就在单元里眼前，跳转需求未出现 |
| 书签交互无自动化断言（双击/编辑/删除、hover 像素） | §十二：headless 下对话框按钮点击分发不可靠 | 已知测试设施限制，靠人工验收 |
| 大文件无痛上限 | `ports/editor_exec/runner.rs` 741、`quick_open/model/tests.rs` 588 | 同一类型只能有一个 trait impl 块；再降只能改结构 |

### 16.5 测试与验收基线（现状，不是待办）

| 项 | 现状 |
| --- | --- |
| `cargo test -p rds-editor --lib -- --test-threads=1` | **782 passed / 3 failed / 1 ignored**（总数 786，2026-11-10 §15.21 后；= §15.20 基线 776 + 本批 6 例全过：语言面 1 + Python 入口 1 + Markdown 预览 1 + definition 2 + 解释器挑选 1）。三条固定失败：`view/tests/legacy.rs:58`（渲染树找不到 `editor-nb-cell-source-c1`）、`view/tests/notebook_win.rs`（多输出块）、`view/tests/results_a.rs`（表头排序箭头）——归因见 `../ui/gpui-kit-0.9.0-upgrade-report.md` §7 第 5 条（gpui-fast 观察层口径，非产品缺失） |
| `ui-todo.md` §五 V-1 … V-8 | **8 项全 ⬜**（V-1 对话框关闭残影 / V-2 右 Dock 草稿行 / V-3 导航树虚拟行 / V-4 列类型警示行 / V-5 标题栏折叠还原 / V-6 书签图标在 gutter 最左 / V-7 有说明折叠行箭头常显+横线 / V-8 悬停说明气泡）。判的是"画面有没有"，自动化观察层读不到，只能人工目视 |
| `cargo check --workspace` | 不通过：`windows` crate `STATUS_STACK_BUFFER_OVERRUN`（环境限制，只用 `-p` 单 crate） |
| `cargo check -p gpui-base --all-targets` | 必失败：bench `text_view_scroll` 缺 `gpui_fast_platform`（只用 `--lib`） |

### 16.6 工程与协作

| 项 | 现状（2026-11-09 实测） | 处置 |
| --- | --- | --- |
| origin/main 未推送 | ✅ **已推送（2026-11-10）**：161 个提交上到 `fb380196`，`git rev-list --left-right --count origin/main...main` = `0	0`。旧记录「本地领先 106/150 未推送」已过期；推送前另存过一份本地 bundle（`../rds-main-backup-20261109.bundle`） | — |
| 外部线在途 | `git status --short` 除本模块外有三条线：① insight 线 `docs/architecture/insight/prototypes/eda/eda.html`（M）+ 6 个未跟踪（`insight-correlation-l1-spec.md`、`col-bool/col-date/col-num/col-text/eda-by-type.html`）；② 导航树线 `crates/database/src/nav_view/{rows,chrome,nav_view,tests}.rs`（M）；③ 结果面板统计线 `crates/result_panel/src/{ports,grid/stats,panel/data,panel/lifecycle}.rs`（M，只加了 `StatsItem` 模型与字段、消费端未接，曾一度拦住 `rds-editor` 编译） | 一律不碰；被他们拦门禁时等其改完再重跑，不改别人的文件 |
| 结果面板遗留 | 维护在 `result-panel-handoff.md` §2.4，本模块不重复；剩余缺口是**渲染期尚未消费事实档** | 跨 crate，归结果面板线 |

### 16.7 本轮（2026-11-08 ~ 11-09）已闭合 17 项，别重复立项

| 项 | 落点 |
| --- | --- |
| 折叠关键字贯通后台扫描 | §15.4（原 §15.1 第 1 条） |
| 右键菜单 SQL 执行项 | §15.5（原 §15.1 第 2 条） |
| 书签行号漂移校正（记录校准） | §15.6 + §十二（原 §15.1 第 3 条本是过时记录） |
| 文档漂移 7 处注释 | §15.11（原 §15.2） |
| 四处大文件拆分（`editor_exec` / `quick_open` / `dialogs` / `host/mod`） | §15.3 + §15.12 |
| 跳转后自动弹书签说明（内核跳转 pin） | §15.10 |
| hover 300ms 延迟 | §15.13 |
| 脚本执行超时可配 | §15.9（原 §15.1 第 5 条） |
| 分析模式逐单元补全 | §15.8（原 §15.1 第 4 条） |
| 逐单元诊断（词法/语义） | §15.14 |
| 单元执行错误进单元诊断 + 快照每次现取 | §15.15（闭合 §15.14 未覆盖 1、2） |
| `save_cell_update` 死代码删除（§16.1 A4） | §15.16 |
| 目录快照代际 → 切连接不必等敲键（§16.1 A2） | §15.16（闭合 §15.15 未覆盖 2） |
| kernelspec 内核发现（对齐 Jupyter 的 C 层） | §15.18 |
| B1 跨文档回执抢食（单元/脚本通道按文档取） | §15.19 |
| B2 复制单元 id 冲突 | §15.19 |
| B3 转换/删除后错误线复活 | §15.19 |

## 17. 按代码复核的遗留总账（2026-12-05）

**复核口径**：本轮不引文档结论，逐条在源码里找"生产者 / 通道 / 消费分支 / 落盘"四段，
能指出具体 `file:line` 的才进表；只有测试构造、生产零调用方的一律算"未接线"。
命令：`rg 'toggle_fold\(|\.is_folded\(|\.folded\(\)'`、`rg smart_indent`、`rg 'inline_completion'`、
`rg 'ipynb|variable_browser'`、`rg 'cell::parse|to_json\('` 等，结论如下。

### 17.1 真实缺口（代码证据闭合）

| # | 项 | 代码证据 | 影响 | 处置 |
| --- | --- | --- | --- | --- |
| C1 | **`editor.smart_indent` 开关静默失效** | `rg smart_indent` 命中 9 处，全在 `crates/settings`（`registry/entries/editor.rs:183` 声明的消费点 `crates/editor/src/view/host.rs` 是旧栈路径，`crates/editor/src` 已不存在）；内核有口 `vendor/gpui-base/src/input/base/state.rs:13958 set_smart_indent`，新栈**零调用**。同病还有 `soft_wrap` / `auto_close` 两档 | 用户把开关关掉，回车缩进行为不变——比"置灰"更糟（看起来能用） | **已修（D-14，§15.25）**：app 建面板灌 + `reapply_edit_prefs` 重推 → 正文 render 同步点落内核；`tests/edit_prefs.rs` 断言内核回读值 |
| C2 | **`Layer::Dirty` 脏区层无生产者** | `crates/editor/ui/src/body/mod.rs:823` 注释自述「脏区层（`Layer::Dirty`）仍待接」；`decorations()` 只装 inlay + diagnostics；`Kind::Dirty` 只出现在 `tests/body.rs` / `tests/overlays.rs` | 改了哪些行没有 gutter 标记（VSCode 的 dirty-diff 槽缺） | 需先定语义：是"相对磁盘快照的差异"还是"本次会话的编辑过行"；定了再补生产者 |
| C3 | **`set_inlay` 无生产调用方** | 定义 `body/mod.rs:666`；`rg set_inlay\(` 只有定义本身，`inlay::apply` 每次拿空集跑 | 参数名 / 类型提示（M7-7-4）没有数据来源，装好的层永远空 | 归 M7-7-4；数据源要么走 SQL 语义层，要么走 LSP `textDocument/inlayHint` |
| C4 | **重命名无入口** | `crates/editor/services/src/lsp/client.rs:269 rename_params` 只有 `tests/lsp_caps_client.rs:221` 调用；没有命令、没有 provider、没有"应用编辑"的路径 | 符号/别名重命名（M7-7-3）不可用 | 归 M7-7-3；最小刀＝一条命令 + 词法级别名重命名（不依赖 LSP） |
| C5 | **`.ipynb` 与变量浏览器全无** | `rg 'ipynb|variable_browser|变量浏览器'` 在 `crates/` **0 命中** | M7-7-8 未开工 | 单独一轮设计（进出都要 cell 模型，与 `cell_scan` 的 `# %%` 口径要对齐） |
| C6 | **旧 JSON 版 `.rdsnote` 打开就是 JSON 文本** | `crates/app/src/editor_adapter.rs:1067` 只换 `spec`（`preset::ANALYSIS`）、`:1107 text.set_text(&id, &content)` 原样灌正文；`save`/`save_as`（`:850`/`:803`）写回同一份文本；`crates/editor/model/src/cell.rs:272 parse` / `:266 to_json` **生产零调用方**（只 `tests/cell_note.rs`） | 历史 JSON 笔记打开不可读；保存不会写坏（只是原样回写） | 口径建议：按"旧数据不要"，不做迁移，只在打开时给一句提示；要迁移再单开刀 |
| C7 | **折叠态不落盘** | `PanelState` 已不再持有折叠（§15.24）；内核 `fold_map` 在 `rev` 前进时按新文本重建 | 重开文档全展开（VSCode 的 `foldingState` 无对应） | 未排期；要做得先定"按起始行还是按行锚" |
| C8 | **状态栏没有「已折 N 块」** | `crates/editor/ui/src/chrome/status_bar.rs` 的 `build()` 段清单（320–520）无折叠项；`Body::folded_count`（`body/mod.rs:794`）是现成读口 | 鼠标点 gutter 折了块，除了画面没有文字反馈 | 可选：加一个 `Slot::Right` 段，刷新点与 `fold_by_tag` / 内核 fold 变更同拍 |

### 17.2 已复核为"闭合"（别重复立项）

| 项 | 证据 |
| --- | --- |
| 书签持久化三铁律 | `crates/app/src/editor_ports/meta.rs:96` 打开项目库 `file_bookmarks`、`:121` 读（库里没有时用 sidecar 旧数据一次性迁移）、`:224` 写；项目外文件会话内（`:181` 对应用例 `editor_meta.rs::bookmarks_of_files_outside_any_project_are_session_only`） |
| 折叠唯一真相在内核（本轮 D-12） | 删掉 `PanelState.folds` 后，`rg 'toggle_fold\('` 只剩内核 patch 的 `toggle_fold_at_row` 与 `body::fold_by_tag` |
| `#region` 折叠标记（本轮 D-11） | `crates/editor/model/src/fold.rs` `FoldPlan.regions` + `add_regions`；面板层用例 `panel_fold.rs::a_region_marker_becomes_a_fold_candidate_in_the_real_panel` |
| 分析模式切格 | `crates/editor/model/src/cell_scan.rs` 是唯一判据，`app/editor_run.rs:151`、`app/editor_cell_outputs.rs:45`、`ui/panel/view/cells.rs:14` 三处都调它，没有第二份切分 |
| hover 300ms 延迟 | §15.13 已落（本轮未触碰该链） |

### 17.3 需你拍板的（不改代码）

1. **C6 旧 `.rdsnote`**：按"旧数据不要"直接不迁移、只提示？还是做一次性 JSON→`# %%` 转换？
2. **C2 脏区语义**：相对磁盘的差异，还是本次会话编辑过的行？
3. **C8 状态栏折叠段**：要不要加（不加也不影响功能，只是没有文字回执）。
4. ~~**C1 顺带**：`registry/entries/editor.rs` 两条 `consumer` 是旧栈路径~~ —— 已随 D-14 改成现状
   （三条改指向 `AppEditorGateway`；D-15 又改掉折叠四项四条；`inline_completion` 那条仍写旧栈路径，
   放开置灰时一起改）。仍写旧栈路径的是**尚未接线**的那几项（`show_line_numbers`、书签两档、
   新文档默认值四项、脚本超时），等各自接线时一并改。

### 17.4 `editor.*` 设置项消费点总账（2026-12-06 复核，D-14 / D-15 后）

复核方法：对每个 key 在 `crates/**/*.rs` 里排除 `crates/settings` 后计数命中，命中还要人眼看是不是
真消费（`indent_folding` 的 5 处全是 `fold_plan.rs` 的测试函数名，不算）。

| key | 新栈消费点 | 结论 |
| --- | --- | --- |
| `editor.soft_wrap` / `editor.auto_close` / `editor.smart_indent` | `app/src/editor_gateway.rs`（建面板 + `reapply_edit_prefs`） | **D-14 已接**（§15.25） |
| `editor.bookmark_hover_note` / `editor.bookmark_column` | `app/src/editor_gateway.rs`（`reapply_bookmark_options`） | 早已接（刀 3） |
| `editor.show_folds` | `app/src/editor_gateway.rs`（建面板 + `reapply_fold_options`）→ `body::fold::FoldOptions.show` → 内核 `set_folding` | **D-15 已接**（§15.26），断言 `tests/fold_options.rs::show_folds_reaches_the_kernel` |
| `editor.indent_folding` | 同上 → `FoldOverrides.indent`（关 = `Some(false)`，开 = `None` 听档案）→ `spans_with` | **D-15 已接**：关掉缩进折叠后候选真的清空（同一测试文件第二条） |
| `editor.fold_open_keywords` / `editor.fold_close_keywords` | 同上 → `parse_pairs` → `FoldOverrides.blocks`，用户词优先于档案 | **D-15 已接**：纯文本 + 自定义词对能折（测试第三条） |
| `editor.show_line_numbers` | 无 | **缺口，但"没有 setter"的判断是错的**（2026-12-06 更正）：内核 `vendor/gpui-base/src/input/base/state.rs:14787 set_line_number(bool, &mut Window, cx)` 存在且只在变更时通知（`:7889` 用例钉住）；`EditorState::new`（`:14527`）建的正是 `LayoutMode::code_editor`，所以现可直接接，无需 patch |
| `editor.default_tab_size` / `editor.default_hard_tabs` | 无（`DEFAULT_TAB_SIZE = 2` 是 `recovery.rs` 的常量，与设置无关） | 缺接线：新文档默认缩进没读设置 |
| `editor.default_line_ending` / `editor.default_encoding` | 无 | 缺接线：新文档默认换行 / 编码没读设置 |
| `editor.env_timeout_ms` | 无（`editor_ports/exec.rs:31 SCRIPT_TIMEOUT_MS = 60_000` 写死） | 缺接线：脚本超时改不动，注释自己写着"沿用旧 crate 的脚本口径" |
| `editor.inline_completion` | 无（`disabled: true`，刻意） | 保持置灰；放开时须同步覆写 `inline_completion`（§16.1 A5） |

一句话：**"编辑行为"组 16 个 key，已接 9 个**（书签 2 + D-14 三档 + D-15 四项）；除刻意的
`inline_completion`（置灰）外，剩六项没有消费点（`show_line_numbers` 需先补内核 setter，
"新文档默认值"四项，脚本超时一项）。这不是"文档没写"，是"写了没接"。
下一刀建议按"新文档默认值四项（tab 宽 / 硬 Tab / 换行 / 编码）"打包，再单独做脚本超时一项。

## 18. 第五轮只读审计（2026-12-06，等 GPUI 单引擎收敛后再动工）

**口径**：不引文档结论，逐条在源码里找"生产者 → 通道 → 消费分支"。只有测试构造、生产零调用方的
一律算断链；文档写了、代码没接的单独列。本轮**未改任何代码**（按用户要求等并行会话的
`gpui-single-engine` 升级落地后再动工）。

### 18.1 本轮新发现（代码证据闭合）

| # | 项 | 代码证据 | 影响 | 建议 |
| --- | --- | --- | --- | --- |
| N1 | **三个谓词位没有生产者** | `crates/editor/ui/src/panel/mod.rs:623 set_has_selection` / `:631 set_has_result` / `:689 set_lsp_ready`：`rg` 全仓只有定义与 `tests/panel.rs` 调用，生产零调用 → `dispatch.rs:30-31` 喂给 `command.rs:91 UiState` 的三格恒为初始值 | ①工具栏「执行选区」（`toolbar.rs:271 ToolbarItemId::ExecSelection` → `editor.execute-selection`，谓词 `command.rs:181 runnable_with_selection`）**永久置灰**；②「导出结果」（`toolbar.rs:437` → `editor.export-result`，谓词 `ui.has_result`）**永久置灰**；③ Python 文档的「签名帮助」（`command.rs:427`，谓词 `ui.lsp_ready`）**永久置灰**。功能本体都在（`Ctrl+Enter` 走 `ExecuteSql` 运行时自取选区、导出对话框 `dialogs/export_result.rs` 在、`Ctrl+Shift+Space` 直发 action 不查谓词），缺的只是"让按钮亮起来"的这一跳 | 最小刀：在 `EditorView` 的选区/结果/lsp 信号拍上回写三个 setter（事件源已有：`StatusChanged` 同批；结果落地与 hub 就绪各有一条） |
| N2 | **编辑器侧 quick_open 是第二份实现，且零消费** | `crates/editor/model/src/lang/quick_open.rs`（`rank_candidates` / `Candidate` / `Query`）与 `crates/editor/ui/src/quick_open.rs`（`build` / `Row`）只被 `crates/editor/model/tests/quick_open.rs`、`public_surface.rs`、`crates/editor/ui/tests/quick_open_widgets.rs` 使用；活的实现是 `crates/workbench/src/quick_open/*`（`host.rs` / `palette/*` / `delegate/*`，由 `view/actions.rs:305` 驱动） | 420 行（`model` 311 + `ui` 109）双份排序/渲染规范，改一处忘一处就是第二套 UX；与项目"不开第二条实现"的规矩直接冲突 | 二选一：删编辑器侧两份（推荐，工作台那份已全功能），或让工作台改调编辑器模型。需你先拍板（涉及 `public_surface` 用例断言） |
| N3 | **保存前不检测磁盘外部改动** | `crates/editor/services/src/fs/mod.rs:126 pub fn external_modified(path, recorded)`，注释自述"保存前比对，避免静默覆盖"；生产零调用，只有 `tests/fs_persist.rs:105` 三条断言 | 别的进程改了这个文件，这边保存会**静默盖掉**对方改动（DBeaver / VSCode 会弹"文件已被修改"） | 接线点：`editor_ports` 的保存路径（打开 → 保存之间记 mtime/大小，保存前比对）；产物三态＝覆盖 / 重新载入 / 取消 |
| N4 | **`editor.show_line_numbers` 其实现在就能接** | 见 §17.4 该行的更正：内核 `state.rs:14787 set_line_number` 有、`:14527` 建的就是 CodeEditor；新栈零调用是"没接"，不是"接不了" | 设置页把「显示行号」关掉，编辑器毫无反应（比置灰更糟：看起来能用） | 三处：`editor_gateway` 建面板灌 + `reapply_*` 重推 + `EditorBody` 渲染同步点落内核（与 soft_wrap 同构） |
| N5 | **折叠态"载体已有、两端全空"** | 旧载体 `crates/editor/model/src/meta/types.rs:187 folds: Vec<FoldSpan>`：只有 `app/src/editor_meta_view.rs:163` 读来显示计数，**无写入**；新载体 `crates/file-meta/src/lib.rs:65 folded_ranges: Vec<FoldRange>`：生产零读写（只有 crate 内用例） | C7 从"未排期"降级为"字段已就位，只缺写/读两端"；重开文档仍全展开 | 定锚（按起始行 or 行锚）后，在 `subscribe_bookmarks` 旁加一条折叠订阅落 `DocMeta`，恢复时 `adopt_folds` |
| N6 | **`editor` context 没有 `ctrl-g`** | `crates/app/src/editor_keys.rs:144` 的 `ctrl-g` 只挂 `RESULT_GRID_CONTEXT`（`FocusRowJump`）；`editor` 段（`:72-118`）无同键，跳转到行只有"点状态栏 `Ln/Col`"一条路（`status_bar.rs:82 SegmentAction::GotoPosition`） | 与 VSCode / DBeaver 同键缺失，纯键盘用户到不了跳转框 | 加一条 `editor` 段的 `ctrl-g` → 打开 `StatusPopup::Goto`（面板内已有 `goto_form()` 与开合回调，不需新设施） |
| N7 | **列级血缘服务无消费者** | `crates/editor/services/src/sql/lineage.rs:168 lineage_column_panel` / `:180 lineage_column_panel_with`：生产零调用；`crates/app/src/sql_lineage_window.rs:239/246` 用的是语句级 `lineage_panel(_with)` | 列级链路（`column_chain_with` 已有）在设计层通、UI 层不接；是否被 `chrome/sql_lineage_cards.rs` 覆盖需确认 | 先判定"cards 是否已表达列级"：是 → 删服务入口；否 → 在血缘窗口加列级页签 |

### 18.2 复核为"闭合 / 不是缺口"（别重复立项）

| 项 | 证据 |
| --- | --- |
| 查找 / 替换 | 内核 `vendor/gpui-base/src/input/editor/search.rs` 的 `SearchSession`（open/next/prev/replace_all）＋ `vendor/gpui-component/src/input/overlay.rs:414 render_overlays`（`input.rs:789` 调用、`:647` 把 `search_panel` 摆在正文上方）；`Editor` 元素 `editor.rs:160` 内部即 `Input::from_state` |
| 编码 / 行尾 | `panel/view/doc_format.rs` 三条宿主命令 ↔ `editor_gateway.rs:2787/2820/2891` 三个分支 ↔ `services/src/fs/encoding.rs` 嗅探/写回 |
| SQL 语言服务 | `crates/editor/model/src/lang/registry.rs:114-128` `SQL_PROFILE.lsp = LspPolicy::Builtin`（早前"仍 Off"的说法已过时）；Python = `On{JEDI, autostart}` |
| 书签持久化三铁律 | `crates/app/src/editor_ports/meta.rs:96/121/224`（项目库 `file_bookmarks`）；项目外文件会话内 |
| 状态栏逐段动作 | `panel/view/status.rs:215-420` 每个 `SegmentAction` 都有渲染分支（语言/方言/缩进/换行/编码/文件信息/跳转/选区/对齐/下一格/不可见字符/多光标），无"点了没反应"的段 |
| 对齐（用户最初那刀） | 两入口：右键菜单（`body/context_menu.rs:147/153`）+ 状态栏「对齐」格（`status.rs:339`）；落点 `panel/view/align.rs:22 apply_align` → `body/mod.rs:1059 align_selection` → `editor_model::align::align_lines`；只读与行数判据在 `align_readiness` |
| 联邦通道事件 | `report_federated_channel`（`panel/view/mod.rs:929`）虽无调用，但生产路径在 `:694`（切通道时直接 emit）→ 是冗余 helper，不是断链 |
| 补全目录 | `prewarm`（`services/src/sql/completion.rs:178`）无调用，但 gateway `editor_gateway.rs:2462` 用 `begin_load` 懒加载 → 不是断链，只是"切连接后第一次补全才拉目录"（P3 性能项，非功能缺口） |
| 命令表闭合 | `model/src/command.rs` 39 条 ↔ `panel/dispatch.rs HANDLED` 39 标签 ↔ `tests/panel.rs` 全覆盖断言 |

### 18.3 `editor.*` 设置项（§17.4 的增补，不推翻）

已接 9 项不变；剩余六项按"现在能不能接"重排：

| key | 状态 | 备注 |
| --- | --- | --- |
| `editor.show_line_numbers` | **可接**（N4） | 内核 setter 已有，三处接线即可 |
| `editor.default_tab_size` / `default_hard_tabs` / `default_line_ending` / `default_encoding` | 未接 | 新文档默认值，读 `SettingsService::editor_defaults`（`:145`）后在开文档路径应用 |
| `editor.env_timeout_ms` | 未接 | `app/src/editor_ports/exec.rs:31 SCRIPT_TIMEOUT_MS = 60_000` 写死；`SettingsService` 已有读写口（`service/editor.rs:131`） |
| `editor.inline_completion` | 刻意置灰 | 放开时同步覆写 provider（§16.1 A5） |

### 18.4 待你拍板（本轮新增，与 §17.3 并列）

1. **N2 编辑器侧 quick_open**：删（推荐）还是并入工作台？
2. **N3 外部改动**：保存前三态（覆盖 / 重载 / 取消），还是先只提示不阻断？
3. **N5 折叠锚**：按起始行（简单、编辑后会漂）还是行锚（准、实现重）？
4. **N7 列级血缘**：`sql_lineage_cards` 是否已算列级表达——是则删服务入口。

### 18.5 审计方法与环境坑（复跑用）

- 死代码清单脚本：`.rds/tmp/audit_dead_pub.py`（`prod=1` = 只有定义处；`test=N` 为测试引用数），
  产出 `.rds/tmp/audit-dead-pub.log` 共 117 条；本轮逐条判定了其中影响功能的 7 条（N1/N3/N4/N5/N7），
  其余为 provider / 构造器 / 测试辅助噪音。
- `PowerShell` 工具本会话多次静默返回空 stdout（`git log` / 长 `python -c` 都中过）：可靠做法是
  命令写进 `.rds\tmp\*.py` 再 `python 脚本 2>&1 | Out-File -Encoding utf8 .rds\tmp\xxx.log`，用 `Read` 读日志。
- 全仓"符号出现次数"统计很慢（>15s 自动转后台），用 `TaskOutput` 轮询。

---

## 19. 第六轮：以代码为准的重审（2026-12-06，单引擎收敛 `92439de0` 之后）

本节**不复用** §18 的任何结论作为前提，全部重新举证。上一轮的 7 条（N1–N7）本轮逐条回到源码复核，
另有 3 条新发现（19.1 / 19.3 / 19.4）比上一轮更硬。

### 19.0 方法：三条反证通道

1. **标签 → 处理器全表枚举**：从 `body/edit_commands.rs::route` 取权威落点表，再把 `editor_gateway.rs`
   的 `command.tag ==` 分支、`RunCommand::parse`、workbench 的 `doc_commands` 端口三者合并成"宿主侧
   实际能接的标签集合"，与 `Route::Host` 求差。
2. **生产引用计数**：扫 `crates/**/*.rs`（剔除 `tests/ examples/ benches/`），只数"定义处以外的引用"。
   定义 1 处 + 引用 1 处 = 该符号没有任何生产者。
3. **consumer 文本反查**：设置项 `consumer` 里写的文件路径是否还存在。`crates/editor/src/` 已删除，
   仍指向它的 29 项逐条判定"真未接 / 只是文本旧"。

复跑：`python .rds\tmp\audit2_probe.py` → `.rds\tmp\audit2-probe.log`（15 个符号、45 条命中）。

### 19.1 P0：四条 `Route::Host` 标签在宿主侧没有处理器（新发现）

`Route::Host` 共 **25 个标签**（`body/edit_commands.rs:171-180`），宿主侧有落点的 **21 个**，
差集是下面四条。它们都能从按键 / 工具栏 / 菜单触发，最终都落在
`crates/workbench/src/view/workspace.rs:713` 的 `_ => tracing::debug!(tag, "文档命令未接线")`。

| 标签 | 用户入口 | 宿主现状 | 证据 |
| --- | --- | --- | --- |
| `edit.format` | `Ctrl+Shift+F`（`app/src/editor_keys.rs:87`）、工具栏/菜单「格式化」（`model/src/command.rs:290-296`） | 网关无分支；doc 端口只接 5 个标签 | `editor_gateway.rs:2995-3004`、`workspace.rs:701-715` |
| `lsp.toggle` | 工具栏/菜单/命令面板「语言服务」（`command.rs:499-505`，`places: ALL_PLACES`） | 同上；且 `EditorPanel::toggle_lsp`（`panel/mod.rs:694`）全仓零调用 | 同上 + `audit2-probe.log` |
| `lsp.signature-help` | `Ctrl+Shift+Space`（`editor_keys.rs:91`） | 同上；`SignatureHelpView` / `from_help`（`body/signature.rs:74/132`）生产零构造 | 同上 |
| `result.export` | 工具栏/菜单「导出结果」（`command.rs:486-492`） | 同上；且 `when: has_result` 恒假（19.2），属双重死 | 同上 |

- 派发链是通的，断在最末一环：`panel/view/mod.rs:1129 / 1150 / 1178` 三个 `on_action` → `handle(tag)`
  → `Route::Host` → `HostCommand` 进 sink → 网关 → doc 端口 → `:713` 丢弃。
- 后果：**按下去没有任何反馈**（无 toast、无状态栏提示、日志还只是 `debug`）。这与本项目自己写下的口径
  「按了没反应比没有更糟」（`panel/dispatch.rs:34` 注释）直接冲突。
- 交互层已经做到了"能点"：`HANDLED`（`panel/dispatch.rs:61-101`）与 `tests/panel.rs` 的全覆盖断言
  只保证"ui 侧声明了处理器"，**不覆盖宿主侧**——这是断言口径本身的盲区。
- **2026-12-06 进展**：`edit.format` 已补宿主处理器（19.10，`editor_gateway.rs` 新增分支）；
  `lsp.toggle` / `lsp.signature-help` / `result.export` 三条仍断，等 19.9 的裁决（19.10 末尾）。

### 19.2 P1：三个谓词位仍无生产者（复核 N1，本轮更精确）

`UiState` 的唯一装配口 `panel/dispatch.rs:26-38` 是从面板读的，所以问题在于**面板字段没人写**：

| 字段 | 初值 | setter | 生产调用 | 受影响命令 |
| --- | --- | --- | --- | --- |
| `has_selection`（`panel/mod.rs:322`，初值 `:359`） | `false` | `:623` | 0（仅定义） | `editor.execute-selection`（`command.rs:365-371`，`runnable_with_selection`） |
| `has_result`（`:323`，初值 `:360`） | `false` | `:631` | 0 | `editor.export-result`（`:486-492`） |
| `lsp_ready`（`:331`，初值 `:364`） | `false` | `:689` | 0 | `editor.signature-help`（`:426-432`） |

- 状态栏走的是**另一份** SpecView：`panel/view/status.rs:73` 自己算
  `lsp_ready: self.panel.lsp_active() || self.panel.lsp_policy().is_builtin()`。
  于是同一时刻"状态栏说有语言服务、命令表说没就绪"——两处口径不一致，本身就是缺陷。
- 「执行选区」是唯一一个"谓词死了但处理器活着"的：绕过按钮直接派发 `run.execute-selection`
  能跑（`editor_run.rs:45`，空选区由 adapter 拒绝）。
- **2026-12-06 进展**：`has_selection` 已接生产者——`render` 每帧现算（`panel/view/mod.rs:1028`），
  用例 `tests/panel_toolbar_chrome.rs::has_selection_predicate_follows_the_kernel_selection`；
  `has_result` / `lsp_ready` 仍 0（前者与 `result.export` 同一条链，后者等 19.9 的 LSP 裁决）。

### 19.3 P1：SQL 格式化整条链缺"落地点"（新发现，本轮最大一块）

三段都在，缺的是把它们连起来的那一步：

| 段 | 现状 | 位置 |
| --- | --- | --- |
| 算法 | 完整：切分 → 逐条改写 → 原位回填 + 光标映射 + 失败逐字保留 | `editor/services/src/sql/format.rs:118 plan`（底层 `rds_sql::formatter`，`lax_sql::format_text` 真实现） |
| 设置 | 11 项旋钮 + 「保存时格式化」全在册 | `settings/src/registry/entries/sql_format.rs`；`model/sql_format.rs:55` |
| 落点 | **零** | `plan` / `formatting_dialect` / `transpile` 生产调用均为 0；`options_from_settings` 仅 `app/src/main.rs:217` 用于设置页预览 |

- 直接后果：`Ctrl+Shift+F`、菜单「格式化」、`sql_format.format_on_save` 三者全部无效；
  设置页那 11 个旋钮只改得动"预览样例"，改不动用户正文。
- `sql_format.format_on_save` 的 `consumer` 写着 `crates/editor/src/view/host/format.rs::format_on_save_enabled`
  （`entries/sql_format.rs:221`）——那个目录**已删除**。这是目前最明确的"文档写了、代码里没有"的证据。
- 与 `sql.translate` 区分：转译（`sql.translate` / `sql.translate.to`）走 `app/src/sql_translate.rs`，是**通的**；
  两者共用同一个 services 文件，但格式化这一半没接落点。

### 19.4 P1：外部 LSP 链路整体未启动（Python 档）

- 语言档案里 Python 明确声明了外部服务：`lang/registry.rs:139` `lsp: LspPolicy::On { … }`（autostart）。
- 但 `LspHub` 的全部构造点在 `crates/editor/services/tests/lsp_hub.rs`（16 处命中无一在生产），
  `crates/app/src` 里 `LspHub` / `doc_opened` / `set_lsp_ready` **零命中**。
- 于是：Python 文档的 `lsp_switchable()`（`panel/mod.rs:662`）为真 → 菜单摆出「语言服务」开关 → 按下后
  标签又落进 19.1 的死路。整条链是"档案声明了服务、运行期没有任何进程"。
- 真正的语言能力目前只有 SQL 一路：`app/src/sql_supply.rs:118-158` 的装配口把
  补全 / 语义高亮 / 跳转定义 / hover / code action 挂到内核槽位（`:142` / `:144` / `:148` / `:153` / `:155`）。
- 内核 `Lsp` 结构（`vendor/gpui-base/src/input/editor/lsp/mod.rs:39-57`）的槽位是
  completion / code_action / hover / definition / document_color / semantic_tokens / show_document ——
  **没有 signature help**。所以签名帮助无法走内核，只能走自建弹层；而弹层没有任何数据来源（19.1）。

### 19.5 P2：零件齐、生产零调用的四处（复核上轮）

| 能力 | 零件 | 生产调用 | 结论 |
| --- | --- | --- | --- |
| inlay（类型/参数提示） | `body/inlay.rs`（`normalize` / `apply` / `visible_in` 全有测试） | `body/mod.rs:703 set_inlay` 计数 1（仅定义） | 渲染能力全哑。**2026-12-13 补：0.13.0 内核已有完整 inlay 链路**（见 §19.5 表下注），自建这份是否还留用需重新裁决 |
| 列级血缘 | `services/sql/lineage.rs:168 / 180` | 只在同文件 `#[cfg(test)]` 与 `tests/` | 生产只走 `sql_lineage_cards` 那条 |
| 外部改动检测 | `services/fs/mod.rs:126 external_modified` | 0 | 保存前无三态提示 |
| 折叠态持久化 | `file-meta/src/lib.rs:65 folded_ranges` | 只在 file-meta 自身测试读写；`meta/types.rs:187 folds` 仅 `editor_meta_view.rs:164` 读来计数 | 折叠态不落盘（C7 仍在） |
| 行号开关 | 内核 `set_line_number`（`vendor/gpui-base/src/input/base/state.rs:14787`） | `crates` 内 0 | `editor.show_line_numbers` 无效 |

> **inlay 结论更正（2026-12-13，0.13.0 升级后复核）**：旧结论"`vendor/` 整目录 grep `inlay` 零命中、内核无此能力"**只对 0.10/0.12 成立，0.13.0 已不成立**。0.13.0 内核有完整链路：
> `InlayHintProvider` trait（`vendor/gpui-base/src/input/editor/lsp/inlay_hints.rs:31`）→ `Lsp::update_inlay_hints` 带 100ms debounce 拉取（`:138`）→ 转内部 `Inlay`（`inlays_from_response`）→ 绘制于 `input/base/element.rs:3439-3550` → `sync_inlay_hint_widths` 参与软换行 → 文本编辑时 `adjust` 保持位置。
> 缺口只剩两处：`Lsp::inlay_hint_provider` 默认 `None` 且**上游没给 setter**（字段本身 `pub`，见 `lsp/mod.rs:56/98`），以及本仓还没有 provider 实现。
> 因此 inlay 的性质从"新功能、要自叠 overlay"变成"**接线 + 一个 provider**"；`crates/editor/ui/src/body/inlay.rs` 这套自建渲染应先评估能否下线。

### 19.6 复核后仍成立，以及两条必须更正的旧结论

仍然闭合（本轮重新抽过证据）：书签三铁律与项目库 `file_bookmarks`（`editor_ports/meta.rs:96/121/224`、
`store/src/persistence/file_bookmark_store.rs:99`）；编码/行尾三命令（`doc.set-newline` / `doc.reopen-encoding` /
`doc.save-encoding` ↔ `editor_gateway.rs:2791/2822/2891`）；对齐双入口（右键 + 状态栏 → `panel/view/align.rs`）；
状态栏逐段动作穷尽；`run.*` 八条经 `editor_run.rs:41-53` 全落地；`sql.lineage/resources/explain/translate/tx`
与 `help.function-manual` 在网关有真分支；`doc.open/save/save-as/panel.close/view.history` 在 workbench 端口。

更正两条（上一轮写得不准，本轮以代码为准改口）：

1. **查找替换不是我方自研 overlay**：`crates` 内 `SearchSession` 零命中，键盘注释已写明 `Ctrl+F` 由内核
   `input::Search` 先拿（`app/src/editor_keys.rs:71`）；`vendor/gpui-base/src/input/editor/search.rs` +
   `vendor/gpui-component/src/input/overlay.rs` 是**内核自带**。这块的"闭合"是继承了内核，不是我方实现。
2. **分析模式不是"只有外壳"**：切分在 `panel/view/cells.rs:47`（`cell_scan::scan`），逐格执行是
   `editor_adapter.rs:608-659` 每格一条 `ExecRequest`，整批由 `NotebookRunner` 排程（`editor_gateway.rs:3410-3426`），
   输出走逐格卡片栈（`editor_output_view.rs:169`）。真正缺的是**跨格持久内核**——每格独立请求、独立进程，
   没有共享会话，所以没有 `In[n]`、没有跨格变量、没有流式输出累积。这是"形态有了、语义没到"，不是"没有执行"。

### 19.7 P3：29 个设置项的 consumer 口径漂移

`entries/` 下仍写 `crates/editor/src/...` 的共 **29 项**：`editor.*` 10、`sql_format.*` 11、
`result_panel.*` 7、`sql_analysis.*` 1。逐条判定的结果是"文本旧"混着"真未接"：

| 分组 | 判定 |
| --- | --- |
| `result_panel.*` 7 项 | **已接**：`app/src/editor_result_view.rs:707-736` 注入 `set_type_style` / `set_hidden_status_commands` / `set_selection_stat_prefs` / `set_group_prefs_initial` |
| `sql_analysis.semantic_diagnostics` | **已接**：`app/src/main.rs:203-208` 装配进引擎 |
| `editor.bookmark_hover_note` / `bookmark_column` | **已接**：`editor_gateway.rs:433-438 / 1497-1500` |
| `editor.show_line_numbers` / `default_tab_size` / `default_hard_tabs` / `default_line_ending` / `default_encoding` / `env_timeout_ms` | **未接**（后者写死 `editor_ports/exec.rs:31 SCRIPT_TIMEOUT_MS = 60_000`） |
| `editor.inline_completion` | 刻意置灰（`service/editor.rs:346-351` 注释写明） |
| `sql_format.*` 11 项 | **已接 10 项**（2026-12-06，`Ctrl+Shift+F` → `editor_gateway.rs`）；`format_on_save` 仍未接 |

- 补充事实：`default_tab_size` 与语言档案存在**语义重叠**——新文档缩进取的是语言档案
  （`tests/panel_language.rs:86` 断言 SQL 默认 2 空格），全局默认值即使接上也会被档案覆盖。
  接之前要先定"档案优先还是设置优先"，不能直接接。
- 建议：本轮之后把 29 条 `consumer` 文本改到新栈路径。现在这份文本会让下一次审计照着旧路径误判，
  属于"文档反向污染结论"。

### 19.8 优先级

1. **P0**（19.1）：四条标签先做二选一——要么补处理器，要么把入口摘掉。**不能留静默丢弃**。
2. **P1**（19.2 / 19.3 / 19.4）：三个谓词位补生产者；格式化接线；Python 外部 LSP 决定接还是降级。
3. **P2**（19.5）：inlay / 列级血缘 / 外部改动 / 折叠态落盘 / 行号开关。
4. **P3**（19.7）：consumer 文本订正 + `default_*` 的优先序裁决。

### 19.9 待拍板（在 §17.3、§18.4 之外新增两条）

1. **格式化落地形态**：`Ctrl+Shift+F` 由 ui 侧直接改正文（`replace_text_keeping_undo`），还是走
   `HostCommand` 交宿主执行？前者无网关往返、撤销粒度自然；后者与转译预览同一条链路。
2. **Python 语言服务**：真接一个外部进程，还是把档案改成 `Off` / `Builtin` 并在状态栏写实
   （现在的状态是"声明了、跑不起来"，用户看到的是开关按不动）。

### 19.10 本轮落地（2026-12-06，四刀，未 push）

按 19.8 的顺序动手，只做"结论已闭合"的部分；需要产品裁决的三条留在末尾。

| 提交 | 刀 | 改了什么 | 验证 |
| --- | --- | --- | --- |
| `47b779e4` | P0-a `edit.format` | 网关新增格式化分支：素材取 `HostCommand`（`text` / `selection` / `offsets`），`window.defer` 里 `replace_text_keeping_undo` 回写（保留撤销），方言走 `open_dialect`、选项走 `options_from_settings`，光标 / 选区按 `plan.cursor` / `plan.selection` 映射，`kept_verbatim > 0` 经 `report_failure` 报账 | `format_command_rewrites_the_document_and_keeps_the_cursor`（真实 `fire` → 输出与 `plan` 逐字一致、光标 = `plan.cursor`、执行通道零提交） |
| `3b78332a` | P1-a `has_selection` | `render` 每帧现算并同步进面板（内核 `InputEvent` 没有"选区变了"，不新增事件） | `has_selection_predicate_follows_the_kernel_selection`（出帧 → 只光标为假 → 选中为真） |
| `5f6cdca7` | P3-a `sql_format.*` consumer | 10 项指向 `editor_gateway.rs` + `editor/services/src/sql/format.rs`；`format_on_save` 如实写"未接线" | `cargo test -p rds-settings` 61 绿 |
| `55abfba0` | 门禁 ⑦ 回填 | 用例搬到 `panel_toolbar_chrome.rs`（`panel_view.rs` 本就在 1200 线）、`panel/view/mod.rs` 压回 1200 行 | `tools/editor-gates.ps1` ⑦ 只剩既有三项基线；`cargo test -p rds-editor-ui` 全绿 |

**这一刀之后仍然断的（不是遗漏，是等裁决）**

| 标签 / 项 | 缺什么 | 卡在哪 |
| --- | --- | --- |
| `result.export` + `has_result` | 宿主处理器 + 谓词生产者（两者必须一起做，否则按钮会亮着却没反应） | 19.9 补第 3 条：导出默认形态（CSV 直导 / 格式菜单 / 先摘入口） |
| `lsp.toggle` / `lsp.signature-help` + `lsp_ready` | `LspHub` 生产零构造；内核 LSP 槽位里没有 signature help | 19.9 第 2 条：Python 接外部服务还是降级 `Off` |
| `sql_format.format_on_save` | 保存流程在 workbench 文档命令口，格式化要插在写盘之前 | 建议单独一刀（保存是高风险路径），开关先保持"已登记、未生效" |
| `editor.show_line_numbers` / `default_*` / `env_timeout_ms` | 仍是老口径 | 19.7 已登记；`default_*` 还要先裁"档案优先还是设置优先" |

**19.9 三条待拍板（本轮问过、尚未得到答复，先按"不动"处理）**

1. 导出默认形态 —— 我的建议：**CSV + 保存对话框（`all = true`）**，与 DBeaver「导出结果集」默认一致，格式菜单留后做。
2. Python 语言服务 —— 我的建议：**档案降级 `Off` + 状态栏写实**（现在的 `On` 是"声明了跑不起来"，比没有更误导）。
3. 保存时格式化 —— 我的建议：**先不接**，开关维持"登记但未生效"，等保存链整体过一遍时一起做。

### 19.11 后续六刀（2026-12-06，仍未 push）

§19.10 之后继续按 19.8 的顺序推进，四条待拍板里前三条已按建议落地。

| 提交 | 刀 | 改了什么 | 验证 |
| --- | --- | --- | --- |
| `5577e6a8` | P0-b `result.export` + `has_result` | 网关新增导出分支：取面板 `Entity`，`window.defer` 里 `host.request(ResultRequest::Export { format: Csv, all: true })` 再 `flush_actions`（必须 defer，否则反向 update 视图 panic）；`EditorResultHost::resync` 在 `panel.sync` 之后把 `store.active(&document).is_some()` 推给 `set_has_result`（落在 `panel/view/host_prefs.rs`，不碰 1200 行的 `panel/view/mod.rs`） | `export_command_walks_the_result_export_chain`（先开导出参数窗再写盘） |
| `bab7420e` | P1-b Python LSP 降档 | 查证：`editor/services/src/lsp/` 协议层齐（JSON-RPC / framing / caps / positions / launch），但**没有驱动**（拉进程、stdio 循环、回填内核槽位），`LspHub` 生产零构造。`PYTHON_PROFILE.lsp: On{JEDI} → Off`，状态栏据实显示"关闭" | `lang_registry.rs` / `panel.rs` 用例订正 |
| `4af2ae98` | P2-a `editor.show_line_numbers` | `gpui-base` 加 `is_line_number()`；新建 `body/line_numbers.rs`（值真变了才 `cx.notify()`——只改字段不 notify 时渲染同步点不执行，实测内核仍是 true）；`render` 里 `flush_line_numbers`；网关建面板灌一次 + `reapply_line_numbers` 随设置变更重推 | `line_numbers.rs` 2 条（出厂真 → 推假生效 → 推真回得来；同值不重写） |
| `0d471b2a` | P2-b 折叠态落盘/恢复（C7） | 内核加 `folded_spans()`；`fold.rs` 加 `folded_spans` / `restore_folds` / `pending_fold_spans` / `flush_pending_folds`（候选未算出时队列不清空）；`remember_view` 写 `local.view.folds`（未出帧时保留队列，避免把"还没折"写成"全展开"）；建面板后按本机层区间排队 | ui `fold_persist.rs` 2 条（内核真折、漂移跳过）；网关 2 条（未出帧保存不抹记忆、打开排队列） |
| `9f251a07` | P3-b consumer 文案订正 | 16 项按实际接线点重写：`result_panel.*` 8 项（注入 = `editor_result_view.rs` 的 `set_*_initial`、写回 = `editor_result_actions.rs`）、`editor.*` 6 项（`inline_completion` 仅持久化；`default_*` 四项与 `env_timeout_ms` 如实"未接线"）、`sql_analysis.semantic_diagnostics` 1 项；顺带订正 `appearance.rs` / `sql_format.rs` ×2 / `nav_groups.rs` 的旧路径注释 | `cargo test -p rds-settings` 61 绿；`cargo check -p rds-app -p rds-workbench --tests` exit 0 |
| `64a58ef4` | D-16 `editor.env_timeout_ms` 接线 | `ProcessBackend.timeout_ms` 由 `u64` 改 `Arc<AtomicU64>`（`new(u64)` 保旧语义 + `with_live_timeout(cell)` + 读口），`run` 开跑时现读；`WorkbenchExec` 持同一单元并暴露 `process_timeout()`；`editor_install::install` 增参，`main.rs` 传 `SettingsService::env_timeout_ms(cx)`，设置变更钩子（放在网关弱引用升级之外）store 新值；注册表 consumer 改真实链路 | `live_timeout_change_applies_to_the_next_run`（短超时判 Error「执行超时」→ 改单元 → 同一后端放行）；backend_process 5 绿、editor_install 1 绿、editor_ports 25 绿 |

**`4af2ae98` 带出的回归（本轮已修）**：`materialize` 开始读 `show_line_numbers`，而
`crates/app/tests/editor_gateway.rs` 的五个 `boot_*` 夹具都没有装全局 `Settings`，导致整套
"打开文档"用例 panic（`no state of type rds_settings::model::Settings exists`）。
修法是新增 `ensure_settings(cx)` 在每个 `add_window_view` 闭包里摆一份默认——生产里由
`settings::init` 装，夹具补同样一份。修好后该套 85 passed。

**19.5 五处"零件齐、零生产调用"现在的账**

| 处 | 状态 |
| --- | --- |
| 行号开关 | 已闭合（`4af2ae98`） |
| 折叠态落盘 | 已闭合（`0d471b2a`） |
| inlay | **0.13.0 内核已具备完整链路（2026-12-13 复核，见本节表下注）**：provider trait → 100ms debounce → `Inlay` → 绘制 → 软换行宽度 → 编辑 adjust。缺口只剩"`inlay_hint_provider` 默认 `None` 且无 setter"与"本仓无 provider 实现"，属接线 + 一个 provider，不再需要自叠 overlay |
| 列级血缘面板 | 仍零调用。`lineage_column_panel(_with)` 只在 `#[cfg(test)]` 里被调，生产走 `sql_lineage_cards`；去留待裁决 |
| 外部改动三态 | 仍零调用。`external_modified()` 是现成纯函数，只有测试在调；保存前三态提示属 §18.4 N3 产品决定 |

**这一轮之后仍然断的**

| 标签 / 项 | 缺什么 | 卡在哪 |
| --- | --- | --- |
| `format_on_save` | 保存链在 workbench 文档命令口，格式化要插在写盘之前 | 用户已定"先不接" |
| `editor.default_tab_size` / `default_hard_tabs` / `default_line_ending` / `default_encoding` | consumer 仍指旧路径，`SettingsService::editor_defaults` 零调用 | 需先裁"语言档案优先还是设置优先" |
| `editor.inline_completion` | 刻意置灰 | 未排期 |

已闭合：`editor.env_timeout_ms`（`64a58ef4`，2026-12-06）——不再是写死常量，设置改完下一次执行即用。
`editor.show_line_numbers`（`4af2ae98`）、折叠态落盘（`0d471b2a`）同步销号。
P3 余项 consumer 文本（`01fe06f9`）——38 条路径 + 71 条 `path::symbol` 全量核对，0 缺失。

### 19.12 分支卫生之后顺手补的两刀（2026-12-06）

| 提交 | 刀 | 改了什么 | 验证 |
| --- | --- | --- | --- |
| `05ca60e8` | 布局锁定真正落 Dock | 2026-10 排查"分割线不能拖动"时把 render 里 `Settings → Shared → DockArea::set_locked` 整块注释了，锁按钮与设置项此后只改图标/存档。核实 `set_locked` 同值早退、文档写明 "Resizing stays available"，注释掉它不是解药。改为值变了才落，并记 `applied_layout_locked`（放 `WorkbenchView` 私有字段，不进 `Shared` 白名单） | `layout_lock_sync.rs` 1 条（两帧同步）+ `ui_contract.rs` 契约 16（守住那行别再被注释）；10 + 1 绿 |
| `01fe06f9` | P3 consumer 全量订正 | 路径存在 + 符号在该文件两条口径扫 entries：`grid.rs` → `grid/{header,cell,status}.rs`、`view.rs` → `view/{render,workspace,actions}.rs`、`insight/src/view/set.rs` → `workspace/view/set.rs`、`duckdb_host.rs` 不存在的整条改真实链、`render_grid`/`insight_full_confirm_requested` 旧符号改现名（连带 `grid/delegate.rs` 注释） | 复核脚本 0 缺失 / 0 问题；`cargo test -p rds-settings --lib` 61 绿 |

## 20. 第七轮：代码复核（2026-12-21，vendor 0.13.0 + 工具栏画法三态落库之后）

本节**只写与 §19 不同的部分**：已闭合项（`edit.format` / `result.export` + `has_result` /
`editor.show_line_numbers` / 折叠态落盘 / `env_timeout_ms` / Python 降档）不再复述，
§19 里仍成立的项按"现在是第几档"重排。方法同 §19.0（标签→处理器全表、生产引用计数、consumer 文本反查），
原始命中落 `.rds/tmp/probe3.txt` … `probe18.txt`。

### 20.1 新发现（P0）：结果区「定位到错误行」是唯一"点得着、完全没动静"的按钮

整条链五段都在，断在计划层，且最后一环是**静默吞掉**：

| 段 | 位置 | 现状 |
| --- | --- | --- |
| 按钮 | `result_panel/src/panel/render.rs:52-59`（`editor-result-error-locate`） | 有：错误卡存在 `location` 就摆按钮 |
| 入队 | 同上 `:58` `queue.request(ResultRequest::LocateError, app)` | 有 |
| 宿主交回 | `app/src/editor_result_actions.rs:999` `other => Some(other)` | 有（有意交回执行出口） |
| 计划 | `app/src/editor_result_exec.rs:662` `_ => Plan::Unrouted` | **无分支** |
| 消费 | `editor_gateway.rs:3852` → `editor_result_view.rs:1120` `Reply::Unrouted \| NoResult \| Failed(_) => {}` | **静默丢弃**，无 toast / 无状态栏提示 |

后果与 `panel/dispatch.rs:34` 自己写的口径（「按了没反应比没有更糟」）直接冲突。
两个修法二选一：①补处理器（`error_card.location` → 正文 `scroll_to_line` + 落光标 / 选中）；
②把按钮摘掉，位置信息只留在卡面文案里。任务板 #11 只差这一条。

### 20.2 更正 §19.1：`lsp.toggle` / `lsp.signature-help` 现在是"入口已置灰"，不是"按了没反应"

- `PYTHON_PROFILE.lsp` 已由 `On { JEDI }` 降为 `Off`（`bab7420e`，`lang/registry.rs:148` 注释写明改回需驱动落地），
  生产里**已无 `LspPolicy::On` 档**（SQL = `Builtin`，`lang/registry.rs:127`）。
- 于是 `lsp_switchable()`（`panel/mod.rs:764` → `is_on()`）恒假 → 命令谓词置灰（`model/src/command.rs:497`），
  工具栏 / 菜单 / 命令面板的「语言服务」都不亮；`set_lsp_ready`（`panel/mod.rs:791`）仍零生产调用，
  `lsp_ready()` 恒假 → `editor.signature-help` 同灰。
- 风险性质变了：**从"用户会撞上"变成"潜伏"**。一旦 LSP 驱动落地、档案写回 `On`，
  `lsp.toggle` 立刻回到 `Route::Host` → `editor_gateway.rs` 无分支 → `workbench/src/view/workspace.rs:700`
  `_ => tracing::debug!(tag, "文档命令未接线")` 的静默路径（内核 LSP 槽位也没有 signature help）。
- 建议：这两条并入"接 LSP 驱动"那一刀，并在同一刀里加守卫——**档案出现 `On` 档就必须有宿主处理器**，
  否则用例失败。单独立刀没有用户可见收益。

### 20.3 新发现（P1）：`.rdsnote` 的 JSON 形态（v1 / v2）没有任何读写接线

`editor/model/src/cell.rs` 定义得相当完整（`CellFile` / `NoteSessionFile` / `NOTEBOOK_VERSION` /
`parse`（v1 迁移）/ `to_json` / 「本地进程执行源不可持久化」的拒绝），但：

- 生产零调用：`rg 'cell::parse|to_json'` 在 `crates` 内只剩 `editor/model/tests/cell_note.rs` 与
  `editor/model/tests/public_surface.rs`；`editor/ui/src/notebook/cell_card.rs` 只用到 `Cell` 类型。
- 打开：`app/src/editor_adapter.rs:1125` 认 `.rdsnote` → `Preset::ANALYSIS.spec`（`Shape::Cells`），
  但 `:1166` 把文件正文**原样**灌进视图；切分走 `cell_scan::scan`（按 `# %%` 分隔行）。
- 保存：存的是正文（`# %%` 纯文本），不产出 `CellFile`。
- 后果：真正的旧 JSON 笔记打开后是"一格的大 JSON 文本"，单元列表 / 逐格执行全部失效；
  新格式（`# %%`）与 `cell.rs` 的 v2 JSON 是**两套并存且都没接**的格式。
  `panel/view/mod.rs:1025` 的注释「解析/序列化留给 #16」是唯一的说明。
- 按用户"旧数据不要"的口径，最省的收口是**删掉 `cell.rs` 的 JSON 形态**（留 `Cell` / `CellSpec` 给 UI），
  打开遇到 JSON 正文时给一句明确提示（「这是旧版笔记格式，已按纯文本打开」）；若要保留格式，
  就得在 `open` / `save` 两处真接线。现在是第三种状态。

### 20.4 仍未闭合的清单（按用户可见度排序）

| # | 项 | 现状（代码） | 卡点 |
| --- | --- | --- | --- |
| 1 | 错误卡「定位」按钮 | 见 20.1：`Plan::Unrouted` → 静默 | 二选一（补 / 摘） |
| 2 | 工具栏布局非即时落库 | 布局只随会话快照写：`editor_gateway.rs:1448`（`snapshot_of` 里的 `encode()`），写盘时机由 `workbench/src/view/lifecycle.rs:619` `save_all_editor_sessions`（退出 / 关文档 / 切项目）触发；改完形态当场崩溃会丢 | 无（实现取舍，见 `toolbar-customize-unification.md` §21.5） |
| 3 | `sql_format.format_on_save` 假开关 | 设置在册且未退出 UI（`entries/sql_format.rs:208-225`，`disabled: false`，consumer 自己写"未接线"）；`editor_gateway.rs` 全文搜不到 `modified` / `mtime`，保存链唯一命中是 `:3622` 一句注释 | 用户已定"先不接" |
| 4 | `editor.default_tab_size` / `default_hard_tabs` / `default_line_ending` / `default_encoding` | `SettingsService::editor_defaults`（`settings/src/service/editor.rs:157`）零调用；新文档缩进 / 换行 / 编码由语言档案与 `fs` 的 `FileFormat` 决定 | 先裁"档案优先 or 设置优先"（`tests/panel_language.rs:86` 断言 SQL 默认 2 空格 = 档案口径，直接接会被档案覆盖） |
| 5 | 外部改动三态 | `editor/services/src/fs/mod.rs:126 external_modified` 只有测试在调；`editor_gateway.rs` 保存路径无任何磁盘比对 → 别人改过磁盘后在这里保存直接覆盖 | 产品决定（覆盖 / 重载 / 取消，或先只提示） |
| 6 | inlay | `body/mod.rs:715 set_inlay` 零生产者；`crates` 内 `inlay_hint_provider` 零命中。0.13.0 内核链路齐（`vendor/gpui-base/src/input/editor/lsp/inlay_hints.rs` + `input/base/element.rs` 绘制），缺 provider 实现与一个 setter（字段 `pub`，上游无 setter） | 自建 `body/inlay.rs`（"装成装饰"的老路）要不要下线，需一并裁决 |
| 7 | 符号 / 重命名 / 变量浏览器 / `.ipynb` | `rename_params`（`services/src/lsp/client.rs:269`）仅测试调用；`variable_browser`、`.ipynb` 全 `crates/` 零命中 | M7-7-3 / M7-7-8 未开工（任务板 #15 / #16） |
| 8 | 列级血缘面板 | `services/src/sql/lineage.rs:168/180` 只在同文件 `#[cfg(test)]` 与 `tests/`；生产走 `sql_lineage_cards` | 删入口 or 接面板 |
| 9 | 脏区装饰层 | `Layer::Dirty` 有定义与层序（`body/decorations.rs:31`），`body/mod.rs:872` 注释「仍待接」；生产者 0（只有 `tests/body.rs`、`tests/overlays.rs`）→ 五层装饰的第五层空转 | 语义未定：相对磁盘差异 or 本会话改过的行 |
| 10 | 状态栏「已折 N 块」 | `folded_count`（`body/mod.rs:843`）只有 `tests/panel_fold.rs` 在读；`chrome/status_bar.rs:320-540` 段清单无该项；折叠计数只出现在属性面板（`app/src/editor_meta_view.rs:164`） | C8 未拍板 |
| 11 | 编辑器里没有 `Ctrl+G` | `app/src/editor_keys.rs:144` 只挂 `RESULT_GRID_CONTEXT`；编辑器上下文无同键，跳转框只能点状态栏 `Ln/Col`（`panel/view/status.rs:309`） | 无（补一行键位即可，需先确认内核未占用） |
| 12 | quick_open 双份 | `editor/ui/src/quick_open.rs`、`editor/model/src/lang/quick_open.rs` 都 `pub mod` 但生产零调用（生产在 `workbench/src/quick_open/*`）；`ui_guard/tests/workspace_ui_contract.rs:228-232` 已登记为"待 M7 决定"的重复 | 删 or 并入工作台（涉及 `tests/public_surface.rs` 断言） |
| 13 | 工具栏画法真机复验 | 画法三态 / `HeadOnly` 抑制行只在 headless 模型层与窗口级用例里验过（`toolbar-customize-unification.md` §21.5-2） | 按约定不擅自启动程序，等用户许可 |

### 20.5 待拍板（新增两条，其余沿用 §19.9 / §18.4）

1. **错误卡定位**：补处理器（跳到出错行 + 选中）还是摘按钮？
2. **`.rdsnote` 的 JSON 形态**：删（留纯文本 + `# %%`）还是接（`open` / `save` 两处）？

### 20.6 验证口径

本轮是只读审计：只跑 `rg` / `git` / 读源码，未改代码、未跑构建；
`git log` 现场核过（HEAD `56170974`，工作区 3 个他人会话在途文件：`editor_result_actions.rs`、
`editor_result_analysis.rs`、`engine/src/analysis/result_set.rs`）。
