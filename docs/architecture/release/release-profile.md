# 发布 profile：`[profile.release]` 配方与实测

> 状态：**已落地（2026-12-26）** · 关联：`release-pipeline.md`（发布流水线与 240 分钟预算）、`../../backlog.md` §3.3 #12（本项出处）、`dependencies/gpui-kit-1.1.0-upgrade-report.md`（构筑体积的主要来源是 gpui 视图层与驱动栈）

## 1. 一句话

根 `Cargo.toml` 补 `[profile.release]`：`opt-level = 2` + `lto = "thin"` + `codegen-units = 1`。
本机实测比默认 profile **exe 小 15.3%、冷构建还快 16.8%**——瘦和快在这里不冲突，因为默认的 `opt-level = 3`
多出来的优化趟比 LTO 与单 codegen unit 的开销更贵。

## 2. 配方与逐项理由

```toml
[profile.release]
opt-level = 2
lto = "thin"
codegen-units = 1
```

| 项 | 取值 | 为什么不取别的 |
| --- | --- | --- |
| `opt-level` | `2` | `3` 是默认值，实测体积更大、构建更慢（见 §3）；`"s"` 会更小但牺牲运行时——本项目热路径是 GPUI 逐帧绘制与结果集合成，掉帧比省 3 MB 更贵 |
| `lto` | `"thin"` | `"fat"` 只再瘦 3.6%，却多花 19.6% 构建时间（§3）；thin 的跨 crate 内联在 UI 型二进制上已吃掉大部分收益 |
| `codegen-units` | `1` | 体积与内联的主要来源；配合 thin，后端并行度仍在可接受范围 |
| `panic` | **不写**（用默认 `unwind`） | 生产代码有 5 处 `catch_unwind` 做后台作业隔离（见 §4），`abort` 会让单个作业 panic 打死整个进程 |
| `strip` | **不写** | 本仓 Windows 产物没有 `.debug*` 节、发布包也不含 `*.pdb`，实测对 exe 体积**零收益**（§3.3）；写了反而会让 release 崩溃日志失去符号 |

## 3. 实测

### 3.1 测量条件

| 项 | 值 |
| --- | --- |
| 机器 | 本机 Windows（x64），`rustc 1.100.0-x86_64-pc-windows-msvc`，MSVC `14.51.36231` |
| 命令 | `cargo build --release -p rds-app --bin rds-app -j 2`（与 `release.yml` 同包、同并行度，只去掉 `--locked` / `--target`；`crates/app` 只有一个 bin，`--bin rds-app` 与默认等价） |
| 环境 | `DUCKDB_LIB_DIR` 指向 `third_party/duckdb/2.0.1`；`.cargo/config.toml` 的 `TEMP` 钉在仓库内 `.rds/tmp` |
| 计时 | 墙钟秒，含依赖编译与链接，不含清理 target |
| 体积 | `target/release/rds-app.exe` 字节数 |
| `-j 2` | 冷 target 全并行会 OOM（`link.exe` exit `0xc000012d`），必须限并行 |

### 3.2 三档对比

| 档 | profile | 构建耗时 | exe 体积 | `.text` | `.rdata` |
| --- | --- | --- | --- | --- | --- |
| **A（默认，改前）** | `opt-level=3`、无 LTO、`codegen-units=16` | 2454 s（40.9 min） | 150.87 MiB | 114.80 MiB | 36.66 MiB |
| **C（采用）** | `opt-level=2`、`thin`、`cu=1` | **2041 s（34.0 min）** | **127.74 MiB** | 99.94 MiB | 29.11 MiB |
| **D** | `opt-level=2`、`fat`、`cu=1` | 2442 s（40.7 min） | 123.18 MiB | 98.51 MiB | 26.16 MiB |

相对 A：

| 档 | 耗时 | 体积 | `.text` | `.rdata` |
| --- | --- | --- | --- | --- |
| C（采用） | **−16.8%**（−413 s） | **−15.3%**（−23.13 MiB） | −12.9%（−14.86 MiB） | −20.6%（−7.55 MiB） |
| D | −0.5%（−12 s） | −18.4%（−27.69 MiB） | −14.2% | −28.6% |

D 相对 C：体积 −3.6%（−4.56 MiB），耗时 **+19.6%**（+401 s）。这就是选 thin 不选 fat 的全部理由——
多等 6.7 分钟换 4.5 MB，对 130 MB 级的二进制不划算；而 Winc 那种十几 MB 的编辑器，fat 的边际收益占比大得多。

**为什么 C 比默认还快**：`opt-level = 3` 相对 `2` 会多跑一批更贵的优化趟（向量化、更深的循环变换），
本项目绝大多数代码是 UI 与粘合层，这些趟拿不到收益却要照付时间；LTO 与 `cu = 1` 的开销没有吃掉这笔净收益。

### 3.3 关于 `strip` 的实测

改前（A 档）与改后（C、D 档）的 exe 节表都**没有** `.debug_info` / `.debug_*` 节，
`target/release/` 下也**没有** `rds-app.pdb`，`tools/package-release.sh` 的打包清单同样不含 `*.pdb`。
即：`strip` 在 Windows 这条链路上没有东西可删，写了不影响 exe，只会让将来若开 `debug` 时的崩溃日志失符号。
**不写。**

## 4. `panic = "abort"` 为什么否决

`abort` 让 panic 直接终止进程、**不展开栈**，`catch_unwind` 因此永远接不到 panic。
本仓的生产路径正在用 `catch_unwind` 把后台作业的 panic 隔离成"这一个作业失败"：

| 位置 | 兜住的是 |
| --- | --- |
| `crates/database/src/nav_jobs/worker.rs:736` | 导航作业（库表树刷新）单次失败 |
| `crates/workbench/src/services/mock_jobs.rs:133` | Mock 数据生成作业 |
| `crates/analytics_resource/src/jobs/mod.rs:318` | 分析资源作业通道（通道 + pending 守恒） |
| `crates/mock/src/mock_view/generator_library/state.rs:117` | 生成器样例预览（空参数区间） |
| `crates/mock/src/mock_view/detail/params.rs:135` | 生成器参数预览占位文案 |

改成 `abort` 等于把"一个作业炸了"升级成"整个应用消失"，与 `stability-and-capability-release-triage.md`
里对闪退的处置方向相反。**否决。**

## 5. 不采纳的 Winc 项

对标来源：`DEEIX-AI/Winc` 的 `Cargo.toml:130-144`
（`opt-level=2` / `lto="fat"` / `codegen-units=1` / `strip=true` / `panic="abort"`，
外加 `[profile.release.package."*"] opt-level="s"` 与 `[profile.release.package.winc-app] opt-level="s"`）。

| Winc 项 | 本项目 | 原因 |
| --- | --- | --- |
| `panic = "abort"` | 不采纳 | §4 |
| `strip = true` | 不采纳 | §3.3 |
| `lto = "fat"` | 不采纳（用 thin） | §3.2，成本/收益 |
| `[release.package."*"] opt-level = "s"` | 不采纳 | 本项目依赖里躺着 GPUI 渲染与 SQL 引擎，`"s"` 会伤运行时；Winc 自己在注释里也提醒 exe crate 设 `"s"` 时二进制反而增大 |
| `[profile.dev.package."*"] opt-level = 2` | **不采纳**（保持 `debug = false` 现状） | dev 是日常主工作态：给依赖开 `opt-level = 2` 会让每次依赖变更后的重建明显变慢，收益只在"跑 debug 构建也要求流畅"时体现；等 #13 建好基线再按数据决定 |

## 6. 对发布流水线与日常开发的影响

| 面 | 影响 |
| --- | --- |
| `release.yml` | 构建命令 `cargo build --release --locked -p rds-app -j 2 --target …` 与 profile 无耦合；240 分钟预算下，本机 34 分钟的档位比改前更宽松。`--locked` 不受影响（profile 不进 `Cargo.lock`） |
| `ci.yml` | 不跑 release 构建（跑 `cargo test` / clippy），走 `dev` profile，无影响 |
| 日常 `cargo build` / `cargo test` | 不受影响（`dev` / `test` profile 未动） |
| `cargo test --release` | 会变慢（`cu = 1` 串行度下降），本仓 CI 不用该组合 |
| 产物可复现性 | 配方进版本库即生效，云端与本地同配方；已在本机用最终配方重编一次，体积与 §3.2 的 C 档一致 |

## 7. 未验证 / 遗留

- **运行时性能未做基准**：`opt-level 3 → 2` 对本项目热路径（结果集渲染、SQL 解析、DuckDB 调用）的实际帧率/耗时影响未测，
  属 `backlog.md` §3.3 #13（性能预算 + 自动化 bench）。选 `2` 的依据是编译与体积实测 + "UI 型负载对 opt 级别不敏感"的通行经验，
  不是本项目自己的运行时数据。**#13 落地后应补一次 A/C 档同场景对比，若发现回退，把 `opt-level` 提到 3 即可（其余两项保留）。**
- **冷/热 target 口径**：A 档是冷 target 从零；C、D 档在已有 target 上改 profile 触发全量重编（profile 参与 fingerprint，
  所有 rustc 单元都会重跑，构建脚本与 proc-macro 亦如此），两者可比但非严格同起点。严格同起点需每档 `cargo clean`，代价是三轮 40 分钟以上。
- **fat 档在 CI 的可行性**未实跑：本机 40.7 分钟的档位按 runner 常见折扣估算仍在 240 分钟内，但没跑过，不作为可选项推荐。
- 过程脚本（`.rds/tmp/measure_release.ps1`、`pe_sections.py`）不入库；复现直接用 §3.1 的命令 + 看 `target/release/rds-app.exe` 字节数。
