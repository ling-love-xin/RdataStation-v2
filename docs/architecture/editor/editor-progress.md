# 编辑器模块开发进度台账

> 口径：任务完成即更新本表（同一 commit 内），证据只写「命令 + 结果摘要」，不写结论性措辞。
> 计划：`editor-dev-plan-2026-11.md`；设计：`editor-design-optimal-2026-11.md`。

## 进度

- 任务完成率：**0 / 57**
- 能力矩阵：**✅ 0 / 65**（基线：现状 ✅39 / ⚠️13 / ⬜10 / ⓘ3）
- 当前阶段：**M0 未开始**
- 下一个任务：M0-1 建四 crate 骨架与 workspace 注册

## 任务台账

| ID | 任务 | 状态 | commit | 证据 | 日期 |
|---|---|---|---|---|---|
| M0-1 | 建 4 个 crate 目录与清单，注册进 workspace | 未开始 | — | — | — |
| M0-2 | `model/lib.rs` 空模块树 + 头注释约定 | 未开始 | — | — | — |
| M0-3 | L5 门禁脚本（7 条断言） | 未开始 | — | — | — |
| M0-4 | 命令表与验收说明 | 未开始 | — | — | — |
| M1-1 | `ids` + `doc` + `store` | 未开始 | — | — | — |
| M1-2 | `spec` + `spec/preset` | 未开始 | — | — | — |
| M1-3 | `session`（SessionBind/ExecTarget/Presentation） | 未开始 | — | — | — |
| M1-4 | `cell` + `.rdsnote` schema | 未开始 | — | — | — |
| M1-5 | `text`（偏移/行列/选区规范化） | 未开始 | — | — | — |
| M1-6 | `fold` + `indent` | 未开始 | — | — | — |
| M1-7 | `command` + `lang`（profile / registry） | 未开始 | — | — | — |
| M1-8 | `contract`（exec / lsp / svc） | 未开始 | — | — | — |
| M1-9 | `result` + `limits` + `diff` | 未开始 | — | — | — |
| M1-10 | L1 测试套 + 契约冻结 | 未开始 | — | — | — |
| M2-1 | `lsp/client` + `positions` + `caps` | 未开始 | — | — | — |
| M2-2 | `lsp/launch` + 池化（`Off` 语义） | 未开始 | — | — | — |
| M2-3 | `sql/channel` + `executor` + `federation` | 未开始 | — | — | — |
| M2-4 | `sql/metadata` + `completion` | 未开始 | — | — | — |
| M2-5 | `sql/format`（格式化 + 转译） | 未开始 | — | — | — |
| M2-6 | `kernel`（客户端 + protocol） | 未开始 | — | — | — |
| M2-7 | `process` + `job`（Windows 树杀） | 未开始 | — | — | — |
| M2-8 | `process/env` + `fs` | 未开始 | — | — | — |
| M2-9 | L4 契约一致性测试 | 未开始 | — | — | — |
| M3-1 | `ExecService` 骨架 + `FakeBackend` | 未开始 | — | — | — |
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
| M0 | — | — | 未开始 | — | — |
| M1 | — | — | 未开始 | — | — |
| M2 | — | — | 未开始 | — | — |
| M3 | — | — | 未开始 | — | — |
| M4 | — | — | 未开始 | — | — |
| M5 | — | — | 未开始 | — | — |
| M6 | — | — | 未开始 | — | — |
| M7 | — | — | 未开始 | — | — |

## 偏离记录

> 记录任何「没按计划做」的项：日期、原计划、实际、原因、影响（是否改计划）。

| 日期 | 原计划 | 实际 | 原因 | 影响 |
|---|---|---|---|---|
| — | — | — | — | — |
