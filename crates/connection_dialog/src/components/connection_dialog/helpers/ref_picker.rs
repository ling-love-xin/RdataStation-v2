//! 通用「凭据引用器」：引用字段（触发器）+「选择档案」模态。
//!
//! 交互语汇取自原型 `docs/architecture/connection/prototypes/credential-ref-pickers.html`：
//! 字段位显示当前引用（未引用时显示占位）→ 点开 **540px 居中模态**（标题 + 「全局库」标签 + 关闭、
//! 搜索框、类型 chips、行列表、底部说明与「新建档案 / 取消」）→ 点一行即生效并关闭。
//!
//! 为什么不用 `Combobox`：原型要的模态有标题 / 尺寸 / 底部说明三块，`Combobox` 的弹层只有
//! 「搜索 + 列表 + 可选 footer」三段；列表本体又托管在 `pub(crate)` 的适配器里，取不到句柄
//! （证据与代价见 docs/architecture/connection/connection-prototype-design.md §3.6）。
//! 因此模态改由组件 `Dialog` 承载（`window.open_dialog`），卡片内部只用现有原语拼装：
//! 搜索是 `Input`、筛选是 `Button` chips、行是带 hover / 选中勾的点击行（行集合 ≤ 几十条，不做虚拟滚动）。
//!
//! 首个条目固定是「不使用档案（走本机填写）」/「不引用（直连）」，值 = 空串 = 清空引用。
use super::*;
use gpui_kit::component::input::InputEvent;

/// 引用器一行。`id` 是落库键，其余只用于显示与检索。
#[derive(Clone)]
pub(crate) struct RefEntry {
    pub id: String,
    pub name: String,
    /// 类型短标签（认证方式 / 网络类型的中文短名）。
    pub kind: String,
    /// 右侧附注（更新日 / 来源摘要）。
    pub note: String,
}

impl RefEntry {
    /// 检索面：名称 / 类型 / 附注都参与（与原型「按名称或账号搜」一致）。
    pub(crate) fn matches(&self, query: &str) -> bool {
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            return true;
        }
        self.name.to_lowercase().contains(&q)
            || self.kind.to_lowercase().contains(&q)
            || self.note.to_lowercase().contains(&q)
    }
}

/// 可见行：类型筛选（`None` = 全部）之上再走关键词。
///
/// 哨兵行（`kind` 为空）不受类型筛选影响，否则用户会把「走本机填写 / 直连」筛掉。
pub(crate) fn filter_rows(items: &[RefEntry], kind_filter: Option<&str>, query: &str) -> Vec<usize> {
    items
        .iter()
        .enumerate()
        .filter(|(_, it)| {
            let kind_ok = match kind_filter {
                None => true,
                Some(k) => it.kind.is_empty() || it.kind == k,
            };
            kind_ok && it.matches(query)
        })
        .map(|(i, _)| i)
        .collect()
}

/// 弹层里可选的类型 chips（去重后的非空 `kind`，按出现顺序）。
pub(crate) fn ref_kind_chips(items: &[RefEntry]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for it in items {
        if !it.kind.is_empty() && !out.iter().any(|k| k == &it.kind) {
            out.push(it.kind.clone());
        }
    }
    out
}

/// 认证档案 → 引用器条目（`AuthConfig` 只有 id / 名称 / 类型 / 更新时间）。
pub(crate) fn auth_ref_entries(list: &[AuthConfig]) -> Vec<RefEntry> {
    let mut entries = vec![RefEntry {
        id: String::new(),
        name: tr("不使用档案（走本机填写）").to_string(),
        kind: String::new(),
        note: String::new(),
    }];
    entries.extend(list.iter().map(|a| RefEntry {
        id: a.id.clone(),
        name: a
            .name
            .clone()
            .unwrap_or_else(|| tr("未命名档案").to_string()),
        kind: auth_kind_label(&a.auth_type).to_string(),
        note: a
            .updated_at
            .get(0..10)
            .map(|s| s.to_string())
            .unwrap_or_default(),
    }));
    entries
}

/// 认证方式键 → 中文短名（原型行里的类型徽标）。
fn auth_kind_label(kind: &str) -> &'static str {
    match kind {
        "password" => "密码",
        "ldap" => "LDAP",
        "pg_class" => "PG 类",
        "kerberos" => "Kerberos",
        "ssh_key" => "SSH 密钥",
        "proxy_pwd" => "代理密码",
        _ => "档案",
    }
}

/// 网络档案 → 引用器条目（`NetworkConfig` 同样只有 id / 名称 / 类型 / 更新时间）。
///
/// 首行是「不引用（直连）」：网络页不引用档案本身就是合法态（直连），
/// 与认证页的「不使用档案（走本机填写）」语义一致。
pub(crate) fn network_ref_entries(list: &[NetworkConfig]) -> Vec<RefEntry> {
    let mut entries = vec![RefEntry {
        id: String::new(),
        name: tr("不引用（直连）").to_string(),
        kind: String::new(),
        note: String::new(),
    }];
    entries.extend(list.iter().map(|n| RefEntry {
        id: n.id.clone(),
        name: n
            .name
            .clone()
            .unwrap_or_else(|| tr("未命名档案").to_string()),
        kind: network_kind_label(&n.network_type).to_string(),
        note: n
            .updated_at
            .get(0..10)
            .map(|s| s.to_string())
            .unwrap_or_default(),
    }));
    entries
}

/// 网络类型键 → 中文短名（原型行里的类型徽标）。
fn network_kind_label(kind: &str) -> &'static str {
    match kind {
        "ssh" => "SSH",
        "http_proxy" => "HTTP 代理",
        "socks_proxy" => "SOCKS 代理",
        "chain" => "多跳链",
        "ssl" => "SSL 证书",
        _ => "网络",
    }
}

// ===== 模态文案（两处各一套；`&'static str` 一律是 i18n key，渲染期过 `tr`）=====

#[derive(Clone)]
pub(crate) struct RefModalLabels {
    /// 标题（如「选择认证档案」）。
    pub title: &'static str,
    /// 标题右侧的来源标签（原型 `<span class="taglite g">全局库</span>`）。
    pub tag: &'static str,
    pub search_placeholder: &'static str,
    /// 列表下方的一行说明（原型 `.note.info`）。
    pub hint: &'static str,
    /// footer 左：「新建档案」。
    pub new_label: &'static str,
    pub empty: &'static str,
    pub cancel: &'static str,
    /// 测试 / 观测锚点前缀（`ref-auth` / `ref-network`）。
    pub id_prefix: &'static str,
}

impl RefModalLabels {
    pub(crate) fn auth() -> Self {
        Self {
            title: "选择认证档案",
            tag: "全局库",
            search_placeholder: "搜索名称或账号",
            hint: "点一行即生效，不需要再点确定。档案只存全局库，项目里引用的是同一条。",
            new_label: "新建认证档案",
            empty: "还没有匹配的认证档案：在「凭证中心」新建后回到这里引用",
            cancel: "取消",
            id_prefix: "ref-auth",
        }
    }

    pub(crate) fn network() -> Self {
        Self {
            title: "选择网络档案",
            tag: "全局库",
            search_placeholder: "搜索名称或类型",
            hint: "点一行即生效，不需要再点确定。档案只存全局库，项目里引用的是同一条。",
            new_label: "新建网络档案",
            empty: "还没有匹配的网络档案：在「配置中心」新建后回到这里引用",
            cancel: "取消",
            id_prefix: "ref-network",
        }
    }
}

// ===== 字段触发器 ====

/// 引用字段的渲染参数（认证卡片行 1 / 网络 Tab 复用同一套构建）。
pub(crate) struct RefField {
    /// 条目来源（渲染期现算一次；目录是几十条量级，克隆可接受）。
    pub items: Rc<Vec<RefEntry>>,
    /// 类型筛选（跨帧保留；换引用不清筛选）。
    pub filter: Rc<RefCell<Option<String>>>,
    /// 当前引用 id（空串 = 未引用）。
    pub selected: Option<String>,
    pub labels: RefModalLabels,
    /// 未引用时的占位文案。
    pub placeholder: &'static str,
    /// 卡片处于只读态（文件型 / 未选驱动）：字段不出点击态。
    pub disabled: bool,
    /// 确认回调：`None` = 清空引用（对应哨兵行）。
    pub on_pick: Rc<dyn Fn(Option<String>, &mut Window, &mut App)>,
    /// 「新建档案」：跳对应管理中心（新建入口在那边）。
    pub on_new: Rc<dyn Fn(&mut Window, &mut App)>,
}

/// 渲染引用字段：一块可点击的「当前引用」条，点开即弹「选择档案」模态。
pub(crate) fn ref_field_ui(field: RefField, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let selected_name = field
        .selected
        .as_deref()
        .filter(|id| !id.is_empty())
        .and_then(|id| field.items.iter().find(|e| e.id == id))
        .map(|e| e.name.clone());
    let is_empty = selected_name.is_none();
    let row = div()
        .id(field.labels.id_prefix)
        .h(rems(ROW_H))
        .h_flex()
        .items_center()
        .gap_1()
        .px_2()
        .rounded(theme.radius)
        .border_1()
        .border_color(theme.colors.border)
        .bg(theme.colors.background)
        .overflow_hidden()
        .child(
            div()
                .flex_1()
                .min_w(rems(0.))
                .overflow_hidden()
                .text_xs()
                .text_color(if is_empty {
                    theme.colors.muted_foreground
                } else {
                    theme.colors.foreground
                })
                .child(match &selected_name {
                    Some(name) => name.clone(),
                    None => tr(field.placeholder).to_string(),
                }),
        )
        .child(lucide("icons/chevron-down.svg").size_3());
    if field.disabled {
        // 只读态：不改底色（改底色会误读成「可用」），只收掉点击态。
        return row.text_color(theme.colors.muted_foreground).into_any_element();
    }
    let modal_items = Rc::clone(&field.items);
    let modal_filter = Rc::clone(&field.filter);
    let modal_selected = field.selected.clone();
    let modal_labels = field.labels.clone();
    let modal_pick = Rc::clone(&field.on_pick);
    let modal_new = Rc::clone(&field.on_new);
    row.cursor_pointer()
        .hover(|h| h.bg(theme.colors.list_hover))
        .on_click(move |_, window, cx| {
            // 实体要在 `cx.new` 里建：搜索框的变更订阅只能挂在 `Context<RefModal>` 上。
            let items = modal_items.as_ref().clone();
            let filter_now = modal_filter.borrow().clone();
            let selected = modal_selected.clone();
            let labels = modal_labels.clone();
            let pick = Rc::clone(&modal_pick);
            let new = Rc::clone(&modal_new);
            let modal = cx.new(|cx| {
                RefModal::new(items, filter_now, selected, labels, pick, new, window, cx)
            });
            open_ref_modal(modal, window, cx);
        })
        .into_any_element()
}

/// 打开「选择档案」模态（`Dialog` 承载；卡片宽度 / 说明 / 底部按钮都在这层）。
fn open_ref_modal(modal: Entity<RefModal>, window: &mut Window, cx: &mut App) {
    let (labels, on_new) = {
        let body = modal.read(cx);
        (body.labels.clone(), Rc::clone(&body.on_new))
    };
    window.open_dialog(cx, move |dialog, _window, cx| {
        let theme = cx.theme();
        let labels = labels.clone();
        let on_new = Rc::clone(&on_new);
        dialog
            .title(
                div()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .text_color(theme.colors.foreground)
                    .child(tr(labels.title))
                    .child(
                        // 「全局库」来源标签：与管理器列表的类型芯片同款（`muted` 底 + 正文色）。
                        div()
                            .px_1()
                            .rounded(theme.radius)
                            .bg(theme.colors.muted)
                            .text_xs()
                            .text_color(theme.colors.foreground)
                            .child(tr(labels.tag)),
                    ),
            )
            .w(cx.theme().font_size * crate::ui::DIALOG_REF_PICKER_WIDTH)
            .overlay(true)
            .overlay_closable(true)
            .keyboard(true)
            .child(modal.clone())
            .footer(
                div()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .w_full()
                    .child(
                        Button::new("ref-modal-new")
                            .ghost()
                            .with_size(Size::XSmall)
                            .label(tr(labels.new_label))
                            .on_click({
                                let on_new = Rc::clone(&on_new);
                                move |_, window, cx| on_new(window, cx)
                            }),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new("ref-modal-cancel")
                            .secondary()
                            .with_size(Size::XSmall)
                            .label(tr(labels.cancel))
                            .on_click(move |_, window, cx| window.close_dialog(cx)),
                    ),
            )
    });
}

// ===== 模态本体 =====

pub(crate) struct RefModal {
    items: Vec<RefEntry>,
    filter: Option<String>,
    selected: Option<String>,
    labels: RefModalLabels,
    search: Entity<InputState>,
    on_pick: Rc<dyn Fn(Option<String>, &mut Window, &mut App)>,
    on_new: Rc<dyn Fn(&mut Window, &mut App)>,
    /// 搜索框变更 → 重筛行（`Subscription` 随实体存活，丢掉即退订）。
    _search_sub: Subscription,
}

impl RefModal {
    fn new(
        items: Vec<RefEntry>,
        filter: Option<String>,
        selected: Option<String>,
        labels: RefModalLabels,
        on_pick: Rc<dyn Fn(Option<String>, &mut Window, &mut App)>,
        on_new: Rc<dyn Fn(&mut Window, &mut App)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let placeholder = labels.search_placeholder;
        let search = cx.new(|cx| {
            let mut s = InputState::new(window, cx);
            s.set_placeholder(tr(placeholder), window, cx);
            s
        });
        let _search_sub = cx.subscribe_in(&search, window, |_this, _, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        });
        Self {
            items,
            filter,
            selected,
            labels,
            search,
            on_pick,
            on_new,
            _search_sub,
        }
    }

    /// 切换类型筛选（再点一次当前类型 = 回到「全部」）。
    fn set_filter(&mut self, next: Option<String>, cx: &mut Context<Self>) {
        self.filter = next;
        cx.notify();
    }

    /// 点一行：写回引用（`None` = 清空）并关掉模态。
    fn pick(&mut self, id: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        self.selected = id.clone();
        (self.on_pick)(id, window, cx);
        window.close_dialog(cx);
    }
}

impl Render for RefModal {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let query = self.search.read(cx).value().to_string();
        let rows = filter_rows(&self.items, self.filter.as_deref(), &query);
        let chips = ref_kind_chips(&self.items);
        let prefix = self.labels.id_prefix;

        // 类型 chips：全部 + 每个类型；选中那枚走 `secondary`（与管理器类型 chips 同款）。
        let mut chip_row = div().h_flex().flex_wrap().gap_1().w_full();
        {
            let mut all = Button::new(format!("{prefix}-chip-all")).label(tr("全部"));
            all = if self.filter.is_none() {
                all.secondary()
            } else {
                all.ghost()
            };
            chip_row = chip_row.child(
                all.with_size(Size::XSmall)
                    .on_click(cx.listener(|this, _, _, cx| this.set_filter(None, cx))),
            );
        }
        for (ix, kind) in chips.iter().enumerate() {
            let is_active = self.filter.as_deref() == Some(kind.as_str());
            let mut btn = Button::new(format!("{prefix}-chip-{ix}")).label(kind.clone());
            btn = if is_active {
                btn.secondary()
            } else {
                btn.ghost()
            };
            let kind_for_click = kind.clone();
            chip_row = chip_row.child(btn.with_size(Size::XSmall).on_click(cx.listener(
                move |this, _, _, cx| {
                    let next = if this.filter.as_deref() == Some(kind_for_click.as_str()) {
                        None
                    } else {
                        Some(kind_for_click.clone())
                    };
                    this.set_filter(next, cx);
                },
            )));
        }

        // 行集合：等高的点击行（名称 + 类型徽标 + 更新日 + 选中勾）。
        let mut list = div()
            .id(format!("{prefix}-list"))
            .v_flex()
            .max_h(rems(crate::ui::DIALOG_REF_PICKER_LIST_MAX_HEIGHT))
            .overflow_y_scroll();
        if rows.is_empty() {
            list = list.child(
                div()
                    .px_2()
                    .py_2()
                    .text_xs()
                    .text_color(theme.colors.foreground)
                    .child(tr(self.labels.empty)),
            );
        }
        for ix in rows {
            let entry = &self.items[ix];
            let is_clear = entry.id.is_empty();
            let is_selected = match self.selected.as_deref() {
                Some(s) => s == entry.id.as_str(),
                None => is_clear,
            };
            let id_for_click = if is_clear {
                None
            } else {
                Some(entry.id.clone())
            };
            let mut row = div()
                .id(format!("{prefix}-row-{ix}"))
                .h(rems(ROW_H))
                .h_flex()
                .items_center()
                .gap_2()
                .px_2()
                .rounded(theme.radius)
                .cursor_pointer()
                .hover(|h| h.bg(theme.colors.list_hover))
                .child(
                    div()
                        .text_xs()
                        .text_color(if is_clear {
                            theme.colors.muted_foreground
                        } else {
                            theme.colors.foreground
                        })
                        .child(entry.name.clone()),
                )
                .when(!entry.kind.is_empty(), |d| {
                    d.child(
                        div()
                            .px_1()
                            .rounded(theme.radius)
                            // 类型芯片底是 `muted`，12px 字压上去用 `muted_foreground` 暗色只有
                            // 3.16:1；改 `foreground`（明暗 11.39 / 6.80）。
                            .bg(theme.colors.muted)
                            .text_xs()
                            .text_color(theme.colors.foreground)
                            .child(entry.kind.clone()),
                    )
                })
                .child(div().flex_1())
                .when(!entry.note.is_empty(), |d| {
                    d.child(
                        div()
                            .text_xs()
                            .text_color(theme.colors.muted_foreground)
                            .child(entry.note.clone()),
                    )
                });
            if is_selected {
                row = row.child(lucide("icons/circle-check.svg").size_3());
            }
            list = list.child(row.on_click(cx.listener(move |this, _, window, cx| {
                this.pick(id_for_click.clone(), window, cx);
            })));
        }

        div()
            .w_full()
            .v_flex()
            .gap_2()
            .child(
                Input::new(&self.search)
                    // 搜索语境：左侧图标 + 有内容时的清空按钮（清空走普通编辑路径，会发 Change）。
                    .prefix(Icon::new(IconName::Search).size_4())
                    .cleanable(true),
            )
            .child(chip_row)
            .child(list)
            .child(
                // 「点一行即生效」提示条：`muted` 底 + 正文色（`muted_foreground` 暗色压灰底不达标）。
                div()
                    .w_full()
                    .px_2()
                    .py_1()
                    .rounded(theme.radius)
                    .bg(theme.colors.muted)
                    .text_xs()
                    .text_color(theme.colors.foreground)
                    .child(tr(self.labels.hint)),
            )
    }
}

#[cfg(test)]
mod ref_picker_tests {
    use super::{filter_rows, ref_kind_chips, RefEntry};

    fn entry(id: &str, kind: &str) -> RefEntry {
        RefEntry {
            id: id.to_string(),
            name: format!("档案 {id}"),
            kind: kind.to_string(),
            note: String::new(),
        }
    }

    /// 首行哨兵（「不使用档案 / 不引用」）没有类型，不能被任何 chip 筛掉。
    fn sentinel() -> RefEntry {
        RefEntry {
            id: String::new(),
            name: "不使用档案".to_string(),
            kind: String::new(),
            note: String::new(),
        }
    }

    #[test]
    fn kind_chips_dedup_and_skip_sentinel() {
        let items = vec![
            sentinel(),
            entry("a", "密码"),
            entry("b", "密码"),
            entry("c", "LDAP"),
        ];
        assert_eq!(ref_kind_chips(&items), vec!["密码", "LDAP"]);
    }

    #[test]
    fn kind_filter_keeps_sentinel_and_matching_rows() {
        let items = vec![
            sentinel(),
            entry("a", "密码"),
            entry("b", "LDAP"),
            entry("c", "密码"),
        ];
        assert_eq!(filter_rows(&items, None, "").len(), 4, "无筛选时全量可见");
        assert_eq!(
            filter_rows(&items, Some("密码"), "").len(),
            3,
            "哨兵 + 两条「密码」"
        );
        assert_eq!(filter_rows(&items, Some("密码"), "").first(), Some(&0));
    }

    #[test]
    fn query_narrows_rows_and_keeps_sentinel_match() {
        let items = vec![sentinel(), entry("a", "密码"), entry("b", "LDAP")];
        // 关键词按名称 / 类型 / 附注匹配；哨兵行的名称含「不使用」。
        assert_eq!(filter_rows(&items, None, "ldap"), vec![2]);
        assert_eq!(filter_rows(&items, None, "不使用"), vec![0]);
        // 类型筛选 + 关键词同时生效：哨兵名不含「密码」时被关键词筛掉。
        assert_eq!(filter_rows(&items, Some("密码"), "密码"), vec![1]);
    }
}
