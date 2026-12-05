// 责任: 编辑器面板的**动作类型**——键位（`crates/app`）与命令标签（`body::edit_commands`）
// 之间唯一的翻译层。
// 只声明类型与 `TAG` 常量，不含任何行为：动作按下后一律交给 `EditView::handle(tag)`，
// 分派表仍然只有 `body::edit_commands::route` 一份（这里不复制路由，也不判可点性）。
//
// 边界：只收 `editor` 面板的文档命令（= `panel::dispatch::HANDLED` 去掉结果集专属的
// `result.export`，条数以 `ALL` 为准，不在此处写死数字）。结果网格 / 结果面板的动作随
// 结果集切片搬——这里提前声明就会出现 "动作在、没人接" 的空壳。键位的实际注册仍在
// `crates/app`（唯一注册点）。
//
// 例外（文件末尾）：`AlignSelection` / `AlignCustom` 是**右键菜单的载荷动作**，不是文档命令
// ——没有命令标签、没有键位、不进 `ALL`，理由写在那两条的注释里。
//
// 命名空间是 `editor_ui`：动作名与旧 `editor::*` 不同，所以**同一份键位表不能同时绑两套**
// （否则一个键触发两次）。键位表换到本命名空间的时机是"用户入口切到新栈"那一刀，
// 本层只保证"动作到了新栈有人接"。

use gpui_kit::*;

/// 声明一个文档命令动作：类型（`actions!` 生成）+ 它对应的命令标签。
///
/// 为什么动作自带 `TAG`：`on_action` 只认具体类型，处理器要拿到字符串标签才能进分派表；
/// 把字符串钉在类型上，就不存在"处理器里手抄一份标签、抄错了没人发现"的可能。
macro_rules! doc_action {
    ($name:ident => $tag:literal) => {
        actions!(editor_ui, [$name]);

        impl $name {
            /// 本动作对应的命令标签（`body::edit_commands::route` 认识的字符串）
            pub const TAG: &'static str = $tag;
        }
    };
}

// 保存当前文档
doc_action!(SaveDocument => "doc.save");
// 另存为
doc_action!(SaveDocumentAs => "doc.save-as");
// 打开文件
doc_action!(OpenDocument => "doc.open");
// 关闭当前面板（宿主移除）
doc_action!(CloseDocument => "panel.close");
// 行注释开关（文本改写，面板内完成）
doc_action!(ToggleComment => "edit.toggle-comment");
// 格式化
doc_action!(FormatDocument => "edit.format");
// 执行当前语句 / 选区
doc_action!(ExecuteSql => "run.execute");
// 执行全部
doc_action!(ExecuteAll => "run.execute-all");
// 执行当前语句（忽略选区）
doc_action!(ExecuteCurrent => "run.execute-current");
// 执行选区（空选区拒绝）
doc_action!(ExecuteSelection => "run.execute-selection");
// 在新结果标签中执行
doc_action!(ExecuteNewSet => "run.execute-new-set");
// 分批执行（整篇按语句切开、逐条提交，每条各占一个结果集）
doc_action!(ExecuteBatch => "run.execute-batch");
// 执行计划（EXPLAIN，前缀按连接方言在网关拼）
doc_action!(ExplainPlan => "run.explain");
// 插入模板（弹出模板选择器，选中后写进文档并把 `{table}` 选中）
doc_action!(InsertTemplate => "edit.insert-template");
// 打开历史面板
doc_action!(ShowHistory => "view.history");
// 执行脚本
doc_action!(RunScript => "run.script");
// 手动触发补全（内核动作）
doc_action!(TriggerCompletion => "edit.complete");
// 签名帮助
doc_action!(SignatureHelp => "lsp.signature-help");
// 函数手册
doc_action!(FunctionManual => "help.function-manual");
// 打 / 摘书签
doc_action!(ToggleBookmark => "nav.toggle-bookmark");
// 下一个书签
doc_action!(NextBookmark => "nav.next-bookmark");
// 上一个书签
doc_action!(PrevBookmark => "nav.prev-bookmark");
// 写 / 改书签说明
doc_action!(BookmarkNote => "nav.bookmark-note");
// 书签管理器（列表 + 搜索 + 双击跳转 / 改说明 / 删除）
doc_action!(BookmarkManager => "nav.bookmark-manager");
// 下一个单元格（分析模式：整篇按 `# %%` 切；其它形态是无声的空操作，见 `view::cells`）
doc_action!(NextCell => "nav.next-cell");
// 上一个单元格
doc_action!(PrevCell => "nav.prev-cell");
// LSP 开关
doc_action!(ToggleLsp => "lsp.toggle");
// 列血缘（光标所在列的来源链；静态分析，对话框由宿主开）
doc_action!(ShowLineage => "sql.lineage");
// SQL 资源预览（语句引用的表 / CTE / 列；静态分析，对话框由宿主开）
doc_action!(ShowResources => "sql.resources");
// 解释计划（本地逻辑算子图；静态分析，不是源库 EXPLAIN，对话框由宿主开）
doc_action!(ShowPlan => "sql.explain");
// 方言转译（预览窗由宿主开：选目标方言 → 只读预览 → 确认后整篇替换，一个 undo）
doc_action!(TranslateSql => "sql.translate");
// 事务开关（刀 9）：不在事务里就 BEGIN，在就 COMMIT；落点在 `app::editor_gateway::Entry`
doc_action!(TxAutoCommit => "sql.tx");
// 停止执行（刀 D-6）：请求中断在飞的那条 + 停掉「全部运行」的排程；落点同上
doc_action!(StopExecution => "run.cancel");
// 遇错即停（刀 D-8）：开关批量执行的失败策略；状态位由宿主回读（`UiState::stop_on_error`）
doc_action!(StopOnError => "run.toggle-stop-on-error");
// 折叠 / 展开光标所在块（刀 D-10）：折叠态在内核，命令只转手
doc_action!(FoldToggle => "view.fold-toggle");
// 展开光标所在块
doc_action!(FoldUnfold => "view.fold-unfold");
// 全部折叠 / 全部展开（按内核登记的候选）
doc_action!(FoldAll => "view.fold-all");
doc_action!(UnfoldAll => "view.unfold-all");

// ===== 右键菜单的载荷动作（**不是文档命令**，不进 `ALL`）=====
//
// `ALL` 是"文档命令清单"：每条都有命令标签、都进 `body::edit_commands::route` 的分派表，
// 条数有断言（`tests/edit_commands.rs`）。下面两条只在编辑器右键菜单里出现一次：
// 一条把用户选的分隔符带到面板（载荷是运行期输入，做成 `tag` 就得把"哪些命令存在"变成
// 运行期字符串），一条只是打开状态栏那格浮层。所以它们**刻意**不进 `ALL`、也没有键位，
// 落点直接在 `panel::view::EditorView::apply_align` / `set_status_popup`。

/// 右键菜单选了一个分隔符：带着它对齐当前选区
#[derive(Clone, Debug, PartialEq, Eq, gpui_kit::Action)]
#[action(namespace = editor_ui, no_json)]
pub struct AlignSelection {
    /// 要对齐用的分隔符原文（`=` / `AS` / `,`；面板那条入口不经这个动作）
    pub separator: String,
}

/// 右键菜单「自定义分隔符…」：打开状态栏那格「对齐」浮层（全仓只有这一种浮层形态）
#[derive(Clone, Debug, PartialEq, Eq, gpui_kit::Action)]
#[action(namespace = editor_ui, no_json)]
pub struct AlignCustom;


/// 本层声明的全部动作标签（顺序 = 声明顺序）
///
/// 作用：让"声明的动作"与"命令分派表"闭合（`tests/panel_view.rs` 断言双向包含），
/// 而不是靠人眼看两处清单。
pub const ALL: &[&str] = &[
    SaveDocument::TAG,
    SaveDocumentAs::TAG,
    OpenDocument::TAG,
    CloseDocument::TAG,
    ToggleComment::TAG,
    FormatDocument::TAG,
    ExecuteSql::TAG,
    ExecuteAll::TAG,
    ExecuteCurrent::TAG,
    ExecuteSelection::TAG,
    ExecuteNewSet::TAG,
    ExecuteBatch::TAG,
    ExplainPlan::TAG,
    InsertTemplate::TAG,
    ShowHistory::TAG,
    RunScript::TAG,
    TriggerCompletion::TAG,
    SignatureHelp::TAG,
    FunctionManual::TAG,
    ToggleBookmark::TAG,
    NextBookmark::TAG,
    PrevBookmark::TAG,
    BookmarkNote::TAG,
    BookmarkManager::TAG,
    NextCell::TAG,
    PrevCell::TAG,
    ToggleLsp::TAG,
    ShowLineage::TAG,
    ShowResources::TAG,
    ShowPlan::TAG,
    TranslateSql::TAG,
    TxAutoCommit::TAG,
    StopExecution::TAG,
    StopOnError::TAG,
    FoldToggle::TAG,
    FoldUnfold::TAG,
    FoldAll::TAG,
    UnfoldAll::TAG,
];
