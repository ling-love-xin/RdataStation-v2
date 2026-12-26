# 发布清单与回滚办法

> 状态：**新增（2026-12-27）** · 关联：[`release-pipeline.md`](release-pipeline.md)（流水线怎么转）、
> [`release-profile.md`](release-profile.md)（`[profile.release]` 配方与实测）、
> `docs/release/README.md`（发布说明的写作口径）
>
> 分工：`release-pipeline.md` 讲**机器**做什么（标签 → 四平台矩阵 → Assets），本文讲**人**按什么顺序做、
> 每步怎么判过、错了怎么退。两者冲突时以 `release.yml` 的实际行为为准。

## 1. 一句话

发布是**一次不可撤销的公开动作**，所以清单的每一格都要有「命令 + 通过判据 + 失败怎么办」；
`release-pipeline.md` 的 §7 是**构建期**故障对照，本文 §3 是**发布之后**的退路。

## 2. 发布清单

### T-1：定版本、写说明、过门禁

| # | 动作 | 命令 | 通过判据 |
| --- | --- | --- | --- |
| 1 | 改**唯一**版本入口 | 根 `Cargo.toml` 的 `[workspace.package] version` | 全仓不再有第二处版本号（各 crate 用 `version.workspace = true`） |
| 2 | 写发布说明 | 草稿 `pwsh tools/release-notes.ps1 -From <上一标签> -Head HEAD`，成稿 `docs/release/notes/<标签名>.md` | 正文是**用户视角**的句子，不是提交标题罗列（口径见 `docs/release/README.md`）；文件名与标签逐字一致 |
| 3 | 目录卫生 | `bash tools/hygiene-check.sh` | 三处（根 / `.rds` 顶层 / `tools/`）无 `[偏离]` |
| 4 | 编译门禁（与 CI 同口径） | `cargo clippy-all -j 2` | exit 0；存量告警条数不比上一版多 |
| 5 | 测试（权威口径在本机，CI 不跑） | `cargo test-all`（本机 `-j 1`，口径见 `docs/architecture/module-status.md`） | 无新增失败；**既有失败**要在发布说明里点名，不能默默带着走 |
| 6 | 性能门禁 | `cargo build --release -p rds-app --bin rds-app -j 2` 后 `pwsh -File tools/perf_startup.ps1 -Runs 5` | median ≤ **500 ms**（cold 首轮 ≤ **1100 ms**）；超了要么修，要么在发布说明里写明原因与实测值 |
| 7 | 体积/耗时留档 | 上一条的 exe 大小与冷构建耗时 | 数字写回 `docs/backlog.md` §1 / `release-profile.md`，与上一版并排看 |

### T-0：提交 → 打标签 → 建锚点 → 三推

```bash
# 8. 提交（版本号 + 说明 + 文档）
git add -A && git commit -m "Bump version to 0.2.22"

# 9. 打标签 + 建版本锚点分支（指向同一个提交）
git tag RDS-beta-0.2.22
git branch release/RDS-beta-0.2.22 RDS-beta-0.2.22

# 10. 三样一起推：main / 标签 / 锚点分支
git push origin main
git push origin RDS-beta-0.2.22 release/RDS-beta-0.2.22
```

| 判据 | 怎么查 |
| --- | --- |
| main 已推干净 | `git rev-list --count origin/main..HEAD` 为 0。不为 0 时标签仍能推上去（对象会随标签上传），但 Release 指向的提交在 `main` 上不可达，后续 `release/*` 锚点也失去意义 |
| 标签名与版本号一致 | `preflight` job 直接对账，不一致**红掉整个流水线**（不是 warning）。标签两种形态：`v<版本>` 或 `RDS-beta-<版本>` |
| 打标签前 `git status` 干净 | 有未提交改动就别打——标签只记提交，不记工作区 |

### T+0：等流水线，核对产物

| # | 核对 | 通过判据 |
| --- | --- | --- |
| 11 | Actions 状态 | `preflight` + 四个构建 job（Windows / Linux / macOS arm64 / macOS x86_64）**全绿**。任一红就进 §3 的 R1/R2 |
| 12 | Release 资产数量 | 本版本 Release 页 **8 个资产** = 4 归档 + 4 `.sha256` |
| 13 | Release 正文 | 是第 2 步手写的说明，**不是**一条 compare 链接（出现 compare 链接 = `notes` 文件没被读到） |
| 14 | 包能直接跑（Windows 必做） | 下载 zip 解压 → 双击 `rds-app.exe` → 能进欢迎页、**配色是 RDS 主题**（若是 gpui-kit 默认色，说明 `assets/` 没随包） |
| 15 | 锚点在远端 | `git ls-remote --heads origin 'release/*'` 能列出本版本锚点 |

> 自动化程度：11–12 可在 Actions 页面看；14 是人眼判据，不可省——`preflight` 只保证「契约与版本号对得上」，
> 不保证「解压出来能跑」。

## 3. 回滚办法

按**错在哪一层**选档，不要一律删标签：标签是「某版本源码在哪」的指针，删了就再也指不回去。

| 档 | 情形 | 动作 | 不该做 |
| --- | --- | --- | --- |
| **R1** | 代码没问题，只是**资产**不对（缺 `.sha256`、少 `assets/`、某平台包坏） | 网页删掉出问题的那几个资产 → 本地 `git tag -f <标签> <同一提交>` → `git push --force origin <标签>` 重跑流水线（同名资产若报已存在，先删旧资产再跑） | 不要改版本号重发——用户看到的还是同一个版本，内容却换了，比坏包更糟 |
| **R2** | `preflight` 红：标签名与 `[workspace.package] version` 不一致 | 改版本号提交 → `git tag -d <标签>` → `git push origin :refs/tags/<标签>` → 按 T-0 重打（名字改对） | 不要为了过对账去改 `release.yml` |
| **R3** | 标签指到了错提交（漏了某个修复 / 指到旧提交） | 网页删该 Release（tag 可留）→ `git tag -f <标签> <正确提交>` → `git push --force origin <标签>` → 重建锚点分支（见 R5） | 不要 `git rebase` 已推的 `main` 来「对齐」标签 |
| **R4** | 已经发布、用户已下载，**功能有致命问题** | **不回滚历史，发 hotfix**：patch 号 +1 走完整 T-1→T+0；在**旧** Release 正文顶部加一段「已知问题 / 影响面 / 请升级到 x.y.z」 | 不要删旧 Release（删了用户没法复现、也没法核对 checksum）、不要重写 `main` 历史 |
| **R5** | 锚点分支缺失或指错 | 缺：`git branch release/<标签> <标签> && git push origin release/<标签>`；指错：`git branch -f release/<标签> <标签> && git push --force origin release/<标签>` | 「只建不删」是常规规则；**指错**是唯一允许强推的例外，且必须与标签同 sha |
| **R6** | 整版要撤回（许可 / 合规 / 严重数据风险） | 网页把 Release 转成 draft 或删除、保留标签与锚点 → 在 `docs/release/notes/<标签名>.md` 顶部写明撤回原因与替代版本 | 不要悄悄删了当没发生：标签还在，`git log` 会说话 |

**任何一档之后都要复核**：`git ls-remote --tags origin` 与 `git ls-remote --heads origin 'release/*'` 的
sha 一致；Release 页资产数与 §2 第 12 条相符。

## 4. 现存缺口（2026-12-27 实测）

| 事实 | 影响 | 建议 |
| --- | --- | --- |
| `git ls-remote --heads origin` 只返回 `refs/heads/main`——**23 个标签一个锚点分支都没有** | `release-pipeline.md` §4 的「版本锚点分支规则（2026-12-01 起）」实际未执行；取回某版源码目前只能靠标签 | 只给**当前**版本补 `release/RDS-beta-0.2.21`（`git branch release/RDS-beta-0.2.21 RDS-beta-0.2.21` 后推）；历史 22 个不追溯——它们的标签仍在，追溯只会造 22 个纯历史分支，收益为零 |
| 本机未安装 GitHub CLI（`gh` 不存在） | §3 的网页操作只能手点 | 想脚本化就装 `gh`，本文命令在无 `gh` 时依然成立（只用到 git 与网页） |
| 发布流水线**不跑测试** | 测试全在本机，发布前那一步（T-1 第 5 条）没有第二道网 | 保持本机 `cargo test-all` 为权威口径；哪天 CI 有图形栈再加（`release-pipeline.md` §9 已记为什么现在不能加） |

## 5. 与 Plinth `release/CHECKLIST.md` 的对标

借了两样：**可勾选清单 + 故障→处理对照表**（它把「发布后 10 分钟发现坏包怎么办」写成了固定动作，
本文 §3 就是同位置的东西）。拒了一样：把测试塞进发布矩阵——本仓四平台各跑一遍 2000+ 项测试成本翻倍
且与产物无关，理由已记在 `release-pipeline.md` §6/§9。
