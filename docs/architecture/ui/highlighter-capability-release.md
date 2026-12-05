# Highlighter 组件能力释放评估（2026-12-06）

> 范围：`vendor/gpui-component/src/highlighter/`（0.12.0 实测 5620 行 / 9 文件）与我方自建着色代码（4 文件 / 1562 行）的职责对照，回答「哪些能力在组件里但我们没拿到、为什么没拿到、拿到值不值」。
>
> 本文只做记录与方案，不含代码改动。

## 1. 结论速览

| 问题 | 结论 |
| --- | --- |
| 官方 highlighter 组件在用吗 | **部分在用**：`SyntaxHighlighter`（解析 + 取样式）已用于 Python / Rust / Markdown；**输入适配器（`TreeSitterInputHighlighter`）用不了**，因为它是私有类型 |
| 为什么自建 `TreeSitterHighlighter` | 官方 `input_highlighter_factory()`（`mod.rs:14`、`input_adapter.rs:25`）是 `pub(crate)`，`TreeSitterInputHighlighter`（`input_adapter.rs:37`）连 `pub(crate)` 都没有，外部 crate 一行也拿不到 |
| 因此丢掉了什么 | 增量解析（`to_tree_sitter_edit`）、后台解析链（`parse_input_bytes` / `apply_background_tree`）、tree-sitter 折叠（`extract_fold_ranges`）、`update_batch`、`fold_ranges_for_edit` |
| SQL 能塞进官方 registry 吗 | **不能直接塞**。`LanguageParserFactory`（`registry.rs:534-535`）的签名是 `Arc<dyn Fn() -> Result<(tree_sitter::Parser, tree_sitter::Language)> + Send + Sync>`，只接受 tree-sitter grammar；SQL 走的是 sqlglot tokenizer，没有 tree-sitter parser 可交 |
| feature 是否白编 | 不白编（非 SQL 语言在用 `SyntaxHighlighter`），但 **`input_adapter.rs`（402 行）确实一段都没被执行**——它只在有谁拿到那个 factory 时才会被调用 |
| 建议 | 短期不动；中期若要对大文件做增量解析，走 **patch 可见性**（`pub(crate)` → `pub`）这一刀，收益最大、改动面最小 |

## 2. 事实清单

### 2.1 我们启用了什么

根 `Cargo.toml:169-177`：

```toml
gpui-kit = { version = "0.12.0", features = [
    "gpui-fast", "component",
    "tree-sitter",
    "tree-sitter-sql", "tree-sitter-python", "tree-sitter-rust", "tree-sitter-markdown",
] }
```

四个 grammar：SQL / Python / Rust / Markdown（Markdown 那份同时含 `markdown_inline`）。

### 2.2 组件的后端分档（`mod.rs:11-24`）

| feature 组合 | 后端 | 可见性 |
| --- | --- | --- |
| `tree-sitter` | `input_adapter.rs`（402 行，真增量） | `input_highlighter_factory` = `pub(crate)` |
| `syntect` 且无 `tree-sitter` | `syntect_backend.rs`（581 行） | `pub(crate)` |
| 两者都没有 | 空工厂，返回 `None` | `pub(crate)` |

我们命中第一档——**最完整的那一档，但入口被锁**。

### 2.3 官方适配器具备、我们自建缺失的能力

| 能力 | 官方实现位置 | 我们自建（`ts_highlight.rs` 129 行） |
| --- | --- | --- |
| 增量编辑应用（把 base 的 `InputEdit` 转 tree-sitter 的 `InputEdit` 后 `edit_tree`） | `input_adapter.rs:237 to_tree_sitter_edit` | ❌ `update` 传 `None`，整篇重解析 |
| 后台解析 + debounce | `input_adapter.rs:52 finish_update` / `:75 CancelOnDrop`（解析线程可取消） | ❌ 后台链是私有 API，只做「2 ms 限时同步 parse，超时保留旧树」 |
| 从语法树取折叠区间 | `input_adapter.rs:248 extract_fold_ranges`、`:294 fold_range_for_node` | ❌ 折叠仍用纯文本启发（`fold::ranges`） |
| 按编辑范围增量取折叠 | `input_adapter.rs:224 fold_ranges_for_edit` | ❌ 未实现该 trait 方法（用默认） |
| 批量编辑合并 | `input_adapter.rs:181 update_batch` | ❌ 未实现（用默认） |
| `SyntaxHighlighter::update_input` | `input_adapter.rs:145`（`pub(crate)`） | 由 `sync_text` 直接调 `inner.update` 替代 |

自建文件头（`ts_highlight.rs:4-18`）已经把这三条差异写成注释：上游是「≤256 KB 同步 parse（2 ms 预算）+ 超限走 `edit_tree` 与后台 debounce 150 ms 重解析」，我们退化为「只限时同步 parse」。

### 2.4 SQL 为什么不走 tree-sitter

`crates/editor/ui/src/body/mod.rs:75-76` 的记录：SQL 的着色**有意**不用 tree-sitter-sql——方言必须跟着文档的 `DocMeta.dialect` 走，而 tree-sitter-sql 的高亮 query 是单一方言语法；此外「正在写的 SQL 往往解析失败」，词法层反而更稳定。这条决定是 C2（2026-12-04）定下的，不是能力缺失。

补充一个客观限制：`LanguageRegistry` 只提供 `register`（`registry.rs:561`，要 `GrammarConfig`）与 `register_parser_factory`（`:573`，要 tree-sitter parser），**没有**「注册任意 tokenizer」的扩展点。所以「把自建 SQL 词法补丁进 highlighter 组件」在现有 API 下没有落点；可行的只是反过来把 `HighlightSpan` 结果喂给 `HighlightStyleResolver`（我们现在正是这么做的）。

### 2.5 成本侧的一处疑问

`tree-sitter` + 4 个 grammar 编译进产物，但 `input_adapter.rs` 全段不执行。grammar 本身仍被 `SyntaxHighlighter` 使用（Python / Rust / Markdown 都走它），所以**不存在「整个 feature 白编」**；白编的只是那 402 行适配器代码（体积可忽略，编译时间几秒）。

**`tree-sitter-sql` 已核实为可摘**（本轮查证，非推测）：

- `tree-sitter` 基础 feature 自带 `dep:tree-sitter-json`（`vendor/gpui-component/Cargo.toml:86-88`），所以 JSON 不缺 grammar；`json` 的 TreeSitter 档是有效的。
- 项目里 `HighlightPlan::TreeSitter { lang }` 的实际取值只有 **`python` / `json` / `markdown` / `rust`**（`crates/editor/model/src/lang/registry.rs:134,157,173,192`），**没有任何 `"sql"`**。
- SQL 一律走 `LexHighlighter`（sqlglot tokenizer），`SyntaxHighlighter::new` 的唯一调用点 `ts_highlight.rs:47` 收到的是动态 `lang`，而 `lang` 只可能来自上面四个值。
- `tree-sitter-sql` feature 展开为 `dep:tree-sitter-sequel`（`vendor/gpui-component/Cargo.toml:236-239`），摘掉它只影响该 grammar 的编译。

结论：`tree-sitter-sql` 属于「启用了但没有已知调用点」的依赖。**已于 2026-12-06 摘除**，实测影响：

- 根 `Cargo.toml` features 去掉 `tree-sitter-sql` 一项；
- `Cargo.lock` 只少了 `tree-sitter-sequel 0.3.13` 一个包（净 −11 行）；
- `tree-sitter` 基础 feature 自带的 `tree-sitter-json` 仍在，JSON 档不受影响；
- `cargo check --workspace --all-targets` exit 0；`rds-editor-ui` + `rds-editor-model` 共 64 个 suite **670 passed / 0 failed**。

## 3. 释放路径（三档，按性价比排序）

### L1 — patch 可见性（推荐，收益最大）

把 `input_adapter.rs` 的入口从 `pub(crate)` 放开：

```rust
pub(crate) fn input_highlighter_factory() -> InputHighlighterFactory   // :25
struct TreeSitterInputHighlighter                                       // :37
pub(crate) fn update_input(...)                                         // :145
```

改为 `pub`，并在 `mod.rs:14` 一并 `pub use`。

拿到之后：
- 非 SQL 语言（Python / Rust / Markdown / TOML 等）直接 `state.set_highlighter_factory(highlighter::input_highlighter_factory(), cx)`，删掉 `ts_highlight.rs` 全套适配层；
- 大文件的增量解析与后台 debounce 自动生效——**这正是「点击卡顿」的高概率成因之一**（现在每次 `update` 都整篇同步重解析，只有 2 ms 预算兜底，超了就停在旧树）；
- tree-sitter 折叠可用，`fold` 的纯文本启发退为兜底。

风险：这是对 vendor 的可见性 patch，需要并入 `docs/architecture/dependencies/` 的私有 patch 台账；升级 0.13 时要重新三方合并（与现有 17 个 patch 符号同类成本）。

### L2 — 把 SQL 接进官方链路

不可行（见 §2.4）。若强行做，只能写一个「假 parser」把 SQL 包成 tree-sitter `Language`，成本远大于收益，且会丢掉方言能力。**不建议**。

### L3 — 维持现状

代价是继续承担「整篇同步重解析 + 纯文本折叠」。当前有 2 ms 预算与超时保留旧树的保护，不会崩，但大文件与长行场景下会有可感知的着色滞后。

## 4. 与「点击卡顿 / 闪退」的关系（谨慎表述）

本文件只能证明「增量解析能力未被使用」，**不能**证明卡顿由它引起。若要归因，需要实测：对一个 >256 KB 的 SQL/Python 文档打点 `TreeSitterHighlighter::sync_text` 的耗时与 `is_fresh` 的假阴性率。这条列为待办，不在本文给结论。

## 5. 待办

1. ~~核实 `tree-sitter-sql` 调用点并摘除~~ **已完成**（2026-12-06，见 §2.5）。
2. 打点验证 `sync_text` 在 256 KB / 1 MB 文档上的实际耗时，判断「整篇同步重解析」是否构成可感知卡顿。
3. 若确认 L1 收益成立，走 `gpui-kit` 私有 patch 流程（记录进台账后再改 vendor）。

## 6. 复核方式

- 组件侧：`vendor/gpui-component/src/highlighter/{mod.rs,input_adapter.rs,registry.rs}`
- 我方侧：`crates/editor/ui/src/body/{mod.rs,ts_highlight.rs,syntect_highlight.rs,highlight.rs}`、`crates/sql/src/highlight.rs`
- 装配点：`crates/editor/ui/src/body/mod.rs:140-168`（`highlighter_factory` 三档分派）、`:188`（`set_highlighter_factory`）