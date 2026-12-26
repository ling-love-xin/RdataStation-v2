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
| 取样点 | 下列数字的取样 commit：`20b9429c`（本索引建立时，`main` 的代码 HEAD） | `git log` |
| 工作区包数 | **37**（`crates/*` 33 + `crates/editor/*` 4） | `cargo metadata --no-deps` |
| 锁定包数 | **1206** | `Cargo.lock` 中 `name =` 计数 |
| 包 license | **37/37 = MIT**，口径单点在 `[workspace.package]` | 同上 |
| vendor 版本 | `gpui-base` / `gpui-component` = **0.13.0** | `vendor/*/Cargo.toml` |
| i18n 词表 | zh **1981** / en **1981**，键集合差集 0 | `crates/shared/locales/*.json` |
| 上游 1.1.0 | GitHub `v1.1.0` 已在；crates.io 仅 `gpui-base` / `gpui-component` 发到 1.1.0 | recon §2 |
| 目录遍历 | `read_dir` **111 处 / 57 文件**，无 `walkdir`、无 `ignore` | `rg` |
| 编码 | `encoding_rs` 已接（`editor/services/src/fs/encoding.rs`），无 `chardetng` | 同上 |
| 构建 profile | 有 `[profile.dev]`（`debug = "line-tables-only"`）与 `dev.package."*"`（`debug = false`）；**无 `[profile.release]`** | 根 `Cargo.toml` §391 |

## 2. 需要拍板的决策

| 编号 | 决策 | 选项 | 不定的后果 |
|---|---|---|---|
| **D1** | gpui-kit 1.1.0 走哪条接线 | ①等 crates.io 补发 `gpui-kit` / `gpui-kit-assets` / `gpui-component-macros`，维持 `[patch.crates-io]` ②整仓 path vendor GitHub `v1.1.0`（探针已验证解析 731 包） | 卡住 2→3→4→5 整条链 |
| **D2** | 1.0.0 预演产物怎么处置 | ①清洗后复用 ②废弃，1.1.0 新基线重做 patch 移植 | 预演分支存在「每行后多一空行」缺陷，17 文件 / 约 26,085 行虚增，不清洗不能合 |
| **D3** | 是否换 `GPL-3.0-only` | 取决于要从 DBDelve 搬哪个**具体模块**（`rustgrid` 是 Apache-2.0、`dbflux` 是 MIT/Apache-2.0，都不需要换） | 卡住 8、9、20、21、22 |
| **D4** | 若换 GPL 是否保留商业双许可 | 是（需自留 CLA 机制）/ 否 | 影响后续变现路径，改起来比 D3 更难回退 |

## 3. 工作项

图例：✅ 已完成 · 🔵 可开工 · ⏳ 等决策 · 🧊 等触发 / 排期

### 3.1 已完成

| # | 事项 | 落地 |
|---|---|---|
| 1 | gpui-kit 1.1.0 核查报告 | [`dependencies/gpui-kit-1.1.0-recon.md`](architecture/dependencies/gpui-kit-1.1.0-recon.md) |
| 6 | 37 个包补 `license`，收敛到 workspace 继承 | `1b38b494`；`cargo metadata` 37/37 MIT |

### 3.2 P1 · 升级链（分支 `upgrade/gpui-kit-1.1.0`）

| # | 事项 | 依据 / 现状 | 预估 | 依赖 |
|---|---|---|---|---|
| 2 | 清洗预演产物空行膨胀 | 17 文件、空行率 53% vs 6% | 0.5 天 | D2 |
| 3 | 按 D1 落地接线并重打 6 处冲突 | 实测冲突仅 4 文件 6 处：`input/base/element.rs`、`notification.rs`、`tab/tab.rs`、`table/state.rs`，其余 16 个带 patch 文件 0 冲突 | 1–2 天 | D1、2 |
| 4 | 编译 + 测试 + 目视验证 | 3 个 dock 文件 patch 未移植、测试本体未跑 | 1–2 天 | 3 |
| 5 | 升级后释放 1.1.0 新能力 | `TableState::multiple` / `selected_rows`、`gpui_base::selection`、`TabVariant` 六态、`set_bottom_dock_spans_sides`、`accessibility_id`、`begin/end_undo_group`、`TabBar::on_reorder` | 按需 | 4 |

### 3.3 P2 · 工程基线（一项一支）

| # | 事项 | 依据 / 现状 | 预估 |
|---|---|---|---|
| 12 | 补 `[profile.release]` 与 dev 依赖 `opt-level` | 现状只有 dev 两项；release 仍是默认（`opt-level=3`、`lto=false`、`codegen-units=16`）。对标 Winc 的 `opt-level=2 + lto=fat + codegen-units=1 + panic=abort` 与 `dev.package."*" opt-level=2` | 0.5 天 + 实测 |
| 13 | 性能预算 + 自动化 bench | 卡顿根因**已审过**（[`stability-and-capability-release-triage.md`](architecture/ui/stability-and-capability-release-triage.md)：UI 线程 `block_on`、每操作新建 runtime）。本项只把已定位项变成可回归基线，不重新归因 | 2–3 天 |
| 14 | 目录遍历改 `ignore` | 现状 `read_dir` 111 处 / 57 文件，无 `ignore` 依赖；`content_search`、`insight` 索引、`analytics_resource` 清扫都在自己写递归 | 0.5–1 天 |
| 15 | 编码探测补 `chardetng` | `encoding_rs` 已接，但无自动猜测；非 UTF-8 且无 BOM 的文件走不到正确解码 | 1 天 |
| 10 | `tr("…")` 覆盖守卫 | **已在 [`i18n.md`](architecture/ui/i18n.md) 登记为「第十四批（待做）：合流后 main 新代码的覆盖」**，缺口数字见该文 §4。本文不复制；要做的只是把它自动化成 CI 守卫 | 1 天 |
| 11 | 「跟随系统语言」 | **已在 [`i18n.md`](architecture/ui/i18n.md) §6 登记（两套系统都不检测 OS 语言，首启一律中文）** | 0.5 天 |
| 17 | 设计规范补强 | `design-spec.md` 已有 16 章（含 WCAG AA 对比度、动效、图标档位、审计清单），**比预估小得多**。只补对标 Plinth 后仍缺的四项：对比度分级（正文 AAA / 次要 AA 的判定线）、同心圆角 `R_outer = R_inner + pad`、动效降级（`reduce_motion` 等价物）、交付前视觉自检流程 | 0.5–1 天 |

### 3.4 P3 · 触发式 / 排期

| # | 事项 | 依据 / 现状 | 依赖 |
|---|---|---|---|
| 7 | `rustgrid` / `dbflux` 归属声明进 `NOTICE` | Apache-2.0 要求保留 NOTICE 与修改说明；`dbflux` 可二选一 | 无（可插队） |
| 8 | DBDelve 只读研究文档 | 唯一 GPL-3.0-only；且它钉 `gpui-component 0.8.0`，跨 5 个大版本，UI 代码基本搬不动，可移植的主要是非 UI 领域逻辑 | D3 |
| 9 | 换 GPL 执行清单 | 单一版权人（`git shortlog` 仅 `ling`），可单方换；要同步 `LICENSE` / `NOTICE` 首段 / workspace `license` / README / 发布说明 | D3、D4 |
| 18 | 发布清单 + 回滚办法 | 对标 Plinth `release/CHECKLIST.md` 五步 + 故障对照表；现有 `release/release-pipeline.md` 只覆盖流水线 | 无（可插队） |
| 19 | 插件 v1 安全模型设计稿 | 声明式资源包 + 体积 / 条目上限 + 自带 SHA-256 + 路径穿越防护 + 不执行代码；对照 Plinth `plinth-ext` 的校验层 | 无（可插队） |
| 16 | keymap / theme / layout 拆 crate | 对标 Winc 的分层；改动面大 | 排期 |
| 20 | 从 `rustgrid` 移植结果集表格 / 连接树 | Apache-2.0，合规后可移植 | 7 |
| 21 | 从 `dbflux` 借驱动无关契约 | MIT / Apache-2.0 | 7 |
| 22 | docx / xlsx / pdf 文件预览 | Plinth 的 `plinth-preview` 是 GPL-3.0-or-later，搬不得；要么自研、要么换许可来源 | D3 |

## 4. 依赖关系

```
6 ──> 9          （license 单点先齐，换协议才只改一处）
7 ──> 20 / 21    （合规声明先于移植）
D1 ──> 3 ──> 4 ──> 5
D2 ──> 2 ──> 3
12 ──> 13        （先有稳定构建基线，bench 才有意义）
D3 ──> 8 / 9 / 22
```

**无依赖、可随时插队**：7、10、11、14、15、17、18、19。

## 5. 每项「算完成」的判据

| # | 判据 |
|---|---|
| 3 | `cargo check --workspace` 绿；`Cargo.lock` 里 `gpui-base` / `gpui-component` 版本与 vendor 一致 |
| 4 | 全量测试跑完并列出基线；8 项 V-* 目视项按 `ui-todo.md` §五 判完 |
| 5 | 新能力至少各有一条测试或一次目视记录，写回 `ui-todo.md` |
| 12 | `cargo build --release` 前后各测一次冷启 / 包体积，数字写回本文件 §1 |
| 13 | 有可复跑的 bench 命令 + 一条 CI/脚本门禁；数值落盘，不靠体感 |
| 14 | 遍历行为有测试：`.gitignore` 命中的目录不进结果；`target/` 不进索引 |
| 15 | 至少一个 GBK 无 BOM 样例文件被正确解码，有测试 |
| 10 | CI 里 `cargo test` 有一条用例：代码中所有 `tr("…")` 字面量都在 `en.json` 里 |
| 17 | 新增四条规则都能在渲染代码里找到对应实现或明确豁免 |

## 6. 明确不做（省得再讨论一遍）

- **不对齐 DBeaver 视觉**：只对齐功能与交互，视觉皮肤走自研（`design-spec.md`）。
- **不迁 Fluent / `.ftl`**：现状 1981 词条 + 中文原文即 key 的机制够用，迁移成本远大于收益（结论见 `i18n.md`）。
- **不复制 `Winc` / `Plinth` 代码**：两者 `GPL-3.0-or-later`，只借工程配方与文档结构。
- **不在本文件记 UI 细节待办**：一律进 `ui-todo.md`。
