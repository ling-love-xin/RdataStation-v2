# 编辑器模块开发进度台账

> 口径：任务完成即更新本表（同一 commit 内），证据只写「命令 + 结果摘要」，不写结论性措辞。
> 计划：`editor-dev-plan-2026-11.md`；设计：`editor-design-optimal-2026-11.md`。

## 进度

- 任务完成率：**24 / 57**
- 能力矩阵：**✅ 0 / 65**（基线：现状 ✅39 / ⚠️13 / ⬜10 / ⓘ3）
- 当前阶段：**M3 `runtime` 进行中（M3-1 完成；model 192 + services 188 + runtime 8）**
- 下一个任务：M3-2（`queue`：保序 + 并发上限）

## 任务台账

| ID | 任务 | 状态 | commit | 证据 | 日期 |
|---|---|---|---|---|---|
| M0-1 | 建 4 个 crate 目录与清单，注册进 workspace | 完成 | 60b749b7 | `cargo metadata --offline` → 解析出 rds-editor-model/ui/runtime/services 四包；resolve 依赖数 0/2/1/2 | 2026-11-28 |
| M0-2 | `model/lib.rs` 空模块树 + 头注释约定 | 完成 | 60b749b7 | 15 个模块 22 个文件全部带 `// 责任:` 头；`cargo check -p rds-editor-model -j 1` → 0.58s，warning 0 | 2026-11-28 |
| M0-3 | L5 门禁脚本（7 条断言） | 完成 | 60b749b7 | `tools/editor-gates.ps1`：干净态 8 行全 PASS（扫描 25 文件）；反证探针 7/7 全部 FAIL（见阶段验收 M0） | 2026-11-28 |
| M0-4 | 命令表与验收说明 | 完成 | 60b749b7 | 计划 §12 命令表 + §11 起手步骤；门禁反证用法写进 §12 末尾 | 2026-11-28 |
| M1-1 | `ids` + `doc` + `store` | 完成 | 60c3ca11（实现）+ 6981b5b4（`rds-ids` 抽出） | `cargo test -p rds-editor-model -j 1` → 10 passed / 0 failed；`cargo test -p rds-ids -j 1` → 3 passed；`tools/editor-gates.ps1` → 8/8 PASS（扫描 26 文件）；`cargo check -p rds-workbench-shell -j 1` → Finished 3m09s，warning 0（`DocumentId` 迁移后 127 处既有调用零改动） | 2026-11-29 |
| M1-2 | `spec` + `spec/preset` | 完成 | f593a40e | `cargo test -p rds-editor-model -j 1` → 27 passed / 0 failed（10+8+9）；`tools/editor-gates.ps1` → 8/8 PASS（扫描 28 文件） | 2026-11-29 |
| M1-3 | `session`（SessionBind/ExecTarget/Presentation） | 完成 | f572172f | 同上；9 格合法组合矩阵全枚举，非法组合在构造期返回 `BindError` | 2026-11-29 |
| M1-4 | `cell` + `.rdsnote` schema | 完成 | 5d2ea14e | `cargo test -p rds-editor-model -j 1` → 38 passed / 0 failed（11+10+8+9）；`tools/editor-gates.ps1` → 8/8 PASS（扫描 29 文件） | 2026-11-28 |
| M1-5 | `text`（偏移/行列/选区规范化） | 完成 | 34474320 | `cargo test -p rds-editor-model -j 1` → 52 passed / 0 failed（14+11+10+8+9）；`tools/editor-gates.ps1` → 8/8 PASS（扫描 30 文件）；`text.rs` 206 行 | 2026-11-28 |
| M1-6 | `fold` + `indent` | 完成 | 8e4f4808 | `cargo test -p rds-editor-model -j 1` → 86 passed / 0 failed（fold 25 + indent 9 + 其余 52）；gates 8/8 PASS（32 文件）；`fold.rs` 458 行（预算 420，+38 记于此）、`indent.rs` 141 行 | 2026-11-28 |
| M1-7 | `command` + `lang`（profile / registry） | 完成 | 3e73d2f9 | `cargo test -p rds-editor-model -j 1` → 119 passed / 0 failed（新增 lang 10 + command 9 + comment 14）；gates 8/8 PASS（36 文件）；`command.rs` 362 行（预算 320，+42 记于此）、`lang/mod.rs` 187、`lang/registry.rs` 176、`edit.rs` 143 | 2026-11-28 |
| M1-9 | `result` + `limits` + `diff` | 完成 | 253b87b2 | `cargo test -p rds-editor-model -j 1` → 148 passed / 0 failed（新增 result 13 + tier 7 + diff 9）；gates 8/8 PASS（39 文件）；`result.rs` 420 行（预算 380，+40）、`diff.rs` 249 行（预算 100，+149）、`limits.rs` 121（预算 120，+1） | 2026-11-28 |
| M1-8 | `contract`（exec / lsp / svc） | 完成 | 59feb669 | `contract/mod.rs` 81 行 / `exec.rs` 212 / `lsp.rs` 288 / `svc.rs` 157；`cargo test -p rds-editor-model -j 1` → 162 passed / 0 failed（新增 `contract_exec_lsp` 14 + `contract_ports` 4，后者由 504 行按职责拆出，见偏离）；gates 8/8 PASS（41 文件） | 2026-11-28 |
| M1-10 | L1 测试套 + 契约冻结 | 完成 | b07d1ab0 | `lang/quick_open.rs` 357 行（预算 300，+57 记于此）+ `tests/quick_open.rs` 14 条 + `tests/public_surface.rs` 13 条；`cargo test -p rds-editor-model -j 1` → **189 passed / 0 failed**，各套合计 0.14s；gates 8/8 PASS（43 文件）；冻结文档 `editor-contract-freeze.md`（23 文件公开面 + 5 条追认偏离） | 2026-11-28 |
| M2-1 | `lsp/client` + `positions` + `caps` | 完成 | ffd761e8 | `services/lsp/{positions 87, framing 120, caps 68, client 277}`（均低于预算）；`cargo test -p rds-editor-services -j 1` → **33 passed / 0 failed**（positions 9 + framing 11 + caps/client 13）；gates 8/8 PASS（51 文件）；新增依赖仅 `serde_json` | 2026-11-28 |
| M2-2 | `lsp/launch` + 池化（`Off` 语义与四态可观测） | 完成 | 4ca55829 | `services/lsp/{launch 237, mod 303}`（launch 低于预算 340、mod +3 记偏离）；四态 `Off/Starting/Ready/Degraded`、启动幂等、首选失败即时换回退、退避耗尽落 Degraded 且自动触发回 `Exhausted`、事件按 uri 认领、最后文档关闭回 `Off`；`cargo test -p rds-editor-services -j 1` → **55 passed / 0 failed**（+launch 9 +hub 13）；gates 8/8 PASS（54 文件） | 2026-11-28 |
| M2-3 | `sql/channel` + `executor` + `federation` | 完成 | 73460c15 | `services/sql/{channel 173, executor 159, federation 298, mod 9}`；三通道可用性（菜单/状态栏/切换提示）与写源库拒绝共用一份文案，语句类型判据走 `rds_sql::SqlEngine::parse_and_route`；`ConnectionExecutor` 实现 `ExecBackend`（四道门 + `Envelope` 装填 + 按 handle 取消），真正发语句由宿主注入的 `SqlGateway` 承担；联邦源组装走 `engine::duckdb::federation::registry` 纯函数（别名去重/主源/未参与说明/错误归属/历史摘要）；`ExecChannel` 抽到零依赖 `crates/exec-channel`（model 只留 `pub use` 出口，shell 不再依赖 `editor_model`）；`cargo test -p rds-editor-services -j 1 -- --test-threads=1` → **83 passed / 0 failed**（lsp 55 + channel 7 + executor 10 + federation 11）；`cargo test -p rds-editor-model -j 1` → **192 passed / 0 failed**；gates 8/8 PASS（63 文件）；`cargo check -p rds-workbench-shell -j 1` → Finished 2.97s，warning 0 | 2026-11-28 |
| M2-4 | `sql/metadata` + `completion` | 完成 | 82965c91 | `services/sql/{metadata 337, completion 308}`；metadata：方言→`SqlDialect` 唯一映射（10 变体展示名互不重复，有测试）、`CatalogBuilder` 3,000 表/30,000 列到顶标 `truncated`、`catalog_from_port`（`MetadataPort` 内存快照）、`filter_by_schema`；completion：`CatalogCache`（TTL 5 分钟，过期即不交付旧目录、代际写回丢弃、同连接载入去重、`invalidate`/`prewarm`）、`merge_mounted`（附加源并成 `别名.表`，L2 源两段名）、`TemplateSet`；时钟一律注入 `now_ms`；`cargo test -p rds-editor-services -j 1 -- --test-threads=1` → **103 passed / 0 failed**（新增 metadata 9 + completion 11）；gates 8/8 PASS（67 文件） | 2026-11-28 |
| M2-5 | `sql/format`（格式化 + 转译） | 完成 | 2c96e5d4 | `services/sql/{format 349, metadata 337, mod 13}`；`plan` 有选区时只动吸附后的语句段、无选区整篇重排并把光标按语句内偏移映射（`map_offset`），`expand_to_statements` 与选区相交的语句首尾相接、末条语句之后的纯注释不扩，`clamp_range` 只钳边界；`formatting_dialect` / `transpile_source_dialect` 只包装 `metadata::dialect_for_driver`（方言映射单一来源），认不出分别落 `Ansi` / `None`；`TARGETS` 10 个方言 + `targets_for` 排除源方言 + `label_of` 转调 `metadata::dialect_label`（Ansi 展示名改“标准 SQL”，`standard`/`generic` 也归 `Ansi`）；`transpile` 选区只 clamp 不吸附、选区外逐字不动；`notes` 走 `unsupported_for_target`（最多两条）+ `time_formats` 走 `translate_time_format`；`options_from_settings` 夹取 2..8 / 40..200 / 0..2，坏值回退默认；`cargo test -p rds-editor-services -j 1 -- --test-threads=1` → **114 passed / 0 failed**（13 套，新增 format 11）；gates 8/8 PASS（69 文件） | 2026-11-28 |
| M2-6 | `kernel`（客户端 + protocol） | 完成 | 8aad79f1 | `services/kernel/{protocol 215, mod 195}`；protocol：MIME 优先级固定（png/jpeg/gif→`RichData::Bytes`、svg/html/markdown/latex/plain/json→`Text`、widget/vdom 不认）、图片 base64 剔空白再解码（坏串只弃该类，plain 兜底仍在）、流只认 stdout/stderr 且空串不产块、错误文本 traceback 逐行（绝不空串）、`TurnEnd` 三态、`interrupt_plan`（signal + Windows → `Restart` 带可读提示）、`parse_message`/`message_value` 走 `JupyterMessage::from_value`/`to_value`（execute_request 往返同形）；mod：`kernel_language_of`、`resolve_kernel`（显式 id > 会话默认 > 首个 ready；`ks:` 缺失报错、旧探测 id 退化、无可用列原因）、`KernelClient`（拒未 ready 启动、记 msg_id、signal 中断不假装成功、input/shutdown/take_events）；ZMQ 客户端仍由 `crates/kernel` 承担（不重写）；`cargo test -p rds-editor-services -j 1 -- --test-threads=1` → **134 passed / 0 failed**（15 套，新增 protocol 12 + resolve 8）；gates 8/8 PASS（73 文件）；lib warning 0（顺手补 `CatalogCache::generation_of`） | 2026-11-28 |
| M2-7 | `process` + `job`（Windows 树杀） | 完成 | 74e677c7 | `services/process/{mod 244, job 90}`；`run(RunSpec, code, timeout_ms, Option<CancelProbe>)`：代码走 stdin 写完即关（绕开 Windows 引号与命令行长度上限）、`tokio::join!` 并发收两路再 `wait`（只 `wait` 不收会填满管道死等）、超时/取消 → `job::kill_tree`（Windows `taskkill /PID <pid> /T /F`，判定只认退出码不认本地化文案）+ 补 `start_kill` + 宽限 500ms 补读残余（孙进程继承 stdout 写端时管道可能永不 EOF）；`decode` 如实标「含非 UTF-8 字节」不做编码猜测；`split_chunks` 只在字符边界切；非 Windows 降级文案写明「孙进程可能残留」；`cargo test -p rds-editor-services -j 1 -- --test-threads=1` → **152 passed / 0 failed**（17 套，新增 job 6 + run 12）；树杀证据：`cmd /C start /b /wait cmd /C loop.cmd` 的孙进程每轮往 `beat.txt` 追加（杀前 >0 字节），到点杀树后 2.5s 内字节数不变；反证：把 taskkill 分支临时改为"直接返回失败"→ 同一测试在 `kill.succeeded` 断言处失败，还原后通过；gates 8/8 PASS（77 文件）；lib warning 0 | 2026-11-28 |
| M2-8 | `process/env` + `fs` | 完成 | 37dd81f1 | `services/process/env 396` + `services/fs/{mod 131, encoding 195}`；env：`EnvKind` 三档 + `BUILTIN_ENVS`（python/python→py/`-u`、rscript/Rscript/`--vanilla`、rustc），`EnvRecord` 的展示命令 = 实际探测成功的那个（选择器与执行器说同一句话），`EnvCatalog::discover(kernels, custom, probe)` Python 先试内核解释器再试候选、未装则展示首个候选且 `resolve=None`，增删改只做判据（空名/空命令/不存在/内置只读/重复 id 各一句文案），探测全部注入纯回调（目录构造无隐藏 I/O）；fs：`TextEncoding` 五档 `from_setting` 严格匹配、UTF-16 手写 `encode_utf16` 带 BOM（`encoding_rs` 的 `UTF_16LE.encode` 实际吐 UTF-8）、`decode_bytes` 三级 BOM→严格 UTF-8→GBK 兜底、`LineEnding` 归一幂等；`write_text` 同目录临时文件 + `sync_all` + `replace_file`（Windows 目标存在先转 `.bak` 再换、失败还原），`external_modified` 文件消失也算外部变了；`cargo test -p rds-editor-services -j 1 -- --test-threads=1` → **183 passed / 0 failed**（18 套，新增 process_env 12 + fs_encoding 11 + fs_persist 8）；gates 8/8 PASS（83 文件）；`cargo check -p rds-editor-services -j 1` → 26.15s，warning 0 | 2026-11-28 |
| M2-9 | L4 契约一致性测试 | 完成 | c49ee971 | `tests/contract_alignment.rs`（176 行，5 条）；① 冻结类型扫描：遍历 `services/src` 全部 .rs，对 24 个冻结名判 `[pub] struct\|enum\|trait\|type <name>`，命中即报「文件:行」——反向证明：临时放 `probe_dup_tmp.rs`（`pub struct EnvInfo`）→ 判红并报 `probe_dup_tmp.rs:2 重复定义 struct EnvInfo`，删除后转绿（日志 `.rds/tmp/probe_m29.txt`）；词法另 6 条正反断言（前缀 `EnvInfoX` / `use …::{EnvInfo}` / 注释都不算）；② 实现方签名对齐：`EnvRecord::info()` 返回值字面赋给 `editor_model::…::EnvInfo`、`EnvPort::list/get` 直接调契约方法（`get` 走默认实现）；③ 七个端口 `&dyn` 可用、六个 DTO `Send + Sync + 'static`；④ installed 真值穿端口（只探到 `py` → python installed/`py`、rustc 未安装）；另补 `impl EnvPort for EnvCatalog`；`cargo test -p rds-editor-services -j 1 -- --test-threads=1` → **188 passed / 0 failed**（19 套）；gates 8/8 PASS（84 文件） | 2026-11-28 |
| M3-1 | `ExecService` 骨架 + `FakeBackend` | 完成 | 79d01486 | `runtime/exec/{mod, dispatch 145, cancel 56}` + `testing.rs`(FakeBackend) + `tests/exec_submit.rs` 8 条；`submit` 同步返回 `ExecPlan`、跑交宿主注入 `Spawner`（UI 线程无 tokio 上下文，`tokio::spawn` 会 panic）；校验（空代码 / `BackendKind::None` / 未注册 / 不可用）全部在派发前同步拒绝且不留半条登记；同 handle 并发拒绝、跑完才可再提交；Started→Finished 必成对、后端 `Err` 翻成带 elapsed 的 `Outcome::Error` 信封；取消只如实转发（后端拒 → false，不伪造 Cancelled）；`cargo test -p rds-editor-runtime -j 1` → **8 passed / 0 failed**；gates 8/8 PASS（89 文件）；lib warning 0 | 2026-11-28 |
| M3-2 | `queue`（保序 + 并发上限） | 未开始 | — | — | — |
| M3-3 | `dispatch` + `event` 归一 | 未开始 | — | — | — |
| M3-4 | `cancel` + 超时 + `policy` | 未开始 | — | — | — |
| M3-5 | `backend/{connection,kernel,process}` | 未开始 | — | — | — |
| M3-6 | `notebook/runner` + `session` | 未开始 | — | — | — |
| M3-7 | `output/normalize` + `history` | 未开始 | — | — | — |
| M3-8 | L2 矩阵测试（7 项） | 未开始 | — | — | — |
| M4-1 | `panel`（公开字段 0） | 未开始 | — | — | — |
| M4-2 | `body` 装配 + `decorations` + `highlight` | 未开始 | — | — | — |
| M4-3 | `body/fold` + `body/inlay` | 未开始 | — | — | — |
| M4-4 | `body/colsel`（列编辑 + 光标动画） | 未开始 | — | — | — |
| M4-5 | `body/edit_commands` | 未开始 | — | — | — |
| M4-6 | 补全 / hover / 签名 / 诊断弹层 | 未开始 | — | — | — |
| M4-7 | `chrome`（toolbar / menu / status_bar） | 未开始 | — | — | — |
| M4-8 | `executor_picker` + `lsp_indicator` | 未开始 | — | — | — |
| M4-9 | `dialogs` | 未开始 | — | — | — |
| M4-10 | `notebook`（列表 / cell_card / output） | 未开始 | — | — | — |
| M4-11 | `results/adapter` + `diff` | 未开始 | — | — | — |
| M4-12 | `quick_open` + `widgets` + L3 测试 | 未开始 | — | — | — |
| M5-1 | `app/editor_wiring`（预设 + 注入） | 未开始 | — | — | — |
| M5-2 | `app/editor_adapter` | 未开始 | — | — | — |
| M5-3 | `workbench` 适配（切走旧依赖） | 未开始 | — | — | — |
| M5-4 | `app/editor_keys` | 未开始 | — | — | — |
| M6-1 | 删 `crates/editor` + 注册 + 依赖 | 未开始 | — | — | — |
| M6-2 | 全量门禁 + 文档收口 | 未开始 | — | — | — |
| M7-1 | 只读锁 | 未开始 | — | — | — |
| M7-2 | 增删行 | 未开始 | — | — | — |
| M7-3 | 符号 / 重命名 | 未开始 | — | — | — |
| M7-4 | inlay 落地 | 未开始 | — | — | — |
| M7-5 | 光标动画 | 未开始 | — | — | — |
| M7-6 | 列类型化编辑器 | 未开始 | — | — | — |
| M7-7 | 结果会话恢复 + 独立表浏览 | 未开始 | — | — | — |
| M7-8 | 变量浏览器 + `.ipynb` 进出 | 未开始 | — | — | — |

## 阶段验收记录

| 阶段 | 门禁 | 测试 | 结论 | commit | 日期 |
|---|---|---|---|---|---|
| M0 | 7/7 PASS（干净态）；反证探针 7/7 FAIL（①②③④⑤⑥⑦ 全部触发过） | 无（本阶段无逻辑） | **通过** | 60b749b7 | 2026-11-28 |
| M1 | 8/8 PASS（43 文件） | `cargo test -p rds-editor-model -j 1` → 189 passed / 0 failed，各套合计 0.14s（判据 <1s 满足）；无 `#[ignore]`、无空占位模块（`lang/quick_open` 已实现） | **通过（契约冻结生效）** | b07d1ab0 | 2026-11-28 |
| M2 | 8/8 PASS（84 文件） | `cargo test -p rds-editor-services -j 1` → 188 passed / 0 failed（19 套）；`cargo test -p rds-editor-model -j 1` → 192 passed（M2-1…M2-9 期间） | **通过（M2-1…M2-9 全部完成）** | c49ee971 | 2026-11-28 |
| M3 | — | `cargo test -p rds-editor-runtime -j 1` → 8 passed / 0 failed；gates 8/8 PASS（89 文件） | 进行中（M3-1 完成，M3-2…M3-8 未开工） | 79d01486 | 2026-11-28 |
| M4 | — | — | 未开始 | — | — |
| M5 | — | — | 未开始 | — | — |
| M6 | — | — | 未开始 | — | — |
| M7 | — | — | 未开始 | — | — |

## 偏离记录

> 记录任何「没按计划做」的项：日期、原计划、实际、原因、影响（是否改计划）。

| 日期 | 原计划 | 实际 | 原因 | 影响 |
|---|---|---|---|---|
| 2026-11-28 | M0-1「四 crate 全部登记进 workspace.dependencies」 | 只登记 `editor_model`；另三个留注释、M5-1 补三行 | cargo 的 `unused_workspace_dependencies` 对"无成员消费"的表项报 warn，M0 阶段 ui/runtime/services 尚无消费者 | 不改计划；M5-1 明确要求补齐三行，届时 `app` 成为消费者，警告自动消失 |
| 2026-11-28 | 台账与实现「同一 commit」 | 拆成两个 commit（`60b749b7` 实现、本 commit 台账） | 台账要写 M0 的 commit 号，同一 commit 内写不出来 | 不改流程；后续台账更新仍随当轮 commit，只有需要引用前一个 commit 号时才拆 |
| 2026-11-28 | 门禁脚本一次写成 | 首版 ② 漏判 `dep.workspace = true`（正则未含点号），反证探针暴露后修复 | 手写解析器容易只匹配到 `dep = {}` 一种写法 | 已修；这也是"门禁必须做反证测试"的直接证据，已写进计划 §12 |
| 2026-11-28 | 四 crate 平铺在 `crates/` 下（M0-1 原样） | 收进 `crates/editor/{model,ui,runtime,services}`；旧包留在 `crates/editor/` 原位，M6 整包删除 | 用户反馈"四个骨架看着是散的，应该是一个" | 布局已改、门禁 ② 增加"对外单一入口"两条断言（依赖表 + `use`），反证各触发一次；M6 删除旧包后目录里只剩一个 `editor` |
| 2026-11-29 | 设计 §10.2 写 `ids.rs` 定义 `DocumentId`（160 行，含 `RunSpec`） | `DocumentId` 定义点改到新 crate `crates/ids`，`ids.rs` 只 re-export；`RunSpec` 移入 `session.rs` | 实测 `DocumentId` 已在 `workbench_shell/src/model.rs:217` 且被 127 处引用，而 workbench_shell 依赖 gpui-kit（model 不能反向依赖）；`RunSpec` 是进程运行规格、不是标识，与该文件职责不符 | 设计文档 §2 依赖图与 §10.2 表已同步；多出一个顶层 crate（`rds-ids`，零依赖、3 测试），M1 与 M5 的依赖面均不受影响 |
| 2026-11-29 | 测试放 `src/` 内 `#[cfg(test)] mod tests` | 放 `crates/editor/model/tests/doc_store.rs` 集成测试 | 门禁 ⑤ 只按路径跳过 `tests/`、`_tests.rs`，文件内测试块里的 `unwrap` 会被判 FAIL | 不改计划；后续 model 测试一律走 `tests/*.rs`（该目录文件仍需 `// 责任:` 头以满足 ⑦） |
| 2026-11-29 | 写完即认为落盘 | M1-2 首次写 `spec/mod.rs` 后磁盘内容回滚为旧占位，`cargo test` 通过但 `--doc` 阶段报 `no DocSpec in spec`；重写该文件并回读字节数（361 → 2470）后恢复 | 该文件写盘未持久（原因未定位，其余文件同批写入均正常） | 流程加一条：改完关键文件用 `git status` / 字节数回读校验，不以"工具报成功"为准 |
| 2026-11-28 | 隔离工作树 `D:\RdataStation\RDS\RdataStation-v2-editor` 持续可用 | 工作树目录被外部清空（连 `.git` 一起），`git worktree list` 只剩 main；但提交仍挂在 `refs/heads/backup/editor-refactor-20261128`（`db9661ae`） | 环境侧清空，非本流程造成；恰有一份备份分支指向同一 tip | 已用 `git worktree add -b feat/editor-refactor … backup/editor-refactor-20261128` 恢复，`git status` 干净、`gitignored` 的 `third_party/duckdb/2.0.1` 重新复制；流程加一条：每批结束确认 `git worktree list` 与工作树内 `git status` |
| 2026-11-28 | 设计 §11 写 `fold.rs` 从 `support/fold.rs`(551) 搬纯函数（沿用 `engine::sql::highlight_spans` 词法） | `fold.rs` 自带最小扫描器（字符串/注释/括号/ASCII 词），不依赖 `engine` | model 是零依赖层（门禁 ② 白名单只有 ids/serde/serde_json），`engine` 会引入 duckdb/arrow；折叠不需要着色级 token 分类 | 行为口径保持（未闭合不猜、同行不折、>1MB 不扫），但**能力有两处变化**：① `LOOP … END LOOP` 现在能折（旧实现受 sqlglot 把 LOOP 当标识符所限）；② `CREATE TABLE/VIEW/INDEX` 不再参与块配对（体里没有 END，只会等一个不相干的 END 造成误折），只保留 `CREATE FUNCTION/PROCEDURE/TRIGGER` |
| 2026-11-28 | `fold.rs` 预算 420 行 | 458 行（+38） | 自带扫描器（含三引号 docstring、`''`/`\` 转义、块注释、三类括号）比"调用外部词法器"多出一层代码 | 仍在 500 行以下，不加双注释；`indent.rs` 141 行（预算 160）正常 |
| 2026-11-28 | 设计 §10.2 把 `support/edit.rs` 的注释开关归到 `text.rs` | 拆出独立 `edit.rs`（143 行，`toggle_line_comment` + `CommentEdit`） | `text.rs` 已在 206 行且只做"偏移↔行列↔选区"的几何换算；注释开关改的是**文本内容**，与几何不是同一责任 | 设计 §10.2/§11 映射表需同步改述；`text.rs` 不再增长，注释相关测试独立成 `tests/comment_edit.rs`（14 条） |
| 2026-11-28 | 设计 §8 的 `CommandSpec{id,title,when,action}` 四字段 | 增加 `places: &'static [Place]` 与 `ActionRef(&'static str)` 标签 | 没有位置信息，ui 只能按 id 硬编码"哪个上工具栏"，正是 §14 反模式第 8 条；动作用字符串标签而不是 Rust 类型，是为了让 ui 只做一次 dispatch 映射 | 工具栏/菜单/命令面板由同一张表渲染，`placed(Place)` 的顺序有测试保证；表内 id 与标签唯一性都有断言 |
| 2026-11-28 | `LangProfile` 字段用 `Vec<&'static str>` / `Vec<RunCandidate>` | 全部改 `&'static [..]`（`extensions` / `runnables` / `comment` / `fold` 亦然） | 语言档案是编译期常量表：查表不该分配、也不该因为"忘了 clone"而互相持有 | 注册表可直接 `const`；测试里 `runnables[0]` 取首项不再需要 `.get(0).unwrap()` |
| 2026-11-28 | `command.rs` 预算 320 行 | 362 行（+42） | 18 条命令 × （title + 谓词 + places + 标签）本身占位，加上 10 个谓词函数的文档注释 | 仍在 500 行以下；若 M4 再加命令（结果网格走另一个 key context，不并入本表），按 §10.2 拆 `command/table.rs` |
| 2026-11-28 | `diff.rs` 预算 100 行 | 249 行（+149） | 100 行只够写类型声明：真正的行级差异要 LCS 反向 DP + 超预算退化 + 分块（含"块首行号按前一条该侧行号 +1"这条不变量） | 仍是单一责任（只算差异）；若后续要加 unified patch 输出，拆 `diff/unified.rs` |
| 2026-11-28 | `result.rs` 预算 380 行 | 420 行（+40） | `CellValue` 六变体的 `as_text`（含"整值浮点不退化成 1"）+ `TableData` 行宽校验 + `Outcome` 六态摘要 | 仍在 500 行以下；导出/复制口径共用 `as_text`，不另写一套格式化 |
| 2026-11-28 | 计划顺序 M1-8（contract）先于 M1-9（result/limits/diff） | 先做 M1-9（commit `253b87b2`），M1-8 顺延 | `contract/exec.rs` 的 `ExecEvent` / `Envelope` 载荷就是 `result::Outcome`：先写契约会只能用占位结构，回头还得全改一遍 | 不改计划内容，只调顺序；契约冻结（M1-10）仍在 M1 末尾 |
| 2026-11-28 | `result::Envelope` 按"可序列化的结果信封"设计 | 改为持 `ids::DocumentId` 且**不再参与 serde**（写盘的只有 `Outcome`） | 信封是运行期中转：`handle` / `elapsed_ms` / 目标文档是当次执行的上下文，重启后无法还原；序列化它等于把瞬时状态伪装成持久数据 | `tests/result_envelope.rs` 两处断言随之改（不再 round-trip 信封）；冻结面写明"落盘只留 `Outcome`" |
| 2026-11-28 | `SessionBind::backend()` 是唯一的后端出口 | 另加 `ExecTarget::backend()`（`const fn`） | 契约层拿到的是 `ExecRequest.target`，不是 `SessionBind`：没有这个出口，services 得自己写一份 `match`，两处口径必分叉 | 冻结面新增一个 `const fn`；两者都调同一份 `BackendKind` 映射 |
| 2026-11-28 | M1-8 测试写成一份 `tests/contract_ports.rs` | 504 行被门禁 ⑦ FAIL，按职责拆成 `contract_exec_lsp.rs`（14 条，含 `noop_waker` 驱动）与 `contract_ports.rs`（4 条，纯 DTO + trait object 断言） | ⑦ 的口径是"500–1200 行必须写不拆理由"；这里本来就有两条清晰的责任边界（异步驱动 / 端口形状），硬加一行理由不如直接拆 | 不改门禁；M1-10 起所有测试文件控制在 500 行内 |
| 2026-11-28 | `lang/quick_open.rs` 预算 300 行 | 357 行（+57） | 除四档匹配与全序排序外，还必须有：双匹配面（title / 别名）、单字符不搜别名、`weight` 置顶、`Results::hidden` 截断计数、`apply_mode` 命令档过滤——这些都在现状 687 行里已存在且被 UI 用到 | 仍低于 500 行；若不拆，M4 加"最近打开"排序时按 `quick_open/scoring.rs` 拆出去 |
| 2026-11-28 | `contract/svc.rs` 预算 420 行（按旧 22 个 trait 平铺估） | 实际 157 行 | 旧 22 个 trait 里有 15 个是同一件事的碎片（`ConnectionsPort`/`SchemasPort`/`SourcesPort` 都是元数据），收敛成 7 个端口后每个只剩 DTO + 方法签名 | 其余三个 contract 文件也低于预算（exec 212 / lsp 288 / mod 81）；预算按旧规模估高了，不改设计 |
| 2026-11-28 | 工作树里的 git 写入按常规执行 | 本环境 `Remove-Item` 不生效（探针删除后文件仍在），导致 `index.lock` / `HEAD.lock` / `AUTO_MERGE.lock` / `packed-refs.lock` 残留、`git add` 报 "File exists" | 删除被拦截、`Rename-Item` 可用 | 每次 git 写操作前把残留 `*.lock` 重命名为 `.bak` 再执行；不影响提交内容，`*.lock.bak` 留在 `.git/worktrees/…` 下 |
| 2026-11-28 | 设计 §10.3 把帧编解码并进 `lsp/client.rs` | 独立 `services/lsp/framing.rs`（120 行） | 帧是"字节 ↔ 正文"，JSON-RPC 是"正文 ↔ 消息"，两份责任；旧代码也是 `frame.rs` 单列，迁过来保持同一分层 | 预算合并计算（120 + 277 都在 client 的 520 之内）；测试也分成 `lsp_framing.rs` / `lsp_caps_client.rs` |
| 2026-11-28 | 入站消息只有"应答 / 通知"两类 | 新增 `MessageId`（数字或字符串）与第四类 `Incoming::Request`（服务端反向请求） | LSP 允许服务端发 `workspace/configuration` 这类**反向请求**且 id 可为字符串；只认应答/通知会把反向请求当通知丢掉，对端永久等应答，表现为功能"半死" | client 的入站分类从 3 类变 4 类；带 id 但类型非法的请求直接报错，不静默降级为通知 |
| 2026-11-28 | 设计 §10.3 给 `lsp/mod.rs` 的预算是 300 行 | 实际 303 行 | 四态状态机 + 回退/退避/uri 认领已压到极限，再拆会把"一个状态机"拆成两个互相查询的文件 | +3 行，无拆分；launch 仍独立成文件（237 行 < 340） |
| 2026-11-28 | 位置换算测试预期"汉字 2 个 UTF-16 单元" | 汉字是 BMP 字符，占 **1 个单元 / 3 个字节**；首轮 3 条测试因该预期写错而红，已按实现改正 | 我对 UTF-16 的记忆错了一档（只有 emoji 等非 BMP 字符才是 2 单元） | 结论不变（换算仍只有一处实现）；`lsp_positions.rs` 的 9 条用例现在是汉字 / emoji / CRLF / 越界 / 代理对中间五类边界 |
| 2026-11-28 | `ExecChannel` 按设计 §10.2 落在 `editor_model/channel.rs` 内定义 | 定义移到新顶层 crate `crates/exec-channel`（`rds-exec-channel`，零依赖、86 行），model 内 `channel.rs` 只留 9 行 `pub use` 出口 | `crates/workbench_shell` 的 360 处引用也要读它，而 shell 依赖 gpui-kit、不能依赖 `editor_model`（门禁 ②「对外单一入口」）；定义只能有一份，否则两处口径分叉 | 设计 §2 依赖图 / §10.2 表需补该 crate；全仓多出第二个零依赖基础 crate（与 `rds-ids` 同理），`Cargo.toml` members 与 `[workspace.dependencies]` 各加一行 |
| 2026-11-28 | 设计 §10.3 的 `sql/executor.rs` 在 services 内直接发 SQL | `ConnectionExecutor` 只做门控 + 计时 + 装 `Envelope` + 代理取消，发语句交给注入的 `SqlGateway` 端口 | 契约层的 `ConnectionPort` 只有 `is_connected/ensure_connected/dialect`，没有执行方法；驱动实例在宿主（app）手里，services 不应持有连接对象 | 设计 §10.3 需补 `SqlGateway` 一行；`tests/sql_executor.rs` 用伪装 gateway + 伪连接端口驱动，无需真实数据库 |
| 2026-11-28 | `sql/federation` 直接搬运旧文案 | 空清单文案改为「还没有可用作联邦源的连接：先绑定一条连接，或在项目里把它登记为分析源」；`FederationHistory` 用 `capture(plan, snapshot)` 关联函数而不是 `impl From` | 旧文案指向已被移除的「高级里开启 DuckDB 直连」开关，照搬会给用户指一条不存在的路；`From` 实现会被 clippy 判 `should_implement_trait` 系列的语义争议 | 文案与现状一致；历史摘要仍是 `{db_type, sources}` 两字段，仅调用方式变了 |
| 2026-11-28 | `services` 依赖只列设计 §10.3 表内那几项 | 加 `rds-sql`（语句类型判据）与 `engine`（联邦登记纯函数） | 写源库判据要认 `Insert/Update/Delete/Ddl`，自带 SQL 解析不现实；别名 `sanitize_alias`/`unique_alias`/`FederatedSource::new` 已在引擎里，重写一份必分叉 | 语句判据走 `rds_sql`（非 `engine::sql`，避免把 duckdb 拉进 services 的编译面）；联邦只调引擎纯函数、不建会话；门禁白名单相应加两项 |
| 2026-11-28 | `sql/channel.rs` 预算 420、`executor.rs` 380、`federation.rs` 340 | 实际 173 / 159 / 298 | 三处都把"真 IO"留在端口后面（gateway、连接、引擎会话），services 侧只剩判据与装配 | 均低于预算且单一责任清楚；若 M2-4 把结果集上限/分段取数接进来，`executor.rs` 先到 380 需拆 `executor/limits.rs` |
| 2026-11-28 | 本机 `target/` 下的 build script 按常规清理 | `proc-macro2 v1.0.107` 的 build script 在 D: 上必失败：`Failed to clean up …\out\probe: 目录不是空的 (os error 145)`，导致 `cargo check -p rds-workbench-shell` 反复红 | 本机 D: 盘删除被静默拦截（`[IO.File]::Delete`/`Remove-Item` 报成功但文件仍在），build script 每次重建 `out/probe` 再删必失败；改名 `out` 无效（脚本重建后再删） | 只把 `target\debug\build\proc-macro2` 单目录 junction 到 `C:\rds-pm2`（已生效，`cargo check` 2.97s 通过）；**不得**把整个 `build` 或 `target` 指到 C:（曾因此把 C: 占满到 0.00GB，已回滚）。后续若别的 build script 撞同一错误，照此单目录 junction 处理 |
| 2026-11-28 | 清理 `*.lock` 时按「`.git` 是目录」处理 | 本工作树的 `.git` 是 **gitfile**（指向 `…\.git\worktrees\RdataStation-v2-editor`），`Get-ChildItem -LiteralPath '.git' -Filter '*.lock'` 返回的是该文件本身，误把它改名为 `.git.bak040602`，git 全线报 "not a git repository" | 脚本按普通仓库假设写；`-Filter` 对叶子文件不生效 | 已改名还原（`git rev-parse` 恢复正常，tip 仍 `1286c99c`）；之后 lock 清理改为先解析 gitfile 的 `gitdir:` 再在真实 gitdir 内改名 |
| 2026-11-28 | 计划 M2-4 来源写 `ports/editor_completion.rs`(1,250 行) | 实测该文件 **2,635 行** | 计行时按去空行/合并后的规模估的，实际代码每行之间有空行（迁移前不重排） | 设计 §10.5 的 `sql/completion.rs` 预算 460 仍够：新实现只保留缓存/回落/联邦合并/模板四件事 |
| 2026-11-28 | 设计 §10.5 让 `sql/completion.rs` 直接实现补全端口 | 只实现"数据源 + 缓存"，候选生成与匹配留给编辑层；`TemplateSnippet` 作 services 本地 DTO | 补全端口在旧代码里属 `language/completion.rs`（编辑路径，含关键字/函数/排序），model 尚未定义 `Catalog` 类型；services 若硬实现端口，会把"按键怎么匹配"和"目录从哪来"混成一层 | M5 适配层负责把 `CatalogCache` 接到编辑层端口；`TemplateSet` 的条目由宿主从模板库预载后 `replace` |
| 2026-11-28 | 缓存 TTL 用 `Instant` / 秒 | 改为调用方注入的毫秒时钟（`now_ms: i64`），TTL 300,000ms | 旧实现用秒 + 由调用方传 `now_secs` 已证明可测；`Instant` 无法在测试里钉住"恰好 TTL"与"多 1ms"边界，只能睡等 | 新增 11 条 completion 测试全部无睡眠（TTL 边界、代际交错、去重、预热、合并都在纯函数上验证） |
| 2026-11-28 | 本机 D: 盘删除被拦截（见上一条 junction 记录） | 用户修复 D: 盘后：拆除 `proc-macro2` junction、原位目录还原、删除 `C:\rds-pm2`，`target\debug\build\probe-del-check` 探针删除即时生效 | D: 卷已不再拦截 `Remove-Item` / `[IO.File]::Delete` | 不再需要任何 C: junction；`cargo check -p rds-editor-services` 8.79s 通过且无 `os error 145`；git 的 `*.lock` 残留虽仍偶发（历史残留），但新产生的锁可正常删除 |
| 2026-11-28 | 计划 M2-5 把 `support/format.rs`(490)、`support/translate.rs`(335)、`support/scan.rs`(495) 三份都算作 `sql/format` 的来源 | `support/scan.rs` 实测是高亮/折叠的后台扫描（视口、语法 span），与格式化/转译无关；真正来源只有 `format.rs` 的 `plan/expand_to_statements/clamp_range/map_offset/options_from_settings/dialect_of*` 与 `translate.rs` 的 `TARGETS/targets_for/TranspilePlan/notes/time_formats` | 计划按目录相邻性归组，未逐文件核实职责 | `sql/format.rs` 只承接格式化与转译规划；高亮/折叠扫描归 M4 `ui/body` 的词法层，不迁进 services |
| 2026-11-28 | 旧实现有两套方言映射：`format::dialect_of` + `format::dialect_of_known` 与 `translate` 自己的来源判定 | 合并为 `metadata::dialect_for_driver` 一份；`formatting_dialect`（认不出→`Ansi`）与 `transpile_source_dialect`（认不出→`None`）只做包装，只差回退值 | 两份映射长期会漂移（旧代码已出现 `standard`/`generic` 只在其中一套里被认作 ANSI） | M5 接菜单时若需"用户显式选的方言"，直接传 `SqlDialect`，不经过字符串映射 |
| 2026-11-28 | 旧转译菜单有 `Target { dialect, label }` 结构体 | 取消 `Target`，`TARGETS` 直接是 `&[SqlDialect]`，展示名用 `label_of` 转调 `metadata::dialect_label` | 两处各存一份文案必然对不上；`metadata` 已有 10 方言展示名且测过互不重复 | 菜单项文案与连接树、状态栏同源；`Ansi` 展示名由 "ANSI SQL" 统一改为 "标准 SQL" |
| 2026-11-28 | 旧 `format::plan` 与 `translate` 的选区处理语义不同（format 吸附到完整语句，translate 只 clamp） | 新实现照旧保留：`plan` 吸附，`transpile` 只 clamp | 格式化按语句重排，切断语句会破坏结果；转译（`transpile_report`）是逐 token 改写，切在语句中间不会丢结构 | 两份语义都在测试里固定（`selection_is_expanded_*` / `transpile_selection_leaves_outside_bytes_untouched`）；若 M5 交互要求统一，需先改 `transpile` 并补"半句转译"测试 |
| 2026-11-28 | 设计 §10.5 `sql/format.rs` 预算 300 | 实际 349（+49） | 一个文件同时承担"设置值→引擎选项"的夹取与回退、格式化计划（吸附/钳制/光标映射）、转译计划（目标列表/说明/时间格式）三件事；拆开会让"选区吸附→切片→拼回→映射光标"的上下文分裂到两个文件 | 责任仍是单一（"把用户的格式化/转译意图变成可执行计划"）；门禁 ⑦ 阈值 500 未触及；若再涨先拆 `format/selection.rs`（吸附 + 偏移映射） |
| 2026-11-28 | 计划 M2-6 把 `notebook/kernel.rs`(205 行) 记为 kernel 的来源 | 实测该文件是**端口 + 解析策略**（`KernelsPort` / `kernel_language_of` / `resolve_kernel`，221 行）；ZMQ 四通道客户端在 `crates/kernel/src/session.rs`（1,252 行，`KernelSession`） | 计划按 editor crate 内部找来源，没往上追一层依赖 | `services/kernel/mod.rs` 只保留解析策略 + 薄客户端；ZMQ / 签名 / connection file 仍归 `crates/kernel`，**不复制第二份客户端** |
| 2026-11-28 | 设计 §10.5 写 `kernel/mod.rs` 是「Jupyter 客户端封装（zmq / 注入实现）」 | 实际依赖 `rds_kernel::KernelSession`（已是客户端），本文件只做启动 / 执行 / 中断 / 收尾的适配与错误翻译 | 再包一层 ZMQ 会与 `crates/kernel` 分叉（两处超时、两处进程清理） | 设计 §10.5 需改述为「会话适配 + 解析策略」；M3 `backend/kernel.rs` 在此之上做编排 |
| 2026-11-28 | 设计把 `KernelPort` 作为 services 的产出 | M2-6 **不实现** `KernelPort`（`list` / `restart`） | `restart` 需要活的会话句柄，而会话生命周期归 M3 runtime（`backend/kernel.rs`）；此时硬实现只能返回"没有在运行" | 菜单快照由宿主（M5 适配层）把 `detect_kernels()` 的结果注入；`restart` 留给运行期后端 |
| 2026-11-28 | 旧实现对 `interrupt_mode = signal` 的内核仍发 control 通道 `interrupt_request` | 新实现：signal + Windows → 返回 `InterruptPlan::Restart` 并带可读提示（"没有标准 SIGINT 投递方式…请重启内核"），**不发无效请求** | 旧行为在 Windows 上表现为"中断按钮点了没反应"，源码注释也承认是已知限制 | 调用方契约写进 `KernelClient::interrupt` 文档：拿到 `Restart` 先展示提示、再 shutdown/start；M5 需接一条"重启内核"命令，否则按钮变成只出提示 |
| 2026-11-28 | M2-4 提交后 `CatalogCache::CacheEntry.generation` 只写不读（lib warning） | 补 `generation_of(conn_id)` 读取口 + 一条测试断言 | 代际是写回判据的核心数据，字段存在却没人读说明缺一个对外查询（"我手里这份和缓存里是不是同一次载入"） | warning 清零；`tests/sql_completion.rs` 在 `commit` 后断言代际一致 |
| 2026-11-28 | 计划 M2-7 来源写 `exec/env.rs`(217) + `exec/preflight.rs`(334) | 实测 `exec/env.rs`(239) 是 **Env 模型 + `EnvPort`**（`EnvKind`/`Environment`/`ScriptRequest`/`ScriptOutcome`，没有任何进程代码）；`exec/preflight.rs`(365) 是**SQL 联邦预检**（`CatalogFact`/`Facts`/`check`，与进程无关）；真正的启动/收流/树杀在 `ports/editor_env.rs::run_script_process` | 计划按"文件名像进程"归组，未逐文件核实职责（与 M2-5/M2-6 同一类错配） | `process/mod.rs` 只承接生效的进程机制；`exec/env.rs` 的 Env 模型与 `ports/editor_env.rs` 的版本探测部分（`parse_version_line`/`probe_version`）留给 M2-8 |
| 2026-11-28 | 设计把 spawn + 收流 + 退出码同时写在 `services/process/mod.rs`(320) 与 `runtime/backend/process.rs`(380)、树杀写在 `runtime/backend/process/job.rs`(260) | 机制（spawn / 收流 / 退出码 / 终止）全部落 `services/process/{mod,job}`；runtime 只保留编排与事件归一 | 门禁 ② 白名单里 runtime 只能依赖 `editor_model` + `tokio`/`tokio-util`，runtime 根本调不到 services；若两边各写一份 spawn/taskkill，argv 与超时口径必然分叉（旧代码已在 `ports/editor_env.rs` 与 `exec/runner.rs` 各有一份） | M3 `backend/process.rs` 退化为"事件归一 + 认领失败原因"（或直接由 services 暴露一个 `ExecBackend` 实现、app 注入），`backend/process/job.rs` 不落地；设计 §10.4/§10.5 需按此改述 |
| 2026-11-28 | 设计 `backend/process/job.rs` 写「Windows Job Object 杀进程树」 | 实际用 `taskkill /PID <pid> /T /F` | Job Object 要 `CreateJobObjectW` + `AssignProcessToJobObject` + 句柄继承设置（`windows` crate + unsafe），而 services 现有依赖面没有该 crate；旧实现（`ports/editor_env.rs::run_script_process`）也是 taskkill，且本轮实测有效 | 机制单一来源、无 unsafe；代价是依赖外部命令：`taskkill` 不在 PATH 时降级为"只杀直接子进程"并在 `KillReport` 里写明残留 |
| 2026-11-28 | 树杀测试只断言"外层进程退出了" | 断言改为"孙进程停止写 `beat.txt`"（外层 `cmd` 起孙进程 `cmd` 循环追加，杀前字节数 >0，杀后 2.5s 不变）；并做反证：把 taskkill 分支改成直接返回失败 → 测试在 `kill.succeeded` 处失败 | "外层退出"不能证明树被杀（旧实现"杀了解释器、子进程还在"正是这样漏的） | 测试真能区分两种行为；反证探针跑出的失败信息留档（`.rds/tmp/probe_m27b.txt`） |
| 2026-11-28 | 杀进程后"补读残余输出"直接 `await` 到底 | 加 `DRAIN_GRACE = 500ms` 宽限 | 反证探针时孙进程持续存活并继承 stdout 写端 → `copy` 永远等不到 EOF，`process::run` 不返回（首次探针表现为测试进程 588s 才退出，靠外部 `taskkill` 才解开） | 树没杀干净时最多多等 500ms 就返回已收到的字节，不把界面挂死在"清理输出"；测试侧残留孙进程仍需手动清理 |
| 2026-11-28 | 验收写"退出码/编码正确" | M2-7 只保证"退出码正确"与"是否含非 UTF-8 字节如实标记"；GBK 等实际解码不做 | 编码探测/解码是 `fs/encoding.rs` 的职责（M2-8），services 没有 `encoding_rs` 之外的判据来源；在进程层硬猜编码会与文件层两套口径 | Windows 上 GBK 输出会显示替换符 + `stdout_non_utf8=true`（UI 提示"编码可能不是 UTF-8"），不静默乱码；M2-9 起由 `fs::encoding::decode_bytes` 承担真解码 |
| 2026-11-28 | 设计 §10.5 的 `fs/mod.rs`(320) 含"打开 / 保存 / 另存为（`rfd` 等）" | `fs/mod.rs` 只做读 / 写 / 外部修改检测（131 行）；原生文件对话框（`rfd`）整个移出 services，留 M5 `app/editor_adapter` | 把 `rfd 0.17` 加进 services 会拉 `windows-sys 0.61.2` 全 feature 编译，本机 `rustc` 直接崩：`error: could not compile windows-sys (lib)` + `STATUS_STACK_BUFFER_OVERRUN` / alloc error（当时 Available Physical 5,476 MB、In Use 28,328 MB）。对话框本属宿主层职责（窗口 + 用户交互），services 不应依赖 GUI | services 依赖面去掉 `rfd`（门禁白名单仍保留 `rfd` 项，M5 也不在 services 用）；`cargo check` 26.15s 通过、warning 0；`fs/mod.rs` 因此从 320 行降到 131 行 |
| 2026-11-28 | 设计 §10.5 的 `process/env.rs` 预算 340 行 | 实际 396（+56） | 除内置三档与解析外，还必须容下：候选回退（`python` 是 Windows Store 桩 → 回退 `py`，回退后版本只探一次）、内核解释器优先、自定义行的增删改五条拒绝判据及各自文案、`installed_builtins` | 责任仍单一（"环境目录：探测结果 → 可执行命令"）；门禁 ⑦ 阈值 500 未触及；探测注入回调，测试不因本机装没装 python 而变色 |
| 2026-11-28 | 旧 `ports/editor_env.rs` 持 `SystemEnvPort`（自带 `RefCell` 缓存 + `Option<ScriptEnvStore>` 落库） | 新实现只留 `EnvCatalog`（纯判据 + 内存快照），存储与写库由宿主（M5）承担，`discover` 接收 `&[CustomEnvRow]` 只读行 | services 层持有可写存储会把"谁能改环境"这件事藏进一个端口后面；旧实现里 `RESOLVED_ENVS: OnceLock<Mutex<…>>` 全局表也是同一问题的补丁（执行器绕过端口直接读全局） | `EnvCatalog::store` 只在内存里换记录并同步 `resolved`；宿主每次增删改前先读库、改完重新 `discover`（或 `store`）即可，运行期解析始终只有一个入口 |
| 2026-11-28 | `process/mod.rs` 的私有收尾枚举取名 `Outcome` | 改名 `Terminal`（`Finished`/`TimedOut`/`Cancelled`） | M2-9 的冻结类型扫描把它抓了出来：与 model 的 `result::Outcome` 同名，在 services 里说 "Outcome" 会同时指两个东西 | 纯私有 helper，公开面无变化；M2-9 扫描因此零命中 |
| 2026-11-28 | 计划 M2-9 判据只写"同一 DTO 两份即失败" | 落成"源码扫描（冻结 24 个名字）+ 编译期类型同一性 + 端口签名对齐"三层，并做反向证明（植入重复定义 → 判红） | 只有编译期断言抓不到"私有同名类型"（如上面的 `Outcome`）；只有扫描抓不到"签名漂移"（同名不同形状） | M5 起新增冻结类型时要把名字加进 `FROZEN_TYPES`；扫描是词法级，`macro_rules!` 里生成的类型抓不到（当前 services 无此用法） |
| 2026-11-28 | M0 骨架写 runtime 依赖 `tokio.workspace = true`（继承 `features = ["full"]`） | runtime 改为直接声明 `tokio = { version = "1.54.1", default-features = false, features = ["rt","sync","time"] }` | 本机可用物理内存 2.4GB 时编 full 的 tokio，rustc 直接 OOM（`memory allocation of 1867792 bytes failed`，日志 `.rds/tmp/test_m31.txt`） | 门禁 ② 依赖方向不变（仍是 editor_model + tokio）；app 侧仍用 workspace 的 full，整图构建取并集，宿主能力不削减；tokio 升版时这两处要同步 |
| 2026-11-28 | 契约 `ExecEvent` 有 `Chunk`（边跑边出输出），M3-1 应能发 | M3-1 只发 `Started` / `Finished`：`ExecBackend::run` 只交 `Envelope`，没有任何途中输出载体 | 加载体要改冻结面（`contract::exec` 23 文件之一）：请求或后端需带一个 sink；不改就只能跑完一次性交付 | **能力缺口已开**：进程 / 内核的实时 stdout 在 M3-1 形态下拿不到；M3-3（事件归一）前需拍板二选一：① 给 `ExecBackend` 加 `run_with(request, sink)`（追认冻结偏离）；② 由宿主把 sink 装进后端构造（runtime 与 services 都看不到同一个类型，需第三个共享 crate）。**未拍板前不擅自改冻结面** |
| 2026-11-28 | 假后端按惯例放 `tests/` 或 `#[cfg(test)]` | 放 `runtime/src/testing.rs`（lib 内公开） | 集成测试看不到 `cfg(test)` 里的项，而 M3-8 的 L2 矩阵要反复造不同形状的假后端；`tests/` 内每个文件各自定义一份会漂 | 生产面多一个 `pub mod testing`（无 IO、不碰连接，只在测试与装配冒烟里用）；门禁 ⑦ 责任头已写；若将来要用 feature 门控，M5 装配时再议 |
