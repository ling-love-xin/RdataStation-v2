# 依赖治理方案（Cargo 版本唯一入口）

> 目标：把「哪个依赖用哪个版本」收敛到一处，避免每个 crate 各自挑版本、各自升级。
> 本文件是依赖相关决策的唯一说明；实现位置见文末映射表。

## 1. 规则

### R1 版本唯一入口

所有第三方依赖的版本只在根 `Cargo.toml` 的 `[workspace.dependencies]` 声明，crate 内不写版本号。
（`version` / `edition` 同样走 `[workspace.package]` 继承。）

### R2 crate 内写法

```toml
serde.workspace = true                                   # 普通引用
duckdb = { workspace = true, features = ["extra"] }      # 需要额外 feature 时追加
```

- `default-features = false` 与「基线 feature」必须写在根表：workspace 继承的 feature 是**并集**语义，只能加、不能减。
- 内部 crate 同样走本表（如 `shared = { path = "crates/shared", package = "rds-shared" }`），路径只在根出现，依赖键沿用迁移代码里的模块名，保证 `shared::` / `engine::` 等引用不变。

### R3 版本取值

版本号写「当前构建实际使用的最低版本」，取值来自 `Cargo.lock` 的解析结果；同大版本内一律取最新。
先 `cargo update` 让锁文件升到最新兼容版，再把该版本回填到根表，避免两者不一致。

**查「上游有没有新版」不能只信本地 `cargo info`**：本机 `CARGO_HOME` 的 config 把 crates-io 换成了 tuna 镜像，镜像索引会滞后（实测 2026-11-07：本地索引报 `gpui-kit` 最新 0.8.1，而 crates.io 已于 2026-11-02 发布 0.9.0）。核实口径：`https://crates.io/api/v1/crates/<crate>` 看 `max_version`，再对 GitHub tag 交叉确认（本仓依赖的上游：`longbridge/gpui-kit`、`longbridge/gpui-fast`、`duckdb/duckdb-rs`、`protegrity/sql-glot-rust`）。

### R4 例外（精确锁定，不随 `cargo update` 漂移）

| 依赖 | 约束 | 原因 |
| --- | --- | --- |
| `gpui-kit` | `0.13.0` + `features = ["gpui-fast"]` | 与 gpui 版本强绑定：`gpui-kit` / `gpui-base` / `gpui-component` / `gpui-kit-assets` **必须同版本**（门面与内部错配会出问题），随 GPUI-kit 发布节奏整套升（当前 **0.13.0**，2026-12-13 由 0.12.0 升入，见 `docs/architecture/dependencies/gpui-kit-0.13.0-upgrade-report.md`；历史线见 `gpui-kit-0.12.0-upgrade-report.md`、`docs/architecture/ui/gpui-kit-0.9.0-upgrade-report.md`、`docs/architecture/ui/gpui-kit-0.8.0-upgrade-report.md`；`gpui-base` / `gpui-component` 两个包走 `vendor/` 私有 patch，见根 `Cargo.toml` `[patch.crates-io]`）。写法是 caret 约束，实际生效版本看 `Cargo.lock`。`gpui-fast` 是**换渲染内核**而非开关：`gpui-fast*` 与 `gpui-pre*` 两套核心同编；`gpui-fast` 自身不嵌 Windows manifest，本项目由 `gpui-pre` 的默认 `windows-manifest` 提供（不要在应用侧再嵌，见 §4 的 0.9.0 记录） |
| `specta` | `=2.0.0-rc.25` | rc 阶段，11 个 crate 共用；升级需同步核对类型生成链路 |
| `sqlglot-rust` | `=0.11.2` | SQL 转译/生成行为对版本敏感（业务关键，见 §5），升级需跑 SQL 回归（0.10.29 → 0.10.33 于 2026-10-24，修「单条转译静默截断」；0.10.33 → 0.11.1 于 2026-11-08，代码仅 2 处补 CTAS 字段；0.11.1 → **0.11.2** 于 2026-11-22） |
| `lax-sql` | `=0.3.0` | SQL **排版**引擎（lossless：只调空白，永不拒绝输入），与 `sqlglot-rust` 分工见 `crates/sql/src/formatter.rs` 头部；精确锁定是因为排版输出稳定是设置页预览一致性与幂等测试的前提。配置类型直接引用 `dprint-core` 的 `NewLineKind`，故连带 `=0.67.4` |
| `arrow` | `60.2.0` | 主版本跟随 `duckdb`：两端之间传 `RecordBatch`，必须是同一 arrow，不能单独升（`duckdb 1.20001.0` 起其 `arrow ^60` 是非可选依赖，因此 2.0 线升级时 arrow 58.4.0 → 60.2.0 **同批**完成，见 `duckdb-2.0.1-upgrade-report.md` §2） |

## 2. 升级流程

1. 同大版本：`cargo update --dry-run` 查看可升项 → `cargo update` → 把新版本回填根表（若解析结果高于根表声明）。
2. 跨大版本：改根表 + 修代码 → **单独一次提交**，一轮只升一组，便于回滚与定位。
3. 验证：`cargo metadata --no-deps`（manifest 自检，秒级）→ `cargo check --workspace --all-targets`。
4. 提交信息写明升级的依赖与影响面。

## 3. 编译时间

**澄清：把依赖提炼到外层不减少编译时间。** Cargo 按「crate + feature + 目标」去重，同一版本在整张图里只编译一份，声明写在哪不影响构建。提炼省的是维护成本（版本漂移、逐处升级、漏改），不是编译时间。

当前图上确实存在同一 crate 多版本共存（实测 `cargo tree -d`）：`aead` 0.5.2 / 0.6.1、`aes` 0.8.4 / 0.9.3、`aes-gcm` 0.10.3 / 0.11.1、`base64` 0.21.7 / 0.22.1 / 0.23.1、`bitflags` 1.3.2 / 2.13.2、`block-buffer` 0.10.4 / 0.12.1、`rand` 0.8.8 / 0.9.5 / 0.10.2、`toml` 0.8.23 / 0.9.12 / 1.1.5、`thiserror` 1.0.69 / 2.0.20 等。来源基本是第三方（gpui-pre、mysql_common、wasmtime/extism、russh），本仓改不动。

⚠️ 反直觉的实测结论：**升级本仓的直接依赖并不总能减少重复，反而可能多出一份**。实例：`aes-gcm` 原本本仓与 `russh` 共用 0.10.3（图上只有一份），升到 0.11.1 后变成 0.10.3（russh）+ 0.11.1（本仓），连 `aead` / `aes` 也跟着各拆两份，要等 `russh` 升到 0.63 才会合流。反方向的例子同样存在：`dirs` 升到 7.0.0 后，图上已无任何东西需要 5.0.1，等于顺手少了一份。

所以评估升级收益要按 crate 体积算：`dirs`、`aes-gcm`、`thiserror` 这类小 crate 多一份只是秒级开销，按「最新版优先」处理即可；`arrow`、`duckdb`、`wasmtime` 这类大 crate 则必须等上游（`arrow` 只能随 `duckdb` 走）。

真正有效的编译时间手段（按收益排序，前两项已启用）：

| 手段 | 状态 | 说明 / 代价 |
| --- | --- | --- |
| `default-members = ["crates/app"]` | 已启用（根 `Cargo.toml`） | 裸 `cargo build/check/run` 只构建 app 依赖图，跳过 `plugin`（extism → wasmtime，图上最重且不在 app 图上）。代价：`cargo test` 默认不覆盖全部 crate，需显式 `--workspace`；编辑器侧 rust-analyzer 默认仍按整个 workspace 检查，如需一致要在编辑器侧关掉 `check.workspace` |
| `[profile.dev.package."*"] debug = false` | 已启用（根 `Cargo.toml`） | 第三方依赖不产 debuginfo（本仓 crate 保留 `line-tables-only`），降低链接与磁盘开销。代价：依赖内部帧无行号；改动后需一次依赖全量重建 |
| `tokio` feature 收敛（`full` → 按需） | 已评估：不做 | 实测代码用到 `rt` / `rt-multi-thread` / `macros` / `sync` / `time` / `io-util` / `fs` / `net`（未用 `process` / `signal` / `test-util`）。收敛只能省下 tokio 少许可选依赖，却会因 feature 变更让 tokio 及其全部依赖方重新编译一次，收益低于成本 |
| `duckdb` 关掉 `bundled`，改用**外部预编译库** | ✅ 已启用（2026-09-16） | 内核不再进构建循环：库由 `tools/fetch-duckdb.sh` 取到 `third_party/duckdb/<版本>/`（gitignore），`.cargo/config.toml` 的 `DUCKDB_LIB_DIR` 指向它（`relative = true`），运行时 dll 由 `crates/engine/build.rs` 拷到 `target/<profile>/{,deps}`。设计 / 升级 / 排错见 `duckdb-linking.md`；`target/` 体积用 `tools/target-guard.sh`（默认 60 GB 提醒 + `--clean`）。 |
| 日常只跑 `cargo check` / `cargo check -p <crate>` | 约定 | 不生成代码、不链接、不产 PDB |
| Windows 启用 `rust-lld` | 待评估 | 链接耗时下降；需 `.cargo/config.toml`，与 MSVC 工具链兼容性需实测 |

## 4. 跨大版本升级（已完成 / 待办）

按「代码使用点」排序（实测 grep 计数），越靠前越重，建议逐个单独提交。

已完成：

- `thiserror` 1.0.69 → 2.0.20、`lru` 0.12.5 → 0.18.4、`similar` 2.7.0 → 3.2.0、`opener` 0.7.2 → 0.8.5（用法简单，未改代码）
- `dirs` 5.0.1 → 7.0.0、`x509-parser` 0.17.0 → 0.18.1（未改代码）
- `aes-gcm` 0.10.3 → 0.11.1（`crates/shared/src/crypto.rs`：`OsRng` 改用 `rand::rngs::OsRng`，`Nonce::from_slice` 改 `Nonce::try_from`，旧的 `aes_gcm::aead::OsRng` 已被移除）
- `toml` 0.8.23 → 1.1.5（未改代码）
  - 另注：`reqwest` 条目当前**没有任何使用方**——`Cargo.lock` 里没有 `reqwest` 这个包（只有 gpui-kit 带入的 `gpui-pre-reqwest`），全仓也没有 `use reqwest`。此前记的「`reqwest` 0.12.28 → 0.13.5 已完成」不成立（该升级从未落到图上），条目可以直接删除
- `rusqlite` 0.32.1 → **0.40.2**（与 sqlx 联动，见 §5「native 库约束」）。代码改动集中在 `crates/engine/src/persistence/`：
  - `log_store.rs`：3 处 `COUNT(*)` 先取 `i64` 再 `as usize`
  - `sql_template_store.rs`：`created_at_ms` / `updated_at_ms` 写入用 `as i64`，读回用 `row.get::<_, i64>(..)? as u64`
  - `workbench_context_store.rs`：`updated_at_ms` 同上；可空列 `selection_start` / `selection_end`（`Option<usize>`）用 `Option<i64>` + `map`，保持 NULL ↔ None 语义
  - 根因：rusqlite 0.33+ **移除了 `u64` / `usize` 的 `ToSql` / `FromSql`**（SQLite 整数只有 i64，避免越界歧义）
- `mysql_async` 0.34.2 → **0.37.1**（零代码改动；连带 `mysql_common` 升到 0.37.3，并消掉图上的 `base64 0.21.7` 重复）
- `sqlglot-rust` 0.9.25 → **0.10.29**（跨 0.9 → 0.10）。代码改动仅 1 处：`builder.rs`（当时在 `crates/engine/src/sql/`，2026-10-29 随 SQL 能力抽到 `crates/sql`）的 `TableRef` 字面量补上新字段 `alias_quote_style`（此处无别名，取 `QuoteStyle::None`）
  - 行为核对：比对两版生成器源码，表名加引号路径完全一致（`write_quoted(&table.name, table.name_quote_style)`），0.10 只新增了**别名**的引号处理；我们的 `TableRef` 无别名，生成结果不变
  - 新增回归用例 `test_generated_sql_is_pinned`：把 CREATE TABLE / DROP TABLE / SELECT / INSERT 的生成结果与引号风格钉死，后续升级越界即失败
- `sqlglot-rust` 0.10.29 → **0.10.33**（2026-10-24）：修复「单条转译静默截断」；`test_generated_sql_is_pinned` 的生成结果未变，无需改代码
- `sqlglot-rust` 0.10.33 → **0.11.1**（2026-11-08，跨 0.10 → 0.11）：上游 19 个源文件 +848/−379（解析器重写 +405/−146、新增 `src/precedence.rs` 优先级表、生成器 +98/−5）。代码改动仅 2 处：`crates/sql/src/builder.rs` 的两处 `CreateTableStatement` 字面量补 `with_properties`（CTAS 的 `WITH` 属性）与 `with_data`（`WITH [NO] DATA`），我们都取空值，生成结果不变
  - 验证：`cargo test -p rds-sql` **195 + 10 项与 0.10.33 基线逐项相同**（含钉死生成 SQL 的 `test_generated_sql_is_pinned`）；`cargo check -p rds-app` 0 error 0 warning
  - 处置：`crates/editor` 的 2 条视图用例失败（`legacy::opening_an_analysis_document_builds_a_cell_editor_per_cell` / `notebook_win::analysis_cell_renders_multiple_output_blocks`）**已在 0.10.33 上复现，属仓库既有失败**，与本升级无关，见 `sqlglot-rust-0.11.1-upgrade-report.md` §5
- `sqlx` 0.8.6 → **0.9.0**：
  - feature 改名：`runtime-tokio-native-tls` → `runtime-tokio` + `tls-native-tls`
  - `query()` 自 0.9 起只接受 `&'static str`，动态 SQL 必须显式审计：8 处（`driver/native/mysql.rs`、`postgres.rs` 各 4 处）改为 `sqlx::query(sqlx::AssertSqlSafe(sql))`；参数仍统一走 `bind`，不做字符串拼接
- `rand` 0.8.8 → **0.10.2**：
  - 扩展 trait 改名 `Rng` → `RngExt`；`thread_rng()` → `rng()`、`gen()` → `random()`、`gen_range()` → `random_range()`（`persistence/id_prefix.rs`、`shared/port_negotiation.rs`）
  - `OsRng` 已从 rand 0.10 移除：`shared/src/crypto.rs` 改用 `SysRng`（getrandom 直连）+ `TryRng::try_fill_bytes`；nonce 生成失败返回错误，盐值生成失败与原实现一致终止
  - `mock` 继续用 `fake` 重导出的 rand 0.8（`fake::rand`），两版本共存且无类型交叉
- `russh` 0.49.2 → 0.63.3（`russh-keys` 并入 `russh::keys`，依赖项已删除）。代码改动集中在 `crates/connection`：
  - `russh_keys::*` → `russh::keys::*`（含 `#[cfg(unix)]` 的 agent 路径；**Windows 上不参与编译，需在 Linux/macOS 侧补验**）
  - `Handler` 改为原生 async trait（去掉 `#[async_trait]`），`check_server_key` 入参改为 `PublicKeyOrCertificate`（证书形式统一 `.public_key()` 后按公钥校验）
  - `PrivateKeyWithHashAlg::new` 不再返回 `Result`，移除对应的 `map_err` 分支
  - 单测去掉 RNG 依赖：改用两把固定测试公钥（`PublicKey::from_openssh`）—— `rand_core 0.10` 已移除 `OsRng`，且 `PrivateKey::random` 要求的 trait 与 rand 0.8 不兼容；`connection` 的 `dev-dependencies.rand` 随之删除

- `gpui-kit` 0.8.1 → **0.9.0**（2026-11-08，分支 `upgrade/gpui-kit-0.9.0`），同批开启 `gpui-fast`：
  - 家族同版本 0.9.0（`gpui-kit` / `gpui-base` / `gpui-component` / `gpui-kit-assets`）；`gpui-pre` 0.3.10 → **`=0.3.11`**、`gpui-fast` 0.1.12 → 0.1.13
  - `gpui-base` / `gpui-component` 整目录换 0.9.0 发布包源码后**私有 patch 逐条重打**（11 个文件）；上游 0.9.0 仍无 `add_cursor_above_line` / `add_cursor_below_line` / `collapse_cursors` / `select_columnar_block`，这 4 个符号不能指望上游
  - `git apply` 在本机不可用（发布包行尾与 patch 上下文行不匹配，13 个 hunk 全 reject），改为锚点字符串替换（每条先断言出现次数），全过程见 `docs/architecture/ui/gpui-kit-0.9.0-upgrade-report.md` §3
  - `gpui-fast` 是**换渲染内核**：`gpui-fast*` 与 `gpui-pre*` 两套核心同编（构建时间/磁盘各多一份，二进制不双份）；`gpui-fast` 走 `windows-manifest-provided-by-host`（自己不自嵌清单），但依赖图里 `gpui-pre` 的默认 feature `windows-manifest` 已经嵌了一份 ID=1 清单（内容含 PerMonitorV2 / SegmentHeap / comctl32 v6 / asInvoker），应用侧再嵌会 `CVT1100` 资源重复 → `LNK1123`；因此 `crates/app/build.rs` 保持只嵌 icon，并注释说明何时才需要自嵌（**1.1.0 复核，2026-12-26**：`gpui-kit` 的 `gpui-fast` feature **不**转发 `windows-manifest-provided-by-host`，`gpui-fast-windows` 回归自嵌清单，2026-12-06 补的 `set_manifest_file` 已撤回，结论不变——宿主只嵌 icon；证据见 [`gpui-kit-1.1.0-upgrade-report.md`](gpui-kit-1.1.0-upgrade-report.md) §10）
  - 验证：`cargo check` 三级 + 开 `gpui-fast` 后再全量 check 均 0 error 0 warning，**项目侧零代码改动**（断裂面全被 vendor patch 吸收）；运行时（IME 组字 / 多光标 / 折叠 / 拖拽 / a11y / 滚动性能）未验

- **patch 级批次**（2026-11-08，分支 `chore/deps-patch-batch-2026-11`）：一次性升 12 个补丁版本，**项目侧零代码改动**
  - `tokio` 1.53.1 → **1.54.1**、`tokio-util` 0.7.19 → **0.7.20**、`serde_json` 1.0.151 → **1.0.154**、
    `thiserror` 2.0.20 → **2.0.21**、`uuid` 1.26.1 → **1.29.1**、`encoding_rs` 0.8.41 → **0.8.44**、
    `flate2` 1.1.10 → **1.1.11**、`bigdecimal` 0.4.10 → **0.4.11**、`jupyter-protocol` 2.0.2 → **2.0.3**（根表原先写 2.0.1，已对齐）、
    `rand` 0.10.2 → **0.10.3**、`similar` 3.2.0 → **3.2.1**、`winresource` 0.1.31 → **0.1.34**
  - 锁的连带变化：`jupyter-protocol` 2.0.3 去掉 `multiversion` / `multiversion-macros`（少两个包）；
    `thiserror 1.0.69` / `rand 0.8.8` `0.9.5` / `similar 2.7.0` 三份旧版本仍在（第三方钉死，与 R2 的多版本现状一致）
  - 验证：`cargo check-all`（全 workspace 全 targets）**0 error 0 warning**，4m45s；`cargo test-all` 见下条
  - 方法论提示：`cargo update -p <pkg> --precise <ver>` 在**第一次**调用时就会把同批所有兼容的补丁版本一起带上，
    后续对已升级的包再用 `--precise <旧版本>` 会报 `package ID specification … did not match any packages`——不是失败，是已经升好了

- **sqlglot 能力释放**（2026-11-08，同分支）：版本早已在 `=0.11.1`，这轮不是升级而是**把库吃干**
  - `crates/sql/src/analysis.rs` 新建，8 项上游能力统一出口（`scope_report` / `column_types` / `lineage_of_column` / `diff_summaries` / `pushdown_sql` / `plan_summary` / `translate_time_format` / `unsupported_for_target`），一律 `Result<_, String>`、错误只带一行中文原因；`pub use` 到 `engine::sql`，业务侧不必摸 `sqlglot_rust`
  - 编辑器侧接 6 处：悬停补「来源：a、b」+ 悬停表/列列表（`sql_hover.rs`）、代码动作「把 WHERE 下推进子查询」（`face_actions.rs`）、语义诊断加设置闸（`face_diag.rs`）、**悬停列补「类型：X」**（`column_types`，2026-11-08 第二批）、**方言转译的状态栏提示**（`translate_time_format` + `unsupported_for_target`，落在 `translate::notes`）
  - **表列快照复用既有通道**：`WorkbenchCompletion` L1 缓存（`Catalog.columns` 带类型名）→ `editor_catalog::pump` 每秒按文档推给 `EditorShared` → hover / 补全 / 语义诊断共读。对**每个源库**生效（MySQL / PG / SQLite / Oracle / SQL Server / DuckDB），不是 DuckDB 分析模式专有
  - 设置暴露：`crates/settings` 新增 `sql_analysis` 域（model / registry entries / service 三层 + 3 个 `Bool` 开关），偏好走「原子量 + 装配层 sink」跨层传递（`settings` 不依赖 `rds-sql`），启动时用落盘值推一次保证首帧生效
  - 验证：`cargo test -p rds-sql -j 2` **206 passed**（195 基线 + `analysis` 11 条）；`cargo test -p rds-settings --lib` 34 passed；`cargo test -p rds-editor --lib` **750 passed / 2 条既有失败**（+4 条本轮悬停/转译用例）；`cargo build -p rds-app` 8m17s 通过 + 20s 启动冒烟 0 panic / 0 ERROR
  - 压后（逐条触发条件见 `sqlglot-unwired-backlog.md`）：`lineage_of_column`（等血缘面板）、`diff_summaries`（等版本/结果对比界面）、`plan_summary`（只该进调试面板，不给普通用户）、`builder` 自由构造器、方言动态注册

以上验证：`cargo check-all` 全量通过；`cargo test-all`（全 workspace）**约 430 项全过**（engine 219 / insight 53 / mock 56 / connection 21 / shared 19 / workbench 12 / project 10 / plugin 11，加 workbench 集成测试 19 项）。

待办：

| 依赖 | 当前 | 最新可用（2026-11-07 核实） | 代码使用点 | 备注 |
| --- | --- | --- | --- | --- |
| `duckdb` | `=1.20001.0`（DuckDB 2.0.1） | ✅ 已升（2026-11-26；隔离分支改完后合入 `main`，见 `duckdb-2.0.1-upgrade-report.md`） | `crates/engine`（`DUCKDB_LIB_DIR` 动态链接） | `arrow` 同批到 60.2.0；**必须 `=` 精确锁定**（caret 会被解析到 1.5 / 2.0 的别的补丁并连带换 arrow）；2.0 线有存储格式单向兼容（默认 storage version 69，旧版读不了）——**已决定不兼容 1.5 客户端**（不做版本探测 / 只读挂载，报告 §9.1）；回退只是把代码退回 1.5，且必须避免打开 2.0 写出的分析库 |
| `arrow` | 60.2.0 | ✅ 已随 `duckdb` 同批升（2026-11-26） | — | **不可单独升**，须与 `duckdb` 同步（见 R4）；58→60 已核对：116 处引用符号全在、`DataType` 41 个变体零增删、default features 未变；`comfy-table` 7→8 同批 |
| `gpui-kit` | `0.10.0` + `features = ["gpui-fast"]` | ✅ 已升（2026-11-22，隔离分支 `upgrade/core-2026-11-22`） | UI 全仓 | `cargo check --workspace` 0 error；`cargo test --workspace` 155 target 全 ok / 4617 passed / 0 failed；剩目视验收与 clippy，见 `core-packages-2026-11-22-upgrade-assessment.md` §11 / §12 |
| `sqlglot-rust` | `=0.11.2` | ✅ 已升（2026-11-22） | `crates/sql` | 与 `lax-sql 0.3.0` 同批（语义走 sqlglot、排版走 lax）；854 条 SQL 用例与基线一致，见 `core-packages-2026-11-22-upgrade-assessment.md` §5 / §11.5 |

（驱动层（`rusqlite` / `sqlx` / `mysql_async`）、连接层（`russh`）已升到可用的最新版；SQL 引擎与 UI 家族的上游新版本见上表。）

> 上表"最新可用"口径截至 2026-11-07。**2026-11-22 的复查结论见
> `docs/architecture/dependencies/core-packages-2026-11-22-upgrade-assessment.md`**：
> `gpui-kit` 已发 `0.9.1` / `0.10.0`（连带 `gpui-fast` `0.1.17`、`gpui-pre` `0.3.12`）、
> `sqlglot-rust` 到 `0.11.2`、`duckdb` 2.0 线到 `1.20001.0`。该文给出逐包的升/不升判断、
> 前置条件，以及 `rustls-webpki` `0.103.15` → `0.103.17` 的 CVE 侧发现。
>
> **执行结果（2026-11-22）**：`gpui-kit` 家族已升 0.10.0、`sqlglot-rust` 0.11.2、`rustls-webpki` 0.103.17；
> `duckdb` / `arrow` 按该文 §4 结论**不动**（DuckDB 2.0 线要 `arrow ^60` 且存储格式单向兼容，
> 切换窗口与前置条件见该文 §13）。升级在隔离 worktree（`RdataStation-v2-core-1122`）完成，
> 全程记录见该文 §11，合流记录见 §12。

### 4.1 并入主线（2026-11-08）

分支 `chore/deps-patch-batch-2026-11` rebase 到 main（`a569df57` 一次、`5675df1e` 又一次——
中间 main 又落了折叠末行与清技术债 2 个 commit，与本分支改动面零重叠，二次 rebase 17/17 无冲突），
随后补了一个移植 commit「把 main 的书签列 / 折叠说明 patch 移植到 gpui-kit 0.9.0 内核」
（hash 随 rebase 重写，以标题为准；并入时 `dce9433d`），之后又补了两次文档账目提交，分支 tip 到
`95997ebb`，最后 `--ff-only` 并入 main（main 与分支同指针，无 merge commit）。收尾提交（移植脚本归档、
验证记录）在 main 上是 `46bb8cd8`。

rebase 顺带暴露的一个坑（值得记住）：vendor 目录是**整目录替换**，main 在这两个
vendor 上还叠着私有 patch。rebase 时若对冲突文件取「我们的 0.9.0」，git 会把对方的 patch
**静默合并进去一部分**——`state.rs` 落了 41%（91/224 行），`element.rs` 落 0%（464 行全丢）。
两边都不报错，结果就是书签列数据结构在、绘制与点击不在。判据：挑一个只在该 patch 里出现的符号
（这里 `GutterMarkerKind`）在目标版本里 grep，若只在定义侧命中、调用侧 0 命中，就说明功能被削了
一半。详见 `docs/architecture/ui/gpui-kit-0.9.0-upgrade-report.md` §9。

回退通道：`backup/pre-rebase-2026-11-08`（rebase 前的完整状态，`a82123c0`）。

回归（`cargo test --workspace -j 1 --no-fail-fast --exclude rds-mock`，135 个目标）：
**3502 passed / 9 failed**。9 条里 8 条与升级前的基线逐条对应（`rds-editor` 2 条既有 +
`analytics-resource` / `connection-dialog` / `database` / `mock_panel_probe` / `scratchpad_editor_entry`
5 个目标里的 gpui-fast 观察层口径），第 9 条 `rds-ui-guard::no_new_hardcoded_color_or_pixel`
**是 main 自带的**（`44040e21` 的列宽自适应在 `result_panel` 新增裸 px 未登记 BASELINE），本分支
没碰 `crates/result_panel/`。排除 `rds-mock` 的原因是 main 自己的
`crates/mock/src/generators/text.rs:222` 声明了 `mod tests;` 但对应文件未提交（`E0583`），属在改内容。
详见 `docs/architecture/ui/gpui-kit-0.9.0-upgrade-report.md` §10。

**文档同步**：本轮除新增两份报告（`gpui-kit-0.9.0-upgrade-report.md` §9/§10、本节）外，还把
「描述当前状态」的过期版本号一并改掉——`docs/project-progress.md`（1.5.5→1.5.6）、
`docs/architecture/connection/connection-module-spec.md`（两处，含 `DUCKDB_LIB_DIR` 路径）、
`docs/architecture/core-design-current.md`（`third_party/duckdb/1.5.5`→`1.5.6`）、
`docs/architecture/runtime/data-paths.md`（扩展目录示例 `v1.5.5/`→`v1.5.6/`）。
**故意不改**的是历史记录型引用：`connection-test-report-2026-10-01` /
`database-navigator-test-report-2026-10-03` / `property-test-report-2026-10-03` / `editor-dev-plan` §0
历史条目 / `editor-architecture.md` 的踩坑条目 / `gpui-kit-0.8.0-upgrade-report` —— 那些写的是
「当时在 1.5.5 上实测出的事实」，改版本号会把历史记录改成假话。

**收尾状态（2026-11-08）**：只做**本地**合并，`origin/main` **未推送**（远端仍是旧状态，需要对外同步
时另跑 `git push origin main`）。隔离工作区 `D:\RdataStation\RDS\RdataStation-v2-upgrade` 已删（释放
62.36 GB `target` + 0.35 GB `.rds`），`duckdb` 库文件已手工放入主工作区（`third_party/duckdb/*/` 在
`.gitignore`，ff 不会带走）。主分支冷编 12m56s（0 error 0 warning）+ 20 秒冒烟 0 panic，
全量测试 **142 目标 / 3794 passed / 10 failed**（9 条基线 + 1 条工作树未提交改动），
证明与验证的原始账目见 `docs/architecture/ui/gpui-kit-0.9.0-upgrade-report.md` §12；
**需要肉眼判的 8 项登记在 `docs/architecture/ui/ui-todo.md` §五（V-1 ~ V-8）**。

## 5. 关键依赖与约束

### DuckDB 内核与扩展（**不要为了拿扩展而重编内核**）

原则：**扩展的获取与内核的编译解耦**。DuckDB 是图上最重的原生依赖（`features = ["bundled"]` 会把 C++ 内核一起编，单次重建数分钟，并发链接尚会 OOM——全仓固定 `-j 2` 即是此因），因此：

1. **扩展一律 `INSTALL` 到指定目录**（已实现：`duckdb/manager.rs::configure_connection` 设 `extension_directory` 后再 `LOAD`；扩展的安装与状态由 `duckdb/accel.rs` 承担——2026-09-19 之前这里写的是 `dbi/engine/duckdb_engine.rs::init_extensions`，那个模块已随废弃的 `dbi` 层删除）。目录随数据目录走，可备份 / 离线分发，不随编译产物漂移。
2. **需要新扩展时先试 `INSTALL` / `LOAD`**；只有当扩展与内核 **ABI 不匹配**时才谈内核升级，且升级走**外部预编译库**（关掉 `bundled`，指向外部构建产物 / 系统库，如 `DUCKDB_LIB_DIR` 指向外部 `libduckdb`），**不要让扩展变更触发内核重编**。
3. **扩展仓库与版本固定**（可复现 + 可离线）：`INSTALL` 只在升级扩展时联网，日常构建不取包。
4. 本地加速 / 分析模式依赖的 `mysql` / `postgres_scanner` 等扩展属第 1 条范畴：装到扩展目录、随会话 `LOAD`，**不是**通过给内核加 feature 获得。

### 业务关键依赖

- **`sqlglot-rust`｜SQL 编辑器的解析 / 格式化 / 转译**：`crates/sql`（`rds-sql`，2026-10-29 自 engine 抽取）是它在全仓的**唯一接入点**（`engine.rs` / `parser.rs` / `formatter.rs` / `transpiler.rs` / `builder.rs` / `split.rs` / `highlight.rs` / `semantic.rs` / `bind.rs`，脚本词法器在 `script/`）；`crates/engine/src/sql/mod.rs` 只是 `pub use rds_sql::*` 的命名空间薄壳，业务模块不直接依赖 sqlglot API。它直接支撑编辑页面的 SQL 能力，因此精确锁定 `=0.11.1`。升级前必须跑 SQL 回归：`cargo test -p rds-sql`，覆盖 parser（语句分类）/ formatter / transpiler / builder，其中 `builder::tests::test_generated_sql_is_pinned` 钉住了生成 SQL 的字面结果（含标识符加引号方式）。
- **`gpui-kit` 家族**：`gpui-kit` / `gpui-base` / `gpui-component` / `gpui-kit-assets` 必须同版本，随 GPUI-kit 发布节奏整套升（见 R4）。
- **`arrow` 跟随 `duckdb`**（见 R4）。

### 加密后端约束（不要改回默认）

- `russh` 默认 feature 走 `aws-lc-rs` 后端，其构建脚本在 Windows 上要求本机安装 NASM，缺失会直接构建失败。本仓改用官方支持的 `ring` 后端：
  `russh = { version = "0.63.3", default-features = false, features = ["ring", "rsa", "flate2"] }`。
  `ring` 与 `aws-lc-rs` 同属 BoringSSL 家族，SSH 算法集合基本一致；`rsa`（RSA 密钥）与 `flate2`（压缩）保持启用。
- `aes-gcm` 只用于 `crates/shared/src/crypto.rs` 的密码加解密（12 字节 nonce + AES-256-GCM + base64），升级后密文格式不变，已有密文可继续解开。
- 另：`reqwest` → `rustls` 链路也会带入 `aws-lc-sys`，本机实测未触发 NASM 报错（两处配置不同）；新机器首次构建若报 NASM 缺失，优先查这条链（装 NASM 或调整 rustls 的 crypto provider）。

### native 库约束（links）

- `sqlx` 与 `rusqlite` 都间接依赖 `libsqlite3-sys`，而它声明 `links = "sqlite3"`——**同一依赖图里只能存在一份**，否则 cargo 直接拒绝解析（报 links 冲突）。实测：sqlx 一旦启用 `macros` / `migrate` / `json`（经 `sqlx-macros-core`）就会把 `sqlx-sqlite` 拉进图，从而钉死旧版 `libsqlite3-sys`，使 rusqlite 无法升级（0.40 需 0.38）。
- 因此本仓 sqlx 用**最小 feature 集**（0.9 的写法）：`default-features = false` + `["mysql", "postgres", "runtime-tokio", "tls-native-tls"]`。我们只用运行时的 `sqlx::query` / `query_scalar`（不用 `query!` 宏、不用 sqlx 迁移、不用 JSON 列），所以去掉 `macros` / `migrate` / `json` 是安全的。
- 动这条规则前先确认：一旦 sqlx 重新引入 `sqlx-sqlite`，必须保证它与 rusqlite 需要**同一个** `libsqlite3-sys` 版本（或干脆先升级 sqlx）。
- 本次为拿到干净解析，`Cargo.lock` 整体重新生成过一次（各依赖仍在 caret 范围内取最新）。

### 存量评估

- **`specta`｜v1 遗留，暂留**：全仓 31+ 处 `use specta::Type` / `#[derive(Type)]`（engine 最多），但**没有任何导出器消费**（根表无 `specta-typescript` / `tauri-specta`），当前只产出类型元数据、没有实际产物——它是 v1（Tauri + TS 前端）留下的。结论：**暂时保留**（M9 插件或未来对外类型导出可能复用；删除涉及 31 个文件，恢复成本更高）。若确定 v2 不再对外暴露类型，可作为一次独立清理移除，同时去掉 `=2.0.0-rc.25` 这个 rc pin。

### 已知脆点（本轮发现，未修）

- `crates/connection/src/known_hosts.rs` 的 `verify()` 用 `PublicKey == PublicKey` 比较，而 `ssh_key::PublicKey` 的 `PartialEq` **包含 `comment` 字段**；写入侧用的 `public_key_base64()` 又只输出 base64 本体（不含类型前缀与注释）。所以当 known_hosts 行尾带注释（部分工具生成或手工粘贴）时，解析出的 key 注释非空、与服务端 key（注释恒空）不等，**即使密钥一致也会判定为不匹配并报 MITM 风险**。建议改为比较 `key_data()` 或 SHA-256 指纹（语义等价、与注释无关）。

## 6. 工程约定

- `v1/` 为历史参考实现，自带 workspace 与 `Cargo.lock`，不参与 v2 构建；根 `Cargo.toml` 用 `exclude = ["v1"]` 显式排除（否则在 `v1/backend` 下执行 cargo 会报 “believes it's in a workspace when it's not”），该目录后续删除。
- 新增 crate 时：先在根表确认依赖是否已有条目，没有再加到根表；crate 内只写 `dep.workspace = true`。

### crate 命名（三层一一对应，2026-10-23 全仓统一）

| 层 | 规则 | 示例 |
| --- | --- | --- |
| 目录 | `crates/<name>`，snake_case，= package 名去 `rds-` 前缀 | `crates/result_panel` |
| package 名 | `rds-` + kebab-case（Cargo 发布名，已全仓统一） | `rds-result-panel` |
| 依赖键 | 根表 `[workspace.dependencies]` 键 + crate 内 `.workspace` 写法 = 目录名（snake_case） | `result_panel = { path = "crates/result_panel", package = "rds-result-panel" }` → crate 内 `result_panel.workspace = true` |

- 代码内 `use <键名>::`（如 `use result_panel::grid`）；集成测试按 package 名（`use rds_result_panel::…`），不受依赖键名影响。
- 2026-10-23 统一记录：`crates/rds-search` → `crates/content_search`（键 `rds_search` → `content_search`，package 更名 `rds-content-search`——「search」与 scratchpad 内部 `mod search` 冲突，故取业务语义名）、`crates/connection-dialog` → `crates/connection_dialog`（键连字符 → 下划线）；其余 package 名不变。
- 新增 crate 三件套检查：目录 / package / 依赖键按上表对齐；改名一律 `git mv`（保留历史）。
- 项目级 `.cargo/config.toml` 只放「怎么构建 / 命令别名」，不放依赖版本与镜像：
  - 版本归根 `Cargo.toml` + `Cargo.lock`；镜像归机器级配置（本机在 `CARGO_HOME` 的 config.toml 指向 tuna），写进仓库会影响其他网络环境与 CI
  - 不要写 `[profile.*]`：Cargo 1.57 起只认根 `Cargo.toml`（`v1/backend/.cargo/config.toml` 里的 profile 就是这样失效的）
  - 当前内容：`check-all` / `test-all` / `clippy-all` 三个别名，用来弥补 `default-members` 导致裸 `cargo test` 只覆盖 app 图的行为

## 7. 实现位置映射表

| 设计决策 | 代码位置 |
| --- | --- |
| R1 第三方依赖版本唯一入口 | `Cargo.toml` → `[workspace.dependencies]` |
| R1 内部 crate 路径唯一入口 | 同上（`paths` / `shared` / `engine` / `connection` / `insight` / `mock` / `settings` / `workbench` 条目） |
| R2 crate 内写法 | `crates/*/Cargo.toml`（成员清单见根 `Cargo.toml` `members`） |
| R3 版本取值来自解析结果 | `Cargo.lock` ↔ 根表版本号 |
| R4 例外：gpui-kit | `Cargo.toml` → `gpui-kit = { version = "0.9.0", features = ["gpui-fast"] }`（vendor 两个包见 `[patch.crates-io]`，清单见 `crates/app/build.rs`） |
| R4 例外：specta / sqlglot-rust | 同上（精确锁定条目；sqlglot 的唯一边界见 `crates/sql`） |
| R4 例外：arrow 跟随 duckdb | 同上（`arrow` / `duckdb` 条目） |
| v1 目录不参与构建 | `Cargo.toml` → `workspace.exclude` |
| 版本继承（version/edition） | `Cargo.toml` → `[workspace.package]` |
| 编译时间：默认只构建 app 图 | `Cargo.toml` → `workspace.default-members` |
| 编译时间：依赖不产 debuginfo | `Cargo.toml` → `[profile.dev.package."*"]` |
| 项目级构建别名 | `.cargo/config.toml` → `[alias]`（`check-all` / `test-all` / `clippy-all`） |
| crate 命名（目录/键 = 去前缀名） | 根 `Cargo.toml` 成员与依赖键 + 本文件 §6 |
| 加密后端约束（ring） | `Cargo.toml` → `russh` 条目（`default-features = false`） |
| native 库约束（links） | `Cargo.toml` → `sqlx` 条目（最小 feature 集） |
| SQL 生成结果回归 | `crates/sql/src/builder.rs` → `tests::test_generated_sql_is_pinned` |
| sqlx 0.9 动态 SQL 审计 | `crates/engine/src/driver/native/{mysql,postgres}.rs` → `sqlx::AssertSqlSafe` |
| rand 0.10 系统随机源 | `crates/shared/src/crypto.rs` → `SysRng` + `TryRng::try_fill_bytes` |
