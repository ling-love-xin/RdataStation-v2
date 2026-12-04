// 责任: SQL 语义供给在宿主侧的落地——把 `editor_services::sql::hint` 的两个纯函数包成内核认识的
//       provider（`HoverProvider` / `CodeActionProvider`），加上补全与跳转定义（`SqlCompletionProvider` /
//       `SqlJump`，见各自文件），并在文档方言变化时换一份。
//
// 为什么在 app 而不在 ui / services：
//   - provider 的返回类型是 `lsp_types`（内核口径）；`editor_ui` 按门禁 ② 只依赖
//     `editor_model + gpui-kit`，`editor_services` 不碰 GPUI——只有装配层两头都引得到。
//   - 本层不重算语义：来源行与改写全文都由 `sql::hint` 给，这里只做类型搬运与装机。
//
// 行为口径（与旧栈 `lsp/sql_hover.rs` + `language_service/face_actions.rs` 对齐）：
//   - 悬停：鼠标停一会儿（内核 150ms）→ 取光标所在标识符 → 补一行「来源」；
//   - 动作：`ToggleCodeActions`（右键 / 快捷键）→ 光标所在语句能否把 WHERE 下推进子查询；
//     选中后**整篇替换**一次，落在 `replace_all` 上——用户一次撤销就回退，不撕成多段；
//   - 跳转定义：只给 `LocationLink`，落点由宿主经 `show_document` 钩子接（导航树定位）；
//     没有落点（无绑定连接）就干脆不装——悬停出一条点了没反应的下划线是坏体验；
//   - 两个设置开关在 `sql::hint` 里读，这里不重复判。

use std::ops::Range;
use std::rc::Rc;

use editor_services::sql::hint;
use editor_ui::panel::EditorView;
use gpui_kit::component::input::{CodeActionProvider, EditorState, HoverProvider, Rope};
use gpui_kit::{App, Entity, SharedString, Task, Window};
use lsp_types::{CodeAction, CodeActionKind, Hover, HoverContents, MarkupContent, MarkupKind};
use rds_sql::SqlDialect;

use crate::sql_completion::{CatalogSource, SqlCompletionProvider};
use crate::sql_jump::{self, JumpSink, SqlJump};
use crate::sql_semantic::SqlSemantic;

/// 供给层在 code action 列表里的身份（换方言时按它替换，不重复登记）
const PROVIDER_ID: &str = "rds-sql";

/// SQL 供给层：按文档方言回答「悬停来源」与「谓词下推」
struct SqlSupply {
    dialect: SqlDialect,
}

impl HoverProvider for SqlSupply {
    fn hover(
        &self,
        text: &Rope,
        offset: usize,
        _window: &mut Window,
        _cx: &mut App,
    ) -> Task<anyhow::Result<Option<Hover>>> {
        let sql: String = text.chars().collect();
        let markdown = hint::hover_scope_markdown(&sql, offset, self.dialect);
        Task::ready(Ok(markdown.map(|value| Hover {
            contents: HoverContents::Markup(MarkupContent {
                kind: MarkupKind::Markdown,
                value,
            }),
            // 不给范围：内核自己用 `word_range` 画悬停下划线，那是它更准的口径
            range: None,
        })))
    }
}

impl CodeActionProvider for SqlSupply {
    fn id(&self) -> SharedString {
        SharedString::from(PROVIDER_ID)
    }

    fn code_actions(
        &self,
        state: Entity<EditorState>,
        range: Range<usize>,
        _window: &mut Window,
        cx: &mut App,
    ) -> Task<anyhow::Result<Vec<CodeAction>>> {
        let sql = state.read(cx).value().to_string();
        let plan = match hint::pushdown_plan(&sql, range.start, self.dialect) {
            Ok(Some(plan)) => plan,
            // 开关关闭 / 解析失败 / 无可下推：列表留空，内核自己会把菜单关掉
            _ => return Task::ready(Ok(Vec::new())),
        };
        let action = CodeAction {
            title: plan.title().to_string(),
            kind: Some(CodeActionKind::REFACTOR),
            // 改写全文放进 `data`：`perform_code_action` 才拿得到，且不必编一个假 uri 造 WorkspaceEdit
            data: Some(serde_json::json!({ "replacement": plan.replacement })),
            ..Default::default()
        };
        Task::ready(Ok(vec![action]))
    }

    fn perform_code_action(
        &self,
        state: Entity<EditorState>,
        action: CodeAction,
        _push_to_history: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> Task<anyhow::Result<()>> {
        let replacement = action
            .data
            .as_ref()
            .and_then(|data| data.get("replacement"))
            .and_then(|value| value.as_str())
            .map(str::to_string);
        if let Some(replacement) = replacement {
            // 走 `replace_all`：进撤销栈，用户一次撤销回退整次改写
            state.update(cx, |state, cx| state.replace_all(replacement, window, cx));
        }
        Task::ready(Ok(()))
    }
}

/// 把供给层装到文档内核上（`None` = 非 SQL 文档 → 只清不装）
///
/// 重复调用是幂等的：先摘掉同名 provider 再装，方言切换与语言切换都走这一个入口，
/// 不会在列表里叠出第二份。`catalogs` 是补全的候选目录来源——宿主没给（无绑定连接的
/// 实现方）就只装悬停与动作、补全弹层不弹：**如实降级，不假装有元数据**。
/// `jump` 是跳转定义的落点（导航树定位）——`None` 时同样不装：一条点了没反应的下划线
/// 比没有更糟。
pub fn install_sql_supply(
    view: &Entity<EditorView>,
    dialect: Option<&SqlDialect>,
    catalogs: Option<CatalogSource>,
    jump: Option<JumpSink>,
    cx: &mut App,
) {
    let state = view.read(cx).editor_state(cx);
    state.update(cx, |state, cx| {
        let lsp = state.lsp_mut();
        lsp.completion_provider = None;
        lsp.hover_provider = None;
        lsp.definition_provider = None;
        lsp.semantic_tokens_provider = None;
        lsp.show_document = None;
        lsp.code_action_providers
            .retain(|provider| provider.id().as_ref() != PROVIDER_ID);
        let Some(dialect) = dialect else {
            // 摘供给层之后必须刷一次：内核的语义 token 与文档色是**缓存**，不刷会留着旧色块
            // （`InputBaseState::refresh` 的文档就是这么写的：运行时改 provider 要显式刷）
            state.refresh(cx);
            return;
        };
        if let Some(catalogs) = catalogs.clone() {
            lsp.completion_provider = Some(Rc::new(SqlCompletionProvider::new(catalogs.clone())));
            // 语义高亮与跳转同一份目录快照：目录变了就整篇重算（内核 100ms debounce + 全文档拉取）
            lsp.semantic_tokens_provider = Some(Rc::new(SqlSemantic::new(catalogs.clone())));
        }
        // 跳转要目录（目标取目录真实限定名）也要落点（导航树定位），缺一不装
        if let (Some(catalogs), Some(sink)) = (catalogs, jump) {
            lsp.definition_provider = Some(Rc::new(SqlJump::new(*dialect, catalogs)));
            lsp.show_document = Some(Rc::new(move |params, _window, _cx| {
                sql_jump::show_document(&sink, params)
            }));
        }
        lsp.hover_provider = Some(Rc::new(SqlSupply { dialect: *dialect }));
        lsp.code_action_providers
            .push(Rc::new(SqlSupply { dialect: *dialect }));
        // 装 / 摘之后刷一次：provider 是渲染期才被读的，不刷要等下一次敲键才生效
        state.refresh(cx);
    });
}
