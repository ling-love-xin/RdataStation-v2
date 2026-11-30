//! 通用「凭据引用器」：可检索的凭据档案选择器。
//!
//! 交互语汇取自原型 `docs/architecture/connection/prototypes/credential-ref-pickers.html`：
//! 触发器显示当前引用（未引用时显示占位）→ 弹层里搜索 + 行（名称 / 类型 / 更新日）→
//! 点一行即生效（单选、立刻关闭）→ 底部「管理凭证中心」跳资产管理。
//!
//! 实现载体是组件 `Combobox`（`SearchableListState` 提供搜索、键盘上下选择、失焦关闭），
//! 行内容由 `SearchableListItem::render` 定制（名称 + 类型 + 更新日），不手搓列表。
//! 首个条目固定是「不使用档案（走本机填写）」，值 = 空串 = 清空引用。
#![allow(dead_code)] // 「网络」Tab 复用同一套条目 / 构造器，认证侧先用。
use super::*;
use gpui_kit::component::IndexPath;
use gpui_kit::component::combobox::{Combobox, ComboboxState};
use gpui_kit::component::searchable_list::{SearchableListDelegate, SearchableListItem};

/// 引用器一行。`id` 是落库键，其余只用于显示与检索。
#[derive(Clone)]
pub struct RefEntry {
    pub(crate) id: String,
    pub(crate) name: String,
    /// 类型短标签（认证方式 / 网络类型的中文短名）。
    pub(crate) kind: String,
    /// 右侧附注（更新日 / 来源摘要）。
    pub(crate) note: String,
}

impl SearchableListItem for RefEntry {
    type Value = String;

    fn title(&self) -> SharedString {
        SharedString::from(self.name.clone())
    }

    /// 弹层行：名称（主）+ 类型徽标（次）+ 附注（右）。
    fn render(&self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let is_clear = self.id.is_empty();
        div()
            .w_full()
            .h_flex()
            .gap_2()
            .items_center()
            .child(
                div()
                    .text_xs()
                    .when(is_clear, |d| {
                        d.text_color(cx.theme().colors.muted_foreground)
                    })
                    .when(!is_clear, |d| d.text_color(cx.theme().colors.foreground))
                    .child(self.name.clone()),
            )
            .when(!self.kind.is_empty(), |d| {
                d.child(
                    div()
                        .px_1()
                        .rounded(cx.theme().radius)
                        // 类型芯片底是 `muted`，12px 字压上去用 `muted_foreground` 暗色只有
                        // 3.16:1；改 `foreground`（明暗 11.39 / 6.80）。
                        .bg(cx.theme().colors.muted)
                        .text_xs()
                        .text_color(cx.theme().colors.foreground)
                        .child(self.kind.clone()),
                )
            })
            .child(div().flex_1())
            .when(!self.note.is_empty(), |d| {
                d.child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().colors.muted_foreground)
                        .child(self.note.clone()),
                )
            })
    }

    fn value(&self) -> &String {
        &self.id
    }

    /// 检索面：名称 / 类型 / 附注都参与（与原型「按名称或账号搜」一致）。
    fn matches(&self, query: &str) -> bool {
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            return true;
        }
        self.name.to_lowercase().contains(&q)
            || self.kind.to_lowercase().contains(&q)
            || self.note.to_lowercase().contains(&q)
    }
}

/// 引用器的数据源：保留全量条目的同时，按 `perform_search` 维护可见行下标。
pub struct RefEntries {
    items: Vec<RefEntry>,
    /// 当前可见行的全量下标（空查询 = 全部）。
    rows: Vec<usize>,
}

impl RefEntries {
    pub(crate) fn new(items: Vec<RefEntry>) -> Self {
        let rows = (0..items.len()).collect();
        Self { items, rows }
    }
}

impl SearchableListDelegate for RefEntries {
    type Item = RefEntry;

    fn items_count(&self, _section: usize) -> usize {
        self.rows.len()
    }

    fn item(&self, ix: IndexPath) -> Option<&RefEntry> {
        self.rows.get(ix.row).and_then(|i| self.items.get(*i))
    }

    fn position<V>(&self, value: &V) -> Option<IndexPath>
    where
        RefEntry: SearchableListItem<Value = V>,
        V: PartialEq,
    {
        self.rows
            .iter()
            .position(|i| self.items[*i].value() == value)
            .map(IndexPath::new)
    }

    fn perform_search(&mut self, query: &str, _window: &mut Window, _cx: &mut App) -> Task<()> {
        self.rows = self
            .items
            .iter()
            .enumerate()
            .filter(|(_, it)| it.matches(query))
            .map(|(i, _)| i)
            .collect();
        Task::ready(())
    }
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

/// 构造引用器实体（`window` / `cx` 由状态初始化点提供）。
pub(crate) fn new_auth_ref_picker(
    list: &[AuthConfig],
    window: &mut Window,
    cx: &mut App,
) -> Entity<ComboboxState<RefEntries>> {
    cx.new(|cx| ComboboxState::new(RefEntries::new(auth_ref_entries(list)), Vec::new(), window, cx))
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

/// 网络页的引用器实体（同构：同一个 `RefEntries` 委托，只换条目来源）。
pub(crate) fn new_network_ref_picker(
    list: &[NetworkConfig],
    window: &mut Window,
    cx: &mut App,
) -> Entity<ComboboxState<RefEntries>> {
    cx.new(|cx| {
        ComboboxState::new(
            RefEntries::new(network_ref_entries(list)),
            Vec::new(),
            window,
            cx,
        )
    })
}

/// 渲染引用器（认证卡片行 1 的引用显示框位；网络 Tab 复用同一套构建）。
///
/// - `disabled`：卡片处于只读态（文件型 / 未选驱动）；
/// - `manage_label` / `manage_tip` / `manage`：底部管理入口（认证 → 凭证中心，网络 → 配置中心）；
///   跳转由宿主提供，避免本模块依赖 `Shared`。
pub(crate) fn ref_picker_ui(
    state: &Entity<ComboboxState<RefEntries>>,
    placeholder: &'static str,
    disabled: bool,
    manage_label: &'static str,
    manage: impl Fn(&mut Window, &mut App) + 'static,
    manage_tip: &'static str,
    search_hint: &'static str,
    empty_hint: &'static str,
) -> impl IntoElement {
    // 管理入口要被 footer 闭包反复调用（`Fn`），先包一层 `Rc` 再逐次 clone。
    let manage = Rc::new(manage);
    Combobox::new(state)
        .placeholder(tr(placeholder))
        .search_placeholder(tr(search_hint))
        .menu_width(rems(24.))
        .menu_max_h(rems(16.))
        .disabled(disabled)
        // 选中行尾的对勾由组件画（`searchable_list` 的默认 checked 标记）。
        .check_icon(lucide("icons/circle-check.svg"))
        .empty(move |_, cx| {
            div()
                .px_2()
                .py_2()
                .text_xs()
                .text_color(cx.theme().colors.muted_foreground)
                .child(tr(empty_hint))
        })
        .footer(move |_window, _cx| {
            // 分隔线与内边距由组件给（footer 外层已是 `border_t_1 + p_1`），这里只放内容。
            let manage = Rc::clone(&manage);
            div().w_full().child(
                Button::new("ref-picker-manage")
                    .ghost()
                    .with_size(Size::XSmall)
                    .label(tr(manage_label))
                    .tooltip(tr(manage_tip))
                    .on_click(move |_, window, app| manage(window, app)),
            )
        })
}
