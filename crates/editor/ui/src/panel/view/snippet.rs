// 责任: 「把一段代码片段插到光标处」的视图入口——函数手册确认后写 `名字()`，并把光标停在括号之间。
//
// 边界: 本层不查函数目录（目录是宿主的 `rds_sql::function_manual`），只负责"插什么、插在哪、
// 光标停哪"；只读拦截在这里做最后一道（谓词置灰只是装配那一刻的判断）。
//
// 为什么不并进 `insert_template`：模板要选 `{table}` 占位符、要收起模板弹层，两件事的
// "插完选哪段"不同；共用一条入口会让任何一侧新增占位规则时误伤另一侧。

use gpui_kit::*;

use super::{EditorView, EditorViewEvent};

impl EditorView {
    /// 把 `name()` 插到光标处，光标停在括号之间（函数手册确认走这里）
    ///
    /// 只读文档不写也不报错：调用方是"用户点了一条函数"，此时改不了正文是既定事实，
    /// 与 `insert_template` 同一条纪律（写不写以视图此刻的锁状态为准）。
    pub fn insert_function_call(
        &mut self,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.panel.read_only() {
            return;
        }
        let text = format!("{name}()");
        // 内核 `insert` 收的是**字符**偏移的回执，光标位也要按字符数往回退一格
        let inside_back = text.chars().count().saturating_sub(1);
        let state = self.body.read(cx).state().clone();
        let start = state.read(cx).cursor();
        state.update(cx, |state, cx| {
            state.insert(text, window, cx);
            // 内核把光标落在插入末尾；往回挪一格，用户接着敲的就是实参
            let inside = start + inside_back;
            state.set_selected_range(inside..inside, cx);
        });
        cx.emit(EditorViewEvent::StatusChanged);
        cx.notify();
    }
}
