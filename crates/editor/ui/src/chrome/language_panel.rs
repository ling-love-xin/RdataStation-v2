// 责任: 状态栏「语言」浮层的内容——一个搜索框 + 过滤后的语言清单（当前项按下态），
// 回车选第一项，点击选那一项；选完收起浮层。
//
// 边界: 只做「过滤 + 选中转发」。档案表与排序仍归 `chrome::language_picker::language_entries`
// （注册表加一档就自动出现）；落点是 `EditorView::set_language`（与命令、便携层覆盖同一条口）。
//
// 为什么从菜单换成浮层（C3）: 注册表现在 38 档，`PopupMenu` 只能平铺——一屏摆不下、也没法打字过滤。
// 形态仍是状态栏唯一那一种（`chrome::status_popup::panel_trigger`，锚在原按钮上、向上开），
// 与「转到」「对齐」「缩进」同一条路：受控开合 + 跨帧输入框建在开合回调里。
//
// 为什么清单是 Button 而不是 `list::List`: 行数上限就是注册表档数（38），不需要虚拟化；
// 每行必须是可点 + 可 Tab 到的语义控件，`Button` 自带 hover / 焦点 / 键盘激活
// （gpui-kit-dev「可点元素都要键盘可达」），比手搓行安全。

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::separator::Separator;
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::*;

use editor_model::ids::LangId;
use editor_model::lang::LangProfile;

use crate::chrome::status_popup::StatusPopup;
use crate::chrome::{STATUS_POPUP_WIDTH, language_picker};
use crate::panel::EditorView;

/// 清单最大高度（rem，随主题字号缩放）：约 9 行，再多就滚动——浮层从状态栏往上开，
/// 太高会把正文挡掉大半。
const LIST_MAX_H: f32 = 20.;

/// 按查询串过滤（不区分大小写的子串匹配：展示名或档案 id 命中任一即可）
///
/// 空查询（或全空白）返回原顺序的全部档案——打开就看见完整清单，与改之前一致。
pub fn filter_entries<'a>(
    entries: Vec<&'a LangProfile>,
    query: &str,
) -> Vec<&'a LangProfile> {
    let needle = query.trim().to_lowercase();
    if needle.is_empty() {
        return entries;
    }
    entries
        .into_iter()
        .filter(|profile| {
            profile.label.to_lowercase().contains(&needle)
                || profile.id.as_str().to_lowercase().contains(&needle)
        })
        .collect()
}

/// 回车要选的那一档：过滤后的第一项；没有命中就是 `None`（让用户继续改查询）
///
/// 抽成纯函数是为了能在无头下断言「回车选谁」——浮层内容挂在锚定层，headless 拿不到
/// 内容元素的 `debug_bounds`（同 `tests/status_panels.rs` 记录的限制），
/// 但「选第一项」这个决定本身不必依赖渲染。
pub fn first_hit(query: &str) -> Option<LangId> {
    filter_entries(language_picker::language_entries(), query)
        .first()
        .map(|profile| profile.id)
}

/// 「语言」浮层的跨帧状态：搜索框 + 命中数（回车选第一项靠它算，不在 render 里存）
pub(crate) struct LanguageForm {
    query: Entity<InputState>,
    target: Entity<EditorView>,
    /// 打开那一刻的语言（清单里给它按下态；选完由 `set_language` 改写，不再回读）
    current: LangId,
    /// 回车提交的订阅（仅持有，随表单实体释放）
    _enter: Subscription,
}

impl LanguageForm {
    pub(crate) fn build(
        current: LangId,
        target: Entity<EditorView>,
        window: &mut Window,
        cx: &mut Context<EditorView>,
    ) -> Entity<Self> {
        let query = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("搜索语言（名称或 id）")
                .submit_on_enter(true)
        });
        let focus = query.read(cx).focus_handle(cx).clone();
        let form = cx.new(|cx| {
            let enter = cx.subscribe_in(
                &query,
                window,
                |form: &mut LanguageForm, _, event: &InputEvent, window, cx| {
                    if matches!(event, InputEvent::PressEnter { .. }) {
                        form.pick_first(window, cx);
                    }
                },
            );
            LanguageForm {
                query: query.clone(),
                target: target.clone(),
                current,
                _enter: enter,
            }
        });
        window.focus(&focus, cx);
        form
    }

    /// 选一档：换档案（着色 / 缩进 / 折行跟着走），然后收起浮层——改一下就走
    fn pick(&mut self, id: LangId, window: &mut Window, cx: &mut Context<Self>) {
        let target = self.target.clone();
        target.update(cx, |view, view_cx| view.set_language(id, view_cx));
        self.current = id;
        target.update(cx, |view, view_cx| {
            view.set_status_popup(StatusPopup::Language, false, window, view_cx);
        });
    }

    /// 回车：选过滤后的第一项（没有命中就什么也不做，让用户继续改查询）
    fn pick_first(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.query.read(cx).value().to_string();
        if let Some(id) = first_hit(&query) {
            self.pick(id, window, cx);
        }
    }
}

impl Render for LanguageForm {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (muted, border) = {
            let theme = cx.theme();
            (theme.colors.muted_foreground, theme.colors.border)
        };
        let query = self.query.read(cx).value().to_string();
        let total = language_picker::language_entries().len();
        let entries = filter_entries(language_picker::language_entries(), &query);

        // 清单：一行一档，当前项按下态（`Button::toggled`），点击即选
        let mut list = div()
            .id("language-panel-list")
            .v_flex()
            .max_h(rems(LIST_MAX_H))
            .overflow_y_scrollbar()
            .border_t_1()
            .border_color(border)
            .pt_1();
        for profile in entries.iter() {
            let id = profile.id;
            let key = format!("language-panel-item-{}", id.as_str());
            list = list.child(
                Button::new(key.clone())
                    .ghost()
                    .small()
                    .w_full()
                    .justify_start()
                    .label(profile.label)
                    .toggled(id == self.current)
                    .debug_selector(move || key.clone())
                    .on_click(cx.listener(move |form, _, window, cx| form.pick(id, window, cx))),
            );
        }

        let hint = if query.trim().is_empty() {
            format!("{total} 档；输入名称过滤，回车选第一项")
        } else {
            format!("{total} 档里命中 {} 档", entries.len())
        };

        div()
            .id("language-panel")
            .v_flex()
            .gap_2()
            .w(rems(STATUS_POPUP_WIDTH))
            .child(div().text_sm().child("语言"))
            .child(div().text_xs().text_color(muted).child(hint))
            .child(Input::new(&self.query))
            .child(Separator::horizontal())
            .child(list)
    }
}
