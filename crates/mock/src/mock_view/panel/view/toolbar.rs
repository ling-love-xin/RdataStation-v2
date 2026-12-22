//! 右栏第一区：工具栏（`＋ 表` / `＋ 场景` / 搜索框），一行。

use shared::i18n::tr;
use super::*;

impl MockPanel {
    /// 搜索框（懒创建：`InputState` 要 window；搜索词存在框里，不另存一份）。
    pub(crate) fn ensure_search_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.search_input.is_some() {
            return;
        }
        let state = cx.new(|cx| InputState::new(window, cx).placeholder(tr("搜索表 / 列 / 生成器")));
        // 搜索词一变就重画：输入框自己会重绘，但清单是面板画的
        let sub = cx.subscribe(&state, |_panel, _input, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        });
        self.repaint_subs.push(sub);
        self.search_input = Some(state);
    }

    /// 工具栏的搜索词（清单与列过滤共用一条口径）。
    pub(crate) fn search_query(&self, cx: &App) -> String {
        self.search_input
            .as_ref()
            .map(|state| state.read(cx).value().to_string())
            .unwrap_or_default()
            .trim()
            .to_lowercase()
    }

    /// 第一区渲染：一行三个动作 + 右侧规模提示。
    pub(crate) fn render_toolbar(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        self.ensure_search_input(window, cx);

        let running = self.is_running();
        let entity = cx.entity();
        let theme = cx.theme().clone();

        let new_table = {
            let entity = entity.clone();
            icon_button(
                "mock-toolbar-new-table",
                IconName::Plus,
                "新增表：在工作集里多一张表（不影响已有表）",
            )
            .on_click(move |_, window, app| {
                let entity = entity.clone();
                let id = entity.update(app, |panel, cx| panel.new_table(cx));
                entity.update(app, |panel, cx| panel.open_table_detail_by_id(id, window, cx));
            })
        };

        let new_scene = {
            let entity = entity.clone();
            icon_button(
                "mock-toolbar-new-scene",
                IconName::LayoutDashboard,
                "新增场景：一个装表的容器（落库时建同名 schema）",
            )
            .disabled(running)
            .on_click(move |_, window, app| {
                let entity = entity.clone();
                entity.update(app, |panel, cx| {
                    // 先建一个空场景，再打开编辑对话框往里面挑表
                    // 名字给一个不撞的默认值（场景名 = schema 名，所以不能直接填「场景」）
                    let mut n = 1;
                    let name = loop {
                        let candidate = if n == 1 {
                            tr("场景").to_string()
                        } else {
                            format!("{}_{n}", tr("场景"))
                        };
                        if panel.validate_scene_name(&candidate, None).is_ok() {
                            break candidate;
                        }
                        n += 1;
                    };
                    let Ok(id) = panel.create_scene(&name, Vec::new(), cx) else {
                        return;
                    };
                    panel.open_scene_dialog(id, window, cx);
                });
            })
        };

        let search = match self.search_input.as_ref() {
            Some(state) => div()
                .w(rems(9.))
                .flex_none()
                .child(Input::new(state))
                .into_any_element(),
            None => div().into_any_element(),
        };

        // 右侧规模提示：说的是「你眼前有几张表」，不是面板总共有几张
        let visible = self.visible_tables().len();
        let hint = if self.tables.is_empty() {
            tr("还没有表").to_string()
        } else if self.scene_filter.is_empty() {
            format!("{} {}", visible, tr("张表"))
        } else {
            format!(
                "{} {} · {} {}",
                visible,
                tr("张表"),
                self.scene_filter.len(),
                tr("个场景")
            )
        };

        PanelToolbar::new("mock-toolbar-row")
            .left(new_table)
            .left(new_scene)
            .left(search)
            .right(card_note(&theme, hint))
            .into_any_element()
    }
}
