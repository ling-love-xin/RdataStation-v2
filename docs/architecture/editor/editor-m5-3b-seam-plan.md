# M5-3b 迁移计划：workbench 切走旧 editor（接缝先行）

状态：步 1（插座）已落地；步 2–4 未开工。M5-3 整体**未完成**（`rds-editor` 仍在 workbench 依赖里）。
依据：v3 设计 §10.1（编辑器对外只有 `rds-app` 一个入口）、`tools/editor-gates.ps1` ② 之三（`use editor_{model,ui,runtime,services}::` 只许出现在 `crates/app`）。

## 1. 实测事实（2026-11-28）

workbench 对旧 `editor` crate 的引用：**156 行 / 25 文件**（`src` 96 行 / `tests` 60 行）。

| 文件 | 行数 | 主要类别 |
| --- | ---: | --- |
| `src/view/lifecycle.rs` | 38 | A/C/D/E/F（装配 + 打开文档 + 文档 I/O） |
| `tests/editor_exec_real.rs` | 36 | A/D/E（执行与会话真机测试） |
| `src/services/mod.rs` | 20 | C（16 个端口 re-export + `result_service`） |
| `tests/insight_editor_entry.rs` | 9 | B/A |
| `tests/editor_session_real.rs` | 8 | A/D |
| `src/components/editor_host.rs` | 8 | A（`EditorHost` / `FederatedSourcePort` 的宿主实现） |
| `src/panels/shared.rs` | 5 | D（`ReadOnly` 字段） |
| `src/components/scratchpad_host.rs` | 3 | A/D |
| `src/view/render.rs` | 3 | B（三个命令监听） |
| `src/components/project_host.rs` | 3 | A/D |
| `src/view/workspace.rs` | 3 | A/B |
| 其余 14 个文件 | 各 1–2 | B/D/F |

类别口径：

- **A 数据面**：`shared::EditorShared`（文档真源 / 未保存草稿 / 回执 / 执行绑定）。
- **B 宿主 UI**：`view::host::EditorHostPanel`、`view::history::HistoryView`、`quick_open::model`、`commands::{OpenDocument,CloseDocument,SaveDocumentAs}`。
- **C 端口装配**：`ports::editor_*` 16 项 + `ports::result_service`（`services/mod.rs` 只 re-export，`attach` 调用在 `lifecycle.rs::assemble`）。
- **D 文档 I/O 与会话**：`persist::{load,open_file,open_file_read_only}`、`mode::resolve_mode`、`session::*`、`store::ResultEntry`。
- **E 执行类型与常量**：`execution::{SEGMENT_ROWS,RunOptions,ExecTarget,ResultPlacement,SourceAction}`、`env::{ScriptRequest,ScriptNote}`。
- **F 文档模型与诊断**：`model::{DocumentId,EditorMode,ReadOnly}`、`diagnostics::site_in_document`、`format::dialect_of`。

## 2. 接缝契约（已落地：`crates/workbench/src/editor_seam.rs`）

工作台**不 import 任何 editor crate**，只用两种类型：

- 不透明钥匙 `DocKey(String)`（工作台只比较 / 展示，不解析）；
- `gpui_kit` 自己的 `AnyElement` / `Window` / `App`。

```rust
pub struct DocumentFace { pub key: DocKey, pub title: String, pub dirty: bool, pub read_only: bool }
pub type PanelFactory = Rc<dyn Fn(&mut Window, &mut App) -> AnyElement>;

pub trait EditorGateway {
    fn documents(&self) -> Vec<DocumentFace>;
    fn active(&self) -> Option<DocKey>;
    fn panel(&self, key: &DocKey) -> Option<PanelFactory>;
    fn open_query(&self, sql: &str, run: bool, conn: Option<&str>, window: &mut Window, cx: &mut App) -> Result<DocKey, String>;
    fn open_file(&self, path: &Path, read_only: bool, window: &mut Window, cx: &mut App) -> Result<DocKey, String>;
    fn append_sql(&self, snippet: &str, window: &mut Window, cx: &mut App);
    fn focus(&self, key: &DocKey, cx: &mut App);
    fn close(&self, key: &DocKey, cx: &mut App) -> Result<(), String>;
}
```

插座：`Shared::editor_gateway: GatewaySlot`，装配期由 `rds-app` 调 `Shared::install_editor_gateway`；未装时全部动作静默为空（中央内容区显示空态）。与既有 `Shared::editor_bridge`（连接对话框的两个闭包）同一手法。

契约口径：

1. `panel(key)` 的闭包捕获**实体句柄**，调用时只做 `update` + `into_any_element`，不得每次 new 视图（否则 tab 切换会丢光标 / 折叠 / 选区）。
2. `open_*` 的失败原因必须是可直接展示的中文串（工作台不解释错误码）。
3. `documents()` 是只读快照，内部不得做 I/O（render 路径每帧调用）。

## 3. 四步增量与判据

| 步 | 内容 | 判据 |
| --- | --- | --- |
| **b1**（已完成） | 插座 + 契约 + 6 条单元测试（`Shared` 装/取/替换、克隆共享、`panel` 只认已知钥匙、`DocKey` 比较、对象安全） | `cargo check -p rds-workbench` 通过；`cargo test -p rds-workbench --lib editor_seam` 6 passed |
| **b2**（已完成，`2d4db7ff`） | `rds-app` 实现 `AppEditorGateway`：持 `EditorAdapter`（M5-2）+ 文档→`Entity<EditorView>` 表；`open_*` 落 adapter，`panel()` 返回捕获实体的闭包 | 6 条窗口级测试：打开给钥匙与活动指针 / 空查询复用同一钥匙 / 文件只读位如实上报 / 追加只按需补换行 / 关闭摘文档与面板 / 未知钥匙不给面板且关闭回错；反证（文件只读位改成恒 false → 单红） |
| b3 | 逐类替换（顺序 F → D → E → A → C → B）：每类一次 commit，替换后 workbench 旧引用递减且 `cargo test -p rds-workbench -j 1` 保持绿 | 每类替换前后 `editor::` 行数记录在台账；测试数不减 |
| b4 | `crates/workbench/Cargo.toml` 摘掉 `editor` 依赖；门禁 ② 增加「workbench 不得依赖旧 editor」断言 | `cargo tree -p rds-workbench` 无 `rds-editor`；`tools/editor-gates.ps1` 8/8（含新断言则 9/9） |

顺序理由：F/D/E 是纯类型与 I/O，风险最低；A 是数据面，牵动草稿箱与未保存拦截；C 是 16 个端口实现，需要 `Ports` 落地（M5-1/M5-2 已备）；**B 排最后**，因为 `HistoryView`、命令监听、面板挂载在新 UI 里尚无对应物（M4 只落了 `quick_open` 的数据面），必须先由 M5 后续增量补齐，否则 b4 无法摘依赖。

## 4. 仍未决（写进台账，不在这里猜）

1. **B 类的替代物**：`HistoryView`（右栏历史面板）与 `commands::{OpenDocument,CloseDocument,SaveDocumentAs}` 的监听落在新 `editor_ui` 还是 app 装配层，需要一次单独设计（牵涉 dock 与全局键位，M5-4 有重叠）。
2. **执行常量归属**：`SEGMENT_ROWS` / `RunOptions` / `ExecTarget` 等目前在旧 crate 的 `execution` 模块；b3 前要定「迁 `rds-editor-model` 常量」还是「由 adapter 转出为 workbench 可用形态」——前者改冻结面，后者多一层翻译。
3. **未保存拦截**：`Shared::project_ui` 的只读/未保存判定当前读 `EditorShared` 的在途状态；A 类替换时必须先给 `EditorGateway` 补一个「未保存文档清单」读口（本轮未加，避免空接口）。

## 5. 本轮验证

- `cargo check -p rds-workbench --offline -j 1`：通过（`rds-workbench` 重编译，无新增告警）。
- `cargo test -p rds-workbench --lib --offline -j 1 editor_seam`：6 passed。
- `pwsh -NoProfile -File tools/editor-gates.ps1`：8/8 PASS（文件数见台账）。
