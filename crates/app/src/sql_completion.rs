// 责任: SQL 补全在宿主侧的落地——把 `editor_services::sql::completion` 的两个纯函数
//       （`request_at` / `candidates`）包成内核认识的 `CompletionProvider`，装到文档内核上。
//
// 为什么在 app 而不在 ui / services：
//   - provider 的返回类型是 `lsp_types`（内核口径）；`editor_ui` 按门禁 ② 只依赖
//     `editor_model + gpui-kit`，`editor_services` 不碰 GPUI——只有装配层两头都引得到
//     （与 `sql_supply.rs` 的悬停 / 动作同一条纪律）。
//   - 候选目录是"这份文档当前绑定连接的目录"，只有宿主知道绑定关系与那份缓存。
//
// 行为口径（移植旧栈 B9 `crates/editor/src/view/completion.rs`）：
//   - **只给 `label`，不给 `insert_text` / `text_edit`**：内核的 `insert_completion` 在
//     `insert_text` 存在时把替换范围改成「光标处」（`range.end..range.end`），于是
//     `from ord` 选 `public.orders` 会变成 `from ordpublic.orders`；只给 `label` 才会
//     替换掉已敲的那一段。
//   - 触发时机由 `is_completion_trigger` 决定（每次输入后被问一次）：标识符字符与 `.` 触发；
//     空格 / 退格 / 括号 / 粘贴不触发。手动 `Ctrl+Space`（`TriggerCompletion` →
//     内核 `ShowCompletions`）与打字走同一份候选。
//   - 目录没载好就只给关键字与函数——如实，不假装有元数据。

use std::rc::Rc;

use editor_services::sql::completion::{self, CandidateKind};
use editor_services::sql::metadata::Catalog;
use gpui_kit::component::input::{CompletionProvider, Rope};
use gpui_kit::{App, Task, Window};
use lsp_types::{CompletionContext, CompletionItem, CompletionItemKind, CompletionResponse};

/// 每次弹层最多给几条（够选就行；再多反而难找）
///
/// 这是**向候选目录请求的上限**；编辑器弹层一屏显示几条是另一个量
/// （`rds_editor_ui::body::completion::MAX_VISIBLE`）。两者刻意不共名：
/// 取数放宽、显示收窄，共名容易被当成同一个量去「对齐」。
pub const CANDIDATE_LIMIT: usize = 60;

/// 候选目录来源：**同步 + 内存**（每次按键调一次；没载好给 `None`，不在按键里连库）
pub type CatalogSource = Rc<dyn Fn() -> Option<Catalog>>;

/// SQL 补全 provider：上下文判定与候选挑选是纯函数，这里只做翻译与接线
pub struct SqlCompletionProvider {
    catalog: CatalogSource,
}

impl SqlCompletionProvider {
    pub fn new(catalog: CatalogSource) -> Self {
        Self { catalog }
    }
}

impl CompletionProvider for SqlCompletionProvider {
    fn completions(
        &self,
        text: &Rope,
        offset: usize,
        _trigger: CompletionContext,
        _window: &mut Window,
        _cx: &mut App,
    ) -> Task<anyhow::Result<CompletionResponse>> {
        // 整篇拷贝一次：补全路径每次按键至多一次，换来的是纯函数可测的输入
        let plain = text.to_string();
        let request = completion::request_at(&plain, offset);
        let catalog = (self.catalog)().unwrap_or_default();
        let items = completion::candidates(&catalog, &request, CANDIDATE_LIMIT)
            .into_iter()
            .map(to_item)
            .collect();
        Task::ready(Ok(CompletionResponse::Array(items)))
    }

    /// 刚敲下一个标识符字符或 `.` 时才问候选（退格 / 空格 / 标点 / 粘贴都不问）
    fn is_completion_trigger(&self, _offset: usize, new_text: &str, _cx: &mut App) -> bool {
        let mut chars = new_text.chars();
        match (chars.next(), chars.next()) {
            (Some(ch), None) => ch.is_alphanumeric() || ch == '_' || ch == '$' || ch == '.',
            _ => false,
        }
    }
}

/// 把候选翻译成内核要的 LSP 项
///
/// **不给 `insert_text` / `text_edit`**（见模块头）：内核拿 `label` 替换已敲的那一段。
fn to_item(candidate: completion::Candidate) -> CompletionItem {
    CompletionItem {
        label: candidate.label,
        kind: Some(match candidate.kind {
            CandidateKind::Column => CompletionItemKind::FIELD,
            CandidateKind::Table => CompletionItemKind::STRUCT,
            CandidateKind::Function => CompletionItemKind::FUNCTION,
            CandidateKind::Keyword => CompletionItemKind::KEYWORD,
        }),
        detail: candidate.detail,
        ..Default::default()
    }
}
