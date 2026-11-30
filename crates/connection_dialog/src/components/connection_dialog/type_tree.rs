//! 侧栏「数据库类型」树（gpui-kit `list::List` 组件化，决策 #107；2026-11-30 改为可折叠树）。
//!
//! 为什么不用 `List` 的小节头（`sections_count` + `render_section_header`）画分类：
//! 小节头是**不可点**的装饰行，`List` 又会在小节条目数为 0 时整段跳过（`list/cache.rs`），
//! 所以“把某分类收起来”会连分类头一起消失，再没有展开入口。
//!
//! 现在的结构：**单小节、行即树行**——分类是一行（`TypeRow::Group`），其下是该分类的类型行。
//! 点击分类行由 `List` 的既有链路（点击 → 选中 → `confirm`）到达 `confirm`，
//! 在那里只翻转折叠位、不选类型，于是既拿到了 hover / 键盘 / a11y，又不用手搓箭头。
//!
//! 行高必须统一：`List` 只量一行（`RowsCache::measured_size.item_size`），分类行与类型行
//! 同用 `DIALOG_ROW_HEIGHT`，否则虚拟滚动的行距会错位。

use super::*;
use shared::i18n::tr;

use gpui_kit::component::list::{ListDelegate, ListItem, ListState};
use gpui_kit::component::IndexPath;

/// 类型分类（顺序即侧栏显示顺序；与 `data_source_types.category` 对齐）。
pub(crate) const TYPE_CATEGORIES: [(&str, &str); 4] = [
    ("relational", "关系型"),
    ("file-based", "文件型"),
    ("analytics", "分析型"),
    ("nosql", "NoSQL"),
];

/// 折叠位的 key 前缀：`type-cat-relational` 这类，与对话框的 `section_collapsed` 共用。
pub(crate) fn category_section_key(category: &str) -> String {
    format!("type-cat-{category}")
}

/// 树行：分类头，或分类下的某个类型。
#[derive(Clone)]
enum TypeRow {
    Group {
        category: &'static str,
        label: &'static str,
        count: usize,
        collapsed: bool,
    },
    Type(DataSourceType),
}

/// 类型树委托：单小节，行 = 分类头 + 类型。
pub struct TypeTreeDelegate<H: 'static> {
    /// 对话框状态：确认（点击 / Enter）时走与鼠标路径**同一个入口** `select_type`。
    dialog: Rc<ConnectionDialogState<H>>,
    /// 面板实体 + 宿主桥（选中后要重绘：对话框层挂在宿主 render 上）。
    entity: Entity<H>,
    shared: Rc<dyn ConnectionDialogHost>,
    /// 过滤后的树行（分类头 + 未折叠分类的类型行）。
    rows: Vec<TypeRow>,
    /// 驱动目录快照（判断「暂无驱动」；不参与指纹，随 sync 一起换）。
    drivers: Vec<Driver>,
    /// 当前选中类型 id（画选中态用）。
    selected: String,
    /// 组件记录的行号（`set_selected_index` 写入；确认时用来反查类型 id）。
    active_index: Option<IndexPath>,
    /// 上次同步用的查询词（区分空态文案：搜不到 vs 没加载到）。
    filter: String,
    /// 同步指纹：目录 / 过滤词 / 选中项 / 折叠位都没变就不重建（渲染期每帧调用）。
    fingerprint: String,
}

impl<H: 'static> TypeTreeDelegate<H> {
    pub(crate) fn new(
        dialog: Rc<ConnectionDialogState<H>>,
        entity: Entity<H>,
        shared: Rc<dyn ConnectionDialogHost>,
    ) -> Self {
        Self {
            dialog,
            entity,
            shared,
            rows: Vec::new(),
            drivers: Vec::new(),
            selected: String::new(),
            active_index: None,
            filter: String::new(),
            fingerprint: String::new(),
        }
    }

    /// 渲染期同步（**权威同步点**，与 `url_placeholder_for` 等同一约定）：
    /// 目录 / 过滤词 / 选中项 / 分类折叠位变化时才重建树行。返回 true = 有变化。
    pub(crate) fn sync(
        &mut self,
        types: &[DataSourceType],
        drivers: &[Driver],
        filter: &str,
        selected: &str,
        collapsed_categories: &[&'static str],
    ) -> bool {
        let trimmed = filter.trim();
        let mut fp = String::with_capacity(types.len() * 12 + 32);
        fp.push_str(trimmed);
        fp.push('\u{1}');
        fp.push_str(selected);
        for cat in collapsed_categories {
            fp.push('\u{1}');
            fp.push_str(cat);
        }
        for t in types {
            fp.push('\u{1}');
            fp.push_str(&t.id);
        }
        if fp == self.fingerprint {
            return false;
        }
        self.fingerprint = fp;
        self.filter = trimmed.to_string();
        self.selected = selected.to_string();
        self.drivers = drivers.to_vec();
        self.rows.clear();
        for (cat, label) in TYPE_CATEGORIES {
            let items: Vec<DataSourceType> = types
                .iter()
                .filter(|t| t.category == cat)
                .filter(|t| type_matches_filter(t, drivers, filter))
                .cloned()
                .collect();
            // 空分类（含被过滤空的）整段跳过，与旧实现语义一致。
            if items.is_empty() {
                continue;
            }
            // 有查询词时一律展开：用户正在找东西，折叠位在这里是噪音。
            let collapsed = trimmed.is_empty() && collapsed_categories.contains(&cat);
            self.rows.push(TypeRow::Group {
                category: cat,
                label,
                count: items.len(),
                collapsed,
            });
            if !collapsed {
                self.rows.extend(items.into_iter().map(TypeRow::Type));
            }
        }
        true
    }

    /// 选中类型在列表里的下标（已被过滤 / 折叠掉 → None：此时 Enter 不该选中任何东西）。
    pub(crate) fn selected_path(&self) -> Option<IndexPath> {
        self.rows.iter().position(|row| match row {
            TypeRow::Type(t) => t.id == self.selected,
            TypeRow::Group { .. } => false,
        })
        .map(IndexPath::new)
    }

    /// 当前选中的行（确认时用）。
    fn type_id_at(&self, ix: IndexPath) -> Option<String> {
        match self.rows.get(ix.row)? {
            TypeRow::Type(t) => Some(t.id.clone()),
            TypeRow::Group { .. } => None,
        }
    }

    /// 该行若是分类头，返回分类 key（确认时用来翻折叠位）。
    fn category_at(&self, ix: IndexPath) -> Option<&'static str> {
        match self.rows.get(ix.row)? {
            TypeRow::Group { category, .. } => Some(*category),
            TypeRow::Type(_) => None,
        }
    }
}

impl<H: 'static> ListDelegate for TypeTreeDelegate<H> {
    type Item = ListItem;

    fn sections_count(&self, _: &App) -> usize {
        // 单小节：分类头是普通行（可点、可折叠），不靠小节结构表达层级。
        1
    }

    fn items_count(&self, section: usize, _: &App) -> usize {
        if section == 0 { self.rows.len() } else { 0 }
    }

    fn render_item(
        &mut self,
        ix: IndexPath,
        _: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) -> Option<ListItem> {
        match self.rows[ix.row].clone() {
            TypeRow::Group {
                category,
                label,
                count,
                collapsed,
            } => {
                // 分类头：箭头 + 标签 + 计数。整行可点（`List` 点击 → `confirm` 翻折叠位）。
                let row = ListItem::new(ElementId::Name(SharedString::from(format!(
                    "{}",
                    category_section_key(category)
                ))))
                .h(rems(crate::ui::DIALOG_ROW_HEIGHT))
                .px_2()
                .rounded(cx.theme().radius)
                .text_xs()
                .child(
                    div()
                        .h_flex()
                        .items_center()
                        .gap_1()
                        .child(
                            Icon::new(if collapsed {
                                IconName::ChevronRight
                            } else {
                                IconName::ChevronDown
                            })
                            .size(rems(crate::ui::ICON_SIZE_SM))
                            .text_color(cx.theme().colors.muted_foreground),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .font_weight(FontWeight::BOLD)
                                .text_color(cx.theme().colors.muted_foreground)
                                .child(tr(label)),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_color(cx.theme().colors.muted_foreground)
                                .child(format!("{count}")),
                        ),
                );
                Some(row)
            }
            TypeRow::Type(t) => {
                let has_driver = type_has_driver(&self.drivers, &t.id);
                let icon = t
                    .icon
                    .clone()
                    .filter(|i| !i.trim().is_empty())
                    .unwrap_or_else(|| "🗄".to_string());
                // ElementId 用业务键（类型 id）：列表重排 / 过滤不会把行状态串到别的行（#17/#86）。
                let mut row = ListItem::new(ElementId::Name(SharedString::from(format!(
                    "type-{}",
                    t.id
                ))))
                // 行高与旧实现一致（1.75rem）：委托里所有行必须同高（组件只量一行）。
                .h(rems(crate::ui::DIALOG_ROW_HEIGHT))
                // 缩进一级：类型行挂在分类头之下（树形态由缩进表达）。
                .pl_4()
                .pr_2()
                .rounded(cx.theme().radius)
                .text_xs()
                .child(
                    div()
                        .h_flex()
                        .items_center()
                        .gap_1()
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_color(cx.theme().colors.muted_foreground)
                                .child(icon),
                        )
                        .child(
                            div()
                                .text_color(if has_driver {
                                    cx.theme().colors.foreground
                                } else {
                                    cx.theme().colors.muted_foreground
                                })
                                .child(t.name.clone()),
                        ),
                );
                if !has_driver {
                    // 无可用驱动：置灰 + 行尾「暂无驱动」。
                    // **不再 `disabled(true)`**：组件把 disabled 行当「不可选」，选中态 / 键盘语义都不成立；
                    // 而这行本来就要能确认——确认通向插件管理页（`confirm` 里接的出口）。
                    row = row.suffix(|_, cx| {
                        div()
                            .text_xs()
                            .text_color(cx.theme().colors.muted_foreground)
                            .child(tr("暂无驱动"))
                    });
                }
                Some(row)
            }
        }
    }

    fn render_empty(
        &mut self,
        _: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) -> impl IntoElement {
        // 空白侧栏分不清「搜不到」与「没加载到」：两种文案分开给（窗口用例按 id 断言可见性）。
        div()
            .id("conn-type-empty")
            .test_support()
            .w_full()
            .px_2()
            .py_1()
            .text_xs()
            .text_color(cx.theme().colors.muted_foreground)
            .child(if self.filter.is_empty() {
                tr("类型目录为空（未读到 data_source_types）")
            } else {
                tr("没有匹配的类型 / 驱动")
            })
    }

    fn set_selected_index(
        &mut self,
        ix: Option<IndexPath>,
        _: &mut Window,
        _: &mut Context<ListState<Self>>,
    ) {
        self.active_index = ix;
    }

    fn confirm(&mut self, _: bool, window: &mut Window, cx: &mut Context<ListState<Self>>) {
        let Some(ix) = self.active_index else {
            return;
        };
        // 分类头：点击 / Enter = 折叠·展开该分类，不改变「当前选中类型」。
        if let Some(category) = self.category_at(ix) {
            self.dialog.toggle_section(&category_section_key(category));
            // 行被点成“选中”是 `List` 点击链路的副产物；下一次 render 的同步会把选中行
            // 拉回真正的类型行（分类头本身不代表任何类型）。
            let _ = self.entity.update(cx, |_, cx| cx.notify());
            self.shared.dialog_redraw(cx);
            cx.notify();
            return;
        }
        let Some(type_id) = self.type_id_at(ix) else {
            return;
        };
        // 无可用驱动：确认 = 「去哪装」而不是「选不了」。先试着打开插件管理页；
        // 宿主没挂回调时退回 `select_type` 的守卫（结果行给原因，不静默）。
        if !type_has_driver(&self.drivers, &type_id) {
            if self.shared.show_plugin_manager(window, cx) {
                let _ = self.entity.update(cx, |_, cx| cx.notify());
                self.shared.dialog_redraw(cx);
                return;
            }
        }
        // 与点击路径同一个入口：`select_type` 自带「无可用驱动不切换 + 结果行给原因」的守卫。
        self.dialog.select_type(&type_id, window, cx);
        let _ = self.entity.update(cx, |_, cx| cx.notify());
        self.shared.dialog_redraw(cx);
    }
}
