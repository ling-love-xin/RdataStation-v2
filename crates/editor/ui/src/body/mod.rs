// 责任: 编辑器正文装配——把内核 `EditorState`（文本 / 光标 / 撤销栈的真相）、词法着色器
// 与装饰层收拢成一个可渲染的实体，并固定「谁先谁后」：内核先建、着色后装、装饰最后叠。
//
// 本文件不做业务判断（脏点 / 执行 / 弹层都不在这里）：那是 `panel`（状态与判据）与 `chrome`
// （命令入口）的事。`EditorBody` 只回答"正文怎么长出来"。

pub mod decorations;
pub mod highlight;

pub use decorations::{
    Decoration, Decorations, DiagnosticLevel, Kind as DecorationKind, Layer, OutOfOrder, ORDER,
};
pub use highlight::{
    plan_spans, sql_spans, Dialect, LexHighlighter, Span, TokenClass, HIGHLIGHT_MAX_BYTES,
};

use std::rc::Rc;

use editor_model::lang::HighlightPlan;
use gpui_kit::base::input::InputHighlighter;
use gpui_kit::component::input::{Editor, EditorState};
use gpui_kit::*;

/// 正文：一个文档一个（与 `EditorPanel` 一一对应）
pub struct EditorBody {
    state: Entity<EditorState>,
    plan: HighlightPlan,
}

impl EditorBody {
    /// 建正文：内核先到位（文本 + 只读位），再装着色器，最后刷一次（内核只在文本变更时
    /// 拉高亮，新文档没有变更事件，不刷就会一直不上色）
    pub fn new(
        text: impl Into<String>,
        plan: HighlightPlan,
        read_only: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let text = text.into();
        let state = cx.new(|cx| {
            let mut state = EditorState::new(window, cx);
            state.set_value(text, window, cx);
            state.set_readonly(read_only, cx);
            if !plan.is_none() {
                state.set_highlighter_factory(
                    Rc::new(move |_language: &str| {
                        Some(Box::new(LexHighlighter::new(plan)) as Box<dyn InputHighlighter>)
                    }),
                    cx,
                );
                state.refresh(cx);
            }
            state
        });
        Self { state, plan }
    }

    pub fn state(&self) -> &Entity<EditorState> {
        &self.state
    }

    pub fn plan(&self) -> HighlightPlan {
        self.plan
    }

    /// 当前文本（权威读口，供 panel 的脏点比较与执行取代码）
    pub fn text(&self, cx: &App) -> String {
        self.state.read(cx).value().to_string()
    }

    /// 程序化写入（与用户敲键区分：`set_value` 不发 `InputEvent::Change`，所以不会触发
    /// 「用户改了才做」的副作用）
    pub fn set_text(&mut self, text: impl Into<String>, window: &mut Window, cx: &mut Context<Self>) {
        let text = text.into();
        self.state.update(cx, |state, cx| state.set_value(text, window, cx));
    }

    pub fn set_read_only(&mut self, read_only: bool, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| state.set_readonly(read_only, cx));
    }
}

impl Render for EditorBody {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .min_h_0()
            .child(
                Editor::new(&self.state)
                    .appearance(false)
                    .bordered(false)
                    .size_full(),
            )
    }
}
