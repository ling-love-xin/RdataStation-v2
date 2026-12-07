//! 常规页「过滤器」一组（刀 5）：四档摘要 + 面板级规则。
//!
//! **为什么不是 DBeaver 那种「四个内嵌 include/exclude 表」**：DBeaver 的四档
//! （Catalog / Schema / Entity / Attribute）是**同一个** `DBSObjectFilter` 模型 × 四种对象类型，
//! 所以能平铺四份同形编辑器；本仓的四档**不同构**：
//!
//! | 档 | 载体 | 机制 |
//! | --- | --- | --- |
//! | 数据库 | `navigator.visible_databases[conn]` | 白名单（`None` = 默认模式） |
//! | 架构 | 环境策略 `schema`（`policy_guard::schema_visible`） | 策略 + 本连接覆盖 |
//! | 表 / 视图 | `navigator.object_masks[conn]` | include/exclude + glob/正则，只滤对象叶子行 |
//! | 列 | 无 | `nav_view/rows.rs` 不滤列，也没有列级模型 |
//!
//! 平铺四个输入框会造出三份真相（还多一个空档），违反「不另存」。所以这里只做
//! **摘要 + 转发**：每行显示当前状态，改配置去各自的权威入口（导航树的右键、
//! 「数据库可见性」对话框、对象名过滤器对话框、配置中心的环境页）。
//!
//! **写入时机与 DBeaver 的差异（有意，已入档）**：DBeaver 在页面内改内存副本、
//! finish 才 `setObjectFilter`，所以「取消」能撤销；本组转发到独立对话框，那些对话框
//! 自带保存按钮、**保存即落盘**。为了不让人误以为连接对话框的「取消」能撤销过滤器，
//! 组底固定一行 [`WRITE_NOTE`] 明说这件事。

use super::super::*;
use settings::model::ObjectMaskRule;

/// 组底固定说明：转发出去的编辑是**立即生效**的，与连接对话框的取消无关。
const WRITE_NOTE: &str = "以上入口保存后立即生效，不受本对话框「取消」影响";

/// 一行的编辑入口。
///
/// `None` 的两档没有入口不是遗漏：架构档由环境策略决定（编辑点在「环境与策略」/
/// 配置中心的环境页），列档本仓没有模型。给出按钮反而会造一个点了没用的假入口。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum FilterAction {
    /// 打开「数据库可见性」对话框（连接级白名单）。
    Databases,
    /// 打开对象名过滤器（连接级：`object_masks[conn]`）。
    Objects,
    /// 打开对象名过滤器（面板级：`global_mask`，作用于所有连接）。
    PanelObjects,
    /// 无独立编辑入口（架构随环境策略；列无模型）。
    None,
}

/// 一行过滤器的展示数据（纯数据，便于单测）。
pub(crate) struct FilterRow {
    /// 左列标签。
    pub(crate) label: &'static str,
    /// 右列状态文案。
    pub(crate) state: String,
    /// 有值 = `true`（正常字重 + 前景色）；未设置 = `false`（灰字）。
    ///
    /// 不用字重表达状态是既有裁定：字重同时承担「可点/不可点」的语义会打架。
    pub(crate) set: bool,
    pub(crate) action: FilterAction,
}

/// 由四份真实状态算出五行展示数据。
///
/// 输入全是**已读到的值**，本函数不碰 IO：
/// - `visible`：`SettingsService::visible_databases`（`None` = 默认模式）；
/// - `mask`：`SettingsService::object_mask(conn_id)`；
/// - `global`：`SettingsService::global_mask`；
/// - `schema_policy`：当前环境里启用的 `schema` 策略摘要（`Some` = 生效中）；
/// - `schema_overridden`：本连接是否勾了 `schema` 覆盖（覆盖 = 不受环境限制）。
pub(crate) fn filter_rows(
    visible: Option<&[String]>,
    mask: &ObjectMaskRule,
    global: &ObjectMaskRule,
    schema_policy: Option<&str>,
    schema_overridden: bool,
) -> Vec<FilterRow> {
    vec![
        FilterRow {
            label: "数据库",
            state: match visible {
                Some(v) => tr_fmt("已限定 {} 个库", &[&v.len()]),
                None => tr("未设置（默认隐藏系统库）").to_string(),
            },
            set: visible.is_some(),
            action: FilterAction::Databases,
        },
        FilterRow {
            label: "架构",
            state: if schema_overridden {
                tr("本连接已覆盖（不受环境限制）").to_string()
            } else {
                match schema_policy {
                    Some(summary) => tr_fmt("环境策略：{}", &[&summary]),
                    None => tr("未设置（环境未限制 schema）").to_string(),
                }
            },
            set: schema_overridden || schema_policy.is_some(),
            action: FilterAction::None,
        },
        FilterRow {
            label: "表 / 视图",
            state: mask_state(mask),
            set: mask.is_active(),
            action: FilterAction::Objects,
        },
        FilterRow {
            label: "列",
            state: tr("驱动未提供列级过滤").to_string(),
            set: false,
            action: FilterAction::None,
        },
        FilterRow {
            label: "面板级",
            state: panel_state(global),
            set: global.is_active(),
            action: FilterAction::PanelObjects,
        },
    ]
}

/// 单份对象规则的摘要文案（表档与面板档共用口径）。
fn mask_state(rule: &ObjectMaskRule) -> String {
    let inc = rule.include.len();
    let exc = rule.exclude.len();
    if inc == 0 && exc == 0 {
        return tr("未设置").to_string();
    }
    let mut s = match (inc, exc) {
        (i, 0) => tr_fmt("只显示 {} 条", &[&i]),
        (0, e) => tr_fmt("排除 {} 条", &[&e]),
        (i, e) => tr_fmt("只显示 {} 条 · 排除 {} 条", &[&i, &e]),
    };
    if rule.use_regex {
        s.push_str(tr("（正则）"));
    }
    s
}

/// 面板级档的状态：作用域与表档不同，必须写清「所有连接」。
fn panel_state(rule: &ObjectMaskRule) -> String {
    if rule.is_active() {
        tr_fmt("所有连接：{}", &[&mask_state(rule)])
    } else {
        tr("未设置（不影响任何连接）").to_string()
    }
}

/// 「过滤器」一组的渲染输入。
pub(crate) struct FiltersSection<'a> {
    /// 编辑中的连接 ID（新建态 `None` → 整组不出现，因为四档都以连接为键）。
    pub(crate) conn_id: Option<&'a str>,
    /// 连接名（转发对话框的标题用）。
    pub(crate) conn_name: &'a str,
    /// [`filter_rows`] 的结果。
    pub(crate) rows: Vec<FilterRow>,
    pub(crate) shared: &'a Rc<dyn ConnectionDialogHost>,
    pub(crate) theme: &'a Theme,
    pub(crate) make_section: &'a dyn Fn(&'static str, Icon, Hsla, &str, AnyElement) -> Div,
}

/// 过滤器组：五行 + 一行固定说明。
///
/// `window` / `app` 只在按钮回调里用（转发打开二级对话框），渲染本身不需要。
pub(crate) fn filters_section_ui(p: FiltersSection<'_>) -> Div {
    let FiltersSection {
        conn_id,
        conn_name,
        rows,
        shared,
        theme,
        make_section,
    } = p;

    let conn_id_owned: Option<String> = conn_id.map(str::to_string);
    let conn_name_owned = conn_name.to_string();
    let mut list = div().w_full().v_flex().gap_1();

    for (ix, row) in rows.into_iter().enumerate() {
        let state_color = if row.set {
            theme.colors.foreground
        } else {
            theme.colors.muted_foreground
        };
        let mut line = div()
            .w_full()
            .h_flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .w(rems(LABEL_COL_W))
                    .flex_shrink_0()
                    .overflow_hidden()
                    .text_ellipsis()
                    .text_xs()
                    .text_color(theme.colors.muted_foreground)
                    .child(tr(row.label).to_string()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_xs()
                    .text_color(state_color)
                    .child(row.state),
            );

        // 转发按钮：只有真入口的行才给，避免「点了没反应」的假按钮。
        let button = match row.action {
            FilterAction::None => None,
            FilterAction::Databases => {
                let shared = Rc::clone(shared);
                let id = conn_id_owned.clone();
                let name = conn_name_owned.clone();
                Some(
                    Button::new(SharedString::from(format!("filter-open-databases-{ix}")))
                        .secondary()
                        .label(tr("配置"))
                        .on_click(move |_, window, app| {
                            if let Some(id) = id.as_deref() {
                                shared.open_visible_databases(id, &name, window, app);
                            }
                        }),
                )
            }
            FilterAction::Objects => {
                let shared = Rc::clone(shared);
                let id = conn_id_owned.clone();
                let name = conn_name_owned.clone();
                Some(
                    Button::new(SharedString::from(format!("filter-open-objects-{ix}")))
                        .secondary()
                        .label(tr("配置"))
                        .on_click(move |_, window, app| {
                            if let Some(id) = id.as_deref() {
                                shared.open_object_mask(Some(id), Some(&name), window, app);
                            }
                        }),
                )
            }
            FilterAction::PanelObjects => {
                let shared = Rc::clone(shared);
                Some(
                    Button::new(SharedString::from(format!("filter-open-panel-{ix}")))
                        .secondary()
                        .label(tr("配置"))
                        .on_click(move |_, window, app| {
                            shared.open_object_mask(None, None, window, app);
                        }),
                )
            }
        };
        if let Some(b) = button {
            line = line.child(b);
        }
        list = list.child(line);
    }

    let body = div()
        .w_full()
        .v_flex()
        .gap(rems(GAP_SM))
        .child(list)
        .child(hint_line(theme, tr(WRITE_NOTE)));

    make_section(
        "filters",
        lucide("icons/funnel.svg"),
        theme.colors.primary,
        tr("过滤器"),
        body.into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::{FilterAction, WRITE_NOTE, filter_rows};
    use settings::model::ObjectMaskRule;

    fn rule(include: &[&str], exclude: &[&str], use_regex: bool) -> ObjectMaskRule {
        ObjectMaskRule {
            include: include.iter().map(|s| s.to_string()).collect(),
            exclude: exclude.iter().map(|s| s.to_string()).collect(),
            use_regex,
        }
    }

    #[test]
    fn empty_connection_reports_all_unset() {
        let rows = filter_rows(
            None,
            &ObjectMaskRule::default(),
            &ObjectMaskRule::default(),
            None,
            false,
        );
        assert_eq!(rows.len(), 5, "四档 + 面板级");
        assert_eq!(rows[0].state, "未设置（默认隐藏系统库）");
        assert!(!rows[0].set);
        assert_eq!(rows[1].state, "未设置（环境未限制 schema）");
        assert!(!rows[1].set);
        assert_eq!(rows[2].state, "未设置");
        assert!(!rows[2].set);
        // 列档恒为灰（本仓没有列级模型），文案不能暗示「可以配」。
        assert_eq!(rows[3].state, "驱动未提供列级过滤");
        assert!(!rows[3].set);
        assert_eq!(rows[3].action, FilterAction::None);
        assert_eq!(rows[4].state, "未设置（不影响任何连接）");
        assert!(!rows[4].set);
    }

    #[test]
    fn every_editable_row_points_at_a_real_entry() {
        let rows = filter_rows(
            None,
            &ObjectMaskRule::default(),
            &ObjectMaskRule::default(),
            None,
            false,
        );
        assert_eq!(rows[0].action, FilterAction::Databases);
        assert_eq!(rows[2].action, FilterAction::Objects);
        assert_eq!(rows[4].action, FilterAction::PanelObjects);
        // 架构档 / 列档没有独立入口：给了按钮就是假入口。
        assert_eq!(rows[1].action, FilterAction::None);
        assert_eq!(rows[3].action, FilterAction::None);
    }

    #[test]
    fn mask_counts_and_regex_flag() {
        let empty_inc: Vec<&str> = Vec::new();
        // 只有 include
        let r = filter_rows(
            None,
            &rule(&["a", "b"], &empty_inc, false),
            &ObjectMaskRule::default(),
            None,
            false,
        );
        assert_eq!(r[2].state, "只显示 2 条");
        assert!(r[2].set);
        // 只有 exclude
        let r = filter_rows(
            None,
            &rule(&empty_inc, &["tmp_*"], false),
            &ObjectMaskRule::default(),
            None,
            false,
        );
        assert_eq!(r[2].state, "排除 1 条");
        // 两者都有 + 正则
        let r = filter_rows(
            None,
            &rule(&["^ord"], &["^tmp"], true),
            &ObjectMaskRule::default(),
            None,
            false,
        );
        assert_eq!(r[2].state, "只显示 1 条 · 排除 1 条（正则）");
    }

    #[test]
    fn panel_row_names_its_scope() {
        let g = rule(&["*"], &[], false);
        let r = filter_rows(None, &ObjectMaskRule::default(), &g, None, false);
        // 面板级与表档同口径算计数，但必须写明「所有连接」——两者同名不同义会误读。
        assert_eq!(r[4].state, "所有连接：只显示 1 条");
        assert!(r[4].set);
    }

    #[test]
    fn visible_databases_and_schema_policy_are_reported() {
        let v = vec!["db1".to_string(), "db2".to_string()];
        let r = filter_rows(
            Some(&v),
            &ObjectMaskRule::default(),
            &ObjectMaskRule::default(),
            Some("只显示 ops_*"),
            false,
        );
        assert_eq!(r[0].state, "已限定 2 个库");
        assert!(r[0].set);
        assert_eq!(r[1].state, "环境策略：只显示 ops_*");
        assert!(r[1].set);
    }

    #[test]
    fn connection_override_beats_environment_policy() {
        let r = filter_rows(
            None,
            &ObjectMaskRule::default(),
            &ObjectMaskRule::default(),
            Some("只显示 ops_*"),
            true,
        );
        // 覆盖 = 这条连接不受环境 schema 限制，状态必须说清「已覆盖」而不是复述环境策略。
        assert_eq!(r[1].state, "本连接已覆盖（不受环境限制）");
        assert!(r[1].set);
    }

    #[test]
    fn write_note_states_immediate_effect() {
        // 这行是「取消不能撤销过滤器」的唯一提示，删了就会变成误导。
        assert!(WRITE_NOTE.contains("立即生效"));
        assert!(WRITE_NOTE.contains("取消"));
    }
}
