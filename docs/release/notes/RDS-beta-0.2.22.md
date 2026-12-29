# RDS beta 0.2.22

> 相对 `RDS-beta-0.2.21` 的 **199 个提交（195 非 merge）**。
> 三条主线：**每个项目一把自己的凭据钥匙（换机、换数据根、只拷项目目录也能解密）**、**渲染内核升到 gpui-kit 1.1.0（整仓 path vendor）**、**结果集交互补齐并把 10 万行滚动帧耗从 291.7 ms 拉回 20.1 ms**。
> 另有编辑器行号区与折叠箭头对齐 VS Code、插件安装闸门（H1/H2/H3/H6）、界面语言跟随系统、全仓 rustfmt 归零 + CI 格式门禁。

## 项目级凭据钥匙：项目自包含

- 症状（0.2.21 发布包实测）：打开旧项目时连接**全部**报解密失败，界面只有状态栏一闪而过的回执，真因只在日志里。原因是应用层密文（连接口令 / 认证档案 / 网络配置 / 分析凭据）的钥匙派生自**数据根**的盐 + `machine-id`，而发布版的数据根是 exe 所在目录——换包目录、换 `RDS_HOME`、换台机器只拷项目，都会解不开。
- 改成**每个项目一把自包含随机钥匙**（落在 `.RSmeta/` 内），项目库里的密文用它加解密：拷整个项目目录到另一台机器或另一个数据根，仍然能解密。
- 四条主路径分四刀切过去：连接口令 → 认证档案 / 网络档案 → 分析引擎凭据；DuckDB 原生 secret 目录继续随项目走。
- **失败可见、可处置**：解密 / 连接 / ATTACH 失败进持久通知中心（不再是一闪而过的状态栏），给「重新输入密码」「从旧数据根导入钥匙」两个动作；打开项目先做一次可解性预检并汇总结果。
- **存量可迁移**：旧全局钥匙加密的条目在打开项目后懒迁移到项目钥匙；确实解不开的条目**不阻塞打开项目**，标记为需重新输入。
- 取舍写在 `docs/architecture/security/project-scoped-vault.md` §3：能读到整个项目目录的人可以解密全部项目凭据，与「密码存在项目里」的 DBeaver 一类同档；分享项目前应移除 `.RSmeta/` 里的项目钥匙。

## 渲染内核：gpui-kit 1.1.0

- `gpui-kit` 从 0.13.0 升到 **1.1.0**，整仓 path vendor 到 `vendor/gpui-kit-1.1.0/`：`gpui-base` / `gpui-component` 直接吃源码，`[patch.crates-io]` 两条退役。
- 私有 patch 在 1.1.0 上重做并三方合并，逐项差异与主动放弃项记进 `docs/architecture/dependencies/gpui-kit-1.1.0-upgrade-report.md`。
- 升级过程顺手修掉两处**真缺陷**：vendor 里书签列的初值让「零标记」也凭空多占 18 px（4 条 gutter 几何用例转绿）；markdown 行内强调 / 行内代码在 1.1.0 的「block 树 + 行内注入」双树高亮下整段不亮（首帧给 8 ms 预算后恢复）。

## 结果集：交互补齐 + 帧耗 291.7 → 20.1 ms

- 交互：左右边缘列可固定；列头可多选复制字段名；冻结首行进菜单；列可按方向区间批量隐藏；工具条与表格交互收口。
- 性能：滚动基准抓到「整帧重绘随总行数增长」的根因并修掉，10 万行 × 8 列 p95 由 **291.7 ms → 20.1 ms**；1k / 10k / 100k 三档帧耗不再随总行数增长（修前 8.75 / 23.76 / 261.6 ms）。
- 判据改成按取值分布分档（重复值档 ≤ 16.7 ms、每格唯一档 ≤ 33 ms）——同一份二进制里两者真实存在（14.34 / 20.13 ms），压成一条线只会逼出假达标。
- 统计口径写在界面上：「算的是这份渲染出来的结果集」。

## 编辑器：行号区与折叠对齐 VS Code

- 书签列**默认关**，行号区宽度与 VS Code `editor.glyphMargin=false` 同形；开档才有字形、悬停气泡与跳转钉说明。
- gutter 两态**不抖**：加 / 删书签时文本区不横向位移；跳转后钉住说明的调用重建。
- 折叠箭头三档（`editor.show_folding_controls` = `always` / `mouseover` / `never`）：有说明的折叠行箭头常显 + 下方一道横线；关档下横线不再被早退砍掉。
- 逐条核过 VS Code 行号区三个配置项，把「缓存初值」这个坑写进文档（`editor-backlog.md`）。

## 插件安装闸门

- 安全模型 v1 落成设计稿，前提纠正：本产品插件**会**执行代码（sidecar 是原生子进程），所以设计重心是**安装闸门**而不是沙箱。
- H1：解压预算（4096 条 / 64 MiB / 256 MiB），超限拒整包；H2 + H3：拒收包里的链接条目、拷贝前先拒符号链接；H6：清单里四个「指文件」字段逐个拒绝逃出插件目录，各有一条用例。
- 现状页 `CURRENT.md` 入库：双平面（原生 / 前端）、三轨（驱动 / wasm / 前端）的真实状态与「权限凭据信任链」写清。

## 界面语言、编码与工程门禁

- `appearance.locale` 三档，新装默认**跟随系统**；`system` 档在 `settings.json` 里不被改写，重启仍跟随。
- 编码探测补 `chardetng`：BOM → 严格 UTF-8 → chardetng 三道约束 → GBK 兜底，收敛为唯一实现。
- 新增 workspace 级 `tr(…)` 覆盖守卫（存量按文件冻结，新增即红）；主题色键名守卫不再写死 vendor 路径（1.1.0 升级后它一直在 panic）。
- **全仓 rustfmt 一次归零**（963 个文件，此前 953 个文件 / 4661 处漂移），并加 CI `fmt` 门禁（独立 job，新检出秒级）；`vendor/` 不参与，保持与上游 diff 最小。
- 设计规范第 8 条定为「说明性文字不许写进渲染面板」，6 处写死圆角收口到主题 `sm` 档；`NOTICE` 登记 rustgrid（Apache-2.0）/ dbflux（MIT）的归属与移植义务。
- 发布工程：`[profile.release]` 定档 `opt-level=2` + thin LTO + 单 codegen unit（exe −15.3%、构建 −16.8%）；性能预算与冷启动基线落文档，冷启动埋点 `RDS_PERF_TRACE` 可复跑；发布清单（T-1 七步 / T+0 核对 / 六档回滚）落库。

## 数据对象面板与能力窗

- 未挂载的源节点不再能展开；面板状态展开与表单入口修复；文件源补挂载状态图标；面板行内身份标签移除。
- 能力扩展窗口改双来源 Tab + 动作两层 + 项目策略标签区；SQL 入口接线，并修掉关窗重开卡死；策略快照返回完整 allow 与落盘标记。

## 编辑器执行通道

- 未绑定连接时保留执行通道；执行失败保留上一份结果并转成消息卡；放开分析引擎 SQL 的类型前置限制。
- 主查询失败**不占结果标签**（对齐 DBeaver）：失败写进 `outputs/Latest::Card`，由结果区正文画错误卡（`EditorResultHost::resync` 新增 `failure_card` 投影），之后有新的成功结果落槽即自动让位。
- 分析库内框架表隔离，避免与用户表撞名。

## 洞察取样：两阶段取数与任务中心

- 洞察（表画像）取样拆成两阶段：**阶段 A** 按「过滤 + 列投影」物化基础表（同一代次内复用，指纹只含源身份 / 会话与 schema / 扫描 SQL；只改采样量、采样方式、种子不重建），**阶段 B** 从该表取样并算列分布；表级行数一律取阶段 A 的过滤后精确数，列级统计仍是样本口径。
- 取样任务接进状态栏**任务中心**：进度、说明、取消统一收口，「清理已结束」一次清空；取消后状态闭合，不留悬挂任务（任务中心文案本版一并补齐中英词表）。
- 洞察取样表是分析库内部产物，**不进「表」段**。
- 旧「源库全量分析询问链」「自定义 SQL 分析入口」「分析结果标记层」整链删除，洞察只剩一条取样通路。

## 本版验证

- **工程门禁全绿（本机 `-j 2` 实跑）**：`cargo fmt --all -- --check` exit 0；`cargo clippy --workspace --all-targets -j 2 -- -D warnings` **0 error / 0 warning**（exit 0，本次清掉存量 12 个 `clippy::*` 告警，涉及 12 个文件）；`cargo test --workspace -j 2 --no-fail-fast` **333 个 test result 块 / 6818 passed / 0 failed / 43 ignored**（exit 0）。
- **修掉 `main` 上的 CI 红灯**：`ui-guard` 的 `workspace_tr_literals_are_registered` 报任务中心 5 处 `tr(…)` 未登记（「任务」「后台任务」「任务中心」「清理已结束」「暂无后台任务」）。已补进 `crates/shared/locales/zh.json` / `en.json`（各 +6 条，含「任务 {}」模板），「任务 N」改用 `tr_fmt("任务 {}", …)` 走占位符翻译；词表 2004 条、中英键集一致。该用例本轮全量里已转绿（`workspace_tr_literals_are_registered ... ok`）。
- 六个历史上单独红的用例本轮全量里一并通过：`menu_render_is_wide_enough_and_separators_are_not_items`、`outline_section_collapses_from_its_whole_title_row`、`network_profile_secrets_are_encrypted_and_masked_in_list`、`quick_open_files_stay_within_size_budget`、`workspace_tr_literals_are_registered`、`editor_result_view::tests::*`。
- `bash tools/hygiene-check.sh`：根目录两段与 `tools/` 两段「✓ 干净」；`.rds` 顶层报 3 条偏离（`local` / `projects` / `third_party`），都是本机运行时数据目录（`RDS_HOME=.rds`，`local` 里是用户自己的 `real-hosts.md` / `test-env.ps1`），不入库、本轮未动。

## 下载与校验

- `rds-app-0.2.22-windows-x86_64.zip`：Windows x86_64 便携包（解压即用，不用安装；解到可写目录即可，软件数据落在 exe 同级）。
- `rds-app-0.2.22-windows-x86_64.zip.sha256`：同一份归档的 SHA-256。

```powershell
# 两个文件下载到同一目录后核对（两行输出应一致）
(Get-FileHash .\rds-app-0.2.22-windows-x86_64.zip -Algorithm SHA256).Hash.ToLower()
(Get-Content .\rds-app-0.2.22-windows-x86_64.zip.sha256) -replace '\s.*$', ''
```

包内必有 `rds-app.exe`、`duckdb.dll`、`assets/themes/product-tokens.json` 三样，缺一样就是坏包。
Windows 未签名、未公证：首次运行会被 SmartScreen 拦一次，选「更多信息 → 仍要运行」。

## 已知问题

- beta 只出 Windows 包；Linux / macOS 需要等定版标签。
- 未签名、未公证：Windows SmartScreen 会拦一次。
- 插件安全模型只落地 H1 / H2 / H3 / H6：**H4（完整性分档 `trust_level`，需要 `Plugin` 表加列 + 迁移）与 H5（安装对话框显式揭示「sidecar 权限等同宿主」）仍未实现**。
- 编辑器 V-1…V-8 目视项仍未走完（V-5 的自动化断言已绿，只剩「正文完整回来不闪」的肉眼确认）。
- `target/` 与 `.rds/tmp/` 已在本版发版后清理（只留 `target/duckdb-extension-probe` 与 `dist/` 里 0.2.21 / 0.2.22 两套包供对比）；`tools/_archive/` 保留历史工具归档，不影响运行。

## 待验收（发布前真机过一遍）

1. 用 0.2.21 建的项目目录在 0.2.22 里打开 → 连接能解密，或弹「重新输入密码 / 从旧数据根导入钥匙」，不再整片失败；
2. 把整个项目目录拷到另一台机器（或另一个 `RDS_HOME`）打开 → 连接仍能解密；
3. 结果集：固定左右边缘列、按方向隐藏列、冻结首行菜单、列头多选复制字段名各走一遍；
4. 10 万行结果集滚动观感不卡（p95 已在基准里达标，这里只判手感）；
5. 编辑器：书签列开 / 关两档各走（文本区不横跳）；折叠三档各走一遍（`always` / `mouseover` / `never`）；
6. 「能力扩展」窗口打开 → 关闭 → 再打开不卡死；SQL 入口能跳到编辑器；
7. 装一个含符号链接或超解压预算条目的插件包 → 被拒，且报错点名原因。

**完整对比**：https://github.com/ling-love-xin/RdataStation-v2/compare/RDS-beta-0.2.21...RDS-beta-0.2.22
