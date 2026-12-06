# 源码路径变迁对照（拆分前后）

> 用途：`docs/` 里存在大量**拆分前**的源码路径（`crates/editor/src/**`、`crates/engine/src/driver/**` 等）。
> 本文给出「旧路径 → 现位置」的可核对规则与样本，供读历史文档时换算，**不用于改写历史文档正文**。
>
> 生成口径：`git log --diff-filter=R --find-renames` 的改名记录 + 逐条 `Test-Path` 存在性校验
> （2026-12-06）。文件名相同且终态存在的 56 条采信；文件名不同的一律视为「被拆分 / 改写」，
> 因为那类没有一对一答案。
>
> **本文有意写满「已经不存在的旧路径」**（左侧列）。任何按「源码路径是否存在」扫描文档的工具都会把
> 这一页记成大量缺失——那是预期结果，不是债。

## 1. 三条纪律

1. **现行文档引用源码写当前路径**；搬了文件就顺手改（见 `docs/README.md`「文档新鲜度」）。
2. **历史文档不追改**：`module-status.md` 的事件日志、`*-dev-plan.md` 的进度记录、`migration/**`、
   `release/notes/**` 里的路径是当时的事实，改写等于篡改。
3. **拆分过的文件不要猜**：同名搬迁可按下表换算；被拆成多文件的（如 `view/host.rs`），
   只能按符号查（见 §6），写「现散落在 X 下、按 `fn` 定位」。

## 2. 结构性搬迁时间线（全部来自 git 提交，路径已核验）

| 提交 | 动作 | 影响 |
| --- | --- | --- |
| `8d7aa3db` | crate 命名统一（目录 = 依赖键 = package 去 `rds-` 前缀） | `crates/rds-search` → `crates/content_search`、`crates/connection-dialog` → `crates/connection_dialog` |
| `5735a435` | 连接对话框下沉独立 crate | `crates/workbench/src/components/connection_dialog/**` → `crates/connection_dialog/src/components/connection_dialog/**` |
| `62ce3855` | 产品主题 token 迁入 shell | `crates/settings/src/product_tokens.rs` → `crates/workbench_shell/src/product_tokens.rs` |
| `def654b9` | engine 第一刀：抽 `rds-sql` | `crates/engine/src/sql/**`、`crates/engine/src/script` → `crates/sql/src/**`；`crates/engine/tests/**` → `crates/sql/tests/**` |
| `6388eba5` | engine 第二刀：抽 `rds-store` | `engine/src/{persistence,migration,logging}/**` → `crates/store/src/**`；`crates/engine/migrations/**` → `crates/store/migrations/**` |
| `d49d23ea` | engine 第三刀：抽 `rds-driver` | `crates/engine/src/driver/**` → `crates/driver/src/**` |
| `f2ceb6eb` | duckdb 按责任域目录化 | `duckdb/{file_probe,file_reader}` → `duckdb/probe/`；`analysis` → `duckdb/temp_table/`；`fts` → `duckdb/search/`；`import_export` → `duckdb/transfer/`；`plugin` → `duckdb/extension/` |
| `84445d91` | 编辑器四 crate 收进 `crates/editor/` | `crates/editor-{model,runtime,services,ui}/src/**` → `crates/editor/{model,runtime,services,ui}/src/**` |
| `9bbf25b9` | workbench 的 `services/editor_*` 下沉到单体 editor 的 `ports/` | `crates/workbench/src/services/editor_{exec,channels,files,lsp,project,…}.rs` → `crates/editor/src/ports/**`（该目录现已不存在，见下行） |
| `84445d91` | 单体 editor 按能力域拆成四 crate，`ports/` 随之解散 | 执行侧 → `crates/editor/runtime/src/exec/`（`queue.rs` / `cancel.rs` / `dispatch.rs` / `policy.rs` / `event.rs`）；Notebook → `crates/editor/runtime/src/notebook/`；LSP → `crates/editor/services/src/lsp/`（`client.rs` / `launch.rs` / `framing.rs` / `positions.rs`）；文件读写 → `crates/editor/services/src/fs/`；内核 → `crates/editor/services/src/kernel/`；视图 → `crates/editor/ui/src/{panel,body,chrome,dialogs,results,history}/` |
| `17bd766d` / `43880fe6` | quick_open 两度搬家（先下 editor、再回 workbench） | 终态：`crates/workbench/src/quick_open/**` |
| `13c9c36a` | insight 视图并入工作区 | `crates/insight/src/view/*` → `crates/insight/src/workspace/view/*` |
| `1690acd3` / `797bd127` | analytics_resource 目录化 + 索引层归拢 | `*/detail_view.rs`、`resource_view.rs` 等 → 同名目录；`{folder,resource,tag,version}.rs` → `store/` |
| `61ccde46` | insight 原型统一到 `prototypes/` | `insight-showcase.html` → `prototypes/overview/overview.html`；`insight-eda-prototype.html` → `prototypes/eda/eda.html`；`insight-workspace-prototype.html` → `prototypes/workspace/workspace.html` |

## 3. 五条机械规则

| 规则 | 旧写法 | 现写法 | 已核验样本 |
| --- | --- | --- | --- |
| R1 engine → store | `crates/engine/src/persistence/<x>.rs` | `crates/store/src/persistence/<x>.rs` | `history_store.rs`、`metadata_cache.rs`、`connection_org_store.rs`、`workbench_context_store.rs`、`navigator_state.rs` |
| R1′ engine → store（另两组） | `engine/src/{migration,logging}/<x>.rs` | `crates/store/src/{migration,logging}/<x>.rs` | `migration/duckdb.rs`、`logging/subscriber.rs` |
| R2 engine → driver | `crates/engine/src/driver/<x>.rs` | `crates/driver/src/<x>.rs` | `traits.rs`、`capability.rs`、`declaration.rs`、`error_location.rs`、`native/pg_wire.rs` |
| R3 engine → sql | `crates/engine/src/sql/<x>.rs` | `crates/sql/src/<x>.rs` | `bind.rs`、`builder.rs`、`split.rs`、`highlight.rs` |
| R4 duckdb 目录化 | `duckdb/{file_reader,temp_table,analysis}.rs` | `duckdb/probe/file_reader.rs`、`duckdb/temp_table/temp_table.rs`、`duckdb/temp_table/analysis.rs` | 见 §2 `f2ceb6eb` |
| R5 insight 视图 | `crates/insight/src/view/<x>.rs` | `crates/insight/src/workspace/view/<x>.rs` | `column.rs`、`set.rs`、`overview.rs` |

**注意：`engine` 侧不是全空。** `crates/engine/src/{sql,driver,persistence,logging,migration}/` 下各留
一个 `mod.rs` 薄壳做 `pub use rds_xxx::*;`（`migration` 下另有 `global_init.rs`；例：`crates/engine/src/sql/mod.rs`
注释写明「命名空间保真薄壳，外部 `engine::sql::*` 路径零改动」）。所以：**符号路径** `engine::sql::bind`
仍有效，**文件路径**已经不在那里。

## 4. 两个陷阱

### 4.1 `crates/editor/src/**` 是二义的

| 文档写作时间 | 含义 | 现在在哪 |
| --- | --- | --- |
| 2026-11 之前的单体 editor crate | 编辑器 + 宿主 + 面板 + quick_open 全在一个 crate | 宿主/面板部分 → `crates/workbench/src/**`；`quick_open` → `crates/workbench/src/quick_open/**` |
| 2026-12 之后的 `crates/editor/` | 四个 crate 的父目录 | `crates/editor/{model,runtime,services,ui}/src/**` |

`crates/editor/src` 这个目录**当前不存在**；看到 `crates/editor/src/xxx.rs` 先判断文档写于哪一侧，
再按上表换算（`crates/editor/src/lib.rs`、`crates/editor/src/view/host.rs` 这类属于旧单体）。

### 4.2 被拆开的文件没有一对一答案

`crates/editor/src/view/host.rs` 拆成 `crates/editor/ui/src/panel/view/**` 多个文件；
`crates/editor/src/execution.rs` 的执行队列拆到 `crates/editor/runtime/src/exec/**`；
`crates/editor/src/lsp/**` 拆进 `crates/editor/services` + `crates/editor/ui` 的补全/诊断片段。
这类引用若必须保留，请改写成「能力 + 符号」而不是文件路径，例如
「`ExecQueue::drain_for(document)`（`crates/editor/runtime/src/exec/**`）」。

## 5. 单文件 → 目录模块（`X.rs` → `X/`）

以下 12 处都是「一个大文件拆成同名目录」，入口通常是目录下的 `mod.rs`（均已核验目录存在）：

| 旧 | 现 |
| --- | --- |
| `crates/analytics_resource/src/global.rs` | `crates/analytics_resource/src/global/` |
| `crates/analytics_resource/src/payload.rs` | `crates/analytics_resource/src/payload/` |
| `crates/analytics_resource/src/resource_view.rs` | `crates/analytics_resource/src/resource_view/` |
| `crates/analytics_resource/src/table_asset.rs` | `crates/analytics_resource/src/table_asset/` |
| `crates/database/src/nav_jobs.rs` | `crates/database/src/nav_jobs/`（入口 `mod.rs`，worker 在 `worker.rs`） |
| `crates/insight/src/insight_view.rs` | `crates/insight/src/insight_view/`（状态在 `state.rs`，渲染在 `render.rs`） |
| `crates/insight/src/jobs.rs` | `crates/insight/src/jobs/`（`profile.rs` / `table.rs` / `rules.rs` / `history.rs`） |
| `crates/insight/src/rule.rs` | `crates/insight/src/rule/`（`rule_executor.rs` / `rule_registry.rs` / `rule_types.rs`） |
| `crates/result_panel/src/export.rs` | `crates/result_panel/src/export/`（编码在 `encode.rs`） |
| `crates/result_panel/src/store.rs` | `crates/result_panel/src/store/store.rs` |
| `crates/workbench/src/components/source_picker.rs` | `crates/workbench/src/components/source_picker/` |
| `crates/workbench/src/quick_open/{delegate,palette}.rs` | `crates/workbench/src/quick_open/{delegate,palette}/` |

另有 `crates/mock/src/mock_view.rs` → `crates/mock/src/mock_view/`（`panel/` · `detail/` ·
`generator_library/` 三个子域）、`crates/editor/ui/src/panel/view.rs` → `.../panel/view/`。

## 6. 自己怎么查（不要凭文件名猜）

```powershell
# 1) 该路径最后一次被改动 / 改名是哪一次提交
git log -1 --format='%h %s' -- <旧路径>

# 2) 那一次提交里它的改名目标（整棵树看，别加 pathspec）
git show --name-status --find-renames --format= <提交号> | Select-String '<旧路径>'

# 3) 按符号反查现位置（文件被拆开时唯一可靠的查法）
Get-ChildItem -LiteralPath crates -Recurse -Filter *.rs |
  Select-String -SimpleMatch 'fn drain_for'

# 4) 索引页里的反引号文件名（markdown 链接扫描器查不到这类）——列出来逐个 Test-Path
Select-String -LiteralPath docs/architecture/README.md -Pattern '`[^`]+\.(md|html)`'
```

> 反例（机械按 basename 猜会错）：`crates/workbench/src/view.rs` 曾被自动解析到
> `crates/workbench/src/components/engine_health/view.rs`，实际是 `view/` 目录化（`view/{mod,render,workspace,actions}.rs`）；
> `crates/mock/src/engine.rs` 曾被解析到 `crates/sql/src/engine.rs`，实际是 `crates/mock/src/engine/mod.rs`。
> 所以自动替换只用于「同名文件」与「`X.rs` → `X/`」两类，其余必须人工确认。
