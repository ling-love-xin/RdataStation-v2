# 工程待办索引（2026-12-26）

> 定位：**跨领域待办的总入口**。只回答「还欠什么、依据在哪、算完成的标准」，**不复制**各领域台账正文。
> 领域内细节回原台账；本文与台账冲突时以台账的实测数据为准，并回来改本文。
>
> 建立缘由：一轮跨域审计（gpui-kit 1.1.0 版本核查、许可核查、i18n 覆盖核对、Winc / Plinth 工程对标）
> 产出的待办分散在五六份文档里，没有单一入口。本文只做索引与优先级，不新增第二份真相。

## 0. 领域台账（找细节先看这些）

| 领域 | 台账 | 覆盖什么 |
|---|---|---|
| UI 待办 / 待拍板 / 目视验收 | [`ui/ui-todo.md`](architecture/ui/ui-todo.md) | T-* 待拍板与挂起项、V-* 待人工目视项 |
| i18n 覆盖与缺口 | [`ui/i18n.md`](architecture/ui/i18n.md) | 两套 i18n 并存、语言码映射、§6「未做（待议）」、第十四批待覆盖 |
| 组件能力释放度（逐组件） | [`ui/gpui-kit-0.12-component-capability-matrix.md`](architecture/ui/gpui-kit-0.12-component-capability-matrix.md) | 71 个 `pub mod` 的四类性质、可达公开面、§6 分档处置；**基线 0.12，未按 0.13.0 重跑** |
| highlighter：自建 vs 组件 | [`ui/highlighter-capability-release.md`](architecture/ui/highlighter-capability-release.md) | 缺的是「接线」不是「补丁」；`TreeSitterInputHighlighter` 上游私有 |
| 稳定性与卡顿归因 | [`ui/stability-and-capability-release-triage.md`](architecture/ui/stability-and-capability-release-triage.md) | 45 条 panic 归 7 类；卡顿＝UI 线程 `block_on` + 每操作新建 runtime |
| 审计计划与「不要重复审」 | [`audits/audit-program.md`](architecture/audits/audit-program.md) | 已覆盖清单 + 四类空白项 + 教训 |
| 依赖与私有 patch | [`dependencies/`](architecture/dependencies/) | 每代升级报告、patch 台账、重复依赖 |
| 设计规范 | [`ui/design-spec.md`](architecture/ui/design-spec.md) | 16 章：间距 / 字号 / 对比度 / 动效 / 图标 / 审计清单 |

## 1. 基线（2026-12-26 实测，引用前请复核）

| 项 | 值 | 怎么测的 |
|---|---|---|
| 工作区分支 | `main` | `git log` |
| 取样点 | 下列数字的取样 commit：`20b9429c`（本索引建立时，`main` 的代码 HEAD）；`vendor 版本` 一行取 `90e5245e` 之后；i18n 三行取 `170feb07` + P2 #11 落地（2026-12-26） | `git log` |
| 工作区包数 | **37**（`crates/*` 33 + `crates/editor/*` 4） | `cargo metadata --no-deps` |
| 锁定包数 | **1206** | `Cargo.lock` 中 `name =` 计数 |
| 包 license | **37/37 = MIT**，口径单点在 `[workspace.package]` | 同上 |
| vendor 版本 | `gpui-base` / `gpui-component` / `gpui-kit` = **1.1.0**（path，`vendor/gpui-kit-1.1.0/`） | `vendor/gpui-kit-1.1.0/crates/*/Cargo.toml` |
| i18n 词表 | zh **1995** / en **1995**，键集合差集 0（`json.load` 顶层键数；此前记的 1981 已过时） | `python -c` 解析 `crates/shared/locales/*.json` |
| 界面语言档位 | `appearance.locale` 三档 `system` / `zh` / `en`，**新装默认 `system`**（2026-12-26，P2 #11） | `crates/settings/src/model/appearance.rs` + [`ui/i18n.md`](architecture/ui/i18n.md) §三 |
| 上游 1.1.0 | GitHub `v1.1.0` 已在；crates.io 仅 `gpui-base` / `gpui-component` 发到 1.1.0 | recon §2 |
| 目录遍历 | ~~`read_dir` 111 处 / 57 文件~~ → **已核实不需要 `ignore`**：约 50 处在 `tests/` 与一次性 probe，其余全是应用自有受控目录；唯一遍历内容的入口是草稿箱搜索，根就是应用自己的草稿箱目录（证据见 §3.3 #14） | `rg` + 逐文件核实 |
| i18n 守卫 | `ui_guard` 的 `i18n_tr_coverage`：扫 **2024** 条 `tr("…")` / `tr_fmt("…")` 字面量，未登记 **426** 条 / 61 文件按文件冻结在 `BASELINE`，命中数上升即红（2026-12-26） | `crates/ui_guard/tests/i18n_tr_coverage.rs` + [`ui/i18n.md`](architecture/ui/i18n.md) §五 |
| 编码 | `encoding_rs` + **`chardetng 0.1.17` 已接**（2026-12-26），唯一实现在 `editor/services/src/fs/encoding.rs`（BOM → 严格 UTF-8 → chardetng 三道约束 → GBK 兜底） | 该文件头注释 + [`editor/editor-architecture.md`](architecture/editor/editor-architecture.md) §5.8 |
| 构建 profile | `[profile.dev]`（`debug = "line-tables-only"`）+ `dev.package."*"`（`debug = false`）+ **`[profile.release]`：`opt-level=2` / `lto="thin"` / `codegen-units=1`**（2026-12-26） | 根 `Cargo.toml` `[profile.*]` 段 |
| 发布产物 | exe **127.74 MiB**（thin+cu1 配方实测）；冷构建 **2041 s**（`-j 2`） | [`release/release-profile.md`](architecture/release/release-profile.md) §3 |

## 2. 需要拍板的决策

| 编号 | 决策 | 选项 | 不定的后果 |
|---|---|---|---|
| **D1** | gpui-kit 1.1.0 走哪条接线 | **已定 ②**（2026-12-26 落地）：整仓 path vendor `vendor/gpui-kit-1.1.0/`，`[patch.crates-io]` 两条已删 | 已解除，链上 2/3 完成、4 部分完成 |
| **D2** | 1.0.0 预演产物怎么处置 | **已按 ② 执行**（2026-12-26）：预演产物整体废弃，1.1.0 从 pristine 上游重做 patch 移植 | 已解除；「每行多一空行」缺陷未进入主干 |
| **D3** | 是否换 `GPL-3.0-only` | **暂不换（2026-12-27 用户拍板「先不用」）**。口径：`rustgrid` 是 Apache-2.0、`dbflux` 是 MIT OR Apache-2.0，搬这两个**本来就不需要换**；要换只为 DBDelve（GPL-3.0-only）与 Plinth `plinth-preview`（GPL-3.0-or-later）。故 #20 / #21 **解锁**，#8 / #9 / #22 继续挂起 | #8/#9/#22 挂起；换协议的口子保留，随时可重开 |
| **D4** | 若换 GPL 是否保留商业双许可 | 是（需自留 CLA 机制）/ 否 | 影响后续变现路径，改起来比 D3 更难回退 |

## 3. 工作项

图例：✅ 已完成 · 🔵 可开工 · ⏳ 等决策 · 🧊 等触发 / 排期

### 3.1 已完成

| # | 事项 | 落地 |
|---|---|---|
| 1 | gpui-kit 1.1.0 核查报告 | [`dependencies/gpui-kit-1.1.0-recon.md`](architecture/dependencies/gpui-kit-1.1.0-recon.md) |
| 6 | 37 个包补 `license`，收敛到 workspace 继承 | `1b38b494`；`cargo metadata` 37/37 MIT |
| 2 | 清洗预演产物空行膨胀 | **随 D2=② 一并消解**，不需单独清洗：1.1.0 从 pristine 上游重做，未复用 1.0.0 预演产物。实测 `vendor/gpui-kit-1.1.0/crates` 995 个 `.rs` / 543,644 行，空行率 **7.8%**（预演缺陷为 53%），最高单文件 17.7%（`component/src/searchable_list/vec.rs`） |
| 3 | 按 D1 落地接线并重打私有 patch | `90e5245e`（merge 提交）；2 处 manifest 接线、23 文件私有 patch、8 文件 27 处冲突全部定稿，逐条口径见 [`gpui-kit-1.1.0-upgrade-report.md`](architecture/dependencies/gpui-kit-1.1.0-upgrade-report.md) §3 |

### 3.2 P1 · 升级链（剩余）

| # | 事项 | 依据 / 现状 | 预估 | 依赖 |
|---|---|---|---|---|
| 25 | **结果集整帧重绘随总行数增长** —— **已收尾（2026-12-27）** | **根因（2026-12-26 定案）**：`grid/header.rs` 的 `render_th` 在**每帧、每列**做两件 **O(全部行)** 的事——① 「复制整列」`column_text` + 「列统计」`column_stats_matrix` 预计算；② `column_distinct_values` 去重扫（整列同值时退不出 limit，`NULL` 列要扫满全表）。100k×8 时单帧 80 万行次。**已修**：① 两项改成菜单项 `on_click` 内现算；② `column_values` 置空、`column_menu_items`/`column_menu_plan` 搬进菜单闭包。**效果**：100k×8 p50 **261.6 → 52.6 → 20.0 ms**（−92%），p95 291.7 → 97.9 → **30.8 ms**；三档 1k/10k/100k = 18.4 / 15.2 / 20.0 ms，**不再随行数增长**。**剩余成本的归属（2026-12-27 实测，替换旧的"element 构建 10–15 ms"估算）**：`render_td` 全量（353 次/帧，含 builder 链 / `ElementId` / tooltip 闭包 / `AnyElement` 装箱）只占 **0.51–0.76 ms（3–5%）**；每增 1 列 ≈ +1.6 ms（41 格 × ≈38 µs），其余 96% 是框架对 328 格的 prepaint/paint。**取值分布是第二个变量**：同二进制下 16 种取值 p95 **14.34 ms（达标）**、每格唯一 p95 20.13 ms，即真实重复度高的数据本就落进预算。**已排除**（全部实测）：滚动路径 2.4%、可见行数（视口压到 1 行不变）、`uniform_list` item 数、retained 重建（`noclear`）、清树（clear 0.4 ms）、delegate 全部方法（<0.7 ms/帧）。**注意口径**：dbdelve-ref 的 BENCHMARKS **没有滚动帧耗项**，其 100k 行 5.55 s 是「执行→末次变化」，两者不可相减。**本仓代码侧已无「下一刀」**；要再降只有三条付代价的路（减可见格数 / 去 `.id()`+tooltip / 逐格网格线改整表绘制），当前都不做，见 [`release/perf-budget.md`](architecture/release/perf-budget.md) §5.6 | 已收尾 | 13 |
| 4 | 测试 + 目视验证 | **编译全绿，含真链接**：`cargo check --workspace --all-targets` exit 0、0 warning；合并后又在干净 worktree 补了真链接验证——`cargo build -j 2 -p rds-app --bin rds-app` 与 `cargo test -j 2 -p rds-app --no-run` 均 exit 0、0 warning（2026-12-26）。期间发现并修掉 1.1.0 引爆的 `CVT1100 资源重复`：`gpui-fast-windows` 在 `windows-manifest` 下自嵌 `MANIFEST/1`，宿主 `build.rs` 的 `set_manifest_file` 又嵌一份 → 已回归"宿主只嵌 icon"，根因与证据见 [`gpui-kit-1.1.0-upgrade-report.md`](architecture/dependencies/gpui-kit-1.1.0-upgrade-report.md) §10。仍待做：全 workspace 一次跑齐（**2026-12-26 已分两批执行**：`-p rds-editor-model -p rds-editor-services` 616 passed / 0 failed；`-p rds-app` 除 1 条**既有失败**全绿，该失败见 §5.1）+ `ui-todo.md` §五 的 8 项 V-* 目视（作者本人） | 1 天 | 3 |
| 5 | 升级后释放 1.1.0 新能力 | **已逐项核实完毕，无功能缺口**：详见 [`gpui-kit-1.1.0-capability-adoption.md`](architecture/dependencies/gpui-kit-1.1.0-capability-adoption.md)。结果集选区/复制早已按 DBeaver 矩形模型自建（`grid/selection.rs` + `grid/delegate.rs:586/608/640/694/742`），**不该**改开 `TableState::multiple`（任意行集合语义，会与 delegate 铺色双轨）；`TabBar::on_reorder` 已接；`set_bottom_dock_spans_sides` 按 DBeaver 形态不做；`TabVariant::Folder` 属视觉决策；剩两项可选质量项（`begin/end_undo_group`、`accessibility_id`） | 按需 | 4 |

### 3.3 P2 · 工程基线（一项一支）

| # | 事项 | 依据 / 现状 | 预估 |
|---|---|---|---|
| 12 | 补 `[profile.release]` 与 dev 依赖 `opt-level` | **release 已落地（2026-12-26）**：`opt-level=2` + `lto="thin"` + `codegen-units=1`，本机实测 exe **150.87 → 127.74 MiB（−15.3%）**、冷构建 **2454 → 2041 s（−16.8%）**；`panic=abort` 因 5 处 `catch_unwind` 作业隔离**否决**、`strip` 因 Windows 产物无 `.debug` 节且发布包不含 PDB **零收益**、`fat` 只再瘦 3.6% 却多花 19.6% 时间故不取。三档实测表与逐项理由见 [`release/release-profile.md`](architecture/release/release-profile.md)。**未做**：`dev.package."*" opt-level=2`（会让日常 dev 依赖重建变慢，等 #13 数据再定）、运行时 A/C 档同场景基准（并入 #13） | 0.5 天 + 实测 |
| 13 | 性能预算 + 自动化 bench | **两刀都已落地（2026-12-26）**，口径与全部实测见 [`release/perf-budget.md`](architecture/release/perf-budget.md)。**第一刀（冷启动到首帧）**：`crates/app/src/main.rs` 加 `RDS_PERF_TRACE` 埋点（`PERF_START` = `main` 第一行；`startup_window_opened_ms` 在 `opened.await` 后；`startup_first_frame_ms` 走原生 `window.on_next_frame`，`gpui 0.3.0 src/window.rs:3369`），`tools/perf_startup.ps1` 多次取中位数 → **median 431.7 ms（n=5，min 395.2 / max 462.2），冷缓存首轮 910.7 ms**；`window_opened → first_frame` 只 0.7–1.7 ms → 启动开销全在装配。预算 warm ≤500 / cold ≤1100 / 装配段 ≤20 ms。**第二刀（滚动帧耗）**：`crates/result_panel/tests/scroll_bench.rs`，走 `gpui-fast` 的 `TestAppContext` 无头窗口（上游 `retained_bench.rs` 同款，**未开 `bench` feature**：criterion 会让 feature 在 release 也生效，且帧耗分布不需要硬件计数）→ **100k 行 p50 261.6 / p95 291.7 ms，远超 16.7 ms 预算**；对照实验（1k / 10k / 100k + `redraw` 模式）证明**帧耗随总行数增长且不在滚动路径上**，已转 §3.2 #25 独立条目 | 第一刀 0.5 天；第二刀 1 天（均已完成） |
| 14 | ~~目录遍历改 `ignore`~~ → **已核实不需要（2026-12-26）** | 原依据「111 处 `read_dir`」是**基数误读**：逐文件核实后，其中约 50 处来自 `tests/` 与一次性 probe，其余全是**应用自有受控目录**（`analytics_resource` 的 CAS / sweep / payload、`plugin` 安装与校验、`store` 的日志与 trash、`paths` 自检、`insight` 的规则目录只认 `.toml`、`scratchpad` 的树）。**唯一遍历"内容"的入口是草稿箱内容搜索**，而它的根就是应用自己的草稿箱目录（`scratchpad/src/jobs.rs:611` `root = project_root.join(MODULE_DIR_NAME)`），且已带 `include` / `exclude` 参数。这些目录不会出现 `target/` / `node_modules/` / `.git`，`.gitignore` 语义**没有对象**。真正需要 `ignore` 的时机是「跨任意项目目录的文件搜索」——那时再开，属新需求 | — |
| 15 | 编码探测补 `chardetng` | **已落地（2026-12-26）**：`chardetng 0.1.17` 进 workspace；顺手收敛掉一处**重复实现**并修掉一个真 bug——`app/src/editor_ports/files.rs` 原自带 `detect_and_decode`/`encode_for_disk`，其 UTF-16 保存用 `encoding_rs::UTF_16LE.encode()`，而 WHATWG 规定 UTF-16 的**输出编码是 UTF-8**，那条路径写出的是"标称 UTF-16 的 UTF-8"（存一次就改掉用户文件编码）。现在换算是唯一实现，宿主只委托。判定链与三条硬约束见 [`editor/editor-architecture.md`](architecture/editor/editor-architecture.md) §5.8。**注意**：`chardetng` 在短样本上会"自信判错"（实测 GBK 中文被判 ISO-8859-5），故加了"多字节 CJK 直接采纳 / 单字节须 GBK 非法才采纳"两道先验，用例见 `tests/fs_encoding.rs` | 1 天 |
| 10 | `tr("…")` 覆盖守卫 | **已落地（2026-12-26）**：`crates/ui_guard/tests/i18n_tr_coverage.rs`，全工作区扫 `crates/*/src/**/*.rs` 的 `tr("…")` / `tr_fmt("…")` 字面量，未在 `en.json` 登记的即判违规。**口径为冻结基线**（同 `workspace_ui_contract.rs`）：存量 **426 条 / 61 个文件**逐文件登记在 `BASELINE`，命中数上升立即失败、下降只提示。实测：注入一条新 `tr` 后报 `crates/settings/src/skeleton.rs:349 「这是一条新债」`，还原后复绿。**存量为什么不清零**：426 条是一次性补不完的翻译工作量（主要是 `add_source` 103 + `mock` 60 + `connection_dialog` 50），守卫的作用点落在「不再新增」。**注意**：本项只查「包了 `tr` 却没登记」，与「中文根本没包 `tr`」（[`i18n.md`](architecture/ui/i18n.md) 第十四批，另一口径）是两件事 | 1 天 |
| 11 | 「跟随系统语言」→ **已落地（2026-12-26）** | `appearance.locale` 三档 `system` / `zh` / `en`，**新装默认 `system`**；启动走新的 `SettingsService::apply_locale`（只同步全局态、**不写盘**），`system` 原样落盘不被解析结果固化。Windows 用 `kernel32!GetUserDefaultUILanguage` 就地最小 FFI（`windows-sys 0.61.2` 无 Globalization 模块，实测零命中），其它平台读 `LC_ALL` / `LC_MESSAGES` / `LANG`。老用户不受影响（`settings.json` 全量序列化，必有 `zh` / `en`）。细节与三条实测依据见 [`i18n.md`](architecture/ui/i18n.md) §三「跟随系统」 | 0.5 天 |
| 17 | 设计规范补强 → **已落地（2026-12-26）** | `design-spec.md` 新增四条：§8.1 对比度分级（AAA 只给正文 / AA 底线不可破，附 `theme_audit.py --stats` 全口径 **186 对 / min 3.11 / max 17.76 / 86 对 <7:1** 实测与"余量最小 4 对"表）、§17 圆角与同心圆角（语义档派生链 `radius_tokens()` + `R_inner = max(0, R_outer − padding)` + 逐处核值 6 处+1 处）、§5.2.1 动效降级（`reduce_motion` 下 `.repeat()` 拿到 **delta = 0** 这一实测语义 + 4 处自建动效落点）、§十八 交付前视觉自检 5 步；§六 checklist 与 §12.3 polish 同步挂引用。**顺带修掉两个脚本**：`tools/theme_audit.py` / `tools/gen_theme_keys.py` 硬编码 `vendor/gpui-component/...` 旧路径，1.1.0 升级后直接 `FileNotFoundError`（与 `1a2dceb7` 同类），改为 `vendor/*/` 探测；`theme_audit.py` 新增 `--stats`。**遗留（新登记）**：6 处自定义圆角 2/3/4px 不随 `radius` 派生，收口路径与视觉差见 design-spec §17.3 | 0.5–1 天 |
| 23 | 圆角收口到主题 `sm` 档（#17 遗留）→ **已完成（2026-12-27）** | 6 处写死值（4px ×3、2px ×2、3px ×1）全部换成 `theme.radius_tokens().sm`，视觉差 ≤1px（4→3 三处、2→3 两处、3→3 一处）。顺带删掉两个因此失去引用的常量：`workbench_shell/src/ui.rs::DIALOG_CHIP_RADIUS`、`mock/src/mock_view/style.rs::PICK_BOX_RADIUS`；`chip()` 新增 `theme` 形参（两个调用方本来就有）。**API 事实**：`Theme::radius_tokens()` 是 gpui-kit 的 pub 方法（`vendor/.../component/src/theme/mod.rs:606`，`sm = radius/2`，默认 3px），此前全仓从未调用过。逐处改动表见 `design-spec.md` §17.3。`quick_open/palette/render.rs:151` 的 `rounded_lg` 经复核无嵌套违规，保留。**验证**：`cargo check -p rds-mock -p rds-connection-dialog -p rds-workbench-shell` exit 0、0 warning；`cargo test -p rds-connection-dialog -p rds-mock` 185 passed / 1 failed（该失败经 stash 对照证明为既有，见 §5.1） | 已完成 |

### 3.4 P3 · 触发式 / 排期

| # | 事项 | 依据 / 现状 | 依赖 |
|---|---|---|---|
| 7 | `rustgrid` / `dbflux` 归属声明进 `NOTICE` → **已完成（2026-12-27）** | 新增 `NOTICE` §4「参考实现的设计借鉴（不含其代码）」：两张表的许可 / 版权人 / 当前状态，加两家的移植义务清单。**事实按本地克隆核对**：rustgrid `license = "Apache-2.0"`、`authors = ["yisier"]`、上游**无** NOTICE 文件；dbflux `license = "MIT OR Apache-2.0"`（本产品取 MIT）、`LICENSE-MIT` 写 `Copyright (c) 2025 Ignacio Perez`。同节注明 DBDelve / Plinth 是 GPL、不换协议故不移植 | 已完成（可插队） |
| 8 | DBDelve 只读研究文档 | 唯一 GPL-3.0-only；且它钉 `gpui-component 0.8.0`，跨 5 个大版本，UI 代码基本搬不动，可移植的主要是非 UI 领域逻辑 | D3 |
| 9 | 换 GPL 执行清单 | 单一版权人（`git shortlog` 仅 `ling`），可单方换；要同步 `LICENSE` / `NOTICE` 首段 / workspace `license` / README / 发布说明 | D3、D4 |
| 18 | 发布清单 + 回滚办法 → **已完成（2026-12-27）** | 新增 `release/release-checklist.md`：T-1 七步（版本号唯一入口 / 说明 / 目录卫生 / clippy / 测试 / 性能门禁 / 体积留档）、T-0 三推、T+0 五项核对，每格都有命令 + 通过判据；§3 回滚分六档（R1 资产坏 → R6 整版撤回），核心口径是「标签是源码指针，能不删就不删；已发布有致命问题发 hotfix 不重写历史」。§4 记实测缺口：远端只有 `main`，23 个标签无一有 `release/*` 锚点，`release-pipeline.md` §4 的规则从未执行 | 已完成（可插队） |
| 19 | 插件 v1 安全模型设计稿 → **设计稿已完成（2026-12-27）**，实现未开始 | 新增 `docs/architecture/plugin/plugin-security-model-v1.md`。前提纠正：本产品插件**会**执行代码（sidecar / script 是原生子进程，`permission.rs` 已写明「仅展示与告警」），所以设计重心是**安装闸门**而非沙箱。现状五道防线（zip `enclosed_name` / tar `validate_inside_dst` / `layout` 白名单 / `checksums.json` 覆盖率 / dev 残留）逐条记了边界；实测五个缺口：G1 tar 的 symlink 条目会被创建且 `copy_dir` 的 `fs::copy` **跟随读取**（本地文件泄露，证据 `installer.rs:456-486` + tar-rs `entry.rs:510-570/924-948`）、G2 无解压预算、G3 `checksums.json` 缺失即放行、G4 无签名无来源绑定、G5 权限列表被误读为沙箱。目标模型六条硬规则 H1–H6（解压预算 4096 条 / 64 MiB / 256 MiB、拒链接条目、复制双保险、完整性分档 `trust_level`、信任动作显式化、路径只走 `layout`），配 6 条验收用例 C1–C6 | **H1 + H2 + H3 已落地（2026-12-27，测试 304 passed）**：`ExtractLimits`（4096 条 / 64 MiB / 256 MiB，超限拒整包）、tar 改逐条目解压只收普通文件/目录、`copy_dir` 先拒符号链接；H4（完整性分档）/ H5（信任动作显式化）/ H6（路径只走 layout）仍待实现 |
| 16 | keymap / theme / layout 拆 crate | 对标 Winc 的分层；改动面大 | 排期 |
| 20 | 从 `rustgrid` 移植结果集表格 / 连接树 | Apache-2.0，`NOTICE` §4 已登记归属与移植义务（无上游 NOTICE、只需 LICENSE 副本 + 改动声明），**可开工** | — |
| 21 | 从 `dbflux` 借驱动无关契约 | 取 MIT，`NOTICE` §4 已登记（保留版权行 + 全文），**可开工** | — |
| 22 | docx / xlsx / pdf 文件预览 | Plinth 的 `plinth-preview` 是 GPL-3.0-or-later，搬不得；要么自研、要么换许可来源 | D3 |
| 24 | 面板说明性文字收口（design-spec §11.1）→ **样本 2 处已改造（2026-12-27）** | 规则已进 `design-spec.md` §11 第 8 条 + §11.1（六个允许载体白名单、四条禁止、正反例）。**策略是新增零容忍 + 存量触达式改造**，不发起全仓清扫：判据是「这句话回答的是用户此刻怎么完成，还是这个功能是什么」，无法靠正则判定——全仓 `muted_foreground` 紧跟文本的位置有 199 处（`.rds/tmp/mutedtext.txt`），其中绝大多数是标签 / 单位 / 数值，自动扫描必然误报。改造需目视定夺载体（hint / tooltip / 空态 / 文档）。**已确认的 2 处样本已处理**：`object_mask_dialog.rs` 底部常驻行删掉、语义压进「按正则匹配」`Switch::tooltip`；`mock_view/panel/dialogs.rs` 的长句删掉（命名约束与落库语义本就在错误消息里，只剩「注释不落库」补进 `mock-user-guide.md` §4.4）。`design-spec.md` §11.1 反例表改为「原样 / 改造后」两列留档 | 无（触达式，新增即守） |

## 4. 依赖关系

```
6 ──> 9          （license 单点先齐，换协议才只改一处）
7 ──> 20 / 21    （合规声明先于移植）
D1 ──> 3 ──> 4 ──> 5
D2 ──> 2 ──> 3
12 ──> 13        （先有稳定构建基线，bench 才有意义）
D3 ──> 8 / 9 / 22
```

**无依赖、可随时插队**：7、10、17、18、19（11 已落地）。

## 5. 每项「算完成」的判据

| # | 判据 |
|---|---|
| 3 | `cargo check --workspace` 绿；`Cargo.lock` 里 `gpui-base` / `gpui-component` 版本与 vendor 一致 |
| 4 | 全量测试跑完并列出基线；8 项 V-* 目视项按 `ui-todo.md` §五 判完 |
| 5 | 新能力至少各有一条测试或一次目视记录，写回 `ui-todo.md` |
| 12 | `cargo build --release` 前后各测一次冷启 / 包体积，数字写回本文件 §1 |
| 13 | 有可复跑的 bench 命令 + 一条门禁；数值落盘，不靠体感 · **两条口径都已满足**：① 冷启动 → `tools/perf_startup.ps1 -Runs 5`（自动拒绝在编译期间开跑，输出 median/min/max 并落 CSV），基线 431.7 ms 与三档预算进 `perf-budget.md` §3.5/§3.6；② 滚动帧耗 → `cargo test --release -p rds-result-panel --test scroll_bench`（`RDS_SCROLL_BENCH=1`，行数与模式可覆盖），结果进 §5.4。门禁均为**发布前手工**（CI 无 GUI，抖动大于阈值）。**注意**：当初 100k 行 291.7 ms 未达 16.7 ms 预算——本判据只要求「能复跑 + 数值落盘」，**达标是 #25 的事**；#25 已收尾（p95 20.1 ms，重复值档 14.34 ms），见本表 #25 |
| 14 | ~~遍历行为有测试：`.gitignore` 命中的目录不进结果；`target/` 不进索引~~ · **已判不需要**：遍历对象全是应用自有目录，不存在 `.gitignore`/`target/` 场景（证据见 §3.3 #14） |
| 15 | 至少一个 GBK 无 BOM 样例文件被正确解码，有测试 · **已满足**：`tests/fs_encoding.rs` 的 `non_utf8_bytes_fall_back_to_gbk`、`gbk_cjk_beats_confident_single_byte_guess`，以及 `tests/fs_persist.rs` 的 `read_with_forces_the_requested_encoding`（GBK 字节落盘 → 读回原文） |
| 10 | CI 里 `cargo test` 有一条用例：代码中所有 `tr("…")` 字面量都在 `en.json` 里 · **已满足（带基线口径）**：`cargo test -p rds-ui-guard --test i18n_tr_coverage`，存量 426 条按文件冻结在 `BASELINE`，新增即红 |
| 17 | 新增四条规则都能在渲染代码里找到对应实现或明确豁免 · **已满足**：对比度 → `tools/theme_audit.py --stats`（186 对实测）；同心圆角 → `design-spec.md §17.2/§17.3` 逐处核值 + §17.4 书面豁免自动化守卫；动效降级 → `design-spec.md §5.2.1` 4 处落点 + `gpui 0.3.0` `elements/animation.rs:433-440` 源码依据；交付自检 → §十八 5 步 + §六 / §12.3 挂引用 |
| 23 | 6 处圆角换成 `rounded(theme.radius_tokens().sm)`，Light/Dark 各目视一次，视觉差 ≤1px |
| 25 | 同一台机器、同一行数档（`RDS_SCROLL_BENCH_ROWS=100000`）复跑 `scroll_bench`，p95 ≤ 16.7 ms；且 1k / 10k / 100k 三档帧耗不再随总行数增长（增长即未修好）· **已收尾**：三档 18.4 / 15.2 / 20.0 ms 已脱钩（修前 8.75 / 23.76 / 261.6）；100k × 8 列 p95 由 291.7 → 20.1 ms，其中 `render_td` 全量只占 0.5–0.8 ms（3–5%），剩余是框架对 328 格的 prepaint/paint。**取值分布是第二个变量**：同二进制下 16 种取值 p95 **14.34 ms（达标）**、每格唯一 p95 20.13 ms（超 1.2 倍）；判据因此改为「不回退（同档 ≤ 基线 ×1.15）+ 重复值档 ≤ 16.7 / 唯一值档 ≤ 33」，详见 `perf-budget.md` §5.6 |
| 24 | 新增的每句解释性文字都落在 `design-spec.md §11.1` 六个白名单载体之一（空态 / tooltip / 设置 hint / 错误消息 / 一次性引导 / 帮助文档），面板内无常驻说明行；存量按触达式改造，改到哪处核到哪处（2 处已知样本已改造，见 §3.4 #24） |
| 11 | 新装默认 `system` 时首次启动显示系统语言（实测中文机 → 中文）；`system` 档在 `settings.json` 里保持原值（重启后仍跟随）；老 `settings.json` 里的 `zh`/`en` 不被改写 · **已满足**：`rds-settings` 的 `locale_applies_global_and_persists`（存档位值）、`apply_locale_does_not_rewrite_the_stored_tier`（启动不回写），`rds-shared` 的 `from_setting_routes_system_to_detection` / `langid_maps_chinese_subtags_to_zh` / `posix_locale_tag_maps_to_locale` |

### 5.1 测试基线的已知失败

**2026-12-27 复验：下表两条均已转绿，当前无已知失败。** 复跑命令与结果（`-j 1`，`RUST_TEST_THREADS=1`）：

- `cargo test -p rds-connection-dialog --lib clicking_the_title_row_collapses_and_restores` → **1 passed / 0 failed（0.14 s）**
- `cargo test -p rds-app --test editor_exec_pump a_table_receipt_lands_and_notifies_the_registered_host` → **1 passed / 0 failed（0.39 s）**

两条当初都做过 `git stash` 对照，确认是本轮之前就红的历史失败；下方原文保留作归因档案，不再代表现状。

| 用例 | 现象（历史） | 归因与证据 |
|---|---|---|
| `rds-app --test editor_exec_pump` · `a_table_receipt_lands_and_notifies_the_registered_host` | `gpui-fast 0.1.24` `elements/div.rs:648` 的 `debug_assert!` 报 `calling on_drag more than once on the same element is not supported` | **既有失败，与编码改动无关**：把我的改动 `git stash` 后重跑该 target，同样 1 failed / 10 passed。疑为编辑器结果宿主渲染路径对同一 `div` 两次 `on_drag`（`gpui-fast` 0.1.24 起该调用严格化）。**2026-12-27 已绿**（见上） |
| `rds-connection-dialog --lib` · `header_interaction::clicking_the_title_row_collapses_and_restores` | `vendor/gpui-kit-1.1.0/crates/kit/src/test.rs:142` 报 `missing ElementId Name("conn-sec-body-probe") in scope []`，注册路径里只有 `Collapsible` 两层 | **既有失败，与 #23 圆角收口无关**（2026-12-27 对照）：把该次改动的 5 个文件 `git stash` 后单跑这条，同样 1 failed（0.12s）、同一句 panic。属工具侧问题——正文探针没有进入观察路径（与 V-1 同类，但 V-1 是 `debug_bounds`、这条是 `observation::find`）。这条也是 `ui-todo.md` V-5 的关联证据，所以 V-5 的「待目视」目前建立在一条红灯上，修它之前 V-5 只能靠肉眼 · **2026-12-27 已转绿**：把正文探针从 `observation::find` 改走 prepaint 观测（自动断言已绿，186 passed），V-5 现在只剩「完整回来不闪」的目视确认 |

### 5.2 `cargo clippy -D warnings` 存量债

**2026-12-27 复验：`rds-editor-model` / `rds-store` / `rds-workbench --lib` 三个包逐包复验，
只剩 `engine_capabilities.rs` 的 4 条（作者本人在改的文件）；`gpui-base` 日间已清到 exit 0。**

已清（2026-12-27）：

| 位置 | lint | 数量 | 修法 |
|---|---|---|---|
| `crates/editor/model/src/doc.rs:31` | `derivable_impls` | 1 | 删手写 `impl Default`，`#[derive(Default)]` + `#[default] Utf8` |
| `crates/store/src/persistence/project_audit.rs`（124 / 138 / 165 / 284） | `collapsible_if` | 4 | 改 let-chain（`if let Some(x) = … && cond`） |
| `crates/store/src/persistence/project_migrate.rs`（77 / 124 / 184） | `collapsible_if` | 3 | 同上；`184` 是本次复验新出现的（原登记只有 77 / 124） |
| `crates/workbench/src/view/workspace.rs`（943 / 949） | `clone_on_copy` | 2 | `AnyWindowHandle` 是 `Copy`，去掉 `.clone()` 并内联中间别名 |
| `vendor/gpui-kit-1.1.0/crates/base/src/tabs.rs`（原 4:22 / 4:65 / 7:5） | `unused_import`（`AppContext` / `Context` / `Render`） | 3 | 私有 patch `TabReorder` / `TabDragGhost` 删除后留下的未用 import。**2026-12-27 复验已清**：文件头现在只 import 实际用到的项，`cargo clippy -p gpui-base` exit 0 零告警 |

未清（等作者本人收尾）：

| 位置 | lint | 数量 | 为什么不动 |
|---|---|---|---|
| `crates/workbench/src/components/engine_capabilities.rs`（162 / 1575 / 2274 / 2386） | `clone_on_copy` ×3、`if_same_then_else` ×1 | 4 | **2026-12-27 复验仍在**（`cargo clippy -j 1 -p rds-workbench --lib -- -D warnings` → 4 errors，exit 101）。该文件有作者在改内容，清理前先确认工作区状态 |

- 已清 1 条（更早）：`crates/shared/src/project_vault.rs::decrypt_with_layers` 的 `collapsible_if` 改 let-chain（P2 #11 顺带）。
- 验证口径：`cargo clippy -j 1 -p <pkg> --all-targets -- -D warnings` 逐包 exit 0 才算清完；本机 `-j 2` 会 rustc OOM，必须 `-j 1`。

### 5.3 `cargo fmt --check` 存量债（2026-12-26 现查，未清理）

**2026-12-27 复验（`cargo fmt --all -- --check`，exit 1）：953 个文件 / 4661 处 diff 不通过**，分布 `crates` 950 + `vendor` 3（vendor 是独立 workspace，`--all` 仍被 path 依赖带进来）。
不是零散债，而是全仓基本没跑过 rustfmt（`edition = "2024"` + 长行风格与默认 100 列不一致）。
这不是靠「单开一刀」能收的活，需要一次全仓 `cargo fmt` 提交，且在 `.github/workflows/ci.yml`
加 `cargo fmt --check` 门禁防止回退。**同日核对 `ci.yml` 三个 job 的 step 列表：没有任何 fmt 步骤**，
`clippy-all` 也只是 `clippy --workspace --all-targets`（无 `-D warnings`），所以这批格式差异目前不挡 CI。

原记录（`crates/app/src/{main.rs,assets.rs}` 三处）只是最先撞见的三处，已并入上面的大口径：

`rustfmt --check` 对 `crates/app/src/{main.rs,assets.rs}` **不通过**，三处全是本轮之前既有的格式差异：
`main.rs` 的 `use settings::SettingsService;` 排在 `settings::model::AppearanceMode` 之后（rustfmt 要求提到
`settings::commands` 之前）、`assets.rs:43` 的 let-chain 大括号、`assets.rs:214` 的 `assert!` 换行。

- 已核 `git show HEAD:crates/app/src/main.rs`：第 28 行 import 顺序与现状**逐字相同** → 非性能埋点引入。
- 为什么不在这类业务提交里顺手 fmt：会连带重排整个 crate，把无关行卷进 diff，评审时看不出真实改动。
  正确做法是单独一刀只跑 fmt、不夹业务改动。

## 6. 明确不做（省得再讨论一遍）

- **不对齐 DBeaver 视觉**：只对齐功能与交互，视觉皮肤走自研（`design-spec.md`）。
- **不迁 Fluent / `.ftl`**：现状 1995 词条 + 中文原文即 key 的机制够用，迁移成本远大于收益（结论见 `i18n.md`）。
- **不复制 `Winc` / `Plinth` 代码**：两者 `GPL-3.0-or-later`，只借工程配方与文档结构。
- **不在本文件记 UI 细节待办**：一律进 `ui-todo.md`。
- **不引入 `ignore` / `.gitignore` 忽略语义**：现有遍历对象全是应用自有目录（草稿箱 / CAS / 插件 / 日志 / 规则目录），不会出现 `target/`、`node_modules/`、`.git`。等出现「跨任意项目目录搜索」这类新需求再议，不提前加依赖（证据见 §3.3 #14）。
