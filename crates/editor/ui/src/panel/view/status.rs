// 责任: 状态栏这一屏的 View 侧装配——把面板 / 正文 / 会话的既成事实折成 `StatusBarModel`，
// 再把模型摆成三段（左 / 中 / 右）：段间分隔、逐段取色、语言段换成语言选择器。
//
// 边界: 文案与色调由 `chrome::status_bar::build` 决定，本文件不重算任何字面串；渲染只做摆放。
// 「点一下换语言」的语义在注入的选择器控件里（`EditorView::set_language`）。
// 拆出本文件只为给 `panel::view` 的 `render()` 让出规模上限（门禁 ⑦：>1200 行硬拦），职责不变。

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::status_bar::StatusBar;
use gpui_kit::component::Theme;
use gpui_kit::*;

use super::EditorView;
use crate::chrome::dialect_picker;
use crate::chrome::language_picker;
use crate::chrome::status_bar::{self, CursorSpot, Slot, Tone};

impl EditorView {
    /// 本帧状态栏（光标行列取内核 `cursor_position`，换算是内核的事）
    pub fn status(&self, cx: &App) -> status_bar::StatusBarModel {
        let selections = self.body.read(cx).cursor_offsets(cx).len();
        let (line, column) = self.cursor_position(cx);
        // 诊断摘要与波浪线同一份数据（`EditorBody::set_diagnostics` 的视图副本），不另算
        let diagnostics = self.body.read(cx).diagnostic_summary();
        status_bar::build(&status_bar::Input {
            title: self.panel.title(),
            dirty: self.panel.dirty(),
            lock: self.panel.lock(),
            tier: self.panel.doc().tier(),
            shape: self.panel.spec().shape,
            exec: self.panel.session().backend(),
            channel: self
                .panel
                .session()
                .backend()
                .map(|_| self.panel.session().channel()),
            // schema 是文档绑定的事实，与是否绑定执行器无关（只读文档也能显示它）
            schema: self.panel.session().schema(),
            lsp: self.panel.lsp_enabled().then_some("语言服务"),
            lsp_ready: self.panel.lsp_active(),
            audit: self.panel.audit(),
            cursor: Some(CursorSpot {
                line: (line as u32).saturating_add(1),
                column: (column as u32).saturating_add(1),
            }),
            selections,
            // 语言名取档案的展示名（`SQL` / `Python` / `纯文本` / `Markdown`）：
            // 它就是注册表里那份档案的 label，不另做一套界面别名
            language: Some(self.profile.label),
            // 方言只在 SQL 文档摆（宿主没注入就是 `None`，段落自然不出现）
            dialect: self.dialect.as_ref().map(|choice| choice.label.as_str()),
            // 连接方言同理由宿主注入；与文档方言不一致时 `build` 自己出对照段
            connection_dialect: self.panel.session().connection_dialect(),
            // 事务态同理：宿主在事务动作成功后回写到会话快照
            in_transaction: self.panel.session().in_transaction(),
            diagnostics: Some(&diagnostics),
        })
    }

    /// 三段摆放：每个非空槽摆一行，空槽不占位（状态栏不留空档）
    pub(crate) fn status_bar_parts(
        &self,
        status: &status_bar::StatusBarModel,
        theme: &Theme,
        entity: Entity<Self>,
    ) -> StatusBar {
        let mut bar = StatusBar::new();
        for slot in [Slot::Left, Slot::Center, Slot::Right] {
            let Some(label) = self.status_slot(status, slot, theme, entity.clone()) else {
                continue;
            };
            bar = match slot {
                Slot::Left => bar.left(label),
                Slot::Center => bar.child(label),
                Slot::Right => bar.right(label),
            };
        }
        bar
    }

    /// 一个槽的渲染：段间用 " · " 分隔，语言段换成选择器（其余段仍是纯文案）
    ///
    /// 为什么逐段而不把整段拼成一个字符串：语言段要可点（刀 3），拼成一句话就没法只把
    /// 其中一段换成控件；分隔符与色调仍按段逐个取，与 `text_for` / `tone_for` 同一口径。
    /// 槽内无段时返回 `None`（该槽不摆，状态栏不留空位）。
    fn status_slot(
        &self,
        status: &status_bar::StatusBarModel,
        slot: Slot,
        theme: &Theme,
        entity: Entity<Self>,
    ) -> Option<AnyElement> {
        let segments: Vec<&status_bar::Segment> = status
            .segments()
            .iter()
            .filter(|segment| segment.slot == slot)
            .collect();
        if segments.is_empty() {
            return None;
        }
        let mut row = div().h_flex().items_center();
        for (index, segment) in segments.iter().enumerate() {
            if index > 0 {
                row = row.child(
                    div()
                        .px_1()
                        .text_color(theme.colors.muted_foreground)
                        .child("·"),
                );
            }
            match segment.action {
                Some(status_bar::SegmentAction::PickLanguage) => {
                    // 控件自己出文案（读同一个档案 label）；模型层的 `text` 仍留给测试钉字符串
                    row = row.child(language_picker::render(self.profile.id, entity.clone()));
                }
                Some(status_bar::SegmentAction::PickDialect) => {
                    // 候选表由宿主注入（18 可选 + 12 社区置灰）；本层只摆，不生成
                    row = row.child(dialect_picker::render(
                        self.dialect.clone(),
                        self.dialects.clone(),
                        entity.clone(),
                    ));
                }
                None => {
                    row = row.child(
                        div()
                            .text_color(tone_color(segment.tone, theme))
                            .child(segment.text.clone()),
                    );
                }
            }
        }
        Some(row.into_any_element())
    }
}

/// 色调 → 主题色（不造色：`Tone` 五档一一对应主题字段）
fn tone_color(tone: Tone, theme: &Theme) -> Hsla {
    let colors = &theme.colors;
    match tone {
        Tone::Normal => colors.foreground,
        Tone::Muted => colors.muted_foreground,
        Tone::Success => colors.success,
        Tone::Warning => colors.warning,
        Tone::Danger => colors.danger,
    }
}
