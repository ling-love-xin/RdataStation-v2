# 审计清单：已覆盖 / 仍空白（2026-12-01）

> 定位：本文是**审计计划与索引**，不是结论。已完成的审计列在 §1，未做的按 §2 分四类给出优先级与证据。
> 口径：所有数字来自仓库实测（`.rds/tmp/audit_coverage_probe.json`，脚本 `audit_coverage_probe.py`），
> 统计范围限定 `crates/`，已排除 `tests/`、`examples/`、`benches/` 及 `.delta/worktrees` 副本。
> 基线规模：**31 个 crate / 1127 个非测试 `.rs` / 476,322 行 / 237 个测试文件 / 1034 个测试函数 / 1209 个 lock 包**。

---

## 1. 已覆盖（不要重复审）

| 审计 | 文档 | 关键结论 |
|---|---|---|
| 依赖版本与升级可行性（gpui-kit 0.10→0.12） | `docs/architecture/dependencies/core-packages-2026-12-01-upgrade-assessment.md` | **结论已被后续事实推翻（2026-12-13 注记）**：当时判"`gpui-fast` 被 `gpui-pre =0.3.12` 锁死，只能整代升；收益小、代价是 16 个源文件私有 patch 重打"。实际 0.12.0（2026-12-06）与 0.13.0（2026-12-13）两次升级均已落地，patch 面反而从 27 处收敛到 23 处；现行结论看 `gpui-kit-0.13.0-upgrade-report.md` §7 |
| 组件能力释放度（逐组件） | `docs/architecture/ui/gpui-kit-0.10-component-capability-matrix.md` | 70 模块四类性质；✅8 / 🟡18 / ⚪18 / 🔵1 / 🧱1 / ⛔24 |
| 稳定性归因（闪退 + 卡顿） | `docs/architecture/ui/stability-and-capability-release-triage.md` | 45 条 panic 归 7 类；卡顿=UI 线程 `block_on` + 每操作新建 runtime（notify 过宽一项已作废） |
| **A2 运行时生命周期** | `docs/architecture/audits/a2-a3-blocking-and-runtime-audit.md` §2 | 非测试/非 examples 实测 **28 处**；2 处进程单例、1 处书面论证的短命 runtime、1 处内核线程 1:1（合理），其余 24 处按操作新建；仓库已有 3 个正确样板但未共用 |
| **A3 点击路径阻塞** | 同上 §3–§4 | 5 类阻塞点；最重是 source picker 展开节点＝**每 schema 一套 runtime + 一次网络往返，全在 UI 线程**；`plugin_tab` 10 处 `cx.spawn` 内 `block_on` 且注释把 foreground 误写成 background；渲染期 notify/refresh 实测 **0 处** |
| SQL 高亮接缝 | 同上评估文档 §5.12 | 3990 行 highlighter 因 feature 未开从不编译；缺的是接线不是补丁 |
| 发布流程 | `.github/workflows/release.yml` | tag↔版本号对账 + 发布说明存在性 + ui-guard 均已设门禁 |

## 2. 仍空白的审计（按优先级）

优先级判据：**P0 = 阻断发布或影响每天开发；P1 = 影响质量趋势；P2 = 长尾一致性**。

### A 稳定性与性能

| # | 审计项 | 现状证据 | 不做的后果 | 产出 | 规模 | 优先级 |
|---|---|---|---|---|---|---|
| A1 | ~~panic 可达性审计（只审可达路径，不全量清 unwrap）~~ | **✅ 已完成** → `a1-panic-reachability.md`。口径重测（1094 个非测试文件）：`unwrap` **1236**、`expect` **2184**、`panic!` **150**、`unreachable!` **22**，panic 能力合计 **3592**；**57% 在后端层**（store 705 / engine 546 / plugin 453 / insight 257），UI 层合计不足 300 | — | — | — |
| A2 | ~~Tokio 运行时生命周期审计~~ | **✅ 已完成** → `a2-a3-blocking-and-runtime-audit.md` | — | — | — |
| A3 | ~~渲染与通知审计~~ | **✅ 已完成**（同上）；渲染期 notify 实测 0 处，"notify 过宽"假设被推翻 | — | — | — |
| A4 | **性能基线审计** | `benches/` **0 个文件** | 没有基线，"卡顿有没有变好"只能靠感觉；A2/A3 已定位的 5 类阻塞点改完无法验证收益 | 4 个关键场景的基线数字：冷启动、打开 100 万行结果集、滚动帧率、空闲内存 | **1.5–2 人日**（写 bench + 跑一次基线） | **P0**（改造前的前置，建议先做） |
| A5 | **资源泄漏审计** | 临时文件、连接池、runtime、`.rds/tmp`、日志目录：`panic-*.log` 已累积 45 个无清理策略 | 长期运行后句柄/磁盘增长；beta 用户侧表现为"越用越慢" | 句柄/临时文件/日志增长的生命周期表 + 上限策略 | **1 人日** | P1 |
| A6 | **崩溃可观测性审计** | 有 panic hook 写 `.rds/logs/panic-*.log`（45 条）；无版本聚合、无符号化、无上报 | 45 条日志靠人工读；用户报"闪退"时拿不到对应栈 | 崩溃标识（版本+commit+场景）+ 本地聚合脚本 + 上报方案（可选） | **1–1.5 人日** | P1 |

### B 数据与安全

| # | 审计项 | 现状证据 | 不做的后果 | 产出 | 规模 | 优先级 |
|---|---|---|---|---|---|---|
| B1 | **凭据与密钥管理审计** | 依赖已含 `argon2 0.6.0`（KEK 派生）、`aes-gcm 0.11.1`、Windows DPAPI 直调 crypt32；主密码三档设计（原型 ⑦） | 凭据体系是产品命门：派生参数、内存明文、日志泄露、导出/备份任一环出错都是数据事故 | KEK 生命周期图 + 明文驻留点清单 + 日志脱敏核查 | **2 人日** | **P0**（发布前） |
| B2 | **迁移与 schema 演进审计** | 双库存放：`crates/engine/migrations`（全局库）+ `crates/store/migrations`（分析库） | 双库版本不同步 → 升级后旧数据打不开；无回滚路径则只能让用户删库 | 迁移序列图 + 向前兼容矩阵 + 失败恢复步骤 | **1.5 人日** | P1 |
| B3 | **注入与路径安全审计** | 连接串拼装、文件/证书路径、插件目录、SQL 执行边界 | SQL 是产品本体，但连接串/路径/插件路径是真正的注入面 | 危险输入清单（连接串 / 路径 / 插件 / 导出） | **1–1.5 人日** | P1 |
| B4 | **依赖供应链审计** | 1209 个 lock 包；**无 `deny.toml`、无 `cargo-audit` 配置** | 漏洞与许可证问题在发布后才暴露；重复版本拖慢编译 | `deny.toml`（licenses/bans/sources）+ 一次 audit 报告 + 重复版本清单 | **1 人日** | P1 |

### C 工程质量门禁

| # | 审计项 | 现状证据 | 不做的后果 | 产出 | 规模 | 优先级 |
|---|---|---|---|---|---|---|
| C1 | **测试策略审计** | CI 只跑 `clippy-all` + `cargo test -p rds-ui-guard`；`test-all`（2000+ 项）只在本机；覆盖率空白 | 合并前绿、合并后坏；改动没人拦 | 测试分层表（哪些进 CI、哪些留本机）+ 关键模块覆盖率快照 | **1.5–2 人日** | P1 |
| C2 | **Lint/格式化门禁审计** | 无 `rustfmt.toml`；CI 明确跳过 `fmt --check`（存量漂移）；clippy **不带** `-D warnings`（注释写明"存量告警未清零"） | 代码风格与告警债只增不减；review 成本转移给人 | 存量告警数 + 清零路径（分批 `-D` 的批次计划） | **1 人日**（先测存量告警数） | P1 |
| C3 | **文档漂移审计** | `docs/**/*.md` **258 篇**；已实证两处漂移：根 `Cargo.toml` **第 307 行**注释仍写 "vendor 一份 gpui-component **0.8.0**"（同类还见 116/312/316 行）；`AGENTS.md` 与 SKILL 里的 0.7.1 实测标注未随 0.10 更新 | 文档比代码旧，后续 AI/人按错文档改代码（本会话已踩过） | 漂移清单（文件:行 + 正确事实 + 责任文档） | **2 人日**（258 篇抽样，重点 dependencies/ui/plugin） | P2 |

### D 产品一致性

| # | 审计项 | 现状证据 | 不做的后果 | 产出 | 规模 | 优先级 |
|---|---|---|---|---|---|---|
| D1 | **i18n 审计** | 机制已存在：`crates/shared/src/i18n.rs:110` `tr("中文原文")`，EN 表从 `locales/en.json` 惰性加载（注释记 1661 条键值），`zh.json` 作完整性基线；全仓 `tr(` 调用 **1498** 处，仓库内 **0 个** `.ftl`/`.po`（翻译全靠这两份 JSON） | 键是中文原文，**未登记项静默回退中文**——漏翻不会报错，只会在英文模式下露出中文；硬编码中文（没走 `tr`）同理没人发现 | ①`tr()` 字面量 ∉ `en.json` 的清单 ②未被 `tr` 包裹的中文字面量位置表 ③`tr_dyn` 使用面核对 | 1.5 人日 | P2 |
| D2 | **无障碍与键盘路径审计** | `rds-ui-guard` 有 UI 契约测试；但 22 条 a11y 重复 id 崩溃说明 id 唯一性未被契约覆盖 | 读屏/键盘用户走不通；release 下静默丢节点，问题不暴露只是没被发现 | id 唯一性规则 + 焦点顺序表 + 全键盘可达路径清单 | 1.5–2 人日 | P1 |
| D3 | **发布产物审计** | `release.yml` 已有 tag/版本对账、说明存在性、ui-guard；Windows/Linux matrix 构建 | 安装、升级、卸载、签名、增量更新任一环缺失都会变成发布事故 | 产物清单（安装器/签名/自动更新/卸载残留）+ 缺口表 | 1 人日 | P2 |

---

## 3. 明确不审（避免无效工作）

| 事项 | 理由 |
|---|---|
| 逐行清 `unwrap` / `expect`（3592 处 panic 能力调用） | 收益低、回归风险高；A1 已核实：其中 57% 在异步作业层，panic 后果是作业终止而非进程退出；只修 A1 定性的 P0 三处 + 加门禁 |
| vendor 内部实现审计（`vendor/gpui-base`、`vendor/gpui-component` 本体） | 以 **0.13.0** 发布包为权威；只审**我们的私有 patch**（现行清单见 `gpui-kit-0.13.0-upgrade-report.md` §4.1，23 个文件） |
| 与 DBeaver 的**视觉**对齐审计 | 已定口径（用户 2026-12-01 再次确认）：**视觉皮肤走 RdataStation 自研方案，永久退出审计范围**；功能覆盖与交互语义的对齐仍属审计范围（见 D2/E 类） |
| 微性能优化（如 px 计算、字符串分配） | 没有 A4 基线之前做微优化等于猜 |
| ~~升级到 gpui-kit 0.12（原判"不做"）~~ | **已被推翻并废止**：0.12.0（2026-12-06）、0.13.0（2026-12-13）两次升级均已落地、全量测试绿（324 块 / 6528 passed / 0 failed）；后续版本按同一流程逐代评估，不再预设"不做"。现行结论见 `docs/architecture/dependencies/gpui-kit-0.13.0-upgrade-report.md` §7 |

## 4. 执行纪律（沿用既有约定）

1. 每项审计独立成文，落 `docs/architecture/` 对应主题目录；原始数据/脚本落 `.rds/tmp/`，不入库。
2. 结论只用实测证据，数字注明口径与统计范围（本文件即按此写）。
3. 审计**不改代码**；需要改的，登记进 `stability-and-capability-release-triage.md` 的 P0–P2 与评估文档 §5.9 台账，等拍板。
4. 顺序建议：A4（基线）→ A2/A3 已定位的 5 类阻塞点改造 → B1（凭据）→ C1/D2（门禁）→ 其余。
   先有基线，后面所有"改好了"才有对照。（A1/A2/A3 已完成审计，只剩按建议改造。）

## 5. 本轮统计修正记录（留痕，避免下次重犯）

| 初判 | 实测 | 原因 |
|---|---|---|
| 仓库内 `.ftl`/`.po` 仅 2 个（i18n 无资源） | **全仓 0 个**，翻译走 `locales/zh.json` + `locales/en.json`（`i18n.rs:88/96`），机制健全 | 探测脚本把 `.json` 也计入 locale 文件，口径混淆 |
| PowerShell 统计出 6221 个 `.ftl`/`.po` | 同样为 0 | `Get-ChildItem -LiteralPath` 配 `-Include` 在非通配路径下会忽略扩展名过滤，返回全部文件；应改用 `Where-Object { $_.Extension -in ... }` |
| 过时注释在 `Cargo.toml:294` | 在 **307 行**（另有 116/312/316） | 上次按"profile 段后第 13 行"推算，未回查行号 |
| 怀疑 `.delta/worktrees` 副本污染 LOC 统计 | 未污染：统计只走 `crates/`，副本在 `.delta/` 下 | 先入为主，实际范围本就隔离 |
| A1 探针把 panic 能力算成 208 / 138 处 | 真实 **3592**（unwrap 1236 + expect 2184 + panic! 150 + unreachable! 22） | 「`#[cfg(test)]` 标记行 → 下一个同缩进 `}`」在 `#[cfg(test)] use ...;`（无花括号）时一路扫到文件末尾，误删 3415 处 / 74736 行；换成「`#[test]`↔fn」配对又错配，最终放弃自动分类、改计数 + 人读样本（详见 `a1-panic-reachability.md` §0） |

## 6. 2026-12-03：`stash@{0}` 打捞结论（13 文件 WIP 的处置依据）

`stash@{0}`（`On feat/connection-dialog-polish: hold: connection-dialog/ui-audit WIP before persistence fixes`）是 2026-12-01 UI 审计那一批的暂存。逐文件把 stash 树与 `HEAD` 对差（`git diff stash@{0} HEAD -- <13 路径>`）后，只有四处仍在主分支缺失，其余全是"主分支已更新到更新版本"（`design-spec.md` / `ui-design-spec.md` / `layout-design.md` / `vscode-ui-design-system.md` 的 320/352、44px 口径已在 2026-12-01 校正，stash 里是更旧的 288/36）。

| 缺失项 | 判定 | 处置 |
|---|---|---|
| `result_panel/grid/cell.rs` 行号槽文字色：铺表头底时取 `table.head.foreground`，不取 `muted` | **主分支仍有该缺陷**（`cell.rs:354` 恒 `muted`）。实测 `#8A8A8A` on `#394248` = **2.97**（<3.0，连非文本线都不到）；换 `#B0B0B0` = **4.73**（≥4.5）。亮色侧 `#6E6E6E` on `#F8F8F8` = 4.80 本就达标，改动对亮色无回退 | 已落地 |
| `ci.yml` / `release.yml` 的主题审计步骤 | 脚本实体：`tools/theme_audit.py`（13,894 B）、`tools/audit_theme_packs.py`（12,494 B）**在库**且本地 `--strict` 均 exit 0；`tools/contrast_matrix.py` 与基线 JSON **全盘不存在**（`D:\RdataStation` 递归搜 0 命中，原在已删除的 `wt-tb2` 工作树里） | 只补**能跑**的两条（theme_audit / audit_theme_packs）；≤4 条里的 `contrast_matrix` 两条不补——补上即 CI 必红 |
| `dock.rs` 注释 `18rem/288px` | 与常量不符：`workbench_shell/src/ui.rs:78` `LEFT_DOCK_WIDTH = 20.0`（2026-11-24 由 18 调大） | 已改 20rem/320px |
| `.agents/skills/rds-layout/SKILL.md` 的 `288px/36px` | 同上不符（`TITLE_BAR_HEIGHT = 2.75` = 44px） | 已改 320/352 与 44px |

**没打捞的**：`network_tab.rs` 的 `.bg(theme.colors.background)`（为把强调色标题从 `group_box` 明色 4.33 抬到 ≥4.5）。它依赖 `contrast_matrix.py` 的口径复核，而该工具已丢失；且 2026-11-17 的网络 Tab 已重画过版式，旧叠色前提未必成立——**先不搬**，等重新建矩阵工具时一并判。

**结论**：stash 的实质内容只剩上述四项，已全部处置（两项落地、一项不搬并留证、一项判为不可补），可以 drop，不丢内容。

## 7. 教训（同批沉淀）

- 暂存里"依赖一个未入库脚本"的 CI 改动是**半个改动**：脚本不入库，restore 之后 CI 直接红。以后这类审计脚本必须与 workflow 改动同一个提交落地。
- 文档里的像素数与 `ui.rs` 常量会分叉（本次 288/320、36/44 各错一处，且错误方向相反）。改常量时同批改注释与 SKILL，别留"以后再对"。
