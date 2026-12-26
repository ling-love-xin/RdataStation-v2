# 埋点 / 探针 / 脚手架存量盘点

盘点日期：2026-12-26。目的：回答「仓库里哪些埋点、探针、一次性脚手架已经失去意义、
可以删掉」，并把「不能删」的依据写下来，避免下次再从零判断一遍。

结论分三档：**保留（产品行为）** / **保留（诊断能力）** / **可删（过程产物）**。

## 1. `probe` 这个词在本仓不是埋点

`crates/**/src` 下 354 处 `probe|println|eprintln|dbg!|RDS_PERF_TRACE` 命中，
**没有一处是游离的调试打印残留**。全部 `probe` 都是业务功能，逐项核验：

| 位置 | 是什么 |
| --- | --- |
| `engine/src/services/connection_probe.rs`、`ConnectionService::build_probe_config`、`network.rs` 的 `net-test-{conn}` | 连接探测（TCP / 认证 / 驱动可用性） |
| `engine/src/duckdb/file_source/probe.rs`、`engine/src/duckdb/probe/file_probe.rs` | 数据文件格式探测（CSV/Parquet 嗅探） |
| `kernel/src/registry.rs::probe_python` | 运行时探测 Python 内核 |
| `paths/src/lib.rs` 的 `.rds-write-probe` / `probe_writable` | 数据根可写性探测 |
| `insight` 的整套 `probe_dialog`（`open/confirm/cancel_probe_dialog`、`probe_set_*`、`ProbeConfig`） | 数据洞察的「采样探测」配置 UI |
| `workbench/components/add_source` 的 `probe_progress` / `probe_done` / `probe_plan` | 添加数据源向导的探测阶段 |
| `components/engine_health/view.rs::probe_once` | 引擎健康检查 |
| `editor/services/src/sql/diagnostics.rs` 的 `PROBE_BUDGET` | LSP 诊断的探测预算 |
| `app/src/editor_result_edit.rs::probe_key_columns` | 可编辑结果集的主键推断 |

**结论：`probe` 一律保留。** 它们不是性能埋点，删掉就是删功能。

## 2. `println!` / `eprintln!` 在 `src/` 里全在测试内

逐条确认，除产品日志外没有一条落在生产路径的非日志位置：

| 位置 | 归属 |
| --- | --- |
| `store/src/persistence/metadata_cache.rs` 5110/5593/5603/5629/5641/5654 | `#[cfg(test)]`：打印 EXPLAIN 计划 |
| `kernel/src/registry.rs:572` | `#[cfg(test)]`：`--nocapture` 诊断 |
| `kernel/src/session.rs` 1101/1183 | `#[cfg(test)]`：Windows 中断限制判据 |
| `plugin/src/operation_audit.rs:103` | `#[cfg(test)]`：global.db 起不来时跳过 |
| `sql/src/formatter.rs` 的 `probe_*`、`result_panel/src/grid/tests.rs`、`shared/src/fact.rs:967` | 全是测试 |

**产品级日志保留且合理**（它们是可运维性，不是埋点）：`app/src/main.rs` 的
`[startup]` / `[panic]` / `[perf]`、`settings/src/persistence.rs`、
`shared/src/crypto.rs`、`store/src/logging/subscriber.rs`、`workbench` 各窗口打开失败、
`paths/src/lib.rs` 数据根回退。

## 3. 诊断能力：`grid::calls`

`crates/result_panel/src/grid/calls.rs` 是 **2026-12-26 定位 #25 时新增的常设诊断**，
不是历史遗留：

- 三个 `AtomicUsize` 计数（`render_tr` / `render_td` / `rows_count`）+ 两个 `AtomicU64`
  纳秒累加。
- 生产成本：每帧约 353 次 `Relaxed` 自增 + 353 次 `Instant::now()`，合计 < 10 µs，
  占修复后一帧（52.6 ms）的 0.02%。
- 它回答的问题别的手段回答不了：**「可见行是不是被算成了全集」**——虚拟列表一退化，
  帧耗就随总行数爆炸，而这条只能靠计数看出来。

**保留。** 判读口径写在模块文档里（`render_tr` 的增量应 ≈ 可见行数）。

## 4. 可删：`tools/_archive/`

约 350 个文件，全是历史过程产物，**没有任何 docs 引用**：

- 两份 1.2 MB 的 `.pdb`（调试符号，源码早就不在）
- `r21` … `r31` 一批 2026-09-10 的死调试日志（`tools/_archive/r*_*.log`）
- `fix_round*` / `migrate_round*` / `patch_r2*` 一次性脚本

## 5. 可删：`.rds/tmp/` 的本轮过程文件

`probe*.txt` / `chk_*.txt` / `sb_*.txt` / `msg_*.txt` / `st*.txt` / `disk*.txt` 等
（gitignore，不入库）。目录本身**必须保留**：`.cargo/config.toml` 把 `TEMP` 钉在这里。

`.rds/data` 是应用真实数据，**任何情况下不动**。

## 6. 不能删：`tools/` 顶层 40 个脚本

逐一核验 docs 引用，全部是活工具链：

| 被引用于 | 脚本 |
| --- | --- |
| `data-paths.md` §5/§6 | `clean-temp.sh`、`hygiene-check.sh`、`target-guard.sh` |
| `duckdb-linking.md` §9 | `zip-dir.ps1`、`build-instance-project.py`、`verify-instance-project.py` |
| `mock-architecture.md` D13/D41/D42 | `gen_mock_generator_catalog.py`、`verify-integration-log.ps1`、`launch-check.ps1`、`poll-check.ps1`、`run-check.cmd` |
| `release-pipeline.md` §归档 | `launch-integration-test.ps1`、`poll-integration-test.ps1`、`run-integration-test.cmd`、`diff-test-runs.ps1` |
| `crate-slimming-plan.md`、`plugin-user-guide.md`、`result-panel.md`、`docs/reports/*` | `count-warnings.ps1`、`scan-fffd.py`、`cleanup-test-residue.ps1`、`test-per-pkg.ps1`、`gen_palette_options.py`、`theme_audit.py`、`gen_theme_keys.py` |
| 本文件 §3 / `perf-budget.md` | `perf_startup.ps1` |

`plugin-drivers/` 与 `plugin-render-mermaid/` 是活工具链（示例插件）。

## 7. `#[ignore]` 存量：27 条

| crate | 条数 |
| --- | --- |
| `rds-plugin`（driver） | 13 |
| `rds-kernel` | 6 |
| `rds-store` | 3 |
| `rds-shared` | 2 |
| `rds-database` | 2 |
| `rds-engine` | 1 |

全部是「需要真实外部依赖」的集成用例（真实数据库、真实 Python 内核、全局 db 目录），
不是被临时禁掉的坏用例。**保留**，各自在用例文档注释里写了前置条件。

## 8. 一句话结论

- **可删的只有过程产物**：`tools/_archive/`（~350 文件，含 2.4 MB 死 `.pdb`）与
  `.rds/tmp/` 的临时文件。
- **代码里没有一处「失去意义的埋点」**——`probe` 是功能，`println` 在测试里，
  `calls` 是新加的诊断。
- 真正让一帧慢 261 ms 的不是埋点，是 `render_th` 的两次全列预计算
  （见 [`perf-budget.md`](perf-budget.md) §5.5）。
